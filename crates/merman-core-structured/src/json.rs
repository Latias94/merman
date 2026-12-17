//! Raw-body preamble splitter and bounded parser for `json`, `json-beta`, `yaml`, and `yaml-beta`.

use merman_core_preprocess::yaml::{
    YamlInlineBudget, YamlTreeNode, parse_mermaid_inline_yaml_with_budget_controlled,
    parse_yaml_tree_controlled,
};
use merman_model::families::json::{
    JsonClassDef, JsonDiagramModel, JsonMember, JsonStyled, JsonValue,
};
use merman_model::{
    MAX_DIAGRAM_NESTING_DEPTH, OperationControl, OperationControlResult, SourceSpan,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JsonParseOptions {
    pub reject_yaml_anchors: bool,
}

impl Default for JsonParseOptions {
    fn default() -> Self {
        Self {
            reject_yaml_anchors: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonParseIssue {
    pub message: String,
    pub span: Option<SourceSpan>,
}

impl JsonParseIssue {
    fn new(message: impl Into<String>, span: Option<SourceSpan>) -> Self {
        Self {
            message: message.into(),
            span,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BodyFormat {
    Json,
    Yaml,
}

/// Returns true when the first non-whitespace token is whole-word `json`, `json-beta`, `yaml`, or `yaml-beta`.
pub fn is_json_or_yaml_header(text: &str) -> bool {
    match_header(text.trim_start()).is_some()
}

fn match_header(trimmed: &str) -> Option<(BodyFormat, usize)> {
    for (kw, fmt) in [
        ("json-beta", BodyFormat::Json),
        ("yaml-beta", BodyFormat::Yaml),
        ("json", BodyFormat::Json),
        ("yaml", BodyFormat::Yaml),
    ] {
        if let Some(rest) = trimmed.strip_prefix(kw) {
            let next_ok = rest
                .chars()
                .next()
                .is_none_or(|ch| !ch.is_ascii_alphanumeric() && ch != '_' && ch != '-');
            if next_ok {
                return Some((fmt, kw.len()));
            }
        }
    }
    None
}

/// Returns the byte offset in `text` (after optional frontmatter) where the raw JSON/YAML body begins.
/// Used by preprocessing so `%%{...}%%` directives inside JSON/YAML bodies are never stripped.
pub fn json_preamble_end_byte(text: &str) -> usize {
    let mut offset = 0usize;
    let mut saw_header = false;
    let mut in_acc_descr_block = false;
    for raw_line in text.split_inclusive('\n') {
        let line_len = raw_line.len();
        let line = raw_line.trim_end_matches(['\r', '\n']);
        let trimmed = line.trim();
        if in_acc_descr_block {
            offset += line_len;
            if trimmed == "}" || trimmed.ends_with('}') {
                in_acc_descr_block = false;
            }
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with("%%") {
            offset += line_len;
            continue;
        }
        if !saw_header {
            if let Some((_, kw_len)) = match_header(trimmed) {
                saw_header = true;
                let after_kw = trimmed[kw_len..].trim_start();
                if !after_kw.is_empty() && !after_kw.starts_with("%%") {
                    let lead = line.len() - line.trim_start().len();
                    let body_in_trimmed = trimmed.len() - after_kw.len();
                    return offset + lead + body_in_trimmed;
                }
                offset += line_len;
                continue;
            }
            return offset;
        }
        if is_acc_descr_block_start(trimmed) {
            offset += line_len;
            if !trimmed.ends_with('}') {
                in_acc_descr_block = true;
            }
            continue;
        }
        if is_preamble_statement(trimmed) {
            offset += line_len;
            continue;
        }
        return offset;
    }
    text.len()
}

fn is_acc_descr_block_start(trimmed: &str) -> bool {
    if let Some(rest) = trimmed.strip_prefix("accDescr") {
        let rest = rest.trim_start();
        return rest.starts_with('{');
    }
    false
}

fn is_preamble_statement(trimmed: &str) -> bool {
    if trimmed.starts_with("accTitle:") || trimmed.starts_with("accDescr:") {
        return true;
    }
    for kw in ["direction", "classDef", "class", "style"] {
        if let Some(rest) = trimmed.strip_prefix(kw)
            && rest
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_whitespace())
        {
            return true;
        }
    }
    if let Some((path, rest)) = trimmed.split_once("@{") {
        let path = path.trim();
        if !path.is_empty()
            && !path.starts_with(['{', '[', '"', '\'', '-'])
            && !path.contains(':')
            && rest.contains('}')
        {
            return true;
        }
    }
    false
}

/// Parses a `json`, `json-beta`, `yaml`, or `yaml-beta` diagram whose frontmatter has been
/// removed while keeping `%%` comments and HTML entities intact inside the body.
pub fn parse_json_diagram_controlled(
    source: &str,
    options: JsonParseOptions,
    control: &OperationControl,
) -> OperationControlResult<Result<JsonDiagramModel, JsonParseIssue>> {
    control.checkpoint()?;
    let mut budget = YamlInlineBudget::for_source_len(source.len(), options.reject_yaml_anchors);

    let mut model = JsonDiagramModel::default();
    let mut format: Option<BodyFormat> = None;
    let mut offset = 0usize;
    let mut body_start = source.len();
    let mut in_acc_descr_block = false;
    let mut acc_descr_lines: Vec<String> = Vec::new();
    let mut acc_descr_start = 0usize;

    for raw_line in source.split_inclusive('\n') {
        control.checkpoint()?;
        let line_len = raw_line.len();
        let line = raw_line.trim_end_matches(['\r', '\n']);
        let trimmed = line.trim();

        if in_acc_descr_block {
            if let Some(before_close) = trimmed.strip_suffix('}') {
                let before_close = before_close.trim();
                if !before_close.is_empty() {
                    acc_descr_lines.push(before_close.to_owned());
                }
                model.acc_descr = Some(acc_descr_lines.join("\n"));
                acc_descr_lines.clear();
                in_acc_descr_block = false;
            } else {
                acc_descr_lines.push(line.trim().to_owned());
            }
            offset += line_len;
            continue;
        }

        if trimmed.is_empty() || trimmed.starts_with("%%") {
            offset += line_len;
            continue;
        }

        if format.is_none() {
            if let Some((fmt, kw_len)) = match_header(trimmed) {
                format = Some(fmt);
                let after_kw = trimmed[kw_len..].trim_start();
                if !after_kw.is_empty() && !after_kw.starts_with("%%") {
                    let lead = line.len() - line.trim_start().len();
                    let body_in_trimmed = trimmed.len() - after_kw.len();
                    body_start = offset + lead + body_in_trimmed;
                    break;
                }
                offset += line_len;
                continue;
            }
            return Ok(Err(JsonParseIssue::new(
                "expected json, json-beta, yaml, or yaml-beta header",
                Some(SourceSpan::new(offset, offset + line_len)),
            )));
        }

        if is_acc_descr_block_start(trimmed) {
            acc_descr_start = offset;
            let after_brace = trimmed.split_once('{').map_or("", |(_, r)| r).trim();
            if let Some(inside) = after_brace.strip_suffix('}') {
                model.acc_descr = Some(inside.trim().to_owned());
            } else {
                in_acc_descr_block = true;
                if !after_brace.is_empty() {
                    acc_descr_lines.push(after_brace.to_owned());
                }
            }
            offset += line_len;
            continue;
        }

        if is_preamble_statement(trimmed) {
            if let Err(issue) =
                parse_statement_controlled(trimmed, offset, &mut model, &mut budget, control)?
            {
                return Ok(Err(issue));
            }
            offset += line_len;
            continue;
        }

        body_start = offset;
        break;
    }

    if in_acc_descr_block {
        return Ok(Err(JsonParseIssue::new(
            "unterminated accDescr { ... } block",
            Some(SourceSpan::new(acc_descr_start, source.len())),
        )));
    }

    let Some(format) = format else {
        return Ok(Err(JsonParseIssue::new(
            "missing json or yaml diagram header",
            None,
        )));
    };

    let body = &source[body_start..];
    if body.trim().is_empty() {
        return Ok(Ok(model));
    }

    let root = match format {
        BodyFormat::Json => {
            match parse_json_body_controlled(body, body_start, &mut budget, control)? {
                Ok(val) => Some(val),
                Err(issue) => return Ok(Err(issue)),
            }
        }
        BodyFormat::Yaml => {
            match parse_yaml_tree_controlled(body, MAX_DIAGRAM_NESTING_DEPTH, &mut budget, control)?
            {
                Ok(node) => node.map(yaml_node_to_json_value),
                Err(message) => {
                    return Ok(Err(JsonParseIssue::new(
                        format!("yaml: {message}"),
                        Some(SourceSpan::new(body_start, source.len())),
                    )));
                }
            }
        }
    };
    model.root = root;
    Ok(Ok(model))
}

fn parse_statement_controlled(
    trimmed: &str,
    offset: usize,
    model: &mut JsonDiagramModel,
    budget: &mut YamlInlineBudget,
    control: &OperationControl,
) -> OperationControlResult<Result<(), JsonParseIssue>> {
    let span = Some(SourceSpan::new(offset, offset + trimmed.len()));
    if let Some(rest) = trimmed.strip_prefix("accTitle:") {
        model.acc_title = Some(rest.trim().to_owned());
        return Ok(Ok(()));
    }
    if let Some(rest) = trimmed.strip_prefix("accDescr:") {
        model.acc_descr = Some(rest.trim().to_owned());
        return Ok(Ok(()));
    }
    if let Some(rest) = trimmed.strip_prefix("direction") {
        let dir = rest.trim();
        match dir {
            "LR" | "RL" | "TB" | "TD" | "BT" => {
                model.direction = dir.to_owned();
                return Ok(Ok(()));
            }
            _ => {
                return Ok(Err(JsonParseIssue::new(
                    format!("invalid direction `{dir}`; expected LR, RL, TB, TD, or BT"),
                    span,
                )));
            }
        }
    }
    if let Some(rest) = trimmed.strip_prefix("classDef") {
        let rest = rest.trim();
        let Some((name, styles_raw)) = split_first_ws(rest) else {
            return Ok(Err(JsonParseIssue::new(
                "classDef requires a class name and style declarations",
                span,
            )));
        };
        let styles = split_styles(styles_raw);
        if let Some(existing) = model.class_defs.iter_mut().find(|d| d.name == name) {
            existing.styles.extend(styles);
        } else {
            model.class_defs.push(JsonClassDef {
                name: name.to_owned(),
                styles,
            });
        }
        return Ok(Ok(()));
    }
    if let Some(rest) = trimmed.strip_prefix("class") {
        let rest = rest.trim();
        let Some((paths_raw, classes_raw)) = split_first_ws(rest) else {
            return Ok(Err(JsonParseIssue::new(
                "class statement requires a path and class name",
                span,
            )));
        };
        let classes: Vec<String> = classes_raw
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        for path in paths_raw
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let entry = styled_entry_mut(model, normalize_path(path));
            for cls in &classes {
                if !entry.classes.contains(cls) {
                    entry.classes.push(cls.clone());
                }
            }
        }
        return Ok(Ok(()));
    }
    if let Some(rest) = trimmed.strip_prefix("style") {
        let rest = rest.trim();
        let Some((path, styles_raw)) = split_first_ws(rest) else {
            return Ok(Err(JsonParseIssue::new(
                "style statement requires a path and style declarations",
                span,
            )));
        };
        let entry = styled_entry_mut(model, normalize_path(path));
        entry.styles.extend(split_styles(styles_raw));
        return Ok(Ok(()));
    }
    if let Some((path, rest)) = trimmed.split_once("@{") {
        let Some(inside) = rest.trim_end().strip_suffix('}') else {
            return Ok(Err(JsonParseIssue::new(
                "unterminated @{ ... } annotation",
                span,
            )));
        };
        let parsed =
            parse_mermaid_inline_yaml_with_budget_controlled(inside, None, None, budget, control)?;
        let value = match parsed {
            Ok(val) => val,
            Err(err) => {
                return Ok(Err(JsonParseIssue::new(
                    format!("invalid annotation metadata: {err}"),
                    span,
                )));
            }
        };
        let target = normalize_path(path.trim()).to_owned();
        if let Some(view) = value.get("view").and_then(serde_json::Value::as_str) {
            match view {
                "collapsed" => {
                    model.expanded.retain(|p| p != &target);
                    if !model.folded.contains(&target) {
                        model.folded.push(target);
                    }
                }
                "expanded" => {
                    model.folded.retain(|p| p != &target);
                    if !model.expanded.contains(&target) {
                        model.expanded.push(target);
                    }
                }
                other => {
                    return Ok(Err(JsonParseIssue::new(
                        format!("unknown view `{other}`; expected collapsed or expanded"),
                        span,
                    )));
                }
            }
        }
        return Ok(Ok(()));
    }
    Ok(Err(JsonParseIssue::new("unexpected statement", span)))
}

fn split_first_ws(text: &str) -> Option<(&str, &str)> {
    let idx = text.find(|ch: char| ch.is_ascii_whitespace())?;
    let head = &text[..idx];
    let tail = text[idx..].trim_start();
    if head.is_empty() || tail.is_empty() {
        None
    } else {
        Some((head, tail))
    }
}

fn split_styles(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn normalize_path(path: &str) -> &str {
    path.strip_prefix("$.").unwrap_or(path)
}

fn styled_entry_mut<'a>(model: &'a mut JsonDiagramModel, ast: &str) -> &'a mut JsonStyled {
    if let Some(pos) = model.styled.iter().position(|s| s.ast == ast) {
        return &mut model.styled[pos];
    }
    model.styled.push(JsonStyled {
        ast: ast.to_owned(),
        classes: Vec::new(),
        styles: Vec::new(),
    });
    model.styled.last_mut().expect("just pushed")
}

fn yaml_node_to_json_value(root: YamlTreeNode) -> JsonValue {
    enum Frame {
        Obj {
            iter: std::vec::IntoIter<(String, YamlTreeNode)>,
            cur_key: String,
            out: Vec<JsonMember>,
        },
        Arr {
            iter: std::vec::IntoIter<YamlTreeNode>,
            out: Vec<JsonValue>,
        },
    }
    let mut stack: Vec<Frame> = Vec::new();
    let mut current = root;
    loop {
        let mut produced = match current {
            YamlTreeNode::Null => JsonValue::Null,
            YamlTreeNode::Bool(value) => JsonValue::Bool { value },
            YamlTreeNode::Number(text) => JsonValue::Number { text },
            YamlTreeNode::String { value, multiline } => JsonValue::String { value, multiline },
            YamlTreeNode::Object(entries) => {
                let mut iter = entries.into_iter();
                if let Some((key, val)) = iter.next() {
                    stack.push(Frame::Obj {
                        iter,
                        cur_key: key,
                        out: Vec::new(),
                    });
                    current = val;
                    continue;
                }
                JsonValue::Object {
                    members: Vec::new(),
                }
            }
            YamlTreeNode::Array(items) => {
                let mut iter = items.into_iter();
                if let Some(val) = iter.next() {
                    stack.push(Frame::Arr {
                        iter,
                        out: Vec::new(),
                    });
                    current = val;
                    continue;
                }
                JsonValue::Array { items: Vec::new() }
            }
        };
        loop {
            match stack.last_mut() {
                None => return produced,
                Some(Frame::Obj { iter, cur_key, out }) => {
                    let key = std::mem::take(cur_key);
                    out.push(JsonMember {
                        key,
                        value: produced,
                    });
                    if let Some((next_key, next_val)) = iter.next() {
                        *cur_key = next_key;
                        current = next_val;
                        break;
                    }
                    produced = match stack.pop() {
                        Some(Frame::Obj { out, .. }) => JsonValue::Object { members: out },
                        _ => unreachable!(),
                    };
                }
                Some(Frame::Arr { iter, out }) => {
                    out.push(produced);
                    if let Some(next_val) = iter.next() {
                        current = next_val;
                        break;
                    }
                    produced = match stack.pop() {
                        Some(Frame::Arr { out, .. }) => JsonValue::Array { items: out },
                        _ => unreachable!(),
                    };
                }
            }
        }
    }
}

fn parse_json_body_controlled(
    body: &str,
    base_offset: usize,
    budget: &mut YamlInlineBudget,
    control: &OperationControl,
) -> OperationControlResult<Result<JsonValue, JsonParseIssue>> {
    let bytes = body.as_bytes();
    let mut pos = 0usize;
    let err_at = |at: usize, msg: &str| {
        JsonParseIssue::new(
            format!("json: {msg}"),
            Some(SourceSpan::new(base_offset + at, base_offset + at + 1)),
        )
    };
    let charge =
        |budget: &mut YamlInlineBudget, n: usize, at: usize| -> Result<(), JsonParseIssue> {
            if budget.remaining_bytes < n {
                budget.remaining_bytes = 0;
                return Err(err_at(at, "JSON materialization budget exceeded"));
            }
            budget.remaining_bytes -= n;
            Ok(())
        };
    let skip_ws = |pos: &mut usize| {
        while let Some(&b) = bytes.get(*pos) {
            if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
                *pos += 1;
            } else {
                break;
            }
        }
    };

    enum Frame {
        Object {
            members: Vec<JsonMember>,
            pending_key: String,
        },
        Array(Vec<JsonValue>),
    }

    let mut stack: Vec<Frame> = Vec::new();
    let mut steps = 0usize;

    loop {
        if steps.is_multiple_of(64) {
            control.checkpoint()?;
        }
        steps += 1;
        skip_ws(&mut pos);
        let start = pos;
        let Some(&b) = bytes.get(pos) else {
            return Ok(Err(err_at(pos, "unexpected end of JSON input")));
        };
        let mut value = match b {
            b'{' => {
                if stack.len() >= MAX_DIAGRAM_NESTING_DEPTH {
                    return Ok(Err(err_at(
                        start,
                        "JSON nesting depth exceeds maximum allowed",
                    )));
                }
                if let Err(e) = charge(budget, 48, start) {
                    return Ok(Err(e));
                }
                pos += 1;
                skip_ws(&mut pos);
                if bytes.get(pos) == Some(&b'}') {
                    pos += 1;
                    JsonValue::Object {
                        members: Vec::new(),
                    }
                } else {
                    let key = match parse_json_string(body, &mut pos) {
                        Ok(k) => k,
                        Err((at, msg)) => return Ok(Err(err_at(at, msg))),
                    };
                    if let Err(e) = charge(budget, key.len() + 24, start) {
                        return Ok(Err(e));
                    }
                    skip_ws(&mut pos);
                    if bytes.get(pos) != Some(&b':') {
                        return Ok(Err(err_at(pos, "expected ':' after object key")));
                    }
                    pos += 1;
                    stack.push(Frame::Object {
                        members: Vec::new(),
                        pending_key: key,
                    });
                    continue;
                }
            }
            b'[' => {
                if stack.len() >= MAX_DIAGRAM_NESTING_DEPTH {
                    return Ok(Err(err_at(
                        start,
                        "JSON nesting depth exceeds maximum allowed",
                    )));
                }
                if let Err(e) = charge(budget, 48, start) {
                    return Ok(Err(e));
                }
                pos += 1;
                skip_ws(&mut pos);
                if bytes.get(pos) == Some(&b']') {
                    pos += 1;
                    JsonValue::Array { items: Vec::new() }
                } else {
                    stack.push(Frame::Array(Vec::new()));
                    continue;
                }
            }
            b'"' => {
                let s = match parse_json_string(body, &mut pos) {
                    Ok(s) => s,
                    Err((at, msg)) => return Ok(Err(err_at(at, msg))),
                };
                if let Err(e) = charge(budget, s.len() + 24, start) {
                    return Ok(Err(e));
                }
                JsonValue::String {
                    value: s,
                    multiline: false,
                }
            }
            b't' => {
                if bytes.get(pos..pos + 4) == Some(b"true") {
                    pos += 4;
                    if let Err(e) = charge(budget, 16, start) {
                        return Ok(Err(e));
                    }
                    JsonValue::Bool { value: true }
                } else {
                    return Ok(Err(err_at(start, "invalid literal; expected 'true'")));
                }
            }
            b'f' => {
                if bytes.get(pos..pos + 5) == Some(b"false") {
                    pos += 5;
                    if let Err(e) = charge(budget, 16, start) {
                        return Ok(Err(e));
                    }
                    JsonValue::Bool { value: false }
                } else {
                    return Ok(Err(err_at(start, "invalid literal; expected 'false'")));
                }
            }
            b'n' => {
                if bytes.get(pos..pos + 4) == Some(b"null") {
                    pos += 4;
                    if let Err(e) = charge(budget, 16, start) {
                        return Ok(Err(e));
                    }
                    JsonValue::Null
                } else {
                    return Ok(Err(err_at(start, "invalid literal; expected 'null'")));
                }
            }
            b'-' | b'0'..=b'9' => {
                let text = match parse_json_number(body, &mut pos) {
                    Ok(t) => t,
                    Err((at, msg)) => return Ok(Err(err_at(at, msg))),
                };
                if let Err(e) = charge(budget, text.len() + 24, start) {
                    return Ok(Err(e));
                }
                JsonValue::Number { text }
            }
            _ => return Ok(Err(err_at(start, "unexpected character in JSON value"))),
        };

        loop {
            if steps.is_multiple_of(64) {
                control.checkpoint()?;
            }
            steps += 1;
            match stack.last_mut() {
                None => {
                    skip_ws(&mut pos);
                    if pos != bytes.len() {
                        return Ok(Err(err_at(
                            pos,
                            "unexpected trailing content after JSON value",
                        )));
                    }
                    return Ok(Ok(value));
                }
                Some(Frame::Object {
                    members,
                    pending_key,
                }) => {
                    let key = std::mem::take(pending_key);
                    members.push(JsonMember { key, value });
                    skip_ws(&mut pos);
                    match bytes.get(pos) {
                        Some(&b',') => {
                            pos += 1;
                            skip_ws(&mut pos);
                            let next_key = match parse_json_string(body, &mut pos) {
                                Ok(k) => k,
                                Err((at, msg)) => return Ok(Err(err_at(at, msg))),
                            };
                            if let Err(e) = charge(budget, next_key.len() + 24, pos) {
                                return Ok(Err(e));
                            }
                            skip_ws(&mut pos);
                            if bytes.get(pos) != Some(&b':') {
                                return Ok(Err(err_at(pos, "expected ':' after object key")));
                            }
                            pos += 1;
                            *pending_key = next_key;
                            break;
                        }
                        Some(&b'}') => {
                            pos += 1;
                            value = match stack.pop() {
                                Some(Frame::Object { members, .. }) => {
                                    JsonValue::Object { members }
                                }
                                _ => unreachable!(),
                            };
                        }
                        _ => return Ok(Err(err_at(pos, "expected ',' or '}' in JSON object"))),
                    }
                }
                Some(Frame::Array(items)) => {
                    items.push(value);
                    skip_ws(&mut pos);
                    match bytes.get(pos) {
                        Some(&b',') => {
                            pos += 1;
                            break;
                        }
                        Some(&b']') => {
                            pos += 1;
                            value = match stack.pop() {
                                Some(Frame::Array(items)) => JsonValue::Array { items },
                                _ => unreachable!(),
                            };
                        }
                        _ => return Ok(Err(err_at(pos, "expected ',' or ']' in JSON array"))),
                    }
                }
            }
        }
    }
}

fn parse_json_string(body: &str, pos: &mut usize) -> Result<String, (usize, &'static str)> {
    let bytes = body.as_bytes();
    if bytes.get(*pos) != Some(&b'"') {
        return Err((*pos, "expected '\"' to start JSON string"));
    }
    *pos += 1;
    let mut out = String::new();
    let mut chunk_start = *pos;
    while *pos < bytes.len() {
        let b = bytes[*pos];
        if b == b'"' {
            out.push_str(&body[chunk_start..*pos]);
            *pos += 1;
            return Ok(out);
        }
        if b == b'\\' {
            out.push_str(&body[chunk_start..*pos]);
            *pos += 1;
            let Some(&esc) = bytes.get(*pos) else {
                return Err((*pos, "unterminated escape in JSON string"));
            };
            *pos += 1;
            match esc {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'b' => out.push('\u{0008}'),
                b'f' => out.push('\u{000C}'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'u' => {
                    let code = parse_hex4(body, pos)?;
                    let ch = if (0xD800..=0xDBFF).contains(&code) {
                        if bytes.get(*pos..*pos + 2) != Some(b"\\u") {
                            return Err((*pos, "unpaired high surrogate in JSON string"));
                        }
                        *pos += 2;
                        let low = parse_hex4(body, pos)?;
                        if !(0xDC00..=0xDFFF).contains(&low) {
                            return Err((*pos, "invalid low surrogate in JSON string"));
                        }
                        let combined =
                            0x10000 + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                        char::from_u32(combined).ok_or((*pos, "invalid unicode scalar"))?
                    } else if (0xDC00..=0xDFFF).contains(&code) {
                        return Err((*pos, "unpaired low surrogate in JSON string"));
                    } else {
                        char::from_u32(code as u32).ok_or((*pos, "invalid unicode scalar"))?
                    };
                    out.push(ch);
                }
                _ => return Err((*pos - 1, "invalid escape sequence in JSON string")),
            }
            chunk_start = *pos;
            continue;
        }
        if b < 0x20 {
            return Err((*pos, "unescaped control character in JSON string"));
        }
        *pos += 1;
    }
    Err((*pos, "unterminated JSON string"))
}

fn parse_hex4(body: &str, pos: &mut usize) -> Result<u16, (usize, &'static str)> {
    let slice = body
        .get(*pos..*pos + 4)
        .ok_or((*pos, "incomplete \\uXXXX escape"))?;
    let val = u16::from_str_radix(slice, 16).map_err(|_| (*pos, "invalid hex in \\uXXXX"))?;
    *pos += 4;
    Ok(val)
}

fn parse_json_number(body: &str, pos: &mut usize) -> Result<String, (usize, &'static str)> {
    let bytes = body.as_bytes();
    let start = *pos;
    if bytes.get(*pos) == Some(&b'-') {
        *pos += 1;
    }
    match bytes.get(*pos) {
        Some(&b'0') => {
            *pos += 1;
        }
        Some(b'1'..=b'9') => {
            *pos += 1;
            while bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
                *pos += 1;
            }
        }
        _ => return Err((*pos, "invalid JSON number")),
    }
    if bytes.get(*pos) == Some(&b'.') {
        *pos += 1;
        if !bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            return Err((*pos, "expected digit after decimal point"));
        }
        while bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            *pos += 1;
        }
    }
    if matches!(bytes.get(*pos), Some(b'e' | b'E')) {
        *pos += 1;
        if matches!(bytes.get(*pos), Some(b'+' | b'-')) {
            *pos += 1;
        }
        if !bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            return Err((*pos, "expected digit in exponent"));
        }
        while bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            *pos += 1;
        }
    }
    Ok(body[start..*pos].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_exact_numbers_repeated_keys_and_percent_in_json() {
        let src = "json\ndirection TB\nclassDef hot fill:#fff5ad\nclass address hot\nstyle address stroke:#ca8a04\n{\"a\": 1.0, \"a\": 1e3, \"address\": {\"city\": \"A %% B\"}}";
        let model = parse_json_diagram_controlled(
            src,
            JsonParseOptions::default(),
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(model.direction, "TB");
        assert_eq!(model.class_defs.len(), 1);
        assert_eq!(model.styled.len(), 1);
        assert_eq!(model.styled[0].ast, "address");
        assert_eq!(model.styled[0].classes, vec!["hot"]);
        assert_eq!(model.styled[0].styles, vec!["stroke:#ca8a04"]);
        let Some(JsonValue::Object { members }) = &model.root else {
            panic!("expected object root");
        };
        assert_eq!(members.len(), 3);
        assert_eq!(members[0].value, JsonValue::Number { text: "1.0".into() });
        assert_eq!(members[1].value, JsonValue::Number { text: "1e3".into() });
        let JsonValue::Object { members: addr } = &members[2].value else {
            panic!("expected address object");
        };
        assert_eq!(
            addr[0].value,
            JsonValue::String {
                value: "A %% B".into(),
                multiline: false,
            }
        );
    }

    #[test]
    fn preserves_yaml_literal_percent_and_rejects_anchors_and_multidoc() {
        let src = "yaml\nmessage: |\n  first\n  %% literal\n  last\nok: true\n";
        let model = parse_json_diagram_controlled(
            src,
            JsonParseOptions::default(),
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap();
        let Some(JsonValue::Object { members }) = &model.root else {
            panic!("expected yaml mapping");
        };
        assert_eq!(members[0].key, "message");
        assert_eq!(
            members[0].value,
            JsonValue::String {
                value: "first\n%% literal\nlast\n".into(),
                multiline: true,
            }
        );

        let anchor = "yaml\na: &x [1, 2]\nb: *x\n";
        assert!(
            parse_json_diagram_controlled(
                anchor,
                JsonParseOptions {
                    reject_yaml_anchors: true
                },
                &OperationControl::new()
            )
            .unwrap()
            .is_err()
        );

        let multi = "yaml\n---\na: 1\n---\nb: 2\n";
        assert!(
            parse_json_diagram_controlled(
                multi,
                JsonParseOptions::default(),
                &OperationControl::new()
            )
            .unwrap()
            .is_err()
        );
    }

    #[test]
    fn fold_view_last_wins_and_yaml_style_key_not_consumed_as_statement() {
        let src = "yaml\nfoo@{ view: collapsed }\nfoo@{ view: expanded }\nbar@{ view: collapsed }\nstyle: bold\n";
        let model = parse_json_diagram_controlled(
            src,
            JsonParseOptions::default(),
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(model.expanded, vec!["foo"]);
        assert_eq!(model.folded, vec!["bar"]);
        let Some(JsonValue::Object { members }) = &model.root else {
            panic!("expected object");
        };
        assert_eq!(members[0].key, "style");
    }
}
