#![cfg(all(
    feature = "svg",
    feature = "diagram-flowchart",
    feature = "layout-shoal"
))]

#[merman_rustdoc::merman(theme = "studio")]
/// Render with Merman's Theme v2 `studio` light/dark preset.
///
/// ```mermaid
/// flowchart LR
///   A[Studio] --> B[Docs]
/// ```
fn theme_v2_studio_diagram() {}

#[merman_rustdoc::merman(theme = "monograph", layout = "shoal", prefer_shoal = true)]
/// Render with Merman's Theme v2 `monograph` preset and explicit Shoal layout.
///
/// ```mermaid
/// flowchart TD
///   M[Monograph] --> S[Shoal]
/// ```
fn theme_v2_monograph_shoal_diagram() {}

#[merman_rustdoc::merman(theme = "blueprint", compat = "mermaid13")]
/// Render with a single-appearance Theme v2 preset and explicit Mermaid 13 compatibility.
///
/// ```mermaid
/// flowchart LR
///   B[Blueprint] --> C[Compat]
/// ```
fn theme_v2_single_appearance_diagram() {}

#[test]
fn v013_macro_options_expand_cleanly() {
    theme_v2_studio_diagram();
    theme_v2_monograph_shoal_diagram();
    theme_v2_single_appearance_diagram();
}
