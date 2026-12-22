//! The Path C (text) route with the real Ollama provider, inside an async runtime.
//!
//! The provider is synchronous and owns a private runtime, so a search reached straight from
//! an async task panicked with "Cannot start a runtime from within a runtime". The other
//! fixtures register an app without a provider, which hid the defect.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use ikore_sky::index::{EmbeddingProvider, pinned_embedding_model};
use ikore_sky::tools::CliTransportCapabilities;
use serde_json::json;

use super::*;
use crate::persistence_service::CreateProjectRequest;
use crate::sky_host::app::{SkyApp, install_sky_app_for_tests};
use crate::sky_host::ollama::OllamaEmbeddingProvider;

/// A loopback Ollama that serves the pinned tag and 768-dimension embeddings, and records the
/// request paths.
fn fake_ollama() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("address");
    let paths = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&paths);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut request_line = String::new();
            if reader.read_line(&mut request_line).is_err() {
                continue;
            }
            let mut length = 0;
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).is_err() || header.trim().is_empty() {
                    break;
                }
                if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().expect("length");
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).expect("body");
            let path = request_line
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_owned();
            seen.lock().unwrap().push(path.clone());
            let pin = pinned_embedding_model();
            let answer = if path == "/api/tags" {
                json!({"models": [{"name": pin.tag, "digest": pin.manifest_sha256}]})
            } else {
                let inputs = serde_json::from_slice::<serde_json::Value>(&body)
                    .ok()
                    .and_then(|value| value["input"].as_array().map(Vec::len))
                    .unwrap_or(1);
                let vector = vec![0.1_f32; pin.dimension];
                json!({"embeddings": vec![vector; inputs]})
            }
            .to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}",
                answer.len()
            );
        }
    });
    (format!("http://{address}"), paths)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_path_c_search_with_the_real_ollama_provider_runs_off_the_async_thread() {
    let data = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let service = PersistenceService::initialize(data.path()).unwrap();
    let project = service
        .create_project(CreateProjectRequest {
            workspace_path: workspace.path().to_string_lossy().into_owned(),
            name: Some("Path C search".to_owned()),
        })
        .unwrap()
        .project
        .id;
    std::fs::create_dir_all(workspace.path().join("observatory")).unwrap();
    let (url, paths) = fake_ollama();
    let provider =
        OllamaEmbeddingProvider::new(url, pinned_embedding_model().tag).expect("provider");
    install_sky_app_for_tests(
        service.database_path(),
        Arc::new(SkyApp::new_with(
            service.database_path(),
            Some(Box::new(provider) as Box<dyn EmbeddingProvider + Send>),
            false,
        )),
    );
    let session = service
        .prepare_sky_agent_session(
            &project,
            workspace.path(),
            &custom_step_key("path-c-search", 0),
            &pulsation_grant(PulsationStage::Specification),
            None,
        )
        .unwrap();
    let turns = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_turns = Arc::clone(&turns);
    // The route runs in its own task, so a panic in it is reported as a failed join.
    let outcome = tokio::spawn(async move {
        session
            .run_cli(
                CliTransportCapabilities {
                    backend: "custom".to_owned(),
                    adapter_version: "test".to_owned(),
                    supports_mcp: false,
                    native_resume: true,
                },
                "path-c-search",
                move |turn| {
                    let turns = Arc::clone(&seen_turns);
                    async move {
                        let round = {
                            let mut turns = turns.lock().unwrap();
                            turns.push(turn.context.unwrap_or_default());
                            turns.len()
                        };
                        let raw_output = if round == 1 {
                            r#"{"search":[{"type":"project","query":"shipping in the order total"}]}"#
                        } else {
                            "Final"
                        };
                        Ok(Some(AutomationStepCompletion {
                            terminal_run_id: format!("path-c-{round}"),
                            raw_output: raw_output.to_owned(),
                            observed_model: "fake".to_owned(),
                            native_session_id: Some("session-1".to_owned()),
                        }))
                    }
                },
            )
            .await
    })
    .await
    .expect("the Path C search must not panic inside the async task")
    .unwrap();
    assert_eq!(outcome.unwrap().raw_output, "Final");
    assert!(
        paths
            .lock()
            .unwrap()
            .iter()
            .any(|path| path == "/api/embed"),
        "the search must have asked Ollama for the query embedding"
    );
    let turns = turns.lock().unwrap();
    assert_eq!(turns.len(), 2, "the search result resumes the session once");
    assert!(
        !turns[1].contains("invalid_query"),
        "the search result must reach the second turn: {}",
        turns[1]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropping_the_provider_inside_an_async_task_does_not_panic() {
    let provider = OllamaEmbeddingProvider::new("http://127.0.0.1:9", "m").expect("provider");
    tokio::spawn(async move { drop(provider) })
        .await
        .expect("the last reference to a Sky app may be released by an async task");
}
