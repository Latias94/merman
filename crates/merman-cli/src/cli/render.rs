use super::parsers::*;
use super::{NativeThemeCliArgs, OperationCliArgs, ResourceCliArgs, SourceCliArgs};
use clap::builder::{EnumValueParser, PossibleValue, TypedValueParser};
use clap::{Args as ClapArgs, ValueEnum, ValueHint};
use std::path::PathBuf;

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug, ClapArgs)]
pub(crate) struct RenderArgs {
    /// Input Mermaid file. Use `-` for stdin.
    #[arg(value_name = "INPUT", value_hint = ValueHint::FilePath)]
    pub(crate) input: Option<PathBuf>,

    /// Output file. Use `-` for stdout.
    #[arg(
        short = 'o',
        long,
        value_name = "OUTPUT",
        value_hint = ValueHint::FilePath,
        help_heading = "Render input and output"
    )]
    pub(crate) output: Option<PathBuf>,

    /// Fit Shoal or Kanban placement toward --width in CSS pixels when supported (experimental).
    #[cfg(all(
        feature = "svg",
        any(feature = "layout-shoal", feature = "diagram-kanban")
    ))]
    #[arg(
        long,
        requires = "container_width",
        help_heading = "Layout viewport",
        hide_short_help = true
    )]
    pub(crate) fit_width: bool,

    /// Replay an optional Shoal preview layout frame from a JSON file.
    #[cfg(feature = "layout-shoal")]
    #[arg(long, value_name = "PATH", value_hint = ValueHint::FilePath, help_heading = "Render input and output", hide_short_help = true)]
    pub(crate) preview_frame_in: Option<PathBuf>,

    /// Write a captured Shoal preview layout frame to a new JSON file when available.
    #[cfg(feature = "layout-shoal")]
    #[arg(long, value_name = "PATH", value_hint = ValueHint::FilePath, help_heading = "Render input and output", hide_short_help = true)]
    pub(crate) preview_frame_out: Option<PathBuf>,

    /// Interpret the input as Mermaid source or an existing SVG document for PNG, JPEG, or PDF output.
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[arg(
        long = "input-kind",
        value_enum,
        help_heading = "Render input and output"
    )]
    pub(crate) input_kind: Option<RenderInputKind>,

    #[command(flatten)]
    pub(crate) options: NativeRenderOptions,

    #[command(flatten)]
    pub(crate) resources: ResourceCliArgs,

    #[command(flatten)]
    pub(crate) operation: OperationCliArgs,
}

/// Keeps render help changes local to `render`, even for shared flattened arguments.
pub(crate) fn configure_render_help(command: clap::Command) -> clap::Command {
    let output = if cfg!(feature = "svg") {
        "merman-cli render diagram.mmd -o diagram.svg"
    } else {
        "merman-cli render diagram.mmd -o diagram.txt"
    };
    let format = if cfg!(feature = "png") {
        "merman-cli render diagram.mmd --format png --scale 2"
    } else if cfg!(feature = "ascii") {
        "merman-cli render diagram.mmd --format unicode -o -"
    } else {
        "merman-cli render diagram.mmd --svg-pipeline resvg-safe"
    };
    let examples = format!("EXAMPLES:\n  {output}\n  merman-cli render -\n  {format}");

    let command = command.mut_args(|argument| match argument.get_long() {
        Some(
            "config-file" | "theme-precedence" | "font-family" | "font-file" | "font-dir"
            | "font-measurement" | "font-system" | "jpeg-quality",
        ) => argument.hide_short_help(true),
        Some("svg-pipeline" | "native-math-fallback") => argument.hide_short_help(false),
        _ => argument,
    });
    #[cfg(feature = "ascii")]
    let command = command.after_long_help(format!(
        "{examples}\n  merman-cli render diagram.mmd --format unicode --resource-limit max_ascii_layout_work_units=64000000\n  merman-cli render diagram.mmd --format unicode --resource-profile unbounded-for-trusted-input --operation-timeout-ms 30000\n\nASCII resource controls:\n  Increase a single limit with --resource-limit; it does not guarantee completion.\n  The unbounded profile removes all policy budgets, retaining hard guards.\n  The optional timeout is cooperative and independent of resource budgets.\n  No operation deadline is set unless --operation-timeout-ms is supplied."
    ));
    command.after_help(examples)
}

#[cfg(feature = "markdown")]
#[derive(Debug, ClapArgs)]
pub(crate) struct BatchArgs {
    /// Input Markdown file. Use `-` for stdin.
    #[arg(value_name = "INPUT", value_hint = ValueHint::FilePath)]
    pub(crate) input: Option<PathBuf>,

    /// Logical source file name for Markdown read from stdin.
    #[arg(
        long = "stdin-file-name",
        value_hint = ValueHint::FilePath,
        help_heading = "Batch input and output"
    )]
    pub(crate) stdin_file_name: Option<PathBuf>,

    /// Tool-owned directory for the rewritten document and generated artifacts.
    #[arg(
        short = 'o',
        long = "output-dir",
        value_hint = ValueHint::DirPath,
        help_heading = "Batch input and output"
    )]
    pub(crate) output_dir: Option<PathBuf>,

    #[cfg(feature = "parallel-markdown")]
    /// Maximum number of Markdown charts rendered concurrently.
    #[arg(
        short = 'j',
        long = "jobs",
        value_parser = parse_positive_usize,
        help_heading = "Batch input and output"
    )]
    pub(crate) jobs: Option<usize>,

    #[command(flatten)]
    pub(crate) options: BatchRenderOptions,

    #[command(flatten)]
    pub(crate) resources: ResourceCliArgs,

    #[command(flatten)]
    pub(crate) operation: OperationCliArgs,
}

#[cfg(feature = "svg")]
#[derive(Debug, Clone, Default, ClapArgs)]
pub(crate) struct RenderCliArgs {
    #[cfg(feature = "native-fonts")]
    #[command(flatten)]
    pub(crate) fonts: FontCliArgs,

    /// Default Mermaid font family or CSS family list. Diagram configuration can override it.
    #[arg(long, value_name = "FAMILY", help_heading = "Mermaid configuration")]
    pub(crate) font_family: Option<String>,

    #[cfg(feature = "svg")]
    /// Math renderer override. Unspecified uses the compiled default; `ratex` requires `math`.
    #[arg(
        long = "math-renderer",
        value_enum,
        help_heading = "Merman renderer controls",
        hide_short_help = true
    )]
    pub(crate) math_renderer: Option<MathRendererKind>,

    #[cfg(feature = "svg")]
    /// Available container width for size-sensitive layouts.
    #[arg(
        short = 'w',
        long = "width",
        value_parser = parse_positive_f64,
        help_heading = "Layout viewport"
    )]
    pub(crate) container_width: Option<f64>,

    #[cfg(feature = "svg")]
    /// Available container height for size-sensitive layouts.
    #[arg(
        short = 'H',
        long = "height",
        value_parser = parse_positive_f64,
        help_heading = "Layout viewport"
    )]
    pub(crate) container_height: Option<f64>,

    #[cfg(feature = "svg")]
    /// Root SVG id and internal marker prefix.
    #[arg(
        short = 'I',
        long = "svg-id",
        help_heading = "SVG output",
        hide_short_help = true
    )]
    pub(crate) svg_id: Option<String>,

    #[cfg(feature = "svg")]
    /// Stabilize rough/hand-drawn rendering where supported.
    #[arg(
        long = "hand-drawn-seed",
        help_heading = "Deterministic rendering",
        hide_short_help = true
    )]
    pub(crate) hand_drawn_seed: Option<u64>,
}

#[cfg(feature = "svg")]
#[derive(Debug, Clone, ClapArgs)]
pub(crate) struct LayoutRenderCliArgs {
    /// Math renderer override. Unspecified uses the compiled default; `ratex` requires `math`.
    #[arg(long = "math-renderer", value_enum, help_heading = "Layout controls")]
    pub(crate) math_renderer: Option<MathRendererKind>,

    /// Available container width for size-sensitive layouts.
    #[arg(
        short = 'w',
        long = "width",
        value_parser = parse_positive_f64,
        help_heading = "Layout viewport"
    )]
    pub(crate) container_width: Option<f64>,

    /// Available container height for size-sensitive layouts.
    #[arg(
        short = 'H',
        long = "height",
        value_parser = parse_positive_f64,
        help_heading = "Layout viewport"
    )]
    pub(crate) container_height: Option<f64>,
}

#[cfg(feature = "native-fonts")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum FontMeasurementKind {
    Deterministic,
    Native,
}

#[cfg(feature = "native-fonts")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum FontSystemKind {
    Off,
    /// Enable the build's default system font provider.
    #[cfg(feature = "system-fonts")]
    On,
    /// Use Merman's bounded system font discovery.
    #[cfg(feature = "platform-system-font-query")]
    Bounded,
    /// Query the platform's font catalog. Platform metadata access is outside Merman's scan limits.
    #[cfg(feature = "platform-system-font-query")]
    Platform,
}

#[cfg(feature = "native-fonts")]
impl FontSystemKind {
    pub(crate) const fn platform_is_default() -> bool {
        cfg!(feature = "platform-system-font-default")
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            #[cfg(feature = "system-fonts")]
            Self::On => "on",
            #[cfg(feature = "platform-system-font-query")]
            Self::Bounded => "bounded",
            #[cfg(feature = "platform-system-font-query")]
            Self::Platform => "platform",
        }
    }

    #[cfg(feature = "platform-system-font-query")]
    pub(crate) fn platform_selected(selection: Option<Self>) -> bool {
        match selection {
            Some(Self::Bounded | Self::Off) => false,
            Some(Self::Platform) => true,
            Some(Self::On) | None => Self::platform_is_default(),
        }
    }
}

#[cfg(feature = "native-fonts")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FontSource {
    File(PathBuf),
    Directory(PathBuf),
}

#[cfg(feature = "native-fonts")]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FontCliArgs {
    pub(crate) sources: Vec<FontSource>,
    pub(crate) measurement: Option<FontMeasurementKind>,
    pub(crate) system: Option<FontSystemKind>,
    pub(crate) max_bytes: Option<usize>,
    pub(crate) max_measurements: Option<usize>,
}

#[cfg(feature = "native-fonts")]
#[derive(ClapArgs)]
struct FontArgumentDefinitions {
    /// Load a local font file and enable native Mermaid text measurement; repeatable, earlier sources take precedence.
    #[arg(long = "font-file", value_name = "PATH", value_hint = ValueHint::FilePath, help_heading = "Native fonts")]
    font_file: Vec<PathBuf>,
    /// Load fonts from a bounded directory scan and enable native Mermaid text measurement; repeatable.
    #[arg(long = "font-dir", value_name = "PATH", value_hint = ValueHint::DirPath, help_heading = "Native fonts")]
    font_dir: Vec<PathBuf>,
    /// SVG defaults to deterministic measurement. PNG/JPEG/PDF default to native measurement and fall back to deterministic measurement for unsupported CSS.
    #[arg(long = "font-measurement", value_enum, help_heading = "Native fonts")]
    font_measurement: Option<FontMeasurementKind>,
    /// Control system font discovery; native encoded output enables it by default. Explicit font sources stay closed unless on is selected.
    #[cfg_attr(
        not(feature = "system-fonts"),
        arg(
            help = "System font discovery is unavailable in this build. Use --font-file or --font-dir for native text measurement."
        )
    )]
    #[cfg_attr(
        feature = "platform-system-font-query",
        arg(help = concat!(
            "Control system font discovery. Native encoded output enables it by default. ",
            "The values on, bounded, and platform enable system fallback for explicit fonts."
        ))
    )]
    #[arg(long = "font-system", value_enum, help_heading = "Native fonts")]
    font_system: Option<FontSystemKind>,
    /// Byte budget for the entire native font context, including explicit and selected system fonts
    /// (default 256 MiB, or 384 MiB on macOS with system fonts and a trusted input profile).
    /// Use bytes or a case-insensitive K/KB/KiB, M/MB/MiB, or G/GB/GiB suffix (powers of 1024), such as 256MiB.
    #[arg(
        long = "font-max-bytes",
        value_name = "SIZE",
        value_parser = parse_font_max_bytes,
        value_hint = ValueHint::Other,
        help_heading = "Native fonts",
        hide_short_help = true
    )]
    font_max_bytes: Option<usize>,
    /// Maximum uncached native font shaping probes per diagram (default: 16384); independent of --resource-profile.
    #[arg(
        long = "font-max-measurements",
        value_name = "COUNT",
        value_hint = ValueHint::Other,
        help_heading = "Native fonts",
        hide_short_help = true
    )]
    font_max_measurements: Option<usize>,
}

#[cfg(feature = "native-fonts")]
impl clap::Args for FontCliArgs {
    fn augment_args(command: clap::Command) -> clap::Command {
        FontArgumentDefinitions::augment_args(command)
    }

    fn augment_args_for_update(command: clap::Command) -> clap::Command {
        FontArgumentDefinitions::augment_args_for_update(command)
    }
}

#[cfg(feature = "native-fonts")]
impl clap::FromArgMatches for FontCliArgs {
    fn from_arg_matches(matches: &clap::ArgMatches) -> Result<Self, clap::Error> {
        let mut sources = Vec::new();
        for (name, directory) in [("font_file", false), ("font_dir", true)] {
            if let (Some(indices), Some(paths)) =
                (matches.indices_of(name), matches.get_many::<PathBuf>(name))
            {
                sources.extend(indices.zip(paths).map(|(index, path)| {
                    (
                        index,
                        if directory {
                            FontSource::Directory(path.clone())
                        } else {
                            FontSource::File(path.clone())
                        },
                    )
                }));
            }
        }
        sources.sort_by_key(|(index, _)| *index);
        Ok(Self {
            sources: sources.into_iter().map(|(_, source)| source).collect(),
            measurement: matches
                .get_one::<FontMeasurementKind>("font_measurement")
                .copied(),
            system: matches.get_one::<FontSystemKind>("font_system").copied(),
            max_bytes: matches.get_one::<usize>("font_max_bytes").copied(),
            max_measurements: matches.get_one::<usize>("font_max_measurements").copied(),
        })
    }

    fn update_from_arg_matches(&mut self, matches: &clap::ArgMatches) -> Result<(), clap::Error> {
        *self = Self::from_arg_matches(matches)?;
        Ok(())
    }
}

#[cfg(feature = "svg")]
impl LayoutRenderCliArgs {
    pub(crate) fn into_render_args(self) -> RenderCliArgs {
        RenderCliArgs {
            font_family: None,
            math_renderer: self.math_renderer,
            container_width: self.container_width,
            container_height: self.container_height,
            svg_id: None,
            hand_drawn_seed: None,
            #[cfg(feature = "native-fonts")]
            fonts: FontCliArgs::default(),
        }
    }
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct NativeRenderOptions {
    /// Output format. Defaults to the first compiled output format.
    #[arg(
        short = 'f',
        long = "format",
        value_parser = NativeRenderFormatParser,
        help_heading = "Render input and output"
    )]
    pub(crate) format: Option<RenderFormat>,

    /// Bake endpoint markers and edge overlays into DrawList paths.
    #[cfg(feature = "draw-list")]
    #[arg(long, help_heading = "DrawList output")]
    pub(crate) draw_list_expand_markers: bool,

    #[command(flatten)]
    pub(crate) graphical: GraphicalRenderCliArgs,

    #[cfg(feature = "ascii")]
    #[command(flatten)]
    pub(crate) text: Option<TextOutputCliArgs>,
}

#[cfg(feature = "svg")]
fn layout_value_parser() -> impl TypedValueParser<Value = String> {
    const BACKENDS: &[&str] = &[
        #[cfg(feature = "layout-dagre")]
        "dagre",
        #[cfg(feature = "layout-elk")]
        "elk",
        #[cfg(feature = "layout-shoal")]
        "shoal",
        #[cfg(feature = "layout-cytoscape")]
        "cose-bilkent",
        #[cfg(feature = "diagram-mindmap")]
        "tidy-tree",
    ];
    clap::builder::PossibleValuesParser::new(
        BACKENDS.iter().copied().chain(
            [
                (crate::capabilities::layout_grid_available(), "grid"),
                (crate::capabilities::layout_layered_available(), "layered"),
            ]
            .into_iter()
            .filter_map(|(available, backend)| available.then_some(backend)),
        ),
    )
}

#[cfg(feature = "markdown")]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct BatchRenderOptions {
    /// Output format. Defaults to SVG.
    #[arg(
        short = 'f',
        long = "format",
        value_enum,
        help_heading = "Batch output"
    )]
    pub(crate) format: Option<BatchRenderFormat>,

    /// Bake endpoint markers and edge overlays into DrawList paths.
    #[cfg(feature = "draw-list")]
    #[arg(long, help_heading = "DrawList output")]
    pub(crate) draw_list_expand_markers: bool,

    #[command(flatten)]
    pub(crate) graphical: GraphicalRenderCliArgs,
}

#[cfg(feature = "outlined-svg")]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct SvgOutlineCliArgs {
    /// Convert SVG text to vector paths for font-independent display in <img>, Confluence, and wikis.
    ///
    /// Outlined text is not selectable. Rendering still requires a system font or a font supplied
    /// with --font-file or --font-dir.
    #[arg(long, help_heading = "SVG output")]
    pub(crate) svg_outlines: bool,
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct LayoutSelectionArgs {
    /// Set an explicit site layout for every diagram, including every chart in batch.
    /// Unsupported families fail under Mermaid 13. tidy-tree is Mindmap-only.
    #[cfg(feature = "svg")]
    #[arg(long, value_name = "BACKEND", value_parser = layout_value_parser(), help_heading = "Merman renderer controls")]
    pub(crate) layout: Option<String>,

    /// Prefer Shoal where supported, including with --compat mermaid12. Explicit layouts win.
    #[cfg(feature = "svg")]
    #[arg(
        long,
        conflicts_with = "no_prefer_shoal",
        help_heading = "Merman renderer controls"
    )]
    pub(crate) prefer_shoal: bool,

    /// Use family defaults unless --layout or the diagram selects a layout.
    #[cfg(feature = "svg")]
    #[arg(long, help_heading = "Merman renderer controls")]
    pub(crate) no_prefer_shoal: bool,

    /// Explain the layout backend, its source and SVG profile on stderr for each diagram.
    #[arg(long, help_heading = "Merman renderer controls")]
    pub(crate) explain_layout: bool,

    /// Input compatibility policy. Mermaid 12 selects Parity SVG and defaults to no Shoal preference.
    #[cfg(feature = "svg")]
    #[arg(long, value_name = "POLICY", value_parser = merman::CompatibilityPolicy::parse, help_heading = "Merman renderer controls")]
    pub(crate) compat: Option<merman::CompatibilityPolicy>,
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct GraphicalRenderCliArgs {
    #[command(flatten)]
    pub(crate) selection: LayoutSelectionArgs,

    #[cfg(feature = "outlined-svg")]
    #[command(flatten)]
    pub(crate) outlines: SvgOutlineCliArgs,

    #[cfg(feature = "svg")]
    /// Select SVG processing for the consumer. The parity pipeline (default) preserves
    /// browser markup. Use --svg-profile to choose the producer.
    ///
    /// Readable only adds text fallbacks for consumers that ignore HTML labels and can show
    /// duplicate text in browsers. PNG/JPEG/PDF use static generation and resvg-safe conversion.
    #[arg(
        long = "svg-pipeline",
        value_enum,
        help_heading = "Merman renderer controls",
        hide_short_help = true
    )]
    pub(crate) svg_pipeline: Option<SvgPipelineKind>,

    #[cfg(feature = "svg")]
    #[command(flatten)]
    pub(crate) profile: SvgProfileCliArgs,

    #[cfg(feature = "svg")]
    /// Use strict (default) to reject unavailable math, source-text to show its source, or drop to omit it.
    #[arg(
        long,
        value_enum,
        hide_short_help = true,
        help_heading = "Merman renderer controls"
    )]
    pub(crate) native_math_fallback: Option<NativeMathFallbackKind>,

    #[cfg(feature = "svg")]
    /// CSS file injected into SVG output before export.
    #[arg(
        short = 'C',
        long = "css-file",
        value_hint = ValueHint::FilePath,
        help_heading = "Mermaid configuration",
        hide_short_help = true
    )]
    pub(crate) css_file: Option<PathBuf>,

    /// Suppress non-error log output.
    #[arg(short = 'q', long = "quiet", help_heading = "Render input and output")]
    pub(crate) quiet: bool,

    #[cfg(any(feature = "png", feature = "jpeg"))]
    #[command(flatten)]
    pub(crate) raster: RasterCliArgs,

    /// JPEG encoding quality (1-100). Defaults to 90.
    #[cfg(feature = "jpeg")]
    #[arg(
        long,
        value_name = "1..=100",
        value_parser = clap::value_parser!(u8).range(1..=100),
        help_heading = "Raster output"
    )]
    pub(crate) jpeg_quality: Option<u8>,

    #[cfg(feature = "pdf")]
    #[command(flatten)]
    pub(crate) pdf: PdfCliArgs,

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[command(flatten)]
    pub(crate) embedded_images: EmbeddedImageCliArgs,

    #[cfg(feature = "icons")]
    #[command(flatten)]
    pub(crate) icons: NativeIconCliArgs,

    #[command(flatten)]
    pub(crate) parse: SourceCliArgs,

    #[command(flatten)]
    pub(crate) theme: NativeThemeCliArgs,

    #[cfg(feature = "svg")]
    #[command(flatten)]
    pub(crate) render: RenderCliArgs,
}

#[cfg(any(feature = "png", feature = "jpeg"))]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct RasterCliArgs {
    /// Raster output scale factor. Defaults to 1.
    #[arg(
        short = 's',
        long = "scale",
        value_parser = parse_positive_f32,
        help_heading = "Raster output"
    )]
    pub(crate) scale: Option<f32>,

    /// Downscale to at most this CSS-pixel width before applying --scale.
    #[arg(
        long = "raster-fit-width",
        value_parser = parse_positive_u32,
        help_heading = "Merman raster controls",
        hide_short_help = true
    )]
    pub(crate) raster_fit_width: Option<u32>,

    /// Downscale to at most this CSS-pixel height before applying --scale.
    #[arg(
        long = "raster-fit-height",
        value_parser = parse_positive_u32,
        help_heading = "Merman raster controls",
        hide_short_help = true
    )]
    pub(crate) raster_fit_height: Option<u32>,

    /// Maximum raster output width after scale and fit. Defaults to 4096.
    #[arg(
        long = "raster-max-width",
        value_parser = parse_positive_u32,
        help_heading = "Merman raster controls",
        hide_short_help = true
    )]
    pub(crate) raster_max_width: Option<u32>,

    /// Maximum raster output height after scale and fit. Defaults to 4096.
    #[arg(
        long = "raster-max-height",
        value_parser = parse_positive_u32,
        help_heading = "Merman raster controls",
        hide_short_help = true
    )]
    pub(crate) raster_max_height: Option<u32>,

    /// Maximum raster output pixels after scale and fit. Defaults to 4096*4096.
    #[arg(
        long = "raster-max-pixels",
        value_parser = parse_positive_u64,
        help_heading = "Merman raster controls",
        hide_short_help = true
    )]
    pub(crate) raster_max_pixels: Option<u64>,

    /// Disable raster size limits. Use only for trusted oversized exports.
    #[arg(
        long = "raster-unbounded",
        conflicts_with_all = ["raster_max_width", "raster_max_height", "raster_max_pixels"],
        help_heading = "Merman raster controls",
        hide_short_help = true
    )]
    pub(crate) raster_unbounded: bool,
}

#[cfg(feature = "pdf")]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct PdfCliArgs {
    /// Sampling scale for SVG filters that require localized PDF bitmaps. Defaults to 4.
    #[arg(
        long = "pdf-filter-scale",
        value_parser = parse_positive_f32,
        help_heading = "Merman PDF controls",
        hide_short_help = true
    )]
    pub(crate) filter_scale: Option<f32>,

    /// Maximum aggregate pixels retained as localized PDF filter images. Defaults to 33554432.
    #[arg(
        long = "pdf-max-filter-image-pixels",
        visible_alias = "pdf-max-filter-pixels",
        value_parser = parse_positive_u64,
        conflicts_with = "filter_images_unbounded",
        help_heading = "Merman PDF controls",
        hide_short_help = true
    )]
    pub(crate) max_filter_image_pixels: Option<u64>,

    /// Disable the retained PDF filter-image pixel budget for trusted inputs.
    #[arg(
        long = "pdf-filter-images-unbounded",
        visible_alias = "pdf-filter-unbounded",
        conflicts_with = "max_filter_image_pixels",
        help_heading = "Merman PDF controls",
        hide_short_help = true
    )]
    pub(crate) filter_images_unbounded: bool,
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct EmbeddedImageCliArgs {
    /// Maximum decoded data-URL bytes for one embedded image. Defaults to 16777216.
    #[arg(
        long = "embedded-image-max-bytes",
        value_parser = parse_positive_u64,
        conflicts_with = "embedded_images_unbounded",
        help_heading = "Merman embedded-image controls",
        hide_short_help = true
    )]
    pub(crate) max_image_bytes: Option<u64>,

    /// Maximum aggregate decoded data-URL bytes for embedded images. Defaults to 33554432.
    #[arg(
        long = "embedded-image-max-total-bytes",
        value_parser = parse_positive_u64,
        conflicts_with = "embedded_images_unbounded",
        help_heading = "Merman embedded-image controls",
        hide_short_help = true
    )]
    pub(crate) max_total_bytes: Option<u64>,

    /// Maximum intrinsic pixels for one embedded raster image. Defaults to 16777216.
    #[arg(
        long = "embedded-image-max-pixels",
        value_parser = parse_positive_u64,
        conflicts_with = "embedded_images_unbounded",
        help_heading = "Merman embedded-image controls",
        hide_short_help = true
    )]
    pub(crate) max_image_pixels: Option<u64>,

    /// Maximum aggregate intrinsic pixels for embedded raster images. Defaults to 33554432.
    #[arg(
        long = "embedded-image-max-total-pixels",
        value_parser = parse_positive_u64,
        conflicts_with = "embedded_images_unbounded",
        help_heading = "Merman embedded-image controls",
        hide_short_help = true
    )]
    pub(crate) max_total_pixels: Option<u64>,

    /// Disable embedded raster image decode budgets for trusted inputs.
    #[arg(
        long = "embedded-images-unbounded",
        conflicts_with_all = [
            "max_image_bytes",
            "max_total_bytes",
            "max_image_pixels",
            "max_total_pixels"
        ],
        help_heading = "Merman embedded-image controls",
        hide_short_help = true
    )]
    pub(crate) embedded_images_unbounded: bool,
}

#[cfg(feature = "icons")]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct NativeIconCliArgs {
    #[cfg(feature = "network-icons")]
    /// Allow icon pack loading from public HTTP(S) destinations.
    #[arg(
        long = "allow-network",
        help_heading = "Icon packs",
        hide_short_help = true
    )]
    pub(crate) allow_network: bool,

    #[cfg(feature = "network-icons")]
    /// Allow explicitly configured icon URLs to resolve to private or loopback addresses.
    #[arg(
        long = "allow-private-network",
        requires = "allow_network",
        help_heading = "Icon packs",
        hide_short_help = true
    )]
    pub(crate) allow_private_network: bool,

    /// Iconify package name or local package path. Can be repeated.
    #[arg(
        long = "icon-pack",
        value_name = "PACKAGE_OR_PATH",
        action = clap::ArgAction::Append,
        help_heading = "Icon packs",
        hide_short_help = true
    )]
    pub(crate) icon_packs: Vec<String>,

    /// Iconify prefix and source as PREFIX#SOURCE. Can be repeated.
    #[arg(
        long = "icon-pack-source",
        value_name = "PREFIX#SOURCE",
        action = clap::ArgAction::Append,
        help_heading = "Icon packs",
        hide_short_help = true
    )]
    pub(crate) icon_packs_names_and_urls: Vec<String>,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct TextOutputCliArgs {
    /// Mirror sequence participants below lifelines for ASCII/Unicode output.
    #[arg(
        long = "sequence-mirror-actors",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) sequence_mirror_actors: bool,

    /// Override the text renderer character set.
    #[arg(
        long = "ascii-charset",
        value_enum,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_charset: Option<TextCharset>,

    /// Display-width convention used for terminal text measurement.
    #[arg(
        long = "ascii-width-profile",
        value_enum,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_width_profile: Option<TextWidthProfile>,

    /// Padding inside Flowchart, Swimlane, and State node frames on both axes (zero is allowed).
    #[arg(
        long = "ascii-node-padding",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_node_padding: Option<usize>,

    /// Horizontal node padding in columns; overrides --ascii-node-padding for this axis.
    #[arg(
        long = "ascii-node-padding-x",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_node_padding_x: Option<usize>,

    /// Vertical node padding in rows; overrides --ascii-node-padding for this axis.
    #[arg(
        long = "ascii-node-padding-y",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_node_padding_y: Option<usize>,

    /// Preferred graph column gap; required label, route, and group clearance can increase it.
    #[arg(
        long = "ascii-graph-padding-x",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_graph_padding_x: Option<usize>,

    /// Preferred graph row gap; required label, route, and group clearance can increase it.
    #[arg(
        long = "ascii-graph-padding-y",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_graph_padding_y: Option<usize>,

    /// Flowchart node-label wrap width in terminal display cells.
    #[arg(
        long = "ascii-flowchart-node-label-wrap-width",
        value_parser = parse_positive_usize,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_flowchart_wrap_width: Option<usize>,

    /// Override the default graph direction when Mermaid input omits one.
    #[arg(
        long = "ascii-direction",
        value_enum,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_direction: Option<TextDirection>,

    /// Color mode for terminal text output.
    #[arg(
        long = "ascii-color",
        value_enum,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_color: Option<TextColorMode>,

    /// XYChart vertical plot height for text output.
    #[arg(
        long = "xychart-vertical-plot-height",
        value_parser = parse_positive_usize,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) xychart_vertical_plot_height: Option<usize>,

    /// XYChart category band width for text output.
    #[arg(
        long = "xychart-category-band-width",
        value_parser = parse_positive_usize,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) xychart_category_band_width: Option<usize>,

    /// XYChart horizontal plot width for text output.
    #[arg(
        long = "xychart-horizontal-plot-width",
        value_parser = parse_positive_usize,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) xychart_horizontal_plot_width: Option<usize>,

    /// Maximum graph grid cells for text route planning.
    #[arg(
        long = "ascii-max-grid-cells",
        value_parser = parse_positive_usize,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_max_grid_cells: Option<usize>,

    /// Maximum terminal display-cell width for ASCII/Unicode output.
    #[arg(
        long = "ascii-max-width",
        value_parser = parse_positive_usize,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_max_width: Option<usize>,

    /// Width overflow behavior for ASCII/Unicode output.
    #[arg(
        long = "ascii-overflow",
        value_enum,
        default_value = "allow",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_overflow: TextOverflowPolicy,

    /// Remove renderer-owned trailing spaces from emitted text rows.
    #[arg(
        long = "ascii-trim-trailing-spaces",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_trim_trailing_spaces: bool,

    /// Select canonical, compact, or automatic ASCII layout (auto requires --ascii-max-width).
    #[arg(
        long = "ascii-layout-profile",
        value_enum,
        default_value = "canonical",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_layout_profile: TextLayoutProfile,

    /// Permit a complete Plain graph document when bounded routing cannot draw the graph.
    #[arg(
        long = "ascii-graph-presentation",
        value_enum,
        default_value = "strict",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_graph_presentation: TextGraphPresentation,

    /// Use fixed node sizes and rank gaps for a flat Flowchart with strict presentation.
    #[arg(
        long = "ascii-graph-routing-space",
        value_enum,
        default_value = "expand",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_graph_routing_space: TextGraphRoutingSpace,

    /// Emit the canonical ASCII report JSON instead of text bytes.
    #[arg(
        long = "ascii-report",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_report: bool,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum TextCharset {
    Ascii,
    Unicode,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum TextWidthProfile {
    Unicode,
    Cjk,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum TextDirection {
    LeftRight,
    TopDown,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum TextOverflowPolicy {
    #[default]
    Allow,
    Fallback,
    Error,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum TextLayoutProfile {
    #[default]
    Canonical,
    Compact,
    /// Try Compact once if Canonical exceeds the explicit width; then apply --ascii-overflow.
    Auto,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum TextGraphPresentation {
    #[default]
    Strict,
    Adaptive,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum TextGraphRoutingSpace {
    #[default]
    Expand,
    Fixed,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum TextColorMode {
    Plain,
    Auto,
    Ansi16,
    Ansi256,
    Truecolor,
    Html,
}

#[cfg(feature = "svg")]
#[derive(Debug, Clone, Copy, Default, ValueEnum)]
pub(crate) enum MathRendererKind {
    #[default]
    None,
    #[cfg(feature = "math")]
    Ratex,
}

#[cfg(feature = "svg")]
#[derive(Debug, Clone, Default, ClapArgs)]
pub(crate) struct SvgProfileCliArgs {
    /// Choose the producer. Auto (default) tries Compact with compatible defaults,
    /// then Parity. Explicit Compact requires compatible input such as classic SVG labels.
    #[arg(long, value_enum, help_heading = "Merman renderer controls")]
    pub(crate) svg_profile: Option<SvgProfileKind>,

    /// Compatibility shorthand for the default Auto preference. Explicit --svg-profile takes precedence.
    #[arg(long, help_heading = "Merman renderer controls")]
    pub(crate) fast: bool,
}

#[cfg(feature = "svg")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum SvgProfileKind {
    Parity,
    Compact,
    #[default]
    Auto,
}

#[cfg(feature = "svg")]
impl SvgProfileCliArgs {
    pub(crate) fn selection(&self) -> SvgProfileKind {
        self.svg_profile.unwrap_or_default()
    }
}

#[cfg(feature = "svg")]
#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum SvgPipelineKind {
    /// Default for browsers and Webviews; preserves Mermaid HTML labels and styles.
    Parity,
    /// Generates SVG for fixed markup, emitting only the container palette slots it uses.
    Static,
    /// Advanced text fallback for consumers that ignore HTML labels; browsers may show duplicates.
    Readable,
    /// Converts HTML labels and cleans SVG for resvg/usvg consumers.
    #[value(name = "resvg-safe", alias = "resvg_safe")]
    ResvgSafe,
}

#[cfg(feature = "svg")]
#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum NativeMathFallbackKind {
    Strict,
    SourceText,
    Drop,
}

#[cfg(feature = "svg")]
impl From<NativeMathFallbackKind> for merman::svg::NativeMathFallbackPolicy {
    fn from(value: NativeMathFallbackKind) -> Self {
        match value {
            NativeMathFallbackKind::Strict => Self::Strict,
            NativeMathFallbackKind::SourceText => Self::FallbackToSourceText,
            NativeMathFallbackKind::Drop => Self::Drop,
        }
    }
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum RenderFormat {
    #[cfg(feature = "svg")]
    #[default]
    Svg,
    #[cfg(feature = "ascii")]
    #[cfg_attr(not(feature = "svg"), default)]
    Ascii,
    #[cfg(feature = "ascii")]
    Unicode,
    #[cfg(feature = "png")]
    Png,
    #[cfg(feature = "jpeg")]
    #[value(name = "jpg", alias = "jpeg")]
    Jpeg,
    #[cfg(feature = "pdf")]
    Pdf,
    #[cfg(feature = "draw-list")]
    /// Export native drawing commands as JSON. Requires a Compact-compatible scene.
    #[value(name = "draw-list-json", alias = "draw-list")]
    DrawListJson,
    #[cfg(feature = "draw-list")]
    /// Export native drawing commands as DrawListBin v1 (MDLB) bytes. Requires a Compact-compatible scene.
    #[value(name = "draw-list-bin", alias = "mdlb")]
    DrawListBin,
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Clone)]
struct NativeRenderFormatParser;

#[cfg(any(feature = "svg", feature = "ascii"))]
impl TypedValueParser for NativeRenderFormatParser {
    type Value = RenderFormat;

    fn parse_ref(
        &self,
        command: &clap::Command,
        argument: Option<&clap::Arg>,
        value: &std::ffi::OsStr,
    ) -> Result<Self::Value, clap::Error> {
        #[cfg(not(feature = "draw-list"))]
        if value
            .to_str()
            .and_then(render_format_spec)
            .is_some_and(|format| format.feature == "draw-list")
        {
            return Err(clap::Error::raw(
                clap::error::ErrorKind::InvalidValue,
                "missing capability: draw-list. Build the CLI with the `draw-list` feature to use --format draw-list-json or --format draw-list-bin.",
            )
            .with_cmd(command));
        }
        EnumValueParser::<RenderFormat>::new().parse_ref(command, argument, value)
    }

    fn possible_values(&self) -> Option<Box<dyn Iterator<Item = PossibleValue> + '_>> {
        Some(Box::new(
            RenderFormat::value_variants()
                .iter()
                .filter_map(ValueEnum::to_possible_value),
        ))
    }
}

#[cfg(feature = "markdown")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum BatchRenderFormat {
    #[default]
    Svg,
    #[cfg(feature = "png")]
    Png,
    #[cfg(feature = "jpeg")]
    #[value(name = "jpg", alias = "jpeg")]
    Jpeg,
    #[cfg(feature = "pdf")]
    Pdf,
    #[cfg(feature = "draw-list")]
    #[value(name = "draw-list-json", alias = "draw-list")]
    DrawListJson,
    #[cfg(feature = "draw-list")]
    #[value(name = "draw-list-bin", alias = "mdlb")]
    DrawListBin,
}

#[cfg(feature = "markdown")]
impl From<BatchRenderFormat> for RenderFormat {
    fn from(format: BatchRenderFormat) -> Self {
        match format {
            BatchRenderFormat::Svg => Self::Svg,
            #[cfg(feature = "png")]
            BatchRenderFormat::Png => Self::Png,
            #[cfg(feature = "jpeg")]
            BatchRenderFormat::Jpeg => Self::Jpeg,
            #[cfg(feature = "pdf")]
            BatchRenderFormat::Pdf => Self::Pdf,
            #[cfg(feature = "draw-list")]
            BatchRenderFormat::DrawListJson => Self::DrawListJson,
            #[cfg(feature = "draw-list")]
            BatchRenderFormat::DrawListBin => Self::DrawListBin,
        }
    }
}

#[cfg(any(feature = "svg", feature = "ascii"))]
pub(crate) struct RenderFormatSpec {
    pub(crate) canonical: &'static str,
    pub(crate) feature: &'static str,
}

#[cfg(any(feature = "svg", feature = "ascii"))]
impl RenderFormatSpec {
    pub(crate) fn compiled(&self) -> Option<RenderFormat> {
        RenderFormat::from_str(self.canonical, false).ok()
    }
}

#[cfg(any(feature = "svg", feature = "ascii"))]
pub(crate) fn render_format_spec(value: &str) -> Option<RenderFormatSpec> {
    let (canonical, feature) = match value {
        "svg" => ("svg", "svg"),
        "ascii" | "txt" => ("ascii", "ascii"),
        "unicode" => ("unicode", "ascii"),
        "png" => ("png", "png"),
        "jpg" | "jpeg" => ("jpg", "jpeg"),
        "pdf" => ("pdf", "pdf"),
        "draw-list-json" | "draw-list" => ("draw-list-json", "draw-list"),
        "draw-list-bin" | "mdlb" => ("draw-list-bin", "draw-list"),
        _ => return None,
    };
    Some(RenderFormatSpec { canonical, feature })
}

#[cfg(feature = "svg")]
pub(crate) fn native_only_render_format(value: &str) -> Option<RenderFormatSpec> {
    render_format_spec(value)
        .filter(|format| matches!(format.feature, "ascii" | "draw-list" | "jpeg"))
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum RenderInputKind {
    Mermaid,
    Svg,
}

#[cfg(any(feature = "svg", feature = "ascii"))]
impl RenderFormat {
    pub(crate) fn extension(self) -> &'static str {
        match self {
            #[cfg(feature = "svg")]
            RenderFormat::Svg => "svg",
            #[cfg(feature = "ascii")]
            RenderFormat::Ascii | RenderFormat::Unicode => "txt",
            #[cfg(feature = "png")]
            RenderFormat::Png => "png",
            #[cfg(feature = "jpeg")]
            RenderFormat::Jpeg => "jpg",
            #[cfg(feature = "pdf")]
            RenderFormat::Pdf => "pdf",
            #[cfg(feature = "draw-list")]
            RenderFormat::DrawListJson => "json",
            #[cfg(feature = "draw-list")]
            RenderFormat::DrawListBin => "mdlb",
        }
    }

    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "draw-list"
    ))]
    pub(crate) fn is_binary(self) -> bool {
        match self {
            #[cfg(feature = "png")]
            Self::Png => true,
            #[cfg(feature = "jpeg")]
            Self::Jpeg => true,
            #[cfg(feature = "pdf")]
            Self::Pdf => true,
            #[cfg(feature = "draw-list")]
            Self::DrawListBin => true,
            #[cfg(feature = "svg")]
            Self::Svg => false,
            #[cfg(feature = "ascii")]
            Self::Ascii | Self::Unicode => false,
            #[cfg(feature = "draw-list")]
            Self::DrawListJson => false,
        }
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    pub(crate) fn requires_svg_encoding(self) -> bool {
        match self {
            #[cfg(feature = "png")]
            Self::Png => true,
            #[cfg(feature = "jpeg")]
            Self::Jpeg => true,
            #[cfg(feature = "pdf")]
            Self::Pdf => true,
            #[cfg(feature = "svg")]
            Self::Svg => false,
            #[cfg(feature = "ascii")]
            Self::Ascii | Self::Unicode => false,
            #[cfg(feature = "draw-list")]
            Self::DrawListJson | Self::DrawListBin => false,
        }
    }

    #[cfg(feature = "ascii")]
    pub(crate) fn is_text(self) -> bool {
        match self {
            Self::Ascii | Self::Unicode => true,
            #[cfg(feature = "svg")]
            Self::Svg => false,
            #[cfg(feature = "png")]
            Self::Png => false,
            #[cfg(feature = "jpeg")]
            Self::Jpeg => false,
            #[cfg(feature = "pdf")]
            Self::Pdf => false,
            #[cfg(feature = "draw-list")]
            Self::DrawListJson | Self::DrawListBin => false,
        }
    }
}
