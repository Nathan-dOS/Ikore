//! Git lock contention. Adapted from stablyai/orca, revision 1c30348d6507d6ad1c51cc16c9ce1d94bf2919c1.
//! <https://github.com/stablyai/orca/blob/1c30348d6507d6ad1c51cc16c9ce1d94bf2919c1/LICENSE>
// MIT License
//
// Copyright (c) 2026 Lovecast Inc.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

use regex::Regex;
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, PoisonError},
    time::{Duration, SystemTime},
};
pub(crate) fn is_index_lock(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|s| s.eq_ignore_ascii_case("index.lock"))
        && path.iter().any(|s| s.eq_ignore_ascii_case(".git"))
}

pub(crate) fn directory(root: &Path) -> Option<PathBuf> {
    for ancestor in root.ancestors() {
        let git = ancestor.join(".git");
        if git.is_dir() {
            return Some(git);
        }
        if git.is_file() {
            let pointer = fs::read_to_string(git).ok()?;
            let value = pointer.trim().strip_prefix("gitdir: ")?;
            return Some(ancestor.join(value));
        }
    }
    None
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    pub path: PathBuf,
    pub message: String,
    pub lock: bool,
}
static ALERTS: LazyLock<Mutex<BTreeMap<PathBuf, Alert>>> = LazyLock::new(Mutex::default);
pub(crate) fn report(path: &Path, message: String, lock: bool) {
    ALERTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(
            path.into(),
            Alert {
                path: path.into(),
                message,
                lock,
            },
        );
}
pub fn first_alert() -> Option<Alert> {
    let mut alerts = ALERTS.lock().unwrap_or_else(PoisonError::into_inner);
    // Git operations clear themselves. Keep explicit lock confirmations.
    alerts.retain(|path, alert| alert.lock || path.try_exists().unwrap_or(true));
    alerts.values().next().cloned()
}
pub fn retry(path: &Path) -> bool {
    if !matches!(path.try_exists(), Ok(false)) {
        return false;
    }
    ALERTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(path);
    CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .forget(path);
    true
}
pub(super) fn alert(path: &Path) {
    report(
        path,
        format!(
            "Git is waiting for {}. Close any process using this repository. After removing a stale lock yourself, retry.",
            path.display()
        ),
        true,
    );
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity {
    mtime: SystemTime,
    inode: u64,
}
#[cfg(windows)]
fn inode(file: &fs::File) -> Option<u64> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns the handle and info is writable for this call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return None;
    }
    Some(u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow))
}
#[cfg(unix)]
fn inode(file: &fs::File) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    Some(file.metadata().ok()?.ino())
}
fn identity(path: &Path) -> Option<Identity> {
    let file = fs::File::open(path).ok()?;
    Some(Identity {
        mtime: file.metadata().ok()?.modified().ok()?,
        inode: inode(&file)?,
    })
}
#[derive(Default)]
struct Cache(VecDeque<(PathBuf, Identity)>);
impl Cache {
    fn forget(&mut self, path: &Path) {
        self.0.retain(|(p, _)| p != path);
    }
    fn seen(&self, path: &Path, id: Identity) -> bool {
        self.0.iter().any(|(p, value)| p == path && *value == id)
    }
    fn remember(&mut self, path: &Path, id: Identity) {
        self.forget(path);
        self.0.push_back((path.into(), id));
        if self.0.len() > 64 {
            self.0.pop_front();
        }
    }
}
static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Mutex::default);
pub async fn wait_for_status(git_dir: &Path) -> bool {
    let path = git_dir.join("index.lock");
    if retry(&path) {
        return true;
    }
    if identity(&path).is_some_and(|id| {
        CACHE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .seen(&path, id)
    }) {
        return false;
    }
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if retry(&path) {
            return true;
        }
    }
    if let Some(id) = identity(&path) {
        CACHE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remember(&path, id);
    }
    alert(&path);
    false
}
pub(super) fn backoff(stderr: &str, retries: usize) -> Option<Duration> {
    static CONTENTION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)Unable to create '[^'\n]*\.lock': File exists|could not lock config file [^\n]*: File exists").expect("valid contention expressions")
    });
    if !CONTENTION.is_match(stderr) {
        return None;
    }
    [50, 150, 400]
        .get(retries)
        .copied()
        .map(Duration::from_millis)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lock_messages() {
        assert!(backoff("fatal: UNABLE TO CREATE '.git/index.lock': FILE EXISTS", 0).is_some());
        assert!(backoff("could not lock config file config: File exists", 0).is_some());
        assert!(backoff("unable to create 'a.lock': permission denied", 0).is_none());
        assert!(backoff("unable to create 'a\nb.lock': File exists", 0).is_none());
    }
    #[test]
    fn ref_changed() {
        assert_eq!(
            backoff("cannot lock ref 'x': is at 123 but expected 456", 0),
            None
        );
    }
    #[test]
    fn write_backoff() {
        let msg = "Unable to create '.git/index.lock': File exists";
        assert_eq!(
            (0..5).filter_map(|i| backoff(msg, i)).collect::<Vec<_>>(),
            [50, 150, 400].map(Duration::from_millis)
        );
    }
    #[test]
    fn cache_identity() {
        let mut c = Cache::default();
        let path = Path::new("index.lock");
        let a = Identity {
            mtime: SystemTime::UNIX_EPOCH,
            inode: 1,
        };
        c.remember(path, a);
        assert!(c.seen(path, a));
        assert!(!c.seen(path, Identity { inode: 2, ..a }));
        assert!(!c.seen(
            path,
            Identity {
                mtime: a.mtime + Duration::from_secs(1),
                ..a
            }
        ));
    }
    #[test]
    fn cache_capacity() {
        let mut c = Cache::default();
        for inode in 0..65 {
            c.remember(
                Path::new(&inode.to_string()),
                Identity {
                    inode,
                    mtime: SystemTime::UNIX_EPOCH,
                },
            );
        }
        assert_eq!(c.0.len(), 64);
        assert_eq!(c.0.front().unwrap().1.inode, 1);
    }
    #[tokio::test(start_paused = true)]
    async fn status_budget() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("index.lock");
        fs::write(&path, "held").unwrap();
        let start = tokio::time::Instant::now();
        assert!(!wait_for_status(d.path()).await);
        assert_eq!(start.elapsed(), Duration::from_secs(1));
        assert!(!wait_for_status(d.path()).await);
        assert_eq!(start.elapsed(), Duration::from_secs(1));
        assert_eq!(fs::read(&path).unwrap(), b"held");
    }
    #[test]
    fn retry_after_removal() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("index.lock");
        fs::write(&path, "held").unwrap();
        alert(&path);
        assert!(!retry(&path));
        assert!(path.exists());
        let missing = d.path().join("already-gone");
        alert(&missing);
        assert!(retry(&missing));
    }
}
