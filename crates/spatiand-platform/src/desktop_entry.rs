//! Reading freedesktop `.desktop` files, so the launcher shows what is actually installed.
//!
//! Written by hand rather than pulled from a crate, for one reason that matters: the launcher
//! needs a *small, correct* subset — name, command, icon, and the several ways an entry can
//! ask not to be shown — and the failure mode of getting the last part wrong is a home screen
//! full of `.desktop` files for MIME handlers and screen readers. That is a spec-reading
//! problem, not a parsing problem, and vendoring a parser would not have helped.
//!
//! Portable by construction: this is the same mechanism on SteamOS, Fedora and Debian. Nothing
//! here knows what a Steam Deck is.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// One application worth showing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopEntry {
    pub name: String,
    /// The command line `Exec` comes to with nothing to open, as [`crate::split_command`] reads
    /// it: see [`command_line`].
    pub exec: String,
    /// The raw `Icon` value: either a name to look up in a theme, or an absolute path.
    pub icon: Option<String>,
    /// The freedesktop `Categories` list, semicolon-separated in the file.
    pub categories: Vec<String>,
    /// Where it came from, for logs.
    pub path: PathBuf,
    /// The folder its `Path` key says the program is to be started in, if it has one: a game or
    /// a packed program that looks for its files beside itself finds nothing started elsewhere.
    pub working_dir: Option<PathBuf>,
}

/// What starts an application that is started over the session's bus: GLib's own program for it, with
/// the application's id after it.
const BY_THE_BUS: &str = "gapplication launch ";

impl DesktopEntry {
    /// Whether the session's bus starts it, and not whoever runs `exec`: it opens where the session's
    /// services were told to, whatever is in the environment of the one that asked.
    pub fn started_by_the_bus(&self) -> bool {
        self.exec.starts_with(BY_THE_BUS)
    }
}

/// How an entry without an `Exec` is started, which is one that says `DBusActivatable` (the
/// specification asks for `Exec` of the others alone): the bus starts what owns the name the file is
/// called by. None where that is no such name, or GLib's program is not installed.
fn over_the_bus(path: &Path) -> Option<String> {
    let id = path.file_stem()?.to_str()?;
    let part = |p: &str| !p.is_empty() && !p.starts_with(|c: char| c.is_ascii_digit()) && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    (id.contains('.') && id.split('.').all(part) && is_there(BY_THE_BUS.split(' ').next()?)).then(|| format!("{BY_THE_BUS}{id}"))
}

/// The standard search path, most specific first.
///
/// `XDG_DATA_HOME` before the system directories, so a user's own entry shadows a packaged one
/// of the same id — which is what the spec requires and what makes a locally installed app
/// appear instead of a duplicate.
pub fn search_directories() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("XDG_DATA_HOME") {
        dirs.push(PathBuf::from(home).join("applications"));
    } else if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }
    let system =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for dir in system.split(':').filter(|d| !d.is_empty()) {
        dirs.push(PathBuf::from(dir).join("applications"));
    }
    dirs
}

/// Scan the standard directories.
///
/// Sorted by name so the launcher grid is stable between runs; an app list that
/// reshuffles itself every launch makes muscle memory impossible.
pub fn scan() -> Vec<DesktopEntry> {
    scan_in(&search_directories())
}

pub fn scan_in(dirs: &[PathBuf]) -> Vec<DesktopEntry> {
    let mut out: Vec<DesktopEntry> = files_in(dirs).into_iter().filter_map(|(_, path)| parse(&read(&path)?, &path)).collect();
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// Every desktop file in these folders and the folders in them, with its id: its path there, `/`
/// written `-` (`wine/Programs/Foo.desktop` is `wine-Programs-Foo.desktop`; a program installed
/// with Wine has its entry nowhere else). Of one id only the first is it, hidden or not -- that is
/// the shadowing rule above.
pub fn files_in(dirs: &[PathBuf]) -> Vec<(String, PathBuf)> {
    use std::os::unix::fs::MetadataExt;
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for root in dirs {
        // A folder once, whatever links lead to it: one to a folder above it goes round for ever.
        let mut been: HashSet<(u64, u64)> = HashSet::new();
        let mut folders = vec![root.clone()];
        while let Some(folder) = folders.pop() {
            if !std::fs::metadata(&folder).is_ok_and(|m| m.is_dir() && been.insert((m.dev(), m.ino()))) {
                continue;
            }
            for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|e| e == "desktop") {
                    let id = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('/', "-");
                    if seen.insert(id.clone()) {
                        out.push((id, path));
                    }
                } else if entry.file_type().is_ok_and(|t| t.is_dir() || t.is_symlink()) {
                    folders.push(path);
                }
            }
        }
    }
    out
}

/// More than any desktop file is: what is longer is something else under that name.
const LONGEST: u64 = 1 << 20;

/// A desktop file's text. Only a plain file is read -- a pipe of that name would be waited on for
/// ever, with the room not yet started -- and one with a name in Latin-1 somewhere in it is an
/// application all the same.
pub fn read(path: &Path) -> Option<String> {
    use std::io::Read;
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(LONGEST).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Whether the program `TryExec` names is there to be run: a path, or a name on the `PATH`.
pub fn is_there(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let runs = |path: &Path| std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if program.contains('/') {
        return runs(Path::new(program));
    }
    std::env::var_os("PATH").is_some_and(|folders| std::env::split_paths(&folders).any(|folder| runs(&folder.join(program))))
}

/// Whether an entry is for the desktops of this session (`XDG_CURRENT_DESKTOP`, most particular
/// first: the Deck's is `Spatiand:KDE`): `only` and `not` are its `OnlyShowIn` and `NotShowIn`, and
/// the first desktop that either names decides. A session that does not say what it is shows all.
fn shown_in(desktops: &str, only: Option<&str>, not: Option<&str>) -> bool {
    let names = |list: Option<&str>, desktop: &str| list.is_some_and(|l| l.split(';').any(|d| d == desktop));
    let mut desktops = desktops.split(':').filter(|d| !d.is_empty()).peekable();
    if desktops.peek().is_none() {
        return true;
    }
    desktops.find_map(|d| if names(only, d) { Some(true) } else { names(not, d).then_some(false) }).unwrap_or(only.is_none())
}

/// Parse one file's contents, or `None` if it should not appear in a launcher.
pub fn parse(text: &str, path: &Path) -> Option<DesktopEntry> {
    let mut in_desktop_entry = false;
    let mut name = None;
    let mut exec = None;
    let mut icon = None;
    let mut hidden = false;
    let mut kind = None;
    let mut categories = Vec::new();
    let (mut only_in, mut not_in, mut try_exec) = (None, None, None);
    let mut working_dir = None;
    let mut by_bus = false;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            // Only the main group describes the application. Action groups further down carry
            // their own Name and Exec, and reading those would launch the wrong thing — the
            // "New Window" action instead of the app.
            in_desktop_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        match key {
            // Localised keys look like `Name[de]`. Take the unlocalised one and ignore the
            // rest rather than showing whichever translation happened to come last in the file.
            "Name" => name = Some(unescape(value)),
            "Exec" => exec = Some(unescape(value)),
            "Icon" => icon = Some(unescape(value)),
            "Type" => kind = Some(value.to_string()),
            "Categories" => {
                categories = value
                    .split(';')
                    .filter(|c| !c.is_empty())
                    .map(|c| c.to_string())
                    .collect()
            }
            "NoDisplay" | "Hidden" => hidden |= value.eq_ignore_ascii_case("true"),
            "DBusActivatable" => by_bus = value.eq_ignore_ascii_case("true"),
            "OnlyShowIn" => only_in = Some(value),
            "NotShowIn" => not_in = Some(value),
            "TryExec" => try_exec = Some(unescape(value)),
            "Path" => working_dir = Some(unescape(value)).filter(|p| !p.is_empty()).map(PathBuf::from),
            // An entry that only makes sense inside a terminal has nowhere to run here: there
            // is no terminal in the spatial session, so launching it would appear to do
            // nothing at all.
            "Terminal" => hidden |= value.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }

    // What tools/install-desktop-apps.sh lists for the desktop's own menu: the room has these
    // behind its Spatiand bubble already.
    if categories.iter().any(|c| c == "X-Spatiand") {
        return None;
    }
    if hidden || kind.as_deref() != Some("Application") {
        return None;
    }
    // For another desktop alone, or left behind by a program that is not installed.
    if !shown_in(&std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default(), only_in, not_in) || try_exec.is_some_and(|p| !p.is_empty() && !is_there(&p)) {
        return None;
    }
    let name = name?;
    let exec = match exec.filter(|e| !e.is_empty()) {
        Some(exec) => command_line(&exec, &name, icon.as_deref(), path),
        None if by_bus => over_the_bus(path)?,
        None => return None,
    };
    if exec.is_empty() {
        return None;
    }
    Some(DesktopEntry {
        name,
        exec,
        icon,
        categories,
        path: path.to_path_buf(),
        working_dir,
    })
}

/// A value of a desktop file, its escapes undone (`\s`, `\n`, `\t`, `\r`, `\\`). Before anything
/// else is read in it: a quoted argument of `Exec` has escapes of its own under these, so that
/// what a program is to be given as `"$HOME"` stands in the file as `"\\$HOME"`.
pub fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// The words of an `Exec` value ([`unescape`]d), field codes and all.
///
/// The specification has double quotes, with a backslash before a quote, a backtick, a dollar
/// sign and a backslash inside them. What it leaves out and every desktop reads all the same (GLib
/// and KDE both as a shell's quoting) is read here too, since the entries are written for them:
/// single quotes (`sh -c 'one; two'`), and a backslash outside quotes, which Wine's entries are
/// full of (`C:\\Program\ Files`).
pub fn split_exec(exec: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, c) if c.is_whitespace() => words.extend(word.take()),
            (None, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (Some(q), c) if c == q => quote = None,
            (None, '\\') => word.get_or_insert_default().extend(chars.next()),
            (Some('"'), '\\') => {
                let escaped = chars.next_if(|c| matches!(c, '"' | '`' | '$' | '\\'));
                word.get_or_insert_default().push(escaped.unwrap_or('\\'));
            }
            (_, c) => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

/// The command line an `Exec` value ([`unescape`]d) comes to with no file to open: its field codes
/// filled in, and Flatpak's file-forwarding markers taken out. Written so that
/// [`crate::split_command`] reads it back as the words they are.
///
/// `%f`, `%F`, `%u` and `%U` stand for the files being opened, and an argument that was only that
/// goes: left in, the app is launched with a literal `%U` as its first argument, or with an empty
/// one, which some handle and others refuse to start over. The rest say something whether or not
/// there is a file: `%c` the application's name, `%k` where its entry is, `%i` its icon.
///
/// Flatpak wraps its forwarded arguments in `@@u … @@` — Google Chrome's entry on this machine
/// reads `… com.google.Chrome @@u %U @@`. Removing only the `%U` leaves `@@u` and `@@` behind
/// as literal arguments, which is not a syntax `flatpak run` accepts. The app never starts and
/// the launcher shows no error, because the failure is inside the child.
pub fn command_line(exec: &str, name: &str, icon: Option<&str>, path: &Path) -> String {
    let mut words: Vec<String> = Vec::new();
    for word in split_exec(exec) {
        // `@@`, `@@u`, `@@f` and friends only ever delimit forwarded files, and there are none.
        if word.starts_with("@@") && word.len() <= 3 {
            continue;
        }
        if word == "%i" {
            if let Some(icon) = icon.filter(|i| !i.is_empty()) {
                words.extend(["--icon".to_string(), icon.to_string()]);
            }
            continue;
        }
        let mut text = String::with_capacity(word.len());
        let mut code = false;
        let mut chars = word.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                text.push(c);
                continue;
            }
            code = true;
            match chars.next() {
                Some('%') => text.push('%'),
                Some('c') => text.push_str(name),
                Some('k') => text.push_str(&path.to_string_lossy()),
                _ => {}
            }
        }
        if !(code && text.is_empty()) {
            words.push(text);
        }
    }
    words.iter().map(|w| quoted(w)).collect::<Vec<_>>().join(" ")
}

/// A word as [`crate::split_command`] reads it back: as it is, or quoted where it must be.
fn quoted(word: &str) -> String {
    if !word.is_empty() && !word.contains(|c: char| c.is_whitespace() || c == '"') {
        return word.to_string();
    }
    format!("\"{}\"", word.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The icon file for a window, given the application id it reports over Wayland.
///
/// An app id is not an icon name, and the relationship between them is a convention rather
/// than a rule, so this is a ladder of increasingly expensive guesses:
///
/// 1. the app id as an icon name — `org.kde.dolphin` is both, for most modern KDE apps;
/// 2. the desktop entry whose filename is the app id, and whatever `Icon=` it names — this is
///    the association the freedesktop spec actually endorses;
/// 3. the last dot-separated piece — `org.gnome.TextEditor` becomes `TextEditor` — which
///    catches older applications whose icon is named after the binary.
///
/// The order matters for cost as much as for correctness: step 2 reads every desktop file on
/// the machine, and doing that while a window is opening is a visible hitch. Most windows are
/// answered by step 1 without touching the disk beyond the icon theme.
///
/// `None` is an ordinary answer. A dialog, or anything launched from a terminal, may report an
/// app id that belongs to no installed application.
pub fn icon_for_app(app_id: &str) -> Option<PathBuf> {
    if app_id.is_empty() {
        return None;
    }
    if let Some(path) = crate::icons::resolve(app_id) {
        return Some(path);
    }
    let wanted = app_id.to_lowercase();
    let entry = scan().into_iter().find(|e| {
        e.path
            .file_stem()
            .map(|s| s.to_string_lossy().to_lowercase() == wanted)
            .unwrap_or(false)
    });
    if let Some(icon) = entry.and_then(|e| e.icon) {
        if let Some(path) = crate::icons::resolve(&icon) {
            return Some(path);
        }
    }
    app_id
        .rsplit('.')
        .next()
        .filter(|tail| *tail != app_id)
        .and_then(crate::icons::resolve)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_desktops_own_menu_of_spatiands_apps_is_not_the_rooms() {
        let entry = "[Desktop Entry]\nType=Application\nName=SpatiReel\nExec=spatireel\nCategories=X-Spatiand;\n";
        assert!(parse(entry, Path::new("id.prasetya.spatiand.spatireel.desktop")).is_none());
    }

    use super::*;

    fn p() -> PathBuf {
        PathBuf::from("/tmp/test.desktop")
    }

    /// `Path`: the folder a program is to be started in. Read from the main group alone, and an
    /// empty one is none.
    #[test]
    fn the_folder_an_entry_is_to_be_started_in_is_read() {
        let entry = |more: &str| parse(&format!("[Desktop Entry]\nType=Application\nName=Old Game\nExec=./game\n{more}"), &p()).unwrap();
        assert_eq!(entry("Path=/opt/old game\n").working_dir, Some(PathBuf::from("/opt/old game")));
        assert_eq!(entry("Path=\n").working_dir, None);
        assert_eq!(entry("").working_dir, None);
        assert_eq!(entry("[Desktop Action Other]\nPath=/elsewhere\n").working_dir, None);
    }

    /// **An application with `DBusActivatable` and no `Exec` is listed**, and started over the bus by the
    /// name its file has: the specification asks for `Exec` only of the others, and it was left out.
    #[test]
    fn an_application_the_bus_starts_is_listed() {
        let dir = std::env::temp_dir().join(format!("spatiand-by-the-bus-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let entry = |file: &str, more: &str| std::fs::write(dir.join(file), format!("[Desktop Entry]\nType=Application\nName={file}\n{more}")).unwrap();
        entry("org.example.Only-Bus.desktop", "DBusActivatable=true\n");
        entry("org.example.Both.desktop", "DBusActivatable=true\nExec=both --new\n");
        entry("org.example.Neither.desktop", "DBusActivatable=false\n");
        entry("no name of the bus.desktop", "DBusActivatable=true\n");
        let found = scan_in(&[dir.clone()]);
        std::fs::remove_dir_all(&dir).unwrap();
        let of = |name: &str| found.iter().find(|e| e.name == format!("{name}.desktop"));
        assert_eq!(of("org.example.Both").map(|e| (e.exec.as_str(), e.started_by_the_bus())), Some(("both --new", false)));
        assert!(of("org.example.Neither").is_none() && of("no name of the bus").is_none());
        let by_bus = of("org.example.Only-Bus");
        if is_there("gapplication") {
            assert_eq!(by_bus.map(|e| (e.exec.as_str(), e.started_by_the_bus())), Some(("gapplication launch org.example.Only-Bus", true)));
        } else {
            assert!(by_bus.is_none(), "nothing here can start it");
        }
    }

    #[test]
    fn parses_an_ordinary_entry() {
        let text = "[Desktop Entry]\n\
                    Type=Application\n\
                    Name=Firefox\n\
                    Exec=/usr/lib/firefox/firefox %u\n\
                    Icon=firefox\n";
        let e = parse(text, &p()).expect("should parse");
        assert_eq!(e.name, "Firefox");
        assert_eq!(e.exec, "/usr/lib/firefox/firefox");
        assert_eq!(e.icon.as_deref(), Some("firefox"));
    }

    #[test]
    fn categories_are_split_on_semicolons() {
        // The trailing semicolon is idiomatic in these files and must not become an empty
        // category, which would show up in a launcher as a nameless group.
        let text = "[Desktop Entry]\nType=Application\nName=A\nExec=a\n\
                    Categories=Network;WebBrowser;\n";
        let e = parse(text, &p()).unwrap();
        assert_eq!(e.categories, vec!["Network", "WebBrowser"]);
    }

    #[test]
    fn an_entry_with_no_categories_is_still_valid() {
        let text = "[Desktop Entry]\nType=Application\nName=A\nExec=a\n";
        assert!(parse(text, &p()).unwrap().categories.is_empty());
    }

    #[test]
    fn field_codes_are_filled_in_or_removed_but_literal_percents_survive() {
        assert_eq!(line("app %U"), "app");
        assert_eq!(line("app %f --flag"), "app --flag");
        assert_eq!(line("app -c 50%%"), "app -c 50%");
        assert_eq!(line("app %d %D %n %N %v %m"), "app", "the deprecated ones");
        // A trailing bare % must not panic or swallow the command.
        assert_eq!(line("app %"), "app");
        // What a code says without a file is said: an option is not left without its value.
        assert_eq!(line("app -caption %c %i --from %k"), "app -caption \"An App\" --icon an-app --from /tmp/test.desktop");
        // One in quotes for nothing is no argument, not an empty one.
        assert_eq!(line(r#"app "%u""#), "app");
        assert_eq!(line(r#"app "" --x"#), r#"app "" --x"#, "one that is empty in the entry is one");
    }

    /// The command line of an entry with this `Exec` as it stands in the file.
    fn line(exec: &str) -> String {
        let text = format!("[Desktop Entry]\nType=Application\nName=An App\nIcon=an-app\nExec={exec}\n");
        parse(&text, &p()).unwrap().exec
    }

    /// What the program is given, from the file's `Exec` to its arguments.
    fn given(exec: &str) -> Vec<String> {
        crate::split_command(&line(exec))
    }

    #[test]
    fn a_program_is_given_the_arguments_its_entry_says() {
        // The specification's two levels: `\\\\` in the file is `\\` in the value is `\` for the program.
        assert_eq!(given(r#"sh -c "echo \\"hi\\" > \\$HOME/x""#), ["sh", "-c", r#"echo "hi" > $HOME/x"#]);
        assert_eq!(given(r#"app "C:\\\\Games\\\\a b.exe""#), ["app", r"C:\Games\a b.exe"]);
        // Spaces in quotes are the argument's own, and a code in them is filled in.
        assert_eq!(given(r#"sh -c "cd  \\"%k\\"/..  &&  ./run""#), ["sh", "-c", r#"cd  "/tmp/test.desktop"/..  &&  ./run"#]);
        // As GLib and KDE read them: single quotes, and Wine's backslashes outside any.
        assert_eq!(given("sh -c 'one; \"two\"'"), ["sh", "-c", "one; \"two\""]);
        assert_eq!(given(r#"env WINEPREFIX="/home/me/.wine" wine C:\\\\Start\\ Menu\\\\Foo.lnk"#), ["env", "WINEPREFIX=/home/me/.wine", "wine", r"C:\Start Menu\Foo.lnk"]);
        // Cut off in the middle of a quote, or on a backslash: what there is.
        assert_eq!(given(r#"app "one two"#), ["app", "one two"]);
        assert_eq!(given(r"app one\"), ["app", "one"]);
    }

    /// Words of every kind of character, written as the specification says to write them, come
    /// back as they were.
    #[test]
    fn whatever_an_entry_quotes_reaches_the_program() {
        let mut dice = 0x2545_F491_4F6C_DD1Du64;
        let mut next = |n: u64| {
            dice ^= dice << 13;
            dice ^= dice >> 7;
            dice ^= dice << 17;
            dice % n
        };
        const LETTERS: &[char] = &['a', ' ', '\t', '"', '\'', '\\', '$', '`', '%', '\n', '@', '=', ';', 'é', '日', '-'];
        for _ in 0..20_000 {
            let words: Vec<String> = (0..1 + next(4)).map(|i| if i == 0 { "app".to_string() } else { (0..next(7)).map(|_| LETTERS[next(16) as usize]).collect() }).collect();
            let exec: Vec<String> = words
                .iter()
                .map(|w| {
                    let mut out = String::new();
                    for c in w.chars() {
                        match c {
                            '"' | '`' | '$' | '\\' => out.extend(['\\', c]),
                            '%' => out.push_str("%%"),
                            c => out.push(c),
                        }
                    }
                    format!("\"{out}\"")
                })
                .collect();
            let value = exec.join(" ").replace('\\', "\\\\").replace('\n', "\\n").replace('\t', "\\t");
            let wanted: Vec<String> = words.iter().filter(|w| !(w.starts_with("@@") && w.len() <= 3)).cloned().collect();
            assert_eq!(given(&value), wanted, "{value}");
        }
    }

    #[test]
    fn flatpak_file_forwarding_markers_are_removed() {
        // Verbatim from this machine's Google Chrome entry. Dropping only the %U leaves `@@u`
        // and `@@` as arguments, which `flatpak run` rejects -- and the launcher cannot see
        // that, because the failure happens inside the child after a successful spawn.
        let exec = "/usr/bin/flatpak run --branch=stable --arch=x86_64 \
--command=/app/bin/chrome --file-forwarding com.google.Chrome @@u %U @@";
        let cleaned = line(exec);
        assert!(!cleaned.contains("@@"), "markers survived: {cleaned}");
        assert!(cleaned.ends_with("com.google.Chrome"), "got {cleaned}");
    }

    #[test]
    fn an_argument_that_merely_starts_with_at_signs_is_kept() {
        // The markers are short and standalone; a real argument is not.
        assert_eq!(line("app @@userdata"), "app @@userdata");
    }

    #[test]
    fn entries_that_ask_not_to_be_shown_are_not_shown() {
        // This is the difference between a launcher and a directory listing. Without it the
        // home screen fills with MIME handlers, URL protocol stubs and settings modules.
        for flag in ["NoDisplay=true", "Hidden=true", "NoDisplay=True"] {
            let text =
                format!("[Desktop Entry]\nType=Application\nName=Hidden\nExec=/bin/true\n{flag}\n");
            assert!(parse(&text, &p()).is_none(), "{flag} should hide the entry");
        }
    }

    #[test]
    fn terminal_applications_are_left_out() {
        // There is no terminal in a spatial session, so a terminal app launches into nothing
        // and looks like a broken icon.
        let text = "[Desktop Entry]\nType=Application\nName=htop\nExec=htop\nTerminal=true\n";
        assert!(parse(text, &p()).is_none());
    }

    #[test]
    fn non_applications_are_left_out() {
        let text = "[Desktop Entry]\nType=Link\nName=Somewhere\nURL=https://example.invalid\n";
        assert!(parse(text, &p()).is_none());
    }

    #[test]
    fn an_entry_with_no_exec_is_not_launchable() {
        let text = "[Desktop Entry]\nType=Application\nName=Broken\n";
        assert!(parse(text, &p()).is_none());
    }

    #[test]
    fn only_the_main_group_is_read() {
        // Action groups carry their own Name and Exec. Reading them gives you the app's
        // "New Private Window" command under the app's own name, which launches the wrong
        // thing in a way nobody would suspect the parser for.
        let text = "[Desktop Entry]\n\
                    Type=Application\n\
                    Name=Firefox\n\
                    Exec=/usr/bin/firefox\n\
                    Actions=new-window;\n\
                    \n\
                    [Desktop Action new-window]\n\
                    Name=Open a New Window\n\
                    Exec=/usr/bin/firefox --new-window\n";
        let e = parse(text, &p()).expect("should parse");
        assert_eq!(e.name, "Firefox");
        assert_eq!(e.exec, "/usr/bin/firefox");
    }

    #[test]
    fn localised_names_do_not_override_the_plain_one() {
        // `Name[de]` sorts after `Name`, so a naive parser ends up showing German to everyone.
        let text = "[Desktop Entry]\n\
                    Type=Application\n\
                    Name=Files\n\
                    Name[de]=Dateien\n\
                    Name[fr]=Fichiers\n\
                    Exec=/usr/bin/files\n";
        assert_eq!(parse(text, &p()).unwrap().name, "Files");
    }

    #[test]
    fn comments_and_blank_lines_are_ignored() {
        let text = "# a comment\n\n[Desktop Entry]\n# another\nType=Application\nName=A\nExec=a\n";
        assert!(parse(text, &p()).is_some());
    }

    fn machine(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("spatiand-entries-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(dir: &Path, file: &str, name: &str, more: &str) {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("[Desktop Entry]\nType=Application\nName={name}\nExec=true %U\n{more}")).unwrap();
    }

    fn names(dirs: &[PathBuf]) -> Vec<String> {
        scan_in(dirs).into_iter().map(|e| e.name).collect()
    }

    #[test]
    fn an_entry_in_a_folder_of_its_own_is_an_application_too() {
        let dir = machine("folders");
        let (user, system) = (dir.join("user"), dir.join("system"));
        write(&user, "wine/Programs/Foo/Foo.desktop", "Foo", "");
        write(&user, "kde-hidden.desktop", "Hidden here", "NoDisplay=true\n");
        write(&system, "top.desktop", "Top", "");
        write(&system, "kde/view.desktop", "View", "");
        // The same id, one in a folder and one not: the user's hides it.
        write(&system, "kde/hidden.desktop", "Hidden there", "");
        // Links back to where it is, two of them: gone round once.
        std::os::unix::fs::symlink(".", system.join("again")).unwrap();
        std::os::unix::fs::symlink("..", system.join("kde/up")).unwrap();
        let started = std::time::Instant::now();
        assert_eq!(names(&[user, system]), ["Foo", "Top", "View"]);
        assert!(started.elapsed().as_secs() < 5);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn whatever_is_under_the_name_of_an_entry_the_others_are_listed() {
        let dir = machine("odd");
        write(&dir, "good.desktop", "Good", "");
        // A name in Latin-1 for another language.
        std::fs::write(dir.join("old.desktop"), b"[Desktop Entry]\nType=Application\nName=Old\nName[fr]=Vid\xe9o\nExec=true\n").unwrap();
        // A pipe nobody writes to, a file with no end, a folder, a link to nothing and one to itself.
        let pipe = std::ffi::CString::new(dir.join("pipe.desktop").to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        std::os::unix::fs::symlink("/dev/zero", dir.join("zero.desktop")).unwrap();
        std::fs::create_dir(dir.join("folder.desktop")).unwrap();
        std::os::unix::fs::symlink("nothing", dir.join("gone.desktop")).unwrap();
        std::os::unix::fs::symlink("self.desktop", dir.join("self.desktop")).unwrap();
        let (tell, told) = std::sync::mpsc::channel();
        let at = dir.clone();
        std::thread::spawn(move || tell.send(names(&[at])));
        assert_eq!(told.recv_timeout(std::time::Duration::from_secs(10)).expect("waited on"), ["Good", "Old"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_program_that_is_not_installed_has_no_icon_here() {
        let dir = machine("tryexec");
        write(&dir, "a.desktop", "Here", "TryExec=sh\n");
        write(&dir, "b.desktop", "Here too", "TryExec=/bin/sh\n");
        write(&dir, "c.desktop", "Gone", "TryExec=/no/such/program\n");
        write(&dir, "d.desktop", "Gone too", "TryExec=no-such-program-anywhere\n");
        assert_eq!(names(&[dir.clone()]), ["Here", "Here too"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_entry_for_another_desktop_alone_is_not_the_rooms() {
        // The Deck's session says it is Spatiand and, failing that, KDE.
        let deck = |only, not| shown_in("Spatiand:KDE", only, not);
        assert!(deck(None, None) && deck(Some("KDE;"), None) && deck(Some("GNOME;KDE;"), None));
        assert!(!deck(Some("GNOME;Unity;"), None) && !deck(None, Some("KDE;")));
        assert!(deck(None, Some("GNOME;")) && deck(Some("Spatiand;"), Some("KDE;")));
        // One that does not say what it is.
        assert!(shown_in("", Some("GNOME;"), None) && shown_in("", None, Some("KDE;")));
    }

    #[test]
    fn scanning_a_missing_directory_is_empty_not_an_error() {
        // Half the XDG_DATA_DIRS entries do not exist on any given machine.
        let dirs = vec![
            PathBuf::from("/nonexistent-a"),
            PathBuf::from("/nonexistent-b"),
        ];
        assert!(scan_in(&dirs).is_empty());
    }

    #[test]
    fn the_search_path_puts_the_users_own_entries_first() {
        let dirs = search_directories();
        assert!(!dirs.is_empty());
        assert!(
            dirs[0].ends_with("applications"),
            "first entry should be a user applications dir, got {:?}",
            dirs[0]
        );
    }
}
