use crate::support;

use merman_ascii::{AsciiError, AsciiRenderOptions};
use merman_model::families::journey::{JourneyDiagramModel, JourneyTask};
use merman_model::families::timeline::{TimelineDiagramModel, TimelineTask};
use merman_model::presentation::RenderSemanticModel;
use support::{render_model, render_source};

fn timeline_task(section: &str, section_index: Option<usize>, task: &str) -> TimelineTask {
    TimelineTask {
        id: 0,
        section: section.to_string(),
        section_index,
        task_type: section.to_string(),
        task: task.to_string(),
        score: 0,
        events: Vec::new(),
    }
}

fn journey_task(section: &str, section_index: Option<usize>, task: &str) -> JourneyTask {
    JourneyTask {
        score: 3.0,
        score_is_nan: false,
        people: Vec::new(),
        section: section.to_string(),
        section_index,
        task_type: section.to_string(),
        task: task.to_string(),
    }
}

#[test]
fn timeline_duplicate_section_fixture_preserves_occurrence_ownership() {
    let rendered = render_source(include_str!(
        "../../../fixtures/timeline/timeline_stress_section_name_repeated.mmd"
    ));

    assert_eq!(
        rendered,
        concat!(
            "Repeated section names\nRepeated\n  2000\n",
            "--+---------------------------\n  +- First in repeated section\n",
            "Repeated\n  2001                              2002\n",
            "--+---------------------------------+------------\n",
            "  +- Second section with same name  +- Third task\n",
        )
    );
}

#[test]
fn journey_duplicate_sections_preserve_parser_occurrence_ownership() {
    let rendered = render_source(concat!(
        "journey\n",
        "title Repeated journey\n",
        "section Repeated\n",
        "  First: 5: Alice\n",
        "section Repeated\n",
        "  Second: 3: Bob\n",
    ));

    assert_eq!(
        rendered,
        concat!(
            "Repeated journey\nRepeated\nTask     Rating Actors\n----------------------\n",
            "First ***** 5/5 @Alice\nAverage 5.0/5\n",
            "Repeated\nTask      Rating Actors\n-----------------------\n",
            "Second ***oo 3/5 @Bob\nAverage 3.0/5\n",
        )
    );
}

#[test]
fn direct_models_disclose_unknown_and_unsectioned_tasks_once() {
    let timeline = TimelineDiagramModel {
        sections: vec!["Known".to_string()],
        tasks: vec![
            timeline_task("Known", Some(0), "Declared"),
            timeline_task("Missing", None, "Unknown"),
            timeline_task("", None, "Loose"),
        ],
        ..Default::default()
    };
    let timeline_rendered = render_model(
        &RenderSemanticModel::Timeline(timeline),
        &AsciiRenderOptions::ascii(),
    )
    .expect("Timeline orphan tasks should remain visible");

    let journey = JourneyDiagramModel {
        sections: vec!["Known".to_string()],
        tasks: vec![
            journey_task("Known", Some(0), "Declared"),
            journey_task("Missing", None, "Unknown"),
            journey_task("", None, "Loose"),
        ],
        ..Default::default()
    };
    let journey_rendered = render_model(
        &RenderSemanticModel::Journey(journey),
        &AsciiRenderOptions::ascii(),
    )
    .expect("Journey orphan tasks should remain visible");
    for output in [timeline_rendered, journey_rendered] {
        for label in ["Declared", "Unknown", "Loose", "Known", "Missing"] {
            assert_eq!(output.matches(label).count(), 1, "{output}");
        }
        let (orphans, declared) = output.split_once("Known").unwrap();
        assert!(orphans.contains("Unknown") && orphans.contains("Loose"));
        assert!(declared.contains("Declared"));
    }
}

#[test]
fn duplicate_direct_section_labels_require_an_occurrence_index() {
    let timeline = TimelineDiagramModel {
        sections: vec!["Repeated".to_string(), "Repeated".to_string()],
        tasks: vec![timeline_task("Repeated", None, "Ambiguous")],
        ..Default::default()
    };
    let error = render_model(
        &RenderSemanticModel::Timeline(timeline),
        &AsciiRenderOptions::ascii(),
    )
    .expect_err("duplicate Timeline labels cannot infer occurrence ownership");
    assert_eq!(
        error,
        AsciiError::UnsupportedFeature {
            diagram_type: "timeline",
            feature: "ambiguous section label without occurrence index",
        }
    );

    let journey = JourneyDiagramModel {
        sections: vec!["Repeated".to_string(), "Repeated".to_string()],
        tasks: vec![journey_task("Repeated", None, "Ambiguous")],
        ..Default::default()
    };
    let error = render_model(
        &RenderSemanticModel::Journey(journey),
        &AsciiRenderOptions::ascii(),
    )
    .expect_err("duplicate Journey labels cannot infer occurrence ownership");
    assert_eq!(
        error,
        AsciiError::UnsupportedFeature {
            diagram_type: "journey",
            feature: "ambiguous section label without occurrence index",
        }
    );
}

#[test]
fn explicit_section_occurrences_must_be_in_bounds_and_match_the_label() {
    let timeline = TimelineDiagramModel {
        sections: vec!["Known".to_string()],
        tasks: vec![timeline_task("Known", Some(1), "Out of bounds")],
        ..Default::default()
    };
    let error = render_model(
        &RenderSemanticModel::Timeline(timeline),
        &AsciiRenderOptions::ascii(),
    )
    .expect_err("out-of-bounds Timeline occurrence ownership must be rejected");
    assert_eq!(
        error,
        AsciiError::UnsupportedFeature {
            diagram_type: "timeline",
            feature: "section occurrence index outside declared sections",
        }
    );

    let journey = JourneyDiagramModel {
        sections: vec!["Known".to_string()],
        tasks: vec![journey_task("Other", Some(0), "Mismatch")],
        ..Default::default()
    };
    let error = render_model(
        &RenderSemanticModel::Journey(journey),
        &AsciiRenderOptions::ascii(),
    )
    .expect_err("Journey occurrence ownership must match its section label");
    assert_eq!(
        error,
        AsciiError::UnsupportedFeature {
            diagram_type: "journey",
            feature: "section occurrence label mismatch",
        }
    );
}
