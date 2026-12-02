//! The bounded classDef projection shared by source measurement and SVG class selectors.

#[cfg(test)]
use super::source_style::FlowchartSourceFacetStatus;
use super::source_style::FlowchartStyleDeclaration;
use indexmap::IndexMap;
use merman_render_core::{
    Result, mermaid_style,
    text::{self, TextStyle},
};
use rustc_hash::FxHashMap;
use std::borrow::Cow;
use std::cell::{RefCell, RefMut};
use std::sync::Arc;

/// The authored definitions for one operation and the facets of the fixed DOM shells it visits.
pub struct FlowchartClassDefinitions<'a> {
    source: &'a IndexMap<String, Vec<String>>,
    shells: RefCell<FxHashMap<&'static str, FlowchartPreparedClassShell>>,
}

impl<'a> FlowchartClassDefinitions<'a> {
    pub fn new(source: &'a IndexMap<String, Vec<String>>) -> Self {
        Self {
            source,
            shells: RefCell::default(),
        }
    }

    pub const fn source(&self) -> &'a IndexMap<String, Vec<String>> {
        self.source
    }

    pub fn prepare_shell(
        &self,
        class: &'static str,
        mut charge: impl FnMut(usize) -> Result<()>,
    ) -> Result<Option<RefMut<'_, FlowchartPreparedClassShell>>> {
        let Some(declarations) = self.source.get(class) else {
            return Ok(None);
        };
        let mut shells = self.shells.borrow_mut();
        if let std::collections::hash_map::Entry::Vacant(entry) = shells.entry(class) {
            let styles = FlowchartClassDefStyles::prepare_with_charge(declarations, &mut charge)?;
            entry.insert(FlowchartPreparedClassShell::new(&styles));
        }
        Ok(Some(RefMut::map(shells, |shells| {
            shells.get_mut(class).unwrap()
        })))
    }

    /// Edge preparation needs the complete CSSOM declarations to replay its emitted CSS checks.
    /// Leave the smaller terminal projection for subsequent consumers of the same class.
    pub fn prepare_shell_cssom(
        &self,
        class: &'static str,
        charge: impl FnMut(usize) -> Result<()>,
    ) -> Result<Option<FlowchartClassDefStyles>> {
        let Some(declarations) = self.source.get(class) else {
            return Ok(None);
        };
        let styles = FlowchartClassDefStyles::prepare_with_charge(declarations, charge)?;
        self.shells
            .borrow_mut()
            .entry(class)
            .or_insert_with(|| FlowchartPreparedClassShell::new(&styles));
        Ok(Some(styles))
    }
}

#[derive(Debug)]
pub struct FlowchartPreparedClassShell {
    shape_labels: FlowchartShellLabelStyles,
    text_labels: FlowchartShellLabelStyles,
    pub(crate) resets_properties: bool,
    pub paint: FlowchartShellPaint,
}

impl FlowchartPreparedClassShell {
    fn new(styles: &FlowchartClassDefStyles) -> Self {
        let shape = &styles.shape;
        Self {
            shape_labels: FlowchartShellLabelStyles::project(shape, "color"),
            text_labels: FlowchartShellLabelStyles::project(&styles.text, "fill"),
            resets_properties: shape.contains_key("all"),
            paint: FlowchartShellPaint {
                fill: shape.contains_key("fill"),
                stroke: shape.contains_key("stroke"),
                stroke_width: shape.contains_key("stroke-width"),
                radius: shape.contains_key("rx") || shape.contains_key("ry"),
            },
        }
    }

    #[cfg(feature = "layout-grid")]
    pub(crate) fn observe_grid_html_label_fonts(
        &self,
        cascade: &mut mermaid_style::TextStyleCascade<'_>,
    ) {
        for font in self.shape_labels.fonts.iter().flatten() {
            let declaration = &font.declaration;
            // The generated `.nodes > *` and `.nodes span` rules are both important.
            cascade.observe(declaration.property(), declaration.value(), true);
        }
    }
}

#[derive(Debug)]
pub struct FlowchartShellPaint {
    pub fill: bool,
    pub stroke: bool,
    pub stroke_width: bool,
    pub radius: bool,
}

#[derive(Debug, Default)]
struct FlowchartShellLabelStyles {
    foreground: Option<Arc<FlowchartStyleDeclaration>>,
    fonts: [Option<FlowchartShellFont>; 2],
}

#[derive(Debug)]
struct FlowchartShellFont {
    declaration: Arc<FlowchartStyleDeclaration>,
    measurable: bool,
}

impl FlowchartShellLabelStyles {
    fn project(cssom: &IndexMap<String, Arc<FlowchartStyleDeclaration>>, foreground: &str) -> Self {
        let mut labels = Self {
            foreground: cssom.get(foreground).cloned(),
            ..Self::default()
        };
        for (property, declaration) in cssom {
            let affected = match property.as_str() {
                "font-family" => [true, false],
                "font-size" => [false, true],
                "font" | "all" => {
                    let raw = format!("{property}:{}", declaration.value());
                    let inherits = matches!(declaration.value().trim(), "inherit" | "unset");
                    [
                        inherits
                            || mermaid_style::css_font_family_declaration_ownership([raw.as_str()])
                                != mermaid_style::CssFontFamilyOwnership::Inherited,
                        inherits
                            || mermaid_style::css_font_size_declaration_ownership([raw.as_str()])
                                != mermaid_style::CssFontSizeOwnership::Inherited,
                    ]
                }
                _ => [false, false],
            };
            for (owned, winner) in affected.into_iter().zip(&mut labels.fonts) {
                if owned {
                    *winner = Some(FlowchartShellFont {
                        declaration: Arc::clone(declaration),
                        measurable: false,
                    });
                }
            }
        }
        for font in labels.fonts.iter_mut().flatten() {
            font.measurable = match font.declaration.property() {
                "font-family" => {
                    text::parse_css_font_stack(font.declaration.value()).is_some()
                        && mermaid_style::is_static_css_font_family_list(font.declaration.value())
                }
                "font-size" => {
                    font.declaration
                        .svg_number_or_px()
                        .is_some_and(|size| size >= 0.0)
                        && font
                            .declaration
                            .resolve_font_size_px(mermaid_style::CssFontSizeContext::uniform(16.0))
                            .is_some()
                }
                _ => false,
            };
        }
        labels
    }
}

#[derive(Debug, Default)]
pub struct FlowchartClassDefStyles {
    pub shape: IndexMap<String, Arc<FlowchartStyleDeclaration>>,
    pub text: IndexMap<String, Arc<FlowchartStyleDeclaration>>,
}

impl FlowchartClassDefStyles {
    pub fn prepare(declarations: &[String]) -> Self {
        Self::prepare_with_charge(declarations, |_| Ok::<_, std::convert::Infallible>(()))
            .unwrap_or_else(|never| match never {})
    }

    pub(crate) fn prepare_with_charge<E>(
        declarations: &[String],
        mut charge: impl FnMut(usize) -> std::result::Result<(), E>,
    ) -> std::result::Result<Self, E> {
        let mut styles = Self::default();
        for raw in declarations.iter().rev() {
            charge(raw.len().max(1))?;
            Self::set(&mut styles.shape, raw);
            // Preserve FlowDB's source-sensitive textStyles transform before CSSOM identity.
            if raw.contains("color") {
                let raw = raw
                    .replacen("fill", "bgFill", 1)
                    .replacen("color", "fill", 1);
                Self::set(&mut styles.text, &raw);
            }
        }
        styles.shape.reverse();
        styles.text.reverse();
        Ok(styles)
    }

    fn set(styles: &mut IndexMap<String, Arc<FlowchartStyleDeclaration>>, raw: &str) {
        let Some(declaration) = FlowchartStyleDeclaration::parse(raw) else {
            return;
        };
        let property = declaration.property().to_owned();
        styles
            .entry(property)
            .or_insert_with(|| Arc::new(declaration));
    }
}

/// Fixed label shells emitted by the node and cluster writers, not arbitrary CSS selectors.
#[derive(Clone, Copy)]
pub struct FlowchartLabelDom<'a> {
    node: Option<(&'a str, bool)>,
    label: &'a str,
    label_type: &'a str,
    html: bool,
}

impl<'a> FlowchartLabelDom<'a> {
    pub fn node(
        shape: &'a str,
        label: &'a str,
        label_type: &'a str,
        html: bool,
        hand_drawn: bool,
    ) -> Self {
        Self {
            node: Some((shape, hand_drawn)),
            label,
            label_type,
            html,
        }
    }

    pub fn cluster(label: &'a str, label_type: &'a str, html: bool) -> Self {
        Self {
            node: None,
            label,
            label_type,
            html,
        }
    }

    /// The number is the fixed terminal depth, used only to distinguish direct glyph/content
    /// declarations from inherited outer-shell fonts. ClassDef order breaks ties at one depth.
    pub fn classes(self) -> Vec<(&'static str, u8)> {
        let mut classes = if let Some((shape, hand_drawn)) = self.node {
            let wrapper = if shape == "imageSquare" {
                "image-shape"
            } else if shape.starts_with("icon") {
                "icon-shape"
            } else if hand_drawn {
                "rough-node"
            } else {
                "node"
            };
            let mut classes = vec![("root", 0), ("nodes", 0), (wrapper, 0), ("label", 1)];
            if shape == "note" {
                classes.push(("noteLabel", 1));
            }
            if let Some(shape) = super::bpmn::BpmnShape::resolve(shape) {
                classes.extend(
                    shape
                        .classes()
                        .split_ascii_whitespace()
                        .map(|class| (class, 0)),
                );
            }
            if self.html && matches!(wrapper, "image-shape" | "icon-shape") {
                classes.push(("labelBkg", 0));
            }
            classes
        } else {
            vec![
                ("root", 0),
                ("clusters", 0),
                ("cluster", 0),
                ("cluster-label", 1),
            ]
        };
        if self.html {
            // The shared paragraph projection proves a real direct child of nodeLabel.
            // Unsupported raw block/Math descendants retain their existing local boundaries.
            if text::mermaid_markdown_wants_paragraph_wrap(self.label) {
                classes.push(("nodeLabel", 2));
                if self.node.is_some() && self.label_type == "markdown" {
                    classes.push(("markdown-node-label", 2));
                }
            }
        } else {
            classes.extend([("text-outer-tspan", 2), ("row", 2)]);
        }
        classes
    }
}

#[derive(Debug, Clone)]
pub struct FlowchartStructuralFontSource {
    pub(crate) declaration: Arc<FlowchartStyleDeclaration>,
    depth: u8,
    content_owned: bool,
    measurable: bool,
}

impl FlowchartStructuralFontSource {
    pub(crate) fn measurable(&self) -> bool {
        self.measurable
    }

    fn apply(&self, style: &mut Cow<'_, TextStyle>) {
        match self.declaration.property() {
            "font-family" => self
                .declaration
                .value()
                .clone_into(style.to_mut().font_family.get_or_insert_with(String::new)),
            "font-size" => {
                if let Some(size) = self.declaration.resolve_font_size_px(
                    mermaid_style::CssFontSizeContext::uniform(style.font_size),
                ) {
                    style.to_mut().font_size = size;
                }
            }
            _ => {}
        }
    }

    #[cfg(test)]
    fn status(&self) -> FlowchartSourceFacetStatus {
        FlowchartSourceFacetStatus::from_parts(true, self.measurable())
    }
}

#[derive(Debug, Default)]
pub struct FlowchartStructuralLabelTypography {
    pub(crate) font_stack: Option<FlowchartStructuralFontSource>,
    pub(crate) font_size: Option<FlowchartStructuralFontSource>,
    pub foreground: Option<FlowchartStructuralFontSource>,
}

impl FlowchartStructuralLabelTypography {
    pub fn prepare(
        class_defs: &FlowchartClassDefinitions<'_>,
        css_html_labels: bool,
        dom: FlowchartLabelDom<'_>,
        mut charge: impl FnMut(usize) -> Result<()>,
    ) -> Result<Self> {
        let mut result = Self::default();
        if class_defs.source.is_empty() {
            return Ok(result);
        }
        charge(dom.label.len())?;
        let classes = dom.classes();
        // Inspect only the fixed DOM shells, then restore stylesheet order. This avoids a
        // complete class catalog scan for every node while charging all parsed source bytes.
        let mut matching = Vec::new();
        for (class, depth) in classes {
            charge(1)?;
            if let Some(index) = class_defs.source.get_index_of(class) {
                matching.push((index, class, depth));
            }
        }
        matching.sort_by_key(|(index, ..)| *index);
        for (_, class, shell_depth) in matching {
            let Some(shell) = class_defs.prepare_shell(class, &mut charge)? else {
                continue;
            };
            // Native .class tspan is emitted in both CSS label modes. HTML glyphs use color
            // from .class span or the proven nodeLabel direct children, never shape fill.
            let foreground = if !dom.html {
                shell.text_labels.foreground.as_ref()
            } else if css_html_labels {
                shell.shape_labels.foreground.as_ref()
            } else {
                None
            };
            let foreground_depth = if dom.html && shell_depth == 2 { 2 } else { 0 };
            if let Some(declaration) = foreground
                && result
                    .foreground
                    .as_ref()
                    .is_none_or(|current| current.depth <= foreground_depth)
            {
                result.foreground = Some(FlowchartStructuralFontSource {
                    declaration: Arc::clone(declaration),
                    depth: foreground_depth,
                    content_owned: false,
                    measurable: false,
                });
            }
            if dom.html && !css_html_labels {
                continue;
            }
            let label_styles = if css_html_labels {
                &shell.shape_labels
            } else {
                &shell.text_labels
            };
            let (depth, content_owned) = if dom.html {
                (u8::from(shell_depth == 2), shell_depth == 2)
            } else if css_html_labels {
                (shell_depth, shell_depth > 0)
            } else {
                (0, true)
            };
            // With HTML selectors but native labels, root/nodes family inheritance stops
            // at the default .label family; node/BPMN>* directly reaches that label group.
            let stack_inherited =
                !dom.html && css_html_labels && matches!(class, "root" | "nodes" | "clusters");
            let [font_stack, font_size] = &label_styles.fonts;
            for (winner, slot) in [
                (
                    font_stack.as_ref().filter(|_| !stack_inherited),
                    &mut result.font_stack,
                ),
                (font_size.as_ref(), &mut result.font_size),
            ] {
                if let Some(winner) = winner
                    && slot.as_ref().is_none_or(|current| current.depth <= depth)
                {
                    *slot = Some(FlowchartStructuralFontSource {
                        declaration: Arc::clone(&winner.declaration),
                        depth,
                        content_owned,
                        measurable: winner.measurable,
                    });
                }
            }
        }
        Ok(result)
    }

    #[cfg(test)]
    fn font_size_status(&self) -> FlowchartSourceFacetStatus {
        self.font_size
            .as_ref()
            .map_or(FlowchartSourceFacetStatus::Absent, |source| source.status())
    }

    pub fn apply_to_parent<'a>(&self, mut parent: Cow<'a, TextStyle>) -> Cow<'a, TextStyle> {
        for source in self.font_stack.iter().chain(&self.font_size) {
            if source.measurable() && !source.content_owned {
                source.apply(&mut parent);
            }
        }
        parent
    }

    pub fn apply_to_content(&self, style: &mut Cow<'_, TextStyle>) {
        for source in self.font_stack.iter().chain(&self.font_size) {
            if source.measurable() && source.content_owned {
                source.apply(style);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classdef_cssom_order_is_the_order_of_last_accepted_declarations() {
        let mut declarations = (0..5_120)
            .map(|index| format!("--value-{index}:first"))
            .collect::<Vec<_>>();
        declarations.push("color:red".to_owned());
        declarations.extend(
            (0..5_120)
                .rev()
                .map(|index| format!("--value-{index}:last")),
        );
        declarations.extend(
            ["--value-17:url(unsafe.svg)", r"c\6flor:blue", "color:green"].map(str::to_owned),
        );
        let mut charged = 0;
        let styles = FlowchartClassDefStyles::prepare_with_charge(&declarations, |_| {
            charged += 1;
            Ok::<_, std::convert::Infallible>(())
        })
        .unwrap();
        assert_eq!(charged, declarations.len());
        assert_eq!(styles.shape.len(), 5_121);
        for (index, (property, declaration)) in (0..5_120).rev().zip(&styles.shape) {
            assert_eq!(property, &format!("--value-{index}"));
            assert_eq!(declaration.value(), "last");
        }
        assert_eq!(styles.shape.last().unwrap().0, "color");
        assert_eq!(styles.shape["color"].value(), "green");
        assert_eq!(styles.text["fill"].value(), "green");
    }

    #[test]
    fn structural_projection_bounds_catalog_work_and_propagates_rejection() {
        let source = "font-size:32px";
        let mut definitions = IndexMap::from([("root".to_owned(), vec![source.to_owned()])]);
        let dom = FlowchartLabelDom::node("squareRect", "WIDE", "text", true, false);
        let mut original_work = 0;
        let prepared = FlowchartStructuralLabelTypography::prepare(
            &FlowchartClassDefinitions::new(&definitions),
            true,
            dom,
            |units| {
                original_work += units;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            prepared.font_size_status(),
            FlowchartSourceFacetStatus::Admitted
        );
        assert!(original_work >= source.len() + "WIDE".len());

        for index in 0..1_000 {
            definitions.insert(
                format!("unrelated_{index}"),
                vec!["font-size:99px".to_owned()],
            );
        }
        let class_defs = FlowchartClassDefinitions::new(&definitions);
        let mut expanded_work = 0;
        let first = FlowchartStructuralLabelTypography::prepare(&class_defs, true, dom, |units| {
            expanded_work += units;
            Ok(())
        })
        .unwrap();
        assert_eq!(expanded_work, original_work);

        let mut reused_work = 0;
        let reused = FlowchartStructuralLabelTypography::prepare(&class_defs, true, dom, |units| {
            reused_work += units;
            Ok(())
        })
        .unwrap();
        assert_eq!(reused_work + source.len(), expanded_work);
        assert!(Arc::ptr_eq(
            &first.font_size.unwrap().declaration,
            &reused.font_size.unwrap().declaration,
        ));

        let rejected = FlowchartStructuralLabelTypography::prepare(
            &FlowchartClassDefinitions::new(&definitions),
            true,
            dom,
            |units| {
                if units == source.len() {
                    Err(merman_render_core::Error::InvalidModel {
                        message: "test work limit".to_owned(),
                    })
                } else {
                    Ok(())
                }
            },
        );
        assert!(
            rejected.is_err(),
            "source parsing must propagate the operation's work rejection"
        );
    }

    #[test]
    fn structural_label_shell_reuses_font_stack_admission_including_rejection() {
        let overlong = format!("\"{}\"", "a".repeat(1_024));
        let base = TextStyle::default();
        let dom = FlowchartLabelDom::node("squareRect", "Label", "text", false, false);
        for (value, expected) in [(overlong.as_str(), false), ("monospace", true)] {
            let definitions =
                IndexMap::from([("label".into(), vec![format!("font-family:{value}")])]);
            let classes = FlowchartClassDefinitions::new(&definitions);
            let mut prepared_declaration = None;
            for _ in 0..256 {
                let typography =
                    FlowchartStructuralLabelTypography::prepare(&classes, true, dom, |_| Ok(()))
                        .unwrap();
                let stack = typography
                    .font_stack
                    .as_ref()
                    .expect("label owns the font stack");
                let first =
                    prepared_declaration.get_or_insert_with(|| Arc::clone(&stack.declaration));
                assert!(Arc::ptr_eq(first, &stack.declaration));
                assert_eq!(stack.measurable(), expected);
                let mut style = Cow::Borrowed(&base);
                typography.apply_to_content(&mut style);
                let expected_family = if expected {
                    Some(value)
                } else {
                    base.font_family.as_deref()
                };
                assert_eq!(style.font_family.as_deref(), expected_family);
            }
        }
    }
}
