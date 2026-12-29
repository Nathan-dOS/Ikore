//! Minimal functional GPUI views for Sky (`FD7`, `4-Q22`, `4-Q98`–`4-Q101`).
//!
//! All user-facing copy is in plain English. Zero Sky business logic lives here: every action
//! invokes methods on [`AppModel`] backed by [`crate::sky::SkyBackend`].

use gpui::{
    AnyElement, Context, Focusable, FontWeight, IntoElement, SharedString, div, prelude::*, px,
};
use ikore_core::sky_ui::{
    SKY_COMPANION_NO_STAR_MESSAGE, SKY_EXECUTION_HOLDS_FILES_MESSAGE, SKY_INITIAL_ENGLISH_NOTICE,
    SkyApproveDuplicateStarIdRequest, SkyBlockedJournalView, SkyBranchSwitchPreviewView,
    SkyConflictSide, SkyConstellationConflictView, SkyDirtyWorktreeAction, SkyDuplicateStarIdView,
    SkyGitImportReportView, SkyHumanEditAction, SkyHumanEditNoticeView, SkyJournalAction,
    SkyPublicationReceiptView, SkyResolveJournalRequest, SkyRevertHumanEditRequest,
    SkyStarMetadataConflictView,
};

use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::appearance::profiles;
use crate::icons::Icon;
use crate::sheet::Node;
use crate::sky::BranchChoice;
use crate::theme;
use crate::widgets::{ButtonVariant, btn, small_btn, small_icon_button};

/// Persistent, non-modal red banner shown on second distinct human-edit failure auto-revert
/// (`HE-R08`, `4-Q96`, `4-Q99`). Never opens the file automatically; offers `[Open]`.
pub(crate) fn persistent_red_banner(
    model: &AppModel,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let banners: Vec<SkyHumanEditNoticeView> = model
        .sky
        .persistent_red_banners()
        .into_iter()
        .cloned()
        .collect();
    if banners.is_empty() {
        return None;
    }
    Some(
        div()
            .id("sky-red-banner-strip")
            .debug_selector(|| "sky-red-banner-strip".into())
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_1()
            .children(banners.into_iter().map(|banner| {
                let id = banner.notice_id;
                let selector = format!("sky-persistent-red-banner:{id}");
                let open_path = banner.workspace_relative_path.clone();
                let open_lines = banner.editor_error_lines.clone();
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .w_full()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .card_corners()
                    .border_1()
                    .border_color(theme::danger())
                    .frame()
                    .bg(theme::danger_soft())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .text_color(theme::danger())
                            .child(
                                div()
                                    .font_weight(theme::strong())
                                    .child(banner.constellation_path.clone()),
                            )
                            .child(div().child(banner.plain_english_summary.clone())),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(btn(
                                format!("sky-red-banner-open:{id}"),
                                "Open",
                                ButtonVariant::Secondary,
                                true,
                                cx,
                                move |m, cx| {
                                    m.open_sky_constellation_file(
                                        open_path.clone(),
                                        open_lines.clone(),
                                        cx,
                                    );
                                },
                            ))
                            .child(btn(
                                format!("sky-red-banner-dismiss:{id}"),
                                "Dismiss",
                                ButtonVariant::Ghost,
                                true,
                                cx,
                                move |m, cx| m.dismiss_sky_human_edit_notice(id, cx),
                            )),
                    )
            }))
            .into_any_element(),
    )
}

/// Interactive Sky notification cards rendered inside the existing notification history panel
/// and inside the Sky Vault section (`4-Q96`, `4-Q99`, `4-Q100`).
pub(crate) fn actionable_notice_cards(
    model: &AppModel,
    id_prefix: &str,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let mut cards = Vec::new();
    let busy = model.sky.busy;
    for notice in model.sky.human_edit_notices() {
        cards.push(human_edit_notice_card(notice, id_prefix, busy, cx));
    }
    for report in model.sky.git_import_reports() {
        cards.push(git_import_report_card(report, id_prefix, busy, cx));
    }
    cards
}

/// One thing the files of the Sky wait for: what it is, in the colour of how much it matters.
/// What happened and what to do about it come under its name.
fn ask(
    selector: String,
    ink: gpui::Rgba,
    title: impl Into<SharedString>,
    dismiss: Option<AnyElement>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .p(px(10.0))
        .rounded(px(9.0))
        .card_corners()
        .border_1()
        .border_color(theme::border())
        .frame()
        .bg(theme::surface_raised())
        .flex()
        .flex_col()
        .gap(px(7.0))
        .text_size(px(12.5))
        .line_height(gpui::relative(1.45))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().size(px(7.0)).flex_shrink_0().rounded_full().bg(ink))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(theme::strong())
                        .child(title.into()),
                )
                .children(dismiss.map(|dismiss| div().my(px(-4.0)).child(dismiss))),
        )
}

fn told(text: impl Into<SharedString>) -> gpui::Div {
    div().text_color(theme::text()).child(text.into())
}

fn aside(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(px(12.0))
        .text_color(theme::text_muted())
        .child(text.into())
}

/// An id or a path, on one line.
fn code(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .min_w_0()
        .truncate()
        .font_family(theme::code_font())
        .text_size(px(11.5))
        .child(text.into())
}

fn choices() -> gpui::Div {
    div().flex().flex_wrap().items_center().gap(px(6.0))
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn human_edit_notice_card(
    notice: &SkyHumanEditNoticeView,
    prefix: &str,
    busy: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let id = notice.notice_id;
    let undone = notice.persistent_red_banner;
    let file = file_name(&notice.constellation_path);
    let (ink, title) = if undone {
        (theme::danger(), format!("Your edit of {file} was undone"))
    } else {
        (theme::warning(), format!("Your edit of {file}"))
    };
    let dismiss = small_icon_button(
        format!("{prefix}-sky-he-dismiss:{id}"),
        Icon::X,
        "Dismiss",
        true,
        cx,
        move |m, _, cx| m.dismiss_sky_human_edit_notice(id, cx),
    );
    let mut card = ask(
        format!("{prefix}-sky-he-notice:{id}"),
        ink,
        title,
        Some(dismiss),
    )
    .child(told(notice.plain_english_summary.clone()));

    if notice.include_first_time_orientation_card
        && let Some(ref card_text) = notice.orientation_card_text
    {
        let card_sel = format!("{prefix}-sky-orientation-card:{id}");
        card = card.child(
            aside(format!("How a Star works: {card_text}"))
                .debug_selector(move || card_sel.clone())
                .pl(px(9.0))
                .border_l_2()
                .border_color(theme::accent()),
        );
    }

    let star_id = notice
        .primary_star_id
        .clone()
        .or_else(|| notice.affected_stars.first().cloned())
        .unwrap_or_default();
    let mut actions = choices();
    for &action in &notice.actions {
        let button = match action {
            SkyHumanEditAction::OpenFile | SkyHumanEditAction::Open => {
                let ws_path = notice.workspace_relative_path.clone();
                let err_lines = notice.editor_error_lines.clone();
                small_btn(
                    format!("{prefix}-sky-he-open:{id}"),
                    "Open the file",
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    move |m, _, cx| {
                        m.open_sky_constellation_file(ws_path.clone(), err_lines.clone(), cx)
                    },
                )
            }
            SkyHumanEditAction::FixWithCompanion => {
                let con_path = notice.constellation_path.clone();
                let star_id = star_id.clone();
                let err_code = notice.primary_error_code.clone();
                small_btn(
                    format!("{prefix}-sky-he-fix:{id}"),
                    "Fix with Companion",
                    ButtonVariant::Tinted,
                    !busy && !star_id.is_empty(),
                    cx,
                    move |m, _, cx| {
                        m.start_sky_companion_fix(
                            con_path.clone(),
                            star_id.clone(),
                            err_code.clone(),
                            cx,
                        );
                    },
                )
            }
            SkyHumanEditAction::Revert => {
                let request = SkyRevertHumanEditRequest {
                    constellation_path: notice.constellation_path.clone(),
                    star_id: star_id.clone(),
                    incident_revision_hash: notice.incident_revision_hash.clone(),
                };
                small_btn(
                    format!("{prefix}-sky-he-revert:{id}"),
                    "Revert",
                    ButtonVariant::Ghost,
                    !busy && !star_id.is_empty(),
                    cx,
                    move |m, _, cx| m.revert_sky_human_edit(request.clone(), cx),
                )
            }
        };
        actions = actions.child(button);
    }
    card.child(actions).into_any_element()
}

fn git_import_report_card(
    report: &SkyGitImportReportView,
    prefix: &str,
    busy: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let seq = report.generation_seq;
    let count = report.quarantined_stars.len();
    let mut origin = format!("By {}", report.git_author);
    if !report.declared_publication_ids.is_empty() {
        origin.push_str(&format!(
            " · publication {}",
            report.declared_publication_ids.join(", ")
        ));
    }
    let first_star = report
        .quarantined_stars
        .first()
        .cloned()
        .unwrap_or_default();
    let open_ws = report
        .quarantined_star_paths
        .first()
        .map(|(_, path)| path.clone())
        .unwrap_or_default();
    let first_con_path = open_ws
        .strip_prefix("observatory/")
        .unwrap_or(&open_ws)
        .to_owned();
    ask(
        format!("{prefix}-sky-git-import:{seq}"),
        theme::warning(),
        if count == 1 {
            "1 Star from git was set aside".to_owned()
        } else {
            format!("{count} Stars from git were set aside")
        },
        None,
    )
    .child(told(report.notice_message.clone()))
    .child(aside(origin))
    .child(code(report.quarantined_stars.join(", ")).text_color(theme::text_subtle()))
    .child(
        choices()
            .child(small_btn(
                format!("{prefix}-sky-git-open:{seq}"),
                "Open the file",
                ButtonVariant::Secondary,
                !open_ws.is_empty(),
                cx,
                move |m, _, cx| m.open_sky_constellation_file(open_ws.clone(), Vec::new(), cx),
            ))
            .child(small_btn(
                format!("{prefix}-sky-git-fix:{seq}"),
                "Fix with Companion",
                ButtonVariant::Tinted,
                !busy && !first_star.is_empty() && !first_con_path.is_empty(),
                cx,
                move |m, _, cx| {
                    m.start_sky_companion_fix(first_con_path.clone(), first_star.clone(), None, cx);
                },
            ))
            .child(small_btn(
                format!("{prefix}-sky-git-keep:{seq}"),
                "Leave aside",
                ButtonVariant::Ghost,
                true,
                cx,
                move |m, _, cx| m.keep_sky_git_import_quarantined(seq, cx),
            )),
    )
    .into_any_element()
}

/// What the files of the Sky wait for the developer to decide, for the panel of the Observatory
/// (`4-Q22`, `4-Q98`–`4-Q101`). Empty when nothing does.
pub(crate) fn attention(model: &AppModel, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let busy = model.sky.busy;
    let mut cards = Vec::new();
    if let Some(error) = &model.sky.error {
        cards.push(
            div()
                .debug_selector(|| "sky-error-banner".into())
                .text_size(px(12.5))
                .text_color(theme::danger())
                .child(error.clone())
                .into_any_element(),
        );
    }
    cards.extend(actionable_notice_cards(model, "vault", cx));
    let Some(overview) = &model.sky.overview else {
        return cards;
    };
    if !overview.is_git_repo {
        cards.push(
            div()
                .debug_selector(|| "sky-non-git-note".into())
                .text_size(px(12.5))
                .text_color(theme::text_muted())
                .child("This folder is not a Git repository, so it has no branches and no history.")
                .into_any_element(),
        );
    }
    // `4-Q22`: only "Keep current files" and "Restore previous version".
    cards.extend(
        overview
            .blocked_journals
            .iter()
            .map(|journal| blocked_journal_card(journal, busy, cx)),
    );
    if !overview.constellation_conflicts.is_empty()
        || !overview.star_metadata_conflicts.is_empty()
        || !overview.duplicate_star_ids.is_empty()
    {
        cards.push(conflicts_and_duplicates_panel(
            model,
            &overview.constellation_conflicts,
            &overview.star_metadata_conflicts,
            &overview.duplicate_star_ids,
            model.sky.conflict_error.as_deref(),
            busy,
            cx,
        ));
    }
    if !overview.unbound_receipts.is_empty() {
        cards.push(unbound_receipts_panel(
            &overview.unbound_receipts,
            model.sky.copied_trailer_id.as_deref(),
            cx,
        ));
    }
    cards
}

/// Renders one blocked recovery journal (`4-Q22`): distinguishes Project vs Nebula, lists every
/// target with its disk state, and presents ONLY `[Keep current files]` and
/// `[Restore previous version]` (never a button to complete the publication).
fn blocked_journal_card(
    journal: &SkyBlockedJournalView,
    busy: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let keep_req = SkyResolveJournalRequest {
        observatory_root: journal.observatory_root.clone(),
        tx_id: journal.tx_id.clone(),
        action: SkyJournalAction::KeepCurrentFiles,
        is_nebula: journal.is_nebula,
    };
    let restore_req = SkyResolveJournalRequest {
        observatory_root: journal.observatory_root.clone(),
        tx_id: journal.tx_id.clone(),
        action: SkyJournalAction::RestorePreviousVersion,
        is_nebula: journal.is_nebula,
    };
    let place = if journal.is_nebula {
        journal.scope_label.clone()
    } else {
        "this project".to_owned()
    };
    ask(
        format!("sky-journal:{}", journal.tx_id),
        theme::warning(),
        "A write of the Sky was interrupted",
        None,
    )
    .child(told(journal.blocked_reason.clone()))
    .children(journal.targets.iter().map(|target| {
        div().child(code(target.display_path.clone())).child(
            aside(target.disk_state_label.clone()).when(target.is_third_revision, |state| {
                state.text_color(theme::words(theme::warning()))
            }),
        )
    }))
    .child(aside(format!("In {place}. Choose what stays on the disk.")))
    .child(
        choices()
            .child(small_btn(
                format!("sky-journal-keep:{}", journal.tx_id),
                "Keep current files",
                ButtonVariant::Secondary,
                !busy,
                cx,
                move |m, _, cx| m.resolve_sky_blocked_journal(keep_req.clone(), cx),
            ))
            .child(small_btn(
                format!("sky-journal-restore:{}", journal.tx_id),
                "Restore previous version",
                ButtonVariant::Secondary,
                !busy && journal.can_restore_previous,
                cx,
                move |m, _, cx| m.resolve_sky_blocked_journal(restore_req.clone(), cx),
            )),
    )
    .into_any_element()
}

/// Publications that no commit names yet.
fn unbound_receipts_panel(
    receipts: &[SkyPublicationReceiptView],
    copied_id: Option<&str>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    ask(
        "sky-unbound-receipts".into(),
        theme::text_subtle(),
        if receipts.len() == 1 {
            "1 change of the Sky is in no commit".to_owned()
        } else {
            format!("{} changes of the Sky are in no commit", receipts.len())
        },
        None,
    )
    .child(aside(
        "Put the line of each one in the message of the commit that takes it.",
    ))
    .children(receipts.iter().map(|receipt| {
        let pub_id = receipt.publication_id.clone();
        let copied = copied_id == Some(pub_id.as_str());
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(code(receipt.paths.join(", ")))
                    .child(
                        aside(format!("on {}", receipt.branch_ref))
                            .truncate()
                            .text_color(theme::text_subtle()),
                    ),
            )
            .child(
                small_btn(
                    format!("sky-copy-trailer:{pub_id}"),
                    if copied { "Copied" } else { "Copy the line" },
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    move |m, _, cx| m.copy_sky_publication_trailer(pub_id.clone(), cx),
                )
                .flex_shrink_0(),
            )
    }))
    .into_any_element()
}

/// One of the two sides of a conflict, with its words.
fn side(name: &str, words: &str) -> gpui::Div {
    div()
        .flex()
        .gap(px(8.0))
        .child(
            aside(name.to_owned())
                .w(px(40.0))
                .flex_shrink_0()
                .text_color(theme::text_subtle()),
        )
        .child(aside(words.to_owned()).flex_1().min_w_0().line_clamp(4))
}

/// Merge conflicts (per Constellation and per Star metadata) and duplicate Star ID approval
/// (`4-Q101`, `BS-R10`, `BS-R11`, `BS-R15`).
fn conflicts_and_duplicates_panel(
    model: &AppModel,
    constellation_conflicts: &[SkyConstellationConflictView],
    metadata_conflicts: &[SkyStarMetadataConflictView],
    duplicates: &[SkyDuplicateStarIdView],
    conflict_error: Option<&str>,
    busy: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let mut all: Vec<AnyElement> = Vec::new();
    if let Some(error) = conflict_error {
        all.push(
            div()
                .debug_selector(|| "sky-conflict-error".into())
                .text_size(px(12.5))
                .text_color(theme::danger())
                .child(error.to_owned())
                .into_any_element(),
        );
    }
    for conflict in constellation_conflicts {
        let path = conflict.constellation_path.clone();
        let chosen = model
            .sky
            .conflict_choices
            .get(&path)
            .cloned()
            .unwrap_or_default();
        let ready = !conflict.stars.is_empty()
            && conflict
                .stars
                .iter()
                .all(|star| chosen.contains_key(&star.star_id));
        let stars = conflict.stars.iter().map(|star| {
            let mine = chosen.get(&star.star_id).copied();
            let mut pick = |name: &'static str, id: &str, of: SkyConflictSide| {
                let (path, star) = (path.clone(), star.star_id.clone());
                small_btn(
                    format!("sky-conflict-{id}:{path}:{star}"),
                    name,
                    if mine == Some(of) {
                        ButtonVariant::Tinted
                    } else {
                        ButtonVariant::Secondary
                    },
                    !busy,
                    cx,
                    move |m, _, cx| {
                        m.set_sky_conflict_choice(path.clone(), star.clone(), of, cx);
                    },
                )
            };
            let ours = pick("Ours", "ours", SkyConflictSide::Ours);
            let theirs = pick("Theirs", "theirs", SkyConflictSide::Theirs);
            div()
                .pt(px(7.0))
                .divider(Side::Top)
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            code(star.star_id.clone())
                                .flex_1()
                                .text_color(theme::text_subtle()),
                        )
                        .child(ours)
                        .child(theirs),
                )
                .child(side(
                    "Ours",
                    star.ours_callout.as_deref().unwrap_or("Deleted"),
                ))
                .child(side(
                    "Theirs",
                    star.theirs_callout.as_deref().unwrap_or("Deleted"),
                ))
        });
        let stars: Vec<_> = stars.collect();
        let apply = path.clone();
        all.push(
            ask(
                format!("sky-con-conflict:{path}"),
                theme::danger(),
                format!("Two versions of {}", file_name(&path)),
                None,
            )
            .children(stars)
            .child(choices().child(small_btn(
                format!("sky-conflict-resolve:{path}"),
                "Keep what I chose",
                ButtonVariant::Primary,
                !busy && ready,
                cx,
                move |m, _, cx| m.resolve_sky_constellation_conflict(apply.clone(), cx),
            )))
            .into_any_element(),
        );
    }
    for meta in metadata_conflicts {
        let mut keep = |name: &'static str, id: &str, of: SkyConflictSide| {
            let star = meta.star_id.clone();
            small_btn(
                format!("sky-meta-{id}:{star}"),
                name,
                ButtonVariant::Secondary,
                !busy,
                cx,
                move |m, _, cx| m.resolve_sky_star_metadata_conflict(star.clone(), of, cx),
            )
        };
        let ours = keep("Keep ours", "ours", SkyConflictSide::Ours);
        let theirs = keep("Keep theirs", "theirs", SkyConflictSide::Theirs);
        all.push(
            ask(
                format!("sky-meta-conflict:{}", meta.star_id),
                theme::danger(),
                "Two versions of what is kept about a Star",
                None,
            )
            .child(code(meta.star_id.clone()).text_color(theme::text_subtle()))
            .child(side("Ours", &meta.ours_summary))
            .child(side("Theirs", &meta.theirs_summary))
            .child(choices().child(ours).child(theirs))
            .into_any_element(),
        );
    }
    for dup in duplicates {
        let request = SkyApproveDuplicateStarIdRequest {
            constellation_path: dup.constellation_path.clone(),
            duplicate_star_id: dup.duplicate_star_id.clone(),
            occurrence_index: dup.occurrence_index,
            approved_new_star_id: dup.proposed_new_star_id.clone(),
        };
        let id = format!(
            "{}:{}:{}",
            dup.duplicate_star_id, dup.constellation_path, dup.occurrence_index
        );
        all.push(
            ask(
                format!("sky-dup:{id}"),
                theme::warning(),
                "Two Stars have the same ID",
                None,
            )
            .child(code(dup.constellation_path.clone()))
            .child(side("Now", &dup.duplicate_star_id))
            .child(side("New", &dup.proposed_new_star_id))
            .child(choices().child(small_btn(
                format!("sky-approve-dup:{id}"),
                "Use the new ID",
                ButtonVariant::Primary,
                !busy,
                cx,
                move |m, _, cx| m.approve_sky_duplicate_star_id(request.clone(), cx),
            )))
            .into_any_element(),
        );
    }
    div()
        .id("sky-conflicts-panel")
        .debug_selector(|| "sky-conflicts-panel".into())
        .flex()
        .flex_col()
        .gap(px(8.0))
        .children(all)
        .into_any_element()
}

/// Legacy header branch selector pill superseded by `shell::top_breadcrumb_line` (`N304`, `R144`).
#[allow(dead_code)]
pub(crate) fn branch_selector_pill(
    model: &AppModel,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    if !model.sky.is_git_repo() {
        return None;
    }
    let current = model.sky.current_branch().unwrap_or("HEAD").to_owned();
    Some(
        div()
            .id("sky-branch-selector")
            .debug_selector(|| "sky-branch-selector".into())
            .flex_shrink_0()
            .px_2()
            .py_0p5()
            .rounded_md()
            .border_1()
            .border_color(theme::border())
            .bg(theme::surface())
            .text_xs()
            .font_family(theme::code_font())
            .text_color(theme::text())
            .cursor_pointer()
            .hover(|s| s.bg(theme::surface_hover()))
            .on_click(cx.listener(|m, _, _, cx| m.toggle_sky_branch_dropdown(cx)))
            .child(format!("⎇ {current}"))
            .into_any_element(),
    )
}

/// The menu of branches and the preview that comes before a switch (`4-Q101`).
pub(crate) fn branch_switcher_overlay(
    model: &mut AppModel,
    window: &mut gpui::Window,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let switcher = &mut model.sky.branch_switcher;
    let field = switcher.new_branch_input.clone();
    if switcher.dropdown_open {
        if std::mem::take(&mut switcher.takes_focus)
            && let Some(field) = &field
        {
            switcher.return_focus = window.focused(cx);
            field.read(cx).focus_handle(cx).focus(window);
        }
    } else if let Some(back) = switcher.return_focus.take()
        && field.is_some_and(|field| field.read(cx).focus_handle(cx).is_focused(window))
    {
        back.focus(window);
    }
    let model = &*model;
    let switcher = &model.sky.branch_switcher;
    if let Some(preview) = &switcher.preview {
        return Some(branch_preview(model, preview, cx));
    }
    if let Some(refusal) = &switcher.preview_refusal {
        return Some(branch_dialog(
            "sky-branch-refusal-modal",
            "This branch cannot open now",
            vec![words(refusal.clone(), theme::text()).into_any_element()],
            vec![small_btn(
                "sky-branch-refusal-close",
                "Close",
                ButtonVariant::Secondary,
                true,
                cx,
                |m, _, cx| m.cancel_sky_branch_switch(cx),
            )],
        ));
    }
    if !switcher.dropdown_open {
        return None;
    }
    Some(branch_menu(model, cx))
}

/// The branches on their line: one field finds them, or names a new one.
fn branch_menu(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let switcher = &model.sky.branch_switcher;
    let current = switcher
        .inventory
        .as_ref()
        .map(|inventory| inventory.current_branch.clone());
    let choices = switcher.choices();
    let mut list = div()
        .id("sky-branch-list")
        .min_h_0()
        .max_h(px(340.0))
        .overflow_y_scroll()
        .pb(px(6.0))
        .flex()
        .flex_col();
    let kind = |choice: &BranchChoice| match choice {
        BranchChoice::Local(_) => "Your branches",
        BranchChoice::Remote(_) => "On the remote",
        BranchChoice::Create(_) => "New branch",
    };
    for (index, choice) in choices.iter().enumerate() {
        let group = kind(choice);
        let first = index == 0 || kind(&choices[index - 1]) != group;
        let last = choices
            .get(index + 1)
            .is_none_or(|next| kind(next) != group);
        if first {
            list = list.child(crate::sheet::group(group));
        }
        let lit = index == switcher.cursor;
        list = list.child(branch_row(
            choice,
            current.as_deref(),
            (first, last),
            lit,
            cx,
        ));
    }
    if choices.is_empty() {
        let text = if switcher.loading {
            "Reading the branches…"
        } else {
            "Type a name to create a branch."
        };
        list = list.child(
            words(text, theme::text_muted())
                .px(px(16.0))
                .pt(px(12.0))
                .pb(px(8.0)),
        );
    }
    let anchor = switcher.anchor.get();
    let measured = anchor.size.width > px(0.0);
    let (left, top) = if measured {
        (anchor.left() - px(14.0), anchor.bottom() + px(8.0))
    } else {
        (px(120.0), crate::sizing::HEADER_HEIGHT + px(4.0))
    };
    let sheet =
        crate::sheet::look(div())
            .debug_selector(|| "sky-branch-dropdown".into())
            .w(px(340.0))
            .overflow_hidden()
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down_out(cx.listener(|m, _, _, cx| {
                m.close_sky_branch_dropdown(cx);
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(|m, event: &gpui::KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => m.close_sky_branch_dropdown(cx),
                    "down" => m.step_sky_branch_cursor(1, cx),
                    "up" => m.step_sky_branch_cursor(-1, cx),
                    "enter" => m.take_sky_branch_at_cursor(cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .h(px(44.0))
                    .pl(px(29.0))
                    .pr(px(6.0))
                    .flex()
                    .items_center()
                    .divider(Side::Bottom)
                    .child(div().absolute().left(px(14.0)).top(px(14.5)).child(
                        crate::widgets::icon(Icon::Search, px(14.0), theme::text_subtle()),
                    ))
                    .children(switcher.new_branch_input.clone()),
            )
            .when_some(switcher.new_branch_error.clone(), |sheet, error| {
                sheet.child(
                    words(error, theme::danger())
                        .debug_selector(|| "sky-new-branch-error".into())
                        .px(px(16.0))
                        .pt(px(10.0)),
                )
            })
            .child(list)
            .child(crate::sheet::keys(&[
                ("↑ ↓", "choose"),
                ("Enter", "open"),
                ("Esc", "close"),
            ]));
    gpui::deferred(
        div()
            .absolute()
            .top(top)
            .left(left)
            .child(crate::sheet::arrive("sky-branch-arrives", sheet)),
    )
    .with_priority(22)
    .into_any_element()
}

fn branch_row(
    choice: &BranchChoice,
    current: Option<&str>,
    ends: (bool, bool),
    lit: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let (id, name, node) = match choice {
        BranchChoice::Local(name) if current == Some(name.as_str()) => {
            (format!("sky-branch-local:{name}"), name, Node::Current)
        }
        BranchChoice::Local(name) => (format!("sky-branch-local:{name}"), name, Node::Choice),
        BranchChoice::Remote(name) => (format!("sky-branch-remote:{name}"), name, Node::Choice),
        BranchChoice::Create(name) => ("sky-branch-create".to_owned(), name, Node::New),
    };
    let here = node == Node::Current;
    let new = node == Node::New;
    let look_at = (matches!(choice, BranchChoice::Local(_)) && !here).then(|| name.clone());
    let taken = choice.clone();
    let group = SharedString::from(id.clone());
    crate::sheet::row(id, node, ends, lit)
        .on_click(cx.listener(move |m, _, _, cx| m.take_sky_branch(taken.clone(), cx)))
        .child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .text_size(px(13.0))
                .when(here, |name| name.font_weight(FontWeight::MEDIUM))
                .text_color(if here || new || lit {
                    theme::text()
                } else {
                    theme::text_muted()
                })
                .truncate()
                .child(name.clone()),
        )
        .when(here || new, |row| {
            let what = match current {
                _ if here => "current".to_owned(),
                Some(current) => format!("from {current}"),
                None => "create".to_owned(),
            };
            row.child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .max_w(px(130.0))
                    .truncate()
                    .text_size(px(11.5))
                    .text_color(theme::text_subtle())
                    .child(what),
            )
        })
        .when_some(look_at, |row, branch| {
            row.child(
                div()
                    .id(SharedString::from(format!("sky-branch-look:{branch}")))
                    .relative()
                    .flex_shrink_0()
                    .size(px(24.0))
                    .rounded(px(7.0))
                    .control_corners()
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(if lit { 1.0 } else { 0.0 })
                    .group_hover(group, |eye| eye.opacity(1.0))
                    .hover(|eye| eye.bg(theme::border_strong()))
                    .tooltip(crate::widgets::text_tooltip(
                        "Look at it without leaving your branch",
                    ))
                    .on_click(cx.listener(move |m, _, window, cx| {
                        cx.stop_propagation();
                        m.close_sky_branch_dropdown(cx);
                        m.dispatch_ui_command(
                            crate::shell_commands::UiCommand::InspectBranch(Some(branch.clone())),
                            "branch-menu",
                            window,
                            cx,
                        );
                    }))
                    .child(crate::widgets::icon(
                        Icon::Eye,
                        px(14.0),
                        theme::text_muted(),
                    )),
            )
        })
        .into_any_element()
}

fn words(text: impl Into<SharedString>, ink: gpui::Rgba) -> gpui::Div {
    div().text_size(px(13.0)).text_color(ink).child(text.into())
}

/// A question about a branch, over everything else.
fn branch_dialog(
    selector: &'static str,
    title: impl Into<SharedString>,
    body: Vec<AnyElement>,
    actions: Vec<gpui::Stateful<gpui::Div>>,
) -> AnyElement {
    gpui::deferred(
        div()
            .id(selector)
            .debug_selector(move || selector.into())
            .absolute()
            .inset_0()
            .bg(theme::scrim())
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .child(
                crate::sheet::look(div())
                    .w(px(440.0))
                    .p(px(20.0))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(theme::strong())
                            .text_color(theme::text())
                            .child(title.into()),
                    )
                    .children(body)
                    .child(
                        div()
                            .pt(px(2.0))
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap(px(8.0))
                            .children(actions),
                    ),
            ),
    )
    .with_priority(25)
    .into_any_element()
}

fn branch_preview(
    model: &AppModel,
    preview: &SkyBranchSwitchPreviewView,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let switcher = &model.sky.branch_switcher;
    let (dirty, stash, idle) = (
        preview.dirty_worktree,
        preview.stash_allowed,
        !switcher.switching,
    );
    // Where you are and where you go, on the line the menu draws.
    let step =
        |name: &str, node, ends| {
            div()
                .relative()
                .h(px(crate::sheet::ROW_HEIGHT))
                .pl(px(24.0))
                .flex()
                .items_center()
                .child(div().absolute().top_0().bottom_0().left(px(-14.0)).child(
                    crate::sheet::node(node, ends == (true, false), ends == (false, true)),
                ))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.0))
                        .text_color(if node == Node::Current {
                            theme::text()
                        } else {
                            theme::text_muted()
                        })
                        .child(name.to_owned()),
                )
        };
    let mut body = vec![
        div()
            .flex()
            .flex_col()
            .child(step(&preview.source_branch, Node::Choice, (true, false)))
            .child(step(&preview.target_branch, Node::Current, (false, true)))
            .into_any_element(),
        words(preview.summary_message.clone(), theme::text_muted())
            .debug_selector(|| "sky-branch-preview-summary".into())
            .into_any_element(),
    ];
    let v4 = profiles::active().is_v4();
    let warning = |selector: &'static str, text: SharedString, ink| {
        let is_warn = ink == theme::warning();
        let bg = if !v4 && is_warn {
            theme::warning_soft()
        } else {
            theme::danger_soft()
        };
        words(text, theme::words(ink))
            .debug_selector(move || selector.into())
            .px(px(12.0))
            .py(px(9.0))
            .rounded(px(9.0))
            .card_corners()
            .bg(bg)
            .into_any_element()
    };
    if let Some(refusal) = &switcher.preview_refusal {
        body.push(warning(
            "sky-branch-preview-refusal",
            refusal.clone().into(),
            theme::danger(),
        ));
    }
    if dirty && !stash {
        body.push(warning(
            "sky-branch-holds-files",
            SKY_EXECUTION_HOLDS_FILES_MESSAGE.into(),
            theme::warning(),
        ));
    }
    let mut actions = vec![small_btn(
        "sky-branch-cancel",
        "Stay here",
        ButtonVariant::Ghost,
        idle,
        cx,
        |m, _, cx| m.cancel_sky_branch_switch(cx),
    )];
    if dirty {
        actions.push(small_btn(
            "sky-branch-commit",
            "Commit",
            ButtonVariant::Secondary,
            idle,
            cx,
            |m, _, cx| m.confirm_sky_branch_switch(Some(SkyDirtyWorktreeAction::Commit), cx),
        ));
        actions.push(small_btn(
            "sky-branch-stash",
            "Stash and switch",
            ButtonVariant::Primary,
            idle && stash,
            cx,
            |m, _, cx| {
                m.confirm_sky_branch_switch(Some(SkyDirtyWorktreeAction::StashAndSwitch), cx);
            },
        ));
    } else {
        actions.push(small_btn(
            "sky-branch-confirm",
            if idle {
                "Switch branch"
            } else {
                "Switching…"
            },
            ButtonVariant::Primary,
            idle,
            cx,
            |m, _, cx| m.confirm_sky_branch_switch(None, cx),
        ));
    }
    branch_dialog(
        "sky-branch-preview-modal",
        format!("Switch to {}?", preview.target_branch),
        body,
        actions,
    )
}

/// Companion Star-fix card rendered inside Chat and the Companion dock (`HE-R06`, `HE-R10`, `4-Q100`).
///
/// The Companion never writes to `observatory/` on its own: `[Apply]` invokes
/// `apply_companion_fix_with_store` explicitly, and edits blocked for secrets hide `[Apply]`
/// while offering `[Open file]`.
pub(crate) fn companion_fix_card(
    model: &AppModel,
    id_prefix: &str,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let pending = model.sky.companion_fix.as_ref()?;
    let ctx = &pending.context;
    let card_selector = if id_prefix == "chat" {
        "sky-companion-fix-card".to_owned()
    } else {
        format!("{id_prefix}-sky-companion-fix-card")
    };
    let apply_selector = if id_prefix == "chat" {
        "sky-companion-fix-apply".to_owned()
    } else {
        format!("{id_prefix}-sky-companion-fix-apply")
    };
    let open_path = ctx.workspace_relative_path.clone();
    let error_lines = model
        .sky
        .editor_error_lines
        .get(&open_path.replace('\\', "/"))
        .cloned()
        .unwrap_or_default();

    let mut card = div()
        .id(SharedString::from(card_selector.clone()))
        .debug_selector(move || card_selector.clone())
        .w_full()
        .flex_shrink_0()
        .p_3()
        .rounded_lg()
        .card_corners()
        .border_1()
        .border_color(if ctx.send_blocked_for_secret {
            theme::danger()
        } else {
            theme::accent()
        })
        .frame()
        .bg(theme::surface_raised())
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .font_weight(theme::strong())
                        .text_color(theme::text())
                        .child(format!(
                            "Fix with Companion · {} ({})",
                            ctx.constellation_path, ctx.star_id
                        )),
                )
                .child(div().flex_shrink_0().child(btn(
                    SharedString::from(format!("{id_prefix}-sky-companion-fix-dismiss")),
                    "Dismiss",
                    ButtonVariant::Ghost,
                    !pending.applying,
                    cx,
                    |m, cx| m.dismiss_pending_sky_companion_fix(cx),
                ))),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme::text())
                .child(ctx.diagnostic.clone()),
        );

    if ctx.send_blocked_for_secret {
        let secret_selector = format!("{id_prefix}-sky-companion-secret-blocked");
        card = card
            .child(
                div()
                    .id(SharedString::from(secret_selector.clone()))
                    .debug_selector(move || secret_selector.clone())
                    .p_2()
                    .rounded_md()
                    .row_corners()
                    .border_1()
                    .border_color(theme::danger())
                    .frame()
                    .bg(theme::danger_soft())
                    .text_xs()
                    .text_color(theme::text())
                    .child(
                        "This edit appears to contain a secret. It was not sent to Companion. Remove the secret directly in the editor.",
                    ),
            )
            .child(
                div().flex().items_center().gap_2().child(btn(
                    SharedString::from(format!("{id_prefix}-sky-companion-open-file")),
                    "Open file",
                    ButtonVariant::Primary,
                    true,
                    cx,
                    move |m, cx| {
                        m.open_sky_constellation_file(
                            open_path.clone(),
                            error_lines.clone(),
                            cx,
                        );
                    },
                )),
            );
        return Some(card.into_any_element());
    }

    if ctx.rule_reminder_only {
        let rule_selector = format!("{id_prefix}-sky-companion-rule-reminder");
        card = card.child(
            div()
                .id(SharedString::from(rule_selector.clone()))
                .debug_selector(move || rule_selector.clone())
                .p_2()
                .rounded_md()
                .row_corners()
                .border_1()
                .border_color(theme::warning())
                .frame()
                .bg(theme::warning_soft())
                .text_xs()
                .text_color(theme::text())
                .child(format!(
                    "Rule reminder only (edit withheld from model): {SKY_INITIAL_ENGLISH_NOTICE}"
                )),
        );
    }

    if !ctx.last_valid_markdown.trim().is_empty() {
        card = card.child(
            div()
                .p_2()
                .rounded_md()
                .row_corners()
                .border_1()
                .border_color(theme::border())
                .frame()
                .bg(theme::canvas())
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_muted())
                        .child("Last valid Star version"),
                )
                .child(
                    div()
                        .text_xs()
                        .font_family(theme::code_font())
                        .text_color(theme::text_muted())
                        .max_h(px(96.0))
                        .overflow_hidden()
                        .child(ctx.last_valid_markdown.clone()),
                ),
        );
    }

    match &pending.status {
        crate::sky::SkyCompanionFixStatus::SecretBlocked => {}
        crate::sky::SkyCompanionFixStatus::CreatingConversation { .. } => {
            let sel = format!("{id_prefix}-sky-companion-waiting");
            card = card.child(
                div()
                    .id(SharedString::from(sel.clone()))
                    .debug_selector(move || sel.clone())
                    .p_2()
                    .rounded_md()
                    .row_corners()
                    .border_1()
                    .border_color(theme::border())
                    .frame()
                    .bg(theme::surface())
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child("Starting a Companion conversation to send the sanitized Star context…"),
            );
        }
        crate::sky::SkyCompanionFixStatus::WaitingForReply { .. } => {
            let sel = format!("{id_prefix}-sky-companion-waiting");
            card = card.child(
                div()
                    .id(SharedString::from(sel.clone()))
                    .debug_selector(move || sel.clone())
                    .p_2()
                    .rounded_md()
                    .row_corners()
                    .border_1()
                    .border_color(theme::accent())
                    .frame()
                    .bg(theme::surface())
                    .text_xs()
                    .text_color(theme::text())
                    .child("Sent sanitized Star context to Companion. Waiting for reply…"),
            );
        }
        crate::sky::SkyCompanionFixStatus::BlockedInComposer { reason, .. } => {
            let sel = format!("{id_prefix}-sky-companion-blocked-composer");
            card = card.child(
                div()
                    .id(SharedString::from(sel.clone()))
                    .debug_selector(move || sel.clone())
                    .p_2()
                    .rounded_md()
                    .row_corners()
                    .border_1()
                    .border_color(theme::warning())
                    .frame()
                    .bg(theme::warning_soft())
                    .text_xs()
                    .text_color(theme::text())
                    .child(format!("{reason} The message is waiting in the composer.")),
            );
        }
        crate::sky::SkyCompanionFixStatus::NoStarInReply { .. } => {
            let sel = format!("{id_prefix}-sky-companion-no-star");
            card = card.child(
                div()
                    .id(SharedString::from(sel.clone()))
                    .debug_selector(move || sel.clone())
                    .p_2()
                    .rounded_md()
                    .row_corners()
                    .border_1()
                    .border_color(theme::warning())
                    .frame()
                    .bg(theme::warning_soft())
                    .text_xs()
                    .text_color(theme::text())
                    .child(SKY_COMPANION_NO_STAR_MESSAGE),
            );
        }
        crate::sky::SkyCompanionFixStatus::ProposalReady { .. } => {
            if let Some(input) = model.sky.companion_fix_input.clone() {
                card = card
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::text_muted())
                            .child("Companion proposal (review or edit, then click Apply — Companion never writes on its own)"),
                    )
                    .child(input);
            }
        }
    }

    if let Some(ref error) = pending.error {
        let err_selector = format!("{id_prefix}-sky-companion-fix-error");
        card = card.child(
            div()
                .id(SharedString::from(err_selector.clone()))
                .debug_selector(move || err_selector.clone())
                .p_2()
                .rounded_md()
                .row_corners()
                .border_1()
                .border_color(theme::danger())
                .frame()
                .bg(theme::danger_soft())
                .text_xs()
                .text_color(theme::words(theme::danger()))
                .child(error.clone()),
        );
    }

    let mut actions = div().flex().flex_wrap().items_center().gap_2();
    if matches!(
        pending.status,
        crate::sky::SkyCompanionFixStatus::ProposalReady { .. }
    ) {
        let apply_btn_id = apply_selector.clone();
        actions = actions.child(
            div()
                .id(SharedString::from(format!("{apply_selector}-wrap")))
                .debug_selector(move || apply_selector.clone())
                .child(btn(
                    SharedString::from(apply_btn_id),
                    if pending.applying {
                        "Applying…"
                    } else {
                        "Apply"
                    },
                    ButtonVariant::Primary,
                    !pending.applying && !pending.proposed_markdown.trim().is_empty(),
                    cx,
                    |m, cx| m.apply_pending_sky_companion_fix(cx),
                )),
        );
    }
    if matches!(
        pending.status,
        crate::sky::SkyCompanionFixStatus::BlockedInComposer { .. }
    ) {
        actions = actions.child(btn(
            SharedString::from(format!("{id_prefix}-sky-companion-retry-send")),
            "Send now",
            ButtonVariant::Primary,
            !pending.applying,
            cx,
            |m, cx| m.retry_send_sky_companion_fix(cx),
        ));
    }
    actions = actions.child(btn(
        SharedString::from(format!("{id_prefix}-sky-companion-open-file")),
        "Open file",
        if matches!(
            pending.status,
            crate::sky::SkyCompanionFixStatus::NoStarInReply { .. }
        ) {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Ghost
        },
        true,
        cx,
        move |m, cx| {
            m.open_sky_constellation_file(open_path.clone(), error_lines.clone(), cx);
        },
    ));
    card = card.child(actions);

    Some(card.into_any_element())
}
