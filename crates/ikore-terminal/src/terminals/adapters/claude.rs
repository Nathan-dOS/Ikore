use super::{
    ActionFrame, ActionStatus, CliAdapter, CliBackend, CliCapabilities, CliFailureKind,
    CliInvocationRequest, CliOutputFormat, CliProcessSpec, NormalizedCliFrame,
    PermissionCapability, PermissionGuarantee, SubagentFrameEvent, SubagentPhase, TerminalError,
    TerminalEventKind, ThinkingLevel, Value, append_model, base_capabilities,
    classify_failure_text, classify_structured_error, event_type, extract_visible_text,
    normalize_json_frame_with, parse_timestamp_value, sanitize_cli_frame_text,
    version_supports_contract,
};

/// Claude Code subagent tool names verified from 2.1.325 `init.tools` + legacy `Agent` (`I35`, `AGT-07`).
pub(super) const CLAUDE_SUBAGENT_TOOLS: &[&str] =
    &["Task", "Agent", "ListAgents", "SendMessage", "TaskStop"];

pub(super) struct ClaudeAdapter;

impl CliAdapter for ClaudeAdapter {
    fn capabilities(&self, version: Option<&str>) -> CliCapabilities {
        CliCapabilities {
            action_frames: true,
            ..base_capabilities(
                CliOutputFormat::JsonLines,
                true,
                version_supports_contract(CliBackend::Claude, version),
                &[
                    ThinkingLevel::Low,
                    ThinkingLevel::Medium,
                    ThinkingLevel::High,
                ],
                true,
                true,
                false,
            )
        }
    }

    fn build_process_spec(
        &self,
        request: CliInvocationRequest,
    ) -> Result<CliProcessSpec, TerminalError> {
        let mut args = [
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--permission-mode",
            // Plan mode upgrades Haiku sessions to Sonnet for planning.
            // dontAsk keeps read tools available while denying prompts.
            "dontAsk",
            "--tools",
            "Read,Glob,Grep",
            "--disallowedTools",
            "mcp__*",
        ]
        .map(str::to_owned)
        .to_vec();
        if let Some(session_id) = request.resume_session_id.as_ref() {
            args.extend(["--resume".into(), session_id.clone()]);
        }
        append_model(&mut args, request.model.as_deref());
        let model_profile = request.model_profile.as_deref().or_else(|| {
            (request.thinking_level != ThinkingLevel::Default)
                .then_some(request.thinking_level.as_str())
        });
        if let Some(model_profile) = model_profile {
            args.extend(["--effort".into(), model_profile.into()]);
        }
        let environment = model_profile
            .and_then(thinking_budget)
            .map(|budget| vec![("MAX_THINKING_TOKENS".into(), budget.to_string())])
            .unwrap_or_default();
        if let Some(mut schema) = request.schema {
            // Claude Code currently validates the supplied schema against a
            // registry that does not resolve draft/2020-12's meta URI. The
            // v4 Claude flavor already omits it; retaining this adapter guard
            // makes the argv contract safe for every caller.
            if let Some(object) = schema.as_object_mut() {
                object.remove("$schema");
            }
            args.extend(["--json-schema".into(), serde_json::to_string(&schema)?]);
        }
        Ok(CliProcessSpec {
            executable: request.executable,
            args,
            environment,
            stdin_payload: request.prompt.into_bytes(),
            resume_session_id: request.resume_session_id,
        })
    }

    fn normalize_frame(&self, stream: &str, bytes: &[u8]) -> NormalizedCliFrame {
        normalize_json_frame_with(
            CliBackend::Claude,
            stream,
            bytes,
            |value| match event_type(value) {
                _ if error_message(value).is_some() => TerminalEventKind::Error,
                // Plan-quota telemetry for the meter (ADR-028), never model text.
                "system" | "rate_limit_event" => TerminalEventKind::System,
                "result" => TerminalEventKind::Completed,
                "error" => TerminalEventKind::Error,
                "user" => TerminalEventKind::ToolResult,
                "stream_event" => {
                    let delta_type = value
                        .pointer("/event/delta/type")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if delta_type.contains("tool") {
                        TerminalEventKind::ToolUse
                    } else {
                        TerminalEventKind::Message
                    }
                }
                "assistant" => {
                    let has_tool = value
                        .pointer("/message/content")
                        .and_then(Value::as_array)
                        .is_some_and(|blocks| {
                            blocks.iter().any(|block| {
                                block.get("type").and_then(Value::as_str) == Some("tool_use")
                            })
                        });
                    if has_tool {
                        TerminalEventKind::ToolUse
                    } else {
                        TerminalEventKind::Message
                    }
                }
                _ => TerminalEventKind::Message,
            },
            refine_frame,
        )
    }

    fn auth_probe_args(&self) -> Option<&'static [&'static str]> {
        Some(&["auth", "status"])
    }

    fn classify_failure(&self, _exit_code: Option<i32>, stderr: &str) -> CliFailureKind {
        let diagnostic = stderr.to_ascii_lowercase();
        if diagnostic.contains("failed to authenticate")
            || diagnostic.contains("oauth session expired")
        {
            return CliFailureKind::AuthenticationRequired;
        }
        classify_failure_text(stderr)
    }

    fn permission_guarantee(&self, capability: PermissionCapability) -> PermissionGuarantee {
        match capability {
            PermissionCapability::WriteFiles
            | PermissionCapability::RunCommands
            | PermissionCapability::Internet
            | PermissionCapability::ExternalMcp
            | PermissionCapability::ForbidSubagents => PermissionGuarantee::Enforced,
            PermissionCapability::ReadFiles
            | PermissionCapability::SkySearch
            | PermissionCapability::ConsultAgent
            | PermissionCapability::AskDeveloper => PermissionGuarantee::PromptRequested,
        }
    }

    fn supports_subagent_detection(&self) -> bool {
        true
    }
}

/// Reads the tool calls and results a frame carries, marks its thinking
/// (ADR-040, M1), and extracts structured failure, quota-reset, retry, and
/// compaction signals directly from Claude's JSON fields (`I24`, `I29`, `I32`).
fn refine_frame(value: &Value, frame: &mut NormalizedCliFrame) {
    refine_structured_signal(value, frame);
    refine_subagent_signal(value, frame);
    if frame.kind == TerminalEventKind::Error {
        return;
    }
    match event_type(value) {
        "assistant" => refine_assistant(value, frame),
        "user" => refine_tool_results(value, frame),
        "stream_event" => {
            let block = value
                .pointer("/event/content_block/type")
                .and_then(Value::as_str);
            let delta = value.pointer("/event/delta/type").and_then(Value::as_str);
            if matches!(block, Some("thinking" | "redacted_thinking"))
                || matches!(delta, Some("thinking_delta" | "signature_delta"))
            {
                frame.is_reasoning = true;
            }
        }
        // 2.1.325 estimates the thinking it streams.
        "system" if value.get("subtype").and_then(Value::as_str) == Some("thinking_tokens") => {
            frame.is_reasoning = true;
        }
        _ => {}
    }
}

fn refine_subagent_signal(value: &Value, frame: &mut NormalizedCliFrame) {
    let ts = value.get("timestamp").and_then(parse_timestamp_value);
    let parent_tool_use_id = value
        .get("parent_tool_use_id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .map(str::to_owned);

    match event_type(value) {
        "assistant" => {
            let mut found_spawn = false;
            if let Some(blocks) = value.pointer("/message/content").and_then(Value::as_array) {
                for block in blocks {
                    if block.get("type").and_then(Value::as_str) != Some("tool_use") {
                        continue;
                    }
                    let tool_name = block
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if !CLAUDE_SUBAGENT_TOOLS
                        .iter()
                        .any(|known| known.eq_ignore_ascii_case(tool_name))
                    {
                        continue;
                    }
                    found_spawn = true;
                    let input = block.get("input").unwrap_or(&Value::Null);
                    let subagent_name = input
                        .get("subagent_type")
                        .or_else(|| input.get("name"))
                        .or_else(|| input.get("agent"))
                        .and_then(Value::as_str)
                        .unwrap_or(tool_name)
                        .to_owned();
                    let task = input
                        .get("description")
                        .or_else(|| input.get("prompt"))
                        .or_else(|| input.get("task"))
                        .and_then(Value::as_str)
                        .unwrap_or(tool_name)
                        .chars()
                        .take(160)
                        .collect();
                    let tool_use_id = block.get("id").and_then(Value::as_str).map(str::to_owned);
                    frame.signal.subagent_events.push(SubagentFrameEvent {
                        name: subagent_name,
                        task,
                        phase: if tool_name.eq_ignore_ascii_case("TaskStop") {
                            SubagentPhase::Finished
                        } else {
                            SubagentPhase::Started
                        },
                        tool_use_id,
                        parent_tool_use_id: parent_tool_use_id.clone(),
                        timestamp: ts,
                    });
                }
            }
            if !found_spawn && let Some(parent_id) = parent_tool_use_id {
                frame.signal.subagent_events.push(SubagentFrameEvent {
                    name: "subagent".to_owned(),
                    task: "subagent turn".to_owned(),
                    phase: SubagentPhase::Activity,
                    tool_use_id: None,
                    parent_tool_use_id: Some(parent_id),
                    timestamp: ts,
                });
            }
        }
        "user" => {
            if let Some(parent_id) = parent_tool_use_id {
                frame.signal.subagent_events.push(SubagentFrameEvent {
                    name: "subagent".to_owned(),
                    task: "subagent tool result".to_owned(),
                    phase: SubagentPhase::Activity,
                    tool_use_id: None,
                    parent_tool_use_id: Some(parent_id),
                    timestamp: ts,
                });
            }
            if let Some(blocks) = value.pointer("/message/content").and_then(Value::as_array) {
                for block in blocks {
                    if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                        continue;
                    }
                    let has_agent_meta = value
                        .pointer("/tool_use_result/agentId")
                        .or_else(|| value.pointer("/tool_use_result/subagent"))
                        .is_some();
                    if has_agent_meta {
                        let tool_use_id = block
                            .get("tool_use_id")
                            .and_then(Value::as_str)
                            .map(str::to_owned);
                        let name = value
                            .pointer("/tool_use_result/agentId")
                            .or_else(|| value.pointer("/tool_use_result/subagent"))
                            .and_then(Value::as_str)
                            .unwrap_or("subagent")
                            .to_owned();
                        frame.signal.subagent_events.push(SubagentFrameEvent {
                            name,
                            task: "subagent completed".to_owned(),
                            phase: SubagentPhase::Finished,
                            tool_use_id,
                            parent_tool_use_id: None,
                            timestamp: ts,
                        });
                    }
                }
            }
        }
        "result" => {
            let spawned = value
                .pointer("/subagent_stats/spawned")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            if spawned > 0 {
                frame.signal.subagent_events.push(SubagentFrameEvent {
                    name: "subagent".to_owned(),
                    task: format!("spawned={spawned}"),
                    phase: SubagentPhase::Finished,
                    tool_use_id: None,
                    parent_tool_use_id: None,
                    timestamp: ts,
                });
            }
        }
        _ => {}
    }
}

fn refine_structured_signal(value: &Value, frame: &mut NormalizedCliFrame) {
    let kind = event_type(value);
    if kind == "rate_limit_event" {
        if let Some(info) = value.get("rate_limit_info") {
            let status = info
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let window = info
                .get("rateLimitType")
                .or_else(|| info.get("rate_limit_type"))
                .or_else(|| info.get("window"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let reset_at = info
                .get("resetsAt")
                .or_else(|| info.get("resets_at"))
                .or_else(|| info.get("reset_at"))
                .and_then(parse_timestamp_value);
            if !matches!(status, "allowed" | "allowed_warning" | "") {
                frame.is_waiting = true;
                frame.signal.failure_kind = Some(CliFailureKind::QuotaExhausted);
                frame.signal.quota_window = window;
                frame.signal.quota_reset_at = reset_at;
                frame.signal.provider_code = Some(status.to_owned());
            }
        }
        return;
    }
    if kind == "system" {
        let subtype = value
            .get("subtype")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if subtype == "api_retry" {
            frame.is_waiting = true;
            frame.signal.failure_kind = Some(CliFailureKind::CliRetrying);
            frame.signal.http_status = value
                .get("error_status")
                .or_else(|| value.get("status"))
                .and_then(Value::as_u64)
                .and_then(|s| u16::try_from(s).ok());
            frame.signal.retry_attempt = value
                .get("attempt")
                .and_then(Value::as_u64)
                .and_then(|a| u32::try_from(a).ok());
            frame.signal.provider_code = value
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_owned);
            return;
        }
        if matches!(
            subtype,
            "compact_boundary" | "compaction" | "context_compacted" | "auto_compact"
        ) {
            frame.signal.is_compaction = true;
            frame.signal.compacted_at = value.get("timestamp").and_then(parse_timestamp_value);
            return;
        }
    }
    if kind == "api_retry" {
        frame.is_waiting = true;
        frame.signal.failure_kind = Some(CliFailureKind::CliRetrying);
        frame.signal.http_status = value
            .get("error_status")
            .or_else(|| value.get("api_error_status"))
            .and_then(Value::as_u64)
            .and_then(|s| u16::try_from(s).ok());
        frame.signal.retry_attempt = value
            .get("attempt")
            .and_then(Value::as_u64)
            .and_then(|a| u32::try_from(a).ok());
        return;
    }
    if frame.kind == TerminalEventKind::Error
        || value.get("api_error_status").is_some()
        || value.get("api_error_type").is_some()
        || value.get("error").is_some()
    {
        let status = value
            .get("api_error_status")
            .or_else(|| value.pointer("/error/status"))
            .or_else(|| value.get("status"))
            .and_then(Value::as_u64)
            .and_then(|s| u16::try_from(s).ok());
        let code = value
            .get("api_error_type")
            .or_else(|| value.get("error"))
            .or_else(|| value.pointer("/error/type"))
            .or_else(|| value.pointer("/error/code"))
            .and_then(Value::as_str);
        let msg = error_message(value);
        if let Some(failure) =
            classify_structured_error(status, code, false, msg.as_deref().or(Some(&frame.content)))
        {
            frame.signal.failure_kind = Some(failure);
            frame.signal.http_status = status;
            frame.signal.provider_code = code.map(str::to_owned);
        }
    }
}

fn content_blocks(value: &Value) -> &[Value] {
    value
        .pointer("/message/content")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// A message's text, its tool calls and its thinking go apart: the text stays
/// the model's message, each call becomes an action, and a message that only
/// thinks is reasoning.
fn refine_assistant(value: &Value, frame: &mut NormalizedCliFrame) {
    let mut text = Vec::new();
    let mut thinking = false;
    for block in content_blocks(value) {
        match block.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(part) = block
                    .get("text")
                    .and_then(Value::as_str)
                    .filter(|part| !part.is_empty())
                {
                    text.push(part);
                }
            }
            Some("tool_use") => frame.actions.push(ActionFrame::call(
                CliBackend::Claude,
                block.get("id").and_then(Value::as_str).map(str::to_owned),
                block
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
                block.get("input").unwrap_or(&Value::Null),
            )),
            Some("thinking" | "redacted_thinking") => thinking = true,
            _ => {}
        }
    }
    if frame.actions.is_empty() && !thinking {
        return;
    }
    if text.is_empty() {
        // The calls' inputs (a file to write, a plan) are never the message.
        frame.is_text = false;
        frame.is_reasoning = thinking && frame.actions.is_empty();
    } else {
        frame.kind = TerminalEventKind::Message;
        frame.content = sanitize_cli_frame_text(text.join("\n").as_bytes());
        frame.is_text = true;
    }
}

/// Each `tool_result` block answers the call with its `tool_use_id`. Its text
/// is the result's output, the content the event carried before (ADR-040, 3.4).
fn refine_tool_results(value: &Value, frame: &mut NormalizedCliFrame) {
    for block in content_blocks(value) {
        if block.get("type").and_then(Value::as_str) != Some("tool_result") {
            continue;
        }
        let key = block.get("tool_use_id").and_then(Value::as_str);
        let status = if denied_by_permission(value, key) {
            ActionStatus::Denied
        } else if block.get("is_error").and_then(Value::as_bool) == Some(true) {
            ActionStatus::Error
        } else {
            ActionStatus::Ok
        };
        frame.actions.push(ActionFrame::result(
            key.map(str::to_owned),
            status,
            None,
            extract_visible_text(block).map(|text| sanitize_cli_frame_text(text.as_bytes())),
        ));
    }
    if !frame.actions.is_empty() {
        frame.is_text = false;
    }
}

/// Claude records the permission decision of each call beside its result: a
/// refusal there is the structured signal `denied` needs.
fn denied_by_permission(value: &Value, key: Option<&str>) -> bool {
    let Some(key) = key else {
        return false;
    };
    value
        .get("tool_result_meta")
        .and_then(Value::as_array)
        .is_some_and(|entries| {
            entries.iter().any(|entry| {
                entry.get("id").and_then(Value::as_str) == Some(key)
                    && matches!(
                        entry
                            .pointer("/permission_decision/decision")
                            .and_then(Value::as_str),
                        Some("deny" | "denied" | "reject" | "rejected")
                    )
            })
        })
}

/// Claude emits local API failures as assistant messages with a placeholder
/// model. These diagnostics are not model output or generation attestation.
pub(super) fn error_message(value: &Value) -> Option<String> {
    let synthetic_error = event_type(value) == "assistant"
        && value.pointer("/message/model").and_then(Value::as_str) == Some("<synthetic>")
        && (value.get("is_api_error_message").and_then(Value::as_bool) == Some(true)
            || value
                .get("error")
                .and_then(Value::as_str)
                .is_some_and(|error| !error.is_empty()));
    let result_error = event_type(value) == "result"
        && value.get("is_error").and_then(Value::as_bool) == Some(true);
    if !synthetic_error && !result_error {
        return None;
    }
    let text = if synthetic_error {
        value
            .pointer("/message/content")
            .and_then(Value::as_array)
            .map(|blocks| {
                blocks
                    .iter()
                    .filter(|block| block["type"] == "text")
                    .filter_map(|block| block["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
    } else {
        value
            .get("result")
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    Some(
        text.filter(|text| !text.trim().is_empty())
            .unwrap_or_else(|| "Claude CLI reported an API error without a diagnostic.".into()),
    )
}

/// Hard cap on one turn's thinking for a role set to a lower effort. On the
/// same prompt, Haiku 4.5 thought about 2,100 tokens by default and about
/// 1,040 with a 2,048 cap (29.3 s → 17.5 s, 2026-09-26). Specification and
/// Contract spent 70–77 % of their time thinking. High and above keep the CLI
/// default, and so does a role left on its default level.
fn thinking_budget(level: &str) -> Option<u32> {
    match level {
        "low" => Some(4_096),
        "medium" => Some(12_000),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn haiku_launch_does_not_enable_plan_mode_model_upgrade() {
        let spec = ClaudeAdapter
            .build_process_spec(CliInvocationRequest {
                executable: std::path::PathBuf::from(r"C:\Tools\claude.exe"),
                backend: CliBackend::Claude,
                model: Some("haiku".into()),
                model_profile: None,
                thinking_level: ThinkingLevel::Default,
                prompt: "Read the project".into(),
                schema_file: None,
                schema: None,
                custom_args: Vec::new(),
                resume_session_id: None,
            })
            .unwrap();
        assert!(
            spec.args
                .windows(2)
                .any(|pair| pair == ["--model", "haiku"])
        );
        assert!(
            spec.args
                .windows(2)
                .any(|pair| pair == ["--permission-mode", "dontAsk"])
        );
        assert!(
            spec.args
                .windows(2)
                .any(|pair| pair == ["--tools", "Read,Glob,Grep"])
        );
        assert!(
            !spec
                .args
                .windows(2)
                .any(|pair| pair == ["--permission-mode", "plan"])
        );
    }

    #[test]
    fn a_lower_thinking_level_caps_claude_thinking_and_default_leaves_it_alone() {
        let spec = |thinking_level, model_profile: Option<&str>| {
            ClaudeAdapter
                .build_process_spec(CliInvocationRequest {
                    executable: std::path::PathBuf::from(r"C:\Tools\claude.exe"),
                    backend: CliBackend::Claude,
                    model: Some("haiku".into()),
                    model_profile: model_profile.map(str::to_owned),
                    thinking_level,
                    prompt: "Specify the batch".into(),
                    schema_file: None,
                    schema: None,
                    custom_args: Vec::new(),
                    resume_session_id: None,
                })
                .unwrap()
        };
        let budget = |spec: &CliProcessSpec| {
            spec.environment
                .iter()
                .find(|(name, _)| name == "MAX_THINKING_TOKENS")
                .map(|(_, value)| value.clone())
        };
        let low = spec(ThinkingLevel::Low, None);
        assert_eq!(budget(&low).as_deref(), Some("4096"));
        assert!(low.args.windows(2).any(|pair| pair == ["--effort", "low"]));
        assert_eq!(
            budget(&spec(ThinkingLevel::Medium, None)).as_deref(),
            Some("12000")
        );
        assert_eq!(budget(&spec(ThinkingLevel::High, None)), None);
        assert_eq!(budget(&spec(ThinkingLevel::Default, None)), None);
        // A catalog profile wins over the role's level, as it does for `--effort`.
        assert_eq!(
            budget(&spec(ThinkingLevel::High, Some("low"))).as_deref(),
            Some("4096")
        );
    }

    #[test]
    fn rate_limit_events_are_system_telemetry_not_model_text() {
        let line = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../ikore-test-support/fixtures/quota/claude/rate-limit-event.jsonl"
        ))
        .unwrap();
        let frame = ClaudeAdapter.normalize_frame("stdout", line.trim().as_bytes());
        assert_eq!(frame.kind, TerminalEventKind::System);
        assert!(!frame.is_text && !frame.is_model_generation);
    }

    #[test]
    fn message_start_captures_generation_identity_and_invocation_lineage() {
        let frame = ClaudeAdapter.normalize_frame(
            "stdout",
            br#"{"type":"stream_event","parent_tool_use_id":"tool-parent","agent_id":"agent-child","event":{"type":"message_start","message":{"id":"msg-17","model":"claude-haiku-4-5-20251001"}}}"#,
        );
        assert!(frame.is_model_generation);
        assert_eq!(
            frame.observed_model.as_deref(),
            Some("claude-haiku-4-5-20251001")
        );
        assert_eq!(frame.message_id.as_deref(), Some("msg-17"));
        assert_eq!(frame.parent_invocation_id.as_deref(), Some("tool-parent"));
        assert_eq!(frame.agent_id.as_deref(), Some("agent-child"));
    }

    #[test]
    fn session_initialization_does_not_count_as_an_assistant_generation() {
        let frame = ClaudeAdapter.normalize_frame(
            "stdout",
            br#"{"type":"system","subtype":"init","model":"claude-haiku-4-5-20251001"}"#,
        );
        assert!(!frame.is_model_generation);
        assert_eq!(
            frame.observed_model.as_deref(),
            Some("claude-haiku-4-5-20251001")
        );
    }

    #[test]
    fn synthetic_api_errors_are_diagnostics_and_never_model_generations() {
        for marker in [
            serde_json::json!({"is_api_error_message":true}),
            serde_json::json!({"error":"authentication_failed"}),
        ] {
            let mut event = serde_json::json!({"type":"assistant","message":{
            "id":"auth-error","model":"<synthetic>","content":[{
                "type":"text","text":"Failed to authenticate: OAuth session expired and could not be refreshed"
            }]}});
            event
                .as_object_mut()
                .unwrap()
                .extend(marker.as_object().unwrap().clone());
            let frame = ClaudeAdapter.normalize_frame("stdout", event.to_string().as_bytes());
            assert_eq!(frame.kind, TerminalEventKind::Error);
            assert!(!frame.is_model_generation);
            assert_eq!(frame.observed_model.as_deref(), Some("<synthetic>"));
            assert!(frame.content.contains("OAuth session expired"));
        }
        assert_eq!(
            ClaudeAdapter.classify_failure(
                None,
                "Failed to authenticate: OAuth session expired and could not be refreshed"
            ),
            CliFailureKind::AuthenticationRequired
        );
    }

    #[test]
    fn synthetic_without_an_error_marker_and_real_model_errors_still_require_attestation() {
        for (model, marker) in [
            ("<synthetic>", serde_json::json!({})),
            (
                "claude-sonnet-5",
                serde_json::json!({"is_api_error_message":true,"error":"unknown"}),
            ),
        ] {
            let mut event = serde_json::json!({"type":"assistant","message":{
                "id":"untrusted","model":model,"content":[{"type":"text","text":"answer"}]}});
            event
                .as_object_mut()
                .unwrap()
                .extend(marker.as_object().unwrap().clone());
            let frame = ClaudeAdapter.normalize_frame("stdout", event.to_string().as_bytes());
            assert!(frame.is_model_generation);
            assert_eq!(frame.observed_model.as_deref(), Some(model));
        }
    }

    #[test]
    fn synthetic_error_without_text_remains_a_failure_and_companion_reads_early_errors() {
        let event = serde_json::json!({"type":"assistant","is_api_error_message":true,
            "message":{"model":"<synthetic>","content":[]}});
        let frame = ClaudeAdapter.normalize_frame("stdout", event.to_string().as_bytes());
        assert_eq!(frame.kind, TerminalEventKind::Error);
        assert!(!frame.is_model_generation);
        assert_eq!(
            frame.content,
            "Claude CLI reported an API error without a diagnostic."
        );
        assert_eq!(
            crate::terminals::claude_companion_error(&event.to_string()),
            Some(frame.content)
        );
    }
}
