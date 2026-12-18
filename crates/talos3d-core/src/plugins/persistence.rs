use crate::plugins::modeling::{
    definition::DefinitionLookup, definition_assets::DefinitionWorldExt,
};
use crate::time::{SystemTime, UNIX_EPOCH};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::relational::registry::ParametricStore;
use crate::semantics::{ConceptAssignment, PublishedAnchors, SemanticBindings, SemanticReferences};
use crate::{
    authored_entity::{BoxedEntity, EntityBounds},
    capability_registry::{CapabilityRegistry, DefaultsRegistry, ElementClassAssignment},
    curation::{
        MaterialSpec, MaterialSpecRegistry, Nomination, NominationQueue, SourceRegistry,
        SourceRegistryEntry,
    },
    plugins::{
        assembly_pattern_drafts::{AssemblyPatternDraftArtifact, AssemblyPatternDraftRegistry},
        bundled_definition_libraries::apply_registered_bundled_definition_libraries,
        camera::focus_orbit_camera_on_bounds,
        commands::snapshot_dependency_order,
        corpus_gap::{CorpusGap, CorpusGapQueue},
        definition_preview_scene::PreviewOnly,
        document_properties::DocumentProperties,
        document_state::DocumentState,
        history::{History, HistorySet, PendingCommandQueue},
        identity::{ElementId, ElementIdAllocator},
        layers::{
            DocumentVisibility, LayerAssignment, LayerRegistry, ObjectVisibility,
            DEFAULT_LAYER_NAME,
        },
        lighting::{ensure_default_lighting_scene, SceneLightingSettings},
        materials::{
            is_builtin_material_id, material_texture_asset_ids, normalize_material_textures,
            reseed_builtin_materials, MaterialRegistry, TextureRegistry,
        },
        modeling::{
            definition::{DefinitionLibraryRegistry, DefinitionSnapshot},
            dependency_graph::stamp_authored_entity_dependencies,
            property_sets::{PropertyReferenceOverrides, PropertySetSchemaRegistry},
        },
        named_views::NamedViewRegistry,
        property_edit::PropertyEditState,
        recipe_drafts::{RecipeDraftArtifact, RecipeDraftRegistry},
        refinement::{
            AuthoringProvenance, ClaimGrounding, ObligationSet, RefinementBranch,
            RefinementStateComponent, SemanticIntent, SettingOutContract,
        },
        selection::Selected,
        storage::Storage,
        tools::{ActiveTool, Preview},
        transform::TransformState,
        ui::StatusBarData,
    },
};

const PROJECT_FILE_VERSION: u32 = 3;
const PROJECT_FILE_MIN_SUPPORTED_VERSION: u32 = PROJECT_FILE_VERSION;
const PROJECT_FORMAT_TAG: &str = "adr049-opening-feature";
const FEEDBACK_DURATION_SECONDS: f32 = 2.0;
const FILE_EXTENSION: &str = "talos3d";
const MATERIAL_REF_PREFIX: &str = "material_def.v1/";
const MAX_RECENT_FILES: usize = 10;
const MAX_RECOVERY_FILES: usize = 10;
const RECOVERY_AUTOSAVE_INTERVAL_SECONDS: f32 = 30.0;
const RECENT_FILES_NAME: &str = "recent-files.json";
const RECOVERY_DIRECTORY_NAME: &str = "recovery";

pub struct PersistencePlugin;

impl Plugin for PersistencePlugin {
    fn build(&self, app: &mut App) {
        #[cfg(not(target_arch = "wasm32"))]
        app.add_systems(Update, crate::plugins::native_dialog::poll_native_dialog);
        app.init_resource::<OpaquePersistedEntities>()
            .init_resource::<ProjectExtensions>()
            .insert_resource(RecentFiles::load())
            .insert_resource(RecoveryFiles::load())
            .init_resource::<RecoveryAutosaveState>()
            .add_systems(
                Update,
                (
                    new_document_shortcut,
                    save_project_shortcut,
                    save_as_shortcut,
                    load_project_shortcut,
                ),
            )
            .add_systems(Update, autosave_recovery_system.after(HistorySet::Apply));
    }
}

#[derive(Resource, Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecentFiles {
    paths: Vec<PathBuf>,
}

impl RecentFiles {
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    fn load() -> Self {
        let Ok(path) = recent_files_path() else {
            return Self::default();
        };
        let Ok(bytes) = fs::read(path) else {
            return Self::default();
        };
        let Ok(mut recent) = serde_json::from_slice::<Self>(&bytes) else {
            return Self::default();
        };
        recent.normalize();
        recent
    }

    fn record(&mut self, path: PathBuf) {
        let path = normalized_project_path(path);
        self.paths.retain(|existing| existing != &path);
        self.paths.insert(0, path);
        self.normalize();
    }

    fn remove(&mut self, path: &Path) {
        let path = normalized_project_path(path.to_path_buf());
        self.paths.retain(|existing| existing != &path);
    }

    fn normalize(&mut self) {
        let mut normalized = Vec::new();
        for path in self.paths.drain(..) {
            let path = normalized_project_path(path);
            if !normalized.contains(&path) {
                normalized.push(path);
            }
            if normalized.len() == MAX_RECENT_FILES {
                break;
            }
        }
        self.paths = normalized;
    }

    fn persist(&self) -> Result<(), String> {
        let path = recent_files_path()?;
        let bytes = serde_json::to_vec_pretty(self).map_err(|error| error.to_string())?;
        atomic_write_local(&path, &bytes)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecoveryFile {
    pub id: String,
    pub recovery_path: PathBuf,
    pub original_path: Option<PathBuf>,
    pub display_name: String,
    pub saved_at_unix_ms: u128,
}

#[derive(Resource, Debug, Clone, Default)]
pub struct RecoveryFiles {
    files: Vec<RecoveryFile>,
}

impl RecoveryFiles {
    pub fn files(&self) -> &[RecoveryFile] {
        &self.files
    }

    fn load() -> Self {
        let mut files = scan_recovery_files();
        files.truncate(MAX_RECOVERY_FILES);
        Self { files }
    }

    fn refresh(&mut self) {
        *self = Self::load();
    }
}

#[derive(Resource, Debug)]
struct RecoveryAutosaveState {
    timer: Timer,
    recovery_id: String,
    was_dirty: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pending: Option<std::thread::JoinHandle<Result<(), String>>>,
}

impl Default for RecoveryAutosaveState {
    fn default() -> Self {
        Self {
            timer: Timer::from_seconds(RECOVERY_AUTOSAVE_INTERVAL_SECONDS, TimerMode::Repeating),
            recovery_id: new_recovery_id(),
            was_dirty: false,
            #[cfg(not(target_arch = "wasm32"))]
            pending: None,
        }
    }
}

impl RecoveryAutosaveState {
    #[cfg(not(target_arch = "wasm32"))]
    fn finish_write(&mut self) {
        if let Some(job) = self.pending.take() {
            match job.join() {
                Ok(Ok(())) => {}
                Ok(Err(error)) => warn!("Recovery autosave failed: {error}"),
                Err(_) => warn!("Recovery autosave worker stopped unexpectedly"),
            }
        }
    }

    fn rotate_document(&mut self) {
        self.recovery_id = new_recovery_id();
        self.was_dirty = false;
        self.timer.reset();
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for RecoveryAutosaveState {
    fn drop(&mut self) {
        self.finish_write();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PersistedEntityRecord {
    #[serde(rename = "type")]
    pub type_name: String,
    pub data: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic: Option<PersistedSemanticSidecars>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PersistedSemanticSidecars {
    /// Document membership belongs to Core, including for capability snapshots
    /// that do not serialize a layer in their geometry payload. Legacy payload
    /// layer fields remain supported; an explicit sidecar is authoritative.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_assignment: Option<LayerAssignment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantities: Option<crate::plugins::modeling::quantity_set::QuantitySet>,
    /// Stable BIM exchange identifiers (IFC GlobalId, ...). Persisted so an id
    /// minted at first export survives save, reload and document renames
    /// (ADR-026 §2: never regenerate after first assignment).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exchange_identities:
        Option<crate::plugins::modeling::exchange_identity::ExchangeIdentityMap>,
    #[serde(flatten)]
    pub extensions: serde_json::Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_class: Option<ElementClassAssignment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refinement_state: Option<RefinementStateComponent>,
    /// Refinement authorities apply to every authored type, including groups
    /// and relation records; individual geometry factories cannot own them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub obligations: Option<ObligationSet>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim_grounding: Option<ClaimGrounding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refinement_branch: Option<RefinementBranch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_intent: Option<SemanticIntent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authoring_provenance: Option<AuthoringProvenance>,
    /// ADR-064: the concept an entity claims. Persisted because an entity that
    /// loses its concept on reload silently loses every domain claim it made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub concept: Option<ConceptAssignment>,
    /// ADR-064 §1: anchor instances this entity publishes. Persisted
    /// explicitly — an anchor instance that does not survive reload detaches
    /// every dependent on load, which is worse than having no anchors at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_anchors: Option<PublishedAnchors>,
    /// Bindings this entity holds against other entities' anchors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_bindings: Option<SemanticBindings>,
    /// ADR-068 §4: versioned external concept references. Persisted verbatim;
    /// a reload never rewrites a version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_references: Option<SemanticReferences>,
    /// Stable datum, envelope reservation, and dimensional locks used when an
    /// architectural assembly is refined. This is a semantic sidecar rather
    /// than a geometry-type field so native walls, semantic assemblies, and
    /// future wall representations all preserve the same contract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setting_out_contract: Option<SettingOutContract>,
}

#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct OpaquePersistedEntities(pub Vec<PersistedEntityRecord>);

/// Opaque project-level BIM/plugin data round-trips between shells, even when
/// the receiving shell cannot interpret a particular extension.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct ProjectExtensions(pub serde_json::Map<String, Value>);
#[derive(Component, Debug, Default, Clone, PartialEq)]
pub struct SemanticExtensions(pub serde_json::Map<String, Value>);

#[derive(Debug, Serialize, Deserialize)]
struct ProjectFile {
    #[serde(flatten)]
    extensions: serde_json::Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    foreign_sources: Option<crate::plugins::foreign_source::SourceArtifacts>,
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    created_by: Option<ProjectCreatedBy>,
    next_element_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    document_properties: Option<DocumentProperties>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    layers: Option<LayerRegistry>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    hidden_objects: BTreeSet<ElementId>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    locked_objects: BTreeSet<ElementId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    materials: Option<MaterialRegistry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    textures: Option<TextureRegistry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    definitions: Option<DefinitionSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    definition_libraries: Option<DefinitionLibraryRegistry>,
    /// Authored semantic references of property descriptors (ADR-068 §4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    property_semantic_references: Option<PropertyReferenceOverrides>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    named_views: Option<NamedViewRegistry>,
    /// The orbit camera as the user left it, so reopening restores the view
    /// that was set instead of reframing the whole model. Absent in older
    /// files, which keep the frame-on-open behaviour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    viewport_camera: Option<crate::plugins::named_views::NamedView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lighting: Option<SceneLightingSettings>,
    /// Project-scope `SourceRegistry` entries (ADR-040 / PP80). Only
    /// `SourceTier::Project` entries persist here; Canonical and
    /// Jurisdictional live in code/packs and are rebuilt on load.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sources: Option<Vec<SourceRegistryEntry>>,
    /// Pending source-registry nominations (ADR-040 / PP80). Persist so
    /// an agent's proposed additions survive across authoring sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    nominations: Option<Vec<Nomination>>,
    /// Project-scope `MaterialSpec` entries (ADR-040 / PP83). Shipped pack
    /// specs remain in code/packs; only project-local material knowledge is
    /// serialized into the `.talos3d` file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    material_specs: Option<Vec<MaterialSpec>>,
    /// Project-scope dynamically acquired recipe draft assets (PP-DKC-3).
    /// These are curation-shaped assets, not the legacy session-cache schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    knowledge_recipe_drafts: Option<Vec<RecipeDraftArtifact>>,
    /// Project-scope dynamically acquired assembly-pattern draft assets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    knowledge_assembly_pattern_drafts: Option<Vec<AssemblyPatternDraftArtifact>>,
    /// Unresolved corpus gaps and their typed lineage context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    corpus_gaps: Option<Vec<CorpusGap>>,
    entities: Vec<PersistedEntityRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct ProjectCreatedBy {
    app: String,
    app_version: String,
    project_format_version: u32,
    format_tag: String,
}

fn current_project_created_by() -> ProjectCreatedBy {
    ProjectCreatedBy {
        app: "talos3d".to_string(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        project_format_version: PROJECT_FILE_VERSION,
        format_tag: PROJECT_FORMAT_TAG.to_string(),
    }
}

pub(crate) fn capture_semantic_sidecars(
    entity_ref: &EntityRef<'_>,
) -> Option<PersistedSemanticSidecars> {
    let sidecars = PersistedSemanticSidecars {
        layer_assignment: entity_ref.get::<LayerAssignment>().cloned(),
        quantities: entity_ref
            .get::<crate::plugins::modeling::quantity_set::QuantitySet>()
            .cloned(),
        exchange_identities: entity_ref
            .get::<crate::plugins::modeling::exchange_identity::ExchangeIdentityMap>()
            .filter(|identities| !identities.is_empty())
            .cloned(),
        extensions: entity_ref
            .get::<SemanticExtensions>()
            .map(|e| e.0.clone())
            .unwrap_or_default(),
        element_class: entity_ref.get::<ElementClassAssignment>().cloned(),
        refinement_state: entity_ref.get::<RefinementStateComponent>().cloned(),
        obligations: entity_ref.get::<ObligationSet>().cloned(),
        claim_grounding: entity_ref.get::<ClaimGrounding>().cloned(),
        refinement_branch: entity_ref.get::<RefinementBranch>().cloned(),
        semantic_intent: entity_ref.get::<SemanticIntent>().cloned(),
        authoring_provenance: entity_ref.get::<AuthoringProvenance>().cloned(),
        concept: entity_ref.get::<ConceptAssignment>().cloned(),
        published_anchors: entity_ref.get::<PublishedAnchors>().cloned(),
        semantic_bindings: entity_ref.get::<SemanticBindings>().cloned(),
        semantic_references: entity_ref.get::<SemanticReferences>().cloned(),
        setting_out_contract: entity_ref.get::<SettingOutContract>().cloned(),
    };
    (sidecars.layer_assignment.is_some()
        || sidecars.quantities.is_some()
        || sidecars.exchange_identities.is_some()
        || !sidecars.extensions.is_empty()
        || sidecars.element_class.is_some()
        || sidecars.refinement_state.is_some()
        || sidecars.obligations.is_some()
        || sidecars.claim_grounding.is_some()
        || sidecars.refinement_branch.is_some()
        || sidecars.semantic_intent.is_some()
        || sidecars.authoring_provenance.is_some()
        || sidecars.concept.is_some()
        || sidecars.published_anchors.is_some()
        || sidecars.semantic_bindings.is_some()
        || sidecars.semantic_references.is_some()
        || sidecars.setting_out_contract.is_some())
    .then_some(sidecars)
}

pub(crate) fn apply_semantic_sidecars(
    world: &mut World,
    element_id: ElementId,
    sidecars: &PersistedSemanticSidecars,
) {
    let Some(entity) = entity_for_element_id(world, element_id) else {
        return;
    };
    let mut entity_mut = world.entity_mut(entity);
    if let Some(assignment) = &sidecars.layer_assignment {
        entity_mut.insert(assignment.clone());
    }
    if let Some(quantities) = &sidecars.quantities {
        entity_mut.insert(quantities.clone());
    }
    if let Some(identities) = &sidecars.exchange_identities {
        entity_mut.insert(identities.clone());
    }
    entity_mut.insert(SemanticExtensions(sidecars.extensions.clone()));
    if let Some(component) = &sidecars.element_class {
        entity_mut.insert(component.clone());
    }
    if let Some(component) = &sidecars.refinement_state {
        entity_mut.insert(component.clone());
    }
    if let Some(component) = &sidecars.obligations {
        entity_mut.insert(component.clone());
    }
    if let Some(component) = &sidecars.claim_grounding {
        entity_mut.insert(component.clone());
    }
    if let Some(component) = &sidecars.refinement_branch {
        entity_mut.insert(component.clone());
    }
    if let Some(component) = &sidecars.semantic_intent {
        entity_mut.insert(component.clone());
    }
    if let Some(component) = &sidecars.authoring_provenance {
        entity_mut.insert(component.clone());
    }
    if let Some(component) = &sidecars.concept {
        entity_mut.insert(component.clone());
    }
    if let Some(component) = &sidecars.published_anchors {
        entity_mut.insert(component.clone());
    }
    if let Some(component) = &sidecars.semantic_bindings {
        entity_mut.insert(component.clone());
    }
    if let Some(component) = &sidecars.semantic_references {
        entity_mut.insert(component.clone());
    }
    if let Some(component) = &sidecars.setting_out_contract {
        entity_mut.insert(component.clone());
    }
}

fn entity_for_element_id(world: &World, element_id: ElementId) -> Option<Entity> {
    let mut query = world.try_query::<(Entity, &ElementId)>()?;
    query.iter(world).find_map(|(entity, id)| {
        if *id == element_id {
            Some(entity)
        } else {
            None
        }
    })
}

// --- Shortcut handlers ---

fn new_document_shortcut(world: &mut World) {
    let (pressed, shift_pressed) = primary_shortcut_state(world, KeyCode::KeyN);
    if !pressed || shift_pressed {
        return;
    }
    new_document(world);
    set_feedback(world, "New project".to_string());
}

fn save_project_shortcut(world: &mut World) {
    let (pressed, shift_pressed) = primary_shortcut_state(world, KeyCode::KeyS);
    if !pressed || shift_pressed {
        return;
    }
    match save_project_now(world) {
        Ok(()) => {
            let name = world.resource::<DocumentState>().display_name();
            set_feedback(world, format!("Saved {name}"));
        }
        Err(error) => set_feedback(world, format!("Save failed: {error}")),
    }
}

fn save_as_shortcut(world: &mut World) {
    let (pressed, shift_pressed) = primary_shortcut_state(world, KeyCode::KeyS);
    if !pressed || !shift_pressed {
        return;
    }
    match save_as_now(world) {
        Ok(Some(())) => {
            let name = world.resource::<DocumentState>().display_name();
            set_feedback(world, format!("Saved {name}"));
        }
        Ok(None) => {} // cancelled
        Err(error) => set_feedback(world, format!("Save failed: {error}")),
    }
}

fn load_project_shortcut(world: &mut World) {
    let (pressed, shift_pressed) = primary_shortcut_state(world, KeyCode::KeyO);
    if !pressed || shift_pressed {
        return;
    }
    match open_project_dialog(world) {
        Ok(Some(())) => {
            let name = world.resource::<DocumentState>().display_name();
            set_feedback(world, format!("Loaded {name}"));
        }
        Ok(None) => {} // cancelled
        Err(error) => set_feedback(world, format!("Load failed: {error}")),
    }
}

// --- Public API ---

/// Save to the current path, or open a Save As dialog if no path is set.
pub fn save_project_now(world: &mut World) -> Result<(), String> {
    crate::plugins::document_state::require_editable(world)?;
    let current_path = world.resource::<DocumentState>().current_path.clone();
    match current_path {
        Some(path) => save_to_path(world, &path),
        None => save_as_now(world).map(|_| ()),
    }
}

pub fn save_project_to_path(world: &mut World, path: PathBuf) -> Result<PathBuf, String> {
    crate::plugins::document_state::require_editable(world)?;
    let path = ensure_extension(path);
    save_to_path(world, &path)?;
    Ok(path)
}

/// App-owned local document directory. Deployments may bind this to durable
/// storage without revealing a host path through agent-side configuration.
pub fn default_project_directory() -> Result<PathBuf, String> {
    #[cfg(target_arch = "wasm32")]
    {
        return Err("Local document directories are unavailable in the browser shell".into());
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let directory = std::env::var_os("TALOS3D_PROJECTS_DIR")
            .map(PathBuf::from)
            .map(Ok)
            .unwrap_or_else(|| persistence_state_directory().map(|p| p.join("projects")))?;
        if !directory.is_absolute() {
            return Err("App-owned project directory must be absolute".into());
        }
        Ok(directory)
    }
}

/// Preserve ordinary save semantics for an open document; new documents get a
/// unique app-owned file instead of requiring an agent to guess a writable path.
pub fn save_project_managed(world: &mut World) -> Result<PathBuf, String> {
    crate::plugins::document_state::require_editable(world)?;
    if let Some(path) = world.resource::<DocumentState>().current_path.clone() {
        return save_project_to_path(world, path);
    }
    let directory = default_project_directory()?;
    #[cfg(not(target_arch = "wasm32"))]
    std::fs::create_dir_all(&directory)
        .map_err(|e| format!("Create app-owned project directory: {e}"))?;
    save_project_to_path(
        world,
        directory.join(format!("project-{}.talos3d", new_recovery_id())),
    )
}

pub fn load_project_from_path(world: &mut World, path: PathBuf) -> Result<PathBuf, String> {
    load_from_path(world, &path)?;
    Ok(path)
}

/// Open one path from the persistent recent-file list.
pub fn open_recent_project(world: &mut World, path: PathBuf) -> Result<PathBuf, String> {
    if !path.exists() {
        if let Some(mut recent) = world.get_resource_mut::<RecentFiles>() {
            recent.remove(&path);
            if let Err(error) = recent.persist() {
                warn!("Failed to update recent project list: {error}");
            }
        }
        return Err(format!(
            "Recent project '{}' no longer exists",
            path.display()
        ));
    }
    load_project_from_path(world, path)
}

/// Restore an autosaved project without treating the recovery file as the
/// document's real path. The recovered document stays dirty until the user
/// explicitly saves it.
pub fn recover_project_from_path(world: &mut World, path: PathBuf) -> Result<PathBuf, String> {
    let bytes = fs::read(&path).map_err(|error| error.to_string())?;
    crate::secrets::take_scrubbed_count();
    let project: ProjectFile = crate::plugins::project_codec::decode(&bytes)?;
    let scrubbed = crate::secrets::take_scrubbed_count();
    if scrubbed > 0 {
        warn!(
            count = scrubbed,
            "Dropped stored credentials while recovering a document"
        );
    }
    let recovery = recovery_record_from_disk(&path)
        .ok_or_else(|| format!("'{}' is not a recovery project", path.display()))?;
    load_project(world, project)?;

    {
        let mut document = world.resource_mut::<DocumentState>();
        document.current_path = recovery.original_path.clone();
        document.dirty = true;
    }
    if let Some(mut state) = world.get_resource_mut::<RecoveryAutosaveState>() {
        state.recovery_id = recovery.id;
        state.was_dirty = true;
        state.timer.reset();
    }
    Ok(path)
}

/// Open a Save As dialog, save to the chosen path.
#[cfg(target_arch = "wasm32")]
pub fn save_as_now(_world: &mut World) -> Result<Option<()>, String> {
    Err("Native save dialogs are not available in the browser shell".to_string())
}

/// Open a Save As dialog, save to the chosen path.
#[cfg(not(target_arch = "wasm32"))]
pub fn save_as_now(world: &mut World) -> Result<Option<()>, String> {
    crate::plugins::document_state::require_editable(world)?;
    let current_path = world.resource::<DocumentState>().current_path.clone();
    let mut dialog = rfd::AsyncFileDialog::new()
        .add_filter("Talos3D Project", &[FILE_EXTENSION])
        .set_file_name("project.talos3d");
    if let Some(ref path) = current_path {
        if let Some(parent) = path.parent() {
            dialog = dialog.set_directory(parent);
        }
        if let Some(name) = path.file_name() {
            dialog = dialog.set_file_name(name.to_string_lossy().to_string());
        }
    }
    crate::plugins::native_dialog::request(
        world,
        async move {
            dialog
                .save_file()
                .await
                .map(|file| file.path().to_path_buf())
        },
        |world, path| {
            if let Some(path) = path {
                let result = save_to_path(world, &ensure_extension(path));
                match result {
                    Ok(()) => set_feedback(world, "Project saved".into()),
                    Err(error) => set_feedback(world, format!("Save failed: {error}")),
                }
            }
        },
    )?;
    Ok(None) // completion is applied by poll_native_dialog
}

/// Open a file dialog and load the chosen project.
#[cfg(target_arch = "wasm32")]
pub fn open_project_dialog(_world: &mut World) -> Result<Option<()>, String> {
    Err("Native open dialogs are not available in the browser shell".to_string())
}

/// Open a file dialog and load the chosen project.
#[cfg(not(target_arch = "wasm32"))]
pub fn open_project_dialog(world: &mut World) -> Result<Option<()>, String> {
    let dialog = rfd::AsyncFileDialog::new().add_filter("Talos3D Project", &[FILE_EXTENSION]);
    crate::plugins::native_dialog::request(
        world,
        async move {
            dialog
                .pick_file()
                .await
                .map(|file| file.path().to_path_buf())
        },
        |world, path| {
            if let Some(path) = path {
                match load_from_path(world, &path) {
                    Ok(()) => set_feedback(world, "Project loaded".into()),
                    Err(error) => set_feedback(world, format!("Load failed: {error}")),
                }
            }
        },
    )?;
    Ok(None)
}

/// Create a new empty document.
pub fn new_document(world: &mut World) {
    if let Some(mut policy) =
        world.get_resource_mut::<crate::plugins::interference::InterferencePolicy>()
    {
        policy.clear_project_rules();
    }

    if let Some(mut registry) = world.get_resource_mut::<crate::curation::RecipeArtifactRegistry>()
    {
        registry.clear_project_artifacts();
    }

    if let Some(mut registry) =
        world.get_resource_mut::<crate::plugins::corpus_gap::CorpusPassageRegistry>()
    {
        registry.clear_project_passages();
    }
    if let Some(mut skills) =
        world.get_resource_mut::<crate::plugins::agent_skills::AgentSkillRegistry>()
    {
        skills.clear_private();
    }
    world.insert_resource(ProjectExtensions::default());
    clear_scene(world);

    let mut props = DocumentProperties::default();
    if let Some(defaults_registry) = world.get_resource::<DefaultsRegistry>() {
        defaults_registry.apply_all(&mut props);
    }
    world.insert_resource(props);
    world.insert_resource(OpaquePersistedEntities::default());
    world.insert_resource(crate::plugins::foreign_source::SourceArtifacts::default());
    world.insert_resource(LayerRegistry::default());
    world.insert_resource(super::object_locks::ObjectLocks::default());
    world.insert_resource(super::object_locks::DocumentLocks::default());
    world.insert_resource(ObjectVisibility::default());
    world.insert_resource(DocumentVisibility::default());
    world.insert_resource(MaterialRegistry::default());
    world.insert_resource(TextureRegistry::default());
    reseed_builtin_materials(world);
    world.replace_definitions(DefinitionSnapshot::default());
    #[allow(unused_mut)]
    let mut libraries = DefinitionLibraryRegistry::default();
    #[cfg(feature = "model-api")]
    super::knowledge_cloud::retain_session_libraries(world, &mut libraries);
    world.insert_resource(libraries);
    if let Err(error) = apply_registered_bundled_definition_libraries(world) {
        error!("Failed to restore bundled definition libraries for new document: {error}");
    }
    restore_property_reference_overrides(world, PropertyReferenceOverrides::default());
    world.insert_resource(NamedViewRegistry::default());
    world.insert_resource(SceneLightingSettings::default());
    // Curation substrate (ADR-040 / PP80): reset the SourceRegistry's
    // Project-tier entries on New Document. Canonical seeds and any
    // pack-loaded Jurisdictional entries stay put.
    if let Some(mut registry) = world.get_resource_mut::<SourceRegistry>() {
        registry.replace_project_scope(std::iter::empty());
    }
    if let Some(mut queue) = world.get_resource_mut::<NominationQueue>() {
        *queue = NominationQueue::default();
    }
    if let Some(mut registry) = world.get_resource_mut::<MaterialSpecRegistry>() {
        registry.replace_project_scope(std::iter::empty());
    }
    if let Some(mut queue) = world.get_resource_mut::<CorpusGapQueue>() {
        queue.restore(Vec::new());
    }
    if let Some(mut registry) = world.get_resource_mut::<RecipeDraftRegistry>() {
        registry.restore(Vec::new());
    }
    if let Some(mut registry) = world.get_resource_mut::<AssemblyPatternDraftRegistry>() {
        registry.restore(Vec::new());
    }
    world.resource_mut::<ElementIdAllocator>().set_next(1);
    ensure_default_lighting_scene(world);
    world.resource_mut::<History>().clear();
    world.resource_mut::<PendingCommandQueue>().clear();
    world.resource_mut::<PropertyEditState>().clear();
    world.resource_mut::<TransformState>().clear();
    if let Some(mut active) =
        world.get_resource_mut::<crate::plugins::transform::ActiveTransformPreview>()
    {
        *active = Default::default();
    }
    if let Some(mut plans) =
        world.get_resource_mut::<crate::plugins::authored_edit_plan::AuthoredEditPlanRegistry>()
    {
        plans.clear();
    }
    world
        .resource_mut::<NextState<ActiveTool>>()
        .set(ActiveTool::Select);
    world.resource_mut::<DocumentState>().reset();
    if let Some(mut autosave) = world.get_resource_mut::<RecoveryAutosaveState>() {
        autosave.rotate_document();
    }
}

// --- Internal ---

/// The same complete authored snapshot is used by file saves and shell stores.
/// Capturing is not a save acknowledgement: the shell must first commit bytes
/// and its pending operation durably, then call `acknowledge_project_bytes`.
pub fn capture_project_bytes(world: &mut World) -> Result<Vec<u8>, String> {
    serde_json::to_vec(&capture_project_value(world)?).map_err(|e| e.to_string())
}

// Move already-serialized entity geometry into the document. Serializing the
// scene into a second Value tree at once can exhaust a 32-bit browser heap.
fn capture_project_value(world: &mut World) -> Result<Value, String> {
    let mut project = build_project_file(world)?;
    let entities = std::mem::take(&mut project.entities);
    let ext = std::mem::take(&mut project.extensions);
    let mut root = serde_json::to_value(project).map_err(|e| e.to_string())?;
    let object = root.as_object_mut().ok_or("Invalid project object")?;
    for (key, value) in ext {
        object.entry(key).or_insert(value);
    }
    let mut records = Vec::with_capacity(entities.len());
    for mut entity in entities {
        let data = entity.data.take();
        let mut record = serde_json::to_value(entity).map_err(|e| e.to_string())?;
        record["data"] = data;
        records.push(record);
    }
    object.insert("entities".into(), Value::Array(records));
    root.sort_all_objects();
    Ok(root)
}

/// Browser capture must not first allocate oversized JSON and then parse it
/// into a second full document while the live editor owns its scene.
pub fn capture_for_storage(world: &mut World, limit: usize) -> Result<Vec<u8>, String> {
    crate::plugins::document_state::require_editable(world)?;
    struct Bounded {
        bytes: Vec<u8>,
        limit: usize,
    }
    impl std::io::Write for Bounded {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            if b.len() > self.limit - self.bytes.len() {
                return Err(std::io::ErrorKind::FileTooLarge.into());
            }
            self.bytes.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let root = capture_project_value(world)?;
    let mut writer = Bounded {
        bytes: Vec::new(),
        limit,
    };
    match serde_json::to_writer(&mut writer, &root) {
        Ok(()) => return Ok(writer.bytes),
        Err(e) if e.io_error_kind() == Some(std::io::ErrorKind::FileTooLarge) => {}
        Err(e) => return Err(e.to_string()),
    }
    drop(writer);
    pack_with_limit(root, limit)
}

fn pack_with_limit(model: Value, limit: usize) -> Result<Vec<u8>, String> {
    let packed = crate::plugins::project_codec::encode_for_transfer(model)?;
    if packed.len() <= limit {
        return Ok(packed);
    }
    let binary = crate::plugins::project_codec::binary_envelope(&packed)?;
    if binary.len() <= limit {
        return Ok(binary);
    }
    Err(format!(
        "The complete project needs {} bytes; the storage limit is {}. No components were omitted.",
        binary.len(),
        limit
    ))
}

/// Storage adapters can compact oversized object snapshots on their worker before
/// upload; small objects remain compatible with the original shell transport.
pub fn fit_project_transfer(bytes: Vec<u8>, limit: usize) -> Result<Vec<u8>, String> {
    if bytes.len() <= limit {
        return Ok(bytes);
    }
    let model = crate::plugins::project_codec::decode(&bytes)?;
    drop(bytes);
    pack_with_limit(model, limit)
}

/// Compact native-file representation of the same complete authored snapshot.
/// Existing shell snapshot clients retain object-form JSON through capture_project_bytes.
pub fn capture_project_file_bytes(world: &mut World) -> Result<Vec<u8>, String> {
    crate::plugins::project_codec::encode(&build_project_file(world)?)
}

pub fn open_project_bytes(world: &mut World, bytes: &[u8]) -> Result<(), String> {
    crate::secrets::take_scrubbed_count();
    let project: ProjectFile = crate::plugins::project_codec::decode(bytes)?;
    let scrubbed = crate::secrets::take_scrubbed_count();
    load_project(world, project)?;
    world.resource_mut::<DocumentState>().reset();
    if scrubbed > 0 {
        // The caller owns the stored bytes; marking the document dirty makes
        // the next save or autosave persist the scrubbed state.
        warn!(
            count = scrubbed,
            "Dropped stored credentials while opening a document"
        );
        world.resource_mut::<DocumentState>().dirty = true;
    }
    restore_or_frame_camera_on_document_open(world);
    if let Some(mut autosave) = world.get_resource_mut::<RecoveryAutosaveState>() {
        autosave.rotate_document();
    }
    Ok(())
}

/// A delayed local write cannot mark a newer edit clean.
pub fn acknowledge_project_bytes(world: &mut World, bytes: &[u8]) -> Result<bool, String> {
    let matches = if bytes.starts_with(crate::plugins::project_codec::BINARY_MAGIC)
        || bytes.first() == Some(&b'[')
    {
        let current = capture_for_storage(world, 64 * 1024 * 1024)?;
        if current == bytes {
            true
        } else if current.starts_with(crate::plugins::project_codec::BINARY_MAGIC)
            && bytes.first() == Some(&b'[')
        {
            crate::plugins::project_codec::binary_envelope(bytes)? == current
        } else {
            false
        }
    } else {
        capture_project_bytes(world)? == bytes
    };
    if !matches {
        return Ok(false);
    }
    world.resource_mut::<History>().mark_save_point();
    world.resource_mut::<DocumentState>().dirty = false;
    Ok(true)
}

/// Install a pinned library through the same undoable command used by both shells.
/// Existing material IDs cannot change implicitly: users must give conflicting
/// materials distinct IDs before publishing a replacement library.
pub fn install_project_library(
    world: &mut World,
    bytes: &[u8],
    revision: &str,
) -> Result<String, String> {
    use crate::plugins::modeling::definition::{
        DefinitionLibrary, DefinitionLibraryId, DefinitionLibraryScope,
    };
    if revision.is_empty()
        || revision.len() > 128
        || !revision
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err("Invalid library revision".into());
    }
    let project: ProjectFile = crate::plugins::project_codec::decode(bytes)?;
    if project.version != PROJECT_FILE_VERSION {
        return Err("Unsupported project version".into());
    }
    let before = LibrarySnapshot::capture(world);
    let mut after = before.clone();
    if let Some(value) = project.extensions.get("core.project_knowledge_passages.v1") {
        let passages: Vec<crate::plugins::knowledge_persistence::PersistedPassage> =
            serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
        for passage in passages {
            after.passages.register_private(passage)?;
        }
    }
    if let Some(value) = project.extensions.get("core.project_agent_skills.v1") {
        let skills: Vec<crate::plugins::agent_skills::AgentSkill> =
            serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
        for skill in skills {
            after.skills.insert_private(skill)?;
        }
    }
    if let Some(value) = project.extensions.get("core.project_recipe_artifacts.v1") {
        let artifacts: Vec<crate::curation::RecipeArtifact> =
            serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
        for artifact in artifacts {
            after.recipes.insert_private(artifact)?;
        }
    }
    if let Some(value) = project.extensions.get("core.project_interference_rules.v1") {
        let rules: Vec<crate::plugins::interference::InterferenceRule> =
            serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
        for rule in rules {
            after.interference.insert_private(rule)?;
        }
    }
    for material in project.materials.unwrap_or_default().all() {
        if let Some(existing) = after.materials.get(&material.id) {
            if serde_json::to_value(existing).unwrap() != serde_json::to_value(material).unwrap() {
                return Err(format!(
                    "Material {} differs from this project's pinned version; assign a new material ID before importing",
                    material.id
                ));
            }
        } else {
            after.materials.upsert(material.clone());
        }
    }
    for texture in project.textures.unwrap_or_default().all() {
        if let Some(existing) = after.textures.get(&texture.id) {
            if serde_json::to_value(existing).unwrap() != serde_json::to_value(texture).unwrap() {
                return Err("Texture ID conflicts with an installed version".into());
            }
        } else {
            after.textures.insert(texture.clone());
        }
    }
    let id = DefinitionLibraryId(format!("project-revision-{revision}"));
    let mut definitions = std::collections::HashMap::new();
    for definition in project.definitions.unwrap_or_default().list() {
        definitions.insert(definition.id.clone(), definition.clone());
    }
    // Project Definitions may intentionally differ from the version in a
    // bundled/workspace library. Preserve each namespace instead of flattening
    // IDs and rejecting a valid project containing older pinned versions.
    for source in project.definition_libraries.unwrap_or_default().list() {
        let mut library = source.clone();
        library.id = DefinitionLibraryId(format!("{}-{}", id.0, source.id.0));
        library.scope = DefinitionLibraryScope::WorkspaceLibrary;
        library.source_path = None;
        library.tags.push("revision-pinned".into());
        after.libraries.insert(library);
    }
    after.libraries.insert(DefinitionLibrary {
        id: id.clone(),
        name: format!("Synced library · {revision}"),
        scope: DefinitionLibraryScope::WorkspaceLibrary,
        source_path: None,
        tags: vec!["revision-pinned".into()],
        definitions,
        draft_status: Default::default(),
    });
    // Retain opaque BIM/plugin metadata with the pinned library. It never replaces
    // the document's own sidecars or changes already placed occurrences.
    after.extensions.0.insert(
        format!("library_payload_{revision}"),
        crate::plugins::project_codec::decode(bytes)?,
    );
    world
        .resource_mut::<PendingCommandQueue>()
        .push_command(Box::new(InstallLibrary { before, after }));
    crate::plugins::history::apply_pending_history_commands(world);
    Ok(id.0)
}

#[derive(Clone)]
struct LibrarySnapshot {
    interference: crate::plugins::interference::InterferencePolicy,
    recipes: crate::curation::RecipeArtifactRegistry,
    passages: crate::plugins::corpus_gap::CorpusPassageRegistry,
    skills: crate::plugins::agent_skills::AgentSkillRegistry,
    libraries: DefinitionLibraryRegistry,
    materials: MaterialRegistry,
    textures: TextureRegistry,
    extensions: ProjectExtensions,
}
impl LibrarySnapshot {
    fn capture(world: &World) -> Self {
        Self {
            interference: world
                .get_resource::<crate::plugins::interference::InterferencePolicy>()
                .cloned()
                .unwrap_or_default(),
            recipes: world
                .get_resource::<crate::curation::RecipeArtifactRegistry>()
                .cloned()
                .unwrap_or_default(),
            passages: world
                .get_resource::<crate::plugins::corpus_gap::CorpusPassageRegistry>()
                .cloned()
                .unwrap_or_default(),
            skills: world
                .get_resource::<crate::plugins::agent_skills::AgentSkillRegistry>()
                .cloned()
                .unwrap_or_default(),
            libraries: world.resource::<DefinitionLibraryRegistry>().clone(),
            materials: world.resource::<MaterialRegistry>().clone(),
            textures: world
                .get_resource::<TextureRegistry>()
                .cloned()
                .unwrap_or_default(),
            extensions: world
                .get_resource::<ProjectExtensions>()
                .cloned()
                .unwrap_or_default(),
        }
    }
    fn apply(&self, world: &mut World) {
        world.insert_resource(self.interference.clone());
        world.insert_resource(self.recipes.clone());
        world.insert_resource(self.passages.clone());
        world.insert_resource(self.skills.clone());
        world.insert_resource(self.libraries.clone());
        world.insert_resource(self.materials.clone());
        world.insert_resource(self.textures.clone());
        world.insert_resource(self.extensions.clone());
    }
}
struct InstallLibrary {
    before: LibrarySnapshot,
    after: LibrarySnapshot,
}
impl crate::plugins::history::EditorCommand for InstallLibrary {
    fn label(&self) -> &'static str {
        "Install synced library"
    }
    fn apply(&mut self, world: &mut World) {
        self.after.apply(world);
    }
    fn undo(&mut self, world: &mut World) {
        self.before.apply(world);
    }
}

fn save_to_path(world: &mut World, path: &Path) -> Result<(), String> {
    crate::plugins::document_state::require_editable(world)?;
    let bytes = capture_project_file_bytes(world)?;
    let key = path.to_string_lossy().into_owned();
    world.resource::<Storage>().0.save(&bytes, &key)?;

    world.resource_mut::<History>().mark_save_point();
    world
        .resource_mut::<DocumentState>()
        .mark_saved(path.to_path_buf());

    record_recent_path(world, path.to_path_buf());
    clear_active_recovery(world);

    Ok(())
}

fn load_from_path(world: &mut World, path: &Path) -> Result<(), String> {
    let started = web_time::Instant::now();
    let key = path.to_string_lossy().into_owned();
    let contents = world.resource::<Storage>().0.load(&key)?;
    let bytes = contents.len();
    let read_elapsed = started.elapsed();
    crate::secrets::take_scrubbed_count();
    let project: ProjectFile = crate::plugins::project_codec::decode(&contents)?;
    let scrubbed = crate::secrets::take_scrubbed_count();
    // The parsed project owns its data. Release the potentially large source
    // buffer before restoring entities and building their derived geometry.
    drop(contents);
    let parsed_elapsed = started.elapsed();
    let entity_count = project.entities.len();
    load_project(world, project)?;
    info!(
        bytes,
        entity_count,
        read_ms = read_elapsed.as_secs_f64() * 1000.0,
        parse_ms = (parsed_elapsed - read_elapsed).as_secs_f64() * 1000.0,
        restore_ms = (started.elapsed() - parsed_elapsed).as_secs_f64() * 1000.0,
        "Project data loaded (derived render preparation follows)"
    );

    let mut doc_state = world.resource_mut::<DocumentState>();
    doc_state.mark_saved(path.to_path_buf());
    drop(doc_state);

    if scrubbed > 0 {
        // Persist the scrub: rewrite the opened file without the credential.
        warn!(
            count = scrubbed,
            "Dropped stored credentials while opening a document; rewriting it"
        );
        if let Err(error) = save_to_path(world, path) {
            warn!("Could not rewrite the scrubbed document: {error}");
            world.resource_mut::<DocumentState>().dirty = true;
        }
    }

    // A host opened (or returned to after editing a linked source) must show
    // the saved source content immediately, not on the next watcher tick or an
    // explicit refresh. A just-loaded document has no unsaved edits to clobber.
    let refreshed = crate::plugins::modeling::linked_model::refresh_changed_linked_models(world);
    if !refreshed.is_empty() {
        info!(
            count = refreshed.len(),
            "Refreshed linked models changed since the host was saved"
        );
    }

    // Frame what was just opened. Without this the camera keeps whatever pose it
    // had, so opening a project routinely showed an empty grid with the model
    // off the edge of the viewport until the user found Zoom To Extents.
    restore_or_frame_camera_on_document_open(world);

    record_recent_path(world, path.to_path_buf());
    if let Some(mut autosave) = world.get_resource_mut::<RecoveryAutosaveState>() {
        autosave.rotate_document();
    }

    Ok(())
}

fn ensure_extension(mut path: PathBuf) -> PathBuf {
    match path.extension() {
        Some(ext) if ext == FILE_EXTENSION => path,
        _ => {
            let mut name = path.file_name().unwrap_or_default().to_os_string();
            name.push(".");
            name.push(FILE_EXTENSION);
            path.set_file_name(name);
            path
        }
    }
}

fn record_recent_path(world: &mut World, path: PathBuf) {
    let Some(mut recent) = world.get_resource_mut::<RecentFiles>() else {
        return;
    };
    recent.record(path);
    if let Err(error) = recent.persist() {
        warn!("Failed to persist recent project list: {error}");
    }
}

fn normalized_project_path(path: PathBuf) -> PathBuf {
    path.canonicalize().unwrap_or(path)
}

#[cfg(not(target_arch = "wasm32"))]
fn persistence_state_directory() -> Result<PathBuf, String> {
    use etcetera::AppStrategy;

    if let Some(path) = std::env::var_os("TALOS3D_STATE_DIR") {
        return Ok(PathBuf::from(path));
    }
    let strategy = etcetera::choose_app_strategy(etcetera::AppStrategyArgs {
        top_level_domain: "com".to_owned(),
        author: "appverket".to_owned(),
        app_name: "talos3d".to_owned(),
    })
    .map_err(|error| format!("state directory: {error}"))?;
    Ok(strategy.data_dir().join("document-state"))
}

#[cfg(target_arch = "wasm32")]
fn persistence_state_directory() -> Result<PathBuf, String> {
    Err("Local recovery files are unavailable in the browser shell".to_string())
}

fn recent_files_path() -> Result<PathBuf, String> {
    Ok(persistence_state_directory()?.join(RECENT_FILES_NAME))
}

fn recovery_directory() -> Result<PathBuf, String> {
    Ok(persistence_state_directory()?.join(RECOVERY_DIRECTORY_NAME))
}

fn recovery_project_path(id: &str) -> Result<PathBuf, String> {
    Ok(recovery_directory()?.join(format!("autosave-{id}.{FILE_EXTENSION}")))
}

fn recovery_metadata_path(recovery_path: &Path) -> PathBuf {
    recovery_path.with_extension("json")
}

fn recovery_record_from_disk(recovery_path: &Path) -> Option<RecoveryFile> {
    if !recovery_path.is_file() {
        return None;
    }
    let metadata_path = recovery_metadata_path(recovery_path);
    if let Ok(bytes) = fs::read(metadata_path) {
        if let Ok(mut record) = serde_json::from_slice::<RecoveryFile>(&bytes) {
            record.recovery_path = recovery_path.to_path_buf();
            return Some(record);
        }
    }

    let stem = recovery_path.file_stem()?.to_string_lossy();
    let id = stem.strip_prefix("autosave-").unwrap_or(&stem).to_string();
    let saved_at_unix_ms = recovery_path
        .metadata()
        .ok()
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis())
        .unwrap_or_default();
    Some(RecoveryFile {
        id,
        recovery_path: recovery_path.to_path_buf(),
        original_path: None,
        display_name: "Untitled recovered project".to_string(),
        saved_at_unix_ms,
    })
}

fn scan_recovery_files() -> Vec<RecoveryFile> {
    let Ok(directory) = recovery_directory() else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut files = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == FILE_EXTENSION)
        })
        .filter_map(|recovery_path| recovery_record_from_disk(&recovery_path))
        .collect::<Vec<_>>();
    files.sort_by(|left, right| right.saved_at_unix_ms.cmp(&left.saved_at_unix_ms));
    files
}

fn atomic_write_local(path: &Path, bytes: &[u8]) -> Result<(), String> {
    crate::plugins::storage::atomic_write_file(path, bytes)
}

fn new_recovery_id() -> String {
    #[cfg(not(target_arch = "wasm32"))]
    {
        return uuid::Uuid::new_v4().simple().to_string();
    }
    #[cfg(target_arch = "wasm32")]
    {
        format!("browser-{}", unix_time_ms())
    }
}

fn unix_time_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default()
}

#[cfg(not(target_arch = "wasm32"))]
fn autosave_recovery_system(world: &mut World) {
    if let Some(job) = world.resource::<RecoveryAutosaveState>().pending.as_ref() {
        if !job.is_finished() {
            return;
        }
        world.resource_mut::<RecoveryAutosaveState>().finish_write();
        if let Some(mut files) = world.get_resource_mut::<RecoveryFiles>() {
            files.refresh();
        }
    }
    // Detailed previews can temporarily update authored components. Capture
    // recovery only at an authored boundary, as explicit saves do.
    if world
        .get_resource::<TransformState>()
        .is_some_and(|s| !s.is_idle())
    {
        return;
    }

    let dirty = world
        .get_resource::<DocumentState>()
        .is_some_and(|document| document.dirty);
    let delta = world
        .get_resource::<Time>()
        .map(Time::delta)
        .unwrap_or_default();
    let should_autosave = {
        let mut state = world.resource_mut::<RecoveryAutosaveState>();
        if !dirty {
            state.was_dirty = false;
            state.timer.reset();
            return;
        }
        state.timer.tick(delta);
        let should_autosave = !state.was_dirty || state.timer.just_finished();
        state.was_dirty = true;
        should_autosave
    };
    if should_autosave {
        if let Err(error) = write_recovery_autosave(world) {
            warn!("Recovery autosave failed: {error}");
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn autosave_recovery_system(_world: &mut World) {}

#[cfg(not(target_arch = "wasm32"))]
fn write_recovery_autosave(world: &mut World) -> Result<(), String> {
    let project = build_project_file(world)?;
    let (recovery_id, original_path, display_name) = {
        let state = world.resource::<RecoveryAutosaveState>();
        let document = world.resource::<DocumentState>();
        (
            state.recovery_id.clone(),
            document.current_path.clone(),
            document.display_name(),
        )
    };
    let recovery_path = recovery_project_path(&recovery_id)?;
    let saved_at_unix_ms = unix_time_ms();
    let record = RecoveryFile {
        id: recovery_id,
        recovery_path: recovery_path.clone(),
        original_path,
        display_name,
        saved_at_unix_ms,
    };
    // Only this immutable revision crosses threads. An explicit save joins
    // the writer before clearing recovery, preventing an older job from
    // recreating a recovery file after a successful save.
    let job = std::thread::Builder::new()
        .name("project-recovery".into())
        .spawn(move || {
            let bytes = crate::plugins::project_codec::encode(&project)?;
            atomic_write_local(&recovery_path, &bytes)?;
            let metadata = serde_json::to_vec_pretty(&record).map_err(|error| error.to_string())?;
            atomic_write_local(&recovery_metadata_path(&recovery_path), &metadata)?;
            prune_recovery_files()
        })
        .map_err(|error| error.to_string())?;
    world.resource_mut::<RecoveryAutosaveState>().pending = Some(job);
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn prune_recovery_files() -> Result<(), String> {
    for record in scan_recovery_files().into_iter().skip(MAX_RECOVERY_FILES) {
        if record.recovery_path.exists() {
            fs::remove_file(&record.recovery_path).map_err(|error| error.to_string())?;
        }
        let metadata = recovery_metadata_path(&record.recovery_path);
        if metadata.exists() {
            fs::remove_file(metadata).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

fn clear_active_recovery(world: &mut World) {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(mut state) = world.get_resource_mut::<RecoveryAutosaveState>() {
        state.finish_write();
    }
    let Some(recovery_id) = world
        .get_resource::<RecoveryAutosaveState>()
        .map(|state| state.recovery_id.clone())
    else {
        return;
    };
    if let Ok(path) = recovery_project_path(&recovery_id) {
        if path.exists() {
            if let Err(error) = fs::remove_file(&path) {
                warn!(
                    "Failed to remove recovery file '{}': {error}",
                    path.display()
                );
            }
        }
        let metadata = recovery_metadata_path(&path);
        if metadata.exists() {
            if let Err(error) = fs::remove_file(&metadata) {
                warn!(
                    "Failed to remove recovery metadata '{}': {error}",
                    metadata.display()
                );
            }
        }
    }
    if let Some(mut state) = world.get_resource_mut::<RecoveryAutosaveState>() {
        state.was_dirty = false;
        state.timer.reset();
    }
    if let Some(mut recovery_files) = world.get_resource_mut::<RecoveryFiles>() {
        recovery_files.refresh();
    }
}

/// Flush authored drawing metadata at the persistence boundary rather than
/// depending on the relative order of API requests and Update systems.
fn sync_drawing_metadata(world: &mut World) {
    crate::plugins::dimension_line::sync_dimension_annotations(world);
    crate::plugins::clipping_planes::sync_section_views(world);
    crate::plugins::drafting::plugin::sync_drafting_annotations(world);
    crate::plugins::drafting::draft::sync_drafts(world);
    crate::plugins::drafting::primitive::sync_draft_primitives(world);
}

fn build_project_file(world: &mut World) -> Result<ProjectFile, String> {
    sync_drawing_metadata(world);
    // `Without<PreviewOnly>` is defense-in-depth: the definition preview scene
    // spawns an occurrence root with `ElementId(u64::MAX - 1)` that must never
    // appear in a saved project file.  `PreviewOnly` is the single gate.
    let mut query = world.query_filtered::<Entity, (With<ElementId>, Without<PreviewOnly>)>();
    let entity_ids: Vec<Entity> = query.iter(world).collect();
    let registry = world.resource::<CapabilityRegistry>();

    let mut entities = entity_ids
        .into_iter()
        .filter_map(|entity| world.get_entity(entity).ok())
        .filter_map(|entity_ref| {
            // Persist authored fields. Presentation capture additionally rebuilds
            // aggregate bounds, which are omitted from the file.
            let snapshot = registry.capture_edit_snapshot(&entity_ref, world)?;
            let semantic = capture_semantic_sidecars(&entity_ref);
            Some((snapshot, semantic))
        })
        .filter(|(snapshot, _)| {
            snapshot.scope() == crate::authored_entity::EntityScope::AuthoredModel
        })
        .map(|(snapshot, semantic)| PersistedEntityRecord {
            type_name: snapshot.type_name().to_string(),
            data: snapshot.to_persisted_json(),
            semantic,
        })
        .collect::<Vec<_>>();
    entities.sort_by_key(entity_record_sort_key);
    entities.extend(
        world
            .resource::<OpaquePersistedEntities>()
            .0
            .iter()
            .cloned(),
    );

    let doc_props = world.resource::<DocumentProperties>().clone();
    let layer_registry = world.resource::<LayerRegistry>().clone();
    let layers = if layer_registry.layers.len() > 1 {
        Some(layer_registry)
    } else {
        None
    };
    let mut material_registry = MaterialRegistry::default();
    // Built-in materials are omitted only if the document never uses them.
    let mut needed_builtins = std::collections::BTreeSet::new();
    let mut collect = |a: &crate::plugins::materials::MaterialAssignment| {
        needed_builtins.extend(
            a.explicit_render_material_ids()
                .into_iter()
                .filter(|s| is_builtin_material_id(s)),
        );
    };
    for a in world
        .query::<&crate::plugins::materials::MaterialAssignment>()
        .iter(world)
    {
        collect(a);
    }
    for def in world.definitions().list() {
        if let Some(a) = &def.material_assignment {
            collect(a)
        }
    }
    for lib in world.resource::<DefinitionLibraryRegistry>().list() {
        if !matches!(
            lib.scope,
            crate::plugins::modeling::definition::DefinitionLibraryScope::Bundled
                | crate::plugins::modeling::definition::DefinitionLibraryScope::SharedRelease
        ) {
            for def in lib.definitions.values() {
                if let Some(a) = &def.material_assignment {
                    collect(a)
                }
            }
        }
    }
    let source_textures = world.resource::<TextureRegistry>();
    let mut portable_textures =
        crate::plugins::materials::portable_texture_registry(world, source_textures)?;
    for material in world.resource::<MaterialRegistry>().all() {
        if !is_builtin_material_id(&material.id) || needed_builtins.contains(&material.id) {
            let mut saved = material.clone();
            crate::plugins::materials::embed_saved_textures(
                world,
                &mut saved,
                source_textures,
                &mut portable_textures,
            )?;
            material_registry.upsert(saved);
        }
    }
    let materials = (material_registry.count() > 0).then_some(material_registry);
    let has_textures = portable_textures.all().next().is_some();
    let textures = has_textures.then_some(portable_textures);
    let definition_registry = world.definitions().snapshot();
    let definitions = if definition_registry.list().is_empty() {
        None
    } else {
        Some(definition_registry)
    };
    let mut definition_library_registry = DefinitionLibraryRegistry::default();
    for library in world.resource::<DefinitionLibraryRegistry>().list() {
        if !matches!(
            library.scope,
            crate::plugins::modeling::definition::DefinitionLibraryScope::Bundled
                | crate::plugins::modeling::definition::DefinitionLibraryScope::SharedRelease
        ) {
            definition_library_registry.insert(library.clone());
        }
    }
    let definition_libraries = if definition_library_registry.list().is_empty() {
        None
    } else {
        Some(definition_library_registry)
    };
    let named_view_registry = world.resource::<NamedViewRegistry>().clone();
    let named_views = if named_view_registry.views.is_empty() {
        None
    } else {
        Some(named_view_registry)
    };
    let lighting = world.get_resource::<SceneLightingSettings>().cloned();
    let sources = world.get_resource::<SourceRegistry>().and_then(|reg| {
        let project_entries: Vec<SourceRegistryEntry> =
            reg.project_scope_entries().cloned().collect();
        if project_entries.is_empty() {
            None
        } else {
            Some(project_entries)
        }
    });
    let nominations = world.get_resource::<NominationQueue>().and_then(|q| {
        if q.is_empty() {
            None
        } else {
            Some(q.list().iter().cloned().collect::<Vec<_>>())
        }
    });
    let material_specs = world
        .get_resource::<MaterialSpecRegistry>()
        .and_then(|registry| {
            let specs = registry.project_scope_specs();
            if specs.is_empty() {
                None
            } else {
                Some(specs)
            }
        });
    let knowledge_recipe_drafts = world.get_resource::<RecipeDraftRegistry>().and_then(|q| {
        let drafts = q.project_assets();
        if drafts.is_empty() {
            None
        } else {
            Some(drafts)
        }
    });
    let knowledge_assembly_pattern_drafts = world
        .get_resource::<AssemblyPatternDraftRegistry>()
        .and_then(|q| {
            let drafts = q.project_assets();
            if drafts.is_empty() {
                None
            } else {
                Some(drafts)
            }
        });
    let corpus_gaps = world.get_resource::<CorpusGapQueue>().and_then(|q| {
        let gaps = q.snapshot();
        if gaps.is_empty() {
            None
        } else {
            Some(gaps)
        }
    });

    let mut extensions = world
        .get_resource::<ProjectExtensions>()
        .map(|e| e.0.clone())
        .unwrap_or_default();
    extensions.remove("core.parametric_instances.v1");
    if let Some(mut store) = world.get_resource::<ParametricStore>().cloned() {
        if store.instances().next().is_some() {
            let element_ids = world
                .query::<&ElementId>()
                .iter(world)
                .map(|id| id.0)
                .collect();
            store.validate_document(&element_ids)?;
            extensions.insert(
                "core.parametric_instances.v1".into(),
                serde_json::to_value(store).map_err(|e| e.to_string())?,
            );
        }
    }
    extensions.remove("core.project_agent_skills.v1");
    if let Some(registry) = world.get_resource::<crate::plugins::agent_skills::AgentSkillRegistry>()
    {
        let skills = registry.private_skills();
        if !skills.is_empty() {
            extensions.insert(
                "core.project_agent_skills.v1".into(),
                serde_json::to_value(skills).map_err(|e| e.to_string())?,
            );
        }
    }
    extensions.remove("core.project_knowledge_passages.v1");
    if let Some(registry) =
        world.get_resource::<crate::plugins::corpus_gap::CorpusPassageRegistry>()
    {
        let passages = registry.project_passages();
        if !passages.is_empty() {
            extensions.insert(
                "core.project_knowledge_passages.v1".into(),
                serde_json::to_value(passages).map_err(|e| e.to_string())?,
            );
        }
    }
    extensions.remove("core.project_recipe_artifacts.v1");
    if let Some(registry) = world.get_resource::<crate::curation::RecipeArtifactRegistry>() {
        let artifacts = registry.project_artifacts();
        if !artifacts.is_empty() {
            extensions.insert(
                "core.project_recipe_artifacts.v1".into(),
                serde_json::to_value(artifacts).map_err(|e| e.to_string())?,
            );
        }
    }
    extensions.remove("core.project_interference_rules.v1");
    if let Some(policy) = world.get_resource::<crate::plugins::interference::InterferencePolicy>() {
        let rules = policy.project_rules();
        if !rules.is_empty() {
            extensions.insert(
                "core.project_interference_rules.v1".into(),
                serde_json::to_value(rules).map_err(|e| e.to_string())?,
            );
        }
    }
    Ok(ProjectFile {
        extensions,
        foreign_sources: world
            .get_resource::<crate::plugins::foreign_source::SourceArtifacts>()
            .filter(|a| !a.0.is_empty())
            .cloned(),
        version: PROJECT_FILE_VERSION,
        created_by: Some(current_project_created_by()),
        next_element_id: world.resource::<ElementIdAllocator>().next_value(),
        document_properties: Some(doc_props),
        layers,
        hidden_objects: referenced_hidden_objects(world, &entities),
        locked_objects: referenced_locked_objects(world, &entities),
        materials,
        textures,
        definitions,
        definition_libraries,
        property_semantic_references: world
            .get_resource::<PropertyReferenceOverrides>()
            .filter(|overrides| !overrides.is_empty())
            .cloned(),
        named_views,
        viewport_camera: current_viewport_camera(world),
        lighting,
        sources,
        nominations,
        material_specs,
        knowledge_recipe_drafts,
        knowledge_assembly_pattern_drafts,
        corpus_gaps,
        entities,
    })
}

pub(crate) fn serialize_entity_records_as_project(
    world: &World,
    next_element_id: u64,
    entities: Vec<PersistedEntityRecord>,
) -> Result<Vec<u8>, String> {
    let doc_props = world.get_resource::<DocumentProperties>().cloned();
    let layers = referenced_project_layers(world, &entities);
    let definitions = world
        .try_definitions()
        .filter(|registry| !registry.list().is_empty())
        .map(|registry| registry.snapshot());
    let named_views = world
        .get_resource::<NamedViewRegistry>()
        .filter(|registry| !registry.views.is_empty())
        .cloned();
    let lighting = world.get_resource::<SceneLightingSettings>().cloned();
    let (materials, textures) = referenced_project_materials(world, &entities);

    let referenced_digests: BTreeSet<String> = entities
        .iter()
        .filter_map(|e| {
            let link = e
                .data
                .pointer("/TriangleMesh/semantic_shadow/source/retained_source/digest")
                .or_else(|| {
                    e.data
                        .pointer("/identity/foreign_interpretation/source/digest")
                });
            link.and_then(Value::as_str).map(str::to_owned)
        })
        .collect();
    let foreign_sources = world
        .get_resource::<crate::plugins::foreign_source::SourceArtifacts>()
        .map(|a| {
            crate::plugins::foreign_source::SourceArtifacts(
                a.0.iter()
                    .filter(|(d, _)| referenced_digests.contains(*d))
                    .map(|(d, a)| (d.clone(), a.clone()))
                    .collect(),
            )
        })
        .filter(|a| !a.0.is_empty());
    let project = ProjectFile {
        foreign_sources,
        extensions: Default::default(),
        version: PROJECT_FILE_VERSION,
        created_by: Some(current_project_created_by()),
        next_element_id,
        document_properties: doc_props,
        layers,
        hidden_objects: referenced_hidden_objects(world, &entities),
        locked_objects: referenced_locked_objects(world, &entities),
        materials,
        textures,
        definitions,
        definition_libraries: None,
        property_semantic_references: None,
        named_views,
        viewport_camera: None,
        lighting,
        sources: None,
        nominations: None,
        material_specs: None,
        knowledge_recipe_drafts: None,
        knowledge_assembly_pattern_drafts: None,
        corpus_gaps: None,
        entities,
    };
    serde_json::to_vec(&project).map_err(|error| error.to_string())
}

fn referenced_locked_objects(
    world: &World,
    entities: &[PersistedEntityRecord],
) -> BTreeSet<ElementId> {
    let Some(state) = world.get_resource::<super::object_locks::ObjectLocks>() else {
        return BTreeSet::new();
    };
    entities
        .iter()
        .map(|record| ElementId(entity_record_sort_key(record).1))
        .filter(|id| state.locked.contains(id))
        .collect()
}

fn referenced_hidden_objects(
    world: &World,
    entities: &[PersistedEntityRecord],
) -> BTreeSet<ElementId> {
    let Some(state) = world.get_resource::<ObjectVisibility>() else {
        return BTreeSet::new();
    };
    entities
        .iter()
        .map(|record| ElementId(entity_record_sort_key(record).1))
        .filter(|id| state.hidden.contains(id))
        .collect()
}

fn referenced_project_layers(
    world: &World,
    entities: &[PersistedEntityRecord],
) -> Option<LayerRegistry> {
    let source_layers = world.get_resource::<LayerRegistry>()?;
    let mut layer_names = BTreeSet::new();
    for record in entities {
        collect_layer_refs(&record.data, &mut layer_names);
        if let Some(layer) = record
            .semantic
            .as_ref()
            .and_then(|s| s.layer_assignment.as_ref())
        {
            layer_names.insert(layer.layer.clone());
        }
    }
    layer_names.remove(DEFAULT_LAYER_NAME);
    if layer_names.is_empty() {
        return None;
    }
    Some(source_layers.subset_for_names(layer_names.iter().map(String::as_str)))
}

fn referenced_project_materials(
    world: &World,
    entities: &[PersistedEntityRecord],
) -> (Option<MaterialRegistry>, Option<TextureRegistry>) {
    let Some(source_materials) = world.get_resource::<MaterialRegistry>() else {
        return (None, None);
    };

    let mut material_ids = std::collections::BTreeSet::new();
    for record in entities {
        collect_material_refs(&record.data, &mut material_ids);
    }

    let mut materials = MaterialRegistry::default();
    let mut texture_ids = std::collections::BTreeSet::new();
    for material_id in material_ids {
        if is_builtin_material_id(&material_id) {
            continue;
        }
        let Some(material) = source_materials.get(&material_id) else {
            continue;
        };
        texture_ids.extend(material_texture_asset_ids(material));
        materials.upsert(material.clone());
    }

    let materials = if materials.count() > 0 {
        Some(materials)
    } else {
        None
    };
    let textures = if texture_ids.is_empty() {
        None
    } else {
        world
            .get_resource::<TextureRegistry>()
            .map(|registry| registry.referenced_subset(&texture_ids))
    };

    (materials, textures)
}

fn collect_material_refs(value: &Value, material_ids: &mut std::collections::BTreeSet<String>) {
    match value {
        Value::String(value) => {
            if let Some(material_id) = value.strip_prefix(MATERIAL_REF_PREFIX) {
                material_ids.insert(material_id.to_string());
            }
        }
        Value::Array(values) => {
            for value in values {
                collect_material_refs(value, material_ids);
            }
        }
        Value::Object(values) => {
            for value in values.values() {
                collect_material_refs(value, material_ids);
            }
        }
        Value::Bool(_) | Value::Number(_) | Value::Null => {}
    }
}

fn collect_layer_refs(value: &Value, layer_names: &mut BTreeSet<String>) {
    match value {
        Value::Object(values) => {
            for (key, value) in values {
                if key == "layer" {
                    if let Some(layer) = value.as_str() {
                        layer_names.insert(layer.to_string());
                    }
                } else {
                    collect_layer_refs(value, layer_names);
                }
            }
        }
        Value::Array(values) => {
            for value in values {
                collect_layer_refs(value, layer_names);
            }
        }
        Value::String(_) | Value::Bool(_) | Value::Number(_) | Value::Null => {}
    }
}

#[cfg(test)]
pub(crate) fn deserialize_project_entity_records(
    bytes: &[u8],
) -> Result<(u64, Vec<PersistedEntityRecord>), String> {
    let project: ProjectFile = crate::plugins::project_codec::decode(bytes)?;
    validate_project_header(
        project.version,
        project.created_by.as_ref(),
        "linked model project",
    )?;
    Ok((project.next_element_id, project.entities))
}

pub(crate) struct ProjectEntityRecords {
    pub layers: Option<LayerRegistry>,
    pub hidden_objects: BTreeSet<ElementId>,
    pub definitions: Option<DefinitionSnapshot>,
    pub entities: Vec<PersistedEntityRecord>,
    pub materials: Option<MaterialRegistry>,
    pub textures: Option<TextureRegistry>,
}

pub(crate) fn deserialize_project_entity_records_with_assets(
    bytes: &[u8],
) -> Result<ProjectEntityRecords, String> {
    let project: ProjectFile = crate::plugins::project_codec::decode(bytes)?;
    validate_project_header(
        project.version,
        project.created_by.as_ref(),
        "linked model project",
    )?;
    if project
        .foreign_sources
        .as_ref()
        .is_some_and(|a| !a.0.is_empty())
    {
        return Err("Linked-model import of retained foreign sources requires an asset migration; open this project normally to preserve its source context".into());
    }
    Ok(ProjectEntityRecords {
        layers: project.layers,
        hidden_objects: project.hidden_objects,
        definitions: project.definitions,
        entities: project.entities,
        materials: project.materials,
        textures: project.textures,
    })
}

/// The camera a just-opened document asked to be restored to. Consumed by
/// [`restore_or_frame_camera_on_document_open`]; `None` means the file predates
/// camera persistence and the whole model is framed instead.
#[derive(Resource, Debug, Default, Clone)]
pub(crate) struct SavedViewportCamera(pub(crate) Option<crate::plugins::named_views::NamedView>);

/// The camera to persist: while Drafting is active its orthographic plane view
/// is session state, so the camera it will restore is the one saved.
fn current_viewport_camera(world: &World) -> Option<crate::plugins::named_views::NamedView> {
    let resting = world
        .get_resource::<crate::plugins::drafting::DraftingWorkspaceState>()
        .and_then(|state| state.resting_orbit());
    let orbit = match resting {
        Some(orbit) => orbit,
        None => {
            let mut query = world.try_query::<(&crate::plugins::camera::OrbitCamera, &Camera)>()?;
            query
                .iter(world)
                .find(|(_, camera)| camera.is_active)
                .or_else(|| query.iter(world).next())
                .map(|(orbit, _)| orbit.clone())?
        }
    };
    Some(crate::plugins::named_views::NamedView::from_orbit(
        "viewport", &orbit,
    ))
}

/// After opening a document: restore its saved camera, or frame the model when
/// the file carries none.
pub(crate) fn restore_or_frame_camera_on_document_open(world: &mut World) {
    let saved = world
        .remove_resource::<SavedViewportCamera>()
        .and_then(|saved| saved.0);
    if let Some(view) = saved {
        if crate::plugins::named_views::restore_view_now(world, &view) {
            return;
        }
    }
    crate::plugins::command_registry::frame_camera_on_document_open(world);
    // A plan opened in Floor Plan Mode is framed again beside its panels.
    crate::plugins::drafting::workspace::request_plan_reframe(world);
}

/// Replace the authored property-descriptor references and re-apply them to
/// the registered schemas. Registered schemas are runtime data, so a previous
/// document's overrides are first withdrawn.
fn restore_property_reference_overrides(world: &mut World, next: PropertyReferenceOverrides) {
    let previous = world
        .remove_resource::<PropertyReferenceOverrides>()
        .unwrap_or_default();
    if let Some(mut registry) = world.get_resource_mut::<PropertySetSchemaRegistry>() {
        // Withdrawn overrides lose their effect; only declared schemas remain
        // authoritative for descriptors the new document does not override.
        for entry in previous.iter() {
            if next.get(&entry.key).is_none() {
                registry.set_property_references(&entry.key, Default::default());
            }
        }
        next.apply_to(&mut registry);
    }
    world.insert_resource(next);
}

fn load_project(world: &mut World, project: ProjectFile) -> Result<(), String> {
    let ProjectFile {
        extensions,
        foreign_sources,
        version,
        created_by,
        mut next_element_id,
        document_properties,
        layers,
        hidden_objects,
        locked_objects,
        materials,
        textures,
        definitions,
        definition_libraries,
        property_semantic_references,
        named_views,
        viewport_camera,
        lighting,
        sources,
        nominations,
        material_specs,
        knowledge_recipe_drafts,
        knowledge_assembly_pattern_drafts,
        corpus_gaps,
        entities,
    } = project;

    validate_project_header(version, created_by.as_ref(), "project")?;
    let foreign_sources = foreign_sources.unwrap_or_default();
    foreign_sources.validate()?;

    let had_lighting = lighting.is_some();
    let registry = world.resource::<CapabilityRegistry>();
    let mut recognized = Vec::new();
    let mut opaque = Vec::new();
    let mut legacy_dimension_annotations = Vec::new();
    let mut legacy_section_views = Vec::new();

    for mut record in entities {
        let source_link = record
            .data
            .pointer("/TriangleMesh/semantic_shadow/source/retained_source/digest")
            .or_else(|| {
                record
                    .data
                    .pointer("/identity/foreign_interpretation/source/digest")
            });
        if let Some(digest) = source_link.and_then(Value::as_str) {
            if !foreign_sources.0.contains_key(digest) {
                return Err(format!("Retained source artifact {digest} is missing"));
            }
        }
        upgrade_legacy_entity_record(&mut record, &mut next_element_id);
        if matches!(record.type_name.as_str(), "dimension_line" | "clip_plane") {
            ensure_metadata_record_element_id(&mut record.data, &mut next_element_id);
        }
        if record.type_name == "dimension_line" {
            legacy_dimension_annotations.push(record.data);
            continue;
        }
        if record.type_name == "clip_plane" {
            legacy_section_views.push(record.data);
            continue;
        }
        if let Some(factory) = registry.factory_for(&record.type_name) {
            let snapshot = factory.from_persisted_json(&record.data)?;
            // Older/extracted documents may carry a stale allocator watermark.
            // Never reuse an authored identity when editing the loaded document.
            next_element_id = next_element_id.max(
                snapshot
                    .element_id()
                    .0
                    .checked_add(1)
                    .ok_or_else(|| "Project element identity space is exhausted".to_string())?,
            );
            recognized.push((snapshot, record.semantic));
        } else {
            opaque.push(record);
        }
    }

    let mut parametric_store: ParametricStore = extensions
        .get("core.parametric_instances.v1")
        .map(|v| serde_json::from_value(v.clone()).map_err(|e| e.to_string()))
        .transpose()?
        .unwrap_or_default();
    let parametric_member_ids = recognized
        .iter()
        .map(|(snapshot, _)| snapshot.element_id().0)
        .collect();
    parametric_store.validate_document(&parametric_member_ids)?;

    let mut skill_registry = world
        .get_resource::<crate::plugins::agent_skills::AgentSkillRegistry>()
        .cloned()
        .unwrap_or_default();
    skill_registry.clear_private();
    let private_skills: Vec<crate::plugins::agent_skills::AgentSkill> = extensions
        .get("core.project_agent_skills.v1")
        .map(|v| serde_json::from_value(v.clone()).map_err(|e| e.to_string()))
        .transpose()?
        .unwrap_or_default();
    for skill in private_skills {
        skill_registry.insert_private(skill)?;
    }
    // Validate into a cloned registry before replacing the document. Opening
    // another project drops private passages while keeping shipped pack content.
    let mut passage_registry = world
        .get_resource::<crate::plugins::corpus_gap::CorpusPassageRegistry>()
        .cloned()
        .unwrap_or_default();
    passage_registry.clear_project_passages();
    let project_passages: Vec<crate::plugins::knowledge_persistence::PersistedPassage> = extensions
        .get("core.project_knowledge_passages.v1")
        .map(|v| serde_json::from_value(v.clone()).map_err(|e| e.to_string()))
        .transpose()?
        .unwrap_or_default();
    for passage in project_passages {
        passage_registry.register_private(passage)?;
    }
    let mut recipe_registry = world
        .get_resource::<crate::curation::RecipeArtifactRegistry>()
        .cloned()
        .unwrap_or_default();
    recipe_registry.clear_project_artifacts();
    let private_recipes: Vec<crate::curation::RecipeArtifact> = extensions
        .get("core.project_recipe_artifacts.v1")
        .map(|v| serde_json::from_value(v.clone()).map_err(|e| e.to_string()))
        .transpose()?
        .unwrap_or_default();
    for artifact in private_recipes {
        recipe_registry.insert_private(artifact)?;
    }
    let mut interference_policy = world
        .get_resource::<crate::plugins::interference::InterferencePolicy>()
        .cloned()
        .unwrap_or_default();
    interference_policy.clear_project_rules();
    let private_rules: Vec<crate::plugins::interference::InterferenceRule> = extensions
        .get("core.project_interference_rules.v1")
        .map(|v| serde_json::from_value(v.clone()).map_err(|e| e.to_string()))
        .transpose()?
        .unwrap_or_default();
    for rule in private_rules {
        interference_policy.insert_private(rule)?;
    }
    clear_scene(world);
    world.insert_resource(ProjectExtensions(extensions));
    world.insert_resource(skill_registry);
    world.insert_resource(passage_registry);
    world.insert_resource(recipe_registry);
    world.insert_resource(interference_policy);
    world.insert_resource(foreign_sources);

    let doc_props = match document_properties {
        Some(props) => props,
        None => {
            let mut props = DocumentProperties::default();
            if let Some(defaults_registry) = world.get_resource::<DefaultsRegistry>() {
                defaults_registry.apply_all(&mut props);
            }
            props
        }
    };
    let mut doc_props = doc_props;
    if !legacy_dimension_annotations.is_empty()
        && !doc_props
            .domain_defaults
            .contains_key(crate::plugins::dimension_line::DIMENSION_ANNOTATIONS_KEY)
    {
        doc_props.domain_defaults.insert(
            crate::plugins::dimension_line::DIMENSION_ANNOTATIONS_KEY.to_string(),
            Value::Array(legacy_dimension_annotations),
        );
    }
    if !legacy_section_views.is_empty()
        && !doc_props
            .domain_defaults
            .contains_key(crate::plugins::clipping_planes::SECTION_VIEW_METADATA_KEY)
    {
        doc_props.domain_defaults.insert(
            crate::plugins::clipping_planes::SECTION_VIEW_METADATA_KEY.to_string(),
            Value::Array(legacy_section_views),
        );
    }
    world.insert_resource(doc_props);
    world.insert_resource(layers.unwrap_or_default());
    world.insert_resource(ObjectVisibility {
        hidden: hidden_objects,
    });
    world.insert_resource(super::object_locks::ObjectLocks {
        locked: locked_objects,
    });
    let mut textures = textures.unwrap_or_default();
    textures.rebuild_fingerprint_index();
    world.insert_resource(textures);
    world.insert_resource(materials.unwrap_or_default());
    reseed_builtin_materials(world);
    let mut normalized_materials = {
        let materials = world.resource::<MaterialRegistry>();
        materials.all().cloned().collect::<Vec<_>>()
    };
    if let Some(mut textures) = world.get_resource_mut::<TextureRegistry>() {
        for material in &mut normalized_materials {
            normalize_material_textures(material, &mut textures);
        }
    }
    if let Some(mut materials) = world.get_resource_mut::<MaterialRegistry>() {
        for material in normalized_materials {
            if let Some(existing) = materials.get_mut(&material.id) {
                *existing = material;
            }
        }
    }
    let mut definition_registry = definitions.unwrap_or_default();
    let migrated_definition_materials = definition_registry.migrate_legacy_material_assignments();
    world.replace_definitions(definition_registry);
    if !migrated_definition_materials.is_empty() {
        let mut changed =
            world.resource_mut::<crate::plugins::modeling::occurrence::ChangedDefinitions>();
        for definition_id in migrated_definition_materials {
            changed.mark_changed(definition_id);
        }
    }
    let mut definition_library_registry = definition_libraries.unwrap_or_default();
    definition_library_registry.demote_unverified_shared_scopes();
    for (library_id, migrated) in definition_library_registry.migrate_legacy_material_assignments()
    {
        info!(
            "PP-099: migrated {} definition(s) in project library '{}' \
             from legacy domain_data material_assignment: {}",
            migrated.len(),
            library_id.0,
            migrated
                .iter()
                .map(|id| id.0.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    #[cfg(feature = "model-api")]
    super::knowledge_cloud::retain_session_libraries(world, &mut definition_library_registry);
    world.insert_resource(definition_library_registry);
    if let Err(error) = apply_registered_bundled_definition_libraries(world) {
        error!("Failed to restore bundled definition libraries after project load: {error}");
    }
    restore_property_reference_overrides(world, property_semantic_references.unwrap_or_default());
    world.insert_resource(named_views.unwrap_or_default());
    world.insert_resource(SavedViewportCamera(viewport_camera));
    if let Some(lighting) = lighting {
        world.insert_resource(lighting);
    } else if !had_lighting {
        ensure_default_lighting_scene(world);
    }
    world.init_resource::<OpaquePersistedEntities>();
    world.init_resource::<SourceRegistry>();
    world.init_resource::<NominationQueue>();
    world.init_resource::<MaterialSpecRegistry>();
    world.init_resource::<CorpusGapQueue>();
    world.init_resource::<RecipeDraftRegistry>();
    world.init_resource::<AssemblyPatternDraftRegistry>();
    if let Some(mut registry) = world.get_resource_mut::<SourceRegistry>() {
        registry.replace_project_scope(sources.unwrap_or_default());
    }
    if let Some(mut queue) = world.get_resource_mut::<NominationQueue>() {
        queue.restore(nominations.unwrap_or_default());
    }
    if let Some(mut registry) = world.get_resource_mut::<MaterialSpecRegistry>() {
        registry.replace_project_scope(material_specs.unwrap_or_default());
    }
    if let Some(mut queue) = world.get_resource_mut::<CorpusGapQueue>() {
        queue.restore(corpus_gaps.unwrap_or_default());
    }
    if let Some(mut registry) = world.get_resource_mut::<RecipeDraftRegistry>() {
        registry.restore(knowledge_recipe_drafts.unwrap_or_default());
    }
    if let Some(mut registry) = world.get_resource_mut::<AssemblyPatternDraftRegistry>() {
        registry.restore(knowledge_assembly_pattern_drafts.unwrap_or_default());
    }
    if !opaque.is_empty() {
        warn!(
            "Loaded {} opaque persisted entity record(s); they will be preserved on save but are not editable until a matching authored-entity factory is registered",
            opaque.len()
        );
    }
    world.resource_mut::<OpaquePersistedEntities>().0 = opaque;
    recognized.sort_by_key(|(snapshot, _)| snapshot_dependency_order(snapshot));
    let mut restored_snapshots = Vec::with_capacity(recognized.len());
    for (snapshot, semantic) in recognized {
        snapshot.apply_to(world);
        if let Some(semantic) = semantic {
            apply_semantic_sidecars(world, snapshot.element_id(), &semantic);
        }
        stamp_authored_entity_dependencies(world, &snapshot);
        restored_snapshots.push(snapshot);
    }
    // Restore private authored membership after snapshots, in one scene traversal.
    let parametric_refs: std::collections::HashMap<_, _> = parametric_store
        .instances()
        .flat_map(|instance| {
            instance
                .geometry
                .iter()
                .enumerate()
                .map(move |(index, id)| {
                    let member_label = instance
                        .definition
                        .as_ref()
                        .and_then(|d| d.representation.as_ref())
                        .and_then(|r| r.members.get(index))
                        .and_then(|m| m.label.clone());
                    (
                        *id,
                        crate::plugins::parametric_mcp::ParametricInstanceRef {
                            instance_id: instance.instance_id,
                            member_index: index as u32,
                            member_label,
                        },
                    )
                })
        })
        .collect();
    let members: Vec<_> = world
        .query::<(Entity, &ElementId)>()
        .iter(world)
        .filter_map(|(entity, id)| parametric_refs.get(&id.0).cloned().map(|r| (entity, r)))
        .collect();
    for (entity, membership) in members {
        world.entity_mut(entity).insert(membership);
    }
    world.insert_resource(parametric_store);
    world
        .resource_mut::<ElementIdAllocator>()
        .set_next(next_element_id);
    let assembly_group_reconciliation =
        crate::plugins::modeling::group::reconcile_semantic_assembly_groups(world);
    if assembly_group_reconciliation.linked_assemblies > 0
        || assembly_group_reconciliation.rewritten_groups > 0
    {
        info!(
            "Reconciled {} semantic assembly/group link(s) and rewrote {} physical group(s) into a canonical containment tree",
            assembly_group_reconciliation.linked_assemblies,
            assembly_group_reconciliation.rewritten_groups,
        );
    }
    world.resource_mut::<History>().clear();
    world.resource_mut::<PendingCommandQueue>().clear();
    world.resource_mut::<PropertyEditState>().clear();
    world.resource_mut::<TransformState>().clear();
    if let Some(mut active) =
        world.get_resource_mut::<crate::plugins::transform::ActiveTransformPreview>()
    {
        *active = Default::default();
    }
    if let Some(mut plans) =
        world.get_resource_mut::<crate::plugins::authored_edit_plan::AuthoredEditPlanRegistry>()
    {
        plans.clear();
    }
    world
        .resource_mut::<NextState<ActiveTool>>()
        .set(ActiveTool::Select);
    // Restore exact authored IDs before callers can resolve Draft membership.
    sync_drawing_metadata(world);
    super::object_locks::refresh_object_locks(world);
    focus_camera_on_loaded_snapshots(world, &restored_snapshots);
    Ok(())
}

fn validate_project_header(
    version: u32,
    created_by: Option<&ProjectCreatedBy>,
    label: &str,
) -> Result<(), String> {
    if !(PROJECT_FILE_MIN_SUPPORTED_VERSION..=PROJECT_FILE_VERSION).contains(&version) {
        return Err(format!(
            "Unsupported project version {} (supported {}..={})",
            version, PROJECT_FILE_MIN_SUPPORTED_VERSION, PROJECT_FILE_VERSION
        ));
    }
    let created_by = created_by.ok_or_else(|| {
        format!("{label} version {version} is missing the created_by project format tag")
    })?;
    if created_by.project_format_version != version {
        return Err(format!(
            "Project created_by format version {} does not match file version {}",
            created_by.project_format_version, version
        ));
    }
    if created_by.format_tag != PROJECT_FORMAT_TAG {
        return Err(format!(
            "Unsupported project format tag '{}' (expected '{}')",
            created_by.format_tag, PROJECT_FORMAT_TAG
        ));
    }
    Ok(())
}

fn focus_camera_on_loaded_snapshots(world: &mut World, snapshots: &[BoxedEntity]) {
    let Some(bounds) = combined_snapshot_bounds(snapshots) else {
        return;
    };
    let _ = focus_orbit_camera_on_bounds(world, bounds);
}

fn combined_snapshot_bounds(snapshots: &[BoxedEntity]) -> Option<EntityBounds> {
    snapshots
        .iter()
        .filter_map(|snapshot| snapshot.bounds())
        .reduce(|acc, bounds| EntityBounds {
            min: acc.min.min(bounds.min),
            max: acc.max.max(bounds.max),
        })
}

fn entity_record_sort_key(record: &PersistedEntityRecord) -> (u8, u64) {
    let type_order = crate::plugins::commands::snapshot_dependency_order_by_name(&record.type_name);
    let element_id = record
        .data
        .get("element_id")
        .and_then(Value::as_u64)
        .or_else(|| {
            record.data.as_object().and_then(|obj| {
                obj.values()
                    .find_map(|v| v.get("element_id").and_then(Value::as_u64))
            })
        })
        .unwrap_or(u64::MAX);
    (type_order, element_id)
}

fn upgrade_legacy_entity_record(record: &mut PersistedEntityRecord, next_element_id: &mut u64) {
    if !is_legacy_primitive_record_type(&record.type_name) {
        return;
    }
    let Some(object) = record.data.as_object_mut() else {
        return;
    };
    if !object.contains_key("element_id") {
        object.insert("element_id".to_string(), Value::from(*next_element_id));
        *next_element_id += 1;
    }
    object.entry("rotation".to_string()).or_insert_with(|| {
        serde_json::to_value(crate::plugins::modeling::primitives::ShapeRotation::default())
            .unwrap_or(Value::Null)
    });
}

fn ensure_metadata_record_element_id(data: &mut Value, next_element_id: &mut u64) {
    let Some(object) = data.as_object_mut() else {
        return;
    };
    if !object.contains_key("element_id") {
        object.insert("element_id".to_string(), Value::from(*next_element_id));
        *next_element_id += 1;
    }
}

fn is_legacy_primitive_record_type(type_name: &str) -> bool {
    matches!(
        type_name,
        "box"
            | "cylinder"
            | "sphere"
            | "plane"
            | "profile_extrusion"
            | "profile_sweep"
            | "profile_revolve"
    )
}

fn clear_scene(world: &mut World) {
    crate::plugins::dimension_line::reset_metadata_sync(world);
    crate::plugins::clipping_planes::reset_metadata_sync(world);
    crate::plugins::drafting::plugin::reset_metadata_sync(world);
    crate::plugins::drafting::draft::reset_metadata_sync(world);
    crate::plugins::drafting::primitive::reset_metadata_sync(world);
    // Flush world-owned commands before removing authored content. System-local
    // deferred buffers belong to their schedules; API replacement runs in First.
    world.flush();

    // Scene replacement explicitly removes mesh assets below. Do not let a
    // same-key occurrence in the loaded document reuse their dead handles.
    if let Some(mut cache) =
        world.get_resource_mut::<crate::plugins::modeling::occurrence::RepresentationCache>()
    {
        cache.clear();
    }

    // Edit scopes refer to the old document even when a replacement happens to
    // reuse the same stable IDs. Reopening must start at the document root.
    if let Some(mut context) =
        world.get_resource_mut::<crate::plugins::modeling::group::GroupEditContext>()
    {
        context.reset();
    }
    if let Some(mut context) =
        world.get_resource_mut::<crate::plugins::selection::OccurrenceEditContext>()
    {
        context.stack.clear();
    }
    if let Some(mut context) =
        world.get_resource_mut::<crate::plugins::face_edit::FaceEditContext>()
    {
        context.exit();
    }
    if let Some(mut selection) =
        world.get_resource_mut::<crate::capability_registry::SubobjectSelection>()
    {
        *selection = Default::default();
    }

    let mut entities_to_despawn = Vec::new();
    let mut meshes_to_remove = Vec::new();

    {
        let mut query = world.query::<(
            Entity,
            Option<&Mesh3d>,
            Option<&ElementId>,
            Has<Preview>,
            Has<crate::plugins::modeling::occurrence::GeneratedOccurrencePart>,
            Has<Selected>,
        )>();
        for (entity, mesh, element_id, is_preview, is_generated_occurrence_part, _) in
            query.iter(world)
        {
            if element_id.is_some() || is_preview || is_generated_occurrence_part {
                entities_to_despawn.push(entity);
                if let Some(mesh) = mesh {
                    meshes_to_remove.push(mesh.id());
                }
            }
        }
    }

    for mesh_id in meshes_to_remove {
        world.resource_mut::<Assets<Mesh>>().remove(mesh_id);
    }

    for entity in entities_to_despawn {
        let _ = world.despawn(entity);
    }

    // Drop the old document's parametric instances. load_project restores only
    // the new document's validated, privately pinned instances after its entities.
    if world.contains_resource::<ParametricStore>() {
        world.insert_resource(ParametricStore::default());
    }
}

fn primary_shortcut_state(world: &mut World, key: KeyCode) -> (bool, bool) {
    let keys = world.resource::<ButtonInput<KeyCode>>();
    let primary_modifier_pressed = if cfg!(target_os = "macos") {
        keys.pressed(KeyCode::SuperLeft) || keys.pressed(KeyCode::SuperRight)
    } else {
        keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight)
    };
    let shift_pressed = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);

    (
        primary_modifier_pressed && keys.just_pressed(key),
        shift_pressed,
    )
}

fn set_feedback(world: &mut World, message: String) {
    let mut status_bar_data = world.resource_mut::<StatusBarData>();
    status_bar_data.set_feedback(message, FEEDBACK_DURATION_SECONDS);
}

#[cfg(test)]
mod tests {
    mod object_lock_tests {
        include!("persistence_object_lock_tests.rs");
    }
    use super::*;
    use crate::capability_registry::ElementClassId;
    use crate::plugins::{
        bundled_definition_libraries::apply_bundled_definition_libraries,
        camera::OrbitCamera,
        definition_preview_scene::PreviewOnly,
        history::{History, PendingCommandQueue},
        layers::LayerRegistry,
        lighting::SceneLightingSettings,
        materials::{
            ensure_builtin_materials, normalize_material_textures, MaterialDef,
            TextureChannelIntent, TextureColorSpace, TextureRef, TextureRegistry,
            BUILTIN_MATERIAL_BLUE_TINT_GLAZING_80,
        },
        modeling::{
            assembly::{AssemblyFactory, SemanticAssembly},
            definition::{
                AxisRef, BindingSide, BodyExpr, ChildSlotDef, CompoundDefinition, Definition,
                DefinitionBody, DefinitionId, DefinitionKind, DefinitionLibrary,
                DefinitionLibraryId, DefinitionLibraryScope, DefinitionVisibility, Interface,
                OverridePolicy, ParamType, ParameterDef, ParameterMetadata, ParameterRef,
                ParameterSchema, SlotCount, SlotLayout, SlotMultiplicity, TransformBinding,
            },
            generic_factory::PrimitiveFactory,
            occurrence::{GeneratedOccurrencePart, OccurrenceFactory, OccurrenceIdentity},
            primitives::{BoxPrimitive, ShapeRotation},
        },
        property_edit::PropertyEditState,
        refinement::{
            AgentId, AuthoringMode, AuthoringProvenance, ClaimGrounding, ClaimPath, ClaimRecord,
            Grounding, Obligation, ObligationId, ObligationSet, ObligationStatus, RefinementState,
            RefinementStateComponent, RuleId, SemanticIntent, SemanticRole, SettingOutContract,
            SettingOutDatum, SettingOutLockedDimension, SettingOutSource,
        },
        tools::ActiveTool,
        transform::TransformState,
    };

    fn shell_world() -> World {
        let mut w = World::new();
        w.insert_resource(CapabilityRegistry::default());
        w.insert_resource(DocumentProperties::default());
        w.insert_resource(LayerRegistry::default());
        w.insert_resource(MaterialRegistry::default());
        w.insert_resource(TextureRegistry::default());
        w.replace_definitions(DefinitionSnapshot::default());
        w.insert_resource(DefinitionLibraryRegistry::default());
        w.insert_resource(NamedViewRegistry::default());
        w.insert_resource(ElementIdAllocator::default());
        w.insert_resource(OpaquePersistedEntities::default());
        w.insert_resource(History::default());
        w.insert_resource(PendingCommandQueue::default());
        w.insert_resource(DocumentState::default());
        w
    }

    fn private_passage(ref_id: &str) -> crate::plugins::knowledge_persistence::PersistedPassage {
        serde_json::from_value(serde_json::json!({"passage_ref":ref_id,"text":"Private design preference", "citation":"Owner brief", "license":"vendor_eula:private","proactive_guidance":{"title":"Private","summary":"Private","task_tags":["authoring"]}})).unwrap()
    }
    #[test]
    fn parametric_document_round_trip_pins_type_and_restores_editable_members() {
        use crate::plugins::modeling::{
            generic_factory::PrimitiveFactory, profile::ProfileExtrusion,
        };
        use crate::plugins::parametric_mcp::*;
        use crate::relational::param_expr::{Quantity, ScalarExpr, Unit};
        use crate::relational::registry::*;
        fn world() -> World {
            let mut w = shell_world();
            w.resource_mut::<CapabilityRegistry>()
                .register_factory(PrimitiveFactory::<ProfileExtrusion>::new());
            w.init_resource::<ParametricRegistry>();
            w.init_resource::<ParametricStore>();
            w.init_resource::<PropertyEditState>();
            w.init_resource::<TransformState>();
            w.init_resource::<NextState<ActiveTool>>();
            w
        }
        let mut source = world();
        let zero = || std::array::from_fn(|_| ScalarExpr::lit(Quantity::mm(0.0)));
        let created = world_create(
            &mut source,
            CreateParametricRequest {
                defaults: [("width".into(), 1000.0)].into(),
                driver_units: [("width".into(), Unit::Mm)].into(),
                representation: Some(ParametricRepresentation {
                    members: vec![ParametricMember {
                        size: [
                            ScalarExpr::param("width"),
                            ScalarExpr::lit(Quantity::mm(500.0)),
                            ScalarExpr::lit(Quantity::mm(100.0)),
                        ],
                        translate: zero(),
                        rotate_euler_deg: zero(),
                        profile_xz: vec![],
                        label: Some("fixture member".into()),
                        semantic: None,
                    }],
                }),
                ..default()
            },
        )
        .unwrap();
        let instance_id = created.snapshot.instance_id;
        let bytes = capture_project_bytes(&mut source).unwrap();
        let mut target = world();
        open_project_bytes(&mut target, &bytes).unwrap();
        assert!(
            world_list_types(&mut target).is_empty(),
            "Document bytes must not register shared types"
        );
        let snapshot =
            world_inspect(&mut target, InspectParametricRequest { instance_id }).unwrap();
        assert_eq!(snapshot.drivers["width"], 1000.0);
        assert_eq!(
            target
                .query::<&ParametricInstanceRef>()
                .iter(&target)
                .count(),
            1
        );
        let changed = world_set_driver(
            &mut target,
            SetParametricDriverRequest {
                instance_id,
                name: "width".into(),
                value: serde_json::json!(2000.0),
            },
        )
        .unwrap();
        assert_eq!(changed.element_ids.len(), 1);
        let shape = target
            .query::<&ProfileExtrusion>()
            .iter(&target)
            .next()
            .unwrap();
        assert_eq!(
            shape.profile,
            crate::plugins::modeling::profile::Profile2d::rectangle(2.0, 0.1)
        );
        let edited = capture_project_bytes(&mut target).unwrap();
        open_project_bytes(&mut source, &edited).unwrap();
        assert_eq!(
            world_inspect(&mut source, InspectParametricRequest { instance_id })
                .unwrap()
                .drivers["width"],
            2000.0
        );
        // Malformed membership is refused before replacing the current document.
        let mut malformed: Value = crate::plugins::project_codec::decode(&edited).unwrap();
        malformed["core.parametric_instances.v1"]["instances"][instance_id.to_string()]
            ["geometry"] = serde_json::json!([999999]);
        assert!(open_project_bytes(&mut source, &serde_json::to_vec(&malformed).unwrap()).is_err());
        assert_eq!(
            world_inspect(&mut source, InspectParametricRequest { instance_id })
                .unwrap()
                .drivers["width"],
            2000.0
        );
        let member = source
            .query_filtered::<Entity, With<ParametricInstanceRef>>()
            .iter(&source)
            .next()
            .unwrap();
        source.despawn(member);
        assert!(
            capture_project_bytes(&mut source).is_err(),
            "Do not write an unloadable document after unsupported member deletion"
        );
        let clean = capture_project_bytes(&mut world()).unwrap();
        open_project_bytes(&mut target, &clean).unwrap();
        assert!(target
            .resource::<ParametricStore>()
            .instances()
            .next()
            .is_none());
    }

    #[test]
    fn private_agent_skills_survive_project_open_without_shipped_trust_or_cross_project_leak() {
        use crate::plugins::agent_skills::*;
        let mut source = shell_world();
        let draft:AgentSkill=serde_json::from_value(serde_json::json!({"id":"project.skill.check","title":"Private check","summary":"Private project procedure","body_markdown":"Project assumptions only","trust_level":"project_draft"})).unwrap();
        let mut registry = AgentSkillRegistry::default();
        registry.insert_private(draft).unwrap();
        source.insert_resource(registry);
        let bytes = capture_project_bytes(&mut source).unwrap();
        let mut target = shell_world();
        target.init_resource::<PropertyEditState>();
        target.init_resource::<TransformState>();
        target.init_resource::<NextState<ActiveTool>>();
        open_project_bytes(&mut target, &bytes).unwrap();
        assert_eq!(
            target
                .resource::<AgentSkillRegistry>()
                .private_skills()
                .len(),
            1
        );
        let clean = capture_project_bytes(&mut shell_world()).unwrap();
        open_project_bytes(&mut target, &clean).unwrap();
        assert!(target
            .resource::<AgentSkillRegistry>()
            .private_skills()
            .is_empty());
        let mut forged: serde_json::Value = crate::plugins::project_codec::decode(&bytes).unwrap();
        forged["core.project_agent_skills.v1"][0]["trust_level"] = serde_json::json!("shipped");
        assert!(open_project_bytes(&mut target, &serde_json::to_vec(&forged).unwrap()).is_err());
        assert!(target
            .resource::<AgentSkillRegistry>()
            .private_skills()
            .is_empty());
    }

    #[test]
    fn private_passages_transfer_with_project_and_do_not_leak_to_next_document() {
        use crate::plugins::corpus_gap::CorpusPassageRegistry;
        let mut source = shell_world();
        let mut passages = CorpusPassageRegistry::default();
        passages
            .register_private(private_passage("private-A"))
            .unwrap();
        source.insert_resource(passages);
        let bytes = capture_project_bytes(&mut source).unwrap();
        assert!(
            String::from_utf8(crate::plugins::project_codec::to_legacy_json(&bytes).unwrap())
                .unwrap()
                .contains("private-A")
        );
        let mut target = shell_world();
        target.init_resource::<PropertyEditState>();
        target.init_resource::<TransformState>();
        target.init_resource::<NextState<ActiveTool>>();
        open_project_bytes(&mut target, &bytes).unwrap();
        assert_eq!(
            target
                .resource::<CorpusPassageRegistry>()
                .project_passages()
                .len(),
            1
        );
        assert!(target
            .resource::<CorpusPassageRegistry>()
            .globally_proactive_passages()
            .is_empty());
        let clean = capture_project_bytes(&mut shell_world()).unwrap();
        open_project_bytes(&mut target, &clean).unwrap();
        assert!(target
            .resource::<CorpusPassageRegistry>()
            .project_passages()
            .is_empty());
    }
    #[test]
    fn private_library_passages_use_normal_undo_redo_and_cannot_publish() {
        use crate::plugins::corpus_gap::CorpusPassageRegistry;
        let mut source = shell_world();
        let mut passages = CorpusPassageRegistry::default();
        passages
            .register_private(private_passage("library-private"))
            .unwrap();
        source.insert_resource(passages);
        let bytes = capture_project_bytes(&mut source).unwrap();
        let mut target = shell_world();
        install_project_library(&mut target, &bytes, "revision1").unwrap();
        assert_eq!(
            target
                .resource::<CorpusPassageRegistry>()
                .project_passages()
                .len(),
            1
        );
        target.resource_mut::<PendingCommandQueue>().queue_undo();
        crate::plugins::history::apply_pending_history_commands(&mut target);
        assert!(target
            .resource::<CorpusPassageRegistry>()
            .project_passages()
            .is_empty());
        target.resource_mut::<PendingCommandQueue>().queue_redo();
        crate::plugins::history::apply_pending_history_commands(&mut target);
        assert_eq!(
            target
                .resource::<CorpusPassageRegistry>()
                .project_passages()
                .len(),
            1
        );
    }
    #[test]
    fn delayed_shell_save_does_not_acknowledge_newer_bim_edits() {
        let mut world = shell_world();
        let old = capture_project_bytes(&mut world).unwrap();
        world.insert_resource(ProjectExtensions(
            serde_json::json!({"bim":{"estimate":1200}})
                .as_object()
                .unwrap()
                .clone(),
        ));
        world.resource_mut::<DocumentState>().dirty = true;
        assert!(!acknowledge_project_bytes(&mut world, &old).unwrap());
        assert!(world.resource::<DocumentState>().dirty);
        let current = capture_project_bytes(&mut world).unwrap();
        assert!(acknowledge_project_bytes(&mut world, &current).unwrap());
        assert!(!world.resource::<DocumentState>().dirty);
    }
    #[test]
    fn populated_library_snapshots_are_stable_across_registry_reconstruction() {
        let mut world = shell_world();
        let mut first = None;
        for _ in 0..16 {
            let mut libraries = DefinitionLibraryRegistry::default();
            for i in 0..12 {
                libraries.insert(DefinitionLibrary {
                    id: DefinitionLibraryId(format!("library-{i}")),
                    name: format!("Library {i}"),
                    scope: DefinitionLibraryScope::WorkspaceLibrary,
                    source_path: None,
                    tags: vec![],
                    definitions: Default::default(),
                    draft_status: Default::default(),
                });
            }
            world.insert_resource(libraries);
            world.resource_mut::<DocumentState>().dirty = true;
            let bytes = capture_project_bytes(&mut world).unwrap();
            assert_eq!(first.get_or_insert_with(|| bytes.clone()), &bytes);
            assert!(acknowledge_project_bytes(&mut world, &bytes).unwrap());
            assert!(!world.resource::<DocumentState>().dirty);
        }
    }
    #[test]
    fn shell_library_install_is_pinned_undoable_and_keeps_document_bim() {
        let mut world = shell_world();
        let bytes = capture_project_bytes(&mut world).unwrap();
        world.insert_resource(ProjectExtensions(
            serde_json::json!({"bim":{"estimate":1200}})
                .as_object()
                .unwrap()
                .clone(),
        ));
        let original = serde_json::to_value(world.definitions().snapshot()).unwrap();
        let id = install_project_library(&mut world, &bytes, "revision-1").unwrap();
        assert_eq!(id, "project-revision-revision-1");
        assert_eq!(
            world.resource::<DefinitionLibraryRegistry>().list().len(),
            1
        );
        assert_eq!(
            serde_json::to_value(world.definitions().snapshot()).unwrap(),
            original
        );
        assert_eq!(
            world.resource::<ProjectExtensions>().0["bim"]["estimate"],
            1200
        );
        assert_eq!(world.resource::<History>().undo_stack_len(), 1);
        world.resource_mut::<PendingCommandQueue>().queue_undo();
        crate::plugins::history::apply_pending_history_commands(&mut world);
        assert!(world
            .resource::<DefinitionLibraryRegistry>()
            .list()
            .is_empty());
        assert_eq!(
            world.resource::<ProjectExtensions>().0["bim"]["estimate"],
            1200
        );
    }

    #[test]
    fn synced_library_keeps_project_and_older_library_definition_versions_separate() {
        use crate::plugins::modeling::definition::{
            DefinitionLibrary, DefinitionLibraryId, DefinitionLibraryScope,
        };
        let mut source = shell_world();
        let definition = Definition {
            semantic_references: Default::default(),
            id: DefinitionId("same-design".into()),
            base_definition_id: None,
            name: "Current project version".into(),
            definition_kind: DefinitionKind::Solid,
            definition_version: 2,
            interface: Default::default(),
            body: Default::default(),
            material_assignment: None,
            visibility: Default::default(),
            domain_data: Default::default(),
        };
        source.insert_definition(definition.clone());
        let mut older = definition.clone();
        older.definition_version = 1;
        older.name = "Earlier library version".into();
        source
            .resource_mut::<DefinitionLibraryRegistry>()
            .insert(DefinitionLibrary {
                id: DefinitionLibraryId("source-library".into()),
                name: "Source".into(),
                scope: DefinitionLibraryScope::WorkspaceLibrary,
                source_path: None,
                tags: vec![],
                definitions: [(older.id.clone(), older)].into_iter().collect(),
                draft_status: Default::default(),
            });
        let bytes = capture_project_bytes(&mut source).unwrap();
        let mut target = shell_world();
        let id = install_project_library(&mut target, &bytes, "rev").unwrap();
        let libraries = target.resource::<DefinitionLibraryRegistry>();
        assert_eq!(
            libraries
                .get(&DefinitionLibraryId(id.clone()))
                .unwrap()
                .get(&definition.id)
                .unwrap()
                .definition_version,
            2
        );
        assert_eq!(
            libraries
                .get(&DefinitionLibraryId(format!("{id}-source-library")))
                .unwrap()
                .get(&definition.id)
                .unwrap()
                .definition_version,
            1
        );
        assert!(target.definitions().get(&definition.id).is_none());
    }

    #[test]
    fn project_replacement_clears_cache_entries_for_removed_mesh_assets() {
        use crate::plugins::modeling::definition::{GeometryParamsHash, RepresentationKind};
        use crate::plugins::modeling::occurrence::{MeshCacheKey, RepresentationCache};
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<RepresentationCache>();
        let mesh = world
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Cuboid::new(1.0, 1.0, 1.0)));
        let key = MeshCacheKey::new(
            DefinitionId("fixture.cached".into()),
            1,
            GeometryParamsHash("fixture".into()),
            RepresentationKind::PrimaryGeometry,
        );
        world
            .resource_mut::<RepresentationCache>()
            .insert(key.clone(), mesh.clone());
        world.spawn((ElementId(1), Mesh3d(mesh.clone()), key));
        clear_scene(&mut world);
        assert!(!world.resource::<Assets<Mesh>>().contains(mesh.id()));
        assert!(world.resource::<RepresentationCache>().is_empty());
    }

    #[test]
    fn clear_scene_resets_document_edit_scopes() {
        use crate::plugins::{
            face_edit::FaceEditContext, modeling::group::GroupEditContext,
            selection::OccurrenceEditContext,
        };
        let mut world = World::new();
        let entity = world.spawn(ElementId(81)).id();
        world.insert_resource(GroupEditContext {
            stack: vec![ElementId(81)],
        });
        world.insert_resource(OccurrenceEditContext {
            stack: vec![ElementId(82)],
        });
        let mut faces = FaceEditContext::default();
        faces.enter(entity, ElementId(81));
        world.insert_resource(faces);

        clear_scene(&mut world);

        assert!(world.resource::<GroupEditContext>().is_root());
        assert!(world.resource::<OccurrenceEditContext>().stack.is_empty());
        assert!(!world.resource::<FaceEditContext>().is_active());
    }

    #[test]
    fn clear_scene_resets_previous_document_parametric_instances() {
        let mut world = World::new();
        world.insert_resource(ParametricStore::default());
        let instance_id = world
            .resource_mut::<ParametricStore>()
            .instantiate("test.transient");
        world.spawn((
            ElementId(81),
            crate::plugins::parametric_mcp::ParametricInstanceRef {
                instance_id,
                member_index: 0,
                member_label: Some("stale_member".into()),
            },
        ));

        clear_scene(&mut world);

        assert!(world
            .resource::<ParametricStore>()
            .get(instance_id)
            .is_none());
        let mut refs = world.query::<&crate::plugins::parametric_mcp::ParametricInstanceRef>();
        assert_eq!(refs.iter(&world).count(), 0);
    }

    #[test]
    fn clear_scene_purges_transient_compound_occurrence_parts() {
        let mut world = World::new();
        world.insert_resource(Assets::<Mesh>::default());
        world.spawn(GeneratedOccurrencePart {
            owner: ElementId(91),
            slot_path: "frame.left".into(),
            definition_id: DefinitionId("test.frame-member".into()),
        });

        clear_scene(&mut world);

        let mut generated = world.query::<&GeneratedOccurrencePart>();
        assert_eq!(
            generated.iter(&world).count(),
            0,
            "project replacement must not retain rendered occurrence children from the previous document"
        );
    }

    #[test]
    fn recent_files_are_mru_deduplicated_and_capped_at_ten() {
        let mut recent = RecentFiles::default();
        for index in 0..12 {
            recent.record(PathBuf::from(format!("/projects/project-{index}.talos3d")));
        }
        recent.record(PathBuf::from("/projects/project-5.talos3d"));

        assert_eq!(recent.paths().len(), MAX_RECENT_FILES);
        assert_eq!(
            recent.paths().first(),
            Some(&PathBuf::from("/projects/project-5.talos3d"))
        );
        assert_eq!(
            recent
                .paths()
                .iter()
                .filter(|path| path.ends_with("project-5.talos3d"))
                .count(),
            1
        );
        assert!(!recent
            .paths()
            .contains(&PathBuf::from("/projects/project-0.talos3d")));
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn explicit_save_fences_the_in_flight_recovery_writer() {
        let temp = tempfile::tempdir().unwrap();
        let marker = temp.path().join("finished");
        let output = marker.clone();
        let mut world = World::new();
        let mut recovery = RecoveryAutosaveState::default();
        recovery.pending = Some(std::thread::spawn(move || {
            fs::write(output, b"complete").map_err(|e| e.to_string())
        }));
        world.insert_resource(recovery);
        clear_active_recovery(&mut world);
        assert_eq!(fs::read(marker).unwrap(), b"complete");
        assert!(world.resource::<RecoveryAutosaveState>().pending.is_none());
    }

    #[test]
    fn recovery_file_without_metadata_is_still_discoverable_after_a_kill() {
        let temp = tempfile::tempdir().expect("temporary recovery directory");
        let path = temp.path().join("autosave-crashed.talos3d");
        fs::write(&path, b"complete project bytes").expect("write recovery fixture");

        let record = recovery_record_from_disk(&path)
            .expect("a complete autosave remains discoverable without its metadata sidecar");
        assert_eq!(record.id, "crashed");
        assert_eq!(record.recovery_path, path);
        assert!(record.original_path.is_none());
    }

    #[test]
    fn recovering_autosave_restores_original_path_but_keeps_document_dirty() {
        let temp = tempfile::tempdir().expect("temporary recovery directory");
        let recovery_path = temp.path().join("autosave-session.talos3d");
        let original_path = temp.path().join("original.talos3d");
        let project = ProjectFile {
            extensions: Default::default(),
            foreign_sources: None,
            version: PROJECT_FILE_VERSION,
            created_by: Some(current_project_created_by()),
            next_element_id: 1,
            document_properties: Some(DocumentProperties::default()),
            layers: None,
            hidden_objects: BTreeSet::from([ElementId(42)]),
            locked_objects: BTreeSet::new(),
            materials: None,
            textures: None,
            definitions: None,
            definition_libraries: None,
            property_semantic_references: None,
            named_views: None,
            viewport_camera: None,
            lighting: Some(SceneLightingSettings::default()),
            sources: None,
            nominations: None,
            material_specs: None,
            knowledge_recipe_drafts: None,
            knowledge_assembly_pattern_drafts: None,
            corpus_gaps: None,
            entities: Vec::new(),
        };
        atomic_write_local(
            &recovery_path,
            &serde_json::to_vec_pretty(&project).expect("serialize recovery project"),
        )
        .expect("write recovery project");
        let record = RecoveryFile {
            id: "session".to_string(),
            recovery_path: recovery_path.clone(),
            original_path: Some(original_path.clone()),
            display_name: "original.talos3d".to_string(),
            saved_at_unix_ms: 123,
        };
        atomic_write_local(
            &recovery_metadata_path(&recovery_path),
            &serde_json::to_vec_pretty(&record).expect("serialize recovery metadata"),
        )
        .expect("write recovery metadata");

        let mut world = World::new();
        world.insert_resource(CapabilityRegistry::default());
        world.insert_resource(Assets::<Mesh>::default());
        world.insert_resource(MaterialRegistry::default());
        world.insert_resource(TextureRegistry::default());
        world.replace_definitions(DefinitionSnapshot::default());
        world.insert_resource(DefinitionLibraryRegistry::default());
        world.insert_resource(NamedViewRegistry::default());
        world.insert_resource(ElementIdAllocator::default());
        world.insert_resource(OpaquePersistedEntities::default());
        world.insert_resource(History::default());
        world.insert_resource(PendingCommandQueue::default());
        world.insert_resource(PropertyEditState::default());
        world.insert_resource(TransformState::default());
        world.insert_resource(State::new(ActiveTool::Select));
        world.insert_resource(NextState::<ActiveTool>::default());
        world.insert_resource(DocumentState::default());
        world.insert_resource(RecoveryAutosaveState::default());

        recover_project_from_path(&mut world, recovery_path).expect("recovery project should load");

        assert!(world
            .resource::<ObjectVisibility>()
            .hidden
            .contains(&ElementId(42)));
        let document = world.resource::<DocumentState>();
        assert_eq!(document.current_path, Some(original_path));
        assert!(
            document.dirty,
            "recovered work must require an explicit save"
        );
        assert_eq!(
            world.resource::<RecoveryAutosaveState>().recovery_id,
            "session"
        );
    }

    #[test]
    fn build_project_file_omits_bundled_definition_libraries() {
        let mut world = World::new();
        world.insert_resource(CapabilityRegistry::default());
        world.insert_resource(DocumentProperties::default());
        world.insert_resource(LayerRegistry::default());
        world.insert_resource(ObjectVisibility::default());
        world.insert_resource(DocumentVisibility::default());
        world.insert_resource(MaterialRegistry::default());
        world.insert_resource(TextureRegistry::default());
        world.replace_definitions(DefinitionSnapshot::default());
        world.insert_resource(NamedViewRegistry::default());
        world.insert_resource(ElementIdAllocator::default());
        world.insert_resource(OpaquePersistedEntities::default());

        let mut libraries = DefinitionLibraryRegistry::default();
        apply_bundled_definition_libraries(&mut libraries)
            .expect("bundled definition libraries should load");
        libraries.insert(DefinitionLibrary {
            id: DefinitionLibraryId("test.document-library".to_string()),
            name: "Document Library".to_string(),
            scope: DefinitionLibraryScope::DocumentLocal,
            source_path: None,
            tags: vec!["test".to_string()],
            definitions: default(),
            draft_status: crate::plugins::modeling::definition::DefinitionDraftStatus::default(),
        });
        libraries.insert(DefinitionLibrary {
            id: DefinitionLibraryId("test.dynamic-library".into()),
            name: "Shared test fixture".into(),
            scope: DefinitionLibraryScope::SharedRelease,
            source_path: None,
            tags: vec![],
            definitions: default(),
            draft_status: default(),
        });
        world.insert_resource(libraries);

        let project = build_project_file(&mut world).expect("project should serialize");
        let libraries = project
            .definition_libraries
            .expect("document-scoped library should be persisted");
        assert_eq!(libraries.list().len(), 1);
        assert_eq!(
            libraries.list()[0].id,
            DefinitionLibraryId("test.document-library".to_string())
        );
    }

    #[test]
    fn project_load_reseeds_capability_bundled_definition_libraries() {
        use std::sync::Arc;

        use crate::plugins::bundled_definition_libraries::BundledDefinitionLibraryProviderRegistry;

        let bundled_id = DefinitionLibraryId("test.architecture-products".to_string());
        let mut providers = BundledDefinitionLibraryProviderRegistry::default();
        providers.register(
            "test.architecture",
            Arc::new(|| {
                Ok(vec![DefinitionLibrary {
                    id: DefinitionLibraryId("test.architecture-products".to_string()),
                    name: "Architecture Products".to_string(),
                    scope: DefinitionLibraryScope::Bundled,
                    source_path: None,
                    tags: vec!["window".to_string()],
                    definitions: default(),
                    draft_status: default(),
                }])
            }),
        );

        let mut world = World::new();
        world.insert_resource(CapabilityRegistry::default());
        world.insert_resource(MaterialRegistry::default());
        world.insert_resource(TextureRegistry::default());
        world.replace_definitions(DefinitionSnapshot::default());
        world.insert_resource(DefinitionLibraryRegistry::default());
        world.insert_resource(NamedViewRegistry::default());
        world.insert_resource(ElementIdAllocator::default());
        world.insert_resource(OpaquePersistedEntities::default());
        world.insert_resource(History::default());
        world.insert_resource(PendingCommandQueue::default());
        world.insert_resource(PropertyEditState::default());
        world.insert_resource(TransformState::default());
        world.insert_resource(State::new(ActiveTool::Select));
        world.insert_resource(NextState::<ActiveTool>::default());
        world.insert_resource(providers);

        load_project(
            &mut world,
            ProjectFile {
                extensions: Default::default(),
                foreign_sources: None,
                version: PROJECT_FILE_VERSION,
                created_by: Some(current_project_created_by()),
                next_element_id: 1,
                document_properties: Some(DocumentProperties::default()),
                layers: None,
                hidden_objects: BTreeSet::new(),
                locked_objects: BTreeSet::new(),
                materials: None,
                textures: None,
                definitions: None,
                definition_libraries: None,
                property_semantic_references: None,
                named_views: None,
                viewport_camera: None,
                lighting: Some(SceneLightingSettings::default()),
                sources: None,
                nominations: None,
                material_specs: None,
                knowledge_recipe_drafts: None,
                knowledge_assembly_pattern_drafts: None,
                corpus_gaps: None,
                entities: Vec::new(),
            },
        )
        .expect("project should load");

        assert!(
            world
                .resource::<DefinitionLibraryRegistry>()
                .get(&bundled_id)
                .is_some(),
            "loading a project must not erase capability-bundled product knowledge"
        );
    }

    #[test]
    fn build_project_file_excludes_preview_only_entities() {
        let mut world = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(OccurrenceFactory);
        world.insert_resource(registry);
        world.insert_resource(DocumentProperties::default());
        world.insert_resource(LayerRegistry::default());
        world.insert_resource(ObjectVisibility::default());
        world.insert_resource(DocumentVisibility::default());
        world.insert_resource(MaterialRegistry::default());
        world.insert_resource(TextureRegistry::default());
        world.replace_definitions(DefinitionSnapshot::default());
        world.insert_resource(DefinitionLibraryRegistry::default());
        world.insert_resource(NamedViewRegistry::default());
        world.insert_resource(ElementIdAllocator::default());
        world.insert_resource(OpaquePersistedEntities::default());

        let definition_id = DefinitionId("test.definition".to_string());
        world.spawn((
            ElementId(1),
            OccurrenceIdentity::new(definition_id.clone(), 1),
            Transform::default(),
            Name::new("Authored occurrence"),
        ));
        world.spawn((
            ElementId(2),
            OccurrenceIdentity::new(definition_id, 1),
            Transform::default(),
            Name::new("Preview occurrence"),
            PreviewOnly,
        ));

        let project = build_project_file(&mut world).expect("project should serialize");

        assert_eq!(project.entities.len(), 1);
        assert_eq!(project.entities[0].type_name, "occurrence");
        assert_eq!(
            project.entities[0]
                .data
                .get("element_id")
                .and_then(Value::as_u64),
            Some(1)
        );
    }

    #[test]
    fn collection_slot_definition_round_trips_through_project_version_two() {
        let definition_id = DefinitionId("test.collection.parent".to_string());
        let child_definition_id = DefinitionId("test.collection.child".to_string());
        let definition = Definition {
            semantic_references: Default::default(),
            id: definition_id.clone(),
            base_definition_id: None,
            name: "Collection Parent".to_string(),
            definition_kind: DefinitionKind::Solid,
            definition_version: 1,
            interface: Interface::default(),
            body: DefinitionBody::new(
                Vec::new(),
                Vec::new(),
                Some(CompoundDefinition {
                    child_slots: vec![
                        ChildSlotDef {
                            slot_id: "muntin".to_string(),
                            role: "muntin".to_string(),
                            definition_id: child_definition_id.clone(),
                            parameter_bindings: Vec::new(),
                            transform_binding: TransformBinding::default(),
                            suppression_expr: None,
                            multiplicity: SlotMultiplicity::Collection {
                                count: SlotCount::Fixed(5),
                                layout: SlotLayout::Linear {
                                    axis: AxisRef("x".to_string()),
                                    spacing: BodyExpr::from(
                                        crate::plugins::modeling::definition::ExprNode::Literal {
                                            value: serde_json::json!(0.2),
                                        },
                                    ),
                                    origin: TransformBinding::default(),
                                },
                            },
                        },
                        ChildSlotDef {
                            slot_id: "pane".to_string(),
                            role: "pane".to_string(),
                            definition_id: child_definition_id.clone(),
                            parameter_bindings: Vec::new(),
                            transform_binding: TransformBinding::default(),
                            suppression_expr: None,
                            multiplicity: SlotMultiplicity::Collection {
                                count: SlotCount::Fixed(6),
                                layout: SlotLayout::Grid {
                                    axis_u: AxisRef("x".to_string()),
                                    count_u: BodyExpr::from(
                                        crate::plugins::modeling::definition::ExprNode::Literal {
                                            value: serde_json::json!(3),
                                        },
                                    ),
                                    spacing_u: BodyExpr::from(
                                        crate::plugins::modeling::definition::ExprNode::Literal {
                                            value: serde_json::json!(0.3),
                                        },
                                    ),
                                    axis_v: AxisRef("z".to_string()),
                                    count_v: BodyExpr::from(
                                        crate::plugins::modeling::definition::ExprNode::Literal {
                                            value: serde_json::json!(2),
                                        },
                                    ),
                                    spacing_v: BodyExpr::from(
                                        crate::plugins::modeling::definition::ExprNode::Literal {
                                            value: serde_json::json!(0.4),
                                        },
                                    ),
                                    origin: TransformBinding::default(),
                                },
                            },
                        },
                        ChildSlotDef {
                            slot_id: "truss".to_string(),
                            role: "truss".to_string(),
                            definition_id: child_definition_id.clone(),
                            parameter_bindings: Vec::new(),
                            transform_binding: TransformBinding::default(),
                            suppression_expr: None,
                            multiplicity: SlotMultiplicity::Collection {
                                count: SlotCount::Fixed(2),
                                layout: SlotLayout::BySpacingFromHost {
                                    host_param: ParameterRef {
                                        side: BindingSide::Host,
                                        name: "truss_spacing_mm".to_string(),
                                    },
                                    axis: AxisRef("z".to_string()),
                                },
                            },
                        },
                        ChildSlotDef {
                            slot_id: "lite".to_string(),
                            role: "lite".to_string(),
                            definition_id: child_definition_id,
                            parameter_bindings: Vec::new(),
                            transform_binding: TransformBinding::default(),
                            suppression_expr: None,
                            multiplicity: SlotMultiplicity::Collection {
                                count: SlotCount::Fixed(6),
                                layout: SlotLayout::LitePattern {
                                    pattern: BodyExpr::from(
                                        crate::plugins::modeling::definition::ExprNode::Literal {
                                            value: serde_json::json!("3x2"),
                                        },
                                    ),
                                },
                            },
                        },
                    ],
                    ..Default::default()
                }),
            ),
            visibility: DefinitionVisibility::PublicRoot,
            material_assignment: None,
            domain_data: Value::Null,
        };

        let mut source = World::new();
        source.insert_resource(CapabilityRegistry::default());
        source.insert_resource(DocumentProperties::default());
        source.insert_resource(LayerRegistry::default());
        source.insert_resource(MaterialRegistry::default());
        source.insert_resource(TextureRegistry::default());
        let mut definitions = DefinitionSnapshot::default();
        definitions.insert(definition);
        source.replace_definitions(definitions);
        source.insert_resource(DefinitionLibraryRegistry::default());
        source.insert_resource(NamedViewRegistry::default());
        source.insert_resource(ElementIdAllocator::default());
        source.insert_resource(OpaquePersistedEntities::default());

        let project = build_project_file(&mut source).expect("project should serialize");
        assert_eq!(
            project.version, PROJECT_FILE_VERSION,
            "new project files use the current project format version"
        );
        assert_eq!(
            project
                .created_by
                .as_ref()
                .map(|tag| tag.format_tag.as_str()),
            Some(PROJECT_FORMAT_TAG),
            "new project files carry a producer/format tag"
        );
        let json = serde_json::to_string(&project).expect("project should serialize to JSON");
        assert!(
            json.contains("\"multiplicity\""),
            "collection-slot multiplicity is persisted explicitly"
        );
        let project: ProjectFile =
            serde_json::from_str(&json).expect("project should deserialize from JSON");

        let mut target = World::new();
        target.insert_resource(CapabilityRegistry::default());
        target.insert_resource(MaterialRegistry::default());
        target.replace_definitions(DefinitionSnapshot::default());
        target.insert_resource(DefinitionLibraryRegistry::default());
        target.insert_resource(NamedViewRegistry::default());
        target.insert_resource(ElementIdAllocator::default());
        target.insert_resource(OpaquePersistedEntities::default());
        target.insert_resource(History::default());
        target.insert_resource(PendingCommandQueue::default());
        target.insert_resource(PropertyEditState::default());
        target.insert_resource(TransformState::default());
        target.insert_resource(State::new(ActiveTool::Select));
        target.insert_resource(NextState::<ActiveTool>::default());

        load_project(&mut target, project).expect("project should load");

        let restored = target
            .definitions()
            .get(&definition_id)
            .expect("definition survives project load");
        let compound = restored
            .body
            .compound
            .as_ref()
            .expect("compound definition survives project load");
        assert_eq!(compound.child_slots.len(), 4);
        let slot = compound
            .child_slots
            .iter()
            .find(|slot| slot.slot_id == "muntin")
            .expect("linear slot survives project load");
        match &slot.multiplicity {
            SlotMultiplicity::Collection { count, layout } => {
                assert!(matches!(count, SlotCount::Fixed(5)));
                match layout {
                    SlotLayout::Linear { axis, spacing, .. } => {
                        assert_eq!(axis.0, "x");
                        match spacing {
                            BodyExpr::Scalar {
                                expr:
                                    crate::relational::param_expr::ScalarExpr::ContextualLit { value },
                            } => assert_eq!(*value, 0.2),
                            other => panic!("expected literal spacing after load, got {other:?}"),
                        }
                    }
                    other => panic!("expected linear layout after load, got {other:?}"),
                }
            }
            other => panic!("expected collection multiplicity after load, got {other:?}"),
        }
        let pane_slot = compound
            .child_slots
            .iter()
            .find(|slot| slot.slot_id == "pane")
            .expect("grid slot survives project load");
        assert!(matches!(
            &pane_slot.multiplicity,
            SlotMultiplicity::Collection {
                count: SlotCount::Fixed(6),
                layout: SlotLayout::Grid { .. }
            }
        ));
        let truss_slot = compound
            .child_slots
            .iter()
            .find(|slot| slot.slot_id == "truss")
            .expect("by-spacing slot survives project load");
        match &truss_slot.multiplicity {
            SlotMultiplicity::Collection {
                count: SlotCount::Fixed(2),
                layout: SlotLayout::BySpacingFromHost { host_param, axis },
            } => {
                assert_eq!(host_param.side, BindingSide::Host);
                assert_eq!(host_param.name, "truss_spacing_mm");
                assert_eq!(axis.0, "z");
            }
            other => panic!("expected by-spacing collection after load, got {other:?}"),
        }
        let lite_slot = compound
            .child_slots
            .iter()
            .find(|slot| slot.slot_id == "lite")
            .expect("lite-pattern slot survives project load");
        assert!(matches!(
            &lite_slot.multiplicity,
            SlotMultiplicity::Collection {
                count: SlotCount::Fixed(6),
                layout: SlotLayout::LitePattern { .. }
            }
        ));
    }

    #[test]
    fn legacy_param_types_round_trip_through_project_file_after_hosting_extension() {
        let definition_id = DefinitionId("test.legacy.params".to_string());
        let definition = Definition {
            semantic_references: Default::default(),
            id: definition_id.clone(),
            base_definition_id: None,
            name: "Legacy Parameter Definition".to_string(),
            definition_kind: DefinitionKind::Solid,
            definition_version: 1,
            interface: Interface {
                refinement: None,
                parameters: ParameterSchema(vec![
                    ParameterDef {
                        name: "width".to_string(),
                        param_type: ParamType::Numeric,
                        default_value: serde_json::json!(1.2),
                        override_policy: OverridePolicy::Overridable,
                        geometry_affecting: true,
                        metadata: ParameterMetadata::default(),
                    },
                    ParameterDef {
                        name: "operable".to_string(),
                        param_type: ParamType::Boolean,
                        default_value: serde_json::json!(true),
                        override_policy: OverridePolicy::Overridable,
                        geometry_affecting: false,
                        metadata: ParameterMetadata::default(),
                    },
                    ParameterDef {
                        name: "finish".to_string(),
                        param_type: ParamType::StringVal,
                        default_value: serde_json::json!("painted"),
                        override_policy: OverridePolicy::Overridable,
                        geometry_affecting: false,
                        metadata: ParameterMetadata::default(),
                    },
                    ParameterDef {
                        name: "handing".to_string(),
                        param_type: ParamType::Enum(vec!["left".into(), "right".into()]),
                        default_value: serde_json::json!("left"),
                        override_policy: OverridePolicy::Overridable,
                        geometry_affecting: true,
                        metadata: ParameterMetadata::default(),
                    },
                ]),
                ..Default::default()
            },
            body: DefinitionBody::default(),
            visibility: DefinitionVisibility::PublicRoot,
            material_assignment: None,
            domain_data: Value::Null,
        };

        let mut source = World::new();
        source.insert_resource(CapabilityRegistry::default());
        source.insert_resource(DocumentProperties::default());
        source.insert_resource(LayerRegistry::default());
        source.insert_resource(MaterialRegistry::default());
        source.insert_resource(TextureRegistry::default());
        let mut definitions = DefinitionSnapshot::default();
        definitions.insert(definition);
        source.replace_definitions(definitions);
        source.insert_resource(DefinitionLibraryRegistry::default());
        source.insert_resource(NamedViewRegistry::default());
        source.insert_resource(ElementIdAllocator::default());
        source.insert_resource(OpaquePersistedEntities::default());

        let project = build_project_file(&mut source).expect("project should serialize");
        let json = serde_json::to_string(&project).expect("project should serialize to JSON");
        assert!(json.contains("\"param_type\":\"Numeric\""));
        assert!(json.contains("\"param_type\":\"Boolean\""));
        assert!(json.contains("\"param_type\":\"StringVal\""));
        assert!(json.contains("\"Enum\""));
        let project: ProjectFile =
            serde_json::from_str(&json).expect("legacy param-type project should deserialize");

        let mut target = World::new();
        target.insert_resource(CapabilityRegistry::default());
        target.insert_resource(MaterialRegistry::default());
        target.replace_definitions(DefinitionSnapshot::default());
        target.insert_resource(DefinitionLibraryRegistry::default());
        target.insert_resource(NamedViewRegistry::default());
        target.insert_resource(ElementIdAllocator::default());
        target.insert_resource(OpaquePersistedEntities::default());
        target.insert_resource(History::default());
        target.insert_resource(PendingCommandQueue::default());
        target.insert_resource(PropertyEditState::default());
        target.insert_resource(TransformState::default());
        target.insert_resource(State::new(ActiveTool::Select));
        target.insert_resource(NextState::<ActiveTool>::default());

        load_project(&mut target, project).expect("project should load");

        let restored = target
            .definitions()
            .get(&definition_id)
            .expect("definition survives project load");
        let params = &restored.interface.parameters.0;
        assert_eq!(params.len(), 4);
        assert_eq!(params[0].param_type, ParamType::Numeric);
        assert_eq!(params[1].param_type, ParamType::Boolean);
        assert_eq!(params[2].param_type, ParamType::StringVal);
        assert_eq!(
            params[3].param_type,
            ParamType::Enum(vec!["left".into(), "right".into()])
        );
    }

    #[test]
    fn project_version_one_is_rejected_after_opening_feature_format_bump() {
        let mut world = World::new();
        world.insert_resource(CapabilityRegistry::default());
        world.insert_resource(MaterialRegistry::default());
        world.replace_definitions(DefinitionSnapshot::default());
        world.insert_resource(DefinitionLibraryRegistry::default());
        world.insert_resource(NamedViewRegistry::default());
        world.insert_resource(ElementIdAllocator::default());
        world.insert_resource(OpaquePersistedEntities::default());
        world.insert_resource(History::default());
        world.insert_resource(PendingCommandQueue::default());
        world.insert_resource(PropertyEditState::default());
        world.insert_resource(TransformState::default());
        world.insert_resource(State::new(ActiveTool::Select));
        world.insert_resource(NextState::<ActiveTool>::default());

        let error = load_project(
            &mut world,
            ProjectFile {
                extensions: Default::default(),
                foreign_sources: None,
                version: 1,
                created_by: None,
                next_element_id: 1,
                document_properties: Some(DocumentProperties::default()),
                layers: None,
                hidden_objects: BTreeSet::new(),
                locked_objects: BTreeSet::new(),
                materials: None,
                textures: None,
                definitions: None,
                definition_libraries: None,
                property_semantic_references: None,
                named_views: None,
                viewport_camera: None,
                lighting: Some(SceneLightingSettings::default()),
                sources: None,
                nominations: None,
                material_specs: None,
                knowledge_recipe_drafts: None,
                knowledge_assembly_pattern_drafts: None,
                corpus_gaps: None,
                entities: Vec::new(),
            },
        )
        .expect_err("version 1 projects should be rejected after the format break");

        assert!(error.contains("Unsupported project version 1"));
    }

    #[test]
    fn current_project_version_requires_created_by_format_tag() {
        let mut world = World::new();

        let error = load_project(
            &mut world,
            ProjectFile {
                extensions: Default::default(),
                foreign_sources: None,
                version: PROJECT_FILE_VERSION,
                created_by: None,
                next_element_id: 1,
                document_properties: None,
                layers: None,
                hidden_objects: BTreeSet::new(),
                locked_objects: BTreeSet::new(),
                materials: None,
                textures: None,
                definitions: None,
                definition_libraries: None,
                property_semantic_references: None,
                named_views: None,
                viewport_camera: None,
                lighting: None,
                sources: None,
                nominations: None,
                material_specs: None,
                knowledge_recipe_drafts: None,
                knowledge_assembly_pattern_drafts: None,
                corpus_gaps: None,
                entities: Vec::new(),
            },
        )
        .expect_err("current project files must declare their producer format");

        assert!(error.contains("missing the created_by project format tag"));
    }

    #[test]
    fn current_project_version_rejects_unexpected_created_by_format_tag() {
        let mut world = World::new();

        let error = load_project(
            &mut world,
            ProjectFile {
                extensions: Default::default(),
                foreign_sources: None,
                version: PROJECT_FILE_VERSION,
                created_by: Some(ProjectCreatedBy {
                    format_tag: "pre-adr049".to_string(),
                    ..current_project_created_by()
                }),
                next_element_id: 1,
                document_properties: None,
                layers: None,
                hidden_objects: BTreeSet::new(),
                locked_objects: BTreeSet::new(),
                materials: None,
                textures: None,
                definitions: None,
                definition_libraries: None,
                property_semantic_references: None,
                named_views: None,
                viewport_camera: None,
                lighting: None,
                sources: None,
                nominations: None,
                material_specs: None,
                knowledge_recipe_drafts: None,
                knowledge_assembly_pattern_drafts: None,
                corpus_gaps: None,
                entities: Vec::new(),
            },
        )
        .expect_err("current project files must use the expected producer format tag");

        assert!(error.contains("Unsupported project format tag 'pre-adr049'"));
    }

    #[test]
    fn unknown_entity_records_round_trip_as_opaque_records() {
        let mut target = World::new();
        target.insert_resource(CapabilityRegistry::default());
        target.insert_resource(ElementIdAllocator::default());
        target.insert_resource(History::default());
        target.insert_resource(PendingCommandQueue::default());
        target.insert_resource(PropertyEditState::default());
        target.insert_resource(TransformState::default());
        target.insert_resource(State::new(ActiveTool::Select));
        target.insert_resource(NextState::<ActiveTool>::default());

        let unknown_record = PersistedEntityRecord {
            type_name: "future.semantic_entity".to_string(),
            data: serde_json::json!({
                "element_id": 42,
                "future_field": {
                    "semantic_intent": "preserve-me",
                    "confidence": 0.87
                }
            }),
            semantic: None,
        };
        let project = ProjectFile {
            extensions: Default::default(),
            foreign_sources: None,
            version: PROJECT_FILE_VERSION,
            created_by: Some(current_project_created_by()),
            next_element_id: 43,
            document_properties: Some(DocumentProperties::default()),
            layers: None,
            hidden_objects: BTreeSet::new(),
            locked_objects: BTreeSet::new(),
            materials: None,
            textures: None,
            definitions: None,
            definition_libraries: None,
            property_semantic_references: None,
            named_views: None,
            viewport_camera: None,
            lighting: Some(SceneLightingSettings::default()),
            sources: None,
            nominations: None,
            material_specs: None,
            knowledge_recipe_drafts: None,
            knowledge_assembly_pattern_drafts: None,
            corpus_gaps: None,
            entities: vec![unknown_record.clone()],
        };

        load_project(&mut target, project).expect("project with future entity should load");

        let opaque = target.resource::<OpaquePersistedEntities>();
        assert_eq!(opaque.0, vec![unknown_record.clone()]);

        let saved = build_project_file(&mut target).expect("project should reserialize");
        assert!(
            saved.entities.contains(&unknown_record),
            "unknown future entity data must be preserved for save/load portability"
        );

        // The shell snapshot contract remains object JSON, while native saves
        // use the compact envelope. Both must restore the same opaque content.
        let legacy = capture_project_bytes(&mut target).unwrap();
        assert_eq!(legacy[0], b'{');
        let native = capture_project_file_bytes(&mut target).unwrap();
        assert_eq!(native[0], b'[');
        let legacy_value: Value = serde_json::from_slice(&legacy).unwrap();
        let native_value: Value = crate::plugins::project_codec::decode(&native).unwrap();
        assert_eq!(legacy_value, native_value);
        target.init_resource::<DocumentState>();
        open_project_bytes(&mut target, &native).unwrap();
        assert_eq!(
            target.resource::<OpaquePersistedEntities>().0,
            vec![unknown_record]
        );
        assert_eq!(capture_project_bytes(&mut target).unwrap(), legacy);

        let before = capture_project_bytes(&mut target).unwrap();
        assert!(open_project_bytes(&mut target, &native[..native.len() / 2]).is_err());
        assert_eq!(capture_project_bytes(&mut target).unwrap(), before);
    }

    #[test]
    fn load_project_frames_camera_to_restored_model_bounds() {
        let mut target = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
        target.insert_resource(registry);
        target.insert_resource(ElementIdAllocator::default());
        target.insert_resource(History::default());
        target.insert_resource(PendingCommandQueue::default());
        target.insert_resource(PropertyEditState::default());
        target.insert_resource(TransformState::default());
        target.insert_resource(State::new(ActiveTool::Select));
        target.insert_resource(NextState::<ActiveTool>::default());
        target.spawn((
            Camera::default(),
            Projection::Perspective(PerspectiveProjection::default()),
            Transform::default(),
            OrbitCamera::default(),
        ));

        let model_center = Vec3::new(20.0, 5.0, -7.0);
        let project = ProjectFile {
            extensions: Default::default(),
            foreign_sources: None,
            version: PROJECT_FILE_VERSION,
            created_by: Some(current_project_created_by()),
            next_element_id: 43,
            document_properties: Some(DocumentProperties::default()),
            layers: None,
            hidden_objects: BTreeSet::new(),
            locked_objects: BTreeSet::new(),
            materials: None,
            textures: None,
            definitions: None,
            definition_libraries: None,
            property_semantic_references: None,
            named_views: None,
            viewport_camera: None,
            lighting: Some(SceneLightingSettings::default()),
            sources: None,
            nominations: None,
            material_specs: None,
            knowledge_recipe_drafts: None,
            knowledge_assembly_pattern_drafts: None,
            corpus_gaps: None,
            entities: vec![PersistedEntityRecord {
                type_name: "box".to_string(),
                data: serde_json::json!({
                    "element_id": 42,
                    "centre": model_center,
                    "half_extents": [10.0, 20.0, 30.0],
                    "rotation": ShapeRotation::default(),
                }),
                semantic: None,
            }],
        };

        load_project(&mut target, project).expect("project should load");

        let orbit = target
            .query::<&OrbitCamera>()
            .iter(&target)
            .next()
            .expect("camera should remain in the world");
        assert!(
            orbit.focus.distance(model_center) < 0.001,
            "loaded file contents should be centered in the viewport"
        );
        assert!(
            orbit.radius > OrbitCamera::default().radius,
            "loaded file extents should drive the framing zoom"
        );
    }

    #[test]
    fn project_material_specs_round_trip_through_project_file() {
        let mut source = World::new();
        source.insert_resource(CapabilityRegistry::default());
        source.insert_resource(DocumentProperties::default());
        source.insert_resource(LayerRegistry::default());
        source.insert_resource(MaterialRegistry::default());
        source.insert_resource(TextureRegistry::default());
        source.replace_definitions(DefinitionSnapshot::default());
        source.insert_resource(DefinitionLibraryRegistry::default());
        source.insert_resource(NamedViewRegistry::default());
        source.insert_resource(ElementIdAllocator::default());
        source.insert_resource(OpaquePersistedEntities::default());

        let mut specs = MaterialSpecRegistry::default();
        for idx in 0..5 {
            specs.insert(MaterialSpec::draft(
                MaterialSpec::asset_id_for(format!("project_spec_{idx}")),
                crate::curation::MaterialSpecBody {
                    display_name: format!("Project Material Spec {idx}"),
                    classification: vec!["test.project".into()],
                    density_kg_m3: Some(400.0 + idx as f32),
                    notes: Some("PP-083 persistence regression fixture".into()),
                    ..Default::default()
                },
                crate::plugins::refinement::AgentId("codex".into()),
                Some("project material spec round-trip".into()),
            ));
        }
        let expected_specs = specs.project_scope_specs();
        source.insert_resource(specs);

        let project = build_project_file(&mut source).expect("project should serialize");
        let persisted_specs = project
            .material_specs
            .as_ref()
            .expect("project-scope material specs should persist");
        assert_eq!(persisted_specs.len(), 5);

        let json = serde_json::to_string(&project).expect("project should serialize to JSON");
        let project: ProjectFile =
            serde_json::from_str(&json).expect("project should deserialize from JSON");

        let mut target = World::new();
        target.insert_resource(CapabilityRegistry::default());
        target.insert_resource(ElementIdAllocator::default());
        target.insert_resource(History::default());
        target.insert_resource(PendingCommandQueue::default());
        target.insert_resource(PropertyEditState::default());
        target.insert_resource(TransformState::default());
        target.insert_resource(State::new(ActiveTool::Select));
        target.insert_resource(NextState::<ActiveTool>::default());

        load_project(&mut target, project).expect("project should load");

        let reloaded = target.resource::<MaterialSpecRegistry>();
        assert_eq!(reloaded.project_scope_specs().len(), 5);
        for spec in expected_specs {
            assert_eq!(reloaded.get(&spec.meta.id), Some(&spec));
        }
    }

    /// The camera the user set before saving must be the camera after reopening,
    /// not an automatic re-frame of the model.
    #[test]
    fn saved_viewport_camera_is_restored_instead_of_reframing_on_open() {
        let custom = OrbitCamera {
            focus: Vec3::new(3.0, 2.0, 1.0),
            radius: 7.7,
            yaw: 1.1,
            pitch: 0.4,
            ..OrbitCamera::default()
        };
        let mut source = World::new();
        source.insert_resource(CapabilityRegistry::default());
        source.insert_resource(DocumentProperties::default());
        source.insert_resource(LayerRegistry::default());
        source.insert_resource(MaterialRegistry::default());
        source.insert_resource(TextureRegistry::default());
        source.replace_definitions(DefinitionSnapshot::default());
        source.insert_resource(DefinitionLibraryRegistry::default());
        source.insert_resource(NamedViewRegistry::default());
        source.insert_resource(ElementIdAllocator::default());
        source.insert_resource(OpaquePersistedEntities::default());
        source.spawn((
            Camera::default(),
            Projection::Perspective(PerspectiveProjection::default()),
            Transform::default(),
            custom.clone(),
        ));
        let project = build_project_file(&mut source).expect("project should serialize");
        let json = serde_json::to_string(&project).expect("serialize");
        let project: ProjectFile = serde_json::from_str(&json).expect("deserialize");

        let mut target = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
        target.insert_resource(registry);
        target.insert_resource(ElementIdAllocator::default());
        target.insert_resource(History::default());
        target.insert_resource(PendingCommandQueue::default());
        target.insert_resource(PropertyEditState::default());
        target.insert_resource(TransformState::default());
        target.insert_resource(State::new(ActiveTool::Select));
        target.insert_resource(NextState::<ActiveTool>::default());
        target.spawn((
            Camera::default(),
            Projection::Perspective(PerspectiveProjection::default()),
            Transform::default(),
            OrbitCamera::default(),
        ));

        load_project(&mut target, project).expect("project should load");
        restore_or_frame_camera_on_document_open(&mut target);

        let orbit = target
            .query::<&OrbitCamera>()
            .iter(&target)
            .next()
            .expect("camera")
            .clone();
        assert_eq!(orbit.focus, custom.focus);
        assert_eq!(orbit.radius, custom.radius);
        assert_eq!(orbit.yaw, custom.yaw);
        assert_eq!(orbit.pitch, custom.pitch);
    }

    #[test]
    fn load_project_restores_definition_occurrences_as_editable_roots() {
        let definition_id = DefinitionId("test.window.definition".to_string());
        let definition = Definition {
            semantic_references: Default::default(),
            id: definition_id.clone(),
            base_definition_id: None,
            name: "Test Window".to_string(),
            definition_kind: DefinitionKind::Solid,
            definition_version: 1,
            interface: Interface {
                refinement: None,
                parameters: ParameterSchema(vec![ParameterDef {
                    name: "overall_width".to_string(),
                    param_type: ParamType::Numeric,
                    default_value: serde_json::json!(1.2),
                    override_policy: OverridePolicy::Overridable,
                    geometry_affecting: true,
                    metadata: ParameterMetadata::default(),
                }]),
                void_declaration: None,
                host_capabilities: Vec::new(),
                hosted_requirements: Vec::new(),
                external_context_requirements: Vec::new(),
            },
            body: crate::plugins::modeling::definition::DefinitionBody::default(),
            material_assignment: None,
            visibility: DefinitionVisibility::PublicRoot,
            domain_data: Value::Null,
        };

        let mut source = World::new();
        let mut source_factories = CapabilityRegistry::default();
        source_factories.register_factory(OccurrenceFactory);
        source.insert_resource(source_factories);
        source.insert_resource(DocumentProperties::default());
        source.insert_resource(LayerRegistry::default());
        source.insert_resource(MaterialRegistry::default());
        source.insert_resource(TextureRegistry::default());
        let mut source_definitions = DefinitionSnapshot::default();
        source_definitions.insert(definition);
        source.replace_definitions(source_definitions);
        source.insert_resource(DefinitionLibraryRegistry::default());
        source.insert_resource(NamedViewRegistry::default());
        source.insert_resource(ElementIdAllocator::default());
        source.insert_resource(OpaquePersistedEntities::default());

        let mut identity = OccurrenceIdentity::new(definition_id.clone(), 1);
        identity
            .overrides
            .set("overall_width".to_string(), serde_json::json!(1.68));
        source.spawn((
            ElementId(42),
            identity,
            Transform::from_xyz(2.0, 0.0, 0.0),
            Name::new("Saved reusable window"),
        ));

        let project = build_project_file(&mut source).expect("project should serialize");
        assert!(project.entities.iter().any(|record| {
            record.type_name == "occurrence"
                && record.data.get("element_id").and_then(Value::as_u64) == Some(42)
        }));

        let mut target = World::new();
        let mut target_factories = CapabilityRegistry::default();
        target_factories.register_factory(OccurrenceFactory);
        target.insert_resource(target_factories);
        target.insert_resource(bevy::prelude::Assets::<bevy::prelude::Mesh>::default());
        target.insert_resource(MaterialRegistry::default());
        target.replace_definitions(DefinitionSnapshot::default());
        target.insert_resource(DefinitionLibraryRegistry::default());
        target.insert_resource(NamedViewRegistry::default());
        target.insert_resource(ElementIdAllocator::default());
        target.insert_resource(OpaquePersistedEntities::default());
        target.insert_resource(History::default());
        target.insert_resource(PendingCommandQueue::default());
        target.insert_resource(PropertyEditState::default());
        target.insert_resource(TransformState::default());
        target.insert_resource(State::new(ActiveTool::Select));
        target.insert_resource(NextState::<ActiveTool>::default());

        load_project(&mut target, project).expect("project should load");

        let mut query = target.query::<(&ElementId, &OccurrenceIdentity, &Name, &Transform)>();
        let restored = query
            .iter(&target)
            .find(|(element_id, _, _, _)| **element_id == ElementId(42))
            .expect("saved occurrence root should be restored");
        assert_eq!(restored.1.definition_id, definition_id);
        assert_eq!(
            restored
                .1
                .overrides
                .get("overall_width")
                .and_then(Value::as_f64),
            Some(1.68)
        );
        assert_eq!(restored.2.as_str(), "Saved reusable window");
        assert_eq!(restored.3.translation, Vec3::new(2.0, 0.0, 0.0));
    }

    #[test]
    fn level_datums_and_memberships_round_trip_through_project() {
        use crate::plugins::modeling::level_datum::{
            LevelDatumFactory, LevelDatumSnapshot, LevelIndex, LevelMembershipFactory,
            LevelMembershipSnapshot, LEVEL_DATUM_TYPE, LEVEL_MEMBERSHIP_TYPE,
        };
        fn world_with_factories() -> World {
            let mut world = World::new();
            let mut factories = CapabilityRegistry::default();
            factories.register_factory(LevelDatumFactory);
            factories.register_factory(LevelMembershipFactory);
            world.insert_resource(factories);
            world.insert_resource(DocumentProperties::default());
            world.insert_resource(LayerRegistry::default());
            world.insert_resource(MaterialRegistry::default());
            world.insert_resource(TextureRegistry::default());
            world.replace_definitions(DefinitionSnapshot::default());
            world.insert_resource(DefinitionLibraryRegistry::default());
            world.insert_resource(NamedViewRegistry::default());
            world.insert_resource(ElementIdAllocator::default());
            world.insert_resource(OpaquePersistedEntities::default());
            world
        }
        let mut source = world_with_factories();
        let datum = serde_json::json!({
            "element_id": 5,
            "datum": {"label": "Deck", "kind": "deck", "elevation": 2.5, "ordering": 3,
                "cut_offset": 1.1, "extent": {"min": [0.0, 0.0], "max": [8.0, 4.0]}}
        });
        let membership = serde_json::json!({
            "element_id": 6,
            "membership": {"member": 42, "datum": 5, "scope": "spanning",
                "provenance": "authored_override", "role": "enclosure",
                "derivation": {"analysis": "level_elevation_bounds.v1", "member_base": 0.0,
                    "member_top": 5.0, "datum_elevation": 2.5, "tolerance": 0.05}}
        });
        for (type_name, data) in [
            (LEVEL_DATUM_TYPE, &datum),
            (LEVEL_MEMBERSHIP_TYPE, &membership),
        ] {
            source
                .resource::<CapabilityRegistry>()
                .factory_for(type_name)
                .unwrap()
                .from_persisted_json(data)
                .unwrap()
                .apply_to(&mut source);
        }
        let project = build_project_file(&mut source).expect("project should serialize");
        assert_eq!(project.entities.len(), 2);

        let mut target = world_with_factories();
        target.insert_resource(bevy::prelude::Assets::<bevy::prelude::Mesh>::default());
        target.insert_resource(History::default());
        target.insert_resource(PendingCommandQueue::default());
        target.insert_resource(PropertyEditState::default());
        target.insert_resource(TransformState::default());
        target.insert_resource(State::new(ActiveTool::Select));
        target.insert_resource(NextState::<ActiveTool>::default());
        let encoded = serde_json::to_vec(&project).unwrap();
        load_project(&mut target, serde_json::from_slice(&encoded).unwrap())
            .expect("project should load");

        let (a, b) = (
            LevelIndex::from_world(&source),
            LevelIndex::from_world(&target),
        );
        assert_eq!(a.datums, b.datums);
        assert_eq!(a.memberships, b.memberships);
        assert_eq!(b.datums.len(), 1);
        let again = build_project_file(&mut target).unwrap();
        assert_eq!(
            serde_json::to_value(&again.entities).unwrap(),
            serde_json::to_value(&project.entities).unwrap()
        );
        let _ = (
            LevelDatumSnapshot::from as fn(_) -> _,
            LevelMembershipSnapshot::from as fn(_) -> _,
        );
    }

    #[test]
    fn semantic_assembly_refinement_sidecars_round_trip_through_project() {
        let mut source = World::new();
        let mut source_factories = CapabilityRegistry::default();
        source_factories.register_factory(AssemblyFactory);
        source.insert_resource(source_factories);
        source.insert_resource(DocumentProperties::default());
        source.insert_resource(LayerRegistry::default());
        source.insert_resource(MaterialRegistry::default());
        source.insert_resource(TextureRegistry::default());
        source.replace_definitions(DefinitionSnapshot::default());
        source.insert_resource(DefinitionLibraryRegistry::default());
        source.insert_resource(NamedViewRegistry::default());
        source.insert_resource(ElementIdAllocator::default());
        source.insert_resource(OpaquePersistedEntities::default());

        let obligations = ObligationSet {
            entries: vec![
                Obligation {
                    id: ObligationId("primary_structure_resolved".into()),
                    role: SemanticRole("primary_structure".into()),
                    required_by_state: RefinementState::Constructible,
                    status: ObligationStatus::SatisfiedBy(77),
                },
                Obligation {
                    id: ObligationId("energy_model_pending".into()),
                    role: SemanticRole("energy_performance".into()),
                    required_by_state: RefinementState::Detailed,
                    status: ObligationStatus::Deferred("awaiting envelope spec".into()),
                },
            ],
        };
        let mut claim_grounding = ClaimGrounding::default();
        claim_grounding.claims.insert(
            ClaimPath("gross_floor_area_m2".into()),
            ClaimRecord {
                grounding: Grounding::ExplicitRule(RuleId("pp185_area_fixture".into())),
                set_at: 1_779_715_200,
                set_by: Some(AgentId("codex".into())),
            },
        );
        let authoring_provenance = AuthoringProvenance {
            mode: AuthoringMode::Freeform,
            rationale: Some("PP-185 persistence fixture".into()),
            knowledge_revision: None,
        };

        // Like capability-owned geometry snapshots, AssemblySnapshot has no
        // layer field. Core must preserve this independently of its payload.
        let assignment = LayerAssignment::new("Hidden components");
        source
            .resource_mut::<LayerRegistry>()
            .ensure_layer(&assignment.layer);
        source
            .resource_mut::<LayerRegistry>()
            .layers
            .get_mut(&assignment.layer)
            .unwrap()
            .visible = false;
        source.spawn((
            ElementId(77),
            assignment.clone(),
            SemanticAssembly {
                assembly_type: "house".to_string(),
                label: "Fabrication ready house".to_string(),
                members: Vec::new(),
                parameters: serde_json::json!({ "gross_floor_area_m2": 90.0 }),
                metadata: serde_json::json!({ "scenario": "refinement-stage-persistence" }),
            },
            RefinementStateComponent {
                state: RefinementState::FabricationReady,
            },
            obligations.clone(),
            claim_grounding.clone(),
            authoring_provenance.clone(),
        ));

        let project = build_project_file(&mut source).expect("project should serialize");
        let assembly_record = project
            .entities
            .iter()
            .find(|record| record.type_name == "semantic_assembly")
            .expect("semantic assembly should persist");
        assert_eq!(
            assembly_record
                .semantic
                .as_ref()
                .unwrap()
                .layer_assignment
                .as_ref(),
            Some(&assignment)
        );
        assert!(assembly_record.data["Assembly"].get("layer").is_none());
        assert_eq!(
            assembly_record.data["Assembly"]["refinement_state"].as_str(),
            Some("FabricationReady")
        );
        assert!(
            assembly_record.data["Assembly"]
                .get("obligations")
                .is_some(),
            "obligations should persist with the semantic assembly snapshot"
        );
        assert!(
            assembly_record.data["Assembly"]
                .get("claim_grounding")
                .is_some(),
            "claim grounding should persist with the semantic assembly snapshot"
        );
        assert!(
            assembly_record.data["Assembly"]
                .get("authoring_provenance")
                .is_some(),
            "authoring provenance should persist with the semantic assembly snapshot"
        );

        let mut target = World::new();
        let mut target_factories = CapabilityRegistry::default();
        target_factories.register_factory(AssemblyFactory);
        target.insert_resource(target_factories);
        target.insert_resource(bevy::prelude::Assets::<bevy::prelude::Mesh>::default());
        target.insert_resource(MaterialRegistry::default());
        target.replace_definitions(DefinitionSnapshot::default());
        target.insert_resource(DefinitionLibraryRegistry::default());
        target.insert_resource(NamedViewRegistry::default());
        target.insert_resource(ElementIdAllocator::default());
        target.insert_resource(OpaquePersistedEntities::default());
        target.insert_resource(History::default());
        target.insert_resource(PendingCommandQueue::default());
        target.insert_resource(PropertyEditState::default());
        target.insert_resource(TransformState::default());
        target.insert_resource(State::new(ActiveTool::Select));
        target.insert_resource(NextState::<ActiveTool>::default());

        let encoded = serde_json::to_vec(&project).unwrap();
        load_project(&mut target, serde_json::from_slice(&encoded).unwrap())
            .expect("project should load");

        let entity = entity_for_element_id(&target, ElementId(77)).unwrap();
        assert_eq!(target.get::<LayerAssignment>(entity), Some(&assignment));
        assert!(!target
            .resource::<LayerRegistry>()
            .is_visible(&assignment.layer));
        // An ordinary snapshot property edit and its inverse must keep the
        // restored membership even though neither geometry snapshot owns it.
        let before = target
            .resource::<CapabilityRegistry>()
            .capture_snapshot(&target.entity(entity), &target)
            .unwrap();
        let after = before
            .set_property_json("label", &serde_json::json!("Edited component"))
            .unwrap();
        after.apply_with_previous(&mut target, Some(&before));
        assert_eq!(target.get::<LayerAssignment>(entity), Some(&assignment));
        before.apply_with_previous(&mut target, Some(&after));
        assert_eq!(target.get::<LayerAssignment>(entity), Some(&assignment));
        let recaptured = build_project_file(&mut target).unwrap();
        let record = recaptured
            .entities
            .iter()
            .find(|record| record.type_name == "semantic_assembly")
            .unwrap();
        assert_eq!(
            record.semantic.as_ref().unwrap().layer_assignment.as_ref(),
            Some(&assignment)
        );

        let mut query = target.query::<(
            &ElementId,
            &RefinementStateComponent,
            &ObligationSet,
            &ClaimGrounding,
            &AuthoringProvenance,
        )>();
        let restored = query
            .iter(&target)
            .find(|(element_id, _, _, _, _)| **element_id == ElementId(77))
            .expect("assembly refinement sidecars should reload");
        assert_eq!(restored.1.state, RefinementState::FabricationReady);
        assert_eq!(restored.2, &obligations);
        assert_eq!(restored.3, &claim_grounding);
        assert_eq!(restored.4, &authoring_provenance);
    }

    #[test]
    fn group_obligations_grounding_and_relation_branch_survive_real_json_reload() {
        use crate::plugins::modeling::{
            assembly::RelationFactory,
            group::{GroupFactory, GroupMembers},
        };
        use crate::plugins::refinement::{create_refinement_relation_pair, query_refined_into};
        fn world() -> World {
            let mut world = World::new();
            let mut registry = CapabilityRegistry::default();
            registry.register_factory(GroupFactory);
            registry.register_factory(AssemblyFactory);
            registry.register_factory(RelationFactory);
            world.insert_resource(registry);
            world.init_resource::<DocumentProperties>();
            world.init_resource::<LayerRegistry>();
            world.init_resource::<MaterialRegistry>();
            world.init_resource::<TextureRegistry>();
            world.init_definitions();
            world.init_resource::<DefinitionLibraryRegistry>();
            world.init_resource::<NamedViewRegistry>();
            world.init_resource::<ElementIdAllocator>();
            world.init_resource::<OpaquePersistedEntities>();
            world.init_resource::<Assets<Mesh>>();
            world.init_resource::<History>();
            world.init_resource::<PendingCommandQueue>();
            world.init_resource::<PropertyEditState>();
            world.init_resource::<TransformState>();
            world.insert_resource(State::new(ActiveTool::Select));
            world.init_resource::<NextState<ActiveTool>>();
            world
        }
        let mut source = world();
        let obligations = ObligationSet {
            entries: vec![Obligation {
                id: ObligationId("resolved_member".into()),
                role: SemanticRole("part".into()),
                required_by_state: RefinementState::Schematic,
                status: ObligationStatus::SatisfiedBy(2),
            }],
        };
        let grounding = ClaimGrounding {
            claims: std::collections::HashMap::from([(
                ClaimPath("dimension".into()),
                ClaimRecord {
                    grounding: Grounding::ExplicitRule(RuleId("fixture_rule".into())),
                    set_at: 1,
                    set_by: None,
                },
            )]),
        };
        let intent = SemanticIntent {
            parameters: serde_json::json!({
                "dimension":0.14499999582767487_f64, "cut_length":1.2899999618530273_f64,
            }),
            ..Default::default()
        };
        source.spawn((
            ElementId(1),
            GroupMembers {
                name: "Coarse group".into(),
                member_ids: vec![],
                frame: Default::default(),
                linked_model: None,
            },
            obligations.clone(),
            grounding.clone(),
            intent.clone(),
        ));
        source.spawn((
            ElementId(2),
            SemanticAssembly {
                assembly_type: "fixture".into(),
                label: "Resolved part".into(),
                members: vec![],
                parameters: Value::Null,
                metadata: Value::Null,
            },
        ));
        source.resource_mut::<ElementIdAllocator>().set_next(3);
        let pair = create_refinement_relation_pair(
            &mut source,
            ElementId(1),
            ElementId(2),
            RefinementState::Conceptual,
            RefinementState::Schematic,
        );
        let relation = entity_for_element_id(&source, pair.0).unwrap();
        let branch = source.get::<RefinementBranch>(relation).unwrap().clone();
        let project = build_project_file(&mut source).unwrap();
        let encoded = serde_json::to_string(&project).unwrap();
        // Exercise the actual byte parser, not Value-to-Value deserialization.
        let mut decoded: ProjectFile = serde_json::from_str(&encoded).unwrap();
        // A stale saved watermark must not let the next edit overwrite a group
        // or relation. Exercise the actual load path, including sidecars.
        decoded.next_element_id = 1;
        let mut target = world();
        load_project(&mut target, decoded).unwrap();
        assert!(target.resource::<ElementIdAllocator>().next_id().0 > pair.1 .0);
        let root = entity_for_element_id(&target, ElementId(1)).unwrap();
        assert_eq!(target.get::<ObligationSet>(root), Some(&obligations));
        assert_eq!(target.get::<ClaimGrounding>(root), Some(&grounding));
        assert_eq!(target.get::<SemanticIntent>(root), Some(&intent));
        for id in [pair.0, pair.1] {
            assert_eq!(
                target.get::<RefinementBranch>(entity_for_element_id(&target, id).unwrap()),
                Some(&branch)
            );
        }
        assert_eq!(
            query_refined_into(&target, ElementId(1)),
            vec![ElementId(2)]
        );
    }

    #[test]
    fn primitive_semantic_sidecars_round_trip_through_project() {
        let mut source = World::new();
        let mut source_factories = CapabilityRegistry::default();
        source_factories.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
        source.insert_resource(source_factories);
        source.insert_resource(DocumentProperties::default());
        source.insert_resource(LayerRegistry::default());
        source.insert_resource(MaterialRegistry::default());
        source.insert_resource(TextureRegistry::default());
        source.replace_definitions(DefinitionSnapshot::default());
        source.insert_resource(DefinitionLibraryRegistry::default());
        source.insert_resource(NamedViewRegistry::default());
        source.insert_resource(ElementIdAllocator::default());
        source.insert_resource(OpaquePersistedEntities::default());

        let element_class = ElementClassAssignment {
            element_class: ElementClassId("roof_system".into()),
            active_recipe: None,
        };
        let refinement_state = RefinementStateComponent {
            state: RefinementState::Schematic,
        };
        let semantic_intent = SemanticIntent {
            parameters: serde_json::json!({ "pitch_deg": 38.0 }),
            ..Default::default()
        };
        let authoring_provenance = AuthoringProvenance {
            mode: AuthoringMode::Freeform,
            rationale: Some("semantic primitive persistence fixture".into()),
            knowledge_revision: None,
        };
        let setting_out_contract = SettingOutContract {
            revision: 2,
            datum: SettingOutDatum::ExteriorFace,
            locked_dimensions: [SettingOutLockedDimension::ExteriorEnvelope]
                .into_iter()
                .collect(),
            reserved_negative_offset_mm: 398.0,
            reserved_positive_offset_mm: 0.0,
            source: SettingOutSource::Prior,
            confidence: 0.95,
            tolerance_mm: 1.0,
            source_ref: Some("traguiden.se.wall-table-2.195.v1".into()),
        };

        use crate::plugins::modeling::quantity_set::{QuantitySet, QuantityValue};
        let quantities = QuantitySet {
            length_m: Some(QuantityValue::from_parameter(6.0, "length_m")),
            ..Default::default()
        };
        let extension = serde_json::json!({"cost":{"SEK":1280,"vat":true},"future_plugin":[1,2]});
        source.insert_resource(ProjectExtensions(
            serde_json::json!({"bim":{"material_only":true,"future_field":42}})
                .as_object()
                .unwrap()
                .clone(),
        ));
        let exchange_identities =
            crate::plugins::modeling::exchange_identity::ExchangeIdentityMap::with(
                crate::plugins::modeling::exchange_identity::ExchangeSystem::Ifc,
                crate::plugins::modeling::exchange_identity::ExchangeId::new(
                    "0Lh3Y2nzz3wuRfV4z4xRGn",
                ),
            );
        source.spawn((
            quantities.clone(),
            exchange_identities.clone(),
            SemanticExtensions(extension.as_object().unwrap().clone()),
            ElementId(42),
            BoxPrimitive {
                centre: Vec3::ZERO,
                half_extents: Vec3::splat(0.01),
            },
            ShapeRotation::default(),
            element_class.clone(),
            refinement_state.clone(),
            semantic_intent.clone(),
            authoring_provenance.clone(),
            setting_out_contract.clone(),
        ));

        let project = build_project_file(&mut source).expect("project should serialize");
        let box_record = project
            .entities
            .iter()
            .find(|record| record.type_name == "box")
            .expect("box should persist");
        assert!(
            box_record.semantic.is_some(),
            "primitive semantic sidecars must persist with the geometry snapshot"
        );

        let mut target = World::new();
        let mut target_factories = CapabilityRegistry::default();
        target_factories.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
        target.insert_resource(target_factories);
        target.insert_resource(bevy::prelude::Assets::<bevy::prelude::Mesh>::default());
        target.insert_resource(MaterialRegistry::default());
        target.replace_definitions(DefinitionSnapshot::default());
        target.insert_resource(DefinitionLibraryRegistry::default());
        target.insert_resource(NamedViewRegistry::default());
        target.insert_resource(ElementIdAllocator::default());
        target.insert_resource(OpaquePersistedEntities::default());
        target.insert_resource(History::default());
        target.insert_resource(PendingCommandQueue::default());
        target.insert_resource(PropertyEditState::default());
        target.insert_resource(TransformState::default());
        target.insert_resource(State::new(ActiveTool::Select));
        target.insert_resource(NextState::<ActiveTool>::default());

        // Exercise the actual wire serialization, not only a Rust struct move.
        let encoded = serde_json::to_vec(&project).unwrap();
        load_project(&mut target, serde_json::from_slice(&encoded).unwrap())
            .expect("project should load");
        let entity = entity_for_element_id(&mut target, ElementId(42)).unwrap();
        assert_eq!(target.get::<QuantitySet>(entity), Some(&quantities));
        assert_eq!(
            target.get::<crate::plugins::modeling::exchange_identity::ExchangeIdentityMap>(entity),
            Some(&exchange_identities),
            "exchange identities must survive save and reload"
        );
        assert_eq!(
            &target.get::<SemanticExtensions>(entity).unwrap().0,
            extension.as_object().unwrap()
        );
        assert_eq!(
            target.resource::<ProjectExtensions>().0["bim"]["future_field"],
            42
        );
        let reserialized = serde_json::to_value(build_project_file(&mut target).unwrap()).unwrap();
        assert_eq!(reserialized["bim"]["material_only"], true);

        let mut query = target.query::<(
            &ElementId,
            &ElementClassAssignment,
            &RefinementStateComponent,
            &SemanticIntent,
            &AuthoringProvenance,
            &SettingOutContract,
        )>();
        let restored = query
            .iter(&target)
            .find(|(element_id, _, _, _, _, _)| **element_id == ElementId(42))
            .expect("primitive semantic sidecars should reload");
        assert_eq!(restored.1, &element_class);
        assert_eq!(restored.2, &refinement_state);
        assert_eq!(restored.3, &semantic_intent);
        assert_eq!(restored.4, &authoring_provenance);
        assert_eq!(restored.5, &setting_out_contract);
    }

    #[test]
    fn build_project_file_omits_bundled_materials() {
        let mut world = World::new();
        world.insert_resource(CapabilityRegistry::default());
        world.insert_resource(DocumentProperties::default());
        world.insert_resource(LayerRegistry::default());
        world.insert_resource(ObjectVisibility::default());
        world.insert_resource(DocumentVisibility::default());
        let mut materials = MaterialRegistry::default();
        ensure_builtin_materials(&mut materials);
        materials.create("Project Material");
        world.insert_resource(materials);
        world.insert_resource(TextureRegistry::default());
        world.replace_definitions(DefinitionSnapshot::default());
        world.insert_resource(DefinitionLibraryRegistry::default());
        world.insert_resource(NamedViewRegistry::default());
        world.insert_resource(ElementIdAllocator::default());
        world.insert_resource(OpaquePersistedEntities::default());

        let project = build_project_file(&mut world).expect("project should serialize");
        let materials = project.materials.expect("project material should persist");
        assert_eq!(materials.count(), 1);
        assert!(materials
            .get(BUILTIN_MATERIAL_BLUE_TINT_GLAZING_80)
            .is_none());
        assert_eq!(
            materials
                .all()
                .next()
                .expect("one project material should remain")
                .name,
            "Project Material"
        );
    }

    #[test]
    fn build_project_file_keeps_unused_project_texture_assets() {
        let mut world = World::new();
        world.insert_resource(CapabilityRegistry::default());
        world.insert_resource(DocumentProperties::default());
        world.insert_resource(LayerRegistry::default());
        world.insert_resource(ObjectVisibility::default());
        world.insert_resource(DocumentVisibility::default());

        let mut materials = MaterialRegistry::default();
        let mut textures = TextureRegistry::default();
        let mut material = MaterialDef::new("Project Material");
        material.base_color_texture = Some(TextureRef::Embedded {
            data: "referenced-bytes".to_string(),
            mime: "image/png".to_string(),
        });
        normalize_material_textures(&mut material, &mut textures);
        let referenced_texture_id = match material.base_color_texture.as_ref() {
            Some(TextureRef::TextureAsset { id }) => id.clone(),
            other => panic!("expected normalized texture asset, got {other:?}"),
        };
        let unreferenced_texture_id = textures.intern_embedded(
            "unreferenced-bytes".to_string(),
            "image/png".to_string(),
            TextureColorSpace::Srgb,
            TextureChannelIntent::BaseColor,
        );
        materials.upsert(material);
        world.insert_resource(materials);
        world.insert_resource(textures);
        world.replace_definitions(DefinitionSnapshot::default());
        world.insert_resource(DefinitionLibraryRegistry::default());
        world.insert_resource(NamedViewRegistry::default());
        world.insert_resource(ElementIdAllocator::default());
        world.insert_resource(OpaquePersistedEntities::default());

        let project = build_project_file(&mut world).expect("project should serialize");
        let textures = project
            .textures
            .expect("referenced textures should persist");
        assert!(textures.get(&referenced_texture_id).is_some());
        assert!(textures.get(&unreferenced_texture_id).is_some());
    }

    #[test]
    fn serialize_entity_records_as_project_persists_referenced_materials_and_textures() {
        let mut world = World::new();
        let mut materials = MaterialRegistry::default();
        let mut textures = TextureRegistry::default();

        let mut wall_material = MaterialDef::new("Linked Wall");
        wall_material.id = "mat-linked-wall".to_string();
        wall_material.base_color = [0.8, 0.1, 0.05, 1.0];
        wall_material.base_color_texture = Some(TextureRef::Embedded {
            data: "referenced-bytes".to_string(),
            mime: "image/png".to_string(),
        });
        normalize_material_textures(&mut wall_material, &mut textures);
        let referenced_texture_id = match wall_material.base_color_texture.as_ref() {
            Some(TextureRef::TextureAsset { id }) => id.clone(),
            other => panic!("expected normalized texture asset, got {other:?}"),
        };
        let unreferenced_texture_id = textures.intern_embedded(
            "unreferenced-bytes".to_string(),
            "image/png".to_string(),
            TextureColorSpace::Srgb,
            TextureChannelIntent::BaseColor,
        );

        let mut unused_material = MaterialDef::new("Unused");
        unused_material.id = "mat-unused".to_string();
        materials.upsert(wall_material);
        materials.upsert(unused_material);
        world.insert_resource(materials);
        world.insert_resource(textures);

        let entities = vec![PersistedEntityRecord {
            type_name: "box".to_string(),
            data: serde_json::json!({
                "element_id": 1,
                "material_assignment": {
                    "type": "single",
                    "render": "material_def.v1/mat-linked-wall"
                }
            }),
            semantic: None,
        }];

        let bytes =
            serialize_entity_records_as_project(&world, 2, entities).expect("linked project saves");
        let project: ProjectFile = crate::plugins::project_codec::decode(&bytes)
            .expect("linked project should deserialize");
        let saved_materials = project
            .materials
            .expect("referenced project material should persist");
        assert!(saved_materials.get("mat-linked-wall").is_some());
        assert!(saved_materials.get("mat-unused").is_none());

        let saved_textures = project
            .textures
            .expect("referenced material texture should persist");
        assert!(saved_textures.get(&referenced_texture_id).is_some());
        assert!(saved_textures.get(&unreferenced_texture_id).is_none());
    }

    #[test]
    fn serialize_entity_records_as_project_prunes_unreferenced_layers() {
        let mut world = World::new();
        let mut layers = LayerRegistry::default();
        layers.ensure_layer("HOJDKURVA");
        layers.ensure_layer("VAG_KANT");
        layers.ensure_layer("House");
        world.insert_resource(layers);

        let default_only = vec![PersistedEntityRecord {
            type_name: "box".to_string(),
            data: serde_json::json!({
                "element_id": 1,
                "layer": "Default"
            }),
            semantic: None,
        }];
        let bytes = serialize_entity_records_as_project(&world, 2, default_only)
            .expect("linked project saves");
        let project: ProjectFile = crate::plugins::project_codec::decode(&bytes)
            .expect("linked project should deserialize");
        assert!(
            project.layers.is_none(),
            "default-only linked projects should not carry site layer metadata"
        );

        let house_layer = vec![PersistedEntityRecord {
            type_name: "box".to_string(),
            data: serde_json::json!({
                "element_id": 1,
                "layer": "House"
            }),
            semantic: None,
        }];
        let bytes = serialize_entity_records_as_project(&world, 2, house_layer)
            .expect("linked project saves");
        let project: ProjectFile = crate::plugins::project_codec::decode(&bytes)
            .expect("linked project should deserialize");
        let saved_layers = project
            .layers
            .expect("referenced non-default layer should persist");
        assert!(saved_layers.layers.contains_key("Default"));
        assert!(saved_layers.layers.contains_key("House"));
        assert!(!saved_layers.layers.contains_key("HOJDKURVA"));
        assert!(!saved_layers.layers.contains_key("VAG_KANT"));
    }

    #[test]
    fn drawing_metadata_survives_immediate_capture_and_repeated_same_document_open() {
        use crate::plugins::clipping_planes::{ClipPlaneNode, SECTION_VIEW_METADATA_KEY};
        use crate::plugins::dimension_line::{DimensionLineNode, DIMENSION_ANNOTATIONS_KEY};
        use crate::plugins::drafting::{
            DimensionAnnotationNode, DimensionKind, DraftLine, DraftNode, DraftPrimitiveGeometry,
            DraftPrimitiveNode, DRAFTING_ANNOTATIONS_KEY, DRAFTS_METADATA_KEY,
            DRAFT_PRIMITIVES_METADATA_KEY,
        };
        use crate::plugins::units::DisplayUnit;

        let mut world = shell_world();
        world.init_resource::<PropertyEditState>();
        world.init_resource::<TransformState>();
        world.init_resource::<NextState<ActiveTool>>();
        let dimension = DimensionLineNode {
            start: Vec3::new(2.5, 0.0, -3.0),
            end: Vec3::new(-2.5, 0.0, -3.0),
            line_point: Vec3::new(0.0, 0.0, -3.65),
            extension: 0.24,
            visible: true,
            label: Some("Overall width".into()),
            display_unit: Some(DisplayUnit::Millimetres),
            precision: Some(0),
        };
        let annotation = DimensionAnnotationNode {
            kind: DimensionKind::Aligned,
            a: Vec3::ZERO,
            b: Vec3::new(2.0, 0.0, 1.0),
            offset: Vec3::new(0.0, 0.0, -0.4),
            style_name: "architectural_metric".into(),
            text_override: Some("Diagonal".into()),
            visible: true,
        };
        let section = ClipPlaneNode::at_y(1.2);
        let primitive = DraftPrimitiveNode {
            geometry: DraftPrimitiveGeometry::Line(DraftLine {
                a: Vec2::ZERO,
                b: Vec2::X,
            }),
            layer: "Default".into(),
            style_name: "architectural_metric".into(),
            visible: true,
        };
        let mut draft = DraftNode::new("Plan");
        draft.members = vec![ElementId(657), ElementId(658), ElementId(660)];
        world.spawn((ElementId(657), dimension.clone()));
        world.spawn((ElementId(658), annotation.clone()));
        world.spawn((ElementId(659), section.clone()));
        world.spawn((ElementId(660), primitive.clone()));
        world.spawn((ElementId(661), draft.clone()));
        world.resource_mut::<ElementIdAllocator>().set_next(662);

        // No Update runs between command application, capture and open.
        let bytes = capture_project_bytes(&mut world).unwrap();
        let captured: ProjectFile = crate::plugins::project_codec::decode(&bytes).unwrap();
        let expected = captured.document_properties.unwrap().domain_defaults;
        for key in [
            DIMENSION_ANNOTATIONS_KEY,
            DRAFTING_ANNOTATIONS_KEY,
            SECTION_VIEW_METADATA_KEY,
            DRAFTS_METADATA_KEY,
            DRAFT_PRIMITIVES_METADATA_KEY,
        ] {
            assert!(expected.contains_key(key), "capture must flush {key}");
        }
        for _ in 0..2 {
            open_project_bytes(&mut world, &bytes).unwrap();
            let entity = |id| entity_for_element_id(&world, ElementId(id)).unwrap();
            assert_eq!(
                world.get::<DimensionLineNode>(entity(657)),
                Some(&dimension)
            );
            assert_eq!(
                world.get::<DimensionAnnotationNode>(entity(658)),
                Some(&annotation)
            );
            assert_eq!(world.get::<ClipPlaneNode>(entity(659)), Some(&section));
            assert_eq!(
                world.get::<DraftPrimitiveNode>(entity(660)),
                Some(&primitive)
            );
            assert_eq!(world.get::<DraftNode>(entity(661)), Some(&draft));
            // The normal Update sync also must not remove restored objects.
            sync_drawing_metadata(&mut world);
            let recaptured: ProjectFile =
                crate::plugins::project_codec::decode(&capture_project_bytes(&mut world).unwrap())
                    .unwrap();
            assert_eq!(
                recaptured.document_properties.unwrap().domain_defaults,
                expected
            );
            assert_eq!(recaptured.next_element_id, 662);
        }

        // A fresh node after document replacement must not be mistaken for a
        // stale cached annotation and deleted by the next capture.
        clear_scene(&mut world);
        world.insert_resource(DocumentProperties::default());
        world.spawn((ElementId(700), dimension.clone()));
        let fresh: ProjectFile =
            crate::plugins::project_codec::decode(&capture_project_bytes(&mut world).unwrap())
                .unwrap();
        let metadata = fresh.document_properties.unwrap().domain_defaults;
        assert_eq!(metadata[DIMENSION_ANNOTATIONS_KEY][0]["element_id"], 700);
        assert!(!metadata.contains_key(SECTION_VIEW_METADATA_KEY));
    }

    #[test]
    fn load_project_promotes_legacy_drawing_metadata_entities() {
        let mut world = World::new();
        world.insert_resource(CapabilityRegistry::default());
        world.insert_resource(bevy::prelude::Assets::<bevy::prelude::Mesh>::default());
        world.insert_resource(MaterialRegistry::default());
        world.replace_definitions(DefinitionSnapshot::default());
        world.insert_resource(DefinitionLibraryRegistry::default());
        world.insert_resource(NamedViewRegistry::default());
        world.insert_resource(ElementIdAllocator::default());
        world.insert_resource(OpaquePersistedEntities::default());
        world.insert_resource(History::default());
        world.insert_resource(PendingCommandQueue::default());
        world.insert_resource(PropertyEditState::default());
        world.insert_resource(TransformState::default());
        world.insert_resource(State::new(ActiveTool::Select));
        world.insert_resource(NextState::<ActiveTool>::default());

        let project = ProjectFile {
            extensions: Default::default(),
            foreign_sources: None,
            version: PROJECT_FILE_VERSION,
            created_by: Some(current_project_created_by()),
            next_element_id: 100,
            document_properties: Some(DocumentProperties::default()),
            layers: None,
            hidden_objects: BTreeSet::new(),
            locked_objects: BTreeSet::new(),
            materials: None,
            textures: None,
            definitions: None,
            definition_libraries: None,
            property_semantic_references: None,
            named_views: None,
            viewport_camera: None,
            lighting: Some(SceneLightingSettings::default()),
            sources: None,
            nominations: None,
            material_specs: None,
            knowledge_recipe_drafts: None,
            knowledge_assembly_pattern_drafts: None,
            corpus_gaps: None,
            entities: vec![
                PersistedEntityRecord {
                    type_name: "dimension_line".to_string(),
                    data: serde_json::json!({
                        "start": [0.0, 0.0, 0.0],
                        "end": [2.0, 0.0, 0.0],
                        "line_point": [1.0, 0.0, -0.5],
                        "visible": true
                    }),
                    semantic: None,
                },
                PersistedEntityRecord {
                    type_name: "clip_plane".to_string(),
                    data: serde_json::json!({
                        "name": "Section",
                        "origin": [0.0, 2.0, 0.0],
                        "normal": [0.0, 1.0, 0.0],
                        "active": true
                    }),
                    semantic: None,
                },
            ],
        };

        load_project(&mut world, project).expect("project should load");

        let doc_props = world.resource::<DocumentProperties>();
        assert!(doc_props
            .domain_defaults
            .contains_key(crate::plugins::dimension_line::DIMENSION_ANNOTATIONS_KEY));
        assert!(doc_props
            .domain_defaults
            .contains_key(crate::plugins::clipping_planes::SECTION_VIEW_METADATA_KEY));
    }

    /// PP-A2DB-1 slice B3c: a project containing the post-commit
    /// state of a flat-assembly Make Reusable round-trips through
    /// save/load. Verifies that:
    ///
    /// - the surviving SemanticAssembly preserves its `realization`
    ///   member shape on reload;
    /// - the agreement's metadata block (promoted_definition_id,
    ///   promoted_occurrence_id, source_member_snapshot_ref,
    ///   source_relation_snapshot_ref) round-trips intact;
    /// - the new Occurrence at the preserved ElementId reloads with
    ///   the right OccurrenceIdentity;
    /// - the promoted Definition (as registered in
    ///   `DefinitionSnapshot`) round-trips.
    ///
    /// The test assembles the post-commit state by running the full
    /// PP-A2DB-1 pipeline directly: gather → adapter →
    /// commit_assembly_promotion. The Definition is registered into
    /// `DefinitionSnapshot` directly (slice B3b will route this
    /// through `publish_draft` once the MCP entry point lands).
    #[test]
    fn assembly_promotion_post_commit_state_round_trips_through_save_load() {
        use crate::capability_registry::CapabilityRegistry;
        use crate::plugins::modeling::assembly::{
            AssemblyFactory, AssemblyMemberRef, RelationFactory, SemanticAssembly,
        };
        use crate::plugins::modeling::definition::CompoundDefinition;
        use crate::plugins::promotion::{PromotionOutputShape, SemanticAssemblyPromotionSource};
        use crate::plugins::promotion_world::{
            apply_assembly_migration_diff, commit_assembly_promotion,
            gather_semantic_assembly_input, spawn_promoted_occurrence, AssemblyCommitConfig,
            AssemblyPromotionMetadata,
        };

        // === Build the source world ===========================================
        let mut source = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(AssemblyFactory);
        registry.register_factory(RelationFactory);
        registry.register_factory(OccurrenceFactory);
        source.insert_resource(registry);
        source.insert_resource(DocumentProperties::default());
        source.insert_resource(LayerRegistry::default());
        source.insert_resource(MaterialRegistry::default());
        source.insert_resource(TextureRegistry::default());
        source.replace_definitions(DefinitionSnapshot::default());
        source.insert_resource(DefinitionLibraryRegistry::default());
        source.insert_resource(NamedViewRegistry::default());
        source.insert_resource(ElementIdAllocator::default());
        source.insert_resource(OpaquePersistedEntities::default());
        // Bump the allocator past the test ids we hand-pick to avoid
        // colliding with the new occurrence id when allocating.
        source.resource_mut::<ElementIdAllocator>().set_next(900);

        // Two leaf members and a flat assembly grouping them.
        let wall_a = ElementId(10);
        let wall_b = ElementId(11);
        let assembly_id = ElementId(1);
        source.spawn(wall_a);
        source.spawn(wall_b);
        source.spawn((
            assembly_id,
            SemanticAssembly {
                assembly_type: "house".into(),
                label: "Test House".into(),
                members: vec![
                    AssemblyMemberRef {
                        target: wall_a,
                        role: "wall".into(),
                    },
                    AssemblyMemberRef {
                        target: wall_b,
                        role: "wall".into(),
                    },
                ],
                parameters: serde_json::Value::Null,
                metadata: serde_json::Value::Null,
            },
        ));

        // === Run the full PP-A2DB-1 pipeline =================================
        let input = gather_semantic_assembly_input(&source, assembly_id).unwrap();
        let adapter = SemanticAssemblyPromotionSource {
            name: "House".into(),
            replace_source: true,
            provenance: Default::default(),
        };
        let out = adapter.build_plan_and_diff(input).unwrap();

        // Register a published Definition in the registry so the
        // round-trip exercises the registry persistence path. The
        // body mirrors the plan's compound shape.
        let promoted_definition_id = DefinitionId(format!("test.promoted.{}", out.plan.draft_id.0));
        let mut promoted_def = crate::plugins::definition_authoring::blank_definition("House");
        promoted_def.id = promoted_definition_id.clone();
        if let PromotionOutputShape::Compound { child_slots } = &out.plan.output_shape {
            promoted_def.body.compound = Some(CompoundDefinition {
                child_slots: child_slots.to_vec(),
                ..Default::default()
            });
        }
        promoted_def.definition_version = 1;
        source.insert_definition(promoted_def.clone());

        // Apply the world commit cycle, preserving wall_a's id as the
        // new Occurrence id.
        let committed = commit_assembly_promotion(
            &mut source,
            &out.migration_diff,
            AssemblyCommitConfig {
                source_assembly_id: assembly_id,
                source_member_ids: vec![wall_a, wall_b],
                promoted_definition_id: promoted_definition_id.clone(),
                promoted_definition_version: 1,
                preserved_element_id: Some(wall_a),
                source_member_snapshot_ref: Some("snap-mem-1".into()),
                source_relation_snapshot_ref: Some("snap-rel-1".into()),
            },
        )
        .expect("commit succeeds");
        assert_eq!(committed.new_occurrence_id, wall_a);

        // === Save and reload =================================================
        let project = build_project_file(&mut source).expect("project should serialize");
        assert!(
            project.entities.iter().any(|record| {
                record.type_name == "semantic_assembly"
                    && record.data.as_object().and_then(|object| {
                        object
                            .values()
                            .find_map(|value| value.get("element_id").and_then(Value::as_u64))
                    }) == Some(assembly_id.0)
            }),
            "source assembly should be serialized before reload"
        );
        let json = serde_json::to_string(&project).expect("project should serialize to JSON");
        let project: ProjectFile =
            serde_json::from_str(&json).expect("project should deserialize from JSON");

        let mut target = World::new();
        let mut target_registry = CapabilityRegistry::default();
        target_registry.register_factory(AssemblyFactory);
        target_registry.register_factory(RelationFactory);
        target_registry.register_factory(OccurrenceFactory);
        target.insert_resource(target_registry);
        target.insert_resource(bevy::prelude::Assets::<bevy::prelude::Mesh>::default());
        target.insert_resource(MaterialRegistry::default());
        target.replace_definitions(DefinitionSnapshot::default());
        target.insert_resource(DefinitionLibraryRegistry::default());
        target.insert_resource(NamedViewRegistry::default());
        target.insert_resource(ElementIdAllocator::default());
        target.insert_resource(OpaquePersistedEntities::default());
        target.insert_resource(History::default());
        target.insert_resource(PendingCommandQueue::default());
        target.insert_resource(PropertyEditState::default());
        target.insert_resource(TransformState::default());
        target.insert_resource(State::new(ActiveTool::Select));
        target.insert_resource(NextState::<ActiveTool>::default());

        load_project(&mut target, project).expect("project should load");

        // === Verify the surviving SemanticAssembly ===========================
        let mut q = target.query::<(&ElementId, &SemanticAssembly)>();
        let loaded_entities = {
            let mut entity_query = target.query::<(
                &ElementId,
                Option<&SemanticAssembly>,
                Option<&OccurrenceIdentity>,
            )>();
            entity_query
                .iter(&target)
                .map(|(element_id, assembly, occurrence)| {
                    format!(
                        "{}:assembly={},occurrence={}",
                        element_id.0,
                        assembly.is_some(),
                        occurrence.is_some()
                    )
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let (_, survivor) = q
            .iter(&target)
            .find(|(eid, _)| **eid == assembly_id)
            .unwrap_or_else(|| {
                panic!("source assembly survives reload; loaded: {loaded_entities}")
            });
        assert_eq!(survivor.members.len(), 1);
        assert_eq!(survivor.members[0].target, wall_a);
        assert_eq!(survivor.members[0].role, "realization");

        let metadata = survivor
            .metadata
            .as_object()
            .expect("metadata block survives reload as JSON object");
        assert_eq!(
            metadata["promoted_definition_id"],
            serde_json::Value::String(promoted_definition_id.0.clone())
        );
        assert_eq!(
            metadata["promoted_occurrence_id"]
                .get("0")
                .and_then(Value::as_u64)
                .or_else(|| metadata["promoted_occurrence_id"].as_u64()),
            Some(wall_a.0),
            "promoted_occurrence_id round-trips with the preserved ElementId",
        );
        assert_eq!(
            metadata["source_member_snapshot_ref"],
            serde_json::Value::String("snap-mem-1".into()),
        );
        assert_eq!(
            metadata["source_relation_snapshot_ref"],
            serde_json::Value::String("snap-rel-1".into()),
        );

        // === Verify the new Occurrence reload ================================
        let mut occ_q = target.query::<(&ElementId, &OccurrenceIdentity)>();
        let (_, occurrence) = occ_q
            .iter(&target)
            .find(|(eid, _)| **eid == wall_a)
            .expect("new occurrence reloads at the preserved id");
        assert_eq!(occurrence.definition_id, promoted_definition_id);
        assert_eq!(occurrence.definition_version, 1);

        // === Verify the promoted Definition reload ===========================
        let registry = target.definitions();
        let restored_def = registry
            .get(&promoted_definition_id)
            .expect("promoted definition reloads in DefinitionSnapshot");
        assert_eq!(restored_def.id, promoted_definition_id);
        assert_eq!(restored_def.name, "House");
        let compound = restored_def
            .body
            .compound
            .as_ref()
            .expect("compound body reloads on the promoted definition");
        // The flat assembly had 2 wall members → indexed slots
        // wall_1, wall_2 in the plan → same slot ids on the
        // round-tripped Definition's compound body.
        assert_eq!(compound.child_slots.len(), 2);
        let slot_ids: Vec<&str> = compound
            .child_slots
            .iter()
            .map(|s| s.slot_id.as_str())
            .collect();
        assert_eq!(slot_ids, vec!["wall_1", "wall_2"]);

        // === Sanity: the despawned non-preserved member is gone ==============
        let mut id_q = target.query::<&ElementId>();
        let count = id_q.iter(&target).filter(|eid| **eid == wall_b).count();
        assert_eq!(
            count, 0,
            "wall_b was despawned during commit; reload preserves the absence"
        );

        // Suppress unused-import warning for helpers used only inside
        // the `commit_assembly_promotion` orchestrator path; keep them
        // imported so the test reads as a single-stop reference.
        let _ = (apply_assembly_migration_diff, spawn_promoted_occurrence);
        let _ = AssemblyPromotionMetadata {
            promoted_definition_id: promoted_definition_id.clone(),
            promoted_occurrence_id: wall_a,
            source_member_snapshot_ref: None,
            source_relation_snapshot_ref: None,
        };
    }

    /// PP-A2DB-2 slice C4a: a project containing the post-commit AND
    /// post-materialize state of a flat-assembly Make Reusable
    /// promotion that includes both internal relation templates and
    /// boundary-spanning external relations round-trips through
    /// save/load. Verifies all the slice A/B/C1/C3 surfaces survive
    /// together:
    ///
    /// - Internal `SemanticRelation` between two source members
    ///   becomes a `SemanticRelationTemplate` on the promoted
    ///   `CompoundDefinition.relation_templates`.
    /// - Boundary-spanning `SemanticRelation` from a source member
    ///   to an outsider classifies as `RequiredContext` and lands on
    ///   `Definition.interface.external_context_requirements`.
    /// - Materialized authored `SemanticRelation` (spawned by
    ///   `materialize_relation_templates`) survives reload with both
    ///   endpoints intact.
    /// - Surviving SemanticAssembly + metadata block + new Occurrence
    ///   (preserved id) all behave per PP-A2DB-1.
    #[test]
    fn relation_templates_and_external_context_requirements_round_trip_through_save_load() {
        use crate::capability_registry::CapabilityRegistry;
        use crate::plugins::modeling::assembly::{
            AssemblyFactory, AssemblyMemberRef, RelationFactory, SemanticAssembly, SemanticRelation,
        };
        use crate::plugins::modeling::definition::CompoundDefinition;
        use crate::plugins::promotion::{
            ExternalRelationClassification, RelationClassificationRules,
            SemanticAssemblyPromotionSource,
        };
        use crate::plugins::promotion_world::{
            apply_assembly_migration_diff, commit_assembly_promotion,
            gather_semantic_assembly_input, materialize_relation_templates,
            spawn_promoted_occurrence, AssemblyCommitConfig, AssemblyPromotionMetadata,
        };
        use std::collections::HashMap;

        // === Build the source world ===========================================
        let mut source = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(AssemblyFactory);
        registry.register_factory(RelationFactory);
        registry.register_factory(OccurrenceFactory);
        source.insert_resource(registry);
        source.insert_resource(DocumentProperties::default());
        source.insert_resource(LayerRegistry::default());
        source.insert_resource(MaterialRegistry::default());
        source.insert_resource(TextureRegistry::default());
        source.replace_definitions(DefinitionSnapshot::default());
        source.insert_resource(DefinitionLibraryRegistry::default());
        source.insert_resource(NamedViewRegistry::default());
        source.insert_resource(ElementIdAllocator::default());
        source.insert_resource(OpaquePersistedEntities::default());
        source.resource_mut::<ElementIdAllocator>().set_next(900);

        // Two leaf members, one outsider (for the boundary-spanning
        // relation), one assembly grouping the two leaves.
        let frame_id = ElementId(10);
        let leaf_id = ElementId(11);
        let outsider_id = ElementId(20);
        let assembly_id = ElementId(1);
        source.spawn(frame_id);
        source.spawn(leaf_id);
        source.spawn(outsider_id);
        source.spawn((
            assembly_id,
            SemanticAssembly {
                assembly_type: "door".into(),
                label: "Front Door".into(),
                members: vec![
                    AssemblyMemberRef {
                        target: frame_id,
                        role: "frame".into(),
                    },
                    AssemblyMemberRef {
                        target: leaf_id,
                        role: "leaf".into(),
                    },
                ],
                parameters: serde_json::Value::Null,
                metadata: serde_json::Value::Null,
            },
        ));
        // Internal relation: frame <-> leaf (both endpoints inside source).
        source.spawn((
            ElementId(30),
            SemanticRelation {
                source: frame_id,
                target: leaf_id,
                relation_type: "hinges_on".into(),
                parameters: serde_json::json!({ "hinge_count": 3 }),
            },
        ));
        // Boundary-spanning relation: frame -> outsider.
        source.spawn((
            ElementId(31),
            SemanticRelation {
                source: frame_id,
                target: outsider_id,
                relation_type: "needs_room".into(),
                parameters: serde_json::Value::Null,
            },
        ));

        // === Run the full PP-A2DB-2 pipeline ==================================
        let mut input = gather_semantic_assembly_input(&source, assembly_id).unwrap();
        // Slice B: provide rules so `needs_room` classifies as
        // RequiredContext. Slice C4 will populate this from the
        // capability registry; here we set it explicitly.
        let mut rules = HashMap::new();
        rules.insert(
            "needs_room".into(),
            ExternalRelationClassification::RequiredContext,
        );
        input.relation_classification = RelationClassificationRules {
            by_descriptor: rules,
            host_contract_kinds: std::collections::HashMap::new(),
            default_unknown: None,
        };

        let adapter = SemanticAssemblyPromotionSource {
            name: "Door".into(),
            replace_source: true,
            provenance: Default::default(),
        };
        let out = adapter.build_plan_and_diff(input).unwrap();

        // Spot-check the diff before we commit.
        assert_eq!(out.migration_diff.candidate_relation_templates.len(), 1);
        assert_eq!(out.plan.external_context_requirements.len(), 1);

        // Body builder stamps the slice A templates AND slice B
        // requirements onto the Definition. Slice C1's
        // `Interface::with_external_context_requirements` and slice
        // C3's `Definition::with_relation_templates` make this a
        // single-line operation per surface.
        let promoted_definition_id = DefinitionId(format!("test.promoted.{}", out.plan.draft_id.0));
        let mut promoted_def = crate::plugins::definition_authoring::blank_definition("Door");
        promoted_def.id = promoted_definition_id.clone();
        promoted_def.interface = promoted_def
            .interface
            .with_external_context_requirements(out.plan.external_context_requirements.clone());
        if let crate::plugins::promotion::PromotionOutputShape::Compound { child_slots } =
            &out.plan.output_shape
        {
            promoted_def.body.compound = Some(CompoundDefinition {
                child_slots: child_slots.clone(),
                ..Default::default()
            });
        }
        promoted_def = promoted_def
            .with_relation_templates(out.migration_diff.candidate_relation_templates.clone());
        promoted_def.definition_version = 1;
        source.insert_definition(promoted_def.clone());

        // Commit the assembly migration.
        let committed = commit_assembly_promotion(
            &mut source,
            &out.migration_diff,
            AssemblyCommitConfig {
                source_assembly_id: assembly_id,
                source_member_ids: vec![frame_id, leaf_id],
                promoted_definition_id: promoted_definition_id.clone(),
                promoted_definition_version: 1,
                preserved_element_id: Some(frame_id),
                source_member_snapshot_ref: Some("snap-mem".into()),
                source_relation_snapshot_ref: Some("snap-rel".into()),
            },
        )
        .expect("commit succeeds");
        assert_eq!(committed.new_occurrence_id, frame_id);

        // Slice C3: materialize accepted templates as authored
        // SemanticRelation entities. The realization map binds slot
        // ids to the live ECS ElementIds. Since both slot members
        // were despawned (the preserved one became the Occurrence;
        // the other was despawned), `frame` and `leaf` both resolve
        // to the new Occurrence id for this minimal test. Slice C4
        // will plumb a richer realization map; here we just exercise
        // that materialization spawns the right number of relations
        // and they round-trip.
        let mut realizations = HashMap::new();
        realizations.insert("frame".into(), committed.new_occurrence_id);
        realizations.insert("leaf".into(), committed.new_occurrence_id);
        let materialized = materialize_relation_templates(
            &mut source,
            &promoted_def,
            committed.new_occurrence_id,
            &realizations,
        )
        .expect("materialize succeeds");
        assert_eq!(materialized, 1, "one template -> one spawned relation");

        // === Save and reload =================================================
        let project = build_project_file(&mut source).expect("project should serialize");
        assert!(
            project.entities.iter().any(|record| {
                record.type_name == "semantic_assembly"
                    && record.data.as_object().and_then(|object| {
                        object
                            .values()
                            .find_map(|value| value.get("element_id").and_then(Value::as_u64))
                    }) == Some(assembly_id.0)
            }),
            "source assembly should be serialized before reload"
        );
        let json = serde_json::to_string(&project).expect("project should serialize to JSON");
        let project: ProjectFile =
            serde_json::from_str(&json).expect("project should deserialize from JSON");

        let mut target = World::new();
        let mut target_registry = CapabilityRegistry::default();
        target_registry.register_factory(AssemblyFactory);
        target_registry.register_factory(RelationFactory);
        target_registry.register_factory(OccurrenceFactory);
        target.insert_resource(target_registry);
        target.insert_resource(bevy::prelude::Assets::<bevy::prelude::Mesh>::default());
        target.insert_resource(MaterialRegistry::default());
        target.replace_definitions(DefinitionSnapshot::default());
        target.insert_resource(DefinitionLibraryRegistry::default());
        target.insert_resource(NamedViewRegistry::default());
        target.insert_resource(ElementIdAllocator::default());
        target.insert_resource(OpaquePersistedEntities::default());
        target.insert_resource(History::default());
        target.insert_resource(PendingCommandQueue::default());
        target.insert_resource(PropertyEditState::default());
        target.insert_resource(TransformState::default());
        target.insert_resource(State::new(ActiveTool::Select));
        target.insert_resource(NextState::<ActiveTool>::default());

        load_project(&mut target, project).expect("project should load");

        // === Verify the surviving SemanticAssembly ===========================
        let mut q = target.query::<(&ElementId, &SemanticAssembly)>();
        let (_, survivor) = q
            .iter(&target)
            .find(|(eid, _)| **eid == assembly_id)
            .expect("source assembly survives reload");
        assert_eq!(survivor.members.len(), 1);
        assert_eq!(survivor.members[0].role, "realization");

        // === Verify the new Occurrence reload ================================
        let mut occ_q = target.query::<(&ElementId, &OccurrenceIdentity)>();
        let (_, occurrence) = occ_q
            .iter(&target)
            .find(|(eid, _)| **eid == frame_id)
            .expect("new occurrence reloads at the preserved id");
        assert_eq!(occurrence.definition_id, promoted_definition_id);

        // === Verify the promoted Definition reload ===========================
        let registry = target.definitions();
        let restored_def = registry
            .get(&promoted_definition_id)
            .expect("promoted definition reloads in DefinitionSnapshot");
        // Slice C1: external context requirements survive on the
        // Interface.
        assert_eq!(
            restored_def.interface.external_context_requirements.len(),
            1
        );
        let req = &restored_def.interface.external_context_requirements[0];
        assert_eq!(req.relation_type, "needs_room");
        assert_eq!(
            req.classification,
            ExternalRelationClassification::RequiredContext
        );
        // Slice C3: relation templates survive on the compound body.
        let compound = restored_def
            .body
            .compound
            .as_ref()
            .expect("compound body reloads");
        assert_eq!(compound.relation_templates.len(), 1);
        let template = &compound.relation_templates[0];
        assert_eq!(template.relation_type, "hinges_on");

        // === Verify the materialized SemanticRelation reload =================
        let mut rel_q = target.query::<&SemanticRelation>();
        let materialized: Vec<&SemanticRelation> = rel_q
            .iter(&target)
            .filter(|r| r.relation_type == "hinges_on")
            .collect();
        assert!(
            !materialized.is_empty(),
            "materialized hinges_on SemanticRelation survives reload"
        );

        // Sanity: silence unused-import warnings for helpers used
        // only inside `commit_assembly_promotion`.
        let _ = (apply_assembly_migration_diff, spawn_promoted_occurrence);
        let _ = AssemblyPromotionMetadata {
            promoted_definition_id: promoted_definition_id.clone(),
            promoted_occurrence_id: frame_id,
            source_member_snapshot_ref: None,
            source_relation_snapshot_ref: None,
        };
    }

    /// Credentials are never document state: not on save, and a legacy
    /// document that already holds one is scrubbed on open and rewritten.
    #[test]
    fn stored_credentials_are_never_saved_and_are_scrubbed_and_rewritten_on_load() {
        use crate::plugins::storage::{LocalFileBackend, Storage};
        const CRED: &str = "sk-persistence-regression-0123456789";

        fn secret_world() -> World {
            let mut w = shell_world();
            w.insert_resource(Storage(Box::new(LocalFileBackend)));
            w.init_resource::<PropertyEditState>();
            w.init_resource::<TransformState>();
            w.init_resource::<Assets<Mesh>>();
            w.insert_resource(State::new(ActiveTool::Select));
            w.init_resource::<NextState<ActiveTool>>();
            w
        }
        fn legacy_bytes(world: &mut World) -> Vec<u8> {
            let mut value: Value =
                serde_json::from_slice(&capture_project_bytes(world).unwrap()).unwrap();
            value["document_properties"]["domain_defaults"]["assistant_chat_preferences"] =
                serde_json::json!({"profiles": [{"id": "openai", "api_key": CRED}]});
            serde_json::to_vec(&value).unwrap()
        }

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("doc.talos3d");

        // Save: even an in-memory credential cannot reach the file or any
        // captured byte stream (sync, recovery, export all use these).
        let mut world = secret_world();
        world
            .resource_mut::<DocumentProperties>()
            .domain_defaults
            .insert("other".into(), serde_json::json!({"api_key": CRED}));
        save_to_path(&mut world, &path).unwrap();
        for bytes in [
            std::fs::read(&path).unwrap(),
            capture_project_bytes(&mut world).unwrap(),
            capture_project_file_bytes(&mut world).unwrap(),
        ] {
            assert!(!String::from_utf8_lossy(&bytes).contains(CRED));
        }

        // Load: a legacy file holding a key is scrubbed and rewritten.
        let legacy = legacy_bytes(&mut secret_world());
        assert!(String::from_utf8_lossy(&legacy).contains(CRED));
        std::fs::write(&path, &legacy).unwrap();
        let mut loaded = secret_world();
        load_project_from_path(&mut loaded, path.clone()).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains(CRED));
        assert!(!format!("{:?}", loaded.resource::<DocumentProperties>()).contains(CRED));
        assert!(!loaded.resource::<DocumentState>().dirty);

        // Bytes opened by a shell: scrubbed, and flagged so the next save persists it.
        let mut opened = secret_world();
        open_project_bytes(&mut opened, &legacy).unwrap();
        assert!(!format!("{:?}", opened.resource::<DocumentProperties>()).contains(CRED));
        assert!(opened.resource::<DocumentState>().dirty);
        assert!(
            !String::from_utf8_lossy(&capture_project_bytes(&mut opened).unwrap()).contains(CRED)
        );
    }

    #[test]
    fn load_project_refreshes_linked_source_saved_since_host_was_saved() {
        use crate::authored_entity::AuthoredEntity;
        use crate::plugins::storage::{LocalFileBackend, Storage};
        use crate::plugins::{
            commands::{ApplyEntityChangesCommand, CreateEntityCommand},
            modeling::{
                generic_snapshot::PrimitiveSnapshot,
                linked_model::{
                    execute_inspect_linked_models, execute_place_linked_model,
                    refresh_changed_linked_models,
                },
            },
        };

        fn linked_world() -> World {
            let mut w = shell_world();
            w.resource_mut::<CapabilityRegistry>()
                .register_factory(PrimitiveFactory::<BoxPrimitive>::new());
            w.resource_mut::<CapabilityRegistry>()
                .register_factory(crate::plugins::modeling::group::GroupFactory);
            w.insert_resource(Storage(Box::new(LocalFileBackend)));
            w.insert_resource(Messages::<CreateEntityCommand>::default());
            w.insert_resource(Messages::<ApplyEntityChangesCommand>::default());
            w.resource_mut::<ElementIdAllocator>().set_next(100);
            w.init_resource::<PropertyEditState>();
            w.init_resource::<TransformState>();
            w.init_resource::<Assets<Mesh>>();
            w.insert_resource(State::new(ActiveTool::Select));
            w.init_resource::<NextState<ActiveTool>>();
            w
        }
        fn box_at(id: u64, y: f32) -> PrimitiveSnapshot<BoxPrimitive> {
            PrimitiveSnapshot {
                element_id: ElementId(id),
                primitive: BoxPrimitive {
                    centre: Vec3::new(0.0, y, 0.0),
                    half_extents: Vec3::splat(0.5),
                },
                rotation: ShapeRotation::default(),
                layer: None,
                material_assignment: None,
                opening_context: None,
                subobject_display_overrides: None,
            }
        }
        fn status(world: &mut World) -> String {
            let out = execute_inspect_linked_models(world, &serde_json::json!({}))
                .unwrap()
                .output
                .unwrap();
            assert!(out["count"].as_u64().unwrap() > 0, "no links: {out}");
            out["relationships"][0]["source_state"]["status"]
                .as_str()
                .unwrap()
                .to_string()
        }
        fn first_box_y(world: &mut World) -> f32 {
            world
                .query::<&BoxPrimitive>()
                .iter(world)
                .map(|b| b.centre.y)
                .fold(f32::MIN, f32::max)
        }

        let dir = tempfile::tempdir().unwrap();
        let source_path = dir.path().join("source.talos3d");
        let host_path = dir.path().join("host.talos3d");

        // Source document v1.
        let mut source = linked_world();
        box_at(1, 1.0).apply_to(&mut source);
        source.resource_mut::<ElementIdAllocator>().set_next(2);
        save_to_path(&mut source, &source_path).unwrap();

        // Host links the source and is saved.
        let mut host = linked_world();
        // Authored ids must not collide with the lighting nodes a freshly
        // opened document allocates from the default allocator.
        host.resource_mut::<ElementIdAllocator>().set_next(1000);
        execute_place_linked_model(
            &mut host,
            &serde_json::json!({ "path": source_path.to_string_lossy() }),
        )
        .unwrap();
        save_to_path(&mut host, &host_path).unwrap();
        assert_eq!(status(&mut host), "current");

        // The source is edited and saved while the host is away.
        let mut source = linked_world();
        box_at(1, 7.0).apply_to(&mut source);
        source.resource_mut::<ElementIdAllocator>().set_next(2);
        save_to_path(&mut source, &source_path).unwrap();

        // Returning to the host via the ordinary load path reveals the change
        // with no explicit refresh and without waiting for the watcher.
        let mut returned = linked_world();
        load_project_from_path(&mut returned, host_path.clone()).unwrap();
        assert_eq!(status(&mut returned), "current");
        assert!(
            first_box_y(&mut returned) > 6.0,
            "host shows new source content"
        );
        assert!(
            returned.resource::<DocumentState>().dirty,
            "refreshed host differs from its file and must be saved explicitly"
        );

        // A second load of an up-to-date host is a no-op and stays clean.
        save_to_path(&mut returned, &host_path).unwrap();
        let mut again = linked_world();
        load_project_from_path(&mut again, host_path).unwrap();
        assert!(!again.resource::<DocumentState>().dirty);
        assert!(refresh_changed_linked_models(&mut again).is_empty());
    }
}
