use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

pub fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("create fixture directory");
    for entry in fs::read_dir(from).expect("read fixture directory") {
        let entry = entry.expect("read fixture entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copy fixture file");
        }
    }
}

/// Seed the canonical records for published fixture Stars. All Stars in these
/// test notes sit directly under one H2.
pub fn seed_records(checkout: &Path, markdown: &str) {
    let markdown = markdown.replace("\r\n", "\n");
    let constellation_id = markdown
        .lines()
        .find_map(|line| line.strip_prefix("id: "))
        .expect("published Constellation ID");
    let records = checkout.join("observatory/.sky/stars");
    fs::create_dir_all(&records).expect("create metadata directory");
    let mut heading = "";
    let mut lines = markdown.lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(title) = line.strip_prefix("## ") {
            heading = title;
        } else if let Some(header) = line.strip_prefix("> [!star] ") {
            let id = header.split_whitespace().next().expect("published Star ID");
            let mut callout = line.to_owned();
            while lines.peek().is_some_and(|next| next.starts_with('>')) {
                callout.push('\n');
                callout.push_str(lines.next().expect("peeked callout line"));
            }
            let base = hash(format!("{callout}\0{constellation_id}\0{heading}").as_bytes());
            fs::write(
                records.join(format!("{id}.md")),
                format!("live {id} {constellation_id} {base} agent pulse_initial pulse_initial\n"),
            )
            .expect("write published metadata");
        }
    }
}

pub fn seed_checkout(checkout: &Path) -> PathBuf {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    copy_tree(&fixtures.join("observatory"), &checkout.join("observatory"));
    copy_tree(&fixtures.join("code"), checkout);
    for name in ["order.md", "decisions.md"] {
        let path = checkout.join("observatory/billing").join(name);
        seed_records(
            checkout,
            &fs::read_to_string(path).expect("read published fixture"),
        );
    }
    checkout.join("observatory/billing/order.md")
}
