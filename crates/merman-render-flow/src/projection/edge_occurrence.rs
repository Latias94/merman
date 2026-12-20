use merman_model::families::flowchart::render_graph::RenderEdge as FlowEdge;
use merman_render_core::{Error, LayoutEdge, Result};

use super::FlowchartEdgeKey;
use crate::hierarchy::swimlane::FlowSwimlaneHierarchy;
use std::collections::HashMap;
use std::sync::Arc;

/// Atomic ownership ledger aligned with a prepared layout's renderable edges.
///
/// Keeping the typed keys behind this family-owned seam prevents public Mermaid ids and naked
/// `usize` sidecars from becoming competing sources of occurrence identity.
#[derive(Debug, Clone, Default)]
pub struct FlowchartEdgeOwners {
    keys: Vec<FlowchartEdgeKey>,
    solved_node_parents: Option<Vec<Option<u32>>>,
    swimlane_hierarchy: Option<Arc<FlowSwimlaneHierarchy>>,
}

impl FlowchartEdgeOwners {
    pub fn new(keys: Vec<FlowchartEdgeKey>) -> Self {
        Self {
            keys,
            solved_node_parents: None,
            swimlane_hierarchy: None,
        }
    }

    #[doc(hidden)]
    pub fn with_solved_node_parents(mut self, parents: Vec<Option<u32>>) -> Self {
        self.solved_node_parents = Some(parents);
        self
    }

    pub(crate) fn solved_node_parents(&self) -> Option<&[Option<u32>]> {
        self.solved_node_parents.as_deref()
    }

    #[cfg(all(
        feature = "layout-swimlane",
        any(feature = "diagram-flowchart", feature = "diagram-swimlane")
    ))]
    pub(crate) fn with_swimlane_hierarchy(mut self, hierarchy: FlowSwimlaneHierarchy) -> Self {
        self.swimlane_hierarchy = Some(Arc::new(hierarchy));
        self
    }

    pub(crate) fn swimlane_hierarchy(&self) -> Option<&FlowSwimlaneHierarchy> {
        self.swimlane_hierarchy.as_deref()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn from_semantic_indices(indices: impl IntoIterator<Item = usize>) -> Self {
        Self::new(indices.into_iter().map(FlowchartEdgeKey::new).collect())
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = FlowchartEdgeKey> + '_ {
        self.keys.iter().copied()
    }

    /// Returns `None` for complete, ordered regular ownership. Otherwise the
    /// validated occurrence map also serves as semantic owner membership.
    pub fn validate(
        &self,
        layout_edges: &[LayoutEdge],
        semantic_edges: &[FlowEdge],
    ) -> Result<Option<HashMap<usize, u8>>> {
        self.validate_bindings(layout_edges.len(), semantic_edges, |index| {
            Some(layout_edges[index].id.as_str())
        })
    }

    #[cfg(feature = "canonical-edge-paint")]
    pub fn validate_projected(
        &self,
        edge_count: usize,
        semantic_edges: &[FlowEdge],
    ) -> Result<Option<HashMap<usize, u8>>> {
        self.validate_bindings(edge_count, semantic_edges, |_| None)
    }

    fn validate_bindings<'a>(
        &self,
        edge_count: usize,
        semantic_edges: &[FlowEdge],
        layout_id: impl Fn(usize) -> Option<&'a str>,
    ) -> Result<Option<HashMap<usize, u8>>> {
        const REGULAR_OCCURRENCE: u8 = 0b1000;

        if self.len() != edge_count {
            return Err(Error::InvalidModel {
                message: format!(
                    "Flowchart layout edge-owner count {} does not match edge count {edge_count}",
                    self.len(),
                ),
            });
        }

        let mut owner_occurrences =
            (self.len() != semantic_edges.len()).then(|| HashMap::with_capacity(self.len()));
        for (layout_index, key) in self.iter().enumerate() {
            let id = layout_id(layout_index);
            let Some(semantic_edge) = semantic_edges.get(key.semantic_index()) else {
                return Err(Error::InvalidModel {
                    message: if let Some(id) = id {
                        format!(
                            "Flowchart layout edge `{id}` references missing semantic owner {}",
                            key.semantic_index()
                        )
                    } else {
                        format!(
                            "Flowchart layout edge {layout_index} references missing semantic owner {}",
                            key.semantic_index()
                        )
                    },
                });
            };
            let (expected_id, occurrence_bit) = match key.self_loop_segment_order() {
                None => (
                    std::borrow::Cow::Borrowed(semantic_edge.id.as_str()),
                    REGULAR_OCCURRENCE,
                ),
                Some(order @ 0..=2) if id.is_some() && semantic_edge.from == semantic_edge.to => {
                    let suffix = match order {
                        0 => "1",
                        1 => "mid",
                        _ => "2",
                    };
                    (
                        std::borrow::Cow::Owned(format!(
                            "{}-cyclic-special-{suffix}",
                            semantic_edge.from
                        )),
                        1_u8 << order,
                    )
                }
                Some(_) => {
                    return Err(Error::InvalidModel {
                        message: format!(
                            "Flowchart layout has an invalid self-loop segment occurrence {key:?}"
                        ),
                    });
                }
            };
            if let Some(id) = id
                && id != expected_id.as_ref()
            {
                return Err(Error::InvalidModel {
                    message: format!(
                        "Flowchart layout edge `{id}` is not bound to semantic owner {} (`{}`)",
                        key.semantic_index(),
                        expected_id
                    ),
                });
            }
            if owner_occurrences.is_none() && key == FlowchartEdgeKey::new(layout_index) {
                continue;
            }
            let occurrences = owner_occurrences
                .get_or_insert_with(|| {
                    let mut owners = HashMap::with_capacity(self.len());
                    owners.extend((0..layout_index).map(|index| (index, REGULAR_OCCURRENCE)));
                    owners
                })
                .entry(key.semantic_index())
                .or_default();
            if *occurrences & occurrence_bit != 0 {
                return Err(Error::InvalidModel {
                    message: format!("Flowchart layout contains duplicate edge occurrence {key:?}"),
                });
            }
            *occurrences |= occurrence_bit;
        }
        if let Some(owners) = &owner_occurrences {
            for (&semantic_index, &occurrences) in owners {
                if !matches!(occurrences, 0b0111 | REGULAR_OCCURRENCE) {
                    return Err(Error::InvalidModel {
                        message: format!(
                            "Flowchart semantic owner {semantic_index} has incomplete or mixed render occurrences"
                        ),
                    });
                }
            }
        }
        Ok(owner_occurrences)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn semantic_edge(id: &str) -> FlowEdge {
        FlowEdge {
            id: id.into(),
            from: format!("{id}-from").into(),
            to: format!("{id}-to").into(),
            label: None,
            label_type: None,
            edge_type: None,
            arrow: String::new().into(),
            start_marker: Default::default(),
            end_marker: Default::default(),
            is_user_defined_id: false,
            stroke: None,
            stroke_kind: Default::default(),
            visibility: Default::default(),
            interpolate: None,
            classes: Vec::new(),
            style: Vec::new(),
            animate: None,
            animation: None,
            step: None,
            length: 1,
        }
    }

    fn layout_edge(id: &str) -> LayoutEdge {
        LayoutEdge {
            id: id.to_string(),
            from: format!("{id}-from"),
            to: format!("{id}-to"),
            from_cluster: None,
            to_cluster: None,
            points: Vec::new(),
            label: None,
            start_label_left: None,
            start_label_right: None,
            end_label_left: None,
            end_label_right: None,
            start_marker: None,
            end_marker: None,
            stroke_dasharray: None,
        }
    }

    #[test]
    fn owner_ledger_rejects_missing_out_of_range_and_duplicate_bindings() {
        let semantic = vec![semantic_edge("same"), semantic_edge("same")];
        let layout = vec![layout_edge("same"), layout_edge("same")];

        let missing = FlowchartEdgeOwners::new(vec![FlowchartEdgeKey::new(0)]);
        assert!(missing.validate(&layout, &semantic).is_err());

        let out_of_range =
            FlowchartEdgeOwners::new(vec![FlowchartEdgeKey::new(0), FlowchartEdgeKey::new(2)]);
        assert!(out_of_range.validate(&layout, &semantic).is_err());

        let duplicate =
            FlowchartEdgeOwners::new(vec![FlowchartEdgeKey::new(0), FlowchartEdgeKey::new(0)]);
        assert!(matches!(
            duplicate.validate(&layout, &semantic),
            Err(Error::InvalidModel { message })
                if message.contains("duplicate edge occurrence")
        ));
        assert!(matches!(
            duplicate.validate(&[layout_edge("same"), layout_edge("other")], &semantic),
            Err(Error::InvalidModel { message })
                if message.contains("is not bound to semantic owner 0")
        ));

        let wrong_binding = FlowchartEdgeOwners::from_semantic_indices([0]);
        assert!(
            wrong_binding
                .validate(&[layout_edge("other")], &semantic)
                .is_err()
        );
    }

    #[test]
    fn owner_ledger_accepts_distinct_occurrences_with_the_same_raw_id() {
        let semantic = vec![semantic_edge("same"), semantic_edge("same")];
        let layout = vec![layout_edge("same"), layout_edge("same")];
        let owners =
            FlowchartEdgeOwners::new(vec![FlowchartEdgeKey::new(0), FlowchartEdgeKey::new(1)]);

        assert!(owners.validate(&layout, &semantic).unwrap().is_none());
    }

    #[test]
    fn owner_ledger_keeps_membership_for_sparse_and_late_reordered_keys() {
        let semantic = ["first", "second", "third", "last"].map(semantic_edge);
        let layout = ["first", "second", "last", "third"].map(layout_edge);
        let owners = FlowchartEdgeOwners::from_semantic_indices([0, 1, 3, 2]);
        let coverage = owners.validate(&layout, &semantic).unwrap().unwrap();
        assert_eq!(coverage.len(), 4);
        assert!((0..4).all(|index| coverage.contains_key(&index)));

        let owners = FlowchartEdgeOwners::from_semantic_indices([0, 1, 3]);
        let coverage = owners.validate(&layout[..3], &semantic).unwrap().unwrap();
        assert_eq!(coverage.len(), 3);
        assert!([0, 1, 3].iter().all(|index| coverage.contains_key(index)));
    }

    fn self_loop_layout() -> (FlowEdge, Vec<LayoutEdge>) {
        let mut semantic = semantic_edge("loop");
        semantic.from = "A".into();
        semantic.to = "A".into();
        let helpers = super::super::flowchart_self_loop_helper_edges(&semantic);
        let layout = [helpers.edge1, helpers.edge_mid, helpers.edge2]
            .into_iter()
            .map(|helper| {
                let mut layout = layout_edge(&helper.id);
                layout.from = helper.from.into();
                layout.to = helper.to.into();
                layout
            })
            .collect();
        (semantic, layout)
    }

    #[test]
    fn self_loop_segments_have_distinct_occurrences_and_one_semantic_owner() {
        let (semantic, layout) = self_loop_layout();
        let keys = (0..3)
            .map(|order| FlowchartEdgeKey::self_loop_segment(0, order))
            .collect::<Vec<_>>();
        assert_eq!(keys.iter().copied().collect::<HashSet<_>>().len(), 3);
        assert!(keys.iter().all(|key| key.semantic_index() == 0));
        assert!(!keys.contains(&FlowchartEdgeKey::new(0)));
        let coverage = FlowchartEdgeOwners::new(keys)
            .validate(&layout, &[semantic])
            .unwrap()
            .unwrap();
        assert_eq!(coverage.len(), 1);
        assert!(coverage.contains_key(&0));
    }

    #[test]
    fn self_loop_owner_ledger_rejects_partial_mixed_duplicate_and_wrong_segments() {
        let (semantic, layout) = self_loop_layout();
        let keys = (0..3)
            .map(|order| FlowchartEdgeKey::self_loop_segment(0, order))
            .collect::<Vec<_>>();
        let semantic_edges = [semantic];
        for partial_count in [1, 2] {
            assert!(
                FlowchartEdgeOwners::new(keys[..partial_count].to_vec())
                    .validate(&layout[..partial_count], &semantic_edges)
                    .is_err()
            );
        }

        let mut mixed_layout = layout.clone();
        mixed_layout.push(layout_edge("loop"));
        let mut mixed_keys = keys.clone();
        mixed_keys.push(FlowchartEdgeKey::new(0));
        assert!(
            FlowchartEdgeOwners::new(mixed_keys)
                .validate(&mixed_layout, &semantic_edges)
                .is_err()
        );

        let mut duplicate_layout = layout.clone();
        duplicate_layout.push(layout[0].clone());
        let mut duplicate_keys = keys.clone();
        duplicate_keys.push(keys[0]);
        assert!(
            FlowchartEdgeOwners::new(duplicate_keys)
                .validate(&duplicate_layout, &semantic_edges)
                .is_err()
        );

        let mut invalid_keys = keys.clone();
        invalid_keys[0] = FlowchartEdgeKey::self_loop_segment(0, 3);
        assert!(
            FlowchartEdgeOwners::new(invalid_keys)
                .validate(&layout, &semantic_edges)
                .is_err()
        );

        let mut swapped_layout = layout.clone();
        swapped_layout.swap(0, 1);
        assert!(
            FlowchartEdgeOwners::new(keys)
                .validate(&swapped_layout, &semantic_edges)
                .is_err()
        );
    }

    #[test]
    fn authored_edges_cannot_claim_generated_self_loop_segment_identity() {
        let semantic = semantic_edge("A-cyclic-special-1");
        let layout = [layout_edge(&semantic.id)];
        assert!(
            FlowchartEdgeOwners::new(vec![FlowchartEdgeKey::self_loop_segment(0, 0)])
                .validate(&layout, &[semantic])
                .is_err()
        );
    }
}
