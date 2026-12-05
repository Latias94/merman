pub(crate) const FRAME_WIDTH: f64 = 8.0;

pub(crate) fn inner_width(total: f64) -> f64 {
    (total - 2.0 * FRAME_WIDTH).max(1.0)
}

pub(crate) fn diamond_translation(width: f64, height: f64, centered: bool) -> [f64; 2] {
    [
        -width / 2.0 + if centered { 0.0 } else { 0.5 },
        height / 2.0,
    ]
}

pub(crate) fn circle_radius(width: f64, height: f64) -> f64 {
    (width.max(1.0).min(height.max(1.0)) / 2.0).max(0.5)
}
