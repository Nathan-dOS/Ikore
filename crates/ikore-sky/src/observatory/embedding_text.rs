use super::{
    ObservatoryError, check_no_secrets, detect_fence_open, extract_lines_from_text,
    find_closing_backticks, is_fence_close, is_thematic_break, is_valid_constellation_id,
    is_valid_star_id, looks_like_unknown_callout_field, parse_atx_heading,
    parse_constellation_frontmatter, split_body_and_human_notes, strip_spans_with_spaces,
};

/// Extracts searchable visible text using the same heading, fence and Line syntax
/// as the Observatory parser.
pub(crate) fn embedding_markdown_text(markdown: &str) -> Result<String, ObservatoryError> {
    check_no_secrets(markdown)?;
    let (_, body) = parse_constellation_frontmatter(markdown)?;
    let (body, _) = split_body_and_human_notes(&body)?;
    let mut fence = None;
    let mut star_body = false;
    let mut output = Vec::new();
    let mut prose = Vec::new();

    for raw_line in body.lines() {
        let quoted = raw_line.strip_prefix('>');
        let line = quoted
            .map(|text| text.strip_prefix(' ').unwrap_or(text))
            .unwrap_or(raw_line);

        if let Some((quoted_fence, active)) = fence {
            if quoted_fence && quoted.is_none() {
                fence = None;
            } else {
                if is_fence_close(line, active) {
                    fence = None;
                }
                continue;
            }
        }
        if let Some(opened) = detect_fence_open(line) {
            flush_prose(&mut prose, &mut output);
            fence = Some((quoted.is_some(), opened));
            continue;
        }
        if line.starts_with("    ") || line.starts_with('\t') {
            flush_prose(&mut prose, &mut output);
            continue;
        }

        if quoted.is_none() {
            if star_body {
                flush_prose(&mut prose, &mut output);
                star_body = false;
            }
            if let Some((level, title)) = parse_atx_heading(line) {
                flush_prose(&mut prose, &mut output);
                let heading = clean_embedding_text(title);
                if level > 1 && !heading.is_empty() {
                    output.push(heading);
                }
                continue;
            }
        } else if line.starts_with("[!") {
            flush_prose(&mut prose, &mut output);
            star_body = line.starts_with("[!star]");
            continue;
        }
        if line.trim().is_empty()
            || is_thematic_break(line.trim())
            || (star_body && looks_like_unknown_callout_field(line.trim()).is_some())
        {
            flush_prose(&mut prose, &mut output);
        } else {
            prose.push(line);
        }
    }
    flush_prose(&mut prose, &mut output);
    Ok(output.join("\n"))
}

/// Removes inline Markdown code, Lines, standalone wikilinks, and inline fields.
pub(crate) fn clean_embedding_text(text: &str) -> String {
    let without_blocks = strip_code_blocks(text);
    let without_code = strip_code_spans(&without_blocks);
    without_code
        .lines()
        .filter_map(|line| {
            let cleaned = clean_line(line);
            (!cleaned.is_empty()).then_some(cleaned)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn flush_prose(prose: &mut Vec<&str>, output: &mut Vec<String>) {
    if !prose.is_empty() {
        let cleaned = clean_embedding_text(&prose.join("\n"));
        if !cleaned.is_empty() {
            output.push(cleaned);
        }
        prose.clear();
    }
}

fn strip_code_blocks(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut fence = None;
    for line in text.lines() {
        if let Some(active) = fence {
            if is_fence_close(line, active) {
                fence = None;
            }
        } else if let Some(opened) = detect_fence_open(line) {
            fence = Some(opened);
        } else if !(line.starts_with("    ") || line.starts_with('\t')) {
            output.push_str(line);
            output.push('\n');
        }
    }
    output
}

fn strip_code_spans(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut remaining = text;
    while let Some(open) = remaining.find('`') {
        output.push_str(&remaining[..open]);
        let ticks = remaining[open..]
            .bytes()
            .take_while(|&byte| byte == b'`')
            .count();
        if let Some(end) = find_closing_backticks(remaining, open + ticks, ticks) {
            output.push(' ');
            remaining = &remaining[end..];
        } else {
            output.push_str(&remaining[open..open + ticks]);
            remaining = &remaining[open + ticks..];
        }
    }
    output.push_str(remaining);
    output
}

fn clean_line(line: &str) -> String {
    let without_links = strip_spans_with_spaces(line, &extract_lines_from_text(line));
    let line = without_links.trim();
    if line
        .split_once("::")
        .is_some_and(|(key, _)| is_inline_field_key(key))
    {
        return String::new();
    }

    strip_inline_fields(line)
        .split_whitespace()
        .filter(|word| {
            let id = word.trim_matches(|c: char| !(c.is_ascii_alphanumeric() || c == '_'));
            !is_valid_constellation_id(id) && !is_valid_star_id(id)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn strip_inline_fields(line: &str) -> String {
    let mut output = String::with_capacity(line.len());
    let mut remaining = line;
    while let Some(index) = remaining.find(['[', '(']) {
        let open = remaining.as_bytes()[index];
        let close = if open == b'[' { ']' } else { ')' };
        output.push_str(&remaining[..index]);
        let after_open = &remaining[index + 1..];

        if let Some(end) = after_open.find(close)
            && after_open[..end]
                .split_once("::")
                .is_some_and(|(key, _)| is_inline_field_key(key))
        {
            output.push(' ');
            remaining = &after_open[end + 1..];
        } else {
            output.push(char::from(open));
            remaining = after_open;
        }
    }
    output.push_str(remaining);
    output
}

fn is_inline_field_key(key: &str) -> bool {
    let key = key.trim();
    key.starts_with(|c: char| c.is_ascii_alphabetic())
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-'))
}
