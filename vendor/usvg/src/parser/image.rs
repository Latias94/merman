// Copyright 2018 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use svgtypes::{AspectRatio, Length};

use super::svgtree::{AId, SvgNode};
use super::{Error, OptionLog, Options, ParseBudget, Resolvers, converter};
use crate::tree::GroupBoundingBoxes;
use crate::{
    ClipPath, Group, Image, ImageKind, ImageRendering, Node, NonZeroRect, Path, Size, Transform,
    Tree, Visibility,
};

/// A shorthand for [ImageHrefResolver]'s data function.
pub type ImageHrefDataResolverFn<'a> =
    Box<dyn Fn(&str, Arc<Vec<u8>>, &Options, &Resolvers) -> Option<ImageKind> + Send + Sync + 'a>;

/// A shorthand for [ImageHrefResolver]'s string function.
pub type ImageHrefStringResolverFn<'a> =
    Box<dyn Fn(&str, &Options, &Resolvers) -> Option<ImageKind> + Send + Sync + 'a>;

/// Image resolution during a parse with deferred font configuration.
#[cfg(feature = "text")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageHrefPolicy {
    /// Resolve data URLs and local files with the built-in decoders.
    DataAndFiles,
    /// Resolve data URLs with the built-in decoders and ignore other references.
    DataOnly,
    /// Invoke the supplied image resolvers. They own any trees they construct.
    Configured,
}

/// An `xlink:href` resolver for `<image>` elements.
///
/// This type can be useful if you want to have an alternative `xlink:href` handling
/// to the default one. For example, you can forbid access to local files (which is allowed by default)
/// or add support for resolving actual URLs (usvg doesn't do any network requests).
pub struct ImageHrefResolver<'a> {
    /// Resolver function that will be used when `xlink:href` contains a
    /// [Data URL](https://developer.mozilla.org/en-US/docs/Web/HTTP/Basics_of_HTTP/Data_URIs).
    ///
    /// A function would be called with mime, decoded base64 data, parsing options and resolvers.
    pub resolve_data: ImageHrefDataResolverFn<'a>,

    /// Resolver function that will be used to handle an arbitrary string in `xlink:href`.
    pub resolve_string: ImageHrefStringResolverFn<'a>,
}

impl Default for ImageHrefResolver<'_> {
    fn default() -> Self {
        ImageHrefResolver {
            resolve_data: ImageHrefResolver::default_data_resolver(),
            resolve_string: ImageHrefResolver::default_string_resolver(),
        }
    }
}

impl ImageHrefResolver<'_> {
    /// Creates a default
    /// [Data URL](https://developer.mozilla.org/en-US/docs/Web/HTTP/Basics_of_HTTP/Data_URIs)
    /// resolver closure.
    ///
    /// base64 encoded data is already decoded.
    ///
    /// The default implementation would try to load JPEG, PNG, GIF, WebP, SVG and SVGZ types.
    /// Note that it will simply match the `mime` or data's magic.
    /// The actual images would not be decoded. It's up to the renderer.
    /// When called by the parser, nested SVG images share the enclosing image byte budget.
    pub fn default_data_resolver() -> ImageHrefDataResolverFn<'static> {
        Box::new(|mime, data, opts, resolvers| {
            let context = DATA_RESOLVER_CONTEXT.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .filter(|context| Arc::ptr_eq(&context.payload, &data))
                    .cloned()
            });
            resolve_data(mime, data, |data| {
                let Some(context) = context else {
                    return load_sub_svg(data, opts, resolvers);
                };
                let tree = load_nested(
                    data,
                    opts,
                    resolvers,
                    &context.budget,
                    true,
                    |text, options, nested_resolvers| {
                        Tree::from_str_with_budget(
                            text,
                            options,
                            nested_resolvers,
                            Rc::clone(&context.budget),
                            #[cfg(feature = "text")]
                            false,
                        )
                    },
                );
                if tree.as_ref().is_err_and(Error::is_limit_exceeded) {
                    context.limit_exceeded.set(true);
                }
                sub_svg_image(tree)
            })
        })
    }

    /// Creates a default string resolver.
    ///
    /// The default implementation treats an input string as a file path and tries to open.
    /// If a string is an URL or something else it would be ignored.
    ///
    /// Paths have to be absolute or relative to the input SVG file or relative to
    /// [Options::resources_dir](crate::Options::resources_dir).
    pub fn default_string_resolver() -> ImageHrefStringResolverFn<'static> {
        Box::new(|href, opts, resolvers| {
            let scoped = STRING_RESOLVER_CONTEXT.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .filter(|context| context.href == href)
                    .cloned()
            });
            let Some(context) = scoped else {
                return resolve_path(href, opts, |data| load_sub_svg(data, opts, resolvers));
            };
            resolve_path(href, opts, |data| {
                let tree = load_nested(
                    data,
                    opts,
                    resolvers,
                    &context.budget,
                    false,
                    |text, options, nested_resolvers| {
                        Tree::from_str_with_budget(
                            text,
                            options,
                            nested_resolvers,
                            Rc::clone(&context.budget),
                            #[cfg(feature = "text")]
                            false,
                        )
                    },
                );
                if tree.as_ref().is_err_and(Error::is_limit_exceeded) {
                    context.limit_exceeded.set(true);
                }
                sub_svg_image(tree)
            })
        })
    }
}

// The public resolver signature cannot carry parse state or return a limit error. Scope the
// state to the callback and its original payload so the built-in resolver can also be forwarded.
struct DataResolverContext {
    payload: Arc<Vec<u8>>,
    budget: Rc<ParseBudget>,
    limit_exceeded: Cell<bool>,
}

struct StringResolverContext {
    href: String,
    budget: Rc<ParseBudget>,
    limit_exceeded: Cell<bool>,
}

thread_local! {
    static DATA_RESOLVER_CONTEXT: RefCell<Option<Rc<DataResolverContext>>> = const { RefCell::new(None) };
    static STRING_RESOLVER_CONTEXT: RefCell<Option<Rc<StringResolverContext>>> = const { RefCell::new(None) };
}

struct RestoreDataResolverContext(Option<Rc<DataResolverContext>>);

impl Drop for RestoreDataResolverContext {
    fn drop(&mut self) {
        DATA_RESOLVER_CONTEXT.with(|slot| slot.replace(self.0.take()));
    }
}

struct RestoreStringResolverContext(Option<Rc<StringResolverContext>>);

impl Drop for RestoreStringResolverContext {
    fn drop(&mut self) {
        STRING_RESOLVER_CONTEXT.with(|slot| slot.replace(self.0.take()));
    }
}

fn resolve_data(
    mime: &str,
    data: Arc<Vec<u8>>,
    load_svg: impl FnOnce(&[u8]) -> Option<ImageKind>,
) -> Option<ImageKind> {
    match mime {
        "image/jpg" | "image/jpeg" => Some(ImageKind::JPEG(data)),
        "image/png" => Some(ImageKind::PNG(data)),
        "image/gif" => Some(ImageKind::GIF(data)),
        "image/webp" => Some(ImageKind::WEBP(data)),
        "image/svg+xml" => load_svg(&data),
        "text/plain" => match get_image_data_format(&data) {
            Some(ImageFormat::JPEG) => Some(ImageKind::JPEG(data)),
            Some(ImageFormat::PNG) => Some(ImageKind::PNG(data)),
            Some(ImageFormat::GIF) => Some(ImageKind::GIF(data)),
            Some(ImageFormat::WEBP) => Some(ImageKind::WEBP(data)),
            _ => load_svg(&data),
        },
        _ => None,
    }
}

fn percent_decode(text: &str) -> Result<std::borrow::Cow<'_, str>, ()> {
    if !text.contains('%') {
        return Ok(std::borrow::Cow::Borrowed(text));
    }

    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if let (Some(hi), Some(lo)) = (
                bytes.get(i + 1).copied().and_then(hex),
                bytes.get(i + 2).copied().and_then(hex),
            ) {
                decoded.push(hi << 4 | lo);
                i += 3;
                continue;
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }

    String::from_utf8(decoded)
        .map(std::borrow::Cow::Owned)
        .map_err(|_| ())
}

fn resolve_path(
    href: &str,
    opts: &Options,
    load_svg: impl FnOnce(&[u8]) -> Option<ImageKind>,
) -> Option<ImageKind> {
    let Ok(decoded) = percent_decode(href) else {
        log::warn!("'{}' does not percent-decode to valid UTF-8.", href);
        return None;
    };
    let path = opts.get_abs_path(std::path::Path::new(&*decoded));

    if path.exists() {
        let data = match std::fs::read(&path) {
            Ok(data) => data,
            Err(_) => {
                log::warn!("Failed to load '{}'. Skipped.", href);
                return None;
            }
        };

        match get_image_file_format(&path, &data) {
            Some(ImageFormat::JPEG) => Some(ImageKind::JPEG(Arc::new(data))),
            Some(ImageFormat::PNG) => Some(ImageKind::PNG(Arc::new(data))),
            Some(ImageFormat::GIF) => Some(ImageKind::GIF(Arc::new(data))),
            Some(ImageFormat::WEBP) => Some(ImageKind::WEBP(Arc::new(data))),
            Some(ImageFormat::SVG) => load_svg(&data),
            _ => {
                log::warn!("'{}' is not a PNG, JPEG, GIF, WebP or SVG(Z) image.", href);
                None
            }
        }
    } else {
        log::warn!("'{}' is not a path to an image.", href);
        None
    }
}

impl std::fmt::Debug for ImageHrefResolver<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ImageHrefResolver { .. }")
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum ImageFormat {
    PNG,
    JPEG,
    GIF,
    WEBP,
    SVG,
}

pub(crate) fn convert(
    node: SvgNode,
    state: &converter::State,
    cache: &mut converter::Cache,
    parent: &mut Group,
) -> Option<()> {
    let href = node
        .try_attribute(AId::Href)
        .log_none(|| log::warn!("Image lacks the 'xlink:href' attribute. Skipped."))?;

    let kind = get_href_data(href, state, cache)?;

    let visibility: Visibility = node.find_attribute(AId::Visibility).unwrap_or_default();
    let visible = visibility == Visibility::Visible;

    let rendering_mode = node
        .find_attribute(AId::ImageRendering)
        .unwrap_or(state.opt.image_rendering);

    // Nodes generated by markers must not have an ID. Otherwise we would have duplicates.
    let id = if !state.inside_marker {
        node.element_id().to_string()
    } else {
        String::new()
    };

    let actual_size = kind.actual_size()?;

    let x = node.convert_user_length(AId::X, state, Length::zero());
    let y = node.convert_user_length(AId::Y, state, Length::zero());
    let mut width = node.convert_user_length(
        AId::Width,
        state,
        Length::new_number(actual_size.width() as f64),
    );
    let mut height = node.convert_user_length(
        AId::Height,
        state,
        Length::new_number(actual_size.height() as f64),
    );

    match (
        node.attribute::<Length>(AId::Width),
        node.attribute::<Length>(AId::Height),
    ) {
        (Some(_), None) => {
            // Only width was defined, so we need to scale height accordingly.
            height = actual_size.height() * (width / actual_size.width());
        }
        (None, Some(_)) => {
            // Only height was defined, so we need to scale width accordingly.
            width = actual_size.width() * (height / actual_size.height());
        }
        _ => {}
    };

    let aspect: AspectRatio = node.attribute(AId::PreserveAspectRatio).unwrap_or_default();

    let rect = NonZeroRect::from_xywh(x, y, width, height);
    let rect = rect.log_none(|| log::warn!("Image has an invalid size. Skipped."))?;

    convert_inner(
        kind,
        id,
        visible,
        rendering_mode,
        aspect,
        actual_size,
        rect,
        cache,
        parent,
    )
}

pub(crate) fn convert_inner(
    kind: ImageKind,
    id: String,
    visible: bool,
    rendering_mode: ImageRendering,
    aspect: AspectRatio,
    actual_size: Size,
    rect: NonZeroRect,
    cache: &mut converter::Cache,
    parent: &mut Group,
) -> Option<()> {
    let aligned_size = fit_view_box(actual_size, rect, aspect)
        .log_none(|| log::warn!("Image has an invalid size. Skipped."))?;
    let (aligned_x, aligned_y) = crate::aligned_pos(
        aspect.align,
        rect.x(),
        rect.y(),
        rect.width() - aligned_size.width(),
        rect.height() - aligned_size.height(),
    );
    let view_box = NonZeroRect::from_xywh(
        aligned_x,
        aligned_y,
        aligned_size.width(),
        aligned_size.height(),
    )
    .log_none(|| log::warn!("Image has an invalid size. Skipped."))?;

    let image_ts = Transform::from_row(
        view_box.width() / actual_size.width(),
        0.0,
        0.0,
        view_box.height() / actual_size.height(),
        view_box.x(),
        view_box.y(),
    );

    let abs_transform = parent.abs_transform.pre_concat(image_ts);
    let abs_bounding_box = view_box.transform(parent.abs_transform)?;

    let mut g = Group::empty();
    g.id = id;
    g.children.push(Node::Image(Box::new(Image {
        id: String::new(),
        visible,
        size: actual_size,
        rendering_mode,
        kind,
        abs_transform,
        abs_bounding_box,
    })));
    g.transform = image_ts;
    g.abs_transform = abs_transform;

    if aspect.slice {
        // Image slice acts like a rectangular clip.
        let mut path = Path::new_simple(Arc::new(tiny_skia_path::PathBuilder::from_rect(
            rect.to_rect(),
        )));
        path.fill = Some(crate::Fill::default());

        let mut clip = ClipPath::empty(cache.gen_clip_path_id());
        clip.root.children.push(Node::Path(Box::new(path)));

        let mut g2 = Group::empty();
        std::mem::swap(&mut g.id, &mut g2.id);
        g2.abs_transform = parent.abs_transform;
        g2.clip_path = Some(Arc::new(clip));
        g2.children.push(Node::Group(Box::new(g)));

        let bbox = rect.to_rect();
        let mut bounding_boxes = GroupBoundingBoxes {
            bounding_box: OnceLock::from(Some(bbox)),
            stroke_bounding_box: OnceLock::from(Some(bbox)),
            ..GroupBoundingBoxes::default()
        };
        if let Some(abs) = bbox.transform(g2.abs_transform) {
            bounding_boxes.abs_bounding_box = OnceLock::from(Some(abs));
            bounding_boxes.abs_stroke_bounding_box = OnceLock::from(Some(abs));
        }
        g2.bounding_boxes = OnceLock::from(Box::new(bounding_boxes));

        parent.children.push(Node::Group(Box::new(g2)));
    } else {
        parent.children.push(Node::Group(Box::new(g)));
    }

    Some(())
}

pub(crate) fn get_href_data(
    href: &str,
    state: &converter::State,
    cache: &mut converter::Cache,
) -> Option<ImageKind> {
    #[cfg(feature = "text")]
    let built_in = cache
        .text_font_session
        .filter(|(_, policy)| *policy != ImageHrefPolicy::Configured);
    #[cfg(feature = "text")]
    let resolve_nested = |data: &[u8], embedded: bool, cache: &mut converter::Cache| {
        let budget = &cache.budget;
        let tree = load_nested(
            data,
            state.opt,
            state.resolvers,
            budget,
            embedded,
            |text, options, nested_resolvers| match built_in {
                Some((session, _)) => Tree::from_str_with_session(
                    text,
                    options,
                    nested_resolvers,
                    session,
                    ImageHrefPolicy::DataOnly,
                    Rc::clone(budget),
                ),
                None => Tree::from_str_with_budget(
                    text,
                    options,
                    nested_resolvers,
                    Rc::clone(budget),
                    true,
                ),
            },
        );
        if tree.as_ref().is_err_and(Error::is_limit_exceeded) {
            cache.limit_exceeded = true;
        }
        sub_svg_image(tree)
    };
    if let Ok(url) = data_url::DataUrl::process(href) {
        let mut data = Vec::new();
        let mut limit_exceeded = false;
        let decode_result = url.decode(|chunk| {
            if !cache.budget.should_continue() {
                limit_exceeded = true;
                return Err(());
            }
            if let Some(max_per_image) = cache.budget.limits.max_embedded_image_bytes
                && data.len().saturating_add(chunk.len()) > max_per_image
            {
                limit_exceeded = true;
                return Err(());
            }
            if !cache.budget.charge_image_bytes(chunk.len()) {
                limit_exceeded = true;
                return Err(());
            }
            data.extend_from_slice(chunk);
            Ok(())
        });
        if limit_exceeded {
            cache.limit_exceeded = true;
            return None;
        }
        decode_result.ok()?;

        let mime = format!(
            "{}/{}",
            url.mime_type().type_.as_str(),
            url.mime_type().subtype.as_str()
        );

        let data = Arc::new(data);
        #[cfg(feature = "text")]
        if cache.builtin_data_only_images || built_in.is_some() {
            return resolve_data(&mime, data, |data| resolve_nested(data, true, cache));
        }
        let context = Rc::new(DataResolverContext {
            payload: Arc::clone(&data),
            budget: Rc::clone(&cache.budget),
            limit_exceeded: Cell::new(false),
        });
        let _restore = RestoreDataResolverContext(
            DATA_RESOLVER_CONTEXT.with(|slot| slot.replace(Some(Rc::clone(&context)))),
        );
        let kind =
            (state.resolvers.image_href.resolve_data)(&mime, data, state.opt, state.resolvers);
        cache.limit_exceeded |= context.limit_exceeded.get();
        kind
    } else {
        #[cfg(feature = "text")]
        if cache.builtin_data_only_images {
            return None;
        }
        #[cfg(feature = "text")]
        if let Some((_, policy)) = built_in {
            return match policy {
                ImageHrefPolicy::DataAndFiles => {
                    resolve_path(href, state.opt, |data| resolve_nested(data, false, cache))
                }
                _ => None,
            };
        }
        let context = Rc::new(StringResolverContext {
            href: href.to_owned(),
            budget: Rc::clone(&cache.budget),
            limit_exceeded: Cell::new(false),
        });
        let _restore = RestoreStringResolverContext(
            STRING_RESOLVER_CONTEXT.with(|slot| slot.replace(Some(Rc::clone(&context)))),
        );
        let kind = (state.resolvers.image_href.resolve_string)(href, state.opt, state.resolvers);
        cache.limit_exceeded |= context.limit_exceeded.get();
        kind
    }
}

fn load_nested(
    data: &[u8],
    opt: &Options,
    resolvers: &Resolvers,
    budget: &ParseBudget,
    embedded: bool,
    parse: impl FnOnce(&str, &Options, &Resolvers) -> Result<Tree, Error>,
) -> Result<Tree, Error> {
    if opt.max_depth == 0 {
        return Err(Error::ElementsLimitReached);
    }
    let mut cap = budget.limits.max_svgz_bytes;
    if embedded && data.starts_with(&[0x1f, 0x8b]) {
        cap = cap.min(budget.limits.max_embedded_image_bytes.unwrap_or(usize::MAX));
        if let Some(remaining) = budget.remaining_image_bytes() {
            // The data URL decoder already charged the compressed bytes.
            cap = cap.min(data.len().saturating_add(remaining));
        }
    }
    let decoded = super::decode_svg_data(data, cap)?;
    if embedded && !budget.charge_image_bytes(decoded.len().saturating_sub(data.len())) {
        return Err(Error::ElementsLimitReached);
    }
    let text = std::str::from_utf8(&decoded).map_err(|_| Error::NotAnUtf8Str)?;
    parse(
        text,
        &Tree::nested_options(opt),
        &Tree::nested_resolvers(resolvers),
    )
}

/// Checks that file has a PNG, a GIF, a JPEG or a WebP magic bytes.
/// Or an SVG(Z) extension.
fn get_image_file_format(path: &std::path::Path, data: &[u8]) -> Option<ImageFormat> {
    let ext = path.extension().and_then(|e| e.to_str())?.to_lowercase();
    if ext == "svg" || ext == "svgz" {
        return Some(ImageFormat::SVG);
    }

    get_image_data_format(data)
}

/// Checks that file has a PNG, a GIF, a JPEG or a WebP magic bytes.
fn get_image_data_format(data: &[u8]) -> Option<ImageFormat> {
    match imagesize::image_type(data).ok()? {
        imagesize::ImageType::Gif => Some(ImageFormat::GIF),
        imagesize::ImageType::Jpeg => Some(ImageFormat::JPEG),
        imagesize::ImageType::Png => Some(ImageFormat::PNG),
        imagesize::ImageType::Webp => Some(ImageFormat::WEBP),
        _ => None,
    }
}

/// Tries to load the `ImageData` content as an SVG image or emits a warning and returns `None`.
pub(crate) fn load_sub_svg(data: &[u8], opt: &Options, resolvers: &Resolvers) -> Option<ImageKind> {
    sub_svg_image(Tree::from_data_nested(data, opt, resolvers))
}

fn sub_svg_image(tree: Result<Tree, super::Error>) -> Option<ImageKind> {
    match tree {
        Ok(tree) => Some(ImageKind::SVG(tree)),
        Err(_) => {
            log::warn!("Failed to load nested SVG image.");
            None
        }
    }
}

/// Fits size into a viewbox without panicking on extreme aspect ratios.
fn fit_view_box(size: Size, rect: NonZeroRect, aspect: AspectRatio) -> Option<Size> {
    let s = rect.size();

    if aspect.align == svgtypes::Align::None {
        Some(s)
    } else {
        let sw = f64::from(size.width());
        let sh = f64::from(size.height());
        let tw = f64::from(s.width());
        let th = f64::from(s.height());
        let (w, h) = if aspect.slice {
            let scaled_h = (sh * tw) / sw;
            if scaled_h >= th {
                (tw, scaled_h)
            } else {
                ((sw * th) / sh, th)
            }
        } else {
            let scaled_h = (sh * tw) / sw;
            if scaled_h <= th {
                (tw, scaled_h)
            } else {
                ((sw * th) / sh, th)
            }
        };
        Size::from_wh(w as f32, h as f32)
    }
}

#[cfg(all(test, feature = "svgz", feature = "writer"))]
mod tests {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use base64::Engine as _;

    use super::*;

    fn svgz(data: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).unwrap();
        let compressed = encoder.finish().unwrap();
        assert!(compressed.len() < data.len());
        compressed
    }

    fn svg_with_images(payload: &[u8], count: usize) -> String {
        let encoded = base64::engine::general_purpose::STANDARD.encode(payload);
        let image = format!(
            r#"<image width="10" height="10" href="data:image/svg+xml;base64,{encoded}"/>"#,
        );
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10">{}</svg>"#,
            image.repeat(count),
        )
    }

    #[cfg(feature = "text")]
    struct EmptyFonts;
    #[cfg(feature = "text")]
    impl crate::FontResolver for EmptyFonts {
        fn select_font(&self, _: &crate::Font) -> Option<crate::FontKey> {
            None
        }
        fn select_fallback(
            &self,
            _: char,
            _: &crate::Font,
            _: &[crate::FontKey],
        ) -> Option<crate::FontKey> {
            None
        }
        fn load(&self, _: crate::FontKey) -> Option<crate::FontData> {
            None
        }
    }

    #[test]
    fn embedded_svgz_charges_expansion_to_both_image_limits() {
        let raw = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{}<rect width="10" height="10"/></svg>"#,
            " ".repeat(4096),
        );
        let compressed = svgz(raw.as_bytes());
        let source = svg_with_images(&compressed, 2);
        check_svgz_image_limits(
            |limits| {
                Tree::from_str_with_limits(
                    &source,
                    &Options::default(),
                    &Resolvers::default(),
                    limits,
                )
            },
            raw.len(),
        );
        #[cfg(feature = "text")]
        check_svgz_image_limits(
            |limits| {
                Tree::try_from_str_with_text_fonts_and_limits(
                    &source,
                    &Options::default(),
                    &Resolvers::default(),
                    ImageHrefPolicy::DataOnly,
                    limits,
                    |_| Some(Box::new(EmptyFonts)),
                )
                .map(Option::unwrap)
            },
            raw.len(),
        );
    }

    fn check_svgz_image_limits(
        parse: impl Fn(&crate::ParseLimits) -> Result<Tree, Error>,
        decoded_len: usize,
    ) {
        let mut options = crate::ParseLimits {
            max_embedded_image_bytes: Some(decoded_len),
            max_total_embedded_image_bytes: Some(2 * decoded_len),
            ..Default::default()
        };
        let tree = parse(&options).unwrap();
        assert_eq!(tree.root().children().len(), 2);
        for node in tree.root().children() {
            let Node::Group(group) = node else {
                panic!("expected the image viewport group");
            };
            let [Node::Image(image)] = group.children() else {
                panic!("expected an image inside the viewport");
            };
            assert!(matches!(image.kind(), ImageKind::SVG(_)));
        }

        options.max_embedded_image_bytes = Some(decoded_len - 1);
        assert!(matches!(parse(&options), Err(Error::ElementsLimitReached)));

        options.max_embedded_image_bytes = Some(decoded_len);
        options.max_total_embedded_image_bytes = Some(2 * decoded_len - 1);
        assert!(matches!(parse(&options), Err(Error::ElementsLimitReached)));
    }

    #[test]
    fn configured_data_resolver_can_forward_to_default_with_the_shared_budget() {
        let nested = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"/></svg>"#;
        let intermediate = svg_with_images(nested.as_bytes(), 1);
        let source = svg_with_images(intermediate.as_bytes(), 1);
        let calls = AtomicUsize::new(0);
        let default_resolver = ImageHrefResolver::default_data_resolver();
        let resolvers = Resolvers {
            image_href: ImageHrefResolver {
                resolve_data: Box::new(|mime, data, opt, resolvers| {
                    calls.fetch_add(1, Ordering::Relaxed);
                    default_resolver(mime, data, opt, resolvers)
                }),
                resolve_string: Box::new(|_, _, _| None),
            },
            ..Resolvers::default()
        };
        let mut limits = crate::ParseLimits {
            max_total_embedded_image_bytes: Some(intermediate.len() + nested.len() - 1),
            ..Default::default()
        };
        assert!(matches!(
            Tree::from_str_with_limits(&source, &Options::default(), &resolvers, &limits),
            Err(Error::ElementsLimitReached)
        ));
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        limits.max_total_embedded_image_bytes = Some(intermediate.len() + nested.len());
        let tree =
            Tree::from_str_with_limits(&source, &Options::default(), &resolvers, &limits).unwrap();
        assert!(!tree.root().children().is_empty());
        assert_eq!(calls.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn non_utf8_svgz_still_charges_the_expansion_budget() {
        let invalid = vec![0xff; 4096];
        let compressed = svgz(&invalid);
        let source = svg_with_images(&compressed, 2);
        check_invalid_svgz_limit(
            |limits| {
                Tree::from_str_with_limits(
                    &source,
                    &Options::default(),
                    &Resolvers::default(),
                    limits,
                )
            },
            invalid.len(),
        );
        #[cfg(feature = "text")]
        check_invalid_svgz_limit(
            |limits| {
                Tree::try_from_str_with_text_fonts_and_limits(
                    &source,
                    &Options::default(),
                    &Resolvers::default(),
                    ImageHrefPolicy::DataOnly,
                    limits,
                    |_| Some(Box::new(EmptyFonts)),
                )
                .map(Option::unwrap)
            },
            invalid.len(),
        );
    }

    fn check_invalid_svgz_limit(
        parse: impl Fn(&crate::ParseLimits) -> Result<Tree, Error>,
        decoded_len: usize,
    ) {
        let mut options = crate::ParseLimits {
            max_embedded_image_bytes: Some(decoded_len),
            max_total_embedded_image_bytes: Some(2 * decoded_len),
            ..Default::default()
        };
        assert!(parse(&options).unwrap().root().children().is_empty());
        options.max_total_embedded_image_bytes = Some(2 * decoded_len - 1);
        assert!(matches!(parse(&options), Err(Error::ElementsLimitReached)));
    }

    #[test]
    fn nested_svg_reports_exhausted_depth_before_decoding() {
        let mut options = Options {
            max_depth: 0,
            ..Options::default()
        };
        assert!(matches!(
            Tree::from_data_nested(&[0x1f, 0x8b], &options, &Resolvers::default()),
            Err(Error::ElementsLimitReached)
        ));

        let nested = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><g><g><rect width="10" height="10"/></g></g></svg>"#;
        let source = svg_with_images(nested.as_bytes(), 1);
        options.max_depth = 2;
        assert!(matches!(
            Tree::from_str(&source, &options, &Resolvers::default()),
            Err(Error::ElementsLimitReached)
        ));
    }
}
