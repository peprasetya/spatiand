//! Applications installed into Spatiand: listed with its own, behind the "Spatiand" bubble.
//!
//! Spatiand's own applications are the programs it carries (`crates/spatiand/src/own.rs`). An
//! installed one is a folder in `~/.local/share/spatiand/apps/<id>/` with a manifest,
//! `spatiand-app.toml`, at its top:
//!
//! ```toml
//! id = "spatiquake"              # the folder's name; lowercase letters, digits, '.', '-', '_'
//! name = "SpatiQuake"            # what the launcher shows
//! exec = "spatiquake.sh"         # the program, relative to the folder
//! args = []                      # given to it, before anything else
//! icon = "spatiquake.png"        # relative to the folder; a PNG or an SVG
//! categories = ["Game"]          # freedesktop categories, as a desktop entry has them
//! kind = "vr"                    # "window" (the default) or "vr": it becomes the room
//! version = "0.1.0"              # shown when it is offered for installing
//! ```
//!
//! It arrives as a **`.spatiapp`**: that folder as a gzipped tar, with the manifest at the top
//! or inside one top folder. Installing unpacks it beside the others under a name of its own,
//! checks the manifest and the program, and only then puts it in place, replacing an earlier
//! version of the same id in one rename. A folder with a manifest installs the same way.
//!
//! Nothing here is distribution-shaped: it is the same on the Deck and on any other Linux.

use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

/// The manifest's file name.
pub const MANIFEST: &str = "spatiand-app.toml";
/// The longest a manifest is read. One of a gigabyte packs into a megabyte, and what it says is
/// held whole by the room, which reads it to ask about the package.
const LONGEST_MANIFEST: u64 = 1 << 20;
/// The package's file extension.
pub const EXTENSION: &str = "spatiapp";

/// What an installed application is in the room.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A window among the others.
    #[default]
    Window,
    /// It takes the view: an OpenXR application, which finds Spatiand's runtime through the
    /// session's `XR_RUNTIME_JSON`.
    Vr,
}

/// `spatiand-app.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub exec: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default)]
    pub version: Option<String>,
}

/// An application as it is installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub manifest: Manifest,
    /// Its folder.
    pub dir: PathBuf,
}

impl Installed {
    /// The program to run.
    pub fn program(&self) -> PathBuf {
        self.dir.join(&self.manifest.exec)
    }

    /// The icon, if it has one that is there (in the folder, not reached through a link out of it).
    pub fn icon(&self) -> Option<PathBuf> {
        within(&self.dir, self.manifest.icon.as_ref()?).ok()
    }

    /// The command line, as [`crate::launch`] takes it: every part quoted, since a home folder
    /// may have a space in its name.
    pub fn command(&self) -> String {
        std::iter::once(self.program().to_string_lossy().into_owned())
            .chain(self.manifest.args.iter().cloned())
            .map(|part| quote(&part))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

fn quote(part: &str) -> String {
    format!("\"{}\"", part.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Where installed applications are: `$XDG_DATA_HOME/spatiand/apps`, or
/// `~/.local/share/spatiand/apps`.
pub fn apps_dir() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(data.join("spatiand").join("apps"))
}

/// The installed applications, by name. One whose manifest does not read, or whose program is
/// missing, is left out and said in the log: a half-copied folder is not an application. A folder
/// with no manifest at all is not one either, and is nobody's fault: on the Beam Pro the
/// applications' shared settings are kept in this same folder ([`is_application`]).
pub fn list() -> Vec<Installed> {
    apps_dir().map(|dir| list_in(&dir)).unwrap_or_default()
}

pub fn list_in(dir: &Path) -> Vec<Installed> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<Installed> = entries
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter(|e| e.path().is_dir())
        .filter(|e| is_application(&e.path()))
        .filter_map(|e| match read(&e.path()) {
            Ok(app) if app.manifest.id == e.file_name().to_string_lossy() => Some(app),
            Ok(app) => {
                log::warn!("{}: its manifest says id {:?}; not listed", e.path().display(), app.manifest.id);
                None
            }
            Err(err) => {
                log::warn!("{}: {err}; not listed", e.path().display());
                None
            }
        })
        .collect();
    found.sort_by(|a, b| a.manifest.name.to_lowercase().cmp(&b.manifest.name.to_lowercase()));
    found
}

/// Whether a folder among the installed applications is one: it has a manifest. Anything else
/// there is somebody else's and is neither listed, replaced nor removed. On the Beam Pro it is
/// the applications' shared settings: Android gives the app one folder for its files, the data's
/// home and the settings' are both that one (`spatiand-android`'s `jni.rs`), and so
/// `spatiand/apps` holds the installed applications AND `assistant/`, `spatimesh/` and the rest
/// (`spatiand_app::config::shared`). A package whose id is such a name moved that folder aside
/// and deleted it -- the pals, or SpatiMesh's profiles -- and every look at the list said that
/// `assistant` has no manifest (seen in the phone room's log, 2026-12-23).
pub fn is_application(dir: &Path) -> bool {
    dir.join(MANIFEST).is_file()
}

/// Read and check an application's folder.
pub fn read(dir: &Path) -> Result<Installed, String> {
    let text = manifest_text(&dir.join(MANIFEST)).map_err(|e| format!("no {MANIFEST}: {e}"))?;
    let manifest: Manifest = toml::from_str(&text).map_err(|e| format!("{MANIFEST} does not read: {e}"))?;
    check_id(&manifest.id)?;
    if manifest.name.trim().is_empty() {
        return Err("it has no name".into());
    }
    inside(&manifest.exec).map_err(|e| format!("exec: {e}"))?;
    if let Some(icon) = &manifest.icon {
        inside(icon).map_err(|e| format!("icon: {e}"))?;
    }
    within(dir, &manifest.exec).map_err(|e| format!("its program {e}"))?;
    Ok(Installed { manifest, dir: dir.to_path_buf() })
}

fn manifest_text(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path)?.take(LONGEST_MANIFEST + 1).read_to_string(&mut text)?;
    if text.len() as u64 > LONGEST_MANIFEST {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "it is too long to be one"));
    }
    Ok(text)
}

/// `path` in `dir` as a plain file of the folder's own: not a link, and not reached through a
/// linked folder that leads out of it (an archive's `run` linked to a key would otherwise be made
/// executable, and read, as the application's).
fn within(dir: &Path, path: &str) -> Result<PathBuf, String> {
    let file = dir.join(path);
    let kind = std::fs::symlink_metadata(&file).map_err(|_| format!("{path} is not there"))?;
    if !kind.is_file() {
        return Err(format!("{path} is not a plain file"));
    }
    let (Ok(real), Ok(top)) = (file.canonicalize(), dir.canonicalize()) else {
        return Err(format!("{path} is not there"));
    };
    if !real.starts_with(&top) {
        return Err(format!("{path} is outside the application's folder"));
    }
    Ok(file)
}

fn check_id(id: &str) -> Result<(), String> {
    let ok = !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('.')
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-' | '_'));
    if ok {
        Ok(())
    } else {
        Err(format!("id {id:?} is not lowercase letters, digits, '.', '-' and '_'"))
    }
}

/// A path that stays in the application's folder.
fn inside(path: &str) -> Result<(), String> {
    let p = Path::new(path);
    if path.is_empty() || p.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(format!("{path:?} is not a path inside the application's folder"));
    }
    Ok(())
}

/// Whether a file is offered as an application package, by its name.
pub fn is_package(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
}

/// What a package or folder holds, read without installing it: for asking first.
pub fn inspect(source: &Path) -> Result<Manifest, String> {
    inspect_in(&apps_dir().ok_or("no home folder")?, source)
}

fn inspect_in(dir: &Path, source: &Path) -> Result<Manifest, String> {
    let staging = stage(dir, source)?;
    let result = find_root(&staging.0).and_then(|root| read(&root)).map(|app| app.manifest);
    drop(staging);
    result
}

/// Install a `.spatiapp` (or a folder with a manifest) into [`apps_dir`].
pub fn install(source: &Path) -> Result<Installed, String> {
    install_into(&apps_dir().ok_or("no home folder")?, source)
}

pub fn install_into(dir: &Path, source: &Path) -> Result<Installed, String> {
    let staging = stage(dir, source)?;
    let root = find_root(&staging.0)?;
    let app = read(&root)?;
    make_executable(&within(&root, &app.manifest.exec)?)?;
    let target = dir.join(&app.manifest.id);
    // The old version moves aside and the new one into its place, each one rename, so the
    // launcher never sees a folder half of one and half of the other.
    let aside = dir.join(format!(".old-{}-{}", app.manifest.id, unique()));
    let had_old = target.exists();
    // Only an installed application is replaced ([`is_application`]).
    if had_old && !is_application(&target) {
        return Err(format!("a folder named {} is there already and is no application: it is not replaced", app.manifest.id));
    }
    if had_old {
        std::fs::rename(&target, &aside).map_err(|e| format!("moving the installed version aside: {e}"))?;
    }
    if let Err(e) = std::fs::rename(&root, &target) {
        if had_old {
            let _ = std::fs::rename(&aside, &target);
        }
        return Err(format!("putting it in place: {e}"));
    }
    if had_old {
        let _ = std::fs::remove_dir_all(&aside);
    }
    drop(staging);
    log::info!("installed {} ({}) in {}", app.manifest.name, app.manifest.id, target.display());
    read(&target)
}

/// Remove an installed application.
pub fn uninstall(id: &str) -> Result<(), String> {
    uninstall_from(&apps_dir().ok_or("no home folder")?, id)
}

/// [`uninstall`] in `dir`: only a folder that is an installed application ([`is_application`]).
pub fn uninstall_from(dir: &Path, id: &str) -> Result<(), String> {
    check_id(id)?;
    let dir = dir.join(id);
    if !is_application(&dir) {
        return Err(format!("{}: no application is installed there", dir.display()));
    }
    std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))
}

/// A folder being unpacked into, removed when dropped.
struct Staging(PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn unique() -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{}-{nanos}", std::process::id())
}

/// Put right what an install left that never ended -- the session left, or the power gone, in the
/// middle of it: the package half unpacked, which nobody sees and may be of gigabytes, is removed;
/// a version moved aside for a newer one that did not come goes back. Those of a process that is
/// running are its own.
fn tidy(dir: &Path) {
    // As they are named: `.install-<process>-<time>`, `.old-<id>-<process>-<time>` ([`unique`]).
    let mut left: Vec<(u128, u32, Option<String>, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let (rest, old) = name.strip_prefix(".old-").map(|r| (r, true)).or_else(|| name.strip_prefix(".install-").map(|r| (r, false)))?;
            let mut parts = rest.rsplitn(3, '-');
            let (time, process, id) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next());
            Some((time, process, id.filter(|id| old && check_id(id).is_ok()).map(str::to_string), entry.path()))
        })
        .filter(|(_, process, _, path)| !still_at_it(*process, path))
        .collect();
    // The latest first: of two versions moved aside it is that one that goes back.
    left.sort_by_key(|(time, ..)| std::cmp::Reverse(*time));
    for (_, _, id, path) in left {
        let target = id.map(|id| dir.join(id));
        let back = target.is_some_and(|target| !target.exists() && std::fs::rename(&path, target).is_ok());
        if !back {
            log::info!("removing {}, left by an install that did not end", path.display());
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

/// Whether the process that made `path` may still be using it: it is running, or, where a system
/// does not say (the Mac), it was made within the day.
fn still_at_it(process: u32, path: &Path) -> bool {
    if process == std::process::id() || Path::new("/proc").join(process.to_string()).exists() {
        return true;
    }
    let lately = || std::fs::symlink_metadata(path).and_then(|m| m.modified()).ok().and_then(|at| at.elapsed().ok()).is_none_or(|ago| ago.as_secs() < 86400);
    !Path::new("/proc/self").exists() && lately()
}

/// The package unpacked (or the folder copied) beside the installed applications -- on the same
/// file system, so putting it in place is a rename.
fn stage(dir: &Path, source: &Path) -> Result<Staging, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    tidy(dir);
    let staging = Staging(dir.join(format!(".install-{}", unique())));
    std::fs::create_dir(&staging.0).map_err(|e| format!("{}: {e}", staging.0.display()))?;
    if source.is_dir() {
        copy_dir(source, &staging.0)?;
    } else {
        let file = std::fs::File::open(source).map_err(|e| format!("{}: {e}", source.display()))?;
        unpack(file, &staging.0).map_err(|e| format!("{} does not unpack: {e}", source.display()))?;
    }
    Ok(staging)
}

/// The most a package unpacks to, and the most entries it has: it is unpacked before anyone has
/// said yes to it, so a small file that inflates without end must not fill the disk.
const MOST_BYTES: u64 = 8 << 30;
const MOST_ENTRIES: usize = 100_000;

/// Unpack a gzipped tar into `dst`: only files, folders and links that stay inside it.
fn unpack(file: impl std::io::Read, dst: &Path) -> Result<(), String> {
    unpack_capped(file, dst, MOST_BYTES, MOST_ENTRIES)
}

fn unpack_capped(file: impl std::io::Read, dst: &Path, most_bytes: u64, most_entries: usize) -> Result<(), String> {
    use tar::EntryType;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
    archive.set_preserve_permissions(true);
    let (mut bytes, mut count) = (0u64, 0usize);
    for entry in archive.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        count += 1;
        if count > most_entries {
            return Err(format!("it has more than {most_entries} entries"));
        }
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        match entry.header().entry_type() {
            EntryType::Regular | EntryType::Continuous | EntryType::Directory => {}
            // A word about the whole archive (GNU tar's `--format=pax`, and `git archive`'s with the
            // commit): nothing that is unpacked. Counted below, for it is read.
            EntryType::XGlobalHeader => {}
            EntryType::Symlink => {
                let target = entry.link_name().map_err(|e| e.to_string())?.unwrap_or_default();
                if !stays_inside(&path, &target) {
                    return Err(format!("{} links out of the package", path.display()));
                }
            }
            _ => return Err(format!("{} is neither a file, a folder nor a link inside", path.display())),
        }
        // The entry's own size, which an extended header may give over the one in the header.
        bytes = bytes.saturating_add(entry.size());
        if bytes > most_bytes {
            return Err(format!("it unpacks to more than {} MB", most_bytes >> 20));
        }
        if entry.header().entry_type() == EntryType::XGlobalHeader {
            continue;
        }
        // `..` and absolute paths are refused here, and nothing is written through a link.
        if !entry.unpack_in(dst).map_err(|e| format!("{}: {e}", path.display()))? {
            return Err(format!("{} is outside the package", path.display()));
        }
        // A folder that may not be written in is one nothing more can be unpacked into, and one
        // that is never removed: not after looking, nor by a later version, nor on uninstalling.
        if entry.header().entry_type() == EntryType::Directory {
            writable(&dst.join(&path))?;
        }
    }
    Ok(())
}

/// Make a folder one its owner can write in.
fn writable(folder: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let permissions = std::fs::metadata(folder).map_err(|e| e.to_string())?.permissions();
    if permissions.mode() & 0o700 == 0o700 {
        return Ok(());
    }
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(permissions.mode() | 0o700)).map_err(|e| format!("{}: {e}", folder.display()))
}

/// Whether a link at `at` (a path in the package) to `target` points inside the package.
fn stays_inside(at: &Path, target: &Path) -> bool {
    if target.as_os_str().is_empty() || target.is_absolute() {
        return false;
    }
    let mut depth: i64 = 0;
    for part in at.parent().into_iter().flat_map(|p| p.components()).chain(target.components()) {
        match part {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

/// The manifest at the top, or in the one folder at the top.
fn find_root(staging: &Path) -> Result<PathBuf, String> {
    if staging.join(MANIFEST).is_file() {
        return Ok(staging.to_path_buf());
    }
    let entries: Vec<_> = std::fs::read_dir(staging).map_err(|e| e.to_string())?.flatten().collect();
    if let [only] = entries.as_slice() {
        if only.path().join(MANIFEST).is_file() {
            return Ok(only.path());
        }
    }
    Err(format!("no {MANIFEST} at its top"))
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    for entry in std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?.flatten() {
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_dir() {
            std::fs::create_dir(&dst).map_err(|e| format!("{}: {e}", dst.display()))?;
            copy_dir(&src, &dst)?;
        } else if kind.is_symlink() {
            let target = std::fs::read_link(&src).map_err(|e| e.to_string())?;
            std::os::unix::fs::symlink(target, &dst).map_err(|e| format!("{}: {e}", dst.display()))?;
        } else {
            std::fs::copy(&src, &dst).map_err(|e| format!("{}: {e}", src.display()))?;
        }
    }
    Ok(())
}

fn make_executable(program: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = std::fs::symlink_metadata(program).map_err(|e| e.to_string())?.permissions();
    permissions.set_mode(permissions.mode() | 0o755);
    std::fs::set_permissions(program, permissions).map_err(|e| format!("{}: {e}", program.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("spatiand-installed-{name}-{}", unique()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    const MANIFEST_TEXT: &str = "id = \"quake\"\nname = \"Quake\"\nexec = \"bin/run.sh\"\nargs = [\"-xr\"]\nicon = \"icon.png\"\nkind = \"vr\"\nversion = \"2\"\n";

    /// A package: the files given, under `top` if it is not empty.
    fn package(dir: &Path, top: &str, files: &[(&str, &str)]) -> PathBuf {
        let path = dir.join("app.spatiapp");
        let file = std::fs::File::create(&path).unwrap();
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(file, flate2::Compression::fast()));
        for (name, text) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(text.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            let name = if top.is_empty() { name.to_string() } else { format!("{top}/{name}") };
            builder.append_data(&mut header, name, text.as_bytes()).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap();
        path
    }

    #[test]
    fn a_package_installs_listed_and_runnable() {
        let dir = temp("ok");
        let pkg = package(&dir, "", &[(MANIFEST, MANIFEST_TEXT), ("bin/run.sh", "#!/bin/sh\n"), ("icon.png", "png")]);
        let apps = dir.join("apps");
        let app = install_into(&apps, &pkg).unwrap();
        assert_eq!(app.dir, apps.join("quake"));
        assert_eq!(app.manifest.kind, Kind::Vr);
        assert!(app.command().starts_with('"') && app.command().ends_with(" \"-xr\""));
        use std::os::unix::fs::PermissionsExt;
        assert_ne!(std::fs::metadata(app.program()).unwrap().permissions().mode() & 0o111, 0);
        assert_eq!(list_in(&apps), vec![app]);
        // Nothing left over from unpacking.
        assert_eq!(std::fs::read_dir(&apps).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// On the Beam Pro the applications' shared settings are in the folder of the installed
    /// applications: `assistant/` there is the pals, not an application.
    #[test]
    fn a_folder_that_is_no_application_is_not_listed_replaced_or_removed() {
        let dir = temp("settings");
        let apps = dir.join("apps");
        std::fs::create_dir_all(apps.join("assistant/pals/mira")).unwrap();
        std::fs::write(apps.join("assistant/pals/mira/pal.json"), "{}").unwrap();
        // Not listed, and nothing to say of it.
        assert!(list_in(&apps).is_empty());
        // A package of that id does not take its place.
        let text = MANIFEST_TEXT.replace("\"quake\"", "\"assistant\"");
        let pkg = package(&dir, "", &[(MANIFEST, &text), ("bin/run.sh", "#!/bin/sh\n")]);
        let refused = install_into(&apps, &pkg).unwrap_err();
        assert!(refused.contains("no application"), "{refused}");
        assert!(apps.join("assistant/pals/mira/pal.json").is_file(), "the folder was replaced");
        // Nothing left over from the unpacking, and nothing moved aside.
        assert_eq!(std::fs::read_dir(&apps).unwrap().count(), 1);
        // Nor is it removed as one.
        assert!(uninstall_from(&apps, "assistant").is_err());
        assert!(apps.join("assistant/pals/mira/pal.json").is_file(), "the folder was removed");
        // An application is, as ever.
        let quake = package(&dir, "", &[(MANIFEST, MANIFEST_TEXT), ("bin/run.sh", "#!/bin/sh\n")]);
        install_into(&apps, &quake).unwrap();
        assert_eq!(list_in(&apps).len(), 1);
        uninstall_from(&apps, "quake").unwrap();
        assert!(!apps.join("quake").exists() && apps.join("assistant").is_dir());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_top_folder_is_looked_into() {
        let dir = temp("top");
        let pkg = package(&dir, "Quake-2", &[(MANIFEST, MANIFEST_TEXT), ("bin/run.sh", "#!/bin/sh\n")]);
        let app = install_into(&dir.join("apps"), &pkg).unwrap();
        assert_eq!(app.manifest.id, "quake");
        assert!(app.icon().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn installing_again_replaces_the_old_version() {
        let dir = temp("again");
        let apps = dir.join("apps");
        let old = package(&dir, "", &[(MANIFEST, MANIFEST_TEXT), ("bin/run.sh", "old"), ("stale", "x")]);
        install_into(&apps, &old).unwrap();
        let new = package(&dir, "", &[(MANIFEST, MANIFEST_TEXT), ("bin/run.sh", "new")]);
        let app = install_into(&apps, &new).unwrap();
        assert_eq!(std::fs::read_to_string(app.program()).unwrap(), "new");
        assert!(!app.dir.join("stale").exists());
        assert_eq!(std::fs::read_dir(&apps).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_is_wrong_is_refused_and_leaves_nothing() {
        let dir = temp("bad");
        let apps = dir.join("apps");
        let cases: &[&[(&str, &str)]] = &[
            &[("bin/run.sh", "x")],
            &[(MANIFEST, "id = \"Bad Id\"\nname = \"x\"\nexec = \"run\"\n"), ("run", "x")],
            &[(MANIFEST, "id = \"ok\"\nname = \"x\"\nexec = \"../run\"\n")],
            &[(MANIFEST, "id = \"ok\"\nname = \"x\"\nexec = \"/bin/sh\"\n")],
            &[(MANIFEST, "id = \"ok\"\nname = \"x\"\nexec = \"missing\"\n")],
            &[(MANIFEST, "id = \"ok\"\nname = \"x\"\nexec = \"run\"\nsurprise = 1\n"), ("run", "x")],
        ];
        for files in cases {
            let pkg = package(&dir, "", files);
            assert!(install_into(&apps, &pkg).is_err(), "{files:?}");
        }
        assert_eq!(std::fs::read_dir(&apps).unwrap().count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A package with one link (or hard link) besides the files.
    fn package_with_link(dir: &Path, files: &[(&str, &str)], name: &str, target: &str, kind: tar::EntryType) -> PathBuf {
        let path = dir.join("linked.spatiapp");
        let file = std::fs::File::create(&path).unwrap();
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(file, flate2::Compression::fast()));
        for (name, text) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(text.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_data(&mut header, name, text.as_bytes()).unwrap();
        }
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(kind);
        header.set_size(0);
        header.set_mode(0o777);
        builder.append_link(&mut header, name, target).unwrap();
        builder.into_inner().unwrap().finish().unwrap();
        path
    }

    #[test]
    fn a_program_linked_out_of_the_package_is_refused_and_left_alone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("link");
        let apps = dir.join("apps");
        let secret = dir.join("id_ed25519");
        std::fs::write(&secret, "key").unwrap();
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
        let manifest = "id = \"ok\"\nname = \"x\"\nexec = \"run\"\n";
        let secret_name = secret.to_str().unwrap();
        for kind in [tar::EntryType::Symlink, tar::EntryType::Link] {
            let pkg = package_with_link(&dir, &[(MANIFEST, manifest)], "run", secret_name, kind);
            assert!(inspect_in(&apps, &pkg).is_err(), "{kind:?}");
            assert!(install_into(&apps, &pkg).is_err(), "{kind:?}");
            // Relative, climbing out.
            let pkg = package_with_link(&dir, &[(MANIFEST, manifest)], "run", "../../id_ed25519", kind);
            assert!(install_into(&apps, &pkg).is_err(), "{kind:?}");
        }
        assert_eq!(std::fs::metadata(&secret).unwrap().permissions().mode() & 0o777, 0o600);
        // A link inside the package is unpacked, but is not taken as the program.
        let pkg = package_with_link(&dir, &[(MANIFEST, manifest), ("real", "#!/bin/sh\n")], "run", "real", tar::EntryType::Symlink);
        assert!(install_into(&apps, &pkg).is_err());
        let pkg = package_with_link(&dir, &[(MANIFEST, "id = \"ok\"\nname = \"x\"\nexec = \"real\"\n"), ("real", "#!/bin/sh\n")], "lib.so", "real", tar::EntryType::Symlink);
        let app = install_into(&apps, &pkg).unwrap();
        assert!(app.dir.join("lib.so").is_symlink());
        // A folder whose program is a link out of it, the same.
        let src = dir.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join(MANIFEST), "id = \"other\"\nname = \"x\"\nexec = \"run\"\n").unwrap();
        std::os::unix::fs::symlink(&secret, src.join("run")).unwrap();
        assert!(install_into(&apps, &src).is_err());
        assert_eq!(std::fs::metadata(&secret).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_package_that_inflates_without_end_is_stopped() {
        let dir = temp("bomb");
        let zeros = "\0".repeat(1 << 20);
        let pkg = package(&dir, "", &[(MANIFEST, MANIFEST_TEXT), ("a", &zeros), ("b", &zeros), ("c", &zeros)]);
        let out = dir.join("out");
        std::fs::create_dir(&out).unwrap();
        let open = || std::fs::File::open(&pkg).unwrap();
        assert!(unpack_capped(open(), &out, 2 << 20, 100).unwrap_err().contains("more than"));
        let out2 = dir.join("out2");
        std::fs::create_dir(&out2).unwrap();
        assert!(unpack_capped(open(), &out2, 8 << 20, 3).unwrap_err().contains("entries"));
        let out3 = dir.join("out3");
        std::fs::create_dir(&out3).unwrap();
        unpack_capped(open(), &out3, 8 << 20, 4).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_manifest_without_end_is_not_read_whole() {
        let dir = temp("manifest");
        let long = format!("{MANIFEST_TEXT}#{}", "x".repeat(LONGEST_MANIFEST as usize));
        let pkg = package(&dir, "", &[(MANIFEST, &long), ("bin/run.sh", "#!/bin/sh\n")]);
        let refused = inspect_in(&dir.join("apps"), &pkg).unwrap_err();
        assert!(refused.contains("too long"), "{refused}");
        // One within its length and of one thing in another without end is refused, not the end of us.
        for deep in [format!("id = {}", "[".repeat(200_000)), format!("{} = 1", ["a"; 100_000].join(".")), format!("[{}]", ["a"; 100_000].join("."))] {
            let pkg = package(&dir, "", &[(MANIFEST, &deep), ("bin/run.sh", "#!/bin/sh\n")]);
            assert!(inspect_in(&dir.join("apps"), &pkg).is_err());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_an_extended_header_says_of_a_size_counts() {
        // A header that says nothing and one before it that says two megabytes.
        let dir = temp("pax");
        let path = dir.join("pax.spatiapp");
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(std::fs::File::create(&path).unwrap(), flate2::Compression::fast()));
        builder.append_pax_extensions([("size", (2u64 << 20).to_string().as_bytes())]).unwrap();
        let mut header = tar::Header::new_ustar();
        header.set_path("a").unwrap();
        header.set_size(0);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append(&header, std::io::empty()).unwrap();
        let mut packed = builder.into_inner().unwrap();
        // What it says is there, where the end of the archive was written.
        std::io::Write::write_all(&mut packed, &vec![0u8; 2 << 20]).unwrap();
        packed.finish().unwrap();
        let out = dir.join("out");
        std::fs::create_dir(&out).unwrap();
        let said = unpack_capped(std::fs::File::open(&path).unwrap(), &out, 1 << 20, 100);
        assert!(said.is_err_and(|e| e.contains("more than")), "{:?}", std::fs::metadata(out.join("a")).map(|m| m.len()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// **A package with a word about the whole archive at its start installs** -- GNU tar writes one with
    /// `--format=pax`, `git archive` always -- and it was refused as "neither a file, a folder nor a
    /// link". It is no file of the application's, and counts for what may be unpacked.
    #[test]
    fn a_package_with_a_global_header_installs() {
        let dir = temp("global");
        let path = dir.join("global.spatiapp");
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(std::fs::File::create(&path).unwrap(), flate2::Compression::fast()));
        let word = b"52 comment=25b2c068aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n";
        let mut add = |name: &str, kind, text: &[u8]| {
            let mut header = tar::Header::new_ustar();
            // (As GNU tar names it: a path the archive's own files are refused for.)
            header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
            header.set_entry_type(kind);
            header.set_size(text.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append(&header, text).unwrap();
        };
        add("/tmp/GlobalHead.71.1", tar::EntryType::XGlobalHeader, word);
        add(&format!("quake/{MANIFEST}"), tar::EntryType::Regular, MANIFEST_TEXT.as_bytes());
        add("quake/bin/run.sh", tar::EntryType::Regular, b"#!/bin/sh\n");
        add("quake/icon.png", tar::EntryType::Regular, b"png");
        builder.into_inner().unwrap().finish().unwrap();
        let apps = dir.join("apps");
        let installed = install_into(&apps, &path);
        assert_eq!(installed.as_ref().map(|i| i.manifest.id.as_str()), Ok("quake"), "{:?}", installed.as_ref().err());
        let out = dir.join("out");
        std::fs::create_dir(&out).unwrap();
        assert!(unpack_capped(std::fs::File::open(&path).unwrap(), &out, 10, 100).is_err_and(|e| e.contains("more than")));
        assert!(unpack_capped(std::fs::File::open(&path).unwrap(), &out, 1 << 20, 3).is_err_and(|e| e.contains("more than")));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A package of this manifest, its program and a folder of this mode with a file in it.
    fn package_with_folder(dir: &Path, mode: u32) -> PathBuf {
        let path = dir.join("folder.spatiapp");
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(std::fs::File::create(&path).unwrap(), flate2::Compression::fast()));
        let mut add = |name: &str, kind, mode, text: &str| {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(kind);
            header.set_size(text.len() as u64);
            header.set_mode(mode);
            header.set_cksum();
            builder.append_data(&mut header, name, text.as_bytes()).unwrap();
        };
        add("data", tar::EntryType::Directory, mode, "");
        add("data/map", tar::EntryType::Regular, 0o444, "map");
        add("empty", tar::EntryType::Directory, mode, "");
        add(MANIFEST, tar::EntryType::Regular, 0o444, MANIFEST_TEXT);
        add("bin/run.sh", tar::EntryType::Regular, 0o444, "#!/bin/sh\n");
        builder.into_inner().unwrap().finish().unwrap();
        path
    }

    #[test]
    fn a_package_of_folders_nobody_may_write_in_installs_and_is_removed() {
        let dir = temp("readonly");
        let apps = dir.join("apps");
        for mode in [0o555, 0o000] {
            let pkg = package_with_folder(&dir, mode);
            inspect_in(&apps, &pkg).unwrap();
            assert_eq!(std::fs::read_dir(&apps).unwrap().count(), 0, "nothing is left of having looked");
            install_into(&apps, &pkg).unwrap();
            install_into(&apps, &pkg).unwrap();
            assert_eq!(std::fs::read_to_string(apps.join("quake/data/map")).unwrap(), "map");
            assert_eq!(std::fs::read_dir(&apps).unwrap().count(), 1, "nor of the version before");
            uninstall_from(&apps, "quake").unwrap();
            assert!(!apps.join("quake").exists());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_an_install_that_never_ended_left_is_put_right() {
        let dir = temp("left");
        let apps = dir.join("apps");
        let pkg = package(&dir, "", &[(MANIFEST, MANIFEST_TEXT), ("bin/run.sh", "one")]);
        install_into(&apps, &pkg).unwrap();
        // No process has this number: one past the most there can be.
        let gone = 1u32 << 23;
        // Ended between the old version's move aside and the new one's into its place.
        std::fs::rename(apps.join("quake"), apps.join(format!(".old-quake-{gone}-17"))).unwrap();
        // And others: one unpacking, one that had replaced its application, one still at it, and
        // a folder of somebody else's.
        for (name, file) in [(format!(".install-{gone}-18"), "half"), (format!(".old-quake-{gone}-16"), "older"), (format!(".install-{}-19", std::process::id()), "at it"), (".install-notes".into(), "mine")] {
            std::fs::create_dir(apps.join(&name)).unwrap();
            std::fs::write(apps.join(&name).join(file), "x").unwrap();
        }
        inspect_in(&apps, &pkg).unwrap();
        assert_eq!(std::fs::read_to_string(apps.join("quake/bin/run.sh")).ok().as_deref(), Some("one"), "the application is back, the last there was");
        let mut left: Vec<String> = std::fs::read_dir(&apps).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, [format!(".install-{}-19", std::process::id()), ".install-notes".into(), "quake".into()]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn links_are_judged_by_where_they_lead() {
        assert!(stays_inside(Path::new("lib/libx.so"), Path::new("libx.so.1")));
        assert!(stays_inside(Path::new("top/lib/libx.so"), Path::new("../bin/x")));
        assert!(!stays_inside(Path::new("run"), Path::new("../x")));
        assert!(!stays_inside(Path::new("top/run"), Path::new("../../x")));
        assert!(!stays_inside(Path::new("run"), Path::new("/etc/passwd")));
        assert!(!stays_inside(Path::new("run"), Path::new("")));
    }

    #[test]
    fn a_folder_installs_like_a_package() {
        let dir = temp("folder");
        let src = dir.join("src");
        std::fs::create_dir_all(src.join("bin")).unwrap();
        std::fs::write(src.join(MANIFEST), MANIFEST_TEXT).unwrap();
        std::fs::write(src.join("bin/run.sh"), "#!/bin/sh\n").unwrap();
        let app = install_into(&dir.join("apps"), &src).unwrap();
        assert!(app.program().is_file());
        assert!(src.join(MANIFEST).is_file(), "the source is copied, not moved");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_folder_whose_name_is_not_its_id_is_not_listed() {
        let dir = temp("misnamed");
        let other = dir.join("other");
        std::fs::create_dir_all(other.join("bin")).unwrap();
        std::fs::write(other.join(MANIFEST), MANIFEST_TEXT).unwrap();
        std::fs::write(other.join("bin/run.sh"), "x").unwrap();
        assert!(list_in(&dir).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn packages_are_known_by_name() {
        assert!(is_package(Path::new("/x/SpatiQuake-1.spatiapp")));
        assert!(is_package(Path::new("a.SPATIAPP")));
        assert!(!is_package(Path::new("a.tar.gz")));
    }
}

/// `spatiand-app.toml` as an application's package carries it.
#[cfg(test)]
mod toml_files {
    use super::*;

    #[test]
    fn the_documented_manifest_reads() {
        // The example at the top of this file, as a package would carry it.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/spatiand-app.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        let manifest: Manifest = toml::from_str(&text).unwrap();
        assert_eq!(
            manifest,
            Manifest {
                id: "spatiquake".into(),
                name: "SpatiQuake".into(),
                exec: "spatiquake.sh".into(),
                args: Vec::new(),
                icon: Some("spatiquake.png".into()),
                categories: vec!["Game".into()],
                kind: Kind::Vr,
                version: Some("0.1.0".into()),
            }
        );
        let minimal: Manifest = toml::from_str("id = \"a\"\nname = \"A\"\nexec = \"a\"\n").unwrap();
        assert_eq!((minimal.kind, minimal.icon, minimal.args.len()), (Kind::Window, None, 0));
        assert!(toml::from_str::<Manifest>("id = \"a\"\nname = \"A\"\nexec = \"a\"\nnope = 1\n").is_err());
    }
}
