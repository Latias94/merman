// Copyright 2019 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

pub mod filter;
mod geom;
mod text;

use std::collections::HashSet;
use std::fmt::Display;
use std::sync::{Arc, OnceLock};

pub use strict_num::{self, ApproxEqUlps, NonZeroPositiveF32, NormalizedF32, PositiveF32};

pub use filtra_types;
pub use tiny_skia_path;

pub use self::geom::*;
pub use self::text::*;

use crate::OptionLog;

/// An alias to `NormalizedF32`.
pub type Opacity = NormalizedF32;

// Must not be clone-able to preserve ID uniqueness.
#[derive(Debug)]
pub(crate) struct NonEmptyString(String);

impl NonEmptyString {
    pub(crate) fn new(string: String) -> Option<Self> {
        if string.trim().is_empty() {
            return None;
        }

        Some(NonEmptyString(string))
    }

    pub(crate) fn get(&self) -> &str {
        &self.0
    }

    pub(crate) fn take(self) -> String {
        self.0
    }
}

/// A non-zero `f32`.
///
/// Just like `f32` but immutable and guarantee to never be zero.
#[derive(Clone, Copy, Debug)]
pub struct NonZeroF32(f32);

impl NonZeroF32 {
    /// Creates a new `NonZeroF32` value.
    #[inline]
    pub fn new(n: f32) -> Option<Self> {
        if n.approx_eq_ulps(&0.0, 4) {
            None
        } else {
            Some(NonZeroF32(n))
        }
    }

    /// Returns an underlying value.
    #[inline]
    pub fn get(&self) -> f32 {
        self.0
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Units {
    UserSpaceOnUse,
    ObjectBoundingBox,
}

// `Units` cannot have a default value, because it changes depending on an element.

impl std::fmt::Display for Units {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Units::UserSpaceOnUse => write!(f, "userSpaceOnUse"),
            Units::ObjectBoundingBox => write!(f, "objectBoundingBox"),
        }
    }
}

/// A visibility property.
///
/// `visibility` attribute in the SVG.
#[allow(missing_docs)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Visibility {
    Visible,
    Hidden,
    Collapse,
}

impl Default for Visibility {
    fn default() -> Self {
        Self::Visible
    }
}

/// A shape rendering method.
///
/// `shape-rendering` attribute in the SVG.
#[derive(Clone, Copy, PartialEq, Debug)]
#[allow(missing_docs)]
pub enum ShapeRendering {
    OptimizeSpeed,
    CrispEdges,
    GeometricPrecision,
}

impl ShapeRendering {
    /// Checks if anti-aliasing should be enabled.
    pub fn use_shape_antialiasing(self) -> bool {
        match self {
            ShapeRendering::OptimizeSpeed => false,
            ShapeRendering::CrispEdges => false,
            ShapeRendering::GeometricPrecision => true,
        }
    }
}

impl Default for ShapeRendering {
    fn default() -> Self {
        Self::GeometricPrecision
    }
}

impl std::str::FromStr for ShapeRendering {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "optimizeSpeed" => Ok(ShapeRendering::OptimizeSpeed),
            "crispEdges" => Ok(ShapeRendering::CrispEdges),
            "geometricPrecision" => Ok(ShapeRendering::GeometricPrecision),
            _ => Err("invalid"),
        }
    }
}

/// A text rendering method.
///
/// `text-rendering` attribute in the SVG.
#[allow(missing_docs)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum TextRendering {
    OptimizeSpeed,
    OptimizeLegibility,
    GeometricPrecision,
}

impl Default for TextRendering {
    fn default() -> Self {
        Self::OptimizeLegibility
    }
}

impl std::str::FromStr for TextRendering {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "optimizeSpeed" => Ok(TextRendering::OptimizeSpeed),
            "optimizeLegibility" => Ok(TextRendering::OptimizeLegibility),
            "geometricPrecision" => Ok(TextRendering::GeometricPrecision),
            _ => Err("invalid"),
        }
    }
}

/// An image rendering method.
///
/// `image-rendering` attribute in the SVG.
#[allow(missing_docs)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ImageRendering {
    OptimizeQuality,
    OptimizeSpeed,
    // The following can only appear as presentation attributes.
    Smooth,
    HighQuality,
    CrispEdges,
    Pixelated,
}

impl Default for ImageRendering {
    fn default() -> Self {
        Self::OptimizeQuality
    }
}

impl std::str::FromStr for ImageRendering {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "optimizeQuality" => Ok(ImageRendering::OptimizeQuality),
            "optimizeSpeed" => Ok(ImageRendering::OptimizeSpeed),
            "smooth" => Ok(ImageRendering::Smooth),
            "high-quality" => Ok(ImageRendering::HighQuality),
            "crisp-edges" => Ok(ImageRendering::CrispEdges),
            "pixelated" => Ok(ImageRendering::Pixelated),
            _ => Err("invalid"),
        }
    }
}

/// A blending mode property.
///
/// `mix-blend-mode` attribute in the SVG.
#[allow(missing_docs)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum BlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
    PlusLighter,
}

impl Default for BlendMode {
    fn default() -> Self {
        Self::Normal
    }
}

impl Display for BlendMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let blend_mode = match self {
            BlendMode::Normal => "normal",
            BlendMode::Multiply => "multiply",
            BlendMode::Screen => "screen",
            BlendMode::Overlay => "overlay",
            BlendMode::Darken => "darken",
            BlendMode::Lighten => "lighten",
            BlendMode::ColorDodge => "color-dodge",
            BlendMode::ColorBurn => "color-burn",
            BlendMode::HardLight => "hard-light",
            BlendMode::SoftLight => "soft-light",
            BlendMode::Difference => "difference",
            BlendMode::Exclusion => "exclusion",
            BlendMode::Hue => "hue",
            BlendMode::Saturation => "saturation",
            BlendMode::Color => "color",
            BlendMode::Luminosity => "luminosity",
            BlendMode::PlusLighter => "plus-lighter",
        };
        write!(f, "{blend_mode}")
    }
}

/// A color interpolation mode.
///
/// The default is `ColorInterpolation::LinearRGB`.
#[allow(missing_docs)]
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum ColorInterpolation {
    SRGB,
    #[default]
    LinearRGB,
}

/// A spread method.
///
/// `spreadMethod` attribute in the SVG.
#[allow(missing_docs)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SpreadMethod {
    Pad,
    Reflect,
    Repeat,
}

impl Default for SpreadMethod {
    fn default() -> Self {
        Self::Pad
    }
}

/// A generic gradient.
#[derive(Debug)]
pub struct BaseGradient {
    pub(crate) id: NonEmptyString,
    pub(crate) units: Units, // used only during parsing
    pub(crate) transform: Transform,
    pub(crate) spread_method: SpreadMethod,
    pub(crate) color_interpolation: ColorInterpolation,
    pub(crate) stops: Vec<Stop>,
}

impl BaseGradient {
    /// Element's ID.
    ///
    /// Taken from the SVG itself.
    /// Used only during SVG writing. `resvg` doesn't rely on this property.
    pub fn id(&self) -> &str {
        self.id.get()
    }

    /// Gradient transform.
    ///
    /// `gradientTransform` in SVG.
    pub fn transform(&self) -> Transform {
        self.transform
    }

    /// Gradient spreading method.
    ///
    /// `spreadMethod` in SVG.
    pub fn spread_method(&self) -> SpreadMethod {
        self.spread_method
    }

    /// The color space stop colors are interpolated in.
    pub fn color_interpolation(&self) -> ColorInterpolation {
        self.color_interpolation
    }

    /// A list of `stop` elements.
    pub fn stops(&self) -> &[Stop] {
        &self.stops
    }
}

/// A linear gradient.
///
/// `linearGradient` element in SVG.
#[derive(Debug)]
pub struct LinearGradient {
    pub(crate) base: BaseGradient,
    pub(crate) x1: f32,
    pub(crate) y1: f32,
    pub(crate) x2: f32,
    pub(crate) y2: f32,
}

impl LinearGradient {
    /// `x1` coordinate.
    pub fn x1(&self) -> f32 {
        self.x1
    }

    /// `y1` coordinate.
    pub fn y1(&self) -> f32 {
        self.y1
    }

    /// `x2` coordinate.
    pub fn x2(&self) -> f32 {
        self.x2
    }

    /// `y2` coordinate.
    pub fn y2(&self) -> f32 {
        self.y2
    }
}

impl std::ops::Deref for LinearGradient {
    type Target = BaseGradient;

    fn deref(&self) -> &Self::Target {
        &self.base
    }
}

/// A radial gradient.
///
/// `radialGradient` element in SVG.
#[derive(Debug)]
pub struct RadialGradient {
    pub(crate) base: BaseGradient,
    pub(crate) cx: f32,
    pub(crate) cy: f32,
    pub(crate) r: PositiveF32,
    pub(crate) fx: f32,
    pub(crate) fy: f32,
    pub(crate) fr: PositiveF32,
}

impl RadialGradient {
    /// `cx` coordinate.
    pub fn cx(&self) -> f32 {
        self.cx
    }

    /// `cy` coordinate.
    pub fn cy(&self) -> f32 {
        self.cy
    }

    /// Gradient radius.
    pub fn r(&self) -> PositiveF32 {
        self.r
    }

    /// `fx` coordinate.
    pub fn fx(&self) -> f32 {
        self.fx
    }

    /// `fy` coordinate.
    pub fn fy(&self) -> f32 {
        self.fy
    }

    /// Focal radius.
    pub fn fr(&self) -> PositiveF32 {
        self.fr
    }
}

impl std::ops::Deref for RadialGradient {
    type Target = BaseGradient;

    fn deref(&self) -> &Self::Target {
        &self.base
    }
}

/// An alias to `NormalizedF32`.
pub type StopOffset = NormalizedF32;

/// Gradient's stop element.
///
/// `stop` element in SVG.
#[derive(Clone, Copy, Debug)]
pub struct Stop {
    pub(crate) offset: StopOffset,
    pub(crate) color: Color,
    pub(crate) opacity: Opacity,
}

impl Stop {
    /// Gradient stop offset.
    ///
    /// `offset` in SVG.
    pub fn offset(&self) -> StopOffset {
        self.offset
    }

    /// Gradient stop color.
    ///
    /// `stop-color` in SVG.
    pub fn color(&self) -> Color {
        self.color
    }

    /// Gradient stop opacity.
    ///
    /// `stop-opacity` in SVG.
    pub fn opacity(&self) -> Opacity {
        self.opacity
    }
}

/// A pattern element.
///
/// `pattern` element in SVG.
#[derive(Debug)]
pub struct Pattern {
    pub(crate) id: NonEmptyString,
    pub(crate) units: Units,         // used only during parsing
    pub(crate) content_units: Units, // used only during parsing
    pub(crate) transform: Transform,
    pub(crate) rect: NonZeroRect,
    pub(crate) view_box: Option<ViewBox>,
    pub(crate) root: Group,
}

impl Pattern {
    /// Element's ID.
    ///
    /// Taken from the SVG itself.
    /// Used only during SVG writing. `resvg` doesn't rely on this property.
    pub fn id(&self) -> &str {
        self.id.get()
    }

    /// Pattern transform.
    ///
    /// `patternTransform` in SVG.
    pub fn transform(&self) -> Transform {
        self.transform
    }

    /// Pattern rectangle.
    ///
    /// `x`, `y`, `width` and `height` in SVG.
    pub fn rect(&self) -> NonZeroRect {
        self.rect
    }

    /// Pattern children.
    pub fn root(&self) -> &Group {
        &self.root
    }
}

/// An alias to `NonZeroPositiveF32`.
pub type StrokeWidth = NonZeroPositiveF32;

/// A `stroke-miterlimit` value.
///
/// Just like `f32` but immutable and guarantee to be >=1.0.
#[derive(Clone, Copy, Debug)]
pub struct StrokeMiterlimit(f32);

impl StrokeMiterlimit {
    /// Creates a new `StrokeMiterlimit` value.
    #[inline]
    pub fn new(n: f32) -> Self {
        debug_assert!(n.is_finite());
        debug_assert!(n >= 1.0);

        let n = if !(n >= 1.0) { 1.0 } else { n };

        StrokeMiterlimit(n)
    }

    /// Returns an underlying value.
    #[inline]
    pub fn get(&self) -> f32 {
        self.0
    }
}

impl Default for StrokeMiterlimit {
    #[inline]
    fn default() -> Self {
        StrokeMiterlimit::new(4.0)
    }
}

impl From<f32> for StrokeMiterlimit {
    #[inline]
    fn from(n: f32) -> Self {
        Self::new(n)
    }
}

impl PartialEq for StrokeMiterlimit {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.0.approx_eq_ulps(&other.0, 4)
    }
}

/// A line cap.
///
/// `stroke-linecap` attribute in the SVG.
#[allow(missing_docs)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum LineCap {
    Butt,
    Round,
    Square,
}

impl Default for LineCap {
    fn default() -> Self {
        Self::Butt
    }
}

/// A line join.
///
/// `stroke-linejoin` attribute in the SVG.
#[allow(missing_docs)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum LineJoin {
    Miter,
    MiterClip,
    Round,
    Bevel,
}

impl Default for LineJoin {
    fn default() -> Self {
        Self::Miter
    }
}

/// A stroke style.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub(crate) paint: Paint,
    pub(crate) dasharray: Option<Vec<f32>>,
    pub(crate) dashoffset: f32,
    pub(crate) miterlimit: StrokeMiterlimit,
    pub(crate) opacity: Opacity,
    pub(crate) width: StrokeWidth,
    pub(crate) linecap: LineCap,
    pub(crate) linejoin: LineJoin,
    // Whether the current stroke needs to be resolved relative
    // to a context element.
    pub(crate) context_element: Option<ContextElement>,
}

impl Stroke {
    /// Stroke paint.
    pub fn paint(&self) -> &Paint {
        &self.paint
    }

    /// Stroke dash array.
    pub fn dasharray(&self) -> Option<&[f32]> {
        self.dasharray.as_deref()
    }

    /// Stroke dash offset.
    pub fn dashoffset(&self) -> f32 {
        self.dashoffset
    }

    /// Stroke miter limit.
    pub fn miterlimit(&self) -> StrokeMiterlimit {
        self.miterlimit
    }

    /// Stroke opacity.
    pub fn opacity(&self) -> Opacity {
        self.opacity
    }

    /// Stroke width.
    pub fn width(&self) -> StrokeWidth {
        self.width
    }

    /// Stroke linecap.
    pub fn linecap(&self) -> LineCap {
        self.linecap
    }

    /// Stroke linejoin.
    pub fn linejoin(&self) -> LineJoin {
        self.linejoin
    }

    /// Converts into a `tiny_skia_path::Stroke` type.
    pub fn to_tiny_skia(&self) -> tiny_skia_path::Stroke {
        let mut stroke = tiny_skia_path::Stroke {
            width: self.width.get(),
            miter_limit: self.miterlimit.get(),
            line_cap: match self.linecap {
                LineCap::Butt => tiny_skia_path::LineCap::Butt,
                LineCap::Round => tiny_skia_path::LineCap::Round,
                LineCap::Square => tiny_skia_path::LineCap::Square,
            },
            line_join: match self.linejoin {
                LineJoin::Miter => tiny_skia_path::LineJoin::Miter,
                LineJoin::MiterClip => tiny_skia_path::LineJoin::MiterClip,
                LineJoin::Round => tiny_skia_path::LineJoin::Round,
                LineJoin::Bevel => tiny_skia_path::LineJoin::Bevel,
            },
            // According to the spec, dash should not be accounted during
            // bbox calculation.
            dash: None,
        };

        if let Some(ref list) = self.dasharray {
            stroke.dash = tiny_skia_path::StrokeDash::new(list.clone(), self.dashoffset);
        }

        stroke
    }
}

/// A fill rule.
///
/// `fill-rule` attribute in the SVG.
#[allow(missing_docs)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FillRule {
    NonZero,
    EvenOdd,
}

impl Default for FillRule {
    fn default() -> Self {
        Self::NonZero
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum ContextElement {
    /// The current context element is a use node. Since we can get
    /// the bounding box of a use node only once we have converted
    /// all elements, we need to fix the transform and units of
    /// the stroke/fill after converting the whole tree.
    UseNode,
    /// The current context element is a path node (i.e. only applicable
    /// if we draw the marker of a path). Since we already know the bounding
    /// box of the path when rendering the markers, we can convert them directly,
    /// so we do it while parsing.
    PathNode,
}

/// A fill style.
#[derive(Clone, Debug, PartialEq)]
pub struct Fill {
    pub(crate) paint: Paint,
    pub(crate) opacity: Opacity,
    pub(crate) rule: FillRule,
    // Whether the current fill needs to be resolved relative
    // to a context element.
    pub(crate) context_element: Option<ContextElement>,
}

impl Fill {
    /// Fill paint.
    pub fn paint(&self) -> &Paint {
        &self.paint
    }

    /// Fill opacity.
    pub fn opacity(&self) -> Opacity {
        self.opacity
    }

    /// Fill rule.
    pub fn rule(&self) -> FillRule {
        self.rule
    }
}

impl Default for Fill {
    fn default() -> Self {
        Fill {
            paint: Paint::Color(Color::black()),
            opacity: Opacity::ONE,
            rule: FillRule::default(),
            context_element: None,
        }
    }
}

/// A 8-bit RGB color.
#[derive(Clone, Copy, PartialEq, Debug)]
#[allow(missing_docs)]
pub struct Color {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

impl Color {
    /// Constructs a new `Color` from RGB values.
    #[inline]
    pub fn new_rgb(red: u8, green: u8, blue: u8) -> Color {
        Color { red, green, blue }
    }

    /// Constructs a new `Color` set to black.
    #[inline]
    pub fn black() -> Color {
        Color::new_rgb(0, 0, 0)
    }

    /// Constructs a new `Color` set to white.
    #[inline]
    pub fn white() -> Color {
        Color::new_rgb(255, 255, 255)
    }
}

/// A paint style.
///
/// `paint` value type in the SVG.
#[allow(missing_docs)]
#[derive(Clone, Debug)]
pub enum Paint {
    Color(Color),
    LinearGradient(Arc<LinearGradient>),
    RadialGradient(Arc<RadialGradient>),
    Pattern(Arc<Pattern>),
}

impl PartialEq for Paint {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Color(lc), Self::Color(rc)) => lc == rc,
            (Self::LinearGradient(lg1), Self::LinearGradient(lg2)) => Arc::ptr_eq(lg1, lg2),
            (Self::RadialGradient(rg1), Self::RadialGradient(rg2)) => Arc::ptr_eq(rg1, rg2),
            (Self::Pattern(p1), Self::Pattern(p2)) => Arc::ptr_eq(p1, p2),
            _ => false,
        }
    }
}

/// A clip-path element.
///
/// `clipPath` element in SVG.
#[derive(Debug)]
pub struct ClipPath {
    pub(crate) id: NonEmptyString,
    pub(crate) transform: Transform,
    pub(crate) clip_path: Option<Arc<ClipPath>>,
    pub(crate) root: Group,
}

impl ClipPath {
    pub(crate) fn empty(id: NonEmptyString) -> Self {
        ClipPath {
            id,
            transform: Transform::default(),
            clip_path: None,
            root: Group::empty(),
        }
    }

    /// Element's ID.
    ///
    /// Taken from the SVG itself.
    /// Used only during SVG writing. `resvg` doesn't rely on this property.
    pub fn id(&self) -> &str {
        self.id.get()
    }

    /// Clip path transform.
    ///
    /// `transform` in SVG.
    pub fn transform(&self) -> Transform {
        self.transform
    }

    /// Additional clip path.
    ///
    /// `clip-path` in SVG.
    pub fn clip_path(&self) -> Option<&ClipPath> {
        self.clip_path.as_deref()
    }

    /// Clip path children.
    pub fn root(&self) -> &Group {
        &self.root
    }
}

/// A mask type.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum MaskType {
    /// Indicates that the luminance values of the mask should be used.
    Luminance,
    /// Indicates that the alpha values of the mask should be used.
    Alpha,
}

impl Default for MaskType {
    fn default() -> Self {
        Self::Luminance
    }
}

/// A mask element.
///
/// `mask` element in SVG.
#[derive(Debug)]
pub struct Mask {
    pub(crate) id: NonEmptyString,
    pub(crate) rect: NonZeroRect,
    pub(crate) kind: MaskType,
    pub(crate) color_interpolation: ColorInterpolation,
    pub(crate) mask: Option<Arc<Mask>>,
    pub(crate) root: Group,
}

impl Mask {
    /// Element's ID.
    ///
    /// Taken from the SVG itself.
    /// Used only during SVG writing. `resvg` doesn't rely on this property.
    pub fn id(&self) -> &str {
        self.id.get()
    }

    /// Mask rectangle.
    ///
    /// `x`, `y`, `width` and `height` in SVG.
    pub fn rect(&self) -> NonZeroRect {
        self.rect
    }

    /// Mask type.
    ///
    /// `mask-type` in SVG.
    pub fn kind(&self) -> MaskType {
        self.kind
    }

    /// The color space the luminance of a luminance mask is computed in.
    pub fn color_interpolation(&self) -> ColorInterpolation {
        self.color_interpolation
    }

    /// Additional mask.
    ///
    /// `mask` in SVG.
    pub fn mask(&self) -> Option<&Mask> {
        self.mask.as_deref()
    }

    /// Mask children.
    ///
    /// A mask can have no children, in which case the whole element should be masked out.
    pub fn root(&self) -> &Group {
        &self.root
    }
}

/// Node's kind.
#[allow(missing_docs)]
#[derive(Clone, Debug)]
pub enum Node {
    Group(Box<Group>),
    Path(Box<Path>),
    Image(Box<Image>),
    Text(Box<Text>),
}

impl Node {
    /// Returns node's ID.
    pub fn id(&self) -> &str {
        match self {
            Node::Group(e) => e.id.as_str(),
            Node::Path(e) => &e.id,
            Node::Image(e) => e.id.as_str(),
            Node::Text(e) => e.id.as_str(),
        }
    }

    /// Returns node's absolute transform.
    ///
    /// This method is cheap since absolute transforms are already resolved.
    pub fn abs_transform(&self) -> Transform {
        match self {
            Node::Group(group) => group.abs_transform(),
            Node::Path(path) => path.abs_transform(),
            Node::Image(image) => image.abs_transform(),
            Node::Text(text) => text.abs_transform(),
        }
    }

    /// Returns node's bounding box in object coordinates, if any.
    pub fn bounding_box(&self) -> Option<Rect> {
        match self {
            Node::Group(group) => group.bounding_box(),
            Node::Path(path) => path.bounding_box(),
            Node::Image(image) => Some(image.bounding_box()),
            Node::Text(text) => cfg!(feature = "text").then_some(text.bounding_box),
        }
    }

    /// Returns node's bounding box in canvas coordinates, if any.
    pub fn abs_bounding_box(&self) -> Option<Rect> {
        match self {
            Node::Group(group) => group.abs_bounding_box(),
            Node::Path(path) => path.abs_bounding_box(),
            Node::Image(image) => Some(image.abs_bounding_box()),
            Node::Text(text) => cfg!(feature = "text").then_some(text.abs_bounding_box),
        }
    }

    /// Returns node's bounding box, including stroke, in object coordinates, if any.
    pub fn stroke_bounding_box(&self) -> Option<Rect> {
        match self {
            Node::Group(group) => group.stroke_bounding_box(),
            Node::Path(path) => path.stroke_bounding_box(),
            // Image cannot be stroked.
            Node::Image(image) => Some(image.bounding_box()),
            Node::Text(text) => cfg!(feature = "text").then_some(text.stroke_bounding_box),
        }
    }

    /// Returns node's bounding box, including stroke, in canvas coordinates, if any.
    pub fn abs_stroke_bounding_box(&self) -> Option<Rect> {
        match self {
            Node::Group(group) => group.abs_stroke_bounding_box(),
            Node::Path(path) => path.abs_stroke_bounding_box(),
            // Image cannot be stroked.
            Node::Image(image) => Some(image.abs_bounding_box()),
            Node::Text(text) => cfg!(feature = "text").then_some(text.abs_stroke_bounding_box),
        }
    }

    /// Element's "layer" bounding box in canvas units, if any.
    ///
    /// For most nodes this is just `abs_bounding_box`,
    /// but for groups this is `abs_layer_bounding_box`.
    ///
    /// See [`Group::layer_bounding_box`] for details.
    pub fn abs_layer_bounding_box(&self) -> Option<NonZeroRect> {
        match self {
            Node::Group(group) => group.abs_layer_bounding_box(),
            // Hor/ver path without stroke can return None. This is expected.
            Node::Path(path) => path.abs_bounding_box()?.to_non_zero_rect(),
            Node::Image(image) => image.abs_bounding_box().to_non_zero_rect(),
            Node::Text(text) => cfg!(feature = "text")
                .then_some(text.abs_bounding_box)?
                .to_non_zero_rect(),
        }
    }

    /// Maps a rect in this node's object coordinates into its parent's coordinates.
    fn to_parent_coordinates(&self, rect: Rect) -> Rect {
        match self {
            Node::Group(group) => rect.transform(group.transform).unwrap_or(rect),
            _ => rect,
        }
    }

    /// Calls a closure for each subroot this `Node` has.
    ///
    /// The [`Tree::root`](Tree::root) field contain only render-able SVG elements.
    /// But some elements, specifically clip paths, masks, patterns and feImage
    /// can store their own SVG subtrees.
    /// And while one can access them manually, it's pretty verbose.
    /// This methods allows looping over _all_ SVG elements present in the `Tree`.
    ///
    /// # Example
    ///
    /// ```no_run
    /// fn all_nodes(parent: &usvg::Group) {
    ///     for node in parent.children() {
    ///         // do stuff...
    ///
    ///         if let usvg::Node::Group(g) = node {
    ///             all_nodes(g);
    ///         }
    ///
    ///         // handle subroots as well
    ///         node.subroots(|subroot| all_nodes(subroot));
    ///     }
    /// }
    /// ```
    pub fn subroots<F: FnMut(&Group)>(&self, f: F) {
        self.subroots_borrowed(f);
    }

    pub(crate) fn subroots_borrowed<'a, F: FnMut(&'a Group)>(&'a self, mut f: F) {
        match self {
            Node::Group(group) => group.subroots(&mut f),
            Node::Path(path) => path.subroots(&mut f),
            Node::Image(image) => image.subroots(&mut f),
            Node::Text(text) => text.subroots(&mut f),
        }
    }
}

/// Bounded samples of font families and characters omitted from visible text.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FontOmissionSamples {
    families: [FamilySample; 3],
    characters: [Option<char>; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FamilySample {
    bytes: [u8; 64],
    len: u8,
}

impl Default for FamilySample {
    fn default() -> Self {
        Self {
            bytes: [0; 64],
            len: 0,
        }
    }
}

impl FamilySample {
    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or_default()
    }
}

impl FontOmissionSamples {
    /// Names requested by visible spans for which no font could be resolved.
    pub fn families(&self) -> impl Iterator<Item = &str> {
        self.families
            .iter()
            .take_while(|sample| sample.len != 0)
            .map(FamilySample::as_str)
    }

    /// Codepoints sampled from visible text with incomplete font coverage.
    pub fn characters(&self) -> impl Iterator<Item = char> + '_ {
        self.characters.iter().copied().flatten()
    }

    pub(crate) fn record_family(&mut self, name: &str) {
        let mut end = name.len().min(64);
        while end > 0 && !name.is_char_boundary(end) {
            end -= 1;
        }
        let name = &name[..end];
        if !name.is_empty() && !self.families().any(|sample| sample == name) {
            if let Some(slot) = self.families.iter_mut().find(|sample| sample.len == 0) {
                slot.bytes[..end].copy_from_slice(name.as_bytes());
                slot.len = end as u8;
            }
        }
    }

    /// Records a few distinct, non-whitespace codepoints from a missing text cluster.
    pub fn record_characters(&mut self, text: &str) {
        for character in text.chars() {
            if self.characters[3].is_some() {
                break;
            }
            if !character.is_whitespace() && !self.characters.contains(&Some(character)) {
                if let Some(slot) = self.characters.iter_mut().find(|sample| sample.is_none()) {
                    *slot = Some(character);
                }
            }
        }
    }

    /// Combines samples in document order, within the same fixed limits.
    pub fn merge(&mut self, other: &Self) {
        for name in other.families() {
            self.record_family(name);
        }
        for character in other.characters() {
            self.record_characters(character.encode_utf8(&mut [0; 4]));
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TextFontOmissions {
    pub(crate) no_primary_face: bool,
    pub(crate) dropped_notdef: bool,
    samples: Option<Arc<FontOmissionSamples>>,
}

impl TextFontOmissions {
    pub(crate) fn any(&self) -> bool {
        self.no_primary_face || self.dropped_notdef
    }

    #[cfg(feature = "text")]
    pub(crate) fn samples_mut(&mut self) -> &mut FontOmissionSamples {
        Arc::make_mut(self.samples.get_or_insert_with(Arc::default))
    }

    pub(crate) fn merge(&mut self, other: &Self) {
        self.no_primary_face |= other.no_primary_face;
        self.dropped_notdef |= other.dropped_notdef;
        if let Some(samples) = &other.samples {
            if let Some(current) = &mut self.samples {
                Arc::make_mut(current).merge(samples);
            } else {
                self.samples = Some(Arc::clone(samples));
            }
        }
    }
}

/// A group container.
///
/// The preprocessor will remove all groups that don't impact rendering.
/// Those that left is just an indicator that a new canvas should be created.
///
/// `g` element in SVG.
#[derive(Clone, Debug)]
pub struct Group {
    pub(crate) id: String,
    pub(crate) transform: Transform,
    pub(crate) abs_transform: Transform,
    pub(crate) opacity: Opacity,
    pub(crate) blend_mode: BlendMode,
    pub(crate) isolate: bool,
    pub(crate) clip_path: Option<Arc<ClipPath>>,
    /// Whether the group is a context element (i.e. a use node)
    pub(crate) is_context_element: bool,
    pub(crate) is_marker_group: bool,
    pub(crate) mask: Option<Arc<Mask>>,
    pub(crate) filters: Vec<Arc<filter::Filter>>,
    // Calculated from `children` on first access and cached, so they must
    // only be accessed once the group is complete.
    pub(crate) bounding_boxes: OnceLock<Box<GroupBoundingBoxes>>,
    pub(crate) children: Vec<Node>,
    pub(crate) text_font_omissions: TextFontOmissions,
}

// Boxed, because most nodes never have their bounding boxes requested.
#[derive(Clone, Debug, Default)]
pub(crate) struct GroupBoundingBoxes {
    pub(crate) bounding_box: OnceLock<Option<Rect>>,
    pub(crate) abs_bounding_box: OnceLock<Option<Rect>>,
    pub(crate) stroke_bounding_box: OnceLock<Option<Rect>>,
    pub(crate) abs_stroke_bounding_box: OnceLock<Option<Rect>>,
    pub(crate) layer_bounding_box: OnceLock<Option<NonZeroRect>>,
    pub(crate) abs_layer_bounding_box: OnceLock<Option<NonZeroRect>>,
}

impl Group {
    pub(crate) fn empty() -> Self {
        Group {
            id: String::new(),
            transform: Transform::default(),
            abs_transform: Transform::default(),
            opacity: Opacity::ONE,
            blend_mode: BlendMode::Normal,
            isolate: false,
            clip_path: None,
            mask: None,
            filters: Vec::new(),
            is_context_element: false,
            is_marker_group: false,
            bounding_boxes: OnceLock::new(),
            children: Vec::new(),
            text_font_omissions: Default::default(),
        }
    }

    /// Element's ID.
    ///
    /// Taken from the SVG itself.
    /// Isn't automatically generated.
    /// Can be empty.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Element's transform.
    ///
    /// This is a relative transform. The one that is set via the `transform` attribute in SVG.
    pub fn transform(&self) -> Transform {
        self.transform
    }

    /// Element's absolute transform.
    ///
    /// Contains all ancestors transforms including group's transform.
    ///
    /// Note that subroots, like clipPaths, masks and patterns, have their own root transform,
    /// which isn't affected by the node that references this subroot.
    pub fn abs_transform(&self) -> Transform {
        self.abs_transform
    }

    /// Group opacity.
    ///
    /// After the group is rendered we should combine
    /// it with a parent group using the specified opacity.
    pub fn opacity(&self) -> Opacity {
        self.opacity
    }

    /// Group blend mode.
    ///
    /// `mix-blend-mode` in SVG.
    pub fn blend_mode(&self) -> BlendMode {
        self.blend_mode
    }

    /// Group isolation.
    ///
    /// `isolation` in SVG.
    pub fn isolate(&self) -> bool {
        self.isolate
    }

    /// Element's clip path.
    pub fn clip_path(&self) -> Option<&ClipPath> {
        self.clip_path.as_deref()
    }

    /// Element's mask.
    pub fn mask(&self) -> Option<&Mask> {
        self.mask.as_deref()
    }

    /// Element's filters.
    pub fn filters(&self) -> &[Arc<filter::Filter>] {
        &self.filters
    }

    /// Element's object bounding box.
    ///
    /// `objectBoundingBox` in SVG terms. Meaning it doesn't affected by parent transforms.
    ///
    /// Can be set to `None` in case of an empty group.
    pub fn bounding_box(&self) -> Option<Rect> {
        *self.bounding_boxes().bounding_box.get_or_init(|| {
            self.union_of_children_without_markers(|child| {
                Some(child.to_parent_coordinates(child.bounding_box()?))
            })
        })
    }

    /// Element's bounding box in canvas coordinates.
    ///
    /// `userSpaceOnUse` in SVG terms.
    pub fn abs_bounding_box(&self) -> Option<Rect> {
        *self
            .bounding_boxes()
            .abs_bounding_box
            .get_or_init(|| self.union_of_children_without_markers(Node::abs_bounding_box))
    }

    /// Element's object bounding box including stroke.
    ///
    /// Similar to `bounding_box`, but includes stroke.
    pub fn stroke_bounding_box(&self) -> Option<Rect> {
        *self.bounding_boxes().stroke_bounding_box.get_or_init(|| {
            self.union_of_children_without_markers(|child| {
                Some(child.to_parent_coordinates(child.stroke_bounding_box()?))
            })
        })
    }

    /// Element's bounding box including stroke in user coordinates.
    ///
    /// Similar to `abs_bounding_box`, but includes stroke.
    pub fn abs_stroke_bounding_box(&self) -> Option<Rect> {
        *self
            .bounding_boxes()
            .abs_stroke_bounding_box
            .get_or_init(|| self.union_of_children_without_markers(Node::abs_stroke_bounding_box))
    }

    /// Element's "layer" bounding box in object units.
    ///
    /// Conceptually, this is `stroke_bounding_box` expanded and/or clipped
    /// by `filters_bounding_box`, but also including all the children.
    /// Groups without filters are additionally clipped by their clip path.
    /// This is the bounding box `resvg` will later use to allocate layers/pixmaps
    /// during isolated groups rendering.
    ///
    /// Only groups have it, because only groups can have filters.
    /// For other nodes layer bounding box is the same as stroke bounding box.
    ///
    /// Unlike other bounding boxes, cannot have zero size.
    pub fn layer_bounding_box(&self) -> Option<NonZeroRect> {
        *self
            .bounding_boxes()
            .layer_bounding_box
            .get_or_init(|| self.calculate_layer_bounding_box())
    }

    /// Element's "layer" bounding box in canvas units.
    pub fn abs_layer_bounding_box(&self) -> Option<NonZeroRect> {
        *self
            .bounding_boxes()
            .abs_layer_bounding_box
            .get_or_init(|| {
                self.layer_bounding_box()
                    .and_then(|r| r.transform(self.abs_transform))
            })
    }

    /// Group's children.
    pub fn children(&self) -> &[Node] {
        &self.children
    }

    /// Returns the font omissions the parser recorded locally for this group.
    /// The first flag is a visible span without a loadable primary face. The second is
    /// a visible `.notdef` glyph in a text node that could not be converted to paths.
    #[cfg(feature = "text")]
    pub fn text_font_omissions(&self) -> (bool, bool) {
        (
            self.text_font_omissions.no_primary_face,
            self.text_font_omissions.dropped_notdef,
        )
    }

    /// Samples that accompany [`Self::text_font_omissions`].
    #[doc(hidden)]
    pub fn text_font_omission_samples(&self) -> Option<&FontOmissionSamples> {
        self.text_font_omissions.samples.as_deref()
    }

    fn bounding_boxes(&self) -> &GroupBoundingBoxes {
        self.bounding_boxes.get_or_init(Box::default)
    }

    /// Checks if this group should be isolated during rendering.
    pub fn should_isolate(&self) -> bool {
        self.isolate
            || self.opacity != Opacity::ONE
            || self.clip_path.is_some()
            || self.mask.is_some()
            || !self.filters.is_empty()
            || self.blend_mode != BlendMode::Normal // TODO: probably not needed?
    }

    /// Returns `true` if the group has any children.
    pub fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    /// Calculates a node's filter bounding box.
    ///
    /// Filters with `objectBoundingBox` and missing or zero `bounding_box` would be ignored.
    ///
    /// Note that a filter region can act like a clipping rectangle,
    /// therefore this function can produce a bounding box smaller than `bounding_box`.
    ///
    /// Returns `None` when then group has no filters.
    ///
    /// This function is very fast, that's why we do not store this bbox as a `Group` field.
    pub fn filters_bounding_box(&self) -> Option<NonZeroRect> {
        let mut full_region = BBox::default();
        for filter in &self.filters {
            full_region = full_region.expand(filter.rect());
        }

        full_region.to_non_zero_rect()
    }

    fn subroots<'a>(&'a self, f: &mut dyn FnMut(&'a Group)) {
        for clip in std::iter::successors(self.clip_path(), |clip| clip.clip_path()) {
            f(clip.root());
        }

        for mask in std::iter::successors(self.mask(), |mask| mask.mask()) {
            f(mask.root());
        }

        for filter in &self.filters {
            for node in filter.filter.nodes() {
                if let filtra_types::Primitive::Image(ref root) = node.primitive {
                    f(root);
                }
            }
        }
    }
}

/// Representation of the [`paint-order`] property.
///
/// `usvg` will handle `markers` automatically,
/// therefore we provide only `fill` and `stroke` variants.
///
/// [`paint-order`]: https://www.w3.org/TR/SVG2/painting.html#PaintOrder
#[derive(Clone, Copy, PartialEq, Debug)]
#[allow(missing_docs)]
pub enum PaintOrder {
    FillAndStroke,
    StrokeAndFill,
}

impl Default for PaintOrder {
    fn default() -> Self {
        Self::FillAndStroke
    }
}

/// A path element.
#[derive(Clone, Debug)]
pub struct Path {
    pub(crate) id: Box<str>,
    pub(crate) visible: bool,
    pub(crate) fill: Option<Fill>,
    pub(crate) stroke: Option<Stroke>,
    pub(crate) paint_order: PaintOrder,
    pub(crate) rendering_mode: ShapeRendering,
    pub(crate) data: Arc<tiny_skia_path::Path>,
    pub(crate) abs_transform: Transform,
    pub(crate) bounding_boxes: OnceLock<Box<PathBoundingBoxes>>,
}

// Boxed, because most nodes never have their bounding boxes requested.
#[derive(Clone, Debug, Default)]
pub(crate) struct PathBoundingBoxes {
    bounding_box: OnceLock<Option<Rect>>,
    abs_bounding_box: OnceLock<Option<Rect>>,
    stroke_bounding_box: OnceLock<Option<Rect>>,
    abs_stroke_bounding_box: OnceLock<Option<Rect>>,
}

impl Path {
    pub(crate) fn new_simple(data: Arc<tiny_skia_path::Path>) -> Self {
        Self::new(
            Box::default(),
            true,
            None,
            None,
            PaintOrder::default(),
            ShapeRendering::default(),
            data,
            Transform::default(),
        )
    }

    pub(crate) fn new(
        id: Box<str>,
        visible: bool,
        fill: Option<Fill>,
        stroke: Option<Stroke>,
        paint_order: PaintOrder,
        rendering_mode: ShapeRendering,
        data: Arc<tiny_skia_path::Path>,
        abs_transform: Transform,
    ) -> Self {
        Path {
            id,
            visible,
            fill,
            stroke,
            paint_order,
            rendering_mode,
            data,
            abs_transform,
            bounding_boxes: OnceLock::new(),
        }
    }

    /// Element's ID.
    ///
    /// Taken from the SVG itself.
    /// Isn't automatically generated.
    /// Can be empty.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Element visibility.
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Fill style.
    pub fn fill(&self) -> Option<&Fill> {
        self.fill.as_ref()
    }

    /// Stroke style.
    pub fn stroke(&self) -> Option<&Stroke> {
        self.stroke.as_ref()
    }

    /// Fill and stroke paint order.
    ///
    /// Since markers will be replaced with regular nodes automatically,
    /// `usvg` doesn't provide the `markers` order type. It's was already done.
    ///
    /// `paint-order` in SVG.
    pub fn paint_order(&self) -> PaintOrder {
        self.paint_order
    }

    /// Rendering mode.
    ///
    /// `shape-rendering` in SVG.
    pub fn rendering_mode(&self) -> ShapeRendering {
        self.rendering_mode
    }

    // TODO: find a better name
    /// Segments list.
    ///
    /// All segments are in absolute coordinates.
    pub fn data(&self) -> &tiny_skia_path::Path {
        self.data.as_ref()
    }

    /// Element's absolute transform.
    ///
    /// Contains all ancestors transforms including elements's transform.
    ///
    /// Note that this is not the relative transform present in SVG.
    /// The SVG one would be set only on groups.
    pub fn abs_transform(&self) -> Transform {
        self.abs_transform
    }

    /// Element's object bounding box.
    ///
    /// `objectBoundingBox` in SVG terms. Meaning it doesn't affected by parent transforms.
    pub fn bounding_box(&self) -> Option<Rect> {
        *self
            .bounding_boxes()
            .bounding_box
            .get_or_init(|| self.data.compute_tight_bounds())
    }

    /// Element's bounding box in canvas coordinates.
    ///
    /// `userSpaceOnUse` in SVG terms.
    pub fn abs_bounding_box(&self) -> Option<Rect> {
        *self.bounding_boxes().abs_bounding_box.get_or_init(|| {
            if self.abs_transform.has_skew() {
                self.abs_data()?.compute_tight_bounds()
            } else {
                // A transform without a skew can be performed just on a bbox.
                self.bounding_box()?.transform(self.abs_transform)
            }
        })
    }

    /// Element's object bounding box including stroke.
    ///
    /// Will have the same value as `bounding_box` when path has no stroke.
    pub fn stroke_bounding_box(&self) -> Option<Rect> {
        *self.bounding_boxes().stroke_bounding_box.get_or_init(|| {
            Path::calculate_stroke_bbox(self.stroke.as_ref(), &self.data)
                .or_else(|| self.bounding_box())
        })
    }

    /// Element's bounding box including stroke in canvas coordinates.
    ///
    /// Will have the same value as `abs_bounding_box` when path has no stroke.
    pub fn abs_stroke_bounding_box(&self) -> Option<Rect> {
        *self
            .bounding_boxes()
            .abs_stroke_bounding_box
            .get_or_init(|| {
                if self.stroke.is_none() {
                    self.abs_bounding_box()
                } else if self.abs_transform.has_skew() {
                    Path::calculate_stroke_bbox(self.stroke.as_ref(), &self.abs_data()?)
                        .or_else(|| self.abs_bounding_box())
                } else {
                    self.stroke_bounding_box()?.transform(self.abs_transform)
                }
            })
    }

    fn bounding_boxes(&self) -> &PathBoundingBoxes {
        self.bounding_boxes.get_or_init(Box::default)
    }

    fn abs_data(&self) -> Option<tiny_skia_path::Path> {
        self.data.as_ref().clone().transform(self.abs_transform)
    }

    fn calculate_stroke_bbox(stroke: Option<&Stroke>, path: &tiny_skia_path::Path) -> Option<Rect> {
        let mut stroke = stroke?.to_tiny_skia();
        // According to the spec, dash should not be accounted during bbox calculation.
        stroke.dash = None;

        // TODO: avoid for round and bevel caps

        // Expensive, but there is not much we can do about it.
        if let Some(stroked_path) = path.stroke(&stroke, 1.0) {
            return stroked_path.compute_tight_bounds();
        }

        None
    }

    fn subroots<'a>(&'a self, f: &mut dyn FnMut(&'a Group)) {
        if let Some(Paint::Pattern(patt)) = self.fill.as_ref().map(|f| &f.paint) {
            f(patt.root());
        }
        if let Some(Paint::Pattern(patt)) = self.stroke.as_ref().map(|f| &f.paint) {
            f(patt.root());
        }
    }
}

/// An embedded image kind.
#[derive(Clone)]
pub enum ImageKind {
    /// A reference to raw JPEG data. Should be decoded by the caller.
    JPEG(Arc<Vec<u8>>),
    /// A reference to raw PNG data. Should be decoded by the caller.
    PNG(Arc<Vec<u8>>),
    /// A reference to raw GIF data. Should be decoded by the caller.
    GIF(Arc<Vec<u8>>),
    /// A reference to raw WebP data. Should be decoded by the caller.
    WEBP(Arc<Vec<u8>>),
    /// A preprocessed SVG tree. Can be rendered as is.
    SVG(Tree),
}

impl ImageKind {
    /// Returns the intrinsic integer dimensions in a PNG's IHDR, if present and valid.
    pub fn png_dimensions(&self) -> Option<(u32, u32)> {
        let Self::PNG(data) = self else {
            return None;
        };
        let (header, _) = data.split_first_chunk::<33>()?;
        if &header[..16] != b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR" {
            return None;
        }
        let width = u32::from_be_bytes(header[16..20].try_into().ok()?);
        let height = u32::from_be_bytes(header[20..24].try_into().ok()?);
        (width != 0 && height != 0 && width <= i32::MAX as u32 && height <= i32::MAX as u32)
            .then_some((width, height))
    }

    pub(crate) fn actual_size(&self) -> Option<Size> {
        match self {
            ImageKind::JPEG(data)
            | ImageKind::PNG(data)
            | ImageKind::GIF(data)
            | ImageKind::WEBP(data) => imagesize::blob_size(data)
                .ok()
                .and_then(|size| Size::from_wh(size.width as f32, size.height as f32))
                .log_none(|| log::warn!("Image has an invalid size. Skipped.")),
            ImageKind::SVG(svg) => Some(svg.size),
        }
    }
}

impl std::fmt::Debug for ImageKind {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            ImageKind::JPEG(_) => f.write_str("ImageKind::JPEG(..)"),
            ImageKind::PNG(_) => f.write_str("ImageKind::PNG(..)"),
            ImageKind::GIF(_) => f.write_str("ImageKind::GIF(..)"),
            ImageKind::WEBP(_) => f.write_str("ImageKind::WEBP(..)"),
            ImageKind::SVG(_) => f.write_str("ImageKind::SVG(..)"),
        }
    }
}

/// A raster image element.
///
/// `image` element in SVG.
#[derive(Clone, Debug)]
pub struct Image {
    pub(crate) id: String,
    pub(crate) visible: bool,
    pub(crate) size: Size,
    pub(crate) rendering_mode: ImageRendering,
    pub(crate) kind: ImageKind,
    pub(crate) abs_transform: Transform,
    pub(crate) abs_bounding_box: NonZeroRect,
}

impl Image {
    /// Element's ID.
    ///
    /// Taken from the SVG itself.
    /// Isn't automatically generated.
    /// Can be empty.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Element visibility.
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// The actual image size.
    ///
    /// This is not `width` and `height` attributes,
    /// but rather the actual PNG/JPEG/GIF/SVG image size.
    pub fn size(&self) -> Size {
        self.size
    }

    /// Rendering mode.
    ///
    /// `image-rendering` in SVG.
    pub fn rendering_mode(&self) -> ImageRendering {
        self.rendering_mode
    }

    /// Image data.
    pub fn kind(&self) -> &ImageKind {
        &self.kind
    }

    /// Element's absolute transform.
    ///
    /// Contains all ancestors transforms including elements's transform.
    ///
    /// Note that this is not the relative transform present in SVG.
    /// The SVG one would be set only on groups.
    pub fn abs_transform(&self) -> Transform {
        self.abs_transform
    }

    /// Element's object bounding box.
    ///
    /// `objectBoundingBox` in SVG terms. Meaning it doesn't affected by parent transforms.
    pub fn bounding_box(&self) -> Rect {
        self.size.to_rect(0.0, 0.0).unwrap()
    }

    /// Element's bounding box in canvas coordinates.
    ///
    /// `userSpaceOnUse` in SVG terms.
    pub fn abs_bounding_box(&self) -> Rect {
        self.abs_bounding_box.to_rect()
    }

    fn subroots<'a>(&'a self, f: &mut dyn FnMut(&'a Group)) {
        if let ImageKind::SVG(ref tree) = self.kind {
            f(&tree.root);
        }
    }
}

/// A nodes tree container.
#[allow(missing_debug_implementations)]
#[derive(Clone, Debug)]
pub struct Tree {
    pub(crate) size: Size,
    pub(crate) root: Group,
    pub(crate) linear_gradients: Vec<Arc<LinearGradient>>,
    pub(crate) radial_gradients: Vec<Arc<RadialGradient>>,
    pub(crate) patterns: Vec<Arc<Pattern>>,
    pub(crate) clip_paths: Vec<Arc<ClipPath>>,
    pub(crate) masks: Vec<Arc<Mask>>,
    pub(crate) filters: Vec<Arc<filter::Filter>>,
    #[cfg(feature = "text")]
    pub(crate) fonts: std::collections::HashMap<crate::FontKey, crate::FontData>,
}

impl Tree {
    /// Image size.
    ///
    /// Size of an image that should be created to fit the SVG.
    ///
    /// `width` and `height` in SVG.
    ///
    /// Note that this does not necessarily represent the bounding box of the
    /// rendered contents. Use
    /// [`self.root().abs_layer_bounding_box()`](Group::abs_layer_bounding_box)
    /// to retrieve it instead.
    pub fn size(&self) -> Size {
        self.size
    }

    /// The root element of the SVG tree.
    pub fn root(&self) -> &Group {
        &self.root
    }

    /// Returns a renderable node by ID.
    ///
    /// If an empty ID is provided, than this method will always return `None`.
    pub fn node_by_id(&self, id: &str) -> Option<&Node> {
        if id.is_empty() {
            return None;
        }

        node_by_id(&self.root, id)
    }

    /// Checks if the current tree has any text nodes.
    pub fn has_text_nodes(&self) -> bool {
        has_text_nodes(&self.root)
    }

    /// Checks if the current tree has any `defs` nodes.
    pub fn has_defs_nodes(&self) -> bool {
        !self.linear_gradients().is_empty()
            || !self.radial_gradients().is_empty()
            || !self.patterns().is_empty()
            || !self.filters().is_empty()
            || !self.clip_paths().is_empty()
            || !self.masks().is_empty()
    }

    /// Returns a list of all unique [`LinearGradient`]s in the tree.
    pub fn linear_gradients(&self) -> &[Arc<LinearGradient>] {
        &self.linear_gradients
    }

    /// Returns a list of all unique [`RadialGradient`]s in the tree.
    pub fn radial_gradients(&self) -> &[Arc<RadialGradient>] {
        &self.radial_gradients
    }

    /// Returns a list of all unique [`Pattern`]s in the tree.
    pub fn patterns(&self) -> &[Arc<Pattern>] {
        &self.patterns
    }

    /// Returns a list of all unique [`ClipPath`]s in the tree.
    pub fn clip_paths(&self) -> &[Arc<ClipPath>] {
        &self.clip_paths
    }

    /// Returns a list of all unique [`Mask`]s in the tree.
    pub fn masks(&self) -> &[Arc<Mask>] {
        &self.masks
    }

    /// Returns a list of all unique [`Filter`](filter::Filter)s in the tree.
    pub fn filters(&self) -> &[Arc<filter::Filter>] {
        &self.filters
    }

    /// Returns the data of a font that glyphs in this tree refer to.
    ///
    /// Fonts used by nested SVG images belong to the trees of those images.
    #[cfg(feature = "text")]
    pub fn font(&self, key: crate::FontKey) -> Option<&crate::FontData> {
        self.fonts.get(&key)
    }

    pub(crate) fn collect_paint_servers(&mut self) {
        loop_over_paint_servers(&self.root, &mut |paint| match paint {
            Paint::Color(_) => {}
            Paint::LinearGradient(lg) => {
                if !self
                    .linear_gradients
                    .iter()
                    .any(|other| Arc::ptr_eq(lg, other))
                {
                    self.linear_gradients.push(lg.clone());
                }
            }
            Paint::RadialGradient(rg) => {
                if !self
                    .radial_gradients
                    .iter()
                    .any(|other| Arc::ptr_eq(rg, other))
                {
                    self.radial_gradients.push(rg.clone());
                }
            }
            Paint::Pattern(patt) => {
                if !self.patterns.iter().any(|other| Arc::ptr_eq(patt, other)) {
                    self.patterns.push(patt.clone());
                }
            }
        });
    }
}

fn node_by_id<'a>(parent: &'a Group, id: &str) -> Option<&'a Node> {
    for child in &parent.children {
        if child.id() == id {
            return Some(child);
        }

        if let Node::Group(g) = child {
            if let Some(n) = node_by_id(g, id) {
                return Some(n);
            }
        }
    }

    None
}

fn push_group_subroots_rev<'a>(group: &'a Group, stack: &mut Vec<&'a Group>) {
    let start = stack.len();
    for clip in std::iter::successors(group.clip_path(), |clip| clip.clip_path()) {
        stack.push(clip.root());
    }
    for mask in std::iter::successors(group.mask(), |mask| mask.mask()) {
        stack.push(mask.root());
    }
    for filter in &group.filters {
        for node in filter.filter.nodes() {
            if let filtra_types::Primitive::Image(ref root) = node.primitive {
                stack.push(root);
            }
        }
    }
    stack[start..].reverse();
}

fn push_node_groups_rev<'a>(node: &'a Node, stack: &mut Vec<&'a Group>) {
    match node {
        Node::Group(group) => stack.push(group),
        Node::Path(path) => {
            if let Some(Paint::Pattern(patt)) = path.stroke.as_ref().map(|s| &s.paint) {
                stack.push(patt.root());
            }
            if let Some(Paint::Pattern(patt)) = path.fill.as_ref().map(|f| &f.paint) {
                stack.push(patt.root());
            }
        }
        Node::Image(image) => {
            if let ImageKind::SVG(tree) = &image.kind {
                stack.push(&tree.root);
            }
        }
        Node::Text(text) => {
            stack.push(&text.flattened);
        }
    }
}

fn has_text_nodes(root: &Group) -> bool {
    let mut visited = HashSet::new();
    let mut stack = vec![root];
    while let Some(group) = stack.pop() {
        if !visited.insert(std::ptr::from_ref(group)) {
            continue;
        }
        for node in &group.children {
            if matches!(node, Node::Text(_)) {
                return true;
            }
        }
        for node in group.children.iter().rev() {
            push_node_groups_rev(node, &mut stack);
        }
        push_group_subroots_rev(group, &mut stack);
    }

    false
}

fn loop_over_paint_servers(parent: &Group, f: &mut dyn FnMut(&Paint)) {
    fn push(paint: Option<&Paint>, f: &mut dyn FnMut(&Paint)) {
        if let Some(paint) = paint {
            f(paint);
        }
    }

    let mut visited = HashSet::new();
    let mut stack = vec![parent];
    while let Some(group) = stack.pop() {
        if !visited.insert(std::ptr::from_ref(group)) {
            continue;
        }
        for node in &group.children {
            if let Node::Path(path) = node {
                push(path.fill.as_ref().map(|f| &f.paint), f);
                push(path.stroke.as_ref().map(|s| &s.paint), f);
            }
        }
        for node in group.children.iter().rev() {
            push_node_groups_rev(node, &mut stack);
        }
        push_group_subroots_rev(group, &mut stack);
    }
}

impl Group {
    pub(crate) fn collect_clip_paths(&self, clip_paths: &mut Vec<Arc<ClipPath>>) {
        let mut visited = HashSet::new();
        let mut stack = vec![self];
        while let Some(group) = stack.pop() {
            if !visited.insert(std::ptr::from_ref(group)) {
                continue;
            }
            for clip in std::iter::successors(group.clip_path.as_ref(), |c| c.clip_path.as_ref()) {
                if !clip_paths.iter().any(|other| Arc::ptr_eq(clip, other)) {
                    clip_paths.push(clip.clone());
                }
            }
            for node in group.children.iter().rev() {
                push_node_groups_rev(node, &mut stack);
            }
            push_group_subroots_rev(group, &mut stack);
        }
    }

    pub(crate) fn collect_masks(&self, masks: &mut Vec<Arc<Mask>>) {
        let mut visited = HashSet::new();
        let mut stack = vec![self];
        while let Some(group) = stack.pop() {
            if !visited.insert(std::ptr::from_ref(group)) {
                continue;
            }
            for mask in std::iter::successors(group.mask.as_ref(), |m| m.mask.as_ref()) {
                if !masks.iter().any(|other| Arc::ptr_eq(mask, other)) {
                    masks.push(mask.clone());
                }
            }
            for node in group.children.iter().rev() {
                push_node_groups_rev(node, &mut stack);
            }
            push_group_subroots_rev(group, &mut stack);
        }
    }

    pub(crate) fn collect_filters(&self, filters: &mut Vec<Arc<filter::Filter>>) {
        let mut visited = HashSet::new();
        let mut stack = vec![self];
        while let Some(group) = stack.pop() {
            if !visited.insert(std::ptr::from_ref(group)) {
                continue;
            }
            for filter in group.filters() {
                if !filters.iter().any(|other| Arc::ptr_eq(filter, other)) {
                    filters.push(filter.clone());
                }
            }
            for node in group.children.iter().rev() {
                push_node_groups_rev(node, &mut stack);
            }
            push_group_subroots_rev(group, &mut stack);
        }
    }

    fn union_of_children(&self, f: impl Fn(&Node) -> Option<Rect>) -> Option<Rect> {
        let mut bbox = BBox::default();
        for child in &self.children {
            if let Some(c_bbox) = f(child) {
                bbox = bbox.expand(c_bbox);
            }
        }
        bbox.to_rect()
    }

    fn union_of_children_without_markers(&self, f: impl Fn(&Node) -> Option<Rect>) -> Option<Rect> {
        self.union_of_children(|child| match child {
            Node::Group(group) if group.is_marker_group => None,
            _ => f(child),
        })
    }

    fn calculate_layer_bounding_box(&self) -> Option<NonZeroRect> {
        // Filter bbox has a higher priority than layers bbox.
        self.filters_bounding_box().or_else(|| {
            let layer_bbox = self.union_of_children(|child| match child {
                Node::Group(group) => group
                    .layer_bounding_box()
                    .and_then(|r| r.transform(group.transform))
                    .map(|r| r.to_rect()),
                // Not a group - no need to transform.
                _ => child.stroke_bounding_box(),
            })?;
            // Nothing outside the clip path is visible. Filtered groups use their filter
            // region instead, because filters are applied before clipping.
            // The clip's stroke bounding box is used because, unlike the object one,
            // it covers the glyph outlines of text.
            let layer_bbox = match &self.clip_path {
                Some(clip) => {
                    let clip_bbox = clip.root.stroke_bounding_box()?.transform(clip.transform)?;
                    layer_bbox.intersect(&clip_bbox)?
                }
                None => layer_bbox,
            };
            layer_bbox.to_non_zero_rect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_no_bounding_boxes(group: &Group) {
        assert!(group.bounding_boxes.get().is_none());

        for child in group.children() {
            match child {
                Node::Group(group) => assert_no_bounding_boxes(group),
                Node::Path(path) => assert!(path.bounding_boxes.get().is_none()),
                _ => {}
            }
        }
    }

    fn parse(svg: &str) -> Tree {
        Tree::from_str(
            svg,
            &crate::Options::default(),
            &crate::Resolvers::default(),
        )
        .unwrap()
    }

    #[test]
    fn paths_in_groups_dont_calculate_bounding_boxes() {
        let tree = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200">
                <g transform="translate(10 20)" opacity="0.5">
                    <path d="M 20 20 C 80 0 120 200 180 180" fill="green" stroke="black" stroke-width="10"/>
                    <g transform="rotate(30)">
                        <rect x="20" y="20" width="100" height="100" stroke="blue"/>
                    </g>
                </g>
            </svg>"#,
        );
        assert_no_bounding_boxes(tree.root());
    }

    #[test]
    fn user_space_clip_paths_dont_calculate_bounding_boxes() {
        let tree = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200">
                <clipPath id="clip">
                    <rect x="20" y="20" width="160" height="160"/>
                </clipPath>
                <g clip-path="url(#clip)">
                    <path d="M 20 20 C 80 0 120 200 180 180" fill="green" stroke="black" stroke-width="10"/>
                </g>
            </svg>"#,
        );
        assert_no_bounding_boxes(tree.root());
    }

    #[test]
    fn use_elements_dont_calculate_bounding_boxes() {
        let tree = parse(
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="200" height="200">
                <defs>
                    <path id="shape" d="M 20 20 C 80 0 120 200 180 180" stroke="black" stroke-width="10"/>
                </defs>
                <use xlink:href="#shape" fill="green"/>
                <use xlink:href="#shape" x="10" y="10" fill="blue"/>
            </svg>"##,
        );
        assert_no_bounding_boxes(tree.root());
    }

    #[test]
    fn user_space_paint_servers_dont_calculate_bounding_boxes() {
        let tree = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200">
                <linearGradient id="lg" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="200" y2="0">
                    <stop offset="0" stop-color="white"/>
                    <stop offset="1" stop-color="black"/>
                </linearGradient>
                <path d="M 20 20 C 80 0 120 200 180 180" fill="url(#lg)" stroke="url(#lg)" stroke-width="10"/>
            </svg>"#,
        );
        assert_no_bounding_boxes(tree.root());
    }

    #[test]
    fn chained_masks_and_clip_paths_expose_all_subroots_in_deterministic_order() {
        let tree = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                <defs>
                    <mask id="m4"><rect id="m4_rect" width="100" height="100" fill="white"/></mask>
                    <mask id="m3" mask="url(#m4)"><rect id="m3_rect" width="100" height="100" fill="white"/></mask>
                    <mask id="m2" mask="url(#m3)"><rect id="m2_rect" width="100" height="100" fill="white"/></mask>
                    <mask id="m1" mask="url(#m2)"><rect id="m1_rect" width="100" height="100" fill="white"/></mask>
                    <clipPath id="c4"><rect id="c4_rect" width="100" height="100"/></clipPath>
                    <clipPath id="c3" clip-path="url(#c4)"><rect id="c3_rect" width="100" height="100"/></clipPath>
                    <clipPath id="c2" clip-path="url(#c3)"><rect id="c2_rect" width="100" height="100"/></clipPath>
                    <clipPath id="c1" clip-path="url(#c2)"><rect id="c1_rect" width="100" height="100"/></clipPath>
                </defs>
                <g id="masked" mask="url(#m1)" clip-path="url(#c1)">
                    <rect width="100" height="100" fill="black"/>
                </g>
            </svg>"#,
        );

        let masked_node = tree
            .root()
            .children()
            .iter()
            .find(|node| node.id() == "masked")
            .expect("masked group");
        let mut subroot_child_ids = Vec::new();
        masked_node.subroots(|subroot| {
            for child in subroot.children() {
                subroot_child_ids.push(child.id().to_owned());
            }
        });
        assert_eq!(
            subroot_child_ids,
            vec![
                "c1_rect", "c2_rect", "c3_rect", "c4_rect", "m1_rect", "m2_rect", "m3_rect",
                "m4_rect",
            ]
        );

        let mask_ids: Vec<&str> = tree.masks().iter().map(|mask| mask.id()).collect();
        for id in ["m1", "m2", "m3", "m4"] {
            assert!(mask_ids.contains(&id), "missing mask {id} in {mask_ids:?}");
        }
        let clip_ids: Vec<&str> = tree.clip_paths().iter().map(|clip| clip.id()).collect();
        for id in ["c1", "c2", "c3", "c4"] {
            assert!(
                clip_ids.contains(&id),
                "missing clipPath {id} in {clip_ids:?}"
            );
        }
    }

    #[test]
    fn deep_pattern_chain_returns_limit_error_without_stack_overflow() {
        for (depth, units) in [
            (300usize, "objectBoundingBox"),
            (500usize, "objectBoundingBox"),
            (300usize, "userSpaceOnUse"),
        ] {
            let mut svg = String::from(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>"#,
            );
            for i in 0..depth {
                if i + 1 == depth {
                    svg.push_str(&format!(
                        r#"<pattern id="p{i}" width="10" height="10" patternUnits="{units}"><rect width="10" height="10" fill="black"/></pattern>"#
                    ));
                } else {
                    let next = i + 1;
                    svg.push_str(&format!(
                        r#"<pattern id="p{i}" width="10" height="10" patternUnits="{units}"><rect width="10" height="10" fill="url(#p{next})"/></pattern>"#
                    ));
                }
            }
            svg.push_str(r#"</defs><rect width="100" height="100" fill="url(#p0)"/></svg>"#);

            let err = Tree::from_str(
                &svg,
                &crate::Options::default(),
                &crate::Resolvers::default(),
            )
            .expect_err("deep pattern chain must be rejected cleanly");
            assert!(
                matches!(err, crate::Error::ElementsLimitReached),
                "depth={depth} units={units} returned unexpected error: {err:?}"
            );
        }
    }

    #[test]
    fn binary_mask_dag_terminates_cleanly_under_both_unit_modes() {
        let build_dag = |units: &str| {
            let mut svg = String::from(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>"#,
            );
            for i in 0..25usize {
                let next = i + 1;
                svg.push_str(&format!(
                    r#"<mask id="m{i}" maskUnits="{units}"><g mask="url(#m{next})"><rect width="100" height="100" fill="white"/></g><g mask="url(#m{next})"><rect width="100" height="100" fill="white"/></g></mask>"#
                ));
            }
            svg.push_str(&format!(
                r#"<mask id="m25" maskUnits="{units}"><rect width="100" height="100" fill="white"/></mask></defs><rect width="100" height="100" mask="url(#m0)"/></svg>"#
            ));
            svg
        };

        let obb_err = Tree::from_str(
            &build_dag("objectBoundingBox"),
            &crate::Options::default(),
            &crate::Resolvers::default(),
        )
        .expect_err("objectBoundingBox binary mask DAG must hit conversion work limit");
        assert!(matches!(obb_err, crate::Error::ElementsLimitReached));

        // Shared userSpaceOnUse masks reuse cached subtrees; post-parse collectors must stay O(N).
        let tree = Tree::from_str(
            &build_dag("userSpaceOnUse"),
            &crate::Options::default(),
            &crate::Resolvers::default(),
        )
        .expect("userSpaceOnUse shared DAG should parse in bounded O(N) work");
        assert!(tree.masks().len() <= 26);
    }

    #[test]
    fn at_rule_string_and_comment_brace_smuggling_is_never_parsed() {
        for svg in [
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                <style>@font-face{font-family:"} #g0{mask:url(#m1);}";}</style>
                <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                <g id="g0"><rect width="100" height="100" fill="black"/></g>
            </svg>"#,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                <style>@font-face{ /* } #g0{mask:url(#m1);} */ }</style>
                <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                <g id="g0"><rect width="100" height="100" fill="black"/></g>
            </svg>"#,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                <style>@page{ margin: 0; /* } #g0{mask:url(#m1);} */ } #ok { opacity: 0.5; }</style>
                <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                <g id="g0"><rect id="ok" width="100" height="100" fill="black"/></g>
            </svg>"#,
        ] {
            let tree = parse(svg);
            assert!(
                tree.masks().is_empty(),
                "smuggled mask rule inside @-rule must never be parsed or applied: {svg}"
            );
        }
    }

    #[test]
    fn namespaced_style_attributes_and_elements_are_ignored() {
        let smuggled_attr = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:x="urn:x" width="100" height="100">
                <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                <g id="g0" x:style="mask:url(#m1)"><rect width="100" height="100" fill="black"/></g>
            </svg>"#,
        );
        assert!(smuggled_attr.masks().is_empty());

        let smuggled_elem = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:x="urn:x" width="100" height="100">
                <x:style>#g0{mask:url(#m1)}</x:style>
                <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                <g id="g0"><rect width="100" height="100" fill="black"/></g>
            </svg>"#,
        );
        assert!(smuggled_elem.masks().is_empty());

        let unbound_wins = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                <g id="g0" style="mask:url(#m1)" xml:style="mask:none"><rect width="100" height="100" fill="black"/></g>
            </svg>"#,
        );
        assert_eq!(unbound_wins.masks().len(), 1);
    }

    #[test]
    fn css3_rule_and_declaration_parser_blocks_simplecss_smuggling_differentials() {
        let smuggled_cases = [
            (
                "block-end brace inside string after malformed declaration",
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                    <style>g{a:/ "} #g0{mask:url(#m1);}";}</style>
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g id="g0"><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
            (
                "block-end brace inside comment after malformed declaration",
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                    <style>g{a:/ /* } #g0{mask:url(#m1);} */ ;}</style>
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g id="g0"><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
            (
                "selector recovery brace inside attribute selector string",
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                    <style>#g0, g[a^="{mask:url(#m1);}"] { opacity: 1; }</style>
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g id="g0"><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
            (
                "even-backslash escaped quote string merging in stylesheet",
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                    <style>#g0{font-family:"\\";content:";mask:url(#m1);"}</style>
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g id="g0"><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
            (
                "even-backslash escaped quote string merging in inline style",
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g id="g0" style='font-family:"\\";content:";mask:url(#m1);"'><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
            (
                "closing paren inside function string argument in stylesheet",
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                    <style>#g0{content:foo(");mask:url(#m1);a:")}</style>
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g id="g0"><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
            (
                "closing paren inside function string argument in inline style",
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g id="g0" style='content:foo(");mask:url(#m1);a:")'><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
        ];

        for (label, svg) in smuggled_cases {
            let tree = parse(svg);
            assert!(
                tree.masks().is_empty(),
                "{label}: smuggled mask declaration must never be parsed or applied"
            );
        }

        // Valid declarations after strings with even backslashes, comments, or skipped
        // malformed declarations must still parse and apply cleanly.
        let valid_tree = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                <style>
                    /* leading comment */
                    #g0 { font-family: "\\"; /* mid */ mask: url(#m1) !important; mask: none; }
                </style>
                <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                <g id="g0"><rect width="100" height="100" fill="black"/></g>
            </svg>"#,
        );
        assert_eq!(valid_tree.masks().len(), 1);
    }

    #[test]
    fn css_selectors_ignore_namespaced_attributes_and_non_svg_elements() {
        let non_matching_cases = [
            (
                "xml:class must not match .hit",
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                    <style>.hit{mask:url(#m1)}</style>
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g xml:class="hit"><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
            (
                "x:class must not match .hit",
                r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:x="urn:x" width="100" height="100">
                    <style>.hit{mask:url(#m1)}</style>
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g x:class="hit"><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
            (
                "xml:id must not match #idhit",
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                    <style>#idhit{mask:url(#m1)}</style>
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g xml:id="idhit"><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
            (
                "x:id must not match #idhit",
                r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:x="urn:x" width="100" height="100">
                    <style>#idhit{mask:url(#m1)}</style>
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g x:id="idhit"><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
            (
                "namespaced attribute must not match [data=hit]",
                r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:x="urn:x" width="100" height="100">
                    <style>[data="hit"]{mask:url(#m1)}</style>
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g x:data="hit"><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
            (
                "non-SVG sibling <x:g/> must not match g + rect",
                r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:x="urn:x" width="100" height="100">
                    <style>g + rect{mask:url(#m1)}</style>
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <x:g/><rect width="100" height="100" fill="black"/>
                </svg>"#,
            ),
            (
                "non-SVG sibling <x:g/> must not match g ~ rect",
                r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:x="urn:x" width="100" height="100">
                    <style>g ~ rect{mask:url(#m1)}</style>
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <x:g/><rect width="100" height="100" fill="black"/>
                </svg>"#,
            ),
        ];

        for (label, svg) in non_matching_cases {
            let tree = parse(svg);
            assert!(
                tree.masks().is_empty(),
                "{label}: namespaced attribute or foreign element must not match CSS selector"
            );
        }

        // Unbound attributes and SVG elements still match normally.
        let matching = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                <style>g + rect.hit#idhit{mask:url(#m1)}</style>
                <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                <g/><rect id="idhit" class="hit" width="100" height="100" fill="black"/>
            </svg>"#,
        );
        assert_eq!(matching.masks().len(), 1);
    }

    #[test]
    fn unquoted_url_token_comments_and_escaped_url_variants_cannot_smuggle_rules() {
        let smuggled_cases = [
            (
                "stylesheet url(#a/*) unquoted url-token",
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                    <style>#g0 { background: url(#a/*); } #fake { content: "*/); mask: url(#m1); /*" /* */; }</style>
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g id="g0"><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
            (
                "stylesheet URL(#a/*) uppercase unquoted url-token",
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                    <style>#g0 { background: URL(#a/*); } #fake { content: "*/); mask: url(#m1); /*" /* */; }</style>
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g id="g0"><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
            (
                "stylesheet escaped \\75rl(#a/*) unquoted url-token",
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                    <style>#g0 { background: \75rl(#a/*); } #fake { content: "*/); mask: url(#m1); /*" /* */; }</style>
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g id="g0"><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
            (
                "stylesheet escaped \\75 rl(#a/*) with hex trailing space",
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                    <style>#g0 { background: \75 rl(#a/*); } #fake { content: "*/); mask: url(#m1); /*" /* */; }</style>
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g id="g0"><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
            (
                "inline style url(#a/*) unquoted url-token",
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g id="g0" style='background:url(#a/*);content:"*/);mask:url(#m1);/*" /* */;'><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
            (
                "inline style URL(#a/*) uppercase unquoted url-token",
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g id="g0" style='background:URL(#a/*);content:"*/);mask:url(#m1);/*" /* */;'><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
            (
                "inline style escaped \\75rl(#a/*) unquoted url-token",
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g id="g0" style='background:\75rl(#a/*);content:"*/);mask:url(#m1);/*" /* */;'><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
            (
                "at-rule brace inside unquoted url-token",
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                    <style>@font-face { src: url(#a}); #g0 { mask: url(#m1); } }</style>
                    <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                    <g id="g0"><rect width="100" height="100" fill="black"/></g>
                </svg>"#,
            ),
        ];

        for (label, svg) in smuggled_cases {
            let tree = parse(svg);
            assert!(
                tree.masks().is_empty(),
                "{label}: smuggled mask declaration via unquoted <url-token> must never be applied"
            );
        }

        // Quoted url("...") functions and valid url(#m1) declarations must still work normally.
        let valid_quoted = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                <style>#g0 { content: url("a/*"); /* real comment */ mask: url(#m1); }</style>
                <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
                <g id="g0"><rect width="100" height="100" fill="black"/></g>
            </svg>"#,
        );
        assert_eq!(valid_quoted.masks().len(), 1);
    }

    #[test]
    fn at_rule_braces_inside_parens_cannot_smuggle_rules() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <style>@media ({}) #g0 { mask: url(#m1); }</style>
            <defs><mask id="m1"><rect width="100" height="100" fill="white"/></mask></defs>
            <g id="g0"><rect width="100" height="100" fill="black"/></g>
        </svg>"#;
        let tree = parse(svg);
        assert!(
            tree.masks().is_empty(),
            "braces inside at-rule parenthesized prelude must not prematurely terminate the at-rule"
        );
    }

    #[test]
    fn css_comments_preserve_compound_selectors_and_case_insensitive_important() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <style>
                rect/*c*/.box { fill: #00ff00; }
                g/*c*/rect { fill: #ff0000; }
                #imp { fill: #112233 !IMPORTANT; }
                #imp { fill: #445566; }
            </style>
            <g>
                <rect id="r1" class="box" width="10" height="10"/>
                <rect id="r2" width="10" height="10" fill="#0000ff"/>
                <rect id="imp" width="10" height="10"/>
            </g>
        </svg>"##;
        let tree = parse(svg);
        let fill_color = |id: &str| {
            let Some(Node::Path(path)) = tree.node_by_id(id) else {
                panic!("missing path {id}");
            };
            match path.fill().map(|f| f.paint()) {
                Some(Paint::Color(c)) => *c,
                other => panic!("unexpected fill for {id}: {other:?}"),
            }
        };
        assert_eq!(fill_color("r1"), Color::new_rgb(0x00, 0xff, 0x00));
        assert_eq!(fill_color("r2"), Color::new_rgb(0x00, 0x00, 0xff));
        assert_eq!(fill_color("imp"), Color::new_rgb(0x11, 0x22, 0x33));
    }

    #[test]
    fn upstream_clip_mask_gradient_image_and_filter_hardening() {
        // #1275: clip-path / mask pointing to non-clipPath / non-mask elements must be ignored.
        let bad_refs = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                <defs><rect id="not-clip" width="50" height="50"/></defs>
                <rect id="a" width="100" height="100" clip-path="url(#not-clip)" mask="url(#not-clip)"/>
            </svg>"#,
        );
        assert!(bad_refs.clip_paths().is_empty());
        assert!(bad_refs.masks().is_empty());

        // #1276: visibility="hidden" elements inside <clipPath> must be skipped.
        let hidden_clip = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                <defs>
                    <clipPath id="cp">
                        <rect width="10" height="10" visibility="hidden"/>
                        <rect x="20" y="20" width="30" height="30"/>
                    </clipPath>
                </defs>
                <rect width="100" height="100" clip-path="url(#cp)"/>
            </svg>"#,
        );
        assert_eq!(hidden_clip.clip_paths().len(), 1);
        assert_eq!(hidden_clip.clip_paths()[0].root().children().len(), 1);

        // #1226: invalid gradientTransform on child inherits parent gradientTransform.
        let grad_inherit = parse(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                <defs>
                    <linearGradient id="g1" gradientUnits="userSpaceOnUse" gradientTransform="translate(15, 25)">
                        <stop offset="0" stop-color="red"/>
                        <stop offset="1" stop-color="blue"/>
                    </linearGradient>
                    <linearGradient id="g2" href="#g1" gradientTransform="invalid"/>
                </defs>
                <rect width="100" height="100" fill="url(#g2)"/>
            </svg>"##,
        );
        assert_eq!(grad_inherit.linear_gradients().len(), 1);
        assert_eq!(
            grad_inherit.linear_gradients()[0].transform(),
            Transform::from_translate(15.0, 25.0)
        );

        // #1249 + finite math guards: extreme image dimensions, filters, and objectBoundingBox
        // coordinates must never panic.
        let extreme = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <defs>
                <filter id="f1">
                    <feTurbulence baseFrequency="1e40"/>
                    <feMorphology radius="1e40"/>
                    <feConvolveMatrix order="100000 100000" kernelMatrix="1"/>
                </filter>
                <pattern id="p1" width="1" height="1"><rect width="1" height="1"/></pattern>
                <mask id="m1"><rect width="1" height="1" fill="white"/></mask>
            </defs>
            <image width="1e-20" height="1e10" href="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR4nGNgAAAAAgABSK+kcQAAAABJRU5ErkJggg=="/>
            <rect x="0" y="0" width="1e38" height="1e38" fill="url(#p1)" mask="url(#m1)" filter="url(#f1)"/>
        </svg>"#;
        let _ = parse(extreme);
    }

    #[cfg(feature = "text")]
    #[test]
    fn default_object_bounding_box_filter_preserves_missing_font_omissions() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <defs><filter id="f"><feGaussianBlur stdDeviation="2"/></filter></defs>
            <g filter="url(#f)">
                <text x="10" y="50" font-family="NoSuchFontForOmissionTest">hello</text>
            </g>
        </svg>"#;
        let opt = crate::Options::default();
        let tree = Tree::from_str(svg, &opt, &crate::Resolvers::default()).unwrap();
        assert!(
            tree.root.text_font_omissions().0,
            "missing-font omission must be preserved when default objectBoundingBox filter prunes empty text group"
        );
    }

    #[test]
    fn default_string_resolver_enforces_parse_limits_on_file_svg() {
        let dir = std::env::temp_dir().join(format!(
            "merman-usvg-string-resolver-limit-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let child_path = dir.join("child.svg");
        let child_svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><image width="10" height="10" href="data:image/png;base64,{}"/></svg>"#,
            "AAAA".repeat(120)
        );
        std::fs::write(&child_path, &child_svg).unwrap();

        let outer_svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">
            <image width="10" height="10" href="child.svg"/>
        </svg>"#;
        let options = crate::Options {
            resources_dir: Some(dir.clone()),
            ..crate::Options::default()
        };
        let limits = crate::ParseLimits {
            max_embedded_image_bytes: Some(128),
            ..Default::default()
        };
        let result =
            Tree::from_str_with_limits(outer_svg, &options, &crate::Resolvers::default(), &limits);
        let _ = std::fs::remove_file(&child_path);
        let _ = std::fs::remove_dir(&dir);

        assert!(
            matches!(result, Err(crate::Error::ElementsLimitReached)),
            "expected ElementsLimitReached when nested file SVG exceeds ParseLimits, got {result:?}"
        );
    }
}
