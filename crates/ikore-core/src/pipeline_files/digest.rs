//! The bounded failure excerpt a return round sends back to the agent (`N215`, `F28-Q49`).
//!
//! Only the part that failed goes back: failing test names and messages, the build error, the
//! difference between the artifact and its type, or the reviewer's opinion. The whole output is
//! redacted before anything is cut, so a secret split across two lines or fragments is gone
//! before splitting; the excerpt is then ordered, deduplicated and truncated the same way every
//! time, within a line and a byte ceiling. The full log stays in the run's history.

use ikore_contracts::loop_contract::{
    ArtifactTypeDiffV1, FailedCheckV1, LoopFailureDigestV1, LoopTrigger,
};

/// Lines an excerpt may carry (`F28-Q49`: protective ceiling, provisional until measured with
/// real models).
pub const MAX_DIGEST_LINES: usize = 80;
/// Bytes an excerpt may carry, whatever its lines.
pub const MAX_DIGEST_BYTES: usize = 16 * 1024;
/// Bytes one line keeps before it is cut.
pub const MAX_DIGEST_LINE_BYTES: usize = 400;
/// Failing tests listed before the rest is counted.
pub const MAX_DIGEST_TESTS: usize = 20;

fn redact(text: &str) -> String {
    crate::secret_redactor::redact_secrets(text)
        .map(|result| result.text)
        .unwrap_or_else(|_| "[content unavailable after sanitization]".into())
}

fn cut_line(line: &str) -> String {
    let line = line.trim_end();
    if line.len() <= MAX_DIGEST_LINE_BYTES {
        return line.to_owned();
    }
    let mut end = MAX_DIGEST_LINE_BYTES - '…'.len_utf8();
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &line[..end])
}

/// Failing tests of a `cargo test`/libtest style output, in the order they appear: the first
/// [`MAX_DIGEST_TESTS`] with their message, then how many more failed.
fn failing_tests(output: &str, clipped: &mut bool) -> Vec<FailedCheckV1> {
    let lines: Vec<&str> = output.lines().collect();
    let mut names: Vec<&str> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut headers: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("test ")
            && let Some(name) = rest.strip_suffix(" ... FAILED")
            && seen.insert(name.trim())
        {
            names.push(name.trim());
        } else if let Some(name) = trimmed
            .strip_prefix("---- ")
            .and_then(|rest| rest.strip_suffix(" stdout ----"))
        {
            headers.entry(name).or_insert(index);
        }
    }
    let total = names.len();
    let mut checks: Vec<FailedCheckV1> = names
        .into_iter()
        .take(MAX_DIGEST_TESTS)
        .map(|name| {
            let message = headers
                .get(name)
                .map(|&start| {
                    let mut kept = lines[start + 1..]
                        .iter()
                        .take_while(|line| {
                            let line = line.trim();
                            !line.starts_with("---- ") && line != "failures:"
                        })
                        .filter(|line| !line.trim().is_empty() && !line.contains("note: run with"))
                        .take(7)
                        .map(|line| cut_line(line))
                        .collect::<Vec<_>>();
                    if kept.len() > 6 {
                        *clipped = true;
                        kept.truncate(6);
                    }
                    kept.join("\n")
                })
                .unwrap_or_default();
            FailedCheckV1 {
                name: cut_line(name),
                message: if message.is_empty() {
                    "Failed.".to_owned()
                } else {
                    message
                },
            }
        })
        .collect();
    if total > MAX_DIGEST_TESTS {
        checks.truncate(MAX_DIGEST_TESTS - 1);
        checks.push(FailedCheckV1 {
            name: format!("… and {} more failing tests", total - checks.len()),
            message: "See the run's log for the complete list.".into(),
        });
    }
    checks
}

/// Compiler errors with their location lines; otherwise the last lines of the output.
fn build_error(output: &str, clipped: &mut bool) -> Option<String> {
    let lines: Vec<&str> = output.lines().collect();
    let mut picked: Vec<String> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("error[") || trimmed.starts_with("error:") {
            let entry = cut_line(line);
            if picked.contains(&entry) {
                continue;
            }
            picked.push(entry);
            if picked.len() > MAX_DIGEST_LINES {
                break;
            }
            if let Some(next) = lines.get(index + 1)
                && next.trim_start().starts_with("-->")
            {
                picked.push(cut_line(next));
            }
        }
    }
    if picked.is_empty() {
        let mut tail: Vec<String> = lines
            .iter()
            .rev()
            .filter(|line| !line.trim().is_empty())
            .take(13)
            .map(|line| cut_line(line))
            .collect();
        if tail.len() > 12 {
            *clipped = true;
            tail.truncate(12);
        }
        if tail.is_empty() {
            return None;
        }
        picked = tail.into_iter().rev().collect();
    }
    Some(picked.join("\n"))
}

/// Cuts a digest to the line and byte ceilings, always the same way for the same input.
pub(crate) fn bounded(mut digest: LoopFailureDigestV1) -> LoopFailureDigestV1 {
    fn fit(value: &mut String, lines: usize) -> bool {
        let clean = redact(value);
        let mut clipped = false;
        let mut kept = Vec::new();
        for (index, line) in clean.lines().enumerate() {
            if index >= lines {
                clipped = true;
                break;
            }
            let cut = cut_line(line);
            if cut != line {
                clipped = true;
            }
            kept.push(cut);
        }
        *value = kept.join("\n");
        clipped
    }
    // Several host judges construct a digest directly. Bound every field before counting
    // bytes or removing lines, even for a configurable 64-Star batch.
    digest.truncated |= digest.failed_tests.len() > MAX_DIGEST_TESTS;
    digest.failed_tests.truncate(MAX_DIGEST_TESTS);
    for check in &mut digest.failed_tests {
        digest.truncated |= fit(&mut check.name, 1);
        digest.truncated |= fit(&mut check.message, 6);
    }
    for value in [
        digest.build_error.as_mut(),
        digest.reviewer_opinion.as_mut(),
    ]
    .into_iter()
    .flatten()
    {
        digest.truncated |= fit(value, MAX_DIGEST_LINES);
    }
    if let Some(diff) = &mut digest.artifact_type_diff {
        digest.truncated |= fit(&mut diff.expected, 1);
        digest.truncated |= fit(&mut diff.found, 20);
    }
    if digest
        .failed_tests
        .last()
        .is_some_and(|check| check.name.starts_with("… and "))
    {
        digest.truncated = true;
    }
    let shorten = |text: &mut String, keep: usize| -> bool {
        let lines: Vec<&str> = text.lines().collect();
        if lines.len() <= keep {
            return false;
        }
        *text = lines[..keep].join("\n");
        true
    };
    while digest.line_count() > MAX_DIGEST_LINES
        || serde_json::to_string(&digest).map_or(0, |json| json.len()) > MAX_DIGEST_BYTES
    {
        digest.truncated = true;
        if let Some(text) = digest.build_error.as_mut()
            && text.lines().count() > 1
        {
            let keep = text.lines().count() - 1;
            shorten(text, keep);
            continue;
        }
        if let Some(text) = digest.reviewer_opinion.as_mut()
            && text.lines().count() > 1
        {
            let keep = text.lines().count() - 1;
            shorten(text, keep);
            continue;
        }
        if let Some(check) = digest
            .failed_tests
            .iter_mut()
            .rev()
            .find(|check| check.message.lines().count() > 1)
        {
            let keep = check.message.lines().count() - 1;
            shorten(&mut check.message, keep);
            continue;
        }
        if let Some(diff) = digest.artifact_type_diff.as_mut()
            && diff.found.lines().count() > 1
        {
            let keep = diff.found.lines().count() - 1;
            shorten(&mut diff.found, keep);
            continue;
        }
        if digest.failed_tests.len() > 1 {
            digest.failed_tests.pop();
            continue;
        }
        // One line too long in bytes: cut it hard.
        for text in [
            digest.build_error.as_mut(),
            digest.reviewer_opinion.as_mut(),
        ]
        .into_iter()
        .flatten()
        {
            text.truncate(text.floor_char_boundary(MAX_DIGEST_BYTES / 2));
        }
        for check in &mut digest.failed_tests {
            check
                .message
                .truncate(check.message.floor_char_boundary(MAX_DIGEST_BYTES / 4));
        }
        break;
    }
    digest
}

/// The excerpt of a failed host check command.
pub fn from_check_output(command: &str, output: &str) -> LoopFailureDigestV1 {
    let output = redact(output);
    let mut clipped = false;
    let tests = failing_tests(&output, &mut clipped);
    clipped |= command.trim_end().len() > MAX_DIGEST_LINE_BYTES
        || output
            .lines()
            .any(|line| line.trim_end().len() > MAX_DIGEST_LINE_BYTES);
    let build = tests.is_empty().then(|| {
        let command = cut_line(&redact(command));
        match build_error(&output, &mut clipped) {
            Some(error) => format!("`{command}` failed:\n{error}"),
            None => format!("`{command}` failed."),
        }
    });
    bounded(LoopFailureDigestV1 {
        trigger: LoopTrigger::HostCheckFailed,
        failed_tests: tests,
        build_error: build,
        artifact_type_diff: None,
        reviewer_opinion: None,
        truncated: clipped,
    })
}

/// The excerpt of a commit hook that refused the delivery: the rule first, then what the hook
/// printed (`N126`, `OF7`).
pub fn from_hook_failure(rule: &str, output: &str) -> LoopFailureDigestV1 {
    let output = redact(output);
    let rule = redact(rule);
    let clipped = rule.len() > MAX_DIGEST_LINE_BYTES
        || rule.lines().count() > 1
        || output.lines().count() > 40
        || output
            .lines()
            .any(|line| line.trim_end().len() > MAX_DIGEST_LINE_BYTES);
    let rule = cut_line(rule.lines().next().unwrap_or_default());
    let lines: Vec<String> = output.lines().take(40).map(cut_line).collect();
    bounded(LoopFailureDigestV1 {
        trigger: LoopTrigger::HostCheckFailed,
        failed_tests: Vec::new(),
        build_error: Some(format!("{rule}\n{}", lines.join("\n"))),
        artifact_type_diff: None,
        reviewer_opinion: None,
        truncated: clipped,
    })
}

/// The excerpt of an answer that broke its declared output contract.
pub fn from_invalid_artifact(expected: &str, found: &str) -> LoopFailureDigestV1 {
    let expected = redact(expected);
    let found = redact(found);
    let clipped = expected.len() > MAX_DIGEST_LINE_BYTES
        || expected.lines().count() > 1
        || found.lines().count() > 20
        || found
            .lines()
            .any(|line| line.trim_end().len() > MAX_DIGEST_LINE_BYTES);
    bounded(LoopFailureDigestV1 {
        trigger: LoopTrigger::InvalidArtifact,
        failed_tests: Vec::new(),
        build_error: None,
        artifact_type_diff: Some(ArtifactTypeDiffV1 {
            expected: cut_line(expected.lines().next().unwrap_or_default()),
            found: found
                .lines()
                .take(20)
                .map(cut_line)
                .collect::<Vec<_>>()
                .join("\n"),
        }),
        reviewer_opinion: None,
        truncated: clipped,
    })
}

/// The excerpt of a reviewer that sent the work back.
pub fn from_reviewer(opinion: &str) -> LoopFailureDigestV1 {
    let opinion = redact(opinion);
    let clipped = opinion
        .lines()
        .take(MAX_DIGEST_LINES)
        .any(|line| line.trim_end().len() > MAX_DIGEST_LINE_BYTES);
    bounded(LoopFailureDigestV1 {
        trigger: LoopTrigger::ReviewerRejected,
        failed_tests: Vec::new(),
        build_error: None,
        artifact_type_diff: None,
        reviewer_opinion: Some(
            opinion
                .lines()
                .take(MAX_DIGEST_LINES + 1)
                .map(cut_line)
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        truncated: clipped,
    })
}

/// How the excerpt reads in the agent's prompt.
pub fn render(digest: &LoopFailureDigestV1) -> String {
    let mut text = String::new();
    match digest.trigger {
        LoopTrigger::HostCheckFailed => {
            text.push_str("The host's checks failed on your delivery.\n")
        }
        LoopTrigger::InvalidArtifact => {
            text.push_str("Your answer did not match the declared output.\n")
        }
        LoopTrigger::ReviewerRejected => text.push_str("The reviewer sent your work back.\n"),
    }
    for check in &digest.failed_tests {
        text.push_str(&format!("- {}: {}\n", check.name, check.message));
    }
    if let Some(error) = &digest.build_error {
        text.push_str(error);
        text.push('\n');
    }
    if let Some(diff) = &digest.artifact_type_diff {
        text.push_str(&format!(
            "Expected: {}\nFound:\n{}\n",
            diff.expected, diff.found
        ));
    }
    if let Some(opinion) = &digest.reviewer_opinion {
        text.push_str(opinion);
        text.push('\n');
    }
    if digest.truncated {
        text.push_str("(Excerpt shortened; the full log is in the run's history.)\n");
    }
    text
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "Digest tests feed fixed outputs.")]
mod tests {
    use super::*;

    #[test]
    fn failing_tests_are_named_with_their_message_only() {
        let output = "running 3 tests\ntest a::ok ... ok\ntest a::bad ... FAILED\ntest a::worse ... FAILED\n\nfailures:\n\n---- a::bad stdout ----\nthread 'a::bad' panicked at src/a.rs:3:5:\nassertion failed: x == 1\nnote: run with `RUST_BACKTRACE=1`\n---- a::worse stdout ----\nboom\n\nfailures:\n    a::bad\n";
        let digest = from_check_output("cargo test", output);
        assert_eq!(digest.failed_tests.len(), 2);
        assert_eq!(digest.failed_tests[0].name, "a::bad");
        assert!(digest.failed_tests[0].message.contains("assertion failed"));
        assert!(!digest.failed_tests[0].message.contains("RUST_BACKTRACE"));
        assert!(
            digest.validate(MAX_DIGEST_LINES).is_empty(),
            "{:?}",
            digest.validate(MAX_DIGEST_LINES)
        );
    }

    #[test]
    fn a_build_error_keeps_its_location() {
        let output = "Compiling x\nerror[E0308]: mismatched types\n --> src/main.rs:2:5\nerror: aborting due to 1 previous error\n";
        let digest = from_check_output("cargo build", output);
        let error = digest.build_error.unwrap();
        assert!(
            error.contains("error[E0308]") && error.contains("src/main.rs:2:5"),
            "{error}"
        );
    }

    #[test]
    fn huge_outputs_stay_within_the_ceilings_and_cut_the_same_way_twice() {
        let mut output = String::new();
        for index in 0..50_000 {
            output.push_str(&format!("test t{index} ... FAILED\n"));
        }
        output.push_str(&"x".repeat(200_000));
        let first = from_check_output("cargo test", &output);
        let second = from_check_output("cargo test", &output);
        assert_eq!(first, second, "deterministic");
        assert!(first.truncated);
        assert!(first.line_count() <= MAX_DIGEST_LINES);
        assert!(serde_json::to_string(&first).unwrap().len() <= MAX_DIGEST_BYTES);

        let wide = format!("error: {}\n", "é".repeat(100_000));
        let digest = from_check_output("cargo build", &wide);
        assert!(serde_json::to_string(&digest).unwrap().len() <= MAX_DIGEST_BYTES);
    }

    #[test]
    fn a_secret_never_reaches_the_excerpt() {
        let output = "error: token ghp_0123456789abcdefghijklmnopqrstuvwxyzAB leaked\n";
        let digest = from_check_output("cargo build", output);
        assert!(!render(&digest).contains("ghp_0123456789"));
        let digest = from_reviewer(
            "Use the key sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCDEF please",
        );
        assert!(!render(&digest).contains("abcdefghijklmnopqrstuvwxyz0123456789"));
    }

    #[test]
    fn bounded_does_not_flag_crlf_or_trailing_newline_as_truncated() {
        let input = LoopFailureDigestV1 {
            trigger: LoopTrigger::HostCheckFailed,
            failed_tests: vec![FailedCheckV1 {
                name: "check_a".into(),
                message: "line one\r\nline two\r\n".into(),
            }],
            build_error: Some("err line\n".into()),
            artifact_type_diff: None,
            reviewer_opinion: Some("looks ok\r\n".into()),
            truncated: false,
        };
        let out = bounded(input);
        assert!(!out.truncated, "CRLF or trailing newline is not truncation");
        assert_eq!(out.failed_tests[0].message, "line one\nline two");
        assert_eq!(out.build_error.as_deref(), Some("err line"));
    }
}
