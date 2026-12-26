//! Tables, environment files and logs, as the Workspace reads them (`N210`).

/// A CSV or TSV: the header row and the others, with quoted fields.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Table {
    pub head: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// Columns whose every filled cell is a number, set to the right.
    pub numbers: Vec<bool>,
}

/// What parts the columns of a file: a spreadsheet in a language that writes `1,5` parts them
/// with `;`. It is the sign that comes as often in every one of the first lines.
#[must_use]
pub fn delimiter_of(text: &str) -> char {
    let mut lines: Vec<[usize; 4]> = Vec::new();
    let (mut counts, mut quoted, mut filled) = ([0; 4], false, false);
    for character in text.chars().take(64 * 1024) {
        match character {
            '"' => quoted = !quoted,
            '\n' if !quoted => {
                if filled {
                    lines.push(counts);
                }
                (counts, filled) = ([0; 4], false);
                if lines.len() == 20 {
                    break;
                }
            }
            _ if quoted => {}
            other => {
                filled |= !other.is_whitespace();
                if let Some(at) = SIGNS.iter().position(|sign| *sign == other) {
                    counts[at] += 1;
                }
            }
        }
    }
    if lines.is_empty() {
        lines.push(counts);
    }
    let same = |at: usize| {
        let first = lines[0][at];
        let alike = lines.iter().filter(|line| line[at] == first).count();
        (first > 0).then_some((alike, first))
    };
    (0..SIGNS.len())
        .filter_map(|at| same(at).map(|best| (best, std::cmp::Reverse(at))))
        .max()
        .map_or(',', |(_, std::cmp::Reverse(at))| SIGNS[at])
}

const SIGNS: [char; 4] = [',', ';', '\t', '|'];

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
    let value = |cell: &str| number(cell).unwrap_or(f64::NAN);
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
    number(cell).is_some()
}

/// The number of a cell, written as `1234.5`, `1,234.50` or `R$ 1.234,50`.
#[must_use]
pub fn number(cell: &str) -> Option<f64> {
    let cell = cell.trim().trim_end_matches('%').trim_end();
    let cell = ["R$", "US$", "$", "€", "£"]
        .iter()
        .find_map(|sign| cell.strip_prefix(sign))
        .unwrap_or(cell)
        .trim_start();
    if !cell.contains([',', '.']) {
        return cell.parse().ok();
    }
    // The last of the two signs parts the cents; the other groups the thousands.
    let cents = cell.rfind([',', '.'])?;
    let other = if cell[cents..].starts_with(',') {
        '.'
    } else {
        ','
    };
    let whole = cell[..cents].replace(other, "");
    format!("{whole}.{}", &cell[cents + 1..]).parse().ok()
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

/// Where the parts of a line of a log are, in bytes: when, how serious, who and what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogParts {
    pub time: std::ops::Range<usize>,
    pub level: std::ops::Range<usize>,
    /// The module that wrote it, when the line names one.
    pub target: std::ops::Range<usize>,
    pub message: std::ops::Range<usize>,
}

/// The parts of a line that is written `when LEVEL who: what`, as most logs are. A line of
/// another shape, such as the ones of a stack trace, has none.
#[must_use]
pub fn log_parts(line: &str) -> Option<LogParts> {
    const LEVELS: [&str; 12] = [
        "ERROR", "ERR", "FATAL", "PANIC", "CRITICAL", "WARN", "WARNING", "INFO", "NOTICE", "DEBUG",
        "TRACE", "VERBOSE",
    ];
    let skip = |from: usize, also: &[char]| {
        line[from..]
            .find(|c: char| !c.is_whitespace() && !also.contains(&c))
            .map_or(line.len(), |at| from + at)
    };
    let word = |from: usize| {
        line[from..]
            .find(char::is_whitespace)
            .map_or(line.len(), |at| from + at)
    };
    let start = skip(0, &['[']);
    // The time is what comes before the level and is made of digits and their signs.
    let mut at = start;
    let mut time = start..start;
    let level = loop {
        let end = word(at);
        let token = line[at..end].trim_end_matches([']', ':', ',']);
        let bare = token.trim_start_matches('[');
        if LEVELS.iter().any(|level| bare.eq_ignore_ascii_case(level)) {
            let from = at + token.len() - bare.len();
            break from..from + bare.len();
        }
        let clock = !token.is_empty()
            && token.starts_with(|c: char| c.is_ascii_digit())
            && token
                .chars()
                .all(|c| c.is_ascii_digit() || "-:.,/+TZ".contains(c));
        if !clock || at - start > 48 {
            return None;
        }
        time = start..at + token.len();
        at = skip(end, &[]);
        if at >= line.len() {
            return None;
        }
    };
    let mut from = skip(level.end, &[']', ':']);
    // `INFO - words`: a sign alone separates, one that begins a word is of the message.
    if let Some(rest) = line[from..].strip_prefix(['-', '|'])
        && rest.starts_with(char::is_whitespace)
    {
        from = skip(from + 1, &[]);
    }
    let end = word(from);
    let token = &line[from..end];
    let named = token.len() <= 80 && (token.contains("::") || token.ends_with(':'));
    let (target, message) = if named && end < line.len() {
        (
            from..from + token.trim_end_matches(':').len(),
            skip(end, &[])..line.len(),
        )
    } else {
        (from..from, from..line.len())
    };
    Some(LogParts {
        time,
        level,
        target,
        message,
    })
}

/// How serious a line is: by its level when it has one where most logs do, so `INFO retry after
/// error` is not an error, and else by the first of these words it has.
pub fn log_level(line: &str) -> LogLevel {
    if let Some(parts) = log_parts(line) {
        return match line[parts.level].to_ascii_uppercase().as_str() {
            "WARN" | "WARNING" => LogLevel::Warn,
            "INFO" | "NOTICE" => LogLevel::Info,
            "DEBUG" | "TRACE" | "VERBOSE" => LogLevel::Debug,
            _ => LogLevel::Error,
        };
    }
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
    fn a_line_of_a_log_tells_its_parts() {
        let parts = |line: &str| {
            log_parts(line).map(|parts| {
                [parts.time, parts.level, parts.target, parts.message]
                    .map(|range| line[range].to_owned())
            })
        };
        let some = |words: [&str; 4]| Some(words.map(str::to_owned));
        assert_eq!(
            parts("2026-12-03 09:14:02 INFO ikore::app started, version 0.1.0"),
            some([
                "2026-12-03 09:14:02",
                "INFO",
                "ikore::app",
                "started, version 0.1.0"
            ])
        );
        assert_eq!(
            parts("2026-12-03T09:14:02.120Z  WARN ikore_runtime: quota at 92%"),
            some([
                "2026-12-03T09:14:02.120Z",
                "WARN",
                "ikore_runtime",
                "quota at 92%"
            ])
        );
        assert_eq!(
            parts("[error] não abriu: ação negada"),
            some(["", "error", "", "não abriu: ação negada"])
        );
        assert_eq!(parts("    at main.rs:12"), None);
        assert_eq!(parts("informação sem nível"), None);
        assert_eq!(parts(""), None);
        assert_eq!(parts("2026"), None);
        assert_eq!(parts("INFO"), some(["", "INFO", "", ""]));
        // A sign alone separates; one that begins a word is said.
        assert_eq!(parts("INFO - ready"), some(["", "INFO", "", "ready"]));
        assert_eq!(
            parts("ERROR -1 from accept()"),
            some(["", "ERROR", "", "-1 from accept()"])
        );
        assert_eq!(
            parts("WARN: --flag is deprecated"),
            some(["", "WARN", "", "--flag is deprecated"])
        );
    }

    #[test]
    fn a_sheet_tells_what_parts_its_columns() {
        assert_eq!(delimiter_of("a,b\n1,2\n"), ',');
        assert_eq!(delimiter_of("nome;valor\nAna;1,5\nBia;2,75\n"), ';');
        assert_eq!(delimiter_of("nome;nota\n\"a, b, c\";1\n\"d, e\";2\n"), ';');
        assert_eq!(delimiter_of("a\tb, c\n1\t2\n"), '\t');
        assert_eq!(delimiter_of("a|b|c\n1|2|3"), '|');
        assert_eq!(delimiter_of("one column\n1\n"), ',');
        assert_eq!(delimiter_of(""), ',');
    }

    #[test]
    fn money_and_thousands_are_numbers() {
        assert_eq!(number("R$ 1.234,50"), Some(1234.5));
        assert_eq!(number("1,234.50"), Some(1234.5));
        assert_eq!(number("12,5 %"), Some(12.5));
        assert_eq!(number("-3"), Some(-3.0));
        assert_eq!(number("1.2.3"), None);
        assert_eq!(number("v4.0"), None);
    }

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
        assert_eq!(log_level("INFO retry after error"), LogLevel::Info);
        assert_eq!(log_level("12:00:01 CRITICAL no space"), LogLevel::Error);
        assert_eq!(log_level("the process had a fatal end"), LogLevel::Error);
    }
}
