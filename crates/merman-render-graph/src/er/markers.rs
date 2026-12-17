use kurbo::{BezPath, Point, Rect, Shape, Vec2};
#[cfg(any(feature = "rough-svg", feature = "layout-shoal"))]
use merman_render_core::route_types::Marker;
#[cfg(feature = "layout-shoal")]
use merman_render_core::{
    LayoutPoint, resources::OperationWorkMeter, svg_edge_parity::edge_path::shaft_contacts,
};
use merman_render_core::{
    Result, number_format::canonical_number as fmt, svg_css::SvgId,
    svg_edge_parity::edge_path::ShaftContacts, svg_output::SvgOutput, xml::escape_attr,
};
use merman_theme_contract::v2::Color;

use super::ErCssBinding;

struct Cardinality {
    card: &'static str,
    name: &'static str,
    ends: [MarkerGlyph; 2],
    canonical_ends: [MarkerGlyph; 2],
}

impl Cardinality {
    fn glyph(&self, start: bool, canonical: bool) -> &MarkerGlyph {
        let ends = if canonical {
            &self.canonical_ends
        } else {
            &self.ends
        };
        &ends[usize::from(!start)]
    }
}

pub(super) struct MarkerGlyph {
    pub(super) ref_x: u8,
    pub(super) ref_y: u8,
    pub(super) width: u8,
    pub(super) height: u8,
    path: &'static str,
    inset_path: Option<&'static str>,
    circle_x: Option<(f64, f64)>,
    outline: std::sync::OnceLock<Rect>,
}

pub(super) const CIRCLE_RADIUS: u8 = 6;

impl MarkerGlyph {
    const fn new(
        ref_x: u8,
        ref_y: u8,
        width: u8,
        height: u8,
        path: &'static str,
        circle_x: Option<(f64, f64)>,
    ) -> Self {
        Self {
            ref_x,
            ref_y,
            width,
            height,
            path,
            inset_path: None,
            circle_x,
            outline: std::sync::OnceLock::new(),
        }
    }

    const fn with_inset_path(mut self, path: &'static str) -> Self {
        self.inset_path = Some(path);
        self
    }

    fn write_content(
        &self,
        out: &mut impl SvgOutput,
        background: &str,
        stroke_width: Option<&str>,
        stroke: Option<&str>,
        neo: bool,
        inset_prongs: bool,
    ) {
        let stroke_attr = stroke.map_or_else(String::new, |color| {
            format!(r#" stroke="{}""#, escape_attr(color))
        });
        if let Some(x) = self.circle_center(neo) {
            let x = fmt(x);
            if let Some(stroke_width) = stroke_width {
                let _ = write!(
                    out,
                    r#"<circle fill="{background}" cx="{x}" cy="{}" stroke-width="{stroke_width}" r="{CIRCLE_RADIUS}"{stroke_attr}/>"#,
                    self.ref_y,
                );
            } else {
                let _ = write!(
                    out,
                    r#"<circle fill="{background}" cx="{x}" cy="{}" r="{CIRCLE_RADIUS}"{stroke_attr}/>"#,
                    self.ref_y,
                );
            }
        }
        let path = self.path(inset_prongs);
        let _ = write!(out, r#"<path d="{path}""#);
        if let Some(stroke_width) = stroke_width {
            let _ = write!(out, r#" stroke-width="{stroke_width}""#);
        }
        out.push_str(&stroke_attr);
        out.push_str("/>");
    }

    pub(super) fn path(&self, inset_prongs: bool) -> &'static str {
        if inset_prongs {
            self.inset_path.unwrap_or(self.path)
        } else {
            self.path
        }
    }

    pub(super) fn circle_center(&self, neo: bool) -> Option<f64> {
        self.circle_x
            .map(|(classic, modern)| if neo { modern } else { classic })
    }

    fn footprint(&self, neo: bool) -> Rect {
        let viewport = Rect::new(0.0, 0.0, f64::from(self.width), f64::from(self.height));
        if neo {
            return viewport;
        }
        *self.outline.get_or_init(|| {
            let mut ink = BezPath::from_svg(self.path)
                .expect("static ER marker path must be valid")
                .bounding_box();
            if let Some((classic_x, _)) = self.circle_x {
                let diameter = 2.0 * f64::from(CIRCLE_RADIUS);
                ink = ink.union(Rect::from_center_size(
                    (classic_x, f64::from(self.ref_y)),
                    (diameter, diameter),
                ));
            }
            ink.inflate(0.5, 0.5).intersect(viewport)
        })
    }

    fn paint_bounds(&self, neo: bool, reference: Point, forward: Vec2, scale: f64) -> Rect {
        let across = Vec2::new(-forward.y, forward.x);
        let footprint = self.footprint(neo);
        let mut bounds = Rect::from_points(reference, reference);
        for x in [footprint.x0, footprint.x1] {
            for y in [footprint.y0, footprint.y1] {
                let point = reference
                    + forward * ((x - f64::from(self.ref_x)) * scale)
                    + across * ((y - f64::from(self.ref_y)) * scale);
                bounds = bounds.union_pt(point);
            }
        }
        bounds
    }
}

// Canonical glyphs own the solid stem between the entity wall and the trimmed shaft.
// For a zero-or-one glyph, the stem stops at the near rim so the circle stays hollow.
static CARDINALITIES: [Cardinality; 4] = [
    Cardinality {
        card: "ONLY_ONE",
        name: "onlyOne",
        ends: [
            MarkerGlyph::new(0, 9, 18, 18, "M9,0 L9,18 M15,0 L15,18", None),
            MarkerGlyph::new(18, 9, 18, 18, "M3,0 L3,18 M9,0 L9,18", None),
        ],
        canonical_ends: [
            MarkerGlyph::new(15, 9, 18, 18, "M9,0 L9,18 M15,0 L15,18 M0,9 H15", None),
            MarkerGlyph::new(3, 9, 18, 18, "M3,0 L3,18 M9,0 L9,18 M18,9 H3", None),
        ],
    },
    Cardinality {
        card: "ZERO_OR_ONE",
        name: "zeroOrOne",
        ends: [
            MarkerGlyph::new(0, 9, 30, 18, "M9,0 L9,18", Some((21.0, 21.0))),
            MarkerGlyph::new(30, 9, 30, 18, "M21,0 L21,18", Some((9.0, 9.0))),
        ],
        canonical_ends: [
            MarkerGlyph::new(15, 9, 30, 18, "M9,0 L9,18 M0,9 H15", Some((21.0, 21.0))),
            MarkerGlyph::new(15, 9, 30, 18, "M21,0 L21,18 M30,9 H15", Some((9.0, 9.0))),
        ],
    },
    Cardinality {
        card: "ONE_OR_MORE",
        name: "oneOrMore",
        ends: [
            MarkerGlyph::new(
                18,
                18,
                45,
                36,
                "M0,18 Q 18,0 36,18 Q 18,36 0,18 M42,9 L42,27",
                None,
            ),
            MarkerGlyph::new(
                27,
                18,
                45,
                36,
                "M3,9 L3,27 M9,18 Q27,0 45,18 Q27,36 9,18",
                None,
            ),
        ],
        // The inset quadratics retain the fork's junction and leave room for the entity
        // stroke where the two wall-facing prongs approach it almost tangentially.
        canonical_ends: [
            MarkerGlyph::new(
                18,
                18,
                27,
                36,
                "M0,9 Q9,9 18,18 Q9,27 0,27 M0,18 H18 M24,9 L24,27",
                None,
            )
            .with_inset_path(
                "M2.25,9.140625 Q10.125,10.125 18,18 Q10.125,25.875 2.25,26.859375 M0,18 H18 M24,9 L24,27",
            ),
            MarkerGlyph::new(
                9,
                18,
                27,
                36,
                "M3,9 L3,27 M27,9 Q18,9 9,18 Q18,27 27,27 M27,18 H9",
                None,
            )
            .with_inset_path(
                "M3,9 L3,27 M24.75,9.140625 Q16.875,10.125 9,18 Q16.875,25.875 24.75,26.859375 M27,18 H9",
            ),
        ],
    },
    Cardinality {
        card: "ZERO_OR_MORE",
        name: "zeroOrMore",
        ends: [
            MarkerGlyph::new(
                18,
                18,
                57,
                36,
                "M0,18 Q18,0 36,18 Q18,36 0,18",
                Some((48.0, 45.5)),
            ),
            MarkerGlyph::new(
                39,
                18,
                57,
                36,
                "M21,18 Q39,0 57,18 Q39,36 21,18",
                Some((9.0, 11.0)),
            ),
        ],
        canonical_ends: [
            MarkerGlyph::new(
                18,
                18,
                39,
                36,
                "M0,9 Q9,9 18,18 Q9,27 0,27 M0,18 H18",
                Some((30.0, 27.5)),
            )
            .with_inset_path("M2.25,9.140625 Q10.125,10.125 18,18 Q10.125,25.875 2.25,26.859375 M0,18 H18"),
            MarkerGlyph::new(
                21,
                18,
                39,
                36,
                "M39,9 Q30,9 21,18 Q30,27 39,27 M39,18 H21",
                Some((9.0, 11.0)),
            )
            .with_inset_path("M36.75,9.140625 Q28.875,10.125 21,18 Q28.875,25.875 36.75,26.859375 M39,18 H21"),
        ],
    },
];

fn cardinality(card: &str) -> Option<&'static Cardinality> {
    CARDINALITIES.iter().find(|entry| entry.card == card)
}

/// Projects a semantic cardinality to Mermaid's layout marker spelling.
pub fn er_marker_id(card: &str, suffix: &str) -> Option<String> {
    // Mermaid ER does not assign a dedicated layout marker for MD_PARENT.
    cardinality(card)?;
    Some(format!("{card}_{suffix}"))
}

#[cfg(feature = "layout-grid")]
pub(super) fn has_er_marker(card: &str) -> bool {
    cardinality(card).is_some()
}

fn marker_suffix(value: &str) -> Option<(&str, bool)> {
    if let Some(card) = value.strip_suffix("_START") {
        Some((card, true))
    } else {
        value.strip_suffix("_END").map(|card| (card, false))
    }
}

pub fn er_unified_marker_id(diagram_id: SvgId<'_>, upstream_marker: &str) -> String {
    let upstream_marker = upstream_marker.trim();
    let Some((card, start)) = marker_suffix(upstream_marker) else {
        return upstream_marker.to_owned();
    };
    let name = if card == "MD_PARENT" {
        "mdParent"
    } else if let Some(entry) = cardinality(card) {
        entry.name
    } else {
        return upstream_marker.to_owned();
    };
    let end = if start { "Start" } else { "End" };
    format!("{diagram_id}_er-{name}{end}")
}

/// Center offset and radius of a cardinality marker's circle in its viewport units.
pub(super) fn er_zero_marker_circle(
    upstream_marker: &str,
    canonical: bool,
    neo: bool,
) -> Option<(f64, f64)> {
    let glyph = cardinality_glyph(upstream_marker, canonical)?;
    let x = glyph.circle_center(neo)?;
    Some((x - f64::from(glyph.ref_x), f64::from(CIRCLE_RADIUS)))
}

pub(super) fn cardinality_glyph(marker: &str, canonical: bool) -> Option<&'static MarkerGlyph> {
    let (card, start) = marker_suffix(marker.trim())?;
    Some(cardinality(card)?.glyph(start, canonical))
}

#[cfg(feature = "layout-shoal")]
pub fn er_canonical_marker(card: &str, start: bool, neo: bool) -> Marker {
    marker_metrics(cardinality(card), start, true, neo)
}

#[cfg(feature = "rough-svg")]
pub(super) fn er_compatibility_sketch_marker(
    marker: Option<&str>,
    neo: bool,
    width: f64,
) -> Marker {
    let Some((card, start)) = marker.and_then(marker_suffix) else {
        return Marker::default();
    };
    let metrics = marker_metrics(cardinality(card), start, false, neo);
    let scale = if neo { 1.0 } else { width };
    Marker {
        depth: metrics.depth * scale,
        width: metrics.width * scale,
        trim: metrics.trim * scale,
    }
}

#[cfg(any(feature = "rough-svg", feature = "layout-shoal"))]
fn marker_metrics(entry: Option<&Cardinality>, start: bool, canonical: bool, neo: bool) -> Marker {
    let Some(entry) = entry else {
        return Marker::default();
    };
    let glyph = entry.glyph(start, canonical);
    let footprint = glyph.footprint(neo);
    let ref_x = f64::from(glyph.ref_x);
    let ref_y = f64::from(glyph.ref_y);
    let (trim, depth) = if start {
        (ref_x - footprint.x0, footprint.x1 - ref_x)
    } else {
        (footprint.x1 - ref_x, ref_x - footprint.x0)
    };
    Marker {
        trim: trim.max(0.0),
        depth,
        width: 2.0 * (ref_y - footprint.y0).max(footprint.y1 - ref_y),
    }
}

#[cfg(feature = "layout-shoal")]
pub fn er_marker_paint_bounds(
    upstream_marker: &str,
    neo: bool,
    reference: &LayoutPoint,
    shoulder: &LayoutPoint,
    start: bool,
) -> Option<Rect> {
    let (card, glyph_at_start) = marker_suffix(upstream_marker.trim())?;
    let glyph = cardinality(card)?.glyph(glyph_at_start, true);
    let reference = Point::new(reference.x, reference.y);
    let shoulder = Point::new(shoulder.x, shoulder.y);
    let forward = if start {
        shoulder - reference
    } else {
        reference - shoulder
    }
    .normalize();
    Some(glyph.paint_bounds(neo, reference, forward, 1.0))
}

type MarkerAxis = (Point, Vec2);
pub(super) type MarkerAxes = [Option<MarkerAxis>; 2];

pub(super) fn marker_axes(contacts: ShaftContacts) -> MarkerAxes {
    [0, 1].map(|index| forward_axis(contacts[index]?, index == 0))
}

fn forward_axis((reference, outward): MarkerAxis, start: bool) -> Option<MarkerAxis> {
    let forward = if start { -outward } else { outward };
    (forward.hypot2() > 0.0).then(|| (reference, forward.normalize()))
}

#[derive(Clone, Copy)]
pub(super) struct CardinalityPaint {
    pub(super) canonical: bool,
    pub(super) neo: bool,
    pub(super) shaft_width: f64,
}

impl CardinalityPaint {
    pub(super) fn new(binding: &ErCssBinding, canonical: bool) -> Self {
        let neo = binding.render_settings.diagram_look == "neo";
        let shaft_width = binding.native.as_ref().map_or_else(
            || {
                if neo {
                    binding.neo_marker_stroke_width
                } else {
                    1.0
                }
            },
            |style| style.connector_width,
        );
        Self {
            canonical,
            neo,
            shaft_width,
        }
    }

    pub(super) fn scale(self) -> f64 {
        if self.canonical || self.neo {
            1.0
        } else {
            self.shaft_width
        }
    }

    pub(super) fn marker_stroke_width(self) -> f64 {
        if self.neo { self.shaft_width } else { 1.0 }
    }

    pub(super) fn bounds(
        self,
        marker: &str,
        (reference, forward): MarkerAxis,
        outset: f64,
    ) -> Option<Rect> {
        let (card, start) = marker_suffix(marker.trim())?;
        let glyph = cardinality(card)?.glyph(start, self.canonical);
        // The marker viewport clips both the glyph and its casing.
        let viewport = glyph.paint_bounds(true, reference, forward, self.scale());
        Some(if self.neo {
            viewport
        } else {
            glyph
                .paint_bounds(false, reference, forward, self.scale())
                .inflate(outset, outset)
                .intersect(viewport)
        })
    }

    pub(super) fn write_ink(
        self,
        out: &mut impl SvgOutput,
        marker: &str,
        id: &str,
        (color, outline): (&str, Option<Color>),
        outset: f64,
    ) -> Result<()> {
        let (card, start) = marker_suffix(marker.trim()).expect("sampled cardinality marker");
        let entry = cardinality(card).expect("sampled cardinality glyph");
        let glyph = entry.glyph(start, self.canonical);
        write_marker_start(out, id, entry.name, glyph, self.neo || self.canonical);
        if let Some(outline) = outline {
            let width = fmt(self.marker_stroke_width() + 2.0 * outset / self.scale()).to_string();
            glyph.write_content(
                out,
                "none",
                Some(&width),
                Some(&outline.to_string()),
                self.neo,
                self.canonical,
            );
        }
        let width = self
            .neo
            .then(|| fmt(self.marker_stroke_width()).to_string());
        glyph.write_content(
            out,
            "none",
            width.as_deref(),
            Some(color),
            self.neo,
            self.canonical,
        );
        out.push_str("</marker></defs>\n");
        out.checkpoint()
    }
}

#[cfg(feature = "layout-shoal")]
pub(super) fn er_markers_overlap_cutouts(
    d: &str,
    markers: [Option<&str>; 2],
    neo: bool,
    holes: &[Rect],
    work: &OperationWorkMeter,
) -> Result<bool> {
    let glyphs = markers.map(|marker| {
        let (card, start) = marker.and_then(marker_suffix)?;
        Some(cardinality(card)?.glyph(start, true))
    });
    if glyphs.iter().all(Option::is_none) {
        return Ok(false);
    }
    // Marker references are on the trimmed path, while data-points start at the entity wall.
    work.charge_emit_work(d.len().div_ceil(16))?;
    let Ok(path) = BezPath::from_svg(d) else {
        return Ok(false);
    };
    let overlaps = |glyph: &MarkerGlyph, (reference, forward)| {
        let bounds = glyph.paint_bounds(neo, reference, forward, 1.0);
        holes.iter().any(|hole| hole.overlaps(bounds))
    };
    Ok(glyphs
        .into_iter()
        .zip(marker_axes(shaft_contacts(path.segments())))
        .any(|(glyph, axis)| {
            glyph
                .zip(axis)
                .is_some_and(|(glyph, axis)| overlaps(glyph, axis))
        }))
}

pub struct ErMarkerDefs<'a> {
    pub diagram_id: SvgId<'a>,
    pub include_md_parent: bool,
    pub canonical: bool,
    pub neo: bool,
    pub neo_stroke_width: f64,
    /// Resolved backing paint for the zero cardinality circles.
    pub main_bkg: &'a str,
}

pub fn write_er_marker_definitions(out: &mut impl SvgOutput, defs: ErMarkerDefs<'_>) -> Result<()> {
    write_er_marker_definitions_with_inset(out, defs, false)
}

pub(super) fn write_er_marker_definitions_with_inset(
    out: &mut impl SvgOutput,
    defs: ErMarkerDefs<'_>,
    inset_crow_foot_prongs: bool,
) -> Result<()> {
    let ErMarkerDefs {
        diagram_id,
        include_md_parent,
        canonical,
        neo,
        neo_stroke_width,
        main_bkg,
    } = defs;
    if include_md_parent {
        for (end, glyph) in [
            (
                "Start",
                MarkerGlyph::new(0, 7, 190, 240, "M 18,7 L9,13 L1,7 L9,1 Z", None),
            ),
            (
                "End",
                MarkerGlyph::new(19, 7, 20, 28, "M 18,7 L9,13 L1,7 L9,1 Z", None),
            ),
        ] {
            let id = format!("{diagram_id}_er-mdParent{end}");
            write_marker_start(out, &id, "mdParent", &glyph, false);
            glyph.write_content(out, "none", None, None, false, false);
            out.push_str("</marker></defs>\n");
            out.checkpoint()?;
        }
    }

    let neo_width = fmt(neo_stroke_width).to_string();
    let background = escape_attr(main_bkg);
    for entry in &CARDINALITIES {
        for (end, start) in [("Start", true), ("End", false)] {
            let glyph = entry.glyph(start, canonical);
            let name = entry.name;
            let id = format!("{diagram_id}_er-{name}{end}");
            write_marker_start(out, &id, name, glyph, neo || canonical);
            glyph.write_content(
                out,
                &background,
                neo.then_some(neo_width.as_str()),
                None,
                neo,
                inset_crow_foot_prongs,
            );
            out.push_str("</marker></defs>\n");
            out.checkpoint()?;
        }
    }
    Ok(())
}

fn write_marker_start(
    out: &mut impl SvgOutput,
    id: &str,
    name: &str,
    glyph: &MarkerGlyph,
    absolute_units: bool,
) {
    let _ = write!(
        out,
        r#"<defs><marker id="{}" class="marker {name} er" refX="{}" refY="{}" markerWidth="{}" markerHeight="{}" orient="auto""#,
        escape_attr(id),
        glyph.ref_x,
        glyph.ref_y,
        glyph.width,
        glyph.height,
    );
    if absolute_units {
        out.push_str(r#" markerUnits="userSpaceOnUse""#);
    }
    out.push('>');
}

#[cfg(all(test, feature = "layout-shoal"))]
mod tests {
    use super::*;

    #[test]
    fn canonical_crow_foot_markers_trim_the_shaft_to_the_solid_fork() {
        for card in ["ONE_OR_MORE", "ZERO_OR_MORE"] {
            for start in [true, false] {
                for neo in [false, true] {
                    let metrics = er_canonical_marker(card, start, neo);
                    assert_eq!(metrics.trim, 18.0, "{card} start={start} neo={neo}");
                    assert!(metrics.depth > 0.0 && metrics.width > 0.0);
                }
            }
        }

        let mut canonical_svg = String::new();
        write_er_marker_definitions(
            &mut canonical_svg,
            ErMarkerDefs {
                diagram_id: SvgId::new("er").unwrap(),
                include_md_parent: false,
                canonical: true,
                neo: false,
                neo_stroke_width: 1.5,
                main_bkg: "#FFFFFF",
            },
        )
        .unwrap();
        assert!(canonical_svg.contains(r#"id="er_er-oneOrMoreStart" class="marker oneOrMore er" refX="18" refY="18" markerWidth="27""#));
        assert!(canonical_svg.contains(r#"id="er_er-oneOrMoreEnd" class="marker oneOrMore er" refX="9" refY="18" markerWidth="27""#));
        assert!(canonical_svg.contains(r#"id="er_er-zeroOrMoreStart" class="marker zeroOrMore er" refX="18" refY="18" markerWidth="39""#));
        assert!(canonical_svg.contains(r#"id="er_er-zeroOrMoreEnd" class="marker zeroOrMore er" refX="21" refY="18" markerWidth="39""#));

        let mut legacy_svg = String::new();
        write_er_marker_definitions(
            &mut legacy_svg,
            ErMarkerDefs {
                diagram_id: SvgId::new("er").unwrap(),
                include_md_parent: false,
                canonical: false,
                neo: false,
                neo_stroke_width: 1.5,
                main_bkg: "#FFFFFF",
            },
        )
        .unwrap();
        assert!(
            legacy_svg
                .contains(r#"id="er_er-oneOrMoreStart" class="marker oneOrMore er" refX="18""#)
        );
        assert!(legacy_svg.contains(r#"id="er_er-oneOrMoreEnd" class="marker oneOrMore er" refX="27" refY="18" markerWidth="45""#));
    }

    #[test]
    fn canonical_caption_cutouts_use_the_trimmed_marker_references() {
        use merman_render_core::resources::RenderResourcePolicy;

        let work = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let d = "M15,0 H85";
        let markers = [Some("ONLY_ONE_START"), Some("ZERO_OR_ONE_END")];
        for hole in [
            Rect::new(14.75, -1.0, 16.0, 1.0),
            Rect::new(84.0, -1.0, 86.0, 1.0),
        ] {
            assert!(er_markers_overlap_cutouts(d, markers, false, &[hole], &work).unwrap());
        }
        let middle = Rect::new(45.0, -1.0, 55.0, 1.0);
        assert!(!er_markers_overlap_cutouts(d, markers, false, &[middle], &work).unwrap());
    }
}
