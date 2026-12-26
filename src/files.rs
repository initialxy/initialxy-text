//! Small, bounded filesystem helpers.
//!
//! Directory listing is deliberately limited to one level. It is used by
//! Quick Open and must never become a recursive workspace scan.

use std::path::{Path, PathBuf};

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
