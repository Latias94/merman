use merman_ascii_core::{
    TerminalWidthProfile,
    safe_text::{
        grapheme_display_width, terminal_line_display_width,
        terminal_single_line_text_requires_normalization,
    },
};
use unicode_segmentation::UnicodeSegmentation;

#[track_caller]
pub fn assert_plain(text: &str) {
    let resources = merman_ascii_core::resource::ResourceContext::new(
        merman_ascii_core::AsciiResourcePolicy::unbounded(),
    );
    for line in text.split('\n') {
        assert!(
            !terminal_single_line_text_requires_normalization(line, &resources).unwrap()
                && !line.chars().any(char::is_control),
            "terminal controls in {line:?}"
        );
    }
}

#[track_caller]
pub fn assert_rectangular(text: &str, profile: TerminalWidthProfile, expected: usize) {
    assert_plain(text);
    for line in text.lines() {
        assert_eq!(
            terminal_line_display_width(line, profile),
            expected,
            "{line:?}"
        );
        for cluster in line.graphemes(true) {
            assert!(
                grapheme_display_width(cluster, profile) > 0 && !cluster.contains('\u{fffd}'),
                "broken grapheme {cluster:?}"
            );
        }
    }
}

#[track_caller]
pub fn assert_ascii(text: &str) {
    assert_plain(text);
    assert!(text.is_ascii(), "non-ASCII terminal text {text:?}");
}

#[track_caller]
pub fn assert_no_dump_noise(text: &str, authored: &str) {
    for token in ["bytes=", "sourceConfig", "accDescr"] {
        assert!(
            text.matches(token).count() <= authored.matches(token).count(),
            "unexpected {token} in {text:?}"
        );
    }
    for line in text.lines() {
        let heading = line.trim().trim_end_matches(':');
        if heading.eq_ignore_ascii_case("records") || heading.ends_with(" records") {
            assert!(
                authored.contains(heading),
                "unexpected records header {line:?}"
            );
        }
    }
}

#[track_caller]
pub fn assert_repeatable<T: AsRef<[u8]>>(mut render: impl FnMut() -> T) {
    let first = render();
    let second = render();
    assert_eq!(first.as_ref(), second.as_ref());
}

#[test]
fn terminal_contracts() {
    assert_ascii("hello\n");
    assert_rectangular("a界\n123", TerminalWidthProfile::Cjk, 3);
    assert_no_dump_noise("records\nbytes=3", "records bytes=3");
    assert_repeatable(|| "same");
    assert!(std::panic::catch_unwind(|| assert_plain("\x1b[31m")).is_err());
    assert!(std::panic::catch_unwind(|| assert_no_dump_noise("records:", "")).is_err());
    assert!(std::panic::catch_unwind(|| assert_ascii("─")).is_err());
    assert!(
        std::panic::catch_unwind(|| assert_rectangular("界 ", TerminalWidthProfile::Cjk, 2))
            .is_err()
    );
}
