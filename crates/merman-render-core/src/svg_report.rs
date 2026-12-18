use std::ops::Range;

/// Reference-expansion work retained by a sealed resvg-compatible SVG.
///
/// The occurrence slice is ordered by source-document element encounter order. Exporters use it
/// to charge each inline resource once for every `<use>`-expanded instance before asking usvg to
/// decode that resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvgReferencePlan {
    pub(crate) expanded_elements: usize,
    pub(crate) max_tree_depth: usize,
    pub(crate) raw_element_occurrences: Box<[usize]>,
}

impl SvgReferencePlan {
    /// Returns the element count after same-document `<use>` expansion.
    pub const fn expanded_elements(&self) -> usize {
        self.expanded_elements
    }

    /// Returns the maximum resolved XML-tree depth after `<use>` expansion.
    pub const fn max_tree_depth(&self) -> usize {
        self.max_tree_depth
    }

    /// Returns expanded instance counts for source elements in document encounter order.
    pub fn raw_element_occurrences(&self) -> &[usize] {
        &self.raw_element_occurrences
    }
}

/// A normalized href usually borrows the SVG input. Keep only its range in the sealed artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(feature = "svg-validation"), allow(dead_code))]
pub(crate) enum InlineRasterHref {
    Source(Range<usize>),
    Normalized(Box<str>),
}

impl InlineRasterHref {
    #[cfg(feature = "svg-validation")]
    pub(crate) fn new(source: &str, value: &str) -> Self {
        if let Some(start) = value.as_ptr().addr().checked_sub(source.as_ptr().addr())
            && let Some(end) = start.checked_add(value.len())
            && end <= source.len()
        {
            return Self::Source(start..end);
        }
        Self::Normalized(value.into())
    }

    pub(crate) fn as_str<'a>(&'a self, source: &'a str) -> &'a str {
        match self {
            Self::Source(range) => &source[range.clone()],
            Self::Normalized(value) => value,
        }
    }
}

/// Inline raster references collected from the validated document.
#[derive(Debug, Clone, Default)]
pub struct InlineRasterSources(pub(crate) Box<[(usize, InlineRasterHref)]>);

impl InlineRasterSources {
    /// Iterates resource occurrences in the same SVG bytes that were validated.
    pub fn iter<'a>(&'a self, svg: &'a str) -> impl Iterator<Item = (usize, &'a str)> + 'a {
        self.0
            .iter()
            .map(move |(index, href)| (*index, href.as_str(svg)))
    }
}

/// Terminal inventory of same-document and inline resources referenced by a sealed SVG.
///
/// Construction is private to the terminal validator. Therefore every public value is closed:
/// all referenced fragments exist in their raw-use or parsed SVG ID domain, and every
/// non-fragment render resource has already passed either the resvg-safe inline-image policy
/// or an exact renderer-owned typed-font embedding plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvgResourceClosure {
    pub(crate) available_fragment_ids: Box<[String]>,
    pub(crate) referenced_fragment_ids: Box<[String]>,
    pub(crate) stylesheet_fragment_ids: Box<[String]>,
    pub(crate) inline_data_resources: usize,
}

impl SvgResourceClosure {
    /// Returns the union of raw-use and parsed SVG fragment IDs.
    pub fn available_fragment_ids(&self) -> &[String] {
        &self.available_fragment_ids
    }

    /// Returns the union of concrete references checked in each ID domain.
    pub fn referenced_fragment_ids(&self) -> &[String] {
        &self.referenced_fragment_ids
    }

    /// Returns conditional fragment URLs found in stylesheets.
    ///
    /// These are not closure obligations because determining whether their selectors apply would
    /// require duplicating the downstream CSS engine. Missing values fail closed to the SVG
    /// property's initial or inherited value.
    pub fn stylesheet_fragment_ids(&self) -> &[String] {
        &self.stylesheet_fragment_ids
    }

    pub const fn inline_data_resource_count(&self) -> usize {
        self.inline_data_resources
    }

    pub const fn is_closed(&self) -> bool {
        true
    }
}

/// An asset-free SVG is font-independent only when no authored text may use fonts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvgFontSeal {
    text_element_count: usize,
}

impl SvgFontSeal {
    #[cfg(feature = "svg-validation")]
    pub(crate) const fn from_text_count(text_element_count: usize) -> Self {
        Self { text_element_count }
    }

    pub const fn is_complete(&self) -> bool {
        self.text_element_count == 0
    }
}
