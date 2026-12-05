//! Shared output settings and bounded diagram ID normalization.

use crate::{Error, Result, environment::RenderSession};
use merman_model::OperationPhase;

#[derive(Debug, Clone)]
pub struct SvgRenderOptions {
    /// Adds extra space around the computed viewBox.
    pub viewbox_padding: f64,
    /// Optional diagram id used for Mermaid-like marker ids and scoped styles.
    ///
    /// Callers embedding multiple SVGs in one host document must provide ids that remain unique
    /// after Merman normalizes them for XML and CSS.
    pub diagram_id: Option<String>,
}

impl Default for SvgRenderOptions {
    fn default() -> Self {
        Self {
            viewbox_padding: 8.0,
            diagram_id: None,
        }
    }
}

const SVG_DIAGRAM_ID_SCAN_CHECKPOINT_BYTES: usize = 4 * 1024;

#[derive(Clone, Copy)]
struct SvgDiagramIdSanitizationPlan<'a> {
    trimmed: &'a str,
    output_bytes: usize,
    uses_fallback: bool,
}

fn checkpoint_svg_diagram_id_scan(
    session: &RenderSession,
    next_checkpoint: &mut usize,
    scanned_bytes: usize,
) -> Result<()> {
    if scanned_bytes < *next_checkpoint {
        return Ok(());
    }
    session.checkpoint(OperationPhase::Emit)?;
    *next_checkpoint = scanned_bytes
        .checked_add(SVG_DIAGRAM_ID_SCAN_CHECKPOINT_BYTES)
        .ok_or_else(|| {
            Error::from(session.work_meter().terminate_svg_byte_count_overflow(
                crate::resources::ResourceLimitPhase::SvgOutput,
                OperationPhase::Emit,
            ))
        })?;
    Ok(())
}

fn controlled_trim_svg_diagram_id<'a>(raw: &'a str, session: &RenderSession) -> Result<&'a str> {
    let mut first = None;
    let mut end = 0usize;
    let mut next_checkpoint = 0usize;
    for (offset, ch) in raw.char_indices() {
        checkpoint_svg_diagram_id_scan(session, &mut next_checkpoint, offset)?;
        if !ch.is_whitespace() {
            first.get_or_insert(offset);
            end = offset + ch.len_utf8();
        }
    }
    session.checkpoint(OperationPhase::Emit)?;
    Ok(first.map_or("", |first| &raw[first..end]))
}

fn plan_svg_diagram_id_sanitization<'a>(
    raw: &'a str,
    session: &RenderSession,
) -> Result<SvgDiagramIdSanitizationPlan<'a>> {
    let trimmed = controlled_trim_svg_diagram_id(raw, session)?;
    if trimmed.is_empty() {
        return Ok(SvgDiagramIdSanitizationPlan {
            trimmed,
            output_bytes: "m-untitled".len(),
            uses_fallback: true,
        });
    }

    let sanitize_char = |ch: char| {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
            ch
        } else {
            '-'
        }
    };
    let mut chars = trimmed.char_indices();
    let (_, first_raw) = chars.next().expect("non-empty trimmed diagram id");
    let first = sanitize_char(first_raw);
    let mut output_bytes = 0usize;
    let mut first_output = None;
    let mut previous_was_dash = false;
    let mut append = |ch: char| -> Result<()> {
        if ch == '-' && previous_was_dash {
            return Ok(());
        }
        previous_was_dash = ch == '-';
        first_output.get_or_insert(ch);
        output_bytes = output_bytes.checked_add(1).ok_or_else(|| {
            Error::from(session.work_meter().terminate_svg_byte_count_overflow(
                crate::resources::ResourceLimitPhase::SvgOutput,
                OperationPhase::Emit,
            ))
        })?;
        Ok(())
    };

    if !first.is_ascii_alphabetic() {
        append('m')?;
        if first != '-' {
            append('-')?;
        }
    }
    append(first)?;

    let mut next_checkpoint = SVG_DIAGRAM_ID_SCAN_CHECKPOINT_BYTES;
    for (offset, ch) in chars {
        checkpoint_svg_diagram_id_scan(session, &mut next_checkpoint, offset)?;
        append(sanitize_char(ch))?;
    }
    if previous_was_dash {
        output_bytes -= 1;
    }
    let uses_fallback = output_bytes == 0 || (output_bytes == 1 && first_output == Some('m'));
    if uses_fallback {
        output_bytes = "m-untitled".len();
    }
    session.checkpoint(OperationPhase::Emit)?;
    Ok(SvgDiagramIdSanitizationPlan {
        trimmed,
        output_bytes,
        uses_fallback,
    })
}

fn materialize_svg_diagram_id(
    plan: SvgDiagramIdSanitizationPlan<'_>,
    session: &RenderSession,
) -> Result<String> {
    if session
        .resource_policy()
        .value(crate::resources::ResourceLimitId::MaxSvgBytes)
        .is_some()
    {
        session.work_meter().preflight_svg_byte_count(
            plan.output_bytes,
            crate::resources::ResourceLimitPhase::SvgOutput,
            OperationPhase::Emit,
        )?;
    }
    let mut output = String::new();
    output
        .try_reserve_exact(plan.output_bytes)
        .map_err(|error| Error::InvalidModel {
            message: format!("failed to allocate normalized SVG diagram id: {error}"),
        })?;
    if plan.uses_fallback {
        output.push_str("m-untitled");
        return Ok(output);
    }

    let sanitize_char = |ch: char| {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
            ch
        } else {
            '-'
        }
    };
    let mut chars = plan.trimmed.char_indices();
    let (_, first_raw) = chars.next().expect("non-fallback diagram id is non-empty");
    let first = sanitize_char(first_raw);
    let mut previous_was_dash = false;
    let push = |ch: char, output: &mut String, previous_was_dash: &mut bool| {
        if ch == '-' && *previous_was_dash {
            return;
        }
        *previous_was_dash = ch == '-';
        output.push(ch);
    };

    if !first.is_ascii_alphabetic() {
        output.push('m');
        if first != '-' {
            output.push('-');
            previous_was_dash = true;
        }
    }
    push(first, &mut output, &mut previous_was_dash);
    let mut next_checkpoint = SVG_DIAGRAM_ID_SCAN_CHECKPOINT_BYTES;
    for (offset, ch) in chars {
        checkpoint_svg_diagram_id_scan(session, &mut next_checkpoint, offset)?;
        push(sanitize_char(ch), &mut output, &mut previous_was_dash);
    }
    while output.ends_with('-') {
        output.pop();
    }
    session.checkpoint(OperationPhase::Emit)?;
    if output.len() != plan.output_bytes {
        return Err(Error::InvalidModel {
            message: format!(
                "SVG diagram id byte projection drifted: projected {} bytes but materialized {}",
                plan.output_bytes,
                output.len()
            ),
        });
    }
    Ok(output)
}

pub(crate) fn normalize_svg_render_options(
    request: &SvgRenderOptions,
    session: &RenderSession,
) -> Result<SvgRenderOptions> {
    let diagram_id = request
        .diagram_id
        .as_deref()
        .map(|raw| plan_svg_diagram_id_sanitization(raw, session))
        .transpose()?
        .map(|plan| materialize_svg_diagram_id(plan, session))
        .transpose()?;
    Ok(SvgRenderOptions {
        viewbox_padding: request.viewbox_padding,
        diagram_id,
    })
}
