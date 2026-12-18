use crate::{
    AsciiColorRole as Role, AsciiProjection, AsciiRenderOptions, Result, canvas::Canvas,
    operation::AsciiExecution, resource::ResourceContext,
};
use merman_ascii_core::primitives::{Bar, CellPoint, Direction, Glyphs};
use merman_model::{OperationPhase, families::pie::PieDiagramModel};
use std::fmt;
mod label;
use label::label;

// A finite binary64 value needs at most 2098 bits in units of 2^-1074. Summing at
// most usize::MAX sections and multiplying by at most 2000 needs these extra bits.
const SUM_WORDS: usize = (2098 + usize::BITS as usize + 11).div_ceil(64);

#[derive(Clone, Debug)]
struct ExactSum([u64; SUM_WORDS]);

impl ExactSum {
    fn zero() -> Self {
        Self([0; SUM_WORDS])
    }

    fn add(&mut self, value: f64) {
        let bits = value.to_bits();
        let exponent = ((bits >> 52) & 0x7ff) as usize;
        let fraction = bits & ((1u64 << 52) - 1);
        let (significand, shift) = if exponent == 0 {
            (fraction, 0)
        } else {
            (fraction | (1u64 << 52), exponent - 1)
        };
        let mut carry = (significand as u128) << (shift % 64);
        for word in &mut self.0[shift / 64..] {
            let sum = *word as u128 + (carry & u64::MAX as u128);
            *word = sum as u64;
            carry = (carry >> 64) + (sum >> 64);
            if carry == 0 {
                break;
            }
        }
        debug_assert_eq!(carry, 0);
    }

    fn times(&self, multiplier: u64) -> Self {
        let mut product = Self::zero();
        let mut carry = 0u128;
        for (output, word) in product.0.iter_mut().zip(&self.0) {
            let value = *word as u128 * multiplier as u128 + carry;
            *output = value as u64;
            carry = value >> 64;
        }
        debug_assert_eq!(carry, 0);
        product
    }

    fn at_least(&self, other: &Self) -> bool {
        self.0.iter().rev().cmp(other.0.iter().rev()).is_ge()
    }
}

#[derive(Clone, Debug)]
struct Proportions {
    exact_total: ExactSum,
}

impl Proportions {
    fn measure(
        model: &PieDiagramModel,
        resources: &ResourceContext,
    ) -> Result<std::result::Result<Self, &'static str>> {
        if model.sections.is_empty() {
            return Ok(Err("no sections"));
        }
        let mut positive = false;
        let mut exact_total = ExactSum::zero();
        for section in &model.sections {
            resources.checkpoint()?;
            resources.charge_layout_work(SUM_WORDS)?;
            if !section.value.is_finite() || section.value < 0.0 {
                return Ok(Err("values must be finite and nonnegative"));
            }
            positive |= section.value > 0.0;
            exact_total.add(section.value);
        }
        if !positive {
            return Ok(Err(
                "all section values are zero; percentages are undefined",
            ));
        }
        Ok(Ok(Self { exact_total }))
    }

    fn rounded_units(
        &self,
        value: f64,
        scale: usize,
        resources: &ResourceContext,
    ) -> Result<usize> {
        // Bars use up to 400 units; percentages use 1000 tenths of a percent. Compare exact
        // thresholds instead of rounding an approximate quotient. This also avoids total
        // overflow, subnormal underflow, and division errors near ties. Ties round up.
        debug_assert!(scale <= 1000);
        resources.charge_layout_work(SUM_WORDS * 2)?;
        let mut numerator = ExactSum::zero();
        numerator.add(value);
        let numerator = numerator.times(2 * scale as u64);
        let (mut low, mut high) = (0, scale);
        while low < high {
            resources.checkpoint()?;
            resources.charge_layout_work(SUM_WORDS * 2)?;
            let middle = (low + high).div_ceil(2);
            if numerator.at_least(&self.exact_total.times(2 * middle as u64 - 1)) {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        Ok(low)
    }
}

/// The canonical f64 value, rather than JSON's null replacement for non-finite numbers.
/// Keep negative zero explicit.
pub struct ExactValue(pub f64);

impl fmt::Display for ExactValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0 == 0.0 && self.0.is_sign_negative() {
            formatter.write_str("-0")
        } else {
            formatter.write_str(ryu_js::Buffer::new().format(self.0))
        }
    }
}

pub fn render_pie_overview(
    model: &PieDiagramModel,
    options: &AsciiRenderOptions,
    source_title: Option<&str>,
    execution: AsciiExecution<'_>,
) -> Result<(String, AsciiProjection)> {
    let resources = execution.new_resource_context(OperationPhase::Layout);
    let title = label(
        model.title.as_deref().or(source_title).unwrap_or_default(),
        options,
        &resources,
    )?;
    let proportions = Proportions::measure(model, &resources)?;
    let mut rows = Vec::new();
    let mut names = 0;
    let mut values = 0;
    for section in &model.sections {
        let name = label(&section.label, options, &resources)?;
        names = names.max(name.width());
        let value = if model.show_data || proportions.is_err() {
            format!("  {}", ExactValue(section.value))
        } else {
            String::new()
        };
        values = values.max(value.len());
        rows.push((name, value, section.value));
    }
    let header = usize::from(title.width() > 0);
    let fixed = resources.checked_grid_add(names, values + 10)?;
    let capacity = execution
        .max_width()
        .unwrap_or(80)
        .saturating_sub(fixed)
        .clamp(10, 50);
    let mut width = title
        .width()
        .max(resources.checked_grid_add(fixed, capacity)?);
    if let Err(reason) = proportions {
        width = width.max(reason.len());
    }
    let height = rows.len() + header + usize::from(proportions.is_err());
    let mut canvas = Canvas::try_with_controlled_resources(
        width,
        height,
        options.terminal_width_profile,
        &resources,
    )?;
    canvas.write_text_role(0, 0, title.as_str(), Role::Title)?;
    let glyphs = Glyphs::new(options);
    for (index, (name, value, raw)) in rows.iter().enumerate() {
        let row = header + index;
        let role = Role::ChartSeries(index);
        canvas.write_text_role(0, row, name.as_str(), Role::Text)?;
        let start = names + 2;
        if let Ok(scale) = &proportions {
            let tenths = scale.rounded_units(*raw, 1000, &resources)?;
            let percent = if tenths == 0 && *raw > 0.0 {
                "<0.1%".to_owned()
            } else {
                format!("{}%", tenths as f64 / 10.0)
            };
            let units = if glyphs.horizontal == '-' { 1 } else { 8 };
            let total = capacity * units;
            let filled = scale.rounded_units(*raw, total, &resources)?;
            let cells = Bar {
                direction: Direction::Horizontal,
                capacity,
                maximum: total as f64,
                fractional: true,
                role,
            }
            .draw(
                &mut canvas,
                CellPoint { x: start, y: row },
                filled as f64,
                options,
                &resources,
            )?;
            for col in cells..capacity {
                let mark = if col == 0 && *raw > 0.0 {
                    glyphs.bullet
                } else {
                    glyphs.shade
                };
                canvas.try_set_role(start + col, row, mark, Role::MutedText)?;
            }
            canvas.write_text_role(start + capacity + 8 - percent.len(), row, &percent, role)?;
            canvas.write_text_role(width - value.len(), row, value, Role::Text)?;
        } else {
            canvas.write_text_role(names, row, value, role)?;
        }
    }
    let projection = if let Err(reason) = proportions {
        canvas.write_text_role(0, height - 1, reason, Role::Diagnostic)?;
        AsciiProjection::StructuredText
    } else {
        AsciiProjection::Diagrammatic
    };
    Ok((
        canvas.finish_with_options_with_execution(options, execution.with_trimmed_canvas())?,
        projection,
    ))
}
