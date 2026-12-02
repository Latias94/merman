mod geometry;
mod measure;
mod routes;
#[cfg(test)]
mod tests;

use super::ArchitectureGroupThemePlan;
use crate::architecture_metrics::{
    ARCHITECTURE_CREATE_TEXT_DEFAULT_WRAP_WIDTH_PX, ARCHITECTURE_SHOAL_CAPTION_PADDING,
    extend_bounds,
};
use crate::config::config_f64;
use crate::graph_layout::Marker;
use crate::graph_layout::canonical::{CanonicalRoutes, CaptionClearance, RouteContours};
use crate::graph_layout::contour::{ShapePortProfile, shoal_contour};
use crate::graph_layout::ir::{
    Axis, Direction, Endpoint, MeasuredEdge, MeasuredGraph, MeasuredGroup, MeasuredNode, Point,
    Rect, Side, Size, SolvedGroup, TitlePosition,
};
use crate::graph_layout::placement;
use crate::graph_layout::route_paint::RouteStyle;
use crate::layout_frame::GraphPlacement;
use crate::layout_work::OperationLayoutWorkControl;
use crate::model::{
    ArchitectureDiagramLayout, Bounds, LayoutEdge, LayoutLabel, LayoutNode, LayoutPoint,
};
use crate::resources::PreparedTextRetainedReservation;
use crate::{Error, LayoutAdaptation, LayoutExecution, Result};
use kurbo::Insets;
use merman_layout_shoal::{LayoutError, NodeId, PortSideHint, WidthPolicy, grid};
use merman_model::families::architecture::{
    ArchitectureDiagramModel, ArchitectureLayoutDirection, ArchitectureNodeKind,
    ArchitectureNodeModel,
};
use merman_model::presentation::PresentationConfig;
use merman_render_core::graph_layout::contour::Outline;
use merman_render_core::graph_layout::shoal::{
    Constraints, Placement, project_input, project_output,
};
use merman_render_core::svg_css::PreparedCommonCss;
use rustc_hash::FxHashMap;

pub(crate) use measure::ArchitectureShoalText;
use measure::TEXT_CLEARANCE;
use routes::ArchitectureRoutes;

pub(crate) const ROUTE_CORNER_RADIUS: f64 = 10.0;
const ICONLESS_SERVICE_CORNER: f64 = 5.0;

#[derive(Debug)]
pub(crate) struct ArchitectureShoalGeometry {
    pub(crate) routes: ArchitectureRoutes,
    pub(crate) groups: Vec<ArchitectureShoalGroup>,
    pub(crate) service_titles: Vec<Option<ArchitectureShoalTitle>>,
    pub(crate) junction_diameters: Vec<f64>,
    pub(crate) edge_labels: Vec<Option<ArchitectureShoalText>>,
    pub(crate) edge_stroke_outset: f64,
    pub(crate) route_style: RouteStyle,
    _label_storage: PreparedTextRetainedReservation,
}

impl ArchitectureShoalGeometry {
    pub(crate) fn placement(&self) -> &GraphPlacement {
        self.routes.placement()
    }
}

#[derive(Debug)]
pub(crate) struct ArchitectureShoalGroup {
    pub(crate) rect: Rect,
    pub(crate) parent: Option<u32>,
    pub(crate) icon_origin: Option<Point>,
    pub(crate) title: Option<ArchitectureShoalTitle>,
    pub(crate) title_row_widths: Vec<f64>,
    pub(crate) struck_heading: Option<Bounds>,
}

#[derive(Debug)]
pub(crate) struct ArchitectureShoalTitle {
    pub(crate) anchor: Point,
    pub(crate) text: ArchitectureShoalText,
}

#[derive(Clone, Copy, Default)]
struct JunctionShape {
    size: Size,
    radius: f64,
}

impl JunctionShape {
    fn measure(faces: &[(usize, bool); 4], arrow: f64, pitch: f64) -> Self {
        let intervals = |side: Side| {
            let (degree, marked) = faces[side as usize];
            if marked { degree.saturating_sub(1) } else { 0 }
        };
        let across = intervals(Side::Top).max(intervals(Side::Bottom));
        let down = intervals(Side::Left).max(intervals(Side::Right));
        if across == 0 && down == 0 {
            let degree = faces.iter().map(|face| face.0).sum::<usize>();
            return if degree >= 3 || faces.iter().any(|face| face.1) {
                let radius = (arrow * 0.3).min(4.0);
                Self {
                    size: Size {
                        width: 2.0 * radius,
                        height: 2.0 * radius,
                    },
                    radius,
                }
            } else {
                Self::default()
            };
        }

        const THICKNESS: f64 = 8.0;
        const MAX_LENGTH: f64 = 56.0;
        const MAX_TWO_AXIS_SIZE: f64 = 24.0;
        // Reserve straight faces for the markers and keep a junction compact even
        // when contacts share several faces. Dense faces can compress their pitch.
        let limit = if across > 0 && down > 0 {
            MAX_TWO_AXIS_SIZE
        } else {
            MAX_LENGTH
        };
        let extent = |intervals| (THICKNESS + intervals as f64 * pitch).min(limit);
        Self {
            size: Size {
                width: extent(across),
                height: extent(down),
            },
            radius: THICKNESS / 2.0,
        }
    }

    fn profile(self) -> ShapePortProfile {
        ShapePortProfile::rounded_rectangle(
            self.size.width,
            self.size.height,
            self.radius,
            self.radius,
        )
    }
}

struct Header {
    title: Option<ArchitectureShoalText>,
    row_widths: Vec<f64>,
    icon_size: Option<f64>,
    size: Option<Size>,
}

impl Header {
    fn new(title: Option<(ArchitectureShoalText, Vec<f64>)>, icon_size: Option<f64>) -> Self {
        let (title, row_widths) = title.map_or_else(
            || (None, Vec::new()),
            |(title, widths)| (Some(title), widths),
        );
        let size = (title.is_some() || icon_size.is_some()).then(|| {
            let text = title
                .as_ref()
                .map_or(Size::default(), ArchitectureShoalText::size);
            let icon = icon_size.unwrap_or(0.0);
            let gap = if title.is_some() && icon_size.is_some() {
                TEXT_CLEARANCE
            } else {
                0.0
            };
            Size {
                width: text.width + icon + gap,
                height: text.height.max(icon),
            }
        });
        Self {
            title,
            row_widths,
            icon_size,
            size,
        }
    }

    fn place(self, group: &SolvedGroup, clearance: f64) -> ArchitectureShoalGroup {
        let mut icon_origin = None;
        let mut title = None;
        let mut struck_heading = None;
        if let Some(heading) = &group.title {
            let left = heading.x - heading.width / 2.0;
            if group.title_struck {
                let bounds = Bounds {
                    min_x: (left - TEXT_CLEARANCE).max(group.rect.x),
                    max_x: (left + heading.width + TEXT_CLEARANCE)
                        .min(group.rect.x + group.rect.width),
                    min_y: (heading.y - heading.height / 2.0 - clearance).max(group.rect.y),
                    max_y: (heading.y + heading.height / 2.0 + clearance)
                        .min(group.rect.y + group.rect.height),
                };
                struck_heading =
                    (bounds.min_x < bounds.max_x && bounds.min_y < bounds.max_y).then_some(bounds);
            }
            icon_origin = self.icon_size.map(|size| Point {
                x: left,
                y: heading.y - size / 2.0,
            });
            title = self.title.map(|text| {
                let label = LayoutLabel {
                    x: left + heading.width - text.size().width / 2.0,
                    y: heading.y,
                    width: text.size().width,
                    height: text.size().height,
                };
                ArchitectureShoalTitle {
                    anchor: text.centered_at(&label),
                    text,
                }
            });
        }
        ArchitectureShoalGroup {
            rect: group.rect,
            parent: group.parent,
            icon_origin,
            title,
            title_row_widths: self.row_widths,
            struck_heading,
        }
    }
}

fn invalid(message: String) -> Error {
    Error::InvalidModel { message }
}

fn sequence(index: usize, work: &OperationLayoutWorkControl) -> Result<u32> {
    u32::try_from(index).map_err(|_| work.record_arithmetic_overflow().into())
}

fn side(direction: char) -> Result<Side> {
    match direction {
        'T' => Ok(Side::Top),
        'R' => Ok(Side::Right),
        'B' => Ok(Side::Bottom),
        'L' => Ok(Side::Left),
        _ => Err(invalid(format!(
            "Unknown Architecture port side `{direction}`"
        ))),
    }
}

fn group_id(groups: &FxHashMap<&str, u32>, parent: Option<&str>) -> Result<Option<u32>> {
    parent
        .map(|id| {
            groups
                .get(id)
                .copied()
                .ok_or_else(|| invalid(format!("Unknown Architecture group `{id}`")))
        })
        .transpose()
}

fn endpoint(parents: &[Option<u32>], node: u32, is_group: Option<bool>) -> Endpoint {
    match (is_group, parents[node as usize]) {
        (Some(true), Some(group)) => Endpoint::Group(group),
        // The parser also accepts a group annotation on an ungrouped service.
        _ => Endpoint::Node(node),
    }
}

fn translate_bounds(rect: Rect) -> Bounds {
    Bounds {
        min_x: rect.x,
        min_y: rect.y,
        max_x: rect.x + rect.width,
        max_y: rect.y + rect.height,
    }
}

fn spacing(config: &PresentationConfig, path: &str, key: &str, default: f64) -> f64 {
    if !config.explicit_config_owns_path(path) {
        return default;
    }
    config_f64(config, &["architecture", key])
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or(default)
}

fn node_index(indices: &FxHashMap<&str, u32>, id: &str) -> Result<u32> {
    indices
        .get(id)
        .copied()
        .ok_or_else(|| invalid(format!("Unknown Architecture node `{id}`")))
}

#[derive(Clone, Copy)]
struct GridSizing {
    icon: f64,
    group_padding: f64,
    rank_spacing: f64,
    node_spacing: f64,
}

fn node_center(rect: Rect, node: &MeasuredNode) -> Point {
    Point {
        x: rect.x + rect.width / 2.0,
        y: rect.y + node.anchor_y.unwrap_or(rect.height / 2.0),
    }
}

fn has_iconless_outline(node: &ArchitectureNodeModel) -> bool {
    node.icon.is_none() && node.icon_text.as_deref().is_none_or(str::is_empty)
}

pub(crate) fn layout_architecture_shoal(
    model: &ArchitectureDiagramModel,
    config: &PresentationConfig,
    group_theme: &ArchitectureGroupThemePlan,
    execution: &LayoutExecution<'_>,
) -> Result<(ArchitectureDiagramLayout, ArchitectureShoalGeometry)> {
    OperationLayoutWorkControl::scope(execution.work_meter(), |work| {
        let binding = group_theme.typography_theme().css_binding();
        let native = group_theme.native_style();
        let (padding, separation) = native.map_or((1.0, 1.0), |style| style.density.scales());
        let sizing = |icon: f64, tight| {
            let group_padding =
                if native.is_some() && !config.explicit_config_owns_path("architecture.padding") {
                    (if tight { 12.0 } else { 20.0 }) * padding
                } else {
                    binding.padding_px
                };
            let (rank_default, node_default) = match (native.is_some(), tight) {
                (true, true) => (26.0 / icon, 26.0),
                (true, false) => (0.65, 40.0),
                (false, _) => (1.05, 64.0),
            };
            // These config values are spring parameters in FCoSE. Grid uses them as gaps.
            let rank_spacing = spacing(
                config,
                "architecture.idealEdgeLengthMultiplier",
                "idealEdgeLengthMultiplier",
                rank_default * separation,
            ) * icon;
            GridSizing {
                icon,
                group_padding,
                rank_spacing: if native.is_some() {
                    rank_spacing
                } else {
                    rank_spacing.max(icon / 3.0 + 4.0 * TEXT_CLEARANCE)
                },
                node_spacing: spacing(
                    config,
                    "architecture.nodeSeparation",
                    "nodeSeparation",
                    node_default * separation,
                ),
            }
        };
        let base = sizing(binding.icon_size_px, false);
        let fit_width = (execution.adaptation == LayoutAdaptation::FitWidth).then(|| {
            // The root SVG adds the resolved theme's canvas padding outside the diagram padding.
            let canvas = execution
                .family
                .session()
                .native_theme()
                .map_or(0.0, |theme| theme.resolved().canvas().padding_px);
            (execution.container_width - 2.0 * (binding.shoal_viewport_padding_px() + canvas))
                .max(1.0)
        });
        let shrink_icons = if native.is_some()
            && fit_width.is_some()
            && !config.explicit_config_owns_path("architecture.iconSize")
        {
            work.charge_adapter(model.nodes.len())?;
            model
                .nodes
                .iter()
                .any(|node| node.node_type == ArchitectureNodeKind::Service)
        } else {
            false
        };
        let mut attempt = |sizing, width, unfolded| {
            layout_architecture_shoal_with_work(
                model,
                group_theme,
                execution,
                sizing,
                width,
                unfolded,
                work,
            )
        };

        if let (Some(native), Some(width)) = (native, fit_width) {
            let fits = |sizing: GridSizing| {
                let group_stroke = binding.group_stroke_outset();
                let (outer_stroke, group_outsets) = if model.edges.is_empty() {
                    (0.0, [group_stroke; 2])
                } else {
                    (binding.edge_stroke_outset().max(group_stroke), [0.0; 2])
                };
                GridWidth {
                    painted: width,
                    outer_stroke,
                    routed_edge_stroke: 0.0,
                    group_outsets,
                    service_ink: native.service_horizontal_ink(sizing.icon),
                    iconless_only: false,
                }
            };
            if let Some(output) = attempt(base, Some(fits(base)), GridTrial::Natural)? {
                return Ok(output);
            }

            let tight = sizing(base.icon, true);
            if let Some(output) = attempt(tight, Some(fits(tight)), GridTrial::Unfolded)? {
                return Ok(output);
            }
            let mut fallback = tight;
            if shrink_icons {
                for icon in [56.0, 48.0] {
                    if icon < fallback.icon {
                        fallback = sizing(icon, true);
                        if let Some(output) =
                            attempt(fallback, Some(fits(fallback)), GridTrial::Unfolded)?
                        {
                            return Ok(output);
                        }
                    }
                }
            }
            if fallback.icon < tight.icon
                && let Some(output) = attempt(tight, Some(fits(tight)), GridTrial::FitFold)?
            {
                return Ok(output);
            }
            return attempt(fallback, Some(fits(fallback)), GridTrial::Fold)
                .map(|result| result.expect("folding returns the best available grid"));
        }
        attempt(
            base,
            fit_width.map(|painted| {
                GridWidth::legacy(
                    painted,
                    base.icon,
                    binding.group_stroke_outset(),
                    binding.edge_stroke_outset(),
                    config,
                )
            }),
            GridTrial::Fold,
        )
        .map(|result| result.expect("folding returns the best available grid"))
    })
}

#[derive(Clone, Copy)]
struct GridWidth {
    painted: f64,
    outer_stroke: f64,
    routed_edge_stroke: f64,
    group_outsets: [f64; 2],
    service_ink: [f64; 2],
    iconless_only: bool,
}

impl GridWidth {
    fn legacy(
        painted: f64,
        icon: f64,
        group_stroke: f64,
        edge_stroke: f64,
        config: &PresentationConfig,
    ) -> Self {
        let neo = config.get_str("look") == Some("neo")
            || (!config.explicit_config_owns_path("look")
                && matches!(config.get_str("theme"), Some("neo" | "neo-dark")));
        let (group_outsets, service_ink) = if neo {
            let [left, _, right, _] = PreparedCommonCss::new(config, None).neo_shadow_outsets();
            (
                [group_stroke + left, group_stroke + right],
                [-0.5 - left, icon + 0.5 + right],
            )
        } else {
            // Classic uses the group stroke for its iconless service path as well.
            (
                [group_stroke; 2],
                [
                    (icon - ICONLESS_SERVICE_CORNER).min(0.0) - group_stroke,
                    icon.max(ICONLESS_SERVICE_CORNER) + group_stroke,
                ],
            )
        };
        Self {
            painted,
            outer_stroke: 0.0,
            routed_edge_stroke: edge_stroke,
            group_outsets,
            service_ink,
            iconless_only: !neo,
        }
    }

    fn fits(
        self,
        model: &ArchitectureDiagramModel,
        geometry: &merman_layout_shoal::LayoutGeometry,
        icon: f64,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        if geometry.bounds.width + self.outer_stroke + self.outer_stroke > self.painted {
            return Ok(false);
        }
        work.charge_adapter(work.checked_add(model.nodes.len(), model.groups.len())?)?;
        if self.routed_edge_stroke > 0.0 {
            for edge in &geometry.edges {
                work.charge_adapter(work.checked_add(edge.points.len(), 1)?)?;
            }
        }
        Ok(self.painted_width(model, geometry, icon) <= self.painted)
    }

    fn painted_width(
        self,
        model: &ArchitectureDiagramModel,
        geometry: &merman_layout_shoal::LayoutGeometry,
        icon: f64,
    ) -> f64 {
        let mut left = -self.outer_stroke;
        let mut right = geometry.bounds.width + self.outer_stroke;
        if self.routed_edge_stroke > 0.0 {
            for point in geometry.edges.iter().flat_map(|edge| &edge.points) {
                left = left.min(point.x - self.routed_edge_stroke);
                right = right.max(point.x + self.routed_edge_stroke);
            }
        }
        if self.group_outsets != [0.0; 2] {
            for group in &geometry.groups {
                let rect = group.rect;
                left = left.min(rect.x - self.group_outsets[0]);
                right = right.max(rect.x + rect.width + self.group_outsets[1]);
            }
        }
        for (node, rect) in model.nodes.iter().zip(&geometry.nodes) {
            if node.node_type == ArchitectureNodeKind::Service
                && (!self.iconless_only || has_iconless_outline(node))
            {
                let x = rect.x + (rect.width - icon) / 2.0;
                left = left.min(x + self.service_ink[0]);
                right = right.max(x + self.service_ink[1]);
            }
        }
        right - left
    }
}

#[derive(Clone, Copy, PartialEq)]
enum GridTrial {
    Natural,
    Unfolded,
    FitFold,
    Fold,
}

fn layout_architecture_shoal_with_work(
    model: &ArchitectureDiagramModel,
    group_theme: &ArchitectureGroupThemePlan,
    execution: &LayoutExecution<'_>,
    sizing: GridSizing,
    width: Option<GridWidth>,
    trial: GridTrial,
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<(ArchitectureDiagramLayout, ArchitectureShoalGeometry)>> {
    let n = model.nodes.len();
    let g = model.groups.len();
    let m = model.edges.len();
    work.charge_adapter(work.checked_add(work.checked_add(n, g)?, m)?)?;
    let typography = group_theme.typography_theme();
    let native = group_theme.native_style();
    let binding = typography.css_binding();
    let style = typography.svg_text_style();
    let measurer = execution.text_measurer();
    let GridSizing {
        icon,
        group_padding,
        node_spacing,
        rank_spacing,
    } = sizing;
    let arrow = icon / 6.0;
    let native_marker =
        native.and_then(|style| binding.arrow_marker_for_icon(style.marker_style, icon));
    let route_style = native.map_or(RouteStyle::Step, |style| {
        RouteStyle::from_theme(style.edge_style())
    });
    let edge_stroke_outset = binding.edge_stroke_outset();
    let marker_port_width = arrow + 2.0 * edge_stroke_outset.max(1.0);
    let terminal_marker = native_marker.map_or(
        Marker {
            trim: arrow,
            depth: 0.0,
            width: arrow,
        },
        |spec| spec.routing(),
    );
    let marker = |enabled| {
        if enabled == Some(true) {
            terminal_marker
        } else {
            Default::default()
        }
    };
    // The deterministic measurer can supply a neutral middle baseline. Leave half an em for
    // differences in the browser's x-height and keep the visible shaft outside that allowance.
    let label_clearance = (style.font_size / 2.0 + edge_stroke_outset).max(TEXT_CLEARANCE);
    let wrap = ARCHITECTURE_CREATE_TEXT_DEFAULT_WRAP_WIDTH_PX;
    let group_icon_size = if native.is_some() {
        binding.native_shoal_group_icon_size_px()
    } else {
        binding.padding_px * 0.75
    };

    let mut node_indices = work.try_hash_map(n)?;
    let mut group_indices = work.try_hash_map(g)?;
    for (index, node) in model.nodes.iter().enumerate() {
        work.charge_adapter(node.id.len())?;
        if node_indices
            .insert(node.id.as_str(), sequence(index, work)?)
            .is_some()
        {
            return Err(invalid(format!(
                "Duplicate Architecture node `{}`",
                node.id
            )));
        }
    }
    for (index, group) in model.groups.iter().enumerate() {
        work.charge_adapter(group.id.len())?;
        if node_indices.contains_key(group.id.as_str())
            || group_indices
                .insert(group.id.as_str(), sequence(index, work)?)
                .is_some()
        {
            return Err(invalid(format!(
                "Duplicate Architecture group `{}`",
                group.id
            )));
        }
    }
    let mut parents = work.try_vec_with_capacity(n)?;
    for node in &model.nodes {
        work.charge_adapter(node.in_group.as_deref().map_or(0, str::len))?;
        parents.push(group_id(&group_indices, node.in_group.as_deref())?);
    }

    let mut headers = work.try_vec_with_capacity(g)?;
    let mut groups = work.try_vec_with_capacity(g)?;
    for (index, group) in model.groups.iter().enumerate() {
        work.charge_adapter(group.in_group.as_deref().map_or(0, str::len))?;
        let title =
            ArchitectureShoalText::start(group.title.as_deref(), wrap, measurer, &style, work)?;
        let icon_size = group
            .icon
            .as_deref()
            .is_some_and(|name| !name.trim().is_empty() && group_icon_size > 0.0)
            .then_some(group_icon_size);
        let header = Header::new(title, icon_size);
        groups.push(MeasuredGroup {
            seq: sequence(index, work)?,
            parent: group_id(&group_indices, group.in_group.as_deref())?,
            direction: None,
            padding: Insets::uniform(group_padding),
            min_size: Size {
                width: icon,
                height: icon,
            },
            title: header.size,
            title_position: TitlePosition::TopAuto,
        });
        headers.push(header);
    }

    let mut alignments = Vec::new();
    for hint in &model.layout_hints {
        let axis = match hint.direction {
            ArchitectureLayoutDirection::Row => Axis::Horizontal,
            ArchitectureLayoutDirection::Column => Axis::Vertical,
        };
        let mut previous = None;
        for member in &hint.members {
            work.charge_adapter(work.checked_add(member.len(), 1)?)?;
            let next = NodeId(node_index(&node_indices, member)?);
            if let Some(first) = previous {
                work.try_reserve_vec(&mut alignments, 1)?;
                alignments.push(grid::Alignment { first, next, axis });
            }
            previous = Some(next);
        }
    }

    let mut edges = work.try_vec_with_capacity(m)?;
    let mut group_ports = None;
    let mut sides = work.try_vec_with_capacity(m)?;
    let mut edge_labels = work.try_vec_with_capacity(m)?;
    let mut bottom_degree = work.try_filled(n, 0usize)?;
    let mut has_top_port = work.try_filled(n, false)?;
    let mut has_bottom_marker = work.try_filled(n, false)?;
    let face_index = |side: Side| side as usize;
    let mut junction_faces = work.try_filled(n, [(0usize, false); 4])?;
    for edge in &model.edges {
        work.charge_adapter(work.checked_add(edge.lhs_id.len(), edge.rhs_id.len())?)?;
        let lhs = node_index(&node_indices, &edge.lhs_id)?;
        let rhs = node_index(&node_indices, &edge.rhs_id)?;
        let source = endpoint(&parents, lhs, edge.lhs_group);
        let target = endpoint(&parents, rhs, edge.rhs_group);
        let group_anchor = |endpoint, node: u32| {
            matches!(endpoint, Endpoint::Group(_)).then(|| {
                if model.nodes[node as usize].node_type == ArchitectureNodeKind::Junction {
                    grid::GroupPortAnchor::Junction(NodeId(node))
                } else {
                    grid::GroupPortAnchor::Service(NodeId(node))
                }
            })
        };
        let anchors = [group_anchor(source, lhs), group_anchor(target, rhs)];
        if group_ports.is_none() && anchors.iter().any(Option::is_some) {
            work.charge_adapter(m)?;
            let mut ports = work.try_vec_with_capacity(m)?;
            ports.resize(edges.len(), [None; 2]);
            group_ports = Some(ports);
        }
        if let Some(ports) = &mut group_ports {
            ports.push(anchors);
        }
        let pair = (side(edge.lhs_dir)?, side(edge.rhs_dir)?);
        for (end, port, arrow) in [
            (source, pair.0, edge.lhs_into),
            (target, pair.1, edge.rhs_into),
        ] {
            if let Endpoint::Node(id) = end {
                let index = id as usize;
                match port {
                    Side::Top => has_top_port[index] = true,
                    Side::Bottom => {
                        bottom_degree[index] += 1;
                        has_bottom_marker[index] |= arrow == Some(true);
                    }
                    Side::Left | Side::Right => {}
                }
                if model.nodes[index].node_type == ArchitectureNodeKind::Junction {
                    let (degree, marked) = &mut junction_faces[index][face_index(port)];
                    *degree += 1;
                    *marked |= arrow == Some(true);
                }
            }
        }
        sides.push(pair);
        let text =
            ArchitectureShoalText::centered(edge.title.as_deref(), wrap, measurer, &style, work)?;
        let label = text.as_ref().map(|text| {
            let size = text.size();
            let (pad_x, pad_y) = ARCHITECTURE_SHOAL_CAPTION_PADDING;
            // Measure the painted backplate. The grid adds its seating clearance.
            Size {
                width: size.width + 2.0 * pad_x,
                height: size.height + 2.0 * pad_y,
            }
        });
        edge_labels.push(text);
        edges.push(MeasuredEdge {
            source,
            target,
            min_rank_span: 1,
            weight: 1.0,
            label,
            start_label: None,
            end_label: None,
            start_marker: marker(edge.lhs_into),
            end_marker: marker(edge.rhs_into),
        });
    }

    let mut nodes = work.try_vec_with_capacity(n)?;
    let mut profiles = work.try_vec_with_capacity(n)?;
    let mut titles = work.try_vec_with_capacity(n)?;
    let mut junctions = Vec::new();
    let mut bottom_pitch = work.try_filled(n, None)?;
    let mut bottom_ordinal = work.try_filled(n, 0)?;
    let junction_pitch = merman_layout_shoal::Spacing::default()
        .port_pitch
        .max(marker_port_width);
    let mut junction_shapes = work.try_vec_with_capacity(n)?;
    junction_shapes.extend(
        junction_faces
            .iter()
            .map(|faces| JunctionShape::measure(faces, arrow, junction_pitch)),
    );
    for (index, node) in model.nodes.iter().enumerate() {
        work.charge_adapter(1)?;
        let junction = node.node_type == ArchitectureNodeKind::Junction;
        let seq = sequence(index, work)?;
        if junction {
            work.try_reserve_vec(&mut junctions, 1)?;
            junctions.push(NodeId(seq));
        }
        let radius = native.map_or_else(
            || {
                if has_iconless_outline(node) {
                    ICONLESS_SERVICE_CORNER
                } else {
                    0.0
                }
            },
            |style| style.radius,
        );
        let shape = junction_shapes[index];
        let profile = if junction {
            shape.profile()
        } else {
            ShapePortProfile::rounded_rectangle(icon, icon, radius, radius)
        };
        let vertical_port_span = profile.port_span(Side::Top);
        let horizontal_port_span = profile.port_span(Side::Left);
        let title = if junction {
            None
        } else {
            ArchitectureShoalText::centered(
                node.title.as_deref(),
                icon * 1.5,
                measurer,
                &style,
                work,
            )?
        };
        let half = icon / 2.0;
        let [mut w, mut above, mut below] = if junction {
            let h = shape.size.height / 2.0;
            [shape.size.width / 2.0, h, h]
        } else {
            [half; 3]
        };
        let title = title.map(|text| {
            let anchor = if bottom_degree[index] == 0 {
                Point { x: 0.0, y: half }
            } else {
                let intervals = (bottom_degree[index] - 1) as f64;
                let pitch = (arrow + TEXT_CLEARANCE).min(vertical_port_span / intervals.max(1.0));
                bottom_pitch[index] = Some(pitch);
                if bottom_degree[index] == 1 && !has_top_port[index] {
                    // A single bottom stem can leave the title centered above the icon.
                    Point {
                        x: 0.0,
                        y: -half - TEXT_CLEARANCE - text.bounds.max_y,
                    }
                } else {
                    let half_terminal = if has_bottom_marker[index] || bottom_degree[index] > 1 {
                        (arrow / 2.0).max(edge_stroke_outset)
                    } else {
                        edge_stroke_outset
                    };
                    let left = pitch * intervals / 2.0 + half_terminal + TEXT_CLEARANCE;
                    Point {
                        x: (left - text.bounds.min_x).max(0.0),
                        y: half,
                    }
                }
            };
            let ink = text.bounds_at(anchor);
            w = w.max(ink.min_x.abs().max(ink.max_x.abs()) + TEXT_CLEARANCE);
            above = above.max(TEXT_CLEARANCE - ink.min_y);
            below = below.max(ink.max_y + TEXT_CLEARANCE);
            ArchitectureShoalTitle { anchor, text }
        });
        titles.push(title);
        let size = Size {
            width: 2.0 * w,
            height: above + below,
        };
        // Canonical contact projection is relative to the measured box midpoint. Translate the
        // painted outline so it still uses the same icon center as the grid's port anchor.
        let offset_y = above - size.height / 2.0;
        let profile = if offset_y == 0.0 {
            profile
        } else {
            ShapePortProfile::new(
                Outline::rect_at((0.0, offset_y), icon, icon, radius, radius),
                vertical_port_span,
                horizontal_port_span,
            )
        };
        let contour = shoal_contour(&profile, size);
        profiles.push(profile);
        nodes.push(MeasuredNode {
            size,
            contour,
            seq,
            parent: parents[index],
            port_span: Some(horizontal_port_span),
            perpendicular_port_span: Some(vertical_port_span),
            anchor_y: Some(above),
        });
    }
    let mut ports = work.try_vec_with_capacity(m)?;
    for (edge, (lhs, rhs)) in edges.iter().zip(sides) {
        let mut port = |endpoint, side| {
            if let Endpoint::Node(id) = endpoint {
                let index = id as usize;
                if model.nodes[index].node_type == ArchitectureNodeKind::Junction {
                    let (degree, marked) = junction_faces[index][face_index(side)];
                    return if marked && degree > 1 {
                        PortSideHint::Side(side)
                    } else {
                        PortSideHint::FixedOffset { side, offset: 0.0 }
                    };
                }
                if side == Side::Bottom
                    && let Some(pitch) = bottom_pitch[index]
                {
                    let offset = pitch
                        * (bottom_ordinal[index] as f64 - (bottom_degree[index] - 1) as f64 / 2.0);
                    bottom_ordinal[index] += 1;
                    return PortSideHint::FixedOffset { side, offset };
                }
            }
            PortSideHint::Side(side)
        };
        ports.push((port(edge.source, lhs), port(edge.target, rhs)));
    }
    let graph = MeasuredGraph {
        direction: Direction::Right,
        routing: route_style.routing_style(),
        node_spacing,
        rank_spacing,
        component_spacing: node_spacing,
        inherit_crossed_group_direction: false,
        nodes,
        groups,
        edges,
    };
    let node_ids = || model.nodes.iter().map(|node| node.id.as_str());
    let group_ids = || model.groups.iter().map(|group| group.id.as_str());
    let hints = placement::previous_order_hints(&graph, node_ids(), group_ids(), execution, work)?;
    let input = Placement {
        width: if trial != GridTrial::Natural
            && let Some(width) = width
        {
            WidthPolicy::FitWidth {
                max_width: width.painted,
                allow_turn: false,
                turn_breakpoint: 0.0,
                fold_wide_ranks: false,
            }
        } else {
            WidthPolicy::Natural
        },
        capture_ranks: execution.capture_shoal_frame,
        hints: &hints,
        constraints: Constraints {
            edge_ports: &ports,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut options = input.options_for(&graph);
    // Leave room for the marker lead and visible node clearance when using narrow gaps.
    options.spacing.edge = if m == 0 {
        8.5
    } else {
        (2.0 * edge_stroke_outset).max(8.5)
    };
    options.spacing.end_label_across = label_clearance;
    let mut measured = project_input(&graph, &input, work)?;
    for edge in &mut measured.edges {
        work.charge_adapter(1)?;
        for marker in [&mut edge.start_marker, &mut edge.end_marker] {
            if marker.width > 0.0 {
                marker.width = marker_port_width;
            }
        }
    }
    let hints = grid::PlacementHints {
        alignments: &alignments,
        junctions: &junctions,
    };
    let anchors = group_ports.as_deref().unwrap_or_default();
    let allow_folds = matches!(trial, GridTrial::FitFold | GridTrial::Fold);
    let output = crate::layout_work::measure_layout_solve!(if trial != GridTrial::Natural
        && let Some(width) = width
    {
        grid::layout_with_painted_width(
            &measured,
            hints,
            anchors,
            &options,
            allow_folds,
            |geometry| width.painted_width(model, geometry, icon),
            work,
        )
    } else if allow_folds {
        grid::layout_with_group_port_anchors(&measured, hints, anchors, &options, work)
    } else {
        grid::layout_unfolded_with_group_port_anchors(&measured, hints, anchors, &options, work)
    });
    let grid::GroupPortLayout {
        geometry,
        junction_wires,
    } = match output {
        Ok(output) => output,
        Err(LayoutError::Unroutable(_)) if trial != GridTrial::Fold => return Ok(None),
        Err(error) => return Err(work.map_shoal_error(error)),
    };
    // The grid already uses this painted width to select the final best-effort fold.
    // Earlier trials still need to signal whether another sizing or folding pass is needed.
    if trial != GridTrial::Fold
        && let Some(width) = width
        && !width.fits(model, &geometry, icon, work)?
    {
        return Ok(None);
    }
    let mut solved = project_output(&graph, geometry, work)?;
    work.charge_adapter(solved.nodes.len())?;
    let body_size = |index: usize| {
        if model.nodes[index].node_type == ArchitectureNodeKind::Junction {
            junction_shapes[index].size
        } else {
            Size {
                width: icon,
                height: icon,
            }
        }
    };
    let mut painted_nodes = work.try_vec_with_capacity(solved.nodes.len())?;
    painted_nodes.extend(solved.nodes.iter().zip(&titles).enumerate().map(
        |(index, (&body, title))| {
            let center = node_center(body, &graph.nodes[index]);
            geometry::node_ink(center, title.as_ref(), body_size(index))
        },
    ));
    let group_radius = native.map_or(0.0, |style| style.group_radius);
    geometry::flatten_top_corridors(
        &graph,
        &mut solved,
        &painted_nodes,
        (&profiles, group_radius),
        (style.font_size, edge_stroke_outset),
        &junction_wires,
        work,
    )?;
    // Reserve enough space for a shaft, its marker, and the painted corners at a scope border.
    let route_outset = edge_stroke_outset + arrow.max(10.0).max(group_radius);
    geometry::compact_empty_groups(
        &graph,
        &mut solved,
        &junction_wires,
        node_spacing,
        route_outset,
        work,
    )?;
    geometry::seat_group_titles(
        &graph,
        &mut solved,
        (&profiles, group_radius),
        (label_clearance, route_style),
        &junction_wires,
        work,
    )?;
    let placement =
        placement::placement_for_solved(&graph, &solved, node_ids(), group_ids(), execution, work)?;

    let mut layout = ArchitectureDiagramLayout {
        nodes: work.try_vec_with_capacity(work.checked_add(n, g)?)?,
        edges: work.try_vec_with_capacity(m)?,
        cytoscape_service_bounds: Vec::new(),
        fcose_compound_bounds: Vec::new(),
        bounds: None,
    };
    let mut retained = 0usize;
    for (index, ((node, &rect), title)) in model
        .nodes
        .iter()
        .zip(&solved.nodes)
        .zip(&mut titles)
        .enumerate()
    {
        work.charge_adapter(node.id.len())?;
        let center = node_center(rect, &graph.nodes[index]);
        if let Some(title) = title {
            title.anchor.x += center.x;
            title.anchor.y += center.y;
            retained = work.checked_add(retained, title.text.checked_retained_bytes(work)?)?;
        }
        let size = body_size(index);
        layout.nodes.push(LayoutNode {
            id: node.id.clone(),
            x: center.x - size.width / 2.0,
            y: center.y - size.height / 2.0,
            width: size.width,
            height: size.height,
            is_cluster: false,
            label_width: title.as_ref().map(|title| title.text.size().width),
            label_height: title.as_ref().map(|title| title.text.size().height),
        });
        extend_bounds(&mut layout.bounds, translate_bounds(rect));
    }
    let mut groups = work.try_vec_with_capacity(g)?;
    for ((model, header), solved) in model.groups.iter().zip(headers).zip(&solved.groups) {
        work.charge_adapter(model.id.len())?;
        let group = header.place(solved, label_clearance);
        if let Some(title) = &group.title {
            retained = work.checked_add(retained, title.text.checked_retained_bytes(work)?)?;
        }
        retained = work.checked_add(
            retained,
            work.checked_mul(group.title_row_widths.capacity(), size_of::<f64>())?,
        )?;
        let rect = group.rect;
        layout.nodes.push(LayoutNode {
            id: model.id.clone(),
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
            is_cluster: true,
            label_width: group.title.as_ref().map(|title| title.text.size().width),
            label_height: group.title.as_ref().map(|title| title.text.size().height),
        });
        extend_bounds(&mut layout.bounds, translate_bounds(rect));
        groups.push(group);
    }

    for (i, ((edge, solved_edge), label)) in model
        .edges
        .iter()
        .zip(&solved.edges)
        .zip(&edge_labels)
        .enumerate()
    {
        work.charge_adapter(work.checked_add(
            solved_edge.points.len(),
            work.checked_add(edge.lhs_id.len(), edge.rhs_id.len())?,
        )?)?;
        if let Some(label) = label {
            retained = work.checked_add(retained, label.checked_retained_bytes(work)?)?;
        }
        let group_name = |end| match end {
            Endpoint::Group(id) => Some(model.groups[id as usize].id.clone()),
            _ => None,
        };
        let mut points = work.try_vec_with_capacity(solved_edge.points.len())?;
        points.extend_from_slice(&solved_edge.points);
        if let [start, .., end] = points.as_mut_slice() {
            for (point, endpoint, side) in [
                (start, solved_edge.source, solved_edge.ports.0),
                (end, solved_edge.target, solved_edge.ports.1),
            ] {
                if let Endpoint::Node(id) = endpoint {
                    let index = id as usize;
                    let center = solved.nodes[index].center();
                    *point = profiles[index].contact(
                        &LayoutPoint {
                            x: center.x,
                            y: center.y,
                        },
                        side,
                        *point,
                    );
                }
            }
        }
        let mut edge_bounds = Bounds::from_points(points.iter().map(|p| (p.x, p.y)))
            .ok_or_else(|| invalid(format!("Architecture route edge-{i} has no points")))?;
        edge_bounds.min_x -= edge_stroke_outset;
        edge_bounds.min_y -= edge_stroke_outset;
        edge_bounds.max_x += edge_stroke_outset;
        edge_bounds.max_y += edge_stroke_outset;
        extend_bounds(&mut layout.bounds, edge_bounds);
        let mut layout_points = work.try_vec_with_capacity(points.len())?;
        layout_points.extend(points.into_iter().map(|p| LayoutPoint { x: p.x, y: p.y }));
        layout.edges.push(LayoutEdge {
            id: format!("edge-{i}"),
            from: edge.lhs_id.clone(),
            to: edge.rhs_id.clone(),
            from_cluster: group_name(solved_edge.source),
            to_cluster: group_name(solved_edge.target),
            points: layout_points,
            label: solved_edge.label.clone().map(|mut placed| {
                if let Some(text) = label {
                    let size = text.size();
                    (placed.width, placed.height) = (size.width, size.height);
                }
                placed
            }),
            start_label_left: None,
            start_label_right: None,
            end_label_left: None,
            end_label_right: None,
            start_marker: None,
            end_marker: None,
            stroke_dasharray: None,
        });
    }
    if let Some(bounds) = &mut layout.bounds {
        bounds.min_x = bounds.min_x.min(0.0);
        bounds.min_y = bounds.min_y.min(0.0);
        bounds.max_x = bounds.max_x.max(solved.bounds.width);
        bounds.max_y = bounds.max_y.max(solved.bounds.height);
    }
    let mut canonical = CanonicalRoutes::from_solved(
        &graph,
        &solved,
        &profiles,
        |_| group_radius,
        layout.edges.iter().map(|edge| edge.id.as_str()),
        CaptionClearance::AvoidWithPaintedNodes(&painted_nodes),
        work,
    )?;
    canonical.placement = placement;
    let routes = ArchitectureRoutes::new(
        canonical,
        RouteContours {
            solved: &solved,
            profiles: &profiles,
        },
        &layout.edges,
        junction_wires,
        (
            group_radius,
            (options.spacing.edge.max(1.0) / 2.0 - edge_stroke_outset).max(0.0),
        ),
        work,
    )?;
    let retained = work.checked_add(
        retained,
        work.checked_mul(
            titles.capacity(),
            size_of::<Option<ArchitectureShoalTitle>>(),
        )?,
    )?;
    let retained = work.checked_add(
        retained,
        work.checked_mul(
            edge_labels.capacity(),
            size_of::<Option<ArchitectureShoalText>>(),
        )?,
    )?;
    let retained = work.checked_add(
        retained,
        work.checked_mul(groups.capacity(), size_of::<ArchitectureShoalGroup>())?,
    )?;
    let mut junction_diameters = work.try_vec_with_capacity(junction_shapes.len())?;
    junction_diameters.extend(junction_shapes.into_iter().map(|shape| 2.0 * shape.radius));
    let retained = work.checked_add(
        retained,
        work.checked_mul(junction_diameters.capacity(), size_of::<f64>())?,
    )?;
    let label_storage = work.reserve_prepared_text_retained_bytes(retained)?;
    Ok(Some((
        layout,
        ArchitectureShoalGeometry {
            routes,
            groups,
            service_titles: titles,
            junction_diameters,
            edge_labels,
            edge_stroke_outset,
            route_style,
            _label_storage: label_storage,
        },
    )))
}

#[cfg(test)]
mod compact_spacing_tests {
    use crate::environment::RenderEnvironment;
    use crate::model::ArchitectureDiagramLayout;
    use crate::svg::SvgRenderOptions;
    use crate::{LayoutOptions, family};
    use merman_core::{MermaidEngine, ParseOptions};

    fn render_view_box(source: &str) -> (ArchitectureDiagramLayout, svgtypes::ViewBox) {
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
        let json = artifact.layout_json().unwrap();
        let layout: ArchitectureDiagramLayout =
            serde_json::from_value(json["layout"]["ArchitectureDiagram"].clone()).unwrap();
        let svg = artifact
            .render_svg(&SvgRenderOptions::default(), &Default::default())
            .unwrap();
        let doc = roxmltree::Document::parse(svg.svg()).unwrap();
        let vb: svgtypes::ViewBox = doc
            .root_element()
            .attribute("viewBox")
            .unwrap()
            .parse()
            .unwrap();
        (layout, vb)
    }

    #[test]
    fn g09_nested_groups_spacing_is_compact_and_overlap_free() {
        let source = include_str!(
            "../../../../fixtures/_verification/shoal-stress/mmd/G09_arch_nested_groups_4way_junc.mmd"
        );
        let (layout, vb) = render_view_box(source);
        // Baseline before Shoal-specific default tightening was 1396.1x1216.0 (classic).
        assert!(vb.w < 1260.0 && vb.h < 1150.0, "classic G09: {vb:?}");
        let services: Vec<_> = layout.nodes.iter().filter(|n| !n.is_cluster).collect();
        for (i, a) in services.iter().enumerate() {
            for b in &services[i + 1..] {
                let overlap_x = a.x < b.x + b.width && b.x < a.x + a.width;
                let overlap_y = a.y < b.y + b.height && b.y < a.y + a.height;
                assert!(
                    !(overlap_x && overlap_y),
                    "overlapping nodes {} and {}",
                    a.id,
                    b.id
                );
            }
        }

        let blueprint = crate::theme::ThemeCompiler::new()
            .compile_preset(crate::theme::BuiltinPreset::Blueprint, None)
            .unwrap();
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let native_session = RenderEnvironment::deterministic()
            .begin_session_with_native_theme(crate::theme::NativeTheme::new(blueprint))
            .unwrap();
        let native_artifact =
            family::prepare(&parsed, &LayoutOptions::default(), native_session).unwrap();
        let native_svg = native_artifact
            .render_svg(&SvgRenderOptions::default(), &Default::default())
            .unwrap();
        let native_doc = roxmltree::Document::parse(native_svg.svg()).unwrap();
        let native_vb: svgtypes::ViewBox = native_doc
            .root_element()
            .attribute("viewBox")
            .unwrap()
            .parse()
            .unwrap();
        assert!(
            native_vb.w < 1200.0 && native_vb.h < 1100.0,
            "blueprint G09: {native_vb:?}"
        );

        // Explicit architecture spacing overrides remain honored.
        let roomy_source = source.replace(
            "  layout: shoal",
            "  layout: shoal\n  architecture:\n    padding: 40\n    idealEdgeLengthMultiplier: 1.5\n    nodeSeparation: 75",
        );
        let (_, roomy_vb) = render_view_box(&roomy_source);
        assert!(
            roomy_vb.w > vb.w + 100.0 && roomy_vb.h > vb.h,
            "explicit spacing overrides should expand layout: compact={vb:?}, roomy={roomy_vb:?}"
        );
    }
}
