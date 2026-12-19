//! Opt-in diagnostics based on the admitted configuration and renderer evidence.
use crate::diagnostics::DiagnosticSink;
use crate::runtime::SharedWriter;
#[cfg(feature = "svg")]
use merman::svg::{RenderCapability, RenderError, SvgProfilePreference};
#[cfg(feature = "svg")]
use merman::{DiagramFamilyId, PresentationArtifact};

pub(crate) struct Explanation<'a> {
    pub(super) label: &'a str,
    pub(super) family: &'a str,
    pub(super) compat: &'static str,
    pub(super) source: &'static str,
    pub(super) requested_profile: &'static str,
}

impl Explanation<'_> {
    pub(super) fn emit(&self, stderr: &SharedWriter, backend: &str, profile: &str) {
        // Explicit diagnostics also apply when stdout implies quiet mode (mmdc).
        DiagnosticSink::new(false, stderr).info(format_args!(
            "layout explain [{}]: family={} compat={} backend={backend} source={} profile={profile} requested_profile={}",
            self.label, self.family, self.compat, self.source, self.requested_profile
        ));
    }
}

#[cfg(feature = "svg")]
impl<'a> Explanation<'a> {
    pub(super) fn graphical(
        label: &'a str,
        parsed: &PresentationArtifact,
        source: &str,
        cli_layout: Option<&str>,
        profile: Option<SvgProfilePreference>,
        control: &merman::OperationControl,
    ) -> Self {
        let metadata = parsed.metadata();
        Self {
            label,
            family: parsed
                .family_id()
                .map_or("unknown", DiagramFamilyId::as_str),
            compat: metadata.effective_config.compatibility_policy().as_str(),
            source: layout_source(metadata, source, cli_layout, control),
            requested_profile: match profile {
                Some(SvgProfilePreference::Auto) => "auto",
                Some(SvgProfilePreference::Parity) => "parity",
                Some(SvgProfilePreference::Compact) => "compact",
                Some(_) => "unknown",
                None => "n/a",
            },
        }
    }

    pub(super) fn rendered(
        &self,
        stderr: &SharedWriter,
        capabilities: &[RenderCapability],
        profile: &str,
    ) {
        // Fixed family routes require no optional layout capability.
        let backend = capabilities
            .iter()
            .find_map(|capability| layout_backend(*capability))
            .unwrap_or(match self.family {
                "mindmap" => "tidy-tree",
                "swimlane" => "swimlane",
                _ => "native",
            });
        let source = match (self.source, backend) {
            ("family-default", "shoal") => "prefer-shoal",
            // Fixed native layouts ignore site layout requests in legacy mode.
            (_, "native") => "family-default",
            _ => self.source,
        };
        Self { source, ..*self }.emit(stderr, backend, profile);
    }

    pub(super) fn failed(&self, stderr: &SharedWriter, error: &crate::error::CliError) {
        if let crate::error::CliError::Render(error) = error
            && let merman::RenderError::Svg(error) = error.as_ref()
        {
            match error {
                RenderError::UnsupportedLayoutBackend { backend, .. } => {
                    self.emit(stderr, backend, "n/a")
                }
                RenderError::MissingCapability { capability, .. } => {
                    if let Some(backend) = layout_backend(*capability) {
                        self.emit(stderr, backend, "n/a");
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(feature = "svg")]
fn layout_backend(capability: RenderCapability) -> Option<&'static str> {
    match capability {
        RenderCapability::LayoutCytoscape => Some("cose-bilkent"),
        _ => capability.id().strip_prefix("layout-"),
    }
}

#[cfg(feature = "svg")]
fn layout_source(
    metadata: &merman::model::presentation::PresentationMetadata,
    source: &str,
    cli_layout: Option<&str>,
    control: &merman::OperationControl,
) -> &'static str {
    let config = &metadata.effective_config;
    if metadata.diagram_type == "flowchart-elk" && config.compatibility_policy().is_mermaid_13() {
        return "diagram-type";
    }
    let namespace = merman::model::family::find_variant(&metadata.diagram_type)
        .and_then(|(family, _)| family.config)
        .map_or(metadata.diagram_type.as_str(), |section| section.namespace);
    let scoped = metadata.config.get_path(&[namespace, "layout"]);
    // The parser retains source-only config separately. Within each layer the family
    // key wins, even if it selects exactly the same value as the root key.
    if let Some(value) = scoped.or_else(|| metadata.config.get("layout")) {
        let Some(value) = value.as_str() else {
            return "unknown";
        };
        if config.get_str("layout") != Some(value) {
            return "unknown";
        }
        return authored_origin(
            source,
            scoped.map(|_| namespace),
            config.compatibility_policy(),
            control,
        );
    }
    if config.explicit_config_owns_path(&format!("{namespace}.layout"))
        && config.get_path(&[namespace, "layout"]).is_some()
    {
        "family-site-config"
    } else if cli_layout.is_some() {
        "cli-layout"
    } else if config.explicit_config_owns_path("layout") {
        "site-config"
    } else {
        "family-default"
    }
}

#[cfg(feature = "svg")]
fn authored_origin(
    source: &str,
    namespace: Option<&str>,
    compat: merman::CompatibilityPolicy,
    control: &merman::OperationControl,
) -> &'static str {
    use merman::SemanticSnapshotCapture;
    use merman::directives::{DirectiveRecoveryMode, directive_blocks_controlled};

    // The presentation metadata already establishes a source-owned layout. Only
    // request source spans if the directive scanner finds a possible second origin.
    let Ok(blocks) = directive_blocks_controlled(source, DirectiveRecoveryMode::Strict, control)
    else {
        return "unknown";
    };
    if blocks.is_empty() {
        return "frontmatter";
    }
    let Ok(capture) = merman::SemanticParser::new()
        .with_compatibility_policy(compat)
        .capture_diagram_recovery_snapshot_controlled_sync(source, control)
    else {
        return "unknown";
    };
    let evidence = match &capture {
        SemanticSnapshotCapture::Snapshot(snapshot) => snapshot.source_config(),
        SemanticSnapshotCapture::Failed { source_config, .. }
        | SemanticSnapshotCapture::Panicked { source_config, .. } => source_config,
    };
    let Some(frontmatter) = evidence.frontmatter() else {
        return "directive";
    };
    // Core removes frontmatter before scanning directives. In particular, quoted
    // directive examples inside YAML titles cannot own a source assignment.
    let span = frontmatter.full_span();
    let directive_owns_key = evidence.keys().iter().any(|key| {
        if (span.start..span.end).contains(&key.span().start) {
            return false;
        }
        match namespace {
            Some(section) => {
                key.matches_path(&[section, "layout"])
                    || (evidence.legacy_init_namespace() == Some(section)
                        && key.matches_path(&["config", "layout"]))
            }
            None => key.matches_path(&["layout"]),
        }
    });
    if directive_owns_key {
        "directive"
    } else {
        "frontmatter"
    }
}

/// JSON outputs carry no RenderEvidence. Ask the facade for its capability plan
/// without running a second layout or changing the streaming JSON writer.
#[cfg(feature = "svg")]
pub(crate) fn report_plan(
    renderer: &crate::config::ConfiguredRenderer,
    source: &str,
    label: &str,
    cli_layout: Option<&str>,
    control: &merman::OperationControl,
    stderr: &SharedWriter,
) {
    let Ok(Some(parsed)) = renderer
        .renderer
        .prepare_presentation(source, control.clone())
    else {
        return;
    };
    let explanation = Explanation::graphical(label, &parsed, source, cli_layout, None, control);
    match parsed.render(merman::RenderTarget::SvgPlan(renderer.svg.clone())) {
        Ok(merman::RenderOutput::SvgPlan(Some(plan))) => {
            explanation.rendered(stderr, plan.required_capabilities(), "n/a");
        }
        Err(error) => explanation.failed(stderr, &error.into()),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use crate::invocation::ResolvedInput;

    #[test]
    fn labels_omit_parents_and_escape_delimiters_and_terminal_controls() {
        let input = ResolvedInput::File("private/subdir/a]\n\u{1b}b.mmd".into());
        assert_eq!(input.explain_label(), r"a\]\n\u{1b}b.mmd");
        assert_eq!(ResolvedInput::Stdin.explain_label(), "<stdin>");
    }

    #[cfg(all(feature = "svg", feature = "diagram-flowchart"))]
    #[test]
    fn only_matching_init_assignments_own_the_parsed_layout() {
        let control = merman::OperationControl::new();
        let source = "---\nconfig:\n  flowchart:\n    layout: elk\n---\n%%{init: {layout:'elk'}}%%\n%%{initialize: {layout:'dagre'}}%%\nflowchart LR\nA-->B";
        assert_eq!(
            super::authored_origin(source, None, Default::default(), &control),
            "directive"
        );
        assert_eq!(
            super::authored_origin(source, Some("flowchart"), Default::default(), &control),
            "frontmatter"
        );
    }
}
