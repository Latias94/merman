use kurbo::{Point, Rect, Size, Vec2};
use merman_render_core::Result;

use crate::{
    bpmn::{BpmnShape, EVENT_DIAMETER, GATEWAY_SIZE},
    node_body::{
        CylinderBody, OuterPathBody, RectangleWithDivider, basic,
        document_shapes::{LinedWaveDocumentBody, TaggedWaveDocumentBody, WaveDocumentBody},
        label_container::{hourglass_geometry, notched_rectangle_geometry},
        no_label::{SMALL_CIRCLE_DIAMETER, bolt_points, crossed_circle_lines},
        shapes::{
            PAPER_TAPE_POINT_COUNT, PersonGeometry, StackedRectangleGeometry, paper_tape_points,
            tag_rect_points,
        },
        subroutine,
    },
    node_geometry::{
        CROSSED_CIRCLE_RADIUS, DelayGeometry, DisplayGeometry, DoubleCircleGeometry,
        HexagonGeometry, LeanGeometry, LeanKind, OddGeometry, StackedDocumentGeometry,
        StadiumGeometry, flowchart_stacked_document_geometry, fork_join_bar,
    },
    shapes::{BANG_ARC_COUNT, CLOUD_ARC_COUNT, FlowchartShape, bang_geometry, cloud_geometry},
};

use super::details::*;
use super::{
    FlowchartDecorationPaint as Decoration, FlowchartShapeBoundary as Boundary,
    FlowchartShapeCommand as Command, LocalShapeBuilder, LocalShapeInput, reserve_geometry,
};

pub(super) fn prepare(
    input: LocalShapeInput<'_>,
    build: &mut LocalShapeBuilder<'_>,
) -> Result<Option<Boundary>> {
    use FlowchartShape::*;
    let size = Size::new(input.node.width, input.node.height);
    let label = input.label.unwrap_or(Size::ZERO);
    let (width, height) = (size.width, size.height);
    let (lw, lh) = (label.width, label.height);
    let center = |width, height| Rect::from_center_size(Point::ORIGIN, (width, height));
    let padding = input.padding;
    let neo = input.neo;
    let boundary = match input.shape {
        Process | RoundedRectangle => {
            return input
                .radii
                .map(|radii| build.rect(input.rectangle, radii))
                .transpose();
        }
        Stadium => {
            let stadium = if input.canonical {
                StadiumGeometry { width, height }
            } else {
                StadiumGeometry::from_label(lw, lh, padding, neo)
            };
            build.rect(
                center(stadium.width, stadium.height),
                [stadium.height / 2.0; 2],
            )?
        }
        Circle => build.circle(0.0, 0.0, basic::circle_radius(width, height))?,
        Diamond => {
            let width = width.max(1.0);
            let height = height.max(1.0);
            let [dx, dy] = basic::diamond_translation(width, height, input.canonical);
            build.polygon(
                &[
                    (width / 2.0, 0.0),
                    (width, -height / 2.0),
                    (width / 2.0, -height),
                    (0.0, -height / 2.0),
                ],
                (dx, dy),
            )?
        }
        Hexagon => {
            let hex = HexagonGeometry::from_bounds(width, height, neo);
            build.polygon(&hex.points, (-hex.width / 2.0, hex.height / 2.0))?
        }
        DoubleCircle => {
            let rings = DoubleCircleGeometry::from_outer_diameter(width.min(height), neo);
            let outer = build.circle(0.0, 0.0, rings.outer_radius)?;
            if rings.inner_radius > 0.0 {
                build.decorate(
                    Decoration::Layer {
                        geometry: build.circle(0.0, 0.0, rings.inner_radius)?,
                    },
                    false,
                )?;
            }
            outer
        }
        LeanLeft | LeanRight | Trapezoid | InvertedTrapezoid => {
            let kind = match input.shape {
                LeanLeft => LeanKind::Left,
                LeanRight => LeanKind::Right,
                Trapezoid => LeanKind::Trapezoid,
                _ => LeanKind::InvertedTrapezoid,
            };
            let lean = LeanGeometry::from_bounds(kind, width, height);
            build.polygon(&lean.points, (lean.translate_x, lean.translate_y))?
        }
        Odd => {
            let odd = OddGeometry::from_bounds(width, height);
            build.offset.x = odd.shift_x;
            build.polygon(&odd.points, (odd.shift_x, 0.0))?
        }
        Delay => {
            build.meter.charge(DelayGeometry::OUTLINE_POINTS)?;
            let delay = DelayGeometry::from_label(lw, lh, padding, neo);
            build.polygon(&delay.points, (0.0, 0.0))?
        }
        CurvedTrapezoid => {
            build.meter.charge(DisplayGeometry::OUTLINE_POINTS)?;
            let display = DisplayGeometry::from_label(lw, lh, padding, neo);
            build.polygon(&display.points, (display.tx, display.ty))?
        }
        BowTieRectangle => {
            build.meter.charge(OuterPathBody::BOW_TIE_POINT_COUNT)?;
            let (points, offset) = OuterPathBody::bow_tie_points(lw, lh, padding, neo);
            build.polygon(&points, (offset, 0.0))?
        }
        NotchedPentagon => build.polygon(
            &OuterPathBody::notched_pentagon_points(lw, lh, padding, neo),
            (0.0, 0.0),
        )?,
        NotchedRectangle => {
            let (points, offset) = notched_rectangle_geometry(width, height);
            build.polygon(&points, offset)?
        }
        Note => build.rect(center(width.max(1.0), height.max(1.0)), [0.0; 2])?,
        Hourglass => {
            build.label = None;
            let (points, offset) = hourglass_geometry(width, height);
            build.polygon(&points, offset)?
        }
        Bang | Cloud => {
            let organic = if input.shape == Cloud {
                build.meter.charge(CLOUD_ARC_COUNT)?;
                cloud_geometry(lw, lh, padding)
            } else {
                build.meter.charge(BANG_ARC_COUNT)?;
                bang_geometry(lw, lh, padding)
            };
            build.offset = organic
                .label_offset(lw, input.canonical, input.html_labels)
                .into();
            let count = 4 + organic.arcs.len();
            build.meter.charge(1 + count)?;
            let mut commands = Vec::new();
            reserve_geometry(&mut commands, count)?;
            let mut x = organic.translate_x;
            let mut y = organic.translate_y;
            commands.push(Command::moveto(x, y));
            for arc in organic.arcs {
                x += arc.dx;
                y += arc.dy;
                commands.push(Command::Arc {
                    rx: arc.rx,
                    ry: arc.ry,
                    x_axis_rotation_deg: arc.x_axis_rotation_deg,
                    large_arc: arc.large_arc,
                    sweep: arc.sweep,
                    to: [x, y],
                });
            }
            commands.extend([
                Command::line(organic.translate_x, y),
                Command::line(organic.translate_x, organic.translate_y),
                Command::Close,
            ]);
            Boundary::Path { commands }
        }
        Cylinder | LinedCylinder | HorizontalCylinder => {
            let body = match input.shape {
                Cylinder => {
                    build.offset.y = CylinderBody::vertical_label_offset(padding);
                    CylinderBody::vertical(width, height)
                }
                HorizontalCylinder => {
                    let (body, dx) = CylinderBody::horizontal(lw, lh, padding, neo);
                    build.offset = Vec2::new(dx, -input.bbox_y_offset);
                    body
                }
                _ => {
                    let (body, dy) = CylinderBody::lined(width, height);
                    build.offset.y = dy;
                    body
                }
            };
            let (silhouette, rims, rim_count) = body.commands();
            for rim in &rims[..rim_count] {
                build.stroke(build.path(rim)?)?;
            }
            build.path(&silhouette)?
        }
        BraceLeft | BraceRight | Braces => {
            let brace = brace_geometry(input.shape, label, padding, neo);
            build.offset.x = brace.label_dx;
            for stroke in brace.strokes.into_iter().flatten() {
                let mut commands = [Command::Close; 12];
                let mut count = 0;
                let mut last: Option<[f64; 2]> = None;
                for leg in stroke.legs {
                    let mut pen = |to: [f64; 2]| {
                        if last != Some(to) {
                            commands[count] = if last.is_none() {
                                Command::Move { to }
                            } else {
                                Command::Line { to }
                            };
                            count += 1;
                            last = Some(to);
                        }
                    };
                    match leg {
                        BraceLeg::Point((x, y)) => pen([brace.group_tx + x, y]),
                        BraceLeg::Arc {
                            x, y, start, end, ..
                        } => {
                            let point = |angle: f64| {
                                let (sin, cos) = angle.to_radians().sin_cos();
                                let sign = if stroke.negate { -1.0 } else { 1.0 };
                                [
                                    brace.group_tx + sign * (x + brace.radius * cos),
                                    sign * (y + brace.radius * sin),
                                ]
                            };
                            pen(point(start));
                            let to = point(end);
                            commands[count] =
                                Command::arc(brace.radius, brace.radius, end > start, to);
                            count += 1;
                            last = Some(to);
                        }
                    }
                }
                build.stroke(build.path(&commands[..count])?)?;
            }
            build.offset.y -= input.bbox_y_offset;
            return Ok(None);
        }
        Browser | Console => {
            let frame = BandFrame::new(size, label, padding, input.shape == Browser);
            build.offset.y = frame.label_y();
            if input.shape == Browser {
                let y = frame.divider_y();
                build.decorate(
                    Decoration::Stroke {
                        geometry: build.line([frame.bounds.x0, y], [frame.bounds.x1, y])?,
                        width: Some(1.0),
                        dash: None,
                        opacity: None,
                    },
                    false,
                )?;
                for [x, y] in frame.browser_dots() {
                    build.decorate(
                        Decoration::Fill {
                            geometry: build.circle(x, y, BROWSER_DOT_RADIUS)?,
                        },
                        false,
                    )?;
                }
                let [x, y, width, height] = frame.address();
                build.decorate(
                    Decoration::Stroke {
                        geometry: build.rect(
                            Rect::from_origin_size((x, y), (width, height)),
                            [BROWSER_ADDRESS_RADIUS; 2],
                        )?,
                        width: Some(1.0),
                        dash: None,
                        opacity: Some(0.6),
                    },
                    false,
                )?;
            } else {
                build.meter.charge(CONSOLE_PROMPT.len())?;
                let [x, y] = frame.prompt();
                let glyph_bounds = Rect::from_origin_size(
                    (x, y - CONSOLE_FONT_SIZE),
                    (2.0 * CONSOLE_FONT_SIZE, frame.band),
                );
                build.decorate(
                    Decoration::Glyph {
                        text: CONSOLE_PROMPT.to_owned(),
                        position: [x, y],
                        bounds: glyph_bounds.into(),
                    },
                    false,
                )?;
            }
            build.rect(frame.bounds, [frame.radius; 2])?
        }
        Bucket => {
            let bucket = BucketGeometry::new(size, label, padding);
            let half_width = bucket.width / 2.0;
            let half_bottom = bucket.bottom_width() / 2.0;
            let (top, bottom, ry) = (bucket.top, bucket.bottom, bucket.ry);
            build.offset.y = bucket.label_y();
            build.decorate(
                Decoration::Stroke {
                    geometry: build.ellipse(0.0, top, half_width, ry)?,
                    width: Some(1.0),
                    dash: None,
                    opacity: None,
                },
                false,
            )?;
            build.path(&[
                Command::moveto(-half_width, top),
                Command::line(-half_bottom, bottom),
                Command::arc(half_bottom, ry, false, [half_bottom, bottom]),
                Command::line(half_width, top),
                Command::arc(half_width, ry, false, [-half_width, top]),
                Command::Close,
            ])?
        }
        Folder => {
            let (points, y) = folder_geometry(size, label, padding);
            build.offset.y = y;
            build.polygon(&points, (0.0, 0.0))?
        }
        Person => {
            let person = PersonGeometry::from_sizes(size, label, padding);
            let body = Rect::from_origin_size(
                (-person.w / 2.0, person.body_top),
                (person.w, person.body_height),
            );
            build.offset.y = person.body_top + person.body_height / 2.0;
            build.compound([
                build.rect(body, [person.body_radius; 2])?,
                build.circle(0.0, person.head_center_y, person.head_radius)?,
            ])?
        }
        PaperTape => {
            build.meter.charge(PAPER_TAPE_POINT_COUNT)?;
            build.polygon(&paper_tape_points(neo, (lw, lh), padding), (0.0, 0.0))?
        }
        Triangle | ManualFile => {
            let inverted = input.shape == ManualFile;
            let triangle = if input.canonical {
                TriangleGeometry::from_dimensions(width, height, inverted)
            } else {
                TriangleGeometry::new(label, padding, neo, inverted)
            };
            build.offset.y = triangle.label_y(
                lh,
                padding,
                input.html_labels,
                input.bbox_y_offset,
                inverted,
            );
            build.polygon(
                &triangle.points,
                (-triangle.width / 2.0, triangle.height / 2.0),
            )?
        }
        ManualInput => {
            let geometry = ManualInputGeometry::new(label, padding, neo);
            build.offset = geometry
                .label_offset(lh, padding, input.bbox_y_offset)
                .into();
            build.polygon(&geometry.points, (0.0, geometry.height / 4.0))?
        }
        Datastore => {
            let rect = center(width.max(1.0), height.max(1.0));
            for y in [rect.y0, rect.y1] {
                build.stroke(build.line([rect.x0, y], [rect.x1, y])?)?;
            }
            build.rect(rect, [0.0; 2])?
        }
        DividedRectangle | ShadedProcess => {
            let divided = input.shape == DividedRectangle;
            let kind = if divided {
                RectangleWithDivider::Divided {
                    authored_padding: padding,
                    neo,
                }
            } else {
                RectangleWithDivider::Shaded
            };
            let points = kind.points(width, height, &mut build.offset.x, &mut build.offset.y);
            let (from, to, left, top, right, bottom) = if divided {
                (
                    points[0],
                    points[1],
                    points[4].0,
                    points[4].1,
                    points[2].0,
                    points[2].1,
                )
            } else {
                (
                    points[5],
                    points[6],
                    points[4].0,
                    points[4].1,
                    points[2].0,
                    points[2].1,
                )
            };
            build.stroke(build.line(from.into(), to.into())?)?;
            build.rect(Rect::new(left, top, right, bottom), [0.0; 2])?
        }
        Subroutine => {
            let inner = subroutine::inner_width(width.max(1.0));
            let frame = center(inner + 2.0 * subroutine::FRAME_WIDTH, height.max(1.0));
            for x in [inner / 2.0, -inner / 2.0] {
                build.stroke(build.line([x, frame.y0], [x, frame.y1])?)?;
            }
            build.rect(frame, [0.0; 2])?
        }
        WindowPane => {
            let pane = WindowPaneGeometry::new(size);
            let shift = pane.offset / 2.0;
            build.offset = Vec2::splat(shift);
            let frame = Rect::new(pane.left, pane.top, pane.right, pane.bottom) + build.offset;
            let x = pane.divider_x + shift;
            let y = pane.divider_y + shift;
            build.stroke(build.line([frame.x0, y], [frame.x1, y])?)?;
            build.stroke(build.line([x, frame.y0], [x, frame.y1])?)?;
            build.rect(frame, [0.0; 2])?
        }
        StackedRectangle => {
            let stack = StackedRectangleGeometry::new(width, height, neo);
            build.offset = stack.label_offset.into();
            build.compound([
                build.polygon(&stack.back, (0.0, 0.0))?,
                build.polygon(&stack.front, (0.0, 0.0))?,
            ])?
        }
        TaggedRectangle => {
            let (body, tag) = tag_rect_points(neo, (lw, lh), padding);
            build.decorate(
                Decoration::Layer {
                    geometry: build.polygon(&tag, (0.0, 0.0))?,
                },
                false,
            )?;
            build.polygon(&body, (0.0, 0.0))?
        }
        Document => {
            build.meter.charge(WaveDocumentBody::OUTLINE_POINTS)?;
            let doc = WaveDocumentBody::from_label(lw, lh, padding, neo);
            let offset = doc.label_offset();
            build.offset = Vec2::new(offset.dx, offset.dy);
            build.polygon(&doc.points(), (0.0, doc.translation()))?
        }
        LinedDocument => {
            build.meter.charge(LinedWaveDocumentBody::OUTLINE_POINTS)?;
            let doc = LinedWaveDocumentBody::from_label(lw, lh, padding, neo);
            build.offset = Vec2::new(doc.label.dx, doc.label.dy);
            let points = doc.points();
            let end = points.len() - 3;
            let dy = doc.translation();
            build.stroke(build.line(
                [points[end].0, points[end].1 + dy],
                [points[end + 1].0, points[end + 1].1 + dy],
            )?)?;
            build.polygon(&points[..end], (0.0, dy))?
        }
        TaggedDocument => {
            build.meter.charge(TaggedWaveDocumentBody::TOTAL_POINTS)?;
            let doc = TaggedWaveDocumentBody::from_label(lw, lh, padding);
            build.offset = Vec2::new(doc.label.dx, doc.label.dy);
            let (body, tag) = doc.points();
            let translation = (0.0, doc.translation());
            build.decorate(
                Decoration::Layer {
                    geometry: build.polygon(&tag, translation)?,
                },
                false,
            )?;
            build.polygon(&body, translation)?
        }
        StackedDocument => {
            build.meter.charge(StackedDocumentGeometry::TOTAL_POINTS)?;
            let doc = flowchart_stacked_document_geometry(lw, lh, padding, neo);
            build.offset = Vec2::new(doc.label_dx, doc.label_dy);
            let translation = (0.0, doc.group_dy);
            build.compound([
                build.polygon(&doc.outer_points, translation)?,
                build.polygon(&doc.inner_points, translation)?,
            ])?
        }
        CollapsedGroup => {
            let frame = CollapsedFrame::new(size, label);
            build.offset.y = frame.label_y;
            build.decorate(
                Decoration::Stroke {
                    geometry: build.line(
                        [frame.left + 8.0, frame.separator_y],
                        [frame.left + frame.width - 8.0, frame.separator_y],
                    )?,
                    width: Some(1.0),
                    dash: Some([3.0, 3.0]),
                    opacity: None,
                },
                true,
            )?;
            for x in INDICATOR_X {
                build.decorate(
                    Decoration::Fill {
                        geometry: build.circle(
                            x,
                            frame.separator_y + INDICATOR_ROW_HEIGHT / 2.0,
                            INDICATOR_RADIUS,
                        )?,
                    },
                    true,
                )?;
            }
            let radius = if input.agentflow {
                COLLAPSED_AGENTFLOW_RADIUS
            } else {
                COLLAPSED_RADIUS
            };
            build.rect(
                Rect::from_origin_size((frame.left, frame.top), (frame.width, frame.height)),
                [radius; 2],
            )?
        }
        Bpmn(shape) => return bpmn(shape, input, build),
        Anchor | Choice | CrossedCircle | FilledCircle | ForkJoin | FramedCircle
        | LightningBolt | SmallCircle => {
            build.label = None;
            match input.shape {
                Anchor => build.circle(0.0, 0.0, 1.0)?,
                Choice => build.polygon(
                    &[(0.0, 14.0), (14.0, 0.0), (0.0, -14.0), (-14.0, 0.0)],
                    (0.0, 0.0),
                )?,
                CrossedCircle => {
                    for [from, to] in crossed_circle_lines(CROSSED_CIRCLE_RADIUS) {
                        build.stroke(build.line(from.into(), to.into())?)?;
                    }
                    build.circle(0.0, 0.0, CROSSED_CIRCLE_RADIUS)?
                }
                SmallCircle | FilledCircle => {
                    build.circle(0.0, 0.0, SMALL_CIRCLE_DIAMETER / 2.0)?
                }
                FramedCircle => {
                    build.decorate(
                        Decoration::Fill {
                            geometry: build.circle(0.0, 0.0, 2.5)?,
                        },
                        false,
                    )?;
                    build.circle(0.0, 0.0, SMALL_CIRCLE_DIAMETER / 2.0)?
                }
                ForkJoin => build.rect(fork_join_bar(width, height), [0.0; 2])?,
                LightningBolt => {
                    let (points, (width, height)) = bolt_points(width, height);
                    build.polygon(&points, (-width / 2.0, -height))?
                }
                _ => unreachable!("only label-less shapes use this branch"),
            }
        }
        Text | Ellipse => return Ok(None),
        Icon | IconCircle | IconRounded | IconSquare | ImageSquare => return asset(input, build),
    };
    if matches!(
        input.shape,
        Document
            | LinedDocument
            | LinedCylinder
            | TaggedDocument
            | StackedDocument
            | DividedRectangle
            | WindowPane
            | StackedRectangle
            | ShadedProcess
    ) {
        build.offset.y -= input.bbox_y_offset;
    }
    Ok(Some(boundary))
}

fn bpmn(
    shape: BpmnShape,
    input: LocalShapeInput<'_>,
    build: &mut LocalShapeBuilder<'_>,
) -> Result<Option<Boundary>> {
    use BpmnShape::*;
    let layout = shape.geometry(
        input.label.unwrap_or(Size::ZERO),
        input.label.is_some(),
        input.asset_present,
        false,
    );
    let (width, height) = (layout.drawn_width, layout.drawn_height);
    build.offset.y = layout.label_center_y - input.bbox_y_offset;
    let boundary = match shape {
        Start | Intermediate | Boundary | End => {
            let (rings, width) = shape.event_rings().expect("event shapes have rings");
            let radius = EVENT_DIAMETER / 2.0;
            if rings > 1 {
                build.decorate(
                    Decoration::Stroke {
                        geometry: build.circle(0.0, 0.0, radius - 3.0)?,
                        width: Some(width),
                        dash: None,
                        opacity: None,
                    },
                    false,
                )?;
            }
            build.circle(0.0, 0.0, radius)?
        }
        Gateway => {
            let half = GATEWAY_SIZE / 2.0;
            build.polygon(
                &[(0.0, -half), (half, 0.0), (0.0, half), (-half, 0.0)],
                (0.0, 0.0),
            )?
        }
        Activity => build.rect(
            Rect::from_center_size(Point::ORIGIN, (width, height)),
            [10.0; 2],
        )?,
        Data => {
            build.stroke(build.path(&[
                Command::moveto(8.0, -25.0),
                Command::line(8.0, -15.0),
                Command::line(18.0, -15.0),
            ])?)?;
            build.polygon(
                &[
                    (-18.0, -25.0),
                    (8.0, -25.0),
                    (18.0, -15.0),
                    (18.0, 25.0),
                    (-18.0, 25.0),
                ],
                (0.0, 0.0),
            )?
        }
        DataStore => {
            for offset in [0.0, 5.0, 10.0] {
                let y = -19.0 + offset;
                build.stroke(build.path(&[
                    Command::moveto(-25.0, y),
                    Command::arc(25.0, 6.0, false, [25.0, y]),
                ])?)?;
            }
            build.path(&[
                Command::moveto(-25.0, -19.0),
                Command::arc(25.0, 6.0, true, [25.0, -19.0]),
                Command::line(25.0, 19.0),
                Command::arc(25.0, 6.0, true, [-25.0, 19.0]),
                Command::Close,
            ])?
        }
        Annotation => {
            let left = -width / 2.0;
            build.offset.x = 3.0;
            build.stroke(build.path(&[
                Command::moveto(left + 6.0, -height / 2.0),
                Command::line(left, -height / 2.0),
                Command::line(left, height / 2.0),
                Command::line(left + 6.0, height / 2.0),
            ])?)?;
            return Ok(None);
        }
    };
    Ok(Some(boundary))
}

fn asset(
    input: LocalShapeInput<'_>,
    build: &mut LocalShapeBuilder<'_>,
) -> Result<Option<Boundary>> {
    use FlowchartShape::*;
    if input.shape == ImageSquare {
        let Some(image) = input.image else {
            return Ok(None);
        };
        let frame =
            Rect::from_origin_size((-image.image.width / 2.0, image.image_top()), image.image);
        build.content = Some(frame.into());
        build.offset.y = if image.top_label {
            -image.image.height / 2.0 - image.label_padding / 2.0
        } else {
            image.image.height / 2.0 + image.label_padding / 2.0
        };
        build.label = input.label.map(|_| image.label);
        return build.rect(frame, [0.0; 2]).map(Some);
    }
    let icon = input.icon_size.unwrap_or(0.0);
    let top = input.asset_label_on_top;
    let (label_box, gap, icon_y) = asset_label_band(
        input.label.unwrap_or(Size::ZERO),
        input.label.is_some(),
        top,
    );
    let frame_size = match input.shape {
        Icon => icon,
        IconCircle => icon_circle_diameter(if input.asset_present { icon } else { 0.0 }),
        _ => icon_rect_extent(icon, input.padding),
    };
    if input.asset_present {
        build.content = Some(Rect::from_center_size((0.0, icon_y), (icon, icon)).into());
    }
    if input.label.is_some() {
        build.label = Some(label_box);
        build.offset.y = frame_size / 2.0 + gap / 2.0;
        if top {
            build.offset.y = -build.offset.y;
        }
    }
    match input.shape {
        Icon => Ok(None),
        IconCircle => build.circle(0.0, icon_y, frame_size / 2.0).map(Some),
        IconRounded | IconSquare => {
            let radius = if input.shape == IconRounded { 5.0 } else { 0.1 };
            let bounds = Rect::from_center_size((0.0, icon_y), (frame_size, frame_size));
            build.rect(bounds, [radius; 2]).map(Some)
        }
        _ => unreachable!("only icon shapes use the icon frame"),
    }
}
