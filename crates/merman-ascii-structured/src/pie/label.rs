use merman_ascii_core::{
    AsciiCharset, AsciiRenderOptions, Result,
    resource::{CheckedOutput, ResourceContext},
    safe_text::SafeTextLine,
};

pub(super) fn label(
    text: &str,
    options: &AsciiRenderOptions,
    resources: &ResourceContext,
) -> Result<SafeTextLine> {
    let safe = SafeTextLine::try_from_raw(text, options.terminal_width_profile, resources)?;
    if options.charset != AsciiCharset::Ascii || safe.as_str().is_ascii() {
        return Ok(safe);
    }
    let mut escaped = CheckedOutput::new(resources);
    for ch in safe.as_str().chars() {
        if ch.is_ascii() {
            escaped.push_char(ch)?
        } else {
            escaped.write_fmt(format_args!("{}", ch.escape_unicode()))?
        }
    }
    SafeTextLine::try_from_raw(&escaped.finish(), options.terminal_width_profile, resources)
}
