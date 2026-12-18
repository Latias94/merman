use super::{CellPoint, Glyphs, top_border, wrap};
use crate::{
    AsciiColorRole as Role, AsciiError, AsciiRenderOptions, Result, canvas::Canvas,
    resource::ResourceContext, terminal::CanvasStyle,
};

#[derive(Default)]
pub struct Card<'a> {
    pub title: Option<&'a str>,
    pub title_in_border: bool,
    pub rounded: bool,
    pub subtitle: Option<&'a str>,
    pub body: &'a [&'a str],
    pub dividers: bool,
    pub badge: Option<&'a str>,
}

pub struct CardLayout {
    cols: usize,
    top: String,
    rows: Vec<Option<(String, Role)>>,
    glyphs: Glyphs,
    inset: usize,
    corners: [char; 4],
}

impl Card<'_> {
    pub fn layout(
        &self,
        cols: usize,
        options: &AsciiRenderOptions,
        resources: &ResourceContext,
    ) -> Result<CardLayout> {
        self.layout_with_inset(cols, 1, options, resources)
    }

    pub fn layout_padded(
        &self,
        cols: usize,
        options: &AsciiRenderOptions,
        resources: &ResourceContext,
    ) -> Result<CardLayout> {
        self.layout_with_inset(cols, 2, options, resources)
    }

    fn layout_with_inset(
        &self,
        cols: usize,
        inset: usize,
        options: &AsciiRenderOptions,
        resources: &ResourceContext,
    ) -> Result<CardLayout> {
        if cols <= 2 * inset {
            return Err(AsciiError::InvalidOption {
                field: "card",
                message: "a card requires at least one inner text column",
            });
        }
        let glyphs = Glyphs::new(options);
        let title = self.title.filter(|_| self.title_in_border && cols >= 5);
        let top = top_border(
            title.unwrap_or_default(),
            cols,
            self.rounded,
            options,
            resources,
        )?;
        let mut rows = Vec::new();
        let mut append = |text: &str, role: Role, divide: bool| -> Result<()> {
            let lines = wrap(text, cols - 2 * inset, options, resources)?;
            let divider = divide && self.dividers && !rows.is_empty();
            let added = resources.checked_grid_add(lines.len(), usize::from(divider))?;
            resources.grid_extent(cols, resources.checked_grid_add(rows.len() + 2, added)?)?;
            rows.try_reserve(added)
                .map_err(|_| AsciiError::allocation_failed("ascii_card"))?;
            if divider {
                rows.push(None);
            }
            rows.extend(lines.into_iter().map(|line| Some((line, role))));
            Ok(())
        };
        if let Some(header) = self.title.filter(|_| title.is_none()) {
            append(header, Role::Title, false)?;
        }
        if let Some(subtitle) = self.subtitle {
            append(subtitle, Role::MutedText, false)?;
        }
        for (index, text) in self.body.iter().enumerate() {
            append(text, Role::Text, index == 0)?;
        }
        if let Some(badge) = self.badge {
            append(badge, Role::StatusEmphasis, true)?;
        }
        resources.grid_extent(cols, rows.len() + 2)?;
        let corners = if self.rounded {
            glyphs.rounded
        } else {
            glyphs.sharp
        };
        Ok(CardLayout {
            cols,
            top,
            rows,
            glyphs,
            inset,
            corners,
        })
    }
}
impl CardLayout {
    pub fn height(&self) -> usize {
        self.rows.len() + 2
    }
    pub fn draw(
        &self,
        canvas: &mut Canvas,
        origin: CellPoint,
        resources: &ResourceContext,
    ) -> Result<()> {
        let right = resources.checked_grid_add(origin.x, self.cols - 1)?;
        let bottom = resources.checked_grid_add(origin.y, self.height() - 1)?;
        if !canvas.contains(right, bottom) {
            return Err(resources.grid_overflow());
        }
        resources.charge_layout_work_product(self.cols, self.height())?;
        let border = Role::NodeBorder;
        canvas.write_text_role(origin.x, origin.y, &self.top, border)?;
        for (index, row) in self.rows.iter().enumerate() {
            let at = origin.y + 1 + index;
            let (left_edge, right_edge) = if row.is_some() {
                (self.glyphs.vertical, self.glyphs.vertical)
            } else {
                (self.glyphs.tees[0], self.glyphs.tees[2])
            };
            canvas.try_set_role(origin.x, at, left_edge, border)?;
            canvas.try_set_role(right, at, right_edge, border)?;
            match row {
                Some((text, Role::Title)) => canvas.write_text_style(
                    origin.x + self.inset,
                    at,
                    text,
                    CanvasStyle::bold_title(),
                )?,
                Some((text, role)) => {
                    canvas.write_text_role(origin.x + self.inset, at, text, *role)?
                }
                None => {
                    for col in origin.x + 1..right {
                        canvas.try_set_role(col, at, self.glyphs.horizontal, border)?;
                    }
                }
            }
        }
        canvas.try_set_role(origin.x, bottom, self.corners[2], border)?;
        for col in origin.x + 1..right {
            canvas.try_set_role(col, bottom, self.glyphs.horizontal, border)?;
        }
        canvas.try_set_role(right, bottom, self.corners[3], border)
    }
}
