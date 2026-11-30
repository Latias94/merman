use std::fmt::Write as _;

use merman_model::families::block::BlockDiagramRenderModel;

use super::BlockDiagramLayout;
use merman_render_core::resources::{OperationWorkError, OperationWorkMeter};

pub(super) fn is_font_key(key: &str) -> bool {
    matches!(
        key,
        "font-family" | "font-size" | "font-weight" | "font-style"
    )
}
pub(super) fn is_box_style_key(key: &str) -> bool {
    matches!(
        key,
        "fill"
            | "stroke"
            | "stroke-width"
            | "stroke-dasharray"
            | "opacity"
            | "fill-opacity"
            | "stroke-opacity"
    )
}

pub(super) fn source_style_winners(
    styles: &[String],
) -> Vec<(
    &str,
    merman_render_core::mermaid_style::ParsedStyleDeclaration<'_>,
)> {
    let mut winners: Vec<(
        &str,
        merman_render_core::mermaid_style::ParsedStyleDeclaration<'_>,
    )> = Vec::new();
    for raw in styles {
        let raw = raw.trim().trim_end_matches(';').trim();
        let Some(parsed) = merman_render_core::mermaid_style::parse_style_declaration(raw) else {
            continue;
        };
        if !is_box_style_key(parsed.property())
            && !merman_render_core::mermaid_style::is_label_style_key(parsed.property())
        {
            continue;
        }
        if let Some(current) = winners
            .iter_mut()
            .find(|(_, winner)| winner.property() == parsed.property())
        {
            // Retain the first property's position and the winning source spelling. An
            // ordinary later declaration cannot replace an earlier important value.
            if parsed.important() || !current.1.important() {
                *current = (raw, parsed);
            }
        } else {
            winners.push((raw, parsed));
        }
    }
    winners
}

/// Mermaid compiles assigned classes in assignment order, followed by direct styles.
/// The compiled label declarations are inline important values, above class stylesheet rules.
pub(super) fn source_font_styles(
    styles: &[String],
    classes: &[String],
    definitions: &indexmap::IndexMap<String, merman_model::families::block::BlockClassDef>,
) -> Vec<String> {
    let mut fonts = indexmap::IndexMap::new();
    for class in classes {
        if let Some(definition) = definitions.get(class) {
            for raw in &definition.styles {
                if let Some(declaration) =
                    merman_render_core::mermaid_style::parse_style_declaration(raw)
                    && is_font_key(declaration.property())
                {
                    fonts.insert(
                        declaration.property().to_owned(),
                        declaration.value().to_owned(),
                    );
                }
            }
        }
    }
    let compiled = !fonts.is_empty();
    let mut direct = Vec::new();
    for (raw, declaration) in source_style_winners(styles) {
        if is_font_key(declaration.property()) {
            if compiled {
                fonts.insert(
                    declaration.property().to_owned(),
                    declaration.value().to_owned(),
                );
            } else {
                direct.push(if declaration.important() {
                    raw.to_owned()
                } else {
                    format!("{raw} !important")
                });
            }
        }
    }
    if compiled {
        fonts
            .into_iter()
            .map(|(key, value)| format!("{key}:{value} !important"))
            .collect()
    } else {
        direct
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_declarations_keep_first_position_and_last_value() {
        let binding = lower(
            &[
                "fill:red".into(),
                "stroke:var(--edge)".into(),
                "fill:blue !important".into(),
                "color:var(--text)".into(),
            ],
            &[],
            &indexmap::IndexMap::new(),
        );
        assert_eq!(
            binding.box_style,
            "fill:blue !important;stroke:var(--edge);"
        );
        assert_eq!(binding.text_style, "color:var(--text);");
        assert_eq!(binding.svg_text_style, "fill:var(--text);");
        assert_eq!(binding.div_style_prefix, "color: var(--text); ");
    }

    #[test]
    fn source_declaration_priority_keeps_important_winner_and_original_position() {
        for (last, expected) in [
            ("FONT-WEIGHT:normal", "font-weight:bold !important"),
            (
                "FONT-WEIGHT:normal !important",
                "FONT-WEIGHT:normal !important",
            ),
        ] {
            let binding = lower(
                &[
                    "font-weight:bold !important".into(),
                    "color:#123456".into(),
                    last.into(),
                    "fill:#abcdef !important".into(),
                    "FILL:#fedcba".into(),
                ],
                &[],
                &indexmap::IndexMap::new(),
            );
            assert_eq!(binding.text_style, format!("{expected};color:#123456;"));
            assert_eq!(binding.svg_text_style, format!("{expected};fill:#123456;"));
            assert_eq!(
                binding.div_style_prefix,
                format!("{expected}; color: rgb(18, 52, 86); ")
            );
            assert_eq!(binding.box_style, "fill:#abcdef !important;");
        }
    }
}

#[derive(Debug)]
pub(crate) struct BlockNodeTerminalBinding {
    pub(crate) box_style: String,
    pub(crate) text_style: String,
    pub(crate) svg_text_style: String,
    pub(crate) div_style_prefix: String,
}

impl BlockNodeTerminalBinding {
    pub(crate) fn painted_stroke_width(
        &self,
        classes: &[String],
        definitions: &indexmap::IndexMap<String, merman_model::families::block::BlockClassDef>,
        default: f64,
        work: &OperationWorkMeter,
    ) -> Result<f64, OperationWorkError> {
        use merman_render_core::mermaid_style::{
            parse_safe_style_decl, parse_svg_number_or_px, visit_parsed_style_declarations,
        };

        let parse_width = |value: &str| parse_svg_number_or_px(value).filter(|width| *width >= 0.0);
        let mut class_width = None;
        if !definitions.is_empty() {
            for class in ["node", "flowchart-label"]
                .into_iter()
                .chain(classes.is_empty().then_some("default"))
                .chain(classes.iter().map(String::as_str))
            {
                work.charge_emit_work(1)?;
                let Some((order, _, definition)) = definitions.get_full(class) else {
                    continue;
                };
                if class_width.is_some_and(|(previous, _)| previous > order) {
                    continue;
                }
                for raw in &definition.styles {
                    work.charge_emit_work(raw.len().div_ceil(32))?;
                    if let Some((key, value)) = parse_safe_style_decl(raw)
                        && key.eq_ignore_ascii_case("stroke-width")
                        && let Some(width) = parse_width(value)
                    {
                        class_width = Some((order, width));
                    }
                }
            }
        }
        // Block class rules are important and apply to each painted shape primitive.
        let mut width = class_width.map_or(default, |(_, width)| width);
        if !self.box_style.is_empty() {
            work.charge_emit_work(self.box_style.len().div_ceil(32))?;
            visit_parsed_style_declarations(&self.box_style, |style| {
                if style.property() == "stroke-width"
                    && (class_width.is_none() || style.important())
                    && let Some(inline) = parse_width(style.value())
                {
                    width = inline;
                }
            });
        }
        Ok(width)
    }
}

#[cfg(feature = "layout-shoal")]
impl BlockNodeTerminalBinding {
    pub(crate) fn adaptive_ink(
        &self,
        default_ink: merman_theme_contract::v2::Color,
        classes: &[String],
        definitions: &indexmap::IndexMap<String, merman_model::families::block::BlockClassDef>,
        work: &OperationWorkMeter,
    ) -> Result<Option<&'static str>, OperationWorkError> {
        use merman_render_core::{
            mermaid_style::visit_parsed_style_declarations,
            theme_svg::edge_label_background::{adaptive_text_ink, literal_fill, literal_opacity},
        };

        let mut authored_ink = false;
        work.charge_emit_work(
            classes
                .len()
                .saturating_add(self.text_style.len().div_ceil(32)),
        )?;
        visit_parsed_style_declarations(&self.text_style, |style| {
            authored_ink |= style.property() == "color";
        });
        if authored_ink {
            return Ok(None);
        }
        let Some([fill, opacity, fill_opacity]) =
            self.surface_styles(classes, definitions, work, true)?
        else {
            return Ok(None);
        };
        if [opacity, fill_opacity]
            .into_iter()
            .flatten()
            .any(|value| literal_opacity(value) != Some(1.0))
        {
            return Ok(None);
        }
        Ok(fill
            .and_then(literal_fill)
            .and_then(|fill| adaptive_text_ink(fill, default_ink)))
    }
}

impl BlockNodeTerminalBinding {
    /// The effective fill and the two opacity declarations on a Block shell.
    pub(crate) fn surface_styles<'a>(
        &'a self,
        classes: &[String],
        definitions: &'a indexmap::IndexMap<String, merman_model::families::block::BlockClassDef>,
        work: &OperationWorkMeter,
        for_label: bool,
    ) -> Result<Option<[Option<&'a str>; 3]>, OperationWorkError> {
        use merman_render_core::mermaid_style::{
            parse_style_declaration, visit_parsed_style_declarations,
        };

        let properties = ["fill", "opacity", "fill-opacity"];
        let mut class_paint = [None; 3];
        if !for_label {
            work.charge_emit_work(classes.len())?;
        }
        for class in ["node", "flowchart-label"]
            .into_iter()
            .chain(classes.is_empty().then_some("default"))
            .chain(classes.iter().map(String::as_str))
        {
            let Some((order, _, definition)) = definitions.get_full(class) else {
                continue;
            };
            if for_label {
                for raw in &definition.text_styles {
                    work.charge_emit_work(1 + raw.len().div_ceil(32))?;
                    if parse_style_declaration(raw)
                        .is_some_and(|style| matches!(style.property(), "color" | "fill" | "all"))
                    {
                        return Ok(None);
                    }
                }
            }
            for raw in &definition.styles {
                work.charge_emit_work(1 + raw.len().div_ceil(32))?;
                let Some(style) = parse_style_declaration(raw) else {
                    continue;
                };
                let key = style.property();
                if matches!(
                    key,
                    "all" | "mask" | "filter" | "mix-blend-mode" | "clip-path" | "transform"
                ) || (for_label && key == "color")
                    || (!for_label && matches!(key, "display" | "visibility"))
                {
                    return Ok(None);
                }
                if let Some(slot) = properties.iter().position(|property| *property == key)
                    && class_paint[slot].is_none_or(|(previous, _)| order >= previous)
                {
                    if !for_label && style.important() {
                        // Block's class writer appends its own priority flag.
                        return Ok(None);
                    }
                    class_paint[slot] = Some((order, style.value()));
                }
            }
        }
        work.charge_emit_work(self.box_style.len().div_ceil(32))?;
        let mut paint = class_paint.map(|entry| entry.map(|(_, value)| value));
        visit_parsed_style_declarations(&self.box_style, |style| {
            if let Some(slot) = properties
                .iter()
                .position(|property| *property == style.property())
                && (class_paint[slot].is_none() || style.important())
            {
                paint[slot] = Some(style.value());
            }
        });
        Ok(Some(paint))
    }
}

fn lower(
    styles: &[String],
    classes: &[String],
    definitions: &indexmap::IndexMap<String, merman_model::families::block::BlockClassDef>,
) -> BlockNodeTerminalBinding {
    let mut box_style = String::new();
    let mut text_style = String::new();
    let mut div_prefix = String::new();
    let mut svg_text_style = String::new();
    let fonts = source_font_styles(styles, classes, definitions);
    let mut declarations = source_style_winners(styles)
        .into_iter()
        .map(|(raw, _)| raw.to_owned())
        .collect::<Vec<_>>();
    for font in fonts {
        let parsed = merman_render_core::mermaid_style::parse_style_declaration(&font)
            .expect("prepared font declaration");
        if let Some(raw) = declarations.iter_mut().find(|raw| {
            merman_render_core::mermaid_style::parse_style_declaration(raw)
                .is_some_and(|declaration| declaration.property() == parsed.property())
        }) {
            *raw = font;
        } else {
            declarations.push(font);
        }
    }
    for raw in &declarations {
        let parsed = merman_render_core::mermaid_style::parse_style_declaration(raw)
            .expect("prepared source declaration");
        let key = parsed.property();
        if is_box_style_key(key) {
            box_style.push_str(raw);
            box_style.push(';');
        }
        if !merman_render_core::mermaid_style::is_label_style_key(key) {
            continue;
        }
        text_style.push_str(raw);
        text_style.push(';');
        if key == "color" {
            let value = parsed.source_value();
            let _ = write!(&mut svg_text_style, "fill:{value};");
            let _ = write!(
                &mut div_prefix,
                "color: {}; ",
                merman_render_core::theme_svg::cssom_color_value(value)
            );
        } else {
            svg_text_style.push_str(raw);
            svg_text_style.push(';');
            div_prefix.push_str(raw);
            div_prefix.push_str("; ");
        }
    }

    BlockNodeTerminalBinding {
        box_style,
        text_style,
        svg_text_style,
        div_style_prefix: div_prefix,
    }
}

/// Lowered source declarations in layout node order.
#[derive(Debug, Default)]
pub struct BlockNodeBindings(Box<[Option<BlockNodeTerminalBinding>]>);

impl BlockNodeBindings {
    pub fn prepare(
        model: &BlockDiagramRenderModel,
        layout: &BlockDiagramLayout,
        work: &OperationWorkMeter,
    ) -> Result<Self, OperationWorkError> {
        work.charge(layout.nodes.len())?;
        let sources = super::resolve_block_node_sources(model);
        let bindings = layout
            .nodes
            .iter()
            .map(|node| {
                work.charge(1)?;
                Ok(sources
                    .get(node.id.as_str())
                    .map(|source| lower(source.styles, source.classes, &model.class_defs)))
            })
            .collect::<Result<_, OperationWorkError>>()?;
        Ok(Self(bindings))
    }

    pub(crate) fn get(&self, node_index: usize) -> Option<&BlockNodeTerminalBinding> {
        self.0.get(node_index)?.as_ref()
    }
}
