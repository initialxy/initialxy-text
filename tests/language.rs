use initialxy_text::language::languages;
use initialxy_text::language::*;
use std::path::Path;

#[test]
fn registry_lookups_and_names() {
    // (filename, expected id) — case-insensitive, aliases included.
    for (name, expected) in [
        ("a.py", Some("python3")),
        ("A.PY", Some("python3")),
        ("a.js", Some("js")),
        ("a.mjs", Some("js")),
        ("a.tsx", Some("js")),
        ("a.c++", Some("cpp")),
        ("a.h", Some("c")),
        ("a.hpp", Some("cpp")),
        ("a.cs", Some("c-sharp")),
        ("Main.JAVA", Some("java")),
        ("a.kt", Some("kotlin")),
        ("a.rs", Some("rust")),
        ("a.sh", Some("sh")),
        ("a.html", Some("html")),
        ("a.sql", Some("sql")),
        ("a.xml", Some("xml")),
        ("a.xsd", Some("xml")),
        ("a.md", Some("markdown")),
        ("a.markdown", Some("markdown")),
        ("a.json", Some("json")),
        ("A.JSONL", Some("json")),
        ("a.yaml", Some("yaml")),
        ("a.yml", Some("yaml")),
        ("a.toml", Some("toml")),
        ("a.php", Some("php")),
        ("a.swift", Some("swift")),
        ("a.rb", Some("ruby")),
        ("a.jsx", Some("jsx")),
        ("a.tf", Some("terraform")),
        // No extension, dotfile, unknown.
        ("README", None),
        (".gitignore", None),
        ("a.txt", None),
        ("a.unknownext", None),
    ] {
        assert_eq!(language_for_path(Path::new(name)), expected, "{name}");
    }
    // Special filenames and shebangs.
    for (name, expected) in [
        ("Makefile", Some("makefile")),
        ("Dockerfile", Some("docker")),
        ("CMakeLists.txt", Some("cmake")),
        ("Rakefile", Some("ruby")),
        ("a.py", Some("python3")),
    ] {
        assert_eq!(language_for_filename(name), expected, "{name}");
    }
    for (shebang, expected) in [
        ("#!/usr/bin/env python3\n", Some("python3")),
        ("#!/bin/bash\n", Some("sh")),
        ("#!/usr/bin/env node\n", Some("js")),
        ("#!/usr/bin/java\n", Some("java")),
        ("#!/usr/bin/env kotlin\n", Some("kotlin")),
        ("#!/usr/bin/env ruby\n", Some("ruby")),
        ("#!/usr/bin/env perl\n", Some("perl")),
        ("#!/usr/bin/env php\n", Some("php")),
        ("#!/usr/bin/env lua\n", Some("lua")),
        ("no shebang here\n", None),
        ("", None),
        ("#!\n", None),
    ] {
        assert_eq!(language_for_shebang(shebang), expected, "{shebang}");
    }
    // The name list derives from the same table, with Plain Text first.
    let names = language_names();
    assert_eq!(names[0], ("Plain Text", ""));
    assert_eq!(names.len(), languages().len() + 1);
    assert!(names.contains(&("JSON", "json")));
    assert!(names.contains(&("TypeScript", "js")));
    for lang in languages() {
        assert!(names.contains(&(lang.name, lang.id)));
    }
}

#[test]
fn registry_aliases_resolve_consistently() {
    for lang in languages() {
        for alias in lang.markdown_aliases {
            assert_eq!(
                markdown_language_id(alias),
                Some(lang.id),
                "Markdown alias {alias} for {} ({})",
                lang.name,
                lang.id
            );
        }
        for filename in lang.filenames {
            assert_eq!(
                language_for_filename(filename),
                Some(lang.id),
                "filename {filename} for {} ({})",
                lang.name,
                lang.id
            );
        }
        for shebang in lang.shebangs {
            let text = format!("#!/usr/bin/env {shebang}\n");
            assert_eq!(
                language_for_shebang(&text),
                Some(lang.id),
                "shebang {shebang} for {} ({})",
                lang.name,
                lang.id
            );
        }
    }
}

#[test]
fn every_visible_spec_has_an_editor_entry() {
    for (name, contents) in initialxy_text::lang_specs::SPECS {
        if contents.contains("hidden=\"true\"") {
            continue;
        }
        let id = contents
            .split("<language id=\"")
            .nth(1)
            .and_then(|rest| rest.split('\"').next())
            .expect("language id");
        assert!(
            languages().iter().any(|lang| lang.id == id),
            "{name} ({id}) is bundled but not registered"
        );
    }
}

#[test]
fn markdown_registry() {
    // Every language resolves by name, id, and extension; plus aliases.
    for lang in languages() {
        for alias in [lang.name, lang.id] {
            assert!(
                markdown_language_id(alias).is_some(),
                "missing Markdown alias for {} ({})",
                lang.name,
                lang.id
            );
        }
        for extension in lang.exts {
            assert_eq!(
                markdown_language_id(extension),
                Some(lang.id),
                "wrong Markdown alias for {extension}"
            );
        }
    }
    for (alias, expected) in [
        ("csharp", "c-sharp"),
        ("objectivec", "objc"),
        ("vb", "vbnet"),
        ("dockerfile", "docker"),
        ("cmakelists.txt", "cmake"),
        ("typescript", "js"),
    ] {
        assert_eq!(markdown_language_id(alias), Some(expected));
    }
    // Curated keywords: present where expected, absent where they
    // would leak from another language.
    fn has_keyword(lang: &str, keyword: &str) -> bool {
        markdown_keywords(lang)
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(keyword))
    }
    for (lang, keyword) in [
        ("php", "echo"),
        ("ruby", "def"),
        ("swift", "func"),
        ("typescript", "interface"),
        ("typescript", "async"),
        ("jsx", "async"),
        ("cpp", "auto"),
        ("objc", "class"),
        ("go", "map"),
        ("c", "void"),
        ("java", "boolean"),
        ("sql", "select"),
        ("sql", "primary"),
        ("json", "null"),
    ] {
        assert!(
            has_keyword(lang, keyword),
            "missing {keyword} keyword for {lang}"
        );
    }
    for (lang, keyword) in [
        ("python3", "print"),
        ("html", "function"),
        ("toml", "null"),
        ("kotlin", "void"),
    ] {
        assert!(
            !has_keyword(lang, keyword),
            "{keyword} leaked into {lang}'s keyword set"
        );
    }
}

#[test]
fn plain_text_markdown_uses_the_plain_registry_entry() {
    for alias in [
        "",
        "text",
        "txt",
        "plain",
        "plaintext",
        "plain-text",
        "plain text",
        "Plain Text",
    ] {
        assert_eq!(markdown_language_id(alias), Some(""));
        assert!(markdown_keywords(alias).is_empty());
        assert!(!lexical_for_markdown(alias).tokenize);
    }
}

#[test]
fn detect_priority_and_markdown() {
    // Extension wins over shebang.
    assert_eq!(
        detect_language(Some(Path::new("a.py")), "#!/bin/bash\n"),
        Some("python3")
    );
    // Special filename wins over shebang too.
    assert_eq!(
        detect_language(Some(Path::new("Makefile")), "#!/bin/bash\n"),
        Some("makefile")
    );
    // Shebang fallback when extension unknown.
    assert_eq!(
        detect_language(Some(Path::new("script")), "#!/usr/bin/env python3\n"),
        Some("python3")
    );
    assert_eq!(detect_language(None, "#!/bin/sh\n"), Some("sh"));
    assert_eq!(detect_language(None, "plain text"), None);
    assert!(is_markdown(Some(Path::new("x.md"))));
    assert!(is_markdown(Some(Path::new("x.markdown"))));
    assert!(!is_markdown(Some(Path::new("x.txt"))));
    assert!(!is_markdown(None));
    assert!(is_markdown_source(Some(Path::new("x.md")), None));
    assert!(is_markdown_source(
        Some(Path::new("x.txt")),
        Some("Markdown")
    ));
    assert!(!is_markdown_source(Some(Path::new("x.md")), Some("")));
    assert!(!is_markdown_source(Some(Path::new("x.md")), Some("rust")));
}
