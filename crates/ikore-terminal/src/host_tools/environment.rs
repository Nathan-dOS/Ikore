//! Host-selected build variables and network settings. No arbitrary agent overlay.
use std::{collections::BTreeMap, ffi::OsString, path::Path};
pub type Network = BTreeMap<String, String>;
const NETWORK_KEYS: [&str; 5] = [
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "NO_PROXY",
    "NODE_EXTRA_CA_CERTS",
    "NODE_USE_SYSTEM_CA",
];
pub fn network(user: &Network, configured: &Network, go: bool) -> Network {
    let mut result = Network::new();
    for key in NETWORK_KEYS {
        let get = |map: &Network| {
            map.get(key)
                .or_else(|| map.get(&key.to_ascii_lowercase()))
                .filter(|v| !v.trim().is_empty())
                .cloned()
        };
        let value = if key == "NO_PROXY" {
            let mut list = Vec::<String>::new();
            for raw in [get(user), get(configured)].into_iter().flatten() {
                for entry in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    if !list.iter().any(|v| v.eq_ignore_ascii_case(entry)) {
                        list.push(entry.into());
                    }
                }
            }
            list.join(",")
        } else {
            let Some(value) = get(user).or_else(|| get(configured)) else {
                continue;
            };
            if go
                && key.ends_with("_PROXY")
                && value.trim_start().to_ascii_lowercase().starts_with("socks")
            {
                continue;
            }
            value
        };
        if !value.is_empty() {
            result.insert(key.into(), value);
        }
    }
    result
}
/// App-specific defaults are process settings. Do not persist proxy passwords.
pub fn configured_network() -> Network {
    NETWORK_KEYS
        .iter()
        .filter_map(|&k| {
            std::env::var(format!("IKORE_{k}"))
                .ok()
                .map(|v| (k.into(), v))
        })
        .collect()
}
pub fn inherited_network(configured: &Network, go: bool) -> Network {
    let user = NETWORK_KEYS
        .iter()
        .filter_map(|&k| {
            std::env::var(k)
                .or_else(|_| std::env::var(k.to_ascii_lowercase()))
                .ok()
                .map(|v| (k.into(), v))
        })
        .collect();
    network(&user, configured, go)
}
pub fn certificate_error(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "unable_to_get_issuer_cert",
        "unable_to_verify_leaf_signature",
        "self_signed_cert",
        "cert_has_expired",
        "depth_zero_self_signed_cert",
        "certificate verify failed",
        "certificate has expired",
        "unknown issuer",
        "invalid peer certificate",
        "x509: certificate",
        "self-signed certificate",
        "unable to get local issuer certificate",
        "err_tls_cert_altname_invalid",
    ]
    .iter()
    .any(|s| lower.contains(s))
}
pub const CERTIFICATE_MESSAGE: &str =
    "Network certificate rejected. Contact IT or configure NODE_EXTRA_CA_CERTS.";
pub fn build_environment(root: &Path) -> BTreeMap<OsString, OsString> {
    let mut vars: BTreeMap<_, _> = crate::terminals::SAFE_ENVIRONMENT
        .iter()
        .chain(["HOME", "CARGO_HOME", "RUSTUP_HOME", "USER", "LANG"].iter())
        .filter_map(|&k| std::env::var_os(k).map(|v| (OsString::from(k), v)))
        .collect();
    vars.insert(
        "CARGO_TARGET_DIR".into(),
        root.join("target").into_os_string(),
    );
    vars.insert("CARGO_INCREMENTAL".into(), "1".into());
    vars.insert("GIT_TERMINAL_PROMPT".into(), "0".into());
    vars
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proxy_precedence_and_union() {
        let user = Network::from([
            ("https_proxy".into(), "http://user".into()),
            ("NO_PROXY".into(), "localhost,example".into()),
        ]);
        let defaults = Network::from([
            ("HTTPS_PROXY".into(), "http://default".into()),
            ("HTTP_PROXY".into(), "http://http".into()),
            ("NO_PROXY".into(), "EXAMPLE, .org".into()),
        ]);
        let vars = network(&user, &defaults, false);
        assert_eq!(vars["HTTPS_PROXY"], "http://user");
        assert_eq!(vars["HTTP_PROXY"], "http://http");
        assert_eq!(vars["NO_PROXY"], "localhost,example,.org");
    }
    #[test]
    fn go_filters_socks() {
        for proxy in ["socks://host", "SOCKS4://host", "socks5://host"] {
            let user = Network::from([("HTTP_PROXY".into(), proxy.into())]);
            assert!(network(&user, &Network::new(), true).is_empty());
            assert_eq!(network(&user, &Network::new(), false)["HTTP_PROXY"], proxy);
        }
    }
    #[test]
    fn corporate_ca_passthrough() {
        let ca = Network::from([
            ("NODE_EXTRA_CA_CERTS".into(), "company.pem".into()),
            ("NODE_USE_SYSTEM_CA".into(), "1".into()),
        ]);
        assert_eq!(network(&ca, &Network::new(), false), ca);
    }
    #[test]
    fn build_environment_is_project_scoped() {
        let root = std::env::temp_dir();
        let vars = build_environment(&root);
        assert_eq!(
            vars[std::ffi::OsStr::new("CARGO_TARGET_DIR")],
            root.join("target")
        );
        assert!(!vars.contains_key(std::ffi::OsStr::new("RUSTFLAGS")));
        assert_eq!(vars, build_environment(&root));
    }
}

#[test]
fn certificate_is_not_retryable() {
    use crate::TerminalError;
    for cause in [
        "CERT_HAS_EXPIRED",
        "UNABLE_TO_GET_ISSUER_CERT_LOCALLY",
        "SELF_SIGNED_CERT_IN_CHAIN",
    ] {
        assert!(certificate_error(cause));
    }
    assert!(!certificate_error("network timeout"));
    assert_eq!(TerminalError::Certificate.code(), "cli_certificate");
    assert_eq!(TerminalError::Certificate.to_string(), CERTIFICATE_MESSAGE);
}
