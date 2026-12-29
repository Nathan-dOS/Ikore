//! The rows of the explorer: the `Highlighted` box on top (`R45`) and the tree of every root,
//! flat, so a project of 12,000 files draws only the rows in view.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use ikore_core::workspace_reading::{AgentTouch, Change, ProjectEntry};

use super::{ExtraRoot, FileKey, Group, Root, WorkspaceV4};
use crate::file_tree::FolderState;

/// Up to this many files the folders of a project start open, as in the tree of the panel.
const EXPAND_ALL: usize = crate::file_tree::EXPAND_ALL_MAX_FILES;
/// Files of `Your most used`.
pub(crate) const MOST_USED: usize = 6;
/// Entries of a group of `Highlighted` before the rest is left out.
const GROUP_ROWS: usize = 8;

/// The letters of a name without case.
fn lowercase(name: &str) -> impl Iterator<Item = char> {
    name.chars().flat_map(char::to_lowercase)
}

/// The children of each folder of one root, folders first, names compared without case.
#[derive(Debug, Default)]
pub(crate) struct Index {
    children: HashMap<String, Vec<Child>>,
    pub(crate) files: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Child {
    name: String,
    path: String,
    folder: bool,
    ignored: bool,
}

impl Index {
    /// An index of files and of folders listed without their content.
    pub(crate) fn new<'e>(entries: impl Iterator<Item = (&'e str, bool, bool)>) -> Self {
        let mut index = Self::default();
        let mut folders: HashSet<&str> = HashSet::new();
        for (path, folder, ignored) in entries {
            // Each folder above is added once, the first time a path goes through it.
            let mut start = 0;
            for (at, _) in path.match_indices('/') {
                let here = &path[..at];
                if folders.insert(here) {
                    index.add(
                        path[..start].trim_end_matches('/'),
                        &path[start..at],
                        here,
                        true,
                        false,
                    );
                }
                start = at + 1;
            }
            let name = &path[start..];
            if name.is_empty() {
                continue;
            }
            if folder {
                folders.insert(path);
            } else {
                index.files += 1;
            }
            index.add(
                path[..start].trim_end_matches('/'),
                name,
                path,
                folder,
                ignored,
            );
        }
        for list in index.children.values_mut() {
            // Without case, and without making a copy of each name for each comparison.
            list.sort_by(|a, b| {
                b.folder
                    .cmp(&a.folder)
                    .then_with(|| lowercase(&a.name).cmp(lowercase(&b.name)))
                    .then_with(|| a.name.cmp(&b.name))
            });
            list.dedup_by(|a, b| a.path == b.path);
        }
        index
    }

    fn add(&mut self, above: &str, name: &str, path: &str, folder: bool, ignored: bool) {
        let child = Child {
            name: name.to_owned(),
            path: path.to_owned(),
            folder,
            ignored,
        };
        match self.children.get_mut(above) {
            Some(list) => list.push(child),
            None => {
                self.children.insert(above.to_owned(), vec![child]);
            }
        }
    }

    fn children(&self, folder: &str) -> &[Child] {
        self.children.get(folder).map_or(&[], Vec::as_slice)
    }
}

/// A row of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Row {
    /// A root: the project, a Nebula or a Wiki.
    Head {
        root: Root,
        title: String,
        open: bool,
    },
    /// A group of a root read by its profile: decisions, product, the pages of a `_Sidebar`.
    Section {
        root: Root,
        id: String,
        title: String,
        detail: String,
        depth: usize,
        open: bool,
    },
    Folder {
        root: Root,
        path: String,
        name: String,
        depth: usize,
        open: bool,
        ignored: bool,
    },
    File {
        key: FileKey,
        name: String,
        depth: usize,
        ignored: bool,
        /// A file that exists only on the branch in view.
        dim: bool,
    },
}

impl Row {
    pub(crate) fn key(&self) -> Option<&FileKey> {
        match self {
            Self::File { key, .. } => Some(key),
            _ => None,
        }
    }
}

/// What the explorer is built from.
pub(crate) struct Shape<'s> {
    pub(crate) title: &'s str,
    pub(crate) entries: &'s [ProjectEntry],
    /// Content of ignored folders that were opened.
    pub(crate) opened_folders: &'s HashMap<String, Vec<ProjectEntry>>,
    /// Files that exist only on the branch in view.
    pub(crate) only_there: &'s BTreeSet<String>,
    pub(crate) roots: &'s [ExtraRoot],
    pub(crate) folders: &'s FolderState,
    pub(crate) open_roots: &'s HashSet<(Root, String)>,
    pub(crate) closed_roots: &'s HashSet<Root>,
    pub(crate) nebula_folders: bool,
}

/// Whether a project folder is open: by default when the project is small, as the developer
/// flipped it.
pub(crate) fn expanded(folders: &FolderState, path: &str, files: usize) -> bool {
    (files <= EXPAND_ALL) != folders.toggled.contains(path)
}

pub(crate) fn project_index(shape: &Shape<'_>) -> Index {
    let extra = shape
        .opened_folders
        .values()
        .flatten()
        .map(|entry| (entry.path.as_str(), entry.folder, true));
    Index::new(
        shape
            .entries
            .iter()
            .map(|entry| (entry.path.as_str(), entry.folder, entry.ignored))
            .chain(extra)
            .chain(
                shape
                    .only_there
                    .iter()
                    .map(|path| (path.as_str(), false, false)),
            ),
    )
}

pub(crate) fn rows(shape: &Shape<'_>, index: &Index) -> Vec<Row> {
    let mut rows = Vec::new();
    let open = !shape.closed_roots.contains(&Root::Project);
    rows.push(Row::Head {
        root: Root::Project,
        title: shape.title.to_owned(),
        open,
    });
    if open {
        push_project(&mut rows, shape, index, "", 1, false);
    }
    for extra in shape.roots {
        let open = !shape.closed_roots.contains(&extra.root);
        rows.push(Row::Head {
            root: extra.root,
            title: extra.title.clone(),
            open,
        });
        if !open {
            continue;
        }
        match extra.root {
            Root::Nebula if !shape.nebula_folders => push_profile(&mut rows, extra, shape),
            Root::Wiki => push_wiki(&mut rows, extra, shape),
            _ => {
                let index = Index::new(extra.files.iter().map(|p| (p.as_str(), false, false)));
                push_extra(&mut rows, shape, extra.root, &index, "", 1);
            }
        }
    }
    rows
}

fn push_project(
    rows: &mut Vec<Row>,
    shape: &Shape<'_>,
    index: &Index,
    folder: &str,
    depth: usize,
    ignored_above: bool,
) {
    for child in index.children(folder) {
        let ignored = ignored_above || child.ignored;
        if child.folder {
            let open = if child.ignored {
                shape.folders.toggled.contains(&child.path)
            } else {
                expanded(shape.folders, &child.path, index.files)
            };
            rows.push(Row::Folder {
                root: Root::Project,
                path: child.path.clone(),
                name: child.name.clone(),
                depth,
                open,
                ignored,
            });
            if open {
                push_project(rows, shape, index, &child.path, depth + 1, ignored);
            }
        } else {
            rows.push(Row::File {
                key: FileKey::project(child.path.clone()),
                name: child.name.clone(),
                depth,
                ignored,
                dim: shape.only_there.contains(&child.path),
            });
        }
    }
}

fn push_extra(
    rows: &mut Vec<Row>,
    shape: &Shape<'_>,
    root: Root,
    index: &Index,
    folder: &str,
    depth: usize,
) {
    for child in index.children(folder) {
        if child.folder {
            let open = shape.open_roots.contains(&(root, child.path.clone()));
            rows.push(Row::Folder {
                root,
                path: child.path.clone(),
                name: child.name.clone(),
                depth,
                open,
                ignored: false,
            });
            if open {
                push_extra(rows, shape, root, index, &child.path, depth + 1);
            }
        } else {
            rows.push(file_row(root, &child.path, &child.name, depth));
        }
    }
}

fn file_row(root: Root, path: &str, name: &str, depth: usize) -> Row {
    Row::File {
        key: FileKey {
            root,
            path: path.to_owned(),
        },
        name: name.to_owned(),
        depth,
        ignored: false,
        dim: false,
    }
}

/// A decision told by its number and its words: `ADR-044-sky-in-repo` is `044`, `Sky in repo`.
pub(crate) fn decision_words(name: &str) -> Option<(&str, String)> {
    let rest = name.strip_prefix("ADR-").or(name.strip_prefix("adr-"))?;
    let (number, words) = rest.split_once('-')?;
    if number.is_empty() || !number.bytes().all(|letter| letter.is_ascii_digit()) {
        return None;
    }
    let words = words.replace(['-', '_'], " ");
    let mut letters = words.trim().chars();
    let first = letters.next()?;
    Some((
        number,
        first.to_uppercase().chain(letters).collect::<String>(),
    ))
}

/// A group of a profile: its id, its name, its note and what belongs to it.
type ProfileGroup<'a> = (&'a str, &'a str, &'a str, &'a dyn Fn(&str) -> bool);

/// A Nebula read by its profile: the decisions in order, then product and engineering.
fn push_profile(rows: &mut Vec<Row>, extra: &ExtraRoot, shape: &Shape<'_>) {
    let groups: [ProfileGroup<'_>; 3] = [
        ("decisions", "Decisions", "by number", &|path| {
            path.contains("/ADRs/") || path.contains("/adr/")
        }),
        ("product", "Product", "", &|path| {
            path.contains("01-Produto") || path.to_lowercase().contains("product")
        }),
        ("engineering", "Engineering", "", &|path| {
            path.contains("03-Engenharia") || path.to_lowercase().contains("engineering")
        }),
    ];
    let mut listed: HashSet<&str> = HashSet::new();
    for (id, title, detail, matches) in groups {
        let mut files: Vec<&str> = extra
            .files
            .iter()
            .map(String::as_str)
            .filter(|path| !listed.contains(path) && matches(path))
            .collect();
        if files.is_empty() {
            continue;
        }
        files.sort_by_key(|path| path.rsplit('/').next().unwrap_or(path).to_lowercase());
        listed.extend(files.iter().copied());
        push_section(rows, shape, extra.root, id, title, detail, &files);
    }
    let rest: Vec<&str> = extra
        .files
        .iter()
        .map(String::as_str)
        .filter(|path| !listed.contains(path))
        .collect();
    if !rest.is_empty() {
        push_section(
            rows,
            shape,
            extra.root,
            "other",
            "Other documents",
            "",
            &rest,
        );
    }
}

fn push_section(
    rows: &mut Vec<Row>,
    shape: &Shape<'_>,
    root: Root,
    id: &str,
    title: &str,
    detail: &str,
    files: &[&str],
) {
    let open = shape.open_roots.contains(&(root, format!("#{id}")));
    rows.push(Row::Section {
        root,
        id: id.to_owned(),
        title: title.to_owned(),
        detail: if detail.is_empty() {
            files.len().to_string()
        } else {
            format!("{} · {detail}", files.len())
        },
        depth: 1,
        open,
    });
    if open {
        for path in files {
            let name = path
                .rsplit('/')
                .next()
                .unwrap_or(path)
                .trim_end_matches(".md");
            rows.push(file_row(root, path, name, 2));
        }
    }
}

/// A Wiki by its `_Sidebar`: the pages it names, in its order and groups; the rest after.
fn push_wiki(rows: &mut Vec<Row>, extra: &ExtraRoot, shape: &Shape<'_>) {
    // Without the text of `_Sidebar` here, the pages come in the order the backend read it.
    let mut listed = HashSet::new();
    for path in &extra.files {
        let name = path.trim_end_matches(".md");
        if name.starts_with('_') {
            continue;
        }
        listed.insert(path.as_str());
        rows.push(file_row(extra.root, path, &name.replace('-', " "), 1));
    }
    let special: Vec<&String> = extra
        .files
        .iter()
        .filter(|path| path.starts_with('_'))
        .collect();
    for path in special {
        rows.push(Row::File {
            key: FileKey {
                root: extra.root,
                path: path.clone(),
            },
            name: path.trim_end_matches(".md").to_owned(),
            depth: 1,
            ignored: true,
            dim: false,
        });
    }
    let _ = (listed, shape);
}

/// A row of the `Highlighted` box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Mark {
    /// The group title, with its count and, for the changes, `view together`.
    Group {
        group: Group,
        count: usize,
        open: bool,
    },
    File {
        group: Group,
        key: FileKey,
        /// The words under the name: the agent and what it does, or the folder.
        who: Option<String>,
        what: String,
        /// The age at the right.
        age: String,
        /// A dot in the colour of the agent.
        dot: bool,
    },
    Empty {
        words: &'static str,
    },
}

/// What the agents are doing, as the box needs it.
pub(crate) struct Activity<'a> {
    /// Path, agent, words.
    pub(crate) now: Vec<(String, String, String)>,
    pub(crate) touches: &'a [AgentTouch],
    pub(crate) changes: &'a BTreeMap<String, Change>,
    pub(crate) attention: &'a [(String, u32, u32, u32)],
    pub(crate) visits: &'a HashMap<String, Vec<i64>>,
    pub(crate) differs: Vec<String>,
    pub(crate) branch: Option<&'a str>,
}

/// How much a file matters to the developer: each visit, weighed by how recent it is.
pub(crate) fn frecency(visits: &[i64], now: i64) -> u64 {
    const DAY: i64 = 86_400_000;
    visits
        .iter()
        .map(|at| match (now - at) / DAY {
            i64::MIN..=4 => 100,
            5..=14 => 70,
            15..=31 => 50,
            32..=90 => 30,
            _ => 10,
        })
        .sum()
}

/// `now`, `3 min`, `2 h`, `4 d`.
pub(crate) fn age_words(at: i64, now: i64) -> String {
    let seconds = (now - at).max(0) / 1000;
    match seconds {
        0..50 => "now".into(),
        50..3_570 => format!("{} min", (seconds + 30) / 60),
        3_570..84_600 => format!("{} h", (seconds + 1_800) / 3_600),
        _ => format!("{} d", (seconds + 43_200) / 86_400),
    }
}

fn group(marks: &mut Vec<Mark>, group: Group, count: usize, closed: &HashSet<Group>) -> bool {
    let open = !closed.contains(&group);
    marks.push(Mark::Group { group, count, open });
    open
}

pub(crate) fn highlighted(activity: &Activity<'_>, closed: &HashSet<Group>, now: i64) -> Vec<Mark> {
    let mut marks = Vec::new();
    if closed.contains(&Group::Highlighted) {
        return marks;
    }
    let file =
        |group: Group, path: &str, who: Option<&str>, what: String, age: String, dot: bool| {
            Mark::File {
                group,
                key: if group == Group::Differs {
                    FileKey::project(path)
                } else {
                    key_of(path)
                },
                who: who.map(str::to_owned),
                what,
                age,
                dot,
            }
        };
    let folder_of = |path: &str| {
        let key = key_of(path);
        let folder = key.folder();
        if folder.is_empty() {
            "project root".to_owned()
        } else {
            folder.to_owned()
        }
    };
    if let Some(branch) = activity.branch {
        if group(&mut marks, Group::Differs, activity.differs.len(), closed) {
            for path in activity.differs.iter().take(GROUP_ROWS) {
                marks.push(file(
                    Group::Differs,
                    path,
                    None,
                    folder_of(path),
                    String::new(),
                    false,
                ));
            }
        }
        let _ = branch;
    }
    if group(&mut marks, Group::Now, activity.now.len(), closed) {
        for (path, who, what) in activity.now.iter().take(GROUP_ROWS) {
            marks.push(file(
                Group::Now,
                path,
                Some(who),
                what.clone(),
                String::new(),
                true,
            ));
        }
        if activity.now.is_empty() {
            marks.push(Mark::Empty {
                words: "No agent is in a file now",
            });
        }
    }
    let mut used: Vec<(u64, i64, &String)> = activity
        .visits
        .iter()
        .map(|(path, visits)| {
            (
                frecency(visits, now),
                visits.iter().copied().max().unwrap_or(0),
                path,
            )
        })
        .collect();
    used.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(b.2)));
    used.truncate(MOST_USED);
    if group(&mut marks, Group::MostUsed, used.len(), closed) {
        for (_, last, path) in &used {
            marks.push(file(
                Group::MostUsed,
                path,
                None,
                folder_of(path),
                age_words(*last, now),
                false,
            ));
        }
        if used.is_empty() {
            marks.push(Mark::Empty {
                words: "Files you open show here",
            });
        }
    }
    let mut by_agent: Vec<&AgentTouch> = Vec::new();
    for touch in activity.touches {
        if !by_agent.iter().any(|seen| seen.agent == touch.agent) {
            by_agent.push(touch);
        }
    }
    if !by_agent.is_empty() && group(&mut marks, Group::ByAgent, by_agent.len(), closed) {
        for touch in by_agent.iter().take(GROUP_ROWS) {
            marks.push(file(
                Group::ByAgent,
                &touch.path,
                Some(&touch.agent),
                "wrote it".into(),
                age_words(touch.at_ms, now),
                true,
            ));
        }
    }
    let changed: Vec<(&String, &Change)> = activity
        .changes
        .iter()
        .filter(|(_, change)| **change != Change::Deleted)
        .collect();
    if !changed.is_empty() && group(&mut marks, Group::Changed, changed.len(), closed) {
        for (path, change) in changed.iter().take(GROUP_ROWS) {
            let what = match change {
                Change::Added => "added",
                Change::Untracked => "not in Git",
                _ => "changed",
            };
            marks.push(file(
                Group::Changed,
                path,
                None,
                format!("{what} · {}", folder_of(path)),
                String::new(),
                false,
            ));
        }
    }
    if !activity.attention.is_empty()
        && group(
            &mut marks,
            Group::Attention,
            activity.attention.len(),
            closed,
        )
    {
        for (path, stale, aside, planned) in activity.attention.iter().take(GROUP_ROWS) {
            let mut words = Vec::new();
            if *stale > 0 {
                words.push(format!("{stale} stale"));
            }
            if *aside > 0 {
                words.push(format!("{aside} set aside"));
            }
            if *planned > 0 {
                words.push(format!("{planned} planned"));
            }
            marks.push(file(
                Group::Attention,
                path,
                None,
                words.join(" · "),
                String::new(),
                false,
            ));
        }
    }
    marks
}

/// A visit key back to its file (`nebula:…`, `wiki:…`).
pub(crate) fn key_of(id: &str) -> FileKey {
    if let Some(path) = id.strip_prefix("nebula:") {
        FileKey {
            root: Root::Nebula,
            path: path.to_owned(),
        }
    } else if let Some(path) = id.strip_prefix("wiki:") {
        FileKey {
            root: Root::Wiki,
            path: path.to_owned(),
        }
    } else {
        FileKey::project(id)
    }
}

impl WorkspaceV4 {
    /// Builds the rows of the tree again, when what they are made of changed.
    pub(crate) fn rebuild_rows(&mut self, title: &str, folders: &FolderState) {
        let only_there: BTreeSet<String> = self
            .branch_files
            .as_ref()
            .filter(|_| self.view_branch.is_some())
            .map(|branch| {
                branch
                    .differs
                    .iter()
                    .filter(|(_, change)| **change == Change::Added)
                    .map(|(path, _)| path.clone())
                    .collect()
            })
            .unwrap_or_default();
        let shape = Shape {
            title,
            entries: &self.listing.entries,
            opened_folders: &self.folders,
            only_there: &only_there,
            roots: &self.listing.roots,
            folders,
            open_roots: &self.open_roots,
            closed_roots: &self.closed_roots,
            nebula_folders: self.nebula_folders,
        };
        // The index changes with the files, not with a folder opened or closed.
        let lazy: Vec<(&String, usize)> = {
            let mut lazy: Vec<_> = self
                .folders
                .iter()
                .map(|(path, entries)| (path, entries.len()))
                .collect();
            lazy.sort_unstable();
            lazy
        };
        let made_of = (
            std::sync::Arc::as_ptr(&self.listing.entries) as *const u8 as usize,
            lazy,
            &only_there,
        );
        let index = self.memo.get("index", made_of, || project_index(&shape));
        self.rows = Rc::new(rows(&shape, &index));
        self.project_files = index.files;
        self.rows_stale = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str) -> ProjectEntry {
        ProjectEntry {
            path: path.into(),
            folder: false,
            ignored: false,
        }
    }

    fn names(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                Row::Head { title, .. } => format!("[{title}]"),
                Row::Section { title, .. } => format!("({title})"),
                Row::Folder { name, depth, .. } => format!("{}{name}/", "  ".repeat(*depth)),
                Row::File { name, depth, .. } => format!("{}{name}", "  ".repeat(*depth)),
            })
            .collect()
    }

    fn shape<'s>(
        entries: &'s [ProjectEntry],
        folders: &'s FolderState,
        roots: &'s [ExtraRoot],
        empty: &'s HashMap<String, Vec<ProjectEntry>>,
        only: &'s BTreeSet<String>,
        open: &'s HashSet<(Root, String)>,
        closed: &'s HashSet<Root>,
    ) -> Shape<'s> {
        Shape {
            title: "ikore",
            entries,
            opened_folders: empty,
            only_there: only,
            roots,
            folders,
            open_roots: open,
            closed_roots: closed,
            nebula_folders: false,
        }
    }

    #[test]
    fn folders_come_first_and_ignored_ones_stay_closed() {
        let mut entries = vec![entry("b.md"), entry("src/a.rs"), entry("Cargo.toml")];
        entries.push(ProjectEntry {
            path: "target".into(),
            folder: true,
            ignored: true,
        });
        let folders = FolderState::default();
        let empty = HashMap::new();
        let only = BTreeSet::new();
        let open = HashSet::new();
        let closed = HashSet::new();
        let shape = shape(&entries, &folders, &[], &empty, &only, &open, &closed);
        let index = project_index(&shape);
        assert_eq!(
            names(&rows(&shape, &index)),
            [
                "[ikore]",
                "  src/",
                "    a.rs",
                "  target/",
                "  b.md",
                "  Cargo.toml"
            ]
        );
    }

    #[test]
    fn a_large_project_starts_closed_and_a_nebula_reads_by_its_profile() {
        let entries: Vec<ProjectEntry> = (0..=EXPAND_ALL)
            .map(|at| entry(&format!("bench/{at}.json")))
            .collect();
        let roots = [ExtraRoot {
            root: Root::Nebula,
            title: "cerebro".into(),
            files: vec![
                "02-Arquitetura/ADRs/ADR-044-x.md".into(),
                "02-Arquitetura/ADRs/ADR-013-y.md".into(),
                "notes.md".into(),
            ],
        }];
        let folders = FolderState::default();
        let empty = HashMap::new();
        let only = BTreeSet::new();
        let open = HashSet::from([(Root::Nebula, "#decisions".to_owned())]);
        let closed = HashSet::new();
        let shape = shape(&entries, &folders, &roots, &empty, &only, &open, &closed);
        let index = project_index(&shape);
        assert_eq!(
            names(&rows(&shape, &index)),
            [
                "[ikore]",
                "  bench/",
                "[cerebro]",
                "(Decisions)",
                "    ADR-013-y",
                "    ADR-044-x",
                "(Other documents)"
            ]
        );
    }

    #[test]
    fn a_decision_is_told_by_its_number_and_its_words() {
        let told = |name| decision_words(name).map(|(number, words)| format!("{number} {words}"));
        assert_eq!(
            told("ADR-044-sky-stars-and-host_search").as_deref(),
            Some("044 Sky stars and host search")
        );
        assert_eq!(told("adr-7-\u{e1}rvore").as_deref(), Some("7 \u{c1}rvore"));
        for name in ["ADR-044", "ADR-044-", "ADR-x-y", "README"] {
            assert_eq!(told(name), None, "{name}");
        }
    }

    #[test]
    fn what_was_opened_often_and_lately_comes_first() {
        const DAY: i64 = 86_400_000;
        let now = 100 * DAY;
        assert!(frecency(&[now], now) > frecency(&[now - 40 * DAY, now - 41 * DAY], now));
        assert_eq!(age_words(now - 20_000, now), "now");
        assert_eq!(age_words(now - 3 * 60_000, now), "3 min");
        assert_eq!(age_words(now - 2 * DAY, now), "2 d");
    }
}
