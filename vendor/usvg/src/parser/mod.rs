// Copyright 2018 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::cell::Cell;
use std::rc::Rc;

mod clippath;
pub(crate) mod converter;
mod filter;
mod image;
pub(crate) mod marker;
mod mask;
mod options;
mod paint_server;
mod shapes;
mod style;
mod svgtree;
mod switch;
mod text;
mod units;
mod use_node;

#[cfg(feature = "text")]
pub use image::ImageHrefPolicy;
pub use image::{ImageHrefDataResolverFn, ImageHrefResolver, ImageHrefStringResolverFn};
pub use options::{
    DEFAULT_MAX_DEPTH, DEFAULT_MAX_EMBEDDED_IMAGE_BYTES, DEFAULT_MAX_SVGZ_BYTES,
    DEFAULT_MAX_TOTAL_EMBEDDED_IMAGE_BYTES, Options, ParseLimits, Resolvers,
};
#[cfg(feature = "writer")]
pub(crate) use svgtree::{AId, EId};

/// List of all errors.
#[derive(Debug)]
pub enum Error {
    /// Only UTF-8 content are supported.
    NotAnUtf8Str,

    /// `svgz` feature is required to parse SVGZ data.
    SvgzFeatureNotEnabled,

    /// Compressed SVG must use the GZip algorithm.
    MalformedGZip,

    /// We do not allow SVGZ data that decompresses past the decompression limit for security reasons.
    SvgzDecompressionLimitReached,

    /// SVG conversion reached a resource ceiling or was stopped by a progress hook.
    ElementsLimitReached,

    /// SVG doesn't have a valid size.
    ///
    /// Occurs when width and/or height are <= 0.
    ///
    /// Also occurs if width, height and viewBox are not set.
    InvalidSize,

    /// Failed to parse an SVG data.
    ParsingFailed(roxmltree::Error),
}

impl From<roxmltree::Error> for Error {
    fn from(e: roxmltree::Error) -> Self {
        Error::ParsingFailed(e)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match *self {
            Error::NotAnUtf8Str => {
                write!(f, "provided data has not an UTF-8 encoding")
            }
            Self::SvgzFeatureNotEnabled => {
                write!(f, "enable svgz cargo feature to decode SVGZ data")
            }
            Error::MalformedGZip => {
                write!(f, "provided data has a malformed GZip content")
            }
            Error::SvgzDecompressionLimitReached => {
                write!(f, "the maximum decompressed SVGZ size has been reached")
            }
            Error::ElementsLimitReached => {
                write!(f, "the maximum number of SVG elements has been reached")
            }
            Error::InvalidSize => {
                write!(f, "SVG has an invalid size")
            }
            Error::ParsingFailed(ref e) => {
                write!(f, "SVG data parsing failed cause {}", e)
            }
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    pub(crate) fn is_limit_exceeded(&self) -> bool {
        matches!(
            self,
            Self::ElementsLimitReached
                | Self::SvgzDecompressionLimitReached
                | Self::ParsingFailed(roxmltree::Error::NodesLimitReached)
        )
    }
}

#[inline]
pub(crate) fn checked_bbox_transform(
    rect: crate::NonZeroRect,
    bbox: crate::NonZeroRect,
) -> Option<crate::NonZeroRect> {
    let x = rect.x() * bbox.width() + bbox.x();
    let y = rect.y() * bbox.height() + bbox.y();
    let w = rect.width() * bbox.width();
    let h = rect.height() * bbox.height();
    crate::NonZeroRect::from_xywh(x, y, w, h)
}

#[inline]
pub(crate) fn size_to_non_zero_rect(size: crate::Size) -> Option<crate::NonZeroRect> {
    crate::NonZeroRect::from_xywh(0.0, 0.0, size.width(), size.height())
}

pub(crate) trait OptionLog {
    fn log_none<F: FnOnce()>(self, f: F) -> Self;
}

impl<T> OptionLog for Option<T> {
    #[inline]
    fn log_none<F: FnOnce()>(self, f: F) -> Self {
        self.or_else(|| {
            f();
            None
        })
    }
}

#[derive(Default)]
pub(crate) struct ParseBudget {
    pub(crate) limits: ParseLimits,
    embedded_image_bytes: Cell<usize>,
    #[cfg(feature = "text")]
    glyph_outline_units: Cell<usize>,
}

impl ParseBudget {
    pub(crate) fn new(limits: &ParseLimits) -> Rc<Self> {
        Rc::new(Self {
            limits: limits.clone(),
            ..Self::default()
        })
    }

    pub(crate) fn should_continue(&self) -> bool {
        self.limits
            .should_continue
            .as_ref()
            .is_none_or(|check| check())
    }

    #[cfg(feature = "text")]
    pub(crate) fn embedded_image_bytes(&self) -> usize {
        self.embedded_image_bytes.get()
    }

    pub(crate) fn remaining_image_bytes(&self) -> Option<usize> {
        self.limits
            .max_total_embedded_image_bytes
            .map(|max| max.saturating_sub(self.embedded_image_bytes.get()))
    }

    pub(crate) fn charge_image_bytes(&self, additional: usize) -> bool {
        Self::charge(
            &self.embedded_image_bytes,
            self.limits.max_total_embedded_image_bytes,
            additional,
        )
    }

    #[cfg(feature = "text")]
    pub(crate) fn glyph_outline_units(&self) -> usize {
        self.glyph_outline_units.get()
    }

    #[cfg(feature = "text")]
    pub(crate) fn remaining_glyph_outline_units(&self) -> Option<usize> {
        self.limits
            .max_glyph_outline_units
            .map(|max| max.saturating_sub(self.glyph_outline_units.get()))
    }

    #[cfg(feature = "text")]
    pub(crate) fn charge_glyph_outline(&self, additional: usize) -> bool {
        Self::charge(
            &self.glyph_outline_units,
            self.limits.max_glyph_outline_units,
            additional,
        )
    }

    fn charge(used: &Cell<usize>, max: Option<usize>, additional: usize) -> bool {
        let Some(max) = max else {
            return true;
        };
        let Some(next) = used
            .get()
            .checked_add(additional)
            .filter(|&next| next <= max)
        else {
            return false;
        };
        used.set(next);
        true
    }
}

impl crate::Tree {
    /// Parses `Tree` from an SVG data.
    ///
    /// Can contain an SVG string or a gzip compressed data.
    pub fn from_data(data: &[u8], opt: &Options, resolvers: &Resolvers) -> Result<Self, Error> {
        Self::from_data_with_limits(data, opt, resolvers, &ParseLimits::default())
    }

    /// Parses SVG or SVGZ with explicit conversion limits.
    pub fn from_data_with_limits(
        data: &[u8],
        opt: &Options,
        resolvers: &Resolvers,
        limits: &ParseLimits,
    ) -> Result<Self, Error> {
        if limits
            .should_continue
            .as_ref()
            .is_some_and(|check| !check())
        {
            return Err(Error::ElementsLimitReached);
        }
        let decoded = decode_svg_data(data, limits.max_svgz_bytes)?;
        let text = std::str::from_utf8(&decoded).map_err(|_| Error::NotAnUtf8Str)?;
        Self::from_str_with_limits(text, opt, resolvers, limits)
    }

    /// Similar to the `from_data` method, except that it ignores all `image` elements linking to
    /// external files, as required by the SVG specification when SVG files are loaded
    /// for `<image href="..." />` tags.
    pub fn from_data_nested(
        data: &[u8],
        opt: &Options,
        resolvers: &Resolvers,
    ) -> Result<Self, Error> {
        if opt.max_depth == 0 {
            return Err(Error::ElementsLimitReached);
        }
        Self::from_data(
            data,
            &Self::nested_options(opt),
            &Self::nested_resolvers(resolvers),
        )
    }

    pub(crate) fn from_str_with_budget(
        text: &str,
        opt: &Options,
        resolvers: &Resolvers,
        budget: Rc<ParseBudget>,
        #[cfg(feature = "text")] builtin_data_only_images: bool,
    ) -> Result<Self, Error> {
        if !budget.should_continue() {
            return Err(Error::ElementsLimitReached);
        }
        let doc = parse_document(text, opt)?;
        let mut cache = converter::Cache::new(&doc, budget);
        #[cfg(feature = "text")]
        {
            cache.builtin_data_only_images = builtin_data_only_images;
        }
        converter::convert_doc_with_cache(&mut cache, opt, resolvers)
    }

    pub(crate) fn nested_options(opt: &Options) -> Options {
        Options {
            resources_dir: None,
            dpi: opt.dpi,
            font_family: opt.font_family.clone(),
            font_size: opt.font_size,
            languages: opt.languages.clone(),
            shape_rendering: opt.shape_rendering,
            text_rendering: opt.text_rendering,
            image_rendering: opt.image_rendering,
            default_size: opt.default_size,
            max_depth: opt.max_depth.saturating_sub(1),
            style_sheet: None,
        }
    }

    pub(crate) fn nested_resolvers<'a>(resolvers: &'a Resolvers<'a>) -> Resolvers<'a> {
        let resolve_data = &resolvers.image_href.resolve_data;
        Resolvers {
            image_href: ImageHrefResolver {
                resolve_data: Box::new(move |a, b, c, d| resolve_data(a, b, c, d)),
                // External images should be ignored.
                resolve_string: Box::new(|_, _, _| None),
            },
            #[cfg(feature = "text")]
            font: resolvers.font,
        }
    }

    /// Parses `Tree` from an SVG string.
    pub fn from_str(text: &str, opt: &Options, resolvers: &Resolvers) -> Result<Self, Error> {
        Self::from_str_with_limits(text, opt, resolvers, &ParseLimits::default())
    }

    /// Parses SVG text with explicit conversion limits.
    pub fn from_str_with_limits(
        text: &str,
        opt: &Options,
        resolvers: &Resolvers,
        limits: &ParseLimits,
    ) -> Result<Self, Error> {
        Self::from_str_with_budget(
            text,
            opt,
            resolvers,
            ParseBudget::new(limits),
            #[cfg(feature = "text")]
            false,
        )
    }

    /// Parses an SVG once and configures fonts at the first nonempty text span selected
    /// for conversion, after reference expansion and whitespace trimming.
    ///
    /// Only the default font family and font resolver supplied by `configure` are used.
    /// If no text needs fonts, `configure` is not called. Returning `None` declines
    /// conversion and the method returns `Ok(None)` without publishing a partial tree.
    /// Built-in SVG images share this configuration. With [`ImageHrefPolicy::Configured`],
    /// each custom resolver supplies its finished image and controls any nested parsing.
    #[cfg(feature = "text")]
    pub fn try_from_str_with_text_fonts<'a>(
        text: &str,
        opt: &Options,
        resolvers: &Resolvers,
        images: ImageHrefPolicy,
        configure: impl FnOnce(&mut Options) -> Option<Box<dyn crate::FontResolver + 'a>>,
    ) -> Result<Option<Self>, Error> {
        Self::try_from_str_with_text_fonts_and_limits(
            text,
            opt,
            resolvers,
            images,
            &ParseLimits::default(),
            configure,
        )
    }

    /// Configures fonts on demand and applies explicit limits across conversion and built-in images.
    #[cfg(feature = "text")]
    pub fn try_from_str_with_text_fonts_and_limits<'a>(
        text: &str,
        opt: &Options,
        resolvers: &Resolvers,
        images: ImageHrefPolicy,
        limits: &ParseLimits,
        configure: impl FnOnce(&mut Options) -> Option<Box<dyn crate::FontResolver + 'a>>,
    ) -> Result<Option<Self>, Error> {
        let configure = std::cell::Cell::new(Some(configure));
        let initialize = || {
            let mut options = Options::default();
            let resolver = configure.take()?(&mut options)?;
            Some((options, resolver))
        };
        let session = converter::TextFontSession::new(&initialize);
        let tree = Self::from_str_with_session(
            text,
            opt,
            resolvers,
            &session,
            images,
            ParseBudget::new(limits),
        )?;
        Ok((!session.declined()).then_some(tree))
    }

    #[cfg(feature = "text")]
    pub(crate) fn from_str_with_session(
        text: &str,
        opt: &Options,
        resolvers: &Resolvers,
        session: &dyn converter::TextFontSessionAccess,
        images: ImageHrefPolicy,
        budget: Rc<ParseBudget>,
    ) -> Result<Self, Error> {
        if !budget.should_continue() {
            return Err(Error::ElementsLimitReached);
        }
        let doc = parse_document(text, opt)?;
        let mut cache = converter::Cache::new(&doc, budget);
        cache.text_font_session = Some((session, images));
        converter::convert_doc_with_cache(&mut cache, opt, resolvers)
    }

    /// Parses a metric probe and also resolves the metric bbox x of its end-anchored twin.
    ///
    /// The targeted text must be a single horizontal, start-anchored chunk without `textLength`.
    /// Returns `Ok(None)` for unsupported text. The second result is absent if the end anchor
    /// would be pruned. The normal tree contains only the input text at its original anchor.
    #[cfg(feature = "text")]
    pub fn try_from_str_with_text_anchor_probe(
        source: impl FnOnce() -> String,
        opt: &Options,
        resolvers: &Resolvers,
        id: &str,
    ) -> Result<Option<(Self, Option<f32>)>, Error> {
        let source = source();
        let doc = parse_document(&source, opt)?;
        let mut cache = converter::Cache::new(&doc, Rc::default());
        cache.text_anchor_probe = Some(converter::TextAnchorProbe {
            id: id.into(),
            supported: true,
            end_x: None,
        });
        let tree = converter::convert_doc_with_cache(&mut cache, opt, resolvers)?;
        Ok(cache
            .text_anchor_probe
            .and_then(|probe| probe.supported.then_some((tree, probe.end_x))))
    }

    /// Parses `Tree` from `roxmltree::Document`.
    pub fn from_xmltree(
        doc: &roxmltree::Document,
        opt: &Options,
        resolvers: &Resolvers,
    ) -> Result<Self, Error> {
        let doc = svgtree::Document::parse_tree(doc, opt.style_sheet.as_deref(), opt.max_depth)?;
        self::converter::convert_doc(&doc, opt, resolvers)
    }
}

fn parse_document<'input>(
    text: &'input str,
    opt: &'input Options,
) -> Result<svgtree::Document<'input>, Error> {
    let xml_opt = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    // Drop the XML document before converting the simplified SVG tree.
    let xml = roxmltree::Document::parse_with_options(text, xml_opt)?;
    Ok(svgtree::Document::parse_tree(
        &xml,
        opt.style_sheet.as_deref(),
        opt.max_depth,
    )?)
}

fn decode_svg_data(
    data: &[u8],
    max_svgz_bytes: usize,
) -> Result<std::borrow::Cow<'_, [u8]>, Error> {
    if !data.starts_with(&[0x1f, 0x8b]) {
        return Ok(std::borrow::Cow::Borrowed(data));
    }
    #[cfg(feature = "svgz")]
    {
        decompress_svgz_limited(data, max_svgz_bytes).map(std::borrow::Cow::Owned)
    }
    #[cfg(not(feature = "svgz"))]
    {
        let _ = max_svgz_bytes;
        Err(Error::SvgzFeatureNotEnabled)
    }
}

/// Decompresses an SVGZ file up to [`DEFAULT_MAX_SVGZ_BYTES`].
#[cfg(feature = "svgz")]
pub fn decompress_svgz(data: &[u8]) -> Result<Vec<u8>, Error> {
    decompress_svgz_limited(data, DEFAULT_MAX_SVGZ_BYTES)
}

/// Decompresses an SVGZ file while enforcing an upper bound on uncompressed bytes.
#[cfg(feature = "svgz")]
pub fn decompress_svgz_limited(data: &[u8], max_bytes: usize) -> Result<Vec<u8>, Error> {
    use std::io::Read;

    let decoder = flate2::read::GzDecoder::new(data);
    let limit = (max_bytes as u64).saturating_add(1);
    let mut limited = decoder.take(limit);
    let initial_cap = data.len().saturating_mul(2).min(max_bytes).min(64 * 1024);
    let mut decoded = Vec::with_capacity(initial_cap);
    limited
        .read_to_end(&mut decoded)
        .map_err(|_| Error::MalformedGZip)?;
    if decoded.len() > max_bytes {
        return Err(Error::ElementsLimitReached);
    }
    Ok(decoded)
}

#[cfg(all(test, feature = "svgz"))]
fn decompress_svgz_with_limit(data: &[u8], limit: u64) -> Result<Vec<u8>, Error> {
    use std::io::Read;

    let decoder = flate2::read::GzDecoder::new(data);
    let mut decoded = Vec::with_capacity(data.len().saturating_mul(2).min(64 * 1024));
    decoder
        .take(limit.saturating_add(1))
        .read_to_end(&mut decoded)
        .map_err(|_| Error::MalformedGZip)?;

    if decoded.len() as u64 > limit {
        return Err(Error::SvgzDecompressionLimitReached);
    }

    Ok(decoded)
}

#[cfg(all(test, feature = "svgz"))]
mod tests {
    use super::{Error, decompress_svgz_with_limit};
    use std::io::Write;

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn accepts_data_at_the_limit() {
        let decoded = decompress_svgz_with_limit(&gzip(&[0; 1024]), 1024).unwrap();
        assert_eq!(decoded.len(), 1024);
    }

    #[test]
    fn rejects_data_over_the_limit() {
        let result = decompress_svgz_with_limit(&gzip(&[0; 1025]), 1024);
        assert!(matches!(result, Err(Error::SvgzDecompressionLimitReached)));
    }
}
