//! Filename exclusions shared by repository context and Sky Coordinates.

pub const SENSITIVE_DIRECTORY_NAMES: &[&str] = &[".git", ".ssh", ".aws"];

pub fn is_sensitive_directory_name(name: &str) -> bool {
    SENSITIVE_DIRECTORY_NAMES
        .iter()
        .any(|directory| name.eq_ignore_ascii_case(directory))
}

pub fn is_sensitive_file_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(
        name.as_str(),
        ".npmrc"
            | ".pypirc"
            | ".netrc"
            | "credentials"
            | "id_rsa"
            | "id_dsa"
            | "id_ecdsa"
            | "id_ed25519"
    ) || [".env", "credentials.", "secrets."]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        || ["service-account", "private-key"]
            .iter()
            .any(|fragment| name.contains(fragment))
        || [".pem", ".key", ".p12", ".pfx", ".crt", ".cer"]
            .iter()
            .any(|suffix| name.ends_with(suffix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_file_catalog_preserves_repository_and_coordinate_exclusions() {
        for name in [
            ".env",
            ".env.example",
            "credentials",
            "credentials.toml",
            "secrets.txt",
            ".npmrc",
            ".pypirc",
            ".netrc",
            "id_rsa",
            "id_dsa",
            "id_ecdsa",
            "id_ed25519",
            "cloud-service-account.json",
            "backup-private-key.txt",
            "cert.pem",
            "cert.key",
            "cert.p12",
            "cert.pfx",
            "cert.crt",
            "cert.cer",
        ] {
            assert!(is_sensitive_file_name(name), "{name}");
            assert!(is_sensitive_file_name(&name.to_ascii_uppercase()), "{name}");
        }
        for name in ["env.rs", "credentials_backup.rs", "secrets", "cert.pem.rs"] {
            assert!(!is_sensitive_file_name(name), "{name}");
        }
    }

    #[test]
    fn shared_directory_catalog_uses_exact_case_insensitive_names() {
        for name in [".GiT", ".Ssh", ".aWs"] {
            assert!(is_sensitive_directory_name(name), "{name}");
        }
        for name in ["aws", ".gitignore", ".ssh-backup", "observatory", "target"] {
            assert!(!is_sensitive_directory_name(name), "{name}");
        }
    }
}
