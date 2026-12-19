use std::collections::HashSet;
use std::ffi::{CStr, OsStr};
use std::io::ErrorKind;
use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

use super::ffi::{Api, FcStrList};
use crate::control::{Checkpoint, Stage};
use crate::error::Error;

use super::{Catalog, failed};

const MAX_TRACKED_FONT_FILES: usize = 4096;
const MAX_TRACKED_FILE_STAMPS: usize = 65_536;
const MAX_TRACKED_CACHE_FILES: usize = 256;
const MAX_SCANNED_CACHE_DIR_ENTRIES: usize = 2048;

#[cfg(test)]
std::thread_local! {
    static TEST_AFTER_FC_LOAD_HOOK: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        std::cell::RefCell::new(None);
    static TEST_FC_LOAD_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn reset_test_fc_load_count() {
    TEST_FC_LOAD_COUNT.with(|count| count.set(0));
}

#[cfg(test)]
pub(super) fn test_fc_load_count() -> usize {
    TEST_FC_LOAD_COUNT.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(super) fn set_test_after_fc_load_hook(hook: Option<Box<dyn FnMut()>>) {
    TEST_AFTER_FC_LOAD_HOOK.with(|cell| {
        *cell.borrow_mut() = hook;
    });
}

#[cfg(test)]
fn run_test_after_fc_load_hook() {
    let hook = TEST_AFTER_FC_LOAD_HOOK.with(|cell| cell.borrow_mut().take());
    if let Some(mut f) = hook {
        f();
    }
}

pub(super) struct CacheWatchState {
    dir_watches: Vec<Watch>,
    watches: Vec<Watch>,
    complete: bool,
    /// Set when a normal operation (`check_font_files == false`) advances `dir_watches` after
    /// confirming `same_inventory` without scanning `.cache-*` files, so the next explicit
    /// `refreshed(true)` still scans `<cachedir>` while subsequent `for_operation()` queries keep
    /// hitting the O(1) `stat`-only fast path.
    pending_cache_rescan: bool,
}

// FcConfigUptoDate also writes the last rescan timestamp. Serialize ONLY the C FFI calls
// (`FcConfigUptoDate` and `FcInitLoadConfigAndFonts`) so host `Checkpoint` callbacks never run
// while `CONFIG_LOCK` is held.
static CONFIG_LOCK: Mutex<()> = Mutex::new(());

impl Catalog {
    #[cfg(test)]
    pub(in super::super) fn new() -> Result<Self, Error> {
        Self::new_with_control(None)
    }

    pub(in super::super) fn new_with_control(
        control: Option<&dyn Checkpoint>,
    ) -> Result<Self, Error> {
        let api = Api::get().ok_or(Error::PlatformDiscoveryUnavailable {
            service: "Fontconfig",
        })?;
        // Opening `PlatformCatalog` performs no Rust directory scan; cache-dir file watches are
        // populated lazily on explicit `refreshed(true, control)` calls.
        Self::load_with_watch_limits(
            api,
            MAX_TRACKED_FONT_FILES,
            MAX_TRACKED_CACHE_FILES,
            MAX_SCANNED_CACHE_DIR_ENTRIES,
            false,
            None,
            None,
            control,
        )
    }

    #[cfg(test)]
    pub(super) fn new_with_watch_limit(watch_limit: usize) -> Result<Self, Error> {
        Self::new_with_watch_limits(
            watch_limit,
            MAX_TRACKED_CACHE_FILES,
            MAX_SCANNED_CACHE_DIR_ENTRIES,
        )
    }

    #[cfg(test)]
    pub(super) fn new_with_watch_limits(
        watch_limit: usize,
        cache_watch_limit: usize,
        cache_scan_entry_limit: usize,
    ) -> Result<Self, Error> {
        let api = Api::get().ok_or(Error::PlatformDiscoveryUnavailable {
            service: "Fontconfig",
        })?;
        Self::load_with_watch_limits(
            api,
            watch_limit,
            cache_watch_limit,
            cache_scan_entry_limit,
            false,
            None,
            None,
            None,
        )
    }

    pub(in super::super) fn refreshed(
        self: &Arc<Self>,
        check_font_files: bool,
        control: Option<&dyn Checkpoint>,
    ) -> Result<Arc<Self>, Error> {
        if let Some(control) = control {
            control.check(Stage::Admission)?;
        }
        let paths_unchanged = watches_unchanged(&self.paths, control)?;
        let config_uptodate = !self.needs_reverify && paths_unchanged && {
            let _serial = CONFIG_LOCK
                .lock()
                .map_err(|_| failed("locking configuration refresh"))?;
            let _guard = self.api.lock();
            // SAFETY: This config is live, and the rescan time has one writer.
            unsafe { (self.api.FcConfigUptoDate)(self.config.as_ptr()) != 0 }
        };
        let (
            old_dir_watches,
            cache_dirs_unchanged,
            cache_watches_complete,
            pending_cache_rescan,
            old_cache_watches,
            cache_files_unchanged,
        ) = {
            let (dir_watches, complete, pending_rescan, watches) = {
                let guard = self
                    .cache_watches
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                (
                    guard.dir_watches.clone(),
                    guard.complete,
                    guard.pending_cache_rescan,
                    guard.watches.clone(),
                )
            };
            let dirs_ok = watches_unchanged(&dir_watches, control)?;
            if check_font_files {
                if complete {
                    let files_ok = watches_unchanged(&watches, control)?;
                    (
                        dir_watches,
                        dirs_ok,
                        true,
                        pending_rescan,
                        watches,
                        files_ok,
                    )
                } else {
                    (dir_watches, dirs_ok, false, pending_rescan, watches, false)
                }
            } else {
                (dir_watches, dirs_ok, true, false, watches, true)
            }
        };
        if config_uptodate
            && cache_dirs_unchanged
            && (!check_font_files
                || (!self.font_file_watches_truncated
                    && cache_watches_complete
                    && !pending_cache_rescan
                    && cache_files_unchanged
                    && watches_unchanged(&self.font_file_watches, control)?))
        {
            return Ok(Arc::clone(self));
        }
        #[cfg(test)]
        let (font_limit, cache_limit, entry_limit) = (
            self.watch_limit,
            self.cache_watch_limit,
            self.cache_scan_entry_limit,
        );
        #[cfg(not(test))]
        let (font_limit, cache_limit, entry_limit) = (
            MAX_TRACKED_FONT_FILES,
            MAX_TRACKED_CACHE_FILES,
            MAX_SCANNED_CACHE_DIR_ENTRIES,
        );
        let fresh = Self::load_with_watch_limits(
            self.api,
            font_limit,
            cache_limit,
            entry_limit,
            check_font_files,
            Some(&self.paths),
            Some(&self.cache_dirs),
            control,
        )?;
        // When incomplete/truncated watch lists or a `<cachedir>` timestamp change forced a reload
        // even though tracked config/font paths and `FcConfigUptoDate` were unchanged, compare the
        // binary `.cache-*` file watches AND full order-independent inventory digest before
        // reporting a platform change. Unrelated temp files inside `<cachedir>` leave both
        // `.cache-*` watches and font inventory identical, so reuse `self` after updating its
        // cached directory watches.
        let fresh_cache_state = fresh
            .cache_watches
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone_parts();
        let confirmed_cache_change = check_font_files
            && cache_watches_complete
            && (!cache_files_unchanged
                || (fresh_cache_state.2
                    && !watches_match(&old_cache_watches, &fresh_cache_state.1)));
        if config_uptodate && !confirmed_cache_change && self.same_inventory(&fresh) {
            let mut self_watches = self
                .cache_watches
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if check_font_files {
                // `fresh` scanned `<cachedir>` binary `.cache-*` files: atomically commit the
                // matching `(dir_watches, watches, complete)` state and clear any pending rescan
                // flag — including downgrading `complete` from `true -> false` if `<cachedir>`
                // grew past watch limits.
                self_watches.dir_watches = fresh_cache_state.0;
                self_watches.watches = fresh_cache_state.1;
                self_watches.complete = fresh_cache_state.2;
                self_watches.pending_cache_rescan = false;
            } else if self_watches.dir_watches == old_dir_watches {
                // Normal `for_operation()` query confirmed identical font inventory without
                // scanning `.cache-*` files: advance `dir_watches` so subsequent operations hit
                // the O(1) `stat` fast path (avoiding repeated full Fontconfig reloads after
                // unrelated temp-file churn in `<cachedir>`), while setting `pending_cache_rescan`
                // so the next explicit `refreshed(true)` still scans any newly added cache files.
                self_watches.dir_watches = fresh_cache_state.0;
                self_watches.pending_cache_rescan = true;
            }
            return Ok(Arc::clone(self));
        }
        Ok(Arc::new(fresh))
    }

    pub(in super::super) fn reload_with_control(
        &self,
        control: Option<&dyn Checkpoint>,
    ) -> Result<Arc<Self>, Error> {
        #[cfg(test)]
        let (font_limit, cache_limit, entry_limit) = (
            self.watch_limit,
            self.cache_watch_limit,
            self.cache_scan_entry_limit,
        );
        #[cfg(not(test))]
        let (font_limit, cache_limit, entry_limit) = (
            MAX_TRACKED_FONT_FILES,
            MAX_TRACKED_CACHE_FILES,
            MAX_SCANNED_CACHE_DIR_ENTRIES,
        );
        Self::load_with_watch_limits(
            self.api,
            font_limit,
            cache_limit,
            entry_limit,
            false,
            Some(&self.paths),
            Some(&self.cache_dirs),
            control,
        )
        .map(Arc::new)
    }

    #[cfg(test)]
    pub(super) fn cache_watches_complete_for_test(&self) -> bool {
        self.cache_watches
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .complete
    }

    pub(in crate::platform) fn recorded_file_stamp(
        &self,
        path: &Path,
    ) -> Option<crate::source::FileStamp> {
        self.font_file_stamps.get(path).copied()
    }

    fn same_inventory(&self, other: &Self) -> bool {
        self.inventory_stamps_complete
            && other.inventory_stamps_complete
            && self.sysroot == other.sysroot
            && self.inventory_pattern_count == other.inventory_pattern_count
            && self.inventory_digest == other.inventory_digest
            && self.paths.len() == other.paths.len()
            && self
                .paths
                .iter()
                .zip(&other.paths)
                .all(|(left, right)| left.path == right.path && left.stamp == right.stamp)
    }

    #[allow(clippy::too_many_arguments)]
    fn load_with_watch_limits(
        api: &'static Api,
        watch_limit: usize,
        cache_watch_limit: usize,
        cache_scan_entry_limit: usize,
        scan_cache_files: bool,
        prev_paths: Option<&[Watch]>,
        prev_cache_dirs: Option<&[PathBuf]>,
        control: Option<&dyn Checkpoint>,
    ) -> Result<Self, Error> {
        let mut hint_paths: Option<Vec<PathBuf>> =
            prev_paths.map(|ws| ws.iter().map(|w| w.path.clone()).collect());
        let mut hint_cache_dirs: Option<Vec<PathBuf>> = prev_cache_dirs.map(<[PathBuf]>::to_vec);
        for attempt in 0..2 {
            if let Some(control) = control {
                control.check(Stage::Admission)?;
            }
            // Before invoking `FcInitLoadConfigAndFonts`, snapshot known config/font/cache
            // paths (and binary `.cache-*` files when `scan_cache_files` is enabled) so any
            // external config rule or cache update occurring between `FcInitLoadConfigAndFonts`
            // and post-load watch capture is caught by the stability check and retried cleanly.
            let load_started_secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
            let initial_pre_watches = if hint_paths.is_none() {
                collect_initial_config_pre_watches()
            } else {
                Vec::new()
            };
            let pre_path_watches = if let Some(paths) = hint_paths.as_ref() {
                let mut watches = Vec::with_capacity(paths.len());
                for (idx, path) in paths.iter().enumerate() {
                    if idx.is_multiple_of(64)
                        && let Some(control) = control
                    {
                        control.check(Stage::Admission)?;
                    }
                    watches.push(Watch::new(path.clone()));
                }
                Some(watches)
            } else {
                None
            };
            let pre_cache_snapshot =
                if scan_cache_files && let Some(dirs) = hint_cache_dirs.as_ref() {
                    let (pre_watches, pre_complete) = scan_cache_dir_watches(
                        dirs,
                        cache_watch_limit,
                        cache_scan_entry_limit,
                        control,
                    )?;
                    let pre_dir_watches: Vec<Watch> = dirs
                        .iter()
                        .filter_map(|dir| {
                            let stamp = Watch::stamp(dir)?;
                            Some(Watch {
                                path: dir.clone(),
                                stamp: Some(stamp),
                            })
                        })
                        .collect();
                    Some((dirs.clone(), pre_dir_watches, pre_watches, pre_complete))
                } else {
                    None
                };
            let config = {
                #[cfg(test)]
                TEST_FC_LOAD_COUNT.with(|count| count.set(count.get().saturating_add(1)));
                let _serial = CONFIG_LOCK
                    .lock()
                    .map_err(|_| failed("locking configuration initialization"))?;
                let _guard = api.lock();
                // SAFETY: This returns an owned configuration without setting the current one.
                NonNull::new(unsafe { (api.FcInitLoadConfigAndFonts)() })
                    .ok_or_else(|| failed("initializing the catalog"))?
            };
            let mut catalog = Self {
                api,
                config,
                sysroot: None,
                paths: Vec::new(),
                cache_dirs: Vec::new(),
                font_file_watches: Vec::new(),
                font_file_stamps: std::collections::HashMap::new(),
                font_file_watches_truncated: false,
                needs_reverify: false,
                cache_watches: Mutex::new(CacheWatchState {
                    dir_watches: Vec::new(),
                    watches: Vec::new(),
                    complete: false,
                    pending_cache_rescan: false,
                }),
                inventory_digest: [0; 4],
                inventory_pattern_count: 0,
                inventory_stamps_complete: true,
                #[cfg(test)]
                watch_limit,
                #[cfg(test)]
                cache_watch_limit,
                #[cfg(test)]
                cache_scan_entry_limit,
                family_index: crate::platform::cache::SingleFlightCache::new(),
                post_script_index: crate::platform::cache::SingleFlightCache::new(),
                base_face_index: std::sync::OnceLock::new(),
                named_misses: Mutex::new(super::NamedMissCache::default()),
                #[cfg(test)]
                substitute_calls: std::sync::atomic::AtomicUsize::new(0),
                #[cfg(test)]
                named_miss_hits: std::sync::atomic::AtomicUsize::new(0),
            };
            let mut paths = Vec::new();
            let mut cache_dirs = Vec::new();
            {
                let _guard = api.lock();
                // SAFETY: A non-null root is borrowed from the live configuration or process environment.
                let sysroot = unsafe { (api.FcConfigGetSysRoot)(config.as_ptr()) };
                if !sysroot.is_null() {
                    let root = unsafe { CStr::from_ptr(sysroot.cast()) };
                    catalog.sysroot = Some(PathBuf::from(OsStr::from_bytes(root.to_bytes())));
                }
                for list in [
                    api.FcConfigGetConfigFiles,
                    api.FcConfigGetConfigDirs,
                    api.FcConfigGetFontDirs,
                ] {
                    // SAFETY: The list and the strings it visits belong to this configuration.
                    unsafe { catalog.collect_paths(list(config.as_ptr()), &mut paths)? };
                }
                // SAFETY: Cache dirs belong to this live configuration and track binary `.cache-*`
                // directory changes without scanning directory entries during `PlatformCatalog::open`.
                unsafe {
                    catalog.collect_paths(
                        (api.FcConfigGetCacheDirs)(config.as_ptr()),
                        &mut cache_dirs,
                    )?
                };
            }
            cache_dirs.sort_unstable();
            cache_dirs.dedup();
            // Track `<cachedir>` directory watches separately from `paths` so creating/deleting
            // unrelated non-`.cache-*` temp files inside `<cachedir>` does not invalidate
            // `config_uptodate` or `same_inventory`, while real `.cache-*` rebuilds and
            // `PermissionDenied -> Present` recovery still trigger verification immediately.
            let mut has_unreadable_cache_dir = false;
            let mut cache_dir_watches = Vec::with_capacity(cache_dirs.len());
            for dir in &cache_dirs {
                let stamp = Watch::stamp(dir);
                if matches!(stamp, Some(Stamp::PermissionDenied) | None) {
                    has_unreadable_cache_dir = true;
                }
                cache_dir_watches.push(Watch {
                    path: dir.clone(),
                    stamp,
                });
            }
            // Capture path and binary cache-file watches right after `FcInitLoadConfigAndFonts`
            // (BEFORE the checkpointed pattern scan loop) so any external update racing during
            // loading is detected by the post-scan stability check instead of silently pairing old
            // patterns with newer watch stamps.
            let (cache_file_watches, mut cache_file_watches_complete) = if scan_cache_files {
                if has_unreadable_cache_dir {
                    (Vec::new(), false)
                } else {
                    scan_cache_dir_watches(
                        &cache_dirs,
                        cache_watch_limit,
                        cache_scan_entry_limit,
                        control,
                    )?
                }
            } else {
                (Vec::new(), false)
            };
            paths.sort_unstable();
            paths.dedup();
            let mut watched_paths = Vec::with_capacity(paths.len());
            for (idx, path) in paths.into_iter().enumerate() {
                if idx.is_multiple_of(64)
                    && let Some(control) = control
                {
                    control.check(Stage::Admission)?;
                }
                watched_paths.push(Watch::new(path));
            }

            let mut tracked_set: HashSet<PathBuf> = HashSet::new();
            let mut font_file_watches: Vec<Watch> = Vec::new();
            let mut font_file_stamps: std::collections::HashMap<PathBuf, crate::source::FileStamp> =
                std::collections::HashMap::new();
            let mut font_file_watches_truncated = false;
            let mut seen_stamps: std::collections::HashMap<
                PathBuf,
                (Option<Stamp>, Option<crate::source::FileStamp>),
            > = std::collections::HashMap::new();
            let mut last_file: Option<(PathBuf, Option<Stamp>, Option<crate::source::FileStamp>)> =
                None;
            let mut inventory_digest = [0u64; 4];
            let mut inventory_pattern_count = 0usize;
            let mut inventory_stamps_complete = true;
            {
                let mut guard = api.lock();
                for (pattern_idx, face) in catalog.scan_patterns().enumerate() {
                    if pattern_idx.is_multiple_of(64)
                        && let Some(control) = control
                    {
                        guard.outside(|| control.check(Stage::Admission))?;
                    }
                    #[cfg(test)]
                    if pattern_idx == 0 {
                        guard.outside(run_test_after_fc_load_hook);
                    }
                    if let Some(filename) = face.get_string(super::FC_FILE, 0) {
                        let resolved =
                            catalog.resolve_path(Path::new(OsStr::from_bytes(filename.to_bytes())));
                        let index = face.get_integer(super::FC_INDEX).unwrap_or(0);
                        let (stamp, file_stamp) = if let Some((cached_stamp, cached_fs)) =
                            seen_stamps.get(&resolved)
                        {
                            (cached_stamp.clone(), *cached_fs)
                        } else if let Some((prev_path, prev_stamp, prev_file_stamp)) = &last_file
                            && prev_path == &resolved
                        {
                            (prev_stamp.clone(), *prev_file_stamp)
                        } else {
                            let computed = watch_and_file_stamp(&resolved);
                            if seen_stamps.len() < MAX_TRACKED_FILE_STAMPS {
                                seen_stamps
                                    .insert(resolved.clone(), (computed.0.clone(), computed.1));
                            } else {
                                last_file =
                                    Some((resolved.clone(), computed.0.clone(), computed.1));
                            }
                            computed
                        };
                        if stamp.is_none() {
                            inventory_stamps_complete = false;
                        }
                        inventory_pattern_count = inventory_pattern_count.saturating_add(1);
                        accumulate_pattern_digest(
                            &mut inventory_digest,
                            &resolved,
                            index,
                            &stamp,
                            face,
                        );
                        if let Some(fs_stamp) = file_stamp
                            && font_file_stamps.len() < MAX_TRACKED_FILE_STAMPS
                        {
                            font_file_stamps.entry(resolved.clone()).or_insert(fs_stamp);
                        }
                        if !tracked_set.contains(&resolved) {
                            if tracked_set.len() < watch_limit {
                                tracked_set.insert(resolved.clone());
                                font_file_watches.push(Watch {
                                    path: resolved,
                                    stamp,
                                });
                            } else {
                                font_file_watches_truncated = true;
                            }
                        }
                    }
                }
            }

            // Verify no external process mutated tracked config/font/cache paths before, during,
            // or after `FcInitLoadConfigAndFonts`; retry once cleanly, or mark watches incomplete
            // and `needs_reverify = true` so the next refresh re-verifies rather than trusting a
            // potentially torn snapshot.
            let still_uptodate = {
                let _serial = CONFIG_LOCK
                    .lock()
                    .map_err(|_| failed("locking configuration stability check"))?;
                let _guard = api.lock();
                // SAFETY: `config` is live and owned exclusively by `catalog`.
                unsafe { (api.FcConfigUptoDate)(config.as_ptr()) != 0 }
            };
            let pre_paths_stable = if let Some(pre) = pre_path_watches.as_ref() {
                watches_match(pre, &watched_paths)
            } else {
                // On initial open (`prev_paths == None`), verify pre-snapshotted env/default
                // config paths stayed unchanged across `FcInitLoadConfigAndFonts`, and if any
                // newly discovered path not covered by `initial_pre_watches` has a recent `ctime`
                // or `mtime` near `load_started_secs`, retry once with full `hint_paths` so a
                // mid-open config edit (even one restoring `mtime`) cannot pair an old config with
                // a post-edit watch stamp.
                let env_stable = initial_pre_watches.iter().all(|pre| {
                    watched_paths
                        .iter()
                        .find(|w| w.path == pre.path)
                        .is_none_or(|post| post.stamp == pre.stamp)
                });
                let recent_cutoff = load_started_secs.saturating_sub(1);
                let uncovered_quiet = watched_paths.iter().all(|w| {
                    if initial_pre_watches.iter().any(|pre| pre.path == w.path) {
                        return true;
                    }
                    !matches!(
                        w.stamp,
                        Some(Stamp::Present {
                            modified, changed, ..
                        }) if changed.0 >= recent_cutoff || modified.0 >= recent_cutoff
                    )
                });
                env_stable && uncovered_quiet
            };
            let pre_cache_stable = match &pre_cache_snapshot {
                Some((pre_dirs, pre_dir_watches, pre_watches, pre_complete)) => {
                    *pre_dirs == cache_dirs
                        && watches_unchanged(pre_dir_watches, control)?
                        && (!cache_file_watches_complete
                            || (*pre_complete && watches_match(pre_watches, &cache_file_watches)))
                }
                None => true,
            };
            let stable = still_uptodate
                && pre_paths_stable
                && pre_cache_stable
                && watches_unchanged(&watched_paths, control)?
                && (!cache_file_watches_complete
                    || watches_unchanged(&cache_file_watches, control)?)
                && watches_unchanged(&font_file_watches, control)?;
            let mut needs_reverify = false;
            if !stable {
                if attempt == 0 {
                    hint_paths = Some(watched_paths.iter().map(|w| w.path.clone()).collect());
                    hint_cache_dirs = Some(cache_dirs);
                    continue;
                }
                cache_file_watches_complete = false;
                font_file_watches_truncated = true;
                needs_reverify = true;
            }

            catalog.paths = watched_paths;
            catalog.cache_dirs = cache_dirs;
            catalog.font_file_watches = font_file_watches;
            catalog.font_file_stamps = font_file_stamps;
            catalog.font_file_watches_truncated = font_file_watches_truncated;
            catalog.needs_reverify = needs_reverify;
            *catalog
                .cache_watches
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = CacheWatchState {
                dir_watches: cache_dir_watches,
                watches: cache_file_watches,
                complete: cache_file_watches_complete,
                pending_cache_rescan: false,
            };
            catalog.inventory_digest = inventory_digest;
            catalog.inventory_pattern_count = inventory_pattern_count;
            catalog.inventory_stamps_complete = inventory_stamps_complete;
            return Ok(catalog);
        }
        unreachable!("bounded Fontconfig load loop always returns on attempt 1")
    }

    #[cfg(test)]
    pub(super) fn pattern_attr_digest_ignoring_stamps(&self) -> [u64; 4] {
        let mut acc = [0u64; 4];
        let _guard = self.api.lock();
        for face in self.scan_patterns() {
            if let Some(filename) = face.get_string(super::FC_FILE, 0) {
                let resolved = self.resolve_path(Path::new(OsStr::from_bytes(filename.to_bytes())));
                let index = face.get_integer(super::FC_INDEX).unwrap_or(0);
                accumulate_pattern_digest(&mut acc, &resolved, index, &None, face);
            }
        }
        acc
    }

    unsafe fn collect_paths(
        &self,
        list: *mut FcStrList,
        paths: &mut Vec<PathBuf>,
    ) -> Result<(), Error> {
        let list = NonNull::new(list).ok_or_else(|| failed("reading tracked paths"))?;
        // SAFETY: Every non-null string stays live until this iterator is destroyed.
        unsafe {
            loop {
                let raw = (self.api.FcStrListNext)(list.as_ptr());
                if raw.is_null() {
                    break;
                }
                let path = Path::new(OsStr::from_bytes(CStr::from_ptr(raw.cast()).to_bytes()));
                paths.push(self.resolve_path(path));
            }
            (self.api.FcStrListDone)(list.as_ptr());
        }
        Ok(())
    }

    pub(super) fn resolve_path(&self, path: &Path) -> PathBuf {
        if let Some(root) = &self.sysroot
            && !path.starts_with(root)
        {
            return root.join(path.strip_prefix("/").unwrap_or(path));
        }
        path.to_owned()
    }
}

impl Drop for Catalog {
    fn drop(&mut self) {
        let _guard = self.api.lock();
        // SAFETY: This drops the reference returned by FcInitLoadConfigAndFonts.
        unsafe { (self.api.FcConfigDestroy)(self.config.as_ptr()) };
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Watch {
    path: PathBuf,
    stamp: Option<Stamp>,
}

impl CacheWatchState {
    fn clone_parts(&self) -> (Vec<Watch>, Vec<Watch>, bool) {
        (
            self.dir_watches.clone(),
            self.watches.clone(),
            self.complete,
        )
    }
}

fn collect_initial_config_pre_watches() -> Vec<Watch> {
    let sysroot = std::env::var_os("FONTCONFIG_SYSROOT")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let resolve = |raw: PathBuf| -> PathBuf {
        if let Some(root) = sysroot.as_deref() {
            if let Ok(stripped) = raw.strip_prefix("/") {
                return root.join(stripped);
            }
            if raw.is_relative() {
                return root.join(raw);
            }
        }
        raw
    };
    let mut paths = Vec::new();
    if let Some(file) = std::env::var_os("FONTCONFIG_FILE").filter(|v| !v.is_empty()) {
        paths.push(resolve(PathBuf::from(file)));
    } else {
        let default_conf = resolve(PathBuf::from("/etc/fonts/fonts.conf"));
        if default_conf.exists() {
            paths.push(default_conf);
        }
    }
    if let Some(dir) = std::env::var_os("FONTCONFIG_PATH").filter(|v| !v.is_empty()) {
        paths.push(resolve(PathBuf::from(dir)));
    }
    paths.sort_unstable();
    paths.dedup();
    paths.into_iter().map(Watch::new).collect()
}

fn watches_unchanged(watches: &[Watch], control: Option<&dyn Checkpoint>) -> Result<bool, Error> {
    for (idx, watch) in watches.iter().enumerate() {
        if idx.is_multiple_of(64)
            && let Some(control) = control
        {
            control.check(Stage::Admission)?;
        }
        if !watch.unchanged() {
            return Ok(false);
        }
    }
    Ok(true)
}

#[derive(Clone, PartialEq, Eq)]
enum Stamp {
    Missing,
    PermissionDenied,
    Present {
        device: u64,
        inode: u64,
        length: u64,
        modified: (i64, i64),
        changed: (i64, i64),
    },
}

fn accumulate_pattern_digest(
    acc: &mut [u64; 4],
    path: &Path,
    index: i32,
    stamp: &Option<Stamp>,
    face: super::PatternRef<'_>,
) {
    let mut hasher = Sha256::new();
    hasher.update(b"fonttide-fc-pattern-v2\0");
    let bytes = path.as_os_str().as_bytes();
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
    hasher.update(index.to_be_bytes());
    match stamp {
        None => hasher.update([0u8]),
        Some(Stamp::Missing) => hasher.update([1u8]),
        Some(Stamp::PermissionDenied) => hasher.update([3u8]),
        Some(Stamp::Present {
            device,
            inode,
            length,
            modified,
            changed,
        }) => {
            hasher.update([2u8]);
            hasher.update(device.to_be_bytes());
            hasher.update(inode.to_be_bytes());
            hasher.update(length.to_be_bytes());
            hasher.update(modified.0.to_be_bytes());
            hasher.update(modified.1.to_be_bytes());
            hasher.update(changed.0.to_be_bytes());
            hasher.update(changed.1.to_be_bytes());
        }
    }
    // Include query- and matching-relevant pattern attributes (family/lang, PostScript names,
    // style/variable/format properties, native pattern hash, and exact charset pages) so delayed
    // binary cache rebuilds that alter only metrics/style/coverage while file stamps stay
    // unchanged are always detected.
    hasher.update(b"F\0");
    for idx in 0.. {
        let Some(family) = face.get_string(super::FC_FAMILY, idx) else {
            break;
        };
        let bytes = family.to_bytes();
        hasher.update((bytes.len() as u64).to_be_bytes());
        hasher.update(bytes);
        if let Some(lang) = face.get_string(super::FC_FAMILYLANG, idx) {
            let lbytes = lang.to_bytes();
            hasher.update([1u8]);
            hasher.update((lbytes.len() as u64).to_be_bytes());
            hasher.update(lbytes);
        } else {
            hasher.update([0u8]);
        }
    }
    hasher.update(b"P\0");
    for ps in face.post_script_names() {
        hasher.update((ps.len() as u64).to_be_bytes());
        hasher.update(ps.as_bytes());
    }
    hasher.update(b"M\0");
    // SAFETY: `face.raw` is a live immutable pattern borrowed from `catalog` under `api.lock()`.
    let pattern_hash = unsafe { (face.api.FcPatternHash)(face.raw.as_ptr()) };
    hasher.update(pattern_hash.to_be_bytes());
    for key in [
        super::FC_WEIGHT,
        super::FC_WIDTH,
        super::FC_SLANT,
        c"spacing",
    ] {
        match face.get_integer(key) {
            Some(v) => {
                hasher.update([1u8]);
                hasher.update(v.to_be_bytes());
            }
            None => hasher.update([0u8]),
        }
    }
    for key in [super::FC_VARIABLE, super::FC_SYMBOL] {
        match face.get_bool(key) {
            Some(b) => hasher.update([if b { 2u8 } else { 1u8 }]),
            None => hasher.update([0u8]),
        }
    }
    for key in [super::FC_FONTFORMAT, super::FC_FONT_VARIATIONS] {
        match face.get_string(key, 0) {
            Some(s) => {
                let b = s.to_bytes();
                hasher.update([1u8]);
                hasher.update((b.len() as u64).to_be_bytes());
                hasher.update(b);
            }
            None => hasher.update([0u8]),
        }
    }
    hasher.update(b"C\0");
    for cs_idx in 0.. {
        let Some(cs) = face.charset(cs_idx) else {
            break;
        };
        const FC_CHARSET_DONE: u32 = u32::MAX;
        // SAFETY: `cs` is borrowed from the live immutable scan pattern.
        let count = unsafe { (face.api.FcCharSetCount)(cs.as_ptr()) };
        hasher.update(count.to_be_bytes());
        let mut map = [0u32; 8];
        let mut next = 0u32;
        // SAFETY: `map` has length `FC_CHARSET_MAP_SIZE == 8` and `next` is a valid out-pointer.
        let mut base =
            unsafe { (face.api.FcCharSetFirstPage)(cs.as_ptr(), map.as_mut_ptr(), &mut next) };
        while base != FC_CHARSET_DONE {
            hasher.update(base.to_be_bytes());
            for word in map {
                hasher.update(word.to_be_bytes());
            }
            // SAFETY: `next` came from the previous page call on the same live charset.
            base =
                unsafe { (face.api.FcCharSetNextPage)(cs.as_ptr(), map.as_mut_ptr(), &mut next) };
        }
    }
    let digest: [u8; 32] = hasher.finalize().into();
    for (slot, chunk) in acc.iter_mut().zip(digest.as_chunks::<8>().0) {
        *slot = slot.wrapping_add(u64::from_be_bytes(*chunk));
    }
}

impl Watch {
    fn new(path: PathBuf) -> Self {
        let stamp = Self::stamp(&path);
        Self { path, stamp }
    }

    fn unchanged(&self) -> bool {
        self.stamp.is_some() && self.stamp == Self::stamp(&self.path)
    }

    fn stamp(path: &Path) -> Option<Stamp> {
        watch_and_file_stamp(path).0
    }
}

fn watch_and_file_stamp(path: &Path) -> (Option<Stamp>, Option<crate::source::FileStamp>) {
    // Follow links so replacement of a linked config file or font directory is visible.
    match path.metadata() {
        Ok(info) => (
            Some(Stamp::Present {
                device: info.dev(),
                inode: info.ino(),
                length: info.size(),
                modified: (info.mtime(), info.mtime_nsec()),
                changed: (info.ctime(), info.ctime_nsec()),
            }),
            crate::source::FileStamp::from_metadata(&info),
        ),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            (Some(Stamp::Missing), None)
        }
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            (Some(Stamp::PermissionDenied), None)
        }
        Err(_) => (None, None),
    }
}

fn scan_cache_dir_watches(
    cache_dirs: &[PathBuf],
    cache_watch_limit: usize,
    cache_scan_entry_limit: usize,
    control: Option<&dyn Checkpoint>,
) -> Result<(Vec<Watch>, bool), Error> {
    let mut watches: Vec<Watch> = Vec::new();
    let mut complete = true;
    let mut seen_cache_files: HashSet<PathBuf> = HashSet::new();
    let mut scanned_entries = 0usize;
    for dir in cache_dirs {
        if !complete {
            break;
        }
        if matches!(Watch::stamp(dir), None | Some(Stamp::PermissionDenied)) {
            complete = false;
            break;
        }
        match std::fs::read_dir(dir) {
            Ok(entries) => {
                for entry in entries {
                    if scanned_entries.is_multiple_of(64)
                        && let Some(control) = control
                    {
                        control.check(Stage::Admission)?;
                    }
                    if scanned_entries >= cache_scan_entry_limit {
                        complete = false;
                        break;
                    }
                    scanned_entries = scanned_entries.saturating_add(1);
                    let Ok(entry) = entry else {
                        complete = false;
                        break;
                    };
                    let name = entry.file_name();
                    if !name.to_str().is_some_and(|name| name.contains(".cache-")) {
                        continue;
                    }
                    let path = entry.path();
                    if !seen_cache_files.insert(path.clone()) {
                        continue;
                    }
                    if watches.len() >= cache_watch_limit {
                        complete = false;
                        break;
                    }
                    watches.push(Watch::new(path));
                }
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            Err(_) => {
                complete = false;
            }
        }
    }
    watches.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok((watches, complete))
}

fn watches_match(left: &[Watch], right: &[Watch]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(a, b)| a.path == b.path && a.stamp.is_some() && a.stamp == b.stamp)
}
