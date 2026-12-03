//! A remote added by its address, from a shell: the calls SpatiShelf makes, for trying them
//! against a real server.
//!
//!   address add <address> [name] [user] [password]   as "Add remote" does with what is typed
//!   address list <name> [folder]
//!   address read <name> <file>
//!   address write <name> <file> <text>
//!   address url <name> <file>                         what SpatiReel and SpatiLoupe are given
//!   address kinds                                     every remote and its kind
//!   address forget <name>
//!
//! The service is the one in `SPATIAND_APPS_DIR` (or beside this program), and its remotes
//! those of `SPATIAND_STORAGE_CONFIG`: set both, and `XDG_RUNTIME_DIR`, to scratch places, or
//! this is the real list of remotes.

use spatiand_storage::address::Address;
use spatiand_storage::Storage;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |n: usize| args.get(n).cloned().unwrap_or_default();
    let storage = Storage::connect().unwrap_or_else(|e| fail(&e));
    let done = match arg(0).as_str() {
        "add" => Address::parse(&arg(1)).and_then(|mut address| {
            if !arg(3).is_empty() {
                address.set_user(&arg(3));
            }
            if !arg(4).is_empty() {
                address.password = Some(arg(4));
            }
            let taken: Vec<String> = storage.remotes()?.into_iter().map(|r| r.name).collect();
            let name = if arg(2).is_empty() { address.suggested_name(&taken) } else { arg(2) };
            storage.add_address(&name, &address).map(|()| println!("added {name}: {}", address.shown()))
        }),
        "list" => storage.list(&arg(1), &arg(2)).map(|all| all.iter().for_each(|e| println!("{}{}\t{}", e.name, if e.is_dir { "/" } else { "" }, e.size))),
        "read" => storage.read(&arg(1), &arg(2), 1 << 20).map(|bytes| println!("{}", String::from_utf8_lossy(&bytes))),
        "write" => storage.write(&arg(1), &arg(2), arg(3).as_bytes()),
        "url" => Ok(println!("{}", storage.url(&arg(1), &arg(2)))),
        "kinds" => storage.remotes().map(|all| all.iter().for_each(|r| println!("{}\t{}", r.name, r.kind))),
        "forget" => storage.rc("config/delete", serde_json::json!({"name": arg(1)})).map(|_| ()),
        _ => Err("add, list, read, write, url, kinds or forget".into()),
    };
    if let Err(e) = done {
        fail(&e);
    }
}

fn fail(why: &str) -> ! {
    eprintln!("{why}");
    std::process::exit(1)
}
