use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub(crate) fn render_primary(
    model: &merman_model::families::zenuml::ZenumlDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    let diagram = merman_ascii_sequence::render_zenuml_overview(model, options, ctx.execution)?;
    if let Some(text) = diagram {
        return Ok(RenderedPrimary::diagrammatic(text));
    }
    let doc = reading(model, ctx, ctx.execution.max_width().unwrap_or(80))?;
    let mut primary = RenderedPrimary::reading(doc)?;
    if options.color_mode == crate::AsciiColorMode::Html {
        let resources = ctx
            .execution
            .new_resource_context(merman_model::OperationPhase::Emit);
        primary.text = crate::safe_text::encode_safe_html_document(&primary.text, &resources)?;
    }
    Ok(primary)
}

pub(crate) fn render_fallback(
    model: &merman_model::families::zenuml::ZenumlDiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    reading(model, ctx.family, ctx.max_width)?.finish()
}

fn reading<'a>(
    model: &merman_model::families::zenuml::ZenumlDiagramModel,
    ctx: FamilyContext<'a>,
    width: usize,
) -> crate::Result<merman_ascii_core::reading::ReadingDoc<'a>> {
    let mut doc = ctx.reading(width)?;
    if let Some(title) = ctx.source.title.or(model.title.as_deref()) {
        doc.title(title)?;
    }
    let arrow = merman_ascii_core::primitives::Glyphs::new(&ctx.policies.options).solid_arrow;
    let resources = ctx
        .execution
        .new_resource_context(merman_model::OperationPhase::Semantic);
    for participant in &model.participants {
        doc.line(participant.display_name())?;
    }
    let mut traversal = Traversal::new(&model.statements, &resources)?;
    while let Some(statement) =
        traversal.next_with_section(|depth, index, alternative, section| {
            let label = section.label.as_deref().unwrap_or_default();
            let header = if alternative {
                if label == "else" {
                    "else".to_owned()
                } else {
                    let keyword = if index == 0 { "if" } else { "else if" };
                    if label.starts_with('(') {
                        format!("{keyword} {label}")
                    } else {
                        format!("{keyword} ({label})")
                    }
                }
            } else if label.is_empty() {
                format!("Branch {}", index + 1)
            } else {
                label.to_owned()
            };
            doc.indented(depth.saturating_sub(1), &header)
        })?
    {
        let line = match &statement.model.kind {
            ZenumlStatementKind::Message {
                resolved_from,
                resolved_to,
                label,
                style,
                assignment,
                ..
            } => {
                let kind = if *style == ZenumlMessageStyle::Asynchronous {
                    "async"
                } else {
                    "call"
                };
                let assignment = assignment
                    .as_deref()
                    .map(|name| format!("{name} = "))
                    .unwrap_or_default();
                format!(
                    "{} {arrow} {} {kind}: {assignment}{label}",
                    resolved_from.as_deref().unwrap_or_default(),
                    resolved_to.as_deref().unwrap_or_default()
                )
            }
            ZenumlStatementKind::Return {
                resolved_from,
                resolved_to,
                label,
                ..
            } => format!(
                "{} {arrow} {} return: {label}",
                resolved_from.as_deref().unwrap_or_default(),
                resolved_to.as_deref().unwrap_or_default()
            ),
            ZenumlStatementKind::Creation {
                resolved_from,
                resolved_to,
                label,
                ..
            } => format!(
                "{} {arrow} new {resolved_to}: {label}",
                resolved_from.as_deref().unwrap_or_default()
            ),
            ZenumlStatementKind::Fragment {
                fragment_kind: merman_model::families::zenuml::ZenumlFragmentKind::Alternative,
                sections,
                ..
            } if !sections.is_empty() => continue,
            ZenumlStatementKind::Fragment {
                fragment_kind,
                label,
                ..
            } => format!(
                "{} {}",
                fragment_kind.as_str(),
                label.as_deref().unwrap_or_default()
            ),
            ZenumlStatementKind::Reference { label, .. }
            | ZenumlStatementKind::Divider { label } => label.clone(),
        };
        doc.indented(statement.nesting, &line)?;
    }
    Ok(doc)
}

#[cfg(test)]
use super::AsciiDiagram;
#[cfg(test)]
use super::record::{RecordWriter, SemanticRecordWriter, write_plain_record};
use super::{AsciiError, Result};
#[cfg(test)]
use crate::AsciiSourceContext;
#[cfg(test)]
use crate::resource::AsciiResourceLimitId;
use crate::resource::ResourceContext;
use merman_model::families::zenuml::{
    ZenumlDiagramModel, ZenumlFragmentSection, ZenumlMessageStyle, ZenumlStatement,
    ZenumlStatementKind,
};
use merman_model::resources::ModelComplexity;
#[cfg(test)]
use std::collections::HashMap;
use std::slice;

struct Statement<'a> {
    nesting: usize,
    #[cfg(test)]
    ordinal: usize,
    #[cfg(test)]
    parent: Option<usize>,
    #[cfg(test)]
    section: Option<usize>,
    model: &'a ZenumlStatement,
}

enum Frame<'a> {
    Statements {
        remaining: slice::Iter<'a, ZenumlStatement>,
        parent: Option<usize>,
        section: Option<usize>,
        nesting: usize,
    },
    Sections {
        alternative: bool,
        remaining: std::iter::Enumerate<slice::Iter<'a, ZenumlFragmentSection>>,
        parent: usize,
        nesting: usize,
    },
}

struct Traversal<'a, 'resources> {
    frames: Vec<Frame<'a>>,
    ordinal: usize,
    max_nesting: usize,
    resources: &'resources ResourceContext,
}

impl<'a, 'resources> Traversal<'a, 'resources> {
    fn new(
        statements: &'a [ZenumlStatement],
        resources: &'resources ResourceContext,
    ) -> Result<Self> {
        let mut traversal = Self {
            frames: Vec::new(),
            ordinal: 0,
            max_nesting: 0,
            resources,
        };
        if !statements.is_empty() {
            traversal.push(Frame::Statements {
                remaining: statements.iter(),
                parent: None,
                section: None,
                nesting: 0,
            })?;
        }
        Ok(traversal)
    }

    fn record_nesting(&mut self, depth: usize) -> Result<()> {
        self.resources.check_nesting_depth(depth)?;
        self.max_nesting = self.max_nesting.max(depth);
        Ok(())
    }

    fn child_depth(&self, depth: usize) -> Result<usize> {
        depth
            .checked_add(1)
            .ok_or_else(|| self.resources.nesting_overflow())
    }

    fn push(&mut self, frame: Frame<'a>) -> Result<()> {
        self.resources.charge_layout_work(1)?;
        let nesting = match &frame {
            Frame::Statements { nesting, .. } | Frame::Sections { nesting, .. } => *nesting,
        };
        self.record_nesting(nesting)?;
        self.frames
            .try_reserve(1)
            .map_err(|_| allocation_failed())?;
        self.frames.push(frame);
        Ok(())
    }

    fn next(&mut self) -> Result<Option<Statement<'a>>> {
        self.next_with_section(|_, _, _, _| Ok(()))
    }
    fn next_with_section(
        &mut self,
        mut header: impl FnMut(usize, usize, bool, &ZenumlFragmentSection) -> Result<()>,
    ) -> Result<Option<Statement<'a>>> {
        loop {
            self.resources.charge_layout_work(1)?;
            let Some(frame) = self.frames.last_mut() else {
                return Ok(None);
            };
            let (model, _parent, _section, nesting) = match frame {
                Frame::Statements {
                    remaining,
                    parent,
                    section,
                    nesting,
                } => {
                    let Some(model) = remaining.next() else {
                        self.frames.pop();
                        continue;
                    };
                    (model, *parent, *section, *nesting)
                }
                Frame::Sections {
                    alternative,
                    remaining,
                    parent,
                    nesting,
                } => {
                    let Some((index, section)) = remaining.next() else {
                        self.frames.pop();
                        continue;
                    };
                    header(*nesting, index, *alternative, section)?;
                    let parent = *parent;
                    let nesting = *nesting;
                    if !section.statements.is_empty() {
                        self.push(Frame::Statements {
                            remaining: section.statements.iter(),
                            parent: Some(parent),
                            section: Some(self.resources.checked_work_add(index, 1)?),
                            nesting,
                        })?;
                    }
                    continue;
                }
            };
            self.ordinal = self.resources.checked_work_add(self.ordinal, 1)?;
            let statement = Statement {
                nesting,
                #[cfg(test)]
                ordinal: self.ordinal,
                #[cfg(test)]
                parent: _parent,
                #[cfg(test)]
                section: _section,
                model,
            };
            match &model.kind {
                ZenumlStatementKind::Message { body, .. }
                | ZenumlStatementKind::Creation { body, .. } => {
                    let nesting = self.child_depth(nesting)?;
                    self.record_nesting(nesting)?;
                    if !body.is_empty() {
                        self.push(Frame::Statements {
                            remaining: body.iter(),
                            parent: Some(self.ordinal),
                            section: None,
                            nesting,
                        })?;
                    }
                }
                ZenumlStatementKind::Fragment {
                    fragment_kind,
                    sections,
                    ..
                } if !sections.is_empty() => {
                    let nesting = self.child_depth(nesting)?;
                    self.push(Frame::Sections {
                        alternative: matches!(
                            fragment_kind,
                            merman_model::families::zenuml::ZenumlFragmentKind::Alternative
                        ),
                        remaining: sections.iter().enumerate(),
                        parent: self.ordinal,
                        nesting,
                    })?;
                }
                _ => {}
            }
            return Ok(Some(statement));
        }
    }
}

/// Computes bounded structural complexity iteratively without recursive serde serialization.
pub(crate) fn complexity(
    model: &ZenumlDiagramModel,
    resources: &ResourceContext,
) -> Result<ModelComplexity> {
    resources.charge_layout_work(1)?;
    resources.check_nesting_depth(0)?;
    let mut items = 1usize;
    let mut text_bytes = 0usize;
    let mut nesting_depth = 1usize;

    let charge_text = |text: &str, items: &mut usize, text_bytes: &mut usize| -> Result<()> {
        resources.charge_layout_work(text.len().max(1))?;
        *items = items.saturating_add(1);
        *text_bytes = text_bytes.saturating_add(text.len());
        Ok(())
    };

    if let Some(title) = &model.title {
        charge_text(title, &mut items, &mut text_bytes)?;
    }
    if let Some(starter) = &model.starter {
        charge_text(starter, &mut items, &mut text_bytes)?;
    }
    for participant in &model.participants {
        resources.charge_layout_work(1)?;
        nesting_depth = nesting_depth.max(3);
        resources.check_nesting_depth(2)?;
        charge_text(&participant.name, &mut items, &mut text_bytes)?;
        for opt in [
            participant.label.as_deref(),
            participant.participant_type.as_deref(),
            participant.stereotype.as_deref(),
            participant.emoji.as_deref(),
            participant.width_source.as_deref(),
            participant.color.as_deref(),
            participant.comment.as_deref(),
            participant.group_id.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            charge_text(opt, &mut items, &mut text_bytes)?;
        }
        items = items.saturating_add(participant.occurrences.len().saturating_mul(2).max(1));
        resources.charge_layout_work(participant.occurrences.len())?;
    }
    for group in &model.groups {
        resources.charge_layout_work(1)?;
        nesting_depth = nesting_depth.max(3);
        resources.check_nesting_depth(2)?;
        if let Some(id) = &group.id {
            charge_text(id, &mut items, &mut text_bytes)?;
        }
        for name in &group.participant_names {
            charge_text(name, &mut items, &mut text_bytes)?;
        }
    }

    let mut traversal = Traversal::new(&model.statements, resources)?;
    while let Some(statement) = traversal.next()? {
        nesting_depth = nesting_depth.max(3);
        resources.check_nesting_depth(2)?;
        charge_text(&statement.model.id, &mut items, &mut text_bytes)?;
        if let Some(comment) = &statement.model.comment {
            charge_text(comment, &mut items, &mut text_bytes)?;
        }
        match &statement.model.kind {
            ZenumlStatementKind::Message {
                explicit_from,
                resolved_from,
                resolved_to,
                label,
                assignment,
                body_comment,
                ..
            } => {
                charge_text(label, &mut items, &mut text_bytes)?;
                for opt in [
                    explicit_from.as_deref(),
                    resolved_from.as_deref(),
                    resolved_to.as_deref(),
                    assignment.as_deref(),
                    body_comment.as_deref(),
                ]
                .into_iter()
                .flatten()
                {
                    charge_text(opt, &mut items, &mut text_bytes)?;
                }
            }
            ZenumlStatementKind::Creation {
                resolved_from,
                resolved_to,
                constructor,
                parameters,
                assignment,
                label,
                body_comment,
                ..
            } => {
                for text in [resolved_to, constructor, parameters, label] {
                    charge_text(text, &mut items, &mut text_bytes)?;
                }
                for opt in [
                    resolved_from.as_deref(),
                    assignment.as_deref(),
                    body_comment.as_deref(),
                ]
                .into_iter()
                .flatten()
                {
                    charge_text(opt, &mut items, &mut text_bytes)?;
                }
            }
            ZenumlStatementKind::Return {
                explicit_from,
                resolved_from,
                explicit_to,
                resolved_to,
                label,
            } => {
                charge_text(label, &mut items, &mut text_bytes)?;
                for opt in [
                    explicit_from.as_deref(),
                    resolved_from.as_deref(),
                    explicit_to.as_deref(),
                    resolved_to.as_deref(),
                ]
                .into_iter()
                .flatten()
                {
                    charge_text(opt, &mut items, &mut text_bytes)?;
                }
            }
            ZenumlStatementKind::Fragment {
                label, sections, ..
            } => {
                if let Some(label) = label {
                    charge_text(label, &mut items, &mut text_bytes)?;
                }
                for section in sections {
                    resources.charge_layout_work(1)?;
                    items = items.saturating_add(1);
                    nesting_depth = nesting_depth.max(4);
                    resources.check_nesting_depth(3)?;
                    if let Some(label) = &section.label {
                        charge_text(label, &mut items, &mut text_bytes)?;
                    }
                    if let Some(comment) = &section.body_comment {
                        charge_text(comment, &mut items, &mut text_bytes)?;
                    }
                }
            }
            ZenumlStatementKind::Reference {
                participants,
                label,
            } => {
                charge_text(label, &mut items, &mut text_bytes)?;
                for participant in participants {
                    charge_text(participant, &mut items, &mut text_bytes)?;
                }
            }
            ZenumlStatementKind::Divider { label } => {
                charge_text(label, &mut items, &mut text_bytes)?;
            }
        }
    }
    nesting_depth = nesting_depth.max(traversal.max_nesting);
    Ok(ModelComplexity::new(items, text_bytes, nesting_depth))
}

#[cfg(test)]
pub(super) fn write_if_zenuml(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<bool> {
    let AsciiDiagram::Zenuml(model) = model else {
        return Ok(false);
    };
    lines.admit_node(0)?;
    let identities = Identities::new(model, lines)?;

    let statement_count = {
        let resources = lines.semantic_resources.clone();
        let mut counter = Traversal::new(&model.statements, &resources)?;
        let mut count = 0usize;
        while counter.next()?.is_some() {
            count = resources.checked_work_add(count, 1)?;
        }
        count
    };

    let mut record = RecordWriter::new(lines)?;
    record.plain("ZenUML title=")?;
    record.opt_quoted(model.title.as_deref())?;
    record.finish()?;
    let mut record = RecordWriter::new(lines)?;
    record.plain("ZenUML starter=")?;
    identities.optional_reference(
        model.starter.as_deref(),
        IdentityKind::Participant,
        &mut record,
    )?;
    record.finish()?;
    write_plain_record(
        &format!(
            "ZenUML participants={} groups={} rootStatements={} statements={}",
            model.participants.len(),
            model.groups.len(),
            model.statements.len(),
            statement_count,
        ),
        lines,
    )?;
    write_plain_record(
        "Keys: P participants; G groups; S statements. P/G keep model order. S uses depth-first preorder, visiting fragment sections in order. parent=null is a root; section=null is a message/creation body or a root; numbered sections are one-based. References retain authored names/IDs and every matching key.",
        lines,
    )?;

    for (index, participant) in model.participants.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("P{}", index + 1);
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} [participant] name="))?;
        record.quoted(&participant.name)?;
        record.plain(" label=")?;
        record.opt_quoted(participant.label.as_deref())?;
        record.plain(" participantType=")?;
        record.opt_quoted(participant.participant_type.as_deref())?;
        record.plain(&format!(
            " explicit={} isStarter={} group=",
            participant.explicit, participant.is_starter,
        ))?;
        identities.optional_reference(
            participant.group_id.as_deref(),
            IdentityKind::Group,
            &mut record,
        )?;
        record.finish()?;
        lines.details(&key, |details| {
            details.field_opt_str("color", participant.color.as_deref())?;
            details.field_opt_str_some("comment", participant.comment.as_deref())?;
            details.field_json("declarationSpan", &participant.declaration_span)?;
            details.field_opt_str("emoji", participant.emoji.as_deref())?;
            details.field_opt_str("groupId", participant.group_id.as_deref())?;
            details.field_json("occurrences", &participant.occurrences)?;
            details.field_opt_str("stereotype", participant.stereotype.as_deref())?;
            details.field_opt_str_some("widthSource", participant.width_source.as_deref())
        })?;
        identities.disclose_duplicate(
            &participant.name,
            IdentityKind::Participant,
            index,
            lines,
        )?;
    }

    for (index, group) in model.groups.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("G{}", index + 1);
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("{key} [group] id="))?;
        record.opt_quoted(group.id.as_deref())?;
        record.plain(" participants=")?;
        identities.references(&group.participant_names, &mut record)?;
        record.finish()?;
        lines.details(&key, |details| {
            details.field_str_slice("participantNames", &group.participant_names)?;
            details.field_json("span", &group.span)
        })?;
        if let Some(id) = &group.id {
            identities.disclose_duplicate(id, IdentityKind::Group, index, lines)?;
        }
    }

    let traversal_resources = lines.semantic_resources.clone();
    let mut traversal = Traversal::new(&model.statements, &traversal_resources)?;
    while let Some(statement) = traversal.next()? {
        write_statement(&statement, &identities, lines)?;
    }

    lines.details("zenuml", |details| {
        details.field_source_config(source, false)?;
        details.field_source_title(source, false)?;
        details.field_str("type", source.diagram_type)
    })?;
    Ok(true)
}

#[cfg(test)]
fn write_statement(
    statement: &Statement<'_>,
    identities: &Identities<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<()> {
    let key = format!("S{}", statement.ordinal);
    let mut record = RecordWriter::new(lines)?;
    record.plain(&format!("{key} [{}] id=", kind_name(&statement.model.kind)))?;
    record.quoted(&statement.model.id)?;
    record.plain(" parent=")?;
    match statement.parent {
        Some(parent) => record.plain(&format!("S{parent}"))?,
        None => record.plain("null")?,
    }
    record.plain(" section=")?;
    match statement.section {
        Some(section) => record.plain(&section.to_string())?,
        None => record.plain("null")?,
    }
    match &statement.model.kind {
        ZenumlStatementKind::Message {
            resolved_from,
            resolved_to,
            label,
            assignment,
            style,
            body,
            ..
        } => {
            write_endpoints(
                resolved_from.as_deref(),
                resolved_to.as_deref(),
                identities,
                &mut record,
            )?;
            record.plain(" style=")?;
            record.plain(match style {
                ZenumlMessageStyle::Synchronous => "synchronous",
                ZenumlMessageStyle::Asynchronous => "asynchronous",
            })?;
            record.plain(" assignment=")?;
            record.opt_quoted(assignment.as_deref())?;
            record.plain(" label=")?;
            record.quoted(label)?;
            record.plain(&format!(" bodyCount={}", body.len()))?;
        }
        ZenumlStatementKind::Creation {
            resolved_from,
            resolved_to,
            assignment,
            label,
            body,
            ..
        } => {
            write_endpoints(
                resolved_from.as_deref(),
                Some(resolved_to),
                identities,
                &mut record,
            )?;
            record.plain(" assignment=")?;
            record.opt_quoted(assignment.as_deref())?;
            record.plain(" label=")?;
            record.quoted(label)?;
            record.plain(&format!(" bodyCount={}", body.len()))?;
        }
        ZenumlStatementKind::Return {
            resolved_from,
            resolved_to,
            label,
            ..
        } => {
            write_endpoints(
                resolved_from.as_deref(),
                resolved_to.as_deref(),
                identities,
                &mut record,
            )?;
            record.plain(" label=")?;
            record.quoted(label)?;
        }
        ZenumlStatementKind::Fragment {
            fragment_kind,
            label,
            sections,
        } => {
            record.plain(" fragment=")?;
            record.plain(fragment_kind.as_str())?;
            record.plain(" label=")?;
            record.opt_quoted(label.as_deref())?;
            record.plain(&format!(" sections={}", sections.len()))?;
        }
        ZenumlStatementKind::Reference {
            participants,
            label,
        } => {
            record.plain(" label=")?;
            record.quoted(label)?;
            record.plain(" participants=")?;
            identities.references(participants, &mut record)?;
        }
        ZenumlStatementKind::Divider { label } => {
            record.plain(" label=")?;
            record.quoted(label)?;
        }
    }
    record.finish()?;

    if let ZenumlStatementKind::Fragment { sections, .. } = &statement.model.kind {
        for (index, section) in sections.iter().enumerate() {
            let scope = format!("{key} section {}", index + 1);
            let mut record = RecordWriter::new(lines)?;
            record.plain(&format!("{scope} [fragment section] label="))?;
            record.opt_quoted(section.label.as_deref())?;
            record.plain(&format!(" statementCount={}", section.statements.len()))?;
            record.finish()?;
            lines.details(&scope, |details| {
                details.field_opt_str_some("bodyComment", section.body_comment.as_deref())?;
                details.field_json("span", &section.span)
            })?;
        }
    }

    lines.details(&key, |details| match &statement.model.kind {
        ZenumlStatementKind::Message {
            explicit_from,
            body_comment,
            ..
        } => {
            details.field_opt_str_some("body_comment", body_comment.as_deref())?;
            details.field_opt_str("comment", statement.model.comment.as_deref())?;
            details.field_opt_str("explicit_from", explicit_from.as_deref())?;
            details.field_json("span", &statement.model.span)
        }
        ZenumlStatementKind::Creation {
            constructor,
            parameters,
            body_comment,
            ..
        } => {
            details.field_opt_str_some("body_comment", body_comment.as_deref())?;
            details.field_opt_str("comment", statement.model.comment.as_deref())?;
            details.field_str("constructor", constructor)?;
            details.field_str("parameters", parameters)?;
            details.field_json("span", &statement.model.span)
        }
        ZenumlStatementKind::Return {
            explicit_from,
            explicit_to,
            ..
        } => {
            details.field_opt_str("comment", statement.model.comment.as_deref())?;
            details.field_opt_str("explicit_from", explicit_from.as_deref())?;
            details.field_opt_str("explicit_to", explicit_to.as_deref())?;
            details.field_json("span", &statement.model.span)
        }
        ZenumlStatementKind::Fragment { fragment_kind, .. } => {
            details.field_opt_str("comment", statement.model.comment.as_deref())?;
            details.field_json("fragment_kind", fragment_kind)?;
            details.field_json("span", &statement.model.span)
        }
        ZenumlStatementKind::Reference { participants, .. } => {
            details.field_opt_str("comment", statement.model.comment.as_deref())?;
            details.field_str_slice("participants", participants)?;
            details.field_json("span", &statement.model.span)
        }
        ZenumlStatementKind::Divider { .. } => {
            details.field_opt_str("comment", statement.model.comment.as_deref())?;
            details.field_json("span", &statement.model.span)
        }
    })
}

#[cfg(test)]
fn kind_name(kind: &ZenumlStatementKind) -> &'static str {
    match kind {
        ZenumlStatementKind::Message { .. } => "message",
        ZenumlStatementKind::Creation { .. } => "creation",
        ZenumlStatementKind::Return { .. } => "return",
        ZenumlStatementKind::Fragment { .. } => "fragment",
        ZenumlStatementKind::Reference { .. } => "reference",
        ZenumlStatementKind::Divider { .. } => "divider",
    }
}

#[cfg(test)]
fn write_endpoints(
    from: Option<&str>,
    to: Option<&str>,
    identities: &Identities<'_>,
    record: &mut RecordWriter<'_, '_>,
) -> Result<()> {
    record.plain(" from=")?;
    identities.optional_reference(from, IdentityKind::Participant, record)?;
    record.plain(" to=")?;
    identities.optional_reference(to, IdentityKind::Participant, record)
}

#[derive(Clone, Copy)]
#[cfg(test)]
enum IdentityKind {
    Participant,
    Group,
}

#[cfg(test)]
impl IdentityKind {
    fn prefix(self) -> char {
        match self {
            Self::Participant => 'P',
            Self::Group => 'G',
        }
    }

    fn field(self) -> &'static str {
        match self {
            Self::Participant => "name",
            Self::Group => "id",
        }
    }
}

#[cfg(test)]
struct Identities<'a> {
    participants: HashMap<&'a str, Vec<usize>>,
    groups: HashMap<&'a str, Vec<usize>>,
    resources: ResourceContext,
}

#[cfg(test)]
impl<'a> Identities<'a> {
    fn new(model: &'a ZenumlDiagramModel, lines: &SemanticRecordWriter<'_>) -> Result<Self> {
        let resources = lines.semantic_resources.clone();
        let count = resources.checked_work_add(model.participants.len(), model.groups.len())?;
        resources.charge_layout_work(count)?;
        resources.check(AsciiResourceLimitId::MaxDocumentCells, count)?;
        resources.check(AsciiResourceLimitId::MaxOutputBytes, count)?;
        let mut identities = Self {
            participants: HashMap::new(),
            groups: HashMap::new(),
            resources,
        };
        for (map, declarations) in [
            (&mut identities.participants, model.participants.len()),
            (&mut identities.groups, model.groups.len()),
        ] {
            map.try_reserve(declarations)
                .map_err(|_| allocation_failed())?;
        }
        for (index, participant) in model.participants.iter().enumerate() {
            identities
                .resources
                .charge_layout_work(participant.name.len().max(1))?;
            let keys = identities
                .participants
                .entry(&participant.name)
                .or_default();
            keys.try_reserve(1).map_err(|_| allocation_failed())?;
            keys.push(index + 1);
        }
        for (index, group) in model.groups.iter().enumerate() {
            if let Some(id) = &group.id {
                identities.resources.charge_layout_work(id.len().max(1))?;
                let keys = identities.groups.entry(id).or_default();
                keys.try_reserve(1).map_err(|_| allocation_failed())?;
                keys.push(index + 1);
            }
        }
        Ok(identities)
    }

    fn keys(&self, name: &str, kind: IdentityKind) -> Result<&[usize]> {
        self.resources.charge_layout_work(name.len().max(1))?;
        let map = match kind {
            IdentityKind::Participant => &self.participants,
            IdentityKind::Group => &self.groups,
        };
        Ok(map.get(name).map_or(&[], Vec::as_slice))
    }

    fn write_keys(
        &self,
        keys: &[usize],
        kind: IdentityKind,
        record: &mut RecordWriter<'_, '_>,
    ) -> Result<()> {
        self.resources.charge_layout_work(keys.len())?;
        record.plain("[")?;
        for (index, key) in keys.iter().enumerate() {
            if index > 0 {
                record.plain(",")?;
            }
            record.plain(&format!("{}{key}", kind.prefix()))?;
        }
        record.plain("]")
    }

    fn optional_reference(
        &self,
        name: Option<&str>,
        kind: IdentityKind,
        record: &mut RecordWriter<'_, '_>,
    ) -> Result<()> {
        let Some(name) = name else {
            return record.plain("null");
        };
        let keys = self.keys(name, kind)?;
        self.write_keys(keys, kind, record)?;
        match keys {
            [] => record.plain(" (unresolved)")?,
            [_] => {}
            _ => record.plain(" (ambiguous)")?,
        }
        record.plain(&format!(" {}=", kind.field()))?;
        record.quoted(name)
    }

    fn references(&self, names: &[String], record: &mut RecordWriter<'_, '_>) -> Result<()> {
        record.plain("[")?;
        for (index, name) in names.iter().enumerate() {
            if index > 0 {
                record.plain("; ")?;
            }
            self.optional_reference(Some(name), IdentityKind::Participant, record)?;
        }
        record.plain("]")
    }

    fn disclose_duplicate(
        &self,
        name: &str,
        kind: IdentityKind,
        index: usize,
        lines: &mut SemanticRecordWriter<'_>,
    ) -> Result<()> {
        let keys = self.keys(name, kind)?;
        if keys.len() < 2 || keys.first() != Some(&(index + 1)) {
            return Ok(());
        }
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!(
            "{}{} identity diagnostic: duplicate {} ",
            kind.prefix(),
            index + 1,
            kind.field(),
        ))?;
        self.write_keys(keys, kind, &mut record)?;
        record.plain(" (ambiguous) ")?;
        record.plain(kind.field())?;
        record.plain("=")?;
        record.quoted(name)?;
        record.finish()
    }
}

fn allocation_failed() -> AsciiError {
    AsciiError::allocation_failed("ascii_semantic_fallback")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::AsciiExecution;
    use crate::{AsciiResourcePolicy, TerminalWidthProfile};
    use merman_model::families::zenuml::ZenumlFragmentKind;
    use merman_model::{MermaidConfig, OperationControl, OperationPhase, SourceSpan};

    const MODEL: &[u8] = br##"{
        "title":"  Zen \"title\"\n  ","starter":"A",
        "participants":[
            {"name":"A","label":"  Actor \"A\"\n  ","participantType":"actor",
             "stereotype":"controller","emoji":"\ud83d\ude80","widthSource":"00120.50",
             "color":"#123456","comment":"  actor comment\n  ","groupId":"dup",
             "explicit":true,"isStarter":true,"declarationSpan":{"start":7,"end":19},
             "occurrences":[{"start":7,"end":19},{"start":7,"end":19}]},
            {"name":"A","label":null,"participantType":null,"stereotype":null,
             "emoji":null,"color":null,"groupId":null,"explicit":false,"isStarter":false,
             "declarationSpan":null,"occurrences":[]},
            {"name":"B","label":"","participantType":"boundary","stereotype":"",
             "emoji":"","widthSource":"","color":"","comment":"","groupId":"absent-group",
             "explicit":true,"isStarter":false,"declarationSpan":{"start":20,"end":21},
             "occurrences":[{"start":24,"end":25}]}
        ],
        "groups":[
            {"id":"dup","participantNames":["A","B","absent","A"],"span":{"start":0,"end":26}},
            {"id":"dup","participantNames":[],"span":{"start":27,"end":28}},
            {"id":null,"participantNames":[],"span":{"start":29,"end":30}}
        ],
        "statements":[
            {"id":"repeated-id","comment":"  call comment\n  ","span":{"start":31,"end":160},
             "kind":"message","explicit_from":"authored-sender","resolved_from":"A",
             "resolved_to":"B","label":"  call(\"x\")\nnext\t\u001b  ","assignment":"",
             "style":"asynchronous","body_comment":"  closing call\n  ","body":[
                {"id":"fragment","comment":null,"span":{"start":40,"end":150},
                 "kind":"fragment","fragment_kind":"alternative","label":null,"sections":[
                    {"label":"","statements":[],"bodyComment":"empty section",
                     "span":{"start":42,"end":43}},
                    {"label":"ok","span":{"start":44,"end":130},"statements":[
                        {"id":"create","comment":"creation comment","span":{"start":50,"end":120},
                         "kind":"creation","resolved_from":"B","resolved_to":"missing",
                         "constructor":"Widget","parameters":"(a, \"b\")","assignment":"instance",
                         "label":"new Widget","body":[
                            {"id":"empty-call","comment":"","span":{"start":60,"end":62},
                             "kind":"message","explicit_from":null,"resolved_from":null,
                             "resolved_to":null,"label":"","assignment":null,
                             "style":"synchronous","body":[],"body_comment":""}
                         ]}
                    ]},
                    {"label":"else","bodyComment":"","span":{"start":131,"end":149},
                     "statements":[
                        {"id":"return","comment":null,"span":{"start":135,"end":148},
                         "kind":"return","explicit_from":"authored-return","resolved_from":null,
                         "explicit_to":"authored-caller","resolved_to":"A","label":" result "}
                    ]}
                 ]}
             ]},
            {"id":"repeated-id","comment":"reference comment","span":{"start":161,"end":170},
             "kind":"reference","participants":["A","missing","A"],"label":"  Ref \"name\"  "},
            {"id":"divider","comment":null,"span":{"start":171,"end":180},
             "kind":"divider","label":"  Phase\nnext  "},
            {"id":"empty-creation","comment":null,"span":{"start":181,"end":190},
             "kind":"creation","resolved_from":null,"resolved_to":"B","constructor":"B",
             "parameters":"","assignment":null,"label":"new B","body":[],
             "body_comment":"closing empty creation"},
            {"id":"empty-fragment","comment":null,"span":{"start":191,"end":199},
             "kind":"fragment","fragment_kind":"optional","label":"","sections":[]}
        ]
    }"##;

    fn model() -> ZenumlDiagramModel {
        serde_json::from_slice(MODEL).unwrap()
    }

    fn render(
        model: &ZenumlDiagramModel,
        config: &MermaidConfig,
        title: Option<&str>,
        policy: &AsciiResourcePolicy,
        width: usize,
    ) -> Result<String> {
        let source = AsciiSourceContext {
            diagram_type: "zenuml",
            config,
            semantic_config: config,
            title,
        };
        let execution = AsciiExecution::for_test(policy);
        let mut lines = SemanticRecordWriter::new(execution, width, TerminalWidthProfile::Unicode);
        assert!(write_if_zenuml(
            &AsciiDiagram::Zenuml(model),
            source,
            &mut lines,
        )?);
        Ok(lines.finish().into_text())
    }

    fn empty_sections_model(count: usize) -> ZenumlDiagramModel {
        ZenumlDiagramModel {
            title: None,
            starter: None,
            participants: Vec::new(),
            groups: Vec::new(),
            statements: vec![ZenumlStatement {
                id: String::new(),
                comment: None,
                span: SourceSpan::new(0, 0),
                kind: ZenumlStatementKind::Fragment {
                    fragment_kind: ZenumlFragmentKind::Alternative,
                    label: None,
                    sections: vec![
                        ZenumlFragmentSection {
                            label: None,
                            statements: Vec::new(),
                            body_comment: None,
                            span: SourceSpan::new(0, 0),
                        };
                        count
                    ],
                },
            }],
        }
    }

    #[test]
    fn one_work_unit_rejects_wide_participantless_models_before_scanning() {
        let mut siblings = empty_sections_model(0);
        siblings.statements = vec![siblings.statements[0].clone(); 16_384];
        for model in [siblings, empty_sections_model(16_384)] {
            let policy = AsciiResourcePolicy::unbounded()
                .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, 1)
                .unwrap();
            let resources = ResourceContext::new(policy);
            assert!(matches!(
                complexity(&model, &resources),
                Err(AsciiError::ResourceLimitExceeded(details))
                    if details.limit == AsciiResourceLimitId::MaxLayoutWorkUnits
                        && details.actual == 2
            ));
            assert_eq!(resources.layout_work_used(), 1);
        }
    }

    #[test]
    fn deep_nesting_is_checked_iteratively_without_stack_overflow() {
        let mut statement = ZenumlStatement {
            id: "leaf".into(),
            comment: None,
            span: SourceSpan::new(0, 0),
            kind: ZenumlStatementKind::Divider {
                label: "leaf".into(),
            },
        };
        for depth in 0..300 {
            statement = ZenumlStatement {
                id: format!("m{depth}"),
                comment: None,
                span: SourceSpan::new(0, 0),
                kind: ZenumlStatementKind::Message {
                    explicit_from: None,
                    resolved_from: None,
                    resolved_to: None,
                    label: "call".into(),
                    assignment: None,
                    style: ZenumlMessageStyle::Synchronous,
                    body: vec![statement],
                    body_comment: None,
                },
            };
        }
        let deep = ZenumlDiagramModel {
            title: None,
            starter: None,
            participants: Vec::new(),
            groups: Vec::new(),
            statements: vec![statement],
        };
        let policy = AsciiResourcePolicy::unbounded()
            .with_limit(AsciiResourceLimitId::MaxNestingDepth, 256)
            .unwrap();
        let resources = ResourceContext::new(policy);
        assert!(matches!(
            complexity(&deep, &resources),
            Err(AsciiError::ResourceLimitExceeded(details))
                if details.limit == AsciiResourceLimitId::MaxNestingDepth
        ));
    }

    #[test]
    fn complete_zenuml_records_preserve_order_sections_and_diagnostics() {
        let model = model();
        let config = MermaidConfig::from_value(serde_json::json!({
            "zenuml": {"theme": "dark", "empty": [], "flags": [true, false, null]}
        }));
        let output = render(
            &model,
            &config,
            Some("  Source \"title\"\n  "),
            &AsciiResourcePolicy::unbounded(),
            usize::MAX,
        )
        .unwrap();
        for expected in [
            r#"ZenUML title="  Zen \"title\"\n  ""#,
            r#"ZenUML starter=[P1,P2] (ambiguous) name="A""#,
            "ZenUML participants=3 groups=3 rootStatements=5 statements=9",
            r#"P1 [participant] name="A" label="  Actor \"A\"\n  " participantType="actor" explicit=true isStarter=true group=[G1,G2] (ambiguous) id="dup""#,
            r#"P1 identity diagnostic: duplicate name [P1,P2] (ambiguous) name="A""#,
            r#"G1 identity diagnostic: duplicate id [G1,G2] (ambiguous) id="dup""#,
            r#"S1 [message] id="repeated-id" parent=null section=null from=[P1,P2] (ambiguous) name="A" to=[P3] name="B" style=asynchronous assignment="" label="  call(\"x\")\nnext\t\u{1B}  " bodyCount=1"#,
            r#"S2 [fragment] id="fragment" parent=S1 section=null fragment=alt label=null sections=3"#,
            r#"S2 section 1 [fragment section] label="" statementCount=0"#,
            r#"S3 [creation] id="create" parent=S2 section=2 from=[P3] name="B" to=[] (unresolved) name="missing" assignment="instance" label="new Widget" bodyCount=1"#,
            r#"S4 [message] id="empty-call" parent=S3 section=null"#,
            r#"S5 [return] id="return" parent=S2 section=3"#,
            r#"S6 [reference] id="repeated-id" parent=null section=null"#,
            r#"S7 [divider] id="divider" parent=null section=null"#,
            r#"S8 [creation] id="empty-creation" parent=null section=null"#,
            r#"S9 [fragment] id="empty-fragment" parent=null section=null fragment=opt label="" sections=0"#,
            r#"zenuml details: {sourceConfig:{"zenuml":{"empty":[],"flags":[true,false,null],"theme":"dark"}},sourceTitle:"  Source \"title\"\n  ",type:"zenuml"}"#,
        ] {
            assert!(output.contains(expected), "missing {expected}:\n{output}");
        }
    }

    #[test]
    fn output_budget_and_cancellation_remain_terminal() {
        let model = model();
        let config = MermaidConfig::empty_object();
        let length = render(&model, &config, None, &AsciiResourcePolicy::unbounded(), 40)
            .unwrap()
            .len();
        for limit in [length, length - 1] {
            let policy = AsciiResourcePolicy::unbounded()
                .with_limit(AsciiResourceLimitId::MaxOutputBytes, limit)
                .unwrap();
            let result = render(&model, &config, None, &policy, 40);
            if limit == length {
                assert_eq!(result.unwrap().len(), length);
            } else {
                assert!(matches!(
                    result,
                    Err(AsciiError::ResourceLimitExceeded(details))
                        if details.limit == AsciiResourceLimitId::MaxOutputBytes
                ));
            }
        }
        let control = OperationControl::new();
        control.cancel_after_checkpoints(0);
        let policy = AsciiResourcePolicy::unbounded();
        let execution = AsciiExecution::new(&control, &policy);
        let source = AsciiSourceContext {
            diagram_type: "zenuml",
            config: &config,
            semantic_config: &config,
            title: None,
        };
        let mut lines = SemanticRecordWriter::new(execution, 40, TerminalWidthProfile::Unicode);
        assert!(matches!(
            write_if_zenuml(&AsciiDiagram::Zenuml(&model), source, &mut lines),
            Err(AsciiError::Cancelled(cancelled)) if cancelled.phase == OperationPhase::Semantic
        ));
    }
}
