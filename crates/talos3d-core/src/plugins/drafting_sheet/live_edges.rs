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
//! Clip planes (authored sections and the Floor Plan cut) apply to edges as
//! they do to surfaces. Each instance is classified once per plane-set or
//! transform change against its edge bounds: wholly visible instances keep the
//! shared asset, wholly clipped ones draw nothing, and only instances the cut
//! crosses get their own clipped asset. Camera motion never reaches this.
//!
//! Draft scoping matches export: meshes outside the active Draft's members
//! neither draw edges nor occlude, because they are moved onto a render layer
//! no camera renders while Drafting is active.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use bevy::{
    asset::{AssetEvent, AssetId},
    camera::visibility::RenderLayers,
    ecs::message::{MessageCursor, Messages},
    gizmos::{config::GizmoLineConfig, retained::Gizmo, GizmoAsset},
    prelude::*,
};

use crate::{
    plugins::{
        drafting::{DraftingWorkspaceState, PlanSymbolSubstitute},
        identity::ElementId,
        modeling::occurrence::GeneratedOccurrencePart,
        render_pipeline::surface_mesh_feature_edges,
    },
    time::Instant,
};

use super::capture::{active_draft_members, drawing_scene_subjects};
use crate::plugins::vector_drawing::{collect_active_clip_planes, ClipPlane};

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

/// A source mesh's feature edges, shared by every instance of that mesh.
#[derive(Debug, Clone)]
struct EdgeSet {
    handle: Handle<GizmoAsset>,
    segments: Arc<[(Vec3, Vec3)]>,
    min: Vec3,
    max: Vec3,
}

#[derive(Debug, Clone)]
struct EdgeOverlay {
    child: Entity,
    mesh: AssetId<Mesh>,
    transform: GlobalTransform,
    /// Present only for an instance a clip plane crosses.
    clipped: Option<Handle<GizmoAsset>>,
}

/// How an instance's edges relate to the active clip planes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipClass {
    Visible,
    Crossing,
    Clipped,
}

/// Tolerance for coplanar edges, matching whole-mesh clip culling.
const CLIP_EPSILON: f32 = 1e-5;

/// A world plane (`normal` toward the visible side) expressed in an
/// instance's local space as `(n, d)` with `n·p + d >= 0` visible. `n` is not
/// renormalised: only the sign matters, so a scaled instance stays exact.
fn local_plane(transform: &GlobalTransform, (origin, normal): ClipPlane) -> (Vec3, f32) {
    let affine = transform.affine();
    let matrix = bevy::math::Mat3::from(affine.matrix3);
    let local_normal = matrix.transpose() * normal;
    let offset = normal.dot(Vec3::from(affine.translation) - origin);
    (local_normal, offset)
}

fn classify(edges: &EdgeSet, planes: &[(Vec3, f32)]) -> ClipClass {
    let centre = (edges.min + edges.max) * 0.5;
    let half = (edges.max - edges.min) * 0.5;
    let mut crossing = false;
    for (normal, offset) in planes {
        let mid = normal.dot(centre) + offset;
        let radius = normal.abs().dot(half);
        let tolerance = CLIP_EPSILON * normal.length().max(1.0);
        if mid + radius < -tolerance {
            return ClipClass::Clipped;
        }
        crossing |= mid - radius < -tolerance;
    }
    if crossing {
        ClipClass::Crossing
    } else {
        ClipClass::Visible
    }
}

/// Clip local-space segments to the visible side of every plane.
fn clip_segments(segments: &[(Vec3, Vec3)], planes: &[(Vec3, f32)]) -> Vec<(Vec3, Vec3)> {
    segments
        .iter()
        .filter_map(|&(mut a, mut b)| {
            for (normal, offset) in planes {
                let da = normal.dot(a) + offset;
                let db = normal.dot(b) + offset;
                match (da < 0.0, db < 0.0) {
                    (true, true) => return None,
                    (true, false) => a = a + (b - a) * (da / (da - db)),
                    (false, true) => b = a + (b - a) * (da / (da - db)),
                    (false, false) => {}
                }
            }
            (a.distance_squared(b) > 1e-12).then_some((a, b))
        })
        .collect()
}

fn gizmo_asset(segments: impl IntoIterator<Item = (Vec3, Vec3)>) -> GizmoAsset {
    let mut asset = GizmoAsset::new();
    for (a, b) in segments {
        asset.line(a, b, Color::BLACK);
    }
    asset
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
    /// Instances a clip plane crosses, drawn from their own clipped asset.
    pub clipped_overlay_count: usize,
    /// Instances wholly on the clipped side, drawing no edges.
    pub culled_count: usize,
}

/// Transient GPU edge state. Never persisted.
#[derive(Resource)]
pub struct DrawingSceneLiveEdges {
    dirty: bool,
    assets: HashMap<AssetId<Mesh>, Option<EdgeSet>>,
    overlays: HashMap<Entity, EdgeOverlay>,
    scoped_out: HashMap<Entity, Option<RenderLayers>>,
    planes: Vec<ClipPlane>,
    stats: LiveModelEdgeStats,
}

impl Default for DrawingSceneLiveEdges {
    fn default() -> Self {
        Self {
            dirty: true,
            assets: HashMap::new(),
            overlays: HashMap::new(),
            scoped_out: HashMap::new(),
            planes: Vec::new(),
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
    let desired: HashMap<Entity, (Handle<Mesh>, GlobalTransform)> = drawing_scene_subjects(world)
        .into_iter()
        .map(|(_, subject)| {
            (
                subject.entity,
                (subject.mesh_handle, subject.mesh_transform),
            )
        })
        .collect();
    let planes = collect_active_clip_planes(world);
    let planes_changed = planes != state.planes;
    state.planes = planes;
    let clipping = !state.planes.is_empty();

    // Remove overlays no longer wanted, whose mesh identity changed, or whose
    // clip classification may have changed (new planes or a moved instance).
    let removals: Vec<Entity> = state
        .overlays
        .iter()
        .filter(|(entity, overlay)| {
            planes_changed
                || desired.get(*entity).is_none_or(|(mesh, transform)| {
                    mesh.id() != overlay.mesh || (clipping && *transform != overlay.transform)
                })
                || !state.assets.contains_key(&overlay.mesh)
        })
        .map(|(entity, _)| *entity)
        .collect();
    for entity in removals {
        if let Some(overlay) = state.overlays.remove(&entity) {
            release_overlay(world, overlay);
        }
    }

    let mut culled = 0;
    for (entity, (mesh, transform)) in desired {
        if state.overlays.contains_key(&entity) {
            continue;
        }
        let Some(edges) = edge_asset(world, state, &mesh) else {
            continue;
        };
        let local_planes: Vec<(Vec3, f32)> = state
            .planes
            .iter()
            .map(|plane| local_plane(&transform, *plane))
            .collect();
        let (asset, clipped) = match classify(&edges, &local_planes) {
            ClipClass::Visible => (edges.handle, None),
            ClipClass::Clipped => {
                culled += 1;
                continue;
            }
            ClipClass::Crossing => {
                let segments = clip_segments(&edges.segments, &local_planes);
                if segments.is_empty() {
                    culled += 1;
                    continue;
                }
                let handle = world
                    .resource_mut::<Assets<GizmoAsset>>()
                    .add(gizmo_asset(segments));
                (handle.clone(), Some(handle))
            }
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
                transform,
                clipped,
            },
        );
    }
    // Culled instances hold no overlay, so every sync re-counts all of them.
    state.stats.culled_count = culled;
    state.stats.clipped_overlay_count = state
        .overlays
        .values()
        .filter(|overlay| overlay.clipped.is_some())
        .count();
}

/// One shared edge asset per source mesh. A mesh with no feature edges is
/// cached as `None` so it is not re-scanned on every sync.
fn edge_asset(
    world: &mut World,
    state: &mut DrawingSceneLiveEdges,
    mesh: &Handle<Mesh>,
) -> Option<EdgeSet> {
    if let Some(cached) = state.assets.get(&mesh.id()) {
        return cached.clone();
    }
    let segments: Option<Arc<[(Vec3, Vec3)]>> = world
        .get_resource::<Assets<Mesh>>()?
        .get(mesh)
        .and_then(surface_mesh_feature_edges)
        .filter(|segments| !segments.is_empty())
        .map(|segments| {
            segments
                .into_iter()
                .map(|(a, b)| (Vec3::from(a), Vec3::from(b)))
                .collect()
        });
    let edges = segments.map(|segments| {
        let (min, max) = segments.iter().fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(min, max), (a, b)| (min.min(*a).min(*b), max.max(*a).max(*b)),
        );
        state.stats.assets_built_total = state.stats.assets_built_total.saturating_add(1);
        let handle = world
            .resource_mut::<Assets<GizmoAsset>>()
            .add(gizmo_asset(segments.iter().copied()));
        EdgeSet {
            handle,
            segments,
            min,
            max,
        }
    });
    state.assets.insert(mesh.id(), edges.clone());
    edges
}

/// Hide meshes outside the active Draft from every camera so they neither
/// draw nor occlude, matching export's member-scoped projection.
fn sync_scope(world: &mut World, state: &mut DrawingSceneLiveEdges) {
    let members = active_draft_members(world);
    // Meshes replaced by Floor Plan symbols are hidden the same way.
    let mut query = world.query_filtered::<(
        Entity,
        Option<&ElementId>,
        Option<&GeneratedOccurrencePart>,
        Has<PlanSymbolSubstitute>,
    ), (With<Mesh3d>, Without<LiveModelEdges>)>();
    let out_of_scope: HashSet<Entity> = query
        .iter(world)
        .filter_map(|(entity, id, part, substituted)| {
            if substituted {
                return Some(entity);
            }
            let members = members.as_ref()?;
            let owner = part.map(|part| part.owner).or(id.copied())?;
            (!members.contains(&owner)).then_some(entity)
        })
        .collect();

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

fn release_overlay(world: &mut World, overlay: EdgeOverlay) {
    despawn_if_present(world, overlay.child);
    if let (Some(handle), Some(mut assets)) = (
        overlay.clipped,
        world.get_resource_mut::<Assets<GizmoAsset>>(),
    ) {
        assets.remove(&handle);
    }
}

fn teardown(world: &mut World, state: &mut DrawingSceneLiveEdges) {
    for (_, overlay) in state.overlays.drain().collect::<Vec<_>>() {
        release_overlay(world, overlay);
    }
    for (entity, original) in state.scoped_out.drain().collect::<Vec<_>>() {
        restore_layers(world, entity, original);
    }
    if let Some(mut assets) = world.get_resource_mut::<Assets<GizmoAsset>>() {
        for edges in state.assets.drain().filter_map(|(_, edges)| edges) {
            assets.remove(&edges.handle);
        }
    }
    state.assets.clear();
    state.planes.clear();
    state.stats.clipped_overlay_count = 0;
    state.stats.culled_count = 0;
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

    fn spawn_cut(app: &mut App, y: f32) -> Entity {
        app.world_mut()
            .spawn(crate::plugins::clipping_planes::ClipPlaneNode {
                name: "cut".into(),
                origin: Vec3::new(0.0, y, 0.0),
                normal: Vec3::NEG_Y,
                active: true,
            })
            .id()
    }

    fn mark_dirty_and_update(app: &mut App) -> LiveModelEdgeStats {
        app.world_mut()
            .resource_mut::<DrawingSceneLiveEdges>()
            .mark_dirty();
        app.update();
        app.world().resource::<DrawingSceneLiveEdges>().stats()
    }

    #[test]
    fn clip_planes_classify_edges_and_clip_only_crossing_instances() {
        let mut app = test_app();
        set_drafting(&mut app, true);
        // Above every cube: all visible, all sharing the one mesh asset.
        let cut = spawn_cut(&mut app, 5.0);
        let stats = mark_dirty_and_update(&mut app);
        assert_eq!(stats.overlay_count, 4);
        assert_eq!(stats.clipped_overlay_count, 0);
        assert_eq!(stats.culled_count, 0);

        // Through every cube (they span y -0.5..0.5): each crossing instance
        // gets clipped edges, none of which rise above the cut.
        app.world_mut()
            .get_mut::<crate::plugins::clipping_planes::ClipPlaneNode>(cut)
            .unwrap()
            .origin
            .y = 0.0;
        let stats = mark_dirty_and_update(&mut app);
        assert_eq!(stats.overlay_count, 4);
        assert_eq!(stats.clipped_overlay_count, 4);
        let state = app.world().resource::<DrawingSceneLiveEdges>();
        let assets = app.world().resource::<Assets<GizmoAsset>>();
        for overlay in state.overlays.values() {
            let clipped = assets.get(overlay.clipped.as_ref().unwrap()).unwrap();
            assert!(clipped.buffer().list_positions.iter().all(|p| p.y <= 1e-5));
            assert!(!clipped.buffer().list_positions.is_empty());
        }

        // Below every cube: everything is culled and draws nothing.
        app.world_mut()
            .get_mut::<crate::plugins::clipping_planes::ClipPlaneNode>(cut)
            .unwrap()
            .origin
            .y = -5.0;
        let stats = mark_dirty_and_update(&mut app);
        assert_eq!(stats.overlay_count, 0);
        assert_eq!(stats.culled_count, 4);
        assert!(edge_children(&mut app).is_empty());
        assert_eq!(
            app.world().resource::<Assets<GizmoAsset>>().iter().count(),
            1,
            "only the shared source asset remains; per-instance clips are released"
        );
        assert_eq!(
            stats.assets_built_total, 1,
            "plane changes never rebuild source edges"
        );
    }

    #[test]
    fn moving_a_crossing_instance_reclassifies_it() {
        let mut app = test_app();
        set_drafting(&mut app, true);
        spawn_cut(&mut app, 0.0);
        let stats = mark_dirty_and_update(&mut app);
        assert_eq!(stats.clipped_overlay_count, 4);

        let mut parts = app
            .world_mut()
            .query_filtered::<Entity, With<GeneratedOccurrencePart>>();
        let moved = parts.iter(app.world()).next().unwrap();
        *app.world_mut().get_mut::<GlobalTransform>(moved).unwrap() =
            GlobalTransform::from_translation(Vec3::new(0.0, -3.0, 0.0));
        let stats = mark_dirty_and_update(&mut app);
        assert_eq!(stats.overlay_count, 4);
        assert_eq!(
            stats.clipped_overlay_count, 3,
            "the lowered instance is wholly visible"
        );
    }
}
