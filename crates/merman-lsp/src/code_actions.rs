use crate::workspace_edit::{WorkspaceEditChange, WorkspaceEditEncoding, project_workspace_edit};
use merman_analysis::DiagnosticFix;
use merman_editor_core::{DocumentUri, code_action_from_fix};
use tower_lsp_server::ls_types::{
    CodeActionContext, CodeActionKind, CodeActionOrCommand, Diagnostic, Uri,
};

pub(crate) const SOURCE_FIX_ALL_MERMAN_KIND: &str = "source.fixAll.merman";

pub(crate) fn source_fix_all_kind() -> CodeActionKind {
    CodeActionKind::new(SOURCE_FIX_ALL_MERMAN_KIND)
}

pub(crate) fn append_action_diagnostic(action: &mut CodeActionOrCommand, diagnostic: &Diagnostic) {
    let CodeActionOrCommand::CodeAction(action) = action else {
        return;
    };
    action
        .diagnostics
        .get_or_insert_default()
        .push(diagnostic.clone());
}

pub(crate) fn code_action_for_server_fix(
    fix: &DiagnosticFix,
    lsp_diagnostic: &Diagnostic,
    uri: &Uri,
    current_document_version: i32,
    workspace_edit_encoding: WorkspaceEditEncoding,
    is_preferred_support: bool,
) -> Option<CodeActionOrCommand> {
    let action = code_action_from_fix(fix)?;
    let changes = action.edits.into_iter().map(|edit| {
        WorkspaceEditChange::new(DocumentUri::from(uri.as_str()), edit.range, edit.new_text)
    });
    let edit = project_workspace_edit(
        changes,
        uri,
        current_document_version,
        workspace_edit_encoding,
    )?;
    Some(CodeActionOrCommand::CodeAction(
        tower_lsp_server::ls_types::CodeAction {
            title: action.title,
            kind: Some(CodeActionKind::QUICKFIX),
            diagnostics: Some(vec![lsp_diagnostic.clone()]),
            edit: Some(edit),
            command: None,
            is_preferred: (is_preferred_support && action.is_preferred).then_some(true),
            disabled: None,
            data: None,
        },
    ))
}

#[cfg(feature = "fixes")]
pub(crate) fn source_fix_all_code_action(
    source: &str,
    source_map: &merman_analysis::SourceMap,
    diagnostics: &[merman_editor_core::EditorDiagnostic],
    uri: &Uri,
    current_document_version: i32,
    workspace_edit_encoding: WorkspaceEditEncoding,
) -> Option<CodeActionOrCommand> {
    let fixable = diagnostics
        .iter()
        .filter_map(|diagnostic| {
            let data = diagnostic.data.as_ref()?;
            if data.fixes.is_empty() {
                return None;
            }
            let mut entry = merman_analysis::AnalysisDiagnostic::new(
                diagnostic.code.clone(),
                diagnostic.severity,
                data.category,
                diagnostic.message.clone(),
            );
            entry.fixes = data.fixes.clone();
            Some(entry)
        })
        .collect::<Vec<_>>();
    if fixable.is_empty() {
        return None;
    }

    let catalog = merman_analysis::FixCatalog::build(source, &fixable).ok()?;
    let plan = catalog
        .plan(&merman_analysis::FixSelection::default())
        .ok()?;
    if plan.edits().is_empty() {
        return None;
    }

    let mut changes = Vec::with_capacity(plan.edits().len());
    for edit in plan.edits() {
        let span = source_map.span(edit.start(), edit.end()).ok()?;
        let range = merman_editor_core::Range {
            start: merman_editor_core::Position::new(
                span.lsp_range.start.line,
                span.lsp_range.start.character,
            ),
            end: merman_editor_core::Position::new(
                span.lsp_range.end.line,
                span.lsp_range.end.character,
            ),
        };
        changes.push(WorkspaceEditChange::new(
            DocumentUri::from(uri.as_str()),
            range,
            edit.replacement().to_owned(),
        ));
    }

    let edit = project_workspace_edit(
        changes,
        uri,
        current_document_version,
        workspace_edit_encoding,
    )?;
    Some(CodeActionOrCommand::CodeAction(
        tower_lsp_server::ls_types::CodeAction {
            title: "Fix all auto-fixable Merman issues".to_string(),
            kind: Some(source_fix_all_kind()),
            diagnostics: None,
            edit: Some(edit),
            command: None,
            is_preferred: None,
            disabled: None,
            data: None,
        },
    ))
}

fn matches_code_action_kind(requested: &CodeActionKind, provided: &str) -> bool {
    let requested = requested.as_str();
    provided == requested
        || (provided.len() > requested.len()
            && provided.starts_with(requested)
            && provided.as_bytes()[requested.len()] == b'.')
}

pub(crate) fn allows_quickfix(context: &CodeActionContext) -> bool {
    context.only.as_ref().is_none_or(|only| {
        only.iter()
            .any(|kind| matches_code_action_kind(kind, CodeActionKind::QUICKFIX.as_str()))
    })
}

pub(crate) fn allows_source_fix_all(context: &CodeActionContext) -> bool {
    context.only.as_ref().is_none_or(|only| {
        only.iter()
            .any(|kind| matches_code_action_kind(kind, SOURCE_FIX_ALL_MERMAN_KIND))
    })
}
