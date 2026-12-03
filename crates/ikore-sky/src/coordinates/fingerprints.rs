use std::fs::{self, File};
use std::io::{self, Read};
use std::ops::Range;
use std::path::{Path, PathBuf};

use ikore_text_policy::secret_redactor::detect_secret_spans;
use tree_sitter::Tree;

use super::profiles::{self, Symbol};
use super::{
    CoordinateError, CoordinateErrorCode as Code, CoordinatesConfig, error, is_link,
    validate_relative_path,
};

pub(super) fn checked_file(root: &Path, path: &str) -> Result<PathBuf, CoordinateError> {
    validate_relative_path(path)?;
    let forbidden = || error(Code::FpForbiddenFile);
    let mut segments = path.split('/').peekable();
    if segments
        .peek()
        .is_some_and(|name| name.eq_ignore_ascii_case("observatory"))
    {
        return Err(forbidden());
    }
    let basename = segments
        .clone()
        .last()
        .expect("validated path")
        .to_ascii_lowercase();
    // The shared redactor checks content, while RepositoryContext defines the
    // file-name exclusions for that content policy. Keep the same exclusions
    // here, including the basename patterns required by CO-R10.
    if basename.starts_with(".env")
        || basename.starts_with("credentials.")
        || basename.starts_with("secrets.")
        || matches!(
            basename.as_str(),
            ".npmrc"
                | ".pypirc"
                | ".netrc"
                | "credentials"
                | "id_rsa"
                | "id_dsa"
                | "id_ecdsa"
                | "id_ed25519"
        )
        || basename.contains("service-account")
        || basename.contains("private-key")
        || [".pem", ".key", ".p12", ".pfx", ".crt", ".cer"]
            .iter()
            .any(|suffix| basename.ends_with(suffix))
        || segments.clone().any(|name| {
            [".git", ".ssh", ".aws"]
                .iter()
                .any(|excluded| name.eq_ignore_ascii_case(excluded))
        })
    {
        return Err(forbidden());
    }

    let canonical_root = fs::canonicalize(root).map_err(|_| forbidden())?;
    if !canonical_root.is_dir() {
        return Err(forbidden());
    }
    let mut candidate = canonical_root.clone();
    while let Some(segment) = segments.next() {
        candidate.push(segment);
        match fs::symlink_metadata(&candidate) {
            Ok(meta)
                if is_link(&meta)
                    || segments.peek().is_some() && !meta.is_dir()
                    || segments.peek().is_none() && !meta.is_file() =>
            {
                return Err(forbidden());
            }
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Ok(canonical_root.join(path));
            }
            Err(_) => return Err(forbidden()),
        }
    }
    let canonical = fs::canonicalize(&candidate).map_err(|_| forbidden())?;
    if !canonical.starts_with(&canonical_root) {
        return Err(forbidden());
    }
    Ok(canonical)
}

pub(super) fn read_source(root: &Path, path: &str) -> Result<String, CoordinateError> {
    let filename = checked_file(root, path)?;
    let mut file = File::open(&filename).map_err(|err| {
        error(if err.kind() == io::ErrorKind::NotFound {
            Code::FpNotFound
        } else {
            Code::FpForbiddenFile
        })
    })?;
    if !file
        .metadata()
        .is_ok_and(|metadata| metadata.is_file() && !is_link(&metadata))
        || checked_file(root, path)? != filename
    {
        return Err(error(Code::FpForbiddenFile));
    }
    let mut source = String::new();
    file.read_to_string(&mut source)
        .map_err(|_| error(Code::FpForbiddenFile))?;
    if source.contains('\0') {
        return Err(error(Code::FpForbiddenFile));
    }
    Ok(source)
}

pub(super) fn check_shape(fp: &str, config: &CoordinatesConfig) -> Result<(), CoordinateError> {
    let length = fp.chars().count();
    let trivial = fp.trim().trim_end_matches(';').trim_end();
    if !(config.fp_min_chars..=config.fp_max_chars).contains(&length)
        || fp.contains(['\r', '\n', '\0'])
        || matches!(trivial, "end" | "return" | "pass" | "break" | "continue")
        || !identifiers(fp).any(|word| word.chars().count() >= config.fp_min_identifier_chars)
    {
        return Err(error(Code::FpShape));
    }
    Ok(())
}

pub(super) fn identifiers(text: &str) -> impl Iterator<Item = &str> {
    text.split(|ch: char| ch != '_' && !ch.is_alphanumeric())
        .filter(|word| word.starts_with(|ch: char| ch == '_' || ch.is_alphabetic()))
}

pub(super) fn physical_lines(source: &str) -> Vec<Range<usize>> {
    let mut offset = 0;
    source
        .split_inclusive('\n')
        .map(|line| {
            let start = offset;
            offset += line.len();
            let content = line.strip_suffix('\n').map_or(line, |content| {
                content.strip_suffix('\r').unwrap_or(content)
            });
            start..start + content.len()
        })
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Occurrence {
    pub row: usize,
    pub bytes: Range<usize>,
}

pub(super) fn occurrences<'a>(
    source: &'a str,
    lines: &'a [Range<usize>],
    fp: &'a str,
    scope: Range<usize>,
) -> impl Iterator<Item = Occurrence> + 'a {
    let start_row = lines.partition_point(|line| line.end <= scope.start);
    let end_row = lines.partition_point(|line| line.start < scope.end);
    lines[start_row.min(end_row)..end_row]
        .iter()
        .enumerate()
        .flat_map(move |(row, line)| {
            let start = line.start.max(scope.start);
            let end = line.end.min(scope.end).max(start);
            source.as_bytes()[start..end]
                .windows(fp.len())
                .enumerate()
                .filter_map(move |(column, bytes)| {
                    (bytes == fp.as_bytes()).then_some(Occurrence {
                        row: row + start_row,
                        bytes: start + column..start + column + bytes.len(),
                    })
                })
        })
}

pub(super) fn unique_occurrence(
    source: &str,
    lines: &[Range<usize>],
    fp: &str,
    scope: Range<usize>,
) -> Result<Occurrence, CoordinateError> {
    let mut matches = occurrences(source, lines, fp, scope);
    let found = matches.next().ok_or_else(|| error(Code::FpNotFound))?;
    if matches.next().is_some() {
        return Err(error(Code::FpNotUnique));
    }
    Ok(found)
}

pub(super) fn symbol_scope<'a>(
    symbols: &'a [Symbol],
    locator: &str,
) -> Result<&'a Symbol, CoordinateError> {
    let mut scopes = symbols
        .iter()
        .filter(|symbol| symbol.public.locator == locator);
    let first = scopes.next().ok_or_else(|| error(Code::SymbolNotFound))?;
    if scopes.next().is_some() {
        return Err(error(Code::FpNotUnique));
    }
    Ok(first)
}

pub(super) fn check_source_line(
    fp: &str,
    line: Range<usize>,
    source: &str,
    tree: Option<&Tree>,
    config: &CoordinatesConfig,
) -> Result<(), CoordinateError> {
    let raw_line = &source[line.clone()];
    for text in [fp, raw_line] {
        let spans = detect_secret_spans(text).map_err(|_| error(Code::SanitizationFailed))?;
        if !spans.is_empty()
            || text
                .split(|ch: char| !ch.is_ascii_digit())
                .any(|digits| digits.len() > config.fp_max_digit_run)
            || contains_credential_url(text)
        {
            return Err(error(Code::FpSecret));
        }
    }
    let long_literal = if let Some(tree) = tree {
        let mut long = false;
        profiles::visit_nodes(tree.root_node(), |node| {
            if !long
                && node.start_byte() < line.end
                && line.start < node.end_byte()
                && string_literal(node.kind())
            {
                let token = profiles::text(node, source);
                long = literal_content(token)
                    .is_some_and(|contents| contents.chars().count() > config.fp_max_string_chars);
            }
        });
        long
    } else {
        quoted_ranges(raw_line).any(|bytes| {
            raw_line[bytes].chars().count().saturating_sub(2) > config.fp_max_string_chars
        })
    };
    if long_literal
        || quoted_ranges(fp)
            .any(|bytes| fp[bytes].chars().count().saturating_sub(2) > config.fp_max_string_chars)
    {
        return Err(error(Code::FpSecret));
    }
    Ok(())
}

pub(super) fn string_literal(kind: &str) -> bool {
    matches!(
        kind,
        "string"
            | "string_literal"
            | "raw_string_literal"
            | "verbatim_string_literal"
            | "interpolated_string_expression"
            | "template_string"
            | "system_lib_string"
    )
}

fn literal_content(token: &str) -> Option<&str> {
    let start = token.find(['"', '\'', '`'])?;
    let delimiter = token.as_bytes()[start];
    let end = token.rfind(char::from(delimiter))?;
    let triple = end >= start + 5
        && token.as_bytes()[start..start + 3]
            .iter()
            .all(|&ch| ch == delimiter)
        && token.as_bytes()[end - 2..=end]
            .iter()
            .all(|&ch| ch == delimiter);
    let quotes = if triple { 3 } else { 1 };
    token.get(start + quotes..end.saturating_sub(quotes - 1))
}

pub(super) fn quoted_ranges(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut chars = text.char_indices();
    std::iter::from_fn(move || {
        let (start, delimiter) = chars.find(|(_, ch)| matches!(ch, '\'' | '"'))?;
        while let Some((end, ch)) = chars.next() {
            if ch == '\\' {
                chars.next();
            } else if ch == delimiter {
                return Some(start..end + 1);
            }
        }
        None
    })
}

fn contains_credential_url(text: &str) -> bool {
    text.match_indices("://").any(|(index, _)| {
        let authority = &text[index + 3..];
        let authority = authority
            .split(|ch: char| {
                ch.is_whitespace() || matches!(ch, '/' | '?' | '#' | '"' | '\'' | '`' | '<' | '>')
            })
            .next()
            .unwrap_or_default();
        authority
            .rsplit_once('@')
            .is_some_and(|(user_info, host)| !user_info.is_empty() && !host.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_literals_on_one_line_are_ambiguous() {
        let text = "\r\nabcabcabcabc\r\n";
        let lines = physical_lines(text);
        let error = unique_occurrence(text, &lines, "abcabcabc", 0..text.len()).unwrap_err();
        assert_eq!(error.code, Code::FpNotUnique);
    }

    #[test]
    fn sensitive_basenames_are_blocked_without_reading_or_resolving_them() {
        let dir = tempfile::tempdir().expect("checkout");
        for path in [
            "DIR/.Env",
            "config/CREDENTIALS.toml",
            "config/.NETRC",
            "certs/service.PFX",
        ] {
            assert_eq!(
                checked_file(dir.path(), path).unwrap_err().code,
                Code::FpForbiddenFile
            );
        }
        assert_eq!(
            checked_file(dir.path(), "src:stream").unwrap_err().code,
            Code::InvalidCoordinates
        );
    }
}
