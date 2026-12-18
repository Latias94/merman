use super::{Canvas, CellPoint, CellRect, Result, Role};
use crate::{resource::ResourceContext, safe_text::SafeTextLine};
use merman_ascii_core::primitives::Scale;
use std::collections::BTreeMap;

type LocatedLabel = (SafeTextLine, f64, f64, Role);
pub(super) struct Points {
    bounds: CellRect,
    names: Vec<(CellPoint, String, Role)>,
    markers: BTreeMap<(usize, usize), Vec<LocatedLabel>>,
    pub legend: Vec<String>,
}
impl Points {
    pub fn new(bounds: CellRect) -> Self {
        Self {
            bounds,
            markers: BTreeMap::new(),
            names: Vec::new(),
            legend: Vec::new(),
        }
    }
    pub fn project(&self, maturity: f64, visibility: f64) -> CellPoint {
        let scale = Scale::new(0.0, 1.0);
        CellPoint {
            x: self.bounds.x + scale.cell(maturity, self.bounds.width),
            y: self.bounds.y + scale.cell(1.0 - visibility, self.bounds.height),
        }
    }
    pub fn add(&mut self, name: SafeTextLine, horizontal: f64, vertical: f64, role: Role) {
        let point = self.project(horizontal, vertical);
        self.markers
            .entry((point.y, point.x))
            .or_default()
            .push((name, horizontal, vertical, role));
    }
    pub fn arrange(
        &mut self,
        mark: char,
        mut occupied: Vec<CellRect>,
        resources: &ResourceContext,
    ) -> Result<()> {
        for &(row, col) in self.markers.keys() {
            occupied.push(CellRect::new(col, row, 1, 1));
        }
        for ((row, col), group) in std::mem::take(&mut self.markers) {
            let anchor = CellPoint { x: col, y: row };
            if let [(name, _, _, role)] = group.as_slice()
                && let Some(rect) = self.bounds.place_label(
                    anchor,
                    name.width() + 1,
                    0,
                    &mut occupied,
                    resources,
                )?
            {
                let start = rect.x + usize::from(rect.x > col);
                self.names.push((
                    CellPoint { x: start, y: row },
                    name.as_str().to_owned(),
                    *role,
                ));
                self.names.push((anchor, mark.to_string(), *role));
                continue;
            }
            let first = self.legend.len() + 1;
            for (name, horizontal, vertical, _) in group {
                resources.charge_layout_work(name.plain_bytes() + 1)?;
                self.legend.push(format!(
                    "{}  {} ({horizontal}, {vertical})",
                    self.legend.len() + 1,
                    name.as_str()
                ));
            }
            let marker = if self.legend.len() == first {
                first.to_string()
            } else {
                format!("{first}+")
            };
            self.names.push((anchor, marker, Role::EdgeLabel));
        }
        Ok(())
    }
    pub fn draw(&self, canvas: &mut Canvas, bottom: usize) -> Result<()> {
        for (point, text, role) in &self.names {
            canvas.write_text_role(point.x, point.y, text, *role)?;
        }
        for (index, line) in self.legend.iter().enumerate() {
            canvas.write_text_role(0, bottom + index, line, Role::EdgeLabel)?;
        }
        Ok(())
    }
}
