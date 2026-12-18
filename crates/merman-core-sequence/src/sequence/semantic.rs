use merman_model::source::SourceParseFailure;
use merman_model::{
    OperationControl, OperationControlResult, families::sequence::SequenceDiagramModel,
};

#[cfg(not(all(
    feature = "rich-html",
    feature = "links",
    feature = "css-styles",
    feature = "source-config"
)))]
use merman_model::source::SourceCapability;

use super::{SequenceSyntax, SequenceSyntaxDiagnostic, ast::Action, db::SequenceDb};

/// A grammar or database failure in the preprocessed source coordinate space.
#[derive(Debug)]
pub enum SequenceModelError {
    Grammar(SequenceSyntaxDiagnostic),
    Db(String),
}

impl SequenceSyntax {
    /// Consumes the same syntax used by optional editor capture and builds the semantic model.
    pub fn into_model(
        self,
        wrap_enabled: Option<bool>,
        control: &OperationControl,
    ) -> OperationControlResult<Result<SequenceDiagramModel, SequenceModelError>> {
        Ok(self
            .into_model_checked(wrap_enabled, control)?
            .map_err(|error| error.into_legacy(SequenceModelError::Db)))
    }

    /// Constructs the same model and retains structured source capability failures.
    #[doc(hidden)]
    pub fn into_model_checked(
        self,
        wrap_enabled: Option<bool>,
        control: &OperationControl,
    ) -> OperationControlResult<Result<SequenceDiagramModel, SourceParseFailure<SequenceModelError>>>
    {
        self.into_model_checked_with_yaml_policy(wrap_enabled, false, control)
    }

    /// Constructs the same model while enforcing an optional YAML anchor/alias policy on
    /// participant inline metadata alongside a shared per-diagram materialization budget.
    #[doc(hidden)]
    pub fn into_model_checked_with_yaml_policy(
        self,
        wrap_enabled: Option<bool>,
        reject_yaml_anchors: bool,
        control: &OperationControl,
    ) -> OperationControlResult<Result<SequenceDiagramModel, SourceParseFailure<SequenceModelError>>>
    {
        let actions = match self.into_actions(control)? {
            Ok(actions) => actions,
            Err(diagnostic) => {
                return Ok(Err(SourceParseFailure::Parse(SequenceModelError::Grammar(
                    diagnostic,
                ))));
            }
        };
        let db = match build_sequence_db(actions, wrap_enabled, reject_yaml_anchors, control)? {
            Ok(db) => db,
            Err(error) => return Ok(Err(error.map_parse(SequenceModelError::Db))),
        };
        control.checkpoint()?;
        Ok(Ok(db.into_model()))
    }
}

fn build_sequence_db(
    actions: Vec<Action>,
    wrap_enabled: Option<bool>,
    reject_yaml_anchors: bool,
    control: &OperationControl,
) -> OperationControlResult<Result<SequenceDb, SourceParseFailure<String>>> {
    let mut db = SequenceDb::with_yaml_anchor_policy(wrap_enabled, reject_yaml_anchors);
    for (index, action) in actions.into_iter().enumerate() {
        if index % 128 == 0 {
            control.checkpoint()?;
        }
        #[cfg(not(all(
            feature = "rich-html",
            feature = "links",
            feature = "css-styles",
            feature = "source-config"
        )))]
        if let Err(capability) = validate_action(&action, control)? {
            return Ok(Err(SourceParseFailure::UnsupportedCapability {
                capability,
            }));
        }
        if let Err(error) = db.apply_controlled(action, control)? {
            return Ok(Err(SourceParseFailure::Parse(error)));
        }
    }
    Ok(Ok(db))
}

#[cfg(not(all(
    feature = "rich-html",
    feature = "links",
    feature = "css-styles",
    feature = "source-config"
)))]
fn validate_action(
    action: &Action,
    control: &OperationControl,
) -> OperationControlResult<Result<(), SourceCapability>> {
    match action {
        Action::AddLinks { .. } | Action::AddLink { .. } if !cfg!(feature = "links") => {
            return Ok(Err(SourceCapability::Links));
        }
        Action::AddParticipant {
            config: Some(_), ..
        }
        | Action::CreateParticipant {
            config: Some(_), ..
        }
        | Action::AddProperties { .. }
        | Action::AddDetails { .. }
            if !cfg!(feature = "source-config") =>
        {
            return Ok(Err(SourceCapability::SourceConfig));
        }
        #[cfg(not(feature = "css-styles"))]
        Action::BoxStart { header } if super::db::requires_box_color(header) => {
            return Ok(Err(SourceCapability::CssStyles));
        }
        #[cfg(not(feature = "css-styles"))]
        Action::ControlSignal {
            signal_type: merman_model::families::sequence::LINETYPE_RECT_START,
            text: Some(text),
        } if !text.trim().is_empty() => {
            return Ok(Err(SourceCapability::CssStyles));
        }
        _ => {}
    }

    #[cfg(not(feature = "rich-html"))]
    {
        let text = match action {
            Action::SetTitle(text)
            | Action::SetAccTitle(text)
            | Action::SetAccDescr(text)
            | Action::AddMessage { text, .. }
            | Action::AddNote { text, .. }
            | Action::BoxStart { header: text } => Some(text.as_str()),
            Action::AddParticipant {
                id, description, ..
            }
            | Action::CreateParticipant {
                id, description, ..
            } => Some(description.as_deref().unwrap_or(id)),
            Action::EnsureParticipant { id } => Some(id.as_str()),
            Action::ControlSignal { text, .. } => text.as_deref(),
            _ => None,
        };
        if let Some(text) = text {
            if let Err(capability) = merman_markup::plain::validate_label_controlled(text, control)?
            {
                return Ok(Err(capability));
            }
        }
        if let Action::AddMessage { from, to, .. } = action {
            for text in [from, to] {
                if let Err(capability) =
                    merman_markup::plain::validate_label_controlled(text, control)?
                {
                    return Ok(Err(capability));
                }
            }
        }
    }
    control.checkpoint()?;
    Ok(Ok(()))
}

#[cfg(test)]
mod tests {
    use super::{SequenceSyntax, build_sequence_db};
    use merman_model::{CancelReason, OperationControl};

    #[test]
    #[cfg(feature = "links")]
    fn semantic_replay_updates_duplicate_link_labels_without_moving_them() {
        let source = concat!(
            "sequenceDiagram\nparticipant A\n",
            r#"links A: {"Zebra":"https://example.test/old","Guide":"https://example.test/guide","Zebra":"https://example.test/new","Ignore":null}"#,
            "\nlink A: Help @ https://example.test/help\n",
        );
        let control = OperationControl::new();
        let model = SequenceSyntax::lex(source, &control)
            .unwrap()
            .into_model(None, &control)
            .unwrap()
            .unwrap();
        let links: Vec<_> = model.actors["A"]
            .links
            .iter()
            .map(|(label, url)| (label.as_str(), url.as_str().unwrap()))
            .collect();
        assert_eq!(
            links,
            [
                ("Zebra", "https://example.test/new"),
                ("Guide", "https://example.test/guide"),
                ("Help", "https://example.test/help"),
            ],
        );
    }

    #[test]
    fn cancelled_replay_releases_remaining_flat_events() {
        let source = format!("sequenceDiagram\n{}", "A->>B: message\n".repeat(256));
        let control = OperationControl::new();
        let actions = SequenceSyntax::lex(&source, &control)
            .unwrap()
            .into_actions(&control)
            .unwrap()
            .expect("Sequence parser accepts the workload");
        control.cancel_after_checkpoints(16);
        let Err(error) = build_sequence_db(actions, None, false, &control) else {
            panic!("replay returns cancellation through the outer result");
        };
        assert_eq!(error.reason, CancelReason::Requested);
    }
}
