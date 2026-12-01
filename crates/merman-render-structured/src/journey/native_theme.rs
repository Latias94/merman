use std::borrow::Cow;

use merman_model::presentation::PresentationConfig;
use merman_theme_contract::v2::{Color, DataPalette, FamilyTheme, Paint};

use super::JourneyMouthKind;

#[derive(Debug)]
pub(crate) struct JourneyNativeStyle {
    palette: DataPalette,
    canvas: Paint,
    export_fill_inks: Option<Vec<Color>>,
    pub(super) section_fills_owned: bool,
    pub(super) actor_colors_owned: bool,
    scores: [Color; 3],
    pub(crate) section_colors_owned: bool,
    pub(crate) text: String,
    pub(crate) connector: String,
    pub(crate) arrow: String,
    pub(crate) border: String,
    pub(crate) border_width: f64,
    pub(crate) radius: f64,
    pub(crate) container_radius: f64,
    pub(crate) label_weight: u16,
    pub(crate) title_weight: u16,
    task_fill: String,
}

impl JourneyNativeStyle {
    pub(super) fn new(theme: &FamilyTheme, config: &PresentationConfig) -> Self {
        let roles = &theme.roles;
        let connector = roles.stroke_guide.to_string();
        Self {
            palette: theme.data.clone(),
            canvas: roles.canvas.clone(),
            export_fill_inks: None,
            section_fills_owned: config.explicit_config_owns_path("journey.sectionFills"),
            actor_colors_owned: config.explicit_config_owns_path("journey.actorColours"),
            section_colors_owned: config.explicit_config_owns_path("journey.sectionColours"),
            scores: [roles.status_danger, roles.status_warn, roles.status_success],
            text: roles.text_primary.to_string(),
            arrow: connector.clone(),
            connector,
            border: roles.stroke_border.to_string(),
            border_width: theme.form.stroke_width,
            radius: theme.form.radius,
            container_radius: theme.form.container_radius,
            label_weight: theme.typography.label_weight,
            title_weight: theme.typography.title_weight,
            task_fill: roles.surface_node.to_string(),
        }
    }

    pub(super) fn actor_fill(&self, index: usize, source: &str) -> String {
        if self.actor_colors_owned {
            source.to_owned()
        } else {
            self.palette.ink(index).to_string()
        }
    }

    pub(super) fn section_fill(&self, ordinal: usize, source: &str) -> String {
        if self.section_fills_owned {
            source.to_owned()
        } else {
            self.palette.fill(ordinal).to_string()
        }
    }

    pub(super) fn task_fill(&self, source: &str, has_section: bool) -> String {
        if has_section && self.section_fills_owned {
            source.to_owned()
        } else {
            self.task_fill.clone()
        }
    }

    pub(super) fn apply_export_backdrop(
        &mut self,
        canvas: Option<Color>,
        export_backdrop: Option<Color>,
    ) {
        self.export_fill_inks = export_backdrop.and_then(|backdrop| {
            let host_canvas = canvas.map(Paint::Solid);
            let effective_canvas = host_canvas.as_ref().unwrap_or(&self.canvas);
            self.palette
                .fill_inks_for_export(effective_canvas, 1.0, backdrop)
        });
    }

    pub(crate) fn section_ink(&self, ordinal: usize) -> Cow<'_, str> {
        if self.section_fills_owned {
            Cow::Borrowed(&self.text)
        } else if let Some(inks) = &self.export_fill_inks {
            Cow::Owned(inks[ordinal % inks.len()].to_string())
        } else {
            Cow::Owned(self.palette.fill_ink(ordinal).to_string())
        }
    }

    pub(crate) fn face_paint(&self, mouth: &JourneyMouthKind) -> (Cow<'_, str>, &'static str) {
        let color = self.scores[match mouth {
            JourneyMouthKind::Sad => 0,
            JourneyMouthKind::Ambivalent => 1,
            JourneyMouthKind::Smile => 2,
        }];
        let ink =
            if Color::rgb(0, 0, 0).contrast(color) >= Color::rgb(255, 255, 255).contrast(color) {
                "#000"
            } else {
                "#FFF"
            };
        (Cow::Owned(color.to_string()), ink)
    }
}
