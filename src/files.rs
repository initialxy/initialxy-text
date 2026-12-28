//! Small, bounded filesystem helpers.
//!
//! Directory listing is deliberately limited to one level. It is used by
//! Quick Open and must never become a recursive workspace scan.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Refuse files larger than this: `Load` is a short, bounded job,
/// and a multi-hundred-MB file would block find/preview behind it.
pub const MAX_LOAD_BYTES: u64 = 32 * 1024 * 1024;

fn check_load_size(path: &Path) -> std::io::Result<()> {
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_LOAD_BYTES) {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "file is larger than the {} MiB load limit",
                MAX_LOAD_BYTES / (1024 * 1024)
            ),
        ))
    } else {
        Ok(())
    }
}

/// Load a text file without touching editor or GTK state.
pub fn load(path: &Path) -> std::io::Result<String> {
    check_load_size(path)?;
    std::fs::read_to_string(path)
}

/// Load a text file, replacing invalid UTF-8 bytes with U+FFFD.
/// Only used as a fallback after `load` fails with `InvalidData`:
/// the caller must tell the user the bytes were altered.
pub fn load_lossy(path: &Path) -> std::io::Result<String> {
    check_load_size(path)?;
    let bytes = std::fs::read(path)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Read a file's modification time for external-change checks.
pub fn modified_time(path: &Path) -> std::io::Result<SystemTime> {
    std::fs::metadata(path).and_then(|metadata| metadata.modified())
}

/// Make a path absolute without accessing the filesystem. Relative paths
/// are resolved against the process working directory, and `.`/`..`
/// components are normalized lexically (symlinks are deliberately not
/// resolved).
pub fn absolute_path(path: &Path) -> PathBuf {
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    normalize_path(&path)
}

/// Return `path` relative to `base`, using `..` when the paths share only
/// part of their ancestry. Both paths are made absolute first. If a path
/// cannot be made absolute (for example, the working directory is
/// unavailable), the path is returned instead.
pub fn relative_path(path: &Path, base: &Path) -> PathBuf {
    let path = absolute_path(path);
    let base = absolute_path(base);
    if !path.is_absolute() || !base.is_absolute() {
        return path;
    }

    let path_components: Vec<_> = path.components().collect();
    let base_components: Vec<_> = base.components().collect();
    let mut common = 0;
    while common < path_components.len()
        && common < base_components.len()
        && path_components[common] == base_components[common]
    {
        common += 1;
    }

    let mut relative = PathBuf::new();
    for component in &base_components[common..] {
        if matches!(component, std::path::Component::Normal(_)) {
            relative.push("..");
        }
    }
    for component in &path_components[common..] {
        relative.push(component.as_os_str());
    }
    if relative.as_os_str().is_empty() {
        relative.push(".");
    }
    relative
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if normalized.file_name().is_some() {
                    normalized.pop();
                } else if !path.is_absolute() {
                    normalized.push("..");
                }
            }
            _ => normalized.push(component.as_os_str()),
        }
    }
    normalized
}

/// Atomically replace a text file using a sibling temporary file.
/// The caller remains responsible for editor dirty/mtime bookkeeping.
/// The temp name is unique per call (pid + counter) so concurrent
/// saves never clobber each other or a pre-existing `*.tmp` file;
/// an existing destination's file mode is preserved across the
/// rename (rename alone would reset it to the umask default).
pub fn save_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let stem = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "untitled".into());
    let tmp = path.with_file_name(format!(
        "{stem}.tmp.{}.{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        std::fs::write(&tmp, text)?;
        #[cfg(unix)]
        if let Ok(metadata) = std::fs::metadata(path) {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(metadata.mode()))?;
        }
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// List one directory level, directories first and then files, each sorted
/// case-insensitively by name. Dotfiles and hidden directories are included.
pub fn list_dir_entries(dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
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
