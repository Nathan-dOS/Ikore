//! All replacements live beside their target. The call site supplies the
//! containment check, repeated even after a sharing violation.
use super::{Error, invalid};
use std::{
    fs,
    io::{self, Write},
    path::Path,
    time::Duration,
};

fn transient(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::PermissionDenied
        || matches!(err.raw_os_error(), Some(1 | 5 | 13 | 16 | 32 | 33 | 170))
}

fn retry<T>(
    path: &Path,
    delete: bool,
    mut wait: impl FnMut(Duration),
    mut attempt: impl FnMut() -> Result<T, Error>,
) -> Result<T, Error> {
    let (count, delay) = if delete { (8, 150) } else { (16, 50) };
    for index in 0..count {
        match attempt() {
            Err(Error::Io(err)) if transient(&err) => {
                if index + 1 == count {
                    return Err(invalid(format!(
                        "{} is open in another program. Close it and try again. ({err})",
                        path.display()
                    )));
                }
                wait(Duration::from_millis(delay));
            }
            other => return other,
        }
    }
    unreachable!()
}
#[cfg(windows)]
fn single_link(file: &fs::File) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut data = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the file owns this handle throughout the call and data is writable.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut data) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(data.nNumberOfLinks == 1)
}

#[cfg(test)]
thread_local! {
    pub(crate) static FAIL_NEXT_REPLACE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) fn replace(
    path: &Path,
    before: Option<&[u8]>,
    after: Option<&[u8]>,
    check: impl FnMut() -> Result<(), Error>,
) -> Result<(), Error> {
    #[cfg(test)]
    if FAIL_NEXT_REPLACE.replace(false) {
        return Err(io::Error::from_raw_os_error(112).into());
    }
    replace_with(path, before, after, check, std::thread::sleep)
}
fn replace_with(
    path: &Path,
    before: Option<&[u8]>,
    after: Option<&[u8]>,
    mut check: impl FnMut() -> Result<(), Error>,
    wait: impl FnMut(Duration),
) -> Result<(), Error> {
    if crate::git_tool::locks::is_index_lock(path) {
        return Err(invalid("Git owns its index lock."));
    }
    let parent = path.parent().ok_or_else(|| invalid("Missing parent"))?;
    let mut staged = if let Some(content) = after {
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(content)?;
        #[cfg(unix)]
        if before.is_some() {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(path)?.permissions().mode() & 0o777;
            temp.as_file()
                .set_permissions(fs::Permissions::from_mode(mode | 0o200))?;
        }
        temp.as_file().sync_all()?;
        Some(temp)
    } else {
        None
    };
    retry(path, after.is_none(), wait, || {
        check()?;
        let bytes = match fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        if bytes.as_deref() != before {
            return Err(invalid(format!(
                "{} changed. Read the file again.",
                path.display()
            )));
        }
        #[cfg(windows)]
        let restore = if bytes.is_some() && fs::metadata(path)?.permissions().readonly() {
            let file = fs::File::open(path)?;
            if !single_link(&file)? {
                return Err(invalid(format!(
                    "{} is a read-only hard link.",
                    path.display()
                )));
            }
            use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, SetFileAttributesW,
            };
            let metadata = file.metadata()?;
            let original = metadata.permissions();
            let attributes = metadata.file_attributes() & !FILE_ATTRIBUTE_READONLY;
            let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            drop(file);
            let flags = if attributes == 0 {
                FILE_ATTRIBUTE_NORMAL
            } else {
                attributes
            };
            // SAFETY: name is terminated, lives through this call and comes
            // from an already opened path, so contains no interior NUL.
            if unsafe { SetFileAttributesW(name.as_ptr(), flags) } == 0 {
                return Err(io::Error::last_os_error().into());
            }
            Some(original)
        } else {
            None
        };
        let result = if let Some(temp) = staged.take() {
            let saved = if before.is_none() {
                temp.persist_noclobber(path)
            } else {
                temp.persist(path)
            };
            match saved {
                Ok(_) => Ok(()),
                Err(err) => {
                    staged = Some(err.file);
                    Err(err.error)
                }
            }
        } else if before.is_some() {
            fs::remove_file(path)
        } else {
            Ok(())
        };
        #[cfg(windows)]
        if let Some(perm) = restore
            && result.is_err()
            && fs::read(path).ok().as_deref() == before
            && single_link(&fs::File::open(path)?)?
        {
            fs::set_permissions(path, perm)?;
        }
        Ok(result?)
    })?;
    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sharing_budget() {
        for code in [1, 13, 16, 32] {
            let mut total = Duration::ZERO;
            let result: Result<(), _> = retry(
                Path::new("login.rs"),
                false,
                |d| total += d,
                || Err(io::Error::from_raw_os_error(code).into()),
            );
            assert!(result.is_err());
            assert_eq!(total, Duration::from_millis(750));
        }
    }
    #[test]
    fn delete_budget() {
        let mut n = 0;
        let mut waits = vec![];
        let result: Result<(), _> = retry(
            Path::new("old.rs"),
            true,
            |d| waits.push(d),
            || {
                n += 1;
                Err(io::Error::from_raw_os_error(32).into())
            },
        );
        assert!(result.is_err());
        assert_eq!(n, 8);
        assert_eq!(waits, [Duration::from_millis(150); 7]);
    }
    #[test]
    fn retry_rechecks() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("login.rs");
        fs::write(&path, b"old").unwrap();
        let mut first = true;
        assert!(
            replace_with(
                &path,
                Some(b"old"),
                Some(b"after"),
                || {
                    if std::mem::take(&mut first) {
                        return Err(io::Error::from_raw_os_error(32).into());
                    }
                    Ok(())
                },
                |_| fs::write(&path, b"edited").unwrap()
            )
            .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), b"edited");
    }
    #[test]
    fn foreign_temp_survives() {
        let d = tempfile::tempdir().unwrap();
        let other = d.path().join(".tmp1234");
        fs::write(&other, b"other").unwrap();
        assert!(
            replace(&d.path().join("name"), None, Some(b"new"), || Err(invalid(
                "cancelled"
            )))
            .is_err()
        );
        assert_eq!(fs::read(&other).unwrap(), b"other");
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    }
    #[cfg(windows)]
    #[test]
    fn windows_handle_retry() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("login.rs");
        fs::write(&path, b"old").unwrap();
        let mut lock = Some(
            fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&path)
                .unwrap(),
        );
        replace_with(
            &path,
            Some(b"old"),
            Some(b"new"),
            || Ok(()),
            |_| {
                assert!(lock.take().is_some());
            },
        )
        .unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
    }
}
