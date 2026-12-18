use merman_ascii_core::{
    AsciiCharset, Result, output::FamilyContext, reading::ReadingDoc, resource::CheckedOutput,
};

pub(super) fn finish(
    doc: ReadingDoc<'_>,
    family: FamilyContext<'_>,
    width: usize,
) -> Result<String> {
    let text = doc.finish()?;
    if family.policies.options.charset != AsciiCharset::Ascii || text.is_ascii() {
        return Ok(text);
    }
    let resources = family
        .execution
        .new_resource_context(merman_model::OperationPhase::Semantic);
    let mut ascii = family.reading(width)?;
    for line in text.lines() {
        let mut escaped = CheckedOutput::new(&resources);
        for ch in line.chars() {
            if ch.is_ascii() {
                escaped.push_char(ch)?;
            } else {
                escaped.write_fmt(format_args!("{}", ch.escape_unicode()))?;
            }
        }
        ascii.line(&escaped.finish())?;
    }
    ascii.finish()
}
