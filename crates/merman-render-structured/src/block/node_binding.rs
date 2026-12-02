use std::fmt::Write as _;

use indexmap::IndexMap;
use merman_model::families::block::{BlockClassDef, BlockDiagramRenderModel};
use merman_render_core::mermaid_style::parse_style_declaration;
use merman_render_core::{Error, Result};

use super::{BlockDiagramLayout, allocation_failed, try_vec};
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
        )
        .unwrap();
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
            )
            .unwrap();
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
    pub(crate) classic_box_style: String,
    pub(crate) text_style: String,
    pub(crate) svg_text_style: String,
    pub(crate) div_style_prefix: String,
}

#[cfg(feature = "layout-shoal")]
impl BlockNodeTerminalBinding {
    pub(crate) fn adaptive_ink(
        &self,
        default_ink: merman_theme_contract::v2::Color,
        classes: &[String],
        definitions: &indexmap::IndexMap<String, merman_model::families::block::BlockClassDef>,
        work: &OperationWorkMeter,
    ) -> std::result::Result<Option<&'static str>, OperationWorkError> {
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
    ) -> std::result::Result<Option<[Option<&'a str>; 3]>, OperationWorkError> {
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
    definitions: &IndexMap<String, BlockClassDef>,
) -> Result<BlockNodeTerminalBinding> {
    const BOX_KEYS: [&str; 7] = [
        "fill",
        "stroke",
        "stroke-width",
        "stroke-dasharray",
        "opacity",
        "fill-opacity",
        "stroke-opacity",
    ];
    let mut class_shapes = [None; BOX_KEYS.len()];
    let mut implicit_shapes = [false; BOX_KEYS.len()];
    let mut ordered = [0; BOX_KEYS.len()];
    let mut ordered_count = 0;
    for class in classes {
        let Some(definition) = definitions.get(class) else {
            continue;
        };
        for raw in &definition.styles {
            let raw = raw.trim().trim_end_matches(';').trim();
            if let Some(declaration) = parse_style_declaration(raw)
                && let Some(key) = BOX_KEYS
                    .iter()
                    .position(|&key| key == declaration.property())
            {
                if class_shapes[key].is_none() {
                    ordered[ordered_count] = key;
                    ordered_count += 1;
                }
                class_shapes[key] = Some((raw, declaration.important()));
            }
        }
    }
    for name in ["node", "flowchart-label"]
        .into_iter()
        .chain(classes.is_empty().then_some("default"))
    {
        let Some(definition) = definitions
            .get(name)
            .filter(|definition| definition.id == name)
        else {
            continue;
        };
        for raw in &definition.styles {
            if let Some(declaration) = parse_style_declaration(raw)
                && let Some(key) = BOX_KEYS
                    .iter()
                    .position(|&key| key == declaration.property())
            {
                implicit_shapes[key] = true;
            }
        }
    }
    let mut box_style = String::new();
    let mut classic_box_style = String::new();
    let mut text_style = String::new();
    let mut div_prefix = String::new();
    let mut svg_text_style = String::new();
    let fonts = source_font_styles(styles, classes, definitions);
    let winners = source_style_winners(styles);
    let mut declarations = try_vec(winners.len().saturating_add(fonts.len()))?;
    declarations.extend(
        winners
            .into_iter()
            .map(|(raw, _)| std::borrow::Cow::Borrowed(raw)),
    );
    for font in fonts {
        let parsed = merman_render_core::mermaid_style::parse_style_declaration(&font)
            .expect("prepared font declaration");
        if let Some(raw) = declarations.iter_mut().find(|raw| {
            merman_render_core::mermaid_style::parse_style_declaration(raw)
                .is_some_and(|declaration| declaration.property() == parsed.property())
        }) {
            *raw = std::borrow::Cow::Owned(font);
        } else {
            declarations.push(std::borrow::Cow::Owned(font));
        }
    }
    let mut direct_shapes = [None; BOX_KEYS.len()];
    for raw in &declarations {
        let parsed = merman_render_core::mermaid_style::parse_style_declaration(raw)
            .expect("prepared source declaration");
        let key = parsed.property();
        if let Some(key) = BOX_KEYS.iter().position(|&property| property == key) {
            if class_shapes[key].is_none() {
                ordered[ordered_count] = key;
                ordered_count += 1;
            }
            direct_shapes[key] = Some((raw.as_ref(), parsed.important()));
        }
        if !merman_render_core::mermaid_style::is_label_style_key(key) {
            continue;
        }
        text_style
            .try_reserve(raw.len().saturating_add(1))
            .map_err(allocation_failed)?;
        text_style.push_str(raw);
        text_style.push(';');
        svg_text_style
            .try_reserve(raw.len().saturating_add(8))
            .map_err(allocation_failed)?;
        div_prefix
            .try_reserve(raw.len().saturating_add(32))
            .map_err(allocation_failed)?;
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

    for &key in &ordered[..ordered_count] {
        let from_class = class_shapes[key].is_some();
        let (raw, important) = direct_shapes[key].or(class_shapes[key]).unwrap();
        for (out, force_important) in [
            (&mut box_style, from_class || implicit_shapes[key]),
            (&mut classic_box_style, true),
        ] {
            let priority = if force_important && !important {
                " !important"
            } else {
                ""
            };
            out.try_reserve(raw.len().saturating_add(priority.len()).saturating_add(1))
                .map_err(allocation_failed)?;
            out.push_str(raw);
            out.push_str(priority);
            out.push(';');
        }
    }

    Ok(BlockNodeTerminalBinding {
        box_style,
        classic_box_style,
        text_style,
        svg_text_style,
        div_style_prefix: div_prefix,
    })
}

/// Lowered source declarations in layout node order.
#[derive(Debug, Default)]
pub struct BlockNodeBindings(Vec<BlockNodeTerminalBinding>);

impl BlockNodeBindings {
    pub fn prepare(
        model: &BlockDiagramRenderModel,
        layout: &BlockDiagramLayout,
        work: &OperationWorkMeter,
    ) -> Result<Self> {
        work.charge(layout.nodes.len())?;
        if layout.node_records.len() != layout.nodes.len() {
            return Err(Error::InvalidModel {
                message: "misaligned Block node bindings".into(),
            });
        }
        let mut bindings = try_vec(layout.nodes.len())?;
        for (&record, placed) in layout.node_records.iter().zip(&layout.nodes) {
            let node = model
                .block(record)
                .filter(|node| node.id == placed.id)
                .ok_or_else(|| Error::InvalidModel {
                    message: format!("missing Block model record {record}"),
                })?;
            work.charge(
                1usize
                    .saturating_add(node.styles.len())
                    .saturating_add(node.classes.len()),
            )?;
            for style in &node.styles {
                work.charge(style.len().div_ceil(32))?;
            }
            for class in ["node", "flowchart-label"]
                .into_iter()
                .chain(node.classes.is_empty().then_some("default"))
                .chain(node.classes.iter().map(String::as_str))
            {
                if let Some(definition) = model.class_defs.get(class) {
                    work.charge(definition.styles.len())?;
                    for style in &definition.styles {
                        work.charge(style.len().div_ceil(32))?;
                    }
                }
            }
            bindings.push(lower(&node.styles, &node.classes, &model.class_defs)?);
        }
        Ok(Self(bindings))
    }

    pub(crate) fn get(&self, node_index: usize) -> Option<&BlockNodeTerminalBinding> {
        self.0.get(node_index)
    }
}
