use super::{next_line_end, trim_line_ending};
use std::borrow::Cow;
use std::ops::Range;

pub(super) fn project(source: &str) -> ProjectedMarkdown<'_> {
    let mut projection = Projection::new(source);
    projection.run();
    projection.finish()
}

pub(super) struct ProjectedMarkdown<'source> {
    pub(super) text: Cow<'source, str>,
    post_fence_prefixes: Vec<(usize, &'source str)>,
}

impl<'source> ProjectedMarkdown<'source> {
    pub(super) fn separator_prefix(&self, following_line: usize) -> Option<&'source str> {
        let index = self
            .post_fence_prefixes
            .binary_search_by_key(&following_line, |&(start, _)| start)
            .ok()?;
        Some(self.post_fence_prefixes[index].1)
    }
}

/// A forward block-prefix scan for the byte substitutions that CommonMark needs.
/// Only the projection changes. Parser spans still index the original source.
struct Projection<'source> {
    source: &'source str,
    bytes: Option<Vec<u8>>,
    containers: Containers,
    block: Block,
    empty_item: bool,
    closed_fence: bool,
    post_fence_prefixes: Vec<(usize, &'source str)>,
    #[cfg(test)]
    lines_scanned: usize,
}

impl<'source> Projection<'source> {
    fn new(source: &'source str) -> Self {
        Self {
            source,
            bytes: None,
            containers: Containers::default(),
            block: Block::Boundary,
            empty_item: false,
            closed_fence: false,
            post_fence_prefixes: Vec::new(),
            #[cfg(test)]
            lines_scanned: 0,
        }
    }

    fn run(&mut self) {
        let mut start = 0;
        while start < self.source.len() {
            let end = next_line_end(self.source, start);
            let raw_line = &self.source[start..end];
            if raw_line.ends_with('\r') {
                self.edit(end - 1..end)[0] = b'\n';
            }
            self.scan_line(start, trim_line_ending(raw_line));
            start = end;
        }
    }

    fn finish(self) -> ProjectedMarkdown<'source> {
        let text = match self.bytes {
            Some(bytes) => {
                Cow::Owned(String::from_utf8(bytes).expect("projection preserves UTF-8"))
            }
            None => Cow::Borrowed(self.source),
        };
        ProjectedMarkdown {
            text,
            post_fence_prefixes: self.post_fence_prefixes,
        }
    }

    fn edit(&mut self, span: Range<usize>) -> &mut [u8] {
        &mut self
            .bytes
            .get_or_insert_with(|| self.source.as_bytes().to_vec())[span]
    }

    fn scan_line(&mut self, start: usize, line: &'source str) {
        #[cfg(test)]
        {
            self.lines_scanned += 1;
        }
        let mut prefix = Prefix::new(line);
        let mut depth = self.containers.follow(&mut prefix);
        let mut same_scope = depth == self.containers.levels.len();
        let follows_fence = std::mem::take(&mut self.closed_fence)
            || (!same_scope && matches!(self.block, Block::Fence(_)));
        if follows_fence && needs_paragraph_separator(prefix) {
            self.post_fence_prefixes
                .push((start, &line[..prefix.offset]));
        }
        let empty_item = std::mem::take(&mut self.empty_item) && same_scope;
        if same_scope {
            match self.block {
                Block::Fence(fence) => {
                    self.fence_line(start, prefix, fence);
                    return;
                }
                Block::Html(end) => {
                    let content_start = start + prefix.offset;
                    if self.close_html_line(end, content_start, prefix.rest()) {
                        self.block = Block::Boundary;
                    }
                    return;
                }
                _ => {}
            }
        }

        let mut paragraph = matches!(self.block, Block::Paragraph(_));
        let mut table = same_scope && matches!(self.block, Block::Table);
        let mut rule_checked_to = 0;
        loop {
            let indent = prefix.spaces(4);
            let content = prefix.rest();
            let block = if blank(content) {
                if empty_item && let Some(Container::Item(_)) = self.containers.levels.last() {
                    depth = depth.min(self.containers.levels.len() - 1);
                }
                Block::Boundary
            } else if indent == 4 {
                if paragraph {
                    self.block = Block::Paragraph(None);
                    return;
                }
                if table && table_row(prefix) {
                    return;
                }
                Block::Boundary
            } else if let Some(fence) = Fence::opening(content) {
                if fence.marker == b':' {
                    let marker_start = start + prefix.offset;
                    let marker_end = marker_start + fence.width;
                    self.edit(marker_start..marker_end).fill(b'~');
                    if self.source.as_bytes().get(marker_end) == Some(&b'~') {
                        self.edit(marker_end..marker_end + 1)[0] = b'x';
                    }
                }
                Block::Fence(fence)
            } else if paragraph
                && same_scope
                && let Block::Paragraph(Some(columns)) = self.block
                && table_separator(content) == Some(columns)
            {
                Block::Table
            } else if let Some(end) =
                HtmlEnd::opening(content, paragraph || table, start + prefix.offset)
            {
                if self.close_html_line(end, start + prefix.offset, content) {
                    Block::Boundary
                } else {
                    Block::Html(end)
                }
            } else if thematic_break(prefix, &mut rule_checked_to)
                || atx_heading(content)
                || (paragraph && same_scope && setext_underline(content))
            {
                Block::Boundary
            } else if let Some(container) = prefix.open_container(indent, paragraph && same_scope) {
                self.containers.truncate(depth);
                self.containers.push(container);
                depth = self.containers.levels.len();
                if matches!(container, Container::Item(_)) {
                    if blank(prefix.rest()) {
                        self.empty_item = true;
                        self.block = Block::Boundary;
                        return;
                    }
                    if let Some(text) = prefix.task_text() {
                        self.empty_item = text.is_empty();
                        self.block = if self.empty_item {
                            Block::Boundary
                        } else {
                            Block::Paragraph(table_header(text))
                        };
                        return;
                    }
                }
                same_scope = true;
                paragraph = false;
                table = false;
                continue;
            } else {
                if table {
                    return;
                }
                let header = if !paragraph || (same_scope && content.starts_with('|')) {
                    table_header(content)
                } else {
                    None
                };
                if paragraph {
                    self.block = Block::Paragraph(header);
                    return;
                }
                Block::Paragraph(header)
            };
            self.containers.truncate(depth);
            self.block = block;
            return;
        }
    }

    fn fence_line(&mut self, start: usize, mut prefix: Prefix<'_>, fence: Fence) {
        if prefix.spaces(4) < 4 {
            let content = prefix.rest();
            let width = marker_width(content, fence.marker);
            let tail = &content[width..];
            if width >= fence.width && tail.bytes().all(|byte| matches!(byte, b' ' | b'\t')) {
                let marker_start = start + prefix.offset;
                let marker_end = marker_start + width;
                if fence.marker == b':' {
                    self.edit(marker_start..marker_end).fill(b'~');
                }
                if tail.bytes().any(|byte| byte != b' ') {
                    self.edit(marker_end..marker_end + tail.len()).fill(b' ');
                }
                self.block = Block::Boundary;
                self.closed_fence = true;
                return;
            }
        }
        if fence.marker == b':' && prefix.line.as_bytes().contains(&b'~') {
            for byte in self.edit(start..start + prefix.line.len()) {
                if *byte == b'~' {
                    *byte = b'x';
                }
            }
        }
    }

    fn close_html_line(&mut self, end: HtmlEnd, content_start: usize, content: &str) -> bool {
        match end {
            HtmlEnd::Marker(marker) => content.contains(marker),
            HtmlEnd::BlankLine => blank(content),
            HtmlEnd::Type1 {
                tag: open_tag,
                open_tag_start,
            } => {
                let Some((close_rel, close_tag)) = find_type1_html_end_tag(content) else {
                    return false;
                };
                // pulldown-cmark 0.13 matches Type 1 end tags case-sensitively and only
                // against the opening tag's lowercase name. Project uppercase or
                // cross-tag CommonMark §4.6 closers with equal-length ASCII edits so
                // pulldown-cmark closes the HTML block on the exact same line while all
                // source byte offsets stay unchanged.
                if !content.contains(open_tag.expected_closer()) {
                    let close_start = content_start + close_rel.start;
                    let close_end = content_start + close_rel.end;
                    if open_tag == close_tag {
                        self.edit(close_start..close_end).make_ascii_lowercase();
                    } else {
                        if open_tag != Type1Tag::Pre {
                            let opener =
                                self.edit(open_tag_start..open_tag_start + open_tag.opener_len());
                            opener.fill(b' ');
                            opener[..3].copy_from_slice(b"pre");
                        }
                        let closer = self.edit(close_start..close_end);
                        closer.fill(b' ');
                        closer[..6].copy_from_slice(b"</pre>");
                    }
                }
                true
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Block {
    Boundary,
    Paragraph(Option<usize>),
    Table,
    Fence(Fence),
    Html(HtmlEnd),
}

#[derive(Clone, Copy)]
struct Fence {
    marker: u8,
    width: usize,
}

impl Fence {
    fn opening(content: &str) -> Option<Self> {
        let marker = *content.as_bytes().first()?;
        if !matches!(marker, b'`' | b'~' | b':') {
            return None;
        }
        let width = marker_width(content, marker);
        (width >= 3 && (marker != b'`' || !content[width..].contains('`')))
            .then_some(Self { marker, width })
    }
}

fn marker_width(content: &str, marker: u8) -> usize {
    content.bytes().take_while(|&byte| byte == marker).count()
}

#[derive(Default)]
struct Containers {
    levels: Vec<Container>,
    quote_depths: Vec<usize>,
}

#[derive(Clone, Copy)]
enum Container {
    Quote,
    Item(usize),
    Footnote,
}

impl Containers {
    fn follow(&self, prefix: &mut Prefix<'_>) -> usize {
        let mut quotes = self.quote_depths.iter();
        for (depth, container) in self.levels.iter().enumerate() {
            if prefix.rest().is_empty() {
                return quotes.next().copied().unwrap_or(self.levels.len());
            }
            let mut next = *prefix;
            let matched = match container {
                Container::Quote => {
                    quotes.next();
                    next.spaces(3);
                    next.quote()
                }
                Container::Item(indent) => next.indented(*indent),
                Container::Footnote => next.indented(4),
            };
            if !matched {
                return depth;
            }
            *prefix = next;
        }
        self.levels.len()
    }

    fn truncate(&mut self, depth: usize) {
        self.levels.truncate(depth);
        while self
            .quote_depths
            .last()
            .is_some_and(|&quote| quote >= depth)
        {
            self.quote_depths.pop();
        }
    }

    fn push(&mut self, container: Container) {
        match container {
            Container::Quote => self.quote_depths.push(self.levels.len()),
            Container::Footnote if matches!(self.levels.last(), Some(Container::Footnote)) => {
                self.levels.pop();
            }
            _ => {}
        }
        self.levels.push(container);
    }
}

/// A tab can straddle a container boundary, leaving virtual spaces for its child.
#[derive(Clone, Copy)]
struct Prefix<'line> {
    line: &'line str,
    offset: usize,
    column: usize,
    pending_spaces: usize,
}

impl<'line> Prefix<'line> {
    fn new(line: &'line str) -> Self {
        Self {
            line,
            offset: 0,
            column: 0,
            pending_spaces: 0,
        }
    }

    fn rest(self) -> &'line str {
        &self.line[self.offset..]
    }

    fn advance(&mut self, bytes: usize) {
        self.offset += bytes;
        self.column += bytes;
    }

    fn spaces(&mut self, max: usize) -> usize {
        let mut consumed = 0;
        while consumed < max {
            if self.pending_spaces == 0 {
                self.pending_spaces = match self.rest().as_bytes().first() {
                    Some(b' ') => 1,
                    Some(b'\t') => 4 - self.column % 4,
                    _ => break,
                };
                self.offset += 1;
            }
            let spaces = (max - consumed).min(self.pending_spaces);
            self.pending_spaces -= spaces;
            self.column += spaces;
            consumed += spaces;
        }
        consumed
    }

    fn indented(&mut self, width: usize) -> bool {
        self.spaces(width) == width || self.rest().is_empty()
    }

    fn quote(&mut self) -> bool {
        if !self.rest().starts_with('>') {
            return false;
        }
        self.advance(1);
        self.spaces(1);
        true
    }

    fn task_text(mut self) -> Option<&'line str> {
        self.spaces(3);
        let rest = self.rest();
        if let [
            b'[',
            b' ' | b'\t' | b'\x0b' | b'\x0c' | b'x' | b'X',
            b']',
            ..,
        ] = rest.as_bytes()
        {
            let text = &rest[3..];
            let trimmed = text.trim_start_matches(horizontal_space);
            if text.is_empty() || text.len() != trimmed.len() {
                return Some(trimmed);
            }
        }
        None
    }

    fn open_container(&mut self, indent: usize, interrupting: bool) -> Option<Container> {
        if self.quote() {
            return Some(Container::Quote);
        }
        let content = self.rest();
        if let Some(width) = footnote_marker(content) {
            self.advance(width);
            self.column = 0;
            return Some(Container::Footnote);
        }
        let digits = content
            .bytes()
            .take(9)
            .take_while(u8::is_ascii_digit)
            .count();
        let (width, can_interrupt) = match (digits, content.as_bytes().get(digits)) {
            (0, Some(b'-' | b'+' | b'*')) => (1, true),
            (1..=9, Some(b'.' | b')')) => {
                (digits + 1, content[..digits].trim_start_matches('0') == "1")
            }
            _ => return None,
        };
        let tail = &content[width..];
        if !(tail.is_empty() || tail.starts_with([' ', '\t'])) {
            return None;
        }
        if interrupting && (!can_interrupt || blank(tail)) {
            return None;
        }
        self.advance(width);
        let one = self.spaces(1);
        let mut padded = *self;
        let extra = if blank(padded.rest()) {
            0
        } else {
            padded.spaces(4)
        };
        let padding = if extra < 4 {
            *self = padded;
            one.max(1) + extra
        } else {
            1
        };
        Some(Container::Item(indent + width + padding))
    }
}

fn footnote_marker(content: &str) -> Option<usize> {
    let label = content.strip_prefix("[^")?;
    let mut escaped = false;
    for (index, ch) in label.char_indices().take(1_000) {
        match ch {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '[' => return None,
            ']' => {
                let tail = label[index + 1..].strip_prefix(':')?;
                return (!label[..index].trim().is_empty())
                    .then(|| content.len() - tail.trim_start_matches(horizontal_space).len());
            }
            _ => {}
        }
    }
    None
}

fn horizontal_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\x0b' | '\x0c')
}

fn blank(content: &str) -> bool {
    content.trim_start_matches(horizontal_space).is_empty()
}

fn needs_paragraph_separator(mut prefix: Prefix<'_>) -> bool {
    let indent = prefix.spaces(4);
    let content = prefix.rest();
    !content.trim_matches([' ', '\t']).is_empty() && (indent == 4 || setext_underline(content))
}

fn thematic_break(prefix: Prefix<'_>, checked_to: &mut usize) -> bool {
    let content = prefix.rest();
    let Some(&marker @ (b'-' | b'*' | b'_')) = content.as_bytes().first() else {
        return false;
    };
    if prefix.offset < *checked_to {
        return false;
    }
    let mut count = 0;
    for (index, byte) in content.bytes().enumerate() {
        if byte == marker {
            count += 1;
        } else if !matches!(byte, b' ' | b'\t') {
            *checked_to = prefix.offset + index;
            return false;
        }
    }
    *checked_to = prefix.line.len();
    count >= 3
}

fn atx_heading(content: &str) -> bool {
    let width = marker_width(content, b'#');
    (1..=6).contains(&width) && content[width..].chars().next().is_none_or(horizontal_space)
}

fn setext_underline(content: &str) -> bool {
    content.starts_with(['-', '='])
        && content[marker_width(content, content.as_bytes()[0])..]
            .trim_matches([' ', '\t'])
            .is_empty()
}

fn table_header(content: &str) -> Option<usize> {
    let mut escaped = false;
    let mut count = 0;
    let mut last = 0;
    for (index, byte) in content.bytes().enumerate() {
        if byte == b'|' && !escaped {
            count += 1;
            last = index + 1;
        }
        escaped = byte == b'\\' && !escaped;
    }
    if count == 0 {
        return None;
    }
    Some(
        count + usize::from(!blank(&content[last..]))
            - usize::from(
                content
                    .trim_start_matches(horizontal_space)
                    .starts_with('|'),
            ),
    )
}

fn table_separator(content: &str) -> Option<usize> {
    let mut has_pipe = content.starts_with('|');
    let mut has_dash = false;
    let mut column_has_dash = false;
    let mut column_started = false;
    let mut count = 0;
    for byte in content.strip_prefix('|').unwrap_or(content).bytes() {
        match byte {
            b' ' => {}
            b':' => column_started = true,
            b'-' => {
                has_dash = true;
                column_has_dash = true;
                column_started = true;
            }
            b'|' if column_has_dash => {
                has_pipe = true;
                count += 1;
                column_has_dash = false;
                column_started = false;
            }
            _ => return None,
        }
    }
    (has_pipe && has_dash).then_some(count + usize::from(column_started))
}

fn table_row(mut prefix: Prefix<'_>) -> bool {
    prefix.spaces(usize::MAX);
    let content = prefix.rest();
    !(blank(content)
        || Fence::opening(content).is_some_and(|fence| fence.marker != b':')
        || HtmlEnd::opening(content, true, 0).is_some()
        || thematic_break(prefix, &mut 0)
        || atx_heading(content)
        || prefix.open_container(0, false).is_some())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Type1Tag {
    Pre,
    Style,
    Script,
    Textarea,
}

impl Type1Tag {
    fn from_tag(tag: &str) -> Option<Self> {
        if tag.eq_ignore_ascii_case("pre") {
            Some(Self::Pre)
        } else if tag.eq_ignore_ascii_case("style") {
            Some(Self::Style)
        } else if tag.eq_ignore_ascii_case("script") {
            Some(Self::Script)
        } else if tag.eq_ignore_ascii_case("textarea") {
            Some(Self::Textarea)
        } else {
            None
        }
    }

    fn expected_closer(self) -> &'static str {
        match self {
            Self::Pre => "</pre>",
            Self::Style => "</style>",
            Self::Script => "</script>",
            Self::Textarea => "</textarea>",
        }
    }

    fn opener_len(self) -> usize {
        match self {
            Self::Pre => 3,
            Self::Style => 5,
            Self::Script => 6,
            Self::Textarea => 8,
        }
    }
}

#[derive(Clone, Copy)]
enum HtmlEnd {
    Marker(&'static str),
    Type1 {
        tag: Type1Tag,
        open_tag_start: usize,
    },
    BlankLine,
}

impl HtmlEnd {
    fn opening(content: &str, paragraph: bool, content_start: usize) -> Option<Self> {
        let tail = content.strip_prefix('<')?;
        for (opener, closer) in [("!--", "-->"), ("?", "?>"), ("![CDATA[", "]]>")] {
            if tail.starts_with(opener) {
                return Some(Self::Marker(closer));
            }
        }
        if tail
            .strip_prefix('!')
            .and_then(|rest| rest.as_bytes().first())
            .is_some_and(u8::is_ascii_alphabetic)
        {
            return Some(Self::Marker(">"));
        }
        let closing = tail.starts_with('/');
        let tail = tail.strip_prefix('/').unwrap_or(tail);
        if !tail.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) {
            return None;
        }
        let width = tail
            .bytes()
            .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
            .count();
        let (tag, rest) = tail.split_at(width);
        if !closing
            && rest
                .chars()
                .next()
                .is_none_or(|ch| horizontal_space(ch) || ch == '>')
            && let Some(type1) = Type1Tag::from_tag(tag)
        {
            return Some(Self::Type1 {
                tag: type1,
                open_tag_start: content_start + 1,
            });
        }
        const BLOCK_TAGS: &str = "address article aside base basefont blockquote body caption center col \
            colgroup dd details dialog dir div dl dt fieldset figcaption figure footer form frame \
            frameset h1 h2 h3 h4 h5 h6 head header hr html iframe legend li link main menu menuitem nav \
            noframes ol optgroup option p param search section summary table tbody td tfoot th thead \
            title tr track ul";
        let block_tag =
            (rest.is_empty() || rest.starts_with([' ', '\t', '>']) || rest.starts_with("/>"))
                && BLOCK_TAGS
                    .split_ascii_whitespace()
                    .any(|name| tag.eq_ignore_ascii_case(name));
        (block_tag || (!paragraph && complete_html_tag(rest, closing))).then_some(Self::BlankLine)
    }
}

/// CommonMark 0.31.2 §4.6 condition 1: any `</pre>`, `</script>`, `</style>`,
/// or `</textarea>` end tag (case-insensitive, not required to match the opening
/// tag) closes a Type 1 HTML block.
fn find_type1_html_end_tag(content: &str) -> Option<(Range<usize>, Type1Tag)> {
    const CLOSERS: [(&[u8], Type1Tag); 4] = [
        (b"pre>", Type1Tag::Pre),
        (b"script>", Type1Tag::Script),
        (b"style>", Type1Tag::Style),
        (b"textarea>", Type1Tag::Textarea),
    ];
    let bytes = content.as_bytes();
    let mut index = 0;
    while let Some(rel) = bytes[index..].windows(2).position(|pair| pair == b"</") {
        let start = index + rel;
        let tag_start = start + 2;
        let tail = &bytes[tag_start..];
        for (closer, tag) in CLOSERS {
            if tail.len() >= closer.len() && tail[..closer.len()].eq_ignore_ascii_case(closer) {
                return Some((start..tag_start + closer.len(), tag));
            }
        }
        index = tag_start;
    }
    None
}

fn complete_html_tag(mut rest: &str, closing: bool) -> bool {
    loop {
        let trimmed = rest.trim_start_matches(horizontal_space);
        if let Some(tail) = trimmed.strip_prefix('>') {
            return blank(tail);
        }
        if closing {
            return false;
        }
        if let Some(tail) = trimmed.strip_prefix("/>") {
            return blank(tail);
        }
        if rest.len() == trimmed.len() {
            return false;
        }
        let Some(first) = trimmed.as_bytes().first() else {
            return false;
        };
        if !(first.is_ascii_alphabetic() || matches!(first, b'_' | b':')) {
            return false;
        }
        let width = trimmed
            .bytes()
            .take_while(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b':' | b'-')
            })
            .count();
        rest = &trimmed[width..];
        if let Some(value) = rest.trim_start_matches(horizontal_space).strip_prefix('=') {
            let value = value.trim_start_matches(horizontal_space);
            if let Some(quote @ ('\'' | '"')) = value.chars().next() {
                let Some((_, tail)) = value[1..].split_once(quote) else {
                    return false;
                };
                rest = tail;
            } else {
                let tail = value.trim_start_matches(|ch| {
                    !matches!(ch, '\'' | '"' | ' ' | '=' | '>' | '<' | '`')
                });
                if tail.len() == value.len() {
                    return false;
                }
                rest = tail;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_fences_take_one_forward_line_pass() {
        const MIXED: &str = concat!(
            "```text\n~~~\n:::mermaid\nignored\n:::\n```\n",
            "> ~~~text\n> :::\n>  ~~~\n",
            "> - ::::mermaid\n",
            ">   flowchart LR\n",
            ">   ~~~~~\n",
            ">   <!--\n",
            ">   :::\n",
            ">   :::::\t\n",
        );

        for blocks in [1, 128, 1_024] {
            let source = MIXED.repeat(blocks);
            let mut projection = Projection::new(&source);
            projection.run();
            assert_eq!(projection.lines_scanned, MIXED.lines().count() * blocks);
            assert_eq!(projection.finish().text.len(), source.len());

            let document = super::super::scan(&source, None, None).expect("scan");
            assert_eq!(document.charts.len(), blocks);
            assert!(
                document
                    .charts
                    .iter()
                    .all(|chart| { chart.definition() == "flowchart LR\n~~~~~\n<!--\n:::\n" })
            );
        }
    }

    #[test]
    fn type1_html_blocks_close_case_insensitively_before_mermaid_fences() {
        for (open, close) in [
            ("<pre>", "</PRE>"),
            ("<PRE>", "</PrE>"),
            ("<style>", "</STYLE>"),
            ("<script>", "</SCRIPT>"),
            ("<textarea>", "</TEXTAREA>"),
            // CommonMark 0.31.2 §4.6 condition 1: any Type 1 end tag closes the block.
            ("<pre>", "</STYLE>"),
            ("<textarea>", "</PRE>"),
        ] {
            let source = format!(
                "{open}\n:::mermaid\nflowchart TD\nIGNORED-->NO\n:::\n{close}\n\n:::mermaid\nflowchart LR\nA-->B\n:::\n\n```mermaid\nflowchart TD\nC-->D\n```\n"
            );
            let projected = project(&source).text;
            assert_eq!(projected.len(), source.len());

            let document = super::super::scan(&source, None, None).expect("scan");
            assert_eq!(
                document.charts.len(),
                2,
                "failed for {open}..{close}; projected:\n{projected}"
            );
            assert_eq!(document.charts[0].definition(), "flowchart LR\nA-->B\n");
            assert_eq!(document.charts[1].definition(), "flowchart TD\nC-->D\n");
        }
    }

    #[test]
    fn type1_html_blocks_close_on_same_line_and_inside_blockquotes_with_uppercase_end_tag() {
        for line in [
            "<PRE>inline</PRE>",
            "<style>body{}</STYLE>",
            "<script>x</SCRIPT>",
            "<textarea>text</TEXTAREA>",
            "<pre><span>nested</span></PRE>",
            "<STYLE>inline</TEXTAREA>",
        ] {
            let source = format!("{line}\n:::mermaid\nflowchart LR\nA-->B\n:::\n");
            assert_eq!(project(&source).text.len(), source.len());
            let document = super::super::scan(&source, None, None).expect("scan");
            assert_eq!(
                document.charts.len(),
                1,
                "same-line Type 1 HTML block {line:?} swallowed following :::mermaid fence"
            );
            assert_eq!(document.charts[0].definition(), "flowchart LR\nA-->B\n");
        }

        let quoted = "> <TEXTAREA>\n> :::mermaid\n> ignored\n> :::\n> </PRE>\n>\n> :::mermaid\n> flowchart LR\n> Q-->R\n> :::\n";
        assert_eq!(project(quoted).text.len(), quoted.len());
        let document = super::super::scan(quoted, None, None).expect("scan");
        assert_eq!(document.charts.len(), 1);
        assert_eq!(document.charts[0].definition(), "flowchart LR\nQ-->R\n");

        let lowercase = "<pre>\nbody\n</pre>\n\n```mermaid\nflowchart LR\nA-->B\n```\n";
        assert!(matches!(project(lowercase).text, Cow::Borrowed(_)));
    }
}
