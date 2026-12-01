use merman_render_core::{
    config::{ConfigLookup, ResolvedRootConfig, config_bool, config_f64},
    svg_css::PreparedCommonCss,
    svg_security::MermaidNavigationSecurity,
    text::TextStyle,
};
use serde_json::Value;

const DEFAULT_SECTION_WIDTH: f64 = 200.0;
const DEFAULT_VIEWBOX_PADDING: f64 = 8.0;
const DEFAULT_USE_MAX_WIDTH: bool = true;

pub(super) struct KanbanPreparationSettings<'a> {
    pub(super) section_width: f64,
    pub(super) viewbox_padding: f64,
    pub(super) use_max_width: bool,
    pub(super) text_style: TextStyle,
    pub(super) markdown_auto_wrap: bool,
    pub(super) ticket: Option<KanbanTicketSettings<'a>>,
}

#[derive(Clone, Copy)]
pub(super) struct KanbanTicketSettings<'a> {
    pub(super) base_url: &'a str,
    pub(super) security: MermaidNavigationSecurity,
}

/// Upstream Mermaid 12.4.0 (`packages/mermaid/src/diagrams/kanban/kanbanRenderer.ts:92-97`)
/// intentionally passes `conf.mindmap?.padding ?? defaultConfig.kanban.padding` and
/// `conf.mindmap?.useMaxWidth ?? defaultConfig.kanban.useMaxWidth` into `setupGraphViewbox`.
/// Keep this documented cross-family compatibility read isolated here so Kanban falls back
/// directly to `kanban.{padding,useMaxWidth}` whenever `mindmap.*` is absent or null.
fn resolve_upstream_mindmap_viewport_compat(
    config: &(impl ConfigLookup + ?Sized),
    kanban: &Value,
) -> (f64, bool) {
    let mindmap = config.get("mindmap").unwrap_or(&Value::Null);
    let viewbox_padding = config_f64(mindmap, &["padding"])
        .or_else(|| config_f64(kanban, &["padding"]))
        .unwrap_or(DEFAULT_VIEWBOX_PADDING)
        .max(0.0);
    let use_max_width = config_bool(mindmap, &["useMaxWidth"])
        .or_else(|| config_bool(kanban, &["useMaxWidth"]))
        .unwrap_or(DEFAULT_USE_MAX_WIDTH);
    (viewbox_padding, use_max_width)
}

impl<'a> KanbanPreparationSettings<'a> {
    pub(super) fn resolve(config: &'a (impl ConfigLookup + ?Sized), text_style: TextStyle) -> Self {
        let root = ResolvedRootConfig::from_config(config);
        let kanban = config.get("kanban").unwrap_or(&Value::Null);
        let width = config_f64(kanban, &["sectionWidth"]).unwrap_or(DEFAULT_SECTION_WIDTH);
        let section_width = if width == 0.0 {
            DEFAULT_SECTION_WIDTH
        } else {
            width.max(1.0)
        };
        let (viewbox_padding, use_max_width) =
            resolve_upstream_mindmap_viewport_compat(config, kanban);
        let ticket = kanban
            .get("ticketBaseUrl")
            .and_then(Value::as_str)
            .filter(|url| !url.is_empty())
            .map(|base_url| KanbanTicketSettings {
                base_url,
                security: MermaidNavigationSecurity::from_security_level_loose(
                    root.is_security_level_loose(),
                ),
            });
        Self {
            section_width,
            viewbox_padding,
            use_max_width,
            text_style,
            markdown_auto_wrap: root.markdown_auto_wrap(),
            ticket,
        }
    }

    #[cfg(test)]
    pub(super) fn resolve_for_test(config: &'a (impl ConfigLookup + ?Sized)) -> Self {
        let common = PreparedCommonCss::new(config, None);
        Self::resolve(config, common_label_style(&common))
    }
}

pub(super) fn common_label_style(common: &PreparedCommonCss) -> TextStyle {
    let size = merman_render_core::mermaid_style::parse_svg_number_or_px(common.font_size_css())
        .expect("prepared Kanban common CSS has an absolute root font size");
    label_style(common.font_family(), size)
}

pub(super) fn label_style(family: &str, size: f64) -> TextStyle {
    TextStyle {
        font_family: Some(family.to_owned()),
        font_size: size,
        font_weight: None,
        font_style: None,
    }
}

pub(crate) const fn default_use_max_width() -> bool {
    DEFAULT_USE_MAX_WIDTH
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn kanban_layout_settings_preserve_defaults() {
        let cfg = json!({});
        let settings = KanbanPreparationSettings::resolve_for_test(&cfg);

        assert_eq!(settings.section_width, DEFAULT_SECTION_WIDTH);
        assert_eq!(settings.viewbox_padding, DEFAULT_VIEWBOX_PADDING);
        assert!(settings.use_max_width);
        assert!(settings.markdown_auto_wrap);
        assert!(settings.ticket.is_none());
        assert_eq!(settings.text_style.font_size, 16.0);
        assert_eq!(
            settings.text_style.font_family.as_deref(),
            Some(r#""trebuchet ms",verdana,arial,sans-serif"#)
        );
    }

    #[test]
    fn kanban_layout_settings_project_geometry_and_font() {
        let cfg = json!({
            "fontFamily": "Inter, sans-serif",
            "fontSize": "20px",
            "markdownAutoWrap": false,
            "mindmap": {"padding": null, "useMaxWidth": "true"},
            "kanban": {
                "sectionWidth": "240",
                "padding": "12",
                "useMaxWidth": false
            }
        });
        let settings = KanbanPreparationSettings::resolve_for_test(&cfg);

        assert_eq!(settings.section_width, 240.0);
        assert_eq!(settings.viewbox_padding, 12.0);
        assert!(!settings.use_max_width);
        assert!(!settings.markdown_auto_wrap);
        assert_eq!(
            settings.text_style.font_family.as_deref(),
            Some("Inter,sans-serif")
        );
        assert_eq!(
            settings.text_style.font_size, 16.0,
            "a root px string retains the stylesheet's numeric fallback contract"
        );
    }

    #[test]
    fn configured_theme_font_uses_the_production_parser() {
        let config = json!({
            "fontFamily": "RootFallback, serif",
            "themeVariables": {"fontFamily": "Configured, sans-serif", "fontSize": "22px"}
        });
        let settings = KanbanPreparationSettings::resolve_for_test(&config);
        assert_eq!(
            settings.text_style.font_family.as_deref(),
            Some("Configured,sans-serif")
        );
        assert_eq!(settings.text_style.font_size, 22.0);
    }

    #[test]
    fn kanban_layout_settings_can_use_resolved_typography() {
        let cfg = json!({
            "fontFamily": "Configured, sans-serif",
            "kanban": { "sectionWidth": 240 }
        });
        let settings =
            KanbanPreparationSettings::resolve(&cfg, label_style("Typed, sans-serif", 24.0));

        assert_eq!(settings.section_width, 240.0);
        assert_eq!(
            settings.text_style.font_family.as_deref(),
            Some("Typed, sans-serif")
        );
        assert_eq!(settings.text_style.font_size, 24.0);
    }

    #[test]
    fn kanban_layout_settings_mirror_mindmap_viewport_precedence() {
        let cfg = json!({
            "mindmap": {
                "padding": 5,
                "useMaxWidth": false
            },
            "kanban": {
                "padding": 12,
                "useMaxWidth": true
            }
        });
        let settings = KanbanPreparationSettings::resolve_for_test(&cfg);

        assert_eq!(settings.viewbox_padding, 5.0);
        assert!(!settings.use_max_width);
    }

    #[test]
    fn kanban_viewport_falls_back_to_kanban_section_when_mindmap_absent_or_null() {
        for cfg in [
            json!({
                "kanban": {
                    "padding": 14,
                    "useMaxWidth": false
                }
            }),
            json!({
                "mindmap": {
                    "padding": null,
                    "useMaxWidth": null
                },
                "kanban": {
                    "padding": 14,
                    "useMaxWidth": false
                }
            }),
        ] {
            let settings = KanbanPreparationSettings::resolve_for_test(&cfg);
            assert_eq!(settings.viewbox_padding, 14.0);
            assert!(!settings.use_max_width);
        }
    }

    #[test]
    fn kanban_layout_settings_zero_section_width_falls_back_like_mermaid() {
        let cfg = json!({
            "kanban": {
                "sectionWidth": 0
            }
        });
        let settings = KanbanPreparationSettings::resolve_for_test(&cfg);

        assert_eq!(settings.section_width, DEFAULT_SECTION_WIDTH);
    }

    #[test]
    fn kanban_ticket_settings_preserve_nonempty_base_url_and_exact_loose_spelling() {
        for (url, level, expected) in [
            (
                "https://example.invalid/#TICKET#",
                "loose",
                Some(MermaidNavigationSecurity::Loose),
            ),
            ("   ", " loose ", Some(MermaidNavigationSecurity::Sanitized)),
            ("", "loose", None),
        ] {
            let cfg = json!({"securityLevel": level, "kanban": {"ticketBaseUrl": url}});
            let ticket = KanbanPreparationSettings::resolve_for_test(&cfg).ticket;
            assert_eq!(
                ticket.map(|ticket| (ticket.base_url, ticket.security)),
                expected.map(|security| (url, security))
            );
        }
    }
}
