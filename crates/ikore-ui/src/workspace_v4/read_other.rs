//! The readers of the other types: APIs and schemas, the app's drawings, environment values,
//! notebooks, pages, pictures, archives and the cards of what the app does not open.

use std::sync::Arc;

use gpui::{
    AnyElement, Context, Div, Empty, FontWeight, PathBuilder, Rgba, SharedString, canvas, div, img,
    point, prelude::*, px, size,
};
use ikore_editor::data::Value;
use ikore_editor::rich::parse_rich;
use ikore_editor::tables::EnvLine;

use super::view_bars::action;
use super::{Comparison, FileKey, ImageZoom, Mode, files};
use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::icon;

/// A scrolling page of the measure of the reader.
fn scrolled(id: &'static str, content: Vec<AnyElement>, model: &AppModel) -> AnyElement {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&model.workspace_v4.body_scroll)
        .text_color(theme::text())
        .child(
            div().w_full().flex().justify_center().px(px(28.0)).child(
                div()
                    .w_full()
                    .max_w(px(820.0))
                    .py(px(18.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .children(content),
            ),
        )
        .into_any_element()
}

fn title(text: impl Into<String>, side: Option<String>) -> AnyElement {
    div()
        .flex()
        .items_baseline()
        .gap(px(10.0))
        .child(
            div()
                .text_size(px(20.0))
                .font_weight(FontWeight::BOLD)
                .child(text.into()),
        )
        .children(side.map(|side| {
            div()
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child(side)
        }))
        .into_any_element()
}

fn subtitle(text: impl Into<String>) -> AnyElement {
    div()
        .pt(px(12.0))
        .pb(px(4.0))
        .border_b_1()
        .border_color(theme::border())
        .text_size(px(14.0))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
        .into_any_element()
}

fn words(text: impl Into<String>) -> AnyElement {
    div()
        .text_size(px(12.5))
        .line_height(px(20.0))
        .text_color(theme::text_muted())
        .child(text.into())
        .into_any_element()
}

// ------------------------------------------------------------------ OpenAPI and JSON Schema

fn method_ink(method: &str) -> Rgba {
    match method {
        "get" => theme::running(),
        "post" => theme::success(),
        "put" | "patch" => theme::warning(),
        "delete" => theme::danger(),
        _ => theme::gray(),
    }
}

const METHODS: [&str; 7] = ["get", "post", "put", "patch", "delete", "head", "options"];

struct Endpoint<'v> {
    method: &'static str,
    path: &'v str,
    operation: &'v Value,
    tag: &'v str,
}

fn endpoints(api: &Value) -> Vec<Endpoint<'_>> {
    let mut out = Vec::new();
    for (path, item) in api.get("paths").map(Value::entries).unwrap_or_default() {
        for method in METHODS {
            if let Some(operation) = item.get(method) {
                let tag = operation
                    .get("tags")
                    .and_then(|tags| tags.items().first())
                    .and_then(Value::text)
                    .unwrap_or("Other");
                out.push(Endpoint {
                    method,
                    path,
                    operation,
                    tag,
                });
            }
        }
    }
    out
}

pub(crate) fn openapi(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let Some(api) = doc.value.clone() else {
        return super::read_code::source(model, doc, cx);
    };
    let info = api.get("info");
    let name = info
        .and_then(|info| info.get("title"))
        .and_then(Value::text)
        .unwrap_or("API");
    let version = info
        .and_then(|info| info.get("version"))
        .map(Value::preview)
        .map(|v| v.trim_matches('"').to_owned());
    let mut content = vec![title(name, version.map(|v| format!("version {v}")))];
    if let Some(text) = info
        .and_then(|info| info.get("description"))
        .and_then(Value::text)
    {
        content.push(words(text));
    }
    let all = endpoints(&api);
    content.push(words(format!(
        "{} {} · click one for what it takes and gives",
        all.len(),
        if all.len() == 1 {
            "endpoint"
        } else {
            "endpoints"
        }
    )));
    let mut tag = "";
    for (at, endpoint) in all.iter().enumerate() {
        if endpoint.tag != tag {
            tag = endpoint.tag;
            content.push(subtitle(tag));
        }
        let open = model.workspace_v4.open_cells.contains(&at);
        let ink = method_ink(endpoint.method);
        let summary = endpoint
            .operation
            .get("summary")
            .and_then(Value::text)
            .unwrap_or_default()
            .to_owned();
        let row = div()
            .id(("ws-endpoint", at))
            .debug_selector(move || format!("ws-endpoint:{at}"))
            .h(px(30.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|s| s.bg(theme::surface_hover()))
            .on_click(cx.listener(move |model, _, _, cx| {
                if !model.workspace_v4.open_cells.remove(&at) {
                    model.workspace_v4.open_cells.insert(at);
                }
                cx.notify();
            }))
            .child(
                div()
                    .w(px(58.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .rounded(px(4.0))
                    .bg(theme::mix(ink, theme::surface(), 0.16))
                    .font_family(theme::FONT_MONO)
                    .text_size(px(10.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(ink)
                    .child(endpoint.method.to_uppercase()),
            )
            .child(
                div()
                    .font_family(theme::FONT_MONO)
                    .text_size(px(12.5))
                    .child(endpoint.path.to_owned()),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(theme::text_subtle())
                    .child(summary),
            );
        content.push(row.into_any_element());
        if open {
            content.push(operation(endpoint.operation));
        }
    }
    scrolled("ws-openapi", content, model)
}

fn operation(operation: &Value) -> AnyElement {
    let mut lines: Vec<AnyElement> = Vec::new();
    for parameter in operation
        .get("parameters")
        .map(Value::items)
        .unwrap_or_default()
    {
        let name = parameter.get("name").and_then(Value::text).unwrap_or("?");
        let place = parameter.get("in").and_then(Value::text).unwrap_or("");
        let required = parameter.get("required") == Some(&Value::Bool(true));
        lines.push(property_line(
            name,
            &schema_type(parameter.get("schema")),
            &format!("{place}{}", if required { " · required" } else { "" }),
            0,
        ));
    }
    for (status, response) in operation
        .get("responses")
        .map(Value::entries)
        .unwrap_or_default()
    {
        let what = response
            .get("description")
            .and_then(Value::text)
            .unwrap_or_default();
        lines.push(property_line(status, "response", what, 0));
    }
    div()
        .ml(px(68.0))
        .mb(px(6.0))
        .pl(px(10.0))
        .border_l_2()
        .border_color(theme::border())
        .flex()
        .flex_col()
        .children(lines)
        .into_any_element()
}

fn schema_type(schema: Option<&Value>) -> String {
    let Some(schema) = schema else {
        return "any".into();
    };
    if let Some(reference) = schema.get("$ref").and_then(Value::text) {
        return reference.rsplit('/').next().unwrap_or(reference).to_owned();
    }
    match schema.get("type").and_then(Value::text) {
        Some("array") => format!("{}[]", schema_type(schema.get("items"))),
        Some(kind) => kind.to_owned(),
        None if schema.get("enum").is_some() => "enum".into(),
        None => "object".into(),
    }
}

fn property_line(name: &str, kind: &str, what: &str, depth: usize) -> AnyElement {
    div()
        .min_h(px(24.0))
        .pl(px(depth as f32 * 18.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .border_b_1()
        .border_color(theme::border())
        .text_size(px(12.0))
        .child(
            div()
                .w(px(180.0))
                .flex_shrink_0()
                .truncate()
                .font_family(theme::FONT_MONO)
                .text_color(theme::running())
                .child(name.to_owned()),
        )
        .child(
            div()
                .w(px(90.0))
                .flex_shrink_0()
                .truncate()
                .font_family(theme::FONT_MONO)
                .text_color(theme::amber())
                .child(kind.to_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(theme::text_muted())
                .child(what.to_owned()),
        )
        .into_any_element()
}

/// The blocks of a Markdown cell, parsed once for the same words.
fn parsed(source: &str) -> std::rc::Rc<Vec<ikore_editor::rich::Block>> {
    super::read_page::kept(("notebook", source), || parse_rich(source))
}

fn properties(schema: &Value, depth: usize, out: &mut Vec<AnyElement>) {
    if depth > 6 || out.len() > 500 {
        return;
    }
    let required: Vec<&str> = schema
        .get("required")
        .map(|r| r.items().iter().filter_map(Value::text).collect())
        .unwrap_or_default();
    let fields = schema.get("properties").or_else(|| {
        schema
            .get("items")
            .and_then(|items| items.get("properties"))
    });
    for (name, property) in fields.map(Value::entries).unwrap_or_default() {
        let mut what = property
            .get("description")
            .and_then(Value::text)
            .unwrap_or_default()
            .to_owned();
        if let Some(values) = property.get("enum") {
            let values: Vec<String> = values
                .items()
                .iter()
                .map(|v| v.preview().trim_matches('"').to_owned())
                .collect();
            what = format!("{what} one of: {}", values.join(", "))
                .trim()
                .to_owned();
        }
        let name = if required.contains(&name.as_str()) {
            format!("{name} *")
        } else {
            name.clone()
        };
        out.push(property_line(
            &name,
            &schema_type(Some(property)),
            &what,
            depth,
        ));
        properties(property, depth + 1, out);
    }
}

pub(crate) fn schema(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let Some(schema) = doc.value.clone() else {
        return super::read_code::source(model, doc, cx);
    };
    let name = schema
        .get("title")
        .and_then(Value::text)
        .unwrap_or_else(|| doc.key.name())
        .to_owned();
    let mut content = vec![title(name, Some(schema_type(Some(&schema))))];
    if let Some(text) = schema.get("description").and_then(Value::text) {
        content.push(words(text));
    }
    content.push(words("Fields with * are required."));
    properties(&schema, 0, &mut content);
    scrolled("ws-schema", content, model)
}

// ------------------------------------------------------------------ drawings

#[derive(Debug, Clone)]
struct Shape {
    kind: String,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    label: String,
    stroke: String,
}

fn number_of(value: Option<&Value>) -> f32 {
    match value {
        Some(Value::Number(n)) => n.parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn shape_name(value: Option<&Value>) -> String {
    match value {
        Some(Value::Text(name)) => name.to_ascii_lowercase(),
        Some(map @ Value::Map(entries)) => map
            .get("type")
            .or_else(|| map.get("kind"))
            .and_then(Value::text)
            .map(str::to_ascii_lowercase)
            .or_else(|| entries.first().map(|(k, _)| k.to_ascii_lowercase()))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// The elements of a drawing the app saved, wherever the file keeps them.
fn elements(value: &Value) -> Vec<Shape> {
    let list = value
        .get("elements")
        .or_else(|| value.get("scene").and_then(|scene| scene.get("elements")));
    list.map(Value::items)
        .unwrap_or_default()
        .iter()
        .take(2_000)
        .map(|element| Shape {
            kind: shape_name(element.get("shape")),
            x: number_of(element.get("x")),
            y: number_of(element.get("y")),
            w: number_of(element.get("width")),
            h: number_of(element.get("height")),
            label: element
                .get("label")
                .and_then(Value::text)
                .unwrap_or_default()
                .to_owned(),
            stroke: element
                .get("stroke_color")
                .and_then(Value::text)
                .unwrap_or_default()
                .to_ascii_lowercase(),
        })
        .collect()
}

fn stroke_ink(name: &str) -> Rgba {
    match name {
        "accent" | "cyan" => theme::accent(),
        "purple" | "violet" => theme::purple(),
        "success" | "green" => theme::success(),
        "warning" | "yellow" => theme::warning(),
        "danger" | "red" => theme::danger(),
        "orange" => theme::amber(),
        "blue" => theme::running(),
        _ => theme::text_muted(),
    }
}

pub(crate) fn drawing(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let Some(value) = doc.value.clone() else {
        return super::read_code::source(model, doc, cx);
    };
    let shapes = elements(&value);
    if shapes.is_empty() {
        return super::read_code::empty("This drawing has nothing on it.");
    }
    let left = shapes
        .iter()
        .map(|s| s.x.min(s.x + s.w))
        .fold(f32::MAX, f32::min);
    let top = shapes
        .iter()
        .map(|s| s.y.min(s.y + s.h))
        .fold(f32::MAX, f32::min);
    let right = shapes
        .iter()
        .map(|s| s.x.max(s.x + s.w))
        .fold(f32::MIN, f32::max);
    let bottom = shapes
        .iter()
        .map(|s| s.y.max(s.y + s.h))
        .fold(f32::MIN, f32::max);
    let (width, height) = ((right - left).max(1.0), (bottom - top).max(1.0));
    // As wide as the column it sits in, once the column is measured.
    let column = model.workspace_v4.page_width.get();
    let room = if column > 0.0 {
        (column - 26.0).clamp(120.0, 760.0)
    } else {
        690.0
    };
    let scale = (room / width).min(520.0 / height).min(1.0);
    let lines = shapes
        .iter()
        .filter(|s| matches!(s.kind.as_str(), "arrow" | "line" | "connector"))
        .count();
    let boxes = shapes.len() - lines;
    let drawn = shapes.clone();
    let painted = canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let at = |x: f32, y: f32| {
                point(
                    bounds.origin.x + px((x - left) * scale + 12.0),
                    bounds.origin.y + px((y - top) * scale + 12.0),
                )
            };
            for shape in &drawn {
                let ink = stroke_ink(&shape.stroke);
                let a = at(shape.x, shape.y);
                let b = at(shape.x + shape.w, shape.y + shape.h);
                let rect = gpui::Bounds::new(a, size(b.x - a.x, b.y - a.y));
                let mid = point((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
                let mut stroke = |points: &[gpui::Point<gpui::Pixels>]| {
                    let mut path = PathBuilder::stroke(px(1.4));
                    if let Some((first, rest)) = points.split_first() {
                        path.move_to(*first);
                        rest.iter().for_each(|p| path.line_to(*p));
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, ink);
                    }
                };
                match shape.kind.as_str() {
                    "arrow" | "line" | "connector" => {
                        stroke(&[a, b]);
                        if shape.kind != "line" {
                            let (dx, dy) = (f32::from(b.x - a.x), f32::from(b.y - a.y));
                            let length = (dx * dx + dy * dy).sqrt().max(0.001);
                            let (dx, dy) = (dx / length, dy / length);
                            let back = |side: f32| {
                                point(
                                    b.x - px(dx * 9.0 + dy * side),
                                    b.y - px(dy * 9.0 - dx * side),
                                )
                            };
                            stroke(&[back(4.5), b, back(-4.5)]);
                        }
                    }
                    "diamond" => stroke(&[
                        point(mid.x, a.y),
                        point(b.x, mid.y),
                        point(mid.x, b.y),
                        point(a.x, mid.y),
                        point(mid.x, a.y),
                    ]),
                    "text" => {}
                    "ellipse" => window.paint_quad(gpui::quad(
                        rect,
                        rect.size.height / 2.0,
                        theme::surface(),
                        px(1.4),
                        ink,
                        gpui::BorderStyle::Solid,
                    )),
                    _ => window.paint_quad(gpui::quad(
                        rect,
                        px(8.0 * scale),
                        theme::surface(),
                        px(1.4),
                        ink,
                        gpui::BorderStyle::Solid,
                    )),
                }
                if !shape.label.is_empty() {
                    let size_px = px((13.0 * scale).max(9.0));
                    for (line_at, line) in shape.label.lines().enumerate() {
                        let shaped = window.text_system().shape_line(
                            SharedString::from(line.to_owned()),
                            size_px,
                            &[gpui::TextRun {
                                len: line.len(),
                                font: gpui::font(theme::FONT_UI),
                                color: theme::text().into(),
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            }],
                            None,
                        );
                        let count = shape.label.lines().count() as f32;
                        let y = mid.y + size_px * 1.3 * (line_at as f32 - count / 2.0);
                        let origin = point(mid.x - shaped.width / 2.0, y);
                        let _ = shaped.paint(origin, size_px * 1.3, window, cx);
                    }
                }
            }
        },
    )
    .w(px(width * scale + 24.0))
    .h(px(height * scale + 24.0));
    let head = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(15.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(doc.key.name().to_owned()),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child(format!(
                    "drawing of the app · {boxes} shapes · {lines} arrows"
                )),
        )
        .child(div().flex_1())
        .child(
            action(
                "ws-open-canvas",
                Some(Icon::Workflow),
                "Open in the canvas",
                false,
            )
            .on_click(cx.listener(|model, _, _, cx| model.ws_to_canvas(cx))),
        );
    scrolled(
        "ws-drawing",
        vec![
            head.into_any_element(),
            div()
                .rounded(px(10.0))
                .border_1()
                .border_color(theme::border())
                .bg(theme::bg())
                .relative()
                .flex()
                .justify_center()
                .child(super::read_page::measure_column(model))
                .child(painted)
                .into_any_element(),
        ],
        model,
    )
}

// ------------------------------------------------------------------ environment values

pub(crate) fn env(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let mut content = vec![
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(8.0))
            .bg(theme::bg())
            .text_size(px(12.5))
            .text_color(theme::text_muted())
            .child(icon(Icon::Lock, px(13.0), theme::text_muted()))
            .child("Every value is hidden. Show reveals one at a time, until you leave the file.")
            .into_any_element(),
    ];
    for (at, line) in doc.env.iter().enumerate() {
        match line {
            EnvLine::Blank => {}
            EnvLine::Comment(text) => content.push(
                div()
                    .px(px(12.0))
                    .py(px(4.0))
                    .font_family(theme::FONT_MONO)
                    .text_size(px(12.0))
                    .text_color(theme::text_subtle())
                    .child(text.clone())
                    .into_any_element(),
            ),
            EnvLine::Variable {
                name,
                value,
                secret,
            } => {
                let shown = !secret || model.workspace_v4.revealed.contains(&at);
                let value_words = if shown {
                    value.clone()
                } else {
                    "••••••••••••••••".to_owned()
                };
                let secret = *secret;
                content.push(
                    div()
                        .debug_selector({
                            let name = name.clone();
                            move || format!("ws-env:{name}")
                        })
                        .min_h(px(30.0))
                        .px(px(12.0))
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .border_b_1()
                        .border_color(theme::border())
                        .font_family(theme::FONT_MONO)
                        .text_size(px(12.0))
                        .child(
                            div()
                                .w(px(220.0))
                                .flex_shrink_0()
                                .truncate()
                                .text_color(theme::running())
                                .child(name.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .when(!shown, |words| words.truncate())
                                .text_color(if shown {
                                    theme::success()
                                } else {
                                    theme::text_subtle()
                                })
                                .child(value_words),
                        )
                        .when(secret, |row| {
                            row.child(
                                action(
                                    SharedString::from(format!("ws-env-show:{at}")),
                                    Some(Icon::Eye),
                                    if shown { "Hide" } else { "Show" },
                                    false,
                                )
                                .font_family(theme::FONT_UI)
                                .on_click(cx.listener(
                                    move |model, _, _, cx| {
                                        if !model.workspace_v4.revealed.remove(&at) {
                                            model.workspace_v4.revealed.clear();
                                            model.workspace_v4.revealed.insert(at);
                                        }
                                        cx.notify();
                                    },
                                )),
                            )
                        })
                        .into_any_element(),
                );
            }
        }
    }
    scrolled("ws-env", content, model)
}

// ------------------------------------------------------------------ notebooks

fn joined(value: Option<&Value>) -> String {
    match value {
        Some(Value::Text(text)) => text.clone(),
        Some(Value::List(items)) => items.iter().filter_map(Value::text).collect(),
        _ => String::new(),
    }
}

pub(crate) fn notebook(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let Some(value) = doc.value.clone() else {
        return super::read_code::source(model, doc, cx);
    };
    let cells = value.get("cells").map(Value::items).unwrap_or_default();
    let mut content = Vec::new();
    for (at, cell) in cells.iter().take(300).enumerate() {
        let kind = cell.get("cell_type").and_then(Value::text).unwrap_or("raw");
        let source = joined(cell.get("source"));
        if kind == "markdown" {
            for (part, block) in parsed(&source).iter().cloned().enumerate() {
                use ikore_editor::rich::Block;
                content.push(match block {
                    Block::Heading { level, text, .. } => div()
                        .pt(px(8.0))
                        .text_size(px(if level == 1 { 20.0 } else { 15.0 }))
                        .font_weight(FontWeight::BOLD)
                        .child(super::read_page::rich_text(
                            SharedString::from(format!("ws-nb:{at}:{part}")),
                            &text,
                            &doc.key,
                            cx,
                        ))
                        .into_any_element(),
                    Block::Paragraph { text, .. } => div()
                        .text_size(px(14.0))
                        .line_height(px(22.0))
                        .child(super::read_page::rich_text(
                            SharedString::from(format!("ws-nb:{at}:{part}")),
                            &text,
                            &doc.key,
                            cx,
                        ))
                        .into_any_element(),
                    Block::Code { language, code, .. } => {
                        super::read_page::code_block(&language, &code)
                    }
                    _ => Empty.into_any_element(),
                });
            }
            continue;
        }
        let count = match cell.get("execution_count") {
            Some(Value::Number(n)) => n.clone(),
            _ => " ".into(),
        };
        content.push(
            div()
                .debug_selector(move || format!("ws-cell:{at}"))
                .flex()
                .gap(px(8.0))
                .child(
                    div()
                        .w(px(44.0))
                        .flex_shrink_0()
                        .font_family(theme::FONT_MONO)
                        .text_size(px(11.0))
                        .text_color(theme::text_subtle())
                        .pt(px(10.0))
                        .child(format!("[{count}]")),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(super::read_page::code_block("python", &source)),
                )
                .into_any_element(),
        );
        for output in cell.get("outputs").map(Value::items).unwrap_or_default() {
            let text = joined(output.get("text"));
            let text = if text.is_empty() {
                joined(output.get("data").and_then(|data| data.get("text/plain")))
            } else {
                text
            };
            if !text.is_empty() {
                content.push(
                    div()
                        .ml(px(52.0))
                        .mb(px(8.0))
                        .px(px(10.0))
                        .font_family(theme::FONT_MONO)
                        .text_size(px(12.0))
                        .text_color(theme::text_muted())
                        .children(
                            text.lines()
                                .take(40)
                                .map(|line| line.to_owned())
                                .map(|line| div().child(line)),
                        )
                        .into_any_element(),
                );
            }
        }
    }
    scrolled("ws-notebook", content, model)
}

// ------------------------------------------------------------------ pages, pictures, archives

pub(crate) fn html(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let key = doc.key.clone();
    let strip = div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(10.0))
        .px(px(14.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(theme::border())
        .child(icon(Icon::CodeFile, px(16.0), theme::warning()))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("HTML page"),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme::text_muted())
                        .child("The Workspace shows the source; the browser shows the page."),
                ),
        )
        .child(
            action(
                "ws-open-browser",
                Some(Icon::ExternalLink),
                "Open in browser",
                false,
            )
            .on_click(cx.listener(move |model, _, _, cx| model.ws_open_in_browser(&key, cx))),
        );
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(strip)
        .child(super::read_code::source(model, doc, cx))
        .into_any_element()
}

pub(crate) fn svg(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    // One that names another file or address is shown as its source.
    let Some(image) = doc.image.clone() else {
        return div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .debug_selector(|| "ws-svg-source".into())
                    .px(px(14.0))
                    .py(px(6.0))
                    .text_size(px(12.0))
                    .text_color(theme::text_subtle())
                    .child(
                        "This SVG names other files or addresses, so it is shown as its source.",
                    ),
            )
            .child(super::read_code::source(model, doc, cx))
            .into_any_element();
    };
    scrolled(
        "ws-svg",
        vec![
            words(format!("SVG · vector · {}", files::size_words(doc.size))),
            checkered(img(image).max_w_full().max_h(px(520.0)).into_any_element()),
        ],
        model,
    )
}

fn checkered(child: AnyElement) -> AnyElement {
    div()
        .rounded(px(10.0))
        .border_1()
        .border_color(theme::border())
        .bg(theme::bg())
        .p(px(16.0))
        .flex()
        .justify_center()
        .child(child)
        .into_any_element()
}

fn picture_box(image: Arc<gpui::Image>, pixels: Option<(u32, u32)>, scale: f32) -> Div {
    let (w, h) = pixels.unwrap_or((640, 400));
    let (w, h) = (w as f32 * scale, h as f32 * scale);
    div()
        .w(px(w))
        .h(px(h))
        .flex_shrink_0()
        .child(img(image).w(px(w)).h(px(h)))
}

struct Swipe;

pub(crate) fn image(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let Some(picture) = doc.image.clone() else {
        return super::read_code::empty("This image could not be read.");
    };
    let state = &model.workspace_v4;
    let (w, h) = doc.pixels.unwrap_or((640, 400));
    let mode = state.mode_of(doc);
    let before = state.head_images.get(&doc.key.path).cloned();
    let chip = |id: &'static str, words: &'static str, on: bool| action(id, None, words, on);
    let mut bar = div()
        .flex_shrink_0()
        .h(px(32.0))
        .px(px(12.0))
        .flex()
        .items_center()
        .gap(px(4.0))
        .border_b_1()
        .border_color(theme::border())
        .child(
            div()
                .flex_1()
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child(format!("{w} × {h} · {}", files::size_words(doc.size))),
        );
    let body: AnyElement = if mode == Mode::Compare {
        let comparison = state.comparison;
        for (id, words, each) in [
            ("ws-compare-side", "Side by side", Comparison::Side),
            ("ws-compare-swipe", "Swipe", Comparison::Swipe),
            ("ws-compare-overlay", "Overlay", Comparison::Overlay),
        ] {
            bar = bar.child(chip(id, words, comparison == each).on_click(cx.listener(
                move |model, _, _, cx| {
                    model.workspace_v4.comparison = each;
                    cx.notify();
                },
            )));
        }
        match before {
            None => super::read_code::empty("There is no earlier version in Git to compare with."),
            Some((old, old_pixels)) => {
                let fit = (720.0 / w.max(1) as f32).min(1.0);
                let swipe = state.swipe;
                match comparison {
                    Comparison::Side => {
                        let half = (380.0 / w.max(1) as f32).min(1.0);
                        div()
                            .flex()
                            .gap(px(16.0))
                            .justify_center()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(words_small("Last commit", theme::danger()))
                                    .child(picture_box(old, old_pixels, half)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(words_small("Now", theme::success()))
                                    .child(picture_box(picture, doc.pixels, half)),
                            )
                            .into_any_element()
                    }
                    Comparison::Overlay => div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.0))
                        .child(words_small(
                            "Now over the last commit, at half",
                            theme::text_muted(),
                        ))
                        .child(
                            picture_box(old, old_pixels, fit).relative().child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .opacity(0.5)
                                    .child(picture_box(picture, doc.pixels, fit)),
                            ),
                        )
                        .into_any_element(),
                    Comparison::Swipe => {
                        let width = w as f32 * fit;
                        let height = h as f32 * fit;
                        div()
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .id("ws-swipe")
                                    .debug_selector(|| "ws-swipe".into())
                                    .relative()
                                    .w(px(width))
                                    .h(px(height))
                                    .child(picture_box(old, old_pixels, fit))
                                    .child(
                                        div()
                                            .absolute()
                                            .top_0()
                                            .left(px(width * swipe))
                                            .w(px(width * (1.0 - swipe)))
                                            .h(px(height))
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .absolute()
                                                    .top_0()
                                                    .left(px(-width * swipe))
                                                    .child(picture_box(picture, doc.pixels, fit)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("ws-swipe-handle")
                                            .absolute()
                                            .top_0()
                                            .bottom_0()
                                            .left(px(width * swipe - 7.0))
                                            .w(px(14.0))
                                            .cursor_col_resize()
                                            .flex()
                                            .justify_center()
                                            .child(div().w(px(2.0)).h_full().bg(theme::accent()))
                                            .on_drag(Swipe, |_, _, _, cx| cx.new(|_| Empty)),
                                    )
                                    .on_drag_move::<Swipe>(cx.listener(
                                        move |model, event: &gpui::DragMoveEvent<Swipe>, _, cx| {
                                            let x = f32::from(
                                                event.event.position.x - event.bounds.origin.x,
                                            );
                                            model.workspace_v4.swipe = (x / width).clamp(0.0, 1.0);
                                            cx.notify();
                                        },
                                    )),
                            )
                            .into_any_element()
                    }
                }
            }
        }
    } else {
        let zoom = state.zoom;
        for (id, words, each) in [
            ("ws-zoom-fit", "Fit", ImageZoom::Fit),
            ("ws-zoom-100", "100%", ImageZoom::Full),
            ("ws-zoom-200", "200%", ImageZoom::Double),
        ] {
            bar = bar.child(chip(id, words, zoom == each).on_click(cx.listener(
                move |model, _, _, cx| {
                    model.workspace_v4.zoom = each;
                    cx.notify();
                },
            )));
        }
        let scale = match zoom {
            ImageZoom::Fit => (760.0 / w.max(1) as f32)
                .min(480.0 / h.max(1) as f32)
                .min(1.0),
            ImageZoom::Full => 1.0,
            ImageZoom::Double => 2.0,
        };
        div()
            .id("ws-picture")
            .debug_selector(|| "ws-picture".into())
            .flex()
            .justify_center()
            .child(picture_box(picture, doc.pixels, scale))
            .into_any_element()
    };
    div()
        .id("ws-image")
        .debug_selector(|| "ws-image".into())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(bar)
        .child(
            div()
                .id("ws-image-scroll")
                .flex_1()
                .min_h_0()
                .overflow_scroll()
                .bg(theme::bg())
                .p(px(20.0))
                .child(body),
        )
        .into_any_element()
}

fn words_small(text: &str, ink: Rgba) -> Div {
    div()
        .text_size(px(11.5))
        .text_color(ink)
        .child(text.to_owned())
}

pub(crate) fn zip(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let entries = Arc::clone(&doc.zip);
    if entries.is_empty() {
        return super::read_code::empty("This archive could not be listed.");
    }
    let selected = model
        .workspace_v4
        .zip_selected
        .unwrap_or(0)
        .min(entries.len() - 1);
    let packed: u64 = entries.iter().map(|entry| entry.compressed).sum();
    let list = entries.iter().take(500).enumerate().map(|(at, entry)| {
        div()
            .id(("ws-zip", at))
            .debug_selector({
                let name = entry.name.clone();
                move || format!("ws-zip:{name}")
            })
            .h(px(26.0))
            .px(px(12.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .cursor_pointer()
            .when(at == selected, |row| row.bg(theme::accent_soft()))
            .hover(|row| row.bg(theme::surface_hover()))
            .on_click(cx.listener(move |model, _, _, cx| {
                model.workspace_v4.zip_selected = Some(at);
                cx.notify();
            }))
            .child(icon(
                if entry.is_folder() {
                    Icon::Folder
                } else {
                    Icon::FileText
                },
                px(12.0),
                theme::text_subtle(),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(entry.name.clone()),
            )
            .child(
                div()
                    .font_family(theme::FONT_MONO)
                    .text_size(px(11.0))
                    .text_color(theme::text_subtle())
                    .child(files::size_words(entry.size)),
            )
    });
    let entry = &entries[selected];
    // Inflated once for each entry chosen, not on every frame.
    let made_of = (&doc.key, &doc.revision, selected);
    let read = model.workspace_v4.memo.get("zip", made_of, || {
        ikore_editor::archive::read(&doc.bytes, entry, 4 * 1024 * 1024).map(|bytes| {
            let picture = files::picture(&bytes);
            (bytes, picture)
        })
    });
    let preview: AnyElement = match read.as_ref() {
        Some((bytes, (image, pixels))) => {
            let (image, pixels) = (image.clone(), *pixels);
            match image {
                Some(image) => {
                    let (w, h) = pixels.unwrap_or((320, 200));
                    let scale = (360.0 / w.max(1) as f32).min(1.0);
                    picture_box(image, Some((w, h)), scale).into_any_element()
                }
                None if !bytes.iter().take(4_000).any(|&b| b == 0) => div()
                    .font_family(theme::FONT_MONO)
                    .text_size(px(11.5))
                    .text_color(theme::text_muted())
                    .children(
                        String::from_utf8_lossy(bytes)
                            .lines()
                            .take(40)
                            .map(|line| div().truncate().child(line.to_owned())),
                    )
                    .into_any_element(),
                None => words("A binary file."),
            }
        }
        None => words("No preview for this entry."),
    };
    div()
        .id("ws-archive")
        .debug_selector(|| "ws-archive".into())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .text_size(px(12.5))
        .child(
            div()
                .flex_shrink_0()
                .h(px(32.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .border_b_1()
                .border_color(theme::border())
                .child(format!(
                    "{} {} · {} packed · opening one does not extract the archive",
                    entries.len(),
                    if entries.len() == 1 { "file" } else { "files" },
                    files::size_words(packed)
                )),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(
                    div()
                        .id("ws-zip-list")
                        .w(gpui::relative(0.5))
                        .h_full()
                        .overflow_y_scroll()
                        .border_r_1()
                        .border_color(theme::border())
                        .children(list),
                )
                .child(
                    div()
                        .id("ws-zip-preview")
                        .flex_1()
                        .min_w_0()
                        .overflow_scroll()
                        .p(px(16.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_color(theme::text_muted())
                                .child(entry.name.clone()),
                        )
                        .child(preview),
                ),
        )
        .into_any_element()
}

pub(crate) fn card(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let key: FileKey = doc.key.clone();
    let open = key.clone();
    let reveal = key.clone();
    let changed = super::view::changed_words(doc.modified_ms, model.workspace_v4.now());
    let chip = |text: String| {
        div()
            .px(px(9.0))
            .rounded_full()
            .bg(theme::surface_raised())
            .text_size(px(11.0))
            .text_color(theme::text_muted())
            .child(text)
    };
    let mut chips = vec![chip(files::size_words(doc.size))];
    chips.extend(doc.facts.iter().cloned().map(chip));
    if doc.modified_ms > 0 {
        chips.push(chip(format!("changed {changed}")));
    }
    let header = div()
        .flex()
        .gap(px(18.0))
        .p(px(18.0))
        .rounded(px(12.0))
        .bg(theme::bg())
        .child(
            div()
                .size(px(64.0))
                .flex_shrink_0()
                .rounded(px(10.0))
                .bg(theme::surface_raised())
                .flex()
                .items_center()
                .justify_center()
                .child(icon(doc.kind.icon(), px(28.0), theme::text_muted())),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_subtle())
                        .child(doc.kind.label()),
                )
                .child(
                    div()
                        .text_size(px(17.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(key.name().to_owned()),
                )
                .child(
                    div()
                        .font_family(theme::FONT_MONO)
                        .text_size(px(11.5))
                        .text_color(theme::text_muted())
                        .child(key.path.clone()),
                )
                .child(div().flex().flex_wrap().gap(px(6.0)).children(chips))
                .child(
                    div()
                        .pt(px(6.0))
                        .flex()
                        .gap(px(6.0))
                        .child(
                            action(
                                "ws-open-system",
                                Some(Icon::ExternalLink),
                                "Open in system app",
                                true,
                            )
                            .on_click(cx.listener(
                                move |model, _, _, cx| model.ws_open_externally(&open, false, cx),
                            )),
                        )
                        .child(
                            action(
                                "ws-show-folder",
                                Some(Icon::Folder),
                                "Show in folder",
                                false,
                            )
                            .on_click(cx.listener(
                                move |model, _, _, cx| model.ws_open_externally(&reveal, true, cx),
                            )),
                        ),
                ),
        );
    let mut content = vec![header.into_any_element()];
    if doc.kind == files::Kind::Binary {
        let rows = doc
            .bytes
            .chunks(16)
            .take(16)
            .enumerate()
            .map(|(at, chunk)| {
                let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
                let ascii: String = chunk
                    .iter()
                    .map(|&b| {
                        if (32..127).contains(&b) {
                            b as char
                        } else {
                            '·'
                        }
                    })
                    .collect();
                div()
                    .flex()
                    .gap(px(16.0))
                    .child(
                        div()
                            .text_color(theme::text_subtle())
                            .child(format!("{:06x}", at * 16)),
                    )
                    .child(div().w(px(380.0)).child(hex.join(" ")))
                    .child(div().text_color(theme::text_muted()).child(ascii))
            });
        content.push(
            div()
                .font_family(theme::FONT_MONO)
                .text_size(px(12.0))
                .p(px(14.0))
                .rounded(px(10.0))
                .bg(theme::bg())
                .flex()
                .flex_col()
                .children(rows)
                .into_any_element(),
        );
    }
    scrolled("ws-card", content, model)
}
