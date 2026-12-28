//! The readers of the other types: APIs and schemas, the app's drawings, environment values,
//! notebooks, pages, pictures, archives and the cards of what the app does not open.

use crate::appearance::geometry::{Side, Surface};
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Div, Empty, FontWeight, HighlightStyle, PathBuilder, Rgba, SharedString,
    StyledText, div, img, point, prelude::*, px, size,
};
use ikore_editor::data::Value;
use ikore_editor::rich::parse_rich;
use ikore_editor::tables::EnvLine;

use super::pictures::Pictures;
use super::view_bars::{action, choice, choices, primary};
use super::{Comparison, FileKey, Mode, files};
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

/// The name of what a file describes, and what is known about it in chips.
fn title(text: impl Into<String>, about: Vec<String>, side: Option<String>) -> AnyElement {
    div()
        .pb(px(4.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(26.0))
                .line_height(px(33.0))
                .font_weight(FontWeight::BOLD)
                .child(text.into()),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .children(
                    about
                        .into_iter()
                        .map(|words| pill(words, theme::text_muted(), theme::surface_raised())),
                )
                .children(side.map(|side| {
                    div()
                        .ml(px(4.0))
                        .font_family(theme::code_font())
                        .text_size(px(12.0))
                        .text_color(theme::text_subtle())
                        .child(side)
                })),
        )
        .into_any_element()
}

fn pill(words: impl Into<SharedString>, ink: Rgba, ground: Rgba) -> Div {
    div()
        .flex_shrink_0()
        .h(px(19.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .rounded_full()
        .bg(ground)
        .text_size(px(11.5))
        .text_color(theme::pill_ink(ink))
        .child(words.into())
}

fn required() -> Div {
    pill("required", theme::needs(), theme::needs_soft())
}

fn subtitle(text: impl Into<String>) -> AnyElement {
    div()
        .pt(px(16.0))
        .pb(px(6.0))
        .mb(px(4.0))
        .divider(Side::Bottom)
        .text_size(px(19.0))
        .line_height(px(25.0))
        .font_weight(theme::strong())
        .child(text.into())
        .into_any_element()
}

fn words(text: impl Into<String>) -> AnyElement {
    div()
        .text_size(px(14.0))
        .line_height(px(22.0))
        .child(text.into())
        .into_any_element()
}

fn quiet(text: impl Into<String>) -> AnyElement {
    div()
        .text_size(px(12.5))
        .text_color(theme::text_subtle())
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
    let written = api
        .get("openapi")
        .or_else(|| api.get("swagger"))
        .map(Value::preview)
        .map(|v| format!("OpenAPI {}", v.trim_matches('"')));
    let server = api
        .get("servers")
        .and_then(|servers| servers.items().first())
        .and_then(|server| server.get("url"))
        .and_then(Value::text)
        .map(str::to_owned);
    let about = written
        .into_iter()
        .chain(version.map(|v| format!("version {v}")))
        .collect();
    let mut content = vec![title(name, about, server)];
    if let Some(text) = info
        .and_then(|info| info.get("description"))
        .and_then(Value::text)
    {
        content.push(words(text));
    }
    let all = endpoints(&api);
    content.push(quiet(format!(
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
        // The first one is open, to show what each holds; a click turns any of them.
        let cell = (doc.key.clone(), at);
        let open = model.workspace_v4.open_cells.contains(&cell) != (at == 0);
        let ink = method_ink(endpoint.method);
        let name = endpoint
            .operation
            .get("operationId")
            .and_then(Value::text)
            .map(str::to_owned);
        let summary = endpoint
            .operation
            .get("summary")
            .and_then(Value::text)
            .unwrap_or_default()
            .to_owned();
        let row = div()
            .id(("ws-endpoint", at))
            .debug_selector(move || format!("ws-endpoint:{at}"))
            .h(px(37.0))
            .px(px(12.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .cursor_pointer()
            .hover(|s| s.bg(theme::surface_hover()))
            .on_click(cx.listener(move |model, _, _, cx| {
                if !model.workspace_v4.open_cells.remove(&cell) {
                    model.workspace_v4.open_cells.insert(cell.clone());
                }
                cx.notify();
            }))
            .child(
                div()
                    .w(px(56.0))
                    .h(px(21.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.0))
                    .control_corners()
                    .bg(theme::pill_ground(
                        ink,
                        theme::mix(ink, theme::surface(), 0.16),
                    ))
                    .font_family(theme::code_font())
                    .text_size(px(11.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::pill_ink(ink))
                    .child(endpoint.method.to_uppercase()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .font_family(theme::code_font())
                    .text_size(px(12.5))
                    .child(with_parts(endpoint.path)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .child(summary),
            )
            .children(name.map(|name| {
                div()
                    .flex_shrink_0()
                    .font_family(theme::code_font())
                    .text_size(px(11.5))
                    .text_color(theme::text_subtle())
                    .child(name)
            }))
            .child(icon(
                if open {
                    Icon::ChevronUp
                } else {
                    Icon::ChevronDown
                },
                px(12.0),
                theme::text_subtle(),
            ));
        content.push(
            div()
                .mb(px(4.0))
                .rounded(px(9.0))
                .card_corners()
                .border_1()
                .border_color(theme::border())
                .frame()
                .bg(theme::surface())
                .overflow_hidden()
                .child(row)
                .when(open, |card| card.child(operation(endpoint.operation)))
                .into_any_element(),
        );
    }
    scrolled("ws-openapi", content, model)
}

/// A path with the parts that are filled in told apart: `/repos/{owner}`.
fn with_parts(path: &str) -> StyledText {
    let mut parts = Vec::new();
    let mut from = 0;
    while let Some(start) = path[from..].find('{') {
        let start = from + start;
        let Some(end) = path[start..].find('}') else {
            break;
        };
        let end = start + end + 1;
        let style = HighlightStyle {
            color: Some(theme::words(theme::purple()).into()),
            ..Default::default()
        };
        parts.push((start..end, style));
        from = end;
    }
    StyledText::new(path.to_owned()).with_highlights(parts)
}

/// What an endpoint takes and gives.
fn operation(operation: &Value) -> AnyElement {
    let heading = |words: String| {
        div()
            .pt(px(10.0))
            .pb(px(3.0))
            .text_size(px(12.0))
            .font_weight(theme::strong())
            .text_color(theme::text_muted())
            .child(words)
            .into_any_element()
    };
    let mut lines: Vec<AnyElement> = Vec::new();
    let parameters = operation
        .get("parameters")
        .map(Value::items)
        .unwrap_or_default();
    if !parameters.is_empty() {
        lines.push(heading("Parameters".into()));
    }
    for parameter in parameters {
        let name = parameter.get("name").and_then(Value::text).unwrap_or("?");
        let place = parameter.get("in").and_then(Value::text).unwrap_or("");
        let needed = parameter.get("required") == Some(&Value::Bool(true));
        let kind = schema_type(parameter.get("schema"));
        lines.push(property_line(name, &kind, place, needed, 0));
    }
    let body = operation
        .get("requestBody")
        .and_then(|body| body.get("content"))
        .and_then(|content| content.entries().first());
    if let Some((kind, content)) = body {
        let mut fields = Vec::new();
        if let Some(schema) = content.get("schema") {
            properties(schema, 0, &mut fields);
        }
        if !fields.is_empty() {
            lines.push(heading(format!("Body · {kind}")));
            lines.extend(fields);
        }
    }
    let responses = operation
        .get("responses")
        .map(Value::entries)
        .unwrap_or_default();
    if !responses.is_empty() {
        lines.push(heading("Responses".into()));
        lines.push(
            div()
                .pt(px(2.0))
                .flex()
                .flex_wrap()
                .gap(px(6.0))
                .children(responses.iter().map(|(status, response)| {
                    let what = response
                        .get("description")
                        .and_then(Value::text)
                        .unwrap_or_default();
                    let ink = match status.chars().next() {
                        Some('2') => theme::success(),
                        Some('4') => theme::warning(),
                        Some('5') => theme::danger(),
                        _ => theme::running(),
                    };
                    div()
                        .min_h(px(24.0))
                        .px(px(9.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .rounded(px(12.0))
                        .control_corners()
                        .border_1()
                        .border_color(theme::border_strong())
                        .control_edge(None)
                        .text_size(px(12.0))
                        .child(
                            div()
                                .font_family(theme::code_font())
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme::words(ink))
                                .child(status.clone()),
                        )
                        .child(what.to_owned())
                }))
                .into_any_element(),
        );
    }
    div()
        .px(px(14.0))
        .pb(px(12.0))
        .divider(Side::Top)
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

fn property_line(name: &str, kind: &str, what: &str, needed: bool, depth: usize) -> AnyElement {
    div()
        .min_h(px(29.0))
        .py(px(3.0))
        .pl(px(8.0 + depth as f32 * 18.0))
        .pr(px(8.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .divider(Side::Bottom)
        .text_size(px(12.5))
        .child(
            div()
                .w(px(180.0))
                .flex_shrink_0()
                .truncate()
                .font_family(theme::code_font())
                .text_color(theme::running())
                .child(name.to_owned()),
        )
        .child(
            div()
                .w(px(90.0))
                .flex_shrink_0()
                .truncate()
                .font_family(theme::code_font())
                .text_color(theme::words(theme::amber()))
                .child(kind.to_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(theme::text_muted())
                .child(what.to_owned()),
        )
        .when(needed, |line| line.child(required()))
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
        out.push(property_line(
            name,
            &schema_type(Some(property)),
            &what,
            required.contains(&name.as_str()),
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
    let about = vec!["JSON Schema".to_owned(), schema_type(Some(&schema))];
    let mut content = vec![title(name, about, None)];
    if let Some(text) = schema.get("description").and_then(Value::text) {
        content.push(words(text));
    }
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
        _ => theme::text_subtle(),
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
    let lines = shapes
        .iter()
        .filter(|s| matches!(s.kind.as_str(), "arrow" | "line" | "connector"))
        .count();
    let boxes = shapes.len() - lines;
    let drawn = shapes.clone();
    let painted: super::lens::Painter = std::rc::Rc::new(
        move |origin: gpui::Point<gpui::Pixels>,
              scale: f32,
              window: &mut gpui::Window,
              cx: &mut gpui::App| {
            let at = |x: f32, y: f32| {
                point(
                    origin.x + px((x - left + MARGIN) * scale),
                    origin.y + px((y - top + MARGIN) * scale),
                )
            };
            // Lines first, so a box is never crossed by one; what they say last, so no box
            // covers it.
            let line =
                |shape: &&Shape| matches!(shape.kind.as_str(), "arrow" | "line" | "connector");
            let lines = || drawn.iter().filter(line);
            let boxes = drawn.iter().filter(|shape| !line(shape));
            let order = lines()
                .map(|shape| (shape, true, false))
                .chain(boxes.map(|shape| (shape, true, true)))
                .chain(lines().map(|shape| (shape, false, true)));
            for (shape, body, says) in order {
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
                    _ if !body => {}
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
                if !says || shape.label.is_empty() {
                    continue;
                }
                // The words of an arrow stand on a plate over it; the first line of a box is
                // its name and the others say what it is.
                let over = line(&shape);
                let plain = shape.kind == "text";
                let count = shape.label.lines().count();
                for (line_at, words) in shape.label.lines().enumerate() {
                    let name = !over && !plain && line_at == 0;
                    let size_px = px((match () {
                        () if over => 11.5,
                        () if name => 13.5,
                        () if plain => 13.0,
                        () => 12.0,
                    } * scale)
                        .max(4.0));
                    let mut font = gpui::font(theme::ui_font());
                    if name && count > 1 {
                        font.weight = theme::strong();
                    }
                    let shaped = window.text_system().shape_line(
                        SharedString::from(words.to_owned()),
                        size_px,
                        &[gpui::TextRun {
                            len: words.len(),
                            font,
                            color: if name || plain {
                                theme::text().into()
                            } else {
                                theme::text_muted().into()
                            },
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }],
                        None,
                    );
                    let height = px(18.0 * scale);
                    let y = mid.y + height * (line_at as f32 - count as f32 / 2.0);
                    let origin = point(mid.x - shaped.width / 2.0, y);
                    if over {
                        let room = px(7.0 * scale);
                        let plate = gpui::Bounds::new(
                            point(origin.x - room, y - px(1.0 * scale)),
                            size(shaped.width + room * 2.0, height + px(2.0 * scale)),
                        );
                        window.paint_quad(gpui::quad(
                            plate,
                            plate.size.height / 2.0,
                            theme::surface(),
                            px(1.0),
                            theme::border_strong(),
                            gpui::BorderStyle::Solid,
                        ));
                    }
                    let _ = shaped.paint(origin, height, window, cx);
                }
            }
        },
    );
    let open = action(
        "ws-open-canvas",
        Some(Icon::Workflow),
        "Open in the canvas",
        false,
    )
    .on_click(cx.listener(|model, _, _, cx| model.ws_to_canvas(cx)));
    div()
        .id("ws-drawing")
        .debug_selector(|| "ws-drawing".into())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(super::lens::full(
            model,
            &SharedString::from(format!("ws-picture:{}", doc.key.id())),
            (width + MARGIN * 2.0, height + MARGIN * 2.0),
            &super::lens::Look::Painted(painted),
            format!("drawing of the app · {boxes} shapes · {lines} arrows"),
            vec![open.into_any_element()],
            cx,
        ))
        .into_any_element()
}

/// The room around a drawing.
const MARGIN: f32 = 24.0;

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
            .mb(px(6.0))
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(8.0))
            .card_corners()
            .border_1()
            .border_color(theme::border())
            .frame()
            .bg(theme::surface_raised())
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
                    .font_family(theme::code_font())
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
                        .min_h(px(36.0))
                        .pl(px(12.0))
                        .pr(px(4.0))
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .divider(Side::Bottom)
                        .font_family(theme::code_font())
                        .text_size(px(12.5))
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
                                .font_family(theme::ui_font())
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

/// The room of `In [1]:` beside a cell.
const CELL_MARK: f32 = 68.0;

fn cell_mark(side: &str, count: &str, ink: Rgba) -> Div {
    div()
        .w(px(CELL_MARK))
        .pr(px(9.0))
        .flex_shrink_0()
        .text_right()
        .whitespace_nowrap()
        .font_family(theme::code_font())
        .text_size(px(11.5))
        .line_height(px(18.0))
        .text_color(theme::words(ink))
        .child(format!("{side} [{count}]:"))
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
    let about = value.get("metadata");
    let language = about
        .and_then(|about| about.get("language_info")?.get("name"))
        .or_else(|| about?.get("kernelspec")?.get("language"))
        .and_then(Value::text)
        .unwrap_or("python");
    let mut content = Vec::new();
    for (at, cell) in cells.iter().take(300).enumerate() {
        let kind = cell.get("cell_type").and_then(Value::text).unwrap_or("raw");
        let source = joined(cell.get("source"));
        if kind == "markdown" {
            let page = super::read_page::Page {
                doc,
                model,
                row: None,
            };
            // Words stand over the code, not over its marks.
            let mut words = div().pl(px(CELL_MARK));
            for (part, block) in parsed(&source).iter().enumerate() {
                let path = format!("nb:{at}:{part}");
                words = words.child(super::read_page::block(&page, block, &path, cx));
            }
            content.push(words.into_any_element());
            continue;
        }
        let count = match cell.get("execution_count") {
            Some(Value::Number(n)) => n.clone(),
            _ => " ".into(),
        };
        content.push(
            div()
                .debug_selector(move || format!("ws-cell:{at}"))
                .pt(px(4.0))
                .flex()
                .child(cell_mark("In", &count, theme::running()).pt(px(11.0)))
                .child(div().flex_1().min_w_0().child(super::read_page::code_box(
                    SharedString::from(format!("ws-nb-code:{at}")),
                    language,
                    "",
                    &source,
                    None,
                    cx,
                )))
                .into_any_element(),
        );
        // What it gave is marked once, beside the first of it.
        let mut marked = false;
        let mut mark = || {
            let first = !std::mem::replace(&mut marked, true);
            if first {
                cell_mark("Out", &count, theme::danger())
            } else {
                div().w(px(CELL_MARK)).flex_shrink_0()
            }
        };
        for (shown, output) in cell
            .get("outputs")
            .map(Value::items)
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            let drawn = output
                .get("data")
                .and_then(|data| data.get("image/png").or_else(|| data.get("image/jpeg")))
                .map(|data| joined(Some(data)));
            if let Some(drawn) = drawn {
                let picture = super::read_page::kept(("notebook-image", &drawn), || {
                    ikore_editor::data::from_base64(&drawn).map(|bytes| files::picture(&bytes))
                });
                if let Some((Some(picture), pixels)) = picture.as_ref() {
                    let (w, _) = pixels.unwrap_or((640, 400));
                    let scale = (640.0 / w.max(1) as f32).min(1.0);
                    content.push(
                        div()
                            .debug_selector(move || format!("ws-cell-image:{at}:{shown}"))
                            .mb(px(12.0))
                            .flex()
                            .child(mark().pt(px(4.0)))
                            .child(picture_box(
                                &model.workspace_v4.pictures,
                                Arc::clone(picture),
                                *pixels,
                                scale,
                            ))
                            .into_any_element(),
                    );
                    continue;
                }
            }
            let text = joined(output.get("text"));
            let text = if text.is_empty() {
                joined(output.get("data").and_then(|data| data.get("text/plain")))
            } else {
                text
            };
            if !text.is_empty() {
                content.push(
                    div()
                        .mb(px(12.0))
                        .flex()
                        .child(mark())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .px(px(14.0))
                                .font_family(theme::code_font())
                                .text_size(px(12.0))
                                .line_height(px(18.0))
                                .text_color(theme::text_muted())
                                .children(
                                    text.lines()
                                        .take(40)
                                        .map(|line| line.to_owned())
                                        .map(|line| div().child(line)),
                                ),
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
        .divider(Side::Bottom)
        .child(icon(Icon::CodeFile, px(16.0), theme::warning()))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(theme::strong())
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
            // The page itself is there: it is what comes next.
            primary(
                "ws-open-browser",
                Some(Icon::ExternalLink),
                "Open in browser",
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
    let (w, h) = doc.pixels.unwrap_or((640, 400));
    div()
        .id("ws-svg")
        .debug_selector(|| "ws-svg".into())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(super::lens::full(
            model,
            &SharedString::from(format!("ws-picture:{}", doc.key.id())),
            (w as f32, h as f32),
            &super::lens::Look::Picture(image),
            format!("SVG · vector · {}", files::size_words(doc.size)),
            Vec::new(),
            cx,
        ))
        .into_any_element()
}

fn picture_box(
    seen: &Pictures,
    image: Arc<gpui::Image>,
    pixels: Option<(u32, u32)>,
    scale: f32,
) -> Div {
    let (w, h) = pixels.unwrap_or((640, 400));
    seen.saw(&image, (w, h));
    let (w, h) = (w as f32 * scale, h as f32 * scale);
    div()
        .w(px(w))
        .h(px(h))
        .flex_shrink_0()
        .child(img(image).w(px(w)).h(px(h)).rounded(px(6.0)))
}

/// A picture as wide as its place allows, up to `most`, never cut by it.
fn picture_within(
    seen: &Pictures,
    image: Arc<gpui::Image>,
    pixels: Option<(u32, u32)>,
    most: f32,
) -> Div {
    let (w, h) = pixels.unwrap_or((640, 400));
    seen.saw(&image, (w, h));
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let mut place = div().w(px(w.min(most))).max_w_full().flex_shrink_0();
    place.style().aspect_ratio = Some(w / h);
    place.child(img(image).size_full().rounded(px(6.0)))
}

struct Swipe;

pub(crate) fn image(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let Some(picture) = doc.image.clone() else {
        let why = match doc.pixels {
            Some((w, h)) => format!("{w} × {h} is too large a picture"),
            None => "it is damaged, or its format is not known".into(),
        };
        return card_because(model, doc, Some(why), cx);
    };
    let state = &model.workspace_v4;
    let (w, h) = doc.pixels.unwrap_or((640, 400));
    let mode = state.mode_of(doc);
    if mode != Mode::Compare {
        return div()
            .id("ws-image")
            .debug_selector(|| "ws-image".into())
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(super::lens::full(
                model,
                &SharedString::from(format!("ws-picture:{}", doc.key.id())),
                (w as f32, h as f32),
                &super::lens::Look::Picture(picture),
                format!("{w} × {h} · {}", files::size_words(doc.size)),
                Vec::new(),
                cx,
            ))
            .into_any_element();
    }
    let before = state.head_images.get(&doc.key.path).cloned();
    let mut ways = choices("ws-comparisons");
    let bar = div()
        .flex_shrink_0()
        .h(px(36.0))
        .px(px(12.0))
        .flex()
        .items_center()
        .gap(px(4.0))
        .divider(Side::Bottom)
        .child(
            div()
                .flex_1()
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child(format!("{w} × {h} · {}", files::size_words(doc.size))),
        );
    let body: AnyElement = {
        let comparison = state.comparison;
        for (id, words, each) in [
            ("ws-compare-side", "Side by side", Comparison::Side),
            ("ws-compare-swipe", "Swipe", Comparison::Swipe),
            ("ws-compare-overlay", "Overlay", Comparison::Overlay),
        ] {
            ways = ways.child(choice(id, words, comparison == each).on_click(cx.listener(
                move |model, _, _, cx| {
                    model.workspace_v4.comparison = each;
                    cx.notify();
                },
            )));
        }
        match before {
            None => super::read_code::empty("There is no earlier version in Git to compare with."),
            Some((old, old_pixels)) => {
                // Whole, as large as the room lets it be.
                let (room_w, room_h) = match state.compare_room.get() {
                    (0.0, _) => (720.0, f32::MAX),
                    (width, height) => (width - 2.0 * AIR, height - 2.0 * AIR),
                };
                let within = |width: f32, height: f32| {
                    (width / w.max(1) as f32)
                        .min(height / h.max(1) as f32)
                        .clamp(0.05, 1.0)
                };
                let fit = within(room_w, room_h);
                let swipe = state.swipe;
                match comparison {
                    Comparison::Side => {
                        // Two of them, and the name over each.
                        let half = within((room_w - 16.0) / 2.0, room_h - 24.0);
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
                                    .child(picture_box(
                                        &model.workspace_v4.pictures,
                                        old,
                                        old_pixels,
                                        half,
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(words_small("Now", theme::success()))
                                    .child(picture_box(
                                        &model.workspace_v4.pictures,
                                        picture,
                                        doc.pixels,
                                        half,
                                    )),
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
                            picture_box(&model.workspace_v4.pictures, old, old_pixels, fit)
                                .relative()
                                .child(div().absolute().top_0().left_0().opacity(0.5).child(
                                    picture_box(
                                        &model.workspace_v4.pictures,
                                        picture,
                                        doc.pixels,
                                        fit,
                                    ),
                                )),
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
                                    .child(picture_box(
                                        &model.workspace_v4.pictures,
                                        old,
                                        old_pixels,
                                        fit,
                                    ))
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
                                                    .child(picture_box(
                                                        &model.workspace_v4.pictures,
                                                        picture,
                                                        doc.pixels,
                                                        fit,
                                                    )),
                                            ),
                                    )
                                    // Each side says which it is while there is room for it.
                                    .when(swipe > 0.18, |frame| {
                                        frame.child(side_name("Last commit").left(px(8.0)))
                                    })
                                    .when(swipe < 0.88, |frame| {
                                        frame.child(side_name("Now").right(px(8.0)))
                                    })
                                    .child(
                                        div()
                                            .id("ws-swipe-handle")
                                            .absolute()
                                            .top(px(-6.0))
                                            .bottom(px(-6.0))
                                            .left(px(width * swipe - 11.0))
                                            .w(px(22.0))
                                            .cursor_col_resize()
                                            .flex()
                                            .justify_center()
                                            .items_center()
                                            .child(
                                                div()
                                                    .absolute()
                                                    .left(px(10.0))
                                                    .w(px(2.0))
                                                    .h_full()
                                                    .bg(theme::accent()),
                                            )
                                            .child(
                                                div()
                                                    .relative()
                                                    .size(px(20.0))
                                                    .rounded_full()
                                                    .bg(theme::accent())
                                                    .child(crate::widgets::ring(
                                                        gpui::Hsla::from(theme::accent())
                                                            .opacity(0.28),
                                                        4.0,
                                                        0.0,
                                                        10.0,
                                                    )),
                                            )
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
    };
    let room = std::rc::Rc::clone(&model.workspace_v4.compare_room);
    let measure = gpui::canvas(
        move |area, window, _| {
            let now = (f32::from(area.size.width), f32::from(area.size.height));
            if room.replace(now) != now {
                window.refresh();
            }
        },
        |_, _, _, _| {},
    );
    div()
        .id("ws-image")
        .debug_selector(|| "ws-image".into())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(bar.child(ways))
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(measure.absolute().size_full())
                .child(
                    div()
                        .id("ws-image-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_scroll()
                        .p(px(AIR))
                        .flex()
                        .flex_col()
                        .child(div().my_auto().child(body)),
                ),
        )
        .into_any_element()
}

/// The room around two pictures compared.
const AIR: f32 = 22.0;

/// The name of a side over a picture, which may be of any colour.
fn side_name(words: &'static str) -> Div {
    div()
        .absolute()
        .top(px(8.0))
        .h(px(21.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .rounded(px(6.0))
        .row_corners()
        .bg(gpui::black().opacity(0.62))
        .text_size(px(11.5))
        .text_color(gpui::white())
        .child(words)
}

fn words_small(text: &str, ink: Rgba) -> Div {
    div()
        .text_size(px(11.5))
        .text_color(theme::words(ink))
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
    // A folder has a row of its own, and is not a file.
    let files = ikore_editor::archive::file_count(&entries);
    let packed: u64 = entries.iter().map(|entry| entry.compressed).sum();
    let list = entries.iter().take(500).enumerate().map(|(at, entry)| {
        div()
            .id(("ws-zip", at))
            .debug_selector({
                let name = entry.name.clone();
                move || format!("ws-zip:{name}")
            })
            .h(px(28.0))
            .px(px(12.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .divider(Side::Bottom)
            .cursor_pointer()
            .when(at == selected, |row| row.bg(theme::accent_soft()))
            .when(at != selected, |row| {
                row.hover(|row| row.bg(theme::surface_hover()))
            })
            .on_click(cx.listener(move |model, _, _, cx| {
                model.workspace_v4.zip_selected = Some(at);
                cx.notify();
            }))
            .child({
                let (glyph, ink) = if entry.is_folder() {
                    (Icon::Folder, theme::text_muted())
                } else {
                    super::view::file_icon(&FileKey::project(&entry.name))
                };
                icon(glyph, px(14.0), ink)
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(entry.name.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .font_family(theme::code_font())
                    .text_size(px(12.0))
                    .text_color(theme::text_muted())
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
    let drawn = read.as_ref().as_ref().and_then(|(_, (_, pixels))| *pixels);
    let preview: AnyElement = match read.as_ref() {
        Some((bytes, (image, pixels))) => {
            let (image, pixels) = (image.clone(), *pixels);
            match image {
                Some(image) => picture_within(&model.workspace_v4.pictures, image, pixels, 560.0)
                    .into_any_element(),
                None if !bytes.iter().take(4_000).any(|&b| b == 0) => div()
                    .font_family(theme::code_font())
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
                .h(px(36.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .divider(Side::Bottom)
                .child(div().font_weight(theme::strong()).child(format!(
                    "{} {}",
                    files,
                    if files == 1 { "file" } else { "files" }
                )))
                .child(
                    div()
                        .text_color(theme::text_muted())
                        .child(format!("· {} packed", files::size_words(packed))),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(
                    div()
                        .id("ws-zip-list")
                        .w(gpui::relative(0.46))
                        .h_full()
                        .overflow_y_scroll()
                        .divider(Side::Right)
                        .child(
                            div()
                                .h(px(28.0))
                                .px(px(12.0))
                                .flex()
                                .items_center()
                                .justify_between()
                                .divider(Side::Bottom)
                                .bg(theme::surface())
                                .text_size(px(12.0))
                                .text_color(theme::text_muted())
                                .child("Name")
                                .child("Size"),
                        )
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
                        .child(div().text_color(theme::text_muted()).child(match drawn {
                            Some((w, h)) => format!("{} · {w} × {h}", entry.name),
                            None => entry.name.clone(),
                        }))
                        .child(preview)
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme::text_subtle())
                                .child("Opening one does not extract the archive."),
                        ),
                ),
        )
        .into_any_element()
}

pub(crate) fn card(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    card_because(model, doc, None, cx)
}

/// The card of a file, and why it is one when the app reads that type.
pub(crate) fn card_because(
    model: &AppModel,
    doc: &Arc<files::Doc>,
    why: Option<String>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let key: FileKey = doc.key.clone();
    let open = key.clone();
    let reveal = key.clone();
    let changed = super::view::changed_words(doc.modified_ms, model.workspace_v4.now());
    let chip = |text: String| pill(text, theme::text_muted(), theme::surface_raised());
    let mut chips = vec![chip(files::size_words(doc.size))];
    chips.extend(doc.facts.iter().cloned().map(chip));
    if doc.modified_ms > 0 {
        chips.push(chip(format!("changed {changed}")));
    }
    let header = div()
        .mt(px(18.0))
        .flex()
        .gap(px(20.0))
        .p(px(24.0))
        .rounded(px(12.0))
        .card_corners()
        .border_1()
        .border_color(theme::border())
        .frame()
        .bg(theme::surface())
        .child(
            div()
                .size(px(76.0))
                .flex_shrink_0()
                .rounded(px(16.0))
                .card_corners()
                .border_1()
                .border_color(theme::border_strong())
                .control_edge(None)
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
                        .text_size(px(12.0))
                        .text_color(theme::text_subtle())
                        .child(doc.kind.label()),
                )
                .child(
                    div()
                        .text_size(px(18.0))
                        .font_weight(theme::strong())
                        .child(key.name().to_owned()),
                )
                .child(
                    div()
                        .font_family(theme::code_font())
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
                            primary(
                                "ws-open-system",
                                Some(Icon::ExternalLink),
                                "Open in system app",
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
    content.extend(why.map(|why| {
        div()
            .debug_selector(|| "ws-card-why".into())
            .px(px(4.0))
            .text_size(px(12.5))
            .text_color(theme::text_muted())
            .child(format!("Not shown here: {why}"))
            .into_any_element()
    }));
    scrolled("ws-card", content, model)
}
