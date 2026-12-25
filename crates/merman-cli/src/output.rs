use crate::error::CliError;
#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
use crate::error::InputRole;
#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
use crate::error::{FileOperation, safe_path};
#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
use crate::input::{IO_CHUNK_BYTES, InputReadError};
#[cfg(any(feature = "svg", feature = "ascii"))]
use crate::invocation::ResolvedDestination;
use crate::invocation::ResolvedInput;
use crate::invocation::ResolvedInvocation;
use crate::io::anchored_absolute;
#[cfg(feature = "markdown")]
use crate::io::is_native_markdown_path;
#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
use crate::io::lexical_absolute;
#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
use merman_fs_tx::atomic::{AtomicBackend, SystemAtomicBackend};
#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
use merman_fs_tx::identity::DirectoryIdentity;
#[cfg(feature = "markdown")]
use merman_fs_tx::identity::{ApprovedTransactionRoot, ProjectedDirectoryError};
#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
use merman_fs_tx::same_file;
use std::path::{Path, PathBuf};

#[cfg(feature = "markdown")]
use std::collections::HashMap;
#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
use std::ffi::{OsStr, OsString};
#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
use std::io::Write;
#[cfg(feature = "markdown")]
use std::path::Component;
#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
use std::sync::{Arc, OnceLock};

#[cfg(feature = "markdown")]
const NUMBERED_PREFLIGHT_CHECKPOINT_INTERVAL: usize = 64;

#[cfg(feature = "markdown")]
pub(crate) mod transaction_targets;

pub(crate) struct LocalPreflight {
    invocation: ResolvedInvocation,
    publications: PublicationGuards,
}

impl LocalPreflight {
    pub(crate) fn into_parts(self) -> (ResolvedInvocation, PublicationGuards) {
        (self.invocation, self.publications)
    }

    pub(crate) fn path_free(invocation: ResolvedInvocation) -> Result<Self, CliError> {
        let is_path_free = match &invocation {
            ResolvedInvocation::Capabilities(_) => true,
            #[cfg(any(feature = "svg", feature = "ascii"))]
            ResolvedInvocation::ThemeList { .. }
            | ResolvedInvocation::ThemeExport {
                output: ResolvedDestination::Stdout,
                ..
            } => true,
            #[cfg(any(feature = "svg", feature = "ascii"))]
            ResolvedInvocation::ThemeCheck(args) => matches!(args.input, ResolvedInput::Stdin),
            #[cfg(feature = "analysis")]
            ResolvedInvocation::LintRules(_) => true,
            #[cfg(feature = "shell-completions")]
            ResolvedInvocation::Completion(_) => true,
            _ => false,
        };
        if !is_path_free {
            return Err(CliError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "current working directory is unavailable",
            )));
        }
        Ok(Self {
            invocation,
            publications: PublicationGuards::new(None),
        })
    }
}

#[derive(Debug, Clone)]
pub(crate) struct PublicationGuards {
    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    protected: Vec<GuardedInput>,
    #[cfg(all(test, feature = "rustdoc"))]
    protected_input_checks: Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    cwd: Option<PathBuf>,
    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    scopes: Vec<Arc<PublicationScope>>,
    #[cfg(feature = "markdown")]
    transaction_root: Option<Arc<DirectoryGuard>>,
    #[cfg(feature = "markdown")]
    recovered_generations: HashMap<PathBuf, RestoredTransactionTarget>,
}

#[cfg(feature = "rustdoc")]
pub(crate) struct VerifiedTransactionPreflight<'a>(&'a PublicationGuards);

#[cfg(feature = "rustdoc")]
impl VerifiedTransactionPreflight<'_> {
    pub(crate) fn approved_target(
        &self,
        requested: &Path,
    ) -> Result<ApprovedTransactionTarget, CliError> {
        self.0.transaction_target_from_preflight(requested)
    }

    pub(crate) fn approve_stale_artifact(
        &self,
        acquired: &AcquiredTransaction,
        target: &merman_fs_tx::engine::RelativeTarget,
    ) -> Result<ApprovedTransactionTarget, CliError> {
        acquired.stale_artifact_from_preflight(self.0, target)
    }
}

#[cfg(feature = "markdown")]
#[derive(Debug, Clone)]
pub(crate) struct ApprovedTransactionTarget {
    path: PathBuf,
    generation: merman_fs_tx::engine::TargetGeneration,
}

#[cfg(feature = "markdown")]
#[derive(Debug, Clone)]
struct RestoredTransactionTarget {
    generation: merman_fs_tx::engine::TargetGeneration,
    replaces_preflight: bool,
}

#[cfg(feature = "markdown")]
impl ApprovedTransactionTarget {
    pub(crate) fn into_parts(self) -> (PathBuf, merman_fs_tx::engine::TargetGeneration) {
        (self.path, self.generation)
    }
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
#[derive(Debug, Clone)]
struct GuardedInput {
    directory: bool,
    role: &'static str,
    requested: PathBuf,
    absolute: PathBuf,
    #[cfg(feature = "markdown")]
    lexical: PathBuf,
    #[cfg(feature = "markdown")]
    canonical: PathBuf,
    identity: Arc<same_file::Handle>,
}

impl PublicationGuards {
    pub(crate) fn new(cwd: Option<&Path>) -> Self {
        #[cfg(not(any(feature = "fixes", feature = "svg", feature = "ascii")))]
        let _ = cwd;
        Self {
            #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
            protected: Vec::new(),
            #[cfg(all(test, feature = "rustdoc"))]
            protected_input_checks: Arc::default(),
            #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
            cwd: cwd.map(Path::to_path_buf),
            #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
            scopes: Vec::new(),
            #[cfg(feature = "markdown")]
            transaction_root: None,
            #[cfg(feature = "markdown")]
            recovered_generations: HashMap::new(),
        }
    }

    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    fn protect(&mut self, inputs: &[ProtectedInput]) {
        self.protected
            .extend(inputs.iter().map(|input| GuardedInput {
                directory: input.directory,
                role: input.role,
                requested: input.requested.clone(),
                absolute: input.absolute.clone(),
                #[cfg(feature = "markdown")]
                lexical: input.lexical.clone(),
                #[cfg(feature = "markdown")]
                canonical: input.canonical.clone(),
                identity: Arc::clone(&input.identity),
            }));
    }

    #[cfg(feature = "rustdoc")]
    pub(crate) fn protect_rustdoc_input(
        &mut self,
        path: &Path,
        identity: &Arc<same_file::Handle>,
    ) -> Result<(), CliError> {
        if self
            .protected
            .iter()
            .any(|input| input.canonical == path && *input.identity == **identity)
        {
            return Ok(());
        }
        let cwd = self.working_directory()?.to_path_buf();
        let input = ProtectedInput::protect_acquired("Rustdoc include", path, identity, &cwd)?;
        self.protect(&[input]);
        Ok(())
    }

    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    pub(crate) fn verify(&self) -> Result<(), CliError> {
        for input in &self.protected {
            #[cfg(all(test, feature = "rustdoc"))]
            self.protected_input_checks
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let identity =
                checked_file_identity(&input.absolute, input.directory).map_err(|source| {
                    CliError::file(FileOperation::VerifyPublication, &input.requested, source)
                })?;
            if identity != *input.identity {
                return Err(CliError::file(
                    FileOperation::VerifyPublication,
                    &input.requested,
                    std::io::Error::other(format!(
                        "protected {} changed identity after preflight",
                        input.role
                    )),
                ));
            }
        }
        Ok(())
    }

    #[cfg(all(test, feature = "rustdoc"))]
    pub(crate) fn protected_input_checks(&self) -> usize {
        self.protected_input_checks
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    fn approve_exact(&mut self, target: FileTarget) -> Result<(), CliError> {
        self.approve_exact_with_policy(target, false)
    }

    #[cfg(feature = "fixes")]
    fn approve_fix_write(&mut self, target: FileTarget) -> Result<(), CliError> {
        self.approve_exact_with_policy(target, true)
    }

    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    fn approve_exact_with_policy(
        &mut self,
        target: FileTarget,
        allow_protected_target: bool,
    ) -> Result<(), CliError> {
        let cwd = self.working_directory()?;
        self.approve_scope(PublicationScope {
            matcher: PublicationMatcher::Exact {
                path: lexical_absolute(&target.requested, cwd),
                identity: target.identity,
            },
            parent: target.parent,
            allow_protected_target,
        })
    }

    #[cfg(feature = "markdown")]
    fn approve_numbered(
        &mut self,
        namespace: crate::markdown::NumberedOutputNamespace,
        guard: NumberedTargetGuard,
    ) -> Result<(), CliError> {
        let cwd = self.working_directory()?;
        self.approve_scope(PublicationScope {
            matcher: PublicationMatcher::Numbered {
                directory: lexical_absolute(namespace.directory(), cwd),
                namespace,
                existing: guard.existing,
            },
            parent: guard.parent,
            allow_protected_target: false,
        })
    }

    #[cfg(feature = "markdown")]
    fn approve_transaction_root(&mut self, guard: DirectoryGuard) -> Result<(), CliError> {
        if self.transaction_root.is_some() {
            return Err(CliError::InvalidOutput(
                "one invocation cannot own more than one transaction root".to_string(),
            ));
        }
        self.transaction_root = Some(Arc::new(guard));
        Ok(())
    }

    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    fn approve_scope(&mut self, scope: PublicationScope) -> Result<(), CliError> {
        #[cfg(feature = "markdown")]
        for existing in &self.scopes {
            if existing.matcher.directory() == scope.matcher.directory()
                && !existing.parent.is_consistent_with(&scope.parent)
            {
                return Err(publication_identity_changed(scope.matcher.directory()));
            }
        }
        self.scopes.push(Arc::new(scope));
        Ok(())
    }

    #[cfg(feature = "markdown")]
    pub(crate) fn prepare_transaction_root(&self) -> Result<ApprovedTransactionRoot, CliError> {
        let guard = self.transaction_root.as_ref().ok_or_else(|| {
            CliError::InvalidOutput(
                "Markdown output has no transaction root approved by local preflight".to_string(),
            )
        })?;
        self.verify()?;
        guard.verify_anchor()?;
        let directory = &guard.expected;
        let identity = guard.create_and_seal()?;
        Ok(ApprovedTransactionRoot::new(directory.clone(), identity))
    }

    #[cfg(feature = "markdown")]
    pub(crate) fn prepare_directory(
        &self,
        path: &Path,
    ) -> Result<ApprovedTransactionRoot, CliError> {
        let matching = self.approved_directory_scopes(path)?;
        let directory = &matching[0].parent.expected;
        let identity = matching[0].parent.create_and_seal()?;
        for scope in matching.iter().skip(1) {
            scope.parent.seal_as(&identity)?;
        }
        Ok(ApprovedTransactionRoot::new(directory.clone(), identity))
    }

    #[cfg(feature = "markdown")]
    pub(crate) fn approved_directory_path(&self, path: &Path) -> Result<PathBuf, CliError> {
        let matching = self.approved_directory_scopes(path)?;
        Ok(matching[0].parent.expected.clone())
    }

    #[cfg(feature = "markdown")]
    pub(crate) fn approved_transaction_target(
        &self,
        requested: &Path,
    ) -> Result<ApprovedTransactionTarget, CliError> {
        self.verify()?;
        self.transaction_target_from_preflight(requested)
    }

    #[cfg(feature = "rustdoc")]
    pub(crate) fn verify_transaction_preflight(
        &self,
    ) -> Result<VerifiedTransactionPreflight<'_>, CliError> {
        self.verify()?;
        Ok(VerifiedTransactionPreflight(self))
    }

    #[cfg(feature = "markdown")]
    fn transaction_target_from_preflight(
        &self,
        requested: &Path,
    ) -> Result<ApprovedTransactionTarget, CliError> {
        let lexical = lexical_absolute(requested, self.working_directory()?);
        let file_name = lexical.file_name().ok_or_else(|| {
            CliError::InvalidOutput(format!(
                "output target {} must name a file",
                safe_path(requested)
            ))
        })?;
        let scope = self
            .scopes
            .iter()
            .find(|scope| {
                scope.matcher.matches(&lexical)
                    || (scope.parent.expected.join(file_name) == lexical
                        && scope.matcher.contains_file_name(file_name))
            })
            .ok_or_else(|| {
                CliError::InvalidOutput(format!(
                    "output target {} was not approved by local preflight",
                    safe_path(requested)
                ))
            })?;
        scope.parent.verify_anchor()?;
        let path = scope.parent.expected.join(file_name);
        let generation = self
            .recovered_generations
            .get(&path)
            .filter(|restored| restored.replaces_preflight)
            .map(|restored| restored.generation.clone())
            .unwrap_or_else(|| {
                merman_fs_tx::engine::TargetGeneration::from_preflight_identity(
                    scope.matcher.target_identity(file_name),
                )
            });
        Ok(ApprovedTransactionTarget { path, generation })
    }

    #[cfg(feature = "markdown")]
    pub(crate) fn record_restored_transaction_target(
        &mut self,
        target: &Path,
        before: Option<&same_file::Handle>,
        restored: Option<same_file::Handle>,
    ) {
        let (Some(parent), Some(name)) = (target.parent(), target.file_name()) else {
            return;
        };
        let replaces_preflight = self
            .scopes
            .iter()
            .find(|scope| scope.parent.expected == parent && scope.matcher.contains_file_name(name))
            .is_some_and(|scope| scope.matcher.target_identity(name).as_deref() == before)
            && !self.protected.iter().any(|input| {
                input.canonical == target || restored.as_ref() == Some(input.identity.as_ref())
            });
        self.recovered_generations.insert(
            target.to_path_buf(),
            RestoredTransactionTarget {
                generation: merman_fs_tx::engine::TargetGeneration::from_preflight_identity(
                    restored.map(Arc::new),
                ),
                replaces_preflight,
            },
        );
    }
}

#[cfg(feature = "markdown")]
impl merman_fs_tx::engine::RecoveryRecorder for PublicationGuards {
    fn record_restored_target(
        &mut self,
        target: &Path,
        before: Option<&same_file::Handle>,
        restored: Option<same_file::Handle>,
    ) {
        self.record_restored_transaction_target(target, before, restored);
    }
}

#[cfg(feature = "markdown")]
pub(crate) fn write_stage_slot_controlled(
    slot: merman_fs_tx::engine::StageSlot,
    bytes: &[u8],
    control: &merman::OperationControl,
) -> Result<(), CliError> {
    slot.write_bytes_with_checkpoint(bytes, || {
        crate::operation::checkpoint(control, merman::OperationPhase::Emit)
    })
    .map_err(|error| match error {
        merman_fs_tx::engine::StageWriteError::Transaction(error) => CliError::from(error),
        merman_fs_tx::engine::StageWriteError::Control(error) => error,
    })
}

impl PublicationGuards {
    #[cfg(feature = "markdown")]
    fn approved_directory_scopes(
        &self,
        path: &Path,
    ) -> Result<Vec<&Arc<PublicationScope>>, CliError> {
        let lexical = lexical_absolute(path, self.working_directory()?);
        let matching = self
            .scopes
            .iter()
            .filter(|scope| scope.matcher.directory() == lexical)
            .collect::<Vec<_>>();
        if matching.is_empty() {
            return Err(CliError::InvalidOutput(format!(
                "output directory {} was not approved by local preflight",
                safe_path(path)
            )));
        }
        self.verify()?;
        for scope in &matching {
            scope.parent.verify_anchor()?;
            if !scope.parent.is_consistent_with(&matching[0].parent) {
                return Err(publication_identity_changed(path));
            }
        }
        Ok(matching)
    }

    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    fn publication_for(&self, requested: &Path) -> Result<ApprovedPublication, CliError> {
        self.verify()?;
        let lexical = lexical_absolute(requested, self.working_directory()?);
        let file_name = lexical.file_name().ok_or_else(|| {
            CliError::InvalidOutput(format!(
                "output target {} must name a file",
                safe_path(requested)
            ))
        })?;
        let scope = self
            .scopes
            .iter()
            .find(|scope| scope.matcher.matches(&lexical))
            .ok_or_else(|| {
                CliError::InvalidOutput(format!(
                    "output target {} was not approved by local preflight",
                    safe_path(requested)
                ))
            })?;
        Ok(ApprovedPublication {
            path: scope.parent.expected.join(file_name),
            parent_identity: scope.parent.seal()?,
            target_identity: scope.matcher.target_identity(file_name),
            allow_protected_target: scope.allow_protected_target,
        })
    }

    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    fn working_directory(&self) -> Result<&Path, CliError> {
        self.cwd.as_deref().ok_or_else(|| {
            CliError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "current working directory is unavailable",
            ))
        })
    }
}

pub(crate) fn preflight(
    mut invocation: ResolvedInvocation,
    cwd: &Path,
    context: &crate::runtime::RunContext,
) -> Result<LocalPreflight, CliError> {
    #[cfg(not(any(feature = "svg", feature = "ascii")))]
    let _ = context;
    #[cfg(any(feature = "svg", feature = "ascii"))]
    let operation_control = context.operation_control();
    #[cfg(any(feature = "svg", feature = "ascii"))]
    crate::operation::checkpoint(operation_control, merman::OperationPhase::Admission)?;
    #[allow(unused_mut)]
    let mut publications = PublicationGuards::new(Some(cwd));
    match &mut invocation {
        #[cfg(any(feature = "svg", feature = "ascii"))]
        ResolvedInvocation::ThemeExport { output, .. } => {
            if let Some(path) = output.file() {
                let target = preflight_file_target(path, cwd, &[], MissingParent::Reject)?;
                publications.approve_exact(target)?;
            }
        }
        #[cfg(feature = "fixes")]
        ResolvedInvocation::Fix(args) => {
            let inputs = preflight_fix(args, cwd, &mut publications)?;
            publications.protect(&inputs);
        }
        #[cfg(any(feature = "svg", feature = "ascii"))]
        ResolvedInvocation::Render(args) => {
            let inputs = render_inputs(&args.input, &args.common, None)?;
            if let Some(target) = args.output.destination().file() {
                let target = preflight_file_target(target, cwd, &inputs, MissingParent::Reject)?;
                publications.approve_exact(target)?;
            }
            #[cfg(feature = "layout-shoal")]
            if let Some(path) = &args.common.render.preview_frame_out {
                let target = preflight_file_target(path, cwd, &inputs, MissingParent::Reject)?;
                if target.identity.is_some() {
                    return Err(CliError::InvalidOutput(
                        "--preview-frame-out requires a new file".to_owned(),
                    ));
                }
                approve_render_sidecar(target, "preview layout frame", &mut publications)?;
            }
            publications.protect(&inputs);
        }
        #[cfg(feature = "markdown")]
        ResolvedInvocation::Batch(args) => {
            let inputs = render_inputs(&args.input, &args.common, None)?;
            let transaction_root = prospective_directory(
                &anchored_absolute(&args.output_root, cwd),
                &args.output_root,
                MissingParent::Allow,
            )?;
            let target = args
                .output
                .destination()
                .file()
                .expect("native batch normalization always selects a file target");
            let namespace = crate::markdown::NumberedOutputNamespace::new(
                target,
                args.output.format(),
                Some(&args.output_root),
            );
            let target = preflight_file_target(target, cwd, &inputs, MissingParent::Allow)?;
            publications.approve_exact(target)?;
            let manifest_path = crate::markdown::native_manifest_path(&args.output_root);
            let manifest =
                preflight_file_target(&manifest_path, cwd, &inputs, MissingParent::Allow)?;
            require_transaction_descendant(&transaction_root, &manifest.parent, &manifest_path)?;
            publications.approve_exact(manifest)?;
            let parent = preflight_numbered_namespace(
                &namespace,
                cwd,
                &inputs,
                MissingParent::Allow,
                operation_control,
            )?;
            require_transaction_descendant(
                &transaction_root,
                &parent.parent,
                namespace.directory(),
            )?;
            publications.approve_numbered(namespace, parent)?;
            publications.approve_transaction_root(transaction_root)?;
            publications.protect(&inputs);
        }
        #[cfg(feature = "rustdoc")]
        ResolvedInvocation::Rustdoc(args) => {
            preflight_rustdoc(args, cwd, &mut publications, operation_control)?;
        }
        #[cfg(feature = "svg")]
        ResolvedInvocation::Mmdc(args) => {
            let inputs = render_inputs(
                &args.input,
                &args.common,
                args.compatibility.puppeteer_config_file.as_deref(),
            )?;
            if let Some(target) = args.output.destination().file() {
                #[cfg(feature = "markdown")]
                if matches!(
                    args.workflow,
                    crate::invocation::ResolvedWorkflow::MarkdownBatch
                ) {
                    let output_parent = anchored_absolute(target, cwd)
                        .parent()
                        .map(Path::to_path_buf)
                        .ok_or_else(|| {
                            CliError::InvalidOutput(format!(
                                "mmdc Markdown output {} has no parent directory",
                                safe_path(target)
                            ))
                        })?;
                    let transaction_root =
                        prospective_directory(&output_parent, target, MissingParent::Reject)?;
                    if is_native_markdown_path(target) {
                        let target =
                            preflight_file_target(target, cwd, &inputs, MissingParent::Reject)?;
                        publications.approve_exact(target)?;
                    }
                    let namespace = crate::markdown::NumberedOutputNamespace::new(
                        target,
                        args.output.format(),
                        args.compatibility.artefacts.as_deref(),
                    );
                    let missing_parent = if args.compatibility.artefacts.is_some() {
                        MissingParent::Allow
                    } else {
                        MissingParent::Reject
                    };
                    let parent = preflight_numbered_namespace(
                        &namespace,
                        cwd,
                        &inputs,
                        missing_parent,
                        operation_control,
                    )?;
                    let manifest_path = crate::markdown::strict_manifest_path(target)?;
                    let manifest =
                        preflight_file_target(&manifest_path, cwd, &inputs, MissingParent::Reject)?;
                    require_transaction_descendant(
                        &transaction_root,
                        &parent.parent,
                        namespace.directory(),
                    )?;
                    require_transaction_descendant(
                        &transaction_root,
                        &manifest.parent,
                        &manifest_path,
                    )?;
                    publications.approve_exact(manifest)?;
                    publications.approve_transaction_root(transaction_root)?;
                    publications.approve_numbered(namespace, parent)?;
                } else {
                    let target =
                        preflight_file_target(target, cwd, &inputs, MissingParent::Reject)?;
                    publications.approve_exact(target)?;
                }

                #[cfg(not(feature = "markdown"))]
                {
                    let target =
                        preflight_file_target(target, cwd, &inputs, MissingParent::Reject)?;
                    publications.approve_exact(target)?;
                }
            }
            publications.protect(&inputs);
        }
        _ => {}
    }

    anchor_acquisition_paths(&mut invocation, cwd);
    Ok(LocalPreflight {
        invocation,
        publications,
    })
}

#[cfg(feature = "rustdoc")]
fn preflight_rustdoc(
    args: &mut crate::invocation::ResolvedRustdoc,
    cwd: &Path,
    publications: &mut PublicationGuards,
    control: &merman::OperationControl,
) -> Result<(), CliError> {
    args.anchor_config(cwd);
    let mut config =
        crate::rustdoc::config::load(args.requested_config()?, &args.resources, control)?;
    let mut inputs = Vec::with_capacity(config.fragments().len() + 1);
    let root_identity = DirectoryIdentity::open(config.root()).map_err(|source| {
        CliError::file(FileOperation::VerifyPublication, config.root(), source)
    })?;
    if !root_identity.same_file(config.root_identity()) {
        return Err(CliError::file(
            FileOperation::VerifyPublication,
            config.root(),
            std::io::Error::other("Rustdoc configuration root changed identity after acquisition"),
        ));
    }
    inputs.push(ProtectedInput::protect_acquired(
        "Rustdoc configuration",
        config.path(),
        config.identity(),
        cwd,
    )?);
    for fragment in config.fragments() {
        inputs.push(ProtectedInput::protect_acquired(
            "Rustdoc source",
            fragment.source(),
            fragment.identity(),
            cwd,
        )?);
    }

    reject_rustdoc_output_symlink_components(config.root(), config.output_root())?;
    let output_root = prospective_directory(
        config.output_root(),
        config.output_root(),
        MissingParent::Allow,
    )?;
    if output_root.expected.strip_prefix(config.root()).is_err() {
        return Err(CliError::InvalidOutput(format!(
            "managed Rustdoc output root {} escapes configuration root {}",
            safe_path(&output_root.expected),
            safe_path(config.root())
        )));
    }
    for input in &inputs {
        if input.canonical.starts_with(&output_root.expected) {
            return Err(CliError::InvalidOutput(format!(
                "managed output root {} overlaps protected {} {}",
                safe_path(&output_root.expected),
                input.role,
                safe_path(&input.requested)
            )));
        }
    }

    // The filesystem may canonicalize an existing ancestor to a different spelling, notably on
    // case-insensitive filesystems. Every later target and transaction comparison must use the
    // exact root approved by preflight.
    config.adopt_approved_output_root(output_root.expected.clone());

    for fragment in config.fragments() {
        let output = fragment.output(config.output_root());
        let target = preflight_file_target(&output, cwd, &inputs, MissingParent::Allow)?;
        require_transaction_descendant(&output_root, &target.parent, &output)?;
        publications.approve_exact(target)?;
    }
    let receipt = config.receipt_path();
    let target = preflight_file_target(&receipt, cwd, &inputs, MissingParent::Allow)?;
    require_transaction_descendant(&output_root, &target.parent, &receipt)?;
    publications.approve_exact(target)?;
    publications.approve_transaction_root(output_root)?;
    publications.protect(&inputs);
    args.prepare_config(config)
}

#[cfg(feature = "rustdoc")]
fn reject_rustdoc_output_symlink_components(
    root: &Path,
    output_root: &Path,
) -> Result<(), CliError> {
    let relative = output_root.strip_prefix(root).map_err(|_| {
        CliError::InvalidOutput(format!(
            "managed Rustdoc output root {} escapes configuration root {}",
            safe_path(output_root),
            safe_path(root)
        ))
    })?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        current.push(component.as_os_str());
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if merman_fs_tx::is_link(&metadata) => {
                return Err(CliError::InvalidOutput(format!(
                    "managed Rustdoc output root {} contains symlink component {}",
                    safe_path(output_root),
                    safe_path(&current)
                )));
            }
            Ok(metadata) if current != output_root && !metadata.is_dir() => {
                return Err(CliError::InvalidOutput(format!(
                    "managed Rustdoc output ancestor {} is not a directory",
                    safe_path(&current)
                )));
            }
            Ok(_) => {}
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => break,
            Err(source) => {
                return Err(CliError::file(FileOperation::Inspect, &current, source));
            }
        }
    }
    Ok(())
}

#[cfg(feature = "rustdoc")]
fn verify_rustdoc_identity(
    path: &Path,
    expected: &Arc<same_file::Handle>,
    role: &str,
) -> Result<(), CliError> {
    let current = checked_file_identity(path, false)
        .map_err(|source| CliError::file(FileOperation::VerifyPublication, path, source))?;
    if current != **expected {
        return Err(CliError::file(
            FileOperation::VerifyPublication,
            path,
            std::io::Error::other(format!("Rustdoc {role} changed identity after acquisition")),
        ));
    }
    Ok(())
}

fn anchor_acquisition_paths(invocation: &mut ResolvedInvocation, cwd: &Path) {
    match invocation {
        ResolvedInvocation::Capabilities(_) => {}
        ResolvedInvocation::Detect(args) => {
            anchor_input(&mut args.input, cwd);
        }
        ResolvedInvocation::Parse(args) => {
            anchor_input(&mut args.input, cwd);
            anchor_optional_path(&mut args.parse.source.config_file, cwd);
        }
        #[cfg(feature = "svg")]
        ResolvedInvocation::Layout(args) => {
            anchor_input(&mut args.input, cwd);
            anchor_optional_path(&mut args.parse.config_file, cwd);
        }
        #[cfg(any(feature = "svg", feature = "ascii"))]
        ResolvedInvocation::ThemeCheck(args) => {
            anchor_input(&mut args.input, cwd);
        }
        #[cfg(any(feature = "svg", feature = "ascii"))]
        ResolvedInvocation::ThemeList { .. } | ResolvedInvocation::ThemeExport { .. } => {}
        #[cfg(feature = "analysis")]
        ResolvedInvocation::Lint(args) => {
            anchor_input(&mut args.input, cwd);
            anchor_optional_path(&mut args.analysis.config_file, cwd);
        }
        #[cfg(feature = "fixes")]
        ResolvedInvocation::Fix(args) => {
            anchor_input(&mut args.input, cwd);
            anchor_optional_path(&mut args.analysis.config_file, cwd);
        }
        #[cfg(feature = "analysis")]
        ResolvedInvocation::LintRules(_) => {}
        #[cfg(any(feature = "svg", feature = "ascii"))]
        ResolvedInvocation::Render(args) => {
            anchor_input(&mut args.input, cwd);
            anchor_render_inputs(&mut args.common, cwd);
        }
        #[cfg(feature = "markdown")]
        ResolvedInvocation::Batch(args) => {
            anchor_input(&mut args.input, cwd);
            anchor_render_inputs(&mut args.common, cwd);
        }
        #[cfg(feature = "svg")]
        ResolvedInvocation::Mmdc(args) => {
            anchor_input(&mut args.input, cwd);
            anchor_render_inputs(&mut args.common, cwd);
            anchor_optional_path(&mut args.compatibility.puppeteer_config_file, cwd);
        }
        #[cfg(feature = "rustdoc")]
        ResolvedInvocation::Rustdoc(args) => {
            args.anchor_config(cwd);
        }
        #[cfg(feature = "shell-completions")]
        ResolvedInvocation::Completion(_) => {}
    }
}

fn anchor_input(input: &mut ResolvedInput, cwd: &Path) {
    if let ResolvedInput::File(path) = input {
        *path = anchored_absolute(path, cwd);
    }
}

fn anchor_optional_path(path: &mut Option<PathBuf>, cwd: &Path) {
    if let Some(path) = path {
        *path = anchored_absolute(path, cwd);
    }
}

#[cfg(any(feature = "svg", feature = "ascii"))]
fn anchor_render_inputs(common: &mut crate::invocation::ResolvedRenderCommon, cwd: &Path) {
    anchor_optional_path(&mut common.parse.config_file, cwd);
    if let Some(crate::theme::ThemeInput::Document(input)) = &mut common.theme.theme {
        anchor_input(input, cwd);
    }
    #[cfg(feature = "svg")]
    {
        anchor_optional_path(&mut common.css_file, cwd);
    }
    #[cfg(feature = "layout-shoal")]
    {
        anchor_optional_path(&mut common.render.preview_frame_in, cwd);
        anchor_optional_path(&mut common.render.preview_frame_out, cwd);
    }
}

#[cfg(feature = "fixes")]
fn preflight_fix(
    args: &mut crate::invocation::ResolvedFix,
    cwd: &Path,
    publications: &mut PublicationGuards,
) -> Result<Vec<ProtectedInput>, CliError> {
    use crate::invocation::ResolvedFixMode;

    let mut inputs = Vec::new();
    if let Some(path) = args.input.file() {
        inputs.push(ProtectedInput::inspect(
            "Input file",
            InputRole::Primary,
            path,
            cwd,
        )?);
    }
    if let Some(path) = args.analysis.config_file.as_deref() {
        inputs.push(ProtectedInput::inspect(
            "configuration input",
            InputRole::Auxiliary,
            path,
            cwd,
        )?);
    }

    match &mut args.mode {
        ResolvedFixMode::Stdout | ResolvedFixMode::Check | ResolvedFixMode::Diff => {}
        ResolvedFixMode::Output(target) => {
            if args.input.file().is_some_and(|input| input == target) {
                return Err(CliError::InvalidOutput(format!(
                    "fix output {} aliases the primary input; use --write for in-place fixes",
                    safe_path(target)
                )));
            }
            let target = preflight_file_target(target, cwd, &inputs, MissingParent::Reject)?;
            publications.approve_exact(target)?;
        }
        ResolvedFixMode::WriteInput(target) => {
            let primary = inputs.first().ok_or_else(|| {
                CliError::InvalidInput("--write requires a file input, not stdin".to_string())
            })?;
            for protected in inputs.iter().skip(1) {
                reject_alias(primary, protected, "fix --write target")?;
            }
            *target = primary.canonical.clone();
            let target = preflight_file_target(target, cwd, &[], MissingParent::Reject)?;
            publications.approve_fix_write(target)?;
        }
    }
    Ok(inputs)
}

#[cfg(any(feature = "svg", feature = "ascii"))]
fn render_inputs(
    input: &ResolvedInput,
    common: &crate::invocation::ResolvedRenderCommon,
    puppeteer_config: Option<&Path>,
) -> Result<Vec<ProtectedInput>, CliError> {
    #[cfg(feature = "icons")]
    crate::render::validate_icon_source_count(&common.icons, &common.resources)?;

    let mut inputs = Vec::new();
    if let Some(path) = input.file() {
        inputs.push(ProtectedInput::inspect(
            "Input file",
            InputRole::Primary,
            path,
            &common.cwd,
        )?);
    }
    if let Some(path) = common.parse.config_file.as_deref() {
        inputs.push(ProtectedInput::inspect(
            "configuration input",
            InputRole::Auxiliary,
            path,
            &common.cwd,
        )?);
    }
    if let Some(crate::theme::ThemeInput::Document(ResolvedInput::File(path))) = &common.theme.theme
    {
        inputs.push(ProtectedInput::inspect(
            "theme document input",
            InputRole::Auxiliary,
            path,
            &common.cwd,
        )?);
    }
    #[cfg(feature = "layout-shoal")]
    if let Some(path) = common.render.preview_frame_in.as_deref() {
        inputs.push(ProtectedInput::inspect(
            "preview layout frame input",
            InputRole::Auxiliary,
            path,
            &common.cwd,
        )?);
    }
    #[cfg(feature = "svg")]
    if let Some(path) = common.css_file.as_deref() {
        inputs.push(ProtectedInput::inspect(
            "CSS input",
            InputRole::Auxiliary,
            path,
            &common.cwd,
        )?);
    }
    #[cfg(feature = "native-fonts")]
    for source in &common.render.fonts.sources {
        inputs.push(match source {
            crate::cli::FontSource::File(path) => {
                ProtectedInput::inspect("font input", InputRole::Auxiliary, path, &common.cwd)
                    .map_err(CliError::font_source_preflight)?
            }
            crate::cli::FontSource::Directory(path) => ProtectedInput::inspect_path(
                "font directory input",
                InputRole::Auxiliary,
                path,
                &common.cwd,
                true,
            )
            .map_err(CliError::font_source_preflight)?,
        });
    }
    if let Some(path) = puppeteer_config {
        inputs.push(ProtectedInput::inspect(
            "Puppeteer configuration file",
            InputRole::Auxiliary,
            path,
            &common.cwd,
        )?);
    }
    #[cfg(feature = "icons")]
    {
        for path in crate::render::resolve_local_icon_paths(&common.icons, &common.cwd)? {
            inputs.push(ProtectedInput::inspect(
                "local icon input",
                InputRole::Auxiliary,
                &path,
                &common.cwd,
            )?);
        }
    }
    Ok(inputs)
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
#[derive(Debug)]
struct ProtectedInput {
    directory: bool,
    role: &'static str,
    requested: PathBuf,
    absolute: PathBuf,
    lexical: PathBuf,
    canonical: PathBuf,
    identity: Arc<same_file::Handle>,
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
impl ProtectedInput {
    fn inspect(
        role: &'static str,
        input_role: InputRole,
        requested: &Path,
        cwd: &Path,
    ) -> Result<Self, CliError> {
        Self::inspect_path(role, input_role, requested, cwd, false)
    }

    fn inspect_path(
        role: &'static str,
        input_role: InputRole,
        requested: &Path,
        cwd: &Path,
        directory: bool,
    ) -> Result<Self, CliError> {
        let absolute = anchored_absolute(requested, cwd);
        let lexical = lexical_absolute(requested, cwd);
        let resource = format!("{role} {}", safe_path(requested));
        let metadata = match std::fs::metadata(&absolute) {
            Ok(metadata) => metadata,
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
                return Err(input_error(
                    input_role,
                    InputReadError::NotFound { resource },
                ));
            }
            Err(source) => {
                return Err(input_error(
                    input_role,
                    InputReadError::Io { resource, source },
                ));
            }
        };
        if directory && !metadata.is_dir() {
            return Err(CliError::InvalidInput(format!(
                "{resource} is not a directory"
            )));
        }
        if !directory && !metadata.is_file() {
            return Err(input_error(
                input_role,
                InputReadError::NotRegularFile { resource },
            ));
        }
        let canonical = std::fs::canonicalize(&absolute)
            .map_err(|source| CliError::file(FileOperation::Canonicalize, requested, source))?;
        let identity = Arc::new(
            checked_file_identity(&canonical, directory).map_err(|source| {
                CliError::file(FileOperation::InspectIdentity, requested, source)
            })?,
        );
        Ok(Self {
            directory,
            role,
            requested: requested.to_path_buf(),
            absolute,
            lexical,
            canonical,
            identity,
        })
    }

    #[cfg(feature = "rustdoc")]
    fn protect_acquired(
        role: &'static str,
        requested: &Path,
        expected_identity: &Arc<same_file::Handle>,
        cwd: &Path,
    ) -> Result<Self, CliError> {
        verify_rustdoc_identity(requested, expected_identity, role)?;
        let absolute = anchored_absolute(requested, cwd);
        let canonical = std::fs::canonicalize(&absolute)
            .map_err(|source| CliError::file(FileOperation::Canonicalize, requested, source))?;
        if canonical != requested {
            return Err(CliError::file(
                FileOperation::VerifyPublication,
                requested,
                std::io::Error::other("Rustdoc acquisition path changed after canonicalization"),
            ));
        }
        Ok(Self {
            directory: false,
            role,
            requested: requested.to_path_buf(),
            absolute,
            lexical: lexical_absolute(requested, cwd),
            canonical,
            identity: Arc::clone(expected_identity),
        })
    }
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
fn input_error(role: InputRole, error: InputReadError) -> CliError {
    match role {
        InputRole::Primary => CliError::primary_input(error),
        InputRole::Auxiliary => CliError::auxiliary_input(error),
    }
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
#[derive(Clone, Copy)]
enum MissingParent {
    Reject,
    #[cfg(feature = "markdown")]
    Allow,
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
#[derive(Debug)]
struct PublicationScope {
    matcher: PublicationMatcher,
    parent: DirectoryGuard,
    allow_protected_target: bool,
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
#[derive(Debug)]
enum PublicationMatcher {
    Exact {
        path: PathBuf,
        identity: Option<Arc<same_file::Handle>>,
    },
    #[cfg(feature = "markdown")]
    Numbered {
        directory: PathBuf,
        namespace: crate::markdown::NumberedOutputNamespace,
        existing: HashMap<OsString, Arc<same_file::Handle>>,
    },
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
impl PublicationMatcher {
    fn matches(&self, lexical: &Path) -> bool {
        match self {
            Self::Exact { path, .. } => lexical == path,
            #[cfg(feature = "markdown")]
            Self::Numbered { directory, .. } => {
                lexical.parent().is_some_and(|parent| parent == directory)
                    && lexical
                        .file_name()
                        .is_some_and(|file_name| self.contains_file_name(file_name))
            }
        }
    }

    #[cfg(feature = "markdown")]
    fn contains_file_name(&self, file_name: &OsStr) -> bool {
        match self {
            Self::Exact { path, .. } => path.file_name() == Some(file_name),
            #[cfg(feature = "markdown")]
            Self::Numbered { namespace, .. } => namespace.contains_file_name(file_name),
        }
    }

    fn target_identity(&self, _file_name: &OsStr) -> Option<Arc<same_file::Handle>> {
        match self {
            Self::Exact { identity, .. } => identity.as_ref().map(Arc::clone),
            #[cfg(feature = "markdown")]
            Self::Numbered { existing, .. } => existing.get(_file_name).map(Arc::clone),
        }
    }

    #[cfg(feature = "markdown")]
    fn directory(&self) -> &Path {
        match self {
            Self::Exact { path, .. } => path
                .parent()
                .expect("an approved exact output always has a parent"),
            Self::Numbered { directory, .. } => directory,
        }
    }
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
#[derive(Debug)]
struct ApprovedPublication {
    path: PathBuf,
    parent_identity: Arc<DirectoryIdentity>,
    target_identity: Option<Arc<same_file::Handle>>,
    allow_protected_target: bool,
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
#[derive(Debug)]
struct CanonicalDirectory {
    path: PathBuf,
    identity: Arc<DirectoryIdentity>,
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
#[derive(Debug)]
struct DirectoryGuard {
    expected: PathBuf,
    anchor_path: PathBuf,
    anchor_identity: Arc<DirectoryIdentity>,
    parent_identity: OnceLock<Arc<DirectoryIdentity>>,
    #[cfg(feature = "markdown")]
    existed_at_preflight: bool,
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
impl DirectoryGuard {
    fn existing(directory: CanonicalDirectory) -> Self {
        let CanonicalDirectory { path, identity } = directory;
        let parent_identity = OnceLock::new();
        parent_identity
            .set(Arc::clone(&identity))
            .expect("a new directory identity cell is empty");
        Self {
            expected: path.clone(),
            anchor_path: path,
            anchor_identity: identity,
            parent_identity,
            #[cfg(feature = "markdown")]
            existed_at_preflight: true,
        }
    }

    fn projected(expected: PathBuf, anchor: CanonicalDirectory) -> Self {
        Self {
            expected,
            anchor_path: anchor.path,
            anchor_identity: anchor.identity,
            parent_identity: OnceLock::new(),
            #[cfg(feature = "markdown")]
            existed_at_preflight: false,
        }
    }

    fn verify_anchor(&self) -> Result<(), CliError> {
        let current = DirectoryIdentity::open(&self.anchor_path).map_err(|source| {
            CliError::file(FileOperation::VerifyPublication, &self.anchor_path, source)
        })?;
        if !current.same_file(&self.anchor_identity) {
            return Err(publication_identity_changed(&self.anchor_path));
        }
        Ok(())
    }

    #[cfg(feature = "markdown")]
    fn is_consistent_with(&self, other: &Self) -> bool {
        if self.expected != other.expected
            || self.anchor_path != other.anchor_path
            || !self.anchor_identity.same_file(&other.anchor_identity)
        {
            return false;
        }
        match (self.parent_identity.get(), other.parent_identity.get()) {
            (Some(left), Some(right)) => left.same_file(right),
            (None, None) => true,
            (Some(_), None) | (None, Some(_)) => false,
        }
    }

    #[cfg(feature = "markdown")]
    fn same_filesystem(&self, other: &Self) -> bool {
        self.anchor_identity.same_filesystem(&other.anchor_identity)
    }

    fn seal(&self) -> Result<Arc<DirectoryIdentity>, CliError> {
        self.freeze_identity(self.current_identity()?)
    }

    #[cfg(feature = "markdown")]
    fn create_and_seal(&self) -> Result<Arc<DirectoryIdentity>, CliError> {
        if self.existed_at_preflight {
            return self.seal();
        }
        let created = create_projected_directory(self)?;
        self.seal_as(&created)
    }

    #[cfg(feature = "markdown")]
    fn seal_as(
        &self,
        expected: &Arc<DirectoryIdentity>,
    ) -> Result<Arc<DirectoryIdentity>, CliError> {
        let current = self.current_identity()?;
        if !current.same_file(expected) {
            return Err(publication_identity_changed(&self.expected));
        }
        self.freeze_identity(Arc::clone(expected))
    }

    fn current_identity(&self) -> Result<Arc<DirectoryIdentity>, CliError> {
        self.verify_anchor()?;
        let canonical = std::fs::canonicalize(&self.expected).map_err(|source| {
            CliError::file(FileOperation::VerifyPublication, &self.expected, source)
        })?;
        if canonical != self.expected {
            return Err(publication_identity_changed(&self.expected));
        }
        let metadata = std::fs::metadata(&self.expected).map_err(|source| {
            CliError::file(FileOperation::VerifyPublication, &self.expected, source)
        })?;
        if !metadata.is_dir() {
            return Err(CliError::file(
                FileOperation::VerifyPublication,
                &self.expected,
                std::io::Error::other(
                    "output directory became a non-directory after local preflight",
                ),
            ));
        }
        let current = Arc::new(DirectoryIdentity::open(&self.expected).map_err(|source| {
            CliError::file(FileOperation::VerifyPublication, &self.expected, source)
        })?);
        Ok(current)
    }

    fn freeze_identity(
        &self,
        current: Arc<DirectoryIdentity>,
    ) -> Result<Arc<DirectoryIdentity>, CliError> {
        if let Some(expected) = self.parent_identity.get() {
            if !current.same_file(expected) {
                return Err(publication_identity_changed(&self.expected));
            }
            return Ok(Arc::clone(expected));
        }
        if self.parent_identity.set(Arc::clone(&current)).is_ok() {
            return Ok(current);
        }
        let expected = self
            .parent_identity
            .get()
            .expect("a competing directory seal initialized the identity");
        if !current.same_file(expected) {
            return Err(publication_identity_changed(&self.expected));
        }
        Ok(Arc::clone(expected))
    }
}

#[cfg(feature = "markdown")]
fn create_projected_directory(guard: &DirectoryGuard) -> Result<Arc<DirectoryIdentity>, CliError> {
    let components = projected_directory_components(guard)?;
    merman_fs_tx::identity::create_projected_directory(
        &guard.anchor_path,
        &guard.anchor_identity,
        &guard.expected,
        &components,
    )
    .map_err(|error| match error {
        ProjectedDirectoryError::Io { path, source } => {
            CliError::file(FileOperation::CreateDirectory, path, source)
        }
        ProjectedDirectoryError::IdentityChanged { path } => publication_identity_changed(&path),
        ProjectedDirectoryError::UnsupportedTarget { path } => CliError::InvalidOutput(format!(
            "creating missing output directory {} is not supported on this target",
            safe_path(&path)
        )),
        ProjectedDirectoryError::EmptyComponents { .. } => invalid_projected_directory(guard),
    })
}

#[cfg(feature = "markdown")]
fn projected_directory_components(guard: &DirectoryGuard) -> Result<Vec<OsString>, CliError> {
    let relative = guard
        .expected
        .strip_prefix(&guard.anchor_path)
        .map_err(|_| invalid_projected_directory(guard))?;
    let components = relative
        .components()
        .map(|component| match component {
            Component::Normal(name) => Ok(name.to_os_string()),
            Component::Prefix(_)
            | Component::RootDir
            | Component::CurDir
            | Component::ParentDir => Err(invalid_projected_directory(guard)),
        })
        .collect::<Result<Vec<_>, _>>()?;
    if components.is_empty() {
        return Err(invalid_projected_directory(guard));
    }
    Ok(components)
}

#[cfg(feature = "markdown")]
fn invalid_projected_directory(guard: &DirectoryGuard) -> CliError {
    CliError::InvalidOutput(format!(
        "output directory {} is not a strict descendant of approved anchor {}",
        safe_path(&guard.expected),
        safe_path(&guard.anchor_path)
    ))
}

#[cfg(feature = "markdown")]
fn require_transaction_descendant(
    root: &DirectoryGuard,
    candidate: &DirectoryGuard,
    requested: &Path,
) -> Result<(), CliError> {
    if candidate.expected.strip_prefix(&root.expected).is_err() {
        return Err(CliError::InvalidOutput(format!(
            "Markdown output {} lies outside transaction root {}; split-root publication is unsupported",
            safe_path(requested),
            safe_path(&root.expected)
        )));
    }
    if !candidate.same_filesystem(root) {
        return Err(CliError::InvalidOutput(format!(
            "Markdown output {} crosses a nested filesystem beneath transaction root {}; split-root publication is unsupported",
            safe_path(requested),
            safe_path(&root.expected)
        )));
    }
    Ok(())
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
fn publication_identity_changed(path: &Path) -> CliError {
    CliError::file(
        FileOperation::VerifyPublication,
        path,
        std::io::Error::other("directory identity changed after local preflight"),
    )
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
struct FileTarget {
    requested: PathBuf,
    canonical: PathBuf,
    identity: Option<Arc<same_file::Handle>>,
    parent: DirectoryGuard,
}

#[cfg(feature = "layout-shoal")]
fn approve_render_sidecar(
    target: FileTarget,
    label: &str,
    publications: &mut PublicationGuards,
) -> Result<(), CliError> {
    let path = &target.requested;
    if let Some(identity) = &target.identity {
        for (name, stream) in [
            ("stdin", same_file::Handle::stdin()),
            ("stdout", same_file::Handle::stdout()),
            ("stderr", same_file::Handle::stderr()),
        ] {
            if stream.is_ok_and(|stream| stream == **identity) {
                return Err(CliError::InvalidOutput(format!(
                    "{label} {} aliases {name}; choose a separate file",
                    safe_path(path),
                )));
            }
        }
    }
    for scope in &publications.scopes {
        let aliases = match &scope.matcher {
            PublicationMatcher::Exact { path, identity } => {
                target.canonical
                    == scope
                        .parent
                        .expected
                        .join(path.file_name().expect("file target"))
                    || (target.parent.expected == scope.parent.expected
                        && target
                            .canonical
                            .file_name()
                            .zip(path.file_name())
                            .is_some_and(|(left, right)| {
                                // Reject case-only output names conservatively on every host.
                                // New files do not yet have identities to expose this alias.
                                left.to_string_lossy().to_lowercase()
                                    == right.to_string_lossy().to_lowercase()
                            }))
                    || identities_match(target.identity.as_ref(), identity.as_ref())
            }
            #[cfg(feature = "markdown")]
            PublicationMatcher::Numbered { existing, .. } => existing
                .values()
                .any(|identity| identities_match(target.identity.as_ref(), Some(identity))),
        };
        if aliases {
            return Err(CliError::InvalidOutput(format!(
                "{label} {} aliases an image or document output; choose a separate file",
                safe_path(path),
            )));
        }
    }
    publications.approve_exact(target)
}

#[cfg(feature = "layout-shoal")]
fn identities_match(
    left: Option<&Arc<same_file::Handle>>,
    right: Option<&Arc<same_file::Handle>>,
) -> bool {
    left.zip(right)
        .is_some_and(|(left, right)| **left == **right)
}

#[cfg(feature = "markdown")]
struct NumberedTargetGuard {
    parent: DirectoryGuard,
    existing: HashMap<OsString, Arc<same_file::Handle>>,
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
fn preflight_file_target(
    requested: &Path,
    cwd: &Path,
    inputs: &[ProtectedInput],
    missing_parent: MissingParent,
) -> Result<FileTarget, CliError> {
    let absolute = anchored_absolute(requested, cwd);
    let lexical = lexical_absolute(requested, cwd);
    for input in inputs {
        if lexical == input.lexical || (input.directory && lexical.starts_with(&input.lexical)) {
            return Err(alias_error(requested, input, "output target"));
        }
    }

    let target = inspect_file_target(requested, &absolute, missing_parent)?;
    for input in inputs {
        if target.canonical == input.canonical
            || (input.directory && target.canonical.starts_with(&input.canonical))
            || target
                .identity
                .as_ref()
                .is_some_and(|identity| **identity == *input.identity)
        {
            return Err(alias_error(requested, input, "output target"));
        }
    }
    #[cfg(feature = "native-fonts")]
    if let Some(directory) = inputs.iter().find(|input| input.directory)
        && let Some(identity) = &target.identity
        && has_multiple_hard_links(&target.canonical, identity)?
    {
        return Err(CliError::InvalidOutput(format!(
            "output target {} has multiple hard links while font directory input {} is protected; choose a new or singly linked output file",
            safe_path(requested),
            safe_path(&directory.requested)
        )));
    }
    Ok(target)
}

#[cfg(all(feature = "native-fonts", unix))]
fn has_multiple_hard_links(path: &Path, _identity: &same_file::Handle) -> Result<bool, CliError> {
    use std::os::unix::fs::MetadataExt;

    std::fs::metadata(path)
        .map(|metadata| metadata.nlink() > 1)
        .map_err(|source| CliError::file(FileOperation::InspectIdentity, path, source))
}

#[cfg(all(feature = "native-fonts", windows))]
fn has_multiple_hard_links(path: &Path, identity: &same_file::Handle) -> Result<bool, CliError> {
    use std::os::windows::io::AsRawHandle;

    // Keep this query available without the optional Markdown Windows dependency.
    #[repr(C)]
    #[derive(Default)]
    struct FileStandardInfo {
        allocation_size: i64,
        end_of_file: i64,
        number_of_links: u32,
        delete_pending: u8,
        directory: u8,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandleEx(
            file: *mut std::ffi::c_void,
            information_class: i32,
            information: *mut std::ffi::c_void,
            size: u32,
        ) -> i32;
    }
    let mut information = FileStandardInfo::default();
    // SAFETY: the protected handle stays open; FILE_STANDARD_INFO has its documented
    // C layout, and the API receives a writable buffer of the matching size.
    let success = unsafe {
        GetFileInformationByHandleEx(
            identity.as_raw_handle(),
            1, // FileStandardInfo
            std::ptr::from_mut(&mut information).cast(),
            std::mem::size_of::<FileStandardInfo>() as u32,
        )
    };
    if success == 0 {
        return Err(CliError::file(
            FileOperation::InspectIdentity,
            path,
            std::io::Error::last_os_error(),
        ));
    }
    Ok(information.number_of_links > 1)
}

#[cfg(all(feature = "native-fonts", not(any(unix, windows))))]
fn has_multiple_hard_links(_path: &Path, _identity: &same_file::Handle) -> Result<bool, CliError> {
    // Without a portable link-count query, existing targets cannot be proven safe.
    Ok(true)
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
fn inspect_file_target(
    requested: &Path,
    absolute: &Path,
    missing_parent: MissingParent,
) -> Result<FileTarget, CliError> {
    let file_name = absolute.file_name().ok_or_else(|| {
        CliError::InvalidOutput(format!(
            "output target {} must name a file",
            safe_path(requested)
        ))
    })?;
    let parent_path = absolute.parent().ok_or_else(|| {
        CliError::InvalidOutput(format!(
            "output target {} has no parent directory",
            safe_path(requested)
        ))
    })?;
    let parent = prospective_directory(parent_path, requested, missing_parent)?;

    match std::fs::symlink_metadata(absolute) {
        Ok(metadata) => {
            if merman_fs_tx::is_link(&metadata) {
                return Err(CliError::InvalidOutput(format!(
                    "output target {} is a symlink; choose a new regular file path",
                    safe_path(requested)
                )));
            }
            if !metadata.is_file() {
                return Err(CliError::InvalidOutput(format!(
                    "output target {} is not a regular file",
                    safe_path(requested)
                )));
            }
            let canonical = std::fs::canonicalize(absolute)
                .map_err(|source| CliError::file(FileOperation::Canonicalize, requested, source))?;
            let identity =
                Arc::new(checked_file_identity(&canonical, false).map_err(|source| {
                    CliError::file(FileOperation::InspectIdentity, requested, source)
                })?);
            Ok(FileTarget {
                requested: requested.to_path_buf(),
                canonical,
                identity: Some(identity),
                parent,
            })
        }
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(FileTarget {
            requested: requested.to_path_buf(),
            canonical: parent.expected.join(file_name),
            identity: None,
            parent,
        }),
        Err(source) => Err(CliError::file(FileOperation::Inspect, requested, source)),
    }
}

#[cfg(feature = "markdown")]
fn preflight_numbered_namespace(
    namespace: &crate::markdown::NumberedOutputNamespace,
    cwd: &Path,
    inputs: &[ProtectedInput],
    missing_parent: MissingParent,
    control: &merman::OperationControl,
) -> Result<NumberedTargetGuard, CliError> {
    crate::operation::checkpoint(control, merman::OperationPhase::Admission)?;
    let directory = if namespace.directory().as_os_str().is_empty() {
        cwd.to_path_buf()
    } else {
        anchored_absolute(namespace.directory(), cwd)
    };
    let lexical_directory = lexical_absolute(namespace.directory(), cwd);
    let parent = prospective_directory(&directory, namespace.directory(), missing_parent)?;
    let canonical_directory = &parent.expected;

    for (input_index, input) in inputs.iter().enumerate() {
        if input_index % NUMBERED_PREFLIGHT_CHECKPOINT_INTERVAL == 0 {
            crate::operation::checkpoint(control, merman::OperationPhase::Admission)?;
        }
        if input.directory
            && (lexical_directory.starts_with(&input.lexical)
                || canonical_directory.starts_with(&input.canonical))
        {
            return Err(alias_error(
                namespace.directory(),
                input,
                "reserved Markdown output",
            ));
        }
        let lexical_match = input
            .lexical
            .parent()
            .is_some_and(|parent| parent == lexical_directory)
            && input
                .lexical
                .file_name()
                .is_some_and(|name| namespace.contains_file_name(name));
        let canonical_match = input
            .canonical
            .parent()
            .is_some_and(|candidate_parent| candidate_parent == canonical_directory)
            && input
                .canonical
                .file_name()
                .is_some_and(|name| namespace.contains_file_name(name));
        if lexical_match || canonical_match {
            return Err(alias_error(
                &input.requested,
                input,
                "reserved Markdown output",
            ));
        }
    }

    if !parent.existed_at_preflight {
        return Ok(NumberedTargetGuard {
            parent,
            existing: HashMap::new(),
        });
    }
    let mut existing = HashMap::new();
    let entries = std::fs::read_dir(&directory)
        .map_err(|source| CliError::file(FileOperation::ReadDirectory, &directory, source))?;
    for (entry_index, entry) in entries.enumerate() {
        if entry_index % NUMBERED_PREFLIGHT_CHECKPOINT_INTERVAL == 0 {
            crate::operation::checkpoint(control, merman::OperationPhase::Admission)?;
        }
        let entry = entry
            .map_err(|source| CliError::file(FileOperation::ReadDirectory, &directory, source))?;
        let Some(index) = numbered_index_hint(&entry.file_name()) else {
            continue;
        };
        let candidate = namespace.path(index);
        let candidate_absolute = anchored_absolute(&candidate, cwd);
        match std::fs::symlink_metadata(&candidate_absolute) {
            Ok(candidate_metadata) => {
                if candidate.file_name() != Some(entry.file_name().as_ref()) {
                    let entry_is_link = match merman_fs_tx::is_dir_entry_link(&entry) {
                        Ok(is_link) => is_link,
                        Err(source) if source.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(source) => {
                            return Err(CliError::file(
                                FileOperation::Inspect,
                                entry.path(),
                                source,
                            ));
                        }
                    };
                    if entry_is_link {
                        if merman_fs_tx::is_link(&candidate_metadata) {
                            // On case-insensitive or normalizing filesystems, a differently cased
                            // symlink can still resolve through `candidate`. Let
                            // `preflight_file_target` reject `candidate` cleanly without following
                            // any symlink via `same_file`.
                            preflight_file_target(&candidate, cwd, inputs, MissingParent::Reject)?;
                        }
                        continue;
                    }
                    let entry_type = match entry.file_type() {
                        Ok(file_type) => file_type,
                        Err(source) if source.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(source) => {
                            return Err(CliError::file(
                                FileOperation::Inspect,
                                entry.path(),
                                source,
                            ));
                        }
                    };
                    if !candidate_metadata.is_file() {
                        preflight_file_target(&candidate, cwd, inputs, MissingParent::Reject)?;
                        continue;
                    }
                    // A regular output cannot alias an unrelated directory or special file.
                    if !entry_type.is_file() {
                        continue;
                    }
                    match checked_file_identity(&candidate_absolute, false).and_then(|candidate| {
                        checked_file_identity(&entry.path(), false).map(|entry| candidate == entry)
                    }) {
                        Ok(true) => {
                            return Err(CliError::InvalidOutput(format!(
                                "reserved Markdown output {} aliases existing filesystem entry {}; refusing to overwrite it",
                                safe_path(&candidate),
                                safe_path(entry.path())
                            )));
                        }
                        Ok(false) => continue,
                        Err(source) if source.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(source) => {
                            return Err(CliError::file(
                                FileOperation::InspectIdentity,
                                &candidate,
                                source,
                            ));
                        }
                    }
                }
                let target = preflight_file_target(&candidate, cwd, inputs, MissingParent::Reject)?;
                let Some(identity) = target.identity else {
                    // The entry vanished concurrently between `read_dir`/`symlink_metadata` and
                    // `preflight_file_target`; treat it as absent instead of panicking.
                    continue;
                };
                let file_name = entry.file_name();
                if existing.insert(file_name.clone(), identity).is_some() {
                    return Err(CliError::InvalidOutput(format!(
                        "reserved Markdown output directory returned duplicate entry {}",
                        safe_path(directory.join(file_name))
                    )));
                }
            }
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(CliError::file(FileOperation::Inspect, &candidate, source));
            }
        }
    }
    crate::operation::checkpoint(control, merman::OperationPhase::Admission)?;
    Ok(NumberedTargetGuard { parent, existing })
}

#[cfg(feature = "markdown")]
fn numbered_index_hint(file_name: &OsStr) -> Option<usize> {
    let file_name = file_name.to_str()?;
    let (stem, _) = file_name.rsplit_once('.')?;
    let (_, index) = stem.rsplit_once('-')?;
    if index.is_empty()
        || index.starts_with('0')
        || !index.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    index.parse().ok()
}

#[cfg(feature = "fixes")]
fn reject_alias(
    output: &ProtectedInput,
    protected: &ProtectedInput,
    output_role: &str,
) -> Result<(), CliError> {
    if output.lexical == protected.lexical
        || output.canonical == protected.canonical
        || *output.identity == *protected.identity
    {
        return Err(alias_error(&output.requested, protected, output_role));
    }
    Ok(())
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
fn alias_error(target: &Path, input: &ProtectedInput, target_role: &str) -> CliError {
    CliError::InvalidOutput(format!(
        "{target_role} {} aliases protected {} {}",
        safe_path(target),
        input.role,
        safe_path(&input.requested)
    ))
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
fn prospective_directory(
    absolute: &Path,
    requested: &Path,
    missing_parent: MissingParent,
) -> Result<DirectoryGuard, CliError> {
    match std::fs::symlink_metadata(absolute) {
        Ok(metadata) => {
            let followed = if merman_fs_tx::is_link(&metadata) {
                std::fs::metadata(absolute)
                    .map_err(|source| CliError::file(FileOperation::Inspect, requested, source))?
            } else {
                metadata
            };
            if !followed.is_dir() {
                return Err(CliError::InvalidOutput(format!(
                    "cannot write output {} because {} is not a directory",
                    safe_path(requested),
                    safe_path(absolute)
                )));
            }
            let directory = open_canonical_directory(absolute, requested)?;
            Ok(DirectoryGuard::existing(directory))
        }
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            if matches!(missing_parent, MissingParent::Reject) {
                return Err(CliError::InvalidOutput(format!(
                    "Output directory {} for target {} does not exist",
                    safe_path(absolute),
                    safe_path(requested),
                )));
            }
            let (projected, anchor) = project_from_existing_ancestor(absolute, requested)?;
            Ok(DirectoryGuard::projected(projected, anchor))
        }
        Err(source) => Err(CliError::file(FileOperation::Inspect, requested, source)),
    }
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
fn project_from_existing_ancestor(
    path: &Path,
    requested: &Path,
) -> Result<(PathBuf, CanonicalDirectory), CliError> {
    let mut cursor = path;
    let mut missing = Vec::<OsString>::new();
    loop {
        match std::fs::metadata(cursor) {
            Ok(metadata) => {
                if !metadata.is_dir() {
                    return Err(CliError::InvalidOutput(format!(
                        "output ancestor {} is not a directory",
                        safe_path(cursor)
                    )));
                }
                let anchor = open_canonical_directory(cursor, requested)?;
                let mut projected = anchor.path.clone();
                for component in missing.iter().rev() {
                    projected.push(component);
                }
                return Ok((projected, anchor));
            }
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
                let name = cursor.file_name().ok_or_else(|| {
                    CliError::InvalidOutput(format!(
                        "Output directory {} has no existing ancestor",
                        safe_path(requested)
                    ))
                })?;
                missing.push(name.to_os_string());
                cursor = cursor.parent().ok_or_else(|| {
                    CliError::InvalidOutput(format!(
                        "Output directory {} has no existing ancestor",
                        safe_path(requested)
                    ))
                })?;
            }
            Err(source) => {
                return Err(CliError::file(FileOperation::Inspect, cursor, source));
            }
        }
    }
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
fn open_canonical_directory(path: &Path, requested: &Path) -> Result<CanonicalDirectory, CliError> {
    open_canonical_directory_with(path, requested, |_| {})
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
fn open_canonical_directory_with(
    path: &Path,
    requested: &Path,
    after_open: impl FnOnce(&Path),
) -> Result<CanonicalDirectory, CliError> {
    let identity =
        Arc::new(DirectoryIdentity::open(path).map_err(|source| {
            CliError::file(FileOperation::VerifyPublication, requested, source)
        })?);
    after_open(path);
    let canonical = std::fs::canonicalize(path)
        .map_err(|source| CliError::file(FileOperation::Canonicalize, requested, source))?;
    let canonical_identity = DirectoryIdentity::open(&canonical)
        .map_err(|source| CliError::file(FileOperation::VerifyPublication, requested, source))?;
    if !identity.same_file(&canonical_identity) {
        return Err(publication_identity_changed(path));
    }
    Ok(CanonicalDirectory {
        path: canonical,
        identity,
    })
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
pub(crate) trait PublicationBackend {
    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    fn publish_file_verified(
        &mut self,
        path: &Path,
        bytes: &[u8],
        publications: &PublicationGuards,
        verify: &mut dyn FnMut(&Path) -> Result<(), CliError>,
    ) -> Result<(), CliError>;

    #[cfg(any(feature = "svg", feature = "ascii"))]
    fn publish_file_controlled(
        &mut self,
        path: &Path,
        bytes: &[u8],
        publications: &PublicationGuards,
        control: &merman::OperationControl,
    ) -> Result<(), CliError> {
        let mut verify =
            |_: &Path| crate::operation::checkpoint(control, merman::OperationPhase::Emit);
        self.publish_file_verified(path, bytes, publications, &mut verify)
    }

    #[cfg(feature = "layout-shoal")]
    fn publish_preview_frame(
        &mut self,
        path: &Path,
        bytes: &[u8],
        publications: &PublicationGuards,
        control: &merman::OperationControl,
    ) -> Result<(), CliError> {
        self.publish_file_controlled(path, bytes, publications, control)
    }

    #[cfg(feature = "markdown")]
    fn acquire_transaction(
        &mut self,
        publications: &mut PublicationGuards,
    ) -> Result<AcquiredTransaction, CliError>;

    #[cfg(feature = "markdown")]
    fn begin_transaction(
        &mut self,
        acquired: AcquiredTransaction,
        plan: merman_fs_tx::engine::TransactionPlan,
        control: &merman::OperationControl,
    ) -> Result<merman_fs_tx::engine::StagingTransaction, CliError> {
        let (_, locked) = acquired.into_parts();
        locked
            .begin_with_checkpoint(plan, || {
                crate::operation::checkpoint(control, merman::OperationPhase::Emit)
            })
            .map_err(transaction_preparation_error)
    }

    #[cfg(feature = "markdown")]
    fn ready_transaction(
        &mut self,
        staging: merman_fs_tx::engine::StagingTransaction,
        control: &merman::OperationControl,
    ) -> Result<merman_fs_tx::engine::ReadyTransaction, CliError> {
        staging
            .ready_with_checkpoint(|| {
                crate::operation::checkpoint(control, merman::OperationPhase::Emit)
            })
            .map_err(transaction_preparation_error)
    }

    #[cfg(feature = "markdown")]
    fn commit_transaction(
        &mut self,
        ready: merman_fs_tx::engine::ReadyTransaction,
    ) -> Result<(), CliError> {
        ready.commit().map_err(Into::into)
    }

    #[cfg(feature = "rustdoc")]
    fn commit_transaction_verified(
        &mut self,
        ready: merman_fs_tx::engine::ReadyTransaction,
        verify: &mut dyn FnMut() -> Result<(), CliError>,
    ) -> Result<(), CliError> {
        ready
            .commit_with_verification(verify)
            .map_err(|error| match error {
                merman_fs_tx::engine::CommitError::Transaction(error) => CliError::from(error),
                merman_fs_tx::engine::CommitError::Verification(error) => error,
            })
    }

    #[cfg(feature = "markdown")]
    fn abort_transaction(
        &mut self,
        staging: merman_fs_tx::engine::StagingTransaction,
    ) -> Result<(), CliError> {
        staging.abort()?;
        Ok(())
    }
}

#[cfg(feature = "markdown")]
fn transaction_preparation_error(
    error: merman_fs_tx::engine::PreparationError<CliError>,
) -> CliError {
    match error {
        merman_fs_tx::engine::PreparationError::Transaction(error) => CliError::from(error),
        merman_fs_tx::engine::PreparationError::Control(error) => error,
    }
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
pub(crate) struct SystemPublicationBackend;

#[cfg(feature = "markdown")]
pub(crate) struct AcquiredTransaction {
    root: PathBuf,
    locked: merman_fs_tx::engine::LockedRecoveredRoot,
}

#[cfg(feature = "markdown")]
impl AcquiredTransaction {
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn approve_stale_artifact(
        &self,
        publications: &PublicationGuards,
        target: &merman_fs_tx::engine::RelativeTarget,
    ) -> Result<ApprovedTransactionTarget, CliError> {
        publications.verify()?;
        let approved = self.stale_artifact_from_preflight(publications, target)?;
        publications.verify()?;
        Ok(approved)
    }

    fn stale_artifact_from_preflight(
        &self,
        publications: &PublicationGuards,
        target: &merman_fs_tx::engine::RelativeTarget,
    ) -> Result<ApprovedTransactionTarget, CliError> {
        let root_guard = publications.transaction_root.as_ref().ok_or_else(|| {
            CliError::InvalidOutput(
                "managed cleanup has no transaction root approved by local preflight".to_string(),
            )
        })?;
        if root_guard.expected != self.root {
            return Err(publication_identity_changed(&self.root));
        }
        root_guard.verify_anchor()?;

        let requested = target.to_path(&self.root)?;
        if requested.parent() != Some(self.root.as_path()) {
            return Err(CliError::InvalidOutput(format!(
                "generation-owned stale artifact {} is not a direct child of transaction root {}",
                safe_path(&requested),
                safe_path(&self.root)
            )));
        }

        let inspected = inspect_file_target(&requested, &requested, MissingParent::Reject)?;
        if inspected.parent.expected != self.root {
            return Err(publication_identity_changed(&requested));
        }
        let root_identity = root_guard.seal()?;
        inspected.parent.seal_as(&root_identity)?;

        let lexical = lexical_absolute(&requested, publications.working_directory()?);
        for input in &publications.protected {
            let aliases_input = lexical == input.lexical
                || inspected.canonical == input.canonical
                || inspected
                    .identity
                    .as_ref()
                    .is_some_and(|identity| **identity == *input.identity);
            if aliases_input {
                return Err(CliError::InvalidOutput(format!(
                    "generation-owned stale artifact {} aliases protected {} {}",
                    safe_path(&requested),
                    input.role,
                    safe_path(&input.requested)
                )));
            }
        }
        let file_name = requested.file_name().ok_or_else(|| {
            CliError::InvalidOutput(format!(
                "generation-owned stale artifact {} must name a file",
                safe_path(&requested)
            ))
        })?;
        let path = self.root.join(file_name);
        if let Some(restored) = publications.recovered_generations.get(&path)
            && !restored
                .generation
                .matches_identity(inspected.identity.as_deref())
        {
            return Err(publication_target_changed(&path));
        }
        Ok(ApprovedTransactionTarget {
            path,
            generation: merman_fs_tx::engine::TargetGeneration::from_preflight_identity(
                inspected.identity,
            ),
        })
    }

    pub(crate) fn into_parts(self) -> (PathBuf, merman_fs_tx::engine::LockedRecoveredRoot) {
        (self.root, self.locked)
    }
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
impl PublicationBackend for SystemPublicationBackend {
    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    fn publish_file_verified(
        &mut self,
        path: &Path,
        bytes: &[u8],
        publications: &PublicationGuards,
        verify: &mut dyn FnMut(&Path) -> Result<(), CliError>,
    ) -> Result<(), CliError> {
        publish_atomic_file_verified(path, bytes, publications, verify)
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    fn publish_file_controlled(
        &mut self,
        path: &Path,
        bytes: &[u8],
        publications: &PublicationGuards,
        control: &merman::OperationControl,
    ) -> Result<(), CliError> {
        publish_atomic_file_controlled(
            path,
            bytes,
            publications,
            control,
            &SystemAtomicBackend::Normal,
        )
    }

    #[cfg(feature = "layout-shoal")]
    fn publish_preview_frame(
        &mut self,
        path: &Path,
        bytes: &[u8],
        publications: &PublicationGuards,
        control: &merman::OperationControl,
    ) -> Result<(), CliError> {
        publish_atomic_file_controlled(
            path,
            bytes,
            publications,
            control,
            &SystemAtomicBackend::PrivateMode,
        )
    }

    #[cfg(feature = "markdown")]
    fn acquire_transaction(
        &mut self,
        publications: &mut PublicationGuards,
    ) -> Result<AcquiredTransaction, CliError> {
        let approved = publications.prepare_transaction_root()?;
        let root = approved.path().to_path_buf();
        let locked =
            merman_fs_tx::engine::LockedRecoveredRoot::acquire_approved(approved, publications)?;
        Ok(AcquiredTransaction { root, locked })
    }
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
pub(crate) fn publish_atomic_file_verified(
    path: &Path,
    bytes: &[u8],
    publications: &PublicationGuards,
    verify: impl FnMut(&Path) -> Result<(), CliError>,
) -> Result<(), CliError> {
    publish_with_backend_and_callbacks(
        path,
        bytes,
        publications,
        &SystemAtomicBackend::Normal,
        verify,
        || Ok(()),
    )
}

#[cfg(any(feature = "svg", feature = "ascii"))]
fn publish_atomic_file_controlled(
    path: &Path,
    bytes: &[u8],
    publications: &PublicationGuards,
    control: &merman::OperationControl,
    backend: &SystemAtomicBackend,
) -> Result<(), CliError> {
    publish_with_backend_and_callbacks(
        path,
        bytes,
        publications,
        backend,
        |_| crate::operation::checkpoint(control, merman::OperationPhase::Emit),
        || crate::operation::checkpoint(control, merman::OperationPhase::Emit),
    )
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
#[cfg(test)]
fn publish_with_backend_and_verifier<B: AtomicBackend>(
    path: &Path,
    bytes: &[u8],
    publications: &PublicationGuards,
    backend: &B,
    verify: impl FnMut(&Path) -> Result<(), CliError>,
) -> Result<(), CliError> {
    publish_with_backend_and_callbacks(path, bytes, publications, backend, verify, || Ok(()))
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
fn publish_with_backend_and_callbacks<B: AtomicBackend>(
    path: &Path,
    bytes: &[u8],
    publications: &PublicationGuards,
    backend: &B,
    mut verify: impl FnMut(&Path) -> Result<(), CliError>,
    mut progress: impl FnMut() -> Result<(), CliError>,
) -> Result<(), CliError> {
    let approved = publications.publication_for(path)?;
    verify_publication_target(&approved, &publications.protected)?;

    let mut stage = backend
        .open(&approved.path)
        .map_err(|source| CliError::file(FileOperation::OpenAtomicStaging, path, source))?;
    backend
        .verify_parent(&stage, &approved.path, &approved.parent_identity)
        .map_err(|source| CliError::file(FileOperation::VerifyPublication, path, source))?;
    for chunk in bytes.chunks(IO_CHUNK_BYTES) {
        progress()?;
        stage
            .write_all(chunk)
            .map_err(|source| CliError::file(FileOperation::WriteAtomicStaging, path, source))?;
    }
    progress()?;
    verify_commit_preconditions(path, &approved, publications, backend, &stage, &mut verify)?;
    backend
        .commit(stage)
        .map_err(|source| CliError::file(FileOperation::CommitAtomicReplacement, path, source))
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
fn verify_commit_preconditions<B: AtomicBackend>(
    requested_path: &Path,
    approved: &ApprovedPublication,
    publications: &PublicationGuards,
    backend: &B,
    stage: &B::Stage,
    verify: &mut impl FnMut(&Path) -> Result<(), CliError>,
) -> Result<(), CliError> {
    verify(&approved.path)?;
    publications.verify()?;
    verify_publication_target(approved, &publications.protected)?;
    backend
        .verify_parent(stage, &approved.path, &approved.parent_identity)
        .map_err(|source| CliError::file(FileOperation::VerifyPublication, requested_path, source))
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
fn verify_publication_target(
    approved: &ApprovedPublication,
    protected: &[GuardedInput],
) -> Result<(), CliError> {
    match std::fs::symlink_metadata(&approved.path) {
        Ok(metadata) if merman_fs_tx::is_link(&metadata) => Err(CliError::file(
            FileOperation::VerifyPublication,
            &approved.path,
            std::io::Error::other("output target became a symlink after local preflight"),
        )),
        Ok(metadata) if !metadata.is_file() => Err(CliError::file(
            FileOperation::VerifyPublication,
            &approved.path,
            std::io::Error::other("output target became a non-regular file after local preflight"),
        )),
        Ok(_) => {
            let current = checked_file_identity(&approved.path, false).map_err(|source| {
                CliError::file(FileOperation::VerifyPublication, &approved.path, source)
            })?;
            for input in protected {
                let is_authorized_fix_target = approved.allow_protected_target
                    && approved
                        .target_identity
                        .as_deref()
                        .is_some_and(|expected| current == *expected);
                if current == *input.identity && !is_authorized_fix_target {
                    return Err(CliError::file(
                        FileOperation::VerifyPublication,
                        &approved.path,
                        std::io::Error::other(format!(
                            "output became an alias of protected {} {} after preflight",
                            input.role,
                            safe_path(&input.requested)
                        )),
                    ));
                }
            }
            match approved.target_identity.as_deref() {
                Some(expected) if current == *expected => Ok(()),
                Some(_) => Err(publication_target_changed(&approved.path)),
                None => Err(publication_target_changed(&approved.path)),
            }
        }
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            if approved.target_identity.is_some() {
                Err(publication_target_changed(&approved.path))
            } else {
                Ok(())
            }
        }
        Err(source) => Err(CliError::file(
            FileOperation::VerifyPublication,
            &approved.path,
            source,
        )),
    }
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
fn publication_target_changed(path: &Path) -> CliError {
    CliError::file(
        FileOperation::VerifyPublication,
        path,
        std::io::Error::other("output target identity changed after local preflight"),
    )
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
fn checked_file_identity(path: &Path, directory: bool) -> std::io::Result<same_file::Handle> {
    #[cfg(unix)]
    {
        let file = merman_fs_tx::identity::open_file_nonblocking(path)?;
        let metadata = file.metadata()?;
        let expected_type = if directory {
            metadata.is_dir()
        } else {
            metadata.is_file()
        };
        if !expected_type {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                if directory {
                    "expected a directory"
                } else {
                    "expected a regular file"
                },
            ));
        }
        same_file::Handle::from_file(file)
    }
    #[cfg(not(unix))]
    {
        let _ = directory;
        same_file::Handle::from_path(path)
    }
}

#[cfg(all(test, any(feature = "fixes", feature = "svg", feature = "ascii")))]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn regular_file_identity_rejects_fifo_without_waiting_for_a_writer() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("input");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        let error = checked_file_identity(&path, false).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains("regular file"));
    }

    #[test]
    fn lexical_normalization_collapses_dot_components() {
        let path = lexical_absolute(Path::new("./nested/../diagram.svg"), Path::new("/work"));
        assert_eq!(path, Path::new("/work/diagram.svg"));
    }

    #[test]
    fn non_directory_output_parent_names_the_blocking_path_and_target() {
        let directory = tempfile::tempdir().unwrap();
        let parent = directory.path().join("file");
        std::fs::write(&parent, b"existing file").unwrap();
        let target = Path::new("file").join("out.svg");

        let Err(CliError::InvalidOutput(message)) =
            preflight_file_target(&target, directory.path(), &[], MissingParent::Reject)
        else {
            panic!("expected the regular file to be rejected as an output directory");
        };
        assert!(message.contains(&safe_path(target)), "{message}");
        assert!(
            message.contains(&format!("{} is not a directory", safe_path(parent))),
            "{message}"
        );
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn numbered_namespace_ignores_unrelated_indexed_file_names() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("out.svg");
        let expected = directory.path().join("out-1.svg");
        std::fs::write(&expected, b"old numbered output").unwrap();
        std::fs::write(directory.path().join("other-1.txt"), b"unrelated").unwrap();
        let namespace = crate::markdown::NumberedOutputNamespace::new(
            &target,
            crate::cli::RenderFormat::Svg,
            None,
        );
        let control = merman::OperationControl::new();

        let guard = preflight_numbered_namespace(
            &namespace,
            directory.path(),
            &[],
            MissingParent::Reject,
            &control,
        )
        .unwrap();

        assert_eq!(guard.existing.len(), 1);
        assert!(guard.existing.contains_key(OsStr::new("out-1.svg")));
    }

    #[cfg(all(feature = "markdown", unix))]
    #[test]
    fn numbered_namespace_preflight_ignores_unrelated_dangling_symlink() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("out.svg");
        let expected = directory.path().join("out-1.svg");
        std::fs::write(&expected, b"old numbered output").unwrap();
        symlink(
            directory.path().join("missing-target.txt"),
            directory.path().join("other-1.txt"),
        )
        .unwrap();
        let namespace = crate::markdown::NumberedOutputNamespace::new(
            &target,
            crate::cli::RenderFormat::Svg,
            None,
        );
        let control = merman::OperationControl::new();

        let guard = preflight_numbered_namespace(
            &namespace,
            directory.path(),
            &[],
            MissingParent::Reject,
            &control,
        )
        .unwrap();

        assert_eq!(guard.existing.len(), 1);
        assert!(guard.existing.contains_key(OsStr::new("out-1.svg")));
    }

    #[cfg(all(feature = "markdown", unix))]
    #[test]
    fn numbered_namespace_preflight_ignores_unrelated_fifo() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("out.svg");
        std::fs::write(directory.path().join("out-1.svg"), b"old output").unwrap();
        assert!(
            std::process::Command::new("mkfifo")
                .arg(directory.path().join("other-1.svg"))
                .status()
                .unwrap()
                .success()
        );
        let namespace = crate::markdown::NumberedOutputNamespace::new(
            &target,
            crate::cli::RenderFormat::Svg,
            None,
        );
        let guard = preflight_numbered_namespace(
            &namespace,
            directory.path(),
            &[],
            MissingParent::Reject,
            &merman::OperationControl::new(),
        )
        .unwrap();
        assert_eq!(guard.existing.len(), 1);
        assert!(guard.existing.contains_key(OsStr::new("out-1.svg")));
    }

    #[cfg(all(feature = "markdown", unix))]
    #[test]
    fn numbered_namespace_preflight_rejects_dangling_symlink_target_even_with_unrelated_sibling() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("out.svg");
        symlink(
            directory.path().join("missing-target.svg"),
            directory.path().join("out-1.svg"),
        )
        .unwrap();
        std::fs::write(directory.path().join("other-1.txt"), b"unrelated").unwrap();
        let namespace = crate::markdown::NumberedOutputNamespace::new(
            &target,
            crate::cli::RenderFormat::Svg,
            None,
        );
        let control = merman::OperationControl::new();

        let error = match preflight_numbered_namespace(
            &namespace,
            directory.path(),
            &[],
            MissingParent::Reject,
            &control,
        ) {
            Ok(_) => panic!("dangling symlink target unexpectedly passed preflight"),
            Err(error) => error,
        };

        assert!(
            matches!(error, CliError::InvalidOutput(ref message) if message.contains("is a symlink")),
            "expected symlink rejection, got {error:?}"
        );
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn cancelled_numbered_namespace_scan_returns_structured_admission_error() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("out.svg");
        std::fs::create_dir(directory.path().join("out-1.svg")).unwrap();
        let namespace = crate::markdown::NumberedOutputNamespace::new(
            &target,
            crate::cli::RenderFormat::Svg,
            None,
        );
        let control = merman::OperationControl::new();
        control.cancel();

        let error = match preflight_numbered_namespace(
            &namespace,
            directory.path(),
            &[],
            MissingParent::Reject,
            &control,
        ) {
            Ok(_) => panic!("cancelled numbered preflight unexpectedly succeeded"),
            Err(error) => error,
        };

        assert!(matches!(
            error.as_cancelled(),
            Some(merman::OperationCancelled {
                phase: merman::OperationPhase::Admission,
                reason: merman::CancelReason::Requested,
            })
        ));
        assert!(directory.path().join("out-1.svg").is_dir());
    }

    #[cfg(all(feature = "markdown", unix))]
    #[test]
    fn one_lexical_scope_cannot_freeze_two_parent_directories() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        let view = directory.path().join("view");
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        symlink(&first, &view).unwrap();

        let target = view.join("out.svg");
        let exact =
            preflight_file_target(&target, directory.path(), &[], MissingParent::Reject).unwrap();
        let mut guards = PublicationGuards::new(Some(directory.path()));
        guards.approve_exact(exact).unwrap();

        std::fs::remove_file(&view).unwrap();
        symlink(&second, &view).unwrap();
        let namespace = crate::markdown::NumberedOutputNamespace::new(
            &target,
            crate::cli::RenderFormat::Svg,
            None,
        );
        let control = merman::OperationControl::new();
        let numbered = preflight_numbered_namespace(
            &namespace,
            directory.path(),
            &[],
            MissingParent::Reject,
            &control,
        )
        .unwrap();

        let error = guards.approve_numbered(namespace, numbered).unwrap_err();
        assert!(matches!(
            error,
            CliError::File {
                operation: FileOperation::VerifyPublication,
                ..
            }
        ));
    }

    #[cfg(all(feature = "markdown", unix))]
    #[test]
    fn canonical_numbered_target_uses_its_numbered_scope_generation() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let actual = directory.path().join("actual");
        let view = directory.path().join("view");
        std::fs::create_dir(&actual).unwrap();
        symlink(&actual, &view).unwrap();
        let canonical_actual = std::fs::canonicalize(&actual).unwrap();
        let manifest = view.join(".merman-manifest.json");
        let numbered = canonical_actual.join("out-1.svg");
        std::fs::write(&manifest, b"manifest").unwrap();
        std::fs::write(&numbered, b"numbered").unwrap();

        let mut guards = PublicationGuards::new(Some(directory.path()));
        let exact =
            preflight_file_target(&manifest, directory.path(), &[], MissingParent::Reject).unwrap();
        guards.approve_exact(exact).unwrap();
        let namespace = crate::markdown::NumberedOutputNamespace::new(
            &view.join("out.svg"),
            crate::cli::RenderFormat::Svg,
            None,
        );
        let control = merman::OperationControl::new();
        let numbered_guard = preflight_numbered_namespace(
            &namespace,
            directory.path(),
            &[],
            MissingParent::Reject,
            &control,
        )
        .unwrap();
        guards.approve_numbered(namespace, numbered_guard).unwrap();

        let (approved, generation) = guards
            .approved_transaction_target(&numbered)
            .unwrap()
            .into_parts();

        assert_eq!(approved, numbered);
        assert_eq!(
            generation,
            merman_fs_tx::engine::TargetGeneration::Existing {
                identity: Arc::new(same_file::Handle::from_path(&numbered).unwrap()),
                content: None,
            }
        );
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn stale_artifact_approval_preserves_the_identity_installed_by_recovery() {
        use merman_fs_tx::engine::{
            ArtifactNamespace, Checkpoint, GenerationDialect, GenerationOwner, LockedRecoveredRoot,
            RelativeTarget, TransactionEntryPlan, TransactionObserver, TransactionPlan,
            TransactionRole,
        };

        #[derive(Clone, Copy)]
        struct InterruptAfterPublish(usize);

        impl TransactionObserver for InterruptAfterPublish {
            fn on_checkpoint(&self, checkpoint: Checkpoint) -> std::io::Result<()> {
                assert!(
                    checkpoint != (Checkpoint::CommitAfter { index: self.0 }),
                    "interrupted after publishing an entry"
                );
                Ok(())
            }
        }

        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let path = root.join("stale.svg");
        std::fs::write(&path, b"retained").unwrap();
        let artifact = RelativeTarget::from_absolute(&root, &path).unwrap();
        let manifest =
            RelativeTarget::from_absolute(&root, root.join(".merman-manifest.json")).unwrap();
        let owner = GenerationOwner::new(
            GenerationDialect::NativeBatchV1,
            RelativeTarget::from_absolute(&root, root.join("input.md")).unwrap(),
            ArtifactNamespace::from_absolute(&root, &root, "stale", "svg").unwrap(),
        )
        .unwrap();
        let plan = TransactionPlan::unpinned(
            owner,
            [
                TransactionEntryPlan::write(TransactionRole::Artifact, artifact.clone()),
                TransactionEntryPlan::write(TransactionRole::Manifest, manifest.clone()),
            ],
        )
        .unwrap();
        let mut staging = LockedRecoveredRoot::acquire(&root)
            .unwrap()
            .begin(plan)
            .unwrap();
        staging.stage_bytes(&artifact, b"interrupted").unwrap();
        staging.stage_bytes(&manifest, b"new manifest").unwrap();
        let ready = staging.ready().unwrap();
        let interruption = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ready.with_observer(InterruptAfterPublish(0)).commit()
        }))
        .expect_err("publication should reach the interruption point");
        assert_eq!(
            interruption.downcast_ref::<&str>().copied(),
            Some("interrupted after publishing an entry")
        );

        let mut guards = PublicationGuards::new(Some(&root));
        guards
            .approve_transaction_root(
                prospective_directory(&root, &root, MissingParent::Reject).unwrap(),
            )
            .unwrap();
        let acquired = SystemPublicationBackend
            .acquire_transaction(&mut guards)
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"retained");
        acquired.approve_stale_artifact(&guards, &artifact).unwrap();
        let other_file = root.join("external.svg");
        std::fs::write(&other_file, b"retained").unwrap();
        std::fs::rename(other_file, &path).unwrap();
        let error = acquired
            .approve_stale_artifact(&guards, &artifact)
            .unwrap_err();
        assert!(error.to_string().contains("identity changed"), "{error}");
    }

    #[cfg(all(feature = "markdown", unix))]
    #[test]
    fn projected_scopes_must_share_the_first_sealed_directory_identity() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("root");
        std::fs::create_dir(&root).unwrap();
        let anchor = std::fs::canonicalize(&root).unwrap();
        let expected = anchor.join("output");
        let displaced = anchor.join("displaced");
        let first_anchor = open_canonical_directory(&anchor, &expected).unwrap();
        let second_anchor = open_canonical_directory(&anchor, &expected).unwrap();
        let first = DirectoryGuard::projected(expected.clone(), first_anchor);
        let second = DirectoryGuard::projected(expected.clone(), second_anchor);

        std::fs::create_dir(&expected).unwrap();
        let identity = first.seal().unwrap();
        std::fs::rename(&expected, &displaced).unwrap();
        std::fs::create_dir(&expected).unwrap();

        let error = second.seal_as(&identity).unwrap_err();
        assert!(matches!(
            error,
            CliError::File {
                operation: FileOperation::VerifyPublication,
                ..
            }
        ));
    }

    #[cfg(all(
        feature = "markdown",
        unix,
        not(any(target_os = "espidf", target_os = "horizon", target_os = "redox"))
    ))]
    #[test]
    fn projected_directory_creation_stays_with_the_approved_anchor_identity() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let approved = directory.path().join("approved");
        let displaced = directory.path().join("displaced");
        let redirect = directory.path().join("redirect");
        std::fs::create_dir(&approved).unwrap();
        std::fs::create_dir(&redirect).unwrap();
        let anchor = std::fs::canonicalize(&approved).unwrap();
        let expected = anchor.join("new").join("nested");
        let anchor = open_canonical_directory(&anchor, &expected).unwrap();
        let guard = DirectoryGuard::projected(expected.clone(), anchor);
        guard.verify_anchor().unwrap();

        std::fs::rename(&approved, &displaced).unwrap();
        symlink(&redirect, &approved).unwrap();

        let error = guard.create_and_seal().unwrap_err();

        assert!(matches!(
            error,
            CliError::File {
                operation: FileOperation::VerifyPublication,
                ..
            }
        ));
        assert!(displaced.join("new").join("nested").is_dir());
        assert!(!redirect.join("new").exists());
    }

    #[cfg(all(
        feature = "markdown",
        unix,
        not(any(target_os = "espidf", target_os = "horizon", target_os = "redox"))
    ))]
    #[test]
    fn projected_directory_creation_rejects_a_link_component() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("root");
        let redirect = directory.path().join("redirect");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&redirect).unwrap();
        let anchor = std::fs::canonicalize(&root).unwrap();
        let expected = anchor.join("new").join("nested");
        let anchor = open_canonical_directory(&anchor, &expected).unwrap();
        let anchor_path = anchor.path.clone();
        let guard = DirectoryGuard::projected(expected.clone(), anchor);
        symlink(&redirect, anchor_path.join("new")).unwrap();

        let error = guard.create_and_seal().unwrap_err();

        assert!(matches!(
            error,
            CliError::File {
                operation: FileOperation::CreateDirectory,
                ..
            }
        ));
        assert!(!redirect.join("nested").exists());
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn post_preflight_non_directory_parent_is_an_operational_failure() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("root");
        let expected = root.join("output");
        std::fs::create_dir(&root).unwrap();
        let anchor = std::fs::canonicalize(&root).unwrap();
        let anchor = open_canonical_directory(&anchor, &expected).unwrap();
        let guard = DirectoryGuard::projected(expected.clone(), anchor);

        std::fs::write(&expected, b"replaced directory").unwrap();
        let error = guard.seal().unwrap_err();

        assert!(matches!(
            error,
            CliError::File {
                operation: FileOperation::VerifyPublication,
                ..
            }
        ));
    }

    #[cfg(all(feature = "markdown", unix))]
    #[test]
    fn canonical_directory_authorization_rejects_identity_change_before_projection() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let approved = directory.path().join("approved");
        let displaced = directory.path().join("displaced");
        let redirect = directory.path().join("redirect");
        let requested = approved.join("new").join("nested");
        std::fs::create_dir(&approved).unwrap();
        std::fs::create_dir(&redirect).unwrap();

        let error = open_canonical_directory_with(&approved, &requested, |_| {
            std::fs::rename(&approved, &displaced).unwrap();
            symlink(&redirect, &approved).unwrap();
        })
        .unwrap_err();

        assert!(matches!(
            error,
            CliError::File {
                operation: FileOperation::VerifyPublication,
                ..
            }
        ));
        assert!(!redirect.join("new").exists());
        assert!(!displaced.join("new").exists());
    }

    struct FailingWriteBackend;

    struct FailingStage;

    impl Write for FailingStage {
        fn write(&mut self, _bytes: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("injected staging write failure"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl AtomicBackend for FailingWriteBackend {
        type Stage = FailingStage;

        fn open(&self, _path: &Path) -> std::io::Result<Self::Stage> {
            Ok(FailingStage)
        }

        fn verify_parent(
            &self,
            _stage: &Self::Stage,
            _path: &Path,
            _expected: &DirectoryIdentity,
        ) -> std::io::Result<()> {
            Ok(())
        }

        fn commit(&self, _stage: Self::Stage) -> std::io::Result<()> {
            panic!("a failed staging write must never reach commit")
        }
    }

    struct TargetSwapDuringWriteBackend;

    struct TargetSwapStage {
        stage: merman_fs_tx::atomic::AtomicWriteFile,
        target: PathBuf,
        swapped: bool,
    }

    impl Write for TargetSwapStage {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if !self.swapped {
                std::fs::remove_file(&self.target)?;
                std::fs::write(&self.target, b"concurrent replacement")?;
                self.swapped = true;
            }
            self.stage.write(bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.stage.flush()
        }
    }

    impl AtomicBackend for TargetSwapDuringWriteBackend {
        type Stage = TargetSwapStage;

        fn open(&self, path: &Path) -> std::io::Result<Self::Stage> {
            Ok(TargetSwapStage {
                stage: merman_fs_tx::atomic::AtomicWriteFile::open(path)?,
                target: path.to_path_buf(),
                swapped: false,
            })
        }

        fn verify_parent(
            &self,
            stage: &Self::Stage,
            path: &Path,
            expected: &DirectoryIdentity,
        ) -> std::io::Result<()> {
            merman_fs_tx::atomic::verify_atomic_parent(&stage.stage, path, expected)
        }

        fn commit(&self, stage: Self::Stage) -> std::io::Result<()> {
            stage.stage.commit()
        }
    }

    #[cfg(unix)]
    struct RedirectedStageBackend {
        redirected: PathBuf,
    }

    #[cfg(unix)]
    impl AtomicBackend for RedirectedStageBackend {
        type Stage = merman_fs_tx::atomic::AtomicWriteFile;

        fn open(&self, _path: &Path) -> std::io::Result<Self::Stage> {
            merman_fs_tx::atomic::AtomicWriteFile::open(&self.redirected)
        }

        fn verify_parent(
            &self,
            stage: &Self::Stage,
            path: &Path,
            expected: &DirectoryIdentity,
        ) -> std::io::Result<()> {
            merman_fs_tx::atomic::verify_atomic_parent(stage, path, expected)
        }

        fn commit(&self, stage: Self::Stage) -> std::io::Result<()> {
            stage.commit()
        }
    }

    #[cfg(unix)]
    struct ParentSwapAfterOpenBackend {
        output_directory: PathBuf,
        displaced_directory: PathBuf,
        redirect_directory: PathBuf,
    }

    #[cfg(unix)]
    impl AtomicBackend for ParentSwapAfterOpenBackend {
        type Stage = merman_fs_tx::atomic::AtomicWriteFile;

        fn open(&self, path: &Path) -> std::io::Result<Self::Stage> {
            use std::os::unix::fs::symlink;

            let stage = merman_fs_tx::atomic::AtomicWriteFile::open(path)?;
            std::fs::rename(&self.output_directory, &self.displaced_directory)?;
            symlink(&self.redirect_directory, &self.output_directory)?;
            Ok(stage)
        }

        fn verify_parent(
            &self,
            stage: &Self::Stage,
            path: &Path,
            expected: &DirectoryIdentity,
        ) -> std::io::Result<()> {
            merman_fs_tx::atomic::verify_atomic_parent(stage, path, expected)
        }

        fn commit(&self, stage: Self::Stage) -> std::io::Result<()> {
            stage.commit()
        }
    }

    #[test]
    fn staging_write_failure_preserves_existing_output() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("output.svg");
        std::fs::write(&target, b"complete old output").unwrap();
        let mut guards = PublicationGuards::new(Some(directory.path()));
        let target_guard =
            preflight_file_target(&target, directory.path(), &[], MissingParent::Reject).unwrap();
        guards.approve_exact(target_guard).unwrap();

        let error = publish_with_backend_and_verifier(
            &target,
            b"replacement",
            &guards,
            &FailingWriteBackend,
            |_| Ok(()),
        )
        .unwrap_err();

        assert!(matches!(
            error,
            CliError::File {
                operation: FileOperation::WriteAtomicStaging,
                ..
            }
        ));
        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"complete old output",
            "staging failures must leave the prior complete contents visible"
        );
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    #[test]
    fn cancellation_after_atomic_staging_prevents_commit() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("output.svg");
        std::fs::write(&target, b"complete old output").unwrap();
        let mut guards = PublicationGuards::new(Some(directory.path()));
        let target_guard =
            preflight_file_target(&target, directory.path(), &[], MissingParent::Reject).unwrap();
        guards.approve_exact(target_guard).unwrap();
        let control = merman::OperationControl::new();

        let error = publish_with_backend_and_verifier(
            &target,
            b"replacement",
            &guards,
            &SystemAtomicBackend::Normal,
            |_| {
                control.cancel();
                crate::operation::checkpoint(&control, merman::OperationPhase::Emit)
            },
        )
        .unwrap_err();

        assert!(matches!(
            error.as_cancelled(),
            Some(merman::OperationCancelled {
                phase: merman::OperationPhase::Emit,
                reason: merman::CancelReason::Requested,
            })
        ));
        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"complete old output",
            "cancellation must not commit the staged replacement"
        );
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    #[test]
    fn cancellation_between_staging_chunks_preserves_existing_output() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("output.svg");
        std::fs::write(&target, b"complete old output").unwrap();
        let mut guards = PublicationGuards::new(Some(directory.path()));
        let target_guard =
            preflight_file_target(&target, directory.path(), &[], MissingParent::Reject).unwrap();
        guards.approve_exact(target_guard).unwrap();
        let control = merman::OperationControl::new();
        let replacement = vec![b'x'; IO_CHUNK_BYTES.saturating_mul(2)];
        let mut checkpoints = 0_u8;

        let error = publish_with_backend_and_callbacks(
            &target,
            &replacement,
            &guards,
            &SystemAtomicBackend::Normal,
            |_| Ok(()),
            || {
                checkpoints = checkpoints.saturating_add(1);
                if checkpoints == 2 {
                    control.cancel();
                }
                crate::operation::checkpoint(&control, merman::OperationPhase::Emit)
            },
        )
        .unwrap_err();

        assert!(matches!(
            error.as_cancelled(),
            Some(merman::OperationCancelled {
                phase: merman::OperationPhase::Emit,
                reason: merman::CancelReason::Requested,
            })
        ));
        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"complete old output",
            "mid-staging cancellation must not publish a partial replacement"
        );
    }

    #[test]
    fn target_identity_substitution_is_rejected_without_overwriting_new_contents() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("output.svg");
        std::fs::write(&target, b"preflight output").unwrap();
        let mut guards = PublicationGuards::new(Some(directory.path()));
        let target_guard =
            preflight_file_target(&target, directory.path(), &[], MissingParent::Reject).unwrap();
        guards.approve_exact(target_guard).unwrap();

        std::fs::remove_file(&target).unwrap();
        std::fs::write(&target, b"concurrent replacement").unwrap();

        let error = publish_atomic_file_verified(&target, b"our replacement", &guards, |_| Ok(()))
            .unwrap_err();

        assert!(matches!(
            error,
            CliError::File {
                operation: FileOperation::VerifyPublication,
                ..
            }
        ));
        assert_eq!(std::fs::read(&target).unwrap(), b"concurrent replacement");
    }

    #[test]
    fn target_substitution_during_staging_is_rejected_before_commit() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("output.svg");
        std::fs::write(&target, b"preflight output").unwrap();
        let mut guards = PublicationGuards::new(Some(directory.path()));
        let target_guard =
            preflight_file_target(&target, directory.path(), &[], MissingParent::Reject).unwrap();
        guards.approve_exact(target_guard).unwrap();

        let error = publish_with_backend_and_verifier(
            &target,
            b"our replacement",
            &guards,
            &TargetSwapDuringWriteBackend,
            |_| Ok(()),
        )
        .unwrap_err();

        assert!(matches!(
            error,
            CliError::File {
                operation: FileOperation::VerifyPublication,
                ..
            }
        ));
        assert_eq!(std::fs::read(&target).unwrap(), b"concurrent replacement");
    }

    #[test]
    fn mutation_after_custom_verification_is_rechecked_before_commit() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("output.svg");
        std::fs::write(&target, b"acquired output").unwrap();
        let mut guards = PublicationGuards::new(Some(directory.path()));
        let target_guard =
            preflight_file_target(&target, directory.path(), &[], MissingParent::Reject).unwrap();
        guards.approve_exact(target_guard).unwrap();

        let error = publish_with_backend_and_verifier(
            &target,
            b"our replacement",
            &guards,
            &SystemAtomicBackend::Normal,
            |approved| {
                std::fs::remove_file(approved).unwrap();
                std::fs::write(approved, b"mutation after snapshot comparison").unwrap();
                Ok(())
            },
        )
        .unwrap_err();

        assert!(matches!(
            error,
            CliError::File {
                operation: FileOperation::VerifyPublication,
                ..
            }
        ));
        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"mutation after snapshot comparison"
        );
    }

    #[cfg(feature = "fixes")]
    #[test]
    fn same_inode_mutation_after_custom_verification_is_rechecked_before_commit() {
        use std::fs::OpenOptions;

        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("output.svg");
        std::fs::write(&target, b"acquired output").unwrap();
        let mut stdin = std::io::empty();
        let acquired = crate::io::read_fix_source(
            &crate::invocation::ResolvedInput::File(target.clone()),
            crate::input::InputLimit::new("max_source_bytes", Some(1024)),
            &mut stdin,
        )
        .unwrap();
        let original_identity = same_file::Handle::from_path(&target).unwrap();
        let mut guards = PublicationGuards::new(Some(directory.path()));
        let target_guard =
            preflight_file_target(&target, directory.path(), &[], MissingParent::Reject).unwrap();
        guards.approve_exact(target_guard).unwrap();
        let mut file = OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&target)
            .unwrap();
        file.write_all(b"same inode concurrent edit").unwrap();
        file.sync_all().unwrap();
        assert_eq!(
            same_file::Handle::from_path(&target).unwrap(),
            original_identity
        );
        let mut checks = 0_u8;

        let error = publish_with_backend_and_verifier(
            &target,
            b"our replacement",
            &guards,
            &SystemAtomicBackend::Normal,
            |approved| {
                checks = checks.saturating_add(1);
                acquired.verify_unchanged(approved)
            },
        )
        .unwrap_err();

        assert!(matches!(error, CliError::ConcurrentModification { .. }));
        assert_eq!(checks, 1);
        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"same inode concurrent edit"
        );
    }

    #[cfg(unix)]
    #[test]
    fn post_preflight_target_symlink_is_an_operational_failure() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("output.svg");
        let redirect = directory.path().join("redirect.svg");
        std::fs::write(&redirect, b"protected redirect").unwrap();
        let mut guards = PublicationGuards::new(Some(directory.path()));
        let target_guard =
            preflight_file_target(&target, directory.path(), &[], MissingParent::Reject).unwrap();
        guards.approve_exact(target_guard).unwrap();

        symlink(&redirect, &target).unwrap();
        let error =
            publish_atomic_file_verified(&target, b"replacement", &guards, |_| Ok(())).unwrap_err();

        assert!(matches!(
            error,
            CliError::File {
                operation: FileOperation::VerifyPublication,
                ..
            }
        ));
        assert_eq!(std::fs::read(&redirect).unwrap(), b"protected redirect");
        assert!(
            std::fs::symlink_metadata(&target)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[cfg(unix)]
    #[test]
    fn atomic_stage_in_an_unapproved_directory_is_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let approved = directory.path().join("approved");
        let redirected = directory.path().join("redirected");
        std::fs::create_dir(&approved).unwrap();
        std::fs::create_dir(&redirected).unwrap();
        let target = approved.join("output.svg");
        let redirected_target = redirected.join("output.svg");
        let mut guards = PublicationGuards::new(Some(directory.path()));
        let target_guard =
            preflight_file_target(&target, directory.path(), &[], MissingParent::Reject).unwrap();
        guards.approve_exact(target_guard).unwrap();

        let error = publish_with_backend_and_verifier(
            &target,
            b"replacement",
            &guards,
            &RedirectedStageBackend {
                redirected: redirected_target.clone(),
            },
            |_| Ok(()),
        )
        .unwrap_err();

        assert!(matches!(
            error,
            CliError::File {
                operation: FileOperation::VerifyPublication,
                ..
            }
        ));
        assert!(!target.exists());
        assert!(!redirected_target.exists());
    }

    #[cfg(unix)]
    #[test]
    fn parent_swap_after_atomic_open_is_rejected_before_commit() {
        let directory = tempfile::tempdir().unwrap();
        let output_directory = directory.path().join("output");
        let displaced_directory = directory.path().join("displaced");
        let redirect_directory = directory.path().join("redirect");
        std::fs::create_dir(&output_directory).unwrap();
        std::fs::create_dir(&redirect_directory).unwrap();
        let target = output_directory.join("output.svg");
        let mut guards = PublicationGuards::new(Some(directory.path()));
        let target_guard =
            preflight_file_target(&target, directory.path(), &[], MissingParent::Reject).unwrap();
        guards.approve_exact(target_guard).unwrap();

        let error = publish_with_backend_and_verifier(
            &target,
            b"replacement",
            &guards,
            &ParentSwapAfterOpenBackend {
                output_directory: output_directory.clone(),
                displaced_directory: displaced_directory.clone(),
                redirect_directory: redirect_directory.clone(),
            },
            |_| Ok(()),
        )
        .unwrap_err();

        assert!(matches!(
            error,
            CliError::File {
                operation: FileOperation::VerifyPublication,
                ..
            }
        ));
        assert!(!displaced_directory.join("output.svg").exists());
        assert!(!redirect_directory.join("output.svg").exists());
    }

    #[cfg(unix)]
    #[test]
    fn parent_directory_substitution_is_rejected_before_publication() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let protected_dir = directory.path().join("protected");
        let output_dir = directory.path().join("output");
        let displaced_dir = directory.path().join("displaced");
        std::fs::create_dir(&protected_dir).unwrap();
        std::fs::create_dir(&output_dir).unwrap();
        let input_path = protected_dir.join("diagram.mmd");
        let output_path = output_dir.join("diagram.mmd");
        std::fs::write(&input_path, b"flowchart LR\nA-->B\n").unwrap();

        let input = ProtectedInput::inspect(
            "Input file",
            InputRole::Primary,
            &input_path,
            directory.path(),
        )
        .unwrap();
        let mut guards = PublicationGuards::new(Some(directory.path()));
        let target = preflight_file_target(
            &output_path,
            directory.path(),
            std::slice::from_ref(&input),
            MissingParent::Reject,
        )
        .unwrap();
        guards.approve_exact(target).unwrap();
        guards.protect(&[input]);

        std::fs::rename(&output_dir, &displaced_dir).unwrap();
        symlink(&protected_dir, &output_dir).unwrap();

        let error = publish_atomic_file_verified(&output_path, b"replacement", &guards, |_| Ok(()))
            .unwrap_err();

        assert!(matches!(
            error,
            CliError::File {
                operation: FileOperation::VerifyPublication,
                ..
            }
        ));
        assert_eq!(
            std::fs::read(&input_path).unwrap(),
            b"flowchart LR\nA-->B\n",
            "a substituted output parent must not redirect publication onto an input"
        );
        assert!(!displaced_dir.join("diagram.mmd").exists());
    }
}
