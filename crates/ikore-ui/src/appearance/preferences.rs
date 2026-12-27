//! How the choice of a profile and a mode is kept in `runtime_settings`: one record, `ui.appearance`,
//! that names a profile of the catalogue. The theme of before the profiles, `ui.theme`, is only
//! read from here.

use serde::{Deserialize, Serialize};

use super::profiles::{Look, find};
use crate::theme::ThemeMode;

pub(crate) const KEY: &str = "ui.appearance";
pub(crate) const LEGACY_KEY: &str = "ui.theme";
const SCHEMA_VERSION: u32 = 1;
/// A record has about 100 bytes; more than this is something else.
const MAX_BYTES: usize = 4096;

/// Exactly these four fields: another one, or one of them twice, is not a record of this version.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    schema_version: u32,
    profile_id: String,
    profile_version: u32,
    mode: String,
}

/// Why a saved record cannot be used. It stays as it is until the person replaces it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unusable {
    /// Not a record: cut, too long, with a field missing, twice or unknown.
    Damaged,
    /// Written by a newer Ikore.
    Newer,
    /// The profile, or that version of it, is not in this build. The mode is still known.
    Gone(ThemeMode),
}

pub(crate) fn write(look: Look) -> String {
    serde_json::json!(Record {
        schema_version: SCHEMA_VERSION,
        profile_id: look.profile.id().into(),
        profile_version: look.profile.version,
        mode: look.mode.id().into(),
    })
    .to_string()
}

pub(crate) fn read(text: &str) -> Result<Look, Unusable> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Version {
        schema_version: u32,
    }

    if text.len() > MAX_BYTES {
        return Err(Unusable::Damaged);
    }
    let Version { schema_version } = serde_json::from_str(text).map_err(|_| Unusable::Damaged)?;
    if schema_version > SCHEMA_VERSION {
        return Err(Unusable::Newer);
    }
    let record: Record = serde_json::from_str(text).map_err(|_| Unusable::Damaged)?;
    let mode = match record.mode.as_str() {
        "dark" => ThemeMode::Dark,
        "light" => ThemeMode::Light,
        _ => return Err(Unusable::Damaged),
    };
    if schema_version != SCHEMA_VERSION {
        return Err(Unusable::Damaged);
    }
    find(&record.profile_id, record.profile_version)
        .map(|profile| Look { profile, mode })
        .ok_or(Unusable::Gone(mode))
}

/// The mode someone chose before the profiles.
pub(crate) fn legacy_mode(text: Option<&str>) -> Option<ThemeMode> {
    text.and_then(ThemeMode::from_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::profiles::PROFILES;

    #[test]
    fn every_choice_is_written_and_read_back() {
        for profile in &PROFILES {
            for mode in [ThemeMode::Dark, ThemeMode::Light] {
                let look = Look { profile, mode };
                assert_eq!(read(&write(look)), Ok(look));
            }
        }
        let kept: serde_json::Value =
            serde_json::from_str(&write(Look::standard(ThemeMode::Light))).unwrap();
        assert_eq!(
            kept,
            serde_json::json!({
                "schemaVersion": 1,
                "profileId": "ikore-default",
                "profileVersion": 1,
                "mode": "light",
            })
        );
    }

    #[test]
    fn what_is_not_a_record_of_this_version_is_refused() {
        let good = r#"{"schemaVersion":1,"profileId":"modern","profileVersion":1,"mode":"dark"}"#;
        assert!(read(good).is_ok());
        let long = format!("{good}{}", " ".repeat(MAX_BYTES));
        for damaged in [
            "",
            "dark",
            "null",
            "[]",
            "{}",
            &good[..good.len() - 1],
            &long,
            // A field missing, unknown, twice, of another type, and values nobody writes.
            r#"{"schemaVersion":1,"profileId":"modern","mode":"dark"}"#,
            r#"{"schemaVersion":1,"profileId":"modern","profileVersion":1,"mode":"dark","font":"x"}"#,
            r#"{"schemaVersion":1,"profileId":"modern","profileId":"compact","profileVersion":1,"mode":"dark"}"#,
            r#"{"schemaVersion":"1","profileId":"modern","profileVersion":1,"mode":"dark"}"#,
            r#"{"schemaVersion":1,"profileId":"modern","profileVersion":-1,"mode":"dark"}"#,
            r#"{"schemaVersion":1,"profileId":"modern","profileVersion":1,"mode":"system"}"#,
            r#"{"schemaVersion":1,"profileId":"modern","profileVersion":1,"mode":"DARK"}"#,
            r#"{"schemaVersion":0,"profileId":"modern","profileVersion":1,"mode":"dark"}"#,
        ] {
            assert_eq!(read(damaged), Err(Unusable::Damaged), "{damaged}");
        }
        assert_eq!(
            read(r#"{"schemaVersion":2,"profile":{"id":"modern"},"mode":"system"}"#),
            Err(Unusable::Newer)
        );
        // Another profile, a version to come, the look of the v4 and a path are not in the list.
        for (id, version) in [("neon", 1), ("modern", 2), ("v4", 1), ("../modern", 1)] {
            let text = format!(
                r#"{{"schemaVersion":1,"profileId":"{id}","profileVersion":{version},"mode":"light"}}"#
            );
            assert_eq!(read(&text), Err(Unusable::Gone(ThemeMode::Light)), "{id}");
        }
    }

    #[test]
    fn the_theme_of_before_is_read_as_it_was_written() {
        assert_eq!(legacy_mode(Some("light")), Some(ThemeMode::Light));
        assert_eq!(legacy_mode(Some("dark")), Some(ThemeMode::Dark));
        assert_eq!(legacy_mode(Some("blue")), None);
        assert_eq!(legacy_mode(None), None);
    }
}
