use merman_theme_contract::v2::{Color, DataPalette, ResolvedThemeV2};

pub const MIN_PERCEPTUAL_OKLAB_DELTA: f64 = 0.035;

pub struct PaletteSignature {
    canvas: Color,
    node: Color,
    ink: Color,
    accent: Color,
    data: DataPalette,
}

impl PaletteSignature {
    pub fn new(theme: &ResolvedThemeV2, accent: Color) -> Self {
        Self {
            canvas: theme.roles().canvas.first_color(),
            node: theme.roles().surface_node,
            ink: theme.roles().text_primary,
            accent,
            data: theme.data().clone(),
        }
    }

    pub fn distance(&self, other: &Self) -> f64 {
        let categorical_ink = (0..6)
            .map(|slot| self.data.ink(slot).oklab_distance(other.data.ink(slot)))
            .sum::<f64>()
            / 6.0;
        let categorical_fill = (0..6)
            .map(|slot| self.data.fill(slot).oklab_distance(other.data.fill(slot)))
            .sum::<f64>()
            / 6.0;
        (self.canvas.oklab_distance(other.canvas)
            + self.node.oklab_distance(other.node)
            + self.accent.oklab_distance(other.accent)
            + self.ink.oklab_distance(other.ink)
            + categorical_ink
            + categorical_fill)
            / 6.0
    }
}
