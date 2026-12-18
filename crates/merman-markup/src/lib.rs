#![forbid(unsafe_code)]
//! Shared Mermaid markup safety, URL normalization, CSS structure, and color operations.
//!
//! Source ingestion and output owners use the same algorithms and retain their own admission,
//! operation budgets, and error routing. This package does not parse Mermaid source or render SVG.

#[cfg(feature = "html")]
mod generated;
#[cfg(feature = "plain-text")]
pub mod plain;
#[cfg(feature = "html")]
pub mod sanitize;
pub mod style;
#[cfg(feature = "color")]
pub mod theme_color;
#[cfg(feature = "url")]
pub mod url;

/// Returns whether an already-decoded navigation URL is strictly relative.
///
/// Matches RFC 3986 relative-reference rules while also rejecting whitespace, control
/// characters, BOM, backslashes, protocol-relative prefixes (`//`), and `about:blank`.
/// Kept feature-free so `merman-render-core/html` does not pull in `dep:url`.
pub fn is_relative_navigation_url(url: &str) -> bool {
    if url.is_empty()
        || url.starts_with("//")
        || url.eq_ignore_ascii_case("about:blank")
        || url
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || ch == '\u{feff}' || ch == '\\')
    {
        return false;
    }
    for byte in url.bytes() {
        match byte {
            b'/' | b'?' | b'#' => return true,
            b':' => return false,
            _ => {}
        }
    }
    true
}
