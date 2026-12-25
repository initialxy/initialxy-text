use std::path::Path;

/// Extension -> GtkSourceView language id. Language specs are bundled
/// in data/language-specs/ and extracted at startup (Arch's
/// gtksourceview5 package ships none); see src/main.rs.
pub fn language_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "py" => "python3",
        "js" | "mjs" | "cjs" => "js",
        // TypeScript highlights as JavaScript: GtkSourceView 5 dropped
        // cross-language define-regex refs, so typescript.lang cannot
        // load. JS highlighting covers the bulk of TS syntax.
        "ts" | "tsx" | "mts" | "cts" => "js",
        "java" => "java",
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" | "c++" | "h++" => "cpp",
        "cs" => "c-sharp",
        "go" => "go",
        "rs" => "rust",
        "sh" | "bash" | "zsh" => "sh",
        "kt" | "kts" => "kotlin",
        "html" | "htm" => "html",
        "sql" => "sql",
        "xml" | "xsd" | "xsl" => "xml",
        "md" | "markdown" => "markdown",
        "json" | "jsonl" => "json",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        _ => return None,
    })
}

pub fn language_for_filename(name: &str) -> Option<&'static str> {
    match name {
        "Makefile" | "Dockerfile" => Some("sh"),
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
        "ruby" => return None, // not in the 15-language set
        _ => return None,
    })
}

pub fn detect_language(path: Option<&Path>, text: &str) -> Option<&'static str> {
    if let Some(p) = path {
        if let Some(l) = language_for_path(p) {
            return Some(l);
        }
        if let Some(l) = language_for_filename(&p.file_name()?.to_string_lossy()) {
            return Some(l);
        }
    }
    language_for_shebang(text)
}

/// All languages the editor can highlight, as (display name, language id),
/// for the set-language picker. "Plain Text" (id "") clears highlighting.
/// Order follows the extension table; TypeScript maps to the js grammar.
pub fn language_names() -> Vec<(&'static str, &'static str)> {
    vec![
        ("Plain Text", ""),
        ("Python", "python3"),
        ("JavaScript", "js"),
        ("TypeScript", "js"),
        ("Java", "java"),
        ("C", "c"),
        ("C++", "cpp"),
        ("C#", "c-sharp"),
        ("Go", "go"),
        ("Rust", "rust"),
        ("Shell", "sh"),
        ("Kotlin", "kotlin"),
        ("HTML", "html"),
        ("SQL", "sql"),
        ("XML", "xml"),
        ("Markdown", "markdown"),
        ("JSON", "json"),
        ("YAML", "yaml"),
        ("TOML", "toml"),
    ]
}

pub fn is_markdown(path: Option<&Path>) -> bool {
    matches!(path.and_then(language_for_path), Some("markdown"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exts() {
        assert_eq!(language_for_path(Path::new("a.py")), Some("python3"));
        assert_eq!(language_for_path(Path::new("a.kt")), Some("kotlin"));
        assert_eq!(language_for_path(Path::new("a.rs")), Some("rust"));
        assert_eq!(language_for_path(Path::new("a.txt")), None);
    }
    #[test]
    fn language_names_covers_new_languages() {
        let names = language_names();
        assert!(names.contains(&("JSON", "json")));
        assert!(names.contains(&("YAML", "yaml")));
        assert!(names.contains(&("TOML", "toml")));
        assert_eq!(names[0], ("Plain Text", ""));
    }
    #[test]
    fn shebang() {
        assert_eq!(
            language_for_shebang("#!/usr/bin/env python3\n"),
            Some("python3")
        );
        assert_eq!(language_for_shebang("#!/bin/bash\n"), Some("sh"));
    }
    #[test]
    fn ext_edge_cases() {
        // Case-insensitive extensions.
        assert_eq!(language_for_path(Path::new("A.PY")), Some("python3"));
        assert_eq!(language_for_path(Path::new("Main.JAVA")), Some("java"));
        // No extension, dotfile, unknown.
        assert_eq!(language_for_path(Path::new("README")), None);
        assert_eq!(language_for_path(Path::new(".gitignore")), None);
        assert_eq!(language_for_path(Path::new("a.unknownext")), None);
        // Aliases.
        assert_eq!(language_for_path(Path::new("a.c++")), Some("cpp"));
        assert_eq!(language_for_path(Path::new("a.tsx")), Some("js"));
        assert_eq!(language_for_path(Path::new("a.md")), Some("markdown"));
        assert_eq!(language_for_path(Path::new("a.markdown")), Some("markdown"));
        assert_eq!(language_for_path(Path::new("a.json")), Some("json"));
        assert_eq!(language_for_path(Path::new("a.jsonl")), Some("json"));
        assert_eq!(language_for_path(Path::new("a.yaml")), Some("yaml"));
        assert_eq!(language_for_path(Path::new("a.yml")), Some("yaml"));
        assert_eq!(language_for_path(Path::new("a.toml")), Some("toml"));
        assert_eq!(language_for_path(Path::new("A.JSONL")), Some("json"));
    }
    #[test]
    fn filename_and_shebang_edge_cases() {
        assert_eq!(language_for_filename("Makefile"), Some("sh"));
        assert_eq!(language_for_filename("Dockerfile"), Some("sh"));
        assert_eq!(language_for_shebang("#!/usr/bin/env node\n"), Some("js"));
        assert_eq!(language_for_shebang("#!/usr/bin/java\n"), Some("java"));
        assert_eq!(
            language_for_shebang("#!/usr/bin/env kotlin\n"),
            Some("kotlin")
        );
        // Unsupported / missing shebang.
        assert_eq!(language_for_shebang("#!/usr/bin/env ruby\n"), None);
        assert_eq!(language_for_shebang("no shebang here\n"), None);
        assert_eq!(language_for_shebang(""), None);
        assert_eq!(language_for_shebang("#!\n"), None);
    }
    #[test]
    fn detect_priority_and_markdown() {
        // Extension wins over shebang.
        assert_eq!(
            detect_language(Some(Path::new("a.py")), "#!/bin/bash\n"),
            Some("python3")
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
