use crate::cli::NativeThemeCliArgs;
use crate::error::{CliError, InputRole};
use crate::input::{InputLimit, InputReadError};
use crate::invocation::ResolvedInput;
use merman::theme::{BuiltinPreset, ThemeCompiler, ThemeError, ThemePrecedence, ThemeSelection};
use merman::{OperationControl, OperationPhase};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::invocation::{ResolvedDestination, ResolvedThemeCheck};
use crate::runtime::{RunContext, SharedWriter};
use merman::theme::{Category, ContrastRow, ResolvedThemeV2, ThemeNotice};
#[cfg(feature = "svg")]
use merman::theme::{Color, ThemeOutcome, ThemeOutcomeNotice};
use serde::Serialize;
use std::fmt::Write as _;

#[derive(Debug, Clone)]
pub(crate) enum ThemeInput {
    Preset(BuiltinPreset),
    Mermaid(&'static str),
    Document(ResolvedInput),
}

impl ThemeInput {
    pub(crate) fn parse(value: PathBuf) -> Self {
        if value == Path::new("-") {
            return Self::Document(ResolvedInput::Stdin);
        }
        if let Some(id) = bare_theme_name(&value) {
            if let Some(preset) = BuiltinPreset::from_id(id) {
                return Self::Preset(preset);
            }
            if let Some(&theme) = merman::supported_themes()
                .iter()
                .find(|&&theme| theme == id)
            {
                return Self::Mermaid(theme);
            }
        }
        Self::Document(ResolvedInput::File(value))
    }
}

fn bare_theme_name(path: &Path) -> Option<&str> {
    // Compare the whole argument so prefixes, separators, `.` and `..` keep file semantics.
    if path.file_name() != Some(path.as_os_str())
        || path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
    {
        return None;
    }
    path.to_str()
}

pub(crate) fn validate_bare_document_name(
    args: &NativeThemeCliArgs,
    cwd: &Path,
) -> Result<(), CliError> {
    let Some(ThemeInput::Document(ResolvedInput::File(path))) = &args.theme else {
        return Ok(());
    };
    let Some(id) = bare_theme_name(path) else {
        return Ok(());
    };
    if cwd.join(path).is_file() {
        return Ok(());
    }
    let presets = BuiltinPreset::ALL
        .iter()
        .map(|preset| preset.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let suggestion = BuiltinPreset::suggest_id(id)
        .map(|suggestion| format!(". Did you mean `{suggestion}`?"))
        .unwrap_or_default();
    Err(CliError::InvalidInput(format!(
        "invalid value {} for '--theme <ID_OR_PATH>': expected a Theme v2 JSON file, '-' for stdin, a Merman preset ({presets}), or a Mermaid theme ({}){suggestion}",
        crate::error::safe_path(path),
        merman::supported_themes().join(", ")
    )))
}

#[cfg(feature = "svg")]
pub(crate) fn parse_background(value: &str) -> Result<Color, String> {
    merman::theme::parse_css_color(value)
        .ok_or_else(|| "expected a CSS color or 'transparent'".to_owned())
}

pub(crate) fn prepare(
    args: &NativeThemeCliArgs,
    stdin: &mut dyn Read,
    control: &OperationControl,
) -> Result<Option<ThemeSelection>, CliError> {
    let theme = match &args.theme {
        Some(ThemeInput::Preset(preset)) => ThemeSelection::preset(*preset, args.appearance),
        Some(ThemeInput::Document(input)) => {
            let compiler = ThemeCompiler::new();
            let bytes = read_document(input.file(), stdin, &compiler, control)?;
            compiler
                .parse_json(&bytes)
                .and_then(|document| match args.theme_precedence {
                    ThemePrecedence::Host => compiler
                        .compile(&document, args.appearance)
                        .map(ThemeSelection::compiled),
                    ThemePrecedence::Source => ThemeSelection::document(document, args.appearance),
                })
                .map_err(invalid_document)?
        }
        Some(ThemeInput::Mermaid(_)) | None => return Ok(None),
    };
    crate::operation::checkpoint(control, OperationPhase::Admission)?;
    Ok(Some(theme.with_precedence(args.theme_precedence)))
}

fn invalid_document(error: ThemeError) -> CliError {
    CliError::InvalidInput(format!("invalid theme document {}", format_error(&error)))
}

fn write_invalid_document_json(
    stdout: &SharedWriter,
    message: String,
    path: Option<&str>,
    line: Option<usize>,
    column: Option<usize>,
) -> Result<i32, CliError> {
    crate::diagnostics::write_json_stdout(
        &serde_json::json!({
            "ok": false,
            "line": line,
            "column": column,
            "path": path,
            "message": message,
        }),
        true,
        stdout,
    )?;
    Ok(2)
}

fn read_document(
    path: Option<&Path>,
    stdin: &mut dyn Read,
    compiler: &ThemeCompiler,
    control: &OperationControl,
) -> Result<Vec<u8>, CliError> {
    let limit = InputLimit::new("max_theme_encoded_bytes", Some(compiler.max_bytes()));
    if let Some(path) = path {
        crate::io::read_named_bytes_file_controlled(path, "theme document", limit, control)
    } else {
        crate::input::read_bytes_with_limit_controlled(stdin, "theme stdin", limit, None, control)
            .map_err(|error| match error {
                InputReadError::Cancelled(cancelled) => CliError::cancelled(cancelled),
                error => CliError::auxiliary_input(error),
            })
    }
}

fn format_error(error: &ThemeError) -> String {
    let message = match error.path() {
        Some(path) => format!("at {path}: {error}"),
        None => error.to_string(),
    };
    merman::normalize_terminal_diagnostic(&message)
}

pub(crate) fn list(json: bool, color: bool, stdout: &SharedWriter) -> Result<(), CliError> {
    let catalog =
        merman::theme::catalog().map_err(|error| CliError::Io(std::io::Error::other(error)))?;
    if json {
        return crate::diagnostics::write_json_stdout(catalog, true, stdout);
    }

    let mut output = String::new();
    for preset in &catalog.presets {
        let category = match preset.category {
            Category::Reading => "reading",
            Category::Editor => "editor",
            Category::Art => "art",
            Category::Custom => "custom",
        };
        let appearances = preset
            .appearances
            .iter()
            .map(|appearance| appearance.as_str())
            .collect::<Vec<_>>()
            .join("/");
        let _ = write!(
            output,
            "{:<12} {} · {} · {} (default {})",
            preset.id.as_str(),
            preset.name,
            category,
            appearances,
            preset.default_appearance
        );
        for swatch in preset.swatches {
            if color {
                let [r, g, b, _] = swatch.channels();
                let _ = write!(output, " \x1b[48;2;{r};{g};{b}m  \x1b[0m");
            } else {
                let _ = write!(output, " {swatch}");
            }
        }
        let _ = writeln!(output, "\n             {}", preset.description);
    }
    let _ = writeln!(
        output,
        "\nMermaid themes: {}",
        catalog.mermaid_themes.join(", ")
    );
    crate::io::write_stdout(output.as_bytes(), stdout)
}

pub(crate) fn export(
    preset: BuiltinPreset,
    minimal: bool,
    output: ResolvedDestination,
    publications: &crate::output::PublicationGuards,
    context: &mut RunContext,
) -> Result<(), CliError> {
    let mut document = if minimal {
        let template =
            serde_json::to_value(preset.minimal_document()).map_err(CliError::json_output)?;
        serde_json::to_string_pretty(&template).map_err(CliError::json_output)?
    } else {
        preset.json().trim_end().to_owned()
    };
    document.push('\n');
    let control = context.operation_control().clone();
    crate::io::write_output(
        &output,
        document.as_bytes(),
        &control,
        publications,
        &context.stdout,
        context.publication.as_mut(),
    )
}

pub(crate) fn check(args: ResolvedThemeCheck, context: &mut RunContext) -> Result<i32, CliError> {
    let control = context.operation_control().clone();
    let compiler = ThemeCompiler::new();
    let document = match read_document(
        args.input.file(),
        context.stdin.as_mut(),
        &compiler,
        &control,
    ) {
        Ok(document) => document,
        Err(CliError::Input {
            role: InputRole::Auxiliary,
            error,
        }) if args.json && matches!(error.as_ref(), InputReadError::LimitExceeded { .. }) => {
            crate::operation::checkpoint(&control, OperationPhase::Emit)?;
            return write_invalid_document_json(
                &context.stdout,
                error.to_string(),
                Some("."),
                None,
                None,
            );
        }
        Err(error) => return Err(error),
    };
    let resolved = compiler.parse_json(&document).and_then(|document| {
        let appearances = match args.appearance {
            Some(appearance) => vec![appearance],
            None => compiler.available_appearances(&document)?,
        };
        let primary = match appearances.as_slice() {
            [appearance] => Some(*appearance),
            _ => compiler.default_appearance(&document)?,
        };
        let resolved = appearances
            .into_iter()
            .map(|appearance| compiler.compile(&document, Some(appearance)))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((primary, resolved))
    });
    crate::operation::checkpoint(&control, OperationPhase::Emit)?;
    let (primary, resolved) = match resolved {
        Ok(resolved) => resolved,
        Err(error) if args.json => {
            return write_invalid_document_json(
                &context.stdout,
                error.to_string(),
                error.path(),
                error.line(),
                error.column(),
            );
        }
        Err(error) => return Err(invalid_document(error)),
    };
    #[derive(Serialize)]
    struct AppearanceDetails<'a> {
        resolved: &'a ResolvedThemeV2,
        contrast: [ContrastRow; 13],
        notices: &'a [ThemeNotice],
        detailed_contrast: Vec<ContrastRow>,
    }

    #[derive(Serialize)]
    struct AppearanceReport<'a> {
        ok: bool,
        #[serde(flatten)]
        details: AppearanceDetails<'a>,
    }

    let reports = resolved
        .iter()
        .map(|theme| {
            let notices = theme.notices();
            AppearanceReport {
                ok: !args.strict_contrast
                    || !notices
                        .iter()
                        .any(|notice| matches!(notice, ThemeNotice::LowContrast { .. })),
                details: AppearanceDetails {
                    resolved: theme,
                    contrast: theme.contrast_rows(),
                    notices,
                    detailed_contrast: theme.detailed_contrast_rows(),
                },
            }
        })
        .collect::<Vec<_>>();
    let all_appearances_ok = reports.iter().all(|report| report.ok);
    let no_default_notice = primary.is_none().then_some(
        "Notice: This theme omits default_appearance. Pass --appearance <name> when rendering, or set default_appearance in the JSON.",
    );
    if args.json {
        #[derive(Serialize)]
        struct CheckResult<'a> {
            ok: bool,
            #[serde(flatten)]
            primary_details: &'a AppearanceDetails<'a>,
            #[serde(skip_serializing_if = "Option::is_none")]
            appearances: Option<&'a [AppearanceReport<'a>]>,
        }

        let primary = reports
            .iter()
            .find(|report| Some(report.details.resolved.appearance()) == primary)
            .unwrap_or(&reports[0]);
        crate::diagnostics::write_json_stdout(
            &CheckResult {
                ok: all_appearances_ok,
                primary_details: &primary.details,
                appearances: (reports.len() > 1).then_some(reports.as_slice()),
            },
            true,
            &context.stdout,
        )?;
        if let Some(notice) = no_default_notice {
            crate::diagnostics::DiagnosticSink::new(false, &context.stderr).info(notice);
        }
    } else {
        let mut output = String::new();
        for (index, report) in reports.iter().enumerate() {
            if index > 0 {
                output.push('\n');
            }
            let _ = writeln!(
                output,
                "Theme appearance: {}\n",
                report.details.resolved.appearance()
            );
            let _ = writeln!(
                output,
                "{:<22} {:<20} WCAG ratio",
                "Foreground", "Background"
            );
            for row in &report.details.detailed_contrast {
                let _ = writeln!(
                    output,
                    "{:<22} {:<20} {:.2}:1",
                    row.foreground, row.background, row.ratio
                );
            }
            for notice in report.details.notices {
                let _ = writeln!(output, "Warning: {}", format_notice(notice));
            }
        }
        if let Some(notice) = no_default_notice {
            let _ = writeln!(output, "\n{notice}");
        }
        crate::io::write_stdout(output.as_bytes(), &context.stdout)?;
    }
    Ok(i32::from(!all_appearances_ok))
}

fn format_notice(notice: &ThemeNotice) -> String {
    match notice {
        ThemeNotice::LowContrast {
            foreground,
            background,
            ratio,
            minimum,
        } => format!("{foreground} on {background} has {ratio:.2}:1 contrast (target {minimum}:1)"),
        ThemeNotice::ContrastAdjusted { foreground, color } => {
            format!("adjusted {foreground} to {color} for contrast")
        }
        ThemeNotice::AppearancePolarityMismatch { appearance, family } => {
            family.as_ref().map_or_else(
                || format!("canvas polarity does not match the {appearance} appearance"),
                |family| {
                    format!("{family} canvas polarity does not match the {appearance} appearance")
                },
            )
        }
    }
}

#[cfg(feature = "svg")]
pub(crate) fn report_outcome(
    outcome: &ThemeOutcome,
    quiet: bool,
    chart: Option<u64>,
    stderr: &SharedWriter,
) {
    if quiet || outcome.notices.is_empty() {
        return;
    }
    let location = chart.map_or_else(
        || "theme".to_owned(),
        |chart| format!("chart {chart} theme"),
    );
    let sink = crate::diagnostics::DiagnosticSink::new(false, stderr);
    for notice in outcome.notices.iter().take(3) {
        let message = match notice {
            ThemeOutcomeNotice::Compilation(notice) => format_notice(notice),
            ThemeOutcomeNotice::Rendering(message) => (*message).to_owned(),
        };
        sink.info(merman::normalize_terminal_diagnostic(&format!(
            "{location}: {message}"
        )));
    }
    if outcome.notices.len() > 3 {
        sink.info(format!(
            "{location}: {} more notices",
            outcome.notices.len() - 3
        ));
    }
}
