use std::{borrow::Cow, fmt::Write as _};

use merman_render_core::{mermaid_style::visit_parsed_style_declarations, svg_output::SvgOutput};

use super::{OptionalStyleAttr, escape_attr, fmt};

const FILL_ONLY: &str = "stroke:none !important;stroke-width:0 !important";
const OUTLINE_ONLY: &str = "fill:none !important";

/// Styles for a body built from separate fill and outline paths.
pub(crate) struct PathLayerStyles<'a> {
    group: String,
    fill: Cow<'a, str>,
    outline: Cow<'a, str>,
}

impl<'a> PathLayerStyles<'a> {
    pub(crate) fn new(style: &'a str, canonical: bool) -> Self {
        let mut group = String::new();
        if !canonical {
            return Self {
                group,
                fill: Cow::Borrowed(style),
                outline: Cow::Borrowed(style),
            };
        }
        if style.is_empty() {
            return Self {
                group,
                fill: Cow::Borrowed(FILL_ONLY),
                outline: Cow::Borrowed(OUTLINE_ONLY),
            };
        }

        let mut fill = String::new();
        let mut outline = String::new();
        let mut has_opacity = false;
        let mut local_cascade = false;
        visit_parsed_style_declarations(style, |decl| {
            let append = |target: &mut String| {
                let _ = write!(target, "{}:{};", decl.property_css(), decl.source_value());
            };
            match decl.property() {
                "fill" | "fill-opacity" | "fill-rule" => append(&mut fill),
                name if name == "stroke" || name.starts_with("stroke-") => append(&mut outline),
                name => {
                    has_opacity |= name == "opacity";
                    // A shorthand reset or a parent-dependent opacity must stay in its cascade.
                    local_cascade |= name == "all"
                        || (name == "opacity" && parent_dependent_opacity(decl.value()));
                    if name == "opacity" || name.starts_with("--") {
                        append(&mut group);
                    }
                    append(&mut fill);
                    append(&mut outline);
                }
            }
        });
        if has_opacity && !local_cascade {
            // The shape's group composites once even when a classDef also selects each path.
            fill.push_str("opacity:1 !important;");
            outline.push_str("opacity:1 !important;");
        } else {
            group.clear();
        }
        // Stylesheet selectors can override the paths' presentation attributes.
        fill.push_str(FILL_ONLY);
        outline.push_str(OUTLINE_ONLY);
        Self {
            group,
            fill: Cow::Owned(fill),
            outline: Cow::Owned(outline),
        }
    }

    pub(crate) fn group_style(&self) -> &str {
        &self.group
    }

    pub(crate) fn group_attr(&self) -> OptionalStyleAttr<'_> {
        OptionalStyleAttr(self.group_style())
    }

    pub(crate) fn outline_style(&self) -> &str {
        &self.outline
    }

    #[cfg(feature = "canonical-edge-paint")]
    #[cfg(feature = "rough-svg")]
    pub(crate) fn fill_style(&self) -> &str {
        &self.fill
    }

    pub(crate) fn write(
        &self,
        out: &mut impl SvgOutput,
        (fill_d, fill): (&str, &str),
        (outline_d, stroke): (&str, &str),
        (stroke_width, dashes): (f64, &str),
        even_odd: bool,
    ) {
        let rule = if even_odd {
            r#" fill-rule="evenodd""#
        } else {
            ""
        };
        let _ = write!(
            out,
            r#"<path d="{}" stroke="none" stroke-width="0" fill="{}"{rule} style="{}"/><path d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="{}" style="{}"/>"#,
            escape_attr(fill_d),
            escape_attr(fill),
            escape_attr(&self.fill),
            escape_attr(outline_d),
            escape_attr(stroke),
            fmt(stroke_width),
            escape_attr(dashes),
            escape_attr(&self.outline),
        );
    }
}

fn parent_dependent_opacity(value: &str) -> bool {
    ["inherit", "revert", "revert-layer"]
        .iter()
        .any(|keyword| value.eq_ignore_ascii_case(keyword))
}
