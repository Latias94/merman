use std::fmt::Write as _;

use euclid::default::Point2D;
use merman_model::{OperationPhase, families::git_graph::GitGraphDiagramModel};
use merman_render_core::{
    Bounds, Result,
    config::{ConfigLookup, config_f64, json_bool, value_at},
    number_format::canonical_number as fmt,
    resources::OperationWorkMeter,
    root_svg,
    svg_css::{
        CssSelectorDiagramId, FragmentDiagramId, SvgId, escape_css_identifier, scoped_drop_shadow,
    },
    svg_output::{BoundedSvgOutput, SvgOutput, XmlTextOutput},
    text::{TextMeasurer, svg_text_vertical_extents_px, svg_title_bbox_vertical_extents_px},
    theme_svg::viewport::TitleExtents,
    xml::{escape_attr, escape_attr_display, escape_xml},
};

pub(super) mod paint;
mod viewport;

use super::{
    GitGraphCssBinding, GitGraphDiagramLayout, GitGraphNativeStyle, GitGraphTypographyThemePlan,
    layout::resolve_gitgraph_title,
};
use paint::{
    BranchPaint, CommitGlyph, CommitLabelPaint, GitGraphPaint, Layer, NATIVE_REVERSE_STROKE_WIDTH,
    PaintCircle, TAG_HOLE_RADIUS, TagPaint, paint_gitgraph_geometry,
};
use viewport::{GitGraphViewport, LabelTransform};

/// Host-owned SVG ID, viewport policy, and operation budget for GitGraph.
pub struct GitGraphSvgContext<'a> {
    pub diagram_id: SvgId<'a>,
    pub viewport: root_svg::RootViewportContext<'a>,
    pub work_meter: &'a OperationWorkMeter,
}

#[derive(Default)]
struct GitGraphCss {
    css: String,
    defs: String,
}

enum GitGraphBranchLabelStyle<'a> {
    ScopedDropShadow(SvgId<'a>),
    Configured(String),
    None,
}

impl std::fmt::Display for GitGraphBranchLabelStyle<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ScopedDropShadow(diagram_id) => {
                write!(formatter, "filter:url(#{diagram_id}-drop-shadow)")
            }
            Self::Configured(filter) => {
                write!(formatter, "filter:{}", escape_attr_display(filter))
            }
            Self::None => Ok(()),
        }
    }
}

fn gitgraph_defs<I>(
    diagram_id: I,
    binding: &GitGraphCssBinding,
    gradient: Option<(&str, &str)>,
) -> String
where
    I: Copy + std::fmt::Display,
{
    let mut out = String::new();

    if let Some((gradient_start, gradient_stop)) = gradient {
        let _ = write!(
            &mut out,
            r#"<defs><linearGradient id="{}-gradient" gradientUnits="objectBoundingBox" x1="0%" y1="0%" x2="100%" y2="0%"><stop offset="0%" stop-color="{}" stop-opacity="1"/><stop offset="100%" stop-color="{}" stop-opacity="1"/></linearGradient></defs>"#,
            diagram_id,
            escape_attr_display(gradient_start),
            escape_attr_display(gradient_stop)
        );
    }

    if binding.look_is_neo && binding.use_redux_geometry {
        let filter_color = &binding.filter_color;
        let _ = write!(
            &mut out,
            r#"<defs><filter id="{}-drop-shadow" height="130%" width="130%"><feDropShadow dx="4" dy="4" stdDeviation="0" flood-opacity="0.06" flood-color="{}"/></filter></defs>"#,
            diagram_id,
            escape_attr_display(filter_color)
        );
    }

    out
}

fn gitgraph_css(
    diagram_id: &str,
    binding: &GitGraphCssBinding,
    typography_theme: &GitGraphTypographyThemePlan,
    work: &OperationWorkMeter,
) -> Result<GitGraphCss> {
    let id = escape_css_identifier(diagram_id);
    let fragment_id = FragmentDiagramId(diagram_id);
    let mut css_prefix = String::new();
    binding.common.write_prefix(&mut css_prefix, diagram_id)?;
    let mut root_rule = String::new();
    binding
        .common
        .write_root(&mut root_rule, diagram_id, diagram_id)?;
    let use_redux_geometry = binding.use_redux_geometry;
    let use_neo_theme = binding.sources.use_neo_theme;
    let use_color_gen = binding.sources.use_color_gen;

    let commit_label_font_size = typography_theme.commit_label_font_size_css();
    let tag_label_font_size = typography_theme.tag_label_font_size_css();
    let tag_label_color = &binding.tag_label_color;
    let theme_color_limit = binding.theme_color_limit;
    let stroke_width = &binding.stroke_width;
    let node_border = &binding.node_border;
    let main_bkg = &binding.main_bkg;
    let note_font_weight = &binding.note_font_weight;
    let note_font_weight_decl = if use_redux_geometry {
        format!("font-weight:{};", note_font_weight)
    } else {
        String::new()
    };
    let drop_shadow = &binding.drop_shadow;
    let use_gradient = binding.sources.use_gradient;
    // gitGraph owns its draw path instead of using rendering-util/render.ts, so it must append the
    // configured root gradient itself for every theme. Several classic themes enable gradients.
    let gradient = use_gradient.then(|| {
        let start = binding.gradient_start();
        (start, binding.gradient_stop(start))
    });
    let defs = gitgraph_defs(diagram_id, binding, gradient);
    let mut out = BoundedSvgOutput::new(work);
    out.push_str(&css_prefix);
    let _ = write!(
        &mut out,
        r#"#{} .commit-id,#{} .commit-msg,#{} .branch-label{{fill:lightgrey;color:lightgrey;font-family:'trebuchet ms',verdana,arial,sans-serif;font-family:{};}}"#,
        id,
        id,
        id,
        binding.common.font_family()
    );
    out.checkpoint()?;
    for i in 0..theme_color_limit {
        work.charge_emit_work(1)?;
        let paint = binding
            .numbered_paint(i)
            .expect("slot is within the GitGraph palette");
        let _ = write!(
            &mut out,
            "#{id} .branch-label{i}{{fill:{};{note_font_weight_decl}}}#{id} .commit{i}{{stroke:{};",
            paint.branch_text, paint.commit_stroke,
        );
        if let Some(fill) = paint.commit_fill {
            let _ = write!(&mut out, "fill:{fill};");
        }
        let _ = write!(
            &mut out,
            "}}#{id} .commit-highlight{i}{{stroke:{};fill:{};}}",
            paint.highlight_stroke, paint.highlight_fill,
        );
        if let Some(card) = paint.card {
            let _ = write!(&mut out, "#{id} .label{i}{{fill:{};", card.fill);
            if let Some(stroke) = card.stroke {
                let weight = if card.has_note_weight {
                    &note_font_weight_decl
                } else {
                    ""
                };
                let _ = write!(
                    &mut out,
                    "stroke:{stroke};stroke-width:{stroke_width};{weight}"
                );
            }
            out.push('}');
        }
        let _ = write!(
            &mut out,
            "#{id} .arrow{i}{{stroke:{};}}",
            paint.commit_stroke
        );
        let generated_bullets =
            use_color_gen && (i == 0 || (!use_neo_theme && !binding.sources.use_color_theme));
        if generated_bullets {
            let _ = write!(&mut out, "#{id} .commit-bullets{{fill:{node_border};}}");
            if !binding.sources.use_color_theme {
                let _ = write!(
                    &mut out,
                    "#{id} .commit-cherry-pick{i}{{stroke:{node_border};}}"
                );
            }
        }
        out.checkpoint()?;
        if use_color_gen && use_neo_theme && i == 0 && use_gradient {
            for label_i in 0..theme_color_limit {
                work.charge_emit_work(1)?;
                let _ = write!(
                    &mut out,
                    "#{id} .label{label_i}{{fill:{main_bkg};stroke:url(#{fragment_id}-gradient);stroke-width:{stroke_width};}}",
                );
                out.checkpoint()?;
            }
        }
    }
    let branch_dasharray = if use_color_gen { "4 2" } else { "2" };
    let commit_label_weight = typography_theme
        .commit_label_font_weight_css()
        .map(|weight| format!("font-weight:{weight};"))
        .unwrap_or_default();
    let (commit_label_bkg_fill, opacity) = binding.commit_label_backplate();
    let commit_label_bkg_opacity = opacity
        .map(|opacity| format!("opacity:{opacity};"))
        .unwrap_or_default();
    let (tag_label_bkg_fill, tag_label_bkg_stroke) = binding.tag_backplate();
    let tag_label_bkg_filter = if use_color_gen {
        format!("filter:{};", scoped_drop_shadow(fragment_id, drop_shadow))
    } else {
        String::new()
    };
    let state_fill = binding.commit_state_fill();
    let _ = write!(
        &mut out,
        r#"#{} .branch{{stroke-width:{};stroke:{};stroke-dasharray:{};}}#{} .arrow{{stroke-width:{};stroke-linecap:round;fill:none;}}#{} .commit-label{{font-size:{};fill:{};{}}}#{} .commit-label-bkg{{font-size:{};fill:{};{}}}#{} .tag-label{{font-size:{};fill:{};}}#{} .tag-label-bkg{{fill:{};stroke:{};{}}}#{} .tag-hole{{fill:{};}}#{} .commit-merge{{stroke:{};fill:{};}}#{} .commit-reverse{{stroke:{};fill:{};stroke-width:{};}}#{} .commit-highlight-outer{{}}#{} .commit-highlight-inner{{stroke:{};fill:{};}}#{} .gitTitleText{{text-anchor:middle;font-size:{}px;fill:{};}}"#,
        id,
        stroke_width,
        binding.branch_stroke(),
        branch_dasharray,
        id,
        binding.arrow_stroke_width(),
        id,
        commit_label_font_size,
        binding.commit_label_fill(),
        commit_label_weight,
        id,
        commit_label_font_size,
        commit_label_bkg_fill,
        commit_label_bkg_opacity,
        id,
        tag_label_font_size,
        tag_label_color,
        id,
        tag_label_bkg_fill,
        tag_label_bkg_stroke,
        tag_label_bkg_filter,
        id,
        binding.common.text_color(),
        id,
        state_fill,
        state_fill,
        id,
        state_fill,
        state_fill,
        binding.reverse_stroke_width(),
        id,
        id,
        state_fill,
        state_fill,
        id,
        fmt(typography_theme.title_font_size_px()),
        binding.common.text_color()
    );
    out.push_str(&root_rule);
    Ok(GitGraphCss {
        css: out.finish()?,
        defs,
    })
}

fn write_gitgraph_native_css(
    out: &mut impl SvgOutput,
    diagram_id: SvgId<'_>,
    typography: &GitGraphTypographyThemePlan,
    theme: &GitGraphNativeStyle,
) -> Result<()> {
    let id = CssSelectorDiagramId(diagram_id);
    let _ = write!(
        out,
        r#"#{id}{{font-family:{font};font-size:{size};font-weight:{weight};fill:{primary}}}
#{id} .branch{{stroke-width:{connector_width};stroke-dasharray:2}}
#{id} .arrow{{stroke-width:{connector_width};stroke-linecap:round;fill:none}}
#{id} .commit-label{{font-size:{commit_size};fill:{muted}}}
#{id} .commit-label-bkg{{fill:{node}}}
#{id} .tag-label{{font-size:{tag_size};fill:{callout_text}}}
#{id} .tag-label-bkg{{fill:{callout};stroke:{border};stroke-width:{border_width}}}
#{id} .tag-hole,#{id} .commit-merge,#{id} .commit-highlight-inner{{fill:{node}}}
#{id} .commit-reverse{{stroke:{node};stroke-width:{reverse_width};fill:none}}
#{id} .gitTitleText{{font-family:{title_font};font-size:{title_size}px;font-weight:{title_weight};fill:{title}}}"#,
        font = theme.body_font,
        size = typography.font_size_css(),
        weight = theme.label_weight,
        primary = theme.primary,
        connector_width = fmt(theme.connector_width),
        border_width = fmt(theme.stroke_width),
        reverse_width = fmt(NATIVE_REVERSE_STROKE_WIDTH),
        commit_size = typography.commit_label_font_size_css(),
        tag_size = typography.tag_label_font_size_css(),
        muted = theme.muted,
        node = theme.node,
        callout = theme.callout,
        callout_text = theme.callout_text,
        border = theme.border,
        title_font = theme.title_font,
        title_size = fmt(typography.title_font_size_px()),
        title_weight = theme.title_weight,
        title = theme.title,
    );
    for slot in 0..theme.data.ink.len() {
        let _ = write!(
            out,
            r#"#{id} .branch{slot},#{id} .arrow{slot}{{stroke:{ink}}}
#{id} .commit{slot},#{id} .commit-highlight{slot}{{fill:{ink};stroke:{ink}}}
#{id} .commit{slot}.commit-merge,#{id} .commit{slot}.commit-highlight-inner{{fill:{node}}}
#{id} .commit{slot}.commit-reverse{{stroke:{node};fill:none}}
#{id} .branchLabelBkg.label{slot}{{fill:{card}}}
#{id} .branch-label{slot}{{fill:{card_ink}}}"#,
            ink = theme.data.ink(slot),
            node = theme.node,
            card = theme.data.fill(slot),
            card_ink = theme.data.fill_ink(slot),
        );
        out.checkpoint()?;
    }
    out.checkpoint()
}

fn tag_polygon_points(points: [Point2D<f64>; 6]) -> String {
    let mut coords = String::new();
    for (index, point) in points.into_iter().enumerate() {
        if index > 0 {
            coords.push(' ');
        }
        let _ = write!(coords, "{} {}", fmt(point.x), fmt(point.y));
    }
    coords
}

/// Emits the complete GitGraph document before the facade's terminal policies.
pub fn render_gitgraph_diagram_svg_model(
    layout: &GitGraphDiagramLayout,
    model: &GitGraphDiagramModel,
    typography_theme: &GitGraphTypographyThemePlan,
    effective_config: &dyn ConfigLookup,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    context: &GitGraphSvgContext<'_>,
) -> Result<root_svg::RootedSvg> {
    merman_render_core::require_rough_svg(
        "gitGraph",
        merman_render_core::config::config_diagram_look(effective_config).is_hand_drawn(),
    )?;
    let diagram_title = resolve_gitgraph_title(model, diagram_title);
    let acc_title = model.acc_title.as_deref().filter(|s| !s.is_empty());
    let acc_descr = model.acc_descr.as_deref().filter(|s| !s.is_empty());

    render_gitgraph_diagram_svg_with_accessibility(
        layout,
        acc_title,
        acc_descr,
        typography_theme,
        effective_config,
        diagram_title,
        measurer,
        context,
    )
}

#[allow(
    clippy::too_many_arguments,
    reason = "The SVG writer takes layout, resolved styles, and accessibility text."
)]
fn render_gitgraph_diagram_svg_with_accessibility(
    layout: &GitGraphDiagramLayout,
    acc_title: Option<&str>,
    acc_descr: Option<&str>,
    typography_theme: &GitGraphTypographyThemePlan,
    effective_config: &dyn ConfigLookup,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    context: &GitGraphSvgContext<'_>,
) -> Result<root_svg::RootedSvg> {
    let diagram_id = context.diagram_id;

    let aria_title_id = acc_title.map(|_| format!("chart-title-{diagram_id}"));
    let aria_desc_id = acc_descr.map(|_| format!("chart-desc-{diagram_id}"));

    let use_max_width = gitgraph_use_max_width(effective_config);
    let mut out = BoundedSvgOutput::new(context.work_meter);
    let aria_describedby = aria_desc_id.as_deref();
    let aria_labelledby = aria_title_id.as_deref();
    let root_context = &context.viewport;
    let root_document = root_context.begin_document(
        &mut out,
        root_svg::DeferredRootSpec::mermaid(use_max_width),
        root_svg::RootChrome {
            aria_labelledby,
            aria_describedby,
            dom: root_svg::RootDomProfile {
                trailing_newline: false,
                ..Default::default()
            },
            ..root_svg::RootChrome::new(diagram_id, "gitGraph")
        },
    )?;
    context.work_meter.checkpoint(OperationPhase::Emit)?;

    if let Some(t) = acc_title {
        let _ = write!(
            &mut out,
            r#"<title id="chart-title-{diagram_id}">{}</title>"#,
            escape_xml(t)
        );
    }
    if let Some(d) = acc_descr {
        let _ = write!(
            &mut out,
            r#"<desc id="chart-desc-{diagram_id}">{}</desc>"#,
            escape_xml(d)
        );
    }
    out.checkpoint()?;

    let binding = typography_theme.css_binding();
    let use_redux_geometry = binding.use_redux_geometry;
    let native = typography_theme.native();
    let css = if native.is_some() {
        GitGraphCss::default()
    } else {
        gitgraph_css(
            diagram_id.semantic_str(),
            binding,
            typography_theme,
            context.work_meter,
        )?
    };
    out.push_str("<style>");
    {
        let mut css_out = XmlTextOutput::new(&mut out);
        if let Some(native) = native {
            write_gitgraph_native_css(&mut css_out, diagram_id, typography_theme, native)?;
        } else {
            css_out.push_str(&css.css);
        }
    }
    out.push_str("</style>");
    out.checkpoint()?;
    out.push_str(r#"<g/>"#);
    out.push_str(&css.defs);
    out.push_str(r#"<g class="commit-bullets"/>"#);
    out.push_str(r#"<g class="commit-labels"/>"#);
    out.checkpoint()?;

    let branch_label_style = if binding.look_is_neo && native.is_none() {
        if use_redux_geometry {
            GitGraphBranchLabelStyle::ScopedDropShadow(diagram_id)
        } else {
            GitGraphBranchLabelStyle::Configured(binding.drop_shadow.clone())
        }
    } else {
        GitGraphBranchLabelStyle::None
    };
    let branch_data_look = if binding.look_is_neo {
        r#" data-look="neo""#
    } else {
        ""
    };
    let vertical = matches!(layout.direction.as_str(), "TB" | "BT");
    let viewport = paint_gitgraph_geometry(
        layout,
        typography_theme,
        measurer,
        context.work_meter,
        |part| {
            match part {
                GitGraphPaint::Begin(layer) => out.push_str(match layer {
                    Layer::Branches => "<g>",
                    Layer::Arrows => r#"<g class="commit-arrows">"#,
                    Layer::Glyphs => r#"<g class="commit-bullets">"#,
                    Layer::Labels => r#"<g class="commit-labels">"#,
                }),
                GitGraphPaint::End => out.push_str("</g>"),
                GitGraphPaint::Branch(branch) => {
                    write_branch(&mut out, branch, branch_data_look, &branch_label_style)?
                }
                GitGraphPaint::Arrow { slot, path } => {
                    let d = escape_attr(path);
                    let _ = write!(&mut out, r#"<path d="{d}" class="arrow arrow{slot}"/>"#);
                }
                GitGraphPaint::Glyph { slot, id, glyph } => {
                    write_glyph(&mut out, glyph, id, slot, typography_theme)
                }
                GitGraphPaint::CommitLabel(label) => write_commit_label(&mut out, label, vertical),
                GitGraphPaint::Tag(tag) => write_tag(&mut out, tag),
            }
            out.checkpoint()
        },
    )?;
    let (root_spec, title) = finish_gitgraph_viewport(
        viewport,
        layout,
        typography_theme,
        effective_config,
        diagram_title,
        measurer,
    )?;
    let root_document = root_context.finish_document(&mut out, root_document, root_spec)?;
    if let Some(title) = title {
        let [x, y] = title.position;
        let _ = write!(
            &mut out,
            r#"<text text-anchor="middle" x="{x}" y="{y}" class="gitTitleText" xmlns="http://www.w3.org/2000/svg">{title}</text>"#,
            x = fmt(x),
            y = fmt(y),
            title = escape_xml(title.text),
        );
    }
    out.push_str("</svg>\n");
    root_document.complete(out.finish()?)
}

fn write_branch(
    out: &mut impl SvgOutput,
    branch: BranchPaint<'_>,
    data_look: &str,
    style: &GitGraphBranchLabelStyle<'_>,
) -> Result<()> {
    let [start, end] = branch.ends;
    let index = branch.color_index;
    let _ = write!(
        out,
        r#"<line x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}" class="branch branch{index}"/>"#,
        x1 = fmt(start.x),
        y1 = fmt(start.y),
        x2 = fmt(end.x),
        y2 = fmt(end.y),
    );
    out.checkpoint()?;
    let transform = branch
        .translation
        .map(|t| format!(r#" transform="translate({}, {})""#, fmt(t.x), fmt(t.y)))
        .unwrap_or_default();
    let _ = write!(
        out,
        r#"<rect{data_look} class="branchLabelBkg label{index}" style="{style}" rx="{radius}" ry="{radius}" x="{x}" y="{y}" width="{w}" height="{h}"{transform}/>"#,
        radius = fmt(branch.radius),
        x = fmt(branch.rect.origin.x),
        y = fmt(branch.rect.origin.y),
        w = fmt(branch.rect.size.x),
        h = fmt(branch.rect.size.y),
    );
    let _ = write!(
        out,
        r#"<g class="branchLabel"><g class="label branch-label{index}" transform="translate({x}, {y})"><text>"#,
        x = fmt(branch.text_origin.x),
        y = fmt(branch.text_origin.y),
    );
    for row in branch.rows {
        let _ = write!(
            out,
            r#"<tspan xml:space="preserve" dy="1em" x="0" class="row">{}</tspan>"#,
            escape_xml(row),
        );
        out.checkpoint()?;
    }
    out.push_str("</text></g></g>");
    Ok(())
}

fn write_glyph<Output: SvgOutput>(
    out: &mut Output,
    glyph: CommitGlyph,
    id: &str,
    slot: usize,
    typography: &GitGraphTypographyThemePlan,
) {
    let id = escape_attr(id);
    let circle =
        |out: &mut Output, circle: PaintCircle, class: std::fmt::Arguments<'_>, fill: &str| {
            let _ = write!(
                out,
                r#"<circle cx="{x}" cy="{y}" r="{r}" class="commit {class}"{fill}/>"#,
                x = fmt(circle.center.x),
                y = fmt(circle.center.y),
                r = fmt(circle.radius),
            );
        };
    match glyph {
        CommitGlyph::Normal(outer) => circle(out, outer, format_args!("{id} commit{slot}"), ""),
        CommitGlyph::Merge(outer, inner) => {
            circle(out, outer, format_args!("{id} commit{slot}"), "");
            circle(
                out,
                inner,
                format_args!("commit-merge {id} commit{slot}"),
                "",
            );
        }
        CommitGlyph::Reverse(outer, [first, second]) => {
            circle(out, outer, format_args!("{id} commit{slot}"), "");
            let _ = write!(
                out,
                r#"<path d="M {},{}L{},{}M {},{}L{},{}" class="commit commit-reverse {id} commit{slot}"/>"#,
                fmt(first[0].x),
                fmt(first[0].y),
                fmt(first[1].x),
                fmt(first[1].y),
                fmt(second[0].x),
                fmt(second[0].y),
                fmt(second[1].x),
                fmt(second[1].y),
            );
        }
        CommitGlyph::Highlight(outer, inner) => {
            for (rect, class) in [
                (
                    outer,
                    format!("commit-highlight{slot} commit-highlight-outer"),
                ),
                (inner, format!("commit{slot} commit-highlight-inner")),
            ] {
                let _ = write!(
                    out,
                    r#"<rect x="{x}" y="{y}" width="{size}" height="{size}" class="commit {id} {class}"/>"#,
                    x = fmt(rect.origin.x),
                    y = fmt(rect.origin.y),
                    size = fmt(rect.size.x),
                );
            }
        }
        CommitGlyph::CherryPick(outer, dots, lines) => {
            let native = typography.native();
            let native_detail = native.map(|theme| theme.node.to_string());
            let detail = native_detail
                .as_deref()
                .unwrap_or_else(|| typography.css_binding().cherry_pick_detail());
            let fill = native
                .map(|theme| format!(r#" fill="{}""#, theme.data.ink(slot)))
                .unwrap_or_default();
            circle(out, outer, format_args!("{id} commit-cherry-pick"), &fill);
            for dot in dots {
                let _ = write!(
                    out,
                    r#"<circle cx="{x}" cy="{y}" r="{r}" fill="{detail}" class="commit {id} commit-cherry-pick"/>"#,
                    x = fmt(dot.center.x),
                    y = fmt(dot.center.y),
                    r = fmt(dot.radius),
                );
            }
            for [start, tip] in lines {
                let _ = write!(
                    out,
                    r#"<line x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}" stroke="{detail}" class="commit {id} commit-cherry-pick"/>"#,
                    x1 = fmt(start.x),
                    y1 = fmt(start.y),
                    x2 = fmt(tip.x),
                    y2 = fmt(tip.y),
                );
            }
        }
    }
}

fn write_commit_label(out: &mut impl SvgOutput, label: CommitLabelPaint<'_>, vertical: bool) {
    let transform = label.transform.rotation.map(|(degrees, pivot)| {
        let rotate = format!("rotate({degrees}, {}, {})", fmt(pivot.x), fmt(pivot.y));
        if vertical {
            rotate
        } else {
            let t = label.transform.translation;
            format!("translate({}, {}) {rotate}", fmt(t.x), fmt(t.y))
        }
    });
    let attr = transform
        .as_ref()
        .map(|t| format!(r#" transform="{t}""#))
        .unwrap_or_default();
    let (group_transform, item_transform) = if vertical {
        ("", attr.as_str())
    } else {
        (attr.as_str(), "")
    };
    let _ = write!(
        out,
        r#"<g{group_transform}><rect class="commit-label-bkg" x="{x}" y="{y}" width="{w}" height="{h}"{item_transform}/><text class="commit-label" x="{tx}" y="{ty}"{item_transform}>{text}</text></g>"#,
        x = fmt(label.rect.origin.x),
        y = fmt(label.rect.origin.y),
        w = fmt(label.rect.size.x),
        h = fmt(label.rect.size.y),
        tx = fmt(label.position.x),
        ty = fmt(label.position.y),
        text = escape_xml(label.text),
    );
}

fn write_tag(out: &mut impl SvgOutput, tag: TagPaint<'_>) {
    let attr = |transform: LabelTransform| {
        transform
            .rotation
            .map(|(degrees, pivot)| {
                let t = transform.translation;
                format!(
                    r#" transform="translate({},{}) rotate({degrees}, {},{})""#,
                    fmt(t.x),
                    fmt(t.y),
                    fmt(pivot.x),
                    fmt(pivot.y),
                )
            })
            .unwrap_or_default()
    };
    let t = attr(tag.transform);
    let tt = attr(tag.text_transform);
    let _ = write!(
        out,
        r#"<polygon class="tag-label-bkg" points="{pts}"{t}/><circle cy="{cy}" cx="{cx}" r="{r}" class="tag-hole"{t}/><text y="{y}" class="tag-label" x="{x}"{tt}>{text}</text>"#,
        pts = tag_polygon_points(tag.points),
        cy = fmt(tag.hole.y),
        cx = fmt(tag.hole.x),
        r = fmt(TAG_HOLE_RADIUS),
        y = fmt(tag.position.y),
        x = fmt(tag.position.x),
        text = escape_xml(tag.text),
    );
}

fn gitgraph_use_max_width(config: &dyn ConfigLookup) -> bool {
    value_at(config, &["gitGraph", "useMaxWidth"])
        .and_then(json_bool)
        .unwrap_or(true)
}

pub(super) struct TitlePaint<'a> {
    pub(super) text: &'a str,
    pub(super) position: [f64; 2],
}

pub(super) fn finish_gitgraph_viewport<'a>(
    viewport: GitGraphViewport<'_>,
    layout: &GitGraphDiagramLayout,
    typography_theme: &GitGraphTypographyThemePlan,
    effective_config: &dyn ConfigLookup,
    title: Option<&'a str>,
    measurer: &dyn TextMeasurer,
) -> Result<(root_svg::RootViewportSpec, Option<TitlePaint<'a>>)> {
    let title_top_margin =
        config_f64(effective_config, &["gitGraph", "titleTopMargin"]).unwrap_or(25.0);
    let mut fallback = layout.bounds.clone().unwrap_or(Bounds {
        min_x: 0.0,
        min_y: 0.0,
        max_x: 100.0,
        max_y: 100.0,
    });
    fallback.max_x = fallback.min_x + (fallback.max_x - fallback.min_x).max(1.0);
    fallback.max_y = fallback.min_y + (fallback.max_y - fallback.min_y).max(1.0);
    let title_ink = title.map(|title| {
        let title_style = typography_theme.title_style();
        let (left, right) = measurer.measure_svg_title_bbox_x(title, &title_style);
        let (ascent, descent) = svg_text_vertical_extents_px(
            measurer,
            title,
            &title_style,
            svg_title_bbox_vertical_extents_px(&title_style),
        );
        TitleExtents {
            left,
            right,
            ascent,
            descent,
        }
    });
    let (b, title_anchor) = viewport.finish(fallback, title_ink, title_top_margin)?;

    let diagram_padding =
        config_f64(effective_config, &["gitGraph", "diagramPadding"]).unwrap_or(8.0);
    let root_bounds = root_svg::DiagramBounds::from_view_box(
        b.min_x - diagram_padding,
        b.min_y - diagram_padding,
        b.max_x - b.min_x + 2.0 * diagram_padding,
        b.max_y - b.min_y + 2.0 * diagram_padding,
    );
    let spec =
        root_svg::RootViewportSpec::mermaid(root_bounds, gitgraph_use_max_width(effective_config))
            .with_max_width(root_svg::RootMaxWidth::SvgNumber(root_bounds.width));
    let title = title
        .zip(title_anchor)
        .map(|(text, position)| TitlePaint { text, position });
    Ok((spec, title))
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::family::DiagramFamilyId;

    use crate::gitgraph::{
        GitGraphArrowLayout, GitGraphBranchLayout, GitGraphCommitLayout,
        tags::{gitgraph_commit_tag_label_height_px, gitgraph_commit_tag_label_width_px},
    };
    use merman_render_core::Error;
    use merman_render_core::resources::{
        RenderResourcePolicy, ResourceLimitCause, ResourceLimitId, ResourceLimitPhase,
    };
    use merman_render_core::svg_css::SvgDiagramIdProjection;
    use serde_json::json;
    use std::cell::RefCell;

    fn gitgraph_css(diagram_id: &str, typography: &GitGraphTypographyThemePlan) -> GitGraphCss {
        super::gitgraph_css(
            diagram_id,
            typography.css_binding(),
            typography,
            &merman_render_core::resources::OperationWorkMeter::new(
                RenderResourcePolicy::unbounded_for_trusted_input(),
            ),
        )
        .unwrap()
    }

    fn typography_plan(config: &serde_json::Value) -> GitGraphTypographyThemePlan {
        GitGraphTypographyThemePlan::resolve(&crate::gitgraph::test_config(config.clone()))
    }

    fn lr_merge_layout(commit_y: f64) -> GitGraphDiagramLayout {
        GitGraphDiagramLayout {
            bounds: Some(Bounds {
                min_x: -100.0,
                min_y: -50.0,
                max_x: 100.0,
                max_y: 50.0,
            }),
            direction: "LR".to_string(),
            rotate_commit_label: true,
            show_branches: true,
            show_commit_label: false,
            parallel_commits: false,
            diagram_padding: 8.0,
            max_pos: 100.0,
            branches: vec![GitGraphBranchLayout {
                name: "main".to_string(),
                index: 0,
                pos: 0.0,
                bbox_width: 35.25,
                bbox_height: 19.0,
            }],
            commits: vec![GitGraphCommitLayout {
                id: "merge".to_string(),
                message: "merge".to_string(),
                seq: 0,
                commit_type: 3,
                custom_type: None,
                custom_id: Some(false),
                tags: Vec::new(),
                parents: Vec::new(),
                branch: "main".to_string(),
                pos: 0.0,
                pos_with_offset: 10.0,
                x: 10.0,
                y: commit_y,
            }],
            arrows: Vec::new(),
        }
    }

    struct FixtureBranchMeasurer;

    impl merman_render_core::text::TextMeasurer for FixtureBranchMeasurer {
        fn measure(
            &self,
            text: &str,
            style: &merman_render_core::text::TextStyle,
        ) -> merman_render_core::text::TextMetrics {
            merman_render_core::text::TextMeasurer::measure(
                &merman_render_core::text::DeterministicTextMeasurer::default(),
                text,
                style,
            )
        }

        fn measure_svg_preserved_tspan_text_bbox_width_px(
            &self,
            text: &str,
            style: &merman_render_core::text::TextStyle,
        ) -> f64 {
            if text == "main" {
                35.25
            } else {
                merman_render_core::text::TextMeasurer::measure_svg_preserved_tspan_text_bbox_width_px(
                    &merman_render_core::text::DeterministicTextMeasurer::default(),
                    text,
                    style,
                )
            }
        }

        fn measure_svg_tspan_text_bbox_height_px(
            &self,
            text: &str,
            style: &merman_render_core::text::TextStyle,
        ) -> f64 {
            if text == "main" {
                19.0
            } else {
                merman_render_core::text::TextMeasurer::measure_svg_tspan_text_bbox_height_px(
                    &merman_render_core::text::DeterministicTextMeasurer::default(),
                    text,
                    style,
                )
            }
        }
    }

    fn with_test_context<T>(
        policy: RenderResourcePolicy,
        render: impl FnOnce(&GitGraphSvgContext<'_>) -> T,
    ) -> T {
        let work = OperationWorkMeter::new(policy);
        let projection = SvgDiagramIdProjection::new(&work);
        let diagram_id = SvgId::new("merman").unwrap().with_projection(&projection);
        render(&GitGraphSvgContext {
            diagram_id,
            viewport: root_svg::RootViewportContext::new(DiagramFamilyId::GIT_GRAPH, diagram_id),
            work_meter: &work,
        })
    }

    fn render_geometry_fixture(
        layout: &GitGraphDiagramLayout,
        config: &serde_json::Value,
    ) -> String {
        render_geometry_fixture_with_policy(
            layout,
            config,
            RenderResourcePolicy::unbounded_for_trusted_input(),
        )
        .expect("render gitGraph SVG")
        .into_string_for(DiagramFamilyId::GIT_GRAPH)
        .expect("gitGraph root provenance")
    }

    fn render_geometry_fixture_with_policy(
        layout: &GitGraphDiagramLayout,
        config: &serde_json::Value,
        policy: RenderResourcePolicy,
    ) -> Result<root_svg::RootedSvg> {
        let typography_theme = typography_plan(config);
        with_test_context(policy, |context| {
            render_gitgraph_diagram_svg_with_accessibility(
                layout,
                None,
                None,
                &typography_theme,
                config,
                None,
                &FixtureBranchMeasurer,
                context,
            )
        })
    }

    #[test]
    fn classic_viewport_matches_the_legacy_scan_for_rotated_paint_and_signed_padding() {
        for direction in ["LR", "TB", "BT"] {
            let mut layout = lr_merge_layout(30.25);
            layout.direction = direction.to_string();
            layout.max_pos = 360.000_000_5;
            layout.show_commit_label = true;
            let template = layout.commits[0].clone();
            layout.commits = (0..5)
                .map(|kind| {
                    let pos = 40.125 + 20.5 * f64::from(kind);
                    GitGraphCommitLayout {
                        id: format!("commit & {kind}"),
                        commit_type: kind.into(),
                        custom_id: Some(true),
                        tags: vec!["wide release tag".to_string(), "v1".to_string()],
                        pos,
                        pos_with_offset: pos + 10.0,
                        x: if direction == "LR" { pos + 10.0 } else { 0.0 },
                        y: if direction == "LR" { 30.25 } else { pos + 10.0 },
                        ..template.clone()
                    }
                })
                .collect();
            layout.arrows.push(GitGraphArrowLayout {
                from: layout.commits[0].id.clone(),
                to: layout.commits[1].id.clone(),
                class_index: 0,
                d: "M 0 50 C -100 -40 30 -120 25 50 A 15 15, 0, 0, 1, 40 65".to_string(),
            });
            for theme in ["default", "redux"] {
                for padding in [-2.5, 0.0, 8.0] {
                    let svg = render_geometry_fixture(
                        &layout,
                        &json!({"theme": theme, "gitGraph": {"diagramPadding": padding}}),
                    );
                    let mut legacy =
                        merman_render_core::svg_bounds::svg_emitted_bounds_from_svg(&svg)
                            .expect("legacy emitted geometry");
                    // The old renderer also unioned raw branch endpoints after the scan.
                    if direction == "LR" {
                        legacy.max_x = legacy.max_x.max(layout.max_pos);
                    } else {
                        legacy.max_y = legacy.max_y.max(layout.max_pos);
                    }
                    let expected = format!(
                        "{} {} {} {}",
                        fmt(legacy.min_x - padding),
                        fmt(legacy.min_y - padding),
                        fmt(legacy.max_x - legacy.min_x + 2.0 * padding),
                        fmt(legacy.max_y - legacy.min_y + 2.0 * padding),
                    );
                    let doc = roxmltree::Document::parse(&svg).unwrap();
                    assert_eq!(
                        doc.root_element().attribute("viewBox"),
                        Some(expected.as_str()),
                        "{direction} {theme} {padding}"
                    );
                }
            }
        }
    }

    #[test]
    fn gitgraph_signed_padding_retains_root_geometry_validation() {
        let layout = lr_merge_layout(-2.0);
        for padding in [f64::MAX, -f64::MAX] {
            let error = match render_geometry_fixture_with_policy(
                &layout,
                &json!({"gitGraph": {"diagramPadding": padding}}),
                RenderResourcePolicy::unbounded_for_trusted_input(),
            ) {
                Ok(_) => panic!("overflowing padding must fail root SVG validation"),
                Err(error) => error,
            };
            assert!(error.to_string().contains("must be finite"), "{error}");
        }
    }

    #[test]
    fn gitgraph_family_svg_accepts_exact_max_svg_bytes_and_rejects_one_byte_less() {
        let layout = lr_merge_layout(-2.0);
        let config = json!({});
        let baseline = render_geometry_fixture_with_policy(
            &layout,
            &config,
            RenderResourcePolicy::unbounded_for_trusted_input(),
        )
        .expect("render unbounded gitGraph SVG");
        let exact_bytes = baseline.len();
        assert!(exact_bytes > 1);

        let exact = render_geometry_fixture_with_policy(
            &layout,
            &config,
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxSvgBytes, exact_bytes)
                .expect("valid exact gitGraph SVG ceiling"),
        )
        .expect("exact gitGraph SVG ceiling must succeed");
        assert_eq!(exact.as_bytes(), baseline.as_bytes());

        let below_exact = exact_bytes - 1;
        let error = render_geometry_fixture_with_policy(
            &layout,
            &config,
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxSvgBytes, below_exact)
                .expect("valid below-exact gitGraph SVG ceiling"),
        )
        .expect_err("one byte below the gitGraph SVG size must fail");
        let Error::ResourceLimitExceeded(limit) = error else {
            panic!("expected gitGraph MaxSvgBytes rejection, got {error}");
        };
        assert_eq!(limit.cause, ResourceLimitCause::Ceiling);
        assert_eq!(limit.phase, ResourceLimitPhase::SvgOutput);
        assert_eq!(limit.limit, ResourceLimitId::MaxSvgBytes.as_str());
        assert_eq!(limit.max, below_exact);
        assert!(limit.actual > limit.max);
    }

    #[test]
    fn gitgraph_palette_css_reports_svg_byte_limit_before_work_limit() {
        let layout = lr_merge_layout(-2.0);
        for (theme, use_gradient) in [("redux-color", false), ("neo", true)] {
            let config = json!({
                "theme": theme,
                "themeVariables": {
                    "THEME_COLOR_LIMIT": 1_000_000_000,
                    "useGradient": use_gradient
                }
            });
            // Both cases are bounded even if CSS generation fails to stop at the byte ceiling.
            // Neo exhausts bytes inside its gradient loop; Redux does so in the outer loop.
            let max_svg_bytes = 16_384;
            let policy = RenderResourcePolicy::interactive()
                .with_limit(ResourceLimitId::MaxSvgBytes, max_svg_bytes)
                .expect("valid GitGraph SVG byte ceiling")
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 1_000)
                .expect("valid GitGraph work ceiling");
            let error = render_geometry_fixture_with_policy(&layout, &config, policy)
                .expect_err("enormous GitGraph palette must fail at the SVG byte ceiling");
            let Error::ResourceLimitExceeded(limit) = error else {
                panic!("expected {theme} MaxSvgBytes rejection, got {error}");
            };
            assert_eq!(limit.cause, ResourceLimitCause::Ceiling, "{theme}");
            assert_eq!(limit.phase, ResourceLimitPhase::SvgOutput, "{theme}");
            assert_eq!(
                limit.limit,
                ResourceLimitId::MaxSvgBytes.as_str(),
                "{theme}"
            );
            assert_eq!(limit.max, max_svg_bytes, "{theme}");
            assert!(limit.actual > limit.max, "{theme}");
        }
    }

    #[test]
    fn commit_and_tag_measurements_route_raw_width_and_shape_specific_height() {
        struct OperationProbe;

        impl merman_render_core::text::TextMeasurer for OperationProbe {
            fn measure(
                &self,
                _text: &str,
                _style: &merman_render_core::text::TextStyle,
            ) -> merman_render_core::text::TextMetrics {
                merman_render_core::text::TextMetrics {
                    width: 0.0,
                    height: 0.0,
                    line_count: 1,
                }
            }

            fn measure_svg_raw_text_bbox_width_px(
                &self,
                _text: &str,
                _style: &merman_render_core::text::TextStyle,
            ) -> f64 {
                41.25
            }

            fn measure_svg_simple_text_bbox_height_px(
                &self,
                _text: &str,
                _style: &merman_render_core::text::TextStyle,
            ) -> f64 {
                7.75
            }

            fn measure_svg_tspan_text_bbox_height_px(
                &self,
                _text: &str,
                _style: &merman_render_core::text::TextStyle,
            ) -> f64 {
                22.5
            }
        }

        let style = merman_render_core::text::TextStyle {
            font_family: Some("\"trebuchet ms\", verdana, arial, sans-serif".to_string()),
            font_size: 10.0,
            font_weight: None,
            font_style: None,
        };

        for label in ["1-abcdefg", "A", "MyTag"] {
            assert_eq!(
                gitgraph_commit_tag_label_width_px(&OperationProbe, label, &style),
                41.25
            );
            assert_eq!(
                gitgraph_commit_tag_label_height_px(&OperationProbe, label, &style),
                7.75
            );
            let larger_style = merman_render_core::text::TextStyle {
                font_size: 18.0,
                ..style.clone()
            };
            assert_eq!(
                gitgraph_commit_tag_label_height_px(&OperationProbe, label, &larger_style),
                22.5
            );
        }
    }

    #[test]
    fn gitgraph_deferred_root_is_fully_finalized() {
        let svg = render_geometry_fixture(&lr_merge_layout(-2.0), &json!({}));
        let root_open = svg.split_once('>').expect("root SVG opening tag").0;
        let view_box = root_open
            .split_once(r#"viewBox=""#)
            .and_then(|(_, tail)| tail.split_once('"'))
            .map(|(value, _)| value)
            .expect("root viewBox");
        let view_box_width = view_box
            .split_whitespace()
            .nth(2)
            .expect("root viewBox width");

        assert!(root_open.contains(r#"width="100%""#), "{root_open}");
        assert!(
            root_open.contains(&format!("max-width: {view_box_width}px;")),
            "{root_open}"
        );
        assert!(!root_open.contains("__MERMAN_ROOT_"), "{root_open}");
        assert!(!svg.contains("__MERMAID_GITGRAPH_TITLE_X__"), "{svg}");
    }

    #[test]
    fn gitgraph_typed_body_title_renders_and_overrides_metadata_title() {
        let model = merman_model::families::git_graph::GitGraphDiagramModel {
            diagram_type: "gitGraph".to_string(),
            commits: Vec::new(),
            branches: Vec::new(),
            current_branch: "main".to_string(),
            direction: "LR".to_string(),
            title: Some("Body & Title".to_string()),
            acc_title: None,
            acc_descr: None,
            warning_facts: Vec::new(),
        };

        let layout = lr_merge_layout(-2.0);
        let config = json!({});
        let typography_theme = typography_plan(&config);
        let svg = with_test_context(RenderResourcePolicy::interactive(), |context| {
            render_gitgraph_diagram_svg_model(
                &layout,
                &model,
                &typography_theme,
                &config,
                Some("Metadata Title"),
                &merman_render_core::text::DeterministicTextMeasurer::default(),
                context,
            )
        })
        .expect("render typed gitGraph SVG");

        assert!(svg.contains(
            r#"class="gitTitleText" xmlns="http://www.w3.org/2000/svg">Body &amp; Title</text>"#
        ));
        assert!(!svg.contains("Metadata Title"));
    }

    #[test]
    fn gitgraph_commit_tag_and_title_measurements_share_the_resolved_family_plan() {
        #[derive(Default)]
        struct RecordingMeasurer {
            calls: RefCell<Vec<(String, merman_render_core::text::TextStyle)>>,
        }

        impl TextMeasurer for RecordingMeasurer {
            fn measure(
                &self,
                text: &str,
                style: &merman_render_core::text::TextStyle,
            ) -> merman_render_core::text::TextMetrics {
                self.calls
                    .borrow_mut()
                    .push((text.to_string(), style.clone()));
                merman_render_core::text::TextMetrics {
                    width: 40.0,
                    height: 12.0,
                    line_count: 1,
                }
            }
        }

        let mut layout = lr_merge_layout(-2.0);
        layout.show_commit_label = true;
        layout.commits[0].id = "1".to_string();
        layout.commits[0].commit_type = 0;
        layout.commits[0].tags = vec!["v1".to_string()];
        let config = json!({
            "themeVariables": {
                "fontFamily": "GitGraphMeasure",
                "fontSize": "23px",
                "commitLabelFontSize": "inherit",
                "tagLabelFontSize": "150%"
            }
        });
        let typography_theme = typography_plan(&config);
        let css = gitgraph_css("git-measure", &typography_theme).css;
        assert!(css.contains(
            "#git-measure .commit-id,#git-measure .commit-msg,#git-measure .branch-label{fill:lightgrey;color:lightgrey;font-family:'trebuchet ms',verdana,arial,sans-serif;font-family:GitGraphMeasure;}"
        ));
        let measurer = RecordingMeasurer::default();

        with_test_context(RenderResourcePolicy::interactive(), |context| {
            render_gitgraph_diagram_svg_with_accessibility(
                &layout,
                None,
                None,
                &typography_theme,
                &config,
                Some("Graph title"),
                &measurer,
                context,
            )
        })
        .expect("render GitGraph measurement fixture");

        let calls = measurer.calls.borrow();
        for (text, expected_size) in [("1", 23.0), ("v1", 34.5), ("Graph title", 18.0)] {
            assert!(
                calls.iter().any(|(measured, style)| {
                    measured == text
                        && style.font_family.as_deref() == Some("GitGraphMeasure")
                        && style.font_size == expected_size
                }),
                "missing exact measurement style for {text}: {calls:?}"
            );
        }
        assert!(calls.iter().all(|(_, style)| {
            style.font_family.as_deref() == Some("GitGraphMeasure")
                && matches!(style.font_size, 18.0 | 23.0 | 34.5)
        }));
    }

    #[test]
    fn gitgraph_css_includes_mermaid_11_15_branch_theme_rules() {
        let config = json!({});
        let typography_theme = typography_plan(&config);
        let css = gitgraph_css("git", &typography_theme).css;

        assert!(css.contains(
            "#git .commit-id,#git .commit-msg,#git .branch-label{fill:lightgrey;color:lightgrey;font-family:'trebuchet ms',verdana,arial,sans-serif;font-family:\"trebuchet ms\",verdana,arial,sans-serif;}"
        ));
        assert!(!css.contains("font-family:var(--mermaid-font-family)"));
        assert!(css.contains("#git .branch-label0{fill:#ffffff;}"));
        assert!(css.contains(
            "#git .commit0{stroke:hsl(240, 100%, 46.2745098039%);fill:hsl(240, 100%, 46.2745098039%);}"
        ));
        assert!(css.contains("#git .label0{fill:hsl(240, 100%, 46.2745098039%);}"));
        assert!(css.contains("#git .arrow0{stroke:hsl(240, 100%, 46.2745098039%);}"));
        assert!(css.contains("#git .commit-merge{stroke:#ECECFF;fill:#ECECFF;}"));
        assert!(css.contains("#git .commit-highlight-inner{stroke:#ECECFF;fill:#ECECFF;}"));
    }

    #[test]
    fn gitgraph_css_uses_redux_geometry_theme_rules() {
        let config = json!({
            "theme": "redux",
            "themeVariables": {
                "nodeBorder": "#101010",
                "mainBkg": "#ffffff",
                "strokeWidth": 2,
                "noteFontWeight": 600,
                "commitLineColor": "#202020"
            }
        });
        let typography_theme = typography_plan(&config);
        let css = gitgraph_css("git", &typography_theme);

        assert!(css.defs.is_empty());
        assert!(
            css.css
                .contains("#git .branch-label0{fill:#101010;font-weight:600;}")
        );
        assert!(css.css.contains("#git .commit0{stroke:#101010;}"));
        assert!(
            css.css.contains(
                "#git .label0{fill:#ffffff;stroke:#101010;stroke-width:2;font-weight:600;}"
            )
        );
        assert!(
            css.css
                .contains("#git .branch{stroke-width:2;stroke:#202020;stroke-dasharray:4 2;}")
        );
        assert!(
            css.css
                .contains("#git .arrow{stroke-width:2;stroke-linecap:round;fill:none;}")
        );
        assert!(
            css.css
                .contains("#git .commit-label{font-size:10px;fill:#101010;font-weight:600;}")
        );
        assert!(
            css.css
                .contains("#git .commit-label-bkg{font-size:10px;fill:transparent;}")
        );
        assert!(
            css.css
                .contains("#git .commit-merge{stroke:#ffffff;fill:#ffffff;}")
        );
        assert!(
            css.css
                .contains("#git .commit-reverse{stroke:#ffffff;fill:#ffffff;stroke-width:2;}")
        );
    }

    #[test]
    fn prepared_palette_preserves_selector_range_and_filtered_array_order() {
        let config = json!({
            "theme": "redux-color",
            "themeVariables": {
                "THEME_COLOR_LIMIT": 64.8,
                "borderColorArray": [null, "red", 7, "blue"],
                "nodeBorder": "black"
            }
        });
        let typography = typography_plan(&config);
        let css = gitgraph_css("git", &typography);
        assert!(css.css.contains("#git .commit1{stroke:blue;fill:blue;}"));
        assert!(css.css.contains("#git .commit63{stroke:blue;fill:blue;}"));
        assert!(css.css.contains("#git .commit64{stroke:red;fill:red;}"));
        assert!(!css.css.contains("#git .commit65{"));

        let config = json!({"themeVariables": {"THEME_COLOR_LIMIT": 8.9, "git0": "var(--slot0)"}});
        let typography = typography_plan(&config);
        let css = gitgraph_css("git", &typography);
        assert!(
            css.css
                .contains("#git .commit0{stroke:var(--slot0);fill:var(--slot0);}")
        );
        assert!(css.css.contains("#git .commit7{"));
        assert!(!css.css.contains("#git .commit8{"));
        assert!(!css.css.contains("#git .commit9{"));
    }

    #[test]
    fn prepared_gradient_preserves_missing_and_authored_empty_start() {
        let config = json!({
            "look": "neo", "theme": "redux",
            "themeVariables": {"useGradient": true, "filterColor": "var(--shadow)"}
        });
        let typography = typography_plan(&config);
        let defs = gitgraph_css("git", &typography).defs;
        assert!(defs.contains("stop-color=\"#9370DB\""));
        assert!(defs.contains("flood-color=\"var(--shadow)\""));

        let config = json!({
            "theme": "neo",
            "themeVariables": {"useGradient": true, "gradientStart": "", "gradientStop": "currentColor"}
        });
        let typography = typography_plan(&config);
        let defs = gitgraph_css("git", &typography).defs;
        assert!(defs.contains("stop-color=\"\""));
        assert!(defs.contains("stop-color=\"currentColor\""));
        assert!(!defs.contains("<filter"));
    }

    #[test]
    fn prepared_gradient_preserves_coerced_boolean_defs_and_css() {
        for (value, enabled) in [
            (json!(true), true),
            (json!("true"), true),
            (json!(" YES "), true),
            (json!("on"), true),
            (json!("1"), true),
            (json!(2), true),
            (json!(-1), true),
            (json!(false), false),
            (json!("false"), false),
            (json!(" OFF "), false),
            (json!("no"), false),
            (json!("0"), false),
            (json!(0), false),
            (json!("unknown"), false),
            (json!(1.5), false),
            (json!(null), false),
        ] {
            let config = json!({
                "theme": "neo",
                "themeVariables": {"useGradient": value, "mainBkg": "var(--background)"}
            });
            let typography = typography_plan(&config);
            let css = gitgraph_css("git", &typography);
            assert_eq!(css.defs.contains("<linearGradient"), enabled, "{value}");
            assert_eq!(
                css.css.contains("#git .label11{fill:var(--background);stroke:url(#git-gradient);stroke-width:1;}"),
                enabled,
                "{value}",
            );
        }
    }

    #[test]
    fn gitgraph_css_uses_redux_color_theme_rules() {
        let config = json!({
            "theme": "redux-color",
            "themeVariables": {
                "nodeBorder": "#101010",
                "mainBkg": "#ffffff",
                "strokeWidth": 2,
                "noteFontWeight": 600,
                "borderColorArray": ["#aa0000", "#00aa00"]
            }
        });
        let typography_theme = typography_plan(&config);
        let css = gitgraph_css("git", &typography_theme).css;

        assert!(css.contains("#git .commit0{stroke:#101010;}"));
        assert!(css.contains("#git .commit-highlight0{stroke:#101010;fill:#ffffff;}"));
        assert!(
            css.contains(
                "#git .label0{fill:#ffffff;stroke:#101010;stroke-width:2;font-weight:600;}"
            )
        );
        assert!(css.contains("#git .commit1{stroke:#00aa00;fill:#00aa00;}"));
        assert!(css.contains("#git .label1{fill:#00aa00;stroke:#00aa00;stroke-width:2;}"));
        assert!(css.contains("#git .arrow1{stroke:#00aa00;}"));
    }

    #[test]
    fn gitgraph_css_uses_neo_gradient_theme_rules() {
        let config = json!({
            "theme": "neo",
            "themeVariables": {
                "nodeBorder": "#101010",
                "mainBkg": "#ffffff",
                "strokeWidth": 2,
                "useGradient": true,
                "gradientStart": "#112233",
                "gradientStop": "#445566",
                "git1": "#00aa00",
                "gitInv1": "#aa00aa",
                "gitBranchLabel1": "#202020"
            }
        });
        let typography_theme = typography_plan(&config);
        let css = gitgraph_css("git", &typography_theme);

        assert!(
            css.defs
                .contains(r#"<defs><linearGradient id="git-gradient""#)
        );
        assert!(css.defs.contains(r##"stop-color="#112233""##));
        assert!(css.defs.contains(r##"stop-color="#445566""##));
        assert!(css.css.contains("#git .branch-label0{fill:#101010;}"));
        assert!(css.css.contains("#git .commit0{stroke:#101010;}"));
        assert!(css.css.contains("#git .commit-bullets{fill:#101010;}"));
        assert!(
            css.css
                .contains("#git .label0{fill:#ffffff;stroke:url(#git-gradient);stroke-width:2;}")
        );
        assert!(
            css.css
                .contains("#git .label11{fill:#ffffff;stroke:url(#git-gradient);stroke-width:2;}")
        );
        assert!(css.css.contains("#git .branch-label1{fill:#202020;}"));
        assert!(
            css.css
                .contains("#git .commit1{stroke:#00aa00;fill:#00aa00;}")
        );
        assert!(
            css.css
                .contains("#git .commit-highlight1{stroke:#aa00aa;fill:#aa00aa;}")
        );
    }

    #[test]
    fn gitgraph_render_uses_mermaid_11_16_lr_spine_and_merge_geometry() {
        let svg = render_geometry_fixture(&lr_merge_layout(-2.0), &json!({}));

        assert!(
            svg.contains(r#"<line x1="0" y1="-2" x2="100" y2="-2" class="branch branch0"/>"#),
            "{svg}"
        );
        assert!(svg.contains(
            r#"<rect class="branchLabelBkg label0" style="" rx="4" ry="4" x="-69.25" y="0.5" width="53.25" height="23" transform="translate(-19, -14)"/>"#
        ));
        assert!(
            svg.contains(r#"<g class="label branch-label0" transform="translate(-79.25, -13.5)">"#)
        );
        assert!(svg.contains(r#"<circle cx="10" cy="-2" r="10" class="commit merge commit0"/>"#));
        assert!(svg.contains(
            r#"<circle cx="10" cy="-2" r="6" class="commit commit-merge merge commit0"/>"#
        ));
    }

    #[test]
    fn gitgraph_render_uses_redux_geometry_and_neo_branch_filter() {
        let svg = render_geometry_fixture(
            &lr_merge_layout(7.0),
            &json!({
                "look": "neo",
                "theme": "redux",
                "themeVariables": {
                    "filterColor": "#123456"
                }
            }),
        );

        assert!(svg.contains(
            r##"<defs><filter id="merman-drop-shadow" height="130%" width="130%"><feDropShadow dx="4" dy="4" stdDeviation="0" flood-opacity="0.06" flood-color="#123456"/></filter></defs>"##
        ));
        assert!(
            svg.contains(r#"<line x1="0" y1="7" x2="100" y2="7" class="branch branch0"/>"#),
            "{svg}"
        );
        assert!(svg.contains(
            r#"<rect data-look="neo" class="branchLabelBkg label0" style="filter:url(#merman-drop-shadow)" rx="0" ry="0" x="-69.25" y="0.5" width="69.25" height="35" transform="translate(-19, -11)"/>"#
        ));
        assert!(
            svg.contains(r#"<g class="label branch-label0" transform="translate(-71.25, -4.5)">"#)
        );
        assert!(svg.contains(r#"<circle cx="10" cy="7" r="7" class="commit merge commit0"/>"#));
        assert!(svg.contains(
            r#"<circle cx="10" cy="7" r="5" class="commit commit-merge merge commit0"/>"#
        ));
    }

    #[test]
    fn gitgraph_defs_preserve_authored_whitespace_in_paint() {
        let start = "rgb(17\n34 51)";
        let stop = "var(--gradient-stop,\trgb(68 85 102))";
        let shadow = "rgb(18\t52 86)";
        let svg = render_geometry_fixture(
            &lr_merge_layout(7.0),
            &json!({
                "look": "neo",
                "theme": "redux",
                "themeVariables": {
                    "useGradient": true,
                    "gradientStart": start,
                    "gradientStop": stop,
                    "filterColor": shadow
                }
            }),
        );
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let stops: Vec<_> = doc
            .descendants()
            .filter(|node| node.has_tag_name("stop"))
            .filter_map(|node| node.attribute("stop-color"))
            .collect();
        assert_eq!(stops, [start, stop]);
        let filter = doc
            .descendants()
            .find(|node| node.has_tag_name("feDropShadow"))
            .unwrap();
        assert_eq!(filter.attribute("flood-color"), Some(shadow));
    }

    #[test]
    fn gitgraph_root_emits_gradient_for_non_neo_theme_when_enabled() {
        let layout = GitGraphDiagramLayout {
            bounds: Some(Bounds {
                min_x: 0.0,
                min_y: 0.0,
                max_x: 100.0,
                max_y: 100.0,
            }),
            direction: "LR".to_string(),
            rotate_commit_label: false,
            show_branches: false,
            show_commit_label: false,
            parallel_commits: false,
            diagram_padding: 8.0,
            max_pos: 100.0,
            branches: Vec::new(),
            commits: Vec::new(),
            arrows: Vec::new(),
        };
        let config = json!({
            "theme": "base",
            "themeVariables": {
                "useGradient": true,
                "gradientStart": "#112233",
                "gradientStop": "#445566"
            }
        });
        let typography_theme = typography_plan(&config);
        let svg = with_test_context(RenderResourcePolicy::interactive(), |context| {
            render_gitgraph_diagram_svg_with_accessibility(
                &layout,
                None,
                None,
                &typography_theme,
                &config,
                None,
                &merman_render_core::text::DeterministicTextMeasurer::default(),
                context,
            )
        })
        .expect("render gitGraph SVG");

        let initial_group = svg.find("<g/>").expect("initial gitGraph root group");
        let gradient = svg
            .find(r#"<defs><linearGradient id="merman-gradient""#)
            .expect("configured base theme gradient");
        let commit_bullets = svg
            .find(r#"<g class="commit-bullets"/>"#)
            .expect("commit bullets group");
        assert!(
            initial_group < gradient && gradient < commit_bullets,
            "gitGraph should append its gradient after the initial root group and before diagram groups: {svg}"
        );
    }
}
