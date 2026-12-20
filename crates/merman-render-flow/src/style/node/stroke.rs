//! Stroke declarations on generated Flowchart shape elements.

use indexmap::IndexMap;
use kurbo::{Join, Stroke};
use merman_render_core::{
    Result,
    mermaid_style::{self, CssValueAnalysis},
};
use rustc_hash::FxHashMap;

use crate::{class_style::FlowchartClassDefStyles, theme::FlowchartCompatibilityBinding};

#[cfg(feature = "layout-shoal-flat")]
use super::{node_wrapper_assigned_classes, node_wrapper_class_base, node_wrapper_class_for_look};
#[cfg(feature = "layout-shoal-flat")]
use crate::{bpmn::BpmnShape, shapes::FlowchartShape, style::compiled::FlowchartCompiledStyles};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Priority {
    Presentation,
    Compatibility,
    Inline,
    Class(usize),
    ImportantInline,
}

#[derive(Clone, Copy, Debug)]
enum StrokeValue<T> {
    Known(T),
    Inherit,
    Unverified,
}

type Declaration<T> = Option<(StrokeValue<T>, Priority)>;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct NodeStrokeSources {
    width: Declaration<f64>,
    visible: Declaration<bool>,
    join: Declaration<Join>,
    miter_limit: Declaration<f64>,
}

fn replace<T: Copy>(field: &mut Declaration<T>, source: Declaration<T>) {
    if let Some((_, priority)) = source
        && field.is_none_or(|(_, current)| current <= priority)
    {
        *field = source;
    }
}

fn css_wide<T>(keyword: Option<&str>, initial: T) -> Option<StrokeValue<T>> {
    match keyword? {
        "initial" => Some(StrokeValue::Known(initial)),
        "inherit" | "unset" | "revert" | "revert-layer" => Some(StrokeValue::Inherit),
        _ => None,
    }
}

fn is_visible(value: &str) -> bool {
    !value.eq_ignore_ascii_case("none") && !value.eq_ignore_ascii_case("transparent")
}

impl NodeStrokeSources {
    fn observe(
        &mut self,
        property: &str,
        value: &str,
        analysis: &CssValueAnalysis,
        priority: Priority,
    ) {
        let mut sources = Self::default();
        let keyword = analysis.single_ident();
        match property {
            "stroke-width" => {
                let width = css_wide(keyword, 1.0).or_else(|| {
                    // Relative and dynamic lengths still win the cascade, but require a
                    // viewport or a browser to supply their numeric value.
                    (keyword.is_none())
                        .then(|| analysis.svg_rect_length_px(value).ok())
                        .flatten()
                        .map(|width| width.map_or(StrokeValue::Unverified, StrokeValue::Known))
                });
                sources.width = width.map(|width| (width, priority));
            }
            "stroke" => {
                let visible = css_wide(keyword, false)
                    .unwrap_or_else(|| StrokeValue::Known(is_visible(keyword.unwrap_or(value))));
                sources.visible = Some((visible, priority));
            }
            "stroke-linejoin" => {
                let join = match keyword {
                    Some("round") => Some(StrokeValue::Known(Join::Round)),
                    Some("bevel") => Some(StrokeValue::Known(Join::Bevel)),
                    Some("miter" | "miter-clip" | "arcs") => Some(StrokeValue::Known(Join::Miter)),
                    _ => css_wide(keyword, Join::Miter),
                };
                sources.join = join.map(|join| (join, priority));
            }
            "stroke-miterlimit" => {
                let limit = css_wide(keyword, 4.0).or_else(|| {
                    value
                        .parse::<f64>()
                        .ok()
                        .filter(|limit| limit.is_finite() && *limit >= 1.0)
                        .map(StrokeValue::Known)
                });
                sources.miter_limit = limit.map(|limit| (limit, priority));
            }
            "all" => {
                sources.width = css_wide(keyword, 1.0).map(|width| (width, priority));
                sources.visible = css_wide(keyword, false).map(|visible| (visible, priority));
                sources.join = css_wide(keyword, Join::Miter).map(|join| (join, priority));
                sources.miter_limit = css_wide(keyword, 4.0).map(|limit| (limit, priority));
            }
            _ => return,
        }
        self.merge(sources);
    }

    pub(crate) fn observe_inline(
        &mut self,
        declaration: mermaid_style::ParsedStyleDeclaration<'_>,
    ) {
        let priority = if declaration.important() {
            Priority::ImportantInline
        } else {
            Priority::Inline
        };
        self.observe(
            declaration.property(),
            declaration.value(),
            declaration.analysis(),
            priority,
        );
    }

    pub(crate) fn merge(&mut self, other: Self) {
        replace(&mut self.width, other.width);
        replace(&mut self.visible, other.visible);
        replace(&mut self.join, other.join);
        replace(&mut self.miter_limit, other.miter_limit);
    }

    pub(crate) fn presentation(&mut self, stroke: Option<&str>, width: Option<f64>) {
        replace(
            &mut self.visible,
            stroke.map(|value| {
                (
                    css_wide(Some(value), false)
                        .unwrap_or_else(|| StrokeValue::Known(is_visible(value))),
                    Priority::Presentation,
                )
            }),
        );
        replace(
            &mut self.width,
            width.map(|value| (StrokeValue::Known(value), Priority::Presentation)),
        );
    }

    pub(crate) fn compatibility(&mut self, stroke: &str, width: f64) {
        replace(
            &mut self.visible,
            Some((
                StrokeValue::Known(is_visible(stroke)),
                Priority::Compatibility,
            )),
        );
        replace(
            &mut self.width,
            Some((StrokeValue::Known(width), Priority::Compatibility)),
        );
    }

    pub(crate) fn resolve(self, parent: NodeStrokeScope) -> ResolvedNodeStroke {
        fn resolve<T>(source: Declaration<T>, inherited: Option<T>) -> Option<T> {
            match source {
                None | Some((StrokeValue::Inherit, _)) => inherited,
                Some((StrokeValue::Known(value), _)) => Some(value),
                Some((StrokeValue::Unverified, _)) => None,
            }
        }
        let inherited = parent.inherited;
        ResolvedNodeStroke {
            width: resolve(self.width, inherited.width),
            visible: resolve(self.visible, Some(inherited.visible)).unwrap_or(inherited.visible),
            join: resolve(self.join, Some(inherited.join)).unwrap_or(inherited.join),
            miter_limit: resolve(self.miter_limit, Some(inherited.miter_limit))
                .unwrap_or(inherited.miter_limit),
            #[cfg(feature = "layout-shoal-flat")]
            authored: [
                self.width.map(|(_, priority)| priority),
                self.join.map(|(_, priority)| priority),
                self.miter_limit.map(|(_, priority)| priority),
            ]
            .into_iter()
            .flatten()
            .any(|priority| priority >= Priority::Inline)
                || (self.width.is_none() && inherited.authored),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ResolvedNodeStroke {
    width: Option<f64>,
    visible: bool,
    join: Join,
    miter_limit: f64,
    #[cfg(feature = "layout-shoal-flat")]
    authored: bool,
}

impl Default for ResolvedNodeStroke {
    fn default() -> Self {
        Self {
            width: Some(1.0),
            visible: false,
            join: Join::Miter,
            miter_limit: 4.0,
            #[cfg(feature = "layout-shoal-flat")]
            authored: false,
        }
    }
}

impl ResolvedNodeStroke {
    pub(crate) fn pen(self, unverified_width: f64) -> Stroke {
        let width = if self.visible {
            self.width.unwrap_or(unverified_width)
        } else {
            0.0
        };
        Stroke::new(width.max(0.0))
            .with_join(self.join)
            .with_miter_limit(self.miter_limit)
    }

    #[cfg(feature = "layout-shoal-flat")]
    fn authored_pen(self, baked_width: bool) -> Option<Stroke> {
        let width = self.width?;
        ((self.authored || baked_width)
            && self.visible
            && width > 0.0
            && width <= f64::from(f32::MAX))
        .then(|| self.pen(width))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct NodeStrokeScope {
    inherited: ResolvedNodeStroke,
    class_sources: NodeStrokeSources,
}

impl NodeStrokeScope {
    pub(crate) fn terminal(self, name: &str, html_labels: bool) -> NodeStrokeSources {
        if html_labels || matches!(name, "rect" | "polygon" | "ellipse" | "circle" | "path") {
            self.class_sources
        } else {
            NodeStrokeSources::default()
        }
    }
}

/// Per-operation cache of the classDef CSSOM projection used by the stylesheet writer.
pub(crate) struct NodeStrokeClassStyles<'a> {
    definitions: &'a IndexMap<String, Vec<String>>,
    prepared: FxHashMap<usize, NodeStrokeSources>,
}

impl<'a> NodeStrokeClassStyles<'a> {
    pub(crate) fn new(definitions: &'a IndexMap<String, Vec<String>>) -> Self {
        Self {
            definitions,
            prepared: FxHashMap::default(),
        }
    }

    pub(crate) fn root(
        &mut self,
        compatibility: &FlowchartCompatibilityBinding,
        mut charge: impl FnMut(usize) -> Result<()>,
    ) -> Result<NodeStrokeScope> {
        let root = self.child(
            NodeStrokeScope::default(),
            ["root"].into_iter(),
            NodeStrokeSources::default(),
            compatibility,
            &mut charge,
        )?;
        self.child(
            root,
            ["nodes"].into_iter(),
            NodeStrokeSources::default(),
            compatibility,
            charge,
        )
    }

    pub(crate) fn child<'class>(
        &mut self,
        parent: NodeStrokeScope,
        classes: impl Iterator<Item = &'class str> + Clone,
        inline: NodeStrokeSources,
        compatibility: &FlowchartCompatibilityBinding,
        mut charge: impl FnMut(usize) -> Result<()>,
    ) -> Result<NodeStrokeScope> {
        let html = compatibility.html_labels;
        let mut direct = parent.terminal("g", html);
        direct.merge(inline);
        let mut class_sources = if html {
            NodeStrokeSources::default()
        } else {
            parent.class_sources
        };
        // SVG selectors are descendant selectors. The hand-drawn stylesheet restricts them to
        // ancestors that also carry .node or .cluster. HTML selectors use the immediate parent.
        if !self.definitions.is_empty()
            && (html
                || !compatibility.look.is_hand_drawn()
                || classes
                    .clone()
                    .any(|class| matches!(class, "node" | "cluster")))
        {
            for class in classes {
                charge(1)?;
                let Some((index, _, declarations)) = self.definitions.get_full(class) else {
                    continue;
                };
                let sources = match self.prepared.entry(index) {
                    std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        for declaration in declarations {
                            charge(declaration.len())?;
                        }
                        let mut sources = NodeStrokeSources::default();
                        for (property, declaration) in
                            FlowchartClassDefStyles::prepare(declarations).shape
                        {
                            sources.observe(
                                &property,
                                declaration.value(),
                                declaration.analysis(),
                                Priority::Class(index),
                            );
                        }
                        *entry.insert(sources)
                    }
                };
                // Every emitted classDef declaration is important. Equal-specificity classes
                // compete in catalog order, independently of their depth or class attribute order.
                class_sources.merge(sources);
            }
        }
        Ok(NodeStrokeScope {
            inherited: direct.resolve(parent),
            class_sources,
        })
    }

    #[cfg(feature = "layout-shoal-flat")]
    pub(crate) fn shoal_pen(
        &mut self,
        node: &merman_model::families::flowchart::render_graph::RenderNode,
        shape: FlowchartShape,
        local: &FlowchartCompiledStyles,
        compatibility: &FlowchartCompatibilityBinding,
        mut charge: impl FnMut(usize) -> Result<()>,
    ) -> Result<Option<Stroke>> {
        use FlowchartShape as S;

        let name = node.layout_shape.as_deref().unwrap_or("squareRect");
        let hand_drawn = compatibility.look.is_hand_drawn();
        let base = node_wrapper_class_for_look(node_wrapper_class_base(name), hand_drawn);
        let classes = base
            .split_ascii_whitespace()
            .chain(
                node_wrapper_assigned_classes(name, &node.classes)
                    .iter()
                    .flat_map(|class| class.split_ascii_whitespace()),
            )
            .chain(
                match shape {
                    S::Bpmn(shape) => shape.classes(),
                    _ => "",
                }
                .split_ascii_whitespace(),
            );
        let styled_node = classes.clone().any(|class| class == "node");
        let mut root = self.root(compatibility, &mut charge)?;
        let wrapped_in_link = node.link.as_ref().is_some_and(|link| !link.is_empty());
        if wrapped_in_link {
            root = self.child(
                root,
                std::iter::empty(),
                NodeStrokeSources::default(),
                compatibility,
                &mut charge,
            )?;
        }
        let mut parent = self.child(
            root,
            classes,
            NodeStrokeSources::default(),
            compatibility,
            &mut charge,
        )?;
        let mut inline = NodeStrokeSources::default();
        mermaid_style::visit_parsed_style_declarations(&local.node_style, |declaration| {
            inline.observe_inline(declaration);
        });
        let event_width = match shape {
            S::Bpmn(shape) => shape.event_rings().map(|(_, width)| width),
            _ => None,
        };
        // Most RoughJS writers bake the selected stroke into the contour's presentation
        // attributes. Their inline source style is on the wrapper, where the SVG stroke
        // width attribute on the child beats inheritance.
        let rough_attributes = hand_drawn
            && !matches!(
                shape,
                S::Anchor
                    | S::Bpmn(_)
                    | S::BraceLeft
                    | S::BraceRight
                    | S::Braces
                    | S::Choice
                    | S::CrossedCircle
                    | S::FilledCircle
                    | S::ForkJoin
                    | S::FramedCircle
                    | S::Hexagon
                    | S::ImageSquare
                    | S::Text
            );
        let groups: &[&str] = match shape {
            S::Anchor => &["anchor"],
            S::Bpmn(BpmnShape::Activity) => &["bpmn-activity-body"],
            S::Bpmn(BpmnShape::Annotation) => &["bpmn-annotation-body"],
            S::Bpmn(BpmnShape::Data | BpmnShape::DataStore) => &["bpmn-data-body"],
            S::Bpmn(BpmnShape::Gateway) => &["bpmn-gateway-body"],
            S::Bpmn(_) => &["bpmn-event-body"],
            S::DoubleCircle if hand_drawn => &["default", ""],
            S::SmallCircle if hand_drawn => &["state-start"],
            S::Bang
            | S::Circle
            | S::Cloud
            | S::Datastore
            | S::Folder
            | S::NotchedRectangle
            | S::Process
            | S::RoundedRectangle
            | S::Subroutine
                if hand_drawn =>
            {
                &["basic label-container"]
            }
            S::Cylinder | S::HorizontalCylinder | S::LinedCylinder | S::Note if hand_drawn => {
                &["basic label-container outer-path"]
            }
            S::Diamond
            | S::Ellipse
            | S::Hexagon
            | S::InvertedTrapezoid
            | S::LeanLeft
            | S::LeanRight
            | S::Trapezoid
                if hand_drawn =>
            {
                &[""]
            }
            S::Browser | S::Bucket | S::Console | S::DoubleCircle | S::PaperTape | S::Person => {
                &["basic label-container"]
            }
            S::BowTieRectangle
            | S::CurvedTrapezoid
            | S::Delay
            | S::DividedRectangle
            | S::Document
            | S::Hourglass
            | S::LinedDocument
            | S::ManualInput
            | S::NotchedPentagon
            | S::Odd
            | S::ShadedProcess
            | S::StackedDocument
            | S::Stadium
            | S::WindowPane => &["basic label-container outer-path"],
            S::StackedRectangle | S::TaggedDocument | S::TaggedRectangle => {
                &["basic label-container outer-path", ""]
            }
            S::CrossedCircle | S::FramedCircle | S::LightningBolt | S::ManualFile | S::Triangle => {
                &["outer-path"]
            }
            S::BraceLeft | S::BraceRight | S::Braces => &["text", ""],
            S::Choice | S::FilledCircle | S::ForkJoin | S::ImageSquare => &[""],
            _ => &[],
        };
        for (depth, group) in groups.iter().enumerate() {
            // BPMN event paint is emitted on the body group. The ring's own normal inline
            // width wins over inheritance but loses to an important rule on the ring itself.
            let group_style = if depth == 0 && (event_width.is_some() || rough_attributes) {
                inline
            } else {
                NodeStrokeSources::default()
            };
            parent = self.child(
                parent,
                group.split_ascii_whitespace(),
                group_style,
                compatibility,
                &mut charge,
            )?;
        }
        // All generated SVG class selectors target the same set of geometry elements.
        let mut sources = parent.terminal("path", compatibility.html_labels);
        let default_width = compatibility
            .stroke_width
            .parse::<f64>()
            .unwrap_or(f64::from(compatibility.node_stroke_width));
        let baked_width = local.admitted_stroke_width_value().map(f64::from);
        if shape == S::Anchor && (!compatibility.look.is_neo() || wrapped_in_link) {
            sources.compatibility(&compatibility.line_color, 0.0);
        } else if styled_node {
            sources.compatibility(
                &compatibility.node_border,
                if shape == S::Text { 0.0 } else { default_width },
            );
        } else if !matches!(shape, S::Bpmn(_) | S::Text) {
            let width = if rough_attributes && shape == S::DoubleCircle {
                2.5
            } else if rough_attributes {
                baked_width.unwrap_or(if local.stroke_width.is_some() {
                    1.3
                } else {
                    default_width
                })
            } else {
                default_width
            };
            sources.presentation(
                Some(
                    local
                        .stroke
                        .as_deref()
                        .unwrap_or(&compatibility.node_border),
                ),
                Some(width),
            );
        }
        if let Some(width) = event_width {
            replace(
                &mut sources.width,
                Some((StrokeValue::Known(width), Priority::Inline)),
            );
        } else if !rough_attributes
            && !matches!(
                shape,
                S::Anchor | S::SmallCircle | S::Bpmn(BpmnShape::Annotation)
            )
        {
            sources.merge(inline);
        }
        Ok(sources
            .resolve(parent)
            .authored_pen(rough_attributes && shape != S::DoubleCircle && baked_width.is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn definitions(entries: &[(&str, &[&str])]) -> IndexMap<String, Vec<String>> {
        entries
            .iter()
            .map(|(class, styles)| {
                (
                    (*class).to_owned(),
                    styles.iter().map(|style| (*style).to_owned()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn shape_stroke_follows_emitted_catalog_order_and_inline_priority() {
        let defs = definitions(&[
            ("node", &["stroke-width:96px"]),
            (
                "nodes",
                &["stroke-width:70px !important", "stroke-width:48px"],
            ),
            ("root", &["stroke-linejoin:bevel"]),
        ]);
        let theme = FlowchartCompatibilityBinding::resolve(
            &serde_json::json!({"htmlLabels": false, "look": "neo"}),
        );
        let mut styles = NodeStrokeClassStyles::new(&defs);
        let nodes = styles.root(&theme, |_| Ok(())).unwrap();
        let wrapper = styles
            .child(
                nodes,
                ["node", "default"].into_iter(),
                NodeStrokeSources::default(),
                &theme,
                |_| Ok(()),
            )
            .unwrap();
        let mut shape = wrapper.terminal("rect", false);
        shape.presentation(Some("none"), Some(0.0));
        shape.compatibility("black", 1.0);
        shape.observe_inline(mermaid_style::parse_style_declaration("stroke-width:10px").unwrap());
        let pen = shape.resolve(wrapper).pen(1.0);
        assert_eq!(pen.width, 48.0);
        assert_eq!(pen.join, Join::Bevel);

        mermaid_style::visit_parsed_style_declarations(
            "stroke-width:12px !important;stroke-width:2px;stroke-width:-4px !important;stroke-linejoin:round !important",
            |declaration| shape.observe_inline(declaration),
        );
        let pen = shape.resolve(wrapper).pen(1.0);
        assert_eq!(pen.width, 12.0);
        assert_eq!(pen.join, Join::Round);

        shape.observe_inline(
            mermaid_style::parse_style_declaration("stroke:none !important").unwrap(),
        );
        assert_eq!(shape.resolve(wrapper).pen(1.0).width, 0.0);
    }

    #[test]
    fn shape_stroke_respects_html_child_selectors_and_rough_node_scope() {
        let defs = definitions(&[
            ("nodes", &["stroke-width:48px"]),
            ("basic", &["stroke-width:24px"]),
        ]);
        for (html, look, wrapper_class, expected_width) in [
            (false, "neo", "node", 24.0),
            (true, "neo", "node", 24.0),
            (false, "handDrawn", "rough-node", 1.0),
        ] {
            let theme = FlowchartCompatibilityBinding::resolve(
                &serde_json::json!({"htmlLabels": html, "look": look}),
            );
            let mut styles = NodeStrokeClassStyles::new(&defs);
            let nodes = styles.root(&theme, |_| Ok(())).unwrap();
            let wrapper = styles
                .child(
                    nodes,
                    [wrapper_class].into_iter(),
                    NodeStrokeSources::default(),
                    &theme,
                    |_| Ok(()),
                )
                .unwrap();
            let mut shape = wrapper.terminal("path", html);
            shape.compatibility("black", 1.0);
            assert_eq!(
                shape.resolve(wrapper).pen(1.0).width,
                if !html && look == "neo" { 48.0 } else { 1.0 },
            );

            let group = styles
                .child(
                    wrapper,
                    ["basic"].into_iter(),
                    NodeStrokeSources::default(),
                    &theme,
                    |_| Ok(()),
                )
                .unwrap();
            let mut shape = group.terminal("path", html);
            shape.compatibility("black", 1.0);
            assert_eq!(shape.resolve(group).pen(1.0).width, expected_width);
        }
    }
}
