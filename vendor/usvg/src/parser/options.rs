// Copyright 2018 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#[cfg(feature = "text")]
use std::sync::Arc;

#[cfg(feature = "text")]
use crate::FontResolver;
use crate::{ImageHrefResolver, ImageRendering, ShapeRendering, Size, TextRendering};

/// The default nesting limit when parsing.
pub const DEFAULT_MAX_DEPTH: u32 = 1024;

/// Default maximum uncompressed size in bytes accepted for SVGZ and OpenType SVG glyph payloads.
pub const DEFAULT_MAX_SVGZ_BYTES: usize = 16 * 1024 * 1024;

/// Default maximum decoded size in bytes accepted for a single embedded data-URL image.
pub const DEFAULT_MAX_EMBEDDED_IMAGE_BYTES: usize = 16 * 1024 * 1024;

/// Default maximum aggregate decoded bytes accepted across embedded images and OpenType SVG glyphs.
pub const DEFAULT_MAX_TOTAL_EMBEDDED_IMAGE_BYTES: usize = 32 * 1024 * 1024;

/// Processing options.
#[derive(Debug)]
pub struct Options<'a> {
    /// Directory that will be used during relative paths resolving.
    ///
    /// Expected to be the same as the directory that contains the SVG file,
    /// but can be set to any.
    ///
    /// Default: `None`
    pub resources_dir: Option<std::path::PathBuf>,

    /// Target DPI.
    ///
    /// Impacts units conversion.
    ///
    /// Default: 96.0
    pub dpi: f32,

    /// A default font family.
    ///
    /// Will be used when no `font-family` attribute is set in the SVG.
    ///
    /// Default: Times New Roman
    pub font_family: String,

    /// A default font size.
    ///
    /// Will be used when no `font-size` attribute is set in the SVG.
    ///
    /// Default: 12
    pub font_size: f32,

    /// A list of languages.
    ///
    /// Will be used to resolve a `systemLanguage` conditional attribute.
    ///
    /// Format: en, en-US.
    ///
    /// Default: `[en]`
    pub languages: Vec<String>,

    /// Specifies the default shape rendering method.
    ///
    /// Will be used when an SVG element's `shape-rendering` property is set to `auto`.
    ///
    /// Default: GeometricPrecision
    pub shape_rendering: ShapeRendering,

    /// Specifies the default text rendering method.
    ///
    /// Will be used when an SVG element's `text-rendering` property is set to `auto`.
    ///
    /// Default: OptimizeLegibility
    pub text_rendering: TextRendering,

    /// Specifies the default image rendering method.
    ///
    /// Will be used when an SVG element's `image-rendering` property is set to `auto`.
    ///
    /// Default: OptimizeQuality
    pub image_rendering: ImageRendering,

    /// Default viewport size to assume if there is no `viewBox` attribute and
    /// the `width` or `height` attributes are relative.
    ///
    /// Default: `(100, 100)`
    pub default_size: Size,

    /// Specifies the way `xlink:href` in `<image>` elements should be handled.
    ///
    /// Default: see type's documentation for details
    pub image_href_resolver: ImageHrefResolver<'a>,

    /// Specifies how fonts should be resolved and loaded.
    #[cfg(feature = "text")]
    pub font_resolver: FontResolver<'a>,

    /// Optional shaping language and font instance or missing-cluster resolvers.
    #[cfg(feature = "text")]
    pub text_fallback: crate::TextFallback<'a>,

    /// A database of fonts usable by text.
    ///
    /// This is a base database. If a custom `font_resolver` is specified,
    /// additional fonts can be loaded during parsing. Those will be added to a
    /// copy of this database. The full database containing all fonts referenced
    /// in a `Tree` becomes available as [`Tree::fontdb`](crate::Tree::fontdb)
    /// after parsing. If no fonts were loaded dynamically, that database will
    /// be the same as this one.
    #[cfg(feature = "text")]
    pub fontdb: Arc<fontdb::Database>,
    /// A CSS stylesheet that should be injected into the SVG. Can be used to overwrite
    /// certain attributes.
    pub style_sheet: Option<String>,

    /// The maximum nesting allowed while parsing. If this limit is exceeded,
    /// the parser will return an error.
    pub max_depth: u32,
}

/// Additional resource controls for SVG parsing, shared by built-in nested images and glyphs.
#[derive(Clone)]
#[non_exhaustive]
pub struct ParseLimits {
    /// Maximum uncompressed bytes accepted when decoding SVGZ or OpenType `SVG ` glyph payloads.
    ///
    /// Default: `DEFAULT_MAX_SVGZ_BYTES` (16 MiB)
    pub max_svgz_bytes: usize,

    /// Maximum decoded bytes accepted for one embedded data-URL image or OpenType `SVG ` glyph.
    ///
    /// Default: `Some(DEFAULT_MAX_EMBEDDED_IMAGE_BYTES)` (16 MiB)
    pub max_embedded_image_bytes: Option<usize>,

    /// Maximum aggregate decoded bytes accepted across embedded data-URL images and OpenType `SVG ` glyphs.
    ///
    /// The built-in image resolver shares this budget across nested documents. For embedded
    /// SVGZ images, the budget includes the expansion even if the decoded SVG is invalid.
    ///
    /// Default: `Some(DEFAULT_MAX_TOTAL_EMBEDDED_IMAGE_BYTES)` (32 MiB)
    pub max_total_embedded_image_bytes: Option<usize>,
    /// Maximum cumulative points and close commands expanded from font glyphs.
    pub max_glyph_outline_units: Option<usize>,

    /// Returns `false` to abort conversion at a checkpoint.
    pub should_continue: Option<std::sync::Arc<dyn Fn() -> bool + Send + Sync>>,
}

impl std::fmt::Debug for ParseLimits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParseLimits")
            .field("max_svgz_bytes", &self.max_svgz_bytes)
            .field("max_embedded_image_bytes", &self.max_embedded_image_bytes)
            .field(
                "max_total_embedded_image_bytes",
                &self.max_total_embedded_image_bytes,
            )
            .field("max_glyph_outline_units", &self.max_glyph_outline_units)
            .finish_non_exhaustive()
    }
}

impl Default for ParseLimits {
    fn default() -> Self {
        Self {
            max_svgz_bytes: DEFAULT_MAX_SVGZ_BYTES,
            max_embedded_image_bytes: Some(DEFAULT_MAX_EMBEDDED_IMAGE_BYTES),
            max_total_embedded_image_bytes: Some(DEFAULT_MAX_TOTAL_EMBEDDED_IMAGE_BYTES),
            max_glyph_outline_units: None,
            should_continue: None,
        }
    }
}

#[cfg(feature = "text")]
impl<'a> Options<'a> {
    /// Installs a missing-cluster selector and a default language for untagged text.
    pub fn set_text_fallback(
        &mut self,
        language: Option<String>,
        select: Option<crate::ClusterFallbackFn<'a>>,
    ) {
        self.text_fallback.language = language;
        self.text_fallback.select = select;
    }

    /// Installs instance-aware primary and missing-cluster selectors.
    ///
    /// Each installed selector supersedes the legacy selector for that role.
    /// The default language is still set by [`Self::set_text_fallback`].
    pub fn set_font_instances(
        &mut self,
        select: Option<crate::FontInstanceSelectionFn<'a>>,
        fallback: Option<crate::FontInstanceFallbackFn<'a>>,
    ) {
        self.text_fallback.select_instance = select;
        self.text_fallback.fallback_instance = fallback;
    }
}

impl Default for Options<'_> {
    fn default() -> Options<'static> {
        Options {
            resources_dir: None,
            dpi: 96.0,
            // Default font is user-agent dependent so we can use whichever we like.
            font_family: "Times New Roman".to_owned(),
            font_size: 12.0,
            languages: vec!["en".to_string()],
            shape_rendering: ShapeRendering::default(),
            text_rendering: TextRendering::default(),
            image_rendering: ImageRendering::default(),
            default_size: Size::from_wh(100.0, 100.0).unwrap(),
            image_href_resolver: ImageHrefResolver::default(),
            #[cfg(feature = "text")]
            font_resolver: FontResolver::default(),
            #[cfg(feature = "text")]
            text_fallback: crate::TextFallback::default(),
            #[cfg(feature = "text")]
            fontdb: Arc::new(fontdb::Database::new()),
            style_sheet: None,
            max_depth: DEFAULT_MAX_DEPTH,
        }
    }
}

impl Options<'_> {
    /// Converts a relative path into absolute relative to the SVG file itself.
    ///
    /// If `Options::resources_dir` is not set, returns itself.
    pub fn get_abs_path(&self, rel_path: &std::path::Path) -> std::path::PathBuf {
        match self.resources_dir {
            Some(ref dir) => dir.join(rel_path),
            None => rel_path.into(),
        }
    }

    /// Mutably acquires the database.
    ///
    /// This clones the database if it is currently shared.
    #[cfg(feature = "text")]
    pub fn fontdb_mut(&mut self) -> &mut fontdb::Database {
        Arc::make_mut(&mut self.fontdb)
    }
}
