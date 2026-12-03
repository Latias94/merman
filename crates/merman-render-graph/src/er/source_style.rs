use cssparser::{Parser, Token};
use indexmap::IndexMap;
use merman_model::families::er::{ErClassDef, ErDiagramModel, ErEntity, ErSubgraph};
use merman_render_core::LayoutCluster;
use merman_render_core::mermaid_style::{
    CssCascadedValue, CssDeclarationWinner, CssFontSizeContext, ParsedStyleDeclaration,
    TextStyleCascade, is_label_style_key, parse_style_declaration,
};
use merman_render_core::resources::{OperationWorkError, OperationWorkMeter};
use merman_render_core::text::{TextStyle, is_css_wide_keyword};
use merman_render_core::theme_svg::edge_label_background::{
    adaptive_text_ink, literal_fill, literal_opacity,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

mod visual;

pub use visual::{ErRowVisual, ErSourceVisual, prepare_er_source_visuals};

#[derive(Debug, Clone)]
struct ErStyleDeclaration {
    property: Arc<str>,
    property_css: Arc<str>,
    value: Arc<str>,
    important: bool,
}

impl ErStyleDeclaration {
    fn from_parsed(parsed: &ParsedStyleDeclaration<'_>) -> Self {
        Self {
            property: Arc::from(parsed.property()),
            property_css: Arc::from(parsed.property_css()),
            value: Arc::from(parsed.value()),
            important: parsed.important(),
        }
    }

    fn property(&self) -> &str {
        &self.property
    }
    fn property_css(&self) -> &str {
        &self.property_css
    }
    fn value(&self) -> &str {
        &self.value
    }
    fn important(&self) -> bool {
        self.important
    }
}

/// Mermaid source styles resolved once for an ER entity. The theme plan and SVG writer consume the
/// same declarations for measurement and SVG emission.
#[derive(Debug, Clone, Default)]
pub struct ErEntitySourceStyle {
    rect_declarations: Arc<[ErStyleDeclaration]>,
    text_declarations: Arc<[ErStyleDeclaration]>,
    visual: ErSourceVisual,
}

impl ErEntitySourceStyle {
    pub const fn visual(&self) -> &ErSourceVisual {
        &self.visual
    }

    #[cfg(feature = "native-compact")]
    pub(super) fn has_unsupported_scene_style(&self) -> bool {
        self.rect_declarations.iter().any(|declaration| {
            !matches!(
                declaration.property(),
                "fill" | "stroke" | "stroke-width" | "fill-opacity" | "stroke-opacity" | "opacity"
            )
        }) || self.text_declarations.iter().any(|declaration| {
            !matches!(
                declaration.property(),
                "color" | "fill" | "font-family" | "font-size" | "font-weight" | "font-style"
            )
        })
    }

    pub fn retained_declaration_bytes(&self) -> usize {
        let mut bytes = 0usize;
        for declarations in [&self.rect_declarations, &self.text_declarations] {
            bytes = bytes
                .saturating_add(2 * std::mem::size_of::<usize>())
                .saturating_add(
                    declarations
                        .len()
                        .saturating_mul(std::mem::size_of::<ErStyleDeclaration>()),
                );
            for declaration in declarations.iter() {
                for value in [
                    declaration.property(),
                    declaration.property_css(),
                    declaration.value(),
                ] {
                    bytes = bytes
                        .saturating_add(value.len())
                        .saturating_add(2 * std::mem::size_of::<usize>());
                }
            }
        }
        bytes
    }
    pub fn label_style_css(&self, html_labels: bool) -> String {
        visual::label_style_css(self, html_labels)
    }

    pub fn text_style(&self, inherited: &TextStyle, root_size: f64) -> TextStyle {
        let mut cascade = TextStyleCascade::new(
            inherited,
            CssFontSizeContext::new(inherited.font_size, root_size),
        );
        for declaration in self.text_declarations.iter() {
            // styles2String emits the selected source value as important on each label layer.
            cascade.observe(declaration.property(), declaration.value(), true);
        }
        cascade.finish().into_owned()
    }

    fn typography_declarations(&self) -> impl Iterator<Item = &ErStyleDeclaration> {
        self.text_declarations.iter().filter(|declaration| {
            matches!(
                declaration.property(),
                "font-family" | "font-size" | "font-weight" | "font-style"
            )
        })
    }

    pub(super) fn has_source_typography(&self) -> bool {
        self.typography_declarations().next().is_some()
    }

    fn typography_style(&self) -> String {
        self.typography_declarations()
            .map(|declaration| {
                format!(
                    "{}:{} !important; ",
                    declaration.property_css(),
                    declaration.value()
                )
            })
            .collect()
    }

    pub fn label_style(&self, html_labels: bool) -> String {
        visual::label_style(self, html_labels)
    }

    pub fn rect_value(&self, property: &str) -> Option<&str> {
        last_source_style_value(&self.rect_declarations, property)
    }

    pub(super) fn text_value(&self, property: &str) -> Option<&str> {
        last_source_style_value(&self.text_declarations, property)
    }

    pub(super) fn adaptive_title_ink(&self, default_ink: &str) -> Option<&'static str> {
        if self.text_value("color").is_some() {
            return None;
        }
        adaptive_text_ink(
            literal_fill(self.opaque_fill()?)?,
            literal_fill(default_ink)?,
        )
    }

    pub(super) fn opaque_fill(&self) -> Option<&str> {
        self.fill().filter(|_| {
            ["opacity", "fill-opacity"].into_iter().all(|property| {
                self.rect_value(property)
                    .is_none_or(|value| literal_opacity(value) == Some(1.0))
            })
        })
    }

    pub fn fill(&self) -> Option<&str> {
        self.rect_value("fill")
    }

    pub fn stroke(&self) -> Option<&str> {
        self.rect_value("stroke")
    }
}

pub fn compile_er_entity_source_style(
    entity: &ErEntity,
    classes: &IndexMap<String, ErClassDef>,
) -> ErEntitySourceStyle {
    compile_er_entity_source_style_with_cascade(entity, classes, false)
}

pub(super) fn compile_er_entity_source_style_with_cascade(
    entity: &ErEntity,
    classes: &IndexMap<String, ErClassDef>,
    css_cascade: bool,
) -> ErEntitySourceStyle {
    compile_er_source_style(
        entity.css_classes.split_whitespace(),
        &entity.css_styles,
        classes,
        css_cascade,
    )
}

fn compile_er_subgraph_source_style(
    subgraph: &ErSubgraph,
    classes: &IndexMap<String, ErClassDef>,
    css_cascade: bool,
) -> ErEntitySourceStyle {
    compile_er_source_style(
        subgraph.classes.iter().map(String::as_str),
        &subgraph.css_styles,
        classes,
        css_cascade,
    )
}

fn compile_er_source_style<'a>(
    class_names: impl DoubleEndedIterator<Item = &'a str>,
    source_styles: &[String],
    classes: &IndexMap<String, ErClassDef>,
    css_cascade: bool,
) -> ErEntitySourceStyle {
    let mut seen_classes = BTreeSet::<&str>::new();
    let mut class_defs = class_names
        .rev()
        .filter(|class_name| seen_classes.insert(*class_name))
        .filter_map(|class_name| classes.get(class_name))
        .collect::<Vec<_>>();
    class_defs.reverse();
    if css_cascade {
        return compile_er_css_cascade(&class_defs, source_styles);
    }
    let mut rect_map = BTreeMap::<String, ErStyleDeclaration>::new();
    let mut text_map = BTreeMap::<String, ErStyleDeclaration>::new();

    for raw in class_defs.iter().flat_map(|class_def| &class_def.styles) {
        let Some(parsed) = parse_style_declaration(raw) else {
            continue;
        };
        let declaration = ErStyleDeclaration::from_parsed(&parsed);
        insert_er_box_declaration(&mut rect_map, &mut text_map, declaration);
    }
    for raw in class_defs
        .iter()
        .flat_map(|class_def| &class_def.text_styles)
    {
        let Some(parsed) = parse_style_declaration(raw) else {
            continue;
        };
        let declaration = ErStyleDeclaration::from_parsed(&parsed);
        insert_er_text_declaration(&mut text_map, declaration);
    }
    for raw in source_styles {
        let Some(parsed) = parse_style_declaration(raw) else {
            continue;
        };
        let declaration = ErStyleDeclaration::from_parsed(&parsed);
        insert_er_box_declaration(&mut rect_map, &mut text_map, declaration.clone());
        insert_er_text_declaration(&mut text_map, declaration);
    }

    ErEntitySourceStyle {
        visual: ErSourceVisual::default(),
        rect_declarations: ordered_declarations(&rect_map, &RECT_PROPERTIES).into(),
        text_declarations: ordered_declarations(&text_map, &TEXT_PROPERTIES).into(),
    }
}

const RECT_PROPERTIES: [&str; 7] = [
    "fill",
    "stroke",
    "stroke-width",
    "stroke-dasharray",
    "opacity",
    "fill-opacity",
    "stroke-opacity",
];
const TEXT_PROPERTIES: [&str; 6] = [
    "color",
    "font-family",
    "font-size",
    "font-weight",
    "font-style",
    "opacity",
];

fn compile_er_css_cascade<'a>(
    class_defs: &[&'a ErClassDef],
    source_styles: &'a [String],
) -> ErEntitySourceStyle {
    let mut rect = [None; RECT_PROPERTIES.len()];
    let mut text = [None; TEXT_PROPERTIES.len()];
    {
        let mut observe = |raw: &'a str, applies_to_rect: bool| {
            let Some(declaration) = parse_style_declaration(raw) else {
                return;
            };
            if applies_to_rect
                && (declaration.property() != "stroke-width"
                    || er_stroke_width_is_eligible(&declaration))
            {
                for (property, winner) in RECT_PROPERTIES.into_iter().zip(&mut rect) {
                    CssDeclarationWinner::observe(winner, property, &declaration);
                }
            }
            for (property, winner) in TEXT_PROPERTIES.into_iter().zip(&mut text) {
                // Opacity belongs to the painted box. This projection only resets text paint.
                if property != "opacity" && (declaration.property() != "all" || property == "color")
                {
                    CssDeclarationWinner::observe(winner, property, &declaration);
                }
            }
        };
        for class in class_defs {
            // The parser mirrors class color declarations in text_styles. Keep the original
            // positions from styles, while also accepting text-only declarations in typed models.
            let mut mirrored = BTreeSet::new();
            for raw in &class.styles {
                if !class.text_styles.is_empty() {
                    mirrored.insert(raw.as_str());
                }
                observe(raw, true);
            }
            for raw in &class.text_styles {
                if !mirrored.contains(raw.as_str()) {
                    observe(raw, false);
                }
            }
        }
        for raw in source_styles {
            observe(raw, true);
        }
    }
    ErEntitySourceStyle {
        visual: ErSourceVisual::default(),
        rect_declarations: RECT_PROPERTIES
            .into_iter()
            .zip(rect)
            .zip(["black", "none", "1", "none", "1", "1", "1"])
            .filter_map(|((name, winner), initial)| {
                Some(er_cascaded_declaration(
                    name,
                    winner?,
                    initial,
                    name != "opacity",
                ))
            })
            .collect(),
        text_declarations: TEXT_PROPERTIES
            .into_iter()
            .zip(text)
            .filter_map(|(name, winner)| {
                Some(er_cascaded_declaration(name, winner?, "initial", true))
            })
            .collect(),
    }
}

fn er_stroke_width_is_eligible(declaration: &ParsedStyleDeclaration<'_>) -> bool {
    let analysis = declaration.analysis();
    // Substitution can change how many components the stroke width has.
    if analysis.has_dynamic_reference_function()
        || analysis.absolute_length_or_number_px().is_some()
    {
        return true;
    }
    if let Some(keyword) = analysis.single_ident() {
        return is_css_wide_keyword(keyword);
    }
    if !analysis.is_single_component() {
        return false;
    }
    match Parser::new(declaration.value()).next() {
        Ok(Token::Dimension { .. } | Token::Percentage { .. }) => {
            declaration.html_box_length_px().is_ok()
        }
        // Keep numeric CSS expressions for the SVG consumer to evaluate.
        Ok(Token::Function(name)) => cssparser::match_ignore_ascii_case! { name.as_ref(),
            "attr" | "calc" | "min" | "max" | "clamp" | "round" | "mod" | "rem"
            | "sin" | "cos" | "tan" | "pow" | "sqrt" | "hypot" | "log" | "exp"
            | "abs" | "sign" | "progress" | "media-progress" | "container-progress"
            | "random" | "sibling-count" | "sibling-index" => true,
            _ => name.starts_with("--"),
        },
        _ => false,
    }
}

fn er_cascaded_declaration(
    property: &'static str,
    winner: CssDeclarationWinner<'_>,
    initial: &'static str,
    inherits: bool,
) -> ErStyleDeclaration {
    let value = match winner.value(inherits) {
        CssCascadedValue::Initial => initial,
        CssCascadedValue::Inherited => "inherit",
        CssCascadedValue::Specified(value) => value,
        CssCascadedValue::Unresolved => winner.raw_value(),
    };
    ErStyleDeclaration {
        property: Arc::from(property),
        property_css: Arc::from(winner.property_css().unwrap_or(property)),
        value: Arc::from(value),
        important: winner.important(),
    }
}

pub struct ErSubgraphSourceStyles<'model> {
    pub subgraphs: BTreeMap<&'model str, &'model ErSubgraph>,
    pub styles: BTreeMap<String, ErEntitySourceStyle>,
}

pub fn prepare_er_subgraph_source_styles<'model>(
    model: &'model ErDiagramModel,
    clusters: &[LayoutCluster],
    work_meter: &OperationWorkMeter,
) -> Result<ErSubgraphSourceStyles<'model>, OperationWorkError> {
    work_meter.charge(model.subgraphs.len())?;
    let mut subgraphs = BTreeMap::new();
    for subgraph in &model.subgraphs {
        subgraphs.entry(subgraph.id.as_str()).or_insert(subgraph);
    }
    let mut styles = BTreeMap::new();
    for cluster in clusters {
        let Some(subgraph) = subgraphs.get(cluster.id.as_str()) else {
            continue;
        };
        if styles.contains_key(&subgraph.id) {
            continue;
        }
        styles.insert(
            subgraph.id.clone(),
            prepare_er_subgraph_source_style(subgraph, &model.classes, work_meter, false)?,
        );
    }
    Ok(ErSubgraphSourceStyles { subgraphs, styles })
}

pub(super) fn prepare_er_subgraph_source_style(
    subgraph: &ErSubgraph,
    classes: &IndexMap<String, ErClassDef>,
    work_meter: &OperationWorkMeter,
    css_cascade: bool,
) -> Result<ErEntitySourceStyle, OperationWorkError> {
    work_meter.charge(1usize.saturating_add(subgraph.title.len()))?;
    for raw in &subgraph.css_styles {
        work_meter.charge(1usize.saturating_add(raw.len()))?;
    }
    charge_er_subgraph_class_style_work(&subgraph.classes, classes, work_meter)?;
    Ok(compile_er_subgraph_source_style(
        subgraph,
        classes,
        css_cascade,
    ))
}

fn charge_er_subgraph_class_style_work(
    class_names: &[String],
    classes: &IndexMap<String, ErClassDef>,
    work_meter: &OperationWorkMeter,
) -> Result<(), OperationWorkError> {
    let mut seen_classes = BTreeSet::new();
    for class_name in class_names {
        work_meter.charge(1usize.saturating_add(class_name.len()))?;
        if !seen_classes.insert(class_name.as_str()) {
            continue;
        }
        if let Some(class) = classes.get(class_name) {
            for raw in class.styles.iter().chain(&class.text_styles) {
                work_meter.charge(1usize.saturating_add(raw.len()))?;
            }
        }
    }
    Ok(())
}

fn insert_er_box_declaration(
    rect_map: &mut BTreeMap<String, ErStyleDeclaration>,
    text_map: &mut BTreeMap<String, ErStyleDeclaration>,
    declaration: ErStyleDeclaration,
) {
    let property = declaration.property();
    if RECT_PROPERTIES.contains(&property) {
        rect_map.insert(property.to_owned(), declaration.clone());
    }
    if is_label_style_key(property) {
        text_map.insert(property.to_owned(), declaration);
    }
}

fn insert_er_text_declaration(
    text_map: &mut BTreeMap<String, ErStyleDeclaration>,
    declaration: ErStyleDeclaration,
) {
    let property = declaration.property();
    if is_label_style_key(property) {
        text_map.insert(property.to_owned(), declaration);
    }
}

fn ordered_declarations(
    declarations: &BTreeMap<String, ErStyleDeclaration>,
    properties: &[&str],
) -> Vec<ErStyleDeclaration> {
    properties
        .iter()
        .filter_map(|property| declarations.get(*property).cloned())
        .collect()
}

fn last_source_style_value<'a>(
    declarations: &'a [ErStyleDeclaration],
    property: &str,
) -> Option<&'a str> {
    declarations
        .iter()
        .rev()
        .find(|declaration| declaration.property().eq_ignore_ascii_case(property))
        .map(ErStyleDeclaration::value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_render_core::resources::RenderResourcePolicy;

    fn css(strings: &[&str]) -> Vec<String> {
        strings.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn native_er_resolves_reset_paint_and_preserves_classic_source_style() {
        let source = css(&[
            "fill:white !important",
            "stroke:red",
            "opacity:.2",
            "fill-opacity:.5",
            "all:initial !important",
            "fill:blue",
            "stroke:green !important",
        ]);
        let styles =
            |native| compile_er_source_style(std::iter::empty(), &source, &IndexMap::new(), native);
        let native = styles(true);
        assert_eq!(native.fill(), Some("black"));
        assert_eq!(native.stroke(), Some("green"));
        assert_eq!(native.rect_value("opacity"), Some("1"));
        assert_eq!(native.rect_value("fill-opacity"), Some("1"));
        assert_eq!(native.rect_value("stroke-opacity"), Some("1"));
        assert_eq!(native.text_value("color"), Some("initial"));
        let classic = styles(false);
        assert_eq!(classic.fill(), Some("blue"));
        assert_eq!(classic.stroke(), Some("green"));
        assert_eq!(classic.rect_value("opacity"), Some(".2"));
        assert_eq!(classic.rect_value("fill-opacity"), Some(".5"));
        assert_eq!(classic.text_value("color"), None);
    }

    #[test]
    fn native_er_unset_inherits_paint_and_keeps_class_color_source_order() {
        let classes = IndexMap::from([(
            "accent".to_owned(),
            ErClassDef {
                id: "accent".to_owned(),
                styles: css(&["color:red", "fill:white", "opacity:.2", "all:unset"]),
                text_styles: css(&["color:red"]),
            },
        )]);
        let styles = |raw| compile_er_source_style(["accent"].into_iter(), raw, &classes, true);
        let inherited = styles(&[]);
        assert_eq!(inherited.fill(), Some("inherit"));
        assert_eq!(inherited.stroke(), Some("inherit"));
        assert_eq!(inherited.rect_value("fill-opacity"), Some("inherit"));
        assert_eq!(inherited.rect_value("opacity"), Some("1"));
        assert_eq!(inherited.text_value("color"), Some("inherit"));
        assert_eq!(inherited.adaptive_title_ink("white"), None);

        let overridden = styles(&css(&[
            "fill:var(--paint) !important",
            "fill:black",
            "opacity:.4 !important",
            "opacity:1",
        ]));
        assert_eq!(overridden.fill(), Some("var(--paint)"));
        assert_eq!(overridden.rect_value("opacity"), Some(".4"));
        assert_eq!(overridden.adaptive_title_ink("white"), None);
    }

    #[test]
    fn native_er_ignores_invalid_stroke_widths_before_selecting_paint() {
        let classes = IndexMap::new();
        for invalid in ["auto", "-2", "-2px", "-5%", "3deg", "3px 4px", "rgb(0 0 0)"] {
            let mut entity = ErEntity {
                css_styles: vec![
                    format!("stroke-width:{invalid} !important"),
                    "stroke-width:8px".to_owned(),
                ],
                ..Default::default()
            };
            let style = compile_er_entity_source_style_with_cascade(&entity, &classes, true);
            assert_eq!(style.rect_value("stroke-width"), Some("8px"), "{invalid}");
            entity.css_styles.reverse();
            let style = compile_er_entity_source_style_with_cascade(&entity, &classes, true);
            assert_eq!(style.rect_value("stroke-width"), Some("8px"), "{invalid}");
            let classic = compile_er_entity_source_style(&entity, &classes);
            assert_eq!(classic.rect_value("stroke-width"), Some(invalid));
        }
    }

    #[test]
    fn native_er_keeps_valid_and_deferred_stroke_width_winners() {
        let classes = IndexMap::new();
        for (value, expected) in [
            ("0", "0"),
            ("5", "5"),
            ("12PX", "12PX"),
            ("9pt", "9pt"),
            ("15%", "15%"),
            ("2rem", "2rem"),
            ("3dvw", "3dvw"),
            ("calc(1em + 2px)", "calc(1em + 2px)"),
            ("attr(data-width px)", "attr(data-width px)"),
            ("var(--width, 3px)", "var(--width, 3px)"),
            ("env(width, 3px)", "env(width, 3px)"),
            ("initial", "1"),
            ("INHERIT", "inherit"),
            ("unset", "inherit"),
            ("revert-layer", "revert-layer"),
        ] {
            let entity = ErEntity {
                css_styles: vec![
                    format!("stroke-width:{value} !important"),
                    "stroke-width:8px".to_owned(),
                ],
                ..Default::default()
            };
            let style = compile_er_entity_source_style_with_cascade(&entity, &classes, true);
            assert_eq!(style.rect_value("stroke-width"), Some(expected), "{value}");
        }
    }

    #[test]
    fn duplicate_subgraph_classes_charge_only_their_reference_work() {
        let classes = IndexMap::from([(
            "accent".to_string(),
            ErClassDef {
                id: "accent".to_string(),
                styles: vec!["fill:#123456".to_string()],
                text_styles: vec!["color:#654321".to_string()],
            },
        )]);
        let unique = vec!["accent".to_string()];
        let duplicate = vec!["accent".to_string(), "accent".to_string()];
        let unique_meter =
            OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let duplicate_meter =
            OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());

        charge_er_subgraph_class_style_work(&unique, &classes, &unique_meter)
            .expect("unique class work");
        charge_er_subgraph_class_style_work(&duplicate, &classes, &duplicate_meter)
            .expect("duplicate class work");

        assert_eq!(
            duplicate_meter.used() - unique_meter.used(),
            1 + "accent".len(),
            "a repeated class must not charge its declarations twice"
        );
    }
}
