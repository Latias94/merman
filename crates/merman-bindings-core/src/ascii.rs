use crate::common::{
    BindingError, BindingResourceLimitCause, BindingStatus, binding_ascii_resource_policy,
    binding_compatibility_policy, binding_diagnostic_details, binding_input_resource_policy,
    binding_site_config, no_diagram_error, runtime_policy_error, source_text,
};

pub fn render_ascii(source: &[u8], options_json: &[u8]) -> Result<Vec<u8>, BindingError> {
    crate::execute_once_data("ascii", source, None, options_json)
}

#[derive(Clone)]
pub(crate) struct CachedAsciiEngine {
    renderer: merman::Renderer,
    request: merman::AsciiRequest,
    theme: Option<merman::theme::ThemeSelection>,
    resource_profile: merman::model::resources::ResourceProfile,
}

#[derive(Clone)]
pub(crate) struct AsciiOperationConfig {
    runtime_policy: merman::model::runtime::RuntimePolicy,
    compatibility_policy: merman::CompatibilityPolicy,
    parse_options: merman::ParseOptions,
    render_options: merman::ascii::AsciiRenderOptions,
    viewport: merman::ascii::AsciiViewportPolicy,
    ascii_resources: merman::ascii::AsciiResourcePolicy,
    resources: merman::model::resources::InputResourcePolicy,
    site_config: Option<merman::MermaidConfig>,
    theme: Option<merman::theme::ThemeSelection>,
}

impl CachedAsciiEngine {
    pub(crate) fn render_ascii_output(
        &self,
        source: &[u8],
        control: merman::OperationControl,
        include_metadata: bool,
    ) -> Result<(merman::ascii::AsciiOutput, Option<serde_json::Value>), BindingError> {
        let source = source_text(source)?;
        let mut request = merman::RenderRequest::ascii(source, control, self.request.clone());
        if let Some(theme) = &self.theme {
            request = request.with_native_theme(theme.clone());
        }
        let (output, theme_outcome) = self
            .renderer
            .render_ascii_with_theme_outcome(request)
            .map_err(|error| classify_render_error(error, self.resource_profile))?;
        let theme_outcome = if include_metadata {
            theme_outcome
                .map(|outcome| {
                    serde_json::to_value(outcome).map_err(|error| {
                        BindingError::internal(format!(
                            "failed to serialize ASCII theme outcome: {error}"
                        ))
                    })
                })
                .transpose()?
        } else {
            None
        };
        Ok((output, theme_outcome))
    }
}

impl AsciiOperationConfig {
    pub(crate) fn compile(
        options: &crate::common::BindingOptions,
        runtime_policy: merman::model::runtime::RuntimePolicy,
    ) -> Result<Self, BindingError> {
        let compatibility_policy = binding_compatibility_policy(options)?;
        let parse_options = if options
            .parse
            .as_ref()
            .and_then(|parse| parse.suppress_errors)
            .unwrap_or(false)
        {
            merman::ParseOptions::lenient()
        } else {
            merman::ParseOptions::strict()
        };
        let render_options = ascii_options_from_json(options)?;
        let viewport = ascii_viewport_from_json(options)?;
        let ascii_resources = binding_ascii_resource_policy(options.analysis.resources.as_ref())?;
        let resources = binding_input_resource_policy(options.analysis.resources.as_ref())?;
        let site_config = binding_site_config(options)?;
        let theme = if render_options.color_mode == merman::ascii::AsciiColorMode::Plain
            || render_options.has_explicit_color_theme()
        {
            None
        } else {
            options.theme.clone()
        };
        Ok(Self {
            runtime_policy,
            compatibility_policy,
            parse_options,
            render_options,
            viewport,
            ascii_resources,
            resources,
            site_config,
            theme,
        })
    }

    pub(crate) fn materialize(self) -> CachedAsciiEngine {
        let resource_profile = self.resources.profile();
        let request = merman::AsciiRequest {
            options: self.render_options,
            resources: self.ascii_resources,
            viewport: self.viewport,
            native_theme: None,
        };
        let mut parser = merman::SemanticParser::new()
            .with_compatibility_policy(self.compatibility_policy)
            .with_runtime_policy(self.runtime_policy);
        if let Some(site_config) = self.site_config {
            parser = parser.with_site_config(site_config);
        }
        let renderer = merman::Renderer::new()
            .with_semantic_parser(parser)
            .with_parse_options(self.parse_options)
            .with_resource_policy(self.resources);
        CachedAsciiEngine {
            renderer,
            request,
            theme: self.theme,
            resource_profile,
        }
    }
}

fn ascii_viewport_from_json(
    options: &crate::common::BindingOptions,
) -> Result<merman::ascii::AsciiViewportPolicy, BindingError> {
    let Some(ascii) = options.ascii.as_ref() else {
        return Ok(merman::ascii::AsciiViewportPolicy::default());
    };
    let overflow = match ascii.overflow.as_deref() {
        None => merman::ascii::OverflowPolicy::Allow,
        Some(value) => parse_ascii_enum(value, "ascii.overflow")?,
    };
    let trim = if ascii.trim_trailing_spaces.unwrap_or(false) {
        merman::ascii::AsciiTrimPolicy::TrimTrailingSpaces
    } else {
        merman::ascii::AsciiTrimPolicy::Preserve
    };
    let mut viewport = merman::ascii::AsciiViewportPolicy::default()
        .overflow(overflow)
        .trim(trim);
    if let Some(max_width) = ascii.max_width {
        if (max_width as u128) > u128::from(crate::RUNTIME_CATALOG_MAX_SAFE_INTEGER) {
            return Err(invalid_ascii_option(
                "ascii.max_width",
                "must not exceed the portable JSON integer limit",
            ));
        }
        viewport = viewport.max_width(max_width);
    }
    viewport.validate().map_err(|error| {
        BindingError::new(
            BindingStatus::InvalidArgument,
            format!("invalid ascii viewport: {error}"),
        )
    })?;
    Ok(viewport)
}

fn ascii_options_from_json(
    options: &crate::common::BindingOptions,
) -> Result<merman::ascii::AsciiRenderOptions, BindingError> {
    let Some(ascii) = options.ascii.as_ref() else {
        return Ok(merman::ascii::AsciiRenderOptions::unicode());
    };

    let mut render_options = merman::ascii::AsciiRenderOptions::unicode();
    if let Some(profile) = ascii.layout_profile.as_deref() {
        render_options.layout_profile = parse_ascii_enum(profile, "ascii.layout_profile")?;
    }
    if let Some(presentation) = ascii.graph_presentation.as_deref() {
        render_options.graph_presentation =
            parse_ascii_enum(presentation, "ascii.graph_presentation")?;
    }
    if let Some(space) = ascii.graph_routing_space.as_deref() {
        render_options.graph_routing_space = parse_ascii_enum(space, "ascii.graph_routing_space")?;
    }
    if let Some(charset) = ascii.charset.as_deref() {
        render_options.charset = parse_ascii_enum(charset, "ascii.charset")?;
    }
    if let Some(profile) = ascii.width_profile.as_deref() {
        render_options.terminal_width_profile = parse_ascii_enum(profile, "ascii.width_profile")?;
    }
    if let Some(direction) = ascii.default_direction.as_deref() {
        render_options.default_direction = parse_ascii_enum(direction, "ascii.default_direction")?;
    }
    if let Some(color_mode) = ascii.color_mode.as_deref() {
        render_options.color_mode = parse_ascii_enum(color_mode, "ascii.color_mode")?;
    }
    if let Some(theme) = ascii_theme(ascii)? {
        render_options = render_options.with_color_theme(theme);
    }
    if let Some(padding) = ascii.box_border_padding {
        render_options = render_options.with_node_padding(padding);
    }
    if let Some(padding) = ascii.node_padding_x {
        render_options = render_options.with_node_padding_x(padding);
    }
    if let Some(padding) = ascii.node_padding_y {
        render_options = render_options.with_node_padding_y(padding);
    }
    if let Some(padding) = ascii.graph_padding_x {
        render_options = render_options.with_graph_padding_x(padding);
    }
    if let Some(padding) = ascii.graph_padding_y {
        render_options = render_options.with_graph_padding_y(padding);
    }
    if let Some(width) = ascii.flowchart_node_label_wrap_width {
        render_options = render_options.with_flowchart_node_label_wrap_width(width);
    }
    if let Some(spacing) = ascii.sequence_participant_spacing {
        render_options = render_options.with_sequence_participant_spacing(spacing);
    }
    if let Some(spacing) = ascii.sequence_message_spacing {
        render_options.sequence_message_spacing = spacing;
    }
    if let Some(width) = ascii.sequence_self_message_width {
        render_options.sequence_self_message_width = width;
    }
    if let Some(sequence_mirror_actors) = ascii.sequence_mirror_actors {
        render_options.sequence_mirror_actors = sequence_mirror_actors;
    }
    if let Some(height) = ascii.xychart_vertical_plot_height {
        render_options.xychart_vertical_plot_height = height;
    }
    if let Some(width) = ascii.xychart_category_band_width {
        render_options.xychart_category_band_width = width;
    }
    if let Some(width) = ascii.xychart_horizontal_plot_width {
        render_options.xychart_horizontal_plot_width = width;
    }
    if let Some(relation_summary_diagnostics) = ascii.relation_summary_diagnostics {
        render_options.relation_summary_diagnostics = relation_summary_diagnostics;
    }
    render_options.validate().map_err(|err| {
        BindingError::new(
            BindingStatus::InvalidArgument,
            format!("invalid ascii options: {err}"),
        )
    })?;
    Ok(render_options)
}

fn ascii_theme(
    ascii: &crate::common::AsciiOptionsJson,
) -> Result<Option<merman::ascii::AsciiColorTheme>, BindingError> {
    let Some(theme) = ascii.theme.as_ref() else {
        return Ok(None);
    };

    let foreground = required_ascii_color(theme.foreground.as_deref(), "ascii.theme.foreground")?;
    let background = required_ascii_color(theme.background.as_deref(), "ascii.theme.background")?;
    let mut palette = merman::ascii::AsciiTerminalPalette::new(foreground, background);

    if let Some(line) = optional_ascii_color(theme.line.as_deref(), "ascii.theme.line")? {
        palette = palette.with_line(line);
    }
    if let Some(accent) = optional_ascii_color(theme.accent.as_deref(), "ascii.theme.accent")? {
        palette = palette.with_accent(accent);
    }
    if let Some(muted) = optional_ascii_color(theme.muted.as_deref(), "ascii.theme.muted")? {
        palette = palette.with_muted(muted);
    }
    if let Some(surface) = optional_ascii_color(theme.surface.as_deref(), "ascii.theme.surface")? {
        palette = palette.with_surface(surface);
    }
    if let Some(border) = optional_ascii_color(theme.border.as_deref(), "ascii.theme.border")? {
        palette = palette.with_border(border);
    }

    Ok(Some(merman::ascii::AsciiColorTheme::from_terminal_palette(
        palette,
    )))
}

fn required_ascii_color(
    value: Option<&str>,
    field: &'static str,
) -> Result<merman::ascii::AsciiRgb, BindingError> {
    let Some(value) = value else {
        return Err(invalid_ascii_option(
            field,
            "is required when ascii.theme is provided",
        ));
    };
    optional_ascii_color(Some(value), field)?.ok_or_else(|| {
        invalid_ascii_option(
            field,
            "must be an opaque CSS color representable in terminal output",
        )
    })
}

fn optional_ascii_color(
    value: Option<&str>,
    field: &'static str,
) -> Result<Option<merman::ascii::AsciiRgb>, BindingError> {
    let Some(value) = value else {
        return Ok(None);
    };
    merman::ascii::AsciiRgb::parse_css(value)
        .map(Some)
        .ok_or_else(|| {
            invalid_ascii_option(
                field,
                "must be an opaque CSS color representable in terminal output",
            )
        })
}

fn parse_ascii_enum<T>(value: &str, field: &'static str) -> Result<T, BindingError>
where
    T: std::str::FromStr<Err = merman::ascii::AsciiOptionParseError>,
{
    value
        .parse::<T>()
        .map_err(|err| invalid_ascii_option(field, err.expected()))
}

fn invalid_ascii_option(field: &'static str, message: &'static str) -> BindingError {
    BindingError::new(BindingStatus::InvalidArgument, format!("{field} {message}"))
}

fn classify_render_error(
    err: merman::RenderError,
    resource_profile: merman::model::resources::ResourceProfile,
) -> BindingError {
    match err {
        merman::RenderError::NoDiagram => no_diagram_error(),
        merman::RenderError::Cancelled(err) => BindingError::cancelled(err),
        merman::RenderError::RuntimePolicy(err) => runtime_policy_error(err),
        merman::RenderError::Parse(err) => crate::common::parse_error(err),
        merman::RenderError::Theme(err) => crate::native_theme::compile_error("theme", err),
        merman::RenderError::ResourceLimitExceeded(err) => BindingError::resource_limit_with_cause(
            match err.cause {
                merman::render::ResourceLimitCause::Ceiling => BindingResourceLimitCause::Ceiling,
                merman::render::ResourceLimitCause::ArithmeticOverflow => {
                    BindingResourceLimitCause::ArithmeticOverflow
                }
            },
            err.phase,
            err.id,
            err.actual,
            err.maximum,
            resource_profile.id(),
            merman::normalize_terminal_diagnostic(&err.to_string()),
        ),
        merman::RenderError::Ascii(err) => {
            let status = match &err {
                merman::ascii::AsciiError::InvalidOption { .. } => BindingStatus::InvalidArgument,
                merman::ascii::AsciiError::UnsupportedDiagram { .. }
                | merman::ascii::AsciiError::UnsupportedFeature { .. } => {
                    BindingStatus::UnsupportedOperation
                }
                merman::ascii::AsciiError::RoutingSearchExhausted { .. }
                | merman::ascii::AsciiError::PortCapacityExceeded { .. } => {
                    BindingStatus::RenderError
                }
                _ => BindingStatus::RenderError,
            };
            let error = merman::ascii::AsciiDiagnostic::from(err);
            let safe_message = error.terminal_safe_message();
            let diagnostic = error
                .terminal_diagnostic_details()
                .map(binding_diagnostic_details);
            match diagnostic {
                Some(diagnostic) => {
                    BindingError::new(status, safe_message).with_diagnostic_details(diagnostic)
                }
                None => BindingError::new(status, safe_message),
            }
        }
        merman::RenderError::UnsupportedTarget(target) => BindingError::internal(format!(
            "renderer returned unsupported target `{target}` for an admitted ASCII operation"
        )),
        _ => BindingError::internal("unknown canonical ASCII renderer failure"),
    }
}

#[cfg(test)]
mod tests;
