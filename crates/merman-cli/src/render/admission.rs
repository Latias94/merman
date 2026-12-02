use crate::error::CliError;
use crate::resources::{CheckedSchedulingWeight, ResolvedResourcePolicy, ResourceLedgerError};
#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
#[cfg(any(feature = "svg", feature = "ascii"))]
use std::time::Duration;

const MIB: u64 = 1024 * 1024;
const INITIAL_SOURCE_ALLOCATION_MULTIPLIER: u64 = 4;
const INITIAL_PARSE_BASE_BYTES: u64 = 4 * MIB;
#[cfg(feature = "svg")]
const DYNAMIC_LAYOUT_ITEM_WEIGHT_BYTES: u64 = 4096;
#[cfg(feature = "svg")]
const DYNAMIC_LAYOUT_MIN_BYTES: u64 = 2 * MIB;
#[cfg(feature = "svg")]
const SVG_ALLOCATION_MULTIPLIER: u64 = 2;
#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
const RAW_SVG_ALLOCATION_MULTIPLIER: u64 = 3;
const SOURCE_ALLOCATION_MULTIPLIER: u64 = 2;
const MODEL_TEXT_ALLOCATION_MULTIPLIER: u64 = 2;
const MODEL_ITEM_WEIGHT_BYTES: u64 = 256;
#[cfg(feature = "svg")]
// Work includes materialized geometry as well as repeated computation. Retain this conservative
// allowance until a separate derived-storage limit exists: input item counts alone miss long-edge
// dummy nodes, including allocations on rejected layouts. This is not a measured RSS bound.
const LAYOUT_WORK_UNIT_WEIGHT_BYTES: u64 = 64;
#[cfg(feature = "ascii")]
const ASCII_GRID_CELL_WEIGHT_BYTES: u64 = 64;
#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
const EMBEDDED_PIXEL_BYTES: u64 = 8;
#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
const ENCODER_AND_STACK_OVERHEAD_BYTES: u64 = 9 * MIB;
const BASIC_BACKEND_OVERHEAD_BYTES: u64 = MIB;

#[derive(Clone)]
pub(super) struct BackendAdmission {
    budget: Arc<BackendAdmissionBudget>,
    weight: u64,
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    actual_prefix_weight: u64,
    enforce_actual_bound: bool,
}

impl BackendAdmission {
    #[cfg(feature = "svg")]
    pub(super) fn for_svg(resources: &ResolvedResourcePolicy) -> Result<Self, CliError> {
        let Some(_) = resources.batch().scheduling_weight_bytes else {
            return Self::unbounded(resources);
        };
        let svg = required_svg_limit(resources)?;
        let weight = checked_sum(&[
            svg_mermaid_phase_weight(resources)?,
            checked_mul(svg, SVG_ALLOCATION_MULTIPLIER)?,
            BASIC_BACKEND_OVERHEAD_BYTES,
        ])?;
        Self::bounded(resources, weight)
    }

    #[cfg(feature = "ascii")]
    pub(super) fn for_text(
        resources: &ResolvedResourcePolicy,
        ascii_resources: merman::ascii::AsciiResourcePolicy,
    ) -> Result<Self, CliError> {
        let Some(_) = resources.batch().scheduling_weight_bytes else {
            return Self::unbounded(resources);
        };
        let Some(grid_cells) =
            ascii_resources.value(merman::ascii::AsciiResourceLimitId::MaxGridCells)
        else {
            return Self::exclusive_unmeasured(resources);
        };
        let Some(document_cells) =
            ascii_resources.value(merman::ascii::AsciiResourceLimitId::MaxDocumentCells)
        else {
            return Self::exclusive_unmeasured(resources);
        };
        let Some(output_bytes) =
            ascii_resources.value(merman::ascii::AsciiResourceLimitId::MaxOutputBytes)
        else {
            return Self::exclusive_unmeasured(resources);
        };
        let surface_cells = u64::try_from(grid_cells.max(document_cells)).map_err(|_| {
            CliError::InvalidInput("ASCII surface admission weight does not fit u64".to_string())
        })?;
        let output_bytes = u64::try_from(output_bytes).map_err(|_| {
            CliError::InvalidInput("ASCII output admission weight does not fit u64".to_string())
        })?;
        let weight = checked_sum(&[
            semantic_phase_weight(resources)?,
            checked_mul(surface_cells, ASCII_GRID_CELL_WEIGHT_BYTES)?,
            output_bytes,
            BASIC_BACKEND_OVERHEAD_BYTES,
        ])?;
        Self::bounded(resources, weight)
    }

    #[cfg(any(feature = "png", feature = "jpeg"))]
    pub(super) fn for_raster(
        resources: &ResolvedResourcePolicy,
        options: &merman::svg::export::RasterOptions,
        bytes_per_pixel: u64,
        raw_svg: bool,
    ) -> Result<Self, CliError> {
        let Some(_) = resources.batch().scheduling_weight_bytes else {
            return Self::unbounded(resources);
        };
        let svg = required_svg_limit(resources)?;
        let (mermaid, layout) = if raw_svg {
            (0, 0)
        } else {
            (
                semantic_phase_weight(resources)?,
                checked_sum(&[
                    layout_phase_weight(resources)?,
                    BASIC_BACKEND_OVERHEAD_BYTES,
                ])?,
            )
        };
        let svg_multiplier = if raw_svg {
            RAW_SVG_ALLOCATION_MULTIPLIER
        } else {
            SVG_ALLOCATION_MULTIPLIER
        };
        let prefix = checked_sum(&[mermaid, checked_mul(svg, svg_multiplier)?])?;
        let output_pixels = options.size_limit.max_pixels;
        let embedded_pixels = options.embedded_image_limit.max_total_pixels;
        let embedded_bytes = options
            .embedded_image_limit
            .max_total_bytes
            .map(|bytes| bytes.min(svg));
        let (Some(output_pixels), Some(embedded_pixels), Some(embedded_bytes)) =
            (output_pixels, embedded_pixels, embedded_bytes)
        else {
            return Self::exclusive(resources, prefix, layout, embedded_bytes.unwrap_or(svg));
        };
        let encoding = checked_sum(&[
            embedded_bytes,
            checked_mul(output_pixels, bytes_per_pixel)?,
            checked_mul(embedded_pixels, EMBEDDED_PIXEL_BYTES)?,
            ENCODER_AND_STACK_OVERHEAD_BYTES,
        ])?;
        Self::bounded_encoding(resources, prefix, layout, encoding)
    }

    #[cfg(feature = "pdf")]
    pub(super) fn for_pdf(
        resources: &ResolvedResourcePolicy,
        options: &merman::svg::export::PdfOptions,
        raw_svg: bool,
    ) -> Result<Self, CliError> {
        let Some(_) = resources.batch().scheduling_weight_bytes else {
            return Self::unbounded(resources);
        };
        let svg = required_svg_limit(resources)?;
        let (mermaid, layout) = if raw_svg {
            (0, 0)
        } else {
            (
                semantic_phase_weight(resources)?,
                checked_sum(&[
                    layout_phase_weight(resources)?,
                    BASIC_BACKEND_OVERHEAD_BYTES,
                ])?,
            )
        };
        let svg_multiplier = if raw_svg {
            RAW_SVG_ALLOCATION_MULTIPLIER
        } else {
            SVG_ALLOCATION_MULTIPLIER
        };
        let prefix = checked_sum(&[mermaid, checked_mul(svg, svg_multiplier)?])?;
        let filter_pixels = options.filter_image_limit.max_total_pixels;
        let embedded_pixels = options.embedded_image_limit.max_total_pixels;
        let embedded_bytes = options
            .embedded_image_limit
            .max_total_bytes
            .map(|bytes| bytes.min(svg));
        let (Some(filter_pixels), Some(embedded_pixels), Some(embedded_bytes)) =
            (filter_pixels, embedded_pixels, embedded_bytes)
        else {
            return Self::exclusive(resources, prefix, layout, embedded_bytes.unwrap_or(svg));
        };
        let encoding = checked_sum(&[
            embedded_bytes,
            checked_mul(filter_pixels, 8)?,
            checked_mul(embedded_pixels, EMBEDDED_PIXEL_BYTES)?,
            ENCODER_AND_STACK_OVERHEAD_BYTES,
        ])?;
        Self::bounded_encoding(resources, prefix, layout, encoding)
    }

    fn bounded(resources: &ResolvedResourcePolicy, weight: u64) -> Result<Self, CliError> {
        let ledger = resources.checked_scheduling_weight();
        ledger.check_single(weight)?;
        Ok(Self {
            budget: Arc::new(BackendAdmissionBudget::new(ledger)),
            weight,
            #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
            actual_prefix_weight: 0,
            enforce_actual_bound: true,
        })
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    fn bounded_encoding(
        resources: &ResolvedResourcePolicy,
        prefix: u64,
        layout: u64,
        encoding: u64,
    ) -> Result<Self, CliError> {
        // The typed operation consumes the semantic/layout artifact before encoding its SVG.
        // Keep the shared prefix conservative, but reserve only the larger transient phase.
        let mut admission =
            Self::bounded(resources, checked_sum(&[prefix, layout.max(encoding)])?)?;
        admission.actual_prefix_weight = prefix;
        Ok(admission)
    }

    fn unbounded(resources: &ResolvedResourcePolicy) -> Result<Self, CliError> {
        let mut admission = Self::bounded(resources, 1)?;
        admission.enforce_actual_bound = false;
        Ok(admission)
    }

    #[cfg(feature = "ascii")]
    fn exclusive_unmeasured(resources: &ResolvedResourcePolicy) -> Result<Self, CliError> {
        let ledger = resources.checked_scheduling_weight();
        let weight = ledger.max().ok_or_else(|| {
            CliError::InvalidInput(
                "exclusive backend admission requires a finite scheduling budget".to_string(),
            )
        })?;
        Ok(Self {
            budget: Arc::new(BackendAdmissionBudget::new(ledger)),
            weight,
            #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
            actual_prefix_weight: 0,
            enforce_actual_bound: false,
        })
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    fn exclusive(
        resources: &ResolvedResourcePolicy,
        prefix: u64,
        layout: u64,
        preparation_bytes: u64,
    ) -> Result<Self, CliError> {
        let ledger = resources.checked_scheduling_weight();
        let weight = ledger.max().ok_or_else(|| {
            CliError::InvalidInput(
                "exclusive backend admission requires a finite scheduling budget".to_string(),
            )
        })?;
        let encoding_floor = checked_sum(&[preparation_bytes, ENCODER_AND_STACK_OVERHEAD_BYTES])?;
        ledger.check_single(checked_sum(&[prefix, layout.max(encoding_floor)])?)?;
        ledger.check_single(weight)?;
        Ok(Self {
            budget: Arc::new(BackendAdmissionBudget::new(ledger)),
            weight,
            actual_prefix_weight: prefix,
            enforce_actual_bound: true,
        })
    }

    /// Admits one backend operation while observing its cooperative control at the blocking
    /// boundary. The short timed waits keep cancellation and deadlines responsive without
    /// introducing an asynchronous executor into the synchronous CLI path.
    #[cfg(test)]
    pub(super) fn acquire_controlled(
        &self,
        control: &merman::OperationControl,
    ) -> Result<BackendPermit, CliError> {
        self.acquire_weight_controlled(self.weight, control)
    }

    /// Admits a lightweight initial parse permit sized to the input source rather than the
    /// worst-case policy envelope, allowing multiple diagrams to proceed concurrently before
    /// dynamic phase weights are known.
    #[cfg(any(feature = "svg", feature = "ascii"))]
    pub(super) fn acquire_initial_controlled(
        &self,
        source_bytes: usize,
        control: &merman::OperationControl,
    ) -> Result<BackendPermit, CliError> {
        let initial = self.initial_parse_weight(source_bytes)?;
        self.acquire_weight_controlled(initial, control)
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    fn acquire_weight_controlled(
        &self,
        requested: u64,
        control: &merman::OperationControl,
    ) -> Result<BackendPermit, CliError> {
        self.budget
            .acquire_controlled(requested, control)
            .map_err(|error| match error {
                ControlledAcquireError::Cancelled(error) => CliError::cancelled(error),
                ControlledAcquireError::Resource(error) => CliError::from(error),
            })
    }

    fn is_bounded(&self) -> bool {
        self.budget.maximum().is_some()
    }

    pub(super) fn initial_parse_weight(&self, source_bytes: usize) -> Result<u64, CliError> {
        if !self.is_bounded() {
            return Ok(1);
        }
        let source = u64::try_from(source_bytes).map_err(|_| {
            CliError::InvalidInput("source length does not fit admission accounting".to_string())
        })?;
        let estimate = checked_sum(&[
            checked_mul(source, INITIAL_SOURCE_ALLOCATION_MULTIPLIER)?,
            INITIAL_PARSE_BASE_BYTES,
        ])?;
        Ok(estimate.min(self.weight))
    }

    #[cfg(feature = "svg")]
    pub(super) fn layout_phase_dynamic_weight(
        &self,
        source_bytes: usize,
        complexity: merman::model::resources::ModelComplexity,
    ) -> Result<u64, CliError> {
        if !self.is_bounded() {
            return Ok(1);
        }
        let source = u64::try_from(source_bytes).map_err(|_| {
            CliError::InvalidInput("source length does not fit admission accounting".to_string())
        })?;
        let items = u64::try_from(complexity.items).map_err(|_| {
            CliError::InvalidInput("model item count does not fit admission accounting".to_string())
        })?;
        let text = u64::try_from(complexity.text_bytes).map_err(|_| {
            CliError::InvalidInput(
                "model text length does not fit admission accounting".to_string(),
            )
        })?;
        let semantic = checked_sum(&[
            checked_mul(source, SOURCE_ALLOCATION_MULTIPLIER)?,
            checked_mul(items, MODEL_ITEM_WEIGHT_BYTES)?,
            checked_mul(text, MODEL_TEXT_ALLOCATION_MULTIPLIER)?,
        ])?;
        let layout_and_svg =
            checked_mul(items, DYNAMIC_LAYOUT_ITEM_WEIGHT_BYTES)?.max(DYNAMIC_LAYOUT_MIN_BYTES);
        let estimate = checked_sum(&[semantic, layout_and_svg, BASIC_BACKEND_OVERHEAD_BYTES])?;
        Ok(estimate.min(self.weight))
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    pub(super) fn post_svg_weight(&self, svg_bytes: usize, raw_svg: bool) -> Result<u64, CliError> {
        if !self.is_bounded() {
            return Ok(1);
        }
        let svg = u64::try_from(svg_bytes).map_err(|_| {
            CliError::InvalidInput("SVG length does not fit admission accounting".to_string())
        })?;
        let multiplier = if raw_svg {
            RAW_SVG_ALLOCATION_MULTIPLIER
        } else {
            SVG_ALLOCATION_MULTIPLIER
        };
        let estimate = checked_sum(&[checked_mul(svg, multiplier)?, BASIC_BACKEND_OVERHEAD_BYTES])?;
        Ok(estimate.min(self.weight))
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    pub(super) fn encode_phase_dynamic_weight(
        &self,
        svg_bytes: usize,
        raw_svg: bool,
        actual_encoding: u64,
    ) -> Result<u64, CliError> {
        self.ensure_actual_weight(actual_encoding)?;
        if !self.is_bounded() {
            return Ok(1);
        }
        let svg = u64::try_from(svg_bytes).map_err(|_| {
            CliError::InvalidInput("SVG length does not fit admission accounting".to_string())
        })?;
        let multiplier = if raw_svg {
            RAW_SVG_ALLOCATION_MULTIPLIER
        } else {
            SVG_ALLOCATION_MULTIPLIER
        };
        let actual = checked_sum(&[checked_mul(svg, multiplier)?, actual_encoding])?;
        Ok(actual.min(self.weight))
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    pub(super) fn materialized_output_weight(&self, output_bytes: usize) -> u64 {
        if !self.is_bounded() {
            return 1;
        }
        u64::try_from(output_bytes)
            .unwrap_or(self.weight)
            .min(self.weight)
    }

    #[cfg(test)]
    pub(super) fn peak_concurrent_permits(&self) -> usize {
        self.budget.peak_active_permits.load(Ordering::Acquire)
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    pub(super) fn ensure_actual_weight(&self, actual_encoding: u64) -> Result<(), CliError> {
        let actual = checked_sum(&[self.actual_prefix_weight, actual_encoding])?;
        if self.enforce_actual_bound && actual > self.weight {
            if self
                .budget
                .maximum()
                .is_some_and(|maximum| actual > maximum)
            {
                self.budget.check_single(actual)?;
            }
            return Err(CliError::Internal(format!(
                "backend admission estimate was too small: actual={actual} reserved={}",
                self.weight
            )));
        }
        Ok(())
    }
}

#[cfg(any(feature = "png", feature = "jpeg"))]
pub(super) fn actual_raster_weight(
    plan: merman::svg::export::RasterPlan,
    embedded: merman::svg::export::EmbeddedImagePlan,
    bytes_per_pixel: u64,
) -> Result<u64, CliError> {
    let output_pixels = checked_mul(u64::from(plan.width_px), u64::from(plan.height_px))?;
    checked_encoding_weight(output_pixels, bytes_per_pixel, embedded)
}

#[cfg(feature = "pdf")]
pub(super) fn actual_pdf_weight(
    filter_plan: merman::svg::export::PdfFilterImagePlan,
    embedded: merman::svg::export::EmbeddedImagePlan,
) -> Result<u64, CliError> {
    checked_encoding_weight(filter_plan.effective_image_pixels, 8, embedded)
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
fn checked_encoding_weight(
    primary_pixels: u64,
    primary_bytes_per_pixel: u64,
    embedded: merman::svg::export::EmbeddedImagePlan,
) -> Result<u64, CliError> {
    checked_sum(&[
        checked_mul(primary_pixels, primary_bytes_per_pixel)?,
        embedded.total_data_bytes,
        checked_mul(embedded.total_pixels, EMBEDDED_PIXEL_BYTES)?,
        ENCODER_AND_STACK_OVERHEAD_BYTES,
    ])
}

struct BackendAdmissionBudget {
    in_flight: Mutex<CheckedSchedulingWeight>,
    capacity_changed: Condvar,
    #[cfg(test)]
    active_permits: AtomicUsize,
    #[cfg(test)]
    peak_active_permits: AtomicUsize,
}

#[cfg(any(feature = "svg", feature = "ascii"))]
enum ControlledAcquireError {
    Cancelled(merman::OperationCancelled),
    Resource(ResourceLedgerError),
}

impl BackendAdmissionBudget {
    fn new(in_flight: CheckedSchedulingWeight) -> Self {
        Self {
            in_flight: Mutex::new(in_flight),
            capacity_changed: Condvar::new(),
            #[cfg(test)]
            active_permits: AtomicUsize::new(0),
            #[cfg(test)]
            peak_active_permits: AtomicUsize::new(0),
        }
    }

    fn maximum(&self) -> Option<u64> {
        self.in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .max()
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    fn check_single(&self, requested: u64) -> Result<(), ResourceLedgerError> {
        self.in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .check_single(requested)
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    fn acquire_controlled(
        self: &Arc<Self>,
        requested: u64,
        control: &merman::OperationControl,
    ) -> Result<BackendPermit, ControlledAcquireError> {
        let mut in_flight = self
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        in_flight
            .check_single(requested)
            .map_err(ControlledAcquireError::Resource)?;
        loop {
            control
                .checkpoint_at(merman::OperationPhase::Admission)
                .map_err(ControlledAcquireError::Cancelled)?;
            match in_flight.try_acquire(requested) {
                Ok(()) => break,
                Err(
                    ResourceLedgerError::LimitExceeded { .. }
                    | ResourceLedgerError::ArithmeticOverflow { .. },
                ) if in_flight.max().is_some() => {
                    let (next, _) = self
                        .capacity_changed
                        .wait_timeout(in_flight, Duration::from_millis(25))
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    in_flight = next;
                }
                Err(error) => return Err(ControlledAcquireError::Resource(error)),
            }
        }
        #[cfg(test)]
        {
            let active = self.active_permits.fetch_add(1, Ordering::AcqRel) + 1;
            self.peak_active_permits.fetch_max(active, Ordering::AcqRel);
        }
        Ok(BackendPermit {
            budget: Arc::clone(self),
            weight: requested,
        })
    }

    #[cfg(feature = "svg")]
    fn resize_controlled(
        &self,
        current: &mut u64,
        requested: u64,
        control: &merman::OperationControl,
    ) -> Result<(), ControlledAcquireError> {
        let mut in_flight = self
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        in_flight
            .check_single(requested)
            .map_err(ControlledAcquireError::Resource)?;
        if requested <= *current {
            let delta = *current - requested;
            if delta > 0 {
                in_flight
                    .release(delta)
                    .expect("a live backend permit must own its charged weight");
                *current = requested;
                self.capacity_changed.notify_all();
            }
            drop(in_flight);
            control
                .checkpoint_at(merman::OperationPhase::Admission)
                .map_err(ControlledAcquireError::Cancelled)?;
            return Ok(());
        }

        control
            .checkpoint_at(merman::OperationPhase::Admission)
            .map_err(ControlledAcquireError::Cancelled)?;
        let delta = requested - *current;
        if in_flight.try_acquire(delta).is_ok() {
            *current = requested;
            return Ok(());
        }

        // Contended grow: temporarily release the held weight so peer workers cannot deadlock
        // while simultaneously upgrading permits, then acquire the complete target weight.
        if *current > 0 {
            in_flight
                .release(*current)
                .expect("a live backend permit must own its charged weight");
            *current = 0;
            self.capacity_changed.notify_all();
        }
        loop {
            control
                .checkpoint_at(merman::OperationPhase::Admission)
                .map_err(ControlledAcquireError::Cancelled)?;
            match in_flight.try_acquire(requested) {
                Ok(()) => {
                    *current = requested;
                    return Ok(());
                }
                Err(
                    ResourceLedgerError::LimitExceeded { .. }
                    | ResourceLedgerError::ArithmeticOverflow { .. },
                ) if in_flight.max().is_some() => {
                    let (next, _) = self
                        .capacity_changed
                        .wait_timeout(in_flight, Duration::from_millis(25))
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    in_flight = next;
                }
                Err(error) => return Err(ControlledAcquireError::Resource(error)),
            }
        }
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    fn shrink(&self, current: &mut u64, requested: u64) {
        if requested >= *current {
            return;
        }
        let delta = *current - requested;
        let mut in_flight = self
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        in_flight
            .release(delta)
            .expect("a live backend permit must own its charged weight");
        *current = requested;
        self.capacity_changed.notify_all();
    }
}

pub(super) struct BackendPermit {
    budget: Arc<BackendAdmissionBudget>,
    weight: u64,
}

impl BackendPermit {
    #[cfg(feature = "svg")]
    pub(super) fn resize_controlled(
        &mut self,
        requested: u64,
        control: &merman::OperationControl,
    ) -> Result<(), CliError> {
        self.budget
            .resize_controlled(&mut self.weight, requested, control)
            .map_err(|error| match error {
                ControlledAcquireError::Cancelled(error) => CliError::cancelled(error),
                ControlledAcquireError::Resource(error) => CliError::from(error),
            })
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    pub(super) fn shrink_to(&mut self, requested: u64) {
        self.budget.shrink(&mut self.weight, requested);
    }
}

impl Drop for BackendPermit {
    fn drop(&mut self) {
        #[cfg(test)]
        self.budget.active_permits.fetch_sub(1, Ordering::AcqRel);
        if self.weight == 0 {
            return;
        }
        let mut in_flight = self
            .budget
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        in_flight
            .release(self.weight)
            .expect("a live backend permit must own its charged weight");
        self.weight = 0;
        self.budget.capacity_changed.notify_all();
    }
}

fn semantic_phase_weight(resources: &ResolvedResourcePolicy) -> Result<u64, CliError> {
    use merman::model::resources::InputResourceLimitId;

    let source = required_input_limit(
        resources,
        InputResourceLimitId::MaxSourceBytes,
        "max_source_bytes",
    )?;
    let model_items = required_input_limit(
        resources,
        InputResourceLimitId::MaxModelItems,
        "max_model_items",
    )?;
    let model_text = required_input_limit(
        resources,
        InputResourceLimitId::MaxModelTextBytes,
        "max_model_text_bytes",
    )?;
    checked_sum(&[
        checked_mul(source, SOURCE_ALLOCATION_MULTIPLIER)?,
        checked_mul(model_items, MODEL_ITEM_WEIGHT_BYTES)?,
        checked_mul(model_text, MODEL_TEXT_ALLOCATION_MULTIPLIER)?,
    ])
}

#[cfg(feature = "svg")]
fn svg_mermaid_phase_weight(resources: &ResolvedResourcePolicy) -> Result<u64, CliError> {
    checked_sum(&[
        semantic_phase_weight(resources)?,
        layout_phase_weight(resources)?,
    ])
}

#[cfg(feature = "svg")]
fn layout_phase_weight(resources: &ResolvedResourcePolicy) -> Result<u64, CliError> {
    checked_mul(
        required_render_limit(
            resources,
            merman::svg::ResourceLimitId::MaxLayoutWorkUnits,
            "max_layout_work_units",
        )?,
        LAYOUT_WORK_UNIT_WEIGHT_BYTES,
    )
}

fn required_input_limit(
    resources: &ResolvedResourcePolicy,
    id: merman::model::resources::InputResourceLimitId,
    name: &'static str,
) -> Result<u64, CliError> {
    required_usize_bound(resources.input_policy().value(id), name)
}

#[cfg(feature = "svg")]
fn required_svg_limit(resources: &ResolvedResourcePolicy) -> Result<u64, CliError> {
    required_render_limit(
        resources,
        merman::svg::ResourceLimitId::MaxSvgBytes,
        "max_svg_bytes",
    )
}

#[cfg(feature = "svg")]
fn required_render_limit(
    resources: &ResolvedResourcePolicy,
    id: merman::svg::ResourceLimitId,
    name: &'static str,
) -> Result<u64, CliError> {
    required_usize_bound(resources.render_policy().value(id), name)
}

fn required_usize_bound(value: Option<usize>, name: &'static str) -> Result<u64, CliError> {
    let value = value.ok_or_else(|| {
        CliError::InvalidInput(format!(
            "{name} must remain bounded while max_scheduling_weight_bytes is bounded"
        ))
    })?;
    u64::try_from(value)
        .map_err(|_| CliError::InvalidInput(format!("{name} does not fit admission accounting")))
}

fn checked_mul(value: u64, multiplier: u64) -> Result<u64, CliError> {
    value.checked_mul(multiplier).ok_or_else(|| {
        CliError::InvalidInput("backend admission weight arithmetic overflow".to_string())
    })
}

fn checked_sum(values: &[u64]) -> Result<u64, CliError> {
    values.iter().try_fold(0_u64, |total, value| {
        total.checked_add(*value).ok_or_else(|| {
            CliError::InvalidInput("backend admission weight arithmetic overflow".to_string())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman::model::resources::ResourceProfile;
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::time::Duration;

    #[test]
    fn admission_blocks_until_the_owned_permit_is_released() {
        let mut policy = ResolvedResourcePolicy::for_profile(ResourceProfile::Constrained);
        policy
            .apply_override("max_scheduling_weight_bytes", 10)
            .unwrap();
        let admission = BackendAdmission::bounded(&policy, 6).unwrap();
        let first = admission
            .acquire_controlled(&merman::OperationControl::new())
            .unwrap();
        let worker_admission = admission.clone();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (acquired_tx, acquired_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            ready_tx.send(()).unwrap();
            let _second = worker_admission
                .acquire_controlled(&merman::OperationControl::new())
                .unwrap();
            acquired_tx.send(()).unwrap();
        });
        ready_rx.recv().unwrap();
        assert!(matches!(
            acquired_rx.recv_timeout(Duration::from_millis(50)),
            Err(RecvTimeoutError::Timeout)
        ));
        drop(first);
        acquired_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("waiting backend should resume after permit release");
        worker.join().unwrap();
    }

    #[test]
    fn oversized_backend_is_rejected_during_preparation() {
        let mut policy = ResolvedResourcePolicy::for_profile(ResourceProfile::Constrained);
        policy
            .apply_override("max_scheduling_weight_bytes", 10)
            .unwrap();
        let error = match BackendAdmission::bounded(&policy, 11) {
            Ok(_) => panic!("oversized backend should be rejected"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("max_scheduling_weight_bytes"));
    }

    #[test]
    fn admission_estimates_reject_integer_overflow() {
        let error = checked_mul(u64::MAX, 2).expect_err("overflow must be explicit");
        assert!(error.to_string().contains("arithmetic overflow"));

        let error = checked_sum(&[u64::MAX, 1]).expect_err("overflow must be explicit");
        assert!(error.to_string().contains("arithmetic overflow"));
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[test]
    fn encoded_admission_reserves_the_larger_transient_phase_at_the_exact_boundary() {
        for (layout, encoding) in [(20, 60), (60, 20), (60, 60)] {
            let mut policy = ResolvedResourcePolicy::for_profile(ResourceProfile::Constrained);
            policy
                .apply_override("max_scheduling_weight_bytes", 100)
                .unwrap();
            let admission = BackendAdmission::bounded_encoding(&policy, 40, layout, encoding)
                .expect("the fixed prefix and larger phase exactly fit");
            assert_eq!(admission.weight, 100);
            admission
                .ensure_actual_weight(60)
                .expect("actual encoding uses the shared prefix without retired layout state");
            let error = admission.ensure_actual_weight(61).unwrap_err();
            assert!(error.to_string().contains("max_scheduling_weight_bytes"));

            policy
                .apply_override("max_scheduling_weight_bytes", 99)
                .unwrap();
            let error = match BackendAdmission::bounded_encoding(&policy, 40, layout, encoding) {
                Ok(_) => panic!("one byte over the scheduling limit must be rejected"),
                Err(error) => error,
            };
            assert!(error.to_string().contains("max_scheduling_weight_bytes"));
        }

        let mut policy = ResolvedResourcePolicy::for_profile(ResourceProfile::Constrained);
        policy
            .apply_override("max_scheduling_weight_bytes", 200)
            .unwrap();
        let admission = BackendAdmission::bounded_encoding(&policy, 40, 60, 20).unwrap();
        let error = admission.ensure_actual_weight(61).unwrap_err();
        assert_eq!(error.exit_code(), std::process::ExitCode::from(3));
        assert!(error.to_string().contains("estimate was too small"));
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[test]
    fn encoded_admission_checks_only_live_phase_arithmetic_for_overflow() {
        let mut policy = ResolvedResourcePolicy::for_profile(ResourceProfile::Constrained);
        policy
            .apply_override("max_scheduling_weight_bytes", u64::MAX)
            .unwrap();
        let admission = BackendAdmission::bounded_encoding(&policy, 0, u64::MAX, u64::MAX)
            .expect("disjoint phases must not overflow by being added together");
        assert_eq!(admission.weight, u64::MAX);
        admission.ensure_actual_weight(u64::MAX).unwrap();

        for (layout, encoding) in [(u64::MAX, 1), (1, u64::MAX)] {
            let error = match BackendAdmission::bounded_encoding(&policy, 1, layout, encoding) {
                Ok(_) => panic!("overflow in a live phase must be rejected"),
                Err(error) => error,
            };
            assert!(error.to_string().contains("arithmetic overflow"));
        }
        let admission = BackendAdmission::bounded_encoding(&policy, 1, 1, 1).unwrap();
        let error = admission.ensure_actual_weight(u64::MAX).unwrap_err();
        assert!(error.to_string().contains("arithmetic overflow"));
    }

    #[cfg(feature = "svg")]
    #[test]
    fn bounded_profiles_admit_default_graphical_backends() {
        for profile in [
            ResourceProfile::Constrained,
            ResourceProfile::Interactive,
            ResourceProfile::TrustedNative,
        ] {
            let policy = ResolvedResourcePolicy::for_profile(profile);
            BackendAdmission::for_svg(&policy).expect("default SVG must fit its profile");
            #[cfg(any(feature = "png", feature = "jpeg"))]
            for bytes_per_pixel in [8, 10] {
                for raw_svg in [false, true] {
                    BackendAdmission::for_raster(
                        &policy,
                        &merman::svg::export::RasterOptions::default(),
                        bytes_per_pixel,
                        raw_svg,
                    )
                    .expect("default raster output must fit its profile");
                }
            }
            #[cfg(feature = "pdf")]
            for raw_svg in [false, true] {
                BackendAdmission::for_pdf(
                    &policy,
                    &merman::svg::export::PdfOptions::default(),
                    raw_svg,
                )
                .expect("default PDF must fit its profile");
            }
        }
    }

    #[cfg(feature = "pdf")]
    #[test]
    fn raising_layout_budget_does_not_add_retired_layout_to_pdf_encoding() {
        let mut policy = ResolvedResourcePolicy::for_profile(ResourceProfile::TrustedNative);
        policy
            .apply_override("max_layout_work_units", 1_000_000)
            .unwrap();
        let options = merman::svg::export::PdfOptions::default();
        let raw_before = BackendAdmission::for_pdf(&policy, &options, true).unwrap();
        let svg_before = BackendAdmission::for_svg(&policy).unwrap();
        policy
            .apply_override("max_layout_work_units", 20_000_000)
            .unwrap();
        let mermaid = BackendAdmission::for_pdf(&policy, &options, false)
            .expect("layout and encoding separately fit the native scheduling pool");
        let raw_after = BackendAdmission::for_pdf(&policy, &options, true).unwrap();
        let svg_after = BackendAdmission::for_svg(&policy).unwrap();
        assert_eq!(raw_before.weight, raw_after.weight);
        assert_eq!(
            svg_after.weight - svg_before.weight,
            19_000_000 * LAYOUT_WORK_UNIT_WEIGHT_BYTES,
            "SVG-only admission must keep its existing layout accounting"
        );
        assert_eq!(mermaid.weight, svg_after.weight);
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[test]
    fn encoded_permit_is_released_after_an_actual_weight_rejection() {
        let mut policy = ResolvedResourcePolicy::for_profile(ResourceProfile::Constrained);
        policy
            .apply_override("max_scheduling_weight_bytes", 100)
            .unwrap();
        let admission = BackendAdmission::bounded_encoding(&policy, 40, 60, 20).unwrap();
        let permit = admission
            .acquire_controlled(&merman::OperationControl::new())
            .unwrap();
        assert_eq!(admission.budget.in_flight.lock().unwrap().used(), 100);
        assert!(admission.ensure_actual_weight(61).is_err());
        drop(permit);
        assert_eq!(admission.budget.in_flight.lock().unwrap().used(), 0);
        admission
            .acquire_controlled(&merman::OperationControl::new())
            .expect("a subsequent operation must be admitted after failure");
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[test]
    fn encoding_underestimation_is_an_operational_error() {
        let mut policy = ResolvedResourcePolicy::for_profile(ResourceProfile::Constrained);
        policy
            .apply_override("max_scheduling_weight_bytes", 200)
            .unwrap();
        let admission = BackendAdmission::bounded_encoding(&policy, 40, 60, 20).unwrap();
        let error = admission.ensure_actual_weight(61).unwrap_err();
        assert_eq!(error.exit_code(), std::process::ExitCode::from(3));
        assert!(
            error
                .to_string()
                .contains("backend admission estimate was too small")
        );
    }

    #[test]
    fn cancelled_admission_wait_does_not_consume_capacity() {
        let mut policy = ResolvedResourcePolicy::for_profile(ResourceProfile::Constrained);
        policy
            .apply_override("max_scheduling_weight_bytes", 10)
            .unwrap();
        let admission = BackendAdmission::bounded(&policy, 6).unwrap();
        let permit = admission
            .acquire_controlled(&merman::OperationControl::new())
            .unwrap();
        let control = merman::OperationControl::new();
        let worker_control = control.clone();
        let worker_admission = admission.clone();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (finished_tx, finished_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            ready_tx.send(()).unwrap();
            let result = worker_admission.acquire_controlled(&worker_control);
            let error = match result {
                Ok(_) => panic!("the occupied pool must not admit the cancelled operation"),
                Err(error) => error,
            };
            finished_tx.send(error.to_string()).unwrap();
        });
        ready_rx.recv().unwrap();
        assert!(matches!(
            finished_rx.recv_timeout(Duration::from_millis(50)),
            Err(RecvTimeoutError::Timeout)
        ));
        control.cancel();
        let error = finished_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(
            error.contains("operation cancelled during admission"),
            "{error}"
        );
        worker.join().unwrap();
        assert_eq!(admission.budget.in_flight.lock().unwrap().used(), 6);
        drop(permit);
        assert_eq!(admission.budget.in_flight.lock().unwrap().used(), 0);
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[test]
    fn exclusive_admission_checks_fixed_and_actual_working_sets_together() {
        let mut policy = ResolvedResourcePolicy::for_profile(ResourceProfile::Constrained);
        let maximum = ENCODER_AND_STACK_OVERHEAD_BYTES + 100;
        policy
            .apply_override("max_scheduling_weight_bytes", maximum)
            .unwrap();
        let admission = BackendAdmission::exclusive(&policy, 40, 0, 0).unwrap();

        admission
            .ensure_actual_weight(ENCODER_AND_STACK_OVERHEAD_BYTES + 60)
            .expect("the combined working set exactly fits");
        let error = admission
            .ensure_actual_weight(ENCODER_AND_STACK_OVERHEAD_BYTES + 61)
            .expect_err("the combined working set exceeds the finite budget");
        assert!(error.to_string().contains("max_scheduling_weight_bytes"));
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[test]
    fn exclusive_admission_checks_both_phase_floors_at_the_exact_boundary() {
        let mut policy = ResolvedResourcePolicy::for_profile(ResourceProfile::Constrained);
        let phase = ENCODER_AND_STACK_OVERHEAD_BYTES + 60;
        policy
            .apply_override("max_scheduling_weight_bytes", phase + 40)
            .unwrap();
        let admission = BackendAdmission::exclusive(&policy, 40, phase, 60)
            .expect("sequential phase floors each exactly fit the pool");
        assert_eq!(admission.weight, phase + 40);
        admission.ensure_actual_weight(phase).unwrap();
        assert!(admission.ensure_actual_weight(phase + 1).is_err());

        for (layout, preparation_bytes) in [(phase + 1, 60), (phase, 61)] {
            let error = match BackendAdmission::exclusive(&policy, 40, layout, preparation_bytes) {
                Ok(_) => panic!("either phase exceeding the pool must be rejected"),
                Err(error) => error,
            };
            assert!(error.to_string().contains("max_scheduling_weight_bytes"));
        }
        for (prefix, layout, preparation_bytes) in [(1, u64::MAX, 0), (0, 0, u64::MAX)] {
            let error =
                match BackendAdmission::exclusive(&policy, prefix, layout, preparation_bytes) {
                    Ok(_) => panic!("exclusive phase arithmetic must not saturate"),
                    Err(error) => error,
                };
            assert!(error.to_string().contains("arithmetic overflow"));
        }
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[test]
    fn exclusive_admission_checks_the_known_backend_floor_during_preparation() {
        let mut policy = ResolvedResourcePolicy::for_profile(ResourceProfile::Constrained);
        policy
            .apply_override(
                "max_scheduling_weight_bytes",
                ENCODER_AND_STACK_OVERHEAD_BYTES,
            )
            .unwrap();

        let error = match BackendAdmission::exclusive(&policy, 1, 0, 0) {
            Ok(_) => panic!("the fixed prefix plus backend floor exceeds the budget"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("max_scheduling_weight_bytes"));
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[test]
    fn exclusive_admission_checks_bounded_embedded_bytes_during_preparation() {
        let mut policy = ResolvedResourcePolicy::for_profile(ResourceProfile::Constrained);
        let maximum = ENCODER_AND_STACK_OVERHEAD_BYTES + 100;
        policy
            .apply_override("max_scheduling_weight_bytes", maximum)
            .unwrap();

        let error = match BackendAdmission::exclusive(&policy, 40, 0, 61) {
            Ok(_) => panic!("bounded embedded bytes must be part of the preparation floor"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("max_scheduling_weight_bytes"));
    }

    #[cfg(any(feature = "png", feature = "jpeg"))]
    #[test]
    fn unbounded_embedded_images_use_the_svg_envelope_during_preparation() {
        let mut policy = ResolvedResourcePolicy::for_profile(ResourceProfile::Constrained);
        policy.apply_override("max_svg_bytes", 10).unwrap();
        policy
            .apply_override(
                "max_scheduling_weight_bytes",
                ENCODER_AND_STACK_OVERHEAD_BYTES + 39,
            )
            .unwrap();
        let options = merman::svg::export::RasterOptions {
            embedded_image_limit: merman::svg::export::EmbeddedImageLimit::unbounded(),
            ..Default::default()
        };

        let error = match BackendAdmission::for_raster(&policy, &options, 8, true) {
            Ok(_) => panic!("raw SVG bytes must bound embedded-image preparation"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("max_scheduling_weight_bytes"));
    }

    #[test]
    fn scheduling_overflow_waits_for_capacity_instead_of_failing() {
        let mut policy = ResolvedResourcePolicy::for_profile(ResourceProfile::Constrained);
        policy
            .apply_override("max_scheduling_weight_bytes", u64::MAX)
            .unwrap();
        let admission = BackendAdmission::bounded(&policy, u64::MAX).unwrap();
        let first = admission
            .acquire_controlled(&merman::OperationControl::new())
            .unwrap();
        let worker_admission = BackendAdmission::bounded(&policy, 1).unwrap();
        let shared_budget = Arc::clone(&admission.budget);
        let worker_admission = BackendAdmission {
            budget: shared_budget,
            ..worker_admission
        };
        let (ready_tx, ready_rx) = mpsc::channel();
        let (acquired_tx, acquired_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            ready_tx.send(()).unwrap();
            let _second = worker_admission
                .acquire_controlled(&merman::OperationControl::new())
                .unwrap();
            acquired_tx.send(()).unwrap();
        });
        ready_rx.recv().unwrap();
        assert!(matches!(
            acquired_rx.recv_timeout(Duration::from_millis(50)),
            Err(RecvTimeoutError::Timeout)
        ));
        drop(first);
        acquired_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("overflowing in-flight sum should resume after capacity is released");
        worker.join().unwrap();
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[test]
    fn actual_backend_weight_rejects_integer_overflow() {
        let embedded = merman::svg::export::EmbeddedImagePlan {
            data_resources: 1,
            raster_images: 1,
            largest_data_bytes: u64::MAX,
            total_data_bytes: u64::MAX,
            largest_raster_pixels: 1,
            total_pixels: 1,
        };
        let error = checked_encoding_weight(1, 1, embedded)
            .expect_err("actual backend accounting must not saturate");
        assert!(error.to_string().contains("arithmetic overflow"));
    }

    #[cfg(feature = "svg")]
    #[test]
    fn trusted_native_two_phase_admission_allows_concurrent_diagrams() {
        let policy = ResolvedResourcePolicy::for_profile(ResourceProfile::TrustedNative);
        let admission = BackendAdmission::for_svg(&policy).unwrap();
        let control = merman::OperationControl::new();
        let complexity = merman::model::resources::ModelComplexity::new(32, 512, 3);

        let mut permits = Vec::new();
        for _ in 0..8 {
            let mut permit = admission.acquire_initial_controlled(256, &control).unwrap();
            let layout_weight = admission
                .layout_phase_dynamic_weight(256, complexity)
                .unwrap();
            permit.resize_controlled(layout_weight, &control).unwrap();
            permits.push(permit);
        }
        assert_eq!(admission.peak_concurrent_permits(), 8);
        drop(permits);
        assert_eq!(admission.budget.in_flight.lock().unwrap().used(), 0);
    }

    #[cfg(feature = "svg")]
    #[test]
    fn contended_permit_growth_does_not_deadlock_and_preserves_single_limit() {
        let mut policy = ResolvedResourcePolicy::for_profile(ResourceProfile::Constrained);
        policy
            .apply_override("max_scheduling_weight_bytes", 50)
            .unwrap();
        let admission = BackendAdmission::bounded(&policy, 50).unwrap();
        let control = merman::OperationControl::new();

        let barrier = Arc::new(std::sync::Barrier::new(2));
        let mut handles = Vec::new();
        for _ in 0..2 {
            let admission = admission.clone();
            let control = control.clone();
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                let mut permit = admission.acquire_weight_controlled(25, &control).unwrap();
                barrier.wait();
                permit.resize_controlled(40, &control).unwrap();
                permit.shrink_to(10);
                drop(permit);
            }));
        }
        for handle in handles {
            handle
                .join()
                .expect("contended permit upgrades must finish without deadlock");
        }
        assert_eq!(admission.budget.in_flight.lock().unwrap().used(), 0);

        let mut permit = admission.acquire_weight_controlled(20, &control).unwrap();
        let error = permit
            .resize_controlled(51, &control)
            .expect_err("growing past max_scheduling_weight_bytes must fail");
        assert!(error.to_string().contains("max_scheduling_weight_bytes"));
        assert_eq!(admission.budget.in_flight.lock().unwrap().used(), 20);
        drop(permit);
        assert_eq!(admission.budget.in_flight.lock().unwrap().used(), 0);
    }
}
