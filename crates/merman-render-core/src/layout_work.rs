//! Bridges layout kernels to the shared render operation budget.

use crate::resources::{
    OperationWorkError, OperationWorkMeter, PreparedTextRetainedReservation, ResourceLimitId,
};
use crate::{Error, Result};
use std::cell::{Cell, RefCell};
use std::sync::Arc;

const ADAPTER_BATCH: usize = 512;

fn compute_adapter_batch_limit_after_checkpoint(meter: &OperationWorkMeter) -> usize {
    if meter.control().is_cancelled() || meter.control().has_scheduled_cancellation() {
        return 0;
    }
    match meter.policy().value(ResourceLimitId::MaxLayoutWorkUnits) {
        Some(max) => ADAPTER_BATCH.min(max.saturating_sub(meter.used())),
        None => ADAPTER_BATCH,
    }
}

fn compute_adapter_batch_limit(meter: &OperationWorkMeter) -> usize {
    if meter.control().is_cancelled()
        || meter.control().has_scheduled_cancellation()
        || meter
            .checkpoint(merman_model::OperationPhase::Layout)
            .is_err()
    {
        return 0;
    }
    compute_adapter_batch_limit_after_checkpoint(meter)
}

/// One operation-owned adapter shared by the lower layout kernels.
///
/// The kernels expose different neutral control traits and consume the same render operation's
/// cumulative resource budget. Keeping one adapter
/// prevents each family from inventing a subtly different sticky-error or overflow mapping.
#[must_use = "call finish() or use OperationLayoutWorkControl::scope() so buffered adapter work errors are not dropped silently"]
pub struct OperationLayoutWorkControl {
    meter: Arc<OperationWorkMeter>,
    rejection: RefCell<Option<OperationWorkError>>,
    pending_adapter: usize,
    adapter_batch_limit: usize,
    rejected: Cell<bool>,
    #[cfg(all(feature = "layout-elk", any(test, feature = "test-support")))]
    adapter_work: Cell<usize>,
}

impl OperationLayoutWorkControl {
    /// Creates an unmanaged work control.
    ///
    /// Prefer [`Self::scope`] or [`Self::try_scope`] in production code so buffered adapter work
    /// and trailing layout checkpoints are always flushed and propagated before returning `Ok`.
    pub fn new(meter: Arc<OperationWorkMeter>) -> Self {
        let adapter_batch_limit = compute_adapter_batch_limit(&meter);
        Self {
            meter,
            rejection: RefCell::new(None),
            pending_adapter: 0,
            adapter_batch_limit,
            rejected: Cell::new(false),
            #[cfg(all(feature = "layout-elk", any(test, feature = "test-support")))]
            adapter_work: Cell::new(0),
        }
    }

    /// Runs `f` with a fresh work control and flushes any buffered adapter work plus a final
    /// layout checkpoint before returning `Ok`.
    pub fn scope<T, F>(meter: Arc<OperationWorkMeter>, f: F) -> Result<T>
    where
        F: FnOnce(&mut Self) -> Result<T>,
    {
        Self::try_scope(meter, f)
    }

    /// Generic-error companion to [`Self::scope`] for phases returning a family error type.
    pub fn try_scope<T, E, F>(meter: Arc<OperationWorkMeter>, f: F) -> std::result::Result<T, E>
    where
        E: From<Error>,
        F: FnOnce(&mut Self) -> std::result::Result<T, E>,
    {
        let mut work = Self::new(meter);
        let value = f(&mut work)?;
        work.finish()?;
        Ok(value)
    }

    /// Flushes buffered adapter work, runs a layout checkpoint, invokes `f` with the underlying
    /// shared `OperationWorkMeter`, and refreshes the adapter batch limit afterward.
    ///
    /// Use this (or [`Self::try_with_direct_meter`]) whenever a phase holding a live
    /// `OperationLayoutWorkControl` hands work directly to `&Arc<OperationWorkMeter>` or
    /// `&OperationWorkMeter`.
    pub fn with_direct_meter<T, F>(&mut self, f: F) -> Result<T>
    where
        F: FnOnce(&Arc<OperationWorkMeter>) -> Result<T>,
    {
        self.try_with_direct_meter(f)
    }

    /// Generic-error companion to [`Self::with_direct_meter`] for phases returning a family error
    /// type.
    pub fn try_with_direct_meter<T, E, F>(&mut self, f: F) -> std::result::Result<T, E>
    where
        E: From<Error>,
        F: FnOnce(&Arc<OperationWorkMeter>) -> std::result::Result<T, E>,
    {
        self.flush_for_direct_meter()?;
        let result = f(&self.meter);
        self.finish_direct_meter()?;
        result
    }

    /// Flushes buffered adapter work, runs a layout checkpoint, and refreshes adapter batch
    /// headroom before entering a direct-meter phase.
    ///
    /// Prefer [`Self::with_direct_meter`] when possible so [`Self::finish_direct_meter`]
    /// cannot be forgotten on return.
    pub fn flush_for_direct_meter(&mut self) -> Result<()> {
        self.finish()
    }

    /// Refreshes adapter batch headroom and propagates any terminal recorded during a direct-meter
    /// phase.
    pub fn finish_direct_meter(&mut self) -> Result<()> {
        self.checkpoint_and_refresh_batch_limit()
    }

    /// Refreshes adapter batch headroom and latches any terminal recorded during a direct-meter
    /// phase.
    pub fn refresh_after_direct_meter(&mut self) {
        let _ = self.finish_direct_meter();
    }

    #[cfg(feature = "math-labels")]
    pub fn prepare_renderer_owned_math_label(
        &mut self,
        renderer: &(dyn crate::math::MathRenderer + Send + Sync),
        request: crate::math::PrepareMathLabelRequest<'_>,
    ) -> Result<Option<Arc<crate::math::PreparedMathLabel>>> {
        self.flush_for_direct_meter()?;
        match renderer.prepare_renderer_owned_label(request, &self.meter) {
            Ok(label) => {
                self.finish_direct_meter()?;
                Ok(label)
            }
            Err(error) => Err(self.record_rejection(error)),
        }
    }

    fn checkpoint_and_refresh_batch_limit(&mut self) -> Result<()> {
        if self.rejected.get()
            && let Some(error) = self.sticky_rejection()
        {
            self.adapter_batch_limit = 0;
            return Err(error);
        }
        if let Err(error) = self.meter.checkpoint(merman_model::OperationPhase::Layout) {
            return Err(self.record_rejection(error));
        }
        self.adapter_batch_limit = compute_adapter_batch_limit_after_checkpoint(&self.meter);
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn sticky_rejection(&self) -> Option<Error> {
        if let Some(error) = self.rejection.borrow().clone() {
            return Some(error.into());
        }
        self.meter
            .checkpoint(merman_model::OperationPhase::Layout)
            .err()
            .map(Error::from)
    }

    #[cold]
    #[inline(never)]
    fn record_rejection(&mut self, error: OperationWorkError) -> Error {
        *self.rejection.borrow_mut() = Some(error.clone());
        self.rejected.set(true);
        self.adapter_batch_limit = 0;
        Error::from(error)
    }

    #[cold]
    #[inline(never)]
    fn charge_adapter_rejected(&mut self) -> Result<()> {
        self.pending_adapter = 0;
        if let Some(error) = self.sticky_rejection() {
            return Err(error);
        }
        Ok(())
    }

    /// Flushes any accumulated per-visit adapter work into the shared `OperationWorkMeter`.
    pub fn flush_adapter(&mut self) -> Result<()> {
        if self.rejected.get()
            && let Some(error) = self.sticky_rejection()
        {
            self.pending_adapter = 0;
            return Err(error);
        }
        let pending = std::mem::take(&mut self.pending_adapter);
        if pending == 0 {
            return Ok(());
        }
        if let Err(error) = self.meter.charge(pending) {
            return Err(self.record_rejection(error));
        }
        #[cfg(all(feature = "layout-elk", any(test, feature = "test-support")))]
        self.adapter_work
            .set(self.adapter_work.get().saturating_add(pending));
        self.adapter_batch_limit = compute_adapter_batch_limit_after_checkpoint(&self.meter);
        Ok(())
    }

    /// Flushes pending adapter work, runs a final cancellation checkpoint, and refreshes adapter
    /// batch headroom.
    pub fn finish(&mut self) -> Result<()> {
        self.flush_adapter()?;
        self.checkpoint_and_refresh_batch_limit()
    }

    #[inline]
    pub fn charge_adapter(&mut self, units: usize) -> Result<()> {
        if self.rejected.get() {
            return self.charge_adapter_rejected();
        }
        if units == 1 {
            if let Some(next) = self.pending_adapter.checked_add(1) {
                self.pending_adapter = next;
                if next < self.adapter_batch_limit {
                    return Ok(());
                }
                return self.flush_adapter();
            }
            return self.charge_adapter_slow(1);
        }
        self.charge_adapter_slow(units)
    }

    fn charge_adapter_slow(&mut self, units: usize) -> Result<()> {
        if units == 0 {
            if self.pending_adapter != 0 {
                return self.flush_adapter();
            }
            return self
                .meter
                .checkpoint(merman_model::OperationPhase::Layout)
                .map_err(|error| self.record_rejection(error));
        }
        let pending = self.pending_adapter;
        if pending == 0 {
            if let Err(error) = self.meter.charge(units) {
                return Err(self.record_rejection(error));
            }
            #[cfg(all(feature = "layout-elk", any(test, feature = "test-support")))]
            self.adapter_work
                .set(self.adapter_work.get().saturating_add(units));
            self.adapter_batch_limit = compute_adapter_batch_limit_after_checkpoint(&self.meter);
            return Ok(());
        }
        let combined = pending.checked_add(units);
        let fits = combined.is_some_and(|total| {
            self.meter.used().checked_add(total).is_some_and(|next| {
                self.meter
                    .policy()
                    .value(ResourceLimitId::MaxLayoutWorkUnits)
                    .is_none_or(|max| next <= max)
            })
        });
        if fits && let Some(total) = combined {
            self.pending_adapter = 0;
            if let Err(error) = self.meter.charge(total) {
                return Err(self.record_rejection(error));
            }
            #[cfg(all(feature = "layout-elk", any(test, feature = "test-support")))]
            self.adapter_work
                .set(self.adapter_work.get().saturating_add(total));
            self.adapter_batch_limit = compute_adapter_batch_limit_after_checkpoint(&self.meter);
            return Ok(());
        }
        self.flush_adapter()?;
        if let Err(error) = self.meter.charge(units) {
            return Err(self.record_rejection(error));
        }
        #[cfg(all(feature = "layout-elk", any(test, feature = "test-support")))]
        self.adapter_work
            .set(self.adapter_work.get().saturating_add(units));
        self.adapter_batch_limit = compute_adapter_batch_limit_after_checkpoint(&self.meter);
        Ok(())
    }

    #[cfg(any(
        feature = "layout-dagre",
        feature = "layout-shoal",
        feature = "layout-cytoscape",
        feature = "layout-elk"
    ))]
    fn flush_for_kernel(&mut self) -> std::result::Result<(), ()> {
        if self.rejected.get() && self.rejection.borrow().is_some() {
            return Err(());
        }
        if self.pending_adapter != 0 {
            let pending = std::mem::take(&mut self.pending_adapter);
            if let Err(error) = self.meter.charge(pending) {
                let _ = self.record_rejection(error);
                return Err(());
            }
            #[cfg(all(feature = "layout-elk", any(test, feature = "test-support")))]
            self.adapter_work
                .set(self.adapter_work.get().saturating_add(pending));
            self.adapter_batch_limit = compute_adapter_batch_limit_after_checkpoint(&self.meter);
        }
        Ok(())
    }

    /// Keeps prepared-text accounting attached to the artifact that owns the retained bytes.
    pub fn reserve_prepared_text_retained_bytes(
        &self,
        bytes: usize,
    ) -> Result<PreparedTextRetainedReservation> {
        if let Some(error) = self.rejection.borrow().clone() {
            return Err(error.into());
        }
        self.checkpoint()?;
        self.meter
            .reserve_prepared_text_retained_bytes(bytes)
            .map_err(Error::from)
    }

    pub fn checkpoint(&self) -> Result<()> {
        self.meter
            .checkpoint(merman_model::OperationPhase::Layout)
            .map_err(Error::from)
    }

    pub fn checked_add(&self, left: usize, right: usize) -> Result<usize> {
        self.checkpoint()?;
        left.checked_add(right)
            .ok_or_else(|| self.record_arithmetic_overflow().into())
    }

    pub fn checked_mul(&self, left: usize, right: usize) -> Result<usize> {
        self.checkpoint()?;
        left.checked_mul(right)
            .ok_or_else(|| self.record_arithmetic_overflow().into())
    }

    pub fn record_arithmetic_overflow(&self) -> OperationWorkError {
        if let Some(error) = self.rejection.borrow().clone() {
            self.rejected.set(true);
            return error;
        }
        let error = self.meter.arithmetic_overflow();
        *self.rejection.borrow_mut() = Some(error.clone());
        self.rejected.set(true);
        error
    }

    #[cfg(feature = "layout-elk")]
    pub fn arithmetic_overflow(&self) -> OperationWorkError {
        self.record_arithmetic_overflow()
    }

    #[cfg(feature = "layout-dagre")]
    pub fn map_dugong_error(&mut self, error: impl Into<dugong::LayoutError>) -> Error {
        if self.pending_adapter != 0 && !self.rejected.get() {
            let _ = self.flush_adapter();
        }
        match error.into() {
            dugong::LayoutError::Work(dugong::WorkError::Interrupted) => {
                let rejection = self.rejection.borrow().clone();
                rejection
                    .map(Error::from)
                    .unwrap_or_else(|| Error::from(self.record_arithmetic_overflow()))
            }
            dugong::LayoutError::Work(dugong::WorkError::ArithmeticOverflow) => {
                Error::from(self.record_arithmetic_overflow())
            }
            error => error.into(),
        }
    }

    fn take_rejection(&self) -> Option<Error> {
        let rejection = self.rejection.borrow_mut().take();
        rejection
            .or_else(|| {
                self.meter
                    .checkpoint(merman_model::OperationPhase::Layout)
                    .err()
            })
            .map(Error::from)
    }

    fn allocation_limit_error(&self, backend: &'static str) -> Error {
        self.take_rejection()
            .unwrap_or(Error::LayoutAllocationFailed { backend })
    }

    /// Reserves storage for already admitted adapter rows and preserves cancellation precedence.
    #[doc(hidden)]
    pub fn try_vec_with_capacity<T>(&self, len: usize) -> Result<Vec<T>> {
        self.try_vec_with_capacity_for("shoal", len)
    }

    /// Reserves storage for an explicit layout backend without coupling error labels to features.
    #[doc(hidden)]
    pub fn try_vec_with_capacity_for<T>(
        &self,
        backend: &'static str,
        len: usize,
    ) -> Result<Vec<T>> {
        self.checkpoint()?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(len)
            .map_err(|_| self.allocation_limit_error(backend))?;
        Ok(values)
    }

    /// Reserves additional capacity on an existing vector when needed.
    #[doc(hidden)]
    pub fn try_reserve_vec<T>(&self, values: &mut Vec<T>, additional: usize) -> Result<()> {
        if values.capacity() - values.len() < additional {
            self.checkpoint()?;
            values
                .try_reserve(additional)
                .map_err(|_| self.allocation_limit_error("shoal"))?;
        }
        Ok(())
    }

    /// Copies a slice into a fallibly reserved vector.
    #[doc(hidden)]
    pub fn try_copy_slice<T: Copy>(&self, slice: &[T]) -> Result<Vec<T>> {
        let mut values = self.try_vec_with_capacity(slice.len())?;
        values.extend_from_slice(slice);
        Ok(values)
    }

    /// Copies text into a fallibly reserved string.
    #[doc(hidden)]
    pub fn try_string(&self, text: &str) -> Result<String> {
        self.checkpoint()?;
        let mut copy = String::new();
        copy.try_reserve_exact(text.len())
            .map_err(|_| self.allocation_limit_error("shoal"))?;
        copy.push_str(text);
        Ok(copy)
    }

    /// Initializes a fixed set of already admitted adapter rows.
    #[doc(hidden)]
    pub fn try_filled<T: Clone>(&self, len: usize, value: T) -> Result<Vec<T>> {
        let mut values = self.try_vec_with_capacity(len)?;
        values.resize(len, value);
        Ok(values)
    }

    /// Reserves a table for already admitted adapter rows.
    #[doc(hidden)]
    pub fn try_hash_map<K, V, S>(&self, len: usize) -> Result<std::collections::HashMap<K, V, S>>
    where
        K: Eq + std::hash::Hash,
        S: std::hash::BuildHasher + Default,
    {
        self.try_hash_map_for("shoal", len)
    }

    /// Reserves a table for an explicit layout backend without coupling error labels to features.
    #[doc(hidden)]
    pub fn try_hash_map_for<K, V, S>(
        &self,
        backend: &'static str,
        len: usize,
    ) -> Result<std::collections::HashMap<K, V, S>>
    where
        K: Eq + std::hash::Hash,
        S: std::hash::BuildHasher + Default,
    {
        self.checkpoint()?;
        let mut map = std::collections::HashMap::with_hasher(S::default());
        map.try_reserve(len)
            .map_err(|_| self.allocation_limit_error(backend))?;
        Ok(map)
    }

    /// Reserves a set for already admitted adapter rows.
    #[doc(hidden)]
    pub fn try_hash_set<T, S>(&self, len: usize) -> Result<std::collections::HashSet<T, S>>
    where
        T: Eq + std::hash::Hash,
        S: std::hash::BuildHasher + Default,
    {
        self.checkpoint()?;
        let mut set = std::collections::HashSet::with_hasher(S::default());
        set.try_reserve(len)
            .map_err(|_| self.allocation_limit_error("shoal"))?;
        Ok(set)
    }

    #[cfg(feature = "layout-shoal")]
    pub fn map_shoal_error(&self, error: merman_layout_shoal::LayoutError) -> Error {
        use merman_layout_shoal::{LayoutError, WorkError};

        match error {
            LayoutError::Work(WorkError::Interrupted) => {
                self.take_rejection()
                    .unwrap_or_else(|| Error::InvalidModel {
                        message: "Shoal interrupted without an operation failure".into(),
                    })
            }
            LayoutError::Work(WorkError::ArithmeticOverflow) => {
                self.record_arithmetic_overflow().into()
            }
            LayoutError::Unsupported(construct) => Error::UnsupportedLayoutConstruct {
                backend: "shoal",
                construct,
            },
            LayoutError::InvalidInput(detail) => Error::InvalidModel {
                message: format!("Invalid Shoal graph: {detail}"),
            },
            LayoutError::AllocationLimit => self
                .take_rejection()
                .unwrap_or(Error::LayoutAllocationFailed { backend: "shoal" }),
            LayoutError::Precision(detail) => Error::InvalidModel {
                message: format!("Shoal geometry exceeds precision: {detail}"),
            },
            LayoutError::Unroutable(detail) => Error::InvalidModel {
                message: format!("Shoal could not route the graph: {detail}"),
            },
            error => Error::InvalidModel {
                message: format!("Shoal layout failed: {error}"),
            },
        }
    }

    #[cfg(feature = "layout-elk")]
    pub fn map_elk_error(&mut self, error: merman_layout_elk::Error) -> Error {
        self.map_elk_error_with_context(error, "ELK")
    }

    #[cfg(feature = "layout-elk")]
    pub fn map_elk_error_with_context(
        &mut self,
        error: merman_layout_elk::Error,
        context: &str,
    ) -> Error {
        if self.pending_adapter != 0 && !self.rejected.get() {
            let _ = self.flush_adapter();
        }
        match error.work_error() {
            Some(merman_layout_elk::WorkError::Interrupted) => {
                let rejection = self.rejection.borrow_mut().take();
                rejection
                    .map(Error::from)
                    .unwrap_or_else(|| Error::from(self.record_arithmetic_overflow()))
            }
            Some(merman_layout_elk::WorkError::ArithmeticOverflow) => {
                Error::from(self.record_arithmetic_overflow())
            }
            None => Error::InvalidModel {
                message: format!("{context} layout failed: {error}"),
            },
        }
    }

    #[cfg(feature = "layout-cytoscape")]
    pub fn map_manatee_error(&mut self, error: manatee::Error) -> Error {
        if self.pending_adapter != 0 && !self.rejected.get() {
            let _ = self.flush_adapter();
        }
        match error {
            manatee::Error::WorkFailure(manatee::WorkFailure::Interrupted) => self
                .rejection
                .borrow_mut()
                .take()
                .map(Error::from)
                .unwrap_or_else(|| Error::InvalidModel {
                    message: "manatee work control interrupted without a resource error"
                        .to_string(),
                }),
            manatee::Error::WorkFailure(manatee::WorkFailure::ArithmeticOverflow) => {
                Error::from(self.record_arithmetic_overflow())
            }
            error => Error::InvalidModel {
                message: format!("manatee layout failed: {error}"),
            },
        }
    }

    #[cfg(all(feature = "layout-elk", any(test, feature = "test-support")))]
    pub fn adapter_work(&self) -> usize {
        self.adapter_work.get().saturating_add(self.pending_adapter)
    }
}

impl Drop for OperationLayoutWorkControl {
    fn drop(&mut self) {
        if self.pending_adapter != 0 && !self.rejected.get() {
            let pending = std::mem::take(&mut self.pending_adapter);
            let _ = self.meter.charge(pending);
        }
    }
}

#[cfg(feature = "layout-dagre")]
impl dugong::WorkControl for OperationLayoutWorkControl {
    fn charge(&mut self, units: usize) -> std::result::Result<(), dugong::WorkError> {
        self.flush_for_kernel()
            .map_err(|()| dugong::WorkError::Interrupted)?;
        if let Err(error) = self.meter.charge(units) {
            let _ = self.record_rejection(error);
            return Err(dugong::WorkError::Interrupted);
        }
        self.adapter_batch_limit = compute_adapter_batch_limit_after_checkpoint(&self.meter);
        Ok(())
    }
}

#[cfg(feature = "layout-shoal")]
impl merman_layout_shoal::WorkControl for OperationLayoutWorkControl {
    fn check(&mut self) -> std::result::Result<(), merman_layout_shoal::WorkError> {
        self.charge(0)
    }

    fn charge(&mut self, units: u64) -> std::result::Result<(), merman_layout_shoal::WorkError> {
        self.flush_for_kernel()
            .map_err(|()| merman_layout_shoal::WorkError::Interrupted)?;
        if let Err(error) = self
            .meter
            .charge_work_units(units, merman_model::OperationPhase::Layout)
        {
            let _ = self.record_rejection(error);
            return Err(merman_layout_shoal::WorkError::Interrupted);
        }
        if units != 0 {
            self.adapter_batch_limit = compute_adapter_batch_limit_after_checkpoint(&self.meter);
        }
        Ok(())
    }

    fn try_charge_optional(
        &mut self,
        units: u64,
        headroom: u64,
    ) -> std::result::Result<bool, merman_layout_shoal::WorkError> {
        self.flush_for_kernel()
            .map_err(|()| merman_layout_shoal::WorkError::Interrupted)?;
        let admitted = self
            .meter
            .try_charge_optional_layout_work(units, headroom)
            .map_err(|error| {
                let _ = self.record_rejection(error);
                merman_layout_shoal::WorkError::Interrupted
            })?;
        if admitted && units != 0 {
            self.adapter_batch_limit = compute_adapter_batch_limit_after_checkpoint(&self.meter);
        }
        Ok(admitted)
    }
}

#[cfg(feature = "layout-cytoscape")]
impl manatee::WorkControl for OperationLayoutWorkControl {
    fn check(&mut self, units: usize) -> std::result::Result<(), manatee::WorkFailure> {
        self.flush_for_kernel()
            .map_err(|()| manatee::WorkFailure::Interrupted)?;
        if let Err(error) = self.meter.preflight(units) {
            let _ = self.record_rejection(error);
            return Err(manatee::WorkFailure::Interrupted);
        }
        Ok(())
    }

    fn charge(&mut self, units: usize) -> std::result::Result<(), manatee::WorkFailure> {
        self.flush_for_kernel()
            .map_err(|()| manatee::WorkFailure::Interrupted)?;
        if let Err(error) = self.meter.charge(units) {
            let _ = self.record_rejection(error);
            return Err(manatee::WorkFailure::Interrupted);
        }
        self.adapter_batch_limit = compute_adapter_batch_limit_after_checkpoint(&self.meter);
        Ok(())
    }
}

#[cfg(feature = "layout-elk")]
impl merman_layout_elk::WorkControl for OperationLayoutWorkControl {
    fn check(&mut self, units: usize) -> std::result::Result<(), merman_layout_elk::WorkError> {
        self.flush_for_kernel()
            .map_err(|()| merman_layout_elk::WorkError::Interrupted)?;
        if let Err(error) = self.meter.preflight(units) {
            let _ = self.record_rejection(error);
            return Err(merman_layout_elk::WorkError::Interrupted);
        }
        Ok(())
    }

    fn charge(&mut self, units: usize) -> std::result::Result<(), merman_layout_elk::WorkError> {
        self.flush_for_kernel()
            .map_err(|()| merman_layout_elk::WorkError::Interrupted)?;
        if let Err(error) = self.meter.charge(units) {
            let _ = self.record_rejection(error);
            return Err(merman_layout_elk::WorkError::Interrupted);
        }
        self.adapter_batch_limit = compute_adapter_batch_limit_after_checkpoint(&self.meter);
        Ok(())
    }
}

#[cfg(all(test, feature = "layout-shoal"))]
mod shoal_tests {
    use super::OperationLayoutWorkControl;
    use crate::Error;
    use crate::resources::{
        OperationWorkMeter, RenderResourcePolicy, ResourceLimitCause, ResourceLimitId,
    };
    use merman_layout_shoal::{LayoutError, WorkControl, WorkError};
    use merman_model::{CancelReason, OperationCancelled, OperationControl, OperationPhase};
    use std::sync::Arc;

    #[test]
    fn shoal_geometry_failures_preserve_their_diagnostic() {
        let meter = Arc::new(OperationWorkMeter::new_with_control(
            RenderResourcePolicy::constrained(),
            OperationControl::new(),
        ));
        let work = OperationLayoutWorkControl::new(meter);
        for (error, expected) in [
            (
                LayoutError::Precision("collapsed gap"),
                "Shoal geometry exceeds precision: collapsed gap",
            ),
            (
                LayoutError::Unroutable("blocked exit"),
                "Shoal could not route the graph: blocked exit",
            ),
        ] {
            assert!(
                matches!(work.map_shoal_error(error), Error::InvalidModel { message } if message == expected)
            );
        }
    }

    #[test]
    fn optional_shoal_work_declines_without_latching_a_ceiling() {
        let policy = RenderResourcePolicy::constrained()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 5)
            .unwrap();
        let control = OperationControl::new();
        let meter = Arc::new(OperationWorkMeter::new_with_control(
            policy,
            control.clone(),
        ));
        let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));

        WorkControl::charge(&mut work, 3).unwrap();
        assert!(!work.try_charge_optional(0, 3).unwrap());
        assert!(!work.try_charge_optional(u64::MAX, 1).unwrap());
        assert!(work.try_charge_optional(1, 1).unwrap());
        assert!(!work.try_charge_optional(1, 1).unwrap());
        assert_eq!(meter.used(), 4);
        assert_eq!(
            control.terminal_checkpoint_at(OperationPhase::Layout),
            Ok(())
        );

        let error = WorkControl::charge(&mut work, 2).unwrap_err();
        assert_eq!(error, WorkError::Interrupted);
        control.cancel();
        let Error::ResourceLimitExceeded(first) = work.map_shoal_error(error.into()) else {
            panic!("expected structured layout ceiling");
        };
        assert_eq!(first.cause, ResourceLimitCause::Ceiling);
        assert_eq!((first.actual, first.max), (6, 5));
        assert!(work.rejection.borrow().is_none());
        assert!(matches!(work.map_shoal_error(LayoutError::AllocationLimit),
            Error::ResourceLimitExceeded(error) if error == first));
        assert_eq!(meter.used(), 4);
    }

    #[test]
    fn shoal_cancellation_is_preserved_across_optional_work_and_error_mapping() {
        let control = OperationControl::new();
        let meter = Arc::new(OperationWorkMeter::new_with_control(
            RenderResourcePolicy::constrained(),
            control.clone(),
        ));
        let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
        WorkControl::charge(&mut work, 3).unwrap();
        control.cancel();

        let error = work.try_charge_optional(1, 1).unwrap_err();
        assert_eq!(error, WorkError::Interrupted);
        let cancelled = OperationCancelled {
            phase: OperationPhase::Layout,
            reason: CancelReason::Requested,
        };
        assert!(matches!(work.map_shoal_error(error.into()),
            Error::Cancelled(error) if error == cancelled));
        assert!(work.rejection.borrow().is_none());
        assert!(matches!(
            work.map_shoal_error(WorkError::ArithmeticOverflow.into()),
            Error::Cancelled(error) if error == cancelled
        ));
        assert_eq!(meter.used(), 3);
    }

    #[test]
    fn shoal_allocation_failure_and_work_overflow_are_distinct() {
        let meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::constrained()));
        let work = OperationLayoutWorkControl::new(Arc::clone(&meter));
        assert!(matches!(
            work.map_shoal_error(LayoutError::AllocationLimit),
            Error::LayoutAllocationFailed { backend: "shoal" }
        ));
        assert!(matches!(
            work.try_vec_with_capacity::<u64>(usize::MAX),
            Err(Error::LayoutAllocationFailed { backend: "shoal" })
        ));
        assert!(matches!(
            work.try_hash_map::<u64, u64, std::hash::RandomState>(usize::MAX),
            Err(Error::LayoutAllocationFailed { backend: "shoal" })
        ));
        assert!(matches!(
            work.try_hash_set::<u64, std::hash::RandomState>(usize::MAX),
            Err(Error::LayoutAllocationFailed { backend: "shoal" })
        ));
        let mut vec = Vec::<u64>::new();
        assert!(matches!(
            work.try_reserve_vec(&mut vec, usize::MAX),
            Err(Error::LayoutAllocationFailed { backend: "shoal" })
        ));
        assert_eq!(meter.used(), 0);
        assert!(meter.checkpoint(OperationPhase::Layout).is_ok());

        let Error::ResourceLimitExceeded(first) =
            work.map_shoal_error(WorkError::ArithmeticOverflow.into())
        else {
            panic!("expected structured layout overflow");
        };
        assert_eq!(first.cause, ResourceLimitCause::ArithmeticOverflow);
        assert!(matches!(work.map_shoal_error(LayoutError::AllocationLimit),
            Error::ResourceLimitExceeded(error) if error == first));
    }
}

#[cfg(all(test, feature = "layout-elk"))]
mod tests {
    use super::OperationLayoutWorkControl;
    use crate::Error;
    use crate::resources::{
        OperationWorkMeter, RenderResourcePolicy, RenderResourceProfile, ResourceLimitCause,
        ResourceLimitId, ResourceLimitOverride, ResourceLimitPhase,
    };
    use merman_layout_elk::{
        Error as ElkError, WorkControl as ElkWorkControl, WorkError as ElkWorkError,
    };
    use merman_model::{
        CancelReason, OperationCancelled, OperationControl, OperationLedgerError, OperationPhase,
        OperationResourceDomain, OperationResourceOverride, OperationResourceProvenance,
    };
    use std::sync::Arc;

    #[test]
    fn elk_adapter_cancellation_boundaries_preserve_usage_and_first_terminal() {
        const PREFIX: usize = 3;
        const NEXT: usize = 2;
        let policy = RenderResourcePolicy::constrained()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, PREFIX + NEXT)
            .unwrap();

        for cancel_after_check in [true, false] {
            let control = OperationControl::new();
            let meter = Arc::new(OperationWorkMeter::new_with_control(
                policy,
                control.clone(),
            ));
            let mut work_control = OperationLayoutWorkControl::new(Arc::clone(&meter));
            ElkWorkControl::check(&mut work_control, PREFIX).unwrap();
            ElkWorkControl::charge(&mut work_control, PREFIX).unwrap();
            assert_eq!(meter.used(), PREFIX);

            let interrupted = if cancel_after_check {
                ElkWorkControl::check(&mut work_control, NEXT).unwrap();
                assert_eq!(meter.used(), PREFIX);
                control.cancel();
                ElkWorkControl::charge(&mut work_control, NEXT).unwrap_err()
            } else {
                control.cancel();
                ElkWorkControl::check(&mut work_control, NEXT).unwrap_err()
            };
            assert_eq!(interrupted, ElkWorkError::Interrupted);
            assert_eq!(meter.used(), PREFIX);
            let Error::Cancelled(first) = work_control.map_elk_error(ElkError::Work(interrupted))
            else {
                panic!("expected structured operation cancellation");
            };
            assert_eq!(
                first,
                OperationCancelled {
                    phase: OperationPhase::Layout,
                    reason: CancelReason::Requested,
                }
            );
            assert!(work_control.rejection.borrow().is_none());

            for replay_with_check in [true, false] {
                let interrupted = if replay_with_check {
                    ElkWorkControl::check(&mut work_control, NEXT).unwrap_err()
                } else {
                    ElkWorkControl::charge(&mut work_control, NEXT).unwrap_err()
                };
                assert_eq!(interrupted, ElkWorkError::Interrupted);
                let Error::Cancelled(replayed) =
                    work_control.map_elk_error(ElkError::Work(interrupted))
                else {
                    panic!("expected cancellation after consuming the adapter rejection");
                };
                assert_eq!(replayed, first);
                assert!(work_control.rejection.borrow().is_none());
                assert_eq!(meter.used(), PREFIX);
            }

            let Error::Cancelled(replayed) =
                work_control.map_elk_error(ElkError::Work(ElkWorkError::ArithmeticOverflow))
            else {
                panic!("expected the latched cancellation to precede overflow");
            };
            assert_eq!(replayed, first);
            assert_eq!(meter.used(), PREFIX);
            assert_eq!(
                control.terminal_checkpoint_at(OperationPhase::Emit),
                Err(OperationLedgerError::Cancelled(first))
            );

            let fresh_control = OperationControl::new();
            let fresh_meter = Arc::new(OperationWorkMeter::new_with_control(
                policy,
                fresh_control.clone(),
            ));
            let mut fresh = OperationLayoutWorkControl::new(Arc::clone(&fresh_meter));
            for units in [PREFIX, NEXT] {
                ElkWorkControl::check(&mut fresh, units).unwrap();
                ElkWorkControl::charge(&mut fresh, units).unwrap();
            }
            assert_eq!(fresh_meter.used(), PREFIX + NEXT);
            assert_eq!(
                fresh_control.terminal_checkpoint_at(OperationPhase::Layout),
                Ok(())
            );
        }
    }

    #[test]
    fn elk_adapter_overflow_mapping_preserves_full_first_terminal() {
        const PREFIX: usize = 3;
        let policy = RenderResourcePolicy::constrained()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 5)
            .unwrap()
            .with_limit(ResourceLimitId::MaxSvgBytes, 17)
            .unwrap();
        let control = OperationControl::new();
        let meter = Arc::new(OperationWorkMeter::new_with_control(
            policy,
            control.clone(),
        ));
        let mut work_control = OperationLayoutWorkControl::new(Arc::clone(&meter));
        ElkWorkControl::check(&mut work_control, PREFIX).unwrap();
        ElkWorkControl::charge(&mut work_control, PREFIX).unwrap();

        let Error::ResourceLimitExceeded(first) =
            work_control.map_elk_error(ElkError::Work(ElkWorkError::ArithmeticOverflow))
        else {
            panic!("expected structured layout-work overflow");
        };
        assert_eq!(first.cause, ResourceLimitCause::ArithmeticOverflow);
        assert_eq!(first.phase, ResourceLimitPhase::LayoutModel);
        assert_eq!(first.limit, "max_layout_work_units");
        assert_eq!(first.actual, usize::MAX);
        assert_eq!(first.max, 5);
        assert_eq!(first.profile, RenderResourceProfile::Constrained);
        assert_eq!(
            first.explicit_overrides,
            [
                ResourceLimitOverride {
                    id: ResourceLimitId::MaxLayoutWorkUnits,
                    value: 5,
                },
                ResourceLimitOverride {
                    id: ResourceLimitId::MaxSvgBytes,
                    value: 17,
                },
            ]
        );
        let terminal = OperationLedgerError::ArithmeticOverflow {
            id: "max_layout_work_units",
            phase: OperationPhase::Layout,
            resource_phase: "layout_model",
            actual: usize::MAX as u64,
            maximum: 5,
            provenance: OperationResourceProvenance::new(
                OperationResourceDomain::Render,
                Some(RenderResourceProfile::Constrained),
                [
                    OperationResourceOverride {
                        id: "max_layout_work_units",
                        value: 5,
                    },
                    OperationResourceOverride {
                        id: "max_svg_bytes",
                        value: 17,
                    },
                ],
            ),
        };
        assert_eq!(meter.used(), PREFIX);
        assert_eq!(
            control.terminal_checkpoint_at(OperationPhase::Layout),
            Err(terminal.clone())
        );

        control.cancel();
        for replay_with_check in [true, false] {
            let interrupted = if replay_with_check {
                ElkWorkControl::check(&mut work_control, 2).unwrap_err()
            } else {
                ElkWorkControl::charge(&mut work_control, 2).unwrap_err()
            };
            assert_eq!(interrupted, ElkWorkError::Interrupted);
            let Error::ResourceLimitExceeded(replayed) =
                work_control.map_elk_error(ElkError::Work(interrupted))
            else {
                panic!("expected overflow to remain the first terminal after cancellation");
            };
            assert_eq!(replayed, first);
            assert!(work_control.rejection.borrow().is_none());
            assert_eq!(meter.used(), PREFIX);
        }
        let Error::ResourceLimitExceeded(replayed) =
            work_control.map_elk_error(ElkError::Work(ElkWorkError::ArithmeticOverflow))
        else {
            panic!("expected the exact overflow after consuming the adapter rejection");
        };
        assert_eq!(replayed, first);
        assert_eq!(meter.used(), PREFIX);
        assert_eq!(
            control.terminal_checkpoint_at(OperationPhase::Emit),
            Err(terminal)
        );
    }
}

#[cfg(test)]
mod adapter_batch_tests {
    use super::{ADAPTER_BATCH, OperationLayoutWorkControl};
    use crate::Error;
    use crate::resources::{
        OperationWorkMeter, RenderResourcePolicy, ResourceLimitCause, ResourceLimitId,
    };
    use merman_model::{CancelReason, OperationCancelled, OperationControl, OperationPhase};
    use std::sync::Arc;

    #[test]
    fn adapter_single_unit_charges_batch_until_threshold_or_flush() {
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));

        for _ in 0..(ADAPTER_BATCH - 1) {
            work.charge_adapter(1).unwrap();
        }
        assert_eq!(
            meter.used(),
            0,
            "1-unit adapter visits stay buffered until the batch limit"
        );

        work.charge_adapter(1).unwrap();
        assert_eq!(meter.used(), ADAPTER_BATCH);

        for _ in 0..37 {
            work.charge_adapter(1).unwrap();
        }
        assert_eq!(meter.used(), ADAPTER_BATCH);

        work.flush_adapter().unwrap();
        assert_eq!(meter.used(), ADAPTER_BATCH + 37);

        work.finish().unwrap();
        assert_eq!(meter.used(), ADAPTER_BATCH + 37);
    }

    #[test]
    fn adapter_batching_preserves_exact_one_unit_limit_trip_fidelity() {
        for limit in [
            1usize,
            5,
            ADAPTER_BATCH - 1,
            ADAPTER_BATCH,
            ADAPTER_BATCH + 3,
        ] {
            let policy = RenderResourcePolicy::constrained()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, limit)
                .unwrap();
            let meter = Arc::new(OperationWorkMeter::new(policy));
            let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));

            for _ in 0..limit {
                work.charge_adapter(1).unwrap();
            }
            assert_eq!(meter.used(), limit);

            let Error::ResourceLimitExceeded(error) = work.charge_adapter(1).unwrap_err() else {
                panic!("expected ResourceLimitExceeded at exact limit {limit}");
            };
            assert_eq!(error.cause, ResourceLimitCause::Ceiling);
            assert_eq!((error.actual, error.max), (limit + 1, limit));
            assert_eq!(meter.used(), limit);

            // Rejection remains sticky and never advances usage on subsequent charges or drop.
            let Error::ResourceLimitExceeded(sticky) = work.charge_adapter(1).unwrap_err() else {
                panic!("expected sticky ResourceLimitExceeded");
            };
            assert_eq!(sticky, error);
            drop(work);
            assert_eq!(meter.used(), limit);
        }

        // Mixed pending 1-unit visits + overflowing bulk tranche commits prior visits before rejecting.
        let policy = RenderResourcePolicy::constrained()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 5)
            .unwrap();
        let meter = Arc::new(OperationWorkMeter::new(policy));
        let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
        for _ in 0..3 {
            work.charge_adapter(1).unwrap();
        }
        assert_eq!(meter.used(), 0);
        let Error::ResourceLimitExceeded(error) = work.charge_adapter(4).unwrap_err() else {
            panic!("expected ResourceLimitExceeded on overflowing bulk tranche");
        };
        assert_eq!((error.actual, error.max), (7, 5));
        assert_eq!(meter.used(), 3);
    }

    #[test]
    fn charge_adapter_zero_detects_cancellation_immediately() {
        for buffered in [0usize, 17] {
            let control = OperationControl::new();
            let meter = Arc::new(OperationWorkMeter::new_with_control(
                RenderResourcePolicy::unbounded_for_trusted_input(),
                control.clone(),
            ));
            let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
            for _ in 0..buffered {
                work.charge_adapter(1).unwrap();
            }
            assert_eq!(meter.used(), 0);
            control.cancel();

            let Error::Cancelled(cancelled) = work.charge_adapter(0).unwrap_err() else {
                panic!("expected immediate cancellation from charge_adapter(0)");
            };
            assert_eq!(
                cancelled,
                OperationCancelled {
                    phase: OperationPhase::Layout,
                    reason: CancelReason::Requested,
                }
            );
            assert_eq!(meter.used(), 0);

            // Sticky cancellation persists and Drop does not flush cancelled work.
            assert!(matches!(
                work.charge_adapter(1),
                Err(Error::Cancelled(error)) if error == cancelled
            ));
            drop(work);
            assert_eq!(meter.used(), 0);
        }
    }

    #[test]
    fn drop_flushes_pending_adapter_units_into_meter() {
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        {
            let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
            for _ in 0..73 {
                work.charge_adapter(1).unwrap();
            }
            assert_eq!(meter.used(), 0);
        }
        assert_eq!(meter.used(), 73);
    }

    #[cfg(feature = "math-labels")]
    #[test]
    fn math_label_preparation_interleaved_with_adapter_charges_cannot_exceed_limit() {
        use crate::math::{MathRenderer, PrepareMathLabelRequest, PreparedMathLabel};
        use crate::resources::OperationWorkError;
        use crate::text::{TextStyle, WrapMode};
        use merman_model::presentation::PresentationConfig;

        #[derive(Debug)]
        struct ChargingMathRenderer {
            units: usize,
        }

        impl MathRenderer for ChargingMathRenderer {
            fn prepare_renderer_owned_label(
                &self,
                _request: PrepareMathLabelRequest<'_>,
                work: &Arc<OperationWorkMeter>,
            ) -> std::result::Result<Option<Arc<PreparedMathLabel>>, OperationWorkError>
            {
                work.charge(self.units)?;
                Ok(None)
            }

            fn render_html_label(
                &self,
                _text: &str,
                _config: &PresentationConfig,
            ) -> Option<String> {
                None
            }
        }

        let config = PresentationConfig::default();
        let style = TextStyle::default();
        let make_request = || {
            PrepareMathLabelRequest::flowchart(
                "$$x^2$$",
                &config,
                &style,
                "#000",
                None,
                WrapMode::HtmlLike,
            )
        };

        // Interleaving buffered 1-unit adapter visits with direct math-meter charges flushes
        // pending visits first and recomputes adapter_batch_limit so the limit cannot be exceeded
        // by even 1 unit.
        let policy = RenderResourcePolicy::constrained()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 10)
            .unwrap();
        let meter = Arc::new(OperationWorkMeter::new(policy));
        let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));

        for _ in 0..3 {
            work.charge_adapter(1).unwrap();
        }
        assert_eq!(meter.used(), 0);

        let renderer = ChargingMathRenderer { units: 6 };
        assert!(
            work.prepare_renderer_owned_math_label(&renderer, make_request())
                .unwrap()
                .is_none()
        );
        assert_eq!(meter.used(), 9);
        assert_eq!(work.adapter_batch_limit, 1);

        work.charge_adapter(1).unwrap();
        assert_eq!(meter.used(), 10);

        let Error::ResourceLimitExceeded(error) = work.charge_adapter(1).unwrap_err() else {
            panic!("expected ResourceLimitExceeded at exact ceiling 10");
        };
        assert_eq!(error.cause, ResourceLimitCause::Ceiling);
        assert_eq!((error.actual, error.max), (11, 10));
        assert_eq!(meter.used(), 10);

        // When math preparation itself rejects, the error is latched and adapter_batch_limit is
        // cleared to 0 so subsequent adapter charges replay the rejection immediately.
        let meter = Arc::new(OperationWorkMeter::new(policy));
        let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
        for _ in 0..4 {
            work.charge_adapter(1).unwrap();
        }
        let overflowing = ChargingMathRenderer { units: 7 };
        let Error::ResourceLimitExceeded(first) = work
            .prepare_renderer_owned_math_label(&overflowing, make_request())
            .unwrap_err()
        else {
            panic!("expected ResourceLimitExceeded from math renderer");
        };
        assert_eq!((first.actual, first.max), (11, 10));
        assert_eq!(meter.used(), 4);
        assert_eq!(work.adapter_batch_limit, 0);

        let Error::ResourceLimitExceeded(replayed) = work.charge_adapter(1).unwrap_err() else {
            panic!("expected sticky ResourceLimitExceeded after math rejection");
        };
        assert_eq!(replayed, first);
        assert_eq!(meter.used(), 4);
    }

    #[test]
    fn expired_deadline_and_latched_terminal_trip_on_first_adapter_charge() {
        // Already-expired deadline forces adapter_batch_limit = 0 and trips on first charge_adapter(1).
        let control = OperationControl::new().with_deadline(std::time::Duration::ZERO);
        let meter = Arc::new(OperationWorkMeter::new_with_control(
            RenderResourcePolicy::unbounded_for_trusted_input(),
            control,
        ));
        let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
        assert_eq!(work.adapter_batch_limit, 0);
        let Error::Cancelled(cancelled) = work.charge_adapter(1).unwrap_err() else {
            panic!("expected immediate DeadlineExceeded on first charge_adapter(1)");
        };
        assert_eq!(
            cancelled,
            OperationCancelled {
                phase: OperationPhase::Layout,
                reason: CancelReason::DeadlineExceeded,
            }
        );
        assert_eq!(meter.used(), 0);

        // Pre-latched resource terminal on the control also forces adapter_batch_limit = 0 and
        // trips on the very first charge_adapter(1).
        let policy = RenderResourcePolicy::constrained()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 5)
            .unwrap();
        let control = OperationControl::new();
        let meter = Arc::new(OperationWorkMeter::new_with_control(
            policy,
            control.clone(),
        ));
        meter.charge(2).unwrap();
        let _ = meter.charge(4).unwrap_err();
        let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
        assert_eq!(work.adapter_batch_limit, 0);
        let Error::ResourceLimitExceeded(error) = work.charge_adapter(1).unwrap_err() else {
            panic!("expected latched ResourceLimitExceeded on first charge_adapter(1)");
        };
        assert_eq!(error.cause, ResourceLimitCause::Ceiling);
        assert_eq!((error.actual, error.max), (6, 5));
        assert_eq!(meter.used(), 2);
    }

    #[test]
    fn unbounded_slow_charge_commits_pending_units_before_overflow_rejection() {
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
        let base = usize::MAX - 5;
        work.charge_adapter(base).unwrap();
        assert_eq!(meter.used(), base);

        for _ in 0..3 {
            work.charge_adapter(1).unwrap();
        }
        assert_eq!(meter.used(), base);

        let Error::ResourceLimitExceeded(error) = work.charge_adapter(4).unwrap_err() else {
            panic!("expected ArithmeticOverflow on usize wrap");
        };
        assert_eq!(error.cause, ResourceLimitCause::ArithmeticOverflow);
        assert_eq!(meter.used(), base + 3);
    }

    #[test]
    fn scope_flushes_trailing_buffered_work_and_propagates_ceiling_and_cancellation() {
        // Normal scope flushes < ADAPTER_BATCH trailing visits before returning Ok.
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        let value = OperationLayoutWorkControl::scope(Arc::clone(&meter), |work| {
            for _ in 0..7 {
                work.charge_adapter(1)?;
            }
            assert_eq!(meter.used(), 0);
            Ok(42usize)
        })
        .unwrap();
        assert_eq!(value, 42);
        assert_eq!(meter.used(), 7);

        // Cancellation after buffered 1-unit visits (or with 0 buffered units) is propagated by
        // scope instead of being swallowed on Drop.
        for buffered in [0usize, 13] {
            let control = OperationControl::new();
            let meter = Arc::new(OperationWorkMeter::new_with_control(
                RenderResourcePolicy::unbounded_for_trusted_input(),
                control.clone(),
            ));
            let err = OperationLayoutWorkControl::scope(Arc::clone(&meter), |work| {
                for _ in 0..buffered {
                    work.charge_adapter(1)?;
                }
                assert_eq!(meter.used(), 0);
                control.cancel();
                Ok(())
            })
            .unwrap_err();
            assert!(matches!(
                err,
                Error::Cancelled(OperationCancelled {
                    phase: OperationPhase::Layout,
                    reason: CancelReason::Requested,
                })
            ));
            assert_eq!(meter.used(), 0);
        }

        // Even if an external charge consumed the remaining headroom on the shared meter while
        // < ADAPTER_BATCH units were buffered, scope rejects at the exact off-by-1 ceiling on
        // finish rather than swallowing the failure in Drop.
        let policy = RenderResourcePolicy::constrained()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 9)
            .unwrap();
        let meter = Arc::new(OperationWorkMeter::new(policy));
        let shared = Arc::clone(&meter);
        let Error::ResourceLimitExceeded(error) =
            OperationLayoutWorkControl::scope(Arc::clone(&meter), |work| {
                for _ in 0..3 {
                    work.charge_adapter(1)?;
                }
                assert_eq!(shared.used(), 0);
                shared.charge(7)?;
                Ok(())
            })
            .unwrap_err()
        else {
            panic!("expected ResourceLimitExceeded from trailing buffered flush");
        };
        assert_eq!(error.cause, ResourceLimitCause::Ceiling);
        assert_eq!((error.actual, error.max), (10, 9));
        assert_eq!(meter.used(), 7);
    }

    #[test]
    fn with_direct_meter_flushes_before_handoff_and_refreshes_batch_limit_after() {
        // Exact ceiling 10: 3 buffered + 6 direct + 1 trailing adapter visit fits, and the next
        // 1-unit visit rejects immediately with actual=11, max=10.
        let exact_policy = RenderResourcePolicy::constrained()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 10)
            .unwrap();
        let meter = Arc::new(OperationWorkMeter::new(exact_policy));
        OperationLayoutWorkControl::scope(Arc::clone(&meter), |work| {
            for _ in 0..3 {
                work.charge_adapter(1)?;
            }
            assert_eq!(meter.used(), 0);
            work.with_direct_meter(|direct| {
                assert_eq!(direct.used(), 3);
                direct.charge(6)?;
                Ok(())
            })?;
            assert_eq!(meter.used(), 9);
            assert_eq!(work.adapter_batch_limit, 1);

            work.charge_adapter(1)?;
            assert_eq!(meter.used(), 10);

            let Error::ResourceLimitExceeded(error) = work.charge_adapter(1).unwrap_err() else {
                panic!("expected ResourceLimitExceeded at exact ceiling 10");
            };
            assert_eq!(error.cause, ResourceLimitCause::Ceiling);
            assert_eq!((error.actual, error.max), (11, 10));
            assert_eq!(meter.used(), 10);
            Err::<(), _>(Error::ResourceLimitExceeded(error))
        })
        .unwrap_err();
        assert_eq!(meter.used(), 10);

        // Off-by-1 ceiling 9: 3 buffered visits must flush BEFORE the 7-unit direct-meter phase so
        // 3 + 7 = 10 > 9 rejects inside the direct-meter phase instead of succeeding at 7 <= 9.
        let off_by_one_policy = RenderResourcePolicy::constrained()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 9)
            .unwrap();
        let meter = Arc::new(OperationWorkMeter::new(off_by_one_policy));
        let Error::ResourceLimitExceeded(error) =
            OperationLayoutWorkControl::scope(Arc::clone(&meter), |work| {
                for _ in 0..3 {
                    work.charge_adapter(1)?;
                }
                work.with_direct_meter(|direct| {
                    assert_eq!(direct.used(), 3);
                    direct.charge(7)?;
                    Ok(())
                })
            })
            .unwrap_err()
        else {
            panic!("expected ResourceLimitExceeded at off-by-1 ceiling 9");
        };
        assert_eq!(error.cause, ResourceLimitCause::Ceiling);
        assert_eq!((error.actual, error.max), (10, 9));
        assert_eq!(meter.used(), 3);

        // Cancellation before with_direct_meter aborts before invoking the direct-meter closure.
        let control = OperationControl::new();
        let meter = Arc::new(OperationWorkMeter::new_with_control(
            RenderResourcePolicy::unbounded_for_trusted_input(),
            control.clone(),
        ));
        let mut invoked = false;
        let err = OperationLayoutWorkControl::scope(Arc::clone(&meter), |work| {
            work.charge_adapter(1)?;
            control.cancel();
            work.with_direct_meter(|_| {
                invoked = true;
                Ok(())
            })
        })
        .unwrap_err();
        assert!(!invoked);
        assert!(matches!(err, Error::Cancelled(_)));
        assert_eq!(meter.used(), 0);

        // A recoverable family error returned from try_with_direct_meter after charging direct
        // work still refreshes adapter_batch_limit so a fallback path enforces the exact ceiling.
        #[derive(Debug)]
        enum PhaseError {
            Recoverable,
            Host(Error),
        }
        impl From<Error> for PhaseError {
            fn from(error: Error) -> Self {
                Self::Host(error)
            }
        }
        let meter = Arc::new(OperationWorkMeter::new(exact_policy));
        let result: std::result::Result<(), PhaseError> =
            OperationLayoutWorkControl::try_scope(Arc::clone(&meter), |work| {
                for _ in 0..3 {
                    work.charge_adapter(1)?;
                }
                let attempt: std::result::Result<(), PhaseError> =
                    work.try_with_direct_meter(|direct| {
                        direct.charge(6).map_err(Error::from)?;
                        Err(PhaseError::Recoverable)
                    });
                assert!(matches!(attempt, Err(PhaseError::Recoverable)));
                assert_eq!(meter.used(), 9);
                assert_eq!(work.adapter_batch_limit, 1);
                work.charge_adapter(1)?;
                work.charge_adapter(1)?;
                Ok(())
            });
        let Err(PhaseError::Host(Error::ResourceLimitExceeded(error))) = result else {
            panic!("expected ResourceLimitExceeded after recoverable direct-meter fallback");
        };
        assert_eq!((error.actual, error.max), (11, 10));
        assert_eq!(meter.used(), 10);
    }

    #[test]
    fn with_direct_meter_propagates_cancellation_even_when_callback_returns_ok() {
        let control = OperationControl::new();
        let meter = Arc::new(OperationWorkMeter::new_with_control(
            RenderResourcePolicy::unbounded_for_trusted_input(),
            control.clone(),
        ));
        let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
        let err = work
            .with_direct_meter(|direct| {
                direct.charge(2)?;
                control.cancel();
                Ok(42usize)
            })
            .unwrap_err();
        assert!(matches!(
            err,
            Error::Cancelled(OperationCancelled {
                phase: OperationPhase::Layout,
                reason: CancelReason::Requested,
            })
        ));
        assert_eq!(work.adapter_batch_limit, 0);
        assert_eq!(meter.used(), 2);

        // try_with_direct_meter also propagates cancellation whether the callback returns Ok or
        // a recoverable family error.
        #[derive(Debug)]
        enum PhaseError {
            Recoverable,
            Host(Error),
        }
        impl From<Error> for PhaseError {
            fn from(error: Error) -> Self {
                Self::Host(error)
            }
        }
        for return_ok in [true, false] {
            let control = OperationControl::new();
            let meter = Arc::new(OperationWorkMeter::new_with_control(
                RenderResourcePolicy::unbounded_for_trusted_input(),
                control.clone(),
            ));
            let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
            let result: std::result::Result<usize, PhaseError> = work.try_with_direct_meter(|_| {
                control.cancel();
                if return_ok {
                    Ok(7)
                } else {
                    Err(PhaseError::Recoverable)
                }
            });
            assert!(matches!(
                result,
                Err(PhaseError::Host(Error::Cancelled(OperationCancelled {
                    phase: OperationPhase::Layout,
                    reason: CancelReason::Requested,
                })))
            ));
            assert_eq!(work.adapter_batch_limit, 0);
        }
    }

    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    #[test]
    fn deadline_expiring_after_pending_flush_or_direct_meter_callback_always_propagates() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::{Duration, Instant};

        // 1) Direct-meter callback advances past deadline and still returns Ok(()):
        //    with_direct_meter MUST propagate DeadlineExceeded instead of Ok.
        let base = Instant::now();
        let elapsed_ms = Arc::new(AtomicUsize::new(0));
        let clock_ms = Arc::clone(&elapsed_ms);
        let control = OperationControl::with_test_clock(Arc::new(move || {
            base + Duration::from_millis(clock_ms.load(Ordering::Acquire) as u64)
        }))
        .with_deadline(Duration::from_millis(10));
        let meter = Arc::new(OperationWorkMeter::new_with_control(
            RenderResourcePolicy::unbounded_for_trusted_input(),
            control,
        ));
        let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
        let err = work
            .with_direct_meter(|_| {
                elapsed_ms.store(20, Ordering::Release);
                Ok(())
            })
            .unwrap_err();
        assert!(matches!(
            err,
            Error::Cancelled(OperationCancelled {
                phase: OperationPhase::Layout,
                reason: CancelReason::DeadlineExceeded,
            })
        ));
        assert_eq!(work.adapter_batch_limit, 0);

        // 2) Pending buffered work flushes in finish() / scope(), and the deadline expires right
        //    after meter.charge(pending) checks the clock: finish() / scope() MUST still fail with
        //    DeadlineExceeded instead of skipping the post-flush checkpoint.
        let base = Instant::now();
        let reads = Arc::new(AtomicUsize::new(0));
        let clock_reads = Arc::clone(&reads);
        // Read 0: set_deadline() -> base + 0ms (deadline = base + 10ms)
        // Read 1: OperationLayoutWorkControl::new() -> base + 0ms (passes)
        // Read 2: meter.charge(pending) inside flush_adapter() -> base + 0ms (passes & charges)
        // Read 3+: post-flush checkpoint in finish() -> base + 20ms (expired!)
        let control = OperationControl::with_test_clock(Arc::new(move || {
            let call = clock_reads.fetch_add(1, Ordering::AcqRel);
            if call >= 3 {
                base + Duration::from_millis(20)
            } else {
                base
            }
        }))
        .with_deadline(Duration::from_millis(10));
        let meter = Arc::new(OperationWorkMeter::new_with_control(
            RenderResourcePolicy::unbounded_for_trusted_input(),
            control,
        ));
        let err = OperationLayoutWorkControl::scope(Arc::clone(&meter), |work| {
            for _ in 0..5 {
                work.charge_adapter(1)?;
            }
            assert_eq!(meter.used(), 0);
            Ok(())
        })
        .unwrap_err();
        assert!(matches!(
            err,
            Error::Cancelled(OperationCancelled {
                phase: OperationPhase::Layout,
                reason: CancelReason::DeadlineExceeded,
            })
        ));
        assert_eq!(meter.used(), 5);

        // 3) Same race inside flush_for_direct_meter(): deadline expires right after charging
        //    buffered adapter work, so with_direct_meter MUST NOT invoke its callback.
        let base = Instant::now();
        let reads = Arc::new(AtomicUsize::new(0));
        let clock_reads = Arc::clone(&reads);
        let control = OperationControl::with_test_clock(Arc::new(move || {
            let call = clock_reads.fetch_add(1, Ordering::AcqRel);
            if call >= 3 {
                base + Duration::from_millis(20)
            } else {
                base
            }
        }))
        .with_deadline(Duration::from_millis(10));
        let meter = Arc::new(OperationWorkMeter::new_with_control(
            RenderResourcePolicy::unbounded_for_trusted_input(),
            control,
        ));
        let mut invoked = false;
        let err = OperationLayoutWorkControl::scope(Arc::clone(&meter), |work| {
            for _ in 0..4 {
                work.charge_adapter(1)?;
            }
            work.with_direct_meter(|_| {
                invoked = true;
                Ok(())
            })
        })
        .unwrap_err();
        assert!(
            !invoked,
            "direct-meter callback must not run when deadline expired after flushing pending work"
        );
        assert!(matches!(
            err,
            Error::Cancelled(OperationCancelled {
                phase: OperationPhase::Layout,
                reason: CancelReason::DeadlineExceeded,
            })
        ));
        assert_eq!(meter.used(), 4);
    }
}
