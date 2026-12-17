use super::config::{self, Config, Fragment, SourceDisplay};
use super::svg::{
    rebase_static_inline_svg, static_inline_pipeline, static_inline_unrebased_pipeline,
};
use crate::error::{CliError, FileOperation, safe_path};
use crate::input::InputLimit;
use crate::input::InputReadError;
use crate::resources::{
    ByteLedgerKind, CheckedBytes, CliResourceLimitId, CountLedgerKind, ResolvedResourcePolicy,
};
use crate::runtime::SharedWriter;
use merman::OperationControl;
use merman_doc::{
    BlockKind, Embedding, Location as MarkdownFenceLocation, SvgVariants, visit_blocks,
    write_diagram_html,
};
use merman_fs_tx::same_file;
use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Debug)]
pub(crate) struct GeneratedRustdocBundle {
    fragments: Vec<GeneratedFragment>,
    inputs: Vec<GeneratedInput>,
    diagrams: usize,
    #[cfg(test)]
    unique_render_tasks: usize,
}

impl GeneratedRustdocBundle {
    pub(crate) fn fragments(&self) -> &[GeneratedFragment] {
        &self.fragments
    }

    pub(crate) fn inputs(&self) -> &[GeneratedInput] {
        &self.inputs
    }

    pub(crate) fn diagrams(&self) -> usize {
        self.diagrams
    }

    #[cfg(test)]
    pub(crate) fn unique_render_tasks(&self) -> usize {
        self.unique_render_tasks
    }
}

#[derive(Debug)]
pub(crate) struct GeneratedFragment {
    id: String,
    logical_source: String,
    output: PathBuf,
    bytes: Vec<u8>,
}

impl GeneratedFragment {
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn logical_source(&self) -> &str {
        &self.logical_source
    }

    pub(crate) fn output(&self) -> &Path {
        &self.output
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

#[derive(Debug)]
pub(crate) struct GeneratedInput {
    logical_path: String,
    requested_path: PathBuf,
    path: PathBuf,
    identity: Arc<same_file::Handle>,
    sha256: String,
}

impl GeneratedInput {
    pub(crate) fn logical_path(&self) -> &str {
        &self.logical_path
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn requested_path(&self) -> &Path {
        &self.requested_path
    }

    pub(crate) fn identity(&self) -> &Arc<same_file::Handle> {
        &self.identity
    }

    pub(crate) fn sha256(&self) -> &str {
        &self.sha256
    }
}

struct ManagedOutputIndex {
    outputs: HashMap<same_file::Handle, PathBuf>,
    receipt: Option<(same_file::Handle, PathBuf)>,
}

struct UniqueDiagramSource {
    source: Arc<str>,
    single_base_id: Option<String>,
    occurrence_count: usize,
}

struct PlannedDiagram {
    unique_index: usize,
    base_id: String,
    location: MarkdownFenceLocation,
    embedding: Embedding,
    span: std::ops::Range<usize>,
}

enum PlannedFragmentKind {
    RawMermaid(PlannedDiagram),
    PlainMarkdown,
    MarkdownWithDiagrams(Vec<PlannedDiagram>),
}

struct PlannedFragment {
    fragment_index: usize,
    kind: PlannedFragmentKind,
}

struct UniqueRenderTask {
    unique_index: usize,
    theme: RustdocTheme,
}

type UniqueRenderResult = Result<String, Arc<CliError>>;

fn collect_rendered_svgs(
    tasks: &[UniqueRenderTask],
    resources: &ResolvedResourcePolicy,
    #[cfg_attr(not(feature = "parallel-markdown"), allow(unused_variables))] jobs: usize,
    render: impl Fn(&UniqueRenderTask, &Mutex<CheckedBytes>) -> Result<UniqueRenderResult, CliError>
    + Sync,
) -> Result<Vec<UniqueRenderResult>, CliError> {
    let cache_bytes = Mutex::new(resources.checked_bytes(ByteLedgerKind::StagedOutput));
    #[cfg(feature = "parallel-markdown")]
    return crate::render::try_map_render_jobs(jobs, tasks.iter(), |_, task| {
        render(task, &cache_bytes)
    });
    #[cfg(not(feature = "parallel-markdown"))]
    tasks
        .iter()
        .map(|task| render(task, &cache_bytes))
        .collect()
}

fn retain_cached_svg(cache_bytes: &Mutex<CheckedBytes>, svg: String) -> Result<String, CliError> {
    let bytes = u64::try_from(svg.len())
        .map_err(|_| CliError::InvalidOutput("Rustdoc SVG cache size overflow".to_string()))?;
    cache_bytes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .try_add(bytes)?;
    Ok(svg)
}

struct GenerationState<'a> {
    config: &'a Config,
    resources: &'a ResolvedResourcePolicy,
    control: &'a OperationControl,
    stderr: &'a SharedWriter,
    same_source_occurrences: HashMap<(String, String), u64>,
    unique_sources: Vec<UniqueDiagramSource>,
    unique_source_index: HashMap<String, usize>,
    staged_bytes: CheckedBytes,
    input_bytes: CheckedBytes,
    inputs: BTreeMap<String, GeneratedInput>,
    acquired_inputs: BTreeMap<String, Arc<config::AcquiredText>>,
    input_aliases: HashMap<String, String>,
    input_identities: HashMap<Arc<same_file::Handle>, String>,
    managed_outputs: Option<ManagedOutputIndex>,
}

#[derive(Clone, Copy)]
enum RustdocTheme {
    Light,
    Dark,
}

impl RustdocTheme {
    const fn suffix(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

pub(crate) fn generate(
    config: &Config,
    resources: &ResolvedResourcePolicy,
    control: &OperationControl,
    stderr: &SharedWriter,
    jobs: usize,
) -> Result<GeneratedRustdocBundle, CliError> {
    let mut input_bytes = resources.checked_bytes(ByteLedgerKind::RustdocInput);
    input_bytes
        .try_add(config.acquired_input_bytes())
        .map_err(CliError::from)?;
    let mut state = GenerationState {
        config,
        resources,
        control,
        stderr,
        same_source_occurrences: HashMap::new(),
        unique_sources: Vec::new(),
        unique_source_index: HashMap::new(),
        staged_bytes: resources.checked_bytes(ByteLedgerKind::StagedOutput),
        input_bytes,
        inputs: BTreeMap::new(),
        acquired_inputs: BTreeMap::new(),
        input_aliases: HashMap::new(),
        input_identities: HashMap::new(),
        managed_outputs: None,
    };
    for fragment in config.fragments() {
        state.record_fragment_input(fragment);
    }

    // Pass 1: deterministically scan fragments, load includes, and deduplicate unique diagrams.
    let mut planned_fragments = Vec::with_capacity(config.fragments().len());
    for (fragment_index, fragment) in config.fragments().iter().enumerate() {
        planned_fragments.push(state.plan_fragment(fragment_index, fragment)?);
    }

    // Pass 2: render and budget each unique (source, theme) once, using dedicated workers.
    let (mut rendered_svgs, unique_render_tasks) =
        state.render_unique_diagrams(&planned_fragments, jobs)?;

    // Pass 3: deterministically assemble fragments, rebasing IDs per duplicate occurrence.
    let mut fragments = Vec::with_capacity(planned_fragments.len());
    for planned in planned_fragments {
        fragments.push(state.assemble_fragment(planned, &mut rendered_svgs)?);
    }

    let diagrams = state
        .same_source_occurrences
        .values()
        .copied()
        .fold(0_u64, u64::saturating_add);
    #[cfg(not(test))]
    let _ = unique_render_tasks;
    Ok(GeneratedRustdocBundle {
        fragments,
        inputs: state.inputs.into_values().collect(),
        diagrams: usize::try_from(diagrams).unwrap_or(usize::MAX),
        #[cfg(test)]
        unique_render_tasks,
    })
}

pub(super) fn verify_input_snapshots(
    config: &Config,
    generated: &GeneratedRustdocBundle,
    resources: &ResolvedResourcePolicy,
    control: &OperationControl,
) -> Result<(), CliError> {
    let mut buffer = [0_u8; config::SNAPSHOT_VERIFY_CHUNK_BYTES];
    let config_matches = config::verify_text_snapshot(
        config.requested_path(),
        "Rustdoc configuration",
        InputLimit::new(
            CliResourceLimitId::MaxConfigBytes.as_str(),
            resources.files().config_bytes,
        ),
        config.path(),
        config.identity(),
        config.sha256(),
        &mut buffer,
        control,
    )
    .map_err(|error| snapshot_verification_error(config.requested_path(), error))?;
    if !config_matches {
        return Err(super::operational_error(
            config.requested_path(),
            "Rustdoc configuration changed after generation",
        ));
    }

    for input in generated.inputs() {
        let input_matches = config::verify_rooted_text_snapshot(
            input.requested_path(),
            "Rustdoc input",
            config::fragment_source_limit(input.requested_path(), resources),
            config.root(),
            input.path(),
            input.identity(),
            input.sha256(),
            &mut buffer,
            control,
        )
        .map_err(|error| snapshot_verification_error(input.requested_path(), error))?;
        if !input_matches {
            return Err(super::operational_error(
                input.requested_path(),
                "Rustdoc source or include changed after generation",
            ));
        }
    }
    Ok(())
}

fn snapshot_verification_error(path: &Path, error: CliError) -> CliError {
    if matches!(&error, CliError::Render(render) if matches!(render.as_ref(), merman::RenderError::Cancelled(_)))
    {
        return error;
    }
    super::operational_error(
        path,
        format!("cannot verify Rustdoc input after generation: {error}"),
    )
}

impl GenerationState<'_> {
    fn record_fragment_input(&mut self, fragment: &Fragment) {
        let acquired = Arc::clone(fragment.acquired());
        self.acquired_inputs
            .entry(fragment.logical_source().to_string())
            .or_insert_with(|| Arc::clone(&acquired));
        self.input_aliases
            .entry(config::portable_path_alias(fragment.logical_source()))
            .or_insert_with(|| fragment.logical_source().to_string());
        self.input_identities
            .entry(Arc::clone(&acquired.identity))
            .or_insert_with(|| fragment.logical_source().to_string());
        self.inputs.insert(
            fragment.logical_source().to_string(),
            GeneratedInput {
                logical_path: fragment.logical_source().to_string(),
                requested_path: acquired.requested.clone(),
                path: acquired.canonical.clone(),
                identity: Arc::clone(&acquired.identity),
                sha256: acquired.sha256.clone(),
            },
        );
    }

    fn plan_fragment(
        &mut self,
        fragment_index: usize,
        fragment: &Fragment,
    ) -> Result<PlannedFragment, CliError> {
        let kind = if fragment.is_markdown() {
            self.plan_markdown(fragment)?
        } else {
            let location = MarkdownFenceLocation { line: 1, column: 1 };
            let mut chart_count = self
                .resources
                .checked_count(CountLedgerKind::MarkdownCharts);
            chart_count.try_add(1).map_err(|error| {
                CliError::rustdoc_content(
                    fragment.source(),
                    location.line,
                    location.column,
                    error.to_string(),
                )
            })?;
            let planned = self.register_diagram(
                location,
                DiagramSource::Snapshot {
                    logical_path: fragment.logical_source(),
                    acquired: fragment.acquired(),
                },
                Embedding::default(),
                0..0,
            );
            PlannedFragmentKind::RawMermaid(planned)
        };
        Ok(PlannedFragment {
            fragment_index,
            kind,
        })
    }

    fn plan_markdown(&mut self, fragment: &Fragment) -> Result<PlannedFragmentKind, CliError> {
        let mut chart_count = self
            .resources
            .checked_count(CountLedgerKind::MarkdownCharts);
        let mut replacements = Vec::new();
        visit_blocks(
            fragment.text(),
            || {
                self.control
                    .checkpoint_at(merman::OperationPhase::Admission)
                    .map_err(CliError::cancelled)
            },
            |block| {
                if let BlockKind::Invalid(error) = &block.kind {
                    return Err(CliError::rustdoc_content(
                        fragment.source(),
                        block.location.line,
                        block.location.column,
                        error.to_string(),
                    ));
                }
                chart_count.try_add(1).map_err(|error| {
                    CliError::rustdoc_content(
                        fragment.source(),
                        block.location.line,
                        block.location.column,
                        error.to_string(),
                    )
                })?;
                replacements.push(block);
                Ok(())
            },
        )?;
        if replacements.is_empty() {
            return Ok(PlannedFragmentKind::PlainMarkdown);
        }

        let mut planned_diagrams = Vec::with_capacity(replacements.len());
        for replacement in replacements {
            let span = replacement.span;
            let location = replacement.location;
            let embedding = replacement.embedding;
            let planned = match replacement.kind {
                BlockKind::Mermaid(source) => self.register_diagram(
                    location,
                    DiagramSource::Fence {
                        logical_path: fragment.logical_source(),
                        text: &source,
                    },
                    embedding,
                    span,
                ),
                BlockKind::Include(path) => {
                    let included = self.load_include(fragment, &path, location)?;
                    self.register_diagram(
                        location,
                        DiagramSource::Snapshot {
                            logical_path: &included.logical_path,
                            acquired: &included.acquired,
                        },
                        embedding,
                        span,
                    )
                }
                BlockKind::Invalid(_) => {
                    unreachable!("invalid blocks were rejected during admission")
                }
            };
            planned_diagrams.push(planned);
        }
        Ok(PlannedFragmentKind::MarkdownWithDiagrams(planned_diagrams))
    }

    fn register_diagram(
        &mut self,
        location: MarkdownFenceLocation,
        source: DiagramSource<'_>,
        embedding: Embedding,
        span: std::ops::Range<usize>,
    ) -> PlannedDiagram {
        let (logical_path, source_arc, source_hash) = match source {
            DiagramSource::Snapshot {
                logical_path,
                acquired,
            } => (
                logical_path,
                Arc::clone(&acquired.text),
                acquired.sha256.clone(),
            ),
            DiagramSource::Fence { logical_path, text } => (
                logical_path,
                Arc::<str>::from(text),
                super::sha256_hex(text.as_bytes()),
            ),
        };
        let occurrence = self
            .same_source_occurrences
            .entry((logical_path.to_string(), source_hash.clone()))
            .or_insert(0);
        let current_occurrence = *occurrence;
        *occurrence = occurrence.saturating_add(1);
        let base_id = stable_base_id(logical_path, &source_hash, current_occurrence);

        let unique_index = if let Some(&existing_index) = self
            .unique_source_index
            .get(&source_hash)
            .filter(|&&index| self.unique_sources[index].source.as_ref() == source_arc.as_ref())
        {
            let entry = &mut self.unique_sources[existing_index];
            entry.occurrence_count = entry.occurrence_count.saturating_add(1);
            entry.single_base_id = None;
            existing_index
        } else {
            let index = self.unique_sources.len();
            self.unique_sources.push(UniqueDiagramSource {
                source: source_arc,
                single_base_id: Some(base_id.clone()),
                occurrence_count: 1,
            });
            self.unique_source_index.entry(source_hash).or_insert(index);
            index
        };

        PlannedDiagram {
            unique_index,
            base_id,
            location,
            embedding,
            span,
        }
    }

    fn render_unique_diagrams(
        &self,
        fragments: &[PlannedFragment],
        jobs: usize,
    ) -> Result<(Vec<Option<String>>, usize), CliError> {
        if self.unique_sources.is_empty() {
            return Ok((Vec::new(), 0));
        }
        let renderers = crate::render::prepare_rustdoc_renderers(self.resources, self.control)?;
        let mut tasks = Vec::with_capacity(self.unique_sources.len() * 2);
        for unique_index in 0..self.unique_sources.len() {
            tasks.push(UniqueRenderTask {
                unique_index,
                theme: RustdocTheme::Light,
            });
            tasks.push(UniqueRenderTask {
                unique_index,
                theme: RustdocTheme::Dark,
            });
        }
        let task_count = tasks.len();

        let results = collect_rendered_svgs(&tasks, self.resources, jobs, |task, cache_bytes| {
            let unique = &self.unique_sources[task.unique_index];
            let pipeline = match &unique.single_base_id {
                Some(base_id) => {
                    static_inline_pipeline(format!("{base_id}-{}", task.theme.suffix()))
                }
                None => static_inline_unrebased_pipeline(),
            };
            let task_control = self.control.child();
            let renderer = match task.theme {
                RustdocTheme::Light => &renderers.light,
                RustdocTheme::Dark => &renderers.dark,
            };
            match crate::render::execute_rustdoc_svg_raw(
                renderer,
                &pipeline,
                &unique.source,
                &task_control,
                self.stderr,
                |svg| retain_cached_svg(cache_bytes, svg),
            ) {
                Ok(retained) => retained.map(Ok),
                Err(error) => Ok(Err(Arc::new(error))),
            }
        })?;

        if results.iter().any(Result::is_err) {
            let failures = self.chart_failures(fragments, &results)?;
            return Err(CliError::ChartFailures(failures));
        }
        let rendered = results.into_iter().map(Result::ok).collect();
        Ok((rendered, task_count))
    }

    fn chart_failures(
        &self,
        fragments: &[PlannedFragment],
        results: &[UniqueRenderResult],
    ) -> Result<Vec<CliError>, CliError> {
        struct UniqueFailureSummary {
            entries: Vec<(Arc<str>, Arc<str>, Arc<CliError>)>,
        }

        let mut errors = Vec::new();
        let mut unique_summaries: Vec<Option<UniqueFailureSummary>> =
            std::iter::repeat_with(|| None)
                .take(self.unique_sources.len())
                .collect();
        let mut index = 0;
        for fragment in fragments {
            crate::operation::checkpoint(self.control, merman::OperationPhase::Emit)?;
            let source_path = self.config.fragments()[fragment.fragment_index].source();
            let diagrams = match &fragment.kind {
                PlannedFragmentKind::RawMermaid(diagram) => std::slice::from_ref(diagram),
                PlannedFragmentKind::PlainMarkdown => &[],
                PlannedFragmentKind::MarkdownWithDiagrams(diagrams) => diagrams.as_slice(),
            };
            for diagram in diagrams {
                crate::operation::checkpoint(self.control, merman::OperationPhase::Emit)?;
                index += 1;
                let light_slot = diagram.unique_index * 2;
                let light = results[light_slot].as_ref().err();
                let dark = results[light_slot + 1].as_ref().err();
                if light.is_none() && dark.is_none() {
                    continue;
                }
                let summary = unique_summaries[diagram.unique_index].get_or_insert_with(|| {
                    let light_rendered: Option<Arc<str>> =
                        light.map(|error| Arc::from(error.to_string()));
                    let dark_rendered: Option<Arc<str>> =
                        dark.map(|error| Arc::from(error.to_string()));
                    let same_error = light
                        .zip(dark)
                        .zip(light_rendered.as_deref().zip(dark_rendered.as_deref()))
                        .is_some_and(|((light, dark), (light_text, dark_text))| {
                            light.exit_code() == dark.exit_code() && light_text == dark_text
                        });
                    let preview = source_preview(&self.unique_sources[diagram.unique_index].source);
                    let mut entries = Vec::with_capacity(2);
                    for (theme, error, rendered) in [
                        ("light", light, light_rendered),
                        ("dark", dark, dark_rendered),
                    ] {
                        if let (Some(error), Some(rendered)) = (error, rendered)
                            && !(same_error && theme == "dark")
                        {
                            let context: Arc<str> = Arc::from(format!(
                                "failed to render Mermaid source{} near {:?}",
                                if same_error {
                                    String::new()
                                } else {
                                    format!(" ({theme} theme)")
                                },
                                preview,
                            ));
                            entries.push((context, rendered, Arc::clone(error)));
                        }
                    }
                    UniqueFailureSummary { entries }
                });
                for (context, rendered_source, error) in &summary.entries {
                    errors.push(CliError::RustdocChart {
                        path: source_path.to_path_buf(),
                        index,
                        line: diagram.location.line,
                        column: diagram.location.column,
                        context: Arc::clone(context),
                        rendered_source: Arc::clone(rendered_source),
                        source: Arc::clone(error),
                    });
                }
            }
        }
        Ok(errors)
    }

    fn assemble_fragment(
        &mut self,
        planned: PlannedFragment,
        rendered_svgs: &mut [Option<String>],
    ) -> Result<GeneratedFragment, CliError> {
        let fragment = &self.config.fragments()[planned.fragment_index];
        let bytes = match planned.kind {
            PlannedFragmentKind::RawMermaid(diagram) => {
                let mut output = String::new();
                self.append_assembled_diagram(&mut output, fragment, &diagram, rendered_svgs)?;
                output.into_bytes()
            }
            PlannedFragmentKind::PlainMarkdown => {
                self.charge_staged_output(
                    fragment.text().len(),
                    fragment.source(),
                    MarkdownFenceLocation { line: 1, column: 1 },
                )?;
                fragment.text().as_bytes().to_vec()
            }
            PlannedFragmentKind::MarkdownWithDiagrams(diagrams) => {
                let mut output = String::with_capacity(fragment.text().len());
                let mut copied_until = 0;
                for diagram in diagrams {
                    let span = diagram.span.clone();
                    self.charge_staged_output(
                        span.start - copied_until,
                        fragment.source(),
                        MarkdownFenceLocation { line: 1, column: 1 },
                    )?;
                    output.push_str(&fragment.text()[copied_until..span.start]);
                    self.append_assembled_diagram(&mut output, fragment, &diagram, rendered_svgs)?;
                    copied_until = span.end;
                }
                self.charge_staged_output(
                    fragment.text().len() - copied_until,
                    fragment.source(),
                    MarkdownFenceLocation { line: 1, column: 1 },
                )?;
                output.push_str(&fragment.text()[copied_until..]);
                output.into_bytes()
            }
        };
        Ok(GeneratedFragment {
            id: fragment.id().to_string(),
            logical_source: fragment.logical_source().to_string(),
            output: fragment.output(self.config.output_root()),
            bytes,
        })
    }

    fn append_assembled_diagram(
        &mut self,
        output: &mut String,
        fragment: &Fragment,
        diagram: &PlannedDiagram,
        rendered_svgs: &mut [Option<String>],
    ) -> Result<(), CliError> {
        let diagnostic_path = fragment.source();
        let location = diagram.location;
        let light_slot = diagram.unique_index * 2;
        let dark_slot = light_slot + 1;
        let (source, is_single) = {
            let unique = &self.unique_sources[diagram.unique_index];
            (Arc::clone(&unique.source), unique.occurrence_count == 1)
        };
        let (light, dark) = if is_single {
            (
                rendered_svgs[light_slot]
                    .take()
                    .expect("single-occurrence light SVG must be present"),
                rendered_svgs[dark_slot]
                    .take()
                    .expect("single-occurrence dark SVG must be present"),
            )
        } else {
            let light_base = rendered_svgs[light_slot]
                .as_deref()
                .expect("shared light SVG must be present");
            let dark_base = rendered_svgs[dark_slot]
                .as_deref()
                .expect("shared dark SVG must be present");
            let light = rebase_static_inline_svg(
                light_base,
                format!("{}-light", diagram.base_id),
                self.resources,
                self.control,
            )
            .map_err(|error| {
                rustdoc_render_error(
                    error,
                    diagnostic_path,
                    location,
                    format!(
                        "failed to render Mermaid source near {:?}",
                        source_preview(&source)
                    ),
                )
            })?;
            let dark = rebase_static_inline_svg(
                dark_base,
                format!("{}-dark", diagram.base_id),
                self.resources,
                self.control,
            )
            .map_err(|error| {
                rustdoc_render_error(
                    error,
                    diagnostic_path,
                    location,
                    format!(
                        "failed to render Mermaid source near {:?}",
                        source_preview(&source)
                    ),
                )
            })?;
            (light, dark)
        };

        let wrapper_id = format!("{}-wrapper", diagram.base_id);
        let variants = SvgVariants::RustdocTheme {
            light: &light,
            dark: &dark,
        };
        let show_source = fragment.source_display() == SourceDisplay::Details;
        let mut html = String::new();
        write_diagram_html(&mut html, Some(&wrapper_id), &source, variants, show_source).map_err(
            |error| {
                CliError::rustdoc_content(
                    diagnostic_path,
                    location.line,
                    location.column,
                    format!("failed to assemble Rustdoc diagram HTML: {error}"),
                )
            },
        )?;
        let output_bytes = diagram.embedding.html_len(&html).ok_or_else(|| {
            CliError::rustdoc_content(
                diagnostic_path,
                location.line,
                location.column,
                "generated Rustdoc diagram size overflow",
            )
        })?;
        self.charge_staged_output(output_bytes, diagnostic_path, location)?;
        diagram
            .embedding
            .write_html(output, &html)
            .map_err(|error| {
                CliError::rustdoc_content(
                    diagnostic_path,
                    location.line,
                    location.column,
                    format!("failed to assemble Rustdoc diagram HTML: {error}"),
                )
            })
    }

    fn ensure_managed_output_index(
        &mut self,
        fragment: &Fragment,
        location: MarkdownFenceLocation,
    ) -> Result<&ManagedOutputIndex, CliError> {
        if self.managed_outputs.is_none() {
            let mut outputs = HashMap::new();
            let mut receipt = None;
            if self.config.output_root().exists() {
                for output in self
                    .config
                    .fragments()
                    .iter()
                    .map(|candidate| candidate.output(self.config.output_root()))
                {
                    match same_file::Handle::from_path(&output) {
                        Ok(identity) => {
                            outputs.entry(identity).or_insert(output);
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => {
                            return Err(CliError::rustdoc_input(
                                fragment.source(),
                                location.line,
                                location.column,
                                CliError::file(FileOperation::InspectIdentity, &output, error),
                            ));
                        }
                    }
                }
                let receipt_path = self.config.receipt_path();
                receipt = match same_file::Handle::from_path(&receipt_path) {
                    Ok(identity) => Some((identity, receipt_path)),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                    Err(error) => {
                        return Err(CliError::rustdoc_input(
                            fragment.source(),
                            location.line,
                            location.column,
                            CliError::file(FileOperation::InspectIdentity, &receipt_path, error),
                        ));
                    }
                };
            }
            self.managed_outputs = Some(ManagedOutputIndex { outputs, receipt });
        }
        Ok(self
            .managed_outputs
            .as_ref()
            .expect("managed output index must be initialized"))
    }

    fn load_include(
        &mut self,
        fragment: &Fragment,
        path: &str,
        location: MarkdownFenceLocation,
    ) -> Result<LoadedInclude, CliError> {
        let relative = validate_include_path(path).map_err(|message| {
            CliError::rustdoc_content(fragment.source(), location.line, location.column, message)
        })?;
        let logical_path = config::portable_relative_path(&relative);
        if let Some(acquired) = self.acquired_inputs.get(&logical_path) {
            return Ok(LoadedInclude {
                logical_path,
                acquired: Arc::clone(acquired),
            });
        }
        let alias = config::portable_path_alias(&logical_path);
        if let Some(previous) = self.input_aliases.get(&alias) {
            return Err(CliError::rustdoc_content(
                fragment.source(),
                location.line,
                location.column,
                format!(
                    "include {logical_path:?} aliases already acquired Rustdoc input {previous:?} under portable path folding"
                ),
            ));
        }
        let acquired = Arc::new(
            config::acquire_rooted_text(
                &self.config.root().join(&relative),
                "Rustdoc Mermaid include",
                config::fragment_source_limit(&relative, self.resources),
                self.config.root(),
                self.control,
            )
            .map_err(|error| include_acquisition_error(fragment, &relative, location, error))?,
        );
        self.input_bytes
            .try_add(u64::try_from(acquired.text.len()).map_err(|_| {
                CliError::rustdoc_content(
                    fragment.source(),
                    location.line,
                    location.column,
                    "include byte length does not fit u64",
                )
            })?)
            .map_err(|error| {
                CliError::rustdoc_content(
                    fragment.source(),
                    location.line,
                    location.column,
                    error.to_string(),
                )
            })?;
        if acquired.canonical.starts_with(self.config.output_root()) {
            return Err(CliError::rustdoc_content(
                fragment.source(),
                location.line,
                location.column,
                format!(
                    "include {} overlaps the managed Rustdoc output root",
                    safe_path(&relative)
                ),
            ));
        }
        let managed = self.ensure_managed_output_index(fragment, location)?;
        if let Some(output) = managed.outputs.get(acquired.identity.as_ref()) {
            return Err(CliError::rustdoc_content(
                fragment.source(),
                location.line,
                location.column,
                format!(
                    "include {} aliases managed output {}",
                    safe_path(&relative),
                    safe_path(output)
                ),
            ));
        }
        if let Some((receipt_identity, receipt)) = managed.receipt.as_ref()
            && receipt_identity == acquired.identity.as_ref()
        {
            return Err(CliError::rustdoc_content(
                fragment.source(),
                location.line,
                location.column,
                format!(
                    "include {} aliases managed receipt {}",
                    safe_path(&relative),
                    safe_path(receipt)
                ),
            ));
        }

        if let Some(previous) = self.input_identities.get(&acquired.identity) {
            return Err(CliError::rustdoc_content(
                fragment.source(),
                location.line,
                location.column,
                format!(
                    "include {logical_path:?} aliases already acquired Rustdoc input {previous:?} by file identity"
                ),
            ));
        }
        self.input_aliases.insert(alias, logical_path.clone());
        self.input_identities
            .insert(Arc::clone(&acquired.identity), logical_path.clone());
        self.inputs.insert(
            logical_path.clone(),
            GeneratedInput {
                logical_path: logical_path.clone(),
                requested_path: acquired.requested.clone(),
                path: acquired.canonical.clone(),
                identity: Arc::clone(&acquired.identity),
                sha256: acquired.sha256.clone(),
            },
        );
        self.acquired_inputs
            .insert(logical_path.clone(), Arc::clone(&acquired));
        Ok(LoadedInclude {
            logical_path,
            acquired,
        })
    }

    fn charge_staged_output(
        &mut self,
        bytes: usize,
        diagnostic_path: &Path,
        location: MarkdownFenceLocation,
    ) -> Result<(), CliError> {
        let bytes = u64::try_from(bytes).map_err(|_| {
            CliError::rustdoc_content(
                diagnostic_path,
                location.line,
                location.column,
                "generated fragment size does not fit u64",
            )
        })?;
        self.staged_bytes.try_add(bytes).map_err(|error| {
            CliError::rustdoc_content(
                diagnostic_path,
                location.line,
                location.column,
                error.to_string(),
            )
        })
    }
}

fn include_acquisition_error(
    fragment: &Fragment,
    relative: &Path,
    location: MarkdownFenceLocation,
    error: CliError,
) -> CliError {
    let is_content_input_error = match &error {
        CliError::Input { error, .. } => matches!(
            error.as_ref(),
            InputReadError::NotFound { .. }
                | InputReadError::LimitExceeded { .. }
                | InputReadError::InvalidUtf8 { .. }
        ),
        CliError::InvalidInput(_) => true,
        _ => false,
    };
    if is_content_input_error {
        CliError::rustdoc_content(
            fragment.source(),
            location.line,
            location.column,
            format!("failed to read include {}: {error}", safe_path(relative)),
        )
    } else {
        CliError::rustdoc_input(fragment.source(), location.line, location.column, error)
    }
}

fn rustdoc_render_error(
    error: CliError,
    diagnostic_path: &Path,
    location: MarkdownFenceLocation,
    context: String,
) -> CliError {
    if let CliError::Render(render) = &error
        && matches!(
            render.as_ref(),
            merman::RenderError::Cancelled(_)
                | merman::RenderError::RuntimePolicy(_)
                | merman::RenderError::ResourceLimitExceeded(_)
        )
    {
        return error;
    }
    CliError::rustdoc_content(
        diagnostic_path,
        location.line,
        location.column,
        format!("{context}: {error}"),
    )
}

struct LoadedInclude {
    logical_path: String,
    acquired: Arc<config::AcquiredText>,
}

enum DiagramSource<'a> {
    Snapshot {
        logical_path: &'a str,
        acquired: &'a config::AcquiredText,
    },
    Fence {
        logical_path: &'a str,
        text: &'a str,
    },
}

fn validate_include_path(path: &str) -> Result<PathBuf, String> {
    if path.trim().is_empty() {
        return Err("include_mmd! path must not be empty".to_string());
    }
    if path.contains('\\') {
        return Err("include_mmd! path must use portable '/' separators".to_string());
    }
    let path = Path::new(path);
    if path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::Prefix(_) | Component::RootDir | Component::ParentDir
            )
        })
    {
        return Err("include_mmd! path must remain relative to the configuration root".to_string());
    }
    config::validate_portable_logical_path(
        path.to_str()
            .ok_or_else(|| "include_mmd! path must be portable UTF-8".to_string())?,
    )
    .map_err(|reason| format!("include_mmd! path {reason}"))?;
    let supported = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| matches!(extension, "mmd" | "mermaid"));
    if !supported {
        return Err("include_mmd! path must end in .mmd or .mermaid".to_string());
    }
    Ok(path.to_path_buf())
}

fn stable_base_id(logical_path: &str, source_hash: &str, occurrence: u64) -> String {
    let path_hash = super::sha256_hex(logical_path.as_bytes());
    format!(
        "merman-rustdoc-{}-{}-{occurrence}",
        &path_hash[..16],
        &source_hash[..16]
    )
}

fn source_preview(source: &str) -> String {
    const MAX_SCAN_BYTES: usize = 1024;
    const MAX_PREVIEW_CHARS: usize = 80;

    let mut prefix_end = source.len().min(MAX_SCAN_BYTES);
    while prefix_end > 0 && !source.is_char_boundary(prefix_end) {
        prefix_end -= 1;
    }
    let prefix = &source[..prefix_end];
    let Some(start) = prefix.find(|character: char| !character.is_whitespace()) else {
        return if source.len() > prefix_end {
            "...".to_string()
        } else {
            "<empty>".to_string()
        };
    };

    let rest = &prefix[start..];
    let line_end = rest.find(['\r', '\n']);
    let line = match line_end {
        Some(end) => &rest[..end],
        None => rest,
    };
    let mut chars = line.chars();
    let truncated: String = chars.by_ref().take(MAX_PREVIEW_CHARS).collect();
    let has_more_in_line =
        chars.next().is_some() || (line_end.is_none() && source.len() > prefix_end);
    if has_more_in_line {
        format!("{}...", truncated.trim_end())
    } else {
        truncated.trim_end().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::ResolvedResourcePolicy;
    use std::fs;

    fn resources() -> ResolvedResourcePolicy {
        ResolvedResourcePolicy::for_profile(merman::model::resources::CLI_DEFAULT_RESOURCE_PROFILE)
    }

    fn stderr() -> SharedWriter {
        SharedWriter::new(Vec::<u8>::new())
    }

    fn load_config(path: &Path, resources: &ResolvedResourcePolicy) -> Result<Config, CliError> {
        config::load(path, resources, &OperationControl::new())
    }

    fn generate_test(
        config: &Config,
        resources: &ResolvedResourcePolicy,
        stderr: &SharedWriter,
    ) -> Result<GeneratedRustdocBundle, CliError> {
        generate(config, resources, &OperationControl::new(), stderr, 1)
    }

    fn verify_input_snapshots_test(
        config: &Config,
        bundle: &GeneratedRustdocBundle,
        resources: &ResolvedResourcePolicy,
    ) -> Result<(), CliError> {
        verify_input_snapshots(config, bundle, resources, &OperationControl::new())
    }

    fn write_config(root: &Path, source: &str, display: &str) -> Config {
        fs::write(root.join("source.md"), source).unwrap();
        fs::write(
            root.join("merman-rustdoc.toml"),
            format!(
                "schema = 1\n\n[[fragments]]\nid = \"api\"\nsource = \"source.md\"\nsource_display = \"{display}\"\n"
            ),
        )
        .unwrap();
        load_config(&root.join("merman-rustdoc.toml"), &resources()).unwrap()
    }

    #[test]
    fn preserves_markdown_bytes_and_renders_fences_and_includes() {
        let root = tempfile::tempdir().unwrap();
        fs::write(
            root.path().join("included.mmd"),
            "sequenceDiagram\nA->>B: Included\n",
        )
        .unwrap();
        let source = concat!(
            "# API\r\n\r\n",
            "Before.\r\n\r\n",
            "```mermaid\r\nflowchart LR\r\nA-->B\r\n```\r\n\r\n",
            "include_mmd!(\"included.mmd\")\r\n\r\nAfter.\r\n",
        );
        let config = write_config(root.path(), source, "details");

        let first = generate_test(&config, &resources(), &stderr()).unwrap();
        let second = generate_test(&config, &resources(), &stderr()).unwrap();
        let output = std::str::from_utf8(first.fragments()[0].bytes()).unwrap();

        assert_eq!(first.fragments()[0].bytes(), second.fragments()[0].bytes());
        assert_eq!(first.diagrams(), 2);
        assert!(output.starts_with("# API\r\n\r\nBefore.\r\n\r\n\n\n<div"));
        assert!(output.ends_with("\r\n\r\nAfter.\r\n"));
        assert_eq!(output.matches("data-merman-rustdoc=\"true\"").count(), 2);
        assert!(output.contains("Mermaid source"));
        assert!(!output.contains("```mermaid"));
        assert!(!output.contains("include_mmd!"));
        assert_eq!(first.inputs().len(), 2);
    }

    #[test]
    fn comments_and_indented_examples_do_not_read_missing_includes() {
        let root = tempfile::tempdir().unwrap();
        let source = concat!(
            "<!--\ninclude_mmd!(\"missing-comment.mmd\")\n-->\n\n",
            "    include_mmd!(\"missing-example.mmd\")\n\n",
            "    ```mermaid\n    invalid-example\n    ```\n",
        );
        let config = write_config(root.path(), source, "hide");
        let generated = generate_test(&config, &resources(), &stderr()).unwrap();
        assert_eq!(generated.diagrams(), 0);
        assert_eq!(generated.inputs().len(), 1);
        assert_eq!(generated.fragments()[0].bytes(), source.as_bytes());
    }

    #[test]
    fn lazy_include_continuations_report_a_source_location_before_file_access() {
        let root = tempfile::tempdir().unwrap();
        let config = write_config(
            root.path(),
            "> before\ninclude_mmd!(\"missing.mmd\")\n",
            "hide",
        );
        let error = generate_test(&config, &resources(), &stderr())
            .unwrap_err()
            .to_string();
        assert!(error.contains("line 2, column 1"), "{error}");
        assert!(error.contains("explicit container prefix"), "{error}");
    }

    #[test]
    fn container_prefixes_are_included_in_the_exact_staged_output_budget() {
        let root = tempfile::tempdir().unwrap();
        let config = write_config(
            root.path(),
            "> ```mermaid\n> flowchart LR\n> A-->B\n> ```\n> **After**\n",
            "hide",
        );
        let generated = generate_test(&config, &resources(), &stderr()).unwrap();
        let exact = generated.fragments()[0].bytes().len() as u64;
        let mut exact_policy = resources();
        exact_policy
            .apply_override("max_staged_bytes", exact)
            .unwrap();
        let accepted = generate_test(&config, &exact_policy, &stderr()).unwrap();
        assert_eq!(
            accepted.fragments()[0].bytes(),
            generated.fragments()[0].bytes()
        );
        let mut insufficient = resources();
        insufficient
            .apply_override("max_staged_bytes", exact - 1)
            .unwrap();
        let error = generate_test(&config, &insufficient, &stderr()).unwrap_err();
        assert!(error.to_string().contains("max_staged_bytes"), "{error}");
    }

    #[test]
    fn unique_diagram_svg_cache_stops_at_the_first_aggregate_overflow() {
        use crate::resources::ResourceLedgerError;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mut policy = resources();
        let svg = "<svg/>";
        let svg_bytes = u64::try_from(svg.len()).unwrap();
        policy
            .apply_override("max_staged_bytes", 2 * svg_bytes)
            .unwrap();
        let tasks: Vec<_> = (0..3)
            .flat_map(|unique_index| {
                [RustdocTheme::Light, RustdocTheme::Dark].map(|theme| UniqueRenderTask {
                    unique_index,
                    theme,
                })
            })
            .collect();
        let rendered = AtomicUsize::new(0);
        let error = collect_rendered_svgs(&tasks, &policy, 1, |_, cache_bytes| {
            rendered.fetch_add(1, Ordering::Relaxed);
            retain_cached_svg(cache_bytes, svg.to_string()).map(Ok)
        })
        .unwrap_err();

        assert_eq!(rendered.load(Ordering::Relaxed), 3);
        assert!(matches!(
            error,
            CliError::Resource(source)
                if matches!(
                    *source,
                    ResourceLedgerError::LimitExceeded {
                        limit: "max_staged_bytes",
                        actual,
                        max,
                        ..
                    } if actual == 3 * svg_bytes && max == 2 * svg_bytes
                )
        ));
    }

    #[test]
    fn cancellation_stops_markdown_admission() {
        let root = tempfile::tempdir().unwrap();
        let config = write_config(root.path(), "include_mmd!(\"missing.mmd\")\n", "hide");
        let control = OperationControl::new();
        control.cancel();
        let error = generate(&config, &resources(), &control, &stderr(), 1).unwrap_err();
        assert!(error.as_cancelled().is_some(), "{error}");
    }

    #[test]
    fn rustdoc_svg_cancellation_stops_at_shared_admission() {
        let control = OperationControl::new();
        let renderers = crate::render::prepare_rustdoc_renderers(&resources(), &control).unwrap();
        control.cancel();

        let error = crate::render::execute_rustdoc_svg_raw(
            &renderers.light,
            &static_inline_pipeline("cancelled"),
            "not a diagram",
            &control,
            &stderr(),
            std::convert::identity,
        )
        .unwrap_err();
        assert!(
            matches!(
                error.as_cancelled(),
                Some(merman::OperationCancelled {
                    phase: merman::OperationPhase::Admission,
                    reason: merman::CancelReason::Requested,
                })
            ),
            "{error}"
        );
    }

    #[test]
    fn repeated_declared_sources_share_one_acquired_snapshot() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("shared.mmd"), "flowchart LR\nA-->B\n").unwrap();
        fs::write(
            root.path().join("merman-rustdoc.toml"),
            concat!(
                "schema = 1\n",
                "[[fragments]]\nid = \"one\"\nsource = \"shared.mmd\"\n",
                "[[fragments]]\nid = \"two\"\nsource = \"shared.mmd\"\n",
            ),
        )
        .unwrap();

        let config = load_config(&root.path().join("merman-rustdoc.toml"), &resources()).unwrap();

        assert!(Arc::ptr_eq(
            config.fragments()[0].acquired(),
            config.fragments()[1].acquired()
        ));
    }

    #[test]
    fn includes_reuse_all_declared_source_snapshots_before_rendering() {
        let root = tempfile::tempdir().unwrap();
        fs::write(
            root.path().join("wrapper.md"),
            "include_mmd!(\"shared.mmd\")\n\ninclude_mmd!(\"shared.mmd\")\n",
        )
        .unwrap();
        let source = "flowchart LR\r\nOld-->Graph\r\n";
        fs::write(root.path().join("shared.mmd"), source).unwrap();
        fs::write(
            root.path().join("merman-rustdoc.toml"),
            concat!(
                "schema = 1\n",
                "[[fragments]]\nid = \"wrapper\"\nsource = \"wrapper.md\"\n",
                "source_display = \"details\"\n",
                "[[fragments]]\nid = \"shared\"\nsource = \"shared.mmd\"\n",
                "[[fragments]]\nid = \"shared-again\"\nsource = \"shared.mmd\"\n",
                "source_display = \"details\"\n",
            ),
        )
        .unwrap();
        let config = load_config(&root.path().join("merman-rustdoc.toml"), &resources()).unwrap();
        fs::write(root.path().join("shared.mmd"), "not-a-diagram\n").unwrap();

        let bundle = generate_test(&config, &resources(), &stderr()).unwrap();

        assert_eq!(bundle.diagrams(), 4);
        assert_eq!(bundle.inputs().len(), 2);
        assert_eq!(bundle.fragments().len(), 3);
        let source_hash = super::super::sha256_hex(source.as_bytes());
        for (fragment, (occurrences, show_source)) in
            bundle
                .fragments()
                .iter()
                .zip([(0..2, true), (2..3, false), (3..4, true)])
        {
            let output = std::str::from_utf8(fragment.bytes()).unwrap();
            assert!(output.contains("Old"), "{output}");
            assert!(!output.contains("not-a-diagram"), "{output}");
            assert_eq!(
                output.contains("class=\"merman-rustdoc-source\""),
                show_source
            );
            if show_source {
                assert!(output.contains("flowchart LR&#13;&#10;Old--&gt;Graph&#13;&#10;"));
            }
            let mut rest = output;
            for occurrence in occurrences {
                let base_id = stable_base_id("shared.mmd", &source_hash, occurrence);
                rest = rest
                    .split_once(&format!("<div id=\"{base_id}-wrapper\""))
                    .unwrap_or_else(|| panic!("missing {base_id}-wrapper in {output}"))
                    .1;
            }
        }
        let error = verify_input_snapshots_test(&config, &bundle, &resources()).unwrap_err();
        assert_eq!(error.exit_code(), std::process::ExitCode::from(3));
        assert!(error.to_string().contains("changed after generation"));
    }

    #[test]
    fn include_file_identity_aliases_are_rejected_independently_of_fragment_order() {
        let root = tempfile::tempdir().unwrap();
        fs::write(
            root.path().join("wrapper.md"),
            "include_mmd!(\"alias.mmd\")\n",
        )
        .unwrap();
        fs::write(root.path().join("declared.mmd"), "flowchart LR\nA-->B\n").unwrap();
        fs::hard_link(
            root.path().join("declared.mmd"),
            root.path().join("alias.mmd"),
        )
        .unwrap();
        fs::write(
            root.path().join("merman-rustdoc.toml"),
            concat!(
                "schema = 1\n",
                "[[fragments]]\nid = \"wrapper\"\nsource = \"wrapper.md\"\n",
                "[[fragments]]\nid = \"declared\"\nsource = \"declared.mmd\"\n",
            ),
        )
        .unwrap();
        let config = load_config(&root.path().join("merman-rustdoc.toml"), &resources()).unwrap();

        let error = generate_test(&config, &resources(), &stderr()).unwrap_err();

        assert!(
            error.to_string().contains("aliases already acquired"),
            "{error}"
        );
        assert!(error.to_string().contains("file identity"), "{error}");
    }

    #[test]
    fn include_content_and_operational_failures_keep_distinct_exit_codes() {
        let missing = tempfile::tempdir().unwrap();
        let config = write_config(missing.path(), "include_mmd!(\"missing.mmd\")\n", "hide");
        let error = generate_test(&config, &resources(), &stderr()).unwrap_err();
        assert_eq!(error.exit_code(), std::process::ExitCode::from(1));

        let non_regular = tempfile::tempdir().unwrap();
        fs::create_dir(non_regular.path().join("directory.mmd")).unwrap();
        let config = write_config(
            non_regular.path(),
            "include_mmd!(\"directory.mmd\")\n",
            "hide",
        );
        let error = generate_test(&config, &resources(), &stderr()).unwrap_err();
        assert_eq!(error.exit_code(), std::process::ExitCode::from(3));
        assert!(error.to_string().contains("not a regular file"), "{error}");
    }

    #[test]
    fn same_bytes_at_distinct_paths_keep_separate_ids_and_input_charges() {
        let root = tempfile::tempdir().unwrap();
        let markdown = "include_mmd!(\"included.mermaid\")\n";
        let diagram = "flowchart LR\nA-->B\n";
        fs::write(root.path().join("source.md"), markdown).unwrap();
        fs::write(root.path().join("declared.mmd"), diagram).unwrap();
        fs::write(root.path().join("included.mermaid"), diagram).unwrap();
        fs::write(
            root.path().join("merman-rustdoc.toml"),
            concat!(
                "schema = 1\n",
                "[[fragments]]\nid = \"declared\"\nsource = \"declared.mmd\"\n",
                "[[fragments]]\nid = \"api\"\nsource = \"source.md\"\n",
            ),
        )
        .unwrap();
        let exact_input_bytes = (markdown.len() + 2 * diagram.len()) as u64;
        let mut limited = resources();
        limited
            .apply_override("max_rustdoc_input_bytes", exact_input_bytes)
            .unwrap();
        let config = load_config(&root.path().join("merman-rustdoc.toml"), &limited).unwrap();
        let bundle = generate_test(&config, &limited, &stderr()).unwrap();
        assert_eq!(bundle.diagrams(), 2);
        assert_eq!(bundle.fragments().len(), 2);
        assert_eq!(bundle.inputs().len(), 3);
        let source_hash = super::super::sha256_hex(diagram.as_bytes());
        for (fragment, logical_path) in bundle
            .fragments()
            .iter()
            .zip(["declared.mmd", "included.mermaid"])
        {
            let base_id = stable_base_id(logical_path, &source_hash, 0);
            let output = std::str::from_utf8(fragment.bytes()).unwrap();
            assert!(output.contains(&format!("<div id=\"{base_id}-wrapper\"")));
        }

        limited
            .apply_override("max_rustdoc_input_bytes", exact_input_bytes - 1)
            .unwrap();
        let error = generate_test(&config, &limited, &stderr()).unwrap_err();

        assert!(error.to_string().contains("max_rustdoc_input_bytes"));
        assert_eq!(error.exit_code(), std::process::ExitCode::from(1));
    }

    #[test]
    fn snapshot_verification_covers_config_sources_and_includes() {
        for changed in ["config", "source", "include"] {
            let root = tempfile::tempdir().unwrap();
            fs::write(
                root.path().join("source.md"),
                "include_mmd!(\"included.mmd\")\n",
            )
            .unwrap();
            fs::write(root.path().join("included.mmd"), "flowchart LR\nA-->B\n").unwrap();
            fs::write(
                root.path().join("merman-rustdoc.toml"),
                "schema = 1\n[[fragments]]\nid = \"api\"\nsource = \"source.md\"\n",
            )
            .unwrap();
            let config =
                load_config(&root.path().join("merman-rustdoc.toml"), &resources()).unwrap();
            let bundle = generate_test(&config, &resources(), &stderr()).unwrap();
            verify_input_snapshots_test(&config, &bundle, &resources()).unwrap();

            let path = match changed {
                "config" => root.path().join("merman-rustdoc.toml"),
                "source" => root.path().join("source.md"),
                "include" => root.path().join("included.mmd"),
                _ => unreachable!(),
            };
            fs::write(path, format!("changed-{changed}\n")).unwrap();

            let error = verify_input_snapshots_test(&config, &bundle, &resources()).unwrap_err();
            assert_eq!(
                error.exit_code(),
                std::process::ExitCode::from(3),
                "{changed}: {error}"
            );
            assert!(
                error.to_string().contains("changed after generation"),
                "{changed}: {error}"
            );
        }
    }

    #[test]
    fn commit_point_classifies_missing_and_oversized_inputs_as_operational_errors() {
        for change_config in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let config_path = root.path().join("merman-rustdoc.toml");
            let source_path = root.path().join("source.mmd");
            fs::write(
                &config_path,
                "schema = 1\n[[fragments]]\nid = \"api\"\nsource = \"source.mmd\"\n",
            )
            .unwrap();
            fs::write(&source_path, "flowchart LR\nA-->B\n").unwrap();
            let mut resources = resources();
            resources.apply_override("max_source_bytes", 128).unwrap();
            let config = load_config(&config_path, &resources).unwrap();
            let bundle = generate_test(&config, &resources, &stderr()).unwrap();

            let control = OperationControl::new();
            control.cancel();
            let error = verify_input_snapshots(&config, &bundle, &resources, &control).unwrap_err();
            assert_eq!(error.exit_code(), std::process::ExitCode::from(130));
            let control = OperationControl::new().with_deadline(std::time::Duration::ZERO);
            let error = verify_input_snapshots(&config, &bundle, &resources, &control).unwrap_err();
            assert!(
                error
                    .as_cancelled()
                    .is_some_and(|error| error.reason == merman::CancelReason::DeadlineExceeded)
            );

            let (path, reason) = if change_config {
                fs::remove_file(&config_path).unwrap();
                (&config_path, "doesn't exist")
            } else {
                fs::write(&source_path, vec![b'x'; 129]).unwrap();
                (&source_path, "max_source_bytes")
            };
            let error = verify_input_snapshots_test(&config, &bundle, &resources).unwrap_err();
            assert_eq!(
                error.exit_code(),
                std::process::ExitCode::from(3),
                "{error}"
            );
            let diagnostic = error.to_string();
            assert!(
                diagnostic.contains(path.file_name().unwrap().to_str().unwrap())
                    && diagnostic.contains(reason),
                "{diagnostic}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn snapshot_verification_rejects_a_fifo_without_waiting_for_a_writer() {
        let root = tempfile::tempdir().unwrap();
        let config_path = root.path().join("merman-rustdoc.toml");
        let source = root.path().join("source.mmd");
        fs::write(
            &config_path,
            "schema = 1\n[[fragments]]\nid = \"api\"\nsource = \"source.mmd\"\n",
        )
        .unwrap();
        fs::write(&source, "flowchart LR\nA-->B\n").unwrap();
        let resources = resources();
        let config = load_config(&config_path, &resources).unwrap();
        let bundle = generate_test(&config, &resources, &stderr()).unwrap();
        fs::remove_file(&source).unwrap();
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&source)
                .status()
                .unwrap()
                .success()
        );

        let (sender, receiver) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let error = verify_input_snapshots_test(&config, &bundle, &resources).unwrap_err();
            sender.send((error.exit_code(), error.to_string())).unwrap();
        });
        let (code, message) = receiver
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("FIFO must not block verification");
        worker.join().unwrap();
        assert_eq!(code, std::process::ExitCode::from(3), "{message}");
        assert!(
            message.contains("source.mmd") && message.contains("regular file"),
            "{message}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn snapshot_verification_rejects_logical_symlink_retargeting() {
        use std::os::unix::fs::symlink;

        for changed in ["config", "source", "include"] {
            let root = tempfile::tempdir().unwrap();
            let config_text = "schema = 1\n[[fragments]]\nid = \"api\"\nsource = \"source.md\"\n";
            let source_text = if changed == "include" {
                "include_mmd!(\"included.mmd\")\n"
            } else {
                "flowchart LR\nA-->B\n"
            };

            fs::write(root.path().join("config-a.toml"), config_text).unwrap();
            fs::write(root.path().join("config-b.toml"), config_text).unwrap();
            fs::write(root.path().join("source-a.md"), source_text).unwrap();
            fs::write(root.path().join("source-b.md"), source_text).unwrap();
            fs::write(root.path().join("include-a.mmd"), "flowchart LR\nA-->B\n").unwrap();
            fs::write(root.path().join("include-b.mmd"), "flowchart LR\nA-->B\n").unwrap();

            symlink("config-a.toml", root.path().join("merman-rustdoc.toml")).unwrap();
            symlink("source-a.md", root.path().join("source.md")).unwrap();
            symlink("include-a.mmd", root.path().join("included.mmd")).unwrap();

            let config =
                load_config(&root.path().join("merman-rustdoc.toml"), &resources()).unwrap();
            let bundle = generate_test(&config, &resources(), &stderr()).unwrap();

            let (link, replacement) = match changed {
                "config" => ("merman-rustdoc.toml", "config-b.toml"),
                "source" => ("source.md", "source-b.md"),
                "include" => ("included.mmd", "include-b.mmd"),
                _ => unreachable!(),
            };
            fs::remove_file(root.path().join(link)).unwrap();
            symlink(replacement, root.path().join(link)).unwrap();

            let error = verify_input_snapshots_test(&config, &bundle, &resources()).unwrap_err();
            assert_eq!(
                error.exit_code(),
                std::process::ExitCode::from(3),
                "{changed}: {error}"
            );
            assert!(
                error.to_string().contains("changed after generation"),
                "{changed}: {error}"
            );
        }
    }

    #[test]
    fn same_source_occurrence_changes_only_repeated_source_ids() {
        let root = tempfile::tempdir().unwrap();
        let repeated = "```mermaid\nflowchart LR\nA-->B\n```\n";
        let config = write_config(root.path(), &format!("{repeated}{repeated}"), "hide");
        let bundle = generate_test(&config, &resources(), &stderr()).unwrap();
        let output = std::str::from_utf8(bundle.fragments()[0].bytes()).unwrap();

        assert!(output.contains("-0-wrapper"));
        assert!(output.contains("-1-wrapper"));
    }

    #[test]
    fn staged_output_budget_counts_each_repeated_diagram_before_append() {
        let diagram = "```mermaid\nflowchart LR\nA-->B\n```\n";
        let single_root = tempfile::tempdir().unwrap();
        let single_config = write_config(single_root.path(), diagram, "hide");
        let single = generate_test(&single_config, &resources(), &stderr()).unwrap();
        let single_bytes = u64::try_from(single.fragments()[0].bytes().len()).unwrap();

        let repeated_root = tempfile::tempdir().unwrap();
        let repeated_config =
            write_config(repeated_root.path(), &format!("{diagram}{diagram}"), "hide");
        let mut limited = resources();
        limited
            .apply_override("max_staged_bytes", single_bytes)
            .unwrap();

        let error = generate_test(&repeated_config, &limited, &stderr()).unwrap_err();

        assert!(error.to_string().contains("max_staged_bytes"), "{error}");
    }

    #[test]
    fn raw_mermaid_source_generates_one_static_fragment() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("diagram.mmd"), "flowchart LR\nA-->B\n").unwrap();
        fs::write(
            root.path().join("merman-rustdoc.toml"),
            "schema = 1\n[[fragments]]\nid = \"diagram\"\nsource = \"diagram.mmd\"\n",
        )
        .unwrap();
        let config = load_config(&root.path().join("merman-rustdoc.toml"), &resources()).unwrap();

        let bundle = generate_test(&config, &resources(), &stderr()).unwrap();

        assert_eq!(bundle.diagrams(), 1);
        let output = std::str::from_utf8(bundle.fragments()[0].bytes()).unwrap();
        assert!(output.contains("<svg"));
        assert!(!output.contains("```"));
    }

    #[test]
    fn markdown_without_diagrams_is_preserved_exactly() {
        let root = tempfile::tempdir().unwrap();
        let source = "# API\r\n\r\nPlain `include_mmd!(\"ignored.mmd\")` prose.\r\n";
        let config = write_config(root.path(), source, "hide");

        let bundle = generate_test(&config, &resources(), &stderr()).unwrap();

        assert_eq!(bundle.diagrams(), 0);
        assert_eq!(bundle.fragments()[0].bytes(), source.as_bytes());
    }

    #[test]
    fn inserting_an_unrelated_diagram_does_not_churn_existing_ids() {
        let root = tempfile::tempdir().unwrap();
        let target = "flowchart LR\nTarget-->Stable\n";
        let original = format!("```mermaid\n{target}```\n");
        let config = write_config(root.path(), &original, "hide");
        let first = generate_test(&config, &resources(), &stderr()).unwrap();
        let expected = stable_base_id("source.md", &super::super::sha256_hex(target.as_bytes()), 0);
        assert!(
            std::str::from_utf8(first.fragments()[0].bytes())
                .unwrap()
                .contains(&format!("{expected}-wrapper"))
        );

        let changed = format!(
            "```mermaid\nsequenceDiagram\nA->>B: Unrelated\n```\n\n```mermaid\n{target}```\n"
        );
        let config = write_config(root.path(), &changed, "hide");
        let second = generate_test(&config, &resources(), &stderr()).unwrap();

        assert!(
            std::str::from_utf8(second.fragments()[0].bytes())
                .unwrap()
                .contains(&format!("{expected}-wrapper"))
        );
    }

    #[test]
    fn available_layout_capabilities_render_in_rustdoc_mode() {
        let root = tempfile::tempdir().unwrap();
        let source = concat!(
            "```mermaid\n",
            "architecture-beta\n  group api(cloud)[API]\n  service server(server)[Server] in api\n",
            "```\n",
            "```mermaid\nflowchart TD\n  A --> B\n```\n",
        );
        let config = write_config(root.path(), source, "hide");

        let bundle = generate_test(&config, &resources(), &stderr()).unwrap();
        let output = std::str::from_utf8(bundle.fragments()[0].bytes()).unwrap();

        assert_eq!(bundle.diagrams(), 2);
        assert_eq!(output.matches("data-merman-rustdoc=\"true\"").count(), 2);
        assert!(!output.contains("<template"), "{output}");
        assert!(!output.contains("<foreignObject"), "{output}");
    }

    #[test]
    #[cfg(feature = "math")]
    fn explicit_math_capability_renders_in_rustdoc_mode() {
        let root = tempfile::tempdir().unwrap();
        let config = write_config(
            root.path(),
            "```mermaid\nflowchart TD\n  A[\"$$x^2$$\"] --> B\n```\n",
            "hide",
        );

        let bundle = generate_test(&config, &resources(), &stderr()).unwrap();
        let output = std::str::from_utf8(bundle.fragments()[0].bytes()).unwrap();

        assert_eq!(bundle.diagrams(), 1);
        assert_eq!(output.matches("data-merman-rustdoc=\"true\"").count(), 1);
        assert!(!output.contains("$$x^2$$"));
        assert!(!output.contains("<template"), "{output}");
        assert!(!output.contains("<foreignObject"), "{output}");
        assert!(output.contains("merman-prepared-math-native"), "{output}");
    }

    #[test]
    #[cfg(not(feature = "math"))]
    fn math_without_explicit_capability_reports_the_rustdoc_source_error() {
        let root = tempfile::tempdir().unwrap();
        let config = write_config(
            root.path(),
            "```mermaid\nflowchart TD\n  A[\"$$x^2$$\"] --> B\n```\n",
            "hide",
        );

        let error = generate_test(&config, &resources(), &stderr()).unwrap_err();

        assert!(
            matches!(&error, CliError::ChartFailures(charts) if
                matches!(charts.as_slice(), [CliError::RustdocChart { index: 1, .. }])
            ),
            "{error}"
        );
        assert!(
            error.to_string().contains("lacks capability `math`"),
            "{error}"
        );
    }

    #[test]
    fn readable_fallback_preserves_html_label_text_before_strict_sanitizing() {
        let root = tempfile::tempdir().unwrap();
        let config = write_config(
            root.path(),
            "```mermaid\nflowchart LR\nA[\"HTML label café\"] --> B\n```\n",
            "hide",
        );

        let bundle = generate_test(&config, &resources(), &stderr()).unwrap();
        let output = std::str::from_utf8(bundle.fragments()[0].bytes()).unwrap();

        let document = roxmltree::Document::parse(output.trim()).expect("valid generated fragment");
        for theme in ["light", "dark"] {
            let variant = document
                .descendants()
                .find(|node| node.attribute("data-merman-rustdoc-theme") == Some(theme))
                .unwrap();
            let label = variant
                .descendants()
                .filter(|node| node.has_tag_name("text"))
                .filter_map(|node| node.text())
                .flat_map(str::split_whitespace)
                .collect::<Vec<_>>()
                .join(" ");
            assert!(label.contains("HTML label café"), "{theme}: {label}");
        }
        assert!(!output.contains("<foreignObject"));
    }

    #[test]
    fn complete_c4_person_output_keeps_unified_vector_shape() {
        let root = tempfile::tempdir().unwrap();
        let config = write_config(
            root.path(),
            "```mermaid\nC4Context\nPerson(customer, \"Customer\")\n```\n",
            "hide",
        );

        let bundle = generate_test(&config, &resources(), &stderr()).unwrap();
        let output = std::str::from_utf8(bundle.fragments()[0].bytes()).unwrap();

        assert!(
            output.contains(r#"class="node c4-shape c4-person""#),
            "{output}"
        );
        assert!(output.contains("<circle"), "{output}");
        assert!(!output.contains("data:image/png;base64,"), "{output}");
        assert_eq!(output.matches("data-merman-rustdoc=\"true\"").count(), 1);
    }

    #[test]
    fn sequence_marker_selectors_follow_rebased_terminal_ids() {
        let root = tempfile::tempdir().unwrap();
        let config = write_config(
            root.path(),
            "```mermaid\nsequenceDiagram\nA->>B: Message\n```\n",
            "hide",
        );

        let bundle = generate_test(&config, &resources(), &stderr()).unwrap();
        let output = std::str::from_utf8(bundle.fragments()[0].bytes()).unwrap();

        let document = roxmltree::Document::parse(output.trim()).expect("valid generated fragment");
        let markers = document
            .descendants()
            .filter(|node| node.has_tag_name("marker"))
            .filter_map(|node| node.attribute("id"))
            .filter(|id| id.ends_with("-arrowhead"))
            .collect::<Vec<_>>();
        assert!(!markers.is_empty(), "{output}");
        for marker in markers {
            assert!(marker.starts_with("merman-rustdoc-"), "{marker}");
            assert!(
                output.contains(&format!("[id=&quot;{marker}&quot;]")),
                "{output}"
            );
        }
        assert!(
            !output.contains("[id=&quot;merman-arrowhead&quot;]"),
            "{output}"
        );
    }

    #[test]
    fn resource_limits_and_render_failures_report_source_locations() {
        let root = tempfile::tempdir().unwrap();
        let source = concat!(
            "# API\n\n",
            "```mermaid\nflowchart LR\nA-->B\n```\n",
            "  ```mermaid\nflowchart LR\nB-->C\n  ```\n",
        );
        let config = write_config(root.path(), source, "hide");
        let mut limited = resources();
        limited.apply_override("max_markdown_charts", 1).unwrap();

        let error = generate_test(&config, &limited, &stderr()).unwrap_err();
        let error = error.to_string();
        assert!(error.contains("line 7, column 3"), "{error}");
        assert!(error.contains("max_markdown_charts"), "{error}");

        let invalid = write_config(
            root.path(),
            "before\n\n ```mermaid\nnot-a-diagram\n ```\n",
            "hide",
        );
        let error = generate_test(&invalid, &resources(), &stderr()).unwrap_err();
        let error = error.to_string();
        assert!(error.contains("line 3, column 2"), "{error}");
        assert!(error.contains("not-a-diagram"), "{error}");
    }

    #[test]
    fn markdown_chart_limit_is_scoped_to_each_declared_document() {
        let root = tempfile::tempdir().unwrap();
        for name in ["one.md", "two.md"] {
            fs::write(
                root.path().join(name),
                "```mermaid\nflowchart LR\nA-->B\n```\n",
            )
            .unwrap();
        }
        fs::write(
            root.path().join("merman-rustdoc.toml"),
            concat!(
                "schema = 1\n",
                "[[fragments]]\nid = \"one\"\nsource = \"one.md\"\n",
                "[[fragments]]\nid = \"two\"\nsource = \"two.md\"\n",
            ),
        )
        .unwrap();
        let mut limited = resources();
        limited.apply_override("max_markdown_charts", 1).unwrap();
        let config = load_config(&root.path().join("merman-rustdoc.toml"), &limited).unwrap();

        let bundle = generate_test(&config, &limited, &stderr()).unwrap();

        assert_eq!(bundle.diagrams(), 2);
        assert_eq!(bundle.fragments().len(), 2);
    }

    #[test]
    fn duplicate_sources_deduplicate_rendering_and_match_direct_rebase_bytes() {
        let root = tempfile::tempdir().unwrap();
        let flowchart = "flowchart LR\nA[\"HTML label café\"] --> B\n";
        let sequence = "sequenceDiagram\nA->>B: Message\n";
        fs::write(root.path().join("shared.mmd"), sequence).unwrap();
        let repeated_markdown = format!(
            concat!(
                "```mermaid\n{flowchart}```\n\n",
                "include_mmd!(\"shared.mmd\")\n\n",
                "```mermaid\n{flowchart}```\n\n",
                "include_mmd!(\"shared.mmd\")\n",
            ),
            flowchart = flowchart,
        );
        fs::write(root.path().join("doc.md"), repeated_markdown).unwrap();
        fs::write(
            root.path().join("merman-rustdoc.toml"),
            concat!(
                "schema = 1\n",
                "[[fragments]]\nid = \"doc\"\nsource = \"doc.md\"\n",
                "[[fragments]]\nid = \"raw\"\nsource = \"shared.mmd\"\n",
            ),
        )
        .unwrap();
        let config = load_config(&root.path().join("merman-rustdoc.toml"), &resources()).unwrap();

        let bundle = generate_test(&config, &resources(), &stderr()).unwrap();
        assert_eq!(bundle.diagrams(), 5);
        // Only 2 unique diagram sources (flowchart + sequence) × 2 themes (light + dark) = 4 render tasks.
        assert_eq!(bundle.unique_render_tasks(), 4);

        // Verify post-render rebase produces byte-identical SVGs and assembled HTML
        // to single-pass static_inline_pipeline.
        let control = OperationControl::new();
        let policy = resources();
        let renderers = crate::render::prepare_rustdoc_renderers(&policy, &control).unwrap();
        let flow_hash = super::super::sha256_hex(flowchart.as_bytes());
        let doc_output = std::str::from_utf8(bundle.fragments()[0].bytes()).unwrap();
        for occ in 0..2_u64 {
            let base_id = stable_base_id("doc.md", &flow_hash, occ);
            let direct_light = crate::render::execute_rustdoc_svg_raw(
                &renderers.light,
                &static_inline_pipeline(format!("{base_id}-light")),
                flowchart,
                &control,
                &stderr(),
                std::convert::identity,
            )
            .unwrap();
            let direct_dark = crate::render::execute_rustdoc_svg_raw(
                &renderers.dark,
                &static_inline_pipeline(format!("{base_id}-dark")),
                flowchart,
                &control,
                &stderr(),
                std::convert::identity,
            )
            .unwrap();
            let unrebased_light = crate::render::execute_rustdoc_svg_raw(
                &renderers.light,
                &static_inline_unrebased_pipeline(),
                flowchart,
                &control,
                &stderr(),
                std::convert::identity,
            )
            .unwrap();
            let rebased_light = rebase_static_inline_svg(
                &unrebased_light,
                format!("{base_id}-light"),
                &policy,
                &control,
            )
            .unwrap();
            assert_eq!(rebased_light, direct_light);

            let mut expected_html = String::new();
            write_diagram_html(
                &mut expected_html,
                Some(&format!("{base_id}-wrapper")),
                flowchart,
                SvgVariants::RustdocTheme {
                    light: &direct_light,
                    dark: &direct_dark,
                },
                false,
            )
            .unwrap();
            assert!(
                doc_output.contains(&expected_html),
                "occurrence {occ} assembled HTML diverged from direct pipeline"
            );
        }

        let seq_hash = super::super::sha256_hex(sequence.as_bytes());
        let raw_base_id = stable_base_id("shared.mmd", &seq_hash, 2);
        let direct_seq_light = crate::render::execute_rustdoc_svg_raw(
            &renderers.light,
            &static_inline_pipeline(format!("{raw_base_id}-light")),
            sequence,
            &control,
            &stderr(),
            std::convert::identity,
        )
        .unwrap();
        let direct_seq_dark = crate::render::execute_rustdoc_svg_raw(
            &renderers.dark,
            &static_inline_pipeline(format!("{raw_base_id}-dark")),
            sequence,
            &control,
            &stderr(),
            std::convert::identity,
        )
        .unwrap();
        let mut expected_raw_html = String::new();
        write_diagram_html(
            &mut expected_raw_html,
            Some(&format!("{raw_base_id}-wrapper")),
            sequence,
            SvgVariants::RustdocTheme {
                light: &direct_seq_light,
                dark: &direct_seq_dark,
            },
            false,
        )
        .unwrap();
        let raw_output = std::str::from_utf8(bundle.fragments()[1].bytes()).unwrap();
        assert_eq!(
            raw_output, expected_raw_html,
            "rebased sequenceDiagram fragment diverged from direct pipeline"
        );
    }
}
