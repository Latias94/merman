use crate::graph::{GraphDirection, GraphEdgeMarker, GraphEdgeStroke, GraphMarkerGlyphs};
use crate::resource::{AsciiResourceLimitPhase, ResourceContext};
use crate::{AsciiError, Result};
use merman_model::families::er::{ErDiagramModel, ErEntity, ErSubgraph};
use std::collections::{HashMap, HashSet};

pub(super) struct ErProjection<'a> {
    pub(super) direction: GraphDirection,
    pub(super) endpoints: Vec<ErEndpoint<'a>>,
    pub(super) relationships: Vec<ErRelation<'a>>,
    pub(super) components: Vec<ErComponent>,
}

pub(super) enum ErEndpoint<'a> {
    Entity(&'a str, &'a ErEntity),
    Group {
        group: &'a ErSubgraph,
        direction: GraphDirection,
        members: Vec<usize>,
    },
}

impl<'a> ErEndpoint<'a> {
    pub(super) fn id(&self) -> &'a str {
        match self {
            Self::Entity(_, entity) => &entity.id,
            Self::Group { group, .. } => &group.id,
        }
    }

    pub(super) fn identity(&self) -> &'a str {
        match self {
            Self::Entity(authored, _) => authored,
            Self::Group { group, .. } => &group.id,
        }
    }
}

pub(super) struct ErRelation<'a> {
    pub(super) endpoints: [usize; 2],
    pub(super) routes: [usize; 2],
    pub(super) cardinalities: [Cardinality; 2],
    pub(super) stroke: GraphEdgeStroke,
    pub(super) role: &'a str,
}

impl ErRelation<'_> {
    pub(super) fn is_ancestor_member(&self) -> bool {
        self.routes[0] == self.routes[1] && self.endpoints[0] != self.endpoints[1]
    }
}

#[derive(Default)]
pub(super) struct ErComponent {
    pub(super) endpoints: Vec<usize>,
    pub(super) relationships: Vec<usize>,
}

impl<'a> ErProjection<'a> {
    pub(super) fn new(model: &'a ErDiagramModel, resources: &ResourceContext) -> Result<Self> {
        resources.charge_layout_work(model.direction.len().max(1))?;
        let direction = parse_direction(&model.direction, "unknown ER diagram directions")?;
        let groups = model.subgraphs.len();
        let capacity = resources.checked_work_add(groups, model.entities.len())?;
        resources
            .charge_layout_work(resources.checked_work_add(capacity, model.relationships.len())?)?;
        let mut endpoints = reserved(capacity)?;
        let mut member_ids = HashMap::new();
        let mut route_ids = HashMap::new();
        let mut shadows = HashSet::new();
        member_ids
            .try_reserve(capacity)
            .map_err(|_| allocation_failed())?;
        route_ids
            .try_reserve(capacity)
            .map_err(|_| allocation_failed())?;
        shadows
            .try_reserve(model.entities.len())
            .map_err(|_| allocation_failed())?;
        for group in &model.subgraphs {
            resources.checkpoint()?;
            if group.id.is_empty() {
                return Err(unsupported("empty ER group ids"));
            }
            let index = endpoints.len();
            if member_ids.insert(group.id.as_str(), index).is_some() {
                return Err(unsupported("duplicate ER group ids"));
            }
            route_ids.insert(group.id.as_str(), index);
            endpoints.push(ErEndpoint::Group {
                group,
                direction: parse_direction(
                    group.dir.as_deref().unwrap_or_default(),
                    "unknown ER group directions",
                )?,
                members: reserved(group.nodes.len())?,
            });
        }
        for (authored, entity) in &model.entities {
            resources.checkpoint()?;
            // Mermaid suppresses a placeholder by its authored key, independently of its route ID.
            if member_ids
                .get(authored.as_str())
                .is_some_and(|index| *index < groups)
            {
                shadows.insert(entity.id.as_str());
                continue;
            }
            if let Some(previous) = route_ids.insert(entity.id.as_str(), endpoints.len()) {
                return Err(unsupported(if previous < groups {
                    "ambiguous rendered ER endpoint ids"
                } else {
                    "duplicate rendered ER entity ids"
                }));
            }
            member_ids.insert(authored.as_str(), endpoints.len());
            endpoints.push(ErEndpoint::Entity(authored, entity));
        }
        for id in &shadows {
            resources.charge_layout_work(1)?;
            if route_ids.contains_key(id) {
                return Err(unsupported("ambiguous rendered ER endpoint ids"));
            }
        }

        let mut parents = filled(endpoints.len(), None)?;
        let mut sets = reserved(endpoints.len())?;
        sets.extend((0..endpoints.len()).map(|index| (index, 1usize)));
        for (index, endpoint) in endpoints.iter_mut().enumerate().take(groups) {
            let ErEndpoint::Group { group, members, .. } = endpoint else {
                unreachable!()
            };
            for member in &group.nodes {
                resources.charge_layout_work(member.len().max(1))?;
                let child = *member_ids
                    .get(member.as_str())
                    .ok_or_else(|| unsupported("ER groups with missing members"))?;
                if let Some(previous) = parents[child].replace(index) {
                    return Err(unsupported(if previous == index {
                        "duplicate ER group members"
                    } else {
                        "ER members with multiple group owners"
                    }));
                }
                members.push(child);
                join(&mut sets, index, child, resources)?;
            }
        }
        let depths = group_depths(&parents[..groups], resources)?;
        let mut relationships = reserved(model.relationships.len())?;
        for relation in &model.relationships {
            let resolve = |id: &str| -> Result<usize> {
                resources.charge_layout_work(id.len().max(1))?;
                route_ids.get(id).copied().ok_or_else(|| {
                    unsupported(if groups == 0 {
                        "relationships with missing endpoint entities"
                    } else if shadows.contains(id) {
                        "relationships with shadowed ER entity endpoints"
                    } else {
                        "relationships with missing ER endpoints"
                    })
                })
            };
            let endpoints = [resolve(&relation.entity_a)?, resolve(&relation.entity_b)?];
            let routes = routes_in_common_scope(endpoints, &parents, &depths, resources)?;
            join(&mut sets, endpoints[0], endpoints[1], resources)?;
            relationships.push(ErRelation {
                endpoints,
                routes,
                // Mermaid stores each cardinality on the opposite spec field.
                cardinalities: [
                    Cardinality::parse(&relation.rel_spec.card_b)?,
                    Cardinality::parse(&relation.rel_spec.card_a)?,
                ],
                stroke: match relation.rel_spec.rel_type.as_str() {
                    "IDENTIFYING" | "" => GraphEdgeStroke::Normal,
                    "NON_IDENTIFYING" => GraphEdgeStroke::Dotted,
                    _ => return Err(unsupported("unknown ER relationship identification types")),
                },
                role: &relation.role_a,
            });
        }

        let mut components = reserved(endpoints.len())?;
        if relationships.is_empty() && groups == 0 && !endpoints.is_empty() {
            // Keep the authored strip/stack for entity-only diagrams.
            let mut indices = reserved(endpoints.len())?;
            indices.extend(0..endpoints.len());
            components.push(ErComponent {
                endpoints: indices,
                relationships: Vec::new(),
            });
        } else {
            let mut component_by_root = filled(endpoints.len(), None)?;
            for index in 0..endpoints.len() {
                let root = find(&mut sets, index, resources)?;
                let component = *component_by_root[root].get_or_insert_with(|| {
                    components.push(ErComponent::default());
                    components.len() - 1
                });
                try_push(&mut components[component].endpoints, index)?;
            }
            for (index, relation) in relationships.iter().enumerate() {
                let root = find(&mut sets, relation.endpoints[0], resources)?;
                try_push(
                    &mut components[component_by_root[root].unwrap()].relationships,
                    index,
                )?;
            }
        }
        Ok(Self {
            direction,
            endpoints,
            relationships,
            components,
        })
    }
}

fn group_depths(parents: &[Option<usize>], resources: &ResourceContext) -> Result<Vec<usize>> {
    let mut depths = filled(parents.len(), 0usize)?;
    let mut path = reserved(parents.len())?;
    for index in 0..parents.len() {
        let mut next = Some(index);
        let mut depth = 0;
        while let Some(group) = next {
            resources.charge_layout_work(1)?;
            match depths[group] {
                usize::MAX => return Err(unsupported("cyclic ER group membership")),
                0 => {
                    depths[group] = usize::MAX;
                    path.push(group);
                    next = parents[group];
                }
                known => {
                    depth = known;
                    break;
                }
            }
        }
        while let Some(group) = path.pop() {
            resources.checkpoint()?;
            depth = resources.checked_work_add(depth, 1)?;
            resources.check_nesting_depth(depth)?;
            depths[group] = depth;
        }
    }
    Ok(depths)
}

fn routes_in_common_scope(
    mut ends: [usize; 2],
    parents: &[Option<usize>],
    depths: &[usize],
    resources: &ResourceContext,
) -> Result<[usize; 2]> {
    while parents[ends[0]] != parents[ends[1]] {
        resources.charge_layout_work(1)?;
        let depth = |end: usize| parents[end].map_or(0, |parent| depths[parent]);
        let index = usize::from(depth(ends[1]) > depth(ends[0]));
        ends[index] = parents[ends[index]].expect("the deeper endpoint has a parent");
    }
    Ok(ends)
}

fn find(
    sets: &mut [(usize, usize)],
    mut index: usize,
    resources: &ResourceContext,
) -> Result<usize> {
    loop {
        resources.charge_layout_work(1)?;
        let parent = sets[index].0;
        if index == parent {
            return Ok(index);
        }
        sets[index].0 = sets[parent].0;
        index = sets[index].0;
    }
}

fn join(
    sets: &mut [(usize, usize)],
    a: usize,
    b: usize,
    resources: &ResourceContext,
) -> Result<()> {
    let mut a = find(sets, a, resources)?;
    let mut b = find(sets, b, resources)?;
    if a != b {
        if sets[a].1 < sets[b].1 {
            std::mem::swap(&mut a, &mut b);
        }
        sets[b].0 = a;
        sets[a].1 += sets[b].1;
    }
    Ok(())
}

fn parse_direction(raw: &str, feature: &'static str) -> Result<GraphDirection> {
    let raw = raw.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("TB") || raw.eq_ignore_ascii_case("TD") {
        Ok(GraphDirection::TopDown)
    } else if raw.eq_ignore_ascii_case("BT") {
        Ok(GraphDirection::BottomTop)
    } else if raw.eq_ignore_ascii_case("LR") {
        Ok(GraphDirection::LeftRight)
    } else if raw.eq_ignore_ascii_case("RL") {
        Ok(GraphDirection::RightLeft)
    } else {
        Err(unsupported(feature))
    }
}

#[derive(Clone, Copy)]
pub(super) enum Cardinality {
    One,
    Optional,
    OneOrMore,
    ZeroOrMore,
    Parent,
}

impl Cardinality {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "ONLY_ONE" => Ok(Self::One),
            "ZERO_OR_ONE" => Ok(Self::Optional),
            "ONE_OR_MORE" => Ok(Self::OneOrMore),
            "ZERO_OR_MORE" => Ok(Self::ZeroOrMore),
            "MD_PARENT" => Ok(Self::Parent),
            _ => Err(unsupported("unknown ER cardinality markers")),
        }
    }

    pub(super) fn marker(self) -> GraphEdgeMarker {
        GraphEdgeMarker::Terminal {
            ascii: self.glyphs(false),
            unicode: self.glyphs(true),
        }
    }

    pub(super) fn glyphs(self, unicode: bool) -> &'static GraphMarkerGlyphs {
        match self {
            Self::One => &const { marker_glyphs("||", "||", "||") },
            Self::Optional => &const { marker_glyphs("|o", "o|", "o|") },
            Self::OneOrMore => &const { marker_glyphs("}|", "|{", "|{") },
            Self::ZeroOrMore => &const { marker_glyphs("}o", "o{", "o{") },
            Self::Parent if unicode => &const { marker_glyphs("◆", "◆", "◆") },
            Self::Parent => &const { marker_glyphs("<>", "<>", "<>") },
        }
    }
}

const fn marker_glyphs(
    left: &'static str,
    right: &'static str,
    vertical: &'static str,
) -> GraphMarkerGlyphs {
    GraphMarkerGlyphs {
        left,
        right,
        up: vertical,
        down: vertical,
    }
}

pub(super) fn reserved<T>(capacity: usize) -> Result<Vec<T>> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(capacity)
        .map_err(|_| allocation_failed())?;
    Ok(values)
}

fn filled<T: Clone>(length: usize, value: T) -> Result<Vec<T>> {
    let mut values = reserved(length)?;
    values.resize(length, value);
    Ok(values)
}

fn try_push<T>(values: &mut Vec<T>, value: T) -> Result<()> {
    values.try_reserve(1).map_err(|_| allocation_failed())?;
    values.push(value);
    Ok(())
}

pub(super) fn allocation_failed() -> AsciiError {
    AsciiError::allocation_failed(AsciiResourceLimitPhase::LayoutWork.as_str())
}

fn unsupported(feature: &'static str) -> AsciiError {
    AsciiError::UnsupportedFeature {
        diagram_type: "er",
        feature,
    }
}
