//! Tables, environment files and logs, as the Workspace reads them (`N210`).

/// A CSV or TSV: the header row and the others, with quoted fields.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Table {
    pub head: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// Columns whose every filled cell is a number, set to the right.
    pub numbers: Vec<bool>,
}

pub fn parse_table(text: &str, delimiter: char, limit: usize) -> Table {
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        if quoted {
            if character == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                field.push(character);
            }
            continue;
        }
        match character {
            '"' if field.is_empty() => quoted = true,
            '\r' => {}
            '\n' => {
                record.push(std::mem::take(&mut field));
                if record.iter().any(|f| !f.is_empty()) {
                    records.push(std::mem::take(&mut record));
                } else {
                    record.clear();
                }
                if records.len() > limit {
                    break;
                }
            }
            c if c == delimiter => record.push(std::mem::take(&mut field)),
            other => field.push(other),
        }
    }
    if !field.is_empty() || !record.is_empty() {
        record.push(field);
        records.push(record);
    }
    let mut records = records.into_iter();
    let head = records.next().unwrap_or_default();
    let rows: Vec<Vec<String>> = records.take(limit).collect();
    let numbers = (0..head.len())
        .map(|column| {
            let mut filled = rows
                .iter()
                .filter_map(|row| row.get(column))
                .filter(|cell| !cell.trim().is_empty())
                .peekable();
            filled.peek().is_some() && filled.all(|cell| is_number(cell))
        })
        .collect();
    Table {
        head,
        rows,
        numbers,
    }
}

fn is_number(cell: &str) -> bool {
    let cell = cell.trim().trim_end_matches('%');
    cell.replace(',', ".").parse::<f64>().is_ok()
}

/// A line of a `.env` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvLine {
    Comment(String),
    Blank,
    Variable {
        name: String,
        value: String,
        /// Shown as dots until the developer asks.
        secret: bool,
    },
}

pub fn parse_env(text: &str) -> Vec<EnvLine> {
    text.lines()
        .map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                return EnvLine::Blank;
            }
            if trimmed.starts_with('#') {
                return EnvLine::Comment(trimmed.to_owned());
            }
            let assignment = trimmed.strip_prefix("export ").unwrap_or(trimmed);
            match assignment.split_once('=') {
                Some((name, value)) => {
                    let name = name.trim().to_owned();
                    let value = value.trim().trim_matches(['"', '\'']).to_owned();
                    let secret = is_secret(&name, &value);
                    EnvLine::Variable {
                        name,
                        value,
                        secret,
                    }
                }
                None => EnvLine::Comment(trimmed.to_owned()),
            }
        })
        .collect()
}

/// Masked unless it is plainly harmless: an unknown value is treated as a secret.
fn is_secret(name: &str, value: &str) -> bool {
    let name = name.to_ascii_uppercase();
    const SENSITIVE: [&str; 11] = [
        "KEY",
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "PWD",
        "CREDENTIAL",
        "AUTH",
        "PRIVATE",
        "CERT",
        "DSN",
    ];
    if value.is_empty() {
        return false;
    }
    if SENSITIVE.iter().any(|word| name.contains(word)) {
        return true;
    }
    // A URL that carries a user and a password.
    if value.split_once("://").is_some_and(|(_, rest)| {
        rest.split('/')
            .next()
            .is_some_and(|host| host.contains('@'))
    }) {
        return true;
    }
    let lower = value.to_ascii_lowercase();
    let path_like = value.starts_with(['%', '.', '/', '~', '$'])
        || value
            .get(1..3)
            .is_some_and(|colon| colon == ":\\" || colon == ":/")
        || (value.starts_with("http") && !value.contains('@') && !value.contains('?'));
    let plain_word = value.len() <= 16
        && value
            .chars()
            .all(|c| c.is_ascii_alphabetic() || matches!(c, '-' | '_'));
    let number = value.parse::<f64>().is_ok();
    !(path_like || plain_word || number || matches!(lower.as_str(), "true" | "false"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Other,
}

pub fn log_level(line: &str) -> LogLevel {
    let upper: String = line
        .chars()
        .take(160)
        .collect::<String>()
        .to_ascii_uppercase();
    let has = |word: &str| {
        upper.match_indices(word).any(|(at, _)| {
            let before = upper[..at].chars().next_back();
            let after = upper[at + word.len()..].chars().next();
            before.is_none_or(|c| !c.is_ascii_alphabetic())
                && after.is_none_or(|c| !c.is_ascii_alphabetic())
        })
    };
    if has("ERROR") || has("FATAL") || has("PANIC") {
        LogLevel::Error
    } else if has("WARN") || has("WARNING") {
        LogLevel::Warn
    } else if has("INFO") {
        LogLevel::Info
    } else if has("DEBUG") || has("TRACE") {
        LogLevel::Debug
    } else {
        LogLevel::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_fields_and_number_columns_are_read() {
        let table = parse_table(
            "screen,p95,note\nLogs,\"8,2\",\"a \"\"b\"\"\"\nHome,6.9,\n",
            ',',
            100,
        );
        assert_eq!(table.head, ["screen", "p95", "note"]);
        assert_eq!(table.rows[0], ["Logs", "8,2", "a \"b\""]);
        assert_eq!(table.numbers, [false, true, false]);
    }

    #[test]
    fn secrets_are_masked_and_plain_settings_are_not() {
        let lines = parse_env(
            "# note\nIKORE_LOG=info\nDIR=%LOCALAPPDATA%\\Ikore\nANTHROPIC_API_KEY=sk-abc\nDATABASE=postgres://me:pw@host/db\nX=9a8f7e6d5c4b3a21\nEMPTY=\n",
        );
        let secret: Vec<_> = lines
            .iter()
            .filter_map(|line| match line {
                EnvLine::Variable { name, secret, .. } => Some((name.as_str(), *secret)),
                _ => None,
            })
            .collect();
        assert_eq!(
            secret,
            [
                ("IKORE_LOG", false),
                ("DIR", false),
                ("ANTHROPIC_API_KEY", true),
                ("DATABASE", true),
                ("X", true),
                ("EMPTY", false),
            ]
        );
    }

    #[test]
    fn log_levels_are_whole_words() {
        assert_eq!(log_level("2026-12-03 WARN slow"), LogLevel::Warn);
        assert_eq!(log_level("ERROR: no"), LogLevel::Error);
        assert_eq!(log_level("terror of information"), LogLevel::Other);
    }
}
