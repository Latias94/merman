#[cfg(any(test, all(feature = "system-fonts", not(target_family = "wasm"))))]
use super::ExportError;
#[cfg(any(
    all(
        feature = "system-fonts",
        not(feature = "native-fonts"),
        not(target_family = "wasm")
    ),
    test
))]
use super::font_selection::FontSelectionPolicy;
use super::{OperationControl, Result, export_checkpoint};
#[cfg(any(all(feature = "system-fonts", not(target_family = "wasm")), test))]
use merman_render::text::{FontCatalog, FontSource, FontSourcePolicy};
use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;
#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// Effective font-source order admitted for one native export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExportFontMode {
    /// Resolve only from fonts discovered on the host system.
    SystemOnly,
    /// A caller-provided native context supplied both measurement and painting fonts.
    NativeContext,
}

impl ExportFontMode {
    /// Returns the stable external identifier for this source order.
    pub const fn id(self) -> &'static str {
        match self {
            Self::SystemOnly => "system-only",
            Self::NativeContext => "native-context",
        }
    }
}

/// Frozen font-resolution evidence for one concrete native export target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportFontPlan {
    source_mode: ExportFontMode,
    used_system_fonts: bool,
    family_fallback_used: bool,
    glyph_fallback_used: bool,
    unresolved_font_request: bool,
    unresolved_glyph_fallback: bool,
    unclassified_face_count: usize,
    notdef_glyph_count: usize,
    omission_samples: usvg::FontOmissionSamples,
}

impl ExportFontPlan {
    /// Returns the admitted source mode for the native operation.
    pub const fn source_mode(self) -> ExportFontMode {
        self.source_mode
    }

    /// Returns whether the final usvg tree contains a visible glyph from a host system face.
    pub const fn used_system_fonts(self) -> bool {
        self.used_system_fonts
    }

    /// Returns whether a requested font-family list needed a generic or last-resort face.
    pub const fn family_fallback_used(self) -> bool {
        self.family_fallback_used
    }

    /// Returns whether a character needed a different face from the selected family face.
    pub const fn glyph_fallback_used(self) -> bool {
        self.glyph_fallback_used
    }

    /// Returns whether a visible text span lacked a usable primary face.
    pub const fn unresolved_font_request(self) -> bool {
        self.unresolved_font_request
    }

    /// Returns whether final visible text has unresolved glyph coverage.
    pub const fn unresolved_glyph_fallback(self) -> bool {
        self.unresolved_glyph_fallback
    }

    /// Returns the number of final font faces absent from the operation's admitted sources.
    pub const fn unclassified_face_count(self) -> usize {
        self.unclassified_face_count
    }

    /// Returns the number of final positioned glyphs that resolved to `.notdef`.
    pub const fn notdef_glyph_count(self) -> usize {
        self.notdef_glyph_count
    }

    /// Sample font-family names from visible spans that lacked a primary face.
    pub fn missing_font_families(&self) -> impl Iterator<Item = &str> {
        self.omission_samples.families()
    }

    /// Sample codepoints from visible text with incomplete coverage.
    pub fn missing_characters(&self) -> impl Iterator<Item = char> + '_ {
        self.omission_samples.characters()
    }

    /// Returns whether the concrete parsed output depends on caller-owned or system fonts.
    pub const fn is_host_dependent(self) -> bool {
        matches!(self.source_mode, ExportFontMode::NativeContext) || self.used_system_fonts
    }
}

#[derive(Default)]
struct FontResolutionRecorder {
    family_fallback_used: AtomicBool,
    glyph_fallback_used: AtomicBool,
}

pub(crate) struct ExportFontPlanSeed {
    source_mode: ExportFontMode,
    system_fonts: Arc<usvg::fontdb::Database>,
    recorder: Arc<FontResolutionRecorder>,
    #[cfg(feature = "native-fonts")]
    native_export: Option<crate::fonts::NativeExportFontObserver>,
}

impl ExportFontPlanSeed {
    pub(crate) fn fontless(options: &usvg::Options<'_>) -> Self {
        Self {
            source_mode: ExportFontMode::SystemOnly,
            system_fonts: Arc::clone(&options.fontdb),
            recorder: Arc::new(FontResolutionRecorder::default()),
            #[cfg(feature = "native-fonts")]
            native_export: None,
        }
    }

    #[cfg(feature = "native-fonts")]
    pub(crate) fn from_context(
        context: &crate::NativeFontContext,
        observer: crate::fonts::NativeExportFontObserver,
        source_mode: ExportFontMode,
    ) -> Self {
        Self {
            source_mode,
            // Native contexts classify faces through the operation-local observer, including
            // COW-installed discovery faces that are absent from this initial database snapshot.
            system_fonts: context.fontdb_for_export(),
            recorder: Arc::new(FontResolutionRecorder::default()),
            native_export: Some(observer),
        }
    }

    pub(crate) fn finish_with_tree(
        &self,
        tree: &usvg::Tree,
        control: &OperationControl,
    ) -> Result<ExportFontPlan> {
        export_checkpoint(control)?;
        #[cfg(feature = "native-fonts")]
        let evidence = self.native_export.as_ref().map_or_else(
            || FinalTreeFontEvidence::collect(tree, &self.system_fonts, control),
            |observer| FinalTreeFontEvidence::collect_native(tree, observer, control),
        )?;
        #[cfg(not(feature = "native-fonts"))]
        let evidence = FinalTreeFontEvidence::collect(tree, &self.system_fonts, control)?;
        #[cfg(feature = "native-fonts")]
        let native_facts = self.native_export.as_ref().map(|observer| {
            (
                observer.family_fallback_used(),
                observer.glyph_fallback_used(),
            )
        });
        #[cfg(not(feature = "native-fonts"))]
        let native_facts: Option<(bool, bool)> = None;

        export_checkpoint(control)?;
        Ok(ExportFontPlan {
            source_mode: self.source_mode,
            // Native contexts derive this from visible final glyphs and the exact resolver's
            // operation-local admission record, not from an initial fontdb snapshot.
            used_system_fonts: evidence.used_system_fonts,
            family_fallback_used: self.recorder.family_fallback_used.load(Ordering::Relaxed)
                || native_facts.is_some_and(|facts| facts.0),
            glyph_fallback_used: self.recorder.glyph_fallback_used.load(Ordering::Relaxed)
                || native_facts.is_some_and(|facts| facts.1),
            unresolved_font_request: evidence.no_primary_face,
            unresolved_glyph_fallback: evidence.dropped_notdef || evidence.notdef_glyph_count != 0,
            unclassified_face_count: evidence.unclassified_face_count,
            notdef_glyph_count: evidence.notdef_glyph_count,
            omission_samples: evidence.omission_samples,
        })
    }
}

#[derive(Debug, Default)]
struct FinalTreeFontEvidence {
    used_system_fonts: bool,
    unclassified_face_count: usize,
    notdef_glyph_count: usize,
    no_primary_face: bool,
    dropped_notdef: bool,
    omission_samples: usvg::FontOmissionSamples,
}

impl FinalTreeFontEvidence {
    fn collect(
        tree: &usvg::Tree,
        system_fonts: &usvg::fontdb::Database,
        control: &OperationControl,
    ) -> Result<Self> {
        // Keep the existing Export checkpoint for every live face before walking the tree.
        for _ in 0..system_fonts.len() {
            export_checkpoint(control)?;
        }
        Self::collect_admitted(
            tree,
            SystemFaceMembership::Database(system_fonts),
            BTreeSet::new(),
            control,
        )
    }

    #[cfg(feature = "native-fonts")]
    fn collect_native(
        tree: &usvg::Tree,
        observer: &crate::fonts::NativeExportFontObserver,
        control: &OperationControl,
    ) -> Result<Self> {
        export_checkpoint(control)?;
        #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
        let mut system_faces = BTreeSet::new();
        #[cfg(not(all(feature = "system-fonts", not(target_family = "wasm"))))]
        let system_faces = BTreeSet::new();
        let mut caller_faces = BTreeSet::new();
        if let Some(faces) = observer.admitted_faces() {
            for (&id, source) in faces.iter() {
                export_checkpoint(control)?;
                match source {
                    #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
                    crate::fonts::NativeExportFontSource::System => {
                        system_faces.insert(id);
                    }
                    crate::fonts::NativeExportFontSource::Caller => {
                        caller_faces.insert(id);
                    }
                }
            }
        }
        Self::collect_admitted(
            tree,
            SystemFaceMembership::Observed(system_faces),
            caller_faces,
            control,
        )
    }

    fn collect_admitted(
        tree: &usvg::Tree,
        system_faces: SystemFaceMembership<'_>,
        caller_faces: BTreeSet<usvg::fontdb::ID>,
        control: &OperationControl,
    ) -> Result<Self> {
        let mut walk = FinalTreeFontWalk {
            evidence: Self::default(),
            system_faces,
            caller_faces,
            unclassified_faces: HashSet::new(),
            visited_resources: HashSet::new(),
            control,
        };
        walk.visit_group(tree.root())?;
        walk.evidence.unclassified_face_count = walk.unclassified_faces.len();
        Ok(walk.evidence)
    }
}

enum SystemFaceMembership<'a> {
    Database(&'a usvg::fontdb::Database),
    #[cfg(feature = "native-fonts")]
    Observed(BTreeSet<usvg::fontdb::ID>),
}

impl SystemFaceMembership<'_> {
    fn contains(&self, id: usvg::fontdb::ID) -> bool {
        match self {
            Self::Database(database) => database.face(id).is_some(),
            #[cfg(feature = "native-fonts")]
            Self::Observed(faces) => faces.contains(&id),
        }
    }
}

struct FinalTreeFontWalk<'a> {
    evidence: FinalTreeFontEvidence,
    system_faces: SystemFaceMembership<'a>,
    caller_faces: BTreeSet<usvg::fontdb::ID>,
    unclassified_faces: HashSet<usvg::fontdb::ID>,
    visited_resources: HashSet<*const usvg::Group>,
    control: &'a OperationControl,
}

struct FontWalkFrame<'tree> {
    group: &'tree usvg::Group,
    next_child: usize,
    may_paint: bool,
    propagate_may_paint: bool,
}

impl FinalTreeFontWalk<'_> {
    fn visit_group(&mut self, root: &usvg::Group) -> Result<bool> {
        let mut stack = Vec::new();
        let mut root_may_paint = false;
        self.push_group(&mut stack, root, false)?;

        while !stack.is_empty() {
            let next_node = {
                let frame = stack.last_mut().expect("nonempty font walk stack");
                let children = frame.group.children();
                if frame.next_child < children.len() {
                    let node = &children[frame.next_child];
                    frame.next_child += 1;
                    Some(node)
                } else {
                    None
                }
            };

            if let Some(node) = next_node {
                export_checkpoint(self.control)?;
                match node {
                    usvg::Node::Group(group) => self.push_group(&mut stack, group, true)?,
                    usvg::Node::Text(text) => {
                        self.visit_text(text)?;
                        self.push_group(&mut stack, text.flattened(), true)?;
                    }
                    usvg::Node::Path(path) if path.is_visible() => {
                        let mut painted = false;
                        let mut patterns = [None, None];
                        let mut pattern_count = 0usize;
                        for paint in [
                            path.fill()
                                .filter(|fill| fill.opacity().get() != 0.0)
                                .map(usvg::Fill::paint),
                            path.stroke()
                                .filter(|stroke| stroke.opacity().get() != 0.0)
                                .map(usvg::Stroke::paint),
                        ]
                        .into_iter()
                        .flatten()
                        {
                            painted = true;
                            if let usvg::Paint::Pattern(pattern) = paint {
                                patterns[pattern_count] = Some(pattern.root());
                                pattern_count += 1;
                            }
                        }
                        if painted {
                            stack
                                .last_mut()
                                .expect("nonempty font walk stack")
                                .may_paint = true;
                        }
                        for pattern_root in patterns.into_iter().flatten().rev() {
                            self.push_resource(&mut stack, pattern_root)?;
                        }
                    }
                    usvg::Node::Image(image) if image.is_visible() => {
                        if let usvg::ImageKind::SVG(tree) = image.kind() {
                            self.push_group(&mut stack, tree.root(), true)?;
                        } else {
                            stack
                                .last_mut()
                                .expect("nonempty font walk stack")
                                .may_paint = true;
                        }
                    }
                    usvg::Node::Path(_) | usvg::Node::Image(_) => {}
                }
                continue;
            }

            let finished = stack.pop().expect("nonempty font walk stack");
            if !finished.may_paint {
                continue;
            }
            if finished.propagate_may_paint {
                if let Some(parent) = stack.last_mut() {
                    parent.may_paint = true;
                }
            } else if std::ptr::eq(finished.group, root) {
                root_may_paint = true;
            }

            // Inspect linked roots under the consumer's visibility check. Push in reverse order
            // onto the LIFO stack so clip paths, masks, and filters are visited in the same
            // order as the original recursive traversal.
            for filter in finished.group.filters().iter().rev() {
                self.push_filter_images(&mut stack, filter)?;
            }
            let masks = std::iter::successors(finished.group.mask(), |mask| mask.mask());
            self.push_linked_resources(&mut stack, masks.map(usvg::Mask::root))?;
            let clips = std::iter::successors(finished.group.clip_path(), |clip| clip.clip_path());
            self.push_linked_resources(&mut stack, clips.map(usvg::ClipPath::root))?;
        }

        Ok(root_may_paint)
    }

    fn push_group<'tree>(
        &mut self,
        stack: &mut Vec<FontWalkFrame<'tree>>,
        group: &'tree usvg::Group,
        propagate_may_paint: bool,
    ) -> Result<()> {
        export_checkpoint(self.control)?;
        if group.opacity().get() == 0.0 {
            return Ok(());
        }
        let (no_primary_face, dropped_notdef) = group.text_font_omissions();
        self.evidence.no_primary_face |= no_primary_face;
        self.evidence.dropped_notdef |= dropped_notdef;
        if let Some(samples) = group.text_font_omission_samples() {
            self.evidence.omission_samples.merge(samples);
        }
        let may_paint = no_primary_face || dropped_notdef || !group.filters().is_empty();
        stack.push(FontWalkFrame {
            group,
            next_child: 0,
            may_paint,
            propagate_may_paint,
        });
        Ok(())
    }

    fn push_filter_images<'tree>(
        &mut self,
        stack: &mut Vec<FontWalkFrame<'tree>>,
        filter: &'tree usvg::filter::Filter,
    ) -> Result<()> {
        use usvg::filter::{Input, Kind};

        // usvg resolves omitted inputs to the previous result or SourceGraphic. Walk
        // back from the final output so each name binds to the nearest preceding result,
        // and only inspect images that can contribute to that output.
        let mut needed_results = HashSet::new();
        let mut image_roots = Vec::new();
        for (offset, primitive) in filter.primitives().iter().rev().enumerate() {
            export_checkpoint(self.control)?;
            if offset != 0 && !needed_results.remove(primitive.result()) {
                continue;
            }
            let mut require_input = |input: &'tree Input| {
                if let Input::Reference(name) = input {
                    needed_results.insert(name.as_str());
                }
            };
            match primitive.kind() {
                Kind::Image(image) => {
                    image_roots.push(image.root());
                }
                Kind::Blend(fe) => {
                    require_input(fe.input1());
                    require_input(fe.input2());
                }
                Kind::Composite(fe) => {
                    require_input(fe.input1());
                    require_input(fe.input2());
                }
                Kind::DisplacementMap(fe) => {
                    require_input(fe.input1());
                    require_input(fe.input2());
                }
                Kind::Merge(fe) => {
                    for input in fe.inputs() {
                        export_checkpoint(self.control)?;
                        require_input(input);
                    }
                }
                Kind::ColorMatrix(fe) => require_input(fe.input()),
                Kind::ComponentTransfer(fe) => require_input(fe.input()),
                Kind::ConvolveMatrix(fe) => require_input(fe.input()),
                Kind::DiffuseLighting(fe) => require_input(fe.input()),
                Kind::DropShadow(fe) => require_input(fe.input()),
                Kind::GaussianBlur(fe) => require_input(fe.input()),
                Kind::Morphology(fe) => require_input(fe.input()),
                Kind::Offset(fe) => require_input(fe.input()),
                Kind::SpecularLighting(fe) => require_input(fe.input()),
                Kind::Tile(fe) => require_input(fe.input()),
                Kind::Flood(_) | Kind::Turbulence(_) => {}
            }
            if needed_results.is_empty() {
                break;
            }
        }
        for root in image_roots.into_iter().rev() {
            self.push_resource(stack, root)?;
        }
        Ok(())
    }

    fn push_resource<'tree>(
        &mut self,
        stack: &mut Vec<FontWalkFrame<'tree>>,
        root: &'tree usvg::Group,
    ) -> Result<bool> {
        if self.visited_resources.insert(std::ptr::from_ref(root)) {
            self.push_group(stack, root, false)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn push_linked_resources<'tree>(
        &mut self,
        stack: &mut Vec<FontWalkFrame<'tree>>,
        roots: impl Iterator<Item = &'tree usvg::Group>,
    ) -> Result<()> {
        let mut unvisited = Vec::new();
        for root in roots {
            // A visited clip or mask owns the same remaining links on every use.
            if !self.visited_resources.insert(std::ptr::from_ref(root)) {
                break;
            }
            unvisited.push(root);
        }
        for root in unvisited.into_iter().rev() {
            self.push_group(stack, root, false)?;
        }
        Ok(())
    }

    fn visit_text(&mut self, text: &usvg::Text) -> Result<()> {
        for span in text.layouted() {
            export_checkpoint(self.control)?;
            if !span.visible {
                continue;
            }
            for glyph in &span.positioned_glyphs {
                export_checkpoint(self.control)?;
                if glyph.id.0 == 0 && span.glyph_has_visible_paint(glyph) {
                    self.evidence.notdef_glyph_count =
                        self.evidence.notdef_glyph_count.saturating_add(1);
                    self.evidence
                        .omission_samples
                        .record_characters(&glyph.text);
                }
                if self.system_faces.contains(glyph.font) {
                    self.evidence.used_system_fonts = true;
                } else if !self.caller_faces.contains(&glyph.font) {
                    self.unclassified_faces.insert(glyph.font);
                }
            }
        }
        Ok(())
    }
}

#[cfg(any(
    all(
        feature = "system-fonts",
        not(feature = "native-fonts"),
        not(target_family = "wasm")
    ),
    test
))]
pub(crate) struct ExportFontEnvironment {
    pub(crate) fontdb: Arc<usvg::fontdb::Database>,
    pub(crate) default_family: String,
    pub(crate) resolver: usvg::FontResolver<'static>,
    pub(crate) plan: ExportFontPlanSeed,
}

#[cfg(any(
    all(
        feature = "system-fonts",
        not(feature = "native-fonts"),
        not(target_family = "wasm")
    ),
    test
))]
impl ExportFontEnvironment {
    pub(crate) fn install(self, options: &mut usvg::Options<'_>) -> ExportFontPlanSeed {
        options.fontdb = self.fontdb;
        options.font_family = self.default_family;
        options.font_resolver = self.resolver;
        self.plan
    }

    #[cfg(test)]
    fn from_resources(
        catalog: &FontCatalog,
        policy: &FontSourcePolicy,
        system_fonts: impl FnOnce() -> (Arc<usvg::fontdb::Database>, Arc<FontSelectionPolicy>),
    ) -> Result<Self> {
        require_system_fonts(catalog, policy)?;
        let (fontdb, selection) = system_fonts();
        Self::new(fontdb, selection)
    }

    fn new(
        fontdb: Arc<usvg::fontdb::Database>,
        selection: Arc<FontSelectionPolicy>,
    ) -> Result<Self> {
        if fontdb.faces().next().is_none() {
            return Err(ExportError::FontSourceUnavailable);
        }
        let recorder = Arc::new(FontResolutionRecorder::default());
        let default_family = selection.default_family(&fontdb).unwrap_or_default();
        let resolver = system_font_resolver(Arc::clone(&fontdb), selection, Arc::clone(&recorder));

        Ok(Self {
            fontdb: Arc::clone(&fontdb),
            default_family,
            resolver,
            plan: ExportFontPlanSeed {
                source_mode: ExportFontMode::SystemOnly,
                system_fonts: fontdb,
                recorder,
                #[cfg(feature = "native-fonts")]
                native_export: None,
            },
        })
    }
}

#[cfg(any(
    all(
        feature = "system-fonts",
        not(feature = "native-fonts"),
        not(target_family = "wasm")
    ),
    test
))]
fn system_font_resolver(
    fontdb: Arc<usvg::fontdb::Database>,
    selection: Arc<FontSelectionPolicy>,
    recorder: Arc<FontResolutionRecorder>,
) -> usvg::FontResolver<'static> {
    let select_fontdb = Arc::clone(&fontdb);
    let select_recorder = Arc::clone(&recorder);
    let fallback_selection = Arc::clone(&selection);

    usvg::FontResolver {
        select_font: Box::new(move |font, combined_db| {
            if let Some(id) = selection.requested(font, &select_fontdb) {
                debug_assert!(combined_db.face(id).is_some());
                return Some(id);
            }
            if let Some(id) = selection.fallback(font, &select_fontdb) {
                debug_assert!(combined_db.face(id).is_some());
                select_recorder
                    .family_fallback_used
                    .store(true, Ordering::Relaxed);
                return Some(id);
            }
            None
        }),
        select_fallback: Box::new(move |character, excluded, combined_db| {
            let selected = fallback_selection.glyph_fallback(character, excluded, combined_db);
            if selected.is_some() {
                recorder.glyph_fallback_used.store(true, Ordering::Relaxed);
            }
            selected
        }),
    }
}

#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
fn published_system_fonts<'cache, T>(
    cache: &'cache OnceLock<T>,
    control: &OperationControl,
    load: impl FnOnce() -> Result<T>,
) -> Result<&'cache T> {
    export_checkpoint(control)?;
    if let Some(fonts) = cache.get() {
        return Ok(fonts);
    }
    // Discover outside the OnceLock so each caller can observe its own cancellation and
    // deadline. Only a completed catalog is shared, and failed discovery can be retried.
    let fonts = load()?;
    export_checkpoint(control)?;
    let _ = cache.set(fonts);
    Ok(cache.get().expect("a completed font catalog was published"))
}

#[cfg(any(all(feature = "system-fonts", not(target_family = "wasm")), test))]
pub(crate) fn require_system_fonts(catalog: &FontCatalog, policy: &FontSourcePolicy) -> Result<()> {
    if policy.priority().any(|source| source == FontSource::System)
        && catalog
            .available_sources()
            .any(|source| source == FontSource::System)
    {
        Ok(())
    } else {
        Err(ExportError::FontSourceUnavailable)
    }
}

#[cfg(all(
    feature = "system-fonts",
    feature = "native-fonts",
    not(target_family = "wasm")
))]
fn load_retained_system_fonts(
    options: crate::NativeFontOptions,
    control: &OperationControl,
) -> std::result::Result<crate::NativeFontContext, crate::NativeFontError> {
    #[cfg(feature = "platform-font-query")]
    {
        match options.clone().load_platform(control) {
            Err(crate::NativeFontError::PlatformDiscoveryUnavailable { .. }) => {
                options.load(control)
            }
            result => result,
        }
    }
    #[cfg(not(feature = "platform-font-query"))]
    {
        options.load(control)
    }
}

#[cfg(all(
    feature = "system-fonts",
    feature = "native-fonts",
    not(target_family = "wasm")
))]
pub(crate) fn retained_system_context(
    control: &OperationControl,
) -> Result<crate::NativeFontContext> {
    static FONTS: OnceLock<crate::NativeFontContext> = OnceLock::new();
    let fonts = published_system_fonts(&FONTS, control, || {
        let options = crate::NativeFontOptions::default().with_system_fonts(true);
        let fonts = load_retained_system_fonts(options, control).map_err(|error| match error {
            crate::NativeFontError::EmptyFontSet => ExportError::FontSourceUnavailable,
            error => ExportError::from(error),
        })?;
        Ok(fonts.for_operation(&OperationControl::new()))
    })?;
    Ok(fonts.for_operation(control))
}

#[cfg(all(
    feature = "system-fonts",
    not(feature = "native-fonts"),
    not(target_family = "wasm")
))]
pub(crate) fn retained_system_environment(
    control: &OperationControl,
) -> Result<ExportFontEnvironment> {
    use crate::font_source::*;
    use merman_model::OperationPhase;

    type SystemFonts = (Arc<usvg::fontdb::Database>, Arc<FontSelectionPolicy>);
    static FONTS: OnceLock<SystemFonts> = OnceLock::new();
    let (database, selection) = published_system_fonts(&FONTS, control, || {
        let mut database = usvg::fontdb::Database::new();
        let mut selection = FontSelectionPolicy::default();
        let (mut files, mut bytes, mut faces) = (0_usize, 0_usize, 0_usize);
        visit_system_font_files(
            &system_font_roots(),
            control,
            MAX_DIRECTORY_ENTRIES,
            MAX_DIRECTORY_DEPTH,
            |path| {
                files += 1;
                check_limit("system-files", files, MAX_SYSTEM_FILES)?;
                let mut font = Vec::new();
                read_bounded_into(
                    path,
                    FontByteBudget::new("system-scan-bytes", bytes, MAX_SYSTEM_SCAN_BYTES),
                    control,
                    OperationPhase::Admission,
                    &mut font,
                )?;
                bytes += font.len();
                let collection_faces = if font.len() >= 12 && &font[..4] == b"ttcf" {
                    u32::from_be_bytes([font[8], font[9], font[10], font[11]])
                } else {
                    1
                };
                faces = faces.saturating_add(collection_faces as usize);
                check_limit("system-font-faces", faces, MAX_SYSTEM_FACES)?;
                for id in database.load_font_source(usvg::fontdb::Source::Binary(Arc::new(font))) {
                    control.terminal_checkpoint_at(OperationPhase::Admission)?;
                    selection.admit(id, &database, id);
                }
                Ok(())
            },
        )
        .map_err(|error| match error {
            NativeFontError::Operation(error) => crate::operation::export_terminal_error(error),
            error => ExportError::SystemFontDiscovery(error.to_string()),
        })?;
        selection.configure_generics(&mut database);
        Ok((Arc::new(database), Arc::new(selection)))
    })?;
    ExportFontEnvironment::new(Arc::clone(database), Arc::clone(selection))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font_selection::face_family_name;
    #[cfg(all(feature = "native-fonts", feature = "png"))]
    use merman_render::{environment::RenderEnvironment, svg::finalize_resvg_svg};

    #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
    #[test]
    fn system_font_discovery_does_not_block_other_callers_or_cache_failures() {
        use std::sync::mpsc;
        use std::time::Duration;

        let cache = OnceLock::new();
        let first_control = OperationControl::new();
        let (started_tx, started_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        let wait = Duration::from_secs(2);
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                published_system_fonts(&cache, &first_control, move || {
                    started_tx.send(()).unwrap();
                    resume_rx.recv_timeout(wait).unwrap();
                    Ok(1)
                })
            });
            started_rx.recv_timeout(wait).unwrap();
            let control = OperationControl::new();
            let error = published_system_fonts(&cache, &control, || {
                control.cancel();
                Ok(2)
            })
            .unwrap_err();
            assert!(matches!(error, ExportError::Cancelled(_)));
            assert!(cache.get().is_none());

            let catalog =
                published_system_fonts(&cache, &OperationControl::new(), || Ok(3)).unwrap();
            assert_eq!(*catalog, 3);
            first_control.cancel();
            resume_tx.send(()).unwrap();
            assert!(matches!(
                worker.join().unwrap(),
                Err(ExportError::Cancelled(_))
            ));
            assert!(std::ptr::eq(catalog, cache.get().unwrap()));
        });
    }

    #[test]
    fn embedded_only_policy_rejects_before_system_font_discovery() {
        let result = ExportFontEnvironment::from_resources(
            &FontCatalog::system_fonts(),
            &FontSourcePolicy::embedded_only(),
            || panic!("unavailable font sources must be rejected before discovering system fonts"),
        );

        assert!(matches!(result, Err(ExportError::FontSourceUnavailable)));
    }

    #[test]
    fn system_export_rejects_symbolic_generic_and_preserves_named_opt_in() {
        for fixture in [
            include_bytes!("../tests/fonts/MermanSymbolicTest.ttf").as_slice(),
            include_bytes!("../tests/fonts/MermanPictorialTest.ttf").as_slice(),
        ] {
            let mut database = usvg::fontdb::Database::new();
            database.load_font_data(fixture.to_vec());
            let symbol = face_family_name(database.faces().next().unwrap()).unwrap();
            let symbol_id = database.faces().next().unwrap().id;
            database.load_font_data(
                include_bytes!(
                    "../../merman-render/tests/fixtures/fonts/DejaVuSerif-NativeFilter.ttf"
                )
                .to_vec(),
            );
            let serif_id = database
                .faces()
                .find(|face| face.post_script_name == "DejaVuSerif")
                .unwrap()
                .id;
            database.set_serif_family(symbol.clone());
            database.set_sans_serif_family(symbol.clone());
            let selection = FontSelectionPolicy::from_database(&database);
            selection.configure_generics(&mut database);
            let database = Arc::new(database);
            let options = usvg::Options {
                fontdb: Arc::clone(&database),
                font_resolver: system_font_resolver(
                    database,
                    Arc::new(selection),
                    Arc::new(FontResolutionRecorder::default()),
                ),
                ..Default::default()
            };
            for (family, expected) in [
                ("serif", serif_id),
                ("sans-serif", serif_id),
                (symbol.as_str(), symbol_id),
            ] {
                let source = format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="80"><text x="0" y="40" font-family="{family}">am</text></svg>"#
                );
                let tree = usvg::Tree::from_str(&source, &options).unwrap();
                let usvg::Node::Text(text) = &tree.root().children()[0] else {
                    panic!("text must be painted");
                };
                let glyphs: Vec<_> = text
                    .layouted()
                    .iter()
                    .flat_map(|span| &span.positioned_glyphs)
                    .collect();
                assert!(!glyphs.is_empty(), "family {family} must paint glyphs");
                assert!(
                    glyphs.iter().all(|glyph| glyph.font == expected),
                    "family {family}"
                );
            }
        }
    }

    #[test]
    fn system_export_glyph_fallback_filters_symbols_and_reports_missing_coverage() {
        for fixture in [
            include_bytes!("../tests/fonts/MermanSymbolicTest.ttf").as_slice(),
            include_bytes!("../tests/fonts/MermanPictorialTest.ttf").as_slice(),
        ] {
            for include_text_fallback in [false, true] {
                let mut database = usvg::fontdb::Database::new();
                database.load_font_data(
                    include_bytes!("../tests/fonts/NotoSans-Latin-subset.ttf").to_vec(),
                );
                database.load_font_data(fixture.to_vec());
                if include_text_fallback {
                    database.load_font_data(
                        include_bytes!("../tests/fonts/Cousine-Regular.ttf").to_vec(),
                    );
                }
                let environment = ExportFontEnvironment::from_resources(
                    &FontCatalog::system_fonts(),
                    &FontSourcePolicy::system_only(),
                    || {
                        let selection = FontSelectionPolicy::from_database(&database);
                        (Arc::new(database), Arc::new(selection))
                    },
                )
                .unwrap();
                let mut options = usvg::Options::default();
                let seed = environment.install(&mut options);
                let tree = usvg::Tree::from_str(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="80"><text id="probe" x="0" y="40" font-family="Noto Sans">Aam</text></svg>"#,
                    &options,
                ).unwrap();
                let Some(usvg::Node::Text(text)) = tree.node_by_id("probe") else {
                    panic!("partial text must still be painted");
                };
                let mut expected = std::collections::BTreeSet::from(["NotoSans-Regular"]);
                if include_text_fallback {
                    expected.insert("Cousine-Regular");
                }
                let glyphs: Vec<_> = text
                    .layouted()
                    .iter()
                    .flat_map(|span| &span.positioned_glyphs)
                    .collect();
                let selected: std::collections::BTreeSet<_> = glyphs
                    .iter()
                    .map(|glyph| {
                        tree.fontdb()
                            .face(glyph.font)
                            .unwrap()
                            .post_script_name
                            .as_str()
                    })
                    .collect();
                assert_eq!(selected, expected);
                let plan = seed
                    .finish_with_tree(&tree, &OperationControl::new())
                    .unwrap();
                assert_eq!(plan.glyph_fallback_used(), include_text_fallback);
                assert_eq!(plan.unresolved_glyph_fallback(), !include_text_fallback);
            }
        }
    }

    fn fixture_font_environment() -> ExportFontEnvironment {
        ExportFontEnvironment::from_resources(
            &FontCatalog::system_fonts(),
            &FontSourcePolicy::system_only(),
            || {
                let mut database = usvg::fontdb::Database::new();
                database.load_font_data(
                    include_bytes!(
                        "../../merman-render/tests/fixtures/fonts/DejaVuSerif-NativeFilter.ttf"
                    )
                    .to_vec(),
                );
                database.load_font_data(
                    include_bytes!(
                        "../../merman-render/tests/fixtures/fonts/DejaVuSansBold-NativeFilter.ttf"
                    )
                    .to_vec(),
                );
                let selection = FontSelectionPolicy::from_database(&database);
                (Arc::new(database), Arc::new(selection))
            },
        )
        .unwrap()
    }

    #[test]
    fn system_export_matches_unicode_family_case_before_generic_fallback() {
        let mut database = fixture_font_environment().fontdb.as_ref().clone();
        let mut target = database
            .faces()
            .find(|face| face.weight == usvg::fontdb::Weight::BOLD)
            .unwrap()
            .clone();
        target.families = vec![(
            "Maße Test Sans".to_owned(),
            usvg::fontdb::Language::English_UnitedStates,
        )];
        let target_id = database.push_face_info(target);
        database.set_serif_family("DejaVu Serif");
        let database = Arc::new(database);
        let mut boxes = Vec::new();
        // Quoted family names avoid svgtypes' unquoted identifier restriction for U+00DF.
        for family in [
            "'Maße Test Sans'",
            "'maße test sans'",
            "'__missing__', 'MASSE TEST SANS'",
        ] {
            assert!(
                svgtypes::parse_font_families(family).is_ok(),
                "the fixture must reach font selection"
            );
            let environment = ExportFontEnvironment::from_resources(
                &FontCatalog::system_fonts(),
                &FontSourcePolicy::system_only(),
                || {
                    (
                        Arc::clone(&database),
                        Arc::new(FontSelectionPolicy::from_database(&database)),
                    )
                },
            )
            .unwrap();
            let options = usvg::Options {
                fontdb: Arc::clone(&database),
                font_resolver: environment.resolver,
                ..usvg::Options::default()
            };
            let source = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><text x="0" y="40" font-family="{family}" font-weight="700">Browse Products</text></svg>"#
            );
            let tree = usvg::Tree::from_str(&source, &options).unwrap();
            let text = tree
                .root()
                .children()
                .iter()
                .find_map(|node| {
                    if let usvg::Node::Text(text) = node {
                        Some(text)
                    } else {
                        None
                    }
                })
                .unwrap();
            let glyphs = text
                .layouted()
                .iter()
                .flat_map(|span| &span.positioned_glyphs)
                .collect::<Vec<_>>();
            assert!(!glyphs.is_empty());
            assert!(
                glyphs.iter().all(|glyph| glyph.font == target_id),
                "requested stack must select its named face: {family}; expected {target_id:?}, actual {:?}",
                glyphs.iter().map(|glyph| glyph.font).collect::<Vec<_>>()
            );
            boxes.push(text.bounding_box());
            assert!(
                !environment
                    .plan
                    .finish_with_tree(&tree, &OperationControl::new())
                    .unwrap()
                    .family_fallback_used()
            );
        }
        assert!(
            boxes.windows(2).all(|pair| pair[0] == pair[1]),
            "equivalent case-folded requests must retain shaped metrics"
        );
    }

    #[test]
    fn native_tree_classifies_system_and_unadmitted_faces_and_missing_glyphs() {
        let environment = fixture_font_environment();
        let options = usvg::Options {
            fontdb: Arc::clone(&environment.fontdb),
            font_resolver: environment.resolver,
            ..usvg::Options::default()
        };
        let source = r#"<svg xmlns="http://www.w3.org/2000/svg" width="500" height="100">
            <text x="0" y="20" font-family="DejaVu Serif">Request Volume</text>
            <text x="0" y="50" font-family="DejaVu Sans" font-weight="700">Browse Products</text>
            <text x="0" y="80" font-family="DejaVu Sans" font-weight="700">Browse Products</text>
        </svg>"#;
        let tree = usvg::Tree::from_str(source, &options).unwrap();
        let plan = environment
            .plan
            .finish_with_tree(&tree, &OperationControl::new())
            .unwrap();
        assert!(plan.used_system_fonts());
        assert!(plan.is_host_dependent());
        assert_eq!(plan.unclassified_face_count(), 0);
        assert_eq!(plan.notdef_glyph_count(), 0);
        assert!(!plan.unresolved_glyph_fallback());

        let unadmitted = FinalTreeFontEvidence::collect(
            &tree,
            &usvg::fontdb::Database::new(),
            &OperationControl::new(),
        )
        .unwrap();
        assert!(!unadmitted.used_system_fonts);
        assert_eq!(unadmitted.unclassified_face_count, 2);

        let mut admitted = environment.fontdb.as_ref().clone();
        let sans = admitted
            .faces()
            .find(|face| face.weight == usvg::fontdb::Weight::BOLD)
            .unwrap()
            .clone();
        let old_id = sans.id;
        admitted.remove_face(old_id);
        let replacement = admitted.push_face_info(sans);
        assert_ne!(old_id, replacement);
        assert!(tree.fontdb().face(old_id).is_some());
        let reused = FinalTreeFontEvidence::collect(&tree, &admitted, &OperationControl::new())
            .expect("classify against the admitted database");
        assert!(reused.used_system_fonts);
        assert_eq!(reused.unclassified_face_count, 1);

        let missing_source = source.replace("Request Volume", "Request Volume&#x10ffff;");
        let missing_tree = usvg::Tree::from_str(&missing_source, &options).unwrap();
        let missing = environment
            .plan
            .finish_with_tree(&missing_tree, &OperationControl::new())
            .unwrap();
        assert!(missing.notdef_glyph_count() > 0);
        assert!(missing.unresolved_glyph_fallback());
    }

    #[cfg(all(feature = "native-fonts", feature = "png"))]
    #[test]
    fn png_missing_glyph_counts_follow_visible_decoration_across_spans() {
        let context = crate::NativeFontContext::from_font_bytes(
            [include_bytes!("../tests/fonts/NotoSans-Latin-subset.ttf").to_vec()],
            crate::NativeFontLimits::default(),
            &OperationControl::new(),
        )
        .unwrap();
        let options = crate::RasterOptions::default().with_font_context(context);
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let export = |line, text_style, content| {
            let source = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="60"><text x="8" y="40" font-family="Noto Sans" font-size="24" text-decoration="{line}" {text_style}><tspan fill="none">{content}</tspan></text></svg>"#
            );
            let svg = finalize_resvg_svg(&source, &session).unwrap();
            crate::svg_to_png_with_report(&svg, &options).unwrap()
        };
        for (line, whole, split) in [
            ("underline", "AQ", "A<tspan>Q</tspan>"),
            ("overline", "AQ", "A<tspan>Q</tspan>"),
            ("line-through", "QA", "Q<tspan>A</tspan>"),
        ] {
            let (whole_png, whole_report) = export(line, "", whole);
            let (split_png, split_report) = export(line, "", split);
            assert_eq!(whole_png, split_png, "{line}");
            for report in [whole_report, split_report] {
                assert_eq!(report.fonts().notdef_glyph_count(), 1, "{line}");
                assert!(report.fonts().unresolved_glyph_fallback(), "{line}");
                assert!(!report.fonts().unresolved_font_request(), "{line}");
            }
        }

        for (style, content) in [
            ("", "A<tspan visibility='hidden'>Q</tspan>"),
            ("fill-opacity='0'", "A<tspan>Q</tspan>"),
            ("fill='none'", "A<tspan>Q</tspan>"),
        ] {
            let (_, report) = export("underline", style, content);
            assert_eq!(report.fonts().notdef_glyph_count(), 0, "{style} {content}");
            assert!(!report.fonts().unresolved_glyph_fallback());
        }
    }

    #[cfg(all(feature = "native-fonts", feature = "png"))]
    #[test]
    fn strict_png_ignores_a_missing_glyph_without_a_painted_decoration_segment() {
        let context = crate::NativeFontContext::from_font_bytes(
            [include_bytes!("../tests/fonts/NotoSans-Latin-subset.ttf").to_vec()],
            crate::NativeFontLimits::default(),
            &OperationControl::new(),
        )
        .unwrap();
        let options = crate::RasterOptions::default().with_font_context(context.clone());
        let strict = crate::RasterOptions::default()
            .with_font_context(context.with_strict_glyph_coverage(true));
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let seal = |position| {
            let source = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="60"><text x="8" y="40" font-family="Noto Sans" font-size="31.25" text-decoration="underline overline line-through"><tspan fill="none" letter-spacing="-18.75" {position}>AQ</tspan></text></svg>"#
            );
            finalize_resvg_svg(&source, &session).unwrap()
        };
        let relative = seal(r#"dx="0 32""#);
        let absolute = seal(r#"x="8 41.21875""#);
        let (relative_png, relative_report) =
            crate::svg_to_png_with_report(&relative, &options).unwrap();
        let (absolute_png, absolute_report) =
            crate::svg_to_png_with_report(&absolute, &options).unwrap();
        assert_eq!(relative_png, absolute_png);
        for (svg, report) in [(&absolute, absolute_report), (&relative, relative_report)] {
            assert_eq!(report.fonts().notdef_glyph_count(), 0);
            assert!(!report.fonts().unresolved_glyph_fallback());
            assert_eq!(crate::svg_to_png(svg, &strict).unwrap(), absolute_png);
        }
    }

    #[cfg(feature = "native-fonts")]
    #[test]
    fn native_export_coverage_uses_visible_text_and_omission_evidence() {
        let control = OperationControl::new();
        let context = |fonts: &[&[u8]]| {
            crate::NativeFontContext::from_font_bytes(
                fonts.iter().map(|bytes| bytes.to_vec()),
                crate::NativeFontLimits::default(),
                &control,
            )
            .unwrap()
            .with_strict_glyph_coverage(true)
        };
        let symbolic_bytes = include_bytes!("../tests/fonts/MermanSymbolicTest.ttf");
        let noto_bytes = include_bytes!("../tests/fonts/NotoSansSC-subset.ttf");
        let symbolic = context(&[symbolic_bytes]);
        let noto = context(&[noto_bytes]);
        let mixed = context(&[noto_bytes, symbolic_bytes]);
        for (context, body, expected) in [
            (
                &mixed,
                r#"<text id="probe" y="20" font-family="Noto Sans SC">中<tspan font-family="Merman Symbolic Test">A</tspan></text>"#,
                (false, false),
            ),
            (
                &symbolic,
                r#"<text id="probe" y="20" font-family="sans-serif">A</text>"#,
                (true, false),
            ),
            (
                &symbolic,
                r#"<text id="probe" y="20" font-family="sans-serif">A<tspan font-family="Merman Symbolic Test">A</tspan></text>"#,
                (true, false),
            ),
            (
                &symbolic,
                r#"<text id="probe" y="20" font-family="sans-serif" text-decoration="underline"><tspan fill="none">A</tspan></text>"#,
                (true, false),
            ),
            (
                &symbolic,
                r#"<text id="probe" y="20" font-family="sans-serif" text-decoration="underline" fill-opacity="0"><tspan fill="none">A</tspan></text>"#,
                (false, false),
            ),
            (
                &symbolic,
                r#"<text id="probe" y="20" visibility="hidden" font-family="sans-serif">A</text>"#,
                (false, false),
            ),
            (
                &symbolic,
                r#"<text id="probe" y="20" display="none" font-family="sans-serif">A</text>"#,
                (false, false),
            ),
            (
                &noto,
                r#"<g transform="translate(8 0)"><text id="probe" y="20" font-family="Noto Sans SC">🚀</text></g>"#,
                (false, true),
            ),
            (
                &noto,
                r#"<text id="probe" y="20" visibility="hidden" font-family="Noto Sans SC">🚀</text>"#,
                (false, false),
            ),
            (
                &noto,
                r#"<text id="probe" y="20" font-family="Noto Sans SC">中<tspan visibility="hidden">🚀</tspan></text>"#,
                (false, false),
            ),
            (
                &noto,
                r#"<g opacity="0"><text id="probe" y="20" font-family="Noto Sans SC">🚀</text></g>"#,
                (false, false),
            ),
        ] {
            let source = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="60">{body}</svg>"#
            );
            let mut options = usvg::Options::default();
            let observer = context.apply_to_usvg_options_for_export(&mut options, &control);
            let seed =
                ExportFontPlanSeed::from_context(context, observer, ExportFontMode::NativeContext);
            let tree = usvg::Tree::from_str(&source, &options).unwrap();
            let plan = seed.finish_with_tree(&tree, &control).unwrap();
            assert_eq!(plan.notdef_glyph_count(), 0, "{body}");
            assert_eq!(
                (
                    plan.unresolved_font_request(),
                    plan.unresolved_glyph_fallback()
                ),
                expected,
                "{body}"
            );
            let result = crate::check_export_glyph_coverage(context, plan);
            if expected.0 || expected.1 {
                assert!(matches!(
                    result,
                    Err(ExportError::NativeFont(
                        crate::NativeFontError::MissingGlyphCoverage
                    ))
                ));
            } else {
                result.unwrap();
            }
        }
    }

    #[test]
    fn final_glyph_evidence_observes_cancellation_inside_a_text_run() {
        let environment = fixture_font_environment();
        let options = usvg::Options {
            fontdb: Arc::clone(&environment.fontdb),
            font_resolver: environment.resolver,
            ..usvg::Options::default()
        };
        let source = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="5000" height="100"><text x="0" y="30" font-family="DejaVu Serif">{}</text></svg>"#,
            "Visible glyphs ".repeat(20),
        );
        let tree = usvg::Tree::from_str(&source, &options).unwrap();
        let glyphs = tree
            .root()
            .children()
            .iter()
            .filter_map(|node| match node {
                usvg::Node::Text(text) => Some(text),
                _ => None,
            })
            .flat_map(|text| text.layouted())
            .flat_map(|span| &span.positioned_glyphs)
            .count();
        assert!(glyphs > 200);
        let control = OperationControl::new();
        control.cancel_after_checkpoints(32);
        let error = environment
            .plan
            .finish_with_tree(&tree, &control)
            .unwrap_err();
        assert!(matches!(error, ExportError::Cancelled(cancelled)
            if cancelled.phase == merman_model::OperationPhase::Export));
        assert!(
            environment
                .plan
                .finish_with_tree(&tree, &OperationControl::new())
                .is_ok()
        );
    }

    #[test]
    fn system_font_evidence_preserves_one_checkpoint_per_live_face() {
        let mut environment = fixture_font_environment();
        let mut sparse = environment.fontdb.as_ref().clone();
        let removed = sparse.faces().next().unwrap().id;
        sparse.remove_face(removed);
        assert_eq!(sparse.len(), 1);
        let tree = usvg::Tree::from_str(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#,
            &usvg::Options::default(),
        )
        .unwrap();
        assert!(tree.root().children().is_empty());

        for database in [usvg::fontdb::Database::new(), sparse] {
            // One visit to the root and the two surrounding finish checks.
            let checks = database.len() + 3;
            environment.plan.system_fonts = Arc::new(database);
            for successful_checks in 0..checks {
                let control = OperationControl::new();
                control.cancel_after_checkpoints(successful_checks);
                let error = environment
                    .plan
                    .finish_with_tree(&tree, &control)
                    .unwrap_err();
                assert!(matches!(error, ExportError::Cancelled(cancelled)
                    if cancelled.phase == merman_model::OperationPhase::Export));
            }

            let control = OperationControl::new();
            control.cancel_after_checkpoints(checks);
            let plan = environment.plan.finish_with_tree(&tree, &control).unwrap();
            assert!(!plan.used_system_fonts());
            assert_eq!(plan.unclassified_face_count(), 0);
        }
    }

    #[test]
    fn final_glyph_evidence_replays_an_existing_resource_terminal() {
        let environment = fixture_font_environment();
        let tree = usvg::Tree::from_str(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#,
            &usvg::Options::default(),
        )
        .unwrap();
        let control = OperationControl::new();
        let terminal = control.terminate_resource_overflow(
            "max_svg_bytes",
            merman_model::OperationPhase::Postprocess,
            "svg_postprocess",
            u64::MAX,
            17,
            merman_model::OperationResourceProvenance::new(
                merman_model::OperationResourceDomain::Render,
                None,
                [],
            ),
        );
        control.cancel();
        let error = environment
            .plan
            .finish_with_tree(&tree, &control)
            .unwrap_err();
        assert!(
            matches!(error, ExportError::OperationResourceTerminal(actual) if actual == terminal)
        );
    }

    #[test]
    fn author_ids_do_not_change_native_font_classification() {
        let environment = fixture_font_environment();
        let options = usvg::Options {
            fontdb: Arc::clone(&environment.fontdb),
            font_resolver: environment.resolver,
            ..usvg::Options::default()
        };
        let plan = |id| {
            let source = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="500" height="100"><text id="{id}" x="0" y="20" font-family="DejaVu Serif">Request Volume</text></svg>"#,
            );
            let tree = usvg::Tree::from_str(&source, &options).unwrap();
            environment
                .plan
                .finish_with_tree(&tree, &OperationControl::new())
                .unwrap()
        };
        let ordinary = plan("ordinary-label");
        assert!(ordinary.used_system_fonts());
        assert!(ordinary.is_host_dependent());
        for id in [
            "merman-prepared-flowchart-7",
            "merman-prepared-flowchart-7-line-invalid",
            "merman&#x2d;prepared-flowchart-7",
        ] {
            assert_eq!(plan(id), ordinary, "author ID {id}");
        }
    }

    #[cfg(feature = "native-fonts")]
    #[test]
    fn explicit_native_context_is_host_owned_without_claiming_a_system_face() {
        let control = merman_model::OperationControl::new();
        let context = crate::NativeFontContext::from_font_bytes(
            [include_bytes!("../tests/fonts/Cousine-Regular.ttf").to_vec()],
            crate::NativeFontLimits::default(),
            &control,
        )
        .expect("explicit fixture font loads");
        let mut options = usvg::Options::default();
        let observer = context.apply_to_usvg_options_for_export(&mut options, &control);
        let seed =
            ExportFontPlanSeed::from_context(&context, observer, ExportFontMode::NativeContext);
        let tree = usvg::Tree::from_str(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><text x="0" y="20" font-family="Cousine">native context</text></svg>"#,
            &options,
        )
        .expect("explicit native context parses text");
        let glyph_count = tree
            .root()
            .children()
            .iter()
            .filter_map(|node| match node {
                usvg::Node::Text(text) => Some(text),
                _ => None,
            })
            .flat_map(|text| text.layouted().iter())
            .flat_map(|span| span.positioned_glyphs.iter())
            .count();
        assert!(
            glyph_count > 0,
            "fixture must exercise an actual native glyph"
        );
        let plan = seed
            .finish_with_tree(&tree, &OperationControl::new())
            .unwrap();

        assert_eq!(plan.source_mode(), ExportFontMode::NativeContext);
        assert!(!plan.used_system_fonts());
        assert_eq!(plan.unclassified_face_count(), 0);
        assert!(plan.is_host_dependent());
    }

    #[cfg(all(feature = "platform-font-query", not(target_family = "wasm")))]
    #[test]
    fn retained_system_context_prefers_platform_discovery_when_available() {
        let control = OperationControl::new();
        let platform_available = crate::NativeFontOptions::default()
            .with_system_fonts(true)
            .load_platform(&control)
            .is_ok();
        if !platform_available {
            return;
        }
        let context = retained_system_context(&control).expect("retained system context loads");
        assert!(
            context.uses_platform_discovery(),
            "retained system painting fonts should prefer platform discovery over bounded directory scanning when available"
        );
    }
}
