#![allow(
    clippy::unwrap_used,
    reason = "A fixture that cannot be written fails the test at once"
)]

use std::process::Command;

use ikore_sky::observatory::{
    ConstellationId, StarId, compute_star_base, render_star_metadata_file,
};

use super::*;
use crate::app_core::AppPaths;
use crate::persistence_service::CreateProjectRequest;

const ORDER: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A";
const TESTS: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0C";
const REFUND: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0E";
const TOTAL: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B";
const COVER: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0D";
const RETURN: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0F";
const TOTAL_TEXT: &str = "Shipping is added to the subtotal when calculating an order total.";

struct Project {
    _data: tempfile::TempDir,
    workspace: tempfile::TempDir,
    core: std::sync::Arc<AppCore>,
    id: String,
}

fn git(root: &Path, args: &[&str]) {
    let done = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "user.name=Ada",
            "-c",
            "user.email=ada@example.invalid",
            "-c",
            "core.autocrlf=false",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        done.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&done.stderr)
    );
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A note with one Star, and what the app keeps beside it.
fn note(
    root: &Path,
    path: &str,
    (id, kind, title): (&str, &str, &str),
    (star, star_kind, text): (&str, &str, &str),
    rest: &str,
    author: StarAuthor,
) {
    let callout = format!("> [!star] {star} · {star_kind}\n> {text}\n{rest}");
    let (section, sections) = match kind {
        "test-suite" => ("Tests", "## Scope\n\nWhat is covered.\n\n## Tests\n\n"),
        _ => ("Stars", "## Purpose\n\nWhat it is for.\n\n## Stars\n\n"),
    };
    write(
        root,
        &format!("observatory/{path}"),
        &format!(
            "---\ntype: {kind}\nid: {id}\ntitle: {title}\nregion: src/billing\n---\n{sections}{callout}\n"
        ),
    );
    let note = ConstellationId(id.to_owned());
    write(
        root,
        &format!("observatory/.sky/stars/{star}.md"),
        &render_star_metadata_file(&StarMetadataRecord::Live {
            star_id: StarId(star.to_owned()),
            base: compute_star_base(&callout, &note, section),
            constellation_id: note,
            author,
            origin_pulse: None,
            last_pulse: None,
        }),
    );
}

fn order(root: &Path, text: &str) {
    note(
        root,
        "billing/order.md",
        (ORDER, "component", "Order billing"),
        (TOTAL, "behavior", text),
        "> coordinates: `src/billing/order.rs` · symbol: `crate::billing::compute_order_total` · fp: `subtotal + shipping`\n> tested-by:: [[billing/order-tests]]",
        StarAuthor::Human,
    );
}

impl Project {
    fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        write(
            root,
            "src/billing/order.rs",
            "/// The total.\npub fn compute_order_total(subtotal: i64, shipping: i64) -> i64 {\n    subtotal + shipping\n}\n\npub fn discount() -> i64 {\n    0\n}\n",
        );
        write(root, "src/lib.rs", "pub fn start() {}\n");
        write(root, "observatory/sky.toml", "format_version = 1\n");
        order(root, TOTAL_TEXT);
        note(
            root,
            "billing/order-tests.md",
            (TESTS, "test-suite", "Order tests"),
            (
                COVER,
                "test",
                "The suite covers the order total at the exact boundary.",
            ),
            "> coordinates: pending",
            StarAuthor::Agent,
        );
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "docs: describe the billing"]);
        let core = AppCore::initialize(
            AppPaths::from_data_dir(data.path()),
            tokio::runtime::Handle::current(),
        )
        .unwrap();
        let id = core
            .persistence()
            .create_project(CreateProjectRequest {
                workspace_path: root.to_string_lossy().into_owned(),
                name: Some("shop".into()),
            })
            .unwrap()
            .project
            .id;
        Self {
            _data: data,
            workspace,
            core,
            id,
        }
    }

    fn root(&self) -> &Path {
        self.workspace.path()
    }

    fn index(&self) {
        sky_app(self.core.persistence().database_path())
            .ensure_project(&self.id, self.root())
            .unwrap();
    }

    fn survey(&self, branch: Option<&str>) -> SkySurvey {
        self.core.sky_survey(&self.id, branch).unwrap()
    }
}

fn find<'a>(survey: &'a SkySurvey, id: &str) -> &'a SurveyNote {
    survey.notes.iter().find(|note| note.id == id).unwrap()
}

#[tokio::test]
async fn a_survey_has_the_notes_the_lines_between_them_and_the_folders_of_the_code() {
    let project = Project::new();
    // Before the index there is nothing to draw, and nothing is built by looking.
    let before = project.survey(None);
    assert_eq!(before.source, SurveySource::Nothing);
    assert!(before.notes.is_empty() && before.coverage.is_none());

    project.index();
    let survey = project.survey(None);
    assert_eq!(survey.source, SurveySource::Index);
    assert_eq!(survey.branch.as_deref(), Some("main"));
    let order = find(&survey, ORDER);
    assert_eq!(
        (order.title.as_str(), order.kind.as_str()),
        ("Order billing", "component")
    );
    let star = &order.stars[0];
    assert_eq!(star.state, SkyStarState::Verified);
    assert_eq!(
        (star.path.as_deref(), star.line),
        (Some("src/billing/order.rs"), Some(3))
    );
    assert_eq!(find(&survey, TESTS).stars[0].state, SkyStarState::Pending);

    let place = |id: &str| survey.notes.iter().position(|note| note.id == id).unwrap() as u32;
    let line = SurveyLine {
        from: place(ORDER),
        to: place(TESTS),
        kind: "tested-by".into(),
    };
    assert_eq!(survey.lines, [line]);
    assert_eq!(star.lines, [("tested-by".to_owned(), place(TESTS))]);

    // One of the two symbols of the folder has a Star; the one of the crate root has none.
    let folders: Vec<_> = survey
        .folders
        .iter()
        .map(|folder| (folder.path.as_str(), folder.symbols, folder.charted))
        .collect();
    assert_eq!(folders, [("src", 1, 0), ("src/billing", 2, 1)]);
    assert!(survey.coverage.is_some_and(|part| part > 0.0 && part < 1.0));
}

#[tokio::test]
async fn the_sky_of_another_branch_is_read_from_git_without_going_there() {
    let project = Project::new();
    project.index();
    let root = project.root();
    git(root, &["checkout", "-qb", "feat/refunds"]);
    note(
        root,
        "billing/refund.md",
        (REFUND, "component", "Refund billing"),
        (
            RETURN,
            "behavior",
            "A refund never exceeds the order total.",
        ),
        "> coordinates: `src/billing/order.rs` · symbol: `crate::billing::discount` · fp: `pub fn discount`",
        StarAuthor::Agent,
    );
    fs::remove_file(root.join("observatory/billing/order-tests.md")).unwrap();
    fs::remove_file(root.join(format!("observatory/.sky/stars/{COVER}.md"))).unwrap();
    note(
        root,
        "billing/order.md",
        (ORDER, "component", "Order billing"),
        (TOTAL, "behavior", TOTAL_TEXT),
        "> coordinates: `src/billing/order.rs` · symbol: `crate::billing::compute_order_total` · fp: `subtotal + shipping`",
        StarAuthor::Human,
    );
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "docs: describe the refunds"]);
    git(root, &["checkout", "-q", "main"]);
    git(root, &["branch", "same"]);

    let there = project.survey(Some("feat/refunds"));
    assert_eq!(there.source, SurveySource::Git);
    assert_eq!(there.branch.as_deref(), Some("feat/refunds"));
    assert_eq!(there.gone, 1, "the note about the tests is not there");
    assert_eq!(find(&there, REFUND).change, NoteChange::New);
    // Nobody checked the new Star against the code of that branch.
    assert_eq!(
        find(&there, REFUND).stars[0].state,
        SkyStarState::Unverified
    );
    assert_eq!(find(&there, ORDER).change, NoteChange::Changed);
    assert_eq!(there.coverage, None, "and nobody measured it either");
    assert!(!there.folders.is_empty(), "the Sky keeps its shape");

    // What is the same on both branches keeps what the host found.
    let same = project.survey(Some("same"));
    assert_eq!(same.gone, 0);
    assert!(
        same.notes
            .iter()
            .all(|note| note.change == NoteChange::Same)
    );
    let star = &find(&same, ORDER).stars[0];
    assert_eq!((star.state, star.line), (SkyStarState::Verified, Some(3)));

    let missing = project.core.sky_survey(&project.id, Some("not-there"));
    assert_eq!(missing.unwrap_err().code, "branch_unreadable");
    let head = fs::read_to_string(root.join(".git/HEAD")).unwrap();
    assert_eq!(head.trim(), "ref: refs/heads/main");
    assert!(root.join("observatory/billing/order-tests.md").is_file());
}

#[tokio::test]
async fn a_project_in_a_list_says_how_charted_it_is_and_what_its_branches_changed() {
    let project = Project::new();
    let standing = |known: Option<&SkyStanding>, branches: &[&str]| {
        let branches: Vec<String> = branches.iter().map(|name| (*name).to_owned()).collect();
        project
            .core
            .sky_standing(&project.id, &branches, known)
            .unwrap()
    };
    assert_eq!(standing(None, &[]).coverage, None, "nobody measured it yet");

    project.index();
    let root = project.root();
    git(root, &["branch", "same"]);
    git(root, &["checkout", "-qb", "feat/refunds"]);
    order(root, "The total of an order has its shipping.");
    fs::remove_file(root.join("observatory/billing/order-tests.md")).unwrap();
    // What the app keeps beside a note is not a note, and neither is the code.
    fs::remove_file(root.join(format!("observatory/.sky/stars/{COVER}.md"))).unwrap();
    write(root, "src/lib.rs", "pub fn start() {}\npub fn stop() {}\n");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "docs: say it in other words"]);
    git(root, &["checkout", "-q", "main"]);

    let own = standing(None, &["feat/refunds", "same", "not-there", "-x"]);
    assert_eq!(own.coverage, project.survey(None).coverage);
    assert!(own.coverage.is_some());
    assert_eq!(
        own.branches,
        BTreeMap::from([("feat/refunds".to_owned(), 2), ("same".to_owned(), 0)]),
        "a branch Git does not know says nothing"
    );

    // The same generation is not read twice: what was known of it stays.
    let known = SkyStanding {
        coverage: Some(0.123),
        ..own
    };
    assert_eq!(standing(Some(&known), &[]).coverage, Some(0.123));

    // Just after a checkout nobody measured the new branch, whatever was known of the other.
    git(root, &["checkout", "-q", "-b", "fresh"]);
    assert_eq!(standing(Some(&known), &[]).coverage, None);
}

#[tokio::test]
async fn a_note_says_its_sections_its_literals_who_wrote_it_and_when() {
    let project = Project::new();
    let record = project
        .core
        .sky_note_record(&project.id, "billing/order.md", None)
        .unwrap();
    assert_eq!(record.sections, ["Purpose", "Stars"]);
    assert_eq!(record.fingerprints[TOTAL], "subtotal + shipping");
    assert_eq!(record.words[TOTAL], TOTAL_TEXT);
    assert!(record.by_hand.contains(TOTAL));
    assert_eq!(record.commits.len(), 1);
    assert_eq!(record.commits[0].author, "Ada");
    assert_eq!(record.commits[0].subject, "docs: describe the billing");
    for (note, branch) in [
        // Out of the notes, even inside the project.
        ("../src/lib.rs", None),
        ("..\\src\\lib.rs", None),
        // Nobody answers for a branch with what the checkout has.
        ("billing/order.md", Some("no-such-branch")),
    ] {
        let out = project.core.sky_note_record(&project.id, note, branch);
        assert_eq!(out.unwrap_err().code, "note_missing", "{note} {branch:?}");
    }
}

#[test]
fn a_name_of_git_never_leads_out_of_the_folder_it_is_copied_to() {
    for good in ["observatory/a.md", "observatory/.sky/stars/star_1.md"] {
        assert!(stays_inside(good), "{good}");
    }
    for bad in [
        "",
        "../a.md",
        "observatory/../../a.md",
        "observatory/..\\..\\a.md",
        "/a.md",
        "C:/a.md",
        "observatory/a.md:other",
    ] {
        assert!(!stays_inside(bad), "{bad}");
    }
}

#[tokio::test]
async fn a_branch_wins_over_a_tag_of_the_same_name_and_a_new_one_claims_nothing() {
    let project = Project::new();
    project.index();
    let root = project.root();
    git(root, &["tag", "release"]);
    git(root, &["checkout", "-q", "-b", "release"]);
    order(root, "The total of an order has its shipping.");
    git(root, &["commit", "-qam", "docs: say it in other words"]);
    git(root, &["checkout", "-q", "main"]);
    let there = project.survey(Some("release"));
    assert_eq!(find(&there, ORDER).change, NoteChange::Changed);

    // Just after a checkout, the index is still the one of the branch that was left.
    git(root, &["checkout", "-q", "-b", "fresh"]);
    let fresh = project.survey(None);
    assert_eq!(fresh.branch.as_deref(), Some("fresh"));
    assert_eq!((fresh.source, fresh.coverage), (SurveySource::Git, None));
    let total = &find(&fresh, ORDER).stars[0];
    assert_eq!((total.state, total.line), (SkyStarState::Unverified, None));
}

#[tokio::test]
async fn the_code_of_a_star_is_read_around_its_line_and_never_outside_the_project() {
    let project = Project::new();
    let code = |line, near| {
        project
            .core
            .sky_code(&project.id, "src/billing/order.rs", line, near)
            .unwrap()
            .unwrap()
    };
    let known = code(Some(3), None);
    assert_eq!((known.first, known.hit), (1, Some(3)));
    assert_eq!(known.lines[2], "    subtotal + shipping");
    // A stale Star has no line: the symbol says where to look, and nothing is marked as found.
    let near = code(None, Some("crate::billing::discount"));
    assert_eq!((near.first, near.hit), (4, None));
    assert_eq!(near.lines[2], "pub fn discount() -> i64 {");
    let outside = project
        .core
        .sky_code(&project.id, "../outside.rs", Some(1), None)
        .unwrap();
    assert_eq!(outside, None);
}

#[test]
fn the_words_of_a_star_end_where_its_fields_begin() {
    for field in [
        "coordinates: `src/a.rs` · fp: `a`",
        "also: `src/b.rs`",
        "tested-by:: [[billing/order-tests]]",
    ] {
        assert!(is_star_field(field), "{field}");
    }
    for words in [
        "Note: this is not a field.",
        "It calls `Order::total` once.",
        "The rule: never twice.",
    ] {
        assert!(!is_star_field(words), "{words}");
    }
}
