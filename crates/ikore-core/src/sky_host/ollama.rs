//! The Ollama HTTP embedding provider of the Sky (`E7`, `SS-R03`, `4-Q38`).
//!
//! `POST /api/embed` with the whole batch and `truncate: false`, so an input past the window is
//! an error instead of a silently shortened vector; `GET /api/tags` for the manifest digest of
//! the pinned tag. The provider is synchronous, as the index and the tools expect: it owns a
//! small current-thread runtime and must be called from a blocking thread, never from async code.

use std::time::Duration;

use ikore_sky::index::{EmbeddingProvider, IndexError, IndexErrorCode};
use serde_json::{Value, json};

/// `keep_alive` of document updates and queries (`E7`).
pub const OLLAMA_KEEP_ALIVE: &str = "30m";
/// The local Ollama endpoint of the architecture (`E7`).
pub const OLLAMA_BASE_URL: &str = "http://127.0.0.1:11434";

fn unavailable(message: &str) -> IndexError {
    IndexError {
        code: IndexErrorCode::EmbeddingsUnavailable,
        message: message.to_owned(),
    }
}

/// Embeddings of the pinned tag from a local Ollama.
pub struct OllamaEmbeddingProvider {
    client: reqwest::Client,
    /// `None` only while dropping.
    runtime: Option<tokio::runtime::Runtime>,
    base_url: String,
    model: String,
}

impl std::fmt::Debug for OllamaEmbeddingProvider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OllamaEmbeddingProvider")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

impl OllamaEmbeddingProvider {
    /// A provider for `model` at `base_url`, with a 60 s request timeout.
    pub fn new(base_url: impl Into<String>, model: impl Into<String>) -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let client = crate::http_client::client_builder()
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(std::io::Error::other)?;
        Ok(Self {
            client,
            runtime: Some(runtime),
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            model: model.into(),
        })
    }

    fn runtime(&self) -> Result<&tokio::runtime::Runtime, IndexError> {
        self.runtime
            .as_ref()
            .ok_or_else(|| unavailable("The embedding provider is closing."))
    }

    fn post(&self, path: &str, body: Value) -> Result<Value, IndexError> {
        self.runtime()?.block_on(async {
            let response = self
                .client
                .post(format!("{}{path}", self.base_url))
                .json(&body)
                .send()
                .await
                .map_err(|_| unavailable("Ollama could not be reached."))?;
            if !response.status().is_success() {
                return Err(unavailable("Ollama refused the embedding request."));
            }
            response
                .json::<Value>()
                .await
                .map_err(|_| unavailable("Ollama sent an unreadable answer."))
        })
    }

    fn get(&self, path: &str) -> Result<Value, IndexError> {
        self.runtime()?.block_on(async {
            let response = self
                .client
                .get(format!("{}{path}", self.base_url))
                .send()
                .await
                .map_err(|_| unavailable("Ollama could not be reached."))?;
            if !response.status().is_success() {
                return Err(unavailable("Ollama refused the model listing."));
            }
            response
                .json::<Value>()
                .await
                .map_err(|_| unavailable("Ollama sent an unreadable answer."))
        })
    }
}

/// The last holder of a Sky app may be an async task, where dropping a runtime
/// panics; shutting it down in the background does not.
impl Drop for OllamaEmbeddingProvider {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

impl EmbeddingProvider for OllamaEmbeddingProvider {
    fn embed_batch(
        &mut self,
        inputs: &[String],
        keep_alive: &str,
    ) -> Result<Vec<Vec<f32>>, IndexError> {
        if inputs.is_empty() {
            return Ok(Vec::new());
        }
        let answer = self.post(
            "/api/embed",
            json!({
                "model": self.model,
                "input": inputs,
                "keep_alive": keep_alive,
                "truncate": false,
            }),
        )?;
        let rows = answer
            .get("embeddings")
            .and_then(Value::as_array)
            .ok_or_else(|| unavailable("Ollama sent no embeddings."))?;
        if rows.len() != inputs.len() {
            return Err(unavailable("Ollama sent a different number of embeddings."));
        }
        rows.iter()
            .map(|row| {
                row.as_array()
                    .ok_or_else(|| unavailable("Ollama sent a malformed embedding."))?
                    .iter()
                    .map(|value| {
                        value
                            .as_f64()
                            .map(|number| number as f32)
                            .ok_or_else(|| unavailable("Ollama sent a malformed embedding."))
                    })
                    .collect()
            })
            .collect()
    }

    fn check_model_digest(&mut self) -> Result<String, IndexError> {
        let answer = self.get("/api/tags")?;
        answer
            .get("models")
            .and_then(Value::as_array)
            .and_then(|models| {
                models.iter().find(|entry| {
                    entry.get("name").and_then(Value::as_str) == Some(self.model.as_str())
                        || entry.get("model").and_then(Value::as_str) == Some(self.model.as_str())
                })
            })
            .and_then(|entry| entry.get("digest").and_then(Value::as_str))
            .map(|digest| digest.trim_start_matches("sha256:").to_owned())
            .ok_or_else(|| unavailable("The pinned embedding model is not installed."))
    }

    fn document_update_keep_alive(&self) -> Option<&str> {
        Some(OLLAMA_KEEP_ALIVE)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    use super::*;

    /// A one-request-per-connection HTTP server on loopback that answers from `route` and
    /// reports each request body.
    fn fake_ollama(
        route: impl Fn(&str, &str) -> (u16, String) + Send + 'static,
        requests: usize,
    ) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address");
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(requests) {
                let mut stream = stream.expect("stream");
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut request_line = String::new();
                reader.read_line(&mut request_line).expect("line");
                let mut length = 0;
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).expect("header");
                    if header.trim().is_empty() {
                        break;
                    }
                    if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:")
                    {
                        length = value.trim().parse().expect("length");
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).expect("body");
                let body = String::from_utf8(body).expect("utf8");
                let path = request_line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_owned();
                let (status, answer) = route(&path, &body);
                let _ = sender.send(body);
                write!(
                    stream,
                    "HTTP/1.1 {status} OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}",
                    answer.len()
                )
                .expect("answer");
            }
        });
        (format!("http://{address}"), receiver)
    }

    #[test]
    fn a_batch_goes_out_whole_without_truncation_and_comes_back_in_order() {
        let (url, bodies) = fake_ollama(
            |path, _| {
                assert_eq!(path, "/api/embed");
                (
                    200,
                    json!({"embeddings": [[0.5, 0.5], [1.0, 0.0]]}).to_string(),
                )
            },
            1,
        );
        let mut provider =
            OllamaEmbeddingProvider::new(url, "nomic-embed-text:137m-v1.5-fp16").expect("provider");
        let vectors = provider
            .embed_batch(&["a".to_owned(), "b".to_owned()], "30m")
            .expect("embed");
        assert_eq!(vectors, vec![vec![0.5, 0.5], vec![1.0, 0.0]]);
        let sent: Value = serde_json::from_str(&bodies.recv().expect("body")).expect("json");
        assert_eq!(sent["truncate"], false);
        assert_eq!(sent["keep_alive"], "30m");
        assert_eq!(sent["input"], json!(["a", "b"]));
    }

    #[test]
    fn a_short_answer_or_an_error_status_is_embeddings_unavailable() {
        let (url, _bodies) =
            fake_ollama(|_, _| (200, json!({"embeddings": [[0.5]]}).to_string()), 1);
        let mut provider = OllamaEmbeddingProvider::new(url, "m").expect("provider");
        let short = provider
            .embed_batch(&["a".to_owned(), "b".to_owned()], "30m")
            .expect_err("one vector for two inputs");
        assert_eq!(short.code, IndexErrorCode::EmbeddingsUnavailable);
        let (url, _bodies) = fake_ollama(|_, _| (500, "{}".to_owned()), 1);
        let mut failing = OllamaEmbeddingProvider::new(url, "m").expect("provider");
        assert!(failing.embed_batch(&["a".to_owned()], "30m").is_err());
        let mut closed = OllamaEmbeddingProvider::new("http://127.0.0.1:9", "m").expect("provider");
        assert!(closed.check_model_digest().is_err());
    }

    #[test]
    fn the_digest_is_the_manifest_digest_of_the_pinned_tag() {
        let (url, _bodies) = fake_ollama(
            |path, _| {
                assert_eq!(path, "/api/tags");
                (
                    200,
                    json!({"models": [
                        {"name": "other:latest", "digest": "1111"},
                        {"name": "nomic-embed-text:137m-v1.5-fp16", "digest": "0a109f"}
                    ]})
                    .to_string(),
                )
            },
            1,
        );
        let mut provider =
            OllamaEmbeddingProvider::new(url, "nomic-embed-text:137m-v1.5-fp16").expect("provider");
        assert_eq!(provider.check_model_digest().expect("digest"), "0a109f");
    }

    #[test]
    fn provider_reaches_loopback_ollama_when_env_proxies_point_to_unused_port() {
        use std::ffi::OsString;
        use std::sync::{Mutex, OnceLock};

        const KEYS: [&str; 8] = [
            "HTTP_PROXY",
            "http_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy",
            "NO_PROXY",
            "no_proxy",
        ];
        static ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        struct Restore(Vec<(&'static str, Option<OsString>)>);
        impl Drop for Restore {
            fn drop(&mut self) {
                for (key, value) in &self.0 {
                    // SAFETY: `ENV_LOCK` is held across the guard's lifetime.
                    unsafe {
                        match value {
                            Some(original) => std::env::set_var(key, original),
                            None => std::env::remove_var(key),
                        }
                    }
                }
            }
        }

        let (url, _bodies) = fake_ollama(
            |path, _| {
                assert_eq!(path, "/api/tags");
                (
                    200,
                    json!({"models": [{"name": "m", "digest": "sha256:abc123"}]}).to_string(),
                )
            },
            1,
        );
        let mut provider = {
            let _lock = ENV_LOCK
                .get_or_init(|| Mutex::new(()))
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _restore = Restore(
                KEYS.iter()
                    .map(|&key| (key, std::env::var_os(key)))
                    .collect(),
            );
            for key in KEYS {
                // SAFETY: guarded by `ENV_LOCK` and restored by `_restore` on drop.
                unsafe { std::env::remove_var(key) };
            }
            for key in ["HTTP_PROXY", "HTTPS_PROXY"] {
                // SAFETY: guarded by `ENV_LOCK` and restored by `_restore` on drop.
                unsafe { std::env::set_var(key, "http://127.0.0.1:9") };
            }
            OllamaEmbeddingProvider::new(url, "m").expect("provider")
        };
        assert_eq!(provider.check_model_digest().expect("digest"), "abc123");
    }
}
