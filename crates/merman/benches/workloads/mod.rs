//! One child process observes one ordered workload. Verification runs outside the observation.

mod topology;

#[cfg(feature = "outlined-svg")]
use merman::OutlinedSvgRequest;
use merman::model::hex_lower;
#[cfg(feature = "native-compact")]
use merman::svg::SvgOutputProfile;
use merman::svg::{
    DiagramFamilyId, LayoutAdaptation, LayoutAdaptationObservation, RenderCapability,
    RenderCapabilityPlan, RenderResourcePolicy, RenderResourceProfile, ShoalLayoutFrame,
    SvgGeneration, SvgPipeline,
};
use merman::theme::{Appearance, BuiltinPreset, ThemeCompiler, ThemeSelection};
use merman::{
    MermaidEngine, OperationControl, ParseOptions, PresentationArtifact, RenderEvidence,
    RenderOutput, RenderRequest, Renderer, SourcePresentationConfig, SvgRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{hint::black_box, io, sync::Arc, time::Instant};

#[derive(Deserialize)]
struct Request {
    source: String,
    diagram_id: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Operation {
    SvgData,
    StaticSvg,
    ResvgSvg,
    Svg,
    NativeCompact,
    DrawList,
    OutlinedSvg,
    LayoutJson,
    PrepareDrop,
    PrepareRetained,
}

impl Operation {
    fn check_features(self) -> Result<(), String> {
        match self {
            Self::NativeCompact if !cfg!(feature = "native-compact") => {
                Err("native-compact requires the native-compact feature".into())
            }
            Self::DrawList if !cfg!(feature = "native-compact") => {
                Err("draw-list requires the native-compact feature".into())
            }
            Self::OutlinedSvg if !cfg!(feature = "outlined-svg") => {
                Err("outlined-svg requires the outlined-svg feature".into())
            }
            _ => Ok(()),
        }
    }

    fn svg_request(self, input: &Request, resources: Option<RenderResourcePolicy>) -> SvgRequest {
        let mut request = SvgRequest::default();
        request.options.diagram_id = Some(input.diagram_id.clone());
        if let Some(resources) = resources {
            request.environment = request.environment.with_resource_policy(resources);
        }
        request.pipeline = match self {
            Self::StaticSvg => Some(SvgPipeline::parity().with_generation(SvgGeneration::Static)),
            Self::ResvgSvg => {
                Some(SvgPipeline::resvg_safe().with_generation(SvgGeneration::Static))
            }
            _ => None,
        };
        #[cfg(feature = "native-compact")]
        if matches!(self, Self::NativeCompact | Self::DrawList) {
            request.output_profile = SvgOutputProfile::NativeCompact;
        }
        request
    }
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum ThemeCompileMode {
    #[default]
    Precompiled,
    ColdCompile,
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum ShoalFrameMode {
    #[default]
    None,
    InMemory,
    JsonRoundtrip,
}

struct ThemeRecipe {
    document: &'static str,
    appearance: Option<Appearance>,
}

impl ThemeRecipe {
    fn named(name: &str) -> Result<Self, String> {
        let (document, appearance) = match name {
            "studio-sketch" => (
                r#"{"schema_version":2,"extends":"studio","form":{"edge_style":"sketch"}}"#,
                None,
            ),
            "studio-dark" => (BuiltinPreset::Studio.json(), Some(Appearance::Dark)),
            "editorial" => (BuiltinPreset::Swiss.json(), None),
            id => (
                BuiltinPreset::from_id(id)
                    .ok_or_else(|| format!("unknown native theme {id:?}"))?
                    .json(),
                None,
            ),
        };
        Ok(Self {
            document,
            appearance,
        })
    }

    fn compile(&self) -> Result<ThemeSelection, String> {
        // The preset compiler caches resolved results across batches. Compile the editable JSON.
        ThemeCompiler::new()
            .compile_json(self.document.as_bytes(), self.appearance)
            .map(ThemeSelection::compiled)
            .map_err(|error| error.to_string())
    }
}

enum Theme {
    Precompiled(ThemeSelection),
    ColdCompile(ThemeRecipe),
}

#[derive(Deserialize)]
#[serde(tag = "task", rename_all = "lowercase")]
enum Job {
    Measure {
        metric: String,
        operation: Operation,
        requests: Vec<Request>,
        warmups: usize,
        site: Option<Value>,
        resource_profile: Option<String>,
        #[serde(default)]
        fit_width: Option<f64>,
        #[serde(default)]
        native_theme: Option<String>,
        #[serde(default)]
        theme_compile_mode: Option<ThemeCompileMode>,
        #[serde(default)]
        shoal_frame_mode: Option<ShoalFrameMode>,
        #[serde(default)]
        verify_only: bool,
        #[serde(default)]
        verify_layout: bool,
        #[serde(default)]
        lock_site_layout: bool,
        #[serde(default)]
        return_measured_svg: bool,
    },
    Topology {
        source: String,
        nodes: usize,
        edges: usize,
    },
}

enum Product {
    Data(String),
    #[cfg(feature = "native-compact")]
    DrawList {
        items: usize,
        signature: Option<Value>,
    },
    Layout(Vec<u8>),
    Prepared(PresentationArtifact),
}

struct LayoutObservation {
    family: DiagramFamilyId,
    required: Vec<RenderCapability>,
    work_units: usize,
    adaptation: Option<LayoutAdaptationObservation>,
}

#[derive(Default)]
struct Verification {
    layout: Option<LayoutObservation>,
}

impl LayoutObservation {
    fn new(evidence: &RenderEvidence, adaptation: Option<LayoutAdaptationObservation>) -> Self {
        Self {
            family: evidence.family_id(),
            required: evidence.required_capabilities().to_vec(),
            work_units: evidence.layout_work_units(),
            adaptation,
        }
    }
}

fn identity(bytes: &[u8]) -> Value {
    json!({"bytes": bytes.len(), "sha256": hex_lower(&Sha256::digest(bytes))})
}

impl Product {
    fn result_size(&self) -> usize {
        match self {
            Self::Data(svg) => svg.len(),
            #[cfg(feature = "native-compact")]
            Self::DrawList { items, .. } => *items,
            Self::Layout(bytes) => bytes.len(),
            Self::Prepared(artifact) => artifact.diagram_type().len(),
        }
    }

    fn verification_output(self, verify_layout: bool) -> Result<Value, String> {
        let size = self.result_size();
        let mut verified = match self {
            // The driver validates complete SVG text outside the measurement interval.
            Self::Data(svg) => return Ok(Value::String(svg)),
            #[cfg(feature = "native-compact")]
            Self::DrawList { signature, .. } => signature.ok_or("missing DrawList verification")?,
            Self::Layout(bytes) => {
                let parsed: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                if parsed.get("layout").is_none() {
                    return Err("missing layout in JSON".into());
                }
                let mut signature = identity(&bytes);
                if let Some(adaptation) = parsed.pointer("/meta/layout_adaptation") {
                    signature["layout_adaptation"] = adaptation.clone();
                }
                if verify_layout {
                    signature["layout_json"] = parsed;
                }
                signature
            }
            Self::Prepared(artifact) => {
                // Hash the public preparation result without applying a second target's export policy.
                let meta = artifact.metadata();
                let metadata = serde_json::to_vec(&(
                    artifact.semantic_kind(),
                    &meta.diagram_type,
                    &meta.title,
                    meta.config.as_value(),
                    meta.effective_config.as_value(),
                    meta.effective_config
                        .explicit_config_paths()
                        .collect::<Vec<_>>(),
                ))
                .map_err(|e| e.to_string())?;
                identity(&metadata)
            }
        };
        verified["observed_size"] = json!(size);
        Ok(verified)
    }
}

pub(super) struct Trial<'a> {
    renderer: Renderer,
    operation: Operation,
    resources: Option<RenderResourcePolicy>,
    fit_width: Option<f64>,
    theme: Option<Theme>,
    frame_mode: ShoalFrameMode,
    inputs: &'a [Request],
    retained: Vec<PresentationArtifact>,
    sizes: Vec<usize>,
}

impl Trial<'_> {
    fn batch_theme(&self) -> Result<Option<ThemeSelection>, String> {
        match &self.theme {
            Some(Theme::Precompiled(theme)) => Ok(Some(theme.clone())),
            Some(Theme::ColdCompile(recipe)) => recipe.compile().map(Some),
            None => Ok(None),
        }
    }

    fn svg_request(&self, input: &Request, theme: Option<&ThemeSelection>) -> SvgRequest {
        let mut request = self.operation.svg_request(input, self.resources);
        if let Some(width) = self.fit_width {
            request.layout = request
                .layout
                .with_container_size(width, 600.0)
                .with_adaptation_if_supported(LayoutAdaptation::FitWidth)
                .with_fold_wide_ranks(true);
        }
        if let Some(theme) = theme {
            request = request.with_native_theme(theme.clone());
        }
        request
    }

    fn execute(
        &self,
        input: &Request,
        theme: Option<&ThemeSelection>,
        previous_frame: &mut Option<Arc<ShoalLayoutFrame>>,
        has_next: bool,
        verification: Option<&mut Verification>,
    ) -> Result<Product, String> {
        let control = OperationControl::new();
        let source = &input.source;
        let empty = || format!("{} returned no diagram", input.diagram_id);
        let request = || self.svg_request(input, theme);
        match self.operation {
            Operation::SvgData | Operation::StaticSvg | Operation::ResvgSvg => self
                .renderer
                .render_svg_data(RenderRequest::svg(source, control, request()))
                .map_err(|e| e.to_string())?
                .map(Product::Data)
                .ok_or_else(empty),
            Operation::Svg | Operation::NativeCompact => {
                let mut request = request();
                if self.frame_mode != ShoalFrameMode::None {
                    // Passing even an empty previous frame enables capture for the first request.
                    request.layout = request
                        .layout
                        .with_shoal_layout_frame(previous_frame.take());
                }
                let RenderOutput::Svg(Some(output)) = self
                    .renderer
                    .render(RenderRequest::svg(source, control, request))
                    .map_err(|e| e.to_string())?
                else {
                    return Err(empty());
                };
                if self.frame_mode != ShoalFrameMode::None {
                    let frame = output.shoal_layout_frame().ok_or_else(|| {
                        format!("{}: no Shoal layout frame was captured", input.diagram_id)
                    })?;
                    if has_next {
                        let replay = match self.frame_mode {
                            // The public output borrows the frame. Cloning retains its shared scratch.
                            ShoalFrameMode::InMemory => frame.clone(),
                            ShoalFrameMode::JsonRoundtrip => {
                                let bytes = serde_json::to_vec(frame).map_err(|e| e.to_string())?;
                                serde_json::from_slice(&bytes).map_err(|e| e.to_string())?
                            }
                            ShoalFrameMode::None => unreachable!(),
                        };
                        *previous_frame = Some(Arc::new(replay));
                    }
                }
                if let Some(verification) = verification {
                    verification.layout = Some(LayoutObservation::new(
                        output.evidence(),
                        output.layout_adaptation(),
                    ));
                }
                let (svg, evidence) = output.into_parts();
                black_box(evidence);
                Ok(Product::Data(svg))
            }
            #[cfg(feature = "native-compact")]
            Operation::DrawList => {
                let drawing = black_box(
                    self.renderer
                        .render_draw_list_with(source, request().into(), control)
                        .map_err(|e| e.to_string())?,
                );
                let items = drawing.groups().iter().map(|group| group.items.len()).sum();
                let signature = if verification.is_some() {
                    let bytes = serde_json::to_vec(&drawing).map_err(|e| e.to_string())?;
                    let mut signature = identity(&bytes);
                    signature["family"] = json!(drawing.family());
                    signature["observed_size_unit"] = json!("items");
                    Some(signature)
                } else {
                    None
                };
                Ok(Product::DrawList { items, signature })
            }
            #[cfg(feature = "outlined-svg")]
            Operation::OutlinedSvg => {
                let output = self
                    .renderer
                    .render_outlined_svg_with(
                        source,
                        OutlinedSvgRequest::default().with_svg(request()),
                        control,
                    )
                    .map_err(|e| e.to_string())?;
                if let Some(verification) = verification {
                    let fonts = output.export_report().fonts;
                    if fonts.unresolved_font_request()
                        || fonts.unresolved_glyph_fallback()
                        || fonts.notdef_glyph_count() != 0
                    {
                        let missing: String = fonts.missing_characters().collect();
                        return Err(format!(
                            "outlined SVG has incomplete font coverage (missing characters: {missing:?})"
                        ));
                    }
                    verification.layout = Some(LayoutObservation::new(
                        output.evidence(),
                        output.layout_adaptation(),
                    ));
                }
                Ok(Product::Data(output.into_svg()))
            }
            Operation::LayoutJson => {
                let mut bytes = Vec::new();
                let present = self
                    .renderer
                    .write_layout_json(
                        RenderRequest::layout_json(source, control, request()),
                        &mut bytes,
                        false,
                    )
                    .map_err(|e| e.to_string())?;
                present.then_some(Product::Layout(bytes)).ok_or_else(empty)
            }
            Operation::PrepareDrop | Operation::PrepareRetained => self
                .renderer
                .prepare_presentation(source, control)
                .map_err(|e| e.to_string())?
                .map(Product::Prepared)
                .ok_or_else(empty),
            #[cfg(not(feature = "native-compact"))]
            Operation::DrawList => unreachable!("features checked before execution"),
            #[cfg(not(feature = "outlined-svg"))]
            Operation::OutlinedSvg => unreachable!("features checked before execution"),
        }
    }

    pub(super) fn batch(&mut self) -> Result<(), String> {
        self.sizes.clear();
        let theme = self.batch_theme()?;
        let mut frame = None;
        for (i, input) in self.inputs.iter().enumerate() {
            let product = black_box(self.execute(
                input,
                theme.as_ref(),
                &mut frame,
                i + 1 < self.inputs.len(),
                None,
            )?);
            self.sizes.push(product.result_size());
            if matches!(self.operation, Operation::PrepareRetained)
                && let Product::Prepared(artifact) = product
            {
                self.retained.push(artifact);
            }
        }
        Ok(())
    }

    pub(super) fn release(&mut self) {
        self.retained.clear();
    }

    fn verify(
        &self,
        verify_layout: bool,
        #[cfg(feature = "benchmark-stages")] stage_layout: Option<Option<&str>>,
    ) -> Result<Value, String> {
        let theme = self.batch_theme()?;
        let theme = theme.as_ref();
        let mut frame = None;
        let mut products = self.inputs.iter().enumerate().map(|(i, input)| {
            let mut verified = Verification::default();
            let result = self.execute(
                input,
                theme,
                &mut frame,
                i + 1 < self.inputs.len(),
                Some(&mut verified),
            );
            (input, result, verified.layout)
        });
        let mut outputs = Vec::with_capacity(self.inputs.len());
        let mut layout_evidence = Vec::new();
        let mut layout_adaptation = Vec::new();
        let mut verify = |(input, result, mut layout): (
            &Request,
            Result<Product, String>,
            Option<LayoutObservation>,
        )| {
            let (output, evidence, adaptation) = match result {
                Ok(product) => {
                    if (verify_layout || self.fit_width.is_some())
                        && layout.is_none()
                        && let Product::Data(svg) = &product
                    {
                        layout = Some(self.svg_witness(input, theme, svg)?);
                    }
                    let adaptation = layout.as_ref().and_then(|layout| layout.adaptation);
                    let evidence = if verify_layout {
                        self.layout_evidence(
                            input,
                            theme,
                            layout,
                            #[cfg(feature = "benchmark-stages")]
                            stage_layout,
                        )?
                    } else {
                        Value::Null
                    };
                    (
                        product.verification_output(verify_layout)?,
                        evidence,
                        adaptation,
                    )
                }
                Err(message) => (json!({"render_error": message}), Value::Null, None),
            };
            if verify_layout {
                layout_evidence.push(evidence);
            }
            if self.fit_width.is_some() {
                layout_adaptation.push(match adaptation {
                    Some(adaptation) => json!(adaptation),
                    None => output
                        .get("layout_adaptation")
                        .cloned()
                        .unwrap_or(Value::Null),
                });
            }
            outputs.push(output);
            Ok::<_, String>(())
        };
        if matches!(self.operation, Operation::PrepareRetained) {
            // Match the observed retention policy before consuming the artifacts for verification.
            let retained: Vec<_> = products.collect();
            retained.into_iter().try_for_each(&mut verify)?;
        } else {
            products.try_for_each(&mut verify)?;
        }
        let mut response = json!({"outputs": outputs});
        if verify_layout {
            response["layout_evidence"] = Value::Array(layout_evidence);
        }
        if self.fit_width.is_some() {
            response["layout_adaptation"] = Value::Array(layout_adaptation);
        }
        Ok(response)
    }

    fn svg_witness(
        &self,
        input: &Request,
        theme: Option<&ThemeSelection>,
        svg: &str,
    ) -> Result<LayoutObservation, String> {
        let request = RenderRequest::svg(
            &input.source,
            OperationControl::new(),
            self.svg_request(input, theme),
        );
        let RenderOutput::Svg(Some(witness)) =
            self.renderer.render(request).map_err(|e| e.to_string())?
        else {
            return Err("missing completed SVG layout evidence".into());
        };
        if witness.svg() != svg {
            return Err(format!(
                "{}: SVG differs from its layout witness",
                input.diagram_id
            ));
        }
        Ok(LayoutObservation::new(
            witness.evidence(),
            witness.layout_adaptation(),
        ))
    }

    fn layout_plan(
        &self,
        input: &Request,
        theme: Option<&ThemeSelection>,
    ) -> Result<RenderCapabilityPlan, String> {
        let request = RenderRequest::svg_plan(
            &input.source,
            OperationControl::new(),
            self.svg_request(input, theme),
        );
        let RenderOutput::SvgPlan(Some(plan)) =
            self.renderer.render(request).map_err(|e| e.to_string())?
        else {
            return Err("missing layout capability plan".into());
        };
        if !plan.is_ready() {
            return Err("render succeeded with an unavailable planned capability".into());
        }
        Ok(plan)
    }

    fn layout_evidence(
        &self,
        input: &Request,
        theme: Option<&ThemeSelection>,
        layout: Option<LayoutObservation>,
        #[cfg(feature = "benchmark-stages")] stage_layout: Option<Option<&str>>,
    ) -> Result<Value, String> {
        let (family, required, work_units) = if let Some(layout) = layout {
            (layout.family, layout.required, Some(layout.work_units))
        } else {
            // The layout writer and DrawList return no render evidence. Query their capability plan.
            let plan = self.layout_plan(input, theme)?;
            (
                plan.family_id(),
                plan.required_capabilities().to_vec(),
                None,
            )
        };
        let mut receipt = json!({
            "diagram_id": input.diagram_id, "family": family.as_str(),
            "source_sha256": hex_lower(&Sha256::digest(input.source.as_bytes())),
            "required_capabilities": required.iter().map(|c| c.id()).collect::<Vec<_>>(),
        });
        if let Some(work_units) = work_units {
            receipt["layout_work_units"] = json!(work_units);
        }
        #[cfg(feature = "benchmark-stages")]
        if let Some(requested) = stage_layout {
            // Layout capabilities alone cannot tell family-native, Swimlane, and TidyTree apart.
            let plan = self.layout_plan(input, theme)?;
            if plan.family_id() != family || plan.required_capabilities() != required.as_slice() {
                return Err(format!(
                    "{}: stage plan differs from its SVG witness",
                    input.diagram_id
                ));
            }
            let (backend, fixed) = plan.benchmark_layout_witness(requested);
            receipt["backend"] = json!(backend);
            receipt["fixed_backend"] = json!(fixed);
        }
        Ok(receipt)
    }

    fn measure_returned_svg(&self) -> Result<Value, String> {
        let [input] = self.inputs else {
            return Err("returned-SVG timing requires exactly one request".into());
        };
        let cold_start = matches!(self.theme, Some(Theme::ColdCompile(_))).then(Instant::now);
        let theme = self.batch_theme()?;
        let mut request = self.svg_request(input, theme.as_ref());
        if self.frame_mode != ShoalFrameMode::None {
            request.layout = request.layout.with_shoal_frame_capture(true);
        }
        let source = &input.source;
        let control = OperationControl::new();
        let start = || cold_start.unwrap_or_else(Instant::now);
        let (elapsed, svg) = match self.operation {
            Operation::Svg | Operation::NativeCompact => {
                let request = RenderRequest::svg(source, control, request);
                let start = start();
                let output = black_box(self.renderer.render(request));
                let elapsed = start.elapsed();
                let RenderOutput::Svg(Some(output)) = output.map_err(|e| e.to_string())? else {
                    return Err("render returned no SVG".into());
                };
                if self.frame_mode != ShoalFrameMode::None && output.shoal_layout_frame().is_none()
                {
                    return Err("no Shoal layout frame was captured".into());
                }
                (elapsed, output.into_parts().0)
            }
            Operation::SvgData | Operation::StaticSvg | Operation::ResvgSvg => {
                let request = RenderRequest::svg(source, control, request);
                let start = start();
                let output = black_box(self.renderer.render_svg_data(request));
                let elapsed = start.elapsed();
                (
                    elapsed,
                    output
                        .map_err(|e| e.to_string())?
                        .ok_or("render returned no SVG")?,
                )
            }
            #[cfg(feature = "outlined-svg")]
            Operation::OutlinedSvg => {
                let request = OutlinedSvgRequest::default().with_svg(request);
                let start = start();
                let output = black_box(
                    self.renderer
                        .render_outlined_svg_with(source, request, control),
                );
                let elapsed = start.elapsed();
                (elapsed, output.map_err(|e| e.to_string())?.into_svg())
            }
            _ => return Err("returned-SVG timing requires an SVG operation".into()),
        };
        Ok(json!({"metrics": {"elapsed_ns": elapsed.as_nanos() as u64}, "outputs": [svg]}))
    }
}

pub(super) fn run(
    metric: &str,
    measure: impl FnOnce(&mut Trial<'_>) -> Result<Value, String>,
) -> Result<(), String> {
    let job = serde_json::from_reader(io::stdin().lock()).map_err(|e| e.to_string())?;
    let renderer = Renderer::new().with_parse_options(ParseOptions::strict());
    let mut row = match job {
        Job::Measure {
            metric: requested,
            operation,
            requests,
            warmups,
            mut site,
            resource_profile,
            fit_width,
            native_theme,
            theme_compile_mode,
            shoal_frame_mode,
            verify_only,
            verify_layout,
            lock_site_layout,
            return_measured_svg,
        } => {
            if requested != metric || requests.is_empty() {
                return Err("wrong runner or empty workload".into());
            }
            operation.check_features()?;
            if fit_width.is_some_and(|width| !width.is_finite() || width <= 0.0) {
                return Err("fit_width must be positive and finite".into());
            }
            if (fit_width.is_some() || native_theme.is_some())
                && matches!(
                    operation,
                    Operation::PrepareDrop | Operation::PrepareRetained
                )
            {
                return Err(
                    "fit width and native themes require a layout or drawing operation".into(),
                );
            }
            let compile_mode = theme_compile_mode.unwrap_or_default();
            if matches!(compile_mode, ThemeCompileMode::ColdCompile) && native_theme.is_none() {
                return Err("cold-compile requires native_theme".into());
            }
            let theme = native_theme
                .as_deref()
                .map(|name| {
                    let recipe = ThemeRecipe::named(name)?;
                    match compile_mode {
                        ThemeCompileMode::Precompiled => recipe.compile().map(Theme::Precompiled),
                        ThemeCompileMode::ColdCompile => Ok(Theme::ColdCompile(recipe)),
                    }
                })
                .transpose()?;
            let frame_mode = shoal_frame_mode.unwrap_or_default();
            if frame_mode != ShoalFrameMode::None {
                if !cfg!(feature = "layout-shoal") {
                    return Err("Shoal frame replay requires the layout-shoal feature".into());
                }
                if !matches!(operation, Operation::Svg | Operation::NativeCompact) {
                    return Err(
                        "Shoal frame replay requires the svg or native-compact operation".into(),
                    );
                }
            }
            if return_measured_svg && (metric != "clock" || verify_only) {
                return Err("returned-SVG timing requires a clock measurement".into());
            }
            if lock_site_layout {
                if metric != "clock"
                    || !verify_only
                    || !verify_layout
                    || !matches!(operation, Operation::Svg)
                {
                    return Err("locking the site layout requires untimed SVG verification".into());
                }
                let site = site
                    .as_mut()
                    .and_then(Value::as_object_mut)
                    .filter(|site| site.get("layout").and_then(Value::as_str).is_some())
                    .ok_or("locking the site layout requires a site layout name")?;
                let secure = site
                    .entry("secure")
                    .or_insert_with(|| merman::default_site_config().as_value()["secure"].clone());
                let keys = secure
                    .as_array_mut()
                    .ok_or("site secure keys must be an array")?;
                keys.push(json!("layout"));
            }
            #[cfg(feature = "benchmark-stages")]
            let stage_layout = (verify_only
                && verify_layout
                && matches!(metric, "stages" | "stage-memory"))
            .then(|| {
                site.as_ref()
                    .and_then(|site| site["layout"].as_str())
                    .map(str::to_owned)
            });
            let renderer = match site {
                Some(site) => renderer.with_presentation_engine(
                    MermaidEngine::new()
                        .with_exact_site_config(Some(SourcePresentationConfig::from_value(site))),
                ),
                None => renderer,
            };
            let resources = resource_profile
                .as_deref()
                .map(str::parse::<RenderResourceProfile>)
                .transpose()?
                .map(RenderResourcePolicy::for_profile);
            let renderer = match resources {
                Some(policy) => renderer.with_resource_policy(*policy.input_policy()),
                None => renderer,
            };
            let retained = if matches!(operation, Operation::PrepareRetained) {
                Vec::with_capacity(requests.len())
            } else {
                Vec::new()
            };
            let mut trial = Trial {
                renderer,
                operation,
                resources,
                fit_width,
                theme,
                frame_mode,
                inputs: &requests,
                retained,
                sizes: Vec::with_capacity(requests.len()),
            };
            let mut response = if verify_only {
                for _ in 0..warmups {
                    trial.verify(
                        false,
                        #[cfg(feature = "benchmark-stages")]
                        None,
                    )?;
                }
                let mut verified = trial.verify(
                    verify_layout,
                    #[cfg(feature = "benchmark-stages")]
                    stage_layout.as_ref().map(Option::as_deref),
                )?;
                if lock_site_layout {
                    verified["site_layout_locked"] = json!(true);
                }
                verified
            } else {
                for _ in 0..warmups {
                    trial.batch()?;
                    trial.release();
                }
                if return_measured_svg {
                    trial.measure_returned_svg()?
                } else {
                    let metrics = measure(&mut trial)?;
                    json!({"metrics": metrics, "sizes": trial.sizes})
                }
            };
            if let Some(policy) = resources {
                response["resource_profile"] = json!(policy.profile().id());
            }
            if let Some(width) = fit_width {
                response["fit_width"] = json!(width);
            }
            if native_theme.is_some() || theme_compile_mode.is_some() {
                response["theme_compile_mode"] = json!(compile_mode);
            }
            if let Some(theme) = native_theme {
                response["native_theme"] = json!(theme);
            }
            if let Some(mode) = shoal_frame_mode {
                response["shoal_frame_mode"] = json!(mode);
            }
            response
        }
        Job::Topology {
            source,
            nodes,
            edges,
        } => topology::observe(&renderer, &source, nodes, edges)?,
    };
    // Historical builds can have the same package version and different measurement code.
    let mut harness = Sha256::new();
    for file in [
        include_bytes!("mod.rs").as_slice(),
        include_bytes!("topology.rs"),
        include_bytes!("../workloads.rs"),
        include_bytes!("../memory.rs"),
        include_bytes!("../memory/mod.rs"),
        include_bytes!("../memory/workload.rs"),
        include_bytes!("../memory/stages.rs"),
        include_bytes!("../native_memory/allocator.rs"),
    ] {
        harness.update((file.len() as u64).to_le_bytes());
        harness.update(file);
    }
    row["harness_sha256"] = json!(hex_lower(&harness.finalize()));
    println!("{row}");
    Ok(())
}
