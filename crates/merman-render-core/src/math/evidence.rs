use std::sync::Arc;

use merman_model::family::DiagramFamilyId;
#[cfg(any(feature = "math-sha2", test))]
use sha2::{Digest as _, Sha256};

use crate::resources::{OperationWorkMeter, PreparedTextRetainedReservation};

#[cfg(any(feature = "math-sha2", test))]
const OCCURRENCE_KEY_DOMAIN: &[u8] = b"merman-prepared-math-occurrence-v1";
#[cfg(any(feature = "math-sha2", test))]
const PROJECTION_DOMAIN: &[u8] = b"merman-prepared-math-native-projection-v1";
pub const PREPARED_MATH_NATIVE_CLASS: &str = "merman-prepared-math-native";

/// Renderer-owned identity for one semantic math-label occurrence.
///
/// The value is safe to emit as an XML attribute and is never recovered from user-authored SVG.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PreparedMathOccurrenceId(Arc<str>);

impl PreparedMathOccurrenceId {
    pub fn indexed(family_id: DiagramFamilyId, role: &'static str, index: usize) -> Self {
        Self(Arc::from(format!("{}/{role}/{index}", family_id.as_str())))
    }

    #[cfg(any(feature = "math-sha2", test))]
    pub fn keyed(family_id: DiagramFamilyId, role: &'static str, key: &str) -> Self {
        let mut hasher = Sha256::new();
        update_len_prefixed(&mut hasher, OCCURRENCE_KEY_DOMAIN);
        update_len_prefixed(&mut hasher, family_id.as_str().as_bytes());
        update_len_prefixed(&mut hasher, role.as_bytes());
        update_len_prefixed(&mut hasher, key.as_bytes());
        let digest = hasher.finalize();
        let family = family_id.as_str();
        let suffix = "/sha256:";
        let mut id =
            String::with_capacity(family.len() + 1 + role.len() + suffix.len() + 2 * digest.len());
        id.push_str(family);
        id.push('/');
        id.push_str(role);
        id.push_str(suffix);
        merman_model::push_hex_lower(&mut id, &digest);
        Self(Arc::from(id))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PreparedMathProjectionFingerprint([u8; 32]);

#[cfg(any(feature = "math-sha2", test))]
impl PreparedMathProjectionFingerprint {
    pub fn from_projection(projection: &str) -> Self {
        let mut hasher = Sha256::new();
        update_len_prefixed(&mut hasher, PROJECTION_DOMAIN);
        update_len_prefixed(&mut hasher, projection.as_bytes());
        Self(hasher.finalize().into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedMathExpectation {
    occurrence_id: PreparedMathOccurrenceId,
    projection_fingerprint: Option<PreparedMathProjectionFingerprint>,
    fallback_source: Option<Arc<str>>,
    expected_emissions: usize,
}

impl PreparedMathExpectation {
    pub fn available(
        occurrence_id: PreparedMathOccurrenceId,
        projection_fingerprint: PreparedMathProjectionFingerprint,
        expected_emissions: usize,
    ) -> Self {
        Self {
            occurrence_id,
            projection_fingerprint: Some(projection_fingerprint),
            fallback_source: None,
            expected_emissions,
        }
    }

    pub fn unavailable(occurrence_id: PreparedMathOccurrenceId, expected_emissions: usize) -> Self {
        Self {
            occurrence_id,
            projection_fingerprint: None,
            fallback_source: None,
            expected_emissions,
        }
    }

    pub fn with_fallback_source(mut self, source: Arc<str>) -> Self {
        if self.projection_fingerprint.is_none() {
            self.fallback_source = Some(source);
        }
        self
    }

    pub fn fallback_source(&self) -> Option<&str> {
        self.fallback_source.as_deref()
    }

    pub fn occurrence_id(&self) -> &PreparedMathOccurrenceId {
        &self.occurrence_id
    }

    pub const fn projection_fingerprint(&self) -> Option<PreparedMathProjectionFingerprint> {
        self.projection_fingerprint
    }

    pub const fn expected_emissions(&self) -> usize {
        self.expected_emissions
    }

    fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            .saturating_add(self.occurrence_id.as_str().len())
            .saturating_add(self.fallback_source().map_or(0, str::len))
    }
}

/// Immutable renderer-owned expectations and native payloads for one rendered family artifact.
#[derive(Debug, Clone, Default)]
pub struct PreparedMathEvidenceLease {
    entries: Arc<[PreparedMathExpectation]>,
    native_projections: Arc<[Option<Arc<super::PreparedMathNativeProjection>>]>,
    entry_reservations: Arc<[Option<Arc<PreparedTextRetainedReservation>>]>,
    duplicate_occurrence_id: Option<PreparedMathOccurrenceId>,
    _retained_reservations: Arc<[PreparedTextRetainedReservation]>,
}

impl PartialEq for PreparedMathEvidenceLease {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries
    }
}

impl Eq for PreparedMathEvidenceLease {}

impl PreparedMathEvidenceLease {
    /// Binds only the prepared labels that the family writer will actually emit.
    #[doc(hidden)]
    pub fn for_labels<'a>(
        labels: impl IntoIterator<Item = (&'a super::PreparedMathLabel, usize)>,
        work: &Arc<OperationWorkMeter>,
    ) -> crate::Result<Self> {
        let mut entries = Vec::new();
        for (label, emissions) in labels {
            work.charge(1)?;
            let Some(expectation) = label.expectation(emissions) else {
                continue;
            };
            let projection = label.native_projection();
            let entry_bytes = Self::retained_entry_bytes(&expectation, projection.map(Arc::as_ref));
            let reservation = work.reserve_prepared_text_retained_bytes(entry_bytes)?;
            entries
                .try_reserve(1)
                .map_err(|_| work.arithmetic_overflow())?;
            entries.push((expectation, projection.cloned(), Some(reservation)));
        }
        if entries.is_empty() {
            return Ok(Self::default());
        }
        Ok(Self::with_entry_reservations(entries))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn new(
        entries: Vec<PreparedMathExpectation>,
        retained_reservations: Vec<PreparedTextRetainedReservation>,
    ) -> Self {
        Self::with_native_projections(
            entries.into_iter().map(|entry| (entry, None)).collect(),
            retained_reservations,
        )
    }

    pub fn with_native_projections(
        mut entries: Vec<(
            PreparedMathExpectation,
            Option<Arc<super::PreparedMathNativeProjection>>,
        )>,
        retained_reservations: Vec<PreparedTextRetainedReservation>,
    ) -> Self {
        if entries.is_empty() {
            return Self::default();
        }
        entries.sort_unstable_by(|left, right| left.0.occurrence_id().cmp(right.0.occurrence_id()));
        let duplicate_occurrence_id = entries
            .windows(2)
            .find(|entries| entries[0].0.occurrence_id() == entries[1].0.occurrence_id())
            .map(|entries| entries[0].0.occurrence_id().clone());
        let entry_reservations: Vec<Option<Arc<PreparedTextRetainedReservation>>> =
            vec![None; entries.len()];
        let (entries, native_projections): (Vec<_>, Vec<_>) = entries.into_iter().unzip();
        Self {
            entries: entries.into(),
            native_projections: native_projections.into(),
            entry_reservations: entry_reservations.into(),
            duplicate_occurrence_id,
            _retained_reservations: retained_reservations.into(),
        }
    }

    /// Constructs a lease binding each occurrence expectation to its own retained-byte reservation
    /// so filtering out unavailable entries releases dropped reservations immediately.
    #[doc(hidden)]
    pub fn with_entry_reservations(
        mut entries: Vec<(
            PreparedMathExpectation,
            Option<Arc<super::PreparedMathNativeProjection>>,
            Option<PreparedTextRetainedReservation>,
        )>,
    ) -> Self {
        if entries.is_empty() {
            return Self::default();
        }
        entries.sort_unstable_by(|left, right| left.0.occurrence_id().cmp(right.0.occurrence_id()));
        let duplicate_occurrence_id = entries
            .windows(2)
            .find(|entries| entries[0].0.occurrence_id() == entries[1].0.occurrence_id())
            .map(|entries| entries[0].0.occurrence_id().clone());
        let mut expectations = Vec::with_capacity(entries.len());
        let mut native_projections = Vec::with_capacity(entries.len());
        let mut entry_reservations = Vec::with_capacity(entries.len());
        for (expectation, projection, reservation) in entries {
            expectations.push(expectation);
            native_projections.push(projection);
            entry_reservations.push(reservation.map(Arc::new));
        }
        Self {
            entries: expectations.into(),
            native_projections: native_projections.into(),
            entry_reservations: entry_reservations.into(),
            duplicate_occurrence_id,
            _retained_reservations: Arc::from([]),
        }
    }

    pub fn entries(&self) -> &[PreparedMathExpectation] {
        &self.entries
    }

    #[doc(hidden)]
    pub fn without_unavailable(&self) -> Self {
        if self
            .entries
            .iter()
            .all(|entry| entry.projection_fingerprint().is_some())
        {
            return self.clone();
        }
        let mut entries = Vec::new();
        let mut native_projections = Vec::new();
        let mut entry_reservations = Vec::new();
        for ((entry, native), reservation) in self
            .entries
            .iter()
            .zip(self.native_projections.iter())
            .zip(self.entry_reservations.iter())
        {
            if entry.projection_fingerprint().is_some() {
                entries.push(entry.clone());
                native_projections.push(native.clone());
                entry_reservations.push(reservation.clone());
            }
        }
        if entries.is_empty() {
            return Self::default();
        }
        let duplicate_occurrence_id = entries
            .windows(2)
            .find(|pair| pair[0].occurrence_id() == pair[1].occurrence_id())
            .map(|pair| pair[0].occurrence_id().clone());
        Self {
            entries: entries.into(),
            native_projections: native_projections.into(),
            entry_reservations: entry_reservations.into(),
            duplicate_occurrence_id,
            _retained_reservations: Arc::clone(&self._retained_reservations),
        }
    }

    pub fn native_projection(&self, index: usize) -> Option<&super::PreparedMathNativeProjection> {
        self.native_projections.get(index)?.as_deref()
    }

    pub fn retained_entry_bytes(
        expectation: &PreparedMathExpectation,
        projection: Option<&super::PreparedMathNativeProjection>,
    ) -> usize {
        expectation
            .retained_bytes()
            .saturating_add(std::mem::size_of::<
                Option<Arc<super::PreparedMathNativeProjection>>,
            >())
            .saturating_add(
                projection.map_or(0, super::PreparedMathNativeProjection::retained_bytes),
            )
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn validate_unique_occurrences(&self) -> Result<(), String> {
        let Some(duplicate) = &self.duplicate_occurrence_id else {
            return Ok(());
        };
        Err(format!(
            "prepared-math evidence contains duplicate occurrence identity `{}`",
            duplicate.as_str()
        ))
    }

    pub fn expectation(
        &self,
        occurrence_id: &str,
    ) -> Result<Option<(usize, &PreparedMathExpectation)>, String> {
        self.validate_unique_occurrences()?;
        Ok(self
            .entries
            .binary_search_by(|entry| entry.occurrence_id().as_str().cmp(occurrence_id))
            .ok()
            .map(|index| (index, &self.entries[index])))
    }
}

#[cfg(any(feature = "math-sha2", test))]
pub(super) fn update_len_prefixed(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semantic_occurrence_ids_are_stable_and_attribute_safe() {
        let indexed =
            PreparedMathOccurrenceId::indexed(DiagramFamilyId::FLOWCHART, "edge-label", 17);
        let keyed = PreparedMathOccurrenceId::keyed(
            DiagramFamilyId::SEQUENCE,
            "block-label",
            "critical \0 λ",
        );

        assert_eq!(indexed.as_str(), "flowchart/edge-label/17");
        assert!(keyed.as_str().starts_with("sequence/block-label/sha256:"));
        assert!(
            keyed
                .as_str()
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"/-:".contains(&byte))
        );
    }

    #[test]
    fn projection_fingerprint_is_domain_separated_and_content_sensitive() {
        assert_ne!(
            PreparedMathProjectionFingerprint::from_projection("<g><path/></g>"),
            PreparedMathProjectionFingerprint::from_projection("<g><rect/></g>")
        );
    }

    #[test]
    fn without_unavailable_returns_empty_default_and_releases_dropped_reservations() {
        use crate::resources::RenderResourcePolicy;

        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        let unavailable_id =
            PreparedMathOccurrenceId::indexed(DiagramFamilyId::FLOWCHART, "node-label", 0);
        let available_id =
            PreparedMathOccurrenceId::indexed(DiagramFamilyId::FLOWCHART, "node-label", 1);

        // When all entries fall back, filtering drops all reservations cleanly.
        let r0 = meter.reserve_prepared_text_retained_bytes(128).unwrap();
        let all_unavailable = PreparedMathEvidenceLease::with_entry_reservations(vec![(
            PreparedMathExpectation::unavailable(unavailable_id.clone(), 1)
                .with_fallback_source(Arc::from("$$x$$")),
            None,
            Some(r0),
        )]);
        assert_eq!(meter.prepared_text_retained_bytes(), 128);
        let filtered_empty = all_unavailable.without_unavailable();
        assert!(filtered_empty.is_empty());
        drop(all_unavailable);
        assert_eq!(meter.prepared_text_retained_bytes(), 0);
        drop(filtered_empty);

        // In mixed leases, only surviving entry reservations stay retained.
        let r_drop = meter.reserve_prepared_text_retained_bytes(200).unwrap();
        let r_keep = meter.reserve_prepared_text_retained_bytes(300).unwrap();
        let mixed = PreparedMathEvidenceLease::with_entry_reservations(vec![
            (
                PreparedMathExpectation::unavailable(unavailable_id, 1)
                    .with_fallback_source(Arc::from("$$x$$")),
                None,
                Some(r_drop),
            ),
            (
                PreparedMathExpectation::available(
                    available_id,
                    PreparedMathProjectionFingerprint::from_projection("<g/>"),
                    1,
                ),
                None,
                Some(r_keep),
            ),
        ]);
        assert_eq!(meter.prepared_text_retained_bytes(), 500);
        let filtered_mixed = mixed.without_unavailable();
        assert_eq!(filtered_mixed.entries().len(), 1);
        drop(mixed);
        assert_eq!(meter.prepared_text_retained_bytes(), 300);
        drop(filtered_mixed);
        assert_eq!(meter.prepared_text_retained_bytes(), 0);
    }
}
