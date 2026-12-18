mod reading {
    include!("pie/reading.rs");
}
use crate::{
    AsciiError,
    json_util::{format_managed_json, layout_allocation_error},
    resource::ResourceContext,
};
use merman_model::{
    ManagedJson,
    families::treemap::{TreemapDiagramModel, TreemapNode},
};
use std::collections::HashSet;
mod label {
    include!("pie/label.rs");
}
use crate::{
    AsciiColorRole as Role, AsciiRenderOptions, Result, canvas::Canvas, operation::AsciiExecution,
};
use label::label;
use merman_ascii_core::{
    output::{FallbackContext, FamilyContext, RenderedPrimary},
    primitives::{CellRect, Glyphs, Insets, top_border},
};
use merman_model::{OperationPhase, families::treemap::TreemapDiagramModel as Model};
pub fn render_primary(model: &Model, ctx: FamilyContext<'_>) -> Result<RenderedPrimary> {
    crate::render_treemap_model(model, &ctx.policies.options, &ctx.execution)
        .map(RenderedPrimary::diagrammatic)
}
pub fn render_fallback(model: &Model, ctx: FallbackContext<'_>) -> Result<String> {
    let mut doc = ctx.reading()?;
    if let Some(title) = model.title.as_deref().or(ctx.family.source.title) {
        doc.title(title)?;
    }
    let resources = ctx
        .family
        .execution
        .new_resource_context(OperationPhase::Layout);
    validate_treemap_model(model, &resources, ctx.family.execution)?;
    let mut stack = vec![(&model.root, 0)];
    while let Some((node, depth)) = stack.pop() {
        let number = value_text(node, &resources, ctx.family.execution)?;
        let indent = if node.name.is_empty() {
            depth
        } else {
            doc.indented(depth, format!("{}  {number}", node.name).trim_end())?;
            depth + 1
        };
        for &child in children(node).iter().rev() {
            stack.push((&model.nodes[child], indent));
        }
    }
    reading::finish(doc, ctx.family, ctx.max_width)
}
pub(super) fn render_treemap_diagram(
    model: &Model,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let resources = execution.new_resource_context(OperationPhase::Layout);
    let title = label(
        model.title.as_deref().unwrap_or_default(),
        options,
        &resources,
    )?;
    let header = usize::from(title.width() > 0);
    validate_treemap_model(model, &resources, execution)?;
    let width = execution.max_width().unwrap_or(70).clamp(32, 112);
    let height = (width / 5).clamp(10, 20);
    let mut stack = vec![model.nodes.len()];
    let mut order = Vec::new();
    let node_at = |index: usize| model.nodes.get(index).unwrap_or(&model.root);
    while let Some(index) = stack.pop() {
        resources.charge_layout_work(1)?;
        order.push(index);
        stack.extend_from_slice(children(node_at(index)));
    }
    resources.charge_layout_work(model.nodes.len() + 1)?;
    let mut weights = vec![0.0; model.nodes.len() + 1];
    for &index in order.iter().rev() {
        let node = node_at(index);
        weights[index] = if children(node).is_empty() {
            node.value
                .as_ref()
                .and_then(|value| value.as_f64())
                .unwrap_or(1.0)
                .max(0.0)
        } else {
            children(node).iter().map(|&child| weights[child]).sum()
        };
    }
    let mut tiles = Vec::new();
    let mut legend = Vec::new();
    let mut extent = width.max(title.width());
    let mut pending = vec![(model.nodes.len(), CellRect::new(0, header, width, height))];
    while let Some((index, rect)) = pending.pop() {
        resources.charge_layout_work(1)?;
        let node = node_at(index);
        let nested = !children(node).is_empty();
        let implicit = index == model.nodes.len() && node.name.is_empty();
        let mut area = rect;
        if !implicit {
            let name = label(&node.name, options, &resources)?;
            let value = label(
                &value_text(node, &resources, execution)?,
                options,
                &resources,
            )?;
            let fits = if nested {
                rect.width >= name.width() + 4 && rect.height >= 3
            } else {
                rect.width >= name.width().max(value.width()) + 2 && rect.height >= 4
            };
            let marker = if fits {
                None
            } else {
                let key = (legend.len() + 1).to_string();
                let line = format!("{key}  {}  {}", name.as_str(), value.as_str());
                extent = extent.max(merman_ascii_core::primitives::width(&line, options));
                legend.push(line);
                Some(key)
            };
            area = rect.inset(Insets {
                left: 1,
                top: 1,
                right: 1,
                bottom: 1,
            });
            tiles.push((rect, area, name, value, nested, marker));
        }
        if nested {
            let items = children(node);
            let horizontal = area.width >= area.height * 2;
            let length = if horizontal { area.width } else { area.height };
            let lengths = partition(items, &weights, length, &resources)?;
            let mut offset = length;
            for (&child, length) in items.iter().zip(lengths).rev() {
                offset -= length;
                let tile = if horizontal {
                    CellRect::new(area.x + offset, area.y, length, area.height)
                } else {
                    CellRect::new(area.x, area.y + offset, area.width, length)
                };
                pending.push((child, tile));
            }
        }
    }
    let mut canvas = Canvas::try_with_controlled_resources(
        extent,
        header + height + legend.len(),
        options.terminal_width_profile,
        &resources,
    )?;
    canvas.write_text_role(0, 0, title.as_str(), Role::Title)?;
    let glyphs = Glyphs::new(options);
    for (index, (rect, area, name, value, nested, marker)) in tiles.into_iter().enumerate() {
        let role = if nested {
            Role::GroupBorder
        } else {
            Role::ChartSeries(index)
        };
        resources.charge_layout_work(rect.width + rect.height + 1)?;
        if rect.width >= 2 && rect.height >= 2 {
            let heading = if nested && marker.is_none() {
                name.as_str()
            } else {
                ""
            };
            canvas.write_text_role(
                rect.x,
                rect.y,
                &top_border(heading, rect.width, false, options, &resources)?,
                role,
            )?;
            for row in area.y..area.bottom() {
                for col in [rect.x, rect.right() - 1] {
                    canvas.try_set_role(col, row, glyphs.vertical, role)?;
                }
            }
            for col in area.x..area.right() {
                canvas.try_set_role(col, rect.bottom() - 1, glyphs.horizontal, role)?;
            }
            canvas.try_set_role(rect.x, rect.bottom() - 1, glyphs.sharp[2], role)?;
            canvas.try_set_role(rect.right() - 1, rect.bottom() - 1, glyphs.sharp[3], role)?;
        }
        if let Some(key) = marker {
            if rect.width >= key.len() && rect.height > 0 {
                canvas.write_text_role(
                    rect.x + (rect.width - key.len()) / 2,
                    rect.y + rect.height / 2,
                    &key,
                    Role::EdgeLabel,
                )?;
            }
        } else if !nested {
            let row = area.y + (area.height - 2) / 2;
            canvas.write_text_role(
                area.x + (area.width - name.width()) / 2,
                row,
                name.as_str(),
                Role::Text,
            )?;
            canvas.write_text_role(
                area.x + (area.width - value.width()) / 2,
                row + 1,
                value.as_str(),
                role,
            )?;
        }
    }
    for (index, line) in legend.iter().enumerate() {
        canvas.write_text_role(0, height + header + index, line, Role::EdgeLabel)?;
    }
    canvas.finish_with_options_with_execution(options, execution.with_trimmed_canvas())
}
fn children(node: &TreemapNode) -> &[usize] {
    node.children.as_deref().unwrap_or_default()
}
fn value_text(
    node: &TreemapNode,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let Some(value) = &node.value else {
        return Ok(String::new());
    };
    if let Some(number) = value.as_f64() {
        return Ok(number.to_string());
    }
    format_managed_json(
        value,
        resources,
        execution,
        "treemap",
        "unserializable node value",
    )
}
fn partition(
    items: &[usize],
    weights: &[f64],
    length: usize,
    resources: &ResourceContext,
) -> Result<Vec<usize>> {
    resources.charge_layout_work_product(items.len(), items.len().ilog2() as usize + 2)?;
    let minimum = usize::from(length >= items.len());
    let spare = length - minimum * items.len();
    let total = items.iter().map(|&index| weights[index]).sum::<f64>();
    let mut lengths = Vec::new();
    let mut remainders = Vec::new();
    let mut remaining = spare;
    for (position, &index) in items.iter().enumerate() {
        let fraction = if total > 0.0 && total.is_finite() {
            weights[index] / total
        } else {
            1.0 / items.len() as f64
        };
        let ideal = fraction * spare as f64;
        let whole = (ideal as usize).min(remaining);
        remaining -= whole;
        lengths.push(whole + minimum);
        remainders.push((position, ideal.fract()));
    }
    remainders.sort_by(|left, right| right.1.total_cmp(&left.1));
    for (position, _) in remainders.into_iter().take(remaining) {
        lengths[position] += 1;
    }
    Ok(lengths)
}
fn validate_treemap_model(
    model: &TreemapDiagramModel,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    execution.checkpoint(OperationPhase::Layout)?;
    resources.check_nesting_depth(0)?;
    resources.charge_layout_work(1)?;

    let mut seen = HashSet::new();
    let mut stack = Vec::new();
    stack
        .try_reserve(1)
        .map_err(|_| layout_allocation_error())?;
    stack.push((&model.root, 0usize));

    while let Some((node, depth)) = stack.pop() {
        execution.checkpoint(OperationPhase::Layout)?;
        if let Some(value) = node.value.as_ref() {
            validate_json_value(value, depth, resources, execution)?;
        }
        let Some(children) = node.children.as_deref() else {
            continue;
        };
        if children.is_empty() {
            continue;
        }
        let child_depth = depth
            .checked_add(1)
            .ok_or_else(|| resources.nesting_overflow())?;
        resources.check_nesting_depth(child_depth)?;

        for &child in children.iter().rev() {
            execution.checkpoint(OperationPhase::Layout)?;
            resources.charge_layout_work(1)?;
            let Some(child_node) = model.nodes.get(child) else {
                return Err(AsciiError::UnsupportedFeature {
                    diagram_type: "treemap",
                    feature: "child index out of range",
                });
            };
            seen.try_reserve(1).map_err(|_| layout_allocation_error())?;
            if !seen.insert(child) {
                return Err(AsciiError::UnsupportedFeature {
                    diagram_type: "treemap",
                    feature: "cyclic or repeated child index",
                });
            }
            stack
                .try_reserve(1)
                .map_err(|_| layout_allocation_error())?;
            stack.push((child_node, child_depth));
        }
    }

    Ok(())
}

fn validate_json_value(
    value: &ManagedJson,
    base_depth: usize,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    if !value.is_array() && !value.is_object() {
        return Ok(());
    }
    let mut stack = Vec::new();
    resources.charge_layout_work(1)?;
    stack
        .try_reserve(1)
        .map_err(|_| layout_allocation_error())?;
    stack.push((value.as_value(), base_depth));

    while let Some((current, depth)) = stack.pop() {
        execution.checkpoint(OperationPhase::Layout)?;
        resources.charge_layout_work(1)?;
        if let Some(items) = current.as_array() {
            if items.is_empty() {
                continue;
            }
            let child_depth = depth
                .checked_add(1)
                .ok_or_else(|| resources.nesting_overflow())?;
            resources.check_nesting_depth(child_depth)?;
            for item in items.iter().rev() {
                execution.checkpoint(OperationPhase::Layout)?;
                resources.charge_layout_work(1)?;
                stack
                    .try_reserve(1)
                    .map_err(|_| layout_allocation_error())?;
                stack.push((item, child_depth));
            }
        } else if let Some(entries) = current.as_object() {
            if entries.is_empty() {
                continue;
            }
            let child_depth = depth
                .checked_add(1)
                .ok_or_else(|| resources.nesting_overflow())?;
            resources.check_nesting_depth(child_depth)?;
            for item in entries.values().rev() {
                execution.checkpoint(OperationPhase::Layout)?;
                resources.charge_layout_work(1)?;
                stack
                    .try_reserve(1)
                    .map_err(|_| layout_allocation_error())?;
                stack.push((item, child_depth));
            }
        }
    }

    Ok(())
}
