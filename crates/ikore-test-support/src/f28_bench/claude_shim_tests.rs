use super::*;

const FINISHED: &str = r#"{"kind":"invocation","invocation":"a","effort":"medium","maxThinkingTokens":"12000","envNames":["CLAUDE_CODE_DISABLE_AUTO_MEMORY","MAX_THINKING_TOKENS"],"sky":true}
{"kind":"init","invocation":"a","model":"claude-haiku-5-5"}
{"kind":"message","invocation":"a","id":"m1","model":"claude-haiku-5-5","usage":{"input_tokens":2,"cache_read_input_tokens":100,"output_tokens":1}}
{"kind":"result","invocation":"a","usage":{"input_tokens":4,"output_tokens":79,"output_tokens_details":{"thinking_tokens":30}},"modelUsage":{"claude-haiku-5-5":{"inputTokens":4,"outputTokens":79,"cacheReadInputTokens":8901,"cacheCreationInputTokens":2579}}}
"#;

#[test]
fn a_finished_call_counts_its_result_once_and_keeps_each_type() {
    let summary = summarize(FINISHED);
    assert_eq!(
        summary.tokens,
        Tokens {
            input: 4,
            cache_read: 8901,
            cache_write: 2579,
            output: 79,
            reasoning: 30
        }
    );
    assert_eq!(summary.tokens.total(), 4 + 8901 + 2579 + 79);
    assert_eq!(
        (summary.calls, summary.completed_calls, summary.sky_calls),
        (1, 1, 1)
    );
    assert_eq!(summary.efforts, BTreeSet::from(["medium".to_owned()]));
    assert_eq!(
        summary.thinking_budgets,
        BTreeSet::from(["12000".to_owned()])
    );
    assert_eq!(summary.divergence(), None);
}

#[test]
fn an_unfinished_call_counts_the_highest_usage_of_each_message() {
    // Partial frames repeat a message with growing usage; a delta closes the latest one.
    let records = r#"{"kind":"invocation","invocation":"b"}
{"kind":"message","invocation":"b","id":"m1","model":"claude-haiku-5-5","usage":{"input_tokens":10,"output_tokens":1}}
{"kind":"delta","invocation":"b","usage":{"output_tokens":40}}
{"kind":"message","invocation":"b","id":"m1","model":"claude-haiku-5-5","usage":{"input_tokens":10,"output_tokens":1}}
{"kind":"message","invocation":"b","id":"m2","model":"claude-haiku-5-5","usage":{"input_tokens":5,"output_tokens":2}}
"#;
    let summary = summarize(records);
    assert_eq!(summary.tokens.input, 15);
    assert_eq!(summary.tokens.output, 42);
    assert_eq!(summary.completed_calls, 0);
}

#[test]
fn any_other_model_asked_or_reported_is_a_divergence() {
    assert!(is_authorized_model("claude-haiku-5-5-20261001"));
    for other in ["claude-haiku-4-5", "claude-sonnet-5-6", "claude-haiku-5-50"] {
        assert!(!is_authorized_model(other), "{other}");
    }
    let side = r#"{"kind":"result","invocation":"c","usage":{},"modelUsage":{"claude-haiku-5-5":{},"claude-haiku-4-5-20251001":{}}}"#;
    assert_eq!(
        summarize(side).divergence().as_deref(),
        Some("claude-haiku-4-5-20251001")
    );
    let asked = r#"{"kind":"refused","invocation":"d","model":null}"#;
    assert_eq!(
        summarize(asked).divergence().as_deref(),
        Some("none at none")
    );
    let effort =
        r#"{"kind":"refused","invocation":"d","model":"claude-haiku-5-5","effort":"high"}"#;
    assert_eq!(
        summarize(effort).divergence().as_deref(),
        Some("claude-haiku-5-5 at high")
    );
    let notice = r#"{"kind":"message","invocation":"e","id":"m","model":"<synthetic>"}"#;
    assert_eq!(summarize(notice).divergence(), None);
}

#[test]
fn the_stream_is_reduced_to_counts_and_names() {
    let line = r#"{"type":"assistant","message":{"id":"m1","model":"claude-haiku-5-5","content":[{"type":"text","text":"secret answer"}],"usage":{"input_tokens":1}}}"#;
    let records = observe(line, "f");
    assert_eq!(records.len(), 1);
    assert!(!records[0].to_string().contains("secret answer"));
    let args = vec![
        "--json-schema".to_owned(),
        r#"{"type":"object"}"#.to_owned(),
        "--model".to_owned(),
    ];
    assert_eq!(recorded_args(&args)[1], "<17 bytes>");
}
