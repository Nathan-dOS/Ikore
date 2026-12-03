use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, LazyLock, Mutex, OnceLock};
use std::thread;
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use super::{
    CoordinateError, CoordinateErrorCode, CoordinateResolution, CoordinatesCacheStats,
    CoordinatesConfig, SourceFile, analyze, default_coordinates_config, error, fingerprints,
    profile_for_path, versions,
};

pub(super) static SHARED: LazyLock<SourceCache> = LazyLock::new(SourceCache::default);

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct SourceKey {
    checkout: PathBuf,
    path: String,
    version: versions::Version,
    max_error_fraction: u64,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ContentKey {
    source: SourceKey,
    digest: [u8; 32],
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: SystemTime,
}

struct SourceRequest {
    source: Arc<str>,
    key: SourceKey,
    stamp: Option<FileStamp>,
    limit: usize,
}

impl SourceRequest {
    fn new(root: &Path, path: &str, source: Arc<str>, config: &CoordinatesConfig) -> Self {
        let checkout = fs::canonicalize(root).unwrap_or_else(|_| root.to_owned());
        let stamp = fs::metadata(checkout.join(path)).ok().and_then(|meta| {
            Some(FileStamp {
                len: meta.len(),
                modified: meta.modified().ok()?,
            })
        });
        let version = profile_for_path(path)
            .map(|profile| versions::detect(&checkout, path, profile))
            .unwrap_or_default();
        let key = SourceKey {
            checkout,
            path: path.to_owned(),
            version,
            max_error_fraction: config.max_parse_error_fraction.to_bits(),
        };
        Self {
            source,
            key,
            stamp,
            limit: config.cache_mb.saturating_mul(1024 * 1024),
        }
    }
}

struct Entry {
    file: Arc<SourceFile>,
    stamp: Option<FileStamp>,
    digest: [u8; 32],
    bytes: usize,
    lru: u64,
    request_order: u64,
    resolutions: HashMap<[u8; 32], CoordinateResolution>,
}

struct Flight {
    file: OnceLock<Arc<SourceFile>>,
    request_order: u64,
}

#[derive(Default)]
struct State {
    entries: HashMap<SourceKey, Entry>,
    lru: BTreeMap<u64, SourceKey>,
    flights: HashMap<ContentKey, Arc<Flight>>,
    resident: usize,
    limit: usize,
    clock: u64,
}

impl State {
    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    fn remove(&mut self, key: &SourceKey) {
        if let Some(old) = self.entries.remove(key) {
            self.resident -= old.bytes;
            self.lru.remove(&old.lru);
        }
    }

    fn resize(&mut self, limit: usize) {
        self.limit = limit;
        self.make_room(0);
    }

    fn make_room(&mut self, bytes: usize) {
        while self.resident > self.limit.saturating_sub(bytes) {
            let (_, oldest) = self
                .lru
                .pop_first()
                .expect("resident entries are indexed in LRU order");
            self.remove(&oldest);
        }
    }

    fn touched(&mut self, key: &SourceKey, stamp: Option<FileStamp>) -> Arc<SourceFile> {
        let now = self.tick();
        let entry = self
            .entries
            .get_mut(key)
            .expect("entry found under the same lock");
        self.lru.remove(&entry.lru);
        self.lru.insert(now, key.clone());
        entry.lru = now;
        entry.stamp = stamp;
        Arc::clone(&entry.file)
    }

    fn remember(
        &mut self,
        key: ContentKey,
        request: &SourceRequest,
        flight: &Flight,
        file: &Arc<SourceFile>,
    ) {
        self.flights.remove(&key);
        if self
            .entries
            .get(&key.source)
            .is_some_and(|entry| entry.request_order > flight.request_order)
        {
            return;
        }
        let bytes = entry_weight(&key.source, file);
        self.remove(&key.source);
        if bytes <= self.limit {
            self.make_room(bytes);
            let lru = self.tick();
            let entry = Entry {
                file: Arc::clone(file),
                stamp: request.stamp,
                digest: key.digest,
                bytes,
                lru,
                request_order: flight.request_order,
                resolutions: HashMap::new(),
            };
            self.lru.insert(lru, key.source.clone());
            self.entries.insert(key.source, entry);
            self.resident += bytes;
        }
    }
}

#[derive(Default)]
pub(super) struct SourceCache {
    state: Mutex<State>,
}

struct Lookup {
    file: Arc<SourceFile>,
    parsed: bool,
    reused: bool,
}

impl SourceCache {
    pub(super) fn source(
        &self,
        root: &Path,
        path: &str,
        source: Arc<str>,
        config: &CoordinatesConfig,
    ) -> Arc<SourceFile> {
        let request = SourceRequest::new(root, path, source, config);
        self.get(&request).file
    }

    fn get(&self, request: &SourceRequest) -> Lookup {
        {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.resize(request.limit);
            // A timestamp and size can repeat across edits. Check the current
            // bytes before the fast path avoids hashing them.
            if request.stamp.is_some()
                && state.entries.get(&request.key).is_some_and(|entry| {
                    entry.stamp == request.stamp && entry.file.source == request.source
                })
            {
                return Lookup {
                    file: state.touched(&request.key, request.stamp),
                    parsed: false,
                    reused: true,
                };
            }
        }
        let digest: [u8; 32] = Sha256::digest(request.source.as_bytes()).into();
        let key = ContentKey {
            source: request.key.clone(),
            digest,
        };
        let flight = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state
                .entries
                .get(&key.source)
                .is_some_and(|entry| entry.digest == digest)
            {
                return Lookup {
                    file: state.touched(&key.source, request.stamp),
                    parsed: false,
                    reused: true,
                };
            }
            if let Some(flight) = state.flights.get(&key) {
                Arc::clone(flight)
            } else {
                let flight = Arc::new(Flight {
                    file: OnceLock::new(),
                    request_order: state.tick(),
                });
                state.flights.insert(key.clone(), Arc::clone(&flight));
                flight
            }
        };
        let mut initialized = false;
        let file = Arc::clone(flight.file.get_or_init(|| {
            initialized = true;
            let source = Arc::clone(&request.source);
            let lines = fingerprints::physical_lines(&source);
            let analysis = analyze(
                &key.source.path,
                &source,
                f64::from_bits(key.source.max_error_fraction),
                &key.source.version,
            );
            Arc::new(SourceFile {
                cache_key: key.source.clone(),
                source,
                lines,
                analysis,
            })
        }));
        if initialized {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.remember(key, request, &flight, &file);
        }
        Lookup {
            parsed: initialized && file.analysis.report.profile.is_some(),
            file,
            reused: !initialized,
        }
    }

    pub(super) fn resolution(
        &self,
        file: &Arc<SourceFile>,
        symbol: Option<&str>,
        fp: &str,
        config: &CoordinatesConfig,
        compute: impl FnOnce() -> Result<CoordinateResolution, CoordinateError>,
    ) -> Result<CoordinateResolution, CoordinateError> {
        let mut digest = Sha256::new();
        digest.update([u8::from(symbol.is_some())]);
        let symbol = symbol.unwrap_or_default();
        digest.update(symbol.len().to_le_bytes());
        digest.update(symbol.as_bytes());
        digest.update(fp.len().to_le_bytes());
        digest.update(fp.as_bytes());
        for limit in [
            config.fp_min_chars,
            config.fp_max_chars,
            config.fp_min_identifier_chars,
            config.fp_max_string_chars,
            config.fp_max_digit_run,
        ] {
            digest.update(limit.to_le_bytes());
        }
        let key: [u8; 32] = digest.finalize().into();
        let file_key = &file.cache_key;
        {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some((stamp, cached)) = state
                .entries
                .get(file_key)
                .filter(|entry| Arc::ptr_eq(&entry.file, file))
                .and_then(|entry| {
                    entry
                        .resolutions
                        .get(&key)
                        .map(|value| (entry.stamp, value.clone()))
                })
            {
                state.touched(file_key, stamp);
                return Ok(cached);
            }
        }
        let result = compute()?;
        let weight = 2 * (size_of::<[u8; 32]>() + size_of::<CoordinateResolution>())
            + [
                &result.declared_symbol,
                &result.resolved_symbol,
                &result.suggested_fp,
            ]
            .into_iter()
            .flatten()
            .map(String::capacity)
            .sum::<usize>();
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = state.entries.get(file_key)
            && Arc::ptr_eq(&entry.file, file)
            && entry.bytes.saturating_add(weight) <= state.limit
            && !entry.resolutions.contains_key(&key)
        {
            let stamp = entry.stamp;
            // Keep the active file at the most recent end while older files are evicted.
            state.touched(file_key, stamp);
            state.make_room(weight);
            let entry = state
                .entries
                .get_mut(file_key)
                .expect("the current file fits the budget");
            entry.resolutions.insert(key, result.clone());
            entry.bytes += weight;
            state.resident += weight;
        }
        Ok(result)
    }

    fn stats(&self, parsed: usize, reused: usize) -> CoordinatesCacheStats {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        CoordinatesCacheStats {
            parse_invocations: parsed,
            cache_hits: reused,
            bytes_resident: state.resident,
            max_bytes: state.limit,
        }
    }
}

fn entry_weight(key: &SourceKey, file: &SourceFile) -> usize {
    let key_strings = key.checkout.as_os_str().len()
        + key.path.capacity()
        + key.version.detected.as_ref().map_or(0, String::capacity);
    let symbol_strings: usize = file
        .analysis
        .symbols
        .iter()
        .map(|symbol| symbol.public.locator.capacity())
        .sum();
    // Tree-sitter allocates subtrees outside Rust. Charge each node for a
    // heap subtree, its parent's child pointer, and allocator overhead.
    let tree = file.analysis.tree.as_ref().map_or(0, |tree| {
        tree.root_node().descendant_count().saturating_mul(96)
    });
    size_of::<Entry>()
        + 2 * size_of::<SourceKey>()
        + 3 * key_strings
        + size_of::<SourceFile>()
        + file.source.len()
        + file.lines.capacity() * size_of::<std::ops::Range<usize>>()
        + file.analysis.symbols.capacity() * size_of::<super::profiles::Symbol>()
        + symbol_strings
        + file
            .analysis
            .report
            .detected_version
            .as_ref()
            .map_or(0, String::capacity)
        + tree
}

pub(super) fn simulate_callers(
    root: &Path,
    path: &str,
    callers: usize,
    cache_mb: usize,
) -> Result<CoordinatesCacheStats, CoordinateError> {
    let source = Arc::from(fingerprints::read_source(root, path)?);
    let config = CoordinatesConfig {
        cache_mb,
        ..default_coordinates_config()
    };
    let request = SourceRequest::new(root, path, source, &config);
    if callers == 0 {
        let mut state = SHARED
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.resize(request.limit);
        drop(state);
        return Ok(SHARED.stats(0, 0));
    }
    let start = (Mutex::new(false), Condvar::new());
    thread::scope(|scope| {
        let mut workers = Vec::new();
        let mut spawn_error = false;
        for _ in 0..callers {
            match thread::Builder::new().spawn_scoped(scope, || {
                drop(
                    start
                        .1
                        .wait_while(start.0.lock().expect("caller start"), |started| !*started)
                        .expect("caller start"),
                );
                let lookup = SHARED.get(&request);
                (usize::from(lookup.parsed), usize::from(lookup.reused))
            }) {
                Ok(worker) => workers.push(worker),
                Err(_) => {
                    spawn_error = true;
                    break;
                }
            }
        }
        *start.0.lock().expect("caller start") = true;
        start.1.notify_all();
        let mut parsed = 0;
        let mut reused = 0;
        for worker in workers {
            let (new_parses, new_hits) = worker.join().expect("Coordinates worker panicked");
            parsed += new_parses;
            reused += new_hits;
        }
        if spawn_error {
            return Err(error(CoordinateErrorCode::ObservatoryIoError));
        }
        Ok(SHARED.stats(parsed, reused))
    })
}

#[cfg(test)]
thread_local! {
    static PARSE_HOOK: std::cell::RefCell<Option<Arc<dyn Fn() + Send + Sync>>> = Default::default();
}

#[cfg(test)]
pub(super) fn notify_parse_hook() {
    PARSE_HOOK.with_borrow(|hook| {
        if let Some(hook) = hook {
            hook();
        }
    });
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn concurrent_requests_share_the_actual_grammar_parse() {
        const THREADS: usize = 15;
        let root = tempfile::tempdir().unwrap();
        let cache = SourceCache::default();
        let request = SourceRequest::new(
            root.path(),
            "src/lib.rs",
            Arc::from("pub fn shared() {}\n"),
            &default_coordinates_config(),
        );
        let barrier = Barrier::new(THREADS);
        let hold_parser = Arc::new(Barrier::new(2));
        let parses = Arc::new(AtomicUsize::new(0));
        thread::scope(|scope| {
            let threads: Vec<_> = (0..THREADS)
                .map(|_| {
                    let hold_parser = Arc::clone(&hold_parser);
                    let parses = Arc::clone(&parses);
                    let (cache, request, barrier) = (&cache, &request, &barrier);
                    scope.spawn(move || {
                        PARSE_HOOK.with_borrow_mut(|hook| {
                            *hook = Some(Arc::new(move || {
                                if parses.fetch_add(1, Ordering::SeqCst) == 0 {
                                    hold_parser.wait();
                                }
                            }))
                        });
                        barrier.wait();
                        cache.get(request).file
                    })
                })
                .collect();
            // Hold the first real parser call until every caller owns the same flight.
            loop {
                let joined = cache
                    .state
                    .lock()
                    .unwrap()
                    .flights
                    .values()
                    .map(Arc::strong_count)
                    .max()
                    .unwrap_or(0);
                if joined == THREADS + 1 || parses.load(Ordering::SeqCst) > 1 {
                    break;
                }
                thread::yield_now();
            }
            hold_parser.wait();
            let files: Vec<_> = threads
                .into_iter()
                .map(|thread| thread.join().unwrap())
                .collect();
            assert!(files.iter().all(|file| Arc::ptr_eq(&files[0], file)));
        });
        assert_eq!(parses.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn eviction_respects_byte_budget_and_actual_access_order() {
        let cache = SourceCache::default();
        let checkout = tempfile::tempdir().unwrap();
        let parses = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&parses);
        PARSE_HOOK.with_borrow_mut(|hook| {
            *hook = Some(Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            }))
        });
        let request = |path| {
            SourceRequest::new(
                checkout.path(),
                path,
                Arc::from("pub fn visible() {}\n"),
                &default_coordinates_config(),
            )
        };
        let mut a = request("a.rs");
        let mut b = request("b.rs");
        let mut c = request("c.rs");
        let first = cache.get(&a).file;
        let capacity = 2 * entry_weight(&a.key, &first);
        for entry in [&mut a, &mut b, &mut c] {
            entry.limit = capacity;
        }
        cache.get(&b);
        assert!(Arc::ptr_eq(&first, &cache.get(&a).file));
        cache.get(&c);
        assert!(Arc::ptr_eq(&first, &cache.get(&a).file));
        assert_eq!(parses.load(Ordering::SeqCst), 3);
        cache.get(&b);
        assert_eq!(parses.load(Ordering::SeqCst), 4);
        let stats = cache.stats(0, 0);
        assert!(stats.bytes_resident <= capacity);
        PARSE_HOOK.with_borrow_mut(|hook| *hook = None);
    }

    #[test]
    fn identical_file_metadata_cannot_keep_symbols_from_previous_bytes() {
        let cache = SourceCache::default();
        let checkout = tempfile::tempdir().unwrap();
        let path = "lib.rs";
        let old = "pub fn before() {}\n";
        let new = "pub fn after_() {}\n";
        fs::write(checkout.path().join(path), old).unwrap();
        let config = default_coordinates_config();
        let request = SourceRequest::new(checkout.path(), path, Arc::from(old), &config);
        assert!(request.stamp.is_some());
        let previous = cache.get(&request).file;
        // Simulate a checkout rewriting bytes without changing the size or mtime.
        let latest = cache
            .get(&SourceRequest {
                source: Arc::from(new),
                ..request
            })
            .file;
        assert!(!Arc::ptr_eq(&previous, &latest));
        assert_eq!(previous.analysis.symbols[0].public.locator, "crate::before");
        assert_eq!(latest.analysis.symbols[0].public.locator, "crate::after_");
    }

    #[test]
    fn coordinate_results_reuse_only_the_same_revision_and_fingerprint_policy() {
        use crate::coordinates::{CoordinateState, resolution};

        let cache = SourceCache::default();
        let checkout = tempfile::tempdir().unwrap();
        let config = default_coordinates_config();
        let path = "lib.rs";
        let symbol = Some("crate::guide");
        let fp = "let count = 9999";
        let file = cache.source(
            checkout.path(),
            path,
            Arc::from("fn guide() { let count = 9999; }\n"),
            &config,
        );
        let parse_bytes = cache.stats(0, 0).bytes_resident;
        let mut resolutions = 0;
        for _ in 0..2 {
            let result = cache
                .resolution(&file, symbol, fp, &config, || {
                    resolutions += 1;
                    resolution::resolve(&file, symbol, fp, &config)
                })
                .unwrap();
            assert_eq!(result.state, CoordinateState::Verified);
        }
        assert_eq!(resolutions, 1);
        assert!(cache.stats(0, 0).bytes_resident > parse_bytes);

        let strict = CoordinatesConfig {
            fp_max_digit_run: 3,
            ..config.clone()
        };
        let denied = cache
            .resolution(&file, symbol, fp, &strict, || {
                resolution::resolve(&file, symbol, fp, &strict)
            })
            .unwrap();
        assert_eq!(denied.state, CoordinateState::Stale);
        let edited = cache.source(
            checkout.path(),
            path,
            Arc::from("fn guide() { let count = 9998; }\n"),
            &config,
        );
        let changed = cache
            .resolution(&edited, symbol, fp, &config, || {
                resolution::resolve(&edited, symbol, fp, &config)
            })
            .unwrap();
        assert_eq!(changed.state, CoordinateState::Stale);
    }
}
