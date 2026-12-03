use crate::engine::TransactionError;
use crate::identity::FileIdentity;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

pub(crate) const JOURNAL_SCHEMA: &str = "merman-transaction";
pub(crate) const JOURNAL_VERSION: u32 = 2;
const MANIFEST_SCHEMA: &str = "merman-generation";
const LEGACY_MANIFEST_VERSION: u32 = 2;
const MANIFEST_VERSION: u32 = 3;
pub(crate) const MAX_STATE_BYTES: u64 = 1024 * 1024;
const MAX_ENTRIES: usize = 65_536;
const MAX_MANIFEST_ARTIFACTS: usize = MAX_ENTRIES - 1;
const MAX_COMPONENTS: usize = 1_024;
const MAX_ENCODED_COMPONENT_BYTES: usize = 8_192;
const RESERVED_COMPONENTS: [&str; 2] = [".merman.lock", ".merman.transaction"];

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RelativeTarget {
    components: Vec<OsString>,
}

impl RelativeTarget {
    pub fn from_absolute(
        root: impl AsRef<Path>,
        target: impl AsRef<Path>,
    ) -> Result<Self, TransactionError> {
        let requested_root = root.as_ref();
        let root = std::fs::canonicalize(requested_root).map_err(|source| {
            TransactionError::operational("canonicalize transaction root", requested_root, source)
        })?;
        let target = target.as_ref();
        if !target.is_absolute() {
            return Err(TransactionError::invalid_state(
                &root,
                format!("transaction target must be absolute: {target:?}"),
            ));
        }
        let relative = target
            .strip_prefix(requested_root)
            .or_else(|_| target.strip_prefix(&root))
            .map_err(|_| {
                TransactionError::invalid_state(
                    &root,
                    format!("transaction target escapes canonical root: {target:?}"),
                )
            })?;
        Self::from_relative_path(relative, &root)
    }

    pub fn to_path(&self, root: impl AsRef<Path>) -> Result<PathBuf, TransactionError> {
        self.validate()?;
        let mut result = root.as_ref().to_path_buf();
        for component in &self.components {
            result.push(component);
        }
        Ok(result)
    }

    #[cfg(test)]
    pub fn components(&self) -> impl ExactSizeIterator<Item = &OsStr> {
        self.components.iter().map(OsString::as_os_str)
    }

    #[cfg(test)]
    pub fn order(&self) -> &[OsString] {
        &self.components
    }

    fn from_relative_path(relative: &Path, evidence: &Path) -> Result<Self, TransactionError> {
        let components = relative
            .components()
            .map(|component| match component {
                Component::Normal(value) => Ok(value.to_os_string()),
                _ => Err(TransactionError::invalid_state(
                    evidence,
                    format!("transaction target contains a forbidden component: {relative:?}"),
                )),
            })
            .collect::<Result<Vec<_>, _>>()?;
        Self::from_components(components, evidence)
    }

    pub(crate) fn from_components(
        components: Vec<OsString>,
        _evidence: &Path,
    ) -> Result<Self, TransactionError> {
        let result = Self { components };
        result.validate()?;
        Ok(result)
    }

    pub(crate) fn from_encoded(
        components: Vec<String>,
        encoding: PathEncoding,
        evidence: &Path,
    ) -> Result<Self, TransactionError> {
        if encoding != PathEncoding::native() {
            return Err(TransactionError::invalid_state(
                evidence,
                format!(
                    "journal path encoding {:?} does not match this host ({:?})",
                    encoding,
                    PathEncoding::native()
                ),
            ));
        }
        if components.is_empty() || components.len() > MAX_COMPONENTS {
            return Err(TransactionError::invalid_state(
                evidence,
                "transaction target has an invalid component count",
            ));
        }
        let decoded = components
            .into_iter()
            .map(|component| decode_component(&component, evidence))
            .collect::<Result<Vec<_>, _>>()?;
        let result = Self {
            components: decoded,
        };
        result.validate()?;
        Ok(result)
    }

    pub(crate) fn encoded(&self) -> Result<Vec<String>, TransactionError> {
        self.validate()?;
        self.components
            .iter()
            .map(|component| encode_component(component))
            .collect()
    }

    fn collision_key(&self) -> Result<Vec<String>, TransactionError> {
        self.validate()?;
        self.components
            .iter()
            .map(|component| {
                if let Some(component) = component.to_str() {
                    let normalized = component
                        .nfc()
                        .flat_map(char::to_lowercase)
                        .collect::<String>();
                    encode_component(OsStr::new(&normalized))
                } else {
                    encode_ascii_casefolded_component(component)
                }
            })
            .collect()
    }

    fn validate(&self) -> Result<(), TransactionError> {
        if self.components.is_empty() || self.components.len() > MAX_COMPONENTS {
            return Err(TransactionError::invalid_state(
                Path::new(".merman.transaction"),
                "transaction target has an invalid component count",
            ));
        }
        for component in &self.components {
            validate_component(component)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenerationDialect {
    NativeBatchV1,
    Mmdc11_16_0,
    RustdocV1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactNamespace {
    directory: Vec<OsString>,
    stem: OsString,
    extension: OsString,
}

impl ArtifactNamespace {
    pub fn from_absolute(
        root: impl AsRef<Path>,
        directory: impl AsRef<Path>,
        stem: impl AsRef<OsStr>,
        extension: impl AsRef<OsStr>,
    ) -> Result<Self, TransactionError> {
        let requested_root = root.as_ref();
        let root = std::fs::canonicalize(requested_root).map_err(|source| {
            TransactionError::operational("canonicalize transaction root", requested_root, source)
        })?;
        let directory = directory.as_ref();
        if !directory.is_absolute() {
            return Err(TransactionError::invalid_state(
                &root,
                format!("artifact namespace directory must be absolute: {directory:?}"),
            ));
        }
        let relative = directory
            .strip_prefix(requested_root)
            .or_else(|_| directory.strip_prefix(&root))
            .map_err(|_| {
                TransactionError::invalid_state(
                    &root,
                    format!("artifact namespace escapes canonical root: {directory:?}"),
                )
            })?;
        let directory = relative
            .components()
            .map(|component| match component {
                Component::Normal(value) => Ok(value.to_os_string()),
                _ => Err(TransactionError::invalid_state(
                    &root,
                    format!("artifact namespace contains a forbidden component: {directory:?}"),
                )),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let namespace = Self {
            directory,
            stem: stem.as_ref().to_os_string(),
            extension: extension.as_ref().to_os_string(),
        };
        namespace.validate(&root)?;
        Ok(namespace)
    }

    pub fn target(&self, index: usize) -> Result<RelativeTarget, TransactionError> {
        if index == 0 {
            return Err(TransactionError::invalid_state(
                Path::new(".merman-manifest.json"),
                "artifact namespace indices start at one",
            ));
        }
        let mut components = self.directory.clone();
        components.push(numbered_file_name(&self.stem, index, &self.extension)?);
        RelativeTarget::from_components(components, Path::new(".merman-manifest.json"))
    }

    pub(crate) fn validate(&self, evidence: &Path) -> Result<(), TransactionError> {
        if self.directory.len() >= MAX_COMPONENTS
            || self.stem.is_empty()
            || self.extension.is_empty()
        {
            return Err(TransactionError::invalid_state(
                evidence,
                "artifact namespace has invalid directory, stem, or extension",
            ));
        }
        for component in &self.directory {
            validate_component(component)?;
        }
        let _ = self.target(1)?;
        Ok(())
    }

    fn validate_artifacts(
        &self,
        artifacts: &[RelativeTarget],
        evidence: &Path,
    ) -> Result<(), TransactionError> {
        let actual = artifacts.iter().collect::<HashSet<_>>();
        if actual.len() != artifacts.len() {
            return Err(TransactionError::invalid_state(
                evidence,
                "generation manifest contains duplicate artifacts",
            ));
        }
        for index in 1..=artifacts.len() {
            let expected = self.target(index)?;
            if !actual.contains(&expected) {
                return Err(TransactionError::invalid_state(
                    evidence,
                    "generation manifest artifacts are not exactly one contiguous numbered namespace",
                ));
            }
        }
        Ok(())
    }

    pub fn has_same_series_as(&self, other: &Self) -> bool {
        self.directory == other.directory && self.stem == other.stem
    }

    pub fn extension(&self) -> &OsStr {
        &self.extension
    }

    fn encoded(&self) -> Result<ArtifactNamespaceWire, TransactionError> {
        Ok(ArtifactNamespaceWire {
            directory: self
                .directory
                .iter()
                .map(|component| encode_component(component))
                .collect::<Result<Vec<_>, _>>()?,
            stem: encode_component(&self.stem)?,
            extension: encode_component(&self.extension)?,
        })
    }

    fn from_encoded(
        wire: ArtifactNamespaceWire,
        encoding: PathEncoding,
        evidence: &Path,
    ) -> Result<Self, TransactionError> {
        if encoding != PathEncoding::native() {
            return Err(TransactionError::invalid_state(
                evidence,
                "artifact namespace path encoding does not match this host",
            ));
        }
        if wire.directory.len() >= MAX_COMPONENTS {
            return Err(TransactionError::invalid_state(
                evidence,
                "artifact namespace has invalid directory, stem, or extension",
            ));
        }
        let namespace = Self {
            directory: wire
                .directory
                .into_iter()
                .map(|component| decode_component(&component, evidence))
                .collect::<Result<Vec<_>, _>>()?,
            stem: decode_component(&wire.stem, evidence)?,
            extension: decode_component(&wire.extension, evidence)?,
        };
        namespace.validate(evidence)?;
        Ok(namespace)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationOwner {
    dialect: GenerationDialect,
    owner: RelativeTarget,
    namespace: Option<ArtifactNamespace>,
}

impl GenerationOwner {
    pub fn new(
        dialect: GenerationDialect,
        owner: RelativeTarget,
        namespace: ArtifactNamespace,
    ) -> Result<Self, TransactionError> {
        owner.validate()?;
        namespace.validate(Path::new(".merman-manifest.json"))?;
        Ok(Self {
            dialect,
            owner,
            namespace: Some(namespace),
        })
    }

    pub fn rustdoc(owner: RelativeTarget) -> Result<Self, TransactionError> {
        owner.validate()?;
        Ok(Self {
            dialect: GenerationDialect::RustdocV1,
            owner,
            namespace: None,
        })
    }

    pub fn namespace(&self) -> Option<&ArtifactNamespace> {
        self.namespace.as_ref()
    }

    pub fn dialect(&self) -> GenerationDialect {
        self.dialect
    }

    pub fn has_same_subject_as(&self, other: &Self) -> bool {
        self.dialect == other.dialect && self.owner == other.owner
    }

    pub(crate) fn validate(&self, evidence: &Path) -> Result<(), TransactionError> {
        self.owner.validate()?;
        match (self.dialect, &self.namespace) {
            (GenerationDialect::RustdocV1, None) => Ok(()),
            (
                GenerationDialect::NativeBatchV1 | GenerationDialect::Mmdc11_16_0,
                Some(namespace),
            ) => namespace.validate(evidence),
            (GenerationDialect::RustdocV1, Some(_)) => Err(TransactionError::invalid_state(
                evidence,
                "Rustdoc transaction owner must not carry a numbered artifact namespace",
            )),
            (GenerationDialect::NativeBatchV1 | GenerationDialect::Mmdc11_16_0, None) => {
                Err(TransactionError::invalid_state(
                    evidence,
                    "batch transaction owner is missing its numbered artifact namespace",
                ))
            }
        }
    }

    fn encoded(&self) -> Result<GenerationOwnerWire, TransactionError> {
        Ok(GenerationOwnerWire {
            dialect: self.dialect,
            owner: self.owner.encoded()?,
            namespace: self
                .namespace
                .as_ref()
                .map(ArtifactNamespace::encoded)
                .transpose()?,
        })
    }

    fn from_encoded(
        wire: GenerationOwnerWire,
        encoding: PathEncoding,
        evidence: &Path,
    ) -> Result<Self, TransactionError> {
        let owner = RelativeTarget::from_encoded(wire.owner, encoding, evidence)?;
        let namespace = wire
            .namespace
            .map(|namespace| ArtifactNamespace::from_encoded(namespace, encoding, evidence))
            .transpose()?;
        let result = Self {
            dialect: wire.dialect,
            owner,
            namespace,
        };
        result.validate(evidence)?;
        Ok(result)
    }

    #[cfg(test)]
    pub(crate) fn test_fixture() -> Self {
        Self::new(
            GenerationDialect::NativeBatchV1,
            RelativeTarget::from_components(
                vec![OsString::from("document.md")],
                Path::new(".merman-manifest.json"),
            )
            .expect("test owner target is valid"),
            ArtifactNamespace {
                directory: Vec::new(),
                stem: OsString::from("artifact"),
                extension: OsString::from("svg"),
            },
        )
        .expect("test generation owner is valid")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum PathEncoding {
    #[serde(rename = "unix-bytes-hex")]
    UnixBytes,
    #[serde(rename = "windows-utf16-hex")]
    WindowsUtf16,
    #[serde(rename = "utf8-hex")]
    Utf8Hex,
}

impl PathEncoding {
    pub(crate) const fn native() -> Self {
        #[cfg(unix)]
        {
            Self::UnixBytes
        }
        #[cfg(windows)]
        {
            Self::WindowsUtf16
        }
        #[cfg(not(any(unix, windows)))]
        {
            Self::Utf8Hex
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransactionRole {
    Artifact,
    Manifest,
    Document,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransactionOperation {
    Write,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PriorState {
    Unknown,
    Missing,
    Present,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum JournalPhase {
    Staging,
    BackingUp,
    Publishing,
    RollingBack,
    RolledBack,
    Committed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JournalEntry {
    pub(crate) role: TransactionRole,
    pub(crate) operation: TransactionOperation,
    pub(crate) target: RelativeTarget,
    pub(crate) prior: PriorState,
    pub(crate) prior_mode: Option<u32>,
    pub(crate) installed_identity: Option<FileIdentity>,
}

#[derive(Debug, Clone)]
pub(crate) struct JournalState {
    pub(crate) id: String,
    pub(crate) owner: GenerationOwner,
    pub(crate) sequence: u64,
    pub(crate) phase: JournalPhase,
    pub(crate) next_index: usize,
    pub(crate) entries: Vec<JournalEntry>,
}

impl JournalState {
    pub(crate) fn encode(&self, evidence: &Path) -> Result<Vec<u8>, TransactionError> {
        self.validate(evidence)?;
        let wire = JournalWire {
            schema: JOURNAL_SCHEMA.to_owned(),
            version: JOURNAL_VERSION,
            id: self.id.clone(),
            owner: self.owner.encoded()?,
            path_encoding: PathEncoding::native(),
            sequence: self.sequence,
            phase: self.phase,
            next_index: self.next_index,
            entries: self
                .entries
                .iter()
                .map(|entry| {
                    Ok(JournalEntryWire {
                        role: entry.role,
                        operation: entry.operation,
                        target: entry.target.encoded()?,
                        prior: entry.prior,
                        prior_mode: entry.prior_mode,
                        installed_identity: entry.installed_identity,
                    })
                })
                .collect::<Result<Vec<_>, TransactionError>>()?,
        };
        serde_json::to_vec(&wire).map_err(|source| {
            TransactionError::invalid_state(
                evidence,
                format!("failed to encode transaction journal: {source}"),
            )
        })
    }

    pub(crate) fn decode_json_value(
        value: serde_json::Value,
        evidence: &Path,
    ) -> Result<Self, TransactionError> {
        let wire: JournalWire = serde_json::from_value(value).map_err(|source| {
            TransactionError::invalid_state(
                evidence,
                format!("transaction journal schema is invalid: {source}"),
            )
        })?;
        if wire.schema != JOURNAL_SCHEMA {
            return Err(TransactionError::invalid_state(
                evidence,
                format!("unsupported transaction journal schema {:?}", wire.schema),
            ));
        }
        if wire.version != JOURNAL_VERSION {
            return Err(TransactionError::invalid_state(
                evidence,
                format!("unsupported transaction journal version {}", wire.version),
            ));
        }
        if wire.path_encoding != PathEncoding::native() {
            return Err(TransactionError::invalid_state(
                evidence,
                format!(
                    "journal path encoding {:?} does not match this host ({:?})",
                    wire.path_encoding,
                    PathEncoding::native()
                ),
            ));
        }
        let state = Self {
            id: wire.id,
            owner: GenerationOwner::from_encoded(wire.owner, wire.path_encoding, evidence)?,
            sequence: wire.sequence,
            phase: wire.phase,
            next_index: wire.next_index,
            entries: wire
                .entries
                .into_iter()
                .map(|entry| {
                    Ok(JournalEntry {
                        role: entry.role,
                        operation: entry.operation,
                        target: RelativeTarget::from_encoded(
                            entry.target,
                            wire.path_encoding,
                            evidence,
                        )?,
                        prior: entry.prior,
                        prior_mode: entry.prior_mode,
                        installed_identity: entry.installed_identity,
                    })
                })
                .collect::<Result<Vec<_>, TransactionError>>()?,
        };
        state.validate(evidence)?;
        Ok(state)
    }

    pub(crate) fn validate(&self, evidence: &Path) -> Result<(), TransactionError> {
        validate_identifier(&self.id, evidence, "transaction")?;
        self.owner.validate(evidence)?;
        validate_entries(&self.entries, evidence)?;
        for (index, entry) in self.entries.iter().enumerate() {
            validate_prior_mode(entry, evidence)?;
            if entry.installed_identity.is_some()
                && !match (entry.prior, entry.operation, self.phase) {
                    (
                        PriorState::Missing,
                        TransactionOperation::Write,
                        JournalPhase::Publishing,
                    ) => index <= self.next_index,
                    (
                        PriorState::Missing,
                        TransactionOperation::Write,
                        JournalPhase::RollingBack
                        | JournalPhase::RolledBack
                        | JournalPhase::Committed,
                    )
                    | (
                        PriorState::Present,
                        TransactionOperation::Delete,
                        JournalPhase::RollingBack | JournalPhase::RolledBack,
                    ) => true,
                    _ => false,
                }
            {
                return Err(TransactionError::invalid_state(
                    evidence,
                    "journal entry has an installation identity outside a no-clobber install",
                ));
            }
        }
        if self.next_index > self.entries.len() {
            return Err(TransactionError::invalid_state(
                evidence,
                "transaction journal cursor exceeds its entry count",
            ));
        }
        match self.phase {
            JournalPhase::Staging | JournalPhase::BackingUp => {
                if self.next_index != 0
                    || self
                        .entries
                        .iter()
                        .any(|entry| entry.prior != PriorState::Unknown)
                {
                    return Err(TransactionError::invalid_state(
                        evidence,
                        "pre-publication journal has an invalid cursor or prior state",
                    ));
                }
            }
            JournalPhase::Publishing | JournalPhase::RollingBack => {
                if self
                    .entries
                    .iter()
                    .any(|entry| entry.prior == PriorState::Unknown)
                {
                    return Err(TransactionError::invalid_state(
                        evidence,
                        "publication journal is missing a prior state",
                    ));
                }
            }
            JournalPhase::RolledBack | JournalPhase::Committed => {
                let expected_index = if self.phase == JournalPhase::Committed {
                    self.entries.len()
                } else {
                    0
                };
                if self.next_index != expected_index
                    || self
                        .entries
                        .iter()
                        .any(|entry| entry.prior == PriorState::Unknown)
                {
                    return Err(TransactionError::invalid_state(
                        evidence,
                        "terminal journal has an invalid cursor or prior state",
                    ));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn compatible_with(
        &self,
        other: &Self,
        evidence: &Path,
    ) -> Result<(), TransactionError> {
        if self.id != other.id
            || self.owner != other.owner
            || self.entries.len() != other.entries.len()
        {
            return Err(TransactionError::invalid_state(
                evidence,
                "journal slots describe different transactions",
            ));
        }
        for (left, right) in self.entries.iter().zip(&other.entries) {
            if left.role != right.role
                || left.operation != right.operation
                || left.target != right.target
                || (left.prior != PriorState::Unknown
                    && right.prior != PriorState::Unknown
                    && left.prior != right.prior)
                || (left.prior_mode.is_some()
                    && right.prior_mode.is_some()
                    && left.prior_mode != right.prior_mode)
            {
                return Err(TransactionError::invalid_state(
                    evidence,
                    "journal slots describe incompatible transaction entries",
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn validate_successor(
        &self,
        newer: &Self,
        evidence: &Path,
    ) -> Result<(), TransactionError> {
        self.compatible_with(newer, evidence)?;
        if self.sequence.checked_add(1) != Some(newer.sequence) {
            return Err(TransactionError::invalid_state(
                evidence,
                "journal slot sequences are not consecutive",
            ));
        }
        let allowed = match (self.phase, newer.phase) {
            (JournalPhase::Staging, JournalPhase::BackingUp) => true,
            (JournalPhase::BackingUp, JournalPhase::Publishing) => true,
            (JournalPhase::Publishing, JournalPhase::Publishing) => {
                newer.next_index >= self.next_index && newer.next_index <= newer.entries.len()
            }
            (JournalPhase::Publishing, JournalPhase::RollingBack) => {
                newer.next_index >= self.next_index && newer.next_index <= newer.entries.len()
            }
            (JournalPhase::Publishing, JournalPhase::Committed) => {
                newer.next_index == newer.entries.len()
            }
            (JournalPhase::RollingBack, JournalPhase::RollingBack) => {
                // Keep newly persisted rollback cursors monotone via `min(index)` in
                // `WorkingTransaction::rollback_all_best_effort`, while still accepting legacy
                // v0.8-v0.10 rollback retry journals whose cursor moved forward to another
                // in-range entry index (`< entries.len()`). Rollback recovery always inspects
                // and restores every entry by observed generation rather than skipping entries
                // based on `next_index`. Jumping back up to `entries.len()` from a lower cursor
                // remains rejected.
                newer.next_index <= self.next_index || newer.next_index < newer.entries.len()
            }
            (JournalPhase::RollingBack, JournalPhase::RolledBack) => newer.next_index == 0,
            _ => false,
        };
        if !allowed {
            return Err(TransactionError::invalid_state(
                evidence,
                format!(
                    "journal slots contain an invalid transition from {:?} to {:?}",
                    self.phase, newer.phase
                ),
            ));
        }
        for (index, (old, new)) in self.entries.iter().zip(&newer.entries).enumerate() {
            if old.installed_identity == new.installed_identity {
                continue;
            }
            let allowed = new.installed_identity.is_some()
                && match (self.phase, newer.phase, new.prior, new.operation) {
                    (
                        JournalPhase::Publishing,
                        JournalPhase::Publishing,
                        PriorState::Missing,
                        TransactionOperation::Write,
                    ) => {
                        index == newer.next_index
                            && (old.installed_identity.is_none()
                                || (cfg!(windows) && self.next_index == newer.next_index))
                    }
                    (
                        JournalPhase::RollingBack,
                        JournalPhase::RollingBack,
                        PriorState::Present,
                        TransactionOperation::Delete,
                    ) => true,
                    _ => false,
                };
            if !allowed {
                return Err(TransactionError::invalid_state(
                    evidence,
                    "journal successor changed an installation identity outside its install step",
                ));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct JournalWire {
    schema: String,
    version: u32,
    id: String,
    owner: GenerationOwnerWire,
    path_encoding: PathEncoding,
    sequence: u64,
    phase: JournalPhase,
    next_index: usize,
    entries: Vec<JournalEntryWire>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GenerationOwnerWire {
    dialect: GenerationDialect,
    owner: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    namespace: Option<ArtifactNamespaceWire>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ArtifactNamespaceWire {
    directory: Vec<String>,
    stem: String,
    extension: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct JournalEntryWire {
    role: TransactionRole,
    operation: TransactionOperation,
    target: Vec<String>,
    prior: PriorState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prior_mode: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    installed_identity: Option<FileIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationManifest {
    generation_id: String,
    owner: GenerationOwner,
    document: Option<RelativeTarget>,
    artifacts: Vec<RelativeTarget>,
    artifact_contents: Option<Vec<([u8; 32], u64)>>,
}

impl GenerationManifest {
    pub fn new(
        generation_id: impl Into<String>,
        owner: GenerationOwner,
        document: Option<RelativeTarget>,
        mut artifacts: Vec<RelativeTarget>,
    ) -> Result<Self, TransactionError> {
        let generation_id = generation_id.into();
        validate_identifier(
            &generation_id,
            Path::new(".merman-manifest.json"),
            "generation",
        )?;
        owner.validate(Path::new(".merman-manifest.json"))?;
        if artifacts.len() > MAX_MANIFEST_ARTIFACTS {
            return Err(TransactionError::invalid_state(
                Path::new(".merman-manifest.json"),
                "generation manifest has too many artifacts",
            ));
        }
        owner
            .namespace
            .as_ref()
            .ok_or_else(|| {
                TransactionError::invalid_state(
                    Path::new(".merman-manifest.json"),
                    "generation manifest owner is missing its numbered artifact namespace",
                )
            })?
            .validate_artifacts(&artifacts, Path::new(".merman-manifest.json"))?;
        artifacts.sort();
        if artifacts.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(TransactionError::invalid_state(
                Path::new(".merman-manifest.json"),
                "generation manifest contains duplicate artifacts",
            ));
        }
        if document
            .as_ref()
            .is_some_and(|document| artifacts.contains(document))
        {
            return Err(TransactionError::invalid_state(
                Path::new(".merman-manifest.json"),
                "generation manifest document is also listed as an artifact",
            ));
        }
        for target in artifacts.iter().chain(document.iter()) {
            target.validate()?;
        }
        let mut collision_keys =
            HashSet::with_capacity(artifacts.len() + usize::from(document.is_some()));
        for target in artifacts.iter().chain(document.iter()) {
            if !collision_keys.insert(target.collision_key()?) {
                return Err(TransactionError::invalid_state(
                    Path::new(".merman-manifest.json"),
                    "generation manifest contains targets that collide under portable Unicode normalization and case folding",
                ));
            }
        }
        Ok(Self {
            generation_id,
            owner,
            document,
            artifacts,
            artifact_contents: None,
        })
    }

    /// Records the SHA-256 and byte length of every artifact written by this generation.
    pub fn new_with_artifact_digests(
        generation_id: impl Into<String>,
        owner: GenerationOwner,
        document: Option<RelativeTarget>,
        mut artifacts: Vec<(RelativeTarget, ([u8; 32], u64))>,
    ) -> Result<Self, TransactionError> {
        artifacts.sort_by(|left, right| left.0.cmp(&right.0));
        let (targets, contents) = artifacts.into_iter().unzip();
        let mut manifest = Self::new(generation_id, owner, document, targets)?;
        manifest.artifact_contents = Some(contents);
        Ok(manifest)
    }

    #[cfg(test)]
    pub fn generation_id(&self) -> &str {
        &self.generation_id
    }

    pub fn owner(&self) -> &GenerationOwner {
        &self.owner
    }

    pub fn document(&self) -> Option<&RelativeTarget> {
        self.document.as_ref()
    }

    pub fn artifacts(&self) -> &[RelativeTarget] {
        &self.artifacts
    }

    /// Returns the recorded content digest, if this manifest carries one for the target.
    pub fn artifact_sha256(&self, target: &RelativeTarget) -> Option<[u8; 32]> {
        self.artifact_content(target).map(|(sha256, _)| sha256)
    }

    /// Returns the recorded byte length, if this manifest carries one for the target.
    pub fn artifact_bytes(&self, target: &RelativeTarget) -> Option<u64> {
        self.artifact_content(target).map(|(_, bytes)| bytes)
    }

    fn artifact_content(&self, target: &RelativeTarget) -> Option<([u8; 32], u64)> {
        let index = self.artifacts.binary_search(target).ok()?;
        self.artifact_contents
            .as_ref()
            .map(|contents| contents[index])
    }

    pub fn encode(&self) -> Result<Vec<u8>, TransactionError> {
        let wire = ManifestWire {
            schema: MANIFEST_SCHEMA.to_owned(),
            version: if self.artifact_contents.is_some() {
                MANIFEST_VERSION
            } else {
                LEGACY_MANIFEST_VERSION
            },
            generation_id: self.generation_id.clone(),
            owner: self.owner.encoded()?,
            path_encoding: PathEncoding::native(),
            document: self
                .document
                .as_ref()
                .map(RelativeTarget::encoded)
                .transpose()?,
            artifacts: self
                .artifacts
                .iter()
                .map(RelativeTarget::encoded)
                .collect::<Result<Vec<_>, _>>()?,
            artifact_sha256: self.artifact_contents.as_ref().map(|contents| {
                contents
                    .iter()
                    .map(|(sha256, _)| hex_encode(sha256))
                    .collect()
            }),
            artifact_bytes: self
                .artifact_contents
                .as_ref()
                .map(|contents| contents.iter().map(|(_, bytes)| *bytes).collect()),
        };
        let bytes = serde_json::to_vec_pretty(&wire).map_err(|source| {
            TransactionError::invalid_state(
                Path::new(".merman-manifest.json"),
                format!("failed to encode generation manifest: {source}"),
            )
        })?;
        if bytes.len() as u64 > MAX_STATE_BYTES {
            return Err(TransactionError::invalid_state(
                Path::new(".merman-manifest.json"),
                "generation manifest exceeds the hard state-size limit",
            ));
        }
        Ok(bytes)
    }

    pub fn decode_bounded(bytes: &[u8], root: impl AsRef<Path>) -> Result<Self, TransactionError> {
        let root = root.as_ref();
        if bytes.len() as u64 > MAX_STATE_BYTES {
            return Err(TransactionError::invalid_state(
                root,
                "generation manifest exceeds the hard state-size limit",
            ));
        }
        let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|source| {
            TransactionError::invalid_state(
                root,
                format!("generation manifest JSON is malformed: {source}"),
            )
        })?;
        let schema = value.get("schema").and_then(serde_json::Value::as_str);
        let version = value
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .and_then(|version| u32::try_from(version).ok());
        if schema != Some(MANIFEST_SCHEMA)
            || !matches!(version, Some(LEGACY_MANIFEST_VERSION | MANIFEST_VERSION))
        {
            return Err(TransactionError::invalid_state(
                root,
                format!("unsupported generation manifest schema/version {schema:?}/{version:?}"),
            ));
        }
        let content_fields = ["artifact_sha256", "artifact_bytes"];
        if version == Some(LEGACY_MANIFEST_VERSION)
            && content_fields
                .iter()
                .any(|field| value.get(field).is_some())
        {
            return Err(TransactionError::invalid_state(
                root,
                "generation manifest version 2 cannot include artifact_sha256 or artifact_bytes",
            ));
        }
        let wire: ManifestWire = serde_json::from_value(value).map_err(|source| {
            TransactionError::invalid_state(
                root,
                format!("generation manifest schema is invalid: {source}"),
            )
        })?;
        if wire.path_encoding != PathEncoding::native() {
            return Err(TransactionError::invalid_state(
                root,
                "generation manifest path encoding does not match this host",
            ));
        }
        if wire.artifacts.len() > MAX_MANIFEST_ARTIFACTS {
            return Err(TransactionError::invalid_state(
                root,
                "generation manifest has too many artifacts",
            ));
        }
        let owner = GenerationOwner::from_encoded(wire.owner, wire.path_encoding, root)?;
        let document = wire
            .document
            .map(|target| RelativeTarget::from_encoded(target, wire.path_encoding, root))
            .transpose()?;
        let artifacts = wire
            .artifacts
            .into_iter()
            .map(|target| RelativeTarget::from_encoded(target, wire.path_encoding, root))
            .collect::<Result<Vec<_>, _>>()?;
        let manifest = if wire.version == MANIFEST_VERSION {
            let (Some(digests), Some(lengths)) = (wire.artifact_sha256, wire.artifact_bytes) else {
                return Err(TransactionError::invalid_state(
                    root,
                    "generation manifest version 3 requires artifact_sha256 and artifact_bytes",
                ));
            };
            if digests.len() != artifacts.len() {
                return Err(TransactionError::invalid_state(
                    root,
                    "generation manifest artifact_sha256 count does not match artifacts",
                ));
            }
            if lengths.len() != artifacts.len() {
                return Err(TransactionError::invalid_state(
                    root,
                    "generation manifest artifact_bytes count does not match artifacts",
                ));
            }
            let artifacts = artifacts
                .into_iter()
                .zip(digests)
                .zip(lengths)
                .map(|((target, digest), length)| {
                    Ok((target, (decode_artifact_sha256(&digest, root)?, length)))
                })
                .collect::<Result<Vec<_>, TransactionError>>()?;
            Self::new_with_artifact_digests(wire.generation_id, owner, document, artifacts)?
        } else {
            Self::new(wire.generation_id, owner, document, artifacts)?
        };
        for target in manifest.artifacts.iter().chain(manifest.document.iter()) {
            let _ = target.to_path(root)?;
        }
        Ok(manifest)
    }

    /// Maximum encoded size accepted by [`Self::decode_bounded`].
    pub const MAX_ENCODED_BYTES: usize = MAX_STATE_BYTES as usize;

    pub fn read_bounded(
        path: impl AsRef<Path>,
        root: impl AsRef<Path>,
    ) -> Result<Self, TransactionError> {
        let path = path.as_ref();
        let mut file = open_regular_for_read(path)?;
        let bytes = read_at_most(&mut file, MAX_STATE_BYTES, path)?;
        Self::decode_bounded(&bytes, root)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestWire {
    schema: String,
    version: u32,
    generation_id: String,
    owner: GenerationOwnerWire,
    path_encoding: PathEncoding,
    document: Option<Vec<String>>,
    artifacts: Vec<Vec<String>>,
    /// Digests are in the same order as `artifacts`. Legacy manifests omit this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    artifact_sha256: Option<Vec<String>>,
    /// Byte lengths are in the same order as `artifacts`. Legacy manifests omit this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    artifact_bytes: Option<Vec<u64>>,
}

pub(crate) fn validate_entries(
    entries: &[JournalEntry],
    evidence: &Path,
) -> Result<(), TransactionError> {
    if entries.is_empty() || entries.len() > MAX_ENTRIES {
        return Err(TransactionError::invalid_state(
            evidence,
            "transaction journal has an invalid entry count",
        ));
    }
    let mut seen = HashSet::with_capacity(entries.len());
    let mut collision_keys = HashSet::with_capacity(entries.len());
    let mut manifest_count = 0usize;
    let mut document_count = 0usize;
    let mut previous_artifact: Option<&RelativeTarget> = None;
    let mut reached_manifest = false;
    let mut reached_document = false;
    for (index, entry) in entries.iter().enumerate() {
        entry.target.validate()?;
        if !seen.insert(entry.target.clone()) {
            return Err(TransactionError::invalid_state(
                evidence,
                "transaction journal contains duplicate targets",
            ));
        }
        if !collision_keys.insert(entry.target.collision_key()?) {
            return Err(TransactionError::invalid_state(
                evidence,
                "transaction journal contains targets that collide under ASCII case folding",
            ));
        }
        match entry.role {
            TransactionRole::Artifact => {
                if reached_manifest || reached_document {
                    return Err(TransactionError::invalid_state(
                        evidence,
                        "artifact entries must precede manifest and document entries",
                    ));
                }
                if previous_artifact.is_some_and(|previous| previous >= &entry.target) {
                    return Err(TransactionError::invalid_state(
                        evidence,
                        "artifact entries are not in strict lexical order",
                    ));
                }
                previous_artifact = Some(&entry.target);
            }
            TransactionRole::Manifest => {
                reached_manifest = true;
                manifest_count += 1;
                if entry.operation != TransactionOperation::Write || reached_document {
                    return Err(TransactionError::invalid_state(
                        evidence,
                        "manifest must be one write after every artifact",
                    ));
                }
            }
            TransactionRole::Document => {
                reached_document = true;
                document_count += 1;
                if entry.operation != TransactionOperation::Write || index + 1 != entries.len() {
                    return Err(TransactionError::invalid_state(
                        evidence,
                        "document must be an optional final write",
                    ));
                }
            }
        }
        if entry.operation == TransactionOperation::Delete
            && entry.role != TransactionRole::Artifact
        {
            return Err(TransactionError::invalid_state(
                evidence,
                "only artifact entries may delete a target",
            ));
        }
    }
    if manifest_count != 1 || document_count > 1 {
        return Err(TransactionError::invalid_state(
            evidence,
            "transaction requires exactly one manifest and at most one document",
        ));
    }
    Ok(())
}

fn validate_prior_mode(entry: &JournalEntry, evidence: &Path) -> Result<(), TransactionError> {
    match entry.prior {
        PriorState::Unknown | PriorState::Missing if entry.prior_mode.is_some() => {
            Err(TransactionError::invalid_state(
                evidence,
                "journal entry has a mode without a prior file",
            ))
        }
        PriorState::Present => {
            #[cfg(unix)]
            {
                let Some(mode) = entry.prior_mode else {
                    return Err(TransactionError::invalid_state(
                        evidence,
                        "journal entry for a prior file is missing its ordinary Unix mode",
                    ));
                };
                if mode & !0o777 != 0 {
                    return Err(TransactionError::invalid_state(
                        evidence,
                        "journal entry contains non-ordinary Unix mode bits",
                    ));
                }
            }
            #[cfg(not(unix))]
            if entry.prior_mode.is_some() {
                return Err(TransactionError::invalid_state(
                    evidence,
                    "journal entry contains Unix mode bits on a non-Unix host",
                ));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

pub(crate) fn validate_identifier(
    value: &str,
    evidence: &Path,
    kind: &str,
) -> Result<(), TransactionError> {
    if value.len() != 32
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(TransactionError::invalid_state(
            evidence,
            format!("{kind} id must be exactly 32 lowercase hexadecimal characters"),
        ));
    }
    Ok(())
}

pub(crate) fn read_at_most(
    file: &mut File,
    limit: u64,
    path: &Path,
) -> Result<Vec<u8>, TransactionError> {
    let length = file
        .metadata()
        .map_err(|source| TransactionError::operational("inspect state file", path, source))?
        .len();
    if length > limit {
        return Err(TransactionError::invalid_state(
            path,
            format!("state file exceeds the hard {limit}-byte limit"),
        ));
    }
    let mut bytes = Vec::with_capacity(length as usize);
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| TransactionError::operational("read state file", path, source))?;
    if bytes.len() as u64 > limit {
        return Err(TransactionError::invalid_state(
            path,
            format!("state file exceeds the hard {limit}-byte limit"),
        ));
    }
    Ok(bytes)
}

fn validate_component(component: &OsStr) -> Result<(), TransactionError> {
    if component.is_empty() {
        return Err(TransactionError::invalid_state(
            Path::new(".merman.transaction"),
            "transaction target contains an empty component",
        ));
    }
    let mut parsed = Path::new(component).components();
    if !matches!(parsed.next(), Some(Component::Normal(value)) if value == component)
        || parsed.next().is_some()
    {
        return Err(TransactionError::invalid_state(
            Path::new(".merman.transaction"),
            format!("transaction target contains a forbidden component: {component:?}"),
        ));
    }
    if RESERVED_COMPONENTS
        .iter()
        .any(|reserved| component_ascii_eq_ignore_case(component, reserved))
    {
        return Err(TransactionError::invalid_state(
            Path::new(".merman.transaction"),
            format!("transaction target uses reserved component {component:?}"),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        if component.as_bytes().contains(&0) {
            return Err(TransactionError::invalid_state(
                Path::new(".merman.transaction"),
                "transaction target component contains NUL",
            ));
        }
    }
    let encoded = encode_component(component)?;
    if encoded.is_empty() || encoded.len() > MAX_ENCODED_COMPONENT_BYTES {
        return Err(TransactionError::invalid_state(
            Path::new(".merman.transaction"),
            "transaction target component exceeds the hard encoding limit",
        ));
    }
    #[cfg(windows)]
    validate_windows_component(component)?;
    Ok(())
}

fn numbered_file_name(
    stem: &OsStr,
    index: usize,
    extension: &OsStr,
) -> Result<OsString, TransactionError> {
    let mut name = stem.to_os_string();
    name.push(format!("-{index}."));
    name.push(extension);
    validate_component(&name)?;
    Ok(name)
}

#[cfg(windows)]
fn validate_windows_component(component: &OsStr) -> Result<(), TransactionError> {
    use std::os::windows::ffi::OsStrExt;

    let units = component.encode_wide().collect::<Vec<_>>();
    if units.contains(&0)
        || units.iter().any(|unit| {
            *unit < 0x20
                || matches!(
                    *unit,
                    value
                        if value == b'/' as u16
                            || value == b'\\' as u16
                            || value == b':' as u16
                            || value == b'<' as u16
                            || value == b'>' as u16
                            || value == b'"' as u16
                            || value == b'|' as u16
                            || value == b'?' as u16
                            || value == b'*' as u16
                )
        })
        || units
            .last()
            .is_some_and(|unit| *unit == b'.' as u16 || *unit == b' ' as u16)
    {
        return Err(TransactionError::invalid_state(
            Path::new(".merman.transaction"),
            format!("transaction target contains an unsafe Windows component: {component:?}"),
        ));
    }
    let component_text = component.to_string_lossy();
    let reserved = crate::is_windows_reserved_device_name(&component_text);
    if reserved {
        return Err(TransactionError::invalid_state(
            Path::new(".merman.transaction"),
            format!("transaction target uses a reserved Windows device name: {component:?}"),
        ));
    }
    Ok(())
}

pub(crate) fn encode_component(component: &OsStr) -> Result<String, TransactionError> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(hex_encode(component.as_bytes()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let mut encoded = String::new();
        for unit in component.encode_wide() {
            use std::fmt::Write as _;
            write!(&mut encoded, "{unit:04x}").expect("writing into a String cannot fail");
        }
        Ok(encoded)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let value = component.to_str().ok_or_else(|| {
            TransactionError::invalid_state(
                Path::new(".merman.transaction"),
                "transaction target component is not valid UTF-8 on this platform",
            )
        })?;
        Ok(hex_encode(value.as_bytes()))
    }
}

fn encode_ascii_casefolded_component(component: &OsStr) -> Result<String, TransactionError> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let bytes = component
            .as_bytes()
            .iter()
            .map(u8::to_ascii_lowercase)
            .collect::<Vec<_>>();
        Ok(hex_encode(&bytes))
    }
    #[cfg(windows)]
    {
        use std::fmt::Write as _;
        use std::os::windows::ffi::OsStrExt;

        let mut encoded = String::new();
        for unit in component.encode_wide() {
            let folded = if unit <= u16::from(u8::MAX) {
                u16::from((unit as u8).to_ascii_lowercase())
            } else {
                unit
            };
            write!(&mut encoded, "{folded:04x}").expect("writing into a String cannot fail");
        }
        Ok(encoded)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let value = component.to_str().ok_or_else(|| {
            TransactionError::invalid_state(
                Path::new(".merman.transaction"),
                "transaction target component is not valid UTF-8 on this platform",
            )
        })?;
        Ok(hex_encode(
            &value
                .as_bytes()
                .iter()
                .map(u8::to_ascii_lowercase)
                .collect::<Vec<_>>(),
        ))
    }
}

fn component_ascii_eq_ignore_case(component: &OsStr, expected: &str) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        component
            .as_bytes()
            .eq_ignore_ascii_case(expected.as_bytes())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let expected = expected.encode_utf16().collect::<Vec<_>>();
        let actual = component.encode_wide().collect::<Vec<_>>();
        actual.len() == expected.len()
            && actual.iter().zip(expected).all(|(actual, expected)| {
                if *actual <= u16::from(u8::MAX) && expected <= u16::from(u8::MAX) {
                    (*actual as u8).eq_ignore_ascii_case(&(expected as u8))
                } else {
                    *actual == expected
                }
            })
    }
    #[cfg(not(any(unix, windows)))]
    {
        component
            .to_str()
            .is_some_and(|component| component.eq_ignore_ascii_case(expected))
    }
}

fn decode_component(encoded: &str, evidence: &Path) -> Result<OsString, TransactionError> {
    if encoded.is_empty() || encoded.len() > MAX_ENCODED_COMPONENT_BYTES {
        return Err(TransactionError::invalid_state(
            evidence,
            "journal target component has an invalid encoded length",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Ok(OsString::from_vec(hex_decode(encoded, evidence)?))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        if !encoded.len().is_multiple_of(4)
            || !encoded.bytes().all(|byte| byte.is_ascii_hexdigit())
            || encoded.bytes().any(|byte| byte.is_ascii_uppercase())
        {
            return Err(TransactionError::invalid_state(
                evidence,
                "journal Windows path component is not UTF-16 hexadecimal",
            ));
        }
        let units = encoded
            .as_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| {
                let value = std::str::from_utf8(chunk).expect("ASCII hex is valid UTF-8");
                u16::from_str_radix(value, 16).expect("validated hexadecimal")
            })
            .collect::<Vec<_>>();
        Ok(OsString::from_wide(&units))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let bytes = hex_decode(encoded, evidence)?;
        let decoded = String::from_utf8(bytes).map_err(|_| {
            TransactionError::invalid_state(
                evidence,
                "journal UTF-8 path component contains invalid bytes",
            )
        })?;
        Ok(OsString::from(decoded))
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        result.push(HEX[(byte >> 4) as usize] as char);
        result.push(HEX[(byte & 0x0f) as usize] as char);
    }
    result
}

fn hex_decode(encoded: &str, evidence: &Path) -> Result<Vec<u8>, TransactionError> {
    if !encoded.len().is_multiple_of(2) || !encoded.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(TransactionError::invalid_state(
            evidence,
            "journal path component is not lowercase hexadecimal",
        ));
    }
    if encoded.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return Err(TransactionError::invalid_state(
            evidence,
            "journal path component must use lowercase hexadecimal",
        ));
    }
    encoded
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|chunk| {
            let value = std::str::from_utf8(chunk).expect("ASCII hex is valid UTF-8");
            u8::from_str_radix(value, 16).map_err(|_| {
                TransactionError::invalid_state(
                    evidence,
                    "journal path component contains invalid hexadecimal",
                )
            })
        })
        .collect()
}

fn decode_artifact_sha256(encoded: &str, evidence: &Path) -> Result<[u8; 32], TransactionError> {
    let invalid = || {
        TransactionError::invalid_state(
            evidence,
            "generation manifest artifact SHA-256 must be 64 lowercase hexadecimal characters",
        )
    };
    if encoded.len() != 64
        || !encoded
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(invalid());
    }
    hex_decode(encoded, evidence)?
        .try_into()
        .map_err(|_| invalid())
}

#[cfg(unix)]
fn open_regular_for_read(path: &Path) -> Result<File, TransactionError> {
    use rustix::fs::{Mode, OFlags, open};
    use std::os::unix::fs::MetadataExt;

    let fd = match open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(errno)
            if crate::engine::is_nofollow_symlink_errno(errno)
                || errno == rustix::io::Errno::ISDIR =>
        {
            return Err(TransactionError::invalid_state(
                path,
                "state path is a symlink or non-regular file",
            ));
        }
        Err(errno) => {
            if std::fs::symlink_metadata(path).is_ok_and(|metadata| !metadata.file_type().is_file())
            {
                return Err(TransactionError::invalid_state(
                    path,
                    "state path is a symlink or non-regular file",
                ));
            }
            return Err(TransactionError::operational(
                "open state file",
                path,
                std::io::Error::from_raw_os_error(errno.raw_os_error()),
            ));
        }
    };
    let file = File::from(fd);
    let opened = file
        .metadata()
        .map_err(|source| TransactionError::operational("inspect open state file", path, source))?;
    if !opened.file_type().is_file() {
        return Err(TransactionError::invalid_state(
            path,
            "opened state object is not a regular file",
        ));
    }
    crate::engine::clear_nonblocking(&file, path, "open state file")?;
    let current = std::fs::symlink_metadata(path).map_err(|source| {
        TransactionError::operational("inspect state path identity", path, source)
    })?;
    if !current.file_type().is_file() {
        return Err(TransactionError::invalid_state(
            path,
            "state path is a symlink or non-regular file",
        ));
    }
    if opened.dev() != current.dev() || opened.ino() != current.ino() {
        return Err(TransactionError::invalid_state(
            path,
            "state path identity changed while it was opened",
        ));
    }
    Ok(file)
}

#[cfg(not(unix))]
fn open_regular_for_read(path: &Path) -> Result<File, TransactionError> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|source| TransactionError::operational("inspect state file", path, source))?;
    if !metadata.file_type().is_file() {
        return Err(TransactionError::invalid_state(
            path,
            "state path is a symlink or non-regular file",
        ));
    }
    let file = File::open(path)
        .map_err(|source| TransactionError::operational("open state file", path, source))?;
    let opened = file
        .metadata()
        .map_err(|source| TransactionError::operational("inspect open state file", path, source))?;
    if !opened.is_file() {
        return Err(TransactionError::invalid_state(
            path,
            "opened state object is not a regular file",
        ));
    }
    let handle = same_file::Handle::from_file(
        file.try_clone()
            .map_err(|source| TransactionError::operational("clone state file", path, source))?,
    )
    .map_err(|source| TransactionError::operational("inspect open state identity", path, source))?;
    let current = same_file::Handle::from_path(path).map_err(|source| {
        TransactionError::operational("inspect state path identity", path, source)
    })?;
    if handle != current {
        return Err(TransactionError::invalid_state(
            path,
            "state path identity changed while it was opened",
        ));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_namespace_from_encoded_checks_encoding_before_decoding_components() {
        let foreign_encoding = match PathEncoding::native() {
            PathEncoding::UnixBytes => PathEncoding::WindowsUtf16,
            PathEncoding::WindowsUtf16 | PathEncoding::Utf8Hex => PathEncoding::UnixBytes,
        };
        let wire = ArtifactNamespaceWire {
            directory: vec!["not-valid-hex".to_owned()],
            stem: "not-valid-hex".to_owned(),
            extension: "not-valid-hex".to_owned(),
        };
        let err = ArtifactNamespace::from_encoded(
            wire,
            foreign_encoding,
            Path::new(".merman-manifest.json"),
        )
        .expect_err("non-native path encoding must fail before hex decoding");
        assert!(
            matches!(err, TransactionError::InvalidState { ref reason, .. }
                if reason.contains("path encoding does not match this host")),
            "expected upfront encoding mismatch error, got {err:?}"
        );
    }

    #[test]
    fn artifact_namespace_from_encoded_checks_component_limit_before_decoding_components() {
        let wire = ArtifactNamespaceWire {
            directory: vec!["not-valid-hex".to_owned(); MAX_COMPONENTS],
            stem: "not-valid-hex".to_owned(),
            extension: "not-valid-hex".to_owned(),
        };
        let err = ArtifactNamespace::from_encoded(
            wire,
            PathEncoding::native(),
            Path::new(".merman-manifest.json"),
        )
        .expect_err("directory count at MAX_COMPONENTS must fail before hex decoding");
        assert!(
            matches!(err, TransactionError::InvalidState { ref reason, .. }
                if reason.contains("invalid directory, stem, or extension")),
            "expected upfront component limit error, got {err:?}"
        );
    }

    #[test]
    fn rolling_back_successor_enforces_upper_bound_and_accepts_monotone_or_legacy_cursors() {
        let evidence = Path::new(".merman.transaction");
        let make_state = |sequence: u64, next_index: usize| JournalState {
            id: "0123456789abcdef0123456789abcdef".to_owned(),
            owner: GenerationOwner::test_fixture(),
            sequence,
            phase: JournalPhase::RollingBack,
            next_index,
            entries: vec![
                JournalEntry {
                    role: TransactionRole::Artifact,
                    operation: TransactionOperation::Write,
                    target: RelativeTarget::from_components(
                        vec![OsString::from("a.svg")],
                        evidence,
                    )
                    .expect("valid target"),
                    prior: PriorState::Missing,
                    prior_mode: None,
                    installed_identity: None,
                },
                JournalEntry {
                    role: TransactionRole::Artifact,
                    operation: TransactionOperation::Write,
                    target: RelativeTarget::from_components(
                        vec![OsString::from("b.svg")],
                        evidence,
                    )
                    .expect("valid target"),
                    prior: PriorState::Missing,
                    prior_mode: None,
                    installed_identity: None,
                },
                JournalEntry {
                    role: TransactionRole::Artifact,
                    operation: TransactionOperation::Write,
                    target: RelativeTarget::from_components(
                        vec![OsString::from("c.svg")],
                        evidence,
                    )
                    .expect("valid target"),
                    prior: PriorState::Missing,
                    prior_mode: None,
                    installed_identity: None,
                },
                JournalEntry {
                    role: TransactionRole::Manifest,
                    operation: TransactionOperation::Write,
                    target: RelativeTarget::from_components(
                        vec![OsString::from(".merman-manifest.json")],
                        evidence,
                    )
                    .expect("valid target"),
                    prior: PriorState::Missing,
                    prior_mode: None,
                    installed_identity: None,
                },
            ],
        };

        // Monotone decreasing and equal cursors (including entries.len() -> entries.len()) succeed.
        for (old_cursor, new_cursor) in [(4, 4), (4, 3), (3, 2), (2, 2), (2, 0), (0, 0)] {
            let old = make_state(10, old_cursor);
            let newer = make_state(11, new_cursor);
            old.validate_successor(&newer, evidence)
                .unwrap_or_else(|err| {
                    panic!("expected cursor {old_cursor} -> {new_cursor} to succeed, got {err:?}")
                });
        }

        // Legacy v0.8-v0.10 forward-moving rollback retry cursors strictly below entries.len() succeed.
        for (old_cursor, new_cursor) in [(0, 1), (0, 3), (1, 2)] {
            let old = make_state(10, old_cursor);
            let newer = make_state(11, new_cursor);
            old.validate_successor(&newer, evidence)
                .unwrap_or_else(|err| {
                    panic!(
                        "expected legacy rollback cursor {old_cursor} -> {new_cursor} to succeed, got {err:?}"
                    )
                });
        }

        // Jumping from below entries.len() back up to entries.len() is rejected as InvalidState.
        for old_cursor in [0, 1, 2, 3] {
            let old = make_state(10, old_cursor);
            let newer = make_state(11, 4);
            let err = old
                .validate_successor(&newer, evidence)
                .expect_err(&format!(
                    "jumping rollback cursor {old_cursor} -> 4 (entries.len()) must be rejected"
                ));
            assert!(
                matches!(err, TransactionError::InvalidState { .. }),
                "expected InvalidState for cursor {old_cursor} -> 4, got {err:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn read_bounded_rejects_fifo_and_symlink_without_blocking() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().expect("tempdir");
        let fifo = temp.path().join("manifest.fifo");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("invoke mkfifo");
        assert!(status.success(), "mkfifo failed with {status}");

        let err = GenerationManifest::read_bounded(&fifo, temp.path())
            .expect_err("FIFO manifest must be rejected without blocking");
        assert!(
            matches!(err, TransactionError::InvalidState { .. }),
            "expected InvalidState for FIFO manifest, got {err:?}"
        );

        let target = temp.path().join("real-manifest.json");
        std::fs::write(&target, b"{}").expect("write real target");
        let link = temp.path().join("manifest.link");
        symlink(&target, &link).expect("create symlink");
        let err = GenerationManifest::read_bounded(&link, temp.path())
            .expect_err("symlink manifest must be rejected without following");
        assert!(
            matches!(err, TransactionError::InvalidState { .. }),
            "expected InvalidState for symlink manifest, got {err:?}"
        );
    }
}
