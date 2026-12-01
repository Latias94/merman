use merman_render_core::{
    number_format::canonicalize_number, theme_svg::marker::CanonicalMarkerSpec,
};
use merman_theme_contract::v2::{Color, Elevation, Form, MarkerStyle};

#[derive(Debug)]
pub struct SequenceNativeStyle {
    pub form: Form,
    pub elevation: Elevation,
    pub container: Color,
    pub title: Color,
}

impl SequenceNativeStyle {
    pub(crate) fn connector_width(&self) -> f64 {
        canonicalize_number(f64::from(self.form.connector_width as f32))
    }

    pub(crate) fn open_marker(&self) -> Option<CanonicalMarkerSpec> {
        if self.form.marker_style != MarkerStyle::Open {
            return None;
        }
        CanonicalMarkerSpec::new(MarkerStyle::Open, 12.0, self.connector_width())
    }

    pub(super) fn open_marker_layout(
        &self,
        activation_width: f64,
    ) -> Option<SequenceOpenMarkerLayout> {
        let marker = self.open_marker()?;
        let outline_outset = canonicalize_number(f64::from(self.form.stroke_width as f32)) / 2.0;
        Some(SequenceOpenMarkerLayout {
            endpoint_outset: outline_outset + marker.routing().trim,
            activation_width,
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct SequenceOpenMarkerLayout {
    pub(super) endpoint_outset: f64,
    pub(super) activation_width: f64,
}
