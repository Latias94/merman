use super::*;
use crate::resources::CliResourceLimitId;
use merman::model::resources::InputResourceLimitId;

#[cfg(feature = "rustdoc")]
pub(super) fn normalize_rustdoc(args: RustdocArgs) -> Result<ResolvedRustdoc, CliError> {
    let (action, args) = match args.command {
        RustdocCommand::Build(args) => (RustdocAction::Build, args),
        RustdocCommand::Check(args) => (RustdocAction::Check, args),
    };
    let resources = resolve_resource_policy(args.resources)?;
    #[cfg(feature = "parallel-markdown")]
    let jobs = resolve_parallel_jobs(args.jobs, &resources)?;
    #[cfg(not(feature = "parallel-markdown"))]
    let jobs = 1;
    Ok(ResolvedRustdoc {
        action,
        jobs,
        quiet: args.quiet,
        operation_timeout: args.operation.timeout_ms.map(Duration::from_millis),
        resources,
        config: ResolvedRustdocConfig::Requested(args.config),
    })
}

pub(super) fn validate_parse_args(args: &ParseCliArgs) -> Result<(), CliError> {
    validate_runtime_args(&args.source.runtime)
}

pub(super) fn normalize_detect(
    args: DetectArgs,
    facts: &InvocationFacts,
) -> Result<ResolvedDetect, CliError> {
    Ok(ResolvedDetect {
        input: resolve_native_input(args.input, facts.stdin_is_terminal, "detect")?,
        resources: resolve_resource_policy(args.resources.into())?,
    })
}

pub(super) fn normalize_parse(
    args: ParseArgs,
    facts: &InvocationFacts,
) -> Result<ResolvedParse, CliError> {
    validate_parse_args(&args.parse)?;
    Ok(ResolvedParse {
        input: resolve_native_input(args.input, facts.stdin_is_terminal, "parse")?,
        pretty: args.pretty,
        meta: args.meta,
        parse: args.parse,
        resources: resolve_semantic_resources("parse", args.resources)?,
    })
}

fn resolve_semantic_resources(
    command: &str,
    args: ResourceCliArgs,
) -> Result<ResolvedResourcePolicy, CliError> {
    for limit in &args.limits {
        if InputResourceLimitId::from_stable_id(&limit.stable_id).is_none()
            && limit.stable_id != CliResourceLimitId::MaxConfigBytes.as_str()
        {
            return Err(CliError::InvalidInput(format!(
                "resource limit `{}` does not apply to `{command}`. Use a source or model limit, or `max_config_bytes`",
                limit.stable_id.escape_debug()
            )));
        }
    }
    resolve_resource_policy(args)
}

#[cfg(feature = "svg")]
pub(super) fn normalize_layout(
    args: LayoutArgs,
    facts: &InvocationFacts,
) -> Result<ResolvedLayout, CliError> {
    let runtime_policy = resolve_render_runtime_policy(&args.parse.source, false)?;
    let mut parse = resolve_parse_options(args.parse.source, args.parse.theme, runtime_policy);
    if parse.theme.is_some() {
        parse.theme_precedence = Some(merman::theme::ThemePrecedence::Source);
    }
    let mut render = resolve_render_options(
        args.render.into_render_args(),
        #[cfg(feature = "native-fonts")]
        ResolvedFontContext::None,
    );
    render.compatibility_policy = args.parse.compat.unwrap_or_default();
    Ok(ResolvedLayout {
        explain_layout: args.explain_layout,
        input: resolve_native_input(args.input, facts.stdin_is_terminal, "layout")?,
        pretty: args.pretty,
        snapshot: args.snapshot,
        operation_timeout: args.operation.timeout_ms.map(Duration::from_millis),
        parse,
        render,
        resources: resolve_resource_policy(args.resources)?,
    })
}

#[cfg(feature = "analysis")]
pub(super) fn normalize_lint(
    args: LintArgs,
    facts: &InvocationFacts,
) -> Result<ResolvedLint, CliError> {
    validate_analysis_args(&args.analysis)?;
    validate_analysis_output(args.format, args.pretty)?;
    let input = resolve_native_input_with_named_stdin(
        args.input,
        facts.stdin_is_terminal,
        "lint",
        args.stdin_file_name.is_some(),
    )?;
    validate_stdin_file_name(&input, args.stdin_file_name.as_deref())?;
    Ok(ResolvedLint {
        input,
        stdin_file_name: args.stdin_file_name,
        format: args.format,
        pretty: args.pretty,
        analysis: args.analysis,
        resources: resolve_semantic_resources("lint", args.resources)?,
    })
}

#[cfg(feature = "fixes")]
pub(super) fn normalize_fix(
    args: FixArgs,
    facts: &InvocationFacts,
) -> Result<ResolvedFix, CliError> {
    let mut analysis = args.analysis;
    if analysis.lint_profile.is_none() {
        analysis.lint_profile = Some(merman_analysis::AnalysisRuleProfile::Recommended);
    }
    for rule_id in &args.rules {
        if !analysis.enable_rules.contains(rule_id) {
            analysis.enable_rules.push(rule_id.clone());
        }
    }
    validate_analysis_args(&analysis)?;
    let input = resolve_native_input_with_named_stdin(
        args.input,
        facts.stdin_is_terminal,
        "fix",
        args.stdin_file_name.is_some(),
    )?;
    validate_stdin_file_name(&input, args.stdin_file_name.as_deref())?;
    let mode = if args.check {
        ResolvedFixMode::Check
    } else if args.diff {
        ResolvedFixMode::Diff
    } else if args.write {
        let Some(path) = input.file() else {
            return Err(CliError::InvalidInput(
                "--write requires a file input, not stdin".to_string(),
            ));
        };
        ResolvedFixMode::WriteInput(path.to_path_buf())
    } else if let Some(path) = args.output {
        if path == Path::new("-") {
            return Err(CliError::InvalidInput(
                "`--output -` is ambiguous; omit `--output` to write fixed source to stdout"
                    .to_string(),
            ));
        }
        ResolvedFixMode::Output(path)
    } else {
        ResolvedFixMode::Stdout
    };
    Ok(ResolvedFix {
        input,
        stdin_file_name: args.stdin_file_name,
        mode,
        selectors: FixSelectors {
            rules: args.rules.into_iter().collect(),
            fixes: args.fixes.into_iter().collect(),
        },
        quiet: args.quiet,
        analysis,
        resources: resolve_semantic_resources("fix", args.resources)?,
    })
}

#[cfg(feature = "analysis")]
pub(super) fn validate_analysis_output(
    format: crate::cli::LintOutputFormat,
    pretty: bool,
) -> Result<(), CliError> {
    if pretty && matches!(format, crate::cli::LintOutputFormat::Text) {
        return Err(CliError::InvalidInput(
            "--pretty requires JSON output; use `--format json --pretty`".to_string(),
        ));
    }
    Ok(())
}

#[cfg(feature = "analysis")]
fn validate_stdin_file_name(
    input: &ResolvedInput,
    stdin_file_name: Option<&Path>,
) -> Result<(), CliError> {
    if stdin_file_name.is_some() && !matches!(input, ResolvedInput::Stdin) {
        return Err(CliError::InvalidInput(
            "--stdin-file-name is only valid when reading from stdin".to_string(),
        ));
    }
    Ok(())
}

#[cfg(feature = "analysis")]
fn validate_analysis_args(args: &crate::cli::AnalysisCliArgs) -> Result<(), CliError> {
    validate_runtime_args(&args.runtime)?;
    for rule in &args.enable_rules {
        if args.disable_rules.contains(rule) {
            return Err(CliError::InvalidInput(format!(
                "lint rule `{rule}` cannot be both enabled and disabled"
            )));
        }
    }
    Ok(())
}
