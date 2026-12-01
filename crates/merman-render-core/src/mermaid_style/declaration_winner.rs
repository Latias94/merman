use super::{ParsedStyleDeclaration, visit_parsed_style_declarations};

/// Resolve an ordered SVG style against the longhands required by a paint consumer.
/// The observer can check other declarations for effects on the painted geometry.
pub fn parse_authored_style<'a, const N: usize>(
    source: &'a str,
    longhands: [&str; N],
    mut observe: impl FnMut(&ParsedStyleDeclaration<'a>),
) -> [Option<CssDeclarationWinner<'a>>; N] {
    let mut winners = [None; N];
    visit_parsed_style_declarations(source, |declaration| {
        observe(&declaration);
        for (property, winner) in longhands.into_iter().zip(&mut winners) {
            CssDeclarationWinner::observe(winner, property, &declaration);
        }
    });
    winners
}

/// A longhand's winning declaration within one ordered list at the same origin and specificity.
#[derive(Clone, Copy, Debug)]
pub struct CssDeclarationWinner<'a> {
    property_css: Option<&'a str>,
    value: &'a str,
    important: bool,
    kind: ValueKind,
}

#[derive(Clone, Copy, Debug)]
enum ValueKind {
    Specified,
    Initial,
    Inherited,
    Unset,
    Unresolved,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CssCascadedValue<'a> {
    Specified(&'a str),
    Initial,
    Inherited,
    Unresolved,
}

impl<'a> CssDeclarationWinner<'a> {
    /// Observe a longhand or an applicable `all` declaration. Later declarations of equal
    /// importance win. The caller handles property-specific validation and other shorthands.
    pub fn observe(
        winner: &mut Option<Self>,
        property: &str,
        declaration: &ParsedStyleDeclaration<'a>,
    ) {
        if winner.is_some_and(|prior| prior.important && !declaration.important()) {
            return;
        }
        let property_css = match declaration.property() {
            name if name == property => Some(declaration.property_css()),
            "all"
                if !property.starts_with("--")
                    && !matches!(property, "direction" | "unicode-bidi") =>
            {
                None
            }
            _ => return,
        };
        let kind = match declaration.analysis().single_ident() {
            Some("initial") => ValueKind::Initial,
            Some("inherit") => ValueKind::Inherited,
            Some("unset") => ValueKind::Unset,
            Some("revert" | "revert-layer") => ValueKind::Unresolved,
            _ if declaration.analysis().has_dynamic_reference_function() => ValueKind::Unresolved,
            _ if property_css.is_some() => ValueKind::Specified,
            _ => return,
        };
        *winner = Some(Self {
            property_css,
            value: declaration.value(),
            important: declaration.important(),
            kind,
        });
    }

    /// Source spelling for a longhand winner. `None` means the winner came from `all`.
    pub const fn property_css(self) -> Option<&'a str> {
        self.property_css
    }

    pub const fn raw_value(self) -> &'a str {
        self.value
    }

    pub const fn important(self) -> bool {
        self.important
    }

    /// Resolve CSS-wide keywords as they apply to this property, leaving inherited and dynamic
    /// values to the caller's SVG context.
    pub const fn value(self, property_inherits: bool) -> CssCascadedValue<'a> {
        match self.kind {
            ValueKind::Specified => CssCascadedValue::Specified(self.value),
            ValueKind::Initial => CssCascadedValue::Initial,
            ValueKind::Inherited => CssCascadedValue::Inherited,
            ValueKind::Unset if property_inherits => CssCascadedValue::Inherited,
            ValueKind::Unset => CssCascadedValue::Initial,
            ValueKind::Unresolved => CssCascadedValue::Unresolved,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn winner<'a>(property: &str, source: &'a str) -> Option<CssDeclarationWinner<'a>> {
        let [winner] = parse_authored_style(source, [property], |_| {});
        winner
    }

    #[test]
    fn all_and_longhands_compete_in_order_and_by_importance() {
        use CssCascadedValue::{Initial, Specified};
        for (source, value, important) in [
            ("fill:red;all:initial", Initial, false),
            ("fill:red;all:initial;FiLl:blue", Specified("blue"), false),
            (
                "fill:red!important;all:initial;fill:blue",
                Specified("red"),
                true,
            ),
            (
                r"fill:red !important;ALL:in\69 tial !IMPORTANT",
                Initial,
                true,
            ),
            (
                "all:initial!important;fill:red!important",
                Specified("red"),
                true,
            ),
            ("all:initial!important;fill:red", Initial, true),
            ("fill:red;all:42 !important", Specified("red"), false),
        ] {
            let winner = winner("fill", source).unwrap();
            assert_eq!(
                (winner.value(true), winner.important()),
                (value, important),
                "{source}"
            );
        }
    }

    #[test]
    fn unset_distinguishes_inherited_and_noninherited_longhands() {
        use CssCascadedValue::{Inherited, Initial, Unresolved};
        let source = "fill:red;opacity:0;all:unset";
        assert_eq!(winner("fill", source).unwrap().value(true), Inherited);
        assert_eq!(winner("opacity", source).unwrap().value(false), Initial);
        for property in ["direction", "unicode-bidi", "--local"] {
            assert!(winner(property, source).is_none(), "{property}");
        }
        assert_eq!(
            winner("fill", "fill:red;all:var(--reset)")
                .unwrap()
                .value(true),
            Unresolved
        );
        assert_eq!(
            winner("fill", "fill:var(--paint, red)")
                .unwrap()
                .value(true),
            Unresolved
        );
    }
}
