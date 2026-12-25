//! DrawListBin v1. All fields are little endian. Directory kinds are one-based in
//! the order below. Variable tables start with count + 1 byte offsets relative
//! to the end of the offset array. Ranges partition their target in paint order.
//! Marker slots in ROOT preserve public indices even for identical definitions.

use super::*;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// Wire version, independent of the DrawList JSON schema.
pub const DRAW_LIST_BINARY_VERSION: u16 = 1;

const NONE: u32 = u32::MAX;
const ROOT: usize = 0;
const STRINGS: usize = 1;
const COLORS: usize = 2;
const PAINTS: usize = 3;
const STYLES: usize = 4;
const EFFECTS: usize = 5;
const CLIPS: usize = 6;
const MARKERS: usize = 7;
const GROUPS: usize = 8;
const ITEMS: usize = 9;
const COMMANDS: usize = 10;
const GEOMETRY: usize = 11;
const RUNS: usize = 12;
const EDGES: usize = 13;
const SECTIONS: usize = 14;
const PREFIX: usize = 32 + 16 * SECTIONS;
// Zero denotes an offset table. ROOT is a single, directly addressed record.
const STRIDES: [usize; SECTIONS] = [1, 0, 32, 40, 0, 0, 0, 0, 32, 0, 8, 8, 28, 0];
const ARITY: [usize; 6] = [2, 2, 4, 6, 5, 0];
const FX_K: u64 = 0x517c_c1b7_2722_0a95;

#[inline]
fn fx_hash_word(hash: u64, word: u64) -> u64 {
    (hash.rotate_left(5) ^ word).wrapping_mul(FX_K)
}

#[inline]
fn fx_hash_bytes(mut bytes: &[u8]) -> u64 {
    let mut hash = 0_u64;
    while bytes.len() >= 8 {
        let word = u64::from_le_bytes(bytes[..8].try_into().unwrap());
        hash = fx_hash_word(hash, word);
        bytes = &bytes[8..];
    }
    if bytes.len() >= 4 {
        let word = u64::from(u32::from_le_bytes(bytes[..4].try_into().unwrap()));
        hash = fx_hash_word(hash, word);
        bytes = &bytes[4..];
    }
    if bytes.len() >= 2 {
        let word = u64::from(u16::from_le_bytes(bytes[..2].try_into().unwrap()));
        hash = fx_hash_word(hash, word);
        bytes = &bytes[2..];
    }
    if let Some(&last) = bytes.first() {
        hash = fx_hash_word(hash, u64::from(last));
    }
    hash ^ (hash >> 32)
}

#[derive(Default)]
struct FxHasher(u64);

impl Hasher for FxHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 32)
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        self.0 = fx_hash_word(self.0, fx_hash_bytes(bytes));
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.0 = fx_hash_word(self.0, i as u64);
    }
}

type FxBuildHasher = BuildHasherDefault<FxHasher>;

#[cfg(any(test, feature = "draw-list-decode"))]
fn malformed() -> Error {
    invalid("invalid DrawListBin v1 record")
}

fn size_error() -> Error {
    invalid("DrawListBin exceeds its address space")
}

fn word(value: usize) -> Result<u32> {
    u32::try_from(value).map_err(|_| size_error())
}

fn index(value: Option<usize>) -> Result<u32> {
    match value {
        None => Ok(NONE),
        Some(id) if id < NONE as usize => Ok(id as u32),
        Some(_) => Err(size_error()),
    }
}

fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or_else(size_error)
}

fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b).ok_or_else(size_error)
}

fn aligned(n: usize) -> Result<usize> {
    Ok(add(n, 7)? & !7)
}

/// Encodes a [`PaintScene`] directly as DrawListBin v1 under the operation's
/// `max_layout_json_bytes` ceiling.
///
/// When [`DrawListOptions::expand_markers`] is `false`, this streams straight from the borrowed
/// [`PaintScene`] into MDLB without materializing an intermediate owned [`DrawList`], producing
/// byte-identical output to `DrawList::from_paint_scene_with_options(...).to_binary_bounded(...)`.
pub fn encode_paint_scene_binary(
    family: &str,
    scene: &PaintScene<'_>,
    layers: SceneEdgeLayers<'_>,
    options: &DrawListOptions,
    meter: &OperationWorkMeter,
) -> Result<Vec<u8>> {
    if options.expand_markers {
        return DrawList::from_paint_scene_with_options(
            family,
            scene,
            layers,
            &DrawListOptions {
                expand_markers: false,
            },
            meter,
        )?
        .into_expanded_markers_for_binary(meter)?
        .to_binary_bounded(meter);
    }
    Encoder::new(meter)?.encode_paint_scene(family, scene, layers)
}

impl DrawList {
    /// Encodes a trusted drawing as DrawListBin v1.
    pub fn to_binary(&self) -> Result<Vec<u8>> {
        self.to_binary_bounded(&OperationWorkMeter::new(
            crate::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        ))
    }

    /// Encodes DrawListBin v1 under the operation's max_layout_json_bytes ceiling.
    /// Admission includes the directory, all offset tables and final padding.
    pub fn to_binary_bounded(&self, meter: &OperationWorkMeter) -> Result<Vec<u8>> {
        Encoder::new(meter)?.encode(&self.0)
    }

    /// Encodes a [`PaintScene`] directly as DrawListBin v1 under the operation's
    /// `max_layout_json_bytes` ceiling, bypassing owned [`DrawList`] materialization when
    /// `options.expand_markers` is `false`.
    pub fn encode_paint_scene_binary(
        family: &str,
        scene: &PaintScene<'_>,
        layers: SceneEdgeLayers<'_>,
        options: &DrawListOptions,
        meter: &OperationWorkMeter,
    ) -> Result<Vec<u8>> {
        encode_paint_scene_binary(family, scene, layers, options, meter)
    }

    /// Reloads a drawing with the default [materialization limit](DEFAULT_MATERIALIZATION_BYTES).
    #[cfg(any(test, feature = "draw-list-decode"))]
    pub fn from_binary(bytes: &[u8]) -> Result<Self> {
        decode_draw_list_binary(bytes)
    }

    /// Overrides the estimated expanded byte limit, including repeated interned resources.
    #[cfg(any(test, feature = "draw-list-decode"))]
    pub fn from_binary_with_limit(bytes: &[u8], max_materialized_bytes: usize) -> Result<Self> {
        decode_draw_list_binary_with_limit(bytes, max_materialized_bytes)
    }
}

#[derive(Default)]
struct Record(Vec<u8>);

impl Record {
    #[inline]
    fn clear(&mut self) {
        self.0.clear();
    }

    #[inline]
    fn words(&mut self, fields: &[u32]) {
        for field in fields {
            self.0.extend_from_slice(&field.to_le_bytes());
        }
    }

    #[inline]
    fn numbers(&mut self, values: &[f64]) {
        for value in values {
            self.0.extend_from_slice(&value.to_le_bytes());
        }
    }

    #[inline]
    fn bounds(&mut self, b: DrawBox) {
        self.numbers(&[b.x, b.y, b.width, b.height]);
    }
}

struct StackBuf<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> StackBuf<N> {
    #[inline]
    const fn new() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }

    #[inline]
    fn words(&mut self, fields: &[u32]) {
        for &field in fields {
            self.bytes[self.len..self.len + 4].copy_from_slice(&field.to_le_bytes());
            self.len += 4;
        }
    }

    #[inline]
    fn numbers(&mut self, values: &[f64]) {
        for &value in values {
            self.bytes[self.len..self.len + 8].copy_from_slice(&value.to_le_bytes());
            self.len += 8;
        }
    }

    #[inline]
    fn bounds(&mut self, b: DrawBox) {
        self.numbers(&[b.x, b.y, b.width, b.height]);
    }

    #[inline]
    fn transform(&mut self, t: DrawGroupTransform) {
        self.numbers(&t.columns[0]);
        self.numbers(&t.columns[1]);
        self.numbers(&t.translation);
    }

    #[inline]
    fn zero_pad_to(&mut self, target: usize) {
        debug_assert!(target <= N && target >= self.len);
        self.len = target;
    }

    #[inline]
    fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

#[derive(Clone, Copy, Default)]
struct InternSlot {
    hash: u32,
    id_plus_one: u32,
}

#[derive(Default)]
struct InternIndex {
    slots: Vec<InternSlot>,
    len: usize,
}

#[derive(Default)]
struct Section {
    offsets: Vec<u8>,
    data: Vec<u8>,
    count: u32,
    index: InternIndex,
}

impl Section {
    #[inline]
    fn record_slice(&self, id: u32, stride: usize) -> &[u8] {
        if stride != 0 {
            let start = id as usize * stride;
            &self.data[start..start + stride]
        } else {
            let off_pos = id as usize * 4;
            let start =
                u32::from_le_bytes(self.offsets[off_pos..off_pos + 4].try_into().unwrap()) as usize;
            let end = u32::from_le_bytes(self.offsets[off_pos + 4..off_pos + 8].try_into().unwrap())
                as usize;
            &self.data[start..end]
        }
    }

    #[inline]
    fn find(&self, needle: &[u8], stride: usize, hash: u64) -> Option<u32> {
        let slots = &self.index.slots;
        if slots.is_empty() {
            return None;
        }
        let mask = slots.len() - 1;
        let hash32 = hash as u32;
        let mut pos = (hash as usize) & mask;
        loop {
            let slot = slots[pos];
            if slot.id_plus_one == 0 {
                return None;
            }
            if slot.hash == hash32 && self.record_slice(slot.id_plus_one - 1, stride) == needle {
                return Some(slot.id_plus_one - 1);
            }
            pos = (pos + 1) & mask;
        }
    }

    fn insert_id(&mut self, id: u32, stride: usize, hash: u64) {
        if self.index.slots.is_empty() || (self.index.len + 1) * 10 >= self.index.slots.len() * 7 {
            let new_cap = if self.index.slots.is_empty() {
                16
            } else {
                self.index.slots.len() * 2
            };
            let mut new_slots = vec![InternSlot::default(); new_cap];
            let mask = new_cap - 1;
            for old in &self.index.slots {
                if old.id_plus_one == 0 {
                    continue;
                }
                let existing_id = old.id_plus_one - 1;
                let existing_hash = fx_hash_bytes(self.record_slice(existing_id, stride));
                let mut pos = (existing_hash as usize) & mask;
                while new_slots[pos].id_plus_one != 0 {
                    pos = (pos + 1) & mask;
                }
                new_slots[pos] = InternSlot {
                    hash: existing_hash as u32,
                    id_plus_one: old.id_plus_one,
                };
            }
            self.index.slots = new_slots;
        }
        let mask = self.index.slots.len() - 1;
        let mut pos = (hash as usize) & mask;
        while self.index.slots[pos].id_plus_one != 0 {
            pos = (pos + 1) & mask;
        }
        self.index.slots[pos] = InternSlot {
            hash: hash as u32,
            id_plus_one: id + 1,
        };
        self.index.len += 1;
    }
}

#[derive(Clone, Copy)]
struct CachedSceneStyle {
    families_ptr: usize,
    families_len: usize,
    size_bits: u64,
    weight: Option<u16>,
    style: FontStyle,
    fill_bits: [u64; 4],
    id: u32,
    work_units: usize,
}

impl CachedSceneStyle {
    #[inline]
    fn matches(&self, candidate: SceneTextStyle<'_>) -> bool {
        self.families_ptr == candidate.families.as_ptr() as usize
            && self.families_len == candidate.families.len()
            && self.size_bits == candidate.size.to_bits()
            && self.weight == candidate.weight
            && self.style == candidate.style
            && self.fill_bits
                == [
                    candidate.fill.red.to_bits(),
                    candidate.fill.green.to_bits(),
                    candidate.fill.blue.to_bits(),
                    candidate.fill.alpha.to_bits(),
                ]
    }
}

struct Encoder<'a> {
    meter: &'a OperationWorkMeter,
    sections: [Section; SECTIONS],
    marker_keys: HashMap<Vec<u8>, u32, FxBuildHasher>,
    scratch_buf: Record,
    text_scratch: String,
    used: usize,
}

impl<'a> Encoder<'a> {
    fn new(meter: &'a OperationWorkMeter) -> Result<Self> {
        meter.checkpoint(OperationPhase::Emit)?;
        let mut writer = Self {
            meter,
            sections: Default::default(),
            marker_keys: HashMap::with_hasher(FxBuildHasher::default()),
            scratch_buf: Record::default(),
            text_scratch: String::new(),
            used: PREFIX,
        };
        for (section, stride) in writer.sections.iter_mut().zip(STRIDES) {
            if stride == 0 {
                section.offsets.extend_from_slice(&0_u32.to_le_bytes());
                writer.used = add(writer.used, 4)?;
            }
        }
        meter.preflight_layout_json_bytes(0, writer.used)?;
        Ok(writer)
    }

    // Check variable-sized scratch records before allocating. An intern hit may
    // already be counted in used, so check its individual size here.
    fn scratch(&self, size: usize) -> Result<()> {
        self.meter.preflight_layout_json_bytes(0, size)?;
        word(size)?;
        isize::try_from(size).map_err(|_| size_error())?;
        Ok(())
    }

    #[inline]
    fn push(&mut self, kind: usize, bytes: &[u8]) -> Result<u32> {
        let additional = add(bytes.len(), if STRIDES[kind] == 0 { 4 } else { 0 })?;
        self.meter
            .preflight_layout_json_bytes(self.used, additional)?;
        let next = add(self.used, additional)?;
        word(next)?;
        isize::try_from(next).map_err(|_| size_error())?;
        // Charge contiguous 64-byte blocks, independent of record boundaries.
        if next / 64 != self.used / 64 {
            self.meter.charge_emit_work(next / 64 - self.used / 64)?;
        }
        self.used = next;
        let section = &mut self.sections[kind];
        let id = section.count;
        section.count = id.checked_add(1).ok_or_else(size_error)?;
        section.data.extend_from_slice(bytes);
        if STRIDES[kind] == 0 {
            section
                .offsets
                .extend_from_slice(&word(section.data.len())?.to_le_bytes());
        }
        Ok(id)
    }

    #[inline]
    fn intern_bytes(&mut self, kind: usize, bytes: &[u8]) -> Result<u32> {
        let stride = STRIDES[kind];
        let hash = fx_hash_bytes(bytes);
        if let Some(id) = self.sections[kind].find(bytes, stride, hash) {
            return Ok(id);
        }
        let id = self.push(kind, bytes)?;
        self.sections[kind].insert_id(id, stride, hash);
        Ok(id)
    }

    #[inline]
    fn string(&mut self, value: Option<&str>) -> Result<u32> {
        let Some(value) = value else { return Ok(NONE) };
        self.meter.charge_emit_work(value.len().div_ceil(64))?;
        self.intern_bytes(STRINGS, value.as_bytes())
    }

    fn normalized_scene_string(&mut self, value: Option<&str>) -> Result<u32> {
        let Some(value) = value else { return Ok(NONE) };
        self.meter.charge_emit_work(value.len().div_ceil(64))?;
        if value.is_empty() {
            return self.string(Some(""));
        }
        if value.len() <= 1024
            && value
                .as_bytes()
                .iter()
                .all(|&b| (b >= 0x20 || b == b'\t' || b == b'\n') && b != 0xef)
        {
            self.meter.checkpoint(OperationPhase::Emit)?;
            return self.string(Some(value));
        }
        let mut scratch = std::mem::take(&mut self.text_scratch);
        scratch.clear();
        scratch.reserve(value.len());
        let mut chars = value.chars().peekable();
        let mut index = 0usize;
        while let Some(ch) = chars.next() {
            if index.is_multiple_of(1024) {
                self.meter.checkpoint(OperationPhase::Emit)?;
            }
            index += 1;
            if ch == '\r' {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                scratch.push('\n');
            } else if is_xml_1_0_char(ch) {
                scratch.push(ch);
            }
        }
        let result = self.string(Some(&scratch));
        self.text_scratch = scratch;
        result
    }

    #[inline]
    fn color(&mut self, color: Option<DrawColor>) -> Result<u32> {
        let Some(c) = color else { return Ok(NONE) };
        let mut record = StackBuf::<32>::new();
        record.numbers(&[c.red, c.green, c.blue, c.alpha]);
        self.intern_bytes(COLORS, record.as_slice())
    }

    #[inline]
    fn paint(&mut self, paint: DrawPaint) -> Result<u32> {
        let fill = self.color(paint.fill)?;
        let mut record = StackBuf::<40>::new();
        record.words(&[fill]);
        if let Some(s) = paint.stroke {
            let cap = match s.line_cap {
                DrawLineCap::Butt => 0,
                DrawLineCap::Round => 1,
                DrawLineCap::Square => 2,
            };
            let join = match s.line_join {
                DrawLineJoin::Miter => 0,
                DrawLineJoin::Round => 1,
                DrawLineJoin::Bevel => 2,
            };
            let stroke_color = self.color(Some(s.color))?;
            record.words(&[
                stroke_color,
                cap | (join << 2) | (u32::from(s.dash.is_some()) << 4),
                0,
            ]);
            record.numbers(&[s.width]);
            record.numbers(&s.dash.unwrap_or_default());
        } else {
            record.words(&[NONE]);
            record.zero_pad_to(40);
        }
        self.intern_bytes(PAINTS, record.as_slice())
    }

    fn style<'data>(
        &mut self,
        style: &'data DrawTextStyle,
        last_style: &mut Option<(&'data DrawTextStyle, u32, usize)>,
    ) -> Result<u32> {
        if let Some((cached, id, work)) = *last_style
            && cached == style
        {
            self.meter.charge_emit_work(work)?;
            return Ok(id);
        }
        self.meter.charge_emit_work(style.families.len())?;
        self.scratch(add(24, mul(style.families.len(), 8)?)?)?;
        let fill = self.color(Some(style.fill))?;
        let slant = match style.style {
            DrawFontStyle::Normal => 0,
            DrawFontStyle::Italic => 1,
            DrawFontStyle::Oblique => 2,
        };
        let mut record = std::mem::take(&mut self.scratch_buf);
        record.clear();
        record.words(&[
            fill,
            style.weight.map_or(NONE, u32::from),
            slant,
            word(style.families.len())?,
        ]);
        record.numbers(&[style.size]);
        let mut work_units = style.families.len();
        for (i, family) in style.families.iter().enumerate() {
            validation_checkpoint(Some(self.meter), i)?;
            match family {
                DrawFontFamily::Named(name) => {
                    work_units = work_units.saturating_add(name.len().div_ceil(64));
                    record.words(&[0, self.string(Some(name))?]);
                }
                DrawFontFamily::Generic(name) => {
                    use DrawGenericFontFamily::*;
                    record.words(&[
                        1,
                        match name {
                            Serif => 0,
                            SansSerif => 1,
                            Monospace => 2,
                            Cursive => 3,
                            Fantasy => 4,
                            SystemUi => 5,
                        },
                    ]);
                }
            }
        }
        let result = self.intern_bytes(STYLES, &record.0);
        self.scratch_buf = record;
        let id = result?;
        *last_style = Some((style, id, work_units));
        Ok(id)
    }

    fn scene_style(
        &mut self,
        style: SceneTextStyle<'_>,
        cacheable: bool,
        last_style: &mut Option<CachedSceneStyle>,
    ) -> Result<u32> {
        if cacheable
            && let Some(cached) = *last_style
            && cached.matches(style)
        {
            self.meter.charge_emit_work(cached.work_units)?;
            return Ok(cached.id);
        }
        validate_font_families(style.families)?;
        validate_font_weight(style.weight)?;
        let size = positive_number(style.size)?;
        let fill_color = color(style.fill)?;
        self.meter.charge_emit_work(style.families.len())?;
        self.scratch(add(24, mul(style.families.len(), 8)?)?)?;
        let fill = self.color(Some(fill_color))?;
        let slant = match style.style {
            FontStyle::Normal => 0,
            FontStyle::Italic => 1,
            FontStyle::Oblique => 2,
        };
        let mut record = std::mem::take(&mut self.scratch_buf);
        record.clear();
        record.words(&[
            fill,
            style.weight.map_or(NONE, u32::from),
            slant,
            word(style.families.len())?,
        ]);
        record.numbers(&[size]);
        let mut work_units = style.families.len();
        for (i, family) in style.families.iter().enumerate() {
            validation_checkpoint(Some(self.meter), i)?;
            match family {
                SceneFontFamily::Named(name) => {
                    let name_work = name.len().div_ceil(64);
                    // Preserve both projection and binary string work accounting.
                    self.meter.charge_emit_work(name_work)?;
                    work_units = work_units.saturating_add(name_work.saturating_mul(2));
                    record.words(&[0, self.string(Some(name))?]);
                }
                SceneFontFamily::Generic(name) => {
                    record.words(&[
                        1,
                        match name {
                            GenericFontFamily::Serif => 0,
                            GenericFontFamily::SansSerif => 1,
                            GenericFontFamily::Monospace => 2,
                            GenericFontFamily::Cursive => 3,
                            GenericFontFamily::Fantasy => 4,
                            GenericFontFamily::SystemUi => 5,
                        },
                    ]);
                }
            }
        }
        let result = self.intern_bytes(STYLES, &record.0);
        self.scratch_buf = record;
        let id = result?;
        if cacheable {
            *last_style = Some(CachedSceneStyle {
                families_ptr: style.families.as_ptr() as usize,
                families_len: style.families.len(),
                size_bits: style.size.to_bits(),
                weight: style.weight,
                style: style.style,
                fill_bits: [
                    style.fill.red.to_bits(),
                    style.fill.green.to_bits(),
                    style.fill.blue.to_bits(),
                    style.fill.alpha.to_bits(),
                ],
                id,
                work_units,
            });
        }
        Ok(id)
    }

    fn effects(&mut self, effects: Option<DrawGroupEffects>) -> Result<u32> {
        let Some(e) = effects else { return Ok(NONE) };
        let mut record = StackBuf::<92>::new();
        record.words(&[u32::from(e.transform.is_some())
            | (u32::from(e.opacity.is_some()) << 1)
            | (u32::from(e.clip.is_some()) << 2)]);
        if let Some(transform) = e.transform {
            record.transform(transform);
        }
        if let Some(opacity) = e.opacity {
            record.numbers(&[opacity]);
        }
        if let Some(clip) = e.clip {
            record.bounds(clip);
        }
        self.intern_bytes(EFFECTS, record.as_slice())
    }

    fn clip(&mut self, clip: DrawLocalClip) -> Result<u32> {
        let mut record = StackBuf::<84>::new();
        match clip {
            DrawLocalClip::Rect { bounds, radius } => {
                record.words(&[0]);
                record.bounds(bounds);
                record.numbers(&[radius]);
            }
            DrawLocalClip::TransformedRect { bounds, transform } => {
                record.words(&[1]);
                record.bounds(bounds);
                record.transform(transform);
            }
        }
        self.intern_bytes(CLIPS, record.as_slice())
    }

    fn window(&mut self, window: &DrawClipWindow) -> Result<u32> {
        self.meter
            .charge_emit_work(add(window.cutouts.len(), window.circle_cutouts.len())?)?;
        let rects = mul(window.cutouts.len(), 32)?;
        let circles = mul(window.circle_cutouts.len(), 24)?;
        self.scratch(add(48, add(rects, circles)?)?)?;
        let mut record = std::mem::take(&mut self.scratch_buf);
        record.clear();
        record.words(&[
            2,
            u32::from(window.separate_markers),
            word(window.cutouts.len())?,
            word(window.circle_cutouts.len())?,
        ]);
        for (i, rect) in std::iter::once(&window.frame)
            .chain(&window.cutouts)
            .enumerate()
        {
            validation_checkpoint(Some(self.meter), i)?;
            record.numbers(&rect.min);
            record.numbers(&rect.max);
        }
        for (i, circle) in window.circle_cutouts.iter().enumerate() {
            validation_checkpoint(Some(self.meter), i)?;
            record.numbers(&circle.center);
            record.numbers(&[circle.radius]);
        }
        let result = self.intern_bytes(CLIPS, &record.0);
        self.scratch_buf = record;
        result
    }

    fn scene_window(&mut self, window: SceneClipWindow<'_>) -> Result<u32> {
        let clip_rect = |rect: kurbo::Rect| -> Result<DrawClipRect> {
            Ok(DrawClipRect {
                min: coordinates([rect.x0, rect.y0])?,
                max: coordinates([rect.x1, rect.y1])?,
            })
        };
        clip_rect(window.frame)?;
        let mut frame = window.frame.abs();
        let mut cutouts = Vec::new();
        for &cutout in window.cutouts {
            self.meter.charge_emit_work(1)?;
            let projected = clip_rect(cutout)?;
            if projected.min[0] < projected.max[0] && projected.min[1] < projected.max[1] {
                frame = frame.union(cutout);
                cutouts.push(projected);
            }
        }
        let frame = clip_rect(frame)?;
        validate_clip_rect(frame)?;
        self.meter
            .charge_emit_work(add(cutouts.len(), window.circle_cutouts.len())?)?;
        let rects = mul(cutouts.len(), 32)?;
        let circles = mul(window.circle_cutouts.len(), 24)?;
        self.scratch(add(48, add(rects, circles)?)?)?;
        let mut record = std::mem::take(&mut self.scratch_buf);
        record.clear();
        record.words(&[
            2,
            u32::from(window.separate_markers),
            word(cutouts.len())?,
            word(window.circle_cutouts.len())?,
        ]);
        for (i, rect) in std::iter::once(&frame).chain(&cutouts).enumerate() {
            validation_checkpoint(Some(self.meter), i)?;
            record.numbers(&rect.min);
            record.numbers(&rect.max);
        }
        for (i, circle) in window.circle_cutouts.iter().enumerate() {
            self.meter.charge_emit_work(1)?;
            validation_checkpoint(Some(self.meter), i)?;
            let center = coordinates(circle.center)?;
            let radius = positive_number(circle.radius)?;
            record.numbers(&center);
            record.numbers(&[radius]);
        }
        let result = self.intern_bytes(CLIPS, &record.0);
        self.scratch_buf = record;
        result
    }

    fn commands(&mut self, commands: &[DrawPathCommand]) -> Result<u32> {
        let start = self.sections[COMMANDS].count;
        let cmd_count = word(commands.len())?;
        let mut geo_count = 0usize;
        for &command in commands {
            let arity = match command {
                DrawPathCommand::MoveTo { .. } | DrawPathCommand::LineTo { .. } => 2,
                DrawPathCommand::QuadTo { .. } => 4,
                DrawPathCommand::CubicTo { .. } => 6,
                DrawPathCommand::ArcTo { .. } => 5,
                DrawPathCommand::Close => 0,
            };
            geo_count = add(geo_count, arity)?;
        }
        let geo_count_u32 = word(geo_count)?;
        let cmd_bytes = mul(commands.len(), 8)?;
        let geo_bytes = mul(geo_count, 8)?;
        let additional = add(cmd_bytes, geo_bytes)?;
        self.meter
            .preflight_layout_json_bytes(self.used, additional)?;
        let next = add(self.used, additional)?;
        word(next)?;
        isize::try_from(next).map_err(|_| size_error())?;
        let next_cmd_count = self.sections[COMMANDS]
            .count
            .checked_add(cmd_count)
            .ok_or_else(size_error)?;
        let mut geo_cursor = self.sections[GEOMETRY].count;
        let next_geo_count = geo_cursor
            .checked_add(geo_count_u32)
            .ok_or_else(size_error)?;
        if next / 64 != self.used / 64 {
            self.meter.charge_emit_work(next / 64 - self.used / 64)?;
        }
        self.used = next;
        let [cmd_section, geo_section] = self
            .sections
            .get_disjoint_mut([COMMANDS, GEOMETRY])
            .expect("distinct sections");
        cmd_section.data.reserve(cmd_bytes);
        geo_section.data.reserve(geo_bytes);
        for &command in commands {
            let (tag, numbers) = command_fields(command);
            let arity = ARITY[(tag & 255) as usize];
            cmd_section.data.extend_from_slice(&tag.to_le_bytes());
            cmd_section
                .data
                .extend_from_slice(&geo_cursor.to_le_bytes());
            for &value in &numbers[..arity] {
                geo_section.data.extend_from_slice(&value.to_le_bytes());
            }
            geo_cursor += arity as u32;
        }
        cmd_section.count = next_cmd_count;
        geo_section.count = next_geo_count;
        Ok(start)
    }

    fn scene_commands(&mut self, commands: &[ScenePathCommand]) -> Result<u32> {
        validate_path_start(matches!(
            commands.first(),
            Some(ScenePathCommand::MoveTo(_))
        ))?;
        self.meter.charge_emit_work(commands.len())?;
        let start = self.sections[COMMANDS].count;
        let cmd_count = word(commands.len())?;
        let mut geo_count = 0usize;
        for &command in commands {
            let arity = match command {
                ScenePathCommand::MoveTo(_) | ScenePathCommand::LineTo(_) => 2,
                ScenePathCommand::QuadTo { .. } => 4,
                ScenePathCommand::CubicTo { .. } => 6,
                ScenePathCommand::ArcTo { .. } => 5,
                ScenePathCommand::Close => 0,
            };
            geo_count = add(geo_count, arity)?;
        }
        let geo_count_u32 = word(geo_count)?;
        let cmd_bytes = mul(commands.len(), 8)?;
        let geo_bytes = mul(geo_count, 8)?;
        let additional = add(cmd_bytes, geo_bytes)?;
        self.meter
            .preflight_layout_json_bytes(self.used, additional)?;
        let next = add(self.used, additional)?;
        word(next)?;
        isize::try_from(next).map_err(|_| size_error())?;
        let next_cmd_count = self.sections[COMMANDS]
            .count
            .checked_add(cmd_count)
            .ok_or_else(size_error)?;
        let mut geo_cursor = self.sections[GEOMETRY].count;
        let next_geo_count = geo_cursor
            .checked_add(geo_count_u32)
            .ok_or_else(size_error)?;
        if next / 64 != self.used / 64 {
            self.meter.charge_emit_work(next / 64 - self.used / 64)?;
        }
        self.used = next;
        let [cmd_section, geo_section] = self
            .sections
            .get_disjoint_mut([COMMANDS, GEOMETRY])
            .expect("distinct sections");
        cmd_section.data.reserve(cmd_bytes);
        geo_section.data.reserve(geo_bytes);
        for (i, &command) in commands.iter().enumerate() {
            if i.is_multiple_of(64) {
                self.meter.checkpoint(OperationPhase::Emit)?;
            }
            let (tag, numbers, arity) = scene_command_fields(command)?;
            cmd_section.data.extend_from_slice(&tag.to_le_bytes());
            cmd_section
                .data
                .extend_from_slice(&geo_cursor.to_le_bytes());
            for &value in &numbers[..arity] {
                geo_section.data.extend_from_slice(&value.to_le_bytes());
            }
            geo_cursor += arity as u32;
        }
        cmd_section.count = next_cmd_count;
        geo_section.count = next_geo_count;
        Ok(start)
    }

    fn marker(&mut self, marker: &DrawMarker) -> Result<u32> {
        // Every occurrence builds and hashes the full key, including intern hits.
        self.meter
            .charge_emit_work(add(1, marker.extra_parts.len())?)?;
        self.meter.charge_emit_work(marker.commands.len())?;
        for part in &marker.extra_parts {
            self.meter.charge_emit_work(part.commands.len())?;
        }
        let mut record = Record::default();
        let units = match marker.units {
            DrawMarkerUnits::UserSpaceOnUse => 0,
            DrawMarkerUnits::StrokeWidth => 1,
        };
        let orient = match marker.orient {
            DrawMarkerOrient::Auto => 0,
            DrawMarkerOrient::AutoStartReverse => 1,
            DrawMarkerOrient::Angle(_) => 2,
        };
        let overflow = match marker.overflow_visible {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        };
        let flags = units
            | (orient << 1)
            | (overflow << 3)
            | (u32::from(marker.round_stroke) << 5)
            | (u32::from(marker.view_box.is_some()) << 6);
        record.words(&[flags, 0]);
        record.numbers(&marker.reference);
        record.numbers(&[marker.width, marker.height]);
        if let Some(bounds) = marker.view_box {
            record.bounds(bounds);
        }
        if let DrawMarkerOrient::Angle(angle) = marker.orient {
            record.numbers(&[angle]);
        }
        record.words(&[word(add(1, marker.extra_parts.len())?)?]);
        self.scratch(add(
            record.0.len(),
            mul(add(1, marker.extra_parts.len())?, 8)?,
        )?)?;
        let parts = std::iter::once((marker.paint, &marker.commands)).chain(
            marker
                .extra_parts
                .iter()
                .map(|part| (part.paint, &part.commands)),
        );
        for (i, (paint, commands)) in parts.clone().enumerate() {
            validation_checkpoint(Some(self.meter), i)?;
            record.words(&[self.paint(paint)?, word(commands.len())?]);
        }
        // Compare contours by value, before assigning absolute command offsets.
        let mut key = Record(record.0.clone());
        for (_, commands) in parts.clone() {
            for &command in commands {
                let (tag, values) = command_fields(command);
                let numbers = &values[..ARITY[(tag & 255) as usize]];
                let command_bytes = add(4, mul(numbers.len(), 8)?)?;
                self.scratch(add(key.0.len(), command_bytes)?)?;
                key.words(&[tag]);
                key.numbers(numbers);
            }
        }
        if let Some(&id) = self.marker_keys.get(&key.0) {
            return Ok(id);
        }
        record.0[4..8].copy_from_slice(&self.sections[COMMANDS].count.to_le_bytes());
        for (_, commands) in parts {
            self.commands(commands)?;
        }
        let id = self.push(MARKERS, &record.0)?;
        self.marker_keys.insert(key.0, id);
        Ok(id)
    }

    fn scene_marker(&mut self, marker: SceneMarker<'_>) -> Result<u32> {
        self.meter.charge_emit_work(1)?;
        self.meter
            .charge_emit_work(add(1, marker.extra_parts.len())?)?;
        self.meter.charge_emit_work(marker.commands.len())?;
        for part in marker.extra_parts {
            self.meter.charge_emit_work(1)?;
            self.meter.charge_emit_work(part.commands.len())?;
        }
        let view_box_val = marker.view_box.map(view_box).transpose()?;
        let reference = coordinates(marker.reference)?;
        let width = positive_number(marker.width)?;
        let height = positive_number(marker.height)?;
        let units = match marker.units {
            SceneMarkerUnits::UserSpaceOnUse => 0,
            SceneMarkerUnits::StrokeWidth => 1,
        };
        let (orient, orient_angle) = match marker.orient {
            SceneMarkerOrient::Auto => (0, None),
            SceneMarkerOrient::AutoStartReverse => (1, None),
            SceneMarkerOrient::Angle(degrees) => {
                finite(degrees)?;
                (2, Some(degrees))
            }
        };
        let overflow = match marker.overflow_visible {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        };
        let flags = units
            | (orient << 1)
            | (overflow << 3)
            | (u32::from(marker.round_stroke) << 5)
            | (u32::from(view_box_val.is_some()) << 6);
        let mut record = Record::default();
        record.words(&[flags, 0]);
        record.numbers(&reference);
        record.numbers(&[width, height]);
        if let Some(bounds) = view_box_val {
            record.bounds(bounds);
        }
        if let Some(angle) = orient_angle {
            record.numbers(&[angle]);
        }
        record.words(&[word(add(1, marker.extra_parts.len())?)?]);
        self.scratch(add(
            record.0.len(),
            mul(add(1, marker.extra_parts.len())?, 8)?,
        )?)?;
        let parts = std::iter::once((marker.paint, marker.commands)).chain(
            marker
                .extra_parts
                .iter()
                .map(|part| (part.paint, part.commands)),
        );
        for (i, (part_paint, commands)) in parts.clone().enumerate() {
            validation_checkpoint(Some(self.meter), i)?;
            validate_path_start(matches!(
                commands.first(),
                Some(ScenePathCommand::MoveTo(_))
            ))?;
            let draw_paint = paint(part_paint)?;
            record.words(&[self.paint(draw_paint)?, word(commands.len())?]);
        }
        let mut key = Record(record.0.clone());
        for (_, commands) in parts.clone() {
            for (i, &command) in commands.iter().enumerate() {
                if i.is_multiple_of(64) {
                    self.meter.checkpoint(OperationPhase::Emit)?;
                }
                let (tag, values, arity) = scene_command_fields(command)?;
                let numbers = &values[..arity];
                let command_bytes = add(4, mul(numbers.len(), 8)?)?;
                self.scratch(add(key.0.len(), command_bytes)?)?;
                key.words(&[tag]);
                key.numbers(numbers);
            }
        }
        if let Some(&id) = self.marker_keys.get(&key.0) {
            return Ok(id);
        }
        record.0[4..8].copy_from_slice(&self.sections[COMMANDS].count.to_le_bytes());
        for (_, commands) in parts {
            self.scene_commands(commands)?;
        }
        let id = self.push(MARKERS, &record.0)?;
        self.marker_keys.insert(key.0, id);
        Ok(id)
    }

    #[inline]
    fn run(&mut self, text: &str, position: [f64; 2], dy: f64) -> Result<()> {
        let text_id = self.string(Some(text))?;
        let mut record = StackBuf::<28>::new();
        record.words(&[text_id]);
        record.numbers(&[position[0], position[1], dy]);
        self.push(RUNS, record.as_slice())?;
        Ok(())
    }

    #[inline]
    fn scene_run(&mut self, text: &str, position: [f64; 2], dy: f64) -> Result<()> {
        let pos = coordinates(position)?;
        let dy = number(dy)?;
        let text_id = self.normalized_scene_string(Some(text))?;
        let mut record = StackBuf::<28>::new();
        record.words(&[text_id]);
        record.numbers(&[pos[0], pos[1], dy]);
        self.push(RUNS, record.as_slice())?;
        Ok(())
    }

    fn item<'data>(
        &mut self,
        item: &'data DrawItem,
        last_style: &mut Option<(&'data DrawTextStyle, u32, usize)>,
    ) -> Result<()> {
        match item {
            DrawItem::Rect {
                bounds,
                radius,
                paint,
            } => {
                let paint_id = self.paint(*paint)?;
                let mut r = StackBuf::<48>::new();
                r.words(&[0, paint_id]);
                r.bounds(*bounds);
                r.numbers(&[*radius]);
                self.push(ITEMS, r.as_slice())?;
            }
            DrawItem::Circle {
                center,
                radius,
                paint,
            } => {
                let paint_id = self.paint(*paint)?;
                let mut r = StackBuf::<32>::new();
                r.words(&[1, paint_id]);
                r.numbers(center);
                r.numbers(&[*radius]);
                self.push(ITEMS, r.as_slice())?;
            }
            DrawItem::Ellipse {
                center,
                radii,
                paint,
            } => {
                let paint_id = self.paint(*paint)?;
                let mut r = StackBuf::<40>::new();
                r.words(&[2, paint_id]);
                r.numbers(center);
                r.numbers(radii);
                self.push(ITEMS, r.as_slice())?;
            }
            DrawItem::Polygon { points, paint } => {
                self.scratch(add(8, mul(points.len(), 16)?)?)?;
                let paint_id = self.paint(*paint)?;
                let mut r = std::mem::take(&mut self.scratch_buf);
                r.clear();
                r.words(&[3, paint_id]);
                for (i, point) in points.iter().enumerate() {
                    validation_checkpoint(Some(self.meter), i)?;
                    r.numbers(point);
                }
                let result = self.push(ITEMS, &r.0);
                self.scratch_buf = r;
                result?;
            }
            DrawItem::Path(path) | DrawItem::WindowedPath { path, .. } => {
                let windowed = matches!(item, DrawItem::WindowedPath { .. });
                let paint_id = self.paint(path.paint)?;
                let cmd_start = self.commands(&path.commands)?;
                let cmd_len = word(path.commands.len())?;
                let start_marker = index(path.start_marker)?;
                let end_marker = index(path.end_marker)?;
                let window_id = if let DrawItem::WindowedPath { window, .. } = item {
                    Some(self.window(window)?)
                } else {
                    None
                };
                if path.clips.is_empty() {
                    let mut r = StackBuf::<28>::new();
                    r.words(&[
                        if windowed { 5 } else { 4 },
                        paint_id,
                        cmd_start,
                        cmd_len,
                        start_marker,
                        end_marker,
                    ]);
                    if let Some(window_id) = window_id {
                        r.words(&[window_id]);
                    }
                    self.push(ITEMS, r.as_slice())?;
                } else {
                    self.scratch(add(
                        if windowed { 28 } else { 24 },
                        mul(path.clips.len(), 4)?,
                    )?)?;
                    let mut r = std::mem::take(&mut self.scratch_buf);
                    r.clear();
                    r.words(&[
                        if windowed { 5 } else { 4 },
                        paint_id,
                        cmd_start,
                        cmd_len,
                        start_marker,
                        end_marker,
                    ]);
                    if let Some(window_id) = window_id {
                        r.words(&[window_id]);
                    }
                    for (i, &clip) in path.clips.iter().enumerate() {
                        validation_checkpoint(Some(self.meter), i)?;
                        r.words(&[self.clip(clip)?]);
                    }
                    let result = self.push(ITEMS, &r.0);
                    self.scratch_buf = r;
                    result?;
                }
            }
            DrawItem::Text(_) | DrawItem::TextRuns(_) => {
                let start = self.sections[RUNS].count;
                let (tag, style, anchor, baseline, length, bounds) = if let DrawItem::Text(t) = item
                {
                    self.run(&t.text, t.position, t.dy)?;
                    (6, &t.style, t.anchor, t.baseline, None, t.reserved_bounds)
                } else if let DrawItem::TextRuns(t) = item {
                    for run in &t.runs {
                        self.run(&run.text, run.position, run.dy)?;
                    }
                    (
                        7,
                        &t.style,
                        t.anchor,
                        t.baseline,
                        t.text_length,
                        t.reserved_bounds,
                    )
                } else {
                    unreachable!()
                };
                let style_id = self.style(style, last_style)?;
                let anchor = match anchor {
                    DrawTextAnchor::Start => 0,
                    DrawTextAnchor::Middle => 1,
                    DrawTextAnchor::End => 2,
                };
                let baseline = match baseline {
                    DrawTextBaseline::Alphabetic => 0,
                    DrawTextBaseline::Central => 1,
                    DrawTextBaseline::Middle => 2,
                };
                let flags = anchor
                    | (baseline << 2)
                    | (u32::from(length.is_some()) << 4)
                    | (u32::from(bounds.is_some()) << 5);
                let mut r = StackBuf::<60>::new();
                r.words(&[
                    tag,
                    style_id,
                    start,
                    self.sections[RUNS].count - start,
                    flags,
                ]);
                if let Some(length) = length {
                    r.numbers(&[length]);
                }
                if let Some(bounds) = bounds {
                    r.bounds(bounds);
                }
                self.push(ITEMS, r.as_slice())?;
            }
        }
        Ok(())
    }

    fn scene_positioned_text(
        &mut self,
        text: SceneText<'_>,
        cacheable_style: bool,
        last_style: &mut Option<CachedSceneStyle>,
    ) -> Result<()> {
        let start = self.sections[RUNS].count;
        self.scene_run(text.text, text.position, text.dy)?;
        let style_id = self.scene_style(text.style, cacheable_style, last_style)?;
        let reserved = text.reserved_bounds.map(bounds).transpose()?;
        let anchor_bits = match text.anchor {
            SceneTextAnchor::Start => 0,
            SceneTextAnchor::Middle => 1,
            SceneTextAnchor::End => 2,
        };
        let baseline_bits = match text.baseline {
            SceneTextBaseline::Alphabetic => 0,
            SceneTextBaseline::Central => 1,
            SceneTextBaseline::Middle => 2,
        };
        let flags = anchor_bits | (baseline_bits << 2) | (u32::from(reserved.is_some()) << 5);
        let mut r = StackBuf::<60>::new();
        r.words(&[6, style_id, start, self.sections[RUNS].count - start, flags]);
        if let Some(reserved) = reserved {
            r.bounds(reserved);
        }
        self.push(ITEMS, r.as_slice())?;
        Ok(())
    }

    fn scene_item(
        &mut self,
        item: SceneItem<'_>,
        marker_count: usize,
        last_style: &mut Option<CachedSceneStyle>,
    ) -> Result<()> {
        self.meter.charge_emit_work(1)?;
        match item {
            SceneItem::Rect(rect) | SceneItem::ViewportRect { rect, .. } => {
                let b = bounds(rect.bounds)?;
                let radius = length(rect.radius)?;
                let paint_id = self.paint(paint(rect.paint)?)?;
                let mut r = StackBuf::<48>::new();
                r.words(&[0, paint_id]);
                r.bounds(b);
                r.numbers(&[radius]);
                self.push(ITEMS, r.as_slice())?;
            }
            SceneItem::Circle(circle) => {
                let center = coordinates(circle.center)?;
                let radius = positive_number(circle.radius)?;
                let paint_id = self.paint(paint(circle.paint)?)?;
                let mut r = StackBuf::<32>::new();
                r.words(&[1, paint_id]);
                r.numbers(&center);
                r.numbers(&[radius]);
                self.push(ITEMS, r.as_slice())?;
            }
            SceneItem::Ellipse(ellipse) => {
                let center = coordinates(ellipse.center)?;
                let radii = [
                    positive_number(ellipse.radii[0])?,
                    positive_number(ellipse.radii[1])?,
                ];
                let paint_id = self.paint(paint(ellipse.paint)?)?;
                let mut r = StackBuf::<40>::new();
                r.words(&[2, paint_id]);
                r.numbers(&center);
                r.numbers(&radii);
                self.push(ITEMS, r.as_slice())?;
            }
            SceneItem::Polygon(polygon) => {
                validate_polygon_size(polygon.points.len())?;
                self.meter.charge_emit_work(polygon.points.len())?;
                self.scratch(add(8, mul(polygon.points.len(), 16)?)?)?;
                let paint_id = self.paint(paint(polygon.paint)?)?;
                let [dx, dy] = polygon.offset;
                let mut r = std::mem::take(&mut self.scratch_buf);
                r.clear();
                r.words(&[3, paint_id]);
                for (i, &[left, top]) in polygon.points.iter().enumerate() {
                    validation_checkpoint(Some(self.meter), i)?;
                    let pt = coordinates([left + dx, top + dy])?;
                    r.numbers(&pt);
                }
                let result = self.push(ITEMS, &r.0);
                self.scratch_buf = r;
                result?;
            }
            SceneItem::Path(path) | SceneItem::ViewportPath { path, .. } => {
                let paint_id = self.paint(paint(path.paint)?)?;
                let cmd_start = self.scene_commands(path.commands)?;
                let cmd_len = word(path.commands.len())?;
                let start_marker = index(marker_index(
                    path.start_marker.map(|SceneMarkerRef(i)| i),
                    marker_count,
                )?)?;
                let end_marker = index(marker_index(
                    path.end_marker.map(|SceneMarkerRef(i)| i),
                    marker_count,
                )?)?;
                let mut r = StackBuf::<24>::new();
                r.words(&[4, paint_id, cmd_start, cmd_len, start_marker, end_marker]);
                self.push(ITEMS, r.as_slice())?;
            }
            SceneItem::WindowedPath { path, window } => {
                let paint_id = self.paint(paint(path.paint)?)?;
                let cmd_start = self.scene_commands(path.commands)?;
                let cmd_len = word(path.commands.len())?;
                let start_marker = index(marker_index(
                    path.start_marker.map(|SceneMarkerRef(i)| i),
                    marker_count,
                )?)?;
                let end_marker = index(marker_index(
                    path.end_marker.map(|SceneMarkerRef(i)| i),
                    marker_count,
                )?)?;
                let window_id = self.scene_window(window)?;
                let mut r = StackBuf::<28>::new();
                r.words(&[
                    5,
                    paint_id,
                    cmd_start,
                    cmd_len,
                    start_marker,
                    end_marker,
                    window_id,
                ]);
                self.push(ITEMS, r.as_slice())?;
            }
            SceneItem::Text(text) => {
                self.scene_positioned_text(text, true, last_style)?;
            }
            #[cfg(feature = "lean-text-layout")]
            SceneItem::TextWithFontStack { text, font_family } => {
                with_scene_font_stack(text, font_family, self.meter, |text| {
                    // Temporary font stack Vec must not populate the pointer-based style cache.
                    let mut no_cache = None;
                    self.scene_positioned_text(text, false, &mut no_cache)
                })?;
            }
            SceneItem::TextRuns(text) => {
                validate_text_run_count(text.runs.len())?;
                self.meter.charge_emit_work(text.runs.len())?;
                let start = self.sections[RUNS].count;
                for run in text.runs {
                    self.scene_run(run.text, run.position, run.dy)?;
                }
                let style_id = self.scene_style(text.style, true, last_style)?;
                let text_length = text.text_length.map(positive_number).transpose()?;
                let reserved = text.reserved_bounds.map(bounds).transpose()?;
                let anchor_bits = match text.anchor {
                    SceneTextAnchor::Start => 0,
                    SceneTextAnchor::Middle => 1,
                    SceneTextAnchor::End => 2,
                };
                let baseline_bits = match text.baseline {
                    SceneTextBaseline::Alphabetic => 0,
                    SceneTextBaseline::Central => 1,
                    SceneTextBaseline::Middle => 2,
                };
                let flags = anchor_bits
                    | (baseline_bits << 2)
                    | (u32::from(text_length.is_some()) << 4)
                    | (u32::from(reserved.is_some()) << 5);
                let mut r = StackBuf::<60>::new();
                r.words(&[7, style_id, start, self.sections[RUNS].count - start, flags]);
                if let Some(length) = text_length {
                    r.numbers(&[length]);
                }
                if let Some(reserved) = reserved {
                    r.bounds(reserved);
                }
                self.push(ITEMS, r.as_slice())?;
            }
        }
        Ok(())
    }

    fn encode(mut self, data: &DrawListData) -> Result<Vec<u8>> {
        let mut root = Record::default();
        self.scratch(add(68, mul(data.markers.len(), 4)?)?)?;
        root.words(&[
            self.string(Some(&data.family))?,
            self.string(data.metadata.title.as_deref())?,
            self.string(data.metadata.description.as_deref())?,
            self.color(data.viewport.canvas)?,
        ]);
        root.bounds(data.viewport.view_box);
        root.numbers(&[data.viewport.width, data.viewport.height]);
        root.words(&[word(data.markers.len())?]);
        for marker in &data.markers {
            root.words(&[self.marker(marker)?]);
        }
        self.push(ROOT, &root.0)?;
        let mut last_style = None;
        for group in &data.groups {
            let role = match group.role {
                DrawRole::Depth => 0,
                DrawRole::Node => 1,
                DrawRole::Edge => 2,
                DrawRole::EdgeLabel => 3,
                DrawRole::Cluster => 4,
                DrawRole::Note => 5,
                DrawRole::Activation => 6,
                DrawRole::Annotation => 7,
            };
            let interaction = group.interaction.as_ref();
            let id = self.string(group.id.as_deref())?;
            let effects_id = self.effects(group.effects)?;
            let href = self.string(interaction.and_then(|v| v.href.as_deref()))?;
            let target = self.string(interaction.and_then(|v| v.target.as_deref()))?;
            let tooltip = self.string(interaction.and_then(|v| v.tooltip.as_deref()))?;
            let mut record = StackBuf::<32>::new();
            record.words(&[
                role | (u32::from(interaction.is_some()) << 3),
                id,
                effects_id,
                href,
                target,
                tooltip,
                self.sections[ITEMS].count,
                word(group.items.len())?,
            ]);
            self.push(GROUPS, record.as_slice())?;
            for item in &group.items {
                self.item(item, &mut last_style)?;
            }
        }
        // Row zero is the nullable surface slot table. Subsequent rows include empty paths.
        let mut slots = std::mem::take(&mut self.scratch_buf);
        slots.clear();
        self.scratch(mul(data.edge_layers.clips.len(), 4)?)?;
        for (i, clip) in data.edge_layers.clips.iter().enumerate() {
            validation_checkpoint(Some(self.meter), i)?;
            slots.words(&[match clip {
                Some(c) => self.clip(DrawLocalClip::Rect {
                    bounds: c.bounds,
                    radius: c.radius,
                })?,
                None => NONE,
            }]);
        }
        let res = self.push(EDGES, &slots.0);
        self.scratch_buf = slots;
        res?;
        for row in &data.edge_layers.paths {
            self.scratch(mul(row.len(), 16)?)?;
            let mut record = std::mem::take(&mut self.scratch_buf);
            record.clear();
            for (i, layer) in row.iter().enumerate() {
                validation_checkpoint(Some(self.meter), i)?;
                record.words(&[
                    word(layer.clip)?,
                    self.color(Some(layer.color))?,
                    index(layer.start_marker)?,
                    index(layer.end_marker)?,
                ]);
            }
            let res = self.push(EDGES, &record.0);
            self.scratch_buf = record;
            res?;
        }
        self.finish()
    }

    fn encode_paint_scene(
        mut self,
        family: &str,
        scene: &PaintScene<'_>,
        layers: SceneEdgeLayers<'_>,
    ) -> Result<Vec<u8>> {
        let marker_count = scene.markers.len();
        let viewport = scene.viewport;
        let vb = view_box(viewport.view_box)?;
        let width = positive_number(viewport.width)?;
        let height = positive_number(viewport.height)?;
        let canvas = viewport.canvas.map(color).transpose()?;

        let mut root = Record::default();
        self.scratch(add(68, mul(marker_count, 4)?)?)?;
        self.meter.charge_emit_work(family.len().div_ceil(64))?;
        let family_id = self.string(Some(family))?;
        let title_id = self.normalized_scene_string(scene.metadata.title)?;
        let desc_id = self.normalized_scene_string(scene.metadata.description)?;
        let canvas_id = self.color(canvas)?;
        root.words(&[family_id, title_id, desc_id, canvas_id]);
        root.bounds(vb);
        root.numbers(&[width, height]);
        root.words(&[word(marker_count)?]);
        for &marker in scene.markers {
            root.words(&[self.scene_marker(marker)?]);
        }
        self.push(ROOT, &root.0)?;

        let mut edge_rows = (!layers.paths.is_empty()).then(|| layers.paths.iter().copied());
        let mut last_style = None;
        for_each_paint_group(scene, |group| {
            self.meter.charge_emit_work(1)?;
            let group_effects = group.effects.copied().map(effects).transpose()?;
            if group.items.is_empty() {
                return Ok(());
            }
            let role = match group.role {
                SceneRole::Depth => 0,
                SceneRole::Node => 1,
                SceneRole::Edge => 2,
                SceneRole::EdgeLabel => 3,
                SceneRole::Cluster => 4,
                SceneRole::Note => 5,
                SceneRole::Activation => 6,
                SceneRole::Annotation => 7,
            };
            let id_str = group
                .interaction
                .map(|interaction| interaction.owner_id)
                .or_else(|| group.id.map(SvgId::semantic_str));
            let id = self.string(id_str)?;
            let effects_id = self.effects(group_effects)?;
            let href = self.string(group.interaction.and_then(|v| v.href))?;
            let target = self.string(group.interaction.and_then(|v| v.target))?;
            let tooltip = self.string(group.interaction.and_then(|v| v.tooltip))?;
            let mut record = StackBuf::<32>::new();
            record.words(&[
                role | (u32::from(group.interaction.is_some()) << 3),
                id,
                effects_id,
                href,
                target,
                tooltip,
                self.sections[ITEMS].count,
                word(group.items.len())?,
            ]);
            self.push(GROUPS, record.as_slice())?;
            for &item in group.items {
                self.scene_item(item, marker_count, &mut last_style)?;
                if matches!(group.role, SceneRole::Edge)
                    && let Some(rows) = &mut edge_rows
                {
                    let row = rows
                        .next()
                        .ok_or_else(|| invalid("missing edge layer row"))?;
                    if !row.is_empty() {
                        let path = match item {
                            SceneItem::Path(path) => path,
                            SceneItem::WindowedPath { path, .. } => path,
                            _ => return Err(invalid("edge layers require a path")),
                        };
                        validate_edge_stroke(path.paint.stroke.is_some())?;
                    }
                }
            }
            Ok(())
        })?;
        if edge_rows.is_some_and(|mut rows| rows.next().is_some()) {
            return Err(invalid("edge layers refer to absent paths"));
        }

        // Row zero is the nullable surface slot table. Subsequent rows include empty paths.
        let mut slots = std::mem::take(&mut self.scratch_buf);
        slots.clear();
        self.scratch(mul(layers.clips.len(), 4)?)?;
        for (i, clip) in layers.clips.iter().enumerate() {
            self.meter.charge_emit_work(1)?;
            validation_checkpoint(Some(self.meter), i)?;
            slots.words(&[match clip {
                Some(c) => {
                    let b = bounds(c.bounds)?;
                    let radius = length(c.radius)?;
                    self.clip(DrawLocalClip::Rect { bounds: b, radius })?
                }
                None => NONE,
            }]);
        }
        let res = self.push(EDGES, &slots.0);
        self.scratch_buf = slots;
        res?;
        for &row in layers.paths {
            self.scratch(mul(row.len(), 16)?)?;
            let mut record = std::mem::take(&mut self.scratch_buf);
            record.clear();
            for (i, layer) in row.iter().enumerate() {
                self.meter.charge_emit_work(1)?;
                validation_checkpoint(Some(self.meter), i)?;
                validate_clip_index(layer.clip, layers.clips)?;
                let c = color(layer.color)?;
                let start_marker = index(marker_index(
                    layer.start_marker.map(|SceneMarkerRef(m)| m),
                    marker_count,
                )?)?;
                let end_marker = index(marker_index(
                    layer.end_marker.map(|SceneMarkerRef(m)| m),
                    marker_count,
                )?)?;
                record.words(&[
                    word(layer.clip)?,
                    self.color(Some(c))?,
                    start_marker,
                    end_marker,
                ]);
            }
            let res = self.push(EDGES, &record.0);
            self.scratch_buf = record;
            res?;
        }
        self.finish()
    }

    fn finish(self) -> Result<Vec<u8>> {
        let mut directory = StackBuf::<{ 16 * SECTIONS }>::new();
        let mut total = PREFIX;
        for (kind, section) in self.sections.iter().enumerate() {
            let length = add(section.offsets.len(), section.data.len())?;
            directory.words(&[word(kind + 1)?, word(total)?, word(length)?, section.count]);
            total = aligned(add(total, length)?)?;
        }
        self.meter.preflight_layout_json_bytes(0, total)?;
        let length = word(total)?;
        let mut bytes = Record(Vec::new());
        bytes.0.try_reserve_exact(total).map_err(|_| size_error())?;
        bytes.0.extend_from_slice(b"MDLB");
        bytes
            .0
            .extend_from_slice(&DRAW_LIST_BINARY_VERSION.to_le_bytes());
        bytes.0.extend_from_slice(&32_u16.to_le_bytes());
        bytes.words(&[DRAW_LIST_SCHEMA_VERSION, 0, length, word(SECTIONS)?, 32, 0]);
        bytes.0.extend_from_slice(directory.as_slice());
        for section in self.sections {
            for part in [section.offsets, section.data] {
                for chunk in part.chunks(4096) {
                    self.meter.checkpoint(OperationPhase::Emit)?;
                    bytes.0.extend_from_slice(chunk);
                }
            }
            bytes.0.resize(aligned(bytes.0.len())?, 0);
        }
        self.meter.checkpoint(OperationPhase::Emit)?;
        Ok(bytes.0)
    }
}

#[inline]
fn scene_command_fields(command: ScenePathCommand) -> Result<(u32, [f64; 6], usize)> {
    Ok(match command {
        ScenePathCommand::MoveTo(end) => {
            let [x, y] = coordinates(end)?;
            (0, [x, y, 0., 0., 0., 0.], 2)
        }
        ScenePathCommand::LineTo(end) => {
            let [x, y] = coordinates(end)?;
            (1, [x, y, 0., 0., 0., 0.], 2)
        }
        ScenePathCommand::QuadTo { control, end } => {
            let [a, b] = coordinates(control)?;
            let [x, y] = coordinates(end)?;
            (2, [a, b, x, y, 0., 0.], 4)
        }
        ScenePathCommand::CubicTo {
            control1,
            control2,
            end,
        } => {
            let [a, b] = coordinates(control1)?;
            let [c, d] = coordinates(control2)?;
            let [x, y] = coordinates(end)?;
            (3, [a, b, c, d, x, y], 6)
        }
        ScenePathCommand::ArcTo {
            radii,
            x_axis_rotation_deg,
            large_arc,
            clockwise,
            end,
        } => {
            radii.into_iter().try_for_each(nonnegative)?;
            let [a, b] = radii.map(canonicalize_number);
            let rot = number(x_axis_rotation_deg)?;
            let [x, y] = coordinates(end)?;
            (
                4 | (u32::from(large_arc) << 8) | (u32::from(clockwise) << 9),
                [a, b, rot, x, y, 0.],
                5,
            )
        }
        ScenePathCommand::Close => (5, [0.; 6], 0),
    })
}

fn command_fields(command: DrawPathCommand) -> (u32, [f64; 6]) {
    use DrawPathCommand::*;
    match command {
        MoveTo { end: [x, y] } => (0, [x, y, 0., 0., 0., 0.]),
        LineTo { end: [x, y] } => (1, [x, y, 0., 0., 0., 0.]),
        QuadTo {
            control: [a, b],
            end: [x, y],
        } => (2, [a, b, x, y, 0., 0.]),
        CubicTo {
            control1: [a, b],
            control2: [c, d],
            end: [x, y],
        } => (3, [a, b, c, d, x, y]),
        ArcTo {
            radii: [a, b],
            x_axis_rotation_deg,
            large_arc,
            clockwise,
            end: [x, y],
        } => (
            4 | (u32::from(large_arc) << 8) | (u32::from(clockwise) << 9),
            [a, b, x_axis_rotation_deg, x, y, 0.],
        ),
        Close => (5, [0.; 6]),
    }
}

#[cfg(any(test, feature = "draw-list-decode"))]
mod decode {
    use super::*;

    #[derive(Clone, Copy, Default)]
    struct Reader<'a>(&'a [u8]);

    impl<'a> Reader<'a> {
        fn take(&mut self, size: usize) -> Result<&'a [u8]> {
            let (value, rest) = self.0.split_at_checked(size).ok_or_else(malformed)?;
            self.0 = rest;
            Ok(value)
        }

        fn u32(&mut self) -> Result<u32> {
            Ok(u32::from_le_bytes(
                self.take(4)?.try_into().map_err(|_| malformed())?,
            ))
        }

        fn count(&mut self) -> Result<usize> {
            Ok(self.u32()? as usize)
        }

        fn expect(&mut self, expected: u32) -> Result<()> {
            if self.u32()? != expected {
                return Err(malformed());
            }
            Ok(())
        }

        fn flags(&mut self, mask: u32) -> Result<u32> {
            let value = self.u32()?;
            if value & !mask != 0 {
                return Err(malformed());
            }
            Ok(value)
        }

        fn number(&mut self) -> Result<f64> {
            let value = f64::from_le_bytes(self.take(8)?.try_into().map_err(|_| malformed())?);
            if !value.is_finite() {
                return Err(malformed());
            }
            Ok(value)
        }

        fn point(&mut self) -> Result<[f64; 2]> {
            Ok([self.number()?, self.number()?])
        }

        fn bounds(&mut self) -> Result<DrawBox> {
            Ok(DrawBox {
                x: self.number()?,
                y: self.number()?,
                width: self.number()?,
                height: self.number()?,
            })
        }

        fn transform(&mut self) -> Result<DrawGroupTransform> {
            Ok(DrawGroupTransform {
                columns: [self.point()?, self.point()?],
                translation: self.point()?,
            })
        }

        fn clip_rect(&mut self) -> Result<DrawClipRect> {
            Ok(DrawClipRect {
                min: self.point()?,
                max: self.point()?,
            })
        }

        fn end(self) -> Result<()> {
            if !self.0.is_empty() {
                return Err(malformed());
            }
            Ok(())
        }
    }

    #[derive(Clone, Copy, Default)]
    struct Table<'a> {
        count: usize,
        offsets: &'a [u8],
        data: &'a [u8],
        stride: usize,
    }

    impl<'a> Table<'a> {
        fn open(kind: usize, count: usize, bytes: &'a [u8]) -> Result<Self> {
            let stride = STRIDES[kind];
            if kind == ROOT {
                if count != 1 {
                    return Err(malformed());
                }
                return Ok(Self {
                    count,
                    data: bytes,
                    stride: bytes.len(),
                    offsets: &[],
                });
            }
            if stride != 0 {
                if mul(count, stride)? != bytes.len() {
                    return Err(malformed());
                }
                return Ok(Self {
                    count,
                    data: bytes,
                    stride,
                    offsets: &[],
                });
            }
            let mut data = Reader(bytes);
            let offsets = data.take(mul(add(count, 1)?, 4)?)?;
            let mut reader = Reader(offsets);
            reader.expect(0)?;
            let mut previous = 0;
            for _ in 0..count {
                let next = reader.count()?;
                if next < previous || next > data.0.len() {
                    return Err(malformed());
                }
                previous = next;
            }
            if previous != data.0.len() {
                return Err(malformed());
            }
            Ok(Self {
                count,
                offsets,
                data: data.0,
                stride,
            })
        }

        fn record(self, id: usize) -> Result<Reader<'a>> {
            if id >= self.count {
                return Err(malformed());
            }
            let (start, end) = if self.stride == 0 {
                let mut offsets = Reader(self.offsets.get(mul(id, 4)?..).ok_or_else(malformed)?);
                (offsets.count()?, offsets.count()?)
            } else {
                let start = mul(id, self.stride)?;
                (start, add(start, self.stride)?)
            };
            Ok(Reader(self.data.get(start..end).ok_or_else(malformed)?))
        }
    }

    fn directory(bytes: &[u8]) -> Result<[Table<'_>; SECTIONS]> {
        let mut reader = Reader(bytes);
        if reader.take(4)? != b"MDLB"
            || reader.take(2)? != DRAW_LIST_BINARY_VERSION.to_le_bytes()
            || reader.take(2)? != 32_u16.to_le_bytes()
        {
            return Err(malformed());
        }
        for field in [
            DRAW_LIST_SCHEMA_VERSION,
            0,
            word(bytes.len())?,
            word(SECTIONS)?,
            32,
            0,
        ] {
            reader.expect(field)?;
        }
        let mut tables = [Table::default(); SECTIONS];
        let mut offset = PREFIX;
        for (kind, table) in tables.iter_mut().enumerate() {
            reader.expect(word(kind + 1)?)?;
            reader.expect(word(offset)?)?;
            let length = reader.count()?;
            let count = reader.count()?;
            let end = add(offset, length)?;
            *table = Table::open(kind, count, bytes.get(offset..end).ok_or_else(malformed)?)?;
            offset = aligned(end)?;
            if bytes
                .get(end..offset)
                .ok_or_else(malformed)?
                .iter()
                .any(|&b| b != 0)
            {
                return Err(malformed());
            }
        }
        if offset != bytes.len() {
            return Err(malformed());
        }
        Ok(tables)
    }

    /// Default limit for the estimated expanded DrawList, in bytes (64 MiB).
    /// The same portable accounting is used by the TypeScript view's toObject().
    pub const DEFAULT_MATERIALIZATION_BYTES: usize = 64 * 1024 * 1024;

    // Preflight directly on checked table slices, before allocating any owned
    // records. Weights allow for vectors and JS objects, independent of ABI.
    // Strings cost two bytes per UTF-8 byte on every use, including font names.
    struct MaterializationBudget<'a> {
        remaining: usize,
        strings: Table<'a>,
    }

    impl MaterializationBudget<'_> {
        fn charge(&mut self, count: usize, bytes: usize) -> Result<()> {
            self.remaining = self
                .remaining
                .checked_sub(mul(count, bytes)?)
                .ok_or_else(|| invalid("DrawListBin materialization budget exceeded"))?;
            Ok(())
        }

        fn string(&mut self, id: u32) -> Result<()> {
            if id != NONE {
                self.charge(self.strings.record(id as usize)?.0.len(), 2)?;
            }
            Ok(())
        }

        fn style(&mut self, mut r: Reader<'_>) -> Result<()> {
            r.take(24)?;
            self.charge(r.0.len() / 8, 64)?;
            while !r.0.is_empty() {
                let kind = r.u32()?;
                let name = r.u32()?;
                if kind == 0 {
                    self.string(name)?;
                }
            }
            Ok(())
        }

        fn clip(&mut self, mut r: Reader<'_>) -> Result<()> {
            if r.u32()? == 2 {
                r.take(4)?;
                self.charge(r.count()?, 192)?;
                self.charge(r.count()?, 192)?;
            }
            Ok(())
        }

        fn marker(&mut self, mut r: Reader<'_>) -> Result<()> {
            let flags = r.u32()?;
            r.take(36)?;
            if flags & 64 != 0 {
                r.take(32)?;
            }
            if flags & 6 == 4 {
                r.take(8)?;
            }
            let parts = r.count()?;
            if mul(parts, 8)? != r.0.len() {
                return Err(malformed());
            }
            self.charge(parts, 256)?;
            for _ in 0..parts {
                r.take(4)?;
                self.charge(r.count()?, 256)?;
            }
            Ok(())
        }

        fn preflight(&mut self, tables: &[Table<'_>; SECTIONS]) -> Result<()> {
            self.charge(1, 256)?;
            for (section, weight) in [
                (PAINTS, 128),
                (STYLES, 128),
                (EFFECTS, 128),
                (CLIPS, 128),
                (GROUPS, 256),
                (ITEMS, 512),
                (RUNS, 128),
                (EDGES, 64),
            ] {
                self.charge(tables[section].count, weight)?;
            }
            let mut root = tables[ROOT].record(0)?;
            for _ in 0..3 {
                self.string(root.u32()?)?;
            }
            root.take(52)?;
            let slots = root.count()?;
            if mul(slots, 4)? != root.0.len() {
                return Err(malformed());
            }
            self.charge(slots, 256)?;
            for _ in 0..slots {
                self.marker(tables[MARKERS].record(root.count()?)?)?;
            }
            // Rust owns the resource tables as well as the copies in each item.
            for i in 0..tables[STYLES].count {
                self.style(tables[STYLES].record(i)?)?;
            }
            for i in 0..tables[CLIPS].count {
                self.clip(tables[CLIPS].record(i)?)?;
            }
            for i in 0..tables[GROUPS].count {
                let mut group = tables[GROUPS].record(i)?;
                group.take(4)?;
                self.string(group.u32()?)?;
                group.take(4)?;
                for _ in 0..3 {
                    self.string(group.u32()?)?;
                }
            }
            for i in 0..tables[ITEMS].count {
                let mut item = tables[ITEMS].record(i)?;
                let tag = item.u32()?;
                let resource = item.count()?;
                match tag {
                    3 => self.charge(item.0.len() / 16, 64)?,
                    4 | 5 => {
                        item.take(4)?;
                        self.charge(item.count()?, 256)?;
                        item.take(8)?;
                        if tag == 5 {
                            self.clip(tables[CLIPS].record(item.count()?)?)?;
                        }
                        self.charge(item.0.len() / 4, 192)?;
                    }
                    6 | 7 => self.style(tables[STYLES].record(resource)?)?,
                    _ => {}
                }
            }
            for i in 0..tables[RUNS].count {
                self.string(tables[RUNS].record(i)?.u32()?)?;
            }
            self.charge(tables[EDGES].record(0)?.0.len() / 4, 128)?;
            for i in 1..tables[EDGES].count {
                self.charge(tables[EDGES].record(i)?.0.len() / 16, 128)?;
            }
            Ok(())
        }
    }

    enum Clip {
        Local(DrawLocalClip),
        Window(DrawClipWindow),
    }

    fn lookup<T>(values: &[T], id: u32) -> Result<&T> {
        values.get(id as usize).ok_or_else(malformed)
    }

    fn optional_index(id: u32) -> Option<usize> {
        (id != NONE).then_some(id as usize)
    }

    struct Decoder<'a> {
        tables: [Table<'a>; SECTIONS],
        paints: Vec<DrawPaint>,
        styles: Vec<DrawTextStyle>,
        effects: Vec<DrawGroupEffects>,
        clips: Vec<Clip>,
        command: usize,
        geometry: Reader<'a>,
        run: usize,
        item: usize,
    }

    impl<'a> Decoder<'a> {
        fn string(&self, id: u32) -> Result<&'a str> {
            std::str::from_utf8(self.tables[STRINGS].record(id as usize)?.0)
                .map_err(|_| malformed())
        }

        fn optional_string(&self, id: u32) -> Result<Option<String>> {
            if id == NONE {
                Ok(None)
            } else {
                Ok(Some(self.string(id)?.to_owned()))
            }
        }

        fn color(&self, id: u32) -> Result<DrawColor> {
            let mut r = self.tables[COLORS].record(id as usize)?;
            let color = DrawColor {
                red: r.number()?,
                green: r.number()?,
                blue: r.number()?,
                alpha: r.number()?,
            };
            color.validate()?;
            Ok(color)
        }

        fn optional_color(&self, id: u32) -> Result<Option<DrawColor>> {
            (id != NONE).then(|| self.color(id)).transpose()
        }

        fn paint(&self, mut r: Reader<'_>) -> Result<DrawPaint> {
            let fill = self.optional_color(r.u32()?)?;
            let stroke = if let Some(color) = self.optional_color(r.u32()?)? {
                let flags = r.flags(31)?;
                r.expect(0)?;
                let width = r.number()?;
                let dash = if flags & 16 != 0 {
                    Some(r.point()?)
                } else {
                    if r.take(16)? != [0; 16] {
                        return Err(malformed());
                    }
                    None
                };
                Some(DrawStroke {
                    color,
                    width,
                    dash,
                    line_cap: *lookup(
                        &[DrawLineCap::Butt, DrawLineCap::Round, DrawLineCap::Square],
                        flags & 3,
                    )?,
                    line_join: *lookup(
                        &[
                            DrawLineJoin::Miter,
                            DrawLineJoin::Round,
                            DrawLineJoin::Bevel,
                        ],
                        (flags >> 2) & 3,
                    )?,
                })
            } else {
                if r.take(32)? != [0; 32] {
                    return Err(malformed());
                }
                None
            };
            let paint = DrawPaint { fill, stroke };
            paint.validate()?;
            Ok(paint)
        }

        fn style(&self, mut r: Reader<'_>) -> Result<DrawTextStyle> {
            use DrawGenericFontFamily::*;
            let fill = self.color(r.u32()?)?;
            let weight = match r.u32()? {
                NONE => None,
                n => Some(u16::try_from(n).map_err(|_| malformed())?),
            };
            let style = *lookup(
                &[
                    DrawFontStyle::Normal,
                    DrawFontStyle::Italic,
                    DrawFontStyle::Oblique,
                ],
                r.u32()?,
            )?;
            let count = r.count()?;
            let size = r.number()?;
            if mul(count, 8)? != r.0.len() {
                return Err(malformed());
            }
            let mut families = Vec::new();
            for _ in 0..count {
                families.push(match r.u32()? {
                    0 => DrawFontFamily::Named(self.string(r.u32()?)?.to_owned()),
                    1 => DrawFontFamily::Generic(*lookup(
                        &[Serif, SansSerif, Monospace, Cursive, Fantasy, SystemUi],
                        r.u32()?,
                    )?),
                    _ => return Err(malformed()),
                });
            }
            let style = DrawTextStyle {
                families,
                size,
                weight,
                style,
                fill,
            };
            style.validate_geometry()?;
            Ok(style)
        }

        fn effects(mut r: Reader<'_>) -> Result<DrawGroupEffects> {
            let flags = r.flags(7)?;
            let transform = (flags & 1 != 0).then(|| r.transform()).transpose()?;
            let opacity = (flags & 2 != 0).then(|| r.number()).transpose()?;
            let clip = (flags & 4 != 0).then(|| r.bounds()).transpose()?;
            r.end()?;
            opacity.map(validate_group_opacity).transpose()?;
            clip.map(DrawBox::validate).transpose()?;
            Ok(DrawGroupEffects {
                transform,
                opacity,
                clip,
            })
        }

        fn clip(mut r: Reader<'_>) -> Result<Clip> {
            let clip = match r.u32()? {
                0 => {
                    let bounds = r.bounds()?;
                    bounds.validate()?;
                    let radius = r.number()?;
                    nonnegative(radius)?;
                    Clip::Local(DrawLocalClip::Rect { bounds, radius })
                }
                1 => {
                    let bounds = r.bounds()?;
                    bounds.validate()?;
                    Clip::Local(DrawLocalClip::TransformedRect {
                        bounds,
                        transform: r.transform()?,
                    })
                }
                2 => {
                    let separate_markers = r.flags(1)? != 0;
                    let rects = r.count()?;
                    let circles = r.count()?;
                    let frame = r.clip_rect()?;
                    validate_clip_rect(frame)?;
                    if r.0.len() != add(mul(rects, 32)?, mul(circles, 24)?)? {
                        return Err(malformed());
                    }
                    let mut cutouts = Vec::new();
                    let mut circle_cutouts = Vec::new();
                    for _ in 0..rects {
                        let rect = r.clip_rect()?;
                        validate_clip_rect(rect)?;
                        cutouts.push(rect);
                    }
                    for _ in 0..circles {
                        let circle = DrawClipCircle {
                            center: r.point()?,
                            radius: r.number()?,
                        };
                        positive(circle.radius)?;
                        circle_cutouts.push(circle);
                    }
                    Clip::Window(DrawClipWindow {
                        frame,
                        separate_markers,
                        cutouts,
                        circle_cutouts,
                    })
                }
                _ => return Err(malformed()),
            };
            r.end()?;
            Ok(clip)
        }

        fn commands(&mut self, count: usize) -> Result<Vec<DrawPathCommand>> {
            use DrawPathCommand::*;
            let end = add(self.command, count)?;
            if end > self.tables[COMMANDS].count {
                return Err(malformed());
            }
            let mut commands = Vec::new();
            for id in self.command..end {
                let mut r = self.tables[COMMANDS].record(id)?;
                let tag = r.u32()?;
                r.expect(word(
                    self.tables[GEOMETRY].count - self.geometry.0.len() / 8,
                )?)?;
                let g = &mut self.geometry;
                commands.push(match tag {
                    0 => MoveTo { end: g.point()? },
                    1 => LineTo { end: g.point()? },
                    2 => QuadTo {
                        control: g.point()?,
                        end: g.point()?,
                    },
                    3 => CubicTo {
                        control1: g.point()?,
                        control2: g.point()?,
                        end: g.point()?,
                    },
                    4 | 0x104 | 0x204 | 0x304 => ArcTo {
                        radii: g.point()?,
                        x_axis_rotation_deg: g.number()?,
                        large_arc: tag & 256 != 0,
                        clockwise: tag & 512 != 0,
                        end: g.point()?,
                    },
                    5 => Close,
                    _ => return Err(malformed()),
                });
            }
            self.command = end;
            Ok(commands)
        }

        fn marker(&mut self, mut r: Reader<'_>) -> Result<DrawMarker> {
            let flags = r.flags(127)?;
            r.expect(word(self.command)?)?;
            let reference = r.point()?;
            let [width, height] = r.point()?;
            let view_box = (flags & 64 != 0).then(|| r.bounds()).transpose()?;
            let orient = match (flags >> 1) & 3 {
                0 => DrawMarkerOrient::Auto,
                1 => DrawMarkerOrient::AutoStartReverse,
                2 => DrawMarkerOrient::Angle(r.number()?),
                _ => return Err(malformed()),
            };
            let overflow_visible = *lookup(&[None, Some(false), Some(true)], (flags >> 3) & 3)?;
            let count = r.count()?;
            if count == 0 || mul(count, 8)? != r.0.len() {
                return Err(malformed());
            }
            let paint = *lookup(&self.paints, r.u32()?)?;
            let commands = self.commands(r.count()?)?;
            let mut extra_parts = Vec::new();
            for _ in 1..count {
                extra_parts.push(DrawMarkerPart {
                    paint: *lookup(&self.paints, r.u32()?)?,
                    commands: self.commands(r.count()?)?,
                });
            }
            Ok(DrawMarker {
                view_box,
                reference,
                width,
                height,
                units: if flags & 1 == 0 {
                    DrawMarkerUnits::UserSpaceOnUse
                } else {
                    DrawMarkerUnits::StrokeWidth
                },
                orient,
                round_stroke: flags & 32 != 0,
                commands,
                paint,
                extra_parts,
                overflow_visible,
            })
        }

        fn text(&mut self, tag: u32, id: u32, r: &mut Reader<'_>) -> Result<DrawItem> {
            let style = lookup(&self.styles, id)?.clone();
            r.expect(word(self.run)?)?;
            let count = r.count()?;
            let flags = r.flags(63)?;
            let anchor = *lookup(
                &[
                    DrawTextAnchor::Start,
                    DrawTextAnchor::Middle,
                    DrawTextAnchor::End,
                ],
                flags & 3,
            )?;
            let baseline = *lookup(
                &[
                    DrawTextBaseline::Alphabetic,
                    DrawTextBaseline::Central,
                    DrawTextBaseline::Middle,
                ],
                (flags >> 2) & 3,
            )?;
            let text_length = (flags & 16 != 0).then(|| r.number()).transpose()?;
            let reserved_bounds = (flags & 32 != 0).then(|| r.bounds()).transpose()?;
            let end = add(self.run, count)?;
            if end > self.tables[RUNS].count || (tag == 6 && (count != 1 || text_length.is_some()))
            {
                return Err(malformed());
            }
            let mut runs = Vec::new();
            for i in self.run..end {
                let mut run = self.tables[RUNS].record(i)?;
                runs.push(DrawTextRun {
                    text: self.string(run.u32()?)?.to_owned(),
                    position: run.point()?,
                    dy: run.number()?,
                });
            }
            self.run = end;
            if tag == 6 {
                let DrawTextRun { text, position, dy } = runs.pop().ok_or_else(malformed)?;
                Ok(DrawItem::Text(DrawText {
                    text,
                    position,
                    dy,
                    anchor,
                    baseline,
                    style,
                    reserved_bounds,
                }))
            } else {
                Ok(DrawItem::TextRuns(DrawTextRuns {
                    runs,
                    anchor,
                    baseline,
                    style,
                    text_length,
                    reserved_bounds,
                }))
            }
        }

        fn item(&mut self, mut r: Reader<'_>) -> Result<DrawItem> {
            let tag = r.u32()?;
            let id = r.u32()?;
            let item = if matches!(tag, 6 | 7) {
                self.text(tag, id, &mut r)?
            } else {
                let paint = *lookup(&self.paints, id)?;
                match tag {
                    0 => DrawItem::Rect {
                        bounds: r.bounds()?,
                        radius: r.number()?,
                        paint,
                    },
                    1 => DrawItem::Circle {
                        center: r.point()?,
                        radius: r.number()?,
                        paint,
                    },
                    2 => DrawItem::Ellipse {
                        center: r.point()?,
                        radii: r.point()?,
                        paint,
                    },
                    3 => {
                        let mut points = Vec::new();
                        while !r.0.is_empty() {
                            points.push(r.point()?);
                        }
                        DrawItem::Polygon { points, paint }
                    }
                    4 | 5 => {
                        r.expect(word(self.command)?)?;
                        let commands = self.commands(r.count()?)?;
                        let start_marker = optional_index(r.u32()?);
                        let end_marker = optional_index(r.u32()?);
                        let window = if tag == 5 {
                            let Clip::Window(window) = lookup(&self.clips, r.u32()?)? else {
                                return Err(malformed());
                            };
                            Some(window.clone())
                        } else {
                            None
                        };
                        let mut clips = Vec::new();
                        while !r.0.is_empty() {
                            let Clip::Local(clip) = lookup(&self.clips, r.u32()?)? else {
                                return Err(malformed());
                            };
                            clips.push(*clip);
                        }
                        let path = DrawPath {
                            commands,
                            paint,
                            start_marker,
                            end_marker,
                            clips,
                        };
                        match window {
                            Some(window) => DrawItem::WindowedPath { path, window },
                            None => DrawItem::Path(path),
                        }
                    }
                    _ => return Err(malformed()),
                }
            };
            r.end()?;
            Ok(item)
        }

        fn group(&mut self, mut r: Reader<'_>) -> Result<DrawGroup> {
            use DrawRole::*;
            let flags = r.flags(15)?;
            let role = [
                Depth, Node, Edge, EdgeLabel, Cluster, Note, Activation, Annotation,
            ][(flags & 7) as usize];
            let id = self.optional_string(r.u32()?)?;
            let effects = match r.u32()? {
                NONE => None,
                id => Some(*lookup(&self.effects, id)?),
            };
            let interaction = if flags & 8 != 0 {
                Some(DrawInteraction {
                    href: self.optional_string(r.u32()?)?,
                    target: self.optional_string(r.u32()?)?,
                    tooltip: self.optional_string(r.u32()?)?,
                })
            } else {
                for _ in 0..3 {
                    r.expect(NONE)?;
                }
                None
            };
            r.expect(word(self.item)?)?;
            let end = add(self.item, r.count()?)?;
            if end > self.tables[ITEMS].count {
                return Err(malformed());
            }
            let mut items = Vec::new();
            for i in self.item..end {
                items.push(self.item(self.tables[ITEMS].record(i)?)?);
            }
            self.item = end;
            Ok(DrawGroup {
                id,
                role,
                effects,
                interaction,
                items,
            })
        }

        fn edges(&self) -> Result<DrawEdgeLayers> {
            let table = self.tables[EDGES];
            let mut slots = table.record(0)?;
            let mut clips = Vec::new();
            while !slots.0.is_empty() {
                clips.push(match slots.u32()? {
                    NONE => None,
                    id => {
                        let Clip::Local(DrawLocalClip::Rect { bounds, radius }) =
                            lookup(&self.clips, id)?
                        else {
                            return Err(malformed());
                        };
                        Some(DrawSurfaceClip {
                            bounds: *bounds,
                            radius: *radius,
                        })
                    }
                });
            }
            let mut paths = Vec::new();
            for i in 1..table.count {
                let mut r = table.record(i)?;
                let mut row = Vec::new();
                while !r.0.is_empty() {
                    row.push(DrawEdgeLayer {
                        clip: r.count()?,
                        color: self.color(r.u32()?)?,
                        start_marker: optional_index(r.u32()?),
                        end_marker: optional_index(r.u32()?),
                    });
                }
                paths.push(row);
            }
            Ok(DrawEdgeLayers { clips, paths })
        }

        fn decode(mut self) -> Result<DrawList> {
            let tables = self.tables;
            for id in 0..tables[STRINGS].count {
                self.string(word(id)?)?;
            }
            for id in 0..tables[COLORS].count {
                self.color(word(id)?)?;
            }
            for id in 0..tables[PAINTS].count {
                self.paints.push(self.paint(tables[PAINTS].record(id)?)?);
            }
            for id in 0..tables[STYLES].count {
                self.styles.push(self.style(tables[STYLES].record(id)?)?);
            }
            for id in 0..tables[EFFECTS].count {
                self.effects
                    .push(Self::effects(tables[EFFECTS].record(id)?)?);
            }
            for id in 0..tables[CLIPS].count {
                self.clips.push(Self::clip(tables[CLIPS].record(id)?)?);
            }
            let mut root = tables[ROOT].record(0)?;
            let family = self.string(root.u32()?)?.to_owned();
            let metadata = DrawMetadata {
                title: self.optional_string(root.u32()?)?,
                description: self.optional_string(root.u32()?)?,
            };
            let canvas = self.optional_color(root.u32()?)?;
            let viewport = DrawViewport {
                view_box: root.bounds()?,
                width: root.number()?,
                height: root.number()?,
                canvas,
            };
            let count = root.count()?;
            if mul(count, 4)? != root.0.len() {
                return Err(malformed());
            }
            let mut markers: Vec<DrawMarker> = Vec::new();
            let mut first = Vec::new();
            for slot in 0..count {
                let id = root.count()?;
                if id == first.len() {
                    first.push(slot);
                    markers.push(self.marker(tables[MARKERS].record(id)?)?);
                } else {
                    let &original = first.get(id).ok_or_else(malformed)?;
                    markers.push(markers[original].clone());
                }
            }
            if first.len() != tables[MARKERS].count {
                return Err(malformed());
            }
            let mut groups = Vec::new();
            for id in 0..tables[GROUPS].count {
                groups.push(self.group(tables[GROUPS].record(id)?)?);
            }
            self.geometry.end()?;
            if self.command != tables[COMMANDS].count
                || self.item != tables[ITEMS].count
                || self.run != tables[RUNS].count
            {
                return Err(malformed());
            }
            let data = DrawListData {
                schema_version: DRAW_LIST_SCHEMA_VERSION,
                family,
                viewport,
                metadata,
                markers,
                groups,
                edge_layers: self.edges()?,
            };
            data.validate(None)?;
            Ok(DrawList(data))
        }
    }

    /// Validates an MDLB v1 packet and reconstructs the owned DrawList.
    pub fn decode_draw_list_binary(bytes: &[u8]) -> Result<DrawList> {
        decode_draw_list_binary_with_limit(bytes, DEFAULT_MATERIALIZATION_BYTES)
    }

    /// Validates and reconstructs an MDLB packet under an explicit expanded byte budget.
    pub fn decode_draw_list_binary_with_limit(
        bytes: &[u8],
        max_materialized_bytes: usize,
    ) -> Result<DrawList> {
        let tables = directory(bytes)?;
        MaterializationBudget {
            remaining: max_materialized_bytes,
            strings: tables[STRINGS],
        }
        .preflight(&tables)?;
        Decoder {
            tables,
            paints: Vec::new(),
            styles: Vec::new(),
            effects: Vec::new(),
            clips: Vec::new(),
            command: 0,
            geometry: Reader(tables[GEOMETRY].data),
            run: 0,
            item: 0,
        }
        .decode()
    }
}

#[cfg(any(test, feature = "draw-list-decode"))]
pub use decode::{
    DEFAULT_MATERIALIZATION_BYTES, decode_draw_list_binary, decode_draw_list_binary_with_limit,
};

// The shared paint_scene test module requires scene-svg-writer. Exercise the
// binary contract under lean-paint-scene as well, including empty tables.
#[test]
fn empty_drawing_and_positive_dimension_boundary() {
    let draw = DrawList::from_json(
        r#"{
        "schemaVersion":1,"family":"",
        "viewport":{"viewBox":{"x":0,"y":0,"width":1,"height":1},
                    "width":0.000001,"height":1,"canvas":null},
        "metadata":{"title":null,"description":null},
        "markers":[],"groups":[],"edgeLayers":{"clips":[],"paths":[]}
    }"#,
    )
    .unwrap();
    let mut bytes = draw.to_binary().unwrap();
    assert_eq!(DrawList::from_binary(&bytes).unwrap(), draw);
    bytes[PREFIX + 48..PREFIX + 56].copy_from_slice(&1e-7_f64.to_le_bytes());
    assert!(DrawList::from_binary(&bytes).is_err());
}
