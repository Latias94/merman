use indexmap::IndexMap;
#[cfg(feature = "source-config")]
use merman_core_preprocess::yaml::{
    YamlInlineBudget, parse_mermaid_inline_yaml_with_budget_controlled,
};
use merman_model::{
    OperationControl, OperationControlResult,
    config::inline_config_scalar_to_string,
    families::sequence::{
        LINETYPE_ACTIVE_END, LINETYPE_ACTIVE_START, LINETYPE_AUTONUMBER,
        LINETYPE_CENTRAL_CONNECTION, LINETYPE_CENTRAL_CONNECTION_REVERSE, LINETYPE_NOTE,
        SequenceActor, SequenceActorLifecycle, SequenceAutonumber, SequenceBox,
        SequenceDiagramModel, SequenceMessage, SequenceMessagePayload, SequenceNote,
    },
    text::is_ecmascript_whitespace,
};
use rustc_hash::FxHashMap;
use serde_json::{Value, json};
use std::collections::BTreeMap;

use super::ast::Action;
use super::json_object::parse_json_object;

#[derive(Debug, Clone)]
struct ParsedText {
    text: String,
    wrap: Option<bool>,
}

#[derive(Debug, Clone)]
struct Actor {
    name: String,
    description: String,
    wrap: bool,
    actor_type: String,
    box_index: Option<usize>,
    links: IndexMap<String, Value>,
    properties: serde_json::Map<String, Value>,
    lifecycle: SequenceActorLifecycle,
}

#[derive(Debug, Clone)]
struct Message {
    id: String,
    from: Option<String>,
    to: Option<String>,
    message: SequenceMessagePayload,
    wrap: bool,
    message_type: i32,
    activate: bool,
    placement: Option<i32>,
    central_connection: i32,
}

#[derive(Debug, Default)]
struct SignalInput {
    from: Option<String>,
    to: Option<String>,
    message: Option<ParsedText>,
    message_type: i32,
    activate: bool,
    placement: Option<i32>,
    central_connection: i32,
}

#[derive(Debug, Clone)]
struct Note {
    actor: Value,
    placement: i32,
    message: String,
    wrap: bool,
}

#[derive(Debug, Clone)]
struct SeqBox {
    name: Option<String>,
    fill: String,
    wrap: bool,
    actor_keys: Vec<String>,
}

#[derive(Debug)]
pub(super) struct SequenceDb {
    actors: FxHashMap<String, Actor>,
    actor_order: Vec<String>,
    messages: Vec<Message>,
    activation_depths: FxHashMap<String, i64>,
    notes: Vec<Note>,
    boxes: Vec<SeqBox>,
    current_box: Option<usize>,
    wrap_enabled: Option<bool>,
    #[cfg(feature = "source-config")]
    inline_yaml_budget: YamlInlineBudget,

    created_actors: FxHashMap<String, usize>,
    destroyed_actors: FxHashMap<String, usize>,
    last_created: Option<String>,
    last_destroyed: Option<String>,

    title: Option<String>,
    acc_title: Option<String>,
    acc_descr: Option<String>,
}

impl Default for SequenceDb {
    fn default() -> Self {
        Self {
            actors: FxHashMap::default(),
            actor_order: Vec::new(),
            messages: Vec::new(),
            activation_depths: FxHashMap::default(),
            notes: Vec::new(),
            boxes: Vec::new(),
            current_box: None,
            wrap_enabled: None,
            #[cfg(feature = "source-config")]
            inline_yaml_budget: YamlInlineBudget::default_shared(false),
            created_actors: FxHashMap::default(),
            destroyed_actors: FxHashMap::default(),
            last_created: None,
            last_destroyed: None,
            title: None,
            acc_title: None,
            acc_descr: None,
        }
    }
}

impl SequenceDb {
    #[allow(dead_code)]
    pub(super) fn new(wrap_enabled: Option<bool>) -> Self {
        Self::with_yaml_anchor_policy(wrap_enabled, false)
    }

    pub(super) fn with_yaml_anchor_policy(
        wrap_enabled: Option<bool>,
        reject_yaml_anchors: bool,
    ) -> Self {
        #[cfg(not(feature = "source-config"))]
        let _ = reject_yaml_anchors;
        Self {
            wrap_enabled,
            #[cfg(feature = "source-config")]
            inline_yaml_budget: YamlInlineBudget::default_shared(reject_yaml_anchors),
            ..Default::default()
        }
    }

    fn auto_wrap(&self) -> bool {
        self.wrap_enabled.unwrap_or(false)
    }

    fn ensure_actor(&mut self, id: &str) {
        if self.actors.contains_key(id) {
            return;
        }
        let id_owned = id.to_string();
        self.actor_order.push(id_owned.clone());
        self.actors.insert(
            id_owned.clone(),
            Actor {
                name: id_owned.clone(),
                description: id_owned,
                wrap: self.auto_wrap(),
                actor_type: "participant".to_string(),
                box_index: None,
                links: IndexMap::new(),
                properties: serde_json::Map::new(),
                lifecycle: SequenceActorLifecycle::default(),
            },
        );
    }

    fn add_actor(
        &mut self,
        id: &str,
        description: Option<String>,
        actor_type: &str,
        participant_meta: Option<Value>,
    ) -> std::result::Result<(), String> {
        let mut actor_type = actor_type.to_string();
        let mut config_alias = None;
        if let Some(meta) = participant_meta.as_ref() {
            if let Some(obj) = meta.as_object()
                && let Some(t) = obj.get("type").and_then(inline_config_scalar_to_string)
            {
                actor_type = t;
            }
            if let Some(obj) = meta.as_object() {
                config_alias = obj.get("alias").and_then(inline_config_scalar_to_string);
            }
        }

        let mut description = description.map(|s| self.parse_message(&s));
        if let Some(alias) = config_alias.filter(|alias| !alias.is_empty())
            && description.as_ref().is_none_or(|text| text.text == id)
        {
            description = Some(ParsedText {
                text: alias,
                wrap: description.as_ref().and_then(|text| text.wrap),
            });
        }

        let mut assigned_box = self.current_box;
        let mut lifecycle = SequenceActorLifecycle::default();
        if let Some(existing) = self.actors.get_mut(id) {
            if let Some(current_box) = self.current_box
                && let Some(old_box) = existing.box_index
                && old_box != current_box
            {
                let old_name = self.boxes[old_box].name.as_deref().unwrap_or("undefined");
                let new_name = self.boxes[current_box]
                    .name
                    .as_deref()
                    .unwrap_or("undefined");
                return Err(format!(
                    "A same participant should only be defined in one Box: {} can't be in '{}' and in '{}' at the same time.",
                    existing.name, old_name, new_name
                ));
            }

            assigned_box = existing.box_index.or(self.current_box);
            existing.box_index = assigned_box;
            // Mermaid assigns the box before reusing an actor with no new description.
            if description.is_none() {
                return Ok(());
            }
            // Lifecycle ownership is independent of Mermaid's replaceable actor display record.
            lifecycle = existing.lifecycle;
        } else {
            self.actor_order.push(id.to_string());
        }

        let description = description.unwrap_or_else(|| ParsedText {
            text: id.to_string(),
            wrap: None,
        });
        let wrap = description.wrap.unwrap_or(self.auto_wrap());
        self.actors.insert(
            id.to_string(),
            Actor {
                name: id.to_string(),
                description: description.text,
                wrap,
                actor_type,
                box_index: assigned_box,
                links: IndexMap::new(),
                properties: serde_json::Map::new(),
                lifecycle,
            },
        );

        if let Some(current_box) = self.current_box {
            self.boxes[current_box].actor_keys.push(id.to_string());
        }

        Ok(())
    }

    fn parse_message(&self, raw: &str) -> ParsedText {
        let trimmed = raw.trim_matches(is_ecmascript_whitespace);
        let (wrap, cleaned) = if let Some(rest) = trimmed
            .strip_prefix(":wrap:")
            .or_else(|| trimmed.strip_prefix("wrap:"))
        {
            (Some(true), rest.trim_matches(is_ecmascript_whitespace))
        } else if let Some(rest) = trimmed
            .strip_prefix(":nowrap:")
            .or_else(|| trimmed.strip_prefix("nowrap:"))
        {
            (Some(false), rest.trim_matches(is_ecmascript_whitespace))
        } else {
            (None, trimmed)
        };

        ParsedText {
            text: cleaned.to_string(),
            wrap,
        }
    }

    fn add_signal(&mut self, signal: SignalInput) {
        let msg_text = signal.message.unwrap_or(ParsedText {
            text: String::new(),
            wrap: None,
        });
        let wrap = msg_text.wrap.unwrap_or(self.auto_wrap());

        // Count activation records by raw ID, independently of actor declarations and display data.
        // A Vec<Message> reaches its byte-capacity limit before a signed 64-bit depth can overflow.
        if matches!(
            signal.message_type,
            LINETYPE_ACTIVE_START | LINETYPE_ACTIVE_END
        ) && let Some(actor) = signal.from.as_deref().filter(|id| !id.is_empty())
        {
            let change = if signal.message_type == LINETYPE_ACTIVE_START {
                1
            } else {
                -1
            };
            if let Some(depth) = self.activation_depths.get_mut(actor) {
                *depth += change;
            } else {
                self.activation_depths.insert(actor.to_string(), change);
            }
        }

        self.messages.push(Message {
            id: self.messages.len().to_string(),
            from: signal.from,
            to: signal.to,
            message: SequenceMessagePayload::Text(msg_text.text),
            wrap,
            message_type: signal.message_type,
            activate: signal.activate,
            placement: signal.placement,
            central_connection: signal.central_connection,
        });
    }

    fn activation_count(&self, actor: &str) -> i64 {
        self.activation_depths.get(actor).copied().unwrap_or(0)
    }

    fn add_autonumber(&mut self, start: Option<f64>, step: Option<f64>, visible: bool) {
        self.messages.push(Message {
            id: self.messages.len().to_string(),
            from: None,
            to: None,
            message: SequenceMessagePayload::Autonumber(SequenceAutonumber {
                start,
                step,
                visible,
            }),
            wrap: false,
            message_type: LINETYPE_AUTONUMBER,
            activate: false,
            placement: None,
            central_connection: 0,
        });
    }

    fn add_note(&mut self, actors: Vec<String>, placement: i32, raw_text: String) {
        let parsed = self.parse_message(&raw_text);
        let wrap = parsed.wrap.unwrap_or(self.auto_wrap());

        let actor_value = match actors.as_slice() {
            [a] => Value::String(a.clone()),
            [a, b] => json!([a, b]),
            _ => json!(actors),
        };

        self.notes.push(Note {
            actor: actor_value.clone(),
            placement,
            message: parsed.text.clone(),
            wrap,
        });

        let (from, to) = match actors.as_slice() {
            [a] => (Some(a.clone()), Some(a.clone())),
            [a, b] => (Some(a.clone()), Some(b.clone())),
            _ => (
                actors.first().cloned(),
                actors.get(1).cloned().or_else(|| actors.first().cloned()),
            ),
        };

        self.messages.push(Message {
            id: self.messages.len().to_string(),
            from,
            to,
            message: SequenceMessagePayload::Text(parsed.text),
            wrap,
            message_type: LINETYPE_NOTE,
            activate: false,
            placement: Some(placement),
            central_connection: 0,
        });
    }

    pub(super) fn apply_controlled(
        &mut self,
        action: Action,
        control: &OperationControl,
    ) -> OperationControlResult<std::result::Result<(), String>> {
        control.checkpoint()?;
        let participant_meta = match &action {
            Action::AddParticipant { config, .. } => {
                match parse_participant_meta_controlled(
                    config.as_deref(),
                    #[cfg(feature = "source-config")]
                    &mut self.inline_yaml_budget,
                    control,
                )? {
                    Ok(meta) => meta,
                    Err(error) => return Ok(Err(error)),
                }
            }
            Action::CreateParticipant { id, config, .. } => {
                if self.actors.contains_key(id) {
                    return Ok(Err("It is not possible to have actors with the same id, even if one is destroyed before the next is created. Use 'AS' aliases to simulate the behavior".to_string()));
                }
                match parse_participant_meta_controlled(
                    config.as_deref(),
                    #[cfg(feature = "source-config")]
                    &mut self.inline_yaml_budget,
                    control,
                )? {
                    Ok(meta) => meta,
                    Err(error) => return Ok(Err(error)),
                }
            }
            _ => None,
        };
        control.checkpoint()?;
        Ok(self.apply_prepared(action, participant_meta))
    }

    fn apply_prepared(
        &mut self,
        action: Action,
        participant_meta: Option<Value>,
    ) -> std::result::Result<(), String> {
        match action {
            Action::SetTitle(t) => {
                self.title = Some(t);
                Ok(())
            }
            Action::SetAccTitle(t) => {
                self.acc_title = Some(t);
                Ok(())
            }
            Action::SetAccDescr(t) => {
                self.acc_descr = Some(t);
                Ok(())
            }

            Action::EnsureParticipant { id } => {
                self.ensure_actor(&id);
                Ok(())
            }
            Action::AddParticipant {
                id,
                description,
                draw,
                config,
            } => {
                let _ = config;
                self.add_actor(&id, description, &draw, participant_meta)
            }

            Action::CreateParticipant {
                id,
                description,
                draw,
                config,
            } => {
                if self.actors.contains_key(&id) {
                    return Err("It is not possible to have actors with the same id, even if one is destroyed before the next is created. Use 'AS' aliases to simulate the behavior".to_string());
                }
                self.last_created = Some(id.clone());
                let _ = config;
                self.add_actor(&id, description, &draw, participant_meta)?;
                self.created_actors.insert(id, self.messages.len());
                Ok(())
            }
            Action::DestroyParticipant { id } => {
                self.last_destroyed = Some(id.clone());
                self.destroyed_actors.insert(id, self.messages.len());
                Ok(())
            }

            Action::ControlSignal { signal_type, text } => {
                let msg = text.as_deref().map(|t| self.parse_message(t));
                self.add_signal(SignalInput {
                    message: msg,
                    message_type: signal_type,
                    ..Default::default()
                });
                Ok(())
            }

            Action::BoxStart { header } => {
                self.add_box(&header);
                Ok(())
            }
            Action::BoxEnd => {
                self.current_box = None;
                Ok(())
            }

            Action::AddLinks { actor, text } => {
                self.add_links(&actor, &text);
                Ok(())
            }
            Action::AddLink { actor, text } => {
                self.add_link(&actor, &text);
                Ok(())
            }
            Action::AddProperties { actor, text } => {
                self.add_properties(&actor, &text);
                Ok(())
            }
            Action::AddDetails { actor, text } => {
                let _ = (actor, text);
                Ok(())
            }

            Action::AddMessage {
                from,
                to,
                signal_type,
                text,
                activate,
                central_connection,
            } => {
                if let Some(last_created) = self.last_created.clone() {
                    if to != last_created {
                        return Err(format!(
                            "The created participant {last_created} does not have an associated creating message after its declaration. Please check the sequence diagram."
                        ));
                    }
                    self.last_created = None;
                    if let Some(actor) = self.actors.get_mut(&last_created) {
                        actor.lifecycle.created_at = Some(self.messages.len());
                    }
                } else if let Some(last_destroyed) = self.last_destroyed.clone() {
                    if from != last_destroyed && to != last_destroyed {
                        return Err(format!(
                            "The destroyed participant {last_destroyed} does not have an associated destroying message after its declaration. Please check the sequence diagram."
                        ));
                    }
                    self.last_destroyed = None;
                    if let Some(actor) = self.actors.get_mut(&last_destroyed) {
                        actor.lifecycle.destroyed_at = Some(self.messages.len());
                    }
                }

                let msg = self.parse_message(&text);
                self.add_signal(SignalInput {
                    from: Some(from),
                    to: Some(to),
                    message: Some(msg),
                    message_type: signal_type,
                    activate,
                    central_connection,
                    ..Default::default()
                });
                Ok(())
            }

            Action::ActiveStart { actor } => {
                self.add_signal(SignalInput {
                    from: Some(actor),
                    message_type: LINETYPE_ACTIVE_START,
                    ..Default::default()
                });
                Ok(())
            }
            Action::ActiveEnd { actor } => {
                if self.activation_count(&actor) < 1 {
                    return Err(format!(
                        "Trying to inactivate an inactive participant ({actor})"
                    ));
                }
                self.add_signal(SignalInput {
                    from: Some(actor),
                    message_type: LINETYPE_ACTIVE_END,
                    ..Default::default()
                });
                Ok(())
            }
            Action::CentralConnection { actor } => {
                self.add_signal(SignalInput {
                    from: Some(actor),
                    message_type: LINETYPE_CENTRAL_CONNECTION,
                    ..Default::default()
                });
                Ok(())
            }
            Action::CentralConnectionReverse { actor } => {
                self.add_signal(SignalInput {
                    from: Some(actor),
                    message_type: LINETYPE_CENTRAL_CONNECTION_REVERSE,
                    ..Default::default()
                });
                Ok(())
            }

            Action::AddNote {
                actors,
                placement,
                text,
            } => {
                self.add_note(actors, placement, text);
                Ok(())
            }

            Action::Autonumber {
                start,
                step,
                visible,
            } => {
                self.add_autonumber(start, step, visible);
                Ok(())
            }
        }
    }

    fn add_box(&mut self, raw: &str) {
        let data = self.parse_box_data(raw);
        let wrap = data.wrap.unwrap_or(self.auto_wrap());
        self.boxes.push(SeqBox {
            name: data.text,
            fill: data.color,
            wrap,
            actor_keys: Vec::new(),
        });
        self.current_box = Some(self.boxes.len() - 1);
    }

    fn parse_box_data(&self, raw: &str) -> BoxData {
        let (color, title) = box_color_and_title(raw);
        let parsed_title = self.parse_message(title);
        let text = if parsed_title.text.is_empty() {
            None
        } else {
            Some(parsed_title.text)
        };

        BoxData {
            text,
            color: color.to_string(),
            wrap: parsed_title.wrap,
        }
    }

    fn add_links(&mut self, actor: &str, raw_text: &str) {
        let text = self.parse_message(raw_text);
        let s = unescape_entities(&text.text);
        let Some(links) = parse_json_object(&s) else {
            return;
        };
        let Some(a) = self.actors.get_mut(actor) else {
            return;
        };
        a.links
            .extend(links.into_iter().filter(|(_, value)| value.is_string()));
    }

    fn add_link(&mut self, actor: &str, raw_text: &str) {
        let text = self.parse_message(raw_text);
        let s = unescape_entities(&text.text);
        let Some(idx) = s.find('@') else {
            return;
        };
        let (left, right) = s.split_at(idx);
        let label = left
            .strip_suffix(' ')
            .unwrap_or(left)
            .trim_matches(is_ecmascript_whitespace);
        let url = right
            .trim_start_matches('@')
            .trim_matches(is_ecmascript_whitespace);
        if label.is_empty() || url.is_empty() {
            return;
        }
        let Some(a) = self.actors.get_mut(actor) else {
            return;
        };
        a.links
            .insert(label.to_string(), Value::String(url.to_string()));
    }

    fn add_properties(&mut self, actor: &str, raw_text: &str) {
        let text = self.parse_message(raw_text);
        let s = unescape_entities(&text.text);
        let Some(properties) = parse_json_object(&s) else {
            return;
        };
        let Some(a) = self.actors.get_mut(actor) else {
            return;
        };
        a.properties.extend(properties);
    }

    pub(super) fn into_model(mut self) -> SequenceDiagramModel {
        let mut actors = std::mem::take(&mut self.actors);
        let mut actors_typed = BTreeMap::new();
        let mut actor_lifecycles = Vec::with_capacity(self.actor_order.len());
        for id in &self.actor_order {
            if let Some(a) = actors.remove(id) {
                actor_lifecycles.push(a.lifecycle);
                actors_typed.insert(
                    id.clone(),
                    SequenceActor {
                        name: a.name,
                        description: a.description,
                        wrap: a.wrap,
                        actor_type: a.actor_type,
                        links: a.links,
                        properties: a.properties,
                    },
                );
            } else {
                actor_lifecycles.push(SequenceActorLifecycle::default());
            }
        }

        let messages = std::mem::take(&mut self.messages)
            .into_iter()
            .map(|m| SequenceMessage {
                id: m.id,
                from: m.from,
                to: m.to,
                message: m.message,
                wrap: m.wrap,
                message_type: m.message_type,
                activate: m.activate,
                placement: m.placement,
                central_connection: m.central_connection,
            })
            .collect();

        let notes = std::mem::take(&mut self.notes)
            .into_iter()
            .map(|n| SequenceNote {
                actor: n.actor,
                placement: n.placement,
                message: n.message,
                wrap: n.wrap,
            })
            .collect();

        let boxes = std::mem::take(&mut self.boxes)
            .into_iter()
            .map(|b| SequenceBox {
                name: b.name,
                wrap: b.wrap,
                fill: b.fill,
                actor_keys: b.actor_keys,
            })
            .collect();

        SequenceDiagramModel {
            title: self.title,
            acc_title: self.acc_title,
            acc_descr: self.acc_descr,
            actor_order: std::mem::take(&mut self.actor_order),
            actors: actors_typed,
            messages,
            notes,
            boxes,
            created_actors: std::mem::take(&mut self.created_actors)
                .into_iter()
                .collect(),
            destroyed_actors: std::mem::take(&mut self.destroyed_actors)
                .into_iter()
                .collect(),
            actor_lifecycles: Some(actor_lifecycles),
        }
    }
}

fn parse_participant_meta_controlled(
    input: Option<&str>,
    #[cfg(feature = "source-config")] budget: &mut YamlInlineBudget,
    control: &OperationControl,
) -> OperationControlResult<std::result::Result<Option<Value>, String>> {
    let Some(input) = input else {
        return Ok(Ok(None));
    };
    #[cfg(feature = "source-config")]
    {
        Ok(
            parse_mermaid_inline_yaml_with_budget_controlled(input, None, None, budget, control)?
                .map(Some),
        )
    }
    #[cfg(not(feature = "source-config"))]
    {
        let _ = input;
        control.checkpoint()?;
        Ok(Err(
            merman_model::source::SourceCapability::SourceConfig.to_string()
        ))
    }
}

#[derive(Debug, Clone)]
struct BoxData {
    text: Option<String>,
    color: String,
    wrap: Option<bool>,
}

fn unescape_entities(input: &str) -> String {
    input.replace("&equals;", "=").replace("&amp;", "&")
}

pub fn box_color_and_title(input: &str) -> (&str, &str) {
    let input = input.trim_matches(is_ecmascript_whitespace);
    let (color, title) = split_box_color_and_title(input);
    if color.is_empty() || is_css_color_value(color) {
        (
            if color.is_empty() {
                "transparent"
            } else {
                color
            },
            title.trim_matches(is_ecmascript_whitespace),
        )
    } else {
        ("transparent", input)
    }
}

fn split_box_color_and_title(input: &str) -> (&str, &str) {
    for prefix in ["rgba", "rgb", "hsla", "hsl"] {
        // Unlike the case-insensitive lexer, SequenceDB's color extraction regex is case-sensitive.
        if input.starts_with(prefix)
            && let Some(end) = input.rfind(')')
        {
            let color = &input[..=end];
            let rest = &input[end + 1..];
            return (color, rest);
        }
    }

    let mut end = 0usize;
    for (idx, c) in input.char_indices() {
        if c.is_ascii_alphanumeric() || c == '_' {
            end = idx + c.len_utf8();
            continue;
        }
        break;
    }
    (&input[..end], &input[end..])
}

#[cfg(feature = "css-styles")]
fn is_css_color_value(input: &str) -> bool {
    if input.is_empty() {
        return false;
    }
    let lower = input.to_ascii_lowercase();
    if lower == "transparent" {
        return true;
    }
    if (lower.starts_with("rgb(")
        || lower.starts_with("rgba(")
        || lower.starts_with("hsl(")
        || lower.starts_with("hsla("))
        && lower.ends_with(')')
    {
        // The selected regex greedily captures through the final ')'. A second
        // top-level CSS value invalidates that capture, rather than its first function.
        let mut parser = cssparser::Parser::new(input);
        return matches!(parser.next(), Ok(cssparser::Token::Function(_)))
            && parser.expect_exhausted().is_ok();
    }
    if !lower.chars().all(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    cssparser::color::parse_named_color(&lower).is_ok()
}

#[cfg(not(feature = "css-styles"))]
fn is_css_color_value(input: &str) -> bool {
    input.eq_ignore_ascii_case("transparent") || merman_model::css_color::parse(input).is_some()
}

#[cfg(not(feature = "css-styles"))]
pub(super) fn requires_box_color(input: &str) -> bool {
    let (color, _) = split_box_color_and_title(input.trim_matches(is_ecmascript_whitespace));
    !color.is_empty()
        && (is_css_color_value(color)
            || ["rgb(", "rgba(", "hsl(", "hsla("]
                .iter()
                .any(|prefix| color.starts_with(prefix)))
}

#[cfg(test)]
mod activation_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_created_participant_wins_over_invalid_inline_config() {
        let control = OperationControl::new();
        let mut db = SequenceDb::new(None);
        db.apply_controlled(
            Action::AddParticipant {
                id: "A".to_string(),
                description: None,
                draw: "participant".to_string(),
                config: None,
            },
            &control,
        )
        .unwrap()
        .unwrap();

        control.cancel_after_checkpoints(1);
        let error = db
            .apply_controlled(
                Action::CreateParticipant {
                    id: "A".to_string(),
                    description: None,
                    draw: "participant".to_string(),
                    config: Some("type: &pending [*pending]".to_string()),
                },
                &control,
            )
            .unwrap()
            .unwrap_err();

        assert!(error.contains("same id"), "{error}");
        assert_eq!(
            control.checkpoint().unwrap_err().reason,
            merman_model::CancelReason::Requested
        );
    }

    #[test]
    #[cfg(feature = "source-config")]
    fn cancellation_after_inline_config_leaves_the_participant_unapplied() {
        // This mapping uses nine budgeted YAML checkpoints plus the initial DB checkpoint.
        // A successful replay needs one more checkpoint before mutating either DB record.
        for successful_checkpoints in [10, 11] {
            let control = OperationControl::new();
            control.cancel_after_checkpoints(successful_checkpoints);
            let mut db = SequenceDb::new(None);
            let result = db.apply_controlled(
                Action::CreateParticipant {
                    id: "A".to_owned(),
                    description: None,
                    draw: "participant".to_owned(),
                    config: Some("alias: Customer".to_owned()),
                },
                &control,
            );
            if successful_checkpoints == 10 {
                let error = result.expect_err("the pre-mutation checkpoint preserves cancellation");
                assert_eq!(error.reason, merman_model::CancelReason::Requested);
                assert!(db.actors.is_empty());
                assert!(db.actor_order.is_empty());
                assert!(db.created_actors.is_empty());
                assert!(db.last_created.is_none());
            } else {
                result.unwrap().unwrap();
                assert_eq!(db.actors["A"].description, "Customer");
                assert_eq!(db.created_actors["A"], 0);
                assert_eq!(
                    control.checkpoint().unwrap_err().reason,
                    merman_model::CancelReason::Requested
                );
            }
        }
    }
}
