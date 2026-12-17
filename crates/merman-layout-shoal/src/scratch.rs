use crate::flat::Expanded;
use crate::work::{LayoutError, LayoutResult};

pub(crate) fn clear_reserve<T>(values: &mut Vec<T>, len: usize) -> LayoutResult<()> {
    values.clear();
    values
        .try_reserve_exact(len)
        .map_err(|_| LayoutError::AllocationLimit)
}

/// Retention budgets use canonical 64-bit element weights on every target.
pub(crate) trait RetainedWeight {
    const WEIGHT: usize;
}

macro_rules! retention_weights {
    ($($element:ty => $weight:expr),+ $(,)?) => {$ (
        impl $crate::scratch::RetainedWeight for $element {
            const WEIGHT: usize = $weight;
        }
        const _: () = assert!(size_of::<$element>() <= $weight);
    )+ };
}
pub(crate) use retention_weights;

retention_weights! {
    bool => 1,
    u8 => 1,
    u32 => 4,
    i32 => 4,
    f32 => 4,
    u64 => 8,
    i64 => 8,
    f64 => 8,
    usize => 8,
    (u32, u32) => 8,
    (usize, usize) => 16,
    (f64, f32) => 16,
    (f64, f64) => 16,
    Option<u32> => 8,
    Option<u64> => 16,
    Option<usize> => 16,
    Option<(f64, f64)> => 24,
}

impl<T> RetainedWeight for Vec<T> {
    const WEIGHT: usize = 24;
}
const _: () = assert!(size_of::<Vec<u8>>() <= Vec::<u8>::WEIGHT);

impl<T: RetainedWeight, const N: usize> RetainedWeight for [T; N] {
    const WEIGHT: usize = T::WEIGHT * N;
}

pub(crate) fn capacity_bytes<T: RetainedWeight>(values: &Vec<T>) -> usize {
    values.capacity().saturating_mul(T::WEIGHT)
}

/// Reusable layout arrays and accepted editor geometry, bounded between solves and after errors.
#[derive(Debug)]
pub struct LayoutScratch {
    retention: Retention,
    expanded: Expanded,
}

#[derive(Clone, Copy, Debug)]
enum Retention {
    Workspace(usize),
    EmptyRows(usize),
}

impl Default for LayoutScratch {
    fn default() -> Self {
        Self::with_max_retained_bytes(2 * 1024 * 1024)
    }
}
impl LayoutScratch {
    /// Creates a reusable scratch workspace whose retained allocations are capped at `max_retained_bytes`.
    pub fn with_max_retained_bytes(max_retained_bytes: usize) -> Self {
        Self {
            retention: Retention::Workspace(max_retained_bytes),
            expanded: Expanded::default(),
        }
    }

    /// Keeps only empty rank and edge-chain rows between independent layouts.
    #[doc(hidden)]
    pub fn with_max_retained_row_bytes(max_retained_bytes: usize) -> Self {
        Self {
            retention: Retention::EmptyRows(max_retained_bytes),
            expanded: Expanded::default(),
        }
    }
    /// Retained storage charged against the same budget on all targets.
    pub fn retained_bytes(&self) -> usize {
        self.expanded
            .retained_bytes()
            .saturating_add(self.expanded.component_cache.retained_bytes())
    }

    pub(crate) fn frame(&mut self) -> Frame<'_> {
        Frame {
            expanded: &mut self.expanded,
            retention: self.retention,
        }
    }
}
pub(crate) struct Frame<'a> {
    pub(crate) expanded: &'a mut Expanded,
    retention: Retention,
}
impl Frame<'_> {
    pub(crate) fn begin_components(&mut self) {
        if let Retention::Workspace(limit) = self.retention {
            self.expanded.component_cache.begin(limit);
        }
    }

    #[cfg_attr(not(feature = "adaptive"), allow(dead_code))]
    pub(crate) fn pause_components(&mut self) {
        self.expanded.component_cache.pause();
    }

    pub(crate) fn commit_components(&mut self, nodes: &[crate::Rect]) {
        self.expanded.component_cache.commit(nodes);
    }
}

impl Drop for Frame<'_> {
    fn drop(&mut self) {
        let limit = match self.retention {
            Retention::Workspace(limit) => limit,
            Retention::EmptyRows(limit) => {
                self.expanded.retain_empty_rows(limit);
                return;
            }
        };
        self.expanded.component_cache.discard_pending();
        let mut used = self.expanded.retained_bytes();
        let accepted = self.expanded.component_cache.retained_bytes();
        if accepted > 0 && used.saturating_add(accepted) > limit {
            // Drop temporary stage storage before trimming accepted editor geometry.
            used -= self.expanded.discard_stage_scratch();
        }
        if used > limit {
            let cache = std::mem::take(&mut self.expanded.component_cache);
            *self.expanded = Expanded::default();
            self.expanded.component_cache = cache;
            used = 0;
        }
        self.expanded.component_cache.trim(limit - used);
    }
}
