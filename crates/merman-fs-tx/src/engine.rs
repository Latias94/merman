//! Crash-recoverable multi-file publication transaction engine.

use crate::IO_CHUNK_BYTES;
use crate::identity::{ApprovedTransactionRoot, FileIdentity};
#[cfg(windows)]
use crate::identity::{FileSystemIdentity, windows_path_filesystem_identity};

pub use crate::journal::{
    ArtifactNamespace, GenerationDialect, GenerationManifest, GenerationOwner, RelativeTarget,
    TransactionOperation, TransactionRole,
};

use crate::journal::{
    JournalEntry, JournalPhase, JournalState, MAX_STATE_BYTES, PriorState, read_at_most,
    validate_entries,
};

/// Records target identities installed when an interrupted transaction rolls back.
pub trait RecoveryRecorder {
    fn record_restored_target(
        &mut self,
        target: &Path,
        before: Option<&same_file::Handle>,
        restored: Option<same_file::Handle>,
    );
}

/// Lifecycle observer invoked at deterministic transaction checkpoints.
///
/// Production callers use the zero-sized [`NoopObserver`]; tests can inject
/// fault-injection or instrumentation observers without `#[cfg(test)]` fields
/// inside production structs.
pub trait TransactionObserver: Send + Sync {
    fn on_checkpoint(&self, _checkpoint: Checkpoint) -> std::io::Result<()> {
        Ok(())
    }

    fn on_stage_lookup(&self) {}
}

/// Zero-sized default observer that performs no work.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopObserver;

impl TransactionObserver for NoopObserver {}
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};
#[cfg(any(test, not(unix)))]
use std::fs::OpenOptions;
use std::fs::{File, TryLockError};
use std::hash::{Hash, Hasher};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

const LOCK_FILE_NAME: &str = ".merman.lock";
const TRANSACTION_DIR_NAME: &str = ".merman.transaction";
const STATE_A_NAME: &str = "state-a.json";
const STATE_B_NAME: &str = "state-b.json";
const STATE_PENDING_NAME: &str = "state-pending.json";
const BACKUP_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum TransactionError {
    #[error("another Merman publication holds transaction lock {lock_path:?}")]
    Contended { lock_path: PathBuf },
    #[error("invalid transaction state retained at {evidence:?}: {reason}")]
    InvalidState { evidence: PathBuf, reason: String },
    #[error("failed to recover transaction evidence at {evidence:?}: {reason}")]
    Recovery { evidence: PathBuf, reason: String },
    #[error("failed to {operation} {path:?}: {source}")]
    Operational {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("publication failed but the previous generation was restored under {root:?}: {reason}")]
    CommitRolledBack { root: PathBuf, reason: String },
    #[error(
        "publication or rollback is incomplete; recovery evidence remains at {evidence:?}: {reason}"
    )]
    PartialPublication { evidence: PathBuf, reason: String },
}

impl TransactionError {
    pub fn evidence_path(&self) -> Option<&Path> {
        match self {
            Self::Contended { lock_path } => Some(lock_path),
            Self::InvalidState { evidence, .. }
            | Self::Recovery { evidence, .. }
            | Self::PartialPublication { evidence, .. } => Some(evidence),
            Self::Operational { path, .. } => Some(path),
            Self::CommitRolledBack { root, .. } => Some(root),
        }
    }

    pub fn is_partial_publication(&self) -> bool {
        matches!(self, Self::PartialPublication { .. })
    }

    pub fn is_contention(&self) -> bool {
        matches!(self, Self::Contended { .. })
    }

    pub(crate) fn invalid_state(evidence: impl AsRef<Path>, reason: impl Into<String>) -> Self {
        Self::InvalidState {
            evidence: evidence.as_ref().to_path_buf(),
            reason: reason.into(),
        }
    }

    pub(crate) fn recovery(evidence: impl AsRef<Path>, reason: impl Into<String>) -> Self {
        Self::Recovery {
            evidence: evidence.as_ref().to_path_buf(),
            reason: reason.into(),
        }
    }

    pub(crate) fn operational(
        operation: &'static str,
        path: impl AsRef<Path>,
        source: std::io::Error,
    ) -> Self {
        Self::Operational {
            operation,
            path: path.as_ref().to_path_buf(),
            source,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetGeneration {
    Missing,
    Existing {
        identity: Arc<same_file::Handle>,
        content: Option<TargetContentGeneration>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetContentGeneration {
    length: u64,
    sha256: [u8; 32],
}

impl TargetGeneration {
    pub fn from_preflight_identity(identity: Option<Arc<same_file::Handle>>) -> Self {
        identity.map_or(Self::Missing, |identity| Self::Existing {
            identity,
            content: None,
        })
    }

    fn from_observed_identity(identity: Option<same_file::Handle>) -> Self {
        identity.map_or(Self::Missing, |identity| Self::Existing {
            identity: Arc::new(identity),
            content: None,
        })
    }

    pub fn pin_content(mut self, length: u64, sha256: [u8; 32]) -> Self {
        if let Self::Existing { content, .. } = &mut self {
            *content = Some(TargetContentGeneration { length, sha256 });
        }
        self
    }

    pub fn pinned_sha256(&self) -> Option<[u8; 32]> {
        self.content().map(|content| content.sha256)
    }

    pub fn matches_identity(&self, current: Option<&same_file::Handle>) -> bool {
        match (self, current) {
            (Self::Missing, None) => true,
            (Self::Existing { identity, .. }, Some(current)) => identity.as_ref() == current,
            (Self::Missing, Some(_)) | (Self::Existing { .. }, None) => false,
        }
    }

    fn identity(&self) -> Option<&same_file::Handle> {
        match self {
            Self::Missing => None,
            Self::Existing { identity, .. } => Some(identity.as_ref()),
        }
    }

    fn content(&self) -> Option<TargetContentGeneration> {
        match self {
            Self::Missing => None,
            Self::Existing { content, .. } => *content,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransactionEntryPlan {
    role: TransactionRole,
    operation: TransactionOperation,
    target: RelativeTarget,
    expected_generation: Option<TargetGeneration>,
}

impl TransactionEntryPlan {
    pub fn write(role: TransactionRole, target: RelativeTarget) -> Self {
        Self {
            role,
            operation: TransactionOperation::Write,
            target,
            expected_generation: None,
        }
    }

    pub fn delete_artifact(target: RelativeTarget) -> Self {
        Self {
            role: TransactionRole::Artifact,
            operation: TransactionOperation::Delete,
            target,
            expected_generation: None,
        }
    }

    pub fn expect_generation(mut self, generation: TargetGeneration) -> Self {
        self.expected_generation = Some(generation);
        self
    }

    pub fn target(&self) -> &RelativeTarget {
        &self.target
    }
}

#[derive(Debug, Clone)]
pub struct TransactionPlan {
    owner: GenerationOwner,
    entries: Vec<TransactionEntryPlan>,
    target_indices: HashMap<RelativeTarget, usize>,
}

impl TransactionPlan {
    pub fn unpinned(
        owner: GenerationOwner,
        entries: impl IntoIterator<Item = TransactionEntryPlan>,
    ) -> Result<Self, TransactionError> {
        owner.validate(Path::new(TRANSACTION_DIR_NAME))?;
        Self::normalize(owner, entries.into_iter().collect())
    }

    pub fn for_generation(
        owner: GenerationOwner,
        entries: impl IntoIterator<Item = TransactionEntryPlan>,
    ) -> Result<Self, TransactionError> {
        owner.validate(Path::new(TRANSACTION_DIR_NAME))?;
        let entries = entries.into_iter().collect::<Vec<_>>();
        if entries
            .iter()
            .any(|entry| entry.expected_generation.is_none())
        {
            return Err(TransactionError::invalid_state(
                Path::new(TRANSACTION_DIR_NAME),
                "every live transaction entry must carry its preflight target generation",
            ));
        }
        Self::normalize(owner, entries)
    }

    fn normalize(
        owner: GenerationOwner,
        entries: Vec<TransactionEntryPlan>,
    ) -> Result<Self, TransactionError> {
        let mut artifacts = entries
            .iter()
            .filter(|entry| entry.role == TransactionRole::Artifact)
            .cloned()
            .collect::<Vec<_>>();
        artifacts.sort_by(|left, right| left.target.cmp(&right.target));
        let manifests = entries
            .iter()
            .filter(|entry| entry.role == TransactionRole::Manifest)
            .cloned()
            .collect::<Vec<_>>();
        let documents = entries
            .iter()
            .filter(|entry| entry.role == TransactionRole::Document)
            .cloned()
            .collect::<Vec<_>>();
        let normalized = artifacts
            .into_iter()
            .chain(manifests)
            .chain(documents)
            .collect::<Vec<_>>();
        let journal_entries = normalized
            .iter()
            .map(|entry| JournalEntry {
                role: entry.role,
                operation: entry.operation,
                target: entry.target.clone(),
                prior: PriorState::Unknown,
                prior_mode: None,
                installed_identity: None,
            })
            .collect::<Vec<_>>();
        validate_entries(&journal_entries, Path::new(TRANSACTION_DIR_NAME))?;
        let target_indices = normalized
            .iter()
            .enumerate()
            .map(|(index, entry)| (entry.target.clone(), index))
            .collect();
        Ok(Self {
            owner,
            entries: normalized,
            target_indices,
        })
    }

    pub fn validate_pinned_backup_bytes(&self, max: Option<u64>) -> Result<(), TransactionError> {
        let mut total = 0u64;
        for entry in &self.entries {
            match entry.expected_generation.as_ref() {
                Some(TargetGeneration::Existing {
                    content: Some(content),
                    ..
                }) => {
                    total = total.checked_add(content.length).ok_or_else(|| {
                        TransactionError::invalid_state(
                            Path::new(TRANSACTION_DIR_NAME),
                            "transaction backup byte count overflowed",
                        )
                    })?;
                }
                Some(TargetGeneration::Existing { content: None, .. }) => {
                    return Err(TransactionError::invalid_state(
                        Path::new(TRANSACTION_DIR_NAME),
                        "content-pinned transaction backup is missing an approved byte count",
                    ));
                }
                Some(TargetGeneration::Missing) => {}
                None => {
                    return Err(TransactionError::invalid_state(
                        Path::new(TRANSACTION_DIR_NAME),
                        "transaction backup validation requires a preflight target generation",
                    ));
                }
            }
        }
        if let Some(max) = max
            && total > max
        {
            return Err(TransactionError::invalid_state(
                Path::new(TRANSACTION_DIR_NAME),
                format!(
                    "transaction backups require {total} bytes, exceeding the {max}-byte limit"
                ),
            ));
        }
        Ok(())
    }

    pub fn entries(&self) -> &[TransactionEntryPlan] {
        &self.entries
    }
}

pub struct LockedRecoveredRoot<O = NoopObserver> {
    context: RootContext<O>,
}

#[derive(Debug)]
pub enum PreparationError<E> {
    Transaction(TransactionError),
    Control(E),
}

impl<E> From<TransactionError> for PreparationError<E> {
    fn from(error: TransactionError) -> Self {
        Self::Transaction(error)
    }
}

impl PreparationError<std::convert::Infallible> {
    fn into_transaction_error(self) -> TransactionError {
        match self {
            Self::Transaction(error) => error,
            Self::Control(error) => match error {},
        }
    }
}

impl<O> std::fmt::Debug for LockedRecoveredRoot<O> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LockedRecoveredRoot")
            .field("root", &self.context.root)
            .finish_non_exhaustive()
    }
}

impl LockedRecoveredRoot<NoopObserver> {
    pub fn acquire_approved(
        approved: ApprovedTransactionRoot,
        recorder: &mut dyn RecoveryRecorder,
    ) -> Result<Self, TransactionError> {
        Self::acquire_approved_with_observer(approved, Some(recorder), NoopObserver)
    }

    pub fn acquire(root: impl AsRef<Path>) -> Result<Self, TransactionError> {
        Self::acquire_with_observer(root, NoopObserver)
    }
}

impl<O: TransactionObserver + Clone> LockedRecoveredRoot<O> {
    pub fn acquire_approved_with_observer(
        approved: ApprovedTransactionRoot,
        recorder: Option<&mut dyn RecoveryRecorder>,
        observer: O,
    ) -> Result<Self, TransactionError> {
        approved.verify().map_err(|error| {
            TransactionError::invalid_state(
                approved.path(),
                format!("approved transaction root failed verification: {error}"),
            )
        })?;
        let root = approved.path().to_path_buf();
        let context = RootContext::acquire_approved(&root, approved, observer)?;
        let context = recover_existing_transaction(context, recorder)?;
        Ok(Self { context })
    }

    pub fn acquire_with_observer(
        root: impl AsRef<Path>,
        observer: O,
    ) -> Result<Self, TransactionError> {
        let context = RootContext::acquire(root.as_ref(), observer)?;
        let context = recover_existing_transaction(context, None)?;
        Ok(Self { context })
    }

    pub fn begin(self, plan: TransactionPlan) -> Result<StagingTransaction<O>, TransactionError> {
        self.begin_with_checkpoint(plan, || Ok(()))
            .map_err(PreparationError::into_transaction_error)
    }

    /// Starts staging, checking for cancellation while verifying preflight generations.
    pub fn begin_with_checkpoint<E>(
        self,
        plan: TransactionPlan,
        mut checkpoint: impl FnMut() -> Result<(), E>,
    ) -> Result<StagingTransaction<O>, PreparationError<E>> {
        let mut checkpoint = || checkpoint().map_err(PreparationError::Control);
        checkpoint()?;
        self.context.verify_root_and_lock()?;
        let transaction_dir = self.context.root.join(TRANSACTION_DIR_NAME);
        match std::fs::symlink_metadata(&transaction_dir) {
            Ok(_) => {
                return Err(TransactionError::invalid_state(
                    &transaction_dir,
                    "a transaction directory exists after recovery",
                )
                .into());
            }
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(TransactionError::operational(
                    "inspect transaction directory",
                    &transaction_dir,
                    source,
                )
                .into());
            }
        }
        let TransactionPlan {
            owner,
            entries: planned_entries,
            target_indices,
        } = plan;
        let mut entries = Vec::with_capacity(planned_entries.len());
        let mut expected_generations = Vec::with_capacity(planned_entries.len());
        for entry in planned_entries {
            let TransactionEntryPlan {
                role,
                operation,
                target,
                expected_generation,
            } = entry;
            entries.push(JournalEntry {
                role,
                operation,
                target,
                prior: PriorState::Unknown,
                prior_mode: None,
                installed_identity: None,
            });
            expected_generations.push(expected_generation);
        }
        let state = JournalState {
            id: transaction_id(&self.context.root),
            owner,
            sequence: 0,
            phase: JournalPhase::Staging,
            next_index: 0,
            entries,
        };
        validate_journal_capacity(&state, &transaction_dir)?;

        self.context
            .create_transaction_directory(&transaction_dir)?;
        #[cfg(unix)]
        let transaction_identity = Arc::new({
            let transaction_fd = self.context.open_directory_within_root(&transaction_dir)?;
            same_file::Handle::from_file(transaction_fd).map_err(|source| {
                TransactionError::operational(
                    "inspect transaction directory identity",
                    &transaction_dir,
                    source,
                )
            })?
        });
        #[cfg(not(unix))]
        let transaction_identity = Arc::new(
            same_file::Handle::from_path(&transaction_dir).map_err(|source| {
                TransactionError::operational(
                    "inspect transaction directory identity",
                    &transaction_dir,
                    source,
                )
            })?,
        );
        let transaction_metadata =
            verify_private_directory(&transaction_dir, &transaction_identity)?;
        self.context
            .verify_transaction_filesystem(&transaction_dir, &transaction_metadata)?;
        let entry_count = state.entries.len();
        let stage_digests = Arc::new((0..entry_count).map(|_| OnceLock::new()).collect());
        let mut working = WorkingTransaction {
            context: self.context,
            transaction_dir,
            transaction_identity,
            state,
            active_slot: None,
            expected_generations,
            stage_digests,
            backup_digests: (0..entry_count).map(|_| None).collect(),
        };
        match working
            .validate_target_set(&mut checkpoint)
            .and_then(|()| checkpoint())
        {
            Err(PreparationError::Control(error)) => {
                working.cleanup()?;
                return Err(PreparationError::Control(error));
            }
            result => result?,
        }
        working.persist()?;
        let issued = vec![false; working.state.entries.len()];
        Ok(StagingTransaction {
            working,
            target_indices,
            issued,
            outstanding_slots: Arc::new(AtomicUsize::new(0)),
        })
    }
}

fn validate_journal_capacity(
    state: &JournalState,
    evidence: &Path,
) -> Result<(), TransactionError> {
    let mut maximum = state.clone();
    maximum.sequence = u64::MAX;
    maximum.phase = JournalPhase::RollingBack;
    maximum.next_index = maximum.entries.len();
    for entry in &mut maximum.entries {
        maximize_entry_encoding(entry);
    }
    if maximum.encode(evidence)?.len() as u64 > MAX_STATE_BYTES {
        return Err(TransactionError::invalid_state(
            evidence,
            "transaction journal exceeds the hard state-size limit",
        ));
    }
    Ok(())
}

fn maximize_entry_encoding(entry: &mut JournalEntry) {
    entry.installed_identity = Some(FileIdentity::MAX_ENCODED);
    match entry.operation {
        TransactionOperation::Write => {
            entry.prior = PriorState::Missing;
            entry.prior_mode = None;
        }
        TransactionOperation::Delete => {
            entry.prior = PriorState::Present;
            entry.prior_mode = cfg!(unix).then_some(0o777);
        }
    }
}

pub struct StagingTransaction<O = NoopObserver> {
    working: WorkingTransaction<O>,
    target_indices: HashMap<RelativeTarget, usize>,
    issued: Vec<bool>,
    outstanding_slots: Arc<AtomicUsize>,
}

impl<O: TransactionObserver + Clone> StagingTransaction<O> {
    pub fn transaction_id(&self) -> &str {
        &self.working.state.id
    }

    /// Returns the SHA-256 computed while writing the completed stage for `target`.
    pub fn staged_sha256(&self, target: &RelativeTarget) -> Result<[u8; 32], TransactionError> {
        self.staged_content(target).map(|(sha256, _)| sha256)
    }

    /// Returns the SHA-256 and byte length recorded while staging `target`.
    pub fn staged_content(
        &self,
        target: &RelativeTarget,
    ) -> Result<([u8; 32], u64), TransactionError> {
        self.target_indices
            .get(target)
            .and_then(|&index| self.working.stage_digests[index].get())
            .map(|digest| (digest.sha256, digest.len))
            .ok_or_else(|| {
                TransactionError::invalid_state(
                    &self.working.transaction_dir,
                    "attempted to read the digest of an unstaged transaction target",
                )
            })
    }

    pub fn stage_bytes(
        &mut self,
        target: &RelativeTarget,
        bytes: &[u8],
    ) -> Result<(), TransactionError> {
        self.stage_slot(target)?.write_bytes(bytes)
    }

    pub fn stage_slot(
        &mut self,
        target: &RelativeTarget,
    ) -> Result<StageSlot<O>, TransactionError> {
        self.working.context.observer.on_stage_lookup();
        let index = self.target_indices.get(target).copied().ok_or_else(|| {
            TransactionError::invalid_state(
                &self.working.transaction_dir,
                "attempted to stage a target outside the transaction plan",
            )
        })?;
        if self.working.state.entries[index].operation != TransactionOperation::Write {
            return Err(TransactionError::invalid_state(
                &self.working.transaction_dir,
                "attempted to stage a delete entry",
            ));
        }
        if self.issued[index] {
            return Err(TransactionError::invalid_state(
                &self.working.transaction_dir,
                "attempted to issue a transaction stage slot more than once",
            ));
        }
        self.working.verify_owned_state()?;
        self.working.checkpoint(Checkpoint::StageBefore { index })?;
        self.working
            .verify_internal_missing(&self.working.stage_path(index))?;
        self.issued[index] = true;
        self.outstanding_slots.fetch_add(1, Ordering::Release);
        Ok(StageSlot {
            index,
            path: self.working.stage_path(index),
            transaction_dir: self.working.transaction_dir.clone(),
            transaction_identity: Arc::clone(&self.working.transaction_identity),
            _lock_file: Arc::clone(&self.working.context._lock_file),
            observer: self.working.context.observer.clone(),
            outstanding_slots: Arc::clone(&self.outstanding_slots),
            stage_digests: Arc::clone(&self.working.stage_digests),
        })
    }

    pub fn ready(self) -> Result<ReadyTransaction<O>, TransactionError> {
        self.ready_with_checkpoint(|| Ok(()))
            .map_err(PreparationError::into_transaction_error)
    }

    /// Prepares backups cooperatively. A control error discards staging and backups before
    /// returning. The checkpoint is never invoked once the publishing transition starts.
    pub fn ready_with_checkpoint<E>(
        mut self,
        mut checkpoint: impl FnMut() -> Result<(), E>,
    ) -> Result<ReadyTransaction<O>, PreparationError<E>> {
        self.verify_no_outstanding_slots()?;
        let mut checkpoint = || checkpoint().map_err(PreparationError::Control);
        let prior_generations = match self.prepare_backups(&mut checkpoint) {
            Err(PreparationError::Control(error)) => {
                self.abort()?;
                return Err(PreparationError::Control(error));
            }
            result => result?,
        };
        self.working.state.phase = JournalPhase::Publishing;
        self.working.state.next_index = 0;
        self.working.persist()?;
        Ok(ReadyTransaction {
            working: self.working,
            prior_generations,
        })
    }

    fn prepare_backups<E: From<TransactionError>>(
        &mut self,
        checkpoint: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<Vec<TargetGeneration>, E> {
        checkpoint()?;
        self.working.verify_owned_state()?;
        for (index, entry) in self.working.state.entries.iter().enumerate() {
            checkpoint()?;
            let stage = self.working.stage_path(index);
            match entry.operation {
                TransactionOperation::Write => {
                    self.working.verify_internal_regular(&stage)?;
                }
                TransactionOperation::Delete => {
                    self.working.verify_internal_missing(&stage)?;
                }
            }
        }
        // Batch the directory fsync once for all staged files before entering BackingUp.
        sync_directory(&self.working.transaction_dir)?;
        self.working.state.phase = JournalPhase::BackingUp;
        self.working.persist()?;
        let mut prior = Vec::with_capacity(self.working.state.entries.len());
        let mut prior_generations = Vec::with_capacity(self.working.state.entries.len());
        let mut backed_up_any = false;
        for index in 0..self.working.state.entries.len() {
            checkpoint()?;
            let target = self.working.target_path(index)?;
            let observed_identity = self.working.inspect_target_identity(&target)?;
            if let Some(expected) = &self.working.expected_generations[index]
                && !expected.matches_identity(observed_identity.as_ref())
            {
                return Err(TransactionError::invalid_state(
                    &self.working.transaction_dir,
                    format!(
                        "publication target changed after local preflight approval: {target:?}"
                    ),
                )
                .into());
            }
            let retained_generation = self.working.expected_generations[index]
                .take()
                .unwrap_or_else(|| TargetGeneration::from_observed_identity(observed_identity));
            match &retained_generation {
                TargetGeneration::Missing => {
                    prior.push((PriorState::Missing, None));
                    self.working
                        .verify_internal_missing(&self.working.backup_path(index))?;
                }
                TargetGeneration::Existing { .. } => {
                    let backup = self.working.backup_path(index);
                    let (prior_mode, backup_digest) = copy_regular_to_private(
                        &self.working,
                        &target,
                        &backup,
                        &retained_generation,
                        checkpoint,
                    )?;
                    self.working.backup_digests[index] = Some(backup_digest);
                    backed_up_any = true;
                    prior.push((PriorState::Present, prior_mode));
                }
            }
            prior_generations.push(retained_generation);
        }
        if backed_up_any {
            sync_directory(&self.working.transaction_dir)?;
        }
        for (entry, (prior, prior_mode)) in self.working.state.entries.iter_mut().zip(prior) {
            entry.prior = prior;
            entry.prior_mode = prior_mode;
        }
        self.working.validate_recovery_files(true)?;
        for (index, generation) in prior_generations.iter().enumerate() {
            checkpoint()?;
            let target = self.working.target_path(index)?;
            let reason = "publication target changed while backups were prepared";
            let backup = &self.working.backup_digests[index];
            let expected = match backup {
                Some(backup) => generation.clone().pin_content(backup.len, backup.sha256),
                None => generation.clone(),
            };
            self.working
                .verify_target_generation_with_checkpoint(&target, &expected, reason, checkpoint)?;
            if backup.is_some() {
                let metadata = std::fs::symlink_metadata(&target).map_err(|source| {
                    TransactionError::operational(
                        "inspect publication target permissions",
                        &target,
                        source,
                    )
                })?;
                if ordinary_file_mode(&target, &metadata)?
                    != self.working.state.entries[index].prior_mode
                {
                    return Err(TransactionError::invalid_state(
                        &self.working.transaction_dir,
                        format!("{reason}: permissions changed at {target:?}"),
                    )
                    .into());
                }
            }
        }
        checkpoint()?;
        Ok(prior_generations)
    }

    pub fn abort(self) -> Result<LockedRecoveredRoot<O>, TransactionError> {
        self.verify_no_outstanding_slots()?;
        let mut working = self.working;
        working.validate_recovery_files(false)?;
        working.cleanup()?;
        Ok(LockedRecoveredRoot {
            context: working.context,
        })
    }

    fn verify_no_outstanding_slots(&self) -> Result<(), TransactionError> {
        let outstanding = self.outstanding_slots.load(Ordering::Acquire);
        if outstanding != 0 {
            return Err(TransactionError::invalid_state(
                &self.working.transaction_dir,
                format!(
                    "cannot finalize transaction while {outstanding} stage slot(s) are still active"
                ),
            ));
        }
        Ok(())
    }
}

pub struct StageSlot<O = NoopObserver> {
    index: usize,
    path: PathBuf,
    transaction_dir: PathBuf,
    transaction_identity: Arc<same_file::Handle>,
    _lock_file: Arc<File>,
    observer: O,
    outstanding_slots: Arc<AtomicUsize>,
    stage_digests: Arc<Vec<OnceLock<CachedFileDigest>>>,
}

impl<O: TransactionObserver> StageSlot<O> {
    pub fn write_bytes(self, bytes: &[u8]) -> Result<(), TransactionError> {
        match self.write_bytes_with_checkpoint(bytes, || Ok::<(), std::convert::Infallible>(())) {
            Ok(()) => Ok(()),
            Err(StageWriteError::Transaction(error)) => Err(error),
            Err(StageWriteError::Control(error)) => match error {},
        }
    }

    pub fn write_bytes_with_checkpoint<E>(
        self,
        bytes: &[u8],
        mut checkpoint: impl FnMut() -> Result<(), E>,
    ) -> Result<(), StageWriteError<E>> {
        verify_private_directory(&self.transaction_dir, &self.transaction_identity)?;
        #[cfg(unix)]
        let mut file = create_private_file_in_dir(
            self.transaction_identity.as_file(),
            std::ffi::OsStr::new(&stage_name(self.index)),
            &self.path,
        )?;
        #[cfg(not(unix))]
        let mut file = create_private_file(&self.path)?;
        let mut hasher = Sha256::new();
        for chunk in bytes.chunks(IO_CHUNK_BYTES) {
            checkpoint().map_err(StageWriteError::Control)?;
            file.write_all(chunk).map_err(|source| {
                StageWriteError::Transaction(TransactionError::operational(
                    "write transaction stage",
                    &self.path,
                    source,
                ))
            })?;
            hasher.update(chunk);
        }
        checkpoint().map_err(StageWriteError::Control)?;
        file.sync_all().map_err(|source| {
            StageWriteError::Transaction(TransactionError::operational(
                "sync transaction stage",
                &self.path,
                source,
            ))
        })?;
        let identity = same_file::Handle::from_file(file).map_err(|source| {
            StageWriteError::Transaction(TransactionError::operational(
                "inspect transaction stage identity",
                &self.path,
                source,
            ))
        })?;
        let sha256: [u8; 32] = hasher.finalize().into();
        let _ = self.stage_digests[self.index].set(CachedFileDigest {
            identity,
            len: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            sha256,
        });
        self.observer
            .on_checkpoint(Checkpoint::StageAfter { index: self.index })
            .map_err(|source| {
                StageWriteError::Transaction(TransactionError::operational(
                    "run transaction checkpoint",
                    &self.transaction_dir,
                    source,
                ))
            })?;
        Ok(())
    }
}

#[derive(Debug)]
pub enum StageWriteError<E> {
    Transaction(TransactionError),
    Control(E),
}

impl<E> From<TransactionError> for StageWriteError<E> {
    fn from(error: TransactionError) -> Self {
        Self::Transaction(error)
    }
}

impl<O> Drop for StageSlot<O> {
    fn drop(&mut self) {
        let previous = self.outstanding_slots.fetch_sub(1, Ordering::Release);
        debug_assert!(previous > 0, "stage slot accounting underflow");
    }
}

pub struct ReadyTransaction<O = NoopObserver> {
    working: WorkingTransaction<O>,
    prior_generations: Vec<TargetGeneration>,
}

#[derive(Debug, thiserror::Error)]
pub enum CommitError<E> {
    #[error(transparent)]
    Transaction(#[from] TransactionError),
    #[error("commit-point precondition failed: {0}")]
    Verification(E),
}

impl<O> ReadyTransaction<O> {
    pub fn with_observer<O2: TransactionObserver + Clone>(
        self,
        observer: O2,
    ) -> ReadyTransaction<O2> {
        ReadyTransaction {
            working: self.working.with_observer(observer),
            prior_generations: self.prior_generations,
        }
    }
}

impl<O: TransactionObserver + Clone> ReadyTransaction<O> {
    pub fn commit(self) -> Result<(), TransactionError> {
        self.commit_with_precommit_validation(&mut || Ok(()))
    }

    pub fn commit_with_precommit_validation(
        self,
        validate: &mut dyn FnMut() -> std::result::Result<(), String>,
    ) -> Result<(), TransactionError> {
        let root = self.working.context.root.clone();
        let evidence = self.working.transaction_dir.clone();
        self.commit_with_verification(validate)
            .map_err(|error| match error {
                CommitError::Transaction(error) => error,
                CommitError::Verification(reason) => TransactionError::CommitRolledBack {
                    root,
                    reason: TransactionError::invalid_state(
                        evidence,
                        format!("commit-point precondition failed: {reason}"),
                    )
                    .to_string(),
                },
            })
    }

    /// Commits after verifying the input generation at the commit point. A failed verification
    /// returns the original error when rollback and cleanup succeed. Incomplete rollback or
    /// cleanup takes precedence and reports the retained transaction evidence.
    pub fn commit_with_verification<E: std::fmt::Display>(
        mut self,
        verify: &mut dyn FnMut() -> Result<(), E>,
    ) -> Result<(), CommitError<E>> {
        self.verify_initial_old_generations()?;

        let publication_result = self.publish_all(verify);
        if let Err(commit_error) = publication_result {
            return self.rollback_after_commit_failure(commit_error);
        }

        let final_generation = self.working.classify_all();
        match final_generation {
            Ok(generations) if generations.iter().all(|generation| generation.is_new()) => {}
            Ok(_) => {
                let source = TransactionError::recovery(
                    &self.working.transaction_dir,
                    "publication targets changed before the committed marker was written",
                );
                return self.rollback_after_commit_failure(source.into());
            }
            Err(source) => return self.rollback_after_commit_failure(source.into()),
        }

        self.working.state.phase = JournalPhase::Committed;
        self.working.state.next_index = self.working.state.entries.len();
        if let Err(commit_marker_error) = self.working.persist() {
            return Err(TransactionError::Recovery {
                evidence: self.working.transaction_dir.clone(),
                reason: format!(
                    "all targets, including the commit point, contain the new generation, but the committed marker could not be persisted: {commit_marker_error}"
                ),
            }.into());
        }
        if let Err(cleanup_error) = self.working.cleanup() {
            return Err(TransactionError::Recovery {
                evidence: self.working.transaction_dir.clone(),
                reason: format!(
                    "new generation is committed, but recovery cleanup failed: {cleanup_error}"
                ),
            }
            .into());
        }
        Ok(())
    }

    fn verify_initial_old_generations(&self) -> Result<(), TransactionError> {
        self.working.validate_recovery_files(true)?;
        for index in 0..self.working.state.entries.len() {
            let generation = self.working.verify_and_classify_entry(
                index,
                Some(&self.prior_generations[index]),
                "publication target generation changed before commit",
            )?;
            if !generation.is_old() {
                return Err(TransactionError::invalid_state(
                    &self.working.transaction_dir,
                    "publication targets no longer match the backed-up generation",
                ));
            }
        }
        Ok(())
    }

    fn publish_all<E>(
        &mut self,
        verify: &mut dyn FnMut() -> Result<(), E>,
    ) -> Result<(), CommitError<E>> {
        // Intermediate entries observe only their own live evidence and prior generation.
        // Unrelated persistent conflicts can fail later, after more prefix writes; transient
        // conflicts repaired before the next selected observation can go undetected.
        // Success/error outcomes, first diagnostics and rollback extent can therefore
        // differ from the previous schedule for arbitrary concurrent writers.
        let entry_count = self.working.state.entries.len();
        let mut dirty_dirs = BTreeSet::new();
        for index in self.working.state.next_index..entry_count {
            let is_commit_point = index + 1 == entry_count;
            self.working
                .checkpoint(Checkpoint::CommitBefore { index })?;
            if is_commit_point {
                sync_dirty_directories(&mut dirty_dirs)?;
                verify().map_err(CommitError::Verification)?;
                // Observe the complete prefix after the callback and before touching the
                // final document (or manifest/receipt when there is no document).
                self.working.verify_publication_frontier(index)?;
                if entry_count > 1 && self.working.state.next_index > 0 {
                    self.working.persist()?;
                }
            }
            let prior_generation = self.prior_generations[index].clone();
            self.working.publish_entry(
                index,
                &prior_generation,
                is_commit_point,
                &mut dirty_dirs,
            )?;
            self.working.checkpoint(Checkpoint::CommitAfter { index })?;
            self.working.state.next_index = index + 1;
        }
        sync_dirty_directories(&mut dirty_dirs)?;
        Ok(())
    }

    fn rollback_after_commit_failure<E: std::fmt::Display>(
        mut self,
        commit_error: CommitError<E>,
    ) -> Result<(), CommitError<E>> {
        self.working.state.phase = JournalPhase::RollingBack;
        if let Err(source) = self.working.persist() {
            return Err(self.working.publication_failure(
                format!(
                    "commit failed ({commit_error}); rollback state could not be persisted: {source}"
                ),
                true,
            ).into());
        }
        let rollback_errors = self.working.rollback_all_best_effort(None);
        let rollback_reason = if rollback_errors.is_empty() {
            format!("commit failed ({commit_error})")
        } else {
            format!(
                "commit failed ({commit_error}); rollback failures: {}",
                rollback_errors.join("; ")
            )
        };
        match self.working.generation_disposition() {
            Ok(GenerationDisposition::Old) => {}
            Ok(GenerationDisposition::New) => {
                return Err(TransactionError::recovery(
                    &self.working.transaction_dir,
                    format!("{rollback_reason}; all final targets still match the new generation"),
                )
                .into());
            }
            Ok(GenerationDisposition::MixedOrUnknown) | Err(_) => {
                return Err(TransactionError::PartialPublication {
                    evidence: self.working.transaction_dir.clone(),
                    reason: rollback_reason,
                }
                .into());
            }
        }
        self.working.state.phase = JournalPhase::RolledBack;
        self.working.state.next_index = 0;
        if let Err(source) = self.working.persist() {
            return Err(TransactionError::Recovery {
                evidence: self.working.transaction_dir.clone(),
                reason: format!(
                    "{rollback_reason}; the old generation was restored but the rolled-back marker could not be persisted: {source}"
                ),
            }.into());
        }
        if let Err(source) = self.working.cleanup() {
            return Err(TransactionError::Recovery {
                evidence: self.working.transaction_dir.clone(),
                reason: format!(
                    "{rollback_reason}; the old generation was restored but cleanup failed: {source}"
                ),
            }.into());
        }
        Err(match commit_error {
            CommitError::Transaction(error) => TransactionError::CommitRolledBack {
                root: self.working.context.root.clone(),
                reason: error.to_string(),
            }
            .into(),
            error @ CommitError::Verification(_) => error,
        })
    }
}

struct RootContext<O = NoopObserver> {
    root: PathBuf,
    root_identity: same_file::Handle,
    #[cfg(unix)]
    root_directory: File,
    lock_path: PathBuf,
    lock_identity: same_file::Handle,
    _lock_file: Arc<File>,
    #[cfg(unix)]
    root_device: u64,
    #[cfg(windows)]
    root_filesystem: FileSystemIdentity,
    approved_root: Option<ApprovedTransactionRoot>,
    observer: O,
}

impl<O> RootContext<O> {
    fn with_observer<O2: TransactionObserver + Clone>(self, observer: O2) -> RootContext<O2> {
        RootContext {
            root: self.root,
            root_identity: self.root_identity,
            #[cfg(unix)]
            root_directory: self.root_directory,
            lock_path: self.lock_path,
            lock_identity: self.lock_identity,
            _lock_file: self._lock_file,
            #[cfg(unix)]
            root_device: self.root_device,
            #[cfg(windows)]
            root_filesystem: self.root_filesystem,
            approved_root: self.approved_root,
            observer,
        }
    }
}

impl<O: TransactionObserver + Clone> RootContext<O> {
    fn acquire(root: &Path, observer: O) -> Result<Self, TransactionError> {
        Self::acquire_inner(root, None, observer)
    }

    fn acquire_approved(
        root: &Path,
        approved_root: ApprovedTransactionRoot,
        observer: O,
    ) -> Result<Self, TransactionError> {
        Self::acquire_inner(root, Some(approved_root), observer)
    }

    fn acquire_inner(
        root: &Path,
        approved_root: Option<ApprovedTransactionRoot>,
        observer: O,
    ) -> Result<Self, TransactionError> {
        let root = std::fs::canonicalize(root).map_err(|source| {
            TransactionError::operational("canonicalize transaction root", root, source)
        })?;
        let root_metadata = std::fs::symlink_metadata(&root).map_err(|source| {
            TransactionError::operational("inspect transaction root", &root, source)
        })?;
        if !root_metadata.file_type().is_dir() {
            return Err(TransactionError::invalid_state(
                &root,
                "canonical transaction root is not a directory",
            ));
        }
        #[cfg(unix)]
        let root_directory =
            open_directory_nofollow(&root, "open transaction root", &root, || {
                "canonical transaction root is a symlink or non-directory".to_owned()
            })?;
        #[cfg(unix)]
        let root_device = {
            use std::os::unix::fs::MetadataExt;
            root_directory
                .metadata()
                .map_err(|source| {
                    TransactionError::operational("inspect transaction root", &root, source)
                })?
                .dev()
        };
        #[cfg(unix)]
        let root_identity =
            same_file::Handle::from_file(root_directory.try_clone().map_err(|source| {
                TransactionError::operational("clone transaction root handle", &root, source)
            })?)
            .map_err(|source| {
                TransactionError::operational("inspect transaction root identity", &root, source)
            })?;
        #[cfg(not(unix))]
        let root_identity = same_file::Handle::from_path(&root).map_err(|source| {
            TransactionError::operational("inspect transaction root identity", &root, source)
        })?;
        #[cfg(windows)]
        let root_filesystem = windows_path_filesystem_identity(&root).map_err(|source| {
            TransactionError::operational("inspect transaction root filesystem", &root, source)
        })?;
        let lock_path = root.join(LOCK_FILE_NAME);
        #[cfg(unix)]
        let (lock_file, created) = open_stable_lock_file(&root_directory, &lock_path)?;
        #[cfg(not(unix))]
        let (lock_file, created) = open_stable_lock_file(&lock_path)?;
        let lock_identity =
            same_file::Handle::from_file(lock_file.try_clone().map_err(|source| {
                TransactionError::operational("clone transaction lock handle", &lock_path, source)
            })?)
            .map_err(|source| {
                TransactionError::operational("inspect transaction lock handle", &lock_path, source)
            })?;
        #[cfg(not(unix))]
        {
            let path_identity = same_file::Handle::from_path(&lock_path).map_err(|source| {
                TransactionError::operational(
                    "inspect transaction lock identity",
                    &lock_path,
                    source,
                )
            })?;
            if lock_identity != path_identity {
                return Err(TransactionError::invalid_state(
                    &lock_path,
                    "transaction lock identity changed while it was opened",
                ));
            }
        }
        match lock_file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(TransactionError::Contended { lock_path });
            }
            Err(TryLockError::Error(source)) => {
                return Err(TransactionError::operational(
                    "acquire transaction lock",
                    &lock_path,
                    source,
                ));
            }
        }
        if created {
            lock_file.sync_all().map_err(|source| {
                TransactionError::operational("sync transaction lock", &lock_path, source)
            })?;
            sync_directory(&root)?;
        }
        let context = Self {
            root,
            root_identity,
            #[cfg(unix)]
            root_directory,
            lock_path,
            lock_identity,
            _lock_file: Arc::new(lock_file),
            #[cfg(unix)]
            root_device,
            #[cfg(windows)]
            root_filesystem,
            approved_root,
            observer,
        };
        context.verify_root_and_lock()?;
        Ok(context)
    }

    fn verify_root_and_lock(&self) -> Result<(), TransactionError> {
        if let Some(approved) = &self.approved_root {
            approved.verify().map_err(|error| {
                TransactionError::invalid_state(
                    approved.path(),
                    format!("approved transaction root identity changed: {error}"),
                )
            })?;
        }
        let root_metadata = std::fs::symlink_metadata(&self.root).map_err(|source| {
            TransactionError::operational("reinspect transaction root", &self.root, source)
        })?;
        if !root_metadata.file_type().is_dir() {
            return Err(TransactionError::invalid_state(
                &self.root,
                "transaction root became a symlink or non-directory",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if root_metadata.dev() != self.root_identity.dev()
                || root_metadata.ino() != self.root_identity.ino()
            {
                return Err(TransactionError::invalid_state(
                    &self.root,
                    "transaction root identity changed",
                ));
            }
        }
        #[cfg(not(unix))]
        {
            let current_root = same_file::Handle::from_path(&self.root).map_err(|source| {
                TransactionError::operational(
                    "reinspect transaction root identity",
                    &self.root,
                    source,
                )
            })?;
            if current_root != self.root_identity {
                return Err(TransactionError::invalid_state(
                    &self.root,
                    "transaction root identity changed",
                ));
            }
        }
        let lock_metadata = std::fs::symlink_metadata(&self.lock_path).map_err(|source| {
            TransactionError::operational("reinspect transaction lock", &self.lock_path, source)
        })?;
        if !lock_metadata.file_type().is_file() {
            return Err(TransactionError::invalid_state(
                &self.lock_path,
                "transaction lock became a symlink or non-regular file",
            ));
        }
        verify_private_file_mode(&self.lock_path, &lock_metadata)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if lock_metadata.dev() != self.lock_identity.dev()
                || lock_metadata.ino() != self.lock_identity.ino()
            {
                return Err(TransactionError::invalid_state(
                    &self.lock_path,
                    "transaction lock identity changed",
                ));
            }
        }
        #[cfg(not(unix))]
        {
            let current_lock = same_file::Handle::from_path(&self.lock_path).map_err(|source| {
                TransactionError::operational(
                    "reinspect transaction lock identity",
                    &self.lock_path,
                    source,
                )
            })?;
            if current_lock != self.lock_identity {
                return Err(TransactionError::invalid_state(
                    &self.lock_path,
                    "transaction lock identity changed",
                ));
            }
        }
        Ok(())
    }

    fn verify_transaction_filesystem(
        &self,
        path: &Path,
        _metadata: &std::fs::Metadata,
    ) -> Result<(), TransactionError> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if _metadata.dev() != self.root_device {
                return Err(TransactionError::invalid_state(
                    path,
                    "transaction-owned directory crosses a nested filesystem",
                ));
            }
        }
        #[cfg(windows)]
        {
            let filesystem = windows_path_filesystem_identity(path).map_err(|source| {
                TransactionError::operational(
                    "inspect transaction directory filesystem",
                    path,
                    source,
                )
            })?;
            if filesystem != self.root_filesystem {
                return Err(TransactionError::invalid_state(
                    path,
                    "transaction-owned directory crosses a nested filesystem",
                ));
            }
        }
        if let Some(approved) = &self.approved_root {
            approved.verify_same_filesystem(path).map_err(|error| {
                TransactionError::invalid_state(
                    path,
                    format!("transaction-owned directory filesystem changed: {error}"),
                )
            })?;
        }
        Ok(())
    }

    #[cfg(unix)]
    fn open_relative_parent(
        &self,
        path: &Path,
    ) -> Result<(File, std::ffi::OsString), TransactionError> {
        use rustix::fs::{Mode, OFlags, openat};
        use std::os::unix::fs::MetadataExt;

        let relative = path.strip_prefix(&self.root).map_err(|_| {
            TransactionError::invalid_state(
                &self.root,
                format!("transaction path escapes the pinned root: {path:?}"),
            )
        })?;
        let mut components = relative
            .components()
            .map(|component| match component {
                std::path::Component::Normal(value) => Ok(value.to_os_string()),
                _ => Err(TransactionError::invalid_state(
                    &self.root,
                    format!("transaction path has a forbidden component: {path:?}"),
                )),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let name = components.pop().ok_or_else(|| {
            TransactionError::invalid_state(
                &self.root,
                format!("transaction path has no file name: {path:?}"),
            )
        })?;
        let mut parent = self.root_directory.try_clone().map_err(|source| {
            TransactionError::operational("clone pinned transaction root", &self.root, source)
        })?;
        for component in components {
            let child = match openat(
                &parent,
                &component,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            ) {
                Ok(child) => File::from(child),
                Err(errno)
                    if is_nofollow_symlink_errno(errno) || errno == rustix::io::Errno::NOTDIR =>
                {
                    return Err(TransactionError::invalid_state(
                        &self.root,
                        format!(
                            "transaction ancestor directory is a symlink or non-directory: {path:?}"
                        ),
                    ));
                }
                Err(source) => {
                    return Err(TransactionError::operational(
                        "open transaction path below pinned root",
                        path,
                        std::io::Error::from_raw_os_error(source.raw_os_error()),
                    ));
                }
            };
            let child_metadata = child.metadata().map_err(|source| {
                TransactionError::operational(
                    "inspect transaction ancestor below pinned root",
                    path,
                    source,
                )
            })?;
            if child_metadata.dev() != self.root_device {
                return Err(TransactionError::invalid_state(
                    &self.root,
                    format!("transaction path crosses a nested filesystem: {path:?}"),
                ));
            }
            parent = child;
        }
        Ok((parent, name))
    }

    fn create_transaction_directory(&self, transaction_dir: &Path) -> Result<(), TransactionError> {
        #[cfg(unix)]
        {
            rustix::fs::mkdirat(
                &self.root_directory,
                TRANSACTION_DIR_NAME,
                rustix::fs::Mode::from_bits_truncate(0o700),
            )
            .map_err(|source| {
                TransactionError::operational(
                    "create transaction directory",
                    transaction_dir,
                    std::io::Error::from_raw_os_error(source.raw_os_error()),
                )
            })?;
            self.root_directory.sync_all().map_err(|source| {
                TransactionError::operational("sync directory", &self.root, source)
            })
        }
        #[cfg(not(unix))]
        {
            create_private_directory(transaction_dir)?;
            sync_directory(&self.root)
        }
    }

    #[cfg(unix)]
    fn open_directory_within_root(&self, path: &Path) -> Result<File, TransactionError> {
        use rustix::fs::{Mode, OFlags, openat};

        if path == self.root {
            return self.root_directory.try_clone().map_err(|source| {
                TransactionError::operational("clone pinned transaction root", &self.root, source)
            });
        }
        let (parent, name) = self.open_relative_parent(path)?;
        match openat(
            &parent,
            &name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => Ok(File::from(fd)),
            Err(errno)
                if is_nofollow_symlink_errno(errno) || errno == rustix::io::Errno::NOTDIR =>
            {
                Err(TransactionError::invalid_state(
                    path,
                    format!("transaction directory is a symlink or non-directory: {path:?}"),
                ))
            }
            Err(errno) => Err(TransactionError::operational(
                "open transaction directory below pinned root",
                path,
                std::io::Error::from_raw_os_error(errno.raw_os_error()),
            )),
        }
    }

    #[cfg(unix)]
    fn open_regular_within_root(
        &self,
        path: &Path,
        evidence: &Path,
        operation: &'static str,
        non_regular_reason: impl FnOnce() -> String,
    ) -> Result<File, TransactionError> {
        let (parent, name) = self.open_relative_parent(path)?;
        open_regular_at(
            &parent,
            &name,
            path,
            evidence,
            rustix::fs::OFlags::RDONLY,
            operation,
            non_regular_reason,
        )
    }

    fn open_verified_regular_within_root(
        &self,
        path: &Path,
        evidence: &Path,
    ) -> Result<File, TransactionError> {
        #[cfg(unix)]
        {
            let file =
                self.open_regular_within_root(path, evidence, "open regular file", || {
                    format!("expected a regular file without symlink traversal: {path:?}")
                })?;
            verify_open_regular_identity(path, &file, "regular transaction file")?;
            Ok(file)
        }
        #[cfg(not(unix))]
        {
            open_verified_regular(path, evidence)
        }
    }

    fn promote_pending_journal_within_root(
        &self,
        transaction_dir: &Path,
        target_slot: StateSlot,
    ) -> Result<(), TransactionError> {
        #[cfg(unix)]
        {
            let dir_fd = self.open_directory_within_root(transaction_dir)?;
            promote_pending_journal_in_dir(&dir_fd, transaction_dir, target_slot)
        }
        #[cfg(not(unix))]
        {
            promote_pending_journal(transaction_dir, target_slot)
        }
    }

    #[cfg(unix)]
    fn install_within_root(
        &self,
        source: &Path,
        target: &Path,
        install: TargetInstall,
        operation: &'static str,
        sync_now: bool,
        dirty_dirs: Option<&mut BTreeSet<PathBuf>>,
    ) -> Result<(), TransactionError> {
        let (source_parent, source_name) = self.open_relative_parent(source)?;
        let (target_parent, target_name) = self.open_relative_parent(target)?;
        match install {
            TargetInstall::Replace => {
                rustix::fs::renameat(&source_parent, &source_name, &target_parent, &target_name)
            }
            TargetInstall::NoClobber => {
                install_no_clobber(&source_parent, &source_name, &target_parent, &target_name)
            }
        }
        .map_err(|error| {
            install.error(
                source,
                target,
                operation,
                std::io::Error::from_raw_os_error(error.raw_os_error()),
            )
        })?;
        if sync_now {
            target_parent.sync_all().map_err(|source| {
                TransactionError::operational("sync publication target directory", target, source)
            })?;
            source_parent.sync_all().map_err(|source_error| {
                TransactionError::operational(
                    "sync transaction source directory",
                    source,
                    source_error,
                )
            })?;
        } else if let Some(dirty_dirs) = dirty_dirs {
            if let Some(parent) = target.parent() {
                dirty_dirs.insert(parent.to_path_buf());
            }
            if let Some(parent) = source.parent() {
                dirty_dirs.insert(parent.to_path_buf());
            }
        }
        Ok(())
    }

    #[cfg(not(unix))]
    fn install_within_root(
        &self,
        source: &Path,
        target: &Path,
        install: TargetInstall,
        operation: &'static str,
        sync_now: bool,
        dirty_dirs: Option<&mut BTreeSet<PathBuf>>,
    ) -> Result<(), TransactionError> {
        match install {
            TargetInstall::Replace => std::fs::rename(source, target),
            TargetInstall::NoClobber => install_no_clobber(source, target),
        }
        .map_err(|error| install.error(source, target, operation, error))?;
        if sync_now {
            if let Some(parent) = target.parent() {
                sync_directory(parent)?;
            }
            sync_directory(&self.root)?;
        } else if let Some(dirty_dirs) = dirty_dirs {
            if let Some(parent) = target.parent() {
                dirty_dirs.insert(parent.to_path_buf());
            }
            dirty_dirs.insert(self.root.clone());
        }
        Ok(())
    }

    #[cfg(unix)]
    fn remove_within_root(
        &self,
        path: &Path,
        operation: &'static str,
        sync_now: bool,
        dirty_dirs: Option<&mut BTreeSet<PathBuf>>,
    ) -> Result<(), TransactionError> {
        let (parent, name) = self.open_relative_parent(path)?;
        rustix::fs::unlinkat(&parent, &name, rustix::fs::AtFlags::empty()).map_err(|source| {
            TransactionError::operational(
                operation,
                path,
                std::io::Error::from_raw_os_error(source.raw_os_error()),
            )
        })?;
        if sync_now {
            parent.sync_all().map_err(|source| {
                TransactionError::operational("sync publication target directory", path, source)
            })?;
        } else if let Some(dirty_dirs) = dirty_dirs
            && let Some(parent) = path.parent()
        {
            dirty_dirs.insert(parent.to_path_buf());
        }
        Ok(())
    }

    #[cfg(not(unix))]
    fn remove_within_root(
        &self,
        path: &Path,
        operation: &'static str,
        sync_now: bool,
        dirty_dirs: Option<&mut BTreeSet<PathBuf>>,
    ) -> Result<(), TransactionError> {
        std::fs::remove_file(path)
            .map_err(|source| TransactionError::operational(operation, path, source))?;
        if sync_now {
            if let Some(parent) = path.parent() {
                sync_directory(parent)?;
            }
        } else if let Some(dirty_dirs) = dirty_dirs
            && let Some(parent) = path.parent()
        {
            dirty_dirs.insert(parent.to_path_buf());
        }
        Ok(())
    }

    #[cfg(unix)]
    fn remove_owned_regular_within_root_if_present(
        &self,
        evidence: &Path,
        path: &Path,
        sync_now: bool,
    ) -> Result<(), TransactionError> {
        use rustix::fs::{AtFlags, FileType, Mode, OFlags, openat, statat};

        let (parent, name) = self.open_relative_parent(path)?;
        let opened = match openat(
            &parent,
            &name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(opened) => opened,
            Err(source) if source == rustix::io::Errno::NOENT => return Ok(()),
            Err(source) if is_nofollow_symlink_errno(source) => {
                return Err(TransactionError::invalid_state(
                    evidence,
                    format!("cleanup path is a symlink: {path:?}"),
                ));
            }
            Err(source) => {
                if statat(&parent, &name, AtFlags::SYMLINK_NOFOLLOW).is_ok_and(|stat| {
                    FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
                }) {
                    return Err(TransactionError::invalid_state(
                        evidence,
                        format!("cleanup path is a non-regular file: {path:?}"),
                    ));
                }
                return Err(TransactionError::operational(
                    "open transaction cleanup file below pinned root",
                    path,
                    std::io::Error::from_raw_os_error(source.raw_os_error()),
                ));
            }
        };
        let file: File = opened.into();
        let metadata = file.metadata().map_err(|source| {
            TransactionError::operational("inspect transaction cleanup file", path, source)
        })?;
        if !metadata.file_type().is_file() {
            return Err(TransactionError::invalid_state(
                evidence,
                format!("cleanup path is a non-regular file: {path:?}"),
            ));
        }
        verify_private_file_link_count(path, &metadata)?;
        rustix::fs::unlinkat(&parent, &name, rustix::fs::AtFlags::empty()).map_err(|source| {
            TransactionError::operational(
                "remove transaction cleanup file",
                path,
                std::io::Error::from_raw_os_error(source.raw_os_error()),
            )
        })?;
        if sync_now {
            parent.sync_all().map_err(|source| {
                TransactionError::operational("sync transaction cleanup directory", path, source)
            })?;
        }
        Ok(())
    }

    #[cfg(not(unix))]
    fn remove_owned_regular_within_root_if_present(
        &self,
        evidence: &Path,
        path: &Path,
        sync_now: bool,
    ) -> Result<(), TransactionError> {
        remove_owned_regular_if_present(evidence, path)?;
        if sync_now && let Some(parent) = path.parent() {
            sync_directory(parent)?;
        }
        Ok(())
    }

    #[cfg(unix)]
    fn remove_directory_within_root(&self, path: &Path) -> Result<(), TransactionError> {
        let (parent, name) = self.open_relative_parent(path)?;
        rustix::fs::unlinkat(&parent, &name, rustix::fs::AtFlags::REMOVEDIR).map_err(|source| {
            TransactionError::operational(
                "remove empty transaction directory",
                path,
                std::io::Error::from_raw_os_error(source.raw_os_error()),
            )
        })?;
        parent.sync_all().map_err(|source| {
            TransactionError::operational("sync transaction root", &self.root, source)
        })
    }

    #[cfg(not(unix))]
    fn remove_directory_within_root(&self, path: &Path) -> Result<(), TransactionError> {
        std::fs::remove_dir(path).map_err(|source| {
            TransactionError::operational("remove empty transaction directory", path, source)
        })?;
        sync_directory(&self.root)
    }

    fn checkpoint(&self, checkpoint: Checkpoint) -> Result<(), TransactionError> {
        self.observer.on_checkpoint(checkpoint).map_err(|source| {
            TransactionError::operational("run transaction checkpoint", &self.root, source)
        })
    }
}

#[derive(Debug)]
struct CachedFileDigest {
    identity: same_file::Handle,
    len: u64,
    sha256: [u8; 32],
}

struct WorkingTransaction<O = NoopObserver> {
    context: RootContext<O>,
    transaction_dir: PathBuf,
    transaction_identity: Arc<same_file::Handle>,
    state: JournalState,
    active_slot: Option<StateSlot>,
    expected_generations: Vec<Option<TargetGeneration>>,
    stage_digests: Arc<Vec<OnceLock<CachedFileDigest>>>,
    backup_digests: Vec<Option<CachedFileDigest>>,
}

impl<O> WorkingTransaction<O> {
    fn with_observer<O2: TransactionObserver + Clone>(
        self,
        observer: O2,
    ) -> WorkingTransaction<O2> {
        WorkingTransaction {
            context: self.context.with_observer(observer),
            transaction_dir: self.transaction_dir,
            transaction_identity: self.transaction_identity,
            state: self.state,
            active_slot: self.active_slot,
            expected_generations: self.expected_generations,
            stage_digests: self.stage_digests,
            backup_digests: self.backup_digests,
        }
    }
}

impl<O: TransactionObserver + Clone> WorkingTransaction<O> {
    fn checkpoint(&self, checkpoint: Checkpoint) -> Result<(), TransactionError> {
        self.context.checkpoint(checkpoint)
    }

    fn verify_owned_state(&self) -> Result<(), TransactionError> {
        self.context.verify_root_and_lock()?;
        let metadata = verify_private_directory(&self.transaction_dir, &self.transaction_identity)?;
        self.context
            .verify_transaction_filesystem(&self.transaction_dir, &metadata)
    }

    fn verify_target_generation(
        &self,
        target: &Path,
        expected: &TargetGeneration,
        reason: &'static str,
    ) -> Result<(), TransactionError> {
        self.verify_target_generation_with_checkpoint(target, expected, reason, &mut || Ok(()))
    }

    fn verify_target_generation_with_checkpoint<E: From<TransactionError>>(
        &self,
        target: &Path,
        expected: &TargetGeneration,
        reason: &'static str,
        checkpoint: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<(), E> {
        let current = self.inspect_target_identity(target)?;
        if !expected.matches_identity(current.as_ref()) {
            return Err(TransactionError::invalid_state(
                &self.transaction_dir,
                format!("{reason}: {target:?}"),
            )
            .into());
        }
        if let Some(expected_content) = expected.content()
            && !target_matches_content(
                target,
                expected.identity(),
                expected_content,
                self,
                checkpoint,
            )?
        {
            return Err(TransactionError::invalid_state(
                &self.transaction_dir,
                format!("{reason}: approved content changed at {target:?}"),
            )
            .into());
        }
        Ok(())
    }

    fn verify_rollback_change(
        &self,
        index: usize,
        target: &Path,
        expected: &TargetGeneration,
    ) -> Result<(), TransactionError> {
        if matches!(
            self.classify_entry(index)?,
            GenerationMatch::New | GenerationMatch::ModeMismatch
        ) {
            return self.verify_target_generation(
                target,
                expected,
                "publication target generation changed at the rollback boundary",
            );
        }
        Err(TransactionError::recovery(
            &self.transaction_dir,
            format!(
                "publication target no longer matches a recoverable generation at the rollback boundary: {target:?}"
            ),
        ))
    }

    fn inspect_target_identity(
        &self,
        target: &Path,
    ) -> Result<Option<same_file::Handle>, TransactionError> {
        match self.inspect_target(target)? {
            TargetPresence::Missing => Ok(None),
            TargetPresence::Regular => {
                #[cfg(unix)]
                let identity = {
                    let file = self
                        .context
                        .open_verified_regular_within_root(target, &self.transaction_dir)?;
                    same_file::Handle::from_file(file).map_err(|source| {
                        TransactionError::operational(
                            "inspect publication target generation",
                            target,
                            source,
                        )
                    })?
                };
                #[cfg(not(unix))]
                let identity = same_file::Handle::from_path(target).map_err(|source| {
                    TransactionError::operational(
                        "inspect publication target generation",
                        target,
                        source,
                    )
                })?;
                Ok(Some(identity))
            }
        }
    }

    fn validate_target_set<E: From<TransactionError>>(
        &self,
        checkpoint: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<(), E> {
        validate_entries(&self.state.entries, &self.transaction_dir)?;
        self.verify_owned_state()?;
        let mut existing_identities = HashSet::new();
        for index in 0..self.state.entries.len() {
            checkpoint()?;
            let target = self.target_path(index)?;
            self.verify_target_ancestors(&target)?;
            if let Some(expected) = &self.expected_generations[index] {
                self.verify_target_generation_with_checkpoint(
                    &target,
                    expected,
                    "publication target changed before transaction staging",
                    checkpoint,
                )?;
            }
            if self.inspect_target(&target)? == TargetPresence::Regular {
                let identity = publication_target_identity(&target)?;
                if !existing_identities.insert(identity) {
                    return Err(TransactionError::invalid_state(
                        &self.transaction_dir,
                        format!("transaction targets resolve to the same file: {target:?}"),
                    )
                    .into());
                }
            }
        }
        Ok(())
    }

    fn target_path(&self, index: usize) -> Result<PathBuf, TransactionError> {
        self.state.entries[index].target.to_path(&self.context.root)
    }

    fn stage_path(&self, index: usize) -> PathBuf {
        self.transaction_dir.join(stage_name(index))
    }

    fn backup_path(&self, index: usize) -> PathBuf {
        self.transaction_dir.join(backup_name(index))
    }

    fn put_path(&self, index: usize) -> PathBuf {
        self.transaction_dir.join(put_name(index))
    }

    fn persist(&mut self) -> Result<(), TransactionError> {
        self.persist_with(|_| {})
    }

    fn persist_install_identity(
        &mut self,
        index: usize,
        identity: FileIdentity,
    ) -> Result<(), TransactionError> {
        self.persist_with(|state| state.entries[index].installed_identity = Some(identity))
    }

    fn persist_with(
        &mut self,
        update: impl FnOnce(&mut JournalState),
    ) -> Result<(), TransactionError> {
        self.verify_owned_state()?;
        let target_slot = self.active_slot.map_or(StateSlot::A, StateSlot::other);
        let mut next_state = self.state.clone();
        update(&mut next_state);
        next_state.sequence = next_state.sequence.checked_add(1).ok_or_else(|| {
            TransactionError::invalid_state(
                &self.transaction_dir,
                "transaction journal sequence overflowed",
            )
        })?;
        let bytes = next_state.encode(&self.transaction_dir)?;
        if bytes.len() as u64 > MAX_STATE_BYTES {
            return Err(TransactionError::invalid_state(
                &self.transaction_dir,
                "transaction journal exceeds the hard state-size limit",
            ));
        }
        self.checkpoint(Checkpoint::PersistBefore { slot: target_slot })?;
        let pending = self.transaction_dir.join(STATE_PENDING_NAME);
        self.verify_internal_missing(&pending)?;
        write_new_private_file_in_tx(
            self,
            STATE_PENDING_NAME,
            &pending,
            &bytes,
            "write pending transaction journal",
        )?;
        self.checkpoint(Checkpoint::PersistPrepared { slot: target_slot })?;
        self.context
            .promote_pending_journal_within_root(&self.transaction_dir, target_slot)?;
        self.state = next_state;
        self.active_slot = Some(target_slot);
        self.checkpoint(Checkpoint::PersistAfter { slot: target_slot })?;
        Ok(())
    }

    fn verify_internal_regular(&self, path: &Path) -> Result<(), TransactionError> {
        self.verify_owned_state()?;
        #[cfg(unix)]
        {
            let opened = self.context.open_regular_within_root(
                path,
                &self.transaction_dir,
                "inspect transaction-owned file",
                || format!("transaction-owned path is a symlink or non-regular file: {path:?}"),
            )?;
            let opened_metadata = opened.metadata().map_err(|source| {
                TransactionError::operational("inspect transaction-owned file", path, source)
            })?;
            verify_private_file_mode(path, &opened_metadata)?;
            verify_open_regular_identity(path, &opened, "transaction-owned file")?;
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let metadata = std::fs::symlink_metadata(path).map_err(|source| {
                TransactionError::operational("inspect transaction-owned file", path, source)
            })?;
            if !metadata.file_type().is_file() {
                return Err(TransactionError::invalid_state(
                    &self.transaction_dir,
                    format!("transaction-owned path is a symlink or non-regular file: {path:?}"),
                ));
            }
            verify_private_file_mode(path, &metadata)?;
            let opened = File::open(path).map_err(|source| {
                TransactionError::operational("open transaction-owned file", path, source)
            })?;
            let opened_identity = same_file::Handle::from_file(opened).map_err(|source| {
                TransactionError::operational("inspect transaction-owned file handle", path, source)
            })?;
            let path_identity = same_file::Handle::from_path(path).map_err(|source| {
                TransactionError::operational(
                    "inspect transaction-owned file identity",
                    path,
                    source,
                )
            })?;
            if opened_identity != path_identity {
                return Err(TransactionError::invalid_state(
                    &self.transaction_dir,
                    format!("transaction-owned file identity changed: {path:?}"),
                ));
            }
            Ok(())
        }
    }

    fn verify_internal_missing(&self, path: &Path) -> Result<(), TransactionError> {
        match std::fs::symlink_metadata(path) {
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Ok(_) => Err(TransactionError::invalid_state(
                &self.transaction_dir,
                format!("unexpected transaction-owned file exists: {path:?}"),
            )),
            Err(source) => Err(TransactionError::operational(
                "inspect transaction-owned path",
                path,
                source,
            )),
        }
    }

    fn verify_target_ancestors(&self, target: &Path) -> Result<(), TransactionError> {
        self.context.verify_root_and_lock()?;
        let relative = target.strip_prefix(&self.context.root).map_err(|_| {
            TransactionError::invalid_state(
                &self.transaction_dir,
                format!("transaction target escaped the canonical root: {target:?}"),
            )
        })?;
        let mut current = self.context.root.clone();
        let component_count = relative.components().count();
        for (position, component) in relative.components().enumerate() {
            if position + 1 == component_count {
                break;
            }
            current.push(component.as_os_str());
            let metadata = std::fs::symlink_metadata(&current).map_err(|source| {
                TransactionError::operational(
                    "inspect transaction target ancestor",
                    &current,
                    source,
                )
            })?;
            if !metadata.file_type().is_dir() {
                return Err(TransactionError::invalid_state(
                    &self.transaction_dir,
                    format!(
                        "transaction target ancestor is a symlink or non-directory: {current:?}"
                    ),
                ));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if metadata.dev() != self.context.root_device {
                    return Err(TransactionError::invalid_state(
                        &self.transaction_dir,
                        format!("transaction target crosses a nested filesystem: {current:?}"),
                    ));
                }
            }
            #[cfg(windows)]
            {
                let ancestor_filesystem =
                    windows_path_filesystem_identity(&current).map_err(|source| {
                        TransactionError::operational(
                            "inspect transaction target ancestor filesystem",
                            &current,
                            source,
                        )
                    })?;
                if ancestor_filesystem != self.context.root_filesystem {
                    return Err(TransactionError::invalid_state(
                        &self.transaction_dir,
                        format!("transaction target crosses a nested filesystem: {current:?}"),
                    ));
                }
                if let Some(approved) = &self.context.approved_root {
                    approved.verify_same_filesystem(&current).map_err(|error| {
                        TransactionError::invalid_state(
                            &self.transaction_dir,
                            format!("transaction target crosses a nested filesystem: {error}"),
                        )
                    })?;
                }
            }
        }
        Ok(())
    }

    fn inspect_target(&self, target: &Path) -> Result<TargetPresence, TransactionError> {
        self.verify_target_ancestors(target)?;
        match std::fs::symlink_metadata(target) {
            Ok(metadata) if metadata.file_type().is_file() => {
                #[cfg(unix)]
                let aliases_lock = {
                    use std::os::unix::fs::MetadataExt;

                    let lock_metadata = self.context._lock_file.metadata().map_err(|source| {
                        TransactionError::operational(
                            "inspect transaction lock identity",
                            &self.context.lock_path,
                            source,
                        )
                    })?;
                    metadata.dev() == lock_metadata.dev() && metadata.ino() == lock_metadata.ino()
                };
                #[cfg(not(unix))]
                let aliases_lock = {
                    let identity = same_file::Handle::from_path(target).map_err(|source| {
                        TransactionError::operational(
                            "inspect publication target identity",
                            target,
                            source,
                        )
                    })?;
                    identity == self.context.lock_identity
                };
                if aliases_lock {
                    return Err(TransactionError::invalid_state(
                        &self.transaction_dir,
                        format!("transaction target aliases the stable lock file: {target:?}"),
                    ));
                }
                Ok(TargetPresence::Regular)
            }
            Ok(_) => Err(TransactionError::invalid_state(
                &self.transaction_dir,
                format!("transaction target is a symlink or non-regular file: {target:?}"),
            )),
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
                Ok(TargetPresence::Missing)
            }
            Err(source) => Err(TransactionError::operational(
                "inspect transaction target",
                target,
                source,
            )),
        }
    }

    fn classify_all(&self) -> Result<Vec<GenerationMatch>, TransactionError> {
        self.validate_recovery_files(true)?;
        (0..self.state.entries.len())
            .map(|index| self.classify_entry(index))
            .collect()
    }

    fn generation_disposition(&self) -> Result<GenerationDisposition, TransactionError> {
        self.classify_all()
            .map(|generations| GenerationDisposition::from_matches(&generations))
    }

    fn publication_failure(&self, reason: String, uncertain_on_error: bool) -> TransactionError {
        match self.generation_disposition() {
            Ok(GenerationDisposition::MixedOrUnknown) => TransactionError::PartialPublication {
                evidence: self.transaction_dir.clone(),
                reason,
            },
            Ok(GenerationDisposition::Old | GenerationDisposition::New) => {
                TransactionError::recovery(&self.transaction_dir, reason)
            }
            Err(source) if uncertain_on_error => TransactionError::PartialPublication {
                evidence: self.transaction_dir.clone(),
                reason: format!("{reason}; final generation could not be classified: {source}"),
            },
            Err(source) => TransactionError::recovery(
                &self.transaction_dir,
                format!("{reason}; final generation could not be classified: {source}"),
            ),
        }
    }

    fn verify_publication_frontier(&self, next_index: usize) -> Result<(), TransactionError> {
        self.checkpoint(Checkpoint::PublicationFrontier { next_index })?;
        let generations = self.classify_all()?;
        let valid = generations.iter().enumerate().all(|(index, generation)| {
            if index < next_index {
                generation.is_new()
            } else {
                generation.is_old()
            }
        });
        if valid {
            Ok(())
        } else {
            Err(TransactionError::recovery(
                &self.transaction_dir,
                format!(
                    "publication targets no longer match the journal frontier at entry {next_index}"
                ),
            ))
        }
    }

    fn classify_entry(&self, index: usize) -> Result<GenerationMatch, TransactionError> {
        self.verify_and_classify_entry(index, None, "")
    }

    fn verify_and_classify_entry(
        &self,
        index: usize,
        expected_prior: Option<&TargetGeneration>,
        mismatch_reason: &'static str,
    ) -> Result<GenerationMatch, TransactionError> {
        let entry = &self.state.entries[index];
        let target = self.target_path(index)?;
        let presence = self.inspect_target(&target)?;
        if let Some(expected) = expected_prior
            && (presence == TargetPresence::Missing) != expected.identity().is_none()
        {
            return Err(TransactionError::invalid_state(
                &self.transaction_dir,
                format!("{mismatch_reason}: {target:?}"),
            ));
        }
        if presence == TargetPresence::Missing {
            let matches_old_bytes = match entry.prior {
                PriorState::Unknown => {
                    return Err(TransactionError::invalid_state(
                        &self.transaction_dir,
                        "cannot classify a target without its prior state",
                    ));
                }
                PriorState::Missing => true,
                PriorState::Present => false,
            };
            let matches_new_bytes = match entry.operation {
                TransactionOperation::Write => false,
                TransactionOperation::Delete => true,
            };
            return Ok(match (matches_old_bytes, matches_new_bytes) {
                (true, true) => GenerationMatch::Both,
                (true, false) => GenerationMatch::Old,
                (false, true) => GenerationMatch::New,
                (false, false) => GenerationMatch::Unknown,
            });
        }

        let target_metadata = std::fs::symlink_metadata(&target).map_err(|source| {
            TransactionError::operational("inspect publication target permissions", &target, source)
        })?;
        match entry.prior {
            PriorState::Unknown => {
                return Err(TransactionError::invalid_state(
                    &self.transaction_dir,
                    "cannot classify a target without its prior state",
                ));
            }
            PriorState::Missing => {
                return self.classify_installed_target(index, &target, target_metadata.len());
            }
            PriorState::Present => {}
        };
        let mode_matches = ordinary_file_mode(&target, &target_metadata)? == entry.prior_mode;
        let backup_cached = self.backup_digests[index].as_ref();
        let stage_cached = if entry.operation == TransactionOperation::Write {
            self.stage_digests[index].get()
        } else {
            None
        };
        let need_old_hash = backup_cached.is_some();
        let need_new_hash =
            entry.operation == TransactionOperation::Write && stage_cached.is_some();
        let need_expected_content = expected_prior.and_then(TargetGeneration::content).is_some();
        let can_short_circuit_len = expected_prior.is_none()
            && backup_cached.is_some()
            && (entry.operation != TransactionOperation::Write || stage_cached.is_some())
            && backup_cached.is_none_or(|digest| digest.len != target_metadata.len())
            && stage_cached.is_none_or(|digest| digest.len != target_metadata.len());

        let target_digest = if can_short_circuit_len {
            None
        } else if need_old_hash || need_new_hash || need_expected_content {
            let (identity, len, sha256) =
                hash_verified_regular(&self.context, &target, &self.transaction_dir)?;
            if let Some(expected) = expected_prior {
                if !expected.matches_identity(Some(&identity)) {
                    return Err(TransactionError::invalid_state(
                        &self.transaction_dir,
                        format!("{mismatch_reason}: {target:?}"),
                    ));
                }
                if let Some(expected_content) = expected.content()
                    && (len != expected_content.length || sha256 != expected_content.sha256)
                {
                    return Err(TransactionError::invalid_state(
                        &self.transaction_dir,
                        format!("{mismatch_reason}: approved content changed at {target:?}"),
                    ));
                }
            }
            Some((len, sha256))
        } else {
            if let Some(expected) = expected_prior {
                self.verify_target_generation(&target, expected, mismatch_reason)?;
            }
            None
        };

        let matches_old_bytes = match (backup_cached, target_digest) {
            (Some(cached), Some((len, sha256))) => len == cached.len && sha256 == cached.sha256,
            (Some(_), None) => false,
            (None, _) => files_equal(
                &self.context,
                &target,
                &self.backup_path(index),
                &self.transaction_dir,
            )?,
        };
        let matches_new_bytes = match entry.operation {
            TransactionOperation::Write => match (stage_cached, target_digest) {
                (Some(cached), Some((len, sha256))) => len == cached.len && sha256 == cached.sha256,
                (Some(_), None) => false,
                (None, _) => files_equal(
                    &self.context,
                    &target,
                    &self.stage_path(index),
                    &self.transaction_dir,
                )?,
            },
            TransactionOperation::Delete => false,
        };
        let generation = match (matches_old_bytes, matches_new_bytes) {
            (true, true) => GenerationMatch::Both,
            (true, false) => GenerationMatch::Old,
            (false, true) => GenerationMatch::New,
            (false, false) => GenerationMatch::Unknown,
        };
        // A permission change must not authorize restoring over unrecognized contents.
        if generation == GenerationMatch::Unknown || mode_matches {
            Ok(generation)
        } else if entry.installed_identity.is_some() {
            Ok(GenerationMatch::Unknown)
        } else {
            Ok(GenerationMatch::ModeMismatch)
        }
    }

    fn classify_installed_target(
        &self,
        index: usize,
        target: &Path,
        target_len: u64,
    ) -> Result<GenerationMatch, TransactionError> {
        let Some(expected) = self.state.entries[index].installed_identity else {
            return Ok(GenerationMatch::Unknown);
        };
        let cached = self.stage_digests[index].get();
        if cached.is_some_and(|cached| cached.len != target_len) {
            return Ok(GenerationMatch::Unknown);
        }
        let mut file = self
            .context
            .open_verified_regular_within_root(target, &self.transaction_dir)?;
        if read_file_identity(&file, target)? != expected {
            return Ok(GenerationMatch::Unknown);
        }
        let matches_stage = if let Some(cached) = cached {
            let (len, sha256) = hash_open_regular(&mut file, target, &self.transaction_dir)?;
            len == cached.len && sha256 == cached.sha256
        } else {
            let mut staged = self.context.open_verified_regular_within_root(
                &self.stage_path(index),
                &self.transaction_dir,
            )?;
            opened_files_equal(&mut file, &mut staged, &self.transaction_dir)?
        };
        Ok(if matches_stage {
            GenerationMatch::New
        } else {
            GenerationMatch::Unknown
        })
    }

    fn publish_entry(
        &mut self,
        index: usize,
        prior_generation: &TargetGeneration,
        sync_now: bool,
        dirty_dirs: &mut BTreeSet<PathBuf>,
    ) -> Result<(), TransactionError> {
        let target = self.target_path(index)?;
        self.verify_owned_state()?;
        self.validate_recovery_entry_files(index, true)?;
        match self.verify_and_classify_entry(
            index,
            Some(prior_generation),
            "publication target generation changed before commit",
        )? {
            GenerationMatch::Old => {}
            GenerationMatch::Both => return Ok(()),
            GenerationMatch::New | GenerationMatch::ModeMismatch | GenerationMatch::Unknown => {
                return Err(TransactionError::recovery(
                    &self.transaction_dir,
                    format!(
                        "publication target no longer matches its prior generation: {target:?}"
                    ),
                ));
            }
        }
        match self.state.entries[index].operation {
            TransactionOperation::Write => {
                let sync_mode = if sync_now {
                    DirSyncMode::SyncNow
                } else {
                    DirSyncMode::Deferred(dirty_dirs)
                };
                let stage = self.stage_path(index);
                let published = deterministic_replace_from(
                    self,
                    index,
                    &stage,
                    &target,
                    TargetChange::Publish(prior_generation),
                    "publish transaction entry",
                    sync_mode,
                )?;
                let expected_identity =
                    same_file::Handle::from_file(published).map_err(|source| {
                        TransactionError::operational(
                            "inspect published target handle",
                            &target,
                            source,
                        )
                    })?;
                #[cfg(unix)]
                let matches_published = if self.inspect_target(&target)? == TargetPresence::Regular
                {
                    use std::os::unix::fs::MetadataExt;
                    let metadata = std::fs::symlink_metadata(&target).map_err(|source| {
                        TransactionError::operational(
                            "inspect published target identity",
                            &target,
                            source,
                        )
                    })?;
                    metadata.file_type().is_file()
                        && metadata.dev() == expected_identity.dev()
                        && metadata.ino() == expected_identity.ino()
                } else {
                    false
                };
                #[cfg(not(unix))]
                let matches_published = self.inspect_target(&target)? == TargetPresence::Regular
                    && same_file::Handle::from_path(&target).map_err(|source| {
                        TransactionError::operational(
                            "inspect published target identity",
                            &target,
                            source,
                        )
                    })? == expected_identity;
                if !matches_published && !self.classify_entry(index)?.is_new() {
                    return Err(TransactionError::recovery(
                        &self.transaction_dir,
                        format!(
                            "published target does not match retained staged bytes: {target:?}"
                        ),
                    ));
                }
            }
            TransactionOperation::Delete => {
                remove_regular_if_present(
                    self,
                    index,
                    &target,
                    TargetChange::Publish(prior_generation),
                    "publish artifact deletion",
                    sync_now,
                    Some(dirty_dirs),
                )?;
                if self.inspect_target(&target)? != TargetPresence::Missing {
                    return Err(TransactionError::recovery(
                        &self.transaction_dir,
                        format!(
                            "published target does not match retained staged bytes: {target:?}"
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    fn rollback_entry<'r>(
        &mut self,
        index: usize,
        recorder: Option<&mut (dyn RecoveryRecorder + 'r)>,
    ) -> Result<(), TransactionError> {
        let target = self.target_path(index)?;
        let before =
            TargetGeneration::from_observed_identity(self.inspect_target_identity(&target)?);
        let change = TargetChange::Restore(&before);
        let restored = match self.state.entries[index].prior {
            PriorState::Present => {
                let backup = self.backup_path(index);
                Some(deterministic_replace_from(
                    self,
                    index,
                    &backup,
                    &target,
                    change,
                    "restore transaction backup",
                    DirSyncMode::SyncNow,
                )?)
            }
            PriorState::Missing => {
                remove_regular_if_present(
                    self,
                    index,
                    &target,
                    change,
                    "remove newly published target",
                    true,
                    None,
                )?;
                None
            }
            PriorState::Unknown => {
                return Err(TransactionError::invalid_state(
                    &self.transaction_dir,
                    "cannot roll back an entry without its prior state",
                ));
            }
        };
        let generation = self.classify_entry(index)?;
        if !generation.is_old() {
            return Err(TransactionError::recovery(
                &self.transaction_dir,
                format!("rolled-back target does not match retained prior bytes: {target:?}"),
            ));
        }
        if let Some(recorder) = recorder {
            let restored = restored
                .map(same_file::Handle::from_file)
                .transpose()
                .map_err(|source| {
                    TransactionError::operational(
                        "identify restored publication target",
                        &target,
                        source,
                    )
                })?;
            recorder.record_restored_target(&target, before.identity(), restored);
        }
        Ok(())
    }

    fn rollback_all_best_effort(
        &mut self,
        mut recorder: Option<&mut dyn RecoveryRecorder>,
    ) -> Vec<String> {
        let generations = match self.classify_all() {
            Ok(generations) => generations,
            Err(source) => return vec![source.to_string()],
        };
        if generations.contains(&GenerationMatch::Unknown) {
            return vec![
                "at least one final target matches neither retained generation".to_owned(),
            ];
        }
        let mut errors = Vec::new();
        for index in (0..self.state.entries.len()).rev() {
            if generations[index].is_old() {
                continue;
            }
            if let Err(source) = self.checkpoint(Checkpoint::RollbackBefore { index }) {
                errors.push(source.to_string());
                continue;
            }
            if let Err(source) = self.rollback_entry(index, recorder.as_deref_mut()) {
                errors.push(source.to_string());
                continue;
            }
            if let Err(source) = self.checkpoint(Checkpoint::RollbackAfter { index }) {
                errors.push(source.to_string());
            }
            self.state.next_index = self.state.next_index.min(index);
            if let Err(source) = self.persist() {
                errors.push(source.to_string());
            }
        }
        match self.classify_all() {
            Ok(current) if current.iter().all(|generation| generation.is_old()) => {}
            Ok(_) => errors.push("rollback left a mixed target generation".to_owned()),
            Err(source) => errors.push(source.to_string()),
        }
        errors
    }

    fn validate_recovery_files(&self, require_complete: bool) -> Result<(), TransactionError> {
        self.verify_owned_state()?;
        let expected = self.expected_internal_names();
        let put_names = (0..self.state.entries.len())
            .map(|index| (put_name(index), index))
            .collect::<HashMap<_, _>>();
        for entry in std::fs::read_dir(&self.transaction_dir).map_err(|source| {
            TransactionError::operational(
                "read transaction directory",
                &self.transaction_dir,
                source,
            )
        })? {
            let entry = entry.map_err(|source| {
                TransactionError::operational(
                    "read transaction directory entry",
                    &self.transaction_dir,
                    source,
                )
            })?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                return Err(TransactionError::invalid_state(
                    &self.transaction_dir,
                    "transaction directory contains a non-UTF-8 entry name",
                ));
            };
            if !expected.contains(name) {
                return Err(TransactionError::invalid_state(
                    &self.transaction_dir,
                    format!("transaction directory contains unknown entry {name:?}"),
                ));
            }
            let metadata = std::fs::symlink_metadata(entry.path()).map_err(|source| {
                TransactionError::operational(
                    "inspect transaction directory entry",
                    entry.path(),
                    source,
                )
            })?;
            if !metadata.file_type().is_file() {
                return Err(TransactionError::invalid_state(
                    &self.transaction_dir,
                    format!(
                        "transaction directory entry is a symlink or non-regular file: {:?}",
                        entry.path()
                    ),
                ));
            }
            if let Some(&index) = put_names.get(name) {
                if !self.is_linked_installed_target(index, &metadata)? {
                    verify_private_file_link_count(&entry.path(), &metadata)?;
                }
            } else {
                verify_private_file_mode(&entry.path(), &metadata)?;
            }
        }
        for index in 0..self.state.entries.len() {
            self.validate_recovery_entry_files(index, require_complete)?;
        }
        Ok(())
    }

    #[cfg(unix)]
    fn is_linked_installed_target(
        &self,
        index: usize,
        put_metadata: &std::fs::Metadata,
    ) -> Result<bool, TransactionError> {
        use std::os::unix::fs::MetadataExt;

        if !put_metadata.file_type().is_file() || put_metadata.nlink() != 2 {
            return Ok(false);
        }
        let Some(expected) = self.state.entries[index].installed_identity else {
            return Ok(false);
        };
        if FileIdentity::from_metadata(put_metadata) != expected {
            return Ok(false);
        }
        let target = self.target_path(index)?;
        if self.inspect_target(&target)? != TargetPresence::Regular {
            return Ok(false);
        }
        Ok(publication_target_identity(&target)? == expected)
    }

    #[cfg(not(unix))]
    fn is_linked_installed_target(
        &self,
        _index: usize,
        _put_metadata: &std::fs::Metadata,
    ) -> Result<bool, TransactionError> {
        Ok(false)
    }

    fn validate_recovery_entry_files(
        &self,
        index: usize,
        require_complete: bool,
    ) -> Result<(), TransactionError> {
        let entry = &self.state.entries[index];
        let stage = self.stage_path(index);
        let backup = self.backup_path(index);
        if require_complete && entry.operation == TransactionOperation::Write {
            self.verify_internal_regular(&stage)?;
        }
        if require_complete && entry.operation == TransactionOperation::Delete {
            self.verify_internal_missing(&stage)?;
        }
        match entry.prior {
            PriorState::Present if require_complete => self.verify_internal_regular(&backup)?,
            PriorState::Missing if require_complete => self.verify_internal_missing(&backup)?,
            _ => {}
        }
        Ok(())
    }

    fn expected_internal_names(&self) -> HashSet<String> {
        let mut expected = HashSet::from([
            STATE_A_NAME.to_owned(),
            STATE_B_NAME.to_owned(),
            STATE_PENDING_NAME.to_owned(),
        ]);
        for index in 0..self.state.entries.len() {
            expected.insert(stage_name(index));
            expected.insert(backup_name(index));
            expected.insert(put_name(index));
        }
        expected
    }

    fn cleanup(&mut self) -> Result<(), TransactionError> {
        if matches!(
            self.state.phase,
            JournalPhase::Publishing | JournalPhase::RollingBack
        ) {
            return Err(TransactionError::invalid_state(
                &self.transaction_dir,
                "cannot clean transaction evidence before a terminal generation is recorded",
            ));
        }
        self.validate_recovery_files(false)?;
        self.checkpoint(Checkpoint::CleanupBefore)?;
        let mut paths = Vec::new();
        for index in 0..self.state.entries.len() {
            paths.push((self.stage_path(index), None));
            paths.push((self.backup_path(index), None));
            paths.push((self.put_path(index), Some(index)));
        }
        paths.push((self.transaction_dir.join(STATE_PENDING_NAME), None));
        let inactive = self.active_slot.map(StateSlot::other);
        if let Some(slot) = inactive {
            paths.push((self.transaction_dir.join(slot.file_name()), None));
        }
        if let Some(slot) = self.active_slot {
            paths.push((self.transaction_dir.join(slot.file_name()), None));
        } else {
            paths.push((self.transaction_dir.join(STATE_A_NAME), None));
            paths.push((self.transaction_dir.join(STATE_B_NAME), None));
        }
        for (ordinal, (path, put_index)) in paths.into_iter().enumerate() {
            self.checkpoint(Checkpoint::CleanupFileBefore { ordinal })?;
            if let Some(index) = put_index
                && let Ok(metadata) = std::fs::symlink_metadata(&path)
                && self.is_linked_installed_target(index, &metadata)?
            {
                self.context.remove_within_root(
                    &path,
                    "remove linked publication candidate",
                    false,
                    None,
                )?;
            } else {
                self.context.remove_owned_regular_within_root_if_present(
                    &self.transaction_dir,
                    &path,
                    false,
                )?;
            }
            self.checkpoint(Checkpoint::CleanupFileAfter { ordinal })?;
        }
        sync_directory(&self.transaction_dir)?;
        self.context
            .remove_directory_within_root(&self.transaction_dir)?;
        self.context.verify_root_and_lock()?;
        self.checkpoint(Checkpoint::CleanupAfter)?;
        Ok(())
    }
}

fn recover_existing_transaction<O: TransactionObserver + Clone>(
    context: RootContext<O>,
    recorder: Option<&mut dyn RecoveryRecorder>,
) -> Result<RootContext<O>, TransactionError> {
    context.verify_root_and_lock()?;
    let transaction_dir = context.root.join(TRANSACTION_DIR_NAME);
    match std::fs::symlink_metadata(&transaction_dir) {
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(context),
        Err(source) => {
            return Err(TransactionError::operational(
                "inspect recovery transaction directory",
                &transaction_dir,
                source,
            ));
        }
        Ok(metadata) if !metadata.file_type().is_dir() => {
            return Err(TransactionError::invalid_state(
                &transaction_dir,
                "reserved transaction path is a symlink or non-directory",
            ));
        }
        Ok(_) => {}
    }
    #[cfg(unix)]
    let transaction_identity = Arc::new({
        let transaction_fd = context.open_directory_within_root(&transaction_dir)?;
        same_file::Handle::from_file(transaction_fd).map_err(|source| {
            TransactionError::operational(
                "inspect recovery transaction directory identity",
                &transaction_dir,
                source,
            )
        })?
    });
    #[cfg(not(unix))]
    let transaction_identity = Arc::new(same_file::Handle::from_path(&transaction_dir).map_err(
        |source| {
            TransactionError::operational(
                "inspect recovery transaction directory identity",
                &transaction_dir,
                source,
            )
        },
    )?);
    let transaction_metadata = verify_private_directory(&transaction_dir, &transaction_identity)?;
    context.verify_transaction_filesystem(&transaction_dir, &transaction_metadata)?;
    context.checkpoint(Checkpoint::RecoveryBefore)?;
    if directory_is_empty(&transaction_dir)? {
        context.remove_directory_within_root(&transaction_dir)?;
        context.checkpoint(Checkpoint::RecoveryAfter)?;
        return Ok(context);
    }
    resolve_pending_journal(&context, &transaction_dir)?;
    if directory_is_empty(&transaction_dir)? {
        context.remove_directory_within_root(&transaction_dir)?;
        context.checkpoint(Checkpoint::RecoveryAfter)?;
        return Ok(context);
    }
    let (state, active_slot) = load_journal_slots_within_root(&context, &transaction_dir)?;
    let entry_count = state.entries.len();
    let mut working = WorkingTransaction {
        context,
        transaction_dir,
        transaction_identity,
        expected_generations: vec![None; entry_count],
        stage_digests: Arc::new((0..entry_count).map(|_| OnceLock::new()).collect()),
        backup_digests: (0..entry_count).map(|_| None).collect(),
        state,
        active_slot: Some(active_slot),
    };
    if matches!(
        working.state.phase,
        JournalPhase::Publishing | JournalPhase::RollingBack
    ) {
        working.validate_target_set(&mut || Ok::<(), TransactionError>(()))?;
    } else {
        validate_entries(&working.state.entries, &working.transaction_dir)?;
        working.verify_owned_state()?;
    }
    let require_complete = matches!(
        working.state.phase,
        JournalPhase::Publishing | JournalPhase::RollingBack
    );
    working.validate_recovery_files(require_complete)?;

    let recovery_result = match working.state.phase {
        JournalPhase::Staging | JournalPhase::BackingUp => working.cleanup(),
        JournalPhase::Publishing => recover_publishing(&mut working, recorder),
        JournalPhase::RollingBack => recover_rolling_back(&mut working, recorder),
        JournalPhase::RolledBack => recover_rolled_back(&mut working),
        JournalPhase::Committed => recover_committed(&mut working),
    };
    if let Err(source) = recovery_result {
        return Err(match source {
            TransactionError::InvalidState { .. } => source,
            other => TransactionError::recovery(
                &working.transaction_dir,
                format!("interrupted transaction recovery failed: {other}"),
            ),
        });
    }
    working.context.checkpoint(Checkpoint::RecoveryAfter)?;
    Ok(working.context)
}

fn recover_publishing<O: TransactionObserver + Clone>(
    working: &mut WorkingTransaction<O>,
    recorder: Option<&mut dyn RecoveryRecorder>,
) -> Result<(), TransactionError> {
    let generations = working.classify_all()?;
    if generations.contains(&GenerationMatch::Unknown) {
        return Err(TransactionError::PartialPublication {
            evidence: working.transaction_dir.clone(),
            reason: "a final target matches neither retained generation".to_owned(),
        });
    }
    let commit_point = generations
        .last()
        .copied()
        .expect("validated transactions always contain a manifest");
    let all_new = generations.iter().all(|generation| generation.is_new());
    if all_new {
        working.state.phase = JournalPhase::Committed;
        working.state.next_index = working.state.entries.len();
        working.persist()?;
        working.cleanup()
    } else if commit_point == GenerationMatch::New {
        Err(TransactionError::PartialPublication {
            evidence: working.transaction_dir.clone(),
            reason: "commit point is new while an earlier transaction target is not".to_owned(),
        })
    } else {
        working.state.phase = JournalPhase::RollingBack;
        working.persist()?;
        recover_rolling_back(working, recorder)
    }
}

fn recover_rolling_back<O: TransactionObserver + Clone>(
    working: &mut WorkingTransaction<O>,
    recorder: Option<&mut dyn RecoveryRecorder>,
) -> Result<(), TransactionError> {
    let errors = working.rollback_all_best_effort(recorder);
    let reason = if errors.is_empty() {
        "interrupted rollback did not restore a complete generation".to_owned()
    } else {
        errors.join("; ")
    };
    match working.generation_disposition() {
        Ok(GenerationDisposition::Old) => {}
        Ok(GenerationDisposition::New) => {
            return Err(TransactionError::Recovery {
                evidence: working.transaction_dir.clone(),
                reason: format!("{reason}; all final targets still match the new generation"),
            });
        }
        Ok(GenerationDisposition::MixedOrUnknown) | Err(_) => {
            return Err(TransactionError::PartialPublication {
                evidence: working.transaction_dir.clone(),
                reason,
            });
        }
    }
    working.state.phase = JournalPhase::RolledBack;
    working.state.next_index = 0;
    working
        .persist()
        .map_err(|source| TransactionError::Recovery {
            evidence: working.transaction_dir.clone(),
            reason: format!("old generation was restored but terminal marker failed: {source}"),
        })?;
    working.cleanup()
}

fn recover_rolled_back<O: TransactionObserver + Clone>(
    working: &mut WorkingTransaction<O>,
) -> Result<(), TransactionError> {
    working.cleanup()
}

fn recover_committed<O: TransactionObserver + Clone>(
    working: &mut WorkingTransaction<O>,
) -> Result<(), TransactionError> {
    working.cleanup()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StateSlot {
    A,
    B,
}

impl StateSlot {
    const fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }

    const fn file_name(self) -> &'static str {
        match self {
            Self::A => STATE_A_NAME,
            Self::B => STATE_B_NAME,
        }
    }
}

fn load_journal_slots_within_root<O: TransactionObserver + Clone>(
    context: &RootContext<O>,
    transaction_dir: &Path,
) -> Result<(JournalState, StateSlot), TransactionError> {
    #[cfg(unix)]
    {
        let dir_fd = context.open_directory_within_root(transaction_dir)?;
        load_journal_slots_in_dir(&dir_fd, transaction_dir)
    }
    #[cfg(not(unix))]
    {
        let _ = context;
        load_journal_slots(transaction_dir)
    }
}

#[cfg(unix)]
fn load_journal_slots_in_dir(
    dir_fd: &File,
    transaction_dir: &Path,
) -> Result<(JournalState, StateSlot), TransactionError> {
    load_journal_slots_optional_in_dir(dir_fd, transaction_dir)?.ok_or_else(|| {
        TransactionError::invalid_state(
            transaction_dir,
            "non-empty transaction directory has no journal slot",
        )
    })
}

#[cfg(unix)]
fn load_journal_slots_optional_in_dir(
    dir_fd: &File,
    transaction_dir: &Path,
) -> Result<Option<(JournalState, StateSlot)>, TransactionError> {
    let a = load_journal_file_in_dir(
        dir_fd,
        StateSlot::A.file_name(),
        &transaction_dir.join(StateSlot::A.file_name()),
        transaction_dir,
        false,
    )?;
    let b = load_journal_file_in_dir(
        dir_fd,
        StateSlot::B.file_name(),
        &transaction_dir.join(StateSlot::B.file_name()),
        transaction_dir,
        false,
    )?;
    merge_journal_slots(a, b, transaction_dir)
}

#[cfg(any(test, not(unix)))]
fn load_journal_slots(
    transaction_dir: &Path,
) -> Result<(JournalState, StateSlot), TransactionError> {
    load_journal_slots_optional(transaction_dir)?.ok_or_else(|| {
        TransactionError::invalid_state(
            transaction_dir,
            "non-empty transaction directory has no journal slot",
        )
    })
}

#[cfg(any(test, not(unix)))]
fn load_journal_slots_optional(
    transaction_dir: &Path,
) -> Result<Option<(JournalState, StateSlot)>, TransactionError> {
    let a = load_journal_slot(transaction_dir, StateSlot::A)?;
    let b = load_journal_slot(transaction_dir, StateSlot::B)?;
    merge_journal_slots(a, b, transaction_dir)
}

fn merge_journal_slots(
    a: JournalRead,
    b: JournalRead,
    transaction_dir: &Path,
) -> Result<Option<(JournalState, StateSlot)>, TransactionError> {
    match (a, b) {
        (JournalRead::Valid(a), JournalRead::Valid(b)) => match a.sequence.cmp(&b.sequence) {
            std::cmp::Ordering::Greater => {
                b.validate_successor(&a, transaction_dir)?;
                Ok(Some((a, StateSlot::A)))
            }
            std::cmp::Ordering::Less => {
                a.validate_successor(&b, transaction_dir)?;
                Ok(Some((b, StateSlot::B)))
            }
            std::cmp::Ordering::Equal => Err(TransactionError::invalid_state(
                transaction_dir,
                "journal slots have the same sequence",
            )),
        },
        (JournalRead::Valid(state), JournalRead::Missing) => Ok(Some((state, StateSlot::A))),
        (JournalRead::Missing, JournalRead::Valid(state)) => Ok(Some((state, StateSlot::B))),
        (JournalRead::Missing, JournalRead::Missing) => Ok(None),
        (JournalRead::EofTruncated, _) | (_, JournalRead::EofTruncated) => {
            unreachable!("journal slots never permit truncated input")
        }
    }
}

enum JournalRead {
    Missing,
    EofTruncated,
    Valid(JournalState),
}

#[cfg(any(test, not(unix)))]
fn load_journal_slot(
    transaction_dir: &Path,
    slot: StateSlot,
) -> Result<JournalRead, TransactionError> {
    let path = transaction_dir.join(slot.file_name());
    load_journal_file(&path, transaction_dir, false)
}

#[cfg(unix)]
fn load_journal_file_in_dir(
    dir_fd: &File,
    file_name: &str,
    path: &Path,
    transaction_dir: &Path,
    permit_eof_truncation: bool,
) -> Result<JournalRead, TransactionError> {
    let Some(mut file) = open_regular_at_optional(
        dir_fd,
        std::ffi::OsStr::new(file_name),
        path,
        transaction_dir,
        "open transaction journal slot",
        || format!("journal slot is a symlink or non-regular file: {path:?}"),
    )?
    else {
        return Ok(JournalRead::Missing);
    };
    let metadata = file.metadata().map_err(|source| {
        TransactionError::operational("inspect transaction journal slot", path, source)
    })?;
    verify_private_file_mode(path, &metadata)?;
    verify_open_regular_identity(path, &file, "transaction journal slot")?;
    parse_journal_file(&mut file, path, transaction_dir, permit_eof_truncation)
}

#[cfg(any(test, not(unix)))]
fn load_journal_file(
    path: &Path,
    transaction_dir: &Path,
    permit_eof_truncation: bool,
) -> Result<JournalRead, TransactionError> {
    #[cfg(unix)]
    let mut file = {
        let Some(file) = open_regular_path_optional(
            path,
            transaction_dir,
            "open transaction journal slot",
            || format!("journal slot is a symlink or non-regular file: {path:?}"),
        )?
        else {
            return Ok(JournalRead::Missing);
        };
        let metadata = file.metadata().map_err(|source| {
            TransactionError::operational("inspect transaction journal slot", path, source)
        })?;
        verify_private_file_mode(path, &metadata)?;
        verify_open_regular_identity(path, &file, "transaction journal slot")?;
        file
    };
    #[cfg(not(unix))]
    let mut file = {
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
                return Ok(JournalRead::Missing);
            }
            Err(source) => {
                return Err(TransactionError::operational(
                    "inspect transaction journal slot",
                    path,
                    source,
                ));
            }
        };
        if !metadata.file_type().is_file() {
            return Err(TransactionError::invalid_state(
                transaction_dir,
                format!("journal slot is a symlink or non-regular file: {path:?}"),
            ));
        }
        verify_private_file_mode(path, &metadata)?;
        let file = File::open(path).map_err(|source| {
            TransactionError::operational("open transaction journal slot", path, source)
        })?;
        verify_open_regular_identity(path, &file, "transaction journal slot")?;
        file
    };
    parse_journal_file(&mut file, path, transaction_dir, permit_eof_truncation)
}

fn parse_journal_file(
    file: &mut File,
    path: &Path,
    transaction_dir: &Path,
    permit_eof_truncation: bool,
) -> Result<JournalRead, TransactionError> {
    let bytes = read_at_most(file, MAX_STATE_BYTES, path)?;
    let value = match serde_json::from_slice::<serde_json::Value>(&bytes) {
        Ok(value) => value,
        Err(source)
            if permit_eof_truncation && source.classify() == serde_json::error::Category::Eof =>
        {
            return Ok(JournalRead::EofTruncated);
        }
        Err(source) => {
            return Err(TransactionError::invalid_state(
                transaction_dir,
                format!("transaction journal JSON is malformed at {path:?}: {source}"),
            ));
        }
    };
    Ok(JournalRead::Valid(JournalState::decode_json_value(
        value,
        transaction_dir,
    )?))
}

fn resolve_pending_journal<O: TransactionObserver + Clone>(
    context: &RootContext<O>,
    transaction_dir: &Path,
) -> Result<(), TransactionError> {
    let pending_path = transaction_dir.join(STATE_PENDING_NAME);
    #[cfg(unix)]
    {
        let dir_fd = context.open_directory_within_root(transaction_dir)?;
        let pending = load_journal_file_in_dir(
            &dir_fd,
            STATE_PENDING_NAME,
            &pending_path,
            transaction_dir,
            true,
        )?;
        match pending {
            JournalRead::Missing => Ok(()),
            JournalRead::EofTruncated => {
                if load_journal_slots_optional_in_dir(&dir_fd, transaction_dir)?.is_none() {
                    verify_bootstrap_contains_only_pending(transaction_dir)?;
                }
                context.remove_owned_regular_within_root_if_present(
                    transaction_dir,
                    &pending_path,
                    true,
                )
            }
            JournalRead::Valid(pending_state) => {
                let target_slot = if let Some((current, active_slot)) =
                    load_journal_slots_optional_in_dir(&dir_fd, transaction_dir)?
                {
                    current.validate_successor(&pending_state, transaction_dir)?;
                    active_slot.other()
                } else {
                    verify_bootstrap_contains_only_pending(transaction_dir)?;
                    if pending_state.sequence != 1 || pending_state.phase != JournalPhase::Staging {
                        return Err(TransactionError::invalid_state(
                            transaction_dir,
                            "bootstrap pending journal is not the initial staging state",
                        ));
                    }
                    StateSlot::A
                };
                promote_pending_journal_in_dir(&dir_fd, transaction_dir, target_slot)
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = context;
        let pending = load_journal_file(&pending_path, transaction_dir, true)?;
        match pending {
            JournalRead::Missing => Ok(()),
            JournalRead::EofTruncated => {
                if load_journal_slots_optional(transaction_dir)?.is_none() {
                    verify_bootstrap_contains_only_pending(transaction_dir)?;
                }
                remove_owned_regular_if_present(transaction_dir, &pending_path)?;
                sync_directory(transaction_dir)
            }
            JournalRead::Valid(pending_state) => {
                let target_slot = if let Some((current, active_slot)) =
                    load_journal_slots_optional(transaction_dir)?
                {
                    current.validate_successor(&pending_state, transaction_dir)?;
                    active_slot.other()
                } else {
                    verify_bootstrap_contains_only_pending(transaction_dir)?;
                    if pending_state.sequence != 1 || pending_state.phase != JournalPhase::Staging {
                        return Err(TransactionError::invalid_state(
                            transaction_dir,
                            "bootstrap pending journal is not the initial staging state",
                        ));
                    }
                    StateSlot::A
                };
                promote_pending_journal(transaction_dir, target_slot)
            }
        }
    }
}

fn verify_bootstrap_contains_only_pending(transaction_dir: &Path) -> Result<(), TransactionError> {
    for entry in std::fs::read_dir(transaction_dir).map_err(|source| {
        TransactionError::operational(
            "read bootstrap transaction directory",
            transaction_dir,
            source,
        )
    })? {
        let entry = entry.map_err(|source| {
            TransactionError::operational(
                "read bootstrap transaction directory entry",
                transaction_dir,
                source,
            )
        })?;
        if entry.file_name() != std::ffi::OsStr::new(STATE_PENDING_NAME) {
            return Err(TransactionError::invalid_state(
                transaction_dir,
                format!(
                    "journal bootstrap contains unexpected entry {:?}",
                    entry.file_name()
                ),
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GenerationMatch {
    Old,
    New,
    Both,
    ModeMismatch,
    Unknown,
}

impl GenerationMatch {
    const fn is_old(self) -> bool {
        matches!(self, Self::Old | Self::Both)
    }

    const fn is_new(self) -> bool {
        matches!(self, Self::New | Self::Both)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GenerationDisposition {
    Old,
    New,
    MixedOrUnknown,
}

impl GenerationDisposition {
    fn from_matches(generations: &[GenerationMatch]) -> Self {
        if generations.iter().all(|generation| generation.is_old()) {
            Self::Old
        } else if generations.iter().all(|generation| generation.is_new()) {
            Self::New
        } else {
            Self::MixedOrUnknown
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetPresence {
    Missing,
    Regular,
}

#[cfg(unix)]
fn publication_target_identity(path: &Path) -> Result<FileIdentity, TransactionError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|source| {
        TransactionError::operational("inspect transaction target identity", path, source)
    })?;
    Ok(FileIdentity::from_metadata(&metadata))
}

fn read_file_identity(file: &File, path: &Path) -> Result<FileIdentity, TransactionError> {
    FileIdentity::from_file(file).map_err(|source| {
        TransactionError::operational("read transaction file identity", path, source)
    })
}

#[cfg(not(unix))]
fn publication_target_identity(path: &Path) -> Result<same_file::Handle, TransactionError> {
    same_file::Handle::from_path(path).map_err(|source| {
        TransactionError::operational("inspect transaction target identity", path, source)
    })
}

#[cfg(unix)]
fn open_stable_lock_file(
    root_directory: &File,
    path: &Path,
) -> Result<(File, bool), TransactionError> {
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, openat, statat};

    match openat(
        root_directory,
        LOCK_FILE_NAME,
        OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_bits_truncate(0o600),
    ) {
        Ok(fd) => {
            let file = File::from(fd);
            let metadata = file.metadata().map_err(|source| {
                TransactionError::operational("inspect transaction lock", path, source)
            })?;
            verify_open_regular_identity(path, &file, "transaction lock")?;
            verify_private_file_mode(path, &metadata)?;
            Ok((file, true))
        }
        Err(rustix::io::Errno::EXIST) => {
            let file = open_regular_at(
                root_directory,
                std::ffi::OsStr::new(LOCK_FILE_NAME),
                path,
                path,
                OFlags::RDWR,
                "open transaction lock",
                || "transaction lock is a symlink or non-regular file".to_owned(),
            )?;
            let metadata = file.metadata().map_err(|source| {
                TransactionError::operational("inspect transaction lock", path, source)
            })?;
            verify_open_regular_identity(path, &file, "transaction lock")?;
            verify_private_file_mode(path, &metadata)?;
            Ok((file, false))
        }
        Err(create_error) => {
            if statat(root_directory, LOCK_FILE_NAME, AtFlags::SYMLINK_NOFOLLOW)
                .is_ok_and(|stat| FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile)
            {
                return Err(TransactionError::invalid_state(
                    path,
                    "transaction lock is a symlink or non-regular file",
                ));
            }
            Err(TransactionError::operational(
                "create transaction lock",
                path,
                std::io::Error::from_raw_os_error(create_error.raw_os_error()),
            ))
        }
    }
}

#[cfg(not(unix))]
fn open_stable_lock_file(path: &Path) -> Result<(File, bool), TransactionError> {
    let mut create = OpenOptions::new();
    create.read(true).write(true).create_new(true);
    set_private_create_mode(&mut create);
    match create.open(path) {
        Ok(file) => {
            verify_open_regular_identity(path, &file, "transaction lock")?;
            verify_private_file_mode(
                path,
                &file.metadata().map_err(|source| {
                    TransactionError::operational("inspect transaction lock", path, source)
                })?,
            )?;
            Ok((file, true))
        }
        Err(create_error) => {
            let metadata = match std::fs::symlink_metadata(path) {
                Ok(metadata) => metadata,
                Err(source) if create_error.kind() == std::io::ErrorKind::AlreadyExists => {
                    return Err(TransactionError::operational(
                        "inspect transaction lock",
                        path,
                        source,
                    ));
                }
                Err(_) => {
                    return Err(TransactionError::operational(
                        "create transaction lock",
                        path,
                        create_error,
                    ));
                }
            };
            if !metadata.file_type().is_file() {
                return Err(TransactionError::invalid_state(
                    path,
                    "transaction lock is a symlink or non-regular file",
                ));
            }
            if create_error.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(TransactionError::operational(
                    "create transaction lock",
                    path,
                    create_error,
                ));
            }
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .map_err(|source| {
                    TransactionError::operational("open transaction lock", path, source)
                })?;
            verify_open_regular_identity(path, &file, "transaction lock")?;
            verify_private_file_mode(
                path,
                &file.metadata().map_err(|source| {
                    TransactionError::operational("inspect transaction lock", path, source)
                })?,
            )?;
            Ok((file, false))
        }
    }
}

fn verify_open_regular_identity(
    path: &Path,
    file: &File,
    role: &str,
) -> Result<(), TransactionError> {
    let path_metadata = std::fs::symlink_metadata(path)
        .map_err(|source| TransactionError::operational("reinspect opened path", path, source))?;
    let file_metadata = file
        .metadata()
        .map_err(|source| TransactionError::operational("inspect opened file", path, source))?;
    if !path_metadata.file_type().is_file() || !file_metadata.is_file() {
        return Err(TransactionError::invalid_state(
            path,
            format!("{role} is a symlink or non-regular file"),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if path_metadata.dev() != file_metadata.dev() || path_metadata.ino() != file_metadata.ino()
        {
            return Err(TransactionError::invalid_state(
                path,
                format!("{role} identity changed while it was opened"),
            ));
        }
    }
    #[cfg(not(unix))]
    {
        let opened =
            same_file::Handle::from_file(file.try_clone().map_err(|source| {
                TransactionError::operational("clone opened file", path, source)
            })?)
            .map_err(|source| {
                TransactionError::operational("inspect opened file identity", path, source)
            })?;
        let current = same_file::Handle::from_path(path).map_err(|source| {
            TransactionError::operational("inspect opened path identity", path, source)
        })?;
        if opened != current {
            return Err(TransactionError::invalid_state(
                path,
                format!("{role} identity changed while it was opened"),
            ));
        }
    }
    Ok(())
}

#[cfg(any(test, not(unix)))]
fn create_private_directory(path: &Path) -> Result<(), TransactionError> {
    let builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    builder.create(path).map_err(|source| {
        TransactionError::operational("create transaction directory", path, source)
    })?;
    Ok(())
}

fn verify_private_directory(
    path: &Path,
    expected: &same_file::Handle,
) -> Result<std::fs::Metadata, TransactionError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|source| {
        TransactionError::operational("inspect transaction directory", path, source)
    })?;
    if !metadata.file_type().is_dir() {
        return Err(TransactionError::invalid_state(
            path,
            "transaction directory is a symlink or non-directory",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(TransactionError::invalid_state(
                path,
                "transaction directory permissions are not owner-only",
            ));
        }
        if metadata.dev() != expected.dev() || metadata.ino() != expected.ino() {
            return Err(TransactionError::invalid_state(
                path,
                "transaction directory identity changed",
            ));
        }
    }
    #[cfg(not(unix))]
    {
        let current = same_file::Handle::from_path(path).map_err(|source| {
            TransactionError::operational("inspect transaction directory identity", path, source)
        })?;
        if &current != expected {
            return Err(TransactionError::invalid_state(
                path,
                "transaction directory identity changed",
            ));
        }
    }
    Ok(metadata)
}

#[cfg(unix)]
fn create_private_file_in_dir(
    dir_fd: &File,
    name: &std::ffi::OsStr,
    path: &Path,
) -> Result<File, TransactionError> {
    use rustix::fs::{Mode, OFlags, openat};

    let fd = openat(
        dir_fd,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_bits_truncate(0o600),
    )
    .map_err(|source| {
        TransactionError::operational(
            "create transaction-owned file",
            path,
            std::io::Error::from_raw_os_error(source.raw_os_error()),
        )
    })?;
    let file = File::from(fd);
    verify_open_regular_identity(path, &file, "transaction-owned file")?;
    verify_private_file_mode(
        path,
        &file.metadata().map_err(|source| {
            TransactionError::operational("inspect transaction-owned file", path, source)
        })?,
    )?;
    Ok(file)
}

#[cfg(any(test, not(unix)))]
fn create_private_file(path: &Path) -> Result<File, TransactionError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    set_private_create_mode(&mut options);
    let file = options.open(path).map_err(|source| {
        TransactionError::operational("create transaction-owned file", path, source)
    })?;
    verify_open_regular_identity(path, &file, "transaction-owned file")?;
    verify_private_file_mode(
        path,
        &file.metadata().map_err(|source| {
            TransactionError::operational("inspect transaction-owned file", path, source)
        })?,
    )?;
    Ok(file)
}

#[cfg(unix)]
fn create_put_file_in_dir(
    dir_fd: &File,
    name: &std::ffi::OsStr,
    path: &Path,
) -> Result<File, TransactionError> {
    use rustix::fs::{Mode, OFlags, openat};

    let fd = openat(
        dir_fd,
        name,
        OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_bits_truncate(0o666),
    )
    .map_err(|source| {
        TransactionError::operational(
            "create deterministic publication file",
            path,
            std::io::Error::from_raw_os_error(source.raw_os_error()),
        )
    })?;
    let file = File::from(fd);
    verify_open_put_identity(path, &file, None)?;
    Ok(file)
}

#[cfg(not(unix))]
fn create_put_file(path: &Path) -> Result<File, TransactionError> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|source| {
            TransactionError::operational("create deterministic publication file", path, source)
        })?;
    verify_open_put_identity(path, &file, None)?;
    Ok(file)
}

fn apply_ordinary_file_mode(
    file: &File,
    path: &Path,
    mode: Option<u32>,
) -> Result<(), TransactionError> {
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(mode))
            .map_err(|source| {
                TransactionError::operational(
                    "apply ordinary publication permissions",
                    path,
                    source,
                )
            })?;
    }
    #[cfg(not(unix))]
    {
        let _ = (file, path, mode);
    }
    Ok(())
}

fn write_new_private_file_in_tx<O: TransactionObserver + Clone>(
    working: &WorkingTransaction<O>,
    file_name: &str,
    path: &Path,
    bytes: &[u8],
    operation: &'static str,
) -> Result<(), TransactionError> {
    #[cfg(unix)]
    {
        let dir_fd = working.transaction_identity.as_file();
        let mut file = create_private_file_in_dir(dir_fd, std::ffi::OsStr::new(file_name), path)?;
        file.write_all(bytes)
            .map_err(|source| TransactionError::operational(operation, path, source))?;
        file.sync_all().map_err(|source| {
            TransactionError::operational("sync transaction-owned file", path, source)
        })?;
        dir_fd.sync_all().map_err(|source| {
            TransactionError::operational("sync directory", &working.transaction_dir, source)
        })
    }
    #[cfg(not(unix))]
    {
        let _ = (working, file_name);
        let mut file = create_private_file(path)?;
        file.write_all(bytes)
            .map_err(|source| TransactionError::operational(operation, path, source))?;
        file.sync_all().map_err(|source| {
            TransactionError::operational("sync transaction-owned file", path, source)
        })?;
        if let Some(parent) = path.parent() {
            sync_directory(parent)?;
        }
        Ok(())
    }
}

#[cfg(unix)]
fn promote_pending_journal_in_dir(
    dir_fd: &File,
    transaction_dir: &Path,
    target_slot: StateSlot,
) -> Result<(), TransactionError> {
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, renameat, statat};

    let pending = transaction_dir.join(STATE_PENDING_NAME);
    let pending_file = open_regular_at(
        dir_fd,
        std::ffi::OsStr::new(STATE_PENDING_NAME),
        &pending,
        transaction_dir,
        OFlags::RDONLY,
        "open private transaction file",
        || format!("private transaction path is a symlink or non-regular file: {pending:?}"),
    )?;
    let pending_metadata = pending_file.metadata().map_err(|source| {
        TransactionError::operational("inspect private transaction file", &pending, source)
    })?;
    verify_private_file_mode(&pending, &pending_metadata)?;
    verify_open_regular_identity(&pending, &pending_file, "private transaction file")?;
    drop(pending_file);

    let target_name = target_slot.file_name();
    let target = transaction_dir.join(target_name);
    match statat(dir_fd, target_name, AtFlags::SYMLINK_NOFOLLOW) {
        Err(rustix::io::Errno::NOENT) => {}
        Err(source) => {
            return Err(TransactionError::operational(
                "inspect transaction journal destination",
                &target,
                std::io::Error::from_raw_os_error(source.raw_os_error()),
            ));
        }
        Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile => {
            if Mode::from_raw_mode(stat.st_mode).bits() & 0o077 != 0 {
                return Err(TransactionError::invalid_state(
                    &target,
                    "transaction-owned file permissions are not owner-only",
                ));
            }
            if stat.st_nlink != 1 {
                return Err(TransactionError::invalid_state(
                    &target,
                    "transaction-owned file has an unexpected hard-link count",
                ));
            }
        }
        Ok(_) => {
            return Err(TransactionError::invalid_state(
                transaction_dir,
                format!("journal destination is a symlink or non-regular file: {target:?}"),
            ));
        }
    }
    renameat(dir_fd, STATE_PENDING_NAME, dir_fd, target_name).map_err(|source| {
        TransactionError::operational(
            "promote pending transaction journal",
            &target,
            std::io::Error::from_raw_os_error(source.raw_os_error()),
        )
    })?;
    dir_fd
        .sync_all()
        .map_err(|source| TransactionError::operational("sync directory", transaction_dir, source))
}

#[cfg(any(test, not(unix)))]
fn promote_pending_journal(
    transaction_dir: &Path,
    target_slot: StateSlot,
) -> Result<(), TransactionError> {
    #[cfg(unix)]
    {
        let dir_fd = open_directory_nofollow(
            transaction_dir,
            "open transaction directory",
            transaction_dir,
            || format!("transaction directory is a symlink or non-directory: {transaction_dir:?}"),
        )?;
        promote_pending_journal_in_dir(&dir_fd, transaction_dir, target_slot)
    }
    #[cfg(not(unix))]
    {
        let pending = transaction_dir.join(STATE_PENDING_NAME);
        verify_private_regular(&pending, transaction_dir)?;
        let target = transaction_dir.join(target_slot.file_name());
        match std::fs::symlink_metadata(&target) {
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(TransactionError::operational(
                    "inspect transaction journal destination",
                    &target,
                    source,
                ));
            }
            Ok(metadata) if metadata.file_type().is_file() => {
                verify_private_file_mode(&target, &metadata)?;
            }
            Ok(_) => {
                return Err(TransactionError::invalid_state(
                    transaction_dir,
                    format!("journal destination is a symlink or non-regular file: {target:?}"),
                ));
            }
        }
        std::fs::rename(&pending, &target).map_err(|source| {
            TransactionError::operational("promote pending transaction journal", &target, source)
        })?;
        sync_directory(transaction_dir)
    }
}

fn copy_regular_to_private<O: TransactionObserver + Clone, E: From<TransactionError>>(
    working: &WorkingTransaction<O>,
    source: &Path,
    destination: &Path,
    expected: &TargetGeneration,
    checkpoint: &mut impl FnMut() -> Result<(), E>,
) -> Result<(Option<u32>, CachedFileDigest), E> {
    let mut source_file = working
        .context
        .open_verified_regular_within_root(source, &working.transaction_dir)?;
    let prior_mode = ordinary_file_mode(
        source,
        &source_file.metadata().map_err(|source_error| {
            TransactionError::operational("inspect backup source permissions", source, source_error)
        })?,
    )?;
    let source_identity =
        same_file::Handle::from_file(source_file.try_clone().map_err(|source_error| {
            TransactionError::operational("clone source for backup", source, source_error)
        })?)
        .map_err(|source_error| {
            TransactionError::operational("inspect backup source identity", source, source_error)
        })?;
    if !expected.matches_identity(Some(&source_identity)) {
        return Err(TransactionError::invalid_state(
            &working.transaction_dir,
            format!("publication target changed before backup: {source:?}"),
        )
        .into());
    }
    checkpoint()?;
    #[cfg(unix)]
    let mut destination_file = {
        let dest_name = destination.file_name().ok_or_else(|| {
            TransactionError::invalid_state(
                &working.transaction_dir,
                format!("backup path has no file name: {destination:?}"),
            )
        })?;
        create_private_file_in_dir(
            working.transaction_identity.as_file(),
            dest_name,
            destination,
        )?
    };
    #[cfg(not(unix))]
    let mut destination_file = create_private_file(destination)?;
    let (copied_len, copied_sha256) = if let Some(content) = expected.content() {
        copy_content_pinned(
            &mut source_file,
            &mut destination_file,
            content,
            &working.transaction_dir,
            source,
            destination,
            checkpoint,
        )?;
        (content.length, content.sha256)
    } else {
        copy_and_hash(
            &mut source_file,
            &mut destination_file,
            source,
            destination,
            "back up publication target",
            &mut *checkpoint,
        )?
    };
    checkpoint()?;
    destination_file.sync_all().map_err(|source_error| {
        TransactionError::operational("sync transaction backup", destination, source_error)
    })?;
    let backup_identity =
        same_file::Handle::from_file(destination_file).map_err(|source_error| {
            TransactionError::operational(
                "inspect transaction backup identity",
                destination,
                source_error,
            )
        })?;
    let current_metadata = std::fs::symlink_metadata(source).map_err(|source_error| {
        TransactionError::operational("reinspect backup source permissions", source, source_error)
    })?;
    let current_mode = ordinary_file_mode(source, &current_metadata)?;
    #[cfg(unix)]
    let source_matches = {
        use std::os::unix::fs::MetadataExt;
        current_metadata.file_type().is_file()
            && current_metadata.dev() == source_identity.dev()
            && current_metadata.ino() == source_identity.ino()
    };
    #[cfg(not(unix))]
    let source_matches = same_file::Handle::from_path(source).map_err(|source_error| {
        TransactionError::operational("reinspect backup source identity", source, source_error)
    })? == source_identity;
    if !source_matches || current_mode != prior_mode {
        return Err(TransactionError::invalid_state(
            &working.transaction_dir,
            format!("publication target changed while it was backed up: {source:?}"),
        )
        .into());
    }
    Ok((
        prior_mode,
        CachedFileDigest {
            identity: backup_identity,
            len: copied_len,
            sha256: copied_sha256,
        },
    ))
}

fn copy_and_hash<E: From<TransactionError>>(
    source: &mut File,
    destination: &mut File,
    source_path: &Path,
    destination_path: &Path,
    operation: &'static str,
    mut checkpoint: impl FnMut() -> Result<(), E>,
) -> Result<(u64, [u8; 32]), E> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; BACKUP_CHUNK_BYTES];
    let mut total = 0_u64;
    loop {
        checkpoint()?;
        let count = read_comparison_chunk(source, &mut buffer).map_err(|source_error| {
            TransactionError::operational(operation, source_path, source_error)
        })?;
        if count == 0 {
            break;
        }
        destination
            .write_all(&buffer[..count])
            .map_err(|source_error| {
                TransactionError::operational(operation, destination_path, source_error)
            })?;
        hasher.update(&buffer[..count]);
        total = total.saturating_add(count as u64);
    }
    Ok((total, hasher.finalize().into()))
}

fn copy_content_pinned<E: From<TransactionError>>(
    source: &mut impl Read,
    destination: &mut impl Write,
    expected: TargetContentGeneration,
    evidence: &Path,
    source_path: &Path,
    destination_path: &Path,
    checkpoint: &mut impl FnMut() -> Result<(), E>,
) -> Result<(), E> {
    let mut remaining = expected.length;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; BACKUP_CHUNK_BYTES];
    while remaining > 0 {
        checkpoint()?;
        let requested = usize::try_from(remaining.min(buffer.len() as u64))
            .expect("the bounded transaction buffer length fits usize");
        let read =
            read_comparison_chunk(source, &mut buffer[..requested]).map_err(|source_error| {
                TransactionError::operational(
                    "read content-pinned backup source",
                    source_path,
                    source_error,
                )
            })?;
        if read == 0 {
            return Err(TransactionError::invalid_state(
                evidence,
                format!(
                    "publication target became shorter than its approved generation: {source_path:?}"
                ),
            ).into());
        }
        destination
            .write_all(&buffer[..read])
            .map_err(|source_error| {
                TransactionError::operational(
                    "write content-pinned transaction backup",
                    destination_path,
                    source_error,
                )
            })?;
        hasher.update(&buffer[..read]);
        remaining -= read as u64;
    }
    let mut extra = [0u8; 1];
    checkpoint()?;
    if read_comparison_chunk(source, &mut extra).map_err(|source_error| {
        TransactionError::operational(
            "probe content-pinned backup source length",
            source_path,
            source_error,
        )
    })? != 0
    {
        return Err(TransactionError::invalid_state(
            evidence,
            format!(
                "publication target became longer than its approved generation: {source_path:?}"
            ),
        )
        .into());
    }
    let actual: [u8; 32] = hasher.finalize().into();
    if actual != expected.sha256 {
        return Err(TransactionError::invalid_state(
            evidence,
            format!("publication target content changed before backup: {source_path:?}"),
        )
        .into());
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum TargetChange<'a> {
    Publish(&'a TargetGeneration),
    Restore(&'a TargetGeneration),
}

impl TargetChange<'_> {
    fn expects_existing(self) -> bool {
        match self {
            Self::Publish(generation) | Self::Restore(generation) => {
                generation.identity().is_some()
            }
        }
    }
}

#[derive(Clone, Copy)]
enum TargetInstall {
    Replace,
    NoClobber,
}

impl TargetInstall {
    fn error(
        self,
        source: &Path,
        target: &Path,
        operation: &'static str,
        error: std::io::Error,
    ) -> TransactionError {
        if matches!(self, Self::NoClobber) && error.kind() == std::io::ErrorKind::AlreadyExists {
            TransactionError::recovery(
                source.parent().expect("publication candidate has a parent"),
                format!("publication target appeared during no-clobber install: {target:?}"),
            )
        } else {
            TransactionError::operational(operation, target, error)
        }
    }
}

#[cfg(unix)]
fn install_no_clobber(
    source_parent: &File,
    source_name: &std::ffi::OsStr,
    target_parent: &File,
    target_name: &std::ffi::OsStr,
) -> rustix::io::Result<()> {
    use rustix::fs::{AtFlags, linkat, unlinkat};
    use rustix::io::Errno;

    #[cfg(target_os = "linux")]
    {
        use rustix::fs::{RenameFlags, renameat_with};

        match renameat_with(
            source_parent,
            source_name,
            target_parent,
            target_name,
            RenameFlags::NOREPLACE,
        ) {
            Err(Errno::NOSYS | Errno::INVAL) => {}
            outcome => return outcome,
        }
    }

    linkat(
        source_parent,
        source_name,
        target_parent,
        target_name,
        AtFlags::empty(),
    )?;
    match unlinkat(source_parent, source_name, AtFlags::empty()) {
        Err(Errno::NOENT) => Ok(()),
        outcome => outcome,
    }
}

#[cfg(windows)]
fn install_no_clobber(source: &Path, target: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    let source: Vec<u16> = source.as_os_str().encode_wide().chain([0]).collect();
    let target: Vec<u16> = target.as_os_str().encode_wide().chain([0]).collect();
    if unsafe { MoveFileExW(source.as_ptr(), target.as_ptr(), 0) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn install_no_clobber(_source: &Path, _target: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

enum DirSyncMode<'a> {
    SyncNow,
    Deferred(&'a mut BTreeSet<PathBuf>),
}

fn deterministic_replace_from<O: TransactionObserver + Clone>(
    working: &mut WorkingTransaction<O>,
    index: usize,
    source: &Path,
    target: &Path,
    change: TargetChange<'_>,
    operation: &'static str,
    sync_mode: DirSyncMode<'_>,
) -> Result<File, TransactionError> {
    let (sync_now, mut dirty_dirs) = match sync_mode {
        DirSyncMode::SyncNow => (true, None),
        DirSyncMode::Deferred(dirs) => (false, Some(dirs)),
    };
    working.verify_internal_regular(source)?;
    let _ = working.inspect_target(target)?;
    let mut source_file = working
        .context
        .open_verified_regular_within_root(source, &working.transaction_dir)?;
    let source_identity =
        same_file::Handle::from_file(source_file.try_clone().map_err(|source_error| {
            TransactionError::operational("clone retained publication source", source, source_error)
        })?)
        .map_err(|source_error| {
            TransactionError::operational(
                "inspect retained publication source",
                source,
                source_error,
            )
        })?;
    let put = working.put_path(index);
    working
        .context
        .remove_owned_regular_within_root_if_present(&working.transaction_dir, &put, false)?;
    #[cfg(unix)]
    let mut destination = create_put_file_in_dir(
        working.transaction_identity.as_file(),
        std::ffi::OsStr::new(&put_name(index)),
        &put,
    )?;
    #[cfg(not(unix))]
    let mut destination = create_put_file(&put)?;
    let (copied_len, copied_sha256) = copy_and_hash(
        &mut source_file,
        &mut destination,
        source,
        &put,
        operation,
        || Ok::<(), TransactionError>(()),
    )?;
    apply_ordinary_file_mode(&destination, &put, working.state.entries[index].prior_mode)?;
    destination.sync_all().map_err(|source_error| {
        TransactionError::operational("sync deterministic publication file", &put, source_error)
    })?;
    if sync_now {
        sync_directory(&working.transaction_dir)?;
    } else if let Some(dirty_dirs) = dirty_dirs.as_deref_mut() {
        dirty_dirs.insert(working.transaction_dir.clone());
    }
    working.verify_internal_regular(source)?;
    verify_open_put_identity(&put, &destination, working.state.entries[index].prior_mode)?;
    #[cfg(unix)]
    let source_matches = {
        use std::os::unix::fs::MetadataExt;
        let metadata = std::fs::symlink_metadata(source).map_err(|source_error| {
            TransactionError::operational(
                "reinspect retained publication source",
                source,
                source_error,
            )
        })?;
        metadata.file_type().is_file()
            && metadata.dev() == source_identity.dev()
            && metadata.ino() == source_identity.ino()
    };
    #[cfg(not(unix))]
    let source_matches = same_file::Handle::from_path(source).map_err(|source_error| {
        TransactionError::operational(
            "reinspect retained publication source",
            source,
            source_error,
        )
    })? == source_identity;
    let cached_source = match change {
        TargetChange::Publish(_) => working.stage_digests[index].get(),
        TargetChange::Restore(_) => working.backup_digests[index].as_ref(),
    };
    let copied_matches = if let Some(cached) = cached_source
        && cached.identity == source_identity
    {
        copied_len == cached.len && copied_sha256 == cached.sha256
    } else {
        opened_files_equal(&mut source_file, &mut destination, &working.transaction_dir)?
    };
    if !source_matches || !copied_matches {
        return Err(TransactionError::invalid_state(
            &working.transaction_dir,
            format!("retained publication source changed while it was copied: {source:?}"),
        ));
    }
    working.verify_target_ancestors(target)?;
    working.checkpoint(Checkpoint::ReplaceBefore { index })?;
    match change {
        TargetChange::Publish(expected) => {
            if !working
                .verify_and_classify_entry(
                    index,
                    Some(expected),
                    "publication target generation changed at replace boundary",
                )?
                .is_old()
            {
                return Err(TransactionError::recovery(
                    &working.transaction_dir,
                    format!(
                        "publication target no longer matches its prior generation at replace boundary: {target:?}"
                    ),
                ));
            }
        }
        TargetChange::Restore(expected) => {
            working.verify_rollback_change(index, target, expected)?
        }
    }
    let install = if change.expects_existing() {
        TargetInstall::Replace
    } else {
        let identity = read_file_identity(&destination, &put)?;
        working.persist_install_identity(index, identity)?;
        TargetInstall::NoClobber
    };
    verify_open_put_identity(&put, &destination, working.state.entries[index].prior_mode)?;
    working.checkpoint(Checkpoint::ReplaceBoundary { index })?;
    working
        .context
        .install_within_root(&put, target, install, operation, sync_now, dirty_dirs)?;
    #[cfg(windows)]
    if matches!(install, TargetInstall::NoClobber) {
        let identity = read_file_identity(&destination, target)?;
        if working.state.entries[index].installed_identity != Some(identity) {
            working.persist_install_identity(index, identity)?;
        }
    }
    Ok(destination)
}

fn remove_regular_if_present<O: TransactionObserver + Clone>(
    working: &WorkingTransaction<O>,
    index: usize,
    path: &Path,
    change: TargetChange<'_>,
    operation: &'static str,
    sync_now: bool,
    dirty_dirs: Option<&mut BTreeSet<PathBuf>>,
) -> Result<(), TransactionError> {
    working.context.verify_root_and_lock()?;
    working.checkpoint(Checkpoint::DeleteBefore { index })?;
    match change {
        TargetChange::Publish(expected) => {
            if !working
                .verify_and_classify_entry(
                    index,
                    Some(expected),
                    "publication target generation changed at delete boundary",
                )?
                .is_old()
            {
                return Err(TransactionError::recovery(
                    &working.transaction_dir,
                    format!(
                        "publication target no longer matches its prior generation at delete boundary: {path:?}"
                    ),
                ));
            }
        }
        TargetChange::Restore(expected) => working.verify_rollback_change(index, path, expected)?,
    }
    if change.expects_existing() {
        working.checkpoint(Checkpoint::DeleteBoundary { index })?;
        working
            .context
            .remove_within_root(path, operation, sync_now, dirty_dirs)?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn remove_owned_regular_if_present(
    transaction_dir: &Path,
    path: &Path,
) -> Result<(), TransactionError> {
    match std::fs::symlink_metadata(path) {
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(TransactionError::operational(
            "inspect transaction cleanup file",
            path,
            source,
        )),
        Ok(metadata) if metadata.file_type().is_file() => {
            verify_private_file_link_count(path, &metadata)?;
            std::fs::remove_file(path).map_err(|source| {
                TransactionError::operational("remove transaction cleanup file", path, source)
            })
        }
        Ok(_) => Err(TransactionError::invalid_state(
            transaction_dir,
            format!("cleanup path is a symlink or non-regular file: {path:?}"),
        )),
    }
}

#[cfg(not(unix))]
fn open_verified_regular(path: &Path, evidence: &Path) -> Result<File, TransactionError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|source| {
        TransactionError::operational("inspect regular transaction file", path, source)
    })?;
    if !metadata.file_type().is_file() {
        return Err(TransactionError::invalid_state(
            evidence,
            format!("expected a regular file without symlink traversal: {path:?}"),
        ));
    }
    let file = File::open(path)
        .map_err(|source| TransactionError::operational("open regular file", path, source))?;
    verify_open_regular_identity(path, &file, "regular transaction file")?;
    Ok(file)
}

#[cfg(not(unix))]
fn verify_private_regular(path: &Path, evidence: &Path) -> Result<(), TransactionError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|source| {
        TransactionError::operational("inspect private transaction file", path, source)
    })?;
    if !metadata.file_type().is_file() {
        return Err(TransactionError::invalid_state(
            evidence,
            format!("private transaction path is a symlink or non-regular file: {path:?}"),
        ));
    }
    verify_private_file_mode(path, &metadata)?;
    let file = File::open(path).map_err(|source| {
        TransactionError::operational("open private transaction file", path, source)
    })?;
    verify_open_regular_identity(path, &file, "private transaction file")
}

fn verify_open_put_identity(
    path: &Path,
    file: &File,
    expected_mode: Option<u32>,
) -> Result<(), TransactionError> {
    let path_metadata = std::fs::symlink_metadata(path).map_err(|source| {
        TransactionError::operational("inspect deterministic publication file", path, source)
    })?;
    let file_metadata = file.metadata().map_err(|source| {
        TransactionError::operational("inspect open deterministic publication file", path, source)
    })?;
    if !path_metadata.file_type().is_file() || !file_metadata.is_file() {
        return Err(TransactionError::invalid_state(
            path,
            format!("deterministic publication path is a symlink or non-regular file: {path:?}"),
        ));
    }
    verify_private_file_link_count(path, &path_metadata)?;
    if expected_mode.is_some() && ordinary_file_mode(path, &path_metadata)? != expected_mode {
        return Err(TransactionError::invalid_state(
            path,
            format!("deterministic publication file has the wrong Unix mode: {path:?}"),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if path_metadata.dev() != file_metadata.dev() || path_metadata.ino() != file_metadata.ino()
        {
            return Err(TransactionError::invalid_state(
                path,
                "deterministic publication file identity changed",
            ));
        }
    }
    #[cfg(not(unix))]
    verify_open_regular_identity(path, file, "deterministic publication file")?;
    Ok(())
}

fn hash_verified_regular<O: TransactionObserver + Clone>(
    context: &RootContext<O>,
    path: &Path,
    evidence: &Path,
) -> Result<(same_file::Handle, u64, [u8; 32]), TransactionError> {
    let mut file = context.open_verified_regular_within_root(path, evidence)?;
    let identity =
        same_file::Handle::from_file(file.try_clone().map_err(|source| {
            TransactionError::operational("clone comparison file", path, source)
        })?)
        .map_err(|source| {
            TransactionError::operational("inspect comparison file identity", path, source)
        })?;
    let (len, sha256) = hash_open_regular(&mut file, path, evidence)?;
    Ok((identity, len, sha256))
}

fn hash_open_regular(
    file: &mut File,
    path: &Path,
    evidence: &Path,
) -> Result<(u64, [u8; 32]), TransactionError> {
    let expected_len = file
        .metadata()
        .map_err(|source| TransactionError::operational("inspect comparison file", path, source))?
        .len();
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0_u64;
    loop {
        let count = read_comparison_chunk(file, &mut buffer).map_err(|source| {
            TransactionError::operational("read comparison file", path, source)
        })?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
        total = total.saturating_add(count as u64);
    }
    if total != expected_len {
        return Err(TransactionError::invalid_state(
            evidence,
            format!("publication target length changed while reading: {path:?}"),
        ));
    }
    Ok((total, hasher.finalize().into()))
}

fn sync_dirty_directories(dirty_dirs: &mut BTreeSet<PathBuf>) -> Result<(), TransactionError> {
    for dir in std::mem::take(dirty_dirs) {
        sync_directory(&dir)?;
    }
    Ok(())
}

fn files_equal<O: TransactionObserver + Clone>(
    context: &RootContext<O>,
    left: &Path,
    right: &Path,
    evidence: &Path,
) -> Result<bool, TransactionError> {
    let left_path = left;
    let right_path = right;
    let mut left = context.open_verified_regular_within_root(left_path, evidence)?;
    let mut right = context.open_verified_regular_within_root(right_path, evidence)?;
    opened_files_equal(&mut left, &mut right, evidence)
}

fn target_matches_content<O: TransactionObserver + Clone, E: From<TransactionError>>(
    target: &Path,
    expected_identity: Option<&same_file::Handle>,
    expected: TargetContentGeneration,
    working: &WorkingTransaction<O>,
    checkpoint: &mut impl FnMut() -> Result<(), E>,
) -> Result<bool, E> {
    let expected_identity = expected_identity.ok_or_else(|| {
        TransactionError::invalid_state(
            &working.transaction_dir,
            "a missing target generation cannot carry an approved content digest",
        )
    })?;
    #[cfg(unix)]
    let mut file = working.context.open_regular_within_root(
        target,
        &working.transaction_dir,
        "open approved publication target",
        || format!("approved publication target is a symlink or non-regular file: {target:?}"),
    )?;
    #[cfg(not(unix))]
    let mut file = File::open(target).map_err(|source| {
        TransactionError::operational("open approved publication target", target, source)
    })?;
    let opened_identity = same_file::Handle::from_file(file.try_clone().map_err(|source| {
        TransactionError::operational("clone approved publication target", target, source)
    })?)
    .map_err(|source| {
        TransactionError::operational(
            "inspect approved publication target identity",
            target,
            source,
        )
    })?;
    if &opened_identity != expected_identity {
        return Ok(false);
    }
    let opened_metadata = file.metadata().map_err(|source| {
        TransactionError::operational("inspect approved publication target", target, source)
    })?;
    if !opened_metadata.is_file() || opened_metadata.len() != expected.length {
        return Ok(false);
    }

    if !reader_matches_content_pinned(&mut file, expected, target, checkpoint)? {
        return Ok(false);
    }

    let final_metadata = std::fs::symlink_metadata(target).map_err(|source| {
        TransactionError::operational("reinspect approved publication target", target, source)
    })?;
    if !final_metadata.file_type().is_file() || final_metadata.len() != expected.length {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if final_metadata.dev() != opened_metadata.dev()
            || final_metadata.ino() != opened_metadata.ino()
        {
            return Ok(false);
        }
    }
    #[cfg(not(unix))]
    {
        let final_identity = same_file::Handle::from_path(target).map_err(|source| {
            TransactionError::operational(
                "reinspect approved publication target identity",
                target,
                source,
            )
        })?;
        if &final_identity != expected_identity {
            return Ok(false);
        }
    }
    Ok(true)
}

fn reader_matches_content_pinned<E: From<TransactionError>>(
    reader: &mut impl Read,
    expected: TargetContentGeneration,
    target: &Path,
    checkpoint: &mut impl FnMut() -> Result<(), E>,
) -> Result<bool, E> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; BACKUP_CHUNK_BYTES];
    let mut remaining = expected.length;
    while remaining > 0 {
        checkpoint()?;
        let requested = usize::try_from(remaining.min(buffer.len() as u64))
            .expect("the bounded transaction buffer length fits usize");
        let read = read_comparison_chunk(reader, &mut buffer[..requested]).map_err(|source| {
            TransactionError::operational("hash approved publication target", target, source)
        })?;
        if read == 0 {
            return Ok(false);
        }
        hasher.update(&buffer[..read]);
        remaining -= read as u64;
    }
    let mut extra = [0u8; 1];
    checkpoint()?;
    if read_comparison_chunk(reader, &mut extra).map_err(|source| {
        TransactionError::operational("probe approved publication target length", target, source)
    })? != 0
    {
        return Ok(false);
    }
    let actual: [u8; 32] = hasher.finalize().into();
    Ok(actual == expected.sha256)
}

fn opened_files_equal(
    left: &mut File,
    right: &mut File,
    evidence: &Path,
) -> Result<bool, TransactionError> {
    let left_len = left
        .metadata()
        .map_err(|source| {
            TransactionError::operational("inspect comparison file", evidence, source)
        })?
        .len();
    let right_len = right
        .metadata()
        .map_err(|source| {
            TransactionError::operational("inspect comparison file", evidence, source)
        })?
        .len();
    if left_len != right_len {
        return Ok(false);
    }
    left.rewind().map_err(|source| {
        TransactionError::operational("rewind comparison file", evidence, source)
    })?;
    right.rewind().map_err(|source| {
        TransactionError::operational("rewind comparison file", evidence, source)
    })?;
    reader_contents_equal(left, right)
        .map_err(|source| TransactionError::operational("read comparison file", evidence, source))
}

fn reader_contents_equal(left: &mut impl Read, right: &mut impl Read) -> std::io::Result<bool> {
    let mut left_buffer = [0u8; 64 * 1024];
    let mut right_buffer = [0u8; 64 * 1024];
    // The pending ranges begin at the same logical stream offset.
    let mut left_pending = 0..0;
    let mut right_pending = 0..0;
    loop {
        if left_pending.is_empty() {
            left_pending = 0..read_comparison_chunk(left, &mut left_buffer)?;
        }
        if right_pending.is_empty() {
            right_pending = 0..read_comparison_chunk(right, &mut right_buffer)?;
        }

        let shared = left_pending.len().min(right_pending.len());
        if shared == 0 {
            return Ok(left_pending.is_empty() && right_pending.is_empty());
        }
        let left_next = left_pending.start + shared;
        let right_next = right_pending.start + shared;
        if left_buffer[left_pending.start..left_next]
            != right_buffer[right_pending.start..right_next]
        {
            return Ok(false);
        }
        left_pending.start = left_next;
        right_pending.start = right_next;
    }
}

fn read_comparison_chunk(reader: &mut impl Read, buffer: &mut [u8]) -> std::io::Result<usize> {
    loop {
        match reader.read(buffer) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}

fn stage_name(index: usize) -> String {
    format!("new-{index:08}")
}

fn backup_name(index: usize) -> String {
    format!("old-{index:08}")
}

fn put_name(index: usize) -> String {
    format!("put-{index:08}")
}

fn directory_is_empty(path: &Path) -> Result<bool, TransactionError> {
    Ok(std::fs::read_dir(path)
        .map_err(|source| {
            TransactionError::operational("read transaction directory", path, source)
        })?
        .next()
        .transpose()
        .map_err(|source| {
            TransactionError::operational("read transaction directory entry", path, source)
        })?
        .is_none())
}

fn transaction_id(root: &Path) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let process = u64::from(std::process::id());
    let mut first = std::collections::hash_map::DefaultHasher::new();
    (timestamp, process, counter, root).hash(&mut first);
    let first = first.finish();
    let mut second = std::collections::hash_map::DefaultHasher::new();
    (
        root,
        counter.rotate_left(17),
        timestamp.rotate_left(31),
        first,
    )
        .hash(&mut second);
    format!("{first:016x}{:016x}", second.finish())
}

#[cfg(any(test, not(unix)))]
fn set_private_create_mode(options: &mut OpenOptions) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = options;
}

fn verify_private_file_mode(
    path: &Path,
    metadata: &std::fs::Metadata,
) -> Result<(), TransactionError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(TransactionError::invalid_state(
                path,
                "transaction-owned file permissions are not owner-only",
            ));
        }
    }
    verify_private_file_link_count(path, metadata)
}

fn verify_private_file_link_count(
    path: &Path,
    metadata: &std::fs::Metadata,
) -> Result<(), TransactionError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(TransactionError::invalid_state(
                path,
                "transaction-owned file has an unexpected hard-link count",
            ));
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (path, metadata);
    }
    Ok(())
}

fn ordinary_file_mode(
    path: &Path,
    metadata: &std::fs::Metadata,
) -> Result<Option<u32>, TransactionError> {
    if !metadata.file_type().is_file() {
        return Err(TransactionError::invalid_state(
            path,
            "cannot capture permissions from a non-regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Ok(Some(metadata.permissions().mode() & 0o777))
    }
    #[cfg(not(unix))]
    {
        Ok(None)
    }
}

#[cfg(unix)]
pub(crate) fn is_nofollow_symlink_errno(errno: rustix::io::Errno) -> bool {
    #[cfg(any(target_os = "freebsd", target_os = "dragonfly"))]
    if errno == rustix::io::Errno::MLINK {
        return true;
    }
    #[cfg(target_os = "netbsd")]
    if errno == rustix::io::Errno::FTYPE {
        return true;
    }
    errno == rustix::io::Errno::LOOP
}

#[cfg(unix)]
pub(crate) fn clear_nonblocking(
    file: &File,
    path: &Path,
    operation: &'static str,
) -> Result<(), TransactionError> {
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};

    let flags = fcntl_getfl(file).map_err(|source| {
        TransactionError::operational(
            operation,
            path,
            std::io::Error::from_raw_os_error(source.raw_os_error()),
        )
    })?;
    if flags.contains(OFlags::NONBLOCK) {
        fcntl_setfl(file, flags.difference(OFlags::NONBLOCK)).map_err(|source| {
            TransactionError::operational(
                operation,
                path,
                std::io::Error::from_raw_os_error(source.raw_os_error()),
            )
        })?;
    }
    Ok(())
}

#[cfg(unix)]
fn open_directory_nofollow(
    path: &Path,
    operation: &'static str,
    evidence: &Path,
    non_dir_reason: impl FnOnce() -> String,
) -> Result<File, TransactionError> {
    use rustix::fs::{Mode, OFlags, open};

    match open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => Ok(File::from(fd)),
        Err(errno) if is_nofollow_symlink_errno(errno) || errno == rustix::io::Errno::NOTDIR => {
            Err(TransactionError::invalid_state(evidence, non_dir_reason()))
        }
        Err(errno) => Err(TransactionError::operational(
            operation,
            path,
            std::io::Error::from_raw_os_error(errno.raw_os_error()),
        )),
    }
}

#[cfg(unix)]
fn finalize_opened_regular_fd(
    fd: rustix::fd::OwnedFd,
    path: &Path,
    evidence: &Path,
    operation: &'static str,
    non_regular_reason: impl FnOnce() -> String,
) -> Result<File, TransactionError> {
    let file = File::from(fd);
    let metadata = file
        .metadata()
        .map_err(|source| TransactionError::operational("inspect opened file", path, source))?;
    if !metadata.file_type().is_file() {
        return Err(TransactionError::invalid_state(
            evidence,
            non_regular_reason(),
        ));
    }
    clear_nonblocking(&file, path, operation)?;
    Ok(file)
}

#[cfg(unix)]
fn map_open_regular_errno(
    errno: rustix::io::Errno,
    path: &Path,
    evidence: &Path,
    operation: &'static str,
    is_non_regular: impl FnOnce() -> bool,
    non_regular_reason: impl FnOnce() -> String,
) -> TransactionError {
    if is_nofollow_symlink_errno(errno) || errno == rustix::io::Errno::ISDIR || is_non_regular() {
        TransactionError::invalid_state(evidence, non_regular_reason())
    } else {
        TransactionError::operational(
            operation,
            path,
            std::io::Error::from_raw_os_error(errno.raw_os_error()),
        )
    }
}

#[cfg(unix)]
fn open_regular_at(
    parent: &File,
    name: &std::ffi::OsStr,
    path: &Path,
    evidence: &Path,
    access_flags: rustix::fs::OFlags,
    operation: &'static str,
    non_regular_reason: impl FnOnce() -> String,
) -> Result<File, TransactionError> {
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, openat, statat};

    let fd = match openat(
        parent,
        name,
        access_flags | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(errno) => {
            return Err(map_open_regular_errno(
                errno,
                path,
                evidence,
                operation,
                || {
                    statat(parent, name, AtFlags::SYMLINK_NOFOLLOW).is_ok_and(|stat| {
                        FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
                    })
                },
                non_regular_reason,
            ));
        }
    };
    finalize_opened_regular_fd(fd, path, evidence, operation, non_regular_reason)
}

#[cfg(unix)]
fn open_regular_at_optional(
    parent: &File,
    name: &std::ffi::OsStr,
    path: &Path,
    evidence: &Path,
    operation: &'static str,
    non_regular_reason: impl FnOnce() -> String,
) -> Result<Option<File>, TransactionError> {
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, openat, statat};

    let fd = match openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(errno) => {
            return Err(map_open_regular_errno(
                errno,
                path,
                evidence,
                operation,
                || {
                    statat(parent, name, AtFlags::SYMLINK_NOFOLLOW).is_ok_and(|stat| {
                        FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
                    })
                },
                non_regular_reason,
            ));
        }
    };
    finalize_opened_regular_fd(fd, path, evidence, operation, non_regular_reason).map(Some)
}

#[cfg(all(unix, test))]
fn open_regular_path_optional(
    path: &Path,
    evidence: &Path,
    operation: &'static str,
    non_regular_reason: impl FnOnce() -> String,
) -> Result<Option<File>, TransactionError> {
    use rustix::fs::{Mode, OFlags, open};

    let fd = match open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(errno) => {
            return Err(map_open_regular_errno(
                errno,
                path,
                evidence,
                operation,
                || {
                    std::fs::symlink_metadata(path)
                        .is_ok_and(|metadata| !metadata.file_type().is_file())
                },
                non_regular_reason,
            ));
        }
    };
    finalize_opened_regular_fd(fd, path, evidence, operation, non_regular_reason).map(Some)
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), TransactionError> {
    use rustix::fs::{Mode, OFlags, open};

    let fd = open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|source| {
        TransactionError::operational(
            "sync directory",
            path,
            std::io::Error::from_raw_os_error(source.raw_os_error()),
        )
    })?;
    File::from(fd)
        .sync_all()
        .map_err(|source| TransactionError::operational("sync directory", path, source))
}

#[cfg(not(unix))]
fn sync_directory(_path: &Path) -> Result<(), TransactionError> {
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checkpoint {
    StageBefore { index: usize },
    StageAfter { index: usize },
    PersistBefore { slot: StateSlot },
    PersistPrepared { slot: StateSlot },
    PersistAfter { slot: StateSlot },
    CommitBefore { index: usize },
    PublicationFrontier { next_index: usize },
    ReplaceBefore { index: usize },
    ReplaceBoundary { index: usize },
    DeleteBefore { index: usize },
    DeleteBoundary { index: usize },
    CommitAfter { index: usize },
    RollbackBefore { index: usize },
    RollbackAfter { index: usize },
    RecoveryBefore,
    RecoveryAfter,
    CleanupBefore,
    CleanupFileBefore { ordinal: usize },
    CleanupFileAfter { ordinal: usize },
    CleanupAfter,
}

#[cfg(test)]
mod tests;
