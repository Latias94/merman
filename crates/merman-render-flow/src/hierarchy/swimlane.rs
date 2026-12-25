use merman_model::OperationPhase;
use merman_render_core::{
    Error, Result, SwimlaneLaneLayout, SwimlaneNodeLayout, resources::OperationWorkMeter,
};
use rustc_hash::{FxHashMap, FxHashSet};

#[cfg(all(
    feature = "layout-swimlane",
    any(feature = "diagram-flowchart", feature = "diagram-swimlane")
))]
use crate::{projection::FlowchartRenderModelRef, swimlane::working::WorkingNode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(all(
        feature = "layout-swimlane",
        any(feature = "diagram-flowchart", feature = "diagram-swimlane")
    )),
    allow(dead_code)
)]
pub(crate) enum SwimlaneGroupKind {
    Lane,
    Pool,
    Cluster,
}

impl SwimlaneGroupKind {
    pub(crate) fn is_shell(self) -> bool {
        matches!(self, Self::Lane | Self::Pool)
    }
}

/// Accepted source containment and terminal group roles shared by Swimlane layout and paint.
#[derive(Debug, Default)]
pub(crate) struct FlowSwimlaneHierarchy {
    parents: FxHashMap<String, String>,
    groups: FxHashMap<String, SwimlaneGroupKind>,
}

#[cfg(all(
    feature = "layout-swimlane",
    any(feature = "diagram-flowchart", feature = "diagram-swimlane")
))]
fn try_copy_id(id: &str) -> Result<String> {
    let mut copy = String::new();
    copy.try_reserve_exact(id.len())
        .map_err(|_| Error::layout_allocation_failed("swimlane hierarchy"))?;
    copy.push_str(id);
    Ok(copy)
}

impl FlowSwimlaneHierarchy {
    #[cfg(all(
        feature = "layout-swimlane",
        any(feature = "diagram-flowchart", feature = "diagram-swimlane")
    ))]
    pub(crate) fn prepare(
        model: FlowchartRenderModelRef<'_>,
        work: &OperationWorkMeter,
    ) -> Result<Self> {
        work.checkpoint(OperationPhase::Layout)?;
        let mut forest: FxHashMap<&str, &str> = FxHashMap::default();
        let mut child_counts: FxHashMap<&str, usize> = FxHashMap::default();
        'candidates: for (child, parent) in model.membership_candidates() {
            work.charge(1)?;
            let prior = forest.get(child).copied();
            if child == parent || prior == Some(parent) {
                continue;
            }
            if child_counts.get(child).copied().unwrap_or(0) > 0 {
                let mut ancestor = forest.get(parent).copied();
                while let Some(id) = ancestor {
                    work.charge(1)?;
                    if id == child {
                        continue 'candidates;
                    }
                    ancestor = forest.get(id).copied();
                }
            }
            if prior.is_none() {
                forest
                    .try_reserve(1)
                    .map_err(|_| Error::layout_allocation_failed("swimlane hierarchy"))?;
            }
            if !child_counts.contains_key(parent) {
                child_counts
                    .try_reserve(1)
                    .map_err(|_| Error::layout_allocation_failed("swimlane hierarchy"))?;
            }
            if let Some(prior) = forest.insert(child, parent) {
                *child_counts.get_mut(prior).expect("accepted parent") -= 1;
            }
            *child_counts.entry(parent).or_insert(0) += 1;
        }

        work.charge(forest.len())?;
        let mut parents = FxHashMap::default();
        parents
            .try_reserve(forest.len())
            .map_err(|_| Error::layout_allocation_failed("swimlane hierarchy"))?;
        for (child, parent) in forest {
            if !model.is_subgraph_collapsed(parent) {
                parents.insert(try_copy_id(child)?, try_copy_id(parent)?);
            }
        }
        Ok(Self {
            parents,
            groups: FxHashMap::default(),
        })
    }

    #[cfg(all(
        feature = "layout-swimlane",
        any(feature = "diagram-flowchart", feature = "diagram-swimlane")
    ))]
    pub(crate) fn parent(&self, id: &str) -> Option<&str> {
        self.parents.get(id).map(String::as_str)
    }

    #[cfg(all(
        feature = "layout-swimlane",
        any(feature = "diagram-flowchart", feature = "diagram-swimlane")
    ))]
    pub(crate) fn record_groups(
        &mut self,
        nodes: &indexmap::IndexMap<String, WorkingNode>,
        canonical: bool,
        work: &OperationWorkMeter,
    ) -> Result<()> {
        work.charge(nodes.len())?;
        let mut with_children = FxHashSet::default();
        for parent in nodes.values().filter_map(|node| node.parent_id.as_deref()) {
            if !with_children.contains(parent) {
                with_children
                    .try_reserve(1)
                    .map_err(|_| Error::layout_allocation_failed("swimlane hierarchy"))?;
                with_children.insert(parent);
            }
        }
        work.charge(nodes.len())?;
        for group in nodes.values().filter(|node| node.is_group()) {
            let kind = match group.shape.as_str() {
                "swimlane" => SwimlaneGroupKind::Lane,
                "pool" => SwimlaneGroupKind::Pool,
                _ if canonical || with_children.contains(group.id.as_str()) => {
                    SwimlaneGroupKind::Cluster
                }
                _ => continue,
            };
            self.groups
                .try_reserve(1)
                .map_err(|_| Error::layout_allocation_failed("swimlane hierarchy"))?;
            self.groups.insert(try_copy_id(&group.id)?, kind);
        }
        Ok(())
    }

    pub(crate) fn group_kind(&self, id: &str) -> Option<SwimlaneGroupKind> {
        self.groups.get(id).copied()
    }

    pub(crate) fn project<'a>(
        &'a self,
        nodes: &'a [SwimlaneNodeLayout],
        lanes: &'a [SwimlaneLaneLayout],
        canonical: bool,
        rendered_groups: &mut FxHashSet<&'a str>,
        work: &OperationWorkMeter,
        phase: OperationPhase,
    ) -> Result<FxHashMap<&'a str, &'a str>> {
        work.charge_work(self.groups.len(), phase)?;
        rendered_groups.clear();
        rendered_groups
            .try_reserve(self.groups.len())
            .map_err(|_| Error::layout_allocation_failed("swimlane hierarchy"))?;
        rendered_groups.extend(self.groups.keys().map(String::as_str));
        work.charge_work(self.parents.len(), phase)?;
        let mut parents = FxHashMap::default();
        parents
            .try_reserve(self.parents.len())
            .map_err(|_| Error::layout_allocation_failed("swimlane hierarchy"))?;
        parents.extend(
            self.parents
                .iter()
                .map(|(child, parent)| (child.as_str(), parent.as_str())),
        );
        if canonical {
            let count = lanes
                .len()
                .checked_add(nodes.len())
                .ok_or_else(|| work.arithmetic_overflow())?;
            work.charge_work(count, phase)?;
            for (id, parent) in lanes
                .iter()
                .map(|lane| (&lane.id, lane.parent_id.as_deref()))
                .chain(
                    nodes
                        .iter()
                        .map(|node| (&node.id, node.parent_id.as_deref())),
                )
            {
                if let Some(parent) = parent {
                    if !parents.contains_key(id.as_str()) {
                        parents
                            .try_reserve(1)
                            .map_err(|_| Error::layout_allocation_failed("swimlane hierarchy"))?;
                    }
                    parents.insert(id.as_str(), parent);
                } else {
                    parents.remove(id.as_str());
                }
            }
        }
        Ok(parents)
    }
}

#[cfg(all(
    test,
    feature = "layout-swimlane",
    any(feature = "diagram-flowchart", feature = "diagram-swimlane")
))]
mod tests {
    use super::*;
    use crate::projection::FlowchartEdgeOwners;
    use merman_model::families::flowchart::{
        FlowchartRenderContext, render_graph::RenderGraph as FlowchartModel,
    };
    use merman_render_core::{
        Error,
        resources::{RenderResourcePolicy, ResourceLimitId},
    };

    #[test]
    fn swimlane_forest_charges_candidates_and_cycle_walk_and_reuses_accepted_parents() {
        let model: FlowchartModel = serde_json::from_value(serde_json::json!({
            "nodes": [],
            "edges": [],
            "subgraphs": [
                {"id": "inner", "title": "Inner", "nodes": ["outer"]},
                {"id": "middle", "title": "Middle", "nodes": ["inner"]},
                {"id": "outer", "title": "Outer", "nodes": ["middle"]},
                {"id": "root", "title": "Root", "nodes": ["outer"]}
            ]
        }))
        .unwrap();
        let context = FlowchartRenderContext::default();
        let model = FlowchartRenderModelRef::new(&model, &context);
        let meter = |limit| {
            OperationWorkMeter::new(
                RenderResourcePolicy::unbounded_for_trusted_input()
                    .with_limit(ResourceLimitId::MaxLayoutWorkUnits, limit)
                    .unwrap(),
            )
        };

        for limit in [3, 5] {
            let work = meter(limit);
            let failure = FlowSwimlaneHierarchy::prepare(model, &work).unwrap_err();
            assert!(matches!(
                failure,
                Error::ResourceLimitExceeded(error)
                    if error.limit == "max_layout_work_units"
                        && error.actual == limit + 1
            ));
            assert_eq!(work.used(), limit);
        }

        let work = meter(8);
        let failure = FlowSwimlaneHierarchy::prepare(model, &work).unwrap_err();
        assert!(matches!(
            failure,
            Error::ResourceLimitExceeded(error) if error.actual == 9
        ));
        assert_eq!(work.used(), 6);

        let work = meter(9);
        let hierarchy = FlowSwimlaneHierarchy::prepare(model, &work).unwrap();
        assert_eq!(work.used(), 9);
        assert_eq!(hierarchy.parent("outer"), Some("root"));
        assert_eq!(hierarchy.parent("middle"), Some("outer"));
        assert_eq!(hierarchy.parent("inner"), Some("middle"));
        assert_eq!(hierarchy.parent("root"), None);

        let owners = FlowchartEdgeOwners::default().with_swimlane_hierarchy(hierarchy);
        for phase in [OperationPhase::Layout, OperationPhase::Emit] {
            let projected_owners = owners.clone();
            let work = meter(3);
            let parents = projected_owners
                .swimlane_hierarchy()
                .unwrap()
                .project(&[], &[], false, &mut FxHashSet::default(), &work, phase)
                .unwrap();
            assert_eq!(parents["outer"], "root");
            assert_eq!(parents["middle"], "outer");
            assert_eq!(parents["inner"], "middle");
            assert_eq!(work.used(), 3);
        }
    }
}
