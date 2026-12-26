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

#[cfg(test)]
mod tests {
    use super::*;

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
