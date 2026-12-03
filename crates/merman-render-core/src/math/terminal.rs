#[cfg(feature = "prepared-math-svg")]
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[cfg(feature = "prepared-math-svg")]
use roxmltree::{Document, Node};
#[cfg(feature = "prepared-math-svg")]
use sha2::{Digest as _, Sha256};

#[cfg(feature = "prepared-math-svg")]
use super::{
    PREPARED_MATH_NATIVE_CLASS, PreparedMathProjectionFingerprint, evidence::update_len_prefixed,
};
use super::{PreparedMathEvidenceLease, PreparedMathExpectation};
#[cfg(feature = "prepared-math-svg")]
use crate::svg_scan::checkpoint_loop;
use crate::{Error, Result};

#[cfg(all(test, feature = "prepared-math-svg"))]
const PREPARED_MATH_NATIVE_CLASS_ATTRIBUTE: &str = r#"class="merman-prepared-math-native""#;

#[derive(Debug, Clone, PartialEq, Eq)]
struct PreparedMathTerminalOccurrenceReceipt {
    expectation: PreparedMathExpectation,
    emitted: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedMathTerminalReceipt {
    artifact_digest: [u8; 32],
    occurrences: Arc<[PreparedMathTerminalOccurrenceReceipt]>,
}

impl PreparedMathTerminalReceipt {
    /// Checks that the final SVG still contains the prepared math geometry and its instances.
    #[cfg(feature = "prepared-math-svg")]
    pub fn from_terminal_svg(
        svg: &str,
        evidence: &PreparedMathEvidenceLease,
    ) -> std::result::Result<Option<Self>, String> {
        Self::from_terminal_svg_with_checkpoints(svg, evidence, &mut || Ok(())).map_err(|error| {
            match error {
                Error::SvgPostprocess { message, .. } => message,
                other => other.to_string(),
            }
        })
    }

    /// Checks that the final SVG still contains the prepared math geometry and its instances,
    /// propagating operation cancellation and resource checkpoints cleanly.
    #[cfg(feature = "prepared-math-svg")]
    pub fn from_terminal_svg_with_checkpoints(
        svg: &str,
        evidence: &PreparedMathEvidenceLease,
        checkpoint: &mut impl FnMut() -> Result<()>,
    ) -> Result<Option<Self>> {
        checkpoint()?;
        if evidence.is_empty() {
            return Ok(None);
        }
        evidence
            .validate_unique_occurrences()
            .map_err(receipt_error)?;
        if evidence
            .entries()
            .iter()
            .any(|entry| entry.projection_fingerprint().is_none())
        {
            return Err(receipt_error(
                "prepared-math occurrence is marked native-unavailable",
            ));
        }

        checkpoint()?;
        let document = Document::parse(svg).map_err(|error| {
            receipt_error(format!("prepared-math terminal SVG is malformed: {error}"))
        })?;
        checkpoint()?;
        let root = document.root_element();
        if !native_svg_element(root, "svg") {
            return Err(receipt_error("prepared-math terminal requires an SVG root"));
        }
        let namespace_context = root
            .namespaces()
            .map(|namespace| (namespace.name(), namespace.uri()))
            .collect::<HashMap<_, _>>();
        let owned_element = |node: Node<'_, '_>, name: &str| {
            node.tag_name().name() == name
                && node.tag_name().namespace() == root.tag_name().namespace()
        };
        let mut identifiers = HashMap::new();
        let mut references = HashMap::<&str, usize>::new();
        for (index, node) in document
            .descendants()
            .filter(|node| node.is_element())
            .enumerate()
        {
            checkpoint_loop(index, checkpoint)?;
            for (attribute_index, attribute) in node.attributes().enumerate() {
                checkpoint_loop(attribute_index + 1, checkpoint)?;
                if attribute.name() == "id" && identifiers.insert(attribute.value(), node).is_some()
                {
                    return Err(receipt_error(format!(
                        "duplicate prepared-math SVG id `{}`",
                        attribute.value(),
                    )));
                }
            }
            if native_svg_element(node, "use")
                && let Some(target) = use_target(node)
            {
                *references.entry(target).or_default() += 1;
            }
        }
        let mut used_definitions = HashSet::new();
        let mut emitted = vec![0usize; evidence.entries().len()];
        let mut instance_indices = Vec::new();
        for (index, node) in document
            .descendants()
            .filter(|node| node.is_element())
            .enumerate()
        {
            checkpoint_loop(index, checkpoint)?;
            let Some(occurrence_id) =
                unqualified_attribute(node, super::PREPARED_MATH_OCCURRENCE_ATTRIBUTE)
            else {
                // User classes do not establish renderer ownership. Missing owned instances are
                // rejected by the expected emission counts below.
                continue;
            };
            let (expected_index, expected) = evidence
                .expectation(occurrence_id)
                .map_err(receipt_error)?
                .ok_or_else(|| {
                    receipt_error(format!(
                        "prepared-math terminal emitted unknown occurrence `{occurrence_id}`"
                    ))
                })?;
            if !unqualified_attribute(node, "class").is_some_and(|class| {
                class
                    .split_ascii_whitespace()
                    .any(|token| token == PREPARED_MATH_NATIVE_CLASS)
            }) {
                return Err(receipt_error(format!(
                    "prepared-math terminal occurrence `{occurrence_id}` is missing its native class"
                )));
            }
            emitted[expected_index] = emitted[expected_index].saturating_add(1);
            if emitted[expected_index] > expected.expected_emissions() {
                return Err(receipt_error(format!(
                    "prepared-math terminal emitted duplicate occurrence `{occurrence_id}`"
                )));
            }
            let owner = {
                if !owned_element(node, "use") {
                    return Err(receipt_error(
                        "prepared-math instance must reference a root definition",
                    ));
                }
                let target = use_target(node).ok_or_else(|| {
                    receipt_error("prepared-math instance requires a local definition")
                })?;
                if references.get(target) != Some(&1) || !used_definitions.insert(target) {
                    return Err(receipt_error(format!(
                        "prepared-math definition `{target}` requires one instance"
                    )));
                }
                let definition = *identifiers.get(target).ok_or_else(|| {
                    receipt_error(format!("prepared-math definition `{target}` is missing"))
                })?;
                let root_definition = definition.parent_element().is_some_and(|parent| {
                    owned_element(parent, "defs") && parent.parent_element() == Some(root)
                });
                if !root_definition || !owned_element(definition, "g") {
                    return Err(receipt_error(
                        "prepared-math definition must be a root-owned group",
                    ));
                }
                if unqualified_attribute(definition, "id") != Some(target)
                    || definition.attributes().any(|attribute| {
                        attribute.namespace().is_some() || attribute.name() != "id"
                    })
                    || definition
                        .parent_element()
                        .is_some_and(|parent| parent.attributes().next().is_some())
                    || !same_namespace_context(definition, &namespace_context)
                    || definition
                        .parent_element()
                        .is_some_and(|parent| !same_namespace_context(parent, &namespace_context))
                {
                    return Err(receipt_error(
                        "prepared-math definition wrappers must preserve projection paint",
                    ));
                }
                if node.children().any(|child| child.is_element()) {
                    return Err(receipt_error(
                        "prepared-math instance must be a visible leaf",
                    ));
                }
                for (depth, ancestor) in node
                    .ancestors()
                    .filter(|ancestor| ancestor.is_element())
                    .enumerate()
                {
                    checkpoint_loop(depth, checkpoint)?;
                    if ancestor.tag_name().namespace() != root.tag_name().namespace()
                        || matches!(
                            ancestor.tag_name().name(),
                            "defs"
                                | "symbol"
                                | "clipPath"
                                | "mask"
                                | "marker"
                                | "pattern"
                                | "filter"
                        )
                    {
                        return Err(receipt_error(
                            "prepared-math instance must be a visible leaf",
                        ));
                    }
                }
                definition
            };
            let mut children = owner.children().filter(|child| child.is_element());
            let projection = children.next().ok_or_else(|| {
                receipt_error(format!(
                    "prepared-math terminal occurrence `{occurrence_id}` has no projection"
                ))
            })?;
            if !owned_element(projection, "g") {
                return Err(receipt_error(
                    "prepared-math projection requires an SVG group",
                ));
            }
            if children.next().is_some() {
                return Err(receipt_error(format!(
                    "prepared-math terminal occurrence `{occurrence_id}` has duplicate projections"
                )));
            }
            let actual =
                PreparedMathProjectionFingerprint::from_projection(&svg[projection.range()]);
            if Some(actual) != expected.projection_fingerprint() {
                return Err(receipt_error(format!(
                    "prepared-math terminal occurrence `{occurrence_id}` has a mismatched projection"
                )));
            }
            instance_indices.push(index);
        }

        if let Some((missing, _)) = evidence
            .entries()
            .iter()
            .zip(emitted.iter())
            .find(|(entry, emitted)| **emitted < entry.expected_emissions())
        {
            return Err(receipt_error(format!(
                "prepared-math terminal is missing occurrence `{}`",
                missing.occurrence_id().as_str()
            )));
        }

        let plan = crate::svg_validation::plan_svg_occurrences_for_receipt_with_checkpoints(
            svg, checkpoint,
        )
        .map_err(|error| match error {
            cancelled @ (Error::Cancelled(_) | Error::ResourceLimitExceeded(_)) => cancelled,
            other => receipt_error(format!(
                "prepared-math reference expansion is invalid: {other}"
            )),
        })?;
        for (iteration, index) in instance_indices.into_iter().enumerate() {
            checkpoint_loop(iteration, checkpoint)?;
            if plan.raw_element_occurrences().get(index) != Some(&1) {
                return Err(receipt_error(
                    "prepared-math occurrence must not be indirectly instantiated",
                ));
            }
        }

        let occurrences = evidence
            .entries()
            .iter()
            .cloned()
            .zip(emitted)
            .map(
                |(expectation, emitted)| PreparedMathTerminalOccurrenceReceipt {
                    expectation,
                    emitted,
                },
            )
            .collect::<Vec<_>>();
        Ok(Some(Self {
            artifact_digest: artifact_digest_with_checkpoints(svg, checkpoint)?,
            occurrences: occurrences.into(),
        }))
    }

    /// Rejects nonempty evidence when native math projection is not compiled.
    #[cfg(not(feature = "prepared-math-svg"))]
    pub fn from_terminal_svg(
        _svg: &str,
        evidence: &PreparedMathEvidenceLease,
    ) -> std::result::Result<Option<Self>, String> {
        if evidence.is_empty() {
            Ok(None)
        } else {
            Err("prepared-math receipts require compiled SVG math projection".to_owned())
        }
    }

    /// Rejects nonempty evidence when native math projection is not compiled.
    #[cfg(not(feature = "prepared-math-svg"))]
    pub fn from_terminal_svg_with_checkpoints(
        svg: &str,
        evidence: &PreparedMathEvidenceLease,
        checkpoint: &mut impl FnMut() -> Result<()>,
    ) -> Result<Option<Self>> {
        checkpoint()?;
        Self::from_terminal_svg(svg, evidence).map_err(receipt_error)
    }

    pub fn occurrence_count(&self) -> usize {
        self.occurrences.len()
    }

    pub fn artifact_digest(&self) -> [u8; 32] {
        self.artifact_digest
    }
}

#[cfg(feature = "prepared-math-svg")]
fn native_svg_element(node: Node<'_, '_>, name: &str) -> bool {
    node.is_element()
        && node.tag_name().name() == name
        && node
            .tag_name()
            .namespace()
            .is_none_or(|uri| uri == "http://www.w3.org/2000/svg")
}

#[cfg(feature = "prepared-math-svg")]
fn use_target<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    // Match usvg and the terminal reference plan: SVG 2 href takes precedence over XLink.
    let href = unqualified_attribute(node, "href")
        .or_else(|| node.attribute(("http://www.w3.org/1999/xlink", "href")))?;
    svgtypes::IRI::from_str(href).ok().map(|iri| iri.0)
}

#[cfg(feature = "prepared-math-svg")]
fn unqualified_attribute<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|attribute| attribute.namespace().is_none() && attribute.name() == name)
        .map(|attribute| attribute.value())
}

#[cfg(feature = "prepared-math-svg")]
fn same_namespace_context(node: Node<'_, '_>, expected: &HashMap<Option<&str>, &str>) -> bool {
    node.namespaces().len() == expected.len()
        && node
            .namespaces()
            .all(|namespace| expected.get(&namespace.name()) == Some(&namespace.uri()))
}

fn receipt_error(message: impl Into<String>) -> Error {
    Error::svg_postprocess("prepared-math-terminal-receipt", message)
}

#[cfg(feature = "prepared-math-svg")]
fn artifact_digest_with_checkpoints(
    svg: &str,
    checkpoint: &mut impl FnMut() -> Result<()>,
) -> Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    update_len_prefixed(&mut hasher, b"merman-prepared-math-terminal-artifact-v1");
    hasher.update((svg.len() as u64).to_le_bytes());
    for chunk in svg.as_bytes().chunks(16 * 1024) {
        checkpoint()?;
        hasher.update(chunk);
    }
    Ok(hasher.finalize().into())
}

#[cfg(all(test, feature = "prepared-math-svg"))]
mod tests {
    use super::*;
    use crate::math::PreparedMathOccurrenceId;
    use merman_model::family::DiagramFamilyId;

    fn available_evidence(
        occurrence_id: PreparedMathOccurrenceId,
        projection: &str,
        expected_emissions: usize,
    ) -> PreparedMathEvidenceLease {
        PreparedMathEvidenceLease::new(
            vec![PreparedMathExpectation::available(
                occurrence_id,
                PreparedMathProjectionFingerprint::from_projection(projection),
                expected_emissions,
            )],
            Vec::new(),
        )
    }

    fn terminal_occurrence(
        occurrence_id: &PreparedMathOccurrenceId,
        projection: &str,
        index: usize,
    ) -> String {
        format!(
            concat!(
                r#"<defs><g id="math-{index}">{projection}</g></defs>"#,
                r##"<use class="merman-prepared-math-native" data-merman-prepared-math-occurrence="{}" href="#math-{index}"/>"##,
            ),
            occurrence_id.as_str(),
            index = index,
            projection = projection,
        )
    }

    #[test]
    fn terminal_receipt_binds_exact_artifact_and_expected_emission_count() {
        let occurrence_id =
            PreparedMathOccurrenceId::indexed(DiagramFamilyId::SEQUENCE, "actor-label", 0);
        let projection = r#"<g data-merman-prepared-math-width="8" data-merman-prepared-math-height="9"><path d="M0 0h1"/></g>"#;
        let evidence = available_evidence(occurrence_id.clone(), projection, 2);
        let occurrence = terminal_occurrence(&occurrence_id, projection, 0);
        let repeated = terminal_occurrence(&occurrence_id, projection, 1);
        let svg = format!(r#"<svg>{occurrence}{repeated}</svg>"#);

        let receipt = PreparedMathTerminalReceipt::from_terminal_svg(&svg, &evidence)
            .expect("valid terminal evidence")
            .expect("non-empty terminal receipt");

        assert_eq!(receipt.occurrence_count(), 1);
        assert_ne!(receipt.artifact_digest(), [0; 32]);
        let changed_svg = format!(r#"<svg data-version="2">{occurrence}{repeated}</svg>"#);
        let changed = PreparedMathTerminalReceipt::from_terminal_svg(&changed_svg, &evidence)
            .expect("same occurrence evidence in a different exact artifact")
            .expect("non-empty terminal receipt");
        assert_ne!(receipt.artifact_digest(), changed.artifact_digest());
    }

    #[test]
    fn terminal_receipt_ignores_user_native_classes_without_owned_occurrences() {
        let occurrence_id =
            PreparedMathOccurrenceId::indexed(DiagramFamilyId::FLOWCHART, "node-label", 0);
        let projection = r#"<g><path d="M0 0h1"/></g>"#;
        let evidence = available_evidence(occurrence_id.clone(), projection, 1);
        let occurrence = terminal_occurrence(&occurrence_id, projection, 0);
        let svg = format!(
            concat!(
                r#"<svg><g class="node merman-prepared-math-native"><path d="M0 0h2"/></g>"#,
                r#"<defs><path id="user-shape" d="M0 0h3"/></defs>"#,
                r##"<use class="merman-prepared-math-native" href="#user-shape"/>"##,
                "{occurrence}</svg>",
            ),
            occurrence = occurrence,
        );

        let receipt = PreparedMathTerminalReceipt::from_terminal_svg(&svg, &evidence)
            .expect("ordinary user classes must not claim renderer-owned occurrences")
            .expect("the owned math occurrence still requires a receipt");

        assert_eq!(receipt.occurrence_count(), 1);
        assert_eq!(receipt.occurrences[0].emitted, 1);
    }

    #[test]
    fn terminal_receipt_rejects_owned_occurrences_without_native_classes() {
        let occurrence_id =
            PreparedMathOccurrenceId::indexed(DiagramFamilyId::FLOWCHART, "node-label", 0);
        let projection = r#"<g><path d="M0 0h1"/></g>"#;
        let evidence = available_evidence(occurrence_id.clone(), projection, 1);
        let occurrence = terminal_occurrence(&occurrence_id, projection, 0);
        for replacement in ["", r#"class="ordinary-user-class""#] {
            let svg = format!(
                "<svg>{}</svg>",
                occurrence.replace(PREPARED_MATH_NATIVE_CLASS_ATTRIBUTE, replacement)
            );
            let error = PreparedMathTerminalReceipt::from_terminal_svg(&svg, &evidence)
                .expect_err("an occurrence identity must not bypass native class validation");

            assert!(error.contains("missing its native class"), "{error}");
        }

        let unmarked = terminal_occurrence(&occurrence_id, projection, 1)
            .replace(PREPARED_MATH_NATIVE_CLASS_ATTRIBUTE, "");
        let error = PreparedMathTerminalReceipt::from_terminal_svg(
            &format!("<svg>{occurrence}{unmarked}</svg>"),
            &evidence,
        )
        .expect_err("an additional owned instance cannot hide by dropping its class");
        assert!(error.contains("missing its native class"), "{error}");
    }

    #[test]
    fn terminal_receipt_rejects_missing_owned_identities_beside_user_native_classes() {
        let occurrence_id =
            PreparedMathOccurrenceId::indexed(DiagramFamilyId::FLOWCHART, "node-label", 0);
        let projection = r#"<g><path d="M0 0h1"/></g>"#;
        let evidence = available_evidence(occurrence_id.clone(), projection, 1);
        let occurrence = terminal_occurrence(&occurrence_id, projection, 0);
        let identity = format!(
            r#" data-merman-prepared-math-occurrence="{}""#,
            occurrence_id.as_str()
        );
        for missing in [
            occurrence.replace(&identity, ""),
            occurrence
                .replace(&identity, "")
                .replace(PREPARED_MATH_NATIVE_CLASS_ATTRIBUTE, ""),
            String::new(),
        ] {
            let svg = format!(r#"<svg><g class="merman-prepared-math-native"/>{missing}</svg>"#);
            let error = PreparedMathTerminalReceipt::from_terminal_svg(&svg, &evidence)
                .expect_err("user classes cannot replace a missing renderer-owned occurrence");

            assert!(error.contains("missing occurrence"), "{error}");
        }
    }

    #[test]
    fn terminal_receipt_rejects_missing_duplicate_unavailable_and_mismatched_occurrences() {
        let occurrence_id =
            PreparedMathOccurrenceId::indexed(DiagramFamilyId::FLOWCHART, "node-label", 0);
        let projection = r#"<g data-merman-prepared-math-width="8" data-merman-prepared-math-height="9"><path d="M0 0h1"/></g>"#;
        let evidence = available_evidence(occurrence_id.clone(), projection, 1);

        let error = PreparedMathTerminalReceipt::from_terminal_svg("<svg/>", &evidence)
            .expect_err("missing occurrence must fail closed");
        assert!(error.contains("missing occurrence"), "{error}");

        let occurrence = terminal_occurrence(&occurrence_id, projection, 0);
        let repeated = terminal_occurrence(&occurrence_id, projection, 1);
        let duplicated = format!(r#"<svg>{occurrence}{repeated}</svg>"#);
        let error = PreparedMathTerminalReceipt::from_terminal_svg(&duplicated, &evidence)
            .expect_err("unexpected duplicate occurrence must fail closed");
        assert!(error.contains("duplicate occurrence"), "{error}");

        let unavailable = PreparedMathEvidenceLease::new(
            vec![PreparedMathExpectation::unavailable(
                occurrence_id.clone(),
                1,
            )],
            Vec::new(),
        );
        let error = PreparedMathTerminalReceipt::from_terminal_svg("<svg/>", &unavailable)
            .expect_err("native-unavailable occurrence must fail closed");
        assert!(error.contains("native-unavailable"), "{error}");

        let mismatched = terminal_occurrence(
            &occurrence_id,
            r#"<g data-merman-prepared-math-width="8" data-merman-prepared-math-height="9"><rect/></g>"#,
            0,
        );
        let error = PreparedMathTerminalReceipt::from_terminal_svg(
            &format!("<svg>{mismatched}</svg>"),
            &evidence,
        )
        .expect_err("mismatched projection must fail closed");
        assert!(error.contains("mismatched projection"), "{error}");
    }

    #[test]
    fn terminal_receipt_requires_one_root_definition_per_visible_instance() {
        let occurrence_id =
            PreparedMathOccurrenceId::indexed(DiagramFamilyId::FLOWCHART, "node-label", 0);
        let projection = r#"<g><path d="M0 0h1"/></g>"#;
        let evidence = available_evidence(occurrence_id.clone(), projection, 1);
        let valid = format!(
            "<svg>{}</svg>",
            terminal_occurrence(&occurrence_id, projection, 0)
        );
        PreparedMathTerminalReceipt::from_terminal_svg(&valid, &evidence).unwrap();
        for invalid in [
            valid.replace(r##"href="#math-0""##, r##"href="#missing""##),
            valid
                .replace("<defs>", "<g><defs>")
                .replace("</defs>", "</defs></g>"),
            valid.replace("</svg>", r##"<use href="#math-0"/></svg>"##),
            valid.replace(
                "</svg>",
                r##"<use xmlns:xlink="http://www.w3.org/1999/xlink" xlink:href="#math-0"/></svg>"##,
            ),
            valid.replace("</svg>", r#"<g id="math-0"/></svg>"#),
            valid.replace(r#"id="math-0""#, r#"id="math-0" transform="scale(0)""#),
            valid.replace("<defs>", r#"<defs opacity="0">"#),
            valid
                .replace("<use ", "<defs><use ")
                .replace("/></svg>", "/></defs></svg>"),
            format!(
                r#"<svg><g class="merman-prepared-math-native" data-merman-prepared-math-occurrence="{}">{projection}</g></svg>"#,
                occurrence_id.as_str(),
            ),
        ] {
            assert!(
                PreparedMathTerminalReceipt::from_terminal_svg(&invalid, &evidence).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn snapshot_and_terminal_receipt_reject_namespaced_ids_shadowing_math_definitions() {
        use crate::math::PreparedMathCarrierSnapshot;
        use crate::resources::{OperationWorkMeter, RenderResourcePolicy};

        let occurrence =
            PreparedMathOccurrenceId::indexed(DiagramFamilyId::FLOWCHART, "node-label", 0);
        let projection = r#"<g><path d="M0 0h1"/></g>"#;
        let evidence = available_evidence(occurrence.clone(), projection, 1);
        let valid = format!(
            concat!(
                r#"<svg xmlns="http://www.w3.org/2000/svg"><defs>"#,
                r#"<clipPath id="math-clip"><rect width="10" height="10"/></clipPath>"#,
                r#"<g id="merman-prepared-math-0">{}</g></defs>"#,
                r#"<g clip-path="url(#math-clip)"><use class="merman-prepared-math-native" "#,
                r##"data-merman-prepared-math-occurrence="{}" href="#merman-prepared-math-0"/></g></svg>"##,
            ),
            projection,
            occurrence.as_str(),
        );
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let snapshot = PreparedMathCarrierSnapshot::capture(&valid, &work, false).unwrap();
        assert!(
            PreparedMathTerminalReceipt::from_terminal_svg(&valid, &evidence)
                .unwrap()
                .is_some()
        );

        for id in ["math-clip", "merman-prepared-math-0"] {
            for attribute in [
                format!(r#"xml:id="{id}""#),
                format!(r#"xmlns:q="urn:host" q:id="{id}""#),
            ] {
                let shadowed = valid.replace("<defs>", &format!("<defs><g {attribute}/>"));
                let error = snapshot.verify(&shadowed, &work).unwrap_err();
                assert!(
                    error.to_string().contains(&format!("`#{id}` is ambiguous")),
                    "{error}"
                );
                let error = PreparedMathTerminalReceipt::from_terminal_svg(&shadowed, &evidence)
                    .unwrap_err();
                assert!(
                    error.contains(&format!("duplicate prepared-math SVG id `{id}`")),
                    "{error}"
                );
            }
        }
    }

    #[test]
    fn terminal_receipt_follows_svg_use_target_precedence() {
        let occurrence =
            PreparedMathOccurrenceId::indexed(DiagramFamilyId::FLOWCHART, "node-label", 0);
        let projection = r#"<g><path d="M0 0h1"/></g>"#;
        let evidence = available_evidence(occurrence.clone(), projection, 1);
        let valid = format!(
            "<svg xmlns:xlink=\"http://www.w3.org/1999/xlink\">{}</svg>",
            terminal_occurrence(&occurrence, projection, 0)
        );
        for href in [
            r##"href="#math-0" xlink:href="#missing""##,
            r##"xlink:href="#missing" href="#math-0""##,
            r##"xml:href="#missing" href="#math-0""##,
            r##"xlink:href="#math-0""##,
        ] {
            let svg = valid.replace(r##"href="#math-0""##, href);
            PreparedMathTerminalReceipt::from_terminal_svg(&svg, &evidence).unwrap();
        }
        for href in [
            r##"href="#missing" xlink:href="#math-0""##,
            r##"xml:href="#math-0""##,
            r##"xmlns:s="http://www.w3.org/2000/svg" s:href="#math-0""##,
            r##"xmlns:q="urn:other" q:href="#math-0""##,
        ] {
            let svg = valid.replace(r##"href="#math-0""##, href);
            assert!(
                PreparedMathTerminalReceipt::from_terminal_svg(&svg, &evidence).is_err(),
                "{href}"
            );
        }
    }

    #[test]
    fn terminal_receipt_rejects_namespace_context_mutations_without_changed_bytes() {
        let occurrence =
            PreparedMathOccurrenceId::indexed(DiagramFamilyId::FLOWCHART, "node-label", 0);
        let projection = r#"<g><path d="M0 0h1"/></g>"#;
        let evidence = available_evidence(occurrence.clone(), projection, 1);
        let valid = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg">{}</svg>"#,
            terminal_occurrence(&occurrence, projection, 0),
        );
        PreparedMathTerminalReceipt::from_terminal_svg(&valid, &evidence).unwrap();
        for changed in [
            valid.replace("<defs>", r#"<defs xmlns="urn:other">"#),
            valid.replace(r#"id="math-0""#, r#"id="math-0" xmlns="urn:other""#),
            valid.replace("<use ", r#"<use xmlns="urn:other" "#),
            valid.replace("<defs>", r#"<defs xmlns:q="urn:other">"#),
        ] {
            assert!(
                PreparedMathTerminalReceipt::from_terminal_svg(&changed, &evidence).is_err(),
                "{changed}",
            );
        }
    }

    #[test]
    fn terminal_receipt_rejects_indirect_copies_of_owned_instances() {
        let occurrence =
            PreparedMathOccurrenceId::indexed(DiagramFamilyId::FLOWCHART, "node-label", 0);
        let projection = r#"<g><path d="M0 0h1"/></g>"#;
        let evidence = available_evidence(occurrence.clone(), projection, 1);
        let valid = format!(
            "<svg>{}</svg>",
            terminal_occurrence(&occurrence, projection, 0)
        );
        let carrier = valid
            .replace("<use ", r#"<g id="carrier"><use "#)
            .replace("/></svg>", "/></g></svg>");
        PreparedMathTerminalReceipt::from_terminal_svg(&carrier, &evidence).unwrap();
        for href in [
            r##"href="#carrier""##,
            r##"xmlns:xlink="http://www.w3.org/1999/xlink" xlink:href="#carrier""##,
        ] {
            let copied = carrier.replace("</svg>", &format!("<use {href} x=\"20\"/></svg>"));
            assert!(
                PreparedMathTerminalReceipt::from_terminal_svg(&copied, &evidence).is_err(),
                "{copied}",
            );
        }
        let ignored = carrier.replace("</svg>", r##"<use xml:href="#carrier"/></svg>"##);
        PreparedMathTerminalReceipt::from_terminal_svg(&ignored, &evidence).unwrap();
        let identified = valid.replace("<use ", r#"<use id="instance" "#);
        let copied = identified.replace("</svg>", r##"<use href="#instance"/></svg>"##);
        assert!(PreparedMathTerminalReceipt::from_terminal_svg(&copied, &evidence).is_err());
    }

    #[test]
    fn terminal_receipt_rejects_duplicate_renderer_occurrence_identities() {
        let occurrence_id =
            PreparedMathOccurrenceId::indexed(DiagramFamilyId::FLOWCHART, "node-label", 0);
        let projection = r#"<g data-merman-prepared-math-width="8" data-merman-prepared-math-height="9"><path d="M0 0h1"/></g>"#;
        let fingerprint = PreparedMathProjectionFingerprint::from_projection(projection);
        let evidence = PreparedMathEvidenceLease::new(
            vec![
                PreparedMathExpectation::available(occurrence_id.clone(), fingerprint, 1),
                PreparedMathExpectation::available(occurrence_id, fingerprint, 1),
            ],
            Vec::new(),
        );

        let error = PreparedMathTerminalReceipt::from_terminal_svg("<svg/>", &evidence)
            .expect_err("duplicate renderer occurrence identities must fail closed");

        assert!(error.contains("duplicate occurrence identity"), "{error}");
    }
}
