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
}
struct Batch {
    index: Index,
    assets: Vec<AdmittedAsset>,
    incomplete: bool,
}
#[derive(Resource)]
struct Pending {
    connection: AgentCorpusConnection,
    receiver: Mutex<mpsc::Receiver<Result<Batch, String>>>,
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
        state.accepted_connection = None;
        state.incomplete = true;
        state.force = true;
    }
    if let Some(asset) = world.resource_mut::<Delivery>().assets.pop_front() {
        let result = knowledge_cloud::install(world, asset);
        world.resource_mut::<Delivery>().status = match result {
            Ok(_) => "Released component cached; checking current intent.".into(),
            Err(e) => e,
        };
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
                state.incomplete = batch.incomplete;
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
    if state.classes.is_empty() || (!state.force && state.next.is_some_and(|t| Instant::now() < t))
    {
        return;
    }
    let Some(connection) = world.get_resource::<AgentCorpusConnection>().cloned() else {
        return;
    };
    let store = world
        .get_resource::<CurationReleaseStore>()
        .cloned()
        .unwrap_or_default();
    let classes = state.classes.clone();
    let mut installed = BTreeSet::new();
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
    state.next = Some(Instant::now() + Duration::from_secs(30));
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
        let entries: Vec<_> = index
            .assets
            .iter()
            .filter(|e| {
                e.asset["asset_kind"] == "definition_library.v1"
                    && !installed.contains(&e.content_hash)
            })
            .filter(|e| {
                e.asset["element_classes"].as_array().is_none_or(|a| {
                    a.iter()
                        .any(|c| c.as_str().is_some_and(|c| classes.contains(c)))
                })
            })
            .collect();
        let incomplete = entries.len() > 16;
        for entry in entries.into_iter().take(16) {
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
            }
        }
        Ok(Batch {
            index,
            assets,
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
