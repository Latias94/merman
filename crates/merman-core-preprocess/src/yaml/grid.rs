//! Grid placement source-order projection and nonfinite coordinate tracking for YAML decoding.

use crate::grid_coordinate::GridCoordinateField;
use merman_model::{OperationControl, OperationControlResult};
use std::ops::Range;

use super::scalar::YamlNonfiniteNumber;
use super::{
    GridPlacementFieldSource, GridPlacementOccurrenceSource, GridPlacementSource,
    GridPlacementsSource, MappingKey, NodeId, Role, YamlNode, YamlValueBuilder,
};

/// Numeric values that cannot be represented in the decoded inline JSON object.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, Default)]
pub struct InlineGridNonfinite {
    row: Option<YamlNonfiniteNumber>,
    column: Option<YamlNonfiniteNumber>,
}

impl InlineGridNonfinite {
    pub fn get(self, field: GridCoordinateField) -> Option<f64> {
        match field {
            GridCoordinateField::Row => self.row,
            GridCoordinateField::Column => self.column,
        }
        .map(YamlNonfiniteNumber::as_f64)
    }
}

#[derive(Clone, Copy)]
pub(super) enum GridYamlScope {
    Ignore,
    Root,
    InlineRoot,
    Config,
    GridSection,
    Placements,
    Placement,
    Occurrence,
    Coordinate,
}

impl GridYamlScope {
    pub(super) fn captures_key(self, key: &str) -> bool {
        match self {
            Self::GridSection => key == "placements",
            Self::Placements | Self::Placement | Self::Occurrence => true,
            _ => false,
        }
    }
}

impl YamlValueBuilder {
    pub(super) fn grid_scope_for_role(&self, role: &Role) -> GridYamlScope {
        use GridYamlScope as Grid;

        if matches!(self.grid_root_scope, Grid::Ignore) {
            return Grid::Ignore;
        }
        let parent = self
            .stack
            .last()
            .map_or(Grid::Ignore, |frame| frame.grid_scope);
        match (parent, role) {
            (_, Role::Root) => self.grid_root_scope,
            (Grid::Placement, Role::SequenceItem) => Grid::Occurrence,
            (parent, Role::MappingValue(MappingKey::String { name, .. })) => {
                match (parent, name.as_str()) {
                    (Grid::Root, "config") => Grid::Config,
                    (Grid::Config, "grid") => Grid::GridSection,
                    (Grid::GridSection, "placements") => Grid::Placements,
                    (Grid::Placements, _) => Grid::Placement,
                    (Grid::Placement | Grid::Occurrence | Grid::InlineRoot, "row" | "column") => {
                        Grid::Coordinate
                    }
                    _ => Grid::Ignore,
                }
            }
            _ => Grid::Ignore,
        }
    }

    pub(super) fn has_grid_placements_path_controlled(
        &self,
        control: &OperationControl,
    ) -> OperationControlResult<bool> {
        let Some(root) = self.root else {
            return Ok(false);
        };
        let Some((_, config)) = self.mapping_member(root, "config", control)? else {
            return Ok(false);
        };
        let Some((_, grid)) = self.mapping_member(config, "grid", control)? else {
            return Ok(false);
        };
        Ok(self.mapping_member(grid, "placements", control)?.is_some())
    }

    /// Runs only after successful materialization. Entries and fields copy disjoint materialized
    /// object keys, occurrences correspond to materialized mapping nodes, and no vector reserves
    /// for skipped items. Each alias use is charged independently by materialization.
    pub(super) fn grid_placements_source(
        &self,
        control: &OperationControl,
    ) -> OperationControlResult<Option<GridPlacementsSource>> {
        let Some(root) = self.root else {
            return Ok(None);
        };
        let Some((_, config)) = self.mapping_member(root, "config", control)? else {
            return Ok(None);
        };
        let Some((_, grid)) = self.mapping_member(config, "grid", control)? else {
            return Ok(None);
        };
        let Some((slot, placements)) = self.mapping_member(grid, "placements", control)? else {
            return Ok(None);
        };
        let mut source = GridPlacementsSource {
            key_span: self.grid_key_span(grid, slot),
            entries: Vec::new(),
        };
        for (slot, (id, node)) in self.mapping_entries(placements).iter().enumerate() {
            if slot.is_multiple_of(64) {
                control.checkpoint()?;
            }
            let mut occurrences = Vec::new();
            match &self.arena[node.0] {
                YamlNode::Mapping(_) => {
                    occurrences.push(self.grid_occurrence(*node, None, control)?);
                }
                YamlNode::Sequence(items) => {
                    for (index, item) in items.iter().copied().enumerate() {
                        if index.is_multiple_of(64) {
                            control.checkpoint()?;
                        }
                        if matches!(self.arena[item.0], YamlNode::Mapping(_)) {
                            occurrences.push(self.grid_occurrence(item, Some(index), control)?);
                        }
                    }
                }
                YamlNode::Scalar { .. } => {}
            }
            source.entries.push(GridPlacementSource {
                id: id.clone(),
                key_span: self.grid_key_span(placements, slot),
                occurrences,
            });
        }
        Ok(Some(source))
    }

    fn grid_occurrence(
        &self,
        node: NodeId,
        index: Option<usize>,
        control: &OperationControl,
    ) -> OperationControlResult<GridPlacementOccurrenceSource> {
        let mut fields = Vec::new();
        for (slot, (name, value)) in self.mapping_entries(node).iter().enumerate() {
            if slot.is_multiple_of(64) {
                control.checkpoint()?;
            }
            fields.push(GridPlacementFieldSource {
                name: name.clone(),
                key_span: self.grid_key_span(node, slot),
                nonfinite: match name.as_str() {
                    "row" | "column" => self
                        .grid_nonfinite_scalars
                        .get(value)
                        .copied()
                        .map(YamlNonfiniteNumber::as_f64),
                    _ => None,
                },
            });
        }
        Ok(GridPlacementOccurrenceSource { index, fields })
    }

    fn grid_key_span(&self, node: NodeId, slot: usize) -> Option<Range<usize>> {
        let spans = self.grid_key_spans.get(&node)?;
        let index = spans
            .binary_search_by_key(&slot, |(entry, _)| *entry)
            .ok()?;
        Some(spans[index].1.clone())
    }

    pub(super) fn take_inline_root_fields(
        &mut self,
        mut order: Option<&mut Vec<String>>,
        nonfinite: Option<&mut InlineGridNonfinite>,
        control: &OperationControl,
    ) -> OperationControlResult<()> {
        let mut found = InlineGridNonfinite::default();
        let capture_nonfinite = nonfinite.is_some() && !self.grid_nonfinite_scalars.is_empty();
        if (order.is_some() || capture_nonfinite)
            && let Some(YamlNode::Mapping(entries)) = self.root.map(|root| &mut self.arena[root.0])
        {
            if let Some(order) = &mut order {
                order.reserve(entries.len());
            }
            for (index, (key, value)) in entries.drain(..).enumerate() {
                if index.is_multiple_of(64) {
                    control.checkpoint()?;
                }
                if capture_nonfinite && let Some(&value) = self.grid_nonfinite_scalars.get(&value) {
                    match GridCoordinateField::from_key(&key) {
                        Some(GridCoordinateField::Row) => found.row = Some(value),
                        Some(GridCoordinateField::Column) => found.column = Some(value),
                        None => {}
                    }
                }
                if let Some(order) = &mut order {
                    order.push(key);
                }
            }
        }
        if let Some(nonfinite) = nonfinite {
            *nonfinite = found;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::yaml::{
        Capture, YAML_PARSER_MAX_INPUT_BYTES, YamlValueCapture,
        parse_mermaid_inline_yaml_controlled,
        parse_mermaid_inline_yaml_with_root_fields_controlled, parse_yaml_controlled,
        parse_yaml_frontmatter_capture_controlled, parse_yaml_value,
    };
    use merman_model::json::{JSON_OBJECT_ENTRY_CHARGE_BYTES, JSON_VALUE_CHARGE_BYTES};
    use serde_json::{Value, json};
    use std::mem::size_of;

    fn capture_grid_yaml(input: &str) -> YamlValueCapture {
        let captured = parse_yaml_frontmatter_capture_controlled(
            input,
            16,
            &[],
            #[cfg(feature = "yaml-editor")]
            None,
            &OperationControl::new(),
        )
        .unwrap();
        #[cfg(feature = "yaml-editor")]
        let (captured, _) = captured;
        captured
    }

    #[test]
    fn inline_grid_nonfinite_projects_resolved_root_scalars_in_the_value_decode() {
        let control = OperationControl::new();
        let input = "z: &num .NAN, b: &text '.nan', row: *num, column: *text, a: {row: -.inf}";
        let mut order = Vec::new();
        let mut nonfinite = InlineGridNonfinite::default();
        let value = parse_mermaid_inline_yaml_with_root_fields_controlled(
            input,
            Some(&mut order),
            Some(&mut nonfinite),
            &control,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            value,
            parse_mermaid_inline_yaml_controlled(input, &control)
                .unwrap()
                .unwrap()
        );
        assert_eq!(order, ["z", "b", "row", "column", "a"]);
        assert!(nonfinite.get(GridCoordinateField::Row).unwrap().is_nan());
        assert_eq!(nonfinite.get(GridCoordinateField::Column), None);

        let input = "row: !!str .nan, column: !!float '-.Inf'";
        let value = parse_mermaid_inline_yaml_with_root_fields_controlled(
            input,
            None,
            Some(&mut nonfinite),
            &control,
        )
        .unwrap()
        .unwrap();
        assert_eq!(value["column"], "-.Inf");
        assert_eq!(nonfinite.get(GridCoordinateField::Row), None);
        assert_eq!(
            nonfinite.get(GridCoordinateField::Column),
            Some(f64::NEG_INFINITY)
        );
    }

    #[test]
    fn grid_yaml_coordinates_distinguish_nonfinite_numbers_from_strings() {
        for (spelling, expected) in [
            (".nan", Some(f64::NAN)),
            (".NaN", Some(f64::NAN)),
            (".NAN", Some(f64::NAN)),
            (".inf", Some(f64::INFINITY)),
            ("+.Inf", Some(f64::INFINITY)),
            ("-.INF", Some(f64::NEG_INFINITY)),
            ("'.nan'", None),
            (r#"".inf""#, None),
            ("!!str .nan", None),
            ("! .nan", None),
            ("+.nan", None),
            (".n_an", None),
            (".nAn", None),
            ("null", None),
            ("-3", None),
        ] {
            let input =
                format!("config:\n  grid:\n    placements:\n      A:\n        row: {spelling}\n");
            let captured = capture_grid_yaml(&input);
            assert_eq!(captured.value, parse_yaml_value(&input, 16), "{spelling}");
            let source = captured.grid_placements.unwrap();
            let field = &source.entries[0].occurrences[0].fields[0];
            assert_eq!(
                field.nonfinite.map(f64::to_bits),
                expected.map(f64::to_bits),
                "{spelling}"
            );
        }
    }

    #[test]
    fn grid_yaml_aliases_keep_nonfinite_coordinate_provenance() {
        let captured = capture_grid_yaml(
            r#"
scalar: &nonfinite .NaN
quoted: &text '.nan'
defaults: &placement {column: -.Inf, row: *nonfinite}
ordinary: {row: *nonfinite, column: *text}
config:
  grid:
    placements:
      A: *placement
      B: [{row: *nonfinite, column: *text, note: *nonfinite}]
      C: {<<: *placement, row: 3}
"#,
        );
        let value = captured.value.unwrap();
        assert_eq!(value["ordinary"], json!({"row": ".NaN", "column": ".nan"}));

        let entries = captured.grid_placements.unwrap().entries;
        let fields = &entries[0].occurrences[0].fields;
        assert_eq!(fields[0].name, "column");
        assert_eq!(fields[0].nonfinite, Some(f64::NEG_INFINITY));
        assert_eq!(fields[1].name, "row");
        assert!(fields[1].nonfinite.is_some_and(f64::is_nan));
        assert!(fields.iter().all(|field| field.key_span.is_none()));

        let slot = &entries[1].occurrences[0];
        assert_eq!(slot.index, Some(0));
        assert!(slot.fields[0].nonfinite.is_some_and(f64::is_nan));
        assert!(
            slot.fields[1..]
                .iter()
                .all(|field| field.nonfinite.is_none())
        );

        let fields = &entries[2].occurrences[0].fields;
        assert_eq!(fields[0].name, "<<");
        assert!(fields.iter().all(|field| field.nonfinite.is_none()));
        let literal_merge_key = &value["config"]["grid"]["placements"]["C"];
        assert_eq!(literal_merge_key["row"], 3);
        assert!(literal_merge_key.get("column").is_none());
    }

    #[test]
    fn grid_yaml_occurrences_use_the_materialized_alias_budget() {
        let input = concat!(
            "row: &row {row: 1}\n",
            "config: {grid: {placements: {A: *row, B: [null, *row, *row]}}}\n",
        );
        let bytes = 25 * JSON_VALUE_CHARGE_BYTES
            + 10 * JSON_OBJECT_ENTRY_CHARGE_BYTES
            + size_of::<Vec<Value>>()
            + 37;
        let control = OperationControl::new();
        let parse = |budget| {
            parse_yaml_controlled(
                input,
                YAML_PARSER_MAX_INPUT_BYTES,
                16,
                budget,
                Capture {
                    grid_placements: true,
                    ..Capture::default()
                },
                &control,
            )
            .unwrap()
        };
        let captured = parse(bytes - 1);
        assert!(
            matches!(captured.value, Err(message) if message.contains("safe materialization budget"))
        );
        assert!(captured.grid_placements.is_none());

        let captured = parse(bytes);
        assert!(captured.value.is_ok());
        let entries = captured.grid_placements.unwrap().entries;
        assert_eq!(entries[0].id, "A");
        assert_eq!(entries[0].occurrences[0].index, None);
        assert_eq!(entries[1].id, "B");
        assert_eq!(entries[1].occurrences.len(), 2);
        for (occurrence, index) in entries[1].occurrences.iter().zip(1..) {
            assert_eq!(occurrence.index, Some(index));
            assert_eq!(occurrence.fields[0].name, "row");
            assert!(occurrence.fields[0].key_span.is_none());
        }
    }

    #[test]
    fn grid_yaml_tagged_nonfinite_floats_are_scoped_to_direct_coordinates() {
        let captured = capture_grid_yaml(
            "config: {grid: {placements: {A: {row: !!float '.nan', column: !!float +.Inf}}}}",
        );
        assert!(captured.value.is_ok());
        let source = captured.grid_placements.unwrap();
        let fields = &source.entries[0].occurrences[0].fields;
        assert!(fields[0].nonfinite.is_some_and(f64::is_nan));
        assert_eq!(fields[1].nonfinite, Some(f64::INFINITY));

        for (input, expected) in [
            (
                "outside: !!float .nan\nconfig: {grid: {placements: {A: {row: 1}}}}",
                None,
            ),
            (
                "outside: &tagged !!float '-.Inf'\nconfig: {grid: {placements: {A: {row: *tagged}}}}",
                Some(f64::NEG_INFINITY),
            ),
        ] {
            let captured = capture_grid_yaml(input);
            assert_eq!(captured.value, parse_yaml_value(input, 16));
            assert_eq!(captured.value.unwrap().get("outside"), Some(&Value::Null));
            let source = captured.grid_placements.unwrap();
            assert_eq!(
                source.entries[0].occurrences[0].fields[0].nonfinite,
                expected
            );
        }
        let input = "config: {grid: {placements: {A: {row: !!float +.nan}}}}";
        let captured = capture_grid_yaml(input);
        assert_eq!(captured.value, parse_yaml_value(input, 16));
        assert!(
            captured
                .value
                .unwrap_err()
                .contains("invalid YAML float scalar")
        );
        assert!(captured.grid_placements.is_none());
    }
}
