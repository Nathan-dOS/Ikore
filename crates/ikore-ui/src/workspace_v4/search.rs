//! The field of the top line (`R57`): files by name, in the order of what the developer uses
//! and what agents work on; `@` symbols, `#` text of every file, `:` a line.

use crate::appearance::geometry::Surface;
use std::collections::HashMap;

use gpui::{
    AnyElement, Context, Entity, HighlightStyle, KeyDownEvent, StyledText, Window, deferred, div,
    prelude::*, px,
};

use super::nav::Open;
use super::tree::{frecency, key_of};
use super::{Entrance, FileKey, Root};
use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::text_input::NativeTextInput;
use crate::theme;
use crate::widgets::icon;

const WIDTH: f32 = 300.0;
const MOST: usize = 40;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Hit {
    pub(crate) key: FileKey,
    pub(crate) line: Option<usize>,
    /// What is written first.
    pub(crate) title: String,
    /// Where the query matched in the title.
    pub(crate) matched: Vec<usize>,
    pub(crate) detail: String,
    pub(crate) glyph: Icon,
}

/// Letters of `query` in order in `text`: the score (higher is better) and where they are.
pub(crate) fn fuzzy(query: &str, text: &str) -> Option<(i64, Vec<usize>)> {
    let lower = text.to_lowercase();
    if lower.len() != text.len() {
        // Offsets would not line up: fall back to a plain containment.
        return lower
            .contains(&query.to_lowercase())
            .then_some((1, Vec::new()));
    }
    let mut at = 0;
    let mut matched = Vec::new();
    let mut score = 0i64;
    let mut previous = None;
    for wanted in query.to_lowercase().chars() {
        let found = lower[at..].find(wanted)? + at;
        score += 10;
        if previous == Some(found.wrapping_sub(1)) {
            score += 15;
        }
        if found == 0
            || matches!(
                lower.as_bytes().get(found - 1),
                Some(b'/' | b'_' | b'-' | b'.' | b' ')
            )
        {
            score += 12;
        }
        previous = Some(found);
        matched.push(found);
        at = found + wanted.len_utf8();
    }
    score -= lower.len() as i64 / 6;
    Some((score, matched))
}

/// [`fuzzy`]'s score for a lowercase query, without making anything for the usual ASCII names.
fn score_of(query: &str, text: &str) -> Option<i64> {
    if !text.is_ascii() || !query.is_ascii() {
        return fuzzy(query, text).map(|(score, _)| score);
    }
    let text = text.as_bytes();
    let (mut at, mut score, mut previous) = (0, 0i64, None);
    for &wanted in query.as_bytes() {
        let found = at
            + text[at..]
                .iter()
                .position(|byte| byte.to_ascii_lowercase() == wanted)?;
        score += 10;
        if previous == Some(found.wrapping_sub(1)) {
            score += 15;
        }
        if found == 0 || matches!(text[found - 1], b'/' | b'_' | b'-' | b'.' | b' ') {
            score += 12;
        }
        previous = Some(found);
        at = found + 1;
    }
    Some(score - text.len() as i64 / 6)
}

impl AppModel {
    pub(crate) fn ws_search_input(&mut self, cx: &mut Context<Self>) -> Entity<NativeTextInput> {
        if let Some(input) = &self.workspace_v4.search {
            return input.clone();
        }
        let input = cx.new(|cx| {
            NativeTextInput::new("Go to a file, @symbol, #text or :line", cx)
                .compact()
                .leading_inset(px(20.0))
        });
        cx.observe(&input, |model, input, cx| {
            let query = input.read(cx).value().to_owned();
            // The field also notifies for its caret.
            if query != model.workspace_v4.search_query {
                model.ws_look_for(query, cx);
            }
        })
        .detach();
        self.workspace_v4.search = Some(input.clone());
        input
    }

    /// The best files for the words typed. Every file is scored without making anything; only
    /// the ones shown are built.
    fn ws_file_hits(&self, query: &str) -> Vec<Hit> {
        let state = &self.workspace_v4;
        let now = state.now();
        let listing = &state.listing;
        let used: HashMap<&str, i64> = state
            .visits
            .iter()
            .map(|(id, visits)| (id.as_str(), (frecency(visits, now) / 20) as i64))
            .collect();
        let held: HashMap<&str, &str> = state
            .agents
            .holders
            .iter()
            .map(|holder| (holder.path.as_str(), holder.agent.as_str()))
            .collect();
        let needle = query.to_lowercase();
        let project = listing
            .entries
            .iter()
            .filter(|entry| !entry.folder && !entry.ignored)
            .map(|entry| (Root::Project, "", entry.path.as_str()));
        let others = listing.roots.iter().flat_map(|extra| {
            extra
                .files
                .iter()
                .map(|path| (extra.root, extra.title.as_str(), path.as_str()))
        });
        let mut scored: Vec<(i64, &str, Root, &str, &str)> = project
            .chain(others)
            .filter_map(|(root, title, path)| {
                let name = path.rsplit('/').next().unwrap_or(path);
                let mut score = if needle.is_empty() {
                    0
                } else {
                    match score_of(&needle, name) {
                        Some(score) => score,
                        None => score_of(&needle, path)? - 40,
                    }
                };
                if root == Root::Project {
                    score += used.get(path).copied().unwrap_or(0);
                    if held.contains_key(path) {
                        score += 30;
                    }
                }
                Some((score, name, root, title, path))
            })
            .collect();
        let better = |a: &(i64, &str, Root, &str, &str), b: &(i64, &str, Root, &str, &str)| {
            b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1))
        };
        if scored.len() > MOST {
            scored.select_nth_unstable_by(MOST - 1, better);
            scored.truncate(MOST);
        }
        scored.sort_by(better);
        scored
            .into_iter()
            .map(|(_, name, root, title, path)| {
                let key = FileKey {
                    root,
                    path: path.to_owned(),
                };
                let live = held
                    .get(path)
                    .filter(|_| root == Root::Project)
                    .map(|agent| format!("{agent} writes it"));
                let folder = if key.folder().is_empty() {
                    title.to_owned()
                } else {
                    key.folder().to_owned()
                };
                let matched = fuzzy(&needle, name).map(|(_, matched)| matched);
                let (glyph, _) = super::view::file_icon(&key);
                Hit {
                    title: name.to_owned(),
                    matched: matched.unwrap_or_default(),
                    detail: live.unwrap_or(folder),
                    line: None,
                    glyph,
                    key,
                }
            })
            .collect()
    }

    pub(crate) fn ws_look_for(&mut self, query: String, cx: &mut Context<Self>) {
        self.workspace_v4.search_query = query.clone();
        self.workspace_v4.search_open = !query.is_empty();
        self.workspace_v4.search_row = 0;
        self.workspace_v4.search_task = None;
        let trimmed = query.trim();
        if let Some(symbol) = trimmed.strip_prefix('@') {
            let mut hits = Vec::new();
            let current = self.workspace_v4.current.clone();
            let mut docs: Vec<_> = self.workspace_v4.docs.values().cloned().collect();
            docs.sort_by_key(|doc| Some(&doc.key) != current.as_ref());
            for doc in docs {
                for each in doc.symbols.iter() {
                    if let Some((_, matched)) = fuzzy(symbol, &each.name) {
                        hits.push(Hit {
                            key: doc.key.clone(),
                            line: Some(each.line),
                            title: each.name.clone(),
                            matched,
                            detail: format!("{}:{}", doc.key.name(), each.line),
                            glyph: Icon::Braces,
                        });
                    }
                }
                if hits.len() >= MOST {
                    break;
                }
            }
            hits.truncate(MOST);
            self.workspace_v4.search_hits = hits;
        } else if let Some(line) = trimmed.strip_prefix(':') {
            self.workspace_v4.search_hits =
                match (line.parse::<usize>(), &self.workspace_v4.current) {
                    (Ok(line), Some(key)) if line > 0 => vec![Hit {
                        key: key.clone(),
                        line: Some(line),
                        title: format!("Line {line}"),
                        matched: Vec::new(),
                        detail: key.name().to_owned(),
                        glyph: Icon::ArrowRight,
                    }],
                    _ => Vec::new(),
                };
        } else if let Some(text) = trimmed.strip_prefix('#') {
            self.workspace_v4.search_hits = Vec::new();
            let text = text.to_owned();
            let (Some(root), Some(backend)) = (self.ws_root(cx), self.workspace_v4.backend.clone())
            else {
                return;
            };
            let files: Vec<String> = self
                .workspace_v4
                .listing
                .entries
                .iter()
                .filter(|entry| !entry.folder && !entry.ignored)
                .map(|entry| entry.path.clone())
                .collect();
            let timer = cx
                .background_executor()
                .timer(std::time::Duration::from_millis(180));
            self.workspace_v4.search_task = Some(cx.spawn(async move |this, cx| {
                timer.await;
                let Ok(found) = backend.search(root, files, text.clone()).await else {
                    return;
                };
                let _ = this.update(cx, |model, cx| {
                    model.workspace_v4.search_hits = found
                        .into_iter()
                        .take(MOST)
                        .map(|hit| {
                            let key = key_of(&hit.path);
                            let matched = fuzzy(&text, &hit.text)
                                .map(|(_, matched)| matched)
                                .unwrap_or_default();
                            Hit {
                                detail: format!("{}:{}", key.name(), hit.line),
                                line: Some(hit.line),
                                title: hit.text,
                                matched,
                                glyph: Icon::Search,
                                key,
                            }
                        })
                        .collect();
                    cx.notify();
                });
            }));
        } else {
            self.workspace_v4.search_hits = self.ws_file_hits(trimmed);
        }
        cx.notify();
    }

    pub(crate) fn ws_pick(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hit) = self.workspace_v4.search_hits.get(at).cloned() else {
            return;
        };
        self.ws_clear_search(cx);
        self.shell_focus.focus(window);
        self.ws_open(
            hit.key,
            Open {
                line: hit.line,
                entrance: Some(Entrance::Open),
                remember: true,
                ..Open::default()
            },
            cx,
        );
    }

    pub(crate) fn ws_clear_search(&mut self, cx: &mut Context<Self>) {
        self.workspace_v4.search_open = false;
        self.workspace_v4.search_hits.clear();
        self.workspace_v4.search_task = None;
        if let Some(input) = self.workspace_v4.search.clone() {
            input.update(cx, |input, cx| input.set_value("", cx));
        }
        cx.notify();
    }
}

pub(crate) fn field(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.workspace_v4;
    let Some(input) = state.search.clone() else {
        return div().into_any_element();
    };
    div()
        .id("ws-search")
        .debug_selector(|| "ws-search".into())
        .relative()
        .w(px(WIDTH))
        .flex_shrink_0()
        .capture_key_down(cx.listener(|model, event: &KeyDownEvent, window, cx| {
            let last = model.workspace_v4.search_hits.len().saturating_sub(1);
            match event.keystroke.key.as_str() {
                "escape" => {
                    model.ws_clear_search(cx);
                    model.shell_focus.focus(window);
                }
                "down" => {
                    model.workspace_v4.search_row = (model.workspace_v4.search_row + 1).min(last);
                }
                "up" => {
                    model.workspace_v4.search_row = model.workspace_v4.search_row.saturating_sub(1);
                }
                "enter" => {
                    let at = model.workspace_v4.search_row;
                    model.ws_pick(at, window, cx);
                }
                _ => return,
            }
            cx.notify();
            cx.stop_propagation();
        }))
        .child(input)
        .child(div().absolute().left(px(9.0)).top(px(8.0)).child(icon(
            Icon::Search,
            px(13.0),
            theme::text_subtle(),
        )))
        .when(state.search_open, |field| {
            field.child(deferred(results(model, cx)).with_priority(3))
        })
        .into_any_element()
}

pub(crate) fn selected_hit_ground() -> gpui::Rgba {
    if crate::appearance::profiles::active().is_v4() {
        theme::mix(theme::text(), theme::surface_raised(), 0.10)
    } else {
        theme::accent_soft()
    }
}

fn results(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.workspace_v4;
    // The one `Enter` opens is told apart from the one under the pointer.
    let lit = selected_hit_ground();
    let rows = state.search_hits.iter().enumerate().map(|(at, hit)| {
        let highlights = hit
            .matched
            .iter()
            .filter(|&&i| i < hit.title.len() && hit.title.is_char_boundary(i))
            .map(|&i| {
                let end = i + hit.title[i..].chars().next().map_or(1, char::len_utf8);
                (
                    i..end,
                    HighlightStyle {
                        color: Some(theme::accent().into()),
                        font_weight: Some(theme::strong()),
                        // In most looks the action colour is close to the text.
                        underline: (!crate::appearance::profiles::active().is_v4()).then(|| {
                            gpui::UnderlineStyle {
                                thickness: px(1.0),
                                color: Some(theme::accent().into()),
                                wavy: false,
                            }
                        }),
                        ..Default::default()
                    },
                )
            });
        let (_, ink) = super::view::file_icon(&hit.key);
        div()
            .id(("ws-hit", at))
            .debug_selector(move || format!("ws-hit:{at}"))
            .flex_shrink_0()
            .h(px(30.0))
            .mx(px(6.0))
            .px(px(8.0))
            .rounded(px(7.0))
            .row_corners()
            .flex()
            .items_center()
            .gap(px(8.0))
            .cursor_pointer()
            .when(at == state.search_row, |row| row.bg(lit))
            .hover(|row| row.bg(theme::surface_hover()))
            .on_click(cx.listener(move |model, _, window, cx| model.ws_pick(at, window, cx)))
            .child(icon(hit.glyph, px(14.0), ink))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.5))
                    .child(StyledText::new(hit.title.clone()).with_highlights(highlights)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .max_w(px(200.0))
                    .truncate()
                    .text_size(px(11.5))
                    .text_color(theme::text_subtle())
                    .child(hit.detail.clone()),
            )
    });
    let empty = state.search_hits.is_empty();
    crate::sheet::look(
        div()
            .id("ws-results")
            .debug_selector(|| "ws-results".into())
            .occlude()
            .absolute()
            .top(px(34.0))
            .right_0()
            .w(px(460.0))
            .max_h(px(420.0))
            .overflow_y_scroll()
            .py(px(6.0))
            .flex()
            .flex_col(),
    )
    .on_mouse_down_out(cx.listener(|model, _, _, cx| {
        model.workspace_v4.search_open = false;
        cx.notify();
    }))
    .when(empty, |sheet| {
        sheet.child(
            div()
                .px(px(14.0))
                .py(px(8.0))
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child(if state.loading {
                    "Reading the project…"
                } else {
                    "Nothing matches."
                }),
        )
    })
    .children(rows)
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quick_score_is_the_fuzzy_score() {
        for (query, text) in [
            ("ca", "camera.rs"),
            ("cz", "observatory/components/canvas-zoom.md"),
            ("frame_012", "bench/frames/part_00/frame_00123.json"),
            ("x", "camera.rs"),
            ("zoom", "Zoom.RS"),
        ] {
            assert_eq!(
                score_of(query, text),
                fuzzy(query, text).map(|(score, _)| score),
                "{query} in {text}"
            );
        }
    }

    #[test]
    fn letters_in_order_match_and_word_starts_score_higher() {
        let (start, matched) = fuzzy("cz", "canvas_zoom.rs").unwrap();
        assert_eq!(matched, [0, 7]);
        let (middle, _) = fuzzy("cz", "xcxzx").unwrap();
        assert!(start > middle);
        assert!(fuzzy("zz", "canvas.rs").is_none());
    }
}
