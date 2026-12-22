//! The pals' figures SpatiPal has installed, to show a motion on (the owner, 2026-12-17: "any pal
//! models. That installed in the SpatiPal"): each pal's figure by its name, and the figures the
//! buddy put on the one Spatiand comes with (`crate::spati` is its own).
//!
//! Only what a choice needs is read: a pal's `pal.json` for its name and its figure's file (as
//! `crates/spatipal/src/pack.rs` lays a pal out), and the names of the built-in one's figure
//! files. Nothing else of a pal -- who it is, what was said to it, what it keeps -- is opened here.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// A figure that can be chosen: whose it is, in words, and its file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub name: String,
    pub path: PathBuf,
}

/// The largest `pal.json` read for a name.
const MOST_ABOUT: u64 = 1 << 20;

/// The figures installed under SpatiPal's shared folder (`spatiand_app::config::shared()`): each
/// pal's, by its name; then those for the built-in one (`assistant/characters`), by their files'
/// names.
pub fn installed(shared: &Path) -> Vec<Choice> {
    let pals = shared.join("assistant").join("pals");
    let mut out: Vec<Choice> = Vec::new();
    let mut folders: Vec<PathBuf> = std::fs::read_dir(&pals).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    folders.sort();
    for dir in folders {
        let folder = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
        // The built-in one's folder holds its look and its moves, never a pal (pack.rs).
        if folder == "pixel" || folder.starts_with('.') {
            continue;
        }
        let about = dir.join("pal.json");
        if std::fs::metadata(&about).map_or(true, |m| m.len() > MOST_ABOUT) {
            continue;
        }
        let Ok(text) = std::fs::read(&about) else { continue };
        let Ok(v) = serde_json::from_slice::<Value>(&text) else { continue };
        let Some(file) = v.get("figure").and_then(Value::as_str).map(str::trim).filter(|f| !f.is_empty()) else { continue };
        let relative = Path::new(file);
        if relative.components().any(|c| !matches!(c, Component::Normal(_))) {
            continue;
        }
        let path = dir.join(relative);
        if !path.is_file() || !is_figure(&path) {
            continue;
        }
        let name = v.get("name").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty()).unwrap_or(&folder).to_string();
        out.push(Choice { name, path });
    }
    let characters = shared.join("assistant").join("characters");
    let mut own: Vec<PathBuf> = std::fs::read_dir(&characters).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file() && is_figure(p)).collect();
    own.sort();
    for path in own {
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        out.push(Choice { name: format!("Spati ({stem})"), path });
    }
    out
}

fn is_figure(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("glb") || e.eq_ignore_ascii_case("vrm"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pals_are_listed_by_name_with_their_figures() {
        let shared = std::env::temp_dir().join(format!("spatiand-figure-pals-{}", std::process::id()));
        let pals = shared.join("assistant").join("pals");
        for (folder, about) in [
            ("juniper", r#"{"name": "Juniper", "figure": "figure.glb", "persona": "persona.md"}"#),
            ("nofigure", r#"{"name": "Nobody"}"#),
            ("escape", r#"{"name": "Out", "figure": "../juniper/figure.glb"}"#),
            ("pixel", r#"{"name": "Not a pal", "figure": "figure.glb"}"#),
            ("unnamed", r#"{"figure": "body.vrm"}"#),
        ] {
            std::fs::create_dir_all(pals.join(folder)).unwrap();
            std::fs::write(pals.join(folder).join("pal.json"), about).unwrap();
        }
        std::fs::write(pals.join("juniper").join("figure.glb"), b"glTF").unwrap();
        std::fs::write(pals.join("pixel").join("figure.glb"), b"glTF").unwrap();
        std::fs::write(pals.join("unnamed").join("body.vrm"), b"glTF").unwrap();
        std::fs::create_dir_all(shared.join("assistant").join("characters")).unwrap();
        std::fs::write(shared.join("assistant").join("characters").join("Robo.vrm"), b"glTF").unwrap();
        let all = installed(&shared);
        let names: Vec<&str> = all.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Juniper", "unnamed", "Spati (Robo)"]);
        assert_eq!(all[0].path, pals.join("juniper").join("figure.glb"));
        let _ = std::fs::remove_dir_all(&shared);
    }
}
