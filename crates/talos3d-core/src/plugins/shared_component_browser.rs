//! Human discovery of the same signed releases exposed by ordinary MCP.
//! One bounded request at a time; no network or asset decoding in the draw loop.
use super::{
    agent_skills::AgentCorpusConnection,
    curation::CurationReleaseStore,
    definition_browser::DefinitionsWindowState,
    knowledge_cloud::{self, AdmittedAsset, AssetRequest, Index},
};
use bevy::prelude::*;
use bevy_egui::egui;
use std::sync::{mpsc, Mutex};

#[derive(Clone, Debug)]
struct Entry {
    request: AssetRequest,
    title: String,
    description: String,
}
#[derive(Clone, Debug)]
enum Request {
    Refresh,
    Browse(AssetRequest),
}
#[derive(Clone, Debug, Default)]
pub struct CatalogView {
    pub visible: bool,
    query: String,
    entries: Vec<Entry>,
    filtered: Vec<usize>,
    request: Option<Request>,
    busy: bool,
    status: String,
}
impl CatalogView {
    pub fn open(&mut self) {
        self.visible = true;
        if !self.busy {
            self.request = Some(Request::Refresh);
        }
    }

    fn filter(&mut self) {
        let query = self.query.to_lowercase();
        self.filtered = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                format!("{} {}", e.title, e.description)
                    .to_lowercase()
                    .contains(&query)
            })
            .map(|(i, _)| i)
            .collect();
    }
    fn set_index(&mut self, index: &Index) {
        self.entries = index
            .assets
            .iter()
            .filter(|e| e.asset["asset_kind"] == "definition_library.v1")
            .filter_map(|e| {
                Some(Entry {
                    request: AssetRequest {
                        asset_id: e.asset["id"].as_str()?.into(),
                        content_hash: e.content_hash.clone(),
                    },
                    title: e.asset["title"]
                        .as_str()
                        .unwrap_or("Component library")
                        .into(),
                    description: e.asset["summary"].as_str().unwrap_or_default().into(),
                })
            })
            .collect();
        self.entries.sort_by(|a, b| a.title.cmp(&b.title));
        self.filter();
        self.status = if self.entries.is_empty() {
            "No released component libraries are available yet.".into()
        } else {
            format!(
                "{} released libraries. Browse a library, then choose Add to project.",
                self.entries.len()
            )
        };
    }
}

enum Outcome {
    Index(Index),
    Asset(AdmittedAsset),
}
#[derive(Resource)]
struct Pending {
    // Kept private: never put credentials in debug output, UI, commands or project data.
    connection: AgentCorpusConnection,
    receiver: Mutex<mpsc::Receiver<Result<Outcome, String>>>,
}
fn same_connection(a: &AgentCorpusConnection, b: &AgentCorpusConnection) -> bool {
    a.base_url == b.base_url
        && a.trusted_public_keys == b.trusted_public_keys
        && a.bearer_token == b.bearer_token
}

/// Poll a single channel, or start an explicit UI request. No project mutation.
pub fn update(world: &mut World) {
    if let Some(pending) = world.get_resource::<Pending>() {
        let result = pending.receiver.lock().unwrap().try_recv();
        let result = match result {
            Ok(value) => value,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("Component library request ended unexpectedly. Try Refresh.".into())
            }
        };
        let pending = world.remove_resource::<Pending>().unwrap();
        let result = if world
            .get_resource::<AgentCorpusConnection>()
            .is_some_and(|c| same_connection(c, &pending.connection))
        {
            result
        } else {
            Err("Account or corpus connection changed. Refresh the shared library.".into())
        };
        let result = match result {
            Ok(Outcome::Index(index)) => {
                knowledge_cloud::reconcile(world, &index);
                world
                    .resource_mut::<DefinitionsWindowState>()
                    .shared_catalog
                    .set_index(&index);
                Ok(None)
            }
            Ok(Outcome::Asset(asset)) => {
                let missing = super::model_api::missing_knowledge_tools(
                    knowledge_cloud::required_tools(&asset),
                );
                if missing.is_empty() {
                    knowledge_cloud::install(world, asset).map(Some)
                } else {
                    Err(
                        "This library requires capabilities unavailable in this app version."
                            .into(),
                    )
                }
            }
            Err(error) => Err(error),
        };
        let mut browser = world.resource_mut::<DefinitionsWindowState>();
        browser.shared_catalog.busy = false;
        match result {
            Ok(Some(receipt)) => {
                browser.selected_library_id = receipt["runtime_id"].as_str().map(str::to_string);
                browser.selected_definition_id = None;
                browser.source_manually_selected = true;
                browser.shared_catalog.visible = false;
                browser.shared_catalog.status =
                    "Library ready to browse. Choose a component and Add to project.".into();
            }
            Ok(None) => {}
            Err(error) => browser.shared_catalog.status = error,
        }
        return;
    }
    let Some(request) = world
        .get_resource_mut::<DefinitionsWindowState>()
        .and_then(|mut s| s.shared_catalog.request.take())
    else {
        return;
    };
    let connection = world
        .get_resource::<AgentCorpusConnection>()
        .cloned()
        .unwrap_or_default();
    let store = world
        .get_resource::<CurationReleaseStore>()
        .cloned()
        .unwrap_or_default();
    let (sender, receiver) = mpsc::channel();
    world.insert_resource(Pending {
        connection: connection.clone(),
        receiver: Mutex::new(receiver),
    });
    let mut state = world.resource_mut::<DefinitionsWindowState>();
    state.shared_catalog.busy = true;
    state.shared_catalog.status = "Loading shared library…".into();
    let job = async move {
        match request {
            Request::Refresh => knowledge_cloud::index(&connection, &store)
                .await
                .map(Outcome::Index),
            Request::Browse(request) => knowledge_cloud::retrieve(&connection, &store, &request)
                .await
                .map(Outcome::Asset)
                .map_err(String::from),
        }
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let failure = sender.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("component-library".into())
            .spawn(move || {
                let result = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime.block_on(job),
                    Err(_) => Err("Could not start component library connection".into()),
                };
                let _ = sender.send(result);
            })
        {
            let _ = failure.send(Err(format!(
                "Could not start component library request: {error}"
            )));
        }
    }
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_futures::spawn_local(async move {
        let _ = sender.send(job.await);
    });
}

pub fn draw(ctx: &egui::Context, view: &mut CatalogView) {
    if !view.visible {
        return;
    }
    let mut open = true;
    egui::Window::new("Shared component library").id(egui::Id::new("shared_component_catalog"))
        .open(&mut open).default_size(egui::vec2(640.0, 420.0)).show(ctx, |ui| {
            ui.label("Released components are available to everyone with library access. Adding a component to your project is a separate choice.");
            ui.horizontal(|ui| {
                if ui.add_enabled(!view.busy, egui::Button::new("Refresh")).clicked() { view.request = Some(Request::Refresh); }
                if view.busy { ui.spinner(); }
                if ui.text_edit_singleline(&mut view.query).changed() { view.filter(); }
            });
            ui.label(&view.status);
            ui.separator();
            egui::ScrollArea::vertical().max_height(350.0).show_rows(ui, 62.0, view.filtered.len(), |ui, range| {
                for row in range {
                    let entry = &view.entries[view.filtered[row]];
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!view.busy, egui::Button::new("Browse components")).clicked() {
                            view.request = Some(Request::Browse(entry.request.clone()));
                        }
                        ui.label(&entry.title).on_hover_text(&entry.description);
                    });
                    ui.separator();
                }
            });
        });
    view.visible = open;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn shared_component_catalog_uses_released_index_contract_and_filters_without_importing() {
        let mut view = CatalogView::default();
        let mut index = Index {
            schema: knowledge_cloud::SCHEMA.into(),
            epoch: 1,
            withdrawn_asset_ids: vec![],
            evaluation_scope: None,
            released: Some(true),
            assets: vec![
                knowledge_cloud::IndexEntry {
                    content_hash: "a".repeat(64),
                    sequence: 1,
                    asset: json!({"id":"unit.library", "asset_kind":"definition_library.v1", "title":"Synthetic shapes", "summary":"Unit fixture"}),
                },
                knowledge_cloud::IndexEntry {
                    content_hash: "b".repeat(64),
                    sequence: 1,
                    asset: json!({"id":"unit.passage", "asset_kind":"corpus_passage.v1", "title":"Reference"}),
                },
            ],
        };
        view.set_index(&index);
        assert_eq!(view.entries.len(), 1);
        assert_eq!(view.entries[0].request.asset_id, "unit.library");
        assert_eq!(view.filtered, vec![0]);
        view.query = "fixture".into();
        view.filter();
        assert_eq!(view.filtered, vec![0]);
        view.query = "reference".into();
        view.filter();
        assert!(view.filtered.is_empty());
        index.assets.clear();
        view.set_index(&index);
        assert!(view.entries.is_empty());
    }
    #[test]
    fn shared_component_catalog_discards_results_after_account_change() {
        let mut world = World::new();
        world.init_resource::<DefinitionsWindowState>();
        world.insert_resource(AgentCorpusConnection {
            base_url: "https://new.invalid".into(),
            ..Default::default()
        });
        let (sender, receiver) = mpsc::channel();
        world.insert_resource(Pending {
            connection: AgentCorpusConnection::default(),
            receiver: Mutex::new(receiver),
        });
        sender.send(Err("Old account request".into())).unwrap();
        update(&mut world);
        assert!(world
            .resource::<DefinitionsWindowState>()
            .shared_catalog
            .status
            .contains("connection changed"));
        assert!(!world.contains_resource::<Pending>());
    }
}
