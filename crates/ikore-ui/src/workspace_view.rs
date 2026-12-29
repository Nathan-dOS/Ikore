//! What other screens share with the Workspace: the consent to map a project that has code
//! (`I96`) and the plain Markdown blocks of the chat, the notes and the reviews.

use std::path::Path;

use gpui::{AnyElement, Context, Div, IntoElement, div, prelude::*, px};
use ikore_editor::MarkdownBlock;

use crate::app_model::AppModel;
use crate::appearance::geometry::Surface;
use crate::appearance::profiles;
use crate::icons::Icon;
use crate::theme;
use crate::workspace::{BrownfieldOnboardingModel, BrownfieldOnboardingState};
use crate::workspace_v4::view_bars::action;

pub(crate) fn brownfield_onboarding_card(
    onboarding: BrownfieldOnboardingModel,
    ways: AnyElement,
    active_path: Option<String>,
    confirm_revoke: bool,
    cx: &mut Context<AppModel>,
) -> impl IntoElement {
    let (title, description) = match onboarding.state {
        BrownfieldOnboardingState::NotApplicable => ("", ""),
        BrownfieldOnboardingState::Pending => (
            "This project already has code",
            "The app can make its Sky from the code, so the agents find what they need. It respects .gitignore and never runs a script or a build. Choose how it begins.",
        ),
        BrownfieldOnboardingState::Disabled => (
            "Gradual mapping disabled",
            "The project remains normally available. No brownfield discovery will start without new authorization.",
        ),
        BrownfieldOnboardingState::Enabled => (
            "Gradual mapping active",
            "Consent can be revoked at any time. Revocation does not remove already authorized files.",
        ),
    };
    let inventory_summary = onboarding.inventory.as_ref().map(|inventory| {
        let counted = [
            (inventory.source_files as usize, "source", "sources"),
            (inventory.manifests.len(), "manifest", "manifests"),
            (inventory.entry_points.len(), "entry point", "entry points"),
        ];
        let mut parts: Vec<String> = counted
            .into_iter()
            .filter(|(count, ..)| *count > 0)
            .map(|(count, one, many)| format!("{count} {}", if count == 1 { one } else { many }))
            .collect();
        let languages = inventory
            .languages
            .iter()
            .map(|item| format!("{} ({})", item.language, item.file_count))
            .collect::<Vec<_>>()
            .join(", ");
        parts.push(if languages.is_empty() {
            "no known language".into()
        } else {
            languages
        });
        if inventory.coverage.truncated {
            parts.push("partial coverage".into());
        }
        parts.join(" · ")
    });
    let consent_pending = onboarding.state == BrownfieldOnboardingState::Pending;
    let active_source = active_path.filter(|path| is_brownfield_source_path(path));
    let active_is_ignored = active_source
        .as_ref()
        .is_some_and(|path| onboarding.ignored_paths.binary_search(path).is_ok());

    div()
        // The question is a card over the reading; its answer is a part of the panel.
        .when(consent_pending, |card| {
            card.p_3()
                .rounded_md()
                .card_corners()
                .border_1()
                .border_color(theme::border())
                .frame()
                .bg(theme::surface_raised())
        })
        .when(!consent_pending, |part| {
            part.text_size(px(12.5)).line_height(px(18.0))
        })
        .flex()
        .flex_col()
        .gap(px(if consent_pending { 8.0 } else { 6.0 }))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .font_weight(if consent_pending {
                            theme::strong()
                        } else {
                            gpui::FontWeight::NORMAL
                        })
                        .child(title),
                )
                .when(!consent_pending, |row| {
                    row.child(crate::widgets::info_tip(
                        "brownfield-onboarding",
                        description,
                    ))
                }),
        )
        // What the user is consenting to stays readable before they answer.
        .when(consent_pending, |card| {
            card.child(
                div()
                    .text_sm()
                    .text_color(theme::text_muted())
                    .child(description),
            )
        })
        .when_some(inventory_summary, |card, summary| {
            card.child(div().text_color(theme::text_muted()).child(summary))
        })
        .when_some(
            (onboarding.state == BrownfieldOnboardingState::Enabled)
                .then_some(active_source)
                .flatten(),
            |card, _| {
                card.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_color(theme::text_muted())
                                .child(if active_is_ignored {
                                    "This file is out of the map"
                                } else {
                                    "This file is in the map"
                                }),
                        )
                        .child(brownfield_ignore_button(
                            active_is_ignored,
                            onboarding.busy,
                            cx,
                        )),
                )
            },
        )
        .when_some(onboarding.error, |card, error| {
            card.child(
                div()
                    .id("onboarding-feedback")
                    .max_h(px(40.0))
                    .overflow_y_scroll()
                    .text_sm()
                    .text_color(theme::danger())
                    .child(error),
            )
        })
        // The three ways to begin (`N260`).
        .when(consent_pending, |card| card.child(ways))
        .child(
            div()
                .flex()
                .items_center()
                // The words of the first one stand on the edge of what is over them.
                .ml(px(-8.0))
                .gap(px(2.0))
                .when(
                    onboarding.state == BrownfieldOnboardingState::Disabled,
                    |actions| {
                        actions.child(brownfield_action_button(
                            "brownfield-reenable",
                            if onboarding.busy {
                                "Mapping…"
                            } else {
                                "Enable gradual mapping"
                            },
                            true,
                            onboarding.busy,
                            cx,
                        ))
                    },
                )
                .when(
                    onboarding.state == BrownfieldOnboardingState::Enabled,
                    |actions| {
                        actions
                            .child(brownfield_action_button(
                                "brownfield-refresh",
                                if onboarding.busy {
                                    "Refreshing…"
                                } else {
                                    "Refresh inventory"
                                },
                                true,
                                onboarding.busy,
                                cx,
                            ))
                            .child(brownfield_revoke_button(
                                confirm_revoke,
                                onboarding.busy,
                                cx,
                            ))
                    },
                ),
        )
}

fn is_brownfield_source_path(path: &str) -> bool {
    if path.replace('\\', "/").starts_with("knowledge/") {
        return false;
    }
    Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "rs" | "ts"
                    | "tsx"
                    | "js"
                    | "jsx"
                    | "py"
                    | "go"
                    | "java"
                    | "kt"
                    | "kts"
                    | "cs"
                    | "c"
                    | "h"
                    | "cc"
                    | "cpp"
                    | "hpp"
                    | "rb"
                    | "php"
                    | "swift"
                    | "sql"
                    | "sh"
                    | "ps1"
            )
        })
}

fn brownfield_ignore_button(
    ignored: bool,
    disabled: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let words = if ignored {
        "Map it again"
    } else {
        "Leave it out"
    };
    action("brownfield-ignore-source", None, words, false)
        .tab_index(0)
        .when(disabled, |button| {
            if profiles::active().is_v4() {
                button.opacity(0.5)
            } else {
                button.text_color(theme::text_subtle())
            }
        })
        .when(!disabled, |button| {
            button.on_click(cx.listener(move |model, _, _, cx| {
                model.set_active_brownfield_ignored(!ignored, cx);
            }))
        })
        .into_any_element()
}

fn brownfield_action_button(
    id: &'static str,
    label: &'static str,
    consent: bool,
    disabled: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    action(id, Some(Icon::RotateCw), label, false)
        .tab_index(0)
        .when(disabled, |button| {
            if profiles::active().is_v4() {
                button.opacity(0.5)
            } else {
                button.text_color(theme::text_subtle())
            }
        })
        .when(!disabled, |button| {
            button.on_click(cx.listener(move |model, _, _, cx| {
                model.set_confirm_brownfield_revoke(false, cx);
                model.set_brownfield_mapping_enabled(consent, cx);
            }))
        })
        .into_any_element()
}

fn brownfield_revoke_button(
    confirming: bool,
    disabled: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let words = if confirming {
        "Confirm: revoke it"
    } else {
        "Revoke consent"
    };
    action("brownfield-revoke", None, words, false)
        .tab_index(0)
        .when(
            confirming && (!disabled || profiles::active().is_v4()),
            |button| {
                button
                    .bg(theme::danger_soft())
                    .text_color(theme::pill_ink(theme::danger()))
            },
        )
        .when(disabled, |button| {
            if profiles::active().is_v4() {
                button.opacity(0.5)
            } else {
                button.text_color(theme::text_subtle())
            }
        })
        .when(!disabled, |button| {
            button.on_click(cx.listener(move |model, _, _, cx| {
                if confirming {
                    model.set_brownfield_mapping_enabled(false, cx);
                } else {
                    model.set_confirm_brownfield_revoke(true, cx);
                }
            }))
        })
        .into_any_element()
}

pub(crate) fn render_markdown_block(block: MarkdownBlock) -> AnyElement {
    render_markdown_block_owned_with(block, &mut |text| text.into_any_element())
}

// Owned consumers move their strings; the Companion borrows its cached AST.
// Keep both paths to avoid paying for a clone in either ownership mode.
pub(crate) fn render_markdown_block_owned_with(
    block: MarkdownBlock,
    text_element: &mut impl FnMut(String) -> AnyElement,
) -> AnyElement {
    match block {
        MarkdownBlock::Table { headers, rows } => div()
            .mb_3()
            .min_w_0()
            .border_1()
            .border_color(theme::border())
            .children(
                std::iter::once((true, headers))
                    .chain(rows.into_iter().map(|row| (false, row)))
                    .map(|(header, row)| {
                        div()
                            .flex()
                            .min_w_0()
                            .when(header, |row| {
                                row.bg(theme::surface_raised()).font_weight(theme::strong())
                            })
                            .children(row.into_iter().map(|text| {
                                div()
                                    .flex_1()
                                    .min_w(px(100.0))
                                    .p_2()
                                    .text_sm()
                                    .border_b_1()
                                    .border_r_1()
                                    .border_color(theme::border())
                                    .child(text_element(text))
                            }))
                    }),
            )
            .into_any_element(),
        MarkdownBlock::Heading { level, text } => div()
            .mt_2()
            .mb_2()
            .text_size(px(22.0 - f32::from(level) * 1.5))
            .font_weight(gpui::FontWeight::BOLD)
            .child(text_element(text))
            .into_any_element(),
        MarkdownBlock::Paragraph(text) => div()
            .mb_3()
            .text_sm()
            .line_height(px(22.0))
            .child(text_element(text))
            .into_any_element(),
        MarkdownBlock::CodeBlock { language, code } => div()
            .mb_3()
            .p_3()
            .rounded_md()
            .control_corners()
            .bg(theme::canvas())
            .font_family(theme::code_font())
            .text_sm()
            .child(text_element(format!(
                "{}\n{code}",
                language.unwrap_or_default()
            )))
            .into_any_element(),
        MarkdownBlock::Quote(text) => div()
            .mb_2()
            .pl_3()
            .border_l_2()
            .border_color(theme::accent())
            .text_color(theme::text_muted())
            .child(text_element(text))
            .into_any_element(),
        MarkdownBlock::ListItem(text) => div()
            .mb_1()
            .text_sm()
            .child(text_element(format!("• {text}")))
            .into_any_element(),
        MarkdownBlock::Rule => div()
            .my_3()
            .h(px(1.0))
            .bg(theme::border())
            .into_any_element(),
    }
}

/// The callback supplies a neutral text container without typography overrides.
/// Paragraph spacing and typography reuse that container, keeping native layout.
pub(crate) fn render_markdown_block_with(
    block: &MarkdownBlock,
    text_element: &mut impl FnMut(&str) -> Div,
) -> AnyElement {
    match block {
        MarkdownBlock::Table { headers, rows } => div()
            .mb_3()
            .min_w_0()
            .border_1()
            .border_color(theme::border())
            .children(
                std::iter::once((true, headers))
                    .chain(rows.iter().map(|row| (false, row)))
                    .map(|(header, row)| {
                        div()
                            .flex()
                            .min_w_0()
                            .when(header, |row| {
                                row.bg(theme::surface_raised()).font_weight(theme::strong())
                            })
                            .children(row.iter().map(|text| {
                                div()
                                    .flex_1()
                                    .min_w(px(100.0))
                                    .p_2()
                                    .text_sm()
                                    .border_b_1()
                                    .border_r_1()
                                    .border_color(theme::border())
                                    .child(text_element(text))
                            }))
                    }),
            )
            .into_any_element(),
        MarkdownBlock::Heading { level, text } => div()
            .mt_2()
            .mb_2()
            .text_size(px(22.0 - f32::from(*level) * 1.5))
            .font_weight(gpui::FontWeight::BOLD)
            .child(text_element(text))
            .into_any_element(),
        MarkdownBlock::Paragraph(text) => text_element(text)
            .mb_3()
            .text_sm()
            .line_height(px(22.0))
            .into_any_element(),
        MarkdownBlock::CodeBlock { language, code } => div()
            .mb_3()
            .p_3()
            .rounded_md()
            .control_corners()
            .bg(theme::canvas())
            .font_family(theme::code_font())
            .text_sm()
            .child(text_element(&format!(
                "{}\n{code}",
                language.as_deref().unwrap_or_default()
            )))
            .into_any_element(),
        MarkdownBlock::Quote(text) => div()
            .mb_2()
            .pl_3()
            .border_l_2()
            .border_color(theme::accent())
            .text_color(theme::text_muted())
            .child(text_element(text))
            .into_any_element(),
        MarkdownBlock::ListItem(text) => div()
            .mb_1()
            .text_sm()
            .child(text_element(&format!("• {text}")))
            .into_any_element(),
        MarkdownBlock::Rule => div()
            .my_3()
            .h(px(1.0))
            .bg(theme::border())
            .into_any_element(),
    }
}
