//! Resolve ink over painted surfaces, including transparent embedding backgrounds.

use super::edge_label_background::{adaptive_text_ink, literal_fill};
use merman_theme_contract::v2::Color;

const BLACK: Color = Color::rgb(0, 0, 0);
const WHITE: Color = Color::rgb(255, 255, 255);
const EXTREME_INKS: [(&str, Color); 2] = [("#000000", BLACK), ("#FFFFFF", WHITE)];
pub const GRAPHIC_CONTRAST: f64 = 3.0;
pub const TEXT_CONTRAST: f64 = 4.5;

/// The darkest and lightest possible composites of one painted surface.
#[derive(Clone, Copy)]
pub struct Backdrop {
    colors: [Color; 2],
    authored: bool,
}

impl Backdrop {
    pub fn new(fill: Color, authored: bool) -> Self {
        Self {
            colors: [BLACK, WHITE].map(|host| fill.composite(host, 1.0)),
            authored,
        }
    }

    pub fn over(self, fill: Color, opacity: f64, authored: bool) -> Self {
        Self {
            colors: self.colors.map(|under| fill.composite(under, opacity)),
            authored: authored || (self.authored && (fill.channels()[3] < 255 || opacity < 1.0)),
        }
    }

    pub fn is_authored(self) -> bool {
        self.authored
    }

    pub fn opaque_color(self) -> Option<Color> {
        (self.colors[0] == self.colors[1]).then_some(self.colors[0])
    }

    fn contrast(self, ink: Color) -> f64 {
        let [dark, light] = self.colors;
        // An unknown host can produce any luminance between these two composites.
        if dark != light
            && (dark.contrast(BLACK)..=light.contrast(BLACK)).contains(&ink.contrast(BLACK))
        {
            return 1.0;
        }
        ink.contrast(dark).min(ink.contrast(light))
    }

    fn pair_contrast(self, ink: Color, outline: Color) -> f64 {
        let [first, second] = [ink, outline].map(|color| color.contrast(BLACK));
        let [dark, light] = self.colors.map(|color| color.contrast(BLACK));
        let low = first.min(second);
        let high = first.max(second);
        // Contrast against black is proportional to luminance plus the WCAG offset.
        // The lighter ink wins below the geometric mean and the darker ink wins above it.
        let worst = (low * high).sqrt().clamp(dark, light);
        (high / worst).max(worst / low)
    }
}

/// Keeps the default ink when it is readable on every sampled surface. Otherwise tries
/// a single contrasting ink, then a contrasting outline when the path spans both tones.
/// A caller with explicit foreground paint should preserve it without invoking this function.
pub fn resolve<'a>(
    default_ink: &'a str,
    samples: &[Backdrop],
    minimum: f64,
) -> Option<(&'a str, Option<Color>)> {
    if !samples.iter().any(|sample| sample.authored) {
        return None;
    }
    let preferred = literal_fill(default_ink).filter(|color| color.channels()[3] == u8::MAX)?;
    let score = |color| {
        samples
            .iter()
            .map(|sample| sample.contrast(color))
            .fold(f64::INFINITY, f64::min)
    };
    if score(preferred) >= minimum {
        return Some((default_ink, None));
    }

    let worst = samples
        .iter()
        .flat_map(|sample| sample.colors)
        .min_by(|a, b| preferred.contrast(*a).total_cmp(&preferred.contrast(*b)));
    let adaptive = worst
        .and_then(|surface| adaptive_text_ink(surface, preferred))
        .and_then(|color| Color::parse(color).ok().map(|parsed| (color, parsed)));
    for (color, candidate) in adaptive.into_iter().chain(EXTREME_INKS) {
        if score(candidate) >= minimum {
            return Some((color, None));
        }
    }

    for (_, outline) in EXTREME_INKS {
        if preferred.contrast(outline) >= minimum
            && samples
                .iter()
                .all(|sample| sample.pair_contrast(preferred, outline) >= minimum)
        {
            return Some((default_ink, Some(outline)));
        }
    }
    if preferred.contrast(BLACK) >= preferred.contrast(WHITE) {
        Some(("#FFFFFF", Some(BLACK)))
    } else {
        Some(("#000000", Some(WHITE)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn casing_can_keep_the_default_ink_across_unknown_backgrounds() {
        let surface = Backdrop::new(Color::TRANSPARENT, true);
        let preferred = Color::rgb(170, 187, 204);
        assert_eq!(surface.contrast(preferred), 1.0);
        assert!(
            (surface.pair_contrast(preferred, BLACK) - preferred.contrast(BLACK).sqrt()).abs()
                < 1e-12
        );
        assert_eq!(
            resolve("#AABBCC", &[surface], GRAPHIC_CONTRAST),
            Some(("#AABBCC", Some(BLACK)))
        );
        for background in [BLACK, WHITE] {
            let solid = Backdrop::new(background, false);
            assert_eq!(solid.opaque_color(), Some(background));
            assert_eq!(
                solid.pair_contrast(preferred, BLACK),
                preferred
                    .contrast(background)
                    .max(BLACK.contrast(background))
            );
        }
    }
}
