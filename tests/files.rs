use initialxy_text::files::{list_dir_entries, load, load_lossy, resolve_quick_path, save_atomic};
use std::path::{Path, PathBuf};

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

#[cfg(unix)]
#[test]
fn atomic_save_preserves_existing_mode() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let root = std::env::temp_dir().join(format!("initialxy-mode-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("secret.txt");
    std::fs::write(&path, "old").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    save_atomic(&path, "new\n").unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o600); // MetadataExt::mode
                                                                         // Unique temp names leave no leftovers behind.
    let leftovers: Vec<_> = std::fs::read_dir(&root)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
        .collect();
    assert!(leftovers.is_empty(), "temp files leaked: {leftovers:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn load_lossy_replaces_invalid_utf8() {
    let root = std::env::temp_dir().join(format!("initialxy-lossy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("latin1.txt");
    std::fs::write(&path, b"caf\xe9\n").unwrap();
    assert!(load(&path).is_err());
    assert_eq!(load_lossy(&path).unwrap(), "caf\u{fffd}\n");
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
    assert_eq!(
        names,
        vec![".hdir", "Alpha", "zeta", ".hidden", "Alpha.rs", "beta.rs"]
    );
    assert!(list_dir_entries(&root.join("missing")).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}
