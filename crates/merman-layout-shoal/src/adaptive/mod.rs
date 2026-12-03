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
use crate::{
    Graph, Insets, LayoutError, LayoutGeometry, LayoutOutput, LayoutScratch, Options, Solved,
    WidthPolicy, WorkControl,
};

pub(crate) fn painted_width(
    graph: &Graph,
    drawing: &LayoutOutput,
    work: &mut Work<'_>,
) -> LayoutResult<f64> {
    measure_painted_width(graph, drawing, work).map(widths::PaintedWidth::get)
}

pub(crate) fn run(
    graph: &Graph,
    options: &Options,
    expanded: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<(Solved, WidthTrial)> {
    let (drawing, trial, ()) = run_with_winner(graph, options, expanded, work, |_, _| Ok(()))?;
    Ok((drawing, trial))
}

fn run_with_winner<T>(
    graph: &Graph,
    options: &Options,
    expanded: &mut Expanded,
    work: &mut Work<'_>,
    capture: impl FnOnce(&Graph, &mut Work<'_>) -> LayoutResult<T>,
) -> LayoutResult<(Solved, WidthTrial, T)> {
    let mut inputs = TrialInputs::new(graph, options.packing);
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
    Ok((drawing, trial, capture(winner, work)?))
}

impl LayoutGeometry {
    /// Returns the settled compound drawing and the insets of the same width trial.
    pub fn fit_width_with_group_insets(
        graph: &Graph,
        options: &Options,
        scratch: &mut LayoutScratch,
        control: &mut impl WorkControl,
    ) -> Result<(Self, Vec<Insets>), LayoutError> {
        let WidthPolicy::FitWidth { .. } = options.width_policy else {
            return Err(LayoutError::InvalidInput(
                "group inset capture requires FitWidth",
            ));
        };
        let mut work = Work::new(control);
        work.charge(1)?;
        let frame = scratch.frame();
        let (mut drawing, trial, insets) =
            run_with_winner(graph, options, frame.expanded, &mut work, |winner, work| {
                work.charge(winner.groups.len())?;
                let mut insets = Vec::new();
                insets
                    .try_reserve(winner.groups.len())
                    .map_err(|_| LayoutError::AllocationLimit)?;
                insets.extend(winner.groups.iter().map(|group| group.padding));
                Ok(insets)
            })?;
        if work.editor_choice
            && (!drawing.exact_crossings || drawing.has_crossings())
            && let Some(reference) = editor_reference(
                graph,
                options,
                Some(trial),
                &mut drawing,
                frame.expanded,
                &mut work,
            )?
        {
            drawing = reference;
        }
        if graph.lane_order.is_empty() {
            crate::orthogonal::refine(graph, &mut drawing, options, &mut work)?;
        } else {
            trial.refine_lanes(graph, &mut drawing, &mut work)?;
        }
        work.finish()?;
        Ok((Self::from(drawing.output), insets))
    }
}

#[cfg(test)]
mod tests;
