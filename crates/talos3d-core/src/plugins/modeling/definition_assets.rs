//! Native Bevy storage for reusable Definitions.
//!
//! `Assets<Definition>` owns live content. The index owns strong handles for the
//! document/library lifetime; occurrences own additional handles for their own
//! lifetime. Stable Definition IDs, never process-local handles, cross the
//! persistence/history boundary. Detached registries are transaction snapshots.

use bevy::{ecs::system::SystemParam, prelude::*};
use std::collections::HashMap;

use super::definition::{Definition, DefinitionId, DefinitionLookup, DefinitionSnapshot};
use crate::plugins::registry_generation::RegistryGeneration;

#[derive(Resource, Default)]
pub struct DefinitionIndex {
    handles: HashMap<DefinitionId, Handle<Definition>>,
    generation: RegistryGeneration,
}

/// Borrowed, zero-copy access to the live asset collection.
pub struct DefinitionView<'a> {
    index: &'a DefinitionIndex,
    assets: &'a Assets<Definition>,
}

impl<'a> DefinitionView<'a> {
    pub fn get(&self, id: &DefinitionId) -> Option<&'a Definition> {
        self.assets.get(self.index.handles.get(id)?)
    }
    pub fn list(&self) -> Vec<&'a Definition> {
        self.index
            .handles
            .values()
            .filter_map(|h| self.assets.get(h))
            .collect()
    }
    pub fn handle(&self, id: &DefinitionId) -> Option<Handle<Definition>> {
        self.index.handles.get(id).cloned()
    }
}

impl DefinitionLookup for DefinitionView<'_> {
    fn handle(&self, id: &DefinitionId) -> Option<Handle<Definition>> {
        self.handle(id)
    }
    fn get(&self, id: &DefinitionId) -> Option<&Definition> {
        self.assets.get(self.index.handles.get(id)?)
    }
    fn list(&self) -> Vec<&Definition> {
        self.index
            .handles
            .values()
            .filter_map(|h| self.assets.get(h))
            .collect()
    }
    fn generation(&self) -> RegistryGeneration {
        self.index.generation
    }
}

/// Read-only scheduler access, with Bevy tracking both resource dependencies.
#[derive(SystemParam)]
pub struct DefinitionRead<'w> {
    index: Res<'w, DefinitionIndex>,
    assets: Res<'w, Assets<Definition>>,
}

impl DefinitionLookup for DefinitionRead<'_> {
    fn handle(&self, id: &DefinitionId) -> Option<Handle<Definition>> {
        self.index.handles.get(id).cloned()
    }
    fn get(&self, id: &DefinitionId) -> Option<&Definition> {
        self.assets.get(self.index.handles.get(id)?)
    }
    fn list(&self) -> Vec<&Definition> {
        self.index
            .handles
            .values()
            .filter_map(|h| self.assets.get(h))
            .collect()
    }
    fn generation(&self) -> RegistryGeneration {
        self.index.generation
    }
}

pub trait DefinitionWorldExt {
    fn init_definitions(&mut self);
    fn definition_scope<R>(&mut self, f: impl FnOnce(&mut World, DefinitionView<'_>) -> R) -> R;
    fn definitions(&self) -> DefinitionView<'_>;
    fn try_definitions(&self) -> Option<DefinitionView<'_>>;
    fn insert_definition(&mut self, definition: Definition);
    fn remove_definition(&mut self, id: &DefinitionId) -> Option<Definition>;
    fn replace_definitions(&mut self, snapshot: DefinitionSnapshot);
}

impl DefinitionWorldExt for World {
    fn definition_scope<R>(&mut self, f: impl FnOnce(&mut World, DefinitionView<'_>) -> R) -> R {
        self.resource_scope(|world, index: Mut<DefinitionIndex>| {
            world.resource_scope(|world, assets: Mut<Assets<Definition>>| {
                f(
                    world,
                    DefinitionView {
                        index: &index,
                        assets: &assets,
                    },
                )
            })
        })
    }

    fn init_definitions(&mut self) {
        self.init_resource::<Assets<Definition>>();
        self.init_resource::<DefinitionIndex>();
        self.init_resource::<super::occurrence::ChangedDefinitions>();
    }
    fn definitions(&self) -> DefinitionView<'_> {
        self.try_definitions()
            .expect("Definition asset storage is not initialized")
    }
    fn try_definitions(&self) -> Option<DefinitionView<'_>> {
        Some(DefinitionView {
            index: self.get_resource::<DefinitionIndex>()?,
            assets: self.get_resource::<Assets<Definition>>()?,
        })
    }
    fn insert_definition(&mut self, definition: Definition) {
        self.init_definitions();
        let changed_id = definition.id.clone();
        self.resource_scope(|world, mut index: Mut<DefinitionIndex>| {
            let mut assets = world.resource_mut::<Assets<Definition>>();
            if let Some(handle) = index.handles.get(&definition.id) {
                // Preserve identity on authored edits. Asset events are emitted by
                // Bevy; consumers retain valid handles through undo and redo.
                assets
                    .insert(handle.id(), definition)
                    .expect("live indexed Definition handle");
            } else {
                let id = definition.id.clone();
                index.handles.insert(id, assets.add(definition));
            }
            index.generation.bump();
        });
        self.resource_mut::<super::occurrence::ChangedDefinitions>()
            .mark_changed(changed_id);
    }
    fn remove_definition(&mut self, id: &DefinitionId) -> Option<Definition> {
        self.init_definitions();
        let removed = self.resource_scope(|world, mut index: Mut<DefinitionIndex>| {
            let handle = index.handles.remove(id)?;
            index.generation.bump();
            // Never forcibly remove an asset still referenced by an occurrence.
            // Bevy collects it after its final strong handle is dropped.
            world.resource::<Assets<Definition>>().get(&handle).cloned()
        });
        if removed.is_some() {
            self.resource_mut::<super::occurrence::ChangedDefinitions>()
                .mark_changed(id.clone());
        }
        removed
    }
    fn replace_definitions(&mut self, snapshot: DefinitionSnapshot) {
        self.init_definitions();
        self.insert_resource(DefinitionIndex::default());
        for definition in snapshot.into_definitions() {
            self.insert_definition(definition);
        }
    }
}

/// A runtime binding only. OccurrenceIdentity remains the stable authored
/// identity used by commands, history, MCP and project files.
#[derive(Component, Clone, Debug)]
pub struct OccurrenceDefinition(pub Handle<Definition>);

pub trait DefinitionAppExt {
    fn init_definitions(&mut self) -> &mut Self;
    fn replace_definitions(&mut self, snapshot: DefinitionSnapshot) -> &mut Self;
}
impl DefinitionAppExt for App {
    fn replace_definitions(&mut self, snapshot: DefinitionSnapshot) -> &mut Self {
        self.world_mut().replace_definitions(snapshot);
        self
    }
    fn init_definitions(&mut self) -> &mut Self {
        self.world_mut().init_definitions();
        self
    }
}

#[cfg(test)]
mod tests {
    use super::super::definition::{
        DefinitionBody, DefinitionKind, DefinitionVisibility, Interface,
    };
    use super::*;

    fn fixture() -> Definition {
        Definition {
            semantic_references: Default::default(),
            id: DefinitionId("fixture.native-asset".into()),
            base_definition_id: None,
            name: "Native asset fixture".into(),
            definition_kind: DefinitionKind::Solid,
            definition_version: 1,
            interface: Interface::default(),
            body: DefinitionBody::default(),
            material_assignment: None,
            visibility: DefinitionVisibility::PublicRoot,
            domain_data: serde_json::json!({"opaque_semantics": {"source": "fixture", "value": 17}}),
        }
    }

    #[test]
    fn live_edit_preserves_handle_and_detached_snapshot_isolation() {
        let mut world = World::new();
        let definition = fixture();
        world.insert_definition(definition.clone());
        let handle = world.definitions().handle(&definition.id).unwrap();
        let snapshot = world.definitions().snapshot();
        let mut edited = definition.clone();
        edited.definition_version += 1;
        edited.name = "Edited asset".into();
        world.insert_definition(edited);
        assert_eq!(
            world.definitions().handle(&definition.id).unwrap().id(),
            handle.id()
        );
        assert_eq!(world.resource::<Assets<Definition>>().len(), 1);
        assert_eq!(
            world
                .resource::<Assets<Definition>>()
                .get(&handle)
                .unwrap()
                .definition_version,
            2
        );
        assert_eq!(snapshot.get(&definition.id).unwrap().definition_version, 1);
        assert_eq!(
            world.definitions().get(&definition.id).unwrap().domain_data,
            definition.domain_data
        );
    }

    #[test]
    fn saved_snapshot_preserves_authored_data_without_runtime_handles() {
        let mut original = DefinitionSnapshot::default();
        original.insert(fixture());
        let encoded = serde_json::to_value(&original).unwrap();
        let mut world = World::new();
        world.replace_definitions(serde_json::from_value(encoded.clone()).unwrap());
        assert_eq!(
            serde_json::to_value(world.definitions().snapshot()).unwrap(),
            encoded
        );
    }

    #[test]
    fn unindexing_does_not_destroy_an_asset_still_owned_by_an_occurrence() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Definition>();
        let definition = fixture();
        app.world_mut().insert_definition(definition.clone());
        let handle = app.world().definitions().handle(&definition.id).unwrap();
        let id = handle.id();
        let entity = app.world_mut().spawn(OccurrenceDefinition(handle)).id();
        app.world_mut().remove_definition(&definition.id).unwrap();
        for _ in 0..3 {
            app.update();
        }
        assert!(app.world().resource::<Assets<Definition>>().contains(id));
        assert!(app.world().definitions().get(&definition.id).is_none());
        app.world_mut().despawn(entity);
        for _ in 0..3 {
            app.update();
        }
        assert!(!app.world().resource::<Assets<Definition>>().contains(id));
    }
}
