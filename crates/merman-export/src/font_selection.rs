//! Shared family and glyph selection over classification retained from admitted font bytes.

use std::collections::BTreeMap;
use usvg::fontdb::{Database, FaceInfo, Family, ID, Query, Stretch, Style, Weight};

#[cfg(feature = "native-fonts")]
use fonttide::{FontClassification as FaceClass, coverage::covers_bytes};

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
    fonttide::coverage::classify_bytes(bytes, index).unwrap_or_default()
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
            return covers_bytes((*data).as_ref(), face_index, character);
        }
        database
            .with_face_data(id, |bytes, index| covers_bytes(bytes, index, character))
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
fn validate_minimal_sfnt_tables(face: &read_fonts::FontRef<'_>) -> Option<u16> {
    use read_fonts::{TableProvider, types::Version16Dot16};

    let head = face.head().ok()?;
    if !(16..=16384).contains(&head.units_per_em()) || !matches!(head.index_to_loc_format(), 0 | 1)
    {
        return None;
    }
    let _hhea = face.hhea().ok()?;
    let maxp = face.maxp().ok()?;
    if !matches!(
        maxp.version(),
        Version16Dot16::VERSION_0_5 | Version16Dot16::VERSION_1_0
    ) {
        return None;
    }
    let num_glyphs = maxp.num_glyphs();
    (num_glyphs > 0).then_some(num_glyphs)
}

#[cfg(not(feature = "native-fonts"))]
fn map_cmap_format2(data: &[u8], codepoint: u32) -> Option<u16> {
    let code_point = u16::try_from(codepoint).ok()?;
    let high_byte = usize::from(code_point >> 8);
    let low_byte = code_point & 0x00ff;
    const SUB_HEADER_KEYS_OFFSET: usize = 6;
    const SUB_HEADERS_OFFSET: usize = SUB_HEADER_KEYS_OFFSET + 256 * 2;
    const SUB_HEADER_SIZE: usize = 8;

    let keys_bytes = data.get(SUB_HEADER_KEYS_OFFSET..SUB_HEADERS_OFFSET)?;
    let mut max_sub_header_index = 0usize;
    for chunk in keys_bytes.as_chunks::<2>().0 {
        let idx = usize::from(u16::from_be_bytes(*chunk) / 8);
        if idx > max_sub_header_index {
            max_sub_header_index = idx;
        }
    }
    let sub_headers_count = max_sub_header_index.checked_add(1)?;
    let sub_headers_end =
        SUB_HEADERS_OFFSET.checked_add(sub_headers_count.checked_mul(SUB_HEADER_SIZE)?)?;
    if data.len() < sub_headers_end {
        return None;
    }

    let sub_header_index = if code_point < 0xff {
        0
    } else {
        let key_off = SUB_HEADER_KEYS_OFFSET + high_byte * 2;
        usize::from(u16::from_be_bytes(*data.get(key_off..key_off + 2)?.first_chunk()?) / 8)
    };
    let sh_off = SUB_HEADERS_OFFSET.checked_add(sub_header_index.checked_mul(SUB_HEADER_SIZE)?)?;
    let sh = data.get(sh_off..sh_off + SUB_HEADER_SIZE)?;
    let first_code = u16::from_be_bytes([sh[0], sh[1]]);
    let entry_count = u16::from_be_bytes([sh[2], sh[3]]);
    let id_delta = i16::from_be_bytes([sh[4], sh[5]]);
    let id_range_offset = u16::from_be_bytes([sh[6], sh[7]]);

    let range_end = first_code.checked_add(entry_count)?;
    if low_byte < first_code || low_byte >= range_end {
        return None;
    }
    let index_offset = usize::from(low_byte - first_code).checked_mul(2)?;
    let glyph_off = sh_off
        .checked_add(6)?
        .checked_add(usize::from(id_range_offset))?
        .checked_add(index_offset)?;
    let glyph_bytes = data.get(glyph_off..glyph_off + 2)?;
    let raw_glyph = u16::from_be_bytes([glyph_bytes[0], glyph_bytes[1]]);
    if raw_glyph == 0 {
        return None;
    }
    let mapped =
        u16::try_from((i32::from(raw_glyph) + i32::from(id_delta)).rem_euclid(65536)).ok()?;
    (mapped != 0).then_some(mapped)
}

#[cfg(not(feature = "native-fonts"))]
fn map_cmap_subtable_codepoint(
    subtable: &read_fonts::tables::cmap::CmapSubtable<'_>,
    codepoint: u32,
) -> Option<read_fonts::types::GlyphId> {
    use read_fonts::tables::cmap::CmapSubtable;

    match subtable {
        CmapSubtable::Format0(item) => item
            .map_codepoint(codepoint)
            .filter(|glyph| glyph.to_u32() != 0),
        CmapSubtable::Format2(item) => {
            map_cmap_format2(item.offset_data().as_bytes(), codepoint).map(Into::into)
        }
        other => other.map_codepoint(codepoint),
    }
}

#[cfg(not(feature = "native-fonts"))]
pub(crate) fn covers_bytes(bytes: &[u8], face_index: u32, character: char) -> bool {
    use read_fonts::{FontRef, TableProvider};

    let Ok(face) = FontRef::from_index(bytes, face_index) else {
        return false;
    };
    let Some(num_glyphs) = validate_minimal_sfnt_tables(&face) else {
        return false;
    };
    let Ok(cmap) = face.cmap() else {
        return false;
    };
    cmap_covers_character(cmap, num_glyphs, character)
}

#[cfg(not(feature = "native-fonts"))]
fn cmap_subtable_is_unicode(
    record: &read_fonts::tables::cmap::EncodingRecord,
    subtable: &read_fonts::tables::cmap::CmapSubtable<'_>,
) -> bool {
    use read_fonts::tables::cmap::{CmapSubtable, PlatformId};

    match record.platform_id() {
        PlatformId::Unicode => true,
        PlatformId::Windows if record.encoding_id() == 1 => true,
        PlatformId::Windows if record.encoding_id() == 10 => {
            matches!(
                subtable,
                CmapSubtable::Format12(_) | CmapSubtable::Format13(_)
            )
        }
        _ => false,
    }
}

#[cfg(not(feature = "native-fonts"))]
pub(crate) fn cmap_covers_character(
    cmap: read_fonts::tables::cmap::Cmap<'_>,
    num_glyphs: u16,
    character: char,
) -> bool {
    let num_glyphs = u32::from(num_glyphs);
    let cp = u32::from(character);
    let offset_data = cmap.offset_data();
    cmap.encoding_records().iter().any(|record| {
        record.subtable(offset_data).ok().is_some_and(|table| {
            cmap_subtable_is_unicode(record, &table)
                && map_cmap_subtable_codepoint(&table, cp)
                    .is_some_and(|glyph| glyph.to_u32() != 0 && glyph.to_u32() < num_glyphs)
        })
    })
}

#[cfg(test)]
#[test]
fn cmap_notdef_is_not_fallback_coverage() {
    use read_fonts::{FontRef, TableProvider};

    let bytes = include_bytes!("../tests/fonts/Cousine-Regular.ttf");
    let face = FontRef::from_index(bytes, 0).unwrap();
    // The format 4 sentinel maps to glyph zero, which is not a real fallback glyph.
    assert_eq!(
        face.cmap().unwrap().map_codepoint('\u{ffff}'),
        Some(read_fonts::types::GlyphId::NOTDEF)
    );
    assert!(!covers_bytes(bytes, 0, '\u{ffff}'));
    assert!(covers_bytes(bytes, 0, 'A'));
}

#[cfg(not(feature = "native-fonts"))]
fn classify(bytes: &[u8], index: u32) -> FaceClass {
    use read_fonts::{FontRef, TableProvider};

    let Ok(face) = FontRef::from_index(bytes, index) else {
        return FaceClass::Unclassified;
    };
    if validate_minimal_sfnt_tables(&face).is_none() {
        return FaceClass::Unclassified;
    }
    let class = classify_family(&face);
    let is_monospaced = face
        .post()
        .ok()
        .is_some_and(|post| post.is_fixed_pitch() != 0);
    if class.allows_implicit_text() && !is_monospaced && has_fixed_latin_advances(&face) {
        FaceClass::Monospace
    } else {
        class
    }
}

#[cfg(not(feature = "native-fonts"))]
fn has_fixed_latin_advances(face: &read_fonts::FontRef<'_>) -> bool {
    use read_fonts::TableProvider;

    let Ok(cmap) = face.cmap() else {
        return false;
    };
    let Ok(hmtx) = face.hmtx() else {
        return false;
    };
    let Ok(maxp) = face.maxp() else {
        return false;
    };
    let glyph_count = u32::from(maxp.num_glyphs());
    let offset_data = cmap.offset_data();
    let mut expected = None;
    for character in b' '..=b'~' {
        let cp = u32::from(character);
        let glyph = cmap.encoding_records().iter().find_map(|record| {
            let subtable = record.subtable(offset_data).ok()?;
            cmap_subtable_is_unicode(record, &subtable)
                .then(|| map_cmap_subtable_codepoint(&subtable, cp))
                .flatten()
        });
        let Some(advance) = glyph
            .filter(|glyph| glyph.to_u32() != 0 && glyph.to_u32() < glyph_count)
            .and_then(|glyph| hmtx.advance(glyph))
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
fn classify_family(face: &read_fonts::FontRef<'_>) -> FaceClass {
    use read_fonts::TableProvider;

    let table = |tag| {
        face.table_data(read_fonts::types::Tag::new(tag))
            .map(|data| data.as_bytes())
    };
    classify_tables(table(b"head"), table(b"OS/2"), face.cmap().ok())
}

#[cfg(not(feature = "native-fonts"))]
fn classify_tables(
    head: Option<&[u8]>,
    os2: Option<&[u8]>,
    cmap: Option<read_fonts::tables::cmap::Cmap<'_>>,
) -> FaceClass {
    use read_fonts::tables::cmap::PlatformId;

    // OpenType head.flags bit 14 marks generic code-point-range placeholders,
    // whose nonzero cmap glyphs do not establish readable character coverage.
    // https://learn.microsoft.com/en-us/typography/opentype/spec/head
    if head.is_some_and(is_last_resort_head) {
        return FaceClass::LastResort;
    }
    if cmap.is_some_and(|cmap| {
        let offset_data = cmap.offset_data();
        let has_symbol = cmap.encoding_records().iter().any(|record| {
            record.platform_id() == PlatformId::Windows
                && record.encoding_id() == 0
                && record.subtable(offset_data).is_ok()
        });
        let has_unicode = cmap.encoding_records().iter().any(|record| {
            record
                .subtable(offset_data)
                .ok()
                .is_some_and(|subtable| cmap_subtable_is_unicode(record, &subtable))
        });
        has_symbol && !has_unicode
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

pub(crate) struct FontKeyStore {
    database: std::sync::Arc<Database>,
    ids: Vec<ID>,
    keys: std::collections::HashMap<ID, usvg::FontKey>,
}

impl FontKeyStore {
    pub(crate) fn new(database: std::sync::Arc<Database>) -> Self {
        let ids: Vec<ID> = database.faces().map(|face| face.id).collect();
        let keys = ids
            .iter()
            .enumerate()
            .map(|(index, &id)| (id, usvg::FontKey(index as u64)))
            .collect();
        Self {
            database,
            ids,
            keys,
        }
    }

    pub(crate) fn database(&self) -> &Database {
        self.database.as_ref()
    }

    #[cfg(all(
        feature = "native-fonts",
        feature = "system-fonts",
        not(target_family = "wasm")
    ))]
    pub(crate) fn database_arc_mut(&mut self) -> &mut std::sync::Arc<Database> {
        &mut self.database
    }

    pub(crate) fn key_of(&self, id: ID) -> Option<usvg::FontKey> {
        self.keys.get(&id).copied()
    }

    #[cfg(all(
        feature = "native-fonts",
        feature = "system-fonts",
        not(target_family = "wasm")
    ))]
    pub(crate) fn key_for(&mut self, id: ID) -> usvg::FontKey {
        if let Some(&key) = self.keys.get(&id) {
            return key;
        }
        let key = usvg::FontKey(self.ids.len() as u64);
        self.ids.push(id);
        self.keys.insert(id, key);
        key
    }

    pub(crate) fn id(&self, key: usvg::FontKey) -> Option<ID> {
        self.ids.get(usize::try_from(key.0).ok()?).copied()
    }

    #[cfg(any(
        all(
            feature = "system-fonts",
            not(feature = "native-fonts"),
            not(target_family = "wasm")
        ),
        test
    ))]
    pub(crate) fn all_keys(&self) -> std::collections::BTreeSet<usvg::FontKey> {
        (0..self.ids.len())
            .map(|index| usvg::FontKey(index as u64))
            .collect()
    }

    pub(crate) fn load(&self, key: usvg::FontKey) -> Option<usvg::FontData> {
        let id = self.id(key)?;
        let face = self.database.face(id)?;
        let data = usvg::load_shared_font_source(&face.source)?;
        Some(usvg::FontData {
            data,
            index: face.index,
        })
    }

    #[cfg(feature = "native-fonts")]
    pub(crate) fn face_label(&self, key: usvg::FontKey) -> Option<String> {
        let id = self.id(key)?;
        let face = self.database.face(id)?;
        Some(format!("{}#{}", face.post_script_name, face.index))
    }
}

#[cfg(all(test, feature = "bundled-fonts"))]
#[test]
fn face_coverage_direct_lookup_matches_read_fonts_cmap() {
    let bytes = include_bytes!("../assets/fonts/Cousine-Regular.ttf");
    let mut database = Database::new();
    database.load_font_data(bytes.to_vec());
    let policy = FontSelectionPolicy::from_database(&database);
    let face_id = database.faces().next().expect("bundled face loaded").id;
    for ch in [
        'A', 'z', '0', ' ', '—', '✓', '中', '日', '😀', '\u{0000}', '\u{0378}',
    ] {
        assert_eq!(
            policy.face_covers_character(face_id, ch, &database),
            covers_bytes(bytes, 0, ch),
            "coverage mismatch for U+{:04X}",
            u32::from(ch)
        );
    }
    assert!(policy.face_covers_character(face_id, 'A', &database));
    assert!(!policy.face_covers_character(face_id, '中', &database));
}
