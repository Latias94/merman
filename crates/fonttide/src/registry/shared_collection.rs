use std::path::Path;

use crate::sfnt::{RawFace, Tag};

use crate::budget::{FontByteBudget, FontLimits, ResourceKind};
use crate::control::{Checkpoint, Stage};
use crate::error::{Error, io_error};
use crate::platform::coretext::NativeFace;
use crate::registry::platform_file::{OpenPlatformFont, Probe, be_u32};

use crate::source::FileStamp;

pub(super) struct SharedCollection {
    pub(super) bytes: Vec<u8>,
    pub(super) index: u32,
    pub(super) stamp: Option<FileStamp>,
}

/// Keeps a verified collection when two copies of its shared outline would cost more.
pub(super) fn shared_collection(
    candidate: &NativeFace,
    path: &Path,
    mut budget_for_len: impl FnMut(u64) -> Option<FontByteBudget>,
    limits: &FontLimits,
    preflight_bytes: &mut usize,
    control: &dyn Checkpoint,
) -> Result<Option<SharedCollection>, Error> {
    control.check(Stage::Load)?;
    if limits.max_faces < 2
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
    let Some(budget) = budget_for_len(source.len) else {
        return Ok(None);
    };
    if source.len > budget.remaining() as u64 {
        return Ok(None);
    }
    let stamp_before = FileStamp::of_file(&source.file);
    let Some((tag, length)) = candidate.largest_outline(control)? else {
        return Ok(None);
    };
    if length as u64 <= source.len / 2 {
        return Ok(None);
    }

    let size = source.len as usize;
    let mut probe = Probe::new(&mut source, limits, preflight_bytes);
    let data = match probe_collection(&mut probe, size, limits.max_faces, tag, length) {
        Ok(Some(data)) => data,
        Ok(None) | Err(Error::Source { .. }) => return Ok(None),
        Err(Error::Limit(limit)) if limit.resource == ResourceKind::SystemDiscoveryBytes => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    control.check(Stage::Load)?;
    if source
        .file
        .metadata()
        .map_err(|error| io_error(path, error))?
        .len()
        != source.len
    {
        return Ok(None);
    }
    let stamp_after = FileStamp::of_file(&source.file);
    if stamp_before.is_none() || stamp_after != stamp_before || FileStamp::of(path) != stamp_before
    {
        return Ok(None);
    }
    let count = crate::sfnt::fonts_in_collection(&data).unwrap_or(0);
    if count < 2
        || count as usize > limits.max_faces
        || !all_faces_share_outline(&data, count, tag, length, control)?
    {
        return Ok(None);
    }

    for index in 0..count {
        if candidate.matches_data(&data, index, control)? {
            return Ok(Some(SharedCollection {
                bytes: data,
                index,
                stamp: stamp_before,
            }));
        }
    }
    Ok(None)
}

fn probe_collection(
    probe: &mut Probe<'_, '_>,
    size: usize,
    max_faces: usize,
    tag: Tag,
    length: usize,
) -> Result<Option<Vec<u8>>, Error> {
    let mut header = [0; 12];
    if !probe.contains(0, header.len()) {
        return Ok(None);
    }
    probe.read(0, &mut header)?;
    if &header[..4] != b"ttcf" {
        return Ok(None);
    }
    let info = match crate::sfnt::read_ttc_directory_header(&header, size as u64, |pos| {
        let mut word = [0; 4];
        probe.read(pos, &mut word)?;
        Ok(be_u32(&word))
    }) {
        Ok(info) => info,
        Err(crate::sfnt::TtcError::Invalid(_)) => return Ok(None),
        Err(crate::sfnt::TtcError::Reader(err)) => return Err(err),
    };
    let Some(directory_end) = info.offsets_end() else {
        return Ok(None);
    };
    if info.count < 2 || info.count as usize > max_faces || directory_end > size as u64 {
        return Ok(None);
    }
    let mut first = None;
    for index in 0..info.count {
        let mut offset = [0; 4];
        probe.read(info.offsets_start + 4 * u64::from(index), &mut offset)?;
        let offset = u64::from(be_u32(&offset));
        if offset < directory_end {
            return Ok(None);
        }
        probe.read(offset, &mut header)?;
        let Some(directory) = probe.directory_from_header(offset, &header)? else {
            return Ok(None);
        };
        let Some((offset, len)) = directory.entry(&tag.to_be_bytes()) else {
            return Ok(None);
        };
        if len != length
            || !probe.contains(offset, len)
            || first.is_some_and(|first| first != offset)
        {
            return Ok(None);
        }
        first = Some(offset);
    }
    probe.read_vec(0, size).map(Some)
}

fn all_faces_share_outline(
    data: &[u8],
    count: u32,
    tag: Tag,
    length: usize,
    control: &dyn Checkpoint,
) -> Result<bool, Error> {
    let outline = |index| RawFace::parse(data, index).ok()?.table_by_tag(tag);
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

    use crate::sfnt::{ParsedFace as Face, RawFace, Tag};

    use crate::budget::{FontByteBudget, FontLimits, ResourceKind};
    use crate::control::{NoopCheckpoint, Stage};
    use crate::face::{FaceMetadata, FaceProvenance, FontData, ResolvedFace, digest};
    use crate::platform::coretext::registered_base;
    use crate::test_font::{TempDir, collection, put_u32, sfnt};
    #[cfg(feature = "system-scan")]
    use crate::{
        Catalog, SystemScanner,
        registry::{CandidateRequest, FontRegistry},
    };

    use super::{
        OpenPlatformFont, Probe, all_faces_share_outline, probe_collection, shared_collection,
    };

    #[test]
    fn identical_outlines_must_refer_to_the_same_file_range() {
        let tag = Tag::new(b"glyf");
        let mut data = collection(&[
            sfnt(&[(*b"glyf", vec![1, 2, 3, 4])]),
            sfnt(&[(*b"glyf", vec![5, 6, 7, 8])]),
        ]);
        let offset = |index| {
            let raw = RawFace::parse(&data, index).unwrap();
            raw.table_by_tag(tag).unwrap().as_ptr() as usize - data.as_ptr() as usize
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
    fn collection_preflight_bounds_whole_reads_and_skips_unshared_ranges() {
        let directory = TempDir::new();
        let path = directory.path().join("font.ttc");
        let tag = Tag::new(b"glyf");
        let length = 512;
        let mut bytes = collection(&[
            sfnt(&[(*b"glyf", vec![1; length])]),
            sfnt(&[(*b"glyf", vec![2; length])]),
        ]);
        let probe = |bytes: &[u8], limit| {
            std::fs::write(&path, bytes).unwrap();
            let mut source = OpenPlatformFont::new(&path, &NoopCheckpoint).unwrap();
            let mut charged = 0;
            let limits = FontLimits {
                max_system_scan_bytes: limit,
                ..FontLimits::default()
            };
            let result = probe_collection(
                &mut Probe::new(&mut source, &limits, &mut charged),
                bytes.len(),
                limits.max_faces,
                tag,
                length,
            );
            (result, charged)
        };
        let (result, directories) = probe(&bytes, usize::MAX);
        assert!(result.unwrap().is_none());
        assert_eq!(directories, 12 + 2 * (4 + 12 + 16));
        let first = u32::from_be_bytes(bytes[40..44].try_into().unwrap());
        let second = u32::from_be_bytes(bytes[16..20].try_into().unwrap()) as usize;
        put_u32(&mut bytes, second + 20, first);

        let exact = directories + bytes.len();
        let (result, charged) = probe(&bytes, exact - 1);
        let error = result.unwrap_err();
        assert_eq!(
            error.resource_limit().unwrap().resource,
            ResourceKind::SystemDiscoveryBytes
        );
        assert_eq!(charged, directories);
        let (result, charged) = probe(&bytes, exact);
        assert_eq!(result.unwrap().unwrap(), bytes);
        assert_eq!(charged, exact);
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
        let budget =
            |maximum| move |_| Some(FontByteBudget::new(ResourceKind::ResidentBytes, 0, maximum));
        let limits = FontLimits {
            max_faces: 4,
            ..FontLimits::default()
        };
        let mut preflight = 0;
        let shared = shared_collection(
            &candidate,
            path,
            budget(size),
            &limits,
            &mut preflight,
            &NoopCheckpoint,
        )
        .unwrap()
        .unwrap();
        let (admitted, index) = (shared.bytes, shared.index);
        assert_eq!(index, base.face_index());
        assert_eq!(admitted, base.bytes());
        assert!(preflight > size);
        assert!(
            shared_collection(
                &candidate,
                path,
                budget(size - 1),
                &limits,
                &mut 0,
                &NoopCheckpoint
            )
            .unwrap()
            .is_none()
        );
        assert!(
            shared_collection(
                &candidate,
                path,
                budget(size),
                &FontLimits {
                    max_faces: 3,
                    ..limits
                },
                &mut 0,
                &NoopCheckpoint,
            )
            .unwrap()
            .is_none()
        );

        let directory = TempDir::new();
        let changed = directory.path().join("changed.ttc");
        let mut bytes = admitted;
        let offset = RawFace::parse(&bytes, index)
            .unwrap()
            .table(b"name")
            .unwrap()
            .as_ptr() as usize
            - bytes.as_ptr() as usize;
        bytes[offset] ^= 1;
        std::fs::write(&changed, &bytes).unwrap();
        let mut discarded = 0;
        assert!(
            shared_collection(
                &candidate,
                &changed,
                budget(size),
                &limits,
                &mut discarded,
                &NoopCheckpoint
            )
            .unwrap()
            .is_none()
        );
        assert_eq!(discarded, preflight);
    }

    #[test]
    #[cfg(feature = "system-scan")]
    #[ignore = "requires the macOS Hiragino Sans W3 collection"]
    fn shared_native_collection_and_scan_reuse_the_same_physical_face() {
        let path = Path::new("/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc");
        let bytes = std::fs::read(path).unwrap();
        let source = Catalog::builder()
            .with_source(bytes.clone())
            .build(&NoopCheckpoint)
            .unwrap();
        let base = source
            .initial_faces()
            .iter()
            .find(|face| face.face_index() == 2)
            .unwrap();
        let mut candidate = registered_base(base, &NoopCheckpoint).unwrap().unwrap();
        let directory = TempDir::new();
        let copied = directory.path().join("font.ttc");
        std::fs::write(&copied, &bytes).unwrap();
        candidate.path = Some(copied.canonicalize().unwrap());
        let catalog = Catalog::builder()
            .with_system_scanner(SystemScanner::from_roots([directory.path()]))
            .build(&NoopCheckpoint)
            .unwrap();
        let indexed = catalog
            .faces()
            .find(|face| face.face_key() == Some(base.face_key()))
            .unwrap();
        let registry = FontRegistry::new(catalog.clone());
        let native = registry
            .with_state(|state| {
                let pending = state
                    .prepare_native(
                        &catalog,
                        crate::platform::FontCandidate::Native(candidate),
                        &CandidateRequest::new(None, false),
                        false,
                        &crate::MaterializeOptions::full_cached(),
                        &NoopCheckpoint,
                    )?
                    .unwrap();
                Ok(state.publish(&catalog, pending).selected)
            })
            .unwrap();
        let stats = registry.stats();
        assert_eq!(Some(native.face.face_key()), indexed.face_key());
        assert_eq!(stats.snapshot_files, 1);
        assert_eq!(stats.admitted_faces, 1);
        assert!(stats.preflight_bytes < bytes.len());
        assert_eq!(stats.resident_font_bytes, bytes.len());
        let scanned = registry.admit(indexed, &NoopCheckpoint).unwrap();
        assert_eq!(scanned.face_key(), native.face.face_key());
        assert!(matches!(
            scanned.provenance(),
            FaceProvenance::SystemScan(_)
        ));
        assert!(Arc::ptr_eq(
            &scanned.data().shared_bytes(),
            &native.face.data().shared_bytes()
        ));
        assert_eq!(registry.stats(), stats);
    }
}
