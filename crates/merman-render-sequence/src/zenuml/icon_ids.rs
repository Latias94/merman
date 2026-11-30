use std::{cell::OnceCell, sync::OnceLock};

use merman_render_core::{
    Error, Result,
    icon_registry::{IconDefsPlacement, IconIdScopePrefix, IconRegistryBuildError, ParsedIconBody},
    resources::OperationWorkMeter,
    svg_css::SvgId,
    svg_output::SvgOutput,
};

pub(super) type ParticipantIconIdPlan =
    OnceLock<std::result::Result<ParsedIconBody, IconRegistryBuildError>>;

pub(super) struct ParticipantIconIds<'a> {
    diagram_id: SvgId<'a>,
    work_meter: &'a OperationWorkMeter,
    prefix: OnceCell<IconIdScopePrefix>,
}

impl<'a> ParticipantIconIds<'a> {
    pub(super) fn new(diagram_id: SvgId<'a>, work_meter: &'a OperationWorkMeter) -> Self {
        Self {
            diagram_id,
            work_meter,
            prefix: OnceCell::new(),
        }
    }

    pub(super) fn write_scoped_body(
        &self,
        out: &mut impl SvgOutput,
        plan: &'static ParticipantIconIdPlan,
        body: &'static str,
        index: usize,
    ) -> Result<()> {
        out.checkpoint()?;
        let prefix = if let Some(prefix) = self.prefix.get() {
            *prefix
        } else {
            let prefix = IconIdScopePrefix::from_parts(
                &[self.diagram_id.semantic_str(), "-zenuml-participant-icon-"],
                self.work_meter,
            )?;
            let _ = self.prefix.set(prefix);
            prefix
        };
        let scope = prefix.scope_parts(&[&index.to_string()], self.work_meter)?;
        let parsed = plan
            .get_or_init(|| ParsedIconBody::parse_builtin_fragment(body))
            .as_ref()
            .map_err(|err| Error::icon_processing(err.to_string()))?;
        let placement = IconDefsPlacement::Inline;
        let bytes = parsed
            .rewritten_len(placement)
            .map_err(|err| Error::icon_processing(err.to_string()))?;
        self.work_meter.check_svg_append(out.len(), bytes)?;
        self.work_meter.charge_emit_work(bytes)?;
        let rewritten = parsed
            .rewrite_ids(scope, placement)
            .map_err(|err| Error::icon_processing(err.to_string()))?;
        out.push_str(rewritten.untrusted_xml_parts().1);
        out.checkpoint()
    }
}
