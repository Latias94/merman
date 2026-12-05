use serde::{Deserialize, Serialize};

/// Optional source-language capabilities required by authored Mermaid constructs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SourceCapability {
    RichHtml,
    Links,
    CssStyles,
    SourceConfig,
}

impl SourceCapability {
    pub const fn id(self) -> &'static str {
        match self {
            Self::RichHtml => "rich-html",
            Self::Links => "links",
            Self::CssStyles => "css-styles",
            Self::SourceConfig => "source-config",
        }
    }
}

impl std::fmt::Display for SourceCapability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "source capability `{}` is not compiled into this artifact",
            self.id()
        )
    }
}

/// Family parser failure with optional source capability admission.
#[doc(hidden)]
#[derive(Debug)]
#[non_exhaustive]
pub enum SourceParseFailure<E> {
    Parse(E),
    UnsupportedCapability { capability: SourceCapability },
}

impl<E> SourceParseFailure<E> {
    pub fn into_parse_error(self) -> Result<E, SourceCapability> {
        match self {
            Self::Parse(error) => Ok(error),
            Self::UnsupportedCapability { capability } => Err(capability),
        }
    }

    pub fn map_parse<F>(self, project: impl FnOnce(E) -> F) -> SourceParseFailure<F> {
        match self {
            Self::Parse(error) => SourceParseFailure::Parse(project(error)),
            Self::UnsupportedCapability { capability } => {
                SourceParseFailure::UnsupportedCapability { capability }
            }
        }
    }

    /// Projects into an older parser API that reports semantic errors as messages.
    pub fn into_legacy(self, unsupported: impl FnOnce(String) -> E) -> E {
        match self {
            Self::Parse(error) => error,
            Self::UnsupportedCapability { capability } => unsupported(capability.to_string()),
        }
    }
}

/// Byte offsets into diagram source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceSpan {
    pub start: usize,
    pub end: usize,
}

impl SourceSpan {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}
