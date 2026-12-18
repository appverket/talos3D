//! Floor Plan presentation of Definition plan symbols.
//!
//! While the plan view is shown, every occurrence on the shown level whose
//! Definition resolves plan linework ([`resolve_plan_symbol`]) is drawn as its
//! 2D symbol instead of its 3D body:
//!
//! - each symbol Definition is tessellated once into one retained
//!   [`GizmoAsset`] per line weight, and each occurrence is one [`Gizmo`]
//!   entity per weight with its own transform, so pan, zoom and dragging an
//!   occurrence never re-tessellate or rebuild geometry;
//! - the occurrence's meshes get [`PlanSymbolSubstitute`]; live model edges,
//!   section caps and fills skip them and the live edge scope hides them from
//!   cameras. Nothing here is authored or persisted;
//! - exports get the same linework from a [`DrawingSceneContributor`], so the
//!   exported plan matches what is on screen.
//!
//! Full resynchronisation happens only when the view range, the Definition
//! registry, or the occurrence set changes; a moved occurrence only updates
//! its gizmo transforms.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use bevy::{camera::primitives::Aabb, prelude::*};
use serde::Serialize;

use crate::authored_entity::BoxedEntity;
use crate::capability_registry::CapabilityRegistry;
use crate::plugins::{
    command_registry::CommandResult,
    commands::{
        enqueue_apply_entity_changes, find_entity_by_element_id_readonly, ApplyEntityChangesCommand,
    },
    definition_preview_scene::PreviewOnly,
    drafting_sheet::{
        ContributedLine, DrawingSceneContributor, DrawingSceneLiveEdges, SceneContribution,
        SceneScope, SheetStroke,
    },
    identity::ElementId,
    modeling::{
        definition::{Definition, DefinitionId, DefinitionLookup},
        definition_assets::DefinitionWorldExt,
        occurrence::{GeneratedOccurrencePart, OccurrenceIdentity, OccurrenceSnapshot},
        plan_symbol::{
            resolve_plan_symbol, PlanFlip, PlanKeyValue, PlanLineWeight, PlanSegments, PlanStroke,
            PlanVariables,
        },
    },
    registry_generation::RegistryGeneration,
    selection::Selected,
};

use super::plan_cut::{plan_view_active, PlanCutState};

/// Contributor id for exported plan symbols.
pub const PLAN_SYMBOL_CONTRIBUTOR: &str = "core.plan_symbols";
/// Symbols sit this far above their occurrence's origin.
const SYMBOL_LIFT_M: f32 = 0.005;
/// Draw symbols over the floor they stand on.
const SYMBOL_DEPTH_BIAS: f32 = -0.001;
/// Occurrences this far below the view depth still count as on the level.
const LEVEL_TOLERANCE_M: f32 = 0.05;
/// How far a Definition's base chain is followed for an inherited symbol.
const MAX_BASE_DEPTH: usize = 16;

/// Marker on a mesh entity whose occurrence is shown as its plan symbol.
#[derive(Component, Debug, Clone, Copy)]
pub struct PlanSymbolSubstitute;

/// Marker on a symbol gizmo entity.
#[derive(Component, Debug, Clone, Copy)]
pub struct PlanSymbolGizmo;

/// Counters reported by `drafting.inspect`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct PlanSymbolStats {
    /// Symbol Definitions with retained assets.
    pub symbol_count: usize,
    /// Occurrences drawn as symbols.
    pub instance_count: usize,
    /// Meshes hidden behind symbols.
    pub substituted_mesh_count: usize,
    /// Occurrences whose symbol failed to evaluate (they keep their 3D body).
    pub evaluation_failures: usize,
    pub full_syncs: u64,
    pub transform_updates: u64,
    pub last_sync_micros: u64,
}

/// Cache key of one evaluated symbol: the symbol Definition and the
/// variables it was evaluated with (empty for static linework).
type AssetKey = (DefinitionId, Vec<(String, PlanKeyValue)>);

struct SymbolAsset {
    linework: Vec<PlanStroke>,
    segments: PlanSegments,
    /// Plan-frame `(min, max)` of the linework on X/Z, for picking.
    extent: Option<(Vec2, Vec2)>,
    layers: Vec<(PlanLineWeight, Handle<GizmoAsset>)>,
}

struct SymbolInstance {
    owner: ElementId,
    key: AssetKey,
    /// Height of the occurrence's bottom above its origin.
    base: f32,
    /// Mirror about the footprint centre, in the plan frame.
    local: Mat4,
    placement: Transform,
    gizmos: Vec<Entity>,
}

/// Retained Floor Plan symbol presentation. Never persisted.
#[derive(Resource, Default)]
pub struct PlanSymbolPresentation {
    /// `Some(range)` while the plan view is shown; the range is the inclusive
    /// world-Y band of the shown level.
    observed_range: Option<(f32, f32)>,
    observed_generation: Option<RegistryGeneration>,
    assets: HashMap<AssetKey, SymbolAsset>,
    instances: HashMap<Entity, SymbolInstance>,
    owners: HashSet<ElementId>,
    substituted: HashSet<Entity>,
    stats: PlanSymbolStats,
}

impl PlanSymbolPresentation {
    /// Occurrences currently drawn as their plan symbol.
    #[must_use]
    pub fn substituted_owners(&self) -> &HashSet<ElementId> {
        &self.owners
    }

    /// Presentation counters.
    #[must_use]
    pub fn stats(&self) -> PlanSymbolStats {
        self.stats.clone()
    }
}

/// Extra reach around a symbol's linework, in metres, so a thin symbol (a
/// door frame line, a window) can still be clicked.
const PICK_MARGIN_M: f32 = 0.05;

fn segments_extent(segments: &PlanSegments) -> Option<(Vec2, Vec2)> {
    let mut points = segments
        .iter()
        .flat_map(|(_, lines)| lines.iter().flat_map(|(a, b)| [a.xz(), b.xz()]));
    let first = points.next()?;
    Some(points.fold((first, first), |(min, max), p| (min.min(p), max.max(p))))
}

/// The occurrence whose plan symbol is under `ray`, with the ray distance to
/// the symbol. In Floor Plan view an occurrence is drawn by its symbol and
/// its body is hidden, so the symbol is what a click must find. Among
/// overlapping symbols the smallest wins, so a basin on a counter picks the
/// basin.
#[must_use]
pub fn plan_symbol_hit(world: &World, ray: Ray3d) -> Option<(Entity, f32)> {
    let state = world.get_resource::<PlanSymbolPresentation>()?;
    state
        .instances
        .iter()
        .filter_map(|(entity, instance)| {
            let (min, max) = state.assets.get(&instance.key)?.extent?;
            let to_local = instance.placement.to_matrix().inverse();
            let origin = to_local.transform_point3(ray.origin);
            let direction = to_local.transform_vector3(*ray.direction);
            if direction.y.abs() < 1e-6 {
                return None;
            }
            let t = -origin.y / direction.y;
            let point = (origin + direction * t).xz();
            let (min, max) = (
                min - Vec2::splat(PICK_MARGIN_M),
                max + Vec2::splat(PICK_MARGIN_M),
            );
            (t >= 0.0 && point.cmpge(min).all() && point.cmple(max).all()).then(|| {
                let size = max - min;
                (*entity, t, size.x * size.y)
            })
        })
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(entity, t, _)| (entity, t))
}

/// Owners whose meshes are replaced by plan symbols, when any are.
#[must_use]
pub fn plan_symbol_substituted_owners(world: &World) -> Option<&HashSet<ElementId>> {
    world
        .get_resource::<PlanSymbolPresentation>()
        .map(PlanSymbolPresentation::substituted_owners)
        .filter(|owners| !owners.is_empty())
}

fn sheet_stroke(weight: PlanLineWeight) -> SheetStroke {
    match weight {
        PlanLineWeight::Fine => SheetStroke::Dimension,
        PlanLineWeight::Medium => SheetStroke::Crease,
        PlanLineWeight::Heavy => SheetStroke::Silhouette,
    }
}

/// The Definition whose plan linework stands for `id`, following variants'
/// base chain when the variant declares no plan slot of its own.
fn symbol_definition<'a>(
    lookup: &'a impl DefinitionLookup,
    id: &DefinitionId,
) -> Option<&'a Definition> {
    let mut current = lookup.get(id)?;
    for _ in 0..MAX_BASE_DEPTH {
        if current.body.plan.is_some() {
            return resolve_plan_symbol(lookup, current);
        }
        current = lookup.get(current.base_definition_id.as_ref()?)?;
    }
    None
}

/// The plan frame of an occurrence: its position and, seen from above, only
/// the yaw of its rotation.
fn plan_frame(transform: &GlobalTransform) -> Transform {
    let (_, rotation, translation) = transform.to_scale_rotation_translation();
    let x = rotation * Vec3::X;
    let yaw = (-x.z).atan2(x.x);
    Transform {
        translation,
        rotation: Quat::from_rotation_y(yaw),
        scale: Vec3::ONE,
    }
}

/// Where a symbol's gizmos go: the plan frame at the occurrence's base
/// (`base` above its origin), lifted, then `local`.
fn placement(frame: &Transform, base: f32, local: Mat4) -> Transform {
    let mut lifted = *frame;
    lifted.translation.y += base + SYMBOL_LIFT_M;
    Transform::from_matrix(lifted.to_matrix() * local)
}

/// Mirror about the footprint centre for the occurrence's plan flip.
fn flip_matrix(flip: PlanFlip, center: Vec3) -> Mat4 {
    if !flip.x && !flip.z {
        return Mat4::IDENTITY;
    }
    let scale = Vec3::new(
        if flip.x { -1.0 } else { 1.0 },
        1.0,
        if flip.z { -1.0 } else { 1.0 },
    );
    let pivot = Vec3::new(center.x, 0.0, center.z);
    Mat4::from_translation(pivot) * Mat4::from_scale(scale) * Mat4::from_translation(-pivot)
}

fn shown_range(world: &World) -> Option<(f32, f32)> {
    if !plan_view_active(world) {
        return None;
    }
    let range = world
        .get_resource::<PlanCutState>()
        .and_then(PlanCutState::view_range);
    Some(range.map_or((f32::NEG_INFINITY, f32::INFINITY), |range| {
        (
            range
                .view_depth_elevation_m
                .map_or(f32::NEG_INFINITY, |depth| depth - LEVEL_TOLERANCE_M),
            range.cut_elevation_m,
        )
    }))
}

/// Keep the retained symbol presentation in step with the plan view.
pub(crate) fn sync_plan_symbols(world: &mut World) {
    let range = shown_range(world);
    let generation = world.try_definitions().map(|defs| defs.generation());
    let Some(mut state) = world.remove_resource::<PlanSymbolPresentation>() else {
        return;
    };
    match range {
        None => {
            if state.observed_range.is_some() {
                teardown(world, &mut state);
            }
        }
        Some(range) => {
            let structural = state.observed_range != Some(range)
                || state.observed_generation != generation
                || occurrence_set_changed(world, &state);
            if structural {
                let started = Instant::now();
                full_sync(world, &mut state, range);
                state.stats.full_syncs += 1;
                state.stats.last_sync_micros = started.elapsed().as_micros() as u64;
            } else {
                update_moved(world, &mut state, range);
            }
            state.observed_range = Some(range);
            state.observed_generation = generation;
        }
    }
    world.insert_resource(state);
}

/// Whether occurrences or their generated meshes appeared, changed identity
/// or disappeared since the last run.
fn occurrence_set_changed(world: &mut World, state: &PlanSymbolPresentation) -> bool {
    let mut changed_identity =
        world.query_filtered::<(), Or<(Added<OccurrenceIdentity>, Changed<OccurrenceIdentity>)>>();
    let mut added_parts = world.query_filtered::<(), Added<GeneratedOccurrencePart>>();
    // Footprint-sized symbols wait for Bevy to bound their meshes.
    let mut bounds = world.query_filtered::<(), (
        Or<(With<GeneratedOccurrencePart>, With<OccurrenceIdentity>)>,
        Changed<Aabb>,
    )>();
    changed_identity.iter(world).next().is_some()
        || added_parts.iter(world).next().is_some()
        || bounds.iter(world).next().is_some()
        || state
            .instances
            .keys()
            .any(|entity| world.get::<OccurrenceIdentity>(*entity).is_none())
}

/// Whether an occurrence whose base is `base` above its origin stands on
/// the shown level.
fn in_range(frame: &Transform, base: f32, range: (f32, f32)) -> bool {
    let y = frame.translation.y + base;
    y >= range.0 && y <= range.1
}

/// The plan-frame box of an occurrence's meshes, once Bevy has bounded them.
fn footprint(world: &World, meshes: &[Entity], frame: &Transform) -> Option<(Vec3, Vec3)> {
    let to_plan = frame.to_matrix().inverse();
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for mesh in meshes {
        let (Some(aabb), Some(transform)) = (
            world.get::<Aabb>(*mesh),
            world.get::<GlobalTransform>(*mesh),
        ) else {
            continue;
        };
        let to_frame = to_plan * transform.to_matrix();
        let (center, half) = (Vec3::from(aabb.center), Vec3::from(aabb.half_extents));
        for corner in 0..8 {
            let sign = Vec3::new(
                if corner & 1 == 0 { -1.0 } else { 1.0 },
                if corner & 2 == 0 { -1.0 } else { 1.0 },
                if corner & 4 == 0 { -1.0 } else { 1.0 },
            );
            let point = to_frame.transform_point3(center + half * sign);
            min = min.min(point);
            max = max.max(point);
        }
    }
    min.cmple(max).all().then_some((min, max))
}

struct Wanted {
    owner: ElementId,
    base: f32,
    key: AssetKey,
    local: Mat4,
    frame: Transform,
}

fn full_sync(world: &mut World, state: &mut PlanSymbolPresentation, range: (f32, f32)) {
    // Meshes per owner, for footprints and substitution.
    let mut mesh_query = world.query_filtered::<
        (Entity, Option<&ElementId>, Option<&GeneratedOccurrencePart>),
        With<Mesh3d>,
    >();
    let mut meshes_of: HashMap<ElementId, Vec<Entity>> = HashMap::new();
    for (entity, id, part) in mesh_query.iter(world) {
        if let Some(owner) = part.map(|part| part.owner).or(id.copied()) {
            meshes_of.entry(owner).or_default().push(entity);
        }
    }

    // 1. Which occurrences show which evaluated symbol, and where.
    let mut wanted: HashMap<Entity, Wanted> = HashMap::new();
    let mut evaluated: HashMap<AssetKey, (Vec<PlanStroke>, PlanSegments)> = HashMap::new();
    let mut failures = 0;
    let mut occurrences =
        world.query::<(Entity, &ElementId, &OccurrenceIdentity, &GlobalTransform)>();
    if let Some(defs) = world.try_definitions() {
        for (entity, owner, identity, transform) in occurrences.iter(world) {
            let Some(symbol) = symbol_definition(&defs, &identity.definition_id) else {
                continue;
            };
            let Some(plan) = symbol.body.plan.as_ref() else {
                continue;
            };
            let frame = plan_frame(transform);
            let bounds = footprint(
                world,
                meshes_of.get(owner).map_or(&[], Vec::as_slice),
                &frame,
            );
            let needs_bounds = !plan.is_static() || identity.plan_flip.is_flipped();
            if needs_bounds && bounds.is_none() {
                // Not bounded yet: keep the 3D body until it is.
                continue;
            }
            // An object stands on the level its bottom is on, wherever its
            // origin is (a door's origin may sit above the cut).
            let base = bounds.map_or(0.0, |(min, _)| min.y);
            if !in_range(&frame, base, range) {
                continue;
            }
            let variables = if plan.is_static() {
                PlanVariables::default()
            } else {
                crate::plugins::modeling::plan_symbol::symbol_variables(
                    &defs, &symbol.id, identity, bounds,
                )
            };
            let key: AssetKey = (symbol.id.clone(), variables.key());
            if !evaluated.contains_key(&key)
                && !state
                    .assets
                    .get(&key)
                    .is_some_and(|asset| asset.linework == plan.linework)
            {
                match plan.evaluate(&variables) {
                    Ok(segments) => {
                        evaluated.insert(key.clone(), (plan.linework.clone(), segments));
                    }
                    Err(_) => {
                        failures += 1;
                        continue;
                    }
                }
            }
            let center = bounds.map_or(Vec3::ZERO, |(min, max)| (min + max) / 2.0);
            wanted.insert(
                entity,
                Wanted {
                    owner: *owner,
                    base,
                    key,
                    local: flip_matrix(identity.plan_flip, center),
                    frame,
                },
            );
        }
    }

    // 2. Retained assets: build new evaluations, drop changed linework.
    let stale: Vec<AssetKey> = state
        .assets
        .keys()
        .filter(|key| evaluated.contains_key(*key))
        .cloned()
        .collect();
    for key in stale {
        if let Some(asset) = state.assets.remove(&key) {
            release_asset(world, asset);
        }
    }
    for (key, (linework, segments)) in evaluated {
        let mut gizmo_assets = world.resource_mut::<Assets<GizmoAsset>>();
        let layers = segments
            .iter()
            .map(|(weight, lines)| {
                let mut asset = GizmoAsset::new();
                for (a, b) in lines {
                    asset.line(*a, *b, Color::BLACK);
                }
                (*weight, gizmo_assets.add(asset))
            })
            .collect();
        state.assets.insert(
            key,
            SymbolAsset {
                linework,
                extent: segments_extent(&segments),
                segments,
                layers,
            },
        );
    }

    // 3. Instances: keep matching ones, respawn changed ones, drop the rest.
    let existing: Vec<Entity> = state.instances.keys().copied().collect();
    for entity in existing {
        let keep = wanted.get(&entity).is_some_and(|want| {
            let instance = &state.instances[&entity];
            instance.owner == want.owner
                && instance.key == want.key
                && instance.gizmos.len()
                    == state
                        .assets
                        .get(&want.key)
                        .map_or(0, |asset| asset.layers.len())
                && instance
                    .gizmos
                    .iter()
                    .all(|gizmo| world.get_entity(*gizmo).is_ok())
        });
        if !keep {
            if let Some(instance) = state.instances.remove(&entity) {
                despawn_all(world, &instance.gizmos);
            }
        }
    }
    for (entity, want) in wanted {
        let at = placement(&want.frame, want.base, want.local);
        if let Some(instance) = state.instances.get_mut(&entity) {
            instance.local = want.local;
            instance.base = want.base;
            if instance.placement != at {
                instance.placement = at;
                set_transforms(world, &instance.gizmos, at);
            }
            continue;
        }
        let Some(asset) = state.assets.get(&want.key) else {
            continue;
        };
        let gizmos = asset
            .layers
            .iter()
            .map(|(weight, handle)| {
                world
                    .spawn((
                        PreviewOnly,
                        PlanSymbolGizmo,
                        Gizmo {
                            handle: handle.clone(),
                            line_config: GizmoLineConfig {
                                width: weight.screen_width_px(),
                                ..default()
                            },
                            depth_bias: SYMBOL_DEPTH_BIAS,
                        },
                        at,
                    ))
                    .id()
            })
            .collect();
        state.instances.insert(
            entity,
            SymbolInstance {
                owner: want.owner,
                key: want.key,
                base: want.base,
                local: want.local,
                placement: at,
                gizmos,
            },
        );
    }
    // Drop assets no instance uses any more.
    let used: HashSet<&AssetKey> = state.instances.values().map(|i| &i.key).collect();
    let unused: Vec<AssetKey> = state
        .assets
        .keys()
        .filter(|key| !used.contains(key))
        .cloned()
        .collect();
    for key in unused {
        if let Some(asset) = state.assets.remove(&key) {
            release_asset(world, asset);
        }
    }

    // 4. Hide the substituted occurrences' meshes.
    let owners: HashSet<ElementId> = state.instances.values().map(|i| i.owner).collect();
    let substituted: HashSet<Entity> = owners
        .iter()
        .filter_map(|owner| meshes_of.get(owner))
        .flatten()
        .copied()
        .collect();
    apply_substitution(world, state, substituted);
    if owners != state.owners {
        state.owners = owners;
        if let Some(mut edges) = world.get_resource_mut::<DrawingSceneLiveEdges>() {
            edges.mark_dirty();
        }
    }
    state.stats.evaluation_failures = failures;
    refresh_stats(state);
}

fn update_moved(world: &mut World, state: &mut PlanSymbolPresentation, range: (f32, f32)) {
    let mut query = world.query_filtered::<
        (Entity, &GlobalTransform, &OccurrenceIdentity),
        Changed<GlobalTransform>,
    >();
    let moved: Vec<(Entity, Transform, DefinitionId)> = query
        .iter(world)
        .map(|(entity, transform, identity)| {
            (
                entity,
                plan_frame(transform),
                identity.definition_id.clone(),
            )
        })
        .collect();
    if moved.is_empty() {
        return;
    }
    let mut resync = false;
    for (entity, frame, definition) in moved {
        match state.instances.get_mut(&entity) {
            // Moving off the shown level changes membership.
            Some(instance) if !in_range(&frame, instance.base, range) => resync = true,
            Some(instance) => {
                let at = placement(&frame, instance.base, instance.local);
                if instance.placement != at {
                    instance.placement = at;
                    set_transforms(world, &instance.gizmos, at);
                    state.stats.transform_updates += 1;
                }
            }
            // A symbol-bearing occurrence moved; it may now be on the level.
            None => {
                resync |= world
                    .try_definitions()
                    .is_some_and(|defs| symbol_definition(&defs, &definition).is_some());
            }
        }
    }
    if resync {
        full_sync(world, state, range);
        state.stats.full_syncs += 1;
    }
}

fn set_transforms(world: &mut World, gizmos: &[Entity], placement: Transform) {
    for gizmo in gizmos {
        if let Some(mut transform) = world.get_mut::<Transform>(*gizmo) {
            *transform = placement;
        }
    }
}

fn apply_substitution(
    world: &mut World,
    state: &mut PlanSymbolPresentation,
    substituted: HashSet<Entity>,
) {
    for entity in state.substituted.difference(&substituted) {
        if let Ok(mut entity_mut) = world.get_entity_mut(*entity) {
            entity_mut.remove::<PlanSymbolSubstitute>();
        }
    }
    for entity in substituted.difference(&state.substituted) {
        if let Ok(mut entity_mut) = world.get_entity_mut(*entity) {
            entity_mut.insert(PlanSymbolSubstitute);
        }
    }
    state.substituted = substituted;
}

fn despawn_all(world: &mut World, entities: &[Entity]) {
    for entity in entities {
        if let Ok(entity_mut) = world.get_entity_mut(*entity) {
            entity_mut.despawn();
        }
    }
}

fn release_asset(world: &mut World, asset: SymbolAsset) {
    if let Some(mut gizmo_assets) = world.get_resource_mut::<Assets<GizmoAsset>>() {
        for (_, handle) in asset.layers {
            gizmo_assets.remove(&handle);
        }
    }
}

fn teardown(world: &mut World, state: &mut PlanSymbolPresentation) {
    for (_, instance) in state.instances.drain() {
        despawn_all(world, &instance.gizmos);
    }
    for (_, asset) in std::mem::take(&mut state.assets) {
        release_asset(world, asset);
    }
    apply_substitution(world, state, HashSet::new());
    if !state.owners.is_empty() {
        state.owners.clear();
        if let Some(mut edges) = world.get_resource_mut::<DrawingSceneLiveEdges>() {
            edges.mark_dirty();
        }
    }
    state.observed_range = None;
    state.observed_generation = None;
    refresh_stats(state);
}

fn refresh_stats(state: &mut PlanSymbolPresentation) {
    state.stats.symbol_count = state.assets.len();
    state.stats.instance_count = state.instances.len();
    state.stats.substituted_mesh_count = state.substituted.len();
}

/// `drafting.flip_plan_symbol`: mirror the plan symbol of the given (or
/// selected) occurrences about their footprint centre, as one undoable edit.
pub(crate) fn execute_flip_plan_symbol(
    world: &mut World,
    params: &serde_json::Value,
) -> Result<CommandResult, String> {
    let axis = params
        .get("axis")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("x");
    if !matches!(axis, "x" | "z") {
        return Err("axis must be \"x\" (hinge side) or \"z\" (swing side)".into());
    }
    let targets: Vec<ElementId> = match params.get("element_ids") {
        Some(serde_json::Value::Array(ids)) => ids
            .iter()
            .map(|id| {
                id.as_u64()
                    .map(ElementId)
                    .ok_or("element_ids must be integers")
            })
            .collect::<Result<_, _>>()?,
        _ => world
            .query_filtered::<&ElementId, (With<Selected>, With<OccurrenceIdentity>)>()
            .iter(world)
            .copied()
            .collect(),
    };
    let registry = world.resource::<CapabilityRegistry>();
    let mut before = Vec::new();
    let mut after = Vec::new();
    for id in &targets {
        let snapshot = find_entity_by_element_id_readonly(world, *id)
            .and_then(|entity| world.get_entity(entity).ok())
            .and_then(|entity| registry.capture_snapshot(&entity, world))
            .ok_or_else(|| format!("element {} not found", id.0))?;
        let mut next = snapshot
            .0
            .as_any()
            .downcast_ref::<OccurrenceSnapshot>()
            .ok_or_else(|| format!("element {} is not an occurrence", id.0))?
            .clone();
        let flip = &mut next.identity.plan_flip;
        if axis == "x" {
            flip.x = !flip.x;
        } else {
            flip.z = !flip.z;
        }
        before.push(snapshot);
        after.push(BoxedEntity(Box::new(next)));
    }
    if before.is_empty() {
        return Err("select one or more occurrences, or pass element_ids".into());
    }
    enqueue_apply_entity_changes(
        world,
        ApplyEntityChangesCommand {
            label: "Flip plan symbol",
            before,
            after,
        },
    );
    Ok(CommandResult {
        output: Some(serde_json::json!({
            "flipped": targets.iter().map(|id| id.0).collect::<Vec<_>>(),
            "axis": axis,
        })),
        ..CommandResult::default()
    })
}

/// Exports draw the same symbols the plan view shows.
#[derive(Debug, Default, Clone, Copy)]
pub struct PlanSymbolContributor;

impl DrawingSceneContributor for PlanSymbolContributor {
    fn id(&self) -> &str {
        PLAN_SYMBOL_CONTRIBUTOR
    }

    fn contribute(&self, world: &World, scope: &SceneScope<'_>, out: &mut SceneContribution) {
        if scope.live {
            return;
        }
        let Some(state) = world.get_resource::<PlanSymbolPresentation>() else {
            return;
        };
        for instance in state.instances.values() {
            if !scope.includes(instance.owner) {
                continue;
            }
            let Some(asset) = state.assets.get(&instance.key) else {
                continue;
            };
            let matrix = instance.placement.to_matrix();
            for (weight, segments) in &asset.segments {
                out.lines
                    .extend(segments.iter().map(|(a, b)| ContributedLine {
                        owner: instance.owner,
                        a: matrix.transform_point3(*a),
                        b: matrix.transform_point3(*b),
                        stroke: sheet_stroke(*weight),
                    }));
            }
        }
    }
}

/// Register the presentation (plugin build).
pub(crate) fn register_plan_symbols(app: &mut App) {
    app.init_resource::<PlanSymbolPresentation>()
        .add_systems(
            Update,
            sync_plan_symbols.after(super::plan_cut::sync_plan_cut_plane),
        )
        .add_systems(Startup, |world: &mut World| {
            crate::plugins::drafting_sheet::register_drawing_scene_contributor(
                world,
                PlanSymbolContributor,
            );
        });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::plugins::drafting::DraftingWorkspaceState;
    use crate::plugins::{
        drafting::{plan_cut::sync_plan_cut_plane, PlanLevel, PlanLevelProvider},
        modeling::{
            definition::{
                DefinitionBody, DefinitionKind, DefinitionVisibility, Interface, ParameterSchema,
            },
            plan_symbol::PlanRepresentation,
        },
    };

    pub(crate) fn definition(
        id: &str,
        kind: DefinitionKind,
        plan: Option<PlanRepresentation>,
    ) -> Definition {
        Definition {
            semantic_references: Default::default(),
            visibility: DefinitionVisibility::PublicRoot,
            id: DefinitionId(id.into()),
            base_definition_id: None,
            name: id.into(),
            definition_kind: kind,
            definition_version: 1,
            interface: Interface {
                refinement: None,
                parameters: ParameterSchema::default(),
                void_declaration: None,
                host_capabilities: Vec::new(),
                hosted_requirements: Vec::new(),
                external_context_requirements: Vec::new(),
            },
            body: DefinitionBody {
                plan,
                ..DefinitionBody::default()
            },
            material_assignment: None,
            domain_data: serde_json::Value::Null,
        }
    }

    fn square() -> PlanRepresentation {
        PlanRepresentation {
            category: None,
            linework: vec![PlanStroke::Polyline {
                points: [[0.0, 0.0], [0.6, 0.0], [0.6, 0.6], [0.0, 0.6]]
                    .into_iter()
                    .map(|[x, z]| [x.into(), z.into()])
                    .collect(),
                closed: true,
                weight: PlanLineWeight::Medium,
            }],
            paired_definition: Some(DefinitionId("washer".into())),
        }
    }

    pub(crate) fn levels(_: &World) -> Vec<PlanLevel> {
        [("ground", 0.5), ("upper", 3.2)]
            .into_iter()
            .map(|(key, floor)| PlanLevel {
                key: key.into(),
                label: key.into(),
                floor_elevation_m: floor,
                designated: true,
                floor_element: None,
                cut_height_m: None,
            })
            .collect()
    }

    pub(crate) fn world() -> World {
        let mut world = World::new();
        world.init_definitions();
        world.init_resource::<Assets<GizmoAsset>>();
        world.init_resource::<PlanCutState>();
        world.init_resource::<PlanSymbolPresentation>();
        world.init_resource::<DrawingSceneLiveEdges>();
        world.insert_resource(PlanLevelProvider(levels));
        world.init_resource::<DraftingWorkspaceState>();
        // A 3D washer paired with its plan symbol, and a symbol-less box.
        world.insert_definition(definition(
            "washer",
            DefinitionKind::Solid,
            Some(PlanRepresentation {
                category: None,
                linework: Vec::new(),
                paired_definition: Some(DefinitionId("washer_plan".into())),
            }),
        ));
        world.insert_definition(definition(
            "washer_plan",
            DefinitionKind::Annotation,
            Some(square()),
        ));
        world.insert_definition(definition("box", DefinitionKind::Solid, None));
        world
    }

    fn occurrence(world: &mut World, id: u64, definition: &str, at: Vec3) -> (Entity, Entity) {
        let transform = Transform::from_translation(at).with_rotation(Quat::from_rotation_y(0.5));
        let occurrence = world
            .spawn((
                ElementId(id),
                OccurrenceIdentity::new(DefinitionId(definition.into()), 1),
                transform,
                GlobalTransform::from(transform),
            ))
            .id();
        let part = world
            .spawn((
                GeneratedOccurrencePart {
                    owner: ElementId(id),
                    slot_path: "body".into(),
                    definition_id: DefinitionId(definition.into()),
                },
                Mesh3d(Handle::default()),
            ))
            .id();
        (occurrence, part)
    }

    fn step(world: &mut World) {
        sync_plan_cut_plane(world);
        sync_plan_symbols(world);
        world.clear_trackers();
    }

    fn gizmo_transforms(world: &mut World) -> Vec<Transform> {
        world
            .query_filtered::<&Transform, With<PlanSymbolGizmo>>()
            .iter(world)
            .copied()
            .collect()
    }

    #[test]
    fn paired_occurrences_on_the_shown_level_draw_their_symbol() {
        let mut world = world();
        let (washer, washer_mesh) = occurrence(&mut world, 1, "washer", Vec3::new(2.0, 0.5, 1.0));
        let (_, box_mesh) = occurrence(&mut world, 2, "box", Vec3::new(4.0, 0.5, 1.0));
        let (_, upper_mesh) = occurrence(&mut world, 3, "washer", Vec3::new(2.0, 3.2, 1.0));

        step(&mut world);
        assert!(
            gizmo_transforms(&mut world).is_empty(),
            "nothing outside Floor Plan mode"
        );

        world
            .resource_mut::<DraftingWorkspaceState>()
            .activate_for_test();
        step(&mut world);
        let gizmos = gizmo_transforms(&mut world);
        assert_eq!(
            gizmos.len(),
            1,
            "one weight, one occurrence on the ground level"
        );
        assert!((gizmos[0].translation.x - 2.0).abs() < 1e-5);
        assert!((gizmos[0].rotation.to_euler(EulerRot::YXZ).0 - 0.5).abs() < 1e-4);
        assert!(world.get::<PlanSymbolSubstitute>(washer_mesh).is_some());
        assert!(world.get::<PlanSymbolSubstitute>(box_mesh).is_none());
        assert!(world.get::<PlanSymbolSubstitute>(upper_mesh).is_none());
        let state = world.resource::<PlanSymbolPresentation>();
        assert_eq!(state.substituted_owners(), &HashSet::from([ElementId(1)]));
        assert_eq!(state.stats().symbol_count, 1);
        let syncs = state.stats().full_syncs;

        // Idle frames do no work.
        step(&mut world);
        step(&mut world);
        assert_eq!(
            world
                .resource::<PlanSymbolPresentation>()
                .stats()
                .full_syncs,
            syncs
        );

        // Dragging only moves the gizmo.
        let moved = Transform::from_xyz(3.0, 0.5, 1.0);
        world
            .entity_mut(washer)
            .insert((moved, GlobalTransform::from(moved)));
        step(&mut world);
        let stats = world.resource::<PlanSymbolPresentation>().stats();
        assert_eq!(stats.full_syncs, syncs, "a drag never resynchronises");
        assert_eq!(stats.transform_updates, 1);
        assert!((gizmo_transforms(&mut world)[0].translation.x - 3.0).abs() < 1e-5);

        // Leaving restores every mesh and drops every gizmo.
        world
            .resource_mut::<DraftingWorkspaceState>()
            .deactivate_for_test();
        step(&mut world);
        assert!(gizmo_transforms(&mut world).is_empty());
        assert!(world.get::<PlanSymbolSubstitute>(washer_mesh).is_none());
        assert!(world.resource::<Assets<GizmoAsset>>().is_empty());
    }

    #[test]
    fn a_click_on_a_symbol_finds_its_occurrence() {
        let mut world = world();
        let (washer, _) = occurrence(&mut world, 1, "washer", Vec3::new(2.0, 0.5, 1.0));
        world
            .resource_mut::<DraftingWorkspaceState>()
            .activate_for_test();
        step(&mut world);
        let down = |x: f32, z: f32| Ray3d::new(Vec3::new(x, 10.0, z), Dir3::NEG_Y);

        // The square runs 0..0.6 from the origin, turned 0.5 rad: its middle.
        let middle =
            Vec3::new(2.0, 0.5, 1.0) + Quat::from_rotation_y(0.5) * Vec3::new(0.3, 0.0, 0.3);
        let (hit, distance) =
            plan_symbol_hit(&world, down(middle.x, middle.z)).expect("symbol picked");
        assert_eq!(hit, washer);
        assert!((distance - (10.0 - 0.5 - SYMBOL_LIFT_M)).abs() < 1e-4);
        assert!(
            plan_symbol_hit(&world, down(5.0, 5.0)).is_none(),
            "away from it"
        );

        world
            .resource_mut::<DraftingWorkspaceState>()
            .deactivate_for_test();
        step(&mut world);
        assert!(
            plan_symbol_hit(&world, down(middle.x, middle.z)).is_none(),
            "outside Floor Plan view the 3D body is picked instead"
        );
    }

    #[test]
    fn sized_symbols_wait_for_bounds_and_mirror_about_the_footprint() {
        let mut world = world();
        // A door symbol sized from the footprint: leaf from the hinge jamb.
        let door: PlanRepresentation = serde_json::from_value(serde_json::json!({
            "linework": [{"type": "polyline", "points": [["min_x", 0.0], ["min_x", "-width"]]}]
        }))
        .unwrap();
        world.insert_definition(definition("door", DefinitionKind::Solid, Some(door)));
        let at = Vec3::new(1.0, 0.5, 0.0);
        let transform = Transform::from_translation(at);
        let occurrence = world
            .spawn((
                ElementId(7),
                OccurrenceIdentity::new(DefinitionId("door".into()), 1),
                transform,
                GlobalTransform::from(transform),
            ))
            .id();
        let mesh = world
            .spawn((
                GeneratedOccurrencePart {
                    owner: ElementId(7),
                    slot_path: "body".into(),
                    definition_id: DefinitionId("door".into()),
                },
                Mesh3d(Handle::default()),
                GlobalTransform::from(transform),
            ))
            .id();
        world
            .resource_mut::<DraftingWorkspaceState>()
            .activate_for_test();
        step(&mut world);
        assert!(gizmo_transforms(&mut world).is_empty(), "no bounds yet");

        // Bevy bounds the mesh: a 0.9 m door leaf, 0.1 m thick.
        world.entity_mut(mesh).insert(Aabb::from_min_max(
            Vec3::new(-0.45, 0.0, -0.05),
            Vec3::new(0.45, 2.1, 0.05),
        ));
        step(&mut world);
        let segment = |world: &mut World| {
            let state = world.resource::<PlanSymbolPresentation>();
            let instance = &state.instances[&occurrence];
            let (a, b) = state.assets[&instance.key].segments[0].1[0];
            let m = instance.placement.to_matrix();
            (m.transform_point3(a), m.transform_point3(b))
        };
        let (a, b) = segment(&mut world);
        assert!((a - Vec3::new(0.55, 0.505, 0.0)).length() < 1e-4, "{a}");
        assert!((b - Vec3::new(0.55, 0.505, -0.9)).length() < 1e-4, "{b}");

        // Flip the hinge side: the leaf moves to the other jamb.
        let mut identity = world.get::<OccurrenceIdentity>(occurrence).unwrap().clone();
        identity.plan_flip.x = true;
        world.entity_mut(occurrence).insert(identity);
        step(&mut world);
        let (a, b) = segment(&mut world);
        assert!((a - Vec3::new(1.45, 0.505, 0.0)).length() < 1e-4, "{a}");
        assert!((b - Vec3::new(1.45, 0.505, -0.9)).length() < 1e-4, "{b}");

        // Dragging keeps the mirror and only moves the gizmo.
        let syncs = world
            .resource::<PlanSymbolPresentation>()
            .stats()
            .full_syncs;
        let moved = Transform::from_xyz(2.0, 0.5, 0.0);
        world
            .entity_mut(occurrence)
            .insert((moved, GlobalTransform::from(moved)));
        step(&mut world);
        assert_eq!(
            world
                .resource::<PlanSymbolPresentation>()
                .stats()
                .full_syncs,
            syncs
        );
        let (a, _) = segment(&mut world);
        assert!((a - Vec3::new(2.45, 0.505, 0.0)).length() < 1e-4, "{a}");
    }

    #[test]
    fn export_contributes_the_shown_symbols_only_outside_the_live_view() {
        let mut world = world();
        occurrence(&mut world, 1, "washer", Vec3::new(2.0, 0.5, 1.0));
        world
            .resource_mut::<DraftingWorkspaceState>()
            .activate_for_test();
        step(&mut world);
        let view = crate::plugins::drafting_sheet::SheetView {
            eye: Vec3::new(0.0, 10.0, 0.0),
            target: Vec3::ZERO,
            up: Vec3::NEG_Z,
            ortho_height_m: 10.0,
            aspect: 1.0,
            scale_denominator: 50.0,
            margin_mm: 10.0,
        };
        let contribute = |live| {
            let mut out = SceneContribution::default();
            PlanSymbolContributor.contribute(
                &world,
                &SceneScope {
                    view: &view,
                    policy_id: None,
                    members: None,
                    live,
                },
                &mut out,
            );
            out.lines
        };
        assert!(
            contribute(true).is_empty(),
            "the GPU presentation draws live"
        );
        let lines = contribute(false);
        assert_eq!(lines.len(), 4);
        assert!(lines.iter().all(|line| line.owner == ElementId(1)));
        assert!(lines
            .iter()
            .all(|line| (line.a.y - 0.5 - SYMBOL_LIFT_M).abs() < 1e-5));
    }
}
