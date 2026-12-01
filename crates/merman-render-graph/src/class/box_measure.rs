use super::{
    ClassNode, ClassNodeLabelPlan, ClassNodeRowMetrics, ClassPreparedHtmlLabel,
    ClassPreparedHtmlNodeLabels, ClassPreparedMath, ClassPreparedSvgTitle, ClassSvgLabel,
    ClassSvgTitleLabel, Rect, analyze_class_svg_markdown, class_html_create_text_width_px,
    class_html_node_text_style, class_math_label_metrics, class_member_create_text_input,
    class_native_svg_font_family, class_node_requires_math, class_prepare_html_label,
    class_svg_empty_markdown_fallback, class_svg_row_text_style, class_svg_text_with_family,
    mermaid_class_svg_create_text_width_px, node_binding,
};
use merman_render_core::text::{MermaidMarkdownAnalysis, TextMeasurer, TextStyle, WrapMode};
use merman_render_core::{Result, layout_work::OperationLayoutWorkControl, math::MathRenderer};

pub(super) const EMPTY_SECTION_HEIGHT: f64 = 10.0;

pub(super) fn empty_section_trim(padding: f64) -> f64 {
    (2.0 * padding - EMPTY_SECTION_HEIGHT).max(0.0)
}

pub(super) struct ClassBoxMeasureCtx<'a> {
    pub(super) measurer: &'a dyn TextMeasurer,
    pub(super) mermaid_config: &'a merman_model::presentation::PresentationConfig,
    pub(super) math_renderer: Option<&'a (dyn MathRenderer + Send + Sync)>,
    pub(super) work: Option<&'a mut OperationLayoutWorkControl>,
    pub(super) label_ink: &'a str,
    pub(super) text_style: &'a TextStyle,
    pub(super) code_text_style: &'a TextStyle,
    pub(super) native_title_style: Option<&'a TextStyle>,
    pub(super) html_calc_text_style: &'a TextStyle,
    pub(super) wrap_probe_font_size: f64,
    pub(super) wrap_mode: WrapMode,
    pub(super) padding: f64,
    pub(super) hide_empty_members_box: bool,
    pub(super) compact_empty_sections: bool,
    pub(super) capture_row_metrics: bool,
    pub(super) source_css_cascade: bool,
}

impl ClassBoxMeasureCtx<'_> {
    fn prepare_html(
        &mut self,
        (role, id, index): (&'static str, &str, Option<usize>),
        text: &str,
        style: &TextStyle,
        ink: &str,
        max_width_px: i64,
    ) -> Result<ClassPreparedHtmlLabel> {
        if merman_render_core::math::contains_delimited_math(text) {
            let key = index.map_or_else(
                || std::borrow::Cow::Borrowed(id),
                |index| format!("{index}:{id}").into(),
            );
            let max_width = max_width_px.max(1) as f64;
            let math = ClassPreparedMath::prepare_styled(
                (role, &key, text),
                (self.mermaid_config, style, ink),
                self.measurer,
                (self.math_renderer, self.work.as_deref_mut()),
                Some(max_width),
            )?;
            if let Some(metrics) = math.as_ref().map(|math| math.label.metrics()).or_else(|| {
                class_math_label_metrics(
                    text,
                    self.measurer,
                    style,
                    Some(max_width),
                    self.mermaid_config,
                    self.math_renderer,
                )
            }) {
                return Ok(ClassPreparedHtmlLabel {
                    metrics,
                    max_width_px,
                    xhtml: String::new(),
                    unprepared_math: math.is_none(),
                    math,
                });
            }
        }
        Ok(class_prepare_html_label(
            self.measurer,
            style,
            text,
            max_width_px,
            "",
        ))
    }
}

pub(super) fn class_box_dimensions(
    node: &ClassNode,
    id: &str,
    ctx: &mut ClassBoxMeasureCtx<'_>,
) -> Result<(
    f64,
    f64,
    Option<ClassNodeLabelPlan>,
    Option<ClassPreparedSvgTitle>,
)> {
    let measurer = ctx.measurer;
    let mermaid_config = ctx.mermaid_config;
    let text_style = ctx.text_style;
    let code_text_style = ctx.code_text_style;
    let native_title_style = ctx.native_title_style;
    let html_calc_text_style = ctx.html_calc_text_style;
    let wrap_probe_font_size = ctx.wrap_probe_font_size;
    let wrap_mode = ctx.wrap_mode;
    let padding = ctx.padding;
    let hide_empty_members_box = ctx.hide_empty_members_box;
    let capture_row_metrics = ctx.capture_row_metrics;

    // Mermaid class nodes are sized by rendering the label groups (`textHelper(...)`) and taking
    // the resulting SVG bbox (`getBBox()`), then expanding by class padding (see upstream:
    // `rendering-elements/shapes/classBox.ts` + `diagrams/class/shapeUtil.ts`).
    //
    // Emulate that sizing logic deterministically using the same text measurer.
    let node_requires_math = class_node_requires_math(node);
    let use_html_labels = matches!(wrap_mode, WrapMode::HtmlLike) || node_requires_math;
    let prepare_html_labels = use_html_labels
        && (!node_requires_math || ctx.math_renderer.zip(ctx.work.as_deref()).is_some());
    let svg_font_family = if !use_html_labels && ctx.native_title_style.is_some() {
        class_native_svg_font_family(node)
    } else {
        None
    };
    let svg_font_family = svg_font_family.as_deref();
    let inline = use_html_labels
        .then(|| node_binding::class_apply_inline_styles(node, ctx.source_css_cascade));
    let node_label_style = inline
        .as_ref()
        .map_or("", |style| style.style_attr.as_str());
    let label_ink = inline
        .as_ref()
        .filter(|_| node_requires_math)
        .and_then(node_binding::ClassInlineStyles::math_foreground)
        .unwrap_or(ctx.label_ink);
    let padding = padding.max(0.0);
    let gap = padding;
    let text_padding = if use_html_labels { 0.0 } else { 3.0 };
    let empty = node.members.is_empty() && node.methods.is_empty();
    let render_extra_box = empty && !hide_empty_members_box;
    let compact_empty_box = render_extra_box && ctx.compact_empty_sections;
    let trim = if ctx.compact_empty_sections {
        empty_section_trim(padding)
    } else {
        0.0
    };
    let html_heading_line_height =
        (compact_empty_box && use_html_labels).then_some(text_style.font_size * 1.5);

    fn wrap_class_svg_text_like_mermaid(
        text: &str,
        probe_text: &str,
        measurer: &dyn TextMeasurer,
        style: &TextStyle,
        probe_style: &TextStyle,
        wrap_probe_font_size: f64,
        bold: bool,
    ) -> String {
        let Some(wrap_width_px) = mermaid_class_svg_create_text_width_px(
            measurer,
            probe_text,
            probe_style,
            wrap_probe_font_size,
        ) else {
            return text.to_string();
        };
        let mut lines: Vec<String> = Vec::new();
        for line in merman_render_core::text::DeterministicTextMeasurer::normalized_text_lines(text)
        {
            let mut tokens = std::collections::VecDeque::from(
                merman_render_core::text::DeterministicTextMeasurer::split_line_to_words(&line),
            );
            let mut cur = String::new();

            while let Some(tok) = tokens.pop_front() {
                if cur.is_empty() && tok == " " {
                    continue;
                }

                let candidate = format!("{cur}{tok}");
                let candidate_w = if bold {
                    let bold_style = TextStyle {
                        font_family: style.font_family.clone(),
                        font_size: style.font_size,
                        font_weight: Some("bolder".to_string()),
                        font_style: None,
                    };
                    measurer.measure_svg_text_computed_length_px(candidate.trim_end(), &bold_style)
                } else {
                    measurer.measure_svg_text_computed_length_px(candidate.trim_end(), style)
                };
                if candidate_w <= wrap_width_px {
                    cur = candidate;
                    continue;
                }

                if !cur.trim().is_empty() {
                    lines.push(cur.trim_end().to_string());
                    cur.clear();
                    tokens.push_front(tok);
                    continue;
                }

                if tok == " " {
                    continue;
                }

                // Token itself does not fit on an empty line; split by characters.
                let chars = tok.chars().collect::<Vec<_>>();
                let mut cut = 1usize;
                while cut < chars.len() {
                    let head: String = chars[..cut].iter().collect();
                    let head_w = if bold {
                        let bold_style = TextStyle {
                            font_family: style.font_family.clone(),
                            font_size: style.font_size,
                            font_weight: Some("bolder".to_string()),
                            font_style: None,
                        };
                        measurer.measure_svg_text_computed_length_px(head.as_str(), &bold_style)
                    } else {
                        measurer.measure_svg_text_computed_length_px(head.as_str(), style)
                    };
                    if head_w > wrap_width_px {
                        break;
                    }
                    cut += 1;
                }
                cut = cut.saturating_sub(1).max(1);
                let head: String = chars[..cut].iter().collect();
                let tail: String = chars[cut..].iter().collect();
                lines.push(head);
                if !tail.is_empty() {
                    tokens.push_front(tail);
                }
            }

            if !cur.trim().is_empty() {
                lines.push(cur.trim_end().to_string());
            }
        }

        if lines.len() <= 1 {
            text.to_string()
        } else {
            lines.join("\n")
        }
    }

    let measure_label = |ctx: &mut ClassBoxMeasureCtx<'_>,
                         text: &str,
                         css_style: &str,
                         base_style: &TextStyle,
                         (role, index): (&'static str, Option<usize>)|
     -> Result<(
        merman_render_core::text::TextMetrics,
        Option<ClassPreparedHtmlLabel>,
    )> {
        let effective_style = if use_html_labels {
            class_html_node_text_style(base_style, css_style, node_label_style)
        } else {
            class_svg_row_text_style(
                base_style,
                css_style,
                class_svg_empty_markdown_fallback(text).is_some(),
            )
        };
        let effective_style = class_svg_text_with_family(&effective_style, svg_font_family);
        let style = effective_style.as_ref();
        let calc_style = if native_title_style.is_some() {
            style
        } else {
            html_calc_text_style
        };
        let max_width_px = class_html_create_text_width_px(text, measurer, calc_style);
        Ok(if use_html_labels {
            let prepared =
                ctx.prepare_html((role, id, index), text, style, label_ink, max_width_px)?;
            (prepared.metrics, Some(prepared))
        } else if let Some(fallback) = class_svg_empty_markdown_fallback(text) {
            (
                measurer.measure_wrapped(&fallback, style, None, wrap_mode),
                None,
            )
        } else if analyze_class_svg_markdown(text).has_styled_runs {
            (
                merman_render_core::text::measure_markdown_with_inline_styles(
                    measurer, text, style, None, wrap_mode,
                ),
                None,
            )
        } else {
            let wrapped = if matches!(wrap_mode, WrapMode::SvgLike | WrapMode::SvgLikeSingleRun) {
                wrap_class_svg_text_like_mermaid(
                    text,
                    text,
                    measurer,
                    style,
                    calc_style,
                    wrap_probe_font_size,
                    false,
                )
            } else {
                text.to_string()
            };
            let metrics = if matches!(wrap_mode, WrapMode::SvgLike | WrapMode::SvgLikeSingleRun) {
                // Keep layout sizing aligned with the SVG renderer, which emits labels through
                // Mermaid's Markdown-aware `createText(...)` path even for plain class text.
                merman_render_core::text::measure_markdown_with_inline_styles(
                    measurer, &wrapped, style, None, wrap_mode,
                )
            } else {
                measurer.measure_wrapped(&wrapped, style, None, wrap_mode)
            };
            (metrics, None)
        })
    };

    fn label_rect(m: merman_render_core::text::TextMetrics, y_offset: f64) -> Option<Rect> {
        if !(m.width.is_finite() && m.height.is_finite()) {
            return None;
        }
        let w = m.width.max(0.0);
        let h = m.height.max(0.0);
        if w <= 0.0 || h <= 0.0 {
            return None;
        }
        let lines = m.line_count.max(1) as f64;
        let y = y_offset - (h / (2.0 * lines));
        Some(Rect::from_min_max(0.0, y, w, y + h))
    }

    // Annotation group: Mermaid only renders the first annotation.
    let mut annotation_rect: Option<Rect> = None;
    let mut annotation_group_height = 0.0;
    let mut annotation_prepared = None;
    if let Some(t) = node.annotation_text_for_render() {
        let (m, prepared) = measure_label(ctx, &t, "", text_style, ("class-annotation", None))?;
        annotation_prepared = prepared;
        annotation_rect = label_rect(m, 0.0);
        if let Some(line_height) = html_heading_line_height {
            annotation_group_height = m.height.max(line_height).max(1.0);
        } else if let Some(r) = annotation_rect {
            annotation_group_height = r.height().max(0.0);
        }
    }

    // shapeUtil sanitizes the createText input but retains the source for its width probe
    // and conditional literal fallback. Keep entities encoded until textContent emission.
    let title_source = if use_html_labels {
        node.text.trim().to_string()
    } else {
        let source = node.text.trim();
        source.strip_prefix('\\').unwrap_or(source).to_string()
    };
    let title_text = if use_html_labels {
        title_source.clone()
    } else {
        merman_markup::sanitize::sanitize_text(&title_source, mermaid_config.as_config())
    };
    // Both pinned shapeUtil implementations apply bolder after createText wrapping.
    let title_markdown_analysis =
        (!use_html_labels).then(|| analyze_class_svg_markdown(&title_text));
    let title_style = class_svg_text_with_family(
        ctx.native_title_style.unwrap_or(text_style),
        svg_font_family,
    );
    let title_style = title_style.as_ref();
    let title_calc_style = if ctx.native_title_style.is_some() {
        title_style
    } else {
        html_calc_text_style
    };
    let svg_title = (!use_html_labels).then(|| {
        if node.type_param.contains('<') && title_source.ends_with("&gt;") {
            let label = ClassSvgLabel::from_type_source(
                &title_text,
                measurer,
                title_style,
                title_calc_style,
                wrap_probe_font_size,
                wrap_mode,
            );
            return ClassSvgTitleLabel {
                label,
                literal_first_row: false,
            };
        }
        let wrapped = if matches!(wrap_mode, WrapMode::SvgLike | WrapMode::SvgLikeSingleRun)
            && title_markdown_analysis
                .as_ref()
                .is_some_and(MermaidMarkdownAnalysis::all_runs_normal)
        {
            wrap_class_svg_text_like_mermaid(
                &title_text,
                &title_source,
                measurer,
                title_style,
                title_calc_style,
                wrap_probe_font_size,
                false,
            )
        } else {
            title_text.clone()
        };
        ClassSvgTitleLabel::new(&title_source, &wrapped)
    });
    let title_max_width_px = use_html_labels.then(|| {
        class_html_create_text_width_px(title_text.as_str(), measurer, title_calc_style).max(1)
    });

    let bold_title_style = if let Some(native) = ctx.native_title_style {
        if use_html_labels {
            class_html_node_text_style(native, "", node_label_style).into_owned()
        } else {
            native.clone()
        }
    } else if use_html_labels {
        class_html_node_text_style(text_style, "font-weight:bolder", node_label_style).into_owned()
    } else {
        TextStyle {
            font_family: text_style.font_family.clone(),
            font_size: text_style.font_size,
            font_weight: Some("bolder".to_string()),
            font_style: text_style.font_style.clone(),
        }
    };
    let title_prepared = title_max_width_px
        .map(|width| {
            ctx.prepare_html(
                ("class-title", id, None),
                &title_text,
                &bold_title_style,
                label_ink,
                width,
            )
        })
        .transpose()?;
    let title_metrics = {
        if let Some(prepared) = &title_prepared {
            prepared.metrics
        } else {
            svg_title
                .as_ref()
                .expect("prepared SVG title")
                .metrics(measurer, title_style)
        }
    };
    let title_rect = label_rect(title_metrics, 0.0);
    let title_group_height = title_rect.map(|r| r.height()).unwrap_or(0.0);
    let capture_fallback_row_metrics = capture_row_metrics && !prepare_html_labels;
    let mut measure_rows =
        |rows: &[merman_model::families::class::ClassMember], role: &'static str| -> Result<_> {
            let mut rows_rect: Option<Rect> = None;
            let mut metrics_out: Option<Vec<merman_render_core::text::TextMetrics>> =
                capture_fallback_row_metrics.then(|| Vec::with_capacity(rows.len()));
            let mut prepared_out = prepare_html_labels.then(|| Vec::with_capacity(rows.len()));
            let mut y_offset = 0.0;
            for (index, row) in rows.iter().enumerate() {
                let (metrics, prepared) = if use_html_labels {
                    measure_label(
                        ctx,
                        &class_member_create_text_input(row),
                        row.css_style.as_str(),
                        code_text_style,
                        (role, Some(index)),
                    )?
                } else if let Some(source) =
                    node_binding::class_generic_member_source(row, ["&lt;", "&gt;"])
                {
                    let style = class_svg_row_text_style(code_text_style, &row.css_style, false);
                    let style = class_svg_text_with_family(&style, svg_font_family);
                    let probe_style = if native_title_style.is_some() {
                        style.as_ref()
                    } else {
                        html_calc_text_style
                    };
                    let label = ClassSvgLabel::from_type_source(
                        &source,
                        measurer,
                        &style,
                        probe_style,
                        wrap_probe_font_size,
                        wrap_mode,
                    );
                    (label.type_metrics(measurer, &style), None)
                } else {
                    measure_label(
                        ctx,
                        &row.display_text_for_render(),
                        row.css_style.as_str(),
                        code_text_style,
                        (role, Some(index)),
                    )?
                };
                if let Some(out) = metrics_out.as_mut() {
                    out.push(metrics);
                }
                if let (Some(out), Some(prepared)) = (prepared_out.as_mut(), prepared) {
                    out.push(prepared);
                }
                if let Some(r) = label_rect(metrics, y_offset) {
                    if let Some(ref mut cur) = rows_rect {
                        cur.union(r);
                    } else {
                        rows_rect = Some(r);
                    }
                }
                y_offset += metrics.height.max(0.0) + text_padding;
            }

            Ok((rows_rect, metrics_out, prepared_out))
        };

    // Members group.
    let (members_rect, members_metrics_out, members_prepared_out) =
        measure_rows(&node.members, "class-member")?;
    let mut members_group_height = members_rect.map(|r| r.height()).unwrap_or(0.0);
    if members_group_height <= 0.0 {
        // Mermaid reserves half a gap when the members group is empty.
        members_group_height = (gap / 2.0).max(0.0);
    }

    // Methods group.
    let (methods_rect, methods_metrics_out, methods_prepared_out) =
        measure_rows(&node.methods, "class-method")?;

    // Combine into the bbox returned by `textHelper(...)`.
    let mut bbox_opt: Option<Rect> = None;

    // annotation-group: centered horizontally (`translate(-w/2, 0)`).
    if let Some(mut r) = annotation_rect {
        let w = r.width();
        r.translate(-w / 2.0, 0.0);
        bbox_opt = Some(if let Some(mut cur) = bbox_opt {
            cur.union(r);
            cur
        } else {
            r
        });
    }

    // label-group: centered and shifted down by annotation height.
    if let Some(mut r) = title_rect {
        let w = r.width();
        r.translate(-w / 2.0, annotation_group_height);
        bbox_opt = Some(if let Some(mut cur) = bbox_opt {
            cur.union(r);
            cur
        } else {
            r
        });
    }

    // members-group: left-aligned, shifted down by label height + gap*2.
    if let Some(mut r) = members_rect {
        let dy = annotation_group_height + title_group_height + gap * 2.0;
        r.translate(0.0, dy);
        bbox_opt = Some(if let Some(mut cur) = bbox_opt {
            cur.union(r);
            cur
        } else {
            r
        });
    }

    // methods-group: left-aligned, shifted down by label height + members height + gap*4.
    if let Some(mut r) = methods_rect {
        let dy = annotation_group_height + title_group_height + (members_group_height + gap * 4.0)
            - if node.members.is_empty() { trim } else { 0.0 };
        r.translate(0.0, dy);
        bbox_opt = Some(if let Some(mut cur) = bbox_opt {
            cur.union(r);
            cur
        } else {
            r
        });
    }

    let bbox = bbox_opt.unwrap_or_else(|| Rect::from_min_max(0.0, 0.0, 0.0, 0.0));
    let w = bbox.width().max(0.0);
    let mut h = bbox.height().max(0.0);

    // Mermaid adjusts bbox height depending on which compartments exist.
    if empty {
        h += gap;
    } else if !node.members.is_empty() && node.methods.is_empty() {
        h += gap * 2.0;
    }

    // The Dagre node bounds come from the rectangle passed to `updateNodeBounds`.
    let rect_w = w + 2.0 * padding;
    let mut rect_h = h + 2.0 * padding;
    if compact_empty_box {
        let title_height = html_heading_line_height.map_or(title_group_height, |line_height| {
            title_metrics.height.max(line_height).max(1.0)
        });
        rect_h = annotation_group_height + title_height + padding + 2.0 * EMPTY_SECTION_HEIGHT;
    } else if render_extra_box {
        rect_h += padding * 2.0;
    } else if empty {
        rect_h -= padding;
    } else if node.methods.is_empty() {
        rect_h -= trim;
    }

    let label_plan = if prepare_html_labels {
        Some(ClassNodeLabelPlan::PreparedHtml(
            ClassPreparedHtmlNodeLabels {
                title: title_prepared.expect("prepared Class title XHTML"),
                annotation: annotation_prepared,
                members: members_prepared_out.unwrap_or_default(),
                methods: methods_prepared_out.unwrap_or_default(),
                _retained_reservation: None,
            },
        ))
    } else if capture_row_metrics {
        Some(ClassNodeLabelPlan::RowMetrics(ClassNodeRowMetrics {
            members: members_metrics_out.unwrap_or_default(),
            methods: methods_metrics_out.unwrap_or_default(),
            _retained_reservation: None,
        }))
    } else {
        None
    };

    let svg_title = svg_title.map(|label| ClassPreparedSvgTitle {
        label,
        metrics: title_metrics,
        _retained_reservation: None,
    });
    Ok((rect_w.max(1.0), rect_h.max(1.0), label_plan, svg_title))
}
