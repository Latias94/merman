mod request;

#[cfg(test)]
use crate::common::parse_options;
use crate::common::{BindingError, BindingOptions, source_text};
use crate::svg_options::{SvgOutputProfileSelection, SvgOverrides, ValidatedSvgOverrides};
use request::RenderRequestPlan;

pub(crate) use crate::operation::RenderOutputMode;

#[cfg(test)]
thread_local! {
    pub(crate) static RENDER_CONFIG_COMPILATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static RENDER_ENGINE_MATERIALIZATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn render_svg(source: &[u8], options_json: &[u8]) -> Result<Vec<u8>, BindingError> {
    execute_once_data("svg", source, options_json)
}

pub fn layout_json(source: &[u8], options_json: &[u8]) -> Result<Vec<u8>, BindingError> {
    execute_once_data("layout-json", source, options_json)
}

#[cfg(feature = "draw-list")]
pub fn draw_list_json(source: &[u8], options_json: &[u8]) -> Result<Vec<u8>, BindingError> {
    execute_once_data("draw-list-json", source, options_json)
}

#[cfg(feature = "draw-list")]
pub fn draw_list_binary(source: &[u8], options_json: &[u8]) -> Result<Vec<u8>, BindingError> {
    crate::artifact_contract::default_artifact_contract().draw_list_binary_once_with_services(
        source,
        options_json,
        crate::BindingEngineServices::new(),
        crate::OperationControl::new(),
    )
}

pub fn edge_geometry_json(source: &[u8], options_json: &[u8]) -> Result<Vec<u8>, BindingError> {
    execute_once_data("edge-geometry-json", source, options_json)
}

#[derive(Clone)]
pub(crate) struct CachedRenderEngine {
    plan: RenderRequestPlan,
}

#[derive(Clone)]
pub(crate) struct RenderOperationConfig {
    plan: request::RenderOperationConfig,
    #[cfg(feature = "native-compact")]
    pub(crate) web_compact_defaults: bool,
}

impl CachedRenderEngine {
    pub(crate) fn warmup(&self, artifact: &crate::ValidatedArtifactContract) {
        self.plan.warmup(artifact);
    }

    pub(crate) fn prepare_source(
        &self,
        source: &[u8],
        control: merman::OperationControl,
    ) -> Result<merman::PreparedSource, BindingError> {
        self.plan.prepare_source(source_text(source)?, control)
    }

    pub(crate) fn runtime_policy(&self) -> merman::model::runtime::RuntimePolicy {
        self.plan.runtime_policy()
    }

    pub(crate) fn render_prepared_svg(
        &self,
        source: &merman::PreparedSource,
        control: merman::OperationControl,
        changes: Option<ValidatedSvgOverrides>,
    ) -> Result<String, BindingError> {
        self.plan
            .render_svg_output(
                request::RenderInput::Prepared(source),
                control,
                false,
                changes,
            )?
            .into_svg_text()
    }

    pub(crate) fn render_prepared_output(
        &self,
        source: &merman::PreparedSource,
        operation: crate::OperationKey,
        control: merman::OperationControl,
        mode: RenderOutputMode,
    ) -> Result<crate::operation::BindingOperationOutput, BindingError> {
        let input = request::RenderInput::Prepared(source);
        match operation {
            crate::OperationKey::Svg => {
                self.plan
                    .render_svg_output(input, control, mode.metadata(), None)
            }
            crate::OperationKey::LayoutJson => self
                .plan
                .layout_json(input, control)
                .map(crate::operation::BindingOperationOutput::plain),
            #[cfg(feature = "draw-list")]
            crate::OperationKey::DrawListBin => self
                .plan
                .draw_list_binary(input, control)
                .map(crate::operation::BindingOperationOutput::plain),
            #[cfg(feature = "draw-list")]
            crate::OperationKey::DrawListJson if mode == RenderOutputMode::DrawListBinary => self
                .plan
                .draw_list_binary(input, control)
                .map(crate::operation::BindingOperationOutput::plain),
            #[cfg(feature = "draw-list")]
            crate::OperationKey::DrawListJson => self
                .plan
                .draw_list_json(input, control)
                .map(crate::operation::BindingOperationOutput::plain),
            crate::OperationKey::EdgeGeometryJson => self
                .plan
                .edge_geometry_json(input, control)
                .map(crate::operation::BindingOperationOutput::plain),
            _ => unreachable!("prepared output is a supported graphical operation"),
        }
    }

    pub(crate) fn render_svg_output(
        &self,
        source: &[u8],
        control: merman::OperationControl,
        include_metadata: bool,
        overlay: Option<ValidatedSvgOverrides>,
    ) -> Result<crate::operation::BindingOperationOutput, BindingError> {
        let source = source_text(source)?;
        self.plan.render_svg_output(
            request::RenderInput::Source(source),
            control,
            include_metadata,
            overlay,
        )
    }

    pub(crate) fn layout_json(
        &self,
        source: &[u8],
        control: merman::OperationControl,
    ) -> Result<Vec<u8>, BindingError> {
        let source = source_text(source)?;
        self.plan
            .layout_json(request::RenderInput::Source(source), control)
    }

    pub(crate) fn draw_list(
        &self,
        source: &[u8],
        control: merman::OperationControl,
        mode: RenderOutputMode,
    ) -> Result<Vec<u8>, BindingError> {
        #[cfg(feature = "draw-list")]
        {
            let input = request::RenderInput::Source(source_text(source)?);
            match mode {
                RenderOutputMode::DrawListBinary => self.plan.draw_list_binary(input, control),
                _ => self.plan.draw_list_json(input, control),
            }
        }

        #[cfg(not(feature = "draw-list"))]
        {
            let _ = (source, control);
            let name = if mode == RenderOutputMode::DrawListBinary {
                "draw_list_binary"
            } else {
                "draw_list_json"
            };
            Err(crate::common::feature_required_error(name, "draw-list"))
        }
    }

    pub(crate) fn edge_geometry_json(
        &self,
        source: &[u8],
        control: merman::OperationControl,
    ) -> Result<Vec<u8>, BindingError> {
        let source = source_text(source)?;
        self.plan
            .edge_geometry_json(request::RenderInput::Source(source), control)
    }

    pub(crate) fn svg_plan_json(
        &self,
        source: &[u8],
        control: merman::OperationControl,
    ) -> Result<Vec<u8>, BindingError> {
        let source = source_text(source)?;
        self.plan.svg_plan_json(source, control)
    }

    #[cfg(feature = "png")]
    pub(crate) fn render_png_output(
        &self,
        source: &[u8],
        control: merman::OperationControl,
        include_metadata: bool,
    ) -> Result<crate::operation::BindingOperationOutput, BindingError> {
        let source = source_text(source)?;
        self.plan
            .render_png_output(source, control, include_metadata)
    }

    #[cfg(feature = "jpeg")]
    pub(crate) fn render_jpeg_output(
        &self,
        source: &[u8],
        control: merman::OperationControl,
        include_metadata: bool,
    ) -> Result<crate::operation::BindingOperationOutput, BindingError> {
        let source = source_text(source)?;
        self.plan
            .render_jpeg_output(source, control, include_metadata)
    }

    #[cfg(feature = "pdf")]
    pub(crate) fn render_pdf_output(
        &self,
        source: &[u8],
        control: merman::OperationControl,
        include_metadata: bool,
    ) -> Result<crate::operation::BindingOperationOutput, BindingError> {
        let source = source_text(source)?;
        self.plan
            .render_pdf_output(source, control, include_metadata)
    }
}

impl RenderOperationConfig {
    pub(crate) fn outlines(&self) -> bool {
        self.plan.outlines()
    }

    pub(crate) fn can_override_background(&self) -> bool {
        self.plan.can_override_background()
    }

    pub(crate) fn validate_overrides(
        &self,
        mut changes: SvgOverrides,
        artifact: &crate::ValidatedArtifactContract,
    ) -> Result<ValidatedSvgOverrides, BindingError> {
        if self.plan.is_mermaid_12() {
            match changes.profile {
                Some(SvgOutputProfileSelection::Compact) => {
                    return Err(BindingError::invalid_options_json(
                        "compatibility `mermaid-12` cannot be combined with svg.profile `compact`",
                    ));
                }
                Some(SvgOutputProfileSelection::Auto) => {
                    changes.profile = Some(SvgOutputProfileSelection::Parity)
                }
                _ => {}
            }
        }
        changes.validate(artifact)
    }

    pub(crate) fn validate_svg_outlines(
        &self,
        operation: crate::OperationKey,
        artifact: &crate::ValidatedArtifactContract,
    ) -> Result<(), BindingError> {
        if !self.plan.outlines() {
            return Ok(());
        }
        if operation != crate::OperationKey::Svg {
            return Err(BindingError::invalid_argument(
                "svg.outlines applies only to the svg operation",
            ));
        }
        if !artifact.exposes_capability(crate::CapabilityKey::OutlinedSvg) {
            return Err(BindingError::missing_capability(
                "outlined-svg",
                "svg.outlines requires an artifact built with outlined-svg",
            ));
        }
        Ok(())
    }

    pub(crate) fn compile(
        options: &BindingOptions,
        runtime_policy: merman::model::runtime::RuntimePolicy,
        artifact: &crate::ValidatedArtifactContract,
        theme: Option<merman::theme::ThemeSelection>,
    ) -> Result<Self, BindingError> {
        #[cfg(test)]
        RENDER_CONFIG_COMPILATIONS.with(|count| count.set(count.get() + 1));
        Ok(Self {
            plan: request::RenderOperationConfig::compile(
                options,
                runtime_policy,
                artifact,
                theme,
            )?,
            #[cfg(feature = "native-compact")]
            web_compact_defaults: false,
        })
    }

    pub(crate) fn materialize(
        self,
        services: &crate::BindingEngineServices,
        artifact: &crate::ValidatedArtifactContract,
    ) -> CachedRenderEngine {
        #[cfg(test)]
        RENDER_ENGINE_MATERIALIZATIONS.with(|count| count.set(count.get() + 1));
        let plan = self.plan.materialize(services, artifact);
        #[cfg(feature = "native-compact")]
        let plan = if self.web_compact_defaults {
            plan.with_web_compact_defaults()
        } else {
            plan
        };
        CachedRenderEngine { plan }
    }
}

#[cfg(feature = "png")]
pub fn render_png(source: &[u8], options_json: &[u8]) -> Result<Vec<u8>, BindingError> {
    execute_once_data("png", source, options_json)
}

#[cfg(feature = "jpeg")]
pub fn render_jpeg(source: &[u8], options_json: &[u8]) -> Result<Vec<u8>, BindingError> {
    execute_once_data("jpeg", source, options_json)
}

#[cfg(feature = "pdf")]
pub fn render_pdf(source: &[u8], options_json: &[u8]) -> Result<Vec<u8>, BindingError> {
    execute_once_data("pdf", source, options_json)
}

fn execute_once_data(
    operation_id: &str,
    source: &[u8],
    options_json: &[u8],
) -> Result<Vec<u8>, BindingError> {
    crate::execute_once_data(operation_id, source, None, options_json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BindingStatus;
    use serde_json::Value;

    fn render_session() -> merman_render::environment::RenderSession {
        merman_render::environment::RenderEnvironment::deterministic()
            .begin_session()
            .expect("render session")
    }

    fn task_by_id<'a>(model: &'a Value, id: &str) -> &'a Value {
        model["tasks"]
            .as_array()
            .expect("Gantt tasks should be an array")
            .iter()
            .find(|task| task["id"].as_str() == Some(id))
            .unwrap_or_else(|| panic!("missing Gantt task {id} in {model}"))
    }

    const OUTLINE_OPTIONS: &[u8] = br#"{"svg":{"outlines":true}}"#;
    const OUTLINE_SOURCE: &[u8] = b"flowchart TD\nA[Real outlined glyphs] --> B[Done]";

    #[cfg(not(feature = "outlined-svg"))]
    #[test]
    fn outlines_reports_missing_capability_in_svg_only_artifact() {
        let error = render_svg(OUTLINE_SOURCE, OUTLINE_OPTIONS).unwrap_err();
        assert_eq!(error.kind(), crate::BindingErrorKind::MissingCapability);
        assert_eq!(error.capability_id(), Some("outlined-svg"));
    }

    #[test]
    fn outlines_rejects_incompatible_pipeline_and_other_operations() {
        let error = render_svg(
            OUTLINE_SOURCE,
            br#"{"svg":{"outlines":true,"pipeline":"static"}}"#,
        )
        .unwrap_err();
        assert_eq!(error.status(), BindingStatus::InvalidArgument);
        assert!(error.message().contains("resvg-safe"));
        for id in [
            "png",
            "jpeg",
            "pdf",
            "ascii",
            "layout-json",
            "svg-plan-json",
        ] {
            let request = crate::BindingOperationRequest::new(id, OUTLINE_SOURCE)
                .with_options_json(OUTLINE_OPTIONS);
            let error = crate::execute_once(request).unwrap_err();
            assert_eq!(
                error.status(),
                BindingStatus::InvalidArgument,
                "{id}: {error:?}"
            );
            assert!(error.message().contains("only to the svg operation"));
        }
        let engine = crate::BindingEngine::new(OUTLINE_OPTIONS).unwrap();
        let error = engine.layout_json(OUTLINE_SOURCE).unwrap_err();
        assert_eq!(error.status(), BindingStatus::InvalidArgument);
    }

    #[cfg(feature = "outlined-svg")]
    const SVG_ARTIFACT_WITHOUT_OUTLINES: crate::ValidatedArtifactContract =
        crate::ArtifactContractSpec::new(
            crate::TargetKey::Native,
            crate::BindingTransportKey::Rust,
        )
        .with_operations(&[crate::OperationKey::Svg])
        .materialize();

    #[cfg(feature = "outlined-svg")]
    #[test]
    fn direct_svg_once_enforces_artifact_outline_capability() {
        let error = SVG_ARTIFACT_WITHOUT_OUTLINES
            .render_svg_once_data_with_services(
                OUTLINE_SOURCE,
                OUTLINE_OPTIONS,
                crate::BindingEngineServices::new(),
                None,
            )
            .unwrap_err();
        assert_eq!(error.capability_id(), Some("outlined-svg"));
    }

    #[cfg(all(
        feature = "outlined-svg",
        feature = "system-fonts",
        feature = "diagram-flowchart",
        not(target_family = "wasm")
    ))]
    #[test]
    fn outline_system_fonts_require_artifact_permission_and_admitted_input() {
        const EXPLICIT_ONLY: crate::ArtifactContractSpec = crate::ArtifactContractSpec::new(
            crate::TargetKey::Native,
            crate::BindingTransportKey::NativeC,
        )
        .with_operations(&[crate::OperationKey::Svg])
        .with_supplemental_capabilities(&[crate::CapabilityKey::OutlinedSvg]);
        let before = crate::services::OUTLINED_FONT_CATALOG_REQUESTS.with(std::cell::Cell::get);
        let error = EXPLICIT_ONLY
            .materialize()
            .render_svg_once_data_with_services(
                OUTLINE_SOURCE,
                OUTLINE_OPTIONS,
                crate::BindingEngineServices::new(),
                None,
            )
            .unwrap_err();
        assert!(error.message().contains("register font bytes"));
        let artifact = EXPLICIT_ONLY
            .with_outlined_svg_system_fonts(true)
            .materialize();
        for options in [
            br#"{"svg":{"outlines":true},"resources":{"limits":{"max_source_bytes":1}}}"#
                .as_slice(),
            br#"{"svg":{"outlines":true},"resources":{"limits":{"max_model_items":1}}}"#.as_slice(),
        ] {
            let error = artifact
                .render_svg_once_data_with_services(
                    OUTLINE_SOURCE,
                    options,
                    crate::BindingEngineServices::new(),
                    None,
                )
                .unwrap_err();
            assert_eq!(
                error.status(),
                BindingStatus::ResourceLimitExceeded,
                "{error:?}"
            );
        }
        assert_eq!(
            crate::services::OUTLINED_FONT_CATALOG_REQUESTS.with(std::cell::Cell::get),
            before
        );
    }

    #[cfg(all(feature = "outlined-svg", feature = "diagram-flowchart"))]
    #[test]
    fn outlined_svg_enforces_host_image_limits_in_one_shot_and_reusable_requests() {
        const PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        let source = format!("flowchart TD\nA@{{ img: \"{PNG}\", label: \"Figure\", h: 20 }}");
        let services = crate::BindingEngineServices::from_strict_native_font_bytes(
            vec![include_bytes!("../../merman-export/tests/fonts/Cousine-Regular.ttf").to_vec()],
            Default::default(),
            &merman::OperationControl::new(),
        )
        .unwrap();
        let artifact = crate::artifact_contract::DEFAULT_ARTIFACT_SNAPSHOT;
        let svg = artifact
            .render_svg_once_data_with_services(
                source.as_bytes(),
                OUTLINE_OPTIONS,
                services.clone(),
                None,
            )
            .unwrap();
        assert!(
            std::str::from_utf8(&svg)
                .unwrap()
                .contains("data:image/png")
        );
        let engine = artifact
            .create_engine_with_services(OUTLINE_OPTIONS, services.clone())
            .unwrap();
        let options = br#"{"resources":{"limits":{"max_embedded_image_bytes":1}}}"#;
        let request = crate::BindingOperationRequest::new("svg", source.as_bytes())
            .with_options_json(options);
        let reusable_error = engine.execute(request).unwrap_err();
        let one_shot_error = artifact.render_svg_once_data_with_services(
            source.as_bytes(), br#"{"svg":{"outlines":true},"resources":{"limits":{"max_embedded_image_bytes":1}}}"#,
            services, None,
        ).unwrap_err();
        for error in [reusable_error, one_shot_error] {
            assert_eq!(
                error.status(),
                BindingStatus::ResourceLimitExceeded,
                "{error:?}"
            );
            let details = error.resource_details().expect("structured image limit");
            assert_eq!(details.limit_id, "max_embedded_image_bytes");
            assert_eq!(details.max, 1);
        }
    }

    #[cfg(all(feature = "outlined-svg", feature = "diagram-flowchart"))]
    #[test]
    fn outlines_with_native_font_service_preserve_svg_metadata() {
        let font = include_bytes!("../../merman-export/tests/fonts/Cousine-Regular.ttf");
        let control = merman::OperationControl::new();
        let services = crate::BindingEngineServices::from_strict_native_font_bytes(
            vec![font.to_vec()],
            Default::default(),
            &control,
        )
        .unwrap();
        let engine = crate::BindingEngine::from_options_and_services(
            br#"{"theme":{"preset":"studio"}}"#,
            services.clone(),
        )
        .unwrap();
        let request = crate::BindingOperationRequest::new("svg", OUTLINE_SOURCE);
        let result = engine
            .execute(request.with_options_json(OUTLINE_OPTIONS))
            .unwrap();
        let svg = std::str::from_utf8(result.data()).unwrap();
        let xml = roxmltree::Document::parse(svg).unwrap();
        let root = xml.root_element();
        assert!(root.attribute("viewBox").unwrap().starts_with("0 0 "));
        assert!(root.descendants().any(|node| node.has_tag_name("path")));
        assert!(
            !root
                .descendants()
                .any(|node| node.has_tag_name("text") || node.has_tag_name("foreignObject"))
        );
        let metadata = result.metadata();
        assert!(metadata.svg_viewport().is_some());
        assert!(
            metadata
                .theme_outcome()
                .is_some_and(|theme| !theme.is_null())
        );
        let prepared = engine
            .prepare_source(OUTLINE_SOURCE, control.clone())
            .unwrap();
        assert_eq!(
            prepared
                .render_svg(OUTLINE_OPTIONS, control, &services)
                .unwrap(),
            result.data()
        );

        let engine = crate::BindingEngine::from_options_and_services(b"{}", services).unwrap();
        let request = crate::BindingOperationRequest::new("svg", OUTLINE_SOURCE);
        let painted = engine
            .execute(request.with_options_json(
                br##"{"svg":{"outlines":true,"root_background_color":"#123456"}}"##,
            ))
            .unwrap();
        let xml = roxmltree::Document::parse(std::str::from_utf8(painted.data()).unwrap()).unwrap();
        let root = xml.root_element();
        assert_eq!(
            root.children()
                .filter(|node| {
                    node.has_tag_name("rect")
                        && node.attribute("width") == root.attribute("width")
                        && node.attribute("height") == root.attribute("height")
                        && node.attribute("fill") == Some("#123456")
                })
                .count(),
            1
        );
    }

    #[test]
    fn render_svg_returns_svg_for_flowchart() {
        let svg =
            String::from_utf8(render_svg(b"flowchart TD\nA[Hello] --> B[World]", b"").unwrap())
                .unwrap();

        assert!(svg.contains("<svg"));
        assert!(svg.contains("Hello"));
        assert!(svg.contains("World"));
    }

    #[test]
    fn render_svg_flowchart_elk_follows_the_artifact_owner_feature() {
        let result = render_svg(b"flowchart-elk TD\nA[Hello] --> B[World]", b"");

        let (required, ready) = crate::svg_plan::expected_elk_request();
        if !ready {
            let error = result.expect_err("the selected layout requires an artifact capability");
            assert_eq!(error.capability_id(), Some(required));
            return;
        }
        let svg = String::from_utf8(result.unwrap()).expect("SVG is UTF-8");
        assert!(svg.contains("<svg"));
        assert!(svg.contains("Hello"));
        assert!(svg.contains("World"));
        assert!(!svg.contains("NaN"));
    }

    #[cfg(feature = "svg-slim")]
    #[test]
    fn render_svg_flowchart_elk_does_not_follow_ambient_dependency_features() {
        if cfg!(feature = "layout-elk") {
            return;
        }

        let result = render_svg(
            b"---\nconfig:\n  layout: elk\n---\nflowchart TD\nA[Hello] --> B[World]",
            b"",
        );
        let error = result.expect_err("Mermaid 13 requires the explicitly selected ELK backend");
        assert_eq!(error.capability_id(), Some("layout-elk"));
    }

    #[cfg(feature = "svg-slim")]
    #[test]
    fn render_svg_architecture_does_not_follow_ambient_cytoscape_features() {
        if cfg!(feature = "layout-cytoscape") {
            return;
        }

        let result = render_svg(
            b"architecture-beta\n  service api(server)[API]",
            br#"{"layout":{"prefer_shoal":false}}"#,
        );
        let err = result.expect_err("ambient Cytoscape must not widen the artifact contract");
        assert_eq!(err.status(), BindingStatus::UnsupportedOperation);
        assert_eq!(err.capability_id(), Some("layout-cytoscape"));
    }

    #[cfg(feature = "svg-slim")]
    #[test]
    fn binding_math_renderer_follows_the_artifact_owner_feature() {
        let source = b"flowchart TD\nA[\"$$x^2$$\"] --> B[Done]";
        let default = render_svg(source, b"");

        if cfg!(feature = "math") {
            assert!(
                default.is_ok(),
                "the owner-selected math capability must be usable by default"
            );
        } else {
            assert_missing_math(default.unwrap_err());
        }

        let disabled = render_svg(source, br#"{"environment":{"math_renderer":"none"}}"#);
        assert_missing_math(disabled.unwrap_err());
    }

    #[test]
    fn render_svg_accepts_options_json() {
        let options = br#"{
            "layout": {
                "container_width": 640,
                "container_height": 480,
                "screen_available_width": 1280
            },
            "environment": { "text_measurement": "deterministic" },
            "svg": { "diagram_id": "bindings core diagram", "pipeline": "readable" }
        }"#;
        let svg =
            String::from_utf8(render_svg(b"flowchart TD\nA[Hello]", options).unwrap()).unwrap();

        assert!(svg.contains("id=\"bindings-core-diagram\""));
        assert!(svg.contains("data-merman-foreignobject"));
    }

    #[cfg(feature = "layout-dagre")]
    #[test]
    fn render_svg_static_pipeline_preserves_the_body_and_elides_unused_palette_rules() {
        let source = b"---\nconfig:\n  layout: dagre\n---\nflowchart TD\nA[Start] --> B[Done]";
        let full = render_svg(source, br#"{"svg":{"diagram_id":"static-binding"}}"#).unwrap();
        let compact = render_svg(
            source,
            br#"{"svg":{"diagram_id":"static-binding","pipeline":"static"}}"#,
        )
        .unwrap();
        let full = std::str::from_utf8(&full).unwrap();
        let compact = std::str::from_utf8(&compact).unwrap();
        let (full_style, full_body) = full.split_once("</style>").unwrap();
        let (compact_style, compact_body) = compact.split_once("</style>").unwrap();
        assert_eq!(full_body, compact_body);
        assert!(full_style.contains("data-color-id=\"color-0\""));
        assert!(!compact_style.contains("data-color-id=\"color-0\""));
        assert!(compact_style.len() < full_style.len());
    }

    #[cfg(feature = "svg-slim")]
    fn assert_missing_math(error: BindingError) {
        assert_eq!(error.status(), BindingStatus::UnsupportedOperation);
        assert_eq!(error.kind(), crate::BindingErrorKind::MissingCapability);
        assert_eq!(error.capability_id(), Some("math"));
    }

    #[test]
    fn render_svg_resvg_safe_pipeline_selects_export_contract() {
        let source = b"flowchart TD
A[Start] --> B{Is it working?}
B -->|Yes| C[Ship it]
B -->|No| D[Debug]";
        let parity_svg = String::from_utf8(render_svg(source, b"").unwrap()).unwrap();
        let export_svg =
            String::from_utf8(render_svg(source, br#"{"svg":{"pipeline":"resvg-safe"}}"#).unwrap())
                .unwrap();

        assert!(
            parity_svg.contains("<foreignObject"),
            "default binding SVG should preserve Mermaid HTML label DOM: {parity_svg}"
        );
        assert!(
            !export_svg.contains("<foreignObject"),
            "resvg-safe binding SVG should not rely on foreignObject: {export_svg}"
        );
        assert!(
            export_svg.contains(r#"data-merman-foreignobject="fallback""#),
            "resvg-safe binding SVG should keep generated text fallbacks: {export_svg}"
        );
        for label in ["Start", "Is it working?", "Yes", "Ship it", "No", "Debug"] {
            assert!(
                export_svg.contains(label),
                "resvg-safe binding SVG should keep visible label {label:?}: {export_svg}"
            );
        }
    }

    #[test]
    fn render_svg_accepts_external_site_config() {
        let options = br##"{
            "site_config": {
                "theme": "base",
                "themeVariables": {
                    "mainBkg": "#111827",
                    "nodeTextColor": "#f8fafc",
                    "nodeBorder": "#38bdf8"
                }
            },
            "svg": { "diagram_id": "bindings theme config" }
        }"##;
        let svg = String::from_utf8(render_svg(b"flowchart TD\nA[Plain source]", options).unwrap())
            .unwrap();

        assert!(svg.contains("#111827"), "{svg}");
        assert!(svg.contains("#f8fafc"), "{svg}");
        assert!(svg.contains("#38bdf8"), "{svg}");
    }

    #[test]
    fn general_bindings_reject_raw_theme_css() {
        let error = render_svg(
            b"flowchart TD\nA[Plain source]",
            br#"{"site_config":{"themeCSS":".node rect { fill: red; }"}}"#,
        )
        .unwrap_err();

        assert_eq!(error.status(), BindingStatus::OptionsJsonError);
        assert!(error.message().contains("site_config.themeCSS"));
        assert!(error.message().contains("typed `theme` schema"));
    }

    #[test]
    fn general_bindings_reject_unsafe_theme_variable_css() {
        let error = render_svg(
            b"flowchart TD\nA[Plain source]",
            br##"{
                "site_config": {
                    "themeVariables": {
                        "mainBkg": "#fff;}</style><script>alert(1)</script>"
                    }
                }
            }"##,
        )
        .unwrap_err();

        assert_eq!(error.status(), BindingStatus::OptionsJsonError);
        assert!(error.message().contains("themeVariables"), "{error:?}");
    }

    #[test]
    fn one_shot_binding_rejects_site_config_secure_override() {
        let error = render_svg(
            br##"%%{init: {"themeCSS": ".node rect { fill: red; }"}}%%
flowchart TD
A[Plain source]"##,
            br#"{"site_config":{"secure":[]}}"#,
        )
        .unwrap_err();

        assert_eq!(error.status(), BindingStatus::OptionsJsonError);
        assert!(error.message().contains("site_config.secure"), "{error:?}");
        assert!(error.message().contains("trusted Rust or native CLI host"));
    }

    #[test]
    fn reusable_binding_constructor_rejects_site_config_secure_override() {
        let error = match crate::BindingEngine::new(br#"{"site_config":{"secure":[]}}"#) {
            Ok(_) => panic!("general bindings must not let callers replace secure keys"),
            Err(error) => error,
        };

        assert_eq!(error.status(), BindingStatus::OptionsJsonError);
        assert!(error.message().contains("site_config.secure"), "{error:?}");
        assert!(error.message().contains("trusted Rust or native CLI host"));
    }

    #[test]
    fn reusable_request_overlay_rejects_site_config_secure_override() {
        let engine = crate::BindingEngine::new(b"").unwrap();
        let error = engine
            .execute(
                crate::BindingOperationRequest::new(
                    "svg",
                    b"---\nconfig:\n  themeCSS: '.node rect { fill: red; }'\n---\nflowchart TD\nA",
                )
                .with_options_json(br#"{"site_config":{"secure":[]}}"#),
            )
            .unwrap_err();

        assert_eq!(error.status(), BindingStatus::OptionsJsonError);
        assert!(error.message().contains("site_config.secure"), "{error:?}");
        assert!(error.message().contains("trusted Rust or native CLI host"));
    }

    #[test]
    fn invalid_theme_preset_returns_invalid_argument() {
        let err = render_svg(
            b"flowchart TD\nA[Host]",
            br##"{ "theme": { "preset": "solarized-maybe" } }"##,
        )
        .unwrap_err();

        assert_eq!(err.status(), BindingStatus::InvalidArgument);
        assert!(err.message().contains("theme.preset"));
    }

    #[test]
    fn removed_presentation_inputs_point_to_the_typed_theme_owner() {
        for (options, removed) in [
            (
                br##"{ "host_theme": { "preset": "one-dark" } }"##.as_slice(),
                "host_theme",
            ),
            (
                br##"{ "presentation": { "profile": "merman-modern" } }"##.as_slice(),
                "presentation",
            ),
        ] {
            let error = render_svg(b"flowchart TD\nA[Host]", options).unwrap_err();
            assert_eq!(error.status(), BindingStatus::OptionsJsonError);
            assert!(error.message().contains(removed));
            assert!(error.message().contains("top-level `theme`"));
        }
    }

    #[test]
    fn one_shot_binding_rejects_css_override_policy() {
        let error = render_svg(
            b"flowchart TD\nA[Plain source]",
            br#"{"svg":{"css_override_policy":"preserve"}}"#,
        )
        .unwrap_err();

        assert_eq!(error.status(), BindingStatus::OptionsJsonError);
        assert!(
            error.message().contains("svg.css_override_policy"),
            "{error:?}"
        );
        assert!(error.message().contains("trusted Rust or native CLI host"));
    }

    #[test]
    fn non_object_site_config_returns_invalid_argument() {
        let err =
            render_svg(b"flowchart TD\nA[Hello]", br#"{ "site_config": "dark" }"#).unwrap_err();

        assert_eq!(err.status(), BindingStatus::InvalidArgument);
        assert!(err.message().contains("site_config"));
    }

    #[test]
    fn one_shot_binding_rejects_snake_case_scoped_css() {
        let error = render_svg(
            b"flowchart TD\nA[Plain source]",
            br##"{
                "svg": {
                    "diagram_id": "bindings host css",
                    "scoped_css": ".node rect { fill: #abcdef; }"
                }
            }"##,
        )
        .unwrap_err();

        assert_eq!(error.status(), BindingStatus::OptionsJsonError);
        assert!(error.message().contains("svg.scoped_css"), "{error:?}");
        assert!(error.message().contains("trusted Rust or native CLI host"));
    }

    #[test]
    fn reusable_binding_constructor_rejects_camel_case_scoped_css() {
        let error = match crate::BindingEngine::new(
            br##"{
                "svg": {
                    "pipeline": "parity",
                    "scopedCss": ".node { fill: #00ff00; }"
                }
            }"##,
        ) {
            Ok(_) => panic!("general bindings must reject raw scoped CSS at construction"),
            Err(error) => error,
        };

        assert_eq!(error.status(), BindingStatus::OptionsJsonError);
        assert!(error.message().contains("svg.scopedCss"), "{error:?}");
        assert!(error.message().contains("trusted Rust or native CLI host"));
    }

    #[test]
    fn reusable_request_overlay_cannot_inject_scoped_css() {
        let engine = crate::BindingEngine::new(b"").unwrap();
        let error = engine
            .execute(
                crate::BindingOperationRequest::new("svg", b"flowchart TD\nA[Plain source]")
                    .with_options_json(
                        br##"{
                            "svg": {
                                "pipeline": "resvg-safe",
                                "scoped_css": "@keyframes dash { to { stroke-dashoffset: 10; } }"
                            }
                        }"##,
                    ),
            )
            .unwrap_err();

        assert_eq!(error.status(), BindingStatus::OptionsJsonError);
        assert!(error.message().contains("svg.scoped_css"), "{error:?}");
        assert!(error.message().contains("trusted Rust or native CLI host"));
    }

    #[test]
    fn svg_options_can_set_root_background_color() {
        let options = parse_options(
            br##"{
                "svg": {
                    "root_background_color": "#111827"
                }
            }"##,
        )
        .unwrap();
        let pipeline = request::pipeline_for_options(&options).unwrap();
        let out = pipeline
            .process_to_string(
                r#"<svg id="host" style="max-width: 400px; background-color: white;"><g/></svg>"#,
                &render_session(),
            )
            .unwrap();

        assert_eq!(
            out,
            r#"<svg id="host" style="max-width: 400px; background-color: #111827;"><g/></svg>"#
        );
    }

    #[test]
    fn invalid_root_background_color_returns_invalid_argument() {
        let err = render_svg(
            b"flowchart TD\nA[Hello]",
            br##"{ "svg": { "root_background_color": "white; color: red" } }"##,
        )
        .unwrap_err();

        assert_eq!(err.status(), BindingStatus::InvalidArgument);
        assert!(err.message().contains("svg.root_background_color"));
    }

    #[test]
    fn reusable_request_overlay_rejects_camel_case_css_override_policy() {
        let engine = crate::BindingEngine::new(b"").unwrap();
        let error = engine
            .execute(
                crate::BindingOperationRequest::new("svg", b"flowchart TD\nA[Hello]")
                    .with_options_json(br#"{"svg":{"cssOverridePolicy":"preserve"}}"#),
            )
            .unwrap_err();

        assert_eq!(error.status(), BindingStatus::OptionsJsonError);
        assert!(
            error.message().contains("svg.cssOverridePolicy"),
            "{error:?}"
        );
        assert!(error.message().contains("trusted Rust or native CLI host"));
    }

    #[test]
    fn render_pipeline_decodes_opt_in_native_math_fallback() {
        let svg = r#"<svg><foreignObject width="150" height="20"><div xmlns="http://www.w3.org/1999/xhtml" data-merman-math-native="unavailable">Browser math</div></foreignObject></svg>"#;
        for (policy, expected_residual) in
            [("strict", false), ("source-text", true), ("drop", true)]
        {
            let options = parse_options(
                format!(
                    r#"{{"svg":{{"pipeline":"resvg-safe","native_math_fallback":"{policy}"}}}}"#
                )
                .as_bytes(),
            )
            .unwrap();
            let result = request::pipeline_for_options(&options)
                .unwrap()
                .process_resvg_compatible(svg, &render_session());
            if expected_residual {
                assert!(
                    result
                        .unwrap()
                        .finalization_report()
                        .native_math_fallback_residual()
                );
            } else {
                assert!(result.is_err());
            }
        }
        assert!(parse_options(br#"{"svg":{"native_math_fallback":"unknown"}}"#).is_err());
    }

    #[cfg(all(feature = "math", feature = "diagram-sequence"))]
    #[test]
    fn native_math_fallback_observation_round_trips_for_render_outputs() {
        use crate::{BindingEngine, BindingOperationMetadata, BindingOperationRequest};

        let engine = BindingEngine::new(b"").unwrap();
        let mixed = b"sequenceDiagram\nparticipant A\nparticipant B\nA->>B: valid $$x$$<br>literal $$\nB->>A: $$y^2$$\n";
        let native = b"sequenceDiagram\nparticipant A\nparticipant B\nA->>B: $$y^2$$\n";
        let operations = [
            "svg",
            #[cfg(feature = "png")]
            "png",
            #[cfg(feature = "jpeg")]
            "jpeg",
            #[cfg(feature = "pdf")]
            "pdf",
        ];
        for operation in operations {
            for policy in ["source-text", "drop"] {
                let options = format!(
                    r#"{{"svg":{{"pipeline":"resvg-safe","native_math_fallback":"{policy}"}}}}"#
                );
                let result = engine
                    .execute(
                        BindingOperationRequest::new(operation, mixed)
                            .with_options_json(options.as_bytes()),
                    )
                    .unwrap();
                let observation = result.metadata().native_math_fallback().unwrap();
                assert_eq!(observation.policy(), policy);
                assert_eq!(observation.fallback_count(), 1);
                let round_trip =
                    BindingOperationMetadata::from_json_bytes(result.metadata_json()).unwrap();
                assert_eq!(round_trip.native_math_fallback(), Some(observation));
                assert_eq!(round_trip.json_bytes(), result.metadata_json());
                if operation == "svg" {
                    let svg = result.data_text().unwrap();
                    assert!(svg.contains("merman-prepared-math-native") && svg.contains("valid"));
                    let mut reader = quick_xml::Reader::from_str(svg);
                    let mut text = String::new();
                    loop {
                        match reader.read_event().unwrap() {
                            quick_xml::events::Event::Text(node) => {
                                text.push_str(&node.xml10_content());
                            }
                            quick_xml::events::Event::Eof => break,
                            _ => {}
                        }
                    }
                    assert_eq!(text.contains("$$x$$"), policy == "source-text", "{text}");
                }
            }
        }

        let no_fallback = engine
            .execute(
                BindingOperationRequest::new("svg", native).with_options_json(
                    br#"{"svg":{"pipeline":"resvg-safe","native_math_fallback":"drop"}}"#,
                ),
            )
            .unwrap();
        let mut json: serde_json::Value =
            serde_json::from_slice(no_fallback.metadata_json()).unwrap();
        assert!(no_fallback.metadata().native_math_fallback().is_none());
        assert!(json.get("native_math_fallback").is_none());
        for invalid in [
            serde_json::json!(false),
            serde_json::json!({"policy":"strict", "fallback_count":1}),
            serde_json::json!({"policy":"drop", "fallback_count":0}),
            serde_json::json!({"policy":"drop", "fallback_count":-1}),
            serde_json::json!({"policy":"drop", "fallback_count":1.5}),
        ] {
            json["native_math_fallback"] = invalid;
            assert!(
                BindingOperationMetadata::from_json_bytes(&serde_json::to_vec(&json).unwrap())
                    .is_err()
            );
        }
    }

    #[test]
    fn readable_duplicate_cleanup_preserves_independent_equal_text_labels() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg">
<text class="task">Make tea</text>
<g transform="translate(0,0)">
  <foreignObject width="80" height="24"><div xmlns="http://www.w3.org/1999/xhtml"><p>Make tea</p></div></foreignObject>
</g>
<g transform="translate(0,40)">
  <foreignObject width="80" height="24"><div xmlns="http://www.w3.org/1999/xhtml"><p>Only fallback</p></div></foreignObject>
</g>
</svg>"##;

        let cleanup_options = parse_options(
            br#"{"svg":{"pipeline":"readable","drop_native_duplicate_fallbacks":true}}"#,
        )
        .unwrap();
        let cleanup_pipeline = request::pipeline_for_options(&cleanup_options).unwrap();
        let cleanup_out = cleanup_pipeline
            .process_to_string(svg, &render_session())
            .unwrap();

        assert_eq!(
            cleanup_out
                .matches(r#"data-merman-foreignobject="fallback""#)
                .count(),
            2,
            "{cleanup_out}"
        );
        assert!(cleanup_out.contains("Only fallback"));
        assert!(cleanup_out.contains(r#"<text class="task">Make tea</text>"#));
        assert!(cleanup_out.contains("<foreignObject"));
    }

    #[test]
    fn resvg_safe_duplicate_cleanup_preserves_independent_label_owners() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg">
<text class="task">Make tea</text>
<g transform="translate(0,0)">
  <foreignObject width="80" height="24"><div xmlns="http://www.w3.org/1999/xhtml"><p>Make tea</p></div></foreignObject>
</g>
<g transform="translate(0,40)">
  <foreignObject width="80" height="24"><div xmlns="http://www.w3.org/1999/xhtml"><p>Only fallback</p></div></foreignObject>
</g>
</svg>"##;

        let default_options = parse_options(br#"{"svg":{"pipeline":"resvg-safe"}}"#).unwrap();
        let default_pipeline = request::pipeline_for_options(&default_options).unwrap();
        let default_out = default_pipeline
            .process_to_string(svg, &render_session())
            .unwrap();
        assert_eq!(
            default_out
                .matches(r#"data-merman-foreignobject="fallback""#)
                .count(),
            2,
            "{default_out}"
        );

        let cleanup_options = parse_options(
            br#"{"svg":{"pipeline":"resvg-safe","drop_native_duplicate_fallbacks":true}}"#,
        )
        .unwrap();
        let cleanup_pipeline = request::pipeline_for_options(&cleanup_options).unwrap();
        let cleanup_out = cleanup_pipeline
            .process_to_string(svg, &render_session())
            .unwrap();

        assert_eq!(
            cleanup_out
                .matches(r#"data-merman-foreignobject="fallback""#)
                .count(),
            2,
            "{cleanup_out}"
        );
        let document = roxmltree::Document::parse(&cleanup_out).expect("valid SVG");
        let fallback_group = document
            .descendants()
            .filter(|node| node.attribute("data-merman-foreignobject") == Some("fallback"))
            .nth(1)
            .expect("the second independent fallback must remain");
        let definition_id = fallback_group
            .children()
            .find(|node| node.has_tag_name("use"))
            .and_then(|node| node.attribute("href"))
            .and_then(|href| href.strip_prefix('#'))
            .expect("fallback must reference its label definition");
        let definition = document
            .descendants()
            .find(|node| node.attribute("id") == Some(definition_id))
            .expect("fallback definition must exist");
        let rows: Vec<_> = definition
            .descendants()
            .filter(|node| node.has_tag_name("text"))
            .map(|node| {
                node.descendants()
                    .filter(|node| node.is_text())
                    .filter_map(|node| node.text())
                    .collect::<String>()
            })
            .collect();
        assert_eq!(rows, ["Only", "fallback"], "{cleanup_out}");
        let fallback_label = rows
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(fallback_label, "Only fallback", "{cleanup_out}");
        assert!(cleanup_out.contains(r#"<text class="task">Make tea</text>"#));
        assert!(!cleanup_out.contains("<foreignObject"));
    }

    #[test]
    fn parse_json_returns_semantic_model() {
        let json: Value = serde_json::from_slice(
            &crate::parse_json(b"flowchart TD\nA[Hello] --> B[World]", b"").unwrap(),
        )
        .unwrap();

        assert_eq!(
            json.get("type").and_then(Value::as_str),
            Some("flowchart-v2")
        );
        assert!(json.get("nodes").and_then(Value::as_array).is_some());
        assert!(json.get("edges").and_then(Value::as_array).is_some());
    }

    #[test]
    fn parse_json_accepts_fixed_time_options() {
        let source = br#"gantt
dateFormat MM-DD
section Demo
Missing year: id1,03-01,1d
Missing ref: id2,after missing,1d
"#;
        let options = br#"{
            "fixed_today": "2026-02-15",
            "fixed_local_offset_minutes": 0
        }"#;
        let json: Value =
            serde_json::from_slice(&crate::parse_json(source, options).unwrap()).unwrap();

        assert_eq!(
            task_by_id(&json, "id1")["startTime"].as_i64(),
            Some(1_772_323_200_000)
        );
        assert_eq!(
            task_by_id(&json, "id2")["startTime"].as_i64(),
            Some(1_771_113_600_000)
        );
    }

    #[test]
    fn render_svg_accepts_fixed_time_options() {
        let source = br#"gantt
dateFormat YYYY-MM-DD
section Demo
Anchor: id1,2026-01-01,1d
Missing ref: id2,after missing,1d
"#;
        let first = render_svg(
            source,
            br#"{
                "fixed_today": "2026-02-15",
                "fixed_local_offset_minutes": 0,
                "svg": { "diagram_id": "bindings-fixed-gantt" }
            }"#,
        )
        .unwrap();
        let second = render_svg(
            source,
            br#"{
                "fixed_today": "2026-03-15",
                "fixed_local_offset_minutes": 0,
                "svg": { "diagram_id": "bindings-fixed-gantt" }
            }"#,
        )
        .unwrap();

        assert_ne!(
            first, second,
            "Gantt SVG output should reflect binding fixed-time options"
        );
    }

    #[test]
    fn gantt_today_marker_uses_the_host_instant_and_respects_source_options() {
        let source = "gantt\ndateFormat x\nTask: task,0,1000ms\n";
        let options = br#"{"fixed_unix_millis":375,"fixed_local_offset_minutes":0}"#;
        let svg = render_svg(source.as_bytes(), options).expect("host clock is accepted");
        let document = roxmltree::Document::parse(std::str::from_utf8(&svg).unwrap()).unwrap();
        let marker = document
            .descendants()
            .find(|node| node.has_tag_name("line") && node.attribute("class") == Some("today"))
            .expect("today marker is rendered");
        // The 0..1000ms domain maps onto the default 75..725px task area.
        assert_eq!(marker.attribute("x1"), Some("319"));
        assert_eq!(marker.attribute("x1"), marker.attribute("x2"));

        let disabled = source.replace("dateFormat x", "dateFormat x\ntodayMarker off");
        let svg = render_svg(disabled.as_bytes(), options).expect("disabled marker renders");
        let document = roxmltree::Document::parse(std::str::from_utf8(&svg).unwrap()).unwrap();
        assert!(
            !document.descendants().any(|node| {
                node.has_tag_name("line") && node.attribute("class") == Some("today")
            })
        );

        let styled = source.replace(
            "dateFormat x",
            "dateFormat x\ntodayMarker stroke:#123456,stroke-width:4px",
        );
        let svg = render_svg(styled.as_bytes(), options).expect("styled marker renders");
        let document = roxmltree::Document::parse(std::str::from_utf8(&svg).unwrap()).unwrap();
        let marker = document
            .descendants()
            .find(|node| node.has_tag_name("line") && node.attribute("class") == Some("today"))
            .unwrap();
        assert_eq!(marker.attribute("x1"), Some("319"));
        assert_eq!(
            marker.attribute("style"),
            Some("stroke:#123456;stroke-width:4px")
        );
    }

    #[test]
    fn fixed_unix_millis_request_requires_clearing_an_inherited_fixed_today() {
        let engine = crate::BindingEngine::new(br#"{"fixed_today":"2026-11-14"}"#).unwrap();
        let source = b"gantt\ndateFormat x\nTask: task,0,1000ms\n";
        let error = engine
            .execute(
                crate::BindingOperationRequest::new("svg", source)
                    .with_options_json(br#"{"analysis":{"fixed_unix_millis":375}}"#),
            )
            .unwrap_err();
        assert_eq!(error.status(), BindingStatus::InvalidArgument);
        assert!(error.message().contains("fixed_today"));
        assert!(error.message().contains("fixed_unix_millis"));

        let output = engine
            .execute(
                crate::BindingOperationRequest::new("svg", source).with_options_json(
                    br#"{"analysis":{"fixed_today":null,"fixed_unix_millis":375}}"#,
                ),
            )
            .expect("request can explicitly replace its clock selector");
        let svg = std::str::from_utf8(output.data()).unwrap();
        assert!(svg.contains(r#"<line x1="319" x2="319""#));
        let unchanged = engine
            .execute(crate::BindingOperationRequest::new("svg", source))
            .expect("constructor clock is retained by later operations");
        assert_ne!(output.data(), unchanged.data());
    }

    #[test]
    fn fixed_unix_millis_accepts_integral_json_number_notations() {
        let source = b"gantt\ndateFormat x\nTask: task,0,1000ms\n";
        for notation in ["375", "375.0", "375e0"] {
            for wrapper in [None, Some("analysis"), Some("merman")] {
                let clock = format!(r#"{{"fixed_unix_millis":{notation}}}"#);
                let options = match wrapper {
                    Some(wrapper) => format!(r#"{{"{wrapper}":{clock}}}"#),
                    None => clock,
                };
                let svg = render_svg(source, options.as_bytes()).expect("integral JSON instant");
                assert!(
                    std::str::from_utf8(&svg)
                        .unwrap()
                        .contains(r#"<line x1="319" x2="319""#)
                );
            }
        }
        let error = render_svg(source, br#"{"fixed_unix_millis":375.5}"#).unwrap_err();
        assert!(error.message().contains("fixed_unix_millis"));
    }

    #[test]
    fn invalid_fixed_time_options_return_invalid_argument() {
        for (options, expected) in [
            (
                br#"{ "fixed_today": "2026/02/15" }"#.as_slice(),
                "fixed_today",
            ),
            (
                br#"{ "fixed_local_offset_minutes": 1440 }"#.as_slice(),
                "fixed_local_offset_minutes",
            ),
            (
                br#"{"fixed_unix_millis":8640000000000001}"#.as_slice(),
                "fixed_unix_millis",
            ),
            (
                br#"{"fixed_unix_millis":-8640000000000001}"#.as_slice(),
                "fixed_unix_millis",
            ),
            (
                br#"{"fixed_today":"2026-11-14","fixed_unix_millis":375}"#.as_slice(),
                "fixed_unix_millis",
            ),
        ] {
            let err = crate::parse_json(b"flowchart TD\nA[Hello]", options).unwrap_err();

            assert_eq!(err.status(), BindingStatus::InvalidArgument);
            assert!(err.message().contains(expected), "{err:?}");
        }
    }

    #[test]
    fn layout_json_returns_layouted_diagram() {
        let json: Value = serde_json::from_slice(
            &layout_json(b"flowchart TD\nA[Hello] --> B[World]", b"").unwrap(),
        )
        .unwrap();

        assert!(json.get("meta").is_some());
        assert!(json.get("layout").is_some());
    }

    #[test]
    fn layout_json_enforces_its_exact_encoded_byte_limit() {
        let source = b"flowchart TD\nA@{shape: cloud, label: Cloud}\nA --> B";
        let expected = layout_json(source, b"").unwrap();
        let options = |limit| {
            serde_json::to_vec(&serde_json::json!({
                "resources": {"limits": {"max_layout_json_bytes": limit}}
            }))
            .unwrap()
        };
        assert_eq!(
            layout_json(source, &options(expected.len())).unwrap(),
            expected
        );
        let error = layout_json(source, &options(expected.len() - 1)).unwrap_err();
        assert_eq!(error.status(), BindingStatus::ResourceLimitExceeded);
        let details = error.resource_details().unwrap();
        assert_eq!(details.limit_id, "max_layout_json_bytes");
        assert_eq!(details.phase, "geometry_output");
        assert_eq!(details.actual as usize, expected.len());
        assert_eq!(details.max as usize, expected.len() - 1);
        let json: Value = serde_json::from_slice(&expected).unwrap();
        assert_eq!(
            json["layout"]["FlowchartV2"]["shapeGeometries"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }

    #[cfg(all(feature = "draw-list", feature = "layout-dagre"))]
    #[test]
    fn draw_list_json_matches_prepared_source_for_supported_families() {
        const CONFIG_BODY: &str = "  look: classic\n  theme: default\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: linear\n  class:\n    htmlLabels: false\n  state:\n    htmlLabels: false\n---\n";
        let engine = crate::BindingEngine::new(b"").unwrap();
        let services = crate::BindingEngineServices::new();
        for (family, layout_line, diagram) in [
            (
                "flowchart",
                "  layout: dagre\n",
                "flowchart LR\nAlpha --> Beta",
            ),
            #[cfg(feature = "diagram-sequence")]
            ("sequence", "", "sequenceDiagram\nAlpha->>Beta: Ready"),
            #[cfg(feature = "diagram-class")]
            (
                "class",
                "  layout: dagre\n",
                "classDiagram\nAlpha --> Beta : uses",
            ),
            #[cfg(feature = "diagram-state")]
            (
                "state",
                "  layout: dagre\n",
                "stateDiagram-v2\nAlpha --> Beta : next",
            ),
            #[cfg(feature = "diagram-er")]
            (
                "er",
                "  layout: dagre\n",
                "erDiagram\nAlpha ||--o{ Beta : owns",
            ),
        ] {
            let source = format!("---\nconfig:\n{layout_line}{CONFIG_BODY}{diagram}");
            let source = source.as_bytes();
            let prepared = engine
                .prepare_source(source, crate::OperationControl::new())
                .unwrap();
            let default_output = engine
                .draw_list_json(source)
                .unwrap_or_else(|error| panic!("{family}: {error:?}"));
            assert_eq!(draw_list_json(source, b"").unwrap(), default_output);
            for (options, expanded) in [
                (
                    br#"{"draw_list":{"expand_markers":false}}"#.as_slice(),
                    false,
                ),
                (br#"{"draw_list":{"expand_markers":true}}"#.as_slice(), true),
            ] {
                let once = draw_list_json(source, options)
                    .unwrap_or_else(|error| panic!("{family}: {error:?}"));
                let reused = engine
                    .execute_data(
                        crate::BindingOperationRequest::new("draw-list-json", source)
                            .with_options_json(options),
                    )
                    .unwrap();
                let from_prepared = prepared
                    .draw_list_json(options, crate::OperationControl::new(), &services)
                    .unwrap();
                assert_eq!(reused, once, "{family}");
                assert_eq!(from_prepared, once, "{family}");
                let binary = draw_list_binary(source, options).unwrap();
                assert_eq!(
                    prepared
                        .draw_list_binary(options, crate::OperationControl::new(), &services)
                        .unwrap(),
                    binary,
                    "{family}"
                );
                assert_eq!(
                    serde_json::to_vec(&merman::DrawList::from_binary(&binary).unwrap()).unwrap(),
                    once,
                    "{family}"
                );
                if !expanded {
                    assert_eq!(engine.draw_list_binary(source).unwrap(), binary);
                }
                let data: Value = serde_json::from_slice(&once).unwrap();
                assert_eq!(data["schemaVersion"], 1);
                assert_eq!(data["family"], family);
                assert!(!data["groups"].as_array().unwrap().is_empty());
                assert_eq!(
                    data["markers"].as_array().unwrap().is_empty(),
                    expanded,
                    "{family}"
                );
                if !expanded {
                    assert_eq!(once, default_output);
                }
            }
        }
    }

    #[cfg(all(
        feature = "draw-list",
        any(
            feature = "diagram-kanban",
            feature = "diagram-packet",
            feature = "diagram-quadrant-chart",
            feature = "diagram-xychart"
        )
    ))]
    #[test]
    fn draw_list_json_v1_preserves_extended_family_geometry_and_owners() {
        let engine = crate::BindingEngine::new(b"").unwrap();
        let services = crate::BindingEngineServices::new();
        for (family, source, owner, primitive, label, href) in [
            #[cfg(feature = "diagram-kanban")]
            (
                "kanban",
                "---\nconfig:\n  kanban:\n    ticketBaseUrl: https://example.com/#TICKET#\n---\nkanban\n  next[Next]\n    card[Ship]@{ ticket: OPS-12 }",
                "card",
                "rect",
                "Ship",
                Some("https://example.com/OPS-12"),
            ),
            #[cfg(feature = "diagram-packet")]
            (
                "packet",
                "packet-beta\n0-7: \"Payload\"",
                "row-0-field-0",
                "rect",
                "Payload",
                None,
            ),
            #[cfg(feature = "diagram-quadrant-chart")]
            (
                "quadrantChart",
                "quadrantChart\nSearch: [0.2, 0.7]",
                "point-0",
                "circle",
                "Search",
                None,
            ),
            #[cfg(feature = "diagram-xychart")]
            (
                "xychart",
                "xychart\nx-axis [Q1, Q2]\ny-axis 0 --> 10\nbar [4, 8]",
                "plot-bar-plot-0-0",
                "rect",
                "Q1",
                None,
            ),
        ] {
            let source = source.as_bytes();
            let output =
                draw_list_json(source, b"").unwrap_or_else(|error| panic!("{family}: {error:?}"));
            let prepared = engine
                .prepare_source(source, crate::OperationControl::new())
                .unwrap();
            assert_eq!(
                output,
                prepared
                    .draw_list_json(b"", crate::OperationControl::new(), &services)
                    .unwrap()
            );

            let json: Value = serde_json::from_slice(&output).unwrap();
            assert_eq!(json["family"], family);
            assert_eq!(json["schemaVersion"], 1);
            let bounds = &json["viewport"]["viewBox"];
            for axis in ["x", "y"] {
                assert!(bounds[axis].as_f64().unwrap().is_finite(), "{family}");
            }
            for size in ["width", "height"] {
                let size = bounds[size].as_f64().unwrap();
                assert!(size.is_finite() && size > 0.0, "{family}");
            }
            let groups = json["groups"].as_array().unwrap();
            let group = groups
                .iter()
                .find(|group| group["id"] == owner)
                .expect(owner);
            assert_eq!(group["role"], "node");
            assert_eq!(group["items"][0]["kind"], primitive);
            assert_eq!(group["interaction"]["href"].as_str(), href);
            assert!(
                groups
                    .iter()
                    .flat_map(|group| group["items"].as_array().unwrap())
                    .any(|item| {
                        item["kind"] == "text"
                            && item["text"] == label
                            && item["reservedBounds"]["width"]
                                .as_f64()
                                .is_some_and(|width| width > 0.0)
                    }),
                "{family}: {label}"
            );
        }
    }

    #[cfg(feature = "draw-list")]
    #[test]
    fn draw_list_binary_preserves_missing_diagram_diagnostics() {
        let engine = crate::BindingEngine::new(b"").unwrap();
        for source in [b"bad".as_slice(), b"%% only comment"] {
            for (options, status) in [
                (b"".as_slice(), BindingStatus::ParseError),
                (
                    br#"{"parse":{"suppress_errors":true}}"#,
                    BindingStatus::NoDiagram,
                ),
            ] {
                let expected = draw_list_json(source, options).unwrap_err();
                assert_eq!(expected.status(), status);
                if status == BindingStatus::ParseError {
                    assert_eq!(
                        expected.diagnostic_details().unwrap().code,
                        "merman.parse.no_diagram_detected"
                    );
                }
                for result in [
                    draw_list_binary(source, options),
                    engine.draw_list_binary_with_options(
                        source,
                        options,
                        crate::OperationControl::new(),
                    ),
                    engine.execute_session_draw_list_binary(
                        source,
                        options,
                        crate::OperationControl::new(),
                    ),
                ] {
                    assert_eq!(result.unwrap_err(), expected);
                }
            }
        }
    }

    #[cfg(all(feature = "draw-list", feature = "layout-dagre"))]
    #[test]
    fn draw_list_binary_overlays_preserve_constructor_options_and_resource_ceiling() {
        let source = include_bytes!("../../../fixtures/bindings/draw-list-flowchart.mmd");
        let markers = br#"{"draw_list":{"expand_markers":true}}"#;
        let run = |engine: &crate::BindingEngine, options: &[u8]| {
            engine.draw_list_binary_with_options(source, options, crate::OperationControl::new())
        };
        let restricted =
            crate::BindingEngine::new(br#"{"resources":{"limits":{"max_layout_json_bytes":1}}}"#)
                .unwrap();
        let error = run(&restricted, markers).unwrap_err();
        assert_eq!(error.status(), BindingStatus::ResourceLimitExceeded);
        assert_eq!(error.resource_details().unwrap().max, 1);

        let relaxed = br#"{"resources":{"limits":{"max_layout_json_bytes":65536}}}"#;
        let error = run(&restricted, relaxed).unwrap_err();
        assert_eq!(error.status(), BindingStatus::OptionsJsonError);
        assert!(error.message().contains("max_layout_json_bytes"));

        let engine = crate::BindingEngine::new(
            br##"{"background":"#123456","resources":{"limits":{"max_layout_json_bytes":65536}}}"##,
        )
        .unwrap();
        let before = engine.draw_list_binary(source).unwrap();
        let expanded = run(&engine, markers).unwrap();
        assert_ne!(before, expanded);
        assert_ne!(expanded, draw_list_binary(source, markers).unwrap());
        assert_eq!(
            expanded,
            draw_list_binary(
                source,
                br##"{"background":"#123456","draw_list":{"expand_markers":true}}"##,
            )
            .unwrap()
        );
        assert_eq!(engine.draw_list_binary(source).unwrap(), before);
    }

    #[cfg(all(feature = "draw-list", feature = "layout-dagre"))]
    #[test]
    fn draw_list_json_limits_and_options_follow_the_target() {
        let source = include_bytes!("../../../fixtures/bindings/draw-list-flowchart.mmd");
        let engine =
            crate::BindingEngine::new(br#"{"draw_list":{"expand_markers":true}}"#).unwrap();
        let prepared = engine
            .prepare_source(source, crate::OperationControl::new())
            .unwrap();
        let services = crate::BindingEngineServices::new();
        let output = prepared
            .draw_list_json(b"", crate::OperationControl::new(), &services)
            .unwrap();
        assert_eq!(output, engine.draw_list_json(source).unwrap());
        let data: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(data["markers"], serde_json::json!([]));

        let generic = engine
            .execute(crate::BindingOperationRequest::new(
                "draw-list-json",
                source,
            ))
            .unwrap();
        assert_eq!(generic.media_type(), "application/json");
        assert_eq!(generic.data(), output);
        let cancelled = crate::OperationControl::new();
        cancelled.cancel();
        for result in [
            engine.draw_list_binary_with_options(source, b"", cancelled.clone()),
            prepared.draw_list_binary(b"", cancelled, &services),
        ] {
            assert_eq!(result.unwrap_err().status(), BindingStatus::Cancelled);
        }
        let limit = br#"{"resources":{"limits":{"max_layout_json_bytes":1}}}"#;
        for error in [
            draw_list_json(source, limit).unwrap_err(),
            draw_list_binary(source, limit).unwrap_err(),
            prepared
                .draw_list_binary(limit, crate::OperationControl::new(), &services)
                .unwrap_err(),
            prepared
                .draw_list_json(limit, crate::OperationControl::new(), &services)
                .unwrap_err(),
        ] {
            assert_eq!(error.status(), BindingStatus::ResourceLimitExceeded);
            let details = error.resource_details().unwrap();
            assert_eq!(details.limit_id, "max_layout_json_bytes");
            assert_eq!(details.phase, "geometry_output");
            assert_eq!(details.max, 1);
        }
        for options in [
            br#"{"draw_list":{"expand_markers":"true"}}"#.as_slice(),
            br#"{"draw_list":{"unknown":true}}"#.as_slice(),
        ] {
            assert_eq!(
                draw_list_json(source, options).unwrap_err().status(),
                BindingStatus::OptionsJsonError
            );
        }
        let options = br#"{"draw_list":{"expand_markers":false}}"#;
        assert_eq!(
            render_svg(source, options).unwrap_err().status(),
            BindingStatus::OptionsJsonError
        );
        assert_eq!(
            prepared
                .layout_json(options, crate::OperationControl::new(), &services)
                .unwrap_err()
                .status(),
            BindingStatus::OptionsJsonError
        );
    }

    #[cfg(feature = "diagram-ishikawa")]
    #[test]
    fn layout_json_exports_deep_semantic_tree() {
        use std::fmt::Write as _;

        let mut source = String::from("ishikawa-beta\n  Root\n");
        for index in 0..150 {
            writeln!(source, "{}Node {index}", "  ".repeat(index + 2)).unwrap();
        }
        let semantic = merman::MermaidEngine::new()
            .parse_diagram_sync(&source, merman::ParseOptions::strict())
            .unwrap()
            .unwrap();
        assert!(serde_json::to_vec(&semantic.model).is_err());

        let bytes = layout_json(
            source.as_bytes(),
            br#"{"resources":{"profile":"unbounded-for-trusted-input"}}"#,
        )
        .expect("layout transport supports semantic trees beyond generic serde depth");
        let json = String::from_utf8(bytes).unwrap();
        assert!(json.contains("\"meta\":"));
        assert!(json.contains("\"semantic\":"));
        assert!(json.contains("\"layout\":"));
        assert!(json.contains("\"text\":\"Node 149\""));
    }

    #[test]
    fn edge_geometry_json_returns_post_paint_edge_geometry() {
        let json: Value = serde_json::from_slice(
            &edge_geometry_json(b"flowchart TD\nA[Hello] --> B[World]", b"").unwrap(),
        )
        .unwrap();

        assert_eq!(json["schema_version"], 1);
        assert!(json["diagram_type"].as_str().is_some_and(|t| !t.is_empty()));

        let edges = json["edges"].as_array().expect("edges array");
        assert!(!edges.is_empty());
        assert!(edges.iter().all(|edge| edge["id"].as_str().is_some()));
    }

    #[cfg(feature = "analysis")]
    #[test]
    fn validate_json_reports_success_and_errors_without_throwing() {
        let valid: Value =
            serde_json::from_slice(&crate::validate_json(b"flowchart TD\nA[Hello]", b"").unwrap())
                .unwrap();
        assert_eq!(valid["valid"], true);
        assert_eq!(valid["code_name"], BindingStatus::Ok.code_name());
        assert_eq!(valid.get("error"), Some(&Value::Null));

        let invalid: Value =
            serde_json::from_slice(&crate::validate_json(b"", b"").unwrap()).unwrap();
        assert_eq!(invalid["valid"], false);
        assert_eq!(invalid["code_name"], BindingStatus::NoDiagram.code_name());
        assert!(
            invalid["error"]
                .as_str()
                .unwrap()
                .contains("no Mermaid diagram")
        );
    }

    #[test]
    fn invalid_source_utf8_returns_utf8_error() {
        let err = render_svg(&[0xff], b"").unwrap_err();

        assert_eq!(err.status(), BindingStatus::Utf8Error);
        assert!(err.message().contains("invalid source UTF-8"));
    }

    #[test]
    fn invalid_options_json_returns_options_json_error() {
        let err = render_svg(b"flowchart TD\nA", b"{").unwrap_err();

        assert_eq!(err.status(), BindingStatus::OptionsJsonError);
        assert!(err.message().contains("invalid options_json"));
    }

    #[test]
    fn empty_source_returns_no_diagram() {
        let err = render_svg(b"", b"").unwrap_err();

        assert_eq!(err.status(), BindingStatus::NoDiagram);
    }

    #[test]
    fn invalid_option_value_returns_invalid_argument() {
        for (options, field) in [
            (
                br#"{ "layout": { "container_width": -1 } }"#.as_slice(),
                "layout.container_width",
            ),
            (
                br#"{ "layout": { "screen_available_width": 0 } }"#.as_slice(),
                "layout.screen_available_width",
            ),
        ] {
            let err = render_svg(b"flowchart TD\nA", options).unwrap_err();

            assert_eq!(err.status(), BindingStatus::InvalidArgument);
            assert!(err.message().contains(field), "{err:?}");
        }
    }

    #[test]
    fn resource_limit_error_uses_dedicated_binding_status() {
        let err = render_svg(
            b"flowchart TD\nA[Hello]",
            br#"{ "resources": { "limits": { "max_source_bytes": 4 } } }"#,
        )
        .unwrap_err();

        assert_eq!(err.status(), BindingStatus::ResourceLimitExceeded);
        assert!(err.message().contains("max_source_bytes"), "{err:?}");
    }

    #[test]
    fn parse_json_source_limit_uses_dedicated_binding_status() {
        let err = crate::parse_json(
            b"flowchart TD\nA[Hello]",
            br#"{ "resources": { "limits": { "max_source_bytes": 4 } } }"#,
        )
        .unwrap_err();

        assert_eq!(err.status(), BindingStatus::ResourceLimitExceeded);
        assert!(err.message().contains("max_source_bytes"), "{err:?}");
    }

    #[test]
    fn resource_limit_error_accepts_analysis_wrapper_options() {
        let err = render_svg(
            b"flowchart TD\nA[Hello]",
            br#"{ "analysis": { "resources": { "limits": { "max_source_bytes": 4 } } } }"#,
        )
        .unwrap_err();

        assert_eq!(err.status(), BindingStatus::ResourceLimitExceeded);
        assert!(err.message().contains("max_source_bytes"), "{err:?}");
    }

    #[test]
    fn invalid_resource_options_return_invalid_argument() {
        let err = render_svg(
            b"flowchart TD\nA[Hello]",
            br#"{ "resources": { "profile": "unsafe-fast" } }"#,
        )
        .unwrap_err();

        assert_eq!(err.status(), BindingStatus::InvalidArgument);
        assert!(err.message().contains("resources.profile"), "{err:?}");

        let err = render_svg(
            b"flowchart TD\nA[Hello]",
            br#"{ "resources": { "limits": { "max_svg_bytes": 0 } } }"#,
        )
        .unwrap_err();

        assert_eq!(err.status(), BindingStatus::InvalidArgument);
        assert!(err.message().contains("max_svg_bytes"), "{err:?}");

        let err = render_svg(
            b"flowchart TD\nA[Hello]",
            br#"{ "resources": { "limits": { "max_layout_work_units": 0 } } }"#,
        )
        .unwrap_err();

        assert_eq!(err.status(), BindingStatus::InvalidArgument);
        assert!(err.message().contains("max_layout_work_units"), "{err:?}");

        for (id, expected) in [
            ("future_limit", "not part of resource contract"),
            ("max_svg_tree_depth", "not part of resource contract"),
        ] {
            let options = format!(r#"{{ "resources": {{ "limits": {{ "{id}": 8 }} }} }}"#);
            let err = render_svg(b"flowchart TD\nA[Hello]", options.as_bytes()).unwrap_err();
            assert_eq!(err.status(), BindingStatus::InvalidArgument);
            assert!(err.message().contains(expected), "{err:?}");
        }
    }

    #[test]
    fn venn_private_pairwise_expansion_uses_the_binding_resource_budget() {
        let err = render_svg(
            b"venn-beta\nset A\nset B\nset C\nset D\n",
            br#"{ "resources": { "limits": { "max_layout_work_units": 6 } } }"#,
        )
        .unwrap_err();

        assert_eq!(err.status(), BindingStatus::ResourceLimitExceeded);
        assert!(err.message().contains("max_layout_work_units"), "{err:?}");
    }

    #[test]
    fn superseded_enum_value_aliases_are_rejected() {
        let cases = [
            (
                r#"{ "resources": { "profile": "typst_package" } }"#,
                "resources.profile",
            ),
            (
                r#"{ "resources": { "profile": "typst" } }"#,
                "resources.profile",
            ),
            (
                r#"{ "resources": { "profile": "trusted_native" } }"#,
                "resources.profile",
            ),
            (
                r#"{ "resources": { "profile": "trusted" } }"#,
                "resources.profile",
            ),
            (
                r#"{ "resources": { "profile": "unbounded_for_trusted_input" } }"#,
                "resources.profile",
            ),
            (
                r#"{ "resources": { "profile": "unbounded" } }"#,
                "resources.profile",
            ),
            (r#"{ "svg": { "pipeline": "resvg_safe" } }"#, "svg.pipeline"),
            (
                r#"{ "theme": { "preset": "editor_light" } }"#,
                "theme.preset",
            ),
            (r#"{ "theme": { "preset": "onedark" } }"#, "theme.preset"),
        ];

        for (options, field) in cases {
            let err = render_svg(b"flowchart TD\nA[Hello]", options.as_bytes()).unwrap_err();
            assert_eq!(err.status(), BindingStatus::InvalidArgument, "{options}");
            assert!(err.message().contains(field), "{options}: {err:?}");
        }
    }

    #[test]
    fn invalid_text_measurement_profile_returns_invalid_argument() {
        let err = render_svg(
            b"flowchart TD\nA[Hello]",
            br#"{ "environment": { "text_measurement": "typst-font-assets" } }"#,
        )
        .unwrap_err();

        assert_eq!(err.status(), BindingStatus::InvalidArgument);
        assert!(err.message().contains("environment.text_measurement"));
        assert!(err.message().contains("typst-font-assets"));
    }

    #[test]
    fn removed_layout_fields_are_rejected_with_their_migration_target() {
        for (legacy_field, replacement) in [
            (
                r#"{ "layout": { "text_measurer": "deterministic" } }"#,
                "environment.text_measurement",
            ),
            (
                r#"{ "layout": { "math_renderer": "ratex" } }"#,
                "environment.math_renderer",
            ),
            (
                r#"{ "layout": { "viewport_width": 640 } }"#,
                "layout.container_width",
            ),
            (
                r#"{ "layout": { "viewport_height": 480 } }"#,
                "layout.container_height",
            ),
        ] {
            let err = render_svg(b"flowchart TD\nA[Hello]", legacy_field.as_bytes()).unwrap_err();

            assert_eq!(err.status(), BindingStatus::OptionsJsonError);
            assert!(err.message().contains(replacement), "{err:?}");
        }
    }

    #[test]
    fn ratex_selection_follows_the_artifact_owner_math_feature() {
        let result = render_svg(
            b"flowchart TD\nA[Hello]",
            br#"{ "environment": { "math_renderer": "ratex" } }"#,
        );

        if cfg!(feature = "math") {
            assert!(result.is_ok(), "{result:?}");
        } else {
            let err = result.unwrap_err();
            assert_eq!(err.status(), BindingStatus::UnsupportedOperation);
            assert_eq!(err.capability_id(), Some("math"));
        }
    }
}
