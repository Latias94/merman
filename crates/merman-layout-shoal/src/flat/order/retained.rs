//! Hold the ranked graph of a single probed leaf until the width trials choose a placement.

use crate::flat::{self, Expanded, acyclic::Orientation, run_packed_with_order, run_with_detail};
use crate::scratch::capacity_bytes;
use crate::work::{LayoutResult, Work};
use crate::{Graph, LayoutDetail, LayoutOutput, Options};
use std::mem::{swap, take};

const MAX_BYTES: usize = 64 * 1024;

#[derive(Default)]
pub(crate) struct LevelOrder(Option<Box<Entry>>);

struct Entry {
    key: Options,
    graph: Graph,
    expanded: Expanded,
    prepared: Option<Prepared>,
    order_work: usize,
}

pub(in crate::flat) struct Prepared {
    pub(in crate::flat) orientation: Orientation,
    pub(in crate::flat) rank_editor_choice: bool,
    pub(in crate::flat) order_editor_choice: bool,
    pub(in crate::flat) crossings: u64,
    pub(in crate::flat) positioned: Option<Positioned>,
}

pub(in crate::flat) struct Positioned {
    spacing: (f64, f64),
    pub(in crate::flat) x: Vec<f64>,
    pub(in crate::flat) offsets: [Vec<f64>; 2],
}

fn reuse_key(options: &Options) -> Options {
    let mut key = *options;
    key.spacing.node = 0.0;
    key.spacing.rank = 0.0;
    key.caps.max_dummies = 0;
    key
}

fn spacing(options: &Options) -> (f64, f64) {
    (options.spacing.node, options.spacing.rank)
}

impl Entry {
    fn bytes(&self) -> usize {
        size_of::<Self>()
            + capacity_bytes(&self.graph.nodes)
            + capacity_bytes(&self.graph.edges)
            + capacity_bytes(&self.graph.rank_constraints)
            + self.expanded.retained_bytes()
            + self.prepared.as_ref().map_or(0, |order| {
                capacity_bytes(&order.orientation.topo)
                    + capacity_bytes(&order.orientation.reversed)
                    + order.positioned.as_ref().map_or(0, |positioned| {
                        capacity_bytes(&positioned.x)
                            + capacity_bytes(&positioned.offsets[0])
                            + capacity_bytes(&positioned.offsets[1])
                    })
            })
    }

    fn has_position(&self) -> bool {
        self.prepared
            .as_ref()
            .is_some_and(|p| p.positioned.is_some())
    }
}

impl Expanded {
    fn with_leaf_temporaries<T>(
        &mut self,
        shared: &mut Self,
        run: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let exchange = |leaf: &mut Self, shared: &mut Self| {
            swap(&mut leaf.order_scratch, &mut shared.order_scratch);
            leaf.position_scratch
                .swap_temporaries(&mut shared.position_scratch);
            swap(&mut leaf.routing_scratch, &mut shared.routing_scratch);
            swap(&mut leaf.hub_scratch, &mut shared.hub_scratch);
        };
        exchange(self, shared);
        let result = run(self);
        exchange(self, shared);
        result
    }

    // A positioned leaf owns these buffers until routing consumes its final ports and
    // refined coordinates. The caller can grow its own buffers in the meantime.
    fn recycle_position_buffers(&mut self, donor: &mut Self) {
        fn keep_larger<T: Default>(to: &mut T, from: &mut T, bytes: impl Fn(&T) -> usize) {
            let buffer = take(from);
            if bytes(&buffer) > bytes(to) {
                *to = buffer;
            }
        }

        keep_larger(&mut self.keep, &mut donor.keep, capacity_bytes);
        keep_larger(&mut self.spine_ports, &mut donor.spine_ports, |ports| {
            ports.retained_bytes()
        });
        keep_larger(
            self.position_scratch.spine_buffer(),
            donor.position_scratch.spine_buffer(),
            |ports| ports.retained_bytes(),
        );
        keep_larger(
            &mut self.refine_scratch,
            &mut donor.refine_scratch,
            |scratch| scratch.retained_bytes(),
        );
    }
}

impl LevelOrder {
    pub(crate) fn body_width(
        &mut self,
        graph: &Graph,
        options: &Options,
        scratch: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<f64>> {
        if options.inline_labels
            || options.reuse_unchanged_components
            || graph.direction.axis() != crate::Axis::Vertical
            || graph.nodes.len() > 64
            || graph.edges.len() > 128
        {
            return Ok(None);
        }
        let (components, has_editor_hints) =
            flat::validate::partition(graph, options, false, work)?;
        let [component] = components.as_slice() else {
            return Ok(None);
        };
        if has_editor_hints {
            return Ok(None);
        }
        work.finish()?;
        let started = work.completed();
        // A retained leaf keeps only arrays prepared for this graph. The shared
        // workspace can still hold capacity from a much larger sibling.
        let mut expanded = Expanded::default();
        let (orientation, crossings) = expanded.with_leaf_temporaries(scratch, |expanded| {
            flat::prepare_component(component, graph, options, work, expanded)
        })?;
        work.visit(expanded.direct.len())?;
        if expanded.direct.contains(&true) {
            return Ok(None);
        }
        work.finish()?;
        let order_work = work.completed() - started;
        let graph = crate::adaptive::copy_graph(graph, work)?;
        let mut entry = Box::new(Entry {
            key: reuse_key(options),
            graph,
            expanded,
            prepared: Some(Prepared {
                orientation,
                rank_editor_choice: false,
                order_editor_choice: false,
                crossings,
                positioned: None,
            }),
            order_work,
        });
        let result: LayoutResult<f64> = entry.expanded.with_leaf_temporaries(scratch, |g| {
            let prepared = entry.prepared.as_mut().unwrap();
            let offsets = [take(&mut g.source_offset), take(&mut g.target_offset)];
            let x = flat::position_component(
                g,
                component,
                &prepared.orientation,
                &entry.graph,
                options,
                work,
            )?;
            let mut left = f64::INFINITY;
            let mut right = f64::NEG_INFINITY;
            work.visit(component.nodes.len())?;
            for (&x, &width) in x.iter().zip(&g.width).take(component.nodes.len()) {
                let edge = x - width * 0.5;
                left = left.min(edge);
                right = right.max(edge + width);
            }
            prepared.positioned = Some(Positioned {
                spacing: spacing(options),
                x,
                offsets,
            });
            // Subsequent routing may move dummy vertices. Real rectangles keep these extents.
            Ok(right - left)
        });
        match result {
            Ok(width) if width.is_finite() && entry.bytes() <= MAX_BYTES => {
                self.0 = Some(entry);
                Ok(Some(width))
            }
            result => {
                scratch.recycle_position_buffers(&mut entry.expanded);
                result.map(|_| None)
            }
        }
    }

    pub(crate) fn draw(
        &mut self,
        graph: &Graph,
        options: &Options,
        scratch: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<(LayoutOutput, usize)> {
        if let Some(mut entry) = self.0.take() {
            let fits = entry.key == reuse_key(options)
                && entry.expanded.rank.len() - entry.graph.nodes.len() <= options.caps.max_dummies;
            let matches = if fits {
                work.visit(graph.nodes.len() + graph.edges.len() + graph.rank_constraints.len())
                    .map(|()| entry.graph == *graph)
            } else {
                Ok(false)
            };
            if matches == Ok(true) {
                if let Some(prepared) = &mut entry.prepared
                    && prepared
                        .positioned
                        .as_ref()
                        .is_some_and(|at| at.spacing != spacing(options))
                {
                    let [source, target] = prepared.positioned.take().unwrap().offsets;
                    entry.expanded.source_offset = source;
                    entry.expanded.target_offset = target;
                }
                if !entry.has_position() {
                    entry.expanded.recycle_position_buffers(scratch);
                }
                let result = entry.expanded.with_leaf_temporaries(scratch, |expanded| {
                    run_packed_with_order(
                        graph,
                        options,
                        expanded,
                        LayoutDetail::Geometry,
                        None,
                        Some(&mut entry.prepared),
                        work,
                    )
                });
                if result.is_err() || !entry.has_position() {
                    scratch.recycle_position_buffers(&mut entry.expanded);
                }
                let (drawing, _) = result?;
                let shared = entry.order_work;
                if entry.prepared.is_some() && entry.bytes() <= MAX_BYTES {
                    self.0 = Some(entry);
                }
                return Ok((drawing, shared));
            }
            scratch.recycle_position_buffers(&mut entry.expanded);
            matches?;
        }
        run_with_detail(graph, options, scratch, LayoutDetail::Geometry, work).map(|out| (out, 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EdgeSpec, NodeId, NodeSpec, NoopWorkControl, Size};

    fn scene() -> Graph {
        let nodes = (0..4)
            .map(|seq| {
                let mut node = NodeSpec::new(
                    Size {
                        width: 34.0,
                        height: 28.0,
                    },
                    seq,
                );
                node.internal_cross_key = Some(f64::from(seq));
                node
            })
            .collect();
        let edges = [(0, 1), (0, 2), (1, 3), (2, 3)]
            .map(|(from, to)| EdgeSpec::new(NodeId(from).into(), NodeId(to).into()))
            .into();
        Graph {
            nodes,
            edges,
            ..Graph::default()
        }
    }

    #[test]
    fn a_width_probe_reuses_order_and_resumes_its_original_coordinates() {
        let graph = scene();
        let wide = Options {
            inline_labels: false,
            ..Options::default()
        };
        let mut tight = wide;
        tight.spacing.node *= 0.5;
        tight.spacing.rank *= 0.75;
        let mut scratch = Expanded::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        for options in [wide, tight] {
            let mut cache = LevelOrder::default();
            let floor = cache
                .body_width(&graph, &wide, &mut scratch, &mut work)
                .unwrap()
                .unwrap();
            assert!(floor <= 2.0 * 34.0 + wide.spacing.node);
            assert!(cache.0.as_ref().unwrap().bytes() <= MAX_BYTES);
            let (warm, shared) = cache
                .draw(&graph, &options, &mut scratch, &mut work)
                .unwrap();
            assert!(shared > 0);
            let cold = run_with_detail(
                &graph,
                &options,
                &mut Expanded::default(),
                LayoutDetail::Geometry,
                &mut work,
            )
            .unwrap();
            assert_eq!(warm, cold);
        }
    }

    #[test]
    fn a_width_probe_keeps_large_workspace_buffers_out_of_the_leaf_cache() {
        let options = Options {
            inline_labels: false,
            ..Options::default()
        };
        let mut scratch = Expanded::default();
        scratch.order_scratch.initial.reserve_exact(MAX_BYTES);
        scratch.keep.reserve_exact(2 * MAX_BYTES);
        scratch.width.reserve_exact(MAX_BYTES);
        let before = scratch.order_scratch.retained_bytes();
        let keep_capacity = scratch.keep.capacity();
        let width_capacity = scratch.width.capacity();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut cache = LevelOrder::default();

        let width = cache
            .body_width(&scene(), &options, &mut scratch, &mut work)
            .unwrap();
        assert!(width.is_some());
        assert!(scratch.order_scratch.retained_bytes() >= before);
        assert!(scratch.keep.capacity() >= keep_capacity);
        assert!(scratch.width.capacity() >= width_capacity);
    }

    #[test]
    fn drawing_a_positioned_leaf_keeps_shared_position_buffers_out_of_the_cache() {
        let graph = scene();
        let options = Options {
            inline_labels: false,
            ..Options::default()
        };
        let mut scratch = Expanded::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut cache = LevelOrder::default();
        assert!(
            cache
                .body_width(&graph, &options, &mut scratch, &mut work)
                .unwrap()
                .is_some()
        );

        // Other compound components can grow the shared buffers between the probe and draw.
        scratch.keep.reserve_exact(2 * MAX_BYTES);
        let capacity = scratch.keep.capacity();
        let (_, shared_work) = cache
            .draw(&graph, &options, &mut scratch, &mut work)
            .unwrap();
        assert!(shared_work > 0);
        assert!(scratch.keep.capacity() >= capacity);
        assert!(cache.0.is_some());
    }

    #[test]
    fn redoing_position_returns_the_borrowed_spine_buffer() {
        let graph = scene();
        let wide = Options {
            inline_labels: false,
            ..Options::default()
        };
        let mut tight = wide;
        tight.spacing.node *= 0.5;
        let mut scratch = Expanded::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut cache = LevelOrder::default();
        assert!(
            cache
                .body_width(&graph, &wide, &mut scratch, &mut work)
                .unwrap()
                .is_some()
        );

        scratch.spine_ports.reserve_for_test(MAX_BYTES);
        let bytes = scratch.spine_ports.retained_bytes();
        assert!(bytes > MAX_BYTES);
        let (_, order_work) = cache.draw(&graph, &tight, &mut scratch, &mut work).unwrap();
        assert!(order_work > 0);
        assert!(cache.0.is_some());
        assert!(
            scratch
                .spine_ports
                .retained_bytes()
                .max(scratch.position_scratch.spine_buffer().retained_bytes())
                >= bytes
        );
    }

    #[test]
    fn an_interrupted_cached_draw_returns_its_borrowed_scratch() {
        struct Interrupt;
        impl crate::WorkControl for Interrupt {
            fn check(&mut self) -> Result<(), crate::WorkError> {
                Err(crate::WorkError::Interrupted)
            }

            fn charge(&mut self, _: usize) -> Result<(), crate::WorkError> {
                self.check()
            }
        }

        let graph = scene();
        let wide = Options {
            inline_labels: false,
            ..Options::default()
        };
        let mut tight = wide;
        tight.spacing.node *= 0.5;
        let mut scratch = Expanded::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut cache = LevelOrder::default();
        assert!(
            cache
                .body_width(&graph, &wide, &mut scratch, &mut work)
                .unwrap()
                .is_some()
        );
        scratch.keep.reserve_exact(2 * MAX_BYTES);
        let capacity = scratch.keep.capacity();

        let refused = cache.draw(&graph, &tight, &mut scratch, &mut Work::new(&mut Interrupt));
        assert_eq!(refused.unwrap_err(), crate::WorkError::Interrupted.into());
        assert!(scratch.keep.capacity() >= capacity);
        let (retried, _) = cache.draw(&graph, &tight, &mut scratch, &mut work).unwrap();
        let fresh = run_with_detail(
            &graph,
            &tight,
            &mut Expanded::default(),
            LayoutDetail::Geometry,
            &mut work,
        )
        .unwrap();
        assert_eq!(retried, fresh);
    }

    #[test]
    fn changed_order_hints_and_dummy_caps_use_fresh_orders() {
        let graph = scene();
        let options = Options {
            inline_labels: false,
            ..Options::default()
        };
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut scratch = Expanded::default();
        let mut edited = graph.clone();
        edited.nodes[1].internal_cross_key = Some(6.0);
        let mut capped = options;
        capped.caps.max_dummies = 0;
        for (input, trial) in [(&edited, options), (&graph, capped)] {
            let mut graph = graph.clone();
            graph
                .edges
                .push(EdgeSpec::new(NodeId(0).into(), NodeId(3).into()));
            let mut current = input.clone();
            current.edges = graph.edges.clone();
            let mut cache = LevelOrder::default();
            assert!(
                cache
                    .body_width(&graph, &options, &mut scratch, &mut work)
                    .unwrap()
                    .is_some()
            );
            let (actual, shared) = cache
                .draw(&current, &trial, &mut scratch, &mut work)
                .unwrap();
            assert_eq!(shared, 0);
            let expected = run_with_detail(
                &current,
                &trial,
                &mut Expanded::default(),
                LayoutDetail::Geometry,
                &mut work,
            )
            .unwrap();
            assert_eq!(actual, expected);
        }
    }
}
