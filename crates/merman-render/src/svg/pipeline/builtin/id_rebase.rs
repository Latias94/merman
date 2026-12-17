use crate::Result;
use crate::svg::pipeline::{SvgPostprocessContext, SvgPostprocessor};
#[cfg(feature = "parity-svg")]
use merman_render_core::svg_validation::SvgIdRebase;
use std::borrow::Cow;

#[derive(Debug, Clone)]
pub(crate) struct RebaseSvgIdsPostprocessor(#[cfg(feature = "parity-svg")] SvgIdRebase);

impl RebaseSvgIdsPostprocessor {
    pub(crate) fn new(prefix: impl Into<String>) -> Self {
        #[cfg(not(feature = "parity-svg"))]
        let _ = prefix;
        Self(
            #[cfg(feature = "parity-svg")]
            SvgIdRebase::new(&prefix.into()),
        )
    }
}

impl SvgPostprocessor for RebaseSvgIdsPostprocessor {
    fn name(&self) -> &'static str {
        "rebase-svg-ids"
    }

    fn process<'a>(
        &self,
        svg: Cow<'a, str>,
        ctx: &SvgPostprocessContext<'_>,
    ) -> Result<Cow<'a, str>> {
        #[cfg(not(feature = "parity-svg"))]
        {
            let _ = svg;
            Err(super::super::missing_parity(ctx.diagram_type()))
        }
        #[cfg(feature = "parity-svg")]
        {
            self.0.apply(svg, ctx.execution().validation())
        }
    }
}

#[cfg(test)]
#[cfg(feature = "parity-svg")]
mod tests;
