use super::*;

fn write(root: &Path, path: &str, content: &str) {
    let full = root.join(path);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(full, content).unwrap();
}

#[test]
fn a_path_never_leaves_the_project_or_enters_git() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "src/a.rs", "x");
    assert!(inside(root.path(), "src/a.rs").is_ok());
    assert!(inside(root.path(), "src/new.rs").is_ok());
    for bad in [
        "",
        "../a",
        "src/../../a",
        "C:/a",
        "/etc/passwd",
        ".git/config",
        "a/.GIT/x",
    ] {
        assert!(inside(root.path(), bad).is_err(), "{bad}");
    }
}

#[test]
fn without_git_the_heavy_folders_stay_closed_and_open_on_request() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "src/a.rs", "x");
    write(root.path(), "node_modules/pkg/index.js", "x");
    let listing = list_project(None, root.path()).unwrap();
    let closed = listing
        .entries
        .iter()
        .find(|entry| entry.path == "node_modules")
        .unwrap();
    assert!(closed.folder && closed.ignored);
    assert!(listing.entries.iter().any(|entry| entry.path == "src/a.rs"));
    assert!(
        !listing
            .entries
            .iter()
            .any(|entry| entry.path.contains("index.js"))
    );
    let opened = list_folder(root.path(), "node_modules").unwrap();
    assert_eq!(opened[0].path, "node_modules/pkg");
    let file = read_project_file(root.path(), "src/a.rs").unwrap();
    assert_eq!((file.bytes.as_slice(), file.size), (b"x".as_slice(), 1));
    assert!(!file.truncated());
}

#[test]
fn a_note_that_breaks_the_format_or_the_language_says_where() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "observatory/sky.toml", "version = 1\n");
    let good = "---\ntype: component\nid: con_01JE0CZ3M8Q1R4T7V0X2Z5B8D1\ntitle: Canvas zoom\nregion: crates/ui\n---\n\n## Purpose\n\nThe canvas zoom moves the camera.\n\n## Stars\n";
    assert_eq!(
        check_note(root.path(), "observatory/components/zoom.md", good),
        vec![]
    );
    let bad = good.replace(
        "The canvas zoom moves the camera.",
        "O zoom do canvas move a câmera com cuidado.",
    );
    let problems = check_note(root.path(), "observatory/components/zoom.md", &bad);
    assert!(!problems.is_empty(), "Portuguese is refused");
    assert!(
        problems.iter().any(|problem| problem.line.is_some()),
        "{problems:?}"
    );
    let missing = good.replace("## Stars\n", "");
    assert!(!check_note(root.path(), "observatory/components/zoom.md", &missing).is_empty());
    assert_eq!(
        check_note(root.path(), "docs/a.md", "qualquer texto"),
        vec![]
    );
}

#[test]
fn a_database_is_read_without_touching_it() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("notes #1 50%.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
         CREATE TABLE \"odd \"\"name\" (id INTEGER, title TEXT, weight REAL, raw BLOB);
         INSERT INTO \"odd \"\"name\" VALUES (1,'ação',1.5,x'0001'),(2,NULL,NULL,NULL),(3,'c',2,NULL);
         CREATE VIEW seen AS SELECT * FROM \"odd \"\"name\";
         PRAGMA wal_checkpoint(TRUNCATE);",
    )
    .unwrap();
    drop(db);
    let names = |folder: &std::path::Path| {
        let mut names: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    let before = (names(folder.path()), std::fs::read(&path).unwrap());
    let read = read_database(folder.path(), "notes #1 50%.db", 2).unwrap();
    assert!(!read.pending);
    let tables = read.tables;
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0].name, "odd \"name");
    assert_eq!(tables[0].columns, ["id", "title", "weight", "raw"]);
    assert_eq!(tables[0].rows[0], ["1", "ação", "1.5", "2 bytes"]);
    assert_eq!(tables[0].rows[1], ["2", "", "", ""]);
    assert!(tables[0].more && tables[0].rows.len() == 2);
    assert_eq!(
        before,
        (names(folder.path()), std::fs::read(&path).unwrap())
    );
    std::fs::write(folder.path().join("notes #1 50%.db-wal"), "changes").unwrap();
    assert!(
        read_database(folder.path(), "notes #1 50%.db", 2)
            .unwrap()
            .pending
    );
    std::fs::write(folder.path().join("no.db"), "words").unwrap();
    assert!(read_database(folder.path(), "no.db", 2).is_err());
    assert!(read_database(folder.path(), "../out.db", 2).is_err());
}
