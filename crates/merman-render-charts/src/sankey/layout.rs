use std::cmp::Ordering;
use std::collections::{HashMap, VecDeque};

use merman_model::families::sankey::SankeyDiagramModel;
use merman_render_core::{
    Bounds, Error, Result, config::ConfigLookup, resources::OperationWorkMeter,
};

use super::config::{NodeAlign, SankeyConfigView, SankeyLayoutSettings};
use super::model::{SankeyDiagramLayout, SankeyLinkLayout, SankeyNodeLayout};

const SANKEY_RELAXATION_ITERATIONS: usize = 6;
const SANKEY_BASE_LAYOUT_PASSES: usize = 4;
const MIN_LINK_SPAN_PX: f64 = 1.0;

fn sankey_layout_work_units(model: &SankeyDiagramModel) -> usize {
    let nodes = model.graph.nodes.len();
    let links = model.graph.links.len();
    let base_work = nodes
        .saturating_add(links)
        .saturating_mul(SANKEY_BASE_LAYOUT_PASSES.saturating_add(SANKEY_RELAXATION_ITERATIONS));

    // Each relaxation direction invokes `target_top`/`source_top` once per link. Those helpers
    // scan the source and target adjacency lists, so a parallel-edge-heavy graph can cost O(E²)
    // even when V+E is small. Charge the actual degree-weighted scan before allocating layout
    // buffers or entering the relaxation loop.
    let mut source_degrees = HashMap::<&str, usize>::new();
    let mut target_degrees = HashMap::<&str, usize>::new();
    for link in &model.graph.links {
        source_degrees
            .entry(link.source.as_str())
            .and_modify(|degree| *degree = degree.saturating_add(1))
            .or_insert(1);
        target_degrees
            .entry(link.target.as_str())
            .and_modify(|degree| *degree = degree.saturating_add(1))
            .or_insert(1);
    }

    let adjacency_scan_work = model.graph.links.iter().fold(0usize, |total, link| {
        total.saturating_add(
            source_degrees
                .get(link.source.as_str())
                .copied()
                .unwrap_or_default()
                .saturating_add(
                    target_degrees
                        .get(link.target.as_str())
                        .copied()
                        .unwrap_or_default(),
                ),
        )
    });
    let relaxation_scan_work =
        adjacency_scan_work.saturating_mul(SANKEY_RELAXATION_ITERATIONS.saturating_mul(2));

    base_work.saturating_add(relaxation_scan_work)
}

#[derive(Debug, Clone)]
struct Node {
    id: String,
    index: usize,
    source_links: Vec<usize>,
    target_links: Vec<usize>,
    weight: f64,
    outgoing_relaxation_scale: f64,
    incoming_relaxation_scale: f64,
    depth: usize,
    height: usize,
    layer: usize,
    x0: f64,
    x1: f64,
    y1: f64,
}

#[derive(Debug, Clone)]
struct Link {
    index: usize,
    source: usize,
    target: usize,
    value: f64,
    weight: f64,
    width: f64,
    y0: f64,
    y1: f64,
}

fn f64_cmp(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b).unwrap_or(Ordering::Equal)
}

fn weight_scale(values: impl Iterator<Item = f64>) -> f64 {
    let largest = values.map(f64::abs).fold(0.0, f64::max);
    f64::from_bits(largest.to_bits() & f64::INFINITY.to_bits()).max(f64::MIN_POSITIVE)
}

fn compute_node_depths(nodes: &mut [Node], links: &[Link]) -> Result<()> {
    let mut remaining_incoming = nodes
        .iter()
        .map(|node| node.target_links.len())
        .collect::<Vec<_>>();
    let mut queue = remaining_incoming
        .iter()
        .enumerate()
        .filter_map(|(index, &incoming)| (incoming == 0).then_some(index))
        .collect::<VecDeque<_>>();
    let mut processed = 0usize;

    while let Some(source) = queue.pop_front() {
        processed += 1;
        let depth = nodes[source].depth;
        for &link_index in &nodes[source].source_links {
            let target = links[link_index].target;
            nodes[target].depth = nodes[target].depth.max(depth.saturating_add(1));
            remaining_incoming[target] -= 1;
            if remaining_incoming[target] == 0 {
                queue.push_back(target);
            }
        }
    }

    if processed == nodes.len() {
        Ok(())
    } else {
        Err(Error::InvalidModel {
            message: "circular link".to_string(),
        })
    }
}

fn compute_node_heights(nodes: &mut [Node], links: &[Link]) -> Result<()> {
    let mut remaining_outgoing = nodes
        .iter()
        .map(|node| node.source_links.len())
        .collect::<Vec<_>>();
    let mut queue = remaining_outgoing
        .iter()
        .enumerate()
        .filter_map(|(index, &outgoing)| (outgoing == 0).then_some(index))
        .collect::<VecDeque<_>>();
    let mut processed = 0usize;

    while let Some(target) = queue.pop_front() {
        processed += 1;
        let height = nodes[target].height;
        for &link_index in &nodes[target].target_links {
            let source = links[link_index].source;
            nodes[source].height = nodes[source].height.max(height.saturating_add(1));
            remaining_outgoing[source] -= 1;
            if remaining_outgoing[source] == 0 {
                queue.push_back(source);
            }
        }
    }

    if processed == nodes.len() {
        Ok(())
    } else {
        Err(Error::InvalidModel {
            message: "circular link".to_string(),
        })
    }
}

/// Lays out a Sankey model under the cumulative work meter owned by the render operation.
pub fn layout_sankey_diagram_typed(
    model: &SankeyDiagramModel,
    effective_config: &(impl ConfigLookup + ?Sized),
    work_meter: &OperationWorkMeter,
) -> Result<SankeyDiagramLayout> {
    work_meter.charge(sankey_layout_work_units(model))?;

    let SankeyLayoutSettings {
        width,
        height,
        node_align: align,
        node_width: dx,
        node_padding: dy,
    } = SankeyConfigView::new(effective_config).layout_settings();
    let iterations = SANKEY_RELAXATION_ITERATIONS;

    let mut nodes: Vec<Node> = model
        .graph
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| Node {
            id: n.id.clone(),
            index: i,
            source_links: Vec::new(),
            target_links: Vec::new(),
            weight: 0.0,
            outgoing_relaxation_scale: 1.0,
            incoming_relaxation_scale: 1.0,
            depth: 0,
            height: 0,
            layer: 0,
            x0: 0.0,
            x1: 0.0,
            y1: 0.0,
        })
        .collect();

    let mut node_by_id: HashMap<String, usize> = HashMap::new();
    for (i, n) in model.graph.nodes.iter().enumerate() {
        node_by_id.insert(n.id.clone(), i);
    }

    let mut links: Vec<Link> = Vec::with_capacity(model.graph.links.len());
    for (i, l) in model.graph.links.iter().enumerate() {
        let source = node_by_id
            .get(&l.source)
            .copied()
            .ok_or_else(|| Error::InvalidModel {
                message: format!("missing node id {}", l.source),
            })?;
        let target = node_by_id
            .get(&l.target)
            .copied()
            .ok_or_else(|| Error::InvalidModel {
                message: format!("missing node id {}", l.target),
            })?;

        let value = l.value.as_f64().unwrap_or(0.0);
        links.push(Link {
            index: i,
            source,
            target,
            value,
            weight: 0.0,
            width: 0.0,
            y0: 0.0,
            y1: 0.0,
        });

        nodes[source].source_links.push(i);
        nodes[target].target_links.push(i);
    }

    let scale = weight_scale(links.iter().map(|link| link.value));
    for link in &mut links {
        link.weight = link.value / scale;
    }
    let mut raw_node_values = Vec::with_capacity(nodes.len());
    for node in &mut nodes {
        let outgoing_values = node.source_links.iter().map(|&index| links[index].value);
        let incoming_values = node.target_links.iter().map(|&index| links[index].value);
        let raw_outgoing: f64 = outgoing_values.clone().sum();
        let raw_incoming: f64 = incoming_values.clone().sum();
        if !raw_outgoing.is_finite() || !raw_incoming.is_finite() {
            return Err(Error::InvalidModel {
                message: format!("Sankey node {} has a non-finite link value sum", node.id),
            });
        }
        raw_node_values.push(raw_outgoing.max(raw_incoming));
        node.outgoing_relaxation_scale = weight_scale(outgoing_values);
        node.incoming_relaxation_scale = weight_scale(incoming_values);
        let outgoing: f64 = node
            .source_links
            .iter()
            .map(|&index| links[index].weight)
            .sum();
        let incoming: f64 = node
            .target_links
            .iter()
            .map(|&index| links[index].weight)
            .sum();
        node.weight = outgoing.max(incoming);
    }
    compute_node_depths(&mut nodes, &links)?;
    compute_node_heights(&mut nodes, &links)?;

    let max_depth = nodes.iter().map(|n| n.depth).max().unwrap_or(0);
    let column_count = max_depth + 1;
    let gaps = (column_count - 1) as f64;
    let min_width = dx + gaps * (dx + MIN_LINK_SPAN_PX);
    if dx <= 0.0 || !min_width.is_finite() {
        return Err(Error::InvalidModel {
            message: "invalid Sankey column dimensions".to_owned(),
        });
    }
    let width = width.max(min_width);
    let kx = if column_count <= 1 {
        0.0
    } else {
        (width - dx) / gaps
    };

    let mut columns: Vec<Vec<usize>> = vec![Vec::new(); column_count.max(1)];
    for i in 0..nodes.len() {
        let x = column_count.max(1);
        let raw_layer = match align {
            NodeAlign::Left => nodes[i].depth as i64,
            NodeAlign::Right => x as i64 - 1 - nodes[i].height as i64,
            NodeAlign::Justify => {
                if nodes[i].source_links.is_empty() {
                    x as i64 - 1
                } else {
                    nodes[i].depth as i64
                }
            }
            NodeAlign::Center => {
                if !nodes[i].target_links.is_empty() {
                    nodes[i].depth as i64
                } else if !nodes[i].source_links.is_empty() {
                    let min_target_depth = nodes[i]
                        .source_links
                        .iter()
                        .map(|&li| nodes[links[li].target].depth)
                        .min()
                        .unwrap_or(0);
                    min_target_depth as i64 - 1
                } else {
                    0
                }
            }
        };
        let layer = raw_layer.clamp(0, x as i64 - 1) as usize;
        nodes[i].layer = layer;
        nodes[i].x0 = layer as f64 * kx;
        nodes[i].x1 = nodes[i].x0 + dx;
        columns[layer].push(i);
    }

    let max_len = columns.iter().map(|c| c.len()).max().unwrap_or(0);
    let py = if max_len <= 1 {
        dy
    } else {
        dy.min(height / (max_len as f64 - 1.0))
    };

    let mut ky = f64::INFINITY;
    for col in &columns {
        if col.is_empty() {
            continue;
        }
        let sum_values: f64 = col.iter().map(|&ni| nodes[ni].weight).sum();
        if sum_values <= 0.0 {
            continue;
        }
        let denom = height - (col.len() as f64 - 1.0) * py;
        ky = ky.min(denom / sum_values);
    }
    if !ky.is_finite() {
        ky = 0.0;
    }

    fn source_links_sorted(node_y0: &[f64], links: &[Link], link_indices: &[usize]) -> bool {
        link_indices.windows(2).all(|pair| {
            let ta = node_y0[links[pair[0]].target];
            let tb = node_y0[links[pair[1]].target];
            f64_cmp(ta, tb)
                .then_with(|| links[pair[0]].index.cmp(&links[pair[1]].index))
                .is_le()
        })
    }

    fn target_links_sorted(node_y0: &[f64], links: &[Link], link_indices: &[usize]) -> bool {
        link_indices.windows(2).all(|pair| {
            let sa = node_y0[links[pair[0]].source];
            let sb = node_y0[links[pair[1]].source];
            f64_cmp(sa, sb)
                .then_with(|| links[pair[0]].index.cmp(&links[pair[1]].index))
                .is_le()
        })
    }

    fn sort_source_links_by_target_y0(node_y0: &[f64], links: &[Link], link_indices: &mut [usize]) {
        link_indices.sort_by(|&a, &b| {
            let ta = node_y0[links[a].target];
            let tb = node_y0[links[b].target];
            f64_cmp(ta, tb).then_with(|| links[a].index.cmp(&links[b].index))
        });
    }

    fn sort_target_links_by_source_y0(node_y0: &[f64], links: &[Link], link_indices: &mut [usize]) {
        link_indices.sort_by(|&a, &b| {
            let sa = node_y0[links[a].source];
            let sb = node_y0[links[b].source];
            f64_cmp(sa, sb).then_with(|| links[a].index.cmp(&links[b].index))
        });
    }

    fn reorder_links(nodes: &mut [Node], node_y0: &[f64], links: &[Link], column: &[usize]) {
        for &ni in column {
            if nodes[ni].source_links.len() > 1 {
                sort_source_links_by_target_y0(node_y0, links, &mut nodes[ni].source_links);
            }
            if nodes[ni].target_links.len() > 1 {
                sort_target_links_by_source_y0(node_y0, links, &mut nodes[ni].target_links);
            }
        }
    }

    let mut node_y0 = vec![0.0; nodes.len()];
    for col in &columns {
        let mut y = 0.0;
        for &ni in col {
            node_y0[ni] = y;
            nodes[ni].y1 = y + nodes[ni].weight * ky;
            y = nodes[ni].y1 + py;
            for &li in &nodes[ni].source_links {
                links[li].width = links[li].weight * ky;
            }
        }
        let n = col.len();
        if n > 0 {
            let offset = (height - y + py) / (n as f64 + 1.0);
            for (i, &ni) in col.iter().enumerate() {
                let adj = offset * (i as f64 + 1.0);
                node_y0[ni] += adj;
                nodes[ni].y1 += adj;
            }
            reorder_links(&mut nodes, &node_y0, &links, col);
        }
    }

    // Loop-2 exact sequential subtraction cap: for ordinary node degrees (<= 32), subtracting from
    // a contiguous L1-resident width buffer preserves exact IEEE-754 left-to-right rounding parity
    // with d3-sankey (avoiding 1-ULP tie flips across 32 relaxation passes) in bounded O(1) work
    // per edge; above this threshold, O(1) prefix-sum subtraction guarantees strict O(E) scaling
    // on high-degree and parallel-link hubs.
    const EXACT_PREFIX_SUBTRACT_DEGREE_LIMIT: usize = 32;

    // Precomputed cumulative link-top offsets along sorted adjacency lists so each relaxation
    // pass runs in O(E) instead of O(E²) while preserving exact left-to-right addition order.
    struct RelaxCache {
        source_top_y: Vec<f64>,
        target_top_y: Vec<f64>,
        source_dirty: Vec<bool>,
        target_dirty: Vec<bool>,
        refresh_stamp: Vec<u32>,
        refresh_first: Vec<f64>,
        refresh_epoch: u32,
        scan_stamp: Vec<u32>,
        scan_first: Vec<f64>,
        scan_first_pos: Vec<usize>,
        scan_epoch: u32,
        prefix_widths: Vec<f64>,
        neighbors: Vec<usize>,
    }

    impl RelaxCache {
        fn new(node_count: usize, link_count: usize) -> Self {
            Self {
                source_top_y: vec![0.0; link_count],
                target_top_y: vec![0.0; link_count],
                source_dirty: vec![true; node_count],
                target_dirty: vec![true; node_count],
                refresh_stamp: vec![0; node_count],
                refresh_first: vec![0.0; node_count],
                refresh_epoch: 0,
                scan_stamp: vec![0; node_count],
                scan_first: vec![0.0; node_count],
                scan_first_pos: vec![0; node_count],
                scan_epoch: 0,
                prefix_widths: Vec::new(),
                neighbors: Vec::new(),
            }
        }

        fn next_refresh_epoch(&mut self) -> u32 {
            match self.refresh_epoch.checked_add(1) {
                Some(epoch) => self.refresh_epoch = epoch,
                None => {
                    self.refresh_stamp.fill(0);
                    self.refresh_epoch = 1;
                }
            }
            self.refresh_epoch
        }

        fn next_scan_epoch(&mut self) -> u32 {
            match self.scan_epoch.checked_add(1) {
                Some(epoch) => self.scan_epoch = epoch,
                None => {
                    self.scan_stamp.fill(0);
                    self.scan_epoch = 1;
                }
            }
            self.scan_epoch
        }

        fn ensure_source(
            &mut self,
            source: usize,
            nodes: &[Node],
            node_y0: &[f64],
            links: &[Link],
            py: f64,
        ) {
            if !self.source_dirty[source] {
                return;
            }
            self.source_dirty[source] = false;
            let list = &nodes[source].source_links;
            if list.is_empty() {
                return;
            }
            let epoch = self.next_refresh_epoch();
            let mut y = node_y0[source] - (list.len() as f64 - 1.0) * py / 2.0;
            for &li in list {
                let target = links[li].target;
                if self.refresh_stamp[target] != epoch {
                    self.refresh_stamp[target] = epoch;
                    self.refresh_first[target] = y;
                }
                self.source_top_y[li] = self.refresh_first[target];
                y += links[li].width + py;
            }
        }

        fn ensure_target(
            &mut self,
            target: usize,
            nodes: &[Node],
            node_y0: &[f64],
            links: &[Link],
            py: f64,
        ) {
            if !self.target_dirty[target] {
                return;
            }
            self.target_dirty[target] = false;
            let list = &nodes[target].target_links;
            if list.is_empty() {
                return;
            }
            let epoch = self.next_refresh_epoch();
            let mut y = node_y0[target] - (list.len() as f64 - 1.0) * py / 2.0;
            for &li in list {
                let source = links[li].source;
                if self.refresh_stamp[source] != epoch {
                    self.refresh_stamp[source] = epoch;
                    self.refresh_first[source] = y;
                }
                self.target_top_y[li] = self.refresh_first[source];
                y += links[li].width + py;
            }
        }
    }

    fn reorder_node_links(
        nodes: &mut [Node],
        node_y0: &[f64],
        links: &[Link],
        node_idx: usize,
        cache: &mut RelaxCache,
    ) {
        // Deduplicate incident neighbor nodes via `scan_stamp` to avoid per-node HashSet/Vec
        // allocations and skip sorting (and cache invalidation) when an adjacency list is already
        // in sorted order.
        let epoch = cache.next_scan_epoch();
        cache.neighbors.clear();
        for &li in &nodes[node_idx].target_links {
            let source = links[li].source;
            if nodes[source].source_links.len() > 1 && cache.scan_stamp[source] != epoch {
                cache.scan_stamp[source] = epoch;
                cache.neighbors.push(source);
            }
        }
        for i in 0..cache.neighbors.len() {
            let source = cache.neighbors[i];
            if !source_links_sorted(node_y0, links, &nodes[source].source_links) {
                sort_source_links_by_target_y0(node_y0, links, &mut nodes[source].source_links);
                cache.source_dirty[source] = true;
            }
        }

        let epoch = cache.next_scan_epoch();
        cache.neighbors.clear();
        for &li in &nodes[node_idx].source_links {
            let target = links[li].target;
            if nodes[target].target_links.len() > 1 && cache.scan_stamp[target] != epoch {
                cache.scan_stamp[target] = epoch;
                cache.neighbors.push(target);
            }
        }
        for i in 0..cache.neighbors.len() {
            let target = cache.neighbors[i];
            if !target_links_sorted(node_y0, links, &nodes[target].target_links) {
                sort_target_links_by_source_y0(node_y0, links, &mut nodes[target].target_links);
                cache.target_dirty[target] = true;
            }
        }
    }

    fn resolve_collisions_top_to_bottom(
        nodes: &mut [Node],
        node_y0: &mut [f64],
        column: &[usize],
        py: f64,
        mut y: f64,
        mut i: isize,
        alpha: f64,
    ) {
        while i < column.len() as isize {
            let ni = column[i as usize];
            let dy = (y - node_y0[ni]) * alpha;
            if dy > 1e-6 {
                node_y0[ni] += dy;
                nodes[ni].y1 += dy;
            }
            y = nodes[ni].y1 + py;
            i += 1;
        }
    }

    fn resolve_collisions_bottom_to_top(
        nodes: &mut [Node],
        node_y0: &mut [f64],
        column: &[usize],
        py: f64,
        mut y: f64,
        mut i: isize,
        alpha: f64,
    ) {
        while i >= 0 {
            let ni = column[i as usize];
            let dy = (nodes[ni].y1 - y) * alpha;
            if dy > 1e-6 {
                node_y0[ni] -= dy;
                nodes[ni].y1 -= dy;
            }
            y = node_y0[ni] - py;
            i -= 1;
        }
    }

    fn resolve_collisions(
        nodes: &mut [Node],
        node_y0: &mut [f64],
        column: &[usize],
        py: f64,
        y0_extent: f64,
        y1_extent: f64,
        alpha: f64,
    ) {
        if column.is_empty() {
            return;
        }
        let i = column.len() >> 1;
        let subject = column[i];
        resolve_collisions_bottom_to_top(
            nodes,
            node_y0,
            column,
            py,
            node_y0[subject] - py,
            i as isize - 1,
            alpha,
        );
        resolve_collisions_top_to_bottom(
            nodes,
            node_y0,
            column,
            py,
            nodes[subject].y1 + py,
            i as isize + 1,
            alpha,
        );
        resolve_collisions_bottom_to_top(
            nodes,
            node_y0,
            column,
            py,
            y1_extent,
            column.len() as isize - 1,
            alpha,
        );
        resolve_collisions_top_to_bottom(nodes, node_y0, column, py, y0_extent, 0, alpha);
    }

    #[derive(Debug, Clone, Copy)]
    struct RelaxParams {
        py: f64,
        alpha: f64,
        beta: f64,
        y0_extent: f64,
        y1_extent: f64,
    }

    fn relax_left_to_right(
        nodes: &mut [Node],
        node_y0: &mut [f64],
        links: &[Link],
        columns: &mut [Vec<usize>],
        cache: &mut RelaxCache,
        params: RelaxParams,
    ) {
        for column in columns.iter_mut().skip(1) {
            for &target in column.iter() {
                let mut y = 0.0;
                let mut w = 0.0;
                let scan_epoch = cache.next_scan_epoch();
                let exact_subtract =
                    nodes[target].target_links.len() <= EXACT_PREFIX_SUBTRACT_DEGREE_LIMIT;
                cache.prefix_widths.clear();
                let mut target_prefix = 0.0;
                for &li in &nodes[target].target_links {
                    let source = links[li].source;
                    cache.ensure_source(source, nodes, node_y0, links, params.py);
                    let top = if exact_subtract {
                        if cache.scan_stamp[source] != scan_epoch {
                            cache.scan_stamp[source] = scan_epoch;
                            cache.scan_first_pos[source] = cache.prefix_widths.len();
                        }
                        let mut t = cache.source_top_y[li];
                        for &prev_w in &cache.prefix_widths[..cache.scan_first_pos[source]] {
                            t -= prev_w;
                        }
                        cache.prefix_widths.push(links[li].width);
                        t
                    } else {
                        if cache.scan_stamp[source] != scan_epoch {
                            cache.scan_stamp[source] = scan_epoch;
                            cache.scan_first[source] = target_prefix;
                        }
                        target_prefix += links[li].width;
                        cache.source_top_y[li] - cache.scan_first[source]
                    };
                    let value = links[li].value / nodes[target].incoming_relaxation_scale;
                    let v = value * (nodes[target].layer as f64 - nodes[source].layer as f64);
                    y += top * v;
                    w += v;
                }
                if w <= 0.0 {
                    continue;
                }
                let dy = (y / w - node_y0[target]) * params.alpha;
                node_y0[target] += dy;
                nodes[target].y1 += dy;
                cache.source_dirty[target] = true;
                cache.target_dirty[target] = true;
                reorder_node_links(nodes, node_y0, links, target, cache);
            }
            column.sort_by(|&a, &b| f64_cmp(node_y0[a], node_y0[b]).then_with(|| a.cmp(&b)));
            resolve_collisions(
                nodes,
                node_y0,
                column,
                params.py,
                params.y0_extent,
                params.y1_extent,
                params.beta,
            );
            for &ni in column.iter() {
                cache.source_dirty[ni] = true;
                cache.target_dirty[ni] = true;
            }
        }
    }

    fn relax_right_to_left(
        nodes: &mut [Node],
        node_y0: &mut [f64],
        links: &[Link],
        columns: &mut [Vec<usize>],
        cache: &mut RelaxCache,
        params: RelaxParams,
    ) {
        if columns.len() < 2 {
            return;
        }
        for i in (0..=(columns.len() - 2)).rev() {
            let column = &mut columns[i];
            for &source in column.iter() {
                let mut y = 0.0;
                let mut w = 0.0;
                let scan_epoch = cache.next_scan_epoch();
                let exact_subtract =
                    nodes[source].source_links.len() <= EXACT_PREFIX_SUBTRACT_DEGREE_LIMIT;
                cache.prefix_widths.clear();
                let mut source_prefix = 0.0;
                for &li in &nodes[source].source_links {
                    let target = links[li].target;
                    cache.ensure_target(target, nodes, node_y0, links, params.py);
                    let top = if exact_subtract {
                        if cache.scan_stamp[target] != scan_epoch {
                            cache.scan_stamp[target] = scan_epoch;
                            cache.scan_first_pos[target] = cache.prefix_widths.len();
                        }
                        let mut t = cache.target_top_y[li];
                        for &prev_w in &cache.prefix_widths[..cache.scan_first_pos[target]] {
                            t -= prev_w;
                        }
                        cache.prefix_widths.push(links[li].width);
                        t
                    } else {
                        if cache.scan_stamp[target] != scan_epoch {
                            cache.scan_stamp[target] = scan_epoch;
                            cache.scan_first[target] = source_prefix;
                        }
                        source_prefix += links[li].width;
                        cache.target_top_y[li] - cache.scan_first[target]
                    };
                    let value = links[li].value / nodes[source].outgoing_relaxation_scale;
                    let v = value * (nodes[target].layer as f64 - nodes[source].layer as f64);
                    y += top * v;
                    w += v;
                }
                if w <= 0.0 {
                    continue;
                }
                let dy = (y / w - node_y0[source]) * params.alpha;
                node_y0[source] += dy;
                nodes[source].y1 += dy;
                cache.source_dirty[source] = true;
                cache.target_dirty[source] = true;
                reorder_node_links(nodes, node_y0, links, source, cache);
            }
            column.sort_by(|&a, &b| f64_cmp(node_y0[a], node_y0[b]).then_with(|| a.cmp(&b)));
            resolve_collisions(
                nodes,
                node_y0,
                column,
                params.py,
                params.y0_extent,
                params.y1_extent,
                params.beta,
            );
            for &ni in column.iter() {
                cache.source_dirty[ni] = true;
                cache.target_dirty[ni] = true;
            }
        }
    }

    let mut columns_for_relax = columns.clone();
    let mut relax_cache = RelaxCache::new(nodes.len(), links.len());
    for i in 0..iterations {
        let alpha = 0.99_f64.powi(i as i32);
        let beta = (1.0 - alpha).max((i as f64 + 1.0) / iterations as f64);
        let params = RelaxParams {
            py,
            alpha,
            beta,
            y0_extent: 0.0,
            y1_extent: height,
        };
        relax_right_to_left(
            &mut nodes,
            &mut node_y0,
            &links,
            &mut columns_for_relax,
            &mut relax_cache,
            params,
        );
        relax_left_to_right(
            &mut nodes,
            &mut node_y0,
            &links,
            &mut columns_for_relax,
            &mut relax_cache,
            params,
        );
    }

    for (node, &top) in nodes.iter().zip(&node_y0) {
        let mut y0 = top;
        let mut y1 = top;
        for &li in &node.source_links {
            links[li].y0 = y0 + links[li].width / 2.0;
            y0 += links[li].width;
        }
        for &li in &node.target_links {
            links[li].y1 = y1 + links[li].width / 2.0;
            y1 += links[li].width;
        }
    }

    let layout_nodes: Vec<SankeyNodeLayout> = nodes
        .iter()
        .zip(node_y0.into_iter().zip(raw_node_values))
        .map(|(n, (y0, value))| SankeyNodeLayout {
            id: n.id.clone(),
            index: n.index,
            depth: n.depth,
            height: n.height,
            layer: n.layer,
            value,
            x0: n.x0,
            x1: n.x1,
            y0,
            y1: n.y1,
        })
        .collect();

    let layout_links: Vec<SankeyLinkLayout> = links
        .iter()
        .map(|l| SankeyLinkLayout {
            index: l.index,
            source: nodes[l.source].id.clone(),
            target: nodes[l.target].id.clone(),
            value: l.value,
            width: l.width,
            y0: l.y0,
            y1: l.y1,
        })
        .collect();

    Ok(SankeyDiagramLayout {
        bounds: Some(Bounds {
            min_x: 0.0,
            min_y: 0.0,
            max_x: width,
            max_y: height,
        }),
        width,
        height,
        node_width: dx,
        node_padding: py,
        nodes: layout_nodes,
        links: layout_links,
    })
}

#[cfg(test)]
mod tests {
    use super::super::config::{
        DEFAULT_NODE_PADDING_BASE_PX, DEFAULT_NODE_WIDTH_PX, sankey_node_padding_px_with_base,
    };
    use super::{Error, OperationWorkMeter, layout_sankey_diagram_typed, sankey_layout_work_units};
    use merman_model::families::sankey::{SankeyDiagramModel, SankeyGraph, SankeyLink, SankeyNode};
    use merman_render_core::resources::{RenderResourcePolicy, ResourceLimitId};
    use serde_json::json;

    fn model() -> SankeyDiagramModel {
        SankeyDiagramModel {
            graph: SankeyGraph {
                nodes: vec![
                    SankeyNode {
                        id: "A".to_string(),
                    },
                    SankeyNode {
                        id: "B".to_string(),
                    },
                ],
                links: vec![SankeyLink {
                    source: "A".to_string(),
                    target: "B".to_string(),
                    value: json!(1.0),
                }],
            },
        }
    }

    #[test]
    fn sankey_node_geometry_constants_match_mermaid() {
        assert_eq!(DEFAULT_NODE_WIDTH_PX, 10.0);
        assert_eq!(
            sankey_node_padding_px_with_base(DEFAULT_NODE_PADDING_BASE_PX, true),
            27.0
        );
        assert_eq!(
            sankey_node_padding_px_with_base(DEFAULT_NODE_PADDING_BASE_PX, false),
            12.0
        );
    }

    #[test]
    fn sankey_layout_uses_mermaid_node_geometry() {
        let model = model();
        let work_meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());

        let default_layout = layout_sankey_diagram_typed(&model, &json!({}), &work_meter).unwrap();
        assert_eq!(default_layout.node_width, DEFAULT_NODE_WIDTH_PX);
        assert_eq!(
            default_layout.node_padding,
            sankey_node_padding_px_with_base(DEFAULT_NODE_PADDING_BASE_PX, true)
        );

        let hidden_values_layout = layout_sankey_diagram_typed(
            &model,
            &json!({"sankey": {"showValues": false}}),
            &work_meter,
        )
        .unwrap();
        assert_eq!(
            hidden_values_layout.node_padding,
            sankey_node_padding_px_with_base(DEFAULT_NODE_PADDING_BASE_PX, false)
        );
    }

    #[test]
    fn single_link_geometry_is_invariant_across_finite_weight_exponents() {
        let config = super::super::test_support::presentation_config(json!({}));
        let mut model = model();
        let prepare = |model: &SankeyDiagramModel| {
            let meter =
                std::sync::Arc::new(OperationWorkMeter::new(RenderResourcePolicy::interactive()));
            super::super::prepare_sankey_diagram(model, &config, None, None, &meter).unwrap()
        };
        let (baseline, _) = prepare(&model);
        assert_eq!(baseline.links[0].width, baseline.height);
        let close = |actual: f64, expected: f64| {
            assert!((actual - expected).abs() < 1e-10, "{actual} != {expected}");
        };
        for (value, label) in [
            (f64::from_bits(1), "0"),
            (1e-307, "0"),
            (1e300, "1e+300"),
            (1e307, "1e+307"),
        ] {
            model.graph.links[0].value = json!(value);
            let (layout, style) = prepare(&model);
            for (node, expected) in layout.nodes.iter().zip(&baseline.nodes) {
                assert_eq!(node.value, value);
                close(node.x0, expected.x0);
                close(node.x1, expected.x1);
                close(node.y0, expected.y0);
                close(node.y1, expected.y1);
            }
            let (link, expected) = (&layout.links[0], &baseline.links[0]);
            assert_eq!(link.value, value);
            close(link.width, expected.width);
            close(link.y0, expected.y0);
            close(link.y1, expected.y1);
            assert_eq!(style.palette.labels()[0].text(), format!("A\n{label}"));
        }
    }

    #[test]
    fn mixed_scale_chain_aligns_the_tiny_link_in_both_relaxation_directions() {
        for (incoming, outgoing, tiny_index) in [(1e300, 1e-307, 1), (1e-307, 1e300, 0)] {
            let mut model = model();
            model.graph.nodes.push(SankeyNode { id: "C".to_owned() });
            model.graph.links[0].value = json!(incoming);
            model.graph.links.push(SankeyLink {
                source: "B".to_owned(),
                target: "C".to_owned(),
                value: json!(outgoing),
            });
            let meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());
            let layout = layout_sankey_diagram_typed(&model, &json!({}), &meter).unwrap();
            let link = &layout.links[tiny_index];
            assert!((link.y0 - link.y1).abs() < 1.0, "{link:?}");
        }
    }

    #[test]
    fn nonfinite_raw_node_sums_are_rejected_before_label_preparation() {
        for outgoing in [true, false] {
            let mut model = SankeyDiagramModel {
                graph: SankeyGraph {
                    nodes: vec![SankeyNode {
                        id: "hub".to_owned(),
                    }],
                    links: Vec::new(),
                },
            };
            for index in 0..18 {
                let leaf = format!("leaf-{index}");
                model.graph.nodes.push(SankeyNode { id: leaf.clone() });
                let hub = "hub".to_owned();
                let (source, target) = if outgoing { (hub, leaf) } else { (leaf, hub) };
                model.graph.links.push(SankeyLink {
                    source,
                    target,
                    value: json!(1e307),
                });
            }
            let meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());
            let error = layout_sankey_diagram_typed(&model, &json!({}), &meter).unwrap_err();
            assert!(matches!(error, Error::InvalidModel { message }
                if message == "Sankey node hub has a non-finite link value sum"));
        }
    }

    #[test]
    fn branching_sankey_keeps_link_stacks_in_opposite_node_order() {
        let model = SankeyDiagramModel {
            graph: SankeyGraph {
                nodes: ["A", "B", "C", "D", "E"]
                    .map(|id| SankeyNode { id: id.to_owned() })
                    .to_vec(),
                links: [
                    ("A", "D", 2),
                    ("A", "C", 3),
                    ("B", "C", 4),
                    ("B", "D", 1),
                    ("C", "E", 7),
                    ("D", "E", 3),
                ]
                .map(|(source, target, value)| SankeyLink {
                    source: source.to_owned(),
                    target: target.to_owned(),
                    value: json!(value),
                })
                .to_vec(),
            },
        };
        let work_meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let layout = layout_sankey_diagram_typed(&model, &json!({}), &work_meter).unwrap();
        for (first, second) in [(0, 1), (2, 3)] {
            let (first, second) = (&layout.links[first], &layout.links[second]);
            let top = |target: &str| {
                layout
                    .nodes
                    .iter()
                    .find(|node| node.id == target)
                    .unwrap()
                    .y0
            };
            assert_eq!(
                first.y0 < second.y0,
                top(&first.target) < top(&second.target)
            );
        }
        for (first, second) in [(0, 3), (1, 2), (4, 5)] {
            let (first, second) = (&layout.links[first], &layout.links[second]);
            let top = |source: &str| {
                layout
                    .nodes
                    .iter()
                    .find(|node| node.id == source)
                    .unwrap()
                    .y0
            };
            assert_eq!(
                first.y1 < second.y1,
                top(&first.source) < top(&second.source)
            );
        }
    }

    #[test]
    fn sankey_layout_uses_configured_node_width_and_padding() {
        let model = model();
        let work_meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());

        let layout = layout_sankey_diagram_typed(
            &model,
            &json!({"sankey": {"nodeWidth": 24, "nodePadding": 18}}),
            &work_meter,
        )
        .unwrap();

        assert_eq!(layout.node_width, 24.0);
        assert_eq!(layout.node_padding, 33.0);
        assert_eq!(layout.nodes[0].x1 - layout.nodes[0].x0, 24.0);

        let hidden_values_layout = layout_sankey_diagram_typed(
            &model,
            &json!({"sankey": {"nodeWidth": 24, "nodePadding": 18, "showValues": false}}),
            &work_meter,
        )
        .unwrap();
        assert_eq!(hidden_values_layout.node_padding, 18.0);
    }

    #[test]
    fn sankey_reserves_columns_and_separates_links_when_the_width_is_too_small() {
        let mut model = model();
        model.graph.nodes.push(SankeyNode { id: "C".to_owned() });
        model.graph.links.push(SankeyLink {
            source: "B".to_owned(),
            target: "C".to_owned(),
            value: json!(1),
        });
        for (width, node_width, expected) in [(4, 10, 32), (12, 40, 122), (760, 10, 760)] {
            let work_meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());
            let layout = layout_sankey_diagram_typed(
                &model,
                &json!({"sankey": {"width": width, "nodeWidth": node_width}}),
                &work_meter,
            )
            .unwrap();
            assert_eq!(layout.width, f64::from(expected));
            assert_eq!(layout.nodes[0].x0, 0.0);
            assert_eq!(layout.nodes[2].x1, layout.width);
            for pair in layout.nodes.windows(2) {
                assert!(pair[0].x1 < pair[1].x0);
            }
        }
    }

    #[test]
    fn sankey_resource_limits_are_checked_before_layout_allocation() {
        let model = model();
        let expected_work = sankey_layout_work_units(&model);
        let limits = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, expected_work - 1)
            .unwrap();

        let work_meter = OperationWorkMeter::new(limits);
        let error = layout_sankey_diagram_typed(&model, &json!({}), &work_meter).unwrap_err();
        let Error::ResourceLimitExceeded(error) = error else {
            panic!("expected structured resource error");
        };
        assert_eq!(error.limit, "max_layout_work_units");
        assert_eq!(error.actual, expected_work);
        assert_eq!(error.max, expected_work - 1);
    }

    #[test]
    fn parallel_sankey_links_are_rejected_by_degree_aware_budget_before_relaxation() {
        const LINK_COUNT: usize = 1_024;
        let model = SankeyDiagramModel {
            graph: SankeyGraph {
                nodes: vec![
                    SankeyNode {
                        id: "A".to_string(),
                    },
                    SankeyNode {
                        id: "B".to_string(),
                    },
                ],
                links: (0..LINK_COUNT)
                    .map(|_| SankeyLink {
                        source: "A".to_string(),
                        target: "B".to_string(),
                        value: json!(1.0),
                    })
                    .collect(),
            },
        };
        let max_work_units = 1_000_000;
        let limits = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, max_work_units)
            .unwrap();

        let work_meter = OperationWorkMeter::new(limits);
        let error = layout_sankey_diagram_typed(&model, &json!({}), &work_meter).unwrap_err();
        let Error::ResourceLimitExceeded(error) = error else {
            panic!("expected structured resource error");
        };
        assert_eq!(error.limit, "max_layout_work_units");
        assert!(error.actual > max_work_units);
    }

    #[test]
    fn long_sankey_chain_keeps_linear_work_and_full_height_links() {
        const NODE_COUNT: usize = 10_000;
        let nodes = (0..NODE_COUNT)
            .map(|index| SankeyNode {
                id: format!("node-{index}"),
            })
            .collect();
        let links = (0..NODE_COUNT - 1)
            .map(|index| SankeyLink {
                source: format!("node-{index}"),
                target: format!("node-{}", index + 1),
                value: json!(1.0),
            })
            .collect();
        let model = SankeyDiagramModel {
            graph: SankeyGraph { nodes, links },
        };

        let work_meter =
            OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let layout = layout_sankey_diagram_typed(&model, &json!({}), &work_meter).unwrap();

        assert_eq!(layout.nodes.first().unwrap().depth, 0);
        assert_eq!(layout.nodes.last().unwrap().depth, NODE_COUNT - 1);
        assert_eq!(layout.nodes.first().unwrap().height, NODE_COUNT - 1);
        assert_eq!(layout.nodes.last().unwrap().height, 0);
        assert!(work_meter.used() < 44 * NODE_COUNT);
        assert!(layout.links.iter().all(|link| link.width == layout.height));
    }

    #[test]
    fn high_degree_sankey_hub_preserves_link_order_and_finite_geometry() {
        const SPOKES: usize = 64;
        let mut nodes = Vec::with_capacity(SPOKES * 2 + 1);
        for i in 0..SPOKES {
            nodes.push(SankeyNode {
                id: format!("in-{i}"),
            });
        }
        nodes.push(SankeyNode {
            id: "hub".to_string(),
        });
        for i in 0..SPOKES {
            nodes.push(SankeyNode {
                id: format!("out-{i}"),
            });
        }
        let mut links = Vec::with_capacity(SPOKES * 2);
        for i in 0..SPOKES {
            links.push(SankeyLink {
                source: format!("in-{i}"),
                target: "hub".to_string(),
                value: json!(((i % 7) + 1) as f64),
            });
            links.push(SankeyLink {
                source: "hub".to_string(),
                target: format!("out-{i}"),
                value: json!((((SPOKES - i) % 7) + 1) as f64),
            });
        }
        let model = SankeyDiagramModel {
            graph: SankeyGraph { nodes, links },
        };
        let work_meter =
            OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let layout = layout_sankey_diagram_typed(
            &model,
            &json!({"sankey": {"height": 2000, "showValues": false}}),
            &work_meter,
        )
        .unwrap();
        assert_eq!(layout.nodes.len(), SPOKES * 2 + 1);
        assert_eq!(layout.links.len(), SPOKES * 2);
        assert!(
            layout
                .nodes
                .iter()
                .all(|n| n.y0.is_finite() && n.y1.is_finite() && n.y1 >= n.y0)
        );
        assert!(
            layout
                .links
                .iter()
                .all(|l| l.y0.is_finite() && l.y1.is_finite() && l.width > 0.0)
        );
    }
}
