#![forbid(unsafe_code)]
#![allow(
    clippy::result_large_err,
    reason = "RenderError preserves rich terminal diagnostics at the public facade boundary."
)]

//! Mermaid parsing and rendering through one operation-scoped facade.
//!
//! [`Renderer`] owns long-lived engine defaults. Each [`RenderRequest`] describes one source,
//! target, resource policy, and [`OperationControl`]. The request is executed synchronously by
//! [`Renderer::render`]; SVG, ASCII, and binary output remain target-local adapters behind the
//! same operation boundary.
//!
//! # Choosing an API
//!
//! | Goal | Feature | Start with |
//! | --- | --- | --- |
//! | Inspect canonical Mermaid meaning | `diagram-*` selectors, without defaults | [`SemanticParser`] or [`Renderer::parse_semantic`] |
//! | Produce Mermaid compatibility JSON | `compat-json` and family selectors | `MermaidEngine` and [`ParseOptions`] |
//! | Analyze diagnostics or Markdown fences | `analysis` | `analysis::Analyzer` |
//! | Generate requested diagnostic fixes | `fixes` | `analysis::AnalysisOptions::with_fix_generation` |
//! | Build parser-backed editor snapshots | `editor` | `editor::analyze_document_snapshot_with_shared_text` |
//! | Render Compact SVG or DrawList v1 for all 35 admitted families | `native-compact` (default) | `Renderer::render_svg` or `Renderer::render_draw_list` |
//! | Render Mermaid 12.4.1 Parity SVG or HTML labels | `parity-svg` | `SvgRequest::with_output_profile` |
//! | Render font-independent SVG | `outlined-svg` | `Renderer::render_outlined_svg` |
//! | Render ASCII or Unicode for 35 families | `ascii` | `Renderer::render_ascii` |
//! | Render PNG from Rust | `png` | `Renderer::render_png` |
//! | Render JPEG from Rust | `jpeg` | `Renderer::render_jpeg` |
//! | Render a vector PDF from Rust | `pdf` | `Renderer::render_pdf` |
//!
//! 1. **One-shot defaults.** Start with `Renderer::new().render_svg(source)`, or use
//!    `render_outlined_svg`, `render_png`, `render_jpeg`, `render_pdf`, or `render_ascii`.
//!    These methods use bounded defaults and return [`RenderError::NoDiagram`] when detection
//!    finds no diagram.
//! 2. **Shared defaults.** Reuse a renderer built with
//!    `Renderer::builder().with_native_theme(theme).with_svg_pipeline(pipeline).build()?`.
//! 3. **Per-request overrides.** Copy `renderer.default_svg_request()` and call fluent setters
//!    such as `with_pipeline` or `with_options`, then pass it and an [`OperationControl`] to
//!    `render_svg_with`. Use [`Renderer::render`] with [`RenderRequest::new`] for explicit target
//!    selection, input limits, and optional output.
//!
//! If you already know the diagram type, use the `*_with_type_sync` methods on
//! [`SemanticParser`] to skip detection. If you need lower-level layout or SVG pipeline
//! control, use the re-exported types under `merman::svg` or depend on
//! `merman-render` directly.
//!
//! # Features
//!
//! - `diagram-*`: compile the selected logical families and their typed models.
//!   `all-diagrams` selects every family and `core-diagrams` selects twelve commonly used
//!   families. These selectors do not enable outputs or engines.
//! - `layout-mermaid-legacy`: select Dagre, ELK, and Cytoscape. It does not select diagram families.
//!
//! - `analysis`: render-free diagnostics, source mapping, and Markdown analysis through
//!   `merman::analysis`.
//! - `fixes`: compile replacement generation for analysis; each projection must explicitly select
//!   `analysis::FixGeneration::Generate`. Diagnostics default to `Omit`.
//! - `presentation`: full Mermaid configuration and paired presentation artifacts.
//! - `compat-json`: Mermaid-compatible JSON projections; implies `presentation`.
//! - `editor-facts`: optional parser-backed source facts without presentation.
//! - `editor`: parser-backed editor snapshots and queries through `merman::editor`; this implies
//!   `analysis`.
//! - `svg` provides the shared SVG runtime. Select an emitter to produce SVG.
//! - `native-compact` enables `NativeCompact` SVG and renderer-neutral DrawList v1 for all 35
//!   admitted families. It includes `svg` and is enabled by default. `draw-list` is an alias.
//! - `parity-svg` adds the Mermaid 12.4.1 Parity emitter and HTML labels. Opt in to `rough-svg`
//!   as well for hand-drawn SVG paths. Both features are optional.
//! - `outlined-svg`: SVG export with glyph outlines for font-independent viewing. Implies `svg` and `native-fonts`.
//! - `ascii`: ASCII/Unicode text rendering through `merman::ascii`.
//! - `png`, `jpeg`, and `pdf`: bounded binary export through `merman::svg::export`; each
//!   implies `svg` but does not imply either of the other binary formats.
//! - `native-fonts`, `bundled-fonts`, and `system-fonts`: explicit `NativeFontContext` loading,
//!   bundled Cousine fallback bytes, and host OS font discovery for shared measurement and export.
//! - `layout-shoal` enables full Shoal for both lean scenes and SVG builds.
//! - `layout-dagre`, `layout-elk`, `layout-cytoscape`, `layout-grid`, and `layout-layered`
//!   each imply `svg`.
//! - `math`: opt-in pure-Rust math label rendering for the SVG path; this implies
//!   `svg` and is not included in defaults.
//!
//! Defaults select `all-diagrams`, `svg`, `layout-shoal`, and `native-compact`.
//! Shoal handles 11 families by default. Mindmap uses the built-in tidy tree layout.
//! Add `layout-dagre` or `layout-cytoscape` to request those engines explicitly. For full
//! Mermaid 12 replay, enable `parity-svg` and `layout-mermaid-legacy` and use
//! `Renderer::parity_v12()`. ELK's EPL-2.0 notices and source provenance apply only when
//! `layout-elk` is compiled, including through `layout-mermaid-legacy`.
//!
//! Parser-only applications should depend on `merman-core` directly. If they need this facade's
//! re-exports instead, set `default-features = false` and select the required `diagram-*` features
//! (or `all-diagrams` for all built-in parsers).
//!
//! # Quick start
//!
//! ```rust
//! # #[cfg(all(feature = "svg", feature = "diagram-flowchart", feature = "layout-shoal", feature = "native-compact"))]
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use merman::Renderer;
//! let svg = Renderer::new().render_svg("flowchart TD\nA[Start] --> B[Done]")?;
//! assert!(svg.svg().contains("<svg"));
//! # Ok(())
//! # }
//! # #[cfg(not(all(feature = "svg", feature = "diagram-flowchart", feature = "layout-shoal", feature = "native-compact")))]
//! # fn main() {}
//! ```
//!
//! For semantic inspection, use [`Renderer::parse_semantic`] or a
//! [`RenderTarget::Semantic`] request. When the caller supplies an operation control, the
//! target adapters never replace it.
//!
//! No free-standing global render helpers exist at the crate root (ADR-0105): callers construct
//! a [`Renderer`] to preserve bounded defaults and engine cache reuse:
//!
//! ```compile_fail,E0425
//! let _ = merman::render_svg("flowchart TD\nA-->B");
//! ```

#![doc = include_str!(
    "../docs/generated/merman-rustdoc/crate-overview.md"
)]

// A lean family may select the provider solely for feature forwarding without an emitter.
#[cfg(all(
    feature = "lean-flowchart",
    not(any(
        feature = "svg",
        feature = "lean-compact-svg",
        feature = "lean-draw-list"
    ))
))]
use merman_render as _;

/// Canonical family data and shared configuration, runtime, and resource contracts.
pub use merman_model as model;

pub use merman_core::generated::default_site_config;
#[cfg(feature = "lean-presentation")]
pub use merman_core::presentation::SourcePresentationConfig;
#[cfg(feature = "lean-presentation")]
pub use merman_core::{
    ConfigDetectorFn, CustomJsonRenderParser, Detector, DetectorConfig, DetectorRegistry,
    MermaidEngine, ParsedDiagramRender, RenderDiagramRegistry, SourcePresentationMetadata,
    built_in_typed_render_families,
};
pub use merman_core::{
    DiagramFamilyCapability, Error, InternalFailure, ParseDiagnostic, ParseDiagnosticRelated,
    ParseDiagnosticSpanKind, ParseOptions, Result, SemanticParser, SourceCapability,
    diagram_family_capabilities, diagram_header_facts, supported_diagrams, supported_theme_ids,
    supported_themes,
};
#[cfg(all(feature = "compat-json", feature = "editor-facts"))]
pub use merman_core::{DiagramParseOutcome, DiagramParseSnapshot, DiagramSnapshotCapture};
#[cfg(feature = "compat-json")]
pub use merman_core::{DiagramRegistry, DiagramSemanticParser, ParsedDiagram};
#[cfg(feature = "editor-facts")]
pub use merman_core::{
    ParsedEditorFacts, SemanticDiagramSnapshot, SemanticParseOutcome, SemanticSnapshotCapture,
};
#[doc(hidden)]
pub use merman_core::{
    UntrustedSiteConfigError, lock_site_theme, merge_site_config_layers,
    validate_untrusted_site_config_ordered,
};
pub use merman_model::baseline;
pub use merman_model::config::{
    CompatibilityPolicy, CompatibilityPolicyParseError, MermaidThemeId, MermaidThemeIdParseError,
};
pub use merman_model::family::{DiagramFamilyId, diagram_family_selectors};
#[cfg(feature = "lean-presentation")]
pub use merman_model::presentation::ThemeEvaluationLimitExceeded;
pub use merman_model::{
    CancelReason, MermaidConfig, OperationCancelled, OperationControl, OperationControlResult,
    OperationPhase, OperationResourceDomain, OperationResourceLimitExceeded,
    OperationResourceOverride, OperationResourceProvenance,
};

pub mod diagnostic;
#[path = "operation.rs"]
mod operation_runner;
#[doc = include_str!(
    "../docs/generated/merman-rustdoc/render-module.md"
)]
pub mod render;
pub use diagnostic::{
    TerminalDiagnostic, TerminalDiagnosticClass, TerminalDiagnosticDetails,
    TerminalDiagnosticRelated, TerminalRuntimePolicyError, normalize_terminal_diagnostic,
    normalize_terminal_text,
};
#[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
pub use draw_list::DrawListOptions;
#[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
pub use merman_render::draw_list;
#[cfg(feature = "ascii")]
pub use render::AsciiRequest;
#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
pub use render::ExportPreparationStage;
#[cfg(feature = "native-fonts")]
pub use render::NativeFontDiagnostics;
#[cfg(any(feature = "png", feature = "jpeg"))]
pub use render::RasterOutput;
#[cfg(feature = "lean-compact-svg")]
pub use render::SceneRequest;
#[cfg(any(
    feature = "svg",
    feature = "lean-draw-list",
    feature = "lean-compact-svg"
))]
pub use render::SvgEnvironment;
#[cfg(any(feature = "native-compact", feature = "lean-draw-list"))]
pub use render::{DRAW_LIST_SCHEMA_VERSION, DrawList, DrawListRequest};
#[cfg(feature = "svg")]
pub use render::{
    DocumentPortabilityReport, OperationExecutionPath, RenderArtifactKind, RenderEvidence,
    RenderedDocument, SvgLayoutOutput, SvgOutput, SvgRequest, TargetAdmissionError,
    TargetAdmissionReason, TargetAdmissionReceipt, TargetAdmissionStatus, TargetFontSource,
};
#[cfg(any(feature = "lean-draw-list", feature = "lean-compact-svg"))]
pub mod scene {
    //! Shared lightweight rendering services and scene request options.
    pub use merman_render::{
        Error as RenderError, LayoutAdaptation, LayoutOptions, RenderCapability,
        RenderCapabilityPolicy, RenderResourceLimitId, RenderResourcePolicy, RenderResourceProfile,
        ResourceLimitId, ResourceLimitOverride, SvgRenderOptions,
        environment::*,
        text::{DeterministicTextMeasurer, TextMeasurer, TextMetrics, TextStyle, WrapMode},
        theme::{Color, ThemePortabilityRequirement},
    };
}
#[cfg(feature = "jpeg")]
pub use render::{JpegRequest, PreparedJpegExport};
pub use render::{
    LayoutBackend, RenderError, RenderOutput, RenderRequest, RenderTarget, Renderer,
    RendererBuilder, RendererBuilderError, ResourceLimitCause, ResourceLimitExceeded,
    SemanticArtifact,
};
#[cfg(feature = "outlined-svg")]
pub use render::{OutlinedSvgOutput, OutlinedSvgRequest, PreparedOutlinedSvgExport};
#[cfg(feature = "pdf")]
pub use render::{PdfOutput, PdfRequest, PreparedPdfExport};
#[cfg(feature = "png")]
pub use render::{PngRequest, PreparedPngExport};
#[cfg(feature = "lean-presentation")]
pub use render::{PrepareSourceRequest, PreparedSource, PresentationArtifact};

/// Bounded Mermaid `%%{...}%%` directive scanning, decoding, and stripping.
#[cfg(feature = "directive-config")]
pub use merman_core::preprocess::directives;

/// Diagnostics and source-mapping APIs for lint and analysis workflows.
#[cfg(feature = "analysis")]
pub use merman_analysis as analysis;

/// Parser-backed editor intelligence APIs.
#[cfg(feature = "editor")]
pub use merman_editor_core as editor;

/// SVG target-local types and backend capabilities.
#[cfg(feature = "svg")]
pub mod svg;

/// Native theme documents and render selection.
#[cfg(any(feature = "svg", feature = "ascii"))]
pub mod theme;

/// ASCII target-local types and model-level backend interface.
#[cfg(feature = "ascii")]
pub mod ascii;
