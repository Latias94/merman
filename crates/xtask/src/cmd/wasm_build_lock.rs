use crate::{XtaskError, cmd::paths};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const LOCK_DIRECTORY_NAME: &str = ".merman-wasm-build.lock";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(50);
const INCOMPLETE_OWNER_GRACE: Duration = Duration::from_secs(5);
static TOKEN_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Deserialize, Serialize)]
struct LockOwner {
    pid: u32,
    token: String,
}

impl LockOwner {
    fn is_valid(&self) -> bool {
        (1..=i32::MAX as u32).contains(&self.pid) && !self.token.is_empty()
    }
}

#[derive(Debug)]
pub(crate) struct WorkspaceWasmBuildLock {
    directory: PathBuf,
    token: String,
}

impl WorkspaceWasmBuildLock {
    pub(crate) fn acquire() -> Result<Self, XtaskError> {
        Self::acquire_at(
            paths::target_root().join(LOCK_DIRECTORY_NAME),
            DEFAULT_TIMEOUT,
            DEFAULT_POLL_INTERVAL,
        )
    }

    fn acquire_at(
        directory: PathBuf,
        timeout: Duration,
        poll_interval: Duration,
    ) -> Result<Self, XtaskError> {
        Self::acquire_at_with_grace(directory, timeout, poll_interval, INCOMPLETE_OWNER_GRACE)
    }

    fn acquire_at_with_grace(
        directory: PathBuf,
        timeout: Duration,
        poll_interval: Duration,
        incomplete_owner_grace: Duration,
    ) -> Result<Self, XtaskError> {
        if let Some(parent) = directory.parent() {
            fs::create_dir_all(parent).map_err(|source| XtaskError::WriteFile {
                path: parent.display().to_string(),
                source,
            })?;
        }

        let deadline = Instant::now() + timeout;
        loop {
            let recovered = if let Some(_recovery_file) = try_recovery_lock(&directory)? {
                match fs::create_dir(&directory) {
                    Ok(()) => return Self::claim(directory),
                    Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {
                        remove_stale_lock_with_grace(&directory, incomplete_owner_grace)?
                    }
                    Err(source) => {
                        return Err(XtaskError::WriteFile {
                            path: directory.display().to_string(),
                            source,
                        });
                    }
                }
            } else {
                false
            };

            if !recovered {
                if Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(
                    poll_interval.min(deadline.saturating_duration_since(Instant::now())),
                );
            }
        }
        Err(XtaskError::WasmBuildLockFailed(format!(
            "timed out waiting for the workspace WASM build lock: {}",
            directory.display()
        )))
    }

    fn claim(directory: PathBuf) -> Result<Self, XtaskError> {
        let owner = LockOwner {
            pid: std::process::id(),
            token: lock_token(),
        };
        let owner_path = directory.join("owner.json");
        let temp_owner_path = directory.join(format!("owner.json.{}.tmp", owner.token));
        let result = (|| {
            let payload = serde_json::to_vec_pretty(&owner).map_err(XtaskError::Json)?;
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp_owner_path)
                .map_err(|source| XtaskError::WriteFile {
                    path: temp_owner_path.display().to_string(),
                    source,
                })?;
            file.write_all(&payload)
                .and_then(|()| file.write_all(b"\n"))
                .map_err(|source| XtaskError::WriteFile {
                    path: temp_owner_path.display().to_string(),
                    source,
                })?;
            drop(file);
            // Publish atomically without clobbering an existing owner.json if another contender
            // reclaimed the directory before publication finished.
            fs::hard_link(&temp_owner_path, &owner_path).map_err(|source| {
                XtaskError::WriteFile {
                    path: owner_path.display().to_string(),
                    source,
                }
            })?;
            let _ = fs::remove_file(&temp_owner_path);
            Ok(())
        })();

        if let Err(error) = result {
            let _ = fs::remove_file(&temp_owner_path);
            let already_owned = matches!(
                &error,
                XtaskError::WriteFile { source, .. }
                    if source.kind() == io::ErrorKind::AlreadyExists
            );
            if !already_owned {
                let _ = retire_lock_directory(&directory);
            }
            return Err(error);
        }
        Ok(Self {
            directory,
            token: owner.token,
        })
    }
}

impl Drop for WorkspaceWasmBuildLock {
    fn drop(&mut self) {
        let owner_path = self.directory.join("owner.json");
        let owner = fs::read(&owner_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<LockOwner>(&bytes).ok());
        if owner.as_ref().map(|owner| owner.token.as_str()) == Some(self.token.as_str()) {
            let _ = retire_lock_directory(&self.directory);
        }
    }
}

fn try_recovery_lock(directory: &Path) -> Result<Option<File>, XtaskError> {
    let mut recovery_path = directory.as_os_str().to_os_string();
    recovery_path.push(".recover");
    let recovery_path = PathBuf::from(recovery_path);
    let write_error = |source| XtaskError::WriteFile {
        path: recovery_path.display().to_string(),
        source,
    };
    let recovery_file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&recovery_path)
        .map_err(write_error)?;

    match fs2::FileExt::try_lock_exclusive(&recovery_file) {
        Ok(()) => Ok(Some(recovery_file)),
        Err(source)
            if source.kind() == io::ErrorKind::WouldBlock
                || source.raw_os_error() == fs2::lock_contended_error().raw_os_error() =>
        {
            Ok(None)
        }
        Err(source) => Err(write_error(source)),
    }
}

fn remove_stale_lock_with_grace(
    directory: &Path,
    incomplete_owner_grace: Duration,
) -> Result<bool, XtaskError> {
    let owner_path = directory.join("owner.json");
    match fs::read(&owner_path) {
        Ok(bytes) => match serde_json::from_slice::<LockOwner>(&bytes) {
            Ok(owner) if owner.is_valid() => {
                if process_is_alive(owner.pid) {
                    Ok(false)
                } else {
                    retire_lock_directory(directory)
                }
            }
            _ => recover_incomplete_lock(directory, incomplete_owner_grace),
        },
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            recover_incomplete_lock(directory, incomplete_owner_grace)
        }
        Err(source) => Err(XtaskError::ReadFile {
            path: owner_path.display().to_string(),
            source,
        }),
    }
}

fn recover_incomplete_lock(
    directory: &Path,
    incomplete_owner_grace: Duration,
) -> Result<bool, XtaskError> {
    let Some(dir_age) = lock_age(directory)? else {
        return Ok(true);
    };
    let owner_path = directory.join("owner.json");
    let effective_age = match lock_age(&owner_path)? {
        Some(owner_age) => dir_age.min(owner_age),
        None => dir_age,
    };
    if effective_age < incomplete_owner_grace {
        return Ok(false);
    }
    // Re-check owner.json after confirming age in case a non-.recover contender finished writing it.
    if let Ok(bytes) = fs::read(&owner_path)
        && let Ok(owner) = serde_json::from_slice::<LockOwner>(&bytes)
        && owner.is_valid()
        && process_is_alive(owner.pid)
    {
        return Ok(false);
    }
    retire_lock_directory(directory)
}

fn retire_lock_directory(directory: &Path) -> Result<bool, XtaskError> {
    // Keep recursive deletion away from the canonical lock path. On Windows, deleting the owner
    // file before the directory can expose a transient access-denied state to another contender.
    let mut quarantine = directory.as_os_str().to_os_string();
    quarantine.push(".quarantine-");
    quarantine.push(lock_token());
    let quarantine = PathBuf::from(quarantine);

    match fs::rename(directory, &quarantine) {
        Ok(()) => {}
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(source) => {
            return Err(XtaskError::WriteFile {
                path: directory.display().to_string(),
                source,
            });
        }
    }

    match fs::remove_dir_all(&quarantine) {
        Ok(()) => Ok(true),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(source) => Err(XtaskError::WriteFile {
            path: quarantine.display().to_string(),
            source,
        }),
    }
}

fn lock_age(directory: &Path) -> Result<Option<Duration>, XtaskError> {
    let modified = match fs::metadata(directory).and_then(|metadata| metadata.modified()) {
        Ok(modified) => modified,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(XtaskError::ReadFile {
                path: directory.display().to_string(),
                source,
            });
        }
    };
    Ok(Some(
        SystemTime::now()
            .duration_since(modified)
            .unwrap_or(Duration::ZERO),
    ))
}

fn epoch_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

fn lock_token() -> String {
    format!(
        "{}-{}-{}",
        std::process::id(),
        epoch_millis(),
        TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

#[cfg(unix)]
fn process_is_alive(pid: u32) -> bool {
    let Some(pid) = libc::pid_t::try_from(pid).ok().filter(|&pid| pid > 0) else {
        return false;
    };
    let result = unsafe { libc::kill(pid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(windows)]
fn process_is_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, GetLastError, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    if !(1..=i32::MAX as u32).contains(&pid) {
        return false;
    }

    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
    }
    let wait_result = unsafe { WaitForSingleObject(handle, 0) };
    unsafe { CloseHandle(handle) };
    wait_result != WAIT_OBJECT_0
}

#[cfg(not(any(unix, windows)))]
fn process_is_alive(_pid: u32) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Barrier, mpsc};

    const TEST_INCOMPLETE_OWNER_GRACE: Duration = Duration::from_millis(50);

    fn wait_for_age(path: &Path, grace: Duration) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while lock_age(path).unwrap().unwrap_or(Duration::ZERO) < grace {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {} to age past {grace:?}",
                path.display()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn workspace_lock_name_matches_the_web_build_protocol() {
        assert_eq!(LOCK_DIRECTORY_NAME, ".merman-wasm-build.lock");
        assert_eq!(INCOMPLETE_OWNER_GRACE, Duration::from_secs(5));
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn invalid_pids_are_never_alive() {
        for pid in [0, u32::MAX, i32::MAX as u32 + 1] {
            assert!(!process_is_alive(pid), "invalid PID {pid}");
        }
    }

    #[test]
    fn recovery_lock_contention_respects_acquisition_timeout() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let directory = temp.path().join(LOCK_DIRECTORY_NAME);
        fs::create_dir(&directory).expect("incomplete lock directory");
        let recovery = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(temp.path().join(format!("{LOCK_DIRECTORY_NAME}.recover")))
            .expect("recovery lockfile");
        fs2::FileExt::lock_exclusive(&recovery).expect("hold recovery lock");

        let (send, receive) = mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let result = WorkspaceWasmBuildLock::acquire_at(
                    directory,
                    Duration::from_millis(120),
                    Duration::from_millis(5),
                );
                send.send(result).expect("notify acquisition result");
            });

            let result = receive.recv_timeout(Duration::from_secs(2));
            drop(recovery);
            assert!(matches!(
                result,
                Ok(Err(XtaskError::WasmBuildLockFailed(message)))
                    if message.contains("timed out waiting for the workspace WASM build lock")
            ));
        });
    }

    #[test]
    fn late_live_owner_is_preserved_even_with_an_expired_directory_age() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let directory = temp.path().join(LOCK_DIRECTORY_NAME);
        let owner_path = directory.join("owner.json");
        fs::create_dir(&directory).expect("lock directory");
        fs::write(&owner_path, b"{").expect("incomplete owner");
        wait_for_age(&directory, TEST_INCOMPLETE_OWNER_GRACE);

        let owner = serde_json::json!({ "pid": std::process::id(), "token": "live" }).to_string();
        fs::write(&owner_path, &owner).expect("finish publishing owner in place");
        assert!(lock_age(&directory).unwrap().unwrap() >= TEST_INCOMPLETE_OWNER_GRACE);
        let _recovery = try_recovery_lock(&directory)
            .expect("open recovery lock")
            .expect("hold recovery lock");
        assert!(
            !remove_stale_lock_with_grace(&directory, TEST_INCOMPLETE_OWNER_GRACE)
                .expect("check current owner")
        );
        assert_eq!(fs::read_to_string(&owner_path).expect("live owner"), owner);
    }

    #[test]
    fn invalid_owner_metadata_is_recovered_after_the_grace_period() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let mut directories = Vec::new();
        for (index, (pid, token)) in [
            (0, "owner"),
            (u32::MAX, "owner"),
            (i32::MAX as u32 + 1, "owner"),
            (std::process::id(), ""),
        ]
        .into_iter()
        .enumerate()
        {
            let directory = temp.path().join(format!("{LOCK_DIRECTORY_NAME}-{index}"));
            fs::create_dir(&directory).expect("lock directory");
            fs::write(
                directory.join("owner.json"),
                serde_json::json!({ "pid": pid, "token": token }).to_string(),
            )
            .expect("invalid owner");
            let _recovery = try_recovery_lock(&directory)
                .expect("open recovery lock")
                .expect("hold recovery lock");
            assert!(
                !remove_stale_lock_with_grace(&directory, INCOMPLETE_OWNER_GRACE)
                    .expect("respect incomplete owner grace period")
            );
            directories.push(directory);
        }

        for directory in &directories {
            wait_for_age(directory, TEST_INCOMPLETE_OWNER_GRACE);
            wait_for_age(&directory.join("owner.json"), TEST_INCOMPLETE_OWNER_GRACE);
        }
        for directory in directories {
            let lock = WorkspaceWasmBuildLock::acquire_at_with_grace(
                directory.clone(),
                Duration::from_secs(5),
                Duration::from_millis(5),
                TEST_INCOMPLETE_OWNER_GRACE,
            )
            .expect("recovered lock");
            drop(lock);
            assert!(!directory.exists());
        }
    }

    #[cfg(windows)]
    #[test]
    fn exited_process_with_an_open_handle_is_not_alive() {
        for exit_code in [0, 259] {
            let mut child = std::process::Command::new("cmd")
                .args(["/D", "/C", "exit", &exit_code.to_string()])
                .spawn()
                .expect("spawn child");
            let pid = child.id();
            assert_eq!(
                child.wait().expect("wait for child").code(),
                Some(exit_code)
            );
            assert!(!process_is_alive(pid), "child exited with {exit_code}");
            drop(child);
        }
    }

    #[test]
    fn concurrent_contenders_serialize_recovery_of_expired_invalid_owner() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let directory = temp.path().join(LOCK_DIRECTORY_NAME);
        let owner_path = directory.join("owner.json");
        fs::create_dir(&directory).expect("lock directory");
        fs::write(&owner_path, br#"{"pid":0,"token":"invalid"}"#).expect("invalid owner");
        wait_for_age(&directory, TEST_INCOMPLETE_OWNER_GRACE);
        wait_for_age(&owner_path, TEST_INCOMPLETE_OWNER_GRACE);

        let recovery = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(temp.path().join(format!("{LOCK_DIRECTORY_NAME}.recover")))
            .expect("recovery lockfile");
        fs2::FileExt::lock_exclusive(&recovery).expect("hold recovery lock");

        let start = Barrier::new(3);
        let (send, receive) = mpsc::channel();
        std::thread::scope(|scope| {
            for _ in 0..2 {
                let start = &start;
                let send = &send;
                let directory = &directory;
                scope.spawn(move || {
                    start.wait();
                    let result = WorkspaceWasmBuildLock::acquire_at_with_grace(
                        directory.clone(),
                        Duration::from_secs(5),
                        Duration::from_millis(5),
                        TEST_INCOMPLETE_OWNER_GRACE,
                    );
                    send.send(result).expect("notify acquisition result");
                });
            }

            start.wait();
            assert!(matches!(
                receive.recv_timeout(Duration::from_millis(100)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));
            assert!(
                retire_lock_directory(&directory)
                    .expect("retire expired lock under recovery mutex")
            );
            fs::create_dir(&directory).expect("replacement lock directory");
            let replacement = WorkspaceWasmBuildLock::claim(directory.clone())
                .expect("claim replacement lock under recovery mutex");
            drop(recovery);

            assert!(matches!(
                receive.recv_timeout(Duration::from_millis(100)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));
            let owner: LockOwner =
                serde_json::from_slice(&fs::read(&owner_path).expect("read replacement owner"))
                    .expect("decode replacement owner");
            assert_eq!(owner.token, replacement.token);
            drop(replacement);

            let first = receive
                .recv_timeout(Duration::from_secs(5))
                .expect("first acquisition result")
                .expect("first contender acquired the lock");
            assert!(matches!(
                receive.recv_timeout(Duration::from_millis(100)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));
            let owner: LockOwner =
                serde_json::from_slice(&fs::read(&owner_path).expect("read live owner"))
                    .expect("decode live owner");
            assert_eq!(owner.token, first.token);

            drop(first);
            let second = receive
                .recv_timeout(Duration::from_secs(5))
                .expect("second acquisition result")
                .expect("second contender acquired the lock after release");
            assert_ne!(second.token, owner.token);
        });
        assert!(!directory.exists());
    }

    #[test]
    fn two_contenders_are_serialized() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let directory = temp.path().join(LOCK_DIRECTORY_NAME);
        let first = WorkspaceWasmBuildLock::acquire_at(
            directory.clone(),
            Duration::from_secs(1),
            Duration::from_millis(5),
        )
        .expect("first lock");
        let (send, receive) = mpsc::channel();
        let contender = std::thread::spawn(move || {
            let lock = WorkspaceWasmBuildLock::acquire_at(
                directory,
                Duration::from_secs(1),
                Duration::from_millis(5),
            )
            .expect("second lock");
            send.send(()).expect("notify");
            drop(lock);
        });

        assert!(receive.recv_timeout(Duration::from_millis(50)).is_err());
        drop(first);
        receive
            .recv_timeout(Duration::from_secs(1))
            .expect("second lock acquired");
        contender.join().expect("contender thread");
    }

    #[test]
    fn dead_owner_is_recovered() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let directory = temp.path().join(LOCK_DIRECTORY_NAME);
        fs::create_dir(&directory).expect("lock directory");
        fs::write(
            directory.join("owner.json"),
            br#"{"pid":2147483647,"token":"dead"}"#,
        )
        .expect("dead owner");

        let lock = WorkspaceWasmBuildLock::acquire_at(
            directory.clone(),
            Duration::from_secs(1),
            Duration::from_millis(5),
        )
        .expect("recovered lock");
        drop(lock);

        assert!(!directory.exists());
    }

    #[test]
    fn claim_does_not_clobber_or_retire_an_existing_owner() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let directory = temp.path().join(LOCK_DIRECTORY_NAME);
        fs::create_dir(&directory).expect("lock directory");
        let owner_path = directory.join("owner.json");
        let existing = format!(
            r#"{{"pid":{},"token":"existing-holder"}}"#,
            std::process::id()
        );
        fs::write(&owner_path, &existing).expect("existing owner");

        let error = WorkspaceWasmBuildLock::claim(directory.clone())
            .expect_err("claim must fail when owner.json already exists");
        assert!(matches!(
            error,
            XtaskError::WriteFile { ref source, .. }
                if source.kind() == io::ErrorKind::AlreadyExists
        ));
        assert!(
            directory.is_dir(),
            "existing lock directory must remain intact"
        );
        assert_eq!(
            fs::read_to_string(&owner_path).expect("existing owner preserved"),
            existing
        );
    }
}
