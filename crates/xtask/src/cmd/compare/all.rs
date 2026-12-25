//! Compare all diagram SVGs under fixtures.

use crate::XtaskError;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::diagrams::compare_diagram_request;
use super::{
    AcceptedResidualPolicy, BrowserTextLayoutReceiptKey, CompareEvidence, CompareRequest,
    CompareRunResult, RootDeltaReportLimit, UpstreamDomDriftPolicy,
    diagram_has_browser_text_layout_residuals, diagram_supports_root_delta_report, dom_mode_label,
    parse_root_delta_report_limit,
};

pub(crate) fn compare_all_svgs(args: Vec<String>) -> Result<(), XtaskError> {
    let options = CompareAllOptions::parse(args)?;
    let diagram_selection = CompareAllDiagramSelection::from_options(&options)?;
    compare_selected_diagram_svgs(options, diagram_selection)
}

fn compare_selected_diagram_svgs(
    options: CompareAllOptions,
    diagram_selection: CompareAllDiagramSelection,
) -> Result<(), XtaskError> {
    let compare_dir = crate::cmd::target_root().join("compare");
    fs::create_dir_all(&compare_dir).map_err(|source| XtaskError::WriteFile {
        path: compare_dir.display().to_string(),
        source,
    })?;
    let diagrams = diagram_selection.diagrams;

    let invocation_options = options.invocation_options();
    let expected_browser_text_layout_receipt_keys =
        options.expected_browser_text_layout_receipt_keys()?;
    let mut failures = CompareAllFailures::new(&options, expected_browser_text_layout_receipt_keys);

    for diagram in diagrams {
        println!("\n== compare {diagram} ==");

        let DiagramCompareInvocation {
            request,
            report_path,
        } = invocation_options.for_diagram(diagram, &compare_dir);

        failures.record(
            diagram,
            compare_diagram_request(diagram, request),
            report_path.as_deref(),
        );
    }

    failures.finish()
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct CompareAllOptions {
    check_dom: bool,
    dom_mode: Option<String>,
    dom_modes: Vec<crate::svgdom::DomMode>,
    dom_decimals: Option<u32>,
    filter: Option<String>,
    upstream_dom_drift_policy: UpstreamDomDriftPolicy,
    report_root: bool,
    root_report_limit: Option<RootDeltaReportLimit>,
    only_diagrams: Vec<String>,
    skip_diagrams: Vec<String>,
}

impl CompareAllOptions {
    fn parse(args: Vec<String>) -> Result<Self, XtaskError> {
        let mut options = Self::default();

        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--check-dom" => options.check_dom = true,
                "--dom-mode" => {
                    i += 1;
                    let mode = args
                        .get(i)
                        .ok_or(XtaskError::Usage)?
                        .parse::<crate::svgdom::DomMode>()
                        .map_err(|_| XtaskError::Usage)?;
                    options.dom_mode = Some(mode.to_string());
                }
                "--dom-modes" => {
                    if !options.dom_modes.is_empty() {
                        return Err(XtaskError::Usage);
                    }
                    i += 1;
                    options.dom_modes = parse_dom_modes(args.get(i).map(String::as_str))?;
                }
                "--dom-decimals" => {
                    i += 1;
                    options.dom_decimals = args.get(i).and_then(|s| s.trim().parse::<u32>().ok());
                }
                "--filter" => {
                    i += 1;
                    options.filter = args.get(i).map(|s| s.to_string());
                }
                "--diagnostic-browser-text-layout" => {
                    options.upstream_dom_drift_policy =
                        UpstreamDomDriftPolicy::ExactBrowserTextLayoutReceipts;
                }
                "--report-root" => options.report_root = true,
                "--report-root-all" => {
                    options.report_root = true;
                    options.root_report_limit = Some(RootDeltaReportLimit::All);
                }
                "--report-root-limit" => {
                    i += 1;
                    options.report_root = true;
                    options.root_report_limit = Some(parse_root_delta_report_limit(
                        args.get(i).map(String::as_str),
                    )?);
                }
                "--diagram" => {
                    i += 1;
                    let diagram = args.get(i).ok_or(XtaskError::Usage)?.trim().to_string();
                    if !diagram.is_empty() {
                        options.only_diagrams.push(diagram);
                    }
                }
                "--skip" => {
                    i += 1;
                    let diagram = args.get(i).ok_or(XtaskError::Usage)?.trim().to_string();
                    if !diagram.is_empty() {
                        options.skip_diagrams.push(diagram);
                    }
                }
                "--help" | "-h" => return Err(XtaskError::Usage),
                _ => return Err(XtaskError::Usage),
            }
            i += 1;
        }
        if options.dom_mode.is_some() && !options.dom_modes.is_empty() {
            return Err(XtaskError::Usage);
        }
        Ok(options)
    }

    fn invocation_options(&self) -> CompareAllInvocationOptions<'_> {
        CompareAllInvocationOptions {
            check_dom: self.check_dom,
            dom_mode: self.dom_mode.as_deref(),
            dom_modes: &self.dom_modes,
            dom_decimals: self.dom_decimals,
            filter: self.filter.as_deref(),
            upstream_dom_drift_policy: self.upstream_dom_drift_policy,
            report_root: self.report_root,
            root_report_limit: self.root_report_limit,
        }
    }

    fn expected_browser_text_layout_receipt_keys(
        &self,
    ) -> Result<Option<BTreeSet<BrowserTextLayoutReceiptKey>>, XtaskError> {
        if !self.check_dom
            || self.upstream_dom_drift_policy
                != UpstreamDomDriftPolicy::ExactBrowserTextLayoutReceipts
            || self.filter.is_some()
            || !self.only_diagrams.is_empty()
            || !self.skip_diagrams.is_empty()
        {
            return Ok(None);
        }

        let modes = if !self.dom_modes.is_empty() {
            self.dom_modes.clone()
        } else if let Some(mode) = self.dom_mode.as_deref() {
            vec![
                mode.parse::<crate::svgdom::DomMode>()
                    .map_err(|_| XtaskError::Usage)?,
            ]
        } else {
            // Per-family default modes differ, so only explicit full-matrix mode selections can
            // prove that every selected catalog comparison was exercised.
            return Ok(None);
        };

        super::expected_browser_text_layout_receipt_keys(&modes)
            .map(Some)
            .map_err(XtaskError::SvgCompareFailed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CompareAllDiagramSelection {
    diagrams: Vec<&'static str>,
}

impl CompareAllDiagramSelection {
    fn from_options(options: &CompareAllOptions) -> Result<Self, XtaskError> {
        let mut diagrams: Vec<&'static str> = crate::cmd::primary_svg_matrix_diagrams().collect();

        if !options.only_diagrams.is_empty() {
            let only: Vec<String> = options
                .only_diagrams
                .iter()
                .map(|s| diagram_filter_key(s))
                .collect();
            diagrams.retain(|d| only.iter().any(|o| o == &diagram_filter_key(d)));
        }

        if !options.skip_diagrams.is_empty() {
            let skip: Vec<String> = options
                .skip_diagrams
                .iter()
                .map(|s| diagram_filter_key(s))
                .collect();
            diagrams.retain(|d| !skip.iter().any(|s| s == &diagram_filter_key(d)));
        }

        if diagrams.is_empty() {
            return Err(XtaskError::Usage);
        }

        Ok(Self { diagrams })
    }
}

#[derive(Debug)]
struct CompareAllFailures {
    skip_unmatched_filter_messages: bool,
    check_dom: bool,
    expected_browser_text_layout_receipt_keys: Option<BTreeSet<BrowserTextLayoutReceiptKey>>,
    evidence: CompareEvidence,
    failures: Vec<String>,
}

impl CompareAllFailures {
    fn new(
        options: &CompareAllOptions,
        expected_browser_text_layout_receipt_keys: Option<BTreeSet<BrowserTextLayoutReceiptKey>>,
    ) -> Self {
        Self {
            skip_unmatched_filter_messages: options.filter.is_some()
                && options.only_diagrams.is_empty(),
            check_dom: options.check_dom,
            expected_browser_text_layout_receipt_keys,
            evidence: CompareEvidence::default(),
            failures: Vec::new(),
        }
    }

    fn record(&mut self, diagram: &str, result: CompareRunResult, report_path: Option<&Path>) {
        let error = match result {
            Ok(evidence) => {
                self.evidence += evidence;
                return;
            }
            Err(failure) => {
                self.evidence += failure.evidence();
                failure.into_error()
            }
        };
        match error {
            err @ XtaskError::UnmatchedFixtureFilter { .. }
                if self.should_skip_unmatched_filter(&err) =>
            {
                println!("(skipped: {err})");
            }
            XtaskError::SvgCompareFailed(msg) => {
                self.record_svg_compare_failure(diagram, &msg, report_path);
            }
            err => self.failures.push(format!("{diagram}: {err}")),
        }
    }

    fn finish(mut self) -> Result<(), XtaskError> {
        self.failures.extend(
            self.evidence
                .gate_failures("compare-all selected families", self.check_dom),
        );
        if let Some(failure) = self.browser_text_layout_receipt_coverage_failure() {
            self.failures.push(failure);
        }

        if self.failures.is_empty() {
            Ok(())
        } else {
            Err(XtaskError::SvgCompareFailed(self.failures.join("\n")))
        }
    }

    fn record_svg_compare_failure(&mut self, diagram: &str, msg: &str, report_path: Option<&Path>) {
        let report = report_path
            .map(|path| format!("\nreport={}", path.display()))
            .unwrap_or_default();
        self.failures.push(format!(
            "{diagram}: {}{report}",
            XtaskError::SvgCompareFailed(msg.to_string())
        ));
    }

    fn should_skip_unmatched_filter(&self, error: &XtaskError) -> bool {
        self.skip_unmatched_filter_messages
            && matches!(error, XtaskError::UnmatchedFixtureFilter { .. })
    }

    fn browser_text_layout_receipt_coverage_failure(&self) -> Option<String> {
        let expected = self.expected_browser_text_layout_receipt_keys.as_ref()?;
        let encountered = self.evidence.encountered_browser_text_layout_receipt_keys();
        let missing = expected.difference(encountered).collect::<Vec<_>>();
        if missing.is_empty() {
            return None;
        }

        let preview = missing
            .iter()
            .take(20)
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let remainder = missing.len().saturating_sub(20);
        let suffix = if remainder > 0 {
            format!(", and {remainder} more")
        } else {
            String::new()
        };
        Some(format!(
            "browser text layout receipt coverage mismatch for the unfiltered compare-all run: expected={} encountered={} missing={} [{preview}{suffix}]; remove receipts for comparisons no longer in the matrix or restore the missing fixture/mode execution",
            expected.len(),
            encountered.len(),
            missing.len(),
        ))
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct CompareAllInvocationOptions<'a> {
    check_dom: bool,
    dom_mode: Option<&'a str>,
    dom_modes: &'a [crate::svgdom::DomMode],
    dom_decimals: Option<u32>,
    filter: Option<&'a str>,
    upstream_dom_drift_policy: UpstreamDomDriftPolicy,
    report_root: bool,
    root_report_limit: Option<RootDeltaReportLimit>,
}

impl CompareAllInvocationOptions<'_> {
    fn for_diagram(&self, diagram: &str, compare_dir: &Path) -> DiagramCompareInvocation {
        let report_mode = if self.dom_modes.is_empty() {
            self.dom_mode.map(dom_mode_slug)
        } else if self.dom_modes.contains(&crate::svgdom::DomMode::ParityRoot) {
            Some("parity_root".to_string())
        } else {
            Some(
                self.dom_modes
                    .iter()
                    .map(|mode| dom_mode_slug(dom_mode_label(*mode)))
                    .collect::<Vec<_>>()
                    .join("_"),
            )
        };
        let report_path = report_mode.and_then(|mode| {
            (!mode.is_empty()).then(|| compare_dir.join(format!("{diagram}_report_{mode}.md")))
        });
        let supports_root_report = diagram_supports_root_delta_report(diagram);
        let upstream_dom_drift_policy = if self.upstream_dom_drift_policy
            == UpstreamDomDriftPolicy::ExactBrowserTextLayoutReceipts
            && diagram_has_browser_text_layout_residuals(diagram)
        {
            UpstreamDomDriftPolicy::ExactBrowserTextLayoutReceipts
        } else {
            UpstreamDomDriftPolicy::Blocking
        };
        let request = CompareRequest {
            out_path: report_path.clone(),
            filter: self.filter.map(str::to_string),
            check_dom: self.check_dom,
            dom_mode: self.dom_mode.map(str::to_string),
            dom_modes: self.dom_modes.to_vec(),
            dom_decimals: self.dom_decimals,
            report_root: self.report_root && supports_root_report,
            root_report_limit: supports_root_report
                .then_some(self.root_report_limit)
                .flatten(),
            accepted_residual_policy: if matches!(
                diagram,
                "c4" | "class" | "error" | "ishikawa" | "venn"
            ) {
                AcceptedResidualPolicy::ScopedDomEvidenceCatalog
            } else {
                AcceptedResidualPolicy::None
            },
            upstream_dom_drift_policy,
        };

        DiagramCompareInvocation {
            request,
            report_path,
        }
    }
}

fn parse_dom_modes(value: Option<&str>) -> Result<Vec<crate::svgdom::DomMode>, XtaskError> {
    let value = value.ok_or(XtaskError::Usage)?;
    let mut modes = Vec::new();
    for raw in value.split(',') {
        let mode = raw
            .parse::<crate::svgdom::DomMode>()
            .map_err(|_| XtaskError::Usage)?;
        if modes.contains(&mode) {
            return Err(XtaskError::Usage);
        }
        modes.push(mode);
    }
    if modes.is_empty() {
        Err(XtaskError::Usage)
    } else {
        Ok(modes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DiagramCompareInvocation {
    request: CompareRequest,
    report_path: Option<PathBuf>,
}

fn dom_mode_slug(mode: &str) -> String {
    let mut out = String::with_capacity(mode.len());
    let mut prev_underscore = false;
    for ch in mode.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            prev_underscore = false;
            out.push(ch.to_ascii_lowercase());
        } else {
            if prev_underscore {
                continue;
            }
            prev_underscore = true;
            out.push('_');
        }
    }
    out.trim_matches('_').to_string()
}

fn diagram_filter_key(diagram: &str) -> String {
    match diagram.trim().to_ascii_lowercase().as_str() {
        "tree-view" | "treeview" => "treeview".to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::compare::CompareRunFailure;

    #[test]
    fn diagram_filter_key_accepts_tree_view_aliases() {
        assert_eq!(diagram_filter_key("treeView"), "treeview");
        assert_eq!(diagram_filter_key("tree-view"), "treeview");
        assert_eq!(diagram_filter_key("eventmodeling"), "eventmodeling");
    }

    #[test]
    fn compare_all_options_parse_common_flags_with_deterministic_measurement() {
        let options = CompareAllOptions::parse(vec![
            "--check-dom".to_string(),
            "--dom-mode".to_string(),
            " parity-root ".to_string(),
            "--dom-decimals".to_string(),
            "nope".to_string(),
            "--filter".to_string(),
            "upstream_info_spec".to_string(),
            "--diagnostic-browser-text-layout".to_string(),
            "--report-root-limit".to_string(),
            "7".to_string(),
            "--diagram".to_string(),
            "tree-view".to_string(),
            "--skip".to_string(),
            "er".to_string(),
        ])
        .expect("options should parse");

        assert!(options.check_dom);
        assert_eq!(options.dom_mode.as_deref(), Some("parity-root"));
        assert_eq!(options.dom_decimals, None);
        assert_eq!(options.filter.as_deref(), Some("upstream_info_spec"));
        assert_eq!(
            options.upstream_dom_drift_policy,
            UpstreamDomDriftPolicy::ExactBrowserTextLayoutReceipts
        );
        assert!(options.report_root);
        assert_eq!(
            options.root_report_limit,
            Some(RootDeltaReportLimit::Top(7))
        );
        assert_eq!(options.only_diagrams, ["tree-view"]);
        assert_eq!(options.skip_diagrams, ["er"]);
    }

    #[test]
    fn compare_all_options_reject_missing_required_values_for_strict_flags() {
        assert!(CompareAllOptions::parse(vec!["--diagram".to_string()]).is_err());
        assert!(CompareAllOptions::parse(vec!["--skip".to_string()]).is_err());
        assert!(CompareAllOptions::parse(vec!["--report-root-limit".to_string()]).is_err());
        assert!(CompareAllOptions::parse(vec!["--dom-modes".to_string()]).is_err());
    }

    #[test]
    fn compare_all_options_parse_one_render_dom_suite() {
        let options = CompareAllOptions::parse(vec![
            "--check-dom".to_string(),
            "--dom-modes".to_string(),
            "structure, parity, parity-root".to_string(),
        ])
        .expect("DOM suite should parse");

        assert_eq!(
            options.dom_modes,
            [
                crate::svgdom::DomMode::Structure,
                crate::svgdom::DomMode::Parity,
                crate::svgdom::DomMode::ParityRoot,
            ]
        );
        assert!(options.dom_mode.is_none());
    }

    #[test]
    fn compare_all_options_reject_conflicting_or_ambiguous_dom_suites() {
        assert!(
            CompareAllOptions::parse(vec![
                "--dom-mode".to_string(),
                "parity".to_string(),
                "--dom-modes".to_string(),
                "structure,parity".to_string(),
            ])
            .is_err()
        );
        assert!(
            CompareAllOptions::parse(vec!["--dom-modes".to_string(), "parity,parity".to_string(),])
                .is_err()
        );
        assert!(
            CompareAllOptions::parse(vec![
                "--dom-modes".to_string(),
                "structure,unknown".to_string(),
            ])
            .is_err()
        );
        assert!(
            CompareAllOptions::parse(vec!["--dom-mode".to_string(), "unknown".to_string(),])
                .is_err()
        );
    }

    #[test]
    fn compare_all_root_mode_uses_the_blocking_contract_without_an_acceptance_policy() {
        let global = CompareAllOptions {
            check_dom: true,
            dom_mode: Some("parity_root".to_string()),
            ..Default::default()
        };
        assert_eq!(
            global
                .invocation_options()
                .for_diagram("flowchart", Path::new("target/compare"))
                .request
                .accepted_residual_policy,
            AcceptedResidualPolicy::None
        );

        let filtered = CompareAllOptions {
            filter: Some("smoke".to_string()),
            ..global
        };
        assert_eq!(
            filtered
                .invocation_options()
                .for_diagram("flowchart", Path::new("target/compare"))
                .request
                .accepted_residual_policy,
            AcceptedResidualPolicy::None
        );
    }

    #[test]
    fn structure_policy_metadata_is_family_specific() {
        let options = CompareAllOptions {
            check_dom: true,
            dom_mode: Some("structure".to_string()),
            ..Default::default()
        };
        let invocation = options.invocation_options();
        let compare_dir = Path::new("target/compare");

        assert_eq!(
            invocation
                .for_diagram("sequence", compare_dir)
                .request
                .accepted_residual_policy,
            AcceptedResidualPolicy::None
        );
        assert_eq!(
            invocation
                .for_diagram("quadrantchart", compare_dir)
                .request
                .accepted_residual_policy,
            AcceptedResidualPolicy::None
        );
        assert_eq!(
            invocation
                .for_diagram("info", compare_dir)
                .request
                .accepted_residual_policy,
            AcceptedResidualPolicy::None
        );
        assert_eq!(
            invocation
                .for_diagram("ishikawa", compare_dir)
                .request
                .accepted_residual_policy,
            AcceptedResidualPolicy::ScopedDomEvidenceCatalog
        );
        assert_eq!(
            invocation
                .for_diagram("c4", compare_dir)
                .request
                .accepted_residual_policy,
            AcceptedResidualPolicy::ScopedDomEvidenceCatalog
        );
        assert_eq!(
            invocation
                .for_diagram("class", compare_dir)
                .request
                .accepted_residual_policy,
            AcceptedResidualPolicy::ScopedDomEvidenceCatalog
        );
    }

    #[test]
    fn browser_text_layout_drift_is_diagnostic_only_for_source_backed_families() {
        let options = CompareAllOptions {
            upstream_dom_drift_policy: UpstreamDomDriftPolicy::ExactBrowserTextLayoutReceipts,
            ..Default::default()
        };
        let invocation = options.invocation_options();
        let compare_dir = Path::new("target/compare");

        for diagram in [
            "architecture",
            "class",
            "flowchart",
            "gantt",
            "journey",
            "sequence",
            "state",
            "timeline",
            "treemap",
        ] {
            assert_eq!(
                invocation
                    .for_diagram(diagram, compare_dir)
                    .request
                    .upstream_dom_drift_policy,
                UpstreamDomDriftPolicy::ExactBrowserTextLayoutReceipts,
                "diagram={diagram}"
            );
        }
        for diagram in ["info", "requirement", "treeView"] {
            assert_eq!(
                invocation
                    .for_diagram(diagram, compare_dir)
                    .request
                    .upstream_dom_drift_policy,
                UpstreamDomDriftPolicy::Blocking,
                "diagram={diagram}"
            );
        }
    }

    #[test]
    fn full_explicit_dom_suite_requires_every_browser_text_receipt_comparison() {
        let options = CompareAllOptions {
            check_dom: true,
            dom_modes: vec![
                crate::svgdom::DomMode::Structure,
                crate::svgdom::DomMode::Parity,
                crate::svgdom::DomMode::ParityRoot,
            ],
            upstream_dom_drift_policy: UpstreamDomDriftPolicy::ExactBrowserTextLayoutReceipts,
            ..Default::default()
        };

        let expected = options
            .expected_browser_text_layout_receipt_keys()
            .expect("receipt catalog should load")
            .expect("full explicit suite should require receipt coverage");
        let expected_count = expected.len();

        let failures = CompareAllFailures::new(&options, Some(expected));
        let failure = failures
            .browser_text_layout_receipt_coverage_failure()
            .expect("missing receipt comparisons must fail");
        let expected_failure = format!(
            "expected={} encountered=0 missing={}",
            expected_count, expected_count
        );
        assert!(failure.contains(&expected_failure), "{failure}");
    }

    #[test]
    fn receipt_coverage_compares_exact_fixture_mode_identities() {
        let options = CompareAllOptions::default();
        let first =
            BrowserTextLayoutReceiptKey::new("sequence", "first", crate::svgdom::DomMode::Parity);
        let second =
            BrowserTextLayoutReceiptKey::new("sequence", "second", crate::svgdom::DomMode::Parity);
        let mut failures = CompareAllFailures::new(
            &options,
            Some(BTreeSet::from([first.clone(), second.clone()])),
        );
        failures
            .evidence
            .record_encountered_browser_text_layout_receipt_key(first.clone());

        let failure = failures
            .browser_text_layout_receipt_coverage_failure()
            .expect("one missing identity must fail");
        assert!(failure.contains("expected=2 encountered=1 missing=1"));
        assert!(!failure.contains(&first.to_string()), "{failure}");
        assert!(failure.contains(&second.to_string()), "{failure}");
    }

    #[test]
    fn filtered_or_family_scoped_runs_do_not_require_global_receipt_consumption() {
        for options in [
            CompareAllOptions {
                check_dom: true,
                dom_mode: Some("parity".to_string()),
                filter: Some("smoke".to_string()),
                upstream_dom_drift_policy: UpstreamDomDriftPolicy::ExactBrowserTextLayoutReceipts,
                ..Default::default()
            },
            CompareAllOptions {
                check_dom: true,
                dom_mode: Some("parity".to_string()),
                only_diagrams: vec!["sequence".to_string()],
                upstream_dom_drift_policy: UpstreamDomDriftPolicy::ExactBrowserTextLayoutReceipts,
                ..Default::default()
            },
        ] {
            assert_eq!(
                options
                    .expected_browser_text_layout_receipt_keys()
                    .expect("scoped run should not read the catalog"),
                None
            );
        }
    }

    #[test]
    fn compare_all_failures_skip_unmatched_filter_only_for_global_filtered_runs() {
        let unmatched = XtaskError::UnmatchedFixtureFilter {
            fixtures_dir: "fixtures".to_string(),
        };
        let other = XtaskError::SvgCompareFailed("no .mmd fixtures matched under fixtures".into());
        let global_options = CompareAllOptions {
            filter: Some("missing".to_string()),
            ..Default::default()
        };
        let global = CompareAllFailures::new(&global_options, None);
        assert!(global.should_skip_unmatched_filter(&unmatched));
        assert!(!global.should_skip_unmatched_filter(&other));

        let targeted_options = CompareAllOptions {
            filter: Some("missing".to_string()),
            only_diagrams: vec!["info".to_string()],
            ..Default::default()
        };
        let targeted = CompareAllFailures::new(&targeted_options, None);
        assert!(!targeted.should_skip_unmatched_filter(&unmatched));
    }

    #[test]
    fn compare_all_failures_records_plain_svg_compare_failures() {
        let options = CompareAllOptions::default();
        let mut failures = CompareAllFailures::new(&options, None);

        failures.record(
            "info",
            Err(CompareRunFailure::without_evidence(
                XtaskError::SvgCompareFailed("dom mismatch".to_string()),
            )),
            None,
        );

        assert_eq!(
            failures.failures,
            ["info: svg compare failed:\ndom mismatch"]
        );

        let mut failures = CompareAllFailures::new(&options, None);
        failures.record(
            "info",
            Err(CompareRunFailure::without_evidence(
                XtaskError::SvgCompareFailed("dom mismatch".to_string()),
            )),
            Some(Path::new("target/compare/info_structure.md")),
        );

        assert_eq!(
            failures.failures,
            ["info: svg compare failed:\ndom mismatch\nreport=target/compare/info_structure.md"]
        );
    }

    #[test]
    fn compare_all_failures_rejects_sequence_dom_mismatches() {
        let former_residuals = [
            (
                "upstream_cypress_sequencediagram_spec_should_render_long_notes_wrapped_inline_left_of_actor_026",
                "dom mismatch for upstream_cypress_sequencediagram_spec_should_render_long_notes_wrapped_inline_left_of_actor_026: upstream=a local=b (svg/g[16]: child count mismatch upstream=9 local=8)",
            ),
            (
                "upstream_cypress_sequencediagram_v2_spec_should_render_wrapped_long_notes_left_of_control_019",
                "dom mismatch for upstream_cypress_sequencediagram_v2_spec_should_render_wrapped_long_notes_left_of_control_019: upstream=a local=b (svg/g[20]: child count mismatch upstream=9 local=8)",
            ),
            (
                "upstream_docs_diagrams_mermaid_api_sequence",
                "dom mismatch for upstream_docs_diagrams_mermaid_api_sequence: upstream=a local=b (svg/g[61]/text[9]: attr `class` mismatch upstream=`sectionTitle` local=`loopText`; additional DOM differences (2): svg/g[61]/text[9]: child count mismatch upstream=0 local=1 | svg/g[61]: child count mismatch upstream=10 local=11)",
            ),
        ];

        for mode in ["structure", "parity"] {
            for (stem, msg) in former_residuals {
                let options = CompareAllOptions {
                    check_dom: true,
                    dom_mode: Some(mode.to_string()),
                    ..Default::default()
                };
                let mut failures = CompareAllFailures::new(&options, None);
                failures.record(
                    "sequence",
                    Err(CompareRunFailure::without_evidence(
                        XtaskError::SvgCompareFailed(msg.to_string()),
                    )),
                    Some(Path::new("target/compare/sequence_report.md")),
                );

                let error = failures
                    .finish()
                    .expect_err("former Sequence DOM residuals must remain actionable");
                assert!(error.to_string().contains(stem), "mode={mode}, stem={stem}");
            }
        }
    }

    #[test]
    fn compare_all_rejects_a_filter_whose_only_match_is_skipped() {
        let error = compare_all_svgs(vec![
            "--filter".to_string(),
            "stress_end_keyword_016".to_string(),
            "--check-dom".to_string(),
        ])
        .expect_err("compare-all must not turn unmatched families plus one skip into success");
        let message = error.to_string();

        assert!(
            message.contains("no canonical typed render evidence for sequence"),
            "{message}"
        );
        assert!(
            message
                .contains("no canonical typed render evidence for compare-all selected families"),
            "{message}"
        );
        assert!(
            message.contains(
                "--check-dom produced no raw/source SVG-DOM or SVG-byte comparison evidence for compare-all selected families"
            ),
            "{message}"
        );
    }

    #[test]
    fn compare_all_diagram_selection_applies_only_and_skip_aliases() {
        let options = CompareAllOptions {
            only_diagrams: vec!["tree-view".to_string(), "info".to_string()],
            skip_diagrams: vec!["info".to_string()],
            ..Default::default()
        };

        let selection = CompareAllDiagramSelection::from_options(&options).expect("selection");

        assert_eq!(selection.diagrams, ["treeView"]);
    }

    #[test]
    fn compare_all_global_root_sweep_includes_every_primary_family() {
        let options = CompareAllOptions {
            check_dom: true,
            dom_mode: Some("parity-root".to_string()),
            ..Default::default()
        };
        let selection = CompareAllDiagramSelection::from_options(&options).expect("selection");

        let primary: Vec<&str> = crate::cmd::primary_svg_matrix_diagrams().collect();
        assert_eq!(selection.diagrams, primary);
        for diagram in ["treeView", "ishikawa", "eventmodeling"] {
            assert!(
                selection.diagrams.contains(&diagram),
                "global parity-root sweep must include {diagram}"
            );
        }
    }

    #[test]
    fn compare_all_diagram_selection_rejects_empty_result() {
        let options = CompareAllOptions {
            only_diagrams: vec!["not-a-diagram".to_string()],
            ..Default::default()
        };

        assert!(CompareAllDiagramSelection::from_options(&options).is_err());
    }

    #[test]
    fn root_report_support_covers_active_diagnostic_families() {
        for diagram in ["class", "timeline", "journey"] {
            assert!(
                diagram_supports_root_delta_report(diagram),
                "{diagram} should emit root delta reports through compare-all"
            );
        }
    }

    #[test]
    fn compare_invocation_builds_typed_request_and_mode_report_path() {
        let compare_dir = Path::new("target/compare");
        let expected_report = compare_dir.join("info_report_parity_root.md");
        let invocation = CompareAllInvocationOptions {
            check_dom: true,
            dom_mode: Some("parity-root"),
            dom_decimals: Some(3),
            filter: Some("upstream_info_spec"),
            ..Default::default()
        }
        .for_diagram("info", compare_dir);

        assert_eq!(
            invocation.report_path.as_deref(),
            Some(expected_report.as_path())
        );
        assert!(invocation.request.check_dom);
        assert_eq!(invocation.request.dom_mode.as_deref(), Some("parity-root"));
        assert_eq!(invocation.request.dom_decimals, Some(3));
        assert_eq!(
            invocation.request.filter.as_deref(),
            Some("upstream_info_spec")
        );
        assert_eq!(
            invocation.request.out_path.as_deref(),
            Some(expected_report.as_path())
        );
    }

    #[test]
    fn compare_invocation_projects_dom_suite_into_one_report_and_request() {
        let compare_dir = Path::new("target/compare");
        let modes = [
            crate::svgdom::DomMode::Structure,
            crate::svgdom::DomMode::Parity,
            crate::svgdom::DomMode::ParityRoot,
        ];
        let expected_report = compare_dir.join("info_report_parity_root.md");
        let invocation = CompareAllInvocationOptions {
            check_dom: true,
            dom_modes: &modes,
            ..Default::default()
        }
        .for_diagram("info", compare_dir);

        assert_eq!(invocation.request.dom_modes, modes);
        assert!(invocation.request.dom_mode.is_none());
        assert_eq!(
            invocation.report_path.as_deref(),
            Some(expected_report.as_path())
        );
    }

    #[test]
    fn compare_invocation_adds_root_report_args_only_for_supported_diagrams() {
        let compare_dir = Path::new("target/compare");
        let options = CompareAllInvocationOptions {
            report_root: true,
            root_report_limit: Some(RootDeltaReportLimit::Top(7)),
            ..Default::default()
        };

        let class = options.for_diagram("class", compare_dir).request;
        assert!(class.report_root);
        assert_eq!(class.root_report_limit, Some(RootDeltaReportLimit::Top(7)));
        let er = options.for_diagram("er", compare_dir).request;
        assert!(!er.report_root);
        assert_eq!(er.root_report_limit, None);
    }

    #[test]
    fn compare_invocation_propagates_all_root_report_limit() {
        let compare_dir = Path::new("target/compare");
        let invocation = CompareAllInvocationOptions {
            report_root: true,
            root_report_limit: Some(RootDeltaReportLimit::All),
            ..Default::default()
        }
        .for_diagram("timeline", compare_dir);

        assert!(invocation.request.report_root);
        assert_eq!(
            invocation.request.root_report_limit,
            Some(RootDeltaReportLimit::All)
        );
    }
}
