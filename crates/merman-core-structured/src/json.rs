//! Raw-body preamble splitter and bounded parser for `json`, `json-beta`, `yaml`, and `yaml-beta`.

use merman_core_preprocess::yaml::{
    YAML_PARSER_MAX_INPUT_BYTES, YamlInlineBudget, YamlTreeNode,
    parse_mermaid_inline_yaml_with_budget_controlled, parse_yaml_tree_controlled,
};
use merman_model::families::json::{
    JsonClassDef, JsonDiagramModel, JsonMember, JsonStyled, JsonValue,
};
use merman_model::{
    MAX_DIAGRAM_NESTING_DEPTH, OperationControl, OperationControlResult, SourceSpan,
};
use std::collections::{HashMap, HashSet};

const MAX_PREAMBLE_CLASS_EDGES: usize = 16_384;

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

/// Returns the byte offset in `text` (after optional frontmatter) where the raw JSON/YAML body begins,
/// observing cooperative cancellation checkpoints.
pub fn json_preamble_end_byte_controlled(
    text: &str,
    control: &OperationControl,
) -> OperationControlResult<usize> {
    control.checkpoint()?;
    let mut offset = 0usize;
    let mut saw_header = false;
    let mut in_acc_descr_block = false;
    let mut in_directive = false;
    for (line_no, raw_line) in text.split_inclusive('\n').enumerate() {
        if line_no.is_multiple_of(64) {
            control.checkpoint()?;
        }
        let line_len = raw_line.len();
        let line = raw_line.trim_end_matches(['\r', '\n']);
        let trimmed = line.trim();
        if in_directive {
            offset += line_len;
            if trimmed.contains("}%%") {
                in_directive = false;
            }
            continue;
        }
        if in_acc_descr_block {
            offset += line_len;
            if line.contains('}') {
                in_acc_descr_block = false;
            }
            continue;
        }
        if trimmed.is_empty() {
            offset += line_len;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("%%{") {
            offset += line_len;
            if !rest.contains("}%%") {
                in_directive = true;
            }
            continue;
        }
        if trimmed.starts_with("%%") {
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
                    return Ok(offset + lead + body_in_trimmed);
                }
                offset += line_len;
                continue;
            }
            return Ok(offset);
        }
        if is_acc_descr_block_start(trimmed) {
            offset += line_len;
            if let Some((_, after_brace)) = trimmed.split_once('{')
                && !after_brace.contains('}')
            {
                in_acc_descr_block = true;
            }
            continue;
        }
        if is_preamble_statement(trimmed) {
            offset += line_len;
            continue;
        }
        return Ok(offset);
    }
    Ok(text.len())
}

/// Returns the byte offset in `text` (after optional frontmatter) where the raw JSON/YAML body begins.
/// Used by preprocessing so `%%{...}%%` directives inside JSON/YAML bodies are never stripped.
pub fn json_preamble_end_byte(text: &str) -> usize {
    let control = OperationControl::new();
    json_preamble_end_byte_controlled(text, &control)
        .expect("a private scan control cannot be cancelled")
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
            && !rest.trim_start().starts_with(':')
        {
            return true;
        }
    }
    if let Some((path, rest)) = trimmed.split_once("@{") {
        let path = path.trim();
        let rest = rest.trim_end();
        if !path.is_empty()
            && !path.starts_with(['{', '[', '"', '\'', '-'])
            && !path.contains(':')
            && rest.ends_with('}')
        {
            return true;
        }
    }
    false
}

#[derive(Default)]
struct PreambleIndex {
    class_def_pos: HashMap<String, usize>,
    styled_pos: HashMap<String, usize>,
    styled_classes: Vec<HashSet<String>>,
    folded_set: HashSet<String>,
    expanded_set: HashSet<String>,
    class_edges: usize,
}

fn charge_budget(
    budget: &mut YamlInlineBudget,
    bytes: usize,
    span: Option<SourceSpan>,
    msg: &str,
) -> Result<(), JsonParseIssue> {
    if budget.remaining_bytes < bytes {
        budget.remaining_bytes = 0;
        return Err(JsonParseIssue::new(msg, span));
    }
    budget.remaining_bytes -= bytes;
    Ok(())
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
    let mut index = PreambleIndex::default();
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
            if let Some((before_close, _)) = line.split_once('}') {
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
            let after_brace = trimmed.split_once('{').map_or("", |(_, r)| r);
            if let Some((inside, _)) = after_brace.split_once('}') {
                model.acc_descr = Some(inside.trim().to_owned());
            } else {
                in_acc_descr_block = true;
                let after_brace = after_brace.trim();
                if !after_brace.is_empty() {
                    acc_descr_lines.push(after_brace.to_owned());
                }
            }
            offset += line_len;
            continue;
        }

        if is_preamble_statement(trimmed) {
            if let Err(issue) = parse_statement_controlled(
                trimmed,
                offset,
                &mut model,
                &mut index,
                &mut budget,
                control,
            )? {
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
    model.folded = index.folded_set.into_iter().collect();
    model.folded.sort();
    model.expanded = index.expanded_set.into_iter().collect();
    model.expanded.sort();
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
                Ok(node) => match node {
                    Some(node) => Some(yaml_node_to_json_value_controlled(node, control)?),
                    None => None,
                },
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
    index: &mut PreambleIndex,
    budget: &mut YamlInlineBudget,
    control: &OperationControl,
) -> OperationControlResult<Result<(), JsonParseIssue>> {
    control.checkpoint()?;
    let span = Some(SourceSpan::new(offset, offset + trimmed.len()));
    if let Err(e) = charge_budget(
        budget,
        trimmed.len().saturating_add(32),
        span,
        "preamble statement budget exceeded",
    ) {
        return Ok(Err(e));
    }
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
        if let Some(&pos) = index.class_def_pos.get(name) {
            model.class_defs[pos].styles.extend(styles);
        } else {
            let pos = model.class_defs.len();
            index.class_def_pos.insert(name.to_owned(), pos);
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
        let classes: Vec<&str> = classes_raw
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        let mut iter_count = 0usize;
        for path in paths_raw
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let ast = normalize_path(path);
            let pos = styled_entry_index(model, index, ast);
            for &cls in &classes {
                if iter_count.is_multiple_of(64) {
                    control.checkpoint()?;
                }
                iter_count += 1;
                if index.class_edges >= MAX_PREAMBLE_CLASS_EDGES {
                    return Ok(Err(JsonParseIssue::new(
                        "class statement exceeds maximum path-to-class assignments",
                        span,
                    )));
                }
                if index.styled_classes[pos].insert(cls.to_owned()) {
                    index.class_edges += 1;
                    if let Err(e) = charge_budget(
                        budget,
                        cls.len().saturating_add(32),
                        span,
                        "class statement budget exceeded",
                    ) {
                        return Ok(Err(e));
                    }
                    model.styled[pos].classes.push(cls.to_owned());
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
        let pos = styled_entry_index(model, index, normalize_path(path));
        model.styled[pos].styles.extend(split_styles(styles_raw));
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
                    index.expanded_set.remove(&target);
                    index.folded_set.insert(target);
                }
                "expanded" => {
                    index.folded_set.remove(&target);
                    index.expanded_set.insert(target);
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
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut paren_depth = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (idx, ch) in raw.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && quote.is_some() {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            ',' if paren_depth == 0 => {
                let part = raw[start..idx].trim();
                if !part.is_empty() {
                    out.push(part.to_owned());
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = raw[start..].trim();
    if !tail.is_empty() {
        out.push(tail.to_owned());
    }
    out
}

fn normalize_path(path: &str) -> &str {
    path.strip_prefix("$.").unwrap_or(path)
}

fn styled_entry_index(model: &mut JsonDiagramModel, index: &mut PreambleIndex, ast: &str) -> usize {
    if let Some(&pos) = index.styled_pos.get(ast) {
        return pos;
    }
    let pos = model.styled.len();
    index.styled_pos.insert(ast.to_owned(), pos);
    index.styled_classes.push(HashSet::new());
    model.styled.push(JsonStyled {
        ast: ast.to_owned(),
        classes: Vec::new(),
        styles: Vec::new(),
    });
    pos
}

fn yaml_node_to_json_value_controlled(
    root: YamlTreeNode,
    control: &OperationControl,
) -> OperationControlResult<JsonValue> {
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
    let mut steps = 0usize;
    loop {
        if steps.is_multiple_of(64) {
            control.checkpoint()?;
        }
        steps += 1;
        let mut produced = match &mut current {
            YamlTreeNode::Null => JsonValue::Null,
            YamlTreeNode::Bool(value) => JsonValue::Bool { value: *value },
            YamlTreeNode::Number(text) => JsonValue::Number {
                text: std::mem::take(text),
            },
            YamlTreeNode::String { value, multiline } => JsonValue::String {
                value: std::mem::take(value),
                multiline: *multiline,
            },
            YamlTreeNode::Object(entries) => {
                let mut iter = std::mem::take(entries).into_iter();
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
                let mut iter = std::mem::take(items).into_iter();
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
                None => return Ok(produced),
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
    control.checkpoint()?;
    if body.len() > YAML_PARSER_MAX_INPUT_BYTES {
        return Ok(Err(JsonParseIssue::new(
            format!("json: input exceeds maximum size of {YAML_PARSER_MAX_INPUT_BYTES} bytes"),
            Some(SourceSpan::new(base_offset, base_offset + body.len())),
        )));
    }
    let bytes = body.as_bytes();
    let mut pos = 0usize;
    let err_at = |at: usize, msg: &str| {
        let clamped_start = at.min(body.len());
        let start = if body.is_char_boundary(clamped_start) {
            clamped_start
        } else {
            body.floor_char_boundary(clamped_start)
        };
        let end = body[start..]
            .chars()
            .next()
            .map_or(start, |ch| start + ch.len_utf8());
        JsonParseIssue::new(
            format!("json: {msg}"),
            Some(SourceSpan::new(base_offset + start, base_offset + end)),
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
    let skip_ws = |pos: &mut usize| -> OperationControlResult<()> {
        let mut scanned = 0usize;
        while let Some(&b) = bytes.get(*pos) {
            if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
                *pos += 1;
                scanned += 1;
                if scanned.is_multiple_of(256) {
                    control.checkpoint()?;
                }
            } else {
                break;
            }
        }
        Ok(())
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
        skip_ws(&mut pos)?;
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
                skip_ws(&mut pos)?;
                if bytes.get(pos) == Some(&b'}') {
                    pos += 1;
                    JsonValue::Object {
                        members: Vec::new(),
                    }
                } else {
                    let key = match parse_json_string(body, &mut pos, budget, control)? {
                        Ok(k) => k,
                        Err((at, msg)) => return Ok(Err(err_at(at, msg))),
                    };
                    if let Err(e) = charge(budget, 56, start) {
                        return Ok(Err(e));
                    }
                    skip_ws(&mut pos)?;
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
                skip_ws(&mut pos)?;
                if bytes.get(pos) == Some(&b']') {
                    pos += 1;
                    JsonValue::Array { items: Vec::new() }
                } else {
                    stack.push(Frame::Array(Vec::new()));
                    continue;
                }
            }
            b'"' => {
                let s = match parse_json_string(body, &mut pos, budget, control)? {
                    Ok(s) => s,
                    Err((at, msg)) => return Ok(Err(err_at(at, msg))),
                };
                if let Err(e) = charge(budget, 32, start) {
                    return Ok(Err(e));
                }
                JsonValue::String {
                    value: s,
                    multiline: false,
                }
            }
            b't' => {
                if pos.checked_add(4).and_then(|e| bytes.get(pos..e)) == Some(b"true") {
                    pos += 4;
                    if let Err(e) = charge(budget, 32, start) {
                        return Ok(Err(e));
                    }
                    JsonValue::Bool { value: true }
                } else {
                    return Ok(Err(err_at(start, "invalid literal; expected 'true'")));
                }
            }
            b'f' => {
                if pos.checked_add(5).and_then(|e| bytes.get(pos..e)) == Some(b"false") {
                    pos += 5;
                    if let Err(e) = charge(budget, 32, start) {
                        return Ok(Err(e));
                    }
                    JsonValue::Bool { value: false }
                } else {
                    return Ok(Err(err_at(start, "invalid literal; expected 'false'")));
                }
            }
            b'n' => {
                if pos.checked_add(4).and_then(|e| bytes.get(pos..e)) == Some(b"null") {
                    pos += 4;
                    if let Err(e) = charge(budget, 32, start) {
                        return Ok(Err(e));
                    }
                    JsonValue::Null
                } else {
                    return Ok(Err(err_at(start, "invalid literal; expected 'null'")));
                }
            }
            b'-' | b'0'..=b'9' => {
                let text = match parse_json_number(body, &mut pos, budget, control)? {
                    Ok(t) => t,
                    Err((at, msg)) => return Ok(Err(err_at(at, msg))),
                };
                if let Err(e) = charge(budget, 32, start) {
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
                    skip_ws(&mut pos)?;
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
                    skip_ws(&mut pos)?;
                    match bytes.get(pos) {
                        Some(&b',') => {
                            pos += 1;
                            skip_ws(&mut pos)?;
                            let next_key = match parse_json_string(body, &mut pos, budget, control)?
                            {
                                Ok(k) => k,
                                Err((at, msg)) => return Ok(Err(err_at(at, msg))),
                            };
                            if let Err(e) = charge(budget, 56, pos) {
                                return Ok(Err(e));
                            }
                            skip_ws(&mut pos)?;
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
                    skip_ws(&mut pos)?;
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

fn charge_raw(
    budget: &mut YamlInlineBudget,
    n: usize,
    at: usize,
) -> Result<(), (usize, &'static str)> {
    if budget.remaining_bytes < n {
        budget.remaining_bytes = 0;
        return Err((at, "JSON materialization budget exceeded"));
    }
    budget.remaining_bytes -= n;
    Ok(())
}

fn parse_json_string(
    body: &str,
    pos: &mut usize,
    budget: &mut YamlInlineBudget,
    control: &OperationControl,
) -> OperationControlResult<Result<String, (usize, &'static str)>> {
    let bytes = body.as_bytes();
    if bytes.get(*pos) != Some(&b'"') {
        return Ok(Err((*pos, "expected '\"' to start JSON string")));
    }
    *pos += 1;
    let mut out = String::new();
    let mut chunk_start = *pos;
    let mut scanned = 0usize;
    while *pos < bytes.len() {
        if scanned.is_multiple_of(256) {
            control.checkpoint()?;
        }
        scanned += 1;
        let b = bytes[*pos];
        if b == b'"' {
            let seg = &body[chunk_start..*pos];
            if let Err(e) = charge_raw(budget, seg.len(), *pos) {
                return Ok(Err(e));
            }
            out.push_str(seg);
            *pos += 1;
            return Ok(Ok(out));
        }
        if b == b'\\' {
            let seg = &body[chunk_start..*pos];
            if let Err(e) = charge_raw(budget, seg.len().saturating_add(4), *pos) {
                return Ok(Err(e));
            }
            out.push_str(seg);
            *pos += 1;
            let Some(&esc) = bytes.get(*pos) else {
                return Ok(Err((*pos, "unterminated escape in JSON string")));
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
                    let code = match parse_hex4(body, pos) {
                        Ok(c) => c,
                        Err(e) => return Ok(Err(e)),
                    };
                    let ch = if (0xD800..=0xDBFF).contains(&code) {
                        if pos.checked_add(2).and_then(|e| bytes.get(*pos..e)) != Some(b"\\u") {
                            return Ok(Err((*pos, "unpaired high surrogate in JSON string")));
                        }
                        *pos += 2;
                        let low = match parse_hex4(body, pos) {
                            Ok(l) => l,
                            Err(e) => return Ok(Err(e)),
                        };
                        if !(0xDC00..=0xDFFF).contains(&low) {
                            return Ok(Err((*pos, "invalid low surrogate in JSON string")));
                        }
                        let combined =
                            0x10000 + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                        match char::from_u32(combined) {
                            Some(ch) => ch,
                            None => return Ok(Err((*pos, "invalid unicode scalar"))),
                        }
                    } else if (0xDC00..=0xDFFF).contains(&code) {
                        return Ok(Err((*pos, "unpaired low surrogate in JSON string")));
                    } else {
                        match char::from_u32(code as u32) {
                            Some(ch) => ch,
                            None => return Ok(Err((*pos, "invalid unicode scalar"))),
                        }
                    };
                    out.push(ch);
                }
                _ => return Ok(Err((*pos - 1, "invalid escape sequence in JSON string"))),
            }
            chunk_start = *pos;
            continue;
        }
        if b < 0x20 {
            return Ok(Err((*pos, "unescaped control character in JSON string")));
        }
        *pos += 1;
    }
    Ok(Err((*pos, "unterminated JSON string")))
}

fn parse_hex4(body: &str, pos: &mut usize) -> Result<u16, (usize, &'static str)> {
    let slice = pos
        .checked_add(4)
        .and_then(|end| body.get(*pos..end))
        .ok_or((*pos, "incomplete \\uXXXX escape"))?;
    let val = u16::from_str_radix(slice, 16).map_err(|_| (*pos, "invalid hex in \\uXXXX"))?;
    *pos += 4;
    Ok(val)
}

fn parse_json_number(
    body: &str,
    pos: &mut usize,
    budget: &mut YamlInlineBudget,
    control: &OperationControl,
) -> OperationControlResult<Result<String, (usize, &'static str)>> {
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
            let mut scanned = 0usize;
            while bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
                *pos += 1;
                scanned += 1;
                if scanned.is_multiple_of(256) {
                    control.checkpoint()?;
                }
            }
        }
        _ => return Ok(Err((*pos, "invalid JSON number"))),
    }
    if bytes.get(*pos) == Some(&b'.') {
        *pos += 1;
        if !bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            return Ok(Err((*pos, "expected digit after decimal point")));
        }
        let mut scanned = 0usize;
        while bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            *pos += 1;
            scanned += 1;
            if scanned.is_multiple_of(256) {
                control.checkpoint()?;
            }
        }
    }
    if matches!(bytes.get(*pos), Some(b'e' | b'E')) {
        *pos += 1;
        if matches!(bytes.get(*pos), Some(b'+' | b'-')) {
            *pos += 1;
        }
        if !bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            return Ok(Err((*pos, "expected digit in exponent")));
        }
        let mut scanned = 0usize;
        while bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            *pos += 1;
            scanned += 1;
            if scanned.is_multiple_of(256) {
                control.checkpoint()?;
            }
        }
    }
    let slice = &body[start..*pos];
    if let Err(e) = charge_raw(budget, slice.len(), start) {
        return Ok(Err(e));
    }
    Ok(Ok(slice.to_owned()))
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
