use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path};

use merman::{
    OperationControl, RenderError, RenderOutput, RenderRequest, Renderer, ResourceLimitCause,
    SourcePresentationConfig, SvgEnvironment, SvgRequest,
    svg::{
        RenderCapability, RenderCapabilityPolicy, RenderResourcePolicy, ResourceLimitId,
        SvgOutputPolicy, SvgPipelinePreset,
    },
    theme::{Appearance, ThemeSelection},
};
use serde_json::Value;

use crate::error::{Error, Result};
use crate::options::{Options, PipelineMode, SanitizeMode, ThemeMode};

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum RenderedDiagram {
    Single(String),
    RustdocTheme { light: String, dark: String },
}

impl RenderedDiagram {
    pub(crate) fn variants(&self) -> merman_doc::SvgVariants<'_> {
        match self {
            Self::Single(svg) => merman_doc::SvgVariants::Single(svg),
            Self::RustdocTheme { light, dark } => {
                merman_doc::SvgVariants::RustdocTheme { light, dark }
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum DiagramOrigin {
    Inline,
    Include,
}

pub(crate) fn source_preview(source: &str) -> String {
    let preview = source
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("<empty>");
    const MAX_PREVIEW_CHARS: usize = 80;
    if preview.chars().count() <= MAX_PREVIEW_CHARS {
        return preview.to_string();
    }

    let mut out = preview.chars().take(MAX_PREVIEW_CHARS).collect::<String>();
    out.push_str("...");
    out
}

pub(crate) fn render_mermaid_diagram(
    source: &str,
    index: usize,
    options: &Options,
    namespace: &str,
    origin: DiagramOrigin,
) -> Result<RenderedDiagram> {
    let base_id = match &options.id_prefix {
        Some(prefix) => format!("{prefix}-{namespace}-{index}"),
        None => format!("{namespace}-{index}"),
    };
    match options.theme {
        ThemeMode::Rustdoc => {
            let light = render_mermaid_svg(
                source,
                index,
                options,
                &format!("{base_id}-light"),
                Some("default"),
                None,
                "rustdoc light theme",
                origin,
            )?;
            let dark = render_mermaid_svg(
                source,
                index,
                options,
                &format!("{base_id}-dark"),
                Some("dark"),
                None,
                "rustdoc dark theme",
                origin,
            )?;
            Ok(RenderedDiagram::RustdocTheme { light, dark })
        }
        ThemeMode::Mermaid => {
            let svg = render_mermaid_svg(
                source,
                index,
                options,
                &base_id,
                None,
                None,
                "Mermaid theme",
                origin,
            )?;
            Ok(RenderedDiagram::Single(svg))
        }
        ThemeMode::Preset(preset) => {
            let supported = preset.supported_appearances();
            if supported.contains(&Appearance::Light) && supported.contains(&Appearance::Dark) {
                let light = render_mermaid_svg(
                    source,
                    index,
                    options,
                    &format!("{base_id}-light"),
                    None,
                    Some(ThemeSelection::preset(preset, Some(Appearance::Light))),
                    &format!("Merman theme `{}` (light)", preset.as_str()),
                    origin,
                )?;
                let dark = render_mermaid_svg(
                    source,
                    index,
                    options,
                    &format!("{base_id}-dark"),
                    None,
                    Some(ThemeSelection::preset(preset, Some(Appearance::Dark))),
                    &format!("Merman theme `{}` (dark)", preset.as_str()),
                    origin,
                )?;
                Ok(RenderedDiagram::RustdocTheme { light, dark })
            } else {
                let svg = render_mermaid_svg(
                    source,
                    index,
                    options,
                    &base_id,
                    None,
                    Some(ThemeSelection::preset(
                        preset,
                        Some(preset.default_appearance()),
                    )),
                    &format!("Merman theme `{}`", preset.as_str()),
                    origin,
                )?;
                Ok(RenderedDiagram::Single(svg))
            }
        }
        ThemeMode::Fixed(theme) => {
            let svg = render_mermaid_svg(
                source,
                index,
                options,
                &base_id,
                Some(theme),
                None,
                theme,
                origin,
            )?;
            Ok(RenderedDiagram::Single(svg))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_mermaid_svg(
    source: &str,
    index: usize,
    options: &Options,
    diagram_id: &str,
    site_theme: Option<&str>,
    native_theme: Option<ThemeSelection>,
    context: &str,
    origin: DiagramOrigin,
) -> Result<String> {
    let resources = options.resource_policy()?;
    let mut engine = merman::MermaidEngine::new();
    if site_theme.is_some() || options.layout.is_some() {
        let mut config = SourcePresentationConfig::empty_object();
        if let Some(theme) = site_theme {
            config.set_value("theme", Value::String(theme.to_string()));
        }
        if let Some(layout) = &options.layout {
            config.set_value("layout", Value::String(layout.clone()));
        }
        engine = engine.with_site_config(config);
    }

    let policy = SvgOutputPolicy {
        preset: match options.pipeline {
            PipelineMode::Parity => SvgPipelinePreset::Parity,
            PipelineMode::Readable => SvgPipelinePreset::Readable,
            PipelineMode::ResvgSafe => SvgPipelinePreset::ResvgSafe,
        },
        root_background_color: Some(options.background.clone()),
        ..Default::default()
    };
    let pipeline = Some(match options.sanitize {
        SanitizeMode::Strict => policy.pipeline().with_browser_inline_contract(diagram_id),
        SanitizeMode::Off => policy.pipeline().with_rebased_ids(diagram_id),
    });
    // Cargo can link optional services enabled by other consumers of the facade.
    let mut capability_policy = RenderCapabilityPolicy::unrestricted();
    for (capability, enabled) in [
        (
            RenderCapability::LayoutCytoscape,
            cfg!(feature = "layout-cytoscape"),
        ),
        (
            RenderCapability::LayoutDagre,
            cfg!(feature = "layout-dagre"),
        ),
        (RenderCapability::LayoutElk, cfg!(feature = "layout-elk")),
        (
            RenderCapability::LayoutShoal,
            cfg!(feature = "layout-shoal"),
        ),
        (RenderCapability::ParitySvg, cfg!(feature = "parity-svg")),
        (RenderCapability::RoughSvg, cfg!(feature = "rough-svg")),
        (RenderCapability::Math, cfg!(feature = "math")),
    ] {
        if !enabled {
            capability_policy = capability_policy.with_denied(capability);
        }
    }
    let legacy = options.compat.is_mermaid_12();
    let prefer_shoal = options.prefer_shoal.unwrap_or(!legacy)
        && options.layout.is_none()
        && cfg!(feature = "layout-shoal");
    let mut request = SvgRequest {
        environment: SvgEnvironment::deterministic()
            .with_capability_policy(capability_policy)
            .with_resource_policy(resources),
        pipeline,
        options: merman::svg::SvgRenderOptions {
            diagram_id: Some(diagram_id.to_string()),
            ..Default::default()
        },
        ..Default::default()
    }
    .with_prefer_shoal_layout(prefer_shoal);
    if let Some(theme) = native_theme {
        request = request.with_native_theme(theme);
    }
    let request = if cfg!(feature = "parity-svg") {
        request.with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity)
    } else {
        request
    };
    let rendered = Renderer::builder()
        .with_prefer_shoal_layout(prefer_shoal)
        .build()
        .expect("default renderer configuration is valid")
        .with_presentation_engine(engine)
        .with_compatibility_policy(options.compat)
        .render(RenderRequest::svg(source, OperationControl::new(), request))
        .map_err(|err| {
            let hint = match &err {
                RenderError::ResourceLimitExceeded(limit)
                    if limit.id == ResourceLimitId::MaxLayoutWorkUnits.as_str()
                        && limit.cause == ResourceLimitCause::Ceiling =>
                {
                    "; set a larger `max_layout_work_units` integer on `#[merman_rustdoc::merman(...)]`; `actual` reports where rendering stopped, not the total work required"
                }
                RenderError::Svg(error)
                    if matches!(origin, DiagramOrigin::Inline)
                        && error.missing_capability() == Some(RenderCapability::Math) =>
                {
                    "; enable the `math` feature on the `merman-rustdoc` dependency"
                }
                RenderError::Svg(error)
                    if matches!(origin, DiagramOrigin::Inline)
                        && error.missing_capability() == Some(RenderCapability::ParitySvg) =>
                {
                    "; enable the `parity-svg` feature on the `merman-rustdoc` dependency"
                }
                _ => "",
            };
            let diagnostic = match origin {
                DiagramOrigin::Inline => err.to_string(),
                DiagramOrigin::Include => include_render_diagnostic(&err),
            };
            Error::new(format!(
                "failed to render Mermaid diagram #{} for rustdoc ({context}): {diagnostic}{hint}",
                index + 1
            ))
        })?;
    let RenderOutput::Svg(svg) = rendered else {
        unreachable!("SVG request must return SVG output");
    };
    svg.map(|output| output.into_parts().0).ok_or_else(|| {
        Error::new(format!(
            "Mermaid diagram #{} did not produce SVG output",
            index + 1
        ))
    })
}

fn include_render_diagnostic(error: &RenderError) -> String {
    use merman::model::family::diagram_type_family_kind;
    use merman::svg::RenderError as SvgError;

    // Include diagnostics may only interpolate catalog entries and known backend names.
    match error {
        RenderError::Svg(SvgError::UnsupportedLayoutBackend {
            backend,
            diagram_type,
        }) => {
            let family = diagram_type_family_kind(diagram_type).unwrap_or("unknown");
            let backend = match *backend {
                "shoal" | "dagre" | "elk" | "cose-bilkent" | "grid" | "layered" | "tala"
                | "tidy-tree" => *backend,
                _ => "unknown",
            };
            format!(
                "layout backend `{backend}` is unsupported for the included `{family}` diagram. Remove the layout from frontmatter or the init directive, or scope it to a supported family."
            )
        }
        RenderError::Svg(SvgError::MissingCapability {
            capability,
            diagram_type,
        }) => {
            let family = diagram_type_family_kind(diagram_type).unwrap_or("unknown");
            let backend = match capability {
                RenderCapability::LayoutCytoscape => " (layout `cose-bilkent`)",
                RenderCapability::LayoutDagre => " (layout `dagre`)",
                RenderCapability::LayoutElk => " (layout `elk`)",
                RenderCapability::LayoutShoal => " (layout `shoal`)",
                _ => "",
            };
            format!(
                "render session lacks capability `{capability}` for the included `{family}` diagram{backend}. Enable the `{capability}` feature on the `merman-rustdoc` dependency."
            )
        }
        RenderError::NoDiagram
        | RenderError::Cancelled(_)
        | RenderError::ResourceLimitExceeded(_) => error.to_string(),
        RenderError::Parse(error) if error.is_resource_limit() => {
            "resource limit exceeded while parsing the Mermaid include".to_owned()
        }
        RenderError::Parse(error) => {
            let details = error.terminal_diagnostic_details();
            if details.code == "merman.parse.unsupported_diagram"
                && let Some(diagram_type) = details.diagram_type.as_deref()
                && let Some(family) = merman::diagram_family_capabilities().iter().find(|family| {
                    family.diagram_type == diagram_type
                        && !family.has_semantic_parser
                        && !family.has_render_parser
                })
                && let Some(selector) = merman::diagram_family_selectors()
                    .iter()
                    .find(|selector| selector.logical_family_kind == family.logical_family_kind)
            {
                return format!(
                    "Unsupported diagram type: {}. Enable the `{}` or `all-diagrams` Cargo feature on the `merman-rustdoc` dependency.",
                    family.diagram_type, selector.feature
                );
            }
            "failed to parse the included Mermaid source".to_owned()
        }
        _ => "the included Mermaid source could not be rendered".to_owned(),
    }
}

pub(crate) fn read_include_mmd(path: &str, options: &Options) -> Result<String> {
    let base = std::env::var_os("CARGO_MANIFEST_DIR")
        .filter(|base| !base.is_empty())
        .ok_or_else(|| Error::new("Mermaid includes require CARGO_MANIFEST_DIR"))?;
    read_include_mmd_at(Path::new(&base), path, options.resource_policy()?)
}

fn read_include_mmd_at(base: &Path, path: &str, policy: RenderResourcePolicy) -> Result<String> {
    let relative = relative_include_path(path)?;
    let root =
        fs::canonicalize(base).map_err(|err| include_io_error("resolve the root of", err))?;
    let canonical =
        fs::canonicalize(root.join(relative)).map_err(|err| include_io_error("resolve", err))?;
    if !canonical.starts_with(&root) {
        return Err(Error::new(
            "Mermaid include must stay within the crate root",
        ));
    }

    let max_bytes = policy
        .value(ResourceLimitId::MaxSourceBytes)
        .map(|limit| limit as u64);
    let metadata =
        fs::symlink_metadata(&canonical).map_err(|err| include_io_error("inspect", err))?;
    check_include_metadata(&metadata, max_bytes)?;
    let file = File::open(&canonical).map_err(|err| include_io_error("open", err))?;
    let metadata = file
        .metadata()
        .map_err(|err| include_io_error("inspect", err))?;
    check_include_metadata(&metadata, max_bytes)?;

    let read_ceiling = max_bytes.map_or(u64::MAX, |max| max.saturating_add(1));
    let mut bytes = Vec::new();
    file.take(read_ceiling)
        .read_to_end(&mut bytes)
        .map_err(|err| include_io_error("read", err))?;
    check_include_size(bytes.len() as u64, max_bytes)?;
    String::from_utf8(bytes).map_err(|error| {
        Error::new(format!(
            "Mermaid include is not valid UTF-8 (invalid byte sequence at offset {})",
            error.utf8_error().valid_up_to()
        ))
    })
}

fn relative_include_path(path: &str) -> Result<&Path> {
    let invalid =
        || Error::new("Mermaid include must be a relative file path within the crate root");
    // Recognize Windows roots even on Unix. Keep native relative path spelling for ordinary names.
    if path.starts_with('\\')
        || matches!(path.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic())
        || path.contains('\0')
        || (cfg!(windows) && path.contains(':'))
    {
        return Err(invalid());
    }
    let path = Path::new(path);
    let mut depth = 0usize;
    for component in path.components() {
        match component {
            #[cfg(windows)]
            Component::Normal(name) if is_windows_device_name(name) => return Err(invalid()),
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir if depth > 0 => depth -= 1,
            _ => return Err(invalid()),
        }
    }
    if depth == 0 {
        return Err(invalid());
    }
    Ok(path)
}

#[cfg(windows)]
fn is_windows_device_name(name: &std::ffi::OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return true;
    };
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let stem = stem.to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

fn check_include_metadata(metadata: &fs::Metadata, max_bytes: Option<u64>) -> Result<()> {
    if !metadata.is_file() {
        return Err(Error::new("Mermaid include must be a regular file"));
    }
    check_include_size(metadata.len(), max_bytes)
}

fn check_include_size(bytes: u64, max_bytes: Option<u64>) -> Result<()> {
    if let Some(max) = max_bytes
        && bytes > max
    {
        return Err(Error::new(format!(
            "Mermaid include exceeds `{}`: observed {bytes} bytes, maximum {max}",
            ResourceLimitId::MaxSourceBytes.as_str()
        )));
    }
    Ok(())
}

fn include_io_error(action: &str, error: io::Error) -> Error {
    Error::new(format!(
        "failed to {action} Mermaid include: {}",
        error.kind()
    ))
}

pub(crate) fn stable_hash(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[cfg(test)]
mod include_tests {
    use super::*;

    #[test]
    #[cfg(feature = "diagram-pie")]
    fn included_pie_reports_the_layout_without_quoting_the_source() {
        let message = render_mermaid_diagram(
            "---\nconfig:\n  layout: shoal\n---\npie\n\"private label\" : 1",
            0,
            &Options::default(),
            "private-id",
            DiagramOrigin::Include,
        )
        .unwrap_err()
        .to_string();
        assert!(
            message.contains("`shoal`") && message.contains("`pie`"),
            "{message}"
        );
        assert!(!message.contains("private"), "{message}");
    }

    #[test]
    fn include_layout_diagnostics_only_show_known_names() {
        use merman::svg::RenderError as SvgError;
        let diagnostic = |error| include_render_diagnostic(&RenderError::Svg(error));
        let message = diagnostic(SvgError::UnsupportedLayoutBackend {
            backend: "shoal",
            diagram_type: "pie".into(),
        });
        for expected in ["`shoal`", "`pie`", "scope"] {
            assert!(message.contains(expected), "{message}");
        }
        let message = diagnostic(SvgError::MissingCapability {
            capability: RenderCapability::LayoutElk,
            diagram_type: "flowchart-elk".into(),
        });
        for expected in ["`elk`", "`flowchart`", "`layout-elk`", "merman-rustdoc"] {
            assert!(message.contains(expected), "{message}");
        }
        for error in [
            SvgError::UnsupportedLayoutBackend {
                backend: "private/source.mmd",
                diagram_type: "private fragment".into(),
            },
            SvgError::MissingCapability {
                capability: RenderCapability::LayoutDagre,
                diagram_type: "private fragment".into(),
            },
        ] {
            assert!(!diagnostic(error).contains("private"));
        }
    }

    #[test]
    fn rustdoc_include_paths_stay_relative_to_the_crate() {
        for path in [
            "tests/diagram.mmd",
            "./diagram.mmd",
            "tests/../diagram.mmd",
            "tests/流程.mmd",
        ] {
            assert_eq!(relative_include_path(path).unwrap(), Path::new(path));
        }
        for path in [
            "",
            ".",
            "tests/..",
            "../notes.mmd",
            "tests/../../notes.mmd",
            "/notes.mmd",
            r"\notes.mmd",
            r"C:notes.mmd",
            r"C:\notes.mmd",
            "notes\0.mmd",
        ] {
            assert!(relative_include_path(path).is_err(), "{path:?}");
        }
        #[cfg(windows)]
        for path in ["fixtures/AUX.mmd", "fixtures/lpt².mmd", "fixtures/CONIN$"] {
            assert!(relative_include_path(path).is_err(), "{path:?}");
        }
    }

    #[test]
    fn rustdoc_include_checks_files_limits_and_utf8() {
        let directory = tempfile::tempdir().unwrap();
        let base = directory.path();
        let fixtures = base.join("fixtures");
        fs::create_dir(&fixtures).unwrap();
        let contents = "\u{FEFF}flowchart TD\r\nA[流程] --> B\r\n";
        fs::write(fixtures.join("diagram.mmd"), contents).unwrap();
        fs::write(fixtures.join("invalid.mmd"), [b'a', 0xff]).unwrap();
        let policy = RenderResourcePolicy::trusted_native();
        let exact = policy
            .with_limit(ResourceLimitId::MaxSourceBytes, contents.len())
            .unwrap();
        let below = policy
            .with_limit(ResourceLimitId::MaxSourceBytes, contents.len() - 1)
            .unwrap();

        assert_eq!(
            read_include_mmd_at(base, "./fixtures/diagram.mmd", exact).unwrap(),
            contents
        );
        assert_eq!(
            read_include_mmd_at(base, "fixtures/../fixtures/diagram.mmd", exact).unwrap(),
            contents
        );
        #[cfg(windows)]
        assert_eq!(
            read_include_mmd_at(base, r"fixtures\diagram.mmd", exact).unwrap(),
            contents
        );
        assert!(
            read_include_mmd_at(base, "fixtures/diagram.mmd", below)
                .unwrap_err()
                .to_string()
                .contains("max_source_bytes")
        );
        assert!(
            read_include_mmd_at(base, "fixtures/invalid.mmd", exact)
                .unwrap_err()
                .to_string()
                .contains("UTF-8 (invalid byte sequence at offset 1)")
        );
        assert!(
            read_include_mmd_at(base, "fixtures", exact)
                .unwrap_err()
                .to_string()
                .contains("regular file")
        );
    }

    #[cfg(unix)]
    #[test]
    fn rustdoc_include_resolves_symlinks_within_the_crate() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("crate");
        fs::create_dir(&root).unwrap();
        let local = root.join("diagram.mmd");
        let neighbor = directory.path().join("neighbor.mmd");
        let content = "flowchart TD\nA-->B\n";
        fs::write(&local, content).unwrap();
        fs::write(&neighbor, content).unwrap();
        std::os::unix::fs::symlink(&local, root.join("local.mmd")).unwrap();
        std::os::unix::fs::symlink(&neighbor, root.join("neighbor.mmd")).unwrap();
        let policy = RenderResourcePolicy::trusted_native();

        assert_eq!(
            read_include_mmd_at(&root, "local.mmd", policy).unwrap(),
            content
        );
        let error = read_include_mmd_at(&root, "neighbor.mmd", policy).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Mermaid include must stay within the crate root"
        );
    }

    #[test]
    fn rustdoc_include_errors_omit_path_and_source_details() {
        let directory = tempfile::tempdir().unwrap();
        let missing = "fixture-does-not-exist.mmd";
        let error = read_include_mmd_at(
            directory.path(),
            missing,
            RenderResourcePolicy::trusted_native(),
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("failed to resolve Mermaid include"),
            "{error}"
        );
        assert!(!error.contains(missing), "{error}");
        assert!(
            !error.contains(directory.path().to_str().unwrap()),
            "{error}"
        );

        let marker = "inert diagnostic fixture";
        let error = RenderError::Svg(merman::svg::RenderError::InvalidModel {
            message: marker.to_owned(),
        });
        assert!(error.to_string().contains(marker));
        assert!(!include_render_diagnostic(&error).contains(marker));
    }
}

#[cfg(all(
    test,
    any(
        feature = "diagram-flowchart",
        feature = "diagram-class",
        feature = "diagram-sequence"
    )
))]
mod tests {
    use super::*;

    fn render(source: &str, index: usize, options: Options) -> Result<RenderedDiagram> {
        render_mermaid_diagram(
            source,
            index,
            &options,
            "merman-rustdoc-test",
            DiagramOrigin::Inline,
        )
    }

    #[cfg(all(
        feature = "native-compact",
        not(feature = "parity-svg"),
        feature = "diagram-flowchart",
        feature = "layout-shoal"
    ))]
    #[test]
    fn compact_inline_scopes_ids_and_marker_references_per_embedding() {
        let mut page_ids = std::collections::BTreeSet::new();
        for (index, sanitize) in [
            SanitizeMode::Strict,
            SanitizeMode::Strict,
            SanitizeMode::Off,
        ]
        .into_iter()
        .enumerate()
        {
            let options = Options {
                sanitize,
                theme: ThemeMode::Mermaid,
                ..Default::default()
            };
            let RenderedDiagram::Single(svg) =
                render("flowchart LR\nA --> B", index, options).unwrap()
            else {
                panic!("expected one SVG")
            };
            let document = roxmltree::Document::parse(&svg).unwrap();
            let scope = format!("merman-rustdoc-test-{index}");
            assert_eq!(
                document.root_element().attribute("id"),
                Some(format!("{scope}-{scope}").as_str())
            );
            let ids = document
                .descendants()
                .filter_map(|node| node.attribute("id"))
                .collect::<std::collections::BTreeSet<_>>();
            assert!(ids.len() > 1, "{svg}");
            for id in &ids {
                assert!(
                    id.starts_with(&scope) && page_ids.insert(id.to_string()),
                    "{id}"
                );
            }
            let marker = document
                .descendants()
                .find_map(|node| node.attribute("marker-end"))
                .unwrap();
            assert!(
                ids.contains(
                    marker
                        .strip_prefix("url(#")
                        .unwrap()
                        .strip_suffix(')')
                        .unwrap()
                )
            );
        }
    }

    #[cfg(all(
        feature = "native-compact",
        not(feature = "parity-svg"),
        feature = "diagram-flowchart",
        feature = "layout-shoal"
    ))]
    #[test]
    fn readable_requires_parity_on_compact_only_builds() {
        let options = Options {
            pipeline: PipelineMode::Readable,
            ..Default::default()
        };
        let error = render("flowchart LR\nA --> B", 0, options)
            .unwrap_err()
            .to_string();
        assert!(error.contains("lacks capability `parity-svg`"), "{error}");
    }

    #[cfg(feature = "diagram-flowchart")]
    #[test]
    fn rustdoc_layout_requests_follow_the_owner_features() {
        for (layout, body, (required, enabled)) in [
            (
                "dagre",
                "flowchart LR\nA --> B",
                ("layout-dagre", cfg!(feature = "layout-dagre")),
            ),
            (
                "elk",
                "flowchart LR\nA --> B",
                ("layout-elk", cfg!(feature = "layout-elk")),
            ),
            (
                "shoal",
                "flowchart LR\nA --> B",
                ("layout-shoal", cfg!(feature = "layout-shoal")),
            ),
            #[cfg(feature = "diagram-architecture")]
            (
                "cose-bilkent",
                "architecture-beta\nservice api(server)[API]",
                ("layout-cytoscape", cfg!(feature = "layout-cytoscape")),
            ),
        ] {
            let source = format!("---\nconfig:\n  layout: {layout}\n---\n{body}");
            let result = render(&source, 0, Options::default());
            if enabled {
                result.unwrap();
            } else {
                let error = result.unwrap_err().to_string();
                assert!(
                    error.contains(&format!("lacks capability `{required}`")),
                    "{error}"
                );
            }
        }
    }

    #[cfg(feature = "diagram-sequence")]
    #[test]
    fn rustdoc_math_follows_the_owner_feature() {
        let result = render("sequenceDiagram\nA->>B: $$x^2$$", 0, Options::default());
        if cfg!(feature = "math") {
            result.unwrap();
        } else {
            let error = result.unwrap_err().to_string();
            assert!(error.contains("lacks capability `math`"), "{error}");
        }
    }

    #[test]
    #[cfg(all(
        feature = "diagram-flowchart",
        any(
            feature = "layout-dagre",
            feature = "layout-elk",
            feature = "layout-shoal"
        )
    ))]
    fn default_rustdoc_theme_renders_light_and_dark_svgs() {
        let source = "flowchart TD\nA[Plain source] --> B[Themed]";
        let rendered = render(source, 0, Options::default()).unwrap();

        let RenderedDiagram::RustdocTheme { light, dark } = rendered else {
            panic!("expected rustdoc theme variants");
        };
        assert!(light.contains(r#"id="merman-rustdoc-test-0"#));
        assert!(light.contains("-light"));
        assert!(dark.contains("-dark"));
        assert_ne!(light, dark);
    }

    #[test]
    #[cfg(all(
        feature = "diagram-flowchart",
        any(feature = "layout-dagre", feature = "layout-elk")
    ))]
    fn fixed_theme_renders_single_svg() {
        let source = "flowchart TD\nA[Plain source] --> B[Themed]";
        let rendered = render(
            source,
            0,
            Options {
                theme: ThemeMode::Fixed("dark"),
                ..Options::default()
            },
        )
        .unwrap();

        assert!(matches!(rendered, RenderedDiagram::Single(_)));
    }

    #[test]
    #[cfg(all(
        feature = "diagram-class",
        any(feature = "layout-dagre", feature = "layout-elk")
    ))]
    #[cfg(feature = "parity-svg")]
    fn default_pipeline_keeps_one_browser_label_representation() {
        let source = r#"classDiagram
    EventConsumer <|.. OnClickConsumer
    OnClick <.. OnClickConsumer : uses
"#;
        let rendered = render(
            source,
            0,
            Options {
                theme: ThemeMode::Fixed("default"),
                ..Options::default()
            },
        )
        .unwrap();

        let RenderedDiagram::Single(svg) = rendered else {
            panic!("expected fixed theme to render one SVG");
        };
        assert!(svg.contains("<foreignObject"), "{svg}");
        assert!(
            !svg.contains(r#"data-merman-foreignobject="fallback""#),
            "default rustdoc output must not add a second visible label representation: {svg}"
        );
        assert!(
            svg.contains(r#"class="edge-thickness-normal edge-pattern-dashed relation""#),
            "expected dotted Class relations to keep Mermaid's dashed edge pattern: {svg}"
        );
        assert!(
            svg.contains(".edge-pattern-dashed{stroke-dasharray:3;}"),
            "expected Class SVG to include Mermaid's shared dashed-edge CSS: {svg}"
        );
    }

    #[test]
    #[cfg(all(feature = "diagram-class", feature = "layout-elk"))]
    fn nested_class_diagram_uses_offline_defaults_and_respects_explicit_limits() {
        let source = concat!(
            "---\nconfig:\n  layout: elk\n---\n",
            include_str!("../tests/fixtures/class_nested_namespaces.mmd")
        );
        let strict = Options::parse(quote::quote! {
            resource_profile = "interactive", max_layout_work_units = 800_000
        })
        .unwrap();
        let error = render(source, 0, strict).unwrap_err();
        assert!(
            error.to_string().contains("max_layout_work_units"),
            "{error}"
        );
        assert!(
            error
                .to_string()
                .contains("set a larger `max_layout_work_units`"),
            "{error}"
        );

        let explicit = Options::parse(quote::quote! {
            resource_profile = "interactive", max_layout_work_units = 2_000_000
        })
        .unwrap();
        let default_render = render(source, 0, Options::default()).unwrap();
        let interactive =
            Options::parse(quote::quote! { resource_profile = "interactive" }).unwrap();
        let interactive_render = render(source, 0, interactive).unwrap();
        assert_eq!(default_render, interactive_render);
        let explicit_render = render(source, 0, explicit).unwrap();
        for rendered in [&default_render, &explicit_render] {
            let RenderedDiagram::RustdocTheme { light, dark } = rendered else {
                panic!("expected both rustdoc theme variants");
            };
            for svg in [light, dark] {
                let document = roxmltree::Document::parse(svg).unwrap();
                assert_eq!(document.root_element().tag_name().name(), "svg");
                assert!(svg.contains("C19"));
            }
        }
        let RenderedDiagram::RustdocTheme { light, dark } = default_render else {
            unreachable!()
        };
        let RenderedDiagram::RustdocTheme {
            light: explicit_light,
            dark: explicit_dark,
        } = explicit_render
        else {
            unreachable!()
        };
        assert_eq!(light, explicit_light);
        assert_eq!(dark, explicit_dark);
    }

    #[test]
    #[cfg(feature = "diagram-flowchart")]
    fn resource_profile_applies_to_source_admission_before_svg_rendering() {
        let source_limit = merman::svg::RenderResourcePolicy::interactive()
            .value(merman::svg::ResourceLimitId::MaxSourceBytes)
            .unwrap();
        let source = format!("flowchart TD\nA-->B\n%%{}\n", " ".repeat(source_limit));
        let strict = Options::parse(quote::quote! { resource_profile = "interactive" }).unwrap();
        let error = render(&source, 0, strict).unwrap_err();
        assert!(error.to_string().contains("max_source_bytes"), "{error}");
        assert!(
            !error
                .to_string()
                .contains("set a larger `max_layout_work_units`")
        );

        #[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
        {
            let options = Options::parse(quote::quote! { theme = "default" }).unwrap();
            assert!(matches!(
                render(&source, 0, options).unwrap(),
                RenderedDiagram::Single(_)
            ));
        }
    }

    #[test]
    #[cfg(all(
        feature = "diagram-flowchart",
        any(feature = "layout-dagre", feature = "layout-elk")
    ))]
    #[cfg(feature = "parity-svg")]
    fn readable_pipeline_remains_an_explicit_fallback_overlay_option() {
        let rendered = render(
            "flowchart TD\nA[Start] --> B[Done]",
            0,
            Options {
                pipeline: PipelineMode::Readable,
                theme: ThemeMode::Fixed("default"),
                ..Options::default()
            },
        )
        .unwrap();

        let RenderedDiagram::Single(svg) = rendered else {
            panic!("expected fixed theme to render one SVG");
        };
        assert!(
            svg.contains(r#"data-merman-foreignobject="fallback""#),
            "explicit readable output should retain SVG text fallbacks: {svg}"
        );
    }

    #[test]
    #[cfg(all(
        feature = "diagram-flowchart",
        any(feature = "layout-dagre", feature = "layout-elk")
    ))]
    fn source_level_theme_overrides_rustdoc_theme() {
        let source = r#"%%{init: {"theme": "default"}}%%
flowchart TD
A[Source theme] --> B[Rustdoc theme]
"#;
        let source_default = render(
            source,
            0,
            Options {
                theme: ThemeMode::Fixed("default"),
                ..Options::default()
            },
        )
        .unwrap();
        let rustdoc = render(source, 0, Options::default()).unwrap();

        let RenderedDiagram::Single(source_default_svg) = source_default else {
            panic!("expected fixed theme to render one SVG");
        };
        let RenderedDiagram::RustdocTheme { light, dark } = rustdoc else {
            panic!("expected rustdoc theme variants");
        };

        assert_eq!(
            strip_theme_suffixes(&source_default_svg),
            strip_theme_suffixes(&light)
        );
        assert_eq!(
            strip_theme_suffixes(&source_default_svg),
            strip_theme_suffixes(&dark)
        );
    }

    #[test]
    #[cfg(all(
        feature = "diagram-flowchart",
        feature = "layout-shoal",
        feature = "native-compact"
    ))]
    fn layout_and_compat_options_render_under_default_compact_profile() {
        let rendered = render(
            "flowchart LR\nA[Start] --> B[End]",
            0,
            Options {
                theme: ThemeMode::Mermaid,
                layout: Some("shoal".to_string()),
                prefer_shoal: Some(true),
                compat: merman::CompatibilityPolicy::Mermaid13,
                ..Options::default()
            },
        )
        .unwrap();
        assert!(matches!(rendered, RenderedDiagram::Single(_)));
    }

    #[test]
    #[cfg(all(
        feature = "diagram-flowchart",
        any(feature = "layout-shoal", feature = "layout-dagre"),
        feature = "parity-svg"
    ))]
    fn theme_v2_dual_and_single_appearance_presets_render_expected_variants() {
        let source = "flowchart LR\nA[Start] --> B[End]";

        let dual = render(
            source,
            0,
            Options {
                theme: ThemeMode::Preset(merman::theme::BuiltinPreset::Studio),
                ..Options::default()
            },
        )
        .unwrap();
        let RenderedDiagram::RustdocTheme { light, dark } = dual else {
            panic!("dual-appearance Theme v2 preset must emit light and dark rustdoc variants");
        };
        assert_ne!(light, dark);

        let single = render(
            source,
            0,
            Options {
                theme: ThemeMode::Preset(merman::theme::BuiltinPreset::Blueprint),
                ..Options::default()
            },
        )
        .unwrap();
        assert!(matches!(single, RenderedDiagram::Single(_)));
    }

    #[test]
    #[cfg(all(
        feature = "diagram-flowchart",
        feature = "layout-shoal",
        feature = "parity-svg"
    ))]
    fn compat_mermaid12_enables_yaml_anchors_and_prefer_shoal_override() {
        let source = concat!(
            "---\n",
            "anchor: &shared default\n",
            "config:\n",
            "  theme: *shared\n",
            "---\n",
            "flowchart TD\n",
            "A --> B\n",
        );

        assert!(
            render(source, 0, Options::default()).is_err(),
            "default Mermaid 13 compatibility must reject YAML anchors"
        );
        let rendered = render(
            source,
            0,
            Options {
                compat: merman::CompatibilityPolicy::Mermaid12,
                prefer_shoal: Some(true),
                ..Options::default()
            },
        )
        .unwrap();
        assert!(matches!(rendered, RenderedDiagram::RustdocTheme { .. }));
    }

    #[cfg(all(
        feature = "diagram-flowchart",
        any(feature = "layout-dagre", feature = "layout-elk")
    ))]
    fn strip_theme_suffixes(svg: &str) -> String {
        svg.replace("-light", "").replace("-dark", "")
    }
}
