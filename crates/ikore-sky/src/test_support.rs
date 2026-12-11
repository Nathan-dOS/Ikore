use std::fs;
use std::path::{Path, PathBuf};

pub(crate) struct AtomicWriteBlock {
    path: PathBuf,
    original_permissions: fs::Permissions,
}

impl AtomicWriteBlock {
    pub(crate) fn new(target: &Path) -> Self {
        // POSIX permits replacement of a read-only file in a writable directory.
        let blocked = if cfg!(unix) {
            target
                .parent()
                .expect("the test target has a parent directory")
        } else {
            target
        };
        let original_permissions = fs::metadata(blocked).unwrap().permissions();
        let mut readonly = original_permissions.clone();
        readonly.set_readonly(true);
        fs::set_permissions(blocked, readonly).unwrap();
        Self {
            path: blocked.to_path_buf(),
            original_permissions,
        }
    }
}

impl Drop for AtomicWriteBlock {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.path, self.original_permissions.clone());
    }
}
