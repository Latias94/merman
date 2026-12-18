#[derive(Clone, Copy, Debug, Default)]
pub struct RoughRandomness;

pub fn operation_randomness(
    _operation: &merman_model::runtime::OperationContext,
    _configured_seed: f64,
    _owner_domain: &str,
) -> RoughRandomness {
    RoughRandomness
}

pub fn element_randomness(
    _randomness: &RoughRandomness,
    _domain: &str,
    _identity: impl AsRef<[u8]>,
) -> RoughRandomness {
    RoughRandomness
}
