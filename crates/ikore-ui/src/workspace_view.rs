//! What other screens share with the Workspace: the consent to map a project that has code
//! (`I96`) and the plain Markdown blocks of the chat, the notes and the reviews.

use std::path::Path;

use gpui::{AnyElement, Context, Div, IntoElement, div, prelude::*, px};
use ikore_editor::MarkdownBlock;

use crate::app_model::AppModel;
use crate::theme;
use crate::workspace::{BrownfieldOnboardingModel, BrownfieldOnboardingState};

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
        let languages = inventory
            .languages
            .iter()
            .map(|item| format!("{} ({})", item.language, item.file_count))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "{} sources · {} manifests · {} entry points · languages: {}{}",
            inventory.source_files,
            inventory.manifests.len(),
            inventory.entry_points.len(),
            if languages.is_empty() {
                "unidentified"
            } else {
                &languages
            },
            if inventory.coverage.truncated {
                " · partial coverage"
            } else {
                ""
            }
        )
    });
    let consent_pending = onboarding.state == BrownfieldOnboardingState::Pending;
    let active_source = active_path.filter(|path| is_brownfield_source_path(path));
    let active_is_ignored = active_source
        .as_ref()
        .is_some_and(|path| onboarding.ignored_paths.binary_search(path).is_ok());

    div()
        .p_3()
        .rounded_md()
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
                .gap_2()
                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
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
            card.child(div().text_sm().child(summary))
        })
        .when_some(
            (onboarding.state == BrownfieldOnboardingState::Enabled)
                .then_some(active_source)
                .flatten(),
            |card, path| {
                card.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme::text_muted())
                                .child(format!("Selected source: {path}")),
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
                .gap_2()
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
    crate::widgets::button_frame(
        div().id("brownfield-ignore-source"),
        crate::widgets::ButtonVariant::Secondary,
        !disabled,
    )
    .when(!disabled, |button| {
        button.on_click(cx.listener(move |model, _, _, cx| {
            model.set_active_brownfield_ignored(!ignored, cx);
        }))
    })
    .child(if ignored {
        "Map it again"
    } else {
        "Ignore in map"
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
    crate::widgets::button_frame(
        div().id(id),
        if consent {
            crate::widgets::ButtonVariant::Primary
        } else {
            crate::widgets::ButtonVariant::Secondary
        },
        !disabled,
    )
    .when(!disabled, |button| {
        button.on_click(cx.listener(move |model, _, _, cx| {
            model.set_confirm_brownfield_revoke(false, cx);
            model.set_brownfield_mapping_enabled(consent, cx);
        }))
    })
    .child(label)
    .into_any_element()
}

fn brownfield_revoke_button(
    confirming: bool,
    disabled: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    crate::widgets::button_frame(
        div().id("brownfield-revoke").tab_index(0),
        crate::widgets::ButtonVariant::Danger,
        !disabled,
    )
    .when(!disabled && confirming, |button| {
        button
            .bg(theme::danger())
            .border_color(theme::danger())
            .text_color(theme::canvas())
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
    .child(if confirming {
        "Confirm revocation"
    } else {
        "Revoke consent"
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
                                row.bg(theme::surface_raised())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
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
            .bg(theme::canvas())
            .font_family(theme::FONT_MONO)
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
                                row.bg(theme::surface_raised())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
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
            .bg(theme::canvas())
            .font_family(theme::FONT_MONO)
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
