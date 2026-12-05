//! Admission for decoded source `grid.placements` from Mermaid 12.4.0 `gridPlacement.ts`.

#[path = "source.rs"]
mod source;

use crate::grid_coordinate::{
    GridCoordinateError, GridCoordinateField, GridCoordinateValue, validate_grid_coordinate,
};
use merman_model::config::{MermaidConfig, replace_value_nonrecursive};
use merman_model::{OperationControl, OperationControlResult};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub use source::{GridSource, GridSourceOrigin, merge_source_grid};

#[derive(Debug)]
pub struct GridSourceError {
    pub message: String,
    pub origin: Option<GridSourceOrigin>,
}

pub fn sanitize_grid_section(
    config: &mut Value,
    source: &GridSource,
    control: &OperationControl,
) -> OperationControlResult<Result<(), GridSourceError>> {
    let Some(placements) = config
        .get_mut("grid")
        .and_then(|grid| grid.get_mut("placements"))
    else {
        return Ok(Ok(()));
    };
    match sanitize_source_grid_placements(placements, source, control)? {
        Ok(Some(value)) => replace_value_nonrecursive(placements, value),
        Ok(None) => {}
        Err(error) => {
            return Ok(Err(GridSourceError {
                message: error.to_string(),
                origin: source.origin(&error),
            }));
        }
    }
    Ok(Ok(()))
}

pub fn validate_configured_grid<'config>(
    config: &'config MermaidConfig,
    control: &OperationControl,
) -> OperationControlResult<Result<(), GridCoordinateError<'config>>> {
    if config.get_str("layout") != Some("grid") {
        return Ok(Ok(()));
    }
    let Some(placements) = config
        .get_path(&["grid", "placements"])
        .and_then(Value::as_object)
    else {
        return Ok(Ok(()));
    };
    for (id, entry) in ordered_entries(placements, &GridSource::default(), control)? {
        for (index, placement) in placement_occurrences(entry) {
            control.checkpoint()?;
            let Some(placement) = placement.as_object() else {
                continue;
            };
            for field in [GridCoordinateField::Row, GridCoordinateField::Column] {
                if let Err(error) = validate_grid_coordinate(
                    id,
                    index,
                    field,
                    placement.get(field.as_str()).map(GridCoordinateValue::from),
                ) {
                    return Ok(Err(error));
                }
            }
        }
    }
    control.checkpoint()?;
    Ok(Ok(()))
}

/// Filters a borrowed source placement dictionary into a new value. Only retained keys and
/// scalar fields are copied. `None` leaves a non-container to the surrounding source policy.
fn sanitize_source_grid_placements<'a>(
    placements: &'a Value,
    source: &GridSource,
    control: &OperationControl,
) -> OperationControlResult<Result<Option<Value>, GridCoordinateError<'a>>> {
    control.checkpoint()?;
    let placements = match placements {
        Value::Array(_) => return Ok(Ok(Some(Value::Array(Vec::new())))),
        Value::Object(placements) => placements,
        _ => return Ok(Ok(None)),
    };

    let mut output = Map::new();
    'ids: for (id, entry) in ordered_entries(placements, source, control)? {
        control.checkpoint()?;
        if matches!(id, "__proto__" | "constructor" | "prototype") {
            continue;
        }
        let sanitized = match entry {
            Value::Object(item) => match sanitize_placement(id, None, item, source, control)? {
                Ok(value) => value,
                Err(error) => return Ok(Err(error)),
            },
            Value::Array(items) if !items.is_empty() => {
                // A malformed slot drops its entire ID before any coordinate is checked.
                for item in items {
                    control.checkpoint()?;
                    if !item.is_object() {
                        continue 'ids;
                    }
                }
                let mut sanitized = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    let item = item.as_object().expect("all slots are objects");
                    match sanitize_placement(id, Some(index), item, source, control)? {
                        Ok(value) => sanitized.push(value),
                        Err(error) => return Ok(Err(error)),
                    }
                }
                Value::Array(sanitized)
            }
            _ => continue,
        };
        output.insert(id.to_owned(), sanitized);
    }
    control.checkpoint()?;
    Ok(Ok(Some(Value::Object(output))))
}

fn ordered_entries<'a>(
    placements: &'a Map<String, Value>,
    source: &GridSource,
    control: &OperationControl,
) -> OperationControlResult<impl Iterator<Item = (&'a str, &'a Value)> + use<'a>> {
    // Object.keys visits canonical array-index IDs numerically before other authored IDs.
    let mut ordered = BTreeMap::new();
    for (id, entry) in placements {
        control.checkpoint()?;
        let order = match js_array_index(id) {
            Some(index) => (false, index as usize),
            None => (true, source.entry_order(id).unwrap_or(usize::MAX)),
        };
        ordered.insert((order, id.as_str()), entry);
    }
    Ok(ordered.into_iter().map(|((_, id), value)| (id, value)))
}

fn js_array_index(id: &str) -> Option<u32> {
    if id != "0" && !matches!(id.as_bytes().first(), Some(b'1'..=b'9')) {
        return None;
    }
    id.parse::<u32>().ok().filter(|&index| index < u32::MAX)
}

fn placement_occurrences(entry: &Value) -> impl Iterator<Item = (Option<usize>, &Value)> {
    let items = entry.as_array();
    items.is_none().then_some((None, entry)).into_iter().chain(
        items
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(index, item)| (Some(index), item)),
    )
}

fn sanitize_placement<'a>(
    id: &'a str,
    index: Option<usize>,
    placement: &'a Map<String, Value>,
    source: &GridSource,
    control: &OperationControl,
) -> OperationControlResult<Result<Value, GridCoordinateError<'a>>> {
    control.checkpoint()?;
    let mut output = Map::new();
    for (field, nonfinite) in source.coordinate_order(id, index) {
        control.checkpoint()?;
        let Some(value) = placement.get(field.as_str()) else {
            continue;
        };
        let coordinate = nonfinite.map_or_else(|| value.into(), GridCoordinateValue::Number);
        if let Err(error) = validate_grid_coordinate(id, index, field, Some(coordinate)) {
            return Ok(Err(error));
        }
        output.insert(field.as_str().to_owned(), value.clone());
    }
    for (key, accepted) in [
        ("horizontalAlign", ["left", "center", "right"]),
        ("verticalAlign", ["top", "center", "bottom"]),
    ] {
        if let Some(value) = placement
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| accepted.contains(value))
        {
            output.insert(key.to_owned(), Value::String(value.to_owned()));
        }
    }
    Ok(Ok(Value::Object(output)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "directive-config")]
    use crate::directives::decode_directive_controlled;
    use crate::grid_config::GridPlacementsSource;
    use crate::{MappedSource, SourceEdit};
    use merman_model::{OperationPhase, SourceSpan};
    use serde_json::json;

    #[test]
    fn source_keeps_literal_ids_and_filters_the_fixed_placement_shape() {
        let input = json!({
            "constructor": {"row": null},
            "prototype": {"row": null},
            "__proto__": {"row": null},
            "protocolGateway": {"row": 0, "column": -2, "theme": "dark", "horizontalAlign": "left"},
            "__proto__hack": {"horizontalAlign": "bottom", "verticalAlign": "center"},
            "prototypeA": {"verticalAlign": "top"},
            "constructorNode": {"horizontalAlign": "center"},
            "constraintSolver": {"nested": {"row": null}},
            "group.with[1]/💡": [{"row": -3, "horizontalAlign": "right", "verticalAlign": "bottom"}, {}],
            "": {},
            "scalar": true,
            "null": null,
        });
        assert_eq!(
            sanitize(&input),
            Some(json!({
                "protocolGateway": {"row": 0, "column": -2, "horizontalAlign": "left"},
                "__proto__hack": {"verticalAlign": "center"},
                "prototypeA": {"verticalAlign": "top"},
                "constructorNode": {"horizontalAlign": "center"},
                "constraintSolver": {},
                "group.with[1]/💡": [{"row": -3, "horizontalAlign": "right", "verticalAlign": "bottom"}, {}],
                "": {},
            }))
        );
    }

    #[test]
    fn malformed_occurrence_lists_are_dropped_before_reading_their_coordinates() {
        let input = json!({
            "empty": [],
            "null-later": [{"row": 0.5}, null],
            "array-first": [[], {"column": "1"}],
            "scalar-last": [{"row": true}, "bad"],
            "valid": [{}, {"column": 2}],
        });
        assert_eq!(
            sanitize(&input),
            Some(json!({"valid": [{}, {"column": 2}]}))
        );
    }

    #[test]
    fn placements_array_is_emptied_and_scalars_are_left_to_the_caller() {
        assert_eq!(sanitize(&json!([{"row": null}])), Some(json!([])));
        assert_eq!(sanitize(&json!("unchanged")), None);
        assert_eq!(sanitize(&Value::Null), None);
    }

    #[cfg(feature = "directive-config")]
    #[test]
    fn source_field_order_and_occurrence_indexes_determine_the_first_error() {
        for (object, field) in [
            (r#"{"row":null,"column":"1"}"#, GridCoordinateField::Row),
            (r#"{"column":"1","row":null}"#, GridCoordinateField::Column),
        ] {
            let (placements, source) =
                decoded(&format!(r#"{{"service":[{{}},{object},{{"row":true}}]}}"#));
            let error =
                sanitize_source_grid_placements(&placements, &source, &OperationControl::new())
                    .unwrap()
                    .unwrap_err();
            assert_eq!(error.placement_id, "service");
            assert_eq!(error.occurrence_index, Some(1));
            assert_eq!(error.field, field);
        }
    }

    #[cfg(feature = "directive-config")]
    #[test]
    fn source_ids_follow_javascript_index_order_then_authored_order() {
        for (text, expected_id) in [
            (
                r#"{"z":{"row":null},"10":{"row":null},"2":{"row":null}}"#,
                "2",
            ),
            (
                r#"{"4294967295":{"row":null},"4294967294":{"row":null}}"#,
                "4294967294",
            ),
            (
                r#"{"z":{"row":null},"01":{"row":null},"+1":{"row":null},"-0":{"row":null},"a":{"row":null}}"#,
                "z",
            ),
        ] {
            let (placements, source) = decoded(text);
            let error =
                sanitize_source_grid_placements(&placements, &source, &OperationControl::new())
                    .unwrap()
                    .unwrap_err();
            assert_eq!(error.placement_id, expected_id);
            assert_eq!(error.occurrence_index, None);
        }
    }

    #[test]
    fn cancellation_uses_the_callers_phase_and_has_no_partial_value() {
        let mut input = json!({"grid": {"placements": {"service": [{"row": 1}, {"row": null}]}}});
        let original = input.clone();
        let control = OperationControl::new().for_phase(OperationPhase::Parse);
        control.cancel_after_checkpoints(4);
        let cancellation =
            sanitize_grid_section(&mut input, &GridSource::default(), &control).unwrap_err();
        assert_eq!(cancellation.phase, OperationPhase::Parse);
        assert_eq!(input, original);
    }

    #[test]
    fn source_grid_section_keeps_fallback_without_editor_capture() {
        let prefix = "%% comment\r\n";
        let text = "%% comment\r\ngrid:\r\n  placements:";
        let original_key = text.find("placements").unwrap();
        let local_key = original_key - prefix.len();
        let span = SourceSpan::new(original_key, original_key + "placements".len());
        let control = OperationControl::new();
        let mut source = MappedSource::new_controlled(text, false, &control).unwrap();
        source
            .apply_edits(vec![SourceEdit::delete(0..prefix.len())], &control)
            .unwrap();
        let origins = GridSource::capture(
            &source,
            Some(GridPlacementsSource {
                key_span: Some(local_key..local_key + "placements".len()),
                entries: Vec::new(),
            }),
            0,
            SourceSpan::new(0, source.text().len()),
            &control,
        )
        .unwrap();
        let mut config = json!({"grid": {"placements": {"service": {"row": false}}}});
        let original = config.clone();
        let error = sanitize_grid_section(&mut config, &origins, &control)
            .unwrap()
            .unwrap_err();
        assert!(matches!(error.origin, Some(GridSourceOrigin::Fallback(actual)) if actual == span));
        assert_eq!(
            error.message,
            r#"GRID_INVALID_COORDINATE: Invalid row for placement "service": expected a safe integer; received false (boolean)."#
        );
        assert_eq!(config, original);
    }

    fn sanitize(placements: &Value) -> Option<Value> {
        sanitize_source_grid_placements(
            placements,
            &GridSource::default(),
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap()
    }

    #[cfg(feature = "directive-config")]
    fn decoded(text: &str) -> (Value, GridSource) {
        let raw = format!("init: {{grid: {{placements: {text}}}}}");
        let control = OperationControl::new();
        let source = MappedSource::new_controlled(&raw, false, &control).unwrap();
        let decoded = decode_directive_controlled(&raw, &control)
            .unwrap()
            .directive
            .unwrap();
        let origins = GridSource::capture(
            &source,
            decoded.grid_placements,
            0,
            SourceSpan::new(0, raw.len()),
            &control,
        )
        .unwrap();
        (decoded.args.unwrap()["grid"]["placements"].clone(), origins)
    }
}
