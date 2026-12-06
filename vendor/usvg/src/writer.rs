// Copyright 2023 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::collections::HashSet;
use std::fmt::{self, Display};
use std::io::Write;
use std::ops::Range;

use svgtypes::{FontFamily, parse_font_families};

use crate::parser::{AId, EId};
use crate::*;

/// Error returned when bounded SVG serialization stops early.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteError<E> {
    /// Serialized output would exceed the configured byte ceiling.
    OutputLimitExceeded {
        /// Byte count that would have been produced.
        actual: u64,
        /// Configured byte ceiling.
        max: u64,
    },
    /// The caller-provided progress hook aborted serialization.
    Aborted(E),
}

impl Tree {
    /// Writes `usvg::Tree` back to SVG.
    pub fn to_string(&self, opt: &WriteOptions) -> String {
        match self.try_to_string_with_root_prefix::<std::convert::Infallible, _>(
            opt,
            "",
            None,
            || Ok(()),
        ) {
            Ok(svg) => svg,
            Err(WriteError::OutputLimitExceeded { .. }) => {
                unreachable!("unbounded serialization cannot exceed output limit")
            }
            Err(WriteError::Aborted(never)) => match never {},
        }
    }

    /// Writes `usvg::Tree` back to SVG while enforcing an incremental output byte ceiling
    /// and cooperative checkpoint hook.
    pub fn try_to_string_with<E, F>(
        &self,
        opt: &WriteOptions,
        max_bytes: Option<u64>,
        on_progress: F,
    ) -> Result<String, WriteError<E>>
    where
        F: FnMut() -> Result<(), E>,
    {
        self.try_to_string_with_root_prefix(opt, "", max_bytes, on_progress)
    }

    /// Writes `usvg::Tree` back to SVG with optional raw child markup inserted immediately
    /// inside the root `<svg>` element, enforcing incremental byte limits and checkpoints.
    pub fn try_to_string_with_root_prefix<E, F>(
        &self,
        opt: &WriteOptions,
        root_prefix_xml: &str,
        max_bytes: Option<u64>,
        mut on_progress: F,
    ) -> Result<String, WriteError<E>>
    where
        F: FnMut() -> Result<(), E>,
    {
        self.try_to_string_with_root(
            opt,
            &SvgRootOptions::default(),
            root_prefix_xml,
            max_bytes,
            &mut on_progress,
        )
    }

    /// Writes SVG with additional root attributes, optional root child markup and a byte ceiling.
    pub fn try_to_string_with_root<E, F>(
        &self,
        opt: &WriteOptions,
        root: &SvgRootOptions,
        root_prefix_xml: &str,
        max_bytes: Option<u64>,
        mut on_progress: F,
    ) -> Result<String, WriteError<E>>
    where
        F: FnMut() -> Result<(), E>,
    {
        convert(
            self,
            opt,
            root,
            root_prefix_xml,
            max_bytes,
            &mut on_progress,
        )
    }
}

/// Optional attributes on the outermost SVG element.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct SvgRootOptions {
    /// Optional `id` attribute on the root element.
    pub id: Option<String>,
    /// Write the viewport dimensions as a zero-origin `viewBox`.
    pub write_view_box: bool,
}

/// Checks that type has a default value.
trait IsDefault: Default {
    /// Checks that type has a default value.
    fn is_default(&self) -> bool;
}

impl<T: Default + PartialEq + Copy> IsDefault for T {
    #[inline]
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// XML writing options.
#[derive(Clone, Debug)]
pub struct WriteOptions {
    /// Used to add a custom prefix to each element ID during writing.
    pub id_prefix: Option<String>,

    /// Do not convert text into paths.
    ///
    /// Default: false
    pub preserve_text: bool,

    /// Set the coordinates numeric precision.
    ///
    /// Smaller precision can lead to a malformed output in some cases.
    ///
    /// Default: 8
    pub coordinates_precision: u8,

    /// Set the transform values numeric precision.
    ///
    /// Smaller precision can lead to a malformed output in some cases.
    ///
    /// Default: 8
    pub transforms_precision: u8,

    /// Use single quote marks instead of double quote.
    ///
    /// # Examples
    ///
    /// Before:
    ///
    /// ```text
    /// <rect fill="red"/>
    /// ```
    ///
    /// After:
    ///
    /// ```text
    /// <rect fill='red'/>
    /// ```
    ///
    /// Default: disabled
    pub use_single_quote: bool,

    /// Set XML nodes indention.
    ///
    /// # Examples
    ///
    /// `Indent::None`
    /// Before:
    ///
    /// ```text
    /// <svg>
    ///     <rect fill="red"/>
    /// </svg>
    /// ```
    ///
    /// After:
    ///
    /// ```text
    /// <svg><rect fill="red"/></svg>
    /// ```
    ///
    /// Default: 4 spaces
    pub indent: Indent,

    /// Set XML attributes indention.
    ///
    /// # Examples
    ///
    /// `Indent::Spaces(2)`
    ///
    /// Before:
    ///
    /// ```text
    /// <svg>
    ///     <rect fill="red" stroke="black"/>
    /// </svg>
    /// ```
    ///
    /// After:
    ///
    /// ```text
    /// <svg>
    ///     <rect
    ///       fill="red"
    ///       stroke="black"/>
    /// </svg>
    /// ```
    ///
    /// Default: `None`
    pub attributes_indent: Indent,
}

impl Default for WriteOptions {
    fn default() -> Self {
        Self {
            id_prefix: Default::default(),
            preserve_text: false,
            coordinates_precision: 8,
            transforms_precision: 8,
            use_single_quote: false,
            indent: Indent::Spaces(4),
            attributes_indent: Indent::None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum WriterState {
    Empty,
    Document,
    Attributes,
}

struct DepthData {
    range: Range<usize>,
    has_children: bool,
}

struct BoundedXmlWriter<'a, E> {
    buf: Vec<u8>,
    state: WriterState,
    preserve_whitespaces: bool,
    depth_stack: Vec<DepthData>,
    use_single_quote: bool,
    indent: Indent,
    attributes_indent: Indent,
    max_bytes: Option<u64>,
    on_progress: &'a mut dyn FnMut() -> Result<(), E>,
}

impl<'a, E> BoundedXmlWriter<'a, E> {
    fn new(
        opt: &WriteOptions,
        max_bytes: Option<u64>,
        on_progress: &'a mut dyn FnMut() -> Result<(), E>,
    ) -> Self {
        Self {
            buf: Vec::new(),
            state: WriterState::Empty,
            preserve_whitespaces: false,
            depth_stack: Vec::new(),
            use_single_quote: opt.use_single_quote,
            indent: opt.indent,
            attributes_indent: opt.attributes_indent,
            max_bytes,
            on_progress,
        }
    }

    #[inline]
    fn checkpoint(&mut self) -> Result<(), WriteError<E>> {
        (self.on_progress)().map_err(WriteError::Aborted)
    }

    #[inline]
    fn remaining_bytes(&self) -> Option<u64> {
        self.max_bytes
            .map(|max| max.saturating_sub(self.buf.len() as u64))
    }

    #[inline]
    fn check_additional(&self, additional: usize) -> Result<(), WriteError<E>> {
        if let Some(max) = self.max_bytes {
            let actual = (self.buf.len() as u64).saturating_add(additional as u64);
            if actual > max {
                return Err(WriteError::OutputLimitExceeded { actual, max });
            }
        }
        Ok(())
    }

    #[inline]
    fn push_byte(&mut self, b: u8) -> Result<(), WriteError<E>> {
        self.check_additional(1)?;
        self.buf.push(b);
        Ok(())
    }

    #[inline]
    fn push_bytes(&mut self, bytes: &[u8]) -> Result<(), WriteError<E>> {
        self.check_additional(bytes.len())?;
        self.buf.extend_from_slice(bytes);
        Ok(())
    }

    #[inline]
    fn push_str(&mut self, s: &str) -> Result<(), WriteError<E>> {
        self.push_bytes(s.as_bytes())
    }

    #[inline]
    fn quote_byte(&self) -> u8 {
        if self.use_single_quote { b'\'' } else { b'"' }
    }

    fn write_open_element(&mut self) -> Result<(), WriteError<E>> {
        if let Some(depth) = self.depth_stack.last_mut() {
            depth.has_children = true;
            self.push_byte(b'>')?;
            self.state = WriterState::Document;
        }
        Ok(())
    }

    fn write_indent(&mut self, depth: usize, indent: Indent) -> Result<(), WriteError<E>> {
        if indent == Indent::None || self.preserve_whitespaces {
            return Ok(());
        }
        for _ in 0..depth {
            match indent {
                Indent::None => {}
                Indent::Spaces(n) => {
                    for _ in 0..n {
                        self.push_byte(b' ')?;
                    }
                }
                Indent::Tabs => self.push_byte(b'\t')?,
            }
        }
        Ok(())
    }

    fn write_node_indent(&mut self) -> Result<(), WriteError<E>> {
        self.write_indent(self.depth_stack.len(), self.indent)
    }

    fn write_new_line(&mut self) -> Result<(), WriteError<E>> {
        if self.indent != Indent::None && !self.preserve_whitespaces {
            self.push_byte(b'\n')?;
        }
        Ok(())
    }

    fn start_element(&mut self, name: &str) -> Result<(), WriteError<E>> {
        self.checkpoint()?;
        if self.state == WriterState::Attributes {
            self.write_open_element()?;
        }
        if self.state != WriterState::Empty {
            self.write_new_line()?;
        }
        self.write_node_indent()?;
        self.push_byte(b'<')?;
        let start = self.buf.len();
        self.push_str(name)?;
        let end = self.buf.len();
        self.depth_stack.push(DepthData {
            range: start..end,
            has_children: false,
        });
        self.state = WriterState::Attributes;
        Ok(())
    }

    fn start_svg_element(&mut self, id: EId) -> Result<(), WriteError<E>> {
        self.start_element(id.to_str())
    }

    fn write_raw_child(&mut self, raw_xml: &str) -> Result<(), WriteError<E>> {
        if raw_xml.is_empty() {
            return Ok(());
        }
        self.checkpoint()?;
        if self.state == WriterState::Attributes {
            self.write_open_element()?;
        }
        self.push_str(raw_xml)?;
        self.state = WriterState::Document;
        Ok(())
    }

    fn write_attribute_prefix(&mut self, name: &str) -> Result<(), WriteError<E>> {
        if self.attributes_indent == Indent::None {
            self.push_byte(b' ')?;
        } else {
            self.write_new_line()?;
            self.write_indent(self.depth_stack.len().saturating_sub(1), self.indent)?;
            self.write_indent(1, self.attributes_indent)?;
        }
        self.push_str(name)?;
        self.push_byte(b'=')?;
        self.push_byte(self.quote_byte())
    }

    fn push_escaped_attr(&mut self, value: &str) -> Result<(), WriteError<E>> {
        let bytes = value.as_bytes();
        let quote = self.quote_byte();
        let mut last = 0;
        for (i, &b) in bytes.iter().enumerate() {
            let escaped: Option<&[u8]> = match b {
                b'&' => Some(b"&amp;"),
                b'<' => Some(b"&lt;"),
                b'>' => Some(b"&gt;"),
                b'\t' => Some(b"&#x9;"),
                b'\n' => Some(b"&#xA;"),
                b'\r' => Some(b"&#xD;"),
                b'"' if quote == b'"' => Some(b"&quot;"),
                b'\'' if quote == b'\'' => Some(b"&apos;"),
                _ => None,
            };
            if let Some(replacement) = escaped {
                if i > last {
                    self.push_bytes(&bytes[last..i])?;
                }
                self.push_bytes(replacement)?;
                last = i + 1;
            }
        }
        if last < bytes.len() {
            self.push_bytes(&bytes[last..])?;
        }
        Ok(())
    }

    fn write_attribute_str(&mut self, name: &str, value: &str) -> Result<(), WriteError<E>> {
        self.write_attribute_prefix(name)?;
        self.push_escaped_attr(value)?;
        self.push_byte(self.quote_byte())
    }

    fn write_attribute<V: Display + ?Sized>(
        &mut self,
        name: &str,
        value: &V,
    ) -> Result<(), WriteError<E>> {
        self.write_attribute_fmt(name, format_args!("{value}"))
    }

    fn write_attribute_fmt(
        &mut self,
        name: &str,
        args: fmt::Arguments<'_>,
    ) -> Result<(), WriteError<E>> {
        self.write_attribute_prefix(name)?;
        let mut adapter = EscapedAttrFmt {
            writer: self,
            error: None,
        };
        let _ = fmt::Write::write_fmt(&mut adapter, args);
        if let Some(error) = adapter.error {
            return Err(error);
        }
        self.push_byte(self.quote_byte())
    }

    fn write_attribute_raw<F>(&mut self, name: &str, f: F) -> Result<(), WriteError<E>>
    where
        F: FnOnce(&mut Self) -> Result<(), WriteError<E>>,
    {
        self.write_attribute_prefix(name)?;
        f(self)?;
        self.push_byte(self.quote_byte())
    }

    fn write_svg_attribute<V: Display + ?Sized>(
        &mut self,
        id: AId,
        value: &V,
    ) -> Result<(), WriteError<E>> {
        self.write_attribute(id.to_str(), value)
    }

    fn write_svg_attribute_str(&mut self, id: AId, value: &str) -> Result<(), WriteError<E>> {
        self.write_attribute_str(id.to_str(), value)
    }

    fn write_id_attribute(&mut self, id: &str, opt: &WriteOptions) -> Result<(), WriteError<E>> {
        debug_assert!(!id.is_empty());
        self.write_attribute_raw("id", |xml| {
            if let Some(ref prefix) = opt.id_prefix {
                xml.push_escaped_attr(prefix)?;
            }
            xml.push_escaped_attr(id)
        })
    }

    fn write_color(&mut self, id: AId, c: Color) -> Result<(), WriteError<E>> {
        static CHARS: &[u8] = b"0123456789abcdef";

        #[inline]
        fn int2hex(n: u8) -> (u8, u8) {
            (CHARS[(n >> 4) as usize], CHARS[(n & 0xf) as usize])
        }

        let (r1, r2) = int2hex(c.red);
        let (g1, g2) = int2hex(c.green);
        let (b1, b2) = int2hex(c.blue);

        self.write_attribute_raw(id.to_str(), |xml| {
            xml.push_bytes(&[b'#', r1, r2, g1, g2, b1, b2])
        })
    }

    fn write_units(&mut self, id: AId, units: Units, def: Units) -> Result<(), WriteError<E>> {
        if units != def {
            self.write_attribute(id.to_str(), &units)?;
        }
        Ok(())
    }

    fn write_transform(
        &mut self,
        id: AId,
        ts: Transform,
        opt: &WriteOptions,
    ) -> Result<(), WriteError<E>> {
        if !ts.is_default() {
            let linear_precision = transform_precision(ts, opt.transforms_precision);
            self.write_attribute_raw(id.to_str(), |xml| {
                xml.push_bytes(b"matrix(")?;
                write_transform_num(ts.sx, xml, linear_precision)?;
                xml.push_byte(b' ')?;
                write_transform_num(ts.ky, xml, linear_precision)?;
                xml.push_byte(b' ')?;
                write_transform_num(ts.kx, xml, linear_precision)?;
                xml.push_byte(b' ')?;
                write_transform_num(ts.sy, xml, linear_precision)?;
                xml.push_byte(b' ')?;
                write_num(ts.tx, xml, opt.transforms_precision)?;
                xml.push_byte(b' ')?;
                write_num(ts.ty, xml, opt.transforms_precision)?;
                xml.push_byte(b')')
            })?;
        }
        Ok(())
    }

    fn write_visibility(&mut self, value: bool) -> Result<(), WriteError<E>> {
        if !value {
            self.write_attribute_str(AId::Visibility.to_str(), "hidden")?;
        }
        Ok(())
    }

    fn write_func_iri(
        &mut self,
        aid: AId,
        id: &str,
        opt: &WriteOptions,
    ) -> Result<(), WriteError<E>> {
        debug_assert!(!id.is_empty());
        self.write_attribute_raw(aid.to_str(), |xml| {
            xml.push_bytes(b"url(#")?;
            if let Some(ref prefix) = opt.id_prefix {
                xml.push_escaped_attr(prefix)?;
            }
            xml.push_escaped_attr(id)?;
            xml.push_byte(b')')
        })
    }

    fn write_rect_attrs(&mut self, r: NonZeroRect) -> Result<(), WriteError<E>> {
        self.write_svg_attribute(AId::X, &r.x())?;
        self.write_svg_attribute(AId::Y, &r.y())?;
        self.write_svg_attribute(AId::Width, &r.width())?;
        self.write_svg_attribute(AId::Height, &r.height())
    }

    fn write_numbers(&mut self, aid: AId, list: &[f32]) -> Result<(), WriteError<E>> {
        self.write_attribute_raw(aid.to_str(), |xml| {
            for (index, n) in list.iter().enumerate() {
                if index % 128 == 0 {
                    xml.checkpoint()?;
                }
                if index != 0 {
                    xml.push_byte(b' ')?;
                }
                write_exact_f32(*n, xml)?;
            }
            Ok(())
        })
    }

    fn write_filter_input(&mut self, id: AId, input: &filter::Input) -> Result<(), WriteError<E>> {
        let value = match input {
            filter::Input::SourceGraphic => "SourceGraphic",
            filter::Input::SourceAlpha => "SourceAlpha",
            filter::Input::Reference(s) => s.as_str(),
        };
        self.write_attribute_str(id.to_str(), value)
    }

    fn write_filter_primitive_attrs(
        &mut self,
        parent_rect: NonZeroRect,
        fe: &filter::Primitive,
    ) -> Result<(), WriteError<E>> {
        if parent_rect.x() != fe.rect().x() {
            self.write_svg_attribute(AId::X, &fe.rect().x())?;
        }
        if parent_rect.y() != fe.rect().y() {
            self.write_svg_attribute(AId::Y, &fe.rect().y())?;
        }
        if parent_rect.width() != fe.rect().width() {
            self.write_svg_attribute(AId::Width, &fe.rect().width())?;
        }
        if parent_rect.height() != fe.rect().height() {
            self.write_svg_attribute(AId::Height, &fe.rect().height())?;
        }

        self.write_attribute_str(
            AId::ColorInterpolationFilters.to_str(),
            match fe.color_interpolation {
                filter::ColorInterpolation::SRGB => "sRGB",
                filter::ColorInterpolation::LinearRGB => "linearRGB",
            },
        )
    }

    fn write_filter_transfer_function(
        &mut self,
        eid: EId,
        fe: &filter::TransferFunction,
    ) -> Result<(), WriteError<E>> {
        self.start_svg_element(eid)?;

        match fe {
            filter::TransferFunction::Identity => {
                self.write_svg_attribute_str(AId::Type, "identity")?;
            }
            filter::TransferFunction::Table(values) => {
                self.write_svg_attribute_str(AId::Type, "table")?;
                self.write_numbers(AId::TableValues, values)?;
            }
            filter::TransferFunction::Discrete(values) => {
                self.write_svg_attribute_str(AId::Type, "discrete")?;
                self.write_numbers(AId::TableValues, values)?;
            }
            filter::TransferFunction::Linear { slope, intercept } => {
                self.write_svg_attribute_str(AId::Type, "linear")?;
                self.write_svg_attribute(AId::Slope, slope)?;
                self.write_svg_attribute(AId::Intercept, intercept)?;
            }
            filter::TransferFunction::Gamma {
                amplitude,
                exponent,
                offset,
            } => {
                self.write_svg_attribute_str(AId::Type, "gamma")?;
                self.write_svg_attribute(AId::Amplitude, amplitude)?;
                self.write_svg_attribute(AId::Exponent, exponent)?;
                self.write_svg_attribute(AId::Offset, offset)?;
            }
        }

        self.end_element()
    }

    fn write_image_data(
        &mut self,
        kind: &ImageKind,
        opt: &WriteOptions,
    ) -> Result<(), WriteError<E>> {
        self.checkpoint()?;
        let svg_string;
        let (mime, data) = match kind {
            ImageKind::JPEG(data) => ("jpeg", data.as_slice()),
            ImageKind::PNG(data) => ("png", data.as_slice()),
            ImageKind::GIF(data) => ("gif", data.as_slice()),
            ImageKind::WEBP(data) => ("webp", data.as_slice()),
            ImageKind::SVG(tree) => {
                let nested_max = self.remaining_bytes().map(|rem| (rem / 4) * 3 + 3);
                svg_string = match convert(
                    tree,
                    opt,
                    &SvgRootOptions::default(),
                    "",
                    nested_max,
                    self.on_progress,
                ) {
                    Err(WriteError::OutputLimitExceeded { actual, .. }) => {
                        let max = self.max_bytes.unwrap_or(actual);
                        let actual = (self.buf.len() as u64)
                            .saturating_add(actual.div_ceil(3).saturating_mul(4))
                            .max(max.saturating_add(1));
                        return Err(WriteError::OutputLimitExceeded { max, actual });
                    }
                    result => result?,
                };
                ("svg+xml", svg_string.as_bytes())
            }
        };

        let encoded_len = data.len().div_ceil(3).saturating_mul(4);
        let prefix_len = b"data:image/".len() + mime.len() + b";base64, ".len();
        // Pre-flight check avoids allocating/encoding an image that cannot fit in the output cap.
        self.check_additional(prefix_len.saturating_add(encoded_len).saturating_add(20))?;

        self.write_attribute_raw("xlink:href", |xml| {
            xml.push_bytes(b"data:image/")?;
            xml.push_bytes(mime.as_bytes())?;
            xml.push_bytes(b";base64, ")?;

            let mut sink = BoundedIoSink {
                writer: xml,
                error: None,
            };
            {
                let mut enc = base64::write::EncoderWriter::new(
                    &mut sink,
                    &base64::engine::general_purpose::STANDARD,
                );
                for chunk in data.chunks(4096) {
                    if enc.write_all(chunk).is_err() {
                        break;
                    }
                }
                let _ = enc.finish();
            }
            if let Some(error) = sink.error {
                return Err(error);
            }
            Ok(())
        })
    }

    fn set_preserve_whitespaces(&mut self, preserve: bool) {
        self.preserve_whitespaces = preserve;
    }

    fn write_text(&mut self, text: &str) -> Result<(), WriteError<E>> {
        self.checkpoint()?;
        if self.state == WriterState::Attributes {
            self.write_open_element()?;
        }
        if self.state != WriterState::Empty {
            self.write_new_line()?;
        }
        self.write_node_indent()?;

        let bytes = text.as_bytes();
        let mut last = 0;
        for (i, &b) in bytes.iter().enumerate() {
            let replacement: Option<&[u8]> = match b {
                b'&' => Some(b"&amp;"),
                b'<' => Some(b"&lt;"),
                b'>' => Some(b"&gt;"),
                _ => None,
            };
            if let Some(escaped) = replacement {
                if i > last {
                    self.push_bytes(&bytes[last..i])?;
                }
                self.push_bytes(escaped)?;
                last = i + 1;
            }
        }
        if last < bytes.len() {
            self.push_bytes(&bytes[last..])?;
        }
        self.state = WriterState::Document;
        Ok(())
    }

    fn end_element(&mut self) -> Result<(), WriteError<E>> {
        if let Some(depth) = self.depth_stack.pop() {
            if depth.has_children {
                if !self.preserve_whitespaces {
                    self.write_new_line()?;
                    self.write_node_indent()?;
                }
                let tag_len = depth.range.end - depth.range.start;
                self.check_additional(tag_len.saturating_add(3))?;
                self.buf.extend_from_slice(b"</");
                for i in depth.range {
                    let b = self.buf[i];
                    self.buf.push(b);
                }
                self.buf.push(b'>');
            } else {
                self.push_bytes(b"/>")?;
            }
        }
        self.state = WriterState::Document;
        Ok(())
    }

    fn end_document(mut self) -> Result<String, WriteError<E>> {
        while !self.depth_stack.is_empty() {
            self.end_element()?;
        }
        self.write_new_line()?;
        self.checkpoint()?;
        Ok(String::from_utf8(self.buf).expect("SVG writer only emits valid UTF-8"))
    }
}

struct EscapedAttrFmt<'w, 'a, E> {
    writer: &'w mut BoundedXmlWriter<'a, E>,
    error: Option<WriteError<E>>,
}

impl<E> fmt::Write for EscapedAttrFmt<'_, '_, E> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if self.error.is_some() {
            return Err(fmt::Error);
        }
        if let Err(err) = self.writer.push_escaped_attr(s) {
            self.error = Some(err);
            return Err(fmt::Error);
        }
        Ok(())
    }
}

struct BoundedIoSink<'w, 'a, E> {
    writer: &'w mut BoundedXmlWriter<'a, E>,
    error: Option<WriteError<E>>,
}

impl<E> Write for BoundedIoSink<'_, '_, E> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.error.is_some() {
            return Err(std::io::Error::other("aborted"));
        }
        if let Err(err) = self.writer.checkpoint() {
            self.error = Some(err);
            return Err(std::io::Error::other("aborted"));
        }
        if let Err(err) = self.writer.push_bytes(buf) {
            self.error = Some(err);
            return Err(std::io::Error::other("output limit exceeded"));
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn convert<E>(
    tree: &Tree,
    opt: &WriteOptions,
    root: &SvgRootOptions,
    root_prefix_xml: &str,
    max_bytes: Option<u64>,
    on_progress: &mut dyn FnMut() -> Result<(), E>,
) -> Result<String, WriteError<E>> {
    let mut xml = BoundedXmlWriter::new(opt, max_bytes, on_progress);

    xml.start_svg_element(EId::Svg)?;
    if let Some(root_id) = root.id.as_deref().filter(|id| !id.is_empty()) {
        xml.write_attribute_str("id", root_id)?;
    }
    xml.write_svg_attribute(AId::Width, &tree.size.width())?;
    xml.write_svg_attribute(AId::Height, &tree.size.height())?;
    if root.write_view_box {
        xml.write_attribute_fmt(
            AId::ViewBox.to_str(),
            format_args!("0 0 {} {}", tree.size.width(), tree.size.height()),
        )?;
    }
    xml.write_attribute_str("xmlns", "http://www.w3.org/2000/svg")?;
    if has_xlink(&tree.root, opt.preserve_text, &mut xml)? {
        xml.write_attribute_str("xmlns:xlink", "http://www.w3.org/1999/xlink")?;
    }

    xml.write_raw_child(root_prefix_xml)?;

    let has_text_paths = opt.preserve_text && has_text_paths(&tree.root, &mut xml)?;
    if tree.has_defs_nodes() || has_text_paths {
        write_defs(tree, opt, &mut xml, has_text_paths)?;
    }

    write_elements(&tree.root, false, opt, &mut xml)?;

    xml.end_document()
}

fn write_filters<E>(
    tree: &Tree,
    opt: &WriteOptions,
    xml: &mut BoundedXmlWriter<'_, E>,
) -> Result<(), WriteError<E>> {
    let mut written_fe_image_nodes: Vec<String> = Vec::new();
    for filter in tree.filters() {
        xml.checkpoint()?;
        for fe in &filter.primitives {
            if let filter::Kind::Image(ref img) = fe.kind {
                if let Some(child) = img.root().children.first() {
                    if !written_fe_image_nodes.iter().any(|id| id == child.id()) {
                        write_element(child, false, opt, xml)?;
                        written_fe_image_nodes.push(child.id().to_string());
                    }
                }
            }
        }

        xml.start_svg_element(EId::Filter)?;
        xml.write_id_attribute(filter.id(), opt)?;
        xml.write_rect_attrs(filter.rect)?;
        xml.write_units(
            AId::FilterUnits,
            Units::UserSpaceOnUse,
            Units::ObjectBoundingBox,
        )?;

        for fe in &filter.primitives {
            match fe.kind {
                filter::Kind::DropShadow(ref shadow) => {
                    xml.start_svg_element(EId::FeDropShadow)?;
                    xml.write_filter_primitive_attrs(filter.rect(), fe)?;
                    xml.write_filter_input(AId::In, &shadow.input)?;
                    xml.write_attribute_fmt(
                        AId::StdDeviation.to_str(),
                        format_args!("{} {}", shadow.std_dev_x.get(), shadow.std_dev_y.get()),
                    )?;
                    xml.write_svg_attribute(AId::Dx, &shadow.dx)?;
                    xml.write_svg_attribute(AId::Dy, &shadow.dy)?;
                    xml.write_color(AId::FloodColor, shadow.color)?;
                    xml.write_svg_attribute(AId::FloodOpacity, &shadow.opacity.get())?;
                    xml.write_svg_attribute_str(AId::Result, &fe.result)?;
                    xml.end_element()?;
                }
                filter::Kind::GaussianBlur(ref blur) => {
                    xml.start_svg_element(EId::FeGaussianBlur)?;
                    xml.write_filter_primitive_attrs(filter.rect(), fe)?;
                    xml.write_filter_input(AId::In, &blur.input)?;
                    xml.write_attribute_fmt(
                        AId::StdDeviation.to_str(),
                        format_args!("{} {}", blur.std_dev_x.get(), blur.std_dev_y.get()),
                    )?;
                    xml.write_svg_attribute_str(AId::Result, &fe.result)?;
                    xml.end_element()?;
                }
                filter::Kind::Offset(ref offset) => {
                    xml.start_svg_element(EId::FeOffset)?;
                    xml.write_filter_primitive_attrs(filter.rect(), fe)?;
                    xml.write_filter_input(AId::In, &offset.input)?;
                    xml.write_svg_attribute(AId::Dx, &offset.dx)?;
                    xml.write_svg_attribute(AId::Dy, &offset.dy)?;
                    xml.write_svg_attribute_str(AId::Result, &fe.result)?;
                    xml.end_element()?;
                }
                filter::Kind::Blend(ref blend) => {
                    xml.start_svg_element(EId::FeBlend)?;
                    xml.write_filter_primitive_attrs(filter.rect(), fe)?;
                    xml.write_filter_input(AId::In, &blend.input1)?;
                    xml.write_filter_input(AId::In2, &blend.input2)?;
                    xml.write_svg_attribute(AId::Mode, &blend.mode)?;
                    xml.write_svg_attribute_str(AId::Result, &fe.result)?;
                    xml.end_element()?;
                }
                filter::Kind::Flood(ref flood) => {
                    xml.start_svg_element(EId::FeFlood)?;
                    xml.write_filter_primitive_attrs(filter.rect(), fe)?;
                    xml.write_color(AId::FloodColor, flood.color)?;
                    xml.write_svg_attribute(AId::FloodOpacity, &flood.opacity.get())?;
                    xml.write_svg_attribute_str(AId::Result, &fe.result)?;
                    xml.end_element()?;
                }
                filter::Kind::Composite(ref composite) => {
                    xml.start_svg_element(EId::FeComposite)?;
                    xml.write_filter_primitive_attrs(filter.rect(), fe)?;
                    xml.write_filter_input(AId::In, &composite.input1)?;
                    xml.write_filter_input(AId::In2, &composite.input2)?;
                    xml.write_svg_attribute_str(
                        AId::Operator,
                        match composite.operator {
                            filter::CompositeOperator::Over => "over",
                            filter::CompositeOperator::In => "in",
                            filter::CompositeOperator::Out => "out",
                            filter::CompositeOperator::Atop => "atop",
                            filter::CompositeOperator::Xor => "xor",
                            filter::CompositeOperator::Lighter => "lighter",
                            filter::CompositeOperator::Arithmetic { .. } => "arithmetic",
                        },
                    )?;

                    if let filter::CompositeOperator::Arithmetic { k1, k2, k3, k4 } =
                        composite.operator
                    {
                        xml.write_svg_attribute(AId::K1, &k1)?;
                        xml.write_svg_attribute(AId::K2, &k2)?;
                        xml.write_svg_attribute(AId::K3, &k3)?;
                        xml.write_svg_attribute(AId::K4, &k4)?;
                    }

                    xml.write_svg_attribute_str(AId::Result, &fe.result)?;
                    xml.end_element()?;
                }
                filter::Kind::Merge(ref merge) => {
                    xml.start_svg_element(EId::FeMerge)?;
                    xml.write_filter_primitive_attrs(filter.rect(), fe)?;
                    xml.write_svg_attribute_str(AId::Result, &fe.result)?;
                    for input in &merge.inputs {
                        xml.start_svg_element(EId::FeMergeNode)?;
                        xml.write_filter_input(AId::In, input)?;
                        xml.end_element()?;
                    }

                    xml.end_element()?;
                }
                filter::Kind::Tile(ref tile) => {
                    xml.start_svg_element(EId::FeTile)?;
                    xml.write_filter_primitive_attrs(filter.rect(), fe)?;
                    xml.write_filter_input(AId::In, &tile.input)?;
                    xml.write_svg_attribute_str(AId::Result, &fe.result)?;
                    xml.end_element()?;
                }
                filter::Kind::Image(ref img) => {
                    xml.start_svg_element(EId::FeImage)?;
                    xml.write_filter_primitive_attrs(filter.rect(), fe)?;
                    if let Some(child) = img.root.children.first() {
                        xml.write_attribute_raw("xlink:href", |xml| {
                            xml.push_byte(b'#')?;
                            if let Some(ref prefix) = opt.id_prefix {
                                xml.push_escaped_attr(prefix)?;
                            }
                            xml.push_escaped_attr(child.id())
                        })?;
                    }

                    xml.write_svg_attribute_str(AId::Result, &fe.result)?;
                    xml.end_element()?;
                }
                filter::Kind::ComponentTransfer(ref transfer) => {
                    xml.start_svg_element(EId::FeComponentTransfer)?;
                    xml.write_filter_primitive_attrs(filter.rect(), fe)?;
                    xml.write_filter_input(AId::In, &transfer.input)?;
                    xml.write_svg_attribute_str(AId::Result, &fe.result)?;

                    xml.write_filter_transfer_function(EId::FeFuncR, &transfer.func_r)?;
                    xml.write_filter_transfer_function(EId::FeFuncG, &transfer.func_g)?;
                    xml.write_filter_transfer_function(EId::FeFuncB, &transfer.func_b)?;
                    xml.write_filter_transfer_function(EId::FeFuncA, &transfer.func_a)?;

                    xml.end_element()?;
                }
                filter::Kind::ColorMatrix(ref matrix) => {
                    xml.start_svg_element(EId::FeColorMatrix)?;
                    xml.write_filter_primitive_attrs(filter.rect(), fe)?;
                    xml.write_filter_input(AId::In, &matrix.input)?;
                    xml.write_svg_attribute_str(AId::Result, &fe.result)?;

                    match matrix.kind {
                        filter::ColorMatrixKind::Matrix(ref values) => {
                            xml.write_svg_attribute_str(AId::Type, "matrix")?;
                            xml.write_numbers(AId::Values, values)?;
                        }
                        filter::ColorMatrixKind::Saturate(value) => {
                            xml.write_svg_attribute_str(AId::Type, "saturate")?;
                            xml.write_svg_attribute(AId::Values, &value.get())?;
                        }
                        filter::ColorMatrixKind::HueRotate(angle) => {
                            xml.write_svg_attribute_str(AId::Type, "hueRotate")?;
                            xml.write_svg_attribute(AId::Values, &angle)?;
                        }
                        filter::ColorMatrixKind::LuminanceToAlpha => {
                            xml.write_svg_attribute_str(AId::Type, "luminanceToAlpha")?;
                        }
                    }

                    xml.end_element()?;
                }
                filter::Kind::ConvolveMatrix(ref matrix) => {
                    xml.start_svg_element(EId::FeConvolveMatrix)?;
                    xml.write_filter_primitive_attrs(filter.rect(), fe)?;
                    xml.write_filter_input(AId::In, &matrix.input)?;
                    xml.write_svg_attribute_str(AId::Result, &fe.result)?;

                    xml.write_attribute_fmt(
                        AId::Order.to_str(),
                        format_args!("{} {}", matrix.matrix.columns, matrix.matrix.rows),
                    )?;
                    xml.write_numbers(AId::KernelMatrix, &matrix.matrix.data)?;
                    xml.write_svg_attribute(AId::Divisor, &matrix.divisor.get())?;
                    xml.write_svg_attribute(AId::Bias, &matrix.bias)?;
                    xml.write_svg_attribute(AId::TargetX, &matrix.matrix.target_x)?;
                    xml.write_svg_attribute(AId::TargetY, &matrix.matrix.target_y)?;
                    xml.write_svg_attribute_str(
                        AId::EdgeMode,
                        match matrix.edge_mode {
                            filter::EdgeMode::None => "none",
                            filter::EdgeMode::Duplicate => "duplicate",
                            filter::EdgeMode::Wrap => "wrap",
                        },
                    )?;
                    xml.write_svg_attribute_str(
                        AId::PreserveAlpha,
                        if matrix.preserve_alpha {
                            "true"
                        } else {
                            "false"
                        },
                    )?;

                    xml.end_element()?;
                }
                filter::Kind::Morphology(ref morphology) => {
                    xml.start_svg_element(EId::FeMorphology)?;
                    xml.write_filter_primitive_attrs(filter.rect(), fe)?;
                    xml.write_filter_input(AId::In, &morphology.input)?;
                    xml.write_svg_attribute_str(AId::Result, &fe.result)?;

                    xml.write_svg_attribute_str(
                        AId::Operator,
                        match morphology.operator {
                            filter::MorphologyOperator::Erode => "erode",
                            filter::MorphologyOperator::Dilate => "dilate",
                        },
                    )?;
                    xml.write_attribute_fmt(
                        AId::Radius.to_str(),
                        format_args!(
                            "{} {}",
                            morphology.radius_x.get(),
                            morphology.radius_y.get()
                        ),
                    )?;

                    xml.end_element()?;
                }
                filter::Kind::DisplacementMap(ref map) => {
                    xml.start_svg_element(EId::FeDisplacementMap)?;
                    xml.write_filter_primitive_attrs(filter.rect(), fe)?;
                    xml.write_filter_input(AId::In, &map.input1)?;
                    xml.write_filter_input(AId::In2, &map.input2)?;
                    xml.write_svg_attribute_str(AId::Result, &fe.result)?;

                    xml.write_svg_attribute(AId::Scale, &map.scale)?;

                    for (channel, aid) in [
                        (map.x_channel_selector, AId::XChannelSelector),
                        (map.y_channel_selector, AId::YChannelSelector),
                    ] {
                        xml.write_svg_attribute_str(
                            aid,
                            match channel {
                                filter::ColorChannel::R => "R",
                                filter::ColorChannel::G => "G",
                                filter::ColorChannel::B => "B",
                                filter::ColorChannel::A => "A",
                            },
                        )?;
                    }

                    xml.end_element()?;
                }
                filter::Kind::Turbulence(ref turbulence) => {
                    xml.start_svg_element(EId::FeTurbulence)?;
                    xml.write_filter_primitive_attrs(filter.rect(), fe)?;
                    xml.write_svg_attribute_str(AId::Result, &fe.result)?;

                    xml.write_attribute_fmt(
                        AId::BaseFrequency.to_str(),
                        format_args!(
                            "{} {}",
                            turbulence.base_frequency_x.get(),
                            turbulence.base_frequency_y.get()
                        ),
                    )?;
                    xml.write_svg_attribute(AId::NumOctaves, &turbulence.num_octaves)?;
                    xml.write_svg_attribute(AId::Seed, &turbulence.seed)?;
                    xml.write_svg_attribute_str(
                        AId::StitchTiles,
                        if turbulence.stitch_tiles {
                            "stitch"
                        } else {
                            "noStitch"
                        },
                    )?;
                    xml.write_svg_attribute_str(
                        AId::Type,
                        match turbulence.kind {
                            filter::TurbulenceKind::FractalNoise => "fractalNoise",
                            filter::TurbulenceKind::Turbulence => "turbulence",
                        },
                    )?;

                    xml.end_element()?;
                }
                filter::Kind::DiffuseLighting(ref light) => {
                    xml.start_svg_element(EId::FeDiffuseLighting)?;
                    xml.write_filter_primitive_attrs(filter.rect(), fe)?;
                    xml.write_filter_input(AId::In, &light.input)?;
                    xml.write_svg_attribute_str(AId::Result, &fe.result)?;

                    xml.write_svg_attribute(AId::SurfaceScale, &light.surface_scale)?;
                    xml.write_svg_attribute(AId::DiffuseConstant, &light.diffuse_constant)?;
                    xml.write_color(AId::LightingColor, light.lighting_color)?;
                    write_light_source(&light.light_source, xml)?;

                    xml.end_element()?;
                }
                filter::Kind::SpecularLighting(ref light) => {
                    xml.start_svg_element(EId::FeSpecularLighting)?;
                    xml.write_filter_primitive_attrs(filter.rect(), fe)?;
                    xml.write_filter_input(AId::In, &light.input)?;
                    xml.write_svg_attribute_str(AId::Result, &fe.result)?;

                    xml.write_svg_attribute(AId::SurfaceScale, &light.surface_scale)?;
                    xml.write_svg_attribute(AId::SpecularConstant, &light.specular_constant)?;
                    xml.write_svg_attribute(AId::SpecularExponent, &light.specular_exponent)?;
                    xml.write_color(AId::LightingColor, light.lighting_color)?;
                    write_light_source(&light.light_source, xml)?;

                    xml.end_element()?;
                }
            };
        }

        xml.end_element()?;
    }
    Ok(())
}

fn write_defs<E>(
    tree: &Tree,
    opt: &WriteOptions,
    xml: &mut BoundedXmlWriter<'_, E>,
    write_text_paths: bool,
) -> Result<(), WriteError<E>> {
    xml.start_svg_element(EId::Defs)?;
    for lg in tree.linear_gradients() {
        xml.start_svg_element(EId::LinearGradient)?;
        xml.write_id_attribute(lg.id(), opt)?;
        xml.write_svg_attribute(AId::X1, &lg.x1)?;
        xml.write_svg_attribute(AId::Y1, &lg.y1)?;
        xml.write_svg_attribute(AId::X2, &lg.x2)?;
        xml.write_svg_attribute(AId::Y2, &lg.y2)?;
        write_base_grad(&lg.base, opt, xml)?;
        xml.end_element()?;
    }

    for rg in tree.radial_gradients() {
        xml.start_svg_element(EId::RadialGradient)?;
        xml.write_id_attribute(rg.id(), opt)?;
        xml.write_svg_attribute(AId::Cx, &rg.cx)?;
        xml.write_svg_attribute(AId::Cy, &rg.cy)?;
        xml.write_svg_attribute(AId::R, &rg.r.get())?;
        xml.write_svg_attribute(AId::Fx, &rg.fx)?;
        xml.write_svg_attribute(AId::Fy, &rg.fy)?;
        if rg.fr.get() != 0.0 {
            xml.write_svg_attribute(AId::Fr, &rg.fr.get())?;
        }
        write_base_grad(&rg.base, opt, xml)?;
        xml.end_element()?;
    }

    for pattern in tree.patterns() {
        xml.start_svg_element(EId::Pattern)?;
        xml.write_id_attribute(pattern.id(), opt)?;
        xml.write_rect_attrs(pattern.rect)?;
        xml.write_units(AId::PatternUnits, pattern.units, Units::ObjectBoundingBox)?;
        xml.write_units(
            AId::PatternContentUnits,
            pattern.content_units,
            Units::UserSpaceOnUse,
        )?;
        xml.write_transform(AId::PatternTransform, pattern.transform, opt)?;

        write_elements(&pattern.root, false, opt, xml)?;

        xml.end_element()?;
    }

    if write_text_paths {
        let mut written_ids = HashSet::new();
        write_text_path_paths(&tree.root, opt, xml, &mut written_ids)?;
    }

    write_filters(tree, opt, xml)?;

    for clip in tree.clip_paths() {
        xml.start_svg_element(EId::ClipPath)?;
        xml.write_id_attribute(clip.id(), opt)?;
        xml.write_transform(AId::Transform, clip.transform, opt)?;

        if let Some(ref clip) = clip.clip_path {
            xml.write_func_iri(AId::ClipPath, clip.id(), opt)?;
        }

        write_elements(&clip.root, true, opt, xml)?;

        xml.end_element()?;
    }

    for mask in tree.masks() {
        xml.start_svg_element(EId::Mask)?;
        xml.write_id_attribute(mask.id(), opt)?;
        if mask.kind == MaskType::Alpha {
            xml.write_svg_attribute_str(AId::MaskType, "alpha")?;
        }
        xml.write_units(
            AId::MaskUnits,
            Units::UserSpaceOnUse,
            Units::ObjectBoundingBox,
        )?;
        xml.write_rect_attrs(mask.rect)?;

        if let Some(ref mask) = mask.mask {
            xml.write_func_iri(AId::Mask, mask.id(), opt)?;
        }

        write_elements(&mask.root, false, opt, xml)?;

        xml.end_element()?;
    }
    xml.end_element() // end EId::Defs
}

fn has_text_paths<E>(
    root: &Group,
    xml: &mut BoundedXmlWriter<'_, E>,
) -> Result<bool, WriteError<E>> {
    let mut visited = HashSet::<*const Group>::new();
    let mut stack = vec![root];
    while let Some(parent) = stack.pop() {
        if !visited.insert(parent as *const Group) {
            continue;
        }
        xml.checkpoint()?;
        for node in &parent.children {
            match node {
                Node::Group(group) => stack.push(group),
                Node::Text(text) => {
                    if text
                        .chunks
                        .iter()
                        .any(|chunk| matches!(chunk.text_flow, TextFlow::Path(_)))
                    {
                        return Ok(true);
                    }
                }
                // Embedded SVG images are serialized as separate documents with their own defs.
                Node::Image(_) => continue,
                Node::Path(_) => {}
            }
            node.subroots_borrowed(|subroot| stack.push(subroot));
        }
    }
    Ok(false)
}

/// Write the `path` elements for text paths.
fn write_text_path_paths<E>(
    root: &Group,
    opt: &WriteOptions,
    xml: &mut BoundedXmlWriter<'_, E>,
    written_ids: &mut HashSet<String>,
) -> Result<(), WriteError<E>> {
    enum WorkItem<'a> {
        Group(&'a Group),
        Node(&'a Node),
    }

    let mut visited = HashSet::<*const Group>::new();
    let mut stack = vec![WorkItem::Group(root)];
    let mut subroots = Vec::new();
    while let Some(item) = stack.pop() {
        match item {
            WorkItem::Group(group) => {
                if !visited.insert(group as *const Group) {
                    continue;
                }
                xml.checkpoint()?;
                for child in group.children.iter().rev() {
                    stack.push(WorkItem::Node(child));
                }
            }
            WorkItem::Node(node) => {
                xml.checkpoint()?;
                if !matches!(node, Node::Image(_)) {
                    subroots.clear();
                    node.subroots_borrowed(|subroot| subroots.push(subroot));
                    for subroot in subroots.iter().rev() {
                        stack.push(WorkItem::Group(subroot));
                    }
                }
                match node {
                    Node::Group(group) => stack.push(WorkItem::Group(group)),
                    Node::Text(text) => {
                        for chunk in &text.chunks {
                            if let TextFlow::Path(text_path) = &chunk.text_flow {
                                if !written_ids.contains(text_path.id()) {
                                    written_ids.insert(text_path.id().to_owned());
                                    let path = Path::new(
                                        text_path.id().into(),
                                        true,
                                        None,
                                        None,
                                        PaintOrder::default(),
                                        ShapeRendering::default(),
                                        text_path.path.clone(),
                                        Transform::default(),
                                    );
                                    write_path(&path, false, Transform::default(), None, opt, xml)?;
                                }
                            }
                        }
                    }
                    Node::Image(_) | Node::Path(_) => {}
                }
            }
        }
    }
    Ok(())
}

fn write_elements<E>(
    parent: &Group,
    is_clip_path: bool,
    opt: &WriteOptions,
    xml: &mut BoundedXmlWriter<'_, E>,
) -> Result<(), WriteError<E>> {
    for n in &parent.children {
        write_element(n, is_clip_path, opt, xml)?;
    }
    Ok(())
}

fn write_element<E>(
    node: &Node,
    is_clip_path: bool,
    opt: &WriteOptions,
    xml: &mut BoundedXmlWriter<'_, E>,
) -> Result<(), WriteError<E>> {
    match node {
        Node::Path(p) => write_path(p, is_clip_path, Transform::default(), None, opt, xml),
        Node::Image(img) => {
            xml.start_svg_element(EId::Image)?;
            if !img.id.is_empty() {
                xml.write_id_attribute(&img.id, opt)?;
            }

            xml.write_svg_attribute(AId::Width, &img.size().width())?;
            xml.write_svg_attribute(AId::Height, &img.size().height())?;

            xml.write_visibility(img.visible)?;

            match img.rendering_mode {
                ImageRendering::OptimizeQuality => {}
                ImageRendering::OptimizeSpeed => {
                    xml.write_svg_attribute_str(AId::ImageRendering, "optimizeSpeed")?;
                }
                ImageRendering::Smooth => {
                    xml.write_attribute_str(AId::Style.to_str(), "image-rendering:smooth")?;
                }
                ImageRendering::HighQuality => {
                    xml.write_attribute_str(AId::Style.to_str(), "image-rendering:high-quality")?;
                }
                ImageRendering::CrispEdges => {
                    xml.write_attribute_str(AId::Style.to_str(), "image-rendering:crisp-edges")?;
                }
                ImageRendering::Pixelated => {
                    xml.write_attribute_str(AId::Style.to_str(), "image-rendering:pixelated")?;
                }
            }

            xml.write_image_data(&img.kind, opt)?;

            xml.end_element()
        }
        Node::Group(g) => write_group_element(g, is_clip_path, opt, xml),
        Node::Text(text) => {
            if opt.preserve_text {
                write_text_element(text, is_clip_path, Transform::default(), None, opt, xml)
            } else {
                write_group_element(text.flattened(), is_clip_path, opt, xml)
            }
        }
    }
}

fn write_text_element<E>(
    text: &Text,
    is_clip_path: bool,
    transform: Transform,
    clip_path: Option<&str>,
    opt: &WriteOptions,
    xml: &mut BoundedXmlWriter<'_, E>,
) -> Result<(), WriteError<E>> {
    xml.start_svg_element(EId::Text)?;

    if !text.id.is_empty() {
        xml.write_id_attribute(&text.id, opt)?;
    }

    if let Some(id) = clip_path {
        xml.write_func_iri(AId::ClipPath, id, opt)?;
    }

    xml.write_transform(AId::Transform, transform, opt)?;

    xml.write_attribute_str("xml:space", "preserve")?;
    if text.right_to_left {
        xml.write_svg_attribute_str(AId::Direction, "rtl")?;
    }

    match text.writing_mode {
        WritingMode::LeftToRight => {}
        WritingMode::TopToBottom => {
            xml.write_svg_attribute_str(AId::WritingMode, "tb")?;
        }
    }

    match text.rendering_mode {
        TextRendering::OptimizeSpeed => {
            xml.write_svg_attribute_str(AId::TextRendering, "optimizeSpeed")?;
        }
        TextRendering::GeometricPrecision => {
            xml.write_svg_attribute_str(AId::TextRendering, "geometricPrecision")?;
        }
        TextRendering::OptimizeLegibility => {}
    }

    if text.rotate.iter().any(|r| *r != 0.0) {
        xml.write_numbers(AId::Rotate, &text.rotate)?;
    }

    if text.dx.iter().any(|dx| *dx != 0.0) {
        xml.write_numbers(AId::Dx, &text.dx)?;
    }

    if text.dy.iter().any(|dy| *dy != 0.0) {
        xml.write_numbers(AId::Dy, &text.dy)?;
    }

    if let Some(adjustment) = text.length_adjustments.last().filter(|a| a.at_text_root) {
        write_text_length(adjustment, xml)?;
    }

    xml.set_preserve_whitespaces(true);
    write_text_chunks(text, is_clip_path, opt, xml)?;
    xml.end_element()?;
    xml.set_preserve_whitespaces(false);
    Ok(())
}

fn write_text_length<E>(
    adjustment: &TextLengthAdjustment,
    xml: &mut BoundedXmlWriter<'_, E>,
) -> Result<(), WriteError<E>> {
    xml.write_svg_attribute(AId::TextLength, &adjustment.length)?;
    let mode = match adjustment.mode {
        LengthAdjust::Spacing => "spacing",
        LengthAdjust::SpacingAndGlyphs => "spacingAndGlyphs",
    };
    xml.write_svg_attribute_str(AId::LengthAdjust, mode)
}

fn write_text_chunks<E>(
    text: &Text,
    is_clip_path: bool,
    opt: &WriteOptions,
    xml: &mut BoundedXmlWriter<'_, E>,
) -> Result<(), WriteError<E>> {
    let mut adjustments: Vec<_> = text
        .length_adjustments
        .iter()
        .rev()
        .filter(|adjustment| !adjustment.at_text_root)
        .collect();
    adjustments.sort_by_key(|a| (a.bytes.start, std::cmp::Reverse(a.bytes.end)));
    let mut adjustments = adjustments.into_iter().peekable();
    let mut adjustment_ends = Vec::new();
    let mut chunk_start = 0;
    let mut open_path = None;

    for chunk in &text.chunks {
        let path = match &chunk.text_flow {
            TextFlow::Linear => None,
            TextFlow::Path(path) => Some(path),
        };
        for (index, span) in chunk.spans.iter().enumerate() {
            let start = chunk_start + span.start;
            while adjustment_ends.last().is_some_and(|&end| end <= start) {
                adjustment_ends.pop();
                xml.end_element()?;
            }

            if index == 0
                && !matches!((open_path, path), (Some(a), Some(b)) if std::sync::Arc::ptr_eq(a, b))
            {
                if open_path.is_some() {
                    xml.end_element()?;
                }
                if let Some(path) = path {
                    xml.start_svg_element(EId::TextPath)?;
                    xml.write_attribute_raw("xlink:href", |xml| {
                        xml.push_byte(b'#')?;
                        if let Some(ref prefix) = opt.id_prefix {
                            xml.push_escaped_attr(prefix)?;
                        }
                        xml.push_escaped_attr(path.id())
                    })?;
                    if path.start_offset != 0.0 {
                        xml.write_svg_attribute(AId::StartOffset, &path.start_offset)?;
                    }
                }
                open_path = path;
            }

            // Open declarations around their flattened spans, including any positioning chunks.
            while let Some(adjustment) = adjustments.next_if(|a| a.bytes.start == start) {
                xml.start_svg_element(EId::Tspan)?;
                write_text_length(adjustment, xml)?;
                adjustment_ends.push(adjustment.bytes.end);
            }

            let decorations = [
                ("underline", &span.decoration.underline),
                ("line-through", &span.decoration.line_through),
                ("overline", &span.decoration.overline),
            ];
            // Decoration paint precedes the span paint, which may use different colors.
            for (name, decoration) in decorations {
                if let Some(decoration) = decoration {
                    xml.start_svg_element(EId::Tspan)?;
                    xml.write_svg_attribute_str(AId::TextDecoration, name)?;
                    write_fill(&decoration.fill, false, opt, xml)?;
                    write_stroke(&decoration.stroke, opt, xml)?;
                }
            }
            write_span(
                is_clip_path,
                opt,
                xml,
                chunk,
                span,
                index == 0,
                text.right_to_left,
            )?;
            for _ in decorations.iter().filter(|(_, d)| d.is_some()) {
                xml.end_element()?;
            }
        }
        chunk_start += chunk.text.len();
    }
    for _ in adjustment_ends {
        xml.end_element()?;
    }
    if open_path.is_some() {
        xml.end_element()?;
    }
    Ok(())
}

fn write_clip_path_group<E>(
    g: &Group,
    parent_transform: Transform,
    parent_clip: Option<&str>,
    opt: &WriteOptions,
    xml: &mut BoundedXmlWriter<'_, E>,
) -> Result<(), WriteError<E>> {
    let transform = parent_transform.pre_concat(g.transform);
    let clip_id = g.clip_path.as_ref().map(|cp| cp.id()).or(parent_clip);

    for child in &g.children {
        match child {
            Node::Group(child_group) => {
                write_clip_path_group(child_group, transform, clip_id, opt, xml)?;
            }
            Node::Path(child_path) => {
                write_path(child_path, true, transform, clip_id, opt, xml)?;
            }
            Node::Text(text) => {
                if opt.preserve_text {
                    write_text_element(text, true, transform, clip_id, opt, xml)?;
                } else {
                    write_clip_path_group(text.flattened(), transform, clip_id, opt, xml)?;
                }
            }
            Node::Image(_) => {}
        }
    }
    Ok(())
}

fn write_group_element<E>(
    g: &Group,
    is_clip_path: bool,
    opt: &WriteOptions,
    xml: &mut BoundedXmlWriter<'_, E>,
) -> Result<(), WriteError<E>> {
    if is_clip_path {
        // The `clipPath` element in SVG doesn't allow groups, only shapes and text.
        // The problem is that in `usvg` we can set a `clip-path` only on groups.
        // So in cases when a `clipPath` child has a `clip-path` as well,
        // it would be inside a group. And we have to skip this group during writing.
        //
        // Same with text. Text elements will be converted into groups,
        // but only the group's children should be written.
        return write_clip_path_group(g, Transform::default(), None, opt, xml);
    }

    xml.start_svg_element(EId::G)?;
    if !g.id.is_empty() {
        xml.write_id_attribute(&g.id, opt)?;
    };

    if let Some(ref clip) = g.clip_path {
        xml.write_func_iri(AId::ClipPath, clip.id(), opt)?;
    }

    if let Some(ref mask) = g.mask {
        xml.write_func_iri(AId::Mask, mask.id(), opt)?;
    }

    if !g.filters.is_empty() {
        xml.write_attribute_raw(AId::Filter.to_str(), |xml| {
            for (index, filter) in g.filters.iter().enumerate() {
                if index != 0 {
                    xml.push_byte(b' ')?;
                }
                xml.push_bytes(b"url(#")?;
                if let Some(ref prefix) = opt.id_prefix {
                    xml.push_escaped_attr(prefix)?;
                }
                xml.push_escaped_attr(filter.id())?;
                xml.push_byte(b')')?;
            }
            Ok(())
        })?;
    }

    if g.opacity != Opacity::ONE {
        xml.write_svg_attribute(AId::Opacity, &g.opacity.get())?;
    }

    xml.write_transform(AId::Transform, g.transform, opt)?;

    if g.blend_mode != BlendMode::Normal || g.isolate {
        // For reasons unknown, `mix-blend-mode` and `isolation` must be written
        // as `style` attribute.
        let isolation = if g.isolate { "isolate" } else { "auto" };
        xml.write_attribute_fmt(
            AId::Style.to_str(),
            format_args!("mix-blend-mode:{};isolation:{}", g.blend_mode, isolation),
        )?;
    }

    write_elements(g, false, opt, xml)?;

    xml.end_element()
}

fn has_xlink<E>(
    root: &Group,
    preserve_text: bool,
    xml: &mut BoundedXmlWriter<'_, E>,
) -> Result<bool, WriteError<E>> {
    let mut visited = HashSet::<*const Group>::new();
    let mut stack = vec![root];
    while let Some(parent) = stack.pop() {
        if !visited.insert(parent as *const Group) {
            continue;
        }
        xml.checkpoint()?;
        for node in &parent.children {
            match node {
                Node::Group(g) => {
                    for filter in &g.filters {
                        if filter
                            .primitives
                            .iter()
                            .any(|p| matches!(p.kind, filter::Kind::Image(_)))
                        {
                            return Ok(true);
                        }
                    }

                    stack.push(g);
                }
                Node::Image(_) => {
                    return Ok(true);
                }
                Node::Text(text) => {
                    if preserve_text
                        && text
                            .chunks
                            .iter()
                            .any(|t| matches!(t.text_flow, TextFlow::Path(_)))
                    {
                        return Ok(true);
                    }
                }
                Node::Path(_) => {}
            }

            node.subroots_borrowed(|subroot| stack.push(subroot));
        }
    }

    Ok(false)
}

fn write_base_grad<E>(
    g: &BaseGradient,
    opt: &WriteOptions,
    xml: &mut BoundedXmlWriter<'_, E>,
) -> Result<(), WriteError<E>> {
    xml.write_units(AId::GradientUnits, g.units, Units::ObjectBoundingBox)?;
    xml.write_transform(AId::GradientTransform, g.transform, opt)?;

    match g.spread_method {
        SpreadMethod::Pad => {}
        SpreadMethod::Reflect => xml.write_svg_attribute_str(AId::SpreadMethod, "reflect")?,
        SpreadMethod::Repeat => xml.write_svg_attribute_str(AId::SpreadMethod, "repeat")?,
    }

    for s in &g.stops {
        xml.start_svg_element(EId::Stop)?;
        xml.write_svg_attribute(AId::Offset, &s.offset.get())?;
        xml.write_color(AId::StopColor, s.color)?;
        if s.opacity != Opacity::ONE {
            xml.write_svg_attribute(AId::StopOpacity, &s.opacity.get())?;
        }

        xml.end_element()?;
    }
    Ok(())
}

fn write_path<E>(
    path: &Path,
    is_clip_path: bool,
    path_transform: Transform,
    clip_path: Option<&str>,
    opt: &WriteOptions,
    xml: &mut BoundedXmlWriter<'_, E>,
) -> Result<(), WriteError<E>> {
    xml.start_svg_element(EId::Path)?;
    if !path.id.is_empty() {
        xml.write_id_attribute(&path.id, opt)?;
    }

    write_fill(&path.fill, is_clip_path, opt, xml)?;
    write_stroke(&path.stroke, opt, xml)?;

    xml.write_visibility(path.visible)?;

    if path.paint_order == PaintOrder::StrokeAndFill {
        xml.write_svg_attribute_str(AId::PaintOrder, "stroke")?;
    }

    match path.rendering_mode {
        ShapeRendering::OptimizeSpeed => {
            xml.write_svg_attribute_str(AId::ShapeRendering, "optimizeSpeed")?;
        }
        ShapeRendering::CrispEdges => {
            xml.write_svg_attribute_str(AId::ShapeRendering, "crispEdges")?;
        }
        ShapeRendering::GeometricPrecision => {}
    }

    if let Some(id) = clip_path {
        xml.write_func_iri(AId::ClipPath, id, opt)?;
    }

    xml.write_transform(AId::Transform, path_transform, opt)?;

    xml.write_attribute_raw("d", |xml| {
        use tiny_skia_path::PathSegment;

        let mut wrote_segment = false;
        for (index, seg) in path.data.segments().enumerate() {
            if index % 128 == 0 {
                xml.checkpoint()?;
            }
            if wrote_segment {
                xml.push_byte(b' ')?;
            }
            wrote_segment = true;
            match seg {
                PathSegment::MoveTo(p) => {
                    xml.push_bytes(b"M ")?;
                    write_num(p.x, xml, opt.coordinates_precision)?;
                    xml.push_byte(b' ')?;
                    write_num(p.y, xml, opt.coordinates_precision)?;
                }
                PathSegment::LineTo(p) => {
                    xml.push_bytes(b"L ")?;
                    write_num(p.x, xml, opt.coordinates_precision)?;
                    xml.push_byte(b' ')?;
                    write_num(p.y, xml, opt.coordinates_precision)?;
                }
                PathSegment::QuadTo(p1, p) => {
                    xml.push_bytes(b"Q ")?;
                    write_num(p1.x, xml, opt.coordinates_precision)?;
                    xml.push_byte(b' ')?;
                    write_num(p1.y, xml, opt.coordinates_precision)?;
                    xml.push_byte(b' ')?;
                    write_num(p.x, xml, opt.coordinates_precision)?;
                    xml.push_byte(b' ')?;
                    write_num(p.y, xml, opt.coordinates_precision)?;
                }
                PathSegment::CubicTo(p1, p2, p) => {
                    xml.push_bytes(b"C ")?;
                    write_num(p1.x, xml, opt.coordinates_precision)?;
                    xml.push_byte(b' ')?;
                    write_num(p1.y, xml, opt.coordinates_precision)?;
                    xml.push_byte(b' ')?;
                    write_num(p2.x, xml, opt.coordinates_precision)?;
                    xml.push_byte(b' ')?;
                    write_num(p2.y, xml, opt.coordinates_precision)?;
                    xml.push_byte(b' ')?;
                    write_num(p.x, xml, opt.coordinates_precision)?;
                    xml.push_byte(b' ')?;
                    write_num(p.y, xml, opt.coordinates_precision)?;
                }
                PathSegment::Close => {
                    xml.push_byte(b'Z')?;
                }
            }
        }
        Ok(())
    })?;

    xml.end_element()
}

fn write_fill<E>(
    fill: &Option<Fill>,
    is_clip_path: bool,
    opt: &WriteOptions,
    xml: &mut BoundedXmlWriter<'_, E>,
) -> Result<(), WriteError<E>> {
    if let Some(fill) = fill {
        write_paint(AId::Fill, &fill.paint, opt, xml)?;

        if fill.opacity != Opacity::ONE {
            xml.write_svg_attribute(AId::FillOpacity, &fill.opacity.get())?;
        }

        if !fill.rule.is_default() {
            let name = if is_clip_path {
                AId::ClipRule
            } else {
                AId::FillRule
            };

            xml.write_svg_attribute_str(name, "evenodd")?;
        }
    } else {
        xml.write_svg_attribute_str(AId::Fill, "none")?;
    }
    Ok(())
}

fn write_stroke<E>(
    stroke: &Option<Stroke>,
    opt: &WriteOptions,
    xml: &mut BoundedXmlWriter<'_, E>,
) -> Result<(), WriteError<E>> {
    if let Some(stroke) = stroke {
        write_paint(AId::Stroke, &stroke.paint, opt, xml)?;

        if stroke.opacity != Opacity::ONE {
            xml.write_svg_attribute(AId::StrokeOpacity, &stroke.opacity.get())?;
        }

        if !stroke.dashoffset.approx_zero_ulps(4) {
            xml.write_svg_attribute(AId::StrokeDashoffset, &stroke.dashoffset)?;
        }

        if !stroke.miterlimit.is_default() {
            xml.write_svg_attribute(AId::StrokeMiterlimit, &stroke.miterlimit.get())?;
        }

        if stroke.width.get() != 1.0 {
            xml.write_svg_attribute(AId::StrokeWidth, &stroke.width.get())?;
        }

        match stroke.linecap {
            LineCap::Butt => {}
            LineCap::Round => xml.write_svg_attribute_str(AId::StrokeLinecap, "round")?,
            LineCap::Square => xml.write_svg_attribute_str(AId::StrokeLinecap, "square")?,
        }

        match stroke.linejoin {
            LineJoin::Miter => {}
            LineJoin::MiterClip => {
                xml.write_svg_attribute_str(AId::StrokeLinejoin, "miter-clip")?;
            }
            LineJoin::Round => xml.write_svg_attribute_str(AId::StrokeLinejoin, "round")?,
            LineJoin::Bevel => xml.write_svg_attribute_str(AId::StrokeLinejoin, "bevel")?,
        }

        if let Some(ref array) = stroke.dasharray {
            xml.write_numbers(AId::StrokeDasharray, array)?;
        }
    } else {
        // Always set `stroke` to `none` to override the parent value.
        // In 99.9% of the cases it's redundant, but a group with `filter` with `StrokePaint`
        // will set `stroke`, which will interfere with children nodes.
        xml.write_svg_attribute_str(AId::Stroke, "none")?;
    }
    Ok(())
}

fn write_paint<E>(
    aid: AId,
    paint: &Paint,
    opt: &WriteOptions,
    xml: &mut BoundedXmlWriter<'_, E>,
) -> Result<(), WriteError<E>> {
    match paint {
        Paint::Color(c) => xml.write_color(aid, *c),
        Paint::LinearGradient(lg) => xml.write_func_iri(aid, lg.id(), opt),
        Paint::RadialGradient(rg) => xml.write_func_iri(aid, rg.id(), opt),
        Paint::Pattern(patt) => xml.write_func_iri(aid, patt.id(), opt),
    }
}

fn write_light_source<E>(
    light: &filter::LightSource,
    xml: &mut BoundedXmlWriter<'_, E>,
) -> Result<(), WriteError<E>> {
    match light {
        filter::LightSource::DistantLight(light) => {
            xml.start_svg_element(EId::FeDistantLight)?;
            xml.write_svg_attribute(AId::Azimuth, &light.azimuth)?;
            xml.write_svg_attribute(AId::Elevation, &light.elevation)?;
        }
        filter::LightSource::PointLight(light) => {
            xml.start_svg_element(EId::FePointLight)?;
            xml.write_svg_attribute(AId::X, &light.x)?;
            xml.write_svg_attribute(AId::Y, &light.y)?;
            xml.write_svg_attribute(AId::Z, &light.z)?;
        }
        filter::LightSource::SpotLight(light) => {
            xml.start_svg_element(EId::FeSpotLight)?;
            xml.write_svg_attribute(AId::X, &light.x)?;
            xml.write_svg_attribute(AId::Y, &light.y)?;
            xml.write_svg_attribute(AId::Z, &light.z)?;
            xml.write_svg_attribute(AId::PointsAtX, &light.points_at_x)?;
            xml.write_svg_attribute(AId::PointsAtY, &light.points_at_y)?;
            xml.write_svg_attribute(AId::PointsAtZ, &light.points_at_z)?;
            xml.write_svg_attribute(AId::SpecularExponent, &light.specular_exponent)?;
            if let Some(n) = light.limiting_cone_angle {
                xml.write_svg_attribute(AId::LimitingConeAngle, &n)?;
            }
        }
    }

    xml.end_element()
}

static POW_VEC: &[f32] = &[
    1.0,
    10.0,
    100.0,
    1_000.0,
    10_000.0,
    100_000.0,
    1_000_000.0,
    10_000_000.0,
    100_000_000.0,
    1_000_000_000.0,
    10_000_000_000.0,
    100_000_000_000.0,
    1_000_000_000_000.0,
];

fn round_num(num: f32, precision: u8) -> f32 {
    if num.fract().approx_zero_ulps(4) {
        return if num == 0.0 { 0.0 } else { num };
    }
    let idx = usize::from(precision.min((POW_VEC.len() - 1) as u8));
    let scale = POW_VEC[idx];
    let v = (num * scale).round() / scale;
    if v == 0.0 { 0.0 } else { v }
}

fn transform_precision(ts: Transform, base_precision: u8) -> Option<u8> {
    let max_precision = (POW_VEC.len() - 1) as u8;
    let start = base_precision.min(max_precision);
    let orig_det = f64::from(ts.sx) * f64::from(ts.sy) - f64::from(ts.kx) * f64::from(ts.ky);
    if orig_det == 0.0 {
        return Some(start);
    }
    for p in start..=max_precision {
        let rsx = round_num(ts.sx, p);
        let rky = round_num(ts.ky, p);
        let rkx = round_num(ts.kx, p);
        let rsy = round_num(ts.sy, p);
        let rounded_det = f64::from(rsx) * f64::from(rsy) - f64::from(rkx) * f64::from(rky);
        if rounded_det != 0.0
            && rounded_det.signum() == orig_det.signum()
            && (rounded_det - orig_det).abs() <= orig_det.abs() * 0.05
        {
            return Some(p);
        }
    }
    None
}

fn write_transform_num<E>(
    num: f32,
    xml: &mut BoundedXmlWriter<'_, E>,
    precision: Option<u8>,
) -> Result<(), WriteError<E>> {
    match precision {
        Some(p) => write_num(num, xml, p),
        None => write_exact_f32(num, xml),
    }
}

fn write_exact_f32<E>(num: f32, xml: &mut BoundedXmlWriter<'_, E>) -> Result<(), WriteError<E>> {
    let v = if num == 0.0 { 0.0 } else { num };
    let mut scratch = [0u8; 64];
    let mut cursor = std::io::Cursor::new(&mut scratch[..]);
    write!(cursor, "{v}").unwrap();
    let len = cursor.position() as usize;
    xml.push_bytes(&scratch[..len])
}

fn write_num<E>(
    num: f32,
    xml: &mut BoundedXmlWriter<'_, E>,
    precision: u8,
) -> Result<(), WriteError<E>> {
    let mut scratch = [0u8; 64];
    let mut cursor = std::io::Cursor::new(&mut scratch[..]);
    // If number is an integer within i32 range, it's faster to write it as i32.
    if num.fract().approx_zero_ulps(4) && num >= i32::MIN as f32 && num < i32::MAX as f32 {
        let v = if num == 0.0 { 0 } else { num as i32 };
        write!(cursor, "{v}").unwrap();
    } else {
        let v = round_num(num, precision);
        write!(cursor, "{v}").unwrap();
    }
    let len = cursor.position() as usize;
    xml.push_bytes(&scratch[..len])
}

/// Write all of the tspan attributes except for decorations.
fn write_span<E>(
    is_clip_path: bool,
    opt: &WriteOptions,
    xml: &mut BoundedXmlWriter<'_, E>,
    chunk: &TextChunk,
    span: &TextSpan,
    first_in_chunk: bool,
    root_rtl: bool,
) -> Result<(), WriteError<E>> {
    xml.start_svg_element(EId::Tspan)?;

    if first_in_chunk {
        if let Some(x) = chunk.x {
            xml.write_svg_attribute(AId::X, &x)?;
        }
        if let Some(y) = chunk.y {
            xml.write_svg_attribute(AId::Y, &y)?;
        }
        if chunk.right_to_left != root_rtl {
            xml.write_svg_attribute_str(
                AId::Direction,
                if chunk.right_to_left { "rtl" } else { "ltr" },
            )?;
            xml.write_svg_attribute_str(AId::UnicodeBidi, "embed")?;
        }
        match chunk.anchor {
            TextAnchor::Start => {}
            TextAnchor::Middle => xml.write_svg_attribute_str(AId::TextAnchor, "middle")?,
            TextAnchor::End => xml.write_svg_attribute_str(AId::TextAnchor, "end")?,
        }
    }

    let font_family_to_str = |font_family: &FontFamily| match font_family {
        FontFamily::Monospace => "monospace".to_string(),
        FontFamily::Serif => "serif".to_string(),
        FontFamily::SansSerif => "sans-serif".to_string(),
        FontFamily::Cursive => "cursive".to_string(),
        FontFamily::Fantasy => "fantasy".to_string(),
        FontFamily::Named(s) => {
            // Only omit quotes if the bare name round-trips to the exact same single named family.
            let round_trips_bare = matches!(
                parse_font_families(s).as_deref(),
                Ok([FontFamily::Named(parsed)]) if parsed == s
            );
            if round_trips_bare {
                s.clone()
            } else {
                let preferred = if opt.use_single_quote { '"' } else { '\'' };
                let alternate = if preferred == '"' { '\'' } else { '"' };
                let quote = if s.contains(preferred) && !s.contains(alternate) {
                    alternate
                } else {
                    preferred
                };
                if s.contains(quote) {
                    let escaped = s.replace(quote, &format!("\\{quote}"));
                    format!("{quote}{escaped}{quote}")
                } else {
                    format!("{quote}{s}{quote}")
                }
            }
        }
    };

    if let Some(language) = &span.language {
        xml.write_svg_attribute_str(AId::XmlLang, language)?;
    }
    if !span.font.families.is_empty() {
        let families = span
            .font
            .families
            .iter()
            .map(font_family_to_str)
            .collect::<Vec<_>>()
            .join(", ");
        xml.write_svg_attribute_str(AId::FontFamily, &families)?;
    }

    if let Some(style) = span.font.style {
        let name = match style {
            FontStyle::Normal => "normal",
            FontStyle::Italic => "italic",
            FontStyle::Oblique => "oblique",
        };
        xml.write_svg_attribute_str(AId::FontStyle, name)?;
    }
    if let Some(weight) = span.font.weight {
        xml.write_svg_attribute(AId::FontWeight, &weight)?;
    }

    if let Some(stretch) = span.font.stretch {
        let name = match stretch {
            FontStretch::Condensed => "condensed",
            FontStretch::ExtraCondensed => "extra-condensed",
            FontStretch::UltraCondensed => "ultra-condensed",
            FontStretch::SemiCondensed => "semi-condensed",
            FontStretch::Expanded => "expanded",
            FontStretch::SemiExpanded => "semi-expanded",
            FontStretch::ExtraExpanded => "extra-expanded",
            FontStretch::UltraExpanded => "ultra-expanded",
            FontStretch::Normal => "normal",
        };
        xml.write_svg_attribute_str(AId::FontStretch, name)?;
    }

    // These font properties are CSS declarations in browser SVG consumers.
    let mut font_css = String::new();
    if !span.apply_kerning {
        font_css.push_str("font-kerning:none;");
    }
    if span.font_optical_sizing == FontOpticalSizing::None {
        font_css.push_str("font-optical-sizing:none;");
    }
    if !span.font.explicit_variations().is_empty() {
        use std::fmt::Write;

        font_css.push_str("font-variation-settings:");
        for (index, axis) in span.font.explicit_variations().iter().enumerate() {
            if index != 0 {
                font_css.push_str(", ");
            }
            font_css.push('\'');
            for byte in axis.tag {
                match byte {
                    b'\\' | b'\'' | b'&' | b'<' => write!(font_css, "\\{byte:x} ").unwrap(),
                    _ => font_css.push(char::from(byte)),
                }
            }
            write!(font_css, "' {}", axis.value).unwrap();
        }
    }
    if !font_css.is_empty() {
        xml.write_svg_attribute_str(AId::Style, &font_css)?;
    }
    xml.write_svg_attribute(AId::FontSize, &span.font_size)?;

    xml.write_visibility(span.visible)?;

    if span.letter_spacing != 0.0 {
        xml.write_svg_attribute(AId::LetterSpacing, &span.letter_spacing)?;
    }

    if span.word_spacing != 0.0 {
        xml.write_svg_attribute(AId::WordSpacing, &span.word_spacing)?;
    }

    if span.text_length.is_none() && span.length_adjust == LengthAdjust::SpacingAndGlyphs {
        xml.write_svg_attribute_str(AId::LengthAdjust, "spacingAndGlyphs")?;
    }

    if span.small_caps {
        xml.write_svg_attribute_str(AId::FontVariant, "small-caps")?;
    }

    if span.paint_order == PaintOrder::StrokeAndFill {
        xml.write_svg_attribute_str(AId::PaintOrder, "stroke fill")?;
    }

    if span.dominant_baseline != DominantBaseline::Auto {
        let name = match span.dominant_baseline {
            DominantBaseline::UseScript => "use-script",
            DominantBaseline::NoChange => "no-change",
            DominantBaseline::ResetSize => "reset-size",
            DominantBaseline::TextBeforeEdge => "text-before-edge",
            DominantBaseline::Middle => "middle",
            DominantBaseline::Central => "central",
            DominantBaseline::TextAfterEdge => "text-after-edge",
            DominantBaseline::Ideographic => "ideographic",
            DominantBaseline::Alphabetic => "alphabetic",
            DominantBaseline::Hanging => "hanging",
            DominantBaseline::Mathematical => "mathematical",
            DominantBaseline::Auto => unreachable!(),
        };
        xml.write_svg_attribute_str(AId::DominantBaseline, name)?;
    }

    if span.alignment_baseline != AlignmentBaseline::Auto {
        let name = match span.alignment_baseline {
            AlignmentBaseline::Baseline => "baseline",
            AlignmentBaseline::BeforeEdge => "before-edge",
            AlignmentBaseline::TextBeforeEdge => "text-before-edge",
            AlignmentBaseline::Middle => "middle",
            AlignmentBaseline::Central => "central",
            AlignmentBaseline::AfterEdge => "after-edge",
            AlignmentBaseline::TextAfterEdge => "text-after-edge",
            AlignmentBaseline::Ideographic => "ideographic",
            AlignmentBaseline::Alphabetic => "alphabetic",
            AlignmentBaseline::Hanging => "hanging",
            AlignmentBaseline::Mathematical => "mathematical",
            AlignmentBaseline::Auto => unreachable!(),
        };
        xml.write_svg_attribute_str(AId::AlignmentBaseline, name)?;
    }

    write_fill(&span.fill, is_clip_path, opt, xml)?;
    write_stroke(&span.stroke, opt, xml)?;

    for baseline_shift in &span.baseline_shift {
        xml.start_svg_element(EId::Tspan)?;
        match baseline_shift {
            BaselineShift::Baseline => {}
            BaselineShift::Number(num) => xml.write_svg_attribute(AId::BaselineShift, num)?,
            BaselineShift::Subscript => xml.write_svg_attribute_str(AId::BaselineShift, "sub")?,
            BaselineShift::Superscript => {
                xml.write_svg_attribute_str(AId::BaselineShift, "super")?;
            }
        }
    }

    let cur_text = &chunk.text[span.start..span.end];
    xml.write_text(cur_text)?;

    // End for each tspan we needed to create for baseline_shift
    for _ in &span.baseline_shift {
        xml.end_element()?;
    }

    xml.end_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_escapes_special_characters_in_ids_and_references() {
        let input = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20">
            <defs>
                <clipPath id="clip&amp;&lt;1&gt;"><rect width="10" height="10"/></clipPath>
                <filter id="flt&amp;&lt;2&gt;">
                    <feOffset in="SourceGraphic" dx="1" dy="1" result="res&amp;&lt;3&gt;"/>
                    <feBlend in="res&amp;&lt;3&gt;" in2="SourceAlpha" mode="normal" result="out&amp;&gt;"/>
                </filter>
            </defs>
            <g id="A&amp;B" clip-path="url(#clip&amp;&lt;1&gt;)" filter="url(#flt&amp;&lt;2&gt;)">
                <rect id="rect&lt;&gt;&amp;" width="10" height="10" fill="red"/>
            </g>
        </svg>"#;
        let tree = Tree::from_str(input, &Options::default()).unwrap();
        let output = tree
            .try_to_string_with_root(
                &WriteOptions {
                    indent: Indent::None,
                    ..Default::default()
                },
                &SvgRootOptions {
                    id: Some("root&<id>".to_owned()),
                    write_view_box: true,
                },
                "",
                None,
                || Ok::<(), std::convert::Infallible>(()),
            )
            .unwrap();
        let doc = roxmltree::Document::parse(&output).expect("serialized SVG must be valid XML");
        assert_eq!(doc.root_element().attribute("id"), Some("root&<id>"));
        assert!(
            doc.descendants()
                .any(|node| node.attribute("id") == Some("A&B"))
        );
        assert!(
            doc.descendants()
                .any(|node| node.attribute("id") == Some("rect<>&"))
        );
        assert!(
            doc.descendants()
                .any(|node| node.attribute("clip-path") == Some("url(#clip&<1>)"))
        );
    }

    #[test]
    fn attribute_whitespace_survives_xml_normalization() {
        let tree = Tree::from_str(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect id="a&#x9;b&#xA;c&#xD;d" width="10" height="10"/></svg>"#,
            &Options::default(),
        )
        .unwrap();
        let output = tree.to_string(&WriteOptions::default());
        let doc = roxmltree::Document::parse(&output).unwrap();
        assert!(
            doc.descendants()
                .any(|node| node.attribute("id") == Some("a\tb\nc\rd"))
        );
    }

    #[test]
    fn tiny_non_singular_transform_does_not_round_to_singular_matrix() {
        let input = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400000 400000" width="10" height="10">
            <rect width="400000" height="400000" fill="black"/>
        </svg>"#;
        let tree = Tree::from_str(input, &Options::default()).unwrap();
        let output = tree.to_string(&WriteOptions {
            transforms_precision: 4,
            indent: Indent::None,
            ..Default::default()
        });
        assert!(
            !output.contains("matrix(0 0 0 0"),
            "transform must not round to singular matrix: {output}"
        );
        let reparsed = Tree::from_str(&output, &Options::default()).unwrap();
        assert!(
            reparsed.root().abs_bounding_box().unwrap().width() > 0.0,
            "reparsed tree must retain visible bounds: {output}"
        );
    }

    #[cfg(feature = "text")]
    #[test]
    fn outlined_mode_skips_dead_text_path_defs() {
        let mut fontdb = fontdb::Database::new();
        fontdb.load_font_data(include_bytes!("../tests/fonts/slant-only.ttf").to_vec());
        let family = fontdb.faces().next().unwrap().families[0].0.clone();
        let opt = Options {
            fontdb: std::sync::Arc::new(fontdb),
            ..Options::default()
        };
        let input = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="100" height="40">
            <defs><path id="tp" d="M 0 20 L 100 20"/></defs>
            <text font-family="{family}" font-size="12"><textPath xlink:href="#tp">A</textPath></text>
        </svg>"##
        );
        let tree = Tree::from_str(&input, &opt).unwrap();
        let outlined = tree.to_string(&WriteOptions {
            preserve_text: false,
            indent: Indent::None,
            ..Default::default()
        });
        let doc = roxmltree::Document::parse(&outlined).unwrap();
        assert!(
            doc.descendants().any(|node| node.has_tag_name("path")),
            "outlined mode should still emit glyph paths: {outlined}"
        );
        assert!(
            !doc.descendants().any(|node| node.has_tag_name("defs")),
            "outlined mode should not emit dead textPath defs: {outlined}"
        );
        assert!(
            !doc.descendants()
                .any(|node| node.attribute("id") == Some("tp")),
            "outlined mode should not emit textPath helper path: {outlined}"
        );
        assert!(
            doc.root_element()
                .namespaces()
                .all(|ns| ns.name() != Some("xlink")),
            "outlined mode should not emit unused xmlns:xlink: {outlined}"
        );

        let preserved = tree.to_string(&WriteOptions {
            preserve_text: true,
            indent: Indent::None,
            ..Default::default()
        });
        let preserved_doc = roxmltree::Document::parse(&preserved).unwrap();
        assert!(
            preserved_doc
                .descendants()
                .any(|node| node.has_tag_name("textPath")),
            "preserve_text mode should retain textPath: {preserved}"
        );
        assert!(
            preserved_doc
                .descendants()
                .any(|node| node.has_tag_name("defs")),
            "preserve_text mode should emit textPath defs: {preserved}"
        );
    }

    #[cfg(feature = "text")]
    #[test]
    fn preserved_text_paths_share_one_definition_across_mask_subroots() {
        let mut fontdb = fontdb::Database::new();
        fontdb.load_font_data(include_bytes!("../tests/fonts/slant-only.ttf").to_vec());
        let family = fontdb.faces().next().unwrap().families[0].0.clone();
        let opt = Options {
            fontdb: std::sync::Arc::new(fontdb),
            ..Options::default()
        };
        let input = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="100" height="40">
                <defs>
                    <path id="tp" d="M 0 20 L 100 20"/>
                    <mask id="mask-first"><text font-family="{family}"><textPath xlink:href="#tp">A</textPath></text></mask>
                    <mask id="mask-second"><text font-family="{family}"><textPath xlink:href="#tp">A</textPath></text></mask>
                </defs>
                <rect width="100" height="40" mask="url(#mask-first)"/>
                <rect width="100" height="40" mask="url(#mask-second)"/>
            </svg>"##,
        );
        let tree = Tree::from_str(&input, &opt).unwrap();
        let output = tree.to_string(&WriteOptions {
            preserve_text: true,
            ..Default::default()
        });
        let doc = roxmltree::Document::parse(&output).unwrap();
        assert_eq!(
            doc.descendants()
                .filter(|node| node.has_tag_name("textPath"))
                .count(),
            2
        );
        assert_eq!(
            doc.descendants()
                .filter(|node| node.attribute("id") == Some("tp"))
                .count(),
            1
        );
    }

    #[cfg(feature = "text")]
    #[test]
    fn nested_svg_writer_reports_the_outer_byte_ceiling() {
        use base64::Engine as _;

        let nested = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{}</svg>"#,
            r#"<rect width="10" height="10"/>"#.repeat(100),
        );
        let encoded = base64::engine::general_purpose::STANDARD.encode(nested);
        let source = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><image width="10" height="10" href="data:image/svg+xml;base64,{encoded}"/></svg>"#,
        );
        let tree = Tree::try_from_str_with_text_fonts(
            &source,
            &Options::default(),
            ImageHrefPolicy::DataOnly,
            |_| true,
        )
        .unwrap()
        .unwrap();
        let opt = WriteOptions::default();
        let outer_max = 512;
        let result = tree.try_to_string_with::<(), _>(&opt, Some(outer_max), || Ok(()));
        assert!(matches!(
            result,
            Err(WriteError::OutputLimitExceeded { max, actual }) if max == outer_max && actual > max
        ));
    }

    #[test]
    fn try_to_string_with_enforces_byte_limit_and_progress_abort() {
        let input = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <rect width="10" height="10" fill="red"/>
            <rect x="20" width="10" height="10" fill="blue"/>
            <rect x="40" width="10" height="10" fill="green"/>
        </svg>"#;
        let tree = Tree::from_str(input, &Options::default()).unwrap();
        let opts = WriteOptions {
            indent: Indent::None,
            ..Default::default()
        };
        let full = tree.to_string(&opts);
        let limited = tree.try_to_string_with::<(), _>(&opts, Some(64), || Ok(()));
        assert!(matches!(
            limited,
            Err(WriteError::OutputLimitExceeded { max: 64, .. })
        ));
        let exact = tree.try_to_string_with::<(), _>(&opts, Some(full.len() as u64), || Ok(()));
        assert_eq!(exact.unwrap(), full);

        let mut ticks = 0usize;
        let aborted = tree.try_to_string_with(&opts, None, || {
            ticks += 1;
            if ticks >= 2 { Err("cancelled") } else { Ok(()) }
        });
        assert_eq!(aborted, Err(WriteError::Aborted("cancelled")));
    }

    #[test]
    fn shared_mask_dag_writer_completes_linearly_and_honors_cancel() {
        let mut defs = String::from(
            r#"<mask id="m24" maskUnits="userSpaceOnUse"><rect width="10" height="10" fill="white"/></mask>"#,
        );
        for i in (0..24).rev() {
            let next = i + 1;
            defs.push_str(&format!(
                r#"<mask id="m{i}" maskUnits="userSpaceOnUse"><g mask="url(#m{next})"><rect width="5" height="5" fill="white"/></g><g mask="url(#m{next})"><rect x="5" width="5" height="5" fill="white"/></g></mask>"#,
            ));
        }
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs>{defs}</defs><rect width="10" height="10" mask="url(#m0)"/></svg>"#,
        );
        let tree = Tree::from_str(&svg, &Options::default()).unwrap();
        let opts = WriteOptions {
            indent: Indent::None,
            ..Default::default()
        };
        let written = tree.to_string(&opts);
        assert!(written.contains("id=\"m24\""));

        let mut calls = 0usize;
        let aborted = tree.try_to_string_with(&opts, None, || {
            calls += 1;
            if calls >= 3 { Err("stop") } else { Ok(()) }
        });
        assert_eq!(aborted, Err(WriteError::Aborted("stop")));
    }

    #[test]
    fn writer_preserves_nested_clip_transforms_radial_fr_and_lighting_in() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <defs>
                <radialGradient id="rg" cx="50" cy="50" r="40" fx="50" fy="50" fr="12" gradientUnits="userSpaceOnUse">
                    <stop offset="0" stop-color="white"/>
                    <stop offset="1" stop-color="black"/>
                </radialGradient>
                <filter id="lf">
                    <feDiffuseLighting in="SourceAlpha" result="d" surfaceScale="1" diffuseConstant="1">
                        <feDistantLight azimuth="45" elevation="60"/>
                    </feDiffuseLighting>
                    <feSpecularLighting in="SourceAlpha" result="s" surfaceScale="1" specularConstant="1" specularExponent="20">
                        <feDistantLight azimuth="45" elevation="60"/>
                    </feSpecularLighting>
                    <feMerge>
                        <feMergeNode in="d"/>
                        <feMergeNode in="s"/>
                    </feMerge>
                </filter>
                <clipPath id="inner"><rect width="40" height="40"/></clipPath>
                <rect id="clip-rect" transform="translate(5, 7)" clip-path="url(#inner)" width="20" height="20"/>
                <clipPath id="outer">
                    <use transform="translate(10, 20)" href="#clip-rect"/>
                </clipPath>
            </defs>
            <rect width="100" height="100" fill="url(#rg)" filter="url(#lf)" clip-path="url(#outer)"/>
        </svg>"##;
        let tree = Tree::from_str(svg, &Options::default()).unwrap();
        let output = tree.to_string(&WriteOptions::default());
        let doc = roxmltree::Document::parse(&output).unwrap();

        let rg = doc
            .descendants()
            .find(|n| n.has_tag_name("radialGradient"))
            .unwrap();
        assert_eq!(rg.attribute("fr"), Some("12"));

        let diffuse = doc
            .descendants()
            .find(|n| n.has_tag_name("feDiffuseLighting"))
            .unwrap();
        assert_eq!(diffuse.attribute("in"), Some("SourceAlpha"));

        let specular = doc
            .descendants()
            .find(|n| n.has_tag_name("feSpecularLighting"))
            .unwrap();
        assert_eq!(specular.attribute("in"), Some("SourceAlpha"));

        let outer_clip = doc
            .descendants()
            .find(|n| n.has_tag_name("clipPath") && n.attribute("id") == Some("outer"))
            .unwrap();
        let clip_path_el = outer_clip
            .descendants()
            .find(|n| n.has_tag_name("path"))
            .unwrap();
        assert_eq!(
            clip_path_el.attribute("transform"),
            Some("matrix(1 0 0 1 15 27)")
        );
    }

    #[cfg(feature = "text")]
    #[test]
    fn writer_preserves_transformed_clip_text_and_quotes_ambiguous_font_families() {
        let mut fontdb = fontdb::Database::new();
        fontdb.load_font_data(include_bytes!("../tests/fonts/slant-only.ttf").to_vec());
        let family = fontdb.faces().next().unwrap().families[0].0.clone();
        let opt = Options {
            fontdb: std::sync::Arc::new(fontdb),
            ..Options::default()
        };
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                <defs>
                    <clipPath id="text-clip">
                        <text transform="translate(12, 18)" x="5" y="20" font-family="{family}" font-size="16">A</text>
                    </clipPath>
                </defs>
                <rect width="100" height="100" clip-path="url(#text-clip)"/>
                <text x="10" y="50" font-family="'serif', 'A, B', &quot;Foo'Bar&quot;, {family}" font-size="12">A</text>
            </svg>"##,
        );
        let tree = Tree::from_str(&svg, &opt).unwrap();

        let preserved = tree.to_string(&WriteOptions {
            preserve_text: true,
            ..Default::default()
        });
        let doc = roxmltree::Document::parse(&preserved).unwrap();
        let clip_text = doc
            .descendants()
            .find(|n| n.has_tag_name("clipPath") && n.attribute("id") == Some("text-clip"))
            .unwrap()
            .descendants()
            .find(|n| n.has_tag_name("text"))
            .expect("transformed <text> inside <clipPath> must be preserved");
        assert_eq!(
            clip_text.attribute("transform"),
            Some("matrix(1 0 0 1 12 18)")
        );

        let flattened = tree.to_string(&WriteOptions {
            preserve_text: false,
            ..Default::default()
        });
        let flat_doc = roxmltree::Document::parse(&flattened).unwrap();
        let flat_clip_path = flat_doc
            .descendants()
            .find(|n| n.has_tag_name("clipPath") && n.attribute("id") == Some("text-clip"))
            .unwrap()
            .descendants()
            .find(|n| n.has_tag_name("path"))
            .expect("flattened transformed <text> inside <clipPath> must emit paths");
        assert_eq!(
            flat_clip_path.attribute("transform"),
            Some("matrix(1 0 0 1 12 18)")
        );

        let font_family_attr = doc
            .descendants()
            .filter_map(|n| n.attribute("font-family"))
            .find(|ff| ff.contains("Foo'Bar"))
            .expect("expected serialized font-family attribute");
        let parsed = parse_font_families(font_family_attr).unwrap();
        assert_eq!(parsed[0], FontFamily::Named("serif".to_string()));
        assert_eq!(parsed[1], FontFamily::Named("A, B".to_string()));
        assert_eq!(parsed[2], FontFamily::Named("Foo'Bar".to_string()));
    }
}
