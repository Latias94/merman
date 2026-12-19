use super::execute::{ExecutedMetadata, execute_graphical};
use super::prepare::PreparedGraphicalRender;
use crate::error::CliError;
use crate::markdown::{MarkdownChart, MarkdownImage};
use crate::resources::CheckedBytes;
use crate::runtime::SharedWriter;
use merman::OperationControl;
use merman_fs_tx::engine::StageSlot;
use std::sync::Mutex;
#[cfg(feature = "parallel-markdown")]
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};

pub(crate) struct MarkdownRenderContext<'a> {
    renderer: &'a PreparedGraphicalRender,
    control: &'a OperationControl,
    staged_bytes: &'a Mutex<CheckedBytes>,
    stderr: &'a SharedWriter,
    writes_document: bool,
    #[cfg(feature = "parallel-markdown")]
    jobs: usize,
}

impl<'a> MarkdownRenderContext<'a> {
    pub(crate) fn new(
        renderer: &'a PreparedGraphicalRender,
        control: &'a OperationControl,
        staged_bytes: &'a Mutex<CheckedBytes>,
        stderr: &'a SharedWriter,
        writes_document: bool,
        #[cfg(feature = "parallel-markdown")] jobs: usize,
    ) -> Self {
        Self {
            renderer,
            control,
            staged_bytes,
            stderr,
            writes_document,
            #[cfg(feature = "parallel-markdown")]
            jobs,
        }
    }
}

pub(crate) fn render_charts(
    context: &MarkdownRenderContext<'_>,
    charts: &[MarkdownChart<'_>],
    slots: Vec<StageSlot>,
    urls: Vec<String>,
) -> Result<Vec<MarkdownImage>, CliError> {
    debug_assert_eq!(charts.len(), slots.len());
    debug_assert_eq!(charts.len(), urls.len());

    #[cfg(feature = "parallel-markdown")]
    if charts.len() > 1 && context.jobs > 1 {
        let rendered = try_map_render_jobs(
            context.jobs,
            charts.iter().zip(slots).zip(urls),
            |index, ((chart, slot), url)| {
                Ok(render_chart(context, chart, slot, url, chart_number(index)))
            },
        )?;
        return collect_chart_results(rendered);
    }

    collect_chart_results(charts.iter().zip(slots).zip(urls).enumerate().map(
        |(index, ((chart, slot), url))| {
            render_chart(context, chart, slot, url, chart_number(index))
        },
    ))
}

#[cfg(feature = "parallel-markdown")]
pub(crate) fn try_map_render_jobs<T: Send, R: Send + Sync>(
    jobs: usize,
    items: impl ExactSizeIterator<Item = T>,
    render: impl Fn(usize, T) -> Result<R, CliError> + Sync,
) -> Result<Vec<R>, CliError> {
    let jobs = jobs.min(items.len());
    if jobs < 2 {
        return items
            .enumerate()
            .map(|(index, item)| render(index, item))
            .collect();
    }

    let work: Vec<_> = items
        .map(|item| (Mutex::new(Some(item)), OnceLock::new()))
        .collect();
    let next = AtomicUsize::new(0);
    let failed = OnceLock::new();
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    let stack_bytes = merman::svg::export::RECURSIVE_SVG_BACKEND_STACK_BYTES;
    #[cfg(not(any(feature = "png", feature = "jpeg", feature = "pdf")))]
    let stack_bytes = 8 * 1024 * 1024;

    std::thread::scope(|scope| -> std::io::Result<()> {
        for _ in 0..jobs {
            let mut builder = std::thread::Builder::new();
            if stack_bytes > 0 {
                builder = builder.stack_size(stack_bytes);
            }
            builder.spawn_scoped(scope, || {
                #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
                if stack_bytes > 0 {
                    merman::svg::export::mark_current_thread_has_large_export_stack();
                }
                while failed.get().is_none() {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some((item, completed)) = work.get(index) else {
                        break;
                    };
                    let item = item
                        .lock()
                        .unwrap()
                        .take()
                        .expect("render job claimed once");
                    match render(index, item) {
                        Ok(result) => {
                            let _ = completed.set(result);
                        }
                        Err(error) => {
                            let _ = failed.set(error);
                            break;
                        }
                    }
                }
            })?;
        }
        Ok(())
    })
    .map_err(|error| {
        CliError::InvalidInput(format!("failed to configure Markdown render jobs: {error}"))
    })?;
    if let Some(error) = failed.into_inner() {
        return Err(error);
    }
    Ok(work
        .into_iter()
        .map(|(_, completed)| completed.into_inner().expect("render job completed"))
        .collect())
}

fn collect_chart_results(
    results: impl IntoIterator<Item = Result<MarkdownImage, CliError>>,
) -> Result<Vec<MarkdownImage>, CliError> {
    let mut images = Vec::new();
    let mut errors = Vec::new();
    for result in results {
        match result {
            Ok(image) => images.push(image),
            Err(error) => errors.push(error),
        }
    }
    if errors.is_empty() {
        Ok(images)
    } else {
        Err(CliError::ChartFailures(errors))
    }
}

fn render_chart(
    context: &MarkdownRenderContext<'_>,
    chart: &MarkdownChart<'_>,
    slot: StageSlot,
    url: String,
    chart_index: u64,
) -> Result<MarkdownImage, CliError> {
    let chart_control = context.control.child();
    let rendered = (|| {
        crate::operation::checkpoint(&chart_control, merman::OperationPhase::Layout)?;
        let artifact = execute_graphical(
            context.renderer,
            chart.definition(),
            &chart_control,
            context.stderr,
            Some(chart_index),
            context.writes_document,
        )?;
        crate::operation::checkpoint(&chart_control, merman::OperationPhase::Emit)?;
        let ExecutedMetadata { title, desc } =
            artifact.stage_into(slot, context.staged_bytes, &chart_control)?;
        Ok(MarkdownImage {
            url,
            title,
            alt: desc.unwrap_or_else(|| "diagram".to_string()),
        })
    })();
    rendered.map_err(|error| CliError::markdown_chart(chart_index, chart.location(), error))
}

fn chart_number(index: usize) -> u64 {
    u64::try_from(index).unwrap_or(u64::MAX).saturating_add(1)
}

#[cfg(all(
    test,
    feature = "parallel-markdown",
    feature = "diagram-flowchart",
    any(feature = "layout-dagre", feature = "layout-elk")
))]
mod tests {
    use super::*;
    use crate::render::admission::BackendAdmission;
    use crate::render::prepare::{PreparedGraphicalOutput, PreparedGraphicalSource};
    use crate::resources::{ByteLedgerKind, ResolvedResourcePolicy};
    use merman_fs_tx::engine::{
        ArtifactNamespace, GenerationDialect, GenerationOwner, LockedRecoveredRoot, RelativeTarget,
        TargetGeneration, TransactionEntryPlan, TransactionPlan, TransactionRole,
    };

    #[test]
    fn parallel_render_jobs_cannot_yield_into_another_chart_while_admitted() {
        let policy = ResolvedResourcePolicy::for_profile(
            merman::model::resources::ResourceProfile::UnboundedForTrustedInput,
        );
        let admission = BackendAdmission::for_svg(&policy).unwrap();
        let control = OperationControl::new();
        let simultaneous = std::sync::Barrier::new(2);
        let rendered = try_map_render_jobs(2, 0..8, |index, chart| {
            let permit = admission.acquire_initial_controlled(1, &control)?;
            if index < 2 {
                simultaneous.wait();
            }
            assert!(rayon::yield_now().is_none());
            drop(permit);
            Ok(chart)
        })
        .unwrap();

        assert_eq!(rendered, (0..8).collect::<Vec<_>>());
        assert!(admission.peak_concurrent_permits() >= 2);
    }

    #[test]
    fn trusted_native_markdown_batch_achieves_parallel_concurrency() {
        let policy = ResolvedResourcePolicy::for_profile(
            merman::model::resources::ResourceProfile::TrustedNative,
        );
        let control = OperationControl::new();
        let svg = merman::SvgRequest {
            environment: merman::SvgEnvironment::deterministic()
                .with_resource_policy(policy.render_policy()),
            ..Default::default()
        };
        let configured = crate::config::ConfiguredRenderer {
            renderer: merman::Renderer::new().with_resource_policy(*policy.input_policy()),
            svg,
            requested_svg_profile: Default::default(),
        };
        let renderer = PreparedGraphicalRender {
            implicit_pipeline: true,
            explain_label: None,
            cli_layout: None,
            source: PreparedGraphicalSource::Mermaid(Box::new(configured)),
            pipeline: merman::svg::SvgPipeline::parity(),
            output: PreparedGraphicalOutput::Svg,
            admission: BackendAdmission::for_svg(&policy).expect("default SVG admission"),
            quiet: true,
            #[cfg(feature = "layout-shoal")]
            preview_frame_out: None,
            #[cfg(feature = "native-fonts")]
            font_context: None,
            #[cfg(feature = "native-fonts")]
            font_diagnostics: false,
            #[cfg(feature = "native-fonts")]
            warn_on_font_fallback: false,
        };

        let mut markdown = String::new();
        let chart_count = 16usize;
        for index in 0..chart_count {
            markdown.push_str("```mermaid\nflowchart TD\n");
            for edge in 0..12 {
                markdown.push_str(&format!(
                    "N{index}_{edge}[Node {edge}] --> N{index}_{next}[Next {next}]\n",
                    next = edge + 1
                ));
            }
            markdown.push_str("```\n\n");
        }
        let charts = crate::markdown::scan_native_limited(&markdown, None).expect("scan charts");
        assert_eq!(charts.len(), chart_count);

        let dir = tempfile::tempdir().expect("tempdir");
        let root_path = dir.path();
        let root = LockedRecoveredRoot::acquire(root_path).expect("lock root");
        let targets: Vec<_> = (0..chart_count)
            .map(|i| {
                RelativeTarget::from_absolute(root_path, root_path.join(format!("chart-{i}.svg")))
                    .expect("relative target")
            })
            .collect();
        let mut entries: Vec<_> = targets
            .iter()
            .cloned()
            .map(|target| {
                TransactionEntryPlan::write(TransactionRole::Artifact, target)
                    .expect_generation(TargetGeneration::Missing)
            })
            .collect();
        let manifest = RelativeTarget::from_absolute(root_path, root_path.join("manifest.json"))
            .expect("manifest target");
        entries.push(
            TransactionEntryPlan::write(TransactionRole::Manifest, manifest.clone())
                .expect_generation(TargetGeneration::Missing),
        );
        let owner = GenerationOwner::new(
            GenerationDialect::NativeBatchV1,
            manifest,
            ArtifactNamespace::from_absolute(root_path, root_path, "chart", "svg")
                .expect("artifact namespace"),
        )
        .expect("generation owner");
        let plan = TransactionPlan::for_generation(owner, entries).expect("transaction plan");
        let mut staging = root.begin(plan).expect("begin transaction");
        let slots: Vec<_> = targets
            .iter()
            .map(|target| staging.stage_slot(target).expect("stage slot"))
            .collect();
        let urls: Vec<_> = (0..chart_count).map(|i| format!("chart-{i}.svg")).collect();

        let staged_bytes = Mutex::new(policy.checked_bytes(ByteLedgerKind::StagedOutput));
        let stderr = SharedWriter::new(std::io::sink());
        let context =
            MarkdownRenderContext::new(&renderer, &control, &staged_bytes, &stderr, false, 4);
        let images = render_charts(&context, &charts, slots, urls).expect("render charts");
        assert_eq!(images.len(), chart_count);
        assert!(
            renderer.admission.peak_concurrent_permits() > 1,
            "expected multi-chart trusted-native rendering to exceed concurrency 1, got {}",
            renderer.admission.peak_concurrent_permits()
        );

        let _ = staging.abort().expect("abort test transaction");
    }
}
