use serde_json::Value;

use crate::resources::{InputResourceLimitId, InputResourcePolicy, ModelComplexity};
use crate::{MermaidConfig, OperationControl, OperationControlResult};

use super::PresentationConfigError;

pub(super) fn charge_frozen_config<'p>(
    values: &MermaidConfig,
    authored_paths: impl Iterator<Item = &'p str>,
    policy: &InputResourcePolicy,
    control: &OperationControl,
) -> OperationControlResult<Result<(), PresentationConfigError>> {
    let has_model_ceiling = [
        InputResourceLimitId::MaxModelItems,
        InputResourceLimitId::MaxModelTextBytes,
        InputResourceLimitId::MaxModelNestingDepth,
    ]
    .into_iter()
    .any(|id| policy.value(id).is_some());
    // These declarations already own their values and paths. Their counts are bounded by
    // the storage they occupy. The caller still checkpoints before publishing the config.
    if !has_model_ceiling && !control.has_scheduled_cancellation() {
        return Ok(Ok(()));
    }

    let mut budget = ConfigConstructionBudget::new(policy, control);
    if let Err(error) = budget.charge_config(values)? {
        return Ok(Err(error));
    }
    for path in authored_paths {
        if let Err(error) = budget.charge(1, path.len(), 0)? {
            return Ok(Err(error));
        }
    }
    Ok(Ok(()))
}

/// Construction-local work, independent of a diagram's retained model complexity.
///
/// Validate borrowed data before allocating indexes or copying joined ownership paths. The
/// policy's existing capacities bound this operation without changing artifact accounting.
pub(super) struct ConfigConstructionBudget<'a> {
    policy: &'a InputResourcePolicy,
    control: &'a OperationControl,
    work: ModelComplexity,
}

impl<'a> ConfigConstructionBudget<'a> {
    pub(super) fn new(policy: &'a InputResourcePolicy, control: &'a OperationControl) -> Self {
        Self {
            policy,
            control,
            work: ModelComplexity::default(),
        }
    }

    pub(super) fn checkpoint(&self) -> OperationControlResult<()> {
        self.control.checkpoint()
    }

    pub(super) fn charge(
        &mut self,
        items: usize,
        text_bytes: usize,
        nesting_depth: usize,
    ) -> OperationControlResult<Result<(), PresentationConfigError>> {
        self.control.checkpoint()?;
        let Some(items) = self.work.items.checked_add(items) else {
            return Ok(Err(PresentationConfigError::SizeOverflow));
        };
        let Some(text_bytes) = self.work.text_bytes.checked_add(text_bytes) else {
            return Ok(Err(PresentationConfigError::SizeOverflow));
        };
        self.work = ModelComplexity::new(
            items,
            text_bytes,
            self.work.nesting_depth.max(nesting_depth),
        );
        Ok(self
            .policy
            .check_model_complexity(self.work)
            .map_err(PresentationConfigError::from))
    }

    /// Reuses a successful count for the immutable value. Walk values that exceed the current
    /// budget in encounter order to report the first offending charge.
    pub(super) fn charge_config(
        &mut self,
        config: &MermaidConfig,
    ) -> OperationControlResult<Result<(), PresentationConfigError>> {
        let cached = config.construction_complexity();
        // A scheduled test cancellation observes each checkpoint and needs the same walk
        // whether or not a previous operation populated the count cache.
        let reuse_counts = !self.control.has_scheduled_cancellation();
        if reuse_counts
            && let Some(&count) = cached.get()
            && self.try_charge_count(count)?
        {
            return Ok(Ok(()));
        }
        let before = self.work;
        let depth = match self.charge_json(config)? {
            Ok(depth) => depth,
            Err(error) => return Ok(Err(error)),
        };
        if reuse_counts {
            let _ = cached.set(ModelComplexity::new(
                self.work.items - before.items,
                self.work.text_bytes - before.text_bytes,
                depth,
            ));
        }
        Ok(Ok(()))
    }

    fn try_charge_count(&mut self, count: ModelComplexity) -> OperationControlResult<bool> {
        let (Some(items), Some(bytes)) = (
            self.work.items.checked_add(count.items),
            self.work.text_bytes.checked_add(count.text_bytes),
        ) else {
            return Ok(false);
        };
        let combined = ModelComplexity::new(
            items,
            bytes,
            self.work.nesting_depth.max(count.nesting_depth),
        );
        if self.policy.check_model_complexity(combined).is_err() {
            return Ok(false);
        }
        self.control.checkpoint()?;
        self.work = combined;
        Ok(true)
    }

    fn charge_json(
        &mut self,
        config: &MermaidConfig,
    ) -> OperationControlResult<Result<usize, PresentationConfigError>> {
        if let Err(error) = self.charge(1, 0, 0)? {
            return Ok(Err(error));
        }
        let mut pending = Vec::new();
        let Some((len, mut entries)) = config.section_entries() else {
            return self.charge_value(config.as_value(), 0, &mut pending);
        };
        self.control.checkpoint()?;
        if let Err(error) = self.charge(len, 0, 0)? {
            return Ok(Err(error));
        }

        let mut max_depth = 0;
        loop {
            self.control.checkpoint()?;
            let Some((key, section)) = entries.next_section() else {
                return Ok(Ok(max_depth));
            };
            if let Err(error) = self.charge(0, key.len(), 0)? {
                return Ok(Err(error));
            }
            let reuse_counts = !self.control.has_scheduled_cancellation();
            if reuse_counts
                && let Some(count) = entries.cached_complexity(section)
                && self.try_charge_count(count)?
            {
                max_depth = max_depth.max(count.nesting_depth);
                continue;
            }

            let before = self.work;
            let depth = match self.charge_value(section.as_value(), 1, &mut pending)? {
                Ok(depth) => depth,
                Err(error) => return Ok(Err(error)),
            };
            if reuse_counts {
                entries.cache_complexity(
                    section,
                    ModelComplexity::new(
                        self.work.items - before.items,
                        self.work.text_bytes - before.text_bytes,
                        depth,
                    ),
                );
            }
            max_depth = max_depth.max(depth);
        }
    }

    fn charge_value<'v>(
        &mut self,
        value: &'v Value,
        depth: usize,
        pending: &mut Vec<JsonFrame<'v>>,
    ) -> OperationControlResult<Result<usize, PresentationConfigError>> {
        let mut max_depth = 0;
        pending.push(JsonFrame::Value(value, depth));
        while let Some(frame) = pending.pop() {
            self.control.checkpoint()?;
            let charged = match frame {
                JsonFrame::Value(value, depth) => match value {
                    Value::String(value) => self.charge(0, value.len(), 0)?,
                    Value::Array(values) => {
                        max_depth = max_depth.max(depth);
                        let charged = self.charge(values.len(), 0, depth)?;
                        if charged.is_ok() {
                            let Some(child_depth) = depth.checked_add(1) else {
                                return Ok(Err(PresentationConfigError::SizeOverflow));
                            };
                            pending.push(JsonFrame::Array(values.iter(), child_depth));
                        }
                        charged
                    }
                    Value::Object(values) => {
                        max_depth = max_depth.max(depth);
                        let charged = self.charge(values.len(), 0, depth)?;
                        if charged.is_ok() {
                            let Some(child_depth) = depth.checked_add(1) else {
                                return Ok(Err(PresentationConfigError::SizeOverflow));
                            };
                            pending.push(JsonFrame::Object(values.iter(), child_depth));
                        }
                        charged
                    }
                    Value::Null | Value::Bool(_) | Value::Number(_) => Ok(()),
                },
                JsonFrame::Array(mut values, depth) => {
                    if let Some(value) = values.next() {
                        pending.push(JsonFrame::Array(values, depth));
                        pending.push(JsonFrame::Value(value, depth));
                    }
                    Ok(())
                }
                JsonFrame::Object(mut values, depth) => {
                    if let Some((key, value)) = values.next() {
                        let charged = self.charge(0, key.len(), 0)?;
                        if charged.is_ok() {
                            pending.push(JsonFrame::Object(values, depth));
                            pending.push(JsonFrame::Value(value, depth));
                        }
                        charged
                    } else {
                        Ok(())
                    }
                }
            };
            if let Err(error) = charged {
                return Ok(Err(error));
            }
        }
        Ok(Ok(max_depth))
    }
}

enum JsonFrame<'a> {
    Value(&'a Value, usize),
    Array(std::slice::Iter<'a, Value>, usize),
    Object(serde_json::map::Iter<'a>, usize),
}
