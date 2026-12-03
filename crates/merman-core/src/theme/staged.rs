//! Ordered execution for the classic Mermaid theme classes.
//!
//! Mermaid theme classes are mutable JavaScript objects, but their public behavior is a small,
//! deterministic staged protocol. The pinned theme sources use unconditional assignment,
//! JavaScript `||`, and JavaScript `??`.

use super::{
    ManagedThemeMap, MermaidThemeId, ThemeResolutionError, ThemeResult, clone_theme_map,
    format_theme_input, generated_theme_runtime, insert_theme_value, is_js_truthy,
    value_is_missing,
};
use crate::json_value::{clone_value_nonrecursive_with_control, number_value};
use crate::theme_color::{self, ColorAdjustment, ColorError};
use crate::{OperationControl, OperationControlResult};
use merman_model::config::SectionOverride;
use merman_model::presentation::ThemeEvaluationLimitExceeded;
use serde_json::{Map, Value};
use std::sync::{Arc, OnceLock};

mod base;
mod default;
mod extended;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StagedProgram {
    Default,
    Base,
    Dark,
    Forest,
    Neutral,
    Extended(extended::Program),
}

/// Runtime program and snapshot identity for one pinned Mermaid theme.
#[derive(Debug, Clone, Copy)]
pub(super) struct ThemeProgram {
    id: MermaidThemeId,
    staged: StagedProgram,
}

pub(super) enum ResolvedThemeVariables {
    Shared(&'static Arc<SectionOverride>),
    Owned(ManagedThemeMap),
}

const DEFAULT_COLOR_INPUTS: &[&str] = &[
    "primaryColor",
    "secondaryColor",
    "cScale0",
    "cScale1",
    "git0",
    "git1",
    "quadrant1Fill",
];

impl ThemeProgram {
    pub(super) fn resolve(id: MermaidThemeId) -> Self {
        let staged = match id {
            MermaidThemeId::Default => StagedProgram::Default,
            MermaidThemeId::Base => StagedProgram::Base,
            MermaidThemeId::Dark => StagedProgram::Dark,
            MermaidThemeId::Forest => StagedProgram::Forest,
            MermaidThemeId::Neutral => StagedProgram::Neutral,
            MermaidThemeId::Neo => StagedProgram::Extended(extended::Program::Neo),
            MermaidThemeId::NeoDark => StagedProgram::Extended(extended::Program::NeoDark),
            MermaidThemeId::Redux => StagedProgram::Extended(extended::Program::Redux),
            MermaidThemeId::ReduxDark => StagedProgram::Extended(extended::Program::ReduxDark),
            MermaidThemeId::ReduxColor => StagedProgram::Extended(extended::Program::ReduxColor),
            MermaidThemeId::ReduxDarkColor => {
                StagedProgram::Extended(extended::Program::ReduxDarkColor)
            }
            _ => unreachable!("every MermaidThemeId must have a theme program"),
        };
        Self { id, staged }
    }

    #[cfg(test)]
    fn resolve_variables(
        self,
        raw: Map<String, Value>,
    ) -> Result<Map<String, Value>, ThemeResolutionError> {
        let raw = ManagedThemeMap(raw);
        self.resolve_variables_controlled(Some(&raw), &OperationControl::new())
            .expect("a private operation control cannot be cancelled")
            .map(|resolved| match resolved {
                ResolvedThemeVariables::Shared(section) => {
                    clone_theme_map(super::theme_section_map(section))
                }
                ResolvedThemeVariables::Owned(map) => map.into_map(),
            })
    }

    pub(super) fn resolve_variables_controlled(
        self,
        raw: Option<&Map<String, Value>>,
        control: &OperationControl,
    ) -> OperationControlResult<Result<ResolvedThemeVariables, ThemeResolutionError>> {
        control.checkpoint()?;
        let explicit = Self::normalize_overrides_controlled(raw, control)?;
        if explicit.is_empty() {
            return Ok(self
                .resolve_without_overrides()
                .map(ResolvedThemeVariables::Shared));
        }
        Ok(Resolution::execute_controlled(self, &explicit, control)?
            .map(|resolution| ResolvedThemeVariables::Owned(resolution.variables)))
    }

    fn resolve_without_overrides(
        self,
    ) -> Result<&'static Arc<SectionOverride>, ThemeResolutionError> {
        type Cached = OnceLock<Result<Arc<SectionOverride>, ThemeResolutionError>>;
        static BASE: Cached = OnceLock::new();
        static DARK: Cached = OnceLock::new();
        static FOREST: Cached = OnceLock::new();
        static NEUTRAL: Cached = OnceLock::new();

        let resolved = match self.staged {
            StagedProgram::Default | StagedProgram::Extended(_) => {
                let runtime = generated_theme_runtime();
                return Ok(runtime.themes[self.id.as_str()]
                    .resolved_section(&runtime.key_table, &runtime.value_table));
            }
            StagedProgram::Base => &BASE,
            StagedProgram::Dark => &DARK,
            StagedProgram::Forest => &FOREST,
            StagedProgram::Neutral => &NEUTRAL,
        };
        resolved
            .get_or_init(|| {
                // Cache the staged executor's resolved values for an unmodified theme.
                Resolution::execute_controlled(self, &Map::new(), &OperationControl::new())
                    .expect("a private operation control cannot be cancelled")
                    .map(|resolution| {
                        Arc::new(SectionOverride::from_value(Value::Object(
                            resolution.variables.into_map(),
                        )))
                    })
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    fn prepared_constructor(self) -> &'static Map<String, Value> {
        let runtime = generated_theme_runtime();
        let constructors = &runtime.prepared_constructors;
        let snapshot = match self.staged {
            StagedProgram::Base => &constructors.base,
            StagedProgram::Dark => &constructors.dark,
            StagedProgram::Forest => &constructors.forest,
            StagedProgram::Neutral => &constructors.neutral,
            StagedProgram::Default | StagedProgram::Extended(_) => {
                unreachable!("snapshot-backed themes do not use a full constructor")
            }
        };
        runtime.resolved_snapshot(snapshot)
    }

    pub(super) fn generated_snapshot(self) -> &'static Map<String, Value> {
        let runtime = generated_theme_runtime();
        runtime.resolved_snapshot(&runtime.themes[self.id.as_str()])
    }

    pub(super) fn generated_dark_mode_snapshot(self) -> &'static Map<String, Value> {
        let runtime = generated_theme_runtime();
        runtime.resolved_override(&runtime.dark_mode_true_overrides[self.id.as_str()], || {
            self.generated_snapshot()
        })
    }

    fn calculation_snapshot(self, explicit: &Map<String, Value>) -> &'static Map<String, Value> {
        if explicit.get("darkMode").is_some_and(is_js_truthy) {
            self.generated_dark_mode_snapshot()
        } else {
            self.generated_snapshot()
        }
    }

    fn uses_resolved_snapshot(self) -> bool {
        matches!(
            self.staged,
            StagedProgram::Default | StagedProgram::Extended(_)
        )
    }

    fn exact_snapshot(self, explicit: &Map<String, Value>) -> Option<&'static Map<String, Value>> {
        if self.uses_resolved_snapshot()
            && explicit
                .keys()
                .all(|key| matches!(key.as_str(), "darkMode" | "fontFamily" | "fontSize"))
        {
            Some(self.calculation_snapshot(explicit))
        } else {
            None
        }
    }

    #[cfg(test)]
    pub(super) fn normalize_overrides(raw: Map<String, Value>) -> ManagedThemeMap {
        Self::normalize_overrides_controlled(Some(&ManagedThemeMap(raw)), &OperationControl::new())
            .expect("a private operation control cannot be cancelled")
    }

    fn normalize_overrides_controlled(
        raw: Option<&Map<String, Value>>,
        control: &OperationControl,
    ) -> OperationControlResult<ManagedThemeMap> {
        // Mermaid's config merge skips top-level null theme variables before Theme.calculate().
        // Nested nulls and all other falsy values are still part of the explicit input.
        let mut explicit = ManagedThemeMap::default();
        if let Some(map) = raw {
            copy_explicit_entries(&mut explicit, map, control, |value| !value.is_null())?;
        }
        Ok(explicit)
    }

    fn validate_evaluated_inputs(
        self,
        explicit: &Map<String, Value>,
        control: &OperationControl,
    ) -> ThemeResult<()> {
        let inputs = match self.staged {
            StagedProgram::Default => DEFAULT_COLOR_INPUTS,
            StagedProgram::Extended(program) => program.evaluated_color_inputs(),
            StagedProgram::Base
            | StagedProgram::Dark
            | StagedProgram::Forest
            | StagedProgram::Neutral => &[],
        };
        for key in inputs {
            let Some(value) = explicit.get(*key) else {
                continue;
            };
            if value.is_null() {
                continue;
            }
            let Value::String(color) = value else {
                return Err(ColorError::UnsupportedFormat {
                    input: format_theme_input(value, control)?,
                }
                .into());
            };
            theme_color::ThemeColor::parse(color)?;
        }
        Ok(())
    }
}

pub(super) struct ThemeState<'a> {
    variables: ManagedThemeMap,
    theme_color_iterations: usize,
    control: &'a OperationControl,
}

pub(super) struct Resolution {
    pub(super) variables: ManagedThemeMap,
    #[cfg(test)]
    trace: ResolutionTrace,
}

#[cfg(test)]
pub(super) struct ResolutionTrace {
    pub(super) constructor_prepared: ManagedThemeMap,
    pub(super) overrides_applied: ManagedThemeMap,
    pub(super) after_update: ManagedThemeMap,
    pub(super) explicit_replay: ManagedThemeMap,
    pub(super) final_resolved: ManagedThemeMap,
}

impl<'a> ThemeState<'a> {
    fn constructor(variables: Map<String, Value>, control: &'a OperationControl) -> Self {
        Self {
            variables: ManagedThemeMap(variables),
            theme_color_iterations: 0,
            control,
        }
    }

    fn overlay_explicit(&mut self, explicit: &Map<String, Value>) -> OperationControlResult<()> {
        copy_explicit_entries(&mut self.variables, explicit, self.control, |_| true)
    }

    fn color(&self, key: &str) -> ThemeResult<String> {
        Ok(self
            .variables
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .ok_or_else(|| missing_value_error(key))?)
    }

    pub(super) fn required_color(&self, key: &str) -> ThemeResult<String> {
        super::required_color(&self.variables, key, self.control)
    }

    fn clone_value(&self, value: &Value) -> OperationControlResult<Value> {
        clone_explicit_value(value, self.control)
    }

    fn truthy_from(&self, key: &str) -> Option<&Value> {
        self.variables.get(key).filter(|value| is_js_truthy(value))
    }

    /// Execute an unconditional JavaScript assignment.
    fn assign(
        &mut self,
        target: &str,
        compute: impl FnOnce(&Self) -> ThemeResult<Value>,
    ) -> ThemeResult<()> {
        let value = compute(self)?;
        insert_theme_value(&mut self.variables, target.to_string(), value);
        Ok(())
    }

    /// Execute `target = target || fallback`, including short-circuit evaluation.
    fn assign_if_falsy(
        &mut self,
        target: &str,
        fallback: impl FnOnce(&Self) -> ThemeResult<Value>,
    ) -> ThemeResult<()> {
        if value_is_missing(&self.variables, target) {
            self.assign(target, fallback)?;
        }
        Ok(())
    }

    /// Execute `target = target ?? fallback`, without treating other falsy values as absent.
    fn assign_if_nullish(
        &mut self,
        target: &str,
        fallback: impl FnOnce(&Self) -> ThemeResult<Value>,
    ) -> ThemeResult<()> {
        if self.variables.get(target).is_none_or(Value::is_null) {
            self.assign(target, fallback)?;
        }
        Ok(())
    }
}

impl std::ops::Deref for ThemeState<'_> {
    type Target = Map<String, Value>;

    fn deref(&self) -> &Self::Target {
        &self.variables
    }
}

impl std::ops::DerefMut for ThemeState<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.variables
    }
}

fn finish_evaluation<T>(
    result: ThemeResult<T>,
    control: &OperationControl,
) -> OperationControlResult<ThemeResult<T>> {
    match result {
        Err(ThemeResolutionError::Cancelled(error)) => Err(error),
        other => {
            control.checkpoint()?;
            Ok(other)
        }
    }
}

impl Resolution {
    #[cfg(test)]
    pub(super) fn execute(
        theme: ThemeProgram,
        explicit: &Map<String, Value>,
    ) -> Result<Self, ThemeResolutionError> {
        Self::execute_controlled(theme, explicit, &OperationControl::new())
            .expect("a private operation control cannot be cancelled")
    }

    fn execute_controlled(
        theme: ThemeProgram,
        explicit: &Map<String, Value>,
        control: &OperationControl,
    ) -> OperationControlResult<Result<Self, ThemeResolutionError>> {
        if let Err(error) =
            finish_evaluation(theme.validate_evaluated_inputs(explicit, control), control)?
        {
            return Ok(Err(error));
        }
        let exact = theme.exact_snapshot(explicit);
        let variables = match exact {
            Some(snapshot) => clone_theme_map(snapshot),
            // Snapshot-backed programs fill missing values during their update.
            None if theme.uses_resolved_snapshot() => Map::new(),
            None => clone_theme_map(theme.prepared_constructor()),
        };
        let mut state = ThemeState::constructor(variables, control);
        #[cfg(test)]
        let constructor_prepared = ManagedThemeMap(clone_theme_map(&state.variables));

        if exact.is_none() {
            state.overlay_explicit(explicit)?;
        }
        #[cfg(test)]
        let overrides_applied = ManagedThemeMap(clone_theme_map(&state.variables));

        // Snapshot-backed programs use fixed palette arrays and replay THEME_COLOR_LIMIT.
        if !theme.uses_resolved_snapshot() {
            match theme_color_iteration_count(&state) {
                Ok(iterations) => state.theme_color_iterations = iterations,
                Err(error) => return finish_evaluation(Err(error.into()), control),
            }
        }

        if exact.is_none() {
            let updated = match theme.staged {
                StagedProgram::Default => default::update(&mut state, &theme, explicit),
                StagedProgram::Base => base::update(&mut state),
                StagedProgram::Dark => update_dark(&mut state),
                StagedProgram::Forest => update_forest(&mut state),
                StagedProgram::Neutral => update_neutral(&mut state),
                StagedProgram::Extended(program) => extended::update(
                    program,
                    &mut state,
                    theme.calculation_snapshot(explicit),
                    explicit,
                ),
            };
            if let Err(error) = finish_evaluation(updated, control)? {
                return Ok(Err(error));
            }
        }
        #[cfg(test)]
        let after_update = ManagedThemeMap(clone_theme_map(&state.variables));

        if theme.staged == StagedProgram::Default && !explicit.is_empty() {
            default::restore_baseline_palette(&mut state.variables, theme.generated_snapshot());
        }
        replay_explicit(&mut state.variables, explicit, control)?;
        #[cfg(test)]
        let explicit_replay = ManagedThemeMap(clone_theme_map(&state.variables));

        if theme.staged == StagedProgram::Base
            && explicit.contains_key("nodeBorder")
            && !explicit.contains_key("useGradient")
        {
            insert_theme_value(
                &mut state.variables,
                "useGradient".to_string(),
                Value::Bool(false),
            );
        }

        control.checkpoint()?;
        Ok(Ok(Self {
            #[cfg(test)]
            trace: ResolutionTrace {
                constructor_prepared,
                overrides_applied,
                after_update,
                explicit_replay,
                final_resolved: ManagedThemeMap(clone_theme_map(&state.variables)),
            },
            variables: state.variables,
        }))
    }

    #[cfg(test)]
    pub(super) const fn trace(&self) -> &ResolutionTrace {
        &self.trace
    }
}

fn clone_explicit_value(
    value: &Value,
    control: &OperationControl,
) -> OperationControlResult<Value> {
    match value {
        Value::Array(_) | Value::Object(_) => clone_value_nonrecursive_with_control(value, control),
        scalar => Ok(scalar.clone()),
    }
}

fn copy_explicit_entries(
    target: &mut Map<String, Value>,
    explicit: &Map<String, Value>,
    control: &OperationControl,
    include: impl Fn(&Value) -> bool,
) -> OperationControlResult<()> {
    for (index, (key, value)) in explicit.iter().enumerate() {
        if index.is_multiple_of(128) {
            control.checkpoint()?;
        }
        if include(value) {
            insert_theme_value(target, key.clone(), clone_explicit_value(value, control)?);
        }
    }
    Ok(())
}

pub(super) fn replay_explicit(
    variables: &mut Map<String, Value>,
    explicit: &Map<String, Value>,
    control: &OperationControl,
) -> OperationControlResult<()> {
    for (index, (key, value)) in explicit.iter().enumerate() {
        if index.is_multiple_of(128) {
            control.checkpoint()?;
        }
        if let Some(target) = variables.get_mut(key).and_then(Value::as_object_mut)
            && let Value::Object(children) = value
        {
            // Mermaid's applyOverride keeps generated siblings and replaces authored children.
            copy_explicit_entries(target, children, control, |_| true)?;
        } else {
            insert_theme_value(
                variables,
                key.clone(),
                clone_explicit_value(value, control)?,
            );
        }
    }
    Ok(())
}

fn missing_value_error(key: &str) -> ColorError {
    ColorError::UnsupportedFormat {
        input: format!("missing or non-color theme value `{key}`"),
    }
}

fn transform_color(
    value: &Value,
    control: &OperationControl,
    transform: impl FnOnce(&str) -> Result<String, ColorError>,
) -> ThemeResult<Value> {
    let Some(input) = value.as_str().filter(|value| !value.is_empty()) else {
        return Err(ColorError::UnsupportedFormat {
            input: format_theme_input(value, control)?,
        }
        .into());
    };
    Ok(Value::String(transform(input)?))
}

fn transform_from(
    stage: &ThemeState,
    key: &str,
    transform: impl FnOnce(&str) -> Result<String, ColorError>,
) -> ThemeResult<Value> {
    let value = stage.get(key).ok_or_else(|| missing_value_error(key))?;
    transform_color(value, stage.control, transform)
}

fn copy(stage: &ThemeState, key: &str) -> ThemeResult<Value> {
    let value = stage.get(key).ok_or_else(|| missing_value_error(key))?;
    Ok(stage.clone_value(value)?)
}

fn first_truthy(stage: &ThemeState, keys: &[&str]) -> ThemeResult<Value> {
    let Some((last, candidates)) = keys.split_last() else {
        return Err(missing_value_error("empty JavaScript OR chain").into());
    };
    if let Some(value) = candidates
        .iter()
        .filter_map(|key| stage.variables.get(*key))
        .find(|value| is_js_truthy(value))
    {
        Ok(stage.clone_value(value)?)
    } else {
        copy(stage, last)
    }
}

fn for_theme_color_indices(
    stage: &mut ThemeState,
    mut execute: impl FnMut(&mut ThemeState, usize) -> ThemeResult<()>,
) -> ThemeResult<()> {
    for index in 0..stage.theme_color_iterations {
        execute(stage, index)?;
    }
    Ok(())
}

fn theme_color_iteration_count(stage: &ThemeState) -> Result<usize, ThemeEvaluationLimitExceeded> {
    merman_model::presentation::theme_color_iterations(stage.variables.get("THEME_COLOR_LIMIT"))
}

fn adjusted(stage: &ThemeState, key: &str, adjustment: ColorAdjustment) -> ThemeResult<Value> {
    transform_from(stage, key, |color| theme_color::adjust(color, adjustment))
}

fn lightened(stage: &ThemeState, key: &str, amount: f64) -> ThemeResult<Value> {
    transform_from(stage, key, |color| theme_color::lighten(color, amount))
}

fn darkened(stage: &ThemeState, key: &str, amount: f64) -> ThemeResult<Value> {
    transform_from(stage, key, |color| theme_color::darken(color, amount))
}

fn inverted(stage: &ThemeState, key: &str) -> ThemeResult<Value> {
    transform_from(stage, key, theme_color::invert)
}

struct ObjectBuilder<'a> {
    stage: &'a ThemeState<'a>,
    source_key: &'a str,
    object: ManagedThemeMap,
}

impl<'a> ObjectBuilder<'a> {
    fn new(stage: &'a ThemeState<'a>, source_key: &'a str) -> Self {
        Self {
            stage,
            source_key,
            object: ManagedThemeMap::default(),
        }
    }

    fn truthy_or(
        &mut self,
        field: &str,
        fallback: impl FnOnce(&ThemeState) -> ThemeResult<Value>,
    ) -> ThemeResult<()> {
        let current = self
            .stage
            .variables
            .get(self.source_key)
            .and_then(Value::as_object)
            .and_then(|object| object.get(field))
            .filter(|value| is_js_truthy(value));
        let value = match current {
            Some(value) => self.stage.clone_value(value)?,
            None => fallback(self.stage)?,
        };
        self.field(field, value);
        Ok(())
    }

    fn field(&mut self, field: &str, value: Value) {
        insert_theme_value(&mut self.object, field.to_string(), value);
    }

    fn finish(self) -> Value {
        Value::Object(self.object.into_map())
    }
}

fn update_journey(stage: &mut ThemeState) -> ThemeResult<()> {
    for (target, source, hue) in [
        ("fillType0", "primaryColor", 0.0),
        ("fillType1", "secondaryColor", 0.0),
        ("fillType2", "primaryColor", 64.0),
        ("fillType3", "secondaryColor", 64.0),
        ("fillType4", "primaryColor", -64.0),
        ("fillType5", "secondaryColor", -64.0),
        ("fillType6", "primaryColor", 128.0),
        ("fillType7", "secondaryColor", 128.0),
    ] {
        stage.assign(target, |stage| {
            if hue == 0.0 {
                copy(stage, source)
            } else {
                adjusted(stage, source, ColorAdjustment::hsl(hue, 0.0, 0.0))
            }
        })?;
    }
    Ok(())
}

fn update_quadrant(stage: &mut ThemeState) -> ThemeResult<()> {
    stage.assign_if_falsy("quadrant1Fill", |stage| copy(stage, "primaryColor"))?;
    for (target, amount) in [
        ("quadrant2Fill", 5.0),
        ("quadrant3Fill", 10.0),
        ("quadrant4Fill", 15.0),
    ] {
        stage.assign_if_falsy(target, |stage| {
            adjusted(
                stage,
                "primaryColor",
                ColorAdjustment::rgb(amount, amount, amount),
            )
        })?;
    }
    stage.assign_if_falsy("quadrant1TextFill", |stage| copy(stage, "primaryTextColor"))?;
    for (target, amount) in [
        ("quadrant2TextFill", -5.0),
        ("quadrant3TextFill", -10.0),
        ("quadrant4TextFill", -15.0),
    ] {
        stage.assign_if_falsy(target, |stage| {
            adjusted(
                stage,
                "primaryTextColor",
                ColorAdjustment::rgb(amount, amount, amount),
            )
        })?;
    }

    // JavaScript parses this upstream expression as
    // `(quadrantPointFill || isDark(quadrant1Fill)) ? lighten(...) : darken(...)`.
    stage.assign("quadrantPointFill", |stage| {
        let existing_is_truthy = stage
            .variables
            .get("quadrantPointFill")
            .is_some_and(is_js_truthy);
        let quadrant = stage.color("quadrant1Fill")?;
        let lighten = existing_is_truthy || theme_color::is_dark(&quadrant)?;
        let value = if lighten {
            theme_color::lighten(&quadrant, f64::NAN)?
        } else {
            theme_color::darken(&quadrant, f64::NAN)?
        };
        Ok(Value::String(value))
    })?;

    for target in [
        "quadrantPointTextFill",
        "quadrantXAxisTextFill",
        "quadrantYAxisTextFill",
        "quadrantTitleFill",
    ] {
        stage.assign_if_falsy(target, |stage| copy(stage, "primaryTextColor"))?;
    }
    for target in [
        "quadrantInternalBorderStrokeFill",
        "quadrantExternalBorderStrokeFill",
    ] {
        stage.assign_if_falsy(target, |stage| copy(stage, "primaryBorderColor"))?;
    }
    Ok(())
}

fn update_cynefin(
    stage: &mut ThemeState,
    cliff_color: &str,
    complex_background: &str,
    complicated_background: &str,
    chaotic_background: &str,
    clear_background: &str,
    confusion_background: &str,
) -> ThemeResult<()> {
    stage.assign("cynefin", |stage| {
        let mut object = ObjectBuilder::new(stage, "cynefin");
        object.truthy_or("domainFontSize", |_| Ok(Value::from(16)))?;
        object.truthy_or("itemFontSize", |_| Ok(Value::from(12)))?;
        object.truthy_or("boundaryColor", |stage| copy(stage, "lineColor"))?;
        object.truthy_or("boundaryWidth", |_| Ok(Value::from(2)))?;
        object.truthy_or("cliffColor", |_| Ok(Value::String(cliff_color.to_string())))?;
        object.truthy_or("cliffWidth", |_| Ok(Value::from(4)))?;
        object.truthy_or("arrowColor", |stage| copy(stage, "lineColor"))?;
        object.truthy_or("arrowWidth", |_| Ok(Value::from(2)))?;
        object.truthy_or("complexBg", |_| {
            Ok(Value::String(complex_background.to_string()))
        })?;
        object.truthy_or("complicatedBg", |_| {
            Ok(Value::String(complicated_background.to_string()))
        })?;
        object.truthy_or("chaoticBg", |_| {
            Ok(Value::String(chaotic_background.to_string()))
        })?;
        object.truthy_or("clearBg", |_| {
            Ok(Value::String(clear_background.to_string()))
        })?;
        object.truthy_or("confusionBg", |_| {
            Ok(Value::String(confusion_background.to_string()))
        })?;
        object.truthy_or("textColor", |stage| copy(stage, "textColor"))?;
        object.truthy_or("labelColor", |stage| copy(stage, "primaryTextColor"))?;
        Ok(object.finish())
    })
}

fn update_xy_chart(stage: &mut ThemeState, palette: &str) -> ThemeResult<()> {
    stage.assign("xyChart", |stage| {
        let mut object = ObjectBuilder::new(stage, "xyChart");
        object.truthy_or("backgroundColor", |stage| copy(stage, "background"))?;
        for field in [
            "titleColor",
            "dataLabelColor",
            "legendTextColor",
            "xAxisTitleColor",
            "xAxisLabelColor",
            "xAxisTickColor",
            "xAxisLineColor",
            "yAxisTitleColor",
            "yAxisLabelColor",
            "yAxisTickColor",
            "yAxisLineColor",
        ] {
            object.truthy_or(field, |stage| copy(stage, "primaryTextColor"))?;
        }
        object.truthy_or("plotColorPalette", |_| {
            Ok(Value::String(palette.to_string()))
        })?;
        Ok(object.finish())
    })
}

fn update_radar(stage: &mut ThemeState) -> ThemeResult<()> {
    stage.assign("radar", |stage| {
        let mut object = ObjectBuilder::new(stage, "radar");
        object.truthy_or("axisColor", |stage| copy(stage, "lineColor"))?;
        object.truthy_or("axisStrokeWidth", |_| Ok(Value::from(2)))?;
        object.truthy_or("axisLabelFontSize", |_| Ok(Value::from(12)))?;
        object.truthy_or("curveOpacity", |_| Ok(number_value(0.5)))?;
        object.truthy_or("curveStrokeWidth", |_| Ok(Value::from(2)))?;
        object.truthy_or("graticuleColor", |_| {
            Ok(Value::String("#DEDEDE".to_string()))
        })?;
        object.truthy_or("graticuleStrokeWidth", |_| Ok(Value::from(1)))?;
        object.truthy_or("graticuleOpacity", |_| Ok(number_value(0.3)))?;
        object.truthy_or("legendBoxSize", |_| Ok(Value::from(12)))?;
        object.truthy_or("legendFontSize", |_| Ok(Value::from(12)))?;
        Ok(object.finish())
    })
}

fn update_packet(stage: &mut ThemeState, fill_source: &str) -> ThemeResult<()> {
    stage.assign("packet", |stage| {
        let mut object = ObjectBuilder::new(stage, "packet");
        for field in [
            "startByteColor",
            "endByteColor",
            "labelColor",
            "titleColor",
            "blockStrokeColor",
        ] {
            object.field(field, copy(stage, "primaryTextColor")?);
        }
        object.field("blockFillColor", copy(stage, fill_source)?);
        Ok(object.finish())
    })
}

fn update_wardley(
    stage: &mut ThemeState,
    evolution_color: &str,
    fill_source: &str,
) -> ThemeResult<()> {
    stage.assign_if_falsy("wardleyEvolutionColor", |_| {
        Ok(Value::String(evolution_color.to_string()))
    })?;
    stage.assign("wardley", |stage| {
        let mut object = ObjectBuilder::new(stage, "wardley");
        object.truthy_or("backgroundColor", |stage| copy(stage, "background"))?;
        object.truthy_or("axisColor", |stage| copy(stage, "lineColor"))?;
        object.truthy_or("axisTextColor", |stage| copy(stage, "primaryTextColor"))?;
        object.truthy_or("gridColor", |stage| copy(stage, "gridColor"))?;
        object.truthy_or("componentFill", |stage| copy(stage, fill_source))?;
        object.truthy_or("componentStroke", |stage| copy(stage, "lineColor"))?;
        object.truthy_or("componentLabelColor", |stage| {
            copy(stage, "primaryTextColor")
        })?;
        object.truthy_or("linkStroke", |stage| copy(stage, "lineColor"))?;
        object.truthy_or("evolutionStroke", |stage| {
            copy(stage, "wardleyEvolutionColor")
        })?;
        object.truthy_or("annotationStroke", |stage| copy(stage, "lineColor"))?;
        object.truthy_or("annotationTextColor", |stage| {
            copy(stage, "primaryTextColor")
        })?;
        object.truthy_or("annotationFill", |stage| copy(stage, fill_source))?;
        Ok(object.finish())
    })
}

fn update_requirement(
    stage: &mut ThemeState,
    relation_background: impl FnOnce(&ThemeState) -> ThemeResult<Value>,
) -> ThemeResult<()> {
    stage.assign_if_falsy("requirementBackground", |stage| copy(stage, "primaryColor"))?;
    stage.assign_if_falsy("requirementBorderColor", |stage| {
        copy(stage, "primaryBorderColor")
    })?;
    stage.assign_if_falsy("requirementBorderSize", |_| {
        Ok(Value::String("1".to_string()))
    })?;
    stage.assign_if_falsy("requirementTextColor", |stage| {
        copy(stage, "primaryTextColor")
    })?;
    stage.assign_if_falsy("relationColor", |stage| copy(stage, "lineColor"))?;
    stage.assign_if_falsy("relationLabelBackground", relation_background)?;
    stage.assign_if_falsy("relationLabelColor", |stage| copy(stage, "actorTextColor"))
}

fn update_tags(stage: &mut ThemeState) -> ThemeResult<()> {
    stage.assign_if_falsy("tagLabelColor", |stage| copy(stage, "primaryTextColor"))?;
    stage.assign_if_falsy("tagLabelBackground", |stage| copy(stage, "primaryColor"))?;
    stage.assign("tagLabelBorder", |stage| {
        if let Some(value) = stage.truthy_from("tagBorder") {
            Ok(stage.clone_value(value)?)
        } else {
            copy(stage, "primaryBorderColor")
        }
    })?;
    stage.assign_if_falsy("tagLabelFontSize", |_| {
        Ok(Value::String("10px".to_string()))
    })?;
    stage.assign_if_falsy("commitLabelColor", |stage| {
        copy(stage, "secondaryTextColor")
    })?;
    stage.assign_if_falsy("commitLabelBackground", |stage| {
        copy(stage, "secondaryColor")
    })?;
    stage.assign_if_falsy("commitLabelFontSize", |_| {
        Ok(Value::String("10px".to_string()))
    })
}

fn update_event_modeling_light(stage: &mut ThemeState) -> ThemeResult<()> {
    for (target, value) in [
        ("emUiFill", "white"),
        ("emUiStroke", "#dbdada"),
        ("emProcessorFill", "#edb3f6"),
        ("emProcessorStroke", "#b88cbf"),
        ("emReadModelFill", "#d3f1a2"),
        ("emReadModelStroke", "#a3b732"),
        ("emCommandFill", "#bcd6fe"),
        ("emCommandStroke", "#679ac3"),
        ("emEventFill", "#ffb778"),
        ("emEventStroke", "#c19a0f"),
        ("emSwimlaneBackgroundOdd", "rgb(250,250,250)"),
        ("emSwimlaneBackgroundStroke", "rgb(240,240,240)"),
    ] {
        stage.assign_if_falsy(target, |_| Ok(Value::String(value.to_string())))?;
    }
    stage.assign_if_falsy("emArrowhead", |stage| copy(stage, "lineColor"))?;
    stage.assign_if_falsy("emRelationStroke", |stage| copy(stage, "lineColor"))?;
    stage.assign_if_falsy("attributeBackgroundColorOdd", |_| {
        Ok(Value::String("#ffffff".to_string()))
    })?;
    stage.assign_if_falsy("attributeBackgroundColorEven", |_| {
        Ok(Value::String("#f2f2f2".to_string()))
    })
}

fn update_pie_text(
    stage: &mut ThemeState,
    title_source: &str,
    legend_source: &str,
) -> ThemeResult<()> {
    stage.assign_if_falsy("pieTitleTextSize", |_| {
        Ok(Value::String("25px".to_string()))
    })?;
    stage.assign_if_falsy("pieTitleTextColor", |stage| copy(stage, title_source))?;
    stage.assign_if_falsy("pieSectionTextSize", |_| {
        Ok(Value::String("17px".to_string()))
    })?;
    stage.assign_if_falsy("pieSectionTextColor", |stage| copy(stage, "textColor"))?;
    stage.assign_if_falsy("pieLegendTextSize", |_| {
        Ok(Value::String("17px".to_string()))
    })?;
    stage.assign_if_falsy("pieLegendTextColor", |stage| copy(stage, legend_source))?;
    stage.assign_if_falsy("pieStrokeColor", |_| Ok(Value::String("black".to_string())))?;
    stage.assign_if_falsy("pieStrokeWidth", |_| Ok(Value::String("2px".to_string())))?;
    stage.assign_if_falsy("pieOuterStrokeWidth", |_| {
        Ok(Value::String("2px".to_string()))
    })?;
    stage.assign_if_falsy("pieOuterStrokeColor", |_| {
        Ok(Value::String("black".to_string()))
    })?;
    stage.assign_if_falsy("pieOpacity", |_| Ok(Value::String("0.7".to_string())))
}

fn update_venn_from_scales(stage: &mut ThemeState, lighten_amount: Option<f64>) -> ThemeResult<()> {
    for index in 0..8 {
        let target = format!("venn{}", index + 1);
        let source = format!("cScale{index}");
        stage.assign_if_nullish(&target, |stage| {
            if let Some(amount) = lighten_amount {
                lightened(stage, &source, amount)
            } else {
                copy(stage, &source)
            }
        })?;
    }
    stage.assign_if_nullish("vennTitleTextColor", |stage| copy(stage, "titleColor"))?;
    stage.assign_if_nullish("vennSetTextColor", |stage| copy(stage, "textColor"))
}

fn update_surfaces(
    stage: &mut ThemeState,
    hue: f64,
    saturation: f64,
    surface_lightness: impl Fn(usize) -> f64,
    peer_lightness: impl Fn(usize) -> f64,
) -> ThemeResult<()> {
    for index in 0..5 {
        let surface = format!("surface{index}");
        stage.assign_if_falsy(&surface, |stage| {
            adjusted(
                stage,
                "mainBkg",
                ColorAdjustment::hsl(hue, saturation, surface_lightness(index)),
            )
        })?;
        let peer = format!("surfacePeer{index}");
        stage.assign_if_falsy(&peer, |stage| {
            adjusted(
                stage,
                "mainBkg",
                ColorAdjustment::hsl(hue, saturation, peer_lightness(index)),
            )
        })?;
    }
    Ok(())
}

fn update_dark(stage: &mut ThemeState) -> ThemeResult<()> {
    stage.assign("secondBkg", |stage| lightened(stage, "mainBkg", 16.0))?;
    stage.assign("lineColor", |stage| copy(stage, "mainContrastColor"))?;
    stage.assign("arrowheadColor", |stage| copy(stage, "mainContrastColor"))?;

    for (target, source) in [
        ("nodeBkg", "mainBkg"),
        ("nodeBorder", "border1"),
        ("clusterBkg", "secondBkg"),
        ("clusterBorder", "border2"),
        ("defaultLinkColor", "lineColor"),
    ] {
        stage.assign(target, |stage| copy(stage, source))?;
    }
    stage.assign("edgeLabelBackground", |stage| {
        lightened(stage, "labelBackground", 25.0)
    })?;
    stage.assign_if_falsy("flowContainerStroke", |stage| {
        copy(stage, "secondaryBorderColor")
    })?;

    for (target, source) in [
        ("actorBorder", "border1"),
        ("actorBkg", "mainBkg"),
        ("actorTextColor", "mainContrastColor"),
        ("actorLineColor", "actorBorder"),
        ("signalColor", "mainContrastColor"),
        ("signalTextColor", "mainContrastColor"),
        ("labelBoxBkgColor", "actorBkg"),
        ("labelBoxBorderColor", "actorBorder"),
        ("labelTextColor", "mainContrastColor"),
        ("loopTextColor", "mainContrastColor"),
        ("noteBorderColor", "secondaryBorderColor"),
        ("noteBkgColor", "secondBkg"),
        ("noteTextColor", "secondaryTextColor"),
        ("activationBorderColor", "border1"),
        ("activationBkgColor", "secondBkg"),
    ] {
        stage.assign(target, |stage| copy(stage, source))?;
    }
    stage.assign_if_falsy("rectBkgColor", |stage| copy(stage, "tertiaryColor"))?;

    stage.assign("altSectionBkgColor", |stage| copy(stage, "background"))?;
    stage.assign("taskBkgColor", |stage| lightened(stage, "mainBkg", 23.0))?;
    for (target, source) in [
        ("taskTextColor", "darkTextColor"),
        ("taskTextLightColor", "mainContrastColor"),
        ("taskTextOutsideColor", "taskTextLightColor"),
        ("gridColor", "mainContrastColor"),
        ("doneTaskBkgColor", "mainContrastColor"),
    ] {
        stage.assign(target, |stage| copy(stage, source))?;
    }
    stage.assign("taskTextDarkColor", |stage| {
        inverted(stage, "doneTaskBkgColor")
    })?;
    stage.assign("archEdgeColor", |stage| copy(stage, "lineColor"))?;
    stage.assign("archEdgeArrowColor", |stage| copy(stage, "lineColor"))?;

    update_state_dark(stage)?;
    update_journey(stage)?;

    for (index, value) in [
        "#0b0000", "#4d1037", "#3f5258", "#4f2f1b", "#6e0a0a", "#3b0048", "#995a01", "#154706",
        "#161722", "#00296f", "#01629c", "#010029",
    ]
    .into_iter()
    .enumerate()
    {
        let target = format!("cScale{}", index + 1);
        stage.assign_if_falsy(&target, |_| Ok(Value::String(value.to_string())))?;
    }
    stage.assign_if_falsy("cScale0", |stage| copy(stage, "primaryColor"))?;
    for_theme_color_indices(stage, |stage, index| {
        let scale = format!("cScale{index}");
        let inverse = format!("cScaleInv{index}");
        stage.assign_if_falsy(&inverse, |stage| inverted(stage, &scale))
    })?;
    for_theme_color_indices(stage, |stage, index| {
        let scale = format!("cScale{index}");
        let peer = format!("cScalePeer{index}");
        stage.assign_if_falsy(&peer, |stage| lightened(stage, &scale, 10.0))
    })?;
    update_surfaces(
        stage,
        30.0,
        -30.0,
        |i| 10.0 - i as f64 * 4.0,
        |i| 7.0 - i as f64 * 4.0,
    )?;

    stage.assign_if_falsy("scaleLabelColor", |stage| {
        if stage.variables.get("darkMode").is_some_and(is_js_truthy) {
            Ok(Value::String("black".to_string()))
        } else {
            copy(stage, "labelTextColor")
        }
    })?;
    for_theme_color_indices(stage, |stage, index| {
        let target = format!("cScaleLabel{index}");
        stage.assign_if_falsy(&target, |stage| copy(stage, "scaleLabelColor"))
    })?;
    for_theme_color_indices(stage, |stage, index| {
        let pie = format!("pie{index}");
        let scale = format!("cScale{index}");
        stage.assign(&pie, |stage| copy(stage, &scale))
    })?;
    update_pie_text(stage, "mainContrastColor", "mainContrastColor")?;
    update_venn_from_scales(stage, Some(30.0))?;
    update_cynefin(
        stage, "#FF6B6B", "#1B5E20", "#0D47A1", "#BF360C", "#F57F17", "#4A148C",
    )?;
    update_quadrant(stage)?;
    update_xy_chart(
        stage,
        "#3498db,#2ecc71,#e74c3c,#f1c40f,#bdc3c7,#ffffff,#34495e,#9b59b6,#1abc9c,#e67e22",
    )?;
    update_packet(stage, "background")?;
    update_radar(stage)?;
    update_wardley(stage, "#ff6b6b", "mainBkg")?;
    stage.assign("classText", |stage| copy(stage, "primaryTextColor"))?;
    update_requirement(stage, |stage| {
        let dark_mode = stage.variables.get("darkMode").is_some_and(is_js_truthy);
        if dark_mode {
            darkened(stage, "secondaryColor", 30.0)
        } else {
            copy(stage, "secondaryColor")
        }
    })?;
    update_git_dark(stage)?;
    update_tags(stage)?;
    update_event_modeling_dark(stage)?;
    stage.assign_if_falsy("nodeBorder", |_| Ok(Value::String("#999".to_string())))?;
    Ok(())
}

fn update_state_dark(stage: &mut ThemeState) -> ThemeResult<()> {
    stage.assign_if_falsy("transitionColor", |stage| copy(stage, "lineColor"))?;
    stage.assign_if_falsy("transitionLabelColor", |stage| copy(stage, "textColor"))?;
    stage.assign_if_falsy("stateLabelColor", |stage| {
        first_truthy(stage, &["stateBkg", "primaryTextColor"])
    })?;
    stage.assign_if_falsy("stateBkg", |stage| copy(stage, "mainBkg"))?;
    stage.assign_if_falsy("labelBackgroundColor", |stage| copy(stage, "stateBkg"))?;
    stage.assign_if_falsy("compositeBackground", |stage| {
        first_truthy(stage, &["background", "tertiaryColor"])
    })?;
    stage.assign_if_falsy("altBackground", |_| Ok(Value::String("#555".to_string())))?;
    stage.assign_if_falsy("compositeTitleBackground", |stage| copy(stage, "mainBkg"))?;
    stage.assign_if_falsy("compositeBorder", |stage| copy(stage, "nodeBorder"))?;
    stage.assign("innerEndBackground", |stage| {
        copy(stage, "primaryBorderColor")
    })?;
    stage.assign("specialStateColor", |_| {
        Ok(Value::String("#f4f4f4".to_string()))
    })?;
    stage.assign_if_falsy("errorBkgColor", |stage| copy(stage, "tertiaryColor"))?;
    stage.assign_if_falsy("errorTextColor", |stage| copy(stage, "tertiaryTextColor"))
}

fn update_git_dark(stage: &mut ThemeState) -> ThemeResult<()> {
    stage.assign("git0", |stage| lightened(stage, "secondaryColor", 20.0))?;
    for (target, pie, fallback, hue, amount) in [
        ("git1", "pie2", "secondaryColor", 0.0, 20.0),
        ("git2", "pie3", "tertiaryColor", 0.0, 20.0),
        ("git3", "pie4", "primaryColor", -30.0, 20.0),
        ("git4", "pie5", "primaryColor", -60.0, 20.0),
        ("git5", "pie6", "primaryColor", -90.0, 10.0),
        ("git6", "pie7", "primaryColor", 60.0, 10.0),
        ("git7", "pie8", "primaryColor", 120.0, 20.0),
    ] {
        stage.assign(target, |stage| {
            let lighten = |color: &str| theme_color::lighten(color, amount);
            if let Some(value) = stage.truthy_from(pie) {
                transform_color(value, stage.control, lighten)
            } else if hue == 0.0 {
                transform_from(stage, fallback, lighten)
            } else {
                let source = adjusted(stage, fallback, ColorAdjustment::hsl(hue, 0.0, 0.0))?;
                transform_color(&source, stage.control, lighten)
            }
        })?;
    }
    for index in 0..8 {
        let git = format!("git{index}");
        let inverse = format!("gitInv{index}");
        stage.assign_if_falsy(&inverse, |stage| inverted(stage, &git))?;
    }
    for index in 0..8 {
        let target = format!("gitBranchLabel{index}");
        stage.assign_if_falsy(&target, |stage| {
            if matches!(index, 0 | 3) {
                inverted(stage, "labelTextColor")
            } else {
                copy(stage, "labelTextColor")
            }
        })?;
    }
    Ok(())
}

fn update_event_modeling_dark(stage: &mut ThemeState) -> ThemeResult<()> {
    for (target, value) in [
        ("emUiFill", "#2d2d2d"),
        ("emUiStroke", "#555"),
        ("emProcessorStroke", "#8a6d8c"),
        ("emReadModelStroke", "#6d8c5c"),
        ("emCommandStroke", "#5c6d8c"),
        ("emEventStroke", "#8c755c"),
    ] {
        stage.assign_if_falsy(target, |_| Ok(Value::String(value.to_string())))?;
    }
    for (target, color) in [
        ("emProcessorFill", "#5a3d5c"),
        ("emReadModelFill", "#3d5a2d"),
        ("emCommandFill", "#2d3d5a"),
        ("emEventFill", "#5a452d"),
    ] {
        stage.assign_if_falsy(target, |_| {
            Ok(Value::String(theme_color::lighten(color, 10.0)?))
        })?;
    }
    stage.assign_if_falsy("emSwimlaneBackgroundOdd", |stage| {
        lightened(stage, "background", 5.0)
    })?;
    stage.assign_if_falsy("emSwimlaneBackgroundStroke", |stage| {
        lightened(stage, "background", 12.0)
    })?;
    stage.assign_if_falsy("emArrowhead", |stage| copy(stage, "lineColor"))?;
    stage.assign_if_falsy("emRelationStroke", |stage| copy(stage, "lineColor"))?;
    stage.assign_if_falsy("attributeBackgroundColorOdd", |stage| {
        lightened(stage, "background", 12.0)
    })?;
    stage.assign_if_falsy("attributeBackgroundColorEven", |stage| {
        lightened(stage, "background", 2.0)
    })
}

fn update_forest(stage: &mut ThemeState) -> ThemeResult<()> {
    stage.assign("actorBorder", |stage| darkened(stage, "mainBkg", 20.0))?;
    stage.assign("actorBkg", |stage| copy(stage, "mainBkg"))?;
    stage.assign("labelBoxBkgColor", |stage| copy(stage, "actorBkg"))?;
    stage.assign("labelTextColor", |stage| copy(stage, "actorTextColor"))?;
    stage.assign("loopTextColor", |stage| copy(stage, "actorTextColor"))?;
    stage.assign("noteBorderColor", |stage| copy(stage, "border2"))?;
    stage.assign("noteTextColor", |stage| copy(stage, "actorTextColor"))?;
    stage.assign("actorLineColor", |stage| copy(stage, "actorBorder"))?;
    stage.assign_if_falsy("rectBkgColor", |stage| copy(stage, "tertiaryColor"))?;

    stage.assign_if_falsy("cScale0", |stage| copy(stage, "primaryColor"))?;
    stage.assign_if_falsy("cScale1", |stage| copy(stage, "secondaryColor"))?;
    stage.assign_if_falsy("cScale2", |stage| copy(stage, "tertiaryColor"))?;
    for (index, hue) in [30.0, 60.0, 90.0, 120.0, 150.0, 210.0, 270.0, 300.0, 330.0]
        .into_iter()
        .enumerate()
    {
        let target = format!("cScale{}", index + 3);
        stage.assign_if_falsy(&target, |stage| {
            adjusted(stage, "primaryColor", ColorAdjustment::hsl(hue, 0.0, 0.0))
        })?;
    }
    stage.assign_if_falsy("cScalePeer1", |stage| {
        darkened(stage, "secondaryColor", 45.0)
    })?;
    stage.assign_if_falsy("cScalePeer2", |stage| {
        darkened(stage, "tertiaryColor", 40.0)
    })?;
    for_theme_color_indices(stage, |stage, index| {
        let scale = format!("cScale{index}");
        stage.assign(&scale, |stage| darkened(stage, &scale, 10.0))?;
        let peer = format!("cScalePeer{index}");
        stage.assign_if_falsy(&peer, |stage| darkened(stage, &scale, 25.0))
    })?;
    for_theme_color_indices(stage, |stage, index| {
        let scale = format!("cScale{index}");
        let inverse = format!("cScaleInv{index}");
        stage.assign_if_falsy(&inverse, |stage| {
            adjusted(stage, &scale, ColorAdjustment::hsl(180.0, 0.0, 0.0))
        })
    })?;
    stage.assign("scaleLabelColor", |stage| {
        if stage
            .variables
            .get("scaleLabelColor")
            .is_some_and(|value| value.as_str() != Some("calculated") && is_js_truthy(value))
        {
            copy(stage, "scaleLabelColor")
        } else {
            copy(stage, "labelTextColor")
        }
    })?;
    for_theme_color_indices(stage, |stage, index| {
        let target = format!("cScaleLabel{index}");
        stage.assign_if_falsy(&target, |stage| copy(stage, "scaleLabelColor"))
    })?;
    update_surfaces(
        stage,
        30.0,
        -30.0,
        |i| -(5.0 + i as f64 * 5.0),
        |i| -(8.0 + i as f64 * 5.0),
    )?;

    for (target, source) in [
        ("nodeBkg", "mainBkg"),
        ("nodeBorder", "border1"),
        ("clusterBkg", "secondBkg"),
        ("clusterBorder", "border2"),
        ("defaultLinkColor", "lineColor"),
    ] {
        stage.assign(target, |stage| copy(stage, source))?;
    }
    stage.assign_if_falsy("flowContainerStroke", |stage| {
        copy(stage, "secondaryBorderColor")
    })?;
    for (target, source) in [
        ("taskBorderColor", "border1"),
        ("taskTextColor", "taskTextLightColor"),
        ("taskTextOutsideColor", "taskTextDarkColor"),
        ("activeTaskBorderColor", "taskBorderColor"),
        ("activeTaskBkgColor", "mainBkg"),
        ("archEdgeColor", "lineColor"),
        ("archEdgeArrowColor", "lineColor"),
    ] {
        stage.assign(target, |stage| copy(stage, source))?;
    }
    stage.assign_if_falsy("rowOdd", |stage| lightened(stage, "mainBkg", 75.0))?;
    stage.assign_if_falsy("rowEven", |stage| lightened(stage, "mainBkg", 20.0))?;
    update_state_forest(stage)?;
    stage.assign("classText", |stage| copy(stage, "primaryTextColor"))?;
    update_journey(stage)?;
    update_pie_forest(stage)?;
    update_venn_forest(stage)?;
    update_cynefin(
        stage, "#8B4513", "#C8E6C9", "#DCEDC8", "#FFE0B2", "#FFF9C4", "#D7CCC8",
    )?;
    update_quadrant(stage)?;
    update_packet(stage, "mainBkg")?;
    update_radar(stage)?;
    update_wardley(stage, "#dc3545", "background")?;
    update_xy_chart(
        stage,
        "#CDE498,#FF6B6B,#A0D2DB,#D7BDE2,#F0F0F0,#FFC3A0,#7FD8BE,#FF9A8B,#FAF3E0,#FFF176",
    )?;
    update_requirement(stage, |stage| copy(stage, "edgeLabelBackground"))?;
    update_git_forest(stage)?;
    update_tags(stage)?;
    update_event_modeling_light(stage)
}

fn update_state_forest(stage: &mut ThemeState) -> ThemeResult<()> {
    stage.assign_if_falsy("transitionColor", |stage| copy(stage, "lineColor"))?;
    stage.assign_if_falsy("transitionLabelColor", |stage| copy(stage, "textColor"))?;
    stage.assign_if_falsy("stateLabelColor", |stage| {
        first_truthy(stage, &["stateBkg", "primaryTextColor"])
    })?;
    stage.assign_if_falsy("stateBkg", |stage| copy(stage, "mainBkg"))?;
    stage.assign_if_falsy("labelBackgroundColor", |stage| copy(stage, "stateBkg"))?;
    stage.assign_if_falsy("compositeBackground", |stage| {
        first_truthy(stage, &["background", "tertiaryColor"])
    })?;
    stage.assign_if_falsy("altBackground", |_| {
        Ok(Value::String("#f0f0f0".to_string()))
    })?;
    stage.assign_if_falsy("compositeTitleBackground", |stage| copy(stage, "mainBkg"))?;
    stage.assign_if_falsy("compositeBorder", |stage| copy(stage, "nodeBorder"))?;
    stage.assign("innerEndBackground", |stage| {
        copy(stage, "primaryBorderColor")
    })?;
    stage.assign("specialStateColor", |stage| copy(stage, "lineColor"))?;
    stage.assign_if_falsy("errorBkgColor", |stage| copy(stage, "tertiaryColor"))?;
    stage.assign_if_falsy("errorTextColor", |stage| copy(stage, "tertiaryTextColor"))?;
    Ok(())
}

fn update_pie_forest(stage: &mut ThemeState) -> ThemeResult<()> {
    for (target, source, hue, lightness) in [
        ("pie1", "primaryColor", 0.0, 0.0),
        ("pie2", "secondaryColor", 0.0, 0.0),
        ("pie3", "tertiaryColor", 0.0, 0.0),
        ("pie4", "primaryColor", 0.0, -30.0),
        ("pie5", "secondaryColor", 0.0, -30.0),
        ("pie6", "tertiaryColor", 40.0, -40.0),
        ("pie7", "primaryColor", 60.0, -10.0),
        ("pie8", "primaryColor", -60.0, -10.0),
        ("pie9", "primaryColor", 120.0, 0.0),
        ("pie10", "primaryColor", 60.0, -50.0),
        ("pie11", "primaryColor", -60.0, -50.0),
        ("pie12", "primaryColor", 120.0, -50.0),
    ] {
        stage.assign_if_falsy(target, |stage| {
            if hue == 0.0 && lightness == 0.0 {
                copy(stage, source)
            } else {
                adjusted(stage, source, ColorAdjustment::hsl(hue, 0.0, lightness))
            }
        })?;
    }
    update_pie_text(stage, "taskTextDarkColor", "taskTextDarkColor")
}

fn update_venn_forest(stage: &mut ThemeState) -> ThemeResult<()> {
    for (target, source, hue) in [
        ("venn1", "primaryColor", 0.0),
        ("venn2", "secondaryColor", 0.0),
        ("venn3", "tertiaryColor", 0.0),
        ("venn4", "primaryColor", 60.0),
        ("venn5", "primaryColor", -60.0),
        ("venn6", "secondaryColor", 60.0),
        ("venn7", "primaryColor", 120.0),
        ("venn8", "secondaryColor", 120.0),
    ] {
        stage.assign_if_nullish(target, |stage| {
            adjusted(stage, source, ColorAdjustment::hsl(hue, 0.0, -30.0))
        })?;
    }
    stage.assign_if_nullish("vennTitleTextColor", |stage| copy(stage, "titleColor"))?;
    stage.assign_if_nullish("vennSetTextColor", |stage| copy(stage, "textColor"))
}

fn update_git_forest(stage: &mut ThemeState) -> ThemeResult<()> {
    for (index, source, hue) in [
        (0, "primaryColor", 0.0),
        (1, "secondaryColor", 0.0),
        (2, "tertiaryColor", 0.0),
        (3, "primaryColor", -30.0),
        (4, "primaryColor", -60.0),
        (5, "primaryColor", -90.0),
        (6, "primaryColor", 60.0),
        (7, "primaryColor", 120.0),
    ] {
        let target = format!("git{index}");
        stage.assign_if_falsy(&target, |stage| {
            if hue == 0.0 {
                copy(stage, source)
            } else {
                adjusted(stage, source, ColorAdjustment::hsl(hue, 0.0, 0.0))
            }
        })?;
    }
    let dark_mode = stage.variables.get("darkMode").is_some_and(is_js_truthy);
    for index in 0..8 {
        let target = format!("git{index}");
        stage.assign(&target, |stage| {
            if dark_mode {
                lightened(stage, &target, 25.0)
            } else {
                darkened(stage, &target, 25.0)
            }
        })?;
    }
    for index in 0..8 {
        let target = format!("git{index}");
        let inverse = format!("gitInv{index}");
        stage.assign_if_falsy(&inverse, |stage| inverted(stage, &target))?;
    }
    for index in 0..8 {
        let target = format!("gitBranchLabel{index}");
        stage.assign_if_falsy(&target, |stage| {
            if matches!(index, 0 | 3) {
                inverted(stage, "labelTextColor")
            } else {
                copy(stage, "labelTextColor")
            }
        })?;
    }
    Ok(())
}

fn update_neutral(stage: &mut ThemeState) -> ThemeResult<()> {
    stage.assign("secondBkg", |stage| lightened(stage, "contrast", 55.0))?;
    stage.assign("border2", |stage| copy(stage, "contrast"))?;
    stage.assign("actorBorder", |stage| lightened(stage, "border1", 23.0))?;
    for (target, source) in [
        ("actorBkg", "mainBkg"),
        ("actorTextColor", "text"),
        ("actorLineColor", "actorBorder"),
        ("signalColor", "text"),
        ("signalTextColor", "text"),
        ("labelBoxBkgColor", "actorBkg"),
        ("labelBoxBorderColor", "actorBorder"),
        ("labelTextColor", "text"),
        ("loopTextColor", "text"),
    ] {
        stage.assign(target, |stage| copy(stage, source))?;
    }
    stage.assign_if_falsy("rectBkgColor", |stage| copy(stage, "tertiaryColor"))?;
    for (target, value) in [
        ("noteBorderColor", "#999"),
        ("noteBkgColor", "#666"),
        ("noteTextColor", "#fff"),
    ] {
        stage.assign(target, |_| Ok(Value::String(value.to_string())))?;
    }

    for (index, value) in [
        "#555", "#F4F4F4", "#555", "#BBB", "#777", "#999", "#DDD", "#FFF", "#DDD", "#BBB", "#999",
        "#777",
    ]
    .into_iter()
    .enumerate()
    {
        let target = format!("cScale{index}");
        stage.assign_if_falsy(&target, |_| Ok(Value::String(value.to_string())))?;
    }
    let dark_mode = stage.variables.get("darkMode").is_some_and(is_js_truthy);
    for_theme_color_indices(stage, |stage, index| {
        let scale = format!("cScale{index}");
        let inverse = format!("cScaleInv{index}");
        stage.assign_if_falsy(&inverse, |stage| inverted(stage, &scale))
    })?;
    for_theme_color_indices(stage, |stage, index| {
        let scale = format!("cScale{index}");
        let peer = format!("cScalePeer{index}");
        stage.assign_if_falsy(&peer, |stage| {
            if dark_mode {
                lightened(stage, &scale, 10.0)
            } else {
                darkened(stage, &scale, 10.0)
            }
        })
    })?;
    stage.assign_if_falsy("scaleLabelColor", |stage| {
        if dark_mode {
            Ok(Value::String("black".to_string()))
        } else {
            copy(stage, "labelTextColor")
        }
    })?;
    stage.assign_if_falsy("cScaleLabel0", |stage| copy(stage, "cScale1"))?;
    stage.assign_if_falsy("cScaleLabel2", |stage| copy(stage, "cScale1"))?;
    for_theme_color_indices(stage, |stage, index| {
        let target = format!("cScaleLabel{index}");
        stage.assign_if_falsy(&target, |stage| copy(stage, "scaleLabelColor"))
    })?;
    update_surfaces(
        stage,
        0.0,
        0.0,
        |i| -(5.0 + i as f64 * 5.0),
        |i| -(8.0 + i as f64 * 5.0),
    )?;

    for (target, source) in [
        ("nodeBkg", "mainBkg"),
        ("nodeBorder", "border1"),
        ("clusterBkg", "secondBkg"),
        ("clusterBorder", "border2"),
        ("defaultLinkColor", "lineColor"),
        ("titleColor", "text"),
    ] {
        stage.assign(target, |stage| copy(stage, source))?;
    }
    stage.assign_if_falsy("flowContainerStroke", |stage| {
        copy(stage, "secondaryBorderColor")
    })?;
    stage.assign("sectionBkgColor", |stage| {
        lightened(stage, "contrast", 30.0)
    })?;
    stage.assign("sectionBkgColor2", |stage| {
        lightened(stage, "contrast", 30.0)
    })?;
    stage.assign("taskBorderColor", |stage| darkened(stage, "contrast", 10.0))?;
    for (target, source) in [
        ("taskBkgColor", "contrast"),
        ("taskTextColor", "taskTextLightColor"),
        ("taskTextDarkColor", "text"),
        ("taskTextOutsideColor", "taskTextDarkColor"),
        ("activeTaskBorderColor", "taskBorderColor"),
        ("activeTaskBkgColor", "mainBkg"),
    ] {
        stage.assign(target, |stage| copy(stage, source))?;
    }
    stage.assign("gridColor", |stage| lightened(stage, "border1", 30.0))?;
    for (target, source) in [
        ("doneTaskBkgColor", "done"),
        ("doneTaskBorderColor", "lineColor"),
        ("critBkgColor", "critical"),
    ] {
        stage.assign(target, |stage| copy(stage, source))?;
    }
    stage.assign("critBorderColor", |stage| {
        darkened(stage, "critBkgColor", 10.0)
    })?;
    stage.assign("todayLineColor", |stage| copy(stage, "critBkgColor"))?;
    stage.assign("vertLineColor", |stage| copy(stage, "critBkgColor"))?;
    stage.assign("archEdgeColor", |stage| copy(stage, "lineColor"))?;
    stage.assign("archEdgeArrowColor", |stage| copy(stage, "lineColor"))?;

    update_state_neutral(stage)?;
    stage.assign("classText", |stage| copy(stage, "primaryTextColor"))?;
    update_journey(stage)?;
    for_theme_color_indices(stage, |stage, index| {
        let pie = format!("pie{index}");
        let scale = format!("cScale{index}");
        stage.assign(&pie, |stage| copy(stage, &scale))
    })?;
    stage.assign("pie12", |stage| copy(stage, "pie0"))?;
    update_pie_text(stage, "taskTextDarkColor", "taskTextDarkColor")?;
    update_venn_from_scales(stage, None)?;
    update_cynefin(
        stage, "#8B0000", "#E8F5E9", "#E3F2FD", "#FBE9E7", "#FFF8E1", "#F3E5F5",
    )?;
    update_quadrant(stage)?;
    update_xy_chart(
        stage,
        "#EEE,#6BB8E4,#8ACB88,#C7ACD6,#E8DCC2,#FFB2A8,#FFF380,#7E8D91,#FFD8B1,#FAF3E0",
    )?;
    update_radar(stage)?;
    update_wardley(stage, "#dc3545", "background")?;
    update_requirement(stage, |stage| copy(stage, "edgeLabelBackground"))?;
    update_git_neutral(stage)?;
    update_tags(stage)?;
    update_event_modeling_light(stage)
}

fn update_state_neutral(stage: &mut ThemeState) -> ThemeResult<()> {
    stage.assign_if_falsy("transitionColor", |_| Ok(Value::String("#000".to_string())))?;
    stage.assign_if_falsy("transitionLabelColor", |stage| copy(stage, "textColor"))?;
    stage.assign_if_falsy("stateLabelColor", |stage| {
        first_truthy(stage, &["stateBkg", "primaryTextColor"])
    })?;
    stage.assign_if_falsy("stateBkg", |stage| copy(stage, "mainBkg"))?;
    stage.assign_if_falsy("labelBackgroundColor", |stage| copy(stage, "stateBkg"))?;
    stage.assign_if_falsy("compositeBackground", |stage| {
        first_truthy(stage, &["background", "tertiaryColor"])
    })?;
    stage.assign_if_falsy("altBackground", |_| {
        Ok(Value::String("#f4f4f4".to_string()))
    })?;
    stage.assign_if_falsy("compositeTitleBackground", |stage| copy(stage, "mainBkg"))?;
    stage.assign_if_falsy("stateBorder", |_| Ok(Value::String("#000".to_string())))?;
    stage.assign("innerEndBackground", |stage| {
        copy(stage, "primaryBorderColor")
    })?;
    stage.assign("specialStateColor", |_| {
        Ok(Value::String("#222".to_string()))
    })?;
    stage.assign_if_falsy("errorBkgColor", |stage| copy(stage, "tertiaryColor"))?;
    stage.assign_if_falsy("errorTextColor", |stage| copy(stage, "tertiaryTextColor"))
}

fn update_git_neutral(stage: &mut ThemeState) -> ThemeResult<()> {
    stage.assign("git0", |stage| darkened(stage, "pie1", 25.0))?;
    for (target, pie, source, hue) in [
        ("git1", "pie2", "secondaryColor", 0.0),
        ("git2", "pie3", "tertiaryColor", 0.0),
        ("git3", "pie4", "primaryColor", -30.0),
        ("git4", "pie5", "primaryColor", -60.0),
        ("git5", "pie6", "primaryColor", -90.0),
        ("git6", "pie7", "primaryColor", 60.0),
        ("git7", "pie8", "primaryColor", 120.0),
    ] {
        stage.assign(target, |stage| {
            if let Some(value) = stage.truthy_from(pie) {
                Ok(stage.clone_value(value)?)
            } else if hue == 0.0 {
                copy(stage, source)
            } else {
                adjusted(stage, source, ColorAdjustment::hsl(hue, 0.0, 0.0))
            }
        })?;
    }
    for index in 0..8 {
        let git = format!("git{index}");
        let inverse = format!("gitInv{index}");
        stage.assign_if_falsy(&inverse, |stage| inverted(stage, &git))?;
    }
    stage.assign_if_falsy("branchLabelColor", |stage| copy(stage, "labelTextColor"))?;
    for index in 0..8 {
        let target = format!("gitBranchLabel{index}");
        if matches!(index, 1 | 3) {
            stage.assign(&target, |_| Ok(Value::String("white".to_string())))?;
        } else {
            stage.assign(&target, |stage| copy(stage, "branchLabelColor"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn wide_explicit_theme_inputs_checkpoint_during_each_pass() {
        let entries = (0..512)
            .map(|index| (format!("key{index}"), Value::Bool(true)))
            .collect();
        let raw = ManagedThemeMap(entries);
        let control = OperationControl::new();
        control.cancel_after_checkpoints(1);
        assert!(ThemeProgram::normalize_overrides_controlled(Some(&raw), &control).is_err());

        let control = OperationControl::new();
        control.cancel_after_checkpoints(1);
        let mut state = ThemeState::constructor(Map::new(), &control);
        assert!(state.overlay_explicit(&raw).is_err());
        assert_eq!(state.variables.len(), 128);

        let explicit = ManagedThemeMap(Map::from_iter([(
            "chart".to_owned(),
            Value::Object(raw.into_map()),
        )]));
        let mut variables = ManagedThemeMap(Map::from_iter([(
            "chart".to_owned(),
            json!({"generated": true}),
        )]));
        let control = OperationControl::new();
        control.cancel_after_checkpoints(2);
        assert!(replay_explicit(&mut variables, &explicit, &control).is_err());
        assert_eq!(variables["chart"].as_object().unwrap().len(), 129);
    }

    #[test]
    fn explicit_replay_preserves_siblings_and_replaces_nested_children() {
        let mut values = json!({"chart": {"retained": true, "nested": {"old": 1}}});
        let explicit = json!({"chart": {"nested": {"new": 2}}});
        replay_explicit(
            values.as_object_mut().unwrap(),
            explicit.as_object().unwrap(),
            &OperationControl::new(),
        )
        .unwrap();
        assert_eq!(
            values["chart"],
            json!({"retained": true, "nested": {"new": 2}})
        );
    }

    #[test]
    fn javascript_or_chain_does_not_evaluate_an_unselected_last_operand() {
        let variables = json!({"selected": "value"});
        let control = OperationControl::new();
        let state = ThemeState::constructor(variables.as_object().unwrap().clone(), &control);
        assert_eq!(
            first_truthy(&state, &["selected", "missing"]).unwrap(),
            json!("value")
        );
    }

    #[test]
    fn derived_container_copies_observe_cancellation() {
        for select in [false, true] {
            let control = OperationControl::new();
            let deep = (0..5_000).fold(Value::Null, |value, _| Value::Array(vec![value]));
            let stage =
                ThemeState::constructor(Map::from_iter([("source".into(), deep)]), &control);
            control.cancel_after_checkpoints(2);
            let result = if select {
                first_truthy(&stage, &["source", "missing"])
            } else {
                copy(&stage, "source")
            };
            assert!(matches!(
                finish_evaluation(result.map(crate::json_value::ManagedJson::from), &control),
                Err(error) if error.reason == crate::CancelReason::Requested
            ));
        }
    }

    #[test]
    fn invalid_container_color_diagnostics_observe_cancellation() {
        for transform in [false, true] {
            let control = OperationControl::new();
            let deep = (0..5_000).fold(Value::Null, |value, _| Value::Array(vec![value]));
            let stage =
                ThemeState::constructor(Map::from_iter([("source".into(), deep)]), &control);
            let evaluate = || {
                if transform {
                    inverted(&stage, "source").map(|_| ())
                } else {
                    stage.required_color("source").map(|_| ())
                }
            };
            assert!(matches!(
                evaluate(),
                Err(ThemeResolutionError::Color(ColorError::UnsupportedFormat { input }))
                    if input.len() == 10_004
            ));
            control.cancel_after_checkpoints(2);
            assert!(matches!(
                finish_evaluation(evaluate(), &control),
                Err(error) if error.reason == crate::CancelReason::Requested
            ));
        }
    }

    #[test]
    fn prepared_empty_results_preserve_executor_order_and_are_isolated_from_materialization() {
        for &theme in MermaidThemeId::ALL {
            let program = ThemeProgram::resolve(theme);
            let expected = Resolution::execute(program, &Map::new()).unwrap();
            let prepared = program.resolve_without_overrides().unwrap();
            let expected_bytes = serde_json::to_vec(&*expected.variables).unwrap();
            assert_eq!(
                serde_json::to_vec(prepared.as_value()).unwrap(),
                expected_bytes,
                "{theme}: serialization includes nested object key order"
            );

            let base = crate::presentation::SourcePresentationConfig::from_value(
                json!({"theme": theme.as_str()}),
            );
            let mut materialized = base.clone().with_shared_sections();
            let mut second = base.clone().with_shared_sections();
            second.set_computed_value("themeVariables", json!({"fontSize": null}));
            super::super::apply_theme_defaults(&mut materialized).unwrap();
            super::super::apply_theme_defaults(&mut second).unwrap();
            assert!(std::ptr::eq(
                materialized.get("themeVariables").unwrap(),
                prepared.as_value()
            ));
            assert!(std::ptr::eq(
                second.get("themeVariables").unwrap(),
                prepared.as_value()
            ));
            materialized.set_value("themeVariables.xyChart.titleColor", json!("#123456"));
            assert_eq!(
                materialized.get_str("themeVariables.xyChart.titleColor"),
                Some("#123456")
            );
            assert!(std::ptr::eq(
                second.get("themeVariables").unwrap(),
                prepared.as_value()
            ));
            let reused = program.resolve_without_overrides().unwrap();
            assert!(Arc::ptr_eq(prepared, reused));
            assert_eq!(
                serde_json::to_vec(reused.as_value()).unwrap(),
                expected_bytes
            );
        }
    }

    #[test]
    fn extended_palettes_replay_color_limits_without_changing_slots() {
        for &theme in MermaidThemeId::ALL {
            let program = ThemeProgram::resolve(theme);
            if !matches!(program.staged, StagedProgram::Extended(_)) {
                continue;
            }
            let raw = json!({"primaryColor": "#123456", "darkMode": "false"})
                .as_object()
                .unwrap()
                .clone();
            let mut expected = program.resolve_variables(raw.clone()).unwrap();
            expected.remove("THEME_COLOR_LIMIT");

            for limit in [json!(0), json!([0]), json!(65), json!("Infinity")] {
                let mut overrides = raw.clone();
                overrides.insert("THEME_COLOR_LIMIT".to_string(), limit.clone());
                let mut actual = program.resolve_variables(overrides).unwrap();
                assert_eq!(actual.remove("THEME_COLOR_LIMIT"), Some(limit));
                assert_eq!(actual, expected, "{theme}");
            }
        }
    }

    #[test]
    fn custom_detector_observes_staged_theme_values() {
        use crate::presentation::SourcePresentationConfig;

        fn detector(_text: &str, config: &mut SourcePresentationConfig) -> bool {
            let theme = MermaidThemeId::parse(config.get_str("theme").unwrap()).unwrap();
            let expected = Resolution::execute(ThemeProgram::resolve(theme), &Map::new()).unwrap();
            assert_eq!(
                config.as_value()["themeVariables"].as_object(),
                Some(&*expected.variables),
                "{theme}: a detector sees the resolved variables"
            );
            true
        }

        for &theme in MermaidThemeId::ALL {
            let program = ThemeProgram::resolve(theme);
            let mut engine = crate::MermaidEngine::new().with_site_config(
                SourcePresentationConfig::from_value(json!({
                    "theme": theme.as_str(),
                })),
            );
            *engine.registry_mut() = crate::DetectorRegistry::new();
            engine.registry_mut().add_fn("flowchart-v2", detector);
            let metadata = engine.parse_metadata_sync("staged-order-probe").unwrap();
            assert_eq!(metadata.diagram_type, "flowchart-v2");
            assert_eq!(
                metadata.effective_config.as_value()["themeVariables"].as_object(),
                program
                    .resolve_without_overrides()
                    .unwrap()
                    .as_value()
                    .as_object(),
                "{theme}: metadata retains the resolved variables"
            );
        }
    }
}
