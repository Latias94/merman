const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;
const MAX_EXACT_SIXTEENTH_F64: f64 = 34_359_738_368.0; // 2^35, where ULP <= 2^-17 < 1e-5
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
        let abs = value.abs();
        if value.fract() == 0.0 && abs <= MAX_SAFE_INTEGER_F64 {
            return write_i64_decimal(out, value as i64);
        }
        if abs < MAX_EXACT_SIXTEENTH_F64 {
            let scaled = value * 16.0;
            if scaled.fract() == 0.0 {
                return write_sixteenth_decimal(out, scaled as i64);
            }
        }
        if (1e-6..1e21).contains(&abs) {
            let mut buf = ryu_js::Buffer::new();
            let text = buf.format_finite(value);
            if !text.as_bytes().contains(&b'e') {
                return out.write_str(text);
            }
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

fn write_sixteenth_decimal(formatter: &mut impl std::fmt::Write, scaled: i64) -> std::fmt::Result {
    const FRACS: [&[u8]; 16] = [
        b"", b"0625", b"125", b"1875", b"25", b"3125", b"375", b"4375", b"5", b"5625", b"625",
        b"6875", b"75", b"8125", b"875", b"9375",
    ];
    let mut buf = [0u8; 24];
    let negative = scaled < 0;
    let abs = scaled.unsigned_abs();
    let frac = FRACS[(abs & 15) as usize];
    let mut int_part = abs >> 4;
    let mut pos = buf.len() - frac.len();
    buf[pos..].copy_from_slice(frac);
    pos -= 1;
    buf[pos] = b'.';
    if int_part == 0 {
        pos -= 1;
        buf[pos] = b'0';
    } else {
        while int_part > 0 {
            pos -= 1;
            buf[pos] = b'0' + (int_part % 10) as u8;
            int_part /= 10;
        }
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

    #[test]
    fn write_decimal_matches_std_display_for_edge_and_sampled_floats() {
        let mut samples = vec![
            0.0,
            0.0625,
            -0.0625,
            0.125,
            -0.5,
            0.75,
            15.9375,
            -123456.875,
            0.1,
            0.2,
            0.1 + 0.2,
            1.0 / 3.0,
            -1.0 / 7.0,
            std::f64::consts::PI,
            std::f64::consts::E,
            1e-9,
            1e-7,
            f64::from_bits(1e-6_f64.to_bits() - 1),
            1e-6,
            f64::from_bits(1e-6_f64.to_bits() + 1),
            1e-5,
            1e15,
            1e20,
            f64::from_bits(1e21_f64.to_bits() - 1),
            1e21,
            1e23,
            MAX_EXACT_SIXTEENTH_F64 - 0.0625,
            MAX_EXACT_SIXTEENTH_F64,
            MAX_EXACT_SIXTEENTH_F64 + 0.0625,
            MAX_SAFE_INTEGER_F64,
            MAX_SAFE_INTEGER_F64 + 1.0,
            f64::MIN_POSITIVE,
            f64::MAX,
        ];
        // Include +/-1..4 ULP neighbors around key boundaries.
        let boundaries = [1e-6_f64, 1e21_f64, 0.5, 1.0, 100.0, 12345.6789];
        for b in boundaries {
            let bits = b.to_bits();
            for delta in 1..=4u64 {
                samples.push(f64::from_bits(bits + delta));
                samples.push(f64::from_bits(bits - delta));
                samples.push(-f64::from_bits(bits + delta));
            }
        }
        // Deterministic pseudo-random f64 values across SVG and general exponent ranges.
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        for _ in 0..50_000 {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let exp_bucket = (state >> 56) as i32 % 40 - 12; // 2^-12 .. 2^27
            let sign = if state & 1 == 0 { 0u64 } else { 1u64 << 63 };
            let exp = ((1023 + exp_bucket) as u64) << 52;
            let mantissa = (state >> 12) & ((1u64 << 52) - 1);
            samples.push(f64::from_bits(sign | exp | mantissa));
        }
        for value in samples {
            if !value.is_finite() || value == -0.0 {
                continue;
            }
            let expected = format!("{value}");
            let actual = CanonicalNumber(value).to_string();
            assert_eq!(
                actual,
                expected,
                "mismatch for value={value:?} ({:#018x})",
                value.to_bits()
            );
        }
    }
}
