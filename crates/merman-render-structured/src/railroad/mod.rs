//! Railroad layout, presentation binding, and SVG emission.

use merman_model::{
    CancelReason, OperationCancelled, OperationPhase, families::railroad::RailroadDiagramModel,
    presentation::PresentationConfig,
};
use merman_render_core::{
    Result,
    resources::{OperationWorkMeter, RenderResourcePolicy},
    text::TextMeasurer,
};
use merman_theme_contract::v2::FamilyTheme;

#[cfg(feature = "native-compact")]
mod compact;
mod layout;
mod model;
mod style;
mod svg;

#[cfg(feature = "native-compact")]
pub use compact::with_railroad_compact_scene;
pub use model::{
    RailroadDiagramLayout, RailroadElementLayout, RailroadPathLayout, RailroadRuleLayout,
};
pub use style::RailroadStyle;
pub use svg::{render_prepared_railroad_svg, render_railroad_svg};

/// Railroad geometry, style, and SVG definitions prepared together from one model.
#[derive(Debug)]
pub struct PreparedRailroadRender {
    layout: RailroadDiagramLayout,
    style: RailroadStyle,
    definitions: Vec<layout::RailroadRenderDefinition>,
    acc_title: Option<String>,
    acc_descr: Option<String>,
}

impl PreparedRailroadRender {
    pub fn layout(&self) -> &RailroadDiagramLayout {
        &self.layout
    }

    pub fn style(&self) -> &RailroadStyle {
        &self.style
    }
}

/// Binds the selected Railroad style before measuring and laying out the rules.
pub fn prepare_railroad_diagram(
    model: &RailroadDiagramModel,
    diagram_type: &str,
    config: &PresentationConfig,
    native: Option<&FamilyTheme>,
    measurer: &dyn TextMeasurer,
) -> Result<(RailroadDiagramLayout, RailroadStyle)> {
    prepare_railroad_diagram_with_work_meter(
        model,
        diagram_type,
        config,
        native,
        measurer,
        &OperationWorkMeter::new(RenderResourcePolicy::default()),
    )
}

/// Prepares Railroad geometry using the caller's operation budget and cancellation control.
pub fn prepare_railroad_diagram_with_work_meter(
    model: &RailroadDiagramModel,
    diagram_type: &str,
    config: &PresentationConfig,
    native: Option<&FamilyTheme>,
    measurer: &dyn TextMeasurer,
    work_meter: &OperationWorkMeter,
) -> Result<(RailroadDiagramLayout, RailroadStyle)> {
    let style = style::resolve_railroad_style(config, native);
    let work = RailroadWork {
        meter: work_meter,
        measurer: Some(measurer),
        phase: OperationPhase::Layout,
    };
    let (layout, _) =
        layout::layout_railroad_diagram_typed(model, diagram_type, &style, &work, false)?;
    Ok((layout, style))
}

/// Prepares a paired layout and SVG render tree using the caller's operation budget.
pub fn prepare_railroad_render_with_work_meter(
    model: &RailroadDiagramModel,
    diagram_type: &str,
    config: &PresentationConfig,
    native: Option<&FamilyTheme>,
    measurer: &dyn TextMeasurer,
    work_meter: &OperationWorkMeter,
) -> Result<PreparedRailroadRender> {
    let style = style::resolve_railroad_style(config, native);
    let work = RailroadWork {
        meter: work_meter,
        measurer: Some(measurer),
        phase: OperationPhase::Layout,
    };
    let (layout, definitions) =
        layout::layout_railroad_diagram_typed(model, diagram_type, &style, &work, true)?;
    Ok(PreparedRailroadRender {
        layout,
        style,
        definitions,
        acc_title: model.acc_title.clone(),
        acc_descr: model.acc_descr.clone(),
    })
}

struct RailroadWork<'a> {
    meter: &'a OperationWorkMeter,
    measurer: Option<&'a dyn TextMeasurer>,
    phase: OperationPhase,
}

impl RailroadWork<'_> {
    fn charge(&self, units: usize) -> Result<()> {
        self.meter.charge_work(units, self.phase)?;
        if self
            .measurer
            .is_some_and(TextMeasurer::cancellation_requested)
        {
            return Err(OperationCancelled {
                phase: self.phase,
                reason: CancelReason::Requested,
            }
            .into());
        }
        Ok(())
    }

    fn measurer(&self) -> &dyn TextMeasurer {
        self.measurer
            .expect("railroad layout requires a text measurer")
    }
}
