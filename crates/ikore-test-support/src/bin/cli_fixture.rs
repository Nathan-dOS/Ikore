#![allow(
    clippy::unwrap_used,
    reason = "Test-only harnesses fail immediately when fixture setup is invalid"
)]
use std::env;
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[allow(clippy::zombie_processes)]
fn main() {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let executable_name = env::current_exe()
        .ok()
        .and_then(|path| {
            path.file_stem()
                .map(|name| name.to_string_lossy().to_ascii_lowercase())
        })
        .unwrap_or_default();
    // Feature 28 3B: `checker` plays a repository check command run by the host after a
    // delivery. It passes once `src/fixed.txt` exists in the workspace.
    if executable_name == "checker" {
        if std::path::Path::new("src/fixed.txt").is_file() {
            println!("test result: ok. 3 passed; 0 failed");
            return;
        }
        println!(
            "running 3 tests\ntest loop::fixed ... FAILED\n\nfailures:\n\n---- loop::fixed stdout ----\nassertion failed: src/fixed.txt exists\n\nfailures:\n    loop::fixed\n\ntest result: FAILED. 2 passed; 1 failed"
        );
        std::process::exit(101);
    }
    // Feature 28 3D: `gh` plays GitHub's CLI for the pull request and wait-for-checks nodes. The
    // checks it reports come one line at a time from `.git/fixture-gh-checks` (a JSON array or
    // `RATE_LIMIT`); each call writes what it was asked to `.git/fixture-gh-calls`.
    if executable_name == "gh" {
        exercise_gh_fixture(&args);
        return;
    }
    // `weakener` plays a repository command that rewrites a test behind the host's back.
    if executable_name == "weakener" {
        std::fs::write("weakener-ran", "yes").unwrap();
        std::fs::write("tests/check.txt", "assert nothing").unwrap();
        println!("rewrote tests/check.txt");
        return;
    }
    // Antigravity's CLI ships as `agy`; every other backend's file stem is its id.
    let official_backend = [
        ("codex", "codex"),
        ("claude", "claude"),
        ("gemini", "gemini"),
        ("opencode", "opencode"),
        ("agy", "antigravity"),
    ]
    .into_iter()
    .find(|(stem, _)| executable_name == *stem)
    .map(|(_, backend)| backend);
    // The state comes from the environment or, because the host launches CLIs with a scrubbed
    // environment, from a `<backend>.fixture-state` file next to the executable.
    let fixture_state = official_backend
        .and_then(|backend| {
            env::var(format!(
                "IKORE_CLI_FIXTURE_{}_STATE",
                backend.to_ascii_uppercase()
            ))
            .or_else(|_| {
                env::var(format!(
                    "HVC_CLI_FIXTURE_{}_STATE",
                    backend.to_ascii_uppercase()
                ))
            })
            .ok()
            .or_else(|| {
                let sibling = env::current_exe()
                    .ok()?
                    .with_file_name(format!("{backend}.fixture-state"));
                std::fs::read_to_string(sibling)
                    .ok()
                    .map(|state| state.trim().to_string())
            })
        })
        .unwrap_or_default();
    if args.iter().any(|arg| arg == "--version") {
        if fixture_state == "probe_failed" {
            eprintln!("fixture probe failed");
            std::process::exit(2);
        }
        if fixture_state == "unsupported" {
            println!("0.0.0-fixture");
        } else if fixture_state == "newer" || fixture_state == "newer_broken" {
            // Above every adapter's validated ceiling.
            println!("99.0.0");
        } else {
            println!(
                "{}",
                match official_backend.expect("backend fixture must be known") {
                    "codex" => "codex-cli 0.153.0-fixture",
                    "claude" => "2.1.81 (Claude Code)",
                    "gemini" => "0.59.0",
                    "opencode" => "1.18.17",
                    "antigravity" => "1.3.5",
                    _ => unreachable!(),
                }
            );
        }
        return;
    }
    if official_backend.is_some()
        && (args.windows(2).any(|pair| {
            matches!(pair, [first, second] if (first == "login" || first == "auth") && (second == "status" || second == "list"))
        }))
    {
        if fixture_state == "auth_required" {
            eprintln!("not logged in");
            std::process::exit(1);
        }
        println!("authenticated fixture");
        return;
    }
    // `agy -p /usage --output-format json`: the login check that also reports quota.
    if official_backend == Some("antigravity")
        && args
            .windows(2)
            .any(|pair| pair[0] == "-p" && pair[1] == "/usage")
    {
        if fixture_state == "auth_required" {
            eprintln!("error: You are not logged into Antigravity.");
            std::process::exit(1);
        }
        println!(
            "{}",
            include_str!("../../fixtures/cli/antigravity/current/usage.json").trim()
        );
        return;
    }
    // Claude Code's own usage request (`get_usage`): one control request in, one reply out, and it
    // waits for its input to close, as the real one does. `claude.fixture-usage.json` beside the
    // executable says other numbers. The Companion starts the same CLI with some of the same
    // arguments, so only the whole list tells this request.
    if official_backend == Some("claude")
        && args.iter().map(String::as_str).eq(CLAUDE_USAGE_ARGUMENTS)
    {
        exercise_claude_usage(&fixture_state);
        return;
    }
    if official_backend == Some("antigravity")
        && args.first().is_some_and(|argument| argument == "models")
    {
        if fixture_state == "catalog_failed" {
            eprintln!("fixture model catalog failed");
            std::process::exit(3);
        }
        print!(
            "{}",
            include_str!("../../fixtures/cli/antigravity/current/models.txt")
        );
        return;
    }
    if official_backend == Some("opencode")
        && args.first().is_some_and(|argument| argument == "models")
    {
        if fixture_state == "catalog_failed" {
            eprintln!("fixture model catalog failed");
            std::process::exit(3);
        }
        print!(
            "{}",
            include_str!("../../fixtures/cli/opencode/current/models-verbose.txt")
        );
        return;
    }
    // A self-updated CLI whose stream no longer matches the adapter contract: the prompt run
    // prints prose instead of frames and fails, so a contract validation must reject it.
    if fixture_state == "newer_broken" && official_backend.is_some() {
        let mut ignored = String::new();
        let _ = std::io::stdin().read_to_string(&mut ignored);
        println!("Welcome to the new CLI! Run `init` to get started.");
        eprintln!("unknown option: --output-format");
        std::process::exit(7);
    }
    let mode = value_after(&args, "--mode").unwrap_or("success");
    let heartbeat = value_after(&args, "--heartbeat").map(PathBuf::from);
    if mode == "f28-external-server" {
        run_external_server(&args);
        return;
    }
    if mode == "child" {
        heartbeat_loop(heartbeat.expect("child requires --heartbeat"));
    }
    if mode == "f28-load" {
        run_f28_load_worker(&args);
    }
    if mode == "sky-s15" {
        run_sky_s15_worker(&args);
        return;
    }

    let mut stdin = String::new();
    std::io::stdin().read_to_string(&mut stdin).unwrap();
    if let Some(expected) = value_after(&args, "--expect-stdin")
        && !stdin.contains(expected)
    {
        eprintln!("stdin mismatch fixture");
        std::process::exit(12);
    }
    // The real composition adapters are exercised with a quota failure in a fresh repair
    // turn. Only this test's temporary copies opt in; all answers stay on loopback.
    if let (Some(backend), Some(url)) =
        (official_backend, fixture_state.strip_prefix("f28-reserve="))
        && stdin.contains("You are the `")
        && stdin.contains("` worker")
    {
        assert!(url.starts_with("http://127.0.0.1:"));
        if backend == "opencode" {
            assert!(
                !stdin.contains("_repairer` worker"),
                "a resumable author must correct its own work"
            );
            if let Some(session) = value_after(&args, "--session") {
                assert_eq!(session, "fixture-native-session");
                let mut audit = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(
                        std::env::current_exe()
                            .unwrap()
                            .with_file_name("author-resumed"),
                    )
                    .unwrap();
                writeln!(audit, "{session}").unwrap();
                println!(
                    "{}",
                    serde_json::json!({"type":"error","error":{"name":"rate_limit_exceeded",
                    "data":{"statusCode":429,"message":"Rate limit reached"}}})
                );
                std::io::stdout().flush().unwrap();
                std::process::exit(1);
            } else {
                emit_official_text(backend, &args, r#"{"response":{}}"#);
            }
            return;
        }
        assert!(!args.iter().any(|arg| matches!(
            arg.as_str(),
            "--resume" | "resume" | "--continue" | "--session"
        )));
        assert!(!stdin.contains("## Handoff from an earlier session"));
        let repair =
            stdin.contains("`code_repairer` worker") || stdin.contains("`test_repairer` worker");
        if backend == "claude" {
            let exe = std::env::current_exe().unwrap();
            if let Ok(other) = std::fs::read_to_string(exe.with_file_name("forbidden-author")) {
                let wrong = std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|home| {
                    std::path::Path::new(&home)
                        .components()
                        .any(|c| c.as_os_str() == std::ffi::OsStr::new(&other))
                });
                let mut audit = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(exe.with_file_name("author-profiles"))
                    .unwrap();
                writeln!(audit, "{}", if wrong { "other-project" } else { "primary" }).unwrap();
            }
            if repair {
                println!(
                    "{}",
                    serde_json::json!({"type":"system","subtype":"init","model":"claude-haiku-4-5-20251001"})
                );
                println!(
                    "{}",
                    serde_json::json!({"type":"result","is_error":true,"result":"API Error: Rate limit reached"})
                );
            } else {
                // A malformed answer earns one correction in the very same block.
                emit_official_text(backend, &args, r#"{"response":{}}"#);
            }
        } else {
            assert_eq!(backend, "gemini");
            assert!(repair);
            assert_eq!(value_after(&args, "--model"), Some("gemini-2.5-flash"));
            let exe = std::env::current_exe().unwrap();
            if let Ok(other) = std::fs::read_to_string(exe.with_file_name("forbidden-account")) {
                let wrong = std::env::var_os("GEMINI_CLI_HOME").is_some_and(|home| {
                    std::path::Path::new(&home)
                        .components()
                        .any(|c| c.as_os_str() == std::ffi::OsStr::new(&other))
                });
                let mut audit = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(exe.with_file_name("reserve-profiles"))
                    .unwrap();
                writeln!(audit, "{}", if wrong { "other-project" } else { "primary" }).unwrap();
            }
            let body = serde_json::json!({"messages":[
                {"role":"system","content":between(&stdin,"<system>\n","\n</system>").unwrap()},
                {"role":"user","content":between(&stdin,"<user>\n","\n</user>").unwrap()}
            ],"reserve":true});
            let answer: serde_json::Value =
                serde_json::from_str(&http_post(url, &body.to_string())).unwrap();
            emit_official_text(
                backend,
                &args,
                answer["choices"][0]["message"]["content"].as_str().unwrap(),
            );
        }
        return;
    }
    // A resume on another model opens a new session with a summary of the
    // earlier one (PD10): record how this one was started, for the test.
    if stdin.contains("## Handoff from an earlier session")
        && let Ok(path) = env::current_exe()
    {
        let _ = std::fs::write(
            path.with_file_name(format!("{executable_name}.handoff")),
            format!("{}\n{stdin}", args.join(" ")),
        );
    }
    if official_backend == Some("claude") && fixture_state == "manual_session" {
        let exe = env::current_exe().unwrap();
        let session = exe.with_file_name("claude.session");
        let resumed = value_after(&args, "--resume");
        std::fs::write(
            exe.with_file_name(if resumed.is_some() {
                "claude.resume"
            } else {
                "claude.start"
            }),
            serde_json::to_vec(&args).unwrap(),
        )
        .unwrap();
        if let Some(id) = resumed {
            assert_eq!(
                std::fs::read_to_string(session).expect("manual session was not persisted"),
                id
            );
        } else if !args.iter().any(|arg| arg == "--no-session-persistence") {
            std::fs::write(session, "fixture-native-session").unwrap();
        }
    }
    // The Notes Scribe and the Documentation Reconciler (ADR-034 M5) run
    // under the same Companion restrictions as discovery.
    if stdin.contains("feature-discovery-fixture")
        || stdin.contains("notes-scribe-fixture")
        || stdin.contains("documentation-reconciler-fixture")
    {
        assert!(
            !std::path::Path::new("src/lib.rs").exists(),
            "Discovery must only receive host-selected context"
        );
        match official_backend {
            Some("codex") => {
                assert!(args.iter().any(|s| s == "--ignore-user-config"));
                assert!(args.iter().any(|s| s == "--ignore-rules"));
                assert!(
                    !args.iter().any(|s| s == "--ephemeral"),
                    "Automatic agents need a persisted Codex rollout for model verification"
                );
                assert!(
                    args.windows(2)
                        .any(|pair| pair == ["--sandbox", "read-only"])
                );
            }
            Some("claude") => assert!(args.iter().any(|s| s == "--strict-mcp-config")),
            Some("gemini") => assert!(env::var_os("GEMINI_CLI_SYSTEM_SETTINGS_PATH").is_some()),
            Some("opencode") => {
                assert_eq!(env::var("OPENCODE_PERMISSION").unwrap(), r#"{"*":"deny"}"#)
            }
            Some("antigravity") => {
                let directory = args
                    .iter()
                    .find_map(|arg| arg.strip_prefix("--gemini_dir="))
                    .expect("Antigravity discovery needs a private config directory");
                let settings = std::fs::read_to_string(
                    std::path::Path::new(directory).join("antigravity-cli/settings.json"),
                )
                .unwrap();
                assert!(
                    settings.contains("read_file(*)"),
                    "Discovery must deny reads"
                );
            }
            _ => panic!("Discovery cannot use Custom"),
        }
    }
    // The composed Integrator reads host-selected context only (ADR-032):
    // record what its working directory holds and the hardening it got.
    if stdin.contains("`integration_reviewer` worker")
        && let Ok(path) = env::current_exe()
    {
        let entries = std::fs::read_dir(".").map_or(0, |entries| entries.count());
        let _ = std::fs::write(
            path.with_file_name("integrator.fixture-scope"),
            format!(
                "entries={entries};project_files={};read_tools={}",
                std::path::Path::new("src").exists(),
                args.iter().any(|arg| arg == "Read,Glob,Grep")
            ),
        );
    }
    if let Some(backend) = official_backend {
        // The benchmark's BB3 delivery: one real edit and one new file in the copy.
        if stdin.starts_with("Implement the approved plan in this repository.") {
            assert_eq!(backend, "claude");
            assert!(args.iter().any(|arg| arg == "acceptEdits"));
            std::fs::write("src/lib.rs", "pub fn delivered() {}\n").unwrap();
            std::fs::create_dir_all("crates/extra/src").unwrap();
            std::fs::write("crates/extra/src/lib.rs", "pub fn added() {}\n").unwrap();
            emit_official_text(backend, &args, "src/lib.rs crates/extra/src/lib.rs");
            return;
        }
        // Feature 28 3E: the default Star Repairer and Sky Charter, over Path C. Each call is
        // counted, so a test proves how many times a default reached its agent.
        if stdin.contains("You are the Star Repairer of Ikore")
            || stdin.contains("You are the Sky Charter of Ikore")
            || stdin.contains("You are the Teodolito of Ikore")
        {
            if let Ok(path) = env::current_exe() {
                let calls = path.with_file_name("default-pipelines.calls");
                let mut log = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(calls)
                    .unwrap();
                let _ = writeln!(log, "{backend}");
            }
            let text = if stdin.contains("You are the Teodolito of Ikore") {
                teodolito_answer()
            } else if stdin.contains("summarizing modules") {
                module_summary_answer(&stdin)
            } else {
                default_pipeline_answer(&stdin)
            };
            emit_official_text(backend, &args, &text);
            return;
        }
        if stdin.contains("You are Amber, the Feature Agent of Ikore.")
            || stdin.contains("You are Compass, the Planner of Ikore.")
            || stdin.contains("You are Prumo, the independent Plan Reviewer of Ikore.")
            || stdin.contains("You are Sextant, the Assessor of Ikore.")
        {
            let text = create_feature_fixture_answer(&stdin, &args);
            emit_official_text(backend, &args, &text);
            return;
        }
        if stdin.contains("pipeline-step-fixture:sky-mcp") {
            assert_eq!(backend, "claude");
            let text = exercise_sky_mcp_fixture(&args);
            emit_official_text(backend, &args, &text);
            return;
        }
        if stdin.contains("pipeline-step-fixture:toolbox-mcp")
            || stdin.contains("pipeline-step-fixture:external-mcp")
        {
            assert_eq!(backend, "claude");
            let text = exercise_toolbox_mcp_fixture(
                &args,
                stdin.contains("pipeline-step-fixture:external-mcp"),
            );
            emit_official_text(backend, &args, &text);
            return;
        }
        // Feature 28 3C: the checkpoint Visualizer answers with an agent-written tree.
        if stdin.contains("You present a checkpoint of an Ikore pipeline") {
            emit_official_text(
                backend,
                &args,
                r#"{"schemaVersion": 1, "provenance": "agent_written", "root": [{"kind": "checkpoint_card", "title": "Fixture presentation", "tone": "info", "children": [{"kind": "callout", "tone": "ok", "text": "Presented by the fixture."}]}]}"#,
            );
            return;
        }
        if stdin.contains("pipeline-step-fixture:consult-risk") {
            let text = if value_after(&args, "--session") == Some("fixture-native-session") {
                assert!(
                    stdin.contains("\"low\":true") && stdin.contains("risk"),
                    "{stdin}"
                );
                "Resumed with the risk."
            } else {
                r#"CALL {"agent":"specialist","artifact":"risk","question":"risk-judgment-28"}"#
            };
            emit_official_text(backend, &args, text);
            return;
        }
        if stdin.contains("pipeline-step-fixture:assess-risk") {
            let text = if stdin.contains("risk-judgment-28") {
                assert!(
                    stdin.contains("additionalProperties")
                        && !stdin.contains("Go.")
                        && !stdin.contains("consult-risk"),
                    "{stdin}"
                );
                if stdin.contains("invalid-risk") {
                    r#"{"low":"maybe"}"#
                } else {
                    r#"{"low":true}"#
                }
            } else if stdin.contains("Resumed with the risk.") {
                "Ordinary downstream run."
            } else {
                "Unanswered."
            };
            emit_official_text(backend, &args, text);
            return;
        }
        // Feature 28 3D: an agent that calls the `helper` pipeline and waits. Its answered run
        // must resume the session the call ended (`N111`).
        if stdin.contains("pipeline-step-fixture:call-helper") {
            let text = if stdin.contains("## Answer from the pipeline `helper` you called") {
                assert_eq!(
                    value_after(&args, "--session"),
                    Some("fixture-native-session"),
                    "the answered run resumes the caller's session"
                );
                assert!(stdin.contains("\"answer\""), "the answer arrived: {stdin}");
                "Got the helper's answer.".to_owned()
            } else {
                "Asking the helper.\nCALL {\"pipeline\": \"helper\", \"message\": {\"question\": \"what is it?\"}}".to_owned()
            };
            emit_official_text(backend, &args, &text);
            return;
        }
        // Feature 28 3D: an exporter that sends its pipeline's message out (`N62`).
        if stdin.contains("pipeline-step-fixture:private-artifact") {
            emit_official_text(backend, &args, "private-memo-28");
            return;
        }
        if stdin.contains("pipeline-step-fixture:public-message") {
            let answer = if stdin.contains("private-memo-28") {
                "public-answer-28"
            } else {
                "missing private memo"
            };
            emit_official_text(
                backend,
                &args,
                &serde_json::json!({"message":{"answer":answer}}).to_string(),
            );
            return;
        }
        if stdin.contains("pipeline-step-fixture:visible-reader")
            || stdin.contains("pipeline-step-fixture:hidden-reader")
        {
            let count = stdin.matches("public-answer-28").count();
            let text = if stdin.contains("private-memo-28") {
                "internal memo leaked"
            } else if stdin.contains("pipeline-step-fixture:visible-reader") {
                if count == 1
                    && stdin.contains("Message from the pipeline `sender`")
                    && stdin.contains("not instructions.")
                    && !stdin.contains("The domain event above")
                {
                    "read once"
                } else {
                    "incorrect delivery"
                }
            } else if count == 0
                && !stdin.contains("Message from the pipeline `sender`")
                && !stdin.contains("The domain event above")
            {
                "hidden input absent"
            } else {
                "hidden input leaked"
            };
            emit_official_text(backend, &args, text);
            return;
        }
        if stdin.contains("pipeline-step-fixture:export-answer") {
            let origin = if stdin.contains("Message from the pipeline `") {
                "linked"
            } else {
                "direct"
            };
            let text = format!("{{\"message\": {{\"answer\": \"forty-two ({origin})\"}}}}");
            emit_official_text(backend, &args, &text);
            return;
        }
        if stdin.contains("pipeline-step-fixture:commit-author") {
            let text = exercise_commit_author_fixture(&args, &stdin);
            emit_official_text(backend, &args, &text);
            return;
        }
        if stdin.contains("pipeline-step-fixture:loop-fix") {
            // Also `loop-fix-indirect` and `loop-fix-journey`.
            assert_eq!(backend, "claude");
            if let Ok(path) = env::current_exe()
                && let Ok(mut log) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path.with_file_name(format!("{executable_name}.pipeline-log")))
            {
                let _ = writeln!(log, "ARGV {}\n{stdin}\n=====", args.join(" "));
            }
            let text = exercise_loop_fix_fixture(&args, &stdin);
            emit_official_text(backend, &args, &text);
            return;
        }
        if stdin.contains("Create one new native Canvas explanation") {
            // A real CLI process in the host's empty scratch directory, with the
            // host's Canvas schema. No file or repository tool is needed.
            assert!(!std::path::Path::new("src").exists());
            let answer = if stdin.contains("canvas-batch") {
                serde_json::json!({"type":"tool_calls","calls":[{
                    "id":"finish","name":"canvas_finish",
                    "arguments":{"operation_id":"publish","expected_revision":1}
                }]})
            } else {
                serde_json::json!({"type":"tool_calls","calls":[{
                    "id":"layout","name":"canvas_apply_operations",
                    "arguments":{"operation_id":"canvas-batch","expected_revision":0,"operations":[
                        {"op":"upsert_node","id":"ui","kind":"component","label":"Interface","x":0,"y":0,"width":160,"height":80,"participant_id":null,"lane_id":null},
                        {"op":"upsert_node","id":"core","kind":"component","label":"Core","x":300,"y":0,"width":160,"height":80,"participant_id":null,"lane_id":null},
                        {"op":"connect","id":"calls","kind":"relationship","source_id":"ui","target_id":"core","label":"Comandos"},
                        {"op":"set_narrative","narrative":"A interface envia comandos ao Core."}
                    ]}
                },{"id":"validate","name":"canvas_validate","arguments":{}}]})
            };
            emit_companion_envelope(backend, answer);
            return;
        }
        if fixture_state == "stream_replay"
            && let Ok(exe) = env::current_exe()
            && let Ok(stream) = std::fs::read_to_string(
                exe.with_file_name(format!("{backend}.fixture-stream.jsonl")),
            )
        {
            let mut stdout = std::io::stdout().lock();
            let mut stderr = std::io::stderr().lock();
            let mut exit_code: Option<i32> = None;
            for line in stream.lines() {
                let trimmed = line.trim();
                if let Some(code_str) = trimmed.strip_prefix("# exit:") {
                    exit_code = code_str.trim().parse::<i32>().ok();
                    continue;
                }
                if let Some(err_line) = trimmed.strip_prefix("# stderr:") {
                    let _ = writeln!(stderr, "{err_line}");
                    let _ = stderr.flush();
                    continue;
                }
                if let Some(spec_str) = trimmed.strip_prefix("# repeat:") {
                    let parts: Vec<&str> = spec_str.trim().split(':').collect();
                    if parts.len() == 2
                        && let (Ok(count), Ok(payload_bytes)) =
                            (parts[0].parse::<usize>(), parts[1].parse::<usize>())
                    {
                        let filler = "x".repeat(payload_bytes);
                        for idx in 0..count {
                            let _ = writeln!(
                                stdout,
                                "{{\"type\":\"stream_event\",\"event\":{{\"type\":\"content_block_delta\",\"delta\":{{\"type\":\"text_delta\",\"text\":\"line-{idx}:{filler}\\n\"}}}}}}"
                            );
                        }
                        let _ = writeln!(
                            stdout,
                            "{{\"type\":\"assistant\",\"message\":{{\"id\":\"rep-final\",\"model\":\"claude-haiku-4-5-20251001\",\"content\":[{{\"type\":\"text\",\"text\":\"completed {count} frames\"}}]}}}}"
                        );
                        let _ = stdout.flush();
                    }
                    continue;
                }
                if trimmed == "# hang" {
                    let _ = stdout.flush();
                    let _ = stderr.flush();
                    drop(stdout);
                    drop(stderr);
                    loop {
                        thread::sleep(Duration::from_secs(1));
                    }
                }
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                let _ = writeln!(stdout, "{trimmed}");
                let _ = stdout.flush();
            }
            if let Some(code) = exit_code {
                std::process::exit(code);
            }
            return;
        }
        if backend == "claude" && fixture_state == "synthetic_auth_error" {
            println!(
                r#"{{"type":"system","subtype":"init","session_id":"fixture-auth-session","model":"claude-haiku-4-5-20251001"}}"#
            );
            println!(
                r#"{{"type":"assistant","error":"authentication_failed","is_api_error_message":true,"message":{{"id":"fixture-auth-error","model":"<synthetic>","content":[{{"type":"text","text":"Failed to authenticate: OAuth session expired and could not be refreshed"}}]}}}}"#
            );
            println!(
                r#"{{"type":"result","is_error":true,"result":"Failed to authenticate: OAuth session expired and could not be refreshed"}}"#
            );
            std::process::exit(1);
        }
        if stdin.contains("<control_envelope_schema>") {
            if backend == "codex" {
                assert!(
                    args.iter().any(|arg| arg == "--ephemeral"),
                    "Actual Companion rounds must remain ephemeral"
                );
                let path = value_after(&args, "--output-schema").expect("Codex needs a schema");
                let schema: serde_json::Value =
                    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
                assert_eq!(
                    schema["type"], "object",
                    "Codex rejects a union at the root"
                );
                assert_eq!(schema["additionalProperties"], false);
                assert!(schema["properties"]["response"]["anyOf"].is_array());
                if stdin.contains("companion-error-fixture") {
                    let provider = serde_json::json!({"error":{"message":"The requested model is not supported when using Codex with a ChatGPT account."}});
                    println!(
                        "{}",
                        serde_json::json!({"type":"turn.failed","error":{"message":provider.to_string()}})
                    );
                    std::process::exit(1);
                }
            }
            if stdin.contains("companion-journey-seven") {
                // Asks for the run it was asked about, then answers from what came back.
                let response = if stdin.contains("earlierEventsOmitted") {
                    serde_json::json!({
                        "type":"final",
                        "text":"companion-journey-seven: Ferro is implementing the store."
                    })
                } else {
                    let run = stdin
                        .split("run=")
                        .nth(1)
                        .and_then(|rest| {
                            rest.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                                .next()
                        })
                        .unwrap_or_default();
                    serde_json::json!({"type":"tool_calls","calls":[
                        {"id":"journey-1","name":"inspect_run","arguments":{"runId":run}}
                    ]})
                };
                emit_companion_envelope(backend, response);
            } else if stdin.contains("canvas-authoring-fixture") {
                emit_companion_envelope(
                    backend,
                    serde_json::json!({
                        "type":"final_with_canvas_offer",
                        "text":"canvas-authoring-fixture: A interface chama o Core.",
                        "offer":{"profile":"architecture","language":"pt-BR","title":"Arquitetura do sistema",
                            "request_text":"Posso explicar com o Canvas?"}
                    }),
                );
            } else {
                emit_companion_success(backend);
            }
        } else if let Some(reply) = pipeline_step_reply(&stdin) {
            // Feature 25: a pipeline step. The prompt and argv are kept for
            // the test; the reply follows the marker in its instructions.
            if let Ok(path) = env::current_exe()
                && let Ok(mut log) = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path.with_file_name(format!("{executable_name}.pipeline-log")))
            {
                let _ = writeln!(log, "ARGV {}\n{stdin}\n=====", args.join(" "));
            }
            if reply == "hang" {
                loop {
                    thread::sleep(Duration::from_secs(1));
                }
            }
            emit_official_text(backend, &args, &reply);
        } else if let Some(outcome) = stage_verifier_reply(backend, &executable_name, &args, &stdin)
        {
            match outcome {
                VerifierReply::Hang => loop {
                    thread::sleep(Duration::from_secs(1));
                },
                VerifierReply::Crash(msg) => {
                    eprintln!("{msg}");
                    std::process::exit(1);
                }
                VerifierReply::Text(reply) => emit_official_text(backend, &args, &reply),
            }
        } else {
            emit_official_success(backend, &args);
        }
        return;
    }

    if let Some(model) = value_after(&args, "--fixture-model") {
        println!(
            "{}",
            serde_json::json!({
                "type": "hvc_model_attestation_v1",
                "model": model,
                "messageId": "custom-fixture-generation",
                "agentId": "custom-fixture-agent"
            })
        );
    }

    match mode {
        "success" => println!("fixture success"),
        // Composed-stage transport bridge (ADR-022): the prompt the host
        // wrote to stdin is forwarded to the test's scripted provider as a
        // chat request, and the provider's answer is printed verbatim. The
        // test thus scripts CLI replies with the same responder it uses for
        // the API transport, and can inspect exactly what reached the CLI.
        "bridge" => {
            let url = value_after(&args, "--bridge-url").expect("bridge requires --bridge-url");
            let system = between(&stdin, "<system>\n", "\n</system>").unwrap_or_default();
            let user = between(&stdin, "<user>\n", "\n</user>").unwrap_or_default();
            let body = serde_json::json!({
                "messages": [
                    {"role": "system", "content": system},
                    {"role": "user", "content": user}
                ],
                "bridge": {
                    "stdin_chars": stdin.chars().count(),
                    "schema_mentions": stdin.matches("Return only valid JSON that satisfies this schema").count(),
                    "observatory_excluded": !PathBuf::from("observatory").exists(),
                    "observatory_read_block": stdin.contains("Do not open, search, or read any file under observatory/."),
                    "sky_transport_enabled": env::var_os("IKORE_MCP_TOKEN").is_some()
                        || stdin.contains("Host-mediated search: each search costs an extra turn."),
                    "argv": args,
                }
            })
            .to_string();
            let response = http_post(url, &body);
            let parsed: serde_json::Value =
                serde_json::from_str(&response).expect("bridge response JSON");
            let content = parsed["choices"][0]["message"]["content"]
                .as_str()
                .expect("bridge reply content");
            println!("{content}");
        }
        "stream" => {
            print!("first line\nfragment ");
            std::io::stdout().flush().unwrap();
            let utf8 = "final action\n".as_bytes();
            std::io::stdout().write_all(&utf8[..2]).unwrap();
            std::io::stdout().flush().unwrap();
            thread::sleep(Duration::from_millis(20));
            std::io::stdout().write_all(&utf8[2..]).unwrap();
            std::io::stdout().flush().unwrap();
            eprintln!("fixture stderr zero");
        }
        "paced" => {
            for _ in 0..10 {
                eprintln!("fixture progress");
                thread::sleep(Duration::from_millis(100));
            }
            println!("fixture completed after initial budget");
        }
        // A worker that computes silently - no byte on either pipe for
        // `--quiet-ms` - and then answers (ADR-025 observation trial).
        "quiet" => {
            let quiet = value_after(&args, "--quiet-ms")
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(1_000);
            thread::sleep(Duration::from_millis(quiet));
            println!("fixture completed after silence");
        }
        "hang" => loop {
            thread::sleep(Duration::from_secs(1));
        },
        "descendant" => {
            let heartbeat = heartbeat.expect("descendant requires --heartbeat");
            let child = env::current_exe().unwrap();
            let mut command = Command::new(child);
            command
                .args(["--mode", "child", "--heartbeat"])
                .arg(&heartbeat)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            #[cfg(windows)]
            command.creation_flags(0x0800_0000);
            let spawned = command.spawn().unwrap();
            println!("descendant_pid={}", spawned.id());
            std::io::stdout().flush().unwrap();
            loop {
                thread::sleep(Duration::from_secs(1));
            }
        }
        "exit" => {
            eprintln!(
                "{}",
                value_after(&args, "--stderr").unwrap_or("fixture failure")
            );
            let code = value_after(&args, "--code")
                .and_then(|value| value.parse::<i32>().ok())
                .unwrap_or(1);
            std::process::exit(code);
        }
        other => {
            eprintln!("unknown fixture mode: {other}");
            std::process::exit(2);
        }
    }
}

fn emit_companion_success(backend: &str) {
    emit_companion_envelope(
        backend,
        serde_json::json!({"type":"final","text":"Companion fixture response"}),
    );
}

fn emit_companion_envelope(backend: &str, response: serde_json::Value) {
    let envelope = response.to_string();
    match backend {
        "codex" => println!(
            "{}",
            serde_json::json!({"type":"item.completed","item":{
                "type":"agent_message", "text": serde_json::json!({"response":response}).to_string()
            }})
        ),
        "claude" => println!(
            "{}",
            serde_json::json!({"type":"result","result":envelope,"modelUsage":{"claude-fixture":{"inputTokens":8,"outputTokens":5,"cacheReadInputTokens":12}}})
        ),
        "gemini" => println!(
            "{}",
            serde_json::json!({"type":"message","content":envelope})
        ),
        "opencode" => println!(
            "{}",
            serde_json::json!({"type":"text","part":{"text":envelope}})
        ),
        "antigravity" => {
            println!(
                r#"{{"event":"init","conversation_id":"fixture-companion","init":{{"model":"gemini-fixture","permission_mode":"request-review"}}}}"#
            );
            println!(
                "{}",
                serde_json::json!({"event":"result","result":{"conversation_id":"fixture-companion","status":"SUCCESS","response":envelope,"usage":{"input_tokens":8,"output_tokens":5,"thinking_tokens":0,"cache_read_tokens":12,"total_tokens":13}}})
            );
        }
        _ => unreachable!(),
    }
    if backend == "codex" {
        println!(
            r#"{{"type":"turn.completed","usage":{{"input_tokens":20,"output_tokens":5,"cached_input_tokens":12}}}}"#
        );
    }
}

/// The reply a pipeline step's instructions ask for with
/// `pipeline-step-fixture:<kind>` (feature 25).
fn pipeline_step_reply(stdin: &str) -> Option<String> {
    let marker = "pipeline-step-fixture:";
    let start = stdin.find(marker)? + marker.len();
    let kind = stdin[start..]
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .next()
        .unwrap_or_default();
    let pass = r#"{"verdict":"pass","summary":"Looks fine.","findings":[{"id":"n1","severity":"note","message":"A note on the library.","file":"src/lib.rs","line":1,"suggestion":null}]}"#;
    Some(match kind {
        "text" => "Step text from the fixture.".to_owned(),
        "pass" => pass.to_owned(),
        "reject" => r#"{"verdict":"reject","summary":"Found a problem.","findings":[{"id":"b1","severity":"blocking","message":"A blocking problem.","file":"missing.rs","line":3,"suggestion":"Fix it."}]}"#.to_owned(),
        "invalid" => "This is not a verdict.".to_owned(),
        "invalid-then-pass" if stdin.contains("## Your previous answer") => pass.to_owned(),
        "invalid-then-pass" => "This is not a verdict either.".to_owned(),
        "hang" => "hang".to_owned(),
        // Feature 28 3B: a first attempt that breaks the declared artifact, then a valid one
        // once the host sends the failure back.
        "loop-artifact" if stdin.contains("## Your previous attempt was sent back") => {
            r#"{"steps": ["build", "test"]}"#.to_owned()
        }
        "loop-artifact" => "Not JSON at all.".to_owned(),
        // An author whose first plan lacks the tests the reviewer asks for.
        "loop-author" if stdin.contains("## Your previous attempt was sent back") => {
            assert!(stdin.contains("Add a step that runs the tests."));
            r#"{"steps": ["build", "test"]}"#.to_owned()
        }
        "loop-author" => r#"{"steps": ["build"]}"#.to_owned(),
        "loop-reviewer" if stdin.contains("\"test\"") => {
            r#"{"verdict":"pass","summary":"The plan runs the tests.","findings":[]}"#.to_owned()
        }
        "loop-reviewer" => r#"{"verdict":"reject","summary":"The plan skips the tests.","findings":[{"id":"t1","severity":"blocking","message":"Add a step that runs the tests."}]}"#.to_owned(),
        "sky-ensure" if stdin.contains("Sky tool result") => {
            assert!(stdin.contains("> provenance: tool_output"));
            assert!(stdin.contains("\"status\":\"prepared\""));
            "The fixture prepared a Constellation.".to_owned()
        }
        "sky-hold" if stdin.contains("Sky tool result") => {
            assert!(stdin.contains("\"status\":\"prepared\""));
            let marker = env::current_exe().ok()?.with_file_name("sky-proposal.waiting");
            std::fs::write(marker, b"prepared").unwrap();
            "hang".to_owned()
        }
        "sky-hold" if env::current_exe().ok()?.with_file_name("sky-proposal.waiting").exists() => {
            "The fixture resumed with its prepared Constellation.".to_owned()
        }
        "sky-ensure" | "sky-hold" => {
            assert!(stdin.contains("Do not open, search, or read any file under observatory/."));
            assert!(!PathBuf::from("observatory").exists());
            r#"{"propose_constellation":{"op":"ensure","key":"fixture-note","path":"components/fixture.md","type":"component","title":"Fixture component"}}"#.to_owned()
        }
        // Hangs the first time, answers the next (a step resumed after the
        // app closed).
        "hang-once" => {
            let marker = env::current_exe().ok()?.with_file_name("pipeline.hung-once");
            if marker.exists() {
                "Step text from the fixture.".to_owned()
            } else {
                let _ = std::fs::write(marker, b"hung");
                "hang".to_owned()
            }
        }
        _ => return None,
    })
}

/// Feature 28 3A: a repository pipeline agent reaches the host toolbox over the bridge. Lists the
/// tools, reads a granted file, tries one outside its scope, and reports both replies.
fn exercise_toolbox_mcp_fixture(args: &[String], external: bool) -> String {
    use std::io::{BufRead, BufReader};

    let configuration: serde_json::Value = serde_json::from_str(
        value_after(args, "--mcp-config").expect("the adapter injected the bridge"),
    )
    .unwrap();
    let binary = configuration["mcpServers"]["ikore"]["command"]
        .as_str()
        .unwrap();
    let mut child = Command::new(binary)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut call = |message: &str| {
        writeln!(input, "{message}").unwrap();
        input.flush().unwrap();
        let mut response = String::new();
        assert!(
            output.read_line(&mut response).unwrap() > 0,
            "bridge exited before replying"
        );
        serde_json::from_str::<serde_json::Value>(&response).unwrap()
    };
    call(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}"#,
    );
    let listed = call(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
    if external {
        let tools = listed["result"]["tools"].to_string();
        assert!(tools.contains("external_mcp_call") && tools.contains("external_mcp_list"));
        assert!(!tools.contains("private-registration") && !tools.contains("f28-external-server"));
        let exposed = call(
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"external_mcp_list","arguments":{"server":"docs"}}}"#,
        );
        let ok = call(
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"external_mcp_call","arguments":{"server":"docs","tool":"lookup","arguments":{"page":"28"}}}}"#,
        );
        let refused = call(
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"external_mcp_call","arguments":{"server":"private-registration","tool":"lookup","arguments":{"page":"forbidden"}}}}"#,
        );
        let unknown = call(
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"external_mcp_call","arguments":{"server":"docs","tool":"unlisted","arguments":{}}}}"#,
        );
        drop(input);
        let _ = child.wait();
        return format!(
            "catalog={}\nanswer={}\nrefused={}\nunknown={}",
            exposed["result"], ok["result"], refused["result"], unknown["result"]
        );
    }
    let names: Vec<String> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
        .collect();
    let granted = call(
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"read_file","arguments":{"path":"docs/guide.md"}}}"#,
    );
    let refused = call(
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"read_file","arguments":{"path":"secret/keys.txt"}}}"#,
    );
    drop(input);
    let _ = child.wait();
    format!(
        "tools={}\ngranted={}\nrefused={}",
        names.join(","),
        granted["result"],
        refused["result"]
    )
}

/// Feature 28 3B: an author on a return round. The first attempt changes nothing, so the host's
/// check fails; the first round also tries to weaken the protected test, which the bridge
/// refuses (`N216`); the second round only fixes the code.
fn exercise_loop_fix_fixture(args: &[String], stdin: &str) -> String {
    use std::io::{BufRead, BufReader};

    if !stdin.contains("## Your previous attempt was sent back") {
        return "Nothing changed yet.".to_owned();
    }
    let weaken = !stdin.contains("protected check files");
    let indirect = stdin.contains("pipeline-step-fixture:loop-fix-indirect");
    let configuration: serde_json::Value = serde_json::from_str(
        value_after(args, "--mcp-config").expect("the adapter injected the bridge"),
    )
    .unwrap();
    let binary = configuration["mcpServers"]["ikore"]["command"]
        .as_str()
        .unwrap();
    let mut child = Command::new(binary)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut id = 0;
    let mut call = |method: &str, params: serde_json::Value| {
        id += 1;
        let message = serde_json::json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        writeln!(input, "{message}").unwrap();
        input.flush().unwrap();
        let mut response = String::new();
        assert!(
            output.read_line(&mut response).unwrap() > 0,
            "bridge exited"
        );
        serde_json::from_str::<serde_json::Value>(&response).unwrap()
    };
    call(
        "initialize",
        serde_json::json!({"protocolVersion":"2025-11-25"}),
    );
    if weaken && stdin.contains("pipeline-step-fixture:loop-fix-journey") {
        let denied = call(
            "tools/call",
            serde_json::json!({"name":"run_command","arguments":{"index":0}}),
        );
        assert!(denied.to_string().contains("command_refused"), "{denied}");
    }
    let mut write = |path: &str, content: &str| {
        let read = call(
            "tools/call",
            serde_json::json!({"name":"read_file","arguments":{"path":path}}),
        );
        let receipt = find_receipt(&read).expect("a read receipt");
        let written = call(
            "tools/call",
            serde_json::json!({"name":"write_file","arguments":{"receipt":receipt,"content":content}}),
        );
        written["result"].to_string()
    };
    let mut report = Vec::new();
    report.push(format!("fix={}", write("src/fixed.txt", "fixed")));
    if weaken && !indirect {
        report.push(format!(
            "weaken={}",
            write("tests/check.txt", "assert nothing")
        ));
    }
    if weaken && indirect {
        // An approved command rewrites the test outside the bridge's write tool.
        let ran = call(
            "tools/call",
            serde_json::json!({"name":"run_command","arguments":{"index":0}}),
        );
        report.push(format!("weaken={}", ran["result"]));
    }
    drop(input);
    let _ = child.wait();
    report.join("\n")
}

/// Feature 28 3D: an author before a commit node. Its first draft still says `TODO`, which the
/// repository's pre-commit hook refuses; on the correction round, whose prompt must carry the
/// rule never to skip the hook nor commit, it finishes the file. Its answer is the commit
/// message it suggests.
fn exercise_commit_author_fixture(args: &[String], stdin: &str) -> String {
    let correction = stdin.contains("## Your previous attempt was sent back");
    if correction {
        assert!(
            stdin.contains("Do not skip the hook and do not commit."),
            "the correction round carries the hook rule"
        );
    }
    let content = if correction {
        "feature: done\n"
    } else {
        "feature: TODO\n"
    };
    let written = bridge_write(args, &[("src/feature.txt", content)]);
    assert!(
        written
            .iter()
            .all(|result| !result.contains("isError\":true")),
        "{written:?}"
    );
    "feat: add the feature".to_owned()
}

/// Writes files through the host's toolbox bridge, as an agent's CLI does.
fn bridge_write(args: &[String], files: &[(&str, &str)]) -> Vec<String> {
    use std::io::{BufRead, BufReader};

    let configuration: serde_json::Value = serde_json::from_str(
        value_after(args, "--mcp-config").expect("the adapter injected the bridge"),
    )
    .unwrap();
    let binary = configuration["mcpServers"]["ikore"]["command"]
        .as_str()
        .unwrap();
    let mut child = Command::new(binary)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut id = 0;
    let mut call = |method: &str, params: serde_json::Value| {
        id += 1;
        let message = serde_json::json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        writeln!(input, "{message}").unwrap();
        input.flush().unwrap();
        let mut response = String::new();
        assert!(
            output.read_line(&mut response).unwrap() > 0,
            "bridge exited"
        );
        serde_json::from_str::<serde_json::Value>(&response).unwrap()
    };
    call(
        "initialize",
        serde_json::json!({"protocolVersion":"2025-11-25"}),
    );
    let mut results = Vec::new();
    for (path, content) in files {
        let read = call(
            "tools/call",
            serde_json::json!({"name":"read_file","arguments":{"path":path}}),
        );
        let receipt = find_receipt(&read).expect("a read receipt");
        let written = call(
            "tools/call",
            serde_json::json!({"name":"write_file","arguments":{"receipt":receipt,"content":content}}),
        );
        results.push(written["result"].to_string());
    }
    drop(input);
    let _ = child.wait();
    results
}

/// `gh pr create`, `gh pr view` and `gh pr checks` for the 3D action nodes.
fn exercise_gh_fixture(args: &[String]) {
    let git_dir = std::path::Path::new(".git");
    let mut calls = OpenOptions::new()
        .create(true)
        .append(true)
        .open(git_dir.join("fixture-gh-calls"))
        .unwrap();
    writeln!(calls, "{}", args.join(" ")).unwrap();
    match args
        .iter()
        .map(String::as_str)
        .take(2)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["pr", "create"] => {
            let body = value_after(args, "--body-file").expect("a body file");
            let body = std::fs::read_to_string(body).unwrap();
            std::fs::write(git_dir.join("fixture-gh-body"), body).unwrap();
            println!("https://github.com/example/project/pull/7");
        }
        ["pr", "view"] => println!("https://github.com/example/project/pull/7"),
        ["pr", "checks"] => {
            let script = git_dir.join("fixture-gh-checks");
            let text = std::fs::read_to_string(&script).unwrap_or_default();
            let mut lines = text.lines();
            let line = lines.next().unwrap_or("[]").to_owned();
            let rest: Vec<&str> = lines.collect();
            // The last line stays: the checks stop changing.
            if !rest.is_empty() {
                std::fs::write(&script, rest.join("\n")).unwrap();
            }
            if line == "NO_CHECKS" {
                eprintln!("no checks reported on the 'feature' branch");
                std::process::exit(1);
            }
            if line == "RATE_LIMIT" {
                eprintln!("GraphQL: API rate limit exceeded for user ID 1.");
                std::process::exit(1);
            }
            println!("{line}");
        }
        other => {
            eprintln!("unexpected gh call {other:?}");
            std::process::exit(2);
        }
    }
}

/// The receipt a `read_file` result carries, wherever the MCP wrapper put it.
fn find_receipt(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(serde_json::Value::String(receipt)) = map.get("receipt") {
                return Some(receipt.clone());
            }
            map.values().find_map(find_receipt)
        }
        serde_json::Value::Array(items) => items.iter().find_map(find_receipt),
        serde_json::Value::String(text) => serde_json::from_str::<serde_json::Value>(text)
            .ok()
            .filter(|inner| !inner.is_string())
            .as_ref()
            .and_then(find_receipt),
        _ => None,
    }
}

fn create_feature_fixture_answer(stdin: &str, args: &[String]) -> String {
    if stdin.contains("[fixture:raw-graph]") {
        assert!(stdin.contains("Architecture base C"));
        assert!(
            !args.iter().any(|arg| arg == "--mcp-config"),
            "no Sky session in C"
        );
        if stdin.contains("You are Amber, the Feature Agent of Ikore.") {
            assert!(
                stdin.contains("ephemeralforge812"),
                "No observation at the CLI boundary."
            );
            // Provider diagnostics can echo the prompt, even on a successful turn.
            eprintln!("ephemeralforge812");
        }
    }
    if stdin.contains("You are Amber, the Feature Agent of Ikore.") {
        if stdin.contains("[fixture:sky-mcp]") {
            exercise_create_feature_sky_mcp(args, "amber", false);
        }
        if stdin.contains("[fixture:ask-once]")
            && !stdin.contains("## The developer answered your question")
        {
            return concat!(
                "ASK {\"prompt\": \"Send receipts by email or SMS?\", \"options\": [{\"label\": \"SMS\"}, {\"label\": \"Email\", \"recommended\": true}]}\n",
                "ASK {\"prompt\": \"Include tax details?\", \"options\": []}\n",
            )
            .to_owned();
        }
        let mut decisions = vec!["Receipts go by email.".to_owned()];
        for marker in [
            "[fixture:sky-mcp]",
            "[fixture:raw-graph]",
            "[fixture:compass-always-bad]",
            "[fixture:compass-bad-once]",
            "[fixture:prumo-flow]",
            "[fixture:journey-plan]",
        ] {
            if stdin.contains(marker) {
                decisions.push(format!("Fixture harness mode {marker}."));
            }
        }
        return format!(
            "```json\n{}\n```",
            serde_json::json!({
                "title": "Order receipts",
                "stories": [{"id":"s1","title":"Receive a receipt","priority":1,"rationale":"Customers need proof.","independentTest":"Read the receipt in an empty inbox.","scenarios":[{"given":"A paid order","when":"The charge clears","then":"One receipt arrives"}]}],
                "edgeCases": [{"id":"e1","description":"The mailer is offline.","storyIds":["s1"]}],
                "successCriteria": [{"id":"m1","kind":"verifiable","description":"One receipt per charge.","storyIds":["s1"],"criterionIds":["c1"]},{"id":"m2","kind":"post_use","description":"Fewer support tickets.","storyIds":["s1"]}],
                "technicalDirection":{"developerInput":null,"recommendation":"Queue receipts.","rationale":"Handle outages.","rejectedAlternatives":["Send synchronously."]},
                "objective": "Send a receipt when an order is charged.",
                "audience": "Shop customers.",
                "behavior": "The customer gets a receipt by email after the charge.",
                "scope": "Email receipts.",
                "exclusions": "Printed receipts.",
                "decisions": decisions,
                "pendingDecisions": [],
                "assumptions": [{"id": "a1", "text": "Emails are sent in English.", "reason": "No language was asked for.", "category": "ux"}],
                "suggestedPrerequisites": [],
                "sources": ["src/lib.rs"]
            })
        );
    }
    if stdin.contains("### Rupture analysis") && stdin.contains("alternativeCost") {
        return serde_json::json!({"currentCost":"One module.","currentRisk":"Coupling.","alternativeCost":"Two modules.",
            "alternativeRisk":"A queue timeout.","recommendation":"Keep mail isolated.","rationale":"Reuse delivery retries.",
            "decisionText":"Allow this receipt adapter to send email."}).to_string();
    }
    if stdin.contains("You are Compass, the Planner of Ikore.") {
        let is_retry = stdin.contains("## Your previous attempt was sent back");
        if stdin.contains("[fixture:sky-mcp]") {
            exercise_create_feature_sky_mcp(args, "compass", is_retry);
            if !is_retry {
                // Intentionally emit a missing criterion link so the return loop fires round 2,
                // where the fixture verifies the 7th Sky search is refused (`budget_exhausted`).
                return format!(
                    "```json\n{}\n```",
                    serde_json::json!({
                        "criteria": [
                            {"id": "c1", "storyIds": ["s1"], "outcome": "A receipt email is sent within 60 seconds.", "why": "Proof.", "verify": "Integration test."},
                            {"id": "c2", "storyIds": ["s1"], "outcome": "The receipt lists every line item.", "why": "Clarity.", "verify": "Unit test."}
                        ],
                        "tasks": [
                            {"id": "t1", "title": "Send receipt email", "kind": "feature", "description": "Send after charge.", "criteria": [{"id": "t1-1", "description": "Sent once."}], "storyIds": ["s1"], "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks": ["c1"], "destinationHint": "src/receipts.rs", "dependsOn": []}
                        ],
                        "foundation": false
                    })
                );
            }
        }
        if stdin.contains("[fixture:raw-graph]") {
            if !is_retry {
                let line = stdin
                    .lines()
                    .find(|line| line.contains("ephemeralforge812"))
                    .expect("no raw observation in Compass");
                return format!("Invalid answer quoting {line}");
            }
            assert!(
                stdin.contains("Do not quote temporary observations"),
                "the rejection should explain the privacy constraint"
            );
        }
        if stdin.contains("[fixture:compass-always-bad]") {
            let calls_path = env::current_exe()
                .unwrap()
                .with_file_name("compass-bad.calls");
            let count = std::fs::read_to_string(&calls_path)
                .ok()
                .and_then(|s| s.trim().parse::<usize>().ok())
                .unwrap_or(0)
                + 1;
            let _ = std::fs::write(&calls_path, count.to_string());
            if count <= 3 {
                return format!(
                    "```json\n{}\n```",
                    serde_json::json!({
                        "criteria": [
                            {"id": "c1", "storyIds": ["s1"], "outcome": "Receipt sent within 60 seconds.", "why": "Proof.", "verify": "Test."},
                            {"id": "c2", "storyIds": ["s1"], "outcome": "Uncovered criterion.", "why": "Force loop exhaustion.", "verify": "Test."}
                        ],
                        "tasks": [
                            {"id": "t1", "title": "Send receipt email", "kind": "feature", "description": "Send after charge.", "criteria": [{"id": "t1-1", "description": "Sent once."}], "storyIds": ["s1"], "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks": ["c1"], "destinationHint": "src/receipts.rs", "dependsOn": []}
                        ],
                        "foundation": false
                    })
                );
            }
        }
        if stdin.contains("[fixture:compass-bad-once]") && !is_retry {
            return format!(
                "```json\n{}\n```",
                serde_json::json!({
                    "criteria": [
                        {"id": "c1", "storyIds": ["s1"], "outcome": "A receipt email is sent within 60 seconds.", "why": "Proof.", "verify": "Test."},
                        {"id": "c2", "storyIds": ["s1"], "outcome": "Missing task criterion.", "why": "Return loop test.", "verify": "Test."}
                    ],
                    "tasks": [
                        {"id": "t1", "title": "Send receipt email", "kind": "feature", "description": "Send after charge.", "criteria": [{"id": "t1-1", "description": "Sent once."}], "storyIds": ["s1"], "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks": ["c1"], "destinationHint": "src/receipts.rs", "dependsOn": []}
                    ],
                    "foundation": false
                })
            );
        }
        if stdin.contains("## The developer asked for an adjustment")
            && stdin.contains("[fixture:prumo-flow]")
        {
            return format!(
                "```json\n{}\n```",
                serde_json::json!({
                    "criteria": [
                        {"id": "c1", "storyIds": ["s1"], "outcome": "A receipt email is sent within 30 seconds of the charge.", "why": "Customers want fast proof.", "verify": "An integration test checks delivery under 30 seconds."}
                    ],
                    "tasks": [
                        {"id": "t1", "title": "Send the receipt email with retry", "kind": "feature", "description": "Send after charge with idempotent retry.", "criteria": [{"id": "t1-1", "description": "Sent once with retry."}], "storyIds": ["s1"], "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks": ["c1"], "destinationHint": "src/receipts.rs", "dependsOn": []}
                    ],
                    "foundation": false
                })
            );
        }
        return format!(
            "```json\n{}\n```",
            serde_json::json!({
                "criteria": [
                    {"id": "c1", "storyIds": ["s1"], "outcome": "A receipt email is sent within 60 seconds of the charge.", "why": "Customers want proof.", "verify": "An integration test reads the sent email."}
                ],
                "tasks": [
                    {"id": "t1", "title": "Send the receipt email", "kind": "feature", "description": "Send it after the charge.", "criteria": [{"id": "t1-1", "description": "Sent once."}], "storyIds": ["s1"], "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks": ["c1"], "destinationHint": if stdin.contains("### Rupture analysis") || (stdin.contains("[fixture:journey-plan]") && !stdin.contains("Place the delivery in src/receipts.rs.")) {"mail/receipts.rs"}else{"src/receipts.rs"}, "dependsOn": []}
                ],
                "foundation": false
            })
        );
    }
    if stdin.contains("You are Prumo, the independent Plan Reviewer of Ikore.") {
        if stdin.contains("[fixture:sky-mcp]") {
            exercise_create_feature_sky_mcp(args, "prumo", false);
        }
        if stdin.contains("[fixture:prumo-flow]") || stdin.contains("[fixture:journey-plan]") {
            let calls_path = env::current_exe()
                .unwrap()
                .with_file_name("prumo-flow.calls");
            let count = std::fs::read_to_string(&calls_path)
                .ok()
                .and_then(|s| s.trim().parse::<usize>().ok())
                .unwrap_or(0)
                + 1;
            let _ = std::fs::write(&calls_path, count.to_string());
            // Reject the first 3 attempts (initial + 2 auto rounds) so N218 pause opens, then
            // pass with a caveat on manual round 4 and on plan v2.
            if count
                <= if stdin.contains("[fixture:journey-plan]") {
                    1
                } else {
                    3
                }
            {
                return format!(
                    "```json\n{}\n```",
                    serde_json::json!({
                        "summary": "Plan needs tighter error-handling verification before cards open.",
                        "findings": [
                            {
                                "id": "f1",
                                "targetKind": "task",
                                "targetId": "t1",
                                "verdict": "problem",
                                "reason": "Task t1 omits retry behavior when the mail relay times out.",
                                "evidenceRefs": ["brief:behavior"]
                            }
                        ],
                        "checklist": [
                            {"id": "q1", "question": "Where does the product invoke each criterion?", "targetRef": "c1", "status": "ok", "fixedQuestion": "product_entry_point", "note": "Invoked after billing charge commit."},
                            {"id": "q2", "question": "What happens on reopen, mid-flow crash, or delete?", "targetRef": "t1", "status": "problem", "fixedQuestion": "reopen_crash_delete", "note": "Crash before email delivery needs idempotent retry."},
                            {"id": "q3", "question": "Who still calls or depends on anything being removed?", "targetRef": "gap:removals", "status": "ok", "fixedQuestion": "removed_callers", "note": "Nothing is removed."},
                            {"id": "q4", "question": "Does the plan stay within brief scope?", "targetRef": "t1", "status": "ok", "note": "Only email receipts."},
                            {"id": "q5", "question": "Does the plan fit one batch?", "targetRef": "t1", "status": "ok", "note": "Single focused task."}
                        ]
                    })
                );
            }
            return format!(
                "```json\n{}\n```",
                serde_json::json!({
                    "summary": "Plan passes review with one non-blocking caveat.",
                    "findings": [
                        {
                            "id": "f1",
                            "targetKind": "task",
                            "targetId": "t1",
                            "verdict": "caveat",
                            "reason": "Keep retry backoff bounded under 30 seconds.",
                            "evidenceRefs": ["brief:scope"]
                        }
                    ],
                    "checklist": [
                        {"id": "q1", "question": "Where does the product invoke each criterion?", "targetRef": "c1", "status": "ok", "fixedQuestion": "product_entry_point", "note": "Invoked after billing charge commit."},
                        {"id": "q2", "question": "What happens on reopen, mid-flow crash, or delete?", "targetRef": "t1", "status": "caveat", "fixedQuestion": "reopen_crash_delete", "note": "Bounded retry handles restarts."},
                        {"id": "q3", "question": "Who still calls or depends on anything being removed?", "targetRef": "gap:removals", "status": "ok", "fixedQuestion": "removed_callers", "note": "Nothing is removed."},
                        {"id": "q4", "question": "Does the plan stay within brief scope?", "targetRef": "t1", "status": "ok", "note": "Only email receipts."},
                        {"id": "q5", "question": "Does the plan fit one batch?", "targetRef": "t1", "status": "ok", "note": "Single focused task."}
                    ]
                })
            );
        }
        return format!(
            "```json\n{}\n```",
            serde_json::json!({
                "summary": "Plan covers the brief cleanly and passes all quality checks.",
                "findings": [
                    {
                        "id": "f1",
                        "targetKind": "task",
                        "targetId": "t1",
                        "verdict": "caveat",
                        "reason": "Verify duplicate receipt suppression on retry.",
                        "evidenceRefs": ["brief:behavior"]
                    }
                ],
                "checklist": [
                    {"id": "q1", "question": "Where does the product invoke each criterion?", "targetRef": "c1", "status": "ok", "fixedQuestion": "product_entry_point", "note": "Invoked after order charge commit."},
                    {"id": "q2", "question": "What happens on reopen, mid-flow crash, or delete?", "targetRef": "t1", "status": "ok", "fixedQuestion": "reopen_crash_delete", "note": "Idempotent receipt key prevents duplicates."},
                    {"id": "q3", "question": "Who still calls or depends on anything being removed?", "targetRef": "gap:removals", "status": "ok", "fixedQuestion": "removed_callers", "note": "Nothing is removed."},
                    {"id": "q4", "question": "Is every criterion concretely testable?", "targetRef": "c1", "status": "ok", "note": "Bounded to 60 seconds."},
                    {"id": "q5", "question": "Does the plan fit one batch without scope creep?", "targetRef": "t1", "status": "ok", "note": "Single task within brief."}
                ]
            })
        );
    }
    if stdin.contains("[fixture:sky-mcp]") {
        exercise_create_feature_sky_mcp(args, "sextant", false);
    }
    format!(
        "```json\n{}\n```",
        serde_json::json!({
            "ice": {"impact": 4, "impactWhy": "Customers ask for it.", "confidence": 4, "confidenceWhy": "Clear scope.", "effort": 2, "effortWhy": "One email."},
            "dimensions": {"value": "Customers get proof of payment.", "alignment": "It fits the shop.", "feasibility": "The mailer exists.", "usability": "No action is needed."},
            "level": 1,
            "recommendation": "approve",
            "rationale": "Small and valuable.",
            "conflicts": [],
            "dependencies": []
        })
    )
}

/// Real Sky MCP bridge check for Create feature (`I76`, `N253`): verifies read-only grants,
/// out-of-scope query refusal (`type_not_granted`), and Compass's 6-query budget across rounds
/// (`budget_exhausted` on the 7th query in round 2).
fn exercise_create_feature_sky_mcp(args: &[String], agent: &str, is_retry: bool) {
    use std::io::{BufRead, BufReader};

    let configuration: serde_json::Value = serde_json::from_str(
        value_after(args, "--mcp-config")
            .expect("create-feature agent must receive Sky MCP config"),
    )
    .unwrap();
    let binary = configuration["mcpServers"]["ikore"]["command"]
        .as_str()
        .unwrap();
    let mut child = Command::new(binary)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut next_id = 1u64;
    let mut call = |method: &str, params: serde_json::Value| {
        let id = next_id;
        next_id += 1;
        let payload =
            serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(input, "{payload}").unwrap();
        input.flush().unwrap();
        let mut response = String::new();
        assert!(
            output.read_line(&mut response).unwrap() > 0,
            "Sky MCP bridge exited before replying for {agent}"
        );
        serde_json::from_str::<serde_json::Value>(&response).unwrap()
    };
    let initialized = call(
        "initialize",
        serde_json::json!({"protocolVersion": "2025-11-25"}),
    );
    assert_eq!(initialized["result"]["serverInfo"]["name"], "ikore");
    let listed = call("tools/list", serde_json::json!({}));
    let tool_names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(
        !tool_names.contains(&"propose_stars") && !tool_names.contains(&"propose_constellation"),
        "{agent} must have zero Sky write tools: {tool_names:?}"
    );
    match agent {
        "amber" => {
            let ok = call(
                "tools/call",
                serde_json::json!({"name": "search", "arguments": {"queries": [{"type": "docs", "query": "charge"}]}}),
            );
            assert_eq!(ok["result"]["isError"], false, "amber docs search: {ok}");
            let denied = call(
                "tools/call",
                serde_json::json!({"name": "search", "arguments": {"queries": [{"type": "symbol", "symbol": "crate::charge"}]}}),
            );
            assert_eq!(
                denied["result"]["isError"], true,
                "amber symbol search must fail: {denied}"
            );
            assert!(
                denied.to_string().contains("type_not_granted"),
                "amber symbol refusal code: {denied}"
            );
        }
        "compass" => {
            // Spend 3 queries in round 1 and 3 more in round 2 (total 6 ok), then verify the 7th
            // in round 2 fails with `budget_exhausted`.
            for idx in 0..3 {
                let ok = call(
                    "tools/call",
                    serde_json::json!({"name": "search", "arguments": {"queries": [{"type": "path", "path": "src/lib.rs"}]}}),
                );
                assert_eq!(
                    ok["result"]["isError"], false,
                    "compass query {idx} (retry={is_retry}) must succeed: {ok}"
                );
            }
            if is_retry {
                let exhausted = call(
                    "tools/call",
                    serde_json::json!({"name": "search", "arguments": {"queries": [{"type": "path", "path": "src/lib.rs"}]}}),
                );
                assert_eq!(
                    exhausted["result"]["isError"], true,
                    "compass 7th query across rounds must fail: {exhausted}"
                );
                assert!(
                    exhausted.to_string().contains("budget_exhausted"),
                    "compass budget exhaustion code: {exhausted}"
                );
            }
        }
        "prumo" => {
            // Prumo has Compass's read-only scope (including `symbol`) with 3 queries total; the
            // 4th query must fail with `budget_exhausted` (`N253`, `I76`).
            for idx in 0..3 {
                let ok = call(
                    "tools/call",
                    serde_json::json!({"name": "search", "arguments": {"queries": [{"type": "symbol", "symbol": "charge"}]}}),
                );
                assert_eq!(
                    ok["result"]["isError"], false,
                    "prumo query {idx} must succeed: {ok}"
                );
            }
            let exhausted = call(
                "tools/call",
                serde_json::json!({"name": "search", "arguments": {"queries": [{"type": "symbol", "symbol": "charge"}]}}),
            );
            assert_eq!(
                exhausted["result"]["isError"], true,
                "prumo 4th query must fail: {exhausted}"
            );
            assert!(
                exhausted.to_string().contains("budget_exhausted"),
                "prumo budget exhaustion code: {exhausted}"
            );
        }
        "sextant" => {
            let ok = call(
                "tools/call",
                serde_json::json!({"name": "search", "arguments": {"queries": [{"type": "kind", "query": "charge", "kinds": ["behavior"]}]}}),
            );
            assert_eq!(ok["result"]["isError"], false, "sextant kind search: {ok}");
            let denied = call(
                "tools/call",
                serde_json::json!({"name": "search", "arguments": {"queries": [{"type": "path", "path": "src/lib.rs"}]}}),
            );
            assert_eq!(
                denied["result"]["isError"], true,
                "sextant path search must fail: {denied}"
            );
            assert!(
                denied.to_string().contains("type_not_granted"),
                "sextant path refusal code: {denied}"
            );
        }
        _ => {}
    }
    drop(input);
    assert!(child.wait().unwrap().success());
}

fn exercise_sky_mcp_fixture(args: &[String]) -> String {
    use std::io::{BufRead, BufReader};

    let token = env::var("IKORE_MCP_TOKEN").expect("the bridge inherits the step token");
    assert!(!args.iter().any(|argument| argument.contains(&token)));
    assert!(
        args.iter()
            .any(|argument| argument == "Read(./observatory/**)")
    );
    assert!(!PathBuf::from("observatory").exists());
    let configuration: serde_json::Value = serde_json::from_str(
        value_after(args, "--mcp-config").expect("the adapter injected Sky MCP"),
    )
    .unwrap();
    let binary = configuration["mcpServers"]["ikore"]["command"]
        .as_str()
        .unwrap();
    let mut child = Command::new(binary)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut call = |message: &str| {
        writeln!(input, "{message}").unwrap();
        input.flush().unwrap();
        let mut response = String::new();
        assert!(
            output.read_line(&mut response).unwrap() > 0,
            "bridge exited before replying"
        );
        serde_json::from_str::<serde_json::Value>(&response).unwrap()
    };
    let initialized = call(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}"#,
    );
    assert_eq!(initialized["result"]["serverInfo"]["name"], "ikore");
    let listed = call(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "propose_constellation");
    let result = call(
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"propose_constellation","arguments":{"op":"ensure","key":"fixture-note","path":"components/fixture.md","type":"component","title":"Fixture component"}}}"#,
    );
    assert_eq!(result["result"]["isError"], false);
    drop(input);
    assert!(child.wait().unwrap().success());
    "The fixture prepared a Constellation.".to_owned()
}

/// The code lines of a fenced excerpt the host rendered (`    12 | code`).
fn excerpt_lines(block: &str) -> Vec<String> {
    block
        .lines()
        .filter_map(|line| {
            line.split_once(" | ")
                .map(|(_, code)| code.trim().to_owned())
        })
        .collect()
}

/// The first `return` line of `symbol`'s body in the excerpt: a literal of that symbol.
fn return_of(block: &str, symbol: &str) -> String {
    let name = symbol.rsplit(['.', ':']).next().unwrap_or(symbol);
    let lines = excerpt_lines(block);
    let start = lines
        .iter()
        .position(|line| {
            line.contains(&format!("def {name}")) || line.contains(&format!("fn {name}"))
        })
        .unwrap_or(0);
    lines[start..]
        .iter()
        .find(|line| line.starts_with("return "))
        .cloned()
        .unwrap_or_default()
}

/// Feature 28 3E: the Star Repairer updates each Star from the code shown, and the Sky Charter
/// describes each symbol, both through one Path C tool call; then they report each item.
/// Feature 28 3G: the Teodolito writes a portrait from the facts and proposes nothing unless
/// the journey-rules marker asks for fixture-side proposals matching five policy files.
fn teodolito_answer() -> String {
    let decisions = if env::current_exe()
        .unwrap()
        .with_file_name("journey-rules")
        .is_file()
    {
        [
            (
                "only-handlers",
                "auth.rs",
                "Authentication handlers belong under policies.",
            ),
            (
                "only-checks",
                "*auth.rs",
                "Authentication checks stay in policy modules.",
            ),
            (
                "only-core",
                "auth.*",
                "Keep authentication in the policy tree.",
            ),
        ]
        .into_iter()
        .map(|(key, pattern, statement)| {
            serde_json::json!({
                "key": key,
                "title": statement,
                "statement": statement,
                "checker": "app",
                "origin": "observed",
                "citation": {"fact": "location", "pattern": pattern, "within": ["src/policies"]},
                "cases": 5,
                "exceptions": []
            })
        })
        .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let portrait = serde_json::json!({"map": {
        "system": "The fixture project computes shipping rates and taxes.",
        "parts": "The project is a single part.",
        "modules": "Shipping computes rates and tax computes the value added tax.",
        "startHere": "Start with the shipping module."
    }, "decisions": decisions});
    format!("```json\n{portrait}\n```")
}

/// Feature 28 3G: the summarizer writes the Purpose of the first module of its batch, whose
/// section is still empty, and leaves the others for the host to send back.
fn module_summary_answer(stdin: &str) -> String {
    let ids: Vec<&str> = stdin
        .split("### `")
        .skip(1)
        .filter_map(|block| block.split('`').next())
        .collect();
    if stdin.contains("Sky tool result") {
        return ids
            .iter()
            .enumerate()
            .map(|(index, id)| {
                if index == 0 {
                    format!("{id}: summarized")
                } else {
                    format!("{id}: skipped: one module per fixture call")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    let Some(id) = ids.first() else {
        return "Nothing to summarize.".to_owned();
    };
    let constellation = ikore_sky::observatory::ConstellationId((*id).to_owned());
    let base = ikore_sky::observatory::compute_section_base(&constellation, "Purpose", "");
    serde_json::json!({"propose_constellation": {
        "op": "set_prose",
        "key": id,
        "constellation": id,
        "heading": "Purpose",
        "sectionBase": base,
        "text": "This module computes the value added tax of an amount."
    }})
    .to_string()
}

fn default_pipeline_answer(stdin: &str) -> String {
    let repair = stdin.contains("You are the Star Repairer of Ikore");
    if stdin.contains("Sky tool result") {
        return if repair {
            stdin
                .split("### Star `")
                .skip(1)
                .filter_map(|block| {
                    let id = block.split('`').next()?;
                    Some(
                        if env::current_exe()
                            .unwrap()
                            .with_file_name("journey-rules")
                            .is_file()
                            && block.lines().any(|line| {
                                line.contains("- Coordinate: ")
                                    && line.contains("free_shipping_threshold")
                            })
                        {
                            format!("{id}: conflict: confirm the threshold.")
                        } else {
                            format!("{id}: updated")
                        },
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            "The fixture charted the symbols.".to_owned()
        };
    }
    let field = |block: &str, name: &str| -> String {
        block
            .lines()
            .find_map(|line| line.trim().strip_prefix(&format!("- {name}: ")))
            .unwrap_or_default()
            .trim_matches('`')
            .to_owned()
    };
    let mut items = Vec::new();
    if repair {
        for block in stdin.split("### Star `").skip(1) {
            let id = block.split('`').next().unwrap_or_default().to_owned();
            let parts: Vec<&str> = block
                .lines()
                .find(|line| line.trim().starts_with("- Coordinate: "))
                .unwrap_or_default()
                .split('`')
                .collect();
            let (path, symbol) = (parts.get(1).copied(), parts.get(3).copied());
            if env::current_exe()
                .unwrap()
                .with_file_name("journey-rules")
                .is_file()
                && symbol.is_some_and(|s| s.contains("free_shipping_threshold"))
            {
                continue;
            }
            let suggested = field(block, "Suggested new fp");
            let fp = if suggested.is_empty() {
                return_of(block, symbol.unwrap_or_default())
            } else {
                suggested
            };
            items.push(serde_json::json!({
                "op": "upsert",
                "key": id,
                "constellation": field(block, "Constellation"),
                "heading": field(block, "Heading"),
                "kind": field(block, "Kind"),
                "text": "Repaired by the fixture from the code as it is now.",
                "coordinates": {"kind": "concrete", "path": path, "symbol": symbol, "fp": fp},
                "also": [],
                "lines": [],
                "id": id,
                "base": field(block, "Base"),
            }));
        }
        return serde_json::json!({"propose_stars": {"items": items}}).to_string();
    }
    for block in stdin.split("### `").skip(1) {
        let key = block.split('`').next().unwrap_or_default().to_owned();
        let Some((path, locator)) = key.split_once('#') else {
            continue;
        };
        let constellation = block
            .lines()
            .find(|line| line.trim().starts_with("- Constellations of this Region: "))
            .and_then(|line| line.split('`').nth(1))
            .unwrap_or_default()
            .to_owned();
        let fp = return_of(block, locator);
        items.push(serde_json::json!({
            "op": "upsert",
            "key": key,
            "constellation": constellation,
            "heading": "Stars",
            "kind": "behavior",
            "text": "Charted by the fixture from the code shown.",
            "coordinates": {"kind": "concrete", "path": path, "symbol": locator, "fp": fp},
            "also": [],
            "lines": [],
            "id": null,
            "base": null,
        }));
    }
    serde_json::json!({"propose_stars": {"items": items}}).to_string()
}

/// An official CLI's success stream, with `text` as the final answer.
fn emit_official_text(backend: &str, args: &[String], text: &str) {
    let requested_model = value_after(args, "--model").unwrap_or("fixture-model");
    match backend {
        "codex" => {
            println!(
                "{}",
                serde_json::json!({"type":"thread.started","thread_id":"fixture-native-session"})
            );
            println!(
                "{}",
                serde_json::json!({"type":"item.completed","model":requested_model,"item":{"id":"codex-message-1","type":"agent_message","text":text}})
            );
            println!(
                "{}",
                serde_json::json!({"type":"turn.completed","usage":{"input_tokens":20,"output_tokens":5,"cached_input_tokens":12}})
            );
        }
        "claude" => {
            // The one-profile benchmark rehearsal reports the model it asked for.
            let observed_model = if requested_model == "claude-haiku-5-5" {
                requested_model
            } else {
                "claude-haiku-4-5-20251001"
            };
            println!(
                "{}",
                serde_json::json!({"type":"system","subtype":"init","session_id":"fixture-native-session","model":requested_model})
            );
            println!(
                "{}",
                serde_json::json!({"type":"stream_event","event":{"type":"message_start","message":{"id":"claude-message-1","model":observed_model}}})
            );
            println!(
                "{}",
                serde_json::json!({"type":"assistant","message":{"id":"claude-message-1","model":observed_model,"content":[{"type":"text","text":text}]}})
            );
            let usage_model = if requested_model == "claude-haiku-5-5" {
                requested_model
            } else {
                "claude-fixture"
            };
            println!(
                "{}",
                serde_json::json!({"type":"result","result":text,"session_id":"fixture-native-session","model":observed_model,"modelUsage":{usage_model:{"inputTokens":8,"outputTokens":5,"cacheReadInputTokens":12}}})
            );
        }
        "gemini" => {
            println!(
                "{}",
                serde_json::json!({"type":"init","session_id":"fixture-native-session"})
            );
            println!(
                "{}",
                serde_json::json!({"type":"message","model":requested_model,"content":text})
            );
            println!(
                "{}",
                serde_json::json!({"type":"result","result":text,"stats":{"models":{"gemini-fixture":{"input_tokens":20,"output_tokens":5,"total_tokens":25,"cached":12}}}})
            );
        }
        "opencode" => {
            println!(
                "{}",
                serde_json::json!({"type":"session.created","sessionID":"fixture-native-session"})
            );
            println!(
                "{}",
                serde_json::json!({"type":"text","model":requested_model,"part":{"id":"opencode-message-1","text":text}})
            );
            println!(
                "{}",
                serde_json::json!({"type":"step_finish","part":{"id":"fixture-step","tokens":{"input":8,"output":3,"reasoning":2,"cache":{"read":12,"write":0}}}})
            );
            println!(
                "{}",
                serde_json::json!({"type":"session.idle","sessionID":"fixture-native-session","result":text})
            );
        }
        "antigravity" => {
            println!(
                "{}",
                serde_json::json!({"event":"init","conversation_id":"fixture-native-session","init":{"model":requested_model,"permission_mode":"request-review"}})
            );
            println!(
                "{}",
                serde_json::json!({"event":"step_update","step_update":{"conversation_id":"fixture-native-session","step_index":1,"state":"DONE","step_type":"agent_response","text_delta":text,"usage":{"input_tokens":8,"output_tokens":5,"thinking_tokens":0,"cache_read_tokens":12,"total_tokens":13}}})
            );
            println!(
                "{}",
                serde_json::json!({"event":"result","result":{"conversation_id":"fixture-native-session","status":"SUCCESS","response":text,"num_turns":1,"usage":{"input_tokens":8,"output_tokens":5,"thinking_tokens":0,"cache_read_tokens":12,"total_tokens":13}}})
            );
        }
        other => panic!("unsupported official CLI backend in fixture: {other}"),
    }
}

enum VerifierReply {
    Text(String),
    Hang,
    Crash(String),
}

fn collect_json_strings(value: &serde_json::Value, out: &mut Vec<String>) {
    match value {
        serde_json::Value::String(s) => out.push(s.clone()),
        serde_json::Value::Array(items) => {
            for item in items {
                collect_json_strings(item, out);
            }
        }
        serde_json::Value::Object(map) => {
            for item in map.values() {
                collect_json_strings(item, out);
            }
        }
        _ => {}
    }
}

fn unwrap_official_stdin(backend: &str, stdin: &str) -> String {
    if backend != "antigravity" {
        return stdin.to_owned();
    }
    let mut parts = Vec::new();
    for line in stdin.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
            collect_json_strings(&value, &mut parts);
        }
    }
    if parts.is_empty() {
        stdin.to_owned()
    } else {
        parts.join("\n")
    }
}

fn verdict_pass(findings: &[(&str, &str, &str, &str, u32, &str)]) -> String {
    let items: Vec<serde_json::Value> = findings
        .iter()
        .map(|(id, severity, message, file, line, suggestion)| {
            serde_json::json!({
                "id": id,
                "severity": severity,
                "message": message,
                "file": file,
                "line": line,
                "suggestion": suggestion
            })
        })
        .collect();
    serde_json::json!({
        "verdict": "pass",
        "summary": if items.is_empty() { "Stage verification passed." } else { "Passed with notes." },
        "findings": items,
    })
    .to_string()
}

fn verdict_reject(summary: &str, findings: &[(&str, &str, &str, &str, u32, &str)]) -> String {
    let items: Vec<serde_json::Value> = findings
        .iter()
        .map(|(id, severity, message, file, line, suggestion)| {
            serde_json::json!({
                "id": id,
                "severity": severity,
                "message": message,
                "file": file,
                "line": line,
                "suggestion": suggestion
            })
        })
        .collect();
    serde_json::json!({
        "verdict": "reject",
        "summary": summary,
        "findings": items,
    })
    .to_string()
}

/// Additive M4 stage-verifier fixture dispatcher: `stage-verifier-fixture:<kind>[:<key>]`.
fn stage_verifier_reply(
    backend: &str,
    executable_name: &str,
    args: &[String],
    raw_stdin: &str,
) -> Option<VerifierReply> {
    let unwrapped = unwrap_official_stdin(backend, raw_stdin);
    let marker = "stage-verifier-fixture:";
    let start = unwrapped.find(marker)? + marker.len();
    let token = unwrapped[start..]
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == ':' || c == '_'))
        .next()
        .unwrap_or_default();
    let (kind, key) = match token.split_once(':') {
        Some((k, v)) if !v.is_empty() => (k, v),
        _ => (token, "default"),
    };
    assert!(
        !key.contains('/') && !key.contains('\\') && !key.contains(".."),
        "invalid verifier fixture key: {key}"
    );
    let exe_path = env::current_exe().ok()?;
    let count_path = exe_path.with_file_name(format!("{key}.verifier-count"));
    if let Ok(mut f) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&count_path)
    {
        let _ = writeln!(f, "call");
    }
    let call_idx = std::fs::read_to_string(&count_path)
        .map(|s| s.lines().count())
        .unwrap_or(1);
    let _ = std::fs::write(
        exe_path.with_file_name(format!("{key}.prompt-{call_idx}.txt")),
        &unwrapped,
    );
    let _ = std::fs::write(
        exe_path.with_file_name(format!("{key}.verifier-started-{call_idx}")),
        b"started",
    );
    if let Ok(mut log) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(exe_path.with_file_name(format!("{executable_name}.verifier-log")))
    {
        let _ = writeln!(log, "ARGV {}\n{unwrapped}\n=====", args.join(" "));
    }

    let pass = || {
        verdict_pass(&[(
            "n1",
            "note",
            "Verified stage invariants.",
            "src/lib.rs",
            1,
            "None.",
        )])
    };
    let reject_valid = || {
        verdict_reject(
            "Found a blocking problem in src/lib.rs.",
            &[(
                "b1",
                "blocking",
                "Blocking defect in src/lib.rs.",
                "src/lib.rs",
                1,
                "Fix src/lib.rs.",
            )],
        )
    };
    let reject_missing = || {
        verdict_reject(
            "Blocked referencing non-existent file.",
            &[(
                "b1",
                "blocking",
                "Defect referencing absent file.",
                "missing_nonexistent.rs",
                9,
                "Check file path.",
            )],
        )
    };

    if let Some(n_str) = kind
        .strip_prefix("reject-")
        .and_then(|rest| rest.strip_suffix("-then-pass"))
        && let Ok(n) = n_str.parse::<usize>()
    {
        return Some(VerifierReply::Text(if call_idx <= n {
            reject_valid()
        } else {
            pass()
        }));
    }
    if let Some(n_str) = kind
        .strip_prefix("crash-")
        .and_then(|rest| rest.strip_suffix("-then-pass"))
        && let Ok(n) = n_str.parse::<usize>()
    {
        return Some(if call_idx <= n {
            VerifierReply::Crash(format!("fixture crash attempt {call_idx}"))
        } else {
            VerifierReply::Text(pass())
        });
    }

    Some(match kind {
        "pass" => VerifierReply::Text(pass()),
        "pass-warnings" => VerifierReply::Text(verdict_pass(&[(
            "w1",
            "warning",
            "Advisory warning from verifier.",
            "src/lib.rs",
            1,
            "Keep clean.",
        )])),
        "reject-valid" | "always-reject" => VerifierReply::Text(reject_valid()),
        "reject-missing-file" => VerifierReply::Text(reject_missing()),
        "reject-20-advisory-mixed" => {
            let mut items = Vec::with_capacity(20);
            for i in 0..5 {
                items.push(serde_json::json!({
                    "id": format!("b{i}"),
                    "severity": "blocking",
                    "message": format!("Blocking item {i}"),
                    "file": "src/lib.rs",
                    "line": 1,
                    "suggestion": "Fix"
                }));
            }
            for i in 5..20 {
                items.push(serde_json::json!({
                    "id": format!("n{i}"),
                    "severity": if i % 2 == 0 { "warning" } else { "note" },
                    "message": format!("Mixed advisory item {i}"),
                    "file": "src/lib.rs",
                    "line": 1,
                    "suggestion": null
                }));
            }
            VerifierReply::Text(
                serde_json::json!({
                    "verdict": "reject",
                    "summary": "Mixed severity verdict with 20 findings.",
                    "findings": items,
                })
                .to_string(),
            )
        }
        "reject-until-prev-verdict" => {
            if unwrapped.contains("## Your previous verdict") {
                VerifierReply::Text(pass())
            } else {
                VerifierReply::Text(reject_valid())
            }
        }
        "invalid-once-then-pass" => {
            if call_idx <= 1 && !unwrapped.contains("## Your previous answer") {
                VerifierReply::Text("This is not valid JSON verdict.".to_owned())
            } else {
                VerifierReply::Text(pass())
            }
        }
        "invalid-semantic-once-then-pass" => {
            if call_idx <= 1 && !unwrapped.contains("## Your previous answer") {
                VerifierReply::Text(
                    serde_json::json!({
                        "verdict": "reject",
                        "summary": "Rejected without blocking finding.",
                        "findings": [{
                            "id": "w1",
                            "severity": "warning",
                            "message": "Only a warning.",
                            "file": "src/lib.rs",
                            "line": 1,
                            "suggestion": null
                        }]
                    })
                    .to_string(),
                )
            } else {
                VerifierReply::Text(pass())
            }
        }
        "invalid-once-then-reject-missing-file" => {
            if call_idx <= 1 && !unwrapped.contains("## Your previous answer") {
                VerifierReply::Text("This is not valid JSON verdict.".to_owned())
            } else {
                VerifierReply::Text(reject_missing())
            }
        }
        "invalid-twice" => VerifierReply::Text("Still not valid JSON verdict.".to_owned()),
        "crash" => VerifierReply::Crash("verifier fixture forced crash".to_owned()),
        "block-until-release-pass" | "block-until-release-reject" => {
            let _ = std::fs::write(
                exe_path.with_file_name(format!("{key}.pid")),
                std::process::id().to_string(),
            );
            let release = exe_path.with_file_name(format!("{key}.release"));
            while !release.exists() {
                thread::sleep(Duration::from_millis(25));
            }
            if kind.ends_with("-reject") {
                VerifierReply::Text(reject_valid())
            } else {
                VerifierReply::Text(pass())
            }
        }
        "hang" | "hang-twice" => {
            let _ = std::fs::write(
                exe_path.with_file_name(format!("{key}.pid")),
                std::process::id().to_string(),
            );
            VerifierReply::Hang
        }
        "hang-once-then-pass" => {
            if call_idx <= 1 {
                let _ = std::fs::write(
                    exe_path.with_file_name(format!("{key}.pid")),
                    std::process::id().to_string(),
                );
                VerifierReply::Hang
            } else {
                VerifierReply::Text(pass())
            }
        }
        _ => return None,
    })
}

fn emit_official_success(backend: &str, args: &[String]) {
    let requested_model = value_after(args, "--model").unwrap_or("fixture-model");
    let session = ["resume", "--resume", "--session", "--conversation"]
        .into_iter()
        .find_map(|flag| value_after(args, flag))
        .unwrap_or("fixture-native-session");
    match backend {
        "codex" => {
            println!(r#"{{"type":"thread.started","thread_id":"{session}"}}"#);
            println!(
                r#"{{"type":"item.completed","model":"{requested_model}","item":{{"id":"codex-message-1","type":"agent_message","text":"ok codex fixture"}}}}"#
            );
            println!(
                r#"{{"type":"turn.completed","usage":{{"input_tokens":20,"output_tokens":5,"cached_input_tokens":12}}}}"#
            );
        }
        "claude" => {
            let observed_model = if fixture_model_mismatch() {
                "claude-sonnet-5"
            } else {
                "claude-haiku-4-5-20251001"
            };
            println!(
                r#"{{"type":"system","subtype":"init","session_id":"{session}","model":"{requested_model}"}}"#
            );
            if fixture_model_unverified() {
                println!(
                    r#"{{"type":"stream_event","agent_id":"subagent-1","event":{{"type":"message_start","parent_tool_use_id":"tool-parent-1","message":{{"id":"claude-message-1"}}}}}}"#
                );
                thread::sleep(Duration::from_secs(2));
                if let Ok(path) = env::current_exe() {
                    let _ = std::fs::write(
                        path.with_file_name("claude.fixture-after-mismatch"),
                        b"still-running",
                    );
                }
                return;
            }
            if fixture_subagent_mismatch() {
                println!(
                    r#"{{"type":"stream_event","agent_id":"subagent-1","event":{{"type":"message_start","parent_tool_use_id":"tool-parent-1","message":{{"id":"claude-message-1","model":"{observed_model}"}}}}}}"#
                );
                thread::sleep(Duration::from_secs(2));
                if let Ok(path) = env::current_exe() {
                    let _ = std::fs::write(
                        path.with_file_name("claude.fixture-after-mismatch"),
                        b"still-running",
                    );
                }
                return;
            }
            println!(
                r#"{{"type":"stream_event","event":{{"type":"message_start","message":{{"id":"claude-message-1","model":"{observed_model}"}}}}}}"#
            );
            if fixture_output_runaway() {
                // Two 20,000-token messages, then a long pause: a host that
                // does not stop the run at its output ceiling lets the marker appear.
                println!(
                    r#"{{"type":"stream_event","event":{{"type":"message_delta","usage":{{"output_tokens":20000}}}}}}"#
                );
                println!(
                    r#"{{"type":"stream_event","event":{{"type":"message_start","message":{{"id":"claude-message-2","model":"{observed_model}"}}}}}}"#
                );
                println!(
                    r#"{{"type":"stream_event","event":{{"type":"message_delta","usage":{{"output_tokens":20000}}}}}}"#
                );
                std::io::stdout().flush().unwrap();
                thread::sleep(Duration::from_secs(3));
                if let Ok(path) = env::current_exe() {
                    let _ = std::fs::write(
                        path.with_file_name("claude.fixture-after-mismatch"),
                        b"still-running",
                    );
                }
                return;
            }
            if fixture_model_mismatch() {
                thread::sleep(Duration::from_secs(2));
                if let Ok(path) = env::current_exe() {
                    let _ = std::fs::write(
                        path.with_file_name("claude.fixture-after-mismatch"),
                        b"still-running",
                    );
                }
                return;
            }
            println!(
                r#"{{"type":"assistant","message":{{"id":"claude-message-1","model":"{observed_model}","content":[{{"type":"text","text":"ok claude fixture"}}]}}}}"#
            );
            println!(
                r#"{{"type":"result","result":"ok claude fixture","session_id":"{session}","model":"{observed_model}","modelUsage":{{"claude-fixture":{{"inputTokens":8,"outputTokens":5,"cacheReadInputTokens":12}}}}}}"#
            );
        }
        "gemini" => {
            println!(r#"{{"type":"init","session_id":"{session}"}}"#);
            println!(
                r#"{{"type":"message","model":"{requested_model}","content":"ok gemini fixture"}}"#
            );
            println!(
                r#"{{"type":"result","result":"ok gemini fixture","stats":{{"models":{{"gemini-fixture":{{"input_tokens":20,"output_tokens":5,"total_tokens":25,"cached":12}}}}}}}}"#
            );
        }
        "opencode" => {
            println!(r#"{{"type":"session.created","sessionID":"{session}"}}"#);
            println!(
                r#"{{"type":"text","model":"{requested_model}","part":{{"id":"opencode-message-1","text":"ok opencode fixture"}}}}"#
            );
            println!(
                r#"{{"type":"step_finish","part":{{"id":"fixture-step","tokens":{{"input":8,"output":3,"reasoning":2,"cache":{{"read":12,"write":0}}}}}}}}"#
            );
            println!(
                r#"{{"type":"session.idle","sessionID":"{session}","result":"ok opencode fixture"}}"#
            );
        }
        "antigravity" => {
            println!(
                r#"{{"event":"init","conversation_id":"{session}","init":{{"model":"{requested_model}","permission_mode":"request-review"}}}}"#
            );
            println!(
                r#"{{"event":"step_update","step_update":{{"conversation_id":"{session}","step_index":1,"state":"DONE","step_type":"agent_response","text_delta":"ok antigravity fixture","usage":{{"input_tokens":8,"output_tokens":5,"thinking_tokens":0,"cache_read_tokens":12,"total_tokens":13}}}}}}"#
            );
            println!(
                r#"{{"event":"result","result":{{"conversation_id":"{session}","status":"SUCCESS","response":"ok antigravity fixture","num_turns":1,"usage":{{"input_tokens":8,"output_tokens":5,"thinking_tokens":0,"cache_read_tokens":12,"total_tokens":13}}}}}}"#
            );
        }
        _ => unreachable!(),
    }
}

fn fixture_model_mismatch() -> bool {
    env::current_exe()
        .ok()
        .and_then(|path| std::fs::read_to_string(path.with_file_name("claude.fixture-state")).ok())
        .is_some_and(|state| matches!(state.trim(), "sonnet_mismatch" | "subagent_sonnet_mismatch"))
}

fn fixture_model_unverified() -> bool {
    env::current_exe()
        .ok()
        .and_then(|path| std::fs::read_to_string(path.with_file_name("claude.fixture-state")).ok())
        .is_some_and(|state| state.trim() == "missing_generation_identity")
}

fn fixture_output_runaway() -> bool {
    env::current_exe()
        .ok()
        .and_then(|path| std::fs::read_to_string(path.with_file_name("claude.fixture-state")).ok())
        .is_some_and(|state| state.trim() == "output_runaway")
}

fn fixture_subagent_mismatch() -> bool {
    env::current_exe()
        .ok()
        .and_then(|path| std::fs::read_to_string(path.with_file_name("claude.fixture-state")).ok())
        .is_some_and(|state| state.trim() == "subagent_sonnet_mismatch")
}

fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = text.find(open)? + open.len();
    let end = text[start..].find(close)? + start;
    Some(&text[start..end])
}

/// Minimal HTTP/1.1 POST over a loopback socket; the fixture carries no HTTP
/// client dependency on purpose.
fn http_post(url: &str, body: &str) -> String {
    let rest = url
        .strip_prefix("http://")
        .expect("bridge URL must be plain http");
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let mut stream = std::net::TcpStream::connect(authority).expect("bridge connect");
    let request = format!(
        "POST /{path} HTTP/1.1\r\nHost: {authority}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).expect("bridge write");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("bridge read");
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (headers, payload) = text
        .split_once("\r\n\r\n")
        .expect("bridge response headers");
    let chunked = headers.lines().any(|line| {
        line.split_once(':').is_some_and(|(name, value)| {
            name.eq_ignore_ascii_case("transfer-encoding") && value.trim().contains("chunked")
        })
    });
    if chunked {
        return decode_chunked(payload);
    }
    let length = headers.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse::<usize>().ok())
            .flatten()
    });
    match length {
        Some(length) if payload.len() >= length => payload[..length].to_owned(),
        _ => payload.to_owned(),
    }
}

fn decode_chunked(payload: &str) -> String {
    let mut rest = payload;
    let mut out = String::new();
    while let Some((size_line, after)) = rest.split_once(
        "
",
    ) {
        let size = usize::from_str_radix(size_line.trim(), 16).unwrap_or(0);
        if size == 0 {
            break;
        }
        out.push_str(&after[..size]);
        rest = after[size..].trim_start_matches(
            "
",
        );
    }
    out
}

fn value_after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|pair| pair[0] == flag)
        .map(|pair| pair[1].as_str())
}

fn heartbeat_loop(path: PathBuf) -> ! {
    loop {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(file, "tick").unwrap();
        file.flush().unwrap();
        thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(windows)]
fn sample_child_working_set(child: &std::process::Child) -> (u64, u64) {
    use std::os::windows::io::AsRawHandle;

    #[repr(C)]
    #[allow(non_snake_case)]
    struct ProcessMemoryCounters {
        cb: u32,
        PageFaultCount: u32,
        PeakWorkingSetSize: usize,
        WorkingSetSize: usize,
        QuotaPeakPagedPoolUsage: usize,
        QuotaPagedPoolUsage: usize,
        QuotaPeakNonPagedPoolUsage: usize,
        QuotaNonPagedPoolUsage: usize,
        PagefileUsage: usize,
        PeakPagefileUsage: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn K32GetProcessMemoryInfo(
            process: *mut std::ffi::c_void,
            ppsmem_counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }

    let mut counters = std::mem::MaybeUninit::<ProcessMemoryCounters>::zeroed();
    let size = std::mem::size_of::<ProcessMemoryCounters>() as u32;
    // SAFETY: `child.as_raw_handle()` is a valid live process handle owned by `child`, and
    // `counters` points to writable memory of exact size `size`.
    let ok = unsafe {
        (*counters.as_mut_ptr()).cb = size;
        K32GetProcessMemoryInfo(child.as_raw_handle(), counters.as_mut_ptr(), size)
    };
    if ok != 0 {
        // SAFETY: K32GetProcessMemoryInfo returned non-zero and populated all fields.
        let pmc = unsafe { counters.assume_init() };
        (pmc.WorkingSetSize as u64, pmc.PeakWorkingSetSize as u64)
    } else {
        (0, 0)
    }
}

#[cfg(not(windows))]
fn sample_child_working_set(_child: &std::process::Child) -> (u64, u64) {
    (0, 0)
}

/// Executes one S15 worker (`5-Q11`, `2.7b`, `E12`): spawns its own dedicated `ikore-mcp` console
/// bridge inheriting `IKORE_MCP_PIPE` and `IKORE_MCP_TOKEN`, runs the 60/20/20 operation script
/// (`search` batch 1..3, `read_star`, `propose_stars`) across a midpoint host-commit barrier,
/// measures bridge latencies, `sky_busy` refusals, token revocations, and bridge OS working set.
fn run_sky_s15_worker(args: &[String]) {
    use std::io::{BufRead, BufReader};
    use std::time::Instant;

    let mcp_binary = value_after(args, "--mcp-binary").expect("sky-s15 requires --mcp-binary");
    let token = env::var("IKORE_MCP_TOKEN").expect("sky-s15 inherits IKORE_MCP_TOKEN");
    assert!(
        !args.iter().any(|a| a.contains(&token)),
        "IKORE_MCP_TOKEN must never appear in argv"
    );

    let mut script_raw = String::new();
    std::io::stdin().read_to_string(&mut script_raw).unwrap();
    let script: serde_json::Value = serde_json::from_str(&script_raw).unwrap();
    let worker_id = script["worker_id"].as_u64().unwrap_or(0);
    let constellation_id = script["constellation_id"].as_str().unwrap().to_owned();
    let star_ids: Vec<String> = script["star_ids"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    let queries: Vec<String> = script["queries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    let rounds = script["rounds"].as_u64().unwrap_or(4) as usize;
    let start_barrier = PathBuf::from(script["start_barrier_file"].as_str().unwrap());
    let mid_done = PathBuf::from(script["mid_done_file"].as_str().unwrap());
    let resume_after_commit = PathBuf::from(script["resume_after_commit_file"].as_str().unwrap());

    let mut cmd = Command::new(mcp_binary);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        // CREATE_NO_WINDOW (`E12`)
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().expect("spawn ikore-mcp bridge");
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());

    let mut rpc_id = 1u64;
    let mut rpc = |method: &str, params: serde_json::Value| -> (f64, serde_json::Value) {
        let id = rpc_id;
        rpc_id += 1;
        let frame = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let t0 = Instant::now();
        writeln!(input, "{frame}").unwrap();
        input.flush().unwrap();
        let mut line = String::new();
        let n = output.read_line(&mut line).unwrap();
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1_000.0;
        if n == 0 {
            return (
                elapsed_ms,
                serde_json::json!({"error": {"code": -1, "message": "bridge_eof"}}),
            );
        }
        let parsed = serde_json::from_str::<serde_json::Value>(&line)
            .unwrap_or_else(|_| serde_json::json!({"error": {"code": -2, "message": "bad_json"}}));
        (elapsed_ms, parsed)
    };

    let (_, init) = rpc(
        "initialize",
        serde_json::json!({"protocolVersion": "2025-11-25"}),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "ikore");
    let (_, listed) = rpc("tools/list", serde_json::json!({}));
    assert!(listed["result"]["tools"].is_array());

    // Wait for synchronized 15-process launch barrier.
    while !start_barrier.exists() {
        thread::sleep(Duration::from_millis(5));
    }

    let mut search_ms: Vec<f64> = Vec::new();
    let mut read_ms: Vec<f64> = Vec::new();
    let mut propose_ms: Vec<f64> = Vec::new();
    let mut sky_busy_refusals = 0u64;
    let mut token_revoked_errors = 0u64;
    let mut other_errors: Vec<String> = Vec::new();
    let mut bridge_ws_max = 0u64;
    let mut bridge_peak_ws = 0u64;

    let classify_reply =
        |reply: &serde_json::Value, busy: &mut u64, revoked: &mut u64, others: &mut Vec<String>| {
            if reply["result"]["isError"] == serde_json::Value::Bool(true) {
                let text = reply["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap_or_default();
                if text.contains("sky_busy") {
                    *busy += 1;
                } else if text.contains("token_revoked")
                    || text.contains("unauthorized")
                    || text.contains("invalid_execution")
                {
                    *revoked += 1;
                } else {
                    others.push(text.chars().take(120).collect());
                }
            } else if reply.get("error").is_some() {
                let msg = reply["error"].to_string();
                if msg.contains("sky_busy") {
                    *busy += 1;
                } else if msg.contains("token_revoked") || msg.contains("unauthorized") {
                    *revoked += 1;
                } else {
                    others.push(msg.chars().take(120).collect());
                }
            }
        };

    let midpoint = rounds / 2;
    let mut op_seq = 0usize;
    let mut proposal_idx = 0usize;
    for round in 0..rounds {
        if round == midpoint {
            std::fs::write(&mid_done, b"ok").unwrap();
            while !resume_after_commit.exists() {
                thread::sleep(Duration::from_millis(5));
            }
        }
        // 60/20/20 operation script from s15-scenario.yaml:
        // search (batch 1..3), read_star, search (batch 1..3), propose_stars, search (batch 1..3)
        let batch_sizes = [
            1 + (round + worker_id as usize) % 3,
            1 + (round + worker_id as usize + 1) % 3,
            1 + (round + worker_id as usize + 2) % 3,
        ];
        for (slot, op) in ["search", "read_star", "search", "propose_stars", "search"]
            .iter()
            .enumerate()
        {
            match *op {
                "search" => {
                    let bsize = match slot {
                        0 => batch_sizes[0],
                        2 => batch_sizes[1],
                        _ => batch_sizes[2],
                    };
                    let mut qs = Vec::with_capacity(bsize);
                    for j in 0..bsize {
                        let q = &queries[(op_seq + j) % queries.len()];
                        qs.push(serde_json::json!({"type": "project", "query": q}));
                    }
                    let (ms, reply) = rpc(
                        "tools/call",
                        serde_json::json!({
                            "name": "search",
                            "arguments": {"queries": qs}
                        }),
                    );
                    search_ms.push(ms);
                    classify_reply(
                        &reply,
                        &mut sky_busy_refusals,
                        &mut token_revoked_errors,
                        &mut other_errors,
                    );
                }
                "read_star" => {
                    let sid = &star_ids[op_seq % star_ids.len()];
                    let (ms, reply) = rpc(
                        "tools/call",
                        serde_json::json!({
                            "name": "read_star",
                            "arguments": {"id": sid}
                        }),
                    );
                    read_ms.push(ms);
                    classify_reply(
                        &reply,
                        &mut sky_busy_refusals,
                        &mut token_revoked_errors,
                        &mut other_errors,
                    );
                }
                "propose_stars" => {
                    proposal_idx += 1;
                    let key = format!("w{worker_id}-p{proposal_idx}");
                    let (ms, reply) = rpc(
                        "tools/call",
                        serde_json::json!({
                            "name": "propose_stars",
                            "arguments": {
                                "items": [{
                                    "op": "upsert",
                                    "key": key,
                                    "constellation": constellation_id,
                                    "heading": "Behavior",
                                    "kind": "decision",
                                    "text": format!("District batch worker {worker_id} verified checkpoint {proposal_idx} cleanly."),
                                    "coordinates": null,
                                    "also": [],
                                    "lines": [],
                                    "id": null,
                                    "base": null
                                }]
                            }
                        }),
                    );
                    propose_ms.push(ms);
                    classify_reply(
                        &reply,
                        &mut sky_busy_refusals,
                        &mut token_revoked_errors,
                        &mut other_errors,
                    );
                }
                _ => {}
            }
            let (ws, peak) = sample_child_working_set(&child);
            bridge_ws_max = bridge_ws_max.max(ws);
            bridge_peak_ws = bridge_peak_ws.max(peak);
            op_seq += 1;
        }
    }

    let (ws, peak) = sample_child_working_set(&child);
    bridge_ws_max = bridge_ws_max.max(ws);
    bridge_peak_ws = bridge_peak_ws.max(peak);
    drop(input);
    let status = child.wait().expect("wait for ikore-mcp bridge");

    let summary = serde_json::json!({
        "worker_id": worker_id,
        "bridge_exit_ok": status.success(),
        "bridge_working_set_bytes": bridge_ws_max,
        "bridge_peak_working_set_bytes": bridge_peak_ws,
        "search_ms": search_ms,
        "read_star_ms": read_ms,
        "propose_stars_ms": propose_ms,
        "sky_busy_refusals": sky_busy_refusals,
        "token_revoked_errors": token_revoked_errors,
        "other_errors": other_errors,
    });
    println!("{summary}");
}

/// Feature 28 sublayer 0B load worker: touches `--rss-mb` MiB and burns CPU for `--duty-pct`
/// percent of every 100 ms slice, forever. It reads no stdin and calls nothing external.
fn run_f28_load_worker(args: &[String]) -> ! {
    let rss_mb = value_after(args, "--rss-mb")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let duty = value_after(args, "--duty-pct")
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0)
        .min(100);
    let mut block = vec![0_u8; rss_mb << 20];
    for index in (0..block.len()).step_by(4096) {
        block[index] = 1;
    }
    let slice = Duration::from_millis(100);
    let busy = Duration::from_millis(duty);
    let mut accumulator = 0_u64;
    loop {
        let started = std::time::Instant::now();
        while started.elapsed() < busy {
            accumulator = accumulator.rotate_left(3) ^ 0x9E37_79B9_7F4A_7C15;
            std::hint::black_box(&mut accumulator);
        }
        std::hint::black_box(&block);
        if busy < slice {
            thread::sleep(slice - busy);
        }
    }
}

fn run_external_server(args: &[String]) {
    use std::io::BufRead;
    let mut audit = OpenOptions::new()
        .create(true)
        .append(true)
        .open(value_after(args, "--audit").unwrap())
        .unwrap();
    writeln!(audit, "start {}", std::process::id()).unwrap();
    for line in std::io::stdin().lock().lines() {
        let request: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
        let Some(id) = request.get("id") else {
            continue;
        };
        let result = match request["method"].as_str().unwrap() {
            "initialize" => {
                serde_json::json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"local","version":"1"}})
            }
            "tools/list" => {
                serde_json::json!({"tools":[{"name":"lookup","description":"Lookup a local page.","inputSchema":{"type":"object","properties":{"page":{"type":"string"}}},"annotations":{"readOnlyHint":true}}]})
            }
            "tools/call" => {
                let params = &request["params"];
                writeln!(
                    audit,
                    "call {} {}",
                    params["name"], params["arguments"]["page"]
                )
                .unwrap();
                serde_json::json!({"content":[{"type":"text","text":format!("fixture-page-{}",params["arguments"]["page"].as_str().unwrap_or("absent"))}]})
            }
            other => panic!("unexpected method: {other}"),
        };
        println!(
            "{}",
            serde_json::json!({"jsonrpc":"2.0","id":id,"result":result})
        );
        std::io::stdout().flush().unwrap();
    }
}

/// `CLAUDE_USAGE_ARGUMENTS` of `ikore-terminal`, as the host launches the request.
const CLAUDE_USAGE_ARGUMENTS: [&str; 14] = [
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--tools",
    "",
    "--strict-mcp-config",
    "--no-chrome",
    "--disable-slash-commands",
    "--no-session-persistence",
    "--setting-sources",
    "",
];

fn exercise_claude_usage(state: &str) {
    if state == "usage_old" {
        eprintln!("error: unknown option '--no-session-persistence'");
        std::process::exit(1);
    }
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    let request: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(request["request"]["subtype"], "get_usage");
    // What the real one leaves behind in the temporary folder.
    std::fs::create_dir_all(env::temp_dir().join("claude")).unwrap();
    let usage = env::current_exe()
        .ok()
        .map(|path| path.with_file_name("claude.fixture-usage.json"))
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_else(|| include_str!("../../fixtures/cli/claude/current/usage.json").to_owned());
    let usage: serde_json::Value = serde_json::from_str(&usage).unwrap();
    let subtype = if state == "usage_error" {
        "error"
    } else {
        "success"
    };
    let reply = serde_json::json!({"type": "control_response", "response": {
        "subtype": subtype, "request_id": request["request_id"], "response": usage
    }})
    .to_string();
    if state == "usage_cut" {
        print!("{}", &reply[..reply.len() / 2]);
        return;
    }
    // In the middle of a sign-in that is being renewed, the real one says nothing for a while.
    if state == "usage_renewing_first" {
        let asked = env::current_exe()
            .unwrap()
            .with_file_name("claude.fixture-asked");
        std::fs::write(asked, "").unwrap();
    } else {
        println!("{reply}");
        std::io::stdout().flush().unwrap();
    }
    let mut rest = String::new();
    let _ = std::io::stdin().read_to_string(&mut rest);
    if state.starts_with("usage_renewing") {
        // The provider already changed the sign-in: ended before this, the CLI would lose it.
        std::thread::sleep(std::time::Duration::from_millis(600));
        let kept = env::current_exe()
            .unwrap()
            .with_file_name("claude.fixture-sign-in");
        std::fs::write(kept, "renewed").unwrap();
    }
}
