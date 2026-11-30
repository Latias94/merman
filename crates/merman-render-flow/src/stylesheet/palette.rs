//! Container palette binding and bounded stylesheet emission.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt::{self, Write as _};
use std::ops::Range;

use merman_model::OperationPhase;
use merman_render_core::{
    Result, config::ConfigLookup, mermaid_style::is_resource_free_css_value,
    resources::OperationWorkMeter, svg_output::SvgOutput,
};
use serde_json::Value;

use crate::cluster_shell::{
    ROUGH_CLUSTER_CLASS, ROUGH_CONTAINER_HACHURE_CLASS, ROUGH_CONTAINER_OUTLINE_CLASS,
};

const KINDS: [&str; 7] = [
    "tool",
    "task",
    "decision",
    "input",
    "refdoc",
    "connector",
    "action",
];

pub struct ContainerPalette<'a> {
    borders: &'a [Value],
    backgrounds: &'a [Value],
    look: &'a str,
    pub(crate) has_swimlane_shells: bool,
}

impl<'a> ContainerPalette<'a> {
    pub fn new(config: &'a (impl ConfigLookup + ?Sized)) -> Self {
        let variables = config.get("themeVariables");
        let colors = |key: &str| {
            variables
                .and_then(|value| value.get(key))
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice)
        };
        let borders = if matches!(
            config.get("theme").and_then(Value::as_str),
            Some("redux-color" | "redux-dark-color")
        ) {
            colors("borderColorArray")
        } else {
            &[]
        };
        let look = config
            .get("look")
            .and_then(Value::as_str)
            .filter(|look| {
                !look.is_empty()
                    && look
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            })
            .unwrap_or("classic");
        Self {
            borders,
            backgrounds: colors("bkgColorArray"),
            look,
            has_swimlane_shells: false,
        }
    }

    pub fn color_count(&self) -> usize {
        self.borders.len()
    }

    pub fn background_color(&self, slot: usize) -> Option<&str> {
        slot.checked_rem(self.backgrounds.len())
            .and_then(|index| self.backgrounds[index].as_str())
    }

    pub(crate) fn inlines_flowchart_cluster_fill(&self, canonical_axis: bool) -> bool {
        canonical_axis && self.color_count() > 0
    }

    #[cfg(all(
        feature = "diagram-flowchart",
        feature = "native-compact",
        any(
            feature = "layout-dagre",
            feature = "layout-elk",
            feature = "layout-shoal"
        )
    ))]
    pub(crate) fn border_color(&self, slot: usize) -> Option<&str> {
        self.borders.get(slot).and_then(Value::as_str)
    }

    pub fn slot_for_ordinal(&self, diagram_type: &str, ordinal: usize) -> Option<usize> {
        let count = self.color_count();
        (count > 0).then(|| {
            if diagram_type == "agentflow" {
                container_slot(ordinal, count)
            } else {
                ordinal % count
            }
        })
    }

    pub fn without_theme_colors(mut self) -> Self {
        self.borders = &[];
        self.backgrounds = &[];
        self
    }

    /// Keep opaque compatibility declarations and resource-bearing selectors on the full path.
    pub(super) fn can_defer(&self, work_meter: &OperationWorkMeter) -> Result<bool> {
        if self.borders.is_empty() {
            return Ok(false);
        }
        for value in self.borders.iter().chain(self.backgrounds) {
            work_meter.checkpoint(OperationPhase::Emit)?;
            let Some(value) = value.as_str() else {
                return Ok(false);
            };
            if value.contains(['\'', '"', '\\']) || !is_resource_free_css_value(value) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn container_slot(ordinal: usize, palette_len: usize) -> usize {
    (KINDS.len() + ordinal % palette_len.saturating_sub(KINDS.len()).max(1)) % palette_len
}

pub(super) fn write_agentflow_css(
    out: &mut impl SvgOutput,
    diagram_id: impl std::fmt::Display + Copy,
    palette: &ContainerPalette<'_>,
    defer_palette: bool,
) -> Result<Option<usize>> {
    let _ = write!(
        out,
        "#{diagram_id} .flow-cluster rect{{fill:none;stroke-width:0.75px;}}"
    );
    out.checkpoint()?;
    if palette.borders.is_empty() {
        return Ok(None);
    }
    let look = palette.look;
    for (slot, kind) in KINDS.iter().enumerate() {
        out.checkpoint()?;
        let selector = format!(r##"#{diagram_id} [data-look="{look}"].node.af-kind-{kind}"##);
        let _ = write!(
            out,
            "{selector} rect,{selector} path,{selector} polygon{{{}}}",
            agentflow_declarations(palette, slot)
        );
    }
    if defer_palette {
        return Ok(Some(out.len()));
    }
    write_agentflow_container_css(out, diagram_id, palette, None)?;
    Ok(None)
}

fn agentflow_color_value(value: &Value) -> Cow<'_, str> {
    value
        .as_str()
        .map_or_else(|| Cow::Owned(value.to_string()), Cow::Borrowed)
}

fn agentflow_declarations(palette: &ContainerPalette<'_>, slot: usize) -> String {
    let border = agentflow_color_value(&palette.borders[slot % palette.borders.len()]);
    let backgrounds = palette.backgrounds;
    let fill = if backgrounds.is_empty() {
        String::new()
    } else {
        format!(
            "fill:{};",
            agentflow_color_value(&backgrounds[slot % backgrounds.len()])
        )
    };
    format!("stroke:{border};{fill}")
}

pub(super) fn write_agentflow_container_css(
    out: &mut impl SvgOutput,
    diagram_id: impl std::fmt::Display + Copy,
    palette: &ContainerPalette<'_>,
    used: Option<&BTreeSet<usize>>,
) -> Result<()> {
    let borders = palette.borders;
    let look = palette.look;
    let collapsed_class = if look == "handDrawn" {
        "rough-node"
    } else {
        "node"
    };
    for ordinal in 0..borders.len().saturating_sub(KINDS.len()).max(1) {
        let slot = container_slot(ordinal, borders.len());
        if used.is_some_and(|used| !used.contains(&slot)) {
            continue;
        }
        out.checkpoint()?;
        let expanded = format!(
            r##"#{diagram_id} [data-look="{look}"][data-color-id="color-{slot}"].cluster"##
        );
        let collapsed = format!(
            r##"#{diagram_id} [data-look="{look}"][data-color-id="color-{slot}"].{collapsed_class}"##
        );
        let declarations = agentflow_declarations(palette, slot);
        if look == "handDrawn" {
            let _ = write!(
                out,
                "{expanded} rect,{collapsed} rect,{collapsed} path{{{declarations}}}"
            );
            write_rough_cluster_path_css(
                out,
                &expanded,
                ROUGH_CONTAINER_OUTLINE_CLASS,
                &agentflow_color_value(&borders[slot]),
            );
        } else {
            let _ = write!(
                out,
                "{expanded} rect,{collapsed} rect,{expanded} path,{collapsed} path{{{declarations}}}"
            );
        }
    }
    out.checkpoint()
}

/// Port of flowchart/styles.ts genColor. Shape attributes are stamped using this same
/// border palette length; inline author styles retain their normal CSS precedence.
pub(super) fn write_flowchart_container_css(
    out: &mut impl SvgOutput,
    diagram_id: impl std::fmt::Display + Copy,
    palette: &ContainerPalette<'_>,
    slots: impl IntoIterator<Item = usize, IntoIter: ExactSizeIterator>,
) -> Result<()> {
    let look = palette.look;
    let backgrounds = (!palette.backgrounds.is_empty()).then_some(palette.backgrounds);
    let slots = slots.into_iter();
    let remaining_slots = slots.len().saturating_sub(1);
    let mut prefix = String::new();
    let mut fragments = String::new();
    for (index, slot) in slots.enumerate() {
        out.checkpoint()?;
        let slot_start = out.len();
        let border = container_palette_value(&palette.borders[slot]);
        let background =
            backgrounds.map(|values| container_palette_value(&values[slot % values.len()]));
        fragments.clear();
        let fill = background
            .as_ref()
            .map(|value| append_container_fragment(&mut fragments, format_args!("fill:{value};")))
            .unwrap_or_default();
        prefix.clear();
        let _ = write!(
            prefix,
            r##"#{diagram_id} [data-look="{look}"][data-color-id="color-{slot}"]"##
        );
        let collapsed = |fragments: &mut String, suffix: &str| {
            append_container_fragment(
                fragments,
                format_args!("{prefix}.node {suffix},{prefix}.rough-node {suffix}"),
            )
        };
        if palette.has_swimlane_shells {
            let _ = write!(
                out,
                "{prefix}.cluster > rect{{stroke:{border};{fill}}}{prefix}.swimlane.cluster rect.swimlane-title,{prefix}.swimlane.cluster rect.swimlane-body{{stroke:{border};{fill}}}",
                fill = &fragments[fill.clone()],
            );
            if look == "handDrawn" {
                let _ = write!(
                    out,
                    "{prefix}.swimlane.cluster > g > .{ROUGH_CONTAINER_OUTLINE_CLASS}{{stroke:{border};}}"
                );
                if let Some(background) = &background {
                    let _ = write!(
                        out,
                        "{prefix}.swimlane.cluster > g > .{ROUGH_CONTAINER_HACHURE_CLASS}{{stroke:{background};}}"
                    );
                }
            }
        } else {
            // Preserve the Mermaid stylesheet and cascade in browser-facing Flowchart SVG.
            let lane = |fragments: &mut String, suffix: &str| {
                append_container_fragment(
                    fragments,
                    format_args!(
                        "{prefix}.swimlane.cluster .swimlane-title{suffix},{prefix}.swimlane.cluster .swimlane-body{suffix}"
                    ),
                )
            };
            let lane_outline = lane(&mut fragments, " path:nth-of-type(2)");
            let color_fill = &fragments[fill.clone()];
            let legacy_path = fmt::from_fn(|formatter| {
                if look != "handDrawn" {
                    write!(
                        formatter,
                        "{prefix}.cluster:not(.swimlane) path{{stroke:{border};{color_fill}}}"
                    )?;
                }
                Ok(())
            });
            let _ = write!(
                out,
                "{prefix}.cluster:not(.swimlane) rect{{stroke:{border};{color_fill}}}{legacy_path}{prefix}.swimlane.cluster rect.swimlane-title,{prefix}.swimlane.cluster rect.swimlane-body{{stroke:{border};{color_fill}}}{}{{stroke:{border};}}",
                &fragments[lane_outline],
            );
            if let Some(background) = &background {
                let lane_fill = lane(&mut fragments, " path:first-of-type");
                let _ = write!(out, "{}{{stroke:{background};}}", &fragments[lane_fill]);
            }
        }
        if look == "handDrawn" {
            write_rough_cluster_path_css(
                out,
                format_args!("{prefix}.cluster"),
                ROUGH_CONTAINER_OUTLINE_CLASS,
                &border,
            );
            if let Some(background) = &background {
                write_rough_cluster_path_css(
                    out,
                    format_args!("{prefix}.cluster"),
                    ROUGH_CONTAINER_HACHURE_CLASS,
                    background,
                );
            }
        }
        let group = collapsed(&mut fragments, ".collapsed-group");
        let group_path = collapsed(&mut fragments, ".collapsed-group path");
        let indicator = collapsed(&mut fragments, ".collapsed-indicator");
        let separator = collapsed(&mut fragments, ".collapsed-separator");
        let written = write!(
            out,
            "{},{}{{stroke:{border};{fill}}}{}{{fill:{border};}}{}{{stroke:{border};}}",
            &fragments[group],
            &fragments[group_path],
            &fragments[indicator],
            &fragments[separator],
            fill = &fragments[fill],
        );
        if index == 0 && remaining_slots != 0 && written.is_ok() {
            let per_slot = out.len().saturating_sub(slot_start);
            out.hint_additional_capacity(per_slot.saturating_mul(remaining_slots));
        }
    }
    out.checkpoint()
}

// Only ordinary clusters use this shell class. The direct-child rule also works in resvg.
fn write_rough_cluster_path_css(
    out: &mut impl SvgOutput,
    cluster: impl fmt::Display,
    role: &str,
    stroke: &str,
) {
    let _ = write!(
        out,
        "{cluster} > g.{ROUGH_CLUSTER_CLASS} > path.{role}{{stroke:{stroke};}}"
    );
}

/// The body contains the actual node and lane wrappers, plus any sanitized label markup.
/// Inspect attributes only when the document has a possible palette participant. If an opaque
/// fragment cannot be read as XML, keep the full palette and let the selected pipeline admit it.
pub(super) fn emitted_palette_slots(
    svg: &str,
    bytes: &[u8],
    palette_len: usize,
    work_meter: &OperationWorkMeter,
) -> Result<Option<BTreeSet<usize>>> {
    const ATTRIBUTE: &str = "data-color-id";
    const SCAN_CHUNK: usize = 8_192;
    let finder = memchr::memmem::Finder::new(ATTRIBUTE.as_bytes());
    let mut found = false;
    for start in (0..bytes.len()).step_by(SCAN_CHUNK) {
        work_meter.checkpoint(OperationPhase::Emit)?;
        let end = start
            .saturating_add(SCAN_CHUNK + ATTRIBUTE.len() - 1)
            .min(bytes.len());
        if finder.find(&bytes[start..end]).is_some() {
            found = true;
            break;
        }
    }
    let mut slots = BTreeSet::new();
    if !found {
        return Ok(Some(slots));
    }
    let mut reader = quick_xml::Reader::from_str(svg);
    loop {
        work_meter.checkpoint(OperationPhase::Emit)?;
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(tag) | quick_xml::events::Event::Empty(tag)) => {
                if finder.find(tag.as_ref().as_bytes()).is_none() {
                    continue;
                }
                let mut attributes = tag.attributes();
                for attribute in attributes.with_checks(false) {
                    let Ok(attribute) = attribute else {
                        return Ok(None);
                    };
                    if attribute.key.as_ref() == ATTRIBUTE {
                        let Ok(value) = quick_xml::escape::unescape(attribute.value.as_ref())
                        else {
                            return Ok(None);
                        };
                        if let Some(slot) = value
                            .strip_prefix("color-")
                            .and_then(|slot| slot.parse::<usize>().ok())
                            .filter(|slot| *slot < palette_len)
                        {
                            slots.insert(slot);
                        }
                    }
                }
            }
            Ok(quick_xml::events::Event::Eof) => return Ok(Some(slots)),
            Err(_) => return Ok(None),
            Ok(_) => {}
        }
    }
}

fn container_palette_value(value: &serde_json::Value) -> Cow<'_, str> {
    value.as_str().map_or_else(
        || Cow::Owned(value.to_string()),
        |string| Cow::Borrowed(string.trim()),
    )
}

fn append_container_fragment(buffer: &mut String, arguments: fmt::Arguments<'_>) -> Range<usize> {
    let start = buffer.len();
    let _ = buffer.write_fmt(arguments);
    start..buffer.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn palette_borrows_opaque_values_without_reordering_slots() {
        let config = json!({
            "theme": "redux-color", "look": "neo",
            "themeVariables": {"borderColorArray": [null, " blue "], "bkgColorArray": [12]}
        });
        let palette = ContainerPalette::new(&config);
        assert_eq!(palette.borders, [Value::Null, json!(" blue ")]);
        assert_eq!(palette.backgrounds, [json!(12)]);
        assert_eq!(palette.look, "neo");
        assert!(std::ptr::eq(
            &palette.borders[1],
            &config["themeVariables"]["borderColorArray"][1]
        ));
        assert!(std::ptr::eq(
            &palette.backgrounds[0],
            &config["themeVariables"]["bkgColorArray"][0]
        ));
    }
}
