use super::*;
use crate::{
    AsciiColorMode, AsciiColorRole, AsciiError, AsciiRenderOptions as Options,
    AsciiResourceLimitId as Limit, AsciiResourcePolicy, TerminalWidthProfile, canvas::Canvas,
    reading::ReadingDoc, resource::ResourceContext,
};
use merman_model::{OperationControl, OperationPhase};

fn resources() -> ResourceContext {
    ResourceContext::new(AsciiResourcePolicy::unbounded())
}
fn limited(limit: Limit, value: usize) -> ResourceContext {
    ResourceContext::new(
        AsciiResourcePolicy::unbounded()
            .with_limit(limit, value)
            .unwrap(),
    )
}

#[test]
fn glyphs_and_titles_are_single_cell_under_each_profile() {
    let resources = resources();
    assert_eq!(
        top_border("Title", 14, false, &Options::unicode(), &resources).unwrap(),
        "┌─── Title ──┐"
    );
    for options in [
        Options::ascii(),
        Options::unicode().with_terminal_width_profile(TerminalWidthProfile::Cjk),
    ] {
        let glyphs = Glyphs::new(&options);
        assert!(format!("{glyphs:?}").is_ascii());
        let title = top_border("中文", 10, true, &options, &resources).unwrap();
        assert_eq!(width(&title, &options), 10);
        assert_eq!(title, "+- 中文 -+");
    }
}

#[test]
fn labels_preserve_clusters_and_fit_narrow_columns() {
    let options = Options::unicode();
    let resources = resources();
    assert_eq!(
        wrap("e\u{301}界👩‍💻", 2, &options, &resources).unwrap(),
        ["e\u{301}", "界", "👩‍💻"]
    );
    assert_eq!(truncate("界abcd", 3, &options, &resources).unwrap(), "界…");
    assert_eq!(
        truncate("abcd", 3, &Options::ascii(), &resources).unwrap(),
        "..."
    );
    assert_eq!(truncate("abc", 3, &options, &resources).unwrap(), "abc");
    assert!(wrap("界", 1, &options, &resources).is_err());
    assert!(wrap("", 0, &options, &resources).is_err());
    assert_eq!(Alignment::Center.offset(7, 2), 2);
    assert_eq!(
        wrap(" abc界", 4, &options, &resources).unwrap(),
        [" ", "abc", "界"]
    );
}

#[test]
fn placement_reserves_labels_inside_the_frame() {
    let area = CellRect::new(0, 0, 12, 5).inset(Insets {
        left: 1,
        right: 1,
        top: 1,
        bottom: 1,
    });
    let mut occupied = Vec::new();
    let anchor = CellPoint { x: 5, y: 2 };
    for _ in 0..2 {
        let rect = area
            .place_label(anchor, 4, 0, &mut occupied, &resources())
            .unwrap()
            .unwrap();
        assert_eq!(area.intersection(rect), Some(rect));
    }
    assert!(!occupied[0].overlaps(occupied[1]));
    assert_eq!(
        area.place_label(anchor, 4, 0, &mut occupied, &resources())
            .unwrap(),
        None
    );
    assert!(
        area.place_label(anchor, 4, 1, &mut occupied, &resources())
            .unwrap()
            .is_some()
    );
}

#[test]
fn grid_balances_and_stacks() {
    let resources = resources();
    let grid = Grid::new(3, 4, 16, 1, None, &resources).unwrap();
    let widths: Vec<_> = (0..3)
        .map(|index| grid.cell(index, 2, &resources).unwrap().width)
        .collect();
    assert_eq!(widths, [5, 5, 4]);
    let narrow = Grid::new(3, 4, 16, 1, Some(5), &resources).unwrap();
    assert_eq!(
        narrow.cell(2, 2, &resources).unwrap(),
        CellRect::new(0, 6, 5, 2)
    );
    assert!(narrow.cell(usize::MAX, 2, &resources).is_err());
}

#[test]
fn cards_share_canvas_and_encode_semantic_roles() {
    let resources = resources();
    let card = Card {
        title: Some("Title"),
        subtitle: Some("[Person]"),
        body: &["hello world"],
        badge: Some("live"),
        rounded: true,
        dividers: true,
        ..Default::default()
    };
    for mode in [
        AsciiColorMode::Plain,
        AsciiColorMode::Ansi16,
        AsciiColorMode::Ansi256,
        AsciiColorMode::TrueColor,
        AsciiColorMode::Html,
    ] {
        let options = Options::unicode().with_color_mode(mode);
        let plan = card.layout(10, &options, &resources).unwrap();
        let mut canvas = Canvas::new(10, plan.height());
        plan.draw(&mut canvas, CellPoint::default(), &resources)
            .unwrap();
        let text = canvas.finish_with_options(&options).unwrap();
        match mode {
            AsciiColorMode::Plain => assert_eq!(
                text,
                "╭────────╮\n│Title   │\n│[Person]│\n├────────┤\n│hello   │\n│world   │\n├────────┤\n│live    │\n╰────────╯\n"
            ),
            AsciiColorMode::Html => assert!(text.contains("font-weight:bold")),
            _ => assert!(text.contains("\x1b[1m") && text.contains("\x1b[0m")),
        }
    }
    assert!(
        card.layout(10, &Options::ascii(), &limited(Limit::MaxGridCells, 12))
            .is_err()
    );
}

#[test]
fn table_wraps_and_right_aligns_numbers() {
    let options = Options::unicode();
    let table = Table {
        columns: &[Column::text("Item"), Column::number("Qty")],
        rows: &[&["中文中文", "2"], &["ab", "123"]],
        header_divider: true,
    };
    assert_eq!(
        table.render(8, &options, &resources()).unwrap().finish(),
        "Item Qty\n────────\n中文   2\n中文    \nab   123\n"
    );
    assert!(table.render(3, &options, &resources()).is_err());
}

#[test]
fn zero_axes_and_extreme_domains_are_bounded() {
    let scale = Scale::new(10., -10.);
    assert_eq!(scale.zero(11), 5);
    assert_eq!(scale.ticks(5), [-10., -5., 0., 5., 10.]);
    assert_eq!(Scale::new(-10., -5.).zero(6), 5);
    assert_eq!(Scale::new(0., 0.).ticks(9), [0.]);
    let extreme = Scale::new(-f64::MAX, f64::MAX);
    assert_eq!(extreme.zero(11), 5);
    assert_eq!(extreme.cell(f64::NAN, 0), 0);
    assert!(
        extreme
            .ticks(usize::MAX)
            .iter()
            .all(|value| value.is_finite())
    );
    assert_eq!(TimeScale::new(i64::MIN, i64::MAX).cell(0, 5), 2);
    assert_eq!(TimeScale::new(100, 110).ticks(3), [100, 105, 110]);
    assert_eq!(TimeScale::new(100, 101).ticks(8), [100, 101]);
}

#[test]
fn bars_handle_sign_fraction_and_tiny_values() {
    let resources = resources();
    let mut canvas = Canvas::new(5, 3);
    let bar = Bar {
        direction: Direction::Horizontal,
        capacity: 3,
        maximum: 3.,
        fractional: true,
        role: AsciiColorRole::ChartSeries(0),
    };
    let origin = CellPoint { x: 2, y: 1 };
    assert_eq!(
        bar.draw(&mut canvas, origin, 0., &Options::unicode(), &resources)
            .unwrap(),
        0
    );
    bar.draw(&mut canvas, origin, -2., &Options::ascii(), &resources)
        .unwrap();
    bar.draw(
        &mut canvas,
        CellPoint { x: 3, y: 1 },
        1.5,
        &Options::unicode(),
        &resources,
    )
    .unwrap();
    let vertical = Bar {
        direction: Direction::Vertical,
        ..bar
    };
    vertical
        .draw(
            &mut canvas,
            CellPoint { x: 0, y: 2 },
            1e-10,
            &Options::unicode(),
            &resources,
        )
        .unwrap();
    assert_eq!(canvas.finish(), "     \n ##█▌\n▁    \n");
    assert_eq!(format_value(-0.), "0");
    assert_eq!(format_value(-12.50), "-12.5");
}

#[test]
fn legend_is_empty_until_disambiguation_is_needed() {
    let options = Options::ascii();
    let mut legend = Legend::new(&options, 12, &resources()).unwrap();
    legend.unresolved("x", "x").unwrap();
    assert_eq!(legend.finish().unwrap(), "");
    let mut legend = Legend::new(&options, 12, &resources()).unwrap();
    legend.unresolved("1", "Paris").unwrap();
    assert_eq!(legend.finish().unwrap(), "1  Paris");
}

#[test]
fn reading_keeps_authored_words_spaces_and_escapes_controls() {
    for options in [Options::ascii(), Options::unicode()] {
        let mut doc = ReadingDoc::new(&options, 22, &resources()).unwrap();
        doc.title("records  bytes=42").unwrap();
        let mut section = doc.section("People").unwrap();
        section.edge("A", "B").unwrap();
        section.detail("Name", "Ada").unwrap();
        section.item("\x1b[31m界").unwrap();
        let text = doc.finish().unwrap();
        assert!(text.starts_with("records  bytes=42\n\nPeople\n  A "));
        assert!(
            text.contains(if options.charset == crate::AsciiCharset::Ascii {
                "A -> B\n  Name - Ada"
            } else {
                "A → B\n  Name · Ada"
            })
        );
        assert!(!text.contains('\x1b'));
    }
    let options = Options::unicode();
    let mut doc = ReadingDoc::new(&options, 3, &resources()).unwrap();
    doc.line("a  b界").unwrap();
    assert_eq!(doc.finish().unwrap(), "a  \nb界");
}

#[test]
fn reading_checks_budget_and_cancellation() {
    let options = Options::unicode();
    for limit in [
        Limit::MaxOutputBytes,
        Limit::MaxDocumentCells,
        Limit::MaxLayoutWorkUnits,
        Limit::MaxGridCells,
    ] {
        let mut doc = ReadingDoc::new(&options, 1, &limited(limit, 2)).unwrap();
        assert!(doc.line("abc").is_err());
    }
    let control = OperationControl::new();
    let resources = resources().controlled(control.clone(), OperationPhase::Layout);
    let mut doc = ReadingDoc::new(&options, 10, &resources).unwrap();
    control.cancel();
    assert!(matches!(
        doc.line("cancelled"),
        Err(AsciiError::Cancelled(_))
    ));
}
