//! The ledger of a measurement with real models (BB1–BB3 and the Forge's measurements, F28-Q39,
//! F28-Q49): which cells of the plan ran, what each spent, and when the run must stop.
//!
//! The ledger is written after every cell, so an interrupted run resumes from it: a cell that was
//! running when the run stopped runs again once, a finished cell never runs again. Missing cells
//! can be restored only in a rehearsal. Measured runs must use `resume_frozen`. A quota error stops the whole run (an account is never
//! saturated to find a limit); a spent budget stops it before the next cell; an empty answer fails
//! only its cell. A ledger of another plan is refused, never merged.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Version of the ledger file.
pub const LEDGER_SCHEMA_VERSION: u32 = 1;

/// Why a cell failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    /// The provider reported the account's quota: the run stops.
    Quota,
    /// The model answered nothing usable: only the cell fails.
    EmptyOutput,
    /// The CLI could not start or fell: only the cell fails.
    CliDown,
    Other,
}

/// Where a cell of the plan stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "status")]
pub enum CellStatus {
    Pending,
    /// Started and not recorded: the run stopped in the middle.
    Running,
    Done {
        tokens: Option<u64>,
        duration_ms: u64,
        result: serde_json::Value,
    },
    Failed {
        kind: FailureKind,
        detail: String,
    },
}

/// One cell: a group (a model, a scenario), a repetition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cell {
    pub id: String,
    pub group: String,
    pub status: CellStatus,
    /// Times the cell was started; a cell interrupted twice is not tried a third time.
    pub attempts: u32,
}

/// The token limits the authorization granted (`F28-Q49`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Budget {
    pub total_tokens: u64,
    #[serde(default)]
    pub per_group_tokens: BTreeMap<String, u64>,
}

/// What the runner does next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    Run(String),
    /// The cell was running when the run stopped: it runs again, once.
    Repeat(String),
    Stop(String),
    Finished,
}

/// The ledger of one plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ledger {
    pub schema_version: u32,
    /// The digest of the plan the ledger belongs to.
    pub plan: String,
    pub budget: Budget,
    pub cells: Vec<Cell>,
    #[serde(default)]
    pub stopped: Option<String>,
}

impl Ledger {
    /// A new ledger for `cells` (`(id, group)`), all pending.
    pub fn new(plan: &str, budget: Budget, cells: &[(String, String)]) -> Self {
        Self {
            schema_version: LEDGER_SCHEMA_VERSION,
            plan: plan.to_owned(),
            budget,
            cells: cells
                .iter()
                .map(|(id, group)| Cell {
                    id: id.clone(),
                    group: group.clone(),
                    status: CellStatus::Pending,
                    attempts: 0,
                })
                .collect(),
            stopped: None,
        }
    }

    fn read(path: &Path, plan: &str) -> Result<Self, String> {
        let raw = std::fs::read_to_string(path)
            .map_err(|error| format!("The ledger cannot be read: {error}"))?;
        let ledger: Self = serde_json::from_str(&raw)
            .map_err(|error| format!("The ledger is not valid: {error}"))?;
        if ledger.schema_version != LEDGER_SCHEMA_VERSION {
            return Err(format!(
                "The ledger has version {}, not {LEDGER_SCHEMA_VERSION}.",
                ledger.schema_version
            ));
        }
        if ledger.plan != plan {
            return Err("The ledger belongs to another plan: start a new one.".into());
        }
        Ok(ledger)
    }

    /// A measured plan is fixed. A missing cell may have spent a reservation
    /// before its receipt was lost. Never recreate it as unspent work.
    pub fn resume_frozen(
        path: &Path,
        plan: &str,
        cells: &[(String, String)],
    ) -> Result<Self, String> {
        let ledger = Self::read(path, plan)?;
        if ledger.cells.len() != cells.len()
            || ledger
                .cells
                .iter()
                .zip(cells)
                .any(|(c, (id, group))| &c.id != id || &c.group != group)
        {
            return Err("Incomplete or reordered measurement ledger. Reconcile the reservations before resuming.".into());
        }
        Ok(ledger)
    }

    /// Rehearsals may replace missing work with pending cells.
    pub fn resume(path: &Path, plan: &str, cells: &[(String, String)]) -> Result<Self, String> {
        let mut ledger = Self::read(path, plan)?;
        for (id, group) in cells {
            if !ledger.cells.iter().any(|cell| &cell.id == id) {
                ledger.cells.push(Cell {
                    id: id.clone(),
                    group: group.clone(),
                    status: CellStatus::Pending,
                    attempts: 0,
                });
            }
        }
        Ok(ledger)
    }

    fn parent_dir(path: &Path) -> &Path {
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|error| error.to_string())?;
        use std::io::Write;
        let parent = Self::parent_dir(path);
        let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
        temporary
            .write_all(text.as_bytes())
            .and_then(|()| temporary.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        temporary
            .persist(path)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn spent(&self, group: Option<&str>) -> u64 {
        self.cells
            .iter()
            .filter(|cell| group.is_none_or(|group| cell.group == group))
            .filter_map(|cell| match &cell.status {
                CellStatus::Done { tokens, .. } => *tokens,
                _ => None,
            })
            .fold(0_u64, u64::saturating_add)
    }

    /// The next cell, or why the run stops.
    pub fn next_cell(&mut self) -> Next {
        if let Some(reason) = &self.stopped {
            return Next::Stop(reason.clone());
        }
        if self.spent(None) >= self.budget.total_tokens {
            let reason = "The token budget of the authorization is spent.".to_owned();
            self.stopped = Some(reason.clone());
            return Next::Stop(reason);
        }
        let interrupted = self
            .cells
            .iter()
            .position(|cell| cell.status == CellStatus::Running);
        if let Some(index) = interrupted {
            let cell = &mut self.cells[index];
            if cell.attempts >= 2 {
                cell.status = CellStatus::Failed {
                    kind: FailureKind::Other,
                    detail: "Interrupted twice: not tried a third time.".into(),
                };
            } else {
                cell.attempts += 1;
                return Next::Repeat(cell.id.clone());
            }
        }
        let budget = self.budget.clone();
        let spent: BTreeMap<String, u64> = self
            .cells
            .iter()
            .map(|cell| (cell.group.clone(), self.spent(Some(&cell.group))))
            .collect();
        let candidate = self.cells.iter().position(|cell| {
            cell.status == CellStatus::Pending
                && budget
                    .per_group_tokens
                    .get(&cell.group)
                    .is_none_or(|limit| spent.get(&cell.group).copied().unwrap_or(0) < *limit)
        });
        let pending = self
            .cells
            .iter()
            .any(|cell| cell.status == CellStatus::Pending);
        match candidate {
            Some(index) => {
                let cell = &mut self.cells[index];
                cell.status = CellStatus::Running;
                cell.attempts += 1;
                Next::Run(cell.id.clone())
            }
            None if pending => {
                let reason = "Every group with cells left spent its own budget.".to_owned();
                self.stopped = Some(reason.clone());
                Next::Stop(reason)
            }
            None => Next::Finished,
        }
    }

    /// Records a cell's outcome. A quota error stops the run.
    pub fn record(&mut self, id: &str, status: CellStatus) -> Result<(), String> {
        let cell = self
            .cells
            .iter_mut()
            .find(|cell| cell.id == id)
            .ok_or_else(|| format!("No cell `{id}` in the plan."))?;
        if let CellStatus::Failed {
            kind: FailureKind::Quota,
            detail,
        } = &status
        {
            self.stopped = Some(format!("The provider reported the quota: {detail}"));
        }
        // An empty answer is a failed cell, never a result.
        let status = match status {
            CellStatus::Done { result, .. } if result.is_null() => CellStatus::Failed {
                kind: FailureKind::EmptyOutput,
                detail: "The cell produced no result.".into(),
            },
            other => other,
        };
        cell.status = status;
        Ok(())
    }

    /// The cells left to run, by group, to say what is missing when the run stops.
    pub fn missing(&self) -> BTreeMap<String, usize> {
        let mut missing = BTreeMap::new();
        for cell in &self.cells {
            if !matches!(cell.status, CellStatus::Done { .. }) {
                *missing.entry(cell.group.clone()).or_insert(0) += 1;
            }
        }
        missing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells() -> Vec<(String, String)> {
        vec![
            ("haiku-1".into(), "haiku".into()),
            ("haiku-2".into(), "haiku".into()),
            ("strong-1".into(), "strong".into()),
        ]
    }

    fn budget(total: u64) -> Budget {
        Budget {
            total_tokens: total,
            per_group_tokens: BTreeMap::new(),
        }
    }

    fn done(tokens: u64) -> CellStatus {
        CellStatus::Done {
            tokens: Some(tokens),
            duration_ms: 10,
            result: serde_json::json!({"ok": true}),
        }
    }

    #[test]
    fn cells_run_once_in_order_and_the_run_finishes() {
        let mut ledger = Ledger::new("plan-a", budget(1_000), &cells());
        for expected in ["haiku-1", "haiku-2", "strong-1"] {
            assert_eq!(ledger.next_cell(), Next::Run(expected.into()));
            ledger.record(expected, done(10)).unwrap();
        }
        assert_eq!(ledger.next_cell(), Next::Finished);
        assert!(ledger.missing().is_empty());
    }

    #[test]
    fn a_quota_error_stops_the_whole_run() {
        let mut ledger = Ledger::new("plan-a", budget(1_000), &cells());
        assert_eq!(ledger.next_cell(), Next::Run("haiku-1".into()));
        ledger
            .record(
                "haiku-1",
                CellStatus::Failed {
                    kind: FailureKind::Quota,
                    detail: "usage limit".into(),
                },
            )
            .unwrap();
        assert!(matches!(ledger.next_cell(), Next::Stop(reason) if reason.contains("quota")));
        assert_eq!(ledger.missing().get("haiku"), Some(&2));
    }

    #[test]
    fn an_empty_answer_fails_only_its_cell() {
        let mut ledger = Ledger::new("plan-a", budget(1_000), &cells());
        assert_eq!(ledger.next_cell(), Next::Run("haiku-1".into()));
        ledger
            .record(
                "haiku-1",
                CellStatus::Done {
                    tokens: Some(5),
                    duration_ms: 1,
                    result: serde_json::Value::Null,
                },
            )
            .unwrap();
        assert!(matches!(
            ledger.cells[0].status,
            CellStatus::Failed {
                kind: FailureKind::EmptyOutput,
                ..
            }
        ));
        assert_eq!(ledger.next_cell(), Next::Run("haiku-2".into()));
    }

    #[test]
    fn a_spent_budget_stops_before_the_next_cell_and_a_group_keeps_its_own() {
        let mut ledger = Ledger::new("plan-a", budget(100), &cells());
        assert_eq!(ledger.next_cell(), Next::Run("haiku-1".into()));
        ledger.record("haiku-1", done(100)).unwrap();
        assert!(matches!(ledger.next_cell(), Next::Stop(reason) if reason.contains("budget")));
        let mut grouped = Ledger::new(
            "plan-a",
            Budget {
                total_tokens: 1_000,
                per_group_tokens: [("haiku".to_owned(), 50)].into(),
            },
            &cells(),
        );
        assert_eq!(grouped.next_cell(), Next::Run("haiku-1".into()));
        grouped.record("haiku-1", done(60)).unwrap();
        assert_eq!(
            grouped.next_cell(),
            Next::Run("strong-1".into()),
            "haiku spent its own"
        );
    }

    #[test]
    fn an_interrupted_run_repeats_its_cell_once_and_adds_a_missing_cell() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ledger.json");
        let mut ledger = Ledger::new("plan-a", budget(1_000), &cells()[..2]);
        assert_eq!(ledger.next_cell(), Next::Run("haiku-1".into()));
        ledger.record("haiku-1", done(10)).unwrap();
        assert_eq!(ledger.next_cell(), Next::Run("haiku-2".into()));
        ledger.save(&path).unwrap();
        // The run stops while haiku-2 runs; the plan gained strong-1 meanwhile.
        let mut resumed = Ledger::resume(&path, "plan-a", &cells()).unwrap();
        assert_eq!(resumed.cells.len(), 3, "the missing cell is added");
        assert_eq!(resumed.next_cell(), Next::Repeat("haiku-2".into()));
        resumed.save(&path).unwrap();
        // Interrupted again: not a third time.
        let mut again = Ledger::resume(&path, "plan-a", &cells()).unwrap();
        assert_eq!(again.next_cell(), Next::Run("strong-1".into()));
        assert!(matches!(again.cells[1].status, CellStatus::Failed { .. }));
    }
    #[test]
    fn q49_saving_a_receipt_preserves_adjacent_journals() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ledger.json");
        let neighbor = dir.path().join("ledger.tmp");
        std::fs::write(&neighbor, b"reserved by another run").unwrap();
        Ledger::new("plan-a", budget(5), &cells())
            .save(&path)
            .unwrap();
        assert_eq!(
            std::fs::read(&neighbor).unwrap(),
            b"reserved by another run"
        );
        assert_eq!(Ledger::parent_dir(Path::new("ledger.json")), Path::new("."));
        assert_eq!(
            Ledger::parent_dir(Path::new("sub/ledger.json")),
            Path::new("sub")
        );
    }

    #[test]
    fn q49_an_overflowing_total_cannot_reopen_spending() {
        let mut ledger = Ledger::new("plan", budget(u64::MAX), &cells());
        ledger.cells[0].status = done(u64::MAX - 1);
        ledger.cells[1].status = done(2);
        assert!(matches!(ledger.next_cell(), Next::Stop(_)));
    }

    #[test]
    fn a_ledger_of_another_plan_or_unreadable_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ledger.json");
        Ledger::new("plan-a", budget(1), &cells())
            .save(&path)
            .unwrap();
        assert!(Ledger::resume(&path, "plan-b", &cells()).is_err());
        std::fs::write(&path, "{ not json").unwrap();
        assert!(Ledger::resume(&path, "plan-a", &cells()).is_err());
    }
}
