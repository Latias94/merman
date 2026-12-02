//! Shared tree-outline branch glyphs and O(D) mutable prefix buffers for mindmap & treeView.

use crate::Result;
use crate::error::AsciiError;
use crate::options::{AsciiCharset, AsciiRenderOptions};
use crate::resource::{AsciiResourceLimitPhase, ResourceContext};
use crate::safe_text::{BudgetedTextDocument, BudgetedWrappedText};
use crate::text::display_width_with_profile;

pub(crate) const SUMMARY_WRAP_WIDTH: usize = 80;

#[derive(Clone, Copy)]
pub(crate) struct TreeOutlineChars {
    pub(crate) branch: &'static str,
    pub(crate) last_branch: &'static str,
    pub(crate) child_continue: &'static str,
    pub(crate) child_empty: &'static str,
}

impl TreeOutlineChars {
    pub(crate) fn from_options(options: &AsciiRenderOptions) -> Self {
        match options.structural_charset() {
            AsciiCharset::Ascii => Self {
                branch: "|-- ",
                last_branch: "\\-- ",
                child_continue: "|   ",
                child_empty: "    ",
            },
            AsciiCharset::Unicode => Self {
                branch: "├── ",
                last_branch: "└── ",
                child_continue: "│   ",
                child_empty: "    ",
            },
        }
    }
}

/// Reusable O(D) outline prefix and continuation-indent buffers, avoiding O(N * D) prefix cloning.
#[derive(Default)]
pub(crate) struct TreeOutlineBuffers {
    prefix: String,
    continuation: String,
}

impl TreeOutlineBuffers {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn clear(&mut self) {
        self.prefix.clear();
    }

    pub(crate) fn prefix_len(&self) -> usize {
        self.prefix.len()
    }

    pub(crate) fn truncate_prefix(&mut self, len: usize) {
        self.prefix.truncate(len);
    }

    pub(crate) fn push_segment(
        &mut self,
        segment: &str,
        resources: &ResourceContext,
    ) -> Result<()> {
        resources.charge_layout_work(segment.len().max(1))?;
        self.prefix
            .try_reserve(segment.len())
            .map_err(|_| layout_allocation_error())?;
        self.prefix.push_str(segment);
        Ok(())
    }

    pub(crate) fn push_wrapped_line(
        &mut self,
        branch_segment: Option<&str>,
        document: &mut BudgetedTextDocument,
        options: &AsciiRenderOptions,
        render: impl Fn(&mut BudgetedWrappedText<'_>, usize) -> Result<()>,
    ) -> Result<()> {
        let saved_len = self.prefix.len();
        if let Some(segment) = branch_segment {
            self.push_segment(segment, document.resources_mut())?;
        }
        let result = (|| {
            let continuation_width =
                display_width_with_profile(&self.prefix, options.terminal_width_profile);
            ensure_spaces(
                &mut self.continuation,
                continuation_width,
                document.resources_mut(),
            )?;
            let available = SUMMARY_WRAP_WIDTH.saturating_sub(continuation_width).max(1);
            document.push_wrapped_prefixed_line_with(
                &self.prefix,
                &self.continuation[..continuation_width],
                SUMMARY_WRAP_WIDTH,
                |line| render(line, available),
            )
        })();
        self.prefix.truncate(saved_len);
        result
    }
}

pub(crate) fn push_wrapped_prefixed_line(
    document: &mut BudgetedTextDocument,
    prefix: &str,
    options: &AsciiRenderOptions,
    render: impl Fn(&mut BudgetedWrappedText<'_>, usize) -> Result<()>,
) -> Result<()> {
    let continuation_width = display_width_with_profile(prefix, options.terminal_width_profile);
    let mut continuation = String::new();
    ensure_spaces(
        &mut continuation,
        continuation_width,
        document.resources_mut(),
    )?;
    let available = SUMMARY_WRAP_WIDTH.saturating_sub(continuation_width).max(1);
    document.push_wrapped_prefixed_line_with(
        prefix,
        &continuation[..continuation_width],
        SUMMARY_WRAP_WIDTH,
        |line| render(line, available),
    )
}

fn ensure_spaces(buf: &mut String, width: usize, resources: &ResourceContext) -> Result<()> {
    resources.charge_layout_work(width.max(1))?;
    if buf.len() < width {
        let additional = width - buf.len();
        buf.try_reserve(additional)
            .map_err(|_| layout_allocation_error())?;
        for _ in 0..additional {
            buf.push(' ');
        }
    }
    Ok(())
}

fn layout_allocation_error() -> AsciiError {
    AsciiError::AllocationFailed {
        phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
    }
}
