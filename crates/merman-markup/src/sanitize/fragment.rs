//! HTML5 recovery and target serialization share one flat, non-recursive tree.

use super::{DompurifyEffectiveConfig, SanitizeFailure, SanitizeOutputSink};
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{BufferQueue, TokenSink, TokenSinkResult, Tokenizer};
use html5ever::tree_builder::{
    ElementFlags, NodeOrText, QuirksMode, Tracer, TreeBuilder, TreeSink,
};
use html5ever::{Attribute, LocalName, Namespace, QualName, TokenizerResult, ns};
use merman_model::text::is_xml_1_0_char;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

const NONE: usize = usize::MAX;
pub(super) const CHUNK_BYTES: usize = 256;
const PARSE_WORK_BATCH: usize = 64;
const WORK_BYTES_PER_UNIT: usize = 256;

#[derive(Clone, Debug)]
struct Handle {
    index: usize,
    name: QualName,
    integration: bool,
    attribute_bytes: usize,
}

impl html5ever::tree_builder::ElemName for &Handle {
    fn ns(&self) -> &Namespace {
        &self.name.ns
    }
    fn local_name(&self) -> &LocalName {
        &self.name.local
    }
}

enum Kind {
    Container,
    Element {
        name: QualName,
        attrs: Vec<Attribute>,
    },
    Text(StrTendril),
    Ignored,
}

struct Node {
    kind: Kind,
    parent: usize,
    first: usize,
    last: usize,
    prev: usize,
    next: usize,
    template: usize,
}

impl Node {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            parent: NONE,
            first: NONE,
            last: NONE,
            prev: NONE,
            next: NONE,
            template: NONE,
        }
    }
}

/// Keep caller-specific errors outside the HTML5 parser's concrete types. Admission
/// combines its checkpoint and storage check without changing their order, and output
/// callbacks keep serialization independent of the concrete sink type.
trait ParseCallbacks {
    fn checkpoint(&self) -> Result<(), ()>;
    fn admit(&self, input_bytes: usize, nodes: usize, retained: usize) -> Result<(), ()>;
    fn charge_parse_work(&self, additional: usize) -> Result<(), ()>;
    fn parse_work_limit(&self, input_bytes: usize) -> Option<usize>;
    fn output_buffer(&self, capacity: usize) -> Result<Vec<u8>, ()>;
    fn push_output_chunk(&self, output: &mut Vec<u8>, chunk: &[u8]) -> Result<(), ()>;
    fn record_invalid_utf8_output(&self);
}

/// Moves the original sink error back to the caller without requiring boxing,
/// cloning, or a `'static` error lifetime.
struct ParseAdapter<'a, S: SanitizeOutputSink> {
    sink: &'a S,
    error: RefCell<Option<SanitizeFailure<S::Error>>>,
}

impl<S: SanitizeOutputSink> ParseAdapter<'_, S> {
    fn record<T>(&self, result: Result<T, SanitizeFailure<S::Error>>) -> Result<T, ()> {
        result.map_err(|error| {
            *self.error.borrow_mut() = Some(error);
        })
    }
}

impl<S: SanitizeOutputSink> ParseCallbacks for ParseAdapter<'_, S> {
    fn checkpoint(&self) -> Result<(), ()> {
        self.record(self.sink.checkpoint().map_err(SanitizeFailure::Output))
    }

    fn admit(&self, input_bytes: usize, nodes: usize, retained: usize) -> Result<(), ()> {
        self.record(
            self.sink
                .checkpoint()
                .and_then(|()| self.sink.check_parse_storage(input_bytes, nodes, retained))
                .map_err(SanitizeFailure::Output),
        )
    }

    fn charge_parse_work(&self, additional: usize) -> Result<(), ()> {
        self.record(
            self.sink
                .charge_parse_work(additional)
                .map_err(SanitizeFailure::Output),
        )
    }

    fn parse_work_limit(&self, input_bytes: usize) -> Option<usize> {
        self.sink.parse_work_limit(input_bytes)
    }

    fn output_buffer(&self, capacity: usize) -> Result<Vec<u8>, ()> {
        self.record(
            self.sink
                .output_buffer(capacity)
                .map_err(SanitizeFailure::Output),
        )
    }

    fn push_output_chunk(&self, output: &mut Vec<u8>, chunk: &[u8]) -> Result<(), ()> {
        self.record(
            self.sink
                .push_output_chunk(output, chunk)
                .map_err(SanitizeFailure::Output),
        )
    }

    fn record_invalid_utf8_output(&self) {
        *self.error.borrow_mut() = Some(SanitizeFailure::InvalidUtf8Output);
    }
}

struct State {
    nodes: Vec<Node>,
    retained: usize,
    failed: bool,
    merged_attribute_names: HashMap<usize, HashSet<QualName>>,
    parse_work: usize,
    total_parse_work: usize,
    parse_work_limit: Option<usize>,
}

struct Builder<'a> {
    state: RefCell<State>,
    sink: &'a dyn ParseCallbacks,
    input_bytes: usize,
}

/// Stops forwarding tokens to the HTML5 tree builder after a sink rejects work.
///
/// `TreeSink` cannot return a `Result`, so a failed callback otherwise leaves the
/// tokenizer running through every remaining token in the chunk. This adapter uses
/// html5ever's public `TokenSink` boundary. Resource admission observes token kinds
/// but does not implement HTML parsing, recovery, or scope rules of its own.
struct StoppingTreeBuilder<'a> {
    inner: TreeBuilder<Handle, Builder<'a>>,
    stopped: std::cell::Cell<bool>,
    complete_token: std::cell::Cell<bool>,
}

struct FormattingWork<'a, 'b> {
    builder: &'a Builder<'b>,
    tag: &'a html5ever::tokenizer::Tag,
    attribute_bytes: usize,
}

impl Tracer for FormattingWork<'_, '_> {
    type Handle = Handle;

    fn trace_handle(&self, handle: &Handle) {
        if !self.builder.charge_parse_work(1) {
            return;
        }
        let attrs = {
            let state = self.builder.state.borrow();
            state
                .nodes
                .get(handle.index)
                .and_then(|node| match &node.kind {
                    Kind::Element { name, attrs }
                        if name.ns == ns!(html) && name.local == self.tag.name =>
                    {
                        Some(attrs.len())
                    }
                    _ => None,
                })
        };
        if let Some(attrs) = attrs {
            // equiv_modulo_attr_order clones and sorts both attribute vectors.
            // A squared count bounds that comparison work without duplicating its
            // sorting or the parser's active-formatting state. Live handles can be
            // traced twice (open elements and formatting list), which is conservative.
            let existing = attrs.saturating_add(1);
            let incoming = self.tag.attrs.len().saturating_add(1);
            let comparison_bytes = handle
                .attribute_bytes
                .saturating_add(self.attribute_bytes)
                .div_ceil(WORK_BYTES_PER_UNIT)
                .max(1);
            self.builder.charge_parse_work(
                existing
                    .saturating_mul(existing)
                    .saturating_add(incoming.saturating_mul(incoming))
                    .saturating_mul(comparison_bytes),
            );
        }
    }
}

impl TokenSink for StoppingTreeBuilder<'_> {
    type Handle = Handle;

    fn process_token(
        &self,
        token: html5ever::tokenizer::Token,
        line_number: u64,
    ) -> TokenSinkResult<Self::Handle> {
        if self.stopped.get() || self.inner.sink.failed() {
            self.stopped.set(true);
            return TokenSinkResult::Continue;
        }
        if !matches!(token, html5ever::tokenizer::Token::ParseError(_)) {
            self.complete_token.set(true);
        }
        if let html5ever::tokenizer::Token::TagToken(tag) = &token
            && tag.kind == html5ever::tokenizer::StartTag
            // Pinned html5ever rules.rs: these are the only start tags that call
            // create_formatting_element_for, whose candidate scan has no callbacks.
            && matches!(tag.name.as_ref(), "a" | "b" | "big" | "code" | "em" | "font"
                | "i" | "s" | "small" | "strike" | "strong" | "tt" | "u" | "nobr")
        {
            self.inner.trace_handles(&FormattingWork {
                builder: &self.inner.sink,
                tag,
                attribute_bytes: tag.attrs.iter().fold(0usize, |bytes, attr| {
                    bytes
                        .saturating_add(attr.name.local.len())
                        .saturating_add(attr.value.len())
                }),
            });
            if !self.inner.sink.flush_parse_work() {
                self.stopped.set(true);
                return TokenSinkResult::Continue;
            }
        }
        let result = self.inner.process_token(token, line_number);
        if self.inner.sink.failed() {
            self.stopped.set(true);
        }
        result
    }

    fn end(&self) {
        if !self.stopped.get() && !self.inner.sink.failed() {
            self.inner.end();
            if self.inner.sink.failed() {
                self.stopped.set(true);
            }
        }
    }

    fn adjusted_current_node_present_but_not_in_html_namespace(&self) -> bool {
        !self.stopped.get()
            && !self.inner.sink.failed()
            && self
                .inner
                .adjusted_current_node_present_but_not_in_html_namespace()
    }
}

impl Builder<'_> {
    fn failed(&self) -> bool {
        self.state.borrow().failed
    }

    /// Charge TreeSink callbacks in bounded batches. html5ever's tree builder
    /// performs ancestor and active-formatting scans through these callbacks; the
    /// callbacks are the parser's stable observation point, so this accounting does
    /// not duplicate any HTML parsing logic here.
    fn charge_parse_work(&self, additional: usize) -> bool {
        if additional == 0 || self.failed() {
            return !self.failed();
        }

        let charge = {
            let mut state = self.state.borrow_mut();
            let Some(total) = state.total_parse_work.checked_add(additional) else {
                state.failed = true;
                return false;
            };
            if state.parse_work_limit.is_some_and(|limit| total > limit) {
                state.failed = true;
                return false;
            }
            state.total_parse_work = total;
            state.parse_work = state.parse_work.saturating_add(additional);
            if state.parse_work >= PARSE_WORK_BATCH {
                let charge = state.parse_work;
                state.parse_work = 0;
                charge
            } else {
                0
            }
        };

        if charge != 0 && self.sink.charge_parse_work(charge).is_err() {
            self.state.borrow_mut().failed = true;
            return false;
        }
        true
    }

    fn flush_parse_work(&self) -> bool {
        if self.failed() {
            return false;
        }
        let charge = {
            let mut state = self.state.borrow_mut();
            let charge = state.parse_work;
            state.parse_work = 0;
            charge
        };
        if charge != 0 && self.sink.charge_parse_work(charge).is_err() {
            self.state.borrow_mut().failed = true;
            return false;
        }
        true
    }

    fn admit(&self, nodes: usize, bytes: usize) -> bool {
        if self.failed() {
            return false;
        }
        let mut state = self.state.borrow_mut();
        let retained = state.retained.saturating_add(bytes);
        // Input admission bounds tokenizer scratch. This additional bound covers implicit
        // formatting clones and tree bookkeeping before they can amplify retained storage.
        // The tree builder may synthesize table containers and formatting clones. Each
        // retained node costs at least one source byte; allow two complete node/attribute
        // records per input byte plus the document/context/root bookkeeping.
        let record_bytes = 2 * (std::mem::size_of::<Node>() + std::mem::size_of::<Attribute>());
        let ceiling = self
            .input_bytes
            .saturating_add(3)
            .saturating_mul(record_bytes);
        if self.sink.admit(self.input_bytes, nodes, retained).is_err() {
            state.failed = true;
            return false;
        }
        if retained > ceiling {
            state.failed = true;
            return false;
        }
        state.retained = retained;
        true
    }

    fn allocate(&self, kind: Kind, bytes: usize) -> usize {
        let count = self.state.borrow().nodes.len().saturating_add(1);
        if !self.admit(count, std::mem::size_of::<Node>().saturating_add(bytes)) {
            return NONE;
        }
        let mut state = self.state.borrow_mut();
        if state.nodes.try_reserve(1).is_err() {
            state.failed = true;
            return NONE;
        }
        let index = state.nodes.len();
        state.nodes.push(Node::new(kind));
        index
    }

    fn insert(&self, parent: usize, before: usize, child: NodeOrText<Handle>) {
        if parent == NONE || !self.charge_parse_work(1) {
            return;
        }
        if before != NONE && self.state.borrow().nodes[before].parent != parent {
            return;
        }
        let child = match child {
            NodeOrText::AppendNode(child) => child.index,
            NodeOrText::AppendText(text) => {
                let previous = {
                    let state = self.state.borrow();
                    if before == NONE {
                        state.nodes[parent].last
                    } else {
                        state.nodes[before].prev
                    }
                };
                if previous != NONE {
                    let is_text = matches!(self.state.borrow().nodes[previous].kind, Kind::Text(_));
                    if is_text {
                        let count = self.state.borrow().nodes.len();
                        if !self.admit(count, text.len()) {
                            return;
                        }
                        if let Kind::Text(existing) =
                            &mut self.state.borrow_mut().nodes[previous].kind
                        {
                            existing.push_tendril(&text);
                        }
                        return;
                    }
                }
                let bytes = text.len();
                self.allocate(Kind::Text(text), bytes)
            }
        };
        if child == NONE || child == before || self.failed() {
            return;
        }
        let mut state = self.state.borrow_mut();
        if is_ancestor(&state.nodes, child, parent) {
            return;
        }
        detach(&mut state.nodes, child);
        let previous = if before == NONE {
            state.nodes[parent].last
        } else {
            state.nodes[before].prev
        };
        state.nodes[child].parent = parent;
        state.nodes[child].prev = previous;
        state.nodes[child].next = before;
        if previous == NONE {
            state.nodes[parent].first = child;
        } else {
            state.nodes[previous].next = child;
        }
        if before == NONE {
            state.nodes[parent].last = child;
        } else {
            state.nodes[before].prev = child;
        }
    }
}

fn is_ancestor(nodes: &[Node], candidate: usize, mut target: usize) -> bool {
    if candidate == target {
        return true;
    }
    let template = nodes[candidate].template;
    if nodes[candidate].first == NONE && template == NONE {
        return false;
    }
    for _ in 0..nodes.len() {
        if target == NONE {
            return false;
        }
        if target == candidate || (template != NONE && target == template) {
            return true;
        }
        target = nodes[target].parent;
    }
    true
}

fn detach(nodes: &mut [Node], index: usize) {
    let parent = nodes[index].parent;
    if parent == NONE {
        return;
    }
    let prev = nodes[index].prev;
    let next = nodes[index].next;
    if prev == NONE {
        nodes[parent].first = next;
    } else {
        nodes[prev].next = next;
    }
    if next == NONE {
        nodes[parent].last = prev;
    } else {
        nodes[next].prev = prev;
    }
    nodes[index].parent = NONE;
    nodes[index].prev = NONE;
    nodes[index].next = NONE;
}

fn handle(index: usize, name: QualName) -> Handle {
    Handle {
        index,
        name,
        integration: false,
        attribute_bytes: 0,
    }
}
fn container_name() -> QualName {
    QualName::new(None, ns!(html), LocalName::from("html"))
}

impl TreeSink for Builder<'_> {
    type Handle = Handle;
    type Output = Self;
    type ElemName<'a>
        = &'a Handle
    where
        Self: 'a;

    fn finish(self) -> Self {
        self
    }
    fn parse_error(&self, _: Cow<'static, str>) {}
    fn get_document(&self) -> Handle {
        handle(0, container_name())
    }
    fn elem_name<'a>(&'a self, node: &'a Handle) -> &'a Handle {
        self.charge_parse_work(1);
        node
    }
    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> Handle {
        let attribute_bytes = attrs.iter().fold(0usize, |bytes, attr| {
            bytes
                .saturating_add(attr.name.local.len())
                .saturating_add(attr.value.len())
        });
        let bytes = attrs.iter().fold(name.local.len(), |total, attr| {
            total
                .saturating_add(std::mem::size_of::<Attribute>())
                .saturating_add(attr.name.local.len())
                .saturating_add(attr.value.len())
        });
        let index = self.allocate(
            Kind::Element {
                name: name.clone(),
                attrs,
            },
            bytes,
        );
        if index != NONE && flags.template {
            let template = self.allocate(Kind::Container, 0);
            self.state.borrow_mut().nodes[index].template = template;
        }
        Handle {
            index,
            name,
            integration: flags.mathml_annotation_xml_integration_point,
            attribute_bytes,
        }
    }
    fn create_comment(&self, _: StrTendril) -> Handle {
        handle(self.allocate(Kind::Ignored, 0), container_name())
    }
    fn create_pi(&self, _: StrTendril, _: StrTendril) -> Handle {
        handle(self.allocate(Kind::Ignored, 0), container_name())
    }
    fn append(&self, parent: &Handle, child: NodeOrText<Handle>) {
        self.insert(parent.index, NONE, child);
    }
    fn append_based_on_parent_node(
        &self,
        element: &Handle,
        previous: &Handle,
        child: NodeOrText<Handle>,
    ) {
        if self.failed() || element.index == NONE {
            return;
        }
        let parent = self.state.borrow().nodes[element.index].parent;
        if parent == NONE {
            self.insert(previous.index, NONE, child);
        } else {
            self.insert(parent, element.index, child);
        }
    }
    fn append_doctype_to_document(&self, _: StrTendril, _: StrTendril, _: StrTendril) {}
    fn get_template_contents(&self, node: &Handle) -> Handle {
        let index = if self.failed() || node.index == NONE {
            NONE
        } else {
            self.state.borrow().nodes[node.index].template
        };
        handle(index, container_name())
    }
    fn same_node(&self, a: &Handle, b: &Handle) -> bool {
        self.charge_parse_work(1);
        a.index == b.index
    }
    fn set_quirks_mode(&self, _: QuirksMode) {}
    fn append_before_sibling(&self, sibling: &Handle, node: NodeOrText<Handle>) {
        if self.failed() || sibling.index == NONE {
            return;
        }
        let parent = self.state.borrow().nodes[sibling.index].parent;
        self.insert(parent, sibling.index, node);
    }
    fn add_attrs_if_missing(&self, node: &Handle, attrs: Vec<Attribute>) {
        if self.failed() || node.index == NONE {
            return;
        }
        let bytes = attrs
            .iter()
            .map(|attr| {
                std::mem::size_of::<Attribute>()
                    + std::mem::size_of::<QualName>()
                    + attr.name.local.len()
                    + attr.value.len()
            })
            .sum();
        let count = self.state.borrow().nodes.len();
        if !self.admit(count, bytes) {
            return;
        }
        let mut state = self.state.borrow_mut();
        let State {
            nodes,
            merged_attribute_names,
            ..
        } = &mut *state;
        if let Kind::Element {
            attrs: existing, ..
        } = &mut nodes[node.index].kind
        {
            let names = merged_attribute_names
                .entry(node.index)
                .or_insert_with(|| existing.iter().map(|attr| attr.name.clone()).collect());
            for attr in attrs {
                if names.insert(attr.name.clone()) {
                    existing.push(attr);
                }
            }
        }
    }
    fn remove_from_parent(&self, node: &Handle) {
        if !self.failed() && node.index != NONE {
            detach(&mut self.state.borrow_mut().nodes, node.index);
        }
    }
    fn reparent_children(&self, node: &Handle, parent: &Handle) {
        if self.failed()
            || node.index == NONE
            || parent.index == NONE
            || is_ancestor(&self.state.borrow().nodes, node.index, parent.index)
        {
            return;
        }
        loop {
            let child = self.state.borrow().nodes[node.index].first;
            if child == NONE {
                break;
            }
            self.insert(
                parent.index,
                NONE,
                NodeOrText::AppendNode(handle(child, container_name())),
            );
            if self.failed() || self.state.borrow().nodes[node.index].first == child {
                break;
            }
        }
    }
    fn is_mathml_annotation_xml_integration_point(&self, node: &Handle) -> bool {
        self.charge_parse_work(1);
        node.integration
    }
}

#[derive(Clone, Copy)]
pub(super) enum Output {
    Html,
    Xhtml,
}

pub(super) fn sanitize<S: SanitizeOutputSink>(
    text: &str,
    cfg: &DompurifyEffectiveConfig,
    sink: &S,
    output: Output,
) -> Result<String, SanitizeFailure<S::Error>> {
    parse_and_serialize(text, Some(cfg), sink, output, ns!(html))
}

pub(super) fn xhtml_from_sanitized_svg_fragment<S: SanitizeOutputSink>(
    text: &str,
    sink: &S,
) -> Result<String, SanitizeFailure<S::Error>> {
    // Architecture assigns already sanitized HTML to an SVG div's innerHTML. The
    // browser then constructs a foreign-content fragment without sanitizing it again.
    parse_and_serialize(text, None, sink, Output::Xhtml, ns!(svg))
}

pub(super) fn parse_and_serialize<S: SanitizeOutputSink>(
    text: &str,
    cfg: Option<&DompurifyEffectiveConfig>,
    sink: &S,
    output: Output,
    context: Namespace,
) -> Result<String, SanitizeFailure<S::Error>> {
    let adapter = ParseAdapter {
        sink,
        error: RefCell::new(None),
    };
    let result = parse_and_serialize_with_callbacks(text, cfg, &adapter, output, context);
    // The parser only needs to know whether to stop. Its adapter retains output
    // errors; a stop without one is the core parser's structural rejection.
    match adapter.error.into_inner() {
        Some(error) => Err(error),
        None => result.map_err(|()| SanitizeFailure::RejectedInput),
    }
}

fn parse_and_serialize_with_callbacks(
    text: &str,
    cfg: Option<&DompurifyEffectiveConfig>,
    sink: &dyn ParseCallbacks,
    output: Output,
    context: Namespace,
) -> Result<String, ()> {
    sink.admit(text.len(), 0, 0)?;
    let builder = Builder {
        state: RefCell::new(State {
            nodes: vec![Node::new(Kind::Container)],
            retained: std::mem::size_of::<Node>(),
            failed: false,
            merged_attribute_names: HashMap::new(),
            parse_work: 0,
            total_parse_work: 0,
            parse_work_limit: sink.parse_work_limit(text.len()),
        }),
        sink,
        input_bytes: text.len(),
    };
    let mut options = html5ever::ParseOpts::default();
    let tree_builder = if cfg.is_some() {
        // DOMPurify's default DOMParser uses an inert HTML document, then sanitizes
        // and returns its body. Head/template placement is not body-fragment parsing.
        options.tree_builder.scripting_enabled = false;
        TreeBuilder::new(builder, options.tree_builder)
    } else {
        let local_name = if context == ns!(html) { "div" } else { "svg" };
        let context_name = QualName::new(None, context.clone(), LocalName::from(local_name));
        let context_element =
            html5ever::tree_builder::create_element(&builder, context_name, Vec::new());
        let tree_builder =
            TreeBuilder::new_for_fragment(builder, context_element, None, options.tree_builder);
        options.tokenizer.initial_state =
            Some(tree_builder.tokenizer_state_for_context_elem(false));
        tree_builder
    };
    let parser = Tokenizer::new(
        StoppingTreeBuilder {
            inner: tree_builder,
            stopped: std::cell::Cell::new(false),
            complete_token: std::cell::Cell::new(false),
        },
        options.tokenizer,
    );
    let input_queue = BufferQueue::default();
    let mut cursor = 0;
    let mut pending_token_bytes: usize = 0;
    while cursor < text.len() {
        sink.checkpoint()?;
        let mut end = (cursor + CHUNK_BYTES).min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let next_pending = pending_token_bytes.saturating_add(end - cursor);
        let token_work = tokenizer_attribute_work(pending_token_bytes, next_pending);
        parser.sink.inner.sink.charge_parse_work(token_work);
        parser.sink.inner.sink.flush_parse_work();
        if parser.sink.inner.sink.failed() {
            return Err(());
        }
        parser.sink.complete_token.set(false);
        input_queue.push_back(StrTendril::from_slice(&text[cursor..end]));
        while !matches!(parser.feed(&input_queue), TokenizerResult::Done) {}
        pending_token_bytes = if parser.sink.complete_token.get() {
            // A complete token may be followed by an unfinished tag in this same
            // chunk. Retaining one entire chunk bounds that unknown trailing prefix.
            CHUNK_BYTES
        } else {
            next_pending
        };
        parser.sink.inner.sink.flush_parse_work();
        // TreeSink cannot return errors. A rejected callback preserves real element
        // names/identity until the current HTML5 token completes; subsequent tokens
        // are not forwarded to the tree builder. The tokenizer only drains this
        // bounded chunk before the parser is discarded without EOF or unwinding.
        if parser.sink.inner.sink.failed() {
            return Err(());
        }
        cursor = end;
    }
    parser.end();
    let builder = parser.sink.inner.sink.finish();
    builder.flush_parse_work();
    let root = if cfg.is_some() {
        builder.state.borrow().nodes.iter().position(|node| {
            matches!(&node.kind, Kind::Element { name, .. } if name.ns == ns!(html) && &*name.local == "body")
        }).unwrap_or(NONE)
    } else {
        builder.state.borrow().nodes[0].first
    };
    if cfg.is_some() && root != NONE && !builder.failed() {
        // DOMPurify restores precisely this prefix after DOMParser moves leading
        // whitespace out of the body (pinned _initDocument implementation).
        let prefix = text
            .bytes()
            .take_while(|byte| matches!(byte, b'\r' | b'\n' | b'\t' | b' '))
            .count();
        if prefix != 0 {
            let first = builder.state.borrow().nodes[root].first;
            builder.insert(
                root,
                first,
                NodeOrText::AppendText(StrTendril::from_slice(&text[..prefix])),
            );
        }
    }
    let mut state = builder.state.into_inner();
    if state.failed {
        return Err(());
    }
    if root == NONE {
        return Ok(String::new());
    }
    serialize(&mut state.nodes, root, cfg, sink, output)
}

fn tokenizer_attribute_work(previous_bytes: usize, total_bytes: usize) -> usize {
    // html5ever's finish_attribute scans earlier distinct interned names before any
    // token callback. Attribute names need at least one source byte and a delimiter
    // before the next name, including when malformed attributes abut a quote or slash.
    // A lookup after b earlier bytes therefore scans at most ceil(b / 2) names. Allow
    // a lookup on every byte, including duplicate attempts. Summing those per-byte
    // bounds gives floor(bytes² / 4). Account for one more lookup per chunk for an
    // attribute buffered at its start. Round up before feeding the chunk. Tree
    // callbacks and input/storage have separate charges.
    let prefix_bound = |bytes: usize| {
        let bytes = bytes as u128;
        (bytes / 2) * bytes.div_ceil(2)
    };
    let comparisons = prefix_bound(total_bytes) - prefix_bound(previous_bytes)
        + previous_bytes.div_ceil(2) as u128;
    usize::try_from(comparisons.div_ceil(WORK_BYTES_PER_UNIT as u128)).unwrap_or(usize::MAX)
}

fn qualified_name(name: &QualName) -> Cow<'_, str> {
    match &name.prefix {
        Some(prefix) => Cow::Owned(format!("{prefix}:{}", name.local)),
        None => Cow::Borrowed(&name.local),
    }
}

fn is_void(name: &QualName) -> bool {
    name.ns == ns!(html)
        && matches!(
            name.local.as_ref(),
            "area"
                | "base"
                | "br"
                | "col"
                | "embed"
                | "hr"
                | "img"
                | "input"
                | "link"
                | "meta"
                | "param"
                | "source"
                | "track"
                | "wbr"
        )
}

fn is_xml_local_name(name: &str) -> bool {
    // XML 1.0 (Fifth Edition) NameStartChar/NameChar, excluding namespace colons.
    fn start(ch: char) -> bool {
        matches!(ch, 'A'..='Z' | '_' | 'a'..='z' | '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{f6}'
            | '\u{f8}'..='\u{2ff}' | '\u{370}'..='\u{37d}' | '\u{37f}'..='\u{1fff}'
            | '\u{200c}'..='\u{200d}' | '\u{2070}'..='\u{218f}' | '\u{2c00}'..='\u{2fef}'
            | '\u{3001}'..='\u{d7ff}' | '\u{f900}'..='\u{fdcf}' | '\u{fdf0}'..='\u{fffd}' | '\u{10000}'..='\u{effff}')
    }
    let mut chars = name.chars();
    chars.next().is_some_and(start) && chars.all(|ch| start(ch) || matches!(ch, '-' | '.' | '0'..='9' | '\u{b7}' | '\u{300}'..='\u{36f}' | '\u{203f}'..='\u{2040}'))
}

fn valid_namespace(name: &QualName, parent: Option<&QualName>, context: &Namespace) -> bool {
    use crate::generated::dompurify_defaults as defaults;
    let tag = name.local.to_ascii_lowercase();
    let tag = &*tag;
    let parent_ns = parent.map_or(context, |parent| &parent.ns);
    let parent_tag = parent.map_or("template", |parent| &*parent.local);
    if name.ns == ns!(svg) {
        if *parent_ns == ns!(html) {
            return tag == "svg";
        }
        if *parent_ns == ns!(mathml) {
            return tag == "svg"
                && (parent_tag == "annotation-xml"
                    || defaults::DEFAULT_MATHML_TEXT_INTEGRATION_POINTS.contains(&parent_tag));
        }
        return defaults::ALL_SVG_TAGS.contains(&tag);
    }
    if name.ns == ns!(mathml) {
        if *parent_ns == ns!(html) {
            return tag == "math";
        }
        if *parent_ns == ns!(svg) {
            return tag == "math"
                && defaults::DEFAULT_HTML_INTEGRATION_POINTS.contains(&parent_tag);
        }
        return defaults::ALL_MATHML_TAGS.contains(&tag);
    }
    if name.ns == ns!(html) {
        if *parent_ns == ns!(svg)
            && !defaults::DEFAULT_HTML_INTEGRATION_POINTS.contains(&parent_tag)
        {
            return false;
        }
        if *parent_ns == ns!(mathml)
            && !defaults::DEFAULT_MATHML_TEXT_INTEGRATION_POINTS.contains(&parent_tag)
        {
            return false;
        }
        return !defaults::ALL_MATHML_TAGS.contains(&tag)
            && (defaults::COMMON_SVG_AND_HTML_ELEMENTS.contains(&tag)
                || !defaults::ALL_SVG_TAGS.contains(&tag));
    }
    false
}

fn is_literal_html_tag(tag: &str) -> bool {
    matches!(
        tag,
        "style" | "script" | "xmp" | "iframe" | "noembed" | "noframes" | "plaintext" | "noscript"
    )
}

fn unsafe_literal_html(
    nodes: &[Node],
    index: usize,
    sink: &dyn ParseCallbacks,
) -> Result<bool, ()> {
    // DOMPurify SAFE_FOR_XML rejects element children or markup-like literal text,
    // including noscript. Match across text nodes without concatenation or recursion.
    let mut child = nodes[index].first;
    let mut markup_start = false;
    while child != NONE {
        sink.checkpoint()?;
        match &nodes[child].kind {
            Kind::Element { .. } => return Ok(true),
            Kind::Text(text) => {
                let mut next_checkpoint = 0;
                for (offset, character) in text.char_indices() {
                    if offset >= next_checkpoint {
                        sink.checkpoint()?;
                        next_checkpoint = offset.saturating_add(CHUNK_BYTES);
                    }
                    if !is_xml_1_0_char(character)
                        || (markup_start
                            && (character.is_ascii_alphanumeric()
                                || matches!(character, '_' | '/' | '!')))
                    {
                        return Ok(true);
                    }
                    markup_start = character == '<';
                }
            }
            _ => {}
        }
        child = nodes[child].next;
    }
    Ok(false)
}

struct Writer<'a> {
    value: Vec<u8>,
    sink: &'a dyn ParseCallbacks,
}
impl Writer<'_> {
    fn push(&mut self, value: &str) -> Result<(), ()> {
        self.sink
            .push_output_chunk(&mut self.value, value.as_bytes())
    }
    fn name(&mut self, name: &QualName) -> Result<(), ()> {
        if let Some(prefix) = &name.prefix {
            self.push(prefix)?;
            self.push(":")?;
        }
        self.push(&name.local)
    }
    fn escaped(&mut self, text: &str, attr: bool, escape_gt: bool, xhtml: bool) -> Result<(), ()> {
        let mut start = 0;
        for (i, (offset, ch)) in text.char_indices().enumerate() {
            if i % 64 == 0 {
                self.sink.checkpoint()?;
            }
            let replacement = match ch {
                '&' => Some("&amp;"),
                '<' => Some("&lt;"),
                '>' if escape_gt || xhtml => Some("&gt;"),
                '"' if attr => Some("&quot;"),
                '\n' if attr && xhtml => Some("&#10;"),
                '\r' if attr && xhtml => Some("&#13;"),
                '\t' if attr && xhtml => Some("&#9;"),
                '\u{a0}' if !xhtml => Some("&nbsp;"),
                _ if xhtml && !is_xml_1_0_char(ch) => Some(""),
                _ => None,
            };
            if let Some(replacement) = replacement {
                self.push(&text[start..offset])?;
                self.push(replacement)?;
                start = offset + ch.len_utf8();
            }
        }
        self.push(&text[start..])
    }
}

#[inline(never)]
fn serialize(
    nodes: &mut [Node],
    root: usize,
    cfg: Option<&DompurifyEffectiveConfig>,
    sink: &dyn ParseCallbacks,
    mode: Output,
) -> Result<String, ()> {
    let xhtml = matches!(mode, Output::Xhtml);
    // All XHTML fragments are embedded beneath an XHTML parent, independently of
    // the HTML5 parsing context that produced their expanded element names.
    let context = ns!(html);
    let mut out = Writer {
        value: sink.output_buffer(0)?,
        sink,
    };
    // The HTML5 fragment builder's synthetic html root is not part of the fragment.
    let mut stack = Vec::new();
    let child = nodes[root].first;
    if child != NONE {
        stack.push((child, false, None));
    }
    while let Some((index, close, parent_name)) = stack.pop() {
        sink.checkpoint()?;
        // Defer one sibling before a filter can skip this node or its subtree.
        // Descending and closing still take precedence over the next sibling.
        if !close && nodes[index].next != NONE {
            stack.push((nodes[index].next, false, parent_name.clone()));
        }
        if !close
            && cfg.is_some_and(|cfg| cfg.safe_for_xml)
            && let Kind::Element { name, .. } = &nodes[index].kind
            && name.ns == ns!(html)
            && is_literal_html_tag(&name.local)
            && unsafe_literal_html(nodes, index, sink)?
        {
            continue;
        }
        let parent_ns = parent_name
            .as_ref()
            .map_or(&context, |name: &QualName| &name.ns);
        let mut child_parent = parent_name.clone();
        let mut descend = true;
        let raw_html_text = !xhtml
            && parent_name.as_ref().is_some_and(|name| {
                name.ns == ns!(html)
                    && matches!(
                        &*name.local,
                        "style"
                            | "script"
                            | "xmp"
                            | "iframe"
                            | "noembed"
                            | "noframes"
                            | "plaintext"
                    )
            });
        match &mut nodes[index].kind {
            Kind::Text(text) if raw_html_text => out.push(text)?,
            Kind::Text(text) => out.escaped(text, false, true, xhtml)?,
            Kind::Element { name, attrs } => {
                let local = name.local.to_ascii_lowercase();
                if close {
                    out.push("</")?;
                    out.name(name)?;
                    out.push(">")?;
                    continue;
                }
                let allowed = cfg.is_none_or(|cfg| {
                    cfg.allowed_tags.contains(local.as_str())
                        && !cfg.forbid_tags.contains(local.as_str())
                });
                if cfg.is_some_and(|cfg| {
                    matches!(local.as_str(), "script" | "iframe" | "style")
                        || (!allowed
                            && (!cfg.keep_content || cfg.forbid_contents.contains(local.as_str())))
                }) {
                    descend = false;
                } else if allowed {
                    if cfg.is_some() && !valid_namespace(name, parent_name.as_ref(), &context) {
                        continue;
                    }
                    if xhtml && !is_xml_local_name(&name.local) {
                        return Err(());
                    }
                    if xhtml || cfg.is_some() {
                        attrs.retain(|attr| {
                            attr.value.chars().all(is_xml_1_0_char)
                                && (!xhtml
                                    || (is_xml_local_name(&attr.name.local)
                                        && attr.name.prefix.as_ref().is_none_or(|prefix| {
                                            matches!(&**prefix, "xml" | "xlink" | "xmlns")
                                        })))
                        });
                    }
                    if let Some(cfg) = cfg {
                        let target = (&*local == "a")
                            .then(|| {
                                attrs
                                    .iter()
                                    .find(|a| &*a.name.local == "target")
                                    .map(|a| a.value.clone())
                            })
                            .flatten();
                        if let Some(target) = target {
                            if let Some(existing) = attrs
                                .iter_mut()
                                .find(|attr| &*attr.name.local == "data-temp-href-target")
                            {
                                existing.value = target;
                            } else {
                                attrs.push(Attribute {
                                    name: QualName::new(
                                        None,
                                        ns!(),
                                        LocalName::from("data-temp-href-target"),
                                    ),
                                    value: target,
                                });
                            }
                        }
                        attrs.retain_mut(|attr| {
                            let key = qualified_name(&attr.name);
                            let key = if key.bytes().any(|byte| byte.is_ascii_uppercase()) {
                                Cow::Owned(key.to_ascii_lowercase())
                            } else {
                                key
                            };
                            let value =
                                super::dompurify_normalize_dom_attribute_value(&key, &attr.value);
                            if !super::dompurify_is_valid_attribute(cfg, &local, &key, value) {
                                return false;
                            }
                            if value != attr.value.as_ref() {
                                attr.value = StrTendril::from_slice(value);
                            }
                            true
                        });
                        if &*local == "a"
                            && let Some(i) = attrs
                                .iter()
                                .position(|a| &*a.name.local == "data-temp-href-target")
                        {
                            let value = attrs.remove(i).value;
                            attrs.retain(|a| {
                                &*a.name.local != "target"
                                    && (value.as_ref() != "_blank" || &*a.name.local != "rel")
                            });
                            attrs.push(Attribute {
                                name: QualName::new(None, ns!(), LocalName::from("target")),
                                value: value.clone(),
                            });
                            if value.as_ref() == "_blank" {
                                attrs.push(Attribute {
                                    name: QualName::new(None, ns!(), LocalName::from("rel")),
                                    value: StrTendril::from_slice("noopener"),
                                });
                            }
                        }
                    }
                    out.push("<")?;
                    out.name(name)?;
                    if xhtml
                        && (name.ns != *parent_ns
                            || attrs.iter().any(|attr| &*attr.name.local == "xmlns"))
                    {
                        out.push(" xmlns=\"")?;
                        out.escaped(name.ns.as_ref(), true, false, true)?;
                        out.push("\"")?;
                    }
                    let mut wrote_xlink = false;
                    for attr in attrs.iter() {
                        if xhtml && (&*attr.name.local == "xmlns" || attr.name.ns == ns!(xmlns)) {
                            continue;
                        }
                        if xhtml && attr.name.ns == ns!(xlink) && !wrote_xlink {
                            out.push(" xmlns:xlink=\"http://www.w3.org/1999/xlink\"")?;
                            wrote_xlink = true;
                        }
                        out.push(" ")?;
                        out.name(&attr.name)?;
                        out.push("=\"")?;
                        out.escaped(&attr.value, true, false, xhtml)?;
                        out.push("\"")?;
                    }
                    if is_void(name) {
                        out.push(if xhtml { " />" } else { ">" })?;
                    } else {
                        out.push(">")?;
                        stack.push((index, true, parent_name.clone()));
                    }
                    child_parent = Some(name.clone());
                }
            }
            Kind::Ignored => descend = false,
            Kind::Container => {}
        }
        if descend {
            let contents = nodes[index].template;
            let child = if contents == NONE {
                nodes[index].first
            } else {
                nodes[contents].first
            };
            if child != NONE {
                stack.push((child, false, child_parent));
            }
        }
    }
    String::from_utf8(out.value).map_err(|_| sink.record_invalid_utf8_output())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizer_attribute_work_covers_chunk_boundaries_and_large_sizes() {
        assert_eq!(tokenizer_attribute_work(0, CHUNK_BYTES), 64);
        assert_eq!(tokenizer_attribute_work(CHUNK_BYTES, CHUNK_BYTES * 2), 193);
        assert!(tokenizer_attribute_work(usize::MAX - CHUNK_BYTES, usize::MAX) > usize::MAX / 2);
        assert_eq!(tokenizer_attribute_work(0, usize::MAX), usize::MAX);
    }

    #[test]
    fn parser_adapter_preserves_the_original_borrowed_error() {
        struct RejectParse<'a> {
            error: RefCell<Option<&'a mut u8>>,
            storage: bool,
        }
        impl<'a> SanitizeOutputSink for RejectParse<'a> {
            type Error = &'a mut u8;

            fn charge_parse_work(&self, _: usize) -> Result<(), Self::Error> {
                if self.storage {
                    Ok(())
                } else {
                    self.error.borrow_mut().take().map_or(Ok(()), Err)
                }
            }
            fn check_parse_storage(
                &self,
                _: usize,
                nodes: usize,
                _: usize,
            ) -> Result<(), Self::Error> {
                if self.storage && nodes != 0 {
                    self.error.borrow_mut().take().map_or(Ok(()), Err)
                } else {
                    Ok(())
                }
            }
            fn checked_output_len(
                &self,
                current: usize,
                additional: usize,
            ) -> Result<usize, Self::Error> {
                Ok(current + additional)
            }
            fn string_with_capacity(&self, _: usize) -> Result<String, Self::Error> {
                Ok(String::new())
            }
            fn output_buffer(&self, _: usize) -> Result<Vec<u8>, Self::Error> {
                Ok(Vec::new())
            }
            fn push_output_chunk(
                &self,
                output: &mut Vec<u8>,
                chunk: &[u8],
            ) -> Result<(), Self::Error> {
                output.extend_from_slice(chunk);
                Ok(())
            }
        }

        for storage in [false, true] {
            let mut token = 0;
            let expected = std::ptr::from_mut(&mut token);
            let sink = RejectParse {
                error: RefCell::new(Some(&mut token)),
                storage,
            };
            let result = parse_and_serialize("<b>text</b>", None, &sink, Output::Xhtml, ns!(html));
            let Err(SanitizeFailure::Output(error)) = result else {
                panic!("expected the original sink error");
            };
            assert_eq!(std::ptr::from_mut(error), expected);
            assert!(sink.error.borrow().is_none());
        }
    }

    #[test]
    fn rejected_tree_does_not_process_subsequent_tokens() {
        let output_sink = super::super::STRING_SINK;
        let adapter = ParseAdapter {
            sink: &output_sink,
            error: RefCell::new(None),
        };
        let builder = Builder {
            state: RefCell::new(State {
                nodes: vec![Node::new(Kind::Container)],
                retained: std::mem::size_of::<Node>(),
                failed: false,
                merged_attribute_names: HashMap::new(),
                parse_work: 0,
                total_parse_work: 0,
                parse_work_limit: None,
            }),
            sink: &adapter,
            input_bytes: 64,
        };
        let stopping = StoppingTreeBuilder {
            inner: TreeBuilder::new(builder, Default::default()),
            stopped: std::cell::Cell::new(false),
            complete_token: std::cell::Cell::new(false),
        };
        let token = || {
            html5ever::tokenizer::Token::TagToken(html5ever::tokenizer::Tag {
                kind: html5ever::tokenizer::StartTag,
                name: LocalName::from("div"),
                self_closing: false,
                attrs: Vec::new(),
                had_duplicate_attributes: false,
            })
        };
        let _ = stopping.process_token(token(), 1);
        let before = {
            let state = stopping.inner.sink.state.borrow();
            (state.nodes.len(), state.total_parse_work)
        };
        stopping.inner.sink.state.borrow_mut().failed = true;
        for _ in 0..8 {
            assert!(matches!(
                stopping.process_token(token(), 1),
                TokenSinkResult::Continue
            ));
        }
        stopping.end();
        let state = stopping.inner.sink.state.borrow();
        assert!(stopping.stopped.get());
        assert_eq!((state.nodes.len(), state.total_parse_work), before);
        assert!(state.failed);
    }

    #[test]
    fn builder_insert_guards_self_sibling_and_self_parent_cycles() {
        let output_sink = super::super::STRING_SINK;
        let adapter = ParseAdapter {
            sink: &output_sink,
            error: RefCell::new(None),
        };
        let builder = Builder {
            state: RefCell::new(State {
                nodes: vec![Node::new(Kind::Container)],
                retained: std::mem::size_of::<Node>(),
                failed: false,
                merged_attribute_names: HashMap::new(),
                parse_work: 0,
                total_parse_work: 0,
                parse_work_limit: None,
            }),
            sink: &adapter,
            input_bytes: 64,
        };

        let root = builder.get_document();
        let a = builder.create_element(
            QualName::new(None, ns!(html), LocalName::from("b")),
            Vec::new(),
            ElementFlags::default(),
        );
        let b = builder.create_element(
            QualName::new(None, ns!(html), LocalName::from("i")),
            Vec::new(),
            ElementFlags::default(),
        );
        builder.append(&a, NodeOrText::AppendText(StrTendril::from_slice("A")));
        builder.append(&b, NodeOrText::AppendText(StrTendril::from_slice("B")));
        builder.append(&root, NodeOrText::AppendNode(a.clone()));
        builder.append(&root, NodeOrText::AppendNode(b.clone()));

        let text_a = builder.state.borrow().nodes[a.index].first;
        let text_b = builder.state.borrow().nodes[b.index].first;

        // `child == before` (both first and last siblings) must be a no-op without detaching or
        // forming a self-link `nodes[child].next == child`.
        builder.insert(root.index, a.index, NodeOrText::AppendNode(a.clone()));
        builder.insert(root.index, b.index, NodeOrText::AppendNode(b.clone()));

        // `child == parent` (with NONE or sibling `before`, and on root) must be a no-op without
        // detaching or linking a node as its own child.
        builder.insert(a.index, NONE, NodeOrText::AppendNode(a.clone()));
        builder.insert(a.index, b.index, NodeOrText::AppendNode(a.clone()));
        builder.insert(root.index, NONE, NodeOrText::AppendNode(root.clone()));

        // Reparenting onto self or onto an existing direct child must also terminate cleanly.
        builder.reparent_children(&a, &a);
        builder.reparent_children(&root, &a);

        let mut state = builder.state.into_inner();
        assert!(!state.failed);
        assert_eq!(state.nodes[root.index].parent, NONE);
        assert_eq!(state.nodes[root.index].first, a.index);
        assert_eq!(state.nodes[root.index].last, b.index);

        assert_eq!(state.nodes[a.index].parent, root.index);
        assert_eq!(state.nodes[a.index].prev, NONE);
        assert_eq!(state.nodes[a.index].next, b.index);
        assert_eq!(state.nodes[a.index].first, text_a);
        assert_eq!(state.nodes[a.index].last, text_a);

        assert_eq!(state.nodes[b.index].parent, root.index);
        assert_eq!(state.nodes[b.index].prev, a.index);
        assert_eq!(state.nodes[b.index].next, NONE);
        assert_eq!(state.nodes[b.index].first, text_b);
        assert_eq!(state.nodes[b.index].last, text_b);

        assert_eq!(
            serialize(&mut state.nodes, root.index, None, &adapter, Output::Html).unwrap(),
            "<b>A</b><i>B</i>"
        );
        assert_eq!(
            serialize(&mut state.nodes, root.index, None, &adapter, Output::Xhtml).unwrap(),
            "<b>A</b><i>B</i>"
        );
    }

    #[test]
    fn builder_insert_rejects_detached_and_foreign_before_siblings() {
        let output_sink = super::super::STRING_SINK;
        let adapter = ParseAdapter {
            sink: &output_sink,
            error: RefCell::new(None),
        };
        let builder = Builder {
            state: RefCell::new(State {
                nodes: vec![Node::new(Kind::Container)],
                retained: std::mem::size_of::<Node>(),
                failed: false,
                merged_attribute_names: HashMap::new(),
                parse_work: 0,
                total_parse_work: 0,
                parse_work_limit: None,
            }),
            sink: &adapter,
            input_bytes: 128,
        };

        let root = builder.get_document();
        let a = builder.create_element(
            QualName::new(None, ns!(html), LocalName::from("div")),
            Vec::new(),
            ElementFlags::default(),
        );
        let b = builder.create_element(
            QualName::new(None, ns!(html), LocalName::from("p")),
            Vec::new(),
            ElementFlags::default(),
        );
        let inner = builder.create_element(
            QualName::new(None, ns!(html), LocalName::from("span")),
            Vec::new(),
            ElementFlags::default(),
        );
        let orphan = builder.create_element(
            QualName::new(None, ns!(html), LocalName::from("em")),
            Vec::new(),
            ElementFlags::default(),
        );
        let extra = builder.create_element(
            QualName::new(None, ns!(html), LocalName::from("b")),
            Vec::new(),
            ElementFlags::default(),
        );

        builder.append(&a, NodeOrText::AppendText(StrTendril::from_slice("A")));
        builder.append(&inner, NodeOrText::AppendText(StrTendril::from_slice("I")));
        builder.append(&a, NodeOrText::AppendNode(inner.clone()));
        builder.append(&b, NodeOrText::AppendText(StrTendril::from_slice("B")));
        builder.append(&root, NodeOrText::AppendNode(a.clone()));
        builder.append(&root, NodeOrText::AppendNode(b.clone()));

        let nodes_before = builder.state.borrow().nodes.len();

        // Detached `before` handle must not mutate `root` or allocate text.
        builder.insert(
            root.index,
            orphan.index,
            NodeOrText::AppendNode(extra.clone()),
        );
        builder.insert(
            root.index,
            orphan.index,
            NodeOrText::AppendText(StrTendril::from_slice("X")),
        );

        // Foreign-parent `before` handle (`inner` belongs to `a`, not `b`) must neither coalesce
        // text into `a`'s preceding text node nor attach `extra` across parents.
        builder.insert(
            b.index,
            inner.index,
            NodeOrText::AppendText(StrTendril::from_slice("Y")),
        );
        builder.insert(b.index, inner.index, NodeOrText::AppendNode(extra.clone()));

        let mut state = builder.state.into_inner();
        assert!(!state.failed);
        assert_eq!(state.nodes.len(), nodes_before);
        assert_eq!(state.nodes[orphan.index].parent, NONE);
        assert_eq!(state.nodes[orphan.index].prev, NONE);
        assert_eq!(state.nodes[orphan.index].next, NONE);
        assert_eq!(state.nodes[extra.index].parent, NONE);
        assert_eq!(state.nodes[inner.index].parent, a.index);
        assert_eq!(
            serialize(&mut state.nodes, root.index, None, &adapter, Output::Html).unwrap(),
            "<div>A<span>I</span></div><p>B</p>"
        );
    }

    #[test]
    fn builder_insert_and_reparent_guard_multi_hop_and_template_ancestors() {
        let output_sink = super::super::STRING_SINK;
        let adapter = ParseAdapter {
            sink: &output_sink,
            error: RefCell::new(None),
        };
        let builder = Builder {
            state: RefCell::new(State {
                nodes: vec![Node::new(Kind::Container)],
                retained: std::mem::size_of::<Node>(),
                failed: false,
                merged_attribute_names: HashMap::new(),
                parse_work: 0,
                total_parse_work: 0,
                parse_work_limit: None,
            }),
            sink: &adapter,
            input_bytes: 256,
        };

        let root = builder.get_document();
        let a = builder.create_element(
            QualName::new(None, ns!(html), LocalName::from("div")),
            Vec::new(),
            ElementFlags::default(),
        );
        let grandchild = builder.create_element(
            QualName::new(None, ns!(html), LocalName::from("span")),
            Vec::new(),
            ElementFlags::default(),
        );
        let b = builder.create_element(
            QualName::new(None, ns!(html), LocalName::from("p")),
            Vec::new(),
            ElementFlags::default(),
        );
        let mut tpl_flags = ElementFlags::default();
        tpl_flags.template = true;
        let tpl = builder.create_element(
            QualName::new(None, ns!(html), LocalName::from("template")),
            Vec::new(),
            tpl_flags,
        );
        let tpl_contents = builder.get_template_contents(&tpl);
        let tpl_child = builder.create_element(
            QualName::new(None, ns!(html), LocalName::from("em")),
            Vec::new(),
            ElementFlags::default(),
        );

        builder.append(
            &grandchild,
            NodeOrText::AppendText(StrTendril::from_slice("G")),
        );
        builder.append(&a, NodeOrText::AppendNode(grandchild.clone()));
        builder.append(&b, NodeOrText::AppendText(StrTendril::from_slice("B")));
        builder.append(
            &tpl_child,
            NodeOrText::AppendText(StrTendril::from_slice("T")),
        );
        builder.append(&tpl_contents, NodeOrText::AppendNode(tpl_child.clone()));
        builder.append(&root, NodeOrText::AppendNode(a.clone()));
        builder.append(&root, NodeOrText::AppendNode(b.clone()));
        builder.append(&root, NodeOrText::AppendNode(tpl.clone()));

        let text_b = builder.state.borrow().nodes[b.index].first;

        // Multi-hop ancestor insertions must be rejected before detaching.
        builder.insert(grandchild.index, NONE, NodeOrText::AppendNode(a.clone()));
        builder.insert(grandchild.index, NONE, NodeOrText::AppendNode(root.clone()));

        // Inserting a `<template>` into its own template contents or a descendant thereof must be
        // rejected before detaching.
        builder.insert(
            tpl_contents.index,
            NONE,
            NodeOrText::AppendNode(tpl.clone()),
        );
        builder.insert(tpl_child.index, NONE, NodeOrText::AppendNode(tpl.clone()));

        // Reparenting onto a non-first direct child, a grandchild, or template contents must fail
        // upfront without partially moving earlier children.
        builder.reparent_children(&root, &b);
        builder.reparent_children(&root, &grandchild);
        builder.reparent_children(&tpl, &tpl_contents);
        builder.reparent_children(&tpl, &tpl_child);

        let mut state = builder.state.into_inner();
        assert!(!state.failed);
        assert_eq!(state.nodes[root.index].parent, NONE);
        assert_eq!(state.nodes[root.index].first, a.index);
        assert_eq!(state.nodes[root.index].last, tpl.index);
        assert_eq!(state.nodes[a.index].parent, root.index);
        assert_eq!(state.nodes[a.index].next, b.index);
        assert_eq!(state.nodes[b.index].parent, root.index);
        assert_eq!(state.nodes[b.index].first, text_b);
        assert_eq!(state.nodes[b.index].last, text_b);
        assert_eq!(state.nodes[b.index].next, tpl.index);
        assert_eq!(state.nodes[grandchild.index].parent, a.index);
        assert_eq!(state.nodes[tpl.index].parent, root.index);
        assert_eq!(state.nodes[tpl_contents.index].first, tpl_child.index);
        assert_eq!(state.nodes[tpl_contents.index].last, tpl_child.index);

        let expected = "<div><span>G</span></div><p>B</p><template><em>T</em></template>";
        assert_eq!(
            serialize(&mut state.nodes, root.index, None, &adapter, Output::Html).unwrap(),
            expected
        );
        assert_eq!(
            serialize(&mut state.nodes, root.index, None, &adapter, Output::Xhtml).unwrap(),
            expected
        );
    }
}
