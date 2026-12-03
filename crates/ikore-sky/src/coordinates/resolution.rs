use std::collections::HashSet;
use std::ops::Range;

use super::fingerprints::{self, Occurrence};
use super::profiles::{self, Candidate, Symbol};
use super::{
    CoordinateError, CoordinateErrorCode as Code, CoordinateResolution, CoordinateState,
    CoordinatesConfig, LanguageProfile, SourceFile, error,
};

pub(super) fn pending() -> CoordinateResolution {
    CoordinateResolution {
        declared_symbol: None,
        resolved_symbol: None,
        line: None,
        state: CoordinateState::Pending,
        pending_symbol_update: false,
        suggested_fp: None,
    }
}

pub(super) fn stale(declared: Option<&str>) -> CoordinateResolution {
    CoordinateResolution {
        declared_symbol: declared.map(str::to_owned),
        state: CoordinateState::Stale,
        ..pending()
    }
}

pub(super) fn verified(
    declared: Option<&str>,
    resolved: Option<&str>,
    row: usize,
) -> CoordinateResolution {
    CoordinateResolution {
        declared_symbol: declared.map(str::to_owned),
        resolved_symbol: resolved.map(str::to_owned),
        line: Some(profiles::line_number(row)),
        state: CoordinateState::Verified,
        pending_symbol_update: declared != resolved,
        suggested_fp: None,
    }
}

pub(super) fn validate(
    file: &SourceFile,
    declared: Option<&str>,
    fp: &str,
    config: &CoordinatesConfig,
) -> Result<CoordinateResolution, CoordinateError> {
    let scope = if let Some(locator) = declared {
        match fingerprints::symbol_scope(&file.analysis.symbols, locator) {
            Ok(symbol) => symbol.bytes.clone(),
            Err(err) => {
                if fingerprints::occurrences(&file.source, &file.lines, fp, 0..file.source.len())
                    .next()
                    .is_some()
                {
                    return Err(err);
                }
                return Err(error(Code::FpNotFound));
            }
        }
    } else {
        0..file.source.len()
    };
    let found = file.checked_occurrence(fp, scope, config)?;
    Ok(verified(declared, declared, found.row))
}

pub(super) fn resolve(
    file: &SourceFile,
    declared: Option<&str>,
    fp: &str,
    config: &CoordinatesConfig,
) -> Result<CoordinateResolution, CoordinateError> {
    if let Some(locator) = declared
        && let Ok(scope) = fingerprints::symbol_scope(&file.analysis.symbols, locator)
    {
        match file.checked_occurrence(fp, scope.bytes.clone(), config) {
            Ok(found) => return Ok(verified(declared, declared, found.row)),
            Err(err) if err.code == Code::SanitizationFailed => return Err(err),
            Err(_) => {}
        }
    }
    match file.checked_occurrence(fp, 0..file.source.len(), config) {
        Ok(found) => {
            let resolved = most_specific(&file.analysis.symbols, &found);
            Ok(verified(declared, resolved, found.row))
        }
        Err(err) if err.code == Code::SanitizationFailed => Err(err),
        Err(err) => {
            let mut result = stale(declared);
            if err.code == Code::FpNotFound
                && let Some(locator) = declared
            {
                result.suggested_fp = suggest(file, locator, fp, config)?;
            }
            Ok(result)
        }
    }
}

fn most_specific<'a>(symbols: &'a [Symbol], occurrence: &Occurrence) -> Option<&'a str> {
    symbols
        .iter()
        .filter(|symbol| {
            symbol.bytes.start <= occurrence.bytes.start && occurrence.bytes.end <= symbol.bytes.end
        })
        .min_by_key(|symbol| symbol.bytes.len())
        .map(|symbol| symbol.public.locator.as_str())
}

pub(super) fn suggest(
    file: &SourceFile,
    locator: &str,
    old_fp: &str,
    config: &CoordinatesConfig,
) -> Result<Option<String>, CoordinateError> {
    let Ok(symbol) = fingerprints::symbol_scope(&file.analysis.symbols, locator) else {
        return Ok(None);
    };
    let candidates = match &symbol.candidate {
        Candidate::Declaration(bytes) => candidate_lines(file, bytes.clone(), None),
        Candidate::Body(bytes) => {
            let mut bytes = bytes.clone();
            if file.source[bytes.clone()].starts_with('{')
                && file.source[bytes.clone()].ends_with('}')
            {
                bytes.start += 1;
                bytes.end -= 1;
            }
            let spans = executable_ranges(file, &bytes);
            candidate_lines(file, bytes, Some(&spans))
        }
        Candidate::None => return Ok(None),
    };
    let mut valid = Vec::new();
    for candidate in candidates {
        if fingerprints::check_shape(candidate, config).is_err() {
            continue;
        }
        match file.checked_occurrence(candidate, symbol.bytes.clone(), config) {
            Ok(_) => valid.push(candidate),
            Err(err) if err.code == Code::SanitizationFailed => return Err(err),
            Err(_) => {}
        }
    }
    if let [only] = valid.as_slice() {
        return Ok(Some((*only).to_owned()));
    }
    if matches!(symbol.candidate, Candidate::Declaration(_)) {
        return Ok(None);
    }
    let profile = file.analysis.report.profile;
    let old_names = code_identifiers(old_fp, profile);
    let mut best_score = 0;
    let mut best = None;
    for candidate in valid {
        let names = code_identifiers(candidate, profile);
        let score = old_names.intersection(&names).count();
        if score > best_score {
            best = Some(candidate.to_owned());
            best_score = score;
        } else if score == best_score {
            best = None;
        }
    }
    Ok(best)
}

fn candidate_lines<'a>(
    file: &'a SourceFile,
    bytes: Range<usize>,
    executable: Option<&[Range<usize>]>,
) -> Vec<&'a str> {
    let first = file.lines.partition_point(|line| line.end <= bytes.start);
    let mut line_has_token = executable.map(|tokens| tokens.iter().peekable());
    file.lines[first..]
        .iter()
        .take_while(|line| line.start < bytes.end)
        .filter_map(|line| {
            let start = line.start.max(bytes.start);
            let end = line.end.min(bytes.end);
            if let Some(tokens) = &mut line_has_token {
                while tokens.peek().is_some_and(|token| token.end <= start) {
                    tokens.next();
                }
                if !tokens.peek().is_some_and(|token| token.start < end) {
                    return None;
                }
            }
            let trimmed = file.source[start..end].trim();
            (!trimmed.is_empty()).then_some(trimmed)
        })
        .collect()
}

fn executable_ranges(file: &SourceFile, body: &Range<usize>) -> Vec<Range<usize>> {
    let Some(tree) = &file.analysis.tree else {
        return Vec::new();
    };
    let mut ranges = Vec::new();
    let mut cursor = tree.root_node().walk();
    loop {
        let node = cursor.node();
        let overlaps = node.start_byte() < body.end && body.start < node.end_byte();
        let inside = body.start <= node.start_byte() && node.end_byte() <= body.end;
        let excluded = inside
            && (matches!(
                node.kind(),
                "function_definition"
                    | "function_declaration"
                    | "function_item"
                    | "class_definition"
                    | "class_declaration"
                    | "method_definition"
                    | "method_declaration"
                    | "local_function_statement"
                    | "decorated_definition"
                    | "arrow_function"
                    | "lambda"
                    | "pass_statement"
                    | "attribute_item"
                    | "attribute_list"
                    | "empty_statement"
            ) || node.kind().contains("comment")
                || node.kind() == "expression_statement"
                    && node.named_child_count() == 1
                    && node
                        .named_child(0)
                        .is_some_and(|child| fingerprints::string_literal(child.kind())));
        if overlaps && !excluded {
            if node.is_named()
                && inside
                && (node.child_count() == 0 || fingerprints::string_literal(node.kind()))
            {
                ranges.push(node.byte_range());
            } else if cursor.goto_first_child() {
                continue;
            }
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return ranges;
            }
        }
    }
}

fn code_identifiers(text: &str, profile: Option<LanguageProfile>) -> HashSet<&str> {
    let mut code = Vec::new();
    let mut spans = fingerprints::quoted_ranges(text).peekable();
    let mut start = 0;
    let mut index = 0;
    while index < text.len() {
        if let Some(quoted) = spans.peek()
            && quoted.start == index
        {
            code.push(&text[start..index]);
            index = quoted.end;
            start = index;
            spans.next();
            continue;
        }
        let tail = &text[index..];
        let line_comment = match profile {
            Some(LanguageProfile::Python) => tail.starts_with('#'),
            Some(_) => tail.starts_with("//"),
            None => false,
        };
        if line_comment {
            break;
        }
        if profile != Some(LanguageProfile::Python) && tail.starts_with("/*") {
            code.push(&text[start..index]);
            index = tail.find("*/").map_or(text.len(), |end| index + end + 2);
            start = index;
            while spans.peek().is_some_and(|quoted| quoted.start < index) {
                spans.next();
            }
        } else {
            index += tail
                .chars()
                .next()
                .expect("valid character boundary")
                .len_utf8();
        }
    }
    code.push(&text[start..index]);
    code.into_iter()
        .flat_map(fingerprints::identifiers)
        .filter(|word| !reserved_word(profile, word))
        .collect()
}

fn reserved_word(profile: Option<LanguageProfile>, word: &str) -> bool {
    let words = match profile {
        Some(LanguageProfile::Python) => {
            "False None True and as assert async await break class continue def del elif else except finally for from global if import in is lambda nonlocal not or pass raise return try while with yield"
        }
        Some(LanguageProfile::Rust) => {
            "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while"
        }
        Some(LanguageProfile::C) => {
            "auto break case char const continue default do double else enum extern float for goto if int long register return short signed sizeof static struct switch typedef union unsigned void volatile while"
        }
        Some(LanguageProfile::CSharp) => {
            "abstract as async await base bool break byte case catch char checked class const continue decimal default delegate do double else enum event explicit extern false finally fixed float for foreach goto if implicit in int interface internal is lock long namespace new null object operator out override params private protected public readonly ref return sbyte sealed short sizeof stackalloc static string struct switch this throw true try typeof uint ulong unchecked unsafe ushort using virtual void volatile while yield"
        }
        Some(LanguageProfile::TypeScript | LanguageProfile::JavaScript) => {
            "as async await break case catch class const continue debugger default delete do else enum export extends false finally for from function if implements import in instanceof interface let new null of package private protected public return static super switch this throw true try type typeof undefined var void while with yield"
        }
        None => "",
    };
    words
        .split_ascii_whitespace()
        .any(|keyword| keyword == word)
}
