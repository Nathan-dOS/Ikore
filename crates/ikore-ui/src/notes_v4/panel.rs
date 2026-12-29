//! The panel (`R124`): the chosen note, or the notebook in numbers when there is none, and the
//! Notes Scribe itself. Where a fact needs more than a line, the icon beside it says it (`N236`).

use std::time::Instant;

use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*, px};
use ikore_core::companion_notes::{CompanionNote, NoteSource, NoteStatus, NoteTag};

use super::{NOTES_PIPELINE, NotesAction, PanelTab, TAB_COMES, TAB_STEP, count, when_long};
use crate::app_model::{AppModel, AppView};
use crate::appearance::geometry::{Side, Surface};
use crate::forge_v4::view::button;
use crate::icons::Icon;
use crate::motion;
use crate::theme;
use crate::widgets::{ButtonVariant, info_tip};

pub(crate) fn panel(model: &AppModel, hide: AnyElement, cx: &mut Context<AppModel>) -> AnyElement {
    let notes = &model.notes;
    let tabs = [
        (PanelTab::Note, "note", "Note"),
        (PanelTab::Scribe, "scribe", "Notes Scribe"),
    ]
    .map(|(tab, id, label)| {
        crate::work_panel::tab_frame(format!("notes-tab:{id}"), notes.panel_tab == tab)
            .on_click(cx.listener(move |model, _, _, cx| {
                model.notes_action(NotesAction::PanelTab(tab), cx);
            }))
            .child(label)
    });
    let sections = match notes.panel_tab {
        PanelTab::Note => match notes.shown() {
            Some(note) => note_tab(model, note, cx),
            None => notebook(model),
        },
        PanelTab::Scribe => scribe_tab(model, cx),
    };
    let at = Instant::now();
    let sections: Vec<AnyElement> = sections
        .into_iter()
        .enumerate()
        .map(|(index, section)| {
            let part = match notes.tab_since {
                Some(since) if !motion::reduced_motion() => {
                    let passed = at
                        .saturating_duration_since(since)
                        .saturating_sub(TAB_STEP * index.min(8) as u32);
                    motion::ease_page((passed.as_secs_f32() / TAB_COMES.as_secs_f32()).min(1.0))
                }
                _ => 1.0,
            };
            section
                .relative()
                .left(px(10.0 * (1.0 - part)))
                .opacity(part)
                .into_any_element()
        })
        .collect();
    div()
        .id("notes-panel")
        .debug_selector(|| "notes-panel".into())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .line_height(gpui::relative(1.4))
        .child(
            div()
                .id("work-panel-tabs")
                .debug_selector(|| "work-panel-tabs".into())
                .flex_shrink_0()
                .h(px(38.0))
                .px(px(6.0))
                .divider(Side::Bottom)
                .flex()
                .items_center()
                .children(tabs)
                .child(div().flex_1())
                .child(hide),
        )
        .child(
            div()
                .id("notes-panel-scroll")
                .debug_selector(|| "notes-panel-scroll".into())
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&notes.panel_scroll)
                .pb(px(crate::context_rail::COMPANION_STRIP))
                .flex()
                .flex_col()
                .children(sections),
        )
        .into_any_element()
}

// ------------------------------------------------------------------ pieces

fn section(name: &'static str, about: Option<(&'static str, &'static str)>) -> Div {
    div()
        .flex_shrink_0()
        .px(px(14.0))
        .py(px(12.0))
        .divider(Side::Bottom)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .pb(px(2.0))
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_size(px(12.5))
                .font_weight(theme::strong())
                .text_color(theme::text_muted())
                .child(name)
                .children(about.map(|(id, words)| info_tip(id, words))),
        )
}

fn fact(name: &'static str, value: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .gap(px(10.0))
        .text_size(px(12.5))
        .child(
            div()
                .w(px(if crate::appearance::profiles::active().is_v4() {
                    96.0
                } else {
                    106.0
                }))
                .flex_shrink_0()
                .text_color(theme::text_muted())
                .child(name),
        )
        .child(div().flex_1().min_w_0().child(value.into()))
}

fn line(name: SharedString, value: String) -> Div {
    div()
        .flex()
        .gap(px(8.0))
        .text_size(px(12.5))
        .child(div().flex_1().min_w_0().truncate().child(name))
        .child(div().text_color(theme::text_muted()).child(value))
}

fn words(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.5))
        .line_height(px(18.0))
        .text_color(theme::text_muted())
        .child(text.into())
}

fn buttons() -> Div {
    div()
        .mt(px(4.0))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
}

// ------------------------------------------------------------------ the notebook

fn notebook(model: &AppModel) -> Vec<Div> {
    let notes = &model.notes;
    let all: Vec<&CompanionNote> = notes
        .snapshot
        .notes
        .iter()
        .filter(|note| notes.in_scope(note))
        .collect();
    let live: Vec<&CompanionNote> = all.iter().copied().filter(|n| !n.archived).collect();
    let became = all
        .iter()
        .filter(|note| notes.snapshot.features.contains_key(&note.id))
        .count();
    let numbers = section(
        "The notebook",
        Some((
            "notes-panel-notebook",
            "Every idea you wrote down, of every project. Click a note to see it here.",
        )),
    );
    if !notes.known() {
        return vec![
            numbers.child(
                div()
                    .text_size(px(12.0))
                    .text_color(theme::text_muted())
                    .child("The notes were not read yet."),
            ),
        ];
    }
    let numbers = numbers
        .child(fact("Notes", live.len().to_string()))
        .child(fact("New", notes.new_notes().len().to_string()))
        .child(fact(
            "Pinned",
            live.iter().filter(|n| n.pinned).count().to_string(),
        ))
        .child(fact(
            "Archived",
            all.iter().filter(|n| n.archived).count().to_string(),
        ))
        .child(fact("Became features", became.to_string()));
    let tags = NoteTag::ALL
        .into_iter()
        .fold(section("By tag", None), |list, tag| {
            let with = live.iter().filter(|n| n.tags.contains(&tag)).count();
            match with {
                0 => list,
                with => list.child(line(tag.label().into(), with.to_string())),
            }
        });
    let projects =
        model
            .projects_sidebar
            .projects
            .iter()
            .fold(section("By project", None), |list, entry| {
                let with = live
                    .iter()
                    .filter(|n| n.project_id == entry.project.id)
                    .count();
                match with {
                    0 => list,
                    with => list.child(line(
                        entry.project.name.clone().into(),
                        count(with, "note", "notes"),
                    )),
                }
            });
    // No title over nothing.
    let tagged = live.iter().any(|note| !note.tags.is_empty());
    let mut out = vec![numbers];
    out.extend(tagged.then_some(tags));
    out.extend((!live.is_empty()).then_some(projects));
    out
}

// ------------------------------------------------------------------ the chosen note

fn state_words(note: &CompanionNote, running: bool) -> String {
    let base = match note.status {
        NoteStatus::Ready if running => "the Notes Scribe is rewriting it",
        NoteStatus::Ready => "organized",
        NoteStatus::Structuring => "the Notes Scribe is organizing it",
        NoteStatus::Failed => "could not be organized",
    };
    let mut words = base.to_owned();
    for (on, mark) in [
        (note.is_new, " · new"),
        (note.pinned, " · pinned"),
        (note.archived, " · archived"),
    ] {
        if on {
            words.push_str(mark);
        }
    }
    words
}

/// The structurings and adjustments the Scribe did for this note, and its versions.
fn done_turns(model: &AppModel, note: &str) -> (usize, usize, Option<String>) {
    use ikore_core::companion_notes::NoteTurnKind::Refine;
    let turns: Vec<_> = model
        .notes
        .history
        .iter()
        .filter(|turn| turn.note_id == note)
        .collect();
    let calls = turns.iter().map(|turn| turn.calls as usize).sum();
    let versions = 1 + turns
        .iter()
        .filter(|turn| turn.kind == Refine && turn.status == "completed" && !turn.undone)
        .count();
    let run = turns
        .iter()
        .rev()
        .find_map(|turn| turn.execution_id.clone());
    (calls, versions, run)
}

fn note_tab(model: &AppModel, note: &CompanionNote, cx: &mut Context<AppModel>) -> Vec<Div> {
    let notes = &model.notes;
    let running = notes.running_turn(&note.id).is_some();
    let (calls, versions, run) = done_turns(model, &note.id);
    let mut data = section(
        "The note",
        Some((
            "notes-panel-note",
            "Each note stays in its project, outside the Observatory and the Sky.",
        )),
    )
    .child(fact(
        "Project",
        model
            .note_project_name(&note.project_id)
            .unwrap_or_default(),
    ))
    .child(fact(
        "Source",
        match note.source_type {
            NoteSource::Voice => "spoken",
            NoteSource::Text => "typed",
        },
    ))
    .child(fact("When", when_long(&note.created_at, notes.now())))
    .child(fact("State", state_words(note, running)))
    .child(fact("Versions", versions.to_string()));
    if let Some(feature) = notes.snapshot.features.get(&note.id) {
        data = data.child(fact("Feature", feature.title.clone()));
    }
    let mut own = section(
        "Your words",
        Some((
            "notes-panel-words",
            "The exact text, kept before any call to the model; secrets leave right at the \
             capture.",
        )),
    )
    .child(
        words(super::readable(&note.raw_input))
            .debug_selector(|| "notes-panel-raw".into())
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(8.0))
            .card_corners()
            .border_1()
            .border_color(theme::border())
            .frame()
            .bg(theme::surface_raised()),
    );
    if note.raw_redactions > 0 {
        own = own.child(words(format!(
            "{} at the capture.",
            count(
                note.raw_redactions as usize,
                "secret removed",
                "secrets removed"
            )
        )));
    }
    let model_line = notes
        .scribe_model
        .clone()
        .unwrap_or_else(|| "the configured route".into());
    let organized = if note.status == NoteStatus::Ready {
        format!(
            "Notes Scribe · {model_line} · {}",
            count(calls.max(1), "call", "calls")
        )
    } else {
        state_words(note, running)
    };
    let logs = run.clone();
    let organization = section(
        "The organization",
        Some((
            "notes-panel-organization",
            "Each organization and each adjustment is a run of the Notes pipeline, with one \
             agent. They show in Logs like the other runs.",
        )),
    )
    .child(words(organized))
    .child(
        buttons()
            .children(logs.map(|run| {
                let of_logs = note.id.clone();
                button(
                    "notes-view-logs",
                    Some(Icon::ScrollText),
                    "View in Logs",
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    move |model, _, cx| model.see_note_run(&of_logs, Some(run.clone()), cx),
                )
            }))
            .child(pipeline_button(
                "notes-view-pipeline",
                Some(note.id.clone()),
                cx,
            )),
    );
    let busy = running;
    let (pin, archive, feature, delete) = (
        note.id.clone(),
        note.id.clone(),
        note.id.clone(),
        note.id.clone(),
    );
    let mut actions = buttons()
        .child(button(
            "notes-panel-pin",
            Some(Icon::Pin),
            if note.pinned { "Unpin" } else { "Pin" },
            ButtonVariant::Secondary,
            true,
            cx,
            move |model, _, cx| model.notes_action(NotesAction::Pin(pin.clone()), cx),
        ))
        .child(button(
            "notes-panel-archive",
            Some(Icon::Archive),
            if note.archived {
                "Unarchive"
            } else {
                "Archive"
            },
            ButtonVariant::Secondary,
            true,
            cx,
            move |model, _, cx| model.notes_action(NotesAction::Archive(archive.clone()), cx),
        ));
    if super::wall::can_start_feature(model, &note.id) {
        actions = actions.child(button(
            "notes-panel-feature",
            Some(Icon::Hammer),
            "Start a feature",
            ButtonVariant::Secondary,
            true,
            cx,
            move |model, _, cx| {
                model.notes_action(NotesAction::StartFeature(feature.clone()), cx);
            },
        ));
    }
    actions = actions.child(button(
        "notes-panel-delete",
        Some(Icon::Trash),
        "Delete…",
        ButtonVariant::Secondary,
        !busy,
        cx,
        move |model, _, cx| model.notes_action(NotesAction::ArmDelete(delete.clone()), cx),
    ));
    let mut doing = section("Actions", None).child(actions);
    // The confirmation shows where the delete was asked: on the page it is already there.
    if notes.confirm_delete.as_deref() == Some(note.id.as_str())
        && notes.open.as_deref() != Some(note.id.as_str())
    {
        doing = doing.child(super::page::confirm_delete(NotesAction::ConfirmDelete, cx));
    }
    vec![data, own, organization, doing]
}

fn pipeline_button(
    id: &'static str,
    note: Option<String>,
    cx: &mut Context<AppModel>,
) -> gpui::Stateful<Div> {
    button(
        id,
        Some(Icon::Workflow),
        "View in Pipelines",
        ButtonVariant::Secondary,
        true,
        cx,
        move |model, _, cx| match &note {
            Some(note) => model.see_note_run(note, None, cx),
            None => {
                model.select_view(AppView::Agents, cx);
                model.open_pipeline_in_v4(NOTES_PIPELINE.to_owned(), None, cx);
            }
        },
    )
}

// ------------------------------------------------------------------ the Notes Scribe

fn scribe_tab(model: &AppModel, cx: &mut Context<AppModel>) -> Vec<Div> {
    let notes = &model.notes;
    let pipeline = section(
        "The Notes pipeline",
        Some((
            "notes-panel-pipeline",
            "The Notes Scribe is a default pipeline of one agent, without checkpoints and in \
             silence: it never enters what needs you, and only plays the saved sound.",
        )),
    )
    .child(words(
        "One agent, the Notes Scribe; no checkpoint, in silence. If its answer is off format, it \
         tries once more.",
    ))
    .child(
        buttons()
            .child(pipeline_button("notes-scribe-pipeline", None, cx))
            .child(button(
                "notes-scribe-logs",
                Some(Icon::ScrollText),
                "View in Logs",
                ButtonVariant::Secondary,
                true,
                cx,
                |model, _, cx| model.select_view(AppView::Logs, cx),
            ))
            .child(button(
                "notes-add-agent",
                Some(Icon::Plus),
                "Add an agent",
                ButtonVariant::Ghost,
                false,
                cx,
                |_, _, _| {},
            ))
            .child(info_tip(
                "notes-add-agent",
                "Later you will be able to add agents to the notes pipeline.",
            )),
    );
    let route = section(
        "Model",
        Some((
            "notes-panel-model",
            "The Notes Scribe starts on the Feature Agent's route and keeps its own once you \
             choose one in Settings → Agents.",
        )),
    )
    .child(fact(
        "Model",
        notes
            .scribe_model
            .clone()
            .unwrap_or_else(|| "the configured route".into()),
    ))
    .child(fact("Route", "the Feature Agent's, until you choose one"))
    .child(fact(
        "Language",
        "yours: the note comes out as you wrote it",
    ));
    let tags = section(
        "The tags",
        Some((
            "notes-panel-tags",
            "A fixed list of the app: the Notes Scribe picks one to three for each note, and \
             Other only goes alone.",
        )),
    )
    .child(
        div()
            .flex()
            .flex_wrap()
            .gap(px(4.0))
            .children(NoteTag::ALL.map(|tag| super::card::tag_chip(tag.label(), false))),
    );
    let voice = section(
        "Voice",
        Some((
            "notes-panel-voice",
            "Hold the voice shortcut on any screen and speak. The audio is transcribed on your \
             computer and never kept; the note lands here.",
        )),
    )
    .child(fact("Recognizer", recognizer(model)))
    .child(fact("State", voice_state(model)))
    .child(fact("Shortcut", "in Settings → Voice"))
    .child(fact("Sounds", "one at the start, one when saved"));
    let never = section("What it never does", None).child(words(
        "It reads neither the repository nor your other notes, writes nothing to the Observatory \
         or the Sky, and creates no features: the step to the Forge is yours, with Start a \
         feature.",
    ));
    vec![pipeline, route, tags, voice, never]
}

fn recognizer(model: &AppModel) -> String {
    model
        .voice_status
        .as_ref()
        .map_or_else(|| "checking…".into(), |status| status.model_name.clone())
}

fn voice_state(model: &AppModel) -> &'static str {
    match &model.voice_status {
        None => "checking…",
        Some(status) if !status.runtime.platform_supported => "Windows only",
        Some(status) if status.listening => "ready",
        Some(status) if !status.runtime.ready() => "the speech model is not downloaded",
        Some(_) => "push-to-talk is off",
    }
}
