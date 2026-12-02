use super::projection::{ClassComponent, ClassEdge, ClassEdgeEnd, ClassEndpoint, ClassProjection};
use super::text::{multiplicity_lines, push_quoted_line, relation_label};
use crate::color::AsciiColorRole;
use crate::graph::GraphEdgeStroke;
use crate::graph::relation::reserved;
use crate::options::{AsciiRenderOptions, TerminalWidthProfile};
use crate::resource::ResourceContext;
use crate::safe_text::{SafeLineBuilder, SafeTextLine};
use crate::text::StyledLine;
use crate::{AsciiError, Result};

struct SummaryRow {
    fields: [SafeTextLine; 3],
    labels: Vec<SafeTextLine>,
}

pub(super) fn build_summary(
    projection: &ClassProjection<'_>,
    component: &ClassComponent,
    summarize_all: bool,
    options: &AsciiRenderOptions,
    resources: &ResourceContext,
) -> Result<Vec<StyledLine>> {
    let profile = options.terminal_width_profile;
    let mut rows = reserved(component.edges.len())?;
    let mut widths = [0usize; 3];
    let mut height = 1;
    for &index in &component.edges {
        resources.checkpoint()?;
        let edge = &projection.edges[index];
        if !summarize_all && !edge.summary_only {
            continue;
        }
        let [start, end] = edge.ends;
        let fields = [
            summary_endpoint(projection.endpoints[start.index], start, profile, resources)?,
            summary_connector(edge, profile, resources)?,
            summary_endpoint(projection.endpoints[end.index], end, profile, resources)?,
        ];
        for (width, field) in widths.iter_mut().zip(&fields) {
            *width = (*width).max(field.width());
        }
        let labels = relation_label(edge.label, profile, resources)?;
        height = resources.checked_grid_add(height, labels.len().max(1))?;
        rows.push(SummaryRow { fields, labels });
    }
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let diagnostic = summarize_all && options.relation_summary_diagnostics;
    height = resources.checked_grid_add(height, usize::from(diagnostic))?;
    let label_column = widths
        .into_iter()
        .try_fold(5, |width, field| resources.checked_grid_add(width, field))?;
    let heading_width = if diagnostic {
        "reason: route_collision".len()
    } else {
        "relations:".len()
    };
    let width = rows.iter().flat_map(|row| &row.labels).try_fold(
        label_column.max(heading_width),
        |width, line| {
            Ok::<_, AsciiError>(width.max(resources.checked_grid_add(label_column, line.width())?))
        },
    )?;
    resources.charge_layout_work(resources.grid_extent(width, height)?.cells())?;
    let rows_resources = resources.scoped();
    let new_line = || StyledLine::with_resources(profile, &rows_resources);
    let mut lines = reserved(height)?;
    let mut heading = new_line();
    heading.try_push_role_text("relations:", AsciiColorRole::Section)?;
    lines.push(heading);
    if diagnostic {
        let mut line = new_line();
        line.try_push_role_text("reason: route_collision", AsciiColorRole::Diagnostic)?;
        lines.push(line);
    }
    let role = AsciiColorRole::EdgeLabel;
    for row in rows {
        let mut line = new_line();
        for (index, (field, width)) in row.fields.iter().zip(widths).enumerate() {
            line.try_push_safe_line(field, role)?;
            if index < 2 || !row.labels.is_empty() {
                line.try_push_role_repeat(
                    ' ',
                    width - field.width() + usize::from(index < 2),
                    role,
                )?;
            }
        }
        if let Some(first) = row.labels.first() {
            line.try_push_role_text(" : ", role)?;
            line.try_push_safe_line(first, role)?;
        }
        lines.push(line);
        for label in row.labels.iter().skip(1) {
            let mut continuation = new_line();
            continuation.try_push_role_repeat(' ', label_column, role)?;
            continuation.try_push_safe_line(label, role)?;
            lines.push(continuation);
        }
    }
    Ok(lines)
}

fn summary_endpoint(
    endpoint: ClassEndpoint<'_>,
    end: ClassEdgeEnd<'_>,
    profile: TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<SafeTextLine> {
    SafeTextLine::try_build(profile, resources, |builder| {
        let id = endpoint.id();
        match endpoint {
            ClassEndpoint::Note(note, ordinal) => {
                builder.push_static("note(index=")?;
                builder.push_decimal(ordinal)?;
                push_framed(builder, ", text(bytes=", &note.text)?;
                builder.push_static(")")?;
            }
            ClassEndpoint::Namespace(namespace) => {
                push_framed(builder, "namespaceId(bytes=", &namespace.id)?;
            }
            _ => push_framed(builder, "id(bytes=", id)?,
        }
        if end.authored_id != id
            && !matches!(endpoint, ClassEndpoint::Namespace(namespace) if end.authored_id == namespace.id)
        {
            push_framed(builder, " targetRef(bytes=", end.authored_id)?;
        }
        if let ClassEndpoint::Interface(interface, ordinal) = endpoint {
            push_framed(builder, " interfaceRef(id(bytes=", interface.id)?;
            push_framed(builder, " label(bytes=", &interface.label)?;
            push_framed(builder, " target(bytes=", &interface.class_id)?;
            builder.push_static(" ordinal=")?;
            builder.push_decimal(ordinal)?;
        }
        Ok(())
    })
}

fn push_framed(builder: &mut SafeLineBuilder<'_>, prefix: &str, value: &str) -> Result<()> {
    builder.push_static(prefix)?;
    builder.push_decimal(value.len())?;
    builder.push_static(")=")?;
    builder.push_quoted_text(value)
}

fn summary_connector(
    edge: &ClassEdge<'_>,
    profile: TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<SafeTextLine> {
    let [start, end] = edge.ends;
    SafeTextLine::try_build(profile, resources, |builder| {
        let labels = summary_multiplicity(start, profile, resources)?;
        if !labels.is_empty() {
            push_multiplicity(builder, start.authored_position, &labels)?;
            builder.push_static(" ")?;
        }
        builder.push_static(start.marker.summary_glyph(true))?;
        builder.push_static(if edge.stroke == GraphEdgeStroke::Dotted {
            ".."
        } else {
            "--"
        })?;
        builder.push_static(end.marker.summary_glyph(false))?;
        let labels = summary_multiplicity(end, profile, resources)?;
        if !labels.is_empty() {
            builder.push_static(" ")?;
            push_multiplicity(builder, end.authored_position, &labels)?;
        }
        Ok(())
    })
}

fn summary_multiplicity(
    end: ClassEdgeEnd<'_>,
    profile: TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<Vec<SafeTextLine>> {
    // An explicitly authored empty field is source metadata, even though it has no routed label.
    if end.multiplicity == Some("") {
        SafeTextLine::try_present_label_lines_with_authored_disclosure(
            "",
            "authored(bytes=",
            profile,
            resources,
        )
    } else {
        multiplicity_lines(end, profile, resources)
    }
}

fn push_multiplicity(
    builder: &mut SafeLineBuilder<'_>,
    position: usize,
    lines: &[SafeTextLine],
) -> Result<()> {
    builder.push_static(if position == 1 {
        "endpoint1=["
    } else {
        "endpoint2=["
    })?;
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            builder.push_static(", ")?;
        }
        push_quoted_line(builder, line)?;
    }
    builder.push_static("]")
}
