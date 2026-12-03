//! Width trials share a work meter and reuse the same component scratch.

mod candidates;
mod evaluate;
mod turn;
mod widths;

pub(crate) use self::candidates::WidthTrial;
use self::candidates::candidates;
pub(crate) use self::evaluate::editor_reference;
use self::evaluate::{TrialInputs, WidthDrawing, WidthSolution};
pub(crate) use self::turn::copy_graph;
pub(crate) use self::turn::stage_turn;
use self::widths::painted_width as measure_painted_width;
use crate::flat::Expanded;
use crate::work::{LayoutResult, Work};
use crate::{Graph, LayoutOutput, Options, Solved};
use std::borrow::Cow;

pub(crate) fn painted_width(
    graph: &Graph,
    drawing: &LayoutOutput,
    work: &mut Work<'_>,
) -> LayoutResult<f64> {
    measure_painted_width(graph, drawing, work).map(widths::PaintedWidth::get)
}

pub(crate) fn run<'a>(
    graph: &'a Graph,
    options: &Options,
    expanded: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<(Solved, WidthTrial, Cow<'a, Graph>)> {
    let mut inputs = TrialInputs::new(graph, options.component_packing());
    let WidthSolution {
        drawing,
        trial,
        editor_choice,
        ..
    } = candidates(&mut inputs, options, expanded, work)?;
    let winner = inputs.graph(trial);
    let drawing = match drawing {
        WidthDrawing::Flat(drawing, _) => Solved::flat_with_crossings(drawing, false),
        WidthDrawing::Compound(drawing) => drawing.finish(
            winner,
            &trial.options,
            inputs.topology(trial).expect("compound trial has topology"),
            expanded,
            work,
        )?,
    };
    work.editor_choice |= editor_choice;
    Ok((drawing, trial, inputs.into_graph(trial)))
}

#[cfg(test)]
mod tests;
