use std::collections::BTreeMap;

use merman::model::resources::ResourceProfile;

#[cfg(all(
    not(feature = "export-resource-metadata"),
    any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    )
))]
use merman::svg::export::ExportResourceLimitDescriptor;
#[cfg(feature = "export-resource-metadata")]
use merman_export::resource_metadata::{ExportResourceLimitDescriptor, ExportResourceLimits};

pub const BINDING_OPTIONS_JSON_MAX_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const BINDING_OPTIONS_JSON_LIMIT_ID: &str = "max_options_json_bytes";

const BINDING_OPTIONS_JSON_LIMIT_DESCRIPTOR: BindingResourceLimitDescriptor =
    BindingResourceLimitDescriptor {
        stable_id: BINDING_OPTIONS_JSON_LIMIT_ID,
        phase: "options-json-preflight",
        description: "Non-overridable encoded options document cap before JSON materialization",
        overridable: false,
        hard_cap: true,
        minimum_value: 1,
    };

/// One resource limit exposed by the capabilities compiled into this binding artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct BindingResourceLimitDescriptor {
    pub stable_id: &'static str,
    pub phase: &'static str,
    pub description: &'static str,
    pub overridable: bool,
    pub hard_cap: bool,
    pub minimum_value: usize,
}

#[cfg(any(
    feature = "export-resource-metadata",
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
impl From<ExportResourceLimitDescriptor> for BindingResourceLimitDescriptor {
    fn from(descriptor: ExportResourceLimitDescriptor) -> Self {
        Self {
            stable_id: descriptor.stable_id,
            phase: descriptor.phase,
            description: descriptor.description,
            overridable: descriptor.overridable,
            hard_cap: descriptor.hard_cap,
            minimum_value: descriptor.minimum_value,
        }
    }
}

/// One shared resource profile projected across every compiled resource owner.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct BindingResourceProfileDescriptor {
    pub id: &'static str,
    pub purpose: &'static str,
    pub trust_assumption: &'static str,
    pub recommended_binding_default: bool,
    pub limits: BTreeMap<&'static str, Option<usize>>,
}

/// Complete resource contract for one concrete binding feature closure.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct BindingResourceContract {
    pub general_binding_default_profile: &'static str,
    pub cli_default_profile: &'static str,
    pub limits: Vec<BindingResourceLimitDescriptor>,
    pub profiles: Vec<BindingResourceProfileDescriptor>,
}

/// Composes resource descriptors without redefining limits owned by lower-level crates.
pub fn binding_resource_contract() -> BindingResourceContract {
    compose_resource_contract(binding_resource_limit_descriptors(), resource_profile_value)
}

/// Projects every export descriptor for host-language generators without compiling codecs.
#[cfg(feature = "export-resource-metadata")]
pub fn binding_resource_contract_with_export_metadata() -> BindingResourceContract {
    let exports = ExportResourceLimits::ALL;
    let mut limits = non_export_resource_limit_descriptors();
    limits.extend(
        exports
            .descriptors()
            .into_iter()
            .map(BindingResourceLimitDescriptor::from),
    );
    compose_resource_contract(limits, |profile, stable_id| {
        resource_profile_value(profile, stable_id)
            .or_else(|| exports.profile_value(profile, stable_id))
    })
}

fn compose_resource_contract(
    limits: Vec<BindingResourceLimitDescriptor>,
    profile_value: impl Fn(ResourceProfile, &str) -> Option<Option<usize>>,
) -> BindingResourceContract {
    let profiles = merman::model::resources::RESOURCE_PROFILE_DESCRIPTORS
        .iter()
        .map(|profile| BindingResourceProfileDescriptor {
            id: profile.id,
            purpose: profile.purpose,
            trust_assumption: profile.trust_assumption,
            recommended_binding_default: profile.recommended_binding_default,
            limits: limits
                .iter()
                .map(|limit| {
                    (
                        limit.stable_id,
                        profile_value(profile.profile, limit.stable_id)
                            .expect("resource descriptors must have profile values"),
                    )
                })
                .collect(),
        })
        .collect();

    BindingResourceContract {
        general_binding_default_profile:
            merman::model::resources::GENERAL_BINDING_DEFAULT_RESOURCE_PROFILE.id(),
        cli_default_profile: merman::model::resources::CLI_DEFAULT_RESOURCE_PROFILE.id(),
        limits,
        profiles,
    }
}

fn binding_resource_limit_descriptors() -> Vec<BindingResourceLimitDescriptor> {
    #[allow(unused_mut)]
    let mut limits = non_export_resource_limit_descriptors();
    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    ))]
    limits.extend(
        merman::svg::export::export_resource_limit_descriptors()
            .into_iter()
            .map(BindingResourceLimitDescriptor::from),
    );
    limits
}

fn non_export_resource_limit_descriptors() -> Vec<BindingResourceLimitDescriptor> {
    let mut limits = merman::model::resources::INPUT_RESOURCE_LIMIT_DESCRIPTORS
        .iter()
        .map(|descriptor| BindingResourceLimitDescriptor {
            stable_id: descriptor.stable_id,
            phase: descriptor.phase.as_str(),
            description: descriptor.description,
            overridable: descriptor.overridable,
            hard_cap: false,
            minimum_value: descriptor.minimum_value,
        })
        .collect::<Vec<_>>();
    limits.push(BINDING_OPTIONS_JSON_LIMIT_DESCRIPTOR);

    #[cfg(feature = "svg-slim")]
    limits.extend(
        merman::svg::resource_limit_descriptors()
            .iter()
            .filter(|descriptor| matches!(descriptor.id, merman::svg::ResourceLimitId::Render(_)))
            .map(|descriptor| BindingResourceLimitDescriptor {
                stable_id: descriptor.stable_id,
                phase: descriptor.phase.as_str(),
                description: descriptor.description,
                overridable: descriptor.overridable,
                hard_cap: descriptor.hard_cap,
                minimum_value: descriptor.minimum_value,
            }),
    );

    #[cfg(feature = "analysis")]
    limits.extend(
        merman_analysis::ANALYSIS_RESOURCE_LIMIT_DESCRIPTORS
            .iter()
            .map(|descriptor| BindingResourceLimitDescriptor {
                stable_id: descriptor.stable_id,
                phase: descriptor.phase,
                description: descriptor.description,
                overridable: descriptor.overridable,
                hard_cap: false,
                minimum_value: descriptor.minimum_value,
            }),
    );

    #[cfg(feature = "ascii")]
    limits.extend(
        merman::ascii::ASCII_RESOURCE_LIMIT_DESCRIPTORS
            .iter()
            .map(|descriptor| BindingResourceLimitDescriptor {
                stable_id: descriptor.stable_id,
                phase: descriptor.phase.as_str(),
                description: descriptor.description,
                overridable: descriptor.overridable,
                hard_cap: false,
                minimum_value: descriptor.minimum_value,
            }),
    );

    limits
}

pub(crate) fn resource_limit_descriptor(stable_id: &str) -> Option<BindingResourceLimitDescriptor> {
    binding_resource_limit_descriptors()
        .into_iter()
        .find(|descriptor| descriptor.stable_id == stable_id)
}

pub(crate) fn resource_profile_value(
    profile: merman::model::resources::ResourceProfile,
    stable_id: &str,
) -> Option<Option<usize>> {
    if stable_id == BINDING_OPTIONS_JSON_LIMIT_ID {
        return Some(Some(BINDING_OPTIONS_JSON_MAX_BYTES));
    }

    if let Some(id) = merman::model::resources::InputResourceLimitId::from_stable_id(stable_id) {
        return Some(merman::model::resources::InputResourcePolicy::for_profile(profile).value(id));
    }

    #[cfg(feature = "svg-slim")]
    if let Some(id @ merman::svg::ResourceLimitId::Render(_)) =
        merman::svg::ResourceLimitId::from_stable_id(stable_id)
    {
        return Some(merman::svg::RenderResourcePolicy::for_profile(profile).value(id));
    }

    #[cfg(feature = "analysis")]
    if stable_id == merman_analysis::MAX_DOCUMENT_DIAGRAMS_RESOURCE_LIMIT_ID {
        return Some(merman_analysis::analysis_resource_profile_value(
            profile, stable_id,
        ));
    }

    #[cfg(feature = "ascii")]
    if merman::ascii::AsciiResourceLimitId::from_stable_id(stable_id).is_some() {
        return Some(merman::ascii::ascii_resource_profile_value(
            profile, stable_id,
        ));
    }

    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    ))]
    if let Some(value) = merman::svg::export::export_resource_profile_value(profile, stable_id) {
        return Some(value);
    }

    None
}

pub(crate) fn resource_profile_value_for_target(
    profile: merman::model::resources::ResourceProfile,
    stable_id: &str,
    target: crate::TargetKey,
) -> Option<Option<usize>> {
    let value = resource_profile_value(profile, stable_id)?;

    #[cfg(feature = "svg-slim")]
    if matches!(target, crate::TargetKey::Web)
        && stable_id == merman::svg::SVG_BACKEND_TREE_DEPTH_HARD_CAP_ID
    {
        return Some(Some(merman::svg::WASM_RESVG_TREE_DEPTH_HARD_CAP));
    }

    #[cfg(not(feature = "svg-slim"))]
    let _ = target;

    Some(value)
}

#[allow(dead_code)]
pub(crate) enum BindingResourceOwner {
    Artifact,
    Capability(&'static str),
    Outputs(&'static [&'static str]),
}

pub(crate) fn resource_limit_owner(stable_id: &str) -> BindingResourceOwner {
    if stable_id == BINDING_OPTIONS_JSON_LIMIT_ID {
        return BindingResourceOwner::Artifact;
    }

    if merman::model::resources::InputResourceLimitId::from_stable_id(stable_id).is_some() {
        return BindingResourceOwner::Artifact;
    }

    #[cfg(feature = "analysis")]
    if stable_id == merman_analysis::MAX_DOCUMENT_DIAGRAMS_RESOURCE_LIMIT_ID {
        return BindingResourceOwner::Capability("analysis");
    }

    #[cfg(feature = "ascii")]
    if merman::ascii::AsciiResourceLimitId::from_stable_id(stable_id).is_some() {
        return BindingResourceOwner::Capability("ascii");
    }

    #[cfg(feature = "svg-slim")]
    if matches!(
        merman::svg::ResourceLimitId::from_stable_id(stable_id),
        Some(merman::svg::ResourceLimitId::Render(_))
    ) {
        return BindingResourceOwner::Capability("svg");
    }

    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    ))]
    if let Some(output_ids) = merman::svg::export::export_resource_limit_output_ids(stable_id) {
        return BindingResourceOwner::Outputs(output_ids);
    }

    unreachable!("compiled resource descriptor `{stable_id}` must have an owner")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BindingResourceScope {
    AnalysisDiagram,
    DocumentAnalysis,
    Model,
    ThemeAuthoring,
    Ascii,
    Layout,
    DrawList,
    EdgeGeometry,
    Svg,
    SvgPlan,
    OutlinedSvg,
    Png,
    Jpeg,
    Pdf,
}

impl BindingResourceScope {
    pub(crate) fn accepts(self, stable_id: &str) -> bool {
        let input = merman::model::resources::InputResourceLimitId::from_stable_id(stable_id);
        let analysis_document = is_analysis_document_limit(stable_id);
        let ascii = is_ascii_limit(stable_id);
        let render = is_render_limit(stable_id)
            && !matches!(
                stable_id,
                "max_geometry_json_bytes" | "max_layout_json_bytes"
            );
        let export_outputs = export_limit_output_ids(stable_id);

        match self {
            Self::AnalysisDiagram => {
                input == Some(merman::model::resources::InputResourceLimitId::MaxSourceBytes)
            }
            Self::DocumentAnalysis => {
                analysis_document
                    || input == Some(merman::model::resources::InputResourceLimitId::MaxSourceBytes)
            }
            Self::Model => input.is_some(),
            Self::ThemeAuthoring => false,
            Self::Ascii => input.is_some() || ascii,
            Self::Layout => {
                input.is_some()
                    || matches!(stable_id, "max_layout_work_units" | "max_layout_json_bytes")
            }
            Self::DrawList => {
                input.is_some()
                    || matches!(
                        stable_id,
                        "max_layout_work_units"
                            | "max_prepared_text_retained_bytes"
                            | "max_layout_json_bytes"
                            | "max_svg_elements"
                    )
            }
            Self::EdgeGeometry => {
                input.is_some()
                    || matches!(
                        stable_id,
                        "max_layout_work_units"
                            | "max_prepared_text_retained_bytes"
                            | "max_geometry_json_bytes"
                    )
            }
            Self::Svg | Self::SvgPlan => input.is_some() || render,
            Self::OutlinedSvg => {
                input.is_some()
                    || render
                    || export_outputs.is_some_and(|outputs| outputs.contains(&"outlined-svg"))
            }
            Self::Png => {
                input.is_some()
                    || render
                    || export_outputs.is_some_and(|outputs| outputs.contains(&"png"))
            }
            Self::Jpeg => {
                input.is_some()
                    || render
                    || export_outputs.is_some_and(|outputs| outputs.contains(&"jpeg"))
            }
            Self::Pdf => {
                input.is_some()
                    || render
                    || export_outputs.is_some_and(|outputs| outputs.contains(&"pdf"))
            }
        }
    }

    pub(crate) const fn description(self) -> &'static str {
        match self {
            Self::AnalysisDiagram => "single-diagram analysis",
            Self::DocumentAnalysis => "host-document analysis",
            Self::Model => "semantic-model",
            Self::ThemeAuthoring => "theme authoring",
            Self::Ascii => "ASCII render",
            Self::Layout => "layout",
            Self::DrawList => "draw list",
            Self::EdgeGeometry => "edge geometry",
            Self::Svg | Self::SvgPlan => "SVG render",
            Self::OutlinedSvg => "outlined SVG export",
            Self::Png => "PNG export",
            Self::Jpeg => "JPEG export",
            Self::Pdf => "PDF export",
        }
    }
}

fn is_analysis_document_limit(stable_id: &str) -> bool {
    #[cfg(feature = "analysis")]
    {
        stable_id == merman_analysis::MAX_DOCUMENT_DIAGRAMS_RESOURCE_LIMIT_ID
    }
    #[cfg(not(feature = "analysis"))]
    {
        let _ = stable_id;
        false
    }
}

fn is_ascii_limit(stable_id: &str) -> bool {
    #[cfg(feature = "ascii")]
    {
        merman::ascii::AsciiResourceLimitId::from_stable_id(stable_id).is_some()
    }
    #[cfg(not(feature = "ascii"))]
    {
        let _ = stable_id;
        false
    }
}

fn is_render_limit(stable_id: &str) -> bool {
    #[cfg(feature = "svg-slim")]
    {
        matches!(
            merman::svg::ResourceLimitId::from_stable_id(stable_id),
            Some(merman::svg::ResourceLimitId::Render(_))
        )
    }
    #[cfg(all(feature = "lean-compact-svg", not(feature = "svg-slim")))]
    {
        matches!(
            merman::scene::ResourceLimitId::from_stable_id(stable_id),
            Some(merman::scene::ResourceLimitId::Render(_))
        )
    }
    #[cfg(not(any(feature = "svg-slim", feature = "lean-compact-svg")))]
    {
        let _ = stable_id;
        false
    }
}

fn export_limit_output_ids(stable_id: &str) -> Option<&'static [&'static str]> {
    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    ))]
    {
        merman::svg::export::export_resource_limit_output_ids(stable_id)
    }
    #[cfg(not(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    )))]
    {
        let _ = stable_id;
        None
    }
}

#[cfg(all(test, feature = "export-resource-metadata"))]
#[test]
fn projected_export_metadata_does_not_expand_runtime_limits() {
    let projection = binding_resource_contract_with_export_metadata();
    for (id, compiled) in [
        (
            "max_raster_width",
            cfg!(any(feature = "png", feature = "jpeg")),
        ),
        ("max_pdf_filter_image_pixels", cfg!(feature = "pdf")),
        (
            "max_svg_conversion_subroots",
            cfg!(any(
                feature = "png",
                feature = "jpeg",
                feature = "pdf",
                feature = "outlined-svg"
            )),
        ),
    ] {
        assert!(projection.limits.iter().any(|limit| limit.stable_id == id));
        assert!(
            projection
                .profiles
                .iter()
                .all(|profile| profile.limits.contains_key(id))
        );
        assert_eq!(resource_limit_descriptor(id).is_some(), compiled);
        assert_eq!(
            resource_profile_value(ResourceProfile::Constrained, id).is_some(),
            compiled,
        );
    }
}

#[cfg(all(test, feature = "svg-slim"))]
mod theme_tests {
    use super::*;

    #[test]
    fn generic_render_contract_excludes_theme_resource_limits() {
        let contract = binding_resource_contract();
        let forbidden = [
            "max_theme_encoded_bytes",
            "max_theme_base64_bytes",
            "max_font_asset_compressed_bytes",
            "max_font_asset_decoded_bytes",
            "max_font_catalog_decoded_bytes",
            "max_font_assets",
            "max_font_faces",
            "max_font_tables",
            "max_font_aliases",
            "max_font_decoded_expansion_ratio",
            "theme_encoded_bytes_hard_cap",
            "theme_base64_bytes_hard_cap",
            "font_asset_compressed_bytes_hard_cap",
            "font_asset_decoded_bytes_hard_cap",
            "font_catalog_decoded_bytes_hard_cap",
            "font_assets_hard_cap",
            "font_faces_hard_cap",
            "font_tables_hard_cap",
            "font_aliases_hard_cap",
            "font_decoded_expansion_ratio_hard_cap",
            "max_effect_graphs",
            "max_effect_primitives_per_graph",
            "max_effect_bindings",
            "max_effect_offset_magnitude",
            "max_effect_filter_region_magnitude",
            "max_effect_blur_magnitude",
            "max_effect_displacement_scale",
            "max_effect_turbulence_octaves",
            "effect_graphs_hard_cap",
            "effect_primitives_per_graph_hard_cap",
            "effect_bindings_hard_cap",
            "effect_offset_magnitude_hard_cap",
            "effect_filter_region_magnitude_hard_cap",
            "effect_blur_magnitude_hard_cap",
            "effect_displacement_scale_hard_cap",
            "effect_turbulence_octaves_hard_cap",
        ];

        for id in forbidden {
            assert!(
                contract.limits.iter().all(|limit| limit.stable_id != id),
                "generic binding resource contract must not project theme-owned limit `{id}`"
            );
            assert!(
                contract
                    .profiles
                    .iter()
                    .all(|profile| !profile.limits.contains_key(id)),
                "generic binding resource profiles must not project theme-owned limit `{id}`"
            );
        }
    }

    #[test]
    fn options_document_hard_cap_is_catalogued_for_every_profile() {
        let contract = binding_resource_contract();
        let descriptor = contract
            .limits
            .iter()
            .find(|limit| limit.stable_id == BINDING_OPTIONS_JSON_LIMIT_ID)
            .expect("options document descriptor");
        assert!(descriptor.hard_cap);
        assert!(!descriptor.overridable);
        assert!(contract.profiles.iter().all(|profile| {
            profile.limits[BINDING_OPTIONS_JSON_LIMIT_ID] == Some(BINDING_OPTIONS_JSON_MAX_BYTES)
        }));
    }
}

#[cfg(all(test, feature = "ascii"))]
mod ascii_tests {
    use super::*;

    #[test]
    fn ascii_resource_descriptors_have_profile_values_owner_and_scope() {
        let contract = binding_resource_contract();
        let ascii_limits = contract
            .limits
            .iter()
            .filter(|limit| {
                merman::ascii::AsciiResourceLimitId::from_stable_id(limit.stable_id).is_some()
            })
            .collect::<Vec<_>>();

        assert_eq!(
            ascii_limits.len(),
            merman::ascii::ASCII_RESOURCE_LIMIT_COUNT
        );
        for descriptor in ascii_limits {
            let id = merman::ascii::AsciiResourceLimitId::from_stable_id(descriptor.stable_id)
                .expect("ASCII descriptor must resolve by stable id");
            assert_eq!(descriptor.phase, id.descriptor().phase.as_str());
            assert!(matches!(
                resource_limit_owner(descriptor.stable_id),
                BindingResourceOwner::Capability("ascii")
            ));
            assert!(BindingResourceScope::Ascii.accepts(descriptor.stable_id));
            for profile in &contract.profiles {
                assert!(profile.limits.contains_key(descriptor.stable_id));
            }
        }
    }
}

#[cfg(all(test, feature = "png", feature = "jpeg", feature = "pdf"))]
mod tests {
    use super::*;

    #[test]
    fn svg_backend_tree_caps_are_render_owned_and_apply_to_svg_and_exports() {
        let contract = binding_resource_contract();
        for stable_id in ["svg_backend_tree_nodes", "svg_backend_tree_depth"] {
            let descriptor = contract
                .limits
                .iter()
                .find(|descriptor| descriptor.stable_id == stable_id)
                .expect("SVG backend hard cap descriptor");
            assert_eq!(descriptor.phase, "svg_postprocess");
            assert!(!descriptor.overridable);
            assert!(descriptor.hard_cap);
            assert!(matches!(
                resource_limit_owner(stable_id),
                BindingResourceOwner::Capability("svg")
            ));
            for scope in [
                BindingResourceScope::Svg,
                BindingResourceScope::Png,
                BindingResourceScope::Jpeg,
                BindingResourceScope::Pdf,
            ] {
                assert!(scope.accepts(stable_id));
            }
        }
    }

    #[test]
    fn export_contract_separates_policy_limits_from_backend_hard_caps() {
        let contract = binding_resource_contract();
        let export_limits = contract
            .limits
            .iter()
            .filter(|limit| {
                matches!(
                    resource_limit_owner(limit.stable_id),
                    BindingResourceOwner::Outputs(_)
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            export_limits
                .iter()
                .filter(|limit| limit.overridable)
                .count(),
            8
        );
        assert_eq!(
            export_limits.iter().filter(|limit| limit.hard_cap).count(),
            5
        );
        assert!(
            export_limits
                .iter()
                .all(|limit| limit.overridable != limit.hard_cap)
        );
        assert!(matches!(
            resource_limit_owner("max_pdf_filter_image_pixels"),
            BindingResourceOwner::Outputs(["pdf"])
        ));

        let unbounded = contract
            .profiles
            .iter()
            .find(|profile| profile.id == "unbounded-for-trusted-input")
            .expect("unbounded profile");
        for limit in export_limits.iter().filter(|limit| limit.hard_cap) {
            assert!(
                unbounded.limits[limit.stable_id].is_some(),
                "{} must remain active for trusted input",
                limit.stable_id
            );
        }
        for limit in export_limits.iter().filter(|limit| limit.overridable) {
            assert_eq!(unbounded.limits[limit.stable_id], None);
        }
    }
}
