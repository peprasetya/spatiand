//! Python's pickles (`.pkl`, `.pickle`) read as data, never run (the owner, 2026-12-17: "Just
//! apply them all").
//!
//! A pickle is a little program: Python's own reader runs it, and it may call any function --
//! `os.system` as easily as a list's constructor -- which is why a pickle from anyone is never
//! opened with Python. This reader is not Python and calls nothing. It reads a pickle's
//! instructions (every protocol, 0 to 5) and does only what builds data: numbers, strings,
//! bytes, lists, tuples, dicts, sets, and the memo that lets data be shared. A pickle may name a
//! function (`GLOBAL`, `STACK_GLOBAL`) and ask for it to be called (`REDUCE`) or an object built
//! (`BUILD`); here a name is looked up in a short list of what NumPy and Python write for arrays
//! and dicts -- NumPy's array, its type and its scalar (`numpy.core.multiarray._reconstruct`,
//! `numpy.dtype`, `numpy.core.multiarray.scalar`, `numpy.core.numeric._frombuffer`, and the same
//! under NumPy 2's `numpy._core`), `collections.OrderedDict`, `_codecs.encode` (bytes, as protocol
//! 2 writes them) and `builtins.set`/`frozenset` -- each of which this reader stands in for with
//! its own few lines that make the data, checked: an array's numbers must be as many as its shape
//! says. Any other name -- `os.system`, `builtins.eval`, `subprocess.Popen`, a class of anyone's
//! -- refuses the whole file. So do the instructions that build objects of classes (`INST`, `OBJ`,
//! `NEWOBJ`, `NEWOBJ_EX`), call out for objects (`PERSID`, `BINPERSID`, used by PyTorch's files)
//! or for a registry's entries (`EXT1`..`EXT4`), and out-of-band buffers.
//!
//! Bounded: the stack, the memo, every string and every array by the file's own length; all
//! arrays together by `arrays::MOST_VALUES`; what is made of the data by its depth and size.

use std::collections::HashMap;
use std::rc::Rc;

use crate::arrays::{self, Array, Data};

/// A function a pickle may name, which this reader stands in for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Known {
    Reconstruct,
    Ndarray,
    Dtype,
    Scalar,
    FromBuffer,
    OrderedDict,
    Encode,
    Set,
}

fn known(module: &str, name: &str) -> Option<Known> {
    let numpy_core = matches!(module, "numpy.core.multiarray" | "numpy._core.multiarray");
    Some(match (module, name) {
        (_, "_reconstruct") if numpy_core => Known::Reconstruct,
        (_, "scalar") if numpy_core => Known::Scalar,
        ("numpy", "ndarray") => Known::Ndarray,
        ("numpy", "dtype") => Known::Dtype,
        ("numpy.core.numeric" | "numpy._core.numeric", "_frombuffer") => Known::FromBuffer,
        ("collections", "OrderedDict") => Known::OrderedDict,
        ("_codecs", "encode") => Known::Encode,
        ("builtins" | "__builtin__", "set" | "frozenset") => Known::Set,
        _ => return None,
    })
}

/// A NumPy type: its `descr`'s kind and size, and its byte order once built.
#[derive(Clone, Debug)]
struct Dtype {
    descr: String,
    order: char,
    /// A structured type (fields): not numbers here.
    structured: bool,
}

impl Dtype {
    fn number_type(&self) -> Option<(char, usize, bool)> {
        if self.structured {
            return None;
        }
        let descr = match self.descr.chars().next() {
            Some('<' | '>' | '|' | '=') => self.descr.clone(),
            _ => format!("{}{}", self.order, self.descr),
        };
        arrays::number_type(&descr)
    }
}

/// What is on the stack: a value, or a mark.
#[derive(Clone, Debug)]
enum V {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(Rc<str>),
    Bytes(Rc<[u8]>),
    Tuple(Rc<[V]>),
    /// A list (or a set), a dict, a NumPy type, an array: kept in the reader's own tables, by
    /// their place there -- so that one shared through the memo is one, and one that holds
    /// itself costs nothing more.
    List(usize),
    Dict(usize),
    Dtype(usize),
    Array(usize),
    Known(Known),
    Mark,
}

/// An array as it is being built: empty until `BUILD` gives it its numbers; `None` numbers for
/// one of what is not a number (strings, objects), kept but never read.
#[derive(Clone, Debug)]
struct Pending {
    array: Option<Rc<Array>>,
    built: bool,
}

/// The longest a text instruction's line (protocol 0) may be.
const MOST_LINE: usize = 1 << 16;
/// The most memo entries, and the deepest stack.
const MOST_MEMO: usize = 1 << 22;
const MOST_STACK: usize = 1 << 22;

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
    stack: Vec<V>,
    memo: HashMap<u64, V>,
    lists: Vec<Vec<V>>,
    dicts: Vec<Vec<(V, V)>>,
    dtypes: Vec<Dtype>,
    arrays: Vec<Pending>,
    budget: usize,
    /// Reading only a file's start, to tell what it is: stop where it is cut off.
    partial: bool,
    /// What was seen, for telling: every string, and every shape an array was given.
    strings: Vec<String>,
    shapes: Vec<(Option<String>, Vec<usize>)>,
}

type R<T> = Result<T, String>;

fn refuse(what: &str) -> String {
    format!("the pickle asks for {what}, which is never done here: a pickle is read as data, its code never run")
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> R<&'a [u8]> {
        let out = self.b.get(self.at..self.at.checked_add(n).ok_or("a length past the end")?).ok_or("the pickle ends before it should")?;
        self.at += n;
        Ok(out)
    }
    fn u8(&mut self) -> R<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> R<u16> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> R<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u64(&mut self) -> R<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn line(&mut self) -> R<&'a str> {
        let rest = &self.b[self.at.min(self.b.len())..];
        let end = rest.iter().take(MOST_LINE).position(|c| *c == b'\n').ok_or("a line of the pickle that does not end")?;
        self.at += end + 1;
        std::str::from_utf8(&rest[..end]).map_err(|_| "a line of the pickle that is not text".to_string())
    }
    fn sized(&mut self, n: u64) -> R<&'a [u8]> {
        let n = usize::try_from(n).map_err(|_| "a length past the end".to_string())?;
        self.take(n)
    }
    fn push(&mut self, v: V) -> R<()> {
        if self.stack.len() >= MOST_STACK {
            return Err("the pickle's stack is deeper than is read".into());
        }
        if let V::Str(s) = &v {
            if self.partial && self.strings.len() < 4096 && s.len() <= 80 {
                self.strings.push(s.to_string());
            }
        }
        self.stack.push(v);
        Ok(())
    }
    fn pop(&mut self) -> R<V> {
        match self.stack.pop() {
            Some(V::Mark) | None => Err("the pickle takes from its stack what is not there".into()),
            Some(v) => Ok(v),
        }
    }
    fn top(&mut self) -> R<&mut V> {
        match self.stack.last_mut() {
            Some(V::Mark) | None => Err("the pickle takes from its stack what is not there".into()),
            Some(v) => Ok(v),
        }
    }
    /// Everything above the last mark, and the mark taken off.
    fn pop_mark(&mut self) -> R<Vec<V>> {
        let k = self.stack.iter().rposition(|v| matches!(v, V::Mark)).ok_or("the pickle has no mark where it needs one")?;
        let out = self.stack.split_off(k + 1);
        self.stack.pop();
        Ok(out)
    }
    fn memo_put(&mut self, k: u64) -> R<()> {
        let v = self.stack.last().filter(|v| !matches!(v, V::Mark)).cloned().ok_or("the pickle keeps what is not there")?;
        if self.memo.len() >= MOST_MEMO && !self.memo.contains_key(&k) {
            return Err("the pickle keeps more than is read".into());
        }
        self.memo.insert(k, v);
        Ok(())
    }
    fn memo_get(&mut self, k: u64) -> R<()> {
        let v = self.memo.get(&k).cloned().ok_or("the pickle asks for what it has not kept")?;
        self.push(v)
    }
    fn list(&mut self, items: Vec<V>) -> R<V> {
        self.lists.push(items);
        Ok(V::List(self.lists.len() - 1))
    }
    fn extend_list(&mut self, target: V, items: Vec<V>) -> R<()> {
        match target {
            V::List(i) => {
                self.lists[i].extend(items);
                Ok(())
            }
            _ => Err("the pickle adds to what is not a list".into()),
        }
    }
    fn set_items(&mut self, target: V, items: Vec<V>) -> R<()> {
        let V::Dict(i) = target else { return Err("the pickle sets keys of what is not a dict".into()) };
        if items.len() % 2 != 0 {
            return Err("the pickle sets a key with no value".into());
        }
        let mut it = items.into_iter();
        while let (Some(k), Some(v)) = (it.next(), it.next()) {
            self.dicts[i].push((k, v));
        }
        Ok(())
    }

    fn run(&mut self) -> R<V> {
        loop {
            let op = self.u8()?;
            match op {
                0x80 => {
                    let p = self.u8()?;
                    if p > 5 {
                        return Err(format!("a pickle of protocol {p}, newer than is read"));
                    }
                }
                0x95 => {
                    self.u64()?;
                }
                b'.' => return self.pop(),
                b'(' => self.push(V::Mark)?,
                b'0' => {
                    if self.stack.pop().is_none() {
                        return Err("the pickle takes from its stack what is not there".into());
                    }
                }
                b'1' => {
                    self.pop_mark()?;
                }
                b'2' => {
                    let v = self.top()?.clone();
                    self.push(v)?;
                }
                b'N' => self.push(V::None)?,
                0x88 => self.push(V::Bool(true))?,
                0x89 => self.push(V::Bool(false))?,
                b'I' => {
                    let l = self.line()?.trim();
                    let v = match l {
                        "00" => V::Bool(false),
                        "01" => V::Bool(true),
                        _ => V::Int(l.parse().map_err(|_| "a number of the pickle that is not one".to_string())?),
                    };
                    self.push(v)?;
                }
                b'J' => {
                    let v = self.u32()? as i32;
                    self.push(V::Int(v as i64))?;
                }
                b'K' => {
                    let v = self.u8()?;
                    self.push(V::Int(v as i64))?;
                }
                b'M' => {
                    let v = self.u16()?;
                    self.push(V::Int(v as i64))?;
                }
                b'L' => {
                    let l = self.line()?.trim().trim_end_matches('L');
                    let v = l.parse::<i64>().map(V::Int).or_else(|_| l.parse::<f64>().map(V::Float)).map_err(|_| "a number of the pickle that is not one".to_string())?;
                    self.push(v)?;
                }
                0x8a | 0x8b => {
                    let n = if op == 0x8a { self.u8()? as u64 } else { self.u32()? as u64 };
                    let b = self.sized(n)?;
                    self.push(long(b))?;
                }
                b'F' => {
                    let v: f64 = self.line()?.trim().parse().map_err(|_| "a number of the pickle that is not one".to_string())?;
                    self.push(V::Float(v))?;
                }
                b'G' => {
                    let v = f64::from_be_bytes(self.take(8)?.try_into().unwrap());
                    self.push(V::Float(v))?;
                }
                // Strings of bytes as Python 2 wrote them: kept as text of their bytes (Latin-1).
                b'S' => {
                    let s = unescape(self.line()?)?;
                    self.push(V::Str(s.into()))?;
                }
                b'T' | b'U' => {
                    let n = if op == b'T' { self.u32()? as u64 } else { self.u8()? as u64 };
                    let b = self.sized(n)?;
                    self.push(V::Str(b.iter().map(|c| *c as char).collect::<String>().into()))?;
                }
                b'V' => {
                    let s = raw_unicode(self.line()?);
                    self.push(V::Str(s.into()))?;
                }
                b'X' | 0x8c | 0x8d => {
                    let n = match op {
                        b'X' => self.u32()? as u64,
                        0x8c => self.u8()? as u64,
                        _ => self.u64()?,
                    };
                    let b = match self.sized(n) {
                        Ok(b) => b,
                        Err(e) => {
                            // Protocol 2 gives an array's numbers as text (`_codecs.encode`).
                            if self.partial {
                                self.note_cut_array();
                            }
                            return Err(e);
                        }
                    };
                    self.push(V::Str(String::from_utf8_lossy(b).into()))?;
                }
                b'B' | b'C' | 0x8e | 0x96 => {
                    let n = match op {
                        b'B' => self.u32()? as u64,
                        b'C' => self.u8()? as u64,
                        _ => self.u64()?,
                    };
                    let b = match self.sized(n) {
                        Ok(b) => b,
                        Err(e) => {
                            // Telling from a start: an array's numbers cut off, its shape already given.
                            if self.partial {
                                self.note_cut_array();
                            }
                            return Err(e);
                        }
                    };
                    self.push(V::Bytes(b.into()))?;
                }
                b']' => {
                    let v = self.list(Vec::new())?;
                    self.push(v)?;
                }
                b'l' => {
                    let items = self.pop_mark()?;
                    let v = self.list(items)?;
                    self.push(v)?;
                }
                b'a' => {
                    let v = self.pop()?;
                    let target = self.top()?.clone();
                    self.extend_list(target, vec![v])?;
                }
                b'e' => {
                    let items = self.pop_mark()?;
                    let target = self.top()?.clone();
                    self.extend_list(target, items)?;
                }
                b')' => self.push(V::Tuple(Rc::from(Vec::new())))?,
                b't' => {
                    let items = self.pop_mark()?;
                    self.push(V::Tuple(items.into()))?;
                }
                0x85..=0x87 => {
                    let n = (op - 0x84) as usize;
                    if self.stack.len() < n || self.stack[self.stack.len() - n..].iter().any(|v| matches!(v, V::Mark)) {
                        return Err("the pickle takes from its stack what is not there".into());
                    }
                    let items = self.stack.split_off(self.stack.len() - n);
                    self.push(V::Tuple(items.into()))?;
                }
                b'}' => {
                    self.dicts.push(Vec::new());
                    self.push(V::Dict(self.dicts.len() - 1))?;
                }
                b'd' => {
                    let items = self.pop_mark()?;
                    self.dicts.push(Vec::new());
                    let d = V::Dict(self.dicts.len() - 1);
                    self.set_items(d.clone(), items)?;
                    self.push(d)?;
                }
                b's' => {
                    let v = self.pop()?;
                    let k = self.pop()?;
                    let target = self.top()?.clone();
                    self.set_items(target, vec![k, v])?;
                }
                b'u' => {
                    let items = self.pop_mark()?;
                    let target = self.top()?.clone();
                    self.set_items(target, items)?;
                }
                0x8f => {
                    let v = self.list(Vec::new())?;
                    self.push(v)?;
                }
                0x90 => {
                    let items = self.pop_mark()?;
                    let target = self.top()?.clone();
                    self.extend_list(target, items)?;
                }
                0x91 => {
                    let items = self.pop_mark()?;
                    let v = self.list(items)?;
                    self.push(v)?;
                }
                b'p' => {
                    let k: u64 = self.line()?.trim().parse().map_err(|_| "a memo key that is not a number".to_string())?;
                    self.memo_put(k)?;
                }
                b'q' => {
                    let k = self.u8()? as u64;
                    self.memo_put(k)?;
                }
                b'r' => {
                    let k = self.u32()? as u64;
                    self.memo_put(k)?;
                }
                0x94 => {
                    let k = self.memo.len() as u64;
                    self.memo_put(k)?;
                }
                b'g' => {
                    let k: u64 = self.line()?.trim().parse().map_err(|_| "a memo key that is not a number".to_string())?;
                    self.memo_get(k)?;
                }
                b'h' => {
                    let k = self.u8()? as u64;
                    self.memo_get(k)?;
                }
                b'j' => {
                    let k = self.u32()? as u64;
                    self.memo_get(k)?;
                }
                // Names of functions: only those this reader stands in for.
                b'c' => {
                    let module = self.line()?.to_string();
                    let name = self.line()?.to_string();
                    let k = known(&module, &name).ok_or_else(|| refuse(&format!("{module}.{name} to be run")))?;
                    self.push(V::Known(k))?;
                }
                0x93 => {
                    let name = self.pop()?;
                    let module = self.pop()?;
                    let (V::Str(module), V::Str(name)) = (module, name) else { return Err("the pickle names a function by what is not text".into()) };
                    let k = known(&module, &name).ok_or_else(|| refuse(&format!("{module}.{name} to be run")))?;
                    self.push(V::Known(k))?;
                }
                b'R' => {
                    let args = self.pop()?;
                    let f = self.pop()?;
                    let V::Known(k) = f else { return Err(refuse("something that is not a known function to be called")) };
                    let V::Tuple(args) = args else { return Err("the pickle calls a function with what is not a tuple".into()) };
                    let v = self.call(k, &args)?;
                    self.push(v)?;
                }
                b'b' => {
                    let state = self.pop()?;
                    let target = self.top()?.clone();
                    self.build(target, state)?;
                }
                b'i' => return Err(refuse("an object of a class to be made (INST)")),
                b'o' => return Err(refuse("an object of a class to be made (OBJ)")),
                0x81 | 0x92 => return Err(refuse("an object of a class to be made (NEWOBJ)")),
                b'P' | b'Q' => return Err(refuse("objects from outside it (persistent IDs, as PyTorch's files use)")),
                0x82..=0x84 => return Err(refuse("functions from a registry (EXT)")),
                0x97 | 0x98 => return Err(refuse("buffers from outside it")),
                other => return Err(format!("an instruction this reader does not know (0x{other:02x}): it may not be a pickle")),
            }
        }
    }

    /// What a known function makes of its arguments: data, and nothing else.
    fn call(&mut self, k: Known, args: &[V]) -> R<V> {
        match k {
            // An array to be built (`BUILD` gives it its numbers).
            Known::Reconstruct => {
                if !matches!(args.first(), Some(V::Known(Known::Ndarray))) {
                    return Err(refuse("an array of a class other than NumPy's own"));
                }
                self.arrays.push(Pending { array: None, built: false });
                Ok(V::Array(self.arrays.len() - 1))
            }
            Known::Dtype => {
                let Some(V::Str(descr)) = args.first() else { return Err("a NumPy type that is not named".into()) };
                self.dtypes.push(Dtype { descr: descr.to_string(), order: '|', structured: false });
                Ok(V::Dtype(self.dtypes.len() - 1))
            }
            // A NumPy number: its type and its bytes.
            Known::Scalar => {
                let Some(V::Dtype(d)) = args.first() else { return Ok(V::None) };
                let bytes: Vec<u8> = match args.get(1) {
                    Some(V::Bytes(b)) => b.to_vec(),
                    Some(V::Str(s)) => s.chars().map(|c| c as u32 as u8).collect(),
                    _ => return Ok(V::None),
                };
                Ok(match self.dtypes[*d].number_type().and_then(|(kind, size, big)| arrays::numbers(&bytes, kind, size, big, 1)) {
                    Some(v) => V::Float(v[0] as f64),
                    None => V::None,
                })
            }
            // NumPy's arrays from protocol 5: (bytes, type, shape, order).
            Known::FromBuffer => {
                let (Some(V::Bytes(bytes)), Some(V::Dtype(d)), Some(V::Tuple(shape))) = (args.first(), args.get(1), args.get(2)) else { return Err("a NumPy array the pickle does not give whole".into()) };
                let fortran = matches!(args.get(3), Some(V::Str(o)) if &**o == "F");
                let shape = shape_of(shape)?;
                let array = self.numbers_of(*d, &shape, bytes, fortran)?;
                self.arrays.push(Pending { array, built: true });
                Ok(V::Array(self.arrays.len() - 1))
            }
            Known::OrderedDict => {
                self.dicts.push(Vec::new());
                let d = V::Dict(self.dicts.len() - 1);
                if let Some(V::List(l)) = args.first() {
                    let pairs: Vec<V> = self.lists[*l].iter().flat_map(|p| if let V::Tuple(t) = p { t.iter().take(2).cloned().collect::<Vec<_>>() } else { Vec::new() }).collect();
                    self.set_items(d.clone(), pairs)?;
                }
                Ok(d)
            }
            Known::Encode => match args.first() {
                Some(V::Str(s)) => Ok(V::Bytes(s.chars().map(|c| c as u32 as u8).collect::<Vec<u8>>().into())),
                _ => Err("bytes the pickle does not give as text".into()),
            },
            Known::Set => {
                let items = match args.first() {
                    Some(V::List(l)) => self.lists[*l].clone(),
                    Some(V::Tuple(t)) => t.to_vec(),
                    _ => Vec::new(),
                };
                self.list(items)
            }
            Known::Ndarray => Err(refuse("NumPy's array class to be called as a function")),
        }
    }

    /// The numbers of an array of type `d` and this shape, from its bytes; `None` for an array of
    /// what is not a number.
    fn numbers_of(&mut self, d: usize, shape: &[usize], bytes: &[u8], fortran: bool) -> R<Option<Rc<Array>>> {
        let Some((kind, size, big)) = self.dtypes[d].number_type() else { return Ok(None) };
        let count = shape.iter().try_fold(1usize, |a, n| a.checked_mul(*n)).filter(|n| *n <= self.budget).ok_or("arrays larger than are read")?;
        if bytes.len() != count * size {
            return Err("an array whose numbers are not as many as its shape says".into());
        }
        let values = arrays::numbers(bytes, kind, size, big, count).ok_or("an array whose numbers are not all there")?;
        self.budget -= count;
        let values = if fortran { arrays::to_c_order(values, shape) } else { values };
        Ok(Some(Rc::new(Array { shape: shape.to_vec(), values })))
    }

    /// `BUILD`: an array given its shape, type and numbers; a NumPy type its byte order. Nothing
    /// else is built.
    fn build(&mut self, target: V, state: V) -> R<()> {
        let V::Tuple(state) = state else { return Err(refuse("an object to be built from what is not a tuple")) };
        match target {
            V::Array(i) => {
                if self.arrays[i].built {
                    return Err("the pickle builds an array twice".into());
                }
                // (version, shape, type, Fortran's order, numbers)
                let (Some(V::Tuple(shape)), Some(V::Dtype(d)), Some(fortran), Some(data)) = (state.get(1), state.get(2), state.get(3), state.get(4)) else {
                    return Err("a NumPy array the pickle does not give whole".into());
                };
                let shape = shape_of(shape)?;
                if self.partial {
                    self.shapes.push((self.strings.iter().rev().find(|s| key_like(s)).cloned(), shape.clone()));
                }
                let fortran = matches!(fortran, V::Bool(true) | V::Int(1));
                let array = match data {
                    V::Bytes(b) => self.numbers_of(*d, &shape, b, fortran)?,
                    V::Str(s) => {
                        let b: Vec<u8> = s.chars().map(|c| c as u32 as u8).collect();
                        self.numbers_of(*d, &shape, &b, fortran)?
                    }
                    // An array of Python objects: a list of them, which is not numbers.
                    _ => None,
                };
                self.arrays[i] = Pending { array, built: true };
                Ok(())
            }
            V::Dtype(i) => {
                if let Some(V::Str(order)) = state.get(1) {
                    self.dtypes[i].order = order.chars().next().unwrap_or('|');
                }
                // Names and fields: a structured type.
                self.dtypes[i].structured = matches!(state.get(3), Some(v) if !matches!(v, V::None)) || matches!(state.get(4), Some(v) if !matches!(v, V::None));
                Ok(())
            }
            _ => Err(refuse("an object to be built")),
        }
    }

    /// The shape of an array whose numbers a file's start cuts off: its state's tuple being made
    /// -- (version, shape, type, order, numbers) -- on the stack above its mark.
    fn note_cut_array(&mut self) {
        let Some(k) = self.stack.iter().rposition(|v| matches!(v, V::Mark)) else { return };
        let items = &self.stack[k + 1..];
        if let (Some(V::Tuple(shape)), Some(V::Dtype(_))) = (items.get(1), items.get(2)) {
            if let Ok(shape) = shape_of(shape) {
                let key = self.strings.iter().rev().find(|s| key_like(s)).cloned();
                self.shapes.push((key, shape));
            }
        }
    }

    /// A value as [`Data`], to the depth and size it may have.
    fn data(&self, v: &V, depth: usize, nodes: &mut usize) -> Data {
        *nodes += 1;
        if depth > 32 || *nodes > 1 << 20 {
            return Data::Other;
        }
        match v {
            V::None => Data::None,
            V::Bool(b) => Data::Number(*b as i32 as f64),
            V::Int(i) => Data::Number(*i as f64),
            V::Float(f) => Data::Number(*f),
            V::Str(s) => Data::Text(s.to_string()),
            V::Tuple(items) => Data::List(items.iter().map(|i| self.data(i, depth + 1, nodes)).collect()),
            V::List(i) => Data::List(self.lists[*i].iter().map(|v| self.data(v, depth + 1, nodes)).collect()),
            V::Dict(i) => Data::Dict(
                self.dicts[*i]
                    .iter()
                    .filter_map(|(k, v)| {
                        let key = match k {
                            V::Str(s) => s.to_string(),
                            V::Int(n) => n.to_string(),
                            _ => return None,
                        };
                        Some((key, self.data(v, depth + 1, nodes)))
                    })
                    .collect(),
            ),
            V::Array(i) => match &self.arrays[*i].array {
                Some(a) => Data::Array(a.clone()),
                None => Data::Other,
            },
            _ => Data::Other,
        }
    }
}

/// Whether a string seen is a key's name: a word, not a NumPy type's (`f8`, `<f4`) nor the
/// codec bytes are written with (`latin1`), nor bytes themselves.
fn key_like(s: &str) -> bool {
    s.len() >= 2 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && s.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && arrays::number_type(s).is_none() && !matches!(s, "latin1" | "f2" | "f4" | "f8")
}

fn shape_of(t: &[V]) -> R<Vec<usize>> {
    if t.len() > 32 {
        return Err("an array of more axes than are read".into());
    }
    t.iter().map(|v| if let V::Int(n) = v { usize::try_from(*n).map_err(|_| "an array of a shape that is not one".to_string()) } else { Err("an array of a shape that is not one".to_string()) }).collect()
}

/// A little-endian two's-complement integer (`LONG1`, `LONG4`), as far as an `i64` (or an `f64`)
/// holds it.
fn long(b: &[u8]) -> V {
    if b.is_empty() {
        return V::Int(0);
    }
    if b.len() <= 8 {
        let negative = b[b.len() - 1] & 0x80 != 0;
        let mut x = [if negative { 0xff } else { 0 }; 8];
        x[..b.len()].copy_from_slice(b);
        return V::Int(i64::from_le_bytes(x));
    }
    V::Float(b.iter().rev().take(32).fold(0.0, |a, c| a * 256.0 + *c as f64))
}

/// Python 2's `repr` of a string, quotes and all, as its bytes.
fn unescape(line: &str) -> R<String> {
    let l = line.trim();
    let q = l.chars().next().filter(|c| *c == '\'' || *c == '"').ok_or("a string of the pickle that is not quoted")?;
    let inner = l.strip_prefix(q).and_then(|s| s.strip_suffix(q)).ok_or("a string of the pickle that is not quoted")?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('x') => {
                let h: String = chars.by_ref().take(2).collect();
                out.push(u8::from_str_radix(&h, 16).map(|b| b as char).unwrap_or('?'));
            }
            Some(c) => out.push(c),
            None => {}
        }
    }
    Ok(out)
}

/// `raw-unicode-escape` text: `\uXXXX` and `\UXXXXXXXX` as their characters.
fn raw_unicode(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && matches!(chars.peek(), Some('u' | 'U')) {
            let n = if chars.next() == Some('u') { 4 } else { 8 };
            let h: String = chars.by_ref().take(n).collect();
            out.push(u32::from_str_radix(&h, 16).ok().and_then(char::from_u32).unwrap_or('?'));
        } else {
            out.push(c);
        }
    }
    out
}

fn reader(bytes: &[u8], partial: bool) -> Reader<'_> {
    Reader { b: bytes, at: 0, stack: Vec::new(), memo: HashMap::new(), lists: Vec::new(), dicts: Vec::new(), dtypes: Vec::new(), arrays: Vec::new(), budget: arrays::MOST_VALUES, partial, strings: Vec::new(), shapes: Vec::new() }
}

/// A pickle's bytes as data, never run.
pub fn read(bytes: &[u8]) -> Result<Data, String> {
    let mut r = reader(bytes, false);
    let v = r.run()?;
    let mut nodes = 0;
    Ok(r.data(&v, 0, &mut nodes))
}

/// Whether a file's start is a pickle's: protocol 2 and later say so; 0 and 1 begin with a mark,
/// a dict or a list.
pub fn looks_like(head: &[u8]) -> bool {
    matches!(head, [0x80, 2..=5, ..]) || matches!(head.first(), Some(b'(' | b'}' | b']'))
}

/// What a pickle's start (and its end) tell of it, without reading the rest: the strings it
/// names (its keys) and the shapes of the arrays given in it. A pickle that would be refused
/// (names a function not known here) tells nothing.
pub fn keys(head: &[u8], tail: &[u8]) -> Vec<(String, Option<Vec<usize>>)> {
    if !looks_like(head) {
        return Vec::new();
    }
    let mut r = reader(head, true);
    let finished = r.run();
    if let Err(e) = &finished {
        if e.contains("never done here") {
            return Vec::new();
        }
    }
    // The keys a motion is under, named in its start or its end (an array's numbers between).
    let mut out: Vec<(String, Option<Vec<usize>>)> = r.shapes.iter().filter_map(|(k, s)| k.clone().map(|k| (k, Some(s.clone())))).collect();
    let mut names: Vec<&str> = ["poses", "smpl_poses", "trans", "smpl_trans", "transl", "smpl_scaling", "mocap_framerate", "mocap_frame_rate", "root_orient", "pose_body", "global_orient", "body_pose", "betas"].to_vec();
    names.extend(crate::motions::JOINT_KEYS);
    for name in names {
        let said = r.strings.iter().any(|s| s == name) || crate::motions::contains(tail, name) && named_in(tail, name);
        if said && !out.iter().any(|(k, _)| k == name) {
            out.push((name.to_string(), None));
        }
    }
    // A bare array, given whole in the start.
    if out.is_empty() {
        if let Ok(V::Array(i)) = finished {
            if let Some(a) = &r.arrays[i].array {
                out.push(("".into(), Some(a.shape.clone())));
            }
        } else if r.shapes.len() == 1 {
            out.push(("".into(), Some(r.shapes[0].1.clone())));
        }
    }
    out
}

/// Whether `name` is in bytes as a pickle writes a string: its length just before it, in one
/// byte (protocol 4 and 5) or four (protocol 2 and 3).
fn named_in(bytes: &[u8], name: &str) -> bool {
    let n = name.as_bytes();
    let long = (n.len() as u32).to_le_bytes();
    bytes.windows(n.len() + 1).enumerate().any(|(i, w)| &w[1..] == n && (w[0] as usize == n.len() || (i >= 3 && bytes[i - 3..=i] == long)))
}

#[cfg(test)]
mod tests;
