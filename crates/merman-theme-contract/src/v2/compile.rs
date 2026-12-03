use std::collections::BTreeMap;
use std::sync::Arc;

#[cfg(feature = "presets")]
use super::BuiltinPreset;
use super::contrast::{
    BLACK, ContrastBackground, ContrastRole, ContrastSurface, ContrastSurfaces, DARK_INK,
    GRAPHIC_CONTRAST, TEXT_CONTRAST, automatic_fill_ink_over, backdrop, canvas_polarity_mismatch,
    contrast_ratio, is_opaque, surface_ink,
};
use super::document::{
    CanvasPatch, DataPatch, ElevationEffect, ElevationPreset, ElevationSpec, FamilyOverride,
    FillInk, FormPatch, RoleOverrides, SeedPatch, ThemeDocumentFields,
};
use super::{
    Appearance, Canvas, Color, DataPalette, Elevation, FamilyTheme, Form, Paint, ResolvedThemeV2,
    Roles, ShadowLayer, ThemeCapabilityFlags as Cap, ThemeDocumentV2, ThemeNotice, Typography,
    json, validate,
};

const DEFAULT_MAX_BYTES: usize = 256 * 1024;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const DERIVED_SERIES_CONTRAST: f64 = 3.5;

/// An invalid theme document, unavailable appearance, or failed contrast check.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{message}")]
pub struct ThemeError {
    message: String,
    path: Option<String>,
    line: Option<usize>,
    column: Option<usize>,
}

impl ThemeError {
    /// The location in the theme, when known.
    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    /// The one-based line of a JSON decoding error.
    pub const fn line(&self) -> Option<usize> {
        self.line
    }

    /// The one-based column of a JSON decoding error.
    pub const fn column(&self) -> Option<usize> {
        self.column
    }

    pub(super) fn invalid(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            path: Some(path.into()),
            line: None,
            column: None,
        }
    }

    pub(super) fn json(path: String, error: serde_json::Error) -> Self {
        let mut message = error.to_string();
        if let Some((role, _)) = message
            .strip_prefix("unknown field `")
            .and_then(|rest| rest.split_once('`'))
            && let Some(parent) = path
                .strip_suffix(role)
                .and_then(|path| path.strip_suffix('.'))
            && (parent == "roles" || parent.ends_with(".roles"))
            && let Some(suggestion) =
                validate::closest_id(role, RoleOverrides::KEYS.iter().copied())
        {
            message.push_str(&format!(". Did you mean `{suggestion}`?"));
        }
        Self {
            message,
            path: Some(path),
            line: Some(error.line()).filter(|line| *line > 0),
            column: Some(error.column()).filter(|column| *column > 0),
        }
    }
}

/// Compiles standalone or preset-derived v2 documents into immutable visual settings.
#[derive(Clone, Debug)]
pub struct ThemeCompiler {
    max_bytes: usize,
    strict_contrast: bool,
    auto_fix_contrast: bool,
}

impl Default for ThemeCompiler {
    fn default() -> Self {
        Self::new()
    }
}

impl ThemeCompiler {
    /// Creates a compiler with a 256 KiB JSON limit and advisory contrast checks.
    pub const fn new() -> Self {
        Self {
            max_bytes: DEFAULT_MAX_BYTES,
            strict_contrast: false,
            auto_fix_contrast: false,
        }
    }

    /// Changes the untrusted JSON byte limit, up to 4 MiB.
    pub fn with_max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_bytes = max_bytes.min(MAX_BYTES);
        self
    }

    /// Byte limit for the JSON document supplied to this compiler.
    pub const fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// Rejects a custom theme when one of the checked contrast pairs falls below its target.
    pub const fn with_strict_contrast(mut self, strict: bool) -> Self {
        self.strict_contrast = strict;
        self
    }

    /// Allows the compiler to adjust foreground lightness before checking contrast.
    pub const fn with_auto_fix_contrast(mut self, auto_fix: bool) -> Self {
        self.auto_fix_contrast = auto_fix;
        self
    }

    /// Decodes a bounded JSON document and rejects duplicate keys on the input stream.
    pub fn parse_json(&self, bytes: &[u8]) -> Result<ThemeDocumentV2, ThemeError> {
        if bytes.len() > self.max_bytes {
            return Err(ThemeError::invalid(
                ".",
                format!("theme JSON exceeds the {} byte limit", self.max_bytes),
            ));
        }
        json::parse(bytes)
    }

    /// Decodes and compiles a theme, selecting the requested appearance or its default.
    pub fn compile_json(
        &self,
        bytes: &[u8],
        appearance: Option<Appearance>,
    ) -> Result<Arc<ResolvedThemeV2>, ThemeError> {
        self.compile(&self.parse_json(bytes)?, appearance)
    }

    /// Compiles a typed theme document.
    pub fn compile(
        &self,
        document: &ThemeDocumentV2,
        appearance: Option<Appearance>,
    ) -> Result<Arc<ResolvedThemeV2>, ThemeError> {
        self.resolve(
            document,
            appearance,
            self.strict_contrast,
            self.auto_fix_contrast,
        )
    }

    /// Validates document fields, preset inheritance, and the default appearance.
    pub fn validate_document(&self, document: &ThemeDocumentV2) -> Result<(), ThemeError> {
        self.default_appearance(document)?;
        Ok(())
    }

    /// Returns concrete appearances declared by the document or inherited from its preset.
    pub fn available_appearances(
        &self,
        document: &ThemeDocumentV2,
    ) -> Result<Vec<Appearance>, ThemeError> {
        let inherited = validated_base(document)?;
        Ok(concrete_appearances(
            inherited.into_iter().chain([&document.fields]),
        ))
    }

    /// Returns the declared, inherited, or sole appearance, if there is a default.
    pub fn default_appearance(
        &self,
        document: &ThemeDocumentV2,
    ) -> Result<Option<Appearance>, ThemeError> {
        let inherited = validated_base(document)?;
        let available = concrete_appearances(inherited.into_iter().chain([&document.fields]));
        default_appearance(inherited, &document.fields, &available)
    }

    /// Compiles an embedded preset using its original colors and strict contrast checks.
    #[cfg(feature = "presets")]
    pub fn compile_preset(
        &self,
        preset: BuiltinPreset,
        appearance: Option<Appearance>,
    ) -> Result<Arc<ResolvedThemeV2>, ThemeError> {
        let appearance = appearance.unwrap_or_else(|| preset.default_appearance());
        if !preset.supported_appearances().contains(&appearance) {
            return Err(unavailable_appearance("appearance", appearance));
        }
        preset.resolved(appearance, || {
            self.resolve(preset.document()?, Some(appearance), true, false)
        })
    }

    fn resolve(
        &self,
        document: &ThemeDocumentV2,
        requested: Option<Appearance>,
        strict: bool,
        auto_fix: bool,
    ) -> Result<Arc<ResolvedThemeV2>, ThemeError> {
        let inherited = validated_base(document)?;
        let document = &document.fields;
        let documents = inherited.into_iter().chain([document]);
        let appearance = select_appearance(inherited, document, requested)?;
        let mut form = Form::default();
        let mut typography = Typography::default();
        let mut elevation = Elevation::Flat;
        let mut seed = SeedPatch::default();
        let mut data = DataPatch::default();
        let mut canvas = Canvas::default();

        for document in documents.clone() {
            if let Some(patch) = &document.form {
                form.apply(patch);
                if let Some(spec) = &patch.elevation {
                    elevation = resolve_elevation(spec, appearance);
                }
            }
            if let Some(patch) = &document.typography {
                typography.apply(patch);
            }
            if let Some(patch) = &document.seed {
                seed.merge(patch);
            }
            if let Some(layer) = document.layer(appearance) {
                if let Some(patch) = &layer.seed {
                    seed.merge(patch);
                }
                if let Some(patch) = &layer.data {
                    data.merge(patch);
                }
                if let Some(CanvasPatch {
                    textures,
                    padding_px,
                }) = &layer.canvas
                {
                    if let Some(textures) = textures {
                        canvas.textures.clone_from(textures);
                    }
                    if let Some(padding) = padding_px {
                        canvas.padding_px = *padding;
                    }
                }
                if let Some(spec) = &layer.elevation {
                    elevation = resolve_elevation(spec, appearance);
                }
            }
        }

        let Some((canvas_color, ink, accent)) = seed.required_colors() else {
            return Err(ThemeError::invalid(
                format!("appearances.{appearance}.seed"),
                "appearance requires seed canvas, ink, and accent",
            ));
        };
        let mut roles = derive_roles(&seed, canvas_color, ink, accent, appearance);
        let mut explicit_roles = ExplicitContrastRoles::default();
        for document in documents {
            let layer_roles = document
                .layer(appearance)
                .and_then(|layer| layer.roles.as_ref());
            for roles_patch in document.roles.iter().chain(layer_roles) {
                roles.apply(roles_patch);
                explicit_roles.record(roles_patch);
            }
        }

        let palette = derive_palette(&data, accent, &roles.canvas, appearance);
        let mut base = FamilyTheme {
            roles,
            data: palette,
            form,
            typography,
            elevation,
            node_ordinal_palette: false,
            authored_features: authored_features(document, appearance),
        };
        let mut family_overrides = BTreeMap::<String, FamilyTheme>::new();
        let mut family_explicit_roles = BTreeMap::new();
        let mut family_data = BTreeMap::new();
        for (source, authored) in inherited
            .map(|base| (base, false))
            .into_iter()
            .chain([(document, true)])
        {
            for patch in &source.overrides {
                if patch.appearance.is_some_and(|mode| mode != appearance) {
                    continue;
                }
                for id in &patch.families {
                    if let Some(roles) = &patch.roles {
                        family_explicit_roles
                            .entry(id.as_str())
                            .or_insert(explicit_roles)
                            .record(roles);
                    }
                    let family = family_overrides
                        .entry(id.clone())
                        .or_insert_with(|| base.clone());
                    let data = patch.data.as_ref().map(|_| {
                        family_data
                            .entry(id.as_str())
                            .or_insert_with(|| data.clone())
                    });
                    apply_family_override(family, data, patch, appearance);
                    if authored {
                        family.authored_features = family
                            .authored_features
                            .union(form_features(patch.form.as_ref()));
                        if patch.elevation.is_some() {
                            family.authored_features =
                                family.authored_features.union(Cap::ELEVATION);
                        }
                        if patch
                            .data
                            .as_ref()
                            .is_some_and(|data| data.pattern_encoding.is_some())
                        {
                            family.authored_features =
                                family.authored_features.union(Cap::PATTERN_ENCODING);
                        }
                    }
                }
            }
        }

        let mut notices = Vec::new();
        let mut shared_inputs = Vec::new();
        let shared_data = base.data.clone();
        ContrastChecks {
            appearance,
            auto_fix,
            prefer_automatic_fill_fix: false,
            notices: &mut notices,
            scope: NoticeScope::Shared(&mut shared_inputs),
        }
        .check_family(&mut base, 1.0, "data.fill", accent, explicit_roles);
        for (id, family) in &mut family_overrides {
            let explicit_roles = family_explicit_roles
                .get(id.as_str())
                .copied()
                .unwrap_or(explicit_roles);
            if let Some(data) = family_data.get(id.as_str()) {
                family.data = derive_palette(data, accent, &family.roles.canvas, appearance);
            } else if family.roles.canvas != base.roles.canvas {
                family.data = derive_palette(&data, accent, &family.roles.canvas, appearance);
            }
            let (fill_opacity, fill_bg) =
                super::family_fill_contrast_context(Some(id.as_str()), &family.form);
            if id == super::PIE_FAMILY_ID {
                set_automatic_fill_ink(
                    &mut family.data,
                    &family.roles.canvas,
                    fill_opacity,
                    appearance,
                );
            }
            ContrastChecks {
                appearance,
                auto_fix,
                prefer_automatic_fill_fix: fill_opacity != 1.0
                    || family.roles.canvas != base.roles.canvas
                    || family.data.fill != shared_data.fill
                    || family.data.fill_ink != shared_data.fill_ink,
                notices: &mut notices,
                scope: NoticeScope::Family(id, &shared_inputs),
            }
            .check_family(family, fill_opacity, fill_bg, accent, explicit_roles);
        }
        if base.form.chart.pie_opacity != 1.0
            && !family_overrides.contains_key(super::PIE_FAMILY_ID)
        {
            let mut pie = base.clone();
            let (opacity, fill_bg) =
                super::family_fill_contrast_context(Some(super::PIE_FAMILY_ID), &pie.form);
            pie.data.fill_ink = shared_data.fill_ink;
            set_automatic_fill_ink(&mut pie.data, &pie.roles.canvas, opacity, appearance);
            ContrastChecks {
                appearance,
                auto_fix,
                prefer_automatic_fill_fix: true,
                notices: &mut notices,
                scope: NoticeScope::Family(super::PIE_FAMILY_ID, &shared_inputs),
            }
            .check_fill_ink(&mut pie, opacity, fill_bg);
            if pie.data.fill_ink != base.data.fill_ink
                || pie.data.automatic_fill_ink != base.data.automatic_fill_ink
            {
                family_overrides.insert(super::PIE_FAMILY_ID.to_owned(), pie);
            }
        }
        if strict
            && let Some(ThemeNotice::LowContrast {
                foreground,
                background,
                ratio,
                minimum,
            }) = notices
                .iter()
                .find(|notice| matches!(notice, ThemeNotice::LowContrast { .. }))
        {
            return Err(ThemeError::invalid(
                foreground,
                format!(
                    "{foreground} on {background} has {ratio:.2}:1 contrast, below {minimum}:1"
                ),
            ));
        }

        if canvas_polarity_mismatch(&base.roles.canvas, appearance) {
            notices.push(ThemeNotice::AppearancePolarityMismatch {
                appearance,
                family: None,
            });
        }
        for (id, family) in &family_overrides {
            if family.roles.canvas != base.roles.canvas
                && canvas_polarity_mismatch(&family.roles.canvas, appearance)
            {
                notices.push(ThemeNotice::AppearancePolarityMismatch {
                    appearance,
                    family: Some(id.clone()),
                });
            }
        }

        Ok(Arc::new(ResolvedThemeV2 {
            id: document.id.clone(),
            appearance,
            base,
            canvas,
            family_overrides,
            notices,
        }))
    }
}

fn form_features(form: Option<&FormPatch>) -> Cap {
    let Some(form) = form else {
        return Cap::default();
    };
    [
        (form.elevation.is_some(), Cap::ELEVATION),
        (
            form.radius.is_some() || form.container_radius.is_some(),
            Cap::RADIUS,
        ),
        (form.edge_style.is_some(), Cap::EDGE_STYLE),
        (form.marker_style.is_some(), Cap::MARKER_STYLE),
        (
            form.chart
                .as_ref()
                .is_some_and(|chart| *chart != Default::default()),
            Cap::CHART_POLISH,
        ),
    ]
    .into_iter()
    .filter_map(|(authored, feature)| authored.then_some(feature))
    .fold(Cap::default(), Cap::union)
}

fn authored_features(document: &ThemeDocumentFields, appearance: Appearance) -> Cap {
    let mut features = form_features(document.form.as_ref());
    if let Some(layer) = document.layer(appearance) {
        for (authored, feature) in [
            (layer.elevation.is_some(), Cap::ELEVATION),
            (
                layer
                    .data
                    .as_ref()
                    .is_some_and(|data| data.pattern_encoding.is_some()),
                Cap::PATTERN_ENCODING,
            ),
            (
                layer
                    .canvas
                    .as_ref()
                    .is_some_and(|canvas| canvas.textures.is_some()),
                Cap::CANVAS,
            ),
        ] {
            if authored {
                features = features.union(feature);
            }
        }
    }
    features
}

#[cfg(feature = "presets")]
pub(super) fn load_base(id: &str) -> Result<&'static ThemeDocumentFields, ThemeError> {
    let preset = BuiltinPreset::from_id(id).ok_or_else(|| {
        let mut message = format!("unknown built-in preset `{id}`");
        if let Some(suggestion) = BuiltinPreset::suggest_id(id) {
            message.push_str(&format!(". Did you mean `{suggestion}`?"));
        }
        ThemeError::invalid("extends", message)
    })?;
    let document = &preset.document()?.fields;
    if document.extends.is_some() {
        return Err(ThemeError::invalid(
            "extends",
            "preset extension is limited to one level",
        ));
    }
    validate::document(document)?;
    Ok(document)
}

#[cfg(not(feature = "presets"))]
pub(super) fn load_base(id: &str) -> Result<&'static ThemeDocumentFields, ThemeError> {
    Err(ThemeError::invalid(
        "extends",
        format!("built-in preset `{id}` requires the `presets` feature"),
    ))
}

fn validated_base(
    document: &ThemeDocumentV2,
) -> Result<Option<&'static ThemeDocumentFields>, ThemeError> {
    validate::document(&document.fields)?;
    document.extends().map(load_base).transpose()
}

fn select_appearance(
    inherited: Option<&ThemeDocumentFields>,
    document: &ThemeDocumentFields,
    requested: Option<Appearance>,
) -> Result<Appearance, ThemeError> {
    let available = concrete_appearances(inherited.into_iter().chain([document]));
    let default = default_appearance(inherited, document, &available)?;
    if let Some(appearance) = requested.or(default) {
        return available
            .contains(&appearance)
            .then_some(appearance)
            .ok_or_else(|| unavailable_appearance("appearance", appearance));
    }
    if available.is_empty() {
        Err(ThemeError::invalid(
            "appearances",
            "declare at least one appearance",
        ))
    } else {
        Err(ThemeError::invalid(
            "default_appearance",
            "select an appearance or declare a default",
        ))
    }
}

fn default_appearance(
    inherited: Option<&ThemeDocumentFields>,
    document: &ThemeDocumentFields,
    available: &[Appearance],
) -> Result<Option<Appearance>, ThemeError> {
    let default = document
        .default_appearance
        .or(inherited.and_then(|base| base.default_appearance));
    if let Some(appearance) = default
        && !available.contains(&appearance)
    {
        return Err(unavailable_appearance("default_appearance", appearance));
    }
    Ok(match available {
        [appearance] => Some(*appearance),
        _ => default,
    })
}

pub(super) fn concrete_appearances<'a>(
    documents: impl IntoIterator<Item = &'a ThemeDocumentFields>,
) -> Vec<Appearance> {
    let (mut light, mut dark) = (false, false);
    for document in documents {
        light |= document.layer(Appearance::Light).is_some();
        dark |= document.layer(Appearance::Dark).is_some();
    }
    [
        light.then_some(Appearance::Light),
        dark.then_some(Appearance::Dark),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn unavailable_appearance(path: &str, appearance: Appearance) -> ThemeError {
    ThemeError::invalid(
        path,
        format!("theme does not have a {appearance} appearance"),
    )
}

fn derive_roles(
    seed: &SeedPatch,
    canvas: Color,
    ink: Color,
    accent: Color,
    mode: Appearance,
) -> Roles {
    let dark = mode == Appearance::Dark;
    let effective_canvas = canvas.composite(backdrop(mode), 1.0);
    let [l, c, h] = effective_canvas.oklch();
    let surface = seed.surface.unwrap_or_else(|| {
        let l = if dark {
            l + 0.055
        } else {
            (l + 0.025).min(0.995)
        };
        Color::from_oklch(l, c * 0.85, h)
    });
    let container = Color::from_oklch(l + if dark { 0.030 } else { -0.032 }, c * 1.05, h);
    let callout = seed
        .callout
        .unwrap_or_else(|| Color::from_oklch(if dark { 0.30 } else { 0.94 }, 0.045, 82.0));
    let emphasis = surface.mix_oklab(accent, if dark { 0.22 } else { 0.12 });
    Roles {
        canvas: canvas.into(),
        surface_node: surface,
        surface_container: container,
        surface_callout: callout,
        surface_emphasis: emphasis,
        stroke_border: surface.mix_oklab(ink, if dark { 0.28 } else { 0.24 }),
        stroke_connector: effective_canvas.mix_oklab(ink, if dark { 0.62 } else { 0.56 }),
        stroke_guide: effective_canvas.mix_oklab(ink, if dark { 0.16 } else { 0.14 }),
        text_primary: ink,
        text_muted: effective_canvas.mix_oklab(ink, if dark { 0.72 } else { 0.68 }),
        text_title: ink,
        text_callout: ink,
        text_on_emphasis: ink,
        status_info: seed.info.unwrap_or(accent),
        status_success: seed.success.unwrap_or(if dark {
            Color::rgb(74, 222, 128)
        } else {
            Color::rgb(21, 128, 61)
        }),
        status_warn: seed.warn.unwrap_or(if dark {
            Color::rgb(251, 191, 36)
        } else {
            Color::rgb(180, 83, 9)
        }),
        status_danger: seed.danger.unwrap_or(if dark {
            Color::rgb(248, 113, 113)
        } else {
            Color::rgb(185, 28, 28)
        }),
    }
}

#[derive(Clone, Copy, Default)]
struct ExplicitContrastRoles([bool; ContrastRole::ALL.len()]);

impl ExplicitContrastRoles {
    fn record(&mut self, patch: &RoleOverrides) {
        for &role in ContrastRole::ALL {
            self.0[role as usize] |= role.get_override(patch).is_some();
        }
    }

    const fn contains(self, role: ContrastRole) -> bool {
        self.0[role as usize]
    }

    fn resolve_surface_ink(self, roles: &mut Roles, appearance: Appearance) {
        if self.contains(ContrastRole::Callout) && self.contains(ContrastRole::OnEmphasis) {
            return;
        }
        let canvas = roles
            .canvas
            .first_color()
            .composite(backdrop(appearance), 1.0);
        let primary = roles.text_primary.composite(canvas, 1.0);
        let candidates = match appearance {
            Appearance::Dark => [canvas, primary],
            Appearance::Light => [primary, roles.surface_node.composite(canvas, 1.0)],
        };
        if !self.contains(ContrastRole::Callout) {
            roles.text_callout =
                surface_ink(roles.surface_callout, &roles.canvas, candidates, appearance);
        }
        if !self.contains(ContrastRole::OnEmphasis) {
            roles.text_on_emphasis = surface_ink(
                roles.surface_emphasis,
                &roles.canvas,
                candidates,
                appearance,
            );
        }
    }
}

fn derive_palette(
    data: &DataPatch,
    accent: Color,
    canvas: &Paint,
    mode: Appearance,
) -> DataPalette {
    let dark = mode == Appearance::Dark;
    let h = accent.oklch()[2];
    let hues = || (0..10).map(|index| h + f64::from(index) * 137.508);
    let ink = data.ink.clone().unwrap_or_else(|| {
        let (l, c) = if dark { (0.74, 0.13) } else { (0.48, 0.14) };
        hues()
            .map(|h| {
                let ink = Color::from_oklch(l, c, h);
                fit_contrast(ink, |color| {
                    Paint::Solid(color).minimum_contrast_over(canvas, 1.0, None, mode)
                        >= DERIVED_SERIES_CONTRAST
                })
                .unwrap_or(ink)
            })
            .collect()
    });
    let fill = data.fill.clone().unwrap_or_else(|| {
        hues()
            .map(|h| Color::from_oklch(if dark { 0.34 } else { 0.84 }, 0.085, h))
            .collect()
    });
    let authored_fill_ink = match data.fill_ink {
        Some(FillInk::Color(ink)) => Some(ink),
        Some(FillInk::Auto(_)) | None => None,
    };
    let fill_ink = fill
        .iter()
        .map(|color| {
            authored_fill_ink
                .unwrap_or_else(|| automatic_fill_ink_over(*color, canvas, 1.0, backdrop(mode)))
        })
        .collect();
    DataPalette {
        ink: ink.into(),
        fill: fill.into(),
        fill_ink,
        pattern_encoding: data.pattern_encoding.unwrap_or(false),
        automatic_fill_ink: authored_fill_ink.is_none(),
    }
}

fn set_automatic_fill_ink(data: &mut DataPalette, canvas: &Paint, opacity: f64, mode: Appearance) {
    if data.automatic_fill_ink {
        data.fill_ink = automatic_fill_inks(data, canvas, opacity, mode).collect();
    }
}

fn automatic_fill_inks<'a>(
    data: &'a DataPalette,
    canvas: &'a Paint,
    opacity: f64,
    mode: Appearance,
) -> impl Iterator<Item = Color> + 'a {
    data.fill
        .iter()
        .map(move |&color| automatic_fill_ink_over(color, canvas, opacity, backdrop(mode)))
}

fn fit_contrast(color: Color, passes: impl Fn(Color) -> bool) -> Option<Color> {
    if passes(color) || color.channels()[3] != 255 {
        return None;
    }
    let [lightness, chroma, hue] = color.oklch();
    let color_at = |value| Color::from_oklch(value, chroma, hue);
    let refine = |mut passing: f64, mut failing: f64| {
        for _ in 0..12 {
            let middle = f64::midpoint(passing, failing);
            if passes(color_at(middle)) {
                passing = middle;
            } else {
                failing = middle;
            }
        }
        ((passing - lightness).abs(), color_at(passing))
    };
    let nearest_endpoint = [0.0, 1.0]
        .into_iter()
        .filter(|&endpoint| passes(color_at(endpoint)))
        .map(|endpoint| refine(endpoint, lightness))
        .min_by(|first, second| first.0.total_cmp(&second.0));
    if let Some((_, color)) = nearest_endpoint {
        return Some(color);
    }

    const LIGHTNESS_STEPS: u16 = 2 * (u8::MAX as u16 + 1);
    let step = 1.0 / f64::from(LIGHTNESS_STEPS);
    (1..LIGHTNESS_STEPS)
        .find_map(|index| {
            let distance = f64::from(index) * step;
            [-1.0, 1.0]
                .into_iter()
                .filter_map(|direction| {
                    let probe = lightness + direction * distance;
                    if probe <= 0.0 || probe >= 1.0 || !passes(color_at(probe)) {
                        return None;
                    }
                    let previous = lightness + direction * (distance - step);
                    Some(refine(probe, previous))
                })
                .min_by(|first, second| first.0.total_cmp(&second.0))
        })
        .map(|(_, color)| color)
}

struct ContrastChecks<'a> {
    appearance: Appearance,
    auto_fix: bool,
    prefer_automatic_fill_fix: bool,
    notices: &'a mut Vec<ThemeNotice>,
    scope: NoticeScope<'a>,
}

enum NoticeScope<'a> {
    Shared(&'a mut Vec<ContrastNoticeInput>),
    Family(&'a str, &'a [ContrastNoticeInput]),
}

struct ContrastNoticeInput {
    name: ContrastName,
    kind: ContrastNoticeKind,
    color: Color,
    opacity: f64,
    paints: Vec<(Paint, Option<Paint>)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContrastName {
    Role(&'static str),
    Ink(usize),
    FillInk(usize),
}

impl std::fmt::Display for ContrastName {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Role(name) => formatter.write_str(name),
            Self::Ink(index) => write!(formatter, "data.ink[{index}]"),
            Self::FillInk(index) => write!(formatter, "data.fill_ink[{index}]"),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum ContrastNoticeKind {
    Adjusted(Color),
    Low {
        background: &'static str,
        ratio: f64,
        minimum: f64,
    },
}

impl ContrastNoticeKind {
    fn matches_shared(self, shared: Self) -> bool {
        match self {
            Self::Low {
                background: "pie.data.fill",
                ratio,
                minimum,
            } => {
                self == shared
                    || shared
                        == Self::Low {
                            background: "data.fill",
                            ratio,
                            minimum,
                        }
            }
            _ => self == shared,
        }
    }
}

impl ContrastChecks<'_> {
    fn push_notice<'a>(
        &mut self,
        name: ContrastName,
        kind: ContrastNoticeKind,
        color: Color,
        backgrounds: impl Iterator<Item = ContrastBackground<'a>> + Clone,
        opacity: f64,
    ) {
        let paints = backgrounds
            .map(|(_, paint, canvas)| (paint, canvas.filter(|_| !is_opaque(paint, opacity))));
        let foreground = match &mut self.scope {
            NoticeScope::Shared(inputs) => {
                inputs.push(ContrastNoticeInput {
                    name,
                    kind,
                    color,
                    opacity,
                    paints: paints
                        .map(|(paint, canvas)| (paint.clone(), canvas.cloned()))
                        .collect(),
                });
                name.to_string()
            }
            NoticeScope::Family(id, inputs) => {
                if inputs.iter().any(|input| {
                    input.opacity == opacity
                        && input.color == color
                        && input.name == name
                        && kind.matches_shared(input.kind)
                        && input
                            .paints
                            .iter()
                            .map(|(paint, canvas)| (paint, canvas.as_ref()))
                            .eq(paints.clone())
                }) {
                    return;
                }
                format!("family_overrides[{id:?}].{name}")
            }
        };
        self.notices.push(match kind {
            ContrastNoticeKind::Adjusted(color) => {
                ThemeNotice::ContrastAdjusted { foreground, color }
            }
            ContrastNoticeKind::Low {
                background,
                ratio,
                minimum,
            } => ThemeNotice::LowContrast {
                foreground,
                background,
                ratio,
                minimum,
            },
        });
    }

    fn check<'a>(
        &mut self,
        name: ContrastName,
        color: &mut Color,
        backgrounds: impl Iterator<Item = ContrastBackground<'a>> + Clone,
        opacity: f64,
        minimum: f64,
        derived: bool,
    ) {
        let appearance = self.appearance;
        let ratio = |color, background| contrast_ratio(color, background, opacity, appearance);
        if (self.auto_fix || derived)
            && let Some(adjusted) = fit_contrast(*color, |candidate| {
                backgrounds
                    .clone()
                    .all(|background| ratio(candidate, background) >= minimum)
            })
        {
            let original = *color;
            *color = adjusted;
            if !derived {
                self.push_notice(
                    name,
                    ContrastNoticeKind::Adjusted(adjusted),
                    original,
                    backgrounds.clone(),
                    opacity,
                );
            }
        }
        for target in backgrounds {
            let ratio = ratio(*color, target);
            if ratio < minimum {
                self.push_notice(
                    name,
                    ContrastNoticeKind::Low {
                        background: target.0,
                        ratio,
                        minimum,
                    },
                    *color,
                    std::iter::once(target),
                    opacity,
                );
            }
        }
    }

    fn check_role(
        &mut self,
        roles: &mut Roles,
        role: ContrastRole,
        explicit: ExplicitContrastRoles,
    ) {
        let surfaces = ContrastSurfaces::new(roles);
        let backgrounds = role.surfaces().iter().map(|&surface| surfaces.get(surface));
        let mut color = role.color(roles);
        let fit_derived = matches!(role, ContrastRole::Border | ContrastRole::Connector)
            && !explicit.contains(role);
        self.check(
            ContrastName::Role(role.name()),
            &mut color,
            backgrounds,
            1.0,
            role.minimum(),
            fit_derived,
        );
        *role.color_mut(roles) = color;
    }

    fn check_family(
        &mut self,
        family: &mut FamilyTheme,
        fill_opacity: f64,
        fill_background: &'static str,
        accent: Color,
        explicit: ExplicitContrastRoles,
    ) {
        let roles = &mut family.roles;
        for &role in ContrastRole::ALL {
            match role {
                ContrastRole::Title if !explicit.contains(role) => {
                    let surfaces = ContrastSurfaces::new(roles);
                    let readable = |color, background| {
                        contrast_ratio(color, background, 1.0, self.appearance) >= role.minimum()
                    };
                    let readable_on_all = |color| {
                        role.surfaces()
                            .iter()
                            .all(|&surface| readable(color, surfaces.get(surface)))
                    };
                    roles.text_title = if readable(accent, surfaces.get(ContrastSurface::Canvas))
                        && (readable_on_all(accent) || !readable_on_all(roles.text_primary))
                    {
                        accent
                    } else {
                        roles.text_primary
                    };
                }
                ContrastRole::Callout => explicit.resolve_surface_ink(roles, self.appearance),
                _ => {}
            }
            self.check_role(roles, role, explicit);
        }
        let canvas = ("canvas", &roles.canvas, None);
        let mut series = std::borrow::Cow::Borrowed(family.data.ink.as_ref());
        for (index, &original) in family.data.ink.iter().enumerate() {
            let mut color = original;
            self.check(
                ContrastName::Ink(index),
                &mut color,
                [canvas].into_iter(),
                1.0,
                GRAPHIC_CONTRAST,
                false,
            );
            if color != original {
                series.to_mut()[index] = color;
            }
        }
        if let std::borrow::Cow::Owned(series) = series {
            family.data.ink = series.into();
        }
        self.check_fill_ink(family, fill_opacity, fill_background);
    }

    fn check_fill_ink(&mut self, family: &mut FamilyTheme, opacity: f64, background: &'static str) {
        let canvas = &family.roles.canvas;
        let appearance = self.appearance;
        let ratio = |ink, fill| {
            contrast_ratio(
                ink,
                (background, &Paint::Solid(fill), Some(canvas)),
                opacity,
                appearance,
            )
        };
        let mut fill_ink = std::borrow::Cow::Borrowed(family.data.fill_ink.as_ref());
        if self.auto_fix {
            for (index, (&fill, &ink)) in family
                .data
                .fill
                .iter()
                .zip(family.data.fill_ink.iter())
                .enumerate()
            {
                if let Some(adjusted) =
                    fit_contrast(ink, |color| ratio(color, fill) >= TEXT_CONTRAST)
                    && adjusted != ink
                {
                    fill_ink.to_mut()[index] = adjusted;
                }
            }
            if self.prefer_automatic_fill_fix
                && matches!(fill_ink, std::borrow::Cow::Owned(_))
                && fill_ink.windows(2).any(|pair| pair[0] != pair[1])
            {
                let automatic: Vec<_> =
                    automatic_fill_inks(&family.data, canvas, opacity, appearance).collect();
                if automatic
                    .iter()
                    .zip(family.data.fill.iter())
                    .all(|(&ink, &fill)| ratio(ink, fill) >= TEXT_CONTRAST)
                {
                    fill_ink = std::borrow::Cow::Owned(automatic);
                    family.data.automatic_fill_ink = true;
                }
            }
        }
        for (index, ((&fill, &ink), &original)) in family
            .data
            .fill
            .iter()
            .zip(fill_ink.iter())
            .zip(family.data.fill_ink.iter())
            .enumerate()
        {
            let name = ContrastName::FillInk(index);
            let surface = (background, &Paint::Solid(fill), Some(canvas));
            if ink != original {
                self.push_notice(
                    name,
                    ContrastNoticeKind::Adjusted(ink),
                    original,
                    std::iter::once(surface),
                    opacity,
                );
            }
            let ratio = ratio(ink, fill);
            if ratio < TEXT_CONTRAST {
                self.push_notice(
                    name,
                    ContrastNoticeKind::Low {
                        background,
                        ratio,
                        minimum: TEXT_CONTRAST,
                    },
                    ink,
                    std::iter::once(surface),
                    opacity,
                );
            }
        }
        if let std::borrow::Cow::Owned(fill_ink) = fill_ink {
            family.data.fill_ink = fill_ink.into();
        }
    }
}

fn apply_family_override(
    family: &mut FamilyTheme,
    data: Option<&mut DataPatch>,
    patch: &FamilyOverride,
    appearance: Appearance,
) {
    if let Some(roles) = &patch.roles {
        family.roles.apply(roles);
    }
    if let Some((data, patch)) = data.zip(patch.data.as_ref()) {
        data.merge(patch);
    }
    if let Some(form) = &patch.form {
        family.form.apply(form);
    }
    if let Some(elevation) = patch
        .elevation
        .as_ref()
        .or_else(|| patch.form.as_ref()?.elevation.as_ref())
    {
        family.elevation = resolve_elevation(elevation, appearance);
    }
    if let Some(typography) = &patch.typography {
        family.typography.apply(typography);
    }
    if let Some(ordinal) = patch.node_ordinal_palette {
        family.node_ordinal_palette = ordinal;
    }
}

fn resolve_elevation(elevation: &ElevationSpec, mode: Appearance) -> Elevation {
    let shadow = |dy, blur, color, opacity| Elevation::Shadows {
        layers: Arc::new([ShadowLayer {
            dx: 0.0,
            dy,
            blur,
            color,
            opacity,
        }]),
    };
    match elevation {
        ElevationSpec::Preset(ElevationPreset::Flat) => Elevation::Flat,
        ElevationSpec::Preset(ElevationPreset::Soft) if mode == Appearance::Dark => {
            shadow(3.0, 6.0, BLACK, 0.32)
        }
        ElevationSpec::Preset(ElevationPreset::Soft) => shadow(2.0, 4.0, DARK_INK, 0.10),
        ElevationSpec::Preset(ElevationPreset::Crisp) => shadow(1.5, 1.5, DARK_INK, 0.14),
        ElevationSpec::Effect(ElevationEffect::LayeredStack { layers }) => Elevation::Shadows {
            layers: layers.as_slice().into(),
        },
        ElevationSpec::Effect(ElevationEffect::Glow {
            color,
            blur,
            opacity,
        }) => Elevation::Glow {
            color: *color,
            blur: *blur,
            opacity: *opacity,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_validation_rejects_an_unavailable_default_appearance() {
        let compiler = ThemeCompiler::new();
        let document = compiler
            .parse_json(
                br##"{
            "schema_version": 2,
            "default_appearance": "dark",
            "appearances": {
                "light": { "seed": { "canvas": "#FFFFFF", "ink": "#1E293B", "accent": "#2563EB" } }
            }
        }"##,
            )
            .unwrap();
        let error = compiler.validate_document(&document).unwrap_err();
        assert_eq!(error.path(), Some("default_appearance"));
    }

    #[test]
    fn light_mode_transparent_canvas_derives_light_surfaces_and_preserves_transparent_canvas() {
        let document = br##"{
            "schema_version": 2,
            "appearances": {
                "light": {
                    "seed": {
                        "canvas": "#00000000",
                        "ink": "#1E293B",
                        "accent": "#2563EB"
                    }
                }
            }
        }"##;
        let theme = ThemeCompiler::new()
            .compile_json(document, Some(Appearance::Light))
            .unwrap();
        let roles = theme.roles();

        assert_eq!(roles.canvas, Paint::Solid(Color::TRANSPARENT));
        assert_eq!(roles.canvas.first_color().to_string(), "#00000000");

        let node_lightness = roles.surface_node.oklch()[0];
        let container_lightness = roles.surface_container.oklch()[0];
        assert!(
            node_lightness > 0.85,
            "expected light-mode surface_node, got {} (oklch L = {node_lightness})",
            roles.surface_node
        );
        assert!(
            container_lightness > 0.85,
            "expected light-mode surface_container, got {} (oklch L = {container_lightness})",
            roles.surface_container
        );
    }

    #[test]
    fn auto_fixed_primary_text_feeds_unauthored_surface_ink_roles() {
        let authored_primary = Color::rgb(136, 162, 214);
        let document = br##"{
            "schema_version": 2,
            "appearances": {
                "light": {
                    "seed": {
                        "canvas": "#FFFFFF",
                        "ink": "#1E293B",
                        "accent": "#2563EB",
                        "surface": "#FFFFFF",
                        "callout": "#FFFBEB"
                    },
                    "roles": {
                        "surface.container": "#E2E8F0",
                        "surface.emphasis": "#EFF6FF",
                        "text.primary": "#88A2D6"
                    }
                }
            }
        }"##;
        let theme = ThemeCompiler::new()
            .with_strict_contrast(true)
            .with_auto_fix_contrast(true)
            .compile_json(document, Some(Appearance::Light))
            .unwrap();
        let roles = theme.roles();

        assert_ne!(roles.text_primary, authored_primary);
        assert_ne!(roles.text_primary, DARK_INK);
        assert_eq!(roles.text_callout, roles.text_primary);
        assert_eq!(roles.text_on_emphasis, roles.text_primary);
        assert!(roles.text_callout.contrast(roles.surface_callout) >= TEXT_CONTRAST);
        assert!(roles.text_on_emphasis.contrast(roles.surface_emphasis) >= TEXT_CONTRAST);
        assert!(theme.notices().iter().any(|notice| matches!(
            notice,
            ThemeNotice::ContrastAdjusted { foreground, color }
                if foreground == "text.primary" && *color == roles.text_primary
        )));
        assert!(!theme.notices().iter().any(|notice| matches!(
            notice,
            ThemeNotice::ContrastAdjusted { foreground, .. }
                | ThemeNotice::LowContrast { foreground, .. }
                if matches!(foreground.as_str(), "text.callout" | "text.on_emphasis")
        )));
    }
}
