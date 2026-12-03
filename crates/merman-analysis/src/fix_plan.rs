//! Deterministic diagnostic fix cataloging, conflict detection, and source application.
//!
//! Shared between `merman-cli` and editor/LSP integrations so fix identifiers, canonical edit
//! ordering, conflict rules, and byte-slice application stay identical across every surface.

use crate::{AnalysisDiagnostic, DiagnosticFixEdit};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

const FIX_ID_PREFIX: &str = "mfix-v1:";
const FIX_ID_DOMAIN: &[u8] = b"merman-cli/fix-id/v1\0";

/// Stable, content-addressed identifier for a canonical diagnostic fix edit set.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FixId(String);

impl FixId {
    /// Returns the string representation (`mfix-v1:<64 lowercase hex chars>`).
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn from_edits(edits: &[CanonicalEdit]) -> Self {
        let mut hasher = Sha256::new();
        // This framing is part of the public fix contract. Keep it independent of serializers and
        // diagnostic metadata so titles, rule origins, and payload ordering cannot change an ID.
        hasher.update(FIX_ID_DOMAIN);
        hash_usize(&mut hasher, edits.len());
        for edit in edits {
            hash_usize(&mut hasher, edit.start);
            hash_usize(&mut hasher, edit.end);
            hash_usize(&mut hasher, edit.replacement.len());
            hasher.update(edit.replacement.as_bytes());
        }

        let digest = hasher.finalize();
        let mut id = String::with_capacity(FIX_ID_PREFIX.len() + digest.len() * 2);
        id.push_str(FIX_ID_PREFIX);
        for byte in digest {
            id.push(hex_digit(byte >> 4));
            id.push(hex_digit(byte & 0x0f));
        }
        Self(id)
    }
}

impl fmt::Display for FixId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl FromStr for FixId {
    type Err = FixIdParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let Some(digest) = value.strip_prefix(FIX_ID_PREFIX) else {
            return Err(FixIdParseError);
        };
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(FixIdParseError);
        }
        Ok(Self(value.to_owned()))
    }
}

/// Error returned when parsing a [`FixId`] fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("fix id must use the form `mfix-v1:<64 lowercase hexadecimal characters>`")]
pub struct FixIdParseError;

/// Validated byte-range replacement within a UTF-8 source document.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CanonicalEdit {
    start: usize,
    end: usize,
    replacement: String,
}

impl CanonicalEdit {
    /// Start byte offset (inclusive).
    #[must_use]
    pub const fn start(&self) -> usize {
        self.start
    }

    /// End byte offset (exclusive).
    #[must_use]
    pub const fn end(&self) -> usize {
        self.end
    }

    /// Replacement text inserted for `start..end`.
    #[must_use]
    pub fn replacement(&self) -> &str {
        &self.replacement
    }

    fn from_diagnostic(edit: &DiagnosticFixEdit) -> Self {
        Self {
            start: edit.span.byte_start,
            end: edit.span.byte_end,
            replacement: edit.replacement.clone(),
        }
    }
}

/// Diagnostic provenance for a [`FixCandidate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixOrigin {
    diagnostic_index: usize,
    rule_id: String,
    titles: Vec<String>,
    preferred: bool,
}

impl FixOrigin {
    /// Zero-based index of the originating diagnostic in the input slice.
    #[must_use]
    pub const fn diagnostic_index(&self) -> usize {
        self.diagnostic_index
    }

    /// Originating analysis rule identifier.
    #[must_use]
    pub fn rule_id(&self) -> &str {
        &self.rule_id
    }

    /// Deduplicated, sorted diagnostic fix titles contributing to this candidate.
    #[must_use]
    pub fn titles(&self) -> &[String] {
        &self.titles
    }

    /// Whether any contributing fix on this diagnostic was marked preferred.
    #[must_use]
    pub const fn preferred(&self) -> bool {
        self.preferred
    }
}

/// Deduplicated fix candidate identified by its canonical edit set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixCandidate {
    id: FixId,
    edits: Vec<CanonicalEdit>,
    origins: Vec<FixOrigin>,
}

impl FixCandidate {
    /// Content-addressed identifier for this candidate.
    #[must_use]
    pub fn id(&self) -> &FixId {
        &self.id
    }

    /// Canonical, non-overlapping edits applied by this candidate.
    #[must_use]
    pub fn edits(&self) -> &[CanonicalEdit] {
        &self.edits
    }

    /// Diagnostics that proposed this candidate.
    #[must_use]
    pub fn origins(&self) -> &[FixOrigin] {
        &self.origins
    }

    fn eligible_origins(&self, rule_ids: &BTreeSet<String>) -> impl Iterator<Item = &FixOrigin> {
        self.origins
            .iter()
            .filter(|origin| rule_is_eligible(rule_ids, &origin.rule_id))
    }
}

/// Caller-supplied filter selecting which rules or exact fix IDs to plan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FixSelection {
    pub rule_ids: BTreeSet<String>,
    pub fix_ids: BTreeSet<FixId>,
}

impl FixSelection {
    /// Selects default non-conflicting fixes restricted to `rule_ids`.
    #[must_use]
    pub fn rules(rule_ids: impl IntoIterator<Item = String>) -> Self {
        Self {
            rule_ids: rule_ids.into_iter().collect(),
            fix_ids: BTreeSet::new(),
        }
    }

    /// Selects an exact set of fixes by [`FixId`].
    #[must_use]
    pub fn exact(fix_ids: impl IntoIterator<Item = FixId>) -> Self {
        Self {
            rule_ids: BTreeSet::new(),
            fix_ids: fix_ids.into_iter().collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DiagnosticChoice {
    diagnostic_index: usize,
    rule_id: String,
    candidates: Vec<DiagnosticCandidate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DiagnosticCandidate {
    id: FixId,
    preferred: bool,
}

/// Catalog of validated, deduplicated diagnostic fixes for one source document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixCatalog {
    candidates: BTreeMap<FixId, FixCandidate>,
    diagnostics: Vec<DiagnosticChoice>,
}

impl FixCatalog {
    /// Builds a validated fix catalog from analysis diagnostics against `source`.
    pub fn build(source: &str, diagnostics: &[AnalysisDiagnostic]) -> Result<Self, FixPlanError> {
        let mut candidates = BTreeMap::<FixId, FixCandidate>::new();
        let mut choices = Vec::new();

        for (diagnostic_index, diagnostic) in diagnostics.iter().enumerate() {
            let mut diagnostic_candidates = BTreeMap::<FixId, bool>::new();
            for fix in &diagnostic.fixes {
                let edits = canonicalize_edits(source, &diagnostic.id, &fix.title, &fix.edits)?;
                let id = FixId::from_edits(&edits);

                let candidate = candidates
                    .entry(id.clone())
                    .or_insert_with(|| FixCandidate {
                        id: id.clone(),
                        edits: edits.clone(),
                        origins: Vec::new(),
                    });
                if candidate.edits != edits {
                    return Err(FixPlanError::IdentifierCollision { id });
                }
                merge_origin(
                    candidate,
                    diagnostic_index,
                    &diagnostic.id,
                    &fix.title,
                    fix.is_preferred,
                );
                diagnostic_candidates
                    .entry(id)
                    .and_modify(|preferred| *preferred |= fix.is_preferred)
                    .or_insert(fix.is_preferred);
            }

            if !diagnostic_candidates.is_empty() {
                choices.push(DiagnosticChoice {
                    diagnostic_index,
                    rule_id: diagnostic.id.clone(),
                    candidates: diagnostic_candidates
                        .into_iter()
                        .map(|(id, preferred)| DiagnosticCandidate { id, preferred })
                        .collect(),
                });
            }
        }

        Ok(Self {
            candidates,
            diagnostics: choices,
        })
    }

    /// Iterates over all deduplicated candidates in stable [`FixId`] order.
    pub fn candidates(&self) -> impl Iterator<Item = &FixCandidate> {
        self.candidates.values()
    }

    /// Plans a non-conflicting set of fixes matching `selection`.
    pub fn plan(&self, selection: &FixSelection) -> Result<FixPlan, FixPlanError> {
        if selection.fix_ids.is_empty() {
            Ok(self.plan_defaults(&selection.rule_ids))
        } else {
            self.plan_exact(selection)
        }
    }

    fn plan_defaults(&self, rule_ids: &BTreeSet<String>) -> FixPlan {
        let mut selected = Vec::<FixId>::new();
        let mut satisfied = BTreeSet::new();
        let mut skipped_conflicts = Vec::new();
        let mut edit_index =
            AcceptedEditIndex::new(self.candidates().flat_map(FixCandidate::edits));

        for diagnostic in self
            .diagnostics
            .iter()
            .filter(|diagnostic| rule_is_eligible(rule_ids, &diagnostic.rule_id))
        {
            if satisfied.contains(&diagnostic.diagnostic_index) {
                continue;
            }

            let mut ranked = diagnostic.candidates.iter().collect::<Vec<_>>();
            ranked.sort_by(|left, right| {
                right
                    .preferred
                    .cmp(&left.preferred)
                    .then_with(|| left.id.cmp(&right.id))
            });

            for choice in ranked {
                let candidate = &self.candidates[&choice.id];
                if let Some(first_owner) = edit_index.first_conflict(&candidate.edits) {
                    skipped_conflicts.push(SkippedFixConflict {
                        rule_id: diagnostic.rule_id.clone(),
                        fix_id: candidate.id.clone(),
                        conflicting_fix_id: selected[first_owner].clone(),
                    });
                    continue;
                }
                if candidate
                    .eligible_origins(rule_ids)
                    .any(|origin| satisfied.contains(&origin.diagnostic_index))
                {
                    continue;
                }

                satisfied.extend(
                    candidate
                        .eligible_origins(rule_ids)
                        .map(|origin| origin.diagnostic_index),
                );
                for edit in &candidate.edits {
                    edit_index.insert(edit, selected.len());
                }
                selected.push(candidate.id.clone());
                break;
            }
        }

        self.finish_plan(selected, skipped_conflicts)
    }

    fn plan_exact(&self, selection: &FixSelection) -> Result<FixPlan, FixPlanError> {
        let mut selected = Vec::with_capacity(selection.fix_ids.len());
        for id in &selection.fix_ids {
            let Some(candidate) = self.candidates.get(id) else {
                return Err(FixPlanError::UnknownFix { id: id.clone() });
            };
            if candidate
                .eligible_origins(&selection.rule_ids)
                .next()
                .is_none()
            {
                return Err(FixPlanError::IneligibleFix {
                    id: id.clone(),
                    rule_ids: selection.rule_ids.iter().cloned().collect(),
                });
            }
            selected.push(id.clone());
        }

        for (index, left_id) in selected.iter().enumerate() {
            let left = &self.candidates[left_id];
            for right_id in selected.iter().skip(index + 1) {
                let right = &self.candidates[right_id];
                if let Some((diagnostic_index, rule_id)) =
                    shared_eligible_diagnostic(left, right, &selection.rule_ids)
                {
                    return Err(FixPlanError::SelectedAlternatives {
                        diagnostic_index,
                        rule_id,
                        first: left_id.clone(),
                        second: right_id.clone(),
                    });
                }
                if candidates_conflict(left, right) {
                    return Err(FixPlanError::ConflictingExactFixes {
                        first: left_id.clone(),
                        second: right_id.clone(),
                    });
                }
            }
        }

        Ok(self.finish_plan(selected, Vec::new()))
    }

    fn finish_plan(
        &self,
        mut selected_fix_ids: Vec<FixId>,
        skipped_conflicts: Vec<SkippedFixConflict>,
    ) -> FixPlan {
        selected_fix_ids.sort();
        selected_fix_ids.dedup();

        let edits = selected_fix_ids
            .iter()
            .flat_map(|id| self.candidates[id].edits.iter().cloned())
            .collect::<Vec<_>>();
        let edits = canonicalize_selected_edits(edits);

        FixPlan {
            selected_fix_ids,
            edits,
            skipped_conflicts,
        }
    }
}

/// Record of a candidate skipped during default planning because it overlapped an earlier choice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedFixConflict {
    pub rule_id: String,
    pub fix_id: FixId,
    pub conflicting_fix_id: FixId,
}

/// Deterministic, conflict-free plan of canonical edits ready to apply to source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixPlan {
    selected_fix_ids: Vec<FixId>,
    edits: Vec<CanonicalEdit>,
    skipped_conflicts: Vec<SkippedFixConflict>,
}

impl FixPlan {
    /// Identifiers of fixes included in this plan.
    #[must_use]
    pub fn selected_fix_ids(&self) -> &[FixId] {
        &self.selected_fix_ids
    }

    /// Canonical, non-overlapping edits in ascending source order.
    #[must_use]
    pub fn edits(&self) -> &[CanonicalEdit] {
        &self.edits
    }

    /// Candidates skipped during default planning due to conflicts.
    #[must_use]
    pub fn skipped_conflicts(&self) -> &[SkippedFixConflict] {
        &self.skipped_conflicts
    }

    /// Applies the planned edits to `source`, returning the rewritten document.
    pub fn apply(&self, source: &str) -> Result<String, FixPlanError> {
        validate_canonical_edits(source, &self.edits).map_err(|reason| {
            FixPlanError::IncompatibleApplicationSource {
                reason: reason.to_string(),
            }
        })?;

        let mut result = String::with_capacity(source.len());
        let mut cursor = 0;
        for edit in &self.edits {
            result.push_str(&source[cursor..edit.start]);
            result.push_str(&edit.replacement);
            cursor = edit.end;
        }
        result.push_str(&source[cursor..]);
        Ok(result)
    }
}

/// Errors produced while cataloging, planning, or applying diagnostic fixes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FixPlanError {
    #[error("diagnostic `{rule_id}` fix `{title}` has no edits")]
    EmptyCandidate { rule_id: String, title: String },
    #[error(
        "diagnostic `{rule_id}` fix `{title}` has invalid byte range {start}..{end} for a {source_len}-byte source"
    )]
    InvalidRange {
        rule_id: String,
        title: String,
        start: usize,
        end: usize,
        source_len: usize,
    },
    #[error(
        "diagnostic `{rule_id}` fix `{title}` byte range {start}..{end} is not on UTF-8 character boundaries"
    )]
    InvalidUtf8Boundary {
        rule_id: String,
        title: String,
        start: usize,
        end: usize,
    },
    #[error(
        "diagnostic `{rule_id}` fix `{title}` contains overlapping edits {first_start}..{first_end} and {second_start}..{second_end}"
    )]
    OverlappingCandidateEdits {
        rule_id: String,
        title: String,
        first_start: usize,
        first_end: usize,
        second_start: usize,
        second_end: usize,
    },
    #[error("stable fix identifier collision for `{id}`")]
    IdentifierCollision { id: FixId },
    #[error("unknown fix id `{id}`")]
    UnknownFix { id: FixId },
    #[error("fix `{id}` is not eligible for selected rules: {rule_ids:?}")]
    IneligibleFix { id: FixId, rule_ids: Vec<String> },
    #[error(
        "fixes `{first}` and `{second}` are alternatives for diagnostic #{diagnostic_index} (`{rule_id}`)"
    )]
    SelectedAlternatives {
        diagnostic_index: usize,
        rule_id: String,
        first: FixId,
        second: FixId,
    },
    #[error("selected fixes `{first}` and `{second}` contain conflicting edits")]
    ConflictingExactFixes { first: FixId, second: FixId },
    #[error("planned fixes cannot be applied to this source: {reason}")]
    IncompatibleApplicationSource { reason: String },
}

impl FixPlanError {
    /// Reports whether the error was caused by caller selection rather than invalid diagnostics.
    #[must_use]
    pub const fn is_selection_error(&self) -> bool {
        matches!(
            self,
            Self::UnknownFix { .. }
                | Self::IneligibleFix { .. }
                | Self::SelectedAlternatives { .. }
                | Self::ConflictingExactFixes { .. }
        )
    }
}

fn canonicalize_edits(
    source: &str,
    rule_id: &str,
    title: &str,
    edits: &[DiagnosticFixEdit],
) -> Result<Vec<CanonicalEdit>, FixPlanError> {
    if edits.is_empty() {
        return Err(FixPlanError::EmptyCandidate {
            rule_id: rule_id.to_owned(),
            title: title.to_owned(),
        });
    }

    let mut edits = edits
        .iter()
        .map(CanonicalEdit::from_diagnostic)
        .collect::<Vec<_>>();
    edits.sort();
    edits.dedup();

    for edit in &edits {
        if edit.start > edit.end || edit.end > source.len() {
            return Err(FixPlanError::InvalidRange {
                rule_id: rule_id.to_owned(),
                title: title.to_owned(),
                start: edit.start,
                end: edit.end,
                source_len: source.len(),
            });
        }
        if !source.is_char_boundary(edit.start) || !source.is_char_boundary(edit.end) {
            return Err(FixPlanError::InvalidUtf8Boundary {
                rule_id: rule_id.to_owned(),
                title: title.to_owned(),
                start: edit.start,
                end: edit.end,
            });
        }
    }

    if let Some((left, right)) = first_sorted_edit_conflict(&edits) {
        return Err(FixPlanError::OverlappingCandidateEdits {
            rule_id: rule_id.to_owned(),
            title: title.to_owned(),
            first_start: left.start,
            first_end: left.end,
            second_start: right.start,
            second_end: right.end,
        });
    }

    Ok(edits)
}

fn validate_canonical_edits(source: &str, edits: &[CanonicalEdit]) -> Result<(), &'static str> {
    let mut previous = None;
    let mut overlap = false;
    for edit in edits {
        if edit.start > edit.end || edit.end > source.len() {
            return Err("an edit range is outside the source");
        }
        if !source.is_char_boundary(edit.start) || !source.is_char_boundary(edit.end) {
            return Err("an edit range is not on UTF-8 character boundaries");
        }
        overlap = overlap || previous.is_some_and(|previous| edits_conflict(previous, edit));
        previous = Some(edit);
    }
    if overlap {
        return Err("planned edits overlap");
    }
    Ok(())
}

fn first_sorted_edit_conflict(edits: &[CanonicalEdit]) -> Option<(&CanonicalEdit, &CanonicalEdit)> {
    edits.windows(2).find_map(|pair| {
        let (left, right) = (&pair[0], &pair[1]);
        edits_conflict(left, right).then_some((left, right))
    })
}

fn merge_origin(
    candidate: &mut FixCandidate,
    diagnostic_index: usize,
    rule_id: &str,
    title: &str,
    preferred: bool,
) {
    if let Some(origin) = candidate
        .origins
        .last_mut()
        .filter(|origin| origin.diagnostic_index == diagnostic_index)
    {
        origin.preferred |= preferred;
        if !origin.titles.iter().any(|existing| existing == title) {
            origin.titles.push(title.to_owned());
            origin.titles.sort();
        }
        return;
    }

    candidate.origins.push(FixOrigin {
        diagnostic_index,
        rule_id: rule_id.to_owned(),
        titles: vec![title.to_owned()],
        preferred,
    });
}

fn shared_eligible_diagnostic(
    left: &FixCandidate,
    right: &FixCandidate,
    rule_ids: &BTreeSet<String>,
) -> Option<(usize, String)> {
    left.eligible_origins(rule_ids).find_map(|left_origin| {
        right
            .origins
            .binary_search_by_key(&left_origin.diagnostic_index, |origin| {
                origin.diagnostic_index
            })
            .ok()
            .map(|_| (left_origin.diagnostic_index, left_origin.rule_id.clone()))
    })
}

fn rule_is_eligible(rule_ids: &BTreeSet<String>, rule_id: &str) -> bool {
    rule_ids.is_empty() || rule_ids.contains(rule_id)
}

struct AcceptedEditIndex<'a> {
    replacements: BTreeMap<usize, (&'a CanonicalEdit, usize)>,
    starts: Vec<usize>,
    min_owner_tree: Vec<usize>,
}

impl<'a> AcceptedEditIndex<'a> {
    fn new(edits: impl Iterator<Item = &'a CanonicalEdit>) -> Self {
        let mut starts = edits.map(|edit| edit.start).collect::<Vec<_>>();
        starts.sort_unstable();
        starts.dedup();
        let min_owner_tree = vec![usize::MAX; 2 * starts.len()];
        Self {
            replacements: BTreeMap::new(),
            starts,
            min_owner_tree,
        }
    }

    fn insert(&mut self, edit: &'a CanonicalEdit, owner: usize) {
        if edit.start < edit.end {
            self.replacements.entry(edit.start).or_insert((edit, owner));
        }
        let mut node = self.starts.len() + self.starts.partition_point(|start| *start < edit.start);
        while self.min_owner_tree[node] > owner {
            self.min_owner_tree[node] = owner;
            if node == 1 {
                break;
            }
            node /= 2;
        }
    }

    fn first_conflict(&self, edits: &[CanonicalEdit]) -> Option<usize> {
        edits
            .iter()
            .filter_map(|edit| {
                let covering = self
                    .replacements
                    .range(..=edit.start)
                    .next_back()
                    .filter(|(_, (existing, _))| {
                        *existing != edit && edits_conflict(existing, edit)
                    })
                    .map(|(_, (_, owner))| *owner);
                let interior = (edit.start < edit.end)
                    .then(|| self.first_owner_interior(edit.start, edit.end))
                    .flatten();
                covering.into_iter().chain(interior).min()
            })
            .min()
    }

    fn first_owner_interior(&self, start: usize, end: usize) -> Option<usize> {
        let mut left = self.starts.len() + self.starts.partition_point(|offset| *offset <= start);
        let mut right = self.starts.len() + self.starts.partition_point(|offset| *offset < end);
        let mut first_owner = usize::MAX;
        while left < right {
            if left % 2 == 1 {
                first_owner = first_owner.min(self.min_owner_tree[left]);
                left += 1;
            }
            if right % 2 == 1 {
                right -= 1;
                first_owner = first_owner.min(self.min_owner_tree[right]);
            }
            left /= 2;
            right /= 2;
        }
        (first_owner != usize::MAX).then_some(first_owner)
    }
}

fn candidates_conflict(left: &FixCandidate, right: &FixCandidate) -> bool {
    left.edits.iter().any(|left_edit| {
        right
            .edits
            .iter()
            .any(|right_edit| left_edit != right_edit && edits_conflict(left_edit, right_edit))
    })
}

fn edits_conflict(left: &CanonicalEdit, right: &CanonicalEdit) -> bool {
    let left_empty = left.start == left.end;
    let right_empty = right.start == right.end;
    match (left_empty, right_empty) {
        (true, true) => false,
        (true, false) => left.start > right.start && left.start < right.end,
        (false, true) => right.start > left.start && right.start < left.end,
        (false, false) => left.start < right.end && right.start < left.end,
    }
}

fn canonicalize_selected_edits(mut edits: Vec<CanonicalEdit>) -> Vec<CanonicalEdit> {
    edits.sort();
    edits.dedup();
    edits
}

fn hash_usize(hasher: &mut Sha256, value: usize) {
    hasher.update((value as u64).to_be_bytes());
}

const fn hex_digit(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        10..=15 => (b'a' + nibble - 10) as char,
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DiagnosticCategory, DiagnosticFix, DiagnosticSpan, LspRange, Utf16Position};

    fn span(start: usize, end: usize) -> DiagnosticSpan {
        DiagnosticSpan {
            byte_start: start,
            byte_end: end,
            line: 1,
            column: start + 1,
            end_line: 1,
            end_column: end + 1,
            lsp_range: LspRange::new(
                Utf16Position {
                    line: 0,
                    character: start,
                },
                Utf16Position {
                    line: 0,
                    character: end,
                },
            ),
        }
    }

    fn edit(start: usize, end: usize, replacement: &str) -> DiagnosticFixEdit {
        DiagnosticFixEdit::new(span(start, end), replacement)
    }

    fn diagnostic(
        rule_id: &str,
        fixes: impl IntoIterator<Item = DiagnosticFix>,
    ) -> AnalysisDiagnostic {
        AnalysisDiagnostic::error(rule_id, DiagnosticCategory::Config, "test").with_fixes(fixes)
    }

    fn candidate_id(catalog: &FixCatalog, replacement: &str) -> FixId {
        catalog
            .candidates()
            .find(|candidate| {
                candidate
                    .edits()
                    .iter()
                    .any(|edit| edit.replacement() == replacement)
            })
            .expect("candidate")
            .id()
            .clone()
    }

    #[test]
    fn fix_id_parser_requires_the_versioned_lowercase_shape() {
        let valid = format!("{FIX_ID_PREFIX}{}", "a".repeat(64));
        assert_eq!(valid.parse::<FixId>().expect("valid").as_str(), valid);
        assert!("a".repeat(64).parse::<FixId>().is_err());
        assert!(
            format!("{FIX_ID_PREFIX}{}", "A".repeat(64))
                .parse::<FixId>()
                .is_err()
        );
        assert!(
            format!("{FIX_ID_PREFIX}{}", "a".repeat(63))
                .parse::<FixId>()
                .is_err()
        );
    }

    #[test]
    fn canonicalization_validates_ranges_and_utf8_boundaries() {
        let reversed = diagnostic(
            "rule",
            [DiagnosticFix::new("reversed", vec![edit(2, 1, "x")])],
        );
        assert!(matches!(
            FixCatalog::build("abc", &[reversed]),
            Err(FixPlanError::InvalidRange { .. })
        ));

        let outside = diagnostic(
            "rule",
            [DiagnosticFix::new("outside", vec![edit(0, 4, "x")])],
        );
        assert!(matches!(
            FixCatalog::build("abc", &[outside]),
            Err(FixPlanError::InvalidRange { .. })
        ));

        let split_codepoint = diagnostic(
            "rule",
            [DiagnosticFix::new("unicode", vec![edit(1, 2, "x")])],
        );
        assert!(matches!(
            FixCatalog::build("a中b", &[split_codepoint]),
            Err(FixPlanError::InvalidUtf8Boundary { .. })
        ));
    }

    #[test]
    fn canonicalization_sorts_deduplicates_and_allows_boundaries_and_insertions() {
        let fixes = [DiagnosticFix::new(
            "edits",
            vec![
                edit(4, 5, "B"),
                edit(1, 1, "y"),
                edit(0, 1, "A"),
                edit(1, 1, "x"),
                edit(0, 1, "A"),
            ],
        )];
        let catalog = FixCatalog::build("a中b", &[diagnostic("rule", fixes)]).expect("catalog");
        let plan = catalog.plan(&FixSelection::default()).expect("plan");

        assert_eq!(plan.edits().len(), 4);
        assert_eq!(plan.apply("a中b").expect("apply"), "Axy中B");
    }

    #[test]
    fn adjacent_replacements_do_not_conflict() {
        let fixes = [DiagnosticFix::new(
            "adjacent",
            vec![edit(0, 1, "A"), edit(1, 4, "middle"), edit(4, 5, "B")],
        )];
        let catalog = FixCatalog::build("a中b", &[diagnostic("rule", fixes)]).expect("catalog");
        let plan = catalog.plan(&FixSelection::default()).expect("plan");

        assert_eq!(plan.apply("a中b").expect("apply"), "AmiddleB");
    }

    #[test]
    fn canonicalization_rejects_overlap_and_insertions_inside_replacements() {
        let overlap = diagnostic(
            "rule",
            [DiagnosticFix::new(
                "overlap",
                vec![edit(0, 2, "x"), edit(1, 3, "y")],
            )],
        );
        assert!(matches!(
            FixCatalog::build("abcd", &[overlap]),
            Err(FixPlanError::OverlappingCandidateEdits { .. })
        ));

        let insertion = diagnostic(
            "rule",
            [DiagnosticFix::new(
                "insertion",
                vec![edit(0, 3, "x"), edit(1, 1, "y")],
            )],
        );
        assert!(matches!(
            FixCatalog::build("abcd", &[insertion]),
            Err(FixPlanError::OverlappingCandidateEdits { .. })
        ));
    }

    #[test]
    fn stable_id_depends_only_on_the_canonical_edit_set() {
        let first = diagnostic(
            "first-rule",
            [
                DiagnosticFix::new(
                    "first title",
                    vec![edit(2, 3, "z"), edit(0, 1, "x"), edit(0, 1, "x")],
                ),
                DiagnosticFix::new("alternate title", vec![edit(0, 1, "x"), edit(2, 3, "z")])
                    .preferred(),
                DiagnosticFix::new("first title", vec![edit(0, 1, "x"), edit(2, 3, "z")]),
            ],
        );
        let second = diagnostic(
            "second-rule",
            [DiagnosticFix::new(
                "second title",
                vec![edit(0, 1, "x"), edit(2, 3, "z")],
            )],
        );
        let catalog = FixCatalog::build("abc", &[first, second]).expect("catalog");
        let candidates = catalog.candidates().collect::<Vec<_>>();

        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].origins().len(), 2);
        assert_eq!(candidates[0].origins()[0].rule_id(), "first-rule");
        assert_eq!(
            candidates[0].origins()[0].titles(),
            ["alternate title", "first title"]
        );
        assert!(candidates[0].origins()[0].preferred());
        assert_eq!(candidates[0].origins()[1].rule_id(), "second-rule");
        assert_eq!(candidates[0].origins()[1].titles(), ["second title"]);
        assert_eq!(
            candidates[0].id().as_str(),
            "mfix-v1:d12d33ff8f9a2c5b19bec239de711f8fa878100cde059545663c36269af866a2"
        );
    }

    #[test]
    fn repeated_diagnostic_candidates_are_selected_and_applied_once() {
        let repeated = DiagnosticFix::new("rewrite", vec![edit(0, 3, "new")]).preferred();
        let diagnostics = [
            diagnostic("rule-a", [repeated.clone()]),
            diagnostic("rule-b", [repeated]),
        ];
        let catalog = FixCatalog::build("old", &diagnostics).expect("catalog");
        let plan = catalog.plan(&FixSelection::default()).expect("plan");

        assert_eq!(catalog.candidates().count(), 1);
        assert_eq!(plan.selected_fix_ids().len(), 1);
        assert_eq!(plan.edits().len(), 1);
        assert_eq!(plan.apply("old").expect("apply"), "new");
    }

    #[test]
    fn default_selection_chooses_the_preferred_alternative() {
        let alternatives = diagnostic(
            "rule",
            [
                DiagnosticFix::new("fallback", vec![edit(0, 1, "fallback")]),
                DiagnosticFix::new("preferred", vec![edit(0, 1, "preferred")]).preferred(),
            ],
        );
        let catalog = FixCatalog::build("a", &[alternatives]).expect("catalog");
        let plan = catalog.plan(&FixSelection::default()).expect("plan");

        assert_eq!(plan.selected_fix_ids().len(), 1);
        assert_eq!(plan.apply("a").expect("apply"), "preferred");
    }

    #[test]
    fn default_selection_rejects_shared_diagnostic_alternatives() {
        let preferred = DiagnosticFix::new("first", vec![edit(0, 1, "A")]).preferred();
        let shared = DiagnosticFix::new("shared", vec![edit(1, 2, "B")]);
        let first = diagnostic("rule-a", [preferred, shared.clone()]);
        let shared = shared.preferred();
        let second = diagnostic("rule-b", [shared.clone()]);
        let catalog = FixCatalog::build("abc", &[first.clone(), second]).unwrap();
        let default = catalog.plan(&FixSelection::default()).unwrap();
        assert_eq!(default.apply("abc").unwrap(), "Abc");
        assert_eq!(
            catalog
                .plan(&FixSelection::exact(
                    default.selected_fix_ids().iter().cloned()
                ))
                .unwrap(),
            default
        );
        assert!(matches!(
            catalog.plan(&FixSelection::exact([
                candidate_id(&catalog, "A"),
                candidate_id(&catalog, "B")
            ])),
            Err(FixPlanError::SelectedAlternatives {
                diagnostic_index: 0,
                ..
            })
        ));

        let second = diagnostic(
            "rule-b",
            [
                shared,
                DiagnosticFix::new("fallback", vec![edit(2, 3, "C")]),
            ],
        );
        let catalog = FixCatalog::build("abc", &[first, second]).unwrap();
        assert_eq!(
            catalog
                .plan(&FixSelection::default())
                .unwrap()
                .apply("abc")
                .unwrap(),
            "AbC"
        );
        assert_eq!(
            catalog
                .plan(&FixSelection::rules(["rule-b".to_owned()]))
                .unwrap()
                .apply("abc")
                .unwrap(),
            "aBc"
        );
    }

    #[test]
    fn default_selection_claims_eligible_diagnostics_before_visiting_them() {
        let first = DiagnosticFix::new("first", vec![edit(0, 1, "A")]);
        let second = DiagnosticFix::new("second", vec![edit(1, 2, "B")]);
        let diagnostics = [
            diagnostic("first", [first.clone()]),
            diagnostic("second", [second.clone()]),
            diagnostic("shared", [first, second.preferred()]),
        ];
        let catalog = FixCatalog::build("ab", &diagnostics).unwrap();
        assert_eq!(
            catalog
                .plan(&FixSelection::default())
                .unwrap()
                .apply("ab")
                .unwrap(),
            "Ab"
        );

        let selection = FixSelection::rules(["first".to_owned(), "second".to_owned()]);
        let plan = catalog.plan(&selection).unwrap();
        assert_eq!(plan.apply("ab").unwrap(), "AB");
        let exact = FixSelection {
            fix_ids: plan.selected_fix_ids().iter().cloned().collect(),
            ..selection
        };
        assert_eq!(catalog.plan(&exact).unwrap(), plan);
    }

    #[test]
    fn default_and_exact_plans_preserve_edit_boundary_semantics() {
        for (left, right, expected) in [
            (edit(1, 1, "Y"), edit(1, 1, "X"), Some("aXYbcd")),
            (edit(0, 2, "X"), edit(0, 0, "Y"), Some("YXcd")),
            (edit(0, 2, "X"), edit(2, 2, "Y"), Some("XYcd")),
            (edit(0, 2, "X"), edit(2, 4, "Y"), Some("XY")),
            (edit(0, 3, "X"), edit(1, 2, "Y"), None),
            (edit(0, 3, "X"), edit(1, 1, "Y"), None),
            (edit(0, 3, "X"), edit(0, 3, "Y"), None),
        ] {
            for (first, second) in [(&left, &right), (&right, &left)] {
                let catalog = FixCatalog::build(
                    "abcd",
                    &[
                        diagnostic("first", [DiagnosticFix::new("first", vec![first.clone()])]),
                        diagnostic(
                            "second",
                            [DiagnosticFix::new("second", vec![second.clone()])],
                        ),
                    ],
                )
                .unwrap();
                let first_id = candidate_id(&catalog, &first.replacement);
                let second_id = candidate_id(&catalog, &second.replacement);
                let plan = catalog.plan(&FixSelection::default()).unwrap();
                let exact =
                    catalog.plan(&FixSelection::exact([first_id.clone(), second_id.clone()]));
                let mut edits = vec![
                    CanonicalEdit::from_diagnostic(first),
                    CanonicalEdit::from_diagnostic(second),
                ];
                edits.sort();
                if let Some(expected) = expected {
                    assert_eq!(plan.apply("abcd").unwrap(), expected);
                    assert_eq!(exact.unwrap(), plan);
                    assert!(validate_canonical_edits("abcd", &edits).is_ok());
                } else {
                    assert_eq!(plan.selected_fix_ids(), std::slice::from_ref(&first_id));
                    assert_eq!(
                        plan.skipped_conflicts(),
                        &[SkippedFixConflict {
                            rule_id: "second".to_owned(),
                            fix_id: second_id,
                            conflicting_fix_id: first_id,
                        }]
                    );
                    assert!(matches!(
                        exact,
                        Err(FixPlanError::ConflictingExactFixes { .. })
                    ));
                    assert_eq!(
                        validate_canonical_edits("abcd", &edits),
                        Err("planned edits overlap")
                    );
                }
            }
        }

        let shared = edit(1, 1, "X");
        let catalog = FixCatalog::build(
            "abcd",
            &[
                diagnostic(
                    "first",
                    [DiagnosticFix::new(
                        "first",
                        vec![shared.clone(), edit(0, 1, "A")],
                    )],
                ),
                diagnostic(
                    "second",
                    [DiagnosticFix::new("second", vec![shared, edit(2, 3, "C")])],
                ),
            ],
        )
        .unwrap();
        let plan = catalog.plan(&FixSelection::default()).unwrap();
        assert_eq!(plan.edits().len(), 3);
        assert_eq!(plan.apply("abcd").unwrap(), "AXbCd");
    }

    #[test]
    fn default_selection_reports_the_earliest_accepted_conflict() {
        let catalog = FixCatalog::build(
            "abcde",
            &[
                diagnostic(
                    "first",
                    [DiagnosticFix::new("first", vec![edit(3, 3, "X")])],
                ),
                diagnostic(
                    "second",
                    [DiagnosticFix::new("second", vec![edit(1, 2, "Y")])],
                ),
                diagnostic(
                    "third",
                    [DiagnosticFix::new("third", vec![edit(0, 5, "Z")])],
                ),
            ],
        )
        .unwrap();
        let plan = catalog.plan(&FixSelection::default()).unwrap();
        assert_eq!(
            plan.skipped_conflicts(),
            &[SkippedFixConflict {
                rule_id: "third".to_owned(),
                fix_id: candidate_id(&catalog, "Z"),
                conflicting_fix_id: candidate_id(&catalog, "X"),
            }]
        );
    }

    #[test]
    fn default_selection_plans_and_applies_thousands_of_disjoint_edits() {
        let count = 5_000;
        let source = "ab".repeat(count);
        let diagnostics = (0..count)
            .rev()
            .map(|index| {
                diagnostic(
                    "rule",
                    [DiagnosticFix::new(
                        "uppercase",
                        vec![edit(2 * index, 2 * index + 1, "A")],
                    )],
                )
            })
            .collect::<Vec<_>>();
        let plan = FixCatalog::build(&source, &diagnostics)
            .unwrap()
            .plan(&FixSelection::default())
            .unwrap();
        assert_eq!(plan.selected_fix_ids().len(), count);
        assert!(plan.skipped_conflicts().is_empty());
        assert_eq!(plan.apply(&source).unwrap(), "Ab".repeat(count));
    }

    #[test]
    fn preferred_ties_are_broken_by_stable_fix_id() {
        let alternatives = diagnostic(
            "rule",
            [
                DiagnosticFix::new("one", vec![edit(0, 1, "one")]).preferred(),
                DiagnosticFix::new("two", vec![edit(0, 1, "two")]).preferred(),
            ],
        );
        let catalog = FixCatalog::build("a", &[alternatives]).expect("catalog");
        let expected = catalog
            .candidates()
            .map(|candidate| candidate.id().clone())
            .min()
            .expect("candidate");
        let plan = catalog.plan(&FixSelection::default()).expect("plan");

        assert_eq!(plan.selected_fix_ids(), &[expected]);
    }

    #[test]
    fn default_selection_reports_conflicts_and_tries_the_next_alternative() {
        let diagnostics = [
            diagnostic(
                "rule-a",
                [DiagnosticFix::new("first", vec![edit(0, 2, "A")]).preferred()],
            ),
            diagnostic(
                "rule-b",
                [
                    DiagnosticFix::new("conflict", vec![edit(1, 3, "B")]).preferred(),
                    DiagnosticFix::new("fallback", vec![edit(3, 4, "C")]),
                ],
            ),
        ];
        let catalog = FixCatalog::build("abcd", &diagnostics).expect("catalog");
        let conflicting_id = candidate_id(&catalog, "B");
        let plan = catalog.plan(&FixSelection::default()).expect("plan");

        assert_eq!(plan.selected_fix_ids().len(), 2);
        assert_eq!(plan.skipped_conflicts().len(), 1);
        assert_eq!(plan.skipped_conflicts()[0].rule_id, "rule-b");
        assert_eq!(plan.skipped_conflicts()[0].fix_id, conflicting_id);
        assert_eq!(plan.apply("abcd").expect("apply"), "AcC");
    }

    #[test]
    fn rule_selection_limits_default_candidates() {
        let diagnostics = [
            diagnostic("rule-a", [DiagnosticFix::new("a", vec![edit(0, 1, "A")])]),
            diagnostic("rule-b", [DiagnosticFix::new("b", vec![edit(1, 2, "B")])]),
        ];
        let catalog = FixCatalog::build("ab", &diagnostics).expect("catalog");
        let plan = catalog
            .plan(&FixSelection::rules(["rule-b".to_owned()]))
            .expect("plan");

        assert_eq!(plan.selected_fix_ids().len(), 1);
        assert_eq!(plan.apply("ab").expect("apply"), "aB");
    }

    #[test]
    fn exact_selection_rejects_two_alternatives_from_one_diagnostic() {
        let alternatives = diagnostic(
            "rule",
            [
                DiagnosticFix::new("left", vec![edit(0, 1, "L")]),
                DiagnosticFix::new("right", vec![edit(1, 2, "R")]),
            ],
        );
        let catalog = FixCatalog::build("ab", &[alternatives]).expect("catalog");
        let ids = catalog
            .candidates()
            .map(|candidate| candidate.id().clone())
            .collect::<Vec<_>>();
        let error = catalog
            .plan(&FixSelection::exact(ids))
            .expect_err("alternatives");

        assert!(matches!(error, FixPlanError::SelectedAlternatives { .. }));
    }

    #[test]
    fn exact_selection_rejects_cross_diagnostic_conflicts() {
        let diagnostics = [
            diagnostic(
                "rule-a",
                [DiagnosticFix::new("left", vec![edit(0, 2, "L")])],
            ),
            diagnostic(
                "rule-b",
                [DiagnosticFix::new("right", vec![edit(1, 3, "R")])],
            ),
        ];
        let catalog = FixCatalog::build("abc", &diagnostics).expect("catalog");
        let ids = catalog
            .candidates()
            .map(|candidate| candidate.id().clone())
            .collect::<Vec<_>>();
        let error = catalog
            .plan(&FixSelection::exact(ids))
            .expect_err("conflict");

        assert!(matches!(error, FixPlanError::ConflictingExactFixes { .. }));
    }

    #[test]
    fn exact_selection_must_be_eligible_for_selected_rules() {
        let catalog = FixCatalog::build(
            "a",
            &[diagnostic(
                "rule-a",
                [DiagnosticFix::new("fix", vec![edit(0, 1, "A")])],
            )],
        )
        .expect("catalog");
        let id = catalog.candidates().next().expect("candidate").id().clone();
        let selection = FixSelection {
            rule_ids: ["rule-b".to_owned()].into_iter().collect(),
            fix_ids: [id].into_iter().collect(),
        };

        assert!(matches!(
            catalog.plan(&selection),
            Err(FixPlanError::IneligibleFix { .. })
        ));
    }

    #[test]
    fn exact_selection_rejects_an_unknown_well_formed_id() {
        let catalog = FixCatalog::build("a", &[]).expect("catalog");
        let id = format!("{FIX_ID_PREFIX}{}", "0".repeat(64))
            .parse::<FixId>()
            .expect("well-formed id");

        assert!(matches!(
            catalog.plan(&FixSelection::exact([id])),
            Err(FixPlanError::UnknownFix { .. })
        ));
    }
}
