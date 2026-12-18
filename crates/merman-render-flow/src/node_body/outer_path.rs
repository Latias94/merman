//! Single-contour Flowchart bodies using the Mermaid outer-path group.

use crate::node_body::closed_path_d_from_points;
#[cfg(feature = "rough-svg")]
use crate::node_body::prepare_node_path;
#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::mermaid_arc_points;
#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::paths::RoughGeometryTarget;
use merman_render_core::{number_format::canonical_number as fmt, svg_output::SvgOutput};

#[cfg(feature = "rough-svg")]
use super::NodeBodyGeometry;
use super::{NodeBodySvg, escape_attr, write_raw_filled_stroked_path};

/// Translation spelling used by the SVG group for a single contour.
#[derive(Clone, Copy)]
pub enum OuterPathTranslation {
    None,
    X(f64),
    Y(f64),
    Xy(f64, f64),
}

// Join the group prefix and tail in one write. The hand-drawn fallback retains its comma spacing.
macro_rules! write_outer_path_group {
    ($out:expr, $translation:expr, $xy_separator:literal, $tail:literal $(, $arg:expr)* $(,)?) => {
        match $translation {
            OuterPathTranslation::None => write!(
                $out,
                concat!(r#"<g class="basic label-container outer-path""#, $tail)
                $(, $arg)*
            ),
            OuterPathTranslation::X(x) => write!(
                $out,
                concat!(r#"<g class="basic label-container outer-path" transform="translate({},0)""#, $tail),
                fmt(x) $(, $arg)*
            ),
            OuterPathTranslation::Y(y) => write!(
                $out,
                concat!(r#"<g class="basic label-container outer-path" transform="translate(0,{})""#, $tail),
                fmt(y) $(, $arg)*
            ),
            OuterPathTranslation::Xy(x, y) => write!(
                $out,
                concat!(r#"<g class="basic label-container outer-path" transform="translate({}"#, $xy_separator, r#"{})""#, $tail),
                fmt(x), fmt(y) $(, $arg)*
            ),
        }
    };
}

impl OuterPathTranslation {
    pub(super) fn write_hand_drawn(
        self,
        out: &mut impl SvgOutput,
        body: &mut NodeBodySvg<'_>,
        path: &str,
    ) {
        if let Some((fill_d, stroke_d)) = body.hand_drawn_path_pair(path) {
            let _ = write_outer_path_group!(
                out,
                self,
                ",",
                r#" style="{}">"#,
                escape_attr(body.hand_drawn_group_style()),
            );
            body.write_hand_drawn_path_pair(out, path, &fill_d, &stroke_d, 4.0);
            out.push_str("</g>");
        } else {
            let _ = write_outer_path_group!(out, self, ", ", ">");
            write_raw_filled_stroked_path(out, path, body);
            out.push_str("</g>");
        }
    }
}

/// A closed contour with the existing outer-path paint and fallback rules.
pub struct OuterPathBody {
    path: String,
    translation: OuterPathTranslation,
}

impl OuterPathBody {
    pub(crate) const BOW_TIE_POINT_COUNT: usize = 3 + 2 * 20;

    pub fn from_points(points: &[(f64, f64)], translation: OuterPathTranslation) -> Self {
        Self {
            path: closed_path_d_from_points(points),
            translation,
        }
    }

    pub fn bow_tie(label_width: f64, label_height: f64, padding: f64, neo: bool) -> Self {
        let (points, offset) = Self::bow_tie_points(label_width, label_height, padding, neo);
        Self::from_points(&points, OuterPathTranslation::X(offset))
    }

    pub(crate) fn bow_tie_points(
        label_width: f64,
        label_height: f64,
        padding: f64,
        neo: bool,
    ) -> (Vec<(f64, f64)>, f64) {
        let padding_x = if neo { 16.0 } else { padding };
        let padding_y = if neo { 12.0 } else { padding };
        let w = label_width + 2.0 * padding_x;
        let h = label_height + padding_y;
        let ry = h / 2.0;
        let rx = ry / (2.5 + h / 50.0);

        let mut points: Vec<(f64, f64)> = Vec::new();
        points.push((w / 2.0, -h / 2.0));
        points.push((-w / 2.0, -h / 2.0));
        #[cfg(not(feature = "rough-svg"))]
        let arc = |x: f64, direction: f64| {
            (0..20).map(move |index| {
                let angle = std::f64::consts::PI * (index as f64 / 19.0 - 0.5);
                (x - rx * angle.cos(), direction * ry * angle.sin())
            })
        };
        #[cfg(not(feature = "rough-svg"))]
        points.extend(arc(-w / 2.0, 1.0));
        #[cfg(feature = "rough-svg")]
        points.extend(mermaid_arc_points(
            -w / 2.0,
            -h / 2.0,
            -w / 2.0,
            h / 2.0,
            rx,
            ry,
            false,
        ));
        points.push((w / 2.0, h / 2.0));
        #[cfg(not(feature = "rough-svg"))]
        points.extend(arc(w / 2.0, -1.0));
        #[cfg(feature = "rough-svg")]
        points.extend(mermaid_arc_points(
            w / 2.0,
            h / 2.0,
            w / 2.0,
            -h / 2.0,
            rx,
            ry,
            true,
        ));
        (points, rx / 2.0)
    }

    pub fn notched_pentagon(label_width: f64, label_height: f64, padding: f64, neo: bool) -> Self {
        let points = Self::notched_pentagon_points(label_width, label_height, padding, neo);
        Self::from_points(&points, OuterPathTranslation::None)
    }

    pub(crate) fn notched_pentagon_points(
        label_width: f64,
        label_height: f64,
        padding: f64,
        neo: bool,
    ) -> [(f64, f64); 6] {
        let padding_x = if neo { 16.0 } else { padding };
        let padding_y = if neo { 12.0 } else { padding };
        let w = label_width + 2.0 * padding_x;
        let h = label_height + 2.0 * padding_y;
        [
            ((-w / 2.0) * 0.8, -h / 2.0),
            ((w / 2.0) * 0.8, -h / 2.0),
            (w / 2.0, (-h / 2.0) * 0.6),
            (w / 2.0, h / 2.0),
            (-w / 2.0, h / 2.0),
            (-w / 2.0, (-h / 2.0) * 0.6),
        ]
    }

    pub fn write(self, out: &mut impl SvgOutput, mut body: NodeBodySvg<'_>) {
        if body.geometry.hand_drawn {
            self.translation
                .write_hand_drawn(out, &mut body, &self.path);
            return;
        }

        let (fill_d, stroke_d) = body
            .solid_path_pair(&self.path)
            .unwrap_or_else(|| ("M0,0".to_string(), "M0,0".to_string()));
        let styles = body.path_layer_styles();
        let _ = write_outer_path_group!(out, self.translation, ",", "{}>", styles.group_attr());
        body.write_solid_path_layers(out, (&fill_d, &stroke_d), &styles, false);
        out.push_str("</g>");
    }

    #[cfg(feature = "rough-svg")]
    pub fn advance_rough_geometry(self, geometry: NodeBodyGeometry<'_>) {
        let _ = prepare_node_path(&geometry, &self.path, RoughGeometryTarget::Query);
    }
}
