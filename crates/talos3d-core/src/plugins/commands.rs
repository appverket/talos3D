use crate::plugins::modeling::definition_assets::DefinitionWorldExt;
use std::collections::HashMap;

use bevy::{ecs::world::EntityRef, prelude::*};

use crate::{
    authored_entity::{BoxedEntity, EntityScope},
    capability_registry::CapabilityRegistry,
    plugins::{
        history::{EditorCommand, HistorySet, PendingCommandQueue},
        identity::{ElementId, ElementIdAllocator},
        modeling::{
            definition::Definition,
            dependency_graph::stamp_authored_entity_dependencies,
            generic_snapshot::PrimitiveSnapshot,
            mesh_generation::NeedsMesh,
            occurrence::ChangedDefinitions,
            primitives::{
                BoxPrimitive, CylinderPrimitive, PlanePrimitive, Polyline, ShapeRotation,
                SpherePrimitive, TriangleMesh,
            },
            snapshots::{PolylineSnapshot, TriangleMeshSnapshot},
        },
    },
};

use crate::plugins::drafting::authoring::{
    active_draft_membership_target, active_drafting_frame, draft_membership_add_snapshots,
};
use crate::plugins::modeling::group::{
    compose_snapshot_into_frame, group_membership_add_snapshots, GroupEditContext, GroupFrame,
    GroupMembers, GroupSnapshot,
};
#[cfg(feature = "model-api")]
use crate::plugins::modeling::void_declaration::{OpeningContext, VoidLink, VoidPlacementOutcome};

pub struct CommandPlugin;

impl Plugin for CommandPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<CreateBoxCommand>()
            .add_message::<CreateCylinderCommand>()
            .add_message::<CreateSphereCommand>()
            .add_message::<CreatePlaneCommand>()
            .add_message::<CreatePolylineCommand>()
            .add_message::<CreateTriangleMeshCommand>()
            .add_message::<CreateEntityCommand>()
            .add_message::<BeginCommandGroup>()
            .add_message::<EndCommandGroup>()
            .add_message::<DeleteEntitiesCommand>()
            .add_message::<ResolvedDeleteEntitiesCommand>()
            .add_message::<ApplyEntityChangesCommand>()
            .add_systems(
                Update,
                (
                    queue_begin_command_groups,
                    queue_create_entity_commands,
                    queue_create_box_commands,
                    queue_create_cylinder_commands,
                    queue_create_sphere_commands,
                    queue_create_plane_commands,
                    queue_create_polyline_commands,
                    queue_create_triangle_mesh_commands,
                    queue_delete_entities_commands,
                    queue_apply_entity_changes_commands,
                    queue_end_command_groups,
                )
                    .chain()
                    .in_set(HistorySet::Queue),
            );
    }
}

#[derive(Message, Debug, Clone)]
pub struct CreateBoxCommand {
    pub centre: Vec3,
    pub half_extents: Vec3,
}

#[derive(Message, Debug, Clone)]
pub struct CreateCylinderCommand {
    pub centre: Vec3,
    pub radius: f32,
    pub height: f32,
}

#[derive(Message, Debug, Clone)]
pub struct CreateSphereCommand {
    pub centre: Vec3,
    pub radius: f32,
}

#[derive(Message, Debug, Clone)]
pub struct CreatePlaneCommand {
    pub corner_a: Vec2,
    pub corner_b: Vec2,
    pub elevation: f32,
}

#[derive(Message, Debug, Clone)]
pub struct CreatePolylineCommand {
    pub points: Vec<Vec3>,
}

#[derive(Message, Debug, Clone)]
pub struct CreateTriangleMeshCommand {
    pub vertices: Vec<Vec3>,
    pub faces: Vec<[u32; 3]>,
    pub normals: Option<Vec<Vec3>>,
    pub name: Option<String>,
}

#[derive(Message, Debug, Clone)]
pub struct CreateEntityCommand {
    pub snapshot: BoxedEntity,
}

#[derive(Message, Debug, Clone, Copy)]
pub struct BeginCommandGroup {
    pub label: &'static str,
}

#[derive(Message, Debug, Clone, Copy)]
pub struct EndCommandGroup;

#[derive(Message, Debug, Clone)]
pub struct DeleteEntitiesCommand {
    pub element_ids: Vec<ElementId>,
}

#[derive(Message, Debug, Clone)]
pub struct ResolvedDeleteEntitiesCommand {
    pub element_ids: Vec<ElementId>,
}

#[derive(Message, Debug, Clone)]
pub struct ApplyEntityChangesCommand {
    pub label: &'static str,
    pub before: Vec<BoxedEntity>,
    pub after: Vec<BoxedEntity>,
}

struct CreateEntityHistoryCommand {
    snapshot: BoxedEntity,
}

impl EditorCommand for CreateEntityHistoryCommand {
    fn label(&self) -> &'static str {
        if let Some(label) = self.snapshot.0.creation_label() {
            return label;
        }
        match self.snapshot.type_name() {
            "box" => "Create box",
            "cylinder" => "Create cylinder",
            "sphere" => "Create sphere",
            "plane" => "Create plane",
            "guide_line" => "Create guide line",
            "dimension_line" => "Create dimension line",
            "profile_extrusion" => "Create profile extrusion",
            "face_profile_feature" => "Create profile feature",
            "profile_sweep" => "Create profile sweep",
            "profile_revolve" => "Create profile revolve",
            "csg" => "Create CSG boolean",
            "polyline" => "Create polyline",
            _ => "Create entity",
        }
    }

    fn apply(&mut self, world: &mut World) {
        self.snapshot.apply_to(world);
        stamp_authored_entity_dependencies(world, &self.snapshot);
    }

    fn undo(&mut self, world: &mut World) {
        self.snapshot.remove_from(world);
    }
}

struct DeleteEntitiesHistoryCommand {
    snapshots: Vec<BoxedEntity>,
}

impl EditorCommand for DeleteEntitiesHistoryCommand {
    fn label(&self) -> &'static str {
        "Delete selection"
    }

    fn apply(&mut self, world: &mut World) {
        for snapshot in &self.snapshots {
            snapshot.remove_from(world);
        }
    }

    fn undo(&mut self, world: &mut World) {
        for snapshot in &self.snapshots {
            snapshot.apply_to(world);
            stamp_authored_entity_dependencies(world, snapshot);
        }
    }
}

struct ModifyEntitiesHistoryCommand {
    refusal: Option<String>,
    label: &'static str,
    before: Vec<BoxedEntity>,
    after: Vec<BoxedEntity>,
}

impl EditorCommand for ModifyEntitiesHistoryCommand {
    fn label(&self) -> &'static str {
        self.label
    }

    fn preflight(&self, _world: &World) -> Option<crate::semantics::Refusal> {
        self.refusal
            .as_ref()
            .map(|reason| crate::semantics::Refusal {
                violated: None,
                reason: reason.clone(),
                observed: self.label.into(),
                repair: "Revise the edit using the reported constraint.".into(),
                contrasts: Vec::new(),
            })
    }

    fn apply(&mut self, world: &mut World) {
        apply_snapshot_changes(world, &self.after, &self.before);
    }

    fn undo(&mut self, world: &mut World) {
        apply_snapshot_changes(world, &self.before, &self.after);
    }
}

/// Before/after snapshots that add `member` to `container`, or `None` when the
/// container is gone or already holds the member.
type MembershipAddSnapshots =
    fn(&World, ElementId, ElementId) -> Option<(BoxedEntity, BoxedEntity)>;

/// Adds a freshly created entity to a container, resolving the container's
/// snapshots when the command applies rather than when it is queued.
///
/// Several creates queued in one frame (a batched agent call, a multi-create
/// tool) would otherwise each capture the same stale container snapshot, and
/// the last one applied would silently drop the earlier members. Resolving at
/// apply time extends the container's current membership; the resolved pair is
/// kept so undo and redo restore exactly what was applied. The edit still runs
/// through the shared `core.authored_changes` plan; a refusal leaves the
/// membership unapplied and is logged.
struct AddMembershipHistoryCommand {
    label: &'static str,
    container: ElementId,
    member: ElementId,
    snapshots: MembershipAddSnapshots,
    resolved: Option<(BoxedEntity, BoxedEntity)>,
}

impl AddMembershipHistoryCommand {
    fn resolve(&self, world: &World) -> Option<(BoxedEntity, BoxedEntity)> {
        let (before, after) = (self.snapshots)(world, self.container, self.member)?;
        match prepare_entity_changes(
            world,
            ApplyEntityChangesCommand {
                label: self.label,
                before: vec![before.clone()],
                after: vec![after.clone()],
            },
        ) {
            Ok(_) => Some((before, after)),
            Err(reason) => {
                warn!("{} refused for {:?}: {reason}", self.label, self.member);
                None
            }
        }
    }
}

impl EditorCommand for AddMembershipHistoryCommand {
    fn label(&self) -> &'static str {
        self.label
    }

    fn apply(&mut self, world: &mut World) {
        if self.resolved.is_none() {
            self.resolved = self.resolve(world);
        }
        if let Some((before, after)) = &self.resolved {
            apply_snapshot_changes(
                world,
                std::slice::from_ref(after),
                std::slice::from_ref(before),
            );
        }
    }

    fn undo(&mut self, world: &mut World) {
        if let Some((before, after)) = &self.resolved {
            apply_snapshot_changes(
                world,
                std::slice::from_ref(before),
                std::slice::from_ref(after),
            );
        }
    }
}

fn apply_snapshot_changes(world: &mut World, target: &[BoxedEntity], previous: &[BoxedEntity]) {
    let previous_by_id: HashMap<_, _> = previous
        .iter()
        .map(|snapshot| (snapshot.element_id(), snapshot))
        .collect();

    for snapshot in target {
        snapshot.apply_with_previous(world, previous_by_id.get(&snapshot.element_id()).copied());
        stamp_authored_entity_dependencies(world, snapshot);
    }
}

fn queue_create_box_commands(world: &mut World) {
    let commands: Vec<CreateBoxCommand> = world
        .resource_mut::<Messages<CreateBoxCommand>>()
        .drain()
        .collect();
    for command in commands {
        enqueue_create_box(world, command);
    }
}

fn queue_begin_command_groups(world: &mut World) {
    let commands: Vec<BeginCommandGroup> = world
        .resource_mut::<Messages<BeginCommandGroup>>()
        .drain()
        .collect();
    let mut queue = world.resource_mut::<PendingCommandQueue>();
    for command in commands {
        queue.begin_group(command.label);
    }
}

fn queue_create_entity_commands(world: &mut World) {
    let commands: Vec<CreateEntityCommand> = world
        .resource_mut::<Messages<CreateEntityCommand>>()
        .drain()
        .collect();
    for command in commands {
        enqueue_create_boxed_entity(world, command.snapshot);
    }
}

fn queue_create_cylinder_commands(world: &mut World) {
    let commands: Vec<CreateCylinderCommand> = world
        .resource_mut::<Messages<CreateCylinderCommand>>()
        .drain()
        .collect();
    for command in commands {
        enqueue_create_cylinder(world, command);
    }
}

fn queue_create_sphere_commands(world: &mut World) {
    let commands: Vec<CreateSphereCommand> = world
        .resource_mut::<Messages<CreateSphereCommand>>()
        .drain()
        .collect();
    for command in commands {
        enqueue_create_sphere(world, command);
    }
}

fn queue_create_plane_commands(world: &mut World) {
    let commands: Vec<CreatePlaneCommand> = world
        .resource_mut::<Messages<CreatePlaneCommand>>()
        .drain()
        .collect();
    for command in commands {
        enqueue_create_plane(world, command);
    }
}

fn queue_create_polyline_commands(world: &mut World) {
    let commands: Vec<CreatePolylineCommand> = world
        .resource_mut::<Messages<CreatePolylineCommand>>()
        .drain()
        .collect();
    for command in commands {
        enqueue_create_polyline(world, command);
    }
}

fn queue_create_triangle_mesh_commands(world: &mut World) {
    let commands: Vec<CreateTriangleMeshCommand> = world
        .resource_mut::<Messages<CreateTriangleMeshCommand>>()
        .drain()
        .collect();
    for command in commands {
        enqueue_create_triangle_mesh(world, command);
    }
}

fn queue_delete_entities_commands(world: &mut World) {
    let resolved_from_requests = {
        let commands: Vec<DeleteEntitiesCommand> = world
            .resource_mut::<Messages<DeleteEntitiesCommand>>()
            .drain()
            .collect();
        let registry = world.resource::<CapabilityRegistry>();
        commands
            .into_iter()
            .map(|command| ResolvedDeleteEntitiesCommand {
                element_ids: registry.expand_delete_ids(world, &command.element_ids),
            })
            .collect::<Vec<_>>()
    };
    let mut commands = world
        .resource_mut::<Messages<ResolvedDeleteEntitiesCommand>>()
        .drain()
        .collect::<Vec<_>>();
    commands.extend(resolved_from_requests);

    // Collect all history commands first (immutable borrow), then push them (mutable borrow).
    let history_commands: Vec<Box<dyn EditorCommand>> = commands
        .iter()
        .filter_map(|command| {
            let (parametric, rest) =
                crate::plugins::parametric_mcp::edit::split_delete(world, &command.element_ids);
            let (snapshots, repair_before, repair_after) = capture_delete_snapshots(world, &rest);
            let ordinary = if snapshots.is_empty() {
                None
            } else if repair_before.is_empty() {
                Some(Box::new(DeleteEntitiesHistoryCommand { snapshots }) as Box<dyn EditorCommand>)
            } else {
                Some(Box::new(DeleteWithAggregateRepairCommand {
                    delete_snapshots: snapshots,
                    repair_before,
                    repair_after,
                }) as Box<dyn EditorCommand>)
            };
            match (ordinary, parametric) {
                (Some(a), Some(b)) => Some(crate::plugins::history::group(
                    "Delete selection",
                    vec![a, b],
                )),
                (a, b) => a.or(b),
            }
        })
        .collect();

    let mut queue = world.resource_mut::<PendingCommandQueue>();
    for command in history_commands {
        queue.commands.push(command);
    }
}

/// Shared deletion capture, including repairs to surviving group/assembly membership.
pub(crate) fn capture_delete_snapshots(
    world: &World,
    element_ids: &[ElementId],
) -> (Vec<BoxedEntity>, Vec<BoxedEntity>, Vec<BoxedEntity>) {
    use crate::plugins::modeling::{
        assembly::{AssemblySnapshot, SemanticAssembly},
        composite_solid::CompositeSolid,
    };
    let registry = world.resource::<CapabilityRegistry>();

    let mut snapshots: Vec<BoxedEntity> = element_ids
        .iter()
        .filter_map(|element_id| {
            let mut q = world.try_query::<EntityRef>().unwrap();
            let entity_ref = q
                .iter(world)
                .find(|entity_ref| entity_ref.get::<ElementId>().copied() == Some(*element_id))?;
            registry.capture_snapshot(&entity_ref, world)
        })
        .collect();

    if snapshots.is_empty() {
        return (Vec::new(), Vec::new(), Vec::new());
    }

    snapshots.sort_by_key(snapshot_dependency_order);

    // Capture before/after snapshots of surviving aggregates that will
    // lose members. A delete must never leave a semantic assembly or a
    // plain authored group pointing at entities that no longer exist.
    let deleted_ids = &element_ids;
    let mut repair_before = Vec::new();
    let mut repair_after = Vec::new();

    let mut q = world.try_query::<EntityRef>().unwrap();
    for entity_ref in q.iter(world) {
        let Some(eid) = entity_ref.get::<ElementId>() else {
            continue;
        };
        if deleted_ids.contains(eid) {
            continue;
        }

        if let Some(assembly) = entity_ref.get::<SemanticAssembly>() {
            if assembly
                .members
                .iter()
                .any(|member| deleted_ids.contains(&member.target))
            {
                if let Some(before) = registry.capture_snapshot(&entity_ref, world) {
                    let mut pruned = assembly.clone();
                    pruned.members.retain(|m| !deleted_ids.contains(&m.target));
                    let after = AssemblySnapshot {
                        element_id: *eid,
                        assembly: pruned,
                        refinement_state: entity_ref
                            .get::<crate::plugins::refinement::RefinementStateComponent>()
                            .map(|component| component.state),
                        obligations: entity_ref
                            .get::<crate::plugins::refinement::ObligationSet>()
                            .cloned(),
                        claim_grounding: entity_ref
                            .get::<crate::plugins::refinement::ClaimGrounding>()
                            .cloned(),
                        authoring_provenance: entity_ref
                            .get::<crate::plugins::refinement::AuthoringProvenance>()
                            .cloned(),
                    };
                    repair_before.push(before);
                    repair_after.push(BoxedEntity::from(after));
                }
            }
        }

        if let Some(group) = entity_ref.get::<GroupMembers>() {
            if group
                .member_ids
                .iter()
                .any(|member_id| deleted_ids.contains(member_id))
            {
                if let Some(before) = registry.capture_snapshot(&entity_ref, world) {
                    let after = GroupSnapshot {
                        element_id: *eid,
                        name: group.name.clone(),
                        member_ids: group
                            .member_ids
                            .iter()
                            .copied()
                            .filter(|member_id| !deleted_ids.contains(member_id))
                            .collect(),
                        frame: group.frame,
                        composite: entity_ref.get::<CompositeSolid>().cloned(),
                        linked_model: group.linked_model.clone(),
                        cached_bounds: None,
                    };
                    repair_before.push(before);
                    repair_after.push(BoxedEntity::from(after));
                }
            }
        }
    }

    (snapshots, repair_before, repair_after)
}

/// Composite command: delete entities + repair surviving aggregate memberships
/// in one undo step.
struct DeleteWithAggregateRepairCommand {
    delete_snapshots: Vec<BoxedEntity>,
    repair_before: Vec<BoxedEntity>,
    repair_after: Vec<BoxedEntity>,
}

impl EditorCommand for DeleteWithAggregateRepairCommand {
    fn label(&self) -> &'static str {
        "Delete selection"
    }

    fn apply(&mut self, world: &mut World) {
        // First apply aggregate repairs (prune stale members).
        apply_snapshot_changes(world, &self.repair_after, &self.repair_before);
        // Then delete the entities.
        for snapshot in &self.delete_snapshots {
            snapshot.remove_from(world);
        }
    }

    fn undo(&mut self, world: &mut World) {
        // First restore deleted entities.
        for snapshot in &self.delete_snapshots {
            snapshot.apply_to(world);
            stamp_authored_entity_dependencies(world, snapshot);
        }
        // Then restore original aggregate membership.
        apply_snapshot_changes(world, &self.repair_before, &self.repair_after);
    }
}

fn queue_apply_entity_changes_commands(world: &mut World) {
    let commands: Vec<ApplyEntityChangesCommand> = world
        .resource_mut::<Messages<ApplyEntityChangesCommand>>()
        .drain()
        .collect();
    for command in commands {
        enqueue_apply_entity_changes(world, command);
    }
}

fn queue_end_command_groups(world: &mut World) {
    let commands: Vec<EndCommandGroup> = world
        .resource_mut::<Messages<EndCommandGroup>>()
        .drain()
        .collect();
    let mut queue = world.resource_mut::<PendingCommandQueue>();
    for _ in commands {
        queue.end_group();
    }
}

/// Refuse a procedural transaction while any user command event is pending.
/// These events must not accidentally become part of its rollback/undo group.
#[cfg(feature = "model-api")]
pub(crate) fn has_pending_command_events(world: &World) -> bool {
    macro_rules! pending { ($($ty:ty),*) => { false $(|| world.get_resource::<Messages<$ty>>().is_some_and(|events| !events.is_empty()))* }; }
    pending!(
        BeginCommandGroup,
        EndCommandGroup,
        CreateEntityCommand,
        CreateBoxCommand,
        CreateCylinderCommand,
        CreateSphereCommand,
        CreatePlaneCommand,
        CreatePolylineCommand,
        CreateTriangleMeshCommand,
        DeleteEntitiesCommand,
        ApplyEntityChangesCommand
    )
}

/// Flush the existing command/history pipeline for synchronous capability recipes.
/// Recipes enqueue ordinary commands; this uses the same admissibility gate as
/// interactive and MCP edits. Call within the owning authoring transaction.
pub fn flush_queued_commands(world: &mut World) {
    queue_command_events(world);
    super::history::apply_pending_history_commands(world);
}

/// Flush queued commands and fail when history refused any of them.
///
/// Callers that report ids for what they queued use this so a refusal (Draft
/// policy, semantic kernel, constraint) is never reported as success. A refused
/// command group applied nothing, so the error is the whole story.
pub fn flush_queued_commands_checked(world: &mut World) -> Result<(), String> {
    use crate::plugins::history::SemanticEnforcement;
    let seen = world
        .get_resource::<SemanticEnforcement>()
        .map_or(0, |enforcement| enforcement.refusals.len());
    flush_queued_commands(world);
    let refusals: Vec<String> = world
        .get_resource::<SemanticEnforcement>()
        .map(|enforcement| {
            enforcement
                .refusals
                .iter()
                .skip(seen)
                .map(crate::semantics::Refusal::summary)
                .collect()
        })
        .unwrap_or_default();
    if refusals.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "Operation refused before any change was committed: {}",
            refusals.join("; ")
        ))
    }
}

pub(crate) fn queue_command_events(world: &mut World) {
    queue_begin_command_groups(world);
    queue_create_entity_commands(world);
    queue_create_box_commands(world);
    queue_create_cylinder_commands(world);
    queue_create_sphere_commands(world);
    queue_create_plane_commands(world);
    queue_create_polyline_commands(world);
    queue_create_triangle_mesh_commands(world);
    queue_delete_entities_commands(world);
    queue_apply_entity_changes_commands(world);
    queue_end_command_groups(world);
}

pub(crate) fn enqueue_create_box(world: &mut World, command: CreateBoxCommand) -> ElementId {
    let element_id = world.resource_mut::<ElementIdAllocator>().next_id();
    enqueue_create_boxed_entity(
        world,
        PrimitiveSnapshot {
            element_id,
            primitive: BoxPrimitive {
                centre: command.centre,
                half_extents: command.half_extents,
            },
            rotation: ShapeRotation::default(),
            layer: None,
            material_assignment: None,
            opening_context: None,
            subobject_display_overrides: None,
        }
        .into(),
    );
    element_id
}

pub(crate) fn enqueue_create_cylinder(
    world: &mut World,
    command: CreateCylinderCommand,
) -> ElementId {
    let element_id = world.resource_mut::<ElementIdAllocator>().next_id();
    enqueue_create_boxed_entity(
        world,
        PrimitiveSnapshot {
            element_id,
            primitive: CylinderPrimitive {
                centre: command.centre,
                radius: command.radius,
                height: command.height,
            },
            rotation: ShapeRotation::default(),
            layer: None,
            material_assignment: None,
            opening_context: None,
            subobject_display_overrides: None,
        }
        .into(),
    );
    element_id
}

pub(crate) fn enqueue_create_sphere(world: &mut World, command: CreateSphereCommand) -> ElementId {
    let element_id = world.resource_mut::<ElementIdAllocator>().next_id();
    enqueue_create_boxed_entity(
        world,
        PrimitiveSnapshot {
            element_id,
            primitive: SpherePrimitive {
                centre: command.centre,
                radius: command.radius,
            },
            rotation: ShapeRotation::default(),
            layer: None,
            material_assignment: None,
            opening_context: None,
            subobject_display_overrides: None,
        }
        .into(),
    );
    element_id
}

pub(crate) fn enqueue_create_plane(world: &mut World, command: CreatePlaneCommand) -> ElementId {
    let element_id = world.resource_mut::<ElementIdAllocator>().next_id();
    enqueue_create_boxed_entity(
        world,
        PrimitiveSnapshot {
            element_id,
            primitive: PlanePrimitive {
                corner_a: command.corner_a,
                corner_b: command.corner_b,
                elevation: command.elevation,
            },
            rotation: ShapeRotation::default(),
            layer: None,
            material_assignment: None,
            opening_context: None,
            subobject_display_overrides: None,
        }
        .into(),
    );
    element_id
}

pub(crate) fn enqueue_create_polyline(
    world: &mut World,
    command: CreatePolylineCommand,
) -> ElementId {
    let element_id = world.resource_mut::<ElementIdAllocator>().next_id();
    enqueue_create_boxed_entity(
        world,
        PolylineSnapshot {
            element_id,
            primitive: Polyline {
                points: command.points,
            },
            layer: None,
            elevation_metadata: None,
            material_assignment: None,
        }
        .into(),
    );
    element_id
}

pub(crate) fn enqueue_create_triangle_mesh(
    world: &mut World,
    command: CreateTriangleMeshCommand,
) -> ElementId {
    let element_id = world.resource_mut::<ElementIdAllocator>().next_id();
    enqueue_create_boxed_entity(
        world,
        TriangleMeshSnapshot {
            element_id,
            primitive: TriangleMesh {
                vertices: command.vertices,
                faces: command.faces,
                normals: command.normals,
                name: command.name,
            },
            layer: None,
            material_assignment: None,
            semantic_shadow: None,
        }
        .into(),
    );
    element_id
}

pub fn enqueue_create_boxed_entity(world: &mut World, snapshot: BoxedEntity) {
    enqueue_create_entity_in_frame(world, snapshot, true);
}

/// Create a snapshot already authored in world coordinates while retaining
/// the same atomic container membership and undo semantics as local creation.
pub fn enqueue_create_world_entity(world: &mut World, snapshot: BoxedEntity) {
    enqueue_create_entity_in_frame(world, snapshot, false);
}

/// Record a refused creation as a command whose preflight refuses.
///
/// A refused creation must never vanish quietly: inside an enclosing command
/// group it rejects the whole group before anything applies, and on its own it
/// records the refusal for the caller. Either way the History revision is
/// untouched and the caller can read why.
fn enqueue_refused_creation(world: &mut World, reason: String) {
    world
        .resource_mut::<PendingCommandQueue>()
        .push_command(Box::new(RefusedCreationHistoryCommand { reason }));
}

struct RefusedCreationHistoryCommand {
    reason: String,
}

impl EditorCommand for RefusedCreationHistoryCommand {
    fn label(&self) -> &'static str {
        "Create"
    }

    fn preflight(&self, _world: &World) -> Option<crate::semantics::Refusal> {
        Some(crate::semantics::Refusal {
            violated: None,
            reason: self.reason.clone(),
            observed: "creation refused".into(),
            repair: "Use the active Draft policy's typed intents, or leave the Draft.".into(),
            contrasts: Vec::new(),
        })
    }

    fn apply(&mut self, _world: &mut World) {}

    fn undo(&mut self, _world: &mut World) {}
}

fn enqueue_create_entity_in_frame(world: &mut World, snapshot: BoxedEntity, local: bool) {
    // The edit-context resource is absent in minimal worlds (e.g. unit tests that
    // don't add the selection plugin); treat that as "at root" (identity frame).
    let edit_context = world
        .get_resource::<GroupEditContext>()
        .cloned()
        .unwrap_or_default();
    let is_drawing_metadata = snapshot.scope() == EntityScope::DrawingMetadata;
    // Drawing metadata may reference model entities but never participates in
    // model/group transforms or geometry ownership. This also fixes the same
    // latent boundary violation for dimensions and section planes.
    let snapshot = if is_drawing_metadata || !local {
        snapshot
    } else {
        let frame = active_authoring_frame(world, &edit_context);
        match compose_snapshot_into_frame(snapshot, &frame) {
            Ok(composed) => composed,
            Err(error) => {
                // Refuse explicitly rather than create an entity whose
                // orientation silently ignores the authoring frame.
                warn!("refused to create entity in rotated authoring frame: {error}");
                enqueue_refused_creation(world, error.to_string());
                return;
            }
        }
    };
    if let Some(refusal) = crate::plugins::drafting::refuse_generic_creation(world, &snapshot) {
        crate::plugins::drafting::report_creation_refusal(world, &refusal);
        enqueue_refused_creation(
            world,
            format!(
                "{} {}",
                refusal.message,
                serde_json::to_string(&refusal).unwrap_or_default()
            ),
        );
        return;
    }
    let new_id = snapshot.element_id();

    // Creation and the membership edits it implies are one user-visible action,
    // so they undo and redo together instead of leaving a member referencing a
    // deleted entity (or an orphan entity outside its container).
    let draft_id = (!is_drawing_metadata
        || crate::plugins::drafting::joins_active_draft_as_annotation(&snapshot))
    .then(|| active_draft_membership_target(world))
    .flatten();
    let group_id = (!is_drawing_metadata)
        .then(|| edit_context.current_group())
        .flatten();
    let atomic = draft_id.is_some() || group_id.is_some();
    if atomic {
        world
            .resource_mut::<PendingCommandQueue>()
            .begin_group("Create in container");
    }

    world
        .resource_mut::<PendingCommandQueue>()
        .push_command(Box::new(CreateEntityHistoryCommand { snapshot }));

    // Auto-add the new entity to the active group, through the command/history
    // pipeline (ADR-002), so the assembly can later be moved/rotated as a unit.
    if let Some(group_id) = group_id {
        if let Some((before, after)) = group_membership_add_snapshots(world, group_id, new_id) {
            enqueue_apply_entity_changes(
                world,
                ApplyEntityChangesCommand {
                    label: "Add to group",
                    before: vec![before],
                    after: vec![after],
                },
            );
        }
    }

    // Scope the new model entity to the active Draft the same way, so it is
    // projected into that Draft's drawing without the Draft owning geometry.
    // Dimension annotations join by the same rule (UI tool and agent create
    // alike); plane-coordinate primitives record membership in their own
    // create command.
    if let Some(draft_id) = draft_id {
        world
            .resource_mut::<PendingCommandQueue>()
            .push_command(Box::new(AddMembershipHistoryCommand {
                label: "Add to Draft",
                container: draft_id,
                member: new_id,
                snapshots: draft_membership_add_snapshots,
                resolved: None,
            }));
    }

    if atomic {
        world.resource_mut::<PendingCommandQueue>().end_group();
    }
}

/// The one local→world frame freshly authored coordinates are expressed in.
///
/// Local-frame authoring (ADR-058): if the client has entered a group whose
/// local frame is non-identity, the coordinates just authored are in that
/// rectified local frame — compose them to world so the geometry inherits the
/// group's orientation (e.g. an angled wing's walls/roof get the wing angle
/// automatically).
///
/// Otherwise, if Drafting is active, coordinates are expressed on the plane the
/// user is drawing on, so a box authored while a storey or elevation Draft is
/// selected is seated and oriented on that Draft's plane instead of the world
/// ground plane. An explicitly entered group frame stays authoritative because
/// it is the more specific container the client asked to author inside; the
/// default plan Draft is the identity frame either way.
///
/// At root outside Drafting the frame is identity and composition is a no-op.
/// The frame new local-frame creations are composed into right now.
pub(crate) fn current_authoring_frame(world: &World) -> GroupFrame {
    let edit_context = world
        .get_resource::<GroupEditContext>()
        .cloned()
        .unwrap_or_default();
    active_authoring_frame(world, &edit_context)
}

fn active_authoring_frame(world: &World, edit_context: &GroupEditContext) -> GroupFrame {
    let group_frame = edit_context.active_frame(world);
    if !group_frame.is_identity() {
        return group_frame;
    }
    active_drafting_frame(world).unwrap_or(group_frame)
}

/// Prepare ordinary authored property edits through the same domain modifier
/// stage used by interactive occurrence controls. Planning never mutates the world.
pub fn prepare_entity_changes(
    world: &World,
    command: ApplyEntityChangesCommand,
) -> Result<crate::plugins::authored_edit_plan::modifiers::EditPlanDraft, String> {
    use crate::plugins::authored_edit_plan::{
        modifiers::{apply_edit_modifiers, EditModifierRequest, EditPlanDraft},
        PlanContext,
    };
    let mut draft = EditPlanDraft {
        source_artifacts: Vec::new(),
        context: PlanContext {
            planner_id: "core.authored_changes".into(),
            planner_version: 1,
            request_kind: "core.authored_changes".into(),
            mutation_scope: "authored properties and dependent entities".into(),
            intent: command.label.into(),
            ..Default::default()
        },
        before: command.before,
        after: command.after,
        semantic_intents: crate::semantics::SemanticPlan::none(),
    };
    apply_edit_modifiers(
        world,
        &EditModifierRequest::new("core.authored_changes", &()),
        &mut draft,
        &[],
    );
    if !draft.context.refusals.is_empty() {
        return Err(draft.context.refusals.join("; "));
    }
    Ok(draft)
}

pub(crate) fn enqueue_apply_entity_changes(world: &mut World, command: ApplyEntityChangesCommand) {
    if command.before.is_empty() || command.after.is_empty() {
        return;
    }

    let (before, after, refusal) = match prepare_entity_changes(world, command.clone()) {
        Ok(draft)
            if draft.source_artifacts.is_empty()
                && draft.semantic_intents.is_empty()
                && !crate::plugins::authored_edit_plan::dependencies::has_declared_dependencies(
                    world,
                    &draft.context,
                ) =>
        {
            (draft.before, draft.after, None)
        }
        result => {
            (
                command.before,
                command.after,
                Some(result.err().unwrap_or_else(|| {
                    "This edit requires an explicit captured semantic plan".into()
                })),
            )
        }
    };
    // Queue refusals too: history preflight must reject the entire enclosing
    // command group, not silently drop one invalid edit while applying siblings.
    world
        .resource_mut::<PendingCommandQueue>()
        .push_command(Box::new(ModifyEntitiesHistoryCommand {
            label: command.label,
            before,
            after,
            refusal,
        }));
}

#[cfg(feature = "model-api")]
struct ApplyVoidPlacementHistoryCommand {
    outcome: VoidPlacementOutcome,
    prior_opening_context: Option<OpeningContext>,
    prior_opening_visibility: Option<Visibility>,
    prior_filling_link: Option<VoidLink>,
}

#[cfg(feature = "model-api")]
impl EditorCommand for ApplyVoidPlacementHistoryCommand {
    fn label(&self) -> &'static str {
        "Apply void placement"
    }

    fn apply(&mut self, world: &mut World) {
        let opening_entity = find_entity_by_element_id(world, self.outcome.opening_element);
        let filling_entity = self
            .outcome
            .opening_context
            .filling
            .and_then(|filling| find_entity_by_element_id(world, filling));

        self.prior_opening_context =
            opening_entity.and_then(|entity| world.get::<OpeningContext>(entity).copied());
        self.prior_opening_visibility =
            opening_entity.and_then(|entity| world.get::<Visibility>(entity).copied());
        self.prior_filling_link =
            filling_entity.and_then(|entity| world.get::<VoidLink>(entity).copied());

        if let Some(entity) = opening_entity {
            world
                .entity_mut(entity)
                .insert((self.outcome.opening_context, Visibility::Hidden));
        }
        if let Some(entity) = filling_entity {
            world.entity_mut(entity).insert(self.outcome.filling_link);
        }
    }

    fn undo(&mut self, world: &mut World) {
        if let Some(entity) = find_entity_by_element_id(world, self.outcome.opening_element) {
            if let Some(previous) = self.prior_opening_context {
                world.entity_mut(entity).insert(previous);
            } else {
                world.entity_mut(entity).remove::<OpeningContext>();
            }
            world
                .entity_mut(entity)
                .insert(self.prior_opening_visibility.unwrap_or(Visibility::Visible));
        }

        if let Some(filling) = self.outcome.opening_context.filling {
            if let Some(entity) = find_entity_by_element_id(world, filling) {
                if let Some(previous) = self.prior_filling_link {
                    world.entity_mut(entity).insert(previous);
                } else {
                    world.entity_mut(entity).remove::<VoidLink>();
                }
            }
        }
    }
}

#[cfg(feature = "model-api")]
pub(crate) fn enqueue_apply_void_placement(world: &mut World, outcome: VoidPlacementOutcome) {
    world
        .resource_mut::<PendingCommandQueue>()
        .push_command(Box::new(ApplyVoidPlacementHistoryCommand {
            outcome,
            prior_opening_context: None,
            prior_opening_visibility: None,
            prior_filling_link: None,
        }));
}

pub(crate) fn snapshot_dependency_order(snapshot: &BoxedEntity) -> u8 {
    snapshot.dependency_order()
}

pub fn snapshot_dependency_order_by_name(type_name: &str) -> u8 {
    match type_name {
        "face_profile_feature" | "csg" => 3,
        "semantic_assembly" => 4,
        "semantic_relation" | "level_membership" => 5,
        _ => 2,
    }
}

pub(crate) fn apply_mesh_primitive<T: Bundle + Clone>(
    world: &mut World,
    element_id: ElementId,
    primitive: T,
    rotation: ShapeRotation,
) {
    if let Some(entity) = find_entity_by_element_id(world, element_id) {
        // Preserve hidden visibility for CSG operands
        let is_csg_operand = world
            .get::<crate::plugins::modeling::csg::CsgOperand>(entity)
            .is_some();
        let is_feature_operand = world
            .get::<crate::plugins::modeling::profile_feature::FeatureOperand>(entity)
            .is_some();
        let is_opening_context = world
            .get::<crate::plugins::modeling::void_declaration::OpeningContext>(entity)
            .is_some();
        let visibility = if is_csg_operand || is_feature_operand || is_opening_context {
            Visibility::Hidden
        } else {
            Visibility::Visible
        };
        world
            .entity_mut(entity)
            .insert((primitive, rotation, NeedsMesh, visibility));
    } else {
        world.spawn((
            element_id,
            primitive,
            rotation,
            NeedsMesh,
            Visibility::Visible,
        ));
    }
}

pub fn despawn_by_element_id(world: &mut World, element_id: ElementId) {
    let Some(entity) = find_entity_by_element_id(world, element_id) else {
        return;
    };

    let mesh_asset_id = world.get::<Mesh3d>(entity).map(|mesh| mesh.id());
    // Cached meshes are shared by other occurrences and retained by the LRU.
    // Removing one authored root must not invalidate every owner of its mesh.
    if let Some(mesh_asset_id) = mesh_asset_id.filter(|_| {
        world
            .get::<crate::plugins::modeling::occurrence::MeshCacheKey>(entity)
            .is_none()
    }) {
        world.resource_mut::<Assets<Mesh>>().remove(mesh_asset_id);
    }

    let _ = world.despawn(entity);
}

pub fn find_entity_by_element_id(world: &mut World, element_id: ElementId) -> Option<Entity> {
    let mut query = world.query::<(Entity, &ElementId)>();
    query
        .iter(world)
        .find_map(|(entity, current_id)| (*current_id == element_id).then_some(entity))
}

/// Read-only counterpart of [`find_entity_by_element_id`] for callers that
/// only hold `&World`.
pub fn find_entity_by_element_id_readonly(world: &World, element_id: ElementId) -> Option<Entity> {
    let mut query = world.try_query::<(Entity, &ElementId)>()?;
    query
        .iter(world)
        .find_map(|(entity, current_id)| (*current_id == element_id).then_some(entity))
}

// ---------------------------------------------------------------------------
// Definition history commands
// ---------------------------------------------------------------------------

struct CreateDefinitionHistoryCommand {
    definition: Definition,
}

impl EditorCommand for CreateDefinitionHistoryCommand {
    fn label(&self) -> &'static str {
        "Create definition"
    }

    fn apply(&mut self, world: &mut World) {
        world.insert_definition(self.definition.clone());
    }

    fn undo(&mut self, world: &mut World) {
        world.remove_definition(&self.definition.id);
    }
}

struct UpdateDefinitionHistoryCommand {
    before: Definition,
    after: Definition,
}

impl EditorCommand for UpdateDefinitionHistoryCommand {
    fn label(&self) -> &'static str {
        "Update definition"
    }

    fn apply(&mut self, world: &mut World) {
        world.insert_definition(self.after.clone());
        world
            .resource_mut::<ChangedDefinitions>()
            .mark_changed(self.after.id.clone());
    }

    fn undo(&mut self, world: &mut World) {
        world.insert_definition(self.before.clone());
        world
            .resource_mut::<ChangedDefinitions>()
            .mark_changed(self.before.id.clone());
    }
}

/// Enqueue a create-definition command in the undo history.
pub fn enqueue_create_definition(world: &mut World, definition: Definition) {
    world
        .resource_mut::<PendingCommandQueue>()
        .push_command(Box::new(CreateDefinitionHistoryCommand { definition }));
}

/// Enqueue an update-definition command (one undo step for all N occurrences).
pub fn enqueue_update_definition(world: &mut World, before: Definition, after: Definition) {
    world
        .resource_mut::<PendingCommandQueue>()
        .push_command(Box::new(UpdateDefinitionHistoryCommand { before, after }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        capability_registry::CapabilityRegistry,
        plugins::{
            history::{apply_pending_history_commands, History},
            modeling::{
                assembly::{RelationFactory, SemanticRelation},
                group::{
                    GroupFactory, GroupFrame, GroupMembers, LinkedModelIdMapping, LinkedModelRef,
                },
                primitives::Polyline,
                snapshots::PolylineFactory,
            },
        },
    };

    #[test]
    fn property_modifier_refusal_rejects_the_whole_queued_group() {
        use crate::plugins::authored_edit_plan::{
            capture_snapshot,
            modifiers::{EditPlanModifiers, OrderedEditModifier},
        };
        let mut world = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(PolylineFactory);
        world.insert_resource(registry);
        world.init_resource::<PendingCommandQueue>();
        world.init_resource::<History>();
        world.init_resource::<Assets<Mesh>>();
        let mut modifiers = EditPlanModifiers::default();
        modifiers
            .register(OrderedEditModifier::new(
                "test.constraint",
                10,
                "core.authored_changes",
                |_, _, draft| {
                    if draft.after.iter().any(|s| s.element_id() == ElementId(2)) {
                        draft
                            .context
                            .refusals
                            .push("dependent geometry would intersect".into());
                    }
                },
            ))
            .unwrap();
        world.insert_resource(modifiers);
        let mut originals = Vec::new();
        for id in [1, 2] {
            world.spawn((
                ElementId(id),
                Polyline {
                    points: vec![Vec3::ZERO, Vec3::X],
                },
            ));
            originals.push(capture_snapshot(&world, ElementId(id)).unwrap());
        }
        world
            .resource_mut::<PendingCommandQueue>()
            .begin_group("two properties");
        for prior in &originals {
            enqueue_apply_entity_changes(
                &mut world,
                ApplyEntityChangesCommand {
                    label: "property edit",
                    before: vec![prior.clone()],
                    after: vec![prior.translate_by(Vec3::Y)],
                },
            );
        }
        world.resource_mut::<PendingCommandQueue>().end_group();
        apply_pending_history_commands(&mut world);
        assert_eq!(world.resource::<History>().undo_stack_len(), 0);
        for prior in originals {
            assert_eq!(capture_snapshot(&world, prior.element_id()).unwrap(), prior);
        }
    }

    #[test]
    fn delete_entities_command_is_resolved_and_applied() {
        let mut world = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(PolylineFactory);
        world.insert_resource(registry);
        world.insert_resource(PendingCommandQueue::default());
        world.insert_resource(History::default());
        world.insert_resource(Messages::<DeleteEntitiesCommand>::default());
        world.insert_resource(Messages::<ResolvedDeleteEntitiesCommand>::default());
        world.insert_resource(Assets::<Mesh>::default());

        let element_id = ElementId(42);
        world.spawn((
            element_id,
            Polyline {
                points: vec![Vec3::ZERO, Vec3::X],
            },
        ));

        world
            .resource_mut::<Messages<DeleteEntitiesCommand>>()
            .write(DeleteEntitiesCommand {
                element_ids: vec![element_id],
            });

        queue_delete_entities_commands(&mut world);
        apply_pending_history_commands(&mut world);

        assert!(find_entity_by_element_id(&mut world, element_id).is_none());
    }

    #[test]
    fn deleting_group_member_prunes_parent_membership_and_undo_restores_both() {
        let mut world = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(GroupFactory);
        registry.register_factory(PolylineFactory);
        world.insert_resource(registry);
        world.insert_resource(PendingCommandQueue::default());
        world.insert_resource(History::default());
        world.insert_resource(Messages::<DeleteEntitiesCommand>::default());
        world.insert_resource(Messages::<ResolvedDeleteEntitiesCommand>::default());
        world.insert_resource(Assets::<Mesh>::default());

        let parent_id = ElementId(41);
        let member_id = ElementId(42);
        world.spawn((
            member_id,
            Polyline {
                points: vec![Vec3::ZERO, Vec3::X],
            },
        ));
        world.spawn((
            parent_id,
            GroupMembers {
                name: "Parent aggregate".to_string(),
                member_ids: vec![member_id],
                frame: GroupFrame::identity(),
                linked_model: None,
            },
        ));

        world
            .resource_mut::<Messages<ResolvedDeleteEntitiesCommand>>()
            .write(ResolvedDeleteEntitiesCommand {
                element_ids: vec![member_id],
            });
        queue_delete_entities_commands(&mut world);
        apply_pending_history_commands(&mut world);

        assert!(find_entity_by_element_id(&mut world, member_id).is_none());
        let parent_entity =
            find_entity_by_element_id(&mut world, parent_id).expect("parent should survive");
        assert!(
            world
                .get::<GroupMembers>(parent_entity)
                .expect("parent should remain a group")
                .member_ids
                .is_empty(),
            "the surviving aggregate must not retain a stale member id"
        );

        world.resource_mut::<PendingCommandQueue>().queue_undo();
        apply_pending_history_commands(&mut world);

        assert!(
            find_entity_by_element_id(&mut world, member_id).is_some(),
            "undo should restore the deleted member"
        );
        let parent_entity =
            find_entity_by_element_id(&mut world, parent_id).expect("parent should survive undo");
        assert_eq!(
            world
                .get::<GroupMembers>(parent_entity)
                .expect("parent should remain a group")
                .member_ids,
            vec![member_id],
            "undo should restore the original aggregate membership"
        );
    }

    #[test]
    fn deleting_linked_group_removes_nested_instance_but_not_source_file() {
        let temp = tempfile::tempdir().expect("temporary linked project directory");
        let linked_path = temp.path().join("source.talos3d");
        std::fs::write(&linked_path, b"linked source stays unchanged")
            .expect("write linked source fixture");

        let mut world = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(GroupFactory);
        registry.register_factory(PolylineFactory);
        registry.register_factory(RelationFactory);
        world.insert_resource(registry);
        world.insert_resource(PendingCommandQueue::default());
        world.insert_resource(History::default());
        world.insert_resource(Messages::<DeleteEntitiesCommand>::default());
        world.insert_resource(Messages::<ResolvedDeleteEntitiesCommand>::default());
        world.insert_resource(Assets::<Mesh>::default());

        let root_id = ElementId(100);
        let nested_group_id = ElementId(101);
        let leaf_id = ElementId(102);
        let relation_id = ElementId(103);
        let host_id = ElementId(104);
        world.spawn((
            leaf_id,
            Polyline {
                points: vec![Vec3::ZERO, Vec3::X],
            },
        ));
        world.spawn(host_id);
        world.spawn((
            nested_group_id,
            GroupMembers {
                name: "Nested linked assembly".to_string(),
                member_ids: vec![leaf_id],
                frame: GroupFrame::identity(),
                linked_model: None,
            },
        ));
        world.spawn((
            root_id,
            GroupMembers {
                name: "Linked model".to_string(),
                member_ids: vec![nested_group_id],
                frame: GroupFrame::identity(),
                linked_model: Some(LinkedModelRef {
                    source_root_is_document: false,
                    path: linked_path.to_string_lossy().into_owned(),
                    source_root_id: ElementId(1),
                    source_to_scene_ids: vec![LinkedModelIdMapping {
                        source_id: ElementId(2),
                        scene_id: leaf_id,
                    }],
                    content_hash: 42,
                }),
            },
        ));
        world.spawn((
            relation_id,
            SemanticRelation {
                source: leaf_id,
                target: host_id,
                relation_type: "contains".to_string(),
                parameters: serde_json::Value::Null,
            },
        ));

        world
            .resource_mut::<Messages<DeleteEntitiesCommand>>()
            .write(DeleteEntitiesCommand {
                element_ids: vec![root_id],
            });
        queue_delete_entities_commands(&mut world);
        apply_pending_history_commands(&mut world);

        for id in [root_id, nested_group_id, leaf_id, relation_id] {
            assert!(
                find_entity_by_element_id(&mut world, id).is_none(),
                "linked instance constituent {} should be deleted",
                id.0
            );
        }
        assert_eq!(
            std::fs::read(&linked_path).expect("linked source should remain"),
            b"linked source stays unchanged"
        );
        assert!(find_entity_by_element_id(&mut world, host_id).is_some());

        world.resource_mut::<PendingCommandQueue>().queue_undo();
        apply_pending_history_commands(&mut world);
        for id in [root_id, nested_group_id, leaf_id, relation_id] {
            assert!(
                find_entity_by_element_id(&mut world, id).is_some(),
                "undo should restore linked instance constituent {}",
                id.0
            );
        }
        assert_eq!(
            std::fs::read(&linked_path).expect("linked source should still remain"),
            b"linked source stays unchanged"
        );
    }
}
