//! Canonical Railroad expressions and JavaScript-compatible repetition bounds.

#[cfg(feature = "compat-json")]
pub mod compat;

use crate::SourceSpan;
use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// Maximum Railroad expression depth, measured in edges from a rule's definition.
pub const MAX_RAILROAD_EXPR_DEPTH: usize = crate::MAX_DIAGRAM_NESTING_DEPTH;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("railroad expression depth exceeds {max_depth}")]
pub struct RailroadNestingDepthExceeded {
    pub depth: usize,
    pub max_depth: usize,
}

/// A Mermaid Railroad repetition bound stored with JavaScript number semantics.
///
/// Values are non-negative integral binary64 numbers or positive infinity. Positive infinity
/// represents an unbounded maximum or an oversized ABNF bound and serializes as JSON `null`,
/// matching `JSON.stringify(Infinity)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RailroadRepeatBound(f64);

impl Eq for RailroadRepeatBound {}

impl RailroadRepeatBound {
    /// The finite bound zero.
    pub const ZERO: Self = Self(0.0);
    /// The finite bound one.
    pub const ONE: Self = Self(1.0);
    /// The positive-infinity bound.
    pub const INFINITY: Self = Self(f64::INFINITY);

    /// Returns whether this bound is zero.
    pub const fn is_zero(self) -> bool {
        self.0 == 0.0
    }

    /// Returns whether this bound is one.
    pub const fn is_one(self) -> bool {
        self.0 == 1.0
    }

    /// Returns whether this bound is positive infinity.
    pub const fn is_infinite(self) -> bool {
        self.0.is_infinite()
    }

    /// Returns the validated binary64 value.
    pub const fn as_f64(self) -> f64 {
        self.0
    }
}

/// An invalid value supplied to [`RailroadRepeatBound`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RailroadRepeatBoundError {
    /// The supplied value was NaN.
    #[error("railroad repetition bound cannot be NaN")]
    NotANumber,
    /// The supplied value was negative, including negative infinity.
    #[error("railroad repetition bound must be non-negative")]
    Negative,
    /// The supplied finite value had a fractional component.
    #[error("railroad repetition bound must be an integer")]
    Fractional,
}

impl TryFrom<f64> for RailroadRepeatBound {
    type Error = RailroadRepeatBoundError;

    fn try_from(value: f64) -> std::result::Result<Self, Self::Error> {
        if value.is_nan() {
            return Err(RailroadRepeatBoundError::NotANumber);
        }
        if value.is_sign_negative() && value != 0.0 {
            return Err(RailroadRepeatBoundError::Negative);
        }
        if value == 0.0 {
            return Ok(Self::ZERO);
        }
        if value.is_infinite() {
            return Ok(Self::INFINITY);
        }
        if value.fract() != 0.0 {
            return Err(RailroadRepeatBoundError::Fractional);
        }
        Ok(Self(value))
    }
}

impl From<u64> for RailroadRepeatBound {
    fn from(value: u64) -> Self {
        Self(value as f64)
    }
}

impl Serialize for RailroadRepeatBound {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        if self.is_infinite() {
            return serializer.serialize_none();
        }

        let integer = self.0 as u64;
        if (integer as f64).to_bits() == self.0.to_bits() {
            serializer.serialize_u64(integer)
        } else {
            serializer.serialize_f64(self.0)
        }
    }
}

impl<'de> Deserialize<'de> for RailroadRepeatBound {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct RailroadRepeatBoundVisitor;

        impl<'de> Visitor<'de> for RailroadRepeatBoundVisitor {
            type Value = RailroadRepeatBound;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a non-negative integer or null")
            }

            fn visit_unit<E>(self) -> std::result::Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(RailroadRepeatBound::INFINITY)
            }

            fn visit_none<E>(self) -> std::result::Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(RailroadRepeatBound::INFINITY)
            }

            fn visit_u64<E>(self, value: u64) -> std::result::Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(RailroadRepeatBound::from(value))
            }

            fn visit_u128<E>(self, value: u128) -> std::result::Result<Self::Value, E>
            where
                E: de::Error,
            {
                RailroadRepeatBound::try_from(value as f64).map_err(E::custom)
            }

            fn visit_i64<E>(self, value: i64) -> std::result::Result<Self::Value, E>
            where
                E: de::Error,
            {
                RailroadRepeatBound::try_from(value as f64).map_err(E::custom)
            }

            fn visit_i128<E>(self, value: i128) -> std::result::Result<Self::Value, E>
            where
                E: de::Error,
            {
                RailroadRepeatBound::try_from(value as f64).map_err(E::custom)
            }

            fn visit_f64<E>(self, value: f64) -> std::result::Result<Self::Value, E>
            where
                E: de::Error,
            {
                RailroadRepeatBound::try_from(value).map_err(E::custom)
            }
        }

        deserializer.deserialize_any(RailroadRepeatBoundVisitor)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RailroadDiagramModel {
    #[serde(default, rename = "accTitle")]
    pub acc_title: Option<String>,
    #[serde(default, rename = "accDescr")]
    pub acc_descr: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub rules: Vec<RailroadRuleModel>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RailroadRuleModel {
    pub name: String,
    pub definition: RailroadAstNode,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type")]
pub enum RailroadAstNode {
    #[serde(rename = "terminal")]
    Terminal {
        value: String,
        #[serde(skip_serializing, default = "zero_span")]
        span: SourceSpan,
        #[serde(skip_serializing, default = "zero_span")]
        selection: SourceSpan,
    },
    #[serde(rename = "nonterminal")]
    NonTerminal {
        name: String,
        #[serde(skip_serializing, default = "zero_span")]
        span: SourceSpan,
        #[serde(skip_serializing, default = "zero_span")]
        selection: SourceSpan,
    },
    #[serde(rename = "sequence")]
    Sequence {
        elements: Vec<RailroadAstNode>,
        #[serde(skip_serializing, default = "zero_span")]
        span: SourceSpan,
    },
    #[serde(rename = "choice")]
    Choice {
        alternatives: Vec<RailroadAstNode>,
        #[serde(skip_serializing, default = "zero_span")]
        span: SourceSpan,
    },
    #[serde(rename = "optional")]
    Optional {
        element: Box<RailroadAstNode>,
        #[serde(skip_serializing, default = "zero_span")]
        span: SourceSpan,
    },
    #[serde(rename = "repetition")]
    Repetition {
        element: Box<RailroadAstNode>,
        min: RailroadRepeatBound,
        #[serde(default = "default_repeat_max")]
        max: RailroadRepeatBound,
        #[serde(skip_serializing_if = "Option::is_none")]
        separator: Option<Box<RailroadAstNode>>,
        #[serde(skip_serializing, default = "zero_span")]
        span: SourceSpan,
    },
    #[serde(rename = "special")]
    Special {
        text: String,
        #[serde(skip_serializing, default = "zero_span")]
        span: SourceSpan,
        #[serde(skip_serializing, default = "zero_span")]
        selection: SourceSpan,
    },
}

fn default_repeat_max() -> RailroadRepeatBound {
    RailroadRepeatBound::INFINITY
}

fn zero_span() -> SourceSpan {
    SourceSpan::new(0, 0)
}

impl Drop for RailroadAstNode {
    fn drop(&mut self) {
        let mut pending = Vec::new();
        self.detach_children(&mut pending);
        while let Some(mut child) = pending.pop() {
            child.detach_children(&mut pending);
        }
    }
}

impl RailroadDiagramModel {
    /// Validates expression depth without recursion, including repetition separators.
    pub fn validate_railroad_nesting_depth(
        &self,
        max_depth: usize,
    ) -> Result<(), RailroadNestingDepthExceeded> {
        match self.validate_railroad_nesting_depth_with(max_depth, || {
            Ok::<_, std::convert::Infallible>(())
        }) {
            Ok(result) => result,
            Err(never) => match never {},
        }
    }

    /// Runs a fallible checkpoint for each admitted expression while checking depth.
    pub fn validate_railroad_nesting_depth_with<E>(
        &self,
        max_depth: usize,
        mut visit: impl FnMut() -> Result<(), E>,
    ) -> Result<Result<(), RailroadNestingDepthExceeded>, E> {
        self.try_visit_expressions(max_depth, |_, _| visit())
    }

    pub(crate) fn try_visit_expressions<E>(
        &self,
        max_depth: usize,
        mut visit: impl FnMut(&RailroadAstNode, usize) -> Result<(), E>,
    ) -> Result<Result<(), RailroadNestingDepthExceeded>, E> {
        let mut stack = Vec::new();
        for rule in &self.rules {
            stack.push((std::slice::from_ref(&rule.definition).iter().chain(None), 3));
            while let Some((siblings, serialized_depth)) = stack.last_mut() {
                let Some(node) = siblings.next() else {
                    stack.pop();
                    continue;
                };
                let serialized_depth = *serialized_depth;
                let depth = stack.len() - 1;
                if depth > max_depth {
                    return Ok(Err(RailroadNestingDepthExceeded { depth, max_depth }));
                }
                visit(node, serialized_depth)?;
                let (children, separator, serialized_depth_step) = match node {
                    RailroadAstNode::Sequence { elements, .. } => (elements.as_slice(), None, 2),
                    RailroadAstNode::Choice { alternatives, .. } => {
                        (alternatives.as_slice(), None, 2)
                    }
                    RailroadAstNode::Optional { element, .. } => {
                        (std::slice::from_ref(element.as_ref()), None, 1)
                    }
                    RailroadAstNode::Repetition {
                        element, separator, ..
                    } => (
                        std::slice::from_ref(element.as_ref()),
                        separator.as_deref(),
                        1,
                    ),
                    _ => continue,
                };
                stack.push((
                    children.iter().chain(separator),
                    serialized_depth + serialized_depth_step,
                ));
            }
        }
        Ok(Ok(()))
    }
}

impl RailroadAstNode {
    fn detach_children(&mut self, pending: &mut Vec<Self>) {
        fn detach_box(node: &mut RailroadAstNode, pending: &mut Vec<RailroadAstNode>) {
            if matches!(
                node,
                RailroadAstNode::Terminal { .. }
                    | RailroadAstNode::NonTerminal { .. }
                    | RailroadAstNode::Special { .. }
            ) {
                return;
            }
            pending.push(std::mem::replace(
                node,
                RailroadAstNode::Terminal {
                    value: String::new(),
                    span: zero_span(),
                    selection: zero_span(),
                },
            ));
        }

        match self {
            Self::Sequence { elements, .. } => pending.append(elements),
            Self::Choice { alternatives, .. } => pending.append(alternatives),
            Self::Optional { element, .. } => detach_box(element, pending),
            Self::Repetition {
                element, separator, ..
            } => {
                detach_box(element, pending);
                if let Some(separator) = separator.take() {
                    pending.push(*separator);
                }
            }
            _ => {}
        }
    }

    /// Returns the authored expression span.
    pub fn span(&self) -> SourceSpan {
        match self {
            Self::Terminal { span, .. }
            | Self::NonTerminal { span, .. }
            | Self::Sequence { span, .. }
            | Self::Choice { span, .. }
            | Self::Optional { span, .. }
            | Self::Repetition { span, .. }
            | Self::Special { span, .. } => *span,
        }
    }

    /// Returns the authored token selection, or the full expression span for containers.
    pub fn selection(&self) -> SourceSpan {
        match self {
            Self::Terminal { selection, .. }
            | Self::NonTerminal { selection, .. }
            | Self::Special { selection, .. } => *selection,
            Self::Sequence { span, .. }
            | Self::Choice { span, .. }
            | Self::Optional { span, .. }
            | Self::Repetition { span, .. } => *span,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn railroad_drop_handles_deep_branches_and_separators() {
        let span = zero_span();
        let terminal = || RailroadAstNode::Terminal {
            value: "leaf".into(),
            span,
            selection: span,
        };
        let chain = || {
            (0..10_000).fold(terminal(), |element, _| RailroadAstNode::Optional {
                element: Box::new(element),
                span,
            })
        };
        drop(RailroadAstNode::Choice {
            alternatives: vec![
                RailroadAstNode::Sequence {
                    elements: vec![chain()],
                    span,
                },
                RailroadAstNode::Repetition {
                    element: Box::new(chain()),
                    separator: Some(Box::new(chain())),
                    min: RailroadRepeatBound::ONE,
                    max: RailroadRepeatBound::INFINITY,
                    span,
                },
            ],
            span,
        });
    }
}
