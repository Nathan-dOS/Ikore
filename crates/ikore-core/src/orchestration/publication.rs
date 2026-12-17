//! Host-only publication. No model tool writes and no implicit trust of a path.
use super::{
    ContentSha256, ExpectedFileContent, PublicationReplayDecision, RelativeSourcePath,
    publication_replay_decision,
};
use crate::persistence_service::PersistenceServiceError as Error;
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

const MAX_ARTIFACT_BYTES: u64 = 1024 * 1024;

fn forbidden(message: &str) -> Error {
    Error::Validation(message.to_owned())
}

fn reject_link(path: &Path) -> Result<(), Error> {
    let metadata = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(forbidden(
                "Publication does not allow junctions or reparse points.",
            ));
        }
    }
    if metadata.file_type().is_symlink() {
        return Err(forbidden("Publication does not allow symlinks."));
    }
    Ok(())
}

/// A path segment the host never publishes to: repository and tool state,
/// secrets and key files, and Windows device names.
fn is_protected_segment(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or("");
    matches!(
        lower.as_str(),
        ".git" | ".codex" | ".agents" | "node_modules" | "target" | "credentials" | "secrets"
    ) || lower.starts_with(".env")
        || matches!(stem, "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.as_bytes()[3].is_ascii_digit())
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.starts_with("id_rsa")
        || lower.starts_with("id_ed25519")
}

/// Whether publication would refuse `relative` for its name alone.
pub(crate) fn has_protected_name(relative: &str) -> bool {
    relative.split(['/', '\\']).any(is_protected_segment)
}

pub(crate) fn safe_target(
    root: &Path,
    relative: &str,
    create_parents: bool,
) -> Result<PathBuf, Error> {
    let relative = RelativeSourcePath::new(relative).map_err(|e| forbidden(&e.to_string()))?;
    // Check every existing ancestor of the root too (canonicalize alone follows junctions).
    for ancestor in root.ancestors() {
        if ancestor.exists() {
            reject_link(ancestor)?;
        }
    }
    let root = root.canonicalize()?;
    if !root.is_dir() {
        return Err(forbidden("Invalid workspace."));
    }
    let segments: Vec<_> = relative.as_str().split('/').collect();
    let mut target = root.clone();
    for (index, segment) in segments.iter().enumerate() {
        if is_protected_segment(segment) {
            return Err(forbidden("Protected publication target."));
        }
        target.push(segment);
        match fs::symlink_metadata(&target) {
            Ok(_) => {
                reject_link(&target)?;
                if !target.canonicalize()?.starts_with(&root) {
                    return Err(forbidden("Destino fora do workspace."));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if create_parents && index + 1 < segments.len() {
                    fs::create_dir(&target)?;
                    reject_link(&target)?;
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(target)
}

fn hash_file(path: &Path) -> Result<Option<ContentSha256>, Error> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if !file.metadata()?.is_file() || file.metadata()?.len() > MAX_ARTIFACT_BYTES {
        return Err(forbidden(
            "The target is not a text file within the 1 MiB limit.",
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_ARTIFACT_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_ARTIFACT_BYTES || bytes.contains(&0) {
        return Err(forbidden("The target is binary or over the limit."));
    }
    Ok(Some(ContentSha256::of(&bytes)))
}

pub(crate) fn observed_hash(root: &Path, relative: &str) -> Result<Option<ContentSha256>, Error> {
    hash_file(&safe_target(root, relative, false)?)
}

#[cfg(test)]
pub(crate) fn publish(
    root: &Path,
    relative: &str,
    expected: &ExpectedFileContent,
    content: &str,
) -> Result<(), Error> {
    publish_mediated(None, root, relative, expected, content)
}

pub(crate) fn publish_mediated(
    journal: Option<&crate::mediated_writes::Publisher<'_>>,
    root: &Path,
    relative: &str,
    expected: &ExpectedFileContent,
    content: &str,
) -> Result<(), Error> {
    // The project review policy is written by the developer only (ADR-032).
    if super::composition::review_policy::is_review_policy_path(relative) {
        return Err(forbidden(
            "REVIEW.md is the project's review policy; no pipeline stage may publish it.",
        ));
    }
    // Pipeline definitions are developer policy too (F28 3A), by any spelling of the path.
    if crate::pipeline_files::resolves_to_definition(root, relative) {
        return Err(forbidden(
            "Pipeline definitions are developer policy; no pipeline stage may publish them.",
        ));
    }
    if content.len() as u64 > MAX_ARTIFACT_BYTES || content.as_bytes().contains(&0) {
        return Err(forbidden("The artifact is binary or over the 1 MiB limit."));
    }
    let desired = ContentSha256::of(content.as_bytes());
    let target = safe_target(root, relative, false)?;
    match publication_replay_decision(expected, &desired, hash_file(&target)?.as_ref()) {
        PublicationReplayDecision::AcknowledgeAlreadyApplied => return Ok(()),
        PublicationReplayDecision::Conflict => {
            return Err(forbidden(
                "Publication conflict: the file changed outside this run; human content kept.",
            ));
        }
        PublicationReplayDecision::Apply => {}
    }
    // The outbox and the record share the host's existing IMMEDIATE
    // transaction. Check the exact input again after staging, on every retry.
    let before = crate::mediated_writes::current(root, relative)?;
    if before.as_deref().map(|s| ContentSha256::of(s.as_bytes()))
        != match expected {
            ExpectedFileContent::Absent => None,
            ExpectedFileContent::Present(h) => Some(h.clone()),
        }
    {
        return Err(forbidden("Conflict detected before the atomic replace."));
    }
    let write = || crate::mediated_writes::apply(root, relative, before.as_deref(), Some(content));
    match journal {
        Some(journal) => journal.record(relative, before.as_deref(), Some(content), write),
        None => write(),
    }
}
