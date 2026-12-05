#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
use super::prelude::{Result, SvgDiagramId, SvgOutput, escape_attr_display};
#[cfg(any(feature = "native-compact", feature = "lean-sequence"))]
use merman_render_core::paint_scene::ScenePathCommand;
use merman_theme_contract::v2::MarkerStyle;

pub(super) struct SequenceArrowhead {
    #[cfg(all(feature = "diagram-sequence", feature = "svg"))]
    path: &'static str,
    #[cfg(any(feature = "native-compact", feature = "lean-sequence"))]
    pub(super) commands: &'static [ScenePathCommand],
}

macro_rules! arrowhead {
    ([$start_x:literal, $start_y:literal] $(, [$x:literal, $y:literal])+; $end:literal) => {
        SequenceArrowhead {
            #[cfg(all(feature = "diagram-sequence", feature = "svg"))]
            path: concat!("M ", $start_x, " ", $start_y, $(" L ", $x, " ", $y,)+ $end),
            #[cfg(any(feature = "native-compact", feature = "lean-sequence"))]
            commands: &[
                ScenePathCommand::MoveTo([$start_x as f64, $start_y as f64]),
                $(ScenePathCommand::LineTo([$x as f64, $y as f64]),)+
                ScenePathCommand::Close,
            ],
        }
    };
}

pub(super) const fn sequence_arrowhead(style: MarkerStyle) -> SequenceArrowhead {
    match style {
        // Native Open uses the shared canonical marker before reaching this writer.
        MarkerStyle::Classic | MarkerStyle::Open => arrowhead!([-1, 0], [10, 5], [0, 10]; " z"),
        MarkerStyle::Stealth => arrowhead!([-1, 0], [10, 5], [-1, 10], [2, 5]; " Z"),
        MarkerStyle::Filled => arrowhead!([0, 0], [10, 5], [0, 10]; " Z"),
    }
}

macro_rules! arrowhead_viewport {
    ($ref_x:literal, $ref_y:literal, $width:literal, $height:literal) => {
        pub(super) const ARROWHEAD_REF_X: f64 = $ref_x;
        #[cfg(any(feature = "native-compact", feature = "lean-sequence"))]
        pub(super) const ARROWHEAD_REFERENCE: [f64; 2] = [ARROWHEAD_REF_X, $ref_y as f64];
        #[cfg(any(feature = "native-compact", feature = "lean-sequence"))]
        pub(super) const ARROWHEAD_SIZE: [f64; 2] = [$width as f64, $height as f64];

        #[cfg(all(feature = "diagram-sequence", feature = "svg"))]
        pub(super) fn write_arrowhead_def(
            out: &mut impl SvgOutput,
            id: SvgDiagramId<'_>,
            style: MarkerStyle,
        ) -> Result<()> {
            let arrowhead = sequence_arrowhead(style);
            let _ = write!(
                out,
                concat!(
                    r#"<defs><marker id="{}-arrowhead" refX=""#,
                    $ref_x,
                    r#"" refY=""#,
                    $ref_y,
                    r#"" markerUnits="userSpaceOnUse" markerWidth=""#,
                    $width,
                    r#"" markerHeight=""#,
                    $height,
                    r#"" orient="auto-start-reverse"><path d="{}"/></marker></defs>"#,
                ),
                escape_attr_display(id),
                arrowhead.path
            );
            out.checkpoint()
        }
    };
}

arrowhead_viewport!(7.9, 5, 12, 12);
