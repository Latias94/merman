//! Typed scene SVG serialization. Shared admission is owned by the scene and bounded sink.

use super::*;
use std::collections::HashMap;
use std::fmt::Write;

use crate::svg_output::{BoundedSvgOutput, SVG_TYPOGRAPHY_DEFAULTS, SvgOutput, XmlTextOutput};
use crate::xml::escape_attr_display;

/// Emits the complete SVG through the existing exact-byte sink under the caller's operation.
///
/// Dimensions and the resolved canvas must already reflect the family's root policy. The root,
/// optional metadata, and optional canvas are each written here once. The result is not a
/// standalone portability or native export receipt. The caller still owns terminal admission.
pub fn write_svg(
    scene: &PaintScene<'_>,
    diagram_id: SvgId<'_>,
    meter: &OperationWorkMeter,
) -> Result<String> {
    write_svg_with_edge_layers(scene, diagram_id, meter, SceneEdgeLayers::default())
}

/// Emits the same compact scene with optional surface-aware passes for its edge paths.
pub fn write_svg_with_edge_layers(
    scene: &PaintScene<'_>,
    diagram_id: SvgId<'_>,
    meter: &OperationWorkMeter,
    layers: SceneEdgeLayers<'_>,
) -> Result<String> {
    let estimated_items: usize = scene
        .groups
        .iter()
        .map(|group| group.items.len())
        .sum::<usize>()
        .saturating_add(scene.markers.len());
    let mut writer = SceneSvgWriter::new(diagram_id, meter, scene.markers.len());
    writer
        .out
        .hint_additional_capacity(estimated_items.saturating_mul(200).saturating_add(512));
    writer.out.observe_operation()?;
    writer.root(scene, layers)?;
    writer.out.finish()
}

enum CachedFontFamily {
    Generic(GenericFontFamily),
    Named(String),
}

impl CachedFontFamily {
    fn matches(&self, other: SceneFontFamily<'_>) -> bool {
        match (self, other) {
            (Self::Generic(left), SceneFontFamily::Generic(right)) => *left == right,
            (Self::Named(left), SceneFontFamily::Named(right)) => left == right,
            _ => false,
        }
    }

    fn from_scene(family: SceneFontFamily<'_>) -> Self {
        match family {
            SceneFontFamily::Generic(generic) => Self::Generic(generic),
            SceneFontFamily::Named(name) => Self::Named(name.to_owned()),
        }
    }
}

struct CachedFontFamilies {
    families: Vec<CachedFontFamily>,
    escaped_attr: String,
}

impl CachedFontFamilies {
    fn matches(&self, families: &[SceneFontFamily<'_>]) -> bool {
        self.families.len() == families.len()
            && self
                .families
                .iter()
                .zip(families.iter())
                .all(|(cached, candidate)| cached.matches(*candidate))
    }
}

struct SceneSvgWriter<'a, 'id> {
    out: BoundedSvgOutput<'a>,
    meter: &'a OperationWorkMeter,
    scope: SvgId<'id>,
    marker_count: usize,
    elements: usize,
    cached_font_families: Option<CachedFontFamilies>,
    group_clips: HashMap<[u64; 4], usize>,
    numbers: [CachedDecimal; DECIMAL_CACHE_SIZE],
}

#[derive(Clone, Copy)]
struct WindowRef {
    group: usize,
    item: usize,
    has_mask: bool,
}

struct AttributeVote<T> {
    candidate: Option<T>,
    balance: usize,
    matches: usize,
    total: usize,
}

impl<T> Default for AttributeVote<T> {
    fn default() -> Self {
        Self {
            candidate: None,
            balance: 0,
            matches: 0,
            total: 0,
        }
    }
}

impl<T: Copy + PartialEq> AttributeVote<T> {
    fn observe<const VERIFY: bool>(&mut self, value: T) {
        let matches = self.candidate == Some(value);
        if VERIFY {
            self.matches += usize::from(matches);
        } else if self.balance == 0 {
            self.candidate = Some(value);
            self.balance = 1;
        } else if matches {
            self.balance += 1;
        } else {
            self.balance -= 1;
        }
        if !VERIFY {
            self.total += 1;
        }
    }

    fn unanimous(&self) -> bool {
        self.balance == self.total
    }

    fn finish_unanimous(&mut self) {
        self.matches = self.total;
    }

    fn shared(&self) -> Option<T> {
        self.candidate
            .filter(|_| self.matches >= 2 && self.matches >= self.total.div_ceil(2))
    }
}

#[derive(Clone, Copy)]
struct FontFamilySlice<'a>(&'a [SceneFontFamily<'a>]);

impl PartialEq for FontFamilySlice<'_> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        font_families_eq(self.0, other.0)
    }
}

#[inline]
fn font_families_eq(a: &[SceneFontFamily<'_>], b: &[SceneFontFamily<'_>]) -> bool {
    (std::ptr::eq(a.as_ptr(), b.as_ptr()) && a.len() == b.len()) || a == b
}

#[derive(Default)]
struct GroupAttributes<'a> {
    fill: AttributeVote<Option<SceneColor>>,
    stroke: AttributeVote<Option<SceneColor>>,
    width: AttributeVote<f64>,
    families: AttributeVote<FontFamilySlice<'a>>,
    size: AttributeVote<f64>,
    style: AttributeVote<FontStyle>,
    weight: AttributeVote<Option<u16>>,
    implicit_weight: bool,
    anchor: AttributeVote<SceneTextAnchor>,
    markers: [Option<SceneMarkerRef>; 2],
}

impl<'a> GroupAttributes<'a> {
    fn collect(
        items: &'a [SceneItem<'a>],
        meter: &OperationWorkMeter,
        allow_markers: bool,
    ) -> Result<Self> {
        let mut attributes = Self::default();
        if items.len() < 2 {
            return Ok(attributes);
        }

        // Windows emit inline clip and mask geometry whose paint must remain independent.
        meter.charge_emit_work(items.len().saturating_mul(3))?;
        if allow_markers && let SceneItem::Path(path) = items[0] {
            attributes.markers = [path.start_marker, path.end_marker];
        }
        // Find majority candidates using constant storage, then verify their frequencies.
        let independent_paint = attributes.scan::<false>(items, true, meter)?;
        if independent_paint {
            attributes.fill = AttributeVote::default();
            attributes.stroke = AttributeVote::default();
            attributes.width = AttributeVote::default();
        }
        if attributes.unanimous() {
            // The balance reaches the total only if every observation matches the first.
            // Unobserved attributes and single observations cannot produce a shared value.
            for _ in (0..items.len()).step_by(64) {
                meter.checkpoint(OperationPhase::Emit)?;
            }
            attributes.finish_unanimous();
        } else {
            attributes.scan::<true>(items, !independent_paint, meter)?;
        }
        Ok(attributes)
    }

    fn unanimous(&self) -> bool {
        self.fill.unanimous()
            && self.stroke.unanimous()
            && self.width.unanimous()
            && self.families.unanimous()
            && self.size.unanimous()
            && self.style.unanimous()
            && self.weight.unanimous()
            && self.anchor.unanimous()
    }

    fn finish_unanimous(&mut self) {
        self.fill.finish_unanimous();
        self.stroke.finish_unanimous();
        self.width.finish_unanimous();
        self.families.finish_unanimous();
        self.size.finish_unanimous();
        self.style.finish_unanimous();
        self.weight.finish_unanimous();
        self.anchor.finish_unanimous();
    }

    fn scan<const VERIFY: bool>(
        &mut self,
        items: &[SceneItem<'a>],
        allow_paint: bool,
        meter: &OperationWorkMeter,
    ) -> Result<bool> {
        let mut independent_paint = false;
        for (index, item) in items.iter().enumerate() {
            if index.is_multiple_of(64) {
                meter.checkpoint(OperationPhase::Emit)?;
            }
            if !VERIFY {
                independent_paint |= matches!(item, SceneItem::WindowedPath { .. });
                if self.markers != [None; 2]
                    && !matches!(item, SceneItem::Path(path)
                        if [path.start_marker, path.end_marker] == self.markers)
                {
                    self.markers = [None; 2];
                }
            }
            let paint = match *item {
                SceneItem::Rect(rect) | SceneItem::ViewportRect { rect, .. } => rect.paint,
                SceneItem::Circle(circle) => circle.paint,
                SceneItem::Ellipse(ellipse) => ellipse.paint,
                SceneItem::Polygon(polygon) => polygon.paint,
                SceneItem::Path(path)
                | SceneItem::ViewportPath { path, .. }
                | SceneItem::WindowedPath { path, .. } => path.paint,
                SceneItem::Text(text) => self.text::<VERIFY>(text.style, text.anchor, true),
                SceneItem::TextRuns(text) => self.text::<VERIFY>(text.style, text.anchor, true),
                #[cfg(feature = "lean-text-layout")]
                SceneItem::TextWithFontStack { text, .. } => {
                    self.text::<VERIFY>(text.style, text.anchor, false)
                }
            };
            if allow_paint {
                self.fill.observe::<VERIFY>(paint.fill);
                self.stroke
                    .observe::<VERIFY>(paint.stroke.map(|stroke| stroke.color));
                if let Some(stroke) = paint.stroke {
                    self.width.observe::<VERIFY>(stroke.width);
                }
            }
        }
        Ok(independent_paint)
    }

    fn text<const VERIFY: bool>(
        &mut self,
        style: SceneTextStyle<'a>,
        anchor: SceneTextAnchor,
        typed_family: bool,
    ) -> ScenePaint {
        // Bound comparisons independently of the later serialization validation.
        if typed_family
            && style.families.len() <= 32
            && style.families.iter().all(|family| match family {
                SceneFontFamily::Generic(_) => true,
                SceneFontFamily::Named(name) => name.len() <= 256,
            })
        {
            self.families
                .observe::<VERIFY>(FontFamilySlice(style.families));
        }
        self.size.observe::<VERIFY>(style.size);
        self.style.observe::<VERIFY>(style.style);
        self.weight.observe::<VERIFY>(style.weight);
        self.implicit_weight |= style.weight.is_none();
        self.anchor.observe::<VERIFY>(anchor);
        ScenePaint {
            fill: Some(style.fill),
            stroke: None,
        }
    }

    fn weight(&self) -> Option<u16> {
        if self.implicit_weight {
            None
        } else {
            self.weight.shared().flatten()
        }
    }
}

fn text_anchor_attribute(anchor: SceneTextAnchor) -> &'static str {
    match anchor {
        SceneTextAnchor::Start => "start",
        SceneTextAnchor::Middle => "middle",
        SceneTextAnchor::End => "end",
    }
}

// On a layered diagram, many coordinates share a row or a column. Cache the
// exact Display spelling for the duration of this document, with bounded storage.
const DECIMAL_CACHE_SIZE: usize = 1024;

#[derive(Clone, Copy, Default)]
struct CachedDecimal {
    bits: u64,
    bytes: [u8; 31],
    len: u8,
}

impl fmt::Write for CachedDecimal {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        let len = usize::from(self.len);
        let end = len + value.len();
        self.bytes
            .get_mut(len..end)
            .ok_or(fmt::Error)?
            .copy_from_slice(value.as_bytes());
        self.len = end as u8;
        Ok(())
    }
}

impl<'a, 'id> SceneSvgWriter<'a, 'id> {
    fn new(scope: SvgId<'id>, meter: &'a OperationWorkMeter, marker_count: usize) -> Self {
        Self {
            out: BoundedSvgOutput::new(meter),
            meter,
            scope,
            marker_count,
            elements: 0,
            cached_font_families: None,
            group_clips: HashMap::new(),
            numbers: [CachedDecimal::default(); DECIMAL_CACHE_SIZE],
        }
    }

    fn output_error(&mut self) -> Error {
        self.out
            .checkpoint()
            .err()
            .unwrap_or_else(|| invalid("formatting failed"))
    }

    #[inline]
    fn write_str(&mut self, text: &str) -> Result<()> {
        if self.out.try_write_within_credit(text) {
            return Ok(());
        }
        self.out.write_str(text).map_err(|_| self.output_error())
    }

    fn emit(&mut self, arguments: fmt::Arguments<'_>) -> Result<()> {
        self.out
            .write_fmt(arguments)
            .map_err(|_| self.output_error())
    }

    #[inline]
    fn write_svg_id(&mut self, id: SvgId<'_>) -> Result<()> {
        if let Some(value) = id.admit_occurrence() {
            self.write_str(value)?;
        }
        Ok(())
    }

    #[inline]
    fn write_usize(&mut self, mut value: usize) -> Result<()> {
        if value == 0 {
            return self.write_str("0");
        }
        let mut buf = [0u8; 20];
        let mut pos = buf.len();
        while value > 0 {
            pos -= 1;
            buf[pos] = b'0' + (value % 10) as u8;
            value /= 10;
        }
        let text = std::str::from_utf8(&buf[pos..]).expect("decimal digits are valid UTF-8");
        self.write_str(text)
    }

    #[inline]
    fn number(&mut self, number: CanonicalNumber) -> Result<()> {
        let bits = number.value().to_bits();
        let mixed = bits ^ (bits >> 14) ^ (bits >> 29) ^ (bits >> 48);
        let slot = &mut self.numbers[mixed as usize & (DECIMAL_CACHE_SIZE - 1)];
        if slot.len == 0 || slot.bits != bits {
            slot.len = 0;
            if number.write_decimal(slot).is_err() {
                slot.len = 0;
                return self.emit(format_args!("{number}"));
            }
            slot.bits = bits;
        }
        let text =
            std::str::from_utf8(&slot.bytes[..usize::from(slot.len)]).expect("decimal is UTF-8");
        if self.out.try_write_within_credit(text) {
            return Ok(());
        }
        self.out.write_str(text).map_err(|_| self.output_error())
    }

    #[inline]
    fn path_operand(&mut self, number: CanonicalNumber) -> Result<()> {
        if !number.is_negative() {
            self.write_str(" ")?;
        }
        self.number(number)
    }

    #[inline]
    fn path_operands(&mut self, operator: &str, operands: &[CanonicalNumber]) -> Result<()> {
        self.write_str(operator)?;
        for (index, &number) in operands.iter().enumerate() {
            if index != 0 && !number.is_negative() {
                self.write_str(" ")?;
            }
            self.number(number)?;
        }
        Ok(())
    }

    #[inline]
    fn number_attributes(
        &mut self,
        element: &str,
        attributes: &[(&str, CanonicalNumber)],
    ) -> Result<()> {
        self.write_str(element)?;
        for &(prefix, number) in attributes {
            self.write_str(prefix)?;
            self.number(number)?;
        }
        self.write_str(r#"""#)
    }

    fn elements(&mut self, count: usize) -> Result<()> {
        self.meter.charge_emit_work(count)?;
        self.elements = self
            .elements
            .checked_add(count)
            .ok_or_else(|| invalid("element count overflow"))?;
        self.meter
            .preflight_svg_element_count(self.elements, OperationPhase::Emit)?;
        Ok(())
    }

    fn text_content(&mut self, text: &str) -> Result<()> {
        self.meter.charge_emit_work(text.len().div_ceil(64))?;
        // Leave long runs to the XML writer's chunked cancellation checks.
        if text.len() <= 128
            && text
                .as_bytes()
                .iter()
                .all(|&byte| (b' '..=b'~').contains(&byte) && !matches!(byte, b'&' | b'<' | b']'))
        {
            return self.write_str(text);
        }
        let written = XmlTextOutput::new(&mut self.out).write_str(text);
        written.map_err(|_| self.output_error())
    }

    fn root(&mut self, scene: &PaintScene<'_>, layers: SceneEdgeLayers<'_>) -> Result<()> {
        let viewport = scene.viewport;
        let scope = self.scope;
        let view_box = ViewBox::new(viewport.view_box)?;
        let [width, height] = positive_size(viewport.width, viewport.height)?;
        self.elements(1)?;
        self.emit(format_args!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" id="{scope}" viewBox="{view_box}" width="{width}" height="{height}" style="{SVG_TYPOGRAPHY_DEFAULTS}""#
        ))?;
        if scene.metadata.title.is_some() {
            self.emit(format_args!(r#" aria-labelledby="{scope}-scene-title""#))?;
        }
        if scene.metadata.description.is_some() {
            self.emit(format_args!(
                r#" aria-describedby="{scope}-scene-description""#
            ))?;
        }
        self.write_str(">")?;
        if let Some(title) = scene.metadata.title {
            self.elements(1)?;
            self.emit(format_args!(r#"<title id="{scope}-scene-title">"#))?;
            self.text_content(title)?;
            self.write_str("</title>")?;
        }
        if let Some(description) = scene.metadata.description {
            self.elements(1)?;
            self.emit(format_args!(r#"<desc id="{scope}-scene-description">"#))?;
            self.text_content(description)?;
            self.write_str("</desc>")?;
        }
        if let Some(canvas) = viewport.canvas {
            let fill = checked_color(canvas)?;
            let rect = RectAttributes(viewport.view_box);
            self.elements(1)?;
            self.emit(format_args!(
                r#"<rect {rect} aria-hidden="true" pointer-events="none" data-scene-role="canvas""#
            ))?;
            self.color("fill", fill)?;
            self.write_str("/>")?;
        }
        if !scene.markers.is_empty() || !layers.clips.is_empty() {
            self.elements(1)?;
            self.write_str("<defs>")?;
            for (index, marker) in scene.markers.iter().enumerate() {
                self.marker(index, *marker)?;
            }
            self.meter.charge_emit_work(layers.clips.len())?;
            for (index, clip) in layers.clips.iter().enumerate() {
                if let Some(clip) = clip {
                    self.surface_clip(index, *clip)?;
                }
            }
            self.write_str("</defs>")?;
        }
        let mut edge_layers = (!layers.paths.is_empty()).then(|| layers.paths.iter());
        let mut index = 0;
        for_each_paint_group(scene, |group| {
            let group_layers = if matches!(group.role, SceneRole::Edge) {
                edge_layers.as_mut()
            } else {
                None
            };
            self.group(index, group, layers.clips, group_layers)?;
            index += 1;
            Ok(())
        })?;
        if edge_layers.is_some_and(|mut paths| paths.next().is_some()) {
            return Err(invalid("edge layers refer to absent paths"));
        }
        self.write_str("</svg>")
    }

    fn group(
        &mut self,
        index: usize,
        group: SceneGroup<'_>,
        clips: &[Option<SceneSurfaceClip>],
        mut edge_layers: Option<&mut std::slice::Iter<'_, &[SceneEdgeLayer]>>,
    ) -> Result<()> {
        if group.items.is_empty() {
            self.meter.charge_emit_work(1)?;
            if let Some(effects) = group.effects {
                if let Some(clip) = effects.clip {
                    validate_box(clip)?;
                }
                if let Some(transform) = effects.transform {
                    group_transform_values(transform)?;
                }
                if let Some(opacity) = effects.opacity {
                    validate_group_opacity(opacity)?;
                }
            }
            return Ok(());
        }
        let clip_id = group
            .effects
            .and_then(|effects| effects.clip)
            .map(|clip| self.group_clip(index, clip))
            .transpose()?;
        self.elements(1)?;
        let scope = self.scope;
        let role = group.role.as_str();
        self.emit(format_args!(r#"<g data-scene-role="{role}""#))?;
        if matches!(group.role, SceneRole::Depth) {
            self.write_str(r#" aria-hidden="true" pointer-events="none""#)?;
        }
        if let Some(id) = group.id {
            self.emit(format_args!(r#" id="{scope}-scene-group-{index}-{id}""#))?;
        }
        if let Some(effects) = group.effects {
            self.group_effect_attributes(clip_id, effects)?;
        }
        let allow_markers = group.effects.is_none_or(|effects| effects.clip.is_none())
            && edge_layers.as_ref().is_none_or(|paths| {
                paths
                    .as_slice()
                    .get(..group.items.len())
                    .is_some_and(|rows| rows.iter().all(|row| row.is_empty()))
            });
        let attributes = GroupAttributes::collect(group.items, self.meter, allow_markers)?;
        self.inherited_attributes(&attributes)?;
        self.write_str(">")?;
        for (item_index, item) in group.items.iter().enumerate() {
            self.elements(1)?;
            let layers = if let Some(paths) = edge_layers.as_mut() {
                *paths
                    .next()
                    .ok_or_else(|| invalid("missing edge layer row"))?
            } else {
                &[]
            };
            match *item {
                SceneItem::Rect(rect) | SceneItem::ViewportRect { rect, .. } => {
                    self.rect(rect, &attributes)?
                }
                SceneItem::Circle(circle) => self.circle(circle, &attributes)?,
                SceneItem::Ellipse(ellipse) => self.ellipse(ellipse, &attributes)?,
                SceneItem::Polygon(polygon) => self.polygon(polygon, &attributes)?,
                SceneItem::Path(path) | SceneItem::ViewportPath { path, .. } => {
                    self.path(path, None, false, &attributes)?;
                    self.edge_overlays(path, None, false, clips, layers, &attributes)?;
                    continue;
                }
                SceneItem::WindowedPath { path, window } => {
                    let id = WindowRef {
                        group: index,
                        item: item_index,
                        has_mask: !window.circle_cutouts.is_empty(),
                    };
                    self.windowed_path(path, window, id)?;
                    self.edge_overlays(
                        path,
                        Some(id),
                        window.separate_markers,
                        clips,
                        layers,
                        &attributes,
                    )?;
                    continue;
                }
                SceneItem::Text(text) => self.text(text, &attributes)?,
                #[cfg(feature = "lean-text-layout")]
                SceneItem::TextWithFontStack { text, font_family } => {
                    with_scene_font_stack(text, font_family, self.meter, |text| {
                        self.text(text, &attributes)
                    })?;
                }
                SceneItem::TextRuns(text) => self.text_runs(text, &attributes)?,
            }
            if !layers.is_empty() {
                return Err(invalid("edge layers require a path"));
            }
        }
        self.write_str("</g>")
    }

    fn inherited_attributes(&mut self, attributes: &GroupAttributes<'_>) -> Result<()> {
        match attributes.fill.shared() {
            Some(Some(fill)) => self.color_rgb("fill", checked_color(fill)?)?,
            Some(None) => self.write_str(r#" fill="none""#)?,
            None => {}
        }
        if let Some(stroke) = attributes.stroke.shared().flatten() {
            self.color_rgb("stroke", checked_color(stroke)?)?;
        }
        if let Some(width) = attributes.width.shared() {
            nonnegative(width)?;
            let width = canonical_number(width);
            self.write_str(r#" stroke-width=""#)?;
            self.number(width)?;
            self.write_str(r#"""#)?;
        }
        if let Some(families) = attributes.families.shared() {
            self.font_families(families.0)?;
        }
        if let Some(size) = attributes.size.shared() {
            let size = positive(size)?;
            self.write_str(r#" font-size=""#)?;
            self.number(size)?;
            self.write_str(r#"px""#)?;
        }
        if let Some(style) = attributes.style.shared() {
            self.write_str(r#" font-style=""#)?;
            self.write_str(style.id())?;
            self.write_str(r#"""#)?;
        }
        if let Some(weight) = attributes.weight() {
            self.font_weight(weight)?;
        }
        if let Some(anchor) = attributes.anchor.shared() {
            self.write_str(r#" text-anchor=""#)?;
            self.write_str(text_anchor_attribute(anchor))?;
            self.write_str(r#"""#)?;
        }
        self.markers(attributes.markers, [None; 2])
    }

    fn group_clip(&mut self, index: usize, clip: SceneBox) -> Result<usize> {
        validate_box(clip)?;
        let [left, top, width, height] =
            [clip.x, clip.y, clip.width, clip.height].map(normalize_zero);
        let key = [left, top, width, height].map(f64::to_bits);
        if let Some(&existing) = self.group_clips.get(&key) {
            self.meter.charge_emit_work(1)?;
            return Ok(existing);
        }
        let scope = self.scope;
        self.elements(3)?;
        self.group_clips.insert(key, index);
        self.emit(format_args!(
            r#"<defs><clipPath id="{scope}-scene-group-clip-{index}" clipPathUnits="userSpaceOnUse"><rect x="{left}" y="{top}" width="{width}" height="{height}"/></clipPath></defs>"#
        ))?;
        Ok(index)
    }

    fn surface_clip(&mut self, index: usize, clip: SceneSurfaceClip) -> Result<()> {
        validate_box(clip.bounds)?;
        nonnegative(clip.radius)?;
        let bounds = RectAttributes(clip.bounds);
        let radius = canonical_number(clip.radius);
        let scope = self.scope;
        self.elements(2)?;
        self.emit(format_args!(
            r#"<clipPath id="{scope}-scene-surface-{index}" clipPathUnits="userSpaceOnUse"><rect {bounds} rx="{radius}"/></clipPath>"#
        ))
    }

    fn group_effect_attributes(
        &mut self,
        clip_id: Option<usize>,
        effects: &SceneGroupEffects,
    ) -> Result<()> {
        if let Some(transform) = effects.transform {
            let [scale_x, skew_y, skew_x, scale_y, offset_x, offset_y] =
                group_transform_values(transform)?.map(normalize_zero);
            self.emit(format_args!(
                r#" transform="matrix({scale_x} {skew_y} {skew_x} {scale_y} {offset_x} {offset_y})""#
            ))?;
        }
        if let Some(opacity) = effects.opacity {
            validate_group_opacity(opacity)?;
            let opacity = normalize_zero(opacity);
            self.emit(format_args!(r#" opacity="{opacity}""#))?;
        }
        if let Some(clip_id) = clip_id {
            let scope = self.scope;
            self.emit(format_args!(
                r##" clip-path="url(#{scope}-scene-group-clip-{clip_id})""##
            ))?;
        }
        Ok(())
    }

    fn rect(&mut self, rect: SceneRect, attributes: &GroupAttributes<'_>) -> Result<()> {
        validate_box(rect.bounds)?;
        nonnegative(rect.radius)?;
        let SceneBox {
            x,
            y,
            width,
            height,
        } = rect.bounds;
        self.number_attributes(
            "<rect ",
            &[
                (r#"x=""#, canonical_number(x)),
                (r#"" y=""#, canonical_number(y)),
                (r#"" width=""#, canonical_number(width)),
                (r#"" height=""#, canonical_number(height)),
            ],
        )?;
        if rect.radius > 0.0 {
            let radius = canonical_number(rect.radius);
            self.write_str(r#" rx=""#)?;
            self.number(radius)?;
            self.write_str(r#"" ry=""#)?;
            self.number(radius)?;
            self.write_str(r#"""#)?;
        }
        self.paint(rect.paint, attributes)?;
        self.write_str("/>")
    }

    fn circle(&mut self, circle: SceneCircle, attributes: &GroupAttributes<'_>) -> Result<()> {
        let [cx, cy] = point(circle.center)?;
        let radius = positive(circle.radius)?;
        self.number_attributes(
            "<circle",
            &[(r#" cx=""#, cx), (r#"" cy=""#, cy), (r#"" r=""#, radius)],
        )?;
        self.paint(circle.paint, attributes)?;
        self.write_str("/>")
    }

    fn ellipse(&mut self, ellipse: SceneEllipse, attributes: &GroupAttributes<'_>) -> Result<()> {
        let [cx, cy] = point(ellipse.center)?;
        let [rx, ry] = positive_size(ellipse.radii[0], ellipse.radii[1])?;
        self.number_attributes(
            "<ellipse",
            &[
                (r#" cx=""#, cx),
                (r#"" cy=""#, cy),
                (r#"" rx=""#, rx),
                (r#"" ry=""#, ry),
            ],
        )?;
        self.paint(ellipse.paint, attributes)?;
        self.write_str("/>")
    }

    fn polygon(
        &mut self,
        polygon: ScenePolygon<'_>,
        attributes: &GroupAttributes<'_>,
    ) -> Result<()> {
        self.meter.charge_emit_work(polygon.points.len())?;
        if polygon.points.len() < 3 {
            return Err(invalid("polygon needs at least three points"));
        }
        self.write_str(r#"<polygon points=""#)?;
        let [dx, dy] = polygon.offset;
        for (index, &[point_x, point_y]) in polygon.points.iter().enumerate() {
            if index.is_multiple_of(64) {
                self.out.observe_operation()?;
            }
            let [translated_x, translated_y] = point([point_x + dx, point_y + dy])?;
            if index != 0 {
                self.write_str(" ")?;
            }
            self.number(translated_x)?;
            self.write_str(",")?;
            self.number(translated_y)?;
        }
        self.write_str(r#"""#)?;
        self.paint(polygon.paint, attributes)?;
        self.write_str("/>")
    }

    fn path(
        &mut self,
        path: ScenePath<'_>,
        window_id: Option<WindowRef>,
        marker_carrier: bool,
        attributes: &GroupAttributes<'_>,
    ) -> Result<()> {
        self.path_open(path.commands)?;
        if marker_carrier {
            self.write_str(r#" fill="none" stroke="none" aria-hidden="true""#)?;
            if let Some(stroke) = path.paint.stroke {
                let width = canonical_number(stroke.width);
                self.write_str(r#" stroke-width=""#)?;
                self.number(width)?;
                self.write_str(r#"""#)?;
            }
        } else {
            self.paint(path.paint, attributes)?;
            if path.paint.stroke.is_none()
                && (path.start_marker.is_some() || path.end_marker.is_some())
                && attributes.width.shared().is_some_and(|width| width != 1.0)
            {
                // Even a stroke-free path can scale its markers by stroke width.
                self.write_str(r#" stroke-width="1""#)?;
            }
        }
        self.markers([path.start_marker, path.end_marker], attributes.markers)?;
        if let Some(WindowRef {
            group,
            item,
            has_mask,
        }) = window_id
        {
            let scope = self.scope;
            self.emit(format_args!(
                r##" clip-path="url(#{scope}-scene-window-{group}-{item})""##
            ))?;
            if has_mask {
                self.emit(format_args!(
                    r##" mask="url(#{scope}-scene-circles-{group}-{item})""##
                ))?;
            }
        }
        self.write_str("/>")
    }

    fn markers(
        &mut self,
        markers: [Option<SceneMarkerRef>; 2],
        inherited: [Option<SceneMarkerRef>; 2],
    ) -> Result<()> {
        let scope = self.scope;
        for ((prefix, reference), inherited) in
            [r##" marker-start="url(#"##, r##" marker-end="url(#"##]
                .into_iter()
                .zip(markers)
                .zip(inherited)
        {
            if reference != inherited
                && let Some(SceneMarkerRef(index)) = reference
            {
                if index >= self.marker_count {
                    return Err(invalid("path refers to an absent marker"));
                }
                self.write_str(prefix)?;
                self.write_svg_id(scope)?;
                self.write_str("-scene-marker-")?;
                self.write_usize(index)?;
                self.write_str(r#")""#)?;
            }
        }
        Ok(())
    }

    fn windowed_path(
        &mut self,
        path: ScenePath<'_>,
        window: SceneClipWindow<'_>,
        id: WindowRef,
    ) -> Result<()> {
        let WindowRef {
            group,
            item,
            has_mask,
        } = id;
        let scope = self.scope;
        self.elements(3 + usize::from(window.separate_markers))?;
        self.meter
            .charge_emit_work(window.cutouts.len().saturating_mul(5).saturating_add(5))?;
        crate::svg_output::cutout::write_defs(
            &mut self.out,
            format_args!("{scope}-scene-window-{group}-{item}"),
            window.frame,
            0.0,
            window.cutouts,
            self.meter,
        )?;
        if has_mask {
            let frame = crate::svg_output::cutout::clip_frame(window.frame, 0.0, window.cutouts)?;
            let frame = RectAttributes(SceneBox {
                x: frame.x0,
                y: frame.y0,
                width: frame.width(),
                height: frame.height(),
            });
            self.elements(3_usize.saturating_add(window.circle_cutouts.len()))?;
            self.emit(format_args!(
                r#"<defs><mask id="{scope}-scene-circles-{group}-{item}" maskUnits="userSpaceOnUse" {frame}><rect {frame} fill="white"/>"#
            ))?;
            for circle in window.circle_cutouts {
                self.meter.charge_emit_work(1)?;
                let [cx, cy] = point(circle.center)?;
                let radius = positive(circle.radius)?;
                self.emit(format_args!(
                    r#"<circle cx="{cx}" cy="{cy}" r="{radius}" fill="black"/>"#
                ))?;
            }
            self.write_str("</mask></defs>")?;
        }
        self.path_with_window(
            path,
            Some(id),
            window.separate_markers,
            &GroupAttributes::default(),
        )
    }

    fn path_with_window(
        &mut self,
        mut path: ScenePath<'_>,
        id: Option<WindowRef>,
        separate_markers: bool,
        attributes: &GroupAttributes<'_>,
    ) -> Result<()> {
        let carrier = separate_markers.then_some(path);
        if carrier.is_some() {
            path.start_marker = None;
            path.end_marker = None;
        }
        self.path(path, id, false, attributes)?;
        if let Some(carrier) = carrier {
            self.path(carrier, None, true, attributes)?;
        }
        Ok(())
    }

    fn edge_overlays(
        &mut self,
        path: ScenePath<'_>,
        id: Option<WindowRef>,
        separate_markers: bool,
        clips: &[Option<SceneSurfaceClip>],
        layers: &[SceneEdgeLayer],
        attributes: &GroupAttributes<'_>,
    ) -> Result<()> {
        let scope = self.scope;
        for layer in layers {
            let clip = layer.clip;
            if clips.get(clip).is_none_or(Option::is_none) {
                return Err(invalid("edge layer refers to an absent surface clip"));
            }
            let mut path = path;
            let Some(stroke) = &mut path.paint.stroke else {
                return Err(invalid("edge layers require a stroke"));
            };
            stroke.color = layer.color;
            path.start_marker = layer.start_marker;
            path.end_marker = layer.end_marker;
            self.elements(2 + usize::from(separate_markers))?;
            self.emit(format_args!(
                r##"<g aria-hidden="true" pointer-events="none" clip-path="url(#{scope}-scene-surface-{clip})">"##
            ))?;
            self.path_with_window(path, id, separate_markers, attributes)?;
            self.write_str("</g>")?;
        }
        Ok(())
    }

    fn marker(&mut self, index: usize, marker: SceneMarker<'_>) -> Result<()> {
        self.elements(2_usize.saturating_add(marker.extra_parts.len()))?;
        let scope = self.scope;
        let [width, height] = positive_size(marker.width, marker.height)?;
        let [reference_x, reference_y] = point(marker.reference)?;
        let units = match marker.units {
            SceneMarkerUnits::UserSpaceOnUse => "userSpaceOnUse",
            SceneMarkerUnits::StrokeWidth => "strokeWidth",
        };
        self.emit(format_args!(
            r#"<marker id="{scope}-scene-marker-{index}" markerWidth="{width}" markerHeight="{height}" refX="{reference_x}" refY="{reference_y}" markerUnits="{units}""#
        ))?;
        match marker.orient {
            SceneMarkerOrient::Auto => self.write_str(r#" orient="auto""#)?,
            SceneMarkerOrient::AutoStartReverse => {
                self.write_str(r#" orient="auto-start-reverse""#)?;
            }
            SceneMarkerOrient::Angle(degrees) => {
                let degrees = finite(degrees)?;
                self.emit(format_args!(r#" orient="{degrees}""#))?;
            }
        }
        if let Some(view_box) = marker.view_box {
            let view_box = ViewBox::new(view_box)?;
            self.emit(format_args!(r#" viewBox="{view_box}""#))?;
        }
        if marker.overflow_visible.unwrap_or(marker.round_stroke) {
            self.write_str(r#" overflow="visible""#)?;
        }
        self.write_str(">")?;
        for (commands, mut paint) in std::iter::once((marker.commands, marker.paint)).chain(
            marker
                .extra_parts
                .iter()
                .map(|part| (part.commands, part.paint)),
        ) {
            self.path_open(commands)?;
            if marker.round_stroke
                && let Some(stroke) = &mut paint.stroke
            {
                stroke.line_cap = SceneLineCap::Round;
                stroke.line_join = SceneLineJoin::Round;
            }
            self.paint(paint, &GroupAttributes::default())?;
            if marker.round_stroke && paint.stroke.is_none() {
                self.emit(format_args!(
                    r#" stroke-linecap="round" stroke-linejoin="round""#
                ))?;
            }
            self.write_str("/>")?;
        }
        self.write_str("</marker>")
    }

    fn path_open(&mut self, commands: &[ScenePathCommand]) -> Result<()> {
        self.meter.charge_emit_work(commands.len())?;
        if !matches!(commands.first(), Some(ScenePathCommand::MoveTo(_))) {
            return Err(invalid("path must start with MoveTo"));
        }
        self.write_str(r#"<path d=""#)?;
        let mut pen = [0.0; 2];
        let mut subpath = pen;
        for (index, command) in commands.iter().enumerate() {
            if index.is_multiple_of(64) {
                self.out.observe_operation()?;
            }
            match *command {
                ScenePathCommand::MoveTo(position) => {
                    let [x, y] = point(position)?;
                    self.path_operands("M", &[x, y])?;
                    subpath = position;
                    pen = position;
                }
                ScenePathCommand::LineTo(position) => {
                    let [x, y] = point(position)?;
                    if position[1] == pen[1] {
                        self.path_operands("H", &[x])?;
                    } else if position[0] == pen[0] {
                        self.path_operands("V", &[y])?;
                    } else {
                        self.path_operands("L", &[x, y])?;
                    }
                    pen = position;
                }
                ScenePathCommand::QuadTo { control, end } => {
                    let [cx, cy] = point(control)?;
                    let [end_x, end_y] = point(end)?;
                    self.path_operands("Q", &[cx, cy, end_x, end_y])?;
                    pen = end;
                }
                ScenePathCommand::CubicTo {
                    control1,
                    control2,
                    end,
                } => {
                    let [x1, y1] = point(control1)?;
                    let [x2, y2] = point(control2)?;
                    let [x, y] = point(end)?;
                    self.path_operands("C", &[x1, y1, x2, y2, x, y])?;
                    pen = end;
                }
                ScenePathCommand::ArcTo {
                    radii: [rx, ry],
                    x_axis_rotation_deg,
                    large_arc,
                    clockwise,
                    end,
                } => {
                    nonnegative(rx)?;
                    nonnegative(ry)?;
                    let [rx, ry] = [rx, ry].map(canonical_number);
                    let rotation = finite(x_axis_rotation_deg)?;
                    let [end_x, end_y] = point(end)?;
                    self.write_str("A")?;
                    self.number(rx)?;
                    self.write_str(" ")?;
                    self.number(ry)?;
                    self.path_operand(rotation)?;
                    self.write_str(match (large_arc, clockwise) {
                        (false, false) => " 0 0",
                        (false, true) => " 0 1",
                        (true, false) => " 1 0",
                        (true, true) => " 1 1",
                    })?;
                    self.path_operand(end_x)?;
                    self.path_operand(end_y)?;
                    pen = end;
                }
                ScenePathCommand::Close => {
                    self.write_str("Z")?;
                    pen = subpath;
                }
            }
        }
        self.write_str(r#"""#)
    }

    fn paint(&mut self, paint: ScenePaint, attributes: &GroupAttributes<'_>) -> Result<()> {
        self.fill(paint.fill, attributes.fill.shared())?;
        if let Some(stroke) = paint.stroke {
            nonnegative(stroke.width)?;
            self.inherited_color("stroke", stroke.color, attributes.stroke.shared().flatten())?;
            if attributes.width.shared() != Some(stroke.width) {
                let width = canonical_number(stroke.width);
                self.write_str(r#" stroke-width=""#)?;
                self.number(width)?;
                self.write_str(r#"""#)?;
            }
            if let Some([on, off]) = stroke.dash {
                nonnegative(on)?;
                nonnegative(off)?;
                let [on, off] = [on, off].map(canonical_number);
                self.write_str(r#" stroke-dasharray=""#)?;
                self.number(on)?;
                self.write_str(" ")?;
                self.number(off)?;
                self.write_str(r#"""#)?;
            }
            if let Some(cap) = match stroke.line_cap {
                SceneLineCap::Butt => None,
                SceneLineCap::Round => Some(r#" stroke-linecap="round""#),
                SceneLineCap::Square => Some(r#" stroke-linecap="square""#),
            } {
                self.write_str(cap)?;
            }
            if let Some(join) = match stroke.line_join {
                SceneLineJoin::Miter => None,
                SceneLineJoin::Round => Some(r#" stroke-linejoin="round""#),
                SceneLineJoin::Bevel => Some(r#" stroke-linejoin="bevel""#),
            } {
                self.write_str(join)?;
            }
        } else if attributes.stroke.shared().flatten().is_some() {
            self.write_str(r#" stroke="none""#)?;
        }
        Ok(())
    }

    fn fill(
        &mut self,
        fill: Option<SceneColor>,
        inherited: Option<Option<SceneColor>>,
    ) -> Result<()> {
        if let Some(fill) = fill {
            self.inherited_color("fill", fill, inherited.flatten())
        } else if inherited != Some(None) {
            self.write_str(r#" fill="none""#)
        } else {
            Ok(())
        }
    }

    fn inherited_color(
        &mut self,
        attribute: &'static str,
        color: SceneColor,
        inherited: Option<SceneColor>,
    ) -> Result<()> {
        let color = checked_color(color)?;
        if inherited.is_none_or(|inherited| {
            [color.red, color.green, color.blue] != [inherited.red, inherited.green, inherited.blue]
        }) {
            self.color_rgb(attribute, color)?;
        }
        self.color_opacity(attribute, color)
    }

    fn color(&mut self, attribute: &'static str, color: SceneColor) -> Result<()> {
        self.color_rgb(attribute, color)?;
        self.color_opacity(attribute, color)
    }

    fn color_rgb(&mut self, attribute: &'static str, color: SceneColor) -> Result<()> {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let rgb = [color.red, color.green, color.blue];
        if rgb.iter().all(|channel| channel.fract() == 0.0) {
            let [red, green, blue] = rgb.map(|channel| channel as u8);
            let hex = [
                b'#',
                HEX[(red >> 4) as usize],
                HEX[(red & 0x0f) as usize],
                HEX[(green >> 4) as usize],
                HEX[(green & 0x0f) as usize],
                HEX[(blue >> 4) as usize],
                HEX[(blue & 0x0f) as usize],
            ];
            let hex = std::str::from_utf8(&hex).expect("hex color is valid UTF-8");
            self.write_str(" ")?;
            self.write_str(attribute)?;
            self.write_str(r#"=""#)?;
            self.write_str(hex)?;
            self.write_str(r#"""#)?;
        } else {
            let [red, green, blue] = rgb.map(canonical_number);
            self.emit(format_args!(r#" {attribute}="rgb({red},{green},{blue})""#))?;
        }
        Ok(())
    }

    fn color_opacity(&mut self, attribute: &'static str, color: SceneColor) -> Result<()> {
        if color.alpha != 1.0 {
            let alpha = canonical_number(color.alpha);
            self.write_str(" ")?;
            self.write_str(attribute)?;
            self.write_str(r#"-opacity=""#)?;
            self.number(alpha)?;
            self.write_str(r#"""#)?;
        }
        Ok(())
    }

    fn text(&mut self, text: SceneText<'_>, attributes: &GroupAttributes<'_>) -> Result<()> {
        let position = TextPosition(Some((point(text.position)?, finite(text.dy)?)));
        self.open_text(
            position,
            text.anchor,
            text.baseline,
            text.style,
            None,
            attributes,
        )?;
        self.text_content(text.text)?;
        self.write_str("</text>")
    }

    fn text_runs(
        &mut self,
        text: SceneTextRuns<'_>,
        attributes: &GroupAttributes<'_>,
    ) -> Result<()> {
        if text.runs.is_empty() {
            return Err(invalid("missing text runs"));
        }
        self.open_text(
            TextPosition(None),
            text.anchor,
            text.baseline,
            text.style,
            text.text_length,
            attributes,
        )?;
        for run in text.runs {
            self.elements(1)?;
            let [left, top] = point(run.position)?;
            let dy = finite(run.dy)?;
            self.number_attributes(
                "<tspan",
                &[(r#" x=""#, left), (r#"" y=""#, top), (r#"" dy=""#, dy)],
            )?;
            self.write_str(">")?;
            self.text_content(run.text)?;
            self.write_str("</tspan>")?;
        }
        self.write_str("</text>")
    }

    fn open_text(
        &mut self,
        position: TextPosition,
        anchor: SceneTextAnchor,
        baseline: SceneTextBaseline,
        text_style: SceneTextStyle<'_>,
        text_length: Option<f64>,
        attributes: &GroupAttributes<'_>,
    ) -> Result<()> {
        let size = positive(text_style.size)?;
        let text_length = text_length.map(positive).transpose()?;
        let baseline_attributes = match baseline {
            SceneTextBaseline::Alphabetic => {
                r#" dominant-baseline="alphabetic" alignment-baseline="alphabetic""#
            }
            SceneTextBaseline::Central => {
                r#" dominant-baseline="central" alignment-baseline="central""#
            }
            SceneTextBaseline::Middle => {
                r#" dominant-baseline="middle" alignment-baseline="middle""#
            }
        };
        if let Some(([left, top], dy)) = position.0 {
            self.number_attributes(
                "<text",
                &[(r#" x=""#, left), (r#"" y=""#, top), (r#"" dy=""#, dy)],
            )?;
        } else {
            self.write_str("<text")?;
        }
        if attributes.anchor.shared() != Some(anchor) {
            self.write_str(r#" text-anchor=""#)?;
            self.write_str(text_anchor_attribute(anchor))?;
            self.write_str(r#"""#)?;
        }
        self.write_str(baseline_attributes)?;
        if attributes
            .families
            .shared()
            .is_none_or(|shared| !font_families_eq(shared.0, text_style.families))
        {
            self.font_families(text_style.families)?;
        }
        if attributes.size.shared() != Some(text_style.size) {
            self.write_str(r#" font-size=""#)?;
            self.number(size)?;
            self.write_str(r#"px""#)?;
        }
        if attributes.style.shared() != Some(text_style.style) {
            self.write_str(r#" font-style=""#)?;
            self.write_str(text_style.style.id())?;
            self.write_str(r#"""#)?;
        }
        if let Some(weight) = text_style.weight
            && attributes.weight() != Some(weight)
        {
            self.font_weight(weight)?;
        }
        if let Some(length) = text_length {
            self.write_str(r#" textLength=""#)?;
            self.number(length)?;
            self.write_str(r#"" lengthAdjust="spacingAndGlyphs""#)?;
        }
        self.paint(
            ScenePaint {
                fill: Some(text_style.fill),
                stroke: None,
            },
            attributes,
        )?;
        self.write_str(">")
    }

    fn font_families(&mut self, families: &[SceneFontFamily<'_>]) -> Result<()> {
        self.write_str(r#" font-family=""#)?;
        let families = cached_font_families_attr(&mut self.cached_font_families, families)?;
        if !self.out.try_write_within_credit(families) && self.out.write_str(families).is_err() {
            return Err(self.output_error());
        }
        self.write_str(r#"""#)
    }

    fn font_weight(&mut self, weight: u16) -> Result<()> {
        if !(1..=1000).contains(&weight) {
            return Err(invalid("invalid resolved font weight"));
        }
        self.write_str(r#" font-weight=""#)?;
        self.write_usize(usize::from(weight))?;
        self.write_str(r#"""#)
    }
}

fn cached_font_families_attr<'c>(
    cache: &'c mut Option<CachedFontFamilies>,
    families: &[SceneFontFamily<'_>],
) -> Result<&'c str> {
    let hit = cache
        .as_ref()
        .is_some_and(|cached| cached.matches(families));
    if !hit {
        validate_font_families(families)?;
        let validated = FontFamilies(families);
        let mut escaped_attr = String::new();
        write!(&mut escaped_attr, "{}", escape_attr_display(validated))
            .map_err(|_| invalid("formatting font stack failed"))?;
        *cache = Some(CachedFontFamilies {
            families: families
                .iter()
                .copied()
                .map(CachedFontFamily::from_scene)
                .collect(),
            escaped_attr,
        });
    }
    Ok(cache
        .as_ref()
        .expect("font family cache populated")
        .escaped_attr
        .as_str())
}

struct TextPosition(Option<([CanonicalNumber; 2], CanonicalNumber)>);

struct ViewBox([CanonicalNumber; 4]);

impl ViewBox {
    fn new(bounds: SceneBox) -> Result<Self> {
        validate_box(bounds)?;
        let [width, height] = positive_size(bounds.width, bounds.height)?;
        Ok(Self([finite(bounds.x)?, finite(bounds.y)?, width, height]))
    }
}

impl fmt::Display for ViewBox {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [x, y, width, height] = self.0;
        write!(out, "{x} {y} {width} {height}")
    }
}

struct RectAttributes(SceneBox);

impl fmt::Display for RectAttributes {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let SceneBox {
            x,
            y,
            width,
            height,
        } = self.0;
        let [x, y, width, height] = [x, y, width, height].map(canonical_number);
        write!(out, r#"x="{x}" y="{y}" width="{width}" height="{height}""#)
    }
}

struct FontFamilies<'a>(&'a [SceneFontFamily<'a>]);

impl fmt::Display for FontFamilies<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, family) in self.0.iter().enumerate() {
            if index > 0 {
                out.write_str(", ")?;
            }
            match family {
                SceneFontFamily::Generic(family) => out.write_str(family.id())?,
                SceneFontFamily::Named(name) => crate::text::serialize_font_family_name(name, out)?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint_scene::tests::{scene, scope, with_sequence_paint};
    use crate::resources::{RenderResourcePolicy, ResourceLimitId, ResourceLimitPhase};
    use merman_model::OperationControl;

    #[test]
    fn compact_scene_admits_exact_bytes_and_keeps_the_first_terminal() {
        with_sequence_paint(|scene| {
            let policy = RenderResourcePolicy::unbounded_for_trusted_input();
            let golden_meter = OperationWorkMeter::new(policy);
            let golden = write_svg(scene, scope(), &golden_meter).unwrap();
            let exact_meter = OperationWorkMeter::new(
                policy
                    .with_limit(ResourceLimitId::MaxSvgBytes, golden.len())
                    .unwrap(),
            );
            assert_eq!(write_svg(scene, scope(), &exact_meter).unwrap(), golden);
            assert_eq!(exact_meter.projected_svg_bytes(), 0);

            let control = OperationControl::new();
            let short_meter = OperationWorkMeter::new_with_control(
                policy
                    .with_limit(ResourceLimitId::MaxSvgBytes, golden.len() - 1)
                    .unwrap(),
                control.clone(),
            );
            let mut writer = SceneSvgWriter::new(scope(), &short_meter, scene.markers.len());
            writer.out.observe_operation().unwrap();
            let Err(Error::ResourceLimitExceeded(first)) =
                writer.root(scene, SceneEdgeLayers::default())
            else {
                panic!("expected the SVG byte ceiling");
            };
            assert_eq!(first.phase, ResourceLimitPhase::SvgOutput);
            assert_eq!(first.limit, "max_svg_bytes");
            assert_eq!((first.actual, first.max), (golden.len(), golden.len() - 1));
            control.cancel();
            assert!(matches!(
                writer.out.finish(),
                Err(Error::ResourceLimitExceeded(error)) if error == first
            ));
        });
    }

    #[test]
    fn compact_scene_observes_cancellation_before_validation_and_inside_a_path() {
        let control = OperationControl::new();
        control.cancel();
        let policy = RenderResourcePolicy::unbounded_for_trusted_input();
        let meter = OperationWorkMeter::new_with_control(policy, control);
        let mut invalid_view = scene(&[], &[]);
        invalid_view.viewport.view_box.width = f64::NAN;
        assert!(matches!(
            write_svg(&invalid_view, scope(), &meter),
            Err(Error::Cancelled(error)) if error.phase == OperationPhase::Emit
        ));
        assert_eq!(meter.used(), 0);

        let control = OperationControl::new();
        let meter = OperationWorkMeter::new_with_control(policy, control.clone());
        let mut writer = SceneSvgWriter::new(scope(), &meter, 0);
        writer.emit(format_args!("<svg>")).unwrap();
        let mut commands = [ScenePathCommand::LineTo([1.0, 1.0]); 130];
        commands[0] = ScenePathCommand::MoveTo([0.0, 0.0]);
        control.cancel_after_checkpoints(2);
        assert!(matches!(
            writer.path_open(&commands),
            Err(Error::Cancelled(error)) if error.phase == OperationPhase::Emit
        ));
        assert_eq!(writer.out.as_str().matches(['L', 'H']).count(), 63);
    }
}
