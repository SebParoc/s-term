//! Lightweight per-line syntax highlighter for the built-in file viewer.
//! Runs only on the visible viewport lines (~40 lines/frame), using each theme's ANSI palette.

use std::path::Path;

use egui::{Color32, FontId};

use crate::theme::{c32, Theme};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Rust,
    Python,
    Js,
    Go,
    C,
    Shell,
    Toml,
    Json,
    Yaml,
    Sql,
    Plain,
}

impl Lang {
    pub fn from_path(path: &Path) -> Self {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        match ext.as_str() {
            "rs" => Self::Rust,
            "py" | "pyi" => Self::Python,
            "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "tsx" => Self::Js,
            "go" => Self::Go,
            "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "java" | "kt" | "cs" | "zig" => Self::C,
            "sh" | "bash" | "zsh" | "fish" => Self::Shell,
            "toml" | "ini" | "cfg" => Self::Toml,
            "json" | "jsonc" => Self::Json,
            "yaml" | "yml" => Self::Yaml,
            "sql" => Self::Sql,
            _ => Self::Plain,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tok {
    Plain,
    Keyword,
    Type,
    String,
    Number,
    Comment,
    Attr,
}

impl Tok {
    fn color(self, theme: &Theme) -> Color32 {
        match self {
            Tok::Plain => theme.text,
            Tok::Keyword => c32(theme.palette[5]),
            Tok::Type => c32(theme.palette[6]),
            Tok::String => c32(theme.palette[2]),
            Tok::Number => c32(theme.palette[3]),
            Tok::Comment => theme.muted,
            Tok::Attr => theme.accent,
        }
    }
}

fn is_keyword(lang: Lang, w: &str) -> bool {
    match lang {
        Lang::Rust => matches!(
            w,
            "fn" | "let" | "mut" | "pub" | "struct" | "enum" | "impl" | "trait" | "for" | "in" | "while"
                | "loop" | "if" | "else" | "match" | "return" | "break" | "continue" | "use" | "mod"
                | "crate" | "super" | "self" | "Self" | "where" | "as" | "const" | "static" | "type"
                | "unsafe" | "async" | "await" | "move" | "ref" | "true" | "false" | "dyn"
        ),
        Lang::Python => matches!(
            w,
            "def" | "class" | "if" | "elif" | "else" | "for" | "while" | "in" | "return" | "yield"
                | "import" | "from" | "as" | "with" | "try" | "except" | "finally" | "raise" | "pass"
                | "break" | "continue" | "and" | "or" | "not" | "is" | "lambda" | "async" | "await"
                | "True" | "False" | "None"
        ),
        Lang::Js => matches!(
            w,
            "function" | "const" | "let" | "var" | "if" | "else" | "for" | "while" | "do" | "switch"
                | "case" | "default" | "return" | "break" | "continue" | "import" | "export" | "from"
                | "class" | "extends" | "new" | "this" | "try" | "catch" | "finally" | "throw"
                | "async" | "await" | "typeof" | "instanceof" | "interface" | "type" | "enum"
                | "true" | "false" | "null" | "undefined"
        ),
        Lang::Go => matches!(
            w,
            "func" | "var" | "const" | "type" | "struct" | "interface" | "package" | "import" | "if"
                | "else" | "for" | "range" | "switch" | "case" | "default" | "return" | "defer"
                | "go" | "chan" | "select" | "map" | "break" | "continue" | "true" | "false" | "nil"
        ),
        Lang::C => matches!(
            w,
            "if" | "else" | "for" | "while" | "do" | "switch" | "case" | "default" | "return" | "break"
                | "continue" | "struct" | "enum" | "union" | "typedef" | "const" | "static" | "extern"
                | "inline" | "sizeof" | "class" | "public" | "private" | "protected" | "namespace"
                | "using" | "template" | "typename" | "auto" | "void" | "true" | "false" | "nullptr" | "NULL"
        ),
        Lang::Shell => matches!(
            w,
            "if" | "then" | "else" | "elif" | "fi" | "for" | "in" | "do" | "done" | "while" | "until"
                | "case" | "esac" | "function" | "local" | "export" | "return" | "exit" | "set"
                | "unset" | "readonly" | "true" | "false" | "end" | "test" | "and" | "or"
        ),
        Lang::Json | Lang::Toml | Lang::Yaml => matches!(w, "true" | "false" | "null"),
        Lang::Sql => matches!(
            w.to_ascii_uppercase().as_str(),
            "SELECT" | "FROM" | "WHERE" | "JOIN" | "LEFT" | "RIGHT" | "INNER" | "ON" | "GROUP" | "BY"
                | "ORDER" | "LIMIT" | "INSERT" | "INTO" | "VALUES" | "UPDATE" | "SET" | "DELETE"
                | "CREATE" | "TABLE" | "INDEX" | "DROP" | "ALTER" | "AND" | "OR" | "NOT" | "NULL"
                | "AS" | "DISTINCT" | "COUNT" | "PRIMARY" | "KEY"
        ),
        Lang::Plain => false,
    }
}

fn is_type(lang: Lang, w: &str) -> bool {
    match lang {
        Lang::Rust => matches!(
            w,
            "u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "i8" | "i16" | "i32" | "i64" | "i128"
                | "isize" | "f32" | "f64" | "bool" | "char" | "str" | "String" | "Vec" | "Option"
                | "Result" | "Box" | "Arc" | "Rc" | "HashMap" | "HashSet" | "Path" | "PathBuf"
        ) || (w.len() >= 2 && w.chars().next().is_some_and(|c| c.is_ascii_uppercase()) && w.chars().any(|c| c.is_ascii_lowercase())),
        Lang::Go => matches!(w, "int" | "int8" | "int16" | "int32" | "int64" | "uint" | "uint8" | "uint32" | "uint64" | "byte" | "rune" | "float32" | "float64" | "string" | "bool" | "error" | "any"),
        Lang::C => matches!(w, "int" | "long" | "short" | "char" | "float" | "double" | "bool" | "size_t" | "uint8_t" | "uint32_t" | "uint64_t" | "int32_t" | "int64_t"),
        Lang::Js => matches!(w, "string" | "number" | "boolean" | "void" | "any" | "unknown" | "never" | "Promise" | "Record" | "Array"),
        _ => false,
    }
}

/// Tokenizes a single line into `(byte_start, byte_end, Tok)` spans.
pub fn tokenize(line: &str, lang: Lang) -> Vec<(usize, usize, Tok)> {
    if lang == Lang::Plain || line.is_empty() {
        return vec![(0, line.len(), Tok::Plain)];
    }
    let bytes = line.as_bytes();
    let n = bytes.len();
    let mut out = Vec::new();
    let mut i = 0;

    // Leading `#` comments (Python, Shell, TOML, YAML) or `#[...]` Rust attributes.
    let hash_comment = matches!(lang, Lang::Python | Lang::Shell | Lang::Toml | Lang::Yaml);
    let slash_comment = matches!(lang, Lang::Rust | Lang::Js | Lang::Go | Lang::C | Lang::Json);
    let dash_comment = lang == Lang::Sql;

    // TOML `[section]` headers.
    let trimmed = line.trim_start();
    if lang == Lang::Toml && trimmed.starts_with('[') && trimmed.trim_end().ends_with(']') {
        return vec![(0, n, Tok::Attr)];
    }

    while i < n {
        let b = bytes[i];
        // Line comments
        if (slash_comment && b == b'/' && i + 1 < n && bytes[i + 1] == b'/')
            || (hash_comment && b == b'#')
            || (dash_comment && b == b'-' && i + 1 < n && bytes[i + 1] == b'-')
        {
            out.push((i, n, Tok::Comment));
            break;
        }
        // Rust attribute `#[...]` / `#![...]` or C preprocessor `#include` or Python `@decorator`
        if (lang == Lang::Rust && b == b'#' && (bytes.get(i + 1) == Some(&b'[') || bytes.get(i + 1) == Some(&b'!')))
            || (lang == Lang::C && b == b'#')
            || (lang == Lang::Python && b == b'@' && line[..i].trim().is_empty())
        {
            out.push((i, n, Tok::Attr));
            break;
        }
        // Strings (`"..."`, `'...'`, `` `...` ``)
        if b == b'"' || (b == b'\'' && lang != Lang::Rust) || (b == b'`' && matches!(lang, Lang::Js | Lang::Go | Lang::Shell)) {
            let quote = b;
            let start = i;
            i += 1;
            while i < n {
                if bytes[i] == b'\\' && i + 1 < n {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            // JSON keys (`"key":`) get Type color so JSON stays easy to scan.
            let kind = if lang == Lang::Json && line[i..].trim_start().starts_with(':') {
                Tok::Type
            } else {
                Tok::String
            };
            out.push((start, i, kind));
            continue;
        }
        // Numbers
        if b.is_ascii_digit() && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_') {
            let start = i;
            i += 1;
            while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.') {
                i += 1;
            }
            out.push((start, i, Tok::Number));
            continue;
        }
        // Identifiers / keywords
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let w = &line[start..i];
            let kind = if lang == Lang::Rust && bytes.get(i) == Some(&b'!') {
                i += 1;
                Tok::Attr
            } else if is_keyword(lang, w) {
                Tok::Keyword
            } else if is_type(lang, w) {
                Tok::Type
            } else {
                Tok::Plain
            };
            out.push((start, i, kind));
            continue;
        }
        // Plain punctuation / UTF-8 char
        let start = i;
        i += line[i..].chars().next().map_or(1, char::len_utf8);
        if let Some((_, end, Tok::Plain)) = out.last_mut() {
            *end = i;
        } else {
            out.push((start, i, Tok::Plain));
        }
    }
    out
}

/// Builds a highlighted `LayoutJob` for one viewer line.
pub fn layout_line(line: &str, lang: Lang, font: FontId, theme: &Theme) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    for (a, b, tok) in tokenize(line, lang) {
        if a < b {
            job.append(&line[a..b], 0.0, egui::TextFormat { font_id: font.clone(), color: tok.color(theme), ..Default::default() });
        }
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_matrix_product_is_no_decorator() {
        let at = |l: &str| tokenize(l, Lang::Python).into_iter().any(|t| t.2 == Tok::Attr);
        assert!(at("    @property") && !at("y = q @ k.T"));
    }

    #[test]
    fn highlights_rust_and_json() {
        let toks = tokenize("pub fn main() -> String { println!(\"hi\", 42); // ok", Lang::Rust);
        assert!(toks.iter().any(|&(a, b, t)| t == Tok::Keyword && &("pub fn main() -> String { println!(\"hi\", 42); // ok")[a..b] == "fn"));
        assert!(toks.iter().any(|&(_, _, t)| t == Tok::Type));
        assert!(toks.iter().any(|&(_, _, t)| t == Tok::Attr));
        assert!(toks.iter().any(|&(_, _, t)| t == Tok::String));
        assert!(toks.iter().any(|&(_, _, t)| t == Tok::Number));
        assert!(toks.iter().any(|&(_, _, t)| t == Tok::Comment));

        let j = tokenize("  \"name\": \"s-term\",", Lang::Json);
        assert!(j.iter().any(|&(_, _, t)| t == Tok::Type));
        assert!(j.iter().any(|&(_, _, t)| t == Tok::String));
    }
}
