//! Colors of code, line by line, without a grammar engine: what is a comment, a string, a
//! keyword. Good enough to read a file; nothing is inferred beyond the words.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Token {
    Keyword,
    Type,
    Text,
    Comment,
    Number,
    Punct,
    Function,
    Property,
    Attribute,
    /// A line a patch takes away.
    Removed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    Plain,
    Rust,
    Toml,
    Yaml,
    Json,
    Python,
    Script,
    Shell,
    Markdown,
    Html,
    Css,
    Log,
    Ignore,
    Sql,
    Ruby,
    Lua,
    Ini,
    /// A patch, as Git writes it.
    Diff,
}

impl Language {
    /// The language of a fence tag or a file name.
    pub fn of(name: &str) -> Self {
        let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
        let lower = name.to_ascii_lowercase();
        if matches!(lower.as_str(), ".gitignore" | ".dockerignore" | ".ignore") {
            return Self::Ignore;
        }
        if lower.starts_with("dockerfile")
            || matches!(
                lower.as_str(),
                "makefile" | "gnumakefile" | "justfile" | "containerfile" | "jenkinsfile"
            )
        {
            return Self::Shell;
        }
        if matches!(lower.as_str(), "gemfile" | "rakefile" | "podfile") {
            return Self::Ruby;
        }
        if matches!(
            lower.as_str(),
            ".editorconfig" | ".gitconfig" | ".gitattributes" | ".gitmodules" | ".npmrc"
        ) {
            return Self::Ini;
        }
        let ext = lower.rsplit('.').next().unwrap_or(&lower);
        match ext {
            "rs" | "rust" => Self::Rust,
            "toml" => Self::Toml,
            "yaml" | "yml" => Self::Yaml,
            "json" | "jsonc" | "ipynb" => Self::Json,
            "py" | "python" => Self::Python,
            "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "javascript" | "typescript" | "go"
            | "c" | "h" | "cc" | "hh" | "cpp" | "hpp" | "cxx" | "java" | "cs" | "csharp" | "kt"
            | "kts" | "swift" | "mts" | "cts" | "dart" | "scala" | "sc" | "php" | "groovy"
            | "gradle" | "zig" | "v" | "proto" | "graphql" | "gql" | "wgsl" | "glsl" | "hlsl"
            | "vert" | "frag" | "m" | "mm" | "sol" | "prisma" | "tf" | "hcl" | "typ" => {
                Self::Script
            }
            "sh" | "bash" | "zsh" | "fish" | "ps1" | "psm1" | "psd1" | "powershell" | "cmd"
            | "bat" | "mk" | "dockerfile" | "nix" | "r" | "jl" | "pl" | "ex" | "exs" => Self::Shell,
            "sql" | "ddl" => Self::Sql,
            "rb" | "ruby" | "erb" | "gemspec" => Self::Ruby,
            "lua" => Self::Lua,
            "ini" | "cfg" | "conf" | "properties" | "service" | "desktop" | "inf" | "reg" => {
                Self::Ini
            }
            "diff" | "patch" => Self::Diff,
            "md" | "mdx" | "markdown" => Self::Markdown,
            "html" | "htm" | "xml" | "svg" | "vue" | "svelte" | "astro" | "xaml" | "axaml"
            | "csproj" | "props" | "targets" | "plist" | "xsd" | "xsl" | "rss" => Self::Html,
            "css" | "scss" | "less" | "sass" => Self::Css,
            "log" => Self::Log,
            _ => Self::Plain,
        }
    }
}

/// The colored stretches of each line, in bytes of that line.
pub type Lines = Vec<Vec<(Range<usize>, Token)>>;

const RUST: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while",
];
const RUST_TYPES: &[&str] = &[
    "f32", "f64", "u8", "u16", "u32", "u64", "usize", "i32", "i64", "isize", "bool", "str", "char",
];
const PYTHON: &[&str] = &[
    "and", "as", "async", "await", "break", "class", "continue", "def", "del", "elif", "else",
    "except", "False", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda",
    "None", "not", "or", "pass", "raise", "return", "True", "try", "while", "with", "yield",
];
const SCRIPT: &[&str] = &[
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "default",
    "defer",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "from",
    "func",
    "function",
    "go",
    "if",
    "import",
    "in",
    "interface",
    "let",
    "new",
    "null",
    "package",
    "return",
    "struct",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "type",
    "undefined",
    "var",
    "void",
    "while",
    "public",
    "private",
    "static",
];
const SHELL: &[&str] = &[
    "if", "then", "else", "fi", "for", "do", "done", "while", "case", "esac", "function", "return",
    "echo", "export", "set", "cd", "param", "foreach", "try", "catch",
];
const SQL: &[&str] = &[
    "add",
    "all",
    "alter",
    "and",
    "as",
    "asc",
    "begin",
    "between",
    "by",
    "case",
    "check",
    "column",
    "commit",
    "constraint",
    "create",
    "cross",
    "default",
    "delete",
    "desc",
    "distinct",
    "drop",
    "else",
    "end",
    "except",
    "exists",
    "foreign",
    "from",
    "full",
    "group",
    "having",
    "if",
    "in",
    "index",
    "inner",
    "insert",
    "intersect",
    "into",
    "is",
    "join",
    "key",
    "left",
    "like",
    "limit",
    "not",
    "null",
    "offset",
    "on",
    "or",
    "order",
    "outer",
    "over",
    "partition",
    "primary",
    "references",
    "returning",
    "right",
    "rollback",
    "select",
    "set",
    "table",
    "then",
    "trigger",
    "union",
    "unique",
    "update",
    "using",
    "values",
    "view",
    "when",
    "where",
    "with",
];
const SQL_TYPES: &[&str] = &[
    "bigint",
    "blob",
    "boolean",
    "char",
    "date",
    "datetime",
    "decimal",
    "float",
    "int",
    "integer",
    "json",
    "jsonb",
    "numeric",
    "real",
    "serial",
    "text",
    "time",
    "timestamp",
    "uuid",
    "varchar",
];
const RUBY: &[&str] = &[
    "alias", "and", "begin", "break", "case", "class", "def", "do", "else", "elsif", "end",
    "ensure", "false", "for", "if", "in", "module", "next", "nil", "not", "or", "require",
    "rescue", "return", "self", "super", "then", "true", "unless", "until", "when", "while",
    "yield",
];
const LUA: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in",
    "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
];
const CONSTANTS: &[&str] = &["true", "false", "null", "yes", "no", "on", "off"];

/// What the scan carries from one line to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Open {
    Nothing,
    Comment,
    Text(char),
}

pub fn highlight(language: Language, text: &str) -> Lines {
    let mut open = Open::Nothing;
    text.split('\n')
        .map(|line| {
            let line = line.strip_suffix('\r').unwrap_or(line);
            scan(language, line, &mut open)
        })
        .collect()
}

fn scan(language: Language, line: &str, open: &mut Open) -> Vec<(Range<usize>, Token)> {
    use Language as L;
    let mut out: Vec<(Range<usize>, Token)> = Vec::new();
    match language {
        L::Plain => return out,
        L::Markdown => return markdown(line, open),
        L::Log => return log_line(line),
        L::Diff => return patch_line(line),
        L::Ini => {
            let trimmed = line.trim_start();
            if trimmed.starts_with([';', '#']) {
                out.push((0..line.len(), Token::Comment));
            } else if trimmed.starts_with('[') {
                out.push((0..line.len(), Token::Type));
            } else if let Some(at) = line.find('=') {
                out.push((0..at, Token::Property));
                out.push((at..at + 1, Token::Punct));
            }
            return out;
        }
        L::Ignore => {
            if line.trim_start().starts_with('#') {
                out.push((0..line.len(), Token::Comment));
            } else if line.starts_with('!') {
                out.push((0..line.len(), Token::Keyword));
            }
            return out;
        }
        _ => {}
    }
    let bytes = line.as_bytes();
    let mut at = 0;
    if *open == Open::Comment {
        match line.find("*/").or_else(|| line.find("-->")) {
            Some(end) => {
                let close = if line[end..].starts_with("*/") { 2 } else { 3 };
                out.push((0..end + close, Token::Comment));
                at = end + close;
                *open = Open::Nothing;
            }
            None => {
                out.push((0..line.len(), Token::Comment));
                return out;
            }
        }
    }
    if let Open::Text(quote) = *open {
        let end = closing(line, 0, quote);
        out.push((0..end, Token::Text));
        at = end;
        if end < line.len() || line.ends_with(quote) {
            *open = Open::Nothing;
        } else {
            return out;
        }
    }
    let line_comment: &[&str] = match language {
        L::Rust | L::Script => &["//"],
        L::Toml | L::Yaml | L::Python | L::Shell | L::Ruby => &["#"],
        L::Sql | L::Lua => &["--"],
        L::Json => &["//"],
        _ => &[],
    };
    let block_comment = matches!(language, L::Rust | L::Script | L::Css | L::Json | L::Sql);
    while at < bytes.len() {
        let rest = &line[at..];
        if line_comment.iter().any(|token| rest.starts_with(token))
            && !(language == L::Yaml && at > 0 && bytes[at - 1] != b' ')
        {
            out.push((at..line.len(), Token::Comment));
            break;
        }
        if block_comment && rest.starts_with("/*") {
            match rest[2..].find("*/") {
                Some(end) => {
                    out.push((at..at + end + 4, Token::Comment));
                    at += end + 4;
                }
                None => {
                    out.push((at..line.len(), Token::Comment));
                    *open = Open::Comment;
                    break;
                }
            }
            continue;
        }
        if language == L::Html && rest.starts_with("<!--") {
            match rest.find("-->") {
                Some(end) => {
                    out.push((at..at + end + 3, Token::Comment));
                    at += end + 3;
                }
                None => {
                    out.push((at..line.len(), Token::Comment));
                    *open = Open::Comment;
                    break;
                }
            }
            continue;
        }
        let character = rest.chars().next().unwrap_or(' ');
        if character == '"'
            || (character == '\'' && !matches!(language, L::Rust | L::Json))
            || (character == '`' && matches!(language, L::Script | L::Shell))
        {
            let end = closing(line, at + 1, character);
            let token = if matches!(language, L::Json | L::Toml)
                && line[end..].trim_start().starts_with([':', '='])
            {
                Token::Property
            } else {
                Token::Text
            };
            out.push((at..end, token));
            if end >= line.len()
                && !line[at + 1..].ends_with(character)
                && matches!(language, L::Rust | L::Script)
            {
                *open = Open::Text(character);
            }
            at = end;
            continue;
        }
        if language == L::Rust && character == '\'' {
            // A lifetime, or a character literal.
            let end = rest[1..]
                .find('\'')
                .filter(|end| *end <= 2)
                .map(|end| end + 2);
            match end {
                Some(end) => {
                    out.push((at..at + end, Token::Text));
                    at += end;
                }
                None => {
                    let word = rest[1..]
                        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                        .map_or(rest.len(), |end| end + 1);
                    out.push((at..at + word, Token::Attribute));
                    at += word;
                }
            }
            continue;
        }
        if language == L::Rust && (rest.starts_with("#[") || rest.starts_with("#![")) {
            let end = rest.find(']').map_or(line.len(), |end| at + end + 1);
            out.push((at..end, Token::Attribute));
            at = end;
            continue;
        }
        if character.is_ascii_digit() {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
                .map_or(line.len(), |end| at + end);
            out.push((at..end, Token::Number));
            at = end;
            continue;
        }
        if character.is_alphabetic() || character == '_' {
            let end = rest
                .find(|c: char| {
                    !(c.is_alphanumeric()
                        || c == '_'
                        || (c == '-' && matches!(language, L::Toml | L::Yaml | L::Css | L::Html)))
                })
                .map_or(line.len(), |end| at + end);
            let word = &line[at..end];
            let after = &line[end..];
            let token = match language {
                L::Rust if RUST.contains(&word) => Some(Token::Keyword),
                L::Rust if RUST_TYPES.contains(&word) => Some(Token::Type),
                L::Python if PYTHON.contains(&word) => Some(Token::Keyword),
                L::Script if SCRIPT.contains(&word) => Some(Token::Keyword),
                L::Shell if SHELL.contains(&word) => Some(Token::Keyword),
                L::Ruby if RUBY.contains(&word) => Some(Token::Keyword),
                L::Lua if LUA.contains(&word) => Some(Token::Keyword),
                L::Sql if SQL.contains(&word.to_ascii_lowercase().as_str()) => Some(Token::Keyword),
                L::Sql if SQL_TYPES.contains(&word.to_ascii_lowercase().as_str()) => {
                    Some(Token::Type)
                }
                L::Sql | L::Ruby | L::Lua if after.starts_with('(') => Some(Token::Function),
                L::Toml | L::Yaml | L::Json if CONSTANTS.contains(&word) => Some(Token::Keyword),
                L::Toml if after.trim_start().starts_with('=') => Some(Token::Property),
                L::Yaml if after.starts_with(':') => Some(Token::Property),
                L::Html if at > 0 && matches!(bytes[at - 1], b'<' | b'/') => Some(Token::Keyword),
                L::Html if after.starts_with('=') => Some(Token::Property),
                L::Css if after.trim_start().starts_with(':') => Some(Token::Property),
                L::Rust | L::Script | L::Python if after.starts_with('(') => Some(Token::Function),
                L::Rust if after.starts_with('!') => Some(Token::Function),
                L::Rust | L::Script | L::Python if word.starts_with(|c: char| c.is_uppercase()) => {
                    Some(Token::Type)
                }
                _ => None,
            };
            if let Some(token) = token {
                out.push((at..end, token));
            }
            at = end;
            continue;
        }
        if language == L::Toml && character == '[' && line.trim_start().starts_with('[') {
            out.push((at..line.len(), Token::Type));
            break;
        }
        if "{}()[];,.:<>=+-*/&|!?%@^~".contains(character) {
            out.push((at..at + 1, Token::Punct));
        }
        at += character.len_utf8();
    }
    out
}

/// The end of a string that opened before `from`, past its closing quote.
fn closing(line: &str, from: usize, quote: char) -> usize {
    let mut escaped = false;
    for (at, character) in line[from..].char_indices() {
        if escaped {
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else if character == quote {
            return from + at + character.len_utf8();
        }
    }
    line.len()
}

fn markdown(line: &str, open: &mut Open) -> Vec<(Range<usize>, Token)> {
    let trimmed = line.trim_start();
    if trimmed.starts_with("```") {
        *open = if *open == Open::Comment {
            Open::Nothing
        } else {
            Open::Comment
        };
        return vec![(0..line.len(), Token::Attribute)];
    }
    if *open == Open::Comment {
        return vec![(0..line.len(), Token::Text)];
    }
    if trimmed.starts_with('#') {
        return vec![(0..line.len(), Token::Keyword)];
    }
    let mut out = Vec::new();
    if trimmed.starts_with('>') {
        let at = line.len() - trimmed.len();
        out.push((at..at + 1, Token::Punct));
    } else if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
        let at = line.len() - trimmed.len();
        out.push((at..at + 1, Token::Keyword));
    }
    let mut from = 0;
    while let Some(start) = line[from..].find('`') {
        let start = from + start;
        let Some(end) = line[start + 1..].find('`') else {
            break;
        };
        out.push((start..start + end + 2, Token::Function));
        from = start + end + 2;
    }
    out
}

fn patch_line(line: &str) -> Vec<(Range<usize>, Token)> {
    let token = if line.starts_with("+++") || line.starts_with("---") {
        Token::Property
    } else if line.starts_with("@@") {
        Token::Keyword
    } else if line.starts_with('+') {
        Token::Text
    } else if line.starts_with('-') {
        Token::Removed
    } else if line.starts_with("diff ") || line.starts_with("index ") {
        Token::Comment
    } else {
        return Vec::new();
    };
    vec![(0..line.len(), token)]
}

fn log_line(line: &str) -> Vec<(Range<usize>, Token)> {
    let mut out = Vec::new();
    let time_end = line
        .find(|c: char| !(c.is_ascii_digit() || "-:.TZ +".contains(c)))
        .unwrap_or(0);
    if time_end > 6 {
        out.push((0..time_end, Token::Comment));
    }
    for (word, token) in [
        ("ERROR", Token::Attribute),
        ("WARN", Token::Number),
        ("INFO", Token::Function),
        ("DEBUG", Token::Comment),
        ("TRACE", Token::Comment),
    ] {
        if let Some(at) = line.find(word) {
            out.push((at..at + word.len(), token));
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(language: Language, line: &str) -> Vec<(&str, Token)> {
        highlight(language, line)[0]
            .iter()
            .map(|(range, token)| (&line[range.clone()], *token))
            .collect()
    }

    #[test]
    fn the_other_languages_of_a_repository_have_their_colors() {
        assert_eq!(
            words(Language::of("schema.SQL"), "SELECT id -- all")[..2],
            [("SELECT", Token::Keyword), ("-- all", Token::Comment)]
        );
        assert_eq!(
            words(Language::of("fix.patch"), "-old"),
            [("-old", Token::Removed)]
        );
        assert_eq!(
            words(Language::of("app.ini"), "name=Ikore")[0],
            ("name", Token::Property)
        );
        assert_eq!(Language::of("docker/Dockerfile.ci"), Language::Shell);
        assert_eq!(Language::of("Makefile"), Language::Shell);
        assert_eq!(Language::of("a/App.vue"), Language::Html);
        assert_eq!(Language::of("LICENSE"), Language::Plain);
    }

    #[test]
    fn rust_keywords_strings_numbers_and_comments_take_their_colors() {
        let found = words(
            Language::Rust,
            "pub fn draw(x: f32) -> Lane { \"a//b\" } // why",
        );
        assert!(found.contains(&("pub", Token::Keyword)));
        assert!(found.contains(&("draw", Token::Function)));
        assert!(found.contains(&("f32", Token::Type)));
        assert!(found.contains(&("Lane", Token::Type)));
        assert!(found.contains(&("\"a//b\"", Token::Text)));
        assert!(found.contains(&("// why", Token::Comment)));
    }

    #[test]
    fn a_block_comment_and_a_long_string_carry_to_the_next_line() {
        let lines = highlight(Language::Rust, "/* one\n two */ let a = 1;");
        assert_eq!(lines[0], vec![(0..6, Token::Comment)]);
        assert_eq!(lines[1][0], (0..7, Token::Comment));
        assert!(lines[1].contains(&(8..11, Token::Keyword)));
    }

    #[test]
    fn keys_of_toml_json_and_yaml_are_told_from_their_values() {
        assert_eq!(
            words(Language::Toml, "name = \"ikore\"")[0],
            ("name", Token::Property)
        );
        assert_eq!(
            words(Language::Json, "{\"a\": \"b\"}")[1],
            ("\"a\"", Token::Property)
        );
        assert_eq!(
            words(Language::Yaml, "runs-on: windows")[0],
            ("runs-on", Token::Property)
        );
        assert_eq!(Language::of("crates/x/Cargo.toml"), Language::Toml);
        assert_eq!(Language::of(".gitignore"), Language::Ignore);
    }
}
