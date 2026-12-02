//! Class layout DTOs and their retained label plans.

pub(super) use merman_render_core::{Bounds, LayoutCluster, LayoutEdge, LayoutNode, LayoutPoint};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug)]
pub struct ClassNodeRowMetrics {
    pub members: Vec<merman_render_core::text::TextMetrics>,
    pub methods: Vec<merman_render_core::text::TextMetrics>,
    pub(crate) _retained_reservation:
        Option<merman_render_core::resources::PreparedTextRetainedReservation>,
}

#[derive(Debug)]
#[non_exhaustive]
pub struct ClassPreparedHtmlLabel {
    pub metrics: merman_render_core::text::TextMetrics,
    pub max_width_px: i64,
    pub xhtml: String,
    pub(super) math: Option<super::ClassPreparedMath>,
    pub(super) unprepared_math: bool,
}

impl ClassPreparedHtmlLabel {
    pub(super) fn prepared_xhtml(&self) -> Option<&str> {
        if let Some(math) = &self.math {
            Some(math.label.browser_xhtml())
        } else {
            (!self.unprepared_math).then_some(&self.xhtml)
        }
    }
}

#[derive(Debug)]
pub struct ClassPreparedHtmlNodeLabels {
    pub title: ClassPreparedHtmlLabel,
    pub annotation: Option<ClassPreparedHtmlLabel>,
    pub members: Vec<ClassPreparedHtmlLabel>,
    pub methods: Vec<ClassPreparedHtmlLabel>,
    pub(crate) _retained_reservation:
        Option<merman_render_core::resources::PreparedTextRetainedReservation>,
}

impl ClassPreparedHtmlNodeLabels {
    pub(super) fn labels(&self) -> impl Iterator<Item = &ClassPreparedHtmlLabel> {
        std::iter::once(&self.title)
            .chain(&self.annotation)
            .chain(&self.members)
            .chain(&self.methods)
    }
}

/// Prepared labels share ownership through `Arc` without copying their admitted allocations.
#[derive(Debug)]
pub enum ClassNodeLabelPlan {
    RowMetrics(ClassNodeRowMetrics),
    PreparedHtml(ClassPreparedHtmlNodeLabels),
}

impl ClassNodeLabelPlan {
    pub(super) fn math_labels(&self) -> impl Iterator<Item = &super::ClassPreparedMath> {
        let html = match self {
            Self::PreparedHtml(labels) => Some(labels),
            Self::RowMetrics(_) => None,
        };
        html.into_iter()
            .flat_map(ClassPreparedHtmlNodeLabels::labels)
            .filter_map(|label| label.math.as_ref())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClassDiagramLayout {
    pub nodes: Vec<LayoutNode>,
    pub edges: Vec<LayoutEdge>,
    pub clusters: Vec<LayoutCluster>,
    pub bounds: Option<Bounds>,
    /// Whether SVG emission follows Mermaid's registered ELK renderer DOM structure.
    #[serde(skip)]
    pub uses_elk_adapter_dom: bool,
    #[serde(skip)]
    pub class_label_plans_by_id: FxHashMap<String, Arc<ClassNodeLabelPlan>>,
    /// DOM ownership produced by the same recursive Dagre preparation that owns layout.
    ///
    /// Compatibility layout JSON remains flat, while SVG rendering consumes this typed tree so it
    /// never has to reconstruct extracted namespace roots from the semantic model.
    #[serde(skip)]
    pub render_tree: ClassRenderTree,
}

#[derive(Debug, Clone, Default)]
pub struct ClassRenderRoot {
    pub namespace_id: Option<String>,
    pub cluster_ids: Vec<String>,
    pub edge_ids: Vec<String>,
    pub items: Vec<ClassRenderItem>,
}

#[cfg(any(
    feature = "layout-elk",
    feature = "layout-grid",
    feature = "layout-shoal"
))]
impl ClassRenderRoot {
    #[doc(hidden)]
    pub fn order_namespace_backgrounds(
        &mut self,
        parent: impl Fn(usize) -> Option<usize>,
        mut work: Option<&mut merman_render_core::layout_work::OperationLayoutWorkControl>,
    ) -> merman_render_core::Result<()> {
        let count = self.cluster_ids.len();
        if count < 2 {
            return Ok(());
        }
        let mut charge = |units| match work.as_deref_mut() {
            Some(work) => work.charge_adapter(units),
            None => Ok(()),
        };
        charge(count)?;
        if !(0..count).any(|index| parent(index).is_some_and(|parent| parent >= index)) {
            return Ok(());
        }

        let allocation_error = |_| merman_render_core::Error::InvalidModel {
            message: "failed to reserve Class namespace paint order".to_string(),
        };
        let mut state = Vec::new();
        state.try_reserve_exact(count).map_err(allocation_error)?;
        state.resize(count, 0_u8);
        let mut chain = Vec::new();
        chain.try_reserve_exact(count).map_err(allocation_error)?;
        let mut ordered = Vec::new();
        ordered.try_reserve_exact(count).map_err(allocation_error)?;

        for index in 0..count {
            let mut next = Some(index);
            while let Some(slot) = next {
                charge(1)?;
                match state.get_mut(slot) {
                    Some(state) if *state == 0 => {
                        *state = 1;
                        chain.push(slot);
                        next = parent(slot);
                    }
                    Some(2) => break,
                    _ => {
                        return Err(merman_render_core::Error::InvalidModel {
                            message: "invalid Class namespace paint hierarchy".to_string(),
                        });
                    }
                }
            }
            while let Some(slot) = chain.pop() {
                charge(1)?;
                state[slot] = 2;
                ordered.push(std::mem::take(&mut self.cluster_ids[slot]));
            }
        }
        self.cluster_ids = ordered;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClassRenderRootId(pub usize);

#[derive(Debug, Clone)]
pub struct ClassRenderTree {
    pub roots: Vec<ClassRenderRoot>,
    pub top: ClassRenderRootId,
}

impl Default for ClassRenderTree {
    fn default() -> Self {
        Self {
            roots: vec![ClassRenderRoot::default()],
            top: ClassRenderRootId(0),
        }
    }
}

#[derive(Debug, Clone)]
pub enum ClassRenderItem {
    Node(String),
    Subgraph(ClassRenderRootId),
}
