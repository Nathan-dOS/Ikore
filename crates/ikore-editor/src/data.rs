//! JSON, YAML and TOML as one tree, in the order they were written (`N210`): what the data
//! reader folds, filters and copies the path of. A small JSON reader of our own keeps the order
//! without changing how the rest of the workspace reads JSON.

use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(String),
    Text(String),
    List(Vec<Value>),
    Map(Vec<(String, Value)>),
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Map(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    pub fn entries(&self) -> &[(String, Value)] {
        match self {
            Self::Map(entries) => entries,
            _ => &[],
        }
    }

    pub fn items(&self) -> &[Value] {
        match self {
            Self::List(items) => items,
            _ => &[],
        }
    }

    /// How a leaf is written, and what a collection holds.
    pub fn preview(&self) -> String {
        match self {
            Self::Null => "null".into(),
            Self::Bool(value) => value.to_string(),
            Self::Number(value) => value.clone(),
            Self::Text(value) => format!("\"{}\"", value.replace('\n', "\\n")),
            Self::List(items) if items.len() == 1 => "1 item".into(),
            Self::List(items) => format!("{} items", items.len()),
            Self::Map(entries) if entries.len() == 1 => "1 key".into(),
            Self::Map(entries) => format!("{} keys", entries.len()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataFormat {
    Json,
    Yaml,
    Toml,
}

impl DataFormat {
    pub fn of(name: &str) -> Option<Self> {
        let ext = name.rsplit('.').next()?.to_ascii_lowercase();
        match ext.as_str() {
            "json" | "jsonc" | "json5" | "ipynb" => Some(Self::Json),
            "yaml" | "yml" => Some(Self::Yaml),
            "toml" => Some(Self::Toml),
            _ => None,
        }
    }
}

/// One value for each line, as logs and datasets are kept: `.jsonl` and `.ndjson`. A line that
/// is not JSON is kept as its text.
pub fn parse_json_lines(text: &str) -> Value {
    Value::List(
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .take(JSON_LINES)
            .map(|line| {
                parse_data(DataFormat::Json, line).unwrap_or_else(|_| Value::Text(line.to_owned()))
            })
            .collect(),
    )
}

/// The bytes of a base64 text, spaces and line breaks aside.
pub fn from_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut held, mut bits) = (0_u32, 0);
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            byte if byte.is_ascii_whitespace() => continue,
            _ => return None,
        };
        held = (held << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
            held &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Lines of a dataset read at most.
const JSON_LINES: usize = 20_000;

/// Where a file stops being its format, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataError {
    pub line: usize,
    pub message: String,
}

/// Nesting past this is not data a person reads.
const DEEPEST: usize = 64;

pub fn parse_data(format: DataFormat, text: &str) -> Result<Value, DataError> {
    match format {
        DataFormat::Json => json(text),
        DataFormat::Yaml => yaml(text),
        DataFormat::Toml => toml(text),
    }
}

fn yaml(text: &str) -> Result<Value, DataError> {
    let parsed: serde_yaml::Value = serde_yaml::from_str(text).map_err(|error| DataError {
        line: error.location().map_or(1, |place| place.line()),
        message: error.to_string(),
    })?;
    Ok(from_yaml(&parsed, 0))
}

fn from_yaml(value: &serde_yaml::Value, depth: usize) -> Value {
    use serde_yaml::Value as Y;
    if depth > DEEPEST {
        return Value::Text("…".into());
    }
    match value {
        Y::Null => Value::Null,
        Y::Bool(value) => Value::Bool(*value),
        Y::Number(number) => Value::Number(number.to_string()),
        Y::String(text) => Value::Text(text.clone()),
        Y::Sequence(items) => Value::List(
            items
                .iter()
                .map(|item| from_yaml(item, depth + 1))
                .collect(),
        ),
        Y::Mapping(map) => Value::Map(
            map.iter()
                .map(|(key, value)| {
                    let key = match key {
                        Y::String(text) => text.clone(),
                        Y::Bool(value) => value.to_string(),
                        Y::Number(number) => number.to_string(),
                        Y::Null => "null".into(),
                        _ => "?".into(),
                    };
                    (key, from_yaml(value, depth + 1))
                })
                .collect(),
        ),
        Y::Tagged(tagged) => from_yaml(&tagged.value, depth + 1),
    }
}

fn toml(text: &str) -> Result<Value, DataError> {
    let document = text
        .parse::<toml_edit::ImDocument<String>>()
        .map_err(|error| DataError {
            line: error
                .span()
                .map_or(1, |span| text[..span.start].matches('\n').count() + 1),
            message: error.message().to_owned(),
        })?;
    Ok(from_table(document.as_table(), 0))
}

fn from_table(table: &dyn toml_edit::TableLike, depth: usize) -> Value {
    if depth > DEEPEST {
        return Value::Text("…".into());
    }
    Value::Map(
        table
            .iter()
            .filter(|(_, item)| !item.is_none())
            .map(|(key, item)| (key.to_owned(), from_item(item, depth + 1)))
            .collect(),
    )
}

fn from_item(item: &toml_edit::Item, depth: usize) -> Value {
    use toml_edit::Item;
    match item {
        Item::None => Value::Null,
        Item::Value(value) => from_toml_value(value, depth),
        Item::Table(table) => from_table(table, depth),
        Item::ArrayOfTables(tables) => Value::List(
            tables
                .iter()
                .map(|table| from_table(table, depth + 1))
                .collect(),
        ),
    }
}

fn from_toml_value(value: &toml_edit::Value, depth: usize) -> Value {
    use toml_edit::Value as T;
    if depth > DEEPEST {
        return Value::Text("…".into());
    }
    match value {
        T::String(text) => Value::Text(text.value().clone()),
        T::Integer(number) => Value::Number(number.value().to_string()),
        T::Float(number) => Value::Number(number.value().to_string()),
        T::Boolean(value) => Value::Bool(*value.value()),
        T::Datetime(value) => Value::Text(value.value().to_string()),
        T::Array(items) => Value::List(
            items
                .iter()
                .map(|item| from_toml_value(item, depth + 1))
                .collect(),
        ),
        T::InlineTable(table) => from_table(table, depth + 1),
    }
}

/// JSON, with the comments and trailing commas of `.jsonc` allowed.
fn json(text: &str) -> Result<Value, DataError> {
    let mut reader = Json {
        bytes: text.as_bytes(),
        text,
        at: 0,
    };
    reader.blank();
    let value = reader.value(0)?;
    reader.blank();
    if reader.at < reader.bytes.len() {
        return Err(reader.error("Something follows the value."));
    }
    Ok(value)
}

struct Json<'t> {
    bytes: &'t [u8],
    text: &'t str,
    at: usize,
}

impl Json<'_> {
    fn error(&self, message: &str) -> DataError {
        DataError {
            line: self.text.as_bytes()[..self.at.min(self.bytes.len())]
                .iter()
                .filter(|b| **b == b'\n')
                .count()
                + 1,
            message: message.to_owned(),
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn blank(&mut self) {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\r' | b'\n') => self.at += 1,
                Some(b'/') if self.bytes.get(self.at + 1) == Some(&b'/') => {
                    while !matches!(self.peek(), None | Some(b'\n')) {
                        self.at += 1;
                    }
                }
                Some(b'/') if self.bytes.get(self.at + 1) == Some(&b'*') => {
                    self.at += 2;
                    while self.at < self.bytes.len() && !self.bytes[self.at..].starts_with(b"*/") {
                        self.at += 1;
                    }
                    self.at = (self.at + 2).min(self.bytes.len());
                }
                _ => return,
            }
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, DataError> {
        if depth > DEEPEST {
            return Err(self.error("Nested too deeply."));
        }
        match self.peek() {
            Some(b'{') => {
                self.at += 1;
                let mut entries = Vec::new();
                loop {
                    self.blank();
                    if self.peek() == Some(b'}') {
                        self.at += 1;
                        return Ok(Value::Map(entries));
                    }
                    if self.peek() != Some(b'"') {
                        return Err(self.error("A key was expected."));
                    }
                    let key = self.string()?;
                    self.blank();
                    if self.peek() != Some(b':') {
                        return Err(self.error("':' was expected."));
                    }
                    self.at += 1;
                    self.blank();
                    entries.push((key, self.value(depth + 1)?));
                    self.blank();
                    match self.peek() {
                        Some(b',') => self.at += 1,
                        Some(b'}') => {}
                        _ => return Err(self.error("',' or '}' was expected.")),
                    }
                }
            }
            Some(b'[') => {
                self.at += 1;
                let mut items = Vec::new();
                loop {
                    self.blank();
                    if self.peek() == Some(b']') {
                        self.at += 1;
                        return Ok(Value::List(items));
                    }
                    items.push(self.value(depth + 1)?);
                    self.blank();
                    match self.peek() {
                        Some(b',') => self.at += 1,
                        Some(b']') => {}
                        _ => return Err(self.error("',' or ']' was expected.")),
                    }
                }
            }
            Some(b'"') => Ok(Value::Text(self.string()?)),
            _ => {
                for (word, value) in [
                    ("true", Value::Bool(true)),
                    ("false", Value::Bool(false)),
                    ("null", Value::Null),
                ] {
                    if self.text[self.at..].starts_with(word) {
                        self.at += word.len();
                        return Ok(value);
                    }
                }
                let start = self.at;
                while matches!(
                    self.peek(),
                    Some(b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
                ) {
                    self.at += 1;
                }
                if start == self.at {
                    return Err(self.error("A value was expected."));
                }
                Ok(Value::Number(self.text[start..self.at].to_owned()))
            }
        }
    }

    fn string(&mut self) -> Result<String, DataError> {
        self.at += 1;
        let mut out = String::new();
        let mut chars = self.text[self.at..].char_indices();
        while let Some((offset, character)) = chars.next() {
            match character {
                '"' => {
                    self.at += offset + 1;
                    return Ok(out);
                }
                '\\' => match chars.next().map(|(_, c)| c) {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('r') => out.push('\r'),
                    Some('u') => {
                        let code: String = chars.by_ref().take(4).map(|(_, c)| c).collect();
                        out.push(
                            u32::from_str_radix(&code, 16)
                                .ok()
                                .and_then(char::from_u32)
                                .unwrap_or('\u{fffd}'),
                        );
                    }
                    Some(other) => out.push(other),
                    None => break,
                },
                other => out.push(other),
            }
        }
        Err(self.error("A string does not end."))
    }
}

/// One row of the tree as it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRow {
    pub depth: usize,
    /// The key, or `[n]` in a list.
    pub key: String,
    pub preview: String,
    pub kind: RowKind,
    /// `jobs.build.steps[0]`
    pub path: String,
    pub open: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Branch,
    Text,
    Number,
    Word,
}

/// The rows of a value. `closed` are the paths folded by the developer and `opened` the ones
/// unfolded past `depth`; a filter shows every row that matches, with the rows above it.
/// The path of every row that folds, for `Open all` and `Close all`.
pub fn branch_paths(value: &Value, limit: usize) -> Vec<String> {
    let mut paths = Vec::new();
    let mut open: Vec<(String, &Value)> = vec![(String::new(), value)];
    while let Some((path, value)) = open.pop() {
        for (key, child) in children(value) {
            if matches!(child, Value::Map(_) | Value::List(_)) && paths.len() < limit {
                let here = join(&path, &key);
                paths.push(here.clone());
                open.push((here, child));
            }
        }
    }
    paths
}

pub fn tree_rows(
    value: &Value,
    depth: usize,
    closed: &HashSet<String>,
    opened: &HashSet<String>,
    filter: &str,
    limit: usize,
) -> Vec<TreeRow> {
    let mut rows = Vec::new();
    let filter = filter.trim().to_lowercase();
    walk(
        value,
        "",
        0,
        &Folding {
            depth,
            closed,
            opened,
            filter,
            limit,
        },
        &mut rows,
    );
    rows
}

struct Folding<'f> {
    depth: usize,
    closed: &'f HashSet<String>,
    opened: &'f HashSet<String>,
    filter: String,
    limit: usize,
}

fn children(value: &Value) -> Vec<(String, &Value)> {
    match value {
        Value::Map(entries) => entries.iter().map(|(k, v)| (k.clone(), v)).collect(),
        Value::List(items) => items
            .iter()
            .enumerate()
            .map(|(at, v)| (format!("[{at}]"), v))
            .collect(),
        _ => Vec::new(),
    }
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else if key.starts_with('[') {
        format!("{path}{key}")
    } else {
        format!("{path}.{key}")
    }
}

fn matches(key: &str, value: &Value, filter: &str) -> bool {
    if key.to_lowercase().contains(filter) {
        return true;
    }
    match value {
        Value::Map(_) | Value::List(_) => {
            children(value).iter().any(|(k, v)| matches(k, v, filter))
        }
        _ => value.preview().to_lowercase().contains(filter),
    }
}

fn walk(value: &Value, path: &str, level: usize, folding: &Folding<'_>, rows: &mut Vec<TreeRow>) {
    for (key, child) in children(value) {
        if rows.len() >= folding.limit {
            return;
        }
        if !folding.filter.is_empty() && !matches(&key, child, &folding.filter) {
            continue;
        }
        let here = join(path, &key);
        let branch = matches!(child, Value::Map(_) | Value::List(_));
        let open = branch
            && (!folding.filter.is_empty()
                || folding.opened.contains(&here)
                || (level < folding.depth && !folding.closed.contains(&here)));
        rows.push(TreeRow {
            depth: level,
            key,
            preview: child.preview(),
            kind: match child {
                Value::Map(_) | Value::List(_) => RowKind::Branch,
                Value::Text(_) => RowKind::Text,
                Value::Number(_) => RowKind::Number,
                Value::Bool(_) | Value::Null => RowKind::Word,
            },
            path: here.clone(),
            open,
        });
        if open {
            walk(child, &here, level + 1, folding, rows);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(rows: &[TreeRow]) -> Vec<&str> {
        rows.iter().map(|row| row.path.as_str()).collect()
    }

    #[test]
    fn base64_and_json_lines_are_read() {
        assert_eq!(from_base64("SWtv\ncmU=").as_deref(), Some(&b"Ikore"[..]));
        assert_eq!(from_base64("no!"), None);
        let lines = parse_json_lines("{\"a\":1}\n\nnot json\n");
        assert_eq!(lines.items().len(), 2);
        assert_eq!(lines.items()[1].text(), Some("not json"));
    }

    #[test]
    fn every_folding_row_has_its_path() {
        let value =
            parse_data(DataFormat::Json, "{\"a\":{\"b\":[1,{\"c\":2}]},\"d\":3}").expect("json");
        let mut paths = branch_paths(&value, 10);
        paths.sort();
        assert_eq!(paths, ["a", "a.b", "a.b[1]"]);
    }

    #[test]
    fn json_yaml_and_toml_keep_the_order_they_were_written_in() {
        let json = parse_data(
            DataFormat::Json,
            "// a comment\n{\"z\": 1, \"a\": [true, null,], \"m\": \"x\\ny\"}",
        )
        .unwrap();
        assert_eq!(
            json.entries()
                .iter()
                .map(|(k, _)| k.as_str())
                .collect::<Vec<_>>(),
            ["z", "a", "m"]
        );
        let yaml = parse_data(DataFormat::Yaml, "z: 1\na:\n  - b\nm: x\n").unwrap();
        assert_eq!(yaml.entries()[0].0, "z");
        let toml = parse_data(
            DataFormat::Toml,
            "z = 1\n[a]\nb = \"c\"\n[[bin]]\nname = \"x\"\n",
        )
        .unwrap();
        assert_eq!(
            toml.entries()
                .iter()
                .map(|(k, _)| k.as_str())
                .collect::<Vec<_>>(),
            ["z", "a", "bin"]
        );
    }

    #[test]
    fn a_broken_file_says_the_line() {
        assert_eq!(
            parse_data(DataFormat::Json, "{\n\"a\": ,\n}")
                .unwrap_err()
                .line,
            2
        );
        assert_eq!(
            parse_data(DataFormat::Toml, "a = 1\nb = \n")
                .unwrap_err()
                .line,
            2
        );
    }

    #[test]
    fn rows_fold_by_depth_and_a_filter_keeps_the_way_to_a_match() {
        let value = parse_data(
            DataFormat::Json,
            "{\"jobs\":{\"build\":{\"steps\":[{\"run\":\"cargo test\"}]}},\"name\":\"ci\"}",
        )
        .unwrap();
        let empty = HashSet::new();
        let rows = tree_rows(&value, 2, &empty, &empty, "", 100);
        assert_eq!(
            keys(&rows),
            ["jobs", "jobs.build", "jobs.build.steps", "name"]
        );
        let found = tree_rows(&value, 1, &empty, &empty, "cargo", 100);
        assert_eq!(
            keys(&found),
            [
                "jobs",
                "jobs.build",
                "jobs.build.steps",
                "jobs.build.steps[0]",
                "jobs.build.steps[0].run"
            ]
        );
        assert_eq!(found[4].preview, "\"cargo test\"");
    }
}
