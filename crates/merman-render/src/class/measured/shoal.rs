use crate::Result;
use crate::class::{ClassDiagramModel, ClassRenderConfig, INTERFACE_TEXT_LAYOUT, normalize_dir};
use crate::graph_layout::canonical::theme_routing_style;
use crate::graph_layout::contour::{ShapePortProfile, shoal_contour};
use crate::graph_layout::ir::{
    Axis, Direction, Endpoint, MeasuredEdge, MeasuredGraph, MeasuredGroup, MeasuredNode, Side,
    Size, TitlePosition, direction_from_rank,
};
use crate::layout_work::OperationLayoutWorkControl;
use crate::math::MathRenderer;
use crate::text::TextMeasurer;
use indexmap::IndexSet;
use kurbo::Insets;
use merman_model::presentation::PresentationConfig;
use merman_render_graph::class::{
    ClassLayoutSettings, ClassNamespaceLayoutIds, class_native_canonical_marker,
    measured::{
        MeasuredLabels, MeasurementTarget, RelationTerminals, measure_into, positive_label_size,
    },
};
use merman_theme_contract::v2::EdgeStyle;
use rustc_hash::{FxBuildHasher, FxHashMap};
use std::borrow::Cow;

/// Class identities and paint profiles parallel the dense arrays in the measured IR.
pub(in crate::class) struct ShoalMeasurement<'a> {
    pub(in crate::class) graph: MeasuredGraph,
    pub(in crate::class) direction_name: String,
    pub(in crate::class) node_ids: Vec<&'a str>,
    pub(in crate::class) group_ids: Vec<&'a str>,
    pub(in crate::class) edge_ids: Vec<Cow<'a, str>>,
    pub(in crate::class) profiles: Vec<ShapePortProfile>,
}

impl ShoalMeasurement<'_> {
    pub(in crate::class) fn endpoint_id(&self, endpoint: Endpoint) -> &str {
        match endpoint {
            Endpoint::Node(index) => self.node_ids[index as usize],
            Endpoint::Group(index) => self.group_ids[index as usize],
        }
    }

    pub(in crate::class) fn set_size(&mut self, endpoint: Endpoint, size: Size) {
        match endpoint {
            Endpoint::Node(index) => {
                let index = index as usize;
                let node = &mut self.graph.nodes[index];
                (*node, self.profiles[index]) = leaf_geometry(
                    (size.width, size.height),
                    self.graph.direction,
                    node.seq,
                    node.parent,
                );
            }
            Endpoint::Group(index) => self.graph.groups[index as usize].min_size = size,
        }
    }

    pub(in crate::class) fn reserve_face(
        &mut self,
        endpoint: Endpoint,
        side: Side,
        span: f64,
    ) -> Option<Size> {
        let original = match endpoint {
            Endpoint::Node(index) => self.graph.nodes[index as usize].size,
            Endpoint::Group(index) => self.graph.groups[index as usize].min_size,
        };
        let mut size = original;
        let face = match side.axis() {
            Axis::Horizontal => &mut size.height,
            Axis::Vertical => &mut size.width,
        };
        let inset = match endpoint {
            Endpoint::Node(index) => {
                (*face - self.profiles[index as usize].port_span(side)).max(16.0)
            }
            Endpoint::Group(_) => 2.0 * merman_layout_shoal::Spacing::default().corner_clearance,
        };
        if *face < span + inset {
            *face = span + inset;
            self.set_size(endpoint, size);
            return Some(original);
        }
        None
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "Shoal measurement shares Class measurement inputs alongside operation work control."
)]
pub(in crate::class) fn measure_for_shoal<'a>(
    model: &'a ClassDiagramModel,
    namespace_layout_ids: &'a ClassNamespaceLayoutIds,
    config: &PresentationConfig,
    measurer: &dyn TextMeasurer,
    math_renderer: Option<&(dyn MathRenderer + Send + Sync)>,
    render: &ClassRenderConfig,
    edge_style: Option<EdgeStyle>,
    work: &mut OperationLayoutWorkControl,
) -> Result<(ShoalMeasurement<'a>, MeasuredLabels)> {
    let direction = direction_from_rank(&model.model().direction);
    let direction_name = normalize_dir(&model.model().direction);
    let settings = render.layout_settings();
    let mut target = ShoalInput {
        graph: MeasuredGraph {
            direction,
            routing: theme_routing_style(edge_style),
            node_spacing: settings.nodesep,
            rank_spacing: settings.ranksep,
            component_spacing: settings.nodesep.max(settings.ranksep),
            inherit_crossed_group_direction: true,
            nodes: Vec::new(),
            groups: Vec::new(),
            edges: Vec::new(),
        },
        node_ids: Vec::new(),
        group_ids: Vec::new(),
        profiles: Vec::new(),
        node_slots: FxHashMap::default(),
        group_slots: FxHashMap::default(),
        edges: IndexSet::default(),
        settings,
        neo: render.uses_neo_look(),
        native: edge_style.is_some(),
    };
    let labels = measure_into(
        model,
        namespace_layout_ids,
        config,
        measurer,
        math_renderer,
        render,
        false,
        INTERFACE_TEXT_LAYOUT,
        Some(work),
        &mut target,
    )?;
    let ShoalInput {
        mut graph,
        node_ids,
        group_ids,
        profiles,
        node_slots,
        edges,
        ..
    } = target;
    // ClassDB emits interface occurrences at the root for its registered renderers.
    // Shoal places each occurrence with the class it decorates, using the admitted leaf IDs.
    work.charge_adapter(model.interfaces().len())?;
    for interface in model.interfaces() {
        work.charge_adapter(0)?;
        if let (Some(&interface_slot), Some(&class_slot)) = (
            node_slots.get(interface.id),
            node_slots.get(interface.class_id.as_str()),
        ) {
            graph.nodes[interface_slot as usize].parent = graph.nodes[class_slot as usize].parent;
        }
    }
    let items = work.checked_add(node_ids.len(), group_ids.len())?;
    work.charge_adapter(work.checked_mul(items, 2)?)?;
    work.charge_adapter(work.checked_add(graph.edges.len(), model.relations().len())?)?;
    Ok((
        ShoalMeasurement {
            graph,
            direction_name,
            node_ids,
            group_ids,
            edge_ids: edges.into_iter().map(|(_, _, id)| id).collect(),
            profiles,
        },
        labels,
    ))
}

type NamedEdge<'a> = (&'a str, &'a str, Cow<'a, str>);

struct ShoalInput<'a, 'op> {
    graph: MeasuredGraph,
    node_ids: Vec<&'a str>,
    group_ids: Vec<&'a str>,
    profiles: Vec<ShapePortProfile>,
    node_slots: FxHashMap<&'a str, u32>,
    group_slots: FxHashMap<&'a str, u32>,
    edges: IndexSet<NamedEdge<'a>, FxBuildHasher>,
    settings: &'op ClassLayoutSettings,
    neo: bool,
    native: bool,
}

impl<'a> ShoalInput<'a, '_> {
    fn next_sequence(&self, work: Option<&OperationLayoutWorkControl>) -> Result<u32> {
        let count = match work {
            Some(work) => work.checked_add(self.node_ids.len(), self.group_ids.len())?,
            None => self.node_ids.len() + self.group_ids.len(),
        };
        dense_index(count, work)
    }

    fn group_slot(
        &mut self,
        id: &'a str,
        work: Option<&OperationLayoutWorkControl>,
    ) -> Result<u32> {
        if let Some(&slot) = self.group_slots.get(id) {
            return Ok(slot);
        }
        // Reserve a forward parent at first reference so it keeps its sequence slot.
        let slot = dense_index(self.graph.groups.len(), work)?;
        let seq = self.next_sequence(work)?;
        self.graph
            .groups
            .push(namespace_geometry(self.settings, seq, None, None));
        self.group_ids.push(id);
        self.group_slots.insert(id, slot);
        Ok(slot)
    }

    fn push_node(
        &mut self,
        id: &'a str,
        size: (f64, f64),
        parent: Option<u32>,
        work: Option<&OperationLayoutWorkControl>,
    ) -> Result<u32> {
        let slot = dense_index(self.graph.nodes.len(), work)?;
        let (node, profile) = leaf_geometry(
            size,
            self.graph.direction,
            self.next_sequence(work)?,
            parent,
        );
        self.graph.nodes.push(node);
        self.profiles.push(profile);
        self.node_ids.push(id);
        self.node_slots.insert(id, slot);
        Ok(slot)
    }

    fn relation_endpoint(
        &mut self,
        id: &'a str,
        work: Option<&OperationLayoutWorkControl>,
    ) -> Result<Endpoint> {
        // ClassDB resolves authored relations to classes, including implicit class declarations.
        // Detached models can also refer directly to a namespace with no corresponding leaf.
        if let Some(&slot) = self.node_slots.get(id) {
            Ok(Endpoint::Node(slot))
        } else if let Some(&slot) = self.group_slots.get(id) {
            Ok(Endpoint::Group(slot))
        } else {
            self.push_node(id, (1.0, 1.0), None, work)
                .map(Endpoint::Node)
        }
    }
}

impl<'a> MeasurementTarget<'a> for ShoalInput<'a, '_> {
    fn shares_node_and_namespace_ids(&self) -> bool {
        false
    }

    fn namespace(
        &mut self,
        id: &'a str,
        parent: Option<&'a str>,
        title: (f64, f64),
        work: Option<&OperationLayoutWorkControl>,
    ) -> Result<()> {
        let slot = self.group_slot(id, work)?;
        let parent = parent.map(|id| self.group_slot(id, work)).transpose()?;
        let group = &mut self.graph.groups[slot as usize];
        *group = namespace_geometry(self.settings, group.seq, parent, label_size(title));
        Ok(())
    }

    fn node(
        &mut self,
        id: &'a str,
        parent: Option<&'a str>,
        size: (f64, f64),
        work: Option<&OperationLayoutWorkControl>,
    ) -> Result<()> {
        let parent = parent.map(|id| self.group_slot(id, work)).transpose()?;
        if let Some(&slot) = self.node_slots.get(id) {
            let current = &mut self.graph.nodes[slot as usize];
            let (node, profile) = leaf_geometry(
                size,
                self.graph.direction,
                current.seq,
                parent.or(current.parent),
            );
            *current = node;
            self.profiles[slot as usize] = profile;
        } else {
            self.push_node(id, size, parent, work)?;
        }
        Ok(())
    }

    fn edge(
        &mut self,
        from: &'a str,
        to: &'a str,
        id: Cow<'a, str>,
        size: (f64, f64),
        terminals: Option<RelationTerminals<'a>>,
        work: Option<&OperationLayoutWorkControl>,
    ) -> Result<()> {
        let source = self.relation_endpoint(from, work)?;
        let target = self.relation_endpoint(to, work)?;
        let (start_marker, end_marker) =
            terminals
                .as_ref()
                .map_or_else(Default::default, |terminals| {
                    let shape = &terminals.relation.relation;
                    let marker = if self.native {
                        class_native_canonical_marker
                    } else {
                        crate::svg::class_canonical_marker
                    };
                    (
                        marker(shape.type1, true, self.neo),
                        marker(shape.type2, false, self.neo),
                    )
                });
        let edge = MeasuredEdge {
            source,
            target,
            min_rank_span: 1,
            weight: 1.0,
            label: label_size(size),
            start_label: terminals
                .as_ref()
                .and_then(|terminals| terminals.start_right)
                .map(size_from_pair),
            end_label: terminals
                .and_then(|terminals| terminals.end_left)
                .map(size_from_pair),
            start_marker,
            end_marker,
        };
        // A named multiedge keeps its first slot when its full (from, to, name) key is replaced.
        let (index, inserted) = self.edges.insert_full((from, to, id));
        if inserted {
            self.graph.edges.push(edge);
        } else {
            self.graph.edges[index] = edge;
        }
        Ok(())
    }
}

fn dense_index(index: usize, work: Option<&OperationLayoutWorkControl>) -> Result<u32> {
    u32::try_from(index).map_err(|_| match work {
        Some(work) => work.record_arithmetic_overflow().into(),
        None => crate::Error::InvalidModel {
            message: "Class Shoal index exceeded u32::MAX".into(),
        },
    })
}

fn leaf_geometry(
    (width, height): (f64, f64),
    direction: Direction,
    seq: u32,
    parent: Option<u32>,
) -> (MeasuredNode, ShapePortProfile) {
    let size = Size {
        width: width.max(1.0),
        height: height.max(1.0),
    };
    let profile = ShapePortProfile::rectangle(size.width, size.height);
    let (face, perpendicular) = match direction {
        Direction::Down | Direction::Up => (Side::Top, Side::Left),
        Direction::Left | Direction::Right => (Side::Left, Side::Top),
    };
    (
        MeasuredNode {
            size,
            contour: shoal_contour(&profile, size),
            seq,
            parent,
            port_span: Some(profile.port_span(face)),
            perpendicular_port_span: Some(profile.port_span(perpendicular)),
            anchor_y: None,
        },
        profile,
    )
}

fn namespace_geometry(
    settings: &ClassLayoutSettings,
    seq: u32,
    parent: Option<u32>,
    title: Option<Size>,
) -> MeasuredGroup {
    let pad = settings.namespace_padding.max(0.0);
    let title_band = title.map_or(pad, |size| {
        2.0 * pad
            + size.height
            + settings.title_margin_top.max(0.0)
            + settings.title_margin_bottom.max(0.0)
    });
    MeasuredGroup {
        seq,
        parent,
        direction: None,
        padding: Insets::new(pad, title_band, pad, pad),
        min_size: Size {
            width: 2.0 * pad + title.map_or(0.0, |size| size.width),
            height: title_band + pad,
        },
        title,
        title_position: TitlePosition::TopCenter,
    }
}

fn label_size(metrics: (f64, f64)) -> Option<Size> {
    positive_label_size(metrics).map(size_from_pair)
}

fn size_from_pair((width, height): (f64, f64)) -> Size {
    Size { width, height }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::class::ClassTextThemePlan;
    use crate::text::DeterministicTextMeasurer;
    use crate::{RenderResourcePolicy, resources::OperationWorkMeter};
    use merman_core::{MermaidEngine, ParseOptions};
    use merman_model::presentation::RenderSemanticModel;
    use std::sync::Arc;

    #[test]
    fn shoal_class_measures_aggregation_and_composition_by_presentation() {
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(
                "---\nconfig: {look: classic}\n---\nclassDiagram\nA o-- B\nC --* D\n",
                ParseOptions::strict(),
            )
            .unwrap()
            .unwrap()
            .into_presentation();
        let RenderSemanticModel::Class(model) = parsed.model() else {
            panic!("expected Class semantics");
        };
        let config = &parsed.metadata().effective_config;
        let model = ClassDiagramModel::new(model.clone().into_model(), config.as_config());
        let typography = ClassTextThemePlan::resolve(None, config);
        let render = ClassRenderConfig::resolve(config, &typography);
        let measurer = DeterministicTextMeasurer::default();
        let meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::default()));
        let namespace_layout_ids = ClassNamespaceLayoutIds::new(&model);
        for (edge_style, expected) in [
            (None, (17.0, 4.0, 20.0)),
            (Some(EdgeStyle::Curved), (17.0, 1.5, 15.0)),
        ] {
            let (measured, _) = OperationLayoutWorkControl::scope(Arc::clone(&meter), |work| {
                measure_for_shoal(
                    &model,
                    &namespace_layout_ids,
                    config,
                    &measurer,
                    None,
                    &render,
                    edge_style,
                    work,
                )
            })
            .unwrap();
            let [aggregation, composition] = measured.graph.edges.as_slice() else {
                panic!("expected both diamond relations");
            };
            for (marker, expected) in [
                (aggregation.start_marker, expected),
                (aggregation.end_marker, (0.0, 0.0, 0.0)),
                (composition.start_marker, (0.0, 0.0, 0.0)),
                (composition.end_marker, expected),
            ] {
                assert_eq!((marker.trim, marker.depth, marker.width), expected);
            }
        }
    }

    #[test]
    fn forward_namespace_and_named_multiedge_replacement_keep_their_slots() {
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(
                r#"classDiagram
direction LR
namespace Parent {
  namespace Child {
    class A
  }
}
namespace Sibling {
  class B
}
note for A "notice"
A "1" o--|> "many" B : first
A -- B : other
"#,
                ParseOptions::strict(),
            )
            .unwrap()
            .unwrap()
            .into_presentation();
        let RenderSemanticModel::Class(model) = parsed.model() else {
            panic!("expected Class semantics");
        };
        let config = &parsed.metadata().effective_config;
        let mut model = model.clone().into_model();
        let parent = model.namespaces.shift_remove("Parent").unwrap();
        model.namespaces.insert("Parent".into(), parent);
        let [first, other] = model.relations.as_slice() else {
            panic!("expected two named relations");
        };
        let mut replacement = first.clone();
        replacement.title = "replacement title".into();
        replacement.relation.type1 = 2;
        let expected_edges = ["edgeNote0".to_owned(), first.id.clone(), other.id.clone()];
        model.relations.push(replacement);
        let model = ClassDiagramModel::new(model, config.as_config());
        let typography = ClassTextThemePlan::resolve(None, config);
        let render = ClassRenderConfig::resolve(config, &typography);
        let mut work = OperationLayoutWorkControl::new(Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::default(),
        )));

        let namespace_layout_ids = ClassNamespaceLayoutIds::new(&model);
        let (measured, _) = measure_for_shoal(
            &model,
            &namespace_layout_ids,
            config,
            &DeterministicTextMeasurer::default(),
            None,
            &render,
            None,
            &mut work,
        )
        .unwrap();
        assert_eq!(measured.group_ids, ["Parent.Child", "Parent", "Sibling"]);
        assert_eq!(measured.graph.groups[0].parent, Some(1));
        assert_eq!(measured.node_ids, ["A", "B", "note0"]);
        assert_eq!(measured.graph.nodes[0].parent, Some(0));
        assert_eq!(measured.graph.nodes[1].parent, Some(2));
        assert_eq!(measured.graph.nodes[0].seq, 3);
        assert_eq!(measured.edge_ids, expected_edges);
        let [attachment, relation, parallel] = measured.graph.edges.as_slice() else {
            panic!("expected a note attachment and two relations");
        };
        assert_eq!(attachment.source, Endpoint::Node(2));
        assert_eq!(attachment.target, Endpoint::Node(0));
        assert_eq!(relation.source, Endpoint::Node(0));
        assert_eq!(relation.target, Endpoint::Node(1));
        assert!(relation.label.unwrap().width > parallel.label.unwrap().width);
        assert!(relation.start_label.is_some() && relation.end_label.is_some());
        assert_eq!(
            relation.start_marker.width,
            crate::svg::class_canonical_marker(2, true, render.uses_neo_look()).width
        );
    }
}
