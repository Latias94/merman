//! Bounded admission of the resolved SVG tree, filters, and embedded images.

use crate::{
    EmbeddedImageLimit, EmbeddedImagePlan, ExportError, OperationControl, Result,
    ResvgCompatibleSvg, SvgConversionLimits, SvgConversionPlan, export_checkpoint,
};
#[cfg(feature = "pdf")]
use crate::{PdfFilterImageLimit, PdfFilterImagePlan};

mod image_header;

#[cfg(feature = "pdf")]
const KRILLA_MAX_FILTER_SIDE_PX: f64 = 5000.0;

// Both GIF backends retain gif's 50,000,000-byte limit for one RGBA frame.
const MAX_GIF_FRAME_PIXELS: u64 = 50_000_000 / 4;

pub(super) struct PlannedSvgConversion {
    pub(super) plan: SvgConversionPlan,
    pub(super) has_raster_images: bool,
}

pub(super) fn plan_svg_conversion(
    tree: &usvg::Tree,
    limits: SvgConversionLimits,
    control: &OperationControl,
) -> Result<PlannedSvgConversion> {
    let mut plan = SvgConversionPlan::default();
    let mut has_raster_images = false;
    plan_svg_conversion_group(
        tree.root(),
        0,
        0,
        limits,
        &mut plan,
        &mut has_raster_images,
        control,
    )?;
    Ok(PlannedSvgConversion {
        plan,
        has_raster_images,
    })
}

fn plan_svg_conversion_group(
    root: &usvg::Group,
    parent_isolation_depth: usize,
    tree_depth: usize,
    limits: SvgConversionLimits,
    plan: &mut SvgConversionPlan,
    has_raster_images: &mut bool,
    control: &OperationControl,
) -> Result<()> {
    let mut stack = vec![(root, parent_isolation_depth, tree_depth)];
    while let Some((group, parent_depth, tree_depth)) = stack.pop() {
        export_checkpoint(control)?;
        charge_svg_conversion_tree_node(plan)?;
        plan.max_tree_depth = plan.max_tree_depth.max(tree_depth);
        check_svg_conversion_limit(
            merman_render::resources::SVG_BACKEND_TREE_DEPTH_HARD_CAP_ID,
            plan.max_tree_depth,
            Some(merman_render::resources::MAX_RESVG_TREE_DEPTH),
        )?;

        let isolation_depth = parent_depth.saturating_add(usize::from(group.should_isolate()));
        plan.max_isolation_depth = plan.max_isolation_depth.max(isolation_depth);
        check_svg_conversion_limit(
            "max_isolation_depth",
            plan.max_isolation_depth,
            limits.max_isolation_depth,
        )?;

        let mut clip_link_depth = 0usize;
        for clip in std::iter::successors(group.clip_path(), |clip| clip.clip_path()) {
            export_checkpoint(control)?;
            clip_link_depth = clip_link_depth.saturating_add(1);
            charge_svg_conversion_subroot(
                clip.root(),
                isolation_depth.saturating_add(clip_link_depth),
                tree_depth.saturating_add(clip_link_depth),
                limits,
                plan,
                &mut stack,
            )?;
        }

        let mut mask_link_depth = 0usize;
        for mask in std::iter::successors(group.mask(), |mask| mask.mask()) {
            export_checkpoint(control)?;
            mask_link_depth = mask_link_depth.saturating_add(1);
            charge_svg_conversion_subroot(
                mask.root(),
                isolation_depth.saturating_add(mask_link_depth),
                tree_depth.saturating_add(mask_link_depth),
                limits,
                plan,
                &mut stack,
            )?;
        }

        if !group.filters().is_empty() {
            plan.filtered_groups = plan.filtered_groups.saturating_add(1);
        }
        for filter in group.filters() {
            export_checkpoint(control)?;
            let primitives = filter.primitives().len();
            check_svg_conversion_limit(
                "max_filter_primitives_per_filter",
                primitives,
                limits.max_filter_primitives_per_filter,
            )?;
            plan.filter_primitives = plan.filter_primitives.saturating_add(primitives);
            check_svg_conversion_limit(
                "max_total_filter_primitives",
                plan.filter_primitives,
                limits.max_total_filter_primitives,
            )?;
            for primitive in filter.primitives() {
                export_checkpoint(control)?;
                if let usvg::filter::Kind::Image(image) = primitive.kind() {
                    charge_svg_conversion_subroot(
                        image.root(),
                        isolation_depth.saturating_add(1),
                        tree_depth.saturating_add(1),
                        limits,
                        plan,
                        &mut stack,
                    )?;
                }
            }
        }

        for node in group.children() {
            export_checkpoint(control)?;
            match node {
                usvg::Node::Group(child) => {
                    stack.push((child, isolation_depth, tree_depth.saturating_add(1)));
                }
                usvg::Node::Path(path) => {
                    charge_svg_conversion_tree_node(plan)?;
                    for paint in [
                        path.fill().map(usvg::Fill::paint),
                        path.stroke().map(usvg::Stroke::paint),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        if let usvg::Paint::Pattern(pattern) = paint {
                            charge_svg_conversion_subroot(
                                pattern.root(),
                                isolation_depth.saturating_add(1),
                                tree_depth.saturating_add(1),
                                limits,
                                plan,
                                &mut stack,
                            )?;
                        }
                    }
                }
                usvg::Node::Image(image) => {
                    charge_svg_conversion_tree_node(plan)?;
                    match image.kind() {
                        usvg::ImageKind::SVG(nested) => {
                            plan.nested_svg_images = plan.nested_svg_images.saturating_add(1);
                            check_svg_conversion_limit(
                                "max_nested_svg_images",
                                plan.nested_svg_images,
                                limits.max_nested_svg_images,
                            )?;
                            charge_svg_conversion_subroot(
                                nested.root(),
                                isolation_depth.saturating_add(1),
                                tree_depth.saturating_add(1),
                                limits,
                                plan,
                                &mut stack,
                            )?;
                        }
                        usvg::ImageKind::JPEG(_)
                        | usvg::ImageKind::PNG(_)
                        | usvg::ImageKind::GIF(_)
                        | usvg::ImageKind::WEBP(_) => {
                            *has_raster_images = true;
                        }
                    }
                }
                usvg::Node::Text(text) => {
                    charge_svg_conversion_tree_node(plan)?;
                    charge_svg_conversion_subroot(
                        text.flattened(),
                        isolation_depth.saturating_add(1),
                        tree_depth.saturating_add(1),
                        limits,
                        plan,
                        &mut stack,
                    )?;
                }
            }
        }
    }
    Ok(())
}

fn charge_svg_conversion_subroot<'tree>(
    subroot: &'tree usvg::Group,
    sub_isolation_depth: usize,
    sub_tree_depth: usize,
    limits: SvgConversionLimits,
    plan: &mut SvgConversionPlan,
    stack: &mut Vec<(&'tree usvg::Group, usize, usize)>,
) -> Result<()> {
    plan.subroots = plan.subroots.saturating_add(1);
    check_svg_conversion_limit("max_subroots", plan.subroots, limits.max_subroots)?;
    plan.max_tree_depth = plan.max_tree_depth.max(sub_tree_depth);
    check_svg_conversion_limit(
        merman_render::resources::SVG_BACKEND_TREE_DEPTH_HARD_CAP_ID,
        plan.max_tree_depth,
        Some(merman_render::resources::MAX_RESVG_TREE_DEPTH),
    )?;
    plan.max_isolation_depth = plan.max_isolation_depth.max(sub_isolation_depth);
    check_svg_conversion_limit(
        "max_isolation_depth",
        plan.max_isolation_depth,
        limits.max_isolation_depth,
    )?;
    stack.push((subroot, sub_isolation_depth, sub_tree_depth));
    Ok(())
}

fn charge_svg_conversion_tree_node(plan: &mut SvgConversionPlan) -> Result<()> {
    plan.tree_nodes = plan.tree_nodes.saturating_add(1);
    check_svg_conversion_limit(
        merman_render::resources::SVG_BACKEND_TREE_NODES_HARD_CAP_ID,
        plan.tree_nodes,
        Some(merman_render::resources::MAX_RESVG_TREE_NODES),
    )
}

fn check_svg_conversion_limit(
    limit_name: &'static str,
    actual: usize,
    max: Option<usize>,
) -> Result<()> {
    let Some(max) = max else {
        return Ok(());
    };
    if actual <= max {
        return Ok(());
    }
    Err(ExportError::SvgConversionLimit {
        limit_name,
        actual: actual as u64,
        max: max as u64,
    })
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
pub(super) fn directional_filter_transforms_supported(
    root: &usvg::Group,
    control: &OperationControl,
) -> Result<bool> {
    let mut stack = vec![(root, usvg::Transform::identity())];
    while let Some((group, parent_transform)) = stack.pop() {
        export_checkpoint(control)?;
        let transform = parent_transform.pre_concat(group.transform());
        // resvg factors rotation and reflection out of the filter layer and restores them
        // during compositing, including when Krilla renders a group into a localized image.
        let keeps_axes = transform.sx != 0.0
            && transform.sy != 0.0
            && transform.ky.abs() <= transform.sx.abs() * f32::EPSILON
            && transform.kx.abs() <= transform.sy.abs() * f32::EPSILON;
        let swaps_axes = transform.ky != 0.0
            && transform.kx != 0.0
            && transform.sx.abs() <= transform.ky.abs() * f32::EPSILON
            && transform.sy.abs() <= transform.kx.abs() * f32::EPSILON;
        if !(keeps_axes || swaps_axes) {
            for primitive in group
                .filters()
                .iter()
                .flat_map(|filter| filter.primitives())
            {
                export_checkpoint(control)?;
                let directional = match primitive.kind() {
                    usvg::filter::Kind::Offset(offset) => offset.dx() != 0.0 || offset.dy() != 0.0,
                    usvg::filter::Kind::DropShadow(shadow) => {
                        shadow.dx() != 0.0 || shadow.dy() != 0.0
                    }
                    _ => false,
                };
                if directional {
                    return Ok(false);
                }
            }
        }

        let mut mask = group.mask();
        while let Some(current) = mask {
            export_checkpoint(control)?;
            stack.push((current.root(), transform));
            mask = current.mask();
        }
        for filter in group.filters() {
            for primitive in filter.primitives() {
                export_checkpoint(control)?;
                if let usvg::filter::Kind::Image(image) = primitive.kind() {
                    stack.push((image.root(), transform));
                }
            }
        }
        for node in group.children() {
            export_checkpoint(control)?;
            match node {
                usvg::Node::Group(child) => stack.push((child, transform)),
                usvg::Node::Image(image) => {
                    if let usvg::ImageKind::SVG(nested) = image.kind() {
                        stack.push((nested.root(), transform));
                    }
                }
                // Borrow these owners directly: Node::subroots limits callback borrows to the
                // callback body. resvg samples pattern paints in axis-aligned pixmaps.
                usvg::Node::Path(path) => {
                    for paint in [
                        path.fill().map(|fill| fill.paint()),
                        path.stroke().map(|stroke| stroke.paint()),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        if let usvg::Paint::Pattern(pattern) = paint {
                            stack.push((pattern.root(), usvg::Transform::identity()));
                        }
                    }
                }
                usvg::Node::Text(text) => {
                    stack.push((text.flattened(), usvg::Transform::identity()));
                }
            }
        }
    }
    Ok(true)
}

#[cfg(feature = "pdf")]
pub(super) fn plan_pdf_filter_images(
    tree: &usvg::Tree,
    page_scale: f32,
    requested_scale: f32,
    limit: PdfFilterImageLimit,
    control: &OperationControl,
) -> Result<(PdfFilterImagePlan, bool)> {
    let filtered_groups = pdf_filtered_group_bounds(tree, page_scale, control)?;
    let directional_residual = filtered_groups
        .iter()
        .any(|geometry| geometry.directional_transform_residual);
    let requested_pixels = pdf_filter_pixels(&filtered_groups, requested_scale, control)?.ok_or(
        ExportError::InvalidSizing(
            "PDF filter scale and backend side cap must leave every image dimension nonzero",
        ),
    )?;
    let Some(max_pixels) = limit.max_total_pixels else {
        return Ok((
            PdfFilterImagePlan {
                filtered_groups: filtered_groups.len(),
                requested_scale,
                effective_scale: requested_scale,
                requested_image_pixels: requested_pixels,
                effective_image_pixels: requested_pixels,
                limited: false,
            },
            directional_residual,
        ));
    };
    if requested_pixels <= max_pixels {
        return Ok((
            PdfFilterImagePlan {
                filtered_groups: filtered_groups.len(),
                requested_scale,
                effective_scale: requested_scale,
                requested_image_pixels: requested_pixels,
                effective_image_pixels: requested_pixels,
                limited: false,
            },
            directional_residual,
        ));
    }

    let mut lower = 0.0_f32;
    let mut accepted = None;
    let mut rejected = requested_scale;
    for _ in 0..48 {
        let candidate = lower + (rejected - lower) / 2.0;
        export_checkpoint(control)?;
        match pdf_filter_pixels(&filtered_groups, candidate, control)? {
            Some(pixels) if pixels <= max_pixels => {
                lower = candidate;
                accepted = Some((candidate, pixels));
            }
            Some(_) => rejected = candidate,
            // A zero-size backend image drops the entire group. It is not a valid budget fit.
            None => lower = candidate,
        }
    }
    let (accepted, effective_pixels) = accepted.ok_or(ExportError::PdfFilterImageLimit {
        actual: requested_pixels,
        max: max_pixels,
    })?;
    Ok((
        PdfFilterImagePlan {
            filtered_groups: filtered_groups.len(),
            requested_scale,
            effective_scale: accepted,
            requested_image_pixels: requested_pixels,
            effective_image_pixels: effective_pixels,
            limited: true,
        },
        directional_residual,
    ))
}

#[cfg(feature = "pdf")]
struct PdfFilterGeometry {
    width: f32,
    height: f32,
    scale: f32,
    directional_transform_residual: bool,
}

#[cfg(feature = "pdf")]
fn pdf_filtered_group_bounds(
    tree: &usvg::Tree,
    page_scale: f32,
    control: &OperationControl,
) -> Result<Vec<PdfFilterGeometry>> {
    let mut bounds = Vec::new();
    let mut stack = vec![(
        tree.root(),
        usvg::Transform::from_scale(page_scale, page_scale),
    )];
    while let Some((group, parent_transform)) = stack.pop() {
        export_checkpoint(control)?;
        if !group.filters().is_empty() {
            // Krilla skips the entire subtree if it cannot localize a layer.
            let Some(bbox) = group.layer_bounding_box() else {
                continue;
            };
            if group.abs_layer_bounding_box().is_none() {
                continue;
            }
            let directional_transform_residual =
                !directional_filter_transforms_supported(group, control)?;
            // Match krilla-svg's composed transform before its f32 side cap and pixel rounding.
            // Absolute bounds are insufficient: isolated PDF streams reset their current CTM.
            let local = bbox
                .transform(group.transform())
                .ok_or(ExportError::SvgDocSize)?;
            let actual = bbox
                .transform(parent_transform.pre_concat(group.transform()))
                .ok_or(ExportError::SvgDocSize)?;
            bounds.push(PdfFilterGeometry {
                width: local.width(),
                height: local.height(),
                scale: (actual.width() / local.width()).max(actual.height() / local.height()),
                directional_transform_residual,
            });
            // krilla-svg rasterizes this whole group through resvg and returns. Descendant
            // filters contribute to that localized render, but they do not allocate a second
            // krilla-owned PDF image and must not be counted as independent top-level groups.
            continue;
        }

        let mut transform = parent_transform.pre_concat(group.transform());
        if let Some(clip) = group.clip_path()
            && pdf_clip_path_uses_mask(clip, control)?
        {
            let mut clip = Some(clip);
            while let Some(current) = clip {
                export_checkpoint(control)?;
                if pdf_clip_path_uses_mask(current, control)? {
                    stack.push((current.root(), current.transform()));
                }
                clip = current.clip_path();
            }
            transform = usvg::Transform::identity();
        }
        let mut mask = group.mask();
        while let Some(current) = mask {
            export_checkpoint(control)?;
            stack.push((current.root(), usvg::Transform::identity()));
            mask = current.mask();
        }
        // These operations start new krilla content streams with an identity CTM.
        if group.isolate()
            || group.opacity() != usvg::Opacity::ONE
            || group.mask().is_some()
            || group.blend_mode() != usvg::BlendMode::Normal
        {
            transform = usvg::Transform::identity();
        }
        for node in group.children() {
            export_checkpoint(control)?;
            match node {
                usvg::Node::Group(child) => stack.push((child, transform)),
                usvg::Node::Image(image) => {
                    if let usvg::ImageKind::SVG(nested) = image.kind() {
                        stack.push((nested.root(), transform));
                    }
                }
                // Pattern paints use separate streams, independent of the consuming path CTM.
                // Keep tree-owner borrows instead of escaping Node::subroots callback borrows.
                usvg::Node::Path(path) => {
                    for paint in [
                        path.fill().map(|fill| fill.paint()),
                        path.stroke().map(|stroke| stroke.paint()),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        if let usvg::Paint::Pattern(pattern) = paint {
                            stack.push((pattern.root(), usvg::Transform::identity()));
                        }
                    }
                }
                usvg::Node::Text(text) => {
                    stack.push((text.flattened(), usvg::Transform::identity()));
                }
            }
        }
    }
    Ok(bounds)
}

#[cfg(feature = "pdf")]
fn pdf_clip_path_uses_mask(clip: &usvg::ClipPath, control: &OperationControl) -> Result<bool> {
    // Match krilla-svg's native-clip admission; complex clips use a new masked content stream.
    let mut stack = vec![clip.root()];
    let mut rules = 0_usize;
    let mut nonzero = 0_usize;
    while let Some(group) = stack.pop() {
        export_checkpoint(control)?;
        for node in group.children() {
            export_checkpoint(control)?;
            match node {
                usvg::Node::Group(child) => {
                    if child.clip_path().is_some() {
                        return Ok(true);
                    }
                    stack.push(child);
                }
                usvg::Node::Text(text) => stack.push(text.flattened()),
                usvg::Node::Path(path) => {
                    if let Some(fill) = path.fill() {
                        rules += 1;
                        nonzero += usize::from(fill.rule() == usvg::FillRule::NonZero);
                    }
                }
                usvg::Node::Image(_) => {}
            }
        }
    }
    Ok(nonzero != rules && !(nonzero == 0 && rules == 1))
}

#[cfg(feature = "pdf")]
fn pdf_filter_pixels(
    bounds: &[PdfFilterGeometry],
    filter_scale: f32,
    control: &OperationControl,
) -> Result<Option<u64>> {
    let mut total = 0_u64;
    for geometry in bounds {
        export_checkpoint(control)?;
        let max_scale = ((KRILLA_MAX_FILTER_SIDE_PX as f32) / geometry.width)
            .min((KRILLA_MAX_FILTER_SIDE_PX as f32) / geometry.height);
        let scale = (geometry.scale * filter_scale).min(max_scale);
        let width = geometry.width * scale;
        let height = geometry.height * scale;
        if !width.is_finite() || !height.is_finite() {
            return Err(ExportError::InvalidSizing(
                "PDF filter image dimensions must be finite",
            ));
        }
        let width_px = width.round() as u64;
        let height_px = height.round() as u64;
        if width_px == 0 || height_px == 0 {
            return Ok(None);
        }
        total = total.saturating_add(width_px.saturating_mul(height_px));
    }
    Ok(Some(total))
}

/// Embedded raster data in a sealed SVG, counted across same-document references.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EmbeddedDataPlan {
    pub(super) resources: usize,
    pub(super) largest_bytes: u64,
    pub(super) total_bytes: u64,
    total_pixels: u64,
}

impl EmbeddedDataPlan {
    /// Total decoded data-URL bytes before image decompression.
    pub const fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    /// Total intrinsic raster pixels found in the inline image headers.
    ///
    /// The final backend plan accounts for images that survive conversion and images introduced
    /// by fonts. It remains authoritative for image decoding limits.
    pub const fn total_pixels(&self) -> u64 {
        self.total_pixels
    }
}

/// Plans inline raster expansion without building a usvg tree or allocating image payloads.
pub fn plan_embedded_data_controlled(
    svg: &ResvgCompatibleSvg,
    limit: EmbeddedImageLimit,
    control: &OperationControl,
) -> Result<EmbeddedDataPlan> {
    let plan = plan_embedded_data_resource_bytes(svg.inline_raster_sources(), limit, control);
    crate::operation::settle_export_result(control, plan)
}

pub(super) fn plan_embedded_data_resource_bytes<'a>(
    sources: impl Iterator<Item = (&'a str, usize)>,
    limit: EmbeddedImageLimit,
    control: &OperationControl,
) -> Result<EmbeddedDataPlan> {
    validate_embedded_image_limit(limit)?;
    let mut plan = EmbeddedDataPlan::default();
    for (href, occurrences) in sources {
        export_checkpoint(control)?;
        let data_url = data_url::DataUrl::process(href).map_err(ExportError::svg_parse)?;
        let mime = data_url.mime_type();
        let mut header = image_header::RasterHeader::new(
            mime.matches("image", "jpeg") || mime.matches("image", "jpg"),
        );
        let mut resource_bytes = 0_u64;
        let mut limit_error = None;
        let _ = data_url.decode(|chunk| {
            if let Err(error) = export_checkpoint(control) {
                limit_error = Some(error);
                return Err(());
            }
            resource_bytes = resource_bytes.saturating_add(chunk.len() as u64);
            let aggregate = plan
                .total_bytes
                .saturating_add(resource_bytes.saturating_mul(occurrences as u64));
            if let Some(max) = limit.max_bytes_per_image
                && resource_bytes > max
            {
                limit_error = Some(ExportError::EmbeddedImageLimit {
                    limit_name: "max_bytes_per_image",
                    actual: resource_bytes,
                    max,
                });
                return Err(());
            }
            if let Some(max) = limit.max_total_bytes
                && aggregate > max
            {
                limit_error = Some(ExportError::EmbeddedImageLimit {
                    limit_name: "max_total_bytes",
                    actual: aggregate,
                    max,
                });
                return Err(());
            }
            header.push(chunk);
            Ok(())
        });
        if let Some(error) = limit_error {
            return Err(error);
        }

        plan.resources = plan.resources.saturating_add(occurrences);
        plan.largest_bytes = plan.largest_bytes.max(resource_bytes);
        plan.total_bytes = plan
            .total_bytes
            .saturating_add(resource_bytes.saturating_mul(occurrences as u64));
        plan.total_pixels = plan
            .total_pixels
            .saturating_add(header.pixels().saturating_mul(occurrences as u64));
    }
    export_checkpoint(control)?;
    Ok(plan)
}

pub(super) fn plan_embedded_images_with_presence(
    tree: &usvg::Tree,
    limit: EmbeddedImageLimit,
    data: EmbeddedDataPlan,
    has_images_in_tree: bool,
    control: &OperationControl,
) -> Result<EmbeddedImagePlan> {
    validate_embedded_image_limit(limit)?;
    export_checkpoint(control)?;
    let mut plan = EmbeddedImagePlan {
        data_resources: data.resources,
        raster_images: 0,
        largest_data_bytes: data.largest_bytes,
        total_data_bytes: data.total_bytes,
        largest_raster_pixels: 0,
        total_pixels: 0,
    };
    if has_images_in_tree {
        plan_embedded_images_in_group(tree.root(), limit, &mut plan, control)?;
    }
    Ok(plan)
}

#[cfg(test)]
pub(super) fn plan_embedded_images(
    tree: &usvg::Tree,
    limit: EmbeddedImageLimit,
    data: EmbeddedDataPlan,
    control: &OperationControl,
) -> Result<EmbeddedImagePlan> {
    plan_embedded_images_with_presence(tree, limit, data, true, control)
}

fn plan_embedded_images_in_group(
    root: &usvg::Group,
    limit: EmbeddedImageLimit,
    plan: &mut EmbeddedImagePlan,
    control: &OperationControl,
) -> Result<()> {
    let mut stack = vec![(root, false)];
    while let Some((group, from_text)) = stack.pop() {
        export_checkpoint(control)?;
        // SVG images, chained clip paths and masks, patterns, and filter image primitives can own
        // additional renderable trees. Walk those subroots iteratively so a hidden definition
        // cannot bypass the decode budget or recurse on the call stack.
        for clip in std::iter::successors(group.clip_path(), |clip| clip.clip_path()) {
            export_checkpoint(control)?;
            stack.push((clip.root(), from_text));
        }
        for mask in std::iter::successors(group.mask(), |mask| mask.mask()) {
            export_checkpoint(control)?;
            stack.push((mask.root(), from_text));
        }
        for filter in group.filters() {
            for primitive in filter.primitives() {
                export_checkpoint(control)?;
                if let usvg::filter::Kind::Image(image) = primitive.kind() {
                    stack.push((image.root(), from_text));
                }
            }
        }
        for node in group.children() {
            export_checkpoint(control)?;
            match node {
                usvg::Node::Group(child) => stack.push((child, from_text)),
                usvg::Node::Path(path) => {
                    for paint in [
                        path.fill().map(usvg::Fill::paint),
                        path.stroke().map(usvg::Stroke::paint),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        if let usvg::Paint::Pattern(pattern) = paint {
                            // An outline can reuse a document paint whose data URLs were scanned.
                            stack.push((pattern.root(), false));
                        }
                    }
                }
                usvg::Node::Text(text) => stack.push((text.flattened(), true)),
                usvg::Node::Image(image) => match image.kind() {
                    usvg::ImageKind::SVG(nested) => stack.push((nested.root(), from_text)),
                    usvg::ImageKind::JPEG(_)
                    | usvg::ImageKind::PNG(_)
                    | usvg::ImageKind::GIF(_)
                    | usvg::ImageKind::WEBP(_) => {
                        if let usvg::ImageKind::PNG(data) = image.kind()
                            && from_text
                        {
                            charge_text_image_bytes(data.len() as u64, limit, plan)?;
                        }
                        charge_raster_image(image.kind(), image.size(), limit, plan)?;
                        if let usvg::ImageKind::GIF(data) = image.kind() {
                            let frame_pixels = gif_first_frame_pixels(data, control)?;
                            if frame_pixels > MAX_GIF_FRAME_PIXELS {
                                return Err(ExportError::EmbeddedImageLimit {
                                    limit_name: "max_pixels_per_image",
                                    actual: frame_pixels,
                                    max: MAX_GIF_FRAME_PIXELS,
                                });
                            }
                        }
                    }
                },
            }
        }
    }
    Ok(())
}

fn charge_text_image_bytes(
    bytes: u64,
    limit: EmbeddedImageLimit,
    plan: &mut EmbeddedImagePlan,
) -> Result<()> {
    let total = plan.total_data_bytes.saturating_add(bytes);
    for (limit_name, actual, limit) in [
        ("max_bytes_per_image", bytes, limit.max_bytes_per_image),
        ("max_total_bytes", total, limit.max_total_bytes),
    ] {
        if let Some(max) = limit
            && actual > max
        {
            return Err(ExportError::EmbeddedImageLimit {
                limit_name,
                actual,
                max,
            });
        }
    }
    plan.data_resources = plan.data_resources.saturating_add(1);
    plan.largest_data_bytes = plan.largest_data_bytes.max(bytes);
    plan.total_data_bytes = total;
    Ok(())
}

fn charge_raster_image(
    kind: &usvg::ImageKind,
    size: usvg::Size,
    limit: EmbeddedImageLimit,
    plan: &mut EmbeddedImagePlan,
) -> Result<()> {
    let pixels = match kind {
        usvg::ImageKind::PNG(_) => {
            let (width, height) = kind
                .png_dimensions()
                .ok_or_else(|| ExportError::svg_parse("invalid embedded PNG header"))?;
            u64::from(width) * u64::from(height)
        }
        _ => intrinsic_image_pixels(size)?,
    };
    plan.raster_images = plan.raster_images.saturating_add(1);
    plan.largest_raster_pixels = plan.largest_raster_pixels.max(pixels);
    plan.total_pixels = plan.total_pixels.saturating_add(pixels);
    if let Some(max) = limit.max_pixels_per_image
        && pixels > max
    {
        return Err(ExportError::EmbeddedImageLimit {
            limit_name: "max_pixels_per_image",
            actual: pixels,
            max,
        });
    }
    if let Some(max) = limit.max_total_pixels
        && plan.total_pixels > max
    {
        return Err(ExportError::EmbeddedImageLimit {
            limit_name: "max_total_pixels",
            actual: plan.total_pixels,
            max,
        });
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn bitmap_glyph_png_uses_ihdr_dimensions_for_both_pixel_budgets() {
    let mut png = [0; 33];
    png[..16].copy_from_slice(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR");
    png[16..20].copy_from_slice(&256_u32.to_be_bytes());
    png[20..24].copy_from_slice(&128_u32.to_be_bytes());
    let png = usvg::ImageKind::PNG(std::sync::Arc::new(png.to_vec()));
    let strike_size = usvg::Size::from_wh(1.0, 1.0).unwrap();
    let pixels = 256 * 128;
    let mut plan = EmbeddedImagePlan {
        data_resources: 0,
        raster_images: 0,
        largest_data_bytes: 0,
        total_data_bytes: 0,
        largest_raster_pixels: 0,
        total_pixels: 0,
    };
    let limit = EmbeddedImageLimit::new(None, None, Some(pixels - 1), None);
    assert!(
        matches!(charge_raster_image(&png, strike_size, limit, &mut plan),
        Err(ExportError::EmbeddedImageLimit { limit_name: "max_pixels_per_image", actual, .. }) if actual == pixels)
    );
    plan = EmbeddedImagePlan {
        raster_images: 0,
        largest_raster_pixels: 0,
        total_pixels: 0,
        ..plan
    };
    let limit = EmbeddedImageLimit::new(None, None, Some(pixels), Some(2 * pixels - 1));
    charge_raster_image(&png, strike_size, limit, &mut plan).unwrap();
    assert!(
        matches!(charge_raster_image(&png, strike_size, limit, &mut plan),
        Err(ExportError::EmbeddedImageLimit { limit_name: "max_total_pixels", actual, .. }) if actual == 2 * pixels)
    );
}

fn intrinsic_image_pixels(size: usvg::Size) -> Result<u64> {
    let width = f64::from(size.width()).ceil();
    let height = f64::from(size.height()).ceil();
    if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
        return Err(ExportError::InvalidSizing(
            "embedded image dimensions must be finite and positive",
        ));
    }
    if width > u64::MAX as f64 || height > u64::MAX as f64 {
        return Err(ExportError::InvalidSizing(
            "embedded image dimensions exceed the planner capability",
        ));
    }
    Ok((width as u64).saturating_mul(height as u64))
}

fn gif_first_frame_pixels(data: &[u8], control: &OperationControl) -> Result<u64> {
    let (header, mut rest) = data
        .split_first_chunk::<13>()
        .ok_or_else(|| ExportError::svg_parse("truncated GIF header"))?;
    if !matches!(&header[..6], b"GIF87a" | b"GIF89a") {
        return Err(ExportError::svg_parse("invalid GIF signature"));
    }
    let canvas_width = u32::from(u16::from_le_bytes([header[6], header[7]]));
    let canvas_height = u32::from(u16::from_le_bytes([header[8], header[9]]));
    let packed = header[10];
    if packed & 0x80 != 0 {
        let palette_bytes = 3_usize << ((packed & 0x07) + 1);
        rest = rest
            .get(palette_bytes..)
            .ok_or_else(|| ExportError::svg_parse("truncated GIF palette"))?;
    }

    // Only the first image descriptor is needed to bound the still image decoded by the codecs.
    let frame = loop {
        export_checkpoint(control)?;
        match rest {
            [0x2c, descriptor @ ..] => {
                break descriptor
                    .first_chunk::<9>()
                    .ok_or_else(|| ExportError::svg_parse("truncated GIF frame descriptor"))?;
            }
            [0x21, _, sub_blocks @ ..] => {
                rest = sub_blocks;
                loop {
                    export_checkpoint(control)?;
                    let (&len, tail) = rest
                        .split_first()
                        .ok_or_else(|| ExportError::svg_parse("truncated GIF extension"))?;
                    rest = tail
                        .get(usize::from(len)..)
                        .ok_or_else(|| ExportError::svg_parse("truncated GIF extension"))?;
                    if len == 0 {
                        break;
                    }
                }
            }
            _ => return Err(ExportError::svg_parse("missing GIF image frame")),
        }
    };

    let left = u32::from(u16::from_le_bytes([frame[0], frame[1]]));
    let top = u32::from(u16::from_le_bytes([frame[2], frame[3]]));
    let width = u32::from(u16::from_le_bytes([frame[4], frame[5]]));
    let height = u32::from(u16::from_le_bytes([frame[6], frame[7]]));
    if width == 0 || height == 0 || left + width > canvas_width || top + height > canvas_height {
        return Err(ExportError::svg_parse("GIF frame is outside the canvas"));
    }
    Ok(u64::from(width) * u64::from(height))
}

pub(super) fn validate_embedded_image_limit(limit: EmbeddedImageLimit) -> Result<()> {
    if limit.max_bytes_per_image == Some(0)
        || limit.max_total_bytes == Some(0)
        || limit.max_pixels_per_image == Some(0)
        || limit.max_total_pixels == Some(0)
    {
        return Err(ExportError::InvalidSizing(
            "embedded image byte and pixel limits must be positive",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    #[test]
    fn text_png_bytes_are_added_to_scanned_data_and_checked_per_occurrence() {
        let mut plan = EmbeddedImagePlan {
            data_resources: 1,
            largest_data_bytes: 10,
            total_data_bytes: 10,
            raster_images: 0,
            largest_raster_pixels: 0,
            total_pixels: 0,
        };
        let limit = EmbeddedImageLimit::new(Some(20), Some(49), None, None);
        assert!(matches!(
            charge_text_image_bytes(21, limit, &mut plan),
            Err(ExportError::EmbeddedImageLimit {
                limit_name: "max_bytes_per_image",
                actual: 21,
                max: 20
            })
        ));
        charge_text_image_bytes(20, limit, &mut plan).unwrap();
        assert_eq!(
            (
                plan.data_resources,
                plan.largest_data_bytes,
                plan.total_data_bytes
            ),
            (2, 20, 30)
        );
        assert!(matches!(
            charge_text_image_bytes(20, limit, &mut plan),
            Err(ExportError::EmbeddedImageLimit {
                limit_name: "max_total_bytes",
                actual: 50,
                max: 49
            })
        ));
    }

    // A red 1x1 frame at (2, 1) in a 3x2 canvas, preceded by a standard GIF comment.
    const TINY_GIF: &[u8] = b"GIF89a\x03\x00\x02\x00\x80\x00\x00\xff\x00\x00\x00\x00\x00\
        \x21\xfe\x04gif,\x00\x2c\x02\x00\x01\x00\x01\x00\x01\x00\x00\
        \x02\x02\x44\x01\x00\x3b";

    fn tiny_gif_svg() -> String {
        let encoded = base64::engine::general_purpose::STANDARD.encode(TINY_GIF);
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="6" height="2">
                <image width="3" height="2" href="data:image/gif;base64,{encoded}"/>
                <image x="3" width="3" height="2" href="data:image/gif;base64,{encoded}"/>
            </svg>"#
        )
    }

    #[test]
    fn gif_preflight_checks_first_frame_and_charges_canvas_pixels() {
        let control = OperationControl::new();
        assert_eq!(gif_first_frame_pixels(TINY_GIF, &control).unwrap(), 1);
        let tree = usvg::Tree::from_str(&tiny_gif_svg(), &usvg::Options::default()).unwrap();
        let data = EmbeddedDataPlan::default();
        let exact = EmbeddedImageLimit::new(None, None, Some(6), Some(12));
        let plan = plan_embedded_images(&tree, exact, data, &control).unwrap();
        assert_eq!(plan.raster_images, 2);
        assert_eq!(plan.largest_raster_pixels, 6);
        assert_eq!(plan.total_pixels, 12);

        for (limit, limit_name, actual, max) in [
            (
                EmbeddedImageLimit::new(None, None, Some(5), None),
                "max_pixels_per_image",
                6,
                5,
            ),
            (
                EmbeddedImageLimit::new(None, None, Some(6), Some(11)),
                "max_total_pixels",
                12,
                11,
            ),
        ] {
            let error = plan_embedded_images(&tree, limit, data, &control).unwrap_err();
            assert!(matches!(
                error,
                ExportError::EmbeddedImageLimit {
                    limit_name: name,
                    actual: seen,
                    max: ceiling,
                } if (name, seen, ceiling) == (limit_name, actual, max)
            ));
        }
    }

    #[cfg(any(feature = "png", feature = "jpeg"))]
    #[test]
    fn gif_raster_preserves_the_first_frame_color() {
        let tree = usvg::Tree::from_str(&tiny_gif_svg(), &usvg::Options::default()).unwrap();
        let mut pixmap = resvg::tiny_skia::Pixmap::new(6, 2).unwrap();
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::identity(),
            &mut pixmap.as_mut(),
        );
        let (pixels, _) = pixmap.data().as_chunks::<4>();
        assert!(pixels.contains(&[255, 0, 0, 255]));
    }

    #[cfg(feature = "pdf")]
    #[test]
    fn gif_pdf_metadata_matches_first_frame_samples() {
        let image = krilla::image::Image::from_gif(TINY_GIF.into(), false).unwrap();
        assert_eq!(image.size(), (1, 1));

        let session = merman_render::environment::RenderEnvironment::deterministic()
            .begin_session()
            .unwrap();
        let svg = merman_render::svg::finalize_resvg_svg(&tiny_gif_svg(), &session).unwrap();
        assert!(crate::svg_to_pdf(&svg).unwrap().starts_with(b"%PDF-"));
    }
}
