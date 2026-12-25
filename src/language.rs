use std::path::Path;

/// Extension -> GtkSourceView language id. All 15 ids are embedded in
/// libgtksourceview-5.so (verified, REQUIREMENTS.md §5).
pub fn language_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "py" => "python3",
        "js" | "mjs" | "cjs" => "js",
        "ts" | "tsx" | "mts" | "cts" => "typescript",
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
        if let Some(l) = language_for_path(p) { return Some(l); }
        if let Some(l) = language_for_filename(&p.file_name()?.to_string_lossy()) { return Some(l); }
    }
    language_for_shebang(text)
}

pub fn is_markdown(path: Option<&Path>) -> bool {
    matches!(path.and_then(language_for_path), Some("markdown"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn exts() {
        assert_eq!(language_for_path(Path::new("a.py")), Some("python3"));
        assert_eq!(language_for_path(Path::new("a.kt")), Some("kotlin"));
        assert_eq!(language_for_path(Path::new("a.rs")), Some("rust"));
        assert_eq!(language_for_path(Path::new("a.txt")), None);
    }
    #[test] fn shebang() {
        assert_eq!(language_for_shebang("#!/usr/bin/env python3\n"), Some("python3"));
        assert_eq!(language_for_shebang("#!/bin/bash\n"), Some("sh"));
    }
}
