//! Small, bounded filesystem helpers.
//!
//! Directory listing is deliberately limited to one level. It is used by
//! Quick Open and must never become a recursive workspace scan.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Load a text file without touching editor or GTK state.
pub fn load(path: &Path) -> std::io::Result<String> {
    std::fs::read_to_string(path)
}

/// Read a file's modification time for external-change checks.
pub fn modified_time(path: &Path) -> std::io::Result<SystemTime> {
    std::fs::metadata(path).and_then(|metadata| metadata.modified())
}

/// Atomically replace a text file using a sibling temporary file.
/// The caller remains responsible for editor dirty/mtime bookkeeping.
pub fn save_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_file_name(format!(
        "{}.tmp",
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "untitled".into())
    ));
    let result = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// List one directory level, directories first and then files, each sorted
/// case-insensitively by name. Hidden entries are skipped.
pub fn list_dir_entries(dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            dirs.push(path);
        } else {
            files.push(path);
        }
    }
    let by_name = |a: &PathBuf, b: &PathBuf| {
        a.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase()
            .cmp(
                &b.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase(),
            )
    };
    dirs.sort_by(by_name);
    files.sort_by(by_name);
    dirs.into_iter().chain(files).collect()
}

/// Resolve a Quick Open path expression against `base` (the Quick Open
/// "current directory"), bash-style: a leading `~` expands to the home
/// directory, a leading `/` is absolute, and `.`/`..` are normalized
/// lexically (no filesystem access). An empty expression resolves to `base`.
pub fn resolve_quick_path(base: &Path, expr: &str) -> PathBuf {
    let expr = expr.trim();
    if expr.is_empty() {
        return base.to_path_buf();
    }
    let mut out: Vec<std::ffi::OsString> = Vec::new();
    let mut absolute = false;
    fn push(
        out: &mut Vec<std::ffi::OsString>,
        absolute: &mut bool,
        comp: std::path::Component<'_>,
    ) {
        use std::path::Component;
        match comp {
            Component::RootDir => *absolute = true,
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(name) => out.push(name.to_os_string()),
            Component::Prefix(_) => {}
        }
    }
    if expr == "~" || expr.starts_with("~/") {
        absolute = true;
        if let Some(home) = dirs::home_dir() {
            for comp in home.components() {
                push(&mut out, &mut absolute, comp);
            }
        }
        for comp in Path::new(&expr[1..]).components() {
            push(&mut out, &mut absolute, comp);
        }
    } else if expr.starts_with('/') {
        absolute = true;
        for comp in Path::new(expr).components() {
            push(&mut out, &mut absolute, comp);
        }
    } else {
        for comp in base.components() {
            push(&mut out, &mut absolute, comp);
        }
        for comp in Path::new(expr).components() {
            push(&mut out, &mut absolute, comp);
        }
    }
    let mut path = PathBuf::new();
    if absolute {
        path.push("/");
    }
    for part in out {
        path.push(part);
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolve_quick_path_expands_home_dotdot_and_absolute() {
        let base = Path::new("/home/user/proj/src");
        assert_eq!(
            resolve_quick_path(base, "../lib"),
            PathBuf::from("/home/user/proj/lib")
        );
        assert_eq!(
            resolve_quick_path(base, "./a/./b"),
            PathBuf::from("/home/user/proj/src/a/b")
        );
        assert_eq!(
            resolve_quick_path(base, "/etc/hosts"),
            PathBuf::from("/etc/hosts")
        );
        assert_eq!(resolve_quick_path(base, ""), base);
        if let Some(home) = dirs::home_dir() {
            assert_eq!(resolve_quick_path(base, "~"), home);
            assert_eq!(resolve_quick_path(base, "~/docs"), home.join("docs"));
        }
    }

    #[test]
    fn atomic_save_round_trips_without_temp_file() {
        let root = std::env::temp_dir().join(format!("initialxy-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("document.txt");
        std::fs::write(&path, "old").unwrap();
        save_atomic(&path, "new\n").unwrap();
        assert_eq!(load(&path).unwrap(), "new\n");
        assert!(!path.with_file_name("document.txt.tmp").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn list_dir_entries_one_level_dirs_first() {
        let root = std::env::temp_dir().join(format!("initialxy-listdir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("zeta/nested")).unwrap();
        std::fs::create_dir_all(root.join("Alpha")).unwrap();
        std::fs::write(root.join("zeta/nested/deep.rs"), "").unwrap();
        std::fs::write(root.join("beta.rs"), "").unwrap();
        std::fs::write(root.join("Alpha.rs"), "").unwrap();
        std::fs::write(root.join(".hidden"), "").unwrap();
        std::fs::create_dir_all(root.join(".hdir")).unwrap();

        let names: Vec<String> = list_dir_entries(&root)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["Alpha", "zeta", "Alpha.rs", "beta.rs"]);
        assert!(list_dir_entries(&root.join("missing")).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
