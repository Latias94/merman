#[cfg(feature = "yaml-editor")]
use std::collections::BTreeMap;

use merman_model::{OperationControl, OperationControlResult};
#[cfg(feature = "yaml-editor")]
use serde_json::Map;
use serde_json::Value;

use super::{NodeId, YamlCollectionText, YamlNode, YamlValueBuilder};
#[cfg(feature = "yaml-editor")]
use super::{YamlConfigReplacement, YamlInsertOrder, YamlInsertOrderRequest};

impl YamlValueBuilder {
    pub(super) fn capture_collection_text(
        &self,
        allowed_keys: &[&'static str],
        remaining_bytes: &mut usize,
        control: &OperationControl,
    ) -> OperationControlResult<Option<YamlCollectionText>> {
        let mut text = YamlCollectionText::new();
        if allowed_keys.is_empty() {
            return Ok(Some(text));
        }
        let Some(YamlNode::Mapping(entries)) = self.root.map(|root| &self.arena[root.0]) else {
            return Ok(Some(text));
        };
        for (index, (key, node)) in entries.iter().enumerate() {
            if index.is_multiple_of(64) {
                control.checkpoint()?;
            }
            if matches!(
                self.arena[node.0],
                YamlNode::Sequence(_) | YamlNode::Mapping(_)
            ) {
                for (index, &allowed) in allowed_keys.iter().enumerate() {
                    if index != 0 && index.is_multiple_of(64) {
                        control.checkpoint()?;
                    }
                    if allowed == key.as_str() {
                        // Preserve authored order through aliases and nested objects.
                        let Some(json) =
                            self.project_ordered_json(*node, remaining_bytes, control)?
                        else {
                            return Ok(None);
                        };
                        text.insert(allowed, json);
                        break;
                    }
                }
            }
        }
        Ok(Some(text))
    }

    pub(super) fn project_ordered_json(
        &self,
        root: NodeId,
        remaining_bytes: &mut usize,
        control: &OperationControl,
    ) -> OperationControlResult<Option<String>> {
        let mut output = String::new();
        if !append_ordered_yaml_json(
            &self.arena,
            JsonTask::Visit(root),
            &mut output,
            *remaining_bytes,
            self.max_nesting_depth.saturating_add(1),
            control,
        )? {
            return Ok(None);
        }
        *remaining_bytes -= output.len();
        Ok(Some(output))
    }

    #[cfg(feature = "yaml-editor")]
    pub(super) fn config_replacement_controlled(
        &self,
        input: &str,
        request: YamlInsertOrderRequest<'_>,
        fields: &Map<String, Value>,
        control: &OperationControl,
    ) -> OperationControlResult<Option<YamlConfigReplacement>> {
        let Some(slot) = &self.config_slot else {
            return Ok(None);
        };
        let Some(value_span) = slot.span_controlled(input, control)? else {
            return Ok(None);
        };
        if !fields
            .get(request.insert_key)
            .is_some_and(|value| value.is_object() || value.is_null())
        {
            return Ok(None);
        }
        let Some(root) = self.root else {
            return Ok(None);
        };
        let Some((_, node)) = self.mapping_member(root, request.insert_key, control)? else {
            return Ok(None);
        };
        let max_bytes = request
            .max_bytes
            .min(crate::directives::MAX_DIRECTIVE_CONFIG_PARSE_BYTES);
        let mut ordered_config = String::new();
        if !append_ordered_yaml_json(
            &self.arena,
            JsonTask::Visit(node),
            &mut ordered_config,
            max_bytes,
            request.max_depth.saturating_sub(1),
            control,
        )? {
            return Ok(None);
        }
        let compatibility = self.compatibility_order_controlled(
            YamlInsertOrderRequest {
                max_bytes: max_bytes - ordered_config.len(),
                ..request
            },
            fields,
            control,
        )?;
        if compatibility == YamlInsertOrder::ExceededBudget {
            return Ok(None);
        }
        Ok(Some(YamlConfigReplacement {
            value_span,
            ordered_config: ordered_config.into(),
            compatibility,
        }))
    }

    #[cfg(feature = "yaml-editor")]
    pub(super) fn compatibility_order_controlled(
        &self,
        request: YamlInsertOrderRequest<'_>,
        fields: &Map<String, Value>,
        control: &OperationControl,
    ) -> OperationControlResult<YamlInsertOrder> {
        for (index, (key, _)) in request.routes.iter().enumerate() {
            if index.is_multiple_of(64) {
                control.checkpoint()?;
            }
            if fields.contains_key(*key) {
                return Ok(match self.frontmatter_insert_order(request, control)? {
                    Some(json) => YamlInsertOrder::Captured(json.into()),
                    None => YamlInsertOrder::ExceededBudget,
                });
            }
        }
        Ok(YamlInsertOrder::NoRoutes)
    }

    #[cfg(feature = "yaml-editor")]
    pub(super) fn frontmatter_insert_order(
        &self,
        request: YamlInsertOrderRequest<'_>,
        control: &OperationControl,
    ) -> OperationControlResult<Option<String>> {
        let Some(YamlNode::Mapping(entries)) = self.root.map(|root| &self.arena[root.0]) else {
            return Ok(None);
        };
        let mut roots = BTreeMap::new();
        for (index, (key, node)) in entries.iter().enumerate() {
            if index.is_multiple_of(64) {
                control.checkpoint()?;
            }
            roots.insert(key.as_str(), *node);
        }
        let mut projected: Vec<(&str, NodeId)> = Vec::new();
        let mut projected_indices: BTreeMap<&str, usize> = BTreeMap::new();
        let mut minimum_bytes = 2usize;
        for (index, &(source, namespace)) in request.routes.iter().enumerate() {
            if index.is_multiple_of(64) {
                control.checkpoint()?;
            }
            let Some(&node) = roots.get(source) else {
                continue;
            };
            if let Some(&previous) = projected_indices.get(namespace) {
                projected[previous].1 = node;
            } else {
                // Count two key quotes, a colon, the shortest value, and any comma.
                minimum_bytes = minimum_bytes
                    .saturating_add(namespace.len())
                    .saturating_add(4 + usize::from(!projected.is_empty()));
                if minimum_bytes > request.max_bytes {
                    return Ok(None);
                }
                projected_indices.insert(namespace, projected.len());
                projected.push((namespace, node));
            }
        }
        let mut json = String::from("{");
        let written = append_ordered_yaml_json(
            &self.arena,
            JsonTask::Mapping(JsonMappingEntries::Projected(projected.iter()), false),
            &mut json,
            request.max_bytes,
            request.max_depth,
            control,
        )?;
        Ok(written.then_some(json))
    }
}

enum JsonTask<'a> {
    Visit(NodeId),
    Sequence(std::slice::Iter<'a, NodeId>, bool),
    Mapping(JsonMappingEntries<'a>, bool),
}

enum JsonMappingEntries<'a> {
    Source(std::slice::Iter<'a, (String, NodeId)>),
    #[cfg(feature = "yaml-editor")]
    Projected(std::slice::Iter<'a, (&'a str, NodeId)>),
}

impl<'a> Iterator for JsonMappingEntries<'a> {
    type Item = (&'a str, NodeId);

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Source(entries) => entries.next().map(|(key, node)| (key.as_str(), *node)),
            #[cfg(feature = "yaml-editor")]
            Self::Projected(entries) => entries.next().copied(),
        }
    }
}

fn append_ordered_yaml_json<'a>(
    arena: &'a [YamlNode],
    first: JsonTask<'a>,
    output: &mut String,
    max_bytes: usize,
    max_depth: usize,
    control: &OperationControl,
) -> OperationControlResult<bool> {
    let mut tasks = vec![first];
    let mut steps = 0usize;
    while let Some(task) = tasks.pop() {
        if tasks.len() >= max_depth
            && matches!(&task, JsonTask::Mapping(..) | JsonTask::Sequence(..))
        {
            return Ok(false);
        }
        if steps.is_multiple_of(64) {
            control.checkpoint()?;
        }
        steps += 1;
        match task {
            JsonTask::Visit(node) => match &arena[node.0] {
                YamlNode::Scalar {
                    value: Value::String(value),
                    ..
                } => {
                    if !append_json_string(output, value, max_bytes, control)? {
                        return Ok(false);
                    }
                }
                YamlNode::Scalar { value, .. } => {
                    output.push_str(&value.to_string());
                }
                YamlNode::Sequence(items) => {
                    output.push('[');
                    tasks.push(JsonTask::Sequence(items.iter(), false));
                }
                YamlNode::Mapping(entries) => {
                    output.push('{');
                    tasks.push(JsonTask::Mapping(
                        JsonMappingEntries::Source(entries.iter()),
                        false,
                    ));
                }
            },
            JsonTask::Sequence(mut items, comma) => {
                if let Some(item) = items.next() {
                    if comma {
                        output.push(',');
                    }
                    tasks.push(JsonTask::Sequence(items, true));
                    tasks.push(JsonTask::Visit(*item));
                } else {
                    output.push(']');
                }
            }
            JsonTask::Mapping(mut entries, comma) => {
                if let Some((key, value)) = entries.next() {
                    if comma {
                        output.push(',');
                    }
                    if !append_json_string(output, key, max_bytes, control)? {
                        return Ok(false);
                    }
                    output.push(':');
                    tasks.push(JsonTask::Mapping(entries, true));
                    tasks.push(JsonTask::Visit(value));
                } else {
                    output.push('}');
                }
            }
        }
        if output.len() > max_bytes {
            return Ok(false);
        }
    }
    control.checkpoint()?;
    Ok(true)
}

fn append_json_string(
    output: &mut String,
    mut text: &str,
    max_bytes: usize,
    control: &OperationControl,
) -> OperationControlResult<bool> {
    const CHUNK_BYTES: usize = 4 * 1024;
    if max_bytes.saturating_sub(output.len()) < 2 {
        return Ok(false);
    }
    output.push('"');
    while !text.is_empty() {
        let end = text.floor_char_boundary(CHUNK_BYTES);
        let (chunk, remaining) = text.split_at(end);
        let quoted = serde_json::to_string(chunk).expect("strings are serializable to JSON");
        let escaped = &quoted[1..quoted.len() - 1];
        if escaped.len() >= max_bytes - output.len() {
            return Ok(false);
        }
        output.push_str(escaped);
        if !remaining.is_empty() {
            control.checkpoint()?;
        }
        text = remaining;
    }
    output.push('"');
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_json_string_chunks_preserve_utf8_and_observe_cancellation() {
        let value = "界\n\"\\".repeat(3000);
        let mut output = String::new();
        let expected = serde_json::to_string(&value).unwrap();
        assert!(
            append_json_string(
                &mut output,
                &value,
                expected.len(),
                &OperationControl::new()
            )
            .unwrap()
        );
        assert_eq!(output, serde_json::to_string(&value).unwrap());

        let control = OperationControl::new();
        control.cancel_after_checkpoints(1);
        output.clear();
        assert!(append_json_string(&mut output, &value, expected.len(), &control).is_err());
    }
}
