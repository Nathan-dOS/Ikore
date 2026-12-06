//! Minimal functional GPUI views for Sky (`FD7`, `4-Q22`, `4-Q98`–`4-Q101`).
//!
//! All user-facing copy is in plain English. Zero Sky business logic lives here: every action
//! invokes methods on [`AppModel`] backed by [`crate::sky::SkyBackend`].

use gpui::{AnyElement, Context, FontWeight, IntoElement, SharedString, div, prelude::*, px};
use ikore_core::sky_ui::{
    SKY_COMPANION_NO_STAR_MESSAGE, SKY_EXECUTION_HOLDS_FILES_MESSAGE, SKY_INITIAL_ENGLISH_NOTICE,
    SkyApplySymbolUpdateRequest, SkyApproveDuplicateStarIdRequest, SkyBlockedJournalView,
    SkyConflictSide, SkyConstellationConflictView, SkyDirtyWorktreeAction, SkyDuplicateStarIdView,
    SkyGitImportReportView, SkyHumanEditAction, SkyHumanEditNoticeView, SkyJournalAction,
    SkyPublicationReceiptView, SkyResolveJournalRequest, SkyRevertHumanEditRequest,
    SkyStarMetadataConflictView, SkyStarState, SkyStarView,
};

use crate::app_model::AppModel;
use crate::theme;
use crate::widgets::{ButtonVariant, btn};

fn star_state_color(state: SkyStarState) -> gpui::Rgba {
    match state {
        SkyStarState::Verified => theme::success(),
        SkyStarState::Pending | SkyStarState::Unverified => theme::text_muted(),
        SkyStarState::Stale => theme::warning(),
        SkyStarState::Quarantined => theme::danger(),
    }
}

fn star_state_badge(state: SkyStarState) -> AnyElement {
    let color = star_state_color(state);
    div()
        .px_1p5()
        .py_0p5()
        .rounded_sm()
        .border_1()
        .border_color(color)
        .text_xs()
        .text_color(color)
        .child(state.label())
        .into_any_element()
}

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
                    .border_1()
                    .border_color(theme::danger())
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
                                    .font_weight(FontWeight::SEMIBOLD)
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
    let Some(overview) = model.sky.overview.as_ref() else {
        return cards;
    };
    let busy = model.sky.busy;
    for notice in &overview.human_edit_notices {
        cards.push(human_edit_notice_card(notice, id_prefix, busy, cx));
    }
    for report in &overview.git_import_reports {
        cards.push(git_import_report_card(report, id_prefix, busy, cx));
    }
    cards
}

fn human_edit_notice_card(
    notice: &SkyHumanEditNoticeView,
    prefix: &str,
    busy: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let id = notice.notice_id;
    let is_red = notice.persistent_red_banner;
    let border = if is_red {
        theme::danger()
    } else {
        theme::warning()
    };
    let bg = if is_red {
        theme::danger_soft()
    } else {
        theme::surface_raised()
    };
    let selector = format!("{prefix}-sky-he-notice:{id}");
    let mut card = div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(border)
        .bg(bg)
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
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(border)
                        .child(if is_red {
                            format!("Auto-reverted · {}", notice.constellation_path)
                        } else {
                            format!("Human edit issue · {}", notice.constellation_path)
                        }),
                )
                .child(btn(
                    format!("{prefix}-sky-he-dismiss:{id}"),
                    "Dismiss",
                    ButtonVariant::Ghost,
                    true,
                    cx,
                    move |m, cx| m.dismiss_sky_human_edit_notice(id, cx),
                )),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme::text())
                .child(notice.plain_english_summary.clone()),
        );

    if notice.include_first_time_orientation_card
        && let Some(ref card_text) = notice.orientation_card_text
    {
        let card_sel = format!("{prefix}-sky-orientation-card:{id}");
        card = card.child(
            div()
                .debug_selector(move || card_sel.clone())
                .p_2()
                .rounded_sm()
                .border_1()
                .border_color(theme::accent())
                .bg(theme::accent_soft())
                .text_xs()
                .text_color(theme::text())
                .child(format!("How a Star works: {card_text}")),
        );
    }

    let mut actions_row = div().flex().flex_wrap().gap_1p5();
    for &action in &notice.actions {
        match action {
            SkyHumanEditAction::OpenFile | SkyHumanEditAction::Open => {
                let label = if action == SkyHumanEditAction::Open {
                    "Open"
                } else {
                    "Open file"
                };
                let ws_path = notice.workspace_relative_path.clone();
                let err_lines = notice.editor_error_lines.clone();
                actions_row = actions_row.child(btn(
                    format!("{prefix}-sky-he-open:{id}"),
                    label,
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    move |m, cx| {
                        m.open_sky_constellation_file(ws_path.clone(), err_lines.clone(), cx)
                    },
                ));
            }
            SkyHumanEditAction::FixWithCompanion => {
                let con_path = notice.constellation_path.clone();
                let star_id = notice
                    .primary_star_id
                    .clone()
                    .or_else(|| notice.affected_stars.first().cloned())
                    .unwrap_or_default();
                let err_code = notice.primary_error_code.clone();
                actions_row = actions_row.child(btn(
                    format!("{prefix}-sky-he-fix:{id}"),
                    "Fix with Companion",
                    ButtonVariant::Tinted,
                    !busy && !star_id.is_empty(),
                    cx,
                    move |m, cx| {
                        m.start_sky_companion_fix(
                            con_path.clone(),
                            star_id.clone(),
                            err_code.clone(),
                            cx,
                        );
                    },
                ));
            }
            SkyHumanEditAction::Revert => {
                let con_path = notice.constellation_path.clone();
                let star_id = notice
                    .primary_star_id
                    .clone()
                    .or_else(|| notice.affected_stars.first().cloned())
                    .unwrap_or_default();
                let rev_hash = notice.incident_revision_hash.clone();
                actions_row = actions_row.child(btn(
                    format!("{prefix}-sky-he-revert:{id}"),
                    "Revert",
                    ButtonVariant::Danger,
                    !busy && !star_id.is_empty(),
                    cx,
                    move |m, cx| {
                        m.revert_sky_human_edit(
                            SkyRevertHumanEditRequest {
                                constellation_path: con_path.clone(),
                                star_id: star_id.clone(),
                                incident_revision_hash: rev_hash.clone(),
                            },
                            cx,
                        );
                    },
                ));
            }
        }
    }

    card.child(actions_row).into_any_element()
}

fn git_import_report_card(
    report: &SkyGitImportReportView,
    prefix: &str,
    busy: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let seq = report.generation_seq;
    let selector = format!("{prefix}-sky-git-import:{seq}");
    let origin_line = if report.declared_publication_ids.is_empty() {
        format!("Author: {} · Declared publication: none", report.git_author)
    } else {
        format!(
            "Author: {} · Publication: {}",
            report.git_author,
            report.declared_publication_ids.join(", ")
        )
    };
    let first_star = report
        .quarantined_stars
        .first()
        .cloned()
        .unwrap_or_default();
    let first_ws_path = report
        .quarantined_star_paths
        .first()
        .map(|(_, path)| path.clone())
        .unwrap_or_default();
    let first_con_path = first_ws_path
        .strip_prefix("observatory/")
        .unwrap_or(&first_ws_path)
        .to_owned();

    let open_ws = first_ws_path.clone();
    let fix_con = first_con_path;
    let fix_star = first_star;

    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(theme::warning())
        .bg(theme::surface_raised())
        .flex()
        .flex_col()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::warning())
                .child(report.notice_message.clone()),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme::text_muted())
                .child(origin_line),
        )
        .child(div().text_xs().text_color(theme::text()).child(format!(
            "{} Star(s) quarantined: {}",
            report.quarantined_stars.len(),
            report.quarantined_stars.join(", ")
        )))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_1p5()
                .child(btn(
                    format!("{prefix}-sky-git-open:{seq}"),
                    "Open",
                    ButtonVariant::Secondary,
                    !open_ws.is_empty(),
                    cx,
                    move |m, cx| m.open_sky_constellation_file(open_ws.clone(), Vec::new(), cx),
                ))
                .child(btn(
                    format!("{prefix}-sky-git-fix:{seq}"),
                    "Fix with Companion",
                    ButtonVariant::Tinted,
                    !busy && !fix_star.is_empty() && !fix_con.is_empty(),
                    cx,
                    move |m, cx| {
                        m.start_sky_companion_fix(fix_con.clone(), fix_star.clone(), None, cx)
                    },
                ))
                .child(btn(
                    format!("{prefix}-sky-git-keep:{seq}"),
                    "Keep quarantined",
                    ButtonVariant::Ghost,
                    true,
                    cx,
                    move |m, cx| m.keep_sky_git_import_quarantined(seq, cx),
                )),
        )
        .into_any_element()
}

/// The `"Sky"` section rendered inside the existing Vault screen (`4-Q98`, `FD7`).
pub(crate) fn sky_vault_section(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let overview = model.sky.overview.clone();
    let loading = model.sky.loading;
    let busy = model.sky.busy;
    let coverage_line = model.sky.coverage_line().map(str::to_owned);
    let guidance_text = model.sky.guidance_text().to_owned();
    let selected_con_id = model.sky.selected_constellation_id.clone();
    let selected_star = model.sky.selected_star().cloned();
    let copied_trailer_id = model.sky.copied_trailer_id.clone();
    let conflict_error = model.sky.conflict_error.clone();

    let mut header = div()
        .id("sky-header")
        .debug_selector(|| "sky-header".into())
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(theme::border())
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
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Sky"),
                        )
                        // 4-Q98 / 4d obligation: ONLY render coverage label when a denominator exists.
                        .when_some(coverage_line, |row, label| {
                            row.child(
                                div()
                                    .id("sky-coverage-label")
                                    .debug_selector(|| "sky-coverage-label".into())
                                    .px_2()
                                    .py_0p5()
                                    .rounded_full()
                                    .bg(theme::accent_soft())
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::accent())
                                    .child(label),
                            )
                        }),
                )
                .child(btn(
                    "sky-refresh",
                    if loading { "Refreshing…" } else { "Refresh" },
                    ButtonVariant::Ghost,
                    !loading && !busy,
                    cx,
                    |m, cx| m.refresh_sky_overview(cx),
                )),
        );

    if let Some(ref ov) = overview
        && ov.coverage.overall_fraction.is_some()
        && !ov.coverage.by_region.is_empty()
    {
        header = header.child(
            div()
                .id("sky-coverage-regions")
                .debug_selector(|| "sky-coverage-regions".into())
                .flex()
                .flex_wrap()
                .gap_1p5()
                .children(ov.coverage.by_region.iter().map(|(region, pct)| {
                    div()
                        .px_2()
                        .py_0p5()
                        .rounded_sm()
                        .border_1()
                        .border_color(theme::border())
                        .bg(theme::surface())
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(format!("{region}: {pct}%"))
                })),
        );
    }

    // Discrete fixed guidance text shown once (`4-Q98`).
    header = header.child(
        div()
            .id("sky-guidance-text")
            .debug_selector(|| "sky-guidance-text".into())
            .text_xs()
            .text_color(theme::text_subtle())
            .child(guidance_text),
    );

    let mut content = div()
        .id("sky-vault-scroll")
        .debug_selector(|| "sky-vault-scroll".into())
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_3()
        .child(header);

    if let Some(ref err) = model.sky.error {
        content = content.child(
            div()
                .debug_selector(|| "sky-error-banner".into())
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(theme::danger())
                .bg(theme::danger_soft())
                .text_xs()
                .text_color(theme::danger())
                .child(err.clone()),
        );
    }

    let Some(ov) = overview else {
        return content
            .child(
                div()
                    .p_4()
                    .text_sm()
                    .text_color(theme::text_muted())
                    .child(if loading {
                        "Loading Sky overview…"
                    } else {
                        "No Sky data loaded for this project yet."
                    }),
            )
            .into_any_element();
    };

    if !ov.is_git_repo {
        content = content.child(
            div()
                .id("sky-non-git-note")
                .debug_selector(|| "sky-non-git-note".into())
                .px_3()
                .py_2()
                .rounded_md()
                .border_1()
                .border_color(theme::border())
                .text_xs()
                .text_color(theme::text_muted())
                .child("This workspace is not a Git repository. Branch switching, merge conflicts, and publication trailers are unavailable."),
        );
    }

    // Active human-edit notices & Git import reports (`4-Q99`).
    let notice_cards = actionable_notice_cards(model, "vault", cx);
    if !notice_cards.is_empty() {
        content = content.child(div().flex().flex_col().gap_2().children(notice_cards));
    }

    // Blocked recovery journals (`4-Q22`: ONLY Keep current files & Restore previous version).
    if !ov.blocked_journals.is_empty() {
        content = content.child(
            div()
                .id("sky-blocked-journals")
                .debug_selector(|| "sky-blocked-journals".into())
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(theme::warning())
                .bg(theme::surface_raised())
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::warning())
                        .child(format!(
                            "BLOCKED RECOVERY JOURNALS ({})",
                            ov.blocked_journals.len()
                        )),
                )
                .children(
                    ov.blocked_journals
                        .iter()
                        .map(|journal| blocked_journal_card(journal, busy, cx)),
                ),
        );
    }

    // Merge conflicts & duplicate Star IDs (`4-Q101`).
    if !ov.constellation_conflicts.is_empty()
        || !ov.star_metadata_conflicts.is_empty()
        || !ov.duplicate_star_ids.is_empty()
    {
        content = content.child(conflicts_and_duplicates_panel(
            model,
            &ov.constellation_conflicts,
            &ov.star_metadata_conflicts,
            &ov.duplicate_star_ids,
            conflict_error.as_deref(),
            busy,
            cx,
        ));
    }

    // Main Constellations + Star detail 2-column area (`4-Q98`).
    let constellations_col = if ov.constellations.is_empty() {
        div()
            .id("sky-constellations-empty")
            .debug_selector(|| "sky-constellations-empty".into())
            .flex_1()
            .min_w_0()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(theme::border())
            .text_sm()
            .text_color(theme::text_muted())
            .child("No Constellations or Stars charted yet.")
    } else {
        div()
            .id("sky-constellations-list")
            .debug_selector(|| "sky-constellations-list".into())
            .w(px(340.0))
            .flex_shrink_0()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(theme::border())
            .bg(theme::surface_raised())
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_muted())
                    .child(format!("CONSTELLATIONS ({})", ov.constellations.len())),
            )
            .children(ov.constellations.iter().map(|con| {
                let con_id = con.id.clone();
                let is_con_selected = selected_con_id.as_deref() == Some(con.id.as_str());
                let active_star_id = selected_star.as_ref().map(|s| s.id.as_str());
                div()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(if is_con_selected {
                        theme::accent()
                    } else {
                        theme::border()
                    })
                    .bg(theme::surface())
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .id(SharedString::from(format!("sky-con:{}", con.id)))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .on_click(cx.listener(move |m, _, _, cx| {
                                m.select_sky_constellation(con_id.clone(), cx);
                            }))
                            .child(
                                div()
                                    .min_w_0()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_ellipsis()
                                    .child(con.title.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(con.constellation_type.clone()),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_subtle())
                            .child(con.relative_path.clone()),
                    )
                    .when(con.stars.is_empty(), |box_el| {
                        box_el.child(
                            div()
                                .text_xs()
                                .text_color(theme::text_subtle())
                                .child("No Stars in this Constellation."),
                        )
                    })
                    .children(con.stars.iter().map(|star| {
                        let star_id = star.id.clone();
                        let selected = active_star_id == Some(star.id.as_str());
                        div()
                            .id(SharedString::from(format!("sky-star:{}", star.id)))
                            .debug_selector({
                                let id = star.id.clone();
                                move || format!("sky-star:{id}")
                            })
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .bg(if selected {
                                theme::accent_soft()
                            } else {
                                theme::surface_raised()
                            })
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .on_click(cx.listener(move |m, _, _, cx| {
                                m.select_sky_star(star_id.clone(), cx);
                            }))
                            .child(
                                div()
                                    .min_w_0()
                                    .text_xs()
                                    .text_ellipsis()
                                    .child(format!("{} · {}", star.kind, star.id)),
                            )
                            .child(star_state_badge(star.state))
                    }))
            }))
    };

    let star_detail_col = star_detail_panel(selected_star.as_ref(), busy, cx);

    content = content.child(
        div()
            .w_full()
            .flex()
            .items_start()
            .gap_3()
            .child(constellations_col)
            .child(star_detail_col),
    );

    // Unbound publication receipts (`4-Q98`).
    content = content.child(unbound_receipts_panel(
        &ov.unbound_receipts,
        copied_trailer_id.as_deref(),
        cx,
    ));

    content.into_any_element()
}

fn star_detail_panel(
    star: Option<&SkyStarView>,
    busy: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let Some(star) = star else {
        return div()
            .id("sky-star-detail-empty")
            .debug_selector(|| "sky-star-detail-empty".into())
            .flex_1()
            .min_w_0()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(theme::border())
            .text_sm()
            .text_color(theme::text_muted())
            .child("Select a Star to view its text, state, and Coordinates.")
            .into_any_element();
    };

    let open_path = star.workspace_relative_path.clone();
    let con_path = star.constellation_path.clone();
    let star_id = star.id.clone();
    let base = star.base.clone();

    div()
        .id("sky-star-detail")
        .debug_selector(|| "sky-star-detail".into())
        .flex_1()
        .min_w_0()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface_raised())
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .font_family(theme::FONT_MONO)
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(star.id.clone()),
                        )
                        .child(star_state_badge(star.state)),
                )
                .child(btn(
                    format!("sky-star-open:{}", star.id),
                    "Open file",
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    move |m, cx| m.open_sky_constellation_file(open_path.clone(), Vec::new(), cx),
                )),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme::text_muted())
                .child(format!(
                    "{} · {} · {}",
                    star.constellation_path, star.heading, star.kind
                )),
        )
        .child(
            div()
                .text_sm()
                .text_color(theme::text())
                .child(if star.text.is_empty() {
                    "(Quarantined — inspect the local Constellation file.)".to_owned()
                } else {
                    star.text.clone()
                }),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_muted())
                        .child("COORDINATES"),
                )
                .when(star.coordinates.is_empty(), |box_el| {
                    box_el.child(
                        div()
                            .text_xs()
                            .text_color(theme::text_subtle())
                            .child("No concrete Coordinates on this Star."),
                    )
                })
                .children(star.coordinates.iter().enumerate().map(|(idx, coord)| {
                    let role = if coord.is_primary { "primary" } else { "also" };
                    let path_text = coord.path.clone().unwrap_or_else(|| "pending".to_owned());
                    let line_suffix = coord.line.map(|l| format!(":{l}")).unwrap_or_default();
                    let can_apply_symbol = coord.has_symbol_update && base.is_some() && !busy;
                    let req = base
                        .as_ref()
                        .map(|expected_base| SkyApplySymbolUpdateRequest {
                            constellation_path: con_path.clone(),
                            star_id: star_id.clone(),
                            expected_base: expected_base.clone(),
                            is_primary: coord.is_primary,
                            also_index: coord.also_index,
                            expected_resolved_symbol: coord.resolved_symbol.clone(),
                        });
                    div()
                        .p_2()
                        .rounded_sm()
                        .border_1()
                        .border_color(theme::border())
                        .bg(theme::surface())
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_xs().font_family(theme::FONT_MONO).child(format!(
                            "{role} · {path_text}{line_suffix} ({})",
                            coord.state
                        )))
                        .when_some(coord.declared_symbol.clone(), |d, sym| {
                            d.child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(format!("Declared symbol: {sym}")),
                            )
                        })
                        .when(coord.has_symbol_update, |d| {
                            let resolved = coord
                                .resolved_symbol
                                .clone()
                                .unwrap_or_else(|| "(none)".to_owned());
                            let btn_id = format!("sky-apply-symbol:{idx}");
                            let btn_sel = btn_id.clone();
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(theme::warning())
                                            .child(format!("Resolved symbol changed: {resolved}")),
                                    )
                                    .when_some(req, |row, request| {
                                        row.child(
                                            div()
                                                .flex_shrink_0()
                                                .debug_selector(move || btn_sel.clone())
                                                .child(btn(
                                                    btn_id,
                                                    "Apply symbol update",
                                                    ButtonVariant::Tinted,
                                                    can_apply_symbol,
                                                    cx,
                                                    move |m, cx| {
                                                        m.apply_sky_symbol_update(
                                                            request.clone(),
                                                            cx,
                                                        );
                                                    },
                                                )),
                                        )
                                    }),
                            )
                        })
                })),
        )
        .into_any_element()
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
    let keep_id = format!("sky-journal-keep:{}", journal.tx_id);
    let keep_sel = keep_id.clone();
    let restore_id = format!("sky-journal-restore:{}", journal.tx_id);
    let restore_sel = restore_id.clone();

    div()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .flex()
        .flex_col()
        .gap_1p5()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .bg(theme::accent_soft())
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::accent())
                        .child(journal.scope_label.clone()),
                )
                .child(
                    div()
                        .font_family(theme::FONT_MONO)
                        .text_xs()
                        .child(journal.tx_id.clone()),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme::text_muted())
                .child(journal.blocked_reason.clone()),
        )
        .children(journal.targets.iter().map(|t| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .text_xs()
                .child(
                    div()
                        .font_family(theme::FONT_MONO)
                        .child(t.display_path.clone()),
                )
                .child(
                    div()
                        .text_color(if t.is_third_revision {
                            theme::warning()
                        } else {
                            theme::text_muted()
                        })
                        .child(t.disk_state_label.clone()),
                )
        }))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .pt_1()
                .child(div().debug_selector(move || keep_sel.clone()).child(btn(
                    keep_id,
                    "Keep current files",
                    ButtonVariant::Secondary,
                    !busy,
                    cx,
                    move |m, cx| m.resolve_sky_blocked_journal(keep_req.clone(), cx),
                )))
                .child(div().debug_selector(move || restore_sel.clone()).child(btn(
                    restore_id,
                    "Restore previous version",
                    ButtonVariant::Tinted,
                    !busy && journal.can_restore_previous,
                    cx,
                    move |m, cx| m.resolve_sky_blocked_journal(restore_req.clone(), cx),
                ))),
        )
        .into_any_element()
}

fn unbound_receipts_panel(
    receipts: &[SkyPublicationReceiptView],
    copied_id: Option<&str>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    div()
        .id("sky-unbound-receipts")
        .debug_selector(|| "sky-unbound-receipts".into())
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface_raised())
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_muted())
                .child(format!("UNBOUND PUBLICATION RECEIPTS ({})", receipts.len())),
        )
        .when(receipts.is_empty(), |box_el| {
            box_el.child(
                div()
                    .text_xs()
                    .text_color(theme::text_subtle())
                    .child("No unbound publication receipts on this branch."),
            )
        })
        .children(receipts.iter().map(|receipt| {
            let pub_id = receipt.publication_id.clone();
            let is_copied = copied_id == Some(pub_id.as_str());
            let btn_id = format!("sky-copy-trailer:{pub_id}");
            let btn_sel = btn_id.clone();
            div()
                .p_2()
                .rounded_sm()
                .border_1()
                .border_color(theme::border())
                .bg(theme::surface())
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(div().font_family(theme::FONT_MONO).text_xs().child(format!(
                            "{} ({})",
                            receipt.publication_id, receipt.branch_ref
                        )))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_subtle())
                                .child(receipt.paths.join(", ")),
                        ),
                )
                .child(div().debug_selector(move || btn_sel.clone()).child(btn(
                    btn_id,
                    if is_copied {
                        "Copied trailer"
                    } else {
                        "Copy publication trailer"
                    },
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    move |m, cx| m.copy_sky_publication_trailer(pub_id.clone(), cx),
                )))
        }))
        .into_any_element()
}

/// Merge conflicts (per Constellation and per Star metadata) and duplicate Star ID approval
/// panels (`4-Q101`, `BS-R10`, `BS-R11`, `BS-R15`).
fn conflicts_and_duplicates_panel(
    model: &AppModel,
    constellation_conflicts: &[SkyConstellationConflictView],
    metadata_conflicts: &[SkyStarMetadataConflictView],
    duplicates: &[SkyDuplicateStarIdView],
    conflict_error: Option<&str>,
    busy: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let mut panel = div()
        .id("sky-conflicts-panel")
        .debug_selector(|| "sky-conflicts-panel".into())
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(theme::danger())
        .bg(theme::surface_raised())
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::danger())
                .child("MERGE CONFLICTS & DUPLICATE STAR IDS"),
        );

    if let Some(error) = conflict_error {
        panel = panel.child(
            div()
                .debug_selector(|| "sky-conflict-error".into())
                .p_2()
                .rounded_sm()
                .bg(theme::danger_soft())
                .text_xs()
                .text_color(theme::danger())
                .child(error.to_owned()),
        );
    }

    for conflict in constellation_conflicts {
        let con_path = conflict.constellation_path.clone();
        let chosen_map = model
            .sky
            .conflict_choices
            .get(&con_path)
            .cloned()
            .unwrap_or_default();
        let all_chosen = !conflict.stars.is_empty()
            && conflict
                .stars
                .iter()
                .all(|s| chosen_map.contains_key(&s.star_id));
        let apply_path = con_path.clone();
        panel = panel.child(
            div()
                .debug_selector({
                    let p = con_path.clone();
                    move || format!("sky-con-conflict:{p}")
                })
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(theme::border())
                .bg(theme::surface())
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("Constellation conflict: {con_path}")),
                )
                .children(conflict.stars.iter().map(|star| {
                    let chosen = chosen_map.get(&star.star_id).copied();
                    let p_ours = con_path.clone();
                    let s_ours = star.star_id.clone();
                    let p_theirs = con_path.clone();
                    let s_theirs = star.star_id.clone();
                    div()
                        .p_2()
                        .rounded_sm()
                        .border_1()
                        .border_color(theme::border())
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .font_family(theme::FONT_MONO)
                                        .text_xs()
                                        .child(star.star_id.clone()),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .gap_1()
                                        .child(btn(
                                            format!(
                                                "sky-conflict-ours:{}:{}",
                                                con_path, star.star_id
                                            ),
                                            "Ours",
                                            if chosen == Some(SkyConflictSide::Ours) {
                                                ButtonVariant::Tinted
                                            } else {
                                                ButtonVariant::Secondary
                                            },
                                            !busy,
                                            cx,
                                            move |m, cx| {
                                                m.set_sky_conflict_choice(
                                                    p_ours.clone(),
                                                    s_ours.clone(),
                                                    SkyConflictSide::Ours,
                                                    cx,
                                                );
                                            },
                                        ))
                                        .child(btn(
                                            format!(
                                                "sky-conflict-theirs:{}:{}",
                                                con_path, star.star_id
                                            ),
                                            "Theirs",
                                            if chosen == Some(SkyConflictSide::Theirs) {
                                                ButtonVariant::Tinted
                                            } else {
                                                ButtonVariant::Secondary
                                            },
                                            !busy,
                                            cx,
                                            move |m, cx| {
                                                m.set_sky_conflict_choice(
                                                    p_theirs.clone(),
                                                    s_theirs.clone(),
                                                    SkyConflictSide::Theirs,
                                                    cx,
                                                );
                                            },
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child(format!(
                                    "Ours: {}",
                                    star.ours_callout.as_deref().unwrap_or("Deleted")
                                )),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child(format!(
                                    "Theirs: {}",
                                    star.theirs_callout.as_deref().unwrap_or("Deleted")
                                )),
                        )
                }))
                .child(btn(
                    format!("sky-conflict-resolve:{con_path}"),
                    "Resolve Constellation conflict",
                    ButtonVariant::Tinted,
                    !busy && all_chosen,
                    cx,
                    move |m, cx| m.resolve_sky_constellation_conflict(apply_path.clone(), cx),
                )),
        );
    }

    for meta in metadata_conflicts {
        let id_ours = meta.star_id.clone();
        let id_theirs = meta.star_id.clone();
        panel = panel.child(
            div()
                .debug_selector({
                    let id = meta.star_id.clone();
                    move || format!("sky-meta-conflict:{id}")
                })
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(theme::border())
                .bg(theme::surface())
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("Star metadata conflict: {}", meta.star_id)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(format!("Ours: {}", meta.ours_summary)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(format!("Theirs: {}", meta.theirs_summary)),
                )
                .child(
                    div()
                        .flex()
                        .gap_1p5()
                        .pt_1()
                        .child(btn(
                            format!("sky-meta-ours:{}", meta.star_id),
                            "Keep Ours metadata",
                            ButtonVariant::Secondary,
                            !busy,
                            cx,
                            move |m, cx| {
                                m.resolve_sky_star_metadata_conflict(
                                    id_ours.clone(),
                                    SkyConflictSide::Ours,
                                    cx,
                                );
                            },
                        ))
                        .child(btn(
                            format!("sky-meta-theirs:{}", meta.star_id),
                            "Keep Theirs metadata",
                            ButtonVariant::Secondary,
                            !busy,
                            cx,
                            move |m, cx| {
                                m.resolve_sky_star_metadata_conflict(
                                    id_theirs.clone(),
                                    SkyConflictSide::Theirs,
                                    cx,
                                );
                            },
                        )),
                ),
        );
    }

    for dup in duplicates {
        let req = SkyApproveDuplicateStarIdRequest {
            constellation_path: dup.constellation_path.clone(),
            duplicate_star_id: dup.duplicate_star_id.clone(),
            occurrence_index: dup.occurrence_index,
            approved_new_star_id: dup.proposed_new_star_id.clone(),
        };
        let btn_id = format!(
            "sky-approve-dup:{}:{}:{}",
            dup.duplicate_star_id, dup.constellation_path, dup.occurrence_index
        );
        let btn_sel = btn_id.clone();
        panel = panel.child(
            div()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(theme::warning())
                .bg(theme::surface())
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!(
                                    "Duplicate Star ID {} in {}",
                                    dup.duplicate_star_id, dup.constellation_path
                                )),
                        )
                        .child(
                            div()
                                .font_family(theme::FONT_MONO)
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child(format!("Proposed new ID: {}", dup.proposed_new_star_id)),
                        ),
                )
                .child(div().debug_selector(move || btn_sel.clone()).child(btn(
                    btn_id,
                    "Approve new ID",
                    ButtonVariant::Tinted,
                    !busy,
                    cx,
                    move |m, cx| m.approve_sky_duplicate_star_id(req.clone(), cx),
                ))),
        );
    }

    panel.into_any_element()
}

/// Header branch selector pill rendered beside the active project name (`4-Q101`).
pub(crate) fn branch_selector_pill(
    model: &AppModel,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let overview = model.sky.overview.as_ref()?;
    if !overview.is_git_repo {
        return None;
    }
    let current = overview
        .current_branch
        .clone()
        .unwrap_or_else(|| "HEAD".to_owned());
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
            .font_family(theme::FONT_MONO)
            .text_color(theme::text())
            .cursor_pointer()
            .hover(|s| s.bg(theme::surface_hover()))
            .on_click(cx.listener(|m, _, _, cx| m.toggle_sky_branch_dropdown(cx)))
            .child(format!("⎇ {current}"))
            .into_any_element(),
    )
}

/// Overlay for the branch selector dropdown & branch switch preview dialog (`4-Q101`).
pub(crate) fn branch_switcher_overlay(
    model: &AppModel,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let bs = &model.sky.branch_switcher;
    if let Some(ref preview) = bs.preview {
        let dirty = preview.dirty_worktree;
        let stash_allowed = preview.stash_allowed;
        let switching = bs.switching;
        return Some(
            gpui::deferred(
                div()
                    .id("sky-branch-preview-backdrop")
                    .debug_selector(|| "sky-branch-preview-modal".into())
                    .absolute()
                    .inset_0()
                    .bg(gpui::rgba(0x0000_0066))
                    .flex()
                    .items_center()
                    .justify_center()
                    .occlude()
                    .child(
                        div()
                            .w(px(460.0))
                            .p_4()
                            .rounded_lg()
                            .border_1()
                            .border_color(theme::border_strong())
                            .bg(theme::surface_raised())
                            .shadow_lg()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("Switch to {}?", preview.target_branch)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(format!("From {}", preview.source_branch)),
                            )
                            .child(
                                div()
                                    .debug_selector(|| "sky-branch-preview-summary".into())
                                    .text_sm()
                                    .child(preview.summary_message.clone()),
                            )
                            .when_some(bs.preview_refusal.clone(), |d, refusal| {
                                d.child(
                                    div()
                                        .debug_selector(|| "sky-branch-preview-refusal".into())
                                        .p_2()
                                        .rounded_sm()
                                        .bg(theme::danger_soft())
                                        .text_xs()
                                        .text_color(theme::danger())
                                        .child(refusal),
                                )
                            })
                            .when(dirty && !stash_allowed, |d| {
                                d.child(
                                    div()
                                        .debug_selector(|| "sky-branch-holds-files".into())
                                        .p_2()
                                        .rounded_sm()
                                        .bg(theme::danger_soft())
                                        .text_xs()
                                        .text_color(theme::warning())
                                        .child(SKY_EXECUTION_HOLDS_FILES_MESSAGE),
                                )
                            })
                            .child(if dirty {
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .justify_end()
                                    .gap_2()
                                    .child(
                                        div().debug_selector(|| "sky-branch-cancel".into()).child(
                                            btn(
                                                "sky-branch-cancel",
                                                "Cancel",
                                                ButtonVariant::Ghost,
                                                !switching,
                                                cx,
                                                |m, cx| m.cancel_sky_branch_switch(cx),
                                            ),
                                        ),
                                    )
                                    .child(
                                        div().debug_selector(|| "sky-branch-commit".into()).child(
                                            btn(
                                                "sky-branch-commit",
                                                "Commit",
                                                ButtonVariant::Secondary,
                                                !switching,
                                                cx,
                                                |m, cx| {
                                                    m.confirm_sky_branch_switch(
                                                        Some(SkyDirtyWorktreeAction::Commit),
                                                        cx,
                                                    );
                                                },
                                            ),
                                        ),
                                    )
                                    .child(
                                        div().debug_selector(|| "sky-branch-stash".into()).child(
                                            btn(
                                                "sky-branch-stash",
                                                "Stash and switch",
                                                ButtonVariant::Tinted,
                                                !switching && stash_allowed,
                                                cx,
                                                |m, cx| {
                                                    m.confirm_sky_branch_switch(
                                                        Some(
                                                            SkyDirtyWorktreeAction::StashAndSwitch,
                                                        ),
                                                        cx,
                                                    );
                                                },
                                            ),
                                        ),
                                    )
                            } else {
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap_2()
                                    .child(btn(
                                        "sky-branch-cancel",
                                        "Cancel",
                                        ButtonVariant::Ghost,
                                        !switching,
                                        cx,
                                        |m, cx| m.cancel_sky_branch_switch(cx),
                                    ))
                                    .child(btn(
                                        "sky-branch-confirm",
                                        if switching {
                                            "Switching…"
                                        } else {
                                            "Switch branch"
                                        },
                                        ButtonVariant::Tinted,
                                        !switching,
                                        cx,
                                        |m, cx| m.confirm_sky_branch_switch(None, cx),
                                    ))
                            }),
                    ),
            )
            .with_priority(25)
            .into_any_element(),
        );
    }

    if let Some(ref refusal) = bs.preview_refusal {
        return Some(
            gpui::deferred(
                div()
                    .id("sky-branch-refusal-backdrop")
                    .debug_selector(|| "sky-branch-refusal-modal".into())
                    .absolute()
                    .inset_0()
                    .bg(gpui::rgba(0x0000_0066))
                    .flex()
                    .items_center()
                    .justify_center()
                    .occlude()
                    .child(
                        div()
                            .w(px(420.0))
                            .p_4()
                            .rounded_lg()
                            .border_1()
                            .border_color(theme::danger())
                            .bg(theme::surface_raised())
                            .shadow_lg()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::danger())
                                    .child("Branch switch blocked"),
                            )
                            .child(div().text_sm().child(refusal.clone()))
                            .child(div().flex().justify_end().child(btn(
                                "sky-branch-refusal-close",
                                "Close",
                                ButtonVariant::Secondary,
                                true,
                                cx,
                                |m, cx| m.cancel_sky_branch_switch(cx),
                            ))),
                    ),
            )
            .with_priority(25)
            .into_any_element(),
        );
    }

    if !bs.dropdown_open {
        return None;
    }

    let mut menu = div()
        .id("sky-branch-dropdown")
        .debug_selector(|| "sky-branch-dropdown".into())
        .w(px(300.0))
        .max_h(px(420.0))
        .overflow_y_scroll()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(theme::border_strong())
        .bg(theme::surface_raised())
        .shadow_lg()
        .occlude()
        .on_mouse_down_out(cx.listener(|m, _, _, cx| m.close_sky_branch_dropdown(cx)))
        .flex()
        .flex_col()
        .gap_2();

    if bs.loading {
        menu = menu.child(
            div()
                .text_xs()
                .text_color(theme::text_muted())
                .child("Loading branches…"),
        );
    } else if let Some(ref inv) = bs.inventory {
        menu = menu.child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_muted())
                .child("LOCAL BRANCHES"),
        );
        for branch in &inv.local_branches {
            let b = branch.clone();
            let active = branch == &inv.current_branch;
            menu = menu.child(
                div()
                    .id(SharedString::from(format!("sky-branch-local:{branch}")))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(if active {
                        theme::accent_soft()
                    } else {
                        theme::surface()
                    })
                    .text_xs()
                    .font_family(theme::FONT_MONO)
                    .on_click(cx.listener(move |m, _, _, cx| {
                        if !active {
                            m.prepare_sky_branch_switch(b.clone(), cx);
                        } else {
                            m.close_sky_branch_dropdown(cx);
                        }
                    }))
                    .child(if active {
                        format!("✓ {branch}")
                    } else {
                        branch.clone()
                    }),
            );
        }
        if !inv.remote_branches.is_empty() {
            menu = menu.child(
                div()
                    .pt_1()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_muted())
                    .child("REMOTE BRANCHES"),
            );
            for branch in &inv.remote_branches {
                let b = branch.clone();
                menu = menu.child(
                    div()
                        .id(SharedString::from(format!("sky-branch-remote:{branch}")))
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::surface_hover()))
                        .text_xs()
                        .font_family(theme::FONT_MONO)
                        .on_click(cx.listener(move |m, _, _, cx| {
                            m.prepare_sky_branch_switch(b.clone(), cx);
                        }))
                        .child(branch.clone()),
                );
            }
        }
    }

    if let Some(ref input) = bs.new_branch_input {
        menu = menu
            .child(
                div()
                    .pt_2()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_muted())
                    .child("NEW BRANCH"),
            )
            .child(input.clone())
            .when_some(bs.new_branch_error.clone(), |d, err| {
                d.child(
                    div()
                        .debug_selector(|| "sky-new-branch-error".into())
                        .text_xs()
                        .text_color(theme::danger())
                        .child(err),
                )
            })
            .child(btn(
                "sky-branch-create",
                "Create branch",
                ButtonVariant::Secondary,
                !bs.loading,
                cx,
                |m, cx| m.submit_sky_new_branch(cx),
            ));
    }

    Some(
        gpui::deferred(
            div()
                .absolute()
                .top(crate::sizing::HEADER_HEIGHT + px(4.0))
                .left(px(120.0))
                .child(menu),
        )
        .with_priority(22)
        .into_any_element(),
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
        .border_1()
        .border_color(if ctx.send_blocked_for_secret {
            theme::danger()
        } else {
            theme::accent()
        })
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
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text())
                        .child(format!(
                            "Fix with Companion · {} ({})",
                            ctx.constellation_path, ctx.star_id
                        )),
                )
                .child(btn(
                    SharedString::from(format!("{id_prefix}-sky-companion-fix-dismiss")),
                    "Dismiss",
                    ButtonVariant::Ghost,
                    !pending.applying,
                    cx,
                    |m, cx| m.dismiss_pending_sky_companion_fix(cx),
                )),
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
                    .border_1()
                    .border_color(theme::danger())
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
                .border_1()
                .border_color(theme::warning())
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
                .border_1()
                .border_color(theme::border())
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
                        .font_family(theme::FONT_MONO)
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
                    .border_1()
                    .border_color(theme::border())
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
                    .border_1()
                    .border_color(theme::accent())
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
                    .border_1()
                    .border_color(theme::warning())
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
                    .border_1()
                    .border_color(theme::warning())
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
                .border_1()
                .border_color(theme::danger())
                .bg(theme::danger_soft())
                .text_xs()
                .text_color(theme::danger())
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
