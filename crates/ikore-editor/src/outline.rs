//! The symbols of a file, by their lines: what the `Structure` tab lists, `@` searches and a
//! Coordinate lands on (`N210`, `R52`, `R57`).

use crate::highlight::{Language, Token, highlight};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolKind {
    Function,
    Struct,
    Enum,
    Trait,
    Impl,
    Const,
    Module,
    Heading,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    /// The name with what holds it, as Coordinates write it: `Camera::zoom_to`.
    pub qualified: String,
    pub kind: SymbolKind,
    /// The first and last lines, from 1.
    pub line: usize,
    pub end: usize,
    pub depth: usize,
}

impl Symbol {
    /// The words of an outline: an `impl` block says so, apart from the type it holds.
    pub fn label(&self) -> String {
        match self.kind {
            SymbolKind::Impl => format!("impl {}", self.name),
            _ => self.name.clone(),
        }
    }
}

pub fn outline(language: Language, text: &str) -> Vec<Symbol> {
    match language {
        Language::Rust => braces(language, text),
        Language::Script => braces(language, text),
        Language::Markdown => headings(text),
        Language::Python => python(text),
        _ => Vec::new(),
    }
}

/// The symbol whose lines hold `line`, the innermost one.
pub fn symbol_at(symbols: &[Symbol], line: usize) -> Option<&Symbol> {
    symbols
        .iter()
        .filter(|symbol| symbol.line <= line && line <= symbol.end)
        .max_by_key(|symbol| symbol.line)
}

/// The symbol a Coordinate names: by its qualified name, or else by its last part.
pub fn find_symbol<'s>(symbols: &'s [Symbol], name: &str) -> Option<&'s Symbol> {
    let name = name.trim().trim_end_matches("()");
    let last = name.rsplit("::").next().unwrap_or(name);
    symbols
        .iter()
        .find(|symbol| symbol.qualified == name)
        .or_else(|| {
            symbols
                .iter()
                .find(|symbol| name.ends_with(&symbol.qualified) && symbol.name == last)
        })
        .or_else(|| symbols.iter().find(|symbol| symbol.name == last))
}

fn name_after<'l>(line: &'l str, word: &str) -> Option<&'l str> {
    let at = line.match_indices(word).find_map(|(at, _)| {
        let before = line[..at].chars().next_back();
        let after = line[at + word.len()..].chars().next();
        (before.is_none_or(|c| !c.is_alphanumeric() && c != '_') && after == Some(' '))
            .then_some(at)
    })?;
    let rest = line[at + word.len()..].trim_start();
    let end = rest
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    (end > 0).then(|| &rest[..end])
}

/// Rust and the brace languages: a declaration ends where its brace closes.
fn braces(language: Language, text: &str) -> Vec<Symbol> {
    let lines: Vec<&str> = text.lines().collect();
    let colored = highlight(language, text);
    let mut symbols: Vec<Symbol> = Vec::new();
    // (depth of braces at which it was opened, index of the symbol)
    let mut open: Vec<(i32, usize)> = Vec::new();
    let mut pending: Option<usize> = None;
    let mut depth = 0i32;
    for (at, line) in lines.iter().enumerate() {
        // Comments and strings do not count.
        let mut code = line.as_bytes().to_vec();
        for (range, token) in &colored[at] {
            if matches!(token, Token::Comment | Token::Text) {
                for byte in &mut code[range.clone()] {
                    *byte = b' ';
                }
            }
        }
        let code = String::from_utf8_lossy(&code).into_owned();
        let trimmed = code.trim_start();
        let declared = [
            ("fn", SymbolKind::Function),
            ("function", SymbolKind::Function),
            ("struct", SymbolKind::Struct),
            ("class", SymbolKind::Struct),
            ("enum", SymbolKind::Enum),
            ("trait", SymbolKind::Trait),
            ("interface", SymbolKind::Trait),
            ("mod", SymbolKind::Module),
            ("const", SymbolKind::Const),
            ("static", SymbolKind::Const),
            ("impl", SymbolKind::Impl),
        ]
        .iter()
        .find_map(|(word, kind)| {
            if *kind == SymbolKind::Impl {
                let rest = trimmed
                    .strip_prefix("impl")
                    .filter(|rest| rest.starts_with([' ', '<']))?;
                let rest = match rest.strip_prefix('<') {
                    Some(generics) => generics.split_once('>').map_or(rest, |(_, after)| after),
                    None => rest,
                };
                let subject = rest.split_once(" for ").map_or(rest, |(_, after)| after);
                let subject = subject.trim_start();
                let end = subject
                    .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .unwrap_or(subject.len());
                return (end > 0).then(|| (subject[..end].to_owned(), *kind));
            }
            // A constant inside a function body is not a symbol of the file.
            if *kind == SymbolKind::Const && language == Language::Script {
                return None;
            }
            name_after(&code, word)
                .filter(|name| *name != "fn")
                .map(|name| (name.to_owned(), *kind))
        });
        if let Some((name, kind)) = declared {
            let holder = open.last().map(|(_, index)| &symbols[*index]);
            let qualified = match holder {
                Some(holder) if holder.kind == SymbolKind::Function => name.clone(),
                Some(holder) => format!("{}::{name}", holder.qualified),
                None => name.clone(),
            };
            symbols.push(Symbol {
                name,
                qualified,
                kind,
                line: at + 1,
                end: at + 1,
                depth: open.len(),
            });
            pending = Some(symbols.len() - 1);
        }
        for byte in code.bytes() {
            match byte {
                b'{' => {
                    depth += 1;
                    if let Some(index) = pending.take() {
                        open.push((depth, index));
                    }
                }
                b'}' => {
                    if let Some(&(opened, index)) = open.last()
                        && opened == depth
                    {
                        symbols[index].end = at + 1;
                        open.pop();
                    }
                    depth -= 1;
                }
                b';' => {
                    if let Some(index) = pending.take() {
                        symbols[index].end = at + 1;
                    }
                }
                _ => {}
            }
        }
    }
    for (_, index) in open {
        symbols[index].end = lines.len();
    }
    symbols
}

fn headings(text: &str) -> Vec<Symbol> {
    let lines: Vec<&str> = text.lines().collect();
    let mut symbols: Vec<Symbol> = Vec::new();
    let mut fence = false;
    let mut front = lines.first() == Some(&"---");
    for (at, line) in lines.iter().enumerate() {
        if front {
            front = !(at > 0 && line.trim() == "---");
            continue;
        }
        if line.trim_start().starts_with("```") {
            fence = !fence;
            continue;
        }
        if fence {
            continue;
        }
        let level = line.bytes().take_while(|b| *b == b'#').count();
        if (1..=6).contains(&level) && line[level..].starts_with(' ') {
            let name = line[level..].trim().trim_end_matches('#').trim().to_owned();
            for symbol in &mut symbols {
                if symbol.depth >= level - 1 && symbol.end == lines.len() {
                    symbol.end = at;
                }
            }
            symbols.push(Symbol {
                qualified: name.clone(),
                name,
                kind: SymbolKind::Heading,
                line: at + 1,
                end: lines.len(),
                depth: level - 1,
            });
        }
    }
    symbols
}

fn python(text: &str) -> Vec<Symbol> {
    let lines: Vec<&str> = text.lines().collect();
    let mut symbols = Vec::new();
    for (at, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        let found = ["def ", "async def ", "class "].iter().find_map(|start| {
            trimmed.strip_prefix(start).map(|rest| {
                let end = rest
                    .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .unwrap_or(rest.len());
                let kind = if *start == "class " {
                    SymbolKind::Struct
                } else {
                    SymbolKind::Function
                };
                (rest[..end].to_owned(), kind)
            })
        });
        let Some((name, kind)) = found else {
            continue;
        };
        let end = lines[at + 1..]
            .iter()
            .position(|next| {
                !next.trim().is_empty() && next.len() - next.trim_start().len() <= indent
            })
            .map_or(lines.len(), |offset| at + 1 + offset);
        symbols.push(Symbol {
            qualified: name.clone(),
            name,
            kind,
            line: at + 1,
            end,
            depth: usize::from(indent > 0),
        });
    }
    symbols
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAMERA: &str = "pub struct Camera {\n    zoom: f32,\n}\n\nimpl Camera {\n    pub fn zoom_to(&mut self) {\n        // fn not_me() {}\n        let a = \"{\";\n    }\n}\n\nfn free() {}\n";

    #[test]
    fn rust_symbols_keep_their_holder_and_their_lines() {
        let symbols = outline(Language::Rust, CAMERA);
        let names: Vec<_> = symbols.iter().map(|s| s.qualified.as_str()).collect();
        assert_eq!(names, ["Camera", "Camera", "Camera::zoom_to", "free"]);
        let zoom = find_symbol(&symbols, "Camera::zoom_to").unwrap();
        assert_eq!((zoom.line, zoom.end), (6, 9));
        assert_eq!(symbol_at(&symbols, 8).unwrap().name, "zoom_to");
        assert_eq!(
            find_symbol(&symbols, "zoom::Camera::zoom_to").unwrap().line,
            6
        );
    }

    #[test]
    fn headings_skip_fences_and_front_matter() {
        let symbols = outline(
            Language::Markdown,
            "---\ntitle: x\n---\n# One\n```\n# not\n```\n## Two\ntext\n# Three\n",
        );
        let found: Vec<_> = symbols
            .iter()
            .map(|s| (s.name.as_str(), s.depth, s.end))
            .collect();
        assert_eq!(found, [("One", 0, 9), ("Two", 1, 9), ("Three", 0, 10)]);
    }
}
