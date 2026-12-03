use merman_model::{OperationCancelled, OperationControl, OperationControlResult};

pub(super) const MAX_REPLAY_TEXT_BYTES: usize = 16 * 1024 * 1024;
const MAX_REPLAY_ITEMS: usize = 200_000;
pub(super) const MAX_NAMESPACE_NESTING_DEPTH: usize = 1_024;
const MAX_STYLE_MATCH_BYTES: usize = 256 * 1024 * 1024;

#[derive(Debug)]
pub(super) enum ReplayError {
    Db(String),
    Cancelled(OperationCancelled),
}

impl From<OperationCancelled> for ReplayError {
    fn from(error: OperationCancelled) -> Self {
        Self::Cancelled(error)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ReplayCost {
    pub(super) items: usize,
    pub(super) bytes: usize,
}

impl ReplayCost {
    pub(super) fn record(&mut self, bytes: usize) {
        self.items = self.items.saturating_add(1);
        self.bytes = self.bytes.saturating_add(bytes);
    }

    pub(super) fn repeat(self, copies: usize) -> Self {
        Self {
            items: self.items.saturating_mul(copies),
            bytes: self.bytes.saturating_mul(copies),
        }
    }

    pub(super) fn strings<const COUNT: usize>(strings: [&str; COUNT]) -> Self {
        let mut cost = Self::default();
        for string in strings {
            cost.record(string.len());
        }
        cost
    }
}

#[derive(Debug, Default)]
pub(super) struct ReplayBudget {
    style: ReplayCost,
    style_match_bytes: usize,
    namespace_bytes: usize,
}

impl ReplayBudget {
    pub(super) fn admit_style(&mut self, cost: ReplayCost) -> Result<(), ReplayError> {
        let items = admit(
            self.style.items,
            cost.items,
            MAX_REPLAY_ITEMS,
            "style/interaction expansion",
            "items",
        )?;
        let bytes = self.check_style_bytes(cost.bytes)?;
        self.style = ReplayCost { items, bytes };
        Ok(())
    }

    pub(super) fn check_style_bytes(&self, bytes: usize) -> Result<usize, ReplayError> {
        admit(
            self.style.bytes,
            bytes,
            MAX_REPLAY_TEXT_BYTES,
            "style/interaction expansion",
            "UTF-8 bytes",
        )
    }

    pub(super) fn scan_style(&mut self, bytes: usize) -> Result<(), ReplayError> {
        self.style_match_bytes = admit(
            self.style_match_bytes,
            bytes.max(1),
            MAX_STYLE_MATCH_BYTES,
            "style matching",
            "bytes scanned",
        )?;
        Ok(())
    }

    pub(super) fn admit_namespace(&mut self, bytes: usize) -> Result<(), ReplayError> {
        self.namespace_bytes = admit(
            self.namespace_bytes,
            bytes,
            MAX_REPLAY_TEXT_BYTES,
            "namespace expansion",
            "UTF-8 bytes",
        )?;
        Ok(())
    }

    pub(super) fn namespace_depth(parent: usize, local: usize) -> Result<usize, ReplayError> {
        admit(
            parent,
            local,
            MAX_NAMESPACE_NESTING_DEPTH,
            "namespace nesting",
            "levels",
        )
    }
}

fn admit(
    used: usize,
    additional: usize,
    maximum: usize,
    scope: &str,
    unit: &str,
) -> Result<usize, ReplayError> {
    used.checked_add(additional)
        .filter(|total| *total <= maximum)
        .ok_or_else(|| {
            let total = used.saturating_add(additional);
            ReplayError::Db(format!(
                "Class {scope} limit exceeded: {total} {unit} (maximum {maximum})"
            ))
        })
}

pub(super) fn checkpoint_items(
    index: usize,
    control: &OperationControl,
) -> OperationControlResult<()> {
    if index.is_multiple_of(128) {
        control.checkpoint()?;
    }
    Ok(())
}
