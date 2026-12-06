// Copyright 2026 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::collections::HashMap;
#[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
use std::collections::VecDeque;
use std::collections::hash_map::Entry;
#[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
#[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
use std::sync::{Mutex, OnceLock};
#[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
use std::time::SystemTime;

use fontdb::{Database, ID};
use skrifa::font::Variation;
use skrifa::font::glyph::bitmap::{BitmapSource, Pixels};
use skrifa::font::glyph::outline::{DrawOptions, PathSink};
use skrifa::raw::TableProvider as _;
use skrifa::raw::types::{Matrix, NameId};
use skrifa::{DrawMemory, Tag};
use svgtypes::Color;
use tiny_skia_path::{NonZeroRect, Size, Transform};
use xmlwriter::XmlWriter;

use super::colr::GlyphPainter;
use crate::parser::{OptionLog, ParseBudget};
use crate::{FontVariation, GlyphId, Image, ImageKind, ImageRendering, Node, Options, Tree};

pub(crate) struct FontCache {
    /// This fontdb is initialized from [`Options::fontdb`](crate::Options::fontdb) and then
    /// populated over the course of conversion.
    pub(crate) fontdb: Arc<Database>,
    // `None` marks faces that failed to load, so they are not read again.
    loaded: HashMap<ID, Option<LoadedFont>>,
}

pub(crate) struct LoadedFont {
    pub(crate) font: skrifa::Font,
    instances: HashMap<Vec<FontVariation>, LoadedInstance>,
    svg: HashMap<GlyphId, (Option<Node>, usize, usize)>,
    raster: HashMap<GlyphId, Option<BitmapImage>>,
}

pub(crate) struct LoadedInstance {
    pub(crate) font: skrifa::Font,
    pub(crate) plans: Vec<harfrust::ShapePlan>,
    outlines: HashMap<GlyphId, (Option<tiny_skia_path::Path>, usize)>,
    colr: HashMap<GlyphId, (Option<Tree>, usize)>,
}

#[derive(Clone)]
pub(crate) struct BitmapImage {
    pub(crate) image: Image,
    encoded_bytes: usize,
    pub(crate) x: i16,
    pub(crate) y: i16,
    pub(crate) pixels_per_em: u16,
    pub(crate) bearing_x: f32,
    pub(crate) bearing_y: f32,
    pub(crate) is_sbix: bool,
}

impl FontCache {
    pub(crate) fn new(fontdb: Arc<Database>) -> Self {
        Self {
            fontdb,
            loaded: HashMap::new(),
        }
    }

    pub(crate) fn load(&mut self, id: ID) -> Option<&mut LoadedFont> {
        let fontdb = &self.fontdb;
        self.loaded
            .entry(id)
            .or_insert_with(|| LoadedFont::new(id, fontdb))
            .as_mut()
    }

    pub(crate) fn outline(
        &mut self,
        id: ID,
        glyph: GlyphId,
        variations: &[FontVariation],
        budget: &ParseBudget,
    ) -> Result<Option<tiny_skia_path::Path>, crate::Error> {
        let Some(loaded) = self.load(id) else {
            return Ok(None);
        };
        let instance = loaded.instance(variations);
        match instance.outlines.entry(glyph) {
            std::collections::hash_map::Entry::Occupied(entry) => {
                let (path, units) = entry.get();
                if !budget.charge_glyph_outline(*units) {
                    return Err(crate::Error::ElementsLimitReached);
                }
                Ok(path.clone())
            }
            std::collections::hash_map::Entry::Vacant(entry) => {
                let (path, units) = outline(&instance.font, glyph, budget)?;
                if !budget.charge_glyph_outline(units) {
                    return Err(crate::Error::ElementsLimitReached);
                }
                entry.insert((path.clone(), units));
                Ok(path)
            }
        }
    }

    pub(crate) fn colr(
        &mut self,
        id: ID,
        glyph: GlyphId,
        variations: &[FontVariation],
        resource_options: &Options,
        budget: &Rc<ParseBudget>,
    ) -> Result<Option<Tree>, crate::Error> {
        let Some(loaded) = self.load(id) else {
            return Ok(None);
        };
        if loaded.font.color_glyphs().is_empty() {
            return Ok(None);
        }
        let instance = loaded.instance(variations);
        if let Some((tree, units)) = instance.colr.get(&glyph) {
            if !budget.should_continue() || !budget.charge_glyph_outline(*units) {
                return Err(crate::Error::ElementsLimitReached);
            }
            return Ok(tree.clone());
        }
        let before = budget.glyph_outline_units();
        let tree = colr(&instance.font, glyph, resource_options, budget)?;
        instance.colr.insert(
            glyph,
            (
                tree.clone(),
                budget.glyph_outline_units().saturating_sub(before),
            ),
        );
        Ok(tree)
    }

    pub(crate) fn svg(
        &mut self,
        id: ID,
        glyph: GlyphId,
        resource_options: &Options,
        budget: &Rc<ParseBudget>,
    ) -> Result<Option<Node>, crate::Error> {
        let Some(loaded) = self.load(id) else {
            return Ok(None);
        };
        if loaded.font.tables().svg().is_err() {
            return Ok(None);
        }
        if let Some((node, units, image_bytes)) = loaded.svg.get(&glyph) {
            if !budget.should_continue()
                || !budget.charge_glyph_outline(*units)
                || !budget.charge_image_bytes(*image_bytes)
            {
                return Err(crate::Error::ElementsLimitReached);
            }
            return Ok(node.clone());
        }
        let before_units = budget.glyph_outline_units();
        let before_image_bytes = budget.embedded_image_bytes();
        let node = svg(&loaded.font, glyph, resource_options, budget)?;
        loaded.svg.insert(
            glyph,
            (
                node.clone(),
                budget.glyph_outline_units().saturating_sub(before_units),
                budget
                    .embedded_image_bytes()
                    .saturating_sub(before_image_bytes),
            ),
        );
        Ok(node)
    }

    pub(crate) fn raster(
        &mut self,
        id: ID,
        glyph: GlyphId,
        budget: &ParseBudget,
    ) -> Result<Option<BitmapImage>, crate::Error> {
        let Some(loaded) = self.load(id) else {
            return Ok(None);
        };
        if loaded.font.bitmap_strikes().is_empty() {
            return Ok(None);
        }

        match loaded.raster.entry(glyph) {
            Entry::Occupied(entry) => {
                if let Some(image) = entry.get() {
                    charge_bitmap_bytes(budget, image.encoded_bytes)?;
                }
                Ok(entry.get().clone())
            }
            Entry::Vacant(entry) => Ok(entry.insert(raster(&loaded.font, glyph, budget)?).clone()),
        }
    }
}

#[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
const MAX_SHARED_FONT_FILE_BYTES: usize = 48 * 1024 * 1024;
#[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
const MAX_SHARED_FONT_CACHE_BYTES: usize = 96 * 1024 * 1024;

#[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
#[derive(Clone, Copy, PartialEq, Eq)]
struct FontFileStamp {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
    #[cfg(windows)]
    created: Option<SystemTime>,
    #[cfg(windows)]
    file_attributes: u32,
}

#[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
impl FontFileStamp {
    fn from_path(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        let modified = metadata.modified().ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            Some(Self {
                len: metadata.len(),
                modified,
                dev: metadata.dev(),
                ino: metadata.ino(),
                ctime: metadata.ctime(),
                ctime_nsec: metadata.ctime_nsec(),
            })
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt as _;
            Some(Self {
                len: metadata.len(),
                modified,
                created: metadata.created().ok(),
                file_attributes: metadata.file_attributes(),
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            Some(Self {
                len: metadata.len(),
                modified,
            })
        }
    }
}

#[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
struct CachedFontFile {
    stamp: FontFileStamp,
    bytes: Arc<Vec<u8>>,
}

#[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
#[derive(Default)]
struct SharedFontFileCache {
    entries: HashMap<PathBuf, CachedFontFile>,
    lru: VecDeque<PathBuf>,
    total_bytes: usize,
}

#[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
impl SharedFontFileCache {
    fn get(&mut self, path: &Path, stamp: FontFileStamp) -> Option<Arc<Vec<u8>>> {
        let hit = self
            .entries
            .get(path)
            .filter(|entry| entry.stamp == stamp)
            .map(|entry| Arc::clone(&entry.bytes));
        if hit.is_some() {
            if let Some(pos) = self.lru.iter().position(|p| p.as_path() == path) {
                self.lru.remove(pos);
            }
            self.lru.push_back(path.to_path_buf());
        }
        hit
    }

    fn insert(&mut self, path: PathBuf, stamp: FontFileStamp, bytes: Arc<Vec<u8>>) {
        let len = bytes.len();
        if len > MAX_SHARED_FONT_FILE_BYTES || len > MAX_SHARED_FONT_CACHE_BYTES {
            return;
        }
        if let Some(old) = self.entries.remove(&path) {
            self.total_bytes = self.total_bytes.saturating_sub(old.bytes.len());
            if let Some(pos) = self.lru.iter().position(|p| p == &path) {
                self.lru.remove(pos);
            }
        }
        while self.total_bytes.saturating_add(len) > MAX_SHARED_FONT_CACHE_BYTES {
            let Some(oldest) = self.lru.pop_front() else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes.len());
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(len);
        self.lru.push_back(path.clone());
        self.entries.insert(path, CachedFontFile { stamp, bytes });
    }
}

/// Loads a font file into a bounded, metadata-verified process cache so repeated
/// SVG/PDF/raster exports share one backing allocation without copying or re-reading the file.
#[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
pub fn load_shared_font_file(path: &Path) -> Option<Arc<dyn AsRef<[u8]> + Sync + Send>> {
    static CACHE: OnceLock<Mutex<SharedFontFileCache>> = OnceLock::new();
    let before_stamp = FontFileStamp::from_path(path);
    let cache = CACHE.get_or_init(|| Mutex::new(SharedFontFileCache::default()));
    if let Some(stamp) = before_stamp {
        if let Ok(mut guard) = cache.lock() {
            if let Some(bytes) = guard.get(path, stamp) {
                return Some(bytes as Arc<dyn AsRef<[u8]> + Sync + Send>);
            }
        }
    }
    // Never hold the cache lock across filesystem I/O.
    let bytes = Arc::new(std::fs::read(path).ok()?);
    if let Some(stamp) = before_stamp {
        if bytes.len() as u64 == stamp.len && FontFileStamp::from_path(path) == Some(stamp) {
            if let Ok(mut guard) = cache.lock() {
                guard.insert(path.to_path_buf(), stamp, Arc::clone(&bytes));
            }
        }
    }
    Some(bytes as Arc<dyn AsRef<[u8]> + Sync + Send>)
}

/// Returns shared immutable backing bytes for a `fontdb::Source`, using the bounded process file
/// cache for filesystem sources when `system-fonts` is enabled.
#[allow(unreachable_patterns)]
pub fn load_shared_font_source(
    source: &fontdb::Source,
) -> Option<Arc<dyn AsRef<[u8]> + Sync + Send>> {
    match source {
        fontdb::Source::Binary(data) => Some(Arc::clone(data)),
        #[cfg(feature = "memmap-fonts")]
        fontdb::Source::SharedFile(_, data) => Some(Arc::clone(data)),
        #[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
        fontdb::Source::File(path) => load_shared_font_file(path),
        _ => None,
    }
}

impl LoadedFont {
    fn new(id: ID, fontdb: &Database) -> Option<Self> {
        // Share the font data if it is already in memory or cached in the bounded file cache,
        // avoiding redundant disk reads and `.to_vec()` copies across renders.
        let (source, face_index) = fontdb.face_source(id)?;
        let font = if let Some(data) = load_shared_font_source(&source) {
            skrifa::Font::new(data, face_index)
        } else {
            fontdb.with_face_data(id, |data, face_index| {
                skrifa::Font::new(data.to_vec(), face_index)
            })?
        }?;

        Some(Self {
            font,
            instances: HashMap::new(),
            svg: HashMap::new(),
            raster: HashMap::new(),
        })
    }

    pub(crate) fn instance(&mut self, variations: &[FontVariation]) -> &mut LoadedInstance {
        // Layout supplies effective coordinates in tag order. Most glyphs reuse an instance.
        if !self.instances.contains_key(variations) {
            let font = if variations.is_empty() {
                self.font.clone()
            } else {
                self.font
                    .instance_builder()
                    .variations(variations.iter().copied().map(to_skrifa_variation))
                    .build()
            };
            self.instances.insert(
                variations.to_vec(),
                LoadedInstance {
                    font,
                    plans: Vec::new(),
                    outlines: HashMap::new(),
                    colr: HashMap::new(),
                },
            );
        }
        self.instances.get_mut(variations).unwrap()
    }
}

fn to_skrifa_variation(v: FontVariation) -> Variation {
    Variation::new(Tag::from_be_bytes(v.tag), v.value)
}

#[derive(Default)]
struct PathBuilder {
    builder: tiny_skia_path::PathBuilder,
}

impl PathSink for PathBuilder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.builder.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.builder.line_to(x, y);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.builder.quad_to(cx0, cy0, x, y);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.builder.cubic_to(cx0, cy0, cx1, cy1, x, y);
    }

    fn close(&mut self) {
        self.builder.close();
    }
}

pub(crate) struct BoundedOutlineSink<'a, S> {
    pub(crate) sink: S,
    budget: &'a ParseBudget,
    max_units: usize,
    pub(crate) units: usize,
    pub(crate) stopped: bool,
}

impl<'a, S> BoundedOutlineSink<'a, S> {
    pub(crate) fn new(sink: S, budget: &'a ParseBudget) -> Self {
        Self {
            sink,
            budget,
            max_units: budget.remaining_glyph_outline_units().unwrap_or(usize::MAX),
            units: 0,
            stopped: false,
        }
    }

    fn record(&mut self, units: usize) -> bool {
        if self.stopped {
            return false;
        }
        let next = self.units.saturating_add(units);
        if next > self.max_units
            || (self.units / 256 != next / 256 && !self.budget.should_continue())
        {
            self.stopped = true;
            return false;
        }
        self.units = next;
        true
    }
}

impl<S: PathSink> PathSink for BoundedOutlineSink<'_, S> {
    fn move_to(&mut self, x: f32, y: f32) {
        if self.record(1) {
            self.sink.move_to(x, y);
        }
    }

    fn line_to(&mut self, x: f32, y: f32) {
        if self.record(1) {
            self.sink.line_to(x, y);
        }
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        if self.record(2) {
            self.sink.quad_to(cx0, cy0, x, y);
        }
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        if self.record(3) {
            self.sink.curve_to(cx0, cy0, cx1, cy1, x, y);
        }
    }

    fn close(&mut self) {
        if self.record(1) {
            self.sink.close();
        }
    }
}

#[inline(never)]
fn outline(
    font: &skrifa::Font,
    glyph_id: GlyphId,
    budget: &ParseBudget,
) -> Result<(Option<tiny_skia_path::Path>, usize), crate::Error> {
    let Some(outline) = font.outline_glyphs().get(glyph_id.into()) else {
        return Ok((None, 0));
    };
    let mut builder = BoundedOutlineSink::new(PathBuilder::default(), budget);
    let drawn = outline.draw(&DrawOptions::default(), DrawMemory::Scratch, &mut builder);
    if builder.stopped {
        return Err(crate::Error::ElementsLimitReached);
    }
    Ok((
        drawn.ok().and_then(|_| builder.sink.builder.finish()),
        builder.units,
    ))
}

fn raster(
    font: &skrifa::Font,
    glyph_id: GlyphId,
    budget: &ParseBudget,
) -> Result<Option<BitmapImage>, crate::Error> {
    // No size selects the largest image available.
    let Some(image) = font.bitmap_strikes().select_bitmap(glyph_id.into(), None) else {
        return Ok(None);
    };

    // Follows vello:
    // https://github.com/linebender/vello/blob/717a485dabd16249fae739a755a3da3ea4a8f69a/glifo/src/glyph.rs#L1322-L1367
    let (bearing_x, bearing_y) = if is_apple_color_emoji(font) {
        (0.0, -(font.metrics().units_per_em as f32) / 8.0)
    } else {
        (image.x_bearing() as f32, image.y_bearing() as f32)
    };

    Ok(match image.pixels() {
        Pixels::Png(data) => {
            if image.ppem_x() == 0 {
                return Ok(None);
            }
            charge_bitmap_bytes(budget, data.len())?;
            let kind = ImageKind::PNG(Arc::new(data.to_vec()));
            let width = image.width() as f32;
            let height = image.height() as f32;
            let (Some(_), Some(size), Some(abs_bounding_box)) = (
                kind.png_dimensions(),
                Size::from_wh(width, height),
                NonZeroRect::from_xywh(0.0, 0.0, width, height),
            ) else {
                return Ok(None);
            };
            // The strike metrics place the glyph. Consumers use IHDR for decode budgets.
            Some(BitmapImage {
                image: Image {
                    id: String::new(),
                    visible: true,
                    size,
                    rendering_mode: ImageRendering::OptimizeQuality,
                    kind,
                    abs_transform: Transform::default(),
                    abs_bounding_box,
                },
                encoded_bytes: data.len(),
                x: image.inner_x_bearing() as i16,
                y: image.inner_y_bearing() as i16,
                pixels_per_em: image.ppem_x(),
                bearing_x,
                bearing_y,
                is_sbix: image.source() == BitmapSource::Sbix,
            })
        }
        // TODO: implement other bitmap formats
        Pixels::Bgra(_) | Pixels::Mask(_) => None,
    })
}

fn charge_bitmap_bytes(budget: &ParseBudget, length: usize) -> Result<(), crate::Error> {
    if budget
        .limits
        .max_embedded_image_bytes
        .is_some_and(|max| length > max)
        || !budget.charge_image_bytes(length)
    {
        return Err(crate::Error::ElementsLimitReached);
    }
    Ok(())
}

fn is_apple_color_emoji(font: &skrifa::Font) -> bool {
    font.names()
        .get(NameId::POSTSCRIPT_NAME)
        .is_some_and(|name| {
            name.iter()
                .any(|name| name.name().chars().eq("AppleColorEmoji".chars()))
        })
}

fn svg(
    font: &skrifa::Font,
    glyph_id: GlyphId,
    resource_options: &Options,
    budget: &Rc<ParseBudget>,
) -> Result<Option<Node>, crate::Error> {
    // SEE: https://docs.rs/read-fonts/latest/read_fonts/tables/svg/type.Svg.html

    // TODO: Technically not 100% accurate because the SVG format in a OTF font
    // is actually a subset/superset of a normal SVG, but it seems to work fine
    // for Twitter Color Emoji, so might as well use what we already have.

    // TODO: Glyph records can contain the data for multiple glyphs. We should
    // add a cache so we don't need to reparse the data every time.
    let Ok(svg_table) = font.tables().svg() else {
        return Ok(None);
    };
    let Some(image_data) = svg_table.glyph_data(glyph_id.into()) else {
        return Ok(None);
    };
    if resource_options.max_depth == 0 {
        return Err(crate::Error::ElementsLimitReached);
    }

    let per_payload_cap = budget
        .limits
        .max_svgz_bytes
        .min(budget.limits.max_embedded_image_bytes.unwrap_or(usize::MAX));
    let remaining_total = budget.remaining_image_bytes();
    let effective_cap = remaining_total.map_or(per_payload_cap, |rem| per_payload_cap.min(rem));

    #[cfg(feature = "svgz")]
    let decoded_owned;
    let svg_bytes: &[u8] = if image_data.starts_with(&[0x1f, 0x8b]) {
        #[cfg(feature = "svgz")]
        {
            decoded_owned = match crate::parser::decompress_svgz_limited(image_data, effective_cap)
            {
                Ok(data) => data,
                Err(crate::Error::ElementsLimitReached) => {
                    return Err(crate::Error::ElementsLimitReached);
                }
                Err(_) => return Ok(None),
            };
            &decoded_owned
        }
        #[cfg(not(feature = "svgz"))]
        {
            let _ = effective_cap;
            return Ok(None);
        }
    } else {
        if image_data.len() > effective_cap {
            return Err(crate::Error::ElementsLimitReached);
        }
        image_data
    };

    if !budget.charge_image_bytes(svg_bytes.len()) {
        return Err(crate::Error::ElementsLimitReached);
    }

    let Ok(text) = std::str::from_utf8(svg_bytes) else {
        return Ok(None);
    };

    let glyph_options = Tree::nested_options(resource_options);
    let tree = match Tree::from_str_with_budget(text, &glyph_options, Rc::clone(budget), true) {
        Ok(tree) => tree,
        Err(error) if error.is_limit_exceeded() => return Err(crate::Error::ElementsLimitReached),
        Err(_) => return Ok(None),
    };

    // Twitter Color Emoji seems to always have one SVG record per glyph,
    // while Noto Color Emoji sometimes contains multiple ones. It's kind of hacky,
    // but the best we have for now.
    let Ok(document_list) = svg_table.svg_document_list() else {
        return Ok(None);
    };
    let Some(doc_record) = document_list.document_records().iter().find(|r| {
        (r.start_glyph_id.get().to_u32()..=r.end_glyph_id.get().to_u32()).contains(&glyph_id.0)
    }) else {
        return Ok(None);
    };
    let node = if doc_record.start_glyph_id == doc_record.end_glyph_id {
        Node::Group(Box::new(tree.root))
    } else {
        let Some(node) = tree
            .node_by_id(&format!("glyph{}", glyph_id.0))
            .log_none(|| {
                log::warn!("Failed to find SVG glyph node for glyph {}", glyph_id.0);
            })
            .cloned()
        else {
            return Ok(None);
        };
        node
    };

    Ok(Some(node))
}

fn colr(
    font: &skrifa::Font,
    glyph_id: GlyphId,
    resource_options: &Options,
    budget: &Rc<ParseBudget>,
) -> Result<Option<Tree>, crate::Error> {
    let Some(color_glyph) = font.color_glyphs().get(glyph_id.into()) else {
        return Ok(None);
    };
    if resource_options.max_depth == 0 {
        return Err(crate::Error::ElementsLimitReached);
    }

    let mut svg = XmlWriter::new(xmlwriter::Options::default());

    svg.start_element("svg");
    svg.write_attribute("xmlns", "http://www.w3.org/2000/svg");
    svg.write_attribute("xmlns:xlink", "http://www.w3.org/1999/xlink");

    let mut path_buf = String::with_capacity(256);

    svg.start_element("g");

    let mut glyph_painter = GlyphPainter {
        font,
        svg: &mut svg,
        path_buf: &mut path_buf,
        gradient_index: 1,
        clip_path_index: 1,
        foreground_color: Color::new_rgba(0, 0, 0, 255),
        transform: Matrix::default(),
        outline_transform: Matrix::default(),
        transforms_stack: vec![Matrix::default()],
        clip_stack: Vec::new(),
        budget: budget.as_ref(),
        limit_exceeded: false,
    };

    let painted = color_glyph.paint(&mut glyph_painter);
    if glyph_painter.limit_exceeded {
        return Err(crate::Error::ElementsLimitReached);
    }
    if painted.is_err() {
        return Ok(None);
    }
    svg.end_element();

    let colr_options = Options {
        resources_dir: None,
        image_href_resolver: crate::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        max_depth: resource_options.max_depth.saturating_sub(1),
        ..Options::default()
    };
    match Tree::from_str_with_budget(&svg.end_document(), &colr_options, Rc::clone(budget), true) {
        Ok(tree) => Ok(Some(tree)),
        Err(error) if error.is_limit_exceeded() => Err(crate::Error::ElementsLimitReached),
        Err(_) => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inject_svg_table(base_ttf: &[u8], glyph_id: u16, svg_payload: &[u8]) -> Vec<u8> {
        // OpenType SVG table header (10 bytes) + SVGDocumentList (2 + 12 bytes) + payload.
        let mut svg_table = Vec::with_capacity(24 + svg_payload.len());
        svg_table.extend_from_slice(&0u16.to_be_bytes()); // version
        svg_table.extend_from_slice(&10u32.to_be_bytes()); // svgDocumentListOffset
        svg_table.extend_from_slice(&0u32.to_be_bytes()); // reserved
        svg_table.extend_from_slice(&1u16.to_be_bytes()); // numEntries
        svg_table.extend_from_slice(&glyph_id.to_be_bytes()); // startGlyphID
        svg_table.extend_from_slice(&glyph_id.to_be_bytes()); // endGlyphID
        svg_table.extend_from_slice(&14u32.to_be_bytes()); // svgDocOffset from SVGDocumentList
        svg_table.extend_from_slice(&(svg_payload.len() as u32).to_be_bytes()); // svgDocLength
        svg_table.extend_from_slice(svg_payload);
        inject_font_table(base_ttf, *b"SVG ", svg_table)
    }

    fn inject_font_table(base_ttf: &[u8], new_tag: [u8; 4], data: Vec<u8>) -> Vec<u8> {
        let sfnt_version = &base_ttf[0..4];
        let num_tables = u16::from_be_bytes([base_ttf[4], base_ttf[5]]) as usize;
        let mut tables = Vec::with_capacity(num_tables + 1);
        for i in 0..num_tables {
            let rec = 12 + i * 16;
            let tag: [u8; 4] = base_ttf[rec..rec + 4].try_into().unwrap();
            if tag != new_tag {
                let offset =
                    u32::from_be_bytes(base_ttf[rec + 8..rec + 12].try_into().unwrap()) as usize;
                let length =
                    u32::from_be_bytes(base_ttf[rec + 12..rec + 16].try_into().unwrap()) as usize;
                tables.push((tag, base_ttf[offset..offset + length].to_vec()));
            }
        }
        tables.push((new_tag, data));
        tables.sort_by_key(|(tag, _)| *tag);

        let n = tables.len() as u16;
        let max_pow2 = (n as u32).next_power_of_two() / if n.is_power_of_two() { 1 } else { 2 };
        let search_range = (max_pow2 * 16) as u16;
        let entry_selector = max_pow2.trailing_zeros() as u16;
        let range_shift = n * 16 - search_range;

        let mut out = Vec::new();
        out.extend_from_slice(sfnt_version);
        out.extend_from_slice(&n.to_be_bytes());
        out.extend_from_slice(&search_range.to_be_bytes());
        out.extend_from_slice(&entry_selector.to_be_bytes());
        out.extend_from_slice(&range_shift.to_be_bytes());

        let mut data_offset = 12 + tables.len() * 16;
        let mut directory = Vec::with_capacity(tables.len() * 16);
        let mut body = Vec::new();
        for (tag, data) in &tables {
            let mut sum = 0u32;
            for chunk in data.chunks(4) {
                let mut padded = [0u8; 4];
                padded[..chunk.len()].copy_from_slice(chunk);
                sum = sum.wrapping_add(u32::from_be_bytes(padded));
            }
            directory.extend_from_slice(tag);
            directory.extend_from_slice(&sum.to_be_bytes());
            directory.extend_from_slice(&(data_offset as u32).to_be_bytes());
            directory.extend_from_slice(&(data.len() as u32).to_be_bytes());
            body.extend_from_slice(data);
            let pad = (4 - (data.len() % 4)) % 4;
            body.extend(std::iter::repeat_n(0u8, pad));
            data_offset += data.len() + pad;
        }
        out.extend_from_slice(&directory);
        out.extend_from_slice(&body);
        out
    }

    fn first_mapped_char_and_glyph(ttf: &[u8]) -> (char, u16) {
        let font = skrifa::FontRef::from_index(ttf, 0).unwrap();
        let charmap = skrifa::charmap::Charmap::new(&font);
        for ch in 'A'..='z' {
            if let Some(gid) = charmap.map(ch) {
                if gid.to_u32() != 0 {
                    return (ch, gid.to_u32() as u16);
                }
            }
        }
        panic!("test font must map at least one ASCII letter");
    }

    fn font_family_name(ttf: &[u8]) -> String {
        let mut db = fontdb::Database::new();
        db.load_font_data(ttf.to_vec());
        db.faces().next().unwrap().families[0].0.clone()
    }

    fn tree_has_image(group: &crate::Group) -> bool {
        for node in group.children() {
            match node {
                crate::Node::Image(_) => return true,
                crate::Node::Group(g) if tree_has_image(g) => return true,
                crate::Node::Text(t) if tree_has_image(t.flattened()) => return true,
                _ => {}
            }
        }
        false
    }

    #[test]
    fn bitmap_strikes_share_the_image_budget_on_cache_misses_and_hits() {
        use base64::Engine as _;

        let png = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR4nGNgAAAAAgABSK+kcQAAAABJRU5ErkJggg==")
            .unwrap();
        let base = include_bytes!("../../tests/fonts/slant-only.ttf");
        let (ch, glyph_id) = first_mapped_char_and_glyph(base);
        let font = skrifa::FontRef::from_index(base, 0).unwrap();
        let glyph_count = u32::from(font.maxp().unwrap().num_glyphs());
        // One 24 ppem strike with one PNG glyph, plus empty records for the remaining glyphs.
        let mut table = vec![0, 1, 0, 1, 0, 0, 0, 1, 0, 0, 0, 12, 0, 24, 0, 72];
        let glyph_offset = 4 + 4 * (glyph_count + 1);
        for glyph in 0..=glyph_count {
            let offset = if glyph <= u32::from(glyph_id) {
                glyph_offset
            } else {
                glyph_offset + 8 + png.len() as u32
            };
            table.extend_from_slice(&offset.to_be_bytes());
        }
        table.extend_from_slice(b"\0\0\0\0png ");
        table.extend_from_slice(&png);
        let mut options = Options::default();
        options
            .fontdb_mut()
            .load_font_data(inject_font_table(base, *b"sbix", table));

        let len = png.len();
        let family = font_family_name(base);
        let data = base64::engine::general_purpose::STANDARD.encode(&png);
        let input = |text: &str| {
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                <image width="1" height="1" href="data:image/png;base64,{data}"/>
                <text x="10" y="50" font-family="{family}" font-size="24">{text}</text>
            </svg>"#,
            )
        };
        let repeated = input(&format!("{ch}{ch}"));
        let parse = |document: &str, per_image, total| {
            Tree::from_str_with_limits(
                document,
                &options,
                &crate::ParseLimits {
                    max_embedded_image_bytes: Some(per_image),
                    max_total_embedded_image_bytes: Some(total),
                    ..Default::default()
                },
            )
        };
        let tree = parse(&repeated, len, 3 * len).unwrap();
        let text = tree
            .root()
            .children()
            .iter()
            .find_map(|node| match node {
                Node::Text(text) => Some(text),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            text.flattened()
                .children()
                .iter()
                .filter(|node| { matches!(node, Node::Group(group) if tree_has_image(group)) })
                .count(),
            2
        );
        for (per_image, total) in [(len, 2 * len - 1), (len, 3 * len - 1)] {
            assert!(matches!(
                parse(&repeated, per_image, total),
                Err(crate::Error::ElementsLimitReached)
            ));
        }
        // Isolate the per-image limit from the ordinary data URL in the shared-budget test.
        let glyph_only = input(&ch.to_string())
            .lines()
            .filter(|line| !line.contains("<image"))
            .collect::<String>();
        assert!(matches!(
            parse(&glyph_only, len - 1, len),
            Err(crate::Error::ElementsLimitReached)
        ));
    }

    #[test]
    fn outline_limits_apply_before_path_growth_and_checkpoint_between_cached_glyphs() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let ttf = include_bytes!("../../tests/fonts/slant-only.ttf");
        let (ch, _) = first_mapped_char_and_glyph(ttf);
        let family = font_family_name(ttf);
        let mut opt = Options::default();
        opt.fontdb_mut().load_font_data(ttf.to_vec());
        let input = |letters: &str| {
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="500" height="100"><text x="10" y="50" font-family="{family}">{letters}</text></svg>"#
            )
        };
        let single = input(&ch.to_string());
        let repeated = input(&ch.to_string().repeat(128));
        let budget = ParseBudget::new(&crate::ParseLimits {
            max_glyph_outline_units: Some(10_000),
            ..Default::default()
        });
        let tree = Tree::from_str_with_budget(&single, &opt, Rc::clone(&budget), false).unwrap();
        assert!(matches!(tree.root().children(), [Node::Text(_)]));
        let one_glyph = budget.glyph_outline_units();
        assert!(one_glyph > 1);
        let mut limits = crate::ParseLimits {
            max_glyph_outline_units: Some(one_glyph),
            ..Default::default()
        };
        assert!(Tree::from_str_with_limits(&single, &opt, &limits).is_ok());
        assert!(matches!(
            Tree::from_str_with_limits(&repeated, &opt, &limits),
            Err(crate::Error::ElementsLimitReached)
        ));
        limits.max_glyph_outline_units = Some(one_glyph - 1);
        assert!(matches!(
            Tree::from_str_with_limits(&single, &opt, &limits),
            Err(crate::Error::ElementsLimitReached)
        ));

        let checks = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&checks);
        limits.max_glyph_outline_units = None;
        limits.should_continue = Some(Arc::new(move || {
            counter.fetch_add(1, Ordering::Relaxed) < 8
        }));
        assert!(matches!(
            Tree::from_str_with_limits(&repeated, &opt, &limits),
            Err(crate::Error::ElementsLimitReached)
        ));
        assert_eq!(checks.load(Ordering::Relaxed), 9);
    }

    #[test]
    fn opentype_svg_table_cannot_read_local_filesystem_images() {
        let base_ttf = include_bytes!("../../tests/fonts/slant-only.ttf");
        let (ch, glyph_id) = first_mapped_char_and_glyph(base_ttf);
        let family = font_family_name(base_ttf);

        // 1x1 valid PNG.
        let png_bytes: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let tmp_path = std::env::temp_dir().join(format!(
            "merman-usvg-ot-svg-secret-{}.png",
            std::process::id()
        ));
        std::fs::write(&tmp_path, png_bytes).unwrap();
        let path_str = tmp_path.to_string_lossy().replace('\\', "/");

        let glyph_svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><image width="10" height="10" href="{path_str}"/><rect width="20" height="20" fill="red"/></svg>"#
        );
        let ttf = inject_svg_table(base_ttf, glyph_id, glyph_svg.as_bytes());

        let mut fontdb = fontdb::Database::new();
        fontdb.load_font_data(ttf);
        let fontdb = Arc::new(fontdb);

        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><text x="10" y="50" font-family="{family}" font-size="24">{ch}</text></svg>"#
        );

        let opt = Options {
            resources_dir: tmp_path.parent().map(std::path::Path::to_path_buf),
            ..Options::default()
        };
        let tree = Tree::try_from_str_with_text_fonts(
            &svg,
            &opt,
            crate::ImageHrefPolicy::DataOnly,
            |font_opt| {
                font_opt.fontdb = Arc::clone(&fontdb);
                true
            },
        )
        .unwrap()
        .unwrap();
        let _ = std::fs::remove_file(&tmp_path);

        assert!(
            !tree_has_image(tree.root()),
            "OpenType SVG glyph must never read local filesystem images"
        );
    }

    #[cfg(feature = "svgz")]
    #[test]
    fn opentype_svg_table_rejects_oversized_gzip_payload() {
        use std::io::Write as _;

        let base_ttf = include_bytes!("../../tests/fonts/slant-only.ttf");
        let (ch, glyph_id) = first_mapped_char_and_glyph(base_ttf);
        let family = font_family_name(base_ttf);

        let mut raw_svg =
            String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">"#);
        raw_svg.push_str(&" ".repeat(32 * 1024));
        raw_svg.push_str(r#"<rect width="10" height="10" fill="red"/></svg>"#);

        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(raw_svg.as_bytes()).unwrap();
        let gz_payload = encoder.finish().unwrap();
        assert!(gz_payload.len() < 1024);

        let ttf = inject_svg_table(base_ttf, glyph_id, &gz_payload);
        let mut fontdb = fontdb::Database::new();
        fontdb.load_font_data(ttf);
        let fontdb = Arc::new(fontdb);

        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><text x="10" y="50" font-family="{family}" font-size="24">{ch}</text></svg>"#
        );

        let limits = crate::ParseLimits {
            max_svgz_bytes: 4096,
            ..Default::default()
        };
        let err = Tree::try_from_str_with_text_fonts_and_limits(
            &svg,
            &Options::default(),
            crate::ImageHrefPolicy::DataOnly,
            &limits,
            |font_opt| {
                font_opt.fontdb = Arc::clone(&fontdb);
                true
            },
        )
        .unwrap_err();
        assert!(
            matches!(err, crate::Error::ElementsLimitReached),
            "expected ElementsLimitReached for oversized gzip glyph payload, got {err:?}"
        );

        let direct_err = crate::decompress_svgz_limited(&gz_payload, 4096).unwrap_err();
        assert!(matches!(direct_err, crate::Error::ElementsLimitReached));
    }

    #[test]
    fn opentype_svg_table_rejects_oversized_embedded_data_image() {
        use base64::Engine as _;

        let base_ttf = include_bytes!("../../tests/fonts/slant-only.ttf");
        let (ch, glyph_id) = first_mapped_char_and_glyph(base_ttf);
        let family = font_family_name(base_ttf);

        let payload = vec![0xABu8; 4096];
        let encoded = base64::engine::general_purpose::STANDARD.encode(&payload);
        let glyph_svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><image width="10" height="10" href="data:image/png;base64,{encoded}"/></svg>"#
        );
        let ttf = inject_svg_table(base_ttf, glyph_id, glyph_svg.as_bytes());
        let mut fontdb = fontdb::Database::new();
        fontdb.load_font_data(ttf);
        let fontdb = Arc::new(fontdb);

        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><text x="10" y="50" font-family="{family}" font-size="24">{ch}</text></svg>"#
        );

        let limits = crate::ParseLimits {
            max_embedded_image_bytes: Some(1024),
            ..Default::default()
        };
        let err = Tree::try_from_str_with_text_fonts_and_limits(
            &svg,
            &Options::default(),
            crate::ImageHrefPolicy::DataOnly,
            &limits,
            |font_opt| {
                font_opt.fontdb = Arc::clone(&fontdb);
                true
            },
        )
        .unwrap_err();
        assert!(
            matches!(err, crate::Error::ElementsLimitReached),
            "expected ElementsLimitReached for oversized embedded data image in glyph, got {err:?}"
        );
    }

    #[test]
    fn opentype_svg_nested_images_share_the_parent_budget_and_report_limits() {
        use base64::Engine as _;

        let nested_image = |child: &str| {
            let encoded = base64::engine::general_purpose::STANDARD.encode(child);
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><image width="100" height="100" href="data:image/svg+xml;base64,{encoded}"/><rect width="10" height="10"/></svg>"#,
            )
        };
        let leaf = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><g><g><g><rect width="100" height="100"/></g></g></g></svg>"#;
        let child = nested_image(leaf);
        let glyph_svg = nested_image(&child);
        let base_ttf = include_bytes!("../../tests/fonts/slant-only.ttf");
        let (ch, glyph_id) = first_mapped_char_and_glyph(base_ttf);
        let family = font_family_name(base_ttf);
        let mut fontdb = fontdb::Database::new();
        fontdb.load_font_data(inject_svg_table(base_ttf, glyph_id, glyph_svg.as_bytes()));
        let input = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><text x="10" y="50" font-family="{family}" font-size="24">{ch}</text></svg>"#,
        );
        let total = glyph_svg.len() + child.len() + leaf.len();
        let mut limits = crate::ParseLimits {
            max_total_embedded_image_bytes: Some(total),
            ..Default::default()
        };
        let mut options = Options {
            fontdb: Arc::new(fontdb),
            ..Options::default()
        };
        let tree = Tree::from_str_with_limits(&input, &options, &limits).unwrap();
        assert!(tree_has_image(tree.root()));

        limits.max_total_embedded_image_bytes = Some(total - 1);
        assert!(matches!(
            Tree::from_str_with_limits(&input, &options, &limits),
            Err(crate::Error::ElementsLimitReached)
        ));

        limits.max_total_embedded_image_bytes = Some(total);
        options.max_depth = 6;
        assert!(matches!(
            Tree::from_str_with_limits(&input, &options, &limits),
            Err(crate::Error::ElementsLimitReached)
        ));
    }

    #[test]
    fn opentype_svg_glyph_cache_hits_enforce_total_embedded_image_budget() {
        let glyph_svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><rect width="100" height="100"/></svg>"#;
        let base_ttf = include_bytes!("../../tests/fonts/slant-only.ttf");
        let (ch, glyph_id) = first_mapped_char_and_glyph(base_ttf);
        let family = font_family_name(base_ttf);
        let mut fontdb = fontdb::Database::new();
        fontdb.load_font_data(inject_svg_table(base_ttf, glyph_id, glyph_svg.as_bytes()));
        let options = Options {
            fontdb: Arc::new(fontdb),
            ..Options::default()
        };
        let repeated = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><text x="10" y="50" font-family="{family}" font-size="24">{ch}{ch}{ch}</text></svg>"#,
        );
        let one_glyph_bytes = glyph_svg.len();
        let limits_ok = crate::ParseLimits {
            max_total_embedded_image_bytes: Some(one_glyph_bytes * 3),
            ..Default::default()
        };
        assert!(Tree::from_str_with_limits(&repeated, &options, &limits_ok).is_ok());

        let limits_tight = crate::ParseLimits {
            max_total_embedded_image_bytes: Some(one_glyph_bytes * 2),
            ..Default::default()
        };
        assert!(matches!(
            Tree::from_str_with_limits(&repeated, &options, &limits_tight),
            Err(crate::Error::ElementsLimitReached)
        ));
    }

    #[test]
    fn opentype_svg_and_bitmap_glyphs_honor_span_visibility_hidden() {
        use base64::Engine as _;

        fn all_leaf_nodes_hidden(group: &crate::Group) -> (usize, bool) {
            let mut count = 0;
            let mut all_hidden = true;
            for node in group.children() {
                match node {
                    crate::Node::Path(p) => {
                        count += 1;
                        all_hidden &= !p.is_visible();
                    }
                    crate::Node::Image(img) => {
                        count += 1;
                        all_hidden &= !img.is_visible();
                    }
                    crate::Node::Group(g) => {
                        let (c, h) = all_leaf_nodes_hidden(g);
                        count += c;
                        all_hidden &= h;
                    }
                    crate::Node::Text(t) => {
                        let (c, h) = all_leaf_nodes_hidden(t.flattened());
                        count += c;
                        all_hidden &= h;
                    }
                }
            }
            (count, all_hidden)
        }

        let base_ttf = include_bytes!("../../tests/fonts/slant-only.ttf");
        let (ch, glyph_id) = first_mapped_char_and_glyph(base_ttf);
        let family = font_family_name(base_ttf);

        // OpenType SVG glyph with visibility="hidden"
        let glyph_svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><rect width="100" height="100"/></svg>"#;
        let mut svg_fontdb = fontdb::Database::new();
        svg_fontdb.load_font_data(inject_svg_table(base_ttf, glyph_id, glyph_svg.as_bytes()));
        let svg_opts = Options {
            fontdb: Arc::new(svg_fontdb),
            ..Options::default()
        };
        let input = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><text visibility="hidden" x="10" y="50" font-family="{family}" font-size="24">{ch}</text></svg>"#,
        );
        let tree = Tree::from_str(&input, &svg_opts).unwrap();
        let (count, hidden) = all_leaf_nodes_hidden(tree.root());
        assert!(
            count > 0 && hidden,
            "OpenType SVG glyph must honor visibility=hidden"
        );

        // Bitmap sbix glyph with visibility="hidden"
        let png = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR4nGNgAAAAAgABSK+kcQAAAABJRU5ErkJggg==")
            .unwrap();
        let font = skrifa::FontRef::from_index(base_ttf, 0).unwrap();
        let glyph_count = u32::from(font.maxp().unwrap().num_glyphs());
        let mut table = vec![0, 1, 0, 1, 0, 0, 0, 1, 0, 0, 0, 12, 0, 24, 0, 72];
        let glyph_offset = 4 + 4 * (glyph_count + 1);
        for glyph in 0..=glyph_count {
            let offset = if glyph <= u32::from(glyph_id) {
                glyph_offset
            } else {
                glyph_offset + 8 + png.len() as u32
            };
            table.extend_from_slice(&offset.to_be_bytes());
        }
        table.extend_from_slice(&0i16.to_be_bytes());
        table.extend_from_slice(&0i16.to_be_bytes());
        table.extend_from_slice(b"png ");
        table.extend_from_slice(&png);
        let mut bmp_fontdb = fontdb::Database::new();
        bmp_fontdb.load_font_data(inject_font_table(base_ttf, *b"sbix", table));
        let bmp_opts = Options {
            fontdb: Arc::new(bmp_fontdb),
            ..Options::default()
        };
        let bmp_tree = Tree::from_str(&input, &bmp_opts).unwrap();
        let (bmp_count, bmp_hidden) = all_leaf_nodes_hidden(bmp_tree.root());
        assert!(
            bmp_count > 0 && bmp_hidden,
            "bitmap sbix glyph must honor visibility=hidden"
        );
    }
}
