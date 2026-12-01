use super::super::{ArchitectureCanonicalEdge, ArchitectureCanonicalSvg};
use super::{
    ArchitectureArrowGeometry, ArchitectureArrowPoints, ArchitectureArrowTransform,
    ArchitectureCaptionPlate, ArchitectureEdgeLabelPlan, EdgeArrows, SvgDiagramId, SvgOutput,
    bounds_from_rect, fmt, write_architecture_edge_id_attr,
};
use crate::architecture::ArchitectureDiagramLayout;
use crate::architecture::metrics::ARCHITECTURE_SHOAL_CAPTION_PADDING;
use base64::Engine as _;
use merman_render_core::resources::OperationWorkMeter;
use merman_render_core::rough_svg::{RoughCenterlineAttribute, RoughRandomness};
use merman_render_core::svg_output::cutout;
use merman_render_core::theme_svg::marker::CanonicalMarkerSpec;
use merman_render_core::xml::escape_attr_into;
use merman_render_core::{Bounds, Error, Result};
use merman_render_core::{LayoutEdge, LayoutPoint, route_paint::CanonicalPaintScratch};
use std::borrow::Cow;

pub(super) struct Shaft<'a> {
    pub(super) edge: &'a LayoutEdge,
    pub(super) painted: ArchitectureCanonicalEdge<'a>,
    endpoints: [&'a str; 2],
}

impl<'a> Shaft<'a> {
    pub(super) fn new(
        geometry: &dyn ArchitectureCanonicalSvg,
        layout: &'a ArchitectureDiagramLayout,
        ordinal: usize,
        work_meter: &merman_render_core::resources::OperationWorkMeter,
        randomness: Option<&RoughRandomness>,
        scratch: &'a mut CanonicalPaintScratch,
    ) -> Result<Self> {
        let edge = layout
            .edges
            .get(ordinal)
            .ok_or_else(|| Error::InvalidModel {
                message: format!("Missing Architecture route edge-{ordinal}"),
            })?;
        let painted = geometry.paint_edge(edge, work_meter, randomness, scratch)?;
        let [source_wire, target_wire] = geometry.junction_wire_ends(&edge.id);
        let endpoints = [
            edge.from_cluster
                .as_deref()
                .filter(|_| !source_wire)
                .unwrap_or(&edge.from),
            edge.to_cluster
                .as_deref()
                .filter(|_| !target_wire)
                .unwrap_or(&edge.to),
        ];
        Ok(Self {
            edge,
            painted,
            endpoints,
        })
    }

    pub(super) fn write(
        &self,
        out: &mut impl SvgOutput,
        diagram_id: SvgDiagramId<'_>,
        ordinal: usize,
        points_json: &mut Vec<u8>,
        points_base64: &mut String,
        clip_id: Option<&str>,
    ) -> Result<()> {
        points_json.clear();
        points_json.reserve(128);
        serde_json::to_writer(&mut *points_json, self.painted.data_points).map_err(|error| {
            Error::InvalidModel {
                message: format!("Could not encode Architecture route: {error}"),
            }
        })?;
        points_base64.clear();
        base64::engine::general_purpose::STANDARD.encode_string(points_json, points_base64);
        out.push_str(r#"<path d=""#);
        escape_attr_into(out, &self.painted.path.d);
        out.push_str(r#"" class="edge" id=""#);
        write_architecture_edge_id_attr(
            out,
            diagram_id,
            "L",
            &self.edge.from,
            &self.edge.to,
            ordinal,
        );
        out.push('"');
        super::super::write_geometry_attrs(out, "edge", &self.edge.id);
        for (side, id) in ["source", "target"].into_iter().zip(self.endpoints) {
            let _ = write!(out, r#" data-{side}=""#);
            escape_attr_into(out, id);
            out.push('"');
        }
        let _ = write!(out, r#" data-points="{points_base64}""#);
        let centerline = self.painted.sketch.as_ref().map(|(d, _)| d.as_str());
        let _ = write!(out, "{}", RoughCenterlineAttribute(centerline));
        if let Some(id) = clip_id {
            cutout::write_reference(out, id);
        }
        out.push_str("/>");
        Ok(())
    }

    pub(super) fn arrows<'points>(
        &self,
        native: Option<CanonicalMarkerSpec>,
        points: Option<&'points ArchitectureArrowPoints>,
    ) -> EdgeArrows<'points> {
        let painted = &self.painted;
        let ends = &painted.marker_points;
        if let Some(spec) = native {
            let native_contact = |size: f64, reference: &LayoutPoint, lead: &LayoutPoint| {
                (size > 0.0)
                    .then(|| spec.at_reference([reference.x, reference.y], [lead.x, lead.y]))
                    .flatten()
            };
            return EdgeArrows::Native(
                spec,
                [
                    native_contact(painted.markers.0.width, &ends[0], &ends[1]),
                    native_contact(painted.markers.1.width, &ends[3], &ends[2]),
                ],
            );
        }
        let contacts = [
            (
                painted.data_points.first(),
                &ends[1],
                painted.markers.0.width,
            ),
            (
                painted.data_points.last(),
                &ends[2],
                painted.markers.1.width,
            ),
        ];
        EdgeArrows::Classic(contacts.map(|(tip, lead, size)| {
            let tip = tip.filter(|_| size > 0.0)?;
            Some(arrow_at(tip, lead, size, points?))
        }))
    }

    pub(super) fn label<'text>(
        &self,
        geometry: &'text dyn ArchitectureCanonicalSvg,
        ordinal: usize,
    ) -> Option<ArchitectureEdgeLabelPlan<'text>> {
        let text = geometry.edge_label(ordinal, self.edge.label.as_ref())?;
        let anchor = text.anchor;
        let (pad_x, pad_y) = ARCHITECTURE_SHOAL_CAPTION_PADDING;
        let rect = kurbo::Rect::new(
            text.bounds.min_x,
            text.bounds.min_y,
            text.bounds.max_x,
            text.bounds.max_y,
        )
        .inflate(pad_x, pad_y);
        Some(ArchitectureEdgeLabelPlan {
            lines: Cow::Borrowed(text.lines),
            bounds: text.bounds,
            dominant_baseline: "middle",
            transform: format!("translate({}, {})", fmt(anchor.x), fmt(anchor.y)),
            backplate: Some(ArchitectureCaptionPlate {
                bounds: rect,
                origin: kurbo::Vec2::new(anchor.x, anchor.y),
            }),
        })
    }
}

pub(super) fn write_shaft_cutouts(
    out: &mut impl SvgOutput,
    diagram_id: SvgDiagramId<'_>,
    ordinal: usize,
    shaft: kurbo::Rect,
    gaps: &[kurbo::Rect],
    work_meter: &OperationWorkMeter,
) -> Result<String> {
    let id = format!("{diagram_id}-architecture-edge-caption-{ordinal}");
    cutout::write_defs(out, &id, shaft, 1.0, gaps, work_meter)?;
    Ok(id)
}

pub(super) fn ink_rect(bounds: &Bounds) -> kurbo::Rect {
    kurbo::Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y)
}

fn arrow_at<'a>(
    tip: &LayoutPoint,
    lead: &LayoutPoint,
    size: f64,
    points: &'a ArchitectureArrowPoints,
) -> ArchitectureArrowGeometry<'a> {
    let half = size / 2.0;
    let (side, x, y) = if lead.x < tip.x {
        ('L', tip.x - size, tip.y - half)
    } else if lead.x > tip.x {
        ('R', tip.x, tip.y - half)
    } else if lead.y < tip.y {
        ('T', tip.x - half, tip.y - size)
    } else {
        ('B', tip.x - half, tip.y)
    };
    ArchitectureArrowGeometry {
        points: points.get(side),
        transform: ArchitectureArrowTransform::Translate { x, y },
        bounds: bounds_from_rect(x, y, size, size),
        classic_port_bounds: None,
    }
}
