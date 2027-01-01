//! What the captures of Notes show (`scripts/capture-ui-visual.ps1`), all over the demonstration
//! except `4d6-project`, which opens the real core over a folder.

use gpui::{Context, Window};
use ikore_core::companion_notes::NoteTag;
use ikore_core::voice::{Dictation, Hotkey, RuntimeStatus, VoiceSettings, VoiceStatus};

use super::{NotesAction, PanelTab, Verdict};
use crate::app_model::{AppModel, AppView};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shot {
    Wall,
    Page,
    Refined,
    Review,
    ReviewMoved,
    ReviewDone,
    ReviewDelete,
    Filtered,
    Project,
    Archived,
    Empty,
    Unread,
    Large,
    Search,
    Capture,
    Draft,
    Failed,
    Delete,
    Scribe,
    NoPanel,
    Recording,
    Transcribing,
    FromHome,
    Feature,
    Forge,
    /// The real core over a project of `IKORE_VISUAL_QA_WORKSPACE`.
    Real,
}

impl Shot {
    const ALL: [(Self, &'static str); 26] = [
        (Self::Wall, "demo-4d6"),
        (Self::Page, "4d6-page"),
        (Self::Refined, "4d6-refined"),
        (Self::Review, "4d6-review"),
        (Self::ReviewMoved, "4d6-review-second"),
        (Self::ReviewDone, "4d6-review-done"),
        (Self::ReviewDelete, "4d6-review-delete"),
        (Self::Filtered, "4d6-filtered"),
        (Self::Project, "4d6-one-project"),
        (Self::Archived, "4d6-archived"),
        (Self::Empty, "4d6-empty"),
        (Self::Unread, "4d6-unread"),
        (Self::Large, "4d6-large"),
        (Self::Search, "4d6-search"),
        (Self::Capture, "4d6-capture"),
        (Self::Draft, "4d6-draft"),
        (Self::Failed, "4d6-failed"),
        (Self::Delete, "4d6-delete"),
        (Self::Scribe, "4d6-scribe"),
        (Self::NoPanel, "4d6-no-panel"),
        (Self::Recording, "4d6-recording"),
        (Self::Transcribing, "4d6-transcribing"),
        (Self::FromHome, "4d6-home"),
        (Self::Feature, "4d6-feature"),
        (Self::Forge, "4d6-forge"),
        (Self::Real, "4d6-project"),
    ];

    #[cfg(test)]
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        Self::ALL
            .into_iter()
            .map(|(shot, _)| shot)
            .filter(|shot| *shot != Self::Real)
    }

    pub(crate) fn parse(raw: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|(_, id)| *id == raw)
            .map(|(shot, _)| shot)
    }

    pub(crate) fn id(self) -> &'static str {
        Self::ALL
            .into_iter()
            .find(|(shot, _)| *shot == self)
            .map_or("4d6", |(_, id)| id)
    }
}

fn voice(dictation: Dictation) -> VoiceStatus {
    VoiceStatus {
        runtime: RuntimeStatus {
            platform_supported: true,
            runtime_ready: true,
            model_ready: true,
        },
        runtime_version: "1.9.5".into(),
        model_name: "Whisper large-v3-turbo".into(),
        model_bytes: 574_041_195,
        setup: None,
        setup_error: None,
        settings: VoiceSettings {
            push_to_talk: true,
            hotkey: Hotkey::default(),
            ..VoiceSettings::default()
        },
        listening: true,
        hotkey_error: None,
        dictation,
    }
}

impl AppModel {
    pub(crate) fn open_notes_shot(&mut self, shot: Shot, cx: &mut Context<Self>) {
        if shot == Shot::Wall && crate::workspace_v4::shots::used_by_hand() {
            // The rail leads to the Workspace, which has its demonstration too.
            self.open_workspace_shot(crate::workspace_v4::shots::Shot::Demo, cx);
        }
        self.agent_dock.mode = Some(crate::agent_dock::DockMode::Strip);
        self.voice_status = Some(voice(Dictation::Idle));
        if shot == Shot::FromHome {
            self.seed_home_demo(false, cx);
            self.seed_notes_demo(false, cx);
            self.select_view(AppView::Home, cx);
            self.derive_home();
            return;
        }
        self.seed_notes_demo(shot == Shot::Large, cx);
        self.select_view(AppView::Notes, cx);
        self.notes.arrived = None;
        self.notes.selected = None;
        match shot {
            Shot::Page => self.open_note("n1", cx),
            Shot::Refined => {
                self.open_note("n1", cx);
                super::demo::refine_now(
                    self,
                    "n1",
                    "Join the Ctrl problem with the scroll one",
                    cx,
                );
            }
            Shot::Review => self.start_review(cx),
            Shot::ReviewMoved => {
                self.start_review(cx);
                self.notes_action(NotesAction::Decide(Verdict::Keep), cx);
            }
            Shot::ReviewDone => {
                self.start_review(cx);
                for verdict in [
                    Verdict::Keep,
                    Verdict::Pin,
                    Verdict::Archive,
                    Verdict::Keep,
                    Verdict::Keep,
                ] {
                    self.notes_action(NotesAction::Decide(verdict), cx);
                    // The next card only takes a decision once this one has left.
                    self.settle_review(cx);
                }
            }
            Shot::ReviewDelete => {
                self.start_review(cx);
                self.notes_action(NotesAction::Decide(Verdict::Delete), cx);
            }
            Shot::Filtered => {
                self.notes_action(NotesAction::ToggleTag(NoteTag::UiUx), cx);
            }
            Shot::Project => {
                self.filter_notes(Some("proj-store".into()), cx);
                self.notes.refiltered = None;
            }
            Shot::Archived => {
                self.notes.archived_open = true;
                self.notes.selected = Some("n12".into());
                self.refresh_notes(cx);
            }
            Shot::Empty => {
                let mut snapshot = self.notes.snapshot.clone();
                snapshot.notes.clear();
                snapshot.features.clear();
                self.take_notes(snapshot, cx);
            }
            Shot::Unread => {
                self.notes.snapshot = Default::default();
                self.notes.loaded = false;
                self.notes.error = Some("The database is in use by another program.".into());
            }
            Shot::Search => {
                self.notes
                    .search
                    .clone()
                    .update(cx, |input, cx| input.set_value("zoom", cx));
                self.notes.query = "zoom".into();
                self.notes.search_open = true;
            }
            Shot::Capture => {
                self.notes.capture.clone().update(cx, |input, cx| {
                    input.set_value(
                        "terminal shows the token when a command fails, GITHUB_TOKEN=ghp_\
                         0123456789abcdefghijklmnopqrstuvwxyz",
                        cx,
                    );
                });
                self.notes_action(NotesAction::Capture, cx);
            }
            Shot::Draft => {
                self.notes.capture.clone().update(cx, |input, cx| {
                    input.set_value(
                        "when the panel is open and the window is narrow, the wall goes down to \
                         one column and the cards get huge;\nmaybe the minimum of 250 px should \
                         hold only up to 1280 wide, and below that the cards could be more \
                         compact, without the summary, so that more of them fit",
                        cx,
                    );
                });
            }
            Shot::Failed => self.open_note("n4", cx),
            Shot::Delete => {
                self.open_note("n11", cx);
                self.notes_action(NotesAction::ArmDelete("n11".into()), cx);
                self.notes.raw_open = true;
                self.notes
                    .page_scroll
                    .set_offset(gpui::point(gpui::px(0.0), gpui::px(-400.0)));
            }
            Shot::Scribe => {
                self.notes.selected = Some("n1".into());
                self.notes.panel_tab = PanelTab::Scribe;
                self.refresh_notes(cx);
            }
            Shot::NoPanel => {
                self.navigation.update(cx, |navigation, _| {
                    navigation.context_rail_collapsed = true;
                });
            }
            Shot::Recording => {
                self.voice_status = Some(voice(Dictation::Recording));
            }
            Shot::Transcribing => {
                self.voice_status = Some(voice(Dictation::Transcribing));
            }
            Shot::Feature => self.open_note("n10", cx),
            Shot::Forge => {
                self.seed_forge_demo(false, cx);
                self.select_view(AppView::Notes, cx);
                self.notes_action(NotesAction::StartFeature("n1".into()), cx);
            }
            Shot::Wall | Shot::Large | Shot::FromHome | Shot::Real => {}
        }
        // The card that grows does not: the capture is of the page at rest.
        self.notes.zoom = None;
        if let Some(review) = &mut self.notes.review {
            let past = std::time::Instant::now() - std::time::Duration::from_secs(5);
            review.opened = past;
            review.entered = past;
        }
        cx.notify();
    }

    /// What depends on the size of the screen, known after the first frame.
    pub(crate) fn place_notes_shot(
        &mut self,
        shot: Shot,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if shot == Shot::FromHome {
            // The ideas line is in "Since yesterday", below the fold.
            let down = self.home_v4.scroll.max_offset().height;
            self.home_v4
                .scroll
                .set_offset(gpui::point(gpui::px(0.0), -down));
            let line = self
                .home_v4
                .lines
                .iter()
                .find(|line| line.id.starts_with("ideas:"))
                .map(|line| line.id.clone());
            self.pick_on_home(line.map(crate::home_v4::Picked::Line), cx);
        }
        if shot == Shot::Archived {
            let rows = self.notes.rows.len();
            self.notes.wall.scroll_to(gpui::ListOffset {
                item_ix: rows.saturating_sub(1),
                offset_in_item: gpui::px(0.0),
            });
            cx.notify();
        }
    }
}
