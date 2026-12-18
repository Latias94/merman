use super::CellRect;
use crate::{Result, resource::ResourceContext};

#[derive(Clone, Copy, Debug)]
pub struct Grid {
    pub columns: usize,
    pub width: usize,
    gap: usize,
    base: usize,
    remainder: usize,
}
impl Grid {
    pub fn new(
        columns: usize,
        minimum: usize,
        natural: usize,
        gap: usize,
        max_width: Option<usize>,
        resources: &ResourceContext,
    ) -> Result<Self> {
        let width = max_width.unwrap_or(natural);
        if width == 0 || columns == 0 {
            return Err(crate::AsciiError::InvalidOption {
                field: "grid",
                message: "width and columns must be positive",
            });
        }
        resources.grid_extent(width, 1)?;
        let minimum = minimum.max(1);
        let extra = width.saturating_sub(minimum) / minimum.saturating_add(gap);
        let columns = columns.min(1 + extra);
        let content = width - (columns - 1) * gap;
        Ok(Self {
            columns,
            width,
            gap,
            base: content / columns,
            remainder: content % columns,
        })
    }
    pub fn cell(
        self,
        index: usize,
        height: usize,
        resources: &ResourceContext,
    ) -> Result<CellRect> {
        let column = index % self.columns;
        let row = index / self.columns;
        let x = column * self.base + column * self.gap + column.min(self.remainder);
        let y = resources.checked_grid_add(
            resources.checked_grid_mul(row, height)?,
            resources.checked_grid_mul(row, self.gap)?,
        )?;
        resources.grid_extent(self.width, resources.checked_grid_add(y, height)?)?;
        Ok(CellRect::new(
            x,
            y,
            self.base + usize::from(column < self.remainder),
            height,
        ))
    }
}
