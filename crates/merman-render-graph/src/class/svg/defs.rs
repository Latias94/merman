use super::*;
use merman_render_core::svg_bounds::SvgPathBounds;
use merman_theme_contract::v2::Color;

const CLASS_DIAMOND_MARKER_PATH: &str = "M 18,7 L9,13 L1,7 L9,1 Z";
const CLASS_EXTENSION_START_MARKER_PATH: &str = "M 1,7 L18,13 V 1 Z";
const CLASS_EXTENSION_END_MARKER_PATH: &str = "M 1,1 V 13 L18,7 Z";
const CLASS_DEPENDENCY_START_MARKER_PATH: &str = "M 5,7 L9,13 L1,7 L9,1 Z";
const CLASS_DEPENDENCY_END_MARKER_PATH: &str = "M 18,7 L9,13 L14,7 L9,1 Z";
pub(super) const CLASS_RELATION_CASING_OUTSET: f64 = 1.0;
pub(super) type ClassRelationPaint<'a> = (&'a str, Option<Color>);

const RELATIONS: [(&str, [&str; 2]); 5] = [
    ("aggregation", ["aggregationStart", "aggregationEnd"]),
    ("extension", ["extensionStart", "extensionEnd"]),
    ("composition", ["compositionStart", "compositionEnd"]),
    ("dependency", ["dependencyStart", "dependencyEnd"]),
    ("lollipop", ["lollipopStart", "lollipopEnd"]),
];

#[derive(Clone, Copy, Debug)]
enum MarkerGlyph {
    Path(&'static str, [f64; 2]),
    Polygon(&'static str),
    Circle,
}

impl MarkerGlyph {
    fn bounds(self) -> SvgPathBounds {
        let [left, right] = match self {
            Self::Path(_, span) => span,
            Self::Polygon(_) => [10.0, 18.0],
            Self::Circle => [1.0, 13.0],
        };
        SvgPathBounds {
            min_x: left,
            min_y: 1.0,
            max_x: right,
            max_y: 13.0,
        }
    }
}

/// The same local marker geometry supplies both the SVG definition and the layout footprint.
#[derive(Clone, Copy, Debug)]
pub(super) struct ClassMarkerPaintSpec {
    ty: usize,
    start: bool,
    margin: bool,
    ref_x: f64,
    glyph: MarkerGlyph,
    stroke_width: u8,
    compact_diamond: bool,
}

impl ClassMarkerPaintSpec {
    pub(super) fn with_native_footprint(mut self) -> Self {
        self.compact_diamond = !self.margin && matches!(self.ty, 0 | 2);
        self
    }

    pub(super) fn reference_point(self) -> (f64, f64) {
        (self.ref_x, 7.0)
    }

    pub(super) fn local_paint_bounds(self) -> SvgPathBounds {
        let mut bounds = self.glyph.bounds();
        if self.compact_diamond {
            // The diamond sides have runs of 8 and 9 and a rise of 6. Project their
            // offset intersections along and across the shaft to bound the stroke miters.
            let half_stroke = f64::from(self.stroke_width) * 0.5;
            let left = 8.0_f64.hypot(6.0);
            let right = 9.0_f64.hypot(6.0);
            let cross_outset = half_stroke * (left + right) / 17.0;
            bounds.min_x -= half_stroke * left / 6.0;
            bounds.max_x += half_stroke * right / 6.0;
            bounds.min_y -= cross_outset;
            bounds.max_y += cross_outset;
            return bounds;
        }
        let stroke_outset = f64::from(self.stroke_width) * if self.ty == 4 { 0.5 } else { 4.0 };
        bounds.min_x -= stroke_outset;
        bounds.min_y -= stroke_outset;
        bounds.max_x += stroke_outset;
        bounds.max_y += stroke_outset;
        bounds
    }

    pub(super) fn conservative_radius(self) -> f64 {
        let bounds = self.local_paint_bounds();
        let (ref_x, ref_y) = self.reference_point();
        let dx = (bounds.min_x - ref_x)
            .abs()
            .max((bounds.max_x - ref_x).abs());
        let dy = (bounds.min_y - ref_y)
            .abs()
            .max((bounds.max_y - ref_y).abs());
        dx.hypot(dy)
    }

    #[cfg(any(feature = "rough-svg", feature = "layout-shoal", test))]
    fn transverse_paint_width(self) -> f64 {
        let stroke = f64::from(self.stroke_width);
        let half_stroke = stroke * 0.5;
        let join = match self.ty {
            1 => {
                let run = 17.0_f64;
                half_stroke * (run.hypot(6.0) + 6.0) / run
            }
            // Dependency tips can reach the SVG miter limit. The lollipop has no joins.
            3 => 4.0 * stroke,
            _ => half_stroke,
        };
        let casing = half_stroke + CLASS_RELATION_CASING_OUTSET;
        let shape = self.glyph.bounds();
        (shape.max_y - shape.min_y) + 2.0 * join.max(casing)
    }

    pub(super) fn key(self) -> u32 {
        marker_bit(self.ty, usize::from(!self.start), self.margin)
    }

    fn viewport_size(self) -> [u16; 2] {
        if self.ty == 4 || (self.start && self.ty != 1) {
            [190, 240]
        } else {
            [20, 28]
        }
    }

    #[cfg(feature = "native-compact")]
    pub(super) fn compact(
        self,
        paint: ClassRelationPaint<'_>,
        lollipop_fill: &str,
        adapted: bool,
        work: &merman_render_core::resources::OperationWorkMeter,
    ) -> Result<super::compact::OwnedMarker> {
        use super::compact::{OwnedMarker, color, commands, fill, solid};
        use merman_render_core::paint_scene::{
            SceneBox, SceneLineJoin, ScenePaint, ScenePathCommand as Command, SceneStroke,
        };
        let (view_box, commands) = match self.glyph {
            MarkerGlyph::Path(data, _) => (None, commands(data, kurbo::Vec2::ZERO, work)?),
            MarkerGlyph::Polygon(points) => {
                let mut commands = Vec::new();
                for point in points.split_whitespace() {
                    let point = point
                        .split_once(',')
                        .and_then(|(x, y)| Some([x.parse().ok()?, y.parse().ok()?]))
                        .ok_or_else(|| merman_render_core::Error::InvalidModel {
                            message: "invalid Class marker polygon".to_owned(),
                        })?;
                    commands.push(if commands.is_empty() {
                        Command::MoveTo(point)
                    } else {
                        Command::LineTo(point)
                    });
                }
                commands.push(Command::Close);
                (
                    Some(SceneBox {
                        x: 0.0,
                        y: 0.0,
                        width: 20.0,
                        height: 14.0,
                    }),
                    commands,
                )
            }
            MarkerGlyph::Circle => (
                None,
                vec![
                    Command::MoveTo([13.0, 7.0]),
                    Command::ArcTo {
                        radii: [6.0; 2],
                        x_axis_rotation_deg: 0.0,
                        large_arc: false,
                        clockwise: true,
                        end: [1.0, 7.0],
                    },
                    Command::ArcTo {
                        radii: [6.0; 2],
                        x_axis_rotation_deg: 0.0,
                        large_arc: false,
                        clockwise: true,
                        end: [13.0, 7.0],
                    },
                    Command::Close,
                ],
            ),
        };
        let marker_ink = color(paint.0)?;
        let ink = ScenePaint {
            fill: match self.ty {
                2 | 3 => Some(marker_ink),
                4 if !adapted => fill(lollipop_fill)?,
                _ => None,
            },
            stroke: (self.stroke_width > 0)
                .then(|| SceneStroke::new(marker_ink, f64::from(self.stroke_width))),
        };
        let casing = paint.1.map(|color| ScenePaint {
            fill: None,
            stroke: Some(SceneStroke {
                line_join: SceneLineJoin::Round,
                ..SceneStroke::new(
                    solid(color),
                    f64::from(self.stroke_width) + 2.0 * CLASS_RELATION_CASING_OUTSET,
                )
            }),
        });
        let (x, y) = self.reference_point();
        Ok(OwnedMarker {
            view_box,
            reference: [x, y],
            size: self.viewport_size().map(f64::from),
            commands,
            paint: casing.unwrap_or(ink),
            ink_over_casing: casing.map(|_| ink),
        })
    }

    pub(super) fn write_definition(
        self,
        out: &mut impl SvgOutput,
        id: impl std::fmt::Display,
        class: &str,
        wrap: bool,
        paint: Option<ClassRelationPaint<'_>>,
    ) -> Result<()> {
        if wrap {
            out.push_str("<defs>");
            out.checkpoint()?;
        }
        let [width, height] = self.viewport_size();
        let (ref_x, ref_y) = self.reference_point();
        let kind = RELATIONS[self.ty].0;
        let class = escape_attr_display(class);
        let _ = write!(
            out,
            r#"<marker id="{id}" class="marker {kind} {class}" refX="{ref_x}" refY="{ref_y}" markerWidth="{width}" markerHeight="{height}" orient="auto" markerUnits="userSpaceOnUse""#
        );
        if matches!(self.glyph, MarkerGlyph::Polygon(_)) {
            out.push_str(r#" viewBox="0 0 20 14""#);
        }
        let casing = paint.and_then(|(_, outline)| outline);
        if casing.is_some() {
            out.push_str(r#" overflow="visible""#);
        }
        out.push('>');
        if let Some(outline) = casing {
            self.write_glyph(out, Some(&outline.to_string()), true);
        }
        self.write_glyph(out, paint.map(|(ink, _)| ink), false);
        out.push_str(if wrap {
            "</marker></defs>"
        } else {
            "</marker>"
        });
        out.checkpoint()
    }

    fn write_glyph(self, out: &mut impl SvgOutput, ink: Option<&str>, casing: bool) {
        match self.glyph {
            MarkerGlyph::Path(d, _) => {
                let _ = write!(out, r#"<path d="{d}""#);
                if self.margin && !casing {
                    if self.ty == 2 && self.start {
                        out.push_str(r#" viewBox="0 0 15 15""#);
                    }
                    let _ = write!(out, r#" style="stroke-width: {};""#, self.stroke_width);
                }
            }
            MarkerGlyph::Polygon(points) => {
                let _ = write!(out, r#"<polygon points="{points}""#);
                if !casing {
                    out.push_str(r#" style="stroke-width: 2; stroke-dasharray: 0;""#);
                }
            }
            MarkerGlyph::Circle => {
                out.push_str(r#"<circle fill="transparent" cx="7" cy="7" r="6""#);
                if self.margin && !casing {
                    out.push_str(r#" stroke-width="2""#);
                }
            }
        }
        if let Some(ink) = ink {
            if !matches!(self.glyph, MarkerGlyph::Circle) {
                let fill = if !casing && matches!(self.ty, 2 | 3) {
                    ink
                } else {
                    "transparent"
                };
                let _ = write!(out, r#" fill="{}""#, escape_attr_display(fill));
            }
            let _ = write!(out, r#" stroke="{}""#, escape_attr_display(ink));
            if casing {
                let width = f64::from(self.stroke_width) + 2.0 * CLASS_RELATION_CASING_OUTSET;
                let _ = write!(out, r#" stroke-width="{width}" stroke-linejoin="round""#);
            }
        }
        out.push_str("/>");
    }
}

pub(super) fn class_marker_paint_spec(
    ty: i32,
    is_start: bool,
    margin: bool,
) -> Option<ClassMarkerPaintSpec> {
    use MarkerGlyph::{Circle, Path, Polygon};
    let diamond = Path(CLASS_DIAMOND_MARKER_PATH, [1.0, 18.0]);
    let (references, glyphs) = match (ty, margin) {
        (0 | 2, false) => ([18.0, 1.0], [diamond; 2]),
        (0, true) => ([15.0, 1.0], [diamond; 2]),
        (1, false) => (
            [18.0, 1.0],
            [
                Path(CLASS_EXTENSION_START_MARKER_PATH, [1.0, 18.0]),
                Path(CLASS_EXTENSION_END_MARKER_PATH, [1.0, 18.0]),
            ],
        ),
        (1, true) => (
            [18.0, 9.0],
            [Polygon("10,7 18,13 18,1"), Polygon("10,1 10,13 18,7")],
        ),
        (2, true) => ([15.0, 3.5], [diamond; 2]),
        (3, _) => (
            if margin { [4.0, 16.0] } else { [6.0, 13.0] },
            [
                Path(CLASS_DEPENDENCY_START_MARKER_PATH, [1.0, 9.0]),
                Path(CLASS_DEPENDENCY_END_MARKER_PATH, [9.0, 18.0]),
            ],
        ),
        (4, _) => ([13.0, 1.0], [Circle; 2]),
        _ => return None,
    };
    let end = usize::from(!is_start);
    let stroke_width = match (ty, margin) {
        (0 | 1 | 4, true) => 2,
        (2 | 3, true) => 0,
        _ => 1,
    };
    Some(ClassMarkerPaintSpec {
        ty: ty as usize,
        start: is_start,
        margin,
        ref_x: references[end],
        glyph: glyphs[end],
        stroke_width,
        compact_diamond: false,
    })
}

#[cfg(any(feature = "layout-shoal", test))]
pub fn class_canonical_marker(
    ty: i32,
    is_start: bool,
    neo: bool,
) -> merman_render_core::route_types::Marker {
    canonical_marker(ty, is_start, neo, false)
}

#[cfg(any(feature = "rough-svg", feature = "layout-shoal", test))]
pub fn class_native_canonical_marker(
    ty: i32,
    is_start: bool,
    neo: bool,
) -> merman_render_core::route_types::Marker {
    canonical_marker(ty, is_start, neo, true)
}

#[cfg(any(feature = "rough-svg", feature = "layout-shoal", test))]
fn canonical_marker(
    ty: i32,
    is_start: bool,
    neo: bool,
    native: bool,
) -> merman_render_core::route_types::Marker {
    let Some(spec) = class_marker_paint_spec(ty, is_start, neo) else {
        return Default::default();
    };
    let spec = if native {
        spec.with_native_footprint()
    } else {
        spec
    };
    let shape = spec.glyph.bounds();
    let mut paint = spec.local_paint_bounds();
    if spec.compact_diamond {
        let casing = f64::from(spec.stroke_width) * 0.5 + CLASS_RELATION_CASING_OUTSET;
        paint.min_x = paint.min_x.min(shape.min_x - casing);
        paint.max_x = paint.max_x.max(shape.max_x + casing);
        paint.min_y = paint.min_y.min(shape.min_y - casing);
        paint.max_y = paint.max_y.max(shape.max_y + casing);
    }
    let (ref_x, ref_y) = spec.reference_point();
    let (trim, depth) = if is_start {
        (ref_x - shape.min_x, paint.max_x - ref_x)
    } else {
        (shape.max_x - ref_x, ref_x - paint.min_x)
    };
    // Classic and Neo's margin variants retain their existing terminal and fan reservations.
    let width = if native && !neo && !spec.compact_diamond {
        spec.transverse_paint_width()
    } else {
        2.0 * (ref_y - paint.min_y).max(paint.max_y - ref_y)
    };
    merman_render_core::route_types::Marker { trim, depth, width }
}

pub(super) fn class_marker_name(ty: i32, is_start: bool) -> Option<&'static str> {
    // 0 = aggregation, 1 = extension, 2 = composition, 3 = dependency, 4 = lollipop.
    Some(RELATIONS.get(usize::try_from(ty).ok()?)?.1[usize::from(!is_start)])
}

#[cfg(test)]
const CLASS_RELATION_MARKER_ORDER: [&str; 20] = [
    "aggregationStart",
    "aggregationEnd",
    "aggregationStart-margin",
    "aggregationEnd-margin",
    "extensionStart",
    "extensionEnd",
    "extensionStart-margin",
    "extensionEnd-margin",
    "compositionStart",
    "compositionEnd",
    "compositionStart-margin",
    "compositionEnd-margin",
    "dependencyStart",
    "dependencyEnd",
    "dependencyStart-margin",
    "dependencyEnd-margin",
    "lollipopStart",
    "lollipopEnd",
    "lollipopStart-margin",
    "lollipopEnd-margin",
];

fn marker_bit(relation: usize, side: usize, margin: bool) -> u32 {
    1 << (relation * 4 + usize::from(margin) * 2 + side)
}

pub(super) fn mark_class_marker(used: &std::cell::Cell<u32>, name: &str, margin: bool) {
    if let Some((relation, side)) =
        RELATIONS
            .iter()
            .enumerate()
            .find_map(|(relation, (_, names))| {
                names
                    .iter()
                    .position(|candidate| *candidate == name)
                    .map(|side| (relation, side))
            })
    {
        used.set(used.get() | marker_bit(relation, side, margin));
    }
}

pub(super) fn class_markers<I: SvgDiagramIdValue>(
    out: &mut impl SvgOutput,
    diagram_id: I,
    diagram_marker_class: &str,
    used: Option<u32>,
) -> Result<()> {
    // Preserve Mermaid's per-definition wrappers and exact order.
    for (ty, (_, names)) in RELATIONS.into_iter().enumerate() {
        for margin in [false, true] {
            for (side, name) in names.into_iter().enumerate() {
                if used.is_some_and(|used| used & marker_bit(ty, side, margin) == 0) {
                    continue;
                }
                let start = side == 0;
                let spec =
                    class_marker_paint_spec(ty as i32, start, margin).expect("known Class marker");
                let suffix = if margin { "-margin" } else { "" };
                let wrap = used.is_some() || !(start && ty == 1 && margin);
                let class = escape_attr_display(diagram_marker_class);
                spec.write_definition(
                    out,
                    format_args!("{diagram_id}_{class}-{name}{suffix}"),
                    diagram_marker_class,
                    wrap,
                    None,
                )?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt;
    use std::ops::Range;

    #[test]
    fn classic_class_diamonds_keep_legacy_route_footprints() {
        for ty in [0, 2] {
            for start in [false, true] {
                let classic = class_canonical_marker(ty, start, false);
                assert_eq!(
                    (classic.trim, classic.depth, classic.width),
                    (17.0, 4.0, 20.0)
                );
            }
        }
        assert_eq!(class_canonical_marker(0, true, true).width, 28.0);
    }

    #[test]
    fn native_class_diamonds_reserve_their_stroke_and_round_casing() {
        for ty in [0, 2] {
            for start in [false, true] {
                let native = class_native_canonical_marker(ty, start, false);
                assert_eq!((native.trim, native.depth, native.width), (17.0, 1.5, 15.0));
                let stroke = class_marker_paint_spec(ty, start, false)
                    .unwrap()
                    .with_native_footprint()
                    .local_paint_bounds();
                assert!(stroke.min_x > -0.5 && stroke.max_x < 19.5);
                assert!(stroke.min_y > -0.5 && stroke.max_y < 14.5);

                let native_neo = class_native_canonical_marker(ty, start, true);
                let classic_neo = class_canonical_marker(ty, start, true);
                assert_eq!(native_neo.trim, classic_neo.trim);
                assert_eq!(native_neo.depth, classic_neo.depth);
                assert_eq!(native_neo.width, classic_neo.width);
            }
        }
    }

    #[test]
    fn relation_marker_paint_specs_match_the_emitted_coordinate_contract() {
        {
            let mut svg = String::new();
            class_markers(&mut svg, "diagram", "class", None).expect("render Class markers");

            let mut previous_marker = None;
            for name in CLASS_RELATION_MARKER_ORDER {
                let offset = svg.find(&format!(r#"id="diagram_class-{name}""#)).unwrap();
                assert!(previous_marker.is_none_or(|previous| previous < offset));
                previous_marker = Some(offset);
            }

            for (ty, is_start, margin) in (0..=4).flat_map(|ty| {
                [
                    (ty, true, false),
                    (ty, false, false),
                    (ty, true, true),
                    (ty, false, true),
                ]
            }) {
                let ordinary = class_marker_name(ty, is_start).expect("Class marker name");
                let marker_name = format!("{ordinary}{}", if margin { "-margin" } else { "" });
                let marker =
                    class_marker_paint_spec(ty, is_start, margin).expect("Class marker paint spec");
                let marker_id = format!(r#"id="diagram_class-{marker_name}""#);
                let marker_start = svg.find(&marker_id).expect("emitted Class marker");
                let marker_opening = &svg[marker_start..];
                let marker_opening = &marker_opening[..marker_opening
                    .find('>')
                    .expect("complete Class marker opening tag")];
                let (ref_x, ref_y) = marker.reference_point();

                assert!(marker_opening.contains(&format!(r#"refX="{ref_x}""#)));
                assert!(marker_opening.contains(&format!(r#"refY="{ref_y}""#)));
                assert!(
                    marker_opening.contains(r#"markerUnits="userSpaceOnUse""#),
                    "marker={marker_name} opening={marker_opening}"
                );
                assert!(
                    marker.local_paint_bounds().min_x.is_finite(),
                    "marker={marker_name} must have finite paint geometry"
                );
            }
        }
    }

    #[derive(Default)]
    struct RejectAfterFirstWrite {
        write_attempts: usize,
        rejected: bool,
        retained: String,
    }

    impl RejectAfterFirstWrite {
        fn record_write(&mut self, value: &str) -> fmt::Result {
            self.write_attempts += 1;
            if self.write_attempts == 1 {
                self.rejected = true;
                return Err(fmt::Error);
            }
            self.retained.push_str(value);
            Ok(())
        }
    }

    impl fmt::Write for RejectAfterFirstWrite {
        fn write_str(&mut self, value: &str) -> fmt::Result {
            self.record_write(value)
        }
    }

    impl SvgOutput for RejectAfterFirstWrite {
        fn push_str(&mut self, value: &str) {
            let _ = self.record_write(value);
        }

        fn push(&mut self, value: char) {
            let mut encoded = [0u8; 4];
            let _ = self.record_write(value.encode_utf8(&mut encoded));
        }

        fn len(&self) -> usize {
            self.retained.len()
        }

        fn as_str(&self) -> &str {
            self.retained.as_str()
        }

        fn replace_range(
            &mut self,
            range: Range<usize>,
            replacement: &str,
        ) -> merman_render_core::Result<()> {
            self.retained.replace_range(range, replacement);
            Ok(())
        }

        fn checkpoint(&mut self) -> merman_render_core::Result<()> {
            if self.rejected {
                Err(merman_render_core::Error::InvalidModel {
                    message: "test SVG sink rejected the first write".to_string(),
                })
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn class_markers_stop_after_the_first_svg_sink_failure() {
        let mut out = RejectAfterFirstWrite::default();

        let error = class_markers(&mut out, "class-sink-failure", "classDiagram", None)
            .expect_err("the rejecting sink must stop Class marker rendering");

        assert!(matches!(
            error,
            merman_render_core::Error::InvalidModel { .. }
        ));
        assert_eq!(
            out.write_attempts, 1,
            "Class marker rendering must stop at the first failed sink checkpoint"
        );
    }
}
