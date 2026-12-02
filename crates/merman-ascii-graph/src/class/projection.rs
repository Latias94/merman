use crate::graph::relation::{
    allocation_failed, filled, find, group_depths, join, parse_direction, reserved,
    routes_in_common_scope, try_push,
};
use crate::graph::{GraphDirection, GraphEdgeMarker, GraphEdgeStroke, GraphMarkerGlyphs};
use crate::resource::ResourceContext;
use crate::{AsciiError, Result};
use merman_model::families::class::{
    ClassInterfaceRenderView, ClassNode, ClassNoteRenderView, ClassRelationTypeConstants,
    ClassTopologyView, NamespaceTopologyView,
};
use std::collections::{HashMap, HashSet};

pub(super) const FAMILY: &str = "class";

pub(super) struct ClassProjection<'a> {
    pub(super) direction: GraphDirection,
    pub(super) endpoints: Vec<ClassEndpoint<'a>>,
    pub(super) members: Vec<Vec<usize>>,
    pub(super) scoped_edges: Vec<bool>,
    pub(super) edges: Vec<ClassEdge<'a>>,
    pub(super) components: Vec<ClassComponent>,
}

#[derive(Clone, Copy)]
pub(super) enum ClassEndpoint<'a> {
    Class(&'a ClassNode),
    Interface(ClassInterfaceRenderView<'a>, usize),
    Note(ClassNoteRenderView<'a>, usize),
    Namespace(NamespaceTopologyView<'a>),
}

impl<'a> ClassEndpoint<'a> {
    pub(super) fn id(self) -> &'a str {
        match self {
            Self::Class(node) => &node.id,
            Self::Interface(interface, _) => interface.id,
            Self::Note(note, _) => note.id,
            Self::Namespace(group) => group.route_id,
        }
    }
}

#[derive(Default)]
pub(super) struct ClassComponent {
    pub(super) endpoints: Vec<usize>,
    pub(super) edges: Vec<usize>,
}

#[derive(Clone, Copy)]
pub(super) struct ClassEdgeEnd<'a> {
    pub(super) index: usize,
    pub(super) authored_id: &'a str,
    pub(super) marker: ClassMarker,
    pub(super) multiplicity: Option<&'a str>,
    pub(super) authored_position: usize,
}

pub(super) struct ClassEdge<'a> {
    pub(super) ends: [ClassEdgeEnd<'a>; 2],
    pub(super) routes: [usize; 2],
    pub(super) stroke: GraphEdgeStroke,
    pub(super) label: &'a str,
    pub(super) summary_only: bool,
}

impl<'a> ClassProjection<'a> {
    pub(super) fn new(
        model: &'a ClassTopologyView<'_>,
        resources: &ResourceContext,
    ) -> Result<Self> {
        resources.charge_layout_work(model.model().direction.len().max(1))?;
        let direction = parse_direction(
            &model.model().direction,
            FAMILY,
            "unknown class diagram directions",
        )?;
        super::text::preflight_class_text(model, resources)?;
        validate_unique_class_render_ids(model, resources)?;
        validate_class_namespace_ownership(model, resources)?;

        let groups = model.namespaces().len();
        let capacity = resources.checked_work_add(
            resources.checked_work_add(groups, model.classes().len())?,
            resources.checked_work_add(model.interfaces().len(), model.notes().len())?,
        )?;
        let edge_capacity =
            resources.checked_work_add(model.relations().len(), model.notes().len())?;
        resources.charge_layout_work(resources.checked_work_add(capacity, edge_capacity)?)?;
        let aliases = &model.model().namespace_facade_aliases;
        let mut endpoints = reserved(capacity)?;
        let mut parents = reserved(capacity)?;
        let mut group_indices = HashMap::new();
        group_indices
            .try_reserve(groups)
            .map_err(|_| allocation_failed())?;
        for (id, namespace) in model.namespaces() {
            resources.checkpoint()?;
            group_indices.insert(id, endpoints.len());
            endpoints.push(ClassEndpoint::Namespace(namespace));
        }
        let group_index = |id: &str| group_indices.get(id).copied();
        let mut members = reserved(groups)?;
        for (_, namespace) in model.namespaces() {
            resources.checkpoint()?;
            parents.push(namespace.namespace.parent.as_deref().and_then(group_index));
            members.push(Vec::new());
        }
        let depths = group_depths(&parents, inconsistent_class_namespace_ownership, resources)?;
        let show_external_note_summaries = model.namespaces().any(|(_, namespace)| {
            !namespace.class_ids.is_empty()
                || !namespace.note_ids.is_empty()
                || namespace.parent.is_some()
        });
        let mut ids = HashMap::new();
        ids.try_reserve(capacity - groups)
            .map_err(|_| allocation_failed())?;
        for (id, class) in model.classes() {
            resources.checkpoint()?;
            if !aliases.contains_key(id) {
                ids.insert(id, endpoints.len());
                parents.push(class.parent.and_then(group_index));
                endpoints.push(ClassEndpoint::Class(class.node));
            }
        }
        let resolve_alias = |id: &'a str| aliases.get(id).map_or(id, String::as_str);
        let class_end = endpoints.len();
        for (ordinal, interface) in model.interfaces().enumerate() {
            resources.checkpoint()?;
            let target = ids
                .get(resolve_alias(&interface.interface.class_id))
                .copied()
                .filter(|&index| index < class_end)
                .ok_or_else(|| unsupported("interfaces with missing target classes"))?;
            ids.insert(interface.id, endpoints.len());
            parents.push(parents[target]);
            endpoints.push(ClassEndpoint::Interface(interface, ordinal + 1));
        }
        let resolve = |id: &'a str| ids.get(resolve_alias(id)).copied();
        let first_note = endpoints.len();
        for (ordinal, note) in model.notes().enumerate() {
            resources.checkpoint()?;
            parents.push(note.parent.and_then(group_index));
            endpoints.push(ClassEndpoint::Note(note, ordinal + 1));
        }

        let mut sets = reserved(endpoints.len())?;
        sets.extend((0..endpoints.len()).map(|index| (index, 1usize)));
        for (member, &parent) in parents.iter().enumerate() {
            resources.checkpoint()?;
            if let Some(parent) = parent {
                join(&mut sets, member, parent, resources)?;
                try_push(&mut members[parent], member)?;
            }
        }
        let mut edges = reserved(edge_capacity)?;
        let constants = &model.model().constants;
        for relation in model.relations() {
            resources.charge_layout_work(2)?;
            let make_end = |authored_id, marker, multiplicity, authored_position| {
                let index = resolve(authored_id)
                    .or_else(|| group_index(authored_id))
                    .ok_or_else(|| unsupported("relationships with missing endpoint classes"))?;
                Ok::<_, AsciiError>(ClassEdgeEnd {
                    index,
                    authored_id,
                    marker: ClassMarker::parse(marker, &constants.relation_type)?,
                    multiplicity,
                    authored_position,
                })
            };
            let mut ends = [
                make_end(
                    relation.id1,
                    relation.relation.type1,
                    relation.source.relation_title_1.as_deref(),
                    1,
                )?,
                make_end(
                    relation.id2,
                    relation.relation.type2,
                    relation.source.relation_title_2.as_deref(),
                    2,
                )?,
            ];
            // Rank the parent before the child for a one-sided generalization or realization.
            if [ends[0].marker, ends[1].marker] == [ClassMarker::Open, ClassMarker::Extension] {
                ends.swap(0, 1);
            }
            let stroke = if relation.relation.line_type == constants.line_type.line {
                GraphEdgeStroke::Normal
            } else if relation.relation.line_type == constants.line_type.dotted_line {
                GraphEdgeStroke::Dotted
            } else {
                return Err(unsupported("unknown class relationship line types"));
            };
            edges.push(make_edge(
                ends,
                stroke,
                &relation.source.title,
                false,
                &parents,
                &depths,
                resources,
            )?);
        }
        for (ordinal, note) in model.notes().enumerate() {
            resources.checkpoint()?;
            let Some(target) = note.note.class_id.as_deref() else {
                continue;
            };
            let index =
                resolve(target).ok_or_else(|| unsupported("notes with missing target classes"))?;
            let source = first_note + ordinal;
            let same_explicit_group = parents[source].is_some_and(|parent| {
                parents[index] == Some(parent)
                    && matches!(endpoints[parent], ClassEndpoint::Namespace(group) if group.explicit)
            });
            let ends = [
                ClassEdgeEnd {
                    index: source,
                    authored_id: note.id,
                    marker: ClassMarker::Open,
                    multiplicity: None,
                    authored_position: 1,
                },
                ClassEdgeEnd {
                    index,
                    authored_id: target,
                    marker: ClassMarker::Open,
                    multiplicity: None,
                    authored_position: 2,
                },
            ];
            edges.push(make_edge(
                ends,
                GraphEdgeStroke::Dotted,
                "",
                show_external_note_summaries && !same_explicit_group,
                &parents,
                &depths,
                resources,
            )?);
        }
        let mut scoped_edges = filled(groups, false)?;
        for edge in &edges {
            let [left, right] = edge.ends.map(|end| end.index);
            join(&mut sets, left, right, resources)?;
            if !edge.summary_only
                && let Some(parent) = parents[edge.routes[0]]
            {
                scoped_edges[parent] = true;
            }
        }
        let components = components(&edges, groups, &mut sets, resources)?;
        Ok(Self {
            direction,
            endpoints,
            members,
            scoped_edges,
            edges,
            components,
        })
    }
}

fn make_edge<'a>(
    ends: [ClassEdgeEnd<'a>; 2],
    stroke: GraphEdgeStroke,
    label: &'a str,
    summary_only: bool,
    parents: &[Option<usize>],
    depths: &[usize],
    resources: &ResourceContext,
) -> Result<ClassEdge<'a>> {
    let endpoints = ends.map(|end| end.index);
    let routes = routes_in_common_scope(endpoints, parents, depths, resources)?;
    let ancestor_member = routes[0] == routes[1] && endpoints[0] != endpoints[1];
    Ok(ClassEdge {
        ends,
        routes,
        stroke,
        label,
        summary_only: summary_only || ancestor_member,
    })
}

fn components(
    edges: &[ClassEdge<'_>],
    groups: usize,
    sets: &mut [(usize, usize)],
    resources: &ResourceContext,
) -> Result<Vec<ClassComponent>> {
    if edges.is_empty() && groups == 0 && !sets.is_empty() {
        let mut endpoints = reserved(sets.len())?;
        endpoints.extend(0..sets.len());
        let mut components = reserved(1)?;
        components.push(ClassComponent {
            endpoints,
            edges: Vec::new(),
        });
        return Ok(components);
    }
    let mut components = reserved(sets.len())?;
    let mut by_root = filled(sets.len(), None)?;
    for index in 0..sets.len() {
        let root = find(sets, index, resources)?;
        let component = *by_root[root].get_or_insert_with(|| {
            components.push(ClassComponent::default());
            components.len() - 1
        });
        try_push(&mut components[component].endpoints, index)?;
    }
    for (index, edge) in edges.iter().enumerate() {
        let root = find(sets, edge.ends[0].index, resources)?;
        try_push(&mut components[by_root[root].unwrap()].edges, index)?;
    }
    Ok(components)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ClassMarker {
    Open,
    Extension,
    Dependency,
    Aggregation,
    Composition,
    Lollipop,
}

impl ClassMarker {
    fn parse(value: i32, types: &ClassRelationTypeConstants) -> Result<Self> {
        for (kind, marker) in [
            (types.none, Self::Open),
            (types.extension, Self::Extension),
            (types.dependency, Self::Dependency),
            (types.aggregation, Self::Aggregation),
            (types.composition, Self::Composition),
            (types.lollipop, Self::Lollipop),
        ] {
            if value == kind {
                return Ok(marker);
            }
        }
        Err(unsupported(
            "class relationship types other than extension, dependency, aggregation, composition, or lollipop",
        ))
    }

    pub(super) const fn graph_marker(self) -> GraphEdgeMarker {
        let (ascii, unicode) = match self {
            Self::Open => return GraphEdgeMarker::Open,
            Self::Extension => (
                &const { glyphs("<|", "|>", "^", "v") },
                &const { glyphs("◁", "▷", "△", "▽") },
            ),
            Self::Dependency => (
                &const { glyphs("<", ">", "^", "v") },
                &const { glyphs("◀", "▶", "▲", "▼") },
            ),
            Self::Aggregation => (&const { uniform("o") }, &const { uniform("◇") }),
            Self::Composition => (&const { uniform("*") }, &const { uniform("◆") }),
            Self::Lollipop => (
                &const { glyphs("()", "()", "o", "o") },
                &const { uniform("○") },
            ),
        };
        GraphEdgeMarker::Terminal { ascii, unicode }
    }

    pub(super) const fn summary_glyph(self, source: bool) -> &'static str {
        match (self, source) {
            (Self::Open, _) => "",
            (Self::Extension, true) => "<|",
            (Self::Extension, false) => "|>",
            (Self::Dependency, true) => "<",
            (Self::Dependency, false) => ">",
            (Self::Aggregation, _) => "o",
            (Self::Composition, _) => "*",
            (Self::Lollipop, _) => "()",
        }
    }
}

const fn glyphs(
    left: &'static str,
    right: &'static str,
    up: &'static str,
    down: &'static str,
) -> GraphMarkerGlyphs {
    GraphMarkerGlyphs {
        left,
        right,
        up,
        down,
    }
}

const fn uniform(glyph: &'static str) -> GraphMarkerGlyphs {
    glyphs(glyph, glyph, glyph, glyph)
}

fn validate_unique_class_render_ids(
    model: &ClassTopologyView<'_>,
    resources: &ResourceContext,
) -> Result<()> {
    let capacity = model
        .classes()
        .len()
        .checked_add(model.interfaces().len())
        .and_then(|value| value.checked_add(model.notes().len()))
        .and_then(|value| value.checked_add(model.namespaces().len()))
        .ok_or_else(|| resources.work_overflow())?;
    resources.charge_layout_work(capacity)?;

    let mut ids = HashSet::new();
    ids.try_reserve(capacity).map_err(|_| allocation_failed())?;
    let rendered_ids = model
        .classes()
        .map(|(_, class)| class.node.id.as_str())
        .chain(model.interfaces().map(|interface| interface.id))
        .chain(model.notes().map(|note| note.id))
        .chain(model.namespaces().map(|(_, namespace)| namespace.route_id));
    for id in rendered_ids {
        resources.checkpoint()?;
        if !ids.insert(id) {
            return Err(AsciiError::UnsupportedFeature {
                diagram_type: "class",
                feature: "duplicate rendered class ids",
            });
        }
    }
    Ok(())
}

fn validate_class_namespace_ownership(
    model: &ClassTopologyView<'_>,
    resources: &ResourceContext,
) -> Result<()> {
    resources.charge_layout_work(model.namespaces().len())?;
    let mut class_membership_capacity = 0usize;
    let mut note_membership_capacity = 0usize;
    for (_, namespace) in model.namespaces() {
        class_membership_capacity = class_membership_capacity
            .checked_add(namespace.class_ids.len())
            .ok_or_else(|| resources.work_overflow())?;
        note_membership_capacity = note_membership_capacity
            .checked_add(namespace.note_ids.len())
            .ok_or_else(|| resources.work_overflow())?;
    }
    let validation_work = class_membership_capacity
        .checked_add(note_membership_capacity)
        .and_then(|value| value.checked_add(model.classes().len()))
        .and_then(|value| value.checked_add(model.notes().len()))
        .and_then(|value| value.checked_add(model.model().namespace_facade_aliases.len()))
        .ok_or_else(|| resources.work_overflow())?;
    resources.charge_layout_work(validation_work)?;

    let mut class_owners = HashMap::new();
    class_owners
        .try_reserve(class_membership_capacity)
        .map_err(|_| allocation_failed())?;
    let mut note_owners = HashMap::new();
    note_owners
        .try_reserve(note_membership_capacity)
        .map_err(|_| allocation_failed())?;
    let mut notes_by_id = HashMap::new();
    notes_by_id
        .try_reserve(model.notes().len())
        .map_err(|_| allocation_failed())?;
    notes_by_id.extend(model.notes().map(|note| (note.id, note)));

    for (namespace_key, namespace) in model.namespaces() {
        resources.checkpoint()?;
        if namespace_key != namespace.namespace.id.as_str()
            || namespace
                .namespace
                .parent
                .as_deref()
                .is_some_and(|parent| model.namespace(parent).is_none())
        {
            return Err(inconsistent_class_namespace_ownership());
        }

        for class_id in &namespace.namespace.class_ids {
            resources.checkpoint()?;
            let Some(class) = model.class(class_id) else {
                return Err(inconsistent_class_namespace_ownership());
            };
            if class.parent != Some(namespace.namespace.id.as_str())
                || class_owners
                    .insert(class_id.as_str(), namespace.namespace.id.as_str())
                    .is_some()
            {
                return Err(inconsistent_class_namespace_ownership());
            }
        }

        for note_id in &namespace.namespace.note_ids {
            resources.checkpoint()?;
            let Some(note) = notes_by_id.get(note_id.as_str()).copied() else {
                return Err(inconsistent_class_namespace_ownership());
            };
            if note.parent != Some(namespace.namespace.id.as_str())
                || note_owners
                    .insert(note_id.as_str(), namespace.namespace.id.as_str())
                    .is_some()
            {
                return Err(inconsistent_class_namespace_ownership());
            }
        }
    }

    for (class_key, class) in model.classes() {
        if class_key != class.node.id.as_str()
            || class_owners.get(class_key).copied() != class.parent
        {
            return Err(inconsistent_class_namespace_ownership());
        }
    }
    for note in model.notes() {
        if note_owners.get(note.id).copied() != note.parent {
            return Err(inconsistent_class_namespace_ownership());
        }
    }

    for (facade_id, target_id) in &model.model().namespace_facade_aliases {
        resources
            .charge_layout_work(resources.checked_work_add(facade_id.len(), target_id.len())?)?;
        let Some(facade) = model.class(facade_id) else {
            return Err(inconsistent_class_namespace_ownership());
        };
        let Some(target) = model.class(target_id) else {
            return Err(inconsistent_class_namespace_ownership());
        };
        let Some(parent) = target.parent else {
            return Err(inconsistent_class_namespace_ownership());
        };
        if facade_id == target_id
            || facade.parent.is_some()
            || facade_id
                .strip_prefix(parent)
                .and_then(|remainder| remainder.strip_prefix('.'))
                != Some(target_id.as_str())
            || class_owners.get(target_id.as_str()).copied() != Some(parent)
        {
            return Err(inconsistent_class_namespace_ownership());
        }
    }

    Ok(())
}

fn inconsistent_class_namespace_ownership() -> AsciiError {
    unsupported("inconsistent class namespace ownership")
}

fn unsupported(feature: &'static str) -> AsciiError {
    AsciiError::UnsupportedFeature {
        diagram_type: FAMILY,
        feature,
    }
}
