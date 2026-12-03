//! Deterministic random streams for FCoSE.

use crate::error::WorkFailure;
use crate::work::WorkControl;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FcoseRandomSource {
    #[default]
    XorShift64Star,
    Mulberry32,
}

/// Randomness policy for an FCoSE layout invocation.
///
/// This is separate from [`FcoseOptions`](crate::algo::FcoseOptions) and
/// [`IndexedFcoseOptions`](super::IndexedFcoseOptions) so callers that construct
/// those public option types with struct literals remain source-compatible as new random modes are
/// added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct FcoseRandomPolicy {
    source: FcoseRandomSource,
    seed: u64,
    seed_offset: Option<usize>,
    reset_seed_each_run: bool,
}

impl FcoseRandomPolicy {
    /// Use a deterministic seed for every layout invocation.
    pub const fn seeded(source: FcoseRandomSource, seed: u64) -> Self {
        Self {
            source,
            seed,
            seed_offset: None,
            reset_seed_each_run: false,
        }
    }

    /// Override the number of random values consumed before the first FCoSE draw.
    pub const fn with_seed_offset(mut self, seed_offset: usize) -> Self {
        self.seed_offset = Some(seed_offset);
        self
    }

    /// Restart a deterministic random stream before each FCoSE rerun.
    ///
    pub const fn with_reset_seed_each_run(mut self, reset: bool) -> Self {
        self.reset_seed_each_run = reset;
        self
    }

    /// Return the configured PRNG implementation.
    pub const fn source(self) -> FcoseRandomSource {
        self.source
    }

    /// Return the required deterministic seed.
    pub const fn seed(self) -> u64 {
        self.seed
    }

    /// Return the explicit pre-layout draw offset, if one was configured.
    pub const fn seed_offset(self) -> Option<usize> {
        self.seed_offset
    }

    /// Return whether deterministic streams restart before each rerun.
    pub const fn resets_seed_each_run(self) -> bool {
        self.reset_seed_each_run
    }

    pub(super) const fn xorshift(seed: u64) -> Self {
        Self::seeded(FcoseRandomSource::XorShift64Star, seed)
    }

    pub(super) fn effective_seed_offset(
        self,
        options_seed_offset: Option<usize>,
        randomize: bool,
    ) -> usize {
        self.seed_offset
            .or(options_seed_offset)
            .unwrap_or(usize::from(randomize))
    }
}

#[derive(Debug, Clone)]
pub(super) enum FcoseRandom {
    XorShift64Star(XorShift64Star),
    Mulberry32(Mulberry32),
}

impl FcoseRandom {
    pub(super) fn next_f64_signed(&mut self) -> f64 {
        (self.next_f64_unit() * 2.0) - 1.0
    }

    pub(super) fn next_f64_unit(&mut self) -> f64 {
        match self {
            Self::XorShift64Star(rng) => rng.next_f64_unit(),
            Self::Mulberry32(rng) => rng.next_f64_unit(),
        }
    }

    pub(super) fn next_usize(&mut self, upper: usize) -> usize {
        if upper <= 1 {
            return 0;
        }
        let idx = (self.next_f64_unit() * (upper as f64)).floor() as usize;
        idx.min(upper - 1)
    }
}

pub(super) fn new_fcose_random(policy: FcoseRandomPolicy) -> FcoseRandom {
    match policy.source {
        FcoseRandomSource::XorShift64Star => {
            FcoseRandom::XorShift64Star(XorShift64Star::new(policy.seed))
        }
        FcoseRandomSource::Mulberry32 => {
            FcoseRandom::Mulberry32(Mulberry32::new(policy.seed as u32))
        }
    }
}

pub(super) fn advance_random(rng: &mut FcoseRandom, count: usize) {
    for _ in 0..count {
        let _ = rng.next_f64_unit();
    }
}

pub(super) fn advance_random_with_work_control<W: WorkControl + ?Sized>(
    rng: &mut FcoseRandom,
    count: usize,
    work_control: &mut W,
) -> std::result::Result<(), WorkFailure> {
    if count > 0 {
        work_control.charge(count)?;
    }
    advance_random_with_checkpoints(rng, count, work_control)
}

pub(super) fn reset_fcose_random_for_run<W: WorkControl + ?Sized>(
    rng: &mut FcoseRandom,
    policy: FcoseRandomPolicy,
    run_idx: usize,
    seed_offset: usize,
    work_control: &mut W,
) -> std::result::Result<bool, WorkFailure> {
    if run_idx == 0 || !policy.reset_seed_each_run {
        return Ok(false);
    }
    // Admission precedes both resetting the stream and consuming the configured offset, so a
    // rejected rerun cannot partially mutate caller-observable deterministic state.
    if seed_offset > 0 {
        work_control.charge(seed_offset)?;
    }
    *rng = new_fcose_random(policy);
    advance_random_with_checkpoints(rng, seed_offset, work_control)?;
    Ok(true)
}

fn advance_random_with_checkpoints<W: WorkControl + ?Sized>(
    rng: &mut FcoseRandom,
    mut count: usize,
    work_control: &mut W,
) -> std::result::Result<(), WorkFailure> {
    const CHUNK_SIZE: usize = 4_096;
    while count >= CHUNK_SIZE {
        advance_random(rng, CHUNK_SIZE);
        work_control.check(0)?;
        count -= CHUNK_SIZE;
    }
    advance_random(rng, count);
    Ok(())
}

#[derive(Debug, Clone)]
pub(super) struct XorShift64Star {
    state: u64,
}

impl XorShift64Star {
    pub(super) fn new(seed: u64) -> Self {
        Self { state: seed.max(1) }
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545F4914F6CDD1D_u64)
    }

    pub(super) fn next_f64_unit(&mut self) -> f64 {
        // Map to [0, 1) with 53 bits of precision.
        let u = self.next_u64() >> 11;
        (u as f64) / ((1u64 << 53) as f64)
    }
}

#[derive(Debug, Clone)]
pub(super) struct Mulberry32 {
    state: u32,
}

impl Mulberry32 {
    pub(super) fn new(seed: u32) -> Self {
        Self { state: seed }
    }

    pub(super) fn next_f64_unit(&mut self) -> f64 {
        self.state = self.state.wrapping_add(0x6d2b_79f5);
        let mut value = self.state;
        value = (value ^ (value >> 15)).wrapping_mul(value | 1);
        value ^= value.wrapping_add((value ^ (value >> 7)).wrapping_mul(value | 61));
        let output = value ^ (value >> 14);
        f64::from(output) / 4_294_967_296.0
    }
}
