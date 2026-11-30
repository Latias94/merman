mod admission;
mod projection;

use super::IconIdScope;
use super::error::{IconRegistryBuildError, IconRegistryBuildErrorKind};
use super::limits::{IconRegistryBuildLimits, IconRegistryResourceLimitId};
use admission::admit_wrapped_fragment;
use projection::{AttributeKind, ProjectionError, RewriteAttribute, RewriteSources};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::mem::size_of;
use std::ops::Range;
use std::sync::Arc;

const WRAPPER_PREFIX: &str =
    r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink">"#;
const WRAPPER_SUFFIX: &str = "</svg>";
const SCOPED_ID_PREFIX: &str = "IconifyId";
const SCOPED_ID_HASH_HEX_LEN: usize = 16;
const DEFS_OPEN: &str = "<defs>";
const DEFS_CLOSE: &str = "</defs>";

#[cfg(feature = "icon-svg")]
pub(super) fn scoped_id_prefix(scope: IconIdScope) -> String {
    format!("{SCOPED_ID_PREFIX}{:016x}", scope.hash())
}

pub(super) fn is_idref_list_attribute(name: &str) -> bool {
    matches!(
        name,
        "aria-activedescendant"
            | "aria-controls"
            | "aria-describedby"
            | "aria-details"
            | "aria-errormessage"
            | "aria-flowto"
            | "aria-labelledby"
            | "aria-owns"
    )
}

pub(super) fn is_url_value_attribute(name: &str) -> bool {
    matches!(
        name,
        "background"
            | "background-image"
            | "clip-path"
            | "color-profile"
            | "cursor"
            | "fill"
            | "filter"
            | "marker"
            | "marker-end"
            | "marker-mid"
            | "marker-start"
            | "mask"
            | "stroke"
    )
}

/// Structurally admitted icon XML with a bounded internal ID rewrite plan.
/// Host content still requires the renderer's sanitizer and terminal SVG validation.
#[doc(hidden)]
#[cfg_attr(test, derive(Debug))]
pub struct ParsedIconBody {
    source: Arc<str>,
    pack_index: usize,
    element_count: usize,
    uses_xlink: bool,
    edits: Box<[IdEdit]>,
    defs: Box<[DefsRange]>,
    scoped_len: usize,
    omitted_defs_scoped_len: usize,
    defs_content_scoped_len: usize,
}

/// Definition placement for the renderer's icon transform.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub enum IconDefsPlacement {
    Inline,
    Hoisted,
}

/// Internal ID rewrite output before any terminal SVG policy has been applied.
#[doc(hidden)]
pub struct UntrustedIconXml {
    xml: String,
    defs_end: usize,
}

impl UntrustedIconXml {
    /// Returns hoisted definitions and body content in that order.
    /// Either fragment may be empty. The renderer must sanitize and validate assembled host SVG.
    pub fn untrusted_xml_parts(&self) -> (&str, &str) {
        self.xml.split_at(self.defs_end)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct XmlAdmissionUsage {
    pub(super) retained_plan_bytes: usize,
    pub(super) build_work_units: usize,
}

impl ParsedIconBody {
    /// Parses source-owned artwork under the same fixed XML limits as a pack body.
    /// The result carries structural admission only.
    #[doc(hidden)]
    pub fn parse_builtin_fragment(body: &'static str) -> Result<Self, IconRegistryBuildError> {
        Self::parse(body, 0, &IconRegistryBuildLimits::fixed())
    }

    fn parse(
        body: &str,
        pack_index: usize,
        limits: &IconRegistryBuildLimits,
    ) -> Result<Self, IconRegistryBuildError> {
        Self::parse_with_usage(body, pack_index, limits, 0, 0).map(|(body, _)| body)
    }

    fn parse_with_usage(
        body: &str,
        pack_index: usize,
        limits: &IconRegistryBuildLimits,
        retained_plan_bytes_used: usize,
        build_work_units_used: usize,
    ) -> Result<(Self, XmlAdmissionUsage), IconRegistryBuildError> {
        if body.len() > limits.max_body_bytes {
            return Err(limit_error(
                pack_index,
                IconRegistryResourceLimitId::MaxBodyBytes,
                body.len(),
                limits.max_body_bytes,
                "icon body exceeds the admitted byte limit",
            ));
        }

        let wrapped_len = WRAPPER_PREFIX
            .len()
            .checked_add(body.len())
            .and_then(|length| length.checked_add(WRAPPER_SUFFIX.len()))
            .ok_or_else(|| arithmetic_error(pack_index, "icon XML wrapper length overflowed"))?;
        let mut wrapped = String::new();
        wrapped
            .try_reserve_exact(wrapped_len)
            .map_err(|_| allocation_error(pack_index, "icon XML wrapper allocation failed"))?;
        wrapped.push_str(WRAPPER_PREFIX);
        wrapped.push_str(body);
        wrapped.push_str(WRAPPER_SUFFIX);

        let remaining_build_work = limits
            .max_build_work_units
            .saturating_sub(build_work_units_used);
        let (stats, sources) =
            admit_wrapped_fragment(&wrapped, pack_index, limits, remaining_build_work)?;
        let structure_work = stats.element_count.checked_add(1).ok_or_else(|| {
            arithmetic_error(pack_index, "icon XML structure work accounting overflowed")
        })?;
        ensure_build_work(
            build_work_units_used,
            structure_work,
            pack_index,
            limits,
            "icon XML structure exceeds the build work budget",
        )?;
        let work_after_structure = build_work_units_used
            .checked_add(structure_work)
            .ok_or_else(|| arithmetic_error(pack_index, "icon XML work accounting overflowed"))?;
        let sources = sources
            .map_err(|error| projection_error(error, work_after_structure, pack_index, limits))?;
        let projection_work = sources.work_units;
        ensure_build_work(
            work_after_structure,
            projection_work,
            pack_index,
            limits,
            "icon XML projection exceeds the build work budget",
        )?;
        let planning_work_start = work_after_structure
            .checked_add(projection_work)
            .ok_or_else(|| arithmetic_error(pack_index, "icon XML work accounting overflowed"))?;
        let (mut edits, defs) = plan_rewrites(
            body,
            sources,
            pack_index,
            limits,
            XmlAdmissionUsage {
                retained_plan_bytes: retained_plan_bytes_used,
                build_work_units: planning_work_start,
            },
        )?;
        let sort_work = checked_sort_work(edits.len(), pack_index)?;
        let pre_sort_work = edits
            .len()
            .checked_add(defs.len())
            .and_then(|work| work.checked_add(sort_work))
            .ok_or_else(|| arithmetic_error(pack_index, "icon XML plan work overflowed"))?;
        ensure_build_work(
            planning_work_start,
            pre_sort_work,
            pack_index,
            limits,
            "icon XML rewrite planning exceeds the build work budget",
        )?;
        edits.sort_unstable_by(|left, right| {
            (left.start, left.end, left.id_index).cmp(&(right.start, right.end, right.id_index))
        });
        validate_edit_order(body, &edits, pack_index)?;
        let scoped_len = checked_scoped_len(body.len(), &edits, pack_index)?;
        let omitted_defs_scoped_len =
            checked_ranges_scoped_len(defs.iter().map(DefsRange::omission), &edits, pack_index)?;
        let defs_content_scoped_len =
            checked_ranges_scoped_len(defs.iter().map(DefsRange::content), &edits, pack_index)?;
        let retained_plan_bytes = checked_plan_bytes(edits.len(), defs.len(), pack_index)?;
        let plan_work = edits
            .len()
            .checked_add(defs.len())
            .and_then(|work| work.checked_add(sort_work))
            .ok_or_else(|| arithmetic_error(pack_index, "icon XML plan work overflowed"))?;

        Ok((
            Self {
                source: Arc::from(body),
                pack_index,
                element_count: stats.element_count,
                uses_xlink: stats.uses_xlink,
                edits: edits.into_boxed_slice(),
                defs: defs.into_boxed_slice(),
                scoped_len,
                omitted_defs_scoped_len,
                defs_content_scoped_len,
            },
            XmlAdmissionUsage {
                retained_plan_bytes,
                build_work_units: structure_work
                    .checked_add(projection_work)
                    .and_then(|work| work.checked_add(plan_work))
                    .ok_or_else(|| {
                        arithmetic_error(pack_index, "icon XML work accounting overflowed")
                    })?,
            },
        ))
    }

    pub fn source_len(&self) -> usize {
        self.source.len()
    }

    pub const fn element_count(&self) -> usize {
        self.element_count
    }

    pub const fn edit_count(&self) -> usize {
        self.edits.len()
    }

    pub const fn uses_xlink(&self) -> bool {
        self.uses_xlink
    }

    /// Returns the exact fragment bytes for any scope and the selected definition placement.
    /// The renderer accounts for its SVG and transform wrappers separately.
    pub fn rewritten_len(&self, defs: IconDefsPlacement) -> Result<usize, IconRegistryBuildError> {
        if matches!(defs, IconDefsPlacement::Inline) {
            return Ok(self.scoped_len);
        }
        self.scoped_len
            .checked_sub(self.omitted_defs_scoped_len)
            .and_then(|length| length.checked_add(self.defs_content_scoped_len))
            .and_then(|length| {
                (self.defs_content_scoped_len > 0)
                    .then_some(DEFS_OPEN.len() + DEFS_CLOSE.len())
                    .map_or(Some(length), |defs_wrapper| {
                        length.checked_add(defs_wrapper)
                    })
            })
            .ok_or_else(|| arithmetic_error(self.pack_index, "transformed icon size overflowed"))
    }

    /// Applies the admitted ID plan. The fragments remain untrusted XML.
    pub fn rewrite_ids(
        &self,
        scope: IconIdScope,
        defs: IconDefsPlacement,
    ) -> Result<UntrustedIconXml, IconRegistryBuildError> {
        match defs {
            IconDefsPlacement::Inline => self.rewrite_inline(scope),
            IconDefsPlacement::Hoisted => self.rewrite_hoisted(scope),
        }
    }

    fn rewrite_inline(
        &self,
        scope: IconIdScope,
    ) -> Result<UntrustedIconXml, IconRegistryBuildError> {
        let mut output = String::with_capacity(self.scoped_len);
        let scope_hash = scope.hash();
        let mut source_offset = 0usize;

        for edit in &self.edits {
            let range = edit.range();
            output.push_str(&self.source[source_offset..range.start]);
            write!(
                output,
                "{SCOPED_ID_PREFIX}{scope_hash:016x}{}",
                edit.id_index()
            )
            .map_err(|_| arithmetic_error(self.pack_index, "icon ID scoping failed"))?;
            source_offset = range.end;
        }
        output.push_str(&self.source[source_offset..]);

        if output.len() != self.scoped_len {
            return Err(arithmetic_error(
                self.pack_index,
                "scoped icon body length did not match its validated plan",
            ));
        }
        Ok(UntrustedIconXml {
            xml: output,
            defs_end: 0,
        })
    }

    fn rewrite_hoisted(
        &self,
        scope: IconIdScope,
    ) -> Result<UntrustedIconXml, IconRegistryBuildError> {
        let projected = self.rewritten_len(IconDefsPlacement::Hoisted)?;
        let scope_hash = scope.hash();
        let mut output = String::with_capacity(projected);

        if self.defs_content_scoped_len > 0 {
            output.push_str(DEFS_OPEN);
            let mut edit_index = 0usize;
            for defs in &self.defs {
                write_scoped_range(
                    &self.source,
                    &self.edits,
                    defs.content(),
                    scope_hash,
                    &mut edit_index,
                    &mut output,
                    self.pack_index,
                )?;
            }
            output.push_str(DEFS_CLOSE);
        }

        let defs_end = output.len();
        let mut source_offset = 0usize;
        let mut edit_index = 0usize;
        for defs in &self.defs {
            let omission = defs.omission();
            write_scoped_range(
                &self.source,
                &self.edits,
                source_offset..omission.start,
                scope_hash,
                &mut edit_index,
                &mut output,
                self.pack_index,
            )?;
            skip_edits_through(
                &self.edits,
                omission.clone(),
                &mut edit_index,
                self.pack_index,
            )?;
            source_offset = omission.end;
        }
        write_scoped_range(
            &self.source,
            &self.edits,
            source_offset..self.source.len(),
            scope_hash,
            &mut edit_index,
            &mut output,
            self.pack_index,
        )?;
        if output.len() != projected {
            return Err(arithmetic_error(
                self.pack_index,
                "transformed icon length did not match its validated XML plan",
            ));
        }
        Ok(UntrustedIconXml {
            xml: output,
            defs_end,
        })
    }
}

pub(super) fn parse_icon_body(
    body: String,
    pack_index: usize,
    limits: &IconRegistryBuildLimits,
    retained_plan_bytes_used: usize,
    build_work_units_used: usize,
) -> Result<(Arc<ParsedIconBody>, XmlAdmissionUsage), IconRegistryBuildError> {
    let (body, usage) = ParsedIconBody::parse_with_usage(
        &body,
        pack_index,
        limits,
        retained_plan_bytes_used,
        build_work_units_used,
    )?;
    Ok((Arc::new(body), usage))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IdEdit {
    start: u32,
    end: u32,
    id_index: u32,
}

impl IdEdit {
    fn new(
        range: Range<usize>,
        id_index: usize,
        pack_index: usize,
    ) -> Result<Self, IconRegistryBuildError> {
        Ok(Self {
            start: range
                .start
                .try_into()
                .map_err(|_| arithmetic_error(pack_index, "icon ID start offset overflowed"))?,
            end: range
                .end
                .try_into()
                .map_err(|_| arithmetic_error(pack_index, "icon ID end offset overflowed"))?,
            id_index: id_index
                .try_into()
                .map_err(|_| arithmetic_error(pack_index, "icon ID index overflowed"))?,
        })
    }

    fn range(self) -> Range<usize> {
        self.start as usize..self.end as usize
    }

    const fn id_index(self) -> usize {
        self.id_index as usize
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DefsRange {
    omission_start: u32,
    omission_end: u32,
    content_start: u32,
    content_end: u32,
}

impl DefsRange {
    fn new(
        omission: Range<usize>,
        content: Range<usize>,
        pack_index: usize,
    ) -> Result<Self, IconRegistryBuildError> {
        Ok(Self {
            omission_start: omission
                .start
                .try_into()
                .map_err(|_| arithmetic_error(pack_index, "icon defs start offset overflowed"))?,
            omission_end: omission
                .end
                .try_into()
                .map_err(|_| arithmetic_error(pack_index, "icon defs end offset overflowed"))?,
            content_start: content
                .start
                .try_into()
                .map_err(|_| arithmetic_error(pack_index, "icon defs content start overflowed"))?,
            content_end: content
                .end
                .try_into()
                .map_err(|_| arithmetic_error(pack_index, "icon defs content end overflowed"))?,
        })
    }

    fn omission(&self) -> Range<usize> {
        self.omission_start as usize..self.omission_end as usize
    }

    fn content(&self) -> Range<usize> {
        self.content_start as usize..self.content_end as usize
    }
}

fn plan_rewrites(
    body: &str,
    sources: RewriteSources<'_>,
    pack_index: usize,
    limits: &IconRegistryBuildLimits,
    prior_usage: XmlAdmissionUsage,
) -> Result<(Vec<IdEdit>, Vec<DefsRange>), IconRegistryBuildError> {
    let XmlAdmissionUsage {
        retained_plan_bytes: retained_plan_bytes_used,
        build_work_units: build_work_units_used,
    } = prior_usage;
    let defs = plan_defs_ranges(
        body,
        sources.defs.into_iter(),
        pack_index,
        limits,
        retained_plan_bytes_used,
    )?;
    let mut id_indexes = HashMap::<&str, usize>::new();
    let mut edits = Vec::new();

    for attribute in sources
        .attributes
        .iter()
        .filter(|attribute| attribute.kind == AttributeKind::Id)
    {
        let Some(value_range) =
            body_source_range(attribute.value_range.clone(), body.len(), pack_index)?
        else {
            continue;
        };
        let id = attribute.value.as_ref();
        let next_index = id_indexes.len();
        id_indexes
            .try_reserve(1)
            .map_err(|_| allocation_error(pack_index, "icon XML ID index allocation failed"))?;
        if id_indexes.insert(id, next_index).is_some() {
            return Err(invalid_xml_error(
                pack_index,
                "icon body contains duplicate unnamespaced id values",
            ));
        }
        let raw_value = body.get(value_range.clone()).ok_or_else(|| {
            invalid_xml_error(
                pack_index,
                "icon body contains an unmappable XML id attribute",
            )
        })?;
        let semantic = [SemanticEdit {
            range: 0..id.len(),
            id_index: next_index,
        }];
        let mapped = decoded_ranges_to_raw(raw_value, id, &semantic, DecodeMode::Attribute)
            .map_err(|error| {
                decode_map_error(
                    error,
                    pack_index,
                    "icon body contains an unmappable XML id attribute",
                )
            })?;
        push_id_edit(
            &mut edits,
            offset_range(value_range.start, mapped[0].clone(), pack_index)?,
            next_index,
            defs.len(),
            retained_plan_bytes_used,
            build_work_units_used,
            limits,
            pack_index,
        )?;
    }

    if !id_indexes.is_empty() {
        let mut smil_ids = None;
        for attribute in sources
            .attributes
            .iter()
            .filter(|attribute| attribute.kind != AttributeKind::Id)
        {
            let Some(value_range) =
                body_source_range(attribute.value_range.clone(), body.len(), pack_index)?
            else {
                continue;
            };
            let semantic_edits = attribute_reference_edits(
                attribute,
                &id_indexes,
                &mut smil_ids,
                edits.len(),
                limits.max_id_rewrite_edits_per_body,
                pack_index,
            )?;
            if semantic_edits.is_empty() {
                continue;
            }
            let raw_value = body.get(value_range.clone()).ok_or_else(|| {
                invalid_xml_error(
                    pack_index,
                    "icon body contains an unmappable XML ID reference",
                )
            })?;
            let mapped = decoded_ranges_to_raw(
                raw_value,
                &attribute.value,
                &semantic_edits,
                DecodeMode::Attribute,
            )
            .map_err(|error| {
                decode_map_error(
                    error,
                    pack_index,
                    "icon body contains an unmappable XML ID reference",
                )
            })?;
            for (semantic_edit, mapped) in semantic_edits.into_iter().zip(mapped) {
                push_id_edit(
                    &mut edits,
                    offset_range(value_range.start, mapped, pack_index)?,
                    semantic_edit.id_index,
                    defs.len(),
                    retained_plan_bytes_used,
                    build_work_units_used,
                    limits,
                    pack_index,
                )?;
            }
        }

        for (node_range, text) in sources.style_text {
            let Some(node_range) = body_source_range(node_range, body.len(), pack_index)? else {
                continue;
            };
            let (content_range, mode) = style_text_content_range(body, node_range, pack_index)?;
            let raw_text = &body[content_range.clone()];
            let semantic_edits = url_reference_edits(
                &text,
                &id_indexes,
                edits.len(),
                limits.max_id_rewrite_edits_per_body,
                pack_index,
            )?;
            let mapped =
                decoded_ranges_to_raw(raw_text, &text, &semantic_edits, mode).map_err(|error| {
                    decode_map_error(
                        error,
                        pack_index,
                        "icon body contains unmappable SVG style text",
                    )
                })?;
            for (semantic_edit, mapped) in semantic_edits.into_iter().zip(mapped) {
                push_id_edit(
                    &mut edits,
                    offset_range(content_range.start, mapped, pack_index)?,
                    semantic_edit.id_index,
                    defs.len(),
                    retained_plan_bytes_used,
                    build_work_units_used,
                    limits,
                    pack_index,
                )?;
            }
        }
    }

    Ok((edits, defs))
}

fn validate_edit_order(
    body: &str,
    edits: &[IdEdit],
    pack_index: usize,
) -> Result<(), IconRegistryBuildError> {
    let mut previous_end = 0usize;
    for edit in edits {
        let range = edit.range();
        if range.start < previous_end
            || range.end > body.len()
            || range.start > range.end
            || !body.is_char_boundary(range.start)
            || !body.is_char_boundary(range.end)
        {
            return Err(invalid_xml_error(
                pack_index,
                "icon body produced an invalid overlapping ID rewrite plan",
            ));
        }
        previous_end = range.end;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn push_id_edit(
    edits: &mut Vec<IdEdit>,
    range: Range<usize>,
    id_index: usize,
    defs_count: usize,
    retained_plan_bytes_used: usize,
    build_work_units_used: usize,
    limits: &IconRegistryBuildLimits,
    pack_index: usize,
) -> Result<(), IconRegistryBuildError> {
    let next_count = edits
        .len()
        .checked_add(1)
        .ok_or_else(|| arithmetic_error(pack_index, "icon ID edit count overflowed"))?;
    if next_count > limits.max_id_rewrite_edits_per_body {
        return Err(limit_error(
            pack_index,
            IconRegistryResourceLimitId::MaxIdRewriteEditsPerBody,
            next_count,
            limits.max_id_rewrite_edits_per_body,
            "icon body exceeds the ID rewrite edit limit",
        ));
    }
    ensure_retained_plan_bytes(
        retained_plan_bytes_used,
        next_count,
        defs_count,
        pack_index,
        limits,
    )?;
    ensure_build_work(
        build_work_units_used,
        next_count
            .checked_add(defs_count)
            .ok_or_else(|| arithmetic_error(pack_index, "icon XML plan work overflowed"))?,
        pack_index,
        limits,
        "icon XML rewrite planning exceeds the build work budget",
    )?;
    edits
        .try_reserve(1)
        .map_err(|_| allocation_error(pack_index, "icon ID rewrite plan allocation failed"))?;
    edits.push(IdEdit::new(range, id_index, pack_index)?);
    Ok(())
}

fn plan_defs_ranges(
    body: &str,
    ranges: impl Iterator<Item = Range<usize>>,
    pack_index: usize,
    limits: &IconRegistryBuildLimits,
    retained_plan_bytes_used: usize,
) -> Result<Vec<DefsRange>, IconRegistryBuildError> {
    let mut source_ranges = Vec::<(Range<usize>, Range<usize>)>::new();
    for range in ranges {
        let Some(full) = body_source_range(range, body.len(), pack_index)? else {
            continue;
        };
        let content = defs_content_range(body, full.clone(), pack_index)?;
        let next_count = source_ranges
            .len()
            .checked_add(1)
            .ok_or_else(|| arithmetic_error(pack_index, "icon defs count overflowed"))?;
        ensure_retained_plan_bytes(retained_plan_bytes_used, 0, next_count, pack_index, limits)?;
        source_ranges.try_reserve(1).map_err(|_| {
            allocation_error(pack_index, "icon defs extraction plan allocation failed")
        })?;
        source_ranges.push((full, trim_whitespace_range(body, content)));
    }

    let mut defs = Vec::new();
    defs.try_reserve(source_ranges.len())
        .map_err(|_| allocation_error(pack_index, "icon defs extraction plan allocation failed"))?;
    for (index, (full, content)) in source_ranges.iter().enumerate() {
        let lower_bound = defs
            .last()
            .map_or(0, |previous: &DefsRange| previous.omission().end);
        let upper_bound = source_ranges
            .get(index + 1)
            .map_or(body.len(), |(next, _)| next.start);
        let omission = expand_whitespace_range(body, full.clone(), lower_bound, upper_bound);
        if defs
            .last()
            .is_some_and(|previous: &DefsRange| previous.omission().end > omission.start)
        {
            return Err(invalid_xml_error(
                pack_index,
                "icon defs extraction ranges overlap",
            ));
        }
        defs.push(DefsRange::new(omission, content.clone(), pack_index)?);
    }

    Ok(defs)
}

fn defs_content_range(
    body: &str,
    full: Range<usize>,
    pack_index: usize,
) -> Result<Range<usize>, IconRegistryBuildError> {
    let raw = &body[full.clone()];
    let opening_end = xml_opening_tag_end(raw)
        .ok_or_else(|| invalid_xml_error(pack_index, "icon defs opening tag is not readable"))?;
    let opening = &raw[..opening_end];
    if opening
        .trim_end_matches(char::is_whitespace)
        .ends_with("/>")
    {
        let point = full
            .start
            .checked_add(opening_end)
            .ok_or_else(|| arithmetic_error(pack_index, "icon defs range overflowed"))?;
        return Ok(point..point);
    }
    let closing_start = raw
        .rfind("</")
        .ok_or_else(|| invalid_xml_error(pack_index, "icon defs closing tag is not readable"))?;
    let start = full
        .start
        .checked_add(opening_end)
        .ok_or_else(|| arithmetic_error(pack_index, "icon defs content range overflowed"))?;
    let end = full
        .start
        .checked_add(closing_start)
        .ok_or_else(|| arithmetic_error(pack_index, "icon defs content range overflowed"))?;
    if start > end {
        return Err(invalid_xml_error(
            pack_index,
            "icon defs content range is invalid",
        ));
    }
    Ok(start..end)
}

fn xml_opening_tag_end(raw: &str) -> Option<usize> {
    let mut quote = None;
    for (index, byte) in raw.bytes().enumerate() {
        match (quote, byte) {
            (Some(expected), actual) if expected == actual => quote = None,
            (Some(_), _) => {}
            (None, b'\'' | b'"') => quote = Some(byte),
            (None, b'>') => return index.checked_add(1),
            (None, _) => {}
        }
    }
    None
}

fn trim_whitespace_range(body: &str, mut range: Range<usize>) -> Range<usize> {
    while range.start < range.end {
        let Some(character) = body[range.start..range.end].chars().next() else {
            break;
        };
        if !character.is_whitespace() {
            break;
        }
        range.start += character.len_utf8();
    }
    while range.start < range.end {
        let Some(character) = body[range.start..range.end].chars().next_back() else {
            break;
        };
        if !character.is_whitespace() {
            break;
        }
        range.end -= character.len_utf8();
    }
    range
}

fn expand_whitespace_range(
    body: &str,
    mut range: Range<usize>,
    lower_bound: usize,
    upper_bound: usize,
) -> Range<usize> {
    while range.start > lower_bound {
        let Some(character) = body[lower_bound..range.start].chars().next_back() else {
            break;
        };
        if !character.is_whitespace() {
            break;
        }
        range.start -= character.len_utf8();
    }
    while range.end < upper_bound {
        let Some(character) = body[range.end..upper_bound].chars().next() else {
            break;
        };
        if !character.is_whitespace() {
            break;
        }
        range.end += character.len_utf8();
    }
    range
}

fn body_source_range(
    document_range: Range<usize>,
    body_len: usize,
    pack_index: usize,
) -> Result<Option<Range<usize>>, IconRegistryBuildError> {
    let body_start = WRAPPER_PREFIX.len();
    let body_end = body_start
        .checked_add(body_len)
        .ok_or_else(|| arithmetic_error(pack_index, "icon body source range overflowed"))?;
    if document_range.end <= body_start || document_range.start >= body_end {
        return Ok(None);
    }
    if document_range.start < body_start || document_range.end > body_end {
        return Err(invalid_xml_error(
            pack_index,
            "icon XML node crosses the fragment wrapper boundary",
        ));
    }
    Ok(Some(
        document_range.start - body_start..document_range.end - body_start,
    ))
}

fn style_text_content_range(
    body: &str,
    node_range: Range<usize>,
    pack_index: usize,
) -> Result<(Range<usize>, DecodeMode), IconRegistryBuildError> {
    let raw = &body[node_range.clone()];
    if raw.starts_with("<![CDATA[") {
        if !raw.ends_with("]]>") {
            return Err(invalid_xml_error(
                pack_index,
                "icon body contains malformed SVG style CDATA",
            ));
        }
        let start = node_range
            .start
            .checked_add(9)
            .ok_or_else(|| arithmetic_error(pack_index, "style CDATA range overflowed"))?;
        let end = node_range.end.checked_sub(3).ok_or_else(|| {
            invalid_xml_error(pack_index, "icon body contains malformed SVG style CDATA")
        })?;
        Ok((start..end, DecodeMode::CData))
    } else {
        Ok((node_range, DecodeMode::Text))
    }
}

#[derive(Debug)]
struct SemanticEdit {
    range: Range<usize>,
    id_index: usize,
}

fn attribute_reference_edits<'id>(
    attribute: &RewriteAttribute<'_>,
    id_indexes: &HashMap<&'id str, usize>,
    smil_ids: &mut Option<SmilIdIndex<'id>>,
    base_count: usize,
    maximum: usize,
    pack_index: usize,
) -> Result<Vec<SemanticEdit>, IconRegistryBuildError> {
    let value = &attribute.value;
    match attribute.kind {
        AttributeKind::Fragment => {
            fragment_reference_edits(value, id_indexes, base_count, maximum, pack_index)
        }
        AttributeKind::Smil => {
            let prefixes = match smil_ids {
                Some(prefixes) => prefixes,
                None => smil_ids.insert(SmilIdIndex::new(id_indexes, pack_index)?),
            };
            smil_reference_edits(value, prefixes, base_count, maximum, pack_index)
        }
        AttributeKind::IdRefList => {
            idref_list_edits(value, id_indexes, base_count, maximum, pack_index)
        }
        AttributeKind::CssUrl => {
            url_reference_edits(value, id_indexes, base_count, maximum, pack_index)
        }
        AttributeKind::Id => Ok(Vec::new()),
    }
}

fn fragment_reference_edits(
    value: &str,
    id_indexes: &HashMap<&str, usize>,
    base_count: usize,
    maximum: usize,
    pack_index: usize,
) -> Result<Vec<SemanticEdit>, IconRegistryBuildError> {
    let Some(fragment) = value.trim_ascii_start().strip_prefix('#') else {
        return Ok(Vec::new());
    };
    let Some((id, &id_index)) = id_indexes
        .get_key_value(fragment)
        .or_else(|| id_indexes.get_key_value(fragment.trim_ascii_end()))
    else {
        return Ok(Vec::new());
    };
    let id_start = value.len() - fragment.len();
    let mut edits = Vec::new();
    push_semantic_edit(
        &mut edits,
        SemanticEdit {
            range: id_start..id_start + id.len(),
            id_index,
        },
        base_count,
        maximum,
        pack_index,
    )?;
    Ok(edits)
}

fn idref_list_edits(
    value: &str,
    id_indexes: &HashMap<&str, usize>,
    base_count: usize,
    maximum: usize,
    pack_index: usize,
) -> Result<Vec<SemanticEdit>, IconRegistryBuildError> {
    let mut edits = Vec::new();
    let mut token_start = None;
    for (index, character) in value
        .char_indices()
        .chain(std::iter::once((value.len(), ' ')))
    {
        if character.is_ascii_whitespace() {
            if let Some(start) = token_start.take()
                && let Some(&id_index) = id_indexes.get(&value[start..index])
            {
                push_semantic_edit(
                    &mut edits,
                    SemanticEdit {
                        range: start..index,
                        id_index,
                    },
                    base_count,
                    maximum,
                    pack_index,
                )?;
            }
        } else if token_start.is_none() {
            token_start = Some(index);
        }
    }
    Ok(edits)
}

struct SmilIdIndex<'id> {
    nodes: Vec<SmilIdNode<'id>>,
}

#[derive(Clone, Copy, Default)]
struct SmilIdNode<'id> {
    label: &'id [u8],
    id_index: Option<usize>,
    first_child: Option<usize>,
    next_sibling: Option<usize>,
}

impl<'id> SmilIdIndex<'id> {
    fn new(
        id_indexes: &HashMap<&'id str, usize>,
        pack_index: usize,
    ) -> Result<Self, IconRegistryBuildError> {
        let mut index = Self { nodes: Vec::new() };
        index.push_node(SmilIdNode::default(), pack_index)?;
        for (&id, &id_index) in id_indexes {
            index.insert(id.as_bytes(), id_index, pack_index)?;
        }
        Ok(index)
    }

    fn push_node(
        &mut self,
        node: SmilIdNode<'id>,
        pack_index: usize,
    ) -> Result<usize, IconRegistryBuildError> {
        let index = self.nodes.len();
        self.nodes
            .try_reserve(1)
            .map_err(|_| allocation_error(pack_index, "icon SMIL ID index allocation failed"))?;
        self.nodes.push(node);
        Ok(index)
    }

    fn child(&self, parent: usize, first_byte: u8) -> Option<usize> {
        let mut child = self.nodes[parent].first_child;
        while let Some(index) = child {
            let node = &self.nodes[index];
            if node.label.first() == Some(&first_byte) {
                return Some(index);
            }
            child = node.next_sibling;
        }
        None
    }

    fn insert(
        &mut self,
        mut remaining: &'id [u8],
        id_index: usize,
        pack_index: usize,
    ) -> Result<(), IconRegistryBuildError> {
        let mut parent = 0;
        while let Some(&first_byte) = remaining.first() {
            let Some(child) = self.child(parent, first_byte) else {
                let index = self.push_node(
                    SmilIdNode {
                        label: remaining,
                        id_index: Some(id_index),
                        first_child: None,
                        next_sibling: self.nodes[parent].first_child,
                    },
                    pack_index,
                )?;
                self.nodes[parent].first_child = Some(index);
                return Ok(());
            };
            let node = self.nodes[child];
            let common = node
                .label
                .iter()
                .zip(remaining)
                .take_while(|(left, right)| left == right)
                .count();
            if common < node.label.len() {
                let tail = self.push_node(
                    SmilIdNode {
                        label: &node.label[common..],
                        next_sibling: None,
                        ..node
                    },
                    pack_index,
                )?;
                self.nodes[child] = SmilIdNode {
                    label: &node.label[..common],
                    id_index: None,
                    first_child: Some(tail),
                    next_sibling: node.next_sibling,
                };
            }
            parent = child;
            remaining = &remaining[common..];
        }
        self.nodes[parent].id_index = Some(id_index);
        Ok(())
    }

    fn longest_timing_prefix(&self, timing: &str) -> Option<(usize, usize)> {
        let mut remaining = timing.as_bytes();
        let mut node = 0;
        let mut selected = None;
        loop {
            if let [b'.', event, ..] = remaining
                && event.is_ascii_alphabetic()
                && let Some(id_index) = self.nodes[node].id_index
            {
                selected = Some((timing.len() - remaining.len(), id_index));
            }
            let Some(child) = remaining.first().and_then(|&byte| self.child(node, byte)) else {
                return selected;
            };
            let Some(suffix) = remaining.strip_prefix(self.nodes[child].label) else {
                return selected;
            };
            remaining = suffix;
            node = child;
        }
    }
}

fn smil_reference_edits(
    value: &str,
    prefixes: &SmilIdIndex<'_>,
    base_count: usize,
    maximum: usize,
    pack_index: usize,
) -> Result<Vec<SemanticEdit>, IconRegistryBuildError> {
    let mut edits = Vec::new();
    let mut segment_start = 0usize;
    for segment in value.split_inclusive(';') {
        let content = segment.strip_suffix(';').unwrap_or(segment);
        let leading = content.len() - content.trim_start_matches(char::is_whitespace).len();
        let timing = &content[leading..];
        if let Some((id_len, id_index)) = prefixes.longest_timing_prefix(timing) {
            let start = segment_start + leading;
            push_semantic_edit(
                &mut edits,
                SemanticEdit {
                    range: start..start + id_len,
                    id_index,
                },
                base_count,
                maximum,
                pack_index,
            )?;
        }
        segment_start += segment.len();
    }
    Ok(edits)
}

fn url_reference_edits(
    value: &str,
    id_indexes: &HashMap<&str, usize>,
    base_count: usize,
    maximum: usize,
    pack_index: usize,
) -> Result<Vec<SemanticEdit>, IconRegistryBuildError> {
    let bytes = value.as_bytes();
    let mut edits = Vec::new();
    let mut scan = 0usize;

    while scan + 4 <= bytes.len() {
        let Some(relative) = bytes[scan..]
            .windows(4)
            .position(|window| window.eq_ignore_ascii_case(b"url("))
        else {
            break;
        };
        let function_start = scan + relative;
        let mut cursor = function_start + 4;
        while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
            cursor += 1;
        }
        let quote = match bytes.get(cursor) {
            Some(b'\'' | b'"') => {
                let quote = bytes[cursor];
                cursor += 1;
                Some(quote)
            }
            _ => None,
        };
        if bytes.get(cursor) != Some(&b'#') {
            scan = function_start + 4;
            continue;
        }

        let id_start = cursor + 1;
        let Some((id_end, function_end)) = url_reference_end(bytes, id_start, quote) else {
            if quote.is_none() {
                break;
            }
            scan = function_start + 4;
            continue;
        };
        if let Some(&id_index) = id_indexes.get(&value[id_start..id_end]) {
            push_semantic_edit(
                &mut edits,
                SemanticEdit {
                    range: id_start..id_end,
                    id_index,
                },
                base_count,
                maximum,
                pack_index,
            )?;
        }
        scan = function_end;
    }

    Ok(edits)
}

fn push_semantic_edit(
    edits: &mut Vec<SemanticEdit>,
    edit: SemanticEdit,
    base_count: usize,
    maximum: usize,
    pack_index: usize,
) -> Result<(), IconRegistryBuildError> {
    let actual = base_count
        .checked_add(edits.len())
        .and_then(|count| count.checked_add(1))
        .ok_or_else(|| arithmetic_error(pack_index, "semantic ID edit count overflowed"))?;
    if actual > maximum {
        return Err(limit_error(
            pack_index,
            IconRegistryResourceLimitId::MaxIdRewriteEditsPerBody,
            actual,
            maximum,
            "icon body exceeds the ID rewrite edit limit",
        ));
    }
    edits
        .try_reserve(1)
        .map_err(|_| allocation_error(pack_index, "semantic ID edit allocation failed"))?;
    edits.push(edit);
    Ok(())
}

fn url_reference_end(bytes: &[u8], id_start: usize, quote: Option<u8>) -> Option<(usize, usize)> {
    if let Some(quote) = quote {
        let relative_end = bytes[id_start..].iter().position(|byte| *byte == quote)?;
        let id_end = id_start + relative_end;
        let mut cursor = id_end + 1;
        while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
            cursor += 1;
        }
        (bytes.get(cursor) == Some(&b')')).then_some((id_end, cursor + 1))
    } else {
        let relative_end = bytes[id_start..].iter().position(|byte| *byte == b')')?;
        let function_end = id_start + relative_end + 1;
        let mut id_end = function_end - 1;
        while id_end > id_start && bytes[id_end - 1].is_ascii_whitespace() {
            id_end -= 1;
        }
        Some((id_end, function_end))
    }
}

#[derive(Debug, Clone, Copy)]
enum DecodeMode {
    Attribute,
    Text,
    CData,
}

#[derive(Debug, Clone, Copy)]
enum DecodeMapError {
    InvalidMapping,
    AllocationFailed,
}

fn decoded_ranges_to_raw(
    raw: &str,
    decoded: &str,
    targets: &[SemanticEdit],
    mode: DecodeMode,
) -> Result<Vec<Range<usize>>, DecodeMapError> {
    let mut previous_end = 0usize;
    for target in targets {
        if target.range.start < previous_end
            || target.range.start > target.range.end
            || target.range.end > decoded.len()
            || !decoded.is_char_boundary(target.range.start)
            || !decoded.is_char_boundary(target.range.end)
        {
            return Err(DecodeMapError::InvalidMapping);
        }
        previous_end = target.range.end;
    }
    if raw == decoded {
        let mut mapped = Vec::new();
        mapped
            .try_reserve(targets.len())
            .map_err(|_| DecodeMapError::AllocationFailed)?;
        mapped.extend(targets.iter().map(|target| target.range.clone()));
        return Ok(mapped);
    }

    let mut raw_cursor = 0usize;
    let mut decoded_cursor = 0usize;
    let mut target_index = 0usize;
    let mut raw_start = None;
    let mut mapped = Vec::new();
    mapped
        .try_reserve(targets.len())
        .map_err(|_| DecodeMapError::AllocationFailed)?;

    let record_boundaries = |decoded_cursor: usize,
                             raw_cursor: usize,
                             target_index: &mut usize,
                             raw_start: &mut Option<usize>,
                             mapped: &mut Vec<Range<usize>>|
     -> Option<()> {
        loop {
            let Some(target) = targets.get(*target_index) else {
                return Some(());
            };
            if raw_start.is_none() {
                if target.range.start != decoded_cursor {
                    return Some(());
                }
                *raw_start = Some(raw_cursor);
            }
            if target.range.end != decoded_cursor {
                return Some(());
            }
            mapped.push(raw_start.take()?..raw_cursor);
            *target_index += 1;
        }
    };

    record_boundaries(
        decoded_cursor,
        raw_cursor,
        &mut target_index,
        &mut raw_start,
        &mut mapped,
    )
    .ok_or(DecodeMapError::InvalidMapping)?;

    while raw_cursor < raw.len() {
        let (character, chunk_end) =
            next_decoded_char(raw, raw_cursor, mode).ok_or(DecodeMapError::InvalidMapping)?;
        let mut encoded = [0u8; 4];
        let produced = character.encode_utf8(&mut encoded);
        let decoded_end = decoded_cursor
            .checked_add(produced.len())
            .ok_or(DecodeMapError::InvalidMapping)?;
        if decoded
            .get(decoded_cursor..decoded_end)
            .ok_or(DecodeMapError::InvalidMapping)?
            != produced
        {
            return Err(DecodeMapError::InvalidMapping);
        }
        raw_cursor = chunk_end;
        decoded_cursor = decoded_end;
        record_boundaries(
            decoded_cursor,
            raw_cursor,
            &mut target_index,
            &mut raw_start,
            &mut mapped,
        )
        .ok_or(DecodeMapError::InvalidMapping)?;
    }

    if decoded_cursor != decoded.len() || target_index != targets.len() || raw_start.is_some() {
        return Err(DecodeMapError::InvalidMapping);
    }
    Ok(mapped)
}

fn decode_map_error(
    error: DecodeMapError,
    pack_index: usize,
    invalid_message: &'static str,
) -> IconRegistryBuildError {
    match error {
        DecodeMapError::InvalidMapping => invalid_xml_error(pack_index, invalid_message),
        DecodeMapError::AllocationFailed => {
            allocation_error(pack_index, "decoded XML range-map allocation failed")
        }
    }
}

fn next_decoded_char(raw: &str, offset: usize, mode: DecodeMode) -> Option<(char, usize)> {
    let remaining = raw.get(offset..)?;
    if !matches!(mode, DecodeMode::CData) && remaining.starts_with('&') {
        return decode_xml_reference(raw, offset);
    }
    if remaining.starts_with("\r\n") {
        return Some((
            match mode {
                DecodeMode::Attribute => ' ',
                DecodeMode::Text | DecodeMode::CData => '\n',
            },
            offset + 2,
        ));
    }

    let character = remaining.chars().next()?;
    let decoded = match (mode, character) {
        (DecodeMode::Attribute, '\r' | '\n' | '\t') => ' ',
        (DecodeMode::Text | DecodeMode::CData, '\r') => '\n',
        _ => character,
    };
    Some((decoded, offset + character.len_utf8()))
}

fn decode_xml_reference(raw: &str, ampersand: usize) -> Option<(char, usize)> {
    let content_start = ampersand.checked_add(1)?;
    let relative_end = raw.get(content_start..)?.find(';')?;
    let content_end = content_start.checked_add(relative_end)?;
    let entity = raw.get(content_start..content_end)?;
    let character = match entity {
        "amp" => '&',
        "apos" => '\'',
        "gt" => '>',
        "lt" => '<',
        "quot" => '"',
        _ if entity.starts_with("#x") => u32::from_str_radix(&entity[2..], 16)
            .ok()
            .and_then(char::from_u32)?,
        _ if entity.starts_with('#') => entity[1..].parse::<u32>().ok().and_then(char::from_u32)?,
        _ => return None,
    };
    if !crate::xml_chars::is_xml_1_0_char(character) {
        return None;
    }
    Some((character, content_end.checked_add(1)?))
}

fn offset_range(
    base: usize,
    range: Range<usize>,
    pack_index: usize,
) -> Result<Range<usize>, IconRegistryBuildError> {
    let start = base
        .checked_add(range.start)
        .ok_or_else(|| arithmetic_error(pack_index, "icon ID source range overflowed"))?;
    let end = base
        .checked_add(range.end)
        .ok_or_else(|| arithmetic_error(pack_index, "icon ID source range overflowed"))?;
    Ok(start..end)
}

fn checked_scoped_len(
    source_len: usize,
    edits: &[IdEdit],
    pack_index: usize,
) -> Result<usize, IconRegistryBuildError> {
    let mut length = source_len;
    for edit in edits {
        let range = edit.range();
        length = length
            .checked_sub(range.len())
            .and_then(|value| value.checked_add(scoped_id_len(edit.id_index())))
            .ok_or_else(|| arithmetic_error(pack_index, "scoped icon body length overflowed"))?;
    }
    Ok(length)
}

fn checked_ranges_scoped_len(
    ranges: impl Iterator<Item = Range<usize>>,
    edits: &[IdEdit],
    pack_index: usize,
) -> Result<usize, IconRegistryBuildError> {
    let mut total = 0usize;
    for range in ranges {
        total = total
            .checked_add(scoped_range_len(range, edits, pack_index)?)
            .ok_or_else(|| arithmetic_error(pack_index, "scoped XML range length overflowed"))?;
    }
    Ok(total)
}

fn scoped_range_len(
    range: Range<usize>,
    edits: &[IdEdit],
    pack_index: usize,
) -> Result<usize, IconRegistryBuildError> {
    let mut length = range.len();
    for edit in edits {
        let edit_range = edit.range();
        if edit_range.end <= range.start {
            continue;
        }
        if edit_range.start >= range.end {
            break;
        }
        if edit_range.start < range.start || edit_range.end > range.end {
            return Err(invalid_xml_error(
                pack_index,
                "icon XML plan splits an ID rewrite range",
            ));
        }
        length = length
            .checked_sub(edit_range.len())
            .and_then(|value| value.checked_add(scoped_id_len(edit.id_index())))
            .ok_or_else(|| arithmetic_error(pack_index, "scoped XML range length overflowed"))?;
    }
    Ok(length)
}

fn checked_plan_bytes(
    edits: usize,
    defs: usize,
    pack_index: usize,
) -> Result<usize, IconRegistryBuildError> {
    edits
        .checked_mul(size_of::<IdEdit>())
        .and_then(|bytes| {
            defs.checked_mul(size_of::<DefsRange>())
                .and_then(|defs_bytes| bytes.checked_add(defs_bytes))
        })
        .ok_or_else(|| arithmetic_error(pack_index, "retained XML plan size overflowed"))
}

fn ensure_retained_plan_bytes(
    retained_plan_bytes_used: usize,
    edits: usize,
    defs: usize,
    pack_index: usize,
    limits: &IconRegistryBuildLimits,
) -> Result<(), IconRegistryBuildError> {
    let plan_bytes = checked_plan_bytes(edits, defs, pack_index)?;
    let actual = retained_plan_bytes_used
        .checked_add(plan_bytes)
        .ok_or_else(|| arithmetic_error(pack_index, "retained XML plan accounting overflowed"))?;
    if actual > limits.max_retained_xml_plan_bytes {
        return Err(limit_error(
            pack_index,
            IconRegistryResourceLimitId::MaxRetainedXmlPlanBytes,
            actual,
            limits.max_retained_xml_plan_bytes,
            "retained XML rewrite plans exceed the registry byte budget",
        ));
    }
    Ok(())
}

fn ensure_build_work(
    build_work_units_used: usize,
    additional: usize,
    pack_index: usize,
    limits: &IconRegistryBuildLimits,
    message: &'static str,
) -> Result<(), IconRegistryBuildError> {
    let actual = build_work_units_used
        .checked_add(additional)
        .ok_or_else(|| arithmetic_error(pack_index, "icon XML work accounting overflowed"))?;
    if actual > limits.max_build_work_units {
        return Err(limit_error(
            pack_index,
            IconRegistryResourceLimitId::MaxBuildWorkUnits,
            actual,
            limits.max_build_work_units,
            message,
        ));
    }
    Ok(())
}

fn projection_error(
    error: ProjectionError,
    work_after_structure: usize,
    pack_index: usize,
    limits: &IconRegistryBuildLimits,
) -> IconRegistryBuildError {
    match error {
        ProjectionError::InvalidXml => invalid_xml_error(
            pack_index,
            "icon body could not be represented as strict XML",
        ),
        ProjectionError::AllocationFailed => {
            allocation_error(pack_index, "icon XML projection allocation failed")
        }
        ProjectionError::WorkOverflow => {
            arithmetic_error(pack_index, "icon XML work accounting overflowed")
        }
        ProjectionError::WorkLimit(attempted) => {
            let Some(actual) = work_after_structure.checked_add(attempted) else {
                return arithmetic_error(pack_index, "icon XML work accounting overflowed");
            };
            limit_error(
                pack_index,
                IconRegistryResourceLimitId::MaxBuildWorkUnits,
                actual,
                limits.max_build_work_units,
                "icon XML projection exceeds the build work budget",
            )
        }
    }
}

fn checked_sort_work(count: usize, pack_index: usize) -> Result<usize, IconRegistryBuildError> {
    if count < 2 {
        return Ok(0);
    }
    let levels = usize::BITS as usize - (count - 1).leading_zeros() as usize;
    count
        .checked_mul(levels)
        .ok_or_else(|| arithmetic_error(pack_index, "icon XML sort work overflowed"))
}

#[allow(clippy::too_many_arguments)]
fn write_scoped_range(
    source: &str,
    edits: &[IdEdit],
    range: Range<usize>,
    scope_hash: u64,
    edit_index: &mut usize,
    output: &mut String,
    pack_index: usize,
) -> Result<(), IconRegistryBuildError> {
    while edits
        .get(*edit_index)
        .is_some_and(|edit| edit.range().end <= range.start)
    {
        *edit_index += 1;
    }

    let mut source_offset = range.start;
    while let Some(edit) = edits.get(*edit_index) {
        let edit_range = edit.range();
        if edit_range.start >= range.end {
            break;
        }
        if edit_range.start < range.start || edit_range.end > range.end {
            return Err(invalid_xml_error(
                pack_index,
                "icon XML plan splits an ID rewrite range",
            ));
        }
        output.push_str(&source[source_offset..edit_range.start]);
        write!(
            output,
            "{SCOPED_ID_PREFIX}{scope_hash:016x}{}",
            edit.id_index()
        )
        .map_err(|_| arithmetic_error(pack_index, "icon ID scoping failed"))?;
        source_offset = edit_range.end;
        *edit_index += 1;
    }
    output.push_str(&source[source_offset..range.end]);
    Ok(())
}

fn skip_edits_through(
    edits: &[IdEdit],
    omission: Range<usize>,
    edit_index: &mut usize,
    pack_index: usize,
) -> Result<(), IconRegistryBuildError> {
    while let Some(edit) = edits.get(*edit_index) {
        let range = edit.range();
        if range.start >= omission.end {
            break;
        }
        if range.start < omission.start || range.end > omission.end {
            return Err(invalid_xml_error(
                pack_index,
                "icon defs omission splits an ID rewrite range",
            ));
        }
        *edit_index += 1;
    }
    Ok(())
}

fn scoped_id_len(index: usize) -> usize {
    SCOPED_ID_PREFIX.len() + SCOPED_ID_HASH_HEX_LEN + decimal_digits(index)
}

fn decimal_digits(mut value: usize) -> usize {
    let mut digits = 1usize;
    while value >= 10 {
        value /= 10;
        digits += 1;
    }
    digits
}

fn invalid_xml_error(pack_index: usize, message: &'static str) -> IconRegistryBuildError {
    IconRegistryBuildError::new(
        IconRegistryBuildErrorKind::InvalidXml,
        Some(pack_index),
        message,
    )
}

fn arithmetic_error(pack_index: usize, message: &'static str) -> IconRegistryBuildError {
    IconRegistryBuildError::new(
        IconRegistryBuildErrorKind::ArithmeticOverflow,
        Some(pack_index),
        message,
    )
}

fn allocation_error(pack_index: usize, message: &'static str) -> IconRegistryBuildError {
    IconRegistryBuildError::new(
        IconRegistryBuildErrorKind::AllocationFailed,
        Some(pack_index),
        message,
    )
}

fn limit_error(
    pack_index: usize,
    limit: IconRegistryResourceLimitId,
    actual: usize,
    maximum: usize,
    message: &'static str,
) -> IconRegistryBuildError {
    IconRegistryBuildError::new(
        IconRegistryBuildErrorKind::ResourceLimitExceeded,
        Some(pack_index),
        message,
    )
    .with_limit(limit, actual, maximum)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml_namespace::XLINK_NAMESPACE;

    fn scope(value: &str) -> IconIdScope {
        super::super::icon_id_scope_for_test(value)
    }

    fn parse(body: &str) -> Result<ParsedIconBody, IconRegistryBuildError> {
        ParsedIconBody::parse(body, 7, &IconRegistryBuildLimits::fixed())
    }

    fn rewrite_inline(body: &ParsedIconBody, name: &str) -> UntrustedIconXml {
        body.rewrite_ids(scope(name), IconDefsPlacement::Inline)
            .expect("scope succeeds")
    }

    fn scoped_id(scope: &str, index: usize) -> String {
        format!(
            "{SCOPED_ID_PREFIX}{:016x}{index}",
            self::scope(scope).hash()
        )
    }

    #[test]
    fn scoping_is_deterministic_and_scope_specific() {
        let body = parse(
            r##"<defs><clipPath id="clip"><path/></clipPath></defs><path clip-path="url(#clip)"/>"##,
        )
        .expect("valid icon body");

        let first = rewrite_inline(&body, "diagram-a");
        let repeated = rewrite_inline(&body, "diagram-a");
        let other = rewrite_inline(&body, "diagram-b");
        let (defs, content) = first.untrusted_xml_parts();

        assert!(defs.is_empty());
        assert_eq!((defs, content), repeated.untrusted_xml_parts());
        assert_ne!((defs, content), other.untrusted_xml_parts());
        assert_eq!(
            content.len(),
            body.rewritten_len(IconDefsPlacement::Inline).unwrap()
        );
        assert_eq!(body.element_count(), 4);
        assert_eq!(body.edit_count(), 2);
    }

    #[test]
    fn hoisted_defs_are_separate_from_untrusted_body_content() {
        let body = parse(concat!(
            "<!-- <defs>not-an-element</defs> -->",
            "<defs><linearGradient id=\"paint\"/></defs>",
            "<path fill=\"url(#paint)\"/>"
        ))
        .expect("valid icon body");
        let transformed = body
            .rewrite_ids(scope("diagram-a"), IconDefsPlacement::Hoisted)
            .expect("XML-planned definitions can be hoisted");
        let paint = scoped_id("diagram-a", 0);
        let (defs, content) = transformed.untrusted_xml_parts();

        assert_eq!(
            defs.len() + content.len(),
            body.rewritten_len(IconDefsPlacement::Hoisted).unwrap()
        );
        assert_eq!(
            defs,
            format!("<defs><linearGradient id=\"{paint}\"/></defs>")
        );
        assert_eq!(
            content,
            format!("<!-- <defs>not-an-element</defs> --><path fill=\"url(#{paint})\"/>")
        );
    }

    #[test]
    fn nested_defs_remain_structural_content_of_the_outer_defs() {
        let body = parse("<defs><defs><path/></defs></defs><circle/>")
            .expect("nested SVG defs are valid XML");
        let transformed = body
            .rewrite_ids(scope("diagram-a"), IconDefsPlacement::Hoisted)
            .expect("outermost defs are extracted once");
        let (defs, content) = transformed.untrusted_xml_parts();

        assert_eq!(defs, "<defs><defs><path/></defs></defs>");
        assert_eq!(content, "<circle/>");
        assert_eq!(
            defs.len() + content.len(),
            body.rewritten_len(IconDefsPlacement::Hoisted).unwrap()
        );
    }

    #[test]
    fn namespaced_ids_and_literal_markup_are_preserved() {
        let source = concat!(
            r#"<g xmlns:meta="urn:meta" meta:id="example">"#,
            r#"<!-- <defs id="comment"/> --><![CDATA[<defs id="text"/>]]>"#,
            "</g>"
        );
        let limits = IconRegistryBuildLimits::fixed();
        let (body, usage) = ParsedIconBody::parse_with_usage(source, 7, &limits, 0, 0).unwrap();
        assert_eq!(usage.retained_plan_bytes, 0);
        assert_eq!(usage.build_work_units, 5);
        for placement in [IconDefsPlacement::Inline, IconDefsPlacement::Hoisted] {
            let output = body.rewrite_ids(scope("diagram-a"), placement).unwrap();
            assert_eq!(output.untrusted_xml_parts(), ("", source));
        }
    }

    #[test]
    fn defs_without_ids_use_strict_namespace_resolution() {
        let foreign = concat!(
            r#"<g xmlns="urn:other"><defs><rect/></defs></g>"#,
            r#"<g xmlns=""><defs><rect/></defs></g>"#,
        );
        let source = format!(
            r#"<s:defs xmlns:s="http://www.w3.org/2000/sv&#x67;"><path/></s:defs>{foreign}<defs><circle/></defs>"#
        );
        let body = parse(&source).unwrap();
        let output = body
            .rewrite_ids(scope("diagram-a"), IconDefsPlacement::Hoisted)
            .unwrap();
        assert_eq!(
            output.untrusted_xml_parts(),
            ("<defs><path/><circle/></defs>", foreign)
        );
        assert_eq!(body.edit_count(), 0);
    }

    #[test]
    fn qualified_xmlns_attributes_are_ordinary_expanded_names() {
        let source = r#"<g xmlns:m="urn:metadata" m:xmlns="urn:other"><defs><rect/></defs></g>"#;
        let body = parse(source).unwrap();
        let output = body
            .rewrite_ids(scope("diagram-a"), IconDefsPlacement::Hoisted)
            .unwrap();
        assert_eq!(
            output.untrusted_xml_parts(),
            (
                "<defs><rect/></defs>",
                r#"<g xmlns:m="urn:metadata" m:xmlns="urn:other"></g>"#,
            ),
        );

        let duplicate = r#"<g xmlns:a="urn:meta" xmlns:b="urn:met&#97;" a:xmlns="1" b:xmlns="2"/>"#;
        assert_eq!(
            parse(duplicate).unwrap_err(),
            invalid_xml_error(7, "icon body could not be represented as strict XML"),
        );
    }

    #[test]
    fn builtin_xml_prefix_resolves_for_elements_without_a_declaration() {
        let source = concat!(
            r##"<xml:style xml:lang="en">.a{fill:url(#p)}</xml:style>"##,
            r##"<path id="p"/><use xlink:href="#p"/>"##,
        );
        let body = parse(source).unwrap();
        assert!(body.uses_xlink());
        let id = scoped_id("diagram-a", 0);
        let expected = format!(
            r##"<xml:style xml:lang="en">.a{{fill:url(#p)}}</xml:style><path id="{id}"/><use xlink:href="#{id}"/>"##
        );
        assert_eq!(
            rewrite_inline(&body, "diagram-a").untrusted_xml_parts(),
            ("", expected.as_str()),
        );
    }

    #[test]
    fn many_defs_are_assembled_from_one_bounded_xml_plan() {
        let limits = IconRegistryBuildLimits::fixed();
        let defs_count = limits.max_xml_elements_per_body / 2;
        let source = "<defs><path/></defs>".repeat(defs_count);
        let body = ParsedIconBody::parse(&source, 7, &limits)
            .expect("the maximum element count remains transformable");
        let transformed = body
            .rewrite_ids(scope("diagram-a"), IconDefsPlacement::Hoisted)
            .expect("many defs are assembled without repeated body copies");
        let (defs, content) = transformed.untrusted_xml_parts();
        let expected = format!("<defs>{}</defs>", "<path/>".repeat(defs_count));

        assert_eq!(defs, expected);
        assert!(content.is_empty());
        assert_eq!(
            defs.len(),
            body.rewritten_len(IconDefsPlacement::Hoisted).unwrap()
        );
    }

    #[test]
    fn url_references_keep_closed_candidate_skips_and_malformed_fallback() {
        let source = concat!(
            r#"<path id="p&#x61;int"/>"#,
            r##"<path fill="URL( &#34;#p&#97;int&#34; ) url( #paint  ) "##,
            r##"url( '#missing url(#paint)' ) url(#missing url(#paint)) "##,
            r##"url('#broken url(#paint)'; url(&quot;#open url(#paint) url(#tail url(#tail"/>"##,
        );
        let body = parse(source).unwrap();
        let expected = format!(
            concat!(
                r#"<path id="{paint}"/>"#,
                r##"<path fill="URL( &#34;#{paint}&#34; ) url( #{paint}  ) "##,
                r##"url( '#missing url(#paint)' ) url(#missing url(#paint)) "##,
                r##"url('#broken url(#{paint})'; url(&quot;#open url(#{paint}) url(#tail url(#tail"/>"##,
            ),
            paint = scoped_id("diagram-a", 0),
        );
        assert_eq!(body.edit_count(), 5);
        assert_eq!(
            rewrite_inline(&body, "diagram-a").untrusted_xml_parts(),
            ("", expected.as_str()),
        );

        let mut limits = IconRegistryBuildLimits::fixed();
        limits.max_id_rewrite_edits_per_body = 4;
        let error = ParsedIconBody::parse(source, 7, &limits).unwrap_err();
        assert_eq!(
            error.limit(),
            Some(IconRegistryResourceLimitId::MaxIdRewriteEditsPerBody)
        );
        assert_eq!(error.actual(), Some(5));
        assert_eq!(error.maximum(), Some(4));
    }

    #[test]
    fn smil_references_choose_the_longest_eligible_id_prefix() {
        let source = concat!(
            r#"<path id=""/><path id="é"/><path id="ê"/><path id="é.a"/>"#,
            r#"<path id="é.a.b"/><path id="é.a.b.2dot"/>"#,
            r#"<animate begin="&#x2003;é.a.b.click; é.a.b.2dot.end; é.a.b.2dot; é.a.4; ê.end; .end; é.a; indefinite" "#,
            r#"end="é&#46;a.end; é.a&#46;b.end"/>"#,
        );
        let body = parse(source).unwrap();
        let expected = format!(
            concat!(
                r#"<path id="{empty}"/><path id="{root}"/><path id="{neighbor}"/><path id="{branch}"/>"#,
                r#"<path id="{deep}"/><path id="{punctuated}"/>"#,
                r#"<animate begin="&#x2003;{deep}.click; {punctuated}.end; {branch}.b.2dot; {root}.a.4; {neighbor}.end; {empty}.end; {root}.a; indefinite" "#,
                r#"end="{branch}.end; {deep}.end"/>"#,
            ),
            empty = scoped_id("diagram-a", 0),
            root = scoped_id("diagram-a", 1),
            neighbor = scoped_id("diagram-a", 2),
            branch = scoped_id("diagram-a", 3),
            deep = scoped_id("diagram-a", 4),
            punctuated = scoped_id("diagram-a", 5),
        );
        assert_eq!(body.edit_count(), 15);
        assert_eq!(
            rewrite_inline(&body, "diagram-a").untrusted_xml_parts(),
            ("", expected.as_str()),
        );
    }

    #[test]
    fn id_rewrite_edit_limit_is_exact_and_structured() {
        let source = r#"<path id="shape" aria-controls="shape shape"/>"#;
        let mut exact = IconRegistryBuildLimits::fixed();
        exact.max_id_rewrite_edits_per_body = 3;
        let body =
            ParsedIconBody::parse(source, 7, &exact).expect("the exact edit limit is admitted");
        assert_eq!(body.edit_count(), 3);

        let mut plus_one = exact;
        plus_one.max_id_rewrite_edits_per_body = 2;
        let error = ParsedIconBody::parse(source, 7, &plus_one)
            .expect_err("limit plus one must fail before publishing a plan");
        assert_eq!(
            error.limit_id(),
            Some(IconRegistryResourceLimitId::MaxIdRewriteEditsPerBody.stable_id())
        );
        assert_eq!(error.actual(), Some(3));
        assert_eq!(error.maximum(), Some(2));
    }

    #[test]
    fn retained_xml_plan_byte_limit_is_exact_and_structured() {
        let source = r#"<path id="shape"/>"#;
        let exact_bytes = size_of::<IdEdit>();
        let mut exact = IconRegistryBuildLimits::fixed();
        exact.max_retained_xml_plan_bytes = exact_bytes;
        let (_, usage) = ParsedIconBody::parse_with_usage(source, 7, &exact, 0, 0)
            .expect("the exact retained plan limit is admitted");
        assert_eq!(usage.retained_plan_bytes, exact_bytes);

        let mut plus_one = exact;
        plus_one.max_retained_xml_plan_bytes = exact_bytes - 1;
        let error = ParsedIconBody::parse(source, 7, &plus_one)
            .expect_err("plan bytes above the aggregate limit must fail");
        assert_eq!(
            error.limit_id(),
            Some(IconRegistryResourceLimitId::MaxRetainedXmlPlanBytes.stable_id())
        );
        assert_eq!(error.actual(), Some(exact_bytes as u64));
        assert_eq!(error.maximum(), Some((exact_bytes - 1) as u64));
    }

    #[test]
    fn scopes_every_supported_id_reference_shape() {
        let body = parse(
            r##"<defs><clipPath id="clip"/><filter id="paint"/><path id="shape"/><title id="label"/></defs><use href="#shape" xlink:href="#shape" aria-controls="shape label" aria-labelledby="label" clip-path="url(#clip)" style="filter: url( '#paint' )"/><animate begin="shape.end; shape.click" end="shape.end"/><style>.a{clip-path:url(#clip);filter:URL( "#paint" )}</style>"##,
        )
        .expect("valid icon body");
        assert!(body.uses_xlink());

        let scope_name = "diagram-node";
        let rewritten = rewrite_inline(&body, scope_name);
        let (_, scoped) = rewritten.untrusted_xml_parts();
        let clip = scoped_id(scope_name, 0);
        let paint = scoped_id(scope_name, 1);
        let shape = scoped_id(scope_name, 2);
        let label = scoped_id(scope_name, 3);

        assert!(scoped.contains(&format!(r#"id="{clip}""#)), "{scoped}");
        assert!(scoped.contains(&format!(r#"id="{paint}""#)), "{scoped}");
        assert!(scoped.contains(&format!(r#"id="{shape}""#)), "{scoped}");
        assert!(scoped.contains(&format!(r#"id="{label}""#)), "{scoped}");
        assert!(
            scoped.contains(&format!(r##"href="#{shape}""##)),
            "{scoped}"
        );
        assert!(
            scoped.contains(&format!(r##"xlink:href="#{shape}""##)),
            "{scoped}"
        );
        assert!(
            scoped.contains(&format!(r#"aria-controls="{shape} {label}""#)),
            "{scoped}"
        );
        assert!(
            scoped.contains(&format!(r#"aria-labelledby="{label}""#)),
            "{scoped}"
        );
        assert!(
            scoped.contains(&format!("begin=\"{shape}.end; {shape}.click\"")),
            "{scoped}"
        );
        assert!(scoped.contains(&format!("end=\"{shape}.end\"")), "{scoped}");
        assert!(scoped.contains(&format!("url(#{clip})")), "{scoped}");
        assert!(scoped.contains(&format!("url( '#{paint}' )")), "{scoped}");
        assert!(scoped.contains(&format!("URL( \"#{paint}\" )")), "{scoped}");
    }

    #[test]
    fn scopes_padded_href_and_background_references_without_reformatting() {
        let body = parse(
            r##"<path id="shape"/><use href=" #shape " xlink:href="&#x9;#shape&#xA;" background="url(#shape)" background-image="url('#shape')"/>"##,
        )
        .unwrap();
        let scoped = scoped_id("diagram-a", 0);
        let rewritten = rewrite_inline(&body, "diagram-a");
        let (_, content) = rewritten.untrusted_xml_parts();
        assert_eq!(
            content,
            format!(
                r##"<path id="{scoped}"/><use href=" #{scoped} " xlink:href="&#x9;#{scoped}&#xA;" background="url(#{scoped})" background-image="url('#{scoped}')"/>"##
            )
        );
        assert_eq!(
            body.rewritten_len(IconDefsPlacement::Inline).unwrap(),
            content.len()
        );
    }

    #[test]
    fn namespaced_attributes_are_preserved_verbatim() {
        let source = r##"<g xmlns:meta="urn:test" meta:id="shape" meta:href="#shape" meta:begin="shape.end" meta:aria-controls="shape" meta:fill="url(#shape)"><path id="shape"/><use href="#shape"/></g>"##;
        let body = parse(source).expect("declared metadata namespace is valid");
        let rewritten = rewrite_inline(&body, "diagram-a");
        let (_, scoped) = rewritten.untrusted_xml_parts();

        assert!(scoped.contains(r#"meta:id="shape""#), "{scoped}");
        assert!(scoped.contains(r##"meta:href="#shape""##), "{scoped}");
        assert!(scoped.contains(r#"meta:begin="shape.end""#), "{scoped}");
        assert!(scoped.contains(r#"meta:aria-controls="shape""#), "{scoped}");
        assert!(scoped.contains(r#"meta:fill="url(#shape)""#), "{scoped}");
        assert!(!scoped.contains(r#"<path id="shape""#), "{scoped}");
        assert!(!scoped.contains(r##"<use href="#shape""##), "{scoped}");
    }

    #[test]
    fn duplicate_unnamespaced_ids_are_rejected() {
        let error = parse(r#"<path id="same"/><circle id="same"/>"#)
            .expect_err("duplicate ids must fail admission");

        assert_eq!(error.kind(), IconRegistryBuildErrorKind::InvalidXml);
        assert_eq!(error.pack_index(), Some(7));
        assert!(!error.to_string().contains(r#"id="same""#));
    }

    #[test]
    fn malformed_dtd_pi_declaration_entity_and_namespace_are_rejected_without_fallback() {
        for source in [
            "<path>",
            "<!DOCTYPE svg><path/>",
            "<?icon test?><path/>",
            "<?xml version=\"1.0\"?><path/>",
            "<path>&custom;</path>",
            "<meta:path/>",
        ] {
            let error = parse(source).expect_err("strict XML admission must fail closed");
            assert_eq!(error.kind(), IconRegistryBuildErrorKind::InvalidXml);
            assert!(!error.to_string().contains(source), "{error}");
        }
    }

    #[test]
    fn strict_xml_admission_follows_streaming_errors_and_structure_work() {
        let aliases = r#"<g xmlns:x="urn:a" xmlns:y="urn:&#97;" x:title="1" y:title="2"/>"#;
        let mut limits = IconRegistryBuildLimits::fixed();
        for source in [
            r#"<path first="1"second="2"/>"#,
            aliases,
            r#"<g xmlns="http://www.w3.org/XML/1998/namespac&#101;"/>"#,
        ] {
            limits.max_build_work_units = 1;
            let error = ParsedIconBody::parse(source, 7, &limits).unwrap_err();
            assert_eq!(
                error.limit(),
                Some(IconRegistryResourceLimitId::MaxBuildWorkUnits)
            );
            assert_eq!(error.actual(), Some(2));
            assert_eq!(error.maximum(), Some(1));

            limits.max_build_work_units = 2;
            let error = ParsedIconBody::parse(source, 7, &limits).unwrap_err();
            assert_eq!(
                error.limit(),
                Some(IconRegistryResourceLimitId::MaxBuildWorkUnits)
            );
            assert_eq!(error.actual(), Some(3));
            assert_eq!(error.maximum(), Some(2));

            assert_eq!(
                parse(source).unwrap_err(),
                invalid_xml_error(7, "icon body could not be represented as strict XML")
            );
        }

        let source = format!("{aliases}<missing:circle/>");
        let error = ParsedIconBody::parse(&source, 7, &limits).unwrap_err();
        assert_eq!(
            error,
            invalid_xml_error(7, "icon body uses an undeclared namespace prefix")
        );

        let source = format!(r#"<defs><path id="p"/></defs>{aliases}"#);
        limits.max_build_work_units = IconRegistryBuildLimits::fixed().max_build_work_units;
        limits.max_retained_xml_plan_bytes = 0;
        let error = ParsedIconBody::parse(&source, 7, &limits).unwrap_err();
        assert_eq!(
            error,
            invalid_xml_error(7, "icon body could not be represented as strict XML")
        );
    }

    #[test]
    fn raw_attribute_name_errors_keep_their_order_with_projection_disabled() {
        let mut limits = IconRegistryBuildLimits::fixed();
        limits.max_build_work_units = 1;
        for (source, error) in [
            (
                r#"<g title="ok" title="&unknown;"/>"#,
                "icon body contains an invalid XML attribute",
            ),
            (
                r#"<g a:title="1" b:title="2" xmlns:a="urn:metadata" xmlns:b="urn:metadata"/>"#,
                "icon body contains duplicate expanded XML attributes",
            ),
            (
                r#"<g a:title="1" xmlns:a=""/>"#,
                "icon body uses an undeclared attribute namespace prefix",
            ),
        ] {
            assert_eq!(
                ParsedIconBody::parse(source, 7, &limits).unwrap_err(),
                invalid_xml_error(7, error),
            );
        }
    }

    #[test]
    fn normalized_reserved_namespaces_keep_the_raw_and_strict_gates() {
        let valid = r#"<g xmlns:xml="http://www.w3.org/XML/1998/namespace" xml:lang="en"/>"#;
        let body = parse(valid).unwrap();
        assert_eq!(
            rewrite_inline(&body, "diagram-a").untrusted_xml_parts(),
            ("", valid)
        );

        for source in [
            r#"<g xmlns:m="http://www.w3.org/XML/1998/namespac&#101;"/>"#,
            r#"<g xmlns:m="http://www.w3.org/2000/xmlns&#47;"/>"#,
            r#"<g xmlns="http://www.w3.org/2000/xmlns&#47;"/>"#,
        ] {
            assert_eq!(
                parse(source).unwrap_err(),
                invalid_xml_error(7, "icon body could not be represented as strict XML"),
            );
        }
        assert_eq!(
            parse(r#"<g xmlns:xml="http://www.w3.org/XML/1998/namespac&#101;"/>"#).unwrap_err(),
            invalid_xml_error(7, "icon body is not well-formed XML"),
        );
    }

    #[test]
    fn reserved_xmlns_element_prefix_is_rejected_at_strict_admission() {
        let mut limits = IconRegistryBuildLimits::fixed();
        limits.max_build_work_units = 1;
        for source in ["<xmlns:foo/>", "<xmlns:foo></xmlns:foo>"] {
            assert_eq!(
                parse(source).unwrap_err(),
                invalid_xml_error(7, "icon body could not be represented as strict XML"),
            );

            let error = ParsedIconBody::parse(source, 7, &limits).unwrap_err();
            assert_eq!(
                error.limit(),
                Some(IconRegistryResourceLimitId::MaxBuildWorkUnits)
            );
            assert_eq!(error.actual(), Some(2));
            assert_eq!(error.maximum(), Some(1));
        }
        assert_eq!(
            parse("<xmlns:foo/><missing:circle/>").unwrap_err(),
            invalid_xml_error(7, "icon body uses an undeclared namespace prefix"),
        );

        let source = r#"<xmlnsish:xmlns xmlns:xmlnsish="urn:metadata"/>"#;
        let body = parse(source).unwrap();
        assert_eq!(
            rewrite_inline(&body, "diagram-a").untrusted_xml_parts(),
            ("", source),
        );
    }

    #[test]
    fn reserved_xmlns_prefix_declarations_are_rejected_during_streaming() {
        let mut limits = IconRegistryBuildLimits::fixed();
        limits.max_build_work_units = 1;
        for namespace in [
            "urn:metadata",
            "http://www.w3.org/2000/xmlns/",
            "http://www.w3.org/2000/xmlns&#47;",
        ] {
            let source = format!(r#"<g xmlns:xmlns="{namespace}"/>"#);
            let expected = invalid_xml_error(7, "icon body is not well-formed XML");
            assert_eq!(parse(&source).unwrap_err(), expected);
            assert_eq!(
                ParsedIconBody::parse(&source, 7, &limits).unwrap_err(),
                expected,
            );
        }
    }

    #[test]
    fn empty_named_bindings_fail_after_raw_namespace_errors() {
        let empty = r#"<g xmlns:m=""/>"#;
        assert_eq!(
            parse(empty).unwrap_err(),
            invalid_xml_error(7, "icon body could not be represented as strict XML"),
        );
        assert_eq!(
            parse(r#"<g xmlns:m=""><m:path/></g>"#).unwrap_err(),
            invalid_xml_error(7, "icon body uses an undeclared namespace prefix"),
        );
        let later_raw_error = format!(r#"{empty}<g xmlns:xml="urn:wrong"/>"#);
        assert_eq!(
            parse(&later_raw_error).unwrap_err(),
            invalid_xml_error(7, "icon body is not well-formed XML"),
        );
    }

    #[test]
    fn indexed_xml_projection_uses_the_shared_work_budget_at_exact_boundaries() {
        let source = concat!(
            r#"<g xmlns:m="urn:metadata" m:title="A &amp; B">"#,
            "<style>.a { fill: red }\r\n<![CDATA[.a { stroke: red }]]></style></g>",
        );
        let prior_work = 7;
        let mut limits = IconRegistryBuildLimits::fixed();
        let (_, usage) =
            ParsedIconBody::parse_with_usage(source, 7, &limits, 0, prior_work).unwrap();
        assert_eq!(usage.build_work_units, 8);
        assert_eq!(usage.retained_plan_bytes, 0);

        let exact = prior_work + usage.build_work_units;
        limits.max_build_work_units = exact;
        let (body, exact_usage) =
            ParsedIconBody::parse_with_usage(source, 7, &limits, 0, prior_work).unwrap();
        assert_eq!(exact_usage, usage);
        assert_eq!(
            rewrite_inline(&body, "diagram-a").untrusted_xml_parts(),
            ("", source)
        );

        limits.max_build_work_units -= 1;
        let error =
            ParsedIconBody::parse_with_usage(source, 7, &limits, 0, prior_work).unwrap_err();
        assert_eq!(
            error.limit(),
            Some(IconRegistryResourceLimitId::MaxBuildWorkUnits)
        );
        assert_eq!(error.actual(), Some(exact as u64));
        assert_eq!(error.maximum(), Some((exact - 1) as u64));
    }

    #[test]
    fn wide_tag_charges_each_attribute_and_declaration_once() {
        const METADATA_ATTRIBUTES: usize = 1_024;
        let namespace = format!("urn:example:{}", "metadata".repeat(32));
        let mut source = format!(r#"<g xmlns:m="{namespace}""#);
        for index in 0..METADATA_ATTRIBUTES {
            write!(&mut source, r#" m:field{index}="{index}""#).unwrap();
        }
        source.push_str("/>");

        let prior_work = 7;
        let xml_work = 2 + (METADATA_ATTRIBUTES + 1) + 1;
        let exact = prior_work + xml_work;
        let mut limits = IconRegistryBuildLimits::fixed();
        limits.max_build_work_units = exact;
        let (body, usage) =
            ParsedIconBody::parse_with_usage(&source, 7, &limits, 0, prior_work).unwrap();
        assert_eq!(usage.build_work_units, xml_work);
        assert_eq!(usage.retained_plan_bytes, 0);
        assert_eq!(
            rewrite_inline(&body, "diagram-a").untrusted_xml_parts(),
            ("", source.as_str()),
        );

        limits.max_build_work_units -= 1;
        let error =
            ParsedIconBody::parse_with_usage(&source, 7, &limits, 0, prior_work).unwrap_err();
        assert_eq!(
            error.limit(),
            Some(IconRegistryResourceLimitId::MaxBuildWorkUnits),
        );
        assert_eq!(error.actual(), Some(exact as u64));
        assert_eq!(error.maximum(), Some((exact - 1) as u64));
    }

    #[test]
    fn html_entities_in_attributes_do_not_widen_xml_admission() {
        let source = r#"<path data-note="&nbsp;"/>"#;
        let mut limits = IconRegistryBuildLimits::fixed();
        let reader_accepts = quick_xml::escape::resolve_predefined_entity("nbsp").is_some();
        let expected = if reader_accepts {
            "icon body could not be represented as strict XML"
        } else {
            "icon body contains an invalid XML attribute value"
        };
        assert_eq!(parse(source).unwrap_err(), invalid_xml_error(7, expected));

        limits.max_build_work_units = 1;
        let error = ParsedIconBody::parse(source, 7, &limits).unwrap_err();
        if reader_accepts {
            assert_eq!(
                error.limit(),
                Some(IconRegistryResourceLimitId::MaxBuildWorkUnits)
            );
            assert_eq!(error.actual(), Some(2));
        } else {
            assert_eq!(error, invalid_xml_error(7, expected));
        }
    }

    #[test]
    fn predefined_and_numeric_character_references_are_accepted_and_mapped() {
        let body = parse(
            r##"<path id="sh&#x61;pe" aria-labelledby="sh&#97;pe"/><use href="#sh&#x61;pe"/><text>A&amp;&#x20;&#32;&apos;&quot;&lt;&gt;</text>"##,
        )
        .expect("standard XML references are accepted");
        let id = scoped_id("diagram-a", 0);
        let rewritten = rewrite_inline(&body, "diagram-a");
        let (_, scoped) = rewritten.untrusted_xml_parts();

        assert!(scoped.contains(&format!(r#"id="{id}""#)), "{scoped}");
        assert!(
            scoped.contains(&format!(r#"aria-labelledby="{id}""#)),
            "{scoped}"
        );
        assert!(scoped.contains(&format!(r##"href="#{id}""##)), "{scoped}");
        assert!(
            scoped.contains("A&amp;&#x20;&#32;&apos;&quot;&lt;&gt;"),
            "{scoped}"
        );
    }

    #[test]
    fn id_rewrites_keep_the_strict_attribute_range_boundary() {
        let source = format!("<path id{}='p'/>", " ".repeat(254));
        let body = parse(&source).unwrap();
        assert_eq!(body.edit_count(), 1);
        assert_eq!(&source[body.edits[0].range()], "p");

        let source = format!("<path id{}='p'/>", " ".repeat(255));
        assert_eq!(
            parse(&source).unwrap_err(),
            invalid_xml_error(7, "icon body contains an unmappable XML id attribute")
        );
    }

    #[test]
    fn a_saturated_reference_range_must_still_begin_on_a_utf8_boundary() {
        let prefix = "é".repeat(u16::MAX as usize / 2 + 2);
        let source = format!(
            r##"<path id="p"/><use xmlns:{prefix}="{XLINK_NAMESPACE}" {prefix}:href="#p"/>"##,
        );
        assert_eq!(
            parse(&source).unwrap_err(),
            invalid_xml_error(7, "icon body contains an unmappable XML ID reference")
        );
    }

    #[test]
    fn style_rewrites_reject_unmappable_adjacent_text_and_cdata_spans() {
        for text in [
            "<![CDATA[]]>.a{fill:url(#p)}",
            ".a{fill:url(#p)}<![CDATA[/* comment */]]>",
        ] {
            let source = format!("<path id='p'/><style>{text}</style>");
            assert_eq!(
                parse(&source).unwrap_err(),
                invalid_xml_error(7, "icon body contains unmappable SVG style text")
            );
        }
    }

    #[test]
    fn style_rewrites_preserve_crlf_and_mapped_character_references() {
        let source =
            "<path id='p'/><style>\r\n.a{fill:url(&#35;p)}\r\n/* café &amp;\r\n tea */</style>";
        let body = parse(source).unwrap();
        let id = scoped_id("diagram-a", 0);
        let expected = format!(
            "<path id='{id}'/><style>\r\n.a{{fill:url(&#35;{id})}}\r\n/* café &amp;\r\n tea */</style>"
        );
        assert_eq!(
            rewrite_inline(&body, "diagram-a").untrusted_xml_parts(),
            ("", expected.as_str())
        );
    }

    #[test]
    fn style_rewrites_preserve_source_line_endings_around_character_references() {
        let source = concat!(
            "<path id='p'/><style>/* A&#xD;\nB\r&#xA;C&amp;\r\nD */\r",
            ".a{fill:url(&#35;p)}&#97;\r</style>",
        );
        let body = parse(source).unwrap();
        let id = scoped_id("diagram-a", 0);
        let expected = format!(
            "<path id='{id}'/><style>/* A&#xD;\nB\r&#xA;C&amp;\r\nD */\r.a{{fill:url(&#35;{id})}}&#97;\r</style>"
        );
        assert_eq!(
            rewrite_inline(&body, "diagram-a").untrusted_xml_parts(),
            ("", expected.as_str()),
        );
    }

    #[test]
    fn element_and_depth_limits_use_structured_resource_errors() {
        let mut limits = IconRegistryBuildLimits::fixed();
        limits.max_xml_elements_per_body = 1;
        let element_error = ParsedIconBody::parse("<path/><path/>", 2, &limits)
            .expect_err("element limit must be enforced");
        assert_eq!(
            element_error.kind(),
            IconRegistryBuildErrorKind::ResourceLimitExceeded
        );
        assert_eq!(
            element_error.limit_id(),
            Some(IconRegistryResourceLimitId::MaxXmlElementsPerBody.stable_id())
        );

        let mut limits = IconRegistryBuildLimits::fixed();
        limits.max_xml_depth_per_body = 1;
        let depth_error = ParsedIconBody::parse("<g><path/></g>", 3, &limits)
            .expect_err("depth limit must be enforced");
        assert_eq!(
            depth_error.kind(),
            IconRegistryBuildErrorKind::ResourceLimitExceeded
        );
        assert_eq!(
            depth_error.limit_id(),
            Some(IconRegistryResourceLimitId::MaxXmlDepthPerBody.stable_id())
        );
    }

    #[test]
    fn xlink_detection_uses_xml_namespaces_not_textual_substrings() {
        let plain = parse(r#"<text>xlink:href</text>"#).expect("valid text");
        assert!(!plain.uses_xlink());

        let linked = parse(r##"<use xlink:href="#target"/><path id="target"/>"##)
            .expect("wrapper supplies the standard xlink namespace");
        assert!(linked.uses_xlink());

        let shadowed = r##"<g xmlns:xlink="urn:metadata"><use xlink:href="#target"/></g>"##;
        assert!(!parse(shadowed).unwrap().uses_xlink());
        let sibling = format!(r##"{shadowed}<use xlink:href="#target"/>"##);
        assert!(parse(&sibling).unwrap().uses_xlink());
    }

    #[test]
    fn normalized_xlink_reference_uses_the_strict_namespace() {
        let body = parse(
            r##"<use xmlns:x="http://www.w3.org/1999/xlin&#x6b;" x:href="#p"/><path id="p"/>"##,
        )
        .unwrap();
        assert!(!body.uses_xlink());
        let scoped = scoped_id("diagram-a", 0);
        let expected = format!(
            r##"<use xmlns:x="http://www.w3.org/1999/xlin&#x6b;" x:href="#{scoped}"/><path id="{scoped}"/>"##
        );
        assert_eq!(
            rewrite_inline(&body, "diagram-a").untrusted_xml_parts(),
            ("", expected.as_str())
        );
    }

    #[test]
    fn normalized_namespace_bindings_include_the_whole_tag_and_restore_outer_scope() {
        let source = concat!(
            r##"<g xmlns:x="http://www.w3.org/1999/xlin&#x6b;"><use x:href="#p"/>"##,
            r##"<use x:href="#p" xmlns:x="urn:other"/><use x:href="#p"/></g><path id="p"/>"##,
        );
        let body = parse(source).unwrap();
        assert!(!body.uses_xlink());
        let scoped = scoped_id("diagram-a", 0);
        let expected = format!(
            concat!(
                r##"<g xmlns:x="http://www.w3.org/1999/xlin&#x6b;"><use x:href="#{0}"/>"##,
                r##"<use x:href="#p" xmlns:x="urn:other"/><use x:href="#{0}"/></g><path id="{0}"/>"##,
            ),
            scoped,
        );
        assert_eq!(
            rewrite_inline(&body, "diagram-a").untrusted_xml_parts(),
            ("", expected.as_str())
        );
    }
}
