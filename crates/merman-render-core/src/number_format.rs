const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;
pub(crate) const SVG_INTEGER_SNAP_EPS: f64 = 1e-6;
const OUTLINE_PRECISION: f64 = 100_000_000.0;

/// Conservative bounds outset for a coordinate snapped to the native outline grid.
pub const OUTLINE_OUTSET: f64 = 1.0 / OUTLINE_PRECISION;

/// Keeps outline detail while discarding host-specific noise from geometric operations.
pub fn stabilize_outline_coordinate(value: f64) -> f64 {
    // Above this magnitude the decimal grid is finer than the floating-point spacing.
    if value.abs() >= (1u64 << 52) as f64 / OUTLINE_PRECISION {
        return value;
    }
    let snapped = (value * OUTLINE_PRECISION).round() / OUTLINE_PRECISION;
    if snapped == 0.0 { 0.0 } else { snapped }
}

/// Removes non-semantic floating-point noise before a number enters SVG or CSS.
///
/// Theme sizes originate as `f32`, while layout and rendering use `f64`. Values close to an
/// integer must therefore converge before measurement, serialization, and receipts consume them.
#[inline]
pub fn canonicalize_number(mut value: f64) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    if value.abs() < 1e-9 {
        value = 0.0;
    }
    let nearest = value.round();
    if (value - nearest).abs() < SVG_INTEGER_SNAP_EPS {
        value = nearest;
    }
    if value == -0.0 { 0.0 } else { value }
}

#[derive(Debug, Clone, Copy)]
pub struct CanonicalNumber(f64);

#[cfg(any(feature = "scene-svg-writer", feature = "lean-draw-list"))]
impl CanonicalNumber {
    #[cfg(feature = "scene-svg-writer")]
    pub(crate) fn is_negative(self) -> bool {
        self.0 < 0.0
    }

    pub(crate) fn value(self) -> f64 {
        self.0
    }
}

impl CanonicalNumber {
    #[inline]
    pub(crate) fn write_decimal(self, out: &mut impl std::fmt::Write) -> std::fmt::Result {
        let value = self.0;
        if !value.is_finite() {
            return out.write_str(ryu_js::Buffer::new().format(value));
        }
        if value.fract() == 0.0 && value.abs() <= MAX_SAFE_INTEGER_F64 {
            return write_i64_decimal(out, value as i64);
        }
        write!(out, "{value}")
    }
}

#[inline]
pub fn canonical_number(value: f64) -> CanonicalNumber {
    CanonicalNumber(canonicalize_number(value))
}

pub fn canonical_number_with_nonfinite(value: f64) -> CanonicalNumber {
    CanonicalNumber(if value.is_finite() {
        canonicalize_number(value)
    } else {
        value
    })
}

impl std::fmt::Display for CanonicalNumber {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.write_decimal(formatter)
    }
}

fn write_i64_decimal(formatter: &mut impl std::fmt::Write, value: i64) -> std::fmt::Result {
    if value == 0 {
        return formatter.write_str("0");
    }
    let mut buf = [0u8; 20];
    let mut pos = buf.len();
    let negative = value < 0;
    let mut abs = value.unsigned_abs();
    while abs > 0 {
        pos -= 1;
        buf[pos] = b'0' + (abs % 10) as u8;
        abs /= 10;
    }
    if negative {
        pos -= 1;
        buf[pos] = b'-';
    }
    let text = std::str::from_utf8(&buf[pos..]).expect("decimal digits are valid UTF-8");
    formatter.write_str(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_number_removes_promoted_f32_integer_noise() {
        let below_sixteen = f64::from(f32::from_bits(0x417f_ffff));

        assert_eq!(canonicalize_number(below_sixteen), 16.0);
        assert_eq!(canonical_number(below_sixteen).to_string(), "16");
        assert_eq!(canonical_number(15.75).to_string(), "15.75");
    }
}
