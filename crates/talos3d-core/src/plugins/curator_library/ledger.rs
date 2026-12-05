//! Durable ledger, registry projection and systems. Needs the signed release
//! store, so it exists only with the `model-api` feature (the corpus hosts).
use super::now_unix;
use crate::plugins::{
    curation::{outbox_storage::IncidentBlobStore, CurationReleaseStore},
    modeling::definition::{CuratorReleaseInfo, DefinitionLibraryRegistry, DefinitionLibraryScope},
};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

/// Schema tag of the persisted ledger.
pub const LEDGER_SCHEMA: &str = "talos3d.curator-library-ledger.v1";
/// Hard bound on tracked releases; withdrawn records are shed first.
const MAX_ENTRIES: usize = 1024;
const MAX_LEDGER_BYTES: usize = 1024 * 1024;
/// Browser storage key (an absolute file path on desktop is supplied by the host).
pub const BROWSER_LEDGER_KEY: &str = "talos3d.curator-library-ledger.v1";

/// Whether a tracked release is currently offered to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleaseLifecycle {
    /// Installed and listed in the Definition library.
    Active,
    /// Withdrawn by the curator; removed from the library.
    Withdrawn,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LedgerEntry {
    library_id: String,
    revision: String,
    first_seen_unix: u64,
    lifecycle: ReleaseLifecycle,
    #[serde(default)]
    withdrawn_unix: Option<u64>,
    #[serde(default)]
    artifact_id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    element_classes: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LedgerFile {
    schema: String,
    entries: Vec<LedgerEntry>,
}

/// Public metadata the signed index declares for one released library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexMeta {
    /// Content hash of the released revision.
    pub revision: String,
    /// Public artifact id used by the release manifest, when declared.
    pub artifact_id: Option<String>,
    /// Human title of the release.
    pub title: Option<String>,
    /// Element classes the release declares it serves.
    pub element_classes: Vec<String>,
}

/// Durable provenance of curator-released libraries. See the module docs.
#[derive(Resource, Default)]
pub struct CuratorLibraryLedger {
    entries: BTreeMap<String, LedgerEntry>,
    index_meta: BTreeMap<String, IndexMeta>,
    storage: Option<(Arc<dyn IncidentBlobStore>, PathBuf)>,
    generation: u64,
    persisted_generation: u64,
    last_error: Option<String>,
}

impl CuratorLibraryLedger {
    /// Attach durable storage and restore previously recorded provenance.
    /// Restored entries never install anything; the registry is filled only by
    /// verified corpus admission.
    pub fn attach_storage(&mut self, store: Arc<dyn IncidentBlobStore>, key: PathBuf) {
        match store.read(&key, MAX_LEDGER_BYTES) {
            Ok(Some(bytes)) if bytes.len() <= MAX_LEDGER_BYTES => {
                match serde_json::from_slice::<LedgerFile>(&bytes) {
                    Ok(file) if file.schema == LEDGER_SCHEMA => {
                        for entry in file.entries.into_iter().take(MAX_ENTRIES) {
                            self.entries
                                .entry(entry.library_id.clone())
                                .or_insert(entry);
                        }
                    }
                    _ => self.last_error = Some("Curator library ledger ignored: invalid".into()),
                }
            }
            Ok(Some(_)) => self.last_error = Some("Curator library ledger too large".into()),
            Ok(None) => {}
            Err(error) => self.last_error = Some(error),
        }
        self.storage = Some((store, key));
        self.generation += 1;
        self.persisted_generation = self.generation;
    }

    /// Last persistence problem, if any. Durability is never overstated.
    #[must_use]
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Change counter for cheap polling.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn touch(&mut self) {
        self.generation += 1;
    }

    fn apply_meta(entry: &mut LedgerEntry, meta: &IndexMeta) -> bool {
        if entry.revision != meta.revision {
            return false;
        }
        let before = entry.clone();
        if meta.artifact_id.is_some() {
            entry.artifact_id = meta.artifact_id.clone();
        }
        if meta.title.is_some() {
            entry.title = meta.title.clone();
        }
        entry.element_classes = meta.element_classes.clone();
        *entry != before
    }

    /// A release revision was admitted into the registry. Idempotent per
    /// `(library_id, revision)`: re-delivery never moves `first_seen_unix`.
    pub fn record_installed(&mut self, library_id: &str, revision: &str, now: u64) {
        let meta = self.index_meta.get(library_id).cloned();
        let mut changed = !self.entries.contains_key(library_id);
        let entry = self
            .entries
            .entry(library_id.to_owned())
            .or_insert_with(|| LedgerEntry {
                library_id: library_id.to_owned(),
                revision: revision.to_owned(),
                first_seen_unix: now,
                lifecycle: ReleaseLifecycle::Active,
                withdrawn_unix: None,
                artifact_id: None,
                title: None,
                element_classes: Vec::new(),
            });
        if entry.revision != revision {
            *entry = LedgerEntry {
                library_id: library_id.to_owned(),
                revision: revision.to_owned(),
                first_seen_unix: now,
                lifecycle: ReleaseLifecycle::Active,
                withdrawn_unix: None,
                artifact_id: None,
                title: None,
                element_classes: Vec::new(),
            };
            changed = true;
        } else if entry.lifecycle != ReleaseLifecycle::Active {
            entry.lifecycle = ReleaseLifecycle::Active;
            entry.withdrawn_unix = None;
            changed = true;
        }
        if let Some(meta) = meta {
            changed |= Self::apply_meta(entry, &meta);
        }
        if changed {
            self.touch();
        }
        self.shed();
    }

    /// Replace the public index metadata for libraries. Applies it to entries
    /// whose installed revision matches. Safe to call with every index.
    pub fn note_index(&mut self, metas: BTreeMap<String, IndexMeta>) {
        let mut changed = false;
        for (id, meta) in &metas {
            if let Some(entry) = self.entries.get_mut(id) {
                changed |= Self::apply_meta(entry, meta);
            }
        }
        if self.index_meta != metas {
            self.index_meta = metas;
        }
        if changed {
            self.touch();
        }
    }

    /// The index no longer lists this installed revision. `withdrawn` is true
    /// when the signed index names the asset withdrawn; otherwise a newer
    /// revision supersedes it and the record is simply dropped.
    pub fn record_removed(&mut self, library_id: &str, revision: &str, withdrawn: bool, now: u64) {
        let Some(entry) = self.entries.get_mut(library_id) else {
            return;
        };
        if entry.revision != revision {
            return;
        }
        if withdrawn {
            if entry.lifecycle != ReleaseLifecycle::Withdrawn {
                entry.lifecycle = ReleaseLifecycle::Withdrawn;
                entry.withdrawn_unix = Some(now);
                self.touch();
            }
        } else {
            self.entries.remove(library_id);
            self.touch();
        }
    }

    fn shed(&mut self) {
        while self.entries.len() > MAX_ENTRIES {
            let Some(id) = self
                .entries
                .values()
                .filter(|e| e.lifecycle == ReleaseLifecycle::Withdrawn)
                .map(|e| e.library_id.clone())
                .next()
            else {
                break;
            };
            self.entries.remove(&id);
        }
    }

    /// Persisted lifecycle of a library, whether active or withdrawn.
    #[must_use]
    pub fn lifecycle(&self, library_id: &str) -> Option<ReleaseLifecycle> {
        self.entries.get(library_id).map(|e| e.lifecycle)
    }

    /// Withdrawn records, for status surfaces.
    #[must_use]
    pub fn withdrawn(&self) -> Vec<(String, String)> {
        self.entries
            .values()
            .filter(|e| e.lifecycle == ReleaseLifecycle::Withdrawn)
            .map(|e| (e.library_id.clone(), e.revision.clone()))
            .collect()
    }

    /// A remedy key as ordered public `field -> value` pairs.
    fn remedy_fields(key: &crate::plugins::curation::RemedyKey) -> BTreeMap<String, String> {
        key.named_fields()
            .into_iter()
            .filter_map(|(name, value)| value.clone().map(|v| (name.to_owned(), v)))
            .collect()
    }

    /// The read model for an active release, with live remedy lineage.
    #[must_use]
    pub fn info(
        &self,
        library_id: &str,
        curation: &CurationReleaseStore,
    ) -> Option<CuratorReleaseInfo> {
        let entry = self.entries.get(library_id)?;
        if entry.lifecycle != ReleaseLifecycle::Active {
            return None;
        }
        let lineage = entry
            .artifact_id
            .as_deref()
            .and_then(|artifact| curation.release_lineage(artifact, &entry.revision));
        Some(CuratorReleaseInfo {
            revision: entry.revision.clone(),
            first_seen_unix: entry.first_seen_unix,
            artifact_id: entry.artifact_id.clone(),
            title: entry.title.clone(),
            element_classes: entry.element_classes.clone(),
            release_sequence: lineage.as_ref().map(|(sequence, _)| *sequence),
            remedies: lineage
                .map(|(_, keys)| keys.iter().map(Self::remedy_fields).collect())
                .unwrap_or_default(),
        })
    }

    /// Whether the signed manifest tombstones this installed revision.
    fn tombstoned(&self, library_id: &str, curation: &CurationReleaseStore) -> bool {
        self.entries.get(library_id).is_some_and(|e| {
            e.lifecycle == ReleaseLifecycle::Active
                && e.artifact_id
                    .as_deref()
                    .is_some_and(|artifact| curation.revision_withdrawn(artifact, &e.revision))
        })
    }

    /// Write the ledger if it changed. Failures are recorded, not hidden.
    pub fn persist(&mut self) {
        if self.generation == self.persisted_generation {
            return;
        }
        let Some((store, key)) = self.storage.clone() else {
            self.persisted_generation = self.generation;
            return;
        };
        let file = LedgerFile {
            schema: LEDGER_SCHEMA.into(),
            entries: self.entries.values().cloned().collect(),
        };
        let result = serde_json::to_vec(&file)
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                store.ensure_collection(&key)?;
                store.write(&key, &bytes)
            });
        match result {
            Ok(()) => {
                self.persisted_generation = self.generation;
                self.last_error = None;
            }
            Err(error) => self.last_error = Some(error),
        }
    }
}

/// Copy ledger provenance into the registry projection, and remove releases
/// the signed manifest tombstones. Cheap when nothing changed.
pub fn project(world: &mut World) {
    let curation = world
        .get_resource::<CurationReleaseStore>()
        .cloned()
        .unwrap_or_default();
    let Some(ledger) = world.get_resource::<CuratorLibraryLedger>() else {
        return;
    };
    let ids: Vec<String> = world
        .get_resource::<DefinitionLibraryRegistry>()
        .map(|r| {
            r.list()
                .into_iter()
                .filter(|l| l.scope == DefinitionLibraryScope::SharedRelease)
                .map(|l| l.id.0.clone())
                .collect()
        })
        .unwrap_or_default();
    let tombstoned: Vec<String> = ids
        .iter()
        .filter(|id| ledger.tombstoned(id, &curation))
        .cloned()
        .collect();
    let infos: Vec<(String, Option<CuratorReleaseInfo>)> = ids
        .iter()
        .filter(|id| !tombstoned.contains(id))
        .map(|id| (id.clone(), ledger.info(id, &curation)))
        .collect();
    for id in &tombstoned {
        let revision = world
            .resource::<CuratorLibraryLedger>()
            .entries
            .get(id)
            .map(|e| e.revision.clone());
        crate::plugins::knowledge_cloud::withdraw_library(world, id);
        if let Some(revision) = revision {
            world.resource_mut::<CuratorLibraryLedger>().record_removed(
                id,
                &revision,
                true,
                now_unix(),
            );
        }
    }
    if let Some(mut registry) = world.get_resource_mut::<DefinitionLibraryRegistry>() {
        for (id, info) in infos {
            registry.set_curator_release(
                &crate::plugins::modeling::definition::DefinitionLibraryId(id),
                info,
            );
        }
    }
}

type Seen = (
    u64,
    Option<u64>,
    Option<crate::plugins::registry_generation::RegistryGeneration>,
);

fn project_when_changed(world: &mut World, mut seen: Local<Seen>) {
    let now: Seen = (
        world
            .get_resource::<CuratorLibraryLedger>()
            .map_or(0, CuratorLibraryLedger::generation),
        world
            .get_resource::<CurationReleaseStore>()
            .and_then(CurationReleaseStore::release_sequence),
        world
            .get_resource::<DefinitionLibraryRegistry>()
            .map(DefinitionLibraryRegistry::generation),
    );
    if *seen == now {
        return;
    }
    project(world);
    // Projection may bump the registry stamp; record the settled value.
    *seen = (
        now.0
            .max(world.resource::<CuratorLibraryLedger>().generation()),
        now.1,
        world
            .get_resource::<DefinitionLibraryRegistry>()
            .map(DefinitionLibraryRegistry::generation),
    );
}

fn persist_when_dirty(mut ledger: ResMut<CuratorLibraryLedger>) {
    if ledger.generation != ledger.persisted_generation {
        ledger.persist();
    }
}

/// Registers the ledger, projection and persistence systems. Added by every
/// composition that owns a Definition library registry.
pub struct CuratorLibraryPlugin;

impl Plugin for CuratorLibraryPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CuratorLibraryLedger>()
            .init_resource::<CurationReleaseStore>()
            .add_systems(Update, (project_when_changed, persist_when_dirty).chain());
        #[cfg(target_arch = "wasm32")]
        app.world_mut()
            .resource_mut::<CuratorLibraryLedger>()
            .attach_storage(
                crate::plugins::curation::outbox_storage::platform_blob_store(),
                PathBuf::from(BROWSER_LEDGER_KEY),
            );
    }
}

/// Used by tests and hosts: add the plugin once.
pub fn ensure_plugin(app: &mut App) {
    if !app.is_plugin_added::<CuratorLibraryPlugin>() {
        app.add_plugins(CuratorLibraryPlugin);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::curation::{outbox_storage::MemoryBlobStore, RemedyKey};
    use crate::plugins::curator_library::{
        admission, release_badge, release_detail, ReleaseAdmission, ReleasedLibraryAdmission,
        ReleasedLibraryAdmissionPolicy, ReleasedLibraryCandidate,
    };

    fn store() -> Arc<dyn IncidentBlobStore> {
        Arc::new(MemoryBlobStore::new(Default::default()))
    }

    #[test]
    fn install_is_idempotent_and_a_new_revision_restarts_first_seen() {
        let mut ledger = CuratorLibraryLedger::default();
        ledger.record_installed("lib", "r1", 100);
        let generation = ledger.generation();
        ledger.record_installed("lib", "r1", 999);
        assert_eq!(ledger.generation(), generation);
        let curation = CurationReleaseStore::default();
        assert_eq!(ledger.info("lib", &curation).unwrap().first_seen_unix, 100);
        ledger.record_installed("lib", "r2", 200);
        let info = ledger.info("lib", &curation).unwrap();
        assert_eq!((info.revision.as_str(), info.first_seen_unix), ("r2", 200));
    }

    #[test]
    fn provenance_persists_and_restores() {
        let blobs = store();
        let key = PathBuf::from("ledger");
        let mut ledger = CuratorLibraryLedger::default();
        ledger.attach_storage(blobs.clone(), key.clone());
        ledger.record_installed("lib", "r1", 100);
        ledger.persist();
        assert!(ledger.last_error().is_none());
        let mut restored = CuratorLibraryLedger::default();
        restored.attach_storage(blobs, key);
        let info = restored
            .info("lib", &CurationReleaseStore::default())
            .expect("restored");
        assert_eq!(info.first_seen_unix, 100);
    }

    #[test]
    fn withdrawal_is_recorded_and_supersession_is_dropped() {
        let mut ledger = CuratorLibraryLedger::default();
        ledger.record_installed("gone", "r1", 1);
        ledger.record_removed("gone", "r1", true, 5);
        assert_eq!(ledger.lifecycle("gone"), Some(ReleaseLifecycle::Withdrawn));
        assert!(ledger
            .info("gone", &CurationReleaseStore::default())
            .is_none());
        ledger.record_installed("old", "r1", 1);
        ledger.record_removed("old", "r1", false, 5);
        assert_eq!(ledger.lifecycle("old"), None);
        // A stale removal of an older revision never touches the current one.
        ledger.record_installed("cur", "r2", 1);
        ledger.record_removed("cur", "r1", true, 5);
        assert_eq!(ledger.lifecycle("cur"), Some(ReleaseLifecycle::Active));
    }

    #[test]
    fn remedy_lineage_comes_from_the_signed_manifest_and_tombstones_hide_it() {
        use crate::plugins::curation::{ReleaseArtifact, ReleaseManifest, RELEASE_SCHEMA};
        let curation = CurationReleaseStore::default();
        let artifact = |withdrawn| ReleaseArtifact {
            runtime_required: false,
            artifact_id: "knowledge:abc".into(),
            revision: "r1".into(),
            remedy_keys: vec![RemedyKey {
                element_class: Some("window".into()),
                gap_kind: Some("missing_knowledge".into()),
                ..Default::default()
            }],
            required_tool_ids: vec![],
            withdrawn,
            refresh_required: withdrawn,
        };
        curation
            .accept(ReleaseManifest {
                schema: RELEASE_SCHEMA.into(),
                sequence: 4,
                releases: vec![artifact(false)],
            })
            .unwrap();
        let mut ledger = CuratorLibraryLedger::default();
        ledger.record_installed("lib", "r1", 1);
        ledger.note_index(
            [(
                "lib".to_owned(),
                IndexMeta {
                    revision: "r1".into(),
                    artifact_id: Some("knowledge:abc".into()),
                    title: Some("Windows".into()),
                    element_classes: vec!["window".into()],
                },
            )]
            .into(),
        );
        let info = ledger.info("lib", &curation).unwrap();
        assert_eq!(info.release_sequence, Some(4));
        assert_eq!(info.remedies.len(), 1);
        assert!(release_badge(&info).contains("addresses 1 reported gap"));
        assert!(release_detail(&info).contains("element_class=window"));
        assert!(!ledger.tombstoned("lib", &curation));
        curation
            .accept(ReleaseManifest {
                schema: RELEASE_SCHEMA.into(),
                sequence: 5,
                releases: vec![artifact(true)],
            })
            .unwrap();
        assert!(ledger.tombstoned("lib", &curation));
        assert!(ledger.info("lib", &curation).unwrap().remedies.is_empty());
    }

    #[test]
    fn default_admission_adds_automatically() {
        let world = World::new();
        let candidate = ReleasedLibraryCandidate {
            library_id: "lib",
            revision: "r1",
            definition_ids: &[],
        };
        assert_eq!(admission(&world, &candidate), ReleaseAdmission::Admit);
    }

    #[test]
    fn a_policy_can_hold_a_release_without_installing_it() {
        struct Hold;
        impl ReleasedLibraryAdmissionPolicy for Hold {
            fn decide(&self, _: &ReleasedLibraryCandidate<'_>) -> ReleaseAdmission {
                ReleaseAdmission::HoldForApproval
            }
        }
        let mut world = World::new();
        world.insert_resource(ReleasedLibraryAdmission(Arc::new(Hold)));
        let candidate = ReleasedLibraryCandidate {
            library_id: "lib",
            revision: "r1",
            definition_ids: &[],
        };
        assert_eq!(
            admission(&world, &candidate),
            ReleaseAdmission::HoldForApproval
        );
    }
}
