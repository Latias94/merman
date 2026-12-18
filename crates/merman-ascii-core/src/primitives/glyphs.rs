use super::label::{truncate, width};
use crate::{
    AsciiCharset, AsciiRenderOptions, Result,
    resource::{CheckedOutput, ResourceContext},
};

#[derive(Clone, Copy, Debug)]
pub struct Glyphs {
    pub sharp: [char; 4],
    pub rounded: [char; 4],
    pub horizontal: char,
    pub vertical: char,
    pub tees: [char; 4],
    pub cross: char,
    pub arrows: [char; 4],
    pub solid_arrow: &'static str,
    pub dashed_arrow: &'static str,
    pub bullet: char,
    pub markers: [char; 5],
    pub horizontal_blocks: [char; 8],
    pub vertical_blocks: [char; 8],
    pub shade: char,
    pub separator: &'static str,
    pub ellipsis: &'static str,
}

impl Glyphs {
    pub fn new(options: &AsciiRenderOptions) -> Self {
        if options.structural_charset() == AsciiCharset::Ascii {
            Self {
                sharp: ['+'; 4],
                rounded: ['+'; 4],
                horizontal: '-',
                vertical: '|',
                tees: ['+'; 4],
                cross: '+',
                arrows: ['<', '^', '>', 'v'],
                solid_arrow: "->",
                dashed_arrow: "- ->",
                bullet: '*',
                markers: ['*', 'o', '+', 'o', '*'],
                horizontal_blocks: ['.', '.', '-', '-', '=', '=', '#', '#'],
                vertical_blocks: ['.', '.', '-', '-', '=', '=', '#', '#'],
                shade: '.',
                separator: " - ",
                ellipsis: "...",
            }
        } else {
            Self {
                sharp: ['┌', '┐', '└', '┘'],
                rounded: ['╭', '╮', '╰', '╯'],
                horizontal: '─',
                vertical: '│',
                tees: ['├', '┬', '┤', '┴'],
                cross: '┼',
                arrows: ['←', '↑', '→', '↓'],
                solid_arrow: "→",
                dashed_arrow: "┄→",
                bullet: '•',
                markers: ['●', '○', '◆', '◇', '★'],
                horizontal_blocks: ['▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'],
                vertical_blocks: ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'],
                shade: '░',
                separator: " · ",
                ellipsis: "…",
            }
        }
    }
}

pub fn top_border(
    title: &str,
    cols: usize,
    rounded: bool,
    options: &AsciiRenderOptions,
    resources: &ResourceContext,
) -> Result<String> {
    let glyphs = Glyphs::new(options);
    let corners = if rounded {
        glyphs.rounded
    } else {
        glyphs.sharp
    };
    resources.grid_extent(cols, 1)?;
    resources.charge_layout_work(cols)?;
    let mut out = CheckedOutput::new(resources);
    if cols < 2 {
        return Err(crate::AsciiError::InvalidOption {
            field: "cols",
            message: "a border requires two corners",
        });
    }
    out.push_char(corners[0])?;
    let title = truncate(title, cols.saturating_sub(4), options, resources)?;
    let padding = if title.is_empty() { 0 } else { 2 };
    let spare = cols - 2 - padding - width(&title, options);
    for _ in 0..spare.div_ceil(2) {
        out.push_char(glyphs.horizontal)?;
    }
    if !title.is_empty() {
        out.push_char(' ')?;
        out.push_str(&title)?;
        out.push_char(' ')?;
    }
    for _ in 0..spare / 2 {
        out.push_char(glyphs.horizontal)?;
    }
    out.push_char(corners[1])?;
    Ok(out.finish())
}
