use std::path::Path;

/// Comment marker used by the editor's line-toggle command.
pub fn comment_prefix(language_id: &str) -> &'static str {
    match language_id {
        "python3" | "sh" | "ruby" => "# ",
        "sql" => "-- ",
        "html" | "xml" => "<!-- ",
        _ => "// ",
    }
}

/// One highlightable language: display name, GtkSourceView language
/// id, and the file extensions that select it. This table is the
/// single source of truth for both `language_for_path` and the
/// set-language picker (`language_names`).
struct Lang {
    name: &'static str,
    id: &'static str,
    exts: &'static [&'static str],
}

const LANGS: &[Lang] = &[
    Lang {
        name: "Python",
        id: "python3",
        exts: &["py"],
    },
    Lang {
        name: "JavaScript",
        id: "js",
        exts: &["js", "mjs", "cjs"],
    },
    // TypeScript highlights as JavaScript: GtkSourceView 5 dropped
    // cross-language define-regex refs, so typescript.lang cannot
    // load. JS highlighting covers the bulk of TS syntax.
    Lang {
        name: "TypeScript",
        id: "js",
        exts: &["ts", "tsx", "mts", "cts"],
    },
    Lang {
        name: "Java",
        id: "java",
        exts: &["java"],
    },
    Lang {
        name: "C",
        id: "c",
        exts: &["c", "h"],
    },
    Lang {
        name: "C++",
        id: "cpp",
        exts: &["cpp", "cc", "cxx", "hpp", "hh", "hxx", "c++", "h++"],
    },
    Lang {
        name: "C#",
        id: "c-sharp",
        exts: &["cs"],
    },
    Lang {
        name: "Go",
        id: "go",
        exts: &["go"],
    },
    Lang {
        name: "Rust",
        id: "rust",
        exts: &["rs"],
    },
    Lang {
        name: "Shell",
        id: "sh",
        exts: &["sh", "bash", "zsh"],
    },
    Lang {
        name: "Kotlin",
        id: "kotlin",
        exts: &["kt", "kts"],
    },
    Lang {
        name: "HTML",
        id: "html",
        exts: &["html", "htm"],
    },
    Lang {
        name: "SQL",
        id: "sql",
        exts: &["sql"],
    },
    Lang {
        name: "XML",
        id: "xml",
        exts: &["xml", "xsd", "xsl"],
    },
    Lang {
        name: "Markdown",
        id: "markdown",
        exts: &["md", "markdown"],
    },
    Lang {
        name: "JSON",
        id: "json",
        exts: &["json", "jsonl"],
    },
    Lang {
        name: "YAML",
        id: "yaml",
        exts: &["yaml", "yml"],
    },
    Lang {
        name: "TOML",
        id: "toml",
        exts: &["toml"],
    },
];

/// Extension -> GtkSourceView language id. Language specs are bundled
/// in data/language-specs/ and extracted at startup (Arch's
/// gtksourceview5 package ships none); see src/main.rs.
pub fn language_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    LANGS
        .iter()
        .find(|lang| lang.exts.contains(&ext.as_str()))
        .map(|lang| lang.id)
}

/// Special filenames with no extension, then the extension table.
pub fn language_for_filename(name: &str) -> Option<&'static str> {
    match name {
        "Makefile" => Some("makefile"),
        "Dockerfile" => Some("docker"),
        _ => language_for_path(Path::new(name)),
    }
}

/// Shebang fallback, e.g. `#!/usr/bin/env python3` -> python3.
pub fn language_for_shebang(text: &str) -> Option<&'static str> {
    let first = text.lines().next()?;
    let first = first.strip_prefix("#!")?;
    let prog = first.split_whitespace().last().unwrap_or("");
    let base = prog.rsplit('/').next().unwrap_or(prog);
    Some(match base {
        "python" | "python3" => "python3",
        "node" | "nodejs" => "js",
        "java" => "java",
        "bash" | "sh" | "zsh" => "sh",
        "kotlin" => "kotlin",
        "ruby" => "ruby",
        _ => return None,
    })
}

pub fn detect_language(path: Option<&Path>, text: &str) -> Option<&'static str> {
    path.and_then(|p| p.file_name())
        .and_then(|n| language_for_filename(&n.to_string_lossy()))
        .or_else(|| language_for_shebang(text))
}

/// All languages the editor can highlight, as (display name, language id),
/// for the set-language picker. "Plain Text" (id "") clears highlighting.
pub fn language_names() -> Vec<(&'static str, &'static str)> {
    let mut names = vec![("Plain Text", "")];
    names.extend(LANGS.iter().map(|lang| (lang.name, lang.id)));
    names
}

pub fn is_markdown(path: Option<&Path>) -> bool {
    matches!(path.and_then(language_for_path), Some("markdown"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extension_table() {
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
            ("a.md", Some("markdown")),
            ("a.markdown", Some("markdown")),
            ("a.json", Some("json")),
            ("A.JSONL", Some("json")),
            ("a.yaml", Some("yaml")),
            ("a.yml", Some("yaml")),
            ("a.toml", Some("toml")),
            // No extension, dotfile, unknown.
            ("README", None),
            (".gitignore", None),
            ("a.txt", None),
            ("a.unknownext", None),
        ] {
            assert_eq!(language_for_path(Path::new(name)), expected, "{name}");
        }
    }
    #[test]
    fn language_names_derives_from_table() {
        let names = language_names();
        assert_eq!(names[0], ("Plain Text", ""));
        assert_eq!(names.len(), LANGS.len() + 1);
        assert!(names.contains(&("JSON", "json")));
        assert!(names.contains(&("TypeScript", "js")));
        // Every table entry is reachable by name and id.
        for lang in LANGS {
            assert!(names.contains(&(lang.name, lang.id)));
        }
    }
    #[test]
    fn filename_and_shebang() {
        assert_eq!(language_for_filename("Makefile"), Some("makefile"));
        assert_eq!(language_for_filename("Dockerfile"), Some("docker"));
        assert_eq!(language_for_filename("a.py"), Some("python3"));
        for (shebang, expected) in [
            ("#!/usr/bin/env python3\n", Some("python3")),
            ("#!/bin/bash\n", Some("sh")),
            ("#!/usr/bin/env node\n", Some("js")),
            ("#!/usr/bin/java\n", Some("java")),
            ("#!/usr/bin/env kotlin\n", Some("kotlin")),
            ("#!/usr/bin/env ruby\n", Some("ruby")),
            ("#!/usr/bin/env perl\n", None),
            ("no shebang here\n", None),
            ("", None),
            ("#!\n", None),
        ] {
            assert_eq!(language_for_shebang(shebang), expected, "{shebang}");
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
    }
}
