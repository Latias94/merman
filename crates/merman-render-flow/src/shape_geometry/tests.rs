use std::{collections::HashSet, mem::discriminant};

use super::{
    FlowchartShapeGeometry, FlowchartShapeRect, ShapeCoverage, ShapeCoverage::*, coverage,
};
use crate::{bpmn::BpmnShape, shapes::FlowchartShape::*};

#[test]
fn allocated_bounds_converts_the_diagram_space_center_to_top_left() {
    let shape = FlowchartShapeGeometry {
        id: "document".into(),
        allocated: FlowchartShapeRect {
            x: 60.0,
            y: -10.0,
            width: 25.0,
            height: 9.0,
        },
        boundary: None,
        decorations: Vec::new(),
        label_bounds: None,
        content_bounds: None,
    };
    let bounds = shape.allocated_bounds().rect();
    assert_eq!(bounds, kurbo::Rect::new(47.5, -14.5, 72.5, -5.5));
    assert_eq!(
        bounds.center(),
        kurbo::Point::new(shape.allocated.x, shape.allocated.y)
    );
}

#[test]
fn stage_one_coverage_classifies_all_shapes_and_bpmn_subkinds() {
    use BpmnShape::*;
    macro_rules! cases {
        (compact [$($drawable:ident $(($kind:ident))?),+ $(,)?],
         geometry [$($geometry:ident),+],
         reject [$($rejected:ident),+]) => {{
            let expected = |shape| -> ShapeCoverage {
                match shape {
                    $($drawable $(($kind))?)|+ => CompactDrawable,
                    $($geometry)|+ => GeometryOnly,
                    $($rejected)|+ => ExplicitReject,
                }
            };
            let compact = [$($drawable $(($kind))?),+];
            let geometry = [$($geometry),+];
            let rejected = [$($rejected),+];
            (expected, compact, geometry, rejected)
        }};
    }
    let (expected, compact, geometry, rejected) = cases!(
        compact [
        Anchor,
        Bang,
        Bpmn(Start),
        Bpmn(Intermediate),
        Bpmn(Boundary),
        Bpmn(End),
        Bpmn(Gateway),
        Bpmn(Activity),
        Bpmn(Data),
        Bpmn(DataStore),
        Bpmn(Annotation),
        Browser,
        BowTieRectangle,
        BraceLeft,
        BraceRight,
        Braces,
        Bucket,
        Choice,
        Circle,
        Cloud,
        CollapsedGroup,
        Console,
        CrossedCircle,
        CurvedTrapezoid,
        Cylinder,
        Datastore,
        Delay,
        Diamond,
        Folder,
        DividedRectangle,
        Document,
        DoubleCircle,
        FilledCircle,
        ForkJoin,
        FramedCircle,
        Hexagon,
        HorizontalCylinder,
        Hourglass,
        InvertedTrapezoid,
        LeanLeft,
        LeanRight,
        LightningBolt,
        LinedCylinder,
        LinedDocument,
        ManualFile,
        ManualInput,
        NotchedPentagon,
        NotchedRectangle,
        Note,
        Odd,
        PaperTape,
        Person,
        Process,
        RoundedRectangle,
        ShadedProcess,
        SmallCircle,
        StackedDocument,
        StackedRectangle,
        Stadium,
        Subroutine,
        TaggedDocument,
        TaggedRectangle,
        Text,
        Trapezoid,
        Triangle,
        WindowPane,
        ],
        geometry [Icon, IconCircle, IconRounded, IconSquare, ImageSquare],
        reject [Ellipse]
    );
    let mut bpmn = Vec::new();
    let mut covered = HashSet::new();
    for shape in compact.into_iter().chain(geometry).chain(rejected) {
        assert_eq!(coverage(shape), expected(shape), "{shape:?}");
        if let Bpmn(kind) = shape {
            assert!(!bpmn.contains(&kind), "{kind:?}");
            bpmn.push(kind);
        } else {
            assert!(covered.insert(discriminant(&shape)), "{shape:?}");
        }
    }
    assert_eq!(bpmn.len(), 9);
    assert_eq!(compact.len() - bpmn.len() + 1, 58);
    assert_eq!(covered.len() + 1, 64);
}
