//! Synthetic fonts used by the tests. No external font data is required.

pub(crate) fn font(family: &str, weight: u16, mappings: &[(char, u16)]) -> Vec<u8> {
    sfnt(&tables(family, weight, mappings))
}

pub(crate) fn tables(
    family: &str,
    weight: u16,
    mappings: &[(char, u16)],
) -> Vec<([u8; 4], Vec<u8>)> {
    let glyphs = mappings
        .iter()
        .map(|&(_, glyph)| glyph)
        .max()
        .unwrap_or(0)
        .max(1)
        + 1;
    let mut head = vec![0; 54];
    put_u32(&mut head, 0, 0x0001_0000);
    put_u32(&mut head, 4, 0x0001_0000);
    put_u32(&mut head, 12, 0x5f0f_3cf5);
    put_u16(&mut head, 18, 1000);
    put_u16(&mut head, 40, 300);
    put_u16(&mut head, 42, 500);
    put_u16(&mut head, 46, 8);
    let mut hhea = vec![0; 36];
    put_u32(&mut hhea, 0, 0x0001_0000);
    put_u16(&mut hhea, 4, 800);
    put_u16(&mut hhea, 6, (-200i16) as u16);
    put_u16(&mut hhea, 10, 500);
    put_u16(&mut hhea, 18, 1);
    put_u16(&mut hhea, 34, glyphs);
    let mut maxp = vec![0; 32];
    put_u32(&mut maxp, 0, 0x0001_0000);
    put_u16(&mut maxp, 4, glyphs);
    put_u16(&mut maxp, 6, 4);
    put_u16(&mut maxp, 8, 1);
    put_u16(&mut maxp, 14, 2);
    let mut os2 = vec![0; 78];
    put_u16(&mut os2, 2, 500);
    put_u16(&mut os2, 4, weight);
    put_u16(&mut os2, 6, 5);
    put_u32(&mut os2, 42, 1);
    let sel = if weight >= 700 { 32 } else { 64 };
    put_u16(&mut os2, 62, sel);
    put_u16(&mut os2, 64, 32);
    put_u16(&mut os2, 66, 126);
    put_u16(&mut os2, 68, 800);
    put_u16(&mut os2, 70, (-200i16) as u16);
    put_u16(&mut os2, 74, 800);
    put_u16(&mut os2, 76, 200);
    let mut post = vec![0; 32];
    put_u32(&mut post, 0, 0x0003_0000);
    let hmtx = [1, 244, 0, 0].repeat(glyphs as usize);
    let glyph = [
        0, 1, 0, 0, 0, 0, 1, 44, 1, 244, 0, 3, 0, 0, 0x31, 0x21, 0x11, 0x21, 1, 44, 254, 212, 1,
        244,
    ];
    let glyf = glyph.repeat(glyphs as usize);
    let loca = (0..=glyphs)
        .flat_map(|offset| (offset * (glyph.len() as u16 / 2)).to_be_bytes())
        .collect();
    let postscript = format!(
        "{}-{weight}",
        family
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
    );
    vec![
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"maxp", maxp),
        (*b"OS/2", os2),
        (*b"post", post),
        (*b"hmtx", hmtx),
        (*b"loca", loca),
        (*b"glyf", glyf),
        (*b"cmap", cmap(mappings)),
        (
            *b"name",
            names(&[(1, family), (2, "Regular"), (4, family), (6, &postscript)]),
        ),
    ]
}

pub(crate) fn names(records: &[(u16, &str)]) -> Vec<u8> {
    let mut names = vec![0; 6 + records.len() * 12];
    let header_len = names.len();
    put_u16(&mut names, 2, records.len() as u16);
    put_u16(&mut names, 4, header_len as u16);
    for (index, &(name_id, name)) in records.iter().enumerate() {
        let record = 6 + index * 12;
        let offset = names.len() - header_len;
        let encoded: Vec<_> = name.encode_utf16().flat_map(u16::to_be_bytes).collect();
        put_u16(&mut names, record, 3);
        put_u16(&mut names, record + 2, 1);
        put_u16(&mut names, record + 4, 0x409);
        put_u16(&mut names, record + 6, name_id);
        put_u16(&mut names, record + 8, encoded.len() as u16);
        put_u16(&mut names, record + 10, offset as u16);
        names.extend_from_slice(&encoded);
    }
    names
}

pub(crate) fn cmap(mappings: &[(char, u16)]) -> Vec<u8> {
    let mut mappings = mappings.to_vec();
    mappings.sort_unstable();
    let mut cmap = vec![0; 28];
    put_u16(&mut cmap, 2, 1);
    put_u16(&mut cmap, 4, 3);
    put_u16(&mut cmap, 6, 10);
    put_u32(&mut cmap, 8, 12);
    put_u16(&mut cmap, 12, 12);
    put_u32(&mut cmap, 16, 16 + mappings.len() as u32 * 12);
    put_u32(&mut cmap, 24, mappings.len() as u32);
    for (character, glyph) in mappings {
        let character = (character as u32).to_be_bytes();
        cmap.extend(character);
        cmap.extend(character);
        cmap.extend(u32::from(glyph).to_be_bytes());
    }
    cmap
}

pub(crate) fn sfnt(tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut tables: Vec<_> = tables.iter().collect();
    tables.sort_unstable_by_key(|(tag, _)| *tag);
    let count = tables.len() as u16;
    let power = 1u16 << count.ilog2();
    let mut font = vec![0; 12 + usize::from(count) * 16];
    put_u32(&mut font, 0, 0x0001_0000);
    put_u16(&mut font, 4, count);
    put_u16(&mut font, 6, power * 16);
    put_u16(&mut font, 8, power.ilog2() as u16);
    put_u16(&mut font, 10, (count - power) * 16);
    for (index, (tag, bytes)) in tables.into_iter().enumerate() {
        let record = 12 + 16 * index;
        let offset = font.len() as u32;
        font[record..record + 4].copy_from_slice(tag);
        put_u32(&mut font, record + 8, offset);
        put_u32(&mut font, record + 12, bytes.len() as u32);
        font.extend_from_slice(bytes);
        font.resize(font.len().next_multiple_of(4), 0);
        let checksum = font[offset as usize..]
            .as_chunks::<4>()
            .0
            .iter()
            .fold(0_u32, |sum, word| {
                sum.wrapping_add(u32::from_be_bytes(*word))
            });
        put_u32(&mut font, record + 4, checksum);
    }
    font
}

pub(crate) fn collection(fonts: &[Vec<u8>]) -> Vec<u8> {
    let mut collection = vec![0; 12 + fonts.len() * 4];
    collection[..4].copy_from_slice(b"ttcf");
    put_u32(&mut collection, 4, 0x0001_0000);
    put_u32(&mut collection, 8, fonts.len() as u32);
    for (index, font) in fonts.iter().enumerate() {
        let start = collection.len();
        put_u32(&mut collection, 12 + index * 4, start as u32);
        collection.extend_from_slice(font);
        let count = u16::from_be_bytes([font[4], font[5]]);
        for table in 0..usize::from(count) {
            let field = start + 20 + table * 16;
            let offset = u32::from_be_bytes(collection[field..field + 4].try_into().unwrap());
            put_u32(&mut collection, field, offset + start as u32);
        }
    }
    collection
}

pub(crate) fn put_u16(data: &mut [u8], offset: usize, value: u16) {
    data[offset..offset + 2].copy_from_slice(&value.to_be_bytes());
}

pub(crate) fn put_u32(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
pub(crate) struct TempDir(std::path::PathBuf);

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
impl TempDir {
    pub(crate) fn new() -> Self {
        use std::{
            fs,
            sync::atomic::{AtomicUsize, Ordering},
        };
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let directory = std::env::temp_dir().join(format!(
                "fonttide-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&directory) {
                Ok(()) => return Self(directory),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("could not create font test directory: {error}"),
            }
        }
    }

    pub(crate) fn path(&self) -> &std::path::Path {
        &self.0
    }
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
