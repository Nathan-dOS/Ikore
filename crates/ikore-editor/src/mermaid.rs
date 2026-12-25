//! The Mermaid diagrams repositories write, laid out by the app and painted with GPUI (`N210`):
//! flowcharts, state diagrams and sequence diagrams. No web engine; a diagram this module does
//! not know is shown as its source.

use std::collections::{HashMap, HashSet, VecDeque};

/// The width of a character of the diagram text, in logical units, at the drawn size.
pub const CHAR_WIDTH: f32 = 6.7;
pub const LINE_HEIGHT: f32 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeKind {
    Rect,
    Round,
    Stadium,
    Diamond,
    Circle,
    Cylinder,
    Subroutine,
    /// A state diagram's start or end point.
    Point,
    /// A participant of a sequence.
    Actor,
    /// A note over lifelines.
    Note,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    pub kind: ShapeKind,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Head {
    None,
    Arrow,
    Open,
    Cross,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Edge {
    /// A cubic curve: start, two controls, end.
    pub points: [(f32, f32); 4],
    pub dashed: bool,
    pub thick: bool,
    pub head: Head,
    /// The words of the edge, and where their middle is.
    pub label: Option<(String, f32, f32)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub label: String,
    /// The `else` lines inside an `alt`.
    pub splits: Vec<(f32, String)>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Diagram {
    pub width: f32,
    pub height: f32,
    pub shapes: Vec<Shape>,
    pub edges: Vec<Edge>,
    pub frames: Vec<Frame>,
}

const MOST_SOURCE: usize = 20_000;
const MOST_LINKS: usize = 600;
const MOST_STEPS: usize = 400;
const MOST_ACTORS: usize = 60;

/// The diagram of a fence, or `None` for a kind this module does not draw.
pub fn layout(source: &str) -> Option<Diagram> {
    // A page is no place for a huge graph; past these limits the fence shows as code.
    if source.len() > MOST_SOURCE {
        return None;
    }
    let mut lines = source
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("%%"));
    let first = lines.next()?;
    let mut words = first.split_whitespace();
    let kind = words.next()?;
    let rest: Vec<&str> = lines.collect();
    match kind {
        "flowchart" | "graph" => {
            let direction = Direction::parse(words.next().unwrap_or("TD"));
            flow(parse_flow(&rest), direction)
        }
        "stateDiagram" | "stateDiagram-v2" => flow(parse_state(&rest), Direction::Down),
        "sequenceDiagram" => sequence(&rest),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Down,
    Up,
    Right,
    Left,
}

impl Direction {
    fn parse(word: &str) -> Self {
        match word {
            "LR" => Self::Right,
            "RL" => Self::Left,
            "BT" => Self::Up,
            _ => Self::Down,
        }
    }

    fn horizontal(self) -> bool {
        matches!(self, Self::Right | Self::Left)
    }
}

#[derive(Debug, Clone)]
struct Node {
    lines: Vec<String>,
    kind: ShapeKind,
    group: Option<usize>,
}

#[derive(Debug, Clone)]
struct Link {
    from: usize,
    to: usize,
    label: String,
    dashed: bool,
    thick: bool,
    head: Head,
}

#[derive(Debug, Clone, Default)]
struct Graph {
    nodes: Vec<Node>,
    links: Vec<Link>,
    groups: Vec<String>,
    places: HashMap<String, usize>,
}

impl Graph {
    fn node(
        &mut self,
        id: &str,
        lines: Option<Vec<String>>,
        kind: Option<ShapeKind>,
        group: Option<usize>,
    ) -> usize {
        if let Some(&at) = self.places.get(id) {
            if let Some(lines) = lines {
                self.nodes[at].lines = lines;
            }
            if let Some(kind) = kind {
                self.nodes[at].kind = kind;
            }
            // A node first seen outside a subgraph belongs to the one that names it.
            if self.nodes[at].group.is_none() {
                self.nodes[at].group = group;
            }
            return at;
        }
        let at = self.nodes.len();
        self.nodes.push(Node {
            lines: lines.unwrap_or_else(|| vec![id.to_owned()]),
            kind: kind.unwrap_or(ShapeKind::Rect),
            group,
        });
        self.places.insert(id.to_owned(), at);
        at
    }
}

/// The words of a label: `<br/>` breaks them, and quotes and markdown ticks go.
fn words(raw: &str) -> Vec<String> {
    let cleaned = raw
        .trim()
        .trim_matches('"')
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("<br>", "\n")
        .replace("\\n", "\n")
        .replace('`', "");
    cleaned.lines().map(|line| line.trim().to_owned()).collect()
}

/// `id`, or `id[label]` and the other shapes, at the start of `text`: the node, and the rest.
fn node_at<'t>(graph: &mut Graph, text: &'t str, group: Option<usize>) -> Option<(usize, &'t str)> {
    let text = text.trim_start();
    let end = text
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    if end == 0 {
        return None;
    }
    let id = &text[..end];
    let rest = &text[end..];
    const SHAPES: [(&str, &str, ShapeKind); 9] = [
        ("((", "))", ShapeKind::Circle),
        ("([", "])", ShapeKind::Stadium),
        ("[(", ")]", ShapeKind::Cylinder),
        ("[[", "]]", ShapeKind::Subroutine),
        ("{{", "}}", ShapeKind::Diamond),
        ("[", "]", ShapeKind::Rect),
        ("(", ")", ShapeKind::Round),
        ("{", "}", ShapeKind::Diamond),
        (">", "]", ShapeKind::Rect),
    ];
    for (open, close, kind) in SHAPES {
        if let Some(inside) = rest.strip_prefix(open) {
            let quoted = inside.trim_start().starts_with('"');
            let close_at = if quoted {
                let start = inside.find('"')?;
                let second = inside[start + 1..].find('"')? + start + 1;
                inside[second..].find(close).map(|at| at + second)
            } else {
                inside.find(close)
            }?;
            let at = graph.node(id, Some(words(&inside[..close_at])), Some(kind), group);
            let rest = &inside[close_at + close.len()..];
            return Some((at, strip_class(rest)));
        }
    }
    let at = graph.node(id, None, None, group);
    Some((at, strip_class(rest)))
}

fn strip_class(rest: &str) -> &str {
    match rest.strip_prefix(":::") {
        Some(after) => {
            let end = after
                .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'))
                .unwrap_or(after.len());
            &after[end..]
        }
        None => rest,
    }
}

/// An arrow at the start of `text`: its label, look and the rest.
fn arrow_at(text: &str) -> Option<(String, bool, bool, Head, &str)> {
    let text = text.trim_start();
    // `-- words -->`, `-. words .->`, `== words ==>`
    for (open, closes, dashed, thick) in [
        ("-- ", ["-->", "---"], false, false),
        ("-. ", [".->", ".-"], true, false),
        ("== ", ["==>", "==="], false, true),
    ] {
        if let Some(rest) = text.strip_prefix(open)
            && let Some((at, close)) = closes
                .iter()
                .filter_map(|close| rest.find(close).map(|at| (at, *close)))
                .min_by_key(|(at, _)| *at)
        {
            let head = if close.ends_with('>') {
                Head::Arrow
            } else {
                Head::None
            };
            return Some((
                rest[..at].trim().to_owned(),
                dashed,
                thick,
                head,
                &rest[at + close.len()..],
            ));
        }
    }
    for (token, dashed, thick, head) in [
        ("<-->", false, false, Head::Arrow),
        ("-.->", true, false, Head::Arrow),
        ("-.-", true, false, Head::None),
        ("==>", false, true, Head::Arrow),
        ("===", false, true, Head::None),
        ("--x", false, false, Head::Cross),
        ("--o", false, false, Head::Open),
        ("-->", false, false, Head::Arrow),
        ("---", false, false, Head::None),
    ] {
        if let Some(mut rest) = text.strip_prefix(token) {
            // Longer arrows (`--->`) say the same.
            rest = rest.trim_start_matches(['-', '=']);
            let mut head = head;
            if let Some(after) = rest.strip_prefix('>') {
                rest = after;
                head = Head::Arrow;
            }
            let mut label = String::new();
            if let Some(after) = rest.trim_start().strip_prefix('|')
                && let Some(end) = after.find('|')
            {
                label = after[..end].trim().trim_matches('"').to_owned();
                rest = &after[end + 1..];
            }
            return Some((label, dashed, thick, head, rest));
        }
    }
    None
}

fn parse_flow(lines: &[&str]) -> Graph {
    let mut graph = Graph::default();
    let mut stack: Vec<usize> = Vec::new();
    for raw in lines {
        let line = raw.trim().trim_end_matches(';');
        let first = line.split_whitespace().next().unwrap_or_default();
        match first {
            "classDef" | "class" | "style" | "click" | "linkStyle" | "direction" => continue,
            "subgraph" => {
                let rest = line["subgraph".len()..].trim();
                let title = rest
                    .find('[')
                    .and_then(|at| rest[at + 1..].strip_suffix(']'))
                    .unwrap_or(rest);
                graph.groups.push(words(title).join(" "));
                stack.push(graph.groups.len() - 1);
                continue;
            }
            "end" => {
                stack.pop();
                continue;
            }
            _ => {}
        }
        let group = stack.last().copied();
        let mut rest = line;
        let Some((first_node, after)) = node_at(&mut graph, rest, group) else {
            continue;
        };
        let mut from = vec![first_node];
        rest = after;
        loop {
            // `A & B --> C`
            while let Some(after) = rest.trim_start().strip_prefix('&') {
                let Some((node, after)) = node_at(&mut graph, after, group) else {
                    break;
                };
                from.push(node);
                rest = after;
            }
            let Some((label, dashed, thick, head, after)) = arrow_at(rest) else {
                break;
            };
            let Some((node, mut after)) = node_at(&mut graph, after, group) else {
                break;
            };
            let mut to = vec![node];
            while let Some(more) = after.trim_start().strip_prefix('&') {
                let Some((node, next)) = node_at(&mut graph, more, group) else {
                    break;
                };
                to.push(node);
                after = next;
            }
            for &a in &from {
                for &b in &to {
                    if graph.links.len() > MOST_LINKS {
                        break;
                    }
                    graph.links.push(Link {
                        from: a,
                        to: b,
                        label: label.clone(),
                        dashed,
                        thick,
                        head,
                    });
                }
            }
            from = to;
            rest = after;
        }
    }
    graph
}

fn parse_state(lines: &[&str]) -> Graph {
    let mut graph = Graph::default();
    let mut starts = 0usize;
    for raw in lines {
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix("state ") {
            let rest = rest.trim_end_matches('{').trim();
            if let Some((label, id)) = rest.split_once(" as ") {
                graph.node(id.trim(), Some(words(label)), Some(ShapeKind::Round), None);
            }
            continue;
        }
        let Some((from, to)) = line.split_once("-->") else {
            if let Some((id, label)) = line.split_once(':') {
                let id = id.trim();
                if !id.is_empty() && !id.contains(' ') {
                    graph.node(id, Some(words(label)), Some(ShapeKind::Round), None);
                }
            }
            continue;
        };
        let (to, label) = to.split_once(':').unwrap_or((to, ""));
        let mut point = |name: &str, start: bool| {
            let name = name.trim();
            if name == "[*]" {
                starts += 1;
                let id = if start {
                    "__start".to_owned()
                } else {
                    format!("__end{starts}")
                };
                graph.node(&id, Some(Vec::new()), Some(ShapeKind::Point), None)
            } else {
                graph.node(name, None, Some(ShapeKind::Round), None)
            }
        };
        let from = point(from, true);
        let to = point(to, false);
        graph.links.push(Link {
            from,
            to,
            label: label.trim().to_owned(),
            dashed: false,
            thick: false,
            head: Head::Arrow,
        });
    }
    graph
}

fn size_of(node: &Node) -> (f32, f32) {
    if node.kind == ShapeKind::Point {
        return (14.0, 14.0);
    }
    let longest = node
        .lines
        .iter()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(1) as f32;
    let text_w = longest * CHAR_WIDTH;
    let text_h = node.lines.len().max(1) as f32 * LINE_HEIGHT;
    match node.kind {
        ShapeKind::Diamond => (text_w * 1.35 + 34.0, text_h * 1.6 + 22.0),
        ShapeKind::Circle => {
            let side = (text_w + 24.0).max(text_h + 24.0);
            (side, side)
        }
        ShapeKind::Cylinder => (text_w + 30.0, text_h + 28.0),
        _ => ((text_w + 28.0).max(56.0), text_h + 18.0),
    }
}

/// Layers by longest path (back edges set aside), then orders each layer by the middle of its
/// neighbours, then places the layers along the direction.
fn flow(graph: Graph, direction: Direction) -> Option<Diagram> {
    let count = graph.nodes.len();
    if count == 0 || count > 400 || graph.links.len() > MOST_LINKS {
        return None;
    }
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); count];
    for link in &graph.links {
        if link.from != link.to {
            out[link.from].push(link.to);
        }
    }
    // Back edges of a depth-first walk keep cycles from growing forever.
    let mut state = vec![0u8; count];
    let mut back: HashSet<(usize, usize)> = HashSet::new();
    for root in 0..count {
        if state[root] != 0 {
            continue;
        }
        let mut stack = vec![(root, 0usize)];
        state[root] = 1;
        while let Some(&mut (node, ref mut next)) = stack.last_mut() {
            if let Some(&child) = out[node].get(*next) {
                *next += 1;
                match state[child] {
                    0 => {
                        state[child] = 1;
                        stack.push((child, 0));
                    }
                    1 => {
                        back.insert((node, child));
                    }
                    _ => {}
                }
            } else {
                state[node] = 2;
                stack.pop();
            }
        }
    }
    let mut incoming = vec![0usize; count];
    for (from, targets) in out.iter().enumerate() {
        for &to in targets {
            if !back.contains(&(from, to)) {
                incoming[to] += 1;
            }
        }
    }
    let mut layer = vec![0usize; count];
    let mut ready: VecDeque<usize> = (0..count).filter(|&n| incoming[n] == 0).collect();
    while let Some(node) = ready.pop_front() {
        for &to in &out[node] {
            if back.contains(&(node, to)) {
                continue;
            }
            layer[to] = layer[to].max(layer[node] + 1);
            incoming[to] -= 1;
            if incoming[to] == 0 {
                ready.push_back(to);
            }
        }
    }
    let layers = layer.iter().max().copied().unwrap_or(0) + 1;
    let mut rows: Vec<Vec<usize>> = vec![Vec::new(); layers];
    for node in 0..count {
        rows[layer[node]].push(node);
    }
    let mut place = vec![0f32; count];
    for row in &rows {
        for (at, &node) in row.iter().enumerate() {
            place[node] = at as f32;
        }
    }
    let mut neighbours: Vec<Vec<usize>> = vec![Vec::new(); count];
    for link in &graph.links {
        neighbours[link.from].push(link.to);
        neighbours[link.to].push(link.from);
    }
    for _ in 0..3 {
        for row in &mut rows {
            let mut keyed: Vec<(f32, usize)> = row
                .iter()
                .map(|&node| {
                    let around: Vec<f32> = neighbours[node]
                        .iter()
                        .filter(|&&n| layer[n] != layer[node])
                        .map(|&n| place[n])
                        .collect();
                    let middle = if around.is_empty() {
                        place[node]
                    } else {
                        around.iter().sum::<f32>() / around.len() as f32
                    };
                    (middle, node)
                })
                .collect();
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
            *row = keyed.into_iter().map(|(_, node)| node).collect();
            for (at, &node) in row.iter().enumerate() {
                place[node] = at as f32;
            }
        }
    }

    let sizes: Vec<(f32, f32)> = graph.nodes.iter().map(size_of).collect();
    let horizontal = direction.horizontal();
    let along = |n: usize| if horizontal { sizes[n].0 } else { sizes[n].1 };
    let across = |n: usize| if horizontal { sizes[n].1 } else { sizes[n].0 };
    let widest_label = graph
        .links
        .iter()
        .map(|link| link.label.chars().count())
        .max()
        .unwrap_or(0) as f32
        * CHAR_WIDTH;
    let layer_gap = if horizontal {
        (widest_label + 28.0).clamp(44.0, 170.0)
    } else {
        42.0
    };
    let node_gap = 26.0;
    let breadth: Vec<f32> = rows
        .iter()
        .map(|row| {
            row.iter().map(|&n| across(n)).sum::<f32>()
                + node_gap * row.len().saturating_sub(1) as f32
        })
        .collect();
    let widest = breadth.iter().copied().fold(0.0, f32::max);
    let margin = 18.0;
    let mut at = vec![(0.0f32, 0.0f32); count];
    let mut offset = margin;
    for (index, row) in rows.iter().enumerate() {
        let depth = row.iter().map(|&n| along(n)).fold(0.0, f32::max);
        let mut cross = margin + (widest - breadth[index]) / 2.0;
        for &node in row {
            let main = offset + (depth - along(node)) / 2.0;
            at[node] = if horizontal {
                (main, cross)
            } else {
                (cross, main)
            };
            cross += across(node) + node_gap;
        }
        offset += depth + layer_gap;
    }
    let length = offset - layer_gap + margin;
    let (width, height) = if horizontal {
        (length, widest + margin * 2.0)
    } else {
        (widest + margin * 2.0, length)
    };
    if matches!(direction, Direction::Up) {
        for (node, place) in at.iter_mut().enumerate() {
            place.1 = height - place.1 - sizes[node].1;
        }
    }
    if matches!(direction, Direction::Left) {
        for (node, place) in at.iter_mut().enumerate() {
            place.0 = width - place.0 - sizes[node].0;
        }
    }

    let shapes = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(node, data)| Shape {
            kind: data.kind,
            x: at[node].0,
            y: at[node].1,
            w: sizes[node].0,
            h: sizes[node].1,
            lines: data.lines.clone(),
        })
        .collect::<Vec<_>>();
    let center = |n: usize| (at[n].0 + sizes[n].0 / 2.0, at[n].1 + sizes[n].1 / 2.0);
    let edges = graph
        .links
        .iter()
        .map(|link| {
            let (a, b) = (center(link.from), center(link.to));
            let points = if link.from == link.to {
                let (x, y) = (at[link.from].0 + sizes[link.from].0, a.1);
                [
                    (x, y - 6.0),
                    (x + 34.0, y - 28.0),
                    (x + 34.0, y + 28.0),
                    (x, y + 6.0),
                ]
            } else {
                curve(
                    (a, sizes[link.from]),
                    (b, sizes[link.to]),
                    horizontal,
                    back.contains(&(link.from, link.to)),
                )
            };
            let label = (!link.label.is_empty()).then(|| {
                let [p0, p1, p2, p3] = points;
                let mid = |a: f32, b: f32, c: f32, d: f32| (a + 3.0 * b + 3.0 * c + d) / 8.0;
                (
                    link.label.clone(),
                    mid(p0.0, p1.0, p2.0, p3.0),
                    mid(p0.1, p1.1, p2.1, p3.1),
                )
            });
            Edge {
                points,
                dashed: link.dashed,
                thick: link.thick,
                head: link.head,
                label,
            }
        })
        .collect();
    let frames = graph
        .groups
        .iter()
        .enumerate()
        .filter_map(|(group, label)| {
            let members: Vec<usize> = (0..count)
                .filter(|&n| graph.nodes[n].group == Some(group))
                .collect();
            let x = members.iter().map(|&n| at[n].0).fold(f32::MAX, f32::min);
            let y = members.iter().map(|&n| at[n].1).fold(f32::MAX, f32::min);
            let right = members
                .iter()
                .map(|&n| at[n].0 + sizes[n].0)
                .fold(f32::MIN, f32::max);
            let bottom = members
                .iter()
                .map(|&n| at[n].1 + sizes[n].1)
                .fold(f32::MIN, f32::max);
            (!members.is_empty()).then(|| Frame {
                x: x - 12.0,
                y: y - 20.0,
                w: right - x + 24.0,
                h: bottom - y + 30.0,
                label: label.clone(),
                splits: Vec::new(),
            })
        })
        .collect();
    Some(Diagram {
        width,
        height,
        shapes,
        edges,
        frames,
    })
}

/// A curve from the border of one box to the border of another, along the direction of the
/// diagram. A back edge loops around the side.
fn curve(
    from: ((f32, f32), (f32, f32)),
    to: ((f32, f32), (f32, f32)),
    horizontal: bool,
    back: bool,
) -> [(f32, f32); 4] {
    let ((ax, ay), (aw, ah)) = from;
    let ((bx, by), (bw, bh)) = to;
    if back {
        return if horizontal {
            let start = (ax, ay + ah / 2.0);
            let end = (bx, by + bh / 2.0);
            let low = start.1.max(end.1) + 34.0;
            [start, (start.0, low), (end.0, low), end]
        } else {
            let start = (ax + aw / 2.0, ay);
            let end = (bx + bw / 2.0, by);
            let right = start.0.max(end.0) + 40.0;
            [start, (right, start.1), (right, end.1), end]
        };
    }
    if horizontal {
        let forward = bx >= ax;
        let start = (ax + if forward { aw / 2.0 } else { -aw / 2.0 }, ay);
        let end = (bx + if forward { -bw / 2.0 } else { bw / 2.0 }, by);
        let mid = (start.0 + end.0) / 2.0;
        [start, (mid, start.1), (mid, end.1), end]
    } else {
        let down = by >= ay;
        let start = (ax, ay + if down { ah / 2.0 } else { -ah / 2.0 });
        let end = (bx, by + if down { -bh / 2.0 } else { bh / 2.0 });
        let mid = (start.1 + end.1) / 2.0;
        [start, (start.0, mid), (end.0, mid), end]
    }
}

fn sequence(lines: &[&str]) -> Option<Diagram> {
    let mut names: Vec<(String, String)> = Vec::new();
    let find = |names: &mut Vec<(String, String)>, id: &str| -> usize {
        let id = id.trim().trim_start_matches(['+', '-']).trim();
        match names.iter().position(|(known, _)| known == id) {
            Some(at) => at,
            None => {
                names.push((id.to_owned(), id.to_owned()));
                names.len() - 1
            }
        }
    };
    enum Step {
        Message(usize, usize, String, bool, Head),
        Note(usize, usize, String),
        Open(String),
        Split(String),
        Close,
    }
    let mut steps = Vec::new();
    for raw in lines {
        let line = raw.trim().trim_end_matches(';');
        let first = line.split_whitespace().next().unwrap_or_default();
        match first {
            "participant" | "actor" => {
                let rest = line[first.len()..].trim();
                let (id, label) = rest.split_once(" as ").unwrap_or((rest, rest));
                let at = find(&mut names, id);
                names[at].1 = label.trim().to_owned();
                continue;
            }
            "activate" | "deactivate" | "autonumber" | "title" => continue,
            "loop" | "alt" | "opt" | "par" | "critical" | "break" => {
                steps.push(Step::Open(line.to_owned()));
                continue;
            }
            "else" | "and" | "option" => {
                steps.push(Step::Split(line.to_owned()));
                continue;
            }
            "end" => {
                steps.push(Step::Close);
                continue;
            }
            _ => {}
        }
        if let Some(rest) = line.strip_prefix("Note ") {
            let (place, text) = rest.split_once(':').unwrap_or((rest, ""));
            let place = place
                .trim_start_matches("over")
                .trim_start_matches("left of")
                .trim_start_matches("right of");
            let mut ids = place.split(',');
            let a = find(&mut names, ids.next().unwrap_or_default());
            let b = ids.next().map_or(a, |id| find(&mut names, id));
            steps.push(Step::Note(a, b, text.trim().to_owned()));
            continue;
        }
        let (arrow, text) = line.split_once(':').unwrap_or((line, ""));
        let found = [
            ("-->>", true, Head::Arrow),
            ("->>", false, Head::Arrow),
            ("--x", true, Head::Cross),
            ("-x", false, Head::Cross),
            ("--)", true, Head::Open),
            ("-)", false, Head::Open),
            ("-->", true, Head::None),
            ("->", false, Head::None),
        ]
        .iter()
        .find_map(|(token, dashed, head)| {
            arrow
                .split_once(token)
                .map(|(a, b)| (a.to_owned(), b.to_owned(), *dashed, *head))
        });
        if let Some((a, b, dashed, head)) = found {
            let a = find(&mut names, &a);
            let b = find(&mut names, &b);
            steps.push(Step::Message(a, b, text.trim().to_owned(), dashed, head));
        }
    }
    if names.is_empty() || names.len() > MOST_ACTORS || steps.len() > MOST_STEPS {
        return None;
    }
    let widest_word = steps
        .iter()
        .filter_map(|step| match step {
            Step::Message(a, b, text, ..) if a != b => {
                Some(text.chars().count() as f32 * CHAR_WIDTH / (a.abs_diff(*b) as f32).max(1.0))
            }
            _ => None,
        })
        .fold(0.0, f32::max);
    let widest_name = names
        .iter()
        .map(|(_, label)| label.chars().count() as f32 * CHAR_WIDTH + 26.0)
        .fold(72.0, f32::max);
    let gap = (widest_word + 28.0).max(widest_name + 30.0).min(300.0);
    let margin = 16.0;
    let center = |at: usize| margin + widest_name / 2.0 + at as f32 * gap;
    let head_height = 34.0;
    let mut y = margin + head_height + 22.0;
    let mut edges = Vec::new();
    let mut shapes = Vec::new();
    let mut frames: Vec<Frame> = Vec::new();
    let mut open: Vec<Frame> = Vec::new();
    let width = center(names.len() - 1) + widest_name / 2.0 + margin;
    for step in steps {
        match step {
            Step::Message(a, b, text, dashed, head) => {
                let label = (!text.is_empty()).then(|| {
                    (
                        text.clone(),
                        (center(a) + center(b)) / 2.0 + if a == b { 60.0 } else { 0.0 },
                        y - 9.0,
                    )
                });
                let points = if a == b {
                    let x = center(a);
                    [
                        (x, y),
                        (x + 40.0, y - 2.0),
                        (x + 40.0, y + 18.0),
                        (x, y + 16.0),
                    ]
                } else {
                    let (from, to) = (center(a), center(b));
                    let third = (to - from) / 3.0;
                    [(from, y), (from + third, y), (to - third, y), (to, y)]
                };
                edges.push(Edge {
                    points,
                    dashed,
                    thick: false,
                    head,
                    label,
                });
                y += if a == b { 40.0 } else { 32.0 };
            }
            Step::Note(a, b, text) => {
                let lines = words(&text);
                let h = lines.len().max(1) as f32 * LINE_HEIGHT + 12.0;
                let left = center(a.min(b));
                let right = center(a.max(b));
                let text_w = lines.iter().map(|l| l.chars().count()).max().unwrap_or(1) as f32
                    * CHAR_WIDTH
                    + 20.0;
                let w = (right - left + 50.0).max(text_w);
                shapes.push(Shape {
                    kind: ShapeKind::Note,
                    x: (left + right) / 2.0 - w / 2.0,
                    y: y - 12.0,
                    w,
                    h,
                    lines,
                });
                y += h + 14.0;
            }
            Step::Open(label) => {
                open.push(Frame {
                    x: margin / 2.0 + open.len() as f32 * 8.0,
                    y: y - 10.0,
                    w: 0.0,
                    h: 0.0,
                    label,
                    splits: Vec::new(),
                });
                y += 26.0;
            }
            Step::Split(label) => {
                if let Some(frame) = open.last_mut() {
                    frame.splits.push((y - 8.0, label));
                    y += 22.0;
                }
            }
            Step::Close => {
                if let Some(mut frame) = open.pop() {
                    frame.w = width - 2.0 * frame.x;
                    frame.h = y - frame.y - 6.0;
                    frames.push(frame);
                    y += 8.0;
                }
            }
        }
    }
    while let Some(mut frame) = open.pop() {
        frame.w = width - 2.0 * frame.x;
        frame.h = y - frame.y;
        frames.push(frame);
    }
    let bottom = y + 6.0;
    for (at, (_, label)) in names.iter().enumerate() {
        let w = (label.chars().count() as f32 * CHAR_WIDTH + 26.0).max(72.0);
        shapes.push(Shape {
            kind: ShapeKind::Actor,
            x: center(at) - w / 2.0,
            y: margin,
            w,
            h: head_height,
            lines: vec![label.clone()],
        });
        let x = center(at);
        edges.insert(
            at,
            Edge {
                points: [
                    (x, margin + head_height),
                    (x, margin + head_height),
                    (x, bottom),
                    (x, bottom),
                ],
                dashed: true,
                thick: false,
                head: Head::None,
                label: None,
            },
        );
    }
    Some(Diagram {
        width,
        height: bottom + margin,
        shapes,
        edges,
        frames,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of<'d>(diagram: &'d Diagram, label: &str) -> &'d Shape {
        diagram
            .shapes
            .iter()
            .find(|shape| shape.lines.join(" ") == label)
            .unwrap_or_else(|| panic!("no shape says {label}: {:?}", diagram.shapes))
    }

    #[test]
    fn a_diagram_made_to_explode_is_shown_as_its_source() {
        let many = vec!["a"; 3_000].join("&");
        let source = format!("flowchart LR\n{many} --> {many}\n");
        assert!(layout(&source).is_none());
        let talk = format!("sequenceDiagram\n{}", "A->>B: hi\n".repeat(2_000));
        assert!(layout(&talk).is_none());
    }

    #[test]
    fn a_flowchart_is_laid_out_in_layers_with_its_shapes_and_words() {
        let diagram = layout(
            "flowchart LR\n  U[You] -->|asks| F{Forge}\n  F --> P([Pipeline]) & D[(Database)]\n  P -.-> F\n  subgraph core [The core]\n    P\n  end",
        )
        .unwrap();
        let you = text_of(&diagram, "You");
        let forge = text_of(&diagram, "Forge");
        let pipeline = text_of(&diagram, "Pipeline");
        assert_eq!(forge.kind, ShapeKind::Diamond);
        assert_eq!(pipeline.kind, ShapeKind::Stadium);
        assert_eq!(text_of(&diagram, "Database").kind, ShapeKind::Cylinder);
        assert!(you.x + you.w < forge.x, "left to right");
        assert!(forge.x + forge.w < pipeline.x);
        assert_eq!(diagram.edges.len(), 4);
        assert_eq!(diagram.edges[0].label.as_ref().unwrap().0, "asks");
        assert!(diagram.edges[3].dashed);
        assert_eq!(diagram.frames[0].label, "The core");
        assert!(diagram.width > 0.0 && diagram.height > 0.0);
        for shape in &diagram.shapes {
            assert!(shape.x >= 0.0 && shape.x + shape.w <= diagram.width + 0.5);
            assert!(shape.y >= 0.0 && shape.y + shape.h <= diagram.height + 0.5);
        }
    }

    #[test]
    fn a_cycle_does_not_grow_and_the_layers_go_down() {
        let diagram = layout("graph TD; A-->B\n B-->C\n C-->A").unwrap();
        assert!(diagram.height < 400.0, "{}", diagram.height);
    }

    #[test]
    fn a_state_diagram_has_its_start_and_its_words() {
        let diagram =
            layout("stateDiagram-v2\n  [*] --> Idle\n  Idle --> Running: start\n  Running --> [*]")
                .unwrap();
        assert_eq!(
            diagram
                .shapes
                .iter()
                .filter(|s| s.kind == ShapeKind::Point)
                .count(),
            2
        );
        assert!(
            diagram
                .edges
                .iter()
                .any(|e| e.label.as_ref().is_some_and(|l| l.0 == "start"))
        );
    }

    #[test]
    fn a_sequence_keeps_the_order_of_its_messages_and_frames() {
        let diagram = layout(
            "sequenceDiagram\n  participant U as You\n  participant A as Agent\n  U->>A: ask\n  alt yes\n    A-->>U: done\n  else no\n    A--xU: stop\n  end\n  Note over U,A: the end",
        )
        .unwrap();
        assert_eq!(
            diagram
                .shapes
                .iter()
                .filter(|s| s.kind == ShapeKind::Actor)
                .count(),
            2
        );
        let messages: Vec<f32> = diagram
            .edges
            .iter()
            .filter(|e| e.label.is_some())
            .map(|e| e.points[0].1)
            .collect();
        assert_eq!(messages.len(), 3);
        assert!(messages.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(diagram.frames[0].label, "alt yes");
        assert_eq!(diagram.frames[0].splits.len(), 1);
    }

    #[test]
    fn a_kind_the_app_does_not_draw_stays_source() {
        assert!(layout("gantt\n  title x").is_none());
        assert!(layout("").is_none());
    }
}
