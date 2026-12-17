use crate::Result;
use crate::svg::pipeline::{SvgPostprocessContext, SvgPostprocessor};
#[cfg(feature = "svg-inline-contract")]
use merman_render_core::svg_validation::SvgIdRebase;
use std::borrow::Cow;

#[derive(Debug, Clone)]
pub(crate) struct RebaseSvgIdsPostprocessor(#[cfg(feature = "svg-inline-contract")] SvgIdRebase);

impl RebaseSvgIdsPostprocessor {
    pub(crate) fn new(prefix: impl Into<String>) -> Self {
        #[cfg(not(feature = "svg-inline-contract"))]
        let _ = prefix;
        Self(
            #[cfg(feature = "svg-inline-contract")]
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
        #[cfg(not(feature = "svg-inline-contract"))]
        {
            let _ = svg;
            Err(super::super::missing_parity(ctx.diagram_type()))
        }
        #[cfg(feature = "svg-inline-contract")]
        {
            self.0.apply(svg, ctx.execution().validation())
        }
    }
}

#[cfg(test)]
#[cfg(feature = "parity-svg")]
mod tests;
