use crate::{AsciiRenderOptions, Result, reading::ReadingDoc, resource::ResourceContext};

pub struct Legend<'a> {
    doc: ReadingDoc<'a>,
}
impl<'a> Legend<'a> {
    pub fn new(
        options: &'a AsciiRenderOptions,
        cols: usize,
        resources: &ResourceContext,
    ) -> Result<Self> {
        Ok(Self {
            doc: ReadingDoc::new(options, cols, resources)?,
        })
    }
    pub fn unresolved(&mut self, marker: &str, label: &str) -> Result<()> {
        if marker.is_empty() || label.is_empty() || marker == label {
            return Ok(());
        }
        self.doc.pair(0, marker, "  ", label)
    }
    pub fn finish(self) -> Result<String> {
        self.doc.finish()
    }
}
