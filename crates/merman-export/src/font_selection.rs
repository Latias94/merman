//! Shared family and glyph selection over classification retained from admitted font bytes.

use std::collections::BTreeMap;
use usvg::fontdb::{Database, FaceInfo, Family, ID, Query, Stretch, Style, Weight};

#[cfg(feature = "native-fonts")]
use fonttide::{FontClassification as FaceClass, coverage::covers_character};

#[cfg(all(
    feature = "native-fonts",
    test,
    any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    )
))]
fn classify(bytes: &[u8], index: u32) -> FaceClass {
    ttf_parser::Face::parse(bytes, index)
        .as_ref()
        .map(fonttide::coverage::classify)
        .unwrap_or_default()
}

#[cfg(not(feature = "native-fonts"))]
#[derive(Clone, Copy, Default)]
enum FaceClass {
    LastResort,
    SymbolEncoding,
    Symbolic,
    Monospace,
    Serif,
    Sans,
    #[default]
    Unclassified,
}

#[cfg(not(feature = "native-fonts"))]
impl FaceClass {
    fn allows_implicit_text(self) -> bool {
        !matches!(
            self,
            Self::SymbolEncoding | Self::Symbolic | Self::LastResort
        )
    }
}

#[derive(Clone, Default)]
pub(crate) struct FontSelectionPolicy {
    classes: BTreeMap<ID, FaceClass>,
}

impl FontSelectionPolicy {
    #[cfg(all(
        any(
            feature = "png",
            feature = "jpeg",
            feature = "pdf",
            feature = "outlined-svg"
        ),
        test
    ))]
    pub(crate) fn from_database(database: &Database) -> Self {
        let mut policy = Self::default();
        for face in database.faces() {
            policy.admit(face.id, database, face.id);
        }
        policy
    }

    /// Capture classification before bounded discovery releases the source bytes.
    #[cfg(any(
        not(feature = "native-fonts"),
        all(
            test,
            any(
                feature = "png",
                feature = "jpeg",
                feature = "pdf",
                feature = "outlined-svg"
            )
        )
    ))]
    pub(crate) fn admit(&mut self, id: ID, database: &Database, source_id: ID) {
        let class = database
            .with_face_data(source_id, classify)
            .unwrap_or_default();
        self.classes.insert(id, class);
    }

    #[cfg(feature = "native-fonts")]
    pub(crate) fn admit_resolved(&mut self, id: ID, face: &fonttide::ResolvedFace) {
        self.classes.insert(id, face.metadata().classification);
    }

    pub(crate) fn allows_implicit(&self, id: ID) -> bool {
        self.classes
            .get(&id)
            .is_some_and(|class| class.allows_implicit_text())
    }

    pub(crate) fn configure_generics(&self, database: &mut Database) {
        for family in [
            Family::SansSerif,
            Family::Serif,
            Family::Monospace,
            Family::Cursive,
            Family::Fantasy,
        ] {
            let selected = self
                .query_generic(
                    database,
                    family,
                    Weight::NORMAL,
                    Stretch::Normal,
                    Style::Normal,
                )
                .and_then(|id| database.face(id))
                .and_then(face_family_name)
                .unwrap_or_else(|| "__merman_no_implicit_text_font__".to_owned());
            match family {
                Family::SansSerif => database.set_sans_serif_family(selected),
                Family::Serif => database.set_serif_family(selected),
                Family::Monospace => database.set_monospace_family(selected),
                Family::Cursive => database.set_cursive_family(selected),
                Family::Fantasy => database.set_fantasy_family(selected),
                Family::Name(_) => unreachable!(),
            }
        }
    }

    pub(crate) fn default_family(&self, database: &Database) -> Option<String> {
        [Family::SansSerif, Family::Serif]
            .into_iter()
            .find_map(|family| {
                self.query_generic(
                    database,
                    family,
                    Weight::NORMAL,
                    Stretch::Normal,
                    Style::Normal,
                )
            })
            .and_then(|id| database.face(id))
            .and_then(face_family_name)
    }

    fn query_generic(
        &self,
        database: &Database,
        family: Family<'_>,
        weight: Weight,
        stretch: Stretch,
        style: Style,
    ) -> Option<ID> {
        if let Some(id) = query_font_family(database, family, weight, stretch, style)
            .filter(|id| self.allows_implicit(*id))
        {
            return Some(id);
        }
        let compatible = |face: &FaceInfo| match family {
            Family::Serif => {
                !face.monospaced && matches!(self.classes.get(&face.id), Some(FaceClass::Serif))
            }
            Family::SansSerif => {
                !face.monospaced && matches!(self.classes.get(&face.id), Some(FaceClass::Sans))
            }
            Family::Monospace => {
                face.monospaced || matches!(self.classes.get(&face.id), Some(FaceClass::Monospace))
            }
            _ => true,
        };
        let face = database
            .faces()
            .find(|face| self.allows_implicit(face.id) && compatible(face))
            .or_else(|| {
                if matches!(family, Family::Serif | Family::SansSerif) {
                    database.faces().find(|face| {
                        self.allows_implicit(face.id)
                            && !face.monospaced
                            && matches!(self.classes.get(&face.id), Some(FaceClass::Unclassified))
                    })
                } else {
                    None
                }
            })
            .or_else(|| database.faces().find(|face| self.allows_implicit(face.id)))?;
        face.families
            .first()
            .and_then(|(name, _)| {
                query_font_family(database, Family::Name(name), weight, stretch, style)
                    .filter(|id| self.allows_implicit(*id))
            })
            .or(Some(face.id))
    }

    pub(crate) fn requested(&self, font: &usvg::Font, database: &Database) -> Option<ID> {
        let weight = Weight(font.weight());
        let stretch = font.stretch().into();
        let style = font.style().into();
        font.families().iter().find_map(|family| match family {
            usvg::FontFamily::Named(name) => {
                query_named_font_family_case_insensitively(database, name, weight, stretch, style)
            }
            usvg::FontFamily::Serif => {
                self.query_generic(database, Family::Serif, weight, stretch, style)
            }
            usvg::FontFamily::SansSerif => {
                self.query_generic(database, Family::SansSerif, weight, stretch, style)
            }
            usvg::FontFamily::Cursive => {
                self.query_generic(database, Family::Cursive, weight, stretch, style)
            }
            usvg::FontFamily::Fantasy => {
                self.query_generic(database, Family::Fantasy, weight, stretch, style)
            }
            usvg::FontFamily::Monospace => {
                self.query_generic(database, Family::Monospace, weight, stretch, style)
            }
        })
    }

    pub(crate) fn fallback(&self, font: &usvg::Font, database: &Database) -> Option<ID> {
        let weight = Weight(font.weight());
        let stretch = font.stretch().into();
        let style = font.style().into();
        // Preserve usvg's serif fallback after exhausting the authored family stack.
        self.query_generic(database, Family::Serif, weight, stretch, style)
    }

    fn face_covers_character(&self, id: ID, character: char, database: &Database) -> bool {
        // Query only the requested character directly over shared/verified backing bytes,
        // avoiding full-cmap enumeration (including wide Format 13 ranges) and cross-export
        // staleness while still reusing usvg's metadata-verified font byte cache.
        if let Some((source, face_index)) = database.face_source(id)
            && let Some(data) = usvg::load_shared_font_source(&source)
        {
            return ttf_parser::Face::parse((*data).as_ref(), face_index)
                .ok()
                .is_some_and(|face| covers_character(&face, character));
        }
        database
            .with_face_data(id, |bytes, index| {
                ttf_parser::Face::parse(bytes, index)
                    .ok()
                    .is_some_and(|face| covers_character(&face, character))
            })
            .unwrap_or(false)
    }

    pub(crate) fn glyph_fallback(
        &self,
        character: char,
        excluded: &[ID],
        database: &Database,
    ) -> Option<ID> {
        let base = database.face(*excluded.first()?)?;
        database.faces().find_map(|face| {
            // Preserve usvg's ordering and style matching, with the same text-suitability
            // gate as implicit family selection. Named symbol requests bypass this path.
            if excluded.contains(&face.id)
                || !self.allows_implicit(face.id)
                || !fallback_style_matches(base, face)
            {
                return None;
            }
            self.face_covers_character(face.id, character, database)
                .then_some(face.id)
        })
    }
}

pub(crate) fn fallback_style_matches(base: &FaceInfo, face: &FaceInfo) -> bool {
    base.style == face.style || base.weight == face.weight || base.stretch == face.stretch
}

#[cfg(not(feature = "native-fonts"))]
pub(crate) fn covers_character(face: &ttf_parser::Face<'_>, character: char) -> bool {
    face.tables()
        .cmap
        .is_some_and(|cmap| cmap_covers_character(cmap, face.number_of_glyphs(), character))
}

#[cfg(not(feature = "native-fonts"))]
pub(crate) fn cmap_covers_character(
    cmap: ttf_parser::cmap::Table<'_>,
    num_glyphs: u16,
    character: char,
) -> bool {
    cmap.subtables.into_iter().any(|table| {
        table.is_unicode()
            && table
                .glyph_index(u32::from(character))
                .is_some_and(|glyph| glyph.0 != 0 && glyph.0 < num_glyphs)
    })
}

#[cfg(test)]
#[test]
fn cmap_notdef_is_not_fallback_coverage() {
    let face =
        ttf_parser::Face::parse(include_bytes!("../tests/fonts/Cousine-Regular.ttf"), 0).unwrap();
    // The format 4 sentinel maps to glyph zero, which is not a real fallback glyph.
    assert_eq!(face.glyph_index('\u{ffff}'), Some(ttf_parser::GlyphId(0)));
    assert!(!covers_character(&face, '\u{ffff}'));
    assert!(covers_character(&face, 'A'));
}

#[cfg(not(feature = "native-fonts"))]
fn classify(bytes: &[u8], index: u32) -> FaceClass {
    let Ok(face) = ttf_parser::Face::parse(bytes, index) else {
        return FaceClass::Unclassified;
    };
    let class = classify_family(&face);
    if class.allows_implicit_text() && !face.is_monospaced() && has_fixed_latin_advances(&face) {
        FaceClass::Monospace
    } else {
        class
    }
}

#[cfg(not(feature = "native-fonts"))]
fn has_fixed_latin_advances(face: &ttf_parser::Face<'_>) -> bool {
    let mut expected = None;
    for character in b' '..=b'~' {
        let Some(advance) = face
            .glyph_index(char::from(character))
            .filter(|glyph| glyph.0 != 0)
            .and_then(|glyph| face.glyph_hor_advance(glyph))
            .filter(|advance| *advance != 0)
        else {
            return false;
        };
        if expected.is_some_and(|expected| expected != advance) {
            return false;
        }
        expected = Some(advance);
    }
    true
}

#[cfg(not(feature = "native-fonts"))]
fn classify_family(face: &ttf_parser::Face<'_>) -> FaceClass {
    let table = |tag| face.raw_face().table(ttf_parser::Tag::from_bytes(tag));
    classify_tables(table(b"head"), table(b"OS/2"), face.tables().cmap)
}

#[cfg(not(feature = "native-fonts"))]
fn classify_tables(
    head: Option<&[u8]>,
    os2: Option<&[u8]>,
    cmap: Option<ttf_parser::cmap::Table<'_>>,
) -> FaceClass {
    // OpenType head.flags bit 14 marks generic code-point-range placeholders,
    // whose nonzero cmap glyphs do not establish readable character coverage.
    // https://learn.microsoft.com/en-us/typography/opentype/spec/head
    if head.is_some_and(is_last_resort_head) {
        return FaceClass::LastResort;
    }
    if cmap.is_some_and(|cmap| {
        cmap.subtables.into_iter().any(|subtable| {
            subtable.platform_id == ttf_parser::PlatformId::Windows && subtable.encoding_id == 0
        }) && !cmap
            .subtables
            .into_iter()
            .any(|subtable| subtable.is_unicode())
    }) {
        return FaceClass::SymbolEncoding;
    }
    let Some(os2) = os2 else {
        return FaceClass::Unclassified;
    };
    // OpenType OS/2 sFamilyClass and PANOSE bFamilyType/bSerifStyle have fixed offsets.
    let family = os2.get(30).copied().unwrap_or_default();
    let panose = os2.get(32).copied().unwrap_or_default();
    if family == 12 || panose == 5 {
        return FaceClass::Symbolic;
    }
    let serif = os2.get(33).copied().unwrap_or_default();
    if (1..=7).contains(&family) || (panose == 2 && (2..=10).contains(&serif)) {
        FaceClass::Serif
    } else if family == 8 || (panose == 2 && (11..=15).contains(&serif)) {
        FaceClass::Sans
    } else {
        FaceClass::Unclassified
    }
}

#[cfg(not(feature = "native-fonts"))]
pub(crate) fn is_last_resort_head(head: &[u8]) -> bool {
    head.get(16).is_some_and(|flags| flags & 0x40 != 0)
}

pub(crate) fn query_named_font_family_case_insensitively(
    database: &Database,
    name: &str,
    weight: Weight,
    stretch: Stretch,
    style: Style,
) -> Option<ID> {
    // usvg represents an unresolved default as an empty Named family.
    if name.is_empty() {
        return None;
    }
    query_font_family(database, Family::Name(name), weight, stretch, style).or_else(|| {
        let canonical = database
            .faces()
            .flat_map(|face| &face.families)
            .map(|(name, _)| name)
            .find(|family| unicase::eq(family.as_str(), name))?;
        query_font_family(database, Family::Name(canonical), weight, stretch, style)
    })
}

pub(crate) fn query_font_family(
    database: &Database,
    family: Family<'_>,
    weight: Weight,
    stretch: Stretch,
    style: Style,
) -> Option<ID> {
    database.query(&Query {
        families: &[family],
        weight,
        stretch,
        style,
    })
}

pub(crate) fn face_family_name(face: &FaceInfo) -> Option<String> {
    face.families
        .iter()
        .find(|(_, language)| *language == usvg::fontdb::Language::English_UnitedStates)
        .or_else(|| face.families.first())
        .map(|(family, _)| family.clone())
}

#[cfg(all(test, feature = "bundled-fonts"))]
#[test]
fn face_coverage_direct_lookup_matches_ttf_parser_cmap() {
    let bytes = include_bytes!("../assets/fonts/Cousine-Regular.ttf");
    let mut database = Database::new();
    database.load_font_data(bytes.to_vec());
    let policy = FontSelectionPolicy::from_database(&database);
    let face_id = database.faces().next().expect("bundled face loaded").id;
    let face = ttf_parser::Face::parse(bytes, 0).expect("bundled Cousine parses");
    for ch in [
        'A', 'z', '0', ' ', '—', '✓', '中', '日', '😀', '\u{0000}', '\u{0378}',
    ] {
        assert_eq!(
            policy.face_covers_character(face_id, ch, &database),
            covers_character(&face, ch),
            "coverage mismatch for U+{:04X}",
            u32::from(ch)
        );
    }
    assert!(policy.face_covers_character(face_id, 'A', &database));
    assert!(!policy.face_covers_character(face_id, '中', &database));
}
