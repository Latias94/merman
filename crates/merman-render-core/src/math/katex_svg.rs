//! Deterministic, pure-Rust KaTeX DisplayList-to-SVG outliner backed by `ratex-katex-fonts`
//! and `skrifa`, avoiding host-OS system font scanners (`ratex-unicode-font`/`fontdb`).

use std::fmt::Write as _;

use ratex_font::FontId;
use ratex_types::{Color, DisplayItem, DisplayList, PathCommand};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider};

const STROKE_WIDTH_EM: f64 = 0.04;

pub(super) fn render_display_list_to_svg(list: &DisplayList) -> String {
    let total_h = list.height + list.depth;
    let vb_w = list.width;
    let vb_h = total_h;

    let mut body = String::new();
    for item in &list.items {
        match item {
            DisplayItem::GlyphPath {
                x,
                y,
                scale,
                font,
                char_code,
                color,
            } => emit_glyph(&mut body, *x, *y, *scale, font, *char_code, color),
            DisplayItem::Line {
                x,
                y,
                width,
                thickness,
                color,
                dashed,
            } => emit_line(&mut body, *x, *y, *width, *thickness, color, *dashed),
            DisplayItem::Rect {
                x,
                y,
                width,
                height,
                color,
            } => emit_rect(&mut body, *x, *y, *width, *height, color),
            DisplayItem::Path {
                x,
                y,
                commands,
                fill,
                color,
            } => emit_path_item(&mut body, *x, *y, commands, *fill, color),
        }
    }

    let mut out = String::with_capacity(body.len() + 96);
    out.push_str(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 "#);
    fmt_num_to(&mut out, vb_w);
    out.push(' ');
    fmt_num_to(&mut out, vb_h);
    out.push_str(r#"" width=""#);
    fmt_num_to(&mut out, vb_w);
    out.push_str(r#"pt" height=""#);
    fmt_num_to(&mut out, vb_h);
    out.push_str("pt\">");
    out.push_str(&body);
    out.push_str("</svg>");
    out
}

fn katex_ttf_filename(font_id: FontId) -> Option<&'static str> {
    match font_id {
        FontId::AmsRegular => Some("KaTeX_AMS-Regular.ttf"),
        FontId::CaligraphicRegular => Some("KaTeX_Caligraphic-Regular.ttf"),
        FontId::FrakturRegular => Some("KaTeX_Fraktur-Regular.ttf"),
        FontId::FrakturBold => Some("KaTeX_Fraktur-Bold.ttf"),
        FontId::MainBold => Some("KaTeX_Main-Bold.ttf"),
        FontId::MainBoldItalic => Some("KaTeX_Main-BoldItalic.ttf"),
        FontId::MainItalic => Some("KaTeX_Main-Italic.ttf"),
        FontId::MainRegular => Some("KaTeX_Main-Regular.ttf"),
        FontId::MathBoldItalic => Some("KaTeX_Math-BoldItalic.ttf"),
        FontId::MathItalic => Some("KaTeX_Math-Italic.ttf"),
        FontId::SansSerifBold => Some("KaTeX_SansSerif-Bold.ttf"),
        FontId::SansSerifItalic => Some("KaTeX_SansSerif-Italic.ttf"),
        FontId::SansSerifRegular => Some("KaTeX_SansSerif-Regular.ttf"),
        FontId::ScriptRegular => Some("KaTeX_Script-Regular.ttf"),
        FontId::Size1Regular => Some("KaTeX_Size1-Regular.ttf"),
        FontId::Size2Regular => Some("KaTeX_Size2-Regular.ttf"),
        FontId::Size3Regular => Some("KaTeX_Size3-Regular.ttf"),
        FontId::Size4Regular => Some("KaTeX_Size4-Regular.ttf"),
        FontId::TypewriterRegular => Some("KaTeX_Typewriter-Regular.ttf"),
        FontId::CjkRegular | FontId::CjkFallback | FontId::EmojiFallback => None,
    }
}

fn katex_face(font: &str) -> (&'static str, &'static str, &'static str) {
    match font {
        "Main-Regular" => ("KaTeX_Main", "normal", "normal"),
        "Main-Bold" => ("KaTeX_Main", "bold", "normal"),
        "Main-Italic" => ("KaTeX_Main", "normal", "italic"),
        "Main-BoldItalic" => ("KaTeX_Main", "bold", "italic"),
        "Math-Italic" => ("KaTeX_Math", "normal", "italic"),
        "Math-BoldItalic" => ("KaTeX_Math", "bold", "italic"),
        "AMS-Regular" => ("KaTeX_AMS", "normal", "normal"),
        "Caligraphic-Regular" => ("KaTeX_Caligraphic", "normal", "normal"),
        "Fraktur-Regular" => ("KaTeX_Fraktur", "normal", "normal"),
        "Fraktur-Bold" => ("KaTeX_Fraktur", "bold", "normal"),
        "SansSerif-Regular" => ("KaTeX_SansSerif", "normal", "normal"),
        "SansSerif-Bold" => ("KaTeX_SansSerif", "bold", "normal"),
        "SansSerif-Italic" => ("KaTeX_SansSerif", "normal", "italic"),
        "Script-Regular" => ("KaTeX_Script", "normal", "normal"),
        "Typewriter-Regular" => ("KaTeX_Typewriter", "normal", "normal"),
        "Size1-Regular" => ("KaTeX_Size1", "normal", "normal"),
        "Size2-Regular" => ("KaTeX_Size2", "normal", "normal"),
        "Size3-Regular" => ("KaTeX_Size3", "normal", "normal"),
        "Size4-Regular" => ("KaTeX_Size4", "normal", "normal"),
        "CJK-Regular" | "CJK-Fallback" => ("sans-serif", "normal", "normal"),
        "Emoji-Fallback" => (
            "Apple Color Emoji, 'Segoe UI Emoji', 'Noto Color Emoji', sans-serif",
            "normal",
            "normal",
        ),
        _ => ("KaTeX_Main", "normal", "normal"),
    }
}

struct SvgOutlineBuilder<'a> {
    out: &'a mut String,
    px: f64,
    py: f64,
    scale: f64,
    wrote_any: bool,
}

impl SvgOutlineBuilder<'_> {
    fn push_sep(&mut self) {
        if self.wrote_any {
            self.out.push(' ');
        }
        self.wrote_any = true;
    }

    fn push_xy(&mut self, x: f32, y: f32) {
        fmt_num_to(self.out, self.px + f64::from(x) * self.scale);
        self.out.push(' ');
        fmt_num_to(self.out, self.py - f64::from(y) * self.scale);
    }
}

impl OutlinePen for SvgOutlineBuilder<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.push_sep();
        self.out.push('M');
        self.push_xy(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.push_sep();
        self.out.push('L');
        self.push_xy(x, y);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.push_sep();
        self.out.push('Q');
        self.push_xy(x1, y1);
        self.out.push(' ');
        self.push_xy(x, y);
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.push_sep();
        self.out.push('C');
        self.push_xy(x1, y1);
        self.out.push(' ');
        self.push_xy(x2, y2);
        self.out.push(' ');
        self.push_xy(x, y);
    }

    fn close(&mut self) {
        self.push_sep();
        self.out.push('Z');
    }
}

fn outline_katex_glyph_into(
    out: &mut String,
    px: f64,
    py: f64,
    em: f64,
    font_id: FontId,
    ch: char,
) -> bool {
    let Some(filename) = katex_ttf_filename(font_id) else {
        return false;
    };
    let Some(bytes) = ratex_katex_fonts::ttf_bytes(filename) else {
        return false;
    };
    let Ok(font) = FontRef::from_index(&bytes, 0) else {
        return false;
    };
    let Some(glyph_id) = font.charmap().map(ch) else {
        return false;
    };
    if glyph_id.to_u32() == 0 {
        return false;
    }
    let Ok(head) = font.head() else {
        return false;
    };
    let units_per_em = f64::from(head.units_per_em().max(1));
    let Some(outline) = font.outline_glyphs().get(glyph_id) else {
        return false;
    };
    let mut builder = SvgOutlineBuilder {
        out,
        px,
        py,
        scale: em / units_per_em,
        wrote_any: false,
    };
    outline
        .draw(
            DrawSettings::unhinted(Size::unscaled(), LocationRef::default()),
            &mut builder,
        )
        .is_ok()
        && builder.wrote_any
}

fn emit_glyph(
    out: &mut String,
    x: f64,
    y: f64,
    scale: f64,
    font: &str,
    char_code: u32,
    color: &Color,
) {
    let font_id = FontId::parse(font).unwrap_or(FontId::MainRegular);
    let ch = ratex_font::katex_ttf_glyph_char(font_id, char_code);
    let mut d = String::with_capacity(256);
    let outlined = outline_katex_glyph_into(&mut d, x, y, scale, font_id, ch)
        || (font_id != FontId::MainRegular
            && outline_katex_glyph_into(&mut d, x, y, scale, FontId::MainRegular, ch));
    if outlined {
        out.push_str(r#"<path d=""#);
        out.push_str(&d);
        out.push_str(r#"" fill=""#);
        color_to_svg_into(out, color);
        out.push_str(r#"" fill-rule="nonzero" stroke="none"/>"#);
        return;
    }

    let ch = char::from_u32(char_code).unwrap_or('\u{fffd}');
    let (family, weight, style) = katex_face(font);
    out.push_str(r#"<text x=""#);
    fmt_num_to(out, x);
    out.push_str(r#"" y=""#);
    fmt_num_to(out, y);
    let _ = write!(out, r#"" font-family="{family}" font-size=""#);
    fmt_num_to(out, scale);
    let _ = write!(
        out,
        r#"" font-weight="{weight}" font-style="{style}" fill=""#
    );
    color_to_svg_into(out, color);
    out.push_str(r#"" dominant-baseline="alphabetic">"#);
    match ch {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '"' => out.push_str("&quot;"),
        _ => out.push(ch),
    }
    out.push_str("</text>");
}

fn emit_line(
    out: &mut String,
    x: f64,
    y: f64,
    width: f64,
    thickness: f64,
    color: &Color,
    dashed: bool,
) {
    let t = thickness.max(1e-6);
    if dashed {
        out.push_str(r#"<line x1=""#);
        fmt_num_to(out, x);
        out.push_str(r#"" y1=""#);
        fmt_num_to(out, y);
        out.push_str(r#"" x2=""#);
        fmt_num_to(out, x + width);
        out.push_str(r#"" y2=""#);
        fmt_num_to(out, y);
        out.push_str(r#"" stroke=""#);
        color_to_svg_into(out, color);
        out.push_str(r#"" stroke-width=""#);
        fmt_num_to(out, t);
        out.push_str(r#"" stroke-dasharray=""#);
        fmt_num_to(out, t * 3.0);
        out.push(' ');
        fmt_num_to(out, t * 3.0);
        out.push_str(r#""/>"#);
    } else {
        out.push_str(r#"<rect x=""#);
        fmt_num_to(out, x);
        out.push_str(r#"" y=""#);
        fmt_num_to(out, y - t / 2.0);
        out.push_str(r#"" width=""#);
        fmt_num_to(out, width);
        out.push_str(r#"" height=""#);
        fmt_num_to(out, t);
        out.push_str(r#"" fill=""#);
        color_to_svg_into(out, color);
        out.push_str(r#""/>"#);
    }
}

fn emit_rect(out: &mut String, x: f64, y: f64, width: f64, height: f64, color: &Color) {
    out.push_str(r#"<rect x=""#);
    fmt_num_to(out, x);
    out.push_str(r#"" y=""#);
    fmt_num_to(out, y);
    out.push_str(r#"" width=""#);
    fmt_num_to(out, width);
    out.push_str(r#"" height=""#);
    fmt_num_to(out, height);
    out.push_str(r#"" fill=""#);
    color_to_svg_into(out, color);
    out.push_str(r#""/>"#);
}

fn path_commands_to_d_into(out: &mut String, ox: f64, oy: f64, commands: &[PathCommand]) {
    let start_len = out.len();
    for cmd in commands {
        match cmd {
            PathCommand::MoveTo { x, y } => {
                out.push('M');
                fmt_num_to(out, ox + x);
                out.push(' ');
                fmt_num_to(out, oy + y);
            }
            PathCommand::LineTo { x, y } => {
                out.push('L');
                fmt_num_to(out, ox + x);
                out.push(' ');
                fmt_num_to(out, oy + y);
            }
            PathCommand::CubicTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => {
                out.push('C');
                fmt_num_to(out, ox + x1);
                out.push(' ');
                fmt_num_to(out, oy + y1);
                out.push(' ');
                fmt_num_to(out, ox + x2);
                out.push(' ');
                fmt_num_to(out, oy + y2);
                out.push(' ');
                fmt_num_to(out, ox + x);
                out.push(' ');
                fmt_num_to(out, oy + y);
            }
            PathCommand::QuadTo { x1, y1, x, y } => {
                out.push('Q');
                fmt_num_to(out, ox + x1);
                out.push(' ');
                fmt_num_to(out, oy + y1);
                out.push(' ');
                fmt_num_to(out, ox + x);
                out.push(' ');
                fmt_num_to(out, oy + y);
            }
            PathCommand::Close => out.push('Z'),
        }
        out.push(' ');
    }
    let bytes = out.as_bytes();
    let mut end = out.len();
    while end > start_len && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    out.truncate(end);
}

fn emit_path_item(
    out: &mut String,
    ox: f64,
    oy: f64,
    commands: &[PathCommand],
    fill: bool,
    color: &Color,
) {
    if fill {
        let mut start = 0usize;
        for i in 1..commands.len() {
            if matches!(commands[i], PathCommand::MoveTo { .. }) {
                let seg = &commands[start..i];
                start = i;
                if !seg.is_empty() {
                    out.push_str(r#"<path d=""#);
                    path_commands_to_d_into(out, ox, oy, seg);
                    out.push_str(r#"" fill=""#);
                    color_to_svg_into(out, color);
                    out.push_str(r#"" fill-rule="nonzero" stroke="none"/>"#);
                }
            }
        }
        let seg = &commands[start..];
        if !seg.is_empty() {
            out.push_str(r#"<path d=""#);
            path_commands_to_d_into(out, ox, oy, seg);
            out.push_str(r#"" fill=""#);
            color_to_svg_into(out, color);
            out.push_str(r#"" fill-rule="nonzero" stroke="none"/>"#);
        }
    } else if !commands.is_empty() {
        out.push_str(r#"<path d=""#);
        path_commands_to_d_into(out, ox, oy, commands);
        out.push_str(r#"" fill="none" stroke=""#);
        color_to_svg_into(out, color);
        out.push_str(r#"" stroke-width=""#);
        fmt_num_to(out, STROKE_WIDTH_EM);
        out.push_str(r#"" stroke-linecap="round" stroke-linejoin="round"/>"#);
    }
}

fn fmt_num_to(out: &mut String, n: f64) {
    let start = out.len();
    let _ = write!(out, "{n:.6}");
    let bytes = out.as_bytes();
    let mut end = out.len();
    while end > start + 1 && bytes[end - 1] == b'0' {
        end -= 1;
    }
    if end > start && bytes[end - 1] == b'.' {
        end -= 1;
    }
    out.truncate(end);
    if end == start || &out[start..end] == "-" {
        out.truncate(start);
        out.push('0');
    }
}

fn color_to_svg_into(out: &mut String, c: &Color) {
    let r = (c.r.clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (c.g.clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (c.b.clamp(0.0, 1.0) * 255.0).round() as u8;
    let a = if c.a.is_finite() {
        c.a.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let _ = write!(out, "rgba({r},{g},{b},{a})");
}
