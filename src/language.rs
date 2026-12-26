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
    lexical: LexicalSpec,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumberMode {
    Decimal,
    CDlike,
}

/// Lexical rules shared by the pure Markdown code-block scanner. The
/// editor still uses GtkSourceView; this metadata describes the subset
/// the lightweight worker tokenizer intentionally supports.
#[derive(Clone, Copy, Debug)]
pub struct LexicalSpec {
    pub line_comments: &'static [&'static str],
    pub block_comments: &'static [(&'static str, &'static str)],
    pub nested_block_comments: bool,
    pub string_quotes: &'static [char],
    /// Quote characters whose contents are raw and have no escapes.
    pub raw_string_quotes: &'static [char],
    pub raw_string_prefixes: &'static [&'static str],
    /// Prefixes for verbatim strings whose doubled quotes escape a quote.
    pub verbatim_string_prefixes: &'static [&'static str],
    pub triple_quoted: bool,
    pub rust_lifetimes: bool,
    pub backslash_escapes: bool,
    pub doubled_quote_escapes: bool,
    pub keywords_case_sensitive: bool,
    pub number_mode: NumberMode,
}

impl LexicalSpec {
    pub const GENERIC: Self = Self {
        line_comments: &["//", "#"],
        block_comments: &[("/*", "*/")],
        nested_block_comments: false,
        string_quotes: &['\'', '"', '`'],
        raw_string_quotes: &[],
        raw_string_prefixes: &[],
        verbatim_string_prefixes: &[],
        triple_quoted: false,
        rust_lifetimes: false,
        backslash_escapes: true,
        doubled_quote_escapes: false,
        keywords_case_sensitive: false,
        number_mode: NumberMode::CDlike,
    };
    pub const C_LIKE: Self = Self {
        line_comments: &["//"],
        block_comments: &[("/*", "*/")],
        nested_block_comments: false,
        string_quotes: &['\'', '"'],
        raw_string_quotes: &[],
        raw_string_prefixes: &[],
        verbatim_string_prefixes: &[],
        triple_quoted: false,
        rust_lifetimes: false,
        backslash_escapes: true,
        doubled_quote_escapes: false,
        keywords_case_sensitive: true,
        number_mode: NumberMode::CDlike,
    };
    pub const CSHARP: Self = Self {
        verbatim_string_prefixes: &["$@", "@$", "@"],
        ..Self::C_LIKE
    };
    pub const JAVASCRIPT: Self = Self {
        string_quotes: &['\'', '"', '`'],
        ..Self::C_LIKE
    };
    pub const RUST: Self = Self {
        nested_block_comments: true,
        raw_string_prefixes: &["r", "br"],
        rust_lifetimes: true,
        ..Self::C_LIKE
    };
    pub const PYTHON: Self = Self {
        line_comments: &["#"],
        block_comments: &[],
        string_quotes: &['\'', '"'],
        triple_quoted: true,
        ..Self::C_LIKE
    };
    pub const HASH: Self = Self {
        line_comments: &["#"],
        block_comments: &[],
        ..Self::GENERIC
    };
    pub const RUBY: Self = Self {
        keywords_case_sensitive: true,
        ..Self::HASH
    };
    pub const JSON: Self = Self {
        line_comments: &[],
        block_comments: &[],
        string_quotes: &['"'],
        keywords_case_sensitive: true,
        number_mode: NumberMode::Decimal,
        ..Self::GENERIC
    };
    pub const SQL: Self = Self {
        line_comments: &["--"],
        block_comments: &[("/*", "*/")],
        string_quotes: &['\'', '"', '`'],
        backslash_escapes: false,
        doubled_quote_escapes: true,
        keywords_case_sensitive: false,
        number_mode: NumberMode::Decimal,
        ..Self::C_LIKE
    };
    pub const GO: Self = Self {
        string_quotes: &['\'', '"'],
        raw_string_quotes: &['`'],
        ..Self::C_LIKE
    };
    pub const LUA: Self = Self {
        line_comments: &["--"],
        block_comments: &[("--[[", "]]")],
        string_quotes: &['\'', '"'],
        ..Self::C_LIKE
    };
    pub const HASKELL: Self = Self {
        line_comments: &["--"],
        block_comments: &[("{-", "-}")],
        nested_block_comments: true,
        // Haskell identifiers may contain apostrophes; leave char
        // literals to the plain fallback rather than treating every
        // apostrophe as a string delimiter.
        string_quotes: &['"'],
        ..Self::C_LIKE
    };
}

pub static GENERIC_LEXICAL: LexicalSpec = LexicalSpec::GENERIC;

const fn lang(name: &'static str, id: &'static str, exts: &'static [&'static str]) -> Lang {
    Lang {
        name,
        id,
        exts,
        lexical: LexicalSpec::GENERIC,
    }
}

const fn lang_with_lexical(
    name: &'static str,
    id: &'static str,
    exts: &'static [&'static str],
    lexical: LexicalSpec,
) -> Lang {
    Lang {
        name,
        id,
        exts,
        lexical,
    }
}

// Keep this list aligned with the non-hidden specs in
// data/language-specs/. TypeScript intentionally shares the working
// JavaScript highlighter; the other entries map to their own spec.
const LANGS: &[Lang] = &[
    lang_with_lexical("C", "c", &["c", "h"], LexicalSpec::C_LIKE),
    lang_with_lexical(
        "C++",
        "cpp",
        &["cpp", "cc", "cxx", "hpp", "hh", "hxx", "c++", "h++"],
        LexicalSpec::C_LIKE,
    ),
    lang_with_lexical("C#", "c-sharp", &["cs"], LexicalSpec::CSHARP),
    lang_with_lexical("Java", "java", &["java"], LexicalSpec::C_LIKE),
    lang_with_lexical(
        "Python",
        "python3",
        &["py", "py3", "pyi"],
        LexicalSpec::PYTHON,
    ),
    lang_with_lexical(
        "JavaScript",
        "js",
        &["js", "mjs", "cjs"],
        LexicalSpec::JAVASCRIPT,
    ),
    lang_with_lexical(
        "TypeScript",
        "js",
        &["ts", "tsx", "mts", "cts"],
        LexicalSpec::JAVASCRIPT,
    ),
    lang_with_lexical("JSX", "jsx", &["jsx"], LexicalSpec::JAVASCRIPT),
    lang_with_lexical("Rust", "rust", &["rs"], LexicalSpec::RUST),
    lang_with_lexical("Go", "go", &["go"], LexicalSpec::GO),
    lang_with_lexical("Kotlin", "kotlin", &["kt", "kts"], LexicalSpec::C_LIKE),
    lang_with_lexical("Swift", "swift", &["swift"], LexicalSpec::C_LIKE),
    lang_with_lexical(
        "Ruby",
        "ruby",
        &["rb", "rake", "gemspec"],
        LexicalSpec::RUBY,
    ),
    lang("PHP", "php", &["php", "php3", "php4", "phtml"]),
    lang_with_lexical(
        "Perl",
        "perl",
        &["pl", "pm", "al", "perl", "t"],
        LexicalSpec::HASH,
    ),
    lang_with_lexical("Lua", "lua", &["lua"], LexicalSpec::LUA),
    lang("R", "r", &["r", "rout", "rhistory"]),
    lang("Julia", "julia", &["jl"]),
    lang_with_lexical("Scala", "scala", &["scala"], LexicalSpec::C_LIKE),
    lang_with_lexical("Haskell", "haskell", &["hs"], LexicalSpec::HASKELL),
    lang("Common Lisp", "commonlisp", &["lisp", "asd"]),
    lang("Scheme", "scheme", &["scm", "ss"]),
    lang("OCaml", "ocaml", &["ml", "mli", "mll", "mly"]),
    lang("F#", "fsharp", &["fs", "fsi", "fsx"]),
    lang("Erlang", "erlang", &["erl", "hrl"]),
    lang("Dart", "dart", &["dart"]),
    lang("Objective-C", "objc", &["m", "mm"]),
    lang("Vala", "vala", &["vala", "vapi"]),
    lang("GDScript", "gdscript", &["gd"]),
    lang("Haxe", "haxe", &["hx"]),
    lang("CUDA", "cuda", &["cu", "cuh"]),
    lang("OpenCL", "opencl", &["cl"]),
    lang("GLSL", "glsl", &["glsl", "glslv", "glslf", "vert", "frag"]),
    lang("SystemVerilog", "systemverilog", &["sv", "svh"]),
    lang("Verilog", "verilog", &["v"]),
    lang("VHDL", "vhdl", &["vhd", "vhdl"]),
    lang(
        "Fortran",
        "fortran",
        &["f", "for", "f90", "f95", "f03", "f08"],
    ),
    lang("Ada", "ada", &["adb", "ads"]),
    lang("COBOL", "cobol", &["cbl", "cob", "cbd", "cdb", "cdc"]),
    lang("Pascal", "pascal", &["pas", "p"]),
    lang("VB.NET", "vbnet", &["vb"]),
    lang_with_lexical(
        "Shell",
        "sh",
        &["sh", "bash", "zsh", "ksh"],
        LexicalSpec::HASH,
    ),
    lang("PowerShell", "powershell", &["ps1", "psm1", "psd1"]),
    lang("Fish", "fish", &["fish"]),
    lang("Awk", "awk", &["awk"]),
    lang("Tcl", "tcl", &["tcl", "tk"]),
    lang("Makefile", "makefile", &["makefile", "mk", "mak", "make"]),
    lang("CMake", "cmake", &["cmake"]),
    lang("Docker", "docker", &["docker"]),
    lang("Terraform", "terraform", &["tf", "tfvars", "hcl"]),
    lang("HTML", "html", &["html", "htm"]),
    lang("CSS", "css", &["css"]),
    lang("SCSS", "scss", &["scss"]),
    lang("Less", "less", &["less"]),
    lang(
        "XML",
        "xml",
        &["xml", "xsd", "svg", "xhtml", "xspf", "smil", "rdf", "rss"],
    ),
    lang("XSLT", "xslt", &["xsl", "xslt"]),
    lang_with_lexical(
        "JSON",
        "json",
        &["json", "jsonl", "geojson", "topojson"],
        LexicalSpec::JSON,
    ),
    lang("YAML", "yaml", &["yaml", "yml"]),
    lang("TOML", "toml", &["toml"]),
    lang("INI", "ini", &["ini", "cfg"]),
    lang("CSV", "csv", &["csv"]),
    lang("Markdown", "markdown", &["md", "markdown", "mkd"]),
    lang("reStructuredText", "rst", &["rst"]),
    lang("LaTeX", "latex", &["tex", "ltx", "sty", "cls"]),
    lang("Jade/Pug", "jade", &["jade", "pug"]),
    lang("ERB", "erb", &["erb", "rhtml"]),
    lang_with_lexical("SQL", "sql", &["sql"], LexicalSpec::SQL),
    lang("Protobuf", "proto", &["proto"]),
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
        "Makefile" | "GNUmakefile" => Some("makefile"),
        "Dockerfile" => Some("docker"),
        "CMakeLists.txt" => Some("cmake"),
        "Rakefile" | "Gemfile" | "Capfile" => Some("ruby"),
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
        "node" | "nodejs" | "deno" | "bun" => "js",
        "java" => "java",
        "bash" | "sh" | "zsh" | "ksh" => "sh",
        "kotlin" => "kotlin",
        "ruby" => "ruby",
        "perl" => "perl",
        "php" => "php",
        "lua" => "lua",
        "r" | "Rscript" => "r",
        "julia" => "julia",
        "scala" => "scala",
        "erl" | "erlang" => "erlang",
        "dart" => "dart",
        "tcl" => "tcl",
        "awk" => "awk",
        "fish" => "fish",
        "pwsh" | "powershell" => "powershell",
        "ocaml" => "ocaml",
        "ghc" | "runghc" => "haskell",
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

/// Resolve a Markdown fence info string to a supported editor language.
/// The table's names, IDs, and extensions cover the usual fence aliases;
/// the few punctuation-heavy names need explicit aliases.
pub fn markdown_language_id(lang: &str) -> Option<&'static str> {
    let normalized = lang.trim().to_ascii_lowercase();
    LANGS
        .iter()
        .find(|candidate| {
            candidate.id.eq_ignore_ascii_case(&normalized)
                || candidate.name.eq_ignore_ascii_case(&normalized)
                || candidate
                    .exts
                    .iter()
                    .any(|extension| extension.eq_ignore_ascii_case(&normalized))
        })
        .map(|candidate| candidate.id)
        .or(match normalized.as_str() {
            "csharp" | "c#" => Some("c-sharp"),
            "objectivec" => Some("objc"),
            "vb" | "vb.net" => Some("vbnet"),
            "common lisp" | "common-lisp" => Some("commonlisp"),
            "jade/pug" => Some("jade"),
            "restructuredtext" => Some("rst"),
            "dockerfile" => Some("docker"),
            "makefile" => Some("makefile"),
            "cmakelists.txt" => Some("cmake"),
            _ => None,
        })
}

/// Keywords for the lightweight Markdown code-block highlighter. The
/// sets are generated from the same retained specs as the editor.
pub fn markdown_keywords(lang: &str) -> &'static [&'static str] {
    markdown_language_id(lang)
        .map(crate::lang_keywords::keywords)
        .unwrap_or(&[])
}

/// Lexical metadata for an editor language id. Unknown ids use the
/// generic fallback so the lightweight preview scanner remains useful.
pub fn lexical_for_language(language_id: &str) -> &'static LexicalSpec {
    LANGS
        .iter()
        .find(|lang| lang.id == language_id)
        .map(|lang| &lang.lexical)
        .unwrap_or(&GENERIC_LEXICAL)
}

/// Resolve a Markdown fence alias before reading its lexical rules.
pub fn lexical_for_markdown(language: &str) -> &'static LexicalSpec {
    markdown_language_id(language)
        .map(lexical_for_language)
        .unwrap_or(&GENERIC_LEXICAL)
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
        assert_eq!(language_for_filename("CMakeLists.txt"), Some("cmake"));
        assert_eq!(language_for_filename("Rakefile"), Some("ruby"));
        assert_eq!(language_for_filename("a.py"), Some("python3"));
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
    }
    #[test]
    fn every_visible_spec_has_an_editor_entry() {
        for (name, contents) in crate::lang_specs::SPECS {
            if contents.contains("hidden=\"true\"") {
                continue;
            }
            let id = contents
                .split("<language id=\"")
                .nth(1)
                .and_then(|rest| rest.split('\"').next())
                .expect("language id");
            assert!(
                LANGS.iter().any(|lang| lang.id == id),
                "{name} ({id}) is bundled but not registered"
            );
        }
    }

    #[test]
    fn markdown_aliases_cover_supported_languages() {
        for lang in LANGS {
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
    }

    #[test]
    fn markdown_keywords_cover_representative_languages() {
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
