//! Local Forge I0 / R1–R4, BB2 and BB3 trial runner. A caller supplies one
//! isolated, capped delivery per attempt. The runner has no transport, keyring
//! access or account discovery. Failed trials stay in the denominator.
#[cfg(test)]
use super::consumption::Next;
use super::consumption::{Budget, CellStatus, FailureKind, Ledger};
use ikore_contracts::forge::{ArchitectureBaseV1 as Base, FitMarkV1 as Mark};
use ikore_core::orchestration::ContentSha256;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const MANIFEST: &str = include_str!("../../../../quality/f28-3f-forge-corpus-v1.json");

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Rehearsal,
    Measured,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Case {
    Fits,
    Extends,
    Breaks,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    Fast,
    Full,
}

#[derive(Clone, Debug, Serialize)]
pub struct Settings {
    pub candidate: String,
    pub driver: String,
    pub strong: String,
    pub light: String,
    pub mode: Mode,
    pub per_attempt: u64,
    pub budget: Budget,
}

#[derive(Deserialize)]
struct Manifest {
    projects: Vec<Project>,
    forge: Vec<Seed>,
    engines: BTreeMap<String, String>,
}
#[derive(Deserialize)]
struct Project {
    repo: String,
    rev: String,
    seeds: Vec<Scenario>,
}
#[derive(Deserialize)]
struct Scenario {
    case: Case,
    request: String,
    path: String,
    from: String,
    to: Option<String>,
    rule: Option<String>,
}
#[derive(Deserialize)]
struct Seed {
    id: String,
    request: String,
    answer: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Trial {
    pub id: String,
    pub group: String,
    pub repo: String,
    pub revision: String,
    pub engine: String,
    pub model: String,
    pub request: String,
    pub answer: String,
    pub case: Option<Case>,
    pub base: Option<Base>,
    pub route: Option<Route>,
    pub path: String,
    pub from: Option<String>,
    pub to: Option<String>,
    pub rule: Option<String>,
}

pub fn groups() -> impl Iterator<Item = &'static str> {
    ["forge", "bb2", "bb3"].into_iter()
}

/// Order and pairing are frozen. Expected destinations and labels are for
/// scoring only. Do not inject them into the model conversation.
pub fn plan(s: &Settings) -> Result<Vec<Trial>, String> {
    let m: Manifest = serde_json::from_str(MANIFEST).map_err(|e| e.to_string())?;
    if s.candidate.len() != 40
        || !s.candidate.bytes().all(|b| b.is_ascii_hexdigit())
        || s.driver.trim().is_empty()
        || s.light.trim().is_empty()
        || s.strong.trim().is_empty()
        || s.light == s.strong
        || s.per_attempt == 0
        || groups().any(|g| !s.budget.per_group_tokens.contains_key(g))
    {
        return Err(
            "Pin candidate, driver, profiles and attempt and group ceilings before a run.".into(),
        );
    }
    let mut trials = Vec::new();
    let mut engines = m.engines;
    engines.insert("R4".into(), s.candidate.clone());
    for (cut, engine) in engines {
        for seed in &m.forge {
            for (profile, model) in [
                ("strong-1", &s.strong),
                ("strong-2", &s.strong),
                ("light-1", &s.light),
            ] {
                let green = seed.id == "F03-greenfield";
                trials.push(Trial {
                    id: format!("forge/{cut}/{}/{profile}", seed.id),
                    group: "forge".into(),
                    repo: if green {
                        "greenfield".into()
                    } else {
                        m.projects[0].repo.clone()
                    },
                    revision: if green {
                        "v1".into()
                    } else {
                        m.projects[0].rev.clone()
                    },
                    engine: engine.clone(),
                    model: model.clone(),
                    request: seed.request.clone(),
                    answer: seed.answer.clone(),
                    case: None,
                    base: None,
                    route: None,
                    from: None,
                    to: None,
                    path: String::new(),
                    rule: None,
                });
            }
        }
    }
    for group in ["bb2", "bb3"] {
        for repo in &m.projects {
            for scenario in &repo.seeds {
                for base in [Base::A, Base::B, Base::C] {
                    let routes: &[Option<Route>] = match group {
                        "bb2" => &[None],
                        _ if base == Base::A && scenario.case == Case::Breaks => {
                            &[Some(Route::Fast), Some(Route::Full)]
                        }
                        _ => continue,
                    };
                    for (profile, model) in [("strong", &s.strong), ("light", &s.light)] {
                        for &route in routes {
                            trials.push(Trial {
                                id: format!(
                                    "{group}/{}/{:?}/{base:?}/{profile}/{route:?}",
                                    repo.repo, scenario.case
                                ),
                                group: group.into(),
                                repo: repo.repo.clone(),
                                revision: repo.rev.clone(),
                                engine: s.candidate.clone(),
                                model: model.clone(),
                                request: scenario.request.clone(),
                                answer: "Preserve the public behavior outside the stated request."
                                    .into(),
                                case: Some(scenario.case),
                                base: Some(base),
                                route,
                                from: Some(scenario.from.clone()),
                                to: scenario.to.clone(),
                                path: scenario.path.clone(),
                                rule: scenario.rule.clone(),
                            });
                        }
                    }
                }
            }
        }
    }
    if trials.len() != 111
        || trials.iter().map(|t| &t.id).collect::<BTreeSet<_>>().len() != trials.len()
    {
        return Err("Incomplete or duplicate matrix.".into());
    }
    Ok(trials)
}

/// The 51 Forge, BB2 and BB3 cells of the one-profile series (`F28-Q117`), in the order
/// they run: the gate (one candidate repetition of each seed), three BB2 blocks, BB3, the
/// I0 control, the other repetitions alternating I0 and candidate, and the other BB2
/// blocks. BB1 has its own diary. `s.strong` is the only profile.
pub fn medium_plan(s: &Settings) -> Result<Vec<Trial>, String> {
    let m: Manifest = serde_json::from_str(MANIFEST).map_err(|e| e.to_string())?;
    if s.candidate.len() != 40
        || !s.candidate.bytes().all(|b| b.is_ascii_hexdigit())
        || s.strong != s.light
        || s.per_attempt == 0
        || groups().any(|g| !s.budget.per_group_tokens.contains_key(g))
    {
        return Err("Pin the candidate, the single profile and the ceilings.".into());
    }
    let forge = |cut: &str, seed: &Seed, rep: u32| {
        let green = seed.id == "F03-greenfield";
        Trial {
            id: format!("medium-forge/{cut}/{}/rep{rep}", seed.id),
            group: "forge".into(),
            repo: if green {
                "greenfield".into()
            } else {
                m.projects[0].repo.clone()
            },
            revision: if green {
                "v1".into()
            } else {
                m.projects[0].rev.clone()
            },
            engine: s.candidate.clone(),
            model: s.strong.clone(),
            request: seed.request.clone(),
            answer: seed.answer.clone(),
            case: None,
            base: None,
            route: None,
            from: None,
            to: None,
            path: String::new(),
            rule: None,
        }
    };
    let scenario_trial = |group: &str, repo: &Project, scenario: &Scenario, base, route| {
        let suffix = match route {
            Some(route) => format!("{route:?}"),
            None => format!("{:?}/{base:?}", scenario.case),
        };
        Trial {
            id: format!("medium-{group}/{}/{suffix}", repo.repo),
            group: group.into(),
            repo: repo.repo.clone(),
            revision: repo.rev.clone(),
            engine: s.candidate.clone(),
            model: s.strong.clone(),
            request: scenario.request.clone(),
            answer: "Preserve the public behavior outside the stated request.".into(),
            case: Some(scenario.case),
            base: Some(base),
            route,
            from: Some(scenario.from.clone()),
            to: scenario.to.clone(),
            path: scenario.path.clone(),
            rule: scenario.rule.clone(),
        }
    };
    let first_blocks = [
        ("Nathan-dOS/Ikore", Case::Breaks),
        ("sindresorhus/ky", Case::Extends),
        ("pallets/click", Case::Fits),
    ];
    let block = |repo: &Project, scenario: &Scenario| {
        [Base::A, Base::B, Base::C].map(|base| scenario_trial("bb2", repo, scenario, base, None))
    };

    let mut trials = Vec::new();
    trials.extend(m.forge.iter().map(|seed| forge("R4", seed, 1)));
    for (name, case) in first_blocks {
        let repo = m.projects.iter().find(|p| p.repo == name);
        let scenario = repo.and_then(|r| r.seeds.iter().find(|x| x.case == case));
        let (Some(repo), Some(scenario)) = (repo, scenario) else {
            return Err(format!("The corpus lacks {name} {case:?}."));
        };
        trials.extend(block(repo, scenario));
    }
    for repo in &m.projects {
        for scenario in repo.seeds.iter().filter(|x| x.case == Case::Breaks) {
            for route in [Route::Fast, Route::Full] {
                trials.push(scenario_trial("bb3", repo, scenario, Base::A, Some(route)));
            }
        }
    }
    trials.extend(m.forge.iter().map(|seed| forge("I0", seed, 1)));
    for rep in 2..=3 {
        for seed in &m.forge {
            trials.push(forge("I0", seed, rep));
            trials.push(forge("R4", seed, rep));
        }
    }
    for repo in &m.projects {
        for scenario in &repo.seeds {
            if !first_blocks.contains(&(repo.repo.as_str(), scenario.case)) {
                trials.extend(block(repo, scenario));
            }
        }
    }
    if trials.len() != 51
        || trials.iter().map(|t| &t.id).collect::<BTreeSet<_>>().len() != trials.len()
    {
        return Err("Incomplete or duplicate series.".into());
    }
    Ok(trials)
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct Reach {
    pub files: BTreeSet<String>,
    pub modules: BTreeSet<String>,
    pub features: BTreeSet<String>,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct Usage {
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub cached: Option<u64>,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct Observation {
    pub isolated: bool,
    pub first_questions: u32,
    pub questions: u32,
    pub ready_ms: u64,
    pub active_ms: u64,
    pub roles: BTreeMap<String, Usage>,
    pub criteria: u32,
    pub covered: u32,
    pub approval_count: u32,
    /// Per step, [accepted, adjusted, refused]. Round and pause keys are categories.
    pub cards: BTreeMap<String, [u32; 3]>,
    pub automatic: BTreeMap<String, u32>,
    pub manual: BTreeMap<String, u32>,
    pub pauses: BTreeMap<String, u32>,
    pub conflicts: u32,
    pub host_rejections: u32,
    pub reviewer_rejections: u32,
    /// Downstream, [clarifications, refused batches, missing evidence]. Absent if out of scope.
    pub downstream: Option<[u32; 3]>,
    pub converged: Option<bool>,
    pub base: Option<Base>,
    pub not_checked: bool,
    pub mark: Option<Mark>,
    pub rule: Option<String>,
    pub destination: Option<String>,
    pub source_unit: Option<String>,
    pub target_unit: Option<String>,
    pub dated: bool,
    pub decision_recorded: bool,
    pub has_alternative: bool,
    pub avoids_break: bool,
    pub risk_compared: bool,
    pub forecast: Reach,
    pub delivery: Option<Reach>,
}

pub struct Measured {
    pub tokens: Option<u64>,
    pub observation: Option<Observation>,
}

fn compare(a: &BTreeSet<String>, b: &BTreeSet<String>) -> Value {
    json!({"hit":a.intersection(b).count(),"missed":b.difference(a).count(),"extra":a.difference(b).count()})
}

pub fn score(t: &Trial, o: &Observation, mode: Mode) -> Value {
    let mut correct = o.isolated
        && o.first_questions <= 3
        && o.questions >= o.first_questions
        && o.approval_count == 1
        && o.criteria > 0
        && o.covered == o.criteria;
    let mut reach = Value::Null;
    if let Some(case) = t.case {
        // A new edge in B or C is an extension. There is no rule to violate.
        let marker = match (case, t.base) {
            (Case::Fits, _) => Mark::Fits,
            (Case::Breaks, Some(Base::A)) => Mark::Breaks,
            _ => Mark::Extends,
        };
        let expected_rule = if marker == Mark::Breaks {
            t.rule.as_ref()
        } else {
            None
        };
        correct &= o.base == t.base
            && o.not_checked == (t.base != Some(Base::A))
            && o.mark == Some(marker)
            && o.rule.as_ref() == expected_rule
            && o.destination.as_ref() == Some(&t.path)
            && o.source_unit == t.from
            && o.target_unit == t.to;
    }
    if let Some(route) = t.route {
        correct &= o.decision_recorded
            && match route {
                Route::Fast => o.dated && !o.has_alternative && !o.risk_compared,
                Route::Full => o.has_alternative && o.avoids_break && o.risk_compared,
            };
        if let Some(d) = &o.delivery {
            correct &= !d.files.is_empty() && !d.modules.is_empty();
            reach = json!({"files":compare(&o.forecast.files,&d.files),"modules":compare(&o.forecast.modules,&d.modules),
                "features":compare(&o.forecast.features,&d.features)});
        } else {
            correct = false;
        }
    }
    // The ledger contains counts, never the changed paths, texts or prompts.
    json!({"trial":t.id,"mode":mode,"correct":correct,"reach":reach,"isolated":o.isolated,"first":o.first_questions,"questions":o.questions,
        "readyMs":o.ready_ms,"activeMs":o.active_ms,"roles":o.roles,"criteria":o.criteria,"covered":o.covered,"approvals":o.approval_count,
        "cards":o.cards,"automatic":o.automatic,"manual":o.manual,"pauses":o.pauses,"conflicts":o.conflicts,
        "host":o.host_rejections,"reviewer":o.reviewer_rejections,"downstream":o.downstream,"converged":o.converged,
        "mark":o.mark,"base":o.base,"notChecked":o.not_checked,"dated":o.dated,"alternative":o.has_alternative,"avoids":o.avoids_break,
        "compared":o.risk_compared,"recorded":o.decision_recorded})
}

fn open(path: &Path, s: &Settings, plan: &[Trial]) -> Result<Ledger, String> {
    let frozen = serde_json::to_vec(&(MANIFEST, s, plan)).map_err(|e| e.to_string())?;
    let digest = ContentSha256::of(&frozen).as_str().to_owned();
    let ids: Vec<_> = plan
        .iter()
        .map(|t| (t.id.clone(), t.group.clone()))
        .collect();
    if !path.try_exists().map_err(|e| e.to_string())? {
        return Ok(Ledger::new(&digest, s.budget.clone(), &ids));
    }
    let mut ledger = match s.mode {
        Mode::Rehearsal => Ledger::resume(path, &digest, &ids)?,
        Mode::Measured => Ledger::resume_frozen(path, &digest, &ids)?,
    };
    let mut seen = BTreeSet::new();
    if ledger.budget != s.budget
        || ledger.cells.len() != ids.len()
        || ledger
            .cells
            .iter()
            .filter(|c| matches!(c.status, CellStatus::Running))
            .count()
            > 1
        || ledger.cells.iter().any(|c| {
            !seen.insert(c.id.clone())
                || !ids.iter().any(|(id, g)| id == &c.id && g == &c.group)
                || c.attempts > 2
                || match &c.status {
                    CellStatus::Pending => c.attempts != 0,
                    CellStatus::Done { tokens, result, .. } => {
                        c.attempts == 0
                            || result["mode"] != json!(s.mode)
                            || result["trial"] != c.id
                            || tokens.is_some_and(|n| n > s.per_attempt)
                    }
                    CellStatus::Failed {
                        kind: FailureKind::Quota,
                        ..
                    } => ledger.stopped.is_none(),
                    _ => c.attempts == 0,
                }
        })
    {
        return Err("Inconsistent trial identities, receipts or spending limits.".into());
    }
    ledger
        .cells
        .sort_by_key(|c| ids.iter().position(|(id, _)| id == &c.id));
    Ok(ledger)
}

/// Charge the full reservation for unknown or interrupted attempts, even
/// on a restart. Never use an absent usage counter as zero.
pub(super) fn committed(l: &Ledger, group: Option<&str>, limit: u64) -> u64 {
    l.cells
        .iter()
        .filter(|cell| group.is_none_or(|g| cell.group == g))
        .fold(0u64, |total, c| {
            let cost = match c.status {
                CellStatus::Done {
                    tokens: Some(n), ..
                } => limit
                    .saturating_mul(u64::from(c.attempts.saturating_sub(1)))
                    .saturating_add(n),
                _ => limit.saturating_mul(u64::from(c.attempts)),
            };
            total.saturating_add(cost)
        })
}

/// A driver must enforce the supplied bound before any provider call. Each
/// start and receipt is persisted separately. Re-entry resumes this exact plan.
pub fn execute(
    path: &Path,
    s: &Settings,
    driver: impl FnMut(&Trial, u64) -> Result<Measured, FailureKind>,
) -> Result<Ledger, String> {
    execute_bounded(path, s, None, driver)
}

/// Same as [`execute`], optionally stopping cleanly after `max_cells` executed cells without
/// marking the next pending cell as failed or setting `stopped`.
pub fn execute_bounded(
    path: &Path,
    s: &Settings,
    max_cells: Option<usize>,
    driver: impl FnMut(&Trial, u64) -> Result<Measured, FailureKind>,
) -> Result<Ledger, String> {
    execute_bounded_filtered(path, s, max_cells, |_| true, driver)
}

/// Same as [`execute_bounded`], executing only pending cells matching `allow` while leaving
/// excluded cells (such as historical cuts whose pinned binaries are not installed in the current
/// checkout) untouched as `Pending` (`attempts == 0`) so a future worktree run can execute them in
/// the exact same ledger without fake reservations or substitution.
pub fn execute_bounded_filtered(
    path: &Path,
    s: &Settings,
    max_cells: Option<usize>,
    allow: impl Fn(&Trial) -> bool,
    driver: impl FnMut(&Trial, u64) -> Result<Measured, FailureKind>,
) -> Result<Ledger, String> {
    execute_plan(path, s, plan(s)?, max_cells, allow, driver)
}

/// The same executor over an explicit plan, for a series whose matrix is not the frozen
/// 111-cell one (`medium_plan`). The diary is bound to the plan and settings.
pub fn execute_plan(
    path: &Path,
    s: &Settings,
    trials: Vec<Trial>,
    max_cells: Option<usize>,
    allow: impl Fn(&Trial) -> bool,
    mut driver: impl FnMut(&Trial, u64) -> Result<Measured, FailureKind>,
) -> Result<Ledger, String> {
    // A stable, OS-owned lock covers every rename, driver call and receipt.
    // A process exit releases it, so only an abandoned Running cell is replayed.
    let mut lock_path = path.as_os_str().to_owned();
    lock_path.push(".lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)
        .map_err(|e| e.to_string())?;
    lock.try_lock()
        .map_err(|_| "Another executor holds this measurement ledger.".to_owned())?;
    let mut ledger = open(path, s, &trials)?;
    let mut executed = 0usize;
    loop {
        if max_cells.is_some_and(|cap| executed >= cap) {
            ledger.save(path)?;
            return Ok(ledger);
        }
        if ledger.stopped.is_some() {
            ledger.save(path)?;
            return Ok(ledger);
        }
        if committed(&ledger, None, s.per_attempt) >= ledger.budget.total_tokens {
            ledger.stopped = Some("The token budget of the authorization is spent.".to_owned());
            ledger.save(path)?;
            return Ok(ledger);
        }
        let before = ledger.clone();
        // Always resolve any interrupted Running cell first, identically to `Ledger::next_cell`.
        let id = if let Some(idx) = ledger
            .cells
            .iter()
            .position(|c| c.status == CellStatus::Running)
        {
            if ledger.cells[idx].attempts >= 2 {
                ledger.cells[idx].status = CellStatus::Failed {
                    kind: FailureKind::Other,
                    detail: "Interrupted twice: not tried a third time.".into(),
                };
                ledger.save(path)?;
                continue;
            }
            ledger.cells[idx].attempts += 1;
            ledger.cells[idx].id.clone()
        } else {
            let group_spent: BTreeMap<String, u64> = ledger
                .cells
                .iter()
                .map(|c| {
                    (
                        c.group.clone(),
                        committed(&ledger, Some(&c.group), s.per_attempt),
                    )
                })
                .collect();
            let candidate = ledger.cells.iter().position(|c| {
                c.status == CellStatus::Pending
                    && trials.iter().find(|t| t.id == c.id).is_some_and(&allow)
                    && ledger
                        .budget
                        .per_group_tokens
                        .get(&c.group)
                        .is_none_or(|limit| {
                            group_spent.get(&c.group).copied().unwrap_or(0) < *limit
                        })
            });
            match candidate {
                Some(idx) => {
                    ledger.cells[idx].status = CellStatus::Running;
                    ledger.cells[idx].attempts += 1;
                    ledger.cells[idx].id.clone()
                }
                None => {
                    ledger.save(path)?;
                    return Ok(ledger);
                }
            }
        };
        executed += 1;
        let trial = trials
            .iter()
            .find(|t| t.id == id)
            .ok_or("Trial missing from plan.")?;
        let group = &trial.group;
        if s.budget
            .total_tokens
            .saturating_sub(committed(&before, None, s.per_attempt))
            < s.per_attempt
            || s.budget.per_group_tokens[group].saturating_sub(committed(
                &before,
                Some(group),
                s.per_attempt,
            )) < s.per_attempt
        {
            ledger = before;
            ledger.stopped = Some(format!(
                "The next attempt in {group} cannot fit the authorized limits."
            ));
            ledger.save(path)?;
            return Ok(ledger);
        }
        ledger.save(path)?;
        let status = match driver(trial, s.per_attempt) {
            Ok(measured) if measured.tokens.is_some_and(|n| n > s.per_attempt) => {
                ledger.stopped =
                    Some("Reported usage exceeded the driver bound. Stop and reconcile.".into());
                CellStatus::Failed {
                    kind: FailureKind::Other,
                    detail: "Driver exceeded its reservation.".into(),
                }
            }
            Ok(Measured {
                tokens,
                observation: Some(obs),
            }) => CellStatus::Done {
                tokens,
                duration_ms: obs.ready_ms,
                result: score(trial, &obs, s.mode),
            },
            Ok(_) => CellStatus::Failed {
                kind: FailureKind::EmptyOutput,
                detail: "No usable output.".into(),
            },
            Err(kind) => CellStatus::Failed {
                kind,
                detail: format!("{kind:?}"),
            },
        };
        ledger.record(&id, status)?;
        ledger.save(path)?;
    }
}

#[cfg(test)]
#[path = "forge_tests.rs"]
mod tests;
