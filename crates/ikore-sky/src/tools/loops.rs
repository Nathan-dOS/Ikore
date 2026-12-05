//! The basic tool loop of API executors and the turn loop of Path C (`ST-R09`, `ST-R11`, `C28`).
//!
//! Both loops call the same core as MCP: [`super::dispatch_api_tool_call`]. The API loop hands
//! each result back to the same model under its call ID until the model answers or the round
//! limit stops it. The Path C loop runs one closed operation per CLI turn and resumes the same
//! session with the result; a turn that is not an operation is the final answer.

use serde_json::Value;

use super::{
    ExecutorSkyPolicy, PathCOperation, SkyToolHost, ToolErrorCode, ToolErrorEnvelope,
    dispatch_api_tool_call, parse_and_dispatch_path_c_turn_with_key,
};
use crate::search::HostSearchContext;

/// One tool call the model asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct ApiToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

/// A tool result returned to the model under the call ID; always tool output, never
/// instructions (`TrustClass::ToolOutput`).
#[derive(Debug, Clone, PartialEq)]
pub struct ApiToolResult {
    pub call_id: String,
    pub content: Value,
    pub is_error: bool,
}

/// What the model did in a round.
#[derive(Debug, Clone, PartialEq)]
pub enum ModelTurn {
    Final(String),
    ToolCalls(Vec<ApiToolCall>),
}

/// The model side of the API loop; the host adapter of each provider implements it.
pub trait ApiToolModel {
    /// The next round, given the results of the previous round's calls (empty the first time).
    fn next_turn(&mut self, results: &[ApiToolResult]) -> Result<ModelTurn, String>;
}

/// Why a loop stopped without an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopStop {
    RoundLimit,
    Executor(String),
}

/// The final answer and the calls made on the way.
#[derive(Debug, Clone, PartialEq)]
pub struct LoopOutcome {
    pub answer: String,
    pub rounds: usize,
    pub calls: usize,
}

fn as_result(call_id: &str, result: Result<Value, ToolErrorEnvelope>) -> ApiToolResult {
    match result {
        Ok(content) => ApiToolResult {
            call_id: call_id.to_owned(),
            content,
            is_error: false,
        },
        Err(envelope) => ApiToolResult {
            call_id: call_id.to_owned(),
            content: serde_json::to_value(envelope).unwrap_or(Value::Null),
            is_error: true,
        },
    }
}

/// Runs the basic API tool loop for at most `max_rounds` model rounds (`ST-R09`, `C28`).
pub fn run_api_tool_loop(
    host: &SkyToolHost,
    context: &HostSearchContext,
    policy: &ExecutorSkyPolicy,
    model: &mut dyn ApiToolModel,
    max_rounds: usize,
) -> Result<LoopOutcome, LoopStop> {
    let mut results = Vec::new();
    let mut calls = 0;
    for round in 1..=max_rounds {
        match model.next_turn(&results).map_err(LoopStop::Executor)? {
            ModelTurn::Final(answer) => {
                return Ok(LoopOutcome {
                    answer,
                    rounds: round,
                    calls,
                });
            }
            ModelTurn::ToolCalls(requested) => {
                results = requested
                    .iter()
                    .map(|call| {
                        calls += 1;
                        as_result(
                            &call.id,
                            dispatch_api_tool_call(
                                host,
                                context,
                                policy,
                                &call.id,
                                &call.name,
                                &call.arguments,
                            ),
                        )
                    })
                    .collect();
            }
        }
    }
    Err(LoopStop::RoundLimit)
}

/// The CLI side of Path C: one turn of the same session, resumed with the previous result.
pub trait PathCSession {
    /// Runs a turn; `resume_with` is the JSON result of the previous operation, if any.
    fn turn(&mut self, resume_with: Option<&str>) -> Result<String, String>;
}

fn looks_like_operation(output: &str) -> bool {
    serde_json::from_str::<Value>(output.trim())
        .ok()
        .and_then(|value| value.as_object().cloned())
        .is_some_and(|object| {
            object.keys().any(|key| {
                matches!(
                    key.as_str(),
                    "search" | "read_star" | "propose_stars" | "propose_constellation"
                )
            })
        })
}

/// Runs one Path C operation, or returns `None` for a final answer.
pub fn path_c_reply(
    host: &SkyToolHost,
    context: &HostSearchContext,
    policy: &ExecutorSkyPolicy,
    output: &str,
    call_key: &str,
) -> Option<Value> {
    if !looks_like_operation(output) {
        return None;
    }
    Some(
        match parse_and_dispatch_path_c_turn_with_key(host, context, policy, output, call_key) {
            Ok((_operation, result)) => result,
            Err(envelope) => serde_json::to_value(envelope).unwrap_or(Value::Null),
        },
    )
}

/// Runs Path C for at most `max_turns` CLI turns (`ST-R11`). A malformed operation is answered
/// with `invalid_query` on the next turn, so the executor can correct it.
pub fn run_path_c(
    host: &SkyToolHost,
    context: &HostSearchContext,
    policy: &ExecutorSkyPolicy,
    session: &mut dyn PathCSession,
    turn_prefix: &str,
    max_turns: usize,
) -> Result<LoopOutcome, LoopStop> {
    let mut resume: Option<String> = None;
    for turn in 1..=max_turns {
        let output = session
            .turn(resume.as_deref())
            .map_err(LoopStop::Executor)?;
        let key = format!("{turn_prefix}:{turn}");
        let Some(reply) = path_c_reply(host, context, policy, &output, &key) else {
            return Ok(LoopOutcome {
                answer: output,
                rounds: turn,
                calls: turn - 1,
            });
        };
        resume = Some(reply.to_string());
    }
    Err(LoopStop::RoundLimit)
}

/// Whether a closed Path C payload names one operation only (`ST-R11`).
pub fn is_closed_operation(raw: &str) -> bool {
    serde_json::from_str::<PathCOperation>(raw.trim()).is_ok()
}

/// The refusal Path C returns for anything that is not one closed operation.
pub fn path_c_refusal() -> ToolErrorEnvelope {
    ToolErrorEnvelope::of(ToolErrorCode::InvalidQuery)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::search::SearchQueryType;
    use crate::search::tests::published_observatory;
    use crate::tools::{ExecutionId, ProjectSkySetup, SkyCapability, StepRegistration};

    fn host(dir: &std::path::Path) -> SkyToolHost {
        let checkout = dir.join("checkout");
        published_observatory::seed_checkout(&checkout);
        let host = SkyToolHost::new();
        host.attach_project(ProjectSkySetup {
            project_id: "proj-1".to_owned(),
            checkout_root: checkout,
            index_data_dir: dir.join("index"),
            branch_ref: "main".to_owned(),
            head_oid: "h".to_owned(),
            recent_pulsations: Vec::new(),
        })
        .expect("attach");
        host.open_step(StepRegistration::own_project(
            ExecutionId("exec-1".to_owned()),
            "proj-1",
            2,
            3,
        ))
        .expect("step");
        host
    }

    fn context() -> HostSearchContext {
        HostSearchContext {
            project_id: "proj-1".to_owned(),
            branch_ref: "main".to_owned(),
            head_oid: "h".to_owned(),
            execution_id: "exec-1".to_owned(),
            active_feature_constellation: None,
            required_context_paths: Vec::new(),
            active_stage_role: None,
            stage_allowed_kinds: None,
        }
    }

    fn policy() -> ExecutorSkyPolicy {
        ExecutorSkyPolicy {
            executor_id: "api".to_owned(),
            host_context_only: false,
            capabilities: vec![
                SkyCapability::Search(SearchQueryType::Path),
                SkyCapability::ReadStar,
            ],
            query_limit: 2,
            proposal_limit: 3,
        }
    }

    /// Asks for a path search, then reads the first Star it got, then answers with its text.
    struct ScriptedModel {
        seen: Vec<Vec<ApiToolResult>>,
    }

    impl ApiToolModel for ScriptedModel {
        fn next_turn(&mut self, results: &[ApiToolResult]) -> Result<ModelTurn, String> {
            self.seen.push(results.to_vec());
            Ok(match self.seen.len() {
                1 => ModelTurn::ToolCalls(vec![ApiToolCall {
                    id: "call-a".to_owned(),
                    name: "search".to_owned(),
                    arguments: json!({"queries": [{"type": "path", "path": "src/billing"}]}),
                }]),
                2 => {
                    let id = results[0].content["results"][0]["stars"][0]["id"].clone();
                    ModelTurn::ToolCalls(vec![
                        ApiToolCall {
                            id: "call-b".to_owned(),
                            name: "read_star".to_owned(),
                            arguments: json!({"id": id}),
                        },
                        ApiToolCall {
                            id: "call-c".to_owned(),
                            name: "propose_stars".to_owned(),
                            arguments: json!({"items": []}),
                        },
                    ])
                }
                _ => ModelTurn::Final(
                    results[0].content["star"]["text"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                ),
            })
        }
    }

    #[test]
    fn the_api_loop_returns_each_result_to_the_same_model_by_call_id() {
        let dir = tempfile::tempdir().expect("dir");
        let host = host(dir.path());
        let mut model = ScriptedModel { seen: Vec::new() };
        let outcome =
            run_api_tool_loop(&host, &context(), &policy(), &mut model, 5).expect("answer");
        assert_eq!(
            outcome.answer,
            "Shipping is added to the item subtotal when calculating an order total."
        );
        assert_eq!((outcome.rounds, outcome.calls), (3, 3));
        let second = &model.seen[2];
        assert_eq!(second[0].call_id, "call-b");
        assert!(!second[0].is_error);
        assert_eq!(second[1].call_id, "call-c");
        assert!(
            second[1].is_error,
            "an empty proposal is refused, the loop goes on"
        );
        assert_eq!(second[1].content["error"]["code"], "invalid_proposal");
    }

    struct ForeverSearching;

    impl ApiToolModel for ForeverSearching {
        fn next_turn(&mut self, _results: &[ApiToolResult]) -> Result<ModelTurn, String> {
            Ok(ModelTurn::ToolCalls(vec![ApiToolCall {
                id: "again".to_owned(),
                name: "search".to_owned(),
                arguments: json!({"queries": [{"type": "path", "path": "src"}]}),
            }]))
        }
    }

    #[test]
    fn the_round_limit_stops_a_model_that_never_answers() {
        let dir = tempfile::tempdir().expect("dir");
        let host = host(dir.path());
        assert_eq!(
            run_api_tool_loop(&host, &context(), &policy(), &mut ForeverSearching, 3),
            Err(LoopStop::RoundLimit)
        );
    }

    /// A CLI that sends one search, then a malformed operation, then its answer.
    struct ScriptedCli {
        resumed_with: Vec<Option<String>>,
    }

    impl PathCSession for ScriptedCli {
        fn turn(&mut self, resume_with: Option<&str>) -> Result<String, String> {
            self.resumed_with.push(resume_with.map(str::to_owned));
            Ok(match self.resumed_with.len() {
                1 => r#"{"search":[{"type":"path","path":"src/billing"}]}"#.to_owned(),
                2 => r#"{"search":[],"read_star":{"id":"x"}}"#.to_owned(),
                _ => "Shipping is part of the total.".to_owned(),
            })
        }
    }

    #[test]
    fn path_c_resumes_the_same_session_with_each_result_and_debits_the_same_balance() {
        let dir = tempfile::tempdir().expect("dir");
        let host = host(dir.path());
        let mut cli = ScriptedCli {
            resumed_with: Vec::new(),
        };
        let outcome =
            run_path_c(&host, &context(), &policy(), &mut cli, "turn", 5).expect("answer");
        assert_eq!(outcome.answer, "Shipping is part of the total.");
        assert_eq!(outcome.calls, 2);
        let first: Value =
            serde_json::from_str(cli.resumed_with[1].as_deref().expect("result")).expect("json");
        assert_eq!(first["budget"]["used"], 1);
        let refused: Value =
            serde_json::from_str(cli.resumed_with[2].as_deref().expect("refusal")).expect("json");
        assert_eq!(refused["error"]["code"], "invalid_query");
        assert!(!is_closed_operation(
            r#"{"search":[],"read_star":{"id":"x"}}"#
        ));
        assert!(is_closed_operation(r#"{"read_star":{"id":"x"}}"#));
        assert_eq!(path_c_refusal().error.code, ToolErrorCode::InvalidQuery);
    }
}
