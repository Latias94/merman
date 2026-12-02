use super::{MarkerEndpoint, PlannedRouteCellKind, RoutePlan};
use crate::error::{AsciiError, Result};
use crate::graph::charset::GraphCharset;
use crate::graph::layout::CanvasCoord;
use crate::graph::model::GraphDirection;
use crate::graph::routing::cell::{DIR_DOWN, DIR_LEFT, DIR_RIGHT, DIR_UP, route_char_directions};
use crate::graph::routing::path::StepDirection;
use crate::resource::ResourceContext;
use crate::text::display_width_with_profile;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::graph::routing) struct TerminalMarker {
    pub(in crate::graph::routing) footprint: MarkerFootprint,
    // The text is selected in the output direction. Its footprint is in routing coordinates.
    pub(in crate::graph::routing) text: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::graph::routing) struct MarkerFootprint {
    pub(in crate::graph::routing) left: CanvasCoord,
    pub(in crate::graph::routing) width: usize,
}

impl MarkerFootprint {
    pub(in crate::graph::routing) fn coordinates(self) -> impl Iterator<Item = CanvasCoord> {
        (0..self.width).map(move |offset| CanvasCoord {
            x: self.left.x + offset,
            ..self.left
        })
    }

    pub(in crate::graph::routing) fn contains(self, coord: CanvasCoord) -> bool {
        self.left.y == coord.y && coord.x >= self.left.x && coord.x - self.left.x < self.width
    }

    pub(in crate::graph::routing) fn intersects(self, other: Self) -> bool {
        self.contains(other.left) || other.contains(self.left)
    }
}

impl RoutePlan {
    pub(in crate::graph::routing) fn terminal_marker(
        &self,
        endpoint: MarkerEndpoint,
    ) -> Option<TerminalMarker> {
        self.terminal_markers[endpoint.index()]
    }

    pub(in crate::graph::routing) fn marker_footprint(
        &self,
        endpoint: MarkerEndpoint,
        coord: CanvasCoord,
    ) -> MarkerFootprint {
        self.terminal_marker(endpoint).map_or(
            MarkerFootprint {
                left: coord,
                width: 1,
            },
            |marker| marker.footprint,
        )
    }

    pub(in crate::graph::routing) fn prepare_terminal_markers(
        &mut self,
        charset: &GraphCharset,
        direction: GraphDirection,
        diagram_type: &'static str,
        resources: &ResourceContext,
    ) -> Result<bool> {
        let glyphs = [
            self.start_marker.glyphs(charset.unicode),
            self.end_marker.glyphs(charset.unicode),
        ];
        if glyphs == [None; 2] {
            return Ok(true);
        }

        let index = self.terminal_coordinate_index(resources)?;
        let start = self.terminal_candidate(MarkerEndpoint::Start, diagram_type)?;
        let end = self.terminal_candidate(MarkerEndpoint::End, diagram_type)?;
        for (glyphs, (endpoint, berth, other)) in glyphs.into_iter().zip([
            (MarkerEndpoint::Start, start, end),
            (MarkerEndpoint::End, end, start),
        ]) {
            let Some(glyphs) = glyphs else { continue };
            let heading = match (direction, berth.point_direction) {
                (GraphDirection::RightLeft, StepDirection::Left | StepDirection::Right)
                | (GraphDirection::BottomTop, StepDirection::Up | StepDirection::Down) => {
                    berth.point_direction.opposite()
                }
                _ => berth.point_direction,
            };
            let text = match heading {
                StepDirection::Left => glyphs.left,
                StepDirection::Right => glyphs.right,
                StepDirection::Up => glyphs.up,
                StepDirection::Down => glyphs.down,
            };
            resources.charge_layout_work(text.len())?;
            let width = display_width_with_profile(text, charset.width_profile);
            if width == 0 {
                return Err(AsciiError::UnsupportedFeature {
                    diagram_type,
                    feature: "empty relation marker glyphs",
                });
            }
            let (offset, axis) = match berth.point_direction {
                StepDirection::Left => (0, DIR_LEFT | DIR_RIGHT),
                StepDirection::Right => (width - 1, DIR_LEFT | DIR_RIGHT),
                StepDirection::Up | StepDirection::Down => {
                    let offset = if direction == GraphDirection::RightLeft {
                        (width - 1) / 2
                    } else {
                        width / 2
                    };
                    (offset, DIR_UP | DIR_DOWN)
                }
            };
            let Some(x) = berth.coord.x.checked_sub(offset) else {
                return Ok(false);
            };
            resources.checked_grid_add(x, width)?;
            let footprint = MarkerFootprint {
                left: CanvasCoord { x, ..berth.coord },
                width,
            };
            if footprint.contains(other.coord) {
                return Ok(false);
            }
            for coord in footprint.coordinates() {
                resources.charge_layout_work(1)?;
                if axis == (DIR_UP | DIR_DOWN) && coord != berth.coord {
                    if index.contains_key(&coord) {
                        return Ok(false);
                    }
                    continue;
                }
                let Some(cell_id) = index.get(&coord).copied().flatten() else {
                    return Ok(false);
                };
                let cell = self.cells[cell_id.index()];
                let directions = if cell.directions == 0 {
                    route_char_directions(cell.ch)
                } else {
                    cell.directions
                };
                if self.is_cell_suppressed(cell_id)
                    || cell.kind != PlannedRouteCellKind::RouteCell
                    || directions != axis
                {
                    return Ok(false);
                }
            }
            self.terminal_markers[endpoint.index()] = Some(TerminalMarker { footprint, text });
        }
        Ok(true)
    }
}
