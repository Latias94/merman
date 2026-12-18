use super::projection::{ClassEdgeEnd, ClassEndpoint};
use crate::Result;
use crate::graph::relation::reserved;
use crate::options::TerminalWidthProfile;
use crate::resource::ResourceContext;
use crate::safe_text::{
    SafeLineBuilder, SafeTextLine, charge_text_layout, grapheme_safe_trim, terminal_text_is_blank,
    terminal_text_requires_normalization,
};
use merman_model::families::class::{ClassMember, ClassNode, ClassTopologyView, Namespace};
use merman_model::text::GenericTypesPlan;

pub(super) fn node_sections(
    endpoint: ClassEndpoint<'_>,
    profile: TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<Vec<Vec<SafeTextLine>>> {
    let header = match endpoint {
        ClassEndpoint::Class(class) => return class_sections(class, profile, resources),
        ClassEndpoint::Interface(interface, _) => {
            let (display, disclose) =
                SafeTextLine::try_from_html_decoded(&interface.label, profile, resources)?;
            let mut header = reserved(2 + usize::from(disclose))?;
            header.push(SafeTextLine::try_from_raw(
                "<<interface>>",
                profile,
                resources,
            )?);
            header.push(display);
            if disclose {
                header.push(crate::graph::relation::named_value(
                    "interfaceLabel: ",
                    &interface.label,
                    profile,
                    resources,
                )?);
            }
            header
        }
        ClassEndpoint::Note(note, _) => {
            let label = SafeTextLine::try_present_label_lines_with_authored_disclosure(
                &note.text,
                "authored: ",
                profile,
                resources,
            )?;
            let mut header = reserved(resources.checked_work_add(label.len(), 1)?)?;
            header.push(SafeTextLine::try_from_raw("note", profile, resources)?);
            header.extend(label);
            header
        }
        ClassEndpoint::Namespace(_) => unreachable!(),
    };
    let mut sections = reserved(1)?;
    sections.push(header);
    Ok(sections)
}

fn class_sections(
    class: &ClassNode,
    profile: TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<Vec<Vec<SafeTextLine>>> {
    let (display, disclose_display) =
        SafeTextLine::try_from_html_decoded(&class.text, profile, resources)?;
    let disclose_identity =
        class.text != class.id || terminal_text_requires_normalization(&class.id, resources)?;
    let mut header = reserved(resources.checked_work_add(
        class.annotations.len(),
        1 + usize::from(disclose_display) + usize::from(disclose_identity),
    )?)?;
    for annotation in &class.annotations {
        header.push(SafeTextLine::try_from_raw_fragments(
            profile,
            resources,
            |push| {
                push("<<")?;
                push(annotation)?;
                push(">>")
            },
        )?);
    }
    if class.type_param.is_empty() {
        header.push(display);
    } else {
        header.push(SafeTextLine::try_build(profile, resources, |builder| {
            builder.push_static(display.as_str())?;
            builder.push_static("<")?;
            builder.push_normalized(&class.type_param)?;
            builder.push_static(">")
        })?);
    }
    if disclose_display {
        header.push(crate::graph::relation::named_value(
            "text: ",
            &class.text,
            profile,
            resources,
        )?);
    }
    if disclose_identity {
        header.push(crate::graph::relation::named_value(
            "id: ", &class.id, profile, resources,
        )?);
    }
    let mut sections = reserved(3)?;
    sections.push(header);
    for compartment in [&class.members, &class.methods] {
        let mut lines = reserved(compartment.len())?;
        for member in compartment {
            let line = build_class_member_line(member, profile, resources)?;
            if line.width() > 0 {
                lines.push(line);
            }
        }
        if !lines.is_empty() {
            sections.push(lines);
        }
    }
    Ok(sections)
}

fn build_class_member_line(
    member: &ClassMember,
    profile: TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<SafeTextLine> {
    resources.transaction(|resources| {
        if !member.display_text.is_empty() {
            return SafeTextLine::try_from_raw_fragments(profile, resources, |push| {
                push(&member.display_text)?;
                push(&member.classifier)
            });
        }

        let callable = member.member_type == "method"
            || !member.parameters.is_empty()
            || !member.return_type.is_empty();
        let id = plan_canonical_generic_types(&member.id, resources)?;
        let parameters = if callable {
            resources.charge_layout_work(member.parameters.len().max(1))?;
            Some(plan_canonical_generic_types(
                grapheme_safe_trim(&member.parameters),
                resources,
            )?)
        } else {
            None
        };
        let return_type = if callable && !member.return_type.is_empty() {
            resources.charge_layout_work(member.return_type.len().max(1))?;
            Some(plan_canonical_generic_types(
                grapheme_safe_trim(&member.return_type),
                resources,
            )?)
        } else {
            None
        };
        let scan_work = [Some(id), parameters, return_type]
            .into_iter()
            .flatten()
            .try_fold(0, |work, plan| {
                resources.checked_work_add(
                    work,
                    plan.materialization_scan_work()
                        .ok_or_else(|| resources.work_overflow())?,
                )
            })?;
        resources.charge_layout_work(scan_work)?;
        SafeTextLine::try_from_raw_fragments(profile, resources, |push| {
            push(&member.visibility)?;
            id.try_visit(&mut *push)?;
            if let Some(parameters) = parameters {
                push("(")?;
                parameters.try_visit(&mut *push)?;
                push(")")?;
            }
            if let Some(return_type) = return_type {
                push(" : ")?;
                return_type.try_visit(&mut *push)?;
            }
            push(&member.classifier)
        })
    })
}

fn plan_canonical_generic_types<'a>(
    value: &'a str,
    resources: &ResourceContext,
) -> Result<GenericTypesPlan<'a>> {
    resources.charge_layout_work(resources.checked_work_mul(value.len().max(1), 3)?)?;
    Ok(GenericTypesPlan::new(value))
}

pub(super) fn namespace_title(
    namespace: &Namespace,
    profile: TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<Vec<SafeTextLine>> {
    let has_label = !terminal_text_is_blank(&namespace.label, resources)?;
    let raw_title = if has_label {
        &namespace.label
    } else {
        &namespace.id
    };
    let (title, lossy) = SafeTextLine::try_from_html_decoded(raw_title, profile, resources)?;
    let mut rows = reserved(3)?;
    rows.push(title);
    if has_label && lossy {
        rows.push(crate::graph::relation::named_value(
            "namespaceLabel: ",
            &namespace.label,
            profile,
            resources,
        )?);
    }
    let leaf = namespace.id.rsplit('.').next().unwrap_or(&namespace.id);
    let identity_recoverable = match namespace.parent.as_deref() {
        None => raw_title == &namespace.id,
        Some(parent) => {
            namespace.label == leaf
                && namespace
                    .id
                    .strip_prefix(parent)
                    .and_then(|suffix| suffix.strip_prefix('.'))
                    == Some(leaf)
        }
    };
    if !identity_recoverable || (!has_label && lossy) {
        rows.push(crate::graph::relation::named_value(
            "namespaceId: ",
            &namespace.id,
            profile,
            resources,
        )?);
    }
    Ok(rows)
}

pub(super) fn relation_label(
    raw: &str,
    profile: TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<Vec<SafeTextLine>> {
    Ok(SafeTextLine::try_label_lines_with_authored_disclosure(
        raw, None, false, profile, resources,
    )?
    .unwrap_or_default())
}

pub(super) fn routed_relation_label(
    raw: &str,
    profile: TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<Vec<SafeTextLine>> {
    let lines = relation_label(raw, profile, resources)?;
    if lines.is_empty() {
        return Ok(lines);
    }
    const RESERVED: [&str; 5] = [
        "endpoint1:",
        "endpoint2:",
        "endpointRef: ",
        "member: ",
        "relationLabel=[",
    ];
    let mut needs_framing = false;
    for line in &lines {
        resources.checkpoint()?;
        resources.charge_layout_work(line.plain_bytes().max(1))?;
        if RESERVED
            .iter()
            .any(|reserved| line.as_str().contains(reserved))
        {
            needs_framing = true;
        }
    }
    if !needs_framing {
        return Ok(lines);
    }
    let mut framed = reserved(lines.len())?;
    for line in lines {
        framed.push(SafeTextLine::try_build(profile, resources, |builder| {
            builder.push_static("relationLabel=[")?;
            push_quoted_line(builder, &line)?;
            builder.push_static("]")
        })?);
    }
    Ok(framed)
}

pub(super) fn multiplicity_lines(
    end: ClassEdgeEnd<'_>,
    profile: TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<Vec<SafeTextLine>> {
    let Some(raw) = end.multiplicity.filter(|label| !label.is_empty()) else {
        return Ok(Vec::new());
    };
    let lines = SafeTextLine::try_present_label_lines_with_authored_disclosure(
        raw,
        "authored: ",
        profile,
        resources,
    )?;
    const RESERVED: [&str; 3] = ["endpointRef: ", "member: ", "endpointLabel=["];
    let mut needs_framing = false;
    for line in &lines {
        resources.checkpoint()?;
        resources.charge_layout_work(line.plain_bytes().max(1))?;
        if RESERVED
            .iter()
            .any(|reserved| line.as_str().contains(reserved))
        {
            needs_framing = true;
        }
    }
    if !needs_framing {
        return Ok(lines);
    }
    let mut framed = reserved(lines.len())?;
    for line in lines {
        framed.push(SafeTextLine::try_build(profile, resources, |builder| {
            builder.push_static("endpointLabel=[")?;
            push_quoted_line(builder, &line)?;
            builder.push_static("]")
        })?);
    }
    Ok(framed)
}

pub(super) fn push_quoted_line(
    builder: &mut SafeLineBuilder<'_>,
    line: &SafeTextLine,
) -> Result<()> {
    builder.push_quoted_line(line)
}

pub(super) fn preflight_class_text(
    model: &ClassTopologyView<'_>,
    resources: &ResourceContext,
) -> Result<()> {
    for (_, class) in model.classes() {
        for field in [
            Some(class.id.as_str()),
            Some(class.text.as_str()),
            class.parent,
        ]
        .into_iter()
        .flatten()
        .chain(class.annotations.iter().map(String::as_str))
        {
            charge_text_layout(resources, field)?;
        }
        for member in class.members.iter().chain(&class.methods) {
            build_class_member_line(member, TerminalWidthProfile::Unicode, resources)?;
        }
    }
    for interface in model.interfaces() {
        for field in [interface.id, &interface.label, &interface.class_id] {
            charge_text_layout(resources, field)?;
        }
    }
    for note in model.notes() {
        for field in [
            Some(note.id),
            Some(note.text.as_str()),
            note.class_id.as_deref(),
            note.parent,
        ]
        .into_iter()
        .flatten()
        {
            charge_text_layout(resources, field)?;
        }
    }
    for relation in model.relations() {
        for field in [
            Some(relation.id1),
            Some(relation.id2),
            Some(relation.title.as_str()),
            relation.relation_title_1.as_deref(),
            relation.relation_title_2.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            charge_text_layout(resources, field)?;
        }
    }
    for (_, namespace) in model.namespaces() {
        for field in [
            Some(namespace.id.as_str()),
            Some(namespace.label.as_str()),
            Some(namespace.route_id),
            namespace.parent.as_deref(),
        ]
        .into_iter()
        .flatten()
        .chain(
            namespace
                .class_ids
                .iter()
                .chain(&namespace.note_ids)
                .map(String::as_str),
        ) {
            charge_text_layout(resources, field)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AsciiError;
    use crate::resource::{AsciiResourceLimitId, AsciiResourcePolicy};
    use merman_core::{MermaidEngine, ParseOptions};
    use merman_model::families::class::ClassDiagram;
    use merman_model::presentation::RenderSemanticModel;
    use merman_model::resources::ResourceProfile;

    fn member_text(member: &ClassMember, resources: &ResourceContext) -> Result<String> {
        build_class_member_line(member, TerminalWidthProfile::Unicode, resources)
            .map(|line| line.as_str().to_string())
    }

    fn parsed_class_model(input: &str) -> ClassDiagram {
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(input, ParseOptions::strict())
            .expect("class diagram should parse")
            .expect("class diagram should be detected");
        match parsed.into_parts().1 {
            RenderSemanticModel::Class(model) => model,
            other => panic!("expected class render model, got {}", other.kind()),
        }
    }

    #[test]
    fn reconstructed_member_fields_are_preflighted_before_text_materialization() {
        const OVERSIZED_GRAPHEME: &str = "e\u{301}";
        let parsed =
            parsed_class_model("classDiagram\nclass Service {\n  +compute(input) Result\n}");
        for field in [
            "visibility",
            "id",
            "parameters",
            "return_type",
            "classifier",
        ] {
            let mut model = parsed.clone().into_model();
            let member = model
                .classes
                .get_mut("Service")
                .and_then(|class| class.methods.first_mut())
                .expect("Service method should exist");
            member.display_text.clear();
            match field {
                "visibility" => member.visibility = OVERSIZED_GRAPHEME.to_string(),
                "id" => member.id = OVERSIZED_GRAPHEME.to_string(),
                "parameters" => member.parameters = OVERSIZED_GRAPHEME.to_string(),
                "return_type" => member.return_type = OVERSIZED_GRAPHEME.to_string(),
                "classifier" => member.classifier = OVERSIZED_GRAPHEME.to_string(),
                _ => unreachable!(),
            }

            let model = ClassDiagram::new(model, &Default::default());
            let exact_policy = AsciiResourcePolicy::default()
                .with_limit(
                    AsciiResourceLimitId::MaxGraphemeBytes,
                    OVERSIZED_GRAPHEME.len(),
                )
                .expect("grapheme resource limit should be valid");
            preflight_class_text(&model.topology_view(), &ResourceContext::new(exact_policy))
                .unwrap_or_else(|error| panic!("{field} must pass at the exact limit: {error:?}"));

            let policy = AsciiResourcePolicy::default()
                .with_limit(AsciiResourceLimitId::MaxGraphemeBytes, 2)
                .expect("grapheme resource limit should be valid");
            let resources = ResourceContext::new(policy);
            let error = match preflight_class_text(&model.topology_view(), &resources) {
                Ok(()) => panic!("{field} must be preflighted"),
                Err(error) => error,
            };
            let AsciiError::ResourceLimitExceeded(details) = error else {
                panic!("expected a grapheme resource error for {field}, got {error:?}");
            };
            assert_eq!(details.limit, AsciiResourceLimitId::MaxGraphemeBytes);
            assert_eq!(details.actual, OVERSIZED_GRAPHEME.len());
            assert_eq!(details.max, 2);
        }
    }

    #[test]
    fn displayed_member_classifier_is_preflighted_with_the_canonical_text_plan() {
        let mut model =
            parsed_class_model("classDiagram\nclass Service {\n  +value*\n}").into_model();
        let member = model
            .classes
            .get_mut("Service")
            .and_then(|class| class.members.first_mut())
            .expect("Service member should exist");
        member.display_text = "A".to_string();
        member.classifier = "\u{301}".to_string();

        let model = ClassDiagram::new(model, &Default::default());
        let exact_policy = AsciiResourcePolicy::default()
            .with_limit(AsciiResourceLimitId::MaxGraphemeBytes, 3)
            .expect("grapheme resource limit should be valid");
        preflight_class_text(&model.topology_view(), &ResourceContext::new(exact_policy))
            .expect("display plus classifier should pass at the exact grapheme byte limit");

        let below_policy = AsciiResourcePolicy::default()
            .with_limit(AsciiResourceLimitId::MaxGraphemeBytes, 2)
            .expect("grapheme resource limit should be valid");
        let error =
            preflight_class_text(&model.topology_view(), &ResourceContext::new(below_policy))
                .expect_err("display plus classifier must be planned as one grapheme stream");
        assert!(matches!(
            error,
            AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxGraphemeBytes
                    && details.actual == 3
                    && details.max == 2
        ));
    }

    #[test]
    fn reconstructed_generic_member_admits_layout_work_before_materializing() {
        let mut model =
            parsed_class_model("classDiagram\nclass Service {\n  #compute(input) Result\n}")
                .into_model();
        let member = model
            .classes
            .get_mut("Service")
            .and_then(|class| class.methods.first_mut())
            .expect("Service method should exist");
        member.visibility = "#".to_string();
        member.id = "compute~Array~Array~T~~~".to_string();
        member.parameters = "input: Map~Key,Value~".to_string();
        member.return_type = "Result~List~T~~".to_string();
        member.classifier = "*".to_string();
        member.display_text.clear();

        let member = model
            .classes
            .get("Service")
            .and_then(|class| class.methods.first())
            .expect("Service method should remain available");
        let unbounded = AsciiResourcePolicy::default();
        let measured = ResourceContext::new(unbounded);
        let rendered =
            member_text(member, &measured).expect("unbounded generic member should render");
        let exact_work = measured.layout_work_used();
        assert!(exact_work > 1);
        assert!(
            rendered.contains("compute<Array<Array<T>>>") && rendered.contains("Map<Key,Value>")
        );

        let exact_policy = unbounded
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, exact_work)
            .expect("exact generic-member work limit should be valid");
        let exact_resources = ResourceContext::new(exact_policy);
        member_text(member, &exact_resources)
            .expect("exact generic-member work should permit materialization");
        assert_eq!(exact_resources.layout_work_used(), exact_work);

        let below_policy = unbounded
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, exact_work - 1)
            .expect("max-minus-one generic-member work limit should be valid");
        let below_resources = ResourceContext::new(below_policy);
        let error = member_text(member, &below_resources)
            .expect_err("max-minus-one generic-member work must reject before materialization");
        assert!(matches!(
            error,
            AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxLayoutWorkUnits
                    && details.actual > details.max
        ));
    }

    #[test]
    fn reconstructed_member_rejects_cross_field_grapheme_before_materializing() {
        let mut model =
            parsed_class_model("classDiagram\nclass Service {\n  +compute(input) Result\n}")
                .into_model();
        let member = model
            .classes
            .get_mut("Service")
            .and_then(|class| class.methods.first_mut())
            .expect("Service method should exist");
        member.id = "compute".to_string();
        member.parameters = "\u{301}".to_string();
        member.return_type.clear();
        member.display_text.clear();

        let member = model
            .classes
            .get("Service")
            .and_then(|class| class.methods.first())
            .expect("Service method should remain available");
        let policy = AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(AsciiResourceLimitId::MaxGraphemeBytes, 2)
            .expect("grapheme resource limit should be valid");
        let resources = ResourceContext::new(policy);
        resources
            .charge_usage(3, 5)
            .expect("test checkpoint should fit");
        let error = member_text(member, &resources)
            .expect_err("opening parenthesis plus combining mark exceeds two bytes");
        assert!(matches!(
            error,
            AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxGraphemeBytes
                    && details.actual == 3
                    && details.max == 2
        ));
        assert_eq!(resources.layout_work_used(), 3);
        assert_eq!(resources.document_cells_used(), 5);
    }
}
