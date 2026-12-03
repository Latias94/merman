use super::config::Config;
use super::receipt::{
    ExpectedRustdocBundle, PreviousRustdocReceipt, decode_previous, read_previous, receipt_limit,
};
use crate::diagnostics::DiagnosticSink;
use crate::error::{CliError, safe_path};
use crate::output::transaction_targets::observe_target;
use crate::output::{AcquiredTransaction, PublicationGuards, VerifiedTransactionPreflight};
use crate::resources::{ByteLedgerKind, CliResourceLimitId, ResolvedResourcePolicy};
use crate::runtime::RunContext;
use merman_fs_tx::engine::{
    GenerationOwner, RelativeTarget, TargetGeneration, TransactionEntryPlan, TransactionPlan,
    TransactionRole,
};
use std::collections::BTreeSet;
use std::path::Path;

struct ApprovedFragment {
    index: usize,
    target: RelativeTarget,
    generation: TargetGeneration,
    changed: bool,
}

struct ApprovedReceipt {
    target: RelativeTarget,
    generation: TargetGeneration,
    changed: bool,
    previous: Option<PreviousRustdocReceipt>,
}

struct ApprovedStale {
    target: RelativeTarget,
    generation: TargetGeneration,
}

struct ManagedTargetObservation {
    generation: TargetGeneration,
    matches_expected: bool,
    sha256: Option<[u8; 32]>,
    captured_bytes: Option<Vec<u8>>,
}

pub(crate) fn build(
    config: &Config,
    resources: &ResolvedResourcePolicy,
    control: &merman::OperationControl,
    publications: &mut PublicationGuards,
    context: &mut RunContext,
    quiet: bool,
    jobs: usize,
) -> Result<(), CliError> {
    let receipt_path = config.receipt_path();
    let previous_before_generation = read_previous(&receipt_path, resources, control)?;
    if let Some(previous) = previous_before_generation.as_ref() {
        previous.ensure_owner(config, &receipt_path)?;
    }
    let generated = super::generate(config, resources, control, &context.stderr, jobs)?;
    for input in generated.inputs() {
        publications.protect_rustdoc_input(input.path(), input.identity())?;
    }
    let expected = ExpectedRustdocBundle::new(config, generated, resources)?;

    // Acquiring the publication root is the first filesystem mutation. All inputs have already
    // been acquired, rendered, validated, and registered as protected generations.
    let acquired = context.publication.acquire_transaction(publications)?;
    if acquired.root() != config.output_root() {
        return Err(publication_error(
            acquired.root(),
            format!(
                "approved transaction root does not match Rustdoc output root {}",
                safe_path(config.output_root())
            ),
        ));
    }

    let mut backup_bytes = resources.checked_bytes(ByteLedgerKind::StagedOutput);
    let preflight = publications.verify_transaction_preflight()?;
    let approved_receipt = approve_receipt(
        &expected,
        resources,
        &preflight,
        acquired.root(),
        &mut backup_bytes,
        control,
    )?;
    if let Some(previous) = approved_receipt.previous.as_ref() {
        previous.ensure_owner(config, expected.receipt_path())?;
    }
    let approved_fragments = approve_fragments(
        &expected,
        approved_receipt.previous.as_ref(),
        &preflight,
        acquired.root(),
        &mut backup_bytes,
        control,
    )?;
    let approved_stale = approve_stale(
        &expected,
        approved_receipt.previous.as_ref(),
        &acquired,
        &preflight,
        &mut backup_bytes,
        control,
    )?;
    let changed_fragments = approved_fragments
        .iter()
        .filter(|fragment| fragment.changed)
        .count();
    let changed = changed_fragments > 0 || approved_receipt.changed || !approved_stale.is_empty();

    let owner = GenerationOwner::rustdoc(approved_receipt.target.clone())?;
    let mut entries = Vec::with_capacity(approved_fragments.len() + approved_stale.len() + 1);
    entries.extend(approved_fragments.iter().map(|fragment| {
        TransactionEntryPlan::write(TransactionRole::Artifact, fragment.target.clone())
            .expect_generation(fragment.generation.clone())
    }));
    entries.extend(approved_stale.iter().map(|stale| {
        TransactionEntryPlan::delete_artifact(stale.target.clone())
            .expect_generation(stale.generation.clone())
    }));
    entries.push(
        TransactionEntryPlan::write(TransactionRole::Manifest, approved_receipt.target.clone())
            .expect_generation(approved_receipt.generation.clone()),
    );
    let plan = TransactionPlan::for_generation(owner, entries)?;
    plan.validate_pinned_backup_bytes(resources.value(CliResourceLimitId::MaxStagedBytes))?;
    let mut staging = context
        .publication
        .begin_transaction(acquired, plan, control)?;
    let mut staged_bytes = resources.checked_bytes(ByteLedgerKind::StagedOutput);
    let stage_result = (|| {
        for fragment in &approved_fragments {
            let bytes = expected.generated().fragments()[fragment.index].bytes();
            charge(&mut staged_bytes, bytes.len())?;
            let slot = staging.stage_slot(&fragment.target)?;
            crate::output::write_stage_slot_controlled(slot, bytes, control)?;
        }
        charge(&mut staged_bytes, expected.receipt_bytes().len())?;
        let receipt_slot = staging.stage_slot(&approved_receipt.target)?;
        crate::output::write_stage_slot_controlled(
            receipt_slot,
            expected.receipt_bytes(),
            control,
        )?;
        Ok::<(), CliError>(())
    })();
    if let Err(error) = stage_result {
        context.publication.abort_transaction(staging)?;
        return Err(error);
    }
    let ready = context.publication.ready_transaction(staging, control)?;
    context
        .publication
        .commit_transaction_verified(ready, &mut || {
            super::document::verify_input_snapshots(
                config,
                expected.generated(),
                resources,
                control,
            )
        })?;

    report(
        quiet,
        &context.stderr,
        &expected,
        changed_fragments,
        approved_stale.len(),
        if changed {
            "Built Rustdoc fragments"
        } else {
            "Rustdoc fragments are already up to date"
        },
    );
    Ok(())
}

fn approve_fragments(
    expected: &ExpectedRustdocBundle,
    previous: Option<&PreviousRustdocReceipt>,
    preflight: &VerifiedTransactionPreflight<'_>,
    root: &Path,
    backup_bytes: &mut crate::resources::CheckedBytes,
    control: &merman::OperationControl,
) -> Result<Vec<ApprovedFragment>, CliError> {
    let previously_managed = previous
        .into_iter()
        .flat_map(PreviousRustdocReceipt::fragment_outputs)
        .map(|(name, _)| name)
        .collect::<BTreeSet<_>>();
    let mut approved = Vec::new();
    for (index, fragment) in expected.generated().fragments().iter().enumerate() {
        let target = preflight.approved_target(fragment.output())?;
        let (path, generation) = target.into_parts();
        if path != fragment.output() {
            return Err(publication_error(
                &path,
                "approved fragment path changed after preflight",
            ));
        }
        let observation = observe_managed_target(
            &path,
            Some(fragment.bytes()),
            generation,
            backup_bytes,
            None,
            control,
        )?;
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .expect("validated fragment ids produce portable UTF-8 filenames");
        if observation.sha256.is_some()
            && !observation.matches_expected
            && !previously_managed.contains(name)
        {
            return Err(publication_error(
                &path,
                "refusing to overwrite unmanaged Rustdoc fragment; the path is absent from the verified prior receipt",
            ));
        }
        approved.push(ApprovedFragment {
            index,
            target: RelativeTarget::from_absolute(root, &path)?,
            generation: observation.generation,
            changed: !observation.matches_expected,
        });
    }
    Ok(approved)
}

fn approve_receipt(
    expected: &ExpectedRustdocBundle,
    resources: &ResolvedResourcePolicy,
    preflight: &VerifiedTransactionPreflight<'_>,
    root: &Path,
    backup_bytes: &mut crate::resources::CheckedBytes,
    control: &merman::OperationControl,
) -> Result<ApprovedReceipt, CliError> {
    let target = preflight.approved_target(expected.receipt_path())?;
    let (path, generation) = target.into_parts();
    if path != expected.receipt_path() {
        return Err(publication_error(
            &path,
            "approved receipt path changed after preflight",
        ));
    }
    let observation = observe_managed_target(
        &path,
        Some(expected.receipt_bytes()),
        generation,
        backup_bytes,
        Some(receipt_limit(resources)),
        control,
    )?;
    let previous = observation
        .captured_bytes
        .as_deref()
        .map(|bytes| decode_previous(&path, bytes))
        .transpose()?;
    Ok(ApprovedReceipt {
        target: RelativeTarget::from_absolute(root, &path)?,
        generation: observation.generation,
        changed: !observation.matches_expected,
        previous,
    })
}

fn approve_stale(
    expected: &ExpectedRustdocBundle,
    previous: Option<&PreviousRustdocReceipt>,
    acquired: &AcquiredTransaction,
    preflight: &VerifiedTransactionPreflight<'_>,
    backup_bytes: &mut crate::resources::CheckedBytes,
    control: &merman::OperationControl,
) -> Result<Vec<ApprovedStale>, CliError> {
    let current = expected
        .generated()
        .fragments()
        .iter()
        .map(|fragment| {
            fragment
                .output()
                .file_name()
                .and_then(|name| name.to_str())
                .expect("validated fragment ids produce portable UTF-8 filenames")
        })
        .collect::<BTreeSet<_>>();
    let Some(previous) = previous else {
        return Ok(Vec::new());
    };

    let mut stale = Vec::new();
    for (name, expected_sha256) in previous
        .fragment_outputs()
        .filter(|(name, _)| !current.contains(name))
    {
        let requested = acquired.root().join(name);
        let target = RelativeTarget::from_absolute(acquired.root(), &requested)?;
        let approved = preflight.approve_stale_artifact(acquired, &target)?;
        let (path, generation) = approved.into_parts();
        let approved_target = RelativeTarget::from_absolute(acquired.root(), &path)?;
        if approved_target != target {
            return Err(publication_error(
                &requested,
                "stale receipt target changed during approval",
            ));
        }
        let observation =
            observe_managed_target(&path, None, generation, backup_bytes, None, control)?;
        let Some(actual_sha256) = observation.sha256 else {
            continue;
        };
        if super::encode_lower_hex(&actual_sha256) != expected_sha256 {
            return Err(publication_error(
                &path,
                "stale managed target no longer matches the output recorded by the prior receipt",
            ));
        }
        stale.push(ApprovedStale {
            target: approved_target,
            generation: observation.generation,
        });
    }
    Ok(stale)
}

fn observe_managed_target(
    path: &Path,
    expected: Option<&[u8]>,
    generation: TargetGeneration,
    backup_bytes: &mut crate::resources::CheckedBytes,
    capture_limit: Option<usize>,
    control: &merman::OperationControl,
) -> Result<ManagedTargetObservation, CliError> {
    let mut unmatched = expected;
    let observation = observe_target(
        path,
        generation,
        backup_bytes,
        capture_limit,
        control,
        |chunk| {
            unmatched = unmatched.and_then(|expected| expected.strip_prefix(chunk));
        },
    )?;
    let sha256 = observation.generation.pinned_sha256();
    Ok(ManagedTargetObservation {
        generation: observation.generation,
        matches_expected: sha256.is_some() && unmatched.is_some_and(<[u8]>::is_empty),
        sha256,
        captured_bytes: observation.captured_bytes,
    })
}

fn charge(staged_bytes: &mut crate::resources::CheckedBytes, bytes: usize) -> Result<(), CliError> {
    let bytes = u64::try_from(bytes)
        .map_err(|_| CliError::InvalidOutput("staged output size overflow".to_string()))?;
    staged_bytes.try_add(bytes).map_err(Into::into)
}

fn publication_error(path: impl AsRef<Path>, reason: impl Into<String>) -> CliError {
    super::operational_error(path, reason)
}

fn report(
    quiet: bool,
    stderr: &crate::runtime::SharedWriter,
    expected: &ExpectedRustdocBundle,
    changed: usize,
    removed: usize,
    prefix: &str,
) {
    DiagnosticSink::new(quiet, stderr).info(format!(
        "{prefix} ({} fragments, {} diagrams, {changed} updated, {removed} removed)",
        expected.generated().fragments().len(),
        expected.generated().diagrams()
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::invocation::{InvocationFacts, ResolvedInvocation};
    use crate::output::{PublicationBackend, SystemPublicationBackend};
    use crate::runtime::SharedWriter;
    use clap::Parser as _;
    use merman_fs_tx::same_file;
    use sha2::{Digest as _, Sha256};
    use std::fs::{self, File};
    use std::path::PathBuf;
    use std::sync::Arc;

    #[derive(Clone, Copy)]
    enum InputChange {
        None,
        ReplaceBeforeApproval,
        RewriteBeforeCommit,
        CancelBeforeCommit,
    }

    struct InputChangingPublication {
        input: PathBuf,
        change: InputChange,
        control: merman::OperationControl,
    }

    impl PublicationBackend for InputChangingPublication {
        fn publish_file_verified(
            &mut self,
            path: &Path,
            bytes: &[u8],
            publications: &PublicationGuards,
            verify: &mut dyn FnMut(&Path) -> Result<(), CliError>,
        ) -> Result<(), CliError> {
            SystemPublicationBackend.publish_file_verified(path, bytes, publications, verify)
        }

        fn acquire_transaction(
            &mut self,
            publications: &mut PublicationGuards,
        ) -> Result<AcquiredTransaction, CliError> {
            let acquired = SystemPublicationBackend.acquire_transaction(publications)?;
            if matches!(self.change, InputChange::ReplaceBeforeApproval) {
                fs::rename(&self.input, self.input.with_extension("original")).unwrap();
                fs::write(&self.input, "# Replacement\n").unwrap();
            }
            Ok(acquired)
        }

        fn commit_transaction_verified(
            &mut self,
            ready: merman_fs_tx::engine::ReadyTransaction,
            verify: &mut dyn FnMut() -> Result<(), CliError>,
        ) -> Result<(), CliError> {
            if matches!(self.change, InputChange::RewriteBeforeCommit) {
                fs::write(&self.input, "# Edited in place\n").unwrap();
            }
            if matches!(self.change, InputChange::CancelBeforeCommit) {
                self.control.cancel();
            }
            SystemPublicationBackend.commit_transaction_verified(ready, verify)
        }
    }

    #[test]
    fn fragment_and_stale_approval_share_one_input_verification_and_commit_rechecks_content() {
        const FRAGMENTS: usize = 12;
        const STALE: usize = 2;
        for change in [
            InputChange::None,
            InputChange::ReplaceBeforeApproval,
            InputChange::RewriteBeforeCommit,
            InputChange::CancelBeforeCommit,
        ] {
            use std::fmt::Write as _;

            let root = tempfile::tempdir().unwrap();
            let mut config_text = String::from("schema = 1\n");
            for index in 0..FRAGMENTS {
                let name = format!("fragment-{index}");
                fs::write(root.path().join(format!("{name}.md")), "# Original\n").unwrap();
                writeln!(
                    config_text,
                    "[[fragments]]\nid = \"{name}\"\nsource = \"{name}.md\""
                )
                .unwrap();
            }
            let config_path = "merman-rustdoc.toml";
            let facts = InvocationFacts {
                cwd: Some(root.path().to_path_buf()),
                stdin_is_terminal: false,
                stdout_is_terminal: false,
                color: Default::default(),
            };
            let preflight = |context: &RunContext| {
                let cli = crate::cli::Cli::try_parse_from([
                    "merman-cli",
                    "rustdoc",
                    "build",
                    "-c",
                    config_path,
                ])
                .unwrap();
                let invocation = crate::invocation::resolve(cli, &facts).unwrap();
                let (invocation, publications) =
                    crate::output::preflight(invocation, root.path(), context)
                        .unwrap()
                        .into_parts();
                let ResolvedInvocation::Rustdoc(args) = invocation else {
                    panic!("expected Rustdoc build");
                };
                (args, publications)
            };
            let control = merman::OperationControl::new();
            let mut context = RunContext::for_test(
                Box::new(std::io::empty()),
                SharedWriter::new(std::io::sink()),
                SharedWriter::new(std::io::sink()),
            );
            let mut previous_config_text = config_text.clone();
            for index in 0..STALE {
                let name = format!("stale-{index}");
                fs::write(root.path().join(format!("{name}.md")), "# Stale\n").unwrap();
                writeln!(
                    previous_config_text,
                    "[[fragments]]\nid = \"{name}\"\nsource = \"{name}.md\""
                )
                .unwrap();
            }
            fs::write(root.path().join(config_path), previous_config_text).unwrap();
            let (args, mut publications) = preflight(&context);
            let resources = args.resources;
            let previous_config = args.into_config().unwrap();
            build(
                &previous_config,
                &resources,
                &control,
                &mut publications,
                &mut context,
                true,
                1,
            )
            .unwrap();
            let previous_receipt = fs::read(previous_config.receipt_path()).unwrap();
            let stale_paths = (0..STALE)
                .map(|index| {
                    previous_config
                        .output_root()
                        .join(format!("stale-{index}.md"))
                })
                .collect::<Vec<_>>();
            assert_eq!(
                stale_paths.iter().filter(|path| path.is_file()).count(),
                STALE
            );

            fs::write(root.path().join(config_path), config_text).unwrap();
            let mut context = context.with_publication(Box::new(InputChangingPublication {
                input: root.path().join(format!("fragment-{}.md", FRAGMENTS - 1)),
                change,
                control: control.clone(),
            }));
            let (args, mut publications) = preflight(&context);
            let resources = args.resources;
            let config = args.into_config().unwrap();
            let result = build(
                &config,
                &resources,
                &control,
                &mut publications,
                &mut context,
                true,
                1,
            );

            match change {
                InputChange::None => result.unwrap(),
                InputChange::ReplaceBeforeApproval => {
                    let error = result.unwrap_err().to_string();
                    assert!(
                        error.contains("protected Rustdoc source changed identity after preflight"),
                        "{error}"
                    );
                }
                InputChange::RewriteBeforeCommit => {
                    let error = result.unwrap_err().to_string();
                    assert!(
                        error.contains("Rustdoc source or include changed after generation"),
                        "{error}"
                    );
                }
                InputChange::CancelBeforeCommit => {
                    let error = result.unwrap_err();
                    assert_eq!(
                        error.as_cancelled(),
                        Some(&merman::OperationCancelled {
                            phase: merman::OperationPhase::Admission,
                            reason: merman::CancelReason::Requested,
                        })
                    );
                    assert_eq!(
                        error.exit_code(),
                        std::process::ExitCode::from(crate::operation::SIGINT_EXIT_CODE)
                    );
                }
            }

            let committed = matches!(change, InputChange::None);
            if !matches!(change, InputChange::ReplaceBeforeApproval) {
                assert_eq!(
                    publications.protected_input_checks(),
                    2 * (FRAGMENTS + 1),
                    "one pass on acquisition and one on approval, including {STALE} stale artifacts"
                );
            }
            assert_eq!(
                fs::read(config.receipt_path()).unwrap() != previous_receipt,
                committed
            );
            assert_eq!(
                stale_paths.iter().filter(|path| path.is_file()).count(),
                if committed { 0 } else { STALE }
            );
            assert!(!config.output_root().join(".merman.transaction").exists());
        }
    }

    fn observed_generation(path: &Path) -> TargetGeneration {
        let identity = same_file::Handle::from_path(path).expect("target identity");
        TargetGeneration::from_preflight_identity(Some(Arc::new(identity)))
    }

    #[test]
    fn managed_target_backup_budget_is_aggregate_across_sparse_outputs() {
        let root = tempfile::tempdir().expect("tempdir");
        let first = root.path().join("first.md");
        let second = root.path().join("second.md");
        File::create(&first)
            .and_then(|file| file.set_len(6))
            .expect("first sparse target");
        File::create(&second)
            .and_then(|file| file.set_len(6))
            .expect("second sparse target");

        let mut resources = ResolvedResourcePolicy::for_profile(
            merman::model::resources::ResourceProfile::UnboundedForTrustedInput,
        );
        resources
            .apply_override("max_staged_bytes", 10)
            .expect("test override");
        let mut backup_bytes = resources.checked_bytes(ByteLedgerKind::StagedOutput);
        let control = merman::OperationControl::new();

        observe_managed_target(
            &first,
            None,
            observed_generation(&first),
            &mut backup_bytes,
            None,
            &control,
        )
        .expect("first target fits aggregate budget");
        let error = match observe_managed_target(
            &second,
            None,
            observed_generation(&second),
            &mut backup_bytes,
            None,
            &control,
        ) {
            Ok(_) => panic!("second target must exceed aggregate budget"),
            Err(error) => error,
        };

        assert_eq!(error.exit_code(), std::process::ExitCode::from(1));
        assert!(matches!(
            error,
            CliError::Resource(source)
                if matches!(
                    *source,
                    crate::resources::ResourceLedgerError::LimitExceeded {
                        limit: "max_staged_bytes",
                        actual: 12,
                        max: 10,
                        ..
                    }
                )
        ));
        assert!(!root.path().join(".merman.transaction").exists());
    }

    #[test]
    fn captured_receipt_bytes_share_the_content_pin_read() {
        let root = tempfile::tempdir().expect("tempdir");
        let receipt = root.path().join("receipt.json");
        std::fs::write(&receipt, b"approved receipt bytes").expect("write receipt");
        let generation = observed_generation(&receipt);
        let mut resources = ResolvedResourcePolicy::for_profile(
            merman::model::resources::ResourceProfile::UnboundedForTrustedInput,
        );
        resources
            .apply_override("max_staged_bytes", 1024)
            .expect("test override");
        let mut backup_bytes = resources.checked_bytes(ByteLedgerKind::StagedOutput);
        let control = merman::OperationControl::new();

        let observation = observe_managed_target(
            &receipt,
            None,
            generation,
            &mut backup_bytes,
            Some(1024),
            &control,
        )
        .expect("observe receipt");
        std::fs::write(&receipt, b"temporary alternate bytes").expect("write alternate receipt");
        std::fs::write(&receipt, b"approved receipt bytes").expect("restore approved receipt");

        assert_eq!(
            observation.captured_bytes.as_deref(),
            Some(b"approved receipt bytes".as_slice())
        );
        let expected_sha256: [u8; 32] = Sha256::digest(b"approved receipt bytes").into();
        assert_eq!(observation.sha256, Some(expected_sha256));
    }
}
