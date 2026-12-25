//! Paint ER's axis-tagged Layered routes without a second rectangular clipping pass.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use merman_render_core::{
    Error, LayoutPoint, Result,
    graph_layout::SolvedEdge,
    resources::OperationWorkMeter,
    route_types::Axis,
    svg_edge_parity::{
        layered_route::{self, Curve},
        path_numbers::json_stringify_axis_points_into,
    },
};

pub(super) fn shaft(route: &SolvedEdge, curve: Curve, work: &OperationWorkMeter) -> Result<String> {
    layered_route::path(&route.points, curve, 0.0, 0.0, work)
}

#[derive(Default)]
pub(super) struct AxisPointJson {
    axes: Vec<Axis>,
    json: String,
    number: ryu_js::Buffer,
}

impl AxisPointJson {
    pub(super) fn encode(
        &mut self,
        output: &mut String,
        points: &[LayoutPoint],
        route: &SolvedEdge,
        work: &OperationWorkMeter,
    ) -> Result<()> {
        if points.len() != route.points.len() {
            return Err(Error::invalid_projection(
                "ER Layered",
                "shaft and data points occupy different slots",
            ));
        }
        work.charge_emit_work(points.len())?;
        self.axes.clear();
        self.axes
            .try_reserve(points.len())
            .map_err(|_| Error::layout_allocation_failed("layered"))?;
        self.axes
            .extend(route.points.iter().map(|point| point.axis));
        self.json.clear();
        json_stringify_axis_points_into(&mut self.json, points, &self.axes, &mut self.number);
        work.charge_emit_work(self.json.len())?;
        STANDARD.encode_string(&self.json, output);
        Ok(())
    }
}
