# SVG, Outlined SVG, PNG, JPEG, and PDF Output

Merman exposes five graphical output contracts from the same headless render operation. SVG is the
pure vector path. Outlined SVG (`outlined-svg`) converts glyphs to vector `<path>` outlines (or
embedded bitmap strikes for color emoji) so viewers do not need the source fonts installed. PNG and
JPEG allocate a final pixel buffer. PDF keeps ordinary SVG geometry as vector content and
rasterizes only operations such as filters that require a bitmap.

Outlined SVG, PNG/JPEG, and PDF export all start from the explicit `SvgPipeline::resvg_safe()`
contract by default. Callers can also request that contract for SVG output. The pipeline converts
common `<foreignObject>` labels into SVG `<text>` fallbacks, removes the original HTML, strips
active SVG content and unsupported CSS, and returns a sealed `ResvgCompatibleSvg` artifact. The
default Mermaid-parity SVG path remains unchanged.

### Direct `PaintScene` export (`NativeCompact` + `DirectPaint`)

When a terminal `PngRequest`, `JpegRequest`, `PdfRequest`, or `OutlinedSvgRequest` opts into
`SvgOutputProfile::NativeCompact` (with the `native-compact` feature compiled), Merman constructs
the `usvg::Tree` directly from the internal `PaintScene` (`ExportTreeSource::DirectPaint`),
bypassing `ResvgSafe` XML serialization, XML/CSS parsing, and selector matching. Admitted scenes
export significantly faster (`1.8x–3.0x` on PDF and Outlined SVG; see
[Choosing modes and best practices](../integrations/CHOOSING_MODES.md)).

Constructs outside direct-paint admission (such as `look: handDrawn`, HTML labels, `themeCSS`,
arbitrary SVG filters, or diagram families without a compact producer) automatically fall back to
the sealed `ResvgSafe` path and report `ExportTreeSource::SealedSvg` in the returned export report
(`RasterExportReport::tree_source`, `PdfExportReport::tree_source`, or
`OutlinedSvgExportReport::tree_source`). Retained `RenderedDocument` requests continue to require
the parity SVG profile.

## Output and resource contracts

| Output | Sizing policy | Default resource boundary |
| --- | --- | --- |
| SVG | Preserves the computed vector `viewBox` and root dimensions. | No global width or height cap. Source, layout, label, and SVG-byte budgets still apply. |
| Outlined SVG | Preserves responsive `viewBox`, validated root ID, and title/description metadata; labels are converted to non-selectable paths. | Shares `resvg-safe`, native-font, embedded-image, and recursive-backend depth limits; no final pixmap budget. |
| PNG/JPEG | Derives a pixel size from the SVG, optional fit box, and scale. | `RasterOptions` limits each side to 4096 pixels and the image to 16,777,216 pixels before allocation. |
| PDF | Uses `PdfOptions` and a vector page policy independent of `RasterOptions`. | No page-pixel budget. Localized filter bitmaps and embedded raster images have separate budgets. |

An SVG with a very large but finite `viewBox` can therefore be a valid result. A browser can paint
that vector document into a small viewport without allocating a pixmap at the intrinsic SVG size.
PNG and JPEG cannot: the encoder must allocate the final pixels, so their limits are intentional.

The sealed resvg-compatible contract also has a non-optional structural capability boundary. It
checks both the final XML tree and the `usvg` tree after references and subresources are resolved.
Native builds accept at most 256 levels and run `usvg`, `resvg`, and `krilla-svg` work on a bounded
8 MiB worker stack; WebAssembly accepts at most 64 levels because it cannot create that worker
stack. Raw parity SVG does not enter this recursive backend and is not subject to this depth cap.

### Host fonts and embedded images

Export codec selection (`outlined-svg`, `png`, `jpeg`, `pdf`) and host font discovery
(`system-fonts`) are independent Cargo features. A codec without a retained font catalog, an
explicit native font context, or compiled and authorized system discovery returns
`FontSourceUnavailable`; it does not silently paint missing text. Official CLI and default source
CLI builds enable `platform-system-font-default`, which queries installed OS fonts on demand
(DirectWrite on Windows, Core Text on macOS, Fontconfig on Linux) instead of scanning every font
directory upfront.

`NativeFontContext::from_font_bytes(...)` admits a bounded caller-owned set without
filesystem discovery. `with_strict_glyph_coverage(true)` rejects missing coverage in
measurement and final painting. Native exports check the visible positioned glyphs
and text omitted because of missing fonts or glyphs, including text used by visible clip paths,
masks, and patterns. The C font constructor and WASI transport use the strict policy and
share the same admitted bytes across layout and encoding.
The optional `bundled-fonts` resource is a small Latin/Greek/Cyrillic Cousine fallback,
not a complete CJK or emoji font pack. Supply additional licensed fonts for those
scripts. Ordinary SVG keeps text and only uses the context for measurement: it does
not embed these fonts, so its eventual viewer must have suitable fonts too.

The sealed SVG artifact retains its authorized font catalog and font-source policy. Native PNG,
JPEG, and PDF export consult host fonts only when that policy permits them. An authorized system
scan is cached process-wide and shared by subsequent exports; such an export is host-dependent and
may select different installed fonts or fallback glyphs on different machines.

Embedding theme font assets is currently unavailable: font-catalog compilation rejects them with
`EmbeddedFontsUnavailable`. The retained embedded-only policy does not enable that capability;
without an available font source it rejects export before host discovery. This restriction is
separate from the supported RaTeX math-font path. `RasterExportReport` and `PdfExportReport` record
the actual font source and fallback decisions made while parsing the sealed artifact.

Native export can paint adjacent formulas on the same line in a prepared Flowchart label or a
Class or Use Case relationship caption. The exported vector glyphs share the label's measured
box and inherit its foreground. Explicit formula colors are preserved. Flowchart HTML labels
can mix supported inline text styles and formulas in the same measured and painted run.

Embedded images have a narrower input contract. The native exporters resolve only `data:` URLs;
they do not read image paths from the filesystem and do not fetch images over the network. The
default decode limits are 16,777,216 bytes and 16,777,216 intrinsic pixels per image, with
33,554,432 bytes and 33,554,432 intrinsic pixels across the output. These limits apply before
PNG/JPEG/PDF encoding and are independent of system-font discovery and the general resource
profile.

### PNG and JPEG

`RasterOptions` controls six independent concerns:

- `fit_to` constrains the displayed SVG to a CSS-pixel box while preserving its aspect ratio;
- `scale` applies device-pixel scaling after the fit;
- `matte` optionally composites a solid color behind the final pixels;
- `size_limit` constrains the final pixmap before allocation;
- `embedded_image_limit` checks embedded PNG/JPEG/GIF/WebP bytes and dimensions before decode;
- `conversion_limits` bound recursive SVG conversion work.

The default `RasterSizeLimit` is 4096 pixels per side and 16,777,216 total pixels. If a requested
output exceeds a limit, Merman reduces it proportionally instead of first allocating the oversized
pixmap. `RasterPlan` exposes both requested and final dimensions. JPEG also has the format's
65,535-pixel per-side encoder limit.

The matte composites behind the diagram's painted canvas. PNG defaults to transparency and JPEG
defaults to opaque white. When Mermaid source selects a dark theme, PNG, JPEG, and PDF use the
resolved `themeVariables.background` if the caller supplies neither a canvas override nor a
matte or page paint. The same rule applies to `theme: base` with `themeVariables.darkMode: true`
and a dark background. JPEG composites a translucent theme background over white. Use
`--background transparent` in the CLI or set `RasterOptions::matte` to `"transparent"` to preserve
alpha in PNG. `RasterExportReport` records the effective matte and whether JPEG supplied its
white default.

The default decoded-image budget accepts the byte and intrinsic-pixel limits described above,
including recursively embedded SVG resources. This budget is separate from the final PNG/JPEG
dimensions.

### Vector PDF

`PdfOptions` intentionally does not reuse the PNG/JPEG pixmap limit. Its `PdfPagePolicy` supports:

- `FitSvg` (the library default), which uses the intrinsic SVG dimensions as PDF points;
- `Fixed { width_pt, height_pt }`, which fits and centers the SVG on a fixed page;
- `FitCssWidth { max_width_px }`, which models a responsive CSS viewport and converts 96 CSS
  pixels per inch to 72 PDF points per inch.

The page remains vector regardless of its dimensions. SVG filters may require localized bitmap
sampling inside the PDF; `PdfOptions` requests a filter scale of 4 by default and caps the aggregate
filter bitmap plan at 33,554,432 pixels. Merman lowers the effective filter scale when necessary.
Embedded raster images use the same independent decoded-image policy described above.

`page_paint` optionally paints a solid color across the PDF page before the SVG is drawn. Like the
raster matte, it belongs to the output container rather than the diagram theme. `PdfExportReport`
records the page geometry, page paint, localized filter plan, image plan, conversion plan, font
decisions, and sealed SVG resource fingerprint used by the export.

Unbounded modes are scoped deliberately. `RasterOptions::with_unbounded_size()` affects only the
final PNG/JPEG pixmap. `PdfOptions::with_unbounded_filter_images()` affects only localized PDF
filter bitmaps. `EmbeddedImageLimit::unbounded()` affects only embedded image decoding. None of
them disables parser, layout, label, SVG-byte, or recursive-backend capability limits.

## CLI sizing behavior

For PNG/JPEG previews, use `--raster-fit-width` and/or `--raster-fit-height` to downscale without
upscaling, then use `--scale` for device-pixel ratio. The default pixmap budget can be changed with `--raster-max-width`,
`--raster-max-height`, and `--raster-max-pixels`, or disabled for trusted input with
`--raster-unbounded`. When the CLI automatically constrains an output, it reports the requested
and final pixel dimensions on stderr unless `--quiet` is set.

Native `render` and `batch` use JPEG quality `90` by default. Set `--jpeg-quality` to a value
from `1` to `100` to change it. Use PNG for transparent backgrounds or choose an opaque
JPEG background such as `--background white`.

The `mmdc` command's PDF export without `--pdfFit` uses a fixed 612-by-792-point Letter
approximation. With `--pdfFit`, Merman uses `FitCssWidth`: `--width` supplies the CSS viewport
width (800 pixels by default), responsive SVG width is constrained to that viewport, and the
result is converted at 72/96 PDF points per CSS pixel. This matches the sizing units used by
Chromium's CSS-to-PDF path; the resulting drawing is still produced by Merman's browserless
vector backend.

Native PDF export records `merman` as the document creator and uses the root SVG `<title>` when
present. For an implicit SVG viewport, PDF uses the same inline pixel `max-width` fallback as
raster export. `FitSvg` still uses one PDF point per intrinsic SVG unit.

PDF filter sampling is controlled by `--pdf-filter-scale`, `--pdf-max-filter-image-pixels`, and
`--pdf-filter-images-unbounded`. Embedded image decoding is controlled for both raster and PDF export by
`--embedded-image-max-pixels`, `--embedded-image-max-total-pixels`, and
`--embedded-images-unbounded`. Markdown batch work is admitted against the selected resource
profile's aggregate scheduling-weight budget. Use
`--resource-limit max_scheduling_weight_bytes=BYTES` with `--jobs` only when a scoped override is
required.

## Library usage

Enable the export outputs the application uses (`outlined-svg`, `png`, `jpeg`, and/or `pdf`) plus
the required diagram and layout features on the `merman` crate. PNG and JPEG share bitmap
preparation; PDF has its own vector export path; Outlined SVG shares the `merman-usvg` glyph-outline
path (see [Outlined SVG](SVG_OUTPUT_PIPELINE.md#outlined-svg) for the full `render_outlined_svg_with`
example). The following Flowchart example exports PNG and PDF using system fonts.

```toml
[dependencies]
merman = { version = "0.11.0", default-features = false, features = ["diagram-flowchart", "layout-dagre", "png", "pdf", "system-fonts"] }
```

```rust
use merman::svg::export::{PdfOptions, PdfPagePolicy, RasterFitBox, RasterOptions};
use merman::{OperationControl, RenderOutput, RenderRequest, Renderer, SvgRequest};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let renderer = Renderer::new();
    let source = "flowchart TD; A[Layer 7\\nHTTP]-->B;";
    let svg = SvgRequest {
        options: merman::svg::SvgRenderOptions {
            diagram_id: Some("export-doc-example".to_string()),
            ..Default::default()
        },
        ..Default::default()
    };
    let raster = RasterOptions::default()
        .with_fit_to(RasterFitBox::contain(960, 540))
        .with_scale(2.0)
        .with_matte("white");
    let RenderOutput::Document(Some(document)) = renderer.render(RenderRequest::document(
        source,
        OperationControl::new(),
        svg,
    ))? else {
        return Err("no Mermaid diagram detected".into());
    };
    let png = document.export_png(&raster, OperationControl::new())?;

    let pdf = PdfOptions::default().with_page_policy(PdfPagePolicy::FitCssWidth {
        max_width_px: 800.0,
    });
    let pdf = document.export_pdf(&pdf, OperationControl::new())?;

    std::fs::write("diagram.png", png.bytes())?;
    std::fs::write("diagram.pdf", pdf.bytes())?;
    Ok(())
}
```

Use `prepare_png_export`, `prepare_jpeg_export`, `prepare_pdf_export`, or
`prepare_outlined_svg_export` when a scheduler must inspect the frozen allocation report before
encoding. Calling `encode()` on the prepared value returns the same evidence-bearing
`RasterOutput`, `PdfOutput`, or `OutlinedSvgOutput` as the corresponding one-step `export_*` method.

`RenderedDocument` freezes layout, terminal SVG resources, render evidence, and the standalone SVG
admission once. Document completion does not enforce that SVG receipt; inspect
`standalone_svg_admission()` before publishing the SVG. Each native projection receives its own
cancellation control, independently enforces the request's portability requirement, and returns a
target-owned admission receipt. Native font projections retain the font bytes admitted during
layout while using an independent export session. Cancelling or expiring the completed render's
control does not cancel a later projection; a failed projection does not poison the document.
Calling `into_bytes()` is an explicit lossy projection that discards those receipts.

The same path is available as a runnable repository example:

```sh
cargo run -p merman --features png,system-fonts --example render_png
```

If an application already owns SVG text, finalize it before calling low-level encoders. Those
encoders accept only the sealed `ResvgCompatibleSvg` artifact:

```toml
[dependencies]
merman-model = { version = "0.11.0", default-features = false }
merman-render = { version = "0.11.0", default-features = false }
merman-export = { version = "0.11.0", default-features = false, features = ["png", "jpeg", "pdf", "system-fonts"] }
```

```rust
use merman_model::OperationControl;
use merman_export::{
    PdfOptions, RasterOptions, svg_to_jpeg_controlled, svg_to_pdf_controlled,
    svg_to_png_controlled,
};
use merman_render::{environment::RenderEnvironment, svg::finalize_resvg_svg};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;
    let control = OperationControl::new();
    let session = RenderEnvironment::deterministic().begin_session_with_control(control.clone())?;
    let svg = finalize_resvg_svg(source, &session)?;

    let raster = RasterOptions::default().with_scale(2.0);
    let png = svg_to_png_controlled(&svg, &raster, control.clone())?;
    let jpeg = svg_to_jpeg_controlled(&svg, &raster, control.clone())?;
    let pdf = svg_to_pdf_controlled(&svg, &PdfOptions::default(), control)?;

    std::fs::write("image.png", png)?;
    std::fs::write("image.jpg", jpeg)?;
    std::fs::write("image.pdf", pdf)?;
    Ok(())
}
```

The `pdf` feature exposes no PNG or JPEG API. Its current `krilla-svg` dependency still brings a
transitive SVG/raster implementation closure, so this is an API and direct-feature boundary rather
than a claim that a PDF-only binary contains no raster implementation at all. The artifact-profile
closure checks record that residual explicitly.

Use `prepare_raster`, `prepare_pdf`, or `prepare_outlined_svg` when a host needs to inspect frozen
export evidence or reserve memory before encoding. `PreparedRaster::report_for_output`,
`PreparedPdf::report`, and `PreparedOutlinedSvg::report` expose that evidence without reparsing the
SVG. Their scheduling weights include the native recursive-backend worker stack in addition to
output pixels, decoded images, and encoder overhead. Low-level `merman-export` functions return `merman_export::ExportError`, whose backend error
variants (`SvgParse(String)`, `PngEncode(String)`, `JpegEncode(String)`, `PdfConvert(String)`)
carry sanitized diagnostic cause messages.

## Known gaps

- Nonempty caller scoped CSS invalidates renderer-owned formula evidence. PNG, JPEG, PDF, and
  explicit `resvg-safe` SVG reject a prepared formula combined with `SvgOutputPolicy::scoped_css`
  (CLI `--css-file` / `--cssFile`) before publication. Global path rules can change native formula
  paint even through root definitions. Omit caller CSS for native formula export, or use parity
  SVG in a browser. Ordinary diagrams without prepared formulas, including the literal math branch
  with `htmlLabels: false`, retain native CSS export support. Mermaid's generated theme and
  `classDef` styles are separate from caller scoped CSS.
- The `<text>` fallback for browser-only HTML labels is approximate and is not expected to be
  pixel-identical to Chromium.
- Fallback typography is resolved from the source element context before `foreignObject` removal.
  Host CSS injected after that point can restyle generated text, but cannot recompute the wrapping
  or placement that Merman already measured.
- Complex nested HTML, icons, rich CSS, browser fonts, and filter rendering may differ from the
  upstream browser result.
- Browser print pagination, margins, and CSS print behavior are outside the pure-Rust PDF contract.
