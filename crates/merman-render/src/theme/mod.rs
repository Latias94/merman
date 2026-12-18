//! Native theme selection and visual settings used by family renderers.

use std::sync::Arc;

use merman_model::family::DiagramFamilyId;
use merman_model::presentation::PresentationConfig;

#[allow(unused_imports, reason = "Used by enabled diagram families.")]
#[cfg(feature = "svg-runtime")]
pub(crate) use merman_render_core::mermaid_style::font_family_css;

#[cfg(feature = "svg-runtime")]
#[cfg(feature = "parity-svg")]
pub(crate) use merman_render_core::theme_svg::canvas as canvas_svg;

pub use merman_theme_contract::v2::{
    Appearance, Color, FamilyTheme, ResolvedTheme, ThemeCapabilityFlags, ThemeNotice,
};
#[cfg(any(test, feature = "presets"))]
pub use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler, ThemeDocument, ThemeError};

/// An operation-local projection of the configuration used by native layout and text admission.
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct NativeRenderConfig(Arc<NativeRenderConfigParts>);

#[derive(Debug)]
struct NativeRenderConfigParts {
    #[cfg(feature = "svg-runtime")]
    source: PresentationConfig,
    render: PresentationConfig,
}

impl NativeRenderConfig {
    pub fn prepare(
        config: &PresentationConfig,
        control: &merman_model::OperationControl,
    ) -> merman_model::OperationControlResult<Option<Self>> {
        let render = Self::project(config, control)?;
        Ok(render.map(|render| {
            Self(Arc::new(NativeRenderConfigParts {
                #[cfg(feature = "svg-runtime")]
                source: config.clone(),
                render,
            }))
        }))
    }

    pub fn prepare_for_family(
        config: &PresentationConfig,
        _family: Option<DiagramFamilyId>,
        control: &merman_model::OperationControl,
    ) -> merman_model::OperationControlResult<Option<Self>> {
        Self::prepare(config, control)
    }

    fn project(
        config: &PresentationConfig,
        control: &merman_model::OperationControl,
    ) -> merman_model::OperationControlResult<Option<PresentationConfig>> {
        let control = control.for_phase(merman_model::OperationPhase::Layout);
        config.without_native_theme_keys_controlled(&control)
    }

    pub fn config(&self) -> &PresentationConfig {
        &self.0.render
    }

    #[cfg(feature = "svg-runtime")]
    fn is_for(&self, source: &PresentationConfig) -> bool {
        let original = &self.0.source;
        original.as_config().shares_storage_with(source.as_config())
            && Arc::ptr_eq(
                original.shared_explicit_config_paths(),
                source.shared_explicit_config_paths(),
            )
    }
}

/// Whether rendering requires portable output for the selected target.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ThemePortabilityRequirement {
    /// Render with the capabilities available to the family and target.
    #[default]
    BestEffort,
    /// Enforce the target's portability guarantees and explicitly requested treatments.
    /// Treatments inherited by a custom theme are optional. A directly selected preset is
    /// checked as a complete design.
    RequirePortable,
}

/// Immutable native theme and an optional host canvas color.
#[derive(Clone, Debug)]
pub struct NativeTheme {
    resolved: Arc<ResolvedTheme>,
    background: Option<Color>,
    render_config: Option<NativeRenderConfig>,
    export_backdrop: Option<Color>,
}

impl NativeTheme {
    /// Uses the theme's resolved canvas paint and appearance.
    pub fn new(resolved: Arc<ResolvedTheme>) -> Self {
        Self {
            resolved,
            background: None,
            render_config: None,
            export_backdrop: None,
        }
    }

    /// Replaces the canvas base paint while retaining its textures.
    pub fn with_background(mut self, background: Color) -> Self {
        self.background = Some(background);
        self
    }

    /// Returns the shared theme data.
    pub fn resolved(&self) -> &ResolvedTheme {
        &self.resolved
    }

    /// Returns the explicitly selected base color, if supplied.
    pub const fn background(&self) -> Option<Color> {
        self.background
    }

    /// Supplies an opaque destination color for automatic contrast under a translucent canvas.
    #[doc(hidden)]
    pub fn with_export_backdrop(mut self, color: Color) -> Self {
        self.export_backdrop = Some(color);
        self
    }

    #[allow(
        dead_code,
        reason = "Used by enabled diagram families with translucent fills."
    )]
    pub(crate) const fn export_backdrop(&self) -> Option<Color> {
        self.export_backdrop
    }

    #[doc(hidden)]
    pub fn with_render_config(mut self, config: Option<NativeRenderConfig>) -> Self {
        self.render_config = config;
        self
    }

    #[cfg(feature = "svg-runtime")]
    pub(crate) fn render_config_for(
        &self,
        source: &PresentationConfig,
        _family: DiagramFamilyId,
        control: &merman_model::OperationControl,
    ) -> merman_model::OperationControlResult<Option<PresentationConfig>> {
        if let Some(config) = &self.render_config
            && config.is_for(source)
        {
            return Ok(Some(config.config().clone()));
        }
        NativeRenderConfig::project(source, control)
    }
}

use ThemeCapabilityFlags as Cap;

#[cfg(feature = "svg-runtime")]
macro_rules! caps {
    ($first:ident $(| $rest:ident)*) => {
        Cap::$first$(.union(Cap::$rest))*
    };
}

#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-agentflow",
    feature = "diagram-swimlane"
))]
const FLOWCHART_BASE_CAPABILITIES: Cap = caps!(
    CANVAS
        | NODE_SURFACE
        | CONTAINER
        | CALLOUT
        | EMPHASIS
        | CONNECTOR
        | DATA_INK
        | DATA_FILL
        | ELEVATION
        | RADIUS
        | MARKER_STYLE
        | TYPOGRAPHY
);

/// Returns the native theme capabilities implemented by this build for a logical family.
pub fn family_capabilities(family: crate::DiagramFamilyId) -> ThemeCapabilityFlags {
    match family {
        #[cfg(feature = "diagram-flowchart")]
        crate::DiagramFamilyId::FLOWCHART => FLOWCHART_BASE_CAPABILITIES.union(Cap::EDGE_STYLE),
        #[cfg(feature = "diagram-agentflow")]
        crate::DiagramFamilyId::AGENTFLOW => FLOWCHART_BASE_CAPABILITIES.union(Cap::EDGE_STYLE),
        #[cfg(feature = "diagram-swimlane")]
        crate::DiagramFamilyId::SWIMLANE => {
            if cfg!(feature = "layout-shoal-flat") {
                FLOWCHART_BASE_CAPABILITIES.union(Cap::EDGE_STYLE)
            } else {
                FLOWCHART_BASE_CAPABILITIES
            }
        }
        #[cfg(feature = "diagram-class")]
        crate::DiagramFamilyId::CLASS => caps!(
            CANVAS
                | NODE_SURFACE
                | CONTAINER
                | CALLOUT
                | EMPHASIS
                | CONNECTOR
                | RADIUS
                | EDGE_STYLE
                | TYPOGRAPHY
        ),
        #[cfg(feature = "diagram-er")]
        crate::DiagramFamilyId::ER => caps!(
            CANVAS
                | NODE_SURFACE
                | CONTAINER
                | EMPHASIS
                | CONNECTOR
                | RADIUS
                | EDGE_STYLE
                | TYPOGRAPHY
        ),
        #[cfg(feature = "diagram-requirement")]
        crate::DiagramFamilyId::REQUIREMENT => caps!(
            CANVAS
                | NODE_SURFACE
                | EMPHASIS
                | CONNECTOR
                | STATUS_COLORS
                | RADIUS
                | EDGE_STYLE
                | MARKER_STYLE
                | TYPOGRAPHY
        ),
        #[cfg(feature = "diagram-sequence")]
        crate::DiagramFamilyId::SEQUENCE => caps!(
            CANVAS
                | NODE_SURFACE
                | CONTAINER
                | CALLOUT
                | EMPHASIS
                | CONNECTOR
                | ELEVATION
                | RADIUS
                | MARKER_STYLE
                | TYPOGRAPHY
        ),
        #[cfg(feature = "diagram-zenuml")]
        crate::DiagramFamilyId::ZENUML => caps!(
            CANVAS
                | NODE_SURFACE
                | CONTAINER
                | CALLOUT
                | EMPHASIS
                | CONNECTOR
                | ELEVATION
                | RADIUS
                | MARKER_STYLE
                | TYPOGRAPHY
        ),
        #[cfg(feature = "diagram-kanban")]
        crate::DiagramFamilyId::KANBAN => caps!(
            CANVAS
                | NODE_SURFACE
                | CONTAINER
                | DATA_INK
                | DATA_FILL
                | STATUS_COLORS
                | ELEVATION
                | RADIUS
                | TYPOGRAPHY
        ),
        #[cfg(feature = "diagram-packet")]
        crate::DiagramFamilyId::PACKET => caps!(CANVAS | NODE_SURFACE | TYPOGRAPHY),
        #[cfg(feature = "diagram-railroad")]
        crate::DiagramFamilyId::RAILROAD => {
            caps!(CANVAS | NODE_SURFACE | EMPHASIS | CONNECTOR | RADIUS | TYPOGRAPHY)
        }
        #[cfg(feature = "diagram-ishikawa")]
        crate::DiagramFamilyId::ISHIKAWA => {
            caps!(CANVAS | NODE_SURFACE | EMPHASIS | CONNECTOR | TYPOGRAPHY)
        }
        #[cfg(feature = "diagram-wardley")]
        crate::DiagramFamilyId::WARDLEY => {
            caps!(CANVAS | NODE_SURFACE | CONNECTOR | DATA_INK | CHART_POLISH | TYPOGRAPHY)
        }
        #[cfg(feature = "diagram-cynefin")]
        crate::DiagramFamilyId::CYNEFIN => {
            caps!(CANVAS | NODE_SURFACE | CONTAINER | DATA_FILL | CONNECTOR | TYPOGRAPHY)
        }
        #[cfg(feature = "diagram-quadrant-chart")]
        crate::DiagramFamilyId::QUADRANT_CHART => {
            caps!(CANVAS | NODE_SURFACE | CONTAINER | CONNECTOR | DATA_INK | TYPOGRAPHY)
        }
        #[cfg(feature = "diagram-radar")]
        crate::DiagramFamilyId::RADAR => {
            caps!(CANVAS | CONNECTOR | DATA_INK | DATA_FILL | CHART_POLISH | TYPOGRAPHY)
        }
        #[cfg(feature = "diagram-venn")]
        crate::DiagramFamilyId::VENN => caps!(CANVAS | DATA_INK | DATA_FILL | TYPOGRAPHY),
        #[cfg(feature = "diagram-git-graph")]
        crate::DiagramFamilyId::GIT_GRAPH => {
            caps!(CANVAS | NODE_SURFACE | CONNECTOR | CALLOUT | DATA_INK | DATA_FILL | TYPOGRAPHY)
        }
        #[cfg(feature = "diagram-mindmap")]
        crate::DiagramFamilyId::MINDMAP => caps!(
            CANVAS
                | NODE_SURFACE
                | EMPHASIS
                | CONNECTOR
                | DATA_INK
                | DATA_FILL
                | RADIUS
                | TYPOGRAPHY
        ),
        #[cfg(feature = "diagram-tree-view")]
        crate::DiagramFamilyId::TREE_VIEW => {
            caps!(CANVAS | NODE_SURFACE | EMPHASIS | CONNECTOR | TYPOGRAPHY)
        }
        #[cfg(feature = "diagram-json")]
        crate::DiagramFamilyId::JSON => {
            caps!(CANVAS | NODE_SURFACE | CONNECTOR | TYPOGRAPHY)
        }
        #[cfg(feature = "diagram-usecase")]
        crate::DiagramFamilyId::USECASE => caps!(
            CANVAS
                | NODE_SURFACE
                | CONTAINER
                | CALLOUT
                | CONNECTOR
                | ELEVATION
                | EDGE_STYLE
                | MARKER_STYLE
                | TYPOGRAPHY
        ),
        #[cfg(feature = "diagram-state")]
        crate::DiagramFamilyId::STATE => caps!(
            CANVAS
                | NODE_SURFACE
                | CONTAINER
                | CALLOUT
                | EMPHASIS
                | CONNECTOR
                | DATA_INK
                | DATA_FILL
                | ELEVATION
                | RADIUS
                | EDGE_STYLE
                | MARKER_STYLE
                | TYPOGRAPHY
        ),
        #[cfg(all(
            feature = "diagram-architecture",
            any(feature = "layout-cytoscape", feature = "layout-shoal-flat")
        ))]
        crate::DiagramFamilyId::ARCHITECTURE => caps!(
            CANVAS
                | NODE_SURFACE
                | CONTAINER
                | CONNECTOR
                | DATA_INK
                | DATA_FILL
                | ELEVATION
                | RADIUS
                | EDGE_STYLE
                | MARKER_STYLE
                | TYPOGRAPHY
        ),
        #[cfg(feature = "diagram-c4")]
        crate::DiagramFamilyId::C4 => caps!(
            CANVAS
                | NODE_SURFACE
                | CONTAINER
                | DATA_INK
                | DATA_FILL
                | CONNECTOR
                | RADIUS
                | EDGE_STYLE
                | MARKER_STYLE
                | TYPOGRAPHY
        ),
        #[cfg(feature = "diagram-block")]
        crate::DiagramFamilyId::BLOCK => caps!(
            CANVAS
                | NODE_SURFACE
                | CONTAINER
                | CONNECTOR
                | DATA_INK
                | DATA_FILL
                | ELEVATION
                | RADIUS
                | EDGE_STYLE
                | MARKER_STYLE
                | TYPOGRAPHY
        ),
        #[cfg(feature = "diagram-event-modeling")]
        crate::DiagramFamilyId::EVENT_MODELING => caps!(
            CANVAS
                | NODE_SURFACE
                | CONTAINER
                | DATA_FILL
                | STATUS_COLORS
                | CONNECTOR
                | RADIUS
                | TYPOGRAPHY
        ),
        #[cfg(feature = "diagram-gantt")]
        crate::DiagramFamilyId::GANTT => caps!(
            CANVAS
                | NODE_SURFACE
                | CONTAINER
                | STATUS_COLORS
                | DATA_FILL
                | CHART_POLISH
                | RADIUS
                | TYPOGRAPHY
        ),
        #[cfg(feature = "diagram-timeline")]
        crate::DiagramFamilyId::TIMELINE => {
            caps!(CANVAS | NODE_SURFACE | CONTAINER | DATA_FILL | CONNECTOR | RADIUS | TYPOGRAPHY)
        }
        #[cfg(feature = "diagram-journey")]
        crate::DiagramFamilyId::JOURNEY => caps!(
            CANVAS | NODE_SURFACE | CONTAINER | DATA_FILL | STATUS_COLORS | RADIUS | TYPOGRAPHY
        ),
        #[cfg(feature = "diagram-info")]
        crate::DiagramFamilyId::INFO => caps!(CANVAS | TYPOGRAPHY),
        #[cfg(feature = "diagram-pie")]
        crate::DiagramFamilyId::PIE => {
            caps!(CANVAS | DATA_FILL | CHART_POLISH | PATTERN_ENCODING | TYPOGRAPHY)
        }
        #[cfg(feature = "diagram-sankey")]
        crate::DiagramFamilyId::SANKEY => caps!(CANVAS | DATA_INK | DATA_FILL | TYPOGRAPHY),
        #[cfg(feature = "diagram-treemap")]
        crate::DiagramFamilyId::TREEMAP => {
            caps!(CANVAS | CONTAINER | DATA_FILL | RADIUS | PATTERN_ENCODING | TYPOGRAPHY)
        }
        #[cfg(feature = "diagram-xychart")]
        crate::DiagramFamilyId::XY_CHART => caps!(
            CANVAS
                | CONNECTOR
                | DATA_INK
                | DATA_FILL
                | CHART_POLISH
                | ELEVATION
                | RADIUS
                | PATTERN_ENCODING
                | TYPOGRAPHY
        ),
        #[cfg(feature = "svg-runtime")]
        _ if crate::family::supports_diagram_type(family.as_str()) => caps!(CANVAS),
        _ => Cap::default(),
    }
}

/// Reports explicitly requested visual treatments that the family does not implement.
pub fn unsupported_features(
    theme: &ResolvedTheme,
    family: crate::DiagramFamilyId,
) -> impl Iterator<Item = &'static str> {
    use crate::DiagramFamilyId;
    use merman_theme_contract::v2::{Elevation, Form, Paint, Texture};

    let caps = family_capabilities(family);
    let uses_chart_settings = matches!(
        family,
        DiagramFamilyId::GANTT
            | DiagramFamilyId::PIE
            | DiagramFamilyId::QUADRANT_CHART
            | DiagramFamilyId::RADAR
            | DiagramFamilyId::WARDLEY
            | DiagramFamilyId::XY_CHART
    );
    let canvas = theme.canvas();
    let theme = theme.family(family.as_str());
    let authored = theme.authored_features();
    let unsupported = |feature| authored.contains(feature) && !caps.contains(feature);
    let defaults = Form::default();
    [
        (!matches!(theme.elevation, Elevation::Flat) && unsupported(Cap::ELEVATION))
            .then_some("This diagram family does not support theme elevation."),
        (theme.data.pattern_encoding && unsupported(Cap::PATTERN_ENCODING))
            .then_some("This diagram family does not support categorical theme patterns."),
        (unsupported(Cap::RADIUS)
            && (theme.form.radius != defaults.radius
                || theme.form.container_radius != defaults.container_radius))
            .then_some("This diagram family does not support theme corner radii."),
        (unsupported(Cap::EDGE_STYLE) && theme.form.edge_style != defaults.edge_style)
            .then_some("This diagram family does not support theme connector styles."),
        (unsupported(Cap::MARKER_STYLE) && theme.form.marker_style != defaults.marker_style)
            .then_some("This diagram family does not support theme marker styles."),
        (uses_chart_settings
            && unsupported(Cap::CHART_POLISH)
            && theme.form.chart != defaults.chart)
            .then_some("This diagram family does not support theme chart styling."),
        (unsupported(Cap::CANVAS)
            && !matches!(&theme.roles.canvas, Paint::Solid(color) if color.channels()[3] == 0)
            && canvas
                .textures
                .iter()
                .any(|texture| !matches!(texture, Texture::None)))
        .then_some("This diagram family does not support theme canvas textures."),
    ]
    .into_iter()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::family::diagram_family_selectors;
    use merman_theme_contract::v2::THEME_FAMILY_IDS;

    #[test]
    fn theme_validation_uses_the_logical_diagram_family_catalog() {
        let catalog = diagram_family_selectors()
            .iter()
            .map(|family| family.logical_family_kind);
        assert!(catalog.eq(THEME_FAMILY_IDS));
    }

    #[test]
    fn inherited_design_treatments_are_optional_for_all_families() {
        let theme = ThemeCompiler::new()
            .compile_json(
                br##"{"schema_version":2,"extends":"studio","seed":{"accent":"#2563EB"}}"##,
                None,
            )
            .unwrap();
        for family in diagram_family_selectors() {
            let family = DiagramFamilyId::from_id(family.logical_family_kind).unwrap();
            assert_eq!(
                unsupported_features(&theme, family).next(),
                None,
                "{family}"
            );
        }
    }

    #[test]
    fn explicit_treatments_are_checked_for_the_appearance_and_family_that_own_them() {
        let compiler = ThemeCompiler::new();
        let document = compiler
            .parse_json(
                br#"{
            "schema_version":2,"extends":"studio",
            "appearances":{"dark":{"elevation":"soft"}},
            "overrides":[{"families":["info"],"appearance":"dark","form":{"radius":12}}]
        }"#,
            )
            .unwrap();
        let light = compiler
            .compile(&document, Some(Appearance::Light))
            .unwrap();
        let dark = compiler.compile(&document, Some(Appearance::Dark)).unwrap();
        let info = DiagramFamilyId::INFO;
        assert_eq!(unsupported_features(&light, info).next(), None);
        assert_eq!(
            unsupported_features(&dark, info).collect::<Vec<_>>(),
            [
                "This diagram family does not support theme elevation.",
                "This diagram family does not support theme corner radii.",
            ]
        );
        assert!(
            !dark
                .family("packet")
                .authored_features()
                .contains(Cap::RADIUS)
        );
    }
}
