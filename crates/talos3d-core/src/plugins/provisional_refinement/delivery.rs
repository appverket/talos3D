//! Release delivery for browser compositions without the native local-corpus
//! worker. Bounded signed reads reuse the ordinary MCP admission/installer.
//! No project mutation, publication, credential persistence or blocking I/O.
use super::*;
use crate::plugins::{
    agent_skills::AgentCorpusConnection,
    curation::CurationReleaseStore,
    knowledge_cloud::{self, AdmittedAsset, AssetRequest, Index},
};
use bevy::platform::time::Instant;
use std::{
    collections::{BTreeSet, VecDeque},
    sync::{mpsc, Mutex},
    time::Duration,
};
#[derive(Resource, Default)]
struct Delivery {
    revision: Option<ModelRevision>,
    classes: BTreeSet<String>,
    next: Option<Instant>,
    force: bool,
    status: String,
    assets: VecDeque<AdmittedAsset>,
    accepted_connection: Option<AgentCorpusConnection>,
    incomplete: bool,
    /// Revisions this app cannot use (missing tools, rejected on install). They
    /// are not fetched again, so they cannot starve later releases.
    skipped: BTreeSet<String>,
}
struct Batch {
    index: Index,
    assets: Vec<AdmittedAsset>,
    skipped: Vec<String>,
    incomplete: bool,
}
#[derive(Resource)]
struct Pending {
    connection: AgentCorpusConnection,
    receiver: Mutex<mpsc::Receiver<Result<Batch, String>>>,
}
const MAX_LIBRARIES_PER_PASS: usize = 16;
const WAITING_POLL_SECONDS: u64 = 30;
const IDLE_POLL_SECONDS: u64 = 120;

/// Released Definition libraries not yet installed, bounded per pass. Libraries
/// serving a class a waiting component needs come first, so a continuation is
/// never delayed by unrelated releases; every other release follows. `true`
/// means more remain and another pass is needed.
fn pending_libraries<'a>(
    index: &'a Index,
    installed: &BTreeSet<String>,
    waiting_classes: &BTreeSet<String>,
) -> (Vec<&'a knowledge_cloud::IndexEntry>, bool) {
    let serves_waiting = |e: &knowledge_cloud::IndexEntry| {
        e.asset["element_classes"].as_array().is_some_and(|a| {
            a.iter()
                .any(|c| c.as_str().is_some_and(|c| waiting_classes.contains(c)))
        })
    };
    let mut entries: Vec<_> = index
        .assets
        .iter()
        .filter(|e| {
            e.asset["asset_kind"] == "definition_library.v1" && !installed.contains(&e.content_hash)
        })
        .collect();
    entries.sort_by_key(|e| !serves_waiting(e));
    let incomplete = entries.len() > MAX_LIBRARIES_PER_PASS;
    entries.truncate(MAX_LIBRARIES_PER_PASS);
    (entries, incomplete)
}

pub fn request_refresh(world: &mut World) {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(corpus) = world.get_resource::<knowledge_cloud::local_corpus::LocalCorpus>() {
        corpus.request_sync();
        return;
    }
    world.init_resource::<Delivery>();
    world.resource_mut::<Delivery>().force = true;
}
pub fn status(world: &World) -> Option<&str> {
    world.get_resource::<Delivery>().map(|d| d.status.as_str())
}
pub fn settled(world: &World) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    if knowledge_cloud::local_corpus::applying_release(world) {
        return false;
    }
    world
        .get_resource::<Delivery>()
        .is_none_or(|s| s.assets.is_empty() && !s.incomplete)
}
pub fn update(world: &mut World) {
    #[cfg(not(target_arch = "wasm32"))]
    if world.contains_resource::<knowledge_cloud::local_corpus::LocalCorpus>() {
        return;
    }
    world.init_resource::<Delivery>();
    if world
        .resource::<Delivery>()
        .accepted_connection
        .as_ref()
        .is_some_and(|old| {
            !world
                .get_resource::<AgentCorpusConnection>()
                .is_some_and(|c| {
                    c.base_url == old.base_url
                        && c.bearer_token == old.bearer_token
                        && c.trusted_public_keys == old.trusted_public_keys
                })
        })
    {
        let mut state = world.resource_mut::<Delivery>();
        state.assets.clear();
        state.skipped.clear();
        state.accepted_connection = None;
        state.incomplete = true;
        state.force = true;
    }
    if let Some(asset) = world.resource_mut::<Delivery>().assets.pop_front() {
        let revision = asset.revision().to_owned();
        let result = knowledge_cloud::install(world, asset);
        let mut state = world.resource_mut::<Delivery>();
        state.status = match result {
            Ok(_) => "Released component cached; checking current intent.".into(),
            Err(e) => {
                state.skipped.insert(revision);
                e
            }
        };
        if state.assets.is_empty() && state.incomplete {
            // More releases remain beyond this pass; continue promptly.
            state.force = true;
        }
        return;
    }
    if let Some(pending) = world.get_resource::<Pending>() {
        let result = pending.receiver.lock().unwrap().try_recv();
        let result = match result {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("Release check ended unexpectedly; it will retry.".into()),
        };
        let pending = world.remove_resource::<Pending>().unwrap();
        let same = world
            .get_resource::<AgentCorpusConnection>()
            .is_some_and(|c| {
                c.base_url == pending.connection.base_url
                    && c.bearer_token == pending.connection.bearer_token
                    && c.trusted_public_keys == pending.connection.trusted_public_keys
            });
        if !same {
            world.resource_mut::<Delivery>().status =
                "Corpus connection changed. Retrying with the current account.".into();
            return;
        }
        match result {
            Ok(batch) => {
                knowledge_cloud::reconcile(world, &batch.index);
                let mut state = world.resource_mut::<Delivery>();
                state.assets = batch.assets.into();
                state.skipped.extend(batch.skipped);
                state.incomplete = batch.incomplete;
                // More releases remain: continue promptly instead of waiting a full poll.
                state.force = batch.incomplete && !state.assets.is_empty();
                state.accepted_connection = Some(pending.connection);
                state.status =
                    "Released corpus checked. Waiting for a compatible component.".into();
            }
            Err(e) => {
                world.resource_mut::<Delivery>().status =
                    format!("Release check failed; retrying: {e}")
            }
        }
        return;
    }
    let revision = world.get_resource::<History>().map(History::revision_token);
    if world.resource::<Delivery>().revision != revision {
        let (_, rows) = continuation::summary(world);
        // Metadata is private project intent. Only the public class is used to
        // filter an already-fetched index; no project facts leave the app.
        let records = continuation::records(world).unwrap_or_default();
        let classes = records
            .values()
            .filter(|r| r.state == "waiting")
            .map(|r| r.component.element_class.clone())
            .collect();
        let mut state = world.resource_mut::<Delivery>();
        state.classes = classes;
        state.revision = revision;
        if rows.is_empty() {
            state.force = false;
        }
    }
    let state = world.resource::<Delivery>();
    if !state.force && state.next.is_some_and(|t| Instant::now() < t) {
        return;
    }
    // Released Definition libraries appear automatically, so the check also
    // runs with no waiting component; it just polls less often.
    let Some(connection) = world
        .get_resource::<AgentCorpusConnection>()
        .filter(|c| !c.base_url.is_empty() && !c.trusted_public_keys.is_empty())
        .cloned()
    else {
        return;
    };
    let store = world
        .get_resource::<CurationReleaseStore>()
        .cloned()
        .unwrap_or_default();
    let classes = state.classes.clone();
    let mut installed = state.skipped.clone();
    if let Some(libraries) = world.get_resource::<DefinitionLibraryRegistry>() {
        for lib in libraries.list() {
            if let Some(r) =
                knowledge_cloud::installed_revision(world, "definition_library.v1", &lib.id.0)
            {
                installed.insert(r.content_hash);
            }
        }
    }
    let mut state = world.resource_mut::<Delivery>();
    state.next = Some(
        Instant::now()
            + Duration::from_secs(if classes.is_empty() {
                IDLE_POLL_SECONDS
            } else {
                WAITING_POLL_SECONDS
            }),
    );
    state.force = false;
    state.status = "Checking released components…".into();
    let (sender, receiver) = mpsc::channel();
    world.insert_resource(Pending {
        connection: connection.clone(),
        receiver: Mutex::new(receiver),
    });
    let job = async move {
        let index = knowledge_cloud::index(&connection, &store).await?;
        let mut assets = Vec::new();
        let mut skipped = Vec::new();
        let (entries, incomplete) = pending_libraries(&index, &installed, &classes);
        for entry in entries {
            let Some(id) = entry.asset["id"].as_str() else {
                continue;
            };
            let asset = knowledge_cloud::retrieve(
                &connection,
                &store,
                &AssetRequest {
                    asset_id: id.into(),
                    content_hash: entry.content_hash.clone(),
                },
            )
            .await?;
            if crate::plugins::model_api::missing_knowledge_tools(knowledge_cloud::required_tools(
                &asset,
            ))
            .is_empty()
            {
                assets.push(asset);
            } else {
                skipped.push(entry.content_hash.clone());
            }
        }
        Ok(Batch {
            index,
            assets,
            skipped,
            incomplete,
        })
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let failure = sender.clone();
        if let Err(e) = std::thread::Builder::new()
            .name("provisional-releases".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.block_on(job));
                let _ = sender.send(result);
            })
        {
            let _ = failure.send(Err(e.to_string()));
        }
    }
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_futures::spawn_local(async move {
        let _ = sender.send(job.await);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incomplete_release_discovery_blocks_automatic_selection() {
        let mut world = World::new();
        assert!(settled(&world));
        world.insert_resource(Delivery {
            incomplete: true,
            ..Default::default()
        });
        assert!(!settled(&world));
        world.resource_mut::<Delivery>().incomplete = false;
        assert!(settled(&world));
    }
}

#[cfg(test)]
mod library_selection_tests {
    use super::*;
    use serde_json::json;

    fn entry(id: &str, hash: &str, class: &str, kind: &str) -> knowledge_cloud::IndexEntry {
        knowledge_cloud::IndexEntry {
            content_hash: hash.into(),
            asset: json!({"id":id,"asset_kind":kind,"element_classes":[class]}),
            sequence: 0,
        }
    }
    fn index(entries: Vec<knowledge_cloud::IndexEntry>) -> Index {
        Index {
            schema: knowledge_cloud::SCHEMA.into(),
            epoch: 1,
            assets: entries,
            withdrawn_asset_ids: vec![],
            evaluation_scope: None,
            released: None,
        }
    }

    #[test]
    fn every_uninstalled_library_is_fetched_even_with_no_waiting_component() {
        let index = index(vec![
            entry("a", "h1", "window", "definition_library.v1"),
            entry("b", "h2", "door", "definition_library.v1"),
            entry("c", "h3", "door", "recipe.v1"),
        ]);
        let installed: BTreeSet<String> = ["h2".to_string()].into();
        let (entries, incomplete) = pending_libraries(&index, &installed, &BTreeSet::new());
        let ids: Vec<_> = entries.iter().map(|e| e.content_hash.as_str()).collect();
        assert_eq!(ids, ["h1"]);
        assert!(!incomplete);
    }

    #[test]
    fn waiting_classes_go_first_and_overflow_is_reported() {
        let mut entries: Vec<_> = (0..20)
            .map(|i| {
                entry(
                    &format!("x{i}"),
                    &format!("h{i}"),
                    "other",
                    "definition_library.v1",
                )
            })
            .collect();
        entries.push(entry("wanted", "hw", "window", "definition_library.v1"));
        let index = index(entries);
        let waiting: BTreeSet<String> = ["window".to_string()].into();
        let (picked, incomplete) = pending_libraries(&index, &BTreeSet::new(), &waiting);
        assert_eq!(picked.len(), MAX_LIBRARIES_PER_PASS);
        assert_eq!(picked[0].content_hash, "hw");
        assert!(incomplete);
    }
}
