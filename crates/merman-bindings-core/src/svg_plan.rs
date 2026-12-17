use crate::BindingError;
#[cfg(feature = "svg-slim")]
use crate::BindingStatus;
use serde::Serialize;

/// Stable schema version for the SVG capability-plan JSON payload.
pub const SVG_PLAN_SCHEMA_VERSION: u32 = 1;

/// Capabilities required by one parsed SVG render operation.
///
/// This transport-neutral payload is derived from the renderer owner's typed plan. Capability
/// IDs are sorted and unique; every missing capability is also present in
/// `required_capability_ids`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SvgPlanPayload {
    schema_version: u32,
    planned_operation_id: String,
    diagram_type: String,
    required_capability_ids: Vec<String>,
    missing_capability_ids: Vec<String>,
    ready: bool,
    supported_layout_adaptation_ids: Vec<String>,
}

impl SvgPlanPayload {
    #[must_use]
    pub const fn schema_version(&self) -> u32 {
        self.schema_version
    }

    #[must_use]
    pub fn planned_operation_id(&self) -> &str {
        &self.planned_operation_id
    }

    #[must_use]
    pub fn diagram_type(&self) -> &str {
        &self.diagram_type
    }

    #[must_use]
    pub fn required_capability_ids(&self) -> &[String] {
        &self.required_capability_ids
    }

    #[must_use]
    pub fn missing_capability_ids(&self) -> &[String] {
        &self.missing_capability_ids
    }

    #[must_use]
    pub fn supported_layout_adaptation_ids(&self) -> &[String] {
        &self.supported_layout_adaptation_ids
    }

    #[must_use]
    pub const fn is_ready(&self) -> bool {
        self.ready
    }
}

#[cfg(feature = "svg-slim")]
impl SvgPlanPayload {
    pub(crate) fn from_render_plan(
        plan: &merman::svg::RenderCapabilityPlan,
    ) -> Result<Self, BindingError> {
        let mut required_capability_ids = plan
            .required_capability_ids()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        required_capability_ids.sort_unstable();
        required_capability_ids.dedup();

        let mut missing_capability_ids = plan
            .missing_capability_ids()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        missing_capability_ids.sort_unstable();
        missing_capability_ids.dedup();

        if let Some(capability_id) = missing_capability_ids.iter().find(|capability_id| {
            required_capability_ids
                .binary_search(capability_id)
                .is_err()
        }) {
            return Err(BindingError::new(
                BindingStatus::InternalError,
                format!(
                    "SVG capability plan reported missing capability `{capability_id}` without requiring it"
                ),
            ));
        }
        Ok(Self {
            schema_version: SVG_PLAN_SCHEMA_VERSION,
            planned_operation_id: "svg".to_string(),
            diagram_type: plan.diagram_type().to_string(),
            ready: missing_capability_ids.is_empty(),
            supported_layout_adaptation_ids: plan
                .supported_layout_adaptations()
                .iter()
                .map(|mode| mode.id().to_owned())
                .collect(),
            required_capability_ids,
            missing_capability_ids,
        })
    }

    pub(crate) fn to_json_bytes(&self) -> Result<Vec<u8>, BindingError> {
        serde_json::to_vec(self).map_err(crate::common::internal_json_error)
    }
}

/// Plans the capabilities needed to render one Mermaid source as SVG.
///
/// Builds without the `svg` feature preserve the API shape and return a typed
/// `missing-capability(svg)` error.
pub fn svg_plan_json(source: &[u8], options_json: &[u8]) -> Result<Vec<u8>, BindingError> {
    crate::execute_once_data("svg-plan-json", source, None, options_json)
}

#[cfg(all(test, feature = "svg-slim"))]
pub(crate) fn expected_elk_request() -> (&'static str, bool) {
    ("layout-elk", cfg!(feature = "layout-elk"))
}

#[cfg(all(test, feature = "svg-slim"))]
fn expected_implicit_flowchart_layout() -> (&'static str, bool) {
    if cfg!(feature = "layout-shoal") {
        ("layout-shoal", true)
    } else if !merman::svg::layout_elk_available() && merman::svg::layout_dagre_available() {
        ("layout-dagre", cfg!(feature = "layout-dagre"))
    } else {
        expected_elk_request()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "svg-slim")]
    fn plan(source: &str, options_json: &[u8]) -> serde_json::Value {
        serde_json::from_slice(&svg_plan_json(source.as_bytes(), options_json).unwrap()).unwrap()
    }

    #[cfg(not(feature = "svg-slim"))]
    #[test]
    fn unavailable_svg_plan_is_a_typed_capability_error() {
        let error = svg_plan_json(b"flowchart TD\nA --> B", b"").unwrap_err();

        assert_eq!(error.status(), crate::BindingStatus::UnsupportedOperation);
        assert_eq!(error.kind(), crate::BindingErrorKind::MissingCapability);
        assert_eq!(error.capability_id(), Some("svg"));
    }

    #[cfg(feature = "svg-slim")]
    #[test]
    fn basic_flowchart_plan_resolves_the_default_registered_backend() {
        let (required, ready) = expected_implicit_flowchart_layout();
        let adaptations = if required == "layout-shoal" {
            vec!["none", "fit-width"]
        } else {
            vec!["none"]
        };
        assert_eq!(
            plan("flowchart TD\nA --> B", b""),
            serde_json::json!({
                "schema_version": SVG_PLAN_SCHEMA_VERSION,
                "planned_operation_id": "svg",
                "diagram_type": "flowchart-v2",
                "required_capability_ids": [required],
                "missing_capability_ids": (!ready).then_some(required).into_iter().collect::<Vec<_>>(),
                "ready": ready,
                "supported_layout_adaptation_ids": adaptations,
            })
        );
    }

    #[cfg(all(feature = "svg-slim", feature = "diagram-flowchart"))]
    #[test]
    fn dagre_plan_and_execution_follow_the_binding_owner_feature() {
        let source = "---\nconfig:\n  layout: dagre\n---\nflowchart TD\nA --> B";
        let ready = cfg!(feature = "layout-dagre");
        let payload = plan(source, b"");
        assert_eq!(
            payload["required_capability_ids"],
            serde_json::json!(["layout-dagre"])
        );
        assert_eq!(payload["ready"], ready);
        assert!(crate::parse_json(source.as_bytes(), b"").is_ok());

        let svg = crate::render_svg(source.as_bytes(), b"");
        let layout = crate::layout_json(source.as_bytes(), b"");
        if ready {
            assert_eq!(payload["missing_capability_ids"], serde_json::json!([]));
            assert!(String::from_utf8(svg.unwrap()).unwrap().contains("<svg"));
            let layout: serde_json::Value = serde_json::from_slice(&layout.unwrap()).unwrap();
            assert!(layout.is_object());
        } else {
            assert_eq!(
                payload["missing_capability_ids"],
                serde_json::json!(["layout-dagre"])
            );
            for error in [svg.unwrap_err(), layout.unwrap_err()] {
                assert_eq!(error.status(), BindingStatus::UnsupportedOperation);
                assert_eq!(error.kind(), crate::BindingErrorKind::MissingCapability);
                assert_eq!(error.capability_id(), Some("layout-dagre"));
            }
        }
    }

    #[cfg(all(feature = "svg-slim", feature = "diagram-flowchart"))]
    #[test]
    fn shoal_plan_and_execution_follow_the_binding_owner_feature() {
        let source = "---\nconfig:\n  layout: shoal\n---\nflowchart LR\nA --> B\nB --> A";
        let payload = plan(source, b"");
        assert_eq!(
            payload["required_capability_ids"],
            serde_json::json!(["layout-shoal"])
        );
        let result = crate::render_svg(source.as_bytes(), b"");
        if cfg!(feature = "layout-shoal") {
            assert_eq!(payload["ready"], true);
            assert_eq!(payload["missing_capability_ids"], serde_json::json!([]));
            let svg = String::from_utf8(result.unwrap()).unwrap();
            assert!(svg.contains("L_A_B_0") && svg.contains("L_B_A_0"));
        } else {
            assert_eq!(payload["ready"], false);
            assert_eq!(
                payload["missing_capability_ids"],
                serde_json::json!(["layout-shoal"])
            );
            let error = result.unwrap_err();
            assert_eq!(error.kind(), crate::BindingErrorKind::MissingCapability);
            assert_eq!(error.capability_id(), Some("layout-shoal"));
        }
    }

    #[cfg(feature = "svg-slim")]
    #[test]
    fn elk_flowchart_plan_follows_the_artifact_owner_feature() {
        let value = plan(
            "---\nconfig:\n  layout: elk\n---\nflowchart TD\nA --> B",
            b"",
        );
        let (required, ready) = expected_elk_request();
        assert_eq!(
            value["required_capability_ids"],
            serde_json::json!([required])
        );
        let missing = (!ready).then_some(required).into_iter().collect::<Vec<_>>();
        assert_eq!(value["missing_capability_ids"], serde_json::json!(missing));
        assert_eq!(value["ready"], ready);
    }

    #[cfg(all(
        feature = "svg-slim",
        feature = "layout-dagre",
        not(feature = "layout-elk")
    ))]
    #[test]
    fn legacy_elk_request_can_fall_back_to_dagre() {
        if merman::svg::layout_elk_available() {
            return;
        }
        let source = "---\nconfig:\n  layout: elk\n---\nflowchart TD\nA --> B";
        let fallback = merman::Renderer::parity_v12().render_svg(source).unwrap();
        let explicit_dagre = merman::Renderer::parity_v12()
            .render_svg(&source.replace("layout: elk", "layout: dagre"))
            .unwrap();
        assert!(
            fallback == explicit_dagre,
            "v12 must use the registered Dagre backend"
        );
        let error = crate::render_svg(source.as_bytes(), b"").unwrap_err();
        assert_eq!(error.capability_id(), Some("layout-elk"));
    }

    #[cfg(feature = "svg-slim")]
    #[test]
    fn capability_ids_are_sorted_unique_and_missing_is_a_required_subset() {
        let value = plan(
            "---\nconfig:\n  layout: elk\n---\nflowchart TD\nA[\"$$x^2$$\"] --> B",
            b"",
        );
        let (layout, layout_ready) = expected_elk_request();
        let expected_missing = [
            (!layout_ready).then_some(layout),
            (!cfg!(feature = "math")).then_some("math"),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();

        assert_eq!(
            value["required_capability_ids"],
            serde_json::json!([layout, "math"])
        );
        assert_eq!(
            value["missing_capability_ids"],
            serde_json::json!(expected_missing)
        );
        assert_eq!(value["ready"], expected_missing.is_empty());
    }

    #[cfg(all(
        feature = "svg-slim",
        feature = "layout-cytoscape",
        feature = "layout-elk",
        feature = "math"
    ))]
    #[test]
    fn complete_svg_backends_make_their_operations_ready() {
        let cases = [
            "architecture-beta\n  service api(server)[API]",
            "---\nconfig:\n  layout: elk\n---\nflowchart TD\nA --> B",
            "flowchart TD\nA[\"$$x^2$$\"] --> B",
        ];

        for source in cases {
            let value = plan(source, b"");
            assert_eq!(value["ready"], true, "plan was not ready: {value}");
            assert_eq!(value["missing_capability_ids"], serde_json::json!([]));
        }
    }

    #[cfg(all(feature = "svg-slim", feature = "math"))]
    #[test]
    fn request_environment_policy_can_make_compiled_math_unavailable() {
        let value = plan(
            "flowchart TD\nA[\"$$x^2$$\"] --> B",
            br#"{"environment":{"math_renderer":"none"}}"#,
        );

        let (layout, layout_ready) = expected_implicit_flowchart_layout();
        let expected_missing = [(!layout_ready).then_some(layout), Some("math")]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        assert_eq!(
            value["required_capability_ids"],
            serde_json::json!([layout, "math"])
        );
        assert_eq!(
            value["missing_capability_ids"],
            serde_json::json!(expected_missing)
        );
        assert_eq!(value["ready"], false);
    }
}
