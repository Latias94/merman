use super::{Alignment, Glyphs, width, wrap};
use crate::{
    AsciiColorRole as Role, AsciiError, AsciiRenderOptions, Result, canvas::Canvas,
    resource::ResourceContext, safe_text::SafeTextLine,
};

pub struct Column<'a> {
    pub name: &'a str,
    pub alignment: Alignment,
    pub role: Role,
}
impl<'a> Column<'a> {
    pub fn text(name: &'a str) -> Self {
        Self {
            name,
            alignment: Alignment::Left,
            role: Role::Text,
        }
    }
    pub fn number(name: &'a str) -> Self {
        Self {
            name,
            alignment: Alignment::Right,
            role: Role::StatusEmphasis,
        }
    }
}
pub struct Table<'a> {
    pub columns: &'a [Column<'a>],
    pub rows: &'a [&'a [&'a str]],
    pub header_divider: bool,
}
impl Table<'_> {
    fn widths(
        &self,
        available: usize,
        options: &AsciiRenderOptions,
        resources: &ResourceContext,
    ) -> Result<Vec<usize>> {
        let count = self.columns.len();
        if count == 0 || self.rows.iter().any(|row| row.len() != count) {
            return Err(AsciiError::InvalidOption {
                field: "columns",
                message: "rows must match a nonempty schema",
            });
        }
        resources.grid_extent(count, self.rows.len() + 1)?;
        let mut widths = vec![1; count];
        let mut minimum = vec![1; count];
        for (index, column) in self.columns.iter().enumerate() {
            for value in std::iter::once(column.name).chain(self.rows.iter().map(|row| row[index]))
            {
                for line in value.split('\n') {
                    let safe = SafeTextLine::try_from_raw(
                        line,
                        options.terminal_width_profile,
                        resources,
                    )?;
                    widths[index] = widths[index].max(safe.width());
                    for cluster in
                        unicode_segmentation::UnicodeSegmentation::graphemes(safe.as_str(), true)
                    {
                        minimum[index] = minimum[index].max(width(cluster, options));
                    }
                }
            }
        }
        let required = minimum.iter().try_fold(count - 1, |total, &cells| {
            resources.checked_grid_add(total, cells)
        })?;
        if required > available {
            return Err(AsciiError::WidthOverflow {
                max_width: available,
                actual_width: required,
                profile: options.terminal_width_profile,
            });
        }
        let mut spare = available - required;
        let mut order: Vec<_> = (0..count).collect();
        resources.charge_layout_work_product(count, count.ilog2() as usize + 1)?;
        order.sort_unstable_by_key(|&index| (widths[index] - minimum[index], index));
        for (position, index) in order.into_iter().enumerate() {
            let extra = (widths[index] - minimum[index]).min(spare.div_ceil(count - position));
            widths[index] = minimum[index] + extra;
            spare -= extra;
        }
        Ok(widths)
    }
    pub fn render(
        &self,
        available: usize,
        options: &AsciiRenderOptions,
        resources: &ResourceContext,
    ) -> Result<Canvas> {
        let widths = self.widths(available, options, resources)?;
        let cols = widths.iter().sum::<usize>() + widths.len() - 1;
        let mut height = usize::from(self.header_divider);
        let mut rows = Vec::new();
        for index in 0..=self.rows.len() {
            let mut cells = Vec::new();
            let mut lines = 1;
            for (col, column) in self.columns.iter().enumerate() {
                let value = if index == 0 {
                    column.name
                } else {
                    self.rows[index - 1][col]
                };
                let wrapped = wrap(value, widths[col], options, resources)?;
                lines = lines.max(wrapped.len());
                cells.push(wrapped);
            }
            height = resources.checked_grid_add(height, lines)?;
            resources.grid_extent(cols, height)?;
            rows.push((cells, lines));
        }
        resources.charge_layout_work_product(cols, height)?;
        let mut canvas = Canvas::try_with_controlled_resources(
            cols,
            height,
            options.terminal_width_profile,
            resources,
        )?;
        let mut top = 0;
        for (index, (cells, lines)) in rows.into_iter().enumerate() {
            let mut left = 0;
            for (col, cell) in cells.into_iter().enumerate() {
                let column = &self.columns[col];
                let role = if index == 0 {
                    Role::Section
                } else {
                    column.role
                };
                for (offset, line) in cell.iter().enumerate() {
                    let start = left + column.alignment.offset(widths[col], width(line, options));
                    canvas.write_text_role(start, top + offset, line, role)?;
                }
                left += widths[col] + 1;
            }
            top += lines;
            if index == 0 && self.header_divider {
                let divider = Glyphs::new(options).horizontal;
                for col in 0..cols {
                    canvas.try_set_role(col, top, divider, Role::GroupBorder)?;
                }
                top += 1;
            }
        }
        Ok(canvas)
    }
}
