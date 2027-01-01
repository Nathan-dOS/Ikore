//! The demonstration of Notes: the notes of the v4 prototype, in memory, with a Notes Scribe that
//! answers with fixed rules. Nothing is read or written, and no model is called. These notes are
//! in English, as the rest of the demonstration; in the real app each note stays in the language
//! it was written in (ADR-029).

use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use gpui::Context;
use ikore_core::companion_notes::{
    CompanionNote, NoteFeature, NoteSource, NoteStatus, NoteTag, NoteTurn, NoteTurnKind,
    NoteVersion, NotesSnapshot,
};
use ikore_core::feature_forge::{TurnFailure, TurnFailureKind};

use super::{Op, content_lines};
use crate::app_model::AppModel;

const STRUCTURES: Duration = Duration::from_millis(1_700);
const REWRITES: Duration = Duration::from_millis(1_500);

/// The four projects of the prototype, and the eight more of the high volume.
const PROJECTS: [(&str, &str); 4] = [
    (crate::pipelines_v4::demo::PROJECT, "ikore"),
    ("proj-store", "loja-api"),
    ("proj-docs", "docs-site"),
    ("proj-finance", "finance"),
];
const MORE: [(&str, &str); 8] = [
    ("proj-portal", "portal"),
    ("proj-mobile", "mobile-app"),
    ("proj-infra", "infra"),
    ("proj-blog", "blog"),
    ("proj-billing", "billing"),
    ("proj-search", "search"),
    ("proj-auth", "auth-svc"),
    ("proj-etl", "etl"),
];

/// Today at 10:24, the clock of the prototype.
fn clock() -> DateTime<Utc> {
    let local = chrono::Local::now().date_naive();
    local
        .and_hms_opt(10, 24, 0)
        .and_then(|at| at.and_local_timezone(chrono::Local).earliest())
        .map_or_else(Utc::now, |at| at.with_timezone(&Utc))
}

fn at(now: DateTime<Utc>, days: i64, hour: u32, minute: u32) -> String {
    let day = now.with_timezone(&chrono::Local).date_naive() - TimeDelta::days(days);
    day.and_hms_opt(hour, minute, 0)
        .and_then(|at| at.and_local_timezone(chrono::Local).earliest())
        .map_or(now, |at| at.with_timezone(&Utc))
        .to_rfc3339()
}

struct Draft {
    id: &'static str,
    project: &'static str,
    days: i64,
    time: (u32, u32),
    voice: bool,
    new: bool,
    pinned: bool,
    archived: bool,
    title: &'static str,
    summary: &'static str,
    content: &'static [&'static str],
    tags: &'static [NoteTag],
    raw: &'static str,
    secrets: u32,
}

const DRAFT: Draft = Draft {
    id: "",
    project: crate::pipelines_v4::demo::PROJECT,
    days: 0,
    time: (9, 0),
    voice: false,
    new: false,
    pinned: false,
    archived: false,
    title: "",
    summary: "",
    content: &[],
    tags: &[],
    raw: "",
    secrets: 0,
};

const NOTES: [Draft; 14] = [
    Draft {
        id: "n1",
        voice: true,
        time: (10, 12),
        new: true,
        tags: &[NoteTag::UiUx],
        title: "The canvas zoom jumps when I let go of Ctrl",
        summary: "The canvas goes on to the next level, instead of stopping where the zoom was.",
        content: &[
            "It happens with the trackpad and with the mouse wheel.",
            "The zoom should stop at the level it had when I let go of Ctrl.",
            "It may come from the animation between the two levels.",
        ],
        raw: "the canvas zoom jumps when I let go of ctrl, I think it ends the animation to the \
              next level instead of stopping where it was",
        ..DRAFT
    },
    Draft {
        id: "n2",
        time: (9, 48),
        new: true,
        tags: &[NoteTag::Performance],
        title: "Draw the newest lanes of Pulsations first",
        summary: "The newest lanes could come first in a week of 600 runs, and the older ones \
                  right after.",
        content: &[
            "I noticed it coming from the Home, by the rail.",
            "The newest ones are the ones I look at.",
        ],
        raw: "pulsations could draw the newest lanes first when a week has some 600 runs, those \
              are the ones I look at. the older ones can come right after",
        ..DRAFT
    },
    Draft {
        id: "n3",
        project: "proj-docs",
        time: (9, 15),
        new: true,
        tags: &[NoteTag::Docs, NoteTag::Workflow],
        title: "Nuvem could say which notes it read",
        summary: "A short list at the end of Sync docs would help me check what changed.",
        content: &[
            "Today I have to open Logs to find out.",
            "A link to each note in the Observatory is enough.",
        ],
        raw: "it would be nice if nuvem said at the end of sync docs which notes it read, today \
              I have to go to logs to find out",
        ..DRAFT
    },
    Draft {
        id: "n4",
        voice: true,
        time: (8, 57),
        new: true,
        raw: "remember to look at that token thing jaspe mentioned",
        ..DRAFT
    },
    Draft {
        id: "n5",
        project: "proj-store",
        days: 1,
        time: (18, 20),
        new: true,
        tags: &[NoteTag::Bug],
        title: "The checkout still calls API v1",
        summary: "Two calls of the checkout still use v1, which leaves when the new contract \
                  comes in.",
        content: &[
            "I found it in Coral's question, in Implementation #14.",
            "Change the two calls before the contract changes.",
        ],
        raw: "checkout still calls api v1 in two places. change them before the new contract, or \
              it breaks",
        ..DRAFT
    },
    Draft {
        id: "n6",
        days: 1,
        time: (16, 2),
        tags: &[NoteTag::UiUx],
        title: "Show the quota on the Companion button",
        summary: "The button in the corner could warn me when the Companion's account is close \
                  to its limit.",
        content: &["An amber dot above 90% is enough."],
        raw: "show the quota on the companion button, like a small yellow dot when it goes over 90%",
        ..DRAFT
    },
    Draft {
        id: "n7",
        voice: true,
        days: 1,
        time: (11, 30),
        tags: &[NoteTag::Workflow],
        title: "Approve the small checkpoints at once",
        summary: "Approving them together would save time when several small ones are waiting.",
        content: &[
            "Only the small ones, which I answer on the Home.",
            "With a confirmation that lists what will be approved.",
        ],
        raw: "I want to approve all the small checkpoints at once, with a confirmation that \
              lists everything",
        ..DRAFT
    },
    Draft {
        id: "n8",
        days: 3,
        time: (15, 10),
        pinned: true,
        tags: &[NoteTag::Feature],
        title: "Compare two runs side by side in Logs",
        summary: "Seeing two runs of one agent side by side would show where they went \
                  different ways.",
        content: &[
            "Useful after a change adopted in Learning.",
            "The diff stays lined up by step.",
        ],
        raw: "compare two runs side by side in logs, lining up the steps",
        ..DRAFT
    },
    Draft {
        id: "n9",
        project: "proj-docs",
        days: 4,
        time: (10, 40),
        tags: &[NoteTag::Performance, NoteTag::Docs],
        title: "The Sky index grows too fast",
        summary: "The Sky file of docs-site went over 300 MB in a week; it is worth seeing what \
                  goes into it.",
        content: &["Old notes of the Observatory may go in twice."],
        raw: "the sky of docs-site went over 300mb in a week, see what is going in twice",
        ..DRAFT
    },
    Draft {
        id: "n10",
        project: "proj-store",
        voice: true,
        days: 4,
        time: (17, 5),
        tags: &[NoteTag::Feature],
        title: "Version the API contract",
        summary: "The API contract needs a version, so v1 and v2 can live together for a while.",
        content: &["v1 leaves only after the checkout changes."],
        raw: "version the api contract so v1 and v2 can live together for a while",
        ..DRAFT
    },
    Draft {
        id: "n11",
        days: 5,
        time: (14, 20),
        tags: &[NoteTag::Bug],
        secrets: 1,
        title: "The recorded terminal loses its color after 10,000 lines",
        summary: "New lines come in gray after some 10 thousand of them.",
        content: &[
            "It happened in a long run of Ferro.",
            "The older lines keep their color.",
        ],
        raw: "recorded terminal loses its color after 10 thousand lines. I ran it with \
              GITHUB_TOKEN=[REDACTED] and ferro",
        ..DRAFT
    },
    Draft {
        id: "n12",
        days: 12,
        archived: true,
        tags: &[NoteTag::Other],
        title: "Try the light theme on the office monitor",
        summary: "See if the light theme keeps its contrast on the washed-out monitor at the \
                  office.",
        raw: "try the light theme on the office monitor",
        ..DRAFT
    },
    Draft {
        id: "n13",
        project: "proj-finance",
        days: 15,
        time: (20, 10),
        tags: &[NoteTag::UiUx],
        title: "The spending charts need labels on the axes",
        summary: "Without a label there is no way to tell money from percent.",
        raw: "spending charts have no labels on the axes, can't tell if it is money or %",
        ..DRAFT
    },
    Draft {
        id: "n14",
        voice: true,
        days: 20,
        time: (8, 30),
        archived: true,
        tags: &[NoteTag::Workflow],
        title: "Go over the notes every Monday",
        summary: "A few minutes on Monday morning to go over the notes of the week.",
        raw: "monday ritual: go over the notes of the week",
        ..DRAFT
    },
];

fn note_of(draft: &Draft, now: DateTime<Utc>) -> CompanionNote {
    let failed = draft.title.is_empty();
    let created = at(now, draft.days, draft.time.0, draft.time.1);
    CompanionNote {
        id: draft.id.into(),
        project_id: draft.project.into(),
        revision: 2,
        status: if failed {
            NoteStatus::Failed
        } else {
            NoteStatus::Ready
        },
        source_type: if draft.voice {
            NoteSource::Voice
        } else {
            NoteSource::Text
        },
        raw_input: draft.raw.into(),
        raw_redactions: draft.secrets,
        title: (!failed).then(|| draft.title.into()),
        summary: (!failed).then(|| draft.summary.into()),
        content_markdown: (!failed).then(|| {
            draft
                .content
                .iter()
                .map(|line| format!("- {line}"))
                .collect::<Vec<_>>()
                .join("\n")
        }),
        tags: draft.tags.to_vec(),
        output_language: (!failed).then(|| "en".into()),
        created_at: created.clone(),
        updated_at: created,
        is_new: draft.new,
        pinned: draft.pinned,
        archived: draft.archived,
    }
}

fn turn(note: &str, ordinal: u64, kind: NoteTurnKind, created: &str) -> NoteTurn {
    NoteTurn {
        id: format!("{note}:turn:{ordinal}"),
        note_id: note.into(),
        note_revision: ordinal,
        ordinal,
        kind,
        status: "completed".into(),
        user_message: None,
        user_redactions: 0,
        assistant_message: Some("I organized the note.".into()),
        failure: None,
        notices: Vec::new(),
        calls: 1,
        created_at: created.into(),
        previous: None,
        undone: false,
        execution_id: Some(format!("exec-{note}-{ordinal}")),
    }
}

/// The Scribe's turns of the demonstration notes.
fn histories(notes: &[CompanionNote]) -> HashMap<String, Vec<NoteTurn>> {
    notes
        .iter()
        .map(|note| {
            let mut first = turn(&note.id, 1, NoteTurnKind::Structure, &note.created_at);
            if note.status == NoteStatus::Failed {
                first.status = "failed".into();
                first.assistant_message = None;
                first.calls = 2;
                first.failure = Some(TurnFailure::new(
                    TurnFailureKind::ReplyUnreadable,
                    "The Notes Scribe's answer was rejected twice: the answer was not the \
                     expected JSON.",
                ));
            }
            let mut turns = vec![first];
            if note.id == "n8" {
                let mut refine = turn(&note.id, 2, NoteTurnKind::Refine, &note.created_at);
                refine.user_message = Some("add that the diff should stay lined up by step".into());
                refine.assistant_message =
                    Some("I added the diff lined up by step to the content.".into());
                turns.push(refine);
            }
            (note.id.clone(), turns)
        })
        .collect()
}

/// The high volume of the prototype: more than 170 notes over twelve projects.
fn more_notes(now: DateTime<Utc>) -> Vec<CompanionNote> {
    const TITLES: [(&str, &[NoteTag]); 10] = [
        (
            "The button of % vanishes in the light theme",
            &[NoteTag::UiUx, NoteTag::Bug],
        ),
        (
            "The search of % could remember the last filter",
            &[NoteTag::UiUx, NoteTag::Workflow],
        ),
        (
            "Long lists in % could load as I scroll",
            &[NoteTag::Performance],
        ),
        ("A shortcut back to the last %", &[NoteTag::Workflow]),
        (
            "Explain in the tooltip what % shows",
            &[NoteTag::Docs, NoteTag::UiUx],
        ),
        ("Export % to a CSV", &[NoteTag::Feature]),
        (
            "The table of % forgets the order of its columns",
            &[NoteTag::Bug],
        ),
        (
            "Join % with the screen next to it",
            &[NoteTag::Feature, NoteTag::UiUx],
        ),
        ("The text of % is cut on small screens", &[NoteTag::UiUx]),
        (
            "Measure how much memory % uses",
            &[NoteTag::Performance, NoteTag::Docs],
        ),
    ];
    const PLACES: [&str; 9] = [
        "Logs",
        "Pulsations",
        "Workspace",
        "Home",
        "Learning",
        "Forge",
        "Pipelines",
        "Companion",
        "Notes",
    ];
    // The generator of the prototype (mulberry32), so the volume reads the same.
    let mut seed: u32 = 4417;
    let mut random = move || {
        seed = seed.wrapping_add(0x6D2B_79F5);
        let mut t = seed;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    };
    let projects: Vec<&str> = PROJECTS
        .iter()
        .chain(MORE.iter())
        .map(|(id, _)| *id)
        .collect();
    let pick = |value: f64, len: usize| ((value * len as f64) as usize).min(len - 1);
    (0..196)
        .filter_map(|index| {
            let (title, tags) = TITLES[pick(random(), TITLES.len())];
            let place = PLACES[pick(random(), PLACES.len())];
            let days = (random().powf(1.6) * 70.0) as i64;
            let hour = 8 + (random() * 10.0) as u32;
            let created = at(now, days, hour, (random() * 59.0) as u32);
            let (project, voice, new, pinned, archived) = (
                projects[pick(random(), projects.len())],
                random() < 0.35,
                days < 6 && random() < 0.3,
                random() < 0.02,
                random() < 0.12,
            );
            // Nothing newer than the notes of the example.
            if days == 0 && hour >= 9 {
                return None;
            }
            let title = title.replace('%', place);
            let mut lowered = title.clone();
            if let Some(first) = lowered.chars().next() {
                lowered.replace_range(..first.len_utf8(), &first.to_lowercase().to_string());
            }
            Some(CompanionNote {
                id: format!("g{index}"),
                project_id: project.into(),
                revision: 2,
                status: NoteStatus::Ready,
                source_type: if voice {
                    NoteSource::Voice
                } else {
                    NoteSource::Text
                },
                raw_input: title.to_lowercase(),
                raw_redactions: 0,
                title: Some(title.clone()),
                summary: Some(format!("Written down while using {place}: {lowered}.")),
                content_markdown: Some("- Seen while using the app.".into()),
                tags: tags.to_vec(),
                output_language: Some("en".into()),
                created_at: created.clone(),
                updated_at: created,
                is_new: new && !archived,
                pinned: pinned && !archived,
                archived: archived && !new,
            })
        })
        .collect()
}

fn newest_first(notes: &mut [CompanionNote]) {
    notes.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.id.cmp(&a.id))
    });
}

impl AppModel {
    /// The notes of the prototype on screen, with the four projects, or twelve with `large`.
    pub(crate) fn seed_notes_demo(&mut self, large: bool, cx: &mut Context<Self>) {
        let now = clock();
        let template = self.projects_sidebar.projects.clone();
        let wanted = PROJECTS
            .iter()
            .chain(MORE.iter().filter(|_| large))
            .collect::<Vec<_>>();
        if let Some(first) = template.first() {
            self.projects_sidebar.projects = wanted
                .iter()
                .map(|(id, name)| {
                    let mut entry = template
                        .iter()
                        .find(|entry| entry.project.id == *id)
                        .cloned()
                        .unwrap_or_else(|| {
                            let mut entry = first.clone();
                            entry.sessions.clear();
                            entry
                        });
                    entry.project.id = (*id).to_owned();
                    entry.project.name = (*name).to_owned();
                    entry.project.workspace_path = format!("C:/Dev/{name}");
                    entry
                })
                .collect();
        }
        let mut notes: Vec<CompanionNote> = NOTES.iter().map(|d| note_of(d, now)).collect();
        if large {
            notes.extend(more_notes(now));
        }
        newest_first(&mut notes);
        let features = HashMap::from([(
            "n10".to_owned(),
            NoteFeature {
                feature_id: "feature-api-contract".into(),
                title: "API contract v2".into(),
            },
        )]);
        self.notes.demo = true;
        self.notes.fixed_now = Some(now);
        self.notes.demo_history = histories(&notes);
        let snapshot = NotesSnapshot {
            notes,
            running: HashMap::new(),
            truncated: false,
            features,
        };
        self.notes.loaded = false;
        self.take_notes(snapshot, cx);
        cx.notify();
    }
}

fn scribe_model() -> Option<String> {
    Some("haiku".into())
}

/// What the developer asks of a note, on the copy in memory.
pub(crate) fn carry_out(model: &mut AppModel, op: Op, cx: &mut Context<AppModel>) {
    match op {
        Op::Read => {}
        Op::Capture { project, text } => {
            capture(model, project, text, NoteSource::Text, cx);
        }
        Op::Refine { note, message } => refine(model, &note, message, cx),
        Op::Retry(id) => {
            change(model, cx, |snapshot| {
                snapshot.running.insert(id.clone(), format!("{id}:retry"));
                edit(snapshot, &id, |note| note.status = NoteStatus::Structuring);
            });
            later(cx, STRUCTURES, move |model, cx| structure(model, &id, cx));
        }
        Op::Seen(id) => change(model, cx, |snapshot| {
            edit(snapshot, &id, |note| note.is_new = false);
        }),
        Op::Pin(id, pinned) => change(model, cx, |snapshot| {
            edit(snapshot, &id, |note| {
                note.pinned = pinned;
                note.archived &= !pinned;
                note.is_new = false;
            });
        }),
        Op::Archive(id, archived) => change(model, cx, |snapshot| {
            edit(snapshot, &id, |note| {
                note.archived = archived;
                note.pinned &= !archived;
                note.is_new = false;
            });
        }),
        Op::Undo(id) => undo(model, &id, cx),
        Op::Delete(id) => {
            model.notes.demo_history.remove(&id);
            change(model, cx, |snapshot| {
                snapshot.notes.retain(|note| note.id != id);
                snapshot.features.remove(&id);
            });
        }
    }
    read_shown(model, cx);
}

fn read_shown(model: &mut AppModel, cx: &mut Context<AppModel>) {
    let shown = model.notes.shown().map(|note| note.id.clone());
    let history = shown
        .as_ref()
        .and_then(|id| model.notes.demo_history.get(id).cloned())
        .unwrap_or_default();
    model.take_history(shown, history, scribe_model(), cx);
    cx.notify();
}

fn change(model: &mut AppModel, cx: &mut Context<AppModel>, act: impl FnOnce(&mut NotesSnapshot)) {
    let mut snapshot = model.notes.snapshot.clone();
    act(&mut snapshot);
    model.take_notes(snapshot, cx);
    cx.notify();
}

fn edit(snapshot: &mut NotesSnapshot, id: &str, act: impl FnOnce(&mut CompanionNote)) {
    if let Some(note) = snapshot.notes.iter_mut().find(|note| note.id == id) {
        act(note);
    }
}

fn later(
    cx: &mut Context<AppModel>,
    wait: Duration,
    act: impl FnOnce(&mut AppModel, &mut Context<AppModel>) + 'static,
) {
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(wait).await;
        this.update(cx, |model, cx| {
            if model.notes.demo {
                act(model, cx);
                read_shown(model, cx);
            }
        })
        .ok();
    })
    .detach();
}

/// A capture, typed or spoken: in right away, organized a moment later.
pub(crate) fn capture(
    model: &mut AppModel,
    project: String,
    text: String,
    source: NoteSource,
    cx: &mut Context<AppModel>,
) -> String {
    let redacted = ikore_core::secret_redactor::redact_secrets(&text)
        .map(|r| (r.text, r.count as u32))
        .unwrap_or((text, 0));
    let id = format!("c{}", model.notes.snapshot.notes.len() + 1);
    let created = model.notes.now().to_rfc3339();
    let note = CompanionNote {
        id: id.clone(),
        project_id: project,
        revision: 1,
        status: NoteStatus::Structuring,
        source_type: source,
        raw_input: redacted.0.trim().to_owned(),
        raw_redactions: redacted.1,
        title: None,
        summary: None,
        content_markdown: None,
        tags: Vec::new(),
        output_language: None,
        created_at: created.clone(),
        updated_at: created,
        is_new: true,
        pinned: false,
        archived: false,
    };
    let secrets = note.raw_redactions as usize;
    change(model, cx, |snapshot| {
        snapshot.running.insert(id.clone(), format!("{id}:turn:1"));
        snapshot.notes.insert(0, note);
    });
    model.notes.capture.update(cx, |input, cx| input.clear(cx));
    model.arrived_on_wall(&id, cx);
    if secrets > 0 {
        let words = super::count(
            secrets,
            "value that looked like a secret was",
            "values that looked like secrets were",
        );
        model.push_header_notice(
            crate::session::HeaderNoticeKind::Notice,
            format!("{words} removed before the note was saved."),
            cx,
        );
    }
    let done = id.clone();
    later(cx, STRUCTURES, move |model, cx| structure(model, &done, cx));
    id
}

/// What the Scribe makes of a capture.
struct Organized {
    title: String,
    summary: String,
    points: Vec<String>,
    tags: Vec<NoteTag>,
}

fn as_markdown(points: &[String]) -> String {
    points
        .iter()
        .map(|point| format!("- {point}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + chars.as_str()
    })
}

/// One idea the demonstration knows by heart, organized as the real Scribe would: the fixed rules
/// only repeat the words they get.
fn known(raw: &str) -> Option<Organized> {
    raw.to_lowercase()
        .contains("a sound when a run needs me")
        .then(|| Organized {
            title: "A sound when a run needs me".into(),
            summary: "Two sounds would let me look away from the screen while the agents work."
                .into(),
            points: vec![
                "One sound when a run stops and waits for me.".into(),
                "A softer one when a run ends well.".into(),
            ],
            tags: vec![NoteTag::Feature, NoteTag::UiUx],
        })
}

/// Fixed rules in place of the Scribe: the first sentence is the title.
fn by_rules(raw: &str) -> Organized {
    let sentences: Vec<&str> = raw
        .split_terminator(['.', '!', '?', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let title: String = capital(sentences.first().copied().unwrap_or(raw))
        .chars()
        .take(72)
        .collect();
    let lower = raw.to_lowercase();
    let mut tags = Vec::new();
    for (words, tag) in [
        (
            &["error", "break", "jumps", "vanish", "fail"][..],
            NoteTag::Bug,
        ),
        (&["slow", "takes long", "memory"][..], NoteTag::Performance),
        (
            &["shortcut", "at once", "review", "every day"][..],
            NoteTag::Workflow,
        ),
        (
            &["would be nice", "i want", "could", "idea"][..],
            NoteTag::Feature,
        ),
        (
            &["zoom", "screen", "button", "theme", "panel"][..],
            NoteTag::UiUx,
        ),
    ] {
        if tags.len() < 3 && words.iter().any(|word| lower.contains(word)) {
            tags.push(tag);
        }
    }
    if tags.is_empty() {
        tags.push(NoteTag::Other);
    }
    Organized {
        summary: format!("{title}."),
        points: sentences
            .iter()
            .skip(1)
            .take(3)
            .map(|line| format!("{}.", capital(line)))
            .collect(),
        title,
        tags,
    }
}

fn structure(model: &mut AppModel, id: &str, cx: &mut Context<AppModel>) {
    let Some(note) = model.notes.note(id) else {
        return;
    };
    let organized = known(&note.raw_input).unwrap_or_else(|| by_rules(&note.raw_input));
    let mut points = organized.points;
    if points.is_empty() {
        points.push("Written down just now.".into());
    }
    let created = model.notes.now().to_rfc3339();
    let mut first = turn(id, 1, NoteTurnKind::Structure, &created);
    first.note_revision = 1;
    model.notes.demo_history.insert(id.to_owned(), vec![first]);
    change(model, cx, |snapshot| {
        snapshot.running.remove(id);
        edit(snapshot, id, |note| {
            note.status = NoteStatus::Ready;
            note.revision += 1;
            note.title = Some(organized.title);
            note.summary = Some(organized.summary);
            note.content_markdown = Some(as_markdown(&points));
            note.tags = organized.tags;
            note.output_language = Some("en".into());
        });
    });
}

/// The same as [`refine`] without the wait, for the captures.
pub(crate) fn refine_now(
    model: &mut AppModel,
    id: &str,
    message: &str,
    cx: &mut Context<AppModel>,
) {
    refine(model, id, message.to_owned(), cx);
    if let Some(turn) = model.notes.snapshot.running.get(id).cloned() {
        rewrite(model, id, &turn, message, cx);
        read_shown(model, cx);
    }
}

fn refine(model: &mut AppModel, id: &str, message: String, cx: &mut Context<AppModel>) {
    let Some(note) = model.notes.note(id) else {
        return;
    };
    let revision = note.revision;
    let created = model.notes.now().to_rfc3339();
    let turns = model.notes.demo_history.entry(id.to_owned()).or_default();
    let mut adjust = turn(id, turns.len() as u64 + 1, NoteTurnKind::Refine, &created);
    adjust.note_revision = revision;
    adjust.status = "running".into();
    adjust.user_message = Some(message.clone());
    adjust.assistant_message = None;
    let turn_id = adjust.id.clone();
    turns.push(adjust);
    change(model, cx, |snapshot| {
        snapshot.running.insert(id.to_owned(), turn_id.clone());
    });
    model.notes.refine.update(cx, |input, cx| input.clear(cx));
    let id = id.to_owned();
    later(cx, REWRITES, move |model, cx| {
        // The captures do not wait for it.
        if model.notes.running_turn(&id) == Some(&turn_id) {
            rewrite(model, &id, &turn_id, &message, cx);
        }
    });
}

fn rewrite(
    model: &mut AppModel,
    id: &str,
    turn_id: &str,
    message: &str,
    cx: &mut Context<AppModel>,
) {
    let Some(note) = model.notes.note(id).cloned() else {
        return;
    };
    let before = NoteVersion {
        title: note.title.clone().unwrap_or_default(),
        summary: note.summary.clone().unwrap_or_default(),
        content_markdown: note.content_markdown.clone().unwrap_or_default(),
        tags: note.tags.clone(),
        output_language: note.output_language.clone().unwrap_or_else(|| "en".into()),
    };
    let mut lines = content_lines(&before.content_markdown);
    let mut after = before.clone();
    let lower = message.to_lowercase();
    let reply = if id == "n1" && lower.contains("scroll") {
        after.summary = "The canvas goes on to the next level when I let go of Ctrl, in a zoom or \
                         in a scroll."
            .into();
        lines.push("A scroll with Ctrl held jumps too, for the same reason.".into());
        "I joined the scroll to the zoom problem: the summary names both, and a new point \
         explains it."
    } else if lower.contains("shorter") {
        after.summary = after
            .summary
            .split([',', ';'])
            .next()
            .unwrap_or_default()
            .trim_end_matches('.')
            .to_owned()
            + ".";
        lines.truncate(1);
        "I made the note shorter: a lean summary and a single point."
    } else if lower.contains("tag") {
        let tag = if lower.contains("performance") {
            NoteTag::Performance
        } else {
            NoteTag::Bug
        };
        after.tags.retain(|t| *t != NoteTag::Other);
        if !after.tags.contains(&tag) && after.tags.len() < 3 {
            after.tags.push(tag);
        }
        "I changed the tags."
    } else {
        lines.push(format!(
            "{}.",
            capital(message.trim().trim_end_matches('.'))
        ));
        "I added it to the content, as a new point."
    };
    after.content_markdown = as_markdown(&lines);
    if let Some(turns) = model.notes.demo_history.get_mut(id)
        && let Some(done) = turns.iter_mut().find(|t| t.id == turn_id)
    {
        done.status = "completed".into();
        done.assistant_message = Some(reply.into());
        done.previous = Some(before);
    }
    change(model, cx, |snapshot| {
        snapshot.running.remove(id);
        edit(snapshot, id, |note| {
            note.revision += 1;
            note.title = Some(after.title);
            note.summary = Some(after.summary);
            note.content_markdown = Some(after.content_markdown);
            note.tags = after.tags;
        });
    });
}

fn undo(model: &mut AppModel, id: &str, cx: &mut Context<AppModel>) {
    let Some(last) = model
        .notes
        .demo_history
        .get_mut(id)
        .and_then(|turns| {
            turns
                .iter_mut()
                .rev()
                .find(|t| t.kind == NoteTurnKind::Refine && t.status == "completed")
        })
        .filter(|t| !t.undone)
    else {
        return;
    };
    let Some(previous) = last.previous.clone() else {
        return;
    };
    last.undone = true;
    change(model, cx, |snapshot| {
        edit(snapshot, id, |note| {
            note.revision += 1;
            note.title = Some(previous.title);
            note.summary = Some(previous.summary);
            note.content_markdown = Some(previous.content_markdown);
            note.tags = previous.tags;
        });
    });
}
