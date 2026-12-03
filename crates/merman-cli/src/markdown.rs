use crate::cli::RenderFormat;
use crate::error::CliError;
use crate::io::{is_native_markdown_path, lexical_absolute};
use std::borrow::Cow;
use std::ffi::OsStr;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};

mod native;
mod strict;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MarkdownFenceLocation {
    pub(crate) line: usize,
    pub(crate) column: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct MarkdownChart<'source> {
    source_span: Range<usize>,
    #[cfg(test)]
    definition_span: Option<Range<usize>>,
    definition: Cow<'source, str>,
    location: MarkdownFenceLocation,
    separator: MarkdownSeparator<'source>,
}

#[derive(Debug, Clone, Copy, Default)]
struct MarkdownSeparator<'source> {
    line_ending: &'source str,
    prefix: &'source str,
}

impl<'source> MarkdownChart<'source> {
    fn new(
        source: &'source str,
        source_span: Range<usize>,
        definition_span: Range<usize>,
        location: MarkdownFenceLocation,
    ) -> Self {
        debug_assert!(source_span.start <= definition_span.start);
        debug_assert!(definition_span.end <= source_span.end);
        Self {
            source_span,
            definition: Cow::Borrowed(&source[definition_span.clone()]),
            #[cfg(test)]
            definition_span: Some(definition_span),
            location,
            separator: MarkdownSeparator::default(),
        }
    }

    pub(crate) fn source_span(&self) -> Range<usize> {
        self.source_span.clone()
    }

    #[cfg(test)]
    fn definition_span(&self) -> Range<usize> {
        self.definition_span
            .clone()
            .expect("strict scanner definitions have a contiguous span")
    }

    pub(crate) fn definition(&self) -> &str {
        &self.definition
    }

    pub(crate) fn location(&self) -> MarkdownFenceLocation {
        self.location
    }
}

#[derive(Debug, Clone)]
pub(crate) struct MarkdownImage {
    pub(crate) url: String,
    pub(crate) title: Option<String>,
    pub(crate) alt: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MarkdownChartLimitExceeded {
    pub(crate) observed: u64,
    pub(crate) max: u64,
    pub(crate) location: MarkdownFenceLocation,
}

#[cfg(test)]
fn scan_native(source: &str) -> Vec<MarkdownChart<'_>> {
    scan_native_limited(source, None).expect("an unbounded scan cannot exceed its chart limit")
}

#[cfg(test)]
pub(crate) fn scan_native_limited(
    source: &str,
    max_charts: Option<u64>,
) -> Result<Vec<MarkdownChart<'_>>, MarkdownChartLimitExceeded> {
    Ok(scan_native_document(source, max_charts, None)?.charts)
}

pub(crate) fn scan_native_document<'source>(
    source: &'source str,
    max_charts: Option<u64>,
    relocation: Option<&'source MarkdownLinkRelocation>,
) -> Result<ScannedMarkdown<'source>, MarkdownChartLimitExceeded> {
    native::scan(source, max_charts, relocation)
}

pub(crate) fn scan_mmdc_11_16_0_limited(
    source: &str,
    max_charts: Option<u64>,
) -> Result<Vec<MarkdownChart<'_>>, MarkdownChartLimitExceeded> {
    strict::scan(source, max_charts)
}

fn admit_chart(
    current_count: usize,
    max_charts: Option<u64>,
    location: MarkdownFenceLocation,
) -> Result<(), MarkdownChartLimitExceeded> {
    let observed = u64::try_from(current_count)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    if let Some(max) = max_charts
        && observed > max
    {
        return Err(MarkdownChartLimitExceeded {
            observed,
            max,
            location,
        });
    }
    Ok(())
}

pub(super) fn trim_line_ending(line: &str) -> &str {
    line.strip_suffix('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .unwrap_or_else(|| line.strip_suffix('\r').unwrap_or(line))
}

pub(super) fn next_line_end(source: &str, start: usize) -> usize {
    let bytes = source.as_bytes();
    let mut index = start;
    while index < bytes.len() {
        match bytes[index] {
            b'\n' => return index + 1,
            b'\r' if bytes.get(index + 1) == Some(&b'\n') => return index + 2,
            b'\r' => return index + 1,
            _ => index += 1,
        }
    }
    source.len()
}

#[derive(Debug)]
pub(crate) struct MarkdownLinkRelocation {
    directory_prefix: String,
    document_path: String,
}

impl MarkdownLinkRelocation {
    pub(crate) fn between(
        source: &Path,
        destination: &Path,
        cwd: &Path,
    ) -> Result<Option<Self>, CliError> {
        let source_dir = lexical_absolute(source.parent().unwrap_or(Path::new(".")), cwd);
        let destination_dir = lexical_absolute(destination.parent().unwrap_or(Path::new(".")), cwd);
        if source_dir == destination_dir {
            return Ok(None);
        }
        let directory_prefix = match relative_path(&destination_dir, &source_dir) {
            Some(relative) => format!("{}/", path_to_markdown_url(&relative)),
            None => url::Url::from_directory_path(source_dir)
                .map(|url| {
                    url.as_str()
                        .replace('(', "%28")
                        .replace(')', "%29")
                        .replace('&', "%26")
                })
                .map_err(|()| {
                    CliError::InvalidOutput(
                        "cannot express Markdown link base as a file URL".into(),
                    )
                })?,
        };
        let file_name = source.file_name().expect("Markdown input has a file name");
        let document_path = format!(
            "{directory_prefix}{}",
            path_to_markdown_url(file_name.as_ref())
        );
        Ok(Some(Self {
            directory_prefix,
            document_path,
        }))
    }
}

#[derive(Debug)]
struct LinkEdit<'source> {
    span: Range<usize>,
    replacement: &'source str,
}

#[derive(Debug, Default)]
pub(crate) struct ScannedMarkdown<'source> {
    pub(crate) charts: Vec<MarkdownChart<'source>>,
    links: Vec<LinkEdit<'source>>,
}

impl<'source> ScannedMarkdown<'source> {
    pub(crate) fn without_link_edits(charts: Vec<MarkdownChart<'source>>) -> Self {
        Self {
            charts,
            links: Vec::new(),
        }
    }

    pub(crate) fn rewritten_len(
        &self,
        source: &str,
        images: &[MarkdownImage],
    ) -> Result<usize, CliError> {
        if self.charts.len() != images.len() {
            return Err(CliError::InvalidOutput(format!(
                "Markdown rewrite expected {} images for {} charts",
                images.len(),
                self.charts.len()
            )));
        }
        let overflow = || CliError::InvalidOutput("rewritten Markdown size overflow".to_string());
        let removed = self
            .charts
            .iter()
            .map(|chart| chart.source_span.len())
            .chain(self.links.iter().map(|link| link.span.len()))
            .try_fold(0_usize, usize::checked_add)
            .ok_or_else(overflow)?;
        let retained = source
            .len()
            .checked_sub(removed)
            .ok_or_else(|| CliError::InvalidOutput("invalid Markdown rewrite spans".to_string()))?;
        let with_links = self.links.iter().try_fold(retained, |total, link| {
            total
                .checked_add(link.replacement.len())
                .ok_or_else(overflow)
        })?;
        self.charts
            .iter()
            .zip(images)
            .try_fold(with_links, |total, (chart, image)| {
                total
                    .checked_add(markdown_image_len(image)?)
                    .and_then(|total| total.checked_add(chart.separator.line_ending.len()))
                    .and_then(|total| total.checked_add(chart.separator.prefix.len()))
                    .ok_or_else(overflow)
            })
    }

    pub(crate) fn rewrite(
        &self,
        source: &str,
        images: &[MarkdownImage],
        capacity: usize,
    ) -> String {
        let mut out = String::with_capacity(capacity);
        let mut last = 0;
        let mut links = self.links.iter().peekable();
        for (chart, image) in self.charts.iter().zip(images) {
            let span = chart.source_span();
            while links.peek().is_some_and(|link| link.span.end <= span.start) {
                let link = links.next().expect("peeked link edit");
                out.push_str(&source[last..link.span.start]);
                out.push_str(link.replacement);
                last = link.span.end;
            }
            out.push_str(&source[last..span.start]);
            out.push_str(&markdown_image(image));
            out.push_str(chart.separator.line_ending);
            out.push_str(chart.separator.prefix);
            last = span.end;
        }
        for link in links {
            out.push_str(&source[last..link.span.start]);
            out.push_str(link.replacement);
            last = link.span.end;
        }
        out.push_str(&source[last..]);
        debug_assert_eq!(out.len(), capacity);
        out
    }
}

#[cfg(test)]
pub(crate) fn numbered_output_path(
    output_template: &Path,
    index: usize,
    format: RenderFormat,
    artefacts: Option<&Path>,
) -> PathBuf {
    NumberedOutputNamespace::new(output_template, format, artefacts).path(index)
}

pub(crate) fn native_manifest_path(output_root: &Path) -> PathBuf {
    output_root.join(".merman-manifest.json")
}

pub(crate) fn strict_manifest_path(output_template: &Path) -> Result<PathBuf, CliError> {
    let file_name = output_template.file_name().ok_or_else(|| {
        CliError::InvalidOutput(format!(
            "Markdown output template {} must name a file",
            crate::error::safe_path(output_template)
        ))
    })?;
    let mut manifest_name = file_name.to_os_string();
    manifest_name.push(".merman-manifest.json");
    Ok(output_template
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(manifest_name))
}

#[derive(Debug, Clone)]
pub(crate) struct NumberedOutputNamespace {
    directory: PathBuf,
    stem: String,
    extension: String,
}

impl NumberedOutputNamespace {
    pub(crate) fn new(
        output_template: &Path,
        format: RenderFormat,
        artefacts: Option<&Path>,
    ) -> Self {
        let original_ext = output_template
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_else(|| format.extension());
        let extension = if is_native_markdown_path(output_template) {
            format.extension()
        } else {
            original_ext
        }
        .to_string();
        let stem = output_template
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("out")
            .to_string();
        let directory = artefacts
            .map(Path::to_path_buf)
            .or_else(|| output_template.parent().map(Path::to_path_buf))
            .unwrap_or_default();

        Self {
            directory,
            stem,
            extension,
        }
    }

    pub(crate) fn directory(&self) -> &Path {
        &self.directory
    }

    pub(crate) fn stem(&self) -> &str {
        &self.stem
    }

    pub(crate) fn extension(&self) -> &str {
        &self.extension
    }

    pub(crate) fn path(&self, index: usize) -> PathBuf {
        self.directory
            .join(format!("{}-{index}.{}", self.stem, self.extension))
    }

    pub(crate) fn contains_file_name(&self, file_name: &std::ffi::OsStr) -> bool {
        let Some(file_name) = file_name.to_str() else {
            return false;
        };
        let prefix = format!("{}-", self.stem);
        let suffix = format!(".{}", self.extension);
        let Some(index) = file_name
            .strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix(&suffix))
        else {
            return false;
        };
        !index.is_empty()
            && !index.starts_with('0')
            && index.bytes().all(|byte| byte.is_ascii_digit())
    }
}

pub(crate) fn relative_markdown_url(markdown_output: &Path, image_output: &Path) -> String {
    let base_dir = markdown_output.parent().unwrap_or_else(|| Path::new("."));
    let relative =
        relative_path(base_dir, image_output).unwrap_or_else(|| image_output.to_path_buf());
    format!("./{}", path_to_markdown_url(&relative))
}

fn markdown_image(image: &MarkdownImage) -> String {
    let alt = escape_alt(&image.alt);
    match image.title.as_deref() {
        Some(title) => format!("![{}]({} \"{}\")", alt, image.url, escape_title(title)),
        None => format!("![{}]({})", alt, image.url),
    }
}

fn markdown_image_len(image: &MarkdownImage) -> Result<usize, CliError> {
    let alt = escaped_markdown_len(&image.alt, |ch| matches!(ch, '[' | ']' | '\\'))?;
    let mut len = 2_usize
        .checked_add(alt)
        .and_then(|len| len.checked_add(2))
        .and_then(|len| len.checked_add(image.url.len()))
        .ok_or_else(|| CliError::InvalidOutput("rewritten Markdown size overflow".to_string()))?;
    if let Some(title) = image.title.as_deref() {
        let title = escaped_markdown_len(title, |ch| matches!(ch, '"' | '\\'))?;
        len = len
            .checked_add(2)
            .and_then(|len| len.checked_add(title))
            .and_then(|len| len.checked_add(1))
            .ok_or_else(|| {
                CliError::InvalidOutput("rewritten Markdown size overflow".to_string())
            })?;
    }
    len.checked_add(1)
        .ok_or_else(|| CliError::InvalidOutput("rewritten Markdown size overflow".to_string()))
}

fn escaped_markdown_len(
    value: &str,
    must_escape: impl Fn(char) -> bool,
) -> Result<usize, CliError> {
    value.chars().try_fold(0_usize, |len, ch| {
        len.checked_add(ch.len_utf8())
            .and_then(|len| len.checked_add(usize::from(must_escape(ch))))
            .ok_or_else(|| CliError::InvalidOutput("rewritten Markdown size overflow".to_string()))
    })
}

fn escape_alt(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, '[' | ']' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn escape_title(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, '"' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn relative_path(base: &Path, target: &Path) -> Option<PathBuf> {
    if base.has_root() != target.has_root() || path_prefix(base) != path_prefix(target) {
        return None;
    }

    let base = normalized_components(base);
    let target = normalized_components(target);
    let common_len = base
        .iter()
        .zip(target.iter())
        .take_while(|(left, right)| left == right)
        .count();

    let mut out = PathBuf::new();
    for _ in common_len..base.len() {
        out.push("..");
    }
    for component in &target[common_len..] {
        out.push(component);
    }

    if out.as_os_str().is_empty() {
        Some(PathBuf::from("."))
    } else {
        Some(out)
    }
}

fn path_prefix(path: &Path) -> Option<std::path::Prefix<'_>> {
    match path.components().next() {
        Some(Component::Prefix(prefix)) => Some(prefix.kind()),
        _ => None,
    }
}

fn normalized_components(path: &Path) -> Vec<&OsStr> {
    path.components()
        .filter_map(|component| match component {
            Component::ParentDir | Component::Normal(_) => Some(component.as_os_str()),
            _ => None,
        })
        .collect()
}

fn path_to_markdown_url(path: &Path) -> String {
    let mut url = String::new();
    let mut separate = false;
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => push_encoded_url(
                &mut url,
                prefix
                    .as_os_str()
                    .to_string_lossy()
                    .replace('\\', "/")
                    .as_bytes(),
            ),
            Component::RootDir => url.push('/'),
            _ => {
                if separate {
                    url.push('/');
                }
                #[cfg(unix)]
                {
                    use std::os::unix::ffi::OsStrExt as _;
                    push_encoded_url(&mut url, component.as_os_str().as_bytes());
                }
                #[cfg(not(unix))]
                push_encoded_url(&mut url, component.as_os_str().to_string_lossy().as_bytes());
                separate = true;
            }
        }
    }
    url
}

fn push_encoded_url(out: &mut String, value: &[u8]) {
    for &byte in value {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'.' | b'-' | b'_' | b'~' => {
                out.push(byte as char)
            }
            _ => {
                use std::fmt::Write as _;
                write!(out, "%{byte:02X}").expect("writing to a String should not fail");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_backtick_and_colon_mermaid_blocks() {
        let source = "before\n```Mermaid title=Main\nflowchart LR\nA-->B\n```\n~~~ mermaid\nsequenceDiagram\nA->>B: Hi\n~~~\n:::MERMAID extra info\npie title Work\n:::\n```mermaidx\nignored\n```\nafter";
        let charts = scan_native(source);

        assert_eq!(charts.len(), 3);
        assert!(charts[0].definition().contains("flowchart LR"));
        assert!(charts[1].definition().contains("sequenceDiagram"));
        assert!(charts[2].definition().contains("pie title Work"));
    }

    #[test]
    fn ignores_mermaid_looking_content_inside_another_fence() {
        let source = "````text\n```mermaid\nflowchart LR\nIgnored-->Fence\n```\n````\n\n```mermaid\nflowchart LR\nRendered-->Diagram\n```\n";
        let charts = scan_native(source);

        assert_eq!(charts.len(), 1);
        assert!(charts[0].definition().contains("Rendered-->Diagram"));
        assert!(!charts[0].definition().contains("Ignored-->Fence"));
    }

    #[test]
    fn preserves_commonmark_fence_boundaries_and_line_endings() {
        let source = concat!(
            "    ```mermaid\n",
            "flowchart LR\n",
            "    ```\n",
            "\t```mermaid\n",
            "flowchart LR\n",
            "```\n",
            "```mermaidx\n",
            "flowchart LR\n",
            "```\n",
            "   ```` mermaid\n",
            "flowchart TD\n",
            "A-->B\n",
            "``````\n",
            "~~~mermaid\r",
            "sequenceDiagram\r",
            "A->>B: Hi\r",
            "~~~~\r",
        );
        let charts = scan_native(source);

        assert_eq!(charts.len(), 2);
        assert_eq!(charts[0].definition(), "flowchart TD\nA-->B\n");
        assert_eq!(
            charts[1].definition(),
            "sequenceDiagram\rA->>B: Hi\r",
            "bare CR line endings must be retained in the rendered definition"
        );
    }

    #[test]
    fn native_dialect_retains_an_unclosed_mermaid_fence() {
        let source = "before\n~~~mermaid\nflowchart LR\nA-->B\n";
        let charts = scan_native(source);

        assert_eq!(charts.len(), 1);
        assert_eq!(charts[0].source_span().start, "before\n".len());
        assert_eq!(charts[0].source_span().end, source.len());
        assert_eq!(charts[0].definition(), "flowchart LR\nA-->B\n");
    }

    #[test]
    fn replaces_charts_with_escaped_markdown_images() {
        let source = "```mermaid\nflowchart LR\nA-->B\n```";
        let images = [MarkdownImage {
            url: "./out-1.svg".to_string(),
            title: Some(r#"a "title""#.to_string()),
            alt: r"diagram [一]".to_string(),
        }];
        let document = scan_native_document(source, None, None).unwrap();
        let expected = r#"![diagram \[一\]](./out-1.svg "a \"title\"")"#;
        let capacity = document.rewritten_len(source, &images).unwrap();

        assert_eq!(capacity, expected.len());
        assert_eq!(document.rewrite(source, &images, capacity), expected);
    }

    #[test]
    fn rewriting_preserves_the_closing_fence_line_ending() {
        for source in [
            "```mermaid\nflowchart LR\nA-->B\n```\nafter\n",
            "```mermaid\r\nflowchart LR\r\nA-->B\r\n```\r\nafter\r\n",
        ] {
            let document = scan_native_document(source, None, None).unwrap();
            let images = [MarkdownImage {
                url: "./out.svg".to_string(),
                title: None,
                alt: "diagram".to_string(),
            }];
            let capacity = document.rewritten_len(source, &images).unwrap();
            let rewritten = document.rewrite(source, &images, capacity);

            assert!(
                rewritten.contains("![diagram](./out.svg)\nafter")
                    || rewritten.contains("![diagram](./out.svg)\r\nafter"),
                "closing line ending must remain after replacement: {rewritten:?}"
            );
        }
    }

    #[test]
    fn scanners_report_the_rejected_fence_location_at_limit_plus_one() {
        let native = "标题\n  ```Mermaid\nflowchart LR\nA-->B\n```\n";
        let native_error = scan_native_limited(native, Some(0)).expect_err("limit");
        assert_eq!(
            native_error.location,
            MarkdownFenceLocation { line: 2, column: 3 }
        );

        let strict = concat!("```mermaid\nA\n```\n", "\u{2028}\t```mermaid\nB\n```\n",);
        let strict_error = scan_mmdc_11_16_0_limited(strict, Some(1)).expect_err("limit");
        assert_eq!(strict_error.observed, 2);
        assert_eq!(
            strict_error.location,
            MarkdownFenceLocation { line: 5, column: 2 }
        );
    }

    #[test]
    fn rewrite_rejects_a_partial_image_set() {
        let source = "```mermaid\nflowchart LR\nA-->B\n```\n";
        let document = scan_native_document(source, None, None).unwrap();

        let error = document
            .rewritten_len(source, &[])
            .expect_err("image mismatch");

        assert!(error.to_string().contains("0 images for 1 charts"));
    }

    #[test]
    fn markdown_output_uses_render_format_extension_for_numbered_artefacts() {
        let out = numbered_output_path(Path::new("docs/out.md"), 2, RenderFormat::Svg, None);

        assert_eq!(out, PathBuf::from("docs/out-2.svg"));
    }

    #[test]
    fn markdown_urls_percent_encode_link_destination_delimiters() {
        assert_eq!(
            path_to_markdown_url(Path::new("images/out (final) \"copy\".svg")),
            "images/out%20%28final%29%20%22copy%22.svg"
        );
        assert_eq!(
            path_to_markdown_url(Path::new("images/100% ready #1?.svg")),
            "images/100%25%20ready%20%231%3F.svg"
        );
        assert_eq!(
            path_to_markdown_url(Path::new("images/流程.svg")),
            "images/%E6%B5%81%E7%A8%8B.svg"
        );
    }

    #[cfg(unix)]
    #[test]
    fn markdown_urls_encode_literal_backslashes_in_unix_components() {
        assert_eq!(
            path_to_markdown_url(Path::new(r"../guide\images/figure\1.svg")),
            "../guide%5Cimages/figure%5C1.svg"
        );
    }

    #[cfg(unix)]
    #[test]
    fn relocated_markdown_links_encode_raw_non_utf8_components() {
        use std::os::unix::ffi::OsStrExt as _;

        let source = Path::new(OsStr::from_bytes(b"docs-\x80/source-\xff.md"));
        let relocation = MarkdownLinkRelocation::between(
            source,
            Path::new("output/guide.md"),
            Path::new("/work"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(relocation.directory_prefix, "../docs-%80/");
        assert_eq!(relocation.document_path, "../docs-%80/source-%FF.md");
    }
}
