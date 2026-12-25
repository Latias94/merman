//! Operation-local prepared browser math for Sequence layout and SVG emission.

use std::cell::RefCell;
use std::sync::Arc;

use rustc_hash::FxHashMap;

use merman_model::family::DiagramFamilyId;
use merman_render_core::{
    math::{
        ConfiguredMathBackend, MathPreparationOutcome, MathPreparationUnavailable,
        PrepareMathLabelRequest, PreparedMathEvidenceLease, PreparedMathExpectation,
        PreparedMathLabel, PreparedMathOccurrenceId,
    },
    resources::{OperationWorkError, OperationWorkMeter, PreparedTextRetainedReservation},
    text::TextMeasurer,
};

use super::SequenceTerminalTextStyle;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SequenceMathOccurrence {
    Actor(usize),
    HiddenActor(usize),
    Message(usize),
    Note(usize),
    BlockLabel(String),
}

impl SequenceMathOccurrence {
    fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>().saturating_add(match self {
            Self::BlockLabel(label) => label.len(),
            Self::Actor(_) | Self::HiddenActor(_) | Self::Message(_) | Self::Note(_) => 0,
        })
    }

    fn prepared_math_occurrence_id(&self) -> PreparedMathOccurrenceId {
        match self {
            Self::Actor(index) => {
                PreparedMathOccurrenceId::indexed(DiagramFamilyId::SEQUENCE, "actor-label", *index)
            }
            Self::HiddenActor(index) => PreparedMathOccurrenceId::indexed(
                DiagramFamilyId::SEQUENCE,
                "hidden-actor-label",
                *index,
            ),
            Self::Message(index) => PreparedMathOccurrenceId::indexed(
                DiagramFamilyId::SEQUENCE,
                "message-label",
                *index,
            ),
            Self::Note(index) => {
                PreparedMathOccurrenceId::indexed(DiagramFamilyId::SEQUENCE, "note-label", *index)
            }
            Self::BlockLabel(key) => {
                #[cfg(feature = "diagram-sequence")]
                {
                    PreparedMathOccurrenceId::keyed(DiagramFamilyId::SEQUENCE, "block-label", key)
                }
                #[cfg(not(feature = "diagram-sequence"))]
                {
                    let _ = key;
                    PreparedMathOccurrenceId::indexed(DiagramFamilyId::SEQUENCE, "block-label", 0)
                }
            }
        }
    }
}

#[derive(Debug)]
struct SequencePreparedMathEntry {
    occurrence_id: PreparedMathOccurrenceId,
    source: Arc<str>,
    outcome: MathPreparationOutcome,
    expected_terminal_emissions: usize,
    retained_reservation: RefCell<Option<PreparedTextRetainedReservation>>,
}

impl SequencePreparedMathEntry {
    fn owner_retained_bytes(occurrence: &SequenceMathOccurrence, source: &str) -> usize {
        std::mem::size_of::<Self>()
            .checked_add(source.len())
            .and_then(|bytes| bytes.checked_add(occurrence.retained_bytes()))
            .unwrap_or(usize::MAX)
    }

    fn retained_bytes_without_reservation(
        occurrence: &SequenceMathOccurrence,
        occurrence_id: &PreparedMathOccurrenceId,
        source: &str,
        outcome: &MathPreparationOutcome,
    ) -> usize {
        let owner_bytes = Self::owner_retained_bytes(occurrence, source);
        outcome.prepared().map_or_else(
            || owner_bytes.saturating_add(occurrence_id.as_str().len()),
            |artifact| owner_bytes.saturating_add(artifact.retained_bytes()),
        )
    }

    fn terminal_expectation(&self) -> Option<PreparedMathExpectation> {
        let expected_emissions = self.expected_terminal_emissions;
        if expected_emissions == 0 {
            return None;
        }
        match &self.outcome {
            MathPreparationOutcome::Prepared(prepared) => prepared.expectation(expected_emissions),
            MathPreparationOutcome::Unavailable(MathPreparationUnavailable::NotMath) => None,
            MathPreparationOutcome::Unavailable(_) => Some(
                PreparedMathExpectation::unavailable(
                    self.occurrence_id.clone(),
                    expected_emissions,
                )
                .with_fallback_source(Arc::clone(&self.source)),
            ),
        }
    }

    fn take_terminal_reservation(&self) -> Option<PreparedTextRetainedReservation> {
        let expectation = self.terminal_expectation()?;
        let mut reservation = self.retained_reservation.borrow_mut().take()?;
        let projection = self
            .outcome
            .prepared()
            .and_then(PreparedMathLabel::native_projection)
            .map(Arc::as_ref);
        reservation.reconcile_downward(PreparedMathEvidenceLease::retained_entry_bytes(
            &expectation,
            projection,
        ));
        Some(reservation)
    }
}

#[derive(Debug, Default)]
pub struct SequenceMathSidecar {
    entries: FxHashMap<SequenceMathOccurrence, SequencePreparedMathEntry>,
}

impl SequenceMathSidecar {
    #[cfg(all(test, feature = "diagram-sequence"))]
    pub(crate) fn get_for_occurrence(
        &self,
        occurrence: &SequenceMathOccurrence,
    ) -> Option<&PreparedMathLabel> {
        self.entries
            .get(occurrence)
            .and_then(|entry| entry.outcome.prepared())
    }

    pub fn terminal_for_occurrence(
        &self,
        occurrence: &SequenceMathOccurrence,
    ) -> Option<&PreparedMathLabel> {
        let entry = self.entries.get(occurrence)?;
        let artifact = entry.outcome.prepared()?;
        Some(artifact)
    }

    pub fn terminal(
        &self,
        occurrence: &SequenceMathOccurrence,
        source: &str,
    ) -> Option<&PreparedMathLabel> {
        let entry = self
            .entries
            .get(occurrence)
            .filter(|entry| entry.source.as_ref() == source)?;
        let artifact = entry.outcome.prepared()?;
        Some(artifact)
    }

    pub fn declined_occurrence_id(
        &self,
        occurrence: &SequenceMathOccurrence,
    ) -> Option<&PreparedMathOccurrenceId> {
        let entry = self.entries.get(occurrence)?;
        (entry.expected_terminal_emissions > 0
            && matches!(
                entry.outcome,
                MathPreparationOutcome::Unavailable(reason)
                    if reason != MathPreparationUnavailable::NotMath
            ))
        .then_some(&entry.occurrence_id)
    }

    pub fn declined_occurrence_id_for_source(
        &self,
        occurrence: &SequenceMathOccurrence,
        source: &str,
    ) -> Option<&PreparedMathOccurrenceId> {
        let entry = self
            .entries
            .get(occurrence)
            .filter(|entry| entry.source.as_ref() == source)?;
        (entry.expected_terminal_emissions > 0
            && matches!(
                entry.outcome,
                MathPreparationOutcome::Unavailable(reason)
                    if reason != MathPreparationUnavailable::NotMath
            ))
        .then_some(&entry.occurrence_id)
    }

    pub fn prepared_math_evidence(&self) -> PreparedMathEvidenceLease {
        let entries = self
            .entries
            .values()
            .filter_map(|entry| {
                Some((
                    entry.terminal_expectation()?,
                    entry
                        .outcome
                        .prepared()
                        .and_then(PreparedMathLabel::native_projection)
                        .cloned(),
                    entry.take_terminal_reservation(),
                ))
            })
            .collect();
        PreparedMathEvidenceLease::with_entry_reservations(entries)
    }

    #[cfg(all(test, feature = "diagram-sequence"))]
    pub(crate) fn get_arc(
        &self,
        occurrence: &SequenceMathOccurrence,
        source: &str,
    ) -> Option<&Arc<PreparedMathLabel>> {
        let entry = self
            .entries
            .get(occurrence)
            .filter(|entry| entry.source.as_ref() == source)?;
        match &entry.outcome {
            MathPreparationOutcome::Prepared(artifact) => Some(artifact),
            MathPreparationOutcome::Unavailable(_) => None,
        }
    }

    #[cfg(all(test, feature = "diagram-sequence"))]
    pub(crate) fn unavailable_reason(
        &self,
        occurrence: &SequenceMathOccurrence,
    ) -> Option<MathPreparationUnavailable> {
        self.entries
            .get(occurrence)
            .and_then(|entry| entry.outcome.unavailable_reason())
    }
}

pub(crate) trait SequenceMathArtifactStore {
    fn prepare_or_get(
        &self,
        occurrence: SequenceMathOccurrence,
        source: &str,
        terminal: SequenceTerminalTextStyle<'_>,
    ) -> Option<Arc<PreparedMathLabel>>;
}

impl SequenceMathArtifactStore for SequenceMathSidecar {
    fn prepare_or_get(
        &self,
        occurrence: SequenceMathOccurrence,
        source: &str,
        _terminal: SequenceTerminalTextStyle<'_>,
    ) -> Option<Arc<PreparedMathLabel>> {
        let entry = self
            .entries
            .get(&occurrence)
            .filter(|entry| entry.source.as_ref() == source)?;
        match &entry.outcome {
            MathPreparationOutcome::Prepared(artifact) => Some(Arc::clone(artifact)),
            MathPreparationOutcome::Unavailable(_) => None,
        }
    }
}

pub(crate) struct SequenceMathSidecarBuilder<'a> {
    backend: Option<ConfiguredMathBackend>,
    config: merman_model::presentation::PresentationConfig,
    text_measurer: &'a dyn TextMeasurer,
    work_meter: Arc<OperationWorkMeter>,
    compact_math: Option<merman_render_core::math::NativeMathFallbackPolicy>,
    actor_terminal_emissions: usize,
    entries: RefCell<FxHashMap<SequenceMathOccurrence, SequencePreparedMathEntry>>,
    error: RefCell<Option<OperationWorkError>>,
}

impl<'a> SequenceMathSidecarBuilder<'a> {
    pub(crate) fn new(
        backend: Option<&ConfiguredMathBackend>,
        config: &merman_model::presentation::PresentationConfig,
        text_measurer: &'a dyn TextMeasurer,
        work_meter: Arc<OperationWorkMeter>,
    ) -> Self {
        Self {
            backend: backend.cloned(),
            config: config.clone(),
            text_measurer,
            work_meter,
            compact_math: None,
            actor_terminal_emissions: 1,
            entries: RefCell::new(FxHashMap::default()),
            error: RefCell::new(None),
        }
    }

    pub(crate) fn with_compact_math(
        mut self,
        policy: Option<merman_render_core::math::NativeMathFallbackPolicy>,
    ) -> Self {
        self.compact_math = policy;
        self
    }

    pub(crate) fn with_actor_terminal_emissions(mut self, expected_emissions: usize) -> Self {
        debug_assert!(expected_emissions > 0);
        self.actor_terminal_emissions = expected_emissions;
        self
    }

    pub(crate) fn prepare(
        &self,
        occurrence: SequenceMathOccurrence,
        source: &str,
        terminal: SequenceTerminalTextStyle<'_>,
    ) -> Option<Arc<PreparedMathLabel>> {
        if self.error.borrow().is_some() || !source.contains("$$") {
            return None;
        }
        if let Some(entry) = self.entries.borrow().get(&occurrence) {
            debug_assert_eq!(
                entry.source.as_ref(),
                source,
                "one Sequence math occurrence must bind one effective source"
            );
            return match &entry.outcome {
                MathPreparationOutcome::Prepared(artifact) => Some(Arc::clone(artifact)),
                MathPreparationOutcome::Unavailable(_) => None,
            };
        }

        let owner_retained_bytes =
            SequencePreparedMathEntry::owner_retained_bytes(&occurrence, source);
        let occurrence_id = occurrence.prepared_math_occurrence_id();
        let shared_source: Arc<str> = Arc::from(source);
        let outcome = match self.backend.as_ref() {
            Some(backend) => match backend.prepare(
                PrepareMathLabelRequest::sequence(
                    &shared_source,
                    &self.config,
                    terminal.text_style,
                    terminal.foreground,
                )
                .with_text_measurer(self.text_measurer)
                .with_native_vectors(self.compact_math)
                .with_occurrence_id(&occurrence_id)
                .with_shared_source(&shared_source)
                .with_owner_retained_bytes(owner_retained_bytes),
                &self.work_meter,
            ) {
                Ok(outcome) => outcome,
                Err(error) => {
                    self.record_error(error);
                    return None;
                }
            },
            None => {
                MathPreparationOutcome::Unavailable(MathPreparationUnavailable::BackendUnavailable)
            }
        };
        let retained_bytes = SequencePreparedMathEntry::retained_bytes_without_reservation(
            &occurrence,
            &occurrence_id,
            &shared_source,
            &outcome,
        );
        let reservation = match self
            .work_meter
            .reserve_prepared_text_retained_bytes(retained_bytes)
        {
            Ok(reservation) => reservation,
            Err(error) => {
                self.record_error(OperationWorkError::ResourceLimitExceeded(error));
                return None;
            }
        };
        let prepared = match &outcome {
            MathPreparationOutcome::Prepared(artifact) => Some(Arc::clone(artifact)),
            MathPreparationOutcome::Unavailable(_) => None,
        };
        // Freeze semantic terminal cardinality during preparation. Terminal writers may only emit
        // the occurrence marker; they must not be able to manufacture their own expectation.
        let expected_terminal_emissions = match &occurrence {
            SequenceMathOccurrence::Actor(_) => self.actor_terminal_emissions,
            SequenceMathOccurrence::HiddenActor(_) => 0,
            SequenceMathOccurrence::Message(_)
            | SequenceMathOccurrence::Note(_)
            | SequenceMathOccurrence::BlockLabel(_) => 1,
        };
        self.entries.borrow_mut().insert(
            occurrence,
            SequencePreparedMathEntry {
                occurrence_id,
                source: shared_source,
                outcome,
                expected_terminal_emissions,
                retained_reservation: RefCell::new(Some(reservation)),
            },
        );
        prepared
    }

    pub(crate) fn get(
        &self,
        occurrence: &SequenceMathOccurrence,
        source: &str,
    ) -> Option<Arc<PreparedMathLabel>> {
        let entries = self.entries.borrow();
        let entry = entries
            .get(occurrence)
            .filter(|entry| entry.source.as_ref() == source)?;
        match &entry.outcome {
            MathPreparationOutcome::Prepared(artifact) => Some(Arc::clone(artifact)),
            MathPreparationOutcome::Unavailable(_) => None,
        }
    }

    pub(crate) fn finish(self) -> Result<SequenceMathSidecar, OperationWorkError> {
        if let Some(error) = self.error.into_inner() {
            return Err(error);
        }
        Ok(SequenceMathSidecar {
            entries: self.entries.into_inner(),
        })
    }

    fn record_error(&self, error: OperationWorkError) {
        let mut recorded = self.error.borrow_mut();
        if recorded.is_none() {
            *recorded = Some(error);
        }
    }

    #[cfg(all(test, feature = "diagram-sequence"))]
    fn retained_bytes(&self) -> usize {
        self.entries
            .borrow()
            .values()
            .filter_map(|entry| {
                entry
                    .retained_reservation
                    .borrow()
                    .as_ref()
                    .map(PreparedTextRetainedReservation::retained_bytes)
            })
            .sum()
    }
}

impl SequenceMathArtifactStore for SequenceMathSidecarBuilder<'_> {
    fn prepare_or_get(
        &self,
        occurrence: SequenceMathOccurrence,
        source: &str,
        terminal: SequenceTerminalTextStyle<'_>,
    ) -> Option<Arc<PreparedMathLabel>> {
        self.prepare(occurrence, source, terminal)
    }
}

#[cfg(all(test, feature = "diagram-sequence"))]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use merman_render_core::{
        math::{MathRenderer, NoopMathRenderer},
        resources::{RenderResourcePolicy, ResourceLimitId},
        text::{DeterministicTextMeasurer, TextMetrics, TextStyle},
    };

    use super::*;

    #[derive(Debug)]
    struct CountingSequenceMathRenderer {
        prepare_calls: Arc<AtomicUsize>,
    }

    impl MathRenderer for CountingSequenceMathRenderer {
        fn render_html_label(
            &self,
            text: &str,
            _config: &merman_model::presentation::PresentationConfig,
        ) -> Option<String> {
            Some(format!("<span>{text}</span>"))
        }

        fn measure_sequence_html_label_with_style(
            &self,
            _text: &str,
            _config: &merman_model::presentation::PresentationConfig,
            _style: &TextStyle,
        ) -> Option<TextMetrics> {
            self.prepare_calls.fetch_add(1, Ordering::SeqCst);
            Some(TextMetrics {
                width: 42.0,
                height: 53.0,
                line_count: 2,
            })
        }
    }

    fn terminal(style: &TextStyle) -> SequenceTerminalTextStyle<'_> {
        SequenceTerminalTextStyle {
            text_style: style,
            foreground: "#67e8f9",
        }
    }

    #[test]
    fn one_occurrence_prepares_once_and_layout_writer_share_the_same_arc() {
        let calls = Arc::new(AtomicUsize::new(0));
        let backend = ConfiguredMathBackend::external(Arc::new(CountingSequenceMathRenderer {
            prepare_calls: Arc::clone(&calls),
        }));
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        let text_measurer = DeterministicTextMeasurer::default();
        let builder = SequenceMathSidecarBuilder::new(
            Some(&backend),
            &merman_model::presentation::PresentationConfig::default(),
            &text_measurer,
            Arc::clone(&meter),
        );
        let style = TextStyle {
            font_size: 27.0,
            ..TextStyle::default()
        };
        let occurrence = SequenceMathOccurrence::Message(3);

        let layout = builder
            .prepare(occurrence.clone(), "$$x$$<br>$$y$$", terminal(&style))
            .unwrap();
        let repeated = builder
            .prepare(occurrence.clone(), "$$x$$<br>$$y$$", terminal(&style))
            .unwrap();
        assert!(Arc::ptr_eq(&layout, &repeated));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(layout.max_line_height_px(), 26.5);
        assert!(layout.browser_xhtml().contains("font-size:27px"));
        assert!(layout.browser_xhtml().contains("color:#67e8f9"));
        assert_eq!(
            crate::preparation::measure_prepared_sequence_math_label(
                Some(layout.as_ref()),
                &style,
                crate::preparation::SequenceMathHeightMode::Draw,
                crate::preparation::SequenceOperationCheckpoints::for_layout(meter.as_ref()).text(),
            )
            .expect("prepared multiline math dimensions")
            .expect("prepared multiline math dimensions")
            .1,
            53.0,
            "the terminal bound must contain the complete multiline native projection"
        );

        let sidecar = builder.finish().unwrap();
        let writer = sidecar.get_arc(&occurrence, "$$x$$<br>$$y$$").unwrap();
        assert!(Arc::ptr_eq(&layout, writer));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        drop(sidecar);
        assert_eq!(meter.prepared_text_retained_bytes(), 0);
    }

    #[test]
    fn exact_retained_ceiling_succeeds_and_one_byte_short_releases_everything() {
        let calls = Arc::new(AtomicUsize::new(0));
        let backend = ConfiguredMathBackend::external(Arc::new(CountingSequenceMathRenderer {
            prepare_calls: calls,
        }));
        let config = merman_model::presentation::PresentationConfig::default();
        let style = TextStyle::default();
        let text_measurer = DeterministicTextMeasurer::default();
        let measuring_meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        let measuring = SequenceMathSidecarBuilder::new(
            Some(&backend),
            &config,
            &text_measurer,
            Arc::clone(&measuring_meter),
        );
        let occurrence = SequenceMathOccurrence::BlockLabel("block-".repeat(256));
        measuring.prepare(occurrence.clone(), "$$x$$", terminal(&style));
        let exact_bytes = measuring.retained_bytes();
        assert!(
            exact_bytes
                >= std::mem::size_of::<SequenceMathOccurrence>()
                    + "block-".len() * 256
                    + "$$x$$".len()
        );
        drop(measuring);
        assert_eq!(measuring_meter.prepared_text_retained_bytes(), 0);

        let exact_policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxPreparedTextRetainedBytes, exact_bytes)
            .unwrap();
        let exact_meter = Arc::new(OperationWorkMeter::new(exact_policy));
        let exact = SequenceMathSidecarBuilder::new(
            Some(&backend),
            &config,
            &text_measurer,
            Arc::clone(&exact_meter),
        );
        assert!(
            exact
                .prepare(occurrence.clone(), "$$x$$", terminal(&style),)
                .is_some()
        );
        drop(exact);
        assert_eq!(exact_meter.prepared_text_retained_bytes(), 0);

        let short_policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(
                ResourceLimitId::MaxPreparedTextRetainedBytes,
                exact_bytes - 1,
            )
            .unwrap();
        let short_meter = Arc::new(OperationWorkMeter::new(short_policy));
        let short = SequenceMathSidecarBuilder::new(
            Some(&backend),
            &config,
            &text_measurer,
            Arc::clone(&short_meter),
        );
        assert!(
            short
                .prepare(occurrence, "$$x$$", terminal(&style),)
                .is_none()
        );
        assert!(matches!(
            short.finish(),
            Err(OperationWorkError::ResourceLimitExceeded(_))
        ));
        assert_eq!(short_meter.prepared_text_retained_bytes(), 0);
    }

    #[test]
    fn plain_sequence_occurrences_do_not_call_or_retain_the_math_backend() {
        let calls = Arc::new(AtomicUsize::new(0));
        let backend = ConfiguredMathBackend::external(Arc::new(CountingSequenceMathRenderer {
            prepare_calls: Arc::clone(&calls),
        }));
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        let text_measurer = DeterministicTextMeasurer::default();
        let builder = SequenceMathSidecarBuilder::new(
            Some(&backend),
            &merman_model::presentation::PresentationConfig::default(),
            &text_measurer,
            Arc::clone(&meter),
        );

        for index in 0..128 {
            assert!(
                builder
                    .prepare(
                        SequenceMathOccurrence::Message(index),
                        "ordinary message text",
                        terminal(&TextStyle::default()),
                    )
                    .is_none()
            );
        }

        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(builder.retained_bytes(), 0);
        drop(builder.finish().expect("plain sidecar"));
        assert_eq!(meter.prepared_text_retained_bytes(), 0);
    }

    #[test]
    fn declined_sequence_math_retains_its_reason_without_writer_reentry() {
        let backend = ConfiguredMathBackend::external(Arc::new(NoopMathRenderer));
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        let text_measurer = DeterministicTextMeasurer::default();
        let builder = SequenceMathSidecarBuilder::new(
            Some(&backend),
            &merman_model::presentation::PresentationConfig::default(),
            &text_measurer,
            Arc::clone(&meter),
        );

        assert!(
            builder
                .prepare(
                    SequenceMathOccurrence::Message(0),
                    "$$x$$",
                    terminal(&TextStyle::default()),
                )
                .is_none()
        );
        assert!(builder.retained_bytes() > 0);
        let sidecar = builder.finish().expect("declined sidecar");
        assert_eq!(
            sidecar.unavailable_reason(&SequenceMathOccurrence::Message(0)),
            Some(MathPreparationUnavailable::BackendDeclined)
        );
        assert!(
            sidecar
                .get_for_occurrence(&SequenceMathOccurrence::Message(0))
                .is_none()
        );
        let evidence = sidecar.prepared_math_evidence();
        assert_eq!(evidence.entries().len(), 1);
        assert_eq!(evidence.entries()[0].expected_emissions(), 1);
        assert!(evidence.entries()[0].projection_fingerprint().is_none());
        drop(sidecar);
        assert!(meter.prepared_text_retained_bytes() > 0);
        drop(evidence);
        assert_eq!(meter.prepared_text_retained_bytes(), 0);
    }

    #[test]
    fn mirrored_actor_expectation_is_owned_by_preparation_not_writer_reentry() {
        let backend = ConfiguredMathBackend::external(Arc::new(NoopMathRenderer));
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        let text_measurer = DeterministicTextMeasurer::default();
        let builder = SequenceMathSidecarBuilder::new(
            Some(&backend),
            &merman_model::presentation::PresentationConfig::default(),
            &text_measurer,
            Arc::clone(&meter),
        )
        .with_actor_terminal_emissions(2);

        assert!(
            builder
                .prepare(
                    SequenceMathOccurrence::HiddenActor(0),
                    "$$hidden$$",
                    terminal(&TextStyle::default()),
                )
                .is_none()
        );
        assert!(
            builder
                .prepare(
                    SequenceMathOccurrence::Actor(0),
                    "$$x$$",
                    terminal(&TextStyle::default()),
                )
                .is_none()
        );

        let sidecar = builder.finish().expect("declined mirrored actor sidecar");
        assert_eq!(
            sidecar.entries[&SequenceMathOccurrence::HiddenActor(0)].expected_terminal_emissions,
            0
        );
        let evidence = sidecar.prepared_math_evidence();
        assert_eq!(evidence.entries().len(), 1);
        assert_eq!(evidence.entries()[0].expected_emissions(), 2);
        drop(sidecar);
        drop(evidence);
        assert_eq!(meter.prepared_text_retained_bytes(), 0);
    }

    #[cfg(feature = "math")]
    #[test]
    fn native_payload_and_its_reservation_survive_the_sidecar_until_the_last_lease() {
        let backend = ConfiguredMathBackend::compiled_ratex();
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        let text_measurer = DeterministicTextMeasurer::default();
        let builder = SequenceMathSidecarBuilder::new(
            Some(&backend),
            &merman_model::presentation::PresentationConfig::default(),
            &text_measurer,
            Arc::clone(&meter),
        )
        .with_actor_terminal_emissions(2);
        let prepared = builder
            .prepare(
                SequenceMathOccurrence::Actor(0),
                "$$x$$",
                terminal(&TextStyle::default()),
            )
            .expect("prepare native actor math");
        let payload = Arc::downgrade(prepared.native_projection().unwrap());
        let sidecar = builder.finish().expect("native actor sidecar");
        let evidence = sidecar.prepared_math_evidence();
        let retained = PreparedMathEvidenceLease::retained_entry_bytes(
            &evidence.entries()[0],
            evidence.native_projection(0),
        );
        assert_eq!(evidence.entries()[0].expected_emissions(), 2);
        assert_eq!(meter.prepared_text_retained_bytes(), retained);

        drop(prepared);
        drop(sidecar);
        assert!(payload.upgrade().is_some());
        assert_eq!(meter.prepared_text_retained_bytes(), retained);
        let cloned = evidence.clone();
        drop(evidence);
        assert!(payload.upgrade().is_some());
        assert_eq!(meter.prepared_text_retained_bytes(), retained);

        drop(cloned);
        assert!(payload.upgrade().is_none());
        assert_eq!(meter.prepared_text_retained_bytes(), 0);
    }
}
