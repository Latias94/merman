use std::borrow::Cow;

use merman_model::families::gantt::GanttRenderTask;
use merman_model::presentation::PresentationConfig;

use merman_render_core::mermaid_style::font_family_css;
use merman_render_core::text::TextStyle;
use merman_theme_contract::v2::{Color, FamilyTheme};

use super::task_bar::GanttTaskBarState;

const WIREFRAME_OPACITY: f64 = 0.28;

pub(super) fn literal_color(paint: &str) -> Option<Color> {
    let [red, green, blue, alpha] = merman_model::css_color::parse(paint.trim())?
        .rgba
        .to_rgba8();
    Some(Color::rgba(red, green, blue, alpha))
}

fn contrasting_ink(preferred: Color, alternative: Color, backdrop: Color) -> Color {
    let ratio = |ink: Color| ink.composite(backdrop, 1.0).contrast(backdrop);
    if ratio(preferred) >= 4.5 {
        return preferred;
    }
    [alternative, Color::rgb(0, 0, 0), Color::rgb(255, 255, 255)]
        .into_iter()
        .max_by(|left, right| ratio(*left).total_cmp(&ratio(*right)))
        .unwrap_or(preferred)
}

#[derive(Debug)]
struct GanttBarPaint {
    fill: String,
    stroke: String,
    ink: String,
}

#[derive(Debug)]
pub(crate) struct GanttNativeStyle {
    pub(crate) text: String,
    pub(crate) label_weight: String,
    pub(crate) title_family: String,
    pub(crate) title_weight: u16,
    pub(crate) title_color: String,
    pub(crate) title_size: f64,
    pub(crate) guide: String,
    pub(crate) show_grid: bool,
    pub(crate) tick_size: f64,
    pub(crate) excluded_fill: String,
    pub(crate) excluded_opacity: f64,
    pub(crate) today: String,
    pub(crate) bar_radius: f64,
    pub(crate) bar_stroke_width: f64,
    bar_wireframe: bool,
    pub(super) task_font_size: Option<f64>,
    canvas: Color,
    primary: Color,
    emphasis: Color,
    outside_text: String,
    outside_done_text: String,
    clickable_text: String,
    vertical: String,
    milestone: String,
    milestone_ink: String,
    default: GanttBarPaint,
    active: GanttBarPaint,
    done: GanttBarPaint,
    critical: GanttBarPaint,
    container: String,
}

impl GanttNativeStyle {
    pub(super) fn new(
        theme: &FamilyTheme,
        config: &PresentationConfig,
        body_family: &str,
        base_size: f64,
    ) -> Self {
        let roles = &theme.roles;
        let typography = &theme.typography;
        let container = roles.surface_container;
        let border = roles.stroke_border;
        let guide = roles.stroke_guide;
        let strongest_ink =
            |fill| contrasting_ink(roles.text_primary, roles.text_on_emphasis, fill);
        let bar = |fill: Color, stroke: Color, ink: Color| GanttBarPaint {
            fill: fill.to_string(),
            stroke: stroke.to_string(),
            ink: ink.to_string(),
        };
        Self {
            text: roles.text_muted.to_string(),
            label_weight: typography.label_weight.to_string(),
            title_family: if config.explicit_config_owns_path("fontFamily") {
                body_family.to_owned()
            } else {
                font_family_css(typography.stack(typography.title_family))
            },
            title_weight: typography.title_weight,
            title_color: roles.text_title.to_string(),
            title_size: base_size * 1.25,
            guide: guide.to_string(),
            show_grid: theme.form.chart.gridlines,
            tick_size: base_size,
            excluded_fill: guide.to_string(),
            excluded_opacity: 0.28,
            today: roles.status_warn.to_string(),
            bar_radius: theme.form.chart.bar_radius,
            bar_stroke_width: theme.form.stroke_width,
            bar_wireframe: theme.form.chart.bar_wireframe,
            task_font_size: (!config.explicit_config_owns_path("gantt.fontSize"))
                .then_some(base_size),
            canvas: roles.canvas.first_color(),
            primary: roles.text_primary,
            emphasis: roles.text_on_emphasis,
            outside_text: roles.text_primary.to_string(),
            outside_done_text: roles.text_muted.to_string(),
            clickable_text: roles.text_title.to_string(),
            vertical: roles.text_title.to_string(),
            milestone: roles.text_title.to_string(),
            milestone_ink: strongest_ink(roles.text_title).to_string(),
            default: bar(theme.data.fill(0), border, theme.data.fill_ink(0)),
            active: bar(roles.status_info, border, strongest_ink(roles.status_info)),
            done: bar(container, border, roles.text_muted),
            critical: bar(
                roles.status_danger,
                roles.status_danger,
                strongest_ink(roles.status_danger),
            ),
            container: container.to_string(),
        }
    }

    pub(super) fn title_text_style(&self) -> TextStyle {
        TextStyle {
            font_family: Some(self.title_family.clone()),
            font_size: self.title_size,
            font_weight: Some(self.title_weight.to_string()),
            font_style: None,
        }
    }

    pub(crate) fn row_fill(&self, class: &str) -> &str {
        match class
            .strip_prefix("section section")
            .and_then(|suffix| suffix.parse::<usize>().ok())
        {
            Some(index) if index % 2 == 0 => &self.container,
            _ => "none",
        }
    }

    pub(crate) fn task_paint(&self, task: &GanttRenderTask) -> (&str, &str) {
        let state = GanttTaskBarState::from_task(task);
        let paint = self.bar(state);
        let fill = if task.milestone {
            &self.milestone
        } else {
            &paint.fill
        };
        let stroke = if task.vert {
            &self.vertical
        } else if state.is_critical() {
            &self.critical.stroke
        } else {
            &paint.stroke
        };
        (fill, stroke)
    }

    pub(crate) fn task_opacity(&self, task: &GanttRenderTask) -> f64 {
        if self.bar_wireframe && !task.milestone && !task.vert {
            WIREFRAME_OPACITY
        } else {
            1.0
        }
    }

    pub(crate) fn task_ink(
        &self,
        task: &GanttRenderTask,
        class: &str,
        row: Option<&str>,
        canvas: Option<Color>,
        export_backdrop: Option<Color>,
    ) -> Cow<'_, str> {
        let has = |value| class.split_ascii_whitespace().any(|token| token == value);
        let state = GanttTaskBarState::from_task(task);
        let paint = self.bar(state);
        if has("clickable") {
            return Cow::Borrowed(&self.clickable_text);
        }
        if task.vert {
            return Cow::Borrowed(&self.vertical);
        }
        let outside = has("taskTextOutsideLeft") || has("taskTextOutsideRight");
        let preferred = if outside {
            match state {
                GanttTaskBarState::Done | GanttTaskBarState::DoneCrit => &self.outside_done_text,
                _ => &self.outside_text,
            }
        } else if task.milestone {
            &self.milestone_ink
        } else {
            &paint.ink
        };

        let canvas = if let Some(backdrop) = export_backdrop {
            canvas.unwrap_or(self.canvas).composite(backdrop, 1.0)
        } else {
            let reference =
                contrasting_ink(Color::rgb(255, 255, 255), Color::rgb(0, 0, 0), self.primary);
            let reference = self.canvas.composite(reference, 1.0);
            canvas.map_or(reference, |color| color.composite(reference, 1.0))
        };
        let backdrop = row
            .and_then(literal_color)
            .map_or(canvas, |row| row.composite(canvas, 1.0));
        let backdrop = if outside {
            backdrop
        } else {
            let Some(bar_color) = literal_color(self.task_paint(task).0) else {
                return Cow::Borrowed(preferred);
            };
            bar_color.composite(backdrop, self.task_opacity(task))
        };
        let Some(preferred_color) = literal_color(preferred) else {
            return Cow::Borrowed(preferred);
        };
        let ink = contrasting_ink(preferred_color, self.emphasis, backdrop);
        if ink == preferred_color {
            Cow::Borrowed(preferred)
        } else {
            Cow::Owned(ink.to_string())
        }
    }

    fn bar(&self, state: GanttTaskBarState) -> &GanttBarPaint {
        match state {
            GanttTaskBarState::Default => &self.default,
            GanttTaskBarState::Active | GanttTaskBarState::ActiveCrit => &self.active,
            GanttTaskBarState::Done | GanttTaskBarState::DoneCrit => &self.done,
            GanttTaskBarState::Crit => &self.critical,
        }
    }
}
