//! Native font context construction, platform font discovery, and lazy raw-SVG
//! font loading for graphical render preparation.

use crate::cli::{FontCliArgs, FontSource, FontSystemKind};
use crate::error::{CliError, FontBudgetActivity};
use merman::OperationControl;
use merman::model::resources::ResourceProfile;
use merman::svg::export::{NativeFontContext, NativeFontError, NativeFontOptions};
use std::path::Path;

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
pub(super) struct PreparedRawSvgFonts {
    options: NativeFontOptions,
    system: Option<FontSystemKind>,
    sources: Vec<FontSource>,
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
pub(super) type RawSvgFontLoader<'a> = dyn FnMut(bool, &OperationControl) -> Result<Option<NativeFontContext>, NativeFontError>
    + Send
    + 'a;

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
impl PreparedRawSvgFonts {
    pub(super) fn new(
        args: &FontCliArgs,
        cwd: &Path,
        profile: ResourceProfile,
        use_system: bool,
    ) -> Self {
        Self {
            options: native_font_options(args, cwd, profile, use_system),
            system: args.system,
            sources: args.sources.clone(),
        }
    }

    pub(super) fn prepare_export<T>(
        &self,
        prepare: impl FnOnce(&mut RawSvgFontLoader<'_>) -> Result<T, merman::svg::export::ExportError>,
    ) -> Result<T, CliError> {
        use merman::svg::export::ExportError;

        let mut loader_failed = false;
        let mut loader_used_platform = false;
        let result = prepare(&mut |needs_fonts, control| {
            if self.sources.is_empty() && (!needs_fonts || !self.options.system_fonts) {
                return Ok(None);
            }
            let mut options = self.options.clone();
            options.system_fonts &= needs_fonts;
            load_native_font_context(options, self.system, control)
                .map(Some)
                .map_err(|(error, used_platform)| {
                    loader_failed = true;
                    loader_used_platform = used_platform;
                    error
                })
        });
        result.map_err(|error| match error {
            ExportError::FontSourceUnavailable if !self.options.system_fonts => {
                CliError::InvalidInput(
                    "--font-system off requires explicit fonts to paint SVG text; provide --font-file or --font-dir".to_owned(),
                )
            }
            ExportError::NativeFont(error) if loader_failed => {
                load_error(error, &self.sources, loader_used_platform)
            }
            ExportError::NativeFont(error) => {
                CliError::native_font(error, FontBudgetActivity::Paint, false)
            }
            other => merman::RenderError::from(other).into(),
        })
    }
}

pub(super) fn native_font_options(
    args: &FontCliArgs,
    cwd: &Path,
    profile: ResourceProfile,
    use_system: bool,
) -> NativeFontOptions {
    let mut options = NativeFontOptions::default().with_system_fonts(use_system);
    if let Some(maximum) = args.max_bytes {
        options.limits.max_bytes = maximum;
    } else if cfg!(target_os = "macos")
        && use_system
        && matches!(
            profile,
            ResourceProfile::TrustedNative | ResourceProfile::UnboundedForTrustedInput
        )
    {
        // Apple Color Emoji and a CJK collection can exceed 256 MiB together.
        options.limits.max_bytes = 384 * 1024 * 1024;
    }
    if let Some(maximum) = args.max_measurements {
        options.limits.max_measurements = maximum;
    }
    for source in &args.sources {
        let resolve = |path: &std::path::PathBuf| {
            if path.is_absolute() {
                path.clone()
            } else {
                cwd.join(path)
            }
        };
        options = match source {
            FontSource::File(path) => options.with_font_file(resolve(path)),
            FontSource::Directory(path) => options.with_font_dir(resolve(path)),
        };
    }
    options
}

pub(super) fn load_cli_font_context(
    options: NativeFontOptions,
    system: Option<FontSystemKind>,
    sources: &[FontSource],
    outlined_svg: bool,
    control: &OperationControl,
) -> Result<NativeFontContext, CliError> {
    #[cfg(feature = "bundled-fonts")]
    let limits = options.limits.clone();
    let result = load_native_font_context(options, system, control);
    #[cfg(feature = "bundled-fonts")]
    let result = match result {
        Err((NativeFontError::EmptyFontSet, _)) if outlined_svg && sources.is_empty() => {
            NativeFontContext::from_font_bytes(
                merman::svg::export::bundled_font_data(),
                limits,
                control,
            )
            .map_err(|error| (error, false))
        }
        result => result,
    };
    crate::operation::checkpoint(control, merman::OperationPhase::Admission)?;
    result.map_err(|(error, used_platform)| {
        if outlined_svg && matches!(error, NativeFontError::EmptyFontSet) {
            return CliError::NativeFontOperational(format!(
                "{error}\nhelp: --svg-outlines removes viewer font dependencies but still requires a font at render time; install a font package or provide --font-file or --font-dir"
            ));
        }
        load_error(error, sources, used_platform)
    })
}

fn load_native_font_context(
    options: NativeFontOptions,
    system: Option<FontSystemKind>,
    control: &OperationControl,
) -> Result<NativeFontContext, (NativeFontError, bool)> {
    #[cfg(feature = "platform-system-font-query")]
    {
        if options.system_fonts && FontSystemKind::platform_selected(system) {
            if system == Some(FontSystemKind::Platform) {
                return options
                    .load_platform(control)
                    .map_err(|error| (error, true));
            }
            return match options.clone().load_platform(control) {
                Err(NativeFontError::PlatformDiscoveryUnavailable { .. }) => {
                    options.load(control).map_err(|error| (error, false))
                }
                result => result.map_err(|error| (error, true)),
            };
        }
    }
    #[cfg(not(feature = "platform-system-font-query"))]
    let _ = system;
    options.load(control).map_err(|error| (error, false))
}

fn load_error(error: NativeFontError, sources: &[FontSource], used_platform: bool) -> CliError {
    let path = match (&error, sources) {
        (
            NativeFontError::Limit {
                resource: "font-bytes",
                ..
            },
            [FontSource::File(path) | FontSource::Directory(path)],
        ) => Some(path.clone()),
        _ => None,
    };
    CliError::native_font(error, FontBudgetActivity::Load(path), used_platform)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{FontMeasurementKind, RenderFormat};
    use crate::invocation::{ResolvedFontContext, resolve_mermaid_font_context};

    #[test]
    fn system_and_explicit_font_loads_report_the_same_byte_quota() {
        use std::path::PathBuf;

        let font = PathBuf::from("example.ttf");
        for (resource, expected) in [
            ("font-bytes", Some(font.as_path())),
            ("system-font-bytes", None),
        ] {
            let error = load_error(
                NativeFontError::Limit {
                    resource,
                    actual: 129,
                    limit: 128,
                },
                &[FontSource::File(font.clone())],
                false,
            );
            assert!(matches!(
                error,
                CliError::NativeFontByteLimit {
                    activity: FontBudgetActivity::Load(path),
                    actual: 129,
                    maximum: 128,
                } if path.as_deref() == expected
            ));
        }
    }

    #[test]
    fn bounded_system_discovery_limits_report_actionable_help() {
        let error = load_error(
            NativeFontError::Limit {
                resource: "system-cmap-bytes",
                actual: 67_108_865,
                limit: 67_108_864,
            },
            &[],
            false,
        );
        assert_eq!(error.exit_code(), std::process::ExitCode::from(3));
        let rendered = error.to_string();
        assert!(
            rendered.contains("native font limit system-cmap-bytes exceeded: 67108865 > 67108864")
        );
        assert!(!rendered.contains("I/O error:"));
        assert!(!rendered.contains("--font-max-bytes"));
        #[cfg(feature = "platform-system-font-query")]
        assert!(rendered.contains("--font-system platform"));
        #[cfg(not(feature = "platform-system-font-query"))]
        {
            assert!(rendered.contains(
                "cargo install merman-cli --locked --features platform-system-font-default"
            ));
            assert!(rendered.contains("prebuilt release archive"));
        }
        assert!(rendered.contains("--font-file"));

        let platform_table = load_error(
            NativeFontError::Limit {
                resource: "system-cmap-table-bytes",
                actual: 1_048_577,
                limit: 1_048_576,
            },
            &[],
            true,
        );
        assert_eq!(platform_table.exit_code(), std::process::ExitCode::from(3));
        let rendered_platform = platform_table.to_string();
        assert!(
            rendered_platform
                .contains("native font limit system-cmap-table-bytes exceeded: 1048577 > 1048576")
        );
        assert!(!rendered_platform.contains("Retry with --font-system platform"));
        assert!(rendered_platform.contains("--font-file"));
    }

    #[cfg(feature = "platform-system-font-query")]
    #[test]
    fn explicit_provider_takes_precedence_over_the_compiled_default() {
        let selects_platform = FontSystemKind::platform_selected;
        assert!(selects_platform(Some(FontSystemKind::Platform)));
        assert!(!selects_platform(Some(FontSystemKind::Bounded)));
        assert!(!selects_platform(Some(FontSystemKind::Off)));
        let platform_default = cfg!(any(
            feature = "platform-system-font-default",
            all(windows, feature = "windows-platform-font-default")
        ));
        assert_eq!(selects_platform(Some(FontSystemKind::On)), platform_default);
        assert_eq!(selects_platform(None), platform_default);
    }

    #[test]
    fn deterministic_svg_policies_do_not_prepare_a_font_context() {
        let policies = [
            FontCliArgs::default(),
            FontCliArgs {
                measurement: Some(FontMeasurementKind::Deterministic),
                ..Default::default()
            },
            FontCliArgs {
                system: Some(FontSystemKind::Off),
                ..Default::default()
            },
        ];
        for policy in policies {
            let context = resolve_mermaid_font_context(
                &policy,
                RenderFormat::Svg,
                #[cfg(feature = "outlined-svg")]
                false,
                None,
                false,
            )
            .unwrap();
            assert!(
                matches!(context, ResolvedFontContext::None),
                "deterministic layout must not acquire fonts"
            );
        }
    }

    #[test]
    fn all_native_font_discovery_failures_share_operational_diagnostics() {
        let errors = [
            "system-cmap-bytes",
            "system-cmap-table-bytes",
            "system-font-table-bytes",
            "system-cmap-subtables",
            "system-snapshot-files",
            "font-faces",
            "font-selections",
        ]
        .map(|resource| NativeFontError::Limit {
            resource,
            actual: 2,
            limit: 1,
        });
        for error in errors.into_iter().chain([
            NativeFontError::EmptyFontSet,
            NativeFontError::PlatformDiscoveryUnavailable {
                service: "test-catalog",
            },
            NativeFontError::SystemDiscoveryUnavailable,
        ]) {
            let message = error.to_string();
            let check = |error: CliError, expected_prefix: &str| {
                assert_eq!(error.exit_code(), std::process::ExitCode::from(3));
                let output = error.to_string();
                assert!(output.starts_with(expected_prefix), "{output}");
                assert!(
                    output.contains("\nhelp:") && output.contains("--font-file"),
                    "{output}"
                );
            };
            check(load_error(error.clone(), &[], false), &message);
            check(merman::RenderError::from(error.clone()).into(), &message);
            #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
            {
                use merman::svg::export::ExportError;
                let export = || ExportError::NativeFont(error.clone());
                let render_error = merman::RenderError::from(export());
                let export_prefix = if matches!(error, NativeFontError::Limit { .. }) {
                    assert!(matches!(
                        render_error,
                        merman::RenderError::ResourceLimitExceeded(ref limit)
                            if limit.id == "native_font_resources"
                    ));
                    "resource limit `native_font_resources` exceeded"
                } else {
                    &message
                };
                check(render_error.into(), export_prefix);
                let raw = PreparedRawSvgFonts::new(
                    &FontCliArgs::default(),
                    Path::new("."),
                    ResourceProfile::TrustedNative,
                    true,
                );
                check(
                    raw.prepare_export::<()>(|_| Err(export())).unwrap_err(),
                    &message,
                );
            }
        }
    }

    #[test]
    fn unbounded_profile_keeps_the_trusted_system_font_allowance() {
        let cwd = std::env::current_dir().unwrap();
        let trusted = native_font_options(
            &FontCliArgs::default(),
            &cwd,
            ResourceProfile::TrustedNative,
            true,
        );
        let unbounded = native_font_options(
            &FontCliArgs::default(),
            &cwd,
            ResourceProfile::UnboundedForTrustedInput,
            true,
        );
        assert_eq!(trusted.limits.max_bytes, unbounded.limits.max_bytes);
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[test]
    fn raw_svg_font_loader_preserves_the_first_terminal_exit_status() {
        use merman::OperationPhase;
        use merman::model::{
            OperationResourceDomain, OperationResourceLimitExceeded, OperationResourceProvenance,
        };
        use merman::svg::export::ExportError;
        use std::{process::ExitCode, time::Duration};

        let fonts = PreparedRawSvgFonts::new(
            &FontCliArgs {
                sources: vec![FontSource::File("unused.ttf".into())],
                system: Some(FontSystemKind::Off),
                ..Default::default()
            },
            Path::new("."),
            ResourceProfile::TrustedNative,
            false,
        );
        let load_error = |control: &OperationControl| {
            fonts
                .prepare_export(|load| load(true, control).map(drop).map_err(ExportError::from))
                .expect_err("the terminal must stop font loading")
        };

        let requested = OperationControl::new();
        requested.cancel();
        let error = load_error(&requested);
        assert_eq!(error.exit_code(), ExitCode::from(130));
        assert_eq!(
            error.to_string(),
            "operation cancelled during admission: requested"
        );

        let expired = OperationControl::new().with_deadline(Duration::ZERO);
        let error = load_error(&expired);
        assert_eq!(error.exit_code(), ExitCode::from(1));
        assert_eq!(
            error.to_string(),
            "operation cancelled during admission: deadline_exceeded"
        );

        let limited = OperationControl::new();
        let first = limited.terminate_resource_limit(OperationResourceLimitExceeded {
            id: "native_font_bytes",
            phase: OperationPhase::Admission,
            resource_phase: "native-font-load",
            limit: 1,
            consumed: 0,
            requested: 2,
            provenance: OperationResourceProvenance::new(OperationResourceDomain::Export, None, []),
        });
        limited.cancel();
        let error = load_error(&limited);
        assert_eq!(error.exit_code(), ExitCode::from(3));
        assert_eq!(error.to_string(), first.to_string());
    }
}
