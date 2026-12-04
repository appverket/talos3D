//! Definition and project metadata snapshots carried by the existing edit plan.
use super::*;
use crate::plugins::{
    modeling::{
        definition::{Definition, DefinitionId},
        definition_assets::DefinitionWorldExt,
    },
    persistence::ProjectExtensions,
};

#[derive(Debug, Clone, Serialize)]
pub struct DefinitionChange {
    pub id: DefinitionId,
    pub before: Option<Definition>,
    pub after: Option<Definition>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExtensionChange {
    pub key: String,
    pub before: Option<Value>,
    pub after: Option<Value>,
}

impl DefinitionChange {
    pub fn matches_before(&self, world: &World) -> bool {
        serde_json::to_value(world.definitions().get(&self.id)).ok()
            == serde_json::to_value(&self.before).ok()
    }
    pub(super) fn apply(&self, world: &mut World, undo: bool) {
        if let Some(definition) = if undo { &self.before } else { &self.after } {
            world.insert_definition(definition.clone());
        } else {
            world.remove_definition(&self.id);
        }
    }
}
impl ExtensionChange {
    pub fn matches_before(&self, world: &World) -> bool {
        world
            .get_resource::<ProjectExtensions>()
            .and_then(|v| v.0.get(&self.key))
            == self.before.as_ref()
    }
    pub(super) fn apply(&self, world: &mut World, undo: bool) {
        world.init_resource::<ProjectExtensions>();
        let mut extensions = world.resource_mut::<ProjectExtensions>();
        if let Some(value) = if undo { &self.before } else { &self.after } {
            extensions.0.insert(self.key.clone(), value.clone());
        } else {
            extensions.0.remove(&self.key);
        }
    }
}

pub(super) fn validate(
    world: &World,
    definitions: &[DefinitionChange],
    extensions: &[ExtensionChange],
) -> Result<(), PlanError> {
    let mut ids = BTreeSet::new();
    for change in definitions {
        if !ids.insert(&change.id.0)
            || !change.matches_before(world)
            || change
                .before
                .iter()
                .chain(change.after.iter())
                .any(|d| d.id != change.id)
        {
            return Err(PlanError::InvalidSnapshots(
                "Invalid Definition before/after identity".into(),
            ));
        }
    }
    let mut keys = BTreeSet::new();
    for change in extensions {
        if change.key.is_empty() || !keys.insert(&change.key) || !change.matches_before(world) {
            return Err(PlanError::InvalidSnapshots(
                "Invalid project metadata before/after identity".into(),
            ));
        }
    }
    Ok(())
}

/// Check only the explicitly used revisions, with no I/O or scene traversal.
pub(super) fn revisions_match(
    world: &World,
    revisions: &[crate::plugins::refinement::KnowledgeRevisionRef],
) -> bool {
    revisions.iter().all(|revision| {
        #[cfg(feature = "model-api")]
        {
            crate::plugins::knowledge_cloud::installed_revision(
                world,
                "definition_library.v1",
                &revision.asset_id,
            )
            .is_some_and(|current| {
                current.content_hash == revision.content_hash
                    && current.asset_id == revision.asset_id
            })
        }
        #[cfg(not(feature = "model-api"))]
        {
            let _ = (world, revision);
            false
        }
    })
}
