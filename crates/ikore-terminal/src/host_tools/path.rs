//! Executable search paths, independent of the current project directory.
use std::{
    collections::HashSet,
    env,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const TTL: Duration = Duration::from_secs(30);
#[derive(Default)]
struct Cache {
    value: Option<(Instant, Vec<PathBuf>)>,
}
impl Cache {
    fn read(&mut self, now: Instant, load: impl FnOnce() -> Vec<PathBuf>) -> Vec<PathBuf> {
        if let Some((at, paths)) = &self.value
            && now.saturating_duration_since(*at) < TTL
        {
            return paths.clone();
        }
        let paths = load();
        self.value = Some((now, paths.clone()));
        paths
    }
    fn invalidate(&mut self) {
        self.value = None;
    }
}
static PATHS: OnceLock<Mutex<Cache>> = OnceLock::new();
fn cache() -> &'static Mutex<Cache> {
    PATHS.get_or_init(Mutex::default)
}
pub fn invalidate() {
    cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .invalidate();
}
pub fn search() -> Vec<PathBuf> {
    // Cache only the slow registry lookup. The environment can change in
    // between two launches and explicitly selected tools must keep priority.
    let registered = cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .read(Instant::now(), || {
            #[cfg(windows)]
            {
                windows::registered_path()
            }
            #[cfg(not(windows))]
            {
                Vec::new()
            }
        });
    merged_paths(&env::var_os("PATH").unwrap_or_default(), registered)
}
fn merged_paths(inherited: &std::ffi::OsStr, registered: Vec<PathBuf>) -> Vec<PathBuf> {
    unique(env::split_paths(inherited).chain(registered))
}
pub fn unique(paths: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    paths
        .into_iter()
        .filter(|p| p.is_absolute())
        .filter(|p| {
            let key = p.to_string_lossy().trim_end_matches(['\\', '/']).to_owned();
            seen.insert(if cfg!(windows) {
                key.to_ascii_lowercase()
            } else {
                key
            })
        })
        .collect()
}
#[cfg(any(windows, test))]
fn expand(raw: &str, get: impl Fn(&str) -> Option<String>) -> String {
    let mut value = String::new();
    let mut rest = raw;
    while let Some((prefix, after)) = rest.split_once('%') {
        value.push_str(prefix);
        let Some((name, tail)) = after.split_once('%') else {
            value.push('%');
            return value + after;
        };
        if let Some(var) = get(name) {
            value.push_str(&var);
        } else {
            value.push('%');
            value.push_str(name);
            value.push('%');
        }
        rest = tail;
    }
    value + rest
}
#[cfg(windows)]
mod windows {
    use super::{PathBuf, expand};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ,
        RRF_RT_REG_SZ, RegGetValueW,
    };
    const MACHINE: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";
    fn read(key: HKEY, sub: &str, name: &str) -> Option<String> {
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
        let sub = wide(sub);
        let name = wide(name);
        let mut data = vec![0u16; 32768];
        let mut size = (data.len() * 2) as u32;
        // SAFETY: predefined registry handles, terminated names and a writable
        // buffer whose supplied byte count matches its allocation.
        let result = unsafe {
            RegGetValueW(
                key,
                sub.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND,
                std::ptr::null_mut(),
                data.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if result != 0 {
            return None;
        }
        Some(
            String::from_utf16_lossy(&data[..size as usize / 2])
                .trim_end_matches('\0')
                .to_owned(),
        )
    }
    pub(super) fn registered_path() -> Vec<PathBuf> {
        let mut paths = vec![];
        for (key, sub) in [
            (HKEY_LOCAL_MACHINE, MACHINE),
            (HKEY_CURRENT_USER, "Environment"),
        ] {
            if let Some(path) = read(key, sub, "Path") {
                let expanded = expand(&path, |name| {
                    if name.eq_ignore_ascii_case("PATH") {
                        return Some(String::new());
                    }
                    read(HKEY_CURRENT_USER, "Environment", name)
                        .or_else(|| read(HKEY_LOCAL_MACHINE, MACHINE, name))
                        .or_else(|| std::env::var(name).ok())
                });
                paths.extend(std::env::split_paths(&expanded));
            }
        }
        paths
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn merged_registered_paths() {
        let base = env::temp_dir();
        let expanded = expand("%ROOT%", |_| Some(base.to_string_lossy().into_owned()));
        let combined = unique([
            base.clone(),
            PathBuf::from(expanded).join(""),
            ".".into(),
            base.join("bin"),
        ]);
        assert_eq!(combined, [base.clone(), base.join("bin")]);
    }
    #[test]
    fn registry_cache_expiry_and_invalidation() {
        let mut c = Cache::default();
        let now = Instant::now();
        c.read(now, Vec::new);
        assert!(
            c.read(now + Duration::from_secs(29), || panic!("not expired"))
                .is_empty()
        );
        assert_eq!(c.read(now + TTL, || vec!["new".into()]).len(), 1);
        c.invalidate();
        assert!(c.read(now + TTL, Vec::new).is_empty());
    }
    #[test]
    fn explicit_process_path_precedes_new_registry_entries() {
        let overrides = tempfile::tempdir().unwrap();
        let registered = tempfile::tempdir().unwrap();
        for d in [overrides.path(), registered.path()] {
            std::fs::write(d.join("codex.exe"), b"fixture").unwrap();
        }
        let paths = merged_paths(
            overrides.path().as_os_str(),
            vec![registered.path().into(), overrides.path().into()],
        );
        assert_eq!(paths.len(), 2);
        assert_eq!(
            crate::terminals::find_executable("codex", &paths, &[".exe".into()]),
            Some(overrides.path().join("codex.exe"))
        );
    }
    #[test]
    fn refresh_finds_new_install() {
        let install = tempfile::tempdir().unwrap();
        let mut c = Cache::default();
        let now = Instant::now();
        assert!(c.read(now, Vec::new).is_empty());
        std::fs::write(install.path().join("probe.exe"), "fixture").unwrap();
        c.invalidate();
        let paths = c.read(now, || vec![install.path().to_owned()]);
        assert_eq!(
            crate::terminals::find_executable("probe", &paths, &[".exe".into()]),
            Some(install.path().join("probe.exe"))
        );
    }
}
