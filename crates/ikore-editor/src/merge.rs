//! The draft of the developer joined with what an agent wrote meanwhile, line by line (`R49`).
//! When both changed the same lines there is no join: the draft stays kept.

use crate::diff::{Edit, line_edits, split_lines};

/// A change of the base: the lines `start..end` become `with`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    start: usize,
    end: usize,
    with: Vec<String>,
}

fn changes(base: &[&str], other: &[&str]) -> Vec<Change> {
    let mut out: Vec<Change> = Vec::new();
    let mut at = 0usize;
    let mut current: Option<Change> = None;
    for edit in line_edits(base, other) {
        match edit {
            Edit::Keep(left, _) => {
                if let Some(change) = current.take() {
                    out.push(change);
                }
                at = left + 1;
            }
            Edit::Delete(left) => {
                let change = current.get_or_insert(Change {
                    start: left,
                    end: left,
                    with: Vec::new(),
                });
                change.end = left + 1;
                at = left + 1;
            }
            Edit::Insert(right) => {
                let change = current.get_or_insert(Change {
                    start: at,
                    end: at,
                    with: Vec::new(),
                });
                change.with.push(other[right].to_owned());
            }
        }
    }
    out.extend(current);
    out
}

/// Two changes that touch the same lines of the base, or insert at the same place.
fn overlap(a: &Change, b: &Change) -> bool {
    a.start < b.end && b.start < a.end
        || a.start == b.start
        || (a.start == a.end && b.start < a.start && a.start < b.end)
        || (b.start == b.end && a.start < b.start && b.start < a.end)
}

/// `mine` and `theirs` both started from `base`.
pub fn merge3(base: &str, mine: &str, theirs: &str) -> Option<String> {
    if mine == base {
        return Some(theirs.to_owned());
    }
    if theirs == base || mine == theirs {
        return Some(mine.to_owned());
    }
    let base_lines = split_lines(base);
    let ours = changes(&base_lines, &split_lines(mine));
    let others = changes(&base_lines, &split_lines(theirs));
    for a in &ours {
        for b in &others {
            if overlap(a, b) && a != b {
                return None;
            }
        }
    }
    let mut all: Vec<&Change> = ours.iter().chain(others.iter()).collect();
    all.sort_by_key(|change| (change.start, change.end));
    all.dedup();
    let mut out: Vec<&str> = Vec::new();
    let mut at = 0usize;
    for change in all {
        out.extend_from_slice(&base_lines[at..change.start]);
        out.extend(change.with.iter().map(String::as_str));
        at = change.end.max(at);
    }
    out.extend_from_slice(&base_lines[at..]);
    // The line endings of the version on disk stay.
    let ending = if theirs.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut joined = out.join(ending);
    if mine.ends_with('\n') || theirs.ends_with('\n') {
        joined.push_str(ending);
    }
    Some(joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "one\ntwo\nthree\nfour\nfive\n";

    #[test]
    fn a_file_with_windows_line_endings_keeps_them_when_joined() {
        let base = "one\r\ntwo\r\nthree\r\n";
        let mine = "one!\r\ntwo\r\nthree\r\n";
        let theirs = "one\r\ntwo\r\nthree!\r\n";
        assert_eq!(
            merge3(base, mine, theirs).as_deref(),
            Some("one!\r\ntwo\r\nthree!\r\n")
        );
    }

    #[test]
    fn changes_in_different_places_join_both_ways() {
        let mine = "one\nTWO\nthree\nfour\nfive\n";
        let theirs = "one\ntwo\nthree\nfour\nfive\nsix\n";
        assert_eq!(
            merge3(BASE, mine, theirs).unwrap(),
            "one\nTWO\nthree\nfour\nfive\nsix\n"
        );
        assert_eq!(
            merge3(BASE, theirs, mine).unwrap(),
            "one\nTWO\nthree\nfour\nfive\nsix\n"
        );
    }

    #[test]
    fn the_same_lines_changed_twice_do_not_join() {
        let mine = "one\nMINE\nthree\nfour\nfive\n";
        let theirs = "one\nTHEIRS\nthree\nfour\nfive\n";
        assert_eq!(merge3(BASE, mine, theirs), None);
        let inserted = "one\ntwo\nx\nthree\nfour\nfive\n";
        let other = "one\ntwo\ny\nthree\nfour\nfive\n";
        assert_eq!(merge3(BASE, inserted, other), None);
    }

    #[test]
    fn one_side_alone_is_that_side() {
        let mine = "zero\none\ntwo\nthree\nfour\nfive\n";
        assert_eq!(merge3(BASE, BASE, mine).unwrap(), mine);
        assert_eq!(merge3(BASE, mine, BASE).unwrap(), mine);
    }
}
