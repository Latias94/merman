//! Bridges the operation environment and canonical routes to the Architecture writer.

use crate::{DiagramFamilyId, Result, family::ArchitectureFamilyArtifact};
use merman_model::presentation::PresentationMetadata;
use merman_render_core::root_svg::RootedSvg;
use merman_render_graph::architecture::{self, ArchitectureSvgContext};

use super::SvgExecution;

#[cfg(all(test, feature = "layout-shoal"))]
mod shoal_tests;

pub(super) fn render(
    artifact: &ArchitectureFamilyArtifact<'_>,
    metadata: &PresentationMetadata,
    options: &SvgExecution<'_>,
) -> Result<RootedSvg> {
    let diagram_id = options.diagram_id_or("architecture");
    let context = ArchitectureSvgContext::new(
        diagram_id,
        options.root_viewport(DiagramFamilyId::ARCHITECTURE, diagram_id),
        options.work_meter(),
        options.text_measurer(),
        options.icon_registry(),
        options.timing(),
    );
    #[cfg(feature = "layout-shoal")]
    let context = match artifact.shoal() {
        Some(geometry) => {
            let session = options.family.session();
            let title_viewport_width = geometry.placement().adaptation.map(|adaptation| {
                let canvas_padding = session
                    .native_theme()
                    .map_or(0.0, |theme| theme.resolved().canvas().padding_px);
                adaptation.requested_width() - 2.0 * canvas_padding
            });
            context
                .with_shoal(
                    geometry,
                    session.operation_context(),
                    session.canvas_background(),
                )
                .with_shoal_title(metadata.title.as_deref(), title_viewport_width)
        }
        None => context,
    };
    architecture::render_architecture_diagram_svg_typed_with_config(
        artifact.pair().layout(),
        artifact.pair().semantic(),
        &metadata.effective_config,
        &context,
    )
}

#[cfg(feature = "layout-shoal")]
mod canonical {
    use crate::{
        Result,
        architecture::{ArchitectureShoalGeometry, ROUTE_CORNER_RADIUS, labels::SvgLine},
        graph_layout::route_paint::RouteStyle,
    };
    use merman_render_core::{
        Bounds, LayoutEdge, LayoutLabel, LayoutPoint, resources::OperationWorkMeter,
        route_paint::CanonicalPaintScratch,
    };
    use merman_render_graph::architecture::{
        ArchitectureCanonicalEdge, ArchitectureCanonicalGroup, ArchitectureCanonicalSvg,
        ArchitecturePlacedText,
    };

    impl ArchitectureCanonicalSvg for ArchitectureShoalGeometry {
        fn group_count(&self) -> usize {
            self.groups.len()
        }

        fn group(&self, ordinal: usize) -> ArchitectureCanonicalGroup {
            let group = &self.groups[ordinal];
            ArchitectureCanonicalGroup {
                parent: group.parent,
                x: group.rect.x,
                y: group.rect.y,
                width: group.rect.width,
                height: group.rect.height,
                icon_origin: group.icon_origin.map(|p| LayoutPoint { x: p.x, y: p.y }),
            }
        }

        fn service_title(&self, ordinal: usize) -> Option<(&[SvgLine], LayoutPoint)> {
            let title = self.service_titles[ordinal].as_ref()?;
            let anchor = LayoutPoint {
                x: title.anchor.x,
                y: title.anchor.y,
            };
            Some((&title.text.lines, anchor))
        }

        fn junction_diameter(&self, ordinal: usize) -> Option<f64> {
            self.junction_diameters.get(ordinal).copied()
        }

        fn junction_wire_ends(&self, edge_id: &str) -> [bool; 2] {
            self.routes.junction_wire_ends(edge_id)
        }

        fn group_title(&self, ordinal: usize) -> Option<ArchitecturePlacedText<'_>> {
            let title = self.groups[ordinal].title.as_ref()?;
            Some(ArchitecturePlacedText {
                lines: &title.text.lines,
                anchor: LayoutPoint {
                    x: title.anchor.x,
                    y: title.anchor.y,
                },
                bounds: title.text.bounds_at(title.anchor),
            })
        }

        fn group_title_row_widths(&self, ordinal: usize) -> &[f64] {
            &self.groups[ordinal].title_row_widths
        }

        fn struck_heading(&self, ordinal: usize) -> Option<Bounds> {
            self.groups[ordinal].struck_heading.clone()
        }

        fn edge_label(
            &self,
            ordinal: usize,
            label: Option<&LayoutLabel>,
        ) -> Option<ArchitecturePlacedText<'_>> {
            let (label, text) = label.zip(self.edge_labels[ordinal].as_ref())?;
            let anchor = text.centered_at(label);
            Some(ArchitecturePlacedText {
                lines: &text.lines,
                anchor: LayoutPoint {
                    x: anchor.x,
                    y: anchor.y,
                },
                bounds: text.bounds_at(anchor),
            })
        }

        fn paint_edge<'points>(
            &self,
            edge: &LayoutEdge,
            work_meter: &OperationWorkMeter,
            scratch: &'points mut CanonicalPaintScratch,
        ) -> Result<ArchitectureCanonicalEdge<'points>> {
            let route_style = match self.route_style {
                // Bound the bend within the grid's right-angle channels.
                RouteStyle::Curved => RouteStyle::Rounded(ROUTE_CORNER_RADIUS),
                style => style,
            };
            let painted = self.routes.paint_with_borrowed_points(
                edge,
                kurbo::Vec2::ZERO,
                self.edge_stroke_outset,
                route_style,
                work_meter,
                scratch,
            )?;
            Ok(ArchitectureCanonicalEdge {
                path: painted.path,
                data_points: painted.data_points,
                marker_points: painted.marker_points,
                markers: painted.markers,
            })
        }
    }
}
