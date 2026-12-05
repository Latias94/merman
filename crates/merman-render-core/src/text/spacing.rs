use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HtmlTextSpacing {
    pub letters: f64,
    pub words: f64,
}

impl HtmlTextSpacing {
    pub fn advance(self, text: &str) -> f64 {
        let mut advance = 0.0;
        if self.letters != 0.0 {
            let letters = text
                .graphemes(true)
                .filter(|part| *part != "\u{00ad}")
                .count();
            advance += self.letters * letters as f64;
        }
        if self.words != 0.0 {
            let words = text
                .chars()
                .filter(|ch| {
                    matches!(
                        ch,
                        ' ' | '\u{00a0}' | '\u{1680}' | '\u{2000}'
                            ..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
                    )
                })
                .count();
            advance += self.words * words as f64;
        }
        advance
    }

    pub fn is_normal(self) -> bool {
        self == Self::default()
    }
}
