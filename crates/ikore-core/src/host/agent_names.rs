//! Fixed agent identities, random two-word English naming, rename history,
//! cross-pipeline collision detection, and FTS-independent historical name search
//! (`I43`, `N123`, `N131`, `N138`, `F28-Q33`).
//!
//! Reuses `AgentId`, `AgentLabel`, `AgentRenameV1`, and `AgentLabelHistoryV1`
//! directly from `ikore-contracts::identity`.

use std::collections::{BTreeMap, HashMap};

use ikore_contracts::AgentRole;
use ikore_contracts::identity::{AgentId, AgentLabel, AgentLabelHistoryV1, AgentRenameV1};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::timeline::{
    TimelineEventInput, TimelineEventKind, TimelineEventRecord, TimelineTokenUsage,
    append_host_event_in_tx, list_timeline_events_for_agent_ids,
};
use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};

/// Curated, non-offensive English adjectives for random agent names (`N123`, `I43`).
pub const AGENT_NAME_ADJECTIVES: &[&str] = &[
    "Amber", "Arctic", "Astral", "Autumn", "Azure", "Boreal", "Bright", "Brisk", "Calm", "Cedar",
    "Cinder", "Clear", "Cobalt", "Copper", "Coral", "Cosmic", "Crisp", "Dawn", "Distant", "Drift",
    "Dusk", "Emerald", "Evening", "Faint", "Fern", "Flint", "Frost", "Gentle", "Gilded", "Glacier",
    "Golden", "Granite", "Harbor", "Hazy", "Indigo", "Iron", "Ivory", "Jade", "Keen", "Linen",
    "Lunar", "Maple", "Meadow", "Misty", "Morning", "Mossy", "Nimble", "Noble", "Northern",
    "Ochre", "Olive", "Opal", "Pacific", "Pebble", "Pine", "Quiet", "River", "Saffron", "Silver",
    "Solar", "Steady", "Still", "Stone", "Swift",
];

/// Curated, non-offensive English nouns for random agent names (`N123`, `I43`).
pub const AGENT_NAME_NOUNS: &[&str] = &[
    "Anchor", "Anvil", "Atlas", "Beacon", "Behavior", "Birch", "Bridge", "Brook", "Canopy",
    "Canyon", "Cedar", "Chart", "Chisel", "Circuit", "Cliff", "Cloud", "Compass", "Current",
    "Delta", "Dune", "Echo", "Falcon", "Field", "Fjord", "Forge", "Gale", "Garden", "Grove",
    "Harbor", "Hearth", "Horizon", "Island", "Keel", "Keystone", "Lantern", "Lark", "Ledger",
    "Loom", "Meadow", "Meridian", "Mirror", "Nebula", "Orbit", "Orchard", "Osprey", "Path", "Peak",
    "Pebble", "Pillar", "Prism", "Pulse", "Quarry", "Reed", "Ridge", "Sail", "Signal", "Spire",
    "Spring", "Summit", "Tide", "Timber", "Trail", "Vale", "Vector",
];

/// Injectable randomness source for deterministic testing of two-word name generation (`I43`).
pub trait NameRng {
    fn next_u64(&mut self) -> u64;
}

/// Deterministic `SplitMix64` generator for reproducible tests (no wall clock, no OS entropy).
#[derive(Debug, Clone)]
pub struct DeterministicNameRng {
    state: u64,
}

impl DeterministicNameRng {
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }
}

impl NameRng for DeterministicNameRng {
    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// Production RNG seeded from random `UUIDv4` entropy.
#[derive(Debug, Default)]
pub struct SystemNameRng {
    inner: Option<DeterministicNameRng>,
}

impl NameRng for SystemNameRng {
    fn next_u64(&mut self) -> u64 {
        let rng = self.inner.get_or_insert_with(|| {
            let bytes = Uuid::new_v4().into_bytes();
            let seed = u64::from_le_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ]);
            DeterministicNameRng::new(seed)
        });
        rng.next_u64()
    }
}

/// Generates a validated two-word English random agent name (e.g. `"Cosmic Behavior"`).
#[must_use]
pub fn generate_agent_name(rng: &mut dyn NameRng) -> AgentLabel {
    let adj_idx = (rng.next_u64() as usize) % AGENT_NAME_ADJECTIVES.len();
    let noun_idx = (rng.next_u64() as usize) % AGENT_NAME_NOUNS.len();
    let label = format!(
        "{} {}",
        AGENT_NAME_ADJECTIVES[adj_idx], AGENT_NAME_NOUNS[noun_idx]
    );
    AgentLabel::try_new(label).expect("curated two-word agent name is always a valid AgentLabel")
}

/// Fixed `AgentId` for a built-in default pipeline role (`F28-Q33`).
///
/// Built-in default pipeline stages are fixed roles rather than named user-created agents;
/// assigning them stable `default-*` `AgentId` values keeps every unified timeline event
/// keyed by a valid contract `AgentId`.
#[must_use]
pub fn default_stage_agent_id(role: AgentRole) -> AgentId {
    let raw = match role {
        AgentRole::IntakeRouter => "default-intake",
        AgentRole::TaskSpecifier => "default-specification",
        AgentRole::ContractAgent => "default-contract",
        AgentRole::BackendAgent => "default-code",
        AgentRole::TestAgent => "default-test",
        AgentRole::Integrator => "default-integrator",
        AgentRole::LearningAgent => "default-learning",
        AgentRole::FeatureAgent => "default-feature",
        AgentRole::Visualizer => "default-visualizer",
        AgentRole::NotesScribe => "default-notes-scribe",
        AgentRole::DocumentationReconciler => "default-docs-reconciler",
    };
    AgentId::try_new(raw).expect("built-in stage AgentId is always valid")
}

/// Stable English display label for a built-in default pipeline stage (`F28-Q33`).
#[must_use]
pub const fn default_stage_label(role: AgentRole) -> &'static str {
    match role {
        AgentRole::IntakeRouter => "Intake",
        AgentRole::TaskSpecifier => "Specification",
        AgentRole::ContractAgent => "Contract",
        AgentRole::BackendAgent => "Code",
        AgentRole::TestAgent => "Test",
        AgentRole::Integrator => "Integrator",
        AgentRole::LearningAgent => "Learning",
        AgentRole::FeatureAgent => "Feature Agent",
        AgentRole::Visualizer => "Visualizer",
        AgentRole::NotesScribe => "Notes Scribe",
        AgentRole::DocumentationReconciler => "Documentation Reconciler",
    }
}

/// Normalizes an arbitrary runtime identifier (e.g. a legacy slot id containing `:`) into a
/// valid contract [`AgentId`] (`[A-Za-z0-9_.-]`, 1..=64 ASCII bytes).
#[must_use]
pub fn coerce_agent_id(raw: &str) -> AgentId {
    if let Ok(valid) = AgentId::try_new(raw) {
        return valid;
    }
    let mut cleaned = String::with_capacity(raw.len().min(64));
    for byte in raw.bytes() {
        if cleaned.len() >= 64 {
            break;
        }
        if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-') {
            cleaned.push(byte as char);
        } else {
            cleaned.push('-');
        }
    }
    let trimmed = cleaned.trim_matches('-');
    if !trimmed.is_empty()
        && let Ok(valid) = AgentId::try_new(trimmed)
    {
        return valid;
    }
    AgentId::try_new("agent-unknown").expect("fallback AgentId is valid")
}

/// Formats an agent's historical display label in English (`I43`, `N138`).
///
/// Returns `current` unchanged when `current == recorded_at_event`, or
/// `"<current> (was: <recorded_at_event>)"` (e.g. `"Cloud (was: Cosmic Behavior)"`)
/// when the agent has been renamed since that event occurred.
#[must_use]
pub fn format_agent_display_label(current: &str, recorded_at_event: &str) -> String {
    if current == recorded_at_event {
        current.to_owned()
    } else {
        format!("{current} (was: {recorded_at_event})")
    }
}

/// Persisted fixed identity record for an agent (`N123`, `N138`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentIdentityRecord {
    pub agent_id: AgentId,
    pub project_id: String,
    pub pipeline_id: String,
    pub current_label: AgentLabel,
    pub created_at: String,
    pub updated_at: String,
}

/// Outcome of renaming an agent (`N138`, `I43`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRenameOutcome {
    pub identity: AgentIdentityRecord,
    pub rename: AgentRenameV1,
    pub timeline_event_id: i64,
}

/// Severity of a name-collision notice (`N131`: amber warning).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollisionSeverity {
    Amber,
}

/// One agent participating in a cross-pipeline name collision (`N131`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NameCollisionMember {
    pub agent_id: AgentId,
    pub pipeline_id: String,
    pub current_label: AgentLabel,
}

/// Computed amber warning when agents across distinct pipelines share a display name (`N131`, `I43`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NameCollisionWarning {
    pub code: &'static str,
    pub severity: CollisionSeverity,
    pub shared_label: String,
    pub members: Vec<NameCollisionMember>,
    pub message: String,
}

pub(crate) fn resolve_current_label_in_tx(tx: &Connection, agent_id: &str) -> Option<String> {
    tx.query_row(
        "SELECT current_label FROM agent_identities WHERE agent_id = ?1",
        [agent_id],
        |row| row.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

impl PersistenceService {
    /// Registers a fixed [`AgentId`] with its initial [`AgentLabel`] (`N123`, `N138`).
    pub fn register_agent_identity(
        &self,
        project_id: &str,
        pipeline_id: &str,
        agent_id: &AgentId,
        initial_label: &AgentLabel,
    ) -> Result<AgentIdentityRecord, Error> {
        if project_id.trim().is_empty() || pipeline_id.trim().is_empty() {
            return Err(Error::Validation(
                "Project and pipeline identifiers are required for an agent identity.".into(),
            ));
        }
        let now = self.clock.now().to_rfc3339();
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO agent_identities(agent_id, project_id, pipeline_id, current_label, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params![
                agent_id.as_str(),
                project_id,
                pipeline_id,
                initial_label.as_str(),
                now
            ],
        )?;
        tx.commit()?;
        Ok(AgentIdentityRecord {
            agent_id: agent_id.clone(),
            project_id: project_id.to_owned(),
            pipeline_id: pipeline_id.to_owned(),
            current_label: initial_label.clone(),
            created_at: now.clone(),
            updated_at: now,
        })
    }

    /// Creates a new fixed [`AgentId`] with a randomly suggested two-word English name (`I43`).
    pub fn create_named_agent_identity(
        &self,
        project_id: &str,
        pipeline_id: &str,
        rng: &mut dyn NameRng,
    ) -> Result<AgentIdentityRecord, Error> {
        let label = generate_agent_name(rng);
        let id_suffix = Uuid::new_v4().simple().to_string();
        let agent_id = AgentId::try_new(format!("agent-{}", &id_suffix[..16]))
            .map_err(|err| Error::Validation(err.message))?;
        self.register_agent_identity(project_id, pipeline_id, &agent_id, &label)
    }

    /// Fetches one persisted agent identity by its fixed [`AgentId`].
    pub fn get_agent_identity(
        &self,
        agent_id: &AgentId,
    ) -> Result<Option<AgentIdentityRecord>, Error> {
        let db = self.connection()?;
        let row = db
            .query_row(
                "SELECT agent_id, project_id, pipeline_id, current_label, created_at, updated_at
                 FROM agent_identities WHERE agent_id = ?1",
                [agent_id.as_str()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                    ))
                },
            )
            .optional()?;
        row.map(
            |(raw_id, project_id, pipeline_id, raw_label, created_at, updated_at)| {
                let agent_id =
                    AgentId::try_new(raw_id).map_err(|err| Error::Validation(err.message))?;
                let current_label =
                    AgentLabel::try_new(raw_label).map_err(|err| Error::Validation(err.message))?;
                Ok(AgentIdentityRecord {
                    agent_id,
                    project_id,
                    pipeline_id,
                    current_label,
                    created_at,
                    updated_at,
                })
            },
        )
        .transpose()
    }

    /// Renames an agent while preserving its fixed [`AgentId`], appending an [`AgentRenameV1`]
    /// entry to `agent_label_history` and emitting a `TimelineEventKind::AgentRenamed` event
    /// in the same transaction (`I43`, `N138`).
    pub fn rename_agent(
        &self,
        agent_id: &AgentId,
        new_label: &AgentLabel,
        execution_id: Option<&str>,
        run_id: Option<&str>,
    ) -> Result<AgentRenameOutcome, Error> {
        let now_dt = self.clock.now();
        let now_iso = now_dt.to_rfc3339();
        let now_unix_ms = now_dt.timestamp_millis();

        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let existing = tx
            .query_row(
                "SELECT project_id, pipeline_id, current_label, created_at
                 FROM agent_identities WHERE agent_id = ?1",
                [agent_id.as_str()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| Error::Validation(format!("Unknown agent identity `{agent_id}`.")))?;

        let (project_id, pipeline_id, prev_raw, created_at) = existing;
        let previous_label =
            AgentLabel::try_new(prev_raw).map_err(|err| Error::Validation(err.message))?;
        if &previous_label == new_label {
            return Err(Error::Validation(
                "New agent label must differ from the current label.".into(),
            ));
        }

        // Ensure rename timestamp stays non-decreasing relative to previous renames (`N138`).
        let last_ts: Option<i64> = tx
            .query_row(
                "SELECT MAX(renamed_at_unix_ms) FROM agent_label_history WHERE agent_id = ?1",
                [agent_id.as_str()],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        let renamed_at_unix_ms = last_ts.map_or(now_unix_ms, |prev| now_unix_ms.max(prev));

        tx.execute(
            "INSERT INTO agent_label_history(agent_id, previous_label, new_label, renamed_at_unix_ms, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                agent_id.as_str(),
                previous_label.as_str(),
                new_label.as_str(),
                renamed_at_unix_ms,
                now_iso
            ],
        )?;
        tx.execute(
            "UPDATE agent_identities SET current_label = ?1, updated_at = ?2 WHERE agent_id = ?3",
            params![new_label.as_str(), now_iso, agent_id.as_str()],
        )?;

        let rename = AgentRenameV1 {
            agent_id: agent_id.clone(),
            previous_label: previous_label.clone(),
            new_label: new_label.clone(),
            renamed_at_unix_ms,
        };

        let event_execution_id = execution_id
            .filter(|id| !id.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("agent-lifecycle:{}", agent_id.as_str()));
        let event_run_id = run_id
            .filter(|id| !id.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("agent-rename:{}", agent_id.as_str()));

        let timeline_event_id = append_host_event_in_tx(
            &tx,
            &TimelineEventInput {
                execution_id: event_execution_id,
                run_id: event_run_id,
                project_id: project_id.clone(),
                agent_id: agent_id.clone(),
                agent_label_at_event: Some(new_label.as_str().to_owned()),
                sequence: 0,
                kind: TimelineEventKind::AgentRenamed,
                occurred_at: now_iso.clone(),
                tokens: TimelineTokenUsage::default(),
                summary: format!(
                    "Renamed agent {} (was: {})",
                    new_label.as_str(),
                    previous_label.as_str()
                ),
                payload: serde_json::to_value(&rename)
                    .map_err(|err| Error::Validation(err.to_string()))?,
                identifiers: vec![
                    agent_id.as_str().to_owned(),
                    previous_label.as_str().to_owned(),
                    new_label.as_str().to_owned(),
                ],
            },
        )?;

        tx.commit()?;

        Ok(AgentRenameOutcome {
            identity: AgentIdentityRecord {
                agent_id: agent_id.clone(),
                project_id,
                pipeline_id,
                current_label: new_label.clone(),
                created_at,
                updated_at: now_iso,
            },
            rename,
            timeline_event_id,
        })
    }

    /// Reconstructs the validated [`AgentLabelHistoryV1`] contract for an agent (`N138`).
    pub fn agent_label_history(
        &self,
        agent_id: &AgentId,
    ) -> Result<Option<AgentLabelHistoryV1>, Error> {
        let db = self.connection()?;
        let current_raw: Option<String> = db
            .query_row(
                "SELECT current_label FROM agent_identities WHERE agent_id = ?1",
                [agent_id.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(current_raw) = current_raw else {
            return Ok(None);
        };
        let current =
            AgentLabel::try_new(current_raw).map_err(|err| Error::Validation(err.message))?;

        let mut stmt = db.prepare(
            "SELECT previous_label, new_label, renamed_at_unix_ms
             FROM agent_label_history
             WHERE agent_id = ?1
             ORDER BY id ASC",
        )?;
        let mut renames = Vec::new();
        for row in stmt.query_map([agent_id.as_str()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })? {
            let (prev_raw, new_raw, renamed_at_unix_ms) = row?;
            renames.push(AgentRenameV1 {
                agent_id: agent_id.clone(),
                previous_label: AgentLabel::try_new(prev_raw)
                    .map_err(|err| Error::Validation(err.message))?,
                new_label: AgentLabel::try_new(new_raw)
                    .map_err(|err| Error::Validation(err.message))?,
                renamed_at_unix_ms,
            });
        }
        let history = AgentLabelHistoryV1 {
            agent_id: agent_id.clone(),
            current,
            renames,
        };
        let violations = history.validate("agent_label_history");
        if let Some(first) = violations.first() {
            return Err(Error::Validation(first.message.clone()));
        }
        Ok(Some(history))
    }

    /// Detects amber [`NameCollisionWarning`] notices whenever agents in distinct pipelines
    /// within a project share the same display label (case-insensitive) (`N131`, `I43`).
    pub fn detect_agent_name_collisions(
        &self,
        project_id: &str,
    ) -> Result<Vec<NameCollisionWarning>, Error> {
        let db = self.connection()?;
        let mut stmt = db.prepare(
            "SELECT agent_id, pipeline_id, current_label
             FROM agent_identities
             WHERE project_id = ?1
             ORDER BY pipeline_id ASC, agent_id ASC",
        )?;
        let mut by_key: BTreeMap<String, Vec<NameCollisionMember>> = BTreeMap::new();
        for row in stmt.query_map([project_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })? {
            let (raw_id, pipeline_id, raw_label) = row?;
            let agent_id =
                AgentId::try_new(raw_id).map_err(|err| Error::Validation(err.message))?;
            let current_label =
                AgentLabel::try_new(raw_label).map_err(|err| Error::Validation(err.message))?;
            let key = current_label.as_str().trim().to_lowercase();
            by_key.entry(key).or_default().push(NameCollisionMember {
                agent_id,
                pipeline_id,
                current_label,
            });
        }

        let mut warnings = Vec::new();
        for members in by_key.into_values() {
            let distinct_pipelines: std::collections::BTreeSet<&str> = members
                .iter()
                .map(|member| member.pipeline_id.as_str())
                .collect();
            if distinct_pipelines.len() > 1 {
                let shared_label = members[0].current_label.as_str().to_owned();
                let pipelines = distinct_pipelines
                    .into_iter()
                    .collect::<Vec<_>>()
                    .join(", ");
                warnings.push(NameCollisionWarning {
                    code: "NameCollision",
                    severity: CollisionSeverity::Amber,
                    message: format!(
                        "Agent name \"{shared_label}\" is used in multiple pipelines ({pipelines})."
                    ),
                    shared_label,
                    members,
                });
            }
        }
        Ok(warnings)
    }

    /// Resolves all fixed [`AgentId`]s in `project_id` whose current OR historical labels match
    /// `query_label` via [`AgentLabelHistoryV1::matches`] — independent of FTS5 (`I43`, `N138`).
    pub fn find_agent_ids_by_label(
        &self,
        project_id: &str,
        query_label: &str,
    ) -> Result<Vec<AgentId>, Error> {
        if query_label.trim().is_empty() {
            return Ok(Vec::new());
        }
        let db = self.connection()?;
        let mut stmt = db.prepare(
            "SELECT agent_id, current_label
             FROM agent_identities
             WHERE project_id = ?1
             ORDER BY agent_id ASC",
        )?;
        let mut candidates: Vec<(AgentId, AgentLabel)> = Vec::new();
        for row in stmt.query_map([project_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })? {
            let (raw_id, raw_label) = row?;
            candidates.push((
                AgentId::try_new(raw_id).map_err(|err| Error::Validation(err.message))?,
                AgentLabel::try_new(raw_label).map_err(|err| Error::Validation(err.message))?,
            ));
        }
        drop(stmt);

        let mut history_map: HashMap<String, Vec<AgentRenameV1>> = HashMap::new();
        let mut hstmt = db.prepare(
            "SELECT h.agent_id, h.previous_label, h.new_label, h.renamed_at_unix_ms
             FROM agent_label_history h
             JOIN agent_identities i ON i.agent_id = h.agent_id
             WHERE i.project_id = ?1
             ORDER BY h.id ASC",
        )?;
        for row in hstmt.query_map([project_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })? {
            let (raw_id, prev_raw, new_raw, ts) = row?;
            let agent_id =
                AgentId::try_new(raw_id.clone()).map_err(|err| Error::Validation(err.message))?;
            history_map.entry(raw_id).or_default().push(AgentRenameV1 {
                agent_id,
                previous_label: AgentLabel::try_new(prev_raw)
                    .map_err(|err| Error::Validation(err.message))?,
                new_label: AgentLabel::try_new(new_raw)
                    .map_err(|err| Error::Validation(err.message))?,
                renamed_at_unix_ms: ts,
            });
        }
        drop(hstmt);

        let mut matched = Vec::new();
        for (agent_id, current) in candidates {
            let renames = history_map.remove(agent_id.as_str()).unwrap_or_default();
            let history = AgentLabelHistoryV1 {
                agent_id: agent_id.clone(),
                current,
                renames,
            };
            if history.matches(query_label) {
                matched.push(agent_id);
            }
        }
        Ok(matched)
    }

    /// Searches unified timeline events by any current or previous agent name (`I43`, `N138`).
    ///
    /// Resolves fixed [`AgentId`]s through `agent_label_history` and filters
    /// `execution_timeline_events` directly by `agent_id` — does **not** depend on FTS5.
    pub fn search_timeline_events_by_agent_name(
        &self,
        project_id: &str,
        query_label: &str,
    ) -> Result<Vec<TimelineEventRecord>, Error> {
        let agent_ids = self.find_agent_ids_by_label(project_id, query_label)?;
        if agent_ids.is_empty() {
            return Ok(Vec::new());
        }
        let db = self.connection()?;
        list_timeline_events_for_agent_ids(&db, project_id, &agent_ids)
    }
}
