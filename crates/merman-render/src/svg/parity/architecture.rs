//! Bridges the operation environment and canonical routes to the Architecture writer.

use crate::{DiagramFamilyId, Result, family::ArchitectureFamilyArtifact};
use merman_model::presentation::PresentationMetadata;
use merman_render_core::root_svg::RootedSvg;
use merman_render_graph::architecture::{self, ArchitectureSvgContext};

use super::SvgExecution;

#[cfg(all(test, feature = "layout-shoal"))]
mod shoal_tests;

#[cfg(all(feature = "native-compact", feature = "layout-shoal-flat"))]
pub(crate) fn with_native_compact_scene<T>(
    artifact: &ArchitectureFamilyArtifact<'_>,
    metadata: &PresentationMetadata,
    options: &SvgExecution<'_>,
    visit: impl FnOnce(
        &merman_render_core::paint_scene::PaintScene<'_>,
        merman_render_core::paint_scene::SceneEdgeLayers<'_>,
        merman_render_core::svg_css::SvgId<'_>,
    ) -> Result<T>,
) -> Result<T> {
    use merman_render_core::paint_scene::positioned::unsupported;
    use merman_theme_contract::v2::{Paint, Texture};

    let debug = options.debug;
    if !debug.include_nodes
        || !debug.include_edges
        || !debug.include_clusters
        || debug.include_cluster_debug_markers
        || debug.include_edge_id_labels
        || debug.include_timing_diagnostics
        || debug.flowchart_edge_trace.is_some()
    {
        return Err(unsupported("architecture-diagnostics"));
    }
    let session = options.family.session();
    let canvas = match (
        session.canvas_background(),
        options
            .native_family_theme()
            .map(|theme| &theme.roles.canvas),
    ) {
        (Some(color), _) => Some(color),
        (None, Some(Paint::Solid(color))) => Some(*color),
        (None, None) => None,
        (None, Some(Paint::LinearGradient(_))) => {
            return Err(unsupported("architecture-canvas-paint"));
        }
    };
    if canvas.is_some_and(|color| color.channels()[3] != 0)
        && session.native_theme().is_some_and(|theme| {
            theme
                .resolved()
                .canvas()
                .textures
                .iter()
                .any(|texture| !matches!(texture, Texture::None))
        })
    {
        return Err(unsupported("architecture-canvas-texture"));
    }

    let diagram_id = options.diagram_id_or("architecture");
    let geometry = artifact
        .shoal()
        .ok_or_else(|| unsupported("architecture-layout"))?;
    let context = ArchitectureSvgContext::new(
        diagram_id,
        options.root_viewport(DiagramFamilyId::ARCHITECTURE, diagram_id),
        options.work_meter(),
        options.text_measurer(),
        options.icon_registry(),
        options.timing(),
    )
    .with_diagram_title(metadata.title.as_deref())
    .with_shoal(geometry, session.operation_context(), canvas);
    architecture::with_native_compact_scene(
        artifact.pair().layout(),
        artifact.pair().semantic(),
        &metadata.effective_config,
        &context,
        session.allows_trusted_theme_css(),
        visit,
    )
}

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
    )
    .with_diagram_title(metadata.title.as_deref());
    #[cfg(feature = "layout-shoal-flat")]
    let context = match artifact.shoal() {
        Some(geometry) => {
            let session = options.family.session();
            context.with_shoal(
                geometry,
                session.operation_context(),
                session.canvas_background(),
            )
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

#[cfg(feature = "layout-shoal-flat")]
mod canonical {
    use crate::{
        Result,
        architecture::{ArchitectureShoalGeometry, ROUTE_CORNER_RADIUS},
        graph_layout::route_paint::RouteStyle,
    };
    use merman_render_core::{
        Bounds, LayoutEdge, LayoutLabel, LayoutPoint, resources::OperationWorkMeter,
        rough_svg::RoughRandomness, route_paint::CanonicalPaintScratch,
    };
    use merman_render_graph::architecture::{
        ArchitectureCanonicalEdge, ArchitectureCanonicalGroup, ArchitectureCanonicalSvg,
        ArchitecturePlacedText,
    };

    #[cfg(feature = "rough-svg")]
    use merman_render_core::{route_paint::PaintedRoute, route_types::Marker};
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

        fn service_title(&self, ordinal: usize) -> Option<ArchitecturePlacedText<'_>> {
            let title = self.service_titles[ordinal].as_ref()?;
            Some(ArchitecturePlacedText {
                lines: &title.text.lines,
                anchor: LayoutPoint {
                    x: title.anchor.x,
                    y: title.anchor.y,
                },
                bounds: title.text.bounds_at(title.anchor),
            })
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
            randomness: Option<&RoughRandomness>,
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
            let path = painted.path;
            #[cfg(feature = "rough-svg")]
            let mut path = path;
            #[cfg(not(feature = "rough-svg"))]
            let sketch = if randomness.is_some() {
                return Err(crate::family::missing_rough_svg("architecture"));
            } else {
                None
            };
            #[cfg(feature = "rough-svg")]
            let sketch = randomness
                .map(|randomness| sketch_route(&mut path, painted.markers, work_meter, randomness))
                .transpose()?;
            Ok(ArchitectureCanonicalEdge {
                path,
                data_points: painted.data_points,
                marker_points: painted.marker_points,
                markers: painted.markers,
                sketch,
            })
        }
    }

    #[cfg(feature = "rough-svg")]
    fn sketch_route(
        path: &mut PaintedRoute,
        markers: (Marker, Marker),
        work: &OperationWorkMeter,
        randomness: &RoughRandomness,
    ) -> Result<(String, kurbo::BezPath)> {
        work.charge_emit_work(path.d.len().div_ceil(32))?;
        let mut starts = path.d.match_indices('M').map(|(start, _)| start).peekable();
        let mut d = String::new();
        let mut geometry = kurbo::BezPath::new();
        let mut markers = markers;
        // Only the first subpath is the exterior shaft. The remaining subpaths are junction wires.
        while let Some(start) = starts.next() {
            let end = starts.peek().copied().unwrap_or(path.d.len());
            let (rough, subpath) =
                merman_render_core::rough_svg::constrained_rough_edge_with_geometry(
                    &path.d[start..end],
                    markers,
                    work,
                    randomness,
                )?;
            markers = Default::default();
            work.charge_emit_work(subpath.elements().len())?;
            geometry.extend(subpath);
            d.push_str(&rough);
        }
        if geometry.elements().is_empty() {
            return Err(crate::Error::InvalidModel {
                message: "Architecture sketch has no painted route".to_owned(),
            });
        }
        let bounds = geometry.control_box();
        path.bounds = Bounds {
            min_x: bounds.x0,
            min_y: bounds.y0,
            max_x: bounds.x1,
            max_y: bounds.y1,
        };
        Ok((std::mem::replace(&mut path.d, d), geometry))
    }
}
