use gtk4 as gtk;
use initialxy_text::install_language_specs;
use initialxy_text::lang_specs;

#[test]
fn generated_specs_are_unique_and_complete() {
    // build.rs generates SPECS from data/language-specs/: no
    // duplicates, and every bundled file is present.
    let mut names: Vec<&str> = lang_specs::SPECS.iter().map(|(n, _)| *n).collect();
    assert_eq!(names.len(), 80, "one entry per bundled .lang file");
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), 80, "spec names must be unique");
    assert!(lang_specs::SPECS
        .iter()
        .all(|(_, contents)| !contents.is_empty()));
}

#[gtk::test]
fn language_specs_load() {
    install_language_specs();
    let cache = dirs::cache_dir()
        .unwrap()
        .join("initialxy-text/language-specs");
    let cache = cache.to_string_lossy().into_owned();
    for (name, contents) in lang_specs::SPECS {
        // Hidden files are shared dependencies, not languages offered
        // by the editor. Every user-facing spec must have real styles;
        // a failed load can still return a Language object.
        if contents.contains("hidden=\"true\"") {
            continue;
        }
        let id = contents
            .split("<language id=\"")
            .nth(1)
            .and_then(|rest| rest.split('\"').next())
            .expect("language id");
        let manager = sourceview5::LanguageManager::new();
        manager.set_search_path(&[&cache]);
        let language = manager
            .language(id)
            .unwrap_or_else(|| panic!("{name} ({id}) must resolve"));
        assert!(
            !language.style_ids().is_empty(),
            "{name} ({id}) loaded without styles"
        );
    }
}
