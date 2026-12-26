//! Generate the embedded GtkSourceView specs and the pure keyword table
//! used by Markdown fenced-code highlighting.
//!
//! The generated files live in OUT_DIR and are never formatted or linted
//! directly. Keyword extraction follows cross-language references so, for
//! example, Python 3 and JavaScript inherit their shared keyword definitions.

use std::collections::HashSet;
use std::path::Path;

struct Spec {
    id: String,
    keywords: Vec<String>,
    references: Vec<String>,
}

fn is_simple_keyword(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn language_id(contents: &str) -> Option<String> {
    contents
        .split("<language id=\"")
        .nth(1)
        .and_then(|rest| rest.split('\"').next())
        .map(str::to_string)
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!("{name}=\"");
    let start = tag.find(&needle)? + needle.len();
    let end = tag[start..].find('\"')? + start;
    Some(&tag[start..end])
}

fn context_is_keyword(tag: &str) -> bool {
    let style = attribute(tag, "style-ref")
        .unwrap_or("")
        .to_ascii_lowercase();
    let id = attribute(tag, "id").unwrap_or("").to_ascii_lowercase();
    let semantic = format!("{style} {id}");
    if id.contains("2x-only") {
        return false;
    }

    // Literals are useful in the lightweight Markdown highlighter too.
    if ["boolean", "bool", "boolean-value"]
        .iter()
        .any(|needle| style.contains(needle) || id.contains(needle))
        || ["null", "null-value", "nil-value", "special-constant"]
            .iter()
            .any(|needle| style == *needle || id == *needle)
    {
        return true;
    }

    // Do not turn API, type, CSS property, or other large dictionaries
    // into reserved-word sets. In particular, PHP's common-function and
    // Python's builtin-function contexts are not language keywords.
    if [
        "built-in",
        "builtin",
        "common-function",
        "function-name",
        "function-arguments",
        "property-name",
        "property-values",
        "color",
        "media-feature",
        "named-color",
        "constructor",
        "library",
        "string",
        "comment",
        "number",
        "decimal",
        "float",
        "hex",
        "octal",
        "error",
        "macro",
        "preprocessor",
        "path",
        "variable",
        "class-name",
        "special",
    ]
    .iter()
    .any(|needle| semantic.contains(needle))
    {
        return false;
    }

    // Most specs use style-ref="keyword", but some use declaration,
    // external, flow, control, modifier, or similar lexical names.
    // Unknown outer contexts deliberately return false: keyword elements
    // nested in a built-in dictionary must not inherit its parent's class.
    [
        "keyword",
        "reserved",
        "module-handler",
        "directive",
        "declaration",
        "external",
        "flow",
        "control",
        "statement",
        "modifier",
        "scope",
        "storage-class",
        "type-keyword",
        "fun-keyword",
        "gate",
        "logical-operator",
        "include-statement",
    ]
    .iter()
    .any(|needle| semantic.contains(needle))
}

fn keywords(contents: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut contexts = Vec::new();
    let mut rest = contents;
    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        if rest.starts_with("</context>") {
            contexts.pop();
            rest = &rest["</context>".len()..];
            continue;
        }
        if rest.starts_with("<context") {
            let Some(end) = rest.find('>') else {
                break;
            };
            let tag = &rest[..=end];
            if !tag[..tag.len() - 1].trim_end().ends_with('/') {
                contexts.push(context_is_keyword(tag));
            }
            rest = &rest[end + 1..];
            continue;
        }
        if rest.starts_with("<keyword>") {
            rest = &rest["<keyword>".len()..];
            let Some(end) = rest.find("</keyword>") else {
                break;
            };
            let keyword = rest[..end].trim();
            if contexts.last().is_some_and(|is_keyword| *is_keyword)
                && is_simple_keyword(keyword)
                && !result.iter().any(|item| item == keyword)
            {
                result.push(keyword.to_string());
            }
            rest = &rest[end + "</keyword>".len()..];
            continue;
        }
        rest = &rest[1..];
    }
    result
}

fn push_reference(references: &mut Vec<String>, reference: &str) {
    let Some((prefix, local)) = reference.split_once(':') else {
        return;
    };
    let local = local.to_ascii_lowercase();
    let keyword_context = [
        "keyword",
        "reserved",
        "boolean",
        "module-handler",
        "statements",
        "directives",
    ]
    .iter()
    .any(|needle| local.contains(needle));
    if keyword_context && !references.iter().any(|item| item == prefix) {
        references.push(prefix.to_string());
    }
}

fn references(contents: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut rest = contents;
    // The leading space excludes style-ref="..." attributes.
    while let Some(start) = rest.find(" ref=\"") {
        rest = &rest[start + " ref=\"".len()..];
        let Some(end) = rest.find('\"') else {
            break;
        };
        push_reference(&mut result, &rest[..end]);
        rest = &rest[end + 1..];
    }

    let mut rest = contents;
    while let Some(start) = rest.find("%{") {
        rest = &rest[start + 2..];
        let Some(end) = rest.find('}') else {
            break;
        };
        push_reference(&mut result, &rest[..end]);
        rest = &rest[end + 1..];
    }
    result
}

fn collect_keywords(
    id: &str,
    specs: &[Spec],
    visited: &mut HashSet<String>,
    result: &mut Vec<String>,
) {
    if !visited.insert(id.to_string()) {
        return;
    }
    let Some(spec) = specs.iter().find(|spec| spec.id == id) else {
        return;
    };
    for keyword in &spec.keywords {
        if !result.contains(keyword) {
            result.push(keyword.clone());
        }
    }
    for reference in &spec.references {
        collect_keywords(reference, specs, visited, result);
    }
}

fn add_extra_keywords(id: &str, result: &mut Vec<String>) {
    let extras: &[&str] = match id {
        // These literals and contextual words are often expressed as regex
        // contexts rather than <keyword> elements in the upstream specs.
        "js" | "jsx" => &[
            "true",
            "false",
            "null",
            "async",
            "from",
            "as",
            "of",
            "get",
            "set",
            "type",
            "namespace",
            "readonly",
            "abstract",
        ],
        "json" => &["true", "false", "null"],
        "python" | "python3" => &["True", "False", "None"],
        "yaml" => &["true", "false", "null", "yes", "no", "on", "off"],
        "toml" => &["true", "false"],
        "html" | "xml" => &["true", "false"],
        "c" => &[
            "char",
            "double",
            "float",
            "int",
            "long",
            "short",
            "signed",
            "sizeof",
            "unsigned",
            "void",
            "_Bool",
            "_Complex",
            "_Imaginary",
        ],
        "cpp" => &[
            "alignas", "alignof", "bool", "char", "double", "float", "int", "long", "mutable",
            "short", "signed", "sizeof", "unsigned", "void",
        ],
        "go" => &["chan", "map", "true", "false", "nil", "iota"],
        "java" => &[
            "boolean", "byte", "char", "short", "int", "long", "float", "double", "void",
        ],
        "kotlin" | "scala" => &[
            "boolean", "byte", "char", "short", "int", "long", "float", "double", "unit",
        ],
        "sql" => &["primary", "key", "foreign"],
        _ => &[],
    };
    for keyword in extras {
        if !result.iter().any(|item| item == keyword) {
            result.push((*keyword).to_string());
        }
    }
}

fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let specs_dir = Path::new(&manifest).join("data/language-specs");
    let mut names: Vec<String> = std::fs::read_dir(&specs_dir)
        .expect("data/language-specs must exist")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".lang"))
        .collect();
    names.sort();

    let mut specs = Vec::new();
    for name in &names {
        let contents = std::fs::read_to_string(specs_dir.join(name))
            .unwrap_or_else(|error| panic!("failed to read {name}: {error}"));
        let id = language_id(&contents).unwrap_or_else(|| panic!("missing language id in {name}"));
        let mut references = references(&contents);
        // These languages embed the main context of their base language,
        // rather than a context named "keywords". HTML's embedded JS/CSS
        // references are intentionally not inherited as HTML keywords.
        let base_language = match id.as_str() {
            "cpp" | "objc" => Some("c"),
            "jsx" => Some("js"),
            _ => None,
        };
        if let Some(base) = base_language {
            if !references.iter().any(|reference| reference == base) {
                references.push(base.to_string());
            }
        }
        specs.push(Spec {
            id,
            keywords: keywords(&contents),
            references,
        });
    }

    let mut out = String::from(
        "// Generated by build.rs from data/language-specs/. Do not edit.\n\
         pub const SPECS: &[(&str, &str)] = &[\n",
    );
    for name in &names {
        out.push_str(&format!(
            "    ({name:?}, include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/data/language-specs/{name}\"))),\n"
        ));
    }
    out.push_str("];\n");

    let out_dir = std::env::var("OUT_DIR").unwrap();
    std::fs::write(Path::new(&out_dir).join("lang_specs.rs"), out).unwrap();

    let mut keyword_out = String::from(
        "// Generated by build.rs from data/language-specs/. Do not edit.\n\
         pub fn keywords(id: &str) -> &'static [&'static str] {\n    match id {\n",
    );
    for spec in &specs {
        let mut values = Vec::new();
        collect_keywords(&spec.id, &specs, &mut HashSet::new(), &mut values);
        add_extra_keywords(&spec.id, &mut values);
        values.sort();
        values.dedup();
        if values.is_empty() {
            continue;
        }
        keyword_out.push_str(&format!("        {:?} => &[\n", spec.id));
        for value in values {
            keyword_out.push_str(&format!("            {value:?},\n"));
        }
        keyword_out.push_str("        ],\n");
    }
    keyword_out.push_str("        _ => &[],\n    }\n}\n");
    std::fs::write(Path::new(&out_dir).join("lang_keywords.rs"), keyword_out).unwrap();

    println!("cargo:rerun-if-changed=data/language-specs");
    println!("cargo:rerun-if-changed=build.rs");
}
