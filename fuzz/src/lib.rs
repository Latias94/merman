#![forbid(unsafe_code)]

#[cfg(feature = "parse")]
use merman as parse_api;
#[cfg(feature = "ascii")]
use merman::AsciiRequest;
#[cfg(feature = "ascii")]
use merman::ascii::{
    AsciiCharset, AsciiColorMode, AsciiGraphPresentation, AsciiLayoutProfile, AsciiOutput,
    AsciiOutputEncoding, AsciiRenderOptions, AsciiResourceLimitId, AsciiResourcePolicy,
    AsciiTrimPolicy, AsciiViewportPolicy, OverflowPolicy, TerminalWidthProfile,
    normalize_terminal_text,
};
#[cfg(feature = "render")]
use merman::svg::{RenderResourcePolicy, ResourceLimitId, SvgPipeline, TextMeasurementPolicy};
#[cfg(any(feature = "render", feature = "ascii"))]
use merman::{
    OperationControl, ParseOptions, RenderOutput, RenderRequest, Renderer,
    model::runtime::RuntimePolicy,
};
#[cfg(feature = "render")]
use merman::{SvgEnvironment, SvgRequest};
#[cfg(feature = "svg")]
use roxmltree::Document;

#[cfg(feature = "parse")]
pub const MAX_PARSE_INPUT_BYTES: usize = 256 * 1024;
#[cfg(feature = "render")]
pub const MAX_RENDER_INPUT_BYTES: usize = 32 * 1024;
#[cfg(feature = "ascii")]
pub const MAX_ASCII_INPUT_BYTES: usize = 32 * 1024;
#[cfg(feature = "svg")]
pub const MAX_SVG_INPUT_BYTES: usize = 256 * 1024;

pub fn bounded_utf8(data: &[u8], max_bytes: usize) -> Option<&str> {
    if data.len() > max_bytes {
        return None;
    }
    std::str::from_utf8(data).ok()
}

#[cfg(feature = "parse")]
#[path = "../../crates/merman-core/tests/support/parse_equivalence.rs"]
mod parse_equivalence;
#[cfg(feature = "parse")]
pub use parse_equivalence::{
    assert_known_type_parse_paths, assert_parse_paths, deterministic_engine,
};

#[cfg(feature = "render")]
#[derive(Debug, Clone)]
pub struct BoundedRenderer {
    renderer: Renderer,
    request: SvgRequest,
}

#[cfg(feature = "render")]
impl BoundedRenderer {
    pub fn render_resvg_safe_svg(
        &self,
        source: &str,
    ) -> Result<Option<String>, merman::RenderError> {
        let output = self.renderer.render(RenderRequest::svg(
            source,
            OperationControl::new(),
            self.request.clone(),
        ))?;
        let RenderOutput::Svg(output) = output else {
            unreachable!("an SVG request must produce an SVG output variant");
        };
        Ok(output.map(|output| output.into_parts().0))
    }
}

#[cfg(feature = "render")]
pub fn bounded_renderer() -> BoundedRenderer {
    let mut limits = RenderResourcePolicy::interactive();
    for (id, value) in [
        (ResourceLimitId::MaxSourceBytes, MAX_RENDER_INPUT_BYTES),
        (ResourceLimitId::MaxSvgBytes, 4 * 1024 * 1024),
        (ResourceLimitId::MaxModelItems, 2_048),
        (ResourceLimitId::MaxModelTextBytes, 256 * 1024),
        (ResourceLimitId::MaxLayoutWorkUnits, 250_000),
    ] {
        limits
            .apply_limit(id, value)
            .expect("fuzz resource policy uses overridable positive limits");
    }

    let input_policy = *limits.input_policy();
    let renderer = Renderer::new()
        .with_runtime_policy(
            RuntimePolicy::deterministic().with_fixed_unix_millis(1_735_689_600_000),
        )
        .with_parse_options(ParseOptions::strict())
        .with_resource_policy(input_policy);
    let mut options = SvgRequest::default().options;
    options.diagram_id = Some("fuzz".to_string());
    let request = SvgRequest {
        environment: SvgEnvironment::deterministic()
            .with_text_measurement_policy(TextMeasurementPolicy::deterministic())
            .with_resource_policy(limits),
        options,
        pipeline: Some(SvgPipeline::resvg_safe()),
        ..SvgRequest::default()
    };

    BoundedRenderer { renderer, request }
}

#[cfg(feature = "ascii")]
#[derive(Debug, Clone)]
pub struct BoundedAsciiRenderer {
    renderer: Renderer,
    resources: AsciiResourcePolicy,
}

#[cfg(feature = "ascii")]
impl BoundedAsciiRenderer {
    pub fn render_ascii_with_request(
        &self,
        source: &str,
        mut request: AsciiRequest,
    ) -> Result<Option<AsciiOutput>, merman::RenderError> {
        request.resources = self.resources;
        let output = self.renderer.render(RenderRequest::ascii(
            source,
            OperationControl::new(),
            request,
        ))?;
        let RenderOutput::Ascii(output) = output else {
            unreachable!("an ASCII request must produce an ASCII output variant");
        };
        Ok(output)
    }
}

#[cfg(feature = "ascii")]
pub fn bounded_ascii_renderer() -> BoundedAsciiRenderer {
    let mut input_policy = merman_model::resources::InputResourcePolicy::for_profile(
        merman_model::resources::ResourceProfile::Interactive,
    );
    for (id, value) in [
        (
            merman_model::resources::InputResourceLimitId::MaxSourceBytes,
            MAX_ASCII_INPUT_BYTES,
        ),
        (
            merman_model::resources::InputResourceLimitId::MaxModelItems,
            1_024,
        ),
        (
            merman_model::resources::InputResourceLimitId::MaxModelTextBytes,
            128 * 1024,
        ),
    ] {
        input_policy
            .apply_limit(id, value)
            .expect("ASCII fuzz input resource policy uses valid limits");
    }

    let mut resources =
        AsciiResourcePolicy::for_profile(merman_model::resources::ResourceProfile::Interactive);
    for (id, value) in [
        (AsciiResourceLimitId::MaxLayoutWorkUnits, 200_000),
        (AsciiResourceLimitId::MaxGridCells, 250_000),
        (AsciiResourceLimitId::MaxDocumentCells, 250_000),
        (AsciiResourceLimitId::MaxOutputBytes, 512 * 1024),
    ] {
        resources = resources
            .with_limit(id, value)
            .expect("ASCII fuzz target resource policy uses valid limits");
    }

    let renderer = Renderer::new()
        .with_runtime_policy(
            RuntimePolicy::deterministic().with_fixed_unix_millis(1_735_689_600_000),
        )
        .with_parse_options(ParseOptions::strict())
        .with_resource_policy(input_policy);

    BoundedAsciiRenderer {
        renderer,
        resources,
    }
}

/// Decodes optional 4-byte randomized option framing (sentinel `0x01`) plus bounded UTF-8 source.
///
/// Raw `.mmd` seed files without the `0x01` prefix are accepted as-is with deterministic options
/// derived from the input bytes so plain Mermaid seeds also exercise varied option combinations.
#[cfg(feature = "ascii")]
pub fn decode_ascii_fuzz_input(data: &[u8]) -> Option<(AsciiRequest, &str)> {
    let (flags, source_bytes) = if data.len() >= 4 && data[0] == 0x01 {
        ([data[1], data[2], data[3]], &data[4..])
    } else {
        let f0 = data.first().copied().unwrap_or(0);
        let f1 = data.get(1).copied().unwrap_or(0);
        let f2 = data.get(2).copied().unwrap_or(0);
        ([f0, f1, f2], data)
    };
    let source = bounded_utf8(source_bytes, MAX_ASCII_INPUT_BYTES)?;

    let mut options = match flags[0] & 0x01 {
        0 => AsciiRenderOptions::ascii(),
        _ => AsciiRenderOptions::unicode(),
    };
    options.charset = match flags[0] & 0x01 {
        0 => AsciiCharset::Ascii,
        _ => AsciiCharset::Unicode,
    };
    options.color_mode = match (flags[0] >> 1) % 5 {
        0 => AsciiColorMode::Plain,
        1 => AsciiColorMode::Ansi16,
        2 => AsciiColorMode::Ansi256,
        3 => AsciiColorMode::TrueColor,
        _ => AsciiColorMode::Html,
    };
    options.terminal_width_profile = match (flags[0] >> 4) & 0x01 {
        0 => TerminalWidthProfile::Unicode,
        _ => TerminalWidthProfile::Cjk,
    };
    options.layout_profile = match flags[1] % 3 {
        0 => AsciiLayoutProfile::Canonical,
        1 => AsciiLayoutProfile::Compact,
        _ => AsciiLayoutProfile::Auto,
    };
    options.graph_presentation = match (flags[1] >> 2) & 0x01 {
        0 => AsciiGraphPresentation::Strict,
        _ => AsciiGraphPresentation::Adaptive,
    };

    let viewport = match (flags[1] >> 3) % 4 {
        0 => AsciiViewportPolicy::unrestricted(),
        mode => {
            let max_width = 20usize + usize::from(flags[2] % 141);
            let overflow = match mode {
                1 => OverflowPolicy::Fallback,
                2 => OverflowPolicy::Allow,
                _ => OverflowPolicy::Error,
            };
            let trim = match (flags[1] >> 5) & 0x01 {
                0 => AsciiTrimPolicy::Preserve,
                _ => AsciiTrimPolicy::TrimTrailingSpaces,
            };
            AsciiViewportPolicy::with_max_width(max_width)
                .overflow(overflow)
                .trim(trim)
        }
    };

    Some((
        AsciiRequest {
            options,
            viewport,
            ..AsciiRequest::default()
        },
        source,
    ))
}

#[cfg(feature = "ascii")]
pub fn assert_safe_ascii_output(output: &AsciiOutput, viewport: AsciiViewportPolicy) {
    // 1. Plain output must never contain unescaped C0/C1/DEL/Bidi/Tag/invisible controls or Zalgo.
    if output.encoding == AsciiOutputEncoding::Plain {
        for line in output.text.split('\n') {
            assert_eq!(
                normalize_terminal_text(line),
                line,
                "Plain ASCII output contained unsafe or unnormalized terminal text: {line:?}"
            );
        }
    }

    // 2. Fallback overflow policy must respect max_width whenever emitted_overflowed is false.
    if let Some(max_width) = viewport.max_width
        && viewport.overflow == OverflowPolicy::Fallback
        && !output.emitted_overflowed
    {
        assert!(
            output.emitted_extent.width <= max_width,
            "Fallback ASCII output exceeded max_width ({max_width}): actual width {}",
            output.emitted_extent.width
        );
    }
}

#[cfg(feature = "ascii")]
pub fn fuzz_ascii_bytes(renderer: &BoundedAsciiRenderer, data: &[u8]) {
    let Some((request, source)) = decode_ascii_fuzz_input(data) else {
        return;
    };

    if let Ok(Some(first)) = renderer.render_ascii_with_request(source, request.clone()) {
        assert_safe_ascii_output(&first, request.viewport);

        // Determinism check: identical inputs must yield identical output text and metadata.
        let second = renderer
            .render_ascii_with_request(source, request.clone())
            .expect("deterministic ASCII re-render must not fail")
            .expect("deterministic ASCII re-render must return output");
        assert_eq!(
            first.text, second.text,
            "ASCII render must be deterministic"
        );
        assert_eq!(first.projection, second.projection);
        assert_eq!(first.outcome, second.outcome);
        assert_eq!(first.emitted_extent, second.emitted_extent);
    }

    // Always also verify Plain + bounded Fallback path so terminal-safety invariants are hit even
    // when randomized options selected a colored mode or unrestricted viewport.
    let plain_fallback = AsciiRequest {
        options: AsciiRenderOptions::unicode().with_color_mode(AsciiColorMode::Plain),
        viewport: AsciiViewportPolicy::with_max_width(80).overflow(OverflowPolicy::Fallback),
        ..AsciiRequest::default()
    };
    if let Ok(Some(output)) = renderer.render_ascii_with_request(source, plain_fallback.clone()) {
        assert_safe_ascii_output(&output, plain_fallback.viewport);
    }
}

#[cfg(feature = "svg")]
pub fn is_well_formed_svg(svg: &str) -> bool {
    Document::parse(svg).is_ok_and(|document| {
        document
            .root_element()
            .tag_name()
            .name()
            .eq_ignore_ascii_case("svg")
    })
}

#[cfg(feature = "svg")]
pub fn assert_resvg_safe_svg(svg: &str) {
    let session = merman_render::environment::RenderEnvironment::deterministic()
        .begin_session()
        .expect("parity render session must be constructible");
    let normalized = merman_render::svg::finalize_resvg_svg(svg, &session)
        .unwrap_or_else(|error| panic!("resvg-safe output failed terminal validation: {error}"));
    assert_eq!(
        normalized.as_str(),
        svg,
        "resvg-safe output was not terminally normalized"
    );

    let document = Document::parse(svg)
        .unwrap_or_else(|error| panic!("successful SVG output is not well formed: {error}"));
    let root = document.root_element();
    assert!(
        root.tag_name().name().eq_ignore_ascii_case("svg"),
        "successful SVG output has a non-SVG root"
    );

    for node in document.descendants().filter(roxmltree::Node::is_element) {
        let local_name = node.tag_name().name();
        assert!(
            !is_active_svg_element(local_name),
            "resvg-safe output retained active element <{local_name}>"
        );

        for attribute in node.attributes() {
            let name = attribute.name();
            assert!(
                !is_event_handler_attribute(name),
                "resvg-safe output retained event attribute {name}"
            );
        }
    }
}

#[cfg(feature = "svg")]
fn is_active_svg_element(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "script" | "iframe" | "object" | "embed" | "foreignobject"
    )
}

#[cfg(feature = "svg")]
fn is_event_handler_attribute(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() > 2
        && name
            .get(..2)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("on"))
        && bytes[2].is_ascii_alphabetic()
}

#[cfg(all(test, feature = "tree-sitter"))]
mod tree_sitter_edits;

#[cfg(test)]
mod tests {
    #[cfg(feature = "svg")]
    use super::assert_resvg_safe_svg;
    #[cfg(feature = "parse")]
    use super::{assert_known_type_parse_paths, assert_parse_paths, deterministic_engine};
    #[cfg(feature = "parse")]
    use merman::ParseOptions;

    #[cfg(feature = "parse")]
    #[test]
    fn incomplete_directive_recovery_preserves_each_parse_path_contract() {
        let engine = deterministic_engine();
        for source in [
            include_str!("../seeds/mermaid/31_gitgraph_incomplete_directive_ci.mmd"),
            include_str!("../seeds/mermaid/32_gitgraph_incomplete_directive_minimal.mmd"),
        ] {
            let strict = engine
                .parse_diagram_sync(source, ParseOptions::strict())
                .expect("strict preprocessing removes the unfinished directive through EOF")
                .expect("the remaining gitGraph prefix must parse");
            let lenient = engine
                .parse_diagram_sync(source, ParseOptions::lenient())
                .expect("line recovery suppresses the invalid merge")
                .expect("the recovered gitGraph failure must produce an error diagram");
            assert_eq!(strict.meta.diagram_type, "gitGraph", "{source}");
            assert_eq!(lenient.meta.diagram_type, "error", "{source}");
            assert_parse_paths(&engine, source);
            assert_known_type_parse_paths(&engine, "gitGraph", source);
        }
    }

    #[cfg(feature = "svg")]
    #[test]
    fn css_url_oracle_does_not_treat_function_name_suffixes_as_url_functions() {
        assert_resvg_safe_svg(
            r##"<svg xmlns="http://www.w3.org/2000/svg"><path style="filter:filterBurl(file:///tmp/x);stroke:#033"/></svg>"##,
        );
    }

    #[cfg(feature = "svg")]
    #[test]
    fn terminal_finalizer_is_idempotent_for_unclosed_css_crash_seed() {
        let svg = include_str!("../seeds/svg/04_unclosed-css-ci.svg");
        let session = merman_render::environment::RenderEnvironment::deterministic()
            .begin_session()
            .expect("parity render session must be constructible");
        let sanitized = merman_render::svg::finalize_resvg_svg(svg, &session)
            .expect("the well-formed CI crash seed must be sanitizable");
        let sanitized = sanitized.as_ref();
        assert_resvg_safe_svg(sanitized);
        // Hardened CSS boundary validation drops the malformed rule preceded by a stray `}`.
        assert!(sanitized.contains("<style></style>"), "{sanitized}");
        assert!(!sanitized.contains("animatiw:"), "{sanitized}");
        let again = merman_render::svg::finalize_resvg_svg(sanitized, &session)
            .expect("sanitized SVG must remain idempotent");
        assert_eq!(again.as_ref(), sanitized);
    }

    #[cfg(feature = "svg")]
    #[test]
    fn terminal_finalizer_is_idempotent_for_unquoted_trailing_css_escape() {
        let session = merman_render::environment::RenderEnvironment::deterministic()
            .begin_session()
            .expect("parity render session must be constructible");
        for (svg, expected_css) in [
            (
                include_str!("../seeds/svg/06_unquoted_css_escape_ci.svg"),
                ".safe{fill:#123456;content:\"A\\\"B\";font-family:'A\\\\'}.broken{stroke:blue;content:nfinished\u{FFFD}}",
            ),
            (
                include_str!("../seeds/svg/07_unquoted_css_escape_minimal.svg"),
                ".a{content:x\u{FFFD}}",
            ),
        ] {
            let sanitized = merman_render::svg::finalize_resvg_svg(svg, &session)
                .expect("well-formed SVG with malformed CSS must be sanitizable");
            assert_resvg_safe_svg(sanitized.as_ref());
            let document = roxmltree::Document::parse(sanitized.as_ref()).unwrap();
            let css = document
                .descendants()
                .find(|node| node.has_tag_name("style"))
                .and_then(|node| node.text());
            assert_eq!(css, Some(expected_css), "safe declarations must survive");
        }
    }

    #[cfg(feature = "svg")]
    #[test]
    fn terminal_finalizer_preserves_closed_css_identifier_escapes() {
        assert_resvg_safe_svg(
            r##"<svg xmlns="http://www.w3.org/2000/svg"><style>.paired{font-family:font\\}.hex{font-family:\31}.close{font-family:font\}}</style></svg>"##,
        );
    }

    #[cfg(feature = "svg")]
    #[test]
    fn terminal_finalizer_drops_unclosed_css_tokens_and_preserves_safe_css() {
        let svg = include_str!("../seeds/svg/05_unclosed-css-tokens.svg");
        let session = merman_render::environment::RenderEnvironment::deterministic()
            .begin_session()
            .expect("parity render session must be constructible");
        let sanitized = merman_render::svg::finalize_resvg_svg(svg, &session)
            .expect("unclosed CSS tokens must be removable");
        assert_resvg_safe_svg(sanitized.as_ref());

        let document = roxmltree::Document::parse(sanitized.as_ref())
            .expect("sanitized SVG must remain well formed");
        let styles: Vec<_> = document
            .descendants()
            .filter(|node| node.has_tag_name("style"))
            .map(|node| node.text().unwrap_or_default())
            .collect();
        assert_eq!(
            styles,
            [
                r##".safe{fill:#123456;content:"A\"B";font-family:'A\\'}.broken{stroke:blue;}"##,
                ".single{fill:green;}",
                ".escaped{fill:purple;}",
                ".trailing{fill:orange;}",
                ".comment{fill:teal;}",
                ".url{fill:black;}",
                r##".safe-url{fill:url(#paint);content:"45deg"}"##,
            ]
        );
        let rect = document
            .descendants()
            .find(|node| node.has_tag_name("rect"))
            .expect("the safe rectangle must be preserved");
        assert_eq!(rect.attribute("style"), Some("fill:#123456"));
    }

    #[cfg(feature = "svg")]
    #[test]
    #[should_panic(expected = "resvg-safe output was not terminally normalized")]
    fn terminal_oracle_rejects_an_actual_unsafe_css_url() {
        assert_resvg_safe_svg(
            r##"<svg xmlns="http://www.w3.org/2000/svg"><path style="fill:url('file:///tmp/x')"/></svg>"##,
        );
    }

    #[cfg(feature = "ascii")]
    #[test]
    fn ascii_fuzz_harness_satisfies_safety_width_and_determinism_on_all_seeds() {
        let renderer = super::bounded_ascii_renderer();
        let seed_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds/ascii");
        let mut count = 0usize;
        for entry in std::fs::read_dir(&seed_dir).expect("seeds/ascii directory must exist") {
            let path = entry.expect("seed entry").path();
            if path.is_file() {
                let data = std::fs::read(&path).expect("seed file should be readable");
                super::fuzz_ascii_bytes(&renderer, &data);
                count += 1;
            }
        }
        assert!(
            count >= 6,
            "expected committed ASCII fuzz seeds, found {count}"
        );
    }
}
