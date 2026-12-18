use super::{CellPoint, Glyphs};
use crate::{
    AsciiColorRole, AsciiRenderOptions, Result, canvas::Canvas, resource::ResourceContext,
};

#[derive(Clone, Copy, Debug)]
pub enum Direction {
    Horizontal,
    Vertical,
}
#[derive(Clone, Copy, Debug)]
pub struct Bar {
    pub direction: Direction,
    pub capacity: usize,
    pub maximum: f64,
    pub fractional: bool,
    pub role: AsciiColorRole,
}
impl Bar {
    pub fn draw(
        self,
        canvas: &mut Canvas,
        origin: CellPoint,
        value: f64,
        options: &AsciiRenderOptions,
        resources: &ResourceContext,
    ) -> Result<usize> {
        if !value.is_finite()
            || value == 0.0
            || self.maximum == 0.0
            || !self.maximum.is_finite()
            || self.capacity == 0
        {
            return Ok(0);
        }
        let glyphs = Glyphs::new(options);
        let blocks = match self.direction {
            Direction::Horizontal => glyphs.horizontal_blocks,
            Direction::Vertical => glyphs.vertical_blocks,
        };
        let units = if self.fractional && blocks[7] == '█' && value > 0.0 {
            8
        } else {
            1
        };
        let total = resources.checked_grid_mul(self.capacity, units)?;
        let filled =
            ((value.abs() / self.maximum.abs() * total as f64).round() as usize).clamp(1, total);
        let cells = filled.div_ceil(units);
        resources.charge_layout_work(cells)?;
        let horizontal = matches!(self.direction, Direction::Horizontal);
        let forward = horizontal == value.is_sign_positive();
        let start = if horizontal { origin.x } else { origin.y };
        let coordinate = |index: usize| {
            if forward {
                start.checked_add(index)
            } else {
                start.checked_sub(index)
            }
        };
        let point = |at| {
            if horizontal {
                (at, origin.y)
            } else {
                (origin.x, at)
            }
        };
        let (end_x, end_y) = point(coordinate(cells - 1).ok_or_else(|| resources.grid_overflow())?);
        if !canvas.contains(end_x, end_y) || !canvas.contains(origin.x, origin.y) {
            return Err(resources.grid_overflow());
        }
        for index in 0..cells {
            let (col, row) = point(coordinate(index).ok_or_else(|| resources.grid_overflow())?);
            let block = if units == 1 {
                7
            } else {
                (filled - index * units).min(8) - 1
            };
            canvas.try_set_role(col, row, blocks[block], self.role)?;
        }
        Ok(cells)
    }
}

pub fn format_value(value: f64) -> String {
    if !value.is_finite() {
        return "-".to_owned();
    }
    if value == 0.0 {
        return "0".to_owned();
    }
    value.to_string()
}
