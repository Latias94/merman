use crate::resources::OperationWorkMeter;
use crate::route_paint::{Clearance, ObstacleOwner, RoutePaintWork};
use merman_model::OperationPhase;
use std::sync::{Mutex, OnceLock, PoisonError};

/// One obstacle inventory and at most one tree for the shared axis routes.
#[derive(Debug, Default)]
pub struct AxisClearance {
    obstacles: Mutex<Option<Vec<(kurbo::Rect, ObstacleOwner)>>>,
    tree: OnceLock<Clearance>,
}

impl AxisClearance {
    /// Takes the already prepared geometry. The tree is built on the first guarded paint.
    pub fn new(obstacles: Vec<(kurbo::Rect, ObstacleOwner)>) -> Self {
        Self {
            obstacles: Mutex::new(Some(obstacles)),
            tree: OnceLock::new(),
        }
    }

    pub fn resolve(&self, work: &OperationWorkMeter) -> crate::Result<&Clearance> {
        self.resolve_with(work, || Ok(Vec::new()))
    }

    /// Builds a previously admitted obstacle inventory on first use.
    pub fn resolve_with(
        &self,
        work: &OperationWorkMeter,
        obstacles: impl FnOnce() -> crate::Result<Vec<(kurbo::Rect, ObstacleOwner)>>,
    ) -> crate::Result<&Clearance> {
        self.resolve_with_phase(work, OperationPhase::Layout, obstacles)
    }

    /// Uses the caller's operation phase for the first build's checkpoints.
    pub fn resolve_with_phase(
        &self,
        work: &OperationWorkMeter,
        phase: OperationPhase,
        obstacles: impl FnOnce() -> crate::Result<Vec<(kurbo::Rect, ObstacleOwner)>>,
    ) -> crate::Result<&Clearance> {
        work.checkpoint(phase)?;
        if let Some(tree) = self.tree.get() {
            return Ok(tree);
        }
        let mut prepared = self
            .obstacles
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(tree) = self.tree.get() {
            work.checkpoint(phase)?;
            return Ok(tree);
        }
        let paint = RoutePaintWork::new(work, phase);
        let inventory = match prepared.as_ref() {
            Some(values) => {
                let mut copy = Vec::new();
                paint.reserve(&mut copy, values.len())?;
                copy.extend_from_slice(values);
                copy
            }
            None => obstacles()?,
        };
        #[cfg(feature = "layout-shoal")]
        let tree = {
            let mut control = paint;
            Clearance::new_with_control(inventory, &mut control)
                .map_err(|error| paint.map_clearance_error(error))?
        };
        #[cfg(not(feature = "layout-shoal"))]
        let tree = {
            paint.charge(inventory.len())?;
            Clearance::new(inventory).map_err(|error| paint.map_error(error, None))?
        };
        work.checkpoint(phase)?;
        let tree = self.tree.get_or_init(|| tree);
        *prepared = None;
        Ok(tree)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::{OperationWorkError, RenderResourcePolicy, ResourceLimitId};

    #[test]
    fn deferred_inventory_is_built_once_and_yields_to_prepared_geometry() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let deferred = AxisClearance::default();
        let first = deferred
            .resolve_with(&work, || {
                Ok(vec![(
                    kurbo::Rect::new(0.0, 0.0, 4.0, 4.0),
                    ObstacleOwner::Node(0),
                )])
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
                    Ok(vec![(
                        kurbo::Rect::new(0.0, 0.0, 4.0, 4.0),
                        ObstacleOwner::Node(0),
                    )])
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

    #[test]
    fn a_rejected_index_build_does_not_poison_retained_geometry() {
        let policy = RenderResourcePolicy::unbounded_for_trusted_input();
        let constrained = OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 1)
                .unwrap(),
        );
        let inventory = vec![
            (kurbo::Rect::new(0.0, 0.0, 4.0, 4.0), ObstacleOwner::Node(0)),
            (
                kurbo::Rect::new(9.0, 0.0, 14.0, 4.0),
                ObstacleOwner::Node(1),
            ),
        ];
        let index = AxisClearance::new(inventory.clone());
        assert!(matches!(
            index.resolve(&constrained),
            Err(crate::Error::ResourceLimitExceeded { .. })
        ));
        let healthy = OperationWorkMeter::new(policy);
        assert_eq!(
            index.resolve(&healthy).unwrap(),
            &Clearance::new(inventory).unwrap()
        );
        assert!(healthy.used() >= 2);
    }
}
