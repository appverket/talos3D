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

use bevy::prelude::*;
use serde::Serialize;

use crate::plugins::{
    definition_preview_scene::PreviewOnly,
    drafting_sheet::{
        ContributedLine, DrawingSceneContributor, DrawingSceneLiveEdges, SceneContribution,
        SceneScope, SheetStroke,
    },
    identity::ElementId,
    modeling::{
        definition::{Definition, DefinitionId, DefinitionLookup},
        definition_assets::DefinitionWorldExt,
        occurrence::{GeneratedOccurrencePart, OccurrenceIdentity},
        plan_symbol::{resolve_plan_symbol, PlanLineWeight, PlanStroke},
    },
    registry_generation::RegistryGeneration,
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
    pub full_syncs: u64,
    pub transform_updates: u64,
    pub last_sync_micros: u64,
}

struct SymbolAsset {
    linework: Vec<PlanStroke>,
    layers: Vec<(PlanLineWeight, Handle<GizmoAsset>)>,
}

struct SymbolInstance {
    owner: ElementId,
    symbol: DefinitionId,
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
    assets: HashMap<DefinitionId, SymbolAsset>,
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

/// Owners whose meshes are replaced by plan symbols, when any are.
#[must_use]
pub fn plan_symbol_substituted_owners(world: &World) -> Option<&HashSet<ElementId>> {
    world
        .get_resource::<PlanSymbolPresentation>()
        .map(PlanSymbolPresentation::substituted_owners)
        .filter(|owners| !owners.is_empty())
}

fn line_width_px(weight: PlanLineWeight) -> f32 {
    match weight {
        PlanLineWeight::Fine => 1.0,
        PlanLineWeight::Medium => 1.6,
        PlanLineWeight::Heavy => 2.6,
    }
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

/// Seen from above, keep only the yaw of an occurrence's placement.
fn plan_placement(transform: &GlobalTransform) -> Transform {
    let (_, rotation, translation) = transform.to_scale_rotation_translation();
    let x = rotation * Vec3::X;
    let yaw = (-x.z).atan2(x.x);
    Transform {
        translation: translation + Vec3::Y * SYMBOL_LIFT_M,
        rotation: Quat::from_rotation_y(yaw),
        scale: Vec3::ONE,
    }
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
    changed_identity.iter(world).next().is_some()
        || added_parts.iter(world).next().is_some()
        || state
            .instances
            .keys()
            .any(|entity| world.get::<OccurrenceIdentity>(*entity).is_none())
}

fn in_range(placement: &Transform, range: (f32, f32)) -> bool {
    let y = placement.translation.y - SYMBOL_LIFT_M;
    y >= range.0 && y <= range.1
}

fn full_sync(world: &mut World, state: &mut PlanSymbolPresentation, range: (f32, f32)) {
    // 1. Which occurrences show which symbol, and where.
    let mut wanted: HashMap<Entity, (ElementId, DefinitionId, Transform)> = HashMap::new();
    let mut linework: HashMap<DefinitionId, Vec<PlanStroke>> = HashMap::new();
    let mut occurrences =
        world.query::<(Entity, &ElementId, &OccurrenceIdentity, &GlobalTransform)>();
    if let Some(defs) = world.try_definitions() {
        for (entity, owner, identity, transform) in occurrences.iter(world) {
            let placement = plan_placement(transform);
            if !in_range(&placement, range) {
                continue;
            }
            let Some(symbol) = symbol_definition(&defs, &identity.definition_id) else {
                continue;
            };
            let Some(plan) = symbol.body.plan.as_ref() else {
                continue;
            };
            linework
                .entry(symbol.id.clone())
                .or_insert_with(|| plan.linework.clone());
            wanted.insert(entity, (*owner, symbol.id.clone(), placement));
        }
    }

    // 2. Retained assets, rebuilt only when a symbol's linework changed.
    state
        .assets
        .retain(|id, asset| linework.get(id).is_some_and(|l| *l == asset.linework));
    for (id, strokes) in &linework {
        if state.assets.contains_key(id) {
            continue;
        }
        let representation = crate::plugins::modeling::plan_symbol::PlanRepresentation {
            linework: strokes.clone(),
            paired_definition: None,
        };
        let mut gizmo_assets = world.resource_mut::<Assets<GizmoAsset>>();
        let layers = representation
            .local_segments()
            .into_iter()
            .map(|(weight, segments)| {
                let mut asset = GizmoAsset::new();
                for (a, b) in segments {
                    asset.line(a, b, Color::BLACK);
                }
                (weight, gizmo_assets.add(asset))
            })
            .collect();
        state.assets.insert(
            id.clone(),
            SymbolAsset {
                linework: strokes.clone(),
                layers,
            },
        );
    }

    // 3. Instances: keep matching ones, respawn changed ones, drop the rest.
    let existing: Vec<Entity> = state.instances.keys().copied().collect();
    for entity in existing {
        let keep = wanted.get(&entity).is_some_and(|(owner, symbol, _)| {
            let instance = &state.instances[&entity];
            instance.owner == *owner
                && instance.symbol == *symbol
                && instance.gizmos.len()
                    == state
                        .assets
                        .get(symbol)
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
    for (entity, (owner, symbol, placement)) in &wanted {
        if let Some(instance) = state.instances.get_mut(entity) {
            if instance.placement != *placement {
                instance.placement = *placement;
                set_transforms(world, &instance.gizmos, *placement);
            }
            continue;
        }
        let Some(asset) = state.assets.get(symbol) else {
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
                                width: line_width_px(*weight),
                                ..default()
                            },
                            depth_bias: SYMBOL_DEPTH_BIAS,
                        },
                        *placement,
                    ))
                    .id()
            })
            .collect();
        state.instances.insert(
            *entity,
            SymbolInstance {
                owner: *owner,
                symbol: symbol.clone(),
                placement: *placement,
                gizmos,
            },
        );
    }
    // Drop assets no instance uses any more.
    let used: HashSet<&DefinitionId> = state.instances.values().map(|i| &i.symbol).collect();
    let unused: Vec<DefinitionId> = state
        .assets
        .keys()
        .filter(|id| !used.contains(id))
        .cloned()
        .collect();
    for id in unused {
        if let Some(asset) = state.assets.remove(&id) {
            release_asset(world, asset);
        }
    }

    // 4. Hide the substituted occurrences' meshes.
    let owners: HashSet<ElementId> = state.instances.values().map(|i| i.owner).collect();
    let mut meshes =
        world.query_filtered::<(Entity, Option<&ElementId>, Option<&GeneratedOccurrencePart>), With<Mesh3d>>();
    let substituted: HashSet<Entity> = meshes
        .iter(world)
        .filter(|(_, id, part)| {
            part.map(|part| part.owner)
                .or(id.copied())
                .is_some_and(|owner| owners.contains(&owner))
        })
        .map(|(entity, _, _)| entity)
        .collect();
    apply_substitution(world, state, substituted);
    if owners != state.owners {
        state.owners = owners;
        if let Some(mut edges) = world.get_resource_mut::<DrawingSceneLiveEdges>() {
            edges.mark_dirty();
        }
    }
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
                plan_placement(transform),
                identity.definition_id.clone(),
            )
        })
        .collect();
    if moved.is_empty() {
        return;
    }
    let mut resync = false;
    for (entity, placement, definition) in moved {
        match state.instances.get_mut(&entity) {
            // Moving off the shown level changes membership.
            Some(_) if !in_range(&placement, range) => resync = true,
            Some(instance) => {
                if instance.placement != placement {
                    instance.placement = placement;
                    set_transforms(world, &instance.gizmos, placement);
                    state.stats.transform_updates += 1;
                }
            }
            // A symbol-bearing occurrence moved onto the shown level.
            None => {
                resync |= in_range(&placement, range)
                    && world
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
        let (Some(state), Some(defs)) = (
            world.get_resource::<PlanSymbolPresentation>(),
            world.try_definitions(),
        ) else {
            return;
        };
        for instance in state.instances.values() {
            if !scope.includes(instance.owner) {
                continue;
            }
            let Some(plan) = defs
                .get(&instance.symbol)
                .and_then(|definition| definition.body.plan.as_ref())
            else {
                continue;
            };
            let matrix = instance.placement.to_matrix();
            for (weight, segments) in plan.local_segments() {
                out.lines
                    .extend(segments.into_iter().map(|(a, b)| ContributedLine {
                        owner: instance.owner,
                        a: matrix.transform_point3(a),
                        b: matrix.transform_point3(b),
                        stroke: sheet_stroke(weight),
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
mod tests {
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

    fn definition(id: &str, kind: DefinitionKind, plan: Option<PlanRepresentation>) -> Definition {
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
            linework: vec![PlanStroke::Polyline {
                points: vec![[0.0, 0.0], [0.6, 0.0], [0.6, 0.6], [0.0, 0.6]],
                closed: true,
                weight: PlanLineWeight::Medium,
            }],
            paired_definition: Some(DefinitionId("washer".into())),
        }
    }

    fn levels(_: &World) -> Vec<PlanLevel> {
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

    fn world() -> World {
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
