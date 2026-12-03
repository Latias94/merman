use merman_core_preprocess::scan::{ScanStep, TokenScanner};
use merman_model::{OperationControl, SourceSpan};

mod actor;
mod scanner;

use scanner::SequenceScanner;

#[cfg(test)]
use actor::HALF_ARROW_TYPES;

/// A terminal with its original lexer payload.
#[derive(Debug, Clone)]
pub enum Tok {
    Newline,

    SequenceDiagram,
    Participant,
    ActorKw,
    Create,
    Destroy,
    As,

    Box,
    End,

    Loop,
    Rect,
    Opt,
    Alt,
    Else,
    Par,
    ParOver,
    And,
    Critical,
    Option,
    Break,

    Note,
    LeftOf,
    RightOf,
    Over,

    Links,
    Link,
    Properties,
    Details,

    Autonumber,
    Off,

    Activate,
    Deactivate,

    Comma,
    Plus,
    Minus,
    Central,

    Num(f64),
    Actor(String),
    Text(String),
    RestOfLine(String),
    SignalType(i32),
    Config(String),

    Title(String),
    CompatTitle(String),
    AccTitle(String),
    AccDescr(String),
    AccDescrMultiline(String),
}

/// A lexical error in the supplied input's byte coordinates.
#[derive(Debug, Clone)]
pub struct LexError {
    pub message: String,
    pub span: SourceSpan,
}

/// A terminal with its start and end byte offsets, or a lexical error.
pub type SequenceLexicalEvent = Result<(usize, Tok, usize), LexError>;

pub(super) struct Lexer<'input> {
    scanner: SequenceScanner<'input>,
}

impl<'input> Lexer<'input> {
    #[cfg(test)]
    pub(super) fn new(input: &'input str) -> Self {
        Self::with_control(input, &OperationControl::new())
    }

    pub(super) fn with_control(input: &'input str, control: &OperationControl) -> Self {
        Self {
            scanner: SequenceScanner::new(input, control.clone()),
        }
    }
}

impl TokenScanner for Lexer<'_> {
    type Event = SequenceLexicalEvent;

    fn scan_step(&mut self) -> ScanStep<Self::Event> {
        self.scanner.scan_step()
    }
}

#[cfg(test)]
impl Iterator for Lexer<'_> {
    type Item = SequenceLexicalEvent;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_token()
    }
}

#[cfg(test)]
mod tests {
    use super::{HALF_ARROW_TYPES, Lexer, Tok};
    use merman_model::SourceSpan;

    #[test]
    fn declaration_alias_uses_only_the_first_whitespace_run() {
        for (declaration, id, alias) in [
            (
                "participant Alice as Alice Smith",
                "Alice",
                Some("Alice Smith"),
            ),
            (
                "AcToR 雪\u{feff}\u{2003}AS\u{a0}表示名",
                "雪",
                Some("表示名"),
            ),
            ("participant A aS Display", "A", Some("Display")),
            ("actor A As Display", "A", Some("Display")),
            ("actor Multi word name   ", "Multi word name", None),
            ("participant A B as Display  ", "A B as Display", None),
            ("actor A aside  ", "A aside", None),
            ("actor A\u{85}as 名", "A\u{85}as 名", None),
        ] {
            for newline in ["\n", "\r\n"] {
                let source = format!("{declaration}{newline}actor Next");
                let tokens: Vec<_> = Lexer::new(&source).collect::<Result<_, _>>().unwrap();
                let start = declaration.find(' ').unwrap() + 1;
                assert!(
                    matches!(&tokens[1], (from, Tok::Actor(text), to)
                    if *from == start && text == id && *to == start + id.len()),
                    "{source:?}"
                );
                let newline_index = if let Some(alias) = alias {
                    assert!(matches!(tokens[2].1, Tok::As), "{source:?}");
                    assert!(
                        matches!(&tokens[3].1, Tok::RestOfLine(text) if text == alias),
                        "{source:?}"
                    );
                    4
                } else {
                    2
                };
                let lf = declaration.len() + newline.len() - 1;
                assert!(
                    matches!(tokens[newline_index], (from, Tok::Newline, to)
                    if from == lf && to == lf + 1),
                    "{source:?}"
                );
                assert!(matches!(&tokens[newline_index + 2].1, Tok::Actor(text) if text == "Next"));
            }
        }
    }

    #[test]
    fn declaration_scan_scales_with_name_and_trailing_spaces() {
        use std::time::{Duration, Instant};

        let elapsed = |size| {
            let id = "X".repeat(size);
            let source = format!("participant {id}{}\n", " ".repeat(size));
            (0..3)
                .map(|_| {
                    let mut lexer = Lexer::new(&source);
                    assert!(matches!(lexer.next().unwrap().unwrap().1, Tok::Participant));
                    let start = Instant::now();
                    let (from, token, to) = lexer.next().unwrap().unwrap();
                    let duration = start.elapsed();
                    assert!(matches!(token, Tok::Actor(text) if text == id));
                    assert_eq!((from, to), (12, 12 + size));
                    assert!(matches!(lexer.next().unwrap().unwrap().1, Tok::Newline));
                    duration
                })
                .min()
                .unwrap()
        };
        let small = elapsed(2_048);
        let large = elapsed(16_384);
        assert!(
            large < small * 24 + Duration::from_millis(10),
            "{small:?} -> {large:?}"
        );
    }

    #[test]
    fn empty_percent_comments_preserve_statement_boundaries() {
        for newline in ["\n", "\r\n"] {
            for comment in ["%%", "  %%", "%% comment", "# comment", "é%% comment"] {
                let input = format!(
                    "sequenceDiagram{newline}{comment}{newline}participant A{newline}{comment}"
                );
                let tokens: Vec<_> = Lexer::new(&input)
                    .map(|event| event.expect("comment or statement token").1)
                    .collect();
                assert_eq!(
                    tokens.iter().filter(|t| matches!(t, Tok::Newline)).count(),
                    3,
                    "{input:?}"
                );
                assert!(
                    tokens
                        .iter()
                        .any(|t| matches!(t, Tok::Actor(id) if id == "A"))
                );
            }
        }
    }

    #[test]
    fn invalid_config_does_not_repeat_without_consuming_input() {
        let mut lexer = Lexer::new("@{}");
        assert!(lexer.next().unwrap().is_err());
        assert!(lexer.take(8).count() < 8);
    }

    #[test]
    fn unterminated_actor_config_emits_one_error_and_stops_at_eof() {
        let input = "sequenceDiagram\nparticipant A@{ type: boundary\nparticipant B";
        let mut lexer = Lexer::new(input);
        let error = lexer
            .by_ref()
            .take(8)
            .find_map(Result::err)
            .expect("unterminated actor config diagnostic");
        assert_eq!(
            error.span,
            SourceSpan::new(input.find("@{").unwrap(), input.len())
        );
        assert!(
            lexer.next().is_none(),
            "unclosed config consumes its remaining body"
        );
    }

    fn token_trace(input: &str) -> Vec<(usize, &'static str, usize)> {
        Lexer::new(input)
            .map(|event| {
                let (start, token, end) = event.expect("sequence token");
                let name = match token {
                    Tok::AccDescrMultiline(_) => "accDescrMultiline",
                    Tok::Newline => "newline",
                    Tok::Participant => "participant",
                    _ => "other",
                };
                (start, name, end)
            })
            .collect()
    }

    fn boundary_after_accessibility(input: &str) -> (usize, &'static str, usize) {
        let trace = token_trace(input);
        let accessibility = trace
            .iter()
            .position(|(_, name, _)| *name == "accDescrMultiline")
            .expect("multiline accessibility token");
        trace[accessibility + 1]
    }

    #[test]
    fn multiline_accessibility_only_synthesizes_required_statement_boundaries() {
        let ordinary = "sequenceDiagram\naccDescr {desc}\nparticipant A";
        let physical_newline = ordinary.find("}\n").expect("closing brace") + 1;
        assert_eq!(
            boundary_after_accessibility(ordinary),
            (physical_newline, "newline", physical_newline + 1)
        );

        let same_line = "sequenceDiagram\naccDescr {desc} participant A";
        let closing = same_line.find('}').expect("closing brace") + 1;
        assert_eq!(
            boundary_after_accessibility(same_line),
            (closing, "newline", closing)
        );

        let eof = "sequenceDiagram\naccDescr {desc}";
        assert_eq!(
            boundary_after_accessibility(eof),
            (eof.len(), "newline", eof.len())
        );
    }

    #[test]
    fn lexes_all_upstream_half_arrow_variants() {
        for (arrow, expected_type) in HALF_ARROW_TYPES {
            for input in [
                format!("A {arrow} B: message"),
                format!("A{arrow}B: message"),
                format!("顧客{arrow}サーバー: message"),
            ] {
                let signal_types: Vec<_> = Lexer::new(&input)
                    .map(|event| event.expect("sequence token").1)
                    .filter_map(|token| match token {
                        Tok::SignalType(signal_type) => Some(signal_type),
                        _ => None,
                    })
                    .collect();

                assert_eq!(signal_types, vec![expected_type], "{input}");
            }
        }
    }
}
