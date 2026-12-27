//! Choosing a TERM that programs will be able to look up.

use std::path::{Path, PathBuf};

pub const NAME: &str = "xterm-cinder";
const FALLBACK: &str = "xterm-256color";

/// The environment that makes `term` work: TERM, and TERMINFO_DIRS if our
/// entry is only found next to the program.
pub fn environment(term: &str) -> Vec<(String, String)> {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let ours = std::env::current_exe().ok().and_then(|exe| {
        let prefix = exe.canonicalize().ok()?.parent()?.parent()?.to_owned();
        Some(prefix.join("share/terminfo"))
    });
    let mut system: Vec<PathBuf> = var("TERMINFO").into_iter().map(Into::into).collect();
    system.extend(var("HOME").map(|home| Path::new(&home).join(".terminfo")));
    let dirs = var("TERMINFO_DIRS");
    system.extend(dirs.iter().flat_map(|d| d.split(':')).map(PathBuf::from));
    system.extend(["/etc/terminfo", "/lib/terminfo", "/usr/share/terminfo"].map(PathBuf::from));
    choose(term, &system, ours.as_deref(), dirs.as_deref())
}

fn choose(
    term: &str,
    system: &[PathBuf],
    ours: Option<&Path>,
    dirs: Option<&str>,
) -> Vec<(String, String)> {
    let set = |term: &str| vec![("TERM".to_owned(), term.to_owned())];
    if term != NAME || system.iter().any(|dir| has_entry(dir)) {
        return set(term);
    }
    match ours.filter(|dir| has_entry(dir)) {
        Some(dir) => {
            let mut env = set(term);
            // An empty entry in the list stands for the usual places.
            let dirs = format!("{}:{}", dirs.unwrap_or_default(), dir.display());
            env.push(("TERMINFO_DIRS".into(), dirs));
            env
        }
        None => set(FALLBACK),
    }
}

/// Entries are filed under their first letter, or on some systems its code.
fn has_entry(dir: &Path) -> bool {
    ["x", "78"]
        .iter()
        .any(|sub| dir.join(sub).join(NAME).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falls_back_when_the_entry_is_missing() {
        let dir = std::env::temp_dir().join(format!("cinder-terminfo-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("x")).unwrap();
        std::fs::write(dir.join("x").join(NAME), "").unwrap();
        let none = PathBuf::from("/nonexistent");
        let get = |term, system: &Path, ours: &Path, dirs| {
            choose(term, &[system.to_owned()], Some(ours), dirs)
                .into_iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
        };
        assert_eq!(get(NAME, &dir, &none, None), ["TERM=xterm-cinder"]);
        assert_eq!(get(NAME, &none, &none, None), ["TERM=xterm-256color"]);
        assert_eq!(get("foot", &none, &none, None), ["TERM=foot"]);
        let dirs = |before: &str| format!("TERMINFO_DIRS={before}:{}", dir.display());
        assert_eq!(get(NAME, &none, &dir, None)[1], dirs(""));
        assert_eq!(get(NAME, &none, &dir, Some("/a"))[1], dirs("/a"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
