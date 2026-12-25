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
    records.truncate(limit + 1);
    table_of(records)
}

/// The first record as the head of the others.
pub fn table_of(records: Vec<Vec<String>>) -> Table {
    let mut records = records.into_iter();
    let head = records.next().unwrap_or_default();
    let rows: Vec<Vec<String>> = records.collect();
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

/// The rows by one column: numbers as numbers, words without their case, the empty last.
pub fn sorted(table: &Table, rows: &mut [usize], column: usize, down: bool) {
    let value = |cell: &str| {
        cell.trim()
            .trim_end_matches('%')
            .replace(',', ".")
            .parse::<f64>()
            .unwrap_or(f64::NAN)
    };
    let numbers = table.numbers.get(column) == Some(&true);
    let cell = |row: usize| table.rows[row].get(column).map_or("", String::as_str);
    rows.sort_by(|&a, &b| {
        let (a, b) = (cell(a), cell(b));
        match (a.trim().is_empty(), b.trim().is_empty()) {
            (true, true) => std::cmp::Ordering::Equal,
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
            _ => {
                let order = if numbers {
                    value(a).total_cmp(&value(b))
                } else {
                    a.to_lowercase().cmp(&b.to_lowercase())
                };
                if down { order.reverse() } else { order }
            }
        }
    });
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

/// Every value is a secret until the developer asks to see it: a guess by name or shape would
/// show some. A quoted value may go on over lines; lines that are not settings are hidden.
pub fn parse_env(text: &str) -> Vec<EnvLine> {
    const HIDDEN: &str = "\u{2022}\u{2022}\u{2022}\u{2022}";
    let mut out = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            out.push(EnvLine::Blank);
            continue;
        }
        if trimmed.starts_with('#') {
            // A setting commented out is still a secret.
            let words = match trimmed.split_once('=') {
                Some((name, value)) if !value.trim().is_empty() => format!("{name}={HIDDEN}"),
                _ => trimmed.to_owned(),
            };
            out.push(EnvLine::Comment(words));
            continue;
        }
        let assignment = trimmed.strip_prefix("export ").unwrap_or(trimmed);
        let Some((name, value)) = assignment.split_once('=') else {
            out.push(EnvLine::Comment(HIDDEN.to_owned()));
            continue;
        };
        let mut value = value.trim().to_owned();
        if let Some(quote @ ('"' | '\'')) = value.chars().next() {
            while !(value.len() > 1 && value.ends_with(quote)) {
                let Some(next) = lines.next() else {
                    break;
                };
                value.push('\n');
                value.push_str(next.trim_end());
            }
            value = value[1..]
                .strip_suffix(quote)
                .unwrap_or(&value[1..])
                .to_owned();
        }
        let secret = !value.is_empty();
        out.push(EnvLine::Variable {
            name: name.trim().to_owned(),
            value,
            secret,
        });
    }
    out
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
    fn rows_are_sorted_by_what_a_column_holds() {
        let table = parse_table("name,ms\nb,10\nA,9.5\nc,\n", ',', 10);
        let mut rows = vec![0, 1, 2];
        sorted(&table, &mut rows, 1, false);
        assert_eq!(rows, [1, 0, 2]);
        sorted(&table, &mut rows, 1, true);
        assert_eq!(rows, [0, 1, 2], "the empty stay last");
        sorted(&table, &mut rows, 0, false);
        assert_eq!(rows, [1, 0, 2]);
    }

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
    fn every_value_is_masked_and_no_line_of_a_value_leaks() {
        let lines = parse_env(
            "# note\n# OPENAI_API_KEY=sk-abc\nIKORE_LOG=info\nDB_PASS=correcthorse\nexport PEM=\"-----BEGIN KEY-----\nMIIEvQIBADAN=\n-----END KEY-----\"\nEMPTY=\nsk-loose-line\n",
        );
        assert_eq!(
            lines,
            [
                EnvLine::Comment("# note".into()),
                EnvLine::Comment("# OPENAI_API_KEY=\u{2022}\u{2022}\u{2022}\u{2022}".into()),
                variable("IKORE_LOG", "info", true),
                variable("DB_PASS", "correcthorse", true),
                variable(
                    "PEM",
                    "-----BEGIN KEY-----\nMIIEvQIBADAN=\n-----END KEY-----",
                    true
                ),
                variable("EMPTY", "", false),
                EnvLine::Comment("\u{2022}\u{2022}\u{2022}\u{2022}".into()),
            ]
        );
    }

    fn variable(name: &str, value: &str, secret: bool) -> EnvLine {
        EnvLine::Variable {
            name: name.into(),
            value: value.into(),
            secret,
        }
    }

    #[test]
    fn log_levels_are_whole_words() {
        assert_eq!(log_level("2026-12-03 WARN slow"), LogLevel::Warn);
        assert_eq!(log_level("ERROR: no"), LogLevel::Error);
        assert_eq!(log_level("terror of information"), LogLevel::Other);
    }
}
