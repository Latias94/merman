use std::borrow::Cow;

use merman_theme_contract::v2::{DataPalette, FamilyTheme};

#[derive(Debug)]
pub(crate) struct TimelineNativeStyle {
    palette: DataPalette,
    pub(crate) text: String,
    pub(crate) title: String,
    pub(crate) connector: String,
    pub(crate) connector_width: f64,
    pub(crate) border: String,
    pub(crate) border_width: String,
    pub(crate) radius: f64,
    pub(crate) container_radius: f64,
    pub(crate) accent_width: f64,
    pub(crate) node_weight: String,
    event_fill: String,
}

impl TimelineNativeStyle {
    pub(super) fn new(theme: &FamilyTheme, node_weight: String) -> Self {
        let roles = &theme.roles;
        Self {
            palette: theme.data.clone(),
            text: roles.text_primary.to_string(),
            title: roles.text_title.to_string(),
            connector: roles.stroke_connector.to_string(),
            connector_width: theme.form.connector_width,
            border: roles.stroke_border.to_string(),
            border_width: theme.form.stroke_width.to_string(),
            radius: theme.form.radius,
            container_radius: theme.form.container_radius,
            accent_width: theme.form.stroke_width * 2.0,
            node_weight,
            event_fill: roles.surface_node.to_string(),
        }
    }

    pub(crate) fn card_paint(
        &self,
        ordinal: usize,
        event: bool,
    ) -> (Cow<'_, str>, Cow<'_, str>, Option<Cow<'_, str>>) {
        let fill = if event {
            Cow::Borrowed(self.event_fill.as_str())
        } else {
            Cow::Owned(self.palette.fill(ordinal).to_string())
        };
        let text = if event {
            Cow::Borrowed(self.text.as_str())
        } else {
            Cow::Owned(self.palette.fill_ink(ordinal).to_string())
        };
        let accent = event.then(|| Cow::Owned(self.palette.ink(ordinal).to_string()));
        (fill, text, accent)
    }
}
