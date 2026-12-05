use std::path::Path;

use ttf_parser::{RawFace, Tag};

use crate::budget::FontByteBudget;
use crate::control::{Checkpoint, Stage};
use crate::error::Error;
use crate::platform::coretext::NativeFace;
use crate::registry::platform_file::OpenPlatformFont;
use crate::source::read_bounded_file;

/// Keeps a verified collection when two copies of its shared outline would cost more.
pub(super) fn shared_collection(
    candidate: &NativeFace,
    path: &Path,
    budget: FontByteBudget,
    max_faces: usize,
    control: &dyn Checkpoint,
) -> Result<Option<(Vec<u8>, u32)>, Error> {
    control.check(Stage::Load)?;
    if max_faces < 2
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ttc") || ext.eq_ignore_ascii_case("otc"))
    {
        return Ok(None);
    }
    let mut source = match OpenPlatformFont::new(path, control) {
        Ok(source) => source,
        Err(Error::Source { .. } | Error::Io { .. }) => return Ok(None),
        Err(error) => return Err(error),
    };
    if source.len > budget.remaining() as u64 {
        return Ok(None);
    }
    let Some((tag, length)) = candidate.largest_outline(control)? else {
        return Ok(None);
    };
    if length as u64 <= source.len / 2 {
        return Ok(None);
    }

    let mut data = Vec::new();
    read_bounded_file(
        path,
        &mut source.file,
        source.len,
        budget,
        control,
        Stage::Load,
        &mut data,
    )?;
    control.check(Stage::Load)?;
    let count = ttf_parser::fonts_in_collection(&data).unwrap_or(0);
    if count < 2
        || count as usize > max_faces
        || length <= data.len() / 2
        || !all_faces_share_outline(&data, count, tag, length, control)?
    {
        return Ok(None);
    }

    for index in 0..count {
        if candidate.matches_data(&data, index, control)? {
            return Ok(Some((data.into_boxed_slice().into_vec(), index)));
        }
    }
    Ok(None)
}

fn all_faces_share_outline(
    data: &[u8],
    count: u32,
    tag: Tag,
    length: usize,
    control: &dyn Checkpoint,
) -> Result<bool, Error> {
    let outline = |index| RawFace::parse(data, index).ok()?.table(tag);
    let Some(first) = outline(0).filter(|table| table.len() == length) else {
        return Ok(false);
    };
    for index in 1..count {
        control.check(Stage::Load)?;
        // Both slices borrow this TTC. Pointer and length equality prove the same file range.
        if !outline(index).is_some_and(|table| std::ptr::eq(first, table)) {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use ttf_parser::{Face, RawFace, Tag};

    use crate::budget::{FontByteBudget, ResourceKind};
    use crate::control::{NoopCheckpoint, Stage};
    use crate::face::{FaceMetadata, FaceProvenance, FontData, ResolvedFace, digest};
    use crate::platform::coretext::registered_base;
    use crate::test_font::{collection, sfnt};

    use super::{all_faces_share_outline, shared_collection};

    #[test]
    fn identical_outlines_must_refer_to_the_same_file_range() {
        let tag = Tag::from_bytes(b"glyf");
        let mut data = collection(&[
            sfnt(&[(*b"glyf", vec![1, 2, 3, 4])]),
            sfnt(&[(*b"glyf", vec![5, 6, 7, 8])]),
        ]);
        let offset = |index| {
            let raw = RawFace::parse(&data, index).unwrap();
            raw.table(tag).unwrap().as_ptr() as usize - data.as_ptr() as usize
        };
        let (first, second) = (offset(0), offset(1));
        data.copy_within(first..first + 4, second);
        assert!(!all_faces_share_outline(&data, 2, tag, 4, &NoopCheckpoint).unwrap());

        let second_dir = u32::from_be_bytes(data[16..20].try_into().unwrap()) as usize;
        let offset_field = second_dir + 12 + 8;
        data[offset_field..offset_field + 4].copy_from_slice(&(first as u32).to_be_bytes());
        assert!(all_faces_share_outline(&data, 2, tag, 4, &NoopCheckpoint).unwrap());
        assert!(!all_faces_share_outline(&data, 2, tag, 3, &NoopCheckpoint).unwrap());
    }

    #[test]
    #[ignore = "requires the macOS Hiragino Sans W3 collection"]
    fn verified_collection_retains_its_nonzero_face_index_within_budget() {
        let path = Path::new("/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc");
        let data = std::fs::read(path).unwrap();
        let stage = Stage::Admission;
        let index = 2;
        let face = Face::parse(&data, index).unwrap();
        let metadata = FaceMetadata::parse(&face, 0, usize::MAX, &NoopCheckpoint, stage)
            .unwrap()
            .unwrap();
        assert_eq!(
            metadata.post_script_name.as_deref(),
            Some("HiraKakuProN-W3")
        );
        let digest = digest(&data, &NoopCheckpoint, stage).unwrap();
        let base = ResolvedFace::new(
            FontData::new(data, digest),
            index,
            Arc::new(metadata),
            FaceProvenance::Memory,
        );
        let candidate = registered_base(&base, &NoopCheckpoint).unwrap().unwrap();
        let size = base.bytes().len();
        let budget = |maximum| FontByteBudget::new(ResourceKind::ResidentBytes, 0, maximum);
        let (admitted, index) =
            shared_collection(&candidate, path, budget(size), 4, &NoopCheckpoint)
                .unwrap()
                .unwrap();
        assert_eq!(index, base.face_index());
        assert_eq!(admitted, base.bytes());
        assert!(
            shared_collection(&candidate, path, budget(size - 1), 4, &NoopCheckpoint)
                .unwrap()
                .is_none()
        );
        assert!(
            shared_collection(&candidate, path, budget(size), 3, &NoopCheckpoint)
                .unwrap()
                .is_none()
        );
    }
}
