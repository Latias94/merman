//! Core adapters for Grid placement admission and diagnostics.

use super::super::PreprocessedSource;
use crate::{
    Error, MermaidConfig, OperationControl, OperationControlResult, ParseDiagnostic,
    ParseDiagnosticSpanKind, SourceSpan,
};
use merman_core_preprocess::grid_config::{
    self, GridPlacementsSource, GridSourceError, GridSourceOrigin,
};
use merman_core_preprocess::grid_coordinate::GridCoordinateError;
use serde_json::Value;

#[derive(Default)]
pub(in crate::preprocess) struct GridSource(grid_config::GridSource);

impl GridSource {
    pub(in crate::preprocess) fn capture(
        source: &PreprocessedSource<'_>,
        evidence: Option<GridPlacementsSource>,
        offset: usize,
        construct: SourceSpan,
        control: &OperationControl,
    ) -> OperationControlResult<Self> {
        grid_config::GridSource::capture(source.mapped(), evidence, offset, construct, control)
            .map(Self)
    }

    #[cfg(feature = "source-config")]
    pub(in crate::preprocess) fn replace_init_entries(
        &mut self,
        config: &Value,
        update: Self,
        control: &OperationControl,
    ) -> OperationControlResult<()> {
        self.0.replace_init_entries(config, update.0, control)
    }
}

pub(in crate::preprocess) fn merge_source_grid(
    frontmatter: &MermaidConfig,
    origins: &mut GridSource,
    directives: &MermaidConfig,
    directive_origins: GridSource,
    control: &OperationControl,
) -> OperationControlResult<Option<Value>> {
    grid_config::merge_source_grid(
        frontmatter,
        &mut origins.0,
        directives,
        directive_origins.0,
        control,
    )
}

pub(in crate::preprocess) fn sanitize_section(
    config: &mut Value,
    source: &GridSource,
    control: &OperationControl,
) -> OperationControlResult<crate::Result<()>> {
    let result = grid_config::sanitize_grid_section(config, &source.0, control)?;
    Ok(result.map_err(|GridSourceError { message, origin }| {
        let diagnostic = ParseDiagnostic::new(message).with_code(GridCoordinateError::CODE);
        let diagnostic = match origin {
            Some(GridSourceOrigin::Exact(span)) => {
                diagnostic.with_span(span, ParseDiagnosticSpanKind::Exact)
            }
            Some(GridSourceOrigin::Fallback(span)) => {
                diagnostic.with_span(span, ParseDiagnosticSpanKind::Fallback)
            }
            None => diagnostic,
        };
        Error::SourceConfig { diagnostic }
    }))
}

pub(crate) fn validate_grid_for_parser<T>(
    parsed: crate::Result<T>,
    config: &MermaidConfig,
    diagram_type: &str,
    builtin: bool,
    control: &OperationControl,
) -> OperationControlResult<crate::Result<T>> {
    use merman_model::family::{DiagramFamilyId, diagram_type_family_id};

    let Ok(model) = parsed else { return Ok(parsed) };
    // The Flow family parsers admit the map at their DB boundary before inline validation.
    // A custom parser replacing a built-in parser still uses this map check.
    if config.get_str("layout") != Some("grid")
        || (builtin
            && matches!(
                diagram_type_family_id(diagram_type),
                Some(
                    DiagramFamilyId::FLOWCHART
                        | DiagramFamilyId::SWIMLANE
                        | DiagramFamilyId::AGENTFLOW
                )
            ))
    {
        return Ok(Ok(model));
    }
    Ok(validate_configured_grid(config, diagram_type, control)?.map(|()| model))
}

pub(crate) fn validate_configured_grid(
    config: &MermaidConfig,
    diagram_type: &str,
    control: &OperationControl,
) -> OperationControlResult<crate::Result<()>> {
    let result = grid_config::validate_configured_grid(config, control)?;
    Ok(result.map_err(|error| {
        Error::diagram_parse_diagnostic(
            diagram_type,
            ParseDiagnostic::new(error.to_string()).with_code(GridCoordinateError::CODE),
        )
    }))
}

#[cfg(test)]
#[cfg(feature = "source-config")]
mod tests {
    use super::*;
    #[cfg(feature = "lean-flowchart")]
    use serde_json::json;

    #[cfg(feature = "lean-flowchart")]
    #[test]
    fn source_arrays_merge_by_slot_and_init_directives_replace_by_id() {
        let parser = crate::SemanticParser::new();
        let frontmatter = "---\r\nconfig:\r\n  grid:\r\n    placements:\r\n      service: [{row: 1, column: -2}, {row: -3}]\r\n---\r\n";
        let init = "%%{init: {\"grid\": {\"placements\": {\"service\": [{\"row\": 5}]}}}}%%\n";
        let body = "flowchart LR\nservice --> target\n";
        let source = format!("{frontmatter}{init}{body}");
        let result = parser.parse_diagram_sync(&source).unwrap();
        assert_eq!(
            result.metadata.config.as_value()["grid"]["placements"]["service"],
            json!([
                {"row": 5, "column": -2}, {"row": -3},
            ])
        );

        let prior = "%%{init: {\"grid\": {\"placements\": {\"service\": [{\"column\": 3}, {\"row\": 7}], \"spare\": {\"row\": 1}}}}}%%\n";
        let result = parser
            .parse_diagram_sync(&format!("{prior}{init}{body}"))
            .unwrap();
        assert_eq!(
            result.metadata.config.as_value()["grid"]["placements"],
            json!({
                "service": [{"row": 5}], "spare": {"row": 1},
            })
        );
    }

    #[cfg(feature = "lean-flowchart")]
    #[test]
    fn grid_diagnostics_keep_the_winning_field_and_original_byte_span() {
        let source = concat!(
            "\u{feff}---\r\nconfig:\r\n  grid:\r\n    placements:\r\n      'a.💡[1]': [{row: 1, column: -2}, {}]\r\n---\r\n",
            "%%{init: {grid: {placements: {'a.💡[1]': [{column: NaN, row: -1}]}}}}%%\r\n",
            "flowchart LR\nA\n",
        );
        let assert_error = |error: Error| {
            let Error::SourceConfig { diagnostic } = error else {
                panic!("{error}")
            };
            assert_eq!(diagnostic.code(), Some(GridCoordinateError::CODE));
            assert_eq!(
                diagnostic.span_kind(),
                crate::ParseDiagnosticSpanKind::Exact
            );
            let start = source.find("column: NaN").unwrap();
            assert_eq!(
                diagnostic.span(),
                Some(SourceSpan::new(start, start + "column".len()))
            );
            assert_eq!(
                diagnostic.message(),
                r#"GRID_INVALID_COORDINATE: Invalid column for placement "a.💡[1][0]": expected a safe integer; received NaN (number)."#
            );
        };
        let parser = crate::SemanticParser::new();
        assert_error(parser.parse_diagram_sync(source).unwrap_err());
        #[cfg(feature = "lean-presentation")]
        assert_error(
            crate::MermaidEngine::new()
                .parse_metadata_sync(source)
                .unwrap_err(),
        );
        #[cfg(feature = "editor-facts")]
        match parser.capture_diagram_snapshot_sync(source) {
            crate::SemanticSnapshotCapture::Failed { error, .. } => assert_error(error),
            other => panic!("{other:?}"),
        }
    }

    #[cfg(feature = "lean-flowchart")]
    #[test]
    fn grid_source_validation_respects_single_and_multiple_init_detection_order() {
        let parser = crate::SemanticParser::new();
        let bad = "%%{init: {\"grid\": {\"placements\": {\"service\": {\"row\": 1.5}}}}}%%\n";
        let good = "%%{init: {\"grid\": {\"placements\": {\"service\": {\"row\": 2}}}}}%%\n";
        assert!(matches!(
            parser.parse_diagram_sync(&format!("{bad}no diagram")),
            Err(Error::DetectType(_))
        ));
        assert!(matches!(
            parser.parse_diagram_sync(&format!("{bad}{good}no diagram")),
            Err(Error::SourceConfig { .. })
        ));
        let frontmatter = "---\nconfig:\n  grid:\n    placements:\n      A: {row: 1.5}\n---\n";
        let noop = "%%{init: {\"look\": \"classic\"}}%%\n";
        assert!(matches!(
            parser.parse_diagram_sync(&format!("{frontmatter}{noop}{noop}no diagram")),
            Err(Error::DetectType(_))
        ));
        assert!(matches!(
            parser.parse_diagram_sync(&format!("{frontmatter}%%{{init}}%%\nno diagram")),
            Err(Error::SourceConfig { .. })
        ));
        assert!(matches!(
            parser.parse_diagram_sync(&format!("{bad}flowchart LR\nA -->")),
            Err(Error::SourceConfig { .. })
        ));
    }

    #[cfg(feature = "lean-flowchart")]
    #[test]
    fn grid_single_init_can_clear_frontmatter_overrides_before_admission() {
        let parser = crate::SemanticParser::new();
        let frontmatter = "---\nconfig:\n  grid:\n    placements:\n      A: [{row: 0.5}]\n---\n";
        let body = "flowchart LR\nA\n";
        for (init, expected) in [
            (r#"{"grid":null}"#, None),
            (r#"{"grid":{"placements":null}}"#, Some(json!({}))),
            (
                r#"{"grid":{"placements":{"A":{"column":2}}}}"#,
                Some(json!({"placements": {}})),
            ),
            (
                r#"{"grid":{"placements":{"A":{"4294967294":{"column":2}}}}}"#,
                Some(json!({"placements": {}})),
            ),
        ] {
            let source = format!("{frontmatter}%%{{init: {init}}}%%\n{body}");
            let parsed = parser.parse_diagram_sync(&source).unwrap();
            assert_eq!(
                parsed.metadata.config.get("grid"),
                expected.as_ref(),
                "{init}"
            );
        }
    }

    #[test]
    fn grid_init_keeps_explicit_type_preprocessing_independent_of_detection() {
        let control = OperationControl::new();
        let source =
            "%%{init: {\"grid\": {\"placements\": {\"A\": {\"row\": 1}}}}}%%\ncustom input";
        let preprocessed = crate::preprocess::preprocess_builtin_semantic_controlled(
            source,
            Some("custom-test"),
            crate::CompatibilityPolicy::default(),
            &crate::MermaidConfig::empty_object(),
            &control,
        )
        .unwrap()
        .unwrap();
        assert_eq!(preprocessed.code(), "custom input");
        assert_eq!(
            preprocessed.config.as_value()["grid"]["placements"]["A"]["row"],
            1
        );
    }

    #[cfg(feature = "lean-flowchart")]
    #[test]
    fn grid_frontmatter_alias_preserves_nonfinite_coordinate_through_slot_merges() {
        let parser = crate::SemanticParser::new()
            .with_compatibility_policy(crate::CompatibilityPolicy::Mermaid12);
        let frontmatter = "---\ncoordinate: &bad .nan\nconfig:\n  grid:\n    placements:\n      A: [{row: *bad}]\n---\n";
        let retain_row =
            "%%{init: {\"grid\": {\"placements\": {\"A\": {\"0\": {\"column\": 2}}}}}}%%\n";
        let replace_row = "%%{init: {\"grid\": {\"placements\": {\"A\": [{\"row\": 0}]}}}}%%\n";
        let body = "flowchart LR\nA\n";
        let error = parser
            .parse_diagram_sync(&format!("{frontmatter}{retain_row}{body}"))
            .unwrap_err();
        let Error::SourceConfig { diagnostic } = error else {
            panic!("{error}")
        };
        assert_eq!(diagnostic.code(), Some(GridCoordinateError::CODE));
        assert!(diagnostic.message().ends_with("received NaN (number)."));
        let result = parser
            .parse_diagram_sync(&format!("{frontmatter}{replace_row}{body}"))
            .unwrap();
        assert_eq!(
            result.metadata.config.as_value()["grid"]["placements"]["A"],
            json!([{"row": 0}])
        );
    }

    #[cfg(feature = "lean-flowchart")]
    #[test]
    fn configured_grid_validates_after_body_and_checks_row_before_column() {
        let parser = crate::SemanticParser::new().with_site_config(MermaidConfig::from_value(json!({
            "layout": "grid", "grid": {"placements": {"unknown": [false, {"column": "x", "row": null}]}},
        })));
        let assert_error = |error: Error, code| {
            let Error::DiagramParse { diagnostic, .. } = error else {
                panic!("{error}")
            };
            assert_eq!(diagnostic.code(), code);
            if code.is_some() {
                assert!(
                    diagnostic
                        .message()
                        .contains(r#"Invalid row for placement "unknown[1]""#)
                );
            }
        };
        assert_error(
            parser.parse_diagram_sync("flowchart LR\nA-->").unwrap_err(),
            None,
        );
        assert_error(
            parser.parse_diagram_sync("flowchart LR\nA").unwrap_err(),
            Some(GridCoordinateError::CODE),
        );
        #[cfg(feature = "lean-presentation")]
        {
            let engine = crate::MermaidEngine::new().with_site_config(crate::presentation::SourcePresentationConfig::from_value(json!({
                "layout": "grid", "grid": {"placements": {"unknown": [false, {"column": "x", "row": null}]}},
            })));
            assert_error(
                engine
                    .parse_diagram_for_render_model_sync(
                        "flowchart LR\nA",
                        crate::ParseOptions::strict(),
                    )
                    .unwrap_err(),
                Some(GridCoordinateError::CODE),
            );
        }
    }
}
