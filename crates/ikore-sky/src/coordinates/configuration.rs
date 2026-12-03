use std::ops::Range;

use toml_edit::{ImDocument, Item, TableLike};

use super::ExtractedSymbol;
use super::profiles::{Candidate, Symbol, line_number};

pub(super) fn symbols(path: &str, source: &str) -> Vec<Symbol> {
    let mut keys = ConfigKeys::new(path, source);
    let Some((_, extension)) = path.rsplit_once('.') else {
        return Vec::new();
    };
    match extension.to_ascii_lowercase().as_str() {
        "json" => {
            if serde_json::from_str::<serde::de::IgnoredAny>(source).is_err() {
                return Vec::new();
            }
            scan_json_object(source, &mut 0, &mut Vec::new(), &mut keys);
        }
        "toml" => {
            let Ok(document) = ImDocument::parse(source) else {
                return Vec::new();
            };
            scan_toml(document.as_table(), &mut Vec::new(), &mut keys);
        }
        "yaml" | "yml" if scan_yaml(source, &mut keys).is_none() => return Vec::new(),
        _ => {}
    }
    keys.symbols.sort_by_key(|symbol| symbol.bytes.start);
    keys.symbols
}

struct ConfigKeys<'a> {
    path: &'a str,
    source: &'a str,
    starts: Vec<usize>,
    symbols: Vec<Symbol>,
}

impl<'a> ConfigKeys<'a> {
    fn new(path: &'a str, source: &'a str) -> Self {
        let starts = std::iter::once(0)
            .chain(source.match_indices('\n').map(|(index, _)| index + 1))
            .collect();
        Self {
            path,
            source,
            starts,
            symbols: Vec::new(),
        }
    }

    fn push(&mut self, ancestors: &[String], name: &str, bytes: Range<usize>) {
        let mut locator = format!("{}::", self.path);
        for (index, key) in ancestors
            .iter()
            .map(String::as_str)
            .chain([name])
            .enumerate()
        {
            if !key.is_empty()
                && key
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-'))
            {
                if index > 0 {
                    locator.push('.');
                }
                locator.push_str(key);
            } else {
                let key = serde_json::to_string(key).expect("JSON string key");
                locator.push_str(&format!("[{key}]"));
            }
        }
        let row = self.starts.partition_point(|&start| start <= bytes.start) - 1;
        let line_end = self
            .starts
            .get(row + 1)
            .copied()
            .map_or(self.source.len(), |index| index - 1);
        let end = bytes.end.min(line_end);
        let line = line_number(row);
        self.symbols.push(Symbol {
            public: ExtractedSymbol {
                locator,
                start_line: line,
                end_line: line,
                is_public: false,
            },
            bytes: bytes.start..end,
            candidate: Candidate::Declaration(bytes.start..end),
        });
    }
}

fn json_whitespace(source: &str, cursor: &mut usize) {
    while source
        .as_bytes()
        .get(*cursor)
        .is_some_and(u8::is_ascii_whitespace)
    {
        *cursor += 1;
    }
}

fn json_string_end(source: &str, cursor: &mut usize) {
    *cursor += 1;
    while let Some(&byte) = source.as_bytes().get(*cursor) {
        *cursor += 1;
        match byte {
            b'"' => break,
            b'\\' => *cursor += 1,
            _ => {}
        }
    }
}

fn skip_json_value(source: &str, cursor: &mut usize) {
    let bytes = source.as_bytes();
    match bytes.get(*cursor) {
        Some(b'"') => json_string_end(source, cursor),
        Some(b'[' | b'{') => {
            let mut depth = 1;
            *cursor += 1;
            while depth > 0
                && let Some(byte) = bytes.get(*cursor)
            {
                match byte {
                    b'"' => {
                        json_string_end(source, cursor);
                        continue;
                    }
                    b'[' | b'{' => depth += 1,
                    b']' | b'}' => depth -= 1,
                    _ => {}
                }
                *cursor += 1;
            }
        }
        _ => {
            while bytes.get(*cursor).is_some_and(|byte| {
                !byte.is_ascii_whitespace() && !matches!(byte, b',' | b'}' | b']')
            }) {
                *cursor += 1;
            }
        }
    }
}

// The standard JSON parser has already validated the input. The walk keeps
// the byte position of each object key, including duplicate keys.
fn scan_json_object(
    source: &str,
    cursor: &mut usize,
    ancestors: &mut Vec<String>,
    keys: &mut ConfigKeys<'_>,
) {
    let bytes = source.as_bytes();
    json_whitespace(source, cursor);
    if bytes.get(*cursor) != Some(&b'{') {
        return;
    }
    *cursor += 1;
    json_whitespace(source, cursor);
    while bytes.get(*cursor) == Some(&b'"') {
        let start = *cursor;
        json_string_end(source, cursor);
        let Ok(key) = serde_json::from_str::<String>(&source[start..*cursor]) else {
            return;
        };
        json_whitespace(source, cursor);
        *cursor += 1; // colon
        json_whitespace(source, cursor);
        if bytes.get(*cursor) == Some(&b'{') {
            keys.push(ancestors, &key, start..*cursor + 1);
            if ancestors.len() < 128 {
                ancestors.push(key);
                scan_json_object(source, cursor, ancestors, keys);
                ancestors.pop();
            } else {
                skip_json_value(source, cursor);
            }
        } else {
            skip_json_value(source, cursor);
            keys.push(ancestors, &key, start..*cursor);
        }
        json_whitespace(source, cursor);
        if bytes.get(*cursor) != Some(&b',') {
            break;
        }
        *cursor += 1;
        json_whitespace(source, cursor);
    }
    *cursor += 1; // closing brace
}

fn scan_toml(table: &dyn TableLike, ancestors: &mut Vec<String>, keys: &mut ConfigKeys<'_>) {
    for (name, item) in table.iter() {
        if let Some(key) = table.key(name).and_then(toml_edit::Key::span) {
            let end = item.span().map_or(key.end, |span| span.end.max(key.end));
            keys.push(ancestors, name, key.start..end);
        }
        if let Some(subtable) = item.as_table_like() {
            ancestors.push(name.to_owned());
            scan_toml(subtable, ancestors, keys);
            ancestors.pop();
        } else if let Item::ArrayOfTables(array) = item {
            ancestors.push(name.to_owned());
            for table in array.iter() {
                scan_toml(table, ancestors, keys);
            }
            ancestors.pop();
        }
    }
}

fn scan_yaml(source: &str, keys: &mut ConfigKeys<'_>) -> Option<()> {
    let mut stack: Vec<(usize, String, bool)> = Vec::new();
    let mut document_started = false;
    let mut block_scalar_indent = None;
    let mut offset = 0;
    for physical in source.split_inclusive('\n') {
        let start = offset;
        offset += physical.len();
        let line = physical.trim_end_matches(['\r', '\n']);
        let trimmed = line.trim_start_matches(' ');
        let indent = line.len() - trimmed.len();
        if trimmed.is_empty() {
            continue;
        }
        if block_scalar_indent.is_some_and(|base| indent > base) {
            continue;
        }
        block_scalar_indent = None;
        if trimmed.starts_with('#') {
            continue;
        }
        if trimmed == "---" && !document_started && indent == 0 {
            document_started = true;
            continue;
        }
        document_started = true;
        let (key, value, length) = yaml_entry(trimmed)?;
        let opens_map = value.is_empty();
        if matches!(value, "|" | ">" | "|-" | "|+" | ">-" | ">+") {
            block_scalar_indent = Some(indent);
        } else if value.starts_with(['|', '>']) {
            return None;
        }
        let dedenting = stack.last().is_some_and(|(level, _, _)| *level > indent);
        while stack.last().is_some_and(|(level, _, _)| *level > indent) {
            stack.pop();
        }
        let previous = stack.last();
        if previous.is_none() && indent != 0 {
            return None;
        }
        if previous.is_some_and(|(level, _, _)| *level == indent) {
            stack.pop();
        } else if dedenting || previous.is_some_and(|(_, _, opens_map)| !opens_map) {
            return None;
        }
        let ancestors: Vec<_> = stack.iter().map(|(_, parent, _)| parent.clone()).collect();
        keys.push(&ancestors, &key, start + indent..start + indent + length);
        stack.push((indent, key, opens_map));
    }
    Some(())
}

fn yaml_entry(line: &str) -> Option<(String, &str, usize)> {
    if line.starts_with(['\t', '?', '-', '%', '!']) {
        return None;
    }
    let mut quote = None;
    let mut separator = None;
    let mut end = line.len();
    let mut chars = line.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        match quote {
            Some('"') if ch == '\\' => {
                chars.next();
            }
            Some('\'') if ch == '\'' && chars.peek().is_some_and(|(_, next)| *next == '\'') => {
                chars.next();
            }
            Some(delimiter) if delimiter == ch => quote = None,
            Some(_) => {}
            None => match ch {
                '\'' | '"' if index == 0 || line[..index].ends_with(char::is_whitespace) => {
                    quote = Some(ch)
                }
                '#' if index == 0 || line[..index].ends_with(char::is_whitespace) => {
                    end = index;
                    break;
                }
                ':' if separator.is_none()
                    && chars.peek().is_none_or(|(_, next)| next.is_whitespace()) =>
                {
                    separator = Some(index)
                }
                '[' | ']' | '{' | '}' | '\t' => return None,
                '&' | '*' if index == 0 || line[..index].ends_with(char::is_whitespace) => {
                    return None;
                }
                _ => {}
            },
        }
    }
    if quote.is_some() {
        return None;
    }
    let split = separator?;
    let raw_key = line[..split].trim_end();
    let key = if raw_key.starts_with('"') {
        serde_json::from_str(raw_key).ok()?
    } else if raw_key.starts_with('\'') {
        raw_key
            .strip_prefix('\'')?
            .strip_suffix('\'')?
            .replace("''", "'")
    } else if raw_key.is_empty() || raw_key == "<<" {
        return None;
    } else {
        raw_key.to_owned()
    };
    let value = line[split + 1..end].trim();
    Some((key, value, line[..end].trim_end().len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaml_block_maps_keep_physical_key_lines_and_quote_dotted_keys() {
        let source = "logging:\r\n  \"a.b\": info # comment\r\n  literal: |\r\n    pretend: 'anchor &name'\r\nroot: true\r\n";
        let symbols = symbols("settings.yml", source);
        let locations: Vec<_> = symbols
            .iter()
            .map(|symbol| (symbol.public.locator.as_str(), symbol.public.start_line))
            .collect();
        assert_eq!(
            locations,
            [
                ("settings.yml::logging", 1),
                ("settings.yml::logging[\"a.b\"]", 2),
                ("settings.yml::logging.literal", 3),
                ("settings.yml::root", 5)
            ]
        );
    }

    #[test]
    fn yaml_unsupported_constructs_drop_all_locators() {
        for tail in [
            "b: &anchor value",
            "b: *anchor",
            "b: {x: true}",
            "b: [true]",
            "b: |2",
            "---\nb: other",
            "b:\n    c: value\n  d: invalid indentation",
        ] {
            assert!(
                symbols("settings.yml", &format!("a: value\n{tail}\n")).is_empty(),
                "{tail}"
            );
        }
    }

    #[test]
    fn json_duplicate_keys_retain_both_physical_locations() {
        let source = "{\n  \"level\": \"info\",\n  \"level\": \"warn\"\n}";
        let symbols = symbols("settings.json", source);
        assert_eq!(symbols.len(), 2);
        assert_eq!(symbols[0].public.locator, symbols[1].public.locator);
        assert_eq!(symbols[0].public.start_line, 2);
        assert_eq!(symbols[1].public.start_line, 3);
    }
}
