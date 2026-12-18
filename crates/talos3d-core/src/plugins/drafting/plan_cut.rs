//! The Floor Plan cut: the standard horizontal plan section of one level.
//!
//! While Floor Plan Mode shows a plan (top-down) view, the view shows one
//! level the way a plan drawing does: everything above a horizontal cut is
//! removed, and everything below the level's floor (the view depth) is hidden
//! so lower storeys do not show through. Both bounds are session-only
//! [`PresentationClipPlane`]s, so they reuse the one GPU clipping path
//! (material clip planes, whole-mesh culling, section caps, live GPU edges and
//! the DrawingScene exporter) without ever becoming authored, persisted or
//! exported model elements. The view-depth bound is an [`UncappedClipPlane`]:
//! it hides, it is not a cut, so it draws no poché or cut lines.
//!
//! Core knows no storeys. A domain registers a [`PlanLevelProvider`] that
//! lists the plan levels (for example designated and detected storeys). The
//! level list is refreshed when Floor Plan Mode is entered and after each
//! model edit, never per frame. Without a provider the view has no levels and
//! the cut falls back to [`DEFAULT_PLAN_CUT_HEIGHT_M`] above the lowest
//! visible geometry.

use bevy::{camera::primitives::Aabb, prelude::*};
use serde::Serialize;
use serde_json::{json, Value};

use crate::plugins::{
    clipping_planes::{ClipPlaneNode, PresentationClipPlane, UncappedClipPlane},
    command_registry::CommandResult,
    history::{History, ModelRevision},
    identity::ElementId,
};

use super::workspace::DraftingWorkspaceState;

/// Conventional plan-cut height above the floor.
pub const DEFAULT_PLAN_CUT_HEIGHT_M: f32 = 1.2;
/// The view depth reaches just below the level's floor surface, so the floor
/// itself stays visible while the storey beneath is hidden.
pub const PLAN_VIEW_DEPTH_BELOW_FLOOR_M: f32 = 0.05;

/// One level a plan can show.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlanLevel {
    /// Stable key, unique within the provider's list.
    pub key: String,
    /// Display name, e.g. `"Ground floor"`.
    pub label: String,
    /// Finished floor elevation (world Y, metres).
    pub floor_elevation_m: f32,
    /// Whether a user designated this level, rather than the domain
    /// detecting it from geometry.
    pub designated: bool,
    /// The authored floor surface the level stands on, when known.
    pub floor_element: Option<ElementId>,
    /// Cut height above the floor stated by the level itself; `None` uses
    /// [`DEFAULT_PLAN_CUT_HEIGHT_M`].
    pub cut_height_m: Option<f32>,
}

/// Domain hook listing the plan levels of the current model.
#[derive(Resource, Clone, Copy)]
pub struct PlanLevelProvider(pub fn(&World) -> Vec<PlanLevel>);

/// Where the current cut elevation came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanCutSource {
    Requested,
    Level,
    Fallback,
}

impl PlanCutSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Requested => "requested",
            Self::Level => "level_floor_plus_cut_height",
            Self::Fallback => "lowest_geometry_plus_default_height",
        }
    }
}

/// The resolved plan view bounds.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanViewRange {
    pub level: Option<PlanLevel>,
    pub cut_elevation_m: f32,
    pub cut_source: PlanCutSource,
    /// Geometry wholly below this elevation is hidden.
    pub view_depth_elevation_m: Option<f32>,
}

/// Transient Floor Plan view settings. Never persisted.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct PlanCutState {
    enabled: bool,
    requested_elevation_m: Option<f32>,
    selected_level: Option<String>,
    levels: Vec<PlanLevel>,
    /// Lowest visible geometry, used only when there are no levels.
    fallback_floor_m: Option<f32>,
    /// The model revision the level list was derived from; `None` means stale.
    levels_revision: Option<Option<ModelRevision>>,
    cut_plane: Option<Entity>,
    depth_plane: Option<Entity>,
}

impl Default for PlanCutState {
    fn default() -> Self {
        Self {
            enabled: true,
            requested_elevation_m: None,
            selected_level: None,
            levels: Vec::new(),
            fallback_floor_m: None,
            levels_revision: None,
            cut_plane: None,
            depth_plane: None,
        }
    }
}

impl PlanCutState {
    /// Plan levels, lowest first.
    #[must_use]
    pub fn levels(&self) -> &[PlanLevel] {
        &self.levels
    }

    /// The level the plan shows: the selected one, else the lowest.
    #[must_use]
    pub fn active_level(&self) -> Option<&PlanLevel> {
        self.selected_level
            .as_ref()
            .and_then(|key| self.levels.iter().find(|level| &level.key == key))
            .or_else(|| self.levels.first())
    }

    /// The view bounds in force, when the cut is enabled.
    #[must_use]
    pub fn view_range(&self) -> Option<PlanViewRange> {
        if !self.enabled {
            return None;
        }
        let level = self.active_level().cloned();
        let floor = level.as_ref().map(|level| level.floor_elevation_m);
        let cut_height = level
            .as_ref()
            .and_then(|level| level.cut_height_m)
            .filter(|height| height.is_finite() && *height > 0.0)
            .unwrap_or(DEFAULT_PLAN_CUT_HEIGHT_M);
        let (cut_elevation_m, cut_source) = match (self.requested_elevation_m, floor) {
            (Some(requested), _) => (requested, PlanCutSource::Requested),
            (None, Some(floor)) => (floor + cut_height, PlanCutSource::Level),
            (None, None) => (
                self.fallback_floor_m? + DEFAULT_PLAN_CUT_HEIGHT_M,
                PlanCutSource::Fallback,
            ),
        };
        Some(PlanViewRange {
            level,
            cut_elevation_m,
            cut_source,
            view_depth_elevation_m: floor.map(|floor| floor - PLAN_VIEW_DEPTH_BELOW_FLOOR_M),
        })
    }
}

/// `ray` started at the plan cut when Floor Plan view hides what is above
/// it. A click then finds what the plan shows, never a roof or ceiling that
/// the cut has removed from view.
#[must_use]
pub fn below_plan_cut(world: &World, ray: Ray3d) -> Ray3d {
    let Some(cut) = plan_view_active(world)
        .then(|| world.get_resource::<PlanCutState>()?.view_range())
        .flatten()
        .map(|range| range.cut_elevation_m)
    else {
        return ray;
    };
    if ray.origin.y <= cut || ray.direction.y >= 0.0 {
        return ray;
    }
    let t = (cut - ray.origin.y) / ray.direction.y;
    Ray3d::new(ray.origin + *ray.direction * t, ray.direction)
}

/// Whether the active Drafting view looks along the vertical axis.
pub(crate) fn plan_view_active(world: &World) -> bool {
    if !world
        .get_resource::<DraftingWorkspaceState>()
        .is_some_and(DraftingWorkspaceState::is_active)
    {
        return false;
    }
    super::draft::active_draft_snapshot(world)
        .is_none_or(|draft| draft.node.plane.normal.normalize_or_zero().y.abs() > 0.99)
}

/// World-space bounds of every mesh the drawing scene draws.
fn visible_geometry_bounds(world: &World) -> impl Iterator<Item = (Vec3, Vec3)> + '_ {
    crate::plugins::drafting_sheet::capture::drawing_scene_subjects(world)
        .into_iter()
        .filter_map(|(_, subject)| {
            // Children of a hidden group carry no Hidden of their own.
            if world
                .get::<InheritedVisibility>(subject.entity)
                .is_some_and(|visibility| !visibility.get())
            {
                return None;
            }
            let bounds = world.get::<Aabb>(subject.entity)?;
            let affine = subject.mesh_transform.affine();
            let centre: Vec3 = affine.transform_point3a(bounds.center).into();
            let half: Vec3 = bounds.half_extents.into();
            let m = affine.matrix3;
            let reach = Vec3::new(
                m.x_axis.x.abs() * half.x + m.y_axis.x.abs() * half.y + m.z_axis.x.abs() * half.z,
                m.x_axis.y.abs() * half.x + m.y_axis.y.abs() * half.y + m.z_axis.y.abs() * half.z,
                m.x_axis.z.abs() * half.x + m.y_axis.z.abs() * half.y + m.z_axis.z.abs() * half.z,
            );
            let (min, max) = (centre - reach, centre + reach);
            (min.is_finite() && max.is_finite()).then_some((min, max))
        })
}

fn lowest_visible_geometry(world: &World) -> Option<f32> {
    visible_geometry_bounds(world)
        .map(|(min, _)| min.y)
        .reduce(f32::min)
}

/// What Floor Plan view shows: the geometry between its view depth and the
/// cut, so framing the plan ignores the roof above and the site below.
pub(crate) fn plan_content_bounds(world: &World) -> Option<crate::authored_entity::EntityBounds> {
    let range = world.get_resource::<PlanCutState>()?.view_range()?;
    let depth = range.view_depth_elevation_m.unwrap_or(f32::NEG_INFINITY);
    visible_geometry_bounds(world)
        .filter(|(min, max)| max.y >= depth && min.y <= range.cut_elevation_m)
        .reduce(|(a_min, a_max), (b_min, b_max)| (a_min.min(b_min), a_max.max(b_max)))
        .map(|(min, max)| crate::authored_entity::EntityBounds { min, max })
}

fn refresh_levels(world: &World, state: &mut PlanCutState, revision: Option<ModelRevision>) {
    let mut levels = world
        .get_resource::<PlanLevelProvider>()
        .map(|provider| (provider.0)(world))
        .unwrap_or_default();
    levels.retain(|level| level.floor_elevation_m.is_finite());
    levels.sort_by(|a, b| a.floor_elevation_m.total_cmp(&b.floor_elevation_m));
    state.fallback_floor_m = if levels.is_empty() {
        lowest_visible_geometry(world)
    } else {
        None
    };
    state.levels = levels;
    state.levels_revision = Some(revision);
}

fn presentation_plane(name: &str, elevation: f32, normal: Vec3) -> ClipPlaneNode {
    ClipPlaneNode {
        name: name.to_string(),
        origin: Vec3::new(0.0, elevation, 0.0),
        normal,
        active: true,
    }
}

/// Spawn, update or remove one presentation plane, writing only on change.
fn sync_plane(
    world: &mut World,
    slot: &mut Option<Entity>,
    desired: Option<ClipPlaneNode>,
    uncapped: bool,
) {
    let existing = slot.filter(|entity| world.get::<PresentationClipPlane>(*entity).is_some());
    match (existing, desired) {
        (Some(entity), Some(node)) => {
            if world.get::<ClipPlaneNode>(entity) != Some(&node) {
                world.entity_mut(entity).insert(node);
            }
        }
        (Some(entity), None) => {
            world.despawn(entity);
            *slot = None;
        }
        (None, Some(node)) => {
            let mut entity = world.spawn((PresentationClipPlane, node));
            if uncapped {
                entity.insert(UncappedClipPlane);
            }
            *slot = Some(entity.id());
        }
        (None, None) => *slot = None,
    }
}

/// Keep the presentation cut and view-depth planes in step with Floor Plan
/// Mode.
///
/// Cheap every frame: it compares a revision token and a handful of scalars,
/// re-lists levels only after a model edit, and writes plane components only
/// when the bounds actually change, so idle frames cause no clip, cap or edge
/// invalidation.
pub(crate) fn sync_plan_cut_plane(world: &mut World) {
    let Some(mut state) = world.remove_resource::<PlanCutState>() else {
        return;
    };
    let plan = plan_view_active(world);
    if plan {
        let revision = world.get_resource::<History>().map(History::revision_token);
        if state.levels_revision.as_ref() != Some(&revision) {
            refresh_levels(world, &mut state, revision);
        }
    } else {
        state.levels_revision = None;
    }
    let range = plan.then(|| state.view_range()).flatten();
    let cut = range
        .as_ref()
        .map(|range| presentation_plane("Floor Plan cut", range.cut_elevation_m, Vec3::NEG_Y));
    let depth = range.as_ref().and_then(|range| {
        range
            .view_depth_elevation_m
            .map(|elevation| presentation_plane("Floor Plan view depth", elevation, Vec3::Y))
    });
    let mut cut_slot = state.cut_plane;
    sync_plane(world, &mut cut_slot, cut, false);
    state.cut_plane = cut_slot;
    let mut depth_slot = state.depth_plane;
    sync_plane(world, &mut depth_slot, depth, true);
    state.depth_plane = depth_slot;
    world.insert_resource(state);
}

pub(crate) fn plan_cut_report(world: &World) -> Value {
    let Some(state) = world.get_resource::<PlanCutState>() else {
        return Value::Null;
    };
    let range = plan_view_active(world)
        .then(|| state.view_range())
        .flatten();
    json!({
        "enabled": state.enabled,
        "requested_elevation_m": state.requested_elevation_m,
        "applied": range.is_some(),
        "elevation_m": range.as_ref().map(|range| range.cut_elevation_m),
        "source": range.as_ref().map(|range| range.cut_source.as_str()),
        "view_depth_elevation_m": range.as_ref().and_then(|range| range.view_depth_elevation_m),
        "active_level": state.active_level().map(|level| level.key.clone()),
        "levels": state.levels,
        "visible_side": "below",
        "default_height_above_floor_m": DEFAULT_PLAN_CUT_HEIGHT_M
    })
}

fn with_state(
    world: &mut World,
    edit: impl FnOnce(&mut PlanCutState) -> Result<(), String>,
) -> Result<CommandResult, String> {
    let mut state = world
        .get_resource_mut::<PlanCutState>()
        .ok_or_else(|| "Floor Plan cut state is unavailable".to_string())?;
    edit(&mut state)?;
    sync_plan_cut_plane(world);
    Ok(CommandResult {
        output: Some(json!({ "plan_cut": plan_cut_report(world) })),
        ..CommandResult::default()
    })
}

/// Command handler for `drafting.set_plan_cut`.
///
/// `elevation_m` pins the cut to a world elevation; `null` returns to the
/// active level's default. `enabled: false` shows the unbounded model.
pub(crate) fn execute_set_plan_cut(
    world: &mut World,
    params: &Value,
) -> Result<CommandResult, String> {
    let requested = match params.get("elevation_m") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => {
            let elevation = value
                .as_f64()
                .map(|value| value as f32)
                .filter(|value| value.is_finite())
                .ok_or_else(|| "elevation_m must be a finite number or null".to_string())?;
            Some(Some(elevation))
        }
    };
    let enabled = match params.get("enabled") {
        None => None,
        Some(value) => Some(
            value
                .as_bool()
                .ok_or_else(|| "enabled must be a boolean".to_string())?,
        ),
    };
    with_state(world, |state| {
        if let Some(requested) = requested {
            state.requested_elevation_m = requested;
        }
        if let Some(enabled) = enabled {
            state.enabled = enabled;
        }
        Ok(())
    })
}

/// Command handler for `drafting.set_plan_level`: show one level, cut at its
/// default height. `level: null` returns to the lowest level.
pub(crate) fn execute_set_plan_level(
    world: &mut World,
    params: &Value,
) -> Result<CommandResult, String> {
    let key = match params.get("level") {
        None | Some(Value::Null) => None,
        Some(Value::String(key)) => Some(key.clone()),
        Some(_) => return Err("level must be a level key string or null".to_string()),
    };
    // Validate against the current list (refreshing it if stale).
    sync_plan_cut_plane(world);
    with_state(world, |state| {
        if let Some(key) = &key {
            if !state.levels.iter().any(|level| &level.key == key) {
                let known: Vec<&str> = state.levels.iter().map(|l| l.key.as_str()).collect();
                return Err(format!(
                    "unknown plan level '{key}'; known levels: {}",
                    if known.is_empty() {
                        "none (enter Floor Plan mode first)".to_string()
                    } else {
                        known.join(", ")
                    }
                ));
            }
        }
        state.selected_level = key;
        state.requested_elevation_m = None;
        state.enabled = true;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planes(world: &mut World) -> Vec<(ClipPlaneNode, bool)> {
        let mut found: Vec<_> = world
            .query_filtered::<(&ClipPlaneNode, Has<UncappedClipPlane>), With<PresentationClipPlane>>()
            .iter(world)
            .map(|(node, uncapped)| (node.clone(), uncapped))
            .collect();
        found.sort_by(|a, b| a.0.origin.y.total_cmp(&b.0.origin.y));
        found
    }

    fn level(key: &str, floor: f32) -> PlanLevel {
        PlanLevel {
            key: key.into(),
            label: key.into(),
            floor_elevation_m: floor,
            designated: false,
            floor_element: None,
            cut_height_m: None,
        }
    }

    fn two_storeys(_: &World) -> Vec<PlanLevel> {
        vec![level("upper", 3.2), level("ground", 0.5)]
    }

    fn plan_world() -> World {
        let mut world = World::new();
        world.init_resource::<PlanCutState>();
        world.init_resource::<DraftingWorkspaceState>();
        world.insert_resource(PlanLevelProvider(two_storeys));
        world
    }

    #[test]
    fn plan_picking_starts_at_the_cut() {
        let mut world = plan_world();
        world.remove_resource::<PlanLevelProvider>();
        let down = Ray3d::new(Vec3::new(1.0, 20.0, 2.0), Dir3::NEG_Y);
        assert_eq!(below_plan_cut(&world, down), down, "outside Floor Plan");
        world
            .resource_mut::<DraftingWorkspaceState>()
            .activate_for_test();
        execute_set_plan_cut(&mut world, &json!({"elevation_m": 1.5})).unwrap();
        let cut = below_plan_cut(&world, down);
        assert!(
            cut.origin.abs_diff_eq(Vec3::new(1.0, 1.5, 2.0), 1e-5),
            "{cut:?}"
        );
        let up = Ray3d::new(Vec3::new(0.0, 0.5, 0.0), Dir3::Y);
        assert_eq!(below_plan_cut(&world, up), up, "a ray from below is kept");
    }

    #[test]
    fn requested_cut_follows_enable_and_elevation_without_rewrites() {
        let mut world = plan_world();
        world.remove_resource::<PlanLevelProvider>();
        world
            .resource_mut::<DraftingWorkspaceState>()
            .activate_for_test();

        execute_set_plan_cut(&mut world, &json!({"elevation_m": 1.5})).unwrap();
        let cut = planes(&mut world);
        assert_eq!(cut.len(), 1, "no levels: a cut but no view depth");
        assert_eq!(cut[0].0.origin.y, 1.5);
        assert_eq!(
            cut[0].0.normal,
            Vec3::NEG_Y,
            "geometry below the cut stays visible"
        );

        // Idle syncs must not touch the component (no invalidation churn).
        world.clear_trackers();
        sync_plan_cut_plane(&mut world);
        assert_eq!(
            world
                .query_filtered::<(), Changed<ClipPlaneNode>>()
                .iter(&world)
                .count(),
            0
        );

        execute_set_plan_cut(&mut world, &json!({"enabled": false})).unwrap();
        assert!(planes(&mut world).is_empty());
        execute_set_plan_cut(&mut world, &json!({"enabled": true})).unwrap();
        assert_eq!(planes(&mut world).len(), 1);
    }

    #[test]
    fn levels_bound_the_view_between_floor_and_cut_and_switch_on_request() {
        let mut world = plan_world();
        sync_plan_cut_plane(&mut world);
        assert!(
            planes(&mut world).is_empty(),
            "no cut outside Floor Plan Mode"
        );

        world
            .resource_mut::<DraftingWorkspaceState>()
            .activate_for_test();
        sync_plan_cut_plane(&mut world);
        // Lowest level by default: depth just under 0.5, cut at 0.5 + 1.2.
        let bounds = planes(&mut world);
        assert_eq!(bounds.len(), 2);
        assert!((bounds[0].0.origin.y - (0.5 - PLAN_VIEW_DEPTH_BELOW_FLOOR_M)).abs() < 1e-6);
        assert_eq!(
            bounds[0].0.normal,
            Vec3::Y,
            "view depth keeps what is above"
        );
        assert!(bounds[0].1, "view depth hides, it does not cut");
        assert!((bounds[1].0.origin.y - 1.7).abs() < 1e-6);
        assert!(!bounds[1].1);
        assert_eq!(plan_cut_report(&world)["active_level"], json!("ground"));
        assert_eq!(
            plan_cut_report(&world)["levels"][0]["key"],
            json!("ground"),
            "levels are listed lowest first"
        );

        execute_set_plan_cut(&mut world, &json!({"elevation_m": 2.0})).unwrap();
        execute_set_plan_level(&mut world, &json!({"level": "upper"})).unwrap();
        let bounds = planes(&mut world);
        assert!(
            (bounds[1].0.origin.y - 4.4).abs() < 1e-6,
            "a level choice resets the cut"
        );
        assert!(execute_set_plan_level(&mut world, &json!({"level": "attic"})).is_err());

        world
            .resource_mut::<DraftingWorkspaceState>()
            .deactivate_for_test();
        sync_plan_cut_plane(&mut world);
        assert!(planes(&mut world).is_empty(), "exit removes both bounds");
        assert_eq!(
            world.resource::<PlanCutState>().active_level().unwrap().key,
            "upper",
            "the chosen level is remembered for the session"
        );
    }

    #[test]
    fn levels_are_relisted_only_after_a_model_edit() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        fn counted(world: &World) -> Vec<PlanLevel> {
            CALLS.fetch_add(1, Ordering::SeqCst);
            two_storeys(world)
        }
        let mut world = plan_world();
        world.insert_resource(PlanLevelProvider(counted));
        world
            .resource_mut::<DraftingWorkspaceState>()
            .activate_for_test();
        for _ in 0..5 {
            sync_plan_cut_plane(&mut world);
        }
        assert_eq!(CALLS.load(Ordering::SeqCst), 1);
    }
}
