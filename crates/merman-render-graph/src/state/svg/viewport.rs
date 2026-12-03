use super::*;
use kurbo::{Affine, BezPath, ParamCurve as _, Rect, Vec2};
use merman_model::OperationPhase;
use merman_render_core::{
    number_format::canonicalize_number,
    svg_bounds::{svg_emitted_bounds_from_svg, svg_path_bounds_from_d},
    svg_edge_parity::edge_path::outward_marker_contact,
    theme_svg::elevation::DepthFilters,
    theme_svg::marker::CanonicalMarkerSpec,
    theme_svg::viewport::{TitleExtents, ViewportSolver},
};

pub(super) struct StateViewport<'a> {
    #[cfg(feature = "native-compact")]
    pub(super) scene: Option<super::compact::StateScene>,
    painted: Option<ViewportSolver<'a>>,
    work: &'a OperationWorkMeter,
    origin: Vec2,
    depth: usize,
    classic_scan_work: usize,
    classic_scan_bytes: usize,
    charged_classic_scan_work: usize,
    depth_filters: DepthFilters,
}

impl<'a> StateViewport<'a> {
    pub(super) fn new(work: &'a OperationWorkMeter, painted: bool) -> Self {
        Self {
            #[cfg(feature = "native-compact")]
            scene: None,
            painted: painted.then(|| ViewportSolver::new(work)),
            work,
            origin: Vec2::ZERO,
            depth: 0,
            classic_scan_work: 0,
            classic_scan_bytes: 0,
            charged_classic_scan_work: 0,
            depth_filters: DepthFilters::default(),
        }
    }

    pub(super) fn depth_filters_mut(&mut self) -> &mut DepthFilters {
        &mut self.depth_filters
    }

    pub(super) fn is_painted(&self) -> bool {
        self.painted.is_some()
    }

    pub(super) fn emits_svg(&self) -> bool {
        #[cfg(feature = "native-compact")]
        return self.scene.is_none();
        #[cfg(not(feature = "native-compact"))]
        true
    }

    #[cfg(feature = "native-compact")]
    pub(super) fn scene_origin(&mut self) -> Option<(&mut super::compact::StateScene, Vec2)> {
        self.scene.as_mut().map(|scene| (scene, self.origin))
    }

    pub(super) fn enter_root(&mut self, translation: Vec2) -> Vec2 {
        self.depth += 1;
        let parent_origin = self.origin;
        self.origin += translation;
        parent_origin
    }

    pub(super) fn leave_root(&mut self, parent_origin: Vec2, own_bytes: usize) {
        if !self.is_painted() {
            // The legacy scan transforms local geometry through every active State root.
            let work = own_bytes.div_ceil(16).saturating_mul(self.depth);
            self.classic_scan_work = self.classic_scan_work.saturating_add(work);
        }
        self.depth -= 1;
        self.origin = parent_origin;
    }

    pub(super) fn include_rect(&mut self, rect: Rect, stroke_outset: f64) -> Result<()> {
        self.include_world_rect(rect + self.origin, stroke_outset)
    }

    pub(super) fn include_world_rect(&mut self, rect: Rect, stroke_outset: f64) -> Result<()> {
        if let Some(painted) = &mut self.painted
            && (rect.width() != 0.0 || rect.height() != 0.0 || stroke_outset != 0.0)
        {
            painted.include(rect_bounds(rect), stroke_outset)?;
        }
        Ok(())
    }

    pub(super) fn include_path(&mut self, d: &str, offset: Vec2, stroke_width: f64) -> Result<()> {
        if self.is_painted()
            && let Some(rect) = self.measure_path(d)?
        {
            self.include_rect(rect + offset, canonicalize_number(stroke_width) / 2.0)?;
        }
        Ok(())
    }

    fn measure_path(&self, d: &str) -> Result<Option<Rect>> {
        self.work.charge_emit_work(d.len().div_ceil(16))?;
        Ok(svg_path_bounds_from_d(d)
            .filter(|bounds| bounds.min_x != bounds.max_x || bounds.min_y != bounds.max_y)
            .map(|bounds| Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y)))
    }

    pub(super) fn include_rough_pair(
        &mut self,
        fill: &str,
        outline: &str,
        offset: Vec2,
        [fill_stroke_width, outline_stroke_width]: [f64; 2],
    ) -> Result<()> {
        self.include_path(fill, offset, fill_stroke_width)?;
        self.include_path(outline, offset, outline_stroke_width)
    }

    pub(super) fn include_elevation(&mut self, rect: Rect, elevation: &Elevation) -> Result<()> {
        if let Some(painted) = &mut self.painted {
            painted.include_elevation(rect + self.origin, elevation)?;
        }
        Ok(())
    }

    pub(super) fn include_prepared_edge(
        &mut self,
        d: &str,
        stroke_width: f64,
        marker: Option<(Option<CanonicalMarkerSpec>, bool)>,
    ) -> Result<()> {
        let Some(bounds) = self.measure_path(d)? else {
            return Ok(());
        };
        self.include_rect(bounds, stroke_width / 2.0)?;
        let Some((marker, neo)) = marker else {
            return Ok(());
        };

        // The analytic bounds preserve SVG hop arcs. Only the marker's terminal tangent
        // needs the path segments, so meter that query separately.
        self.work.charge_emit_work(d.len().div_ceil(16))?;
        let Ok(path) = BezPath::from_svg(d) else {
            return Ok(());
        };
        let Some(last) = path.segments().last() else {
            return Ok(());
        };
        let (end, direction) = outward_marker_contact(last, false)
            .unwrap_or_else(|| (last.end(), Vec2::new(1.0, 0.0)));
        if let Some(marker) = marker {
            let reference = end + self.origin;
            if let Some(painted) = &mut self.painted {
                painted.include_marker(
                    marker,
                    [reference.x, reference.y],
                    [direction.x, direction.y],
                )?;
            }
        } else {
            let forward = direction.normalize();
            let transform =
                Affine::new([forward.x, forward.y, -forward.y, forward.x, end.x, end.y]);
            self.include_rect(
                transform.transform_rect_bbox(state_referenced_barb_viewport(neo)),
                0.0,
            )?;
        }
        Ok(())
    }

    #[cfg(feature = "layout-grid")]
    pub(super) fn include_grid_labels(&mut self, ctx: &StateRenderCtx<'_>) -> Result<()> {
        use merman_render_core::theme_svg::edge_label_background::backplate_footprint;

        let labels = ctx.label_sidecar.grid_labels();
        self.work.charge_emit_work(labels.len())?;
        for prepared in labels {
            let Some(label) = ctx
                .layout_edges_by_id
                .get(prepared.edge_id.as_ref())
                .and_then(|edge| edge.label.as_ref())
            else {
                continue;
            };
            let anchor = state_svg_offset(label.x, label.y);
            let bounds = state_svg_rect(
                -label.width / 2.0,
                -label.height / 2.0,
                label.width,
                label.height,
            );
            let bounds = ctx
                .style_plan
                .compatibility()
                .native_edge_label_paint
                .map_or(bounds, |paint| backplate_footprint(bounds, paint.mode));
            self.include_rect(bounds + anchor, 0.0)?;
        }
        Ok(())
    }

    pub(super) fn charge_classic_fragment_scan(&mut self, bytes: usize) -> Result<()> {
        if self.is_painted() || bytes == 0 {
            return Ok(());
        }
        let next_bytes = self.classic_scan_bytes.saturating_add(bytes);
        let next_work = next_bytes.div_ceil(16).saturating_mul(self.depth.max(1));
        let delta = next_work.saturating_sub(self.charged_classic_scan_work);
        if delta > 0 {
            self.work.charge_emit_work(delta)?;
        }
        self.classic_scan_bytes = next_bytes;
        self.charged_classic_scan_work = next_work;
        Ok(())
    }

    pub(super) fn finish_incremental_classic_bounds(&self) -> Result<()> {
        let remaining = self
            .classic_scan_work
            .saturating_sub(self.charged_classic_scan_work);
        if remaining > 0 {
            self.work.charge_emit_work(remaining)?;
        }
        self.work.checkpoint(OperationPhase::Emit)?;
        Ok(())
    }

    pub(super) fn classic_geometry_bounds(&self, svg: &str) -> Result<Option<Bounds>> {
        // The compatibility bbox keeps the old treatment of XHTML, rough contours and Dagre's
        // tiny self-loop placeholders. Reserve the fragment walk and its ancestor transforms.
        self.work.charge_emit_work(self.classic_scan_work)?;
        let bounds = svg_emitted_bounds_from_svg(svg);
        self.work.checkpoint(OperationPhase::Emit)?;
        Ok(bounds)
    }

    pub(super) fn finish(
        self,
        layout: &StateDiagramLayout,
        classic_bounds: Option<Bounds>,
        title: Option<TitleExtents>,
        title_top_margin: f64,
    ) -> Result<(Bounds, Option<[f64; 2]>)> {
        let work = self.work;
        let fallback = || -> Result<Bounds> {
            let bounds = state_viewport_bounds_from_layout(layout, work)?;
            Ok(bounds.unwrap_or(Bounds {
                min_x: 0.0,
                min_y: 0.0,
                max_x: 100.0,
                max_y: 100.0,
            }))
        };
        if let Some(mut painted) = self.painted {
            if painted.bounds().is_none() {
                painted.include(fallback()?, 0.0)?;
            }
            let title = title
                .map(|ink| painted.place_title(ink, title_top_margin))
                .transpose()?;
            return Ok((
                painted.into_bounds().expect("state paint or layout bounds"),
                title,
            ));
        }
        let mut bounds = match classic_bounds {
            Some(bounds) => bounds,
            None => fallback()?,
        };
        let title = title.map(|ink| {
            let x = (bounds.min_x + bounds.max_x) / 2.0;
            let y = -title_top_margin;
            bounds.min_x = bounds.min_x.min(x - ink.left);
            bounds.max_x = bounds.max_x.max(x + ink.right);
            bounds.min_y = bounds.min_y.min(y - ink.ascent);
            bounds.max_y = bounds.max_y.max(y + ink.descent);
            [x, y]
        });
        Ok((bounds, title))
    }
}

fn rect_bounds(rect: Rect) -> Bounds {
    Bounds {
        min_x: rect.x0,
        min_y: rect.y0,
        max_x: rect.x1,
        max_y: rect.y1,
    }
}

pub(super) fn state_svg_rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect::from_origin_size(
        (canonicalize_number(x), canonicalize_number(y)),
        (canonicalize_number(width), canonicalize_number(height)),
    )
}

pub(super) fn state_svg_offset(x: f64, y: f64) -> Vec2 {
    Vec2::new(canonicalize_number(x), canonicalize_number(y))
}

pub(super) fn state_paint_stroke_width(raw: &str) -> f64 {
    let raw = raw.trim();
    raw.strip_suffix("px")
        .unwrap_or(raw)
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|width| width.is_finite())
        .unwrap_or(1.0)
        .max(0.0)
}

fn state_viewport_bounds_from_layout(
    layout: &StateDiagramLayout,
    work: &OperationWorkMeter,
) -> Result<Option<Bounds>> {
    fn include_rect(bounds: &mut Option<Bounds>, min_x: f64, min_y: f64, max_x: f64, max_y: f64) {
        let w = (max_x - min_x).abs();
        let h = (max_y - min_y).abs();
        if w < 1e-9 && h < 1e-9 {
            return;
        }

        if let Some(cur) = bounds.as_mut() {
            cur.min_x = cur.min_x.min(min_x);
            cur.min_y = cur.min_y.min(min_y);
            cur.max_x = cur.max_x.max(max_x);
            cur.max_y = cur.max_y.max(max_y);
        } else {
            *bounds = Some(Bounds {
                min_x,
                min_y,
                max_x,
                max_y,
            });
        }
    }

    let mut bounds = layout.bounds.clone();

    work.charge_emit_work(layout.clusters.len())?;
    for c in &layout.clusters {
        let left = c.x - c.width / 2.0;
        let top = c.y - c.height / 2.0;
        include_rect(
            &mut bounds,
            left,
            top,
            left + c.width.max(0.0),
            top + c.height.max(0.0),
        );

        let tl = &c.title_label;
        let left = tl.x - tl.width / 2.0;
        let top = tl.y - tl.height / 2.0;
        include_rect(
            &mut bounds,
            left,
            top,
            left + tl.width.max(0.0),
            top + tl.height.max(0.0),
        );
    }

    if bounds.is_none()
        && layout.nodes.is_empty()
        && layout.edges.is_empty()
        && layout.clusters.is_empty()
    {
        return Ok(Some(Bounds {
            min_x: 0.0,
            min_y: 0.0,
            max_x: 0.0,
            max_y: 0.0,
        }));
    }

    Ok(bounds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_render_core::{
        Error,
        resources::{RenderResourcePolicy, ResourceLimitId},
    };

    #[test]
    fn state_classic_bbox_keeps_translated_geometry_and_charges_the_walk() {
        let fragment = r#"<g transform="translate(4, 5)"><rect width="2" height="3"/></g>"#;
        let policy = RenderResourcePolicy::default();
        let meter = OperationWorkMeter::new(policy);
        let mut viewport = StateViewport::new(&meter, false);
        let parent = viewport.enter_root(Vec2::ZERO);
        viewport.leave_root(parent, fragment.len());
        assert_eq!(
            viewport.classic_geometry_bounds(fragment).unwrap(),
            Some(rect_bounds(Rect::new(4.0, 5.0, 6.0, 8.0)))
        );
        assert!(meter.used() > 1);

        let limited = OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 1)
                .unwrap(),
        );
        let mut viewport = StateViewport::new(&limited, false);
        let parent = viewport.enter_root(Vec2::ZERO);
        viewport.leave_root(parent, fragment.len());
        assert!(matches!(
            viewport.classic_geometry_bounds(fragment),
            Err(Error::ResourceLimitExceeded(_))
        ));
    }

    #[test]
    fn state_rough_path_bounds_are_charged_before_parsing() {
        let meter = OperationWorkMeter::new(
            RenderResourcePolicy::default()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 1)
                .unwrap(),
        );
        let mut viewport = StateViewport::new(&meter, true);
        let error = viewport
            .include_path("M0,0 C0,100 100,100 100,0", Vec2::ZERO, 0.0)
            .unwrap_err();
        assert!(matches!(error, Error::ResourceLimitExceeded(_)));
        assert_eq!(meter.used(), 0);
    }
}
