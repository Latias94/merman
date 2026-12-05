//! Session exports for Compact-only browser artifacts.

use crate::{binding_error_to_js, options_bytes, wasm_operation_control, wasm_options};
use merman_bindings_core::{
    BindingError, CompactSvgRenderer, DirectSvgRequest, LayoutBackendOption, SvgOutputProfileOption,
};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(js_name = RenderSession)]
pub struct WasmRenderSession {
    renderer: CompactSvgRenderer,
}

#[wasm_bindgen(js_class = RenderSession)]
impl WasmRenderSession {
    #[wasm_bindgen(constructor)]
    pub fn new(icon_packs_json: Option<String>) -> Result<WasmRenderSession, JsValue> {
        admit_icon_packs(icon_packs_json.as_deref()).map_err(binding_error_to_js)?;
        Ok(Self {
            renderer: CompactSvgRenderer::new(cfg!(feature = "layout-shoal-flat")),
        })
    }

    /// Renders source as Compact SVG with classic, plain-label defaults.
    #[wasm_bindgen(js_name = renderSvgCompact)]
    pub fn render_svg_compact(
        &self,
        source: &str,
        diagram_id: Option<String>,
        layout: Option<String>,
    ) -> Result<String, JsValue> {
        self.render_compact(source, diagram_id.as_deref(), layout.as_deref())
            .map_err(binding_error_to_js)
    }

    #[wasm_bindgen(js_name = renderSvg)]
    pub fn render_svg(
        &self,
        source: &str,
        options_json: Option<String>,
    ) -> Result<String, JsValue> {
        self.render_options(source, options_json.as_deref())
            .map_err(binding_error_to_js)
    }

    pub fn warmup(&self) -> Result<(), JsValue> {
        Ok(())
    }
}

impl WasmRenderSession {
    pub(super) fn render_compact(
        &self,
        source: &str,
        diagram_id: Option<&str>,
        layout: Option<&str>,
    ) -> Result<String, BindingError> {
        self.renderer.render_direct_typed(
            source.as_bytes(),
            DirectSvgRequest {
                diagram_id,
                layout: layout.map(LayoutBackendOption::from_id).transpose()?,
                output_profile: Some(SvgOutputProfileOption::Compact),
                ..DirectSvgRequest::default()
            },
            wasm_operation_control(None),
        )
    }

    pub(super) fn render_options(
        &self,
        source: &str,
        options_json: Option<&str>,
    ) -> Result<String, BindingError> {
        let (options, timeout) = wasm_options(options_bytes(options_json))?;
        self.renderer.render_with_options(
            source.as_bytes(),
            &options,
            wasm_operation_control(timeout),
        )
    }
}

fn admit_icon_packs(packs_json: Option<&str>) -> Result<(), BindingError> {
    if packs_json.is_none_or(|packs| {
        packs
            .bytes()
            .filter(|&byte| !matches!(byte, b' ' | b'\r' | b'\n' | b'\t'))
            .eq(*b"[]")
    }) {
        return Ok(());
    }
    Err(BindingError::missing_capability(
        "icon-registry",
        "icon packs require the complete SVG renderer",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_bindings_core::BindingErrorKind;
    #[cfg(any(
        feature = "lean-sequence",
        all(feature = "lean-flowchart", feature = "layout-shoal-flat")
    ))]
    use merman_bindings_core::BindingStatus;

    #[cfg(feature = "lean-flowchart")]
    const FLOWCHART: &str = "flowchart LR\naccTitle: Build status\nA[\"Start<br/>雪\"]:::hot --> B[Finish]\nclassDef hot fill:#123456\nlinkStyle 0 stroke:navy";
    #[cfg(feature = "lean-sequence")]
    const SEQUENCE: &str = "sequenceDiagram\ntitle Build\naccTitle: Build status\naccDescr {A build pipeline}\nAlice->>Bob: Hi<br/>雪";

    fn assert_missing(error: BindingError, id: &str) {
        assert_eq!(error.kind(), BindingErrorKind::MissingCapability);
        assert_eq!(error.capability_id(), Some(id));
        let payload = crate::binding_error_payload_value(&error).unwrap();
        assert_eq!(payload["code_name"], "MERMAN_UNSUPPORTED_OPERATION");
        assert_eq!(payload["kind"], "missing-capability");
        assert_eq!(payload["capability_id"], id);
    }

    #[test]
    fn rejects_icon_packs_and_parity_without_initializing_svg_services() {
        assert_missing(
            admit_icon_packs(Some(r#"[{"json":"{}"}]"#)).unwrap_err(),
            "icon-registry",
        );
        let session = WasmRenderSession::new(Some("[ \n ]".into())).unwrap();
        session.warmup().unwrap();
        assert_missing(session.render_options("", None).unwrap_err(), "svg");
        assert_missing(
            session
                .render_options("", Some(r#"{"svg":{"profile":"parity"}}"#))
                .unwrap_err(),
            "svg",
        );
        assert_missing(
            session.render_compact("", None, Some("elk")).unwrap_err(),
            "layout-elk",
        );
    }

    #[cfg(any(
        feature = "lean-sequence",
        all(feature = "lean-flowchart", feature = "layout-shoal-flat")
    ))]
    fn assert_compact_svg(source: &str, expected_text: &str, layout: Option<&str>) {
        let session = WasmRenderSession::new(None).unwrap();
        let typed = session
            .render_compact(source, Some("lean-id"), layout)
            .unwrap();
        let from_json = session
            .render_options(
                source,
                Some(r#"{"svg":{"profile":"compact","diagram_id":"lean-id"}}"#),
            )
            .unwrap();
        assert_eq!(typed, from_json);
        let automatic = session
            .render_options(
                source,
                Some(r#"{"svg":{"profile":"auto","diagram_id":"lean-id"}}"#),
            )
            .unwrap();
        assert_eq!(typed, automatic);
        assert!(typed.starts_with("<svg"), "{typed}");
        assert!(typed.contains("id=\"lean-id\""), "{typed}");
        assert!(
            typed.contains(expected_text) && typed.contains(">雪</"),
            "{typed}"
        );
        assert!(
            typed.contains("aria-labelledby") && typed.contains("Build status"),
            "{typed}"
        );
        assert!(!typed.contains("foreignObject"), "{typed}");
    }

    #[cfg(all(feature = "lean-flowchart", feature = "layout-shoal-flat"))]
    #[test]
    fn renders_plain_flowcharts_without_frontmatter() {
        assert_compact_svg(FLOWCHART, "Start", Some("shoal"));
        let session = WasmRenderSession::new(None).unwrap();
        assert!(
            session
                .render_svg_compact("flowchart LR\nA --> B", None, None)
                .unwrap()
                .contains("<text")
        );
    }

    #[cfg(feature = "lean-sequence")]
    #[test]
    fn renders_plain_sequence_without_frontmatter() {
        assert_compact_svg(SEQUENCE, ">Hi</", None);
        #[cfg(not(feature = "layout-shoal-flat"))]
        assert_missing(
            WasmRenderSession::new(None)
                .unwrap()
                .render_compact(SEQUENCE, None, Some("shoal"))
                .unwrap_err(),
            "layout-shoal",
        );
    }

    #[cfg(all(
        feature = "lean-flowchart",
        feature = "layout-shoal-flat",
        not(any(feature = "diagram-flowchart", feature = "ascii"))
    ))]
    #[test]
    fn rejects_unavailable_flowchart_source_capabilities() {
        let session = WasmRenderSession::new(None).unwrap();
        for (source, id) in [
            ("flowchart LR\nA[\"<b>Start</b>\"] --> B", "rich-html"),
            (
                "flowchart LR\nA --> B\nclick A \"https://example.test\"",
                "links",
            ),
            (
                "---\ntitle: Configured\n---\nflowchart LR\nA --> B",
                "source-config",
            ),
            (
                "%%{init: {\"look\":\"classic\"}}%%\nflowchart LR\nA --> B",
                "source-config",
            ),
        ] {
            let error = session.render_compact(source, None, None).unwrap_err();
            let details = error.diagnostic_details().unwrap();
            assert_eq!(details.code, "merman.parse.unsupported_capability");
            assert_eq!(details.field.as_deref(), Some(id));
            assert_missing(error, id);
        }
        let unsupported_style = session
            .render_compact(
                "flowchart LR\nA --> B\nstyle A fill:#123456,filter:none",
                None,
                None,
            )
            .unwrap_err();
        assert_eq!(
            unsupported_style.status(),
            BindingStatus::UnsupportedOperation
        );
        assert_eq!(
            unsupported_style.diagnostic_details().unwrap().code,
            "merman.render.unsupported_svg_output_profile"
        );
    }

    #[cfg(all(
        feature = "lean-sequence",
        not(any(feature = "diagram-sequence", feature = "ascii"))
    ))]
    #[test]
    fn rejects_unavailable_sequence_source_capabilities() {
        let session = WasmRenderSession::new(None).unwrap();
        assert_missing(
            session
                .render_compact("sequenceDiagram\nAlice->>Bob: <b>Hi</b>", None, None)
                .unwrap_err(),
            "rich-html",
        );
        assert_missing(
            session
                .render_compact(
                    "sequenceDiagram\nAlice->>Bob: Hi\nlink Alice: Docs @ https://example.test",
                    None,
                    None,
                )
                .unwrap_err(),
            "links",
        );
    }

    #[cfg(any(
        feature = "lean-sequence",
        all(feature = "lean-flowchart", feature = "layout-shoal-flat")
    ))]
    #[test]
    fn preserves_deadline_and_resource_error_classification() {
        let session = WasmRenderSession::new(None).unwrap();
        #[cfg(feature = "lean-sequence")]
        let source = SEQUENCE;
        #[cfg(not(feature = "lean-sequence"))]
        let source = FLOWCHART;
        let error = session
            .render_options(
                source,
                Some(r#"{"svg":{"profile":"compact"},"timeout_ms":0}"#),
            )
            .unwrap_err();
        assert_eq!(error.status(), BindingStatus::Cancelled);
        assert_eq!(error.cancellation_details().unwrap().phase, "admission");
        for limit in ["max_source_bytes", "max_svg_bytes"] {
            let options = format!(
                r#"{{"svg":{{"profile":"compact"}},"resources":{{"limits":{{"{limit}":1}}}}}}"#
            );
            let error = session.render_options(source, Some(&options)).unwrap_err();
            assert_eq!(error.status(), BindingStatus::ResourceLimitExceeded);
            assert_eq!(error.resource_details().unwrap().limit_id, limit);
            assert!(error.capability_id().is_none());
        }
    }
}
