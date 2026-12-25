use crate::error::CliError;
use crate::invocation::{ResolvedOutput, ResolvedRenderCommon};
use crate::io::{is_native_markdown_path, lexical_absolute};
use crate::markdown::{
    self, MarkdownImage, MarkdownLinkRelocation, NumberedOutputNamespace, ScannedMarkdown,
};
use crate::output::transaction_targets::{StaleObservation, observe_stale_target, observe_target};
use crate::output::{AcquiredTransaction, PublicationGuards};
use crate::render::{MarkdownRenderContext, render_markdown_charts};
use crate::resources::{
    ByteLedgerKind, CheckedBytes, CliResourceLimitId, CountLedgerKind, ResolvedResourcePolicy,
};
use crate::runtime::{RunContext, SharedWriter};
use merman_fs_tx::engine::{
    ArtifactNamespace, GenerationDialect, GenerationManifest, GenerationOwner, RelativeTarget,
    StageSlot, StagingTransaction, TargetGeneration, TransactionEntryPlan, TransactionPlan,
    TransactionRole,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

// This historical allowlist is part of native stale-file deletion authorization.
const NATIVE_MANAGED_ARTIFACT_EXTENSIONS: &[&str] = &["svg", "png", "jpg", "pdf", "json", "mdlb"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BatchDialect {
    NativeBatchV1,
    Mmdc11_16_0,
}

impl BatchDialect {
    fn writes_document(self, output_path: &Path) -> bool {
        match self {
            Self::NativeBatchV1 => true,
            Self::Mmdc11_16_0 => is_native_markdown_path(output_path),
        }
    }

    fn is_native(self) -> bool {
        matches!(self, Self::NativeBatchV1)
    }
}

pub(crate) struct PreparedBatch {
    pub(crate) dialect: BatchDialect,
    pub(crate) source: String,
    pub(crate) link_relocation: Option<MarkdownLinkRelocation>,
    pub(crate) native_theme: Option<merman::theme::ThemeSelection>,
    pub(crate) output: ResolvedOutput,
    pub(crate) common: ResolvedRenderCommon,
    pub(crate) output_path: PathBuf,
    pub(crate) transaction_root: PathBuf,
    pub(crate) artefacts: Option<PathBuf>,
    pub(crate) publications: PublicationGuards,
    pub(crate) control: merman::OperationControl,
    #[cfg(feature = "parallel-markdown")]
    pub(crate) jobs: usize,
    pub(crate) quiet: bool,
}

struct RequestedLayout {
    dialect: BatchDialect,
    root: PathBuf,
    output: PathBuf,
    manifest: PathBuf,
    namespace: NumberedOutputNamespace,
    artifact_directory: PathBuf,
    artifacts: Vec<PathBuf>,
    writes_document: bool,
}

struct ApprovedLayout {
    root: PathBuf,
    owner: GenerationOwner,
    artifact_directory: PathBuf,
    manifest_path: PathBuf,
    manifest: ApprovedTarget,
    document: Option<ApprovedTarget>,
    artifacts: Vec<ApprovedTarget>,
    urls: Vec<String>,
}

struct ApprovedTarget {
    target: RelativeTarget,
    generation: TargetGeneration,
}

struct StageSlots {
    artifacts: Vec<StageSlot>,
    manifest: StageSlot,
    document: Option<StageSlot>,
}

struct GenerationMetadataSlots {
    manifest: StageSlot,
    document: Option<StageSlot>,
}

enum ValidatedPreviousGeneration {
    Native { stale: Vec<StaleArtifact> },
    Strict,
}

struct StaleArtifact {
    target: RelativeTarget,
    sha256: Option<[u8; 32]>,
    expected_bytes: Option<u64>,
}

impl ValidatedPreviousGeneration {
    fn stale_artifacts(&self) -> &[StaleArtifact] {
        match self {
            Self::Native { stale } => stale,
            Self::Strict => &[],
        }
    }
}

pub(crate) fn execute(prepared: PreparedBatch, context: &mut RunContext) -> Result<(), CliError> {
    let PreparedBatch {
        dialect,
        source,
        link_relocation,
        native_theme,
        output,
        common,
        output_path,
        transaction_root,
        artefacts,
        mut publications,
        control,
        #[cfg(feature = "parallel-markdown")]
        jobs,
        quiet,
    } = prepared;
    crate::operation::checkpoint(&control, merman::OperationPhase::Admission)?;
    let resources = common.resources;
    let document = scan_document(dialect, &source, link_relocation.as_ref(), &resources)?;
    let charts = &document.charts;
    crate::operation::checkpoint(&control, merman::OperationPhase::Semantic)?;
    let requested = RequestedLayout::resolve(
        dialect,
        &common.cwd,
        &transaction_root,
        &output_path,
        output.format(),
        artefacts.as_deref(),
        charts.len(),
    )?;

    let renderer = if charts.is_empty() {
        None
    } else {
        let (_, renderer) = crate::render::prepare_graphical_output(
            output,
            common,
            native_theme,
            false,
            matches!(dialect, BatchDialect::Mmdc11_16_0),
            &control,
            &mut context.network,
        )?;
        Some(renderer)
    };

    // This is the first filesystem mutation in the batch path. Source
    // acquisition, scanning, renderer preparation, target expansion, and
    // strict containment have already completed.
    crate::operation::checkpoint(&control, merman::OperationPhase::Emit)?;
    let acquired = context.publication.acquire_transaction(&mut publications)?;
    let approved_root_path = acquired.root().to_path_buf();

    if charts.is_empty() && !requested.writes_document && !dialect.is_native() {
        report_chart_count(quiet, 0, &context.stderr);
        return Ok(());
    }

    let mut approved = requested.approve(&publications, &approved_root_path)?;
    let mut backup_bytes = resources.checked_bytes(ByteLedgerKind::StagedOutput);
    let manifest = observe_target(
        &approved.manifest_path,
        approved.manifest.generation.clone(),
        &mut backup_bytes,
        Some(GenerationManifest::MAX_ENCODED_BYTES),
        &control,
        |_| {},
    )?;
    approved.manifest.generation = manifest.generation;
    let previous = manifest
        .captured_bytes
        .map(|bytes| {
            let previous = GenerationManifest::decode_bounded(&bytes, &approved.root)?;
            validate_previous_generation(&previous, &approved)
        })
        .transpose()?;
    let stale_targets = previous
        .as_ref()
        .map_or(&[][..], ValidatedPreviousGeneration::stale_artifacts);
    for target in approved.artifacts.iter_mut().chain(&mut approved.document) {
        let path = target.target.to_path(&approved.root)?;
        target.generation = observe_target(
            &path,
            target.generation.clone(),
            &mut backup_bytes,
            None,
            &control,
            |_| {},
        )?
        .generation;
    }
    let stale = approved.approve_stale_targets(
        &acquired,
        &publications,
        stale_targets,
        &mut backup_bytes,
        &control,
        quiet,
        &context.stderr,
    )?;
    let plan = transaction_plan(&approved, &stale)?;
    plan.validate_pinned_backup_bytes(resources.value(CliResourceLimitId::MaxStagedBytes))?;

    if !charts.is_empty() {
        materialize_artifact_directory(
            &publications,
            requested.namespace.directory(),
            &approved.artifact_directory,
            &approved_root_path,
        )?;
    }

    let mut staging = context
        .publication
        .begin_transaction(acquired, plan, &control)?;
    let slots = match issue_stage_slots(&mut staging, &approved) {
        Ok(slots) => slots,
        Err(error) => return abort_staging(context, staging, error),
    };
    let StageSlots {
        artifacts: artifact_slots,
        manifest: manifest_slot,
        document: document_slot,
    } = slots;
    let staged_bytes = Mutex::new(resources.checked_bytes(ByteLedgerKind::StagedOutput));

    let urls = std::mem::take(&mut approved.urls);
    if let Err(error) = crate::operation::checkpoint(&control, merman::OperationPhase::Layout) {
        drop(artifact_slots);
        drop(manifest_slot);
        drop(document_slot);
        return abort_staging(context, staging, error);
    }
    let images = match renderer.as_ref() {
        Some(renderer) => {
            let render_context = MarkdownRenderContext::new(
                renderer,
                &control,
                &staged_bytes,
                &context.stderr,
                requested.writes_document,
                #[cfg(feature = "parallel-markdown")]
                jobs,
            );
            render_markdown_charts(&render_context, charts, artifact_slots, urls)
        }
        None => Ok(Vec::new()),
    };
    let images = match images {
        Ok(images) => images,
        Err(error) => {
            drop(manifest_slot);
            drop(document_slot);
            return abort_staging(context, staging, error);
        }
    };

    if let Err(error) = crate::operation::checkpoint(&control, merman::OperationPhase::Emit) {
        drop(manifest_slot);
        drop(document_slot);
        return abort_staging(context, staging, error);
    }
    let metadata_result = (|| {
        let manifest_bytes = staged_generation_manifest(&staging, &approved)?;
        stage_generation_metadata(
            &source,
            &document,
            &images,
            GenerationMetadataSlots {
                manifest: manifest_slot,
                document: document_slot,
            },
            &manifest_bytes,
            &staged_bytes,
            &control,
        )
    })();
    if let Err(error) = metadata_result {
        return abort_staging(context, staging, error);
    }

    if let Err(error) = crate::operation::checkpoint(&control, merman::OperationPhase::Emit) {
        return abort_staging(context, staging, error);
    }
    let ready = context.publication.ready_transaction(staging, &control)?;
    context.publication.commit_transaction(ready)?;
    report_chart_count(quiet, charts.len(), &context.stderr);
    report_publication(quiet, &requested, &images, &context.stderr);
    Ok(())
}

impl RequestedLayout {
    fn resolve(
        dialect: BatchDialect,
        cwd: &Path,
        transaction_root: &Path,
        output_path: &Path,
        format: crate::cli::RenderFormat,
        artefacts: Option<&Path>,
        chart_count: usize,
    ) -> Result<Self, CliError> {
        let root = lexical_absolute(transaction_root, cwd);
        let output = lexical_absolute(output_path, cwd);
        let namespace = NumberedOutputNamespace::new(output_path, format, artefacts);
        let artifact_directory = lexical_absolute(
            if namespace.directory().as_os_str().is_empty() {
                Path::new(".")
            } else {
                namespace.directory()
            },
            cwd,
        );
        let artifacts = (1..=chart_count)
            .map(|index| lexical_absolute(&namespace.path(index), cwd))
            .collect::<Vec<_>>();
        let writes_document = dialect.writes_document(output_path);
        let manifest = match dialect {
            BatchDialect::NativeBatchV1 => {
                lexical_absolute(&markdown::native_manifest_path(transaction_root), cwd)
            }
            BatchDialect::Mmdc11_16_0 => {
                lexical_absolute(&markdown::strict_manifest_path(output_path)?, cwd)
            }
        };

        ensure_direct_child(&root, &output, "Markdown output")?;
        ensure_direct_child(&root, &manifest, "generation manifest")?;
        Ok(Self {
            dialect,
            root,
            output,
            manifest,
            namespace,
            artifact_directory,
            artifacts,
            writes_document,
        })
    }

    fn approve(
        &self,
        publications: &PublicationGuards,
        canonical_root: &Path,
    ) -> Result<ApprovedLayout, CliError> {
        let (output_path, output_generation) = if self.writes_document {
            let (path, generation) = publications
                .approved_transaction_target(&self.output)?
                .into_parts();
            (path, Some(generation))
        } else {
            (
                rebase_target(&self.root, canonical_root, &self.output)?,
                None,
            )
        };
        let (manifest_path, manifest_generation) = publications
            .approved_transaction_target(&self.manifest)?
            .into_parts();
        let artifact_directory = publications.approved_directory_path(&self.artifact_directory)?;
        ensure_direct_child(canonical_root, &output_path, "Markdown output")?;
        ensure_direct_child(canonical_root, &manifest_path, "generation manifest")?;
        if !self.dialect.is_native() {
            ensure_directory_within_root(
                canonical_root,
                &artifact_directory,
                "strict mmdc artefacts directory",
            )?;
        }
        let keep_requested_url = self
            .output
            .parent()
            .and_then(|parent| std::fs::canonicalize(parent).ok())
            .zip(output_path.parent())
            .is_some_and(|(requested_parent, approved_parent)| requested_parent == approved_parent)
            && std::fs::canonicalize(&self.artifact_directory)
                .ok()
                .is_some_and(|resolved| resolved == artifact_directory);
        let mut artifacts = Vec::with_capacity(self.artifacts.len());
        let mut urls = Vec::with_capacity(self.artifacts.len());
        for artifact in &self.artifacts {
            let (path, generation) = publications
                .approved_transaction_target(artifact)?
                .into_parts();
            let url = if keep_requested_url {
                markdown::relative_markdown_url(&self.output, artifact)
            } else {
                markdown::relative_markdown_url(&output_path, &path)
            };
            urls.push(url);
            artifacts.push(ApprovedTarget {
                target: RelativeTarget::from_absolute(canonical_root, path)?,
                generation,
            });
        }
        let owner_target = RelativeTarget::from_absolute(canonical_root, &output_path)?;
        let namespace = ArtifactNamespace::from_absolute(
            canonical_root,
            &artifact_directory,
            self.namespace.stem(),
            self.namespace.extension(),
        )?;
        let dialect = match self.dialect {
            BatchDialect::NativeBatchV1 => GenerationDialect::NativeBatchV1,
            BatchDialect::Mmdc11_16_0 => GenerationDialect::Mmdc11_16_0,
        };
        let owner = GenerationOwner::new(dialect, owner_target, namespace)?;
        let manifest = ApprovedTarget {
            target: RelativeTarget::from_absolute(canonical_root, &manifest_path)?,
            generation: manifest_generation,
        };
        let document = output_generation
            .map(|generation| {
                Ok::<_, CliError>(ApprovedTarget {
                    target: RelativeTarget::from_absolute(canonical_root, &output_path)?,
                    generation,
                })
            })
            .transpose()?;
        Ok(ApprovedLayout {
            root: canonical_root.to_path_buf(),
            owner,
            artifact_directory,
            manifest_path,
            manifest,
            document,
            artifacts,
            urls,
        })
    }
}

impl ApprovedLayout {
    #[allow(clippy::too_many_arguments)]
    fn approve_stale_targets(
        &self,
        acquired: &AcquiredTransaction,
        publications: &PublicationGuards,
        stale: &[StaleArtifact],
        backup_bytes: &mut CheckedBytes,
        control: &merman::OperationControl,
        quiet: bool,
        stderr: &SharedWriter,
    ) -> Result<Vec<ApprovedTarget>, CliError> {
        let diagnostics = crate::diagnostics::DiagnosticSink::new(quiet, stderr);
        let mut approved_stale = Vec::with_capacity(stale.len());
        for artifact in stale {
            crate::operation::checkpoint(control, merman::OperationPhase::Emit)?;
            let target = &artifact.target;
            let requested = target.to_path(&self.root)?;
            let (approved, generation) = acquired
                .approve_stale_artifact(publications, target)?
                .into_parts();
            let approved = RelativeTarget::from_absolute(&self.root, approved)?;
            if &approved != target {
                return Err(CliError::InvalidOutput(format!(
                    "stale artifact {} no longer matches its approved transaction target",
                    crate::error::safe_path(requested)
                )));
            }
            if matches!(generation, TargetGeneration::Missing) {
                continue;
            }
            let Some(expected_sha256) = artifact.sha256 else {
                diagnostics.info(format!(
                    "Retained stale artifact {}: prior generation manifest has no SHA-256 digest",
                    crate::error::safe_path(&requested)
                ));
                continue;
            };
            match observe_stale_target(
                &requested,
                generation,
                expected_sha256,
                artifact.expected_bytes,
                backup_bytes,
                control,
            )? {
                StaleObservation::Missing => {}
                StaleObservation::Retained(reason) => diagnostics.info(format!(
                    "Retained stale artifact {}: {reason}",
                    crate::error::safe_path(&requested)
                )),
                StaleObservation::Approved(generation) => approved_stale.push(ApprovedTarget {
                    target: approved,
                    generation,
                }),
            }
        }
        Ok(approved_stale)
    }
}

impl ApprovedTarget {
    fn write_entry(&self, role: TransactionRole) -> TransactionEntryPlan {
        TransactionEntryPlan::write(role, self.target.clone())
            .expect_generation(self.generation.clone())
    }

    fn delete_artifact_entry(&self) -> TransactionEntryPlan {
        TransactionEntryPlan::delete_artifact(self.target.clone())
            .expect_generation(self.generation.clone())
    }
}

fn scan_document<'source>(
    dialect: BatchDialect,
    source: &'source str,
    relocation: Option<&'source MarkdownLinkRelocation>,
    resources: &ResolvedResourcePolicy,
) -> Result<ScannedMarkdown<'source>, CliError> {
    let mut chart_counter = resources.checked_count(CountLedgerKind::MarkdownCharts);
    let max_charts = chart_counter.max();
    let scanned = match dialect {
        BatchDialect::NativeBatchV1 => {
            markdown::scan_native_document(source, max_charts, relocation)
        }
        BatchDialect::Mmdc11_16_0 => markdown::scan_mmdc_11_16_0_limited(source, max_charts)
            .map(ScannedMarkdown::without_link_edits),
    };
    let document = match scanned {
        Ok(document) => document,
        Err(error) => {
            debug_assert_eq!(chart_counter.max(), Some(error.max));
            let limit_error = chart_counter
                .try_add(error.observed)
                .expect_err("scanner reported a count above the same policy limit");
            return Err(CliError::markdown_chart(
                error.observed,
                error.location,
                limit_error.into(),
            ));
        }
    };
    let count = u64::try_from(document.charts.len())
        .map_err(|_| CliError::InvalidInput("Markdown chart count overflow".to_string()))?;
    chart_counter.try_add(count)?;
    Ok(document)
}

fn ensure_direct_child(root: &Path, target: &Path, role: &str) -> Result<(), CliError> {
    if target.parent() == Some(root) {
        return Ok(());
    }
    Err(CliError::InvalidOutput(format!(
        "{role} {} must be a direct child of transaction root {}",
        crate::error::safe_path(target),
        crate::error::safe_path(root)
    )))
}

fn ensure_directory_within_root(root: &Path, directory: &Path, role: &str) -> Result<(), CliError> {
    if directory == root || directory.strip_prefix(root).is_ok() {
        return Ok(());
    }
    Err(CliError::InvalidOutput(format!(
        "{role} {} falls outside the single transaction root {}; choose an artefacts directory beneath the rewritten Markdown target's parent",
        crate::error::safe_path(directory),
        crate::error::safe_path(root)
    )))
}

fn rebase_target(
    requested_root: &Path,
    canonical_root: &Path,
    requested_target: &Path,
) -> Result<PathBuf, CliError> {
    let relative = requested_target.strip_prefix(requested_root).map_err(|_| {
        CliError::InvalidOutput(format!(
            "publication target {} falls outside transaction root {}",
            crate::error::safe_path(requested_target),
            crate::error::safe_path(requested_root)
        ))
    })?;
    if relative.as_os_str().is_empty() {
        return Err(CliError::InvalidOutput(format!(
            "publication target {} must name a file beneath transaction root {}",
            crate::error::safe_path(requested_target),
            crate::error::safe_path(requested_root)
        )));
    }
    Ok(canonical_root.join(relative))
}

fn materialize_artifact_directory(
    publications: &PublicationGuards,
    requested_directory: &Path,
    approved_directory: &Path,
    canonical_root: &Path,
) -> Result<(), CliError> {
    if approved_directory == canonical_root {
        return Ok(());
    }
    let child = publications.prepare_directory(if requested_directory.as_os_str().is_empty() {
        Path::new(".")
    } else {
        requested_directory
    })?;
    child.verify()?;
    if child.path() != approved_directory || child.path().strip_prefix(canonical_root).is_err() {
        return Err(CliError::InvalidOutput(format!(
            "artefacts directory {} no longer matches its approved path beneath transaction root {}",
            crate::error::safe_path(child.path()),
            crate::error::safe_path(canonical_root)
        )));
    }
    Ok(())
}

fn validate_previous_generation(
    manifest: &GenerationManifest,
    approved: &ApprovedLayout,
) -> Result<ValidatedPreviousGeneration, CliError> {
    if !manifest.owner().has_same_subject_as(&approved.owner) {
        return Err(merman_fs_tx::engine::TransactionError::InvalidState {
            evidence: approved.manifest_path.clone(),
            reason:
                "generation manifest belongs to a different Markdown dialect, owner, or managed output"
                    .to_string(),
        }
        .into());
    }
    if manifest.document() != approved.document.as_ref().map(|document| &document.target) {
        return Err(merman_fs_tx::engine::TransactionError::InvalidState {
            evidence: approved.manifest_path.clone(),
            reason: "generation manifest belongs to a different Markdown document".to_string(),
        }
        .into());
    }

    match approved.owner.dialect() {
        GenerationDialect::NativeBatchV1 => {
            let previous_namespace = manifest.owner().namespace().ok_or_else(|| {
                merman_fs_tx::engine::TransactionError::InvalidState {
                    evidence: approved.manifest_path.clone(),
                    reason: "native generation manifest is missing its artifact namespace"
                        .to_string(),
                }
            })?;
            let current_namespace = approved
                .owner
                .namespace()
                .expect("native batch owners always carry an artifact namespace");
            let extension = previous_namespace.extension().to_str();
            if !previous_namespace.has_same_series_as(current_namespace)
                || !extension.is_some_and(|extension| {
                    NATIVE_MANAGED_ARTIFACT_EXTENSIONS.contains(&extension)
                })
            {
                return Err(merman_fs_tx::engine::TransactionError::InvalidState {
                    evidence: approved.manifest_path.clone(),
                    reason: "generation manifest contains an unsupported native artifact namespace"
                        .to_string(),
                }
                .into());
            }
            Ok(ValidatedPreviousGeneration::Native {
                stale: native_stale_artifacts(manifest, &approved.artifacts),
            })
        }
        GenerationDialect::Mmdc11_16_0 => Ok(ValidatedPreviousGeneration::Strict),
        GenerationDialect::RustdocV1 => Err(merman_fs_tx::engine::TransactionError::InvalidState {
            evidence: approved.manifest_path.clone(),
            reason: "Markdown manifest cannot use the Rustdoc transaction dialect".to_string(),
        }
        .into()),
    }
}

fn native_stale_artifacts(
    previous: &GenerationManifest,
    current: &[ApprovedTarget],
) -> Vec<StaleArtifact> {
    let current = current
        .iter()
        .map(|artifact| &artifact.target)
        .collect::<HashSet<_>>();
    previous
        .artifacts()
        .iter()
        .filter(|artifact| !current.contains(artifact))
        .map(|target| StaleArtifact {
            target: target.clone(),
            sha256: previous.artifact_sha256(target),
            expected_bytes: previous.artifact_bytes(target),
        })
        .collect()
}

fn transaction_plan(
    approved: &ApprovedLayout,
    stale: &[ApprovedTarget],
) -> Result<TransactionPlan, CliError> {
    let mut entries = Vec::with_capacity(
        approved.artifacts.len() + stale.len() + 1 + usize::from(approved.document.is_some()),
    );
    for artifact in &approved.artifacts {
        entries.push(artifact.write_entry(TransactionRole::Artifact));
    }
    for artifact in stale {
        entries.push(artifact.delete_artifact_entry());
    }
    entries.push(approved.manifest.write_entry(TransactionRole::Manifest));
    if let Some(document) = &approved.document {
        entries.push(document.write_entry(TransactionRole::Document));
    }
    TransactionPlan::for_generation(approved.owner.clone(), entries).map_err(Into::into)
}

fn issue_stage_slots(
    staging: &mut StagingTransaction,
    approved: &ApprovedLayout,
) -> Result<StageSlots, CliError> {
    let artifacts = approved
        .artifacts
        .iter()
        .map(|artifact| staging.stage_slot(&artifact.target).map_err(CliError::from))
        .collect::<Result<Vec<_>, _>>()?;
    let manifest = staging.stage_slot(&approved.manifest.target)?;
    let document = approved
        .document
        .as_ref()
        .map(|document| staging.stage_slot(&document.target))
        .transpose()?;
    Ok(StageSlots {
        artifacts,
        manifest,
        document,
    })
}

fn staged_generation_manifest(
    staging: &StagingTransaction,
    approved: &ApprovedLayout,
) -> Result<Vec<u8>, CliError> {
    let document = approved
        .document
        .as_ref()
        .map(|document| document.target.clone());
    if approved.owner.dialect() == GenerationDialect::Mmdc11_16_0 {
        let targets = approved
            .artifacts
            .iter()
            .map(|artifact| artifact.target.clone())
            .collect();
        return Ok(GenerationManifest::new(
            staging.transaction_id(),
            approved.owner.clone(),
            document,
            targets,
        )?
        .encode()?);
    }
    let artifacts = approved
        .artifacts
        .iter()
        .map(|artifact| {
            Ok((
                artifact.target.clone(),
                staging.staged_content(&artifact.target)?,
            ))
        })
        .collect::<Result<Vec<_>, merman_fs_tx::engine::TransactionError>>()?;
    let manifest = GenerationManifest::new_with_artifact_digests(
        staging.transaction_id(),
        approved.owner.clone(),
        document,
        artifacts,
    )?;
    Ok(manifest.encode()?)
}

fn stage_generation_metadata(
    source: &str,
    document: &ScannedMarkdown<'_>,
    images: &[MarkdownImage],
    slots: GenerationMetadataSlots,
    manifest_bytes: &[u8],
    staged_bytes: &Mutex<CheckedBytes>,
    control: &merman::OperationControl,
) -> Result<(), CliError> {
    charge_and_stage(slots.manifest, manifest_bytes, staged_bytes, control)?;
    if let Some(document_slot) = slots.document {
        let rewritten_len = document.rewritten_len(source, images)?;
        charge_staged_bytes(staged_bytes, rewritten_len)?;
        let rewritten = document.rewrite(source, images, rewritten_len);
        crate::output::write_stage_slot_controlled(document_slot, rewritten.as_bytes(), control)?;
    }
    Ok(())
}

fn charge_and_stage(
    slot: StageSlot,
    bytes: &[u8],
    staged_bytes: &Mutex<CheckedBytes>,
    control: &merman::OperationControl,
) -> Result<(), CliError> {
    charge_staged_bytes(staged_bytes, bytes.len())?;
    crate::output::write_stage_slot_controlled(slot, bytes, control)?;
    Ok(())
}

fn charge_staged_bytes(staged_bytes: &Mutex<CheckedBytes>, bytes: usize) -> Result<(), CliError> {
    let bytes = u64::try_from(bytes)
        .map_err(|_| CliError::InvalidOutput("staged output size overflow".to_string()))?;
    staged_bytes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .try_add(bytes)?;
    Ok(())
}

fn abort_staging(
    context: &mut RunContext,
    staging: StagingTransaction,
    error: CliError,
) -> Result<(), CliError> {
    context.publication.abort_transaction(staging)?;
    Err(error)
}

fn report_chart_count(quiet: bool, count: usize, stderr: &SharedWriter) {
    let sink = crate::diagnostics::DiagnosticSink::new(quiet, stderr);
    if count == 0 {
        sink.info("No mermaid charts found in Markdown input");
    } else {
        sink.info(format!("Found {count} mermaid charts in Markdown input"));
    }
}

fn report_publication(
    quiet: bool,
    requested: &RequestedLayout,
    images: &[MarkdownImage],
    stderr: &SharedWriter,
) {
    let sink = crate::diagnostics::DiagnosticSink::new(quiet, stderr);
    for image in images {
        sink.info(format!("Wrote {}", image.url));
    }
    if requested.writes_document {
        sink.info(format!(
            "Wrote {}",
            crate::error::safe_path(&requested.output)
        ));
    }
}
