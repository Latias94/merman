use std::f64::consts::{PI, TAU};
use std::mem;

use super::*;
use crate::resources::ResourceLimitId;
use crate::svg_bounds::SvgEndpointArc;

#[cfg(test)]
#[test]
fn corrected_tiny_arc_supplies_marker_tangents() {
    let commands = [
        DrawPathCommand::MoveTo { end: [0.0, 0.0] },
        DrawPathCommand::ArcTo {
            radii: [1e-310; 2],
            x_axis_rotation_deg: 0.0,
            large_arc: false,
            clockwise: true,
            end: [4.0, 0.0],
        },
    ];
    let meter = OperationWorkMeter::new(crate::resources::RenderResourcePolicy::default());
    let [start, end] = endpoints(&commands, &meter).unwrap().map(Option::unwrap);
    assert!((start.angle + PI / 2.0).abs() < 1e-12);
    assert!((end.angle - PI / 2.0).abs() < 1e-12);
}

impl DrawList {
    /// Bakes endpoint markers and edge overlays into ordinary paths in group paint order.
    ///
    /// On success, [`DrawList::markers`] and [`DrawList::edge_layers`] are emptied because all
    /// marker shapes and surface-contrast overlays have been materialized inline as clipped paths.
    ///
    /// # Errors
    ///
    /// Returns an error if edge-layer invariants fail, expanded geometry exceeds memory or layout
    /// JSON byte budgets, post-expansion validation fails, or `meter` reports cancellation.
    pub fn into_expanded_markers(self, meter: &OperationWorkMeter) -> Result<Self> {
        self.expand(meter, Encoding::Json)
    }

    /// Expands markers under the MDLB output lower bound and the shared memory ceiling.
    pub fn into_expanded_markers_for_binary(self, meter: &OperationWorkMeter) -> Result<Self> {
        self.expand(meter, Encoding::Binary)
    }

    fn expand(mut self, meter: &OperationWorkMeter, encoding: Encoding) -> Result<Self> {
        meter.checkpoint(OperationPhase::Emit)?;
        let DrawEdgeLayers { paths, clips } = mem::take(&mut self.0.edge_layers);
        let mut rows = (!paths.is_empty()).then(|| paths.into_iter());
        let mut expansion = Expansion {
            markers: &self.0.markers,
            meter,
            budget: ExpansionBudget {
                encoding,
                bytes: 0,
                minimum_output_bytes: 0,
            },
        };
        for group in &mut self.0.groups {
            meter.checkpoint(OperationPhase::Emit)?;
            let mut items = Vec::new();
            for item in mem::take(&mut group.items) {
                let layers = if group.role == DrawRole::Edge
                    && let Some(rows) = &mut rows
                {
                    rows.next()
                        .ok_or_else(|| invalid("missing edge layer row"))?
                } else {
                    Vec::new()
                };
                expansion.item(&mut items, item, &layers, &clips)?;
            }
            group.items = items;
        }
        if rows.is_some_and(|mut rows| rows.next().is_some()) {
            return Err(invalid("edge layers refer to absent paths"));
        }
        self.0.markers = Vec::new();
        self.0.validate(Some(meter))?;
        meter.checkpoint(OperationPhase::Emit)?;
        Ok(self)
    }
}

struct Expansion<'a> {
    markers: &'a [DrawMarker],
    meter: &'a OperationWorkMeter,
    budget: ExpansionBudget,
}

enum Encoding {
    Json,
    Binary,
}

struct ExpansionBudget {
    encoding: Encoding,
    bytes: usize,
    minimum_output_bytes: usize,
}

#[derive(Default)]
struct PathSize {
    commands: usize,
    clips: usize,
    cutouts: usize,
    circle_cutouts: usize,
}

impl PathSize {
    fn new(commands: usize, clips: usize, window: Option<&DrawClipWindow>) -> Self {
        Self {
            commands,
            clips,
            cutouts: window.map_or(0, |window| window.cutouts.len()),
            circle_cutouts: window.map_or(0, |window| window.circle_cutouts.len()),
        }
    }

    fn bytes(&self) -> usize {
        self.commands
            .saturating_mul(size_of::<DrawPathCommand>())
            .saturating_add(self.clips.saturating_mul(size_of::<DrawLocalClip>()))
            .saturating_add(self.cutouts.saturating_mul(size_of::<DrawClipRect>()))
            .saturating_add(
                self.circle_cutouts
                    .saturating_mul(size_of::<DrawClipCircle>()),
            )
    }

    fn minimum_json_bytes(&self) -> usize {
        self.commands
            .saturating_mul(r#"{"op":"close"}"#.len())
            .saturating_add(self.clips.saturating_mul(r#"{"kind":"rect"}"#.len()))
            .saturating_add(self.cutouts.saturating_mul(r#"{"min":[],"max":[]}"#.len()))
            .saturating_add(
                self.circle_cutouts
                    .saturating_mul(r#"{"center":[],"radius":0}"#.len()),
            )
    }
}

impl ExpansionBudget {
    fn reserve_item(
        &mut self,
        meter: &OperationWorkMeter,
        items: &mut Vec<DrawItem>,
        geometry: &PathSize,
        copy_geometry: bool,
    ) -> Result<()> {
        const MEMORY_BYTES_PER_OUTPUT_BYTE: usize = 8;
        const UNBOUNDED_POLICY_MEMORY_CEILING: usize = 128 * 1024 * 1024;
        let additional_slots = if items.len() == items.capacity() {
            items.len().max(1)
        } else {
            0
        };
        let slot_bytes = additional_slots.saturating_mul(size_of::<DrawItem>());
        let geometry_bytes = if copy_geometry { geometry.bytes() } else { 0 };
        let bytes = self
            .bytes
            .saturating_add(slot_bytes)
            .saturating_add(geometry_bytes);
        let minimum = match self.encoding {
            Encoding::Json => {
                r#"{"kind":"path","commands":[],"paint":{},"startMarker":null,"endMarker":null}"#
                    .len()
                    .saturating_add(geometry.minimum_json_bytes())
            }
            // The smallest non-path item is a circle (32 bytes + 4-byte offset).
            // A path owns its commands and local clip ids. Window definitions may be shared.
            Encoding::Binary if geometry.commands == 0 => 36,
            Encoding::Binary => 28usize
                .saturating_add(geometry.commands.saturating_mul(8))
                .saturating_add(geometry.clips.saturating_mul(4)),
        };
        meter.preflight_layout_json_bytes(self.minimum_output_bytes, minimum)?;
        if meter
            .policy()
            .value(ResourceLimitId::MaxLayoutJsonBytes)
            .is_some()
        {
            meter.preflight_layout_json_bytes(0, bytes.div_ceil(MEMORY_BYTES_PER_OUTPUT_BYTE))?;
        } else if bytes > UNBOUNDED_POLICY_MEMORY_CEILING {
            return Err(invalid(
                "expanded DrawList exceeds the standalone allocation ceiling",
            ));
        }
        items
            .try_reserve_exact(additional_slots)
            .map_err(|_| invalid("expanded DrawList item capacity"))?;
        self.bytes = bytes;
        self.minimum_output_bytes += minimum;
        Ok(())
    }
}

impl Expansion<'_> {
    fn item(
        &mut self,
        items: &mut Vec<DrawItem>,
        item: DrawItem,
        layers: &[DrawEdgeLayer],
        clips: &[Option<DrawSurfaceClip>],
    ) -> Result<()> {
        self.meter.checkpoint(OperationPhase::Emit)?;
        let (path, window) = match item {
            DrawItem::Path(path) => (path, None),
            DrawItem::WindowedPath { path, window } => (path, Some(window)),
            other if layers.is_empty() => {
                self.budget
                    .reserve_item(self.meter, items, &PathSize::default(), false)?;
                items.push(other);
                return Ok(());
            }
            _ => return Err(invalid("edge layers require a path")),
        };
        let has_markers = path.start_marker.is_some()
            || path.end_marker.is_some()
            || layers
                .iter()
                .any(|layer| layer.start_marker.is_some() || layer.end_marker.is_some());
        let endpoints = if has_markers {
            endpoints(&path.commands, self.meter)?
        } else {
            [None, None]
        };
        let base = items.len();
        self.budget.reserve_item(
            self.meter,
            items,
            &PathSize::new(path.commands.len(), path.clips.len(), window.as_ref()),
            false,
        )?;
        self.append_shaft(items, path, window, endpoints)?;
        for layer in layers {
            let clip = clips
                .get(layer.clip)
                .copied()
                .flatten()
                .ok_or_else(|| invalid("edge layer refers to an absent surface clip"))?;
            let (path, window) = shaft(&items[base]);
            let size = PathSize::new(
                path.commands.len(),
                path.clips.len().saturating_add(1),
                window,
            );
            self.budget.reserve_item(self.meter, items, &size, true)?;
            let (path, window) = shaft(&items[base]);
            self.meter.charge_emit_work(
                path.commands
                    .len()
                    .saturating_add(path.clips.len())
                    .saturating_add(1),
            )?;
            let mut paint = path.paint;
            paint
                .stroke
                .as_mut()
                .ok_or_else(|| invalid("edge layers require a stroke"))?
                .color = layer.color;
            let path = DrawPath {
                commands: path.commands.clone(),
                paint,
                start_marker: layer.start_marker,
                end_marker: layer.end_marker,
                clips: extend_clips(
                    &path.clips,
                    Some(DrawLocalClip::Rect {
                        bounds: clip.bounds,
                        radius: clip.radius,
                    }),
                ),
            };
            let window = self.copy_window(window)?;
            self.append_shaft(items, path, window, endpoints)?;
        }
        Ok(())
    }

    fn append_shaft(
        &mut self,
        items: &mut Vec<DrawItem>,
        mut path: DrawPath,
        window: Option<DrawClipWindow>,
        endpoints: [Option<Endpoint>; 2],
    ) -> Result<()> {
        let references = [path.start_marker.take(), path.end_marker.take()];
        let shaft_index = items.len();
        items.push(with_window(path, window));
        for (index, (reference, endpoint)) in references.into_iter().zip(endpoints).enumerate() {
            let (Some(reference), Some(endpoint)) = (reference, endpoint) else {
                continue;
            };
            let marker = self
                .markers
                .get(reference)
                .ok_or_else(|| invalid("path refers to an absent marker"))?;
            let (path, _) = shaft(&items[shaft_index]);
            let units = match marker.units {
                DrawMarkerUnits::UserSpaceOnUse => 1.0,
                DrawMarkerUnits::StrokeWidth => {
                    path.paint.stroke.map_or(1.0, |stroke| stroke.width)
                }
            };
            if units == 0.0 {
                continue;
            }
            let angle = match marker.orient {
                DrawMarkerOrient::AutoStartReverse if index == 0 => endpoint.angle + PI,
                DrawMarkerOrient::Auto | DrawMarkerOrient::AutoStartReverse => endpoint.angle,
                DrawMarkerOrient::Angle(degrees) => degrees.rem_euclid(360.0).to_radians(),
            };
            let placement = Placement::new(marker, endpoint.point, angle, units);
            for (commands, mut paint) in std::iter::once((marker.commands.as_slice(), marker.paint))
                .chain(
                    marker
                        .extra_parts
                        .iter()
                        .map(|part| (part.commands.as_slice(), part.paint)),
                )
            {
                let (path, window) = shaft(&items[shaft_index]);
                let size = PathSize::new(
                    commands.len(),
                    path.clips
                        .len()
                        .saturating_add(usize::from(placement.clip.is_some())),
                    window.filter(|window| !window.separate_markers),
                );
                self.budget.reserve_item(self.meter, items, &size, true)?;
                let (path, window) = shaft(&items[shaft_index]);
                self.meter.charge_emit_work(
                    commands
                        .len()
                        .saturating_add(path.clips.len())
                        .saturating_add(usize::from(placement.clip.is_some()))
                        .saturating_add(1),
                )?;
                let mut transformed = Vec::with_capacity(commands.len());
                for chunk in commands.chunks(256) {
                    self.meter.checkpoint(OperationPhase::Emit)?;
                    transformed.extend(chunk.iter().map(|command| placement.command(*command)));
                }
                if let Some(stroke) = &mut paint.stroke {
                    stroke.width *= placement.scale;
                    stroke.dash = stroke
                        .dash
                        .map(|dash| dash.map(|length| length * placement.scale));
                    if marker.round_stroke {
                        stroke.line_cap = DrawLineCap::Round;
                        stroke.line_join = DrawLineJoin::Round;
                    }
                }
                let clips = extend_clips(&path.clips, placement.clip);
                let window = self.copy_window(window.filter(|window| !window.separate_markers))?;
                items.push(with_window(
                    DrawPath {
                        commands: transformed,
                        paint,
                        start_marker: None,
                        end_marker: None,
                        clips,
                    },
                    window,
                ));
            }
        }
        Ok(())
    }

    fn copy_window(&self, window: Option<&DrawClipWindow>) -> Result<Option<DrawClipWindow>> {
        if let Some(window) = window {
            self.meter.charge_emit_work(
                window
                    .cutouts
                    .len()
                    .saturating_add(window.circle_cutouts.len())
                    .saturating_add(1),
            )?;
        }
        Ok(window.cloned())
    }
}

fn extend_clips(clips: &[DrawLocalClip], clip: Option<DrawLocalClip>) -> Vec<DrawLocalClip> {
    let mut result = Vec::with_capacity(clips.len() + usize::from(clip.is_some()));
    result.extend_from_slice(clips);
    result.extend(clip);
    result
}

fn shaft(item: &DrawItem) -> (&DrawPath, Option<&DrawClipWindow>) {
    match item {
        DrawItem::Path(path) => (path, None),
        DrawItem::WindowedPath { path, window } => (path, Some(window)),
        _ => unreachable!("only shaft paths are inserted at saved shaft indices"),
    }
}

fn with_window(path: DrawPath, window: Option<DrawClipWindow>) -> DrawItem {
    match window {
        Some(window) => DrawItem::WindowedPath { path, window },
        None => DrawItem::Path(path),
    }
}

struct Placement {
    point: [f64; 2],
    reference: [f64; 2],
    rotation: DrawGroupTransform,
    angle: f64,
    scale: f64,
    clip: Option<DrawLocalClip>,
}

impl Placement {
    fn new(marker: &DrawMarker, point: [f64; 2], angle: f64, units: f64) -> Self {
        let (sin, cos) = angle.sin_cos();
        let mut rotation = DrawGroupTransform {
            columns: [[cos, sin], [-sin, cos]],
            translation: point,
        };
        let [ref_x, ref_y] = marker.reference;
        let (view_scale, viewport_ref) = match marker.view_box {
            Some(view) => {
                let scale = (marker.width / view.width).min(marker.height / view.height);
                (
                    scale,
                    [
                        (ref_x - view.x) * scale + (marker.width - view.width * scale) / 2.0,
                        (ref_y - view.y) * scale + (marker.height - view.height * scale) / 2.0,
                    ],
                )
            }
            None => (1.0, marker.reference),
        };
        let clip = (!marker.overflow_visible.unwrap_or(marker.round_stroke)).then(|| {
            rotation.translation = apply(rotation, viewport_ref.map(|value| -value * units));
            DrawLocalClip::TransformedRect {
                bounds: DrawBox {
                    x: 0.0,
                    y: 0.0,
                    width: marker.width,
                    height: marker.height,
                },
                transform: DrawGroupTransform {
                    columns: rotation
                        .columns
                        .map(|column| column.map(|value| value * units)),
                    translation: rotation.translation,
                },
            }
        });
        rotation.translation = point;
        Self {
            point,
            reference: marker.reference,
            rotation,
            angle,
            scale: view_scale * units,
            clip,
        }
    }

    fn command(&self, command: DrawPathCommand) -> DrawPathCommand {
        use DrawPathCommand::*;
        let map = |[x, y]: [f64; 2]| {
            if [x, y] == self.reference {
                self.point
            } else {
                apply(
                    self.rotation,
                    [
                        (x - self.reference[0]) * self.scale,
                        (y - self.reference[1]) * self.scale,
                    ],
                )
            }
        };
        match command {
            MoveTo { end } => MoveTo { end: map(end) },
            LineTo { end } => LineTo { end: map(end) },
            QuadTo { control, end } => QuadTo {
                control: map(control),
                end: map(end),
            },
            CubicTo {
                control1,
                control2,
                end,
            } => CubicTo {
                control1: map(control1),
                control2: map(control2),
                end: map(end),
            },
            ArcTo {
                radii,
                x_axis_rotation_deg,
                large_arc,
                clockwise,
                end,
            } => ArcTo {
                radii: radii.map(|radius| radius * self.scale),
                x_axis_rotation_deg: x_axis_rotation_deg + self.angle.to_degrees(),
                large_arc,
                clockwise,
                end: map(end),
            },
            Close => Close,
        }
    }
}

fn apply(transform: DrawGroupTransform, [x, y]: [f64; 2]) -> [f64; 2] {
    let [[xx, xy], [yx, yy]] = transform.columns;
    let [tx, ty] = transform.translation;
    [tx + (xx * x + yx * y), ty + (xy * x + yy * y)]
}

#[derive(Clone, Copy)]
struct Endpoint {
    point: [f64; 2],
    angle: f64,
}

#[derive(Clone, Copy)]
struct Subpath {
    start: [f64; 2],
    end: [f64; 2],
    has_segment: bool,
    outgoing: Option<f64>,
    incoming: Option<f64>,
}

impl Subpath {
    fn new(point: [f64; 2]) -> Self {
        Self {
            start: point,
            end: point,
            has_segment: false,
            outgoing: None,
            incoming: None,
        }
    }

    fn segment(&mut self, end: [f64; 2], tangents: Option<[f64; 2]>) {
        self.has_segment = true;
        if let Some([outgoing, incoming]) = tangents {
            self.outgoing.get_or_insert(outgoing);
            self.incoming = Some(incoming);
        }
        self.end = end;
    }

    fn finish(self, endpoints: &mut [Option<Endpoint>; 2], closed: bool) {
        if !self.has_segment {
            return;
        }
        let outgoing = self.outgoing.unwrap_or(0.0);
        let incoming = self.incoming.unwrap_or(0.0);
        let seam = closed.then(|| {
            let difference = outgoing - incoming;
            let delta = if difference.abs() > PI {
                difference - difference.signum() * TAU
            } else {
                difference
            };
            incoming + delta / 2.0
        });
        endpoints[0].get_or_insert(Endpoint {
            point: self.start,
            angle: seam.unwrap_or(outgoing),
        });
        endpoints[1] = Some(Endpoint {
            point: self.end,
            angle: seam.unwrap_or(incoming),
        });
    }
}

fn endpoints(
    commands: &[DrawPathCommand],
    meter: &OperationWorkMeter,
) -> Result<[Option<Endpoint>; 2]> {
    use DrawPathCommand::*;
    let mut endpoints = [None, None];
    let mut subpath = Subpath::new([0.0, 0.0]);
    meter.charge_emit_work(commands.len())?;
    for chunk in commands.chunks(256) {
        meter.checkpoint(OperationPhase::Emit)?;
        for &command in chunk {
            let start = subpath.end;
            match command {
                MoveTo { end } => {
                    subpath.finish(&mut endpoints, false);
                    subpath = Subpath::new(end);
                }
                LineTo { end } => {
                    subpath.segment(end, direction(start, end).map(|angle| [angle; 2]))
                }
                QuadTo { control, end } => {
                    subpath.segment(end, bezier_tangents(start, [control], end))
                }
                CubicTo {
                    control1,
                    control2,
                    end,
                } => subpath.segment(end, bezier_tangents(start, [control1, control2], end)),
                ArcTo {
                    radii,
                    x_axis_rotation_deg,
                    large_arc,
                    clockwise,
                    end,
                } if start != end => {
                    let tangents = if radii.contains(&0.0) {
                        direction(start, end).map(|angle| [angle; 2])
                    } else {
                        let arc = SvgEndpointArc {
                            start,
                            end,
                            radii,
                            x_axis_rotation_deg,
                            large_arc,
                            sweep: clockwise,
                        };
                        Some(
                            arc.to_center()
                                .ok_or_else(|| invalid("cannot resolve arc tangents"))?
                                .tangent_angles(),
                        )
                    };
                    subpath.segment(end, tangents);
                }
                ArcTo { .. } => {}
                Close => {
                    let end = subpath.start;
                    subpath.segment(end, direction(start, end).map(|angle| [angle; 2]));
                    subpath.finish(&mut endpoints, true);
                    subpath = Subpath::new(end);
                }
            }
        }
    }
    subpath.finish(&mut endpoints, false);
    Ok(endpoints)
}

fn bezier_tangents<const N: usize>(
    start: [f64; 2],
    controls: [[f64; 2]; N],
    end: [f64; 2],
) -> Option<[f64; 2]> {
    let outgoing = controls
        .into_iter()
        .chain([end])
        .find_map(|point| direction(start, point))?;
    let incoming = controls
        .into_iter()
        .rev()
        .chain([start])
        .find_map(|point| direction(point, end))?;
    Some([outgoing, incoming])
}

fn direction(from: [f64; 2], to: [f64; 2]) -> Option<f64> {
    (from != to).then(|| {
        let [dx, dy] = [to[0] - from[0], to[1] - from[1]];
        if dx.is_finite() && dy.is_finite() {
            dy.atan2(dx)
        } else {
            to[1].midpoint(-from[1]).atan2(to[0].midpoint(-from[0]))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{DrawPathCommand::*, *};
    use crate::resources::RenderResourcePolicy;

    fn assert_ends(commands: &[DrawPathCommand], expected: [([f64; 2], f64); 2]) {
        let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
        for (found, (point, degrees)) in endpoints(commands, &meter)
            .unwrap()
            .into_iter()
            .zip(expected)
        {
            let found = found.unwrap();
            assert_eq!(found.point, point);
            let difference = (found.angle - degrees.to_radians() + PI).rem_euclid(TAU) - PI;
            assert!(
                difference.abs() < 1e-10,
                "expected {degrees}°, got {}°",
                found.angle.to_degrees()
            );
        }
    }

    #[test]
    fn line_quad_and_cubic_endpoint_derivatives() {
        let start = MoveTo { end: [0.0, 0.0] };
        assert_ends(
            &[start, LineTo { end: [0.0, -2.0] }],
            [([0.0, 0.0], -90.0), ([0.0, -2.0], -90.0)],
        );
        assert_ends(
            &[
                start,
                QuadTo {
                    control: [0.0, 2.0],
                    end: [3.0, 2.0],
                },
            ],
            [([0.0, 0.0], 90.0), ([3.0, 2.0], 0.0)],
        );
        assert_ends(
            &[
                start,
                QuadTo {
                    control: [0.0, 0.0],
                    end: [2.0, 2.0],
                },
            ],
            [([0.0, 0.0], 45.0), ([2.0, 2.0], 45.0)],
        );
        assert_ends(
            &[
                start,
                CubicTo {
                    control1: [0.0, 0.0],
                    control2: [0.0, 2.0],
                    end: [2.0, 2.0],
                },
            ],
            [([0.0, 0.0], 90.0), ([2.0, 2.0], 0.0)],
        );
        assert_ends(
            &[
                start,
                CubicTo {
                    control1: [4.0, 0.0],
                    control2: [4.0, 3.0],
                    end: [4.0, 3.0],
                },
            ],
            [([0.0, 0.0], 0.0), ([4.0, 3.0], 90.0)],
        );
    }

    #[test]
    fn arcs_obey_rotation_sweep_radius_correction_and_degeneracy() {
        let start = MoveTo { end: [0.0, 0.0] };
        let arc = |radii, x_axis_rotation_deg, large_arc, clockwise, end| ArcTo {
            radii,
            x_axis_rotation_deg,
            large_arc,
            clockwise,
            end,
        };
        let end = [4.0, 0.0];
        assert_ends(
            &[start, arc([1.0, 0.5], 90.0, false, true, end)],
            [([0.0, 0.0], -90.0), (end, 90.0)],
        );
        assert_ends(
            &[start, arc([1.0, 0.5], 90.0, true, false, end)],
            [([0.0, 0.0], 90.0), (end, -90.0)],
        );
        assert_ends(
            &[start, arc([1.0, 1.0], 0.0, false, true, [1.0, 1.0])],
            [([0.0, 0.0], 0.0), ([1.0, 1.0], 90.0)],
        );
        assert_ends(
            &[start, arc([1.0, 1.0], 0.0, true, true, [1.0, 1.0])],
            [([0.0, 0.0], -90.0), ([1.0, 1.0], 180.0)],
        );
        assert_ends(
            &[
                start,
                arc([0.0, 1.0], 0.0, false, true, [0.0, 2.0]),
                arc([1.0, 1.0], 0.0, false, true, [0.0, 2.0]),
            ],
            [([0.0, 0.0], 90.0), ([0.0, 2.0], 90.0)],
        );
    }

    #[test]
    fn closed_seam_bisects_across_pi_and_zero_segments_stay_in_their_subpath() {
        let start = MoveTo { end: [0.0, 0.0] };
        let closed = [
            start,
            LineTo { end: [0.0, 0.0] },
            LineTo { end: [-10.0, 1.0] },
            LineTo { end: [10.0, 1.0] },
            Close,
        ];
        assert_ends(&closed, [([0.0, 0.0], 180.0); 2]);
        let commands: Vec<_> = closed
            .into_iter()
            .chain([
                MoveTo { end: [6.0, 5.0] },
                LineTo { end: [6.0, 6.0] },
                LineTo { end: [6.0, 6.0] },
            ])
            .collect();
        assert_ends(&commands, [([0.0, 0.0], 180.0), ([6.0, 6.0], 90.0)]);
        assert_ends(
            &[
                start,
                LineTo { end: [0.0, 0.0] },
                MoveTo { end: [1.0, 1.0] },
                LineTo { end: [1.0, 3.0] },
            ],
            [([0.0, 0.0], 0.0), ([1.0, 3.0], 90.0)],
        );
        assert_ends(
            &[
                start,
                LineTo { end: [1.0, 0.0] },
                Close,
                LineTo { end: [0.0, 1.0] },
            ],
            [([0.0, 0.0], 90.0), ([0.0, 1.0], 90.0)],
        );
    }
}
