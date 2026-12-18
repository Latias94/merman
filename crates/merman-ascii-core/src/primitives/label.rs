use super::Glyphs;
use crate::{
    AsciiError, AsciiRenderOptions, Result,
    resource::ResourceContext,
    safe_text::{SafeTextLine, grapheme_display_width, terminal_line_display_width},
};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Alignment {
    #[default]
    Left,
    Center,
    Right,
}
impl Alignment {
    pub fn offset(self, cols: usize, used: usize) -> usize {
        let spare = cols.saturating_sub(used);
        match self {
            Self::Left => 0,
            Self::Center => spare / 2,
            Self::Right => spare,
        }
    }
}

pub fn width(text: &str, options: &AsciiRenderOptions) -> usize {
    terminal_line_display_width(text, options.terminal_width_profile)
}

pub fn truncate(
    raw: &str,
    cols: usize,
    options: &AsciiRenderOptions,
    resources: &ResourceContext,
) -> Result<String> {
    if cols == 0 {
        return Ok(String::new());
    }
    let profile = options.terminal_width_profile;
    let safe = SafeTextLine::try_from_raw(raw, profile, resources)?;
    if safe.width() <= cols {
        return Ok(safe.as_str().to_owned());
    }
    let marker = Glyphs::new(options).ellipsis;
    let marker = if cols < width(marker, options) {
        &marker[..cols]
    } else {
        marker
    };
    let mut remaining = cols - width(marker, options);
    let mut result = String::new();
    for cluster in safe.as_str().graphemes(true) {
        let Some(next) = remaining.checked_sub(grapheme_display_width(cluster, profile)) else {
            break;
        };
        result.push_str(cluster);
        remaining = next;
    }
    result.push_str(marker);
    Ok(result)
}

pub fn wrap(
    raw: &str,
    cols: usize,
    options: &AsciiRenderOptions,
    resources: &ResourceContext,
) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    visit_lines(raw, cols, options, resources, |line| {
        lines
            .try_reserve(1)
            .map_err(|_| AsciiError::allocation_failed("ascii_label"))?;
        lines.push(line.to_owned());
        Ok(())
    })?;
    Ok(lines)
}

pub(crate) fn visit_lines(
    raw: &str,
    cols: usize,
    options: &AsciiRenderOptions,
    resources: &ResourceContext,
    mut emit: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    if cols == 0 {
        return Err(AsciiError::InvalidOption {
            field: "cols",
            message: "must be positive",
        });
    }
    let profile = options.terminal_width_profile;
    for paragraph in raw.split('\n') {
        let safe = SafeTextLine::try_from_raw(paragraph, profile, resources)?;
        let text = safe.as_str();
        let mut start = 0;
        let mut used = 0;
        let mut boundary = None;
        let mut clusters = text.grapheme_indices(true);
        while let Some((index, cluster)) = clusters.next() {
            let mut cells = grapheme_display_width(cluster, profile);
            if cluster == "\\"
                && let Some(hex) = text[index..].strip_prefix("\\u{")
                && let Some(end) = hex.bytes().take(7).position(|byte| byte == b'}')
                && end > 0
                && hex.as_bytes()[..end].iter().all(u8::is_ascii_hexdigit)
                && end + 4 <= cols
            {
                cells = end + 4;
                clusters.nth(cells - 2);
            }
            if cells > cols {
                return Err(AsciiError::WidthOverflow {
                    max_width: cols,
                    actual_width: cells,
                    profile,
                });
            }
            while used + cells > cols {
                let (end, consumed) = boundary.take().unwrap_or((index, used));
                resources.charge_layout_work(1)?;
                emit(&text[start..end])?;
                start = end;
                used -= consumed;
            }
            used += cells;
            if cluster == " " {
                boundary = Some((index + 1, used));
            }
        }
        resources.charge_layout_work(1)?;
        emit(&text[start..])?;
    }
    Ok(())
}
