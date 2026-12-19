//! Resident cache on targets without dynamic full-file admission.
use super::{Catalog, RegistryStats, location::SnapshotCache};

#[derive(Clone, Default)]
pub(super) struct Sources {
    pub(super) snapshot_cache: SnapshotCache,
    pub(super) snapshot_charged_bytes: usize,
}

impl Sources {
    pub(super) fn clear(&mut self, stats: &mut RegistryStats, catalog: &Catalog) {
        *self = Self::default();
        self.recount_snapshots(catalog, stats);
    }

    pub(super) fn evict_lru_to(
        &mut self,
        target: usize,
        stats: &mut RegistryStats,
        catalog: &Catalog,
    ) {
        let mut order: Vec<_> = self
            .snapshot_cache
            .iter()
            .map(|(key, value)| (value.last_used, key.clone()))
            .collect();
        order.sort_unstable_by_key(|(tick, _)| *tick);
        for (_, key) in order {
            if stats.resident_font_bytes <= target {
                break;
            }
            let entry = self.snapshot_cache.remove(&key).unwrap();
            self.snapshot_charged_bytes -= entry.bytes.len();
            stats.resident_font_bytes -= entry.bytes.len();
        }
        self.recount_snapshots(catalog, stats);
    }
}
