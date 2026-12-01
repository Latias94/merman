//! Prepared values and ordered emission for the shared Mermaid stylesheet.

use crate::{
    Result,
    config::{
        ConfigLookup, config_css_number_or_string, config_font_family_css,
        config_root_font_family_css, config_string,
        config_theme_font_size_css_or_root_number_px_opt, json_bool, value_at,
    },
    number_format::canonical_number,
    svg_output::SvgOutput,
};

use super::{
    CssSelectorDiagramId, FragmentDiagramId, MermaidBaseCss, SvgDiagramIdValue,
    emit_mermaid_base_css_root_rule, scoped_drop_shadow, write_mermaid_base_css_prefix,
};

// Keep Mermaid@11.16.0 ordering quirks to preserve DOM parity.

struct DynConfigRef<'a, C: ?Sized>(&'a C);

impl<C: ConfigLookup + ?Sized> ConfigLookup for DynConfigRef<'_, C> {
    fn get(&self, key: &str) -> Option<&serde_json::Value> {
        self.0.get(key)
    }
}

#[inline(never)]
fn theme_token(effective_config: &dyn ConfigLookup, key: &str, fallback: &str) -> String {
    config_string(effective_config, &["themeVariables", key])
        .unwrap_or_else(|| fallback.to_string())
}

#[inline(never)]
fn mermaid_stroke_width_px(effective_config: &dyn ConfigLookup) -> String {
    let value = config_css_number_or_string(effective_config, &["themeVariables", "strokeWidth"])
        .unwrap_or_else(|| "1".to_string());
    let value = value.trim();
    if value.parse::<f64>().is_ok() {
        format!("{value}px")
    } else {
        value.to_string()
    }
}

#[derive(Debug, Clone)]
struct MermaidCommonNeoCss {
    node_border: String,
    use_gradient: bool,
    drop_shadow: String,
    stroke_width: String,
}

#[derive(Debug)]
pub struct PreparedCommonNeoCss(MermaidCommonNeoCss);

impl PreparedCommonNeoCss {
    pub fn new(config: &(impl ConfigLookup + ?Sized)) -> Self {
        Self(MermaidCommonNeoCss::new(&DynConfigRef(config)))
    }

    pub fn native_node_stroke(color: &str, width_px: &str) -> Self {
        Self(MermaidCommonNeoCss {
            node_border: color.to_owned(),
            use_gradient: false,
            drop_shadow: "none".to_owned(),
            stroke_width: format!("{width_px}px"),
        })
    }

    /// Writes logical CSS. Use `XmlTextOutput` when embedding it in a `<style>` element.
    pub fn write(
        &self,
        out: &mut impl SvgOutput,
        diagram_id: impl SvgDiagramIdValue,
    ) -> Result<()> {
        write_mermaid_common_neo_css(
            out,
            CssSelectorDiagramId(diagram_id),
            FragmentDiagramId(diagram_id),
            &self.0,
        )
    }

    /// Writes logical CSS using IDs and a shadow value already formatted for CSS.
    pub fn write_with_ids(
        &self,
        out: &mut impl SvgOutput,
        selector_id: impl Copy + std::fmt::Display,
        gradient_id: impl std::fmt::Display,
        drop_shadow: impl std::fmt::Display,
    ) -> Result<()> {
        if self.0.use_gradient {
            write_mermaid_common_neo_css_values(
                out,
                &selector_id,
                &format_args!("url(#{gradient_id})"),
                &drop_shadow,
                &self.0,
            )
        } else {
            write_mermaid_common_neo_css_values(
                out,
                &selector_id,
                &self.0.node_border,
                &drop_shadow,
                &self.0,
            )
        }
    }
}

impl MermaidCommonNeoCss {
    #[inline(never)]
    fn new(effective_config: &dyn ConfigLookup) -> Self {
        Self {
            node_border: theme_token(effective_config, "nodeBorder", "#9370DB"),
            use_gradient: value_at(effective_config, &["themeVariables", "useGradient"])
                .and_then(json_bool)
                .unwrap_or(false),
            drop_shadow: config_css_number_or_string(
                effective_config,
                &["themeVariables", "dropShadow"],
            )
            .unwrap_or_else(|| "none".to_string()),
            stroke_width: mermaid_stroke_width_px(effective_config),
        }
    }
}

struct NeoStroke<'a, I> {
    fragment_id: I,
    css: &'a MermaidCommonNeoCss,
}

impl<I> std::fmt::Display for NeoStroke<'_, I>
where
    I: Copy + std::fmt::Display,
{
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.css.use_gradient {
            write!(formatter, "url(#{}-gradient)", self.fragment_id)
        } else {
            formatter.write_str(&self.css.node_border)
        }
    }
}

fn write_mermaid_common_neo_css<SelectorId, FragmentId>(
    out: &mut impl SvgOutput,
    selector_id: SelectorId,
    fragment_id: FragmentId,
    css: &MermaidCommonNeoCss,
) -> Result<()>
where
    SelectorId: Copy + std::fmt::Display,
    FragmentId: Copy + std::fmt::Display,
{
    let neo_stroke = NeoStroke { fragment_id, css };
    let drop_shadow = scoped_drop_shadow(fragment_id, &css.drop_shadow);
    write_mermaid_common_neo_css_values(out, &selector_id, &neo_stroke, &drop_shadow, css)
}

#[inline(never)]
fn write_mermaid_common_neo_css_values(
    out: &mut dyn SvgOutput,
    selector_id: &dyn std::fmt::Display,
    neo_stroke: &dyn std::fmt::Display,
    drop_shadow: &dyn std::fmt::Display,
    css: &MermaidCommonNeoCss,
) -> Result<()> {
    let _ = write!(
        out,
        r#"#{} .node .neo-node{{stroke:{};}}"#,
        selector_id, css.node_border
    );
    out.checkpoint()?;
    let _ = write!(
        out,
        r#"#{} [data-look="neo"].node rect,#{} [data-look="neo"].cluster rect,#{} [data-look="neo"].node polygon{{stroke:{};filter:{};}}"#,
        selector_id, selector_id, selector_id, neo_stroke, drop_shadow
    );
    out.checkpoint()?;
    let _ = crate::write_static_css!(
        out,
        "#",
        selector_id => r#" [data-look="neo"].swimlane.cluster rect{filter:none;}"#,
    );
    out.checkpoint()?;
    let _ = write!(
        out,
        r#"#{} [data-look="neo"].node path{{stroke:{};stroke-width:{};}}"#,
        selector_id, neo_stroke, css.stroke_width
    );
    out.checkpoint()?;
    let _ = write!(
        out,
        r#"#{} [data-look="neo"].node .outer-path{{filter:{};}}"#,
        selector_id, drop_shadow
    );
    out.checkpoint()?;
    let _ = write!(
        out,
        r#"#{} [data-look="neo"].node .neo-line path{{stroke:{};filter:none;}}"#,
        selector_id, css.node_border
    );
    out.checkpoint()?;
    let _ = write!(
        out,
        r#"#{} [data-look="neo"].node circle{{stroke:{};filter:{};}}"#,
        selector_id, neo_stroke, drop_shadow
    );
    out.checkpoint()?;
    let _ = crate::write_static_css!(
        out,
        "#",
        selector_id => r#" [data-look="neo"].node circle .state-start{fill:#000000;}"#,
    );
    out.checkpoint()?;
    let _ = write!(
        out,
        r#"#{} [data-look="neo"].icon-shape .icon{{fill:{};filter:{};}}"#,
        selector_id, neo_stroke, drop_shadow
    );
    out.checkpoint()?;
    let _ = write!(
        out,
        r#"#{} [data-look="neo"].icon-shape .icon-neo path{{stroke:{};filter:{};}}"#,
        selector_id, neo_stroke, drop_shadow
    );
    out.checkpoint()
}

/// Common stylesheet values, including the optional independent Mermaid `:root` font.
#[derive(Debug, Clone)]
pub struct PreparedCommonCss {
    font_family: String,
    root_font_family: Option<String>,
    font_size_css: String,
    normal_edge_stroke_width_css: String,
    text_color: String,
    line_color: String,
    error_bkg: String,
    error_text: String,
    neo: MermaidCommonNeoCss,
}

impl PreparedCommonCss {
    pub fn new(config: &(impl ConfigLookup + ?Sized), resolved_font_family: Option<&str>) -> Self {
        Self::new_dyn(&DynConfigRef(config), resolved_font_family)
    }

    #[inline(never)]
    fn new_dyn(config: &dyn ConfigLookup, resolved_font_family: Option<&str>) -> Self {
        let font_family =
            resolved_font_family.map_or_else(|| config_font_family_css(config), str::to_owned);
        let font_size_css = config_theme_font_size_css_or_root_number_px_opt(config)
            .map(|size| format!("{}px", canonical_number(size)))
            .unwrap_or_else(|| "16px".to_owned());
        let values = Self::with_resolved_typography_dyn(config, font_family, font_size_css);
        if resolved_font_family.is_some() {
            values
        } else {
            values.with_configured_root_font_family_dyn(config)
        }
    }

    pub fn font_family(&self) -> &str {
        &self.font_family
    }

    pub fn text_color(&self) -> &str {
        &self.text_color
    }

    pub fn font_size_css(&self) -> &str {
        &self.font_size_css
    }

    pub fn line_color(&self) -> &str {
        &self.line_color
    }

    /// Reports whether the emitted stylesheet references the diagram's built-in shadow filter.
    pub fn references_builtin_drop_shadow(&self) -> bool {
        self.neo.drop_shadow.contains(super::id::DROP_SHADOW_URL)
    }

    /// Neo shadow extensions in left, top, right, bottom order.
    pub fn neo_shadow_outsets(&self) -> [f64; 4] {
        use cssparser::{ParseError, Parser, Token};

        const MAX_FILTER_TOKENS: usize = 256;
        let builtin_url_shadow = |url: &str| match url.trim() {
            "#drop-shadow" => Some((4.0, 4.0, 0.0)),
            "#drop-shadow-small" => Some((2.0, 2.0, 0.0)),
            _ => None,
        };
        let is_css_color_fn = |name: &str| {
            [
                "rgb",
                "rgba",
                "hsl",
                "hsla",
                "hwb",
                "lab",
                "lch",
                "oklab",
                "oklch",
                "color",
                "color-mix",
            ]
            .iter()
            .any(|func| name.eq_ignore_ascii_case(func))
        };

        let mut parser = Parser::new(&self.neo.drop_shadow);
        let mut outsets = [0.0; 4];
        let mut seen = 0usize;
        while let Ok(filter) = parser.next() {
            seen += 1;
            if seen > MAX_FILTER_TOKENS {
                break;
            }
            let (dx, dy, blur) = match filter {
                Token::UnquotedUrl(url) => {
                    let Some(shadow) = builtin_url_shadow(url.as_ref()) else {
                        continue;
                    };
                    shadow
                }
                Token::Function(name) if name.eq_ignore_ascii_case("url") => {
                    let parsed = parser.parse_nested_block(|body| match body.next() {
                        Ok(Token::QuotedString(url)) => builtin_url_shadow(url.as_ref())
                            .ok_or_else(|| ParseError::<()>::custom(())),
                        _ => Err(ParseError::custom(())),
                    });
                    let Ok(shadow) = parsed else { continue };
                    shadow
                }
                Token::Function(name) if name.eq_ignore_ascii_case("drop-shadow") => {
                    let shadow = parser.parse_nested_block(|body| {
                        let mut lengths = [0.0; 3];
                        let mut count = 0;
                        let mut inner_seen = 0usize;
                        while let Ok(token) = body.next() {
                            inner_seen += 1;
                            if inner_seen > MAX_FILTER_TOKENS {
                                return Err(ParseError::<()>::custom(()));
                            }
                            let length = match token {
                                Token::Dimension { unit, value, .. }
                                    if unit.eq_ignore_ascii_case("px") =>
                                {
                                    f64::from(*value)
                                }
                                Token::Number { value: 0.0, .. } => 0.0,
                                Token::Ident(_) | Token::Hash(_) | Token::IDHash(_) => continue,
                                Token::Function(func) if is_css_color_fn(func.as_ref()) => {
                                    continue;
                                }
                                _ => return Err(ParseError::<()>::custom(())),
                            };
                            if count == lengths.len() || !length.is_finite() {
                                return Err(ParseError::custom(()));
                            }
                            lengths[count] = length;
                            count += 1;
                        }
                        match lengths {
                            [dx, dy, blur] if count >= 2 && blur >= 0.0 => Ok((dx, dy, blur)),
                            _ => Err(ParseError::custom(())),
                        }
                    });
                    let Ok(shadow) = shadow else { continue };
                    shadow
                }
                _ => continue,
            };
            let blur = 3.0 * blur;
            for (outset, extension) in
                outsets
                    .iter_mut()
                    .zip([blur - dx, blur - dy, blur + dx, blur + dy])
            {
                *outset += extension.max(0.0);
            }
        }
        outsets
    }

    pub fn with_text_color(mut self, text_color: &str) -> Self {
        self.text_color = text_color.to_owned();
        self
    }

    pub fn with_configured_root_font_family(self, config: &(impl ConfigLookup + ?Sized)) -> Self {
        self.with_configured_root_font_family_dyn(&DynConfigRef(config))
    }

    #[inline(never)]
    fn with_configured_root_font_family_dyn(mut self, config: &dyn ConfigLookup) -> Self {
        self.root_font_family = Some(config_root_font_family_css(config));
        self
    }

    pub fn with_resolved_typography(
        effective_config: &(impl ConfigLookup + ?Sized),
        font_family: String,
        font_size_css: String,
    ) -> Self {
        Self::with_resolved_typography_dyn(
            &DynConfigRef(effective_config),
            font_family,
            font_size_css,
        )
    }

    #[inline(never)]
    fn with_resolved_typography_dyn(
        effective_config: &dyn ConfigLookup,
        font_family: String,
        font_size_css: String,
    ) -> Self {
        Self {
            font_family,
            root_font_family: None,
            font_size_css,
            normal_edge_stroke_width_css: mermaid_stroke_width_px(effective_config),
            text_color: theme_token(effective_config, "textColor", "#333"),
            line_color: theme_token(effective_config, "lineColor", "#333333"),
            error_bkg: theme_token(effective_config, "errorBkgColor", "#552222"),
            error_text: theme_token(effective_config, "errorTextColor", "#552222"),
            neo: MermaidCommonNeoCss::new(effective_config),
        }
    }

    /// Writes logical CSS. Use `XmlTextOutput` when embedding it in a `<style>` element.
    pub fn write(
        &self,
        out: &mut impl SvgOutput,
        diagram_id: impl SvgDiagramIdValue,
    ) -> Result<()> {
        let selector_id = CssSelectorDiagramId(diagram_id);
        self.write_prefix(out, selector_id)?;
        self.write_root(out, selector_id, FragmentDiagramId(diagram_id))
    }

    /// Writes logical CSS using a selector ID already formatted for CSS.
    pub fn write_prefix<I>(&self, out: &mut impl SvgOutput, selector_id: I) -> Result<()>
    where
        I: Copy + std::fmt::Display,
    {
        write_mermaid_base_css_prefix(
            out,
            selector_id,
            MermaidBaseCss {
                font_family: &self.font_family,
                font_size_css: &self.font_size_css,
                normal_edge_stroke_width_css: &self.normal_edge_stroke_width_css,
                text_color: &self.text_color,
                line_color: &self.line_color,
                error_bkg: &self.error_bkg,
                error_text: &self.error_text,
            },
        )
    }

    /// Appends the logical CSS for Neo and the prepared `:root` font.
    /// Format selector and fragment IDs for their respective CSS contexts before calling.
    pub fn write_root<SelectorId, FragmentId>(
        &self,
        out: &mut impl SvgOutput,
        selector_id: SelectorId,
        fragment_id: FragmentId,
    ) -> Result<()>
    where
        SelectorId: Copy + std::fmt::Display,
        FragmentId: Copy + std::fmt::Display,
    {
        let root_font_family = self
            .root_font_family
            .as_deref()
            .unwrap_or(&self.font_family);
        emit_prepared_common_root(out, &selector_id, &fragment_id, &self.neo, root_font_family)
    }
}

#[inline(never)]
fn emit_prepared_common_root(
    out: &mut dyn SvgOutput,
    selector_id: &dyn std::fmt::Display,
    fragment_id: &dyn std::fmt::Display,
    css: &MermaidCommonNeoCss,
    root_font_family: &str,
) -> Result<()> {
    let neo_stroke = NeoStroke { fragment_id, css };
    let drop_shadow = scoped_drop_shadow(fragment_id, &css.drop_shadow);
    write_mermaid_common_neo_css_values(out, selector_id, &neo_stroke, &drop_shadow, css)?;
    emit_mermaid_base_css_root_rule(out, selector_id, root_font_family)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neo_shadow_outsets_handles_quoted_small_and_rejects_calc_lengths() {
        let outsets = |drop_shadow: &str| {
            let mut css = PreparedCommonCss::new(&serde_json::json!({}), None);
            css.neo.drop_shadow = drop_shadow.to_owned();
            css.neo_shadow_outsets()
        };
        assert_eq!(outsets(r##"url("#drop-shadow")"##), [0.0, 0.0, 4.0, 4.0]);
        assert_eq!(outsets("url(#drop-shadow-small)"), [0.0, 0.0, 2.0, 2.0]);
        assert_eq!(
            outsets("drop-shadow(calc(2px + 2px) 4px 6px #000)"),
            [0.0, 0.0, 0.0, 0.0]
        );
        assert_eq!(
            outsets("drop-shadow(2px 4px 3px rgba(0, 0, 0, 0.2))"),
            [7.0, 5.0, 11.0, 13.0]
        );
    }
}
