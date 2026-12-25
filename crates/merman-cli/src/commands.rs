use crate::cli::CapabilitiesArgs;
use crate::config::{engine_for, renderer_for_parse};
use crate::error::CliError;
use crate::input::InputLimit;
use crate::invocation::{ResolvedDetect, ResolvedInput, ResolvedInvocation, ResolvedParse};
#[cfg(feature = "svg")]
use crate::io::read_input_controlled;
#[cfg(any(feature = "analysis", feature = "shell-completions"))]
use crate::io::write_stdout;
use crate::io::{read_input, write_stdout_line};
use crate::output::LocalPreflight;
use crate::resources::ResolvedResourcePolicy;
use crate::runtime::{RunContext, SharedWriter};
#[cfg(feature = "analysis")]
use serde::Serialize;
use serde_json::Value;

#[cfg(feature = "analysis")]
use crate::cli::ParseCliArgs;
#[cfg(feature = "analysis")]
use crate::cli::{AnalysisCliArgs, LintOutputFormat, LintRuleSeverityOverride, LintRulesArgs};
#[cfg(feature = "analysis")]
use crate::config::{runtime_policy_for, site_config_for};
#[cfg(any(feature = "fixes", feature = "system-timing"))]
use crate::diagnostics::DiagnosticSink;
#[cfg(feature = "analysis")]
use crate::input::{InputReadError, ObservedSize};
#[cfg(feature = "analysis")]
use crate::io::read_primary_input;
#[cfg(feature = "fixes")]
use crate::io::{read_fix_source, write_file, write_file_verified};
#[cfg(feature = "analysis")]
use merman_analysis::document::analyze_document;
#[cfg(feature = "analysis")]
use merman_analysis::{
    AnalysisDiagnostic, AnalysisPayload, AnalysisRuleConfig, Analyzer, SourceDescriptor,
};
#[cfg(feature = "fixes")]
use merman_analysis::{DiagnosticCategory, FixCatalog, FixPlanError, FixSelection};
#[cfg(feature = "analysis")]
use std::fmt::Write as _;
use std::path::Path;

#[cfg(feature = "shell-completions")]
use crate::cli::CompletionArgs;
#[cfg(feature = "svg")]
use crate::config::renderer_for_resolved;
#[cfg(feature = "fixes")]
use crate::invocation::ResolvedFix;
#[cfg(feature = "svg")]
use crate::invocation::ResolvedLayout;
#[cfg(feature = "analysis")]
use crate::invocation::ResolvedLint;
#[cfg(feature = "markdown")]
use crate::render::prepare_render_for_batch;
#[cfg(feature = "svg")]
use crate::render::prepare_render_for_mmdc;
#[cfg(any(feature = "svg", feature = "ascii"))]
use crate::render::{execute_render, prepare_render_for_native};

pub(crate) fn run(preflight: LocalPreflight, context: &mut RunContext) -> Result<i32, CliError> {
    let (invocation, publications) = preflight.into_parts();
    #[cfg(feature = "rustdoc")]
    let mut publications = publications;
    #[cfg(not(any(feature = "fixes", feature = "svg", feature = "ascii")))]
    let _ = &publications;
    let exit_code = match invocation {
        ResolvedInvocation::Capabilities(args) => {
            run_capabilities(args, &context.stdout)?;
            0
        }
        ResolvedInvocation::Detect(args) => {
            run_detect(*args, context)?;
            0
        }
        ResolvedInvocation::Parse(args) => {
            run_parse(*args, context)?;
            0
        }
        #[cfg(feature = "svg")]
        ResolvedInvocation::Layout(args) => {
            run_layout(*args, context).map_err(CliError::with_graphical_limit_help)?;
            0
        }
        #[cfg(any(feature = "svg", feature = "ascii"))]
        ResolvedInvocation::ThemeList { json, color } => {
            crate::theme::list(json, color, &context.stdout)?;
            0
        }
        #[cfg(any(feature = "svg", feature = "ascii"))]
        ResolvedInvocation::ThemeExport {
            preset,
            minimal,
            output,
        } => {
            crate::theme::export(preset, minimal, output, &publications, context)?;
            0
        }
        #[cfg(any(feature = "svg", feature = "ascii"))]
        ResolvedInvocation::ThemeCheck(args) => crate::theme::check(*args, context)?,
        #[cfg(feature = "analysis")]
        ResolvedInvocation::Lint(args) => run_lint(*args, context)?,
        #[cfg(feature = "fixes")]
        ResolvedInvocation::Fix(args) => run_fix(*args, &publications, context)?,
        #[cfg(feature = "analysis")]
        ResolvedInvocation::LintRules(args) => {
            run_lint_rules(args, &context.stdout)?;
            0
        }
        #[cfg(any(feature = "svg", feature = "ascii"))]
        ResolvedInvocation::Render(args) => {
            let prepared = prepare_render_for_native(*args, publications, context)?;
            execute_render(prepared, context)?;
            0
        }
        #[cfg(feature = "markdown")]
        ResolvedInvocation::Batch(args) => {
            let prepared = prepare_render_for_batch(*args, publications, context)?;
            execute_render(prepared, context)?;
            0
        }
        #[cfg(feature = "svg")]
        ResolvedInvocation::Mmdc(args) => {
            let prepared = prepare_render_for_mmdc(*args, publications, context)?;
            execute_render(prepared, context)?;
            0
        }
        #[cfg(feature = "rustdoc")]
        ResolvedInvocation::Rustdoc(args) => {
            let action = args.action;
            let jobs = args.jobs;
            let quiet = args.quiet;
            let resources = args.resources;
            let config = args.into_config()?;
            let operation_control = context.operation_control().clone();
            match action {
                crate::invocation::RustdocAction::Check => {
                    crate::rustdoc::check(
                        &config,
                        &resources,
                        &operation_control,
                        &context.stderr,
                        quiet,
                        jobs,
                    )?;
                    0
                }
                crate::invocation::RustdocAction::Build => {
                    crate::rustdoc::build(
                        &config,
                        &resources,
                        &operation_control,
                        &mut publications,
                        context,
                        quiet,
                        jobs,
                    )?;
                    0
                }
            }
        }
        #[cfg(feature = "shell-completions")]
        ResolvedInvocation::Completion(args) => {
            run_completion(args, &context.stdout)?;
            0
        }
    };
    Ok(exit_code)
}

fn run_capabilities(args: CapabilitiesArgs, stdout: &SharedWriter) -> Result<(), CliError> {
    crate::capabilities::write_compiled_capabilities(args.json, stdout)
}

fn run_detect(args: ResolvedDetect, context: &mut RunContext) -> Result<(), CliError> {
    let text = read_resolved_input(
        &args.input,
        source_limit(&args.resources),
        context.stdin.as_mut(),
        &context.stderr,
    )?;
    let engine = engine_for(&crate::cli::ParseCliArgs::default(), &args.resources)?;
    let meta = engine.parse_metadata_sync(&text)?;
    write_stdout_line(&meta.diagram_type, &context.stdout)?;
    Ok(())
}

fn run_parse(args: ResolvedParse, context: &mut RunContext) -> Result<(), CliError> {
    let text = read_resolved_input(
        &args.input,
        source_limit(&args.resources),
        context.stdin.as_mut(),
        &context.stderr,
    )?;
    let renderer = renderer_for_parse(&args.parse, &args.resources)?;
    #[cfg(feature = "system-timing")]
    let started_at = args
        .parse
        .source
        .runtime
        .system_timing
        .then(std::time::Instant::now);
    let Some(parsed) = renderer.prepare_presentation(&text, merman::OperationControl::new())?
    else {
        return Err(CliError::NoDiagram);
    };

    let model = parsed.compatibility_json()?;
    #[cfg(feature = "system-timing")]
    if let Some(started_at) = started_at {
        DiagnosticSink::new(false, &context.stderr).info(format_args!(
            "[parse-timing] diagram={} total={:?} input_bytes={}",
            parsed.metadata().diagram_type,
            started_at.elapsed(),
            text.len(),
        ));
    }
    let model = if args.meta {
        let meta = parsed.metadata();
        let mut metadata = serde_json::Map::new();
        metadata.insert(
            "diagram_type".to_owned(),
            Value::String(meta.diagram_type.clone()),
        );
        metadata.insert(
            "config".to_owned(),
            meta.config.to_managed_json().into_unmanaged_value(),
        );
        metadata.insert(
            "effective_config".to_owned(),
            meta.effective_config
                .as_config()
                .to_managed_json()
                .into_unmanaged_value(),
        );
        metadata.insert(
            "title".to_owned(),
            meta.title.clone().map(Value::String).unwrap_or(Value::Null),
        );
        let mut output = serde_json::Map::new();
        output.insert("meta".to_owned(), Value::Object(metadata));
        output.insert("model".to_owned(), model.into_unmanaged_value());
        merman::model::ManagedJson::from(Value::Object(output))
    } else {
        model
    };
    crate::diagnostics::write_semantic_json_stdout(&model, args.pretty, &context.stdout)?;
    Ok(())
}

#[cfg(feature = "svg")]
fn run_layout(args: ResolvedLayout, context: &mut RunContext) -> Result<(), CliError> {
    let operation_control = context.operation_control().clone();
    let text = read_resolved_input_controlled(
        &args.input,
        source_limit(&args.resources),
        context.stdin.as_mut(),
        &context.stderr,
        &operation_control,
    )?;
    let configured = renderer_for_resolved(
        &args.parse,
        &args.render,
        &args.resources,
        &operation_control,
    )?;
    if args.explain_layout {
        crate::render::explain::report_plan(
            &configured,
            &text,
            &args.input.explain_label(),
            None,
            &operation_control,
            &context.stderr,
        );
    }
    let target = if args.snapshot {
        merman::RenderTarget::LayoutSnapshot(configured.svg.clone())
    } else {
        merman::RenderTarget::LayoutJson(configured.svg.clone())
    };
    let request = merman::RenderRequest::new(&text, target, operation_control.clone());
    if !args.snapshot {
        return context.stdout.with_writer(|writer| {
            use std::io::{BufWriter, Write};

            let mut writer = BufWriter::with_capacity(4 * 1024, writer);
            let output = configured
                .renderer
                .write_layout_json(request, &mut writer, args.pretty);
            let result = match output {
                Ok(true) => writer
                    .write_all(b"\n")
                    .and_then(|()| writer.flush())
                    .map_err(serde_json::Error::io)
                    .map_err(CliError::json_output),
                Ok(false) => Err(CliError::NoDiagram),
                Err(merman::RenderError::Svg(merman::svg::RenderError::Json(error)))
                    if error.is_io() =>
                {
                    Err(CliError::json_output(error))
                }
                Err(error) => Err(error.into()),
            };
            // A failed write can leave bytes in the buffer, which Drop would try to write again.
            let _ = writer.into_parts();
            result
        });
    }
    let output = configured.renderer.render(request)?;
    let merman::RenderOutput::LayoutJson(Some(layout_json)) = output else {
        return Err(CliError::NoDiagram);
    };
    crate::diagnostics::write_layout_snapshot_stdout(
        &layout_json,
        args.pretty,
        &context.stdout,
        args.resources.render_policy(),
        &operation_control,
    )
}

#[cfg(all(
    test,
    feature = "svg",
    feature = "diagram-flowchart",
    feature = "layout-dagre"
))]
mod layout_tests {
    use super::*;
    use clap::Parser;
    use std::io::{Cursor, Write};
    use std::sync::{Arc, Mutex};

    #[test]
    fn layout_snapshot_rejects_byte_limit_without_publishing_json() {
        struct Capture(Arc<Mutex<Vec<u8>>>);

        impl Write for Capture {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().write(bytes)
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let cli = crate::cli::Cli::try_parse_from([
            "merman-cli",
            "layout",
            "--snapshot",
            "--resource-limit",
            "max_layout_json_bytes=1",
            "-",
        ])
        .unwrap();
        let cwd = std::env::current_dir().unwrap();
        let facts = crate::invocation::InvocationFacts {
            cwd: Some(cwd.clone()),
            stdin_is_terminal: false,
            stdout_is_terminal: false,
            color: Default::default(),
        };
        let invocation = crate::invocation::resolve(cli, &facts).unwrap();
        let stdout = Arc::new(Mutex::new(Vec::new()));
        let mut context = RunContext::for_test(
            Box::new(Cursor::new(b"flowchart TD\nA --> B")),
            SharedWriter::new(Capture(Arc::clone(&stdout))),
            SharedWriter::new(std::io::sink()),
        );
        context.begin_operation(&invocation).unwrap();
        let preflight = crate::output::preflight(invocation, &cwd, &context).unwrap();
        let error = run(preflight, &mut context).unwrap_err();
        context.finish_operation();
        let CliError::GraphicalResourceLimit { source, .. } = error else {
            panic!("expected structured render resource error, got {error:?}");
        };
        assert_eq!(source.id, "max_layout_json_bytes");
        assert_eq!(source.phase, "geometry_output");
        assert_eq!(source.maximum, 1);
        assert!(source.actual > source.maximum);
        assert!(stdout.lock().unwrap().is_empty());
    }
}

#[cfg(feature = "analysis")]
fn run_lint(args: ResolvedLint, context: &mut RunContext) -> Result<i32, CliError> {
    let source = analysis_source_for(&args.input, args.stdin_file_name.as_deref(), &args.analysis);
    let max_source_bytes = source_limit(&args.resources);
    let text = match read_analysis_input(
        &args.input,
        max_source_bytes,
        context.stdin.as_mut(),
        &context.stderr,
    ) {
        Ok(text) => text,
        Err(error @ InputReadError::LimitExceeded { actual, limit, .. }) => {
            let source_len = usize::try_from(actual.bytes()).unwrap_or(usize::MAX);
            let mut diagnostic =
                merman_analysis::source_limit_diagnostic_for_len(source_len, limit);
            if matches!(actual, ObservedSize::AtLeast(_)) || actual.bytes() != source_len as u64 {
                diagnostic.message = error.to_string();
            }
            let payload = AnalysisPayload::new(source, vec![diagnostic]);
            match args.format {
                LintOutputFormat::Json => print_json(&payload, args.pretty, &context.stdout)?,
                LintOutputFormat::Text => print_lint_text(&payload, &context.stdout)?,
            }
            return Ok(1);
        }
        Err(error) => return Err(CliError::primary_input(error)),
    };
    let analyzer = analyzer_for(&args.analysis, source.clone(), &args.resources)?;
    let payload = analyze_document(&text, &analyzer, source);

    match args.format {
        LintOutputFormat::Json => print_json(&payload, args.pretty, &context.stdout)?,
        LintOutputFormat::Text => print_lint_text(&payload, &context.stdout)?,
    }

    Ok(i32::from(!payload.valid))
}

#[cfg(feature = "fixes")]
fn run_fix(
    args: ResolvedFix,
    publications: &crate::output::PublicationGuards,
    context: &mut RunContext,
) -> Result<i32, CliError> {
    use crate::invocation::ResolvedFixMode;

    let source = analysis_source_for(&args.input, args.stdin_file_name.as_deref(), &args.analysis);
    let max_source_bytes = source_limit(&args.resources);
    let input_limit = source_input_limit(max_source_bytes);
    let acquired = read_fix_source(&args.input, input_limit, context.stdin.as_mut())
        .map_err(CliError::primary_input)?;
    let text = acquired.text();
    let analyzer = analyzer_for(&args.analysis, source.clone(), &args.resources)?;
    let analyzer = analyzer.with_diagnostic_policy(
        analyzer
            .options()
            .diagnostic_policy()
            .clone()
            .with_fix_generation(merman_analysis::FixGeneration::Generate),
    );
    let payload = analyze_document(text, &analyzer, source);
    if let Some(diagnostic) = payload
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.category == DiagnosticCategory::Resource)
    {
        let path = terminal_diagnostic_line(payload.source.path.as_deref().unwrap_or("-"));
        return Err(CliError::AnalysisResourceLimit(format_analysis_diagnostic(
            &path, diagnostic,
        )));
    }
    let catalog = FixCatalog::build(text, &payload.diagnostics).map_err(map_fix_plan_error)?;
    let source_label = fix_source_label(&args);
    let selection = FixSelection {
        rule_ids: args.selectors.rules,
        fix_ids: args.selectors.fixes,
    };
    let plan = catalog.plan(&selection).map_err(map_fix_plan_error)?;
    let sink = DiagnosticSink::new(args.quiet, &context.stderr);
    for conflict in plan.skipped_conflicts() {
        sink.info(format!(
            "skipped rule `{}` fix `{}` because it conflicts with selected fix `{}`",
            conflict.rule_id, conflict.fix_id, conflict.conflicting_fix_id
        ));
    }
    let fixed = plan.apply(text).map_err(map_fix_plan_error)?;
    let changed = fixed.as_bytes() != text.as_bytes();

    match &args.mode {
        ResolvedFixMode::Stdout => write_stdout(fixed.as_bytes(), &context.stdout)?,
        ResolvedFixMode::Check => return Ok(i32::from(changed)),
        ResolvedFixMode::Diff => {
            if changed {
                write_stdout(
                    unified_fix_diff(text, &fixed, &source_label).as_bytes(),
                    &context.stdout,
                )?;
            }
            return Ok(i32::from(changed));
        }
        ResolvedFixMode::Output(path) => {
            write_file(
                path,
                fixed.as_bytes(),
                publications,
                context.publication.as_mut(),
            )?;
        }
        ResolvedFixMode::WriteInput(path) => {
            if changed {
                let mut verify = |approved_path: &Path| acquired.verify_unchanged(approved_path);
                write_file_verified(
                    path,
                    fixed.as_bytes(),
                    publications,
                    context.publication.as_mut(),
                    &mut verify,
                )?;
            }
        }
    }

    Ok(0)
}

#[cfg(feature = "fixes")]
fn map_fix_plan_error(error: FixPlanError) -> CliError {
    if error.is_selection_error() {
        CliError::InvalidInput(error.to_string())
    } else {
        CliError::InvalidFixPlan(error.to_string())
    }
}

#[cfg(feature = "fixes")]
fn fix_source_label(args: &ResolvedFix) -> String {
    args.input
        .file()
        .or(args.stdin_file_name.as_deref())
        .map(|path| {
            path.to_string_lossy()
                .chars()
                .flat_map(char::escape_debug)
                .collect()
        })
        .unwrap_or_else(|| "stdin".to_string())
}

#[cfg(feature = "fixes")]
fn unified_fix_diff(source: &str, fixed: &str, label: &str) -> String {
    let old = format!("a/{label}");
    let new = format!("b/{label}");
    similar::TextDiff::from_lines(source, fixed)
        .unified_diff()
        .header(&old, &new)
        .to_string()
}

#[cfg(feature = "analysis")]
fn run_lint_rules(args: LintRulesArgs, stdout: &SharedWriter) -> Result<(), CliError> {
    match args.format {
        LintOutputFormat::Json => {
            let response = if args.configurable {
                merman_analysis::configurable_rule_catalog_response()
            } else {
                merman_analysis::rule_catalog_response()
            };
            print_json(&response, args.pretty, stdout)
        }
        LintOutputFormat::Text => {
            let catalog = if args.configurable {
                merman_analysis::configurable_rule_catalog()
            } else {
                merman_analysis::rule_catalog()
            };
            print_lint_rules_text(&catalog, stdout)
        }
    }
}

#[cfg(feature = "shell-completions")]
fn run_completion(args: CompletionArgs, stdout: &SharedWriter) -> Result<(), CliError> {
    let output = crate::app::completion_script(args.shell);
    write_stdout(&output, stdout)
}

#[cfg(feature = "analysis")]
fn print_json<T: Serialize>(
    value: &T,
    pretty: bool,
    stdout: &SharedWriter,
) -> Result<(), CliError> {
    crate::diagnostics::write_json_stdout(value, pretty, stdout)
}

#[cfg(feature = "analysis")]
fn print_lint_rules_text(
    catalog: &[merman_analysis::RuleCatalogEntry],
    stdout: &SharedWriter,
) -> Result<(), CliError> {
    let mut output = String::new();
    output
        .push_str("ID\tSeverity\tProfile\tOrigin\tConfigurable\tFixable\tEvidence\tDescription\n");
    for rule in catalog {
        writeln!(
            output,
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            rule.id,
            rule.default_severity.as_str(),
            rule.default_profile.as_str(),
            rule.origin.as_str(),
            rule.configurable,
            rule.fixable,
            rule.evidence.join(","),
            rule.description
        )
        .expect("writing to a String should not fail");
    }
    write_stdout(output.as_bytes(), stdout)
}

#[cfg(feature = "analysis")]
fn print_lint_text(payload: &AnalysisPayload, stdout: &SharedWriter) -> Result<(), CliError> {
    let mut output = String::new();
    if payload.diagnostics.is_empty() {
        output.push_str("No Mermaid diagnostics.\n");
        return write_stdout(output.as_bytes(), stdout);
    }

    let path = terminal_diagnostic_line(payload.source.path.as_deref().unwrap_or("-"));
    for diagnostic in &payload.diagnostics {
        output.push_str(&format_analysis_diagnostic(&path, diagnostic));
        output.push('\n');
    }

    writeln!(
        output,
        "{} error(s), {} warning(s), {} info(s), {} hint(s)",
        payload.summary.errors,
        payload.summary.warnings,
        payload.summary.infos,
        payload.summary.hints
    )
    .expect("writing to a String should not fail");
    write_stdout(output.as_bytes(), stdout)
}

#[cfg(feature = "analysis")]
fn terminal_diagnostic_line(value: &str) -> String {
    // The shared normalizer keeps line breaks for multiline diagnostics.
    merman::normalize_terminal_diagnostic(value).replace('\n', r"\n")
}

#[cfg(feature = "analysis")]
fn format_analysis_diagnostic(path: &str, diagnostic: &AnalysisDiagnostic) -> String {
    let location = diagnostic
        .span
        .as_ref()
        .map(|span| format!("{path}:{}:{}", span.line, span.column))
        .unwrap_or_else(|| path.to_owned());
    format!(
        "{location}: {} {}: {}",
        diagnostic.severity.as_str(),
        diagnostic.id,
        terminal_diagnostic_line(&diagnostic.message),
    )
}

#[cfg(all(test, feature = "analysis"))]
#[test]
fn lint_text_formats_untrusted_diagnostic_messages_on_one_line() {
    let mut diagnostic = merman_analysis::source_limit_diagnostic_for_len(2, 1);
    diagnostic.message = "first\r\n\x1b[31msecond".to_owned();

    let line = format_analysis_diagnostic("source.mmd", &diagnostic);

    assert!(line.ends_with(r"first\n\u{1B}[31msecond"), "{line:?}");
    assert!(!line.chars().any(char::is_control));
}

#[cfg(feature = "analysis")]
fn read_analysis_input(
    input: &ResolvedInput,
    max_source_bytes: Option<usize>,
    stdin: &mut dyn std::io::Read,
    stderr: &SharedWriter,
) -> Result<String, InputReadError> {
    read_primary_input(
        Some(resolved_input_path(input)),
        true,
        source_input_limit(max_source_bytes),
        stdin,
        stderr,
    )
}

#[cfg(feature = "analysis")]
fn analysis_source_for(
    input: &ResolvedInput,
    stdin_file_name: Option<&Path>,
    args: &AnalysisCliArgs,
) -> SourceDescriptor {
    let source_path = input
        .file()
        .map(Path::to_path_buf)
        .or_else(|| stdin_file_name.map(Path::to_path_buf));
    let markdown_mode = args.markdown || is_markdown_input(source_path.as_deref());
    analysis_source_descriptor(markdown_mode, source_path.as_deref())
}

fn source_limit(resources: &ResolvedResourcePolicy) -> Option<usize> {
    resources
        .input_policy()
        .value(merman::model::resources::InputResourceLimitId::MaxSourceBytes)
}

fn resolved_input_path(input: &ResolvedInput) -> &Path {
    input.file().unwrap_or_else(|| Path::new("-"))
}

fn read_resolved_input(
    input: &ResolvedInput,
    max_source_bytes: Option<usize>,
    stdin: &mut dyn std::io::Read,
    stderr: &SharedWriter,
) -> Result<String, CliError> {
    read_input(
        Some(resolved_input_path(input)),
        true,
        source_input_limit(max_source_bytes),
        stdin,
        stderr,
    )
}

#[cfg(feature = "svg")]
fn read_resolved_input_controlled(
    input: &ResolvedInput,
    max_source_bytes: Option<usize>,
    stdin: &mut dyn std::io::Read,
    stderr: &SharedWriter,
    control: &merman::OperationControl,
) -> Result<String, CliError> {
    read_input_controlled(
        Some(resolved_input_path(input)),
        true,
        source_input_limit(max_source_bytes),
        stdin,
        stderr,
        control,
    )
}

fn source_input_limit(max_source_bytes: Option<usize>) -> InputLimit {
    InputLimit::new(
        merman::model::resources::InputResourceLimitId::MaxSourceBytes.as_str(),
        max_source_bytes,
    )
}

#[cfg(feature = "analysis")]
fn analyzer_for(
    args: &AnalysisCliArgs,
    source: SourceDescriptor,
    resources: &ResolvedResourcePolicy,
) -> Result<Analyzer, CliError> {
    let parse = ParseCliArgs {
        theme: None,
        compat: args.compat,
        source: crate::cli::SourceCliArgs {
            config_file: args.config_file.clone(),
            runtime: args.runtime.clone(),
            ..Default::default()
        },
    };
    let runtime_policy = runtime_policy_for(&parse)?;
    let site_config = site_config_for(&parse, resources)?;
    let mut options = merman_analysis::AnalysisOptions::default()
        .with_source(source)
        .with_site_config(site_config)
        .with_runtime_policy(runtime_policy)
        .with_resource_policy(*resources.input_policy())
        .with_rule_config(lint_rule_config(args));
    if let Some(compat) = args.compat {
        options = options.with_compatibility_policy(compat);
    }
    Ok(Analyzer::with_options(options))
}

#[cfg(feature = "analysis")]
fn lint_rule_config(args: &AnalysisCliArgs) -> AnalysisRuleConfig {
    let mut config = AnalysisRuleConfig::default();
    if let Some(profile) = args.lint_profile {
        config.set_profile(profile);
    }
    for rule_id in &args.enable_rules {
        config
            .enable_rule(rule_id.clone())
            .expect("CLI enable-rule ids are validated by clap");
    }
    for rule_id in &args.disable_rules {
        config
            .disable_rule(rule_id.clone())
            .expect("CLI disable-rule ids are validated by clap");
    }
    for LintRuleSeverityOverride { rule_id, severity } in &args.rule_severities {
        config
            .set_rule_severity(rule_id.clone(), *severity)
            .expect("CLI rule-severity ids are validated by clap");
    }
    config
}

#[cfg(feature = "analysis")]
fn analysis_source_descriptor(markdown_mode: bool, path: Option<&Path>) -> SourceDescriptor {
    let path = path.map(|path| path.to_string_lossy());
    if markdown_mode {
        return merman_analysis::source_descriptor_for_markdown_path(path.as_deref());
    }

    let mut source = SourceDescriptor::diagram();
    if let Some(path) = path.as_deref() {
        source = source.with_path(path);
    }
    source
}

#[cfg(feature = "analysis")]
fn is_markdown_input(input: Option<&Path>) -> bool {
    input
        .map(merman_analysis::markdown::is_markdown_path)
        .unwrap_or(false)
}

#[cfg(all(
    test,
    feature = "analysis",
    feature = "fixes",
    feature = "svg",
    feature = "diagram-flowchart",
    feature = "layout-dagre"
))]
mod compat_tests {
    use super::*;
    use clap::Parser;
    use std::io::{Cursor, Write};
    use std::sync::{Arc, Mutex};

    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn invoke(args: &[&str], input: &str) -> Result<(i32, String), CliError> {
        let cli = crate::cli::Cli::try_parse_from(args).unwrap();
        let cwd = std::env::current_dir().unwrap();
        let facts = crate::invocation::InvocationFacts {
            cwd: Some(cwd.clone()),
            stdin_is_terminal: false,
            stdout_is_terminal: false,
            color: Default::default(),
        };
        let invocation = crate::invocation::resolve(cli, &facts)?;
        let stdout = Arc::new(Mutex::new(Vec::new()));
        let mut context = RunContext::for_test(
            Box::new(Cursor::new(input.as_bytes().to_vec())),
            SharedWriter::new(Capture(Arc::clone(&stdout))),
            SharedWriter::new(std::io::sink()),
        );
        context.begin_operation(&invocation)?;
        let preflight = crate::output::preflight(invocation, &cwd, &context)?;
        let result = run(preflight, &mut context);
        context.finish_operation();
        let code = result?;
        let text = String::from_utf8(stdout.lock().unwrap().clone()).unwrap();
        Ok((code, text))
    }

    #[test]
    fn compat_flag_behaves_consistently_across_lint_fix_parse_and_layout() {
        let v12_anchor_source = concat!(
            "---\n",
            "anchor: &shared default\n",
            "config:\n",
            "  theme: *shared\n",
            "---\n",
            "flowchart\n",
            "A --> B\n",
        );

        let (lint_v13_code, lint_v13_json) = invoke(
            &["merman-cli", "lint", "--format", "json", "-"],
            v12_anchor_source,
        )
        .unwrap();
        assert_eq!(
            lint_v13_code, 1,
            "default Mermaid 13 lint should fail: {lint_v13_json}"
        );

        let (lint_v12_code, lint_v12_json) = invoke(
            &[
                "merman-cli",
                "lint",
                "--compat",
                "mermaid-12",
                "--format",
                "json",
                "-",
            ],
            v12_anchor_source,
        )
        .unwrap();
        assert_eq!(
            lint_v12_code, 0,
            "Mermaid 12 lint should succeed: {lint_v12_json}"
        );

        let (fix_v12_code, fixed_v12) = invoke(
            &["merman-cli", "fix", "--compat", "mermaid-12", "-"],
            v12_anchor_source,
        )
        .unwrap();
        assert_eq!(fix_v12_code, 0);
        assert!(
            fixed_v12.contains("flowchart TB"),
            "Mermaid 12 fix should still apply safe authoring fixes: {fixed_v12}"
        );

        assert!(
            invoke(&["merman-cli", "parse", "-"], v12_anchor_source).is_err(),
            "default Mermaid 13 parse should reject YAML anchors/aliases"
        );
        let (parse_v12_code, parse_v12_json) = invoke(
            &["merman-cli", "parse", "--compat", "mermaid-12", "-"],
            v12_anchor_source,
        )
        .unwrap();
        assert_eq!(parse_v12_code, 0);
        assert!(parse_v12_json.contains("flowchart-v2"), "{parse_v12_json}");

        assert!(
            invoke(&["merman-cli", "layout", "-"], v12_anchor_source).is_err(),
            "default Mermaid 13 layout should reject YAML anchors/aliases"
        );
        let (layout_v12_code, layout_v12_json) = invoke(
            &["merman-cli", "layout", "--compat", "mermaid-12", "-"],
            v12_anchor_source,
        )
        .unwrap();
        assert_eq!(layout_v12_code, 0);
        assert!(layout_v12_json.contains("\"nodes\""), "{layout_v12_json}");
    }
}
