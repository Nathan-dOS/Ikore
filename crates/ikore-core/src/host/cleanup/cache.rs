//! Cache ownership is the direct child of `stage_candidates/cache`. A Cargo
//! fingerprint and the outputs it refers to are retired as one directory.
use super::{Error, Path, PathBuf, PersistenceService, checked, fs, invalid, io, params};
use rusqlite::Connection;
use std::collections::HashMap;

pub(super) fn cache_key(base: &Path, dir: &Path) -> Result<PathBuf, Error> {
    let parent = Path::new("stage_candidates/cache");
    let relative = dir
        .strip_prefix(base)
        .map_err(|_| invalid("Unknown cache root."))?;
    let name = relative
        .strip_prefix(parent)
        .ok()
        .and_then(|tail| tail.components().next())
        .ok_or_else(|| invalid("Missing cache name."))?;
    checked(base, relative)?;
    Ok(parent.join(name))
}

enum Entry {
    Cargo { path: PathBuf, key: String },
    Log(String),
}

fn measure(path: &Path) -> Result<u64, Error> {
    let mut size = 0u64;
    for next in walkdir::WalkDir::new(path).follow_links(false) {
        let entry = next.map_err(io::Error::other)?;
        let file = entry.path();
        if crate::git_tool::locks::is_index_lock(file) {
            return Err(invalid("Git lock in cache."));
        }
        let parent = file
            .parent()
            .ok_or_else(|| invalid("Missing cache parent."))?;
        checked(parent, Path::new(entry.file_name()))?;
        if entry.file_type().is_file() {
            size = size.saturating_add(entry.metadata().map_err(io::Error::other)?.len());
        }
    }
    Ok(size)
}

impl PersistenceService {
    pub(super) fn evict_cache(
        &self,
        db: &Connection,
        base: &Path,
        limit: u64,
    ) -> Result<(), Error> {
        let mut entries = Vec::new();
        let mut total = 0u64;
        // The raw process streams are disposable. Keep every event row,
        // transcript, summary and tool result, including their sequence numbers.
        let mut stmt = db.prepare(
            "SELECT r.id, CAST(strftime('%s',r.updated_at) AS INTEGER), r.status,
                sum(length(CAST(e.content AS BLOB)))
             FROM terminal_runs r JOIN terminal_events e ON r.id=e.run_id
             WHERE e.kind IN ('stdout','stderr') AND e.content<>''
             GROUP BY r.id",
        )?;
        let logs = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, u64>(3)?,
            ))
        })?;
        for log in logs {
            let (id, time, status, size) = log?;
            total = total.saturating_add(size);
            if matches!(status.as_str(), "completed" | "cancelled" | "failed") {
                entries.push((
                    time.unwrap_or(0).saturating_mul(1_000_000),
                    size,
                    Entry::Log(id),
                ));
            }
        }
        drop(stmt);
        let mut used = HashMap::<PathBuf, i64>::new();
        let mut stmt = db.prepare(
            "SELECT relative_path,last_used FROM host_owned_files WHERE category='cache'",
        )?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
            let (relative, time) = row?;
            // Also honor legacy per-file timestamps, without trusting their sizes.
            let parent = Path::new("stage_candidates/cache");
            if let Ok(tail) = Path::new(&relative).strip_prefix(parent)
                && let Some(part) = tail.components().next()
            {
                let value = used.entry(parent.join(part)).or_default();
                *value = (*value).max(time);
            }
        }
        drop(stmt);
        let parent = checked(base, Path::new("stage_candidates/cache"))?;
        if parent.try_exists()? {
            for dir in fs::read_dir(&parent)? {
                let dir = dir?;
                if !dir.file_type()?.is_dir() {
                    continue;
                }
                let path = dir.path();
                let Ok(key) = cache_key(base, &path) else {
                    continue;
                };
                let Ok(size) = measure(&path) else { continue };
                let time = used.get(&key).copied().unwrap_or_else(|| {
                    dir.metadata()
                        .ok()
                        .and_then(|m| m.modified().ok())
                        .map(|mtime| {
                            chrono::DateTime::<chrono::Utc>::from(mtime).timestamp_micros()
                        })
                        .unwrap_or(0)
                });
                total = total.saturating_add(size);
                entries.push((
                    time,
                    size,
                    Entry::Cargo {
                        path,
                        key: key.to_string_lossy().into_owned(),
                    },
                ));
            }
        }
        entries.sort_by_key(|(time, _, _)| *time);
        for (_, size, item) in entries {
            if total <= limit {
                break;
            }
            match item {
                Entry::Log(id)=>{
                    if db.execute("UPDATE terminal_events SET content='' WHERE run_id=?1
                        AND kind IN ('stdout','stderr') AND content<>''
                        AND EXISTS (SELECT 1 FROM terminal_runs WHERE id=?1 AND status IN ('completed','cancelled','failed'))",
                        [&id])?==0 { continue; }
                }
                Entry::Cargo{path,key}=>{
                    // Only the rename shares the lease lock. Subsequent builders
                    // see an empty destination even if deletion is interrupted.
                    let retired=parent.join(format!(".retired-{}",uuid::Uuid::new_v4()));
                    {
                        let state=self.host().cleanup.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        if state.leases.keys().any(|p|p.starts_with(&path)||path.starts_with(p))
                           || fs::rename(&path,&retired).is_err() {continue;}
                    }
                    if fs::remove_dir_all(&retired).is_err(){continue;}
                    let prefix=format!("{key}{}",std::path::MAIN_SEPARATOR);
                    db.execute("DELETE FROM host_owned_files WHERE category='cache'
                        AND (relative_path=?1 OR substr(relative_path,1,length(?2))=?2)",params![key,prefix])?;
                }
            }
            total = total.saturating_sub(size);
        }
        Ok(())
    }
}
