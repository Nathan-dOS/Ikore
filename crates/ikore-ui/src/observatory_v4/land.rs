//! The shape of the Sky (`N192`, `N197`): each folder of the code is a region, with borders that
//! look drawn by hand, and the light of a region says how much of it has Stars.
//!
//! The shape comes from the folders and never from the notes, so a new note does not move the
//! others. It is kept for the developer (`N182`): a folder that appears takes a part of its
//! closest neighbour, and what was already there stays where it was.
//!
//! Everything here is heavy and runs away from the thread that draws.

use std::collections::BTreeMap;
use std::sync::Arc;

use gpui::RenderImage;
use ikore_core::sky_survey::SurveyFolder;
use serde_json::{Value, json};

use crate::pipelines_v4::world::Point2;

/// The Sky of a large project, in its own units.
pub(crate) const FULL: Point2 = [4000.0, 2600.0];
/// The side of a cell of the grid the regions are worked out on.
pub(crate) const CELL: f32 = 10.0;
/// The side of the squares past the edge.
const PAST: f32 = CELL * 2.0;
/// Regions seen from far away, and inside each of them.
const MOST_TOPS: usize = 14;
const MOST_LEAVES: usize = 10;
/// Folders that hold the code and say nothing about it.
const WRAPPERS: [&str; 16] = [
    "crates", "packages", "apps", "libs", "src", "lib", "services", "modules", "internal", "pkg",
    "cmd", "app", "source", "sources", "projects", "main",
];

// ------------------------------------------------------------------ numbers that repeat

/// The same numbers for the same seed, on every machine.
#[derive(Debug, Clone)]
pub(crate) struct Dice(u32);

impl Dice {
    pub(crate) fn new(seed: u32) -> Self {
        Self(seed)
    }

    pub(crate) fn of(text: &str) -> Self {
        Self(hash(text))
    }

    /// From 0 up to 1.
    pub(crate) fn roll(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(1 | t);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        ((t ^ (t >> 14)) as f64 / 4_294_967_296.0) as f32
    }

    /// From -0.5 up to 0.5.
    pub(crate) fn lean(&mut self) -> f32 {
        self.roll() - 0.5
    }

    pub(crate) fn below(&mut self, count: usize) -> usize {
        ((self.roll() * count as f32) as usize).min(count.saturating_sub(1))
    }
}

pub(crate) fn hash(text: &str) -> u32 {
    text.bytes().fold(2_166_136_261, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(16_777_619)
    })
}

/// Soft noise from -1 to 1, for the borders.
struct Noise(Vec<f32>);

impl Noise {
    const SIDE: usize = 64;

    fn new(seed: u32) -> Self {
        let mut dice = Dice::new(seed);
        Self(
            (0..(Self::SIDE + 1) * (Self::SIDE + 1))
                .map(|_| dice.roll() * 2.0 - 1.0)
                .collect(),
        )
    }

    fn smooth(&self, x: f32, y: f32) -> f32 {
        let side = Self::SIDE as f32;
        let (x, y) = (x.rem_euclid(side), y.rem_euclid(side));
        let (column, row) = (x as usize % Self::SIDE, y as usize % Self::SIDE);
        let (fx, fy) = (x.fract(), y.fract());
        let (u, v) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
        let at = |column: usize, row: usize| self.0[row * (Self::SIDE + 1) + column];
        (at(column, row) * (1.0 - u) + at(column + 1, row) * u) * (1.0 - v)
            + (at(column, row + 1) * (1.0 - u) + at(column + 1, row + 1) * u) * v
    }

    fn at(&self, x: f32, y: f32) -> f32 {
        self.smooth(x, y) * 0.65 + self.smooth(x * 2.1 + 17.0, y * 2.1 + 9.0) * 0.35
    }
}

// ------------------------------------------------------------------ the folders

/// A region inside another: the folders it stands for, and how much of them has Stars.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Leaf {
    /// What it is called in the layout, and the folder it shows.
    pub(crate) path: String,
    pub(crate) name: String,
    /// Every folder that belongs to it.
    pub(crate) folders: Vec<String>,
    pub(crate) symbols: f32,
    pub(crate) charted: f32,
    weight: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Group {
    pub(crate) path: String,
    pub(crate) name: String,
    pub(crate) leaves: Vec<Leaf>,
}

impl Group {
    fn weight(&self) -> f32 {
        self.leaves.iter().map(|leaf| leaf.weight).sum()
    }
}

#[derive(Debug, Default)]
struct Node {
    path: String,
    symbols: f32,
    charted: f32,
    /// A folder that only a note speaks of still has a place in the Sky.
    named: f32,
    inside: BTreeMap<String, Node>,
}

impl Node {
    fn folder(&mut self, path: &str) -> &mut Self {
        let mut node = self;
        for part in path
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
        {
            let path = if node.path.is_empty() {
                part.to_owned()
            } else {
                format!("{}/{part}", node.path)
            };
            node = node.inside.entry(part.to_owned()).or_insert_with(|| Self {
                path,
                ..Self::default()
            });
        }
        node
    }

    fn own(&self) -> f32 {
        self.symbols + self.named
    }

    fn weight(&self) -> f32 {
        self.own() + self.inside.values().map(Self::weight).sum::<f32>()
    }

    fn measured(&self) -> (f32, f32) {
        self.inside
            .values()
            .fold((self.symbols, self.charted), |(symbols, charted), node| {
                let (more, with) = node.measured();
                (symbols + more, charted + with)
            })
    }

    fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or_default()
    }

    fn wraps(&self) -> bool {
        self.path.is_empty() || WRAPPERS.contains(&self.name())
    }

    fn whole(&self, name: String) -> Leaf {
        let (symbols, charted) = self.measured();
        Leaf {
            path: self.path.clone(),
            name,
            folders: vec![self.path.clone()],
            symbols,
            charted,
            weight: self.weight(),
        }
    }

    /// Only what is right in the folder, without the folders inside.
    fn alone(&self, name: String) -> Leaf {
        Leaf {
            path: format!("{}/.", self.path),
            name,
            folders: vec![self.path.clone()],
            symbols: self.symbols,
            charted: self.charted,
            weight: self.own(),
        }
    }
}

/// The parts of a node, looking through the folders that only wrap others.
fn parts<'a>(node: &'a Node, name: &str, open: bool, found: &mut Vec<(Option<&'a Node>, Leaf)>) {
    if node.inside.is_empty() || !open {
        found.push((Some(node), node.whole(name.to_owned())));
        return;
    }
    if node.own() > 0.0 {
        found.push((None, node.alone(name.to_owned())));
    }
    for inside in node.inside.values() {
        // What a wrapper holds itself is about the folder it wraps.
        let called = if inside.wraps() { name } else { inside.name() };
        parts(inside, called, inside.wraps(), found);
    }
}

/// Joins the smallest into one, so there are never more than `most`.
fn joined(mut leaves: Vec<Leaf>, most: usize, path: &str) -> Vec<Leaf> {
    if leaves.len() <= most {
        return leaves;
    }
    leaves.sort_by(|a, b| {
        b.weight
            .total_cmp(&a.weight)
            .then_with(|| a.path.cmp(&b.path))
    });
    let rest = leaves.split_off(most - 1);
    leaves.push(Leaf {
        path: format!("{path}/*"),
        name: format!("{} smaller folders", rest.len()),
        folders: rest.iter().flat_map(|leaf| leaf.folders.clone()).collect(),
        symbols: rest.iter().map(|leaf| leaf.symbols).sum(),
        charted: rest.iter().map(|leaf| leaf.charted).sum(),
        weight: rest.iter().map(|leaf| leaf.weight).sum(),
    });
    leaves
}

/// The regions of a project: the folders a developer would name, not every one there is.
pub(crate) fn groups(folders: &[SurveyFolder], named: &[&str], project: &str) -> Vec<Group> {
    let mut root = Node::default();
    for folder in folders {
        let node = root.folder(&folder.path);
        node.symbols += folder.symbols as f32;
        node.charted += folder.charted as f32;
    }
    for path in named {
        // A folder with code already has its place.
        let node = root.folder(path);
        if node.weight() == 0.0 {
            node.named = 1.0;
        }
    }
    let mut tops: Vec<(&Node, bool)> = vec![(&root, true)];
    loop {
        let total: f32 = root.weight().max(1.0);
        let next = tops
            .iter()
            .enumerate()
            .filter(|(_, (node, open))| *open && !node.inside.is_empty())
            .filter(|(_, (node, _))| {
                let more = tops.len() + node.inside.len();
                let few = tops.len() < 4 && node.weight() > total * 0.5 && node.inside.len() > 1;
                // A project that is all in one wrapper is opened however many folders it has: the
                // smallest are joined after.
                node.wraps() && (tops.len() < 4 || more <= MOST_TOPS + 1)
                    || few && more <= MOST_TOPS + 1
            })
            .max_by(|(_, (a, _)), (_, (b, _))| a.weight().total_cmp(&b.weight()))
            .map(|(index, _)| index);
        let Some(index) = next else {
            break;
        };
        let (node, _) = tops.remove(index);
        if node.own() > 0.0 {
            tops.push((node, false));
        }
        tops.extend(node.inside.values().map(|inside| (inside, true)));
    }
    let mut groups: Vec<Group> = tops
        .into_iter()
        .filter(|(node, _)| node.weight() > 0.0)
        .map(|(node, open)| {
            let name = if node.path.is_empty() {
                project.to_owned()
            } else {
                node.name().to_owned()
            };
            if !open {
                let leaf = node.alone(name.clone());
                return Group {
                    path: leaf.path.clone(),
                    name,
                    leaves: vec![leaf],
                };
            }
            let mut found = Vec::new();
            parts(node, &name, true, &mut found);
            let leaves = found.into_iter().map(|(_, leaf)| leaf).collect();
            Group {
                path: node.path.clone(),
                name,
                leaves: joined(leaves, MOST_LEAVES, &node.path),
            }
        })
        .collect();
    groups.sort_by(|a, b| {
        b.weight()
            .total_cmp(&a.weight())
            .then_with(|| a.path.cmp(&b.path))
    });
    if groups.len() > MOST_TOPS {
        let rest = groups.split_off(MOST_TOPS - 1);
        let count = rest.len();
        let leaves = rest.into_iter().flat_map(|group| group.leaves).collect();
        groups.push(Group {
            path: "*".into(),
            name: format!("{count} smaller folders"),
            leaves: joined(leaves, MOST_LEAVES, "*"),
        });
    }
    if groups.is_empty() {
        let leaf = Leaf {
            path: ".".into(),
            name: project.to_owned(),
            folders: vec![String::new()],
            symbols: 0.0,
            charted: 0.0,
            weight: 1.0,
        };
        groups.push(Group {
            path: ".".into(),
            name: project.to_owned(),
            leaves: vec![leaf],
        });
    }
    groups
}

// ------------------------------------------------------------------ where each one is

/// Where a region has its centre and how far it reaches.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Site {
    path: String,
    at: Point2,
    reach: f32,
}

/// The places of a project, kept for the developer between two openings.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Plan {
    pub(crate) size: Point2,
    tops: Vec<Site>,
    /// Each with the place of its region in `tops`.
    leaves: Vec<(usize, Site)>,
}

#[derive(Debug, Clone, Copy)]
struct Room {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// A treemap whose rooms are as square as they can be, in the order the weights came.
fn squarify(weights: &[f32], room: Room) -> Vec<Room> {
    let total: f32 = weights.iter().sum::<f32>().max(f32::MIN_POSITIVE);
    let area = room.w * room.h;
    let mut order: Vec<usize> = (0..weights.len()).collect();
    order.sort_by(|a, b| weights[*b].total_cmp(&weights[*a]).then(a.cmp(b)));
    let mut rooms = vec![room; weights.len()];
    let mut left = room;
    let mut row: Vec<(usize, f32)> = Vec::new();
    let worst = |row: &[(usize, f32)], side: f32| {
        let sum: f32 = row.iter().map(|(_, area)| area).sum();
        let most = row.iter().map(|(_, area)| *area).fold(0.0, f32::max);
        let least = row.iter().map(|(_, area)| *area).fold(f32::MAX, f32::min);
        (side * side * most / (sum * sum)).max(sum * sum / (side * side * least))
    };
    let mut lay = |row: &[(usize, f32)], left: &mut Room| {
        let sum: f32 = row.iter().map(|(_, area)| area).sum();
        if left.w >= left.h {
            let width = sum / left.h;
            let mut y = left.y;
            for (index, area) in row {
                let height = area / width;
                rooms[*index] = Room {
                    x: left.x,
                    y,
                    w: width,
                    h: height,
                };
                y += height;
            }
            left.x += width;
            left.w -= width;
        } else {
            let height = sum / left.w;
            let mut x = left.x;
            for (index, area) in row {
                let width = area / height;
                rooms[*index] = Room {
                    x,
                    y: left.y,
                    w: width,
                    h: height,
                };
                x += width;
            }
            left.y += height;
            left.h -= height;
        }
    };
    for index in order {
        let next = (index, (weights[index] / total * area).max(1.0));
        let side = left.w.min(left.h).max(1.0);
        let mut longer = row.clone();
        longer.push(next);
        if row.is_empty() || worst(&longer, side) <= worst(&row, side) {
            row = longer;
        } else {
            lay(&row, &mut left);
            row = vec![next];
        }
    }
    if !row.is_empty() {
        lay(&row, &mut left);
    }
    rooms
}

/// The middle of a room, taken from the rectangle of the treemap to the oval of the Sky: no
/// region is left out in a corner.
fn site(path: &str, room: Room, size: Point2) -> Site {
    let u = (room.x + room.w * 0.5) / size[0] * 2.0 - 1.0;
    let v = (room.y + room.h * 0.5) / size[1] * 2.0 - 1.0;
    let (x, y) = (
        u * (1.0 - v * v * 0.5).sqrt(),
        v * (1.0 - u * u * 0.5).sqrt(),
    );
    Site {
        path: path.to_owned(),
        at: [(x + 1.0) * 0.5 * size[0], (y + 1.0) * 0.5 * size[1]],
        reach: (room.w * room.h / std::f32::consts::PI).sqrt() * 0.89,
    }
}

/// How much of the Sky a weight takes: a folder ten times larger is not ten times larger here,
/// and the smallest still has room for its name.
fn shares(weights: impl Iterator<Item = f32>) -> Vec<f32> {
    let soft: Vec<f32> = weights.map(|weight| weight.max(1.0).powf(0.62)).collect();
    let floor = soft.iter().sum::<f32>() * 0.035;
    soft.into_iter().map(|weight| weight.max(floor)).collect()
}

impl Plan {
    pub(crate) fn new(groups: &[Group]) -> Self {
        let weight: f32 = groups.iter().map(Group::weight).sum();
        let scale = (weight / 1_500.0).powf(0.25).clamp(0.58, 1.0);
        let size = FULL.map(|side| (side * scale / CELL).round() * CELL);
        let whole = Room {
            x: 0.0,
            y: 0.0,
            w: size[0],
            h: size[1],
        };
        let rooms = squarify(&shares(groups.iter().map(Group::weight)), whole);
        let mut plan = Self {
            size,
            ..Self::default()
        };
        for (top, (group, room)) in groups.iter().zip(rooms).enumerate() {
            plan.tops.push(site(&group.path, room, size));
            let inside = squarify(&shares(group.leaves.iter().map(|leaf| leaf.weight)), room);
            for (leaf, room) in group.leaves.iter().zip(inside) {
                plan.leaves.push((top, site(&leaf.path, room, size)));
            }
        }
        plan
    }

    /// The same places for the folders of now: what is known stays, what is new takes a part of
    /// its closest neighbour, and what is gone leaves its room to the others. A project that
    /// changed almost entirely is planned again.
    pub(crate) fn following(&self, groups: &[Group]) -> Self {
        let leaves: usize = groups.iter().map(|group| group.leaves.len()).sum();
        let kept: usize = groups
            .iter()
            .flat_map(|group| &group.leaves)
            .filter(|leaf| self.leaves.iter().any(|(_, site)| site.path == leaf.path))
            .count();
        if self.tops.is_empty() || kept * 2 < leaves {
            return Self::new(groups);
        }
        let mut plan = Self {
            size: self.size,
            ..Self::default()
        };
        for group in groups {
            let found = self
                .tops
                .iter()
                .find(|site| site.path == group.path)
                .cloned();
            let site = found.unwrap_or_else(|| beside(&mut plan.tops, &group.path, self.size));
            plan.tops.push(site);
        }
        for (top, group) in groups.iter().enumerate() {
            let mut inside: Vec<Site> = Vec::new();
            for leaf in &group.leaves {
                let found = self
                    .leaves
                    .iter()
                    .map(|(_, site)| site)
                    .find(|site| site.path == leaf.path)
                    .cloned();
                if let Some(site) = found {
                    inside.push(site);
                }
            }
            for leaf in &group.leaves {
                if !inside.iter().any(|site| site.path == leaf.path) {
                    let site = if inside.is_empty() {
                        Site {
                            path: leaf.path.clone(),
                            ..plan.tops[top].clone()
                        }
                    } else {
                        beside(&mut inside, &leaf.path, self.size)
                    };
                    inside.push(site);
                }
            }
            for leaf in &group.leaves {
                if let Some(site) = inside.iter().find(|site| site.path == leaf.path) {
                    plan.leaves.push((top, site.clone()));
                }
            }
        }
        plan
    }

    pub(crate) fn to_text(&self) -> String {
        let site = |site: &Site| json!([site.path, site.at[0], site.at[1], site.reach]);
        json!({
            "v": 1,
            "size": self.size,
            "tops": self.tops.iter().map(site).collect::<Vec<_>>(),
            "leaves": self
                .leaves
                .iter()
                .map(|(top, leaf)| json!([top, site(leaf)]))
                .collect::<Vec<_>>(),
        })
        .to_string()
    }

    /// What was kept, or nothing when it cannot be read: the Sky is then planned again.
    pub(crate) fn from_text(text: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(text).ok()?;
        if value.get("v")?.as_u64()? != 1 {
            return None;
        }
        let number = |value: &Value| {
            let number = value.as_f64()? as f32;
            number.is_finite().then_some(number)
        };
        let site = |value: &Value| {
            Some(Site {
                path: value.get(0)?.as_str()?.to_owned(),
                at: [number(value.get(1)?)?, number(value.get(2)?)?],
                reach: number(value.get(3)?)?,
            })
        };
        let size = value.get("size")?;
        let size = [number(size.get(0)?)?, number(size.get(1)?)?];
        if size
            .iter()
            .any(|side| !(CELL * 20.0..=FULL[0] * 2.0).contains(side))
        {
            return None;
        }
        let tops = value.get("tops")?.as_array()?;
        let tops: Vec<Site> = tops.iter().map(site).collect::<Option<_>>()?;
        let leaves = value.get("leaves")?.as_array()?;
        let leaves = leaves
            .iter()
            .map(|leaf| {
                let top = usize::try_from(leaf.get(0)?.as_u64()?).ok()?;
                (top < tops.len()).then_some(())?;
                Some((top, site(leaf.get(1)?)?))
            })
            .collect::<Option<_>>()?;
        Some(Self { size, tops, leaves })
    }
}

/// A place beside the one with the most room: the two share what was one's.
fn beside(sites: &mut [Site], path: &str, size: Point2) -> Site {
    let closest = |site: &Site| {
        let same = site
            .path
            .bytes()
            .zip(path.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        same as f32 * 40.0 + site.reach
    };
    let host = sites
        .iter_mut()
        .max_by(|a, b| closest(a).total_cmp(&closest(b)));
    let Some(host) = host else {
        return Site {
            path: path.to_owned(),
            at: [size[0] * 0.5, size[1] * 0.5],
            reach: size[1] * 0.3,
        };
    };
    host.reach *= 0.78;
    let angle = Dice::of(path).roll() * std::f32::consts::TAU;
    let away = host.reach * 1.1;
    // Toward the middle when the other side is out of the Sky.
    let place = |angle: f32| {
        [
            host.at[0] + angle.cos() * away,
            host.at[1] + angle.sin() * away,
        ]
    };
    let from_middle = |at: Point2| {
        let (x, y) = (at[0] / size[0] * 2.0 - 1.0, at[1] / size[1] * 2.0 - 1.0);
        x * x + y * y
    };
    let (here, there) = (place(angle), place(angle + std::f32::consts::PI));
    Site {
        path: path.to_owned(),
        at: if from_middle(here) <= from_middle(there) {
            here
        } else {
            there
        },
        reach: host.reach * 0.8,
    }
}

// ------------------------------------------------------------------ the regions

/// A region with its light, its name and its place.
#[derive(Debug, Clone)]
pub(crate) struct Region {
    pub(crate) path: String,
    pub(crate) name: String,
    /// The part of its code with Stars, or `None` when it has no code that is measured.
    pub(crate) charted: Option<f32>,
    pub(crate) symbols: f32,
    pub(crate) label: Point2,
    /// Left, top, right and bottom.
    pub(crate) bounds: [f32; 4],
    /// The region it is inside of, for the ones that are.
    pub(crate) top: usize,
    folders: Vec<String>,
    cells: Vec<u32>,
}

/// How much of the dust and the light there is at `reach` of the way from the middle to the edge
/// of the Sky: all of it inside, less and less around the edge, and none a little past it.
fn share(reach: f32) -> f32 {
    let part = ((reach - THINS) / (GONE - THINS)).clamp(0.0, 1.0);
    1.0 - part * part * (3.0 - 2.0 * part)
}

/// Where the Sky begins to thin out, and where nothing of it is left: its edge is at 1.
const THINS: f32 = 0.74;
const GONE: f32 = 1.17;
/// The room around the Sky for what goes past its edge, as a part of its size.
pub(crate) const AROUND: f32 = 0.09;

/// The Sky of a project without its notes.
#[derive(Debug, Default)]
pub(crate) struct Land {
    pub(crate) size: Point2,
    pub(crate) plan: Plan,
    pub(crate) tops: Vec<Region>,
    pub(crate) leaves: Vec<Region>,
    columns: usize,
    owner: Vec<i16>,
    /// How much of the dust and the light each cell has.
    thick: Vec<f32>,
    /// Past the edge, where the dust of the region beside it still goes: the place, the region
    /// inside and how much of it there is.
    past: Vec<(Point2, usize, f32)>,
    /// The points of the borders between regions and inside them, and how strong each is. They
    /// fade before the edge, which has no line of its own.
    pub(crate) borders: [Vec<(Point2, f32)>; 2],
    /// The edge itself, which is not drawn: a Sky of one region has no other border.
    edge: Vec<Point2>,
}

impl Land {
    pub(crate) fn new(groups: &[Group], plan: Plan) -> Self {
        let size = plan.size;
        let columns = (size[0] / CELL).ceil() as usize;
        let rows = (size[1] / CELL).ceil() as usize;
        let noise = Noise::new(hash("the sky of ikore"));
        let mut owner = vec![-1_i16; columns * rows];
        let mut cells: Vec<Vec<u32>> = vec![Vec::new(); plan.leaves.len()];
        let mut inside: Vec<Vec<usize>> = vec![Vec::new(); plan.tops.len()];
        for (index, (top, _)) in plan.leaves.iter().enumerate() {
            inside[*top].push(index);
        }
        let near = |site: &Site, at: Point2, sway: f32| {
            let (dx, dy) = (at[0] - site.at[0], at[1] - site.at[1]);
            let room = site.reach * site.reach;
            dx * dx + dy * dy - room + sway * room
        };
        // How far a place is from the middle, where 1 is the edge.
        let reach = |at: Point2| {
            let x = at[0] / size[0] * 2.0 - 1.0;
            let y = at[1] / size[1] * 2.0 - 1.0;
            ((x * x + y * y) / (0.9 + noise.at(at[0] * 0.0011, at[1] * 0.0011) * 0.13)).sqrt()
        };
        // The dust ends in wisps, not in a circle.
        let thickness = |at: Point2, reach: f32| {
            share(reach + noise.at(at[0] * 0.0042 + 57.0, at[1] * 0.0042 + 13.0) * 0.13)
        };
        let leaf_at = |at: Point2| {
            let sway = noise.at(at[0] * 0.0019 + 31.0, at[1] * 0.0019 + 7.0) * 0.5;
            let top = (0..plan.tops.len())
                .filter(|top| !inside[*top].is_empty())
                .min_by(|a, b| {
                    near(&plan.tops[*a], at, sway).total_cmp(&near(&plan.tops[*b], at, sway))
                })?;
            let sway = noise.at(at[0] * 0.004 + 3.0, at[1] * 0.004 + 41.0) * 0.55;
            inside[top].iter().copied().min_by(|a, b| {
                near(&plan.leaves[*a].1, at, sway).total_cmp(&near(&plan.leaves[*b].1, at, sway))
            })
        };
        let mut thick = vec![0.0_f32; columns * rows];
        for row in 0..rows {
            for column in 0..columns {
                let at = [(column as f32 + 0.5) * CELL, (row as f32 + 0.5) * CELL];
                let reach = reach(at);
                if reach > 1.0 {
                    continue;
                }
                if let Some(leaf) = leaf_at(at) {
                    let cell = row * columns + column;
                    owner[cell] = leaf as i16;
                    thick[cell] = thickness(at, reach);
                    cells[leaf].push(cell as u32);
                }
            }
        }
        // Past the edge, and past the room of the regions, only as fine as dust needs.
        let mut past = Vec::new();
        let (wide, high) = (size[0] * AROUND, size[1] * AROUND);
        let mut y = -high + PAST * 0.5;
        while y < size[1] + high {
            let mut x = -wide + PAST * 0.5;
            while x < size[0] + wide {
                let at = [x, y];
                let reach = reach(at);
                let outside = x < 0.0 || y < 0.0 || x >= size[0] || y >= size[1];
                if reach > 1.0 || outside {
                    let left = thickness(at, reach);
                    if left > 0.02
                        && let Some(leaf) = leaf_at(at)
                    {
                        past.push((at, leaf, left));
                    }
                }
                x += PAST;
            }
            y += PAST;
        }
        // A region the borders of its neighbours covered still has its corner of the Sky.
        for leaf in 0..cells.len() {
            if !cells[leaf].is_empty() {
                continue;
            }
            let at = plan.leaves[leaf].1.at;
            let far = |cell: usize| {
                let x = (cell % columns) as f32 * CELL + CELL * 0.5 - at[0];
                let y = (cell / columns) as f32 * CELL + CELL * 0.5 - at[1];
                x * x + y * y
            };
            let mut free: Vec<usize> = (0..owner.len())
                .filter(|cell| owner[*cell] >= 0 && cells[owner[*cell] as usize].len() > 60)
                .collect();
            free.sort_by(|a, b| far(*a).total_cmp(&far(*b)));
            for cell in free.into_iter().take(40) {
                let before = owner[cell] as usize;
                cells[before].retain(|known| *known as usize != cell);
                owner[cell] = leaf as i16;
                cells[leaf].push(cell as u32);
            }
        }

        let place = |cells: &mut dyn Iterator<Item = u32>, site: &Site| -> (Point2, [f32; 4]) {
            let mut sum = [0.0_f64; 2];
            let mut count = 0.0_f64;
            let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
            for cell in cells {
                let x = (cell as usize % columns) as f32 * CELL;
                let y = (cell as usize / columns) as f32 * CELL;
                sum[0] += f64::from(x + CELL * 0.5);
                sum[1] += f64::from(y + CELL * 0.5);
                count += 1.0;
                bounds = [
                    bounds[0].min(x),
                    bounds[1].min(y),
                    bounds[2].max(x + CELL),
                    bounds[3].max(y + CELL),
                ];
            }
            if count == 0.0 {
                let [x, y] = site.at;
                return ([x, y], [x - CELL, y - CELL, x + CELL, y + CELL]);
            }
            ([(sum[0] / count) as f32, (sum[1] / count) as f32], bounds)
        };
        let part = |symbols: f32, charted: f32| (symbols > 0.0).then(|| charted / symbols);
        let mut tops = Vec::with_capacity(groups.len());
        let mut leaves = Vec::with_capacity(plan.leaves.len());
        for (top, group) in groups.iter().enumerate() {
            let own = &inside[top];
            let (label, bounds) = place(
                &mut own.iter().flat_map(|leaf| cells[*leaf].iter().copied()),
                &plan.tops[top],
            );
            let symbols: f32 = group.leaves.iter().map(|leaf| leaf.symbols).sum();
            let charted: f32 = group.leaves.iter().map(|leaf| leaf.charted).sum();
            tops.push(Region {
                path: shown_path(&group.path),
                name: group.name.clone(),
                charted: part(symbols, charted),
                symbols,
                label,
                bounds,
                top,
                folders: Vec::new(),
                cells: Vec::new(),
            });
            for (leaf, index) in group.leaves.iter().zip(own) {
                let own = std::mem::take(&mut cells[*index]);
                let (label, bounds) = place(&mut own.iter().copied(), &plan.leaves[*index].1);
                leaves.push(Region {
                    path: shown_path(&leaf.path),
                    name: leaf.name.replace('_', " "),
                    charted: part(leaf.symbols, leaf.charted),
                    symbols: leaf.symbols,
                    label,
                    bounds,
                    top,
                    folders: leaf.folders.clone(),
                    cells: own,
                });
            }
        }

        let mut borders: [Vec<(Point2, f32)>; 2] = Default::default();
        let mut edge = Vec::new();
        let mut meet = |a: i16, b: i16, at: Point2| {
            if a == b {
                return;
            }
            if a < 0 || b < 0 {
                edge.push(at);
                return;
            }
            let same = plan.leaves[a as usize].0 == plan.leaves[b as usize].0;
            let strength = ((1.0 - reach(at)) / 0.2).clamp(0.0, 1.0);
            // In steps: the renderer pays by colour.
            borders[usize::from(same)].push((at, (strength * 6.0).round() / 6.0));
        };
        for row in 0..rows {
            for column in 0..columns {
                let here = owner[row * columns + column];
                let (x, y) = (column as f32 * CELL, row as f32 * CELL);
                if column + 1 < columns {
                    let next = owner[row * columns + column + 1];
                    meet(here, next, [x + CELL, y + CELL * 0.5]);
                }
                if row + 1 < rows {
                    let under = owner[(row + 1) * columns + column];
                    meet(here, under, [x + CELL * 0.5, y + CELL]);
                }
            }
        }
        Self {
            size,
            plan,
            tops,
            leaves,
            columns,
            owner,
            thick,
            past,
            borders,
            edge,
        }
    }

    /// Whether these folders have as much light as the ones it was made with.
    pub(crate) fn same_light(&self, groups: &[Group]) -> bool {
        let of = |leaf: &Leaf| (leaf.symbols > 0.0).then(|| leaf.charted / leaf.symbols);
        let leaves: Vec<&Leaf> = groups.iter().flat_map(|group| &group.leaves).collect();
        leaves.len() == self.leaves.len()
            && leaves
                .iter()
                .zip(&self.leaves)
                .all(|(leaf, region)| of(leaf) == region.charted && leaf.folders == region.folders)
    }

    /// The region a folder or a file is in: the most precise one that has it.
    pub(crate) fn leaf_of(&self, path: &str) -> Option<usize> {
        let holds = |folder: &str| {
            folder.is_empty()
                || path == folder
                || path
                    .strip_prefix(folder)
                    .is_some_and(|rest| rest.starts_with('/'))
        };
        self.leaves
            .iter()
            .enumerate()
            .flat_map(|(index, leaf)| leaf.folders.iter().map(move |folder| (index, folder)))
            .filter(|(_, folder)| holds(folder))
            .max_by_key(|(index, folder)| (folder.len(), std::cmp::Reverse(*index)))
            .map(|(index, _)| index)
    }

    fn owner_at(&self, at: Point2) -> Option<usize> {
        if at[0] < 0.0 || at[1] < 0.0 || at[0] >= self.size[0] || at[1] >= self.size[1] {
            return None;
        }
        let cell = (at[1] / CELL) as usize * self.columns + (at[0] / CELL) as usize;
        usize::try_from(*self.owner.get(cell)?).ok()
    }

    /// The large region a place is in.
    pub(crate) fn top_at(&self, at: Point2) -> Option<usize> {
        self.owner_at(at).map(|leaf| self.leaves[leaf].top)
    }

    /// The place of a note in its region. It only depends on the note and on the region: the
    /// first of its own points that falls inside.
    pub(crate) fn place_in(&self, leaf: usize, note: &str) -> Point2 {
        let region = &self.leaves[leaf];
        let [left, top, right, bottom] = region.bounds;
        let mut dice = Dice::of(note);
        for _ in 0..400 {
            let at = [
                left + dice.roll() * (right - left),
                top + dice.roll() * (bottom - top),
            ];
            if self.owner_at(at) == Some(leaf) {
                return at;
            }
        }
        region.label
    }

    /// The place of a decision or of a word of the glossary: by the border of its region, since
    /// it is about more than one.
    pub(crate) fn place_by_the_border(&self, leaf: usize, note: &str) -> Point2 {
        let borders = &self.borders[0];
        let count = if borders.is_empty() {
            self.edge.len()
        } else {
            borders.len()
        };
        let mut dice = Dice::of(note);
        let from = self.leaves[leaf].label;
        let far = |at: &Point2| (at[0] - from[0]).hypot(at[1] - from[1]);
        let mut best: Option<Point2> = None;
        for _ in 0..18 {
            let place = dice.below(count);
            let known = borders.get(place).map(|(at, _)| at);
            let Some(at) = known.or_else(|| self.edge.get(place)) else {
                break;
            };
            if best.is_none_or(|known| far(at) < far(&known)) {
                best = Some(*at);
            }
        }
        let [x, y] = best.unwrap_or(from);
        [x + dice.lean() * 50.0, y + dice.lean() * 50.0]
    }
}

/// The folder without the marks that only the layout reads.
fn shown_path(path: &str) -> String {
    match path {
        "*" | "/*" => "smaller folders".into(),
        "." | "/." | "" => "the project folder".into(),
        path => path
            .strip_suffix("/.")
            .or_else(|| path.strip_suffix("/*"))
            .unwrap_or(path)
            .to_owned(),
    }
}

// ------------------------------------------------------------------ the light

/// What of the Sky never moves, painted once: the light of the regions, and their borders.
#[derive(Clone)]
pub(crate) struct Pictures {
    pub(crate) light: Arc<RenderImage>,
    pub(crate) borders: Arc<RenderImage>,
}

/// Pixels of a picture for each unit of the Sky.
pub(crate) const DETAIL: f32 = if cfg!(test) { 0.05 } else { 0.5 };

const GLOW: [f32; 3] = [118.0, 146.0, 214.0];
const SPECK: [f32; 3] = [200.0, 214.0, 245.0];
const BORDER: [f32; 3] = [142.0, 163.0, 208.0];

/// A picture in memory. Its colour is written even where nothing shows: the renderer blends
/// neighbours, and a black one would leave a dark edge.
struct Sheet {
    width: usize,
    height: usize,
    pixels: Vec<[f32; 4]>,
}

impl Sheet {
    fn new(width: usize, height: usize, color: [f32; 3]) -> Self {
        let [r, g, b] = color;
        Self {
            width,
            height,
            pixels: vec![[r, g, b, 0.0]; width * height],
        }
    }

    fn over(&mut self, x: usize, y: usize, color: [f32; 3], alpha: f32) {
        if x >= self.width || y >= self.height || alpha <= 0.0 {
            return;
        }
        let pixel = &mut self.pixels[y * self.width + x];
        let under = pixel[3] * (1.0 - alpha);
        let whole = alpha + under;
        for (channel, new) in pixel.iter_mut().zip(color) {
            *channel = (new * alpha + *channel * under) / whole;
        }
        pixel[3] = whole;
    }

    /// A small square with soft edges, wherever it falls between the pixels.
    fn dot(&mut self, x: f32, y: f32, side: f32, color: [f32; 3], alpha: f32) {
        let (left, top) = (x - side * 0.5, y - side * 0.5);
        let covered = |pixel: usize, from: f32| {
            let pixel = pixel as f32;
            ((pixel + 1.0).min(from + side) - pixel.max(from)).clamp(0.0, 1.0)
        };
        for row in top.max(0.0) as usize..=(top + side).max(0.0) as usize {
            for column in left.max(0.0) as usize..=(left + side).max(0.0) as usize {
                let part = covered(column, left) * covered(row, top);
                self.over(column, row, color, alpha * part);
            }
        }
    }

    fn picture(self) -> Arc<RenderImage> {
        let mut dice = Dice::new(11);
        let mut bytes = Vec::with_capacity(self.pixels.len() * 4);
        for [r, g, b, a] in &self.pixels {
            // A little noise hides the steps of a light this faint.
            let alpha = if *a > 0.0 {
                a * 255.0 + dice.lean()
            } else {
                0.0
            };
            bytes.extend([
                *b as u8,
                *g as u8,
                *r as u8,
                alpha.round().clamp(0.0, 255.0) as u8,
            ]);
        }
        picture(self.width, self.height, bytes)
    }
}

/// Bytes in the order the renderer reads: blue, green, red and alpha.
fn picture(width: usize, height: usize, bytes: Vec<u8>) -> Arc<RenderImage> {
    let buffer = image::RgbaImage::from_raw(width as u32, height as u32, bytes)
        .unwrap_or_else(|| image::RgbaImage::new(1, 1));
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

impl Pictures {
    pub(crate) fn new(land: &Land, detail: f32) -> Self {
        let width = ((land.size[0] * detail).ceil() as usize).max(1);
        let height = ((land.size[1] * detail).ceil() as usize).max(1);
        let middle = |cell: u32| {
            [
                (cell as usize % land.columns) as f32 * CELL,
                (cell as usize / land.columns) as f32 * CELL,
            ]
        };

        // The light goes a little past the edge, so its picture is larger than the Sky.
        let [wide, high] = land.size.map(|side| side * AROUND * detail);
        let mut light = Sheet::new(
            width + (wide * 2.0).ceil() as usize,
            height + (high * 2.0).ceil() as usize,
            GLOW,
        );
        let mut past: Vec<Vec<(Point2, f32)>> = vec![Vec::new(); land.leaves.len()];
        for (at, leaf, left) in &land.past {
            past[*leaf].push((*at, *left));
        }
        // A cell past the edge stands for as many as it covers.
        let several = (PAST / CELL).powi(2);
        let glow = |light: &mut Sheet, [x, y]: Point2, reach: f32, strength: f32| {
            let (x, y) = (x * detail + wide, y * detail + high);
            let reach = reach * detail;
            for row in (y - reach).max(0.0) as usize..=(y + reach).max(0.0) as usize {
                for column in (x - reach).max(0.0) as usize..=(x + reach).max(0.0) as usize {
                    let away = (column as f32 + 0.5 - x).hypot(row as f32 + 0.5 - y) / reach;
                    if away < 1.0 {
                        light.over(column, row, GLOW, strength * (1.0 - away));
                    }
                }
            }
        };
        let lit = |leaf: &Region| 0.03 + 0.15 * leaf.charted.unwrap_or(0.0);
        // As many as in the prototype, whatever the detail of the picture.
        let specks = |leaf: &Region, cells: f32| {
            let charted = leaf.charted.unwrap_or(0.0);
            (cells * (0.1 + 1.1 * charted) * (detail / 0.5).powi(2)) as usize
        };
        let speck = |dice: &mut Dice, leaf: &Region, from: Point2, side: f32| {
            let charted = leaf.charted.unwrap_or(0.0);
            let x = (from[0] + dice.roll() * side) * detail + wide;
            let y = (from[1] + dice.roll() * side) * detail + high;
            let alpha = 0.06 + dice.roll() * dice.roll() * 0.6 * (0.3 + charted);
            let size = if dice.roll() < 0.93 { 0.9 } else { 1.6 };
            ([x, y], size, alpha)
        };
        // Towards the edge they are fewer, and the ones that are left are fainter.
        let fainter = |left: f32| 0.45 + 0.55 * left;
        let mut dice = Dice::new(hash("light"));
        // What is only about the edge has dice of its own: the middle never changes with it.
        let mut thin = Dice::new(hash("edge"));
        let within = land.leaves.iter().filter(|leaf| !leaf.cells.is_empty());
        for leaf in within.clone() {
            for _ in 0..(leaf.cells.len() / 240).max(1) {
                let cell = leaf.cells[dice.below(leaf.cells.len())];
                let [x, y] = middle(cell);
                let reach = 70.0 + dice.roll() * 120.0;
                let strength = lit(leaf) * land.thick[cell as usize];
                glow(
                    &mut light,
                    [x + CELL * 0.5, y + CELL * 0.5],
                    reach,
                    strength,
                );
            }
        }
        for (leaf, past) in land.leaves.iter().zip(&past) {
            for _ in 0..(past.len() as f32 * several / 240.0) as usize {
                let (at, left) = past[thin.below(past.len())];
                glow(&mut light, at, 70.0 + thin.roll() * 120.0, lit(leaf) * left);
            }
        }
        for leaf in within {
            for _ in 0..specks(leaf, leaf.cells.len() as f32) {
                let cell = leaf.cells[dice.below(leaf.cells.len())];
                let left = land.thick[cell as usize];
                let ([x, y], size, alpha) = speck(&mut dice, leaf, middle(cell), CELL);
                if left >= 1.0 || thin.roll() < left {
                    light.dot(x, y, size, SPECK, alpha * fainter(left));
                }
            }
        }
        for (leaf, past) in land.leaves.iter().zip(&past) {
            for _ in 0..specks(leaf, past.len() as f32 * several) {
                let ([x, y], left) = past[thin.below(past.len())];
                let from = [x - PAST * 0.5, y - PAST * 0.5];
                if thin.roll() < left {
                    let ([x, y], size, alpha) = speck(&mut thin, leaf, from, PAST);
                    light.dot(x, y, size, SPECK, alpha * fainter(left));
                }
            }
        }

        let mut borders = Sheet::new(width, height, BORDER);
        for (kind, side, alpha) in [(1, 0.95, 0.2), (0, 1.4, 0.62)] {
            for ([x, y], strength) in &land.borders[kind] {
                borders.dot(x * detail, y * detail, side, BORDER, alpha * strength);
            }
        }
        Self {
            light: light.picture(),
            borders: borders.picture(),
        }
    }
}

/// What is behind every Sky: a night a little lighter in the middle, and stars that hardly move.
#[derive(Clone)]
pub(crate) struct Backdrop {
    pub(crate) night: Arc<RenderImage>,
    pub(crate) far: Arc<RenderImage>,
}

/// The side of the tile of far stars, on the screen.
pub(crate) const FAR_TILE: f32 = 512.0;

impl Backdrop {
    pub(crate) fn new() -> Self {
        let (width, height) = if cfg!(test) { (16, 10) } else { (720, 450) };
        let mut dice = Dice::new(5);
        let mut night = Vec::with_capacity(width * height * 4);
        for row in 0..height {
            for column in 0..width {
                // The radius of the prototype: from the middle, a little above, to the corners.
                let x = (column as f32 + 0.5) / width as f32 - 0.5;
                let y = ((row as f32 + 0.5) / height as f32 - 0.42) * height as f32 / width as f32;
                let part = (x.hypot(y) / 0.8).min(1.0);
                for (inner, outer) in [(26.0, 9.0), (13.0, 3.0), (8.0, 2.0)] {
                    let value: f32 = inner + (outer - inner) * part + dice.lean();
                    night.push(value.round().clamp(0.0, 255.0) as u8);
                }
                night.push(255);
            }
        }
        let side = if cfg!(test) { 32 } else { 1024 };
        let scale = side as f32 / FAR_TILE;
        let mut far = Sheet::new(side, side, [212.0, 224.0, 255.0]);
        let mut dice = Dice::new(7);
        for _ in 0..170 {
            let alpha = 0.07 + dice.roll() * dice.roll() * 0.5;
            let color = if dice.roll() < 0.15 {
                [255.0, 233.0, 201.0]
            } else {
                [212.0, 224.0, 255.0]
            };
            let size = if dice.roll() < 0.9 { 0.8 } else { 1.4 };
            let (x, y) = (dice.roll() * side as f32, dice.roll() * side as f32);
            far.dot(x, y, size * scale, color, alpha);
        }
        Self {
            night: picture(width, height, night),
            far: far.picture(),
        }
    }
}

#[cfg(test)]
#[path = "land_tests.rs"]
mod tests;
