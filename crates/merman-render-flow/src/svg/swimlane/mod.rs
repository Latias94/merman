use super::*;
use crate::hierarchy::swimlane::SwimlaneGroupKind;
#[cfg(test)]
use merman_model::families::flowchart::{FlowEdgeMarker, FlowEdgeStroke, FlowEdgeVisibility};
use rustc_hash::FxHashMap;

#[cfg(feature = "layout-shoal-flat")]
mod canonical_line_hops;
mod cluster;
#[cfg(all(feature = "diagram-swimlane", feature = "native-compact"))]
mod compact;
#[cfg(all(feature = "diagram-swimlane", feature = "native-compact"))]
pub use compact::with_swimlane_compact_scene;
mod endpoint_clip;
#[cfg(feature = "layout-shoal-flat")]
pub(super) mod label_seating;

#[cfg(feature = "layout-shoal-flat")]
pub(super) use canonical_line_hops::apply_canonical_line_hops;

pub(super) use crate::cluster_shell::swimlane_terminal_geometry;
pub(super) use endpoint_clip::clip_swimlane_endpoints;

pub(super) use cluster::render_swimlane_cluster;

pub(super) fn label_backing(
    ctx: &FlowchartRenderCtx<'_>,
) -> crate::edge_labels::SwimlaneLabelBacking {
    crate::edge_labels::SwimlaneLabelBacking::resolve(
        ctx.native,
        &ctx.compatibility.edge_label_background,
        ctx.edge_html_labels,
    )
}

fn group_kind(ctx: &FlowchartRenderCtx<'_>, id: &str) -> Option<SwimlaneGroupKind> {
    ctx.swimlane_layout?
        .edge_owners
        .swimlane_hierarchy()?
        .group_kind(id)
}

fn uses_pool_shell(ctx: &FlowchartRenderCtx<'_>, id: &str) -> bool {
    group_kind(ctx, id) == Some(SwimlaneGroupKind::Pool)
}

pub(super) fn is_lane_or_pool_cluster(ctx: &FlowchartRenderCtx<'_>, id: &str) -> bool {
    group_kind(ctx, id).is_some_and(SwimlaneGroupKind::is_shell)
}

pub(super) fn apply_swimlane_edge_curves<'a>(
    render_edges: &mut [super::render_input::FlowchartRenderEdge<'a>],
    layout: SwimlaneSvgLayout<'_>,
) {
    let curve_by_owner: FxHashMap<crate::projection::FlowchartEdgeKey, &str> = layout
        .edges
        .iter()
        .zip(layout.edge_owners.iter())
        .map(|(edge, owner)| (owner, edge.curve.as_str()))
        .collect();
    for edge in render_edges {
        let Some(curve) = curve_by_owner.get(&edge.key).copied() else {
            continue;
        };
        edge.edge.to_mut().interpolate = Some(curve.into());
    }
}

pub(super) fn apply_line_hops_to_edge_geometries<'a>(
    edge_path_cache: &mut FlowchartEdgePathCache,
    render_edges: &'a [super::render_input::FlowchartRenderEdge<'_>],
    effective_config: &merman_model::presentation::PresentationConfig,
    work_meter: &merman_render_core::resources::OperationWorkMeter,
    uses_elk_adapter_dom: bool,
    curve_for_edge: impl Fn(
        &'a merman_model::families::flowchart::render_graph::RenderEdge,
    ) -> Option<&'a str>,
    preserve_dash_mask_length: impl Fn(&super::render_input::FlowchartRenderEdge<'_>) -> bool,
) -> Result<()> {
    use merman_render_core::svg_edge_parity::line_hops::{
        LineHopEdge, curve_supports_line_hops, line_hop_overrides,
    };

    let Some(config) = line_hop_config(
        effective_config,
        if uses_elk_adapter_dom {
            "elk"
        } else {
            "swimlane"
        },
    ) else {
        return Ok(());
    };

    let preparation_work = render_edges
        .iter()
        .filter_map(|edge| {
            edge_path_cache
                .get(&edge.key)
                .map(|entry| entry.geom.data_points.len().saturating_add(1))
        })
        .fold(0usize, usize::saturating_add);
    work_meter.charge(preparation_work)?;

    let transport_plan = crate::projection::FlowchartEdgeTransportPlan::for_keyed_edges(
        render_edges
            .iter()
            .map(|edge| (edge.key, edge.edge.as_ref())),
    );
    let (owners, edges): (Vec<_>, Vec<_>) = render_edges
        .iter()
        .filter_map(|edge| {
            let semantic = edge.edge.as_ref();
            let cache_entry = edge_path_cache.get(&edge.key)?;
            let id = transport_plan.id(edge.key)?;
            let (arrow_type_start, arrow_type_end) =
                super::edge_geom::arrow_types_for_edge(semantic.edge_type.as_deref());
            Some((
                edge,
                LineHopEdge {
                    id,
                    points: cache_entry.geom.data_points,
                    curve: curve_for_edge(semantic),
                    arrow_type_start,
                    arrow_type_end,
                },
            ))
        })
        .unzip();

    let paths = line_hop_overrides(&edges, config, curve_supports_line_hops, work_meter)?;

    for (index, path) in paths {
        let edge = owners[index];
        let Some(cache_entry) = edge_path_cache.get(&edge.key) else {
            continue;
        };
        let length = preserve_dash_mask_length(edge)
            .then(|| cache_entry.geom.centerline_length())
            .flatten();
        edge_path_cache.replace_path(edge.key, &path)?;
        let details = edge_path_cache
            .details_mut(edge.key)
            .expect("present occurrence");
        details.pre_hop_dash_mask_length = length;
        details.neo_length = None;
        details.pb = svg_path_bounds_from_d(&path);
        details.line_hop_applied = true;
    }
    Ok(())
}

fn line_hop_config(
    config: &merman_model::presentation::PresentationConfig,
    family: &str,
) -> Option<merman_render_core::svg_edge_parity::line_hops::LineHopConfig> {
    use merman_render_core::svg_edge_parity::line_hops::{LineHopConfig, LineHopStyle};

    let mode = config.get(family).and_then(|value| value.get("lineHops"));
    if mode.and_then(serde_json::Value::as_bool) == Some(false) {
        return None;
    }
    Some(LineHopConfig {
        jump_radius: 6.0,
        jump_style: if mode.and_then(serde_json::Value::as_str) == Some("gap") {
            LineHopStyle::Gap
        } else {
            LineHopStyle::Arc
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn presentation_config(
        value: serde_json::Value,
    ) -> merman_model::presentation::PresentationConfig {
        use merman_model::{
            MermaidConfig, OperationControl,
            resources::{InputResourcePolicy, ResourceProfile},
        };

        merman_model::presentation::PresentationConfig::from_config_controlled(
            MermaidConfig::from_value(value),
            &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap()
    }
    use std::borrow::Cow;

    fn point(x: f64, y: f64) -> merman_render_core::LayoutPoint {
        merman_render_core::LayoutPoint { x, y }
    }

    fn assert_points_eq(
        actual: &[merman_render_core::LayoutPoint],
        expected: &[merman_render_core::LayoutPoint],
    ) {
        assert_eq!(actual.len(), expected.len());
        for (actual, expected) in actual.iter().zip(expected) {
            assert!((actual.x - expected.x).abs() < 1.0e-9);
            assert!((actual.y - expected.y).abs() < 1.0e-9);
        }
    }

    fn semantic_edge(id: &str) -> merman_model::families::flowchart::render_graph::RenderEdge {
        merman_model::families::flowchart::render_graph::RenderEdge {
            id: id.into(),
            from: format!("{id}-from").into(),
            to: format!("{id}-to").into(),
            label: None,
            label_type: None,
            edge_type: Some("arrow_open".into()),
            arrow: String::new().into(),
            start_marker: FlowEdgeMarker::None,
            end_marker: FlowEdgeMarker::None,
            is_user_defined_id: false,
            stroke: Some("normal".into()),
            stroke_kind: FlowEdgeStroke::Normal,
            visibility: FlowEdgeVisibility::Visible,
            interpolate: Some("linear".into()),
            classes: Vec::new(),
            style: Vec::new(),
            animate: None,
            animation: None,
            step: None,
            length: 1,
        }
    }

    fn cache_entry(
        cache: &mut FlowchartEdgePathCache,
        key: crate::projection::FlowchartEdgeKey,
        d: &str,
        points: Vec<merman_render_core::LayoutPoint>,
    ) {
        let geometry = cache
            .arena
            .append(FlowchartEdgePathGeom {
                d: d.to_owned(),
                details: EdgePathDetails {
                    pb: svg_path_bounds_from_d(d),
                    original_label_path_points: points.clone(),
                    label_path_points: points.clone(),
                    ..Default::default()
                },
                data_points: points,
            })
            .unwrap();
        cache.insert(
            key,
            FlowchartRootOffsets {
                origin_x: 0.0,
                origin_y: 0.0,
                abs_top_transform: 0.0,
            },
            geometry,
        );
    }

    fn two_edge_cache() -> FlowchartEdgePathCache {
        use crate::projection::{FlowchartEdgeKey, FlowchartEdgeOwners};
        let keys = [FlowchartEdgeKey::new(0), FlowchartEdgeKey::new(1)];
        let owners = FlowchartEdgeOwners::new(keys.to_vec());
        let slots = FlowchartEdgeSlots::bind(&owners, true, keys.into_iter()).unwrap();
        FlowchartEdgePathCache::new(&slots, keys.len()).unwrap()
    }

    #[test]
    fn line_hops_keep_duplicate_raw_ids_bound_to_their_occurrence_keys() {
        let mut vertical = semantic_edge("duplicate");
        vertical.from = "vertical-from".into();
        vertical.to = "vertical-to".into();
        let mut horizontal = semantic_edge("duplicate");
        horizontal.from = "horizontal-from".into();
        horizontal.to = "horizontal-to".into();
        let render_edges = vec![
            super::super::render_input::FlowchartRenderEdge {
                key: crate::projection::FlowchartEdgeKey::new(0),
                edge: std::borrow::Cow::Owned(vertical),
            },
            super::super::render_input::FlowchartRenderEdge {
                key: crate::projection::FlowchartEdgeKey::new(1),
                edge: std::borrow::Cow::Owned(horizontal),
            },
        ];
        let vertical_points = vec![point(0.0, -10.0), point(0.0, 10.0)];
        let horizontal_points = vec![point(-10.0, 0.0), point(10.0, 0.0)];
        let mut cache = two_edge_cache();
        cache_entry(
            &mut cache,
            render_edges[0].key,
            "M0,-10L0,10",
            vertical_points.clone(),
        );
        cache_entry(
            &mut cache,
            render_edges[1].key,
            "M-10,0L10,0",
            horizontal_points.clone(),
        );
        let work_meter = merman_render_core::resources::OperationWorkMeter::new(
            merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );

        apply_line_hops_to_edge_geometries(
            &mut cache,
            &render_edges,
            &merman_model::presentation::PresentationConfig::default(),
            &work_meter,
            false,
            |edge| edge.interpolate.as_deref(),
            |_| false,
        )
        .expect("apply line hops");
        assert_eq!(work_meter.used(), 17);

        let vertical = cache.get(&render_edges[0].key).unwrap().geom;
        assert!(!vertical.line_hop_applied);
        assert_eq!(vertical.d, "M0,-10L0,10");
        assert_points_eq(vertical.data_points, &vertical_points);
        assert_points_eq(&vertical.label_path_points, &vertical_points);

        let horizontal = cache.get(&render_edges[1].key).unwrap().geom;
        assert!(horizontal.line_hop_applied);
        assert!(horizontal.d.contains("A6,6 0 0 1"), "{}", horizontal.d);
        assert_points_eq(horizontal.data_points, &horizontal_points);
        assert_points_eq(&horizontal.label_path_points, &horizontal_points);
        assert_eq!(horizontal.pre_hop_dash_mask_length, None);

        assert!(
            svg_path_length_from_d(horizontal.d).unwrap() > 20.0,
            "a semicircle hop must lengthen the rendered path"
        );
        let bounds = horizontal.pb.expect("post-processed path bounds");
        assert!((bounds.min_y + 6.0).abs() < 1.0e-6, "{bounds:?}");
    }

    #[test]
    fn clamped_crossing_still_rewrites_cached_paths_and_styles() {
        for uses_elk_adapter_dom in [false, true] {
            for mode in [serde_json::json!(true), serde_json::json!("gap")] {
                let render_edges = ["vertical", "horizontal"]
                    .into_iter()
                    .enumerate()
                    .map(
                        |(index, id)| super::super::render_input::FlowchartRenderEdge {
                            key: crate::projection::FlowchartEdgeKey::new(index),
                            edge: Cow::Owned(semantic_edge(id)),
                        },
                    )
                    .collect::<Vec<_>>();
                let vertical_points = vec![point(0.0005, -1.0), point(0.0005, 1.0)];
                let horizontal_points = vec![point(0.0, 0.0), point(10.0, 0.0)];
                let mut cache = two_edge_cache();
                cache_entry(
                    &mut cache,
                    render_edges[0].key,
                    "M0.0005,-1L0.0005,1",
                    vertical_points.clone(),
                );
                cache_entry(
                    &mut cache,
                    render_edges[1].key,
                    "M0,0L10,0",
                    horizontal_points.clone(),
                );
                let work_meter = merman_render_core::resources::OperationWorkMeter::new(
                    merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
                );
                let config = presentation_config(serde_json::json!({
                    "elk": { "lineHops": mode }, "swimlane": { "lineHops": mode }
                }));
                apply_line_hops_to_edge_geometries(
                    &mut cache,
                    &render_edges,
                    &config,
                    &work_meter,
                    uses_elk_adapter_dom,
                    |edge| {
                        if uses_elk_adapter_dom {
                            Some("rounded")
                        } else {
                            edge.interpolate.as_deref()
                        }
                    },
                    |edge| edge.key == render_edges[1].key,
                )
                .unwrap();
                let vertical = cache.get(&render_edges[0].key).unwrap().geom;
                let horizontal = cache.get(&render_edges[1].key).unwrap().geom;
                assert!(!vertical.line_hop_applied);
                assert!(
                    horizontal.line_hop_applied,
                    "the crossing triggers after-paint processing even when the hop cannot fit"
                );
                assert_eq!(horizontal.d, "M0,0 L10,0");
                assert!(!horizontal.d.contains('A'));
                assert_eq!(horizontal.pre_hop_dash_mask_length, Some(10.0));
                assert_eq!(svg_path_length_from_d(horizontal.d), Some(10.0));
                assert_points_eq(horizontal.data_points, &horizontal_points);
                assert_points_eq(&horizontal.label_path_points, &horizontal_points);

                // This original dotted Neo mask has a 4px marker clearance, but the
                // upstream rewrite takes its fourth number (2), even without a visible hop.
                let original_style = "stroke-dasharray: 0 0 2 2 4; stroke-dashoffset: 0;";
                let rewritten =
                    merman_render_core::svg_edge_parity::line_hops::rewrite_style_after_line_hop(
                        original_style,
                        horizontal.d,
                        &work_meter,
                    )
                    .unwrap();
                assert_eq!(
                    rewritten,
                    "stroke-dasharray: 0 0 8 2; stroke-dashoffset: 0;"
                );
            }
        }
    }

    #[test]
    fn disabled_line_hops_leave_cached_geometry_untouched() {
        let render_edges = vec![
            super::super::render_input::FlowchartRenderEdge {
                key: crate::projection::FlowchartEdgeKey::new(0),
                edge: std::borrow::Cow::Owned(semantic_edge("vertical")),
            },
            super::super::render_input::FlowchartRenderEdge {
                key: crate::projection::FlowchartEdgeKey::new(1),
                edge: std::borrow::Cow::Owned(semantic_edge("horizontal")),
            },
        ];
        let mut cache = two_edge_cache();
        cache_entry(
            &mut cache,
            render_edges[0].key,
            "M0,-10L0,10",
            vec![point(0.0, -10.0), point(0.0, 10.0)],
        );
        cache_entry(
            &mut cache,
            render_edges[1].key,
            "M-10,0L10,0",
            vec![point(-10.0, 0.0), point(10.0, 0.0)],
        );
        let config = presentation_config(serde_json::json!({
            "swimlane": { "lineHops": false }
        }));
        let work_meter = merman_render_core::resources::OperationWorkMeter::new(
            merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );

        apply_line_hops_to_edge_geometries(
            &mut cache,
            &render_edges,
            &config,
            &work_meter,
            false,
            |edge| edge.interpolate.as_deref(),
            |_| false,
        )
        .expect("disabled line hops");

        let horizontal = cache.get(&render_edges[1].key).unwrap().geom;
        assert_eq!(horizontal.d, "M-10,0L10,0");
        assert!(!horizontal.line_hop_applied);
        assert_eq!(work_meter.used(), 0);
    }
}
