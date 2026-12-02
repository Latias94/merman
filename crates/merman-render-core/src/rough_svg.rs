use crate::number_format::canonical_number as number;
use std::fmt::Write as _;

mod canonical_edge;
pub use canonical_edge::constrained_rough_edge_path;
#[doc(hidden)]
pub use canonical_edge::{
    constrained_rough_edge_in_corridor, constrained_rough_edge_path_in_corridor,
    constrained_rough_edge_with_geometry, constrained_rough_edge_with_short_shaft_split,
};
pub mod controlled;
#[cfg(feature = "svg-edge-parity")]
#[doc(hidden)]
pub mod paths;
#[doc(hidden)]
pub use roughr::core::RoughRandomness;

const CENTERLINE_ATTR_PREFIX: &str = r#" data-merman-centerline=""#;

/// Exact shaft supplied to the sketch painter, in the same coordinates as the SVG path.
/// The layout contacts remain in the separate Mermaid `data-points` attribute.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct RoughCenterlineAttribute<'a>(pub Option<&'a str>);

impl RoughCenterlineAttribute<'_> {
    pub fn serialized_len(self) -> usize {
        self.0.map_or(0, |path| {
            crate::xml::escaped_attr_len(path).saturating_add(CENTERLINE_ATTR_PREFIX.len() + 1)
        })
    }
}

impl std::fmt::Display for RoughCenterlineAttribute<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(path) = self.0 {
            formatter.write_str(CENTERLINE_ATTR_PREFIX)?;
            write!(formatter, "{}\"", crate::xml::escape_attr_display(path))?;
        }
        Ok(())
    }
}

/// Selects the RoughJS numeric seed and the operation's dedicated fallback random stream.
pub fn operation_randomness(
    operation: &merman_model::runtime::OperationContext,
    configured_seed: f64,
    owner_domain: &str,
) -> RoughRandomness {
    use roughr::core::{RoughJsSeed, RoughMathRandom};

    let resolved_seed = if configured_seed == 0.0 {
        operation.derive_nonzero_u64("render.root", 0).get() as f64
    } else {
        configured_seed
    };
    RoughRandomness::new(
        RoughJsSeed::new(resolved_seed),
        RoughMathRandom::new(operation.derive_u64(owner_domain, 0)),
    )
}

/// Derive a numeric RoughJS stream from a stable shape or edge occurrence.
/// A geometry query and its eventual emission use the same domain and identity.
#[doc(hidden)]
pub fn element_randomness(
    randomness: &RoughRandomness,
    domain: &str,
    identity: impl AsRef<[u8]>,
) -> RoughRandomness {
    use roughr::core::RoughJsSeed;

    let identity = identity.as_ref();
    let bytes = (domain.len() as u64)
        .to_le_bytes()
        .into_iter()
        .chain(domain.bytes())
        .chain(identity.iter().copied());
    let hash = bytes.fold(randomness.seed().number().to_bits(), |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    // Mix the identifier suffix into the high bits before truncating. The bounded
    // integer and its successor both stay nonzero in RoughJS's signed generator.
    let hash = (hash ^ (hash >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let hash = (hash ^ (hash >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    let hash = hash ^ (hash >> 31);
    let seed = 1 + ((hash >> 33) as u32 % 2_147_483_646);
    RoughRandomness::new(
        RoughJsSeed::new(f64::from(seed)),
        randomness.math_random().clone(),
    )
}
mod geometry;

pub use geometry::{
    RoughRectSpec, append_minor_circular_arc, closed_path_d_from_points, mermaid_arc_points,
    roughjs_circle_operations, roughjs_circle_path_d, roughjs_paths_for_rect,
    roughjs_rect_operations,
};

pub fn parse_hex_color_to_srgba(s: &str) -> Option<roughr::Srgba> {
    let paint = s.trim();
    let rgba = if paint.eq_ignore_ascii_case("none") {
        return Some(roughr::Srgba::new(0.0, 0.0, 0.0, 0.0));
    } else {
        merman_model::css_color::parse(paint)?.rgba
    };
    Some(roughr::Srgba::new(
        (rgba.red / 255.0) as f32,
        (rgba.green / 255.0) as f32,
        (rgba.blue / 255.0) as f32,
        rgba.alpha as f32,
    ))
}

pub fn ops_to_svg_path_d(opset: &roughr::core::OpSet<f64>) -> String {
    let mut out = String::new();
    for op in &opset.ops {
        match op.op {
            roughr::core::OpType::Move => {
                let _ = write!(&mut out, "M{} {} ", number(op.data[0]), number(op.data[1]));
            }
            roughr::core::OpType::BCurveTo => {
                let _ = write!(
                    &mut out,
                    "C{} {}, {} {}, {} {} ",
                    number(op.data[0]),
                    number(op.data[1]),
                    number(op.data[2]),
                    number(op.data[3]),
                    number(op.data[4]),
                    number(op.data[5]),
                );
            }
            roughr::core::OpType::LineTo => {
                let _ = write!(&mut out, "L{} {} ", number(op.data[0]), number(op.data[1]));
            }
        }
    }
    // Each operation appends one trailing ASCII space.
    out.pop();
    out
}

/// Serialize native rough operations to hundredths of a pixel.
#[cfg(feature = "svg-edge-parity")]
pub fn ops_to_compact_svg_path_d(opset: &roughr::core::OpSet<f64>) -> String {
    use crate::svg_edge_parity::path_numbers::fmt_path_into;
    use roughr::core::OpType;

    let mut out = String::new();
    for op in &opset.ops {
        let command = match op.op {
            OpType::Move => 'M',
            OpType::BCurveTo => 'C',
            OpType::LineTo => 'L',
        };
        out.push(command);
        for (index, &coordinate) in op.data.iter().enumerate() {
            let (coordinate, fixed) = compact_coordinate(coordinate);
            if index != 0 && !(coordinate.is_finite() && coordinate < 0.0) {
                out.push(' ');
            }
            if fixed {
                fmt_path_into(&mut out, coordinate);
            } else {
                let _ = write!(out, "{}", number(coordinate));
            }
        }
    }
    out
}

#[cfg(feature = "svg-edge-parity")]
fn compact_coordinate(value: f64) -> (f64, bool) {
    let value = crate::number_format::stabilize_outline_coordinate(value);
    let fixed = value.abs() < i64::MAX as f64 / 1000.0;
    if fixed {
        ((value * 100.0).round() / 100.0, true)
    } else {
        (crate::number_format::canonicalize_number(value), false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roughr::core::{Op, OpSet, OpSetType, OpType};

    #[test]
    fn equal_shapes_use_stable_distinct_element_streams() {
        use roughr::core::{OptionsBuilder, RoughJsSeed, RoughMathRandom};

        let base = RoughRandomness::new(RoughJsSeed::new(73.0), RoughMathRandom::new(7));
        let sketch = |domain: &str, id: &str| {
            let random = element_randomness(&base, domain, id);
            assert!(!random.seed().may_use_math_random());
            let mut options = OptionsBuilder::default()
                .randomness(random)
                .roughness(1.0)
                .build()
                .unwrap();
            let outline = roughr::renderer::rectangle::<f64>(0.0, 0.0, 80.0, 40.0, &mut options);
            ops_to_svg_path_d(&outline)
        };
        let paths = ["u1", "u2", "s1", "s2"].map(|id| sketch("c4.node", id));
        for (i, path) in paths.iter().enumerate() {
            assert!(!paths[..i].contains(path));
        }
        assert_eq!(paths[0], sketch("c4.node", "u1"));
        assert_ne!(paths[0], sketch("c4.boundary", "u1"));
    }

    #[test]
    fn rough_path_coordinates_share_canonical_svg_number_format() {
        let operations = OpSet {
            op_set_type: OpSetType::Path,
            ops: vec![
                Op {
                    op: OpType::Move,
                    data: vec![-0.0, 2.0 + 1e-8],
                },
                Op {
                    op: OpType::BCurveTo,
                    data: vec![1e-10, 2.5, -3.0, 4.0 - 1e-8, 5.123456, 6.0],
                },
                Op {
                    op: OpType::LineTo,
                    data: vec![7.0 + 1e-8, 8.0],
                },
            ],
            size: None,
            path: None,
        };
        assert_eq!(
            ops_to_svg_path_d(&operations),
            "M0 2 C0 2.5, -3 4, 5.123456 6 L7 8"
        );
        #[cfg(feature = "svg-edge-parity")]
        {
            let compact = ops_to_compact_svg_path_d(&operations);
            assert_eq!(compact, "M0 2C0 2.5-3 4 5.12 6L7 8");
            assert_eq!(
                kurbo::BezPath::from_svg(&compact).unwrap(),
                kurbo::BezPath::from_svg("M0 2C0 2.5 -3 4 5.12 6L7 8").unwrap()
            );
        }
    }
}
