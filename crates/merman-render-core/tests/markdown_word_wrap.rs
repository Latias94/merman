#![cfg(feature = "markdown-labels")]

use merman_render_core::text::inline_html::{
    MermaidMarkdownWordType::{Em, Normal, Strong},
    SvgTextEntityMode, markdown_word_line_plain_text_and_width_px,
};
use merman_render_core::text::{
    TextMeasurer, TextMetrics, TextStyle, WrapMode, mermaid_markdown_to_wrapped_word_lines,
    wrap_markdown_word_lines,
};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, RefCell};
use unicode_segmentation::UnicodeSegmentation;

struct CountingAllocator;

thread_local! {
    static ALLOCATED: Cell<Option<usize>> = const { Cell::new(None) };
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn record(bytes: usize) {
    let _ = ALLOCATED.try_with(|count| {
        if let Some(current) = count.get() {
            count.set(Some(current + bytes));
        }
    });
}

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            record(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) };
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let pointer = unsafe { System.realloc(pointer, layout, size) };
        if !pointer.is_null() {
            record(size);
        }
        pointer
    }
}

type Probe = (String, Option<String>, Option<String>);

struct WidthMeasurer<'a>(Option<&'a RefCell<Vec<Probe>>>);

impl TextMeasurer for WidthMeasurer<'_> {
    fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
        if let Some(probes) = self.0 {
            probes.borrow_mut().push((
                text.to_string(),
                style.font_weight.clone(),
                style.font_style.clone(),
            ));
        }
        TextMetrics {
            width: if self.0.is_some() {
                text.graphemes(true).count() as f64
            } else {
                text.len() as f64
            },
            height: 0.0,
            line_count: 1,
        }
    }
}

#[test]
fn markdown_long_words_keep_graphemes_entities_and_styles() {
    let probes = RefCell::new(Vec::new());
    let rows = mermaid_markdown_to_wrapped_word_lines(
        &WidthMeasurer(Some(&probes)),
        "**e\u{301}👩‍🚀XYZ** *QRS* T",
        &TextStyle::default(),
        Some(2.0),
        WrapMode::SvgLike,
    );
    assert_eq!(
        rows,
        [
            vec![("e\u{301}👩‍🚀".to_string(), Strong)],
            vec![("XY".to_string(), Strong)],
            vec![("Z".to_string(), Strong)],
            vec![("QR".to_string(), Em)],
            vec![("S".to_string(), Em)],
            vec![("T".to_string(), Normal)],
        ]
    );
    let probes = RefCell::new(Vec::new());
    let rows = wrap_markdown_word_lines(
        &WidthMeasurer(Some(&probes)),
        &[vec![("&amp;XYZ".to_string(), Strong)]],
        &TextStyle::default(),
        Some(2.0),
        WrapMode::SvgLike,
        true,
        SvgTextEntityMode::CreateTextSource,
    );
    assert_eq!(
        rows,
        ["&a", "mp", ";X", "YZ"].map(|word| vec![(word.to_string(), Strong)])
    );
    assert_eq!(
        probes.into_inner(),
        [
            "&XYZ", "&XYZ", "&", "&a", "&am", "mp;XYZ", "mp;XYZ", "m", "mp", "mp;", ";XYZ", ";XYZ",
            ";", ";X", ";XY", "YZ"
        ]
        .map(|probe| (
            probe.to_string(),
            Some("700".to_string()),
            Some("normal".to_string())
        ))
    );
}

#[test]
fn unspaced_markdown_word_has_linear_allocation_growth() {
    let measure = |count| {
        let parsed = [vec![("&amp;abcdefg".repeat(count), Normal)]];
        let style = TextStyle::default();
        ALLOCATED.set(Some(0));
        let rows = wrap_markdown_word_lines(
            &WidthMeasurer(None),
            &parsed,
            &style,
            Some(8.0),
            WrapMode::SvgLike,
            true,
            SvgTextEntityMode::CreateTextSource,
        );
        let allocated = ALLOCATED.replace(None).unwrap();
        assert_eq!(rows.len(), count);
        assert!(
            rows.iter()
                .all(|row| matches!(row.as_slice(), [(word, Normal)] if word == "&amp;abcdefg"))
        );
        assert!(
            allocated < parsed[0][0].0.len() * 64,
            "{allocated} bytes allocated"
        );
        allocated
    };
    let small = measure(512);
    let large = measure(2048);
    assert!(large < small * 5, "allocated {small} then {large} bytes");
}

#[test]
fn html_long_word_wrap_matches_standalone_decoding_and_probe_order() {
    let word = "&notin;&NotEqualTilde;👩‍🚀&#128;&#x80;&amp;&unknown;éXYZ";
    let style = TextStyle::default();
    let entity_mode = SvgTextEntityMode::CreateTextSource;
    let wrap_mode = WrapMode::HtmlLike;
    for limit in [1.0, 2.0, 3.0, 4.0, 8.0] {
        let expected_probes = RefCell::new(Vec::new());
        let reference = WidthMeasurer(Some(&expected_probes));
        let measure = |text: &str| {
            markdown_word_line_plain_text_and_width_px(
                &reference,
                &[(text.to_owned(), Strong)],
                &style,
                wrap_mode,
                entity_mode,
            )
            .1
        };
        let mut expected_rows = Vec::new();
        let mut tail = word;
        while !tail.is_empty() {
            if measure(tail) <= limit || measure(tail) <= limit {
                expected_rows.push(vec![(tail.to_owned(), Strong)]);
                break;
            }
            let mut boundaries = tail
                .grapheme_indices(true)
                .map(|(start, grapheme)| start + grapheme.len());
            let mut end = boundaries.next().unwrap();
            if measure(&tail[..end]) <= limit {
                for boundary in boundaries {
                    if measure(&tail[..boundary]) > limit {
                        break;
                    }
                    end = boundary;
                }
            }
            expected_rows.push(vec![(tail[..end].to_owned(), Strong)]);
            tail = &tail[end..];
        }

        let actual_probes = RefCell::new(Vec::new());
        let actual_rows = wrap_markdown_word_lines(
            &WidthMeasurer(Some(&actual_probes)),
            &[vec![(word.to_owned(), Strong)]],
            &style,
            Some(limit),
            wrap_mode,
            true,
            entity_mode,
        );
        assert_eq!(actual_rows, expected_rows, "width {limit}");
        assert_eq!(
            actual_probes.into_inner(),
            expected_probes.into_inner(),
            "width {limit}"
        );
    }
}

#[cfg(feature = "test-support")]
#[test]
fn html_long_word_wrap_indexes_source_bytes_once() {
    use merman_render_core::entities::html_word_entity_scan_bytes;

    for unit in ["plainé👩‍🚀", "&unknown;é", "&notin;&#128;&amp;é"] {
        for count in [512, 2048] {
            let word = unit.repeat(count);
            let parsed = [vec![(word, Normal)]];
            let before = html_word_entity_scan_bytes();
            let rows = wrap_markdown_word_lines(
                &WidthMeasurer(None),
                &parsed,
                &TextStyle::default(),
                Some(3.0),
                WrapMode::HtmlLike,
                true,
                SvgTextEntityMode::CreateTextSource,
            );
            let scanned = html_word_entity_scan_bytes() - before;
            assert!(rows.len() >= count);
            assert_eq!(scanned, parsed[0][0].0.len(), "source unit {unit:?}");
            assert_eq!(
                rows.into_iter()
                    .flatten()
                    .map(|(word, _)| word)
                    .collect::<String>(),
                parsed[0][0].0
            );
        }
    }
}
