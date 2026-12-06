use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFType};
use objc2_core_text::{
    CTFont, CTFontDescriptor, kCTFontOpticalSizeAttribute, kCTFontVariationAttribute,
};
use ttf_parser::fvar;

use crate::control::{Checkpoint, Stage};
use crate::error::Error;
use crate::face::Variation as FontVariation;

use super::{FVAR, checkpoint, read_table, table_bytes};

const OPSZ: [u8; 4] = *b"opsz";
const WDTH: [u8; 4] = *b"wdth";
const WGHT: [u8; 4] = *b"wght";
// Bound the number of native dictionary probes and the size of the axis vector.
const MAX_VARIATION_AXES: u16 = 256;

type AxisValues = CFDictionary<CFNumber, CFType>;

#[derive(Clone, Copy, Default)]
pub(super) struct MatchingAxes {
    pub(super) weight: Option<f32>,
    pub(super) width: Option<f32>,
}

impl MatchingAxes {
    pub(super) fn for_font(
        font: &CTFont,
        descriptor: &CTFontDescriptor,
        weight: f32,
        width: f32,
        control: Option<&dyn Checkpoint>,
        stage: Stage,
    ) -> Result<(Self, Vec<[u8; 4]>), Error> {
        let table = read_table(font, FVAR, control, stage)?;
        let Some(fvar) = table
            .as_deref()
            .map(table_bytes)
            .and_then(fvar::Table::parse)
        else {
            return Ok((Self::default(), Vec::new()));
        };
        let axis_tags = axis_tags(fvar);
        // SAFETY: The retained font supplies its effective design coordinates.
        let selected = unsafe { font.variation() }.map(typed_axis_values);
        let requested = descriptor_axis_values(Some(descriptor));
        let matching = Self::from_fvar(fvar, weight, width, |tag| {
            let key = CFNumber::new_i32(i32::from_be_bytes(tag));
            (
                dictionary_axis_value(selected.as_deref(), &key),
                dictionary_axis_value(requested.as_deref(), &key),
            )
        });
        Ok((matching, axis_tags))
    }

    pub(super) fn from_fvar(
        table: fvar::Table<'_>,
        weight: f32,
        width: f32,
        mut native: impl FnMut([u8; 4]) -> (Option<f32>, Option<f32>),
    ) -> Self {
        let mut axes = Self::default();
        if table.axes.len() > MAX_VARIATION_AXES {
            return axes;
        }
        for axis in table.axes {
            let tag = axis.tag.0.to_be_bytes();
            let (position, requested) = match &tag {
                b"wght" => (&mut axes.weight, weight),
                b"wdth" => (&mut axes.width, width),
                _ => continue,
            };
            let (selected, descriptor) = native(tag);
            *position = Some(css_axis_position(axis, selected, descriptor, requested));
        }
        axes
    }
}

pub(super) fn axis_tags(table: fvar::Table<'_>) -> Vec<[u8; 4]> {
    if table.axes.len() > MAX_VARIATION_AXES {
        return Vec::new();
    }
    table
        .axes
        .into_iter()
        .map(|axis| axis.tag.to_bytes())
        .collect()
}

/// Translate Core Text design coordinates using the selected physical face's fvar.
pub(super) fn read(
    font: &CTFont,
    selection_descriptor: Option<&CTFontDescriptor>,
    css_axes: MatchingAxes,
    control: Option<&dyn Checkpoint>,
    stage: Stage,
) -> Result<Option<Vec<FontVariation>>, Error> {
    checkpoint(control, stage)?;
    // SAFETY: The font is live and Core Text returns an immutable variation dictionary.
    let selected = unsafe { font.variation() }.map(typed_axis_values);
    let requested = descriptor_axis_values(selection_descriptor);
    let has_selected = selected.as_ref().is_some_and(|axes| !axes.is_empty());
    if css_axes.weight.is_none()
        && css_axes.width.is_none()
        && !has_selected
        && requested.as_ref().is_none_or(|axes| axes.is_empty())
    {
        return Ok(Some(Vec::new()));
    }
    let table = read_table(font, FVAR, control, stage)?;
    let Some(fvar) = table
        .as_deref()
        .map(table_bytes)
        .and_then(fvar::Table::parse)
    else {
        // A descriptor axis can be only a matching preference for a static face.
        return Ok((!has_selected).then(Vec::new));
    };
    // SAFETY: These accessors read immutable properties of the retained font.
    let (point_size, optical_size) = unsafe {
        (
            font.size() as f32,
            font.attribute(kCTFontOpticalSizeAttribute),
        )
    };
    let explicit_optical_size =
        optical_size.is_some_and(|value| value.downcast::<CFNumber>().is_ok());
    checkpoint(control, stage)?;
    Ok(physical_variations(
        fvar,
        selected.as_deref(),
        requested.as_deref(),
        css_axes,
        point_size,
        explicit_optical_size,
    ))
}

fn physical_variations(
    fvar: fvar::Table<'_>,
    selected: Option<&AxisValues>,
    requested: Option<&AxisValues>,
    css_axes: MatchingAxes,
    point_size: f32,
    explicit_optical_size: bool,
) -> Option<Vec<FontVariation>> {
    let selected_count = selected.map_or(0, CFDictionary::len);
    if fvar.axes.len() > MAX_VARIATION_AXES || selected_count > usize::from(fvar.axes.len()) {
        return None;
    }
    let mut axes: Vec<_> = fvar.axes.into_iter().collect();
    axes.sort_unstable_by_key(|axis| axis.tag);
    if axes.windows(2).any(|pair| pair[0].tag == pair[1].tag) {
        return None;
    }

    let mut variations = Vec::with_capacity(selected_count);
    let mut matched = 0;
    for axis in axes {
        let tag = axis.tag.0.to_be_bytes();
        let key = CFNumber::new_i32(i32::from_be_bytes(tag));
        let requested = dictionary_axis_value(requested, &key);
        let selected = if let Some(value) = selected.and_then(|axes| axes.get(&key)) {
            matched += 1;
            Some(
                axis_value(&value)
                    .filter(|value| (axis.min_value..=axis.max_value).contains(value))?,
            )
        } else {
            None
        };
        let css = match tag {
            WGHT => css_axes.weight,
            WDTH => css_axes.width,
            _ => None,
        }
        .map(|value| css_axis_position(axis, selected, requested, value));
        let Some(value) = css
            .filter(|value| *value != axis.def_value)
            .or(selected)
            .or_else(|| {
                // CTFontCopyVariation omits defaults. Keep the coordinate if the descriptor
                // used to select the font asked for it explicitly.
                requested.filter(|value| *value == axis.def_value)
            })
        else {
            continue;
        };
        if tag == OPSZ
            && value == point_size.clamp(axis.min_value, axis.max_value)
            && !explicit_optical_size
            && requested.is_none()
        {
            // Automatic optical sizing uses the final glyph size.
            continue;
        }
        variations.push(FontVariation {
            tag,
            value: value + 0.0,
        });
    }
    // Every selected axis must be portable to the physical face.
    (matched == selected_count).then_some(variations)
}

fn css_axis_position(
    axis: fvar::VariationAxis,
    selected: Option<f32>,
    requested: Option<f32>,
    css: f32,
) -> f32 {
    // Preserve the native instance and default coordinates explicitly pinned by its descriptor.
    selected
        .filter(|value| {
            *value != axis.def_value && (axis.min_value..=axis.max_value).contains(value)
        })
        .or_else(|| requested.filter(|value| *value == axis.def_value))
        .unwrap_or_else(|| css.clamp(axis.min_value, axis.max_value))
}

fn dictionary_axis_value(axes: Option<&AxisValues>, key: &CFNumber) -> Option<f32> {
    axes?.get(key).as_deref().and_then(axis_value)
}

fn descriptor_axis_values(descriptor: Option<&CTFontDescriptor>) -> Option<CFRetained<AxisValues>> {
    // SAFETY: The live descriptor uses an immutable Core Text attribute key.
    descriptor
        .and_then(|descriptor| unsafe { descriptor.attribute(kCTFontVariationAttribute) })
        .and_then(|value| value.downcast::<CFDictionary>().ok())
        .map(typed_axis_values)
}

fn typed_axis_values(values: CFRetained<CFDictionary>) -> CFRetained<AxisValues> {
    // SAFETY: Core Text variation dictionaries have CFNumber keys and CF object values.
    unsafe { CFRetained::cast_unchecked(values) }
}

fn axis_value(value: &CFType) -> Option<f32> {
    let value = value.downcast_ref::<CFNumber>()?.as_f64()? as f32;
    value.is_finite().then_some(value)
}

#[cfg(test)]
mod tests {
    use objc2_core_foundation::{CFNumber, CFRetained, CFString};
    use objc2_core_text::CTFontDescriptor;
    use ttf_parser::fvar;

    use crate::face::Variation as FontVariation;

    use super::super::tests::fvar_table;
    use super::{
        AxisValues, MAX_VARIATION_AXES, MatchingAxes, OPSZ, WDTH, WGHT, descriptor_axis_values,
        physical_variations,
    };

    fn values(tag: [u8; 4], value: f64) -> CFRetained<AxisValues> {
        let key = CFNumber::new_i32(i32::from_be_bytes(tag));
        let value = CFNumber::new_f64(value);
        AxisValues::from_slices(&[&key], &[&value])
    }

    #[test]
    fn coretext_keeps_explicit_default_weight_from_the_selection_descriptor() {
        let data = fvar_table(&[(*b"wght", [100, 100, 900])]);
        let table = fvar::Table::parse(&data).unwrap();
        let name = CFString::from_str("FonttideVariableWeight-Thin");
        let weight = CFNumber::new_i32(i32::from_be_bytes(*b"wght"));
        // SAFETY: These retained objects supply metadata for an immutable descriptor.
        let descriptor = unsafe { CTFontDescriptor::with_name_and_size(&name, 0.0) };
        assert!(
            physical_variations(table, None, None, MatchingAxes::default(), 12.0, false)
                .unwrap()
                .is_empty()
        );
        // SAFETY: The live descriptor and axis identifier describe the requested instance.
        let explicit = unsafe { descriptor.copy_with_variation(&weight, 100.0) };
        let requested = descriptor_axis_values(Some(&explicit)).unwrap();
        assert_eq!(
            physical_variations(
                table,
                None,
                Some(&requested),
                MatchingAxes::default(),
                12.0,
                false
            )
            .unwrap(),
            [FontVariation {
                tag: *b"wght",
                value: 100.0
            }]
        );
        assert_eq!(
            physical_variations(
                table,
                Some(&requested),
                None,
                MatchingAxes::default(),
                12.0,
                false
            )
            .unwrap(),
            [FontVariation {
                tag: *b"wght",
                value: 100.0
            }]
        );
        let selected = values(*b"wght", 700.0);
        assert_eq!(
            physical_variations(
                table,
                Some(&selected),
                Some(&requested),
                MatchingAxes::default(),
                12.0,
                false
            )
            .unwrap(),
            [FontVariation {
                tag: *b"wght",
                value: 700.0
            }]
        );
        assert!(
            physical_variations(
                table,
                None,
                Some(&selected),
                MatchingAxes::default(),
                12.0,
                false
            )
            .unwrap()
            .is_empty()
        );
    }

    #[test]
    fn coretext_transports_the_ranked_width_and_preserves_instance_coordinates() {
        let data = fvar_table(&[(WDTH, [50, 50, 150])]);
        let table = fvar::Table::parse(&data).unwrap();
        for (native, descriptor, width, expected) in [
            (None, None, 100.0, 100.0),
            (Some(50.0), None, 100.0, 100.0),
            (Some(125.0), None, 100.0, 125.0),
            (None, Some(50.0), 100.0, 50.0),
            (None, None, 200.0, 150.0),
        ] {
            let ranked = MatchingAxes::from_fvar(table, 400.0, width, |_| (native, descriptor));
            assert_eq!(ranked.width, Some(expected));
            let native = native.map(|value| values(WDTH, f64::from(value)));
            let descriptor = descriptor.map(|value| values(WDTH, f64::from(value)));
            let selected = physical_variations(
                table,
                native.as_deref(),
                descriptor.as_deref(),
                ranked,
                12.0,
                false,
            );
            assert_eq!(
                selected.unwrap(),
                [FontVariation {
                    tag: WDTH,
                    value: expected
                }]
            );
        }
    }

    #[test]
    fn coretext_transports_reachable_weight_and_width_together() {
        let data = fvar_table(&[(WGHT, [100, 400, 800]), (WDTH, [75, 100, 125])]);
        let table = fvar::Table::parse(&data).unwrap();
        let ranked = MatchingAxes::from_fvar(table, 900.0, 90.0, |_| (None, None));
        let variations = physical_variations(table, None, None, ranked, 12.0, false).unwrap();
        assert_eq!(
            variations,
            [
                FontVariation {
                    tag: WDTH,
                    value: 90.0
                },
                FontVariation {
                    tag: WGHT,
                    value: 800.0
                },
            ]
        );
    }

    #[test]
    fn coretext_preserves_explicit_optical_size_and_omits_the_provisional_size() {
        let data = fvar_table(&[(OPSZ, [8, 12, 200])]);
        let table = fvar::Table::parse(&data).unwrap();
        let optical_size = values(*b"opsz", 150.0);
        let expected = [FontVariation {
            tag: *b"opsz",
            value: 150.0,
        }];
        assert!(
            physical_variations(
                table,
                Some(&optical_size),
                None,
                MatchingAxes::default(),
                150.0,
                false
            )
            .unwrap()
            .is_empty()
        );
        assert_eq!(
            physical_variations(
                table,
                Some(&optical_size),
                None,
                MatchingAxes::default(),
                150.0,
                true
            )
            .unwrap(),
            expected
        );
        assert_eq!(
            physical_variations(
                table,
                Some(&optical_size),
                Some(&optical_size),
                MatchingAxes::default(),
                150.0,
                false
            )
            .unwrap(),
            expected
        );
        assert_eq!(
            physical_variations(
                table,
                Some(&optical_size),
                None,
                MatchingAxes::default(),
                200.0,
                false
            )
            .unwrap(),
            expected
        );
    }

    #[test]
    fn coretext_caps_physical_axes_at_the_portable_instance_limit() {
        let mut axes = vec![(*b"wght", [100, 100, 900])];
        for index in 1..=MAX_VARIATION_AXES {
            let tag = format!("X{index:03}").into_bytes().try_into().unwrap();
            axes.push((tag, [0, 0, 1]));
        }
        let selected = values(*b"wght", 700.0);
        for count in [64, MAX_VARIATION_AXES] {
            let data = fvar_table(&axes[..usize::from(count)]);
            let table = fvar::Table::parse(&data).unwrap();
            assert_eq!(
                physical_variations(
                    table,
                    Some(&selected),
                    None,
                    MatchingAxes::default(),
                    12.0,
                    false
                )
                .unwrap(),
                [FontVariation {
                    tag: *b"wght",
                    value: 700.0
                }]
            );
        }
        let data = fvar_table(&axes);
        let table = fvar::Table::parse(&data).unwrap();
        assert!(
            physical_variations(
                table,
                Some(&selected),
                None,
                MatchingAxes::default(),
                12.0,
                false
            )
            .is_none()
        );
    }

    #[test]
    fn coretext_rejects_nonportable_selected_axes() {
        let data = fvar_table(&[(*b"wght", [100, 100, 900])]);
        let table = fvar::Table::parse(&data).unwrap();
        for (tag, value) in [(WDTH, 150.0), (*b"wght", 1000.0), (*b"wght", f64::NAN)] {
            let selected = values(tag, value);
            assert!(
                physical_variations(
                    table,
                    Some(&selected),
                    None,
                    MatchingAxes::default(),
                    12.0,
                    false
                )
                .is_none()
            );
        }
    }
}
