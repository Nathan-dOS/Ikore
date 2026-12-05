//! Shared HTTP client construction whose environment proxy configuration always
//! bypasses loopback destinations (`4-Q87`).

use std::net::IpAddr;

use reqwest::{Client, ClientBuilder, NoProxy, Proxy, Url};

/// Loopback destinations always excluded from environment proxies (`4-Q87`).
pub const LOOPBACK_NO_PROXY: &str = "127.0.0.0/8,::1,::ffff:127.0.0.0/104,localhost,localhost.";

/// Normalized environment proxy settings matching `hyper-util` precedence rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvProxyConfig {
    /// Proxy URL applied to non-loopback `http://` requests.
    pub http: Option<String>,
    /// Proxy URL applied to non-loopback `https://` requests.
    pub https: Option<String>,
    /// Effective `NO_PROXY` list combining [`LOOPBACK_NO_PROXY`] with any environment value.
    pub no_proxy: String,
}

impl EnvProxyConfig {
    /// Reads proxy settings from the current process environment.
    #[must_use]
    pub fn from_env() -> Self {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Reads proxy settings using `lookup`, matching `hyper-util`'s variable precedence:
    /// `REQUEST_METHOD` (CGI) disables environment proxies; `HTTP_PROXY`/`http_proxy` and
    /// `HTTPS_PROXY`/`https_proxy` fall back to `ALL_PROXY`/`all_proxy`; `NO_PROXY`/`no_proxy`
    /// is preserved after [`LOOPBACK_NO_PROXY`].
    #[must_use]
    pub fn from_lookup<F>(lookup: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        if lookup("REQUEST_METHOD").is_some() {
            return Self {
                http: None,
                https: None,
                no_proxy: LOOPBACK_NO_PROXY.to_owned(),
            };
        }
        let all = first_env(&lookup, &["ALL_PROXY", "all_proxy"])
            .as_deref()
            .and_then(normalize_proxy_uri);
        let http = first_env(&lookup, &["HTTP_PROXY", "http_proxy"])
            .as_deref()
            .and_then(normalize_proxy_uri)
            .or_else(|| all.clone());
        let https = first_env(&lookup, &["HTTPS_PROXY", "https_proxy"])
            .as_deref()
            .and_then(normalize_proxy_uri)
            .or(all);
        let existing_no = first_env(&lookup, &["NO_PROXY", "no_proxy"]);
        let no_proxy = merge_no_proxy(existing_no.as_deref());
        Self {
            http,
            https,
            no_proxy,
        }
    }

    /// Returns the proxy URI configured for `url` when ignoring user-supplied non-loopback
    /// `NO_PROXY` patterns, or `None` for loopback destinations and unproxied schemes.
    #[must_use]
    pub fn proxy_for_url(&self, url: &Url) -> Option<&str> {
        if is_loopback_url(url) {
            return None;
        }
        match url.scheme() {
            "http" => self.http.as_deref(),
            "https" => self.https.as_deref(),
            _ => None,
        }
    }
}

/// Returns `true` when `url` targets a loopback host (`127.0.0.0/8`, `::1`,
/// `::ffff:127.0.0.0/104`, `localhost`, `*.localhost`, or `localhost.`).
#[must_use]
pub fn is_loopback_url(url: &Url) -> bool {
    let Some(raw) = url.host_str() else {
        return false;
    };
    let host = raw.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => v4.is_loopback(),
            IpAddr::V6(v6) => {
                v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
            }
        };
    }
    let domain = host.strip_suffix('.').unwrap_or(host);
    domain.eq_ignore_ascii_case("localhost")
        || domain
            .rsplit_once('.')
            .is_some_and(|(_, tail)| tail.eq_ignore_ascii_case("localhost"))
}

/// Applies `config` to `builder`, disabling implicit system proxy resolution so
/// loopback destinations always connect directly while external destinations honor
/// the configured environment proxy (`4-Q87`).
#[must_use]
pub fn configure_client_builder(builder: ClientBuilder, config: &EnvProxyConfig) -> ClientBuilder {
    let mut builder = builder.no_proxy();
    let no_proxy = NoProxy::from_string(&config.no_proxy);
    if let Some(http_uri) = config.http.as_deref()
        && let Ok(proxy) = Proxy::http(http_uri)
    {
        builder = builder.proxy(proxy.no_proxy(no_proxy.clone()));
    }
    if let Some(https_uri) = config.https.as_deref()
        && let Ok(proxy) = Proxy::https(https_uri)
    {
        builder = builder.proxy(proxy.no_proxy(no_proxy));
    }
    builder
}

/// Returns a [`ClientBuilder`] honoring environment proxies for non-loopback hosts
/// and bypassing proxies for loopback hosts (`4-Q87`).
#[must_use]
pub fn client_builder() -> ClientBuilder {
    configure_client_builder(Client::builder(), &EnvProxyConfig::from_env())
}

/// Builds a default [`Client`] via [`client_builder`].
///
/// # Panics
///
/// Matches `reqwest::Client::new()` if the TLS backend fails to initialize.
#[must_use]
pub fn default_client() -> Client {
    client_builder()
        .build()
        .expect("default HTTP client builds with loopback proxy bypass")
}

fn first_env<F>(lookup: &F, names: &[&str]) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    for name in names {
        if let Some(value) = lookup(name) {
            return Some(value);
        }
    }
    None
}

fn normalize_proxy_uri(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if trimmed.contains("://") {
        trimmed.to_owned()
    } else {
        format!("http://{trimmed}")
    };
    let parsed = Url::parse(&candidate).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return None;
    }
    Some(parsed.to_string())
}

fn merge_no_proxy(existing: Option<&str>) -> String {
    match existing.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => format!("{LOOPBACK_NO_PROXY},{value}"),
        None => LOOPBACK_NO_PROXY.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::ffi::OsString;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;

    use super::*;

    const PROXY_ENV_KEYS: [&str; 9] = [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "NO_PROXY",
        "no_proxy",
        "REQUEST_METHOD",
    ];

    static ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    struct ScopedEnv {
        saved: Vec<(&'static str, Option<OsString>)>,
        _guard: std::sync::MutexGuard<'static, ()>,
    }

    impl ScopedEnv {
        fn set(entries: &[(&str, &str)]) -> Self {
            let guard = ENV_LOCK
                .get_or_init(|| Mutex::new(()))
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let saved = PROXY_ENV_KEYS
                .iter()
                .map(|&key| (key, std::env::var_os(key)))
                .collect();
            for key in PROXY_ENV_KEYS {
                // SAFETY: guarded by `ENV_LOCK` within this single-test nextest process
                // and restored by `Drop` before releasing the lock.
                unsafe { std::env::remove_var(key) };
            }
            for (key, value) in entries {
                // SAFETY: guarded by `ENV_LOCK` and restored on drop.
                unsafe { std::env::set_var(key, value) };
            }
            Self {
                saved,
                _guard: guard,
            }
        }
    }

    impl Drop for ScopedEnv {
        fn drop(&mut self) {
            for (key, value) in &self.saved {
                // SAFETY: lock is still held until after `drop` returns.
                unsafe {
                    match value {
                        Some(original) => std::env::set_var(key, original),
                        None => std::env::remove_var(key),
                    }
                }
            }
        }
    }

    fn config_from(pairs: &[(&str, &str)]) -> EnvProxyConfig {
        let map: HashMap<&str, &str> = pairs.iter().copied().collect();
        EnvProxyConfig::from_lookup(|name| map.get(name).map(|value| (*value).to_owned()))
    }

    fn respond_once(mut stream: TcpStream) {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut buf = [0u8; 1024];
        let _ = stream.read(&mut buf);
        let _ = stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
    }

    #[test]
    fn env_proxy_precedence_normalization_and_no_proxy_merge() {
        let cfg = config_from(&[
            ("HTTP_PROXY", "proxy.corp.example:8080"),
            ("http_proxy", "http://ignored.example:1111"),
            ("https_proxy", "https://secure.corp.example:8443"),
            ("NO_PROXY", "internal.example, 10.0.0.0/8"),
        ]);
        assert_eq!(cfg.http.as_deref(), Some("http://proxy.corp.example:8080/"));
        assert_eq!(
            cfg.https.as_deref(),
            Some("https://secure.corp.example:8443/")
        );
        assert_eq!(
            cfg.no_proxy,
            format!("{LOOPBACK_NO_PROXY},internal.example, 10.0.0.0/8")
        );

        let fallback = config_from(&[
            ("HTTP_PROXY", ""),
            ("http_proxy", "http://shadowed.example:1111"),
            ("all_proxy", "http://all.corp.example:3128"),
        ]);
        assert_eq!(
            fallback.http.as_deref(),
            Some("http://all.corp.example:3128/")
        );
        assert_eq!(
            fallback.https.as_deref(),
            Some("http://all.corp.example:3128/")
        );

        let invalid = config_from(&[
            ("HTTP_PROXY", "ftp://unsupported.example:21"),
            ("HTTPS_PROXY", "   "),
        ]);
        assert_eq!(invalid.http, None);
        assert_eq!(invalid.https, None);

        let cgi = config_from(&[
            ("REQUEST_METHOD", "GET"),
            ("HTTP_PROXY", "http://proxy.corp.example:8080"),
            ("HTTPS_PROXY", "http://proxy.corp.example:8443"),
        ]);
        assert_eq!(cgi.http, None);
        assert_eq!(cgi.https, None);
    }

    #[test]
    fn external_urls_retain_proxy_configuration_without_network() {
        let cfg = config_from(&[
            (
                "HTTP_PROXY",
                "http://alice:proxy-secret@proxy.example.com:8080",
            ),
            ("HTTPS_PROXY", "http://secure-proxy.example.com:8443"),
        ]);
        let client = configure_client_builder(Client::builder(), &cfg)
            .build()
            .unwrap();
        let debug = format!("{client:?}");
        assert!(debug.contains("http://proxy.example.com:8080/"), "{debug}");
        assert!(
            debug.contains("http://secure-proxy.example.com:8443/"),
            "{debug}"
        );
        assert!(
            !debug.contains("proxy-secret"),
            "proxy password must stay redacted: {debug}"
        );

        for external in [
            "http://example.com/v1",
            "http://localhost.example.com/",
            "http://notlocalhost/",
        ] {
            let url = Url::parse(external).unwrap();
            assert_eq!(
                cfg.proxy_for_url(&url),
                Some("http://alice:proxy-secret@proxy.example.com:8080/"),
                "{external}"
            );
        }
        assert_eq!(
            cfg.proxy_for_url(&Url::parse("https://api.openai.com/v1/models").unwrap()),
            Some("http://secure-proxy.example.com:8443/")
        );

        for loopback in [
            "http://127.0.0.1:11434/api/embed",
            "http://127.0.1.1:11434/",
            "http://[::1]:11434/api/embed",
            "http://[::ffff:127.0.0.1]:11434/",
            "http://localhost:11434/api/embed",
            "http://LOCALHOST:11434/",
            "http://sub.localhost:11434/",
            "http://localhost.:11434/",
            "https://127.0.0.1:8443/",
            "https://[::1]:8443/",
            "https://localhost:8443/",
        ] {
            let url = Url::parse(loopback).unwrap();
            assert_eq!(cfg.proxy_for_url(&url), None, "{loopback}");
        }

        let empty = configure_client_builder(Client::builder(), &config_from(&[]))
            .build()
            .unwrap();
        assert!(!format!("{empty:?}").contains("proxies"));
    }

    #[tokio::test]
    async fn loopback_requests_bypass_unreachable_env_proxy() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for stream in listener.incoming().take(2) {
                respond_once(stream.unwrap());
            }
        });

        let client = {
            let _env = ScopedEnv::set(&[
                ("HTTP_PROXY", "http://127.0.0.1:9"),
                ("HTTPS_PROXY", "http://127.0.0.1:9"),
            ]);
            client_builder()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap()
        };

        for url in [
            format!("http://127.0.0.1:{port}/health"),
            format!("http://localhost:{port}/health"),
        ] {
            let body = client.get(&url).send().await.unwrap().text().await.unwrap();
            assert_eq!(body, "ok", "{url}");
        }
        server.join().unwrap();

        if let Ok(v6_listener) = TcpListener::bind("[::1]:0") {
            let v6_port = v6_listener.local_addr().unwrap().port();
            let v6_server = std::thread::spawn(move || {
                let (stream, _) = v6_listener.accept().unwrap();
                respond_once(stream);
            });
            let body = client
                .get(format!("http://[::1]:{v6_port}/health"))
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap();
            assert_eq!(body, "ok");
            v6_server.join().unwrap();
        }
    }
}
