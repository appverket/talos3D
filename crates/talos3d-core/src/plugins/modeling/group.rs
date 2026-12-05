use crate::plugins::commands::find_entity_by_element_id_readonly;
use std::{
    any::Any,
    collections::{HashMap, HashSet},
};

use bevy::{ecs::world::EntityRef, prelude::*};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    authored_entity::{
        invalid_property_error, property_field, read_only_property_field, AuthoredEntity,
        BoxedEntity, EntityBounds, HandleInfo, OrientationSupport, PropertyFieldDef, PropertyValue,
        PropertyValueKind,
    },
    capability_registry::{
        AuthoredEntityFactory, CapabilityRegistry, HitCandidate, ModelSummaryAccumulator,
    },
    plugins::{
        commands::{despawn_by_element_id, find_entity_by_element_id},
        identity::{ElementId, ElementIdAllocator},
        modeling::composite_solid::CompositeSolid,
    },
};

// --- Local coordinate frame ---

/// A group's local-to-world coordinate frame: an origin (translation) plus an
/// orientation (rotation). Geometry authored *inside* the group is expressed in
/// this rectified local frame; the frame composes it to world. This is the
/// scene-graph / SketchUp-component model — see ADR-058. Default is identity, so
/// a group with no frame behaves exactly as a flat membership list.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GroupFrame {
    #[serde(default)]
    pub translation: Vec3,
    #[serde(default = "quat_identity")]
    pub rotation: Quat,
}

fn quat_identity() -> Quat {
    Quat::IDENTITY
}

impl Default for GroupFrame {
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        }
    }
}

impl GroupFrame {
    pub fn identity() -> Self {
        Self::default()
    }

    /// True when this frame applies no transform (the common, zero-cost case).
    pub fn is_identity(&self) -> bool {
        self.translation.abs_diff_eq(Vec3::ZERO, 1e-6)
            && self.rotation.abs_diff_eq(Quat::IDENTITY, 1e-6)
    }

    /// Compose another frame expressed in *this* frame's local space onto this
    /// one, yielding a single world-space frame. Used to fold a stack of nested
    /// group frames (root → leaf) into one effective authoring frame.
    pub fn then(&self, local: &GroupFrame) -> GroupFrame {
        GroupFrame {
            translation: self.translation + self.rotation * local.translation,
            rotation: self.rotation * local.rotation,
        }
    }

    /// This frame moved rigidly by a world-space `delta`.
    #[must_use]
    pub fn translated(&self, delta: Vec3) -> GroupFrame {
        GroupFrame {
            translation: self.translation + delta,
            rotation: self.rotation,
        }
    }

    /// This frame rotated rigidly by `rotation` about the world origin: the
    /// origin is carried around and the orientation accumulates.
    #[must_use]
    pub fn rotated(&self, rotation: Quat) -> GroupFrame {
        GroupFrame {
            translation: rotation * self.translation,
            rotation: rotation * self.rotation,
        }
    }

    /// Map a point given in this frame's local coordinates to world coordinates.
    pub fn point_to_world(&self, local: Vec3) -> Vec3 {
        self.translation + self.rotation * local
    }
}

/// A snapshot that cannot be composed into the requested frame.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrameCompositionError {
    /// The snapshot declares [`OrientationSupport::Unsupported`] and the frame
    /// is rotated, so composing it would silently translate without orienting.
    #[error("{type_name} snapshot cannot be oriented by a rotated local frame")]
    OrientationUnsupported {
        /// The snapshot's `type_name`.
        type_name: &'static str,
    },
}

/// Transform a freshly-authored snapshot from a group's local frame into world
/// space, generically, via the `AuthoredEntity` trait — so every primitive
/// (box, mesh, wall, occurrence, group, array, mirror, …) composes the same way
/// with no per-type code. The snapshot's local centre `c` maps to
/// `frame.point_to_world(c)` and the whole body is rotated by `frame.rotation`.
///
/// This is the single frame-composition path for the interactive preview, the
/// command pipeline and the model API. A snapshot that declares
/// [`OrientationSupport::Unsupported`] is refused under a rotated frame; one that
/// is [`OrientationSupport::Derived`] owns no pose and follows its operands.
pub fn compose_snapshot_into_frame(
    snapshot: BoxedEntity,
    frame: &GroupFrame,
) -> Result<BoxedEntity, FrameCompositionError> {
    if frame.rotation.abs_diff_eq(Quat::IDENTITY, 1e-6)
        || snapshot.orientation_support() != OrientationSupport::Unsupported
    {
        return Ok(compose_supported_snapshot(snapshot, frame));
    }
    Err(FrameCompositionError::OrientationUnsupported {
        type_name: snapshot.type_name(),
    })
}

fn compose_supported_snapshot(snapshot: BoxedEntity, frame: &GroupFrame) -> BoxedEntity {
    if frame.is_identity() {
        return snapshot;
    }
    if frame.rotation == Quat::IDENTITY {
        return snapshot.translate_with_parent(frame.translation);
    }
    let local_centre = snapshot.center();
    let world_centre = frame.point_to_world(local_centre);
    let rotated = snapshot.rotate_by(frame.rotation);
    rotated.translate_by(world_centre - rotated.center())
}

// --- ECS component ---

/// Marker for entities that should be rendered muted during group editing.
#[derive(Component)]
pub struct GroupEditMuted;

#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupMembers {
    pub name: String,
    pub member_ids: Vec<ElementId>,
    /// Local-to-world coordinate frame for geometry authored inside this group.
    /// Identity for a plain (flat) group. See ADR-058.
    #[serde(default)]
    pub frame: GroupFrame,
    /// External model file backing this group, when the group is a linked model
    /// instance. The group's frame is the linked model's local-to-scene
    /// transform.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_model: Option<LinkedModelRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkedModelRef {
    pub path: String,
    pub source_root_id: ElementId,
    /// The source root is a virtual container for a complete document rather
    /// than a persisted source group. Its id is reserved in this relationship;
    /// refresh rebuilds the container without rewriting the external file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub source_root_is_document: bool,
    /// Mapping from element ids in the linked model document to element ids in
    /// this scene instance. The initial conversion preserves ids, but the link
    /// contract is explicit so later placement paths can allocate independent
    /// scene ids without changing the linked document format.
    #[serde(default)]
    pub source_to_scene_ids: Vec<LinkedModelIdMapping>,
    /// Content hash from the last successful load/write. Used by the live
    /// refresh system to skip unchanged files.
    #[serde(default)]
    pub content_hash: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkedModelIdMapping {
    pub source_id: ElementId,
    pub scene_id: ElementId,
}

// --- Snapshot ---

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupSnapshot {
    pub element_id: ElementId,
    pub name: String,
    pub member_ids: Vec<ElementId>,
    /// Local-to-world coordinate frame for geometry authored inside this group
    /// (identity for a plain group). See ADR-058.
    #[serde(default)]
    pub frame: GroupFrame,
    /// When present, this group represents a single composite solid shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composite: Option<CompositeSolid>,
    /// External model file backing this group, when the group is a linked model
    /// instance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_model: Option<LinkedModelRef>,
    /// Cached aggregate bounding box, computed during snapshot capture.
    #[serde(skip)]
    pub cached_bounds: Option<EntityBounds>,
}

impl From<GroupSnapshot> for BoxedEntity {
    fn from(snapshot: GroupSnapshot) -> Self {
        Self(Box::new(snapshot))
    }
}

impl AuthoredEntity for GroupSnapshot {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn copy_with_ids(&self, ids: &HashMap<ElementId, ElementId>) -> Option<BoxedEntity> {
        if self.composite.is_some() {
            return None;
        }
        let mut copy = self.clone();
        copy.element_id = *ids.get(&self.element_id)?;
        for id in &mut copy.member_ids {
            *id = *ids.get(id)?;
        }
        if let Some(link) = &mut copy.linked_model {
            for pair in &mut link.source_to_scene_ids {
                pair.scene_id = *ids.get(&pair.scene_id)?;
            }
        }
        Some(copy.into())
    }

    fn type_name(&self) -> &'static str {
        "group"
    }

    fn element_id(&self) -> ElementId {
        self.element_id
    }

    fn label(&self) -> String {
        self.name.clone()
    }

    fn center(&self) -> Vec3 {
        self.cached_bounds.map(|b| b.center()).unwrap_or(Vec3::ZERO)
    }

    fn bounds(&self) -> Option<EntityBounds> {
        self.cached_bounds
    }

    /// Move the group's own authoring frame. Members are separate snapshots
    /// and are transformed by the same rigid plan.
    fn translate_by(&self, delta: Vec3) -> BoxedEntity {
        let mut moved = self.clone();
        moved.frame = moved.frame.translated(delta);
        moved.cached_bounds = moved.cached_bounds.map(|b| b.translated(delta));
        moved.into()
    }

    /// Orient the group's own authoring frame rigidly about the world origin.
    fn rotate_by(&self, rotation: Quat) -> BoxedEntity {
        let mut rotated = self.clone();
        rotated.frame = rotated.frame.rotated(rotation);
        rotated.cached_bounds = rotated.cached_bounds.map(|b| b.rotated(rotation));
        rotated.into()
    }

    fn scale_by(&self, _factor: Vec3, _center: Vec3) -> BoxedEntity {
        self.clone().into()
    }

    fn property_fields(&self) -> Vec<PropertyFieldDef> {
        vec![
            property_field(
                "name",
                PropertyValueKind::Text,
                Some(PropertyValue::Text(self.name.clone())),
            ),
            read_only_property_field(
                "member_count",
                "members",
                PropertyValueKind::Scalar,
                Some(PropertyValue::Scalar(self.member_ids.len() as f32)),
            ),
        ]
    }

    fn set_property_json(&self, property_name: &str, value: &Value) -> Result<BoxedEntity, String> {
        let mut snapshot = self.clone();
        match property_name {
            "name" => {
                snapshot.name = value
                    .as_str()
                    .ok_or_else(|| "Expected string value for name".to_string())?
                    .to_string();
            }
            _ => return Err(invalid_property_error("group", &["name"])),
        }
        Ok(snapshot.into())
    }

    fn handles(&self) -> Vec<HandleInfo> {
        Vec::new()
    }

    fn to_json(&self) -> Value {
        serde_json::to_value(GroupSnapshotJson::Group(self.clone())).unwrap_or(Value::Null)
    }

    fn apply_to(&self, world: &mut World) {
        if let Some(entity) = find_entity_by_element_id(world, self.element_id) {
            // Update existing
            if let Some(mut members) = world.get_mut::<GroupMembers>(entity) {
                members.name = self.name.clone();
                members.member_ids = self.member_ids.clone();
                members.frame = self.frame;
                members.linked_model = self.linked_model.clone();
            }
            let mut entity_mut = world.entity_mut(entity);
            if let Some(composite) = &self.composite {
                entity_mut.insert(composite.clone());
            } else {
                entity_mut.remove::<CompositeSolid>();
            }
        } else {
            // Create new
            let mut entity = world.spawn((
                self.element_id,
                GroupMembers {
                    name: self.name.clone(),
                    member_ids: self.member_ids.clone(),
                    frame: self.frame,
                    linked_model: self.linked_model.clone(),
                },
            ));
            if let Some(composite) = &self.composite {
                entity.insert(composite.clone());
            }
        }
    }

    fn remove_from(&self, world: &mut World) {
        despawn_by_element_id(world, self.element_id);
    }

    fn draw_preview(&self, _gizmos: &mut Gizmos, _color: Color) {
        // Groups have no geometry preview
    }

    fn plan_fingerprint(&self) -> Result<(blake3::Hash, usize), String> {
        crate::authored_entity::snapshot_fingerprint(self)
    }

    fn box_clone(&self) -> BoxedEntity {
        self.clone().into()
    }

    fn eq_snapshot(&self, other: &dyn AuthoredEntity) -> bool {
        other.as_any().downcast_ref::<Self>().is_some_and(|other| {
            // Derived bounds may be absent on a planned frame snapshot.
            // Only authored fields participate in revision preflight.
            self.element_id == other.element_id
                && self.name == other.name
                && self.member_ids == other.member_ids
                && self.frame == other.frame
                && self.composite == other.composite
                && self.linked_model == other.linked_model
        })
    }
}

// --- JSON wrapper for serde dispatch ---

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
enum GroupSnapshotJson {
    Group(GroupSnapshot),
}

// --- Factory ---

pub struct GroupFactory;

impl AuthoredEntityFactory for GroupFactory {
    fn display_label(&self, entity_ref: &EntityRef, _world: &World) -> Option<String> {
        entity_ref.get::<ElementId>()?;
        Some(entity_ref.get::<GroupMembers>()?.name.clone())
    }

    fn type_name(&self) -> &'static str {
        "group"
    }

    fn capture_snapshot(&self, entity_ref: &EntityRef, world: &World) -> Option<BoxedEntity> {
        let element_id = *entity_ref.get::<ElementId>()?;
        let members = entity_ref.get::<GroupMembers>()?;
        let composite = entity_ref.get::<CompositeSolid>().cloned();
        let cached_bounds = compute_group_bounds_from_world(world, &members.member_ids);
        Some(
            GroupSnapshot {
                element_id,
                name: members.name.clone(),
                member_ids: members.member_ids.clone(),
                frame: members.frame,
                composite,
                linked_model: members.linked_model.clone(),
                cached_bounds,
            }
            .into(),
        )
    }

    fn capture_edit_snapshot(&self, entity_ref: &EntityRef, _world: &World) -> Option<BoxedEntity> {
        let element_id = *entity_ref.get::<ElementId>()?;
        let members = entity_ref.get::<GroupMembers>()?;
        let composite = entity_ref.get::<CompositeSolid>().cloned();
        let cached_bounds = None;
        Some(
            GroupSnapshot {
                element_id,
                name: members.name.clone(),
                member_ids: members.member_ids.clone(),
                frame: members.frame,
                composite,
                linked_model: members.linked_model.clone(),
                cached_bounds,
            }
            .into(),
        )
    }

    fn from_persisted_json(&self, data: &Value) -> Result<BoxedEntity, String> {
        match serde_json::from_value::<GroupSnapshotJson>(data.clone())
            .map_err(|error| error.to_string())?
        {
            GroupSnapshotJson::Group(snapshot) => Ok(snapshot.into()),
        }
    }

    fn from_create_request(&self, world: &World, request: &Value) -> Result<BoxedEntity, String> {
        let object = request
            .as_object()
            .ok_or_else(|| "create_entity expects a JSON object".to_string())?;
        let name = object
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Group")
            .to_string();
        let member_ids: Vec<ElementId> = object
            .get("member_ids")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_u64().map(ElementId))
                    .collect()
            })
            .unwrap_or_default();

        let composite = object
            .get("composite")
            .and_then(|v| serde_json::from_value::<CompositeSolid>(v.clone()).ok());
        // Optional initial local frame: { "frame": { "translation": [x,y,z],
        // "rotation": [x,y,z,w] } } or { "frame_origin": [..], "frame_rotate_euler_deg": [..] }.
        let frame = parse_group_frame(object);
        let cached_bounds = compute_group_bounds_from_world(world, &member_ids);
        Ok(GroupSnapshot {
            element_id: world.resource::<ElementIdAllocator>().next_id(),
            name,
            member_ids,
            frame,
            composite,
            linked_model: None,
            cached_bounds,
        }
        .into())
    }

    fn draw_selection(&self, world: &World, entity: Entity, gizmos: &mut Gizmos, color: Color) {
        let Ok(entity_ref) = world.get_entity(entity) else {
            return;
        };
        let Some(members) = entity_ref.get::<GroupMembers>() else {
            return;
        };

        if !members.frame.is_identity() {
            if let Some(bounds) =
                compute_group_bounds_in_frame_from_world(world, &members.member_ids, &members.frame)
            {
                draw_oriented_bounds_wireframe(gizmos, &bounds, &members.frame, color);
                return;
            }
        }

        if let Some(bounds) = compute_group_bounds_from_world(world, &members.member_ids) {
            draw_axis_aligned_bounds_wireframe(gizmos, &bounds, color);
        }
    }

    fn selection_line_count(&self, world: &World, entity: Entity) -> usize {
        let Ok(entity_ref) = world.get_entity(entity) else {
            return 0;
        };
        let Some(members) = entity_ref.get::<GroupMembers>() else {
            return 0;
        };
        if compute_group_bounds_from_world(world, &members.member_ids).is_some() {
            12 // wireframe box = 12 edges
        } else {
            0
        }
    }

    fn hit_test(&self, _world: &World, _ray: Ray3d) -> Option<HitCandidate> {
        // Group hit testing is handled by member hit testing in selection.rs
        None
    }

    fn contribute_model_summary(&self, world: &World, summary: &mut ModelSummaryAccumulator) {
        let mut q = world.try_query::<EntityRef>().unwrap();
        for entity_ref in q.iter(world) {
            if entity_ref.get::<GroupMembers>().is_some() && entity_ref.get::<ElementId>().is_some()
            {
                *summary
                    .entity_counts
                    .entry("group".to_string())
                    .or_insert(0) += 1;
            }
        }
    }

    fn collect_delete_dependencies(
        &self,
        world: &World,
        requested_ids: &[ElementId],
        out: &mut Vec<ElementId>,
    ) {
        // A group is an aggregate for deletion. Expand through nested groups
        // so deleting a linked-model root removes every instantiated scene
        // constituent while leaving the external linked project untouched.
        for requested_id in requested_ids {
            for member_id in collect_group_members_recursive(world, *requested_id) {
                if !out.contains(&member_id) {
                    out.push(member_id);
                }
            }
        }
    }
}

/// Parse an optional local frame from a create/update request object. Accepts
/// either a nested `frame` object or top-level `frame_origin` /
/// `frame_rotate_euler_deg` (degrees, XYZ order) for ergonomic agent authoring.
pub fn parse_group_frame(object: &serde_json::Map<String, Value>) -> GroupFrame {
    if let Some(frame) = object
        .get("frame")
        .and_then(|v| serde_json::from_value::<GroupFrame>(v.clone()).ok())
    {
        return frame;
    }
    let translation = object
        .get("frame_origin")
        .and_then(|v| serde_json::from_value::<[f32; 3]>(v.clone()).ok())
        .map(Vec3::from)
        .unwrap_or(Vec3::ZERO);
    let rotation = object
        .get("frame_rotate_euler_deg")
        .and_then(|v| serde_json::from_value::<[f32; 3]>(v.clone()).ok())
        .map(|[x, y, z]| {
            Quat::from_euler(
                EulerRot::XYZ,
                x.to_radians(),
                y.to_radians(),
                z.to_radians(),
            )
        })
        .unwrap_or(Quat::IDENTITY);
    GroupFrame {
        translation,
        rotation,
    }
}

// --- Editing context ---

#[derive(Resource, Debug, Clone, Default)]
pub struct GroupEditContext {
    /// Stack of group ElementIds being edited. Empty = root level.
    pub stack: Vec<ElementId>,
}

impl GroupEditContext {
    pub fn is_root(&self) -> bool {
        self.stack.is_empty()
    }

    pub fn current_group(&self) -> Option<ElementId> {
        self.stack.last().copied()
    }

    /// The effective authoring frame: the product of every group frame on the
    /// edit stack, folded root → leaf. Identity when at root or when no entered
    /// group carries a non-identity frame. Geometry authored now is expressed in
    /// this frame's local coordinates and composed to world by it.
    pub fn active_frame(&self, world: &World) -> GroupFrame {
        let mut frame = GroupFrame::identity();
        for id in &self.stack {
            if let Some(entity) = find_entity_by_element_id_readonly(world, *id) {
                if let Some(members) = world.get::<GroupMembers>(entity) {
                    frame = frame.then(&members.frame);
                }
            }
        }
        frame
    }

    pub fn enter(&mut self, group_id: ElementId) {
        self.stack.push(group_id);
    }

    pub fn exit(&mut self) {
        self.stack.pop();
    }

    pub fn reset(&mut self) {
        self.stack.clear();
    }

    pub fn breadcrumb(&self, world: &World) -> String {
        if self.stack.is_empty() {
            return String::new();
        }
        self.stack
            .iter()
            .filter_map(|id| {
                find_entity_by_element_id_readonly(world, *id)
                    .and_then(|e| world.get::<GroupMembers>(e))
                    .map(|m| m.name.as_str())
            })
            .collect::<Vec<_>>()
            .join(" > ")
    }
}

// --- Helper: find entity without &mut World ---

// --- Utility: find which group owns a member ---

pub fn find_group_for_member(world: &World, member_id: ElementId) -> Option<ElementId> {
    let mut q = world.try_query::<EntityRef>().unwrap();
    q.iter(world)
        .filter_map(|e| {
            let group_id = e.get::<ElementId>()?;
            let members = e.get::<GroupMembers>()?;
            members.member_ids.contains(&member_id).then_some(*group_id)
        })
        .min_by_key(|group_id| group_id.0)
}

#[derive(Debug, Clone)]
struct AssemblyGroupRecord {
    label: String,
    members: Vec<ElementId>,
}

#[derive(Debug, Clone)]
struct PhysicalGroupRecord {
    entity: Entity,
    name: String,
    members: Vec<ElementId>,
}

/// Summary of legacy semantic/physical assembly reconciliation performed after
/// loading a project.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AssemblyGroupReconcileReport {
    pub linked_assemblies: usize,
    pub rewritten_groups: usize,
}

pub const ASSEMBLY_PHYSICAL_GROUP_RELATION: &str = "core.physical_representation";

fn assembly_group_records(
    world: &World,
) -> (
    HashMap<ElementId, AssemblyGroupRecord>,
    HashMap<ElementId, PhysicalGroupRecord>,
    HashMap<ElementId, ElementId>,
) {
    use crate::plugins::modeling::assembly::{SemanticAssembly, SemanticRelation};

    let mut assemblies = HashMap::new();
    let mut groups = HashMap::new();
    for entity_ref in world.iter_entities() {
        let Some(element_id) = entity_ref.get::<ElementId>().copied() else {
            continue;
        };
        if let Some(assembly) = entity_ref.get::<SemanticAssembly>() {
            assemblies.insert(
                element_id,
                AssemblyGroupRecord {
                    label: assembly.label.clone(),
                    members: assembly
                        .members
                        .iter()
                        .map(|member| member.target)
                        .collect(),
                },
            );
        }
        if let Some(group) = entity_ref.get::<GroupMembers>() {
            groups.insert(
                element_id,
                PhysicalGroupRecord {
                    entity: entity_ref.id(),
                    name: group.name.clone(),
                    members: group.member_ids.clone(),
                },
            );
        }
    }
    let links = world
        .iter_entities()
        .filter_map(|entity_ref| {
            let relation = entity_ref.get::<SemanticRelation>()?;
            (relation.relation_type == ASSEMBLY_PHYSICAL_GROUP_RELATION
                && assemblies.contains_key(&relation.source)
                && groups.contains_key(&relation.target))
            .then_some((relation.source, relation.target))
        })
        .collect();
    (assemblies, groups, links)
}

fn infer_legacy_assembly_group_links(
    assemblies: &HashMap<ElementId, AssemblyGroupRecord>,
    groups: &HashMap<ElementId, PhysicalGroupRecord>,
    explicit_links: &HashMap<ElementId, ElementId>,
) -> HashMap<ElementId, ElementId> {
    let mut links = explicit_links.clone();
    let mut claimed_groups: HashSet<ElementId> = links.values().copied().collect();

    let mut assembly_ids: Vec<ElementId> = assemblies.keys().copied().collect();
    assembly_ids.sort_by_key(|id| id.0);

    for assembly_id in assembly_ids {
        if links.contains_key(&assembly_id) {
            continue;
        }
        let assembly = &assemblies[&assembly_id];
        let mut candidates: Vec<ElementId> = groups
            .iter()
            .filter_map(|(group_id, group)| {
                (!claimed_groups.contains(group_id)
                    && group.name == assembly.label
                    && group.members == assembly.members)
                    .then_some(*group_id)
            })
            .collect();
        candidates.sort_by_key(|id| id.0);
        if candidates.len() == 1 {
            links.insert(assembly_id, candidates[0]);
            claimed_groups.insert(candidates[0]);
        }
    }

    links
}

/// Resolve semantic assembly owners to their geometry-bearing groups. Explicit
/// persisted representation relations are authoritative; exact legacy
/// assembly/group twins are recognized until the load migration records those
/// relations.
pub fn semantic_assembly_physical_group_links(world: &World) -> HashMap<ElementId, ElementId> {
    let (assemblies, groups, explicit_links) = assembly_group_records(world);
    infer_legacy_assembly_group_links(&assemblies, &groups, &explicit_links)
}

fn raw_group_leaf_count(
    group_id: ElementId,
    groups: &HashMap<ElementId, PhysicalGroupRecord>,
    visiting: &mut HashSet<ElementId>,
) -> usize {
    if !visiting.insert(group_id) {
        return usize::MAX / 2;
    }
    let count = groups.get(&group_id).map_or(usize::MAX / 2, |group| {
        group
            .members
            .iter()
            .map(|member| {
                if groups.contains_key(member) {
                    raw_group_leaf_count(*member, groups, visiting)
                } else {
                    1
                }
            })
            .sum()
    });
    visiting.remove(&group_id);
    count
}

fn best_unpaired_direct_parent(
    target: ElementId,
    current_group: Option<ElementId>,
    groups: &HashMap<ElementId, PhysicalGroupRecord>,
    paired_groups: &HashSet<ElementId>,
) -> Option<ElementId> {
    let mut candidates: Vec<(usize, u64, ElementId)> = groups
        .iter()
        .filter_map(|(group_id, group)| {
            (*group_id != current_group.unwrap_or(ElementId(u64::MAX))
                && !paired_groups.contains(group_id)
                && group.members.contains(&target))
            .then(|| {
                (
                    raw_group_leaf_count(*group_id, groups, &mut HashSet::new()),
                    group_id.0,
                    *group_id,
                )
            })
        })
        .collect();
    candidates.sort_by_key(|(leaf_count, id, _)| (*leaf_count, *id));
    candidates.first().map(|(_, _, group_id)| *group_id)
}

fn group_contains_with_members(
    group_id: ElementId,
    target: ElementId,
    groups: &HashMap<ElementId, PhysicalGroupRecord>,
    normalized: &HashMap<ElementId, Vec<ElementId>>,
) -> bool {
    let mut stack = vec![group_id];
    let mut visited = HashSet::new();
    while let Some(current) = stack.pop() {
        if !visited.insert(current) {
            continue;
        }
        let members = normalized
            .get(&current)
            .or_else(|| groups.get(&current).map(|group| &group.members));
        let Some(members) = members else {
            continue;
        };
        for member in members {
            if *member == target {
                return true;
            }
            if groups.contains_key(member) {
                stack.push(*member);
            }
        }
    }
    false
}

/// Explicit representation links are authored topology, not legacy guesses.
/// Seed the shared normalization plan with their exact member lists so both
/// creation and loading preserve them, including nested recipe aggregates.
fn explicit_physical_members(
    groups: &HashMap<ElementId, PhysicalGroupRecord>,
    links: &HashMap<ElementId, ElementId>,
) -> HashMap<ElementId, Vec<ElementId>> {
    links
        .values()
        .filter_map(|id| groups.get(id).map(|group| (*id, group.members.clone())))
        .collect()
}

fn normalize_assembly_group_members(
    assembly_id: ElementId,
    assemblies: &HashMap<ElementId, AssemblyGroupRecord>,
    groups: &HashMap<ElementId, PhysicalGroupRecord>,
    links: &HashMap<ElementId, ElementId>,
    normalized: &mut HashMap<ElementId, Vec<ElementId>>,
    visiting: &mut HashSet<ElementId>,
) {
    let Some(group_id) = links.get(&assembly_id).copied() else {
        return;
    };
    if normalized.contains_key(&group_id) || !visiting.insert(assembly_id) {
        return;
    }

    let paired_groups: HashSet<ElementId> = links.values().copied().collect();
    let mut physical_members = Vec::new();
    for target in &assemblies[&assembly_id].members {
        let physical_target = if let Some(child_group) = links.get(target).copied() {
            normalize_assembly_group_members(
                *target, assemblies, groups, links, normalized, visiting,
            );
            child_group
        } else if groups.contains_key(target) {
            *target
        } else {
            best_unpaired_direct_parent(*target, Some(group_id), groups, &paired_groups)
                .unwrap_or(*target)
        };
        if !physical_members.contains(&physical_target) {
            physical_members.push(physical_target);
        }
    }

    let membership_candidates = physical_members.clone();
    physical_members.retain(|candidate| {
        !membership_candidates.iter().any(|other| {
            other != candidate
                && groups.contains_key(other)
                && group_contains_with_members(*other, *candidate, groups, normalized)
        })
    });
    normalized.insert(group_id, physical_members);
    visiting.remove(&assembly_id);
}

/// Resolve the physical scene-tree members for a new semantic assembly.
/// Existing recipe/product groups are retained as subgroups, semantic assembly
/// targets are redirected to their paired physical groups, and redundant
/// descendants are removed when a higher aggregate already contains them.
pub fn canonical_physical_members_for_assembly(
    world: &World,
    semantic_members: &[ElementId],
) -> Vec<ElementId> {
    let (assemblies, groups, explicit_links) = assembly_group_records(world);
    let links = infer_legacy_assembly_group_links(&assemblies, &groups, &explicit_links);
    let paired_groups: HashSet<ElementId> = links.values().copied().collect();
    let mut normalized = explicit_physical_members(&groups, &explicit_links);
    let mut visiting = HashSet::new();
    for assembly_id in assemblies.keys().copied() {
        normalize_assembly_group_members(
            assembly_id,
            &assemblies,
            &groups,
            &links,
            &mut normalized,
            &mut visiting,
        );
    }

    let mut physical_members = Vec::new();
    for target in semantic_members {
        let physical_target = links
            .get(target)
            .copied()
            .or_else(|| groups.contains_key(target).then_some(*target))
            .or_else(|| best_unpaired_direct_parent(*target, None, &groups, &paired_groups))
            .unwrap_or(*target);
        if !physical_members.contains(&physical_target) {
            physical_members.push(physical_target);
        }
    }
    let membership_candidates = physical_members.clone();
    physical_members.retain(|candidate| {
        !membership_candidates.iter().any(|other| {
            other != candidate
                && groups.contains_key(other)
                && group_contains_with_members(*other, *candidate, &groups, &normalized)
        })
    });
    physical_members
}

/// Pair unlinked legacy semantic assemblies with their physical groups and
/// normalize only those inferred groups. Explicit authored topology is retained. This runs during project load,
/// before history/dirty state is reset, so old files gain stable outliner and
/// viewport behavior without creating a user-visible edit.
pub fn reconcile_semantic_assembly_groups(world: &mut World) -> AssemblyGroupReconcileReport {
    use crate::plugins::modeling::assembly::SemanticRelation;

    let (assemblies, groups, explicit_links) = assembly_group_records(world);
    let links = infer_legacy_assembly_group_links(&assemblies, &groups, &explicit_links);
    let mut normalized = explicit_physical_members(&groups, &explicit_links);
    let mut visiting = HashSet::new();
    for assembly_id in assemblies.keys().copied() {
        normalize_assembly_group_members(
            assembly_id,
            &assemblies,
            &groups,
            &links,
            &mut normalized,
            &mut visiting,
        );
    }

    let mut report = AssemblyGroupReconcileReport::default();
    for (assembly_id, group_id) in &links {
        if !explicit_links.contains_key(assembly_id) {
            let relation_id = world.resource::<ElementIdAllocator>().next_id();
            world.spawn((
                relation_id,
                SemanticRelation {
                    source: *assembly_id,
                    target: *group_id,
                    relation_type: ASSEMBLY_PHYSICAL_GROUP_RELATION.to_string(),
                    parameters: serde_json::Value::Null,
                },
            ));
            report.linked_assemblies += 1;
        }
    }
    for (group_id, member_ids) in normalized {
        let record = &groups[&group_id];
        if record.members != member_ids {
            if let Some(mut group) = world.get_mut::<GroupMembers>(record.entity) {
                group.member_ids = member_ids;
                report.rewritten_groups += 1;
            }
        }
    }
    report
}

/// Collect all member IDs of a group recursively (including nested group members).
pub fn collect_group_members_recursive(world: &World, group_id: ElementId) -> Vec<ElementId> {
    let mut result = Vec::new();
    let mut stack = vec![group_id];
    let mut discovered = HashSet::from([group_id]);
    while let Some(id) = stack.pop() {
        if let Some(entity) = find_entity_by_element_id_readonly(world, id) {
            if let Some(members) = world.get::<GroupMembers>(entity) {
                for member_id in &members.member_ids {
                    if discovered.insert(*member_id) {
                        result.push(*member_id);
                        stack.push(*member_id);
                    }
                }
            }
        }
    }
    result
}

/// Compute the aggregate bounding box for a set of member IDs (recursively).
pub fn compute_group_bounds_from_world(
    world: &World,
    member_ids: &[ElementId],
) -> Option<EntityBounds> {
    let registry = world.resource::<CapabilityRegistry>();
    let element_index = element_entity_index(world);
    let mut min = Vec3::splat(f32::MAX);
    let mut max = Vec3::splat(f32::MIN);
    let mut any = false;
    let mut visited = HashSet::new();
    let mut occurrence_bounds = None;

    let mut stack: Vec<ElementId> = member_ids.to_vec();
    while let Some(id) = stack.pop() {
        if !visited.insert(id) {
            continue;
        }
        let Some(entity) = element_index.get(&id).copied() else {
            continue;
        };
        let Ok(entity_ref) = world.get_entity(entity) else {
            continue;
        };
        if let Some(members) = entity_ref.get::<GroupMembers>() {
            // Recurse into nested groups
            stack.extend_from_slice(&members.member_ids);
        } else if entity_ref.contains::<super::primitives::TriangleMesh>()
            && !entity_ref.contains::<super::mesh_generation::DerivedGeometry>()
        {
            if let Some(bounds) = super::snapshots::authored_triangle_mesh_bounds(&entity_ref) {
                min = min.min(bounds.min);
                max = max.max(bounds.max);
                any = true;
            }
        } else if entity_ref.contains::<super::occurrence::OccurrenceIdentity>() {
            let all = occurrence_bounds
                .get_or_insert_with(|| super::occurrence::all_occurrence_generated_bounds(world));
            if let Some(bounds) = all.get(&id) {
                min = min.min(bounds.min);
                max = max.max(bounds.max);
                any = true;
            }
        } else if let Some(snapshot) = registry.capture_snapshot(&entity_ref, world) {
            if let Some(bounds) = snapshot.bounds() {
                min = min.min(bounds.min);
                max = max.max(bounds.max);
                any = true;
            } else if let Some(aabb) = entity_ref.get::<bevy::camera::primitives::Aabb>() {
                // Members that expose no authored bounds (e.g. terrain-conforming
                // solids, whose top is terrain-derived) still contribute to the group
                // box via their rendered mesh AABB. Their Transform is identity (mesh
                // is built in world space), so the AABB is already world-space.
                let center = Vec3::from(aabb.center);
                let half = Vec3::from(aabb.half_extents);
                min = min.min(center - half);
                max = max.max(center + half);
                any = true;
            }
        }
    }

    any.then_some(EntityBounds { min, max })
}

/// Compute aggregate member bounds in a group's local frame from world-authored
/// member geometry. Reuse mesh bounds caches and capability bounds, never
/// enumerate snap edges for selection presentation. Rotated raw meshes use
/// conservative transformed AABBs; capabilities can supply tighter bounds.
pub fn compute_group_bounds_in_frame_from_world(
    world: &World,
    member_ids: &[ElementId],
    frame: &GroupFrame,
) -> Option<EntityBounds> {
    // Translation does not change orientation. Reuse the authored mesh bounds
    // cache instead of allocating/deduplicating every mesh edge on every frame.
    if frame.rotation == Quat::IDENTITY {
        return compute_group_bounds_from_world(world, member_ids).map(|bounds| EntityBounds {
            min: bounds.min - frame.translation,
            max: bounds.max - frame.translation,
        });
    }
    let registry = world.resource::<CapabilityRegistry>();
    let element_index = element_entity_index(world);
    let inverse_rotation = frame.rotation.inverse();
    let to_local = |point: Vec3| inverse_rotation * (point - frame.translation);
    let mut min = Vec3::splat(f32::MAX);
    let mut max = Vec3::splat(f32::MIN);
    let mut any = false;
    let mut visited = HashSet::new();
    let mut occurrence_bounds = None;

    let mut stack: Vec<ElementId> = member_ids.to_vec();
    while let Some(id) = stack.pop() {
        if !visited.insert(id) {
            continue;
        }
        let Some(entity) = element_index.get(&id).copied() else {
            continue;
        };
        let Ok(entity_ref) = world.get_entity(entity) else {
            continue;
        };
        if let Some(members) = entity_ref.get::<GroupMembers>() {
            stack.extend_from_slice(&members.member_ids);
            continue;
        }

        if entity_ref.contains::<super::primitives::TriangleMesh>()
            && !entity_ref.contains::<super::mesh_generation::DerivedGeometry>()
        {
            // Eight cached AABB corners give conservative rotated bounds. This
            // is deliberately independent of triangle count and snap-edge lists.
            if let Some(bounds) = super::snapshots::authored_triangle_mesh_bounds(&entity_ref) {
                for corner in bounds.corners() {
                    let local = to_local(corner);
                    min = min.min(local);
                    max = max.max(local);
                    any = true;
                }
            }
        } else if entity_ref.contains::<super::occurrence::OccurrenceIdentity>() {
            let all = occurrence_bounds
                .get_or_insert_with(|| super::occurrence::all_occurrence_generated_bounds(world));
            if let Some(bounds) = all.get(&id) {
                for corner in bounds.corners() {
                    let local = to_local(corner);
                    min = min.min(local);
                    max = max.max(local);
                    any = true;
                }
            }
        } else if let Some(snapshot) = registry.capture_snapshot(&entity_ref, world) {
            if let Some(bounds) = snapshot.0.bounds_in_frame(inverse_rotation) {
                let offset = inverse_rotation * frame.translation;
                min = min.min(bounds.min - offset);
                max = max.max(bounds.max - offset);
                any = true;
            } else if let Some(bounds) = snapshot.bounds() {
                for corner in bounds.corners() {
                    let local = to_local(corner);
                    min = min.min(local);
                    max = max.max(local);
                    any = true;
                }
            }
        } else if let Some(aabb) = entity_ref.get::<bevy::camera::primitives::Aabb>() {
            let center = Vec3::from(aabb.center);
            let half = Vec3::from(aabb.half_extents);
            let bounds = EntityBounds {
                min: center - half,
                max: center + half,
            };
            for corner in bounds.corners() {
                let local = to_local(corner);
                min = min.min(local);
                max = max.max(local);
                any = true;
            }
        }
    }

    any.then_some(EntityBounds { min, max })
}

pub(crate) fn element_entity_index(world: &World) -> HashMap<ElementId, Entity> {
    let mut index = HashMap::new();
    let Some(mut query) = world.try_query::<(Entity, &ElementId)>() else {
        return index;
    };
    for (entity, element_id) in query.iter(world) {
        index.insert(*element_id, entity);
    }
    index
}

fn draw_axis_aligned_bounds_wireframe(gizmos: &mut Gizmos, bounds: &EntityBounds, color: Color) {
    draw_bounds_corners_wireframe(gizmos, &bounds.corners(), color);
}

fn draw_oriented_bounds_wireframe(
    gizmos: &mut Gizmos,
    bounds: &EntityBounds,
    frame: &GroupFrame,
    color: Color,
) {
    let corners = bounds.corners().map(|corner| frame.point_to_world(corner));
    draw_bounds_corners_wireframe(gizmos, &corners, color);
}

fn draw_bounds_corners_wireframe(gizmos: &mut Gizmos, corners: &[Vec3; 8], color: Color) {
    // Bottom face edges (0-1-2-3)
    for i in 0..4 {
        gizmos.line(corners[i], corners[(i + 1) % 4], color);
    }
    // Top face edges (4-5-6-7)
    for i in 4..8 {
        gizmos.line(corners[i], corners[4 + (i - 4 + 1) % 4], color);
    }
    // Vertical edges
    for i in 0..4 {
        gizmos.line(corners[i], corners[i + 4], color);
    }
}

/// True when the element is a group.
pub fn is_group(world: &World, element_id: ElementId) -> bool {
    find_entity_by_element_id_readonly(world, element_id)
        .and_then(|e| world.get::<GroupMembers>(e))
        .is_some()
}

/// Read a group's local frame, if it is a group.
pub fn group_frame(world: &World, element_id: ElementId) -> Option<GroupFrame> {
    let entity = find_entity_by_element_id_readonly(world, element_id)?;
    world.get::<GroupMembers>(entity).map(|m| m.frame)
}

/// Build before/after group snapshots that set `group_id`'s frame to `new_frame`,
/// so a frame change flows through command/history (ADR-002).
pub fn group_frame_change_snapshots(
    world: &World,
    group_id: ElementId,
    new_frame: GroupFrame,
) -> Option<(BoxedEntity, BoxedEntity)> {
    let entity = find_entity_by_element_id_readonly(world, group_id)?;
    let members = world.get::<GroupMembers>(entity)?;
    let composite = world.get::<CompositeSolid>(entity).cloned();
    let mk = |frame: GroupFrame| -> BoxedEntity {
        GroupSnapshot {
            element_id: group_id,
            name: members.name.clone(),
            member_ids: members.member_ids.clone(),
            frame,
            composite: composite.clone(),
            linked_model: members.linked_model.clone(),
            cached_bounds: None,
        }
        .into()
    };
    Some((mk(members.frame), mk(new_frame)))
}

/// Build before/after group snapshots that add `new_member` to `group_id`, so a
/// membership change can flow through the command/history pipeline (ADR-002)
/// rather than mutating ECS state directly. Returns `None` if the group is
/// missing or already contains the member.
pub fn group_membership_add_snapshots(
    world: &World,
    group_id: ElementId,
    new_member: ElementId,
) -> Option<(BoxedEntity, BoxedEntity)> {
    let entity = find_entity_by_element_id_readonly(world, group_id)?;
    let members = world.get::<GroupMembers>(entity)?;
    if members.member_ids.contains(&new_member) {
        return None;
    }
    let composite = world.get::<CompositeSolid>(entity).cloned();
    let mk = |ids: Vec<ElementId>| -> BoxedEntity {
        GroupSnapshot {
            element_id: group_id,
            name: members.name.clone(),
            member_ids: ids,
            frame: members.frame,
            composite: composite.clone(),
            linked_model: members.linked_model.clone(),
            cached_bounds: None,
        }
        .into()
    };
    let before = mk(members.member_ids.clone());
    let mut after_ids = members.member_ids.clone();
    after_ids.push(new_member);
    let after = mk(after_ids);
    Some((before, after))
}

/// Remove a member from any group that contains it.
pub fn remove_member_from_groups(world: &mut World, member_id: ElementId) {
    let mut updates = Vec::new();
    {
        let mut query = world.query::<(Entity, &GroupMembers)>();
        for (entity, members) in query.iter(world) {
            if members.member_ids.contains(&member_id) {
                let mut new_ids = members.member_ids.clone();
                new_ids.retain(|id| *id != member_id);
                updates.push((entity, new_ids));
            }
        }
    }
    for (entity, new_ids) in updates {
        if let Some(mut members) = world.get_mut::<GroupMembers>(entity) {
            members.member_ids = new_ids;
        }
    }
}

#[cfg(test)]
mod frame_tests {
    use super::*;
    use crate::{
        capability_registry::CapabilityRegistry,
        plugins::modeling::{
            assembly::{AssemblyMemberRef, SemanticAssembly},
            generic_factory::PrimitiveFactory,
            primitives::{BoxPrimitive, ShapeRotation},
        },
    };

    fn approx(a: Vec3, b: Vec3) -> bool {
        a.abs_diff_eq(b, 1e-4)
    }

    #[test]
    fn explicit_assembly_group_is_not_reparented_into_recipe_wrapper_on_load() {
        use crate::plugins::modeling::assembly::{
            AssemblyMemberRef, SemanticAssembly, SemanticRelation,
        };
        let mut world = World::new();
        world.init_resource::<ElementIdAllocator>();
        world.resource_mut::<ElementIdAllocator>().set_next(10);
        for id in [1, 2] {
            world.spawn(ElementId(id));
        }
        world.spawn((
            ElementId(3),
            SemanticAssembly {
                assembly_type: "synthetic".into(),
                label: "Synthetic".into(),
                members: vec![
                    AssemblyMemberRef {
                        target: ElementId(1),
                        role: "part".into(),
                    },
                    AssemblyMemberRef {
                        target: ElementId(2),
                        role: "part".into(),
                    },
                ],
                parameters: serde_json::Value::Null,
                metadata: serde_json::Value::Null,
            },
        ));
        let group = world
            .spawn((
                ElementId(4),
                GroupMembers {
                    name: "Synthetic".into(),
                    member_ids: vec![ElementId(1), ElementId(2)],
                    frame: GroupFrame::identity(),
                    linked_model: None,
                },
            ))
            .id();
        world.spawn((
            ElementId(5),
            SemanticRelation {
                source: ElementId(3),
                target: ElementId(4),
                relation_type: ASSEMBLY_PHYSICAL_GROUP_RELATION.into(),
                parameters: serde_json::Value::Null,
            },
        ));
        world.spawn((
            ElementId(6),
            GroupMembers {
                name: "Recipe aggregate".into(),
                member_ids: vec![ElementId(1), ElementId(2), ElementId(3), ElementId(4)],
                frame: GroupFrame::identity(),
                linked_model: None,
            },
        ));
        for _ in 0..2 {
            let report = reconcile_semantic_assembly_groups(&mut world);
            assert_eq!(report.linked_assemblies, 0);
            assert_eq!(report.rewritten_groups, 0);
            assert_eq!(
                world.get::<GroupMembers>(group).unwrap().member_ids,
                vec![ElementId(1), ElementId(2)]
            );
            assert_eq!(
                canonical_physical_members_for_assembly(&world, &[ElementId(3)]),
                vec![ElementId(4)]
            );
        }
    }

    #[test]
    fn identity_frame_is_a_noop() {
        let f = GroupFrame::identity();
        assert!(f.is_identity());
        assert!(approx(
            f.point_to_world(Vec3::new(3.0, 1.0, 2.0)),
            Vec3::new(3.0, 1.0, 2.0)
        ));
    }

    #[test]
    fn point_to_world_applies_rotation_then_translation() {
        // 90° about Y maps local +X to world -Z, then offset by the origin.
        let f = GroupFrame {
            translation: Vec3::new(10.0, 0.0, 5.0),
            rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
        };
        let world = f.point_to_world(Vec3::X);
        assert!(approx(world, Vec3::new(10.0, 0.0, 4.0)), "got {world:?}");
        assert!(!f.is_identity());
    }

    #[test]
    fn then_composes_nested_frames_root_to_leaf() {
        // Parent: +90° about Y at origin. Child (in parent's space): translate +X by 2.
        let parent = GroupFrame {
            translation: Vec3::ZERO,
            rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
        };
        let child = GroupFrame {
            translation: Vec3::new(2.0, 0.0, 0.0),
            rotation: Quat::IDENTITY,
        };
        let composed = parent.then(&child);
        // Child origin (2,0,0) in parent space rotates to (0,0,-2) in world.
        assert!(
            approx(composed.translation, Vec3::new(0.0, 0.0, -2.0)),
            "got {:?}",
            composed.translation
        );
        // A point at child-local +X = world: parent rot applied to (2+1,0,0)=(3,0,0) -> (0,0,-3).
        assert!(approx(
            composed.point_to_world(Vec3::X),
            Vec3::new(0.0, 0.0, -3.0)
        ));
    }

    #[test]
    fn group_bounds_use_indexed_lookup_and_ignore_nested_cycles() {
        let mut world = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
        world.insert_resource(registry);

        world.spawn((
            ElementId(1),
            BoxPrimitive {
                centre: Vec3::new(10.0, 2.0, -1.0),
                half_extents: Vec3::new(1.0, 0.5, 2.0),
            },
            ShapeRotation::default(),
        ));
        world.spawn((
            ElementId(2),
            GroupMembers {
                name: "child".into(),
                member_ids: vec![ElementId(1), ElementId(3)],
                frame: GroupFrame::identity(),
                linked_model: None,
            },
        ));
        world.spawn((
            ElementId(3),
            GroupMembers {
                name: "parent".into(),
                member_ids: vec![ElementId(2)],
                frame: GroupFrame::identity(),
                linked_model: None,
            },
        ));

        let bounds = compute_group_bounds_from_world(&world, &[ElementId(3)])
            .expect("cyclic nested group with a leaf should still have bounds");
        assert!(approx(bounds.min, Vec3::new(9.0, 1.5, -3.0)));
        assert!(approx(bounds.max, Vec3::new(11.0, 2.5, 1.0)));
    }

    #[test]
    fn translated_mesh_group_bounds_do_not_require_snapshot_or_edge_capture() {
        use super::super::primitives::TriangleMesh;
        let mut world = World::new();
        // No mesh factory: bounds must use authored cached metadata directly.
        world.insert_resource(CapabilityRegistry::default());
        world.spawn((
            ElementId(1),
            TriangleMesh {
                vertices: vec![
                    Vec3::new(1., 2., 3.),
                    Vec3::new(4., 5., 6.),
                    Vec3::new(1., 5., 3.),
                ],
                faces: vec![[0, 1, 2]],
                normals: None,
                name: None,
            },
        ));
        let frame = GroupFrame {
            translation: Vec3::Y * 8.,
            ..Default::default()
        };
        let bounds =
            compute_group_bounds_in_frame_from_world(&world, &[ElementId(1)], &frame).unwrap();
        assert_eq!(bounds.min, Vec3::new(1., -6., 3.));
        assert_eq!(bounds.max, Vec3::new(4., -3., 6.));
        let rotated = GroupFrame {
            rotation: Quat::from_rotation_y(0.5),
            ..frame
        };
        assert!(
            compute_group_bounds_in_frame_from_world(&world, &[ElementId(1)], &rotated).is_some()
        );
    }

    #[test]
    fn recursive_members_are_unique_across_shared_nested_groups() {
        let mut world = World::new();
        world.spawn((
            ElementId(2),
            GroupMembers {
                name: "left".into(),
                member_ids: vec![ElementId(4)],
                frame: GroupFrame::identity(),
                linked_model: None,
            },
        ));
        world.spawn((
            ElementId(3),
            GroupMembers {
                name: "right".into(),
                member_ids: vec![ElementId(4)],
                frame: GroupFrame::identity(),
                linked_model: None,
            },
        ));
        world.spawn((
            ElementId(1),
            GroupMembers {
                name: "root".into(),
                member_ids: vec![ElementId(2), ElementId(3), ElementId(4)],
                frame: GroupFrame::identity(),
                linked_model: None,
            },
        ));

        let members = collect_group_members_recursive(&world, ElementId(1));
        assert_eq!(members, vec![ElementId(2), ElementId(3), ElementId(4)]);
    }

    #[test]
    fn legacy_assembly_group_dag_reconciles_to_one_nested_physical_tree() {
        let mut world = World::new();
        let mut allocator = ElementIdAllocator::default();
        allocator.set_next(300);
        world.insert_resource(allocator);
        let cardinals = [
            (
                "East",
                ElementId(6),
                ElementId(7),
                ElementId(250),
                ElementId(251),
            ),
            (
                "West",
                ElementId(9),
                ElementId(10),
                ElementId(252),
                ElementId(253),
            ),
            (
                "South",
                ElementId(12),
                ElementId(13),
                ElementId(254),
                ElementId(255),
            ),
            (
                "North",
                ElementId(15),
                ElementId(16),
                ElementId(256),
                ElementId(257),
            ),
        ];

        for (cardinal, wall_id, recipe_group_id, assembly_id, assembly_group_id) in cardinals {
            let recipe_root_id = ElementId(wall_id.0 - 1);
            world.spawn(recipe_root_id);
            world.spawn(wall_id);
            world.spawn((
                recipe_group_id,
                GroupMembers {
                    name: "wall_assembly assembly".into(),
                    member_ids: vec![recipe_root_id, wall_id],
                    frame: GroupFrame::identity(),
                    linked_model: None,
                },
            ));
            let label = format!("{cardinal} exterior wall assembly");
            world.spawn((
                assembly_id,
                SemanticAssembly {
                    assembly_type: "wall_assembly".into(),
                    label: label.clone(),
                    members: vec![AssemblyMemberRef {
                        target: wall_id,
                        role: "exterior_wall".into(),
                    }],
                    parameters: serde_json::Value::Null,
                    metadata: serde_json::Value::Null,
                },
            ));
            world.spawn((
                assembly_group_id,
                GroupMembers {
                    name: label,
                    member_ids: vec![wall_id],
                    frame: GroupFrame::identity(),
                    linked_model: None,
                },
            ));
        }

        let wall_assembly_ids = vec![
            ElementId(250),
            ElementId(252),
            ElementId(254),
            ElementId(256),
        ];
        world.spawn((
            ElementId(258),
            SemanticAssembly {
                assembly_type: "storey".into(),
                label: "Ground floor".into(),
                members: wall_assembly_ids
                    .iter()
                    .map(|target| AssemblyMemberRef {
                        target: *target,
                        role: "exterior_wall".into(),
                    })
                    .collect(),
                parameters: serde_json::Value::Null,
                metadata: serde_json::Value::Null,
            },
        ));
        world.spawn((
            ElementId(259),
            GroupMembers {
                name: "Ground floor".into(),
                member_ids: wall_assembly_ids.clone(),
                frame: GroupFrame::identity(),
                linked_model: None,
            },
        ));
        let mut house_members = wall_assembly_ids.clone();
        house_members.push(ElementId(258));
        world.spawn((
            ElementId(260),
            SemanticAssembly {
                assembly_type: "house".into(),
                label: "House".into(),
                members: house_members
                    .iter()
                    .map(|target| AssemblyMemberRef {
                        target: *target,
                        role: "system".into(),
                    })
                    .collect(),
                parameters: serde_json::Value::Null,
                metadata: serde_json::Value::Null,
            },
        ));
        world.spawn((
            ElementId(261),
            GroupMembers {
                name: "House".into(),
                member_ids: house_members,
                frame: GroupFrame::identity(),
                linked_model: None,
            },
        ));

        let report = reconcile_semantic_assembly_groups(&mut world);
        assert_eq!(report.linked_assemblies, 6);
        assert_eq!(report.rewritten_groups, 6);

        for (assembly_id, group_id) in [
            (250, 251),
            (252, 253),
            (254, 255),
            (256, 257),
            (258, 259),
            (260, 261),
        ] {
            assert!(world.iter_entities().any(|entity_ref| {
                entity_ref
                    .get::<crate::plugins::modeling::assembly::SemanticRelation>()
                    .is_some_and(|relation| {
                        relation.source == ElementId(assembly_id)
                            && relation.target == ElementId(group_id)
                            && relation.relation_type == ASSEMBLY_PHYSICAL_GROUP_RELATION
                    })
            }));
        }

        for (wall_id, recipe_group_id, wall_group_id) in
            [(6, 7, 251), (9, 10, 253), (12, 13, 255), (15, 16, 257)]
        {
            assert_eq!(
                find_group_for_member(&world, ElementId(wall_id)),
                Some(ElementId(recipe_group_id))
            );
            assert_eq!(
                find_group_for_member(&world, ElementId(recipe_group_id)),
                Some(ElementId(wall_group_id))
            );
        }
        let storey_entity = find_entity_by_element_id_readonly(&world, ElementId(259)).unwrap();
        assert_eq!(
            world.get::<GroupMembers>(storey_entity).unwrap().member_ids,
            vec![
                ElementId(251),
                ElementId(253),
                ElementId(255),
                ElementId(257)
            ]
        );
        let house_entity = find_entity_by_element_id_readonly(&world, ElementId(261)).unwrap();
        assert_eq!(
            world.get::<GroupMembers>(house_entity).unwrap().member_ids,
            vec![ElementId(259)],
            "the storey already covers every wall, so the house must not duplicate them"
        );
        assert_eq!(
            find_group_for_member(&world, ElementId(259)),
            Some(ElementId(261))
        );
    }

    #[test]
    fn ambiguous_legacy_parent_lookup_is_deterministic() {
        let mut world = World::new();
        world.spawn(ElementId(10));
        world.spawn((
            ElementId(30),
            GroupMembers {
                name: "later parent".into(),
                member_ids: vec![ElementId(10)],
                frame: GroupFrame::identity(),
                linked_model: None,
            },
        ));
        world.spawn((
            ElementId(20),
            GroupMembers {
                name: "earlier parent".into(),
                member_ids: vec![ElementId(10)],
                frame: GroupFrame::identity(),
                linked_model: None,
            },
        ));

        for _ in 0..10 {
            assert_eq!(
                find_group_for_member(&world, ElementId(10)),
                Some(ElementId(20))
            );
        }
    }
}

#[cfg(test)]
mod frame_orientation_tests {
    use super::*;
    use crate::plugins::{
        authored_edit_plan::{capture_snapshot, AuthoredEditPlanRegistry},
        commands::{enqueue_apply_entity_changes, ApplyEntityChangesCommand},
        history::{
            apply_pending_history_commands_for_test, History, PendingCommandQueue,
            SemanticEnforcement,
        },
        modeling::{
            array::{LinearArrayNode, LinearArraySnapshot, PolarArrayNode, PolarArraySnapshot},
            assembly::{AssemblySnapshot, RelationSnapshot, SemanticAssembly, SemanticRelation},
            bsp_csg::BooleanOp,
            csg::{CsgNode, CsgSnapshot},
            fillet::{ChamferNode, ChamferSnapshot, FilletNode, FilletSnapshot},
            mirror::{MirrorNode, MirrorPlane, MirrorSnapshot},
        },
        transform::{rigid_after, TransformMotion},
    };

    const EPS: f32 = 1e-5;

    fn quarter_turn_y() -> Quat {
        Quat::from_rotation_y(std::f32::consts::FRAC_PI_2)
    }

    fn rotated_frame() -> GroupFrame {
        GroupFrame {
            translation: Vec3::new(10.0, 0.0, 0.0),
            rotation: quarter_turn_y(),
        }
    }

    fn group(id: u64, frame: GroupFrame) -> GroupSnapshot {
        GroupSnapshot {
            element_id: ElementId(id),
            name: format!("g{id}"),
            member_ids: Vec::new(),
            frame,
            composite: None,
            linked_model: None,
            cached_bounds: None,
        }
    }

    fn as_group(entity: &BoxedEntity) -> &GroupSnapshot {
        entity
            .0
            .as_any()
            .downcast_ref::<GroupSnapshot>()
            .expect("group snapshot")
    }

    fn assert_frame(actual: &GroupFrame, expected: &GroupFrame) {
        assert!(
            actual.translation.abs_diff_eq(expected.translation, EPS),
            "{actual:?} vs {expected:?}"
        );
        assert!(
            actual.rotation.abs_diff_eq(expected.rotation, EPS),
            "{actual:?} vs {expected:?}"
        );
    }

    fn linear_array() -> BoxedEntity {
        BoxedEntity(Box::new(LinearArraySnapshot {
            element_id: ElementId(2),
            node: LinearArrayNode {
                source: ElementId(1),
                count: 3,
                spacing: Vec3::X * 2.0,
            },
        }))
    }

    fn polar_array() -> BoxedEntity {
        BoxedEntity(Box::new(PolarArraySnapshot {
            element_id: ElementId(3),
            node: PolarArrayNode {
                source: ElementId(1),
                count: 4,
                axis: Vec3::Y,
                total_angle_degrees: 360.0,
                center: Vec3::new(1.0, 0.0, 0.0),
            },
        }))
    }

    fn mirror() -> BoxedEntity {
        BoxedEntity(Box::new(MirrorSnapshot {
            element_id: ElementId(4),
            mirror_node: MirrorNode {
                source: ElementId(1),
                plane: MirrorPlane::new(Vec3::new(1.0, 0.0, 0.0), Vec3::X),
                merge: true,
            },
        }))
    }

    /// Snapshots that own no pose; their orientation follows operands/members.
    fn derived_snapshots() -> Vec<BoxedEntity> {
        vec![
            AssemblySnapshot {
                element_id: ElementId(5),
                assembly: SemanticAssembly {
                    assembly_type: "room".into(),
                    label: "room".into(),
                    members: Vec::new(),
                    parameters: Value::Null,
                    metadata: Value::Null,
                },
                refinement_state: None,
                obligations: None,
                claim_grounding: None,
                authoring_provenance: None,
            }
            .into(),
            RelationSnapshot {
                element_id: ElementId(6),
                relation: SemanticRelation {
                    source: ElementId(1),
                    target: ElementId(2),
                    relation_type: "bounds".into(),
                    parameters: Value::Null,
                },
            }
            .into(),
            BoxedEntity(Box::new(CsgSnapshot {
                element_id: ElementId(7),
                csg_node: CsgNode {
                    operand_a: ElementId(1),
                    operand_b: ElementId(2),
                    op: BooleanOp::Union,
                },
            })),
            BoxedEntity(Box::new(FilletSnapshot {
                element_id: ElementId(8),
                fillet_node: FilletNode {
                    source: ElementId(1),
                    radius: 0.1,
                    segments: 4,
                },
            })),
            BoxedEntity(Box::new(ChamferSnapshot {
                element_id: ElementId(9),
                chamfer_node: ChamferNode {
                    source: ElementId(1),
                    distance: 0.1,
                },
            })),
        ]
    }

    /// A snapshot with an orientation it cannot rotate.
    #[derive(Debug, Clone)]
    struct FixedOrientation;

    impl AuthoredEntity for FixedOrientation {
        fn orientation_support(&self) -> OrientationSupport {
            OrientationSupport::Unsupported
        }
        fn as_any(&self) -> &dyn Any {
            self
        }
        fn type_name(&self) -> &'static str {
            "fixed_orientation"
        }
        fn element_id(&self) -> ElementId {
            ElementId(99)
        }
        fn label(&self) -> String {
            "fixed".into()
        }
        fn center(&self) -> Vec3 {
            Vec3::ZERO
        }
        fn translate_by(&self, _delta: Vec3) -> BoxedEntity {
            self.box_clone()
        }
        fn rotate_by(&self, _rotation: Quat) -> BoxedEntity {
            self.box_clone()
        }
        fn scale_by(&self, _factor: Vec3, _center: Vec3) -> BoxedEntity {
            self.box_clone()
        }
        fn property_fields(&self) -> Vec<PropertyFieldDef> {
            Vec::new()
        }
        fn set_property_json(&self, _: &str, _: &Value) -> Result<BoxedEntity, String> {
            Err("fixed".into())
        }
        fn handles(&self) -> Vec<HandleInfo> {
            Vec::new()
        }
        fn to_json(&self) -> Value {
            Value::Null
        }
        fn apply_to(&self, _world: &mut World) {}
        fn remove_from(&self, _world: &mut World) {}
        fn draw_preview(&self, _gizmos: &mut Gizmos, _color: Color) {}
        fn box_clone(&self) -> BoxedEntity {
            BoxedEntity(Box::new(self.clone()))
        }
        fn eq_snapshot(&self, other: &dyn AuthoredEntity) -> bool {
            other.as_any().is::<Self>()
        }
    }

    #[test]
    fn group_rotate_by_orients_its_own_frame_and_bounds() {
        let mut snapshot = group(1, rotated_frame());
        snapshot.cached_bounds = Some(EntityBounds {
            min: Vec3::new(0.0, 0.0, 0.0),
            max: Vec3::new(2.0, 2.0, 2.0),
        });
        let q = Quat::from_rotation_z(0.7);
        let rotated = snapshot.rotate_by(q);
        let rotated = as_group(&rotated);
        assert_frame(&rotated.frame, &snapshot.frame.rotated(q));
        assert!(rotated.center().abs_diff_eq(q * snapshot.center(), EPS));
    }

    #[test]
    fn linear_array_rotation_orients_spacing() {
        let rotated = linear_array().rotate_by(quarter_turn_y());
        let snapshot = rotated
            .0
            .as_any()
            .downcast_ref::<LinearArraySnapshot>()
            .unwrap();
        assert!(snapshot
            .node
            .spacing
            .abs_diff_eq(quarter_turn_y() * (Vec3::X * 2.0), EPS));
    }

    #[test]
    fn polar_array_rotation_orients_axis_and_centre_and_translates() {
        let q = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
        let rotated = polar_array().rotate_by(q).translate_by(Vec3::Z);
        let node = &rotated
            .0
            .as_any()
            .downcast_ref::<PolarArraySnapshot>()
            .unwrap()
            .node;
        assert!(node.axis.abs_diff_eq(q * Vec3::Y, EPS));
        assert!(node
            .center
            .abs_diff_eq(q * Vec3::new(1.0, 0.0, 0.0) + Vec3::Z, EPS));
    }

    #[test]
    fn mirror_rotation_orients_plane() {
        let q = quarter_turn_y();
        let rotated = mirror().rotate_by(q).translate_by(Vec3::Y);
        let plane = &rotated
            .0
            .as_any()
            .downcast_ref::<MirrorSnapshot>()
            .unwrap()
            .mirror_node
            .plane;
        assert!(plane.normal.abs_diff_eq(q * Vec3::X, EPS));
        assert!(plane.origin.abs_diff_eq(q * Vec3::X + Vec3::Y, EPS));
    }

    #[test]
    fn pose_free_snapshots_declare_derived_orientation() {
        for snapshot in derived_snapshots() {
            assert_eq!(
                snapshot.orientation_support(),
                OrientationSupport::Derived,
                "{}",
                snapshot.type_name()
            );
            assert!(snapshot
                .rotate_by(quarter_turn_y())
                .0
                .eq_snapshot(snapshot.0.as_ref()));
        }
        for snapshot in [
            group(1, GroupFrame::identity()).into(),
            linear_array(),
            polar_array(),
            mirror(),
        ] {
            assert_eq!(snapshot.orientation_support(), OrientationSupport::Honored);
        }
    }

    #[test]
    fn composition_orients_every_frame_bearing_aggregate_through_one_path() {
        let frame = rotated_frame();
        let q = frame.rotation;

        let composed = compose_snapshot_into_frame(linear_array(), &frame).unwrap();
        let spacing = composed
            .0
            .as_any()
            .downcast_ref::<LinearArraySnapshot>()
            .unwrap()
            .node
            .spacing;
        assert!(spacing.abs_diff_eq(q * (Vec3::X * 2.0), EPS));

        let composed = compose_snapshot_into_frame(polar_array(), &frame).unwrap();
        let node = &composed
            .0
            .as_any()
            .downcast_ref::<PolarArraySnapshot>()
            .unwrap()
            .node;
        assert!(node.axis.abs_diff_eq(q * Vec3::Y, EPS));
        assert!(node
            .center
            .abs_diff_eq(frame.point_to_world(Vec3::new(1.0, 0.0, 0.0)), EPS));

        let composed = compose_snapshot_into_frame(mirror(), &frame).unwrap();
        let plane = &composed
            .0
            .as_any()
            .downcast_ref::<MirrorSnapshot>()
            .unwrap()
            .mirror_node
            .plane;
        assert!(plane.normal.abs_diff_eq(q * Vec3::X, EPS));
        assert!(plane.origin.abs_diff_eq(frame.point_to_world(Vec3::X), EPS));

        for snapshot in derived_snapshots() {
            let composed = compose_snapshot_into_frame(snapshot.clone(), &frame).unwrap();
            assert!(composed.0.eq_snapshot(snapshot.0.as_ref()));
        }
    }

    #[test]
    fn nested_group_in_rotated_frame_composes_like_frame_then() {
        let parent = rotated_frame();
        let local = GroupFrame {
            translation: Vec3::new(0.0, 1.0, 3.0),
            rotation: Quat::from_rotation_x(0.4),
        };
        for bounds in [
            None,
            Some(EntityBounds {
                min: Vec3::new(-1.0, 0.0, 1.0),
                max: Vec3::new(3.0, 2.0, 5.0),
            }),
        ] {
            let mut nested = group(1, local);
            nested.cached_bounds = bounds;
            let composed = compose_snapshot_into_frame(nested.into(), &parent).unwrap();
            assert_frame(&as_group(&composed).frame, &parent.then(&local));
        }

        // Three-deep nesting folds identically one level at a time.
        let leaf = GroupFrame {
            translation: Vec3::new(2.0, 0.0, 0.0),
            rotation: Quat::from_rotation_z(0.9),
        };
        let inner = compose_snapshot_into_frame(group(1, leaf).into(), &local).unwrap();
        let outer = compose_snapshot_into_frame(inner, &parent).unwrap();
        assert_frame(&as_group(&outer).frame, &parent.then(&local).then(&leaf));
    }

    #[test]
    fn unsupported_orientation_is_refused_only_under_a_rotated_frame() {
        let fixed: BoxedEntity = BoxedEntity(Box::new(FixedOrientation));
        assert_eq!(
            compose_snapshot_into_frame(fixed.clone(), &rotated_frame()).err(),
            Some(FrameCompositionError::OrientationUnsupported {
                type_name: "fixed_orientation"
            })
        );
        let translate_only = GroupFrame {
            translation: Vec3::X,
            rotation: Quat::IDENTITY,
        };
        assert!(compose_snapshot_into_frame(fixed.clone(), &translate_only).is_ok());
        assert!(compose_snapshot_into_frame(fixed, &GroupFrame::identity()).is_ok());
    }

    #[test]
    fn rigid_plan_rotates_aggregates_about_a_pivot() {
        let pivot = Vec3::new(1.0, 0.0, 2.0);
        let q = quarter_turn_y();
        let originals = vec![
            BoxedEntity::from(group(1, rotated_frame())),
            linear_array(),
            polar_array(),
            mirror(),
        ];
        let after = rigid_after(originals.iter(), TransformMotion::Rotate(q), pivot);

        let expected = GroupFrame {
            translation: pivot + q * (rotated_frame().translation - pivot),
            rotation: q * rotated_frame().rotation,
        };
        assert_frame(&as_group(&after[0]).frame, &expected);
        let polar = &after[2]
            .0
            .as_any()
            .downcast_ref::<PolarArraySnapshot>()
            .unwrap()
            .node;
        assert!(polar.center.abs_diff_eq(pivot + q * (Vec3::X - pivot), EPS));
        assert!(polar.axis.abs_diff_eq(q * Vec3::Y, EPS));
        let plane = &after[3]
            .0
            .as_any()
            .downcast_ref::<MirrorSnapshot>()
            .unwrap()
            .mirror_node
            .plane;
        assert!(plane.origin.abs_diff_eq(pivot + q * (Vec3::X - pivot), EPS));
    }

    #[test]
    fn committed_rotation_uses_the_preview_plan_and_undoes() {
        let mut world = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(GroupFactory);
        world.insert_resource(registry);
        world.init_resource::<History>();
        world.init_resource::<PendingCommandQueue>();
        world.init_resource::<SemanticEnforcement>();
        world.init_resource::<AuthoredEditPlanRegistry>();
        world.init_resource::<ElementIdAllocator>();

        let original = group(1, rotated_frame());
        original.apply_to(&mut world);
        let before = capture_snapshot(&world, ElementId(1)).expect("group captured");

        let pivot = Vec3::new(0.0, 0.0, 4.0);
        let q = Quat::from_rotation_y(0.6);
        let after = rigid_after([&before].into_iter(), TransformMotion::Rotate(q), pivot);
        enqueue_apply_entity_changes(
            &mut world,
            ApplyEntityChangesCommand {
                label: "Rotate group",
                before: vec![before.clone()],
                after: after.clone(),
            },
        );
        apply_pending_history_commands_for_test(&mut world);
        let committed = capture_snapshot(&world, ElementId(1)).unwrap();
        assert_frame(&as_group(&committed).frame, &as_group(&after[0]).frame);
        assert!(!committed.0.eq_snapshot(before.0.as_ref()));

        world.resource_mut::<PendingCommandQueue>().queue_undo();
        apply_pending_history_commands_for_test(&mut world);
        let restored = capture_snapshot(&world, ElementId(1)).unwrap();
        assert_frame(&as_group(&restored).frame, &rotated_frame());
    }
}
