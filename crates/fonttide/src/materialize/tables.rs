//! Selected-member directory validation and bounded range reads.

use super::*;
#[cfg(all(feature = "fs", not(target_family = "wasm")))]
use crate::{error::source_changed, io_pool::PooledFile, source::verify_font_file};
use std::{collections::BTreeMap, path::Path};

pub(crate) type Directory = BTreeMap<[u8; 4], (u32, usize)>;

enum Input<'a> {
    #[cfg(all(feature = "platform-query", windows))]
    DirectWrite(&'a DwriteFace),
    Bytes(&'a [u8]),
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    File(Arc<PooledFile>),
    #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
    Native(&'a crate::platform::coretext::NativeFace),
}

pub(super) struct Tables<'a> {
    input: Input<'a>,
    directory: Directory,
    path: &'a Path,
    control: &'a dyn Checkpoint,
    #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
    probe: Option<&'a crate::scan::FaceProbe>,
}

fn alloc_zeroed(len: usize) -> Result<Vec<u8>, Error> {
    if len > isize::MAX as usize {
        return Err(invalid("table exceeds addressable memory"));
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .map_err(|_| invalid("failed to allocate SFNT table buffer"))?;
    bytes.resize(len, 0);
    Ok(bytes)
}

fn insert(
    directory: &mut Directory,
    tag: [u8; 4],
    offset: u32,
    len: u32,
    size: u64,
) -> Result<(), Error> {
    if u64::from(offset)
        .checked_add(u64::from(len))
        .is_none_or(|end| end > size)
    {
        return Err(invalid("SFNT table outside source"));
    }
    if directory.insert(tag, (offset, len as usize)).is_some() {
        return Err(invalid("duplicate SFNT table tag"));
    }
    Ok(())
}

fn memory_directory(bytes: &[u8], index: u32) -> Result<Directory, Error> {
    let raw = RawFace::parse(bytes, index).map_err(|_| invalid("invalid SFNT directory"))?;
    if raw.table_records().len() > crate::sfnt::MAX_TABLES {
        return Err(invalid("too many SFNT tables"));
    }
    let mut directory = Directory::new();
    for record in raw.table_records() {
        insert(
            &mut directory,
            record.tag().to_be_bytes(),
            record.offset(),
            record.length(),
            bytes.len() as u64,
        )?;
    }
    Ok(directory)
}

fn validate_ranges(directory: &Directory) -> Result<(), Error> {
    let mut ranges: Vec<_> = directory
        .values()
        .copied()
        .filter(|&(_, len)| len != 0)
        .collect();
    ranges.sort_unstable();
    if ranges
        .windows(2)
        .any(|pair| u64::from(pair[0].0) + pair[0].1 as u64 > u64::from(pair[1].0))
    {
        return Err(invalid("overlapping SFNT tables"));
    }
    Ok(())
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
fn read_at(
    file: &PooledFile,
    offset: u64,
    dest: &mut [u8],
    control: &dyn Checkpoint,
) -> Result<(), Error> {
    control.check(Stage::Load)?;
    #[cfg(test)]
    READS.with_borrow_mut(|reads| {
        if let Some(reads) = reads {
            reads.push(offset..offset + dest.len() as u64);
        }
    });
    file.read_exact_at(offset, dest, control, Stage::Load)
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
pub(crate) fn file_directory(
    mut read_range: impl FnMut(u64, &mut [u8]) -> Result<(), Error>,
    _path: &Path,
    size: u64,
    index: u32,
    #[cfg(feature = "system-scan")] probe: Option<&crate::scan::FaceProbe>,
) -> Result<Directory, Error> {
    let mut read = |offset: u64, dest: &mut [u8]| {
        if offset
            .checked_add(dest.len() as u64)
            .is_none_or(|end| end > size)
        {
            return Err(invalid("truncated SFNT directory"));
        }
        read_range(offset, dest)
    };
    let mut header = [0; 12];
    read(0, &mut header)?;
    let offset = if &header[..4] == b"ttcf" {
        let face_offset = crate::sfnt::read_ttc_face_offset(&header, size, index, |pos| {
            let mut word = [0; 4];
            read(pos, &mut word)?;
            Ok(u32::from_be_bytes(word))
        })
        .map_err(|err| match err {
            crate::sfnt::TtcError::Invalid(msg) => invalid(msg),
            crate::sfnt::TtcError::Reader(err) => err,
        })?;
        read(face_offset, &mut header)?;
        face_offset
    } else if index != 0 {
        return Err(invalid("invalid standalone face index"));
    } else {
        0u64
    };
    if !crate::sfnt::is_sfnt_version(&header[..4]) {
        return Err(invalid("invalid SFNT header"));
    }
    let count = usize::from(u16::from_be_bytes([header[4], header[5]]));
    if count > crate::sfnt::MAX_TABLES {
        return Err(invalid("too many SFNT tables"));
    }
    let len = count
        .checked_mul(16)
        .ok_or_else(|| invalid("directory length overflow"))?;
    let mut records = alloc_zeroed(len)?;
    let records_offset = offset
        .checked_add(12)
        .ok_or_else(|| invalid("SFNT directory offset overflow"))?;
    read(records_offset, &mut records)?;
    #[cfg(feature = "system-scan")]
    if let Some(probe) = probe {
        use sha2::{Digest, Sha256};
        let actual: ContentDigest = Sha256::new()
            .chain_update(header)
            .chain_update(&records)
            .finalize()
            .into();
        if actual != probe.directory {
            return Err(source_changed(_path, "scanned directory changed"));
        }
    }
    let mut directory = Directory::new();
    for record in records.as_chunks::<16>().0 {
        let [tag, _, offset, len] = *record.as_chunks::<4>().0.first_chunk::<4>().unwrap();
        insert(
            &mut directory,
            tag,
            u32::from_be_bytes(offset),
            u32::from_be_bytes(len),
            size,
        )?;
    }
    Ok(directory)
}

#[cfg(all(feature = "platform-query", target_vendor = "apple"))]
pub(crate) fn try_coretext_disk_directory(
    face: &crate::platform::coretext::NativeFace,
    path: &Path,
    stamp: FileStamp,
    pool: &crate::io_pool::OpenFilePool,
    max_open_files: usize,
    control: &dyn Checkpoint,
) -> Result<Option<(Arc<PooledFile>, Directory)>, Error> {
    let Some(expected_head) = face.read_table_bounded(b"head", 54, control)? else {
        return Ok(None);
    };
    if expected_head.len() < 12 {
        return Ok(None);
    }
    let file = match pool.acquire(path, stamp, max_open_files, control, Stage::Load) {
        Ok(file) => file,
        Err(err @ Error::Aborted(_)) => return Err(err),
        Err(_) => return Ok(None),
    };
    let size = file.size();
    if size < 12 {
        return Ok(None);
    }
    let mut header = [0u8; 12];
    match file.read_exact_at(0, &mut header, control, Stage::Load) {
        Ok(()) => {}
        Err(err @ Error::Aborted(_)) => return Err(err),
        Err(_) => return Ok(None),
    }
    let face_count: u32 = if &header[..4] == b"ttcf" {
        match crate::sfnt::read_ttc_directory_header(&header, size, |pos| {
            let mut word = [0u8; 4];
            file.read_exact_at(pos, &mut word, control, Stage::Load)
                .map(|()| u32::from_be_bytes(word))
        }) {
            Ok(info) => info.count.min(512),
            Err(crate::sfnt::TtcError::Reader(err @ Error::Aborted(_))) => return Err(err),
            Err(_) => return Ok(None),
        }
    } else if crate::sfnt::is_sfnt_version(&header[..4]) {
        1
    } else {
        return Ok(None);
    };
    let mut matched: Option<Directory> = None;
    let mut head_buf = alloc_zeroed(expected_head.len())?;
    for idx in 0..face_count {
        control.check(Stage::Load)?;
        let raw_dir = match file_directory(
            |offset, dest| file.read_exact_at(offset, dest, control, Stage::Load),
            path,
            size,
            idx,
            #[cfg(feature = "system-scan")]
            None,
        ) {
            Ok(raw_dir) => raw_dir,
            Err(err @ Error::Aborted(_)) => return Err(err),
            Err(_) => continue,
        };
        let Some(&(head_off, head_len)) = raw_dir.get(b"head") else {
            continue;
        };
        if head_len != expected_head.len() {
            continue;
        }
        match file.read_exact_at(u64::from(head_off), &mut head_buf, control, Stage::Load) {
            Ok(()) => {}
            Err(err @ Error::Aborted(_)) => return Err(err),
            Err(_) => continue,
        }
        if head_buf[..8] != expected_head[..8] || head_buf[12..] != expected_head[12..] {
            continue;
        }
        if !face.post_script_name.is_empty()
            && let Some(&(name_off, name_len)) = raw_dir.get(b"name")
            && name_len <= 1024 * 1024
        {
            let mut name_buf = alloc_zeroed(name_len)?;
            match file.read_exact_at(u64::from(name_off), &mut name_buf, control, Stage::Load) {
                Ok(()) => {
                    if !crate::names::has_post_script_name(&name_buf, &face.post_script_name) {
                        continue;
                    }
                }
                Err(err @ Error::Aborted(_)) => return Err(err),
                Err(_) => continue,
            }
        }
        if matched.replace(raw_dir).is_some() {
            // Ambiguous TTC match; fall back safely to CoreText table access.
            return Ok(None);
        }
    }
    Ok(matched.map(|dir| (file, dir)))
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn assemble_from_pooled_file(
    file: Arc<PooledFile>,
    directory: Directory,
    path: &Path,
    filter: &TableSnapshotFilter,
    bitmap_strikes: BitmapStrikeFilter,
    budget: FontByteBudget,
    control: &dyn Checkpoint,
    #[cfg(feature = "system-scan")] probe: Option<&crate::scan::FaceProbe>,
) -> Result<Vec<u8>, Error> {
    validate_ranges(&directory)?;
    let mut tables = Tables {
        input: Input::File(file),
        directory,
        path,
        control,
        #[cfg(feature = "system-scan")]
        probe,
    };
    tables.assemble(filter, bitmap_strikes, budget)
}

pub(crate) fn assemble_from_bytes(
    bytes: &[u8],
    index: u32,
    path: &Path,
    filter: &TableSnapshotFilter,
    bitmap_strikes: BitmapStrikeFilter,
    budget: FontByteBudget,
    control: &dyn Checkpoint,
) -> Result<Vec<u8>, Error> {
    let directory = memory_directory(bytes, index)?;
    validate_ranges(&directory)?;
    let mut tables = Tables {
        input: Input::Bytes(bytes),
        directory,
        path,
        control,
        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        probe: None,
    };
    tables.assemble(filter, bitmap_strikes, budget)
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
pub(crate) fn check_path(
    path: &Path,
    stamp: FileStamp,
    strict_symlinks: bool,
    control: &dyn Checkpoint,
) -> Result<(), Error> {
    if strict_symlinks {
        verify_font_file(path, control, Stage::Load).map_err(|err| match err {
            Error::Aborted(_) => err,
            _ => source_changed(path, "font path or ancestor changed"),
        })?;
        if FileStamp::of(path) != Some(stamp) {
            return Err(source_changed(path, "font file changed"));
        }
    } else {
        control.check(Stage::Load)?;
        match crate::source::FileStamp::probe(path) {
            crate::source::FileStampProbe::Present(current) if current == stamp => {}
            crate::source::FileStampProbe::PermissionDenied => {}
            _ => return Err(source_changed(path, "font file changed")),
        }
    }
    Ok(())
}

impl LocatedFace {
    pub(crate) fn verify(&self, _control: &dyn Checkpoint) -> Result<(), Error> {
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        if let LocatedSource::Disk {
            path,
            strict_symlinks,
            stamp,
            ..
        } = self.backing.as_ref()
        {
            // DirectWrite records the file time in the native reference. Delay
            // filesystem metadata access until the host actually uses this face.
            if stamp.get().is_none() {
                _control.check(Stage::Load)?;
                let current = FileStamp::of(path)
                    .ok_or_else(|| source_changed(path, "missing platform font"))?;
                #[cfg(all(feature = "platform-query", windows))]
                if let LocatedSource::Disk {
                    expected: Some(expected),
                    ..
                } = self.backing.as_ref()
                    && expected
                        .location_identity
                        .as_ref()
                        .is_some_and(|id| id.last_write_time != current.last_write_time)
                {
                    return Err(source_changed(path, "DirectWrite file changed"));
                }
                stamp.get_or_init(|| current);
            }
            check_path(path, *stamp.get().unwrap(), *strict_symlinks, _control)?;
        }
        #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
        if let (Some(path), Some(stamp)) = (self.provenance().path(), self.native_stamp) {
            check_path(path, stamp, false, _control)?;
        }
        Ok(())
    }

    pub(super) fn with_coverage_tables<T>(
        &self,
        control: &dyn Checkpoint,
        run: impl FnOnce(&mut Tables<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        if let LocatedSource::Disk {
            loaded: Some(bytes),
            ..
        } = self.backing.as_ref()
            && let Some(bytes) = bytes.upgrade()
        {
            control.check(Stage::Query)?;
            let directory = memory_directory(&bytes, self.index)?;
            validate_ranges(&directory)?;
            return run(&mut Tables {
                input: Input::Bytes(&bytes),
                directory,
                path: self.provenance().path().unwrap(),
                control,
                #[cfg(feature = "system-scan")]
                probe: None,
            });
        }
        self.with_tables(control, run)
    }

    pub(super) fn with_tables<T>(
        &self,
        control: &dyn Checkpoint,
        run: impl FnOnce(&mut Tables<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        control.check(Stage::Load)?;
        let path = match self.backing.as_ref() {
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            LocatedSource::Disk { path, .. } => path.as_path(),
            _ => self.provenance().path().unwrap_or(Path::new("memory")),
        };
        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        let mut probe = None;
        let (input, directory) = match self.backing.as_ref() {
            #[cfg(all(feature = "platform-query", windows))]
            LocatedSource::DirectWrite(face) => {
                let (stream, size) = crate::platform::dwrite::DirectoryStream::open(face)?;
                let directory = file_directory(
                    |offset, dest| {
                        control.check(Stage::Load)?;
                        stream.read(offset, dest)
                    },
                    path,
                    size,
                    self.index,
                    #[cfg(feature = "system-scan")]
                    None,
                )?;
                (Input::DirectWrite(face), directory)
            }
            LocatedSource::Memory(data) => {
                let bytes = data.as_bytes();
                (Input::Bytes(bytes), memory_directory(bytes, self.index)?)
            }
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            LocatedSource::Disk {
                stamp,
                pool,
                #[cfg(feature = "system-scan")]
                scanned,
                ..
            } => {
                self.verify(control)?;
                let expected_stamp = *stamp
                    .get()
                    .ok_or_else(|| source_changed(path, "missing verified font file stamp"))?;
                let file = pool.acquire(
                    path,
                    expected_stamp,
                    self.limits.max_open_files,
                    control,
                    Stage::Load,
                )?;
                if !file.verify_open_stamp() {
                    pool.evict_entry(path, expected_stamp);
                    return Err(source_changed(path, "opened font changed"));
                }
                let size = file.size();
                #[cfg(feature = "system-scan")]
                {
                    probe = scanned.as_ref().and_then(|face| face.probe.as_deref());
                }
                let directory = file_directory(
                    |offset, dest| read_at(&file, offset, dest, control),
                    path,
                    size,
                    self.index,
                    #[cfg(feature = "system-scan")]
                    probe,
                )?;
                (Input::File(file), directory)
            }
            #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
            LocatedSource::CoreText(face, pool) => {
                self.verify(control)?;
                // Prefer pooled disk `pread` whenever the Core Text font URL is readable so
                // table directory, range reads, and strike pruning never call CTFontCopyTable
                // on huge artwork tables like 183 MiB `sbix`. Fall back to Core Text only on
                // pathless/sandboxed (PermissionDenied) or ambiguous handles.
                if let Some(disk_path) = face.path.as_deref()
                    && let Some(stamp) = self.native_stamp.or_else(|| FileStamp::of(disk_path))
                    && let Some((file, directory)) = try_coretext_disk_directory(
                        face,
                        disk_path,
                        stamp,
                        pool,
                        self.limits.max_open_files,
                        control,
                    )?
                {
                    (Input::File(file), directory)
                } else {
                    (Input::Native(face), Directory::new())
                }
            }
        };
        validate_ranges(&directory)?;
        let mut tables = Tables {
            input,
            directory,
            path,
            control,
            #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
            probe,
        };
        let result = run(&mut tables);
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        match (&tables.input, self.backing.as_ref()) {
            (Input::File(file), LocatedSource::Disk { pool, .. }) => {
                let opened_stamp = file.stamp();
                if let Err(err) = self.verify(control) {
                    pool.evict_entry(path, opened_stamp);
                    return Err(err);
                }
                if !file.verify_open_stamp() {
                    pool.evict_entry(path, opened_stamp);
                    return Err(source_changed(path, "font changed while reading"));
                }
            }
            #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
            (Input::File(file), LocatedSource::CoreText(face, pool)) => {
                let disk_path = face.path.as_deref().unwrap_or(path);
                let opened_stamp = file.stamp();
                if let Err(err) = self.verify(control) {
                    pool.evict_entry(disk_path, opened_stamp);
                    return Err(err);
                }
                if !file.verify_open_stamp() {
                    pool.evict_entry(disk_path, opened_stamp);
                    return Err(source_changed(disk_path, "font changed while reading"));
                }
            }
            _ => {}
        }
        result
    }
}

impl Tables<'_> {
    fn read(
        &mut self,
        _tag: &[u8; 4],
        offset: u32,
        part: usize,
        dest: &mut [u8],
    ) -> Result<(), Error> {
        let part_u64 = u64::try_from(part).map_err(|_| invalid("SFNT table range overflow"))?;
        let file_offset = u64::from(offset)
            .checked_add(part_u64)
            .ok_or_else(|| invalid("SFNT table range overflow"))?;
        match &mut self.input {
            #[cfg(all(feature = "platform-query", windows))]
            Input::DirectWrite(face) => crate::platform::dwrite::read_range(face, _tag, part, dest),
            Input::Bytes(bytes) => {
                let start = usize::try_from(file_offset)
                    .map_err(|_| invalid("SFNT table range overflow"))?;
                let end = start
                    .checked_add(dest.len())
                    .ok_or_else(|| invalid("SFNT table range overflow"))?;
                let slice = bytes
                    .get(start..end)
                    .ok_or_else(|| invalid("SFNT table outside source"))?;
                dest.copy_from_slice(slice);
                Ok(())
            }
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            Input::File(file) => read_at(file, file_offset, dest, self.control),
            #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
            Input::Native(_) => unreachable!("Core Text uses tagged access"),
        }
    }

    pub(super) fn directory_entries(&mut self) -> Result<Vec<TableDirectoryEntry>, Error> {
        #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
        if let Input::Native(face) = self.input {
            return face.table_directory(self.control);
        }
        Ok(self
            .directory
            .iter()
            .map(|(&tag, &(_, len))| TableDirectoryEntry {
                tag,
                length: u32::try_from(len).ok(),
            })
            .collect())
    }

    pub(super) fn has_table(&mut self, tag: &[u8; 4]) -> Result<bool, Error> {
        #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
        if let Input::Native(face) = self.input {
            return face.has_table(tag, self.control);
        }
        Ok(self.directory.contains_key(tag))
    }

    pub(super) fn read_table(
        &mut self,
        tag: &[u8; 4],
        max_bytes: usize,
    ) -> Result<Option<Vec<u8>>, Error> {
        #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
        if let Input::Native(face) = self.input {
            return face.read_table_bounded(tag, max_bytes, self.control);
        }
        let Some(&(offset, len)) = self.directory.get(tag) else {
            return Ok(None);
        };
        check_limit(ResourceKind::SystemTableBytes, len, max_bytes)?;
        if len == 0 {
            return Ok(Some(Vec::new()));
        }
        let mut bytes = alloc_zeroed(len)?;
        self.read(tag, offset, 0, &mut bytes)?;
        Ok(Some(bytes))
    }

    pub(super) fn read_table_range(
        &mut self,
        tag: &[u8; 4],
        offset: u32,
        len: usize,
    ) -> Result<Option<Vec<u8>>, Error> {
        #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
        if let Input::Native(face) = self.input {
            return face.read_table_range(tag, offset, len, self.control);
        }
        let Some(&(table_offset, table_len)) = self.directory.get(tag) else {
            return Ok(None);
        };
        let len_u64 =
            u64::try_from(len).map_err(|_| Error::InvalidQuery("table range overflow"))?;
        let end = u64::from(offset)
            .checked_add(len_u64)
            .ok_or(Error::InvalidQuery("table range overflow"))?;
        if end > table_len as u64 {
            return Err(Error::InvalidQuery(
                "requested table range exceeds table length",
            ));
        }
        if len == 0 {
            return Ok(Some(Vec::new()));
        }
        let part =
            usize::try_from(offset).map_err(|_| Error::InvalidQuery("table offset overflow"))?;
        let mut bytes = alloc_zeroed(len)?;
        self.read(tag, table_offset, part, &mut bytes)?;
        Ok(Some(bytes))
    }

    pub(super) fn prefix(&mut self, tag: &[u8; 4], limit: usize) -> Result<Vec<u8>, Error> {
        #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
        if let Input::Native(face) = self.input {
            return face.table_prefix(tag, limit, self.control);
        }
        let Some(&(offset, len)) = self.directory.get(tag) else {
            return Ok(Vec::new());
        };
        let mut bytes = alloc_zeroed(len.min(limit))?;
        self.read(tag, offset, 0, &mut bytes)?;
        Ok(bytes)
    }

    pub(super) fn cmap(&mut self, limits: &FontLimits) -> Result<Vec<u8>, Error> {
        let limit = limits
            .max_system_cmap_table_bytes
            .min(limits.max_system_cmap_bytes);
        if let Some(&(_, len)) = self.directory.get(b"cmap") {
            check_limit(
                ResourceKind::SystemCmapTableBytes,
                len,
                limits.max_system_cmap_table_bytes,
            )?;
            check_limit(
                ResourceKind::SystemCmapBytes,
                len,
                limits.max_system_cmap_bytes,
            )?;
        }
        self.prefix(b"cmap", limit.saturating_add(1))
    }

    #[cfg(feature = "cluster-fallback")]
    pub(super) fn shaping(&mut self) -> Result<Option<ShapingTables>, Error> {
        use crate::coverage::cluster::{MAX_SHAPING_TABLE_BYTES, SHAPING_TABLES};
        let mut tables = Vec::new();
        for tag in [b"head", b"maxp"].into_iter().chain(SHAPING_TABLES) {
            self.control.check(Stage::Query)?;
            let limit = match tag {
                b"head" => 54,
                b"maxp" => 32,
                _ => MAX_SHAPING_TABLE_BYTES + 1,
            };
            if self
                .directory
                .get(tag)
                .is_some_and(|&(_, len)| len > MAX_SHAPING_TABLE_BYTES)
            {
                return Ok(None);
            }
            let table = self.prefix(tag, limit)?;
            if table.len() > MAX_SHAPING_TABLE_BYTES {
                return Ok(None);
            }
            if !table.is_empty() {
                tables.push((tag, table));
            }
        }
        Ok(Some(tables))
    }

    #[cfg(all(
        feature = "platform-query",
        any(
            windows,
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    pub(super) fn validate_platform(
        &mut self,
        expected: &crate::platform::PlatformFace,
        bytes: &[u8],
    ) -> Result<(), Error> {
        let raw = RawFace::parse(bytes, 0).map_err(|_| invalid("invalid platform SFNT"))?;
        if let Some(names) = raw.table(b"name")
            && let Some(name) = expected.post_script_name.as_deref()
            && !crate::names::has_post_script_name(names, name)
        {
            return Err(source_changed(
                self.path,
                "platform PostScript identity changed",
            ));
        }
        #[cfg(windows)]
        if let Some(identity) = &expected.location_identity {
            for (tag, proof) in [b"hmtx", b"HVAR", b"avar"]
                .into_iter()
                .zip(identity.metrics)
            {
                let len = self.directory.get(tag).map(|&(_, len)| len);
                if len != proof.map(|(size, _)| size) {
                    return Err(source_changed(
                        self.path,
                        "DirectWrite metric length changed",
                    ));
                }
                if let (Some(data), Some((_, digest))) = (raw.table(tag), proof)
                    && crate::face::digest(data, self.control, Stage::Load)? != digest
                {
                    return Err(source_changed(
                        self.path,
                        "DirectWrite metric identity changed",
                    ));
                }
            }
            if let Some(digest) = identity.fvar
                && (!self.directory.contains_key(b"fvar")
                    || match raw.table(b"fvar") {
                        Some(data) => {
                            crate::face::digest(data, self.control, Stage::Load)? != digest
                        }
                        None => false,
                    })
            {
                return Err(source_changed(self.path, "DirectWrite fvar changed"));
            }
        }
        Ok(())
    }

    pub(super) fn assemble(
        &mut self,
        filter: &TableSnapshotFilter,
        bitmap_strikes: BitmapStrikeFilter,
        budget: FontByteBudget,
    ) -> Result<Vec<u8>, Error> {
        filter.validate(|tag| self.directory.contains_key(tag))?;

        enum TableSource {
            RawRange {
                tag: [u8; 4],
                offset: u32,
            },
            Inline(Vec<u8>),
            PrunedStream {
                tag: [u8; 4],
                table_offset: u32,
                plan: super::bitmap::PrunedStreamPlan,
            },
        }

        let directory = self.directory.clone();
        let mut overrides: BTreeMap<[u8; 4], TableSource> = BTreeMap::new();

        if !bitmap_strikes.is_all() {
            if filter.retains(b"sbix")
                && let Some(&(sbix_offset, sbix_len)) = directory.get(b"sbix")
                && let Ok(sbix_len_u32) = u32::try_from(sbix_len)
                && let super::bitmap::SbixPlan::Pruned(plan) = super::bitmap::plan_sbix_prune(
                    sbix_len_u32,
                    bitmap_strikes,
                    self.control,
                    |off, dest| self.read(b"sbix", sbix_offset, off as usize, dest),
                )?
            {
                overrides.insert(
                    *b"sbix",
                    TableSource::PrunedStream {
                        tag: *b"sbix",
                        table_offset: sbix_offset,
                        plan,
                    },
                );
            }

            for (loc_tag, data_tag) in [(b"CBLC", b"CBDT"), (b"EBLC", b"EBDT")] {
                if filter.retains(loc_tag)
                    && filter.retains(data_tag)
                    && let Some(&(loc_off, loc_len)) = directory.get(loc_tag)
                    && let Some(&(data_off, data_len)) = directory.get(data_tag)
                    && (8..=super::bitmap::MAX_CBLC_TABLE_BYTES).contains(&loc_len)
                    && data_len >= 4
                    && let Ok(data_len_u32) = u32::try_from(data_len)
                {
                    let mut loc_bytes = alloc_zeroed(loc_len)?;
                    self.read(loc_tag, loc_off, 0, &mut loc_bytes)?;
                    let mut data_hdr = [0u8; 4];
                    self.read(data_tag, data_off, 0, &mut data_hdr)?;
                    if let super::bitmap::BitmapPairPlan::Pruned {
                        loc_bytes: pruned_loc,
                        data_plan,
                    } = super::bitmap::plan_eblc_cbdt_prune(
                        &loc_bytes,
                        data_hdr,
                        data_len_u32,
                        bitmap_strikes,
                        budget,
                        self.control,
                    )? {
                        overrides.insert(*loc_tag, TableSource::Inline(pruned_loc));
                        overrides.insert(
                            *data_tag,
                            TableSource::PrunedStream {
                                tag: *data_tag,
                                table_offset: data_off,
                                plan: data_plan,
                            },
                        );
                    }
                }
            }
        }

        let entries: Vec<(u32, usize, TableSource)> = directory
            .into_iter()
            .filter(|(tag, _)| filter.retains(tag))
            .map(|(tag, (offset, len))| {
                let tag_u32 = u32::from_be_bytes(tag);
                if let Some(overridden) = overrides.remove(&tag) {
                    let out_len = match &overridden {
                        TableSource::Inline(bytes) => bytes.len(),
                        TableSource::PrunedStream { plan, .. } => plan.total_len,
                        TableSource::RawRange { .. } => len,
                    };
                    (tag_u32, out_len, overridden)
                } else {
                    (tag_u32, len, TableSource::RawRange { tag, offset })
                }
            })
            .collect();

        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        use sha2::{Digest, Sha256};
        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        let mut hash = Sha256::new();
        crate::sfnt::from_ranges(
            entries,
            budget,
            self.control,
            self.path,
            |source, part, dest| match source {
                TableSource::RawRange { tag, offset } => {
                    self.read(tag, *offset, part, dest)?;
                    #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
                    if let Some((_, len, expected)) = self
                        .probe
                        .and_then(|p| p.tables.iter().find(|(probe_tag, ..)| probe_tag == tag))
                        && part < *len
                    {
                        let take = (*len - part).min(dest.len());
                        hash.update(&dest[..take]);
                        if part + take == *len
                            && ContentDigest::from(hash.finalize_reset()) != *expected
                        {
                            return Err(source_changed(self.path, "scanned table changed"));
                        }
                    }
                    Ok(())
                }
                TableSource::Inline(bytes) => {
                    let end = part
                        .checked_add(dest.len())
                        .ok_or_else(|| invalid("inline table range overflow"))?;
                    let slice = bytes
                        .get(part..end)
                        .ok_or_else(|| invalid("inline table range out of bounds"))?;
                    dest.copy_from_slice(slice);
                    Ok(())
                }
                TableSource::PrunedStream {
                    tag,
                    table_offset,
                    plan,
                } => plan.read_chunk(part, dest, |src_off, dst| {
                    self.read(tag, *table_offset, src_off as usize, dst)
                }),
            },
        )
    }
}

#[cfg(all(test, feature = "fs", not(target_family = "wasm")))]
thread_local! {
    #[cfg_attr(
        target_os = "android",
        allow(clippy::missing_const_for_thread_local, reason = "Android's emulated TLS triggers this lint even for a const initializer")
    )]
    static READS: std::cell::RefCell<Option<Vec<std::ops::Range<u64>>>> = const { std::cell::RefCell::new(None) };
}
#[cfg(test)]
mod tests;
