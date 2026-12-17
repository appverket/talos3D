//! GPU hidden-line presentation of model linework in the Drafting workspace.
//!
//! The exact CPU projector in [`super::capture`] tests every edge against every
//! scene triangle. That is the right tool for export, but it is far too slow to
//! re-run on every pan and zoom. Live Drafting instead draws each subject
//! mesh's feature edges as a retained Bevy [`Gizmo`] whose lines are
//! depth-tested against the paper-fill surfaces already in the depth buffer:
//! the GPU performs hidden-line removal per pixel.
//!
//! Work is bounded at the right owners:
//! - one [`GizmoAsset`] per distinct source mesh asset, built once and shared
//!   by every instance that renders that mesh (dropped when the asset changes);
//! - one child [`Gizmo`] per subject entity, following the parent transform
//!   through the ordinary hierarchy, so moving an instance rebuilds nothing;
//! - subject selection reruns only on model/scope invalidation, never on
//!   camera motion.
//!
//! Draft scoping matches export: meshes outside the active Draft's members
//! neither draw edges nor occlude, because they are moved onto a render layer
//! no camera renders while Drafting is active.

use std::collections::{HashMap, HashSet};

use bevy::{
    asset::{AssetEvent, AssetId},
    camera::visibility::RenderLayers,
    ecs::message::{MessageCursor, Messages},
    gizmos::{config::GizmoLineConfig, retained::Gizmo, GizmoAsset},
    prelude::*,
};

use crate::{
    plugins::{
        drafting::DraftingWorkspaceState, identity::ElementId,
        modeling::occurrence::GeneratedOccurrencePart, render_pipeline::surface_mesh_feature_edges,
    },
    time::Instant,
};

use super::capture::{active_draft_members, drawing_scene_subjects};

/// Render layer no camera renders. Draft-scoped-out meshes live here while
/// Drafting is active and get their original layers back afterwards.
pub(crate) const DRAFT_SCOPE_EXCLUDED_LAYER: usize = 31;

/// Pixel width of live model edges (matches the DrawingScene gizmo group).
const LIVE_EDGE_WIDTH_PX: f32 = 1.5;
/// Pulls coplanar edges just in front of the surface they bound so they win
/// the depth test against it, without showing through nearer geometry.
const LIVE_EDGE_DEPTH_BIAS: f32 = -0.0015;

/// Presentation-only child carrying a subject mesh's edges.
#[derive(Component)]
pub(crate) struct LiveModelEdges;

#[derive(Debug, Clone, Copy)]
struct EdgeOverlay {
    child: Entity,
    mesh: AssetId<Mesh>,
}

/// Inspectable evidence that live edges are invalidation-bounded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiveModelEdgeStats {
    pub sync_count: u64,
    pub last_sync_micros: u64,
    pub overlay_count: usize,
    pub cached_asset_count: usize,
    pub assets_built_total: u64,
    pub scoped_out_count: usize,
}

/// Transient GPU edge state. Never persisted.
#[derive(Resource)]
pub struct DrawingSceneLiveEdges {
    dirty: bool,
    assets: HashMap<AssetId<Mesh>, Option<Handle<GizmoAsset>>>,
    overlays: HashMap<Entity, EdgeOverlay>,
    scoped_out: HashMap<Entity, Option<RenderLayers>>,
    stats: LiveModelEdgeStats,
}

impl Default for DrawingSceneLiveEdges {
    fn default() -> Self {
        Self {
            dirty: true,
            assets: HashMap::new(),
            overlays: HashMap::new(),
            scoped_out: HashMap::new(),
            stats: LiveModelEdgeStats::default(),
        }
    }
}

impl DrawingSceneLiveEdges {
    pub(crate) fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    #[must_use]
    pub fn stats(&self) -> LiveModelEdgeStats {
        self.stats
    }
}

pub(crate) fn sync_live_model_edges(
    world: &mut World,
    mut mesh_cursor: Local<MessageCursor<AssetEvent<Mesh>>>,
) {
    // Drop cached edge assets whose source mesh changed or disappeared, and
    // treat that as a subject invalidation for the entities using it.
    let stale: Vec<AssetId<Mesh>> = world
        .get_resource::<Messages<AssetEvent<Mesh>>>()
        .map(|messages| {
            mesh_cursor
                .read(messages)
                .filter_map(|event| match event {
                    AssetEvent::Modified { id } | AssetEvent::Removed { id } => Some(*id),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();

    let active = world
        .get_resource::<DraftingWorkspaceState>()
        .is_some_and(DraftingWorkspaceState::is_active);
    let Some(mut state) = world.remove_resource::<DrawingSceneLiveEdges>() else {
        return;
    };
    for id in &stale {
        if state.assets.remove(id).is_some() {
            state.dirty = true;
        }
    }

    if !active {
        if !state.overlays.is_empty() || !state.scoped_out.is_empty() || !state.assets.is_empty() {
            teardown(world, &mut state);
        }
        // Re-entry must resynchronise from scratch.
        state.dirty = true;
        world.insert_resource(state);
        return;
    }
    if !state.dirty {
        world.insert_resource(state);
        return;
    }

    let started = Instant::now();
    sync_subjects(world, &mut state);
    sync_scope(world, &mut state);
    state.dirty = false;
    state.stats.sync_count = state.stats.sync_count.saturating_add(1);
    state.stats.last_sync_micros = started.elapsed().as_micros().min(u64::MAX as u128) as u64;
    state.stats.overlay_count = state.overlays.len();
    state.stats.cached_asset_count = state.assets.values().flatten().count();
    state.stats.scoped_out_count = state.scoped_out.len();
    world.insert_resource(state);
}

fn sync_subjects(world: &mut World, state: &mut DrawingSceneLiveEdges) {
    let desired: HashMap<Entity, Handle<Mesh>> = drawing_scene_subjects(world)
        .into_iter()
        .map(|(_, subject)| (subject.entity, subject.mesh_handle))
        .collect();

    // Remove overlays no longer wanted, or whose mesh identity changed.
    let removals: Vec<Entity> = state
        .overlays
        .iter()
        .filter(|(entity, overlay)| {
            desired
                .get(*entity)
                .is_none_or(|mesh| mesh.id() != overlay.mesh)
                || !state.assets.contains_key(&overlay.mesh)
        })
        .map(|(entity, _)| *entity)
        .collect();
    for entity in removals {
        if let Some(overlay) = state.overlays.remove(&entity) {
            despawn_if_present(world, overlay.child);
        }
    }

    for (entity, mesh) in desired {
        if state.overlays.contains_key(&entity) {
            continue;
        }
        let Some(asset) = edge_asset(world, state, &mesh) else {
            continue;
        };
        let child = world
            .spawn((
                LiveModelEdges,
                Gizmo {
                    handle: asset,
                    line_config: GizmoLineConfig {
                        width: LIVE_EDGE_WIDTH_PX,
                        ..default()
                    },
                    depth_bias: LIVE_EDGE_DEPTH_BIAS,
                },
                Transform::IDENTITY,
                ChildOf(entity),
            ))
            .id();
        state.overlays.insert(
            entity,
            EdgeOverlay {
                child,
                mesh: mesh.id(),
            },
        );
    }
}

/// One shared edge asset per source mesh. A mesh with no feature edges is
/// cached as `None` so it is not re-scanned on every sync.
fn edge_asset(
    world: &mut World,
    state: &mut DrawingSceneLiveEdges,
    mesh: &Handle<Mesh>,
) -> Option<Handle<GizmoAsset>> {
    if let Some(cached) = state.assets.get(&mesh.id()) {
        return cached.clone();
    }
    let segments = world
        .get_resource::<Assets<Mesh>>()?
        .get(mesh)
        .and_then(surface_mesh_feature_edges);
    let handle = segments.map(|segments| {
        let mut asset = GizmoAsset::new();
        for (a, b) in segments {
            asset.line(Vec3::from(a), Vec3::from(b), Color::BLACK);
        }
        state.stats.assets_built_total = state.stats.assets_built_total.saturating_add(1);
        world.resource_mut::<Assets<GizmoAsset>>().add(asset)
    });
    state.assets.insert(mesh.id(), handle.clone());
    handle
}

/// Hide meshes outside the active Draft from every camera so they neither
/// draw nor occlude, matching export's member-scoped projection.
fn sync_scope(world: &mut World, state: &mut DrawingSceneLiveEdges) {
    let members = active_draft_members(world);
    let out_of_scope: HashSet<Entity> = match &members {
        None => HashSet::new(),
        Some(members) => {
            let mut query = world.query_filtered::<(
                Entity,
                Option<&ElementId>,
                Option<&GeneratedOccurrencePart>,
            ), (With<Mesh3d>, Without<LiveModelEdges>)>();
            query
                .iter(world)
                .filter_map(|(entity, id, part)| {
                    let owner = part.map(|part| part.owner).or(id.copied())?;
                    (!members.contains(&owner)).then_some(entity)
                })
                .collect()
        }
    };

    let restore: Vec<Entity> = state
        .scoped_out
        .keys()
        .filter(|entity| !out_of_scope.contains(*entity))
        .copied()
        .collect();
    for entity in restore {
        if let Some(original) = state.scoped_out.remove(&entity) {
            restore_layers(world, entity, original);
        }
    }
    let excluded = RenderLayers::layer(DRAFT_SCOPE_EXCLUDED_LAYER);
    for entity in out_of_scope {
        if state.scoped_out.contains_key(&entity) {
            continue;
        }
        let Ok(mut entity_mut) = world.get_entity_mut(entity) else {
            continue;
        };
        let original = entity_mut.get::<RenderLayers>().cloned();
        entity_mut.insert(excluded.clone());
        state.scoped_out.insert(entity, original);
    }
}

fn teardown(world: &mut World, state: &mut DrawingSceneLiveEdges) {
    for (_, overlay) in state.overlays.drain() {
        despawn_if_present(world, overlay.child);
    }
    for (entity, original) in state.scoped_out.drain().collect::<Vec<_>>() {
        restore_layers(world, entity, original);
    }
    if let Some(mut assets) = world.get_resource_mut::<Assets<GizmoAsset>>() {
        for handle in state.assets.drain().filter_map(|(_, handle)| handle) {
            assets.remove(&handle);
        }
    }
    state.assets.clear();
    state.stats.overlay_count = 0;
    state.stats.cached_asset_count = 0;
    state.stats.scoped_out_count = 0;
}

fn restore_layers(world: &mut World, entity: Entity, original: Option<RenderLayers>) {
    let Ok(mut entity_mut) = world.get_entity_mut(entity) else {
        return;
    };
    match original {
        Some(layers) => {
            entity_mut.insert(layers);
        }
        None => {
            entity_mut.remove::<RenderLayers>();
        }
    }
}

fn despawn_if_present(world: &mut World, entity: Entity) {
    if let Ok(entity_mut) = world.get_entity_mut(entity) {
        entity_mut.despawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        capability_registry::CapabilityRegistry,
        plugins::{
            camera::CameraControlsState,
            document_properties::DocumentProperties,
            drafting::{
                workspace::execute_toggle_drafting_workspace, DraftNode, DraftingVisibility,
            },
            modeling::{
                definition::DefinitionId,
                occurrence::{OccurrenceFactory, OccurrenceIdentity},
            },
            render_pipeline::RenderSettings,
        },
    };
    use serde_json::json;

    /// Two occurrences, each with two parts, all sharing one cube mesh.
    fn test_app() -> App {
        let mut app = App::new();
        let mut meshes = Assets::<Mesh>::default();
        let cube = meshes.add(Cuboid::new(0.5, 1.0, 0.5));
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(OccurrenceFactory);
        app.insert_resource(meshes)
            .insert_resource(registry)
            .insert_resource(DocumentProperties::default())
            .init_resource::<Assets<GizmoAsset>>()
            .init_resource::<DraftingWorkspaceState>()
            .init_resource::<DraftingVisibility>()
            .init_resource::<RenderSettings>()
            .insert_resource(CameraControlsState::default())
            .init_resource::<DrawingSceneLiveEdges>()
            .add_systems(Update, sync_live_model_edges);
        let definition_id = DefinitionId("test.compound".into());
        for owner in [ElementId(50), ElementId(51)] {
            app.world_mut()
                .spawn((owner, OccurrenceIdentity::new(definition_id.clone(), 1)));
            for (slot, x) in [("left", -1.0), ("right", 1.0)] {
                app.world_mut().spawn((
                    GeneratedOccurrencePart {
                        owner,
                        slot_path: slot.into(),
                        definition_id: definition_id.clone(),
                    },
                    Mesh3d(cube.clone()),
                    GlobalTransform::from_translation(Vec3::new(x, 0.0, owner.0 as f32)),
                    Visibility::Visible,
                ));
            }
        }
        app
    }

    fn set_drafting(app: &mut App, enabled: bool) {
        execute_toggle_drafting_workspace(app.world_mut(), &json!({ "enabled": enabled }))
            .expect("toggle Drafting");
    }

    fn edge_children(app: &mut App) -> Vec<(Entity, Entity)> {
        let mut query = app
            .world_mut()
            .query_filtered::<(Entity, &ChildOf), (With<LiveModelEdges>, With<Gizmo>)>();
        query
            .iter(app.world())
            .map(|(child, parent)| (child, parent.parent()))
            .collect()
    }

    #[test]
    fn entering_drafting_presents_shared_gpu_edges_per_subject() {
        let mut app = test_app();
        set_drafting(&mut app, true);
        app.update();

        assert_eq!(edge_children(&mut app).len(), 4);
        let stats = app.world().resource::<DrawingSceneLiveEdges>().stats();
        assert_eq!(stats.overlay_count, 4);
        assert_eq!(
            stats.assets_built_total, 1,
            "instances of one mesh share one edge asset"
        );
        assert_eq!(stats.sync_count, 1);
        assert_eq!(stats.scoped_out_count, 0);
    }

    #[test]
    fn idle_frames_do_not_resynchronise_edges() {
        let mut app = test_app();
        set_drafting(&mut app, true);
        app.update();
        for _ in 0..5 {
            app.update();
        }
        let stats = app.world().resource::<DrawingSceneLiveEdges>().stats();
        assert_eq!(stats.sync_count, 1);
        assert_eq!(stats.assets_built_total, 1);
    }

    #[test]
    fn draft_scope_hides_non_members_and_exit_restores_everything() {
        let mut app = test_app();
        let mut draft = DraftNode::new("Scoped");
        draft.members = vec![ElementId(50)];
        app.world_mut().spawn((ElementId(1), draft));
        app.world_mut()
            .resource_mut::<DraftingWorkspaceState>()
            .select_draft(Some(ElementId(1)));
        set_drafting(&mut app, true);
        app.update();

        let children = edge_children(&mut app);
        assert_eq!(children.len(), 2);
        for (_, parent) in &children {
            let part = app
                .world()
                .get::<GeneratedOccurrencePart>(*parent)
                .expect("edge parent is a part");
            assert_eq!(part.owner, ElementId(50));
        }
        let excluded = RenderLayers::layer(DRAFT_SCOPE_EXCLUDED_LAYER);
        let mut parts = app
            .world_mut()
            .query::<(&GeneratedOccurrencePart, Option<&RenderLayers>)>();
        for (part, layers) in parts.iter(app.world()) {
            if part.owner == ElementId(51) {
                assert_eq!(layers, Some(&excluded), "non-member must not occlude");
            } else {
                assert_eq!(layers, None);
            }
        }

        set_drafting(&mut app, false);
        app.update();
        assert!(edge_children(&mut app).is_empty());
        let mut layers = app
            .world_mut()
            .query_filtered::<&RenderLayers, With<GeneratedOccurrencePart>>();
        assert_eq!(layers.iter(app.world()).count(), 0);
        assert_eq!(
            app.world().resource::<Assets<GizmoAsset>>().iter().count(),
            0,
            "edge assets are released when Drafting exits"
        );
    }

    #[test]
    fn model_invalidation_rebuilds_only_changed_mesh_assets() {
        let mut app = test_app();
        set_drafting(&mut app, true);
        app.update();
        // A transform-only edit re-selects subjects but reuses the edge asset.
        app.world_mut()
            .resource_mut::<DrawingSceneLiveEdges>()
            .mark_dirty();
        app.update();
        let stats = app.world().resource::<DrawingSceneLiveEdges>().stats();
        assert_eq!(stats.sync_count, 2);
        assert_eq!(stats.assets_built_total, 1);
        assert_eq!(edge_children(&mut app).len(), 4);
    }
}
