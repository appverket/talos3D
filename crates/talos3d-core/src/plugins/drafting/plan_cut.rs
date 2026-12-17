//! The Floor Plan cut: the standard horizontal plan section.
//!
//! While Floor Plan Mode shows a plan (top-down) view, everything above a
//! horizontal cut is removed, exactly like an architectural plan drawing. The
//! cut is a session-only [`PresentationClipPlane`], so it reuses the one GPU
//! clipping path (material clip planes, whole-mesh culling, section caps, live
//! GPU edges and the DrawingScene exporter) without ever becoming an authored,
//! persisted or exported model element.
//!
//! The cut elevation is chosen, in priority order, by an explicit
//! `drafting.set_plan_cut` request, by a registered [`PlanCutDefaultProvider`]
//! (a domain may derive it from its storeys), or by the generic fallback: the
//! lowest visible geometry plus [`DEFAULT_PLAN_CUT_HEIGHT_M`].

use bevy::{camera::primitives::Aabb, prelude::*};
use serde_json::{json, Value};

use crate::plugins::{
    clipping_planes::{ClipPlaneNode, PresentationClipPlane},
    command_registry::CommandResult,
};

use super::workspace::DraftingWorkspaceState;

/// Conventional plan-cut height above the floor.
pub const DEFAULT_PLAN_CUT_HEIGHT_M: f32 = 1.2;

/// Where the current cut elevation came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanCutSource {
    Requested,
    Provider,
    Fallback,
}

impl PlanCutSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Requested => "requested",
            Self::Provider => "provider",
            Self::Fallback => "lowest_geometry_plus_default_height",
        }
    }
}

/// Domain hook for the default cut elevation (world Y, metres).
#[derive(Resource, Clone, Copy)]
pub struct PlanCutDefaultProvider(pub fn(&World) -> Option<f32>);

/// Transient Floor Plan cut settings. Never persisted.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct PlanCutState {
    enabled: bool,
    requested_elevation_m: Option<f32>,
    /// Derived once per Floor Plan entry, not per frame.
    derived: Option<(f32, PlanCutSource)>,
    plane: Option<Entity>,
}

impl Default for PlanCutState {
    fn default() -> Self {
        Self {
            enabled: true,
            requested_elevation_m: None,
            derived: None,
            plane: None,
        }
    }
}

impl PlanCutState {
    /// The elevation and its source, when a cut is in force.
    #[must_use]
    pub fn effective(&self) -> Option<(f32, PlanCutSource)> {
        if !self.enabled {
            return None;
        }
        self.requested_elevation_m
            .map(|elevation| (elevation, PlanCutSource::Requested))
            .or(self.derived)
    }
}

/// Whether the active Drafting view looks along the vertical axis.
fn plan_view_active(world: &World) -> bool {
    if !world
        .get_resource::<DraftingWorkspaceState>()
        .is_some_and(DraftingWorkspaceState::is_active)
    {
        return false;
    }
    super::draft::active_draft_snapshot(world).map_or(true, |draft| {
        draft.node.plane.normal.normalize_or_zero().y.abs() > 0.99
    })
}

fn derive_default_elevation(world: &World) -> Option<(f32, PlanCutSource)> {
    if let Some(provider) = world.get_resource::<PlanCutDefaultProvider>() {
        if let Some(elevation) = (provider.0)(world).filter(|value| value.is_finite()) {
            return Some((elevation, PlanCutSource::Provider));
        }
    }
    let lowest = crate::plugins::drafting_sheet::capture::drawing_scene_subjects(world)
        .into_iter()
        .filter_map(|(_, subject)| {
            let bounds = world.get::<Aabb>(subject.entity)?;
            let affine = subject.mesh_transform.affine();
            let centre: Vec3 = affine.transform_point3a(bounds.center).into();
            let half = bounds.half_extents;
            let reach = affine.matrix3.x_axis.y.abs() * half.x
                + affine.matrix3.y_axis.y.abs() * half.y
                + affine.matrix3.z_axis.y.abs() * half.z;
            Some(centre.y - reach)
        })
        .filter(|value| value.is_finite())
        .reduce(f32::min)?;
    Some((lowest + DEFAULT_PLAN_CUT_HEIGHT_M, PlanCutSource::Fallback))
}

/// Keep exactly one presentation cut plane in step with Floor Plan Mode.
///
/// Cheap every frame: it compares a handful of scalars and writes the plane
/// component only when the cut actually changes, so idle frames cause no
/// clip, cap or edge invalidation.
pub(crate) fn sync_plan_cut_plane(world: &mut World) {
    let Some(mut state) = world.remove_resource::<PlanCutState>() else {
        return;
    };
    let plan = plan_view_active(world);
    if !plan {
        state.derived = None;
    } else if state.derived.is_none() && state.requested_elevation_m.is_none() {
        state.derived = derive_default_elevation(world);
    }
    let desired = plan
        .then(|| state.effective())
        .flatten()
        .map(|(elevation, _)| ClipPlaneNode {
            name: "Floor Plan cut".to_string(),
            origin: Vec3::new(0.0, elevation, 0.0),
            // The visible side is below the cut.
            normal: Vec3::NEG_Y,
            active: true,
        });
    let existing = state
        .plane
        .filter(|entity| world.get::<PresentationClipPlane>(*entity).is_some());
    match (existing, desired) {
        (Some(entity), Some(node)) => {
            if world.get::<ClipPlaneNode>(entity) != Some(&node) {
                world.entity_mut(entity).insert(node);
            }
        }
        (Some(entity), None) => {
            world.despawn(entity);
            state.plane = None;
        }
        (None, Some(node)) => {
            state.plane = Some(world.spawn((PresentationClipPlane, node)).id());
        }
        (None, None) => state.plane = None,
    }
    world.insert_resource(state);
}

pub(crate) fn plan_cut_report(world: &World) -> Value {
    let Some(state) = world.get_resource::<PlanCutState>() else {
        return Value::Null;
    };
    let applied = plan_view_active(world).then(|| state.effective()).flatten();
    json!({
        "enabled": state.enabled,
        "requested_elevation_m": state.requested_elevation_m,
        "applied": applied.is_some(),
        "elevation_m": applied.map(|(elevation, _)| elevation),
        "source": applied.map(|(_, source)| source.as_str()),
        "visible_side": "below",
        "default_height_above_floor_m": DEFAULT_PLAN_CUT_HEIGHT_M
    })
}

/// Command handler for `drafting.set_plan_cut`.
///
/// `elevation_m` pins the cut to a world elevation; `null` returns to the
/// derived default. `enabled: false` shows the uncut model.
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
    {
        let mut state = world
            .get_resource_mut::<PlanCutState>()
            .ok_or_else(|| "Floor Plan cut state is unavailable".to_string())?;
        if let Some(requested) = requested {
            state.requested_elevation_m = requested;
        }
        if let Some(enabled) = enabled {
            state.enabled = enabled;
        }
    }
    sync_plan_cut_plane(world);
    Ok(CommandResult {
        output: Some(json!({ "plan_cut": plan_cut_report(world) })),
        ..CommandResult::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planes(world: &mut World) -> Vec<ClipPlaneNode> {
        world
            .query_filtered::<&ClipPlaneNode, With<PresentationClipPlane>>()
            .iter(world)
            .cloned()
            .collect()
    }

    #[test]
    fn requested_cut_follows_enable_and_elevation_without_rewrites() {
        let mut world = World::new();
        world.init_resource::<PlanCutState>();
        world.init_resource::<DraftingWorkspaceState>();
        world
            .resource_mut::<DraftingWorkspaceState>()
            .activate_for_test();

        execute_set_plan_cut(&mut world, &json!({"elevation_m": 1.5})).unwrap();
        let cut = planes(&mut world);
        assert_eq!(cut.len(), 1);
        assert_eq!(cut[0].origin.y, 1.5);
        assert_eq!(
            cut[0].normal,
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
    fn cut_exists_only_while_the_plan_view_is_active_and_prefers_the_provider() {
        let mut world = World::new();
        world.init_resource::<PlanCutState>();
        world.init_resource::<DraftingWorkspaceState>();
        world.insert_resource(PlanCutDefaultProvider(|_| Some(3.4)));

        sync_plan_cut_plane(&mut world);
        assert!(
            planes(&mut world).is_empty(),
            "no cut outside Floor Plan Mode"
        );

        world
            .resource_mut::<DraftingWorkspaceState>()
            .activate_for_test();
        sync_plan_cut_plane(&mut world);
        let cut = planes(&mut world);
        assert_eq!(cut.len(), 1);
        assert_eq!(cut[0].origin.y, 3.4);
        assert_eq!(plan_cut_report(&world)["source"], json!("provider"));

        world
            .resource_mut::<DraftingWorkspaceState>()
            .deactivate_for_test();
        sync_plan_cut_plane(&mut world);
        assert!(planes(&mut world).is_empty(), "exit removes the cut");
    }
}
