use crate::{Result, resource::ResourceContext};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct CellPoint {
    pub x: usize,
    pub y: usize,
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Insets {
    pub left: usize,
    pub top: usize,
    pub right: usize,
    pub bottom: usize,
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct CellRect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl CellRect {
    pub const fn new(x: usize, y: usize, width: usize, height: usize) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
    pub fn right(self) -> usize {
        self.x.saturating_add(self.width)
    }
    pub fn bottom(self) -> usize {
        self.y.saturating_add(self.height)
    }
    pub fn inset(self, padding: Insets) -> Self {
        let x = self.x.saturating_add(padding.left).min(self.right());
        let y = self.y.saturating_add(padding.top).min(self.bottom());
        Self::new(
            x,
            y,
            self.right().saturating_sub(x).saturating_sub(padding.right),
            self.bottom()
                .saturating_sub(y)
                .saturating_sub(padding.bottom),
        )
    }
    pub fn intersection(self, other: Self) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        (right > x && bottom > y).then(|| Self::new(x, y, right - x, bottom - y))
    }
    pub fn overlaps(self, other: Self) -> bool {
        self.intersection(other).is_some()
    }

    pub fn place_label(
        self,
        anchor: CellPoint,
        cols: usize,
        radius: usize,
        occupied: &mut Vec<Self>,
        resources: &ResourceContext,
    ) -> Result<Option<Self>> {
        if cols == 0 || cols > self.width || self.height == 0 {
            return Ok(None);
        }
        resources.grid_extent(self.width, self.height)?;
        for distance in 0..=radius.min(self.height) {
            resources.charge_layout_work(1)?;
            for row in [
                anchor.y.checked_add(distance),
                anchor.y.checked_sub(distance),
            ]
            .into_iter()
            .flatten()
            {
                if row < self.y || row >= self.bottom() {
                    continue;
                }
                for start in [
                    anchor.x.checked_add(1),
                    anchor.x.checked_sub(cols),
                    anchor.x.checked_sub(cols / 2),
                ]
                .into_iter()
                .flatten()
                {
                    resources.charge_layout_work(1)?;
                    let rect = Self::new(start, row, cols, 1);
                    if rect.intersection(self) != Some(rect)
                        || (row == anchor.y && (start..rect.right()).contains(&anchor.x))
                    {
                        continue;
                    }
                    resources.charge_layout_work(occupied.len())?;
                    if occupied.iter().any(|other| rect.overlaps(*other)) {
                        continue;
                    }
                    occupied
                        .try_reserve(1)
                        .map_err(|_| crate::AsciiError::allocation_failed("ascii_labels"))?;
                    occupied.push(rect);
                    return Ok(Some(rect));
                }
            }
        }
        Ok(None)
    }
}
