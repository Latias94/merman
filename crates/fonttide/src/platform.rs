//! Opt-in queries against the host's native font service.

use crate::control::{Checkpoint, Stage};
use crate::error::Error;
#[cfg(any(
    windows,
    target_os = "macos",
    target_os = "linux",
    target_os = "freebsd"
))]
use crate::face::ResolvedFace;
#[cfg(any(
    windows,
    target_os = "macos",
    target_os = "linux",
    target_os = "freebsd"
))]
use crate::query::{FontMatch, FontQuery, GlyphFallback};
#[cfg(any(windows, target_os = "linux", target_os = "freebsd"))]
use crate::{error::source_changed, face::Variation};
#[cfg(any(windows, target_os = "macos"))]
use crate::{
    face::{FontStretch as Stretch, FontStyle as Style, FontWeight as Weight},
    query::{FamilyName, GenericFamily, best_explicit, style_rank},
};
#[cfg(any(windows, target_os = "macos"))]
use std::collections::HashMap;
#[cfg(any(windows, target_os = "linux", target_os = "freebsd"))]
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use std::sync::OnceLock;
#[cfg(any(
    windows,
    target_os = "macos",
    target_os = "linux",
    target_os = "freebsd"
))]
use std::sync::{Arc, Mutex};
#[cfg(target_os = "macos")]
use ttf_parser::{name, name_id};

#[cfg(target_os = "macos")]
pub(crate) mod coretext;
#[cfg(windows)]
mod dwrite;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod fontconfig;
#[cfg(target_os = "macos")]
pub(crate) mod sfnt;

/// A handle to the native font service. Opening it performs no directory scan in Rust.
/// Service calls are synchronous, with cooperative checks between calls.
#[derive(Clone)]
pub struct PlatformCatalog {
    #[cfg(windows)]
    dwrite: Arc<dwrite::Catalog>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fontconfig: Arc<Mutex<Arc<fontconfig::Catalog>>>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    generation: Arc<OnceLock<Arc<fontconfig::Catalog>>>,
    #[cfg(any(windows, target_os = "macos"))]
    family_cache: Arc<Mutex<FamilyCache>>,
    #[cfg(not(any(
        windows,
        target_os = "macos",
        target_os = "linux",
        target_os = "freebsd"
    )))]
    _unavailable: (),
}

impl PlatformCatalog {
    /// Opens Core Text, DirectWrite, or Fontconfig on the corresponding host.
    pub fn open(control: &dyn Checkpoint) -> Result<Self, Error> {
        control.check(Stage::Admission)?;
        #[cfg(any(
            windows,
            target_os = "macos",
            target_os = "linux",
            target_os = "freebsd"
        ))]
        {
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            let config = Arc::new(fontconfig::Catalog::new()?);
            let platform = Self {
                #[cfg(windows)]
                dwrite: Arc::new(dwrite::Catalog::new()?),
                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                fontconfig: Arc::new(Mutex::new(config.clone())),
                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                generation: Arc::new(OnceLock::from(config)),
                #[cfg(any(windows, target_os = "macos"))]
                family_cache: Arc::default(),
            };
            control.check(Stage::Admission)?;
            Ok(platform)
        }
        #[cfg(not(any(
            windows,
            target_os = "macos",
            target_os = "linux",
            target_os = "freebsd"
        )))]
        Err(Error::PlatformDiscoveryUnavailable {
            service: std::env::consts::OS,
        })
    }

    pub fn service(&self) -> &'static str {
        #[cfg(windows)]
        return "DirectWrite";
        #[cfg(target_os = "macos")]
        return "Core Text";
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        return "Fontconfig";
        #[cfg(not(any(
            windows,
            target_os = "macos",
            target_os = "linux",
            target_os = "freebsd"
        )))]
        std::env::consts::OS
    }

    /// Asks the host for a usable default family without retaining font bytes.
    pub fn default_family(&self, control: &dyn Checkpoint) -> Result<Option<String>, Error> {
        control.check(Stage::Query)?;
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        return self.config()?.default_family(control);
        #[cfg(any(windows, target_os = "macos"))]
        {
            for family in [GenericFamily::SansSerif, GenericFamily::Serif] {
                for name in family_names(&FamilyName::Generic(family)) {
                    let query = FamilyQuery::new(name, &FontQuery::default(), None);
                    let candidates = self.family_candidates(query, control)?;
                    if default_family_eligible(&candidates, control)? {
                        control.check(Stage::Query)?;
                        return Ok(Some(name.to_owned()));
                    }
                    control.check(Stage::Query)?;
                }
            }
            Ok(None)
        }
        #[cfg(not(any(
            windows,
            target_os = "macos",
            target_os = "linux",
            target_os = "freebsd"
        )))]
        Err(Error::PlatformDiscoveryUnavailable {
            service: self.service(),
        })
    }

    #[cfg(any(
        windows,
        target_os = "macos",
        target_os = "linux",
        target_os = "freebsd"
    ))]
    pub(crate) fn for_operation(&self) -> Self {
        #[cfg(target_os = "macos")]
        let _ = self;
        Self {
            #[cfg(windows)]
            dwrite: Arc::new(self.dwrite.for_operation()),
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            fontconfig: self.fontconfig.clone(),
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            generation: Arc::default(),
            #[cfg(any(windows, target_os = "macos"))]
            family_cache: Arc::default(),
        }
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn config(&self) -> Result<&fontconfig::Catalog, Error> {
        if let Some(config) = self.generation.get() {
            return Ok(config);
        }
        let mut current = self.fontconfig.lock().map_err(|_| poisoned())?;
        if let Some(config) = self.generation.get() {
            return Ok(config);
        }
        let fresh = current.refreshed()?;
        *current = fresh.clone();
        Ok(self.generation.get_or_init(|| fresh))
    }

    #[cfg(any(
        windows,
        target_os = "macos",
        target_os = "linux",
        target_os = "freebsd"
    ))]
    pub(crate) fn select(
        &self,
        font: &FontQuery,
        explicit: &[ResolvedFace],
        fallback: Option<GlyphFallback<'_>>,
        control: &dyn Checkpoint,
        accept: &mut AcceptFont<'_>,
    ) -> Result<Option<FontMatch>, Error> {
        control.check(if fallback.is_some() {
            Stage::Fallback
        } else {
            Stage::Query
        })?;
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        return self
            .config()?
            .select(font, explicit, fallback, control, accept);
        #[cfg(any(windows, target_os = "macos"))]
        self.select_families(font, explicit, fallback, control, accept)
    }

    #[cfg(any(windows, target_os = "linux", target_os = "freebsd"))]
    pub(crate) fn fallback(
        &self,
        request: GlyphFallback<'_>,
        base: &ResolvedFace,
        control: &dyn Checkpoint,
        accept: &mut AcceptFallback<'_>,
    ) -> Result<Option<FontMatch>, Error> {
        control.check(Stage::Fallback)?;
        #[cfg(windows)]
        return self
            .dwrite
            .fallback(request, base.metadata(), control, accept);
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            let (weight, stretch, style) = request.style(base.metadata());
            let family = base.metadata().family();
            let mut first_missing = None;
            let result = self.config()?.candidates(
                fontconfig::Query {
                    families: family.as_slice(),
                    weight,
                    stretch,
                    style,
                    text: Some(request.text),
                    language: request.language,
                    rtl: request.rtl,
                },
                control,
                None,
                |candidate, _| {
                    accept(candidate).or_else(|error| {
                        fontconfig::defer_missing_source(error, &mut first_missing)
                    })
                },
            )?;
            match (result, first_missing) {
                (None, Some(error)) => Err(error),
                (selected, _) => Ok(selected),
            }
        }
    }
}

#[cfg(any(
    windows,
    target_os = "macos",
    target_os = "linux",
    target_os = "freebsd"
))]
fn poisoned() -> Error {
    Error::State("native font catalog state is poisoned")
}

#[cfg(any(windows, target_os = "linux", target_os = "freebsd"))]
pub(crate) type AcceptFallback<'a> =
    dyn FnMut(FontCandidate) -> Result<Option<FontMatch>, Error> + 'a;
#[cfg(any(
    windows,
    target_os = "macos",
    target_os = "linux",
    target_os = "freebsd"
))]
pub(crate) type AcceptFont<'a> =
    dyn FnMut(FontSelection, bool) -> Result<Option<FontMatch>, Error> + 'a;

#[cfg(any(
    windows,
    target_os = "macos",
    target_os = "linux",
    target_os = "freebsd"
))]
pub(crate) struct FontSelection {
    pub(crate) candidate: FontCandidate,
    pub(crate) family_fallback_used: bool,
}

#[cfg(any(
    windows,
    target_os = "macos",
    target_os = "linux",
    target_os = "freebsd"
))]
#[derive(Clone)]
pub(crate) enum FontCandidate {
    Loaded(ResolvedFace),
    #[cfg(target_os = "macos")]
    Native(coretext::NativeFace),
    #[cfg(any(windows, target_os = "linux", target_os = "freebsd"))]
    File {
        path: PathBuf,
        index: u32,
        expected: Arc<PlatformFace>,
    },
}

#[cfg(any(windows, target_os = "linux", target_os = "freebsd"))]
pub(crate) const MAX_FVAR_TABLE_BYTES: usize = 1024 * 1024;

#[cfg(windows)]
#[derive(Clone, Copy)]
pub(crate) struct DwriteFileIdentity {
    pub(crate) last_write_time: u64,
    pub(crate) hmtx_len: usize,
    pub(crate) hvar_len: Option<usize>,
    pub(crate) avar_len: Option<usize>,
    pub(crate) metrics_digest: [u8; 32],
}

#[cfg(windows)]
impl DwriteFileIdentity {
    pub(crate) fn metric_tables(self) -> [(&'static [u8; 4], Option<usize>); 3] {
        [
            (b"hmtx", Some(self.hmtx_len)),
            (b"HVAR", self.hvar_len),
            (b"avar", self.avar_len),
        ]
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "freebsd"))]
#[derive(Clone)]
pub(crate) struct PlatformFace {
    index: u32,
    family: String,
    post_script_name: Option<String>,
    other_families: Vec<String>,
    pub(crate) variations: Vec<Variation>,
    pub(crate) fallback_scale: f32,
    #[cfg(windows)]
    pub(crate) dwrite_identity: Option<DwriteFileIdentity>,
    #[cfg(windows)]
    pub(crate) fvar_digest: Option<[u8; 32]>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub(crate) named_instance: Option<u16>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    // An empty list requires any exact UVS. Otherwise each listed pair needs a variant glyph.
    pub(crate) required_uvs: Option<Vec<(char, char)>>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub(crate) unmapped_uvs_marks: Vec<char>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub(crate) allowed_symbol_pages: Option<[bool; 2]>,
}

#[cfg(any(windows, target_os = "linux", target_os = "freebsd"))]
impl PlatformFace {
    fn into_file(self, path: PathBuf) -> FontCandidate {
        FontCandidate::File {
            path,
            index: self.index,
            expected: Arc::new(self),
        }
    }

    pub(crate) fn has_variations(&self) -> bool {
        #[cfg(windows)]
        if self.fvar_digest.is_some() {
            return true;
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if self.named_instance.is_some() {
            return true;
        }
        !self.variations.is_empty()
    }

    #[cfg(windows)]
    pub(crate) fn metadata_bytes(&self) -> usize {
        self.family.len()
            + self.post_script_name.as_ref().map_or(0, String::len)
            + self
                .other_families
                .iter()
                .map(|name| size_of::<String>() + name.len())
                .sum::<usize>()
            + self.variations.len() * size_of::<Variation>()
    }

    pub(crate) fn validate(&self, face: &ResolvedFace, path: &Path) -> Result<(), Error> {
        if face.face_index() != self.index
            || !self
                .post_script_name
                .as_deref()
                .is_none_or(|name| matches_post_script_name(face, name))
            || !(face.metadata().matches_family(&self.family)
                || self
                    .other_families
                    .iter()
                    .any(|name| face.metadata().matches_family(name)))
        {
            return Err(source_changed(
                path,
                "font identity changed after platform lookup; retry the operation",
            ));
        }
        Ok(())
    }
}

#[cfg(any(windows, target_os = "macos"))]
#[derive(PartialEq, Eq, Hash)]
struct FamilyQuery {
    name: String,
    weight: Weight,
    stretch: Stretch,
    style: Style,
    language: Option<String>,
}

#[cfg(any(windows, target_os = "macos"))]
impl FamilyQuery {
    fn new(name: &str, font: &FontQuery, language: Option<&str>) -> Self {
        Self {
            name: name.to_owned(),
            weight: font.weight,
            stretch: font.stretch,
            style: font.style,
            language: language.map(str::to_owned),
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
#[derive(Default)]
struct FamilyCache {
    entries: HashMap<FamilyQuery, Arc<[FamilyFace]>>,
    bytes: usize,
    #[cfg(windows)]
    cmap_bytes: usize,
}

#[cfg(any(windows, target_os = "macos"))]
struct FamilyFace {
    candidate: FontCandidate,
    #[cfg(windows)]
    coverage: Option<dwrite::FamilyCoverage>,
}

#[cfg(any(windows, target_os = "macos"))]
fn default_family_eligible(
    candidates: &[FamilyFace],
    _control: &dyn Checkpoint,
) -> Result<bool, Error> {
    #[cfg(windows)]
    return Ok(!candidates.is_empty());
    #[cfg(target_os = "macos")]
    {
        for face in candidates {
            if let FontCandidate::Native(native) = &face.candidate
                && native.check_eligibility(None, true, _control)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(any(windows, target_os = "macos"))]
impl PlatformCatalog {
    fn select_families(
        &self,
        font: &FontQuery,
        explicit: &[ResolvedFace],
        fallback: Option<GlyphFallback<'_>>,
        control: &dyn Checkpoint,
        accept: &mut AcceptFont<'_>,
    ) -> Result<Option<FontMatch>, Error> {
        let language = fallback
            .and_then(|request| request.language)
            .or(font.language.as_deref());
        let generic = font
            .family_fallback
            .filter(|_| fallback.is_none())
            .map(FamilyName::Generic);
        let stage = if fallback.is_some() {
            Stage::Fallback
        } else {
            Stage::Query
        };
        for (index, family) in font.families.iter().chain(generic.as_ref()).enumerate() {
            control.check(stage)?;
            let family_fallback_used = index == font.families.len();
            let implicit = matches!(family, FamilyName::Generic(_));
            let mut try_candidate = |candidate| {
                accept(
                    FontSelection {
                        candidate,
                        family_fallback_used,
                    },
                    implicit,
                )
            };
            if let Some(face) = best_explicit(explicit, family, font, control, stage)?
                && let Some(selected) = try_candidate(FontCandidate::Loaded(face))?
            {
                return Ok(Some(selected));
            }
            for name in family_names(family) {
                for face in
                    &*self.family_candidates(FamilyQuery::new(name, font, language), control)?
                {
                    control.check(stage)?;
                    #[cfg(windows)]
                    if let Some(fallback) = fallback
                        && face.coverage.as_ref().is_some_and(|coverage| {
                            !coverage.may_cover(fallback.text, fallback.rtl)
                        })
                    {
                        continue;
                    }
                    if let Some(selected) = try_candidate(face.candidate.clone())? {
                        return Ok(Some(selected));
                    }
                }
            }
        }
        Ok(None)
    }

    fn family_candidates(
        &self,
        query: FamilyQuery,
        control: &dyn Checkpoint,
    ) -> Result<Arc<[FamilyFace]>, Error> {
        const MAX_ENTRIES: usize = 512;
        const MAX_BYTES: usize = 512 * 1024;
        #[cfg(windows)]
        const MAX_CMAP_BYTES: usize = 512 * 1024;

        control.check(Stage::Query)?;
        let cache = self.family_cache.lock().map_err(|_| poisoned())?;
        if let Some(candidates) = cache.entries.get(&query) {
            return Ok(candidates.clone());
        }
        #[cfg(windows)]
        let available = if cache.entries.len() < MAX_ENTRIES {
            MAX_CMAP_BYTES - cache.cmap_bytes
        } else {
            0
        };
        drop(cache);
        #[cfg(windows)]
        let mut remaining = available;
        #[cfg(windows)]
        let candidates: Arc<[FamilyFace]> = self
            .dwrite
            .family_candidates(&query, control, &mut remaining)?
            .into();
        #[cfg(target_os = "macos")]
        let candidates: Arc<[FamilyFace]> = {
            let faces = if query.name == "system-ui" {
                coretext::system_ui(
                    query.weight,
                    query.stretch,
                    query.style,
                    query.language.as_deref(),
                    control,
                )?
                .into_iter()
                .collect()
            } else {
                coretext::named_candidates(
                    &query.name,
                    query.weight,
                    query.stretch,
                    query.style,
                    control,
                )?
            };
            faces
                .into_iter()
                .map(|face| FamilyFace {
                    candidate: FontCandidate::Native(face),
                })
                .collect()
        };
        control.check(Stage::Query)?;
        let bytes = candidates.iter().fold(
            size_of::<FamilyQuery>()
                + query.name.len()
                + query.language.as_ref().map_or(0, String::len),
            |sum, face| {
                sum.saturating_add(size_of::<FamilyFace>())
                    .saturating_add(candidate_metadata_bytes(&face.candidate))
            },
        );
        let mut cache = self.family_cache.lock().map_err(|_| poisoned())?;
        if let Some(candidates) = cache.entries.get(&query) {
            return Ok(candidates.clone());
        }
        let fits = cache.entries.len() < MAX_ENTRIES && bytes <= MAX_BYTES - cache.bytes;
        #[cfg(windows)]
        let fits = fits && available - remaining <= MAX_CMAP_BYTES - cache.cmap_bytes;
        if fits {
            cache.bytes += bytes;
            #[cfg(windows)]
            {
                cache.cmap_bytes += available - remaining;
            }
            cache.entries.insert(query, candidates.clone());
        }
        Ok(candidates)
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn candidate_metadata_bytes(candidate: &FontCandidate) -> usize {
    match candidate {
        FontCandidate::Loaded(_) => 0,
        #[cfg(target_os = "macos")]
        FontCandidate::Native(face) => {
            face.diagnostic_path().as_os_str().len()
                + face.family.len()
                + face.post_script_name.len()
                + std::mem::size_of_val(face.variations.as_slice())
        }
        #[cfg(windows)]
        FontCandidate::File { path, expected, .. } => {
            path.as_os_str().len() + expected.metadata_bytes()
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn family_names(family: &FamilyName) -> Vec<&str> {
    let generic = match family {
        FamilyName::Named(name) => return vec![name],
        FamilyName::Generic(generic) => generic,
    };
    use GenericFamily::{Cursive, Fantasy, Monospace, SansSerif, Serif, SystemUi};
    #[cfg(windows)]
    return match generic {
        SystemUi => vec!["Segoe UI", "Arial"],
        SansSerif => vec!["Arial", "Segoe UI", "Tahoma"],
        Serif => vec!["Times New Roman", "Georgia", "Cambria"],
        Monospace => vec!["Consolas", "Courier New", "Lucida Console"],
        Cursive => vec!["Segoe Script", "Comic Sans MS", "Segoe UI"],
        Fantasy => vec!["Impact", "Segoe UI"],
    };
    #[cfg(target_os = "macos")]
    match generic {
        SystemUi => vec!["system-ui", "Helvetica", "Arial"],
        SansSerif => vec!["Helvetica", "Arial", "Helvetica Neue"],
        Serif => vec!["Times", "Times New Roman", "Georgia"],
        Monospace => vec!["Courier", "Menlo", "Courier New"],
        Cursive => vec!["Apple Chancery", "Helvetica"],
        Fantasy => vec!["Papyrus", "Helvetica"],
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn css_width(stretch: Stretch) -> f32 {
    stretch.percentage()
}

#[cfg(target_os = "macos")]
fn ranked_faces<T>(
    faces: Vec<(T, Weight, Stretch, Style)>,
    weight: Weight,
    stretch: Stretch,
    style: Style,
) -> Vec<T> {
    ranked_axis_faces(
        faces
            .into_iter()
            .map(|(face, weight, stretch, style)| {
                (face, f32::from(weight.0), css_width(stretch), style)
            })
            .collect(),
        f32::from(weight.0),
        css_width(stretch),
        style,
    )
}

#[cfg(any(windows, target_os = "macos"))]
fn ranked_axis_faces<T>(
    mut faces: Vec<(T, f32, f32, Style)>,
    weight: f32,
    width: f32,
    style: Style,
) -> Vec<T> {
    faces.sort_by_key(|&(_, candidate_weight, candidate_width, candidate_style)| {
        style_rank(
            weight,
            width,
            style,
            candidate_weight,
            candidate_width,
            candidate_style,
        )
    });
    faces.into_iter().map(|(face, ..)| face).collect()
}

#[cfg(any(
    windows,
    target_os = "macos",
    target_os = "linux",
    target_os = "freebsd"
))]
fn matches_post_script_name(face: &ResolvedFace, expected: &str) -> bool {
    face.metadata().post_script_name.as_deref() == Some(expected)
        || face
            .parser_face()
            .and_then(|face| face.raw_face().table(ttf_parser::Tag::from_bytes(b"name")))
            .is_some_and(|table| crate::names::has_post_script_name(table, expected))
}

#[cfg(target_os = "macos")]
fn post_script_name_matches(table: name::Table<'_>, expected: &str) -> bool {
    table.names.into_iter().any(|record| {
        record.name_id == name_id::POST_SCRIPT_NAME
            && (record.to_string().is_some_and(|name| name == expected)
                // PostScript names are ASCII, including Macintosh Roman name records.
                || (record.platform_id == ttf_parser::PlatformId::Macintosh
                    && record.encoding_id == 0
                    && record.name.is_ascii()
                    && record.name == expected.as_bytes()))
    })
}

#[cfg(target_os = "macos")]
fn matches_family(face: &ResolvedFace, expected: &str) -> bool {
    face.metadata().matches_family(expected)
}

#[cfg(target_os = "macos")]
fn family_names_match(table: name::Table<'_>, expected: &str) -> bool {
    table.names.into_iter().any(|record| {
        matches!(
            record.name_id,
            name_id::FAMILY | name_id::TYPOGRAPHIC_FAMILY | name_id::WWS_FAMILY
        ) && record
            .to_string()
            .is_some_and(|family| unicase::eq(family.as_str(), expected))
    })
}
