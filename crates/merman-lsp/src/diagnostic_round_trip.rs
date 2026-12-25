use crate::client_profile::ClientProtocolProfile;
#[cfg(feature = "fixes")]
use crate::code_actions::source_fix_all_code_action;
use crate::code_actions::{
    allows_quickfix, allows_source_fix_all, append_action_diagnostic, code_action_for_server_fix,
};
use crate::diagnostics::editor_diagnostic_to_lsp_with_data;
use crate::protocol::{DiagnosticIdentityData, range_to_lsp};
use crate::snapshot::{
    AnalysisResultIdentity, DiagnosticGeneration, DocumentEpoch, DocumentSnapshot,
};
use merman_analysis::{
    AnalysisCancellationToken, AnalysisCancelled, AnalysisPayload, DiagnosticFix,
};
use merman_editor_core::{EditorDiagnostic, analysis_diagnostic_to_editor};
use sha2::{Digest as _, Sha256};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::mem::size_of;
use tower_lsp_server::ls_types::{
    CodeActionOrCommand, CodeActionParams, CodeActionResponse, Diagnostic, NumberOrString, Uri,
};

const DIAGNOSTIC_ID_PREFIX: &str = "m1";
const UNAVAILABLE_DIAGNOSTIC_ID_PREFIX: &str = "u2";
const UNAVAILABLE_RESULT_ID_PREFIX: &str = "ur2";
const UNAVAILABLE_URI_DIGEST_DOMAIN: &[u8] = b"merman-unavailable-diagnostic-uri-v1\0";

/// One immutable server-owned diagnostic result projection and its optional fix provenance.
#[derive(Debug)]
pub(crate) struct DiagnosticRoundTrip {
    scope: DiagnosticResultScope,
    diagnostics: Box<[EditorDiagnostic]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DiagnosticResultScope {
    uri: Uri,
    document_epoch: DocumentEpoch,
    document_version: i32,
    source: DiagnosticResultSource,
    diagnostic_generation: DiagnosticGeneration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiagnosticResultSource {
    Analysis(AnalysisResultIdentity),
    Unavailable(UnavailableDiagnosticSource),
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub(crate) enum UnavailableDiagnosticSource {
    AnalysisRejected,
    ResourceLimited,
    Discarded,
    SyncLostInvalidIncrementalRange,
    SyncLostSourceUnavailable,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
struct ServerDiagnosticId {
    analysis_result_identity: AnalysisResultIdentity,
    document_epoch: DocumentEpoch,
    diagnostic_generation: DiagnosticGeneration,
    ordinal: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SharedFixIdentity {
    edits_ptr: usize,
    edits_len: usize,
    title: String,
    is_preferred: bool,
}

impl DiagnosticRoundTrip {
    #[cfg(all(test, feature = "fixes"))]
    pub(crate) fn has_fixes_for_test(&self) -> bool {
        self.diagnostics.iter().any(|diagnostic| {
            diagnostic
                .data
                .as_ref()
                .is_some_and(|data| !data.fixes.is_empty())
        })
    }

    pub(crate) fn build(
        snapshot: &DocumentSnapshot,
        document_epoch: DocumentEpoch,
        diagnostic_generation: DiagnosticGeneration,
        payload: &AnalysisPayload,
        cancellation: &AnalysisCancellationToken,
    ) -> Result<Self, AnalysisCancelled> {
        cancellation.checkpoint()?;
        let mut diagnostics = Vec::with_capacity(payload.diagnostics.len());
        for (index, diagnostic) in payload.diagnostics.iter().enumerate() {
            if index.is_multiple_of(128) {
                cancellation.checkpoint()?;
            }
            diagnostics.push(analysis_diagnostic_to_editor(diagnostic));
        }
        cancellation.checkpoint()?;
        Ok(Self {
            scope: DiagnosticResultScope {
                uri: snapshot.uri().clone(),
                document_epoch,
                document_version: snapshot.version(),
                source: DiagnosticResultSource::Analysis(snapshot.analysis_result_identity()),
                diagnostic_generation,
            },
            diagnostics: diagnostics.into_boxed_slice(),
        })
    }

    pub(crate) fn build_unavailable(
        uri: Uri,
        document_epoch: DocumentEpoch,
        document_version: i32,
        diagnostic_generation: DiagnosticGeneration,
        source: UnavailableDiagnosticSource,
        diagnostics: Vec<EditorDiagnostic>,
    ) -> Self {
        Self {
            scope: DiagnosticResultScope {
                uri,
                document_epoch,
                document_version,
                source: DiagnosticResultSource::Unavailable(source),
                diagnostic_generation,
            },
            diagnostics: diagnostics.into_boxed_slice(),
        }
    }

    pub(crate) fn diagnostics_with_profile(
        &self,
        profile: &ClientProtocolProfile,
    ) -> Vec<Diagnostic> {
        self.diagnostics
            .iter()
            .enumerate()
            .map(|(ordinal, diagnostic)| {
                let data = profile
                    .diagnostics
                    .data
                    .then(|| self.diagnostic_data(ordinal))
                    .flatten();
                editor_diagnostic_to_lsp_with_data(
                    diagnostic,
                    &self.scope.uri,
                    data,
                    profile.diagnostics,
                )
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn code_actions_with_profile(
        &self,
        params: &CodeActionParams,
        profile: &ClientProtocolProfile,
    ) -> Option<CodeActionResponse> {
        self.code_actions_with_snapshot(params, profile, None)
    }

    pub(crate) fn code_actions_for_request(
        &self,
        params: &CodeActionParams,
        profile: &ClientProtocolProfile,
        snapshot: &DocumentSnapshot,
    ) -> Option<CodeActionResponse> {
        self.code_actions_with_snapshot(params, profile, Some(snapshot))
    }

    fn code_actions_with_snapshot(
        &self,
        params: &CodeActionParams,
        profile: &ClientProtocolProfile,
        snapshot: Option<&DocumentSnapshot>,
    ) -> Option<CodeActionResponse> {
        let projection = profile.code_actions.as_ref()?;
        if params.text_document.uri != self.scope.uri {
            return None;
        }
        let want_quickfix = projection.quickfix && allows_quickfix(&params.context);
        let want_source_fix_all =
            projection.source_fix_all && allows_source_fix_all(&params.context);
        if !want_quickfix && !want_source_fix_all {
            return None;
        }

        let mut actions = Vec::<CodeActionOrCommand>::new();

        if want_quickfix {
            let mut seen = HashSet::with_capacity(params.context.diagnostics.len());
            let mut requested = Vec::with_capacity(params.context.diagnostics.len());
            for diagnostic in &params.context.diagnostics {
                if diagnostic.source.as_deref() != Some("merman") {
                    continue;
                }
                let Some((identity, server_diagnostic)) = self.resolve(diagnostic) else {
                    continue;
                };
                if !seen.insert(identity) {
                    return None;
                }
                requested.push((diagnostic, server_diagnostic));
            }

            let mut materialized_fixes = HashMap::<SharedFixIdentity, usize>::new();
            for (lsp_diagnostic, server_diagnostic) in requested {
                let Some(data) = server_diagnostic.data.as_ref() else {
                    continue;
                };
                for fix in &data.fixes {
                    let identity = SharedFixIdentity::new(fix);
                    if let Some(index) = materialized_fixes.get(&identity).copied() {
                        append_action_diagnostic(&mut actions[index], lsp_diagnostic);
                        continue;
                    }
                    let Some(action) = code_action_for_server_fix(
                        fix,
                        lsp_diagnostic,
                        &self.scope.uri,
                        self.scope.document_version,
                        profile.workspace_edit_encoding,
                        projection.is_preferred,
                    ) else {
                        continue;
                    };
                    materialized_fixes.insert(identity, actions.len());
                    actions.push(action);
                }
            }
        }

        #[cfg(feature = "fixes")]
        if want_source_fix_all
            && let Some(snapshot) = snapshot
            && matches!(self.scope.source, DiagnosticResultSource::Analysis(_))
            && let Some(fix_all) = source_fix_all_code_action(
                snapshot.as_editor().text(),
                snapshot.as_editor().source_map(),
                &self.diagnostics,
                &self.scope.uri,
                self.scope.document_version,
                profile.workspace_edit_encoding,
            )
        {
            actions.push(fix_all);
        }
        #[cfg(not(feature = "fixes"))]
        let _ = snapshot;

        (!actions.is_empty()).then_some(actions)
    }

    pub(crate) fn result_id(&self) -> String {
        match self.scope.source {
            DiagnosticResultSource::Analysis(identity) => format!(
                "r1:{:016x}:{:016x}:{:016x}",
                identity.get(),
                self.scope.document_epoch.0,
                self.scope.diagnostic_generation.0,
            ),
            DiagnosticResultSource::Unavailable(source) => {
                format!(
                    "{UNAVAILABLE_RESULT_ID_PREFIX}:{}",
                    self.unavailable_scope(source)
                )
            }
        }
    }

    pub(crate) fn estimated_owned_heap_bytes(&self) -> usize {
        let mut total = size_of::<Self>()
            .saturating_add(self.scope.uri.as_str().len())
            .saturating_add(
                self.diagnostics
                    .len()
                    .saturating_mul(size_of::<EditorDiagnostic>()),
            );
        for diagnostic in &self.diagnostics {
            total = total
                .saturating_add(diagnostic.code.capacity())
                .saturating_add(diagnostic.source.capacity())
                .saturating_add(diagnostic.message.capacity())
                .saturating_add(
                    diagnostic
                        .tags
                        .capacity()
                        .saturating_mul(size_of::<merman_analysis::AnalysisDiagnosticTag>()),
                )
                .saturating_add(
                    diagnostic
                        .related
                        .capacity()
                        .saturating_mul(size_of::<merman_editor_core::EditorDiagnosticRelated>()),
                );
            for related in &diagnostic.related {
                total = total.saturating_add(related.message.capacity());
            }
            if let Some(data) = &diagnostic.data {
                total = total
                    .saturating_add(data.id.capacity())
                    .saturating_add(data.code_name.as_ref().map_or(0, String::capacity))
                    .saturating_add(data.diagram_type.as_ref().map_or(0, String::capacity))
                    .saturating_add(data.help.as_ref().map_or(0, String::capacity))
                    .saturating_add(
                        data.fixes
                            .capacity()
                            .saturating_mul(size_of::<DiagnosticFix>()),
                    );
                for fix in &data.fixes {
                    total = total.saturating_add(fix.title.capacity());
                }
            }
        }
        total
    }

    fn resolve(&self, diagnostic: &Diagnostic) -> Option<(ServerDiagnosticId, &EditorDiagnostic)> {
        let DiagnosticResultSource::Analysis(analysis_result_identity) = self.scope.source else {
            return None;
        };
        let identity =
            serde_json::from_value::<DiagnosticIdentityData>(diagnostic.data.as_ref()?.clone())
                .ok()?;
        if identity.document_version != Some(self.scope.document_version) {
            return None;
        }
        let server_id = ServerDiagnosticId::from_wire(&identity.id)?;
        if server_id.analysis_result_identity != analysis_result_identity
            || server_id.document_epoch != self.scope.document_epoch
            || server_id.diagnostic_generation != self.scope.diagnostic_generation
        {
            return None;
        }
        let ordinal = usize::try_from(server_id.ordinal).ok()?;
        let server_diagnostic = self.diagnostics.get(ordinal)?;
        let NumberOrString::String(code) = diagnostic.code.as_ref()? else {
            return None;
        };
        if diagnostic.source.as_deref() != Some(server_diagnostic.source.as_str())
            || code != &server_diagnostic.code
            || diagnostic.message != server_diagnostic.message
            || diagnostic.range != range_to_lsp(server_diagnostic.range)
        {
            return None;
        }
        Some((server_id, server_diagnostic))
    }

    fn server_id(&self, ordinal: usize) -> ServerDiagnosticId {
        let DiagnosticResultSource::Analysis(analysis_result_identity) = self.scope.source else {
            unreachable!("analysis server ids are only emitted for analysis result scopes");
        };
        ServerDiagnosticId {
            analysis_result_identity,
            document_epoch: self.scope.document_epoch,
            diagnostic_generation: self.scope.diagnostic_generation,
            ordinal: u64::try_from(ordinal).expect("diagnostic ordinal must fit u64"),
        }
    }

    fn diagnostic_data(&self, ordinal: usize) -> Option<serde_json::Value> {
        let data = match self.scope.source {
            DiagnosticResultSource::Analysis(_) => DiagnosticIdentityData {
                id: self.server_id(ordinal).to_wire(),
                document_version: Some(self.scope.document_version),
            },
            DiagnosticResultSource::Unavailable(source) if source.is_analysis_owned() => {
                DiagnosticIdentityData {
                    id: format!(
                        "{UNAVAILABLE_DIAGNOSTIC_ID_PREFIX}:{}:{ordinal:016x}",
                        self.unavailable_scope(source),
                    ),
                    document_version: Some(self.scope.document_version),
                }
            }
            DiagnosticResultSource::Unavailable(_) => {
                return serde_json::to_value(crate::protocol::DiagnosticVersionData {
                    document_version: self.scope.document_version,
                })
                .ok();
            }
        };
        serde_json::to_value(data).ok()
    }

    fn unavailable_scope(&self, source: UnavailableDiagnosticSource) -> String {
        format!(
            "{}:{:016x}:{}:{:016x}:{}",
            unavailable_uri_digest(&self.scope.uri),
            self.scope.document_epoch.0,
            self.scope.document_version,
            self.scope.diagnostic_generation.0,
            source.wire_name(),
        )
    }
}

fn unavailable_uri_digest(uri: &Uri) -> String {
    let mut hasher = Sha256::new();
    hasher.update(UNAVAILABLE_URI_DIGEST_DOMAIN);
    hasher.update(uri.as_str().as_bytes());
    let digest = hasher.finalize();
    let mut encoded = String::with_capacity(digest.len() * 2);
    for byte in digest {
        write!(encoded, "{byte:02x}").expect("writing to a String cannot fail");
    }
    encoded
}

impl UnavailableDiagnosticSource {
    const fn is_analysis_owned(self) -> bool {
        matches!(
            self,
            Self::AnalysisRejected | Self::ResourceLimited | Self::Discarded
        )
    }

    const fn wire_name(self) -> &'static str {
        match self {
            Self::AnalysisRejected => "analysis-rejected",
            Self::ResourceLimited => "resource-limited",
            Self::Discarded => "discarded",
            Self::SyncLostInvalidIncrementalRange => "sync-lost-invalid-incremental-range",
            Self::SyncLostSourceUnavailable => "sync-lost-source-unavailable",
        }
    }
}

impl ServerDiagnosticId {
    fn to_wire(self) -> String {
        format!(
            "{DIAGNOSTIC_ID_PREFIX}:{:016x}:{:016x}:{:016x}:{:016x}",
            self.analysis_result_identity.get(),
            self.document_epoch.0,
            self.diagnostic_generation.0,
            self.ordinal,
        )
    }

    fn from_wire(value: &str) -> Option<Self> {
        let mut fields = value.split(':');
        if fields.next()? != DIAGNOSTIC_ID_PREFIX {
            return None;
        }
        let analysis_result_identity = u64::from_str_radix(fields.next()?, 16).ok()?;
        let document_epoch = u64::from_str_radix(fields.next()?, 16).ok()?;
        let diagnostic_generation = u64::from_str_radix(fields.next()?, 16).ok()?;
        let ordinal = u64::from_str_radix(fields.next()?, 16).ok()?;
        if fields.next().is_some() {
            return None;
        }
        Some(Self {
            analysis_result_identity: AnalysisResultIdentity::from_wire_value(
                analysis_result_identity,
            ),
            document_epoch: DocumentEpoch(document_epoch),
            diagnostic_generation: DiagnosticGeneration(diagnostic_generation),
            ordinal,
        })
    }
}

impl SharedFixIdentity {
    fn new(fix: &DiagnosticFix) -> Self {
        Self {
            edits_ptr: fix.edits.as_ptr() as usize,
            edits_len: fix.edits.len(),
            title: fix.title.clone(),
            is_preferred: fix.is_preferred,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DiagnosticRoundTrip, UnavailableDiagnosticSource};
    use crate::client_profile::ClientProtocolProfile;
    use crate::snapshot::{DiagnosticGeneration, DocumentEpoch, snapshot_for_test};
    use merman_analysis::{
        AnalysisCancellationToken, AnalysisDiagnostic, AnalysisOptions, AnalysisPayload,
        AnalysisRuleConfig, AnalysisRuleProfile, Analyzer, DiagnosticCategory, DiagnosticFix,
        DiagnosticFixEdit, DiagnosticSeverity, DiagnosticSpan, LspRange, SourceDescriptor,
        SourcePosition, Utf16Position,
    };
    use merman_editor_core::analysis_diagnostic_to_editor;
    use serde_json::json;
    use std::str::FromStr;
    #[cfg(feature = "fixes")]
    use tower_lsp_server::ls_types::NumberOrString;
    use tower_lsp_server::ls_types::{
        CodeActionContext, CodeActionKind, CodeActionOrCommand, CodeActionParams, Range,
        TextDocumentIdentifier, Uri,
    };

    const DOCUMENT_VERSION: i32 = 7;

    #[test]
    fn unavailable_uri_digest_preserves_domain_and_leading_zeroes() {
        let uri = Uri::from_str("file:///digest-contract-819.mmd").unwrap();
        assert_eq!(
            super::unavailable_uri_digest(&uri),
            "00cf8cfa9e7f3b1ee86020f7fe38f827e55eca2c255758b2e461fbc063d5eb8e",
        );
    }

    #[cfg(feature = "fixes")]
    #[test]
    fn round_trip_accepts_only_the_exact_returned_diagnostic() {
        let (round_trip, profile, uri) = direction_round_trip();
        let diagnostic = direction_diagnostic(&round_trip, &profile);
        let data = diagnostic
            .data
            .as_ref()
            .and_then(serde_json::Value::as_object)
            .expect("server diagnostic identity");
        assert_eq!(data.len(), 2);
        assert_eq!(data["documentVersion"], DOCUMENT_VERSION);
        assert!(data["id"].as_str().is_some_and(|id| id.starts_with("m1:")));

        let actions = round_trip
            .code_actions_with_profile(&params(uri.clone(), vec![diagnostic.clone()]), &profile)
            .expect("exact diagnostic must resolve its server-owned fix");
        let CodeActionOrCommand::CodeAction(action) = &actions[0] else {
            panic!("expected code action");
        };
        assert_eq!(action.title, "Insert `TB` into the flowchart header");

        let mut external = diagnostic.clone();
        external.source = Some("other-linter".to_string());
        external.data = None;
        let mixed_actions = round_trip
            .code_actions_with_profile(
                &params(uri.clone(), vec![external, diagnostic.clone()]),
                &profile,
            )
            .expect("external diagnostics must not suppress a valid Merman quickfix");
        assert_eq!(mixed_actions.len(), 1);

        let mut forged_fix = diagnostic.clone();
        forged_fix
            .data
            .as_mut()
            .and_then(serde_json::Value::as_object_mut)
            .expect("diagnostic identity")
            .insert(
                "fixes".to_string(),
                json!([{"title": "Replace everything", "replacement": "forged"}]),
            );
        let forged_actions = round_trip
            .code_actions_with_profile(&params(uri.clone(), vec![forged_fix]), &profile)
            .expect("unknown client data must not replace server-owned fix provenance");
        let CodeActionOrCommand::CodeAction(forged_action) = &forged_actions[0] else {
            panic!("expected code action");
        };
        assert_eq!(forged_action.title, "Insert `TB` into the flowchart header");
        assert_eq!(first_edit_text(forged_action), " TB");

        let mut mutations = Vec::new();
        let mut changed = diagnostic.clone();
        changed.source = Some("forged".to_string());
        mutations.push(changed);
        let mut changed = diagnostic.clone();
        changed.data.as_mut().expect("identity")["id"] = json!("m1:forged");
        mutations.push(changed);
        let mut changed = diagnostic.clone();
        changed.data.as_mut().expect("identity")["documentVersion"] = json!(DOCUMENT_VERSION - 1);
        mutations.push(changed);
        let mut changed = diagnostic.clone();
        changed.code = Some(NumberOrString::String("forged".to_string()));
        mutations.push(changed);
        let mut changed = diagnostic.clone();
        changed.message.push_str(" forged");
        mutations.push(changed);
        let mut changed = diagnostic.clone();
        changed.range.end.character += 1;
        mutations.push(changed);

        for changed in mutations {
            assert!(
                round_trip
                    .code_actions_with_profile(&params(uri.clone(), vec![changed]), &profile)
                    .is_none()
            );
        }

        let mut stale = diagnostic.clone();
        stale.data.as_mut().expect("identity")["documentVersion"] = json!(DOCUMENT_VERSION - 1);
        let mixed_actions = round_trip
            .code_actions_with_profile(
                &params(uri.clone(), vec![stale, diagnostic.clone()]),
                &profile,
            )
            .expect("one stale Merman diagnostic must not suppress a valid quickfix");
        assert_eq!(mixed_actions.len(), 1);
        assert!(
            round_trip
                .code_actions_with_profile(
                    &params(uri, vec![diagnostic.clone(), diagnostic.clone()]),
                    &profile,
                )
                .is_none(),
            "a returned diagnostic id may be consumed at most once per request"
        );
        let wrong_uri = Uri::from_str("file:///tmp/other.mmd").unwrap();
        assert!(
            round_trip
                .code_actions_with_profile(&params(wrong_uri, vec![diagnostic]), &profile)
                .is_none(),
            "the request URI is part of the diagnostic result scope"
        );
    }

    #[test]
    fn identity_changes_only_when_its_analysis_or_diagnostic_scope_changes() {
        let uri = Uri::from_str("file:///tmp/identity.mmd").unwrap();
        let source = "flowchart\nA-->B\n";
        let payload = recommended_analyzer().analyze(source);
        let snapshot = snapshot_for_test(uri.clone(), DOCUMENT_VERSION, source);

        let original = build_round_trip(
            &snapshot,
            DocumentEpoch(1),
            DiagnosticGeneration(1),
            &payload,
        );
        let repeated = build_round_trip(
            &snapshot,
            DocumentEpoch(1),
            DiagnosticGeneration(1),
            &payload,
        );
        let reprojected = build_round_trip(
            &snapshot,
            DocumentEpoch(1),
            DiagnosticGeneration(2),
            &payload,
        );
        let reopened = build_round_trip(
            &snapshot,
            DocumentEpoch(2),
            DiagnosticGeneration(1),
            &payload,
        );
        let rebuilt_snapshot = snapshot_for_test(uri, DOCUMENT_VERSION, source);
        let rebuilt = build_round_trip(
            &rebuilt_snapshot,
            DocumentEpoch(1),
            DiagnosticGeneration(1),
            &payload,
        );

        assert_eq!(first_id(&original), first_id(&repeated));
        assert_ne!(first_id(&original), first_id(&reprojected));
        assert_ne!(first_id(&original), first_id(&reopened));
        assert_ne!(first_id(&original), first_id(&rebuilt));
    }

    #[test]
    fn unavailable_analysis_identity_binds_the_exact_document_scope_and_state() {
        let uri = Uri::from_str("file:///tmp/unavailable.mmd").unwrap();
        let diagnostic = analysis_diagnostic_to_editor(&AnalysisDiagnostic::error(
            "merman.resource.source_bytes_exceeded",
            DiagnosticCategory::Resource,
            "source unavailable",
        ));
        let original = unavailable_round_trip(
            uri.clone(),
            DOCUMENT_VERSION,
            DocumentEpoch(1),
            DiagnosticGeneration(1),
            UnavailableDiagnosticSource::ResourceLimited,
            diagnostic.clone(),
        );
        let repeated = unavailable_round_trip(
            uri.clone(),
            DOCUMENT_VERSION,
            DocumentEpoch(1),
            DiagnosticGeneration(1),
            UnavailableDiagnosticSource::ResourceLimited,
            diagnostic.clone(),
        );
        let reopened = unavailable_round_trip(
            uri.clone(),
            DOCUMENT_VERSION,
            DocumentEpoch(2),
            DiagnosticGeneration(1),
            UnavailableDiagnosticSource::ResourceLimited,
            diagnostic.clone(),
        );
        let reconfigured = unavailable_round_trip(
            uri.clone(),
            DOCUMENT_VERSION,
            DocumentEpoch(1),
            DiagnosticGeneration(2),
            UnavailableDiagnosticSource::ResourceLimited,
            diagnostic.clone(),
        );
        let relocated = unavailable_round_trip(
            Uri::from_str("file:///tmp/relocated.mmd").unwrap(),
            DOCUMENT_VERSION,
            DocumentEpoch(1),
            DiagnosticGeneration(1),
            UnavailableDiagnosticSource::ResourceLimited,
            diagnostic.clone(),
        );
        let changed_version = unavailable_round_trip(
            uri,
            DOCUMENT_VERSION + 1,
            DocumentEpoch(1),
            DiagnosticGeneration(1),
            UnavailableDiagnosticSource::ResourceLimited,
            diagnostic.clone(),
        );
        let changed_state = unavailable_round_trip(
            Uri::from_str("file:///tmp/unavailable.mmd").unwrap(),
            DOCUMENT_VERSION,
            DocumentEpoch(1),
            DiagnosticGeneration(1),
            UnavailableDiagnosticSource::Discarded,
            diagnostic,
        );

        assert_eq!(original.result_id(), repeated.result_id());
        assert_eq!(first_id(&original), first_id(&repeated));
        assert_ne!(original.result_id(), reopened.result_id());
        assert_ne!(first_id(&original), first_id(&reopened));
        assert_ne!(original.result_id(), reconfigured.result_id());
        assert_ne!(first_id(&original), first_id(&reconfigured));
        assert_ne!(original.result_id(), relocated.result_id());
        assert_ne!(first_id(&original), first_id(&relocated));
        assert_ne!(original.result_id(), changed_version.result_id());
        assert_ne!(first_id(&original), first_id(&changed_version));
        assert_ne!(original.result_id(), changed_state.result_id());
        assert_ne!(first_id(&original), first_id(&changed_state));
        assert!(first_id(&original).starts_with("u2:"));
        let data = original.diagnostics_with_profile(&ClientProtocolProfile::permissive())[0]
            .data
            .clone()
            .expect("unavailable analysis diagnostic identity");
        assert_eq!(data.as_object().map(serde_json::Map::len), Some(2));
        assert_eq!(data["documentVersion"], DOCUMENT_VERSION);
    }

    #[test]
    fn unavailable_analysis_identity_assigns_each_diagnostic_a_stable_ordinal() {
        let uri = Uri::from_str("file:///tmp/unavailable-ordinals.mmd").unwrap();
        let diagnostic = analysis_diagnostic_to_editor(&AnalysisDiagnostic::error(
            "merman.resource.source_bytes_exceeded",
            DiagnosticCategory::Resource,
            "source unavailable",
        ));
        let round_trip = DiagnosticRoundTrip::build_unavailable(
            uri,
            DocumentEpoch(1),
            DOCUMENT_VERSION,
            DiagnosticGeneration(1),
            UnavailableDiagnosticSource::AnalysisRejected,
            vec![diagnostic.clone(), diagnostic],
        );
        let diagnostics = round_trip.diagnostics_with_profile(&ClientProtocolProfile::permissive());
        let first = diagnostics[0].data.as_ref().unwrap()["id"]
            .as_str()
            .unwrap();
        let second = diagnostics[1].data.as_ref().unwrap()["id"]
            .as_str()
            .unwrap();

        assert_ne!(first, second);
        assert!(first.ends_with(":0000000000000000"));
        assert!(second.ends_with(":0000000000000001"));
    }

    #[test]
    fn unavailable_identity_size_is_bounded_independently_of_uri_length() {
        let short_uri = Uri::from_str("file:///tmp/short.mmd").unwrap();
        let long_uri = Uri::from_str(&format!(
            "file:///tmp/{}.mmd",
            "nested-segment/".repeat(4096)
        ))
        .unwrap();
        let diagnostic = analysis_diagnostic_to_editor(&AnalysisDiagnostic::error(
            "merman.resource.source_bytes_exceeded",
            DiagnosticCategory::Resource,
            "source unavailable",
        ));
        let short = unavailable_round_trip(
            short_uri,
            DOCUMENT_VERSION,
            DocumentEpoch(1),
            DiagnosticGeneration(1),
            UnavailableDiagnosticSource::ResourceLimited,
            diagnostic.clone(),
        );
        let long = unavailable_round_trip(
            long_uri,
            DOCUMENT_VERSION,
            DocumentEpoch(1),
            DiagnosticGeneration(1),
            UnavailableDiagnosticSource::ResourceLimited,
            diagnostic,
        );
        let profile = ClientProtocolProfile::permissive();
        let short_id = first_id(&short);
        let long_id = first_id(&long);

        assert_eq!(short.result_id().len(), long.result_id().len());
        assert_eq!(short_id.len(), long_id.len());
        assert!(long.result_id().len() < 160);
        assert!(long_id.len() < 180);
        assert_ne!(short.result_id(), long.result_id());
        assert_ne!(short_id, long_id);
        let diagnostic_id = long.diagnostics_with_profile(&profile)[0]
            .data
            .as_ref()
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(diagnostic_id, long_id);
    }

    #[test]
    fn sync_lost_preserves_the_version_only_data_exception() {
        let uri = Uri::from_str("file:///tmp/sync-lost.mmd").unwrap();
        let diagnostic = analysis_diagnostic_to_editor(&AnalysisDiagnostic::error(
            "merman.lsp.document_sync_lost",
            DiagnosticCategory::Internal,
            "document text is unavailable",
        ));
        let round_trip = unavailable_round_trip(
            uri,
            DOCUMENT_VERSION,
            DocumentEpoch(1),
            DiagnosticGeneration(1),
            UnavailableDiagnosticSource::SyncLostSourceUnavailable,
            diagnostic,
        );
        let data = round_trip.diagnostics_with_profile(&ClientProtocolProfile::permissive())[0]
            .data
            .clone()
            .expect("sync-lost version data");

        assert_eq!(data, json!({ "documentVersion": DOCUMENT_VERSION }));
        assert!(round_trip.result_id().starts_with("ur2:"));
    }

    #[test]
    fn fix_aggregation_uses_shared_arc_provenance_not_equal_contents() {
        let uri = Uri::from_str("file:///tmp/provenance.mmd").unwrap();
        let snapshot = snapshot_for_test(uri.clone(), DOCUMENT_VERSION, "flowchart TD\nA-->B\n");
        let span = test_span();
        let fix = DiagnosticFix::new("Apply fix", vec![DiagnosticFixEdit::new(span, "X")]);

        let shared_payload = duplicate_payload(fix.clone(), fix);
        let shared = build_round_trip(
            &snapshot,
            DocumentEpoch(1),
            DiagnosticGeneration(1),
            &shared_payload,
        );
        let profile = ClientProtocolProfile::permissive();
        let shared_diagnostics = shared.diagnostics_with_profile(&profile);
        assert_ne!(
            shared_diagnostics[0].data.as_ref().unwrap()["id"],
            shared_diagnostics[1].data.as_ref().unwrap()["id"]
        );
        let shared_actions = shared
            .code_actions_with_profile(&params(uri.clone(), shared_diagnostics), &profile)
            .expect("shared fix");
        assert_eq!(shared_actions.len(), 1);
        let CodeActionOrCommand::CodeAction(shared_action) = &shared_actions[0] else {
            panic!("expected code action");
        };
        assert_eq!(
            shared_action
                .diagnostics
                .as_ref()
                .expect("shared fix must retain both diagnostics")
                .len(),
            2
        );

        let equal_payload = duplicate_payload(
            DiagnosticFix::new("Apply fix", vec![DiagnosticFixEdit::new(span, "X")]),
            DiagnosticFix::new("Apply fix", vec![DiagnosticFixEdit::new(span, "X")]),
        );
        let equal = build_round_trip(
            &snapshot,
            DocumentEpoch(1),
            DiagnosticGeneration(2),
            &equal_payload,
        );
        let equal_diagnostics = equal.diagnostics_with_profile(&profile);
        let equal_actions = equal
            .code_actions_with_profile(&params(uri, equal_diagnostics), &profile)
            .expect("equal but independently owned fixes");
        assert_eq!(equal_actions.len(), 2);
    }

    #[cfg(feature = "fixes")]
    #[test]
    fn source_fix_all_skips_conflicting_edits_and_applies_non_conflicting_batch() {
        let uri = Uri::from_str("file:///tmp/fix-all-conflict.mmd").unwrap();
        let source = "flowchart\nA-->B\n";
        let snapshot = snapshot_for_test(uri.clone(), DOCUMENT_VERSION, source);
        let source_map = snapshot.as_editor().source_map();
        let first_span = source_map.span(0, 9).unwrap();
        let overlapping_span = source_map.span(4, 9).unwrap();
        let disjoint_span = source_map.span(10, 11).unwrap();
        let payload = AnalysisPayload::new(
            SourceDescriptor::diagram(),
            vec![
                AnalysisDiagnostic::new(
                    "merman.test.first",
                    DiagnosticSeverity::Warning,
                    DiagnosticCategory::Semantic,
                    "first fix",
                )
                .with_span(first_span)
                .with_fix(
                    DiagnosticFix::new(
                        "Rewrite header",
                        vec![DiagnosticFixEdit::new(first_span, "flowchart TD")],
                    )
                    .preferred(),
                ),
                AnalysisDiagnostic::new(
                    "merman.test.conflict",
                    DiagnosticSeverity::Warning,
                    DiagnosticCategory::Semantic,
                    "conflicting fix",
                )
                .with_span(overlapping_span)
                .with_fix(
                    DiagnosticFix::new(
                        "Conflicting header edit",
                        vec![DiagnosticFixEdit::new(overlapping_span, "chart LR")],
                    )
                    .preferred(),
                ),
                AnalysisDiagnostic::new(
                    "merman.test.disjoint",
                    DiagnosticSeverity::Warning,
                    DiagnosticCategory::Semantic,
                    "disjoint fix",
                )
                .with_span(disjoint_span)
                .with_fix(
                    DiagnosticFix::new(
                        "Rename node",
                        vec![DiagnosticFixEdit::new(disjoint_span, "Start")],
                    )
                    .preferred(),
                ),
            ],
        );
        let round_trip = build_round_trip(
            &snapshot,
            DocumentEpoch(1),
            DiagnosticGeneration(1),
            &payload,
        );
        let profile = ClientProtocolProfile::permissive();
        let fix_all_params = CodeActionParams {
            text_document: TextDocumentIdentifier { uri: uri.clone() },
            range: Range::default(),
            context: CodeActionContext {
                diagnostics: Vec::new(),
                only: Some(vec![CodeActionKind::SOURCE_FIX_ALL]),
                trigger_kind: None,
            },
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };
        let actions = round_trip
            .code_actions_for_request(&fix_all_params, &profile, &snapshot)
            .expect("source.fixAll should emit one batch code action");
        assert_eq!(actions.len(), 1);
        let CodeActionOrCommand::CodeAction(action) = &actions[0] else {
            panic!("expected code action");
        };
        assert_eq!(
            action.kind,
            Some(crate::code_actions::source_fix_all_kind())
        );
        let Some(tower_lsp_server::ls_types::DocumentChanges::Edits(document_edits)) = action
            .edit
            .as_ref()
            .and_then(|edit| edit.document_changes.as_ref())
        else {
            panic!("expected versioned text edits");
        };
        assert_eq!(document_edits.len(), 1);
        assert_eq!(
            document_edits[0].edits.len(),
            2,
            "conflicting edit must be skipped while retaining both non-conflicting edits"
        );
        let applied: Vec<_> = document_edits[0]
            .edits
            .iter()
            .map(|edit| match edit {
                tower_lsp_server::ls_types::OneOf::Left(edit) => edit.new_text.as_str(),
                _ => panic!("expected plain text edit"),
            })
            .collect();
        assert_eq!(applied, vec!["flowchart TD", "Start"]);

        let quickfix_only = CodeActionParams {
            context: CodeActionContext {
                diagnostics: Vec::new(),
                only: Some(vec![CodeActionKind::QUICKFIX]),
                trigger_kind: None,
            },
            ..fix_all_params
        };
        assert!(
            round_trip
                .code_actions_for_request(&quickfix_only, &profile, &snapshot)
                .is_none(),
            "source.fixAll must not be emitted when only quickfix is requested"
        );
    }

    #[cfg(feature = "fixes")]
    fn direction_round_trip() -> (DiagnosticRoundTrip, ClientProtocolProfile, Uri) {
        let uri = Uri::from_str("file:///tmp/example.mmd").unwrap();
        let source = "flowchart\nA-->B\n";
        let snapshot = snapshot_for_test(uri.clone(), DOCUMENT_VERSION, source);
        let payload = recommended_analyzer().analyze(source);
        (
            build_round_trip(
                &snapshot,
                DocumentEpoch(1),
                DiagnosticGeneration(1),
                &payload,
            ),
            ClientProtocolProfile::permissive(),
            uri,
        )
    }

    fn recommended_analyzer() -> Analyzer {
        let options = AnalysisOptions::default().with_rule_config(
            AnalysisRuleConfig::default().with_profile(AnalysisRuleProfile::Recommended),
        );
        #[cfg(feature = "fixes")]
        let options = options.with_fix_generation(merman_analysis::FixGeneration::Generate);
        Analyzer::with_options(options)
    }

    fn build_round_trip(
        snapshot: &crate::snapshot::DocumentSnapshot,
        epoch: DocumentEpoch,
        generation: DiagnosticGeneration,
        payload: &AnalysisPayload,
    ) -> DiagnosticRoundTrip {
        DiagnosticRoundTrip::build(
            snapshot,
            epoch,
            generation,
            payload,
            &AnalysisCancellationToken::new(),
        )
        .expect("test projection must not be cancelled")
    }

    fn unavailable_round_trip(
        uri: Uri,
        version: i32,
        epoch: DocumentEpoch,
        generation: DiagnosticGeneration,
        source: UnavailableDiagnosticSource,
        diagnostic: merman_editor_core::EditorDiagnostic,
    ) -> DiagnosticRoundTrip {
        DiagnosticRoundTrip::build_unavailable(
            uri,
            epoch,
            version,
            generation,
            source,
            vec![diagnostic],
        )
    }

    #[cfg(feature = "fixes")]
    fn direction_diagnostic(
        round_trip: &DiagnosticRoundTrip,
        profile: &ClientProtocolProfile,
    ) -> tower_lsp_server::ls_types::Diagnostic {
        round_trip
            .diagnostics_with_profile(profile)
            .into_iter()
            .find(|diagnostic| {
                diagnostic.code
                    == Some(NumberOrString::String(
                        "merman.authoring.flowchart.explicit_direction".to_string(),
                    ))
            })
            .expect("flowchart direction diagnostic")
    }

    fn params(
        uri: Uri,
        diagnostics: Vec<tower_lsp_server::ls_types::Diagnostic>,
    ) -> CodeActionParams {
        CodeActionParams {
            text_document: TextDocumentIdentifier { uri },
            range: diagnostics
                .first()
                .map_or_else(Range::default, |diagnostic| diagnostic.range),
            context: CodeActionContext {
                diagnostics,
                only: Some(vec![CodeActionKind::QUICKFIX]),
                trigger_kind: None,
            },
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        }
    }

    fn first_id(round_trip: &DiagnosticRoundTrip) -> String {
        round_trip.diagnostics_with_profile(&ClientProtocolProfile::permissive())[0]
            .data
            .as_ref()
            .and_then(|data| data.get("id"))
            .and_then(serde_json::Value::as_str)
            .expect("opaque diagnostic id")
            .to_string()
    }

    #[cfg(feature = "fixes")]
    fn first_edit_text(action: &tower_lsp_server::ls_types::CodeAction) -> &str {
        let Some(tower_lsp_server::ls_types::DocumentChanges::Edits(document_edits)) = action
            .edit
            .as_ref()
            .and_then(|edit| edit.document_changes.as_ref())
        else {
            panic!("expected versioned text edits");
        };
        let Some(tower_lsp_server::ls_types::OneOf::Left(edit)) = document_edits
            .first()
            .and_then(|document| document.edits.first())
        else {
            panic!("expected a plain text edit");
        };
        edit.new_text.as_str()
    }

    fn duplicate_payload(first_fix: DiagnosticFix, second_fix: DiagnosticFix) -> AnalysisPayload {
        let diagnostic = |fix| {
            AnalysisDiagnostic::new(
                "merman.test.same_visible_diagnostic",
                DiagnosticSeverity::Warning,
                DiagnosticCategory::Semantic,
                "same visible diagnostic",
            )
            .with_span(test_span())
            .with_fix(fix)
        };
        AnalysisPayload::new(
            SourceDescriptor::diagram(),
            vec![diagnostic(first_fix), diagnostic(second_fix)],
        )
    }

    const fn test_span() -> DiagnosticSpan {
        DiagnosticSpan::new(
            0..1,
            SourcePosition::new(0, 0),
            SourcePosition::new(0, 1),
            LspRange::new(
                Utf16Position {
                    line: 0,
                    character: 0,
                },
                Utf16Position {
                    line: 0,
                    character: 1,
                },
            ),
        )
    }
}
