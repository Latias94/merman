use crate::{
    AsciiError, AsciiRenderOptions, Result,
    primitives::{Glyphs, label},
    resource::{CheckedOutput, ResourceContext},
    safe_text::SafeTextLine,
};

pub struct ReadingDoc<'a> {
    options: &'a AsciiRenderOptions,
    resources: ResourceContext,
    output: CheckedOutput,
    max_width: usize,
    lines: usize,
}

pub struct ReadingSection<'doc, 'a> {
    doc: &'doc mut ReadingDoc<'a>,
}

impl<'a> ReadingDoc<'a> {
    pub fn new(
        options: &'a AsciiRenderOptions,
        max_width: usize,
        resources: &ResourceContext,
    ) -> Result<Self> {
        if max_width == 0 {
            return Err(AsciiError::InvalidOption {
                field: "max_width",
                message: "must be positive",
            });
        }
        resources.checkpoint()?;
        Ok(Self {
            options,
            resources: resources.scoped(),
            output: CheckedOutput::new(resources),
            max_width,
            lines: 0,
        })
    }
    pub fn line(&mut self, text: &str) -> Result<()> {
        self.indented(0, text)
    }
    pub fn title(&mut self, title: &str) -> Result<()> {
        self.line(title)
    }
    pub fn section(&mut self, heading: &str) -> Result<ReadingSection<'_, 'a>> {
        if self.lines > 0 {
            self.line("")?;
        }
        self.line(heading)?;
        Ok(ReadingSection { doc: self })
    }
    pub fn indented(&mut self, depth: usize, text: &str) -> Result<()> {
        self.resources.check_nesting_depth(depth)?;
        let indent = depth
            .saturating_mul(2)
            .min(self.max_width.saturating_sub(2));
        label::visit_lines(
            text,
            self.max_width - indent,
            self.options,
            &self.resources,
            |line| {
                let prefix = if line.is_empty() { 0 } else { indent };
                let cells = self
                    .resources
                    .checked_grid_add(prefix, label::width(line, self.options))?;
                let next = self.resources.checked_grid_add(self.lines, 1)?;
                self.resources.grid_extent(1, next)?;
                self.resources.charge_document_cells(cells)?;
                self.resources.charge_layout_work(prefix)?;
                if self.lines > 0 {
                    self.output.push_char('\n')?;
                }
                for _ in 0..prefix {
                    self.output.push_char(' ')?;
                }
                self.output.push_str(line)?;
                self.lines = next;
                Ok(())
            },
        )
    }
    pub fn property(&mut self, depth: usize, key: &str, value: &serde_json::Value) -> Result<()> {
        if let Some(text) = value.as_str() {
            return self.pair(depth, key, ": ", text);
        }
        let complexity = merman_model::resources::ModelComplexity::try_from_json_with_checkpoint(
            value,
            |progress| {
                self.resources.checkpoint()?;
                self.resources.check_nesting_depth(progress.nesting_depth)?;
                self.resources.check_usage(progress.items, 0)
            },
        )?;
        self.resources.charge_layout_work(complexity.items)?;
        let mut encoded = CheckedOutput::new(&self.resources);
        encoded.write_fmt(format_args!("{value}"))?;
        self.pair(depth, key, ": ", &encoded.finish())
    }

    pub(crate) fn pair(
        &mut self,
        depth: usize,
        left: &str,
        separator: &str,
        right: &str,
    ) -> Result<()> {
        let line = SafeTextLine::try_build(
            self.options.terminal_width_profile,
            &self.resources,
            |builder| {
                builder.push_normalized(left)?;
                builder.push_static(separator)?;
                builder.push_normalized(right)
            },
        )?;
        self.indented(depth, line.as_str())
    }
    pub fn finish(self) -> Result<String> {
        self.resources.checkpoint()?;
        Ok(self.output.finish())
    }
}
impl ReadingSection<'_, '_> {
    pub fn item(&mut self, text: &str) -> Result<()> {
        self.doc.indented(1, text)
    }
    pub fn detail(&mut self, label: &str, detail: &str) -> Result<()> {
        self.doc
            .pair(1, label, Glyphs::new(self.doc.options).separator, detail)
    }
    pub fn edge(&mut self, from: &str, to: &str) -> Result<()> {
        let arrow = Glyphs::new(self.doc.options).solid_arrow;
        self.doc.pair(1, from, &format!(" {arrow} "), to)
    }
}
