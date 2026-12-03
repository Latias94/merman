// Copyright 2026 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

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
use crate::parser::OptionLog;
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
    svg: HashMap<GlyphId, Option<Node>>,
    raster: HashMap<GlyphId, Option<BitmapImage>>,
}

pub(crate) struct LoadedInstance {
    pub(crate) font: skrifa::Font,
    pub(crate) plans: Vec<harfrust::ShapePlan>,
    outlines: HashMap<GlyphId, Option<tiny_skia_path::Path>>,
    colr: HashMap<GlyphId, Option<Tree>>,
}

#[derive(Clone)]
pub(crate) struct BitmapImage {
    pub(crate) image: Image,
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
    ) -> Option<tiny_skia_path::Path> {
        let instance = self.load(id)?.instance(variations);
        instance
            .outlines
            .entry(glyph)
            .or_insert_with(|| outline(&instance.font, glyph))
            .clone()
    }

    pub(crate) fn colr(
        &mut self,
        id: ID,
        glyph: GlyphId,
        variations: &[FontVariation],
        resource_options: &Options,
    ) -> Option<Tree> {
        let loaded = self.load(id)?;
        if loaded.font.color_glyphs().is_empty() {
            return None;
        }

        let instance = loaded.instance(variations);
        instance
            .colr
            .entry(glyph)
            .or_insert_with(|| colr(&instance.font, glyph, resource_options))
            .clone()
    }

    pub(crate) fn svg(
        &mut self,
        id: ID,
        glyph: GlyphId,
        resource_options: &Options,
        embedded_image_bytes: &Arc<AtomicUsize>,
        limit_exceeded: &mut bool,
    ) -> Option<Node> {
        let loaded = self.load(id)?;
        if loaded.font.tables().svg().is_err() {
            return None;
        }

        if let Some(cached) = loaded.svg.get(&glyph) {
            return cached.clone();
        }

        let font = &loaded.font;
        match svg(font, glyph, resource_options, embedded_image_bytes) {
            Ok(node) => {
                loaded.svg.insert(glyph, node.clone());
                node
            }
            Err(crate::Error::ElementsLimitReached) => {
                *limit_exceeded = true;
                None
            }
            Err(_) => {
                loaded.svg.insert(glyph, None);
                None
            }
        }
    }

    pub(crate) fn raster(&mut self, id: ID, glyph: GlyphId) -> Option<BitmapImage> {
        let loaded = self.load(id)?;
        if loaded.font.bitmap_strikes().is_empty() {
            return None;
        }

        let font = &loaded.font;
        loaded
            .raster
            .entry(glyph)
            .or_insert_with(|| raster(font, glyph))
            .clone()
    }
}

impl LoadedFont {
    fn new(id: ID, fontdb: &Database) -> Option<Self> {
        // Share the font data if it is already in memory, otherwise copy it.
        let font = match fontdb.face_source(id)? {
            (fontdb::Source::Binary(data), face_index) => skrifa::Font::new(data, face_index),
            #[cfg(feature = "memmap-fonts")]
            (fontdb::Source::SharedFile(_, data), face_index) => {
                skrifa::Font::new(data, face_index)
            }
            #[allow(unreachable_patterns)]
            _ => fontdb.with_face_data(id, |data, face_index| {
                skrifa::Font::new(data.to_vec(), face_index)
            })?,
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

#[inline(never)]
fn outline(font: &skrifa::Font, glyph_id: GlyphId) -> Option<tiny_skia_path::Path> {
    let outline = font.outline_glyphs().get(glyph_id.into())?;

    let mut builder = PathBuilder::default();
    outline
        .draw(&DrawOptions::default(), DrawMemory::Scratch, &mut builder)
        .ok()?;

    builder.builder.finish()
}

fn raster(font: &skrifa::Font, glyph_id: GlyphId) -> Option<BitmapImage> {
    // No size selects the largest image available.
    let image = font.bitmap_strikes().select_bitmap(glyph_id.into(), None)?;

    // Follows vello:
    // https://github.com/linebender/vello/blob/717a485dabd16249fae739a755a3da3ea4a8f69a/glifo/src/glyph.rs#L1322-L1367
    let (bearing_x, bearing_y) = if is_apple_color_emoji(font) {
        (0.0, -(font.metrics().units_per_em as f32) / 8.0)
    } else {
        (image.x_bearing() as f32, image.y_bearing() as f32)
    };

    match image.pixels() {
        Pixels::Png(data) => Some(BitmapImage {
            image: Image {
                id: String::new(),
                visible: true,
                size: Size::from_wh(image.width() as f32, image.height() as f32)?,
                rendering_mode: ImageRendering::OptimizeQuality,
                kind: ImageKind::PNG(Arc::new(data.to_vec())),
                abs_transform: Transform::default(),
                abs_bounding_box: NonZeroRect::from_xywh(
                    0.0,
                    0.0,
                    image.width() as f32,
                    image.height() as f32,
                )?,
            },
            x: image.inner_x_bearing() as i16,
            y: image.inner_y_bearing() as i16,
            pixels_per_em: image.ppem_x(),
            bearing_x,
            bearing_y,
            is_sbix: image.source() == BitmapSource::Sbix,
        }),
        // TODO: implement other bitmap formats
        Pixels::Bgra(_) | Pixels::Mask(_) => None,
    }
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
    embedded_image_bytes: &Arc<AtomicUsize>,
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

    let per_payload_cap = resource_options.max_svgz_bytes.min(
        resource_options
            .max_embedded_image_bytes
            .unwrap_or(usize::MAX),
    );
    let remaining_total = resource_options
        .max_total_embedded_image_bytes
        .map(|max_total| max_total.saturating_sub(embedded_image_bytes.load(Ordering::Relaxed)));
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

    if !crate::parser::converter::charge_embedded_image_budget(
        embedded_image_bytes,
        svg_bytes.len(),
        resource_options,
    ) {
        return Err(crate::Error::ElementsLimitReached);
    }

    let Ok(text) = std::str::from_utf8(svg_bytes) else {
        return Ok(None);
    };

    let glyph_options = Tree::nested_options(resource_options);
    let tree = match Tree::from_str_with_budget(
        text,
        &glyph_options,
        Arc::clone(embedded_image_bytes),
        true,
    ) {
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

fn colr(font: &skrifa::Font, glyph_id: GlyphId, resource_options: &Options) -> Option<Tree> {
    let color_glyph = font.color_glyphs().get(glyph_id.into())?;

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
    };

    color_glyph.paint(&mut glyph_painter).ok()?;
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
    Tree::from_str(&svg.end_document(), &colr_options).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inject_svg_table(base_ttf: &[u8], glyph_id: u16, svg_payload: &[u8]) -> Vec<u8> {
        let sfnt_version = &base_ttf[0..4];
        let num_tables = u16::from_be_bytes([base_ttf[4], base_ttf[5]]) as usize;
        let mut tables: Vec<([u8; 4], Vec<u8>)> = Vec::with_capacity(num_tables + 1);
        for i in 0..num_tables {
            let rec = 12 + i * 16;
            let tag: [u8; 4] = base_ttf[rec..rec + 4].try_into().unwrap();
            if &tag == b"SVG " {
                continue;
            }
            let offset =
                u32::from_be_bytes(base_ttf[rec + 8..rec + 12].try_into().unwrap()) as usize;
            let length =
                u32::from_be_bytes(base_ttf[rec + 12..rec + 16].try_into().unwrap()) as usize;
            tables.push((tag, base_ttf[offset..offset + length].to_vec()));
        }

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
        tables.push((*b"SVG ", svg_table));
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

        let mut opt = Options::default();
        opt.resources_dir = tmp_path.parent().map(std::path::Path::to_path_buf);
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

        let mut opt = Options::default();
        opt.max_svgz_bytes = 4096;
        let err = Tree::try_from_str_with_text_fonts(
            &svg,
            &opt,
            crate::ImageHrefPolicy::DataOnly,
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

        let mut opt = Options::default();
        opt.max_embedded_image_bytes = Some(1024);
        let err = Tree::try_from_str_with_text_fonts(
            &svg,
            &opt,
            crate::ImageHrefPolicy::DataOnly,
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
        let mut options = Options {
            max_total_embedded_image_bytes: Some(total),
            fontdb: Arc::new(fontdb),
            ..Options::default()
        };
        let tree = Tree::from_str(&input, &options).unwrap();
        assert!(tree_has_image(tree.root()));

        options.max_total_embedded_image_bytes = Some(total - 1);
        assert!(matches!(
            Tree::from_str(&input, &options),
            Err(crate::Error::ElementsLimitReached)
        ));

        options.max_total_embedded_image_bytes = Some(total);
        options.max_depth = 6;
        assert!(matches!(
            Tree::from_str(&input, &options),
            Err(crate::Error::ElementsLimitReached)
        ));
    }
}
