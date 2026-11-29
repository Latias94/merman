use crate::resources::OperationWorkMeter;
use crate::route_paint::{Clearance, ObstacleOwner, RoutePaintError};
use merman_model::OperationPhase;
use std::sync::{Mutex, OnceLock, PoisonError};

/// One obstacle inventory and at most one tree for the shared axis routes.
#[derive(Debug, Default)]
pub struct AxisClearance {
    obstacles: Mutex<Option<Vec<(kurbo::Rect, ObstacleOwner)>>>,
    tree: OnceLock<Result<Clearance, RoutePaintError>>,
}

impl AxisClearance {
    /// The layout adapter has already admitted the cost of building the tree.
    pub fn new(obstacles: Vec<(kurbo::Rect, ObstacleOwner)>) -> Self {
        Self {
            obstacles: Mutex::new(Some(obstacles)),
            tree: OnceLock::new(),
        }
    }

    pub fn resolve(&self, work: &OperationWorkMeter) -> crate::Result<&Clearance> {
        self.resolve_with(work, Vec::new)
    }

    /// Builds a previously admitted obstacle inventory on first use.
    pub fn resolve_with(
        &self,
        work: &OperationWorkMeter,
        obstacles: impl FnOnce() -> Vec<(kurbo::Rect, ObstacleOwner)>,
    ) -> crate::Result<&Clearance> {
        self.resolve_with_phase(work, OperationPhase::Layout, obstacles)
    }

    /// Uses the caller's operation phase for the first build's checkpoints.
    pub fn resolve_with_phase(
        &self,
        work: &OperationWorkMeter,
        phase: OperationPhase,
        obstacles: impl FnOnce() -> Vec<(kurbo::Rect, ObstacleOwner)>,
    ) -> crate::Result<&Clearance> {
        let allocation_error = |_| crate::Error::LayoutAllocationFailed { backend: "shoal" };
        if let Some(tree) = self.tree.get() {
            return tree.as_ref().map_err(allocation_error);
        }
        work.checkpoint(phase)?;
        let tree = self.tree.get_or_init(|| {
            let prepared = self
                .obstacles
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            Clearance::new(prepared.unwrap_or_else(obstacles))
        });
        work.checkpoint(phase)?;
        tree.as_ref().map_err(allocation_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::{OperationWorkError, RenderResourcePolicy};

    #[test]
    fn deferred_inventory_is_built_once_and_yields_to_prepared_geometry() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let deferred = AxisClearance::default();
        let first = deferred
            .resolve_with(&work, || {
                vec![(kurbo::Rect::new(0.0, 0.0, 4.0, 4.0), ObstacleOwner::Node(0))]
            })
            .unwrap();
        let next = deferred
            .resolve_with(&work, || panic!("inventory rebuilt"))
            .unwrap();
        assert!(std::ptr::eq(first, next));

        let prepared = AxisClearance::new(Vec::new());
        prepared
            .resolve_with(&work, || panic!("inventory was supplied by placement"))
            .unwrap();
    }

    #[test]
    fn cold_clearance_cancellation_preserves_the_callers_phase() {
        for phase in [OperationPhase::Layout, OperationPhase::Emit] {
            for cancel_before in [true, false] {
                let work =
                    OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
                let deferred = AxisClearance::default();
                work.charge(7).unwrap();
                if cancel_before {
                    work.control().cancel();
                }
                let obstacles = || {
                    assert!(
                        !cancel_before,
                        "cancelled work must not build the inventory"
                    );
                    work.control().cancel();
                    vec![(kurbo::Rect::new(0.0, 0.0, 4.0, 4.0), ObstacleOwner::Node(0))]
                };
                let result = if phase == OperationPhase::Layout {
                    deferred.resolve_with(&work, obstacles)
                } else {
                    deferred.resolve_with_phase(&work, phase, obstacles)
                };
                assert!(matches!(
                    result,
                    Err(crate::Error::Cancelled(error)) if error.phase == phase
                ));
                assert!(matches!(
                    work.checkpoint(OperationPhase::Postprocess),
                    Err(OperationWorkError::Cancelled(error)) if error.phase == phase
                ));
                assert_eq!(work.used(), 7);
            }
        }
    }
}
