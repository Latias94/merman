use super::{SimNode, imath_sign, rect_intersection_points_no_overlap_check, rects_intersect};
use crate::algo::geometry::RectOverlap;

const GEOMETRY_EPSILON: f64 = 1e-9;
const DEFAULT_REPULSION_STRENGTH: f64 = 4500.0;

#[inline]
fn definitely_less(a: f64, b: f64) -> bool {
    a + GEOMETRY_EPSILON < b
}

#[inline]
fn nearly_equal(a: f64, b: f64) -> bool {
    (a - b).abs() <= GEOMETRY_EPSILON
}

#[inline]
fn calc_repulsion_force_overlapping(
    a: &SimNode,
    b: &SimNode,
    separation_buffer: f64,
    a_center_x: f64,
    a_center_y: f64,
    b_center_x: f64,
    b_center_y: f64,
) -> (f64, f64) {
    let (ox, oy) = calc_separation_amount_with_centers(
        a,
        b,
        separation_buffer,
        a_center_x,
        a_center_y,
        b_center_x,
        b_center_y,
    );
    let repulsion_fx = 2.0 * ox;
    let repulsion_fy = 2.0 * oy;

    // layout-base: scale overlap separation by a children constant so large compounds move
    // more slowly than leaves (and to reduce oscillation).
    let denom = (a.no_of_children + b.no_of_children).max(1.0);
    let children_constant = (a.no_of_children * b.no_of_children) / denom;

    // Return a force delta to be applied as:
    // - nodeA += rfx/rfy
    // - nodeB -= rfx/rfy
    (
        -children_constant * repulsion_fx,
        -children_constant * repulsion_fy,
    )
}

#[inline]
fn calc_repulsion_force_non_overlapping_from_points(
    min_repulsion_dist: f64,
    children_product: f64,
    ax: f64,
    ay: f64,
    bx: f64,
    by: f64,
) -> (f64, f64) {
    let mut dx = bx - ax;
    let mut dy = by - ay;

    if dx.abs() < min_repulsion_dist {
        dx = imath_sign(dx) * min_repulsion_dist;
    }
    if dy.abs() < min_repulsion_dist {
        dy = imath_sign(dy) * min_repulsion_dist;
    }

    let dist_sq = dx * dx + dy * dy;
    let dist = dist_sq.sqrt();
    if dist_sq == 0.0 {
        return (0.0, 0.0);
    }

    // layout-base:
    // `(nodeA.nodeRepulsion/2 + nodeB.nodeRepulsion/2) * noOfChildrenA * noOfChildrenB / dist^2`.
    // Default node repulsion is 4500 for both nodes.
    let repulsion_force = DEFAULT_REPULSION_STRENGTH * children_product / dist_sq;
    let repulsion_fx = repulsion_force * dx / dist;
    let repulsion_fy = repulsion_force * dy / dist;
    (-repulsion_fx, -repulsion_fy)
}

#[allow(clippy::too_many_arguments)]
#[inline]
pub(super) fn calc_repulsion_force(
    a: &SimNode,
    b: &SimNode,
    min_repulsion_dist: f64,
    separation_buffer: f64,
    a_center_x: f64,
    a_center_y: f64,
    b_center_x: f64,
    b_center_y: f64,
) -> (f64, f64) {
    calc_repulsion_force_with_centers(
        a,
        b,
        min_repulsion_dist,
        separation_buffer,
        a_center_x,
        a_center_y,
        b_center_x,
        b_center_y,
    )
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn calc_repulsion_force_with_centers(
    a: &SimNode,
    b: &SimNode,
    min_repulsion_dist: f64,
    separation_buffer: f64,
    a_center_x: f64,
    a_center_y: f64,
    b_center_x: f64,
    b_center_y: f64,
) -> (f64, f64) {
    if rects_intersect(a, b) {
        calc_repulsion_force_overlapping(
            a,
            b,
            separation_buffer,
            a_center_x,
            a_center_y,
            b_center_x,
            b_center_y,
        )
    } else {
        let children_product = a.no_of_children * b.no_of_children;
        let (ax, ay, bx, by) = rect_intersection_points_no_overlap_check(a, b);
        calc_repulsion_force_non_overlapping_from_points(
            min_repulsion_dist,
            children_product,
            ax,
            ay,
            bx,
            by,
        )
    }
}

#[cfg(test)]
pub(super) fn calc_separation_amount(
    a: &SimNode,
    b: &SimNode,
    separation_buffer: f64,
) -> (f64, f64) {
    calc_separation_amount_with_centers(
        a,
        b,
        separation_buffer,
        a.center_x(),
        a.center_y(),
        b.center_x(),
        b.center_y(),
    )
}

#[inline]
pub(super) fn calc_separation_amount_with_centers(
    a: &SimNode,
    b: &SimNode,
    separation_buffer: f64,
    a_center_x: f64,
    a_center_y: f64,
    b_center_x: f64,
    b_center_y: f64,
) -> (f64, f64) {
    debug_assert!(rects_intersect(a, b));

    // Direction uses the current node centers. The slope uses the caller's cached centers.
    let directions = decide_directions_for_overlapping_nodes(a, b);
    let overlap = RectOverlap::between(a.rect(), b.rect());

    let center_dx = b_center_x - a_center_x;
    let center_dy = b_center_y - a_center_y;
    let mut slope = (center_dy / center_dx).abs();
    if nearly_equal(center_dy, 0.0) && nearly_equal(center_dx, 0.0) {
        slope = 1.0;
    }

    overlap.separation(slope, directions, separation_buffer)
}

pub(super) fn decide_directions_for_overlapping_nodes(a: &SimNode, b: &SimNode) -> (f64, f64) {
    let dir_x = if definitely_less(a.center_x(), b.center_x()) {
        -1.0
    } else {
        1.0
    };
    let dir_y = if definitely_less(a.center_y(), b.center_y()) {
        -1.0
    } else {
        1.0
    };
    (dir_x, dir_y)
}
