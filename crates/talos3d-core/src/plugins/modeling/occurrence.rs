//! Occurrence system for PP51: Reusable Definition Foundation.
//!
//! An occurrence is a placed instance of a `Definition`. It carries an
//! `OccurrenceIdentity` (which definition, which version, which overrides)
//! and an `OccurrenceClassification` (dirty flag). The ECS evaluation
//! systems consume these components to produce geometry.

#[cfg(test)]
use super::{definition::DefinitionSnapshot, definition_assets::DefinitionAppExt};

use crate::plugins::modeling::{
    definition::DefinitionLookup, definition_assets::DefinitionWorldExt,
};

use std::{
    any::Any,
    collections::{HashMap, HashSet, VecDeque},
};

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    authored_entity::{
        AuthoredEntity, BoxedEntity, EntityBounds, HandleInfo, PropertyFieldDef,
        PushPullAffordance, PushPullBlockReason,
    },
    capability_registry::{AuthoredEntityFactory, FaceId},
    plugins::{
        commands::despawn_by_element_id,
        hosting_contracts::{HostedInteractionKind, HostingContractKindId},
        identity::ElementId,
        layers::LayerAssignment,
        materials::{
            material_assignment_from_value, material_assignment_option_from_value,
            MaterialAssignment,
        },
        modeling::{
            definition::{
                AxisRef, BodyExpr, ChildSlotDef, ConstraintSeverity, Definition, DefinitionId,
                DefinitionVersion, EvaluatorDecl, GeometryParamsHash, OverrideMap, ParamType,
                RepresentationKind, ResolvedParam, SlotCount, SlotLayout, SlotMultiplicity,
                TransformBinding,
            },
            mesh_generation::{NeedsMesh, PrimitiveMaterial},
            primitive_trait::{MeshGenerator, Primitive},
            primitives::ShapeRotation,
            profile::{Profile2d, ProfileExtrusion},
        },
    },
};

// ---------------------------------------------------------------------------
// OccurrenceIdentity — ECS component
// ---------------------------------------------------------------------------

/// ECS component that binds an entity to a `Definition` and records its
/// per-occurrence parameter overrides.
///
/// Domain-specific metadata is stored as opaque JSON so it can round-trip
/// through serialisation without any schema knowledge at this layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostedAnchor {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub position: [f32; 3],
}

impl HostedAnchor {
    pub fn vec3(&self) -> Vec3 {
        Vec3::new(self.position[0], self.position[1], self.position[2])
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostedPlacementBinding {
    /// Host capability selected on the A side of an A-hosts-B relationship.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_capability_id: Option<String>,
    /// Hosted requirement selected on the B Definition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hosted_requirement_id: Option<String>,
    /// Contract kind used for validation and domain-owned adaptation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract_kind: Option<HostingContractKindId>,
    /// The generic interaction kind, e.g. through penetration or surface mount.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interaction_kind: Option<HostedInteractionKind>,
    /// Host feature/opening/penetration entity created or updated by placement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_feature_element_id: Option<ElementId>,
    /// Stable id of the semantic placement plan that produced this binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement_plan_id: Option<String>,
    /// Stable id of the last resize plan that updated this binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resize_plan_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostedOccurrenceContext {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_element_id: Option<ElementId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opening_element_id: Option<ElementId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<HostedPlacementBinding>,
    #[serde(default)]
    pub anchors: Vec<HostedAnchor>,
}

impl HostedOccurrenceContext {
    pub fn anchor_position(&self, anchor_id: &str) -> Option<Vec3> {
        self.anchors
            .iter()
            .find(|anchor| anchor.id == anchor_id)
            .map(HostedAnchor::vec3)
    }
}

#[derive(Debug, Clone, Component, Serialize, Deserialize)]
pub struct OccurrenceIdentity {
    /// Explicit foreign-input interpretation; never recovered source intent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreign_interpretation: Option<crate::plugins::foreign_source::NativeInterpretation>,
    /// The definition this occurrence instantiates.
    pub definition_id: DefinitionId,
    /// The definition version this occurrence was instantiated from or last
    /// explicitly rebound to. It is authored provenance, not an evaluation
    /// stamp: occurrences always evaluate against the registry's current
    /// Definition, and a `definition.update` (of this Definition or of a child
    /// it is composed from) re-evaluates them without rewriting this field.
    pub definition_version: DefinitionVersion,
    /// Parameter values that override the definition's defaults.
    pub overrides: OverrideMap,
    /// Per-occurrence material override that shadows
    /// `Definition.material_assignment` when set (PP-099 / PP-MATREL-1
    /// slice 1). `None` means the occurrence inherits the Definition's
    /// default material binding via
    /// `Definition::resolve_material_assignment`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_override: Option<MaterialAssignment>,
    /// Domain-specific extension payload owned by higher-level products.
    ///
    /// Core does not interpret this value and excludes it from geometric
    /// dirty-tracking by design.
    #[serde(default)]
    pub domain_data: Value,
    /// Optional resolved hosting context used for hosted instantiation flows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hosting: Option<HostedOccurrenceContext>,
    /// Mirroring of this occurrence's plan symbol (presentation only; the 3D
    /// body is unaffected).
    #[serde(
        default,
        skip_serializing_if = "super::plan_symbol::PlanFlip::is_identity"
    )]
    pub plan_flip: super::plan_symbol::PlanFlip,
}

impl OccurrenceIdentity {
    /// Construct a minimal identity referencing `definition_id` with no overrides.
    pub fn new(definition_id: DefinitionId, definition_version: DefinitionVersion) -> Self {
        Self {
            definition_id,
            definition_version,
            foreign_interpretation: None,
            overrides: OverrideMap::default(),
            material_override: None,
            domain_data: Value::Null,
            hosting: None,
            plan_flip: Default::default(),
        }
    }
}

// ---------------------------------------------------------------------------
// OccurrenceClassification — ECS component
// ---------------------------------------------------------------------------

/// Lightweight classification component tracking which occurrence channels
/// are up to date.
#[derive(Debug, Clone, Component)]
pub struct OccurrenceClassification {
    /// When `true` the occurrence needs to be re-evaluated by
    /// `evaluate_occurrences`.
    pub mesh_dirty: bool,
    /// When `true` material assignment or finish data needs to be rebound.
    pub material_dirty: bool,
    /// When `true` the occurrence transform needs to be propagated without
    /// necessarily rebuilding geometry.
    pub transform_dirty: bool,
}

impl OccurrenceClassification {
    pub fn dirty_all() -> Self {
        Self {
            mesh_dirty: true,
            material_dirty: true,
            transform_dirty: true,
        }
    }

    pub fn clean() -> Self {
        Self {
            mesh_dirty: false,
            material_dirty: false,
            transform_dirty: false,
        }
    }

    pub fn mark_mesh_dirty(&mut self) {
        self.mesh_dirty = true;
    }

    pub fn mark_material_dirty(&mut self) {
        self.material_dirty = true;
    }

    pub fn mark_transform_dirty(&mut self) {
        self.transform_dirty = true;
    }

    pub fn clear_all(&mut self) {
        *self = Self::clean();
    }
}

impl Default for OccurrenceClassification {
    fn default() -> Self {
        Self::dirty_all()
    }
}

// ---------------------------------------------------------------------------
// GeneratedOccurrencePart — ECS component
// ---------------------------------------------------------------------------

/// Transient generated geometry owned by an authored occurrence.
///
/// These entities are not persisted; they are rebuilt whenever the root
/// occurrence is re-evaluated.
#[derive(Debug, Clone, Component)]
pub struct GeneratedOccurrencePart {
    pub owner: ElementId,
    pub slot_path: String,
    pub definition_id: DefinitionId,
}

// ---------------------------------------------------------------------------
// NeedsEval — ECS marker
// ---------------------------------------------------------------------------

/// Marker component: this occurrence entity must be re-evaluated this frame.
#[derive(Component)]
pub struct NeedsEval;

#[cfg(test)]
mod hosted_occurrence_contract_context_tests {
    use super::*;
    use crate::capability_registry::CapabilityRegistry;

    #[test]
    fn hosted_occurrence_contract_context_round_trips_generic_binding() {
        let context = HostedOccurrenceContext {
            host_element_id: Some(ElementId(10)),
            opening_element_id: Some(ElementId(11)),
            binding: Some(HostedPlacementBinding {
                host_capability_id: Some("wall.planar_opening".into()),
                hosted_requirement_id: Some("window.wall_through_opening".into()),
                contract_kind: Some(HostingContractKindId("architecture::wall_opening".into())),
                interaction_kind: Some(HostedInteractionKind::ThroughPenetration),
                host_feature_element_id: Some(ElementId(11)),
                placement_plan_id: Some("place-window-1".into()),
                resize_plan_id: Some("resize-window-1".into()),
            }),
            anchors: vec![HostedAnchor {
                id: "sill_midpoint".into(),
                kind: Some("attachment".into()),
                position: [1.0, 0.9, 0.0],
            }],
        };

        let value = serde_json::to_value(&context).unwrap();
        assert_eq!(value["binding"]["interaction_kind"], "through_penetration");
        assert_eq!(value["binding"]["host_feature_element_id"], 11);

        let parsed: HostedOccurrenceContext = serde_json::from_value(value).unwrap();
        assert_eq!(
            parsed
                .binding
                .as_ref()
                .and_then(|binding| binding.interaction_kind),
            Some(HostedInteractionKind::ThroughPenetration)
        );
        assert_eq!(
            parsed.anchor_position("sill_midpoint"),
            Some(Vec3::new(1.0, 0.9, 0.0))
        );
    }

    #[test]
    fn hosted_occurrence_contract_context_accepts_legacy_shape() {
        let parsed: HostedOccurrenceContext = serde_json::from_value(serde_json::json!({
            "host_element_id": 10,
            "opening_element_id": 11,
            "anchors": []
        }))
        .unwrap();

        assert!(parsed.binding.is_none());
        assert_eq!(parsed.host_element_id, Some(ElementId(10)));
    }

    #[test]
    fn deleting_hosted_occurrence_cascades_to_owned_opening_feature() {
        let occurrence_id = ElementId(20);
        let opening_id = ElementId(21);
        let mut identity =
            OccurrenceIdentity::new(DefinitionId("architecture.window.fixed".into()), 1);
        identity.hosting = Some(HostedOccurrenceContext {
            host_element_id: Some(ElementId(10)),
            opening_element_id: Some(opening_id),
            binding: Some(HostedPlacementBinding {
                host_feature_element_id: Some(opening_id),
                ..Default::default()
            }),
            anchors: Vec::new(),
        });

        let mut world = World::new();
        world.spawn((occurrence_id, identity));
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(OccurrenceFactory);

        assert_eq!(
            registry.expand_delete_ids(&world, &[occurrence_id]),
            vec![occurrence_id, opening_id],
        );
    }
}

// ---------------------------------------------------------------------------
// ChangedDefinitions — Bevy resource
// ---------------------------------------------------------------------------

/// Resource that collects `DefinitionId`s whose definitions changed since the
/// last propagation pass.
#[derive(Debug, Clone, Default, Resource)]
pub struct ChangedDefinitions {
    definitions: Vec<DefinitionId>,
}

impl ChangedDefinitions {
    /// Record that `id` has been changed and all its occurrences need re-evaluation.
    pub fn mark_changed(&mut self, id: DefinitionId) {
        if !self.definitions.contains(&id) {
            self.definitions.push(id);
        }
    }

    /// Drain and return all pending changed definition ids.
    pub fn drain(&mut self) -> Vec<DefinitionId> {
        std::mem::take(&mut self.definitions)
    }
}

// ---------------------------------------------------------------------------
// RepresentationCache — Bevy resource
// ---------------------------------------------------------------------------

pub const DEFAULT_REPRESENTATION_CACHE_CAPACITY: usize = 1024;

#[derive(Component, Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MeshCacheKey {
    pub definition_id: DefinitionId,
    pub definition_version: DefinitionVersion,
    pub geometry_params_hash: GeometryParamsHash,
    pub representation_kind: RepresentationKind,
}

impl MeshCacheKey {
    pub fn new(
        definition_id: DefinitionId,
        definition_version: DefinitionVersion,
        geometry_params_hash: GeometryParamsHash,
        representation_kind: RepresentationKind,
    ) -> Self {
        Self {
            definition_id,
            definition_version,
            geometry_params_hash,
            representation_kind,
        }
    }
}

#[derive(Debug, Clone, Resource)]
pub struct RepresentationCache {
    capacity: usize,
    entries: HashMap<MeshCacheKey, Handle<Mesh>>,
    lru: VecDeque<MeshCacheKey>,
}

impl Default for RepresentationCache {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_REPRESENTATION_CACHE_CAPACITY)
    }
}

impl RepresentationCache {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity,
            entries: HashMap::new(),
            lru: VecDeque::new(),
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn contains_key(&self, key: &MeshCacheKey) -> bool {
        self.entries.contains_key(key)
    }

    pub fn get(&mut self, key: &MeshCacheKey) -> Option<Handle<Mesh>> {
        let handle = self.entries.get(key).cloned()?;
        self.touch(key);
        Some(handle)
    }

    pub fn insert(&mut self, key: MeshCacheKey, handle: Handle<Mesh>) -> Handle<Mesh> {
        if self.capacity == 0 {
            self.clear();
            return handle;
        }

        self.entries.insert(key.clone(), handle.clone());
        self.touch(&key);
        self.evict_to_capacity();
        handle
    }

    pub fn invalidate_definition(&mut self, definition_id: &DefinitionId) -> usize {
        let before = self.entries.len();
        self.entries
            .retain(|key, _| &key.definition_id != definition_id);
        self.lru.retain(|key| &key.definition_id != definition_id);
        before - self.entries.len()
    }

    pub fn invalidate_definition_version(
        &mut self,
        definition_id: &DefinitionId,
        definition_version: DefinitionVersion,
    ) -> usize {
        let before = self.entries.len();
        self.entries.retain(|key, _| {
            &key.definition_id != definition_id || key.definition_version != definition_version
        });
        self.lru.retain(|key| {
            &key.definition_id != definition_id || key.definition_version != definition_version
        });
        before - self.entries.len()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.lru.clear();
    }

    fn touch(&mut self, key: &MeshCacheKey) {
        self.lru.retain(|existing| existing != key);
        self.lru.push_back(key.clone());
    }

    fn evict_to_capacity(&mut self) {
        while self.entries.len() > self.capacity {
            let Some(oldest) = self.lru.pop_front() else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }
}

// ---------------------------------------------------------------------------
// OccurrenceSnapshot — AuthoredEntity impl
// ---------------------------------------------------------------------------

/// Serialisable snapshot of an occurrence, used by the undo/redo history and
/// the persistence layer.
///
/// Stores a local translation offset, rotation, and scale so that transforms
/// applied by the user are preserved without touching the definition's
/// parameters.
#[derive(Debug, Clone)]
pub struct OccurrenceSnapshot {
    /// Unique identity of the entity in this document.
    pub element_id: ElementId,
    /// Definition binding and parameter overrides.
    pub identity: OccurrenceIdentity,
    /// Human-readable label shown in the UI.
    pub label: String,
    /// Authored layer assignment, preserved across replacement and history.
    pub layer: Option<String>,
    /// World-space translation offset (baked from user transforms).
    pub offset: Vec3,
    /// Additional rotation applied on top of the evaluated geometry.
    pub rotation: Quat,
    /// Non-uniform scale applied on top of the evaluated geometry.
    pub scale: Vec3,
    /// Cached world-space bounds of generated occurrence parts.
    ///
    /// This is capture-time UI/interaction metadata, not persisted model state.
    /// It lets selection handles and transform previews use the same bounds that
    /// occurrence selection outlines already draw from.
    pub generated_bounds: Option<EntityBounds>,
}

impl OccurrenceSnapshot {
    /// Construct a new snapshot with identity transform.
    pub fn new(
        element_id: ElementId,
        identity: OccurrenceIdentity,
        label: impl Into<String>,
    ) -> Self {
        Self {
            element_id,
            identity,
            label: label.into(),
            layer: None,
            offset: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            generated_bounds: None,
        }
    }

    fn apply_layer(&self, world: &mut World) {
        if let Some(entity) =
            crate::plugins::commands::find_entity_by_element_id(world, self.element_id)
        {
            match &self.layer {
                Some(layer) => {
                    world.entity_mut(entity).insert(LayerAssignment::new(layer));
                }
                None => {
                    world.entity_mut(entity).remove::<LayerAssignment>();
                }
            }
        }
    }
}

impl AuthoredEntity for OccurrenceSnapshot {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn type_name(&self) -> &'static str {
        "occurrence"
    }

    fn element_id(&self) -> ElementId {
        self.element_id
    }

    fn label(&self) -> String {
        self.label.clone()
    }

    fn center(&self) -> Vec3 {
        self.generated_bounds
            .map(|bounds| bounds.center())
            .unwrap_or(self.offset)
    }

    fn translate_by(&self, delta: Vec3) -> BoxedEntity {
        let mut next = self.clone();
        next.offset += delta;
        if let Some(bounds) = next.generated_bounds.as_mut() {
            bounds.min += delta;
            bounds.max += delta;
        }
        BoxedEntity(Box::new(next))
    }

    fn rotate_by(&self, rotation: Quat) -> BoxedEntity {
        let mut next = self.clone();
        next.rotation = rotation * next.rotation;
        // A Definition body can sit far from its occurrence origin. The
        // aggregate planner orbits the post-rotation centre around its pivot.
        next.generated_bounds = self.generated_bounds.map(|bounds| {
            bounds.map_corners(|point| self.offset + rotation * (point - self.offset))
        });
        BoxedEntity(Box::new(next))
    }

    fn scale_by(&self, factor: Vec3, _center: Vec3) -> BoxedEntity {
        let mut next = self.clone();
        next.scale *= factor;
        BoxedEntity(Box::new(next))
    }

    fn push_pull_affordance(&self, _face_id: FaceId) -> PushPullAffordance {
        PushPullAffordance::Blocked(PushPullBlockReason::UnsupportedFace)
    }

    fn property_fields(&self) -> Vec<PropertyFieldDef> {
        vec![crate::authored_entity::property_field(
            "label",
            crate::authored_entity::PropertyValueKind::Text,
            Some(crate::authored_entity::PropertyValue::Text(
                self.label.clone(),
            )),
        )]
    }

    fn set_property_json(&self, property_name: &str, value: &Value) -> Result<BoxedEntity, String> {
        if matches!(property_name, "material" | "material_assignment") {
            return self.set_material_assignment(material_assignment_option_from_value(value)?);
        }
        let mut next = self.clone();
        if property_name == "label" {
            next.label = value
                .as_str()
                .ok_or("Occurrence label must be text")?
                .to_string();
            return Ok(BoxedEntity(Box::new(next)));
        }
        next.identity.overrides.set(property_name, value.clone());
        Ok(BoxedEntity(Box::new(next)))
    }

    fn material_assignment(&self) -> Option<MaterialAssignment> {
        self.identity.material_override.clone()
    }

    fn set_material_assignment(
        &self,
        assignment: Option<MaterialAssignment>,
    ) -> Result<BoxedEntity, String> {
        let mut next = self.clone();
        next.identity.material_override = assignment;
        Ok(next.into())
    }

    fn handles(&self) -> Vec<HandleInfo> {
        vec![]
    }

    fn bounds(&self) -> Option<EntityBounds> {
        self.generated_bounds
    }

    fn to_json(&self) -> Value {
        let mut value = serde_json::json!({
            "element_id": self.element_id,
            "identity": self.identity,
            "label": self.label,
            "offset": [self.offset.x, self.offset.y, self.offset.z],
            "rotation": [self.rotation.x, self.rotation.y, self.rotation.z, self.rotation.w],
            "scale": [self.scale.x, self.scale.y, self.scale.z],
        });
        if let Some(layer) = &self.layer {
            value["layer"] = serde_json::json!(layer);
        }
        value
    }

    fn apply_to(&self, world: &mut World) {
        let transform = Transform {
            translation: self.offset,
            rotation: self.rotation,
            scale: self.scale,
        };

        let result = world.definition_scope(|world, registry| {
            render_occurrence(
                world,
                &registry,
                self.element_id,
                &self.identity,
                transform,
                Some(&self.label),
            )
        });
        if let Err(error) = result {
            // Older documents can contain unresolved bodies. Keep their authored
            // identity/controls on reload even when materialization is refused.
            // For an existing live occurrence, retain its last valid geometry.
            if crate::plugins::commands::find_entity_by_element_id(world, self.element_id).is_none()
            {
                ensure_occurrence_root_entity(
                    world,
                    self.element_id,
                    &self.identity,
                    transform,
                    Some(&self.label),
                );
            }
            warn!(
                "Failed to evaluate occurrence {} from definition '{}': {}",
                self.element_id.0, self.identity.definition_id, error
            );
        }
        self.apply_layer(world);
    }

    fn apply_with_previous(&self, world: &mut World, previous: Option<&dyn AuthoredEntity>) {
        let Some(previous) = previous.and_then(|p| p.as_any().downcast_ref::<OccurrenceSnapshot>())
        else {
            self.apply_to(world);
            return;
        };

        let dirty = classify_occurrence_snapshot_change(&world.definitions(), self, previous);
        let material_dirty = dirty.material_dirty;

        let entity = crate::plugins::commands::find_entity_by_element_id(world, self.element_id);
        // A materialized single-mesh Definition already has geometry in local
        // coordinates. Its pose can change without evaluating its source again.
        let cached_pose = dirty.transform_dirty
            && !dirty.mesh_dirty
            && entity.is_some_and(|e| {
                world.get::<RetainedOccurrence>(e).is_some() && world.get::<NeedsEval>(e).is_none()
            });
        if (dirty.mesh_dirty || dirty.transform_dirty) && !cached_pose {
            self.apply_to(world);
        } else if let Some(entity) = entity {
            let mut entity_mut = world.entity_mut(entity);
            if cached_pose {
                let pose = self.preview_transform().unwrap();
                entity_mut.insert((OccurrencePlacement(pose), pose, GlobalTransform::from(pose)));
            }
            entity_mut.insert((self.identity.clone(), Name::new(self.label.clone())));
            if let Some(mut classification) = entity_mut.get_mut::<OccurrenceClassification>() {
                if dirty.material_dirty {
                    classification.mark_material_dirty();
                }
            } else {
                entity_mut.insert(dirty);
            }
        }
        if material_dirty {
            if let (Some(entity), Ok(definition)) = (
                crate::plugins::commands::find_entity_by_element_id(world, self.element_id),
                world
                    .definitions()
                    .effective_definition(&self.identity.definition_id),
            ) {
                apply_occurrence_material_assignment(world, entity, &definition, &self.identity);
            }
        }
        self.apply_layer(world);
    }

    fn remove_from(&self, world: &mut World) {
        cleanup_generated_occurrence_parts(world, self.element_id);
        despawn_by_element_id(world, self.element_id);
    }

    fn preview_transform(&self) -> Option<Transform> {
        Some(Transform {
            translation: self.offset,
            rotation: self.rotation,
            scale: self.scale,
        })
    }

    fn draw_preview(&self, gizmos: &mut Gizmos, color: Color) {
        if let Some(bounds) = self.generated_bounds {
            draw_box_edges(gizmos, bounds.corners(), color);
        }
    }

    fn preview_line_count(&self) -> usize {
        self.generated_bounds.map(|_| 12).unwrap_or(0)
    }

    fn box_clone(&self) -> BoxedEntity {
        BoxedEntity(Box::new(self.clone()))
    }

    fn eq_snapshot(&self, other: &dyn AuthoredEntity) -> bool {
        other.type_name() == self.type_name() && other.to_json() == self.to_json()
    }
}

fn classify_occurrence_snapshot_change(
    registry: &dyn crate::plugins::modeling::definition::DefinitionLookup,
    next: &OccurrenceSnapshot,
    previous: &OccurrenceSnapshot,
) -> OccurrenceClassification {
    let mut dirty = OccurrenceClassification::clean();

    if next.offset != previous.offset
        || next.rotation != previous.rotation
        || next.scale != previous.scale
    {
        dirty.mark_transform_dirty();
    }

    if next.identity.definition_id != previous.identity.definition_id
        || next.identity.definition_version != previous.identity.definition_version
        || next.identity.hosting != previous.identity.hosting
    {
        dirty.mark_mesh_dirty();
    }

    if next.identity.material_override != previous.identity.material_override {
        dirty.mark_material_dirty();
    }

    classify_override_map_change(registry, &next.identity, &previous.identity, &mut dirty);
    dirty
}

fn classify_override_map_change(
    registry: &dyn crate::plugins::modeling::definition::DefinitionLookup,
    next: &OccurrenceIdentity,
    previous: &OccurrenceIdentity,
    dirty: &mut OccurrenceClassification,
) {
    if next.overrides.0 == previous.overrides.0 {
        return;
    }

    let Ok(definition) = registry.effective_definition(&next.definition_id) else {
        dirty.mark_mesh_dirty();
        return;
    };

    for name in changed_override_names(&next.overrides, &previous.overrides) {
        match definition.interface.parameters.get(&name) {
            Some(parameter) if !parameter.geometry_affecting => dirty.mark_material_dirty(),
            Some(_) | None => dirty.mark_mesh_dirty(),
        }
    }
}

fn changed_override_names(next: &OverrideMap, previous: &OverrideMap) -> Vec<String> {
    let mut names: Vec<String> = next
        .0
        .keys()
        .chain(previous.0.keys())
        .filter(|name| next.get(name) != previous.get(name))
        .cloned()
        .collect();
    names.sort();
    names.dedup();
    names
}

impl From<OccurrenceSnapshot> for BoxedEntity {
    fn from(snapshot: OccurrenceSnapshot) -> Self {
        BoxedEntity(Box::new(snapshot))
    }
}

// ---------------------------------------------------------------------------
// OccurrenceFactory — AuthoredEntityFactory impl
// ---------------------------------------------------------------------------

/// Factory that reconstructs `OccurrenceSnapshot`s from persisted JSON.
pub struct OccurrenceFactory;

impl AuthoredEntityFactory for OccurrenceFactory {
    fn type_name(&self) -> &'static str {
        "occurrence"
    }

    fn capture_snapshot(
        &self,
        entity_ref: &bevy::ecs::world::EntityRef,
        world: &World,
    ) -> Option<BoxedEntity> {
        let element_id = *entity_ref.get::<ElementId>()?;
        let mut identity = entity_ref.get::<OccurrenceIdentity>()?.clone();
        let live = entity_ref.get::<MaterialAssignment>().cloned();
        let inherited = entity_ref
            .get::<InheritedOccurrenceMaterial>()
            .map(|cached| cached.0.clone())
            .unwrap_or_else(|| {
                world
                    .try_definitions()
                    .and_then(|r| r.effective_definition(&identity.definition_id).ok())
                    .and_then(|d| definition_material_assignment(&d))
            });
        let expected = identity.material_override.clone().or(inherited.clone());
        if live != expected {
            identity.material_override = if live == inherited { None } else { live };
        }
        let label = entity_ref
            .get::<Name>()
            .map(|name| name.as_str().to_string())
            .unwrap_or_else(|| "Occurrence".to_string());
        let transform = entity_ref
            .get::<OccurrencePlacement>()
            .map(|p| p.0)
            .or_else(|| entity_ref.get::<Transform>().copied())
            .unwrap_or_default();
        Some(
            OccurrenceSnapshot {
                element_id,
                identity,
                label,
                layer: entity_ref.get::<LayerAssignment>().map(|l| l.layer.clone()),
                offset: transform.translation,
                rotation: transform.rotation,
                scale: transform.scale,
                generated_bounds: occurrence_generated_bounds(world, element_id),
            }
            .into(),
        )
    }

    fn contribute_model_summary(
        &self,
        world: &World,
        summary: &mut crate::capability_registry::ModelSummaryAccumulator,
    ) {
        let bounds = all_occurrence_generated_bounds(world);
        let Some(mut query) = world.try_query::<(Entity, &ElementId, &OccurrenceIdentity)>() else {
            return;
        };
        for (entity, id, _) in query.iter(world) {
            if world
                .get::<crate::plugins::definition_preview_scene::PreviewOnly>(entity)
                .is_some()
            {
                continue;
            }
            *summary
                .entity_counts
                .entry("occurrence".into())
                .or_default() += 1;
            if let Some(bounds) = bounds.get(id) {
                summary.bounding_points.extend([bounds.min, bounds.max]);
            }
        }
    }

    fn from_persisted_json(&self, data: &Value) -> Result<BoxedEntity, String> {
        let element_id_val = data
            .get("element_id")
            .ok_or_else(|| "Missing 'element_id'".to_string())?;
        let element_id: ElementId =
            serde_json::from_value(element_id_val.clone()).map_err(|e| e.to_string())?;

        let identity_val = data
            .get("identity")
            .ok_or_else(|| "Missing 'identity'".to_string())?;
        let identity: OccurrenceIdentity =
            serde_json::from_value(identity_val.clone()).map_err(|e| e.to_string())?;

        let label = data
            .get("label")
            .and_then(|v| v.as_str())
            .unwrap_or("Occurrence")
            .to_string();

        let offset = data
            .get("offset")
            .and_then(|v| serde_json::from_value::<[f32; 3]>(v.clone()).ok())
            .map(|[x, y, z]| Vec3::new(x, y, z))
            .unwrap_or(Vec3::ZERO);

        let rotation = data
            .get("rotation")
            .and_then(|v| serde_json::from_value::<[f32; 4]>(v.clone()).ok())
            .map(|[x, y, z, w]| Quat::from_xyzw(x, y, z, w))
            .unwrap_or(Quat::IDENTITY);

        let scale = data
            .get("scale")
            .and_then(|v| serde_json::from_value::<[f32; 3]>(v.clone()).ok())
            .map(|[x, y, z]| Vec3::new(x, y, z))
            .unwrap_or(Vec3::ONE);

        Ok(OccurrenceSnapshot {
            element_id,
            identity,
            label,
            layer: data.get("layer").and_then(Value::as_str).map(str::to_owned),
            offset,
            rotation,
            scale,
            generated_bounds: None,
        }
        .into())
    }

    fn from_create_request(&self, _world: &World, _request: &Value) -> Result<BoxedEntity, String> {
        Err(
            "Occurrences are created via the definition API, not from a generic create request"
                .to_string(),
        )
    }

    fn draw_selection(&self, world: &World, entity: Entity, gizmos: &mut Gizmos, color: Color) {
        // A turned occurrence is outlined by its own turned box, not by the
        // world-axis box around it, so the outline matches what was selected.
        if let (Some(bounds), Some(pose)) = (
            world.get::<OccurrenceLocalBounds>(entity),
            world.get::<Transform>(entity),
        ) {
            draw_box_edges(
                gizmos,
                oriented_box_corners(bounds.0.min, bounds.0.max, pose),
                color,
            );
        } else if let Some(owner) = world.get::<ElementId>(entity) {
            if let Some(bounds) = occurrence_generated_bounds(world, *owner) {
                draw_box_edges(gizmos, bounds.corners(), color);
            }
        }
    }

    fn selection_line_count(&self, world: &World, entity: Entity) -> usize {
        world
            .get::<ElementId>(entity)
            .and_then(|id| occurrence_generated_bounds(world, *id))
            .map_or(0, |_| 12)
    }

    fn collect_delete_dependencies(
        &self,
        world: &World,
        requested_ids: &[ElementId],
        out: &mut Vec<ElementId>,
    ) {
        // A hosted occurrence owns the host feature created for its placement.
        // Deleting only the filling while leaving that internal opening behind
        // produces a stale void which is persisted and materializes again on
        // reload. The opening is deliberately not user-editable on its own, so
        // occurrence deletion is the authoritative way to close it.
        // `try_query` yields `None` when `OccurrenceIdentity` was never
        // registered — a document that has never held an occurrence. Unwrapping
        // that panicked on any delete in such a world, which is the ordinary
        // state of a new document.
        let Some(mut query) = world.try_query::<(&ElementId, &OccurrenceIdentity)>() else {
            return;
        };
        for (element_id, identity) in query.iter(world) {
            if !requested_ids.contains(element_id) {
                continue;
            }
            let Some(hosting) = identity.hosting.as_ref() else {
                continue;
            };
            for opening_id in [
                hosting.opening_element_id,
                hosting
                    .binding
                    .as_ref()
                    .and_then(|binding| binding.host_feature_element_id),
            ]
            .into_iter()
            .flatten()
            {
                if !out.contains(&opening_id) {
                    out.push(opening_id);
                }
            }
        }
    }
}

/// Aggregate occurrence presentation bounds in one scene pass. Group selection
/// must not capture Definitions or rescan all generated parts for every member.
pub(crate) fn all_occurrence_generated_bounds(world: &World) -> HashMap<ElementId, EntityBounds> {
    let mut bounds = HashMap::<ElementId, EntityBounds>::new();
    let mut include = |owner: ElementId, value: EntityBounds| {
        bounds
            .entry(owner)
            .and_modify(|b| {
                b.min = b.min.min(value.min);
                b.max = b.max.max(value.max);
            })
            .or_insert(value);
    };
    if let Some(mut query) = world.try_query_filtered::<(
        &GeneratedOccurrencePart,
        &ProfileExtrusion,
        Option<&ShapeRotation>,
    ), Without<ChildOf>>()
    {
        for (part, extrusion, rotation) in query.iter(world) {
            if let Some(value) = extrusion.bounds(rotation.copied().unwrap_or_default().0) {
                include(part.owner, value);
            }
        }
    }
    if let Some(mut query) = world.try_query_filtered::<(
        &GeneratedOccurrencePart,
        &bevy::camera::primitives::Aabb,
        &GlobalTransform,
    ), Without<ChildOf>>()
    {
        for (part, aabb, transform) in query.iter(world) {
            include(part.owner, aabb_to_entity_bounds(aabb, transform));
        }
    }
    if let Some(mut query) = world.try_query::<(Entity, &ElementId, &OccurrenceIdentity)>() {
        for (entity, owner, _) in query.iter(world) {
            if let (Some(local), Some(pose)) = (
                world.get::<OccurrenceLocalBounds>(entity),
                world.get::<Transform>(entity),
            ) {
                include(
                    *owner,
                    aabb_to_entity_bounds(
                        &bevy::camera::primitives::Aabb::from_min_max(local.0.min, local.0.max),
                        &GlobalTransform::from(*pose),
                    ),
                );
            } else if let (Some(aabb), Some(global)) = (
                world.get::<bevy::camera::primitives::Aabb>(entity),
                world.get::<GlobalTransform>(entity),
            ) {
                include(*owner, aabb_to_entity_bounds(aabb, global));
            }
        }
    }
    bounds
}

pub(crate) fn occurrence_generated_bounds(world: &World, owner: ElementId) -> Option<EntityBounds> {
    if let Some(entity) = crate::plugins::commands::find_entity_by_element_id_readonly(world, owner)
    {
        if let (Some(bounds), Some(pose)) = (
            world.get::<OccurrenceLocalBounds>(entity),
            world.get::<Transform>(entity),
        ) {
            return Some(aabb_to_entity_bounds(
                &bevy::camera::primitives::Aabb::from_min_max(bounds.0.min, bounds.0.max),
                &GlobalTransform::from(*pose),
            ));
        }
    }
    let mut min = Vec3::splat(f32::MAX);
    let mut max = Vec3::splat(f32::MIN);
    let mut any = false;

    // --- Path 1: generated parts that carry a ProfileExtrusion (analytically exact,
    //             no async Bevy Aabb needed). This is the fast path for compound slots.
    if let Some(mut query) = world.try_query::<(
        &GeneratedOccurrencePart,
        &ProfileExtrusion,
        Option<&ShapeRotation>,
    )>() {
        for (generated, extrusion, rotation) in query.iter(world) {
            if generated.owner != owner {
                continue;
            }
            let Some(bounds) = extrusion.bounds(rotation.copied().unwrap_or_default().0) else {
                continue;
            };
            min = min.min(bounds.min);
            max = max.max(bounds.max);
            any = true;
        }
    }

    // --- Path 2: generated parts that used the cached-mesh path (Mesh3d + Aabb).
    //             Compound slots that hit the representation cache take this path.
    if let Some(mut query) = world.try_query::<(
        &GeneratedOccurrencePart,
        &bevy::camera::primitives::Aabb,
        &GlobalTransform,
    )>() {
        for (generated, aabb, global_transform) in query.iter(world) {
            if generated.owner != owner {
                continue;
            }
            let bounds = aabb_to_entity_bounds(aabb, global_transform);
            min = min.min(bounds.min);
            max = max.max(bounds.max);
            any = true;
        }
    }

    // --- Path 3: root occurrence entity itself when it carries a cached mesh.
    //             Single-leaf occurrences (non-compound, non-profile-extrusion) land here.
    if let Some(mut query) = world.try_query::<(
        &ElementId,
        &bevy::camera::primitives::Aabb,
        &GlobalTransform,
    )>() {
        for (eid, aabb, global_transform) in query.iter(world) {
            if *eid != owner {
                continue;
            }
            let bounds = aabb_to_entity_bounds(aabb, global_transform);
            min = min.min(bounds.min);
            max = max.max(bounds.max);
            any = true;
        }
    }

    any.then_some(EntityBounds { min, max })
}

/// Convert a Bevy axis-aligned bounding box (local space) plus a `GlobalTransform`
/// into an [`EntityBounds`] in world space.
fn aabb_to_entity_bounds(
    aabb: &bevy::camera::primitives::Aabb,
    global_transform: &GlobalTransform,
) -> EntityBounds {
    let center = Vec3::from(aabb.center);
    let half = Vec3::from(aabb.half_extents);
    let local_corners = [
        center + Vec3::new(-half.x, -half.y, -half.z),
        center + Vec3::new(-half.x, -half.y, half.z),
        center + Vec3::new(half.x, -half.y, half.z),
        center + Vec3::new(half.x, -half.y, -half.z),
        center + Vec3::new(-half.x, half.y, -half.z),
        center + Vec3::new(-half.x, half.y, half.z),
        center + Vec3::new(half.x, half.y, half.z),
        center + Vec3::new(half.x, half.y, -half.z),
    ];
    let mut world_min = Vec3::splat(f32::MAX);
    let mut world_max = Vec3::splat(f32::MIN);
    for corner in &local_corners {
        let world_corner = global_transform.transform_point(*corner);
        world_min = world_min.min(world_corner);
        world_max = world_max.max(world_corner);
    }
    EntityBounds {
        min: world_min,
        max: world_max,
    }
}

/// The eight corners of the local box `min..max` placed by `pose`, in the
/// order `EntityBounds::corners` uses.
fn oriented_box_corners(min: Vec3, max: Vec3, pose: &Transform) -> [Vec3; 8] {
    EntityBounds { min, max }
        .corners()
        .map(|corner| pose.transform_point(corner))
}

fn draw_box_edges(gizmos: &mut Gizmos, corners: [Vec3; 8], color: Color) {
    for i in 0..4 {
        gizmos.line(corners[i], corners[(i + 1) % 4], color);
    }
    for i in 4..8 {
        gizmos.line(corners[i], corners[4 + (i - 4 + 1) % 4], color);
    }
    for i in 0..4 {
        gizmos.line(corners[i], corners[i + 4], color);
    }
}

// ---------------------------------------------------------------------------
// ECS evaluation systems
// ---------------------------------------------------------------------------

/// Drain the pending changes and widen them to every Definition that must be
/// re-evaluated as a consequence, dropping their cached representations.
///
/// A compound or derived Definition is evaluated from its children and base at
/// occurrence time, so replacing a leaf body changes the geometry of every
/// consumer even though only the leaf's version was bumped.
fn drain_changed_with_dependents(
    changed: &mut ChangedDefinitions,
    registry: Option<&dyn crate::plugins::modeling::definition::DefinitionLookup>,
    representation_cache: &mut RepresentationCache,
) -> HashSet<DefinitionId> {
    let ids = changed.drain();
    let ids = match registry {
        Some(registry) if !ids.is_empty() => registry.with_dependents(&ids),
        _ => ids.into_iter().collect(),
    };
    for id in &ids {
        representation_cache.invalidate_definition(id);
    }
    ids
}

/// Mark all occurrences of changed definitions as needing re-evaluation.
pub fn propagate_definition_changes(
    mut changed: ResMut<ChangedDefinitions>,
    registry: Option<crate::plugins::modeling::definition_assets::DefinitionRead>,
    mut representation_cache: ResMut<RepresentationCache>,
    mut query: Query<(&OccurrenceIdentity, &mut OccurrenceClassification)>,
) {
    let ids = drain_changed_with_dependents(
        &mut changed,
        registry.as_ref().map(|r| r as &dyn DefinitionLookup),
        &mut representation_cache,
    );
    if ids.is_empty() {
        return;
    }
    for (identity, mut classification) in &mut query {
        if ids.contains(&identity.definition_id) {
            classification.mark_mesh_dirty();
        }
    }
}

/// Full-entity variant that can insert the `NeedsEval` marker.
pub fn propagate_definition_changes_with_commands(
    mut changed: ResMut<ChangedDefinitions>,
    registry: Option<crate::plugins::modeling::definition_assets::DefinitionRead>,
    mut representation_cache: ResMut<RepresentationCache>,
    query: Query<(Entity, &OccurrenceIdentity)>,
    mut commands: Commands,
) {
    let ids = drain_changed_with_dependents(
        &mut changed,
        registry.as_ref().map(|r| r as &dyn DefinitionLookup),
        &mut representation_cache,
    );
    if ids.is_empty() {
        return;
    }
    for (entity, identity) in &query {
        if ids.contains(&identity.definition_id) {
            commands.entity(entity).insert(NeedsEval);
        }
    }
}

/// Re-evaluate occurrences that have the `NeedsEval` marker component.
pub fn evaluate_occurrences(world: &mut World) {
    let occurrences: Vec<(Entity, ElementId, OccurrenceIdentity, Transform)> = {
        let mut query = world.query_filtered::<
            (Entity, &ElementId, &OccurrenceIdentity, Option<&Transform>),
            With<NeedsEval>,
        >();
        query
            .iter(world)
            .map(|(entity, element_id, identity, transform)| {
                (
                    entity,
                    *element_id,
                    identity.clone(),
                    transform.copied().unwrap_or_default(),
                )
            })
            .collect()
    };

    if occurrences.is_empty() {
        return;
    }
    // Borrow native assets while materializing; never copy the whole catalog.
    world.definition_scope(|world, registry| {
        for (entity, element_id, identity, transform) in occurrences {
            if let Err(error) =
                render_occurrence(world, &registry, element_id, &identity, transform, None)
            {
                warn!(
                    "Failed to re-evaluate occurrence {} from definition '{}': {}",
                    element_id.0, identity.definition_id, error
                );
                cleanup_generated_occurrence_parts(world, element_id);
                clear_occurrence_root_geometry(world, entity);
                if let Ok(mut entity_mut) = world.get_entity_mut(entity) {
                    entity_mut.insert((identity.clone(), transform));
                }
            }

            if let Ok(mut entity_mut) = world.get_entity_mut(entity) {
                entity_mut.remove::<NeedsEval>();
                if let Some(mut classification) = entity_mut.get_mut::<OccurrenceClassification>() {
                    classification.clear_all();
                } else {
                    entity_mut.insert(OccurrenceClassification::clean());
                }
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Evaluation helpers
// ---------------------------------------------------------------------------

struct EvaluatedDefinitionState {
    values: HashMap<String, Value>,
    units: HashMap<String, crate::plugins::units::Unit>,
}

struct CompoundSpawnContext {
    owner: ElementId,
    parent_translation: Vec3,
    parent_rotation: Quat,
    slot_path: String,
    local_translation_offset: Vec3,
}

#[derive(Debug, Clone)]
pub(crate) struct CompoundSlotOccurrenceContext {
    pub definition_id: DefinitionId,
    pub overrides: OverrideMap,
}

/// Resolve the concrete child Definition occurrence represented by a compound
/// slot path. The returned overrides are the parent-authored binding values
/// for that child, so consumers can preview or inspect the same occurrence a
/// compound instance would generate instead of falling back to child defaults.
pub(crate) fn resolve_compound_slot_occurrence_context(
    registry: &dyn crate::plugins::modeling::definition::DefinitionLookup,
    root_definition_id: &DefinitionId,
    slot_path: &str,
) -> Result<CompoundSlotOccurrenceContext, String> {
    resolve_compound_slot_occurrence_context_with_root_overrides(
        registry,
        root_definition_id,
        &OverrideMap::default(),
        slot_path,
    )
}

pub(crate) fn resolve_compound_slot_occurrence_context_with_root_overrides(
    registry: &dyn crate::plugins::modeling::definition::DefinitionLookup,
    root_definition_id: &DefinitionId,
    root_overrides: &OverrideMap,
    slot_path: &str,
) -> Result<CompoundSlotOccurrenceContext, String> {
    let mut current_definition_id = root_definition_id.clone();
    let root_resolved = registry.resolve_params_checked(root_definition_id, root_overrides)?;
    let mut current_definition = registry.effective_definition(root_definition_id)?;
    let mut current_state = evaluate_definition_state(&current_definition, &root_resolved)?;
    let mut current_overrides = root_overrides.clone();

    for segment in slot_path.split('.').filter(|segment| !segment.is_empty()) {
        let slot_id = slot_path_segment_base(segment);
        let compound = current_definition.body.compound.as_ref().ok_or_else(|| {
            format!(
                "Definition '{}' has no child slot '{}'",
                current_definition.name, slot_id
            )
        })?;
        let slot = compound
            .child_slots
            .iter()
            .find(|slot| slot.slot_id == slot_id)
            .ok_or_else(|| {
                format!(
                    "Definition '{}' has no child slot '{}'",
                    current_definition.name, slot_id
                )
            })?;

        let mut child_overrides = OverrideMap::default();
        for binding in &slot.parameter_bindings {
            let value = evaluate_expr(&binding.expr, &current_state.values, &current_state.units)?;
            child_overrides.set(binding.target_param.clone(), value);
        }

        let child_resolved =
            registry.resolve_bound_params_checked(&slot.definition_id, &child_overrides)?;
        current_definition_id = slot.definition_id.clone();
        current_definition = registry.effective_definition(&slot.definition_id)?;
        current_state = evaluate_definition_state(&current_definition, &child_resolved)?;
        current_overrides = child_overrides;
    }

    Ok(CompoundSlotOccurrenceContext {
        definition_id: current_definition_id,
        overrides: current_overrides,
    })
}

#[derive(Component)]
struct RetainedOccurrence;

/// Authored placement. Bevy Transform is presentation state and can temporarily
/// differ during a shared-plan preview; capturing history must never read it.
#[derive(Component, Debug, Clone, Copy)]
pub struct OccurrencePlacement(pub Transform);

/// Derived aggregate bounds in the occurrence frame, computed only on evaluation.
#[derive(Component, Debug, Clone)]
struct OccurrenceLocalBounds(EntityBounds);

/// Definition-derived material binding, refreshed at evaluation boundaries.
/// Snapshot capture must not clone/evaluate a potentially large Definition body.
#[derive(Component, Clone)]
struct InheritedOccurrenceMaterial(Option<MaterialAssignment>);

pub(crate) fn render_occurrence(
    world: &mut World,
    registry: &dyn crate::plugins::modeling::definition::DefinitionLookup,
    element_id: ElementId,
    identity: &OccurrenceIdentity,
    transform: Transform,
    label: Option<&str>,
) -> Result<(), String> {
    // Resolve every child before touching the live model. A late expression
    // failure must not erase a previously valid occurrence or leave half a body.
    let definition = registry.effective_definition(&identity.definition_id)?;
    let resolved = registry.resolve_params_checked(&identity.definition_id, &identity.overrides)?;
    let resolved_values = resolved_param_values(&resolved);
    let cache_key = mesh_cache_key_for_definition(&definition, &resolved_values);
    let state = evaluate_definition_state(&definition, &resolved)?;
    let root_geometry = build_geometry(&definition, &state, transform.translation)?;
    let mut parts = Vec::new();
    if let Some(compound) = &definition.body.compound {
        for slot in &compound.child_slots {
            prepare_compound_slot(
                &mut parts,
                registry,
                slot,
                &state,
                CompoundSpawnContext {
                    owner: element_id,
                    parent_translation: Vec3::ZERO,
                    parent_rotation: Quat::IDENTITY,
                    slot_path: slot.slot_id.clone(),
                    local_translation_offset: Vec3::ZERO,
                },
            )?;
        }
    }
    let mut local_bounds = root_geometry.as_ref().and_then(|g| match g {
        PreparedGeometry::Extrusion(e) => {
            let mut local = e.clone();
            local.centre = Vec3::ZERO;
            local.bounds(Quat::IDENTITY)
        }
        PreparedGeometry::Frozen(_) => prepared_geometry_bounds(g, Transform::IDENTITY),
    });
    for part in &parts {
        if let Some(bounds) = prepared_geometry_bounds(&part.geometry, part.transform) {
            local_bounds = Some(match local_bounds {
                Some(current) => EntityBounds {
                    min: current.min.min(bounds.min),
                    max: current.max.max(bounds.max),
                },
                None => bounds,
            });
        }
    }
    let root_entity = ensure_occurrence_root_entity(world, element_id, identity, transform, label);
    apply_occurrence_material_assignment(world, root_entity, &definition, identity);
    if let Some(bounds) = local_bounds {
        world
            .entity_mut(root_entity)
            .insert(OccurrenceLocalBounds(bounds));
    } else {
        world
            .entity_mut(root_entity)
            .remove::<OccurrenceLocalBounds>();
    }
    if let Some(handle) = registry.handle(&identity.definition_id) {
        world
            .entity_mut(root_entity)
            .insert(super::definition_assets::OccurrenceDefinition(handle));
    }
    world.entity_mut(root_entity).remove::<RetainedOccurrence>();
    let selected_parts: std::collections::HashSet<_> = world
        .query_filtered::<&GeneratedOccurrencePart, With<crate::plugins::selection::Selected>>()
        .iter(world)
        .filter(|part| part.owner == element_id)
        .map(|part| (part.slot_path.clone(), part.definition_id.clone()))
        .collect();
    cleanup_generated_occurrence_parts(world, element_id);

    if definition.body.compound.is_none()
        && apply_cached_occurrence_mesh(world, root_entity, &cache_key, transform)
    {
        apply_occurrence_material_assignment(world, root_entity, &definition, identity);
        if let Ok(mut entity_mut) = world.get_entity_mut(root_entity) {
            entity_mut.insert((
                RetainedOccurrence,
                identity.clone(),
                OccurrenceClassification::clean(),
                transform,
            ));
        }
        return Ok(());
    }

    if let Some(geometry) = root_geometry {
        apply_prepared_geometry(
            world,
            root_entity,
            element_id,
            geometry,
            transform,
            &cache_key,
        );
        apply_occurrence_material_assignment(world, root_entity, &definition, identity);
    } else {
        clear_occurrence_root_geometry(world, root_entity);
        world.entity_mut(root_entity).insert(transform);
        apply_occurrence_material_assignment(world, root_entity, &definition, identity);
    }

    for part in parts {
        let selected = selected_parts.contains(&(
            part.identity.slot_path.clone(),
            part.identity.definition_id.clone(),
        ));
        let definition_handle = registry.handle(&part.identity.definition_id);
        let entity_id = world
            .spawn((
                Visibility::Inherited,
                ChildOf(root_entity),
                part.transform,
                part.identity,
            ))
            .id();
        if let Some(handle) = definition_handle {
            world
                .entity_mut(entity_id)
                .insert(super::definition_assets::OccurrenceDefinition(handle));
        }
        apply_prepared_geometry(
            world,
            entity_id,
            element_id,
            part.geometry,
            part.transform,
            &part.cache_key,
        );
        let mut entity = world.entity_mut(entity_id);
        entity.insert((
            GlobalTransform::from(transform).mul_transform(part.transform),
            Visibility::Inherited,
        ));
        apply_spawned_material_assignment(&mut entity, &part.definition);
        if selected {
            entity.insert(crate::plugins::selection::Selected);
        }
    }

    if let Ok(mut entity_mut) = world.get_entity_mut(root_entity) {
        entity_mut.insert(RetainedOccurrence);
        entity_mut.insert((
            identity.clone(),
            OccurrenceClassification::clean(),
            transform,
        ));
    }

    Ok(())
}

fn slot_path_segment_base(segment: &str) -> &str {
    segment.split('[').next().unwrap_or(segment)
}

fn ensure_occurrence_root_entity(
    world: &mut World,
    element_id: ElementId,
    identity: &OccurrenceIdentity,
    transform: Transform,
    label: Option<&str>,
) -> Entity {
    if let Some(entity) = crate::plugins::commands::find_entity_by_element_id(world, element_id) {
        if let Ok(mut entity_mut) = world.get_entity_mut(entity) {
            entity_mut.insert((
                identity.clone(),
                OccurrenceClassification::clean(),
                OccurrencePlacement(transform),
                transform,
            ));
            if let Some(label) = label {
                entity_mut.insert(Name::new(label.to_string()));
            }
        }
        entity
    } else {
        let mut entity = world.spawn((
            element_id,
            identity.clone(),
            OccurrenceClassification::clean(),
            OccurrencePlacement(transform),
            Visibility::Visible,
            transform,
            GlobalTransform::default(),
        ));
        entity.insert(Name::new(label.unwrap_or("Occurrence").to_string()));
        entity.id()
    }
}

enum PreparedGeometry {
    Extrusion(ProfileExtrusion),
    Frozen(super::primitives::TriangleMesh),
}

struct PreparedOccurrencePart {
    geometry: PreparedGeometry,
    transform: Transform,
    identity: GeneratedOccurrencePart,
    cache_key: MeshCacheKey,
    definition: Definition,
}

fn prepare_compound_slot(
    parts: &mut Vec<PreparedOccurrencePart>,
    registry: &dyn crate::plugins::modeling::definition::DefinitionLookup,
    slot: &ChildSlotDef,
    parent_state: &EvaluatedDefinitionState,
    context: CompoundSpawnContext,
) -> Result<(), String> {
    match &slot.multiplicity {
        SlotMultiplicity::Single => {
            prepare_compound_slot_instance(parts, registry, slot, parent_state, context)
        }
        SlotMultiplicity::Collection { layout, count } => {
            let instances = resolve_collection_instances(slot, layout, count, parent_state)?;
            for instance in instances {
                prepare_compound_slot_instance(
                    parts,
                    registry,
                    slot,
                    parent_state,
                    CompoundSpawnContext {
                        owner: context.owner,
                        parent_translation: context.parent_translation,
                        parent_rotation: context.parent_rotation,
                        slot_path: format!("{}[{}]", context.slot_path, instance.index),
                        local_translation_offset: instance.translation,
                    },
                )?;
            }
            Ok(())
        }
    }
}

fn prepare_compound_slot_instance(
    parts: &mut Vec<PreparedOccurrencePart>,
    registry: &dyn crate::plugins::modeling::definition::DefinitionLookup,
    slot: &ChildSlotDef,
    parent_state: &EvaluatedDefinitionState,
    context: CompoundSpawnContext,
) -> Result<(), String> {
    if let Some(expr) = &slot.suppression_expr {
        if !evaluate_expr_bool(expr, &parent_state.values, &parent_state.units)? {
            return Ok(());
        }
    }

    let mut child_overrides = OverrideMap::default();
    for binding in &slot.parameter_bindings {
        let value = evaluate_expr(&binding.expr, &parent_state.values, &parent_state.units)
            .map_err(|error| {
                format!(
                    "child slot '{}' binding for '{}.{}': {error}",
                    slot.slot_id, slot.definition_id, binding.target_param
                )
            })?;
        child_overrides.set(binding.target_param.clone(), value);
    }

    let child_definition = registry.effective_definition(&slot.definition_id)?;
    let resolved = registry.resolve_bound_params_checked(&slot.definition_id, &child_overrides)?;
    let state = evaluate_definition_state(&child_definition, &resolved)?;
    let cache_key = mesh_cache_key_for_definition(&child_definition, &state.values);

    // Evaluate the slot's local rotation (if any). Expressed in the parent's
    // local frame, so we pre-multiply the parent rotation.
    let local_rotation =
        evaluate_rotation_euler_deg(slot, &parent_state.values, &parent_state.units)
            .map_err(|error| format!("child slot '{}' rotation: {error}", slot.slot_id))?
            .unwrap_or(Quat::IDENTITY);
    let composed_rotation = context.parent_rotation * local_rotation;

    // The local translation offset must be rotated by the *parent* rotation
    // (not the composed one) so collection layouts remain correct when the
    // parent is itself rotated. The slot's own translation is in parent-local
    // space, so it is also rotated by parent_rotation before being added to
    // the parent world translation.
    let local_translation = evaluate_translation(slot, &parent_state.values, &parent_state.units)
        .map_err(|error| {
        format!("child slot '{}' translation: {error}", slot.slot_id)
    })? + context.local_translation_offset;
    let world_translation =
        context.parent_translation + context.parent_rotation * local_translation;

    if let Some(geometry) = build_geometry(&child_definition, &state, world_translation)? {
        parts.push(PreparedOccurrencePart {
            geometry,
            transform: Transform::from_translation(world_translation)
                .with_rotation(composed_rotation),
            identity: GeneratedOccurrencePart {
                owner: context.owner,
                slot_path: context.slot_path.clone(),
                definition_id: slot.definition_id.clone(),
            },
            cache_key,
            definition: child_definition.clone(),
        });
    }

    if let Some(compound) = &child_definition.body.compound {
        for child_slot in &compound.child_slots {
            prepare_compound_slot(
                parts,
                registry,
                child_slot,
                &state,
                CompoundSpawnContext {
                    owner: context.owner,
                    parent_translation: world_translation,
                    parent_rotation: composed_rotation,
                    slot_path: format!("{}.{}", context.slot_path, child_slot.slot_id),
                    local_translation_offset: Vec3::ZERO,
                },
            )?;
        }
    }

    Ok(())
}

#[derive(Debug, Clone)]
struct CollectionInstance {
    index: usize,
    translation: Vec3,
}

fn resolve_collection_instances(
    slot: &ChildSlotDef,
    layout: &SlotLayout,
    count: &SlotCount,
    state: &EvaluatedDefinitionState,
) -> Result<Vec<CollectionInstance>, String> {
    let values = &state.values;
    let units = &state.units;
    let requested_count = resolve_slot_count(&slot.slot_id, count, values, units)?;
    match layout {
        SlotLayout::Linear {
            axis,
            spacing,
            origin,
        } => {
            let axis = axis_vector(axis)?;
            let spacing = evaluate_expr_f32(spacing, values, units)?;
            let origin = evaluate_transform_binding(origin, &slot.slot_id, values, units)?;
            Ok((0..requested_count)
                .map(|index| CollectionInstance {
                    index,
                    translation: origin + axis * spacing * (index as f32 + 1.0),
                })
                .collect())
        }
        SlotLayout::Grid {
            axis_u,
            count_u,
            spacing_u,
            axis_v,
            count_v,
            spacing_v,
            origin,
        } => {
            let u_count = resolve_expr_count(&slot.slot_id, "count_u", count_u, values, units)?;
            let v_count = resolve_expr_count(&slot.slot_id, "count_v", count_v, values, units)?;
            let grid_count = u_count.checked_mul(v_count).ok_or_else(|| {
                format!(
                    "Collection slot '{}' grid count overflows usize",
                    slot.slot_id
                )
            })?;
            ensure_layout_count_matches(slot, requested_count, grid_count)?;
            let axis_u = axis_vector(axis_u)?;
            let axis_v = axis_vector(axis_v)?;
            let spacing_u = evaluate_expr_f32(spacing_u, values, units)?;
            let spacing_v = evaluate_expr_f32(spacing_v, values, units)?;
            let origin = evaluate_transform_binding(origin, &slot.slot_id, values, units)?;
            let mut instances = Vec::with_capacity(grid_count);
            for v in 0..v_count {
                for u in 0..u_count {
                    let index = v * u_count + u;
                    instances.push(CollectionInstance {
                        index,
                        translation: origin
                            + axis_u * spacing_u * (u as f32 + 1.0)
                            + axis_v * spacing_v * (v as f32 + 1.0),
                    });
                }
            }
            Ok(instances)
        }
        SlotLayout::BySpacingFromHost { host_param, axis } => {
            let axis = axis_vector(axis)?;
            let spacing = values
                .get(&host_param.name)
                .and_then(Value::as_f64)
                .ok_or_else(|| {
                    format!(
                        "Collection slot '{}' host spacing parameter '{}' must resolve to a number",
                        slot.slot_id, host_param.name
                    )
                })? as f32;
            Ok((0..requested_count)
                .map(|index| CollectionInstance {
                    index,
                    translation: axis * spacing * (index as f32 + 1.0),
                })
                .collect())
        }
        SlotLayout::LitePattern { pattern } => {
            let pattern = evaluate_expr(pattern, values, units)?;
            let pattern = pattern.as_str().ok_or_else(|| {
                format!(
                    "Collection slot '{}' lite pattern must resolve to a string",
                    slot.slot_id
                )
            })?;
            let (u_count, v_count) = parse_lite_pattern_dims(&slot.slot_id, pattern)?;
            let pattern_count = u_count.checked_mul(v_count).ok_or_else(|| {
                format!(
                    "Collection slot '{}' lite pattern count overflows usize",
                    slot.slot_id
                )
            })?;
            ensure_layout_count_matches(slot, requested_count, pattern_count)?;
            let mut instances = Vec::with_capacity(pattern_count);
            for v in 0..v_count {
                for u in 0..u_count {
                    let index = v * u_count + u;
                    instances.push(CollectionInstance {
                        index,
                        translation: Vec3::new(u as f32, v as f32, 0.0),
                    });
                }
            }
            Ok(instances)
        }
    }
}

fn ensure_layout_count_matches(
    slot: &ChildSlotDef,
    requested_count: usize,
    layout_count: usize,
) -> Result<(), String> {
    if requested_count == layout_count {
        Ok(())
    } else {
        Err(format!(
            "Collection slot '{}' count ({requested_count}) must match layout count ({layout_count})",
            slot.slot_id
        ))
    }
}

fn resolve_slot_count(
    slot_id: &str,
    count: &SlotCount,
    values: &HashMap<String, Value>,
    units: &HashMap<String, crate::plugins::units::Unit>,
) -> Result<usize, String> {
    match count {
        SlotCount::Fixed(count) => usize::try_from(*count).map_err(|_| {
            format!("Collection slot '{slot_id}' fixed count does not fit this platform")
        }),
        SlotCount::DerivedFromExpr(expr) => {
            resolve_expr_count(slot_id, "count", expr, values, units)
        }
    }
}

fn resolve_expr_count(
    slot_id: &str,
    field: &str,
    expr: &BodyExpr,
    values: &HashMap<String, Value>,
    units: &HashMap<String, crate::plugins::units::Unit>,
) -> Result<usize, String> {
    let value = evaluate_expr_f64(expr, values, units)?;
    if value < 0.0 || value.fract().abs() > f64::EPSILON {
        return Err(format!(
            "Collection slot '{slot_id}' {field} must resolve to a non-negative integer"
        ));
    }
    if value > usize::MAX as f64 {
        return Err(format!(
            "Collection slot '{slot_id}' {field} is too large for this platform"
        ));
    }
    Ok(value as usize)
}

fn evaluate_transform_binding(
    binding: &TransformBinding,
    slot_id: &str,
    values: &HashMap<String, Value>,
    units: &HashMap<String, crate::plugins::units::Unit>,
) -> Result<Vec3, String> {
    let Some(translation) = &binding.translation else {
        return Ok(Vec3::ZERO);
    };
    if translation.len() != 3 {
        return Err(format!(
            "Child slot '{slot_id}' collection origin must contain exactly 3 expressions"
        ));
    }
    Ok(Vec3::new(
        evaluate_expr_f32(&translation[0], values, units)?,
        evaluate_expr_f32(&translation[1], values, units)?,
        evaluate_expr_f32(&translation[2], values, units)?,
    ))
}

fn axis_vector(axis: &AxisRef) -> Result<Vec3, String> {
    match axis.0.as_str() {
        "x" | "X" | "u" | "U" | "horizontal" => Ok(Vec3::X),
        "y" | "Y" | "v" | "V" | "vertical" => Ok(Vec3::Y),
        "z" | "Z" | "w" | "W" | "depth" => Ok(Vec3::Z),
        other => Err(format!(
            "Unknown collection slot axis '{other}'; expected x/y/z or u/v/w"
        )),
    }
}

fn parse_lite_pattern_dims(slot_id: &str, pattern: &str) -> Result<(usize, usize), String> {
    let normalized = pattern.trim().replace(['X', '*'], "x").replace('×', "x");
    let Some((u, v)) = normalized.split_once('x') else {
        return Err(format!(
            "Collection slot '{slot_id}' lite pattern '{pattern}' must use '<columns>x<rows>'"
        ));
    };
    let u = u.trim().parse::<usize>().map_err(|_| {
        format!("Collection slot '{slot_id}' lite pattern '{pattern}' has invalid column count")
    })?;
    let v = v.trim().parse::<usize>().map_err(|_| {
        format!("Collection slot '{slot_id}' lite pattern '{pattern}' has invalid row count")
    })?;
    if u == 0 || v == 0 {
        return Err(format!(
            "Collection slot '{slot_id}' lite pattern '{pattern}' must have non-zero dimensions"
        ));
    }
    Ok((u, v))
}

fn evaluate_definition_state(
    definition: &Definition,
    resolved: &HashMap<String, crate::plugins::modeling::definition::ResolvedParam>,
) -> Result<EvaluatedDefinitionState, String> {
    let mut values: HashMap<String, Value> = resolved
        .iter()
        .map(|(name, param)| (name.clone(), param.value.clone()))
        .collect();
    let mut units: HashMap<String, crate::plugins::units::Unit> = definition
        .interface
        .parameters
        .0
        .iter()
        .filter_map(|parameter| {
            parameter
                .metadata
                .unit
                .as_ref()
                .and_then(|unit| unit.unit())
                .map(|unit| (parameter.name.clone(), unit))
        })
        .collect();

    if let Some(compound) = &definition.body.compound {
        for derived in &compound.derived_parameters {
            let value = evaluate_expr(&derived.expr, &values, &units)
                .map_err(|error| format!("derived parameter '{}': {error}", derived.name))?;
            validate_value_against_param_type(
                &derived.param_type,
                &value,
                &format!("derived parameter '{}'", derived.name),
            )?;
            if let Some(unit) = derived
                .metadata
                .unit
                .as_ref()
                .and_then(|unit| unit.unit())
                .or(derived.expr.evaluated_unit(&values, &units)?)
            {
                units.insert(derived.name.clone(), unit);
            }
            values.insert(derived.name.clone(), value);
        }

        for constraint in &compound.constraints {
            let passed = evaluate_expr_bool(&constraint.expr, &values, &units)?;
            if !passed {
                let message = format!(
                    "Definition '{}' constraint '{}' failed: {}",
                    definition.name, constraint.id, constraint.message
                );
                match constraint.severity {
                    ConstraintSeverity::Error => return Err(message),
                    ConstraintSeverity::Warning => warn!("{message}"),
                }
            }
        }
    }

    Ok(EvaluatedDefinitionState { values, units })
}

fn evaluate_translation(
    slot: &ChildSlotDef,
    values: &HashMap<String, Value>,
    units: &HashMap<String, crate::plugins::units::Unit>,
) -> Result<Vec3, String> {
    let Some(translation) = &slot.transform_binding.translation else {
        return Ok(Vec3::ZERO);
    };
    if translation.len() != 3 {
        return Err(format!(
            "Child slot '{}' translation must contain exactly 3 expressions",
            slot.slot_id
        ));
    }
    if let Some(unit) = slot.transform_binding.translation_unit {
        let evaluate =
            |expr| super::polygon_evaluator::evaluate_coordinate(expr, values, units, unit);
        return Ok(Vec3::new(
            evaluate(&translation[0])?,
            evaluate(&translation[1])?,
            evaluate(&translation[2])?,
        ));
    }
    Ok(Vec3::new(
        evaluate_expr_f32(&translation[0], values, units)?,
        evaluate_expr_f32(&translation[1], values, units)?,
        evaluate_expr_f32(&translation[2], values, units)?,
    ))
}

/// Evaluate a slot's `rotation_euler_deg` binding into a `Quat`.
///
/// Returns `Ok(None)` when no rotation is specified (identity); the caller
/// is responsible for treating `None` as `Quat::IDENTITY`. Expressions are
/// evaluated in degrees and converted to radians before constructing the
/// intrinsic XYZ Euler quaternion.
fn evaluate_rotation_euler_deg(
    slot: &ChildSlotDef,
    values: &HashMap<String, Value>,
    units: &HashMap<String, crate::plugins::units::Unit>,
) -> Result<Option<Quat>, String> {
    let Some(rotation) = &slot.transform_binding.rotation_euler_deg else {
        return Ok(None);
    };
    if rotation.len() != 3 {
        return Err(format!(
            "Child slot '{}' rotation_euler_deg must contain exactly 3 expressions",
            slot.slot_id
        ));
    }
    let angle = |expr: &BodyExpr| -> Result<f32, String> {
        use crate::plugins::units::Unit;
        if !matches!(
            expr.evaluated_unit(values, units)?,
            None | Some(Unit::Deg | Unit::Dimensionless)
        ) {
            return Err("rotation_euler_deg requires degrees or untyped degree literals".into());
        }
        let value = evaluate_expr_f32(expr, values, units)?.to_radians();
        if !value.is_finite() {
            return Err("Rotation must be finite".into());
        }
        Ok(value)
    };
    let rx = angle(&rotation[0])?;
    let ry = angle(&rotation[1])?;
    let rz = angle(&rotation[2])?;
    Ok(Some(Quat::from_euler(EulerRot::XYZ, rx, ry, rz)))
}

fn evaluate_expr(
    expr: &BodyExpr,
    values: &HashMap<String, Value>,
    units: &HashMap<String, crate::plugins::units::Unit>,
) -> Result<Value, String> {
    expr.evaluate(values, units)
}

fn evaluate_expr_f64(
    expr: &BodyExpr,
    values: &HashMap<String, Value>,
    units: &HashMap<String, crate::plugins::units::Unit>,
) -> Result<f64, String> {
    evaluate_expr(expr, values, units)?
        .as_f64()
        .ok_or_else(|| "expression must evaluate to a numeric value".to_string())
}

fn evaluate_expr_f32(
    expr: &BodyExpr,
    values: &HashMap<String, Value>,
    units: &HashMap<String, crate::plugins::units::Unit>,
) -> Result<f32, String> {
    Ok(evaluate_expr_f64(expr, values, units)? as f32)
}

fn evaluate_expr_bool(
    expr: &BodyExpr,
    values: &HashMap<String, Value>,
    units: &HashMap<String, crate::plugins::units::Unit>,
) -> Result<bool, String> {
    evaluate_expr(expr, values, units)?
        .as_bool()
        .ok_or_else(|| "expression must evaluate to a boolean value".to_string())
}

fn validate_value_against_param_type(
    param_type: &ParamType,
    value: &Value,
    context: &str,
) -> Result<(), String> {
    match param_type {
        ParamType::Numeric if value.is_number() => Ok(()),
        ParamType::Boolean if value.is_boolean() => Ok(()),
        ParamType::StringVal if value.is_string() => Ok(()),
        ParamType::AxisRef if value.is_string() => Ok(()),
        ParamType::ParameterRef { .. } if value.is_string() => Ok(()),
        ParamType::Enum(variants) => {
            let Some(current) = value.as_str() else {
                return Err(format!("{context} must resolve to an enum string"));
            };
            if variants.iter().any(|variant| variant == current) {
                Ok(())
            } else {
                Err(format!(
                    "{context} must be one of [{}]",
                    variants.join(", ")
                ))
            }
        }
        ParamType::Numeric => Err(format!("{context} must resolve to a number")),
        ParamType::Boolean => Err(format!("{context} must resolve to a boolean")),
        ParamType::StringVal => Err(format!("{context} must resolve to a string")),
        ParamType::AxisRef => Err(format!(
            "{context} must resolve to a host-frame axis reference"
        )),
        ParamType::ParameterRef { side } => Err(format!(
            "{context} must resolve to a parameter reference on the {side:?} side"
        )),
    }
}

// ---------------------------------------------------------------------------
// Geometry helpers
// ---------------------------------------------------------------------------

fn build_rectangular_extrusion_from_values(
    definition: &Definition,
    values: &HashMap<String, Value>,
    centre: Vec3,
) -> Option<ProfileExtrusion> {
    let EvaluatorDecl::RectangularExtrusion(evaluator) = definition.body.evaluators.first()? else {
        return None;
    };

    let width = values.get(&evaluator.width_param)?.as_f64()? as f32;
    let depth = values.get(&evaluator.depth_param)?.as_f64()? as f32;
    let height = values.get(&evaluator.height_param)?.as_f64()? as f32;

    Some(ProfileExtrusion {
        centre,
        profile: Profile2d::rectangle(width, depth),
        height,
    })
}

fn build_extrusion(
    definition: &Definition,
    state: &EvaluatedDefinitionState,
    centre: Vec3,
) -> Result<Option<ProfileExtrusion>, String> {
    match definition.body.evaluators.first() {
        Some(EvaluatorDecl::PolygonExtrusion(evaluator)) => {
            super::polygon_evaluator::evaluate(evaluator, &state.values, &state.units, centre)
                .map(Some)
        }
        _ => Ok(build_rectangular_extrusion_from_values(
            definition,
            &state.values,
            centre,
        )),
    }
}

fn build_geometry(
    definition: &Definition,
    state: &EvaluatedDefinitionState,
    centre: Vec3,
) -> Result<Option<PreparedGeometry>, String> {
    if let Some(EvaluatorDecl::FrozenMesh(mesh)) = definition.body.evaluators.first() {
        // Library loading does not validate bodies. Preflight must also enforce
        // the snapshot contract before mutating an occurrence.
        definition.validate_with(|_| true)?;
        return super::frozen_mesh::evaluate(mesh).map(|m| Some(PreparedGeometry::Frozen(m)));
    }
    if let Some(EvaluatorDecl::DeformableMesh(mesh)) = definition.body.evaluators.first() {
        definition.validate_with(|_| true)?;
        return super::deformable_mesh::evaluate(mesh, &state.values, &state.units)
            .map(|m| Some(PreparedGeometry::Frozen(m)));
    }
    build_extrusion(definition, state, centre).map(|g| g.map(PreparedGeometry::Extrusion))
}

fn prepared_geometry_bounds(
    geometry: &PreparedGeometry,
    transform: Transform,
) -> Option<EntityBounds> {
    match geometry {
        PreparedGeometry::Extrusion(e) => e.bounds(transform.rotation),
        PreparedGeometry::Frozen(mesh) => {
            let mut min = Vec3::splat(f32::INFINITY);
            let mut max = Vec3::splat(f32::NEG_INFINITY);
            for vertex in &mesh.vertices {
                min = min.min(*vertex);
                max = max.max(*vertex);
            }
            (!mesh.vertices.is_empty()).then(|| {
                aabb_to_entity_bounds(
                    &bevy::camera::primitives::Aabb::from_min_max(min, max),
                    &GlobalTransform::from(transform),
                )
            })
        }
    }
}

fn apply_prepared_geometry(
    world: &mut World,
    entity: Entity,
    _element_id: ElementId,
    geometry: PreparedGeometry,
    transform: Transform,
    cache_key: &MeshCacheKey,
) {
    match geometry {
        PreparedGeometry::Extrusion(extrusion) => {
            if world.get::<ElementId>(entity).is_none() {
                // Keep the existing derived-slot mesh-generation/cache path.
                world.entity_mut(entity).insert((
                    extrusion,
                    ShapeRotation(transform.rotation),
                    NeedsMesh,
                    cache_key.clone(),
                ));
            } else if !apply_cached_occurrence_mesh(world, entity, cache_key, transform) {
                let mesh = extrusion.to_bevy_mesh(Quat::IDENTITY);
                let handle = world.resource_mut::<Assets<Mesh>>().add(mesh);
                if let Some(mut cache) = world.get_resource_mut::<RepresentationCache>() {
                    cache.insert(cache_key.clone(), handle.clone());
                }
                let mut local = extrusion.clone();
                local.centre = Vec3::ZERO;
                let bounds = local.bounds(Quat::IDENTITY).expect("extrusion bounds");
                world.entity_mut(entity).insert((
                    Mesh3d(handle),
                    cache_key.clone(),
                    transform,
                    GlobalTransform::from(transform),
                    Visibility::Visible,
                    bevy::camera::primitives::Aabb::from_min_max(bounds.min, bounds.max),
                ));
                if let Some(material) = world
                    .get_resource::<PrimitiveMaterial>()
                    .map(|m| m.0.clone())
                {
                    world.entity_mut(entity).insert(MeshMaterial3d(material));
                }
            }
            if world.get::<ElementId>(entity).is_some() {
                world
                    .entity_mut(entity)
                    .remove::<(ProfileExtrusion, ShapeRotation, NeedsMesh)>();
            }
        }
        PreparedGeometry::Frozen(mesh) => {
            world
                .entity_mut(entity)
                .remove::<(ProfileExtrusion, ShapeRotation, NeedsMesh)>();
            if !apply_cached_occurrence_mesh(world, entity, cache_key, transform) {
                let asset = super::mesh_generation::triangle_mesh_asset(&mesh);
                let handle = world.resource_mut::<Assets<Mesh>>().add(asset);
                if let Some(mut cache) = world.get_resource_mut::<RepresentationCache>() {
                    cache.insert(cache_key.clone(), handle.clone());
                }
                world
                    .entity_mut(entity)
                    .insert((Mesh3d(handle), cache_key.clone()));
            }
            // Immediate analytic bounds support selection before Bevy's render
            // extraction and remain valid after rotation or a cold reload.
            let (mut min, mut max) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
            for v in &mesh.vertices {
                min = min.min(*v);
                max = max.max(*v);
            }
            world.entity_mut(entity).insert((
                bevy::camera::primitives::Aabb::from_min_max(min, max),
                transform,
                GlobalTransform::from(transform),
                Visibility::Visible,
            ));
            if let Some(material) = world
                .get_resource::<PrimitiveMaterial>()
                .map(|m| m.0.clone())
            {
                world.entity_mut(entity).insert(MeshMaterial3d(material));
            }
        }
    }
}

/// Pure preflight shared by parameter edits and occurrence materialization.
/// Resolves the complete body, including late child expressions and constraints.
pub fn validate_occurrence_geometry(
    registry: &dyn crate::plugins::modeling::definition::DefinitionLookup,
    identity: &OccurrenceIdentity,
) -> Result<(), String> {
    occurrence_geometry_part_count(registry, identity).map(|_| ())
}

/// Verify that a changed geometry control affects the evaluated body in this state.
/// Compare physical output, not cache keys or declared parameter metadata.
/// This is demand-driven preflight; it does not run in the render loop.
pub fn validate_geometry_control_changes(
    registry: &dyn crate::plugins::modeling::definition::DefinitionLookup,
    before: &OccurrenceIdentity,
    after: &OccurrenceIdentity,
) -> Result<(), String> {
    let definition = registry.effective_definition(&after.definition_id)?;
    let old = registry.resolve_params_checked(&before.definition_id, &before.overrides)?;
    let new = registry.resolve_params_checked(&after.definition_id, &after.overrides)?;
    let mut final_geometry = None;
    for parameter in &definition.interface.parameters.0 {
        if !parameter.geometry_affecting
            || old.get(&parameter.name).map(|p| &p.value)
                == new.get(&parameter.name).map(|p| &p.value)
        {
            continue;
        }
        let Some(old_value) = old.get(&parameter.name) else {
            continue;
        };
        let mut without_change = after.clone();
        without_change
            .overrides
            .set(parameter.name.clone(), old_value.value.clone());
        let actual = match &final_geometry {
            Some(value) => value,
            None => final_geometry.insert((
                physical_geometry_signature(registry, after)?,
                plan_symbol_signature(registry, after),
            )),
        };
        // A control that only its plan symbol reads, such as a door's leaf
        // type or swing, is effective: the plan view draws it.
        if actual.0 == physical_geometry_signature(registry, &without_change)?
            && actual.1 == plan_symbol_signature(registry, &without_change)
        {
            return Err(format!(
                "Geometry control '{}' does not change the evaluated body in this state. Bind it to the Definition body or mark it as metadata; the edit and dependent opening changes were refused.",
                parameter.name
            ));
        }
    }
    Ok(())
}

/// The evaluated plan-symbol linework of an occurrence, if it has a symbol.
fn plan_symbol_signature(
    registry: &dyn crate::plugins::modeling::definition::DefinitionLookup,
    identity: &OccurrenceIdentity,
) -> Option<String> {
    use crate::plugins::modeling::plan_symbol::{resolve_plan_symbol_with, symbol_variables};
    let definition = registry
        .effective_definition(&identity.definition_id)
        .ok()?;
    let symbol = resolve_plan_symbol_with(|id| registry.get(id), &definition)?;
    let bounds = component_geometry_profile(registry, identity)
        .ok()
        .map(|(bounds, _)| (bounds.min, bounds.max));
    let variables = symbol_variables(registry, &symbol.id, identity, bounds);
    Some(format!(
        "{:?}",
        symbol.body.plan.as_ref()?.evaluate(&variables)
    ))
}

fn physical_geometry_signature(
    registry: &dyn crate::plugins::modeling::definition::DefinitionLookup,
    identity: &OccurrenceIdentity,
) -> Result<Vec<Value>, String> {
    let definition = registry.effective_definition(&identity.definition_id)?;
    let resolved = registry.resolve_params_checked(&identity.definition_id, &identity.overrides)?;
    let state = evaluate_definition_state(&definition, &resolved)?;
    let mut signature = Vec::new();
    let geometry_json = |geometry: &PreparedGeometry| match geometry {
        PreparedGeometry::Extrusion(value) => {
            serde_json::to_value(value).expect("serializable extrusion")
        }
        PreparedGeometry::Frozen(value) => serde_json::to_value(value).expect("serializable mesh"),
    };
    if let Some(root) = build_geometry(&definition, &state, Vec3::ZERO)? {
        signature.push(geometry_json(&root));
    }
    let mut parts = Vec::new();
    if let Some(compound) = &definition.body.compound {
        for slot in &compound.child_slots {
            prepare_compound_slot(
                &mut parts,
                registry,
                slot,
                &state,
                CompoundSpawnContext {
                    owner: ElementId(0),
                    parent_translation: Vec3::ZERO,
                    parent_rotation: Quat::IDENTITY,
                    slot_path: slot.slot_id.clone(),
                    local_translation_offset: Vec3::ZERO,
                },
            )?;
        }
    }
    for part in parts {
        signature.push(serde_json::json!({"geometry":geometry_json(&part.geometry),
            "translation":part.transform.translation.to_array(), "rotation":part.transform.rotation.to_array(),
            "scale":part.transform.scale.to_array()}));
    }
    Ok(signature)
}

/// Same pure body preflight, with a count for callers that require visible content.
pub fn occurrence_geometry_part_count(
    registry: &dyn crate::plugins::modeling::definition::DefinitionLookup,
    identity: &OccurrenceIdentity,
) -> Result<usize, String> {
    let definition = registry.effective_definition(&identity.definition_id)?;
    let resolved = registry.resolve_params_checked(&identity.definition_id, &identity.overrides)?;
    let state = evaluate_definition_state(&definition, &resolved)?;
    let root_count = usize::from(build_geometry(&definition, &state, Vec3::ZERO)?.is_some());
    let mut parts = Vec::new();
    if let Some(compound) = &definition.body.compound {
        for slot in &compound.child_slots {
            prepare_compound_slot(
                &mut parts,
                registry,
                slot,
                &state,
                CompoundSpawnContext {
                    owner: ElementId(0),
                    parent_translation: Vec3::ZERO,
                    parent_rotation: Quat::IDENTITY,
                    slot_path: slot.slot_id.clone(),
                    local_translation_offset: Vec3::ZERO,
                },
            )?;
        }
    }
    Ok(root_count + parts.len())
}

/// Demand-driven bounds from the same evaluator used for live occurrences.
/// Used to fence automatic replacement to an unchanged physical envelope.
pub(crate) fn component_geometry_profile(
    registry: &dyn crate::plugins::modeling::definition::DefinitionLookup,
    identity: &OccurrenceIdentity,
) -> Result<(EntityBounds, String), String> {
    let definition = registry.effective_definition(&identity.definition_id)?;
    let resolved = registry.resolve_params_checked(&identity.definition_id, &identity.overrides)?;
    let state = evaluate_definition_state(&definition, &resolved)?;
    let mut bounds = build_geometry(&definition, &state, Vec3::ZERO)?
        .as_ref()
        .and_then(|g| prepared_geometry_bounds(g, Transform::IDENTITY));
    let mut parts = Vec::new();
    if let Some(compound) = &definition.body.compound {
        for slot in &compound.child_slots {
            prepare_compound_slot(
                &mut parts,
                registry,
                slot,
                &state,
                CompoundSpawnContext {
                    owner: ElementId(0),
                    parent_translation: Vec3::ZERO,
                    parent_rotation: Quat::IDENTITY,
                    slot_path: slot.slot_id.clone(),
                    local_translation_offset: Vec3::ZERO,
                },
            )?;
        }
    }
    for part in parts {
        if let Some(next) = prepared_geometry_bounds(&part.geometry, part.transform) {
            bounds = Some(match bounds {
                Some(old) => EntityBounds {
                    min: old.min.min(next.min),
                    max: old.max.max(next.max),
                },
                None => next,
            });
        }
    }
    let bounds = bounds.ok_or("A replacement must contain evaluated geometry")?;
    let signature = crate::authored_entity::snapshot_fingerprint(&physical_geometry_signature(
        registry, identity,
    )?)?
    .0
    .to_hex()
    .to_string();
    Ok((bounds, signature))
}

fn mesh_cache_key_for_definition(
    definition: &Definition,
    resolved: &HashMap<String, Value>,
) -> MeshCacheKey {
    MeshCacheKey::new(
        definition.id.clone(),
        definition.definition_version,
        definition.geometry_params_hash(resolved),
        RepresentationKind::PrimaryGeometry,
    )
}

fn resolved_param_values(resolved: &HashMap<String, ResolvedParam>) -> HashMap<String, Value> {
    resolved
        .iter()
        .map(|(name, param)| (name.clone(), param.value.clone()))
        .collect()
}

fn apply_cached_occurrence_mesh(
    world: &mut World,
    entity: Entity,
    cache_key: &MeshCacheKey,
    transform: Transform,
) -> bool {
    let Some(cached_handle) = world
        .get_resource_mut::<RepresentationCache>()
        .and_then(|mut cache| cache.get(cache_key))
    else {
        return false;
    };

    let material = world
        .get_resource::<PrimitiveMaterial>()
        .map(|material| material.0.clone());
    if let Ok(mut entity_mut) = world.get_entity_mut(entity) {
        entity_mut.remove::<(ProfileExtrusion, ShapeRotation, NeedsMesh)>();
        entity_mut.insert((
            Mesh3d(cached_handle),
            Visibility::Visible,
            transform,
            GlobalTransform::from(transform),
            cache_key.clone(),
        ));
        if entity_mut
            .get::<MeshMaterial3d<StandardMaterial>>()
            .is_none()
        {
            if let Some(material) = material {
                entity_mut.insert(MeshMaterial3d(material));
            }
        }
        true
    } else {
        false
    }
}

fn clear_occurrence_root_geometry(world: &mut World, entity: Entity) {
    remove_entity_mesh_assets(world, entity);
    if let Ok(mut entity_mut) = world.get_entity_mut(entity) {
        entity_mut.remove::<(
            ProfileExtrusion,
            ShapeRotation,
            NeedsMesh,
            Mesh3d,
            MeshCacheKey,
            MeshMaterial3d<StandardMaterial>,
            bevy::camera::primitives::Aabb,
        )>();
    }
}

fn apply_occurrence_material_assignment(
    world: &mut World,
    entity: Entity,
    definition: &Definition,
    identity: &OccurrenceIdentity,
) {
    if let Ok(mut entity_mut) = world.get_entity_mut(entity) {
        entity_mut.insert(InheritedOccurrenceMaterial(definition_material_assignment(
            definition,
        )));
        let assignment =
            resolve_occurrence_material_assignment(definition, identity.material_override.as_ref());
        match assignment {
            Some(assignment) => {
                entity_mut.insert(assignment);
            }
            None => {
                entity_mut.remove::<MaterialAssignment>();
            }
        }
    }
}

fn apply_spawned_material_assignment(entity: &mut EntityWorldMut<'_>, definition: &Definition) {
    if let Some(assignment) = definition_material_assignment(definition) {
        entity.insert(assignment);
    } else {
        entity.remove::<MaterialAssignment>();
    }
}

pub(crate) fn resolve_occurrence_material_assignment(
    definition: &Definition,
    occurrence_override: Option<&MaterialAssignment>,
) -> Option<MaterialAssignment> {
    occurrence_override
        .cloned()
        .or_else(|| definition_material_assignment(definition))
}

fn definition_material_assignment(definition: &Definition) -> Option<MaterialAssignment> {
    definition
        .resolve_material_assignment(None)
        .0
        .cloned()
        .or_else(|| {
            definition
                .domain_data
                .get("architectural")
                .and_then(|architectural| architectural.get("material_assignment"))
                .and_then(material_assignment_from_value)
        })
}

fn cleanup_generated_occurrence_parts(world: &mut World, owner: ElementId) {
    let entities: Vec<Entity> = {
        let mut query = world.query::<(Entity, &GeneratedOccurrencePart)>();
        query
            .iter(world)
            .filter_map(|(entity, generated)| (generated.owner == owner).then_some(entity))
            .collect()
    };

    for entity in entities {
        if world.get_entity(entity).is_ok() {
            despawn_generated_entity(world, entity);
        }
    }
}

fn despawn_generated_entity(world: &mut World, entity: Entity) {
    remove_entity_mesh_assets(world, entity);
    let _ = world.despawn(entity);
}

fn remove_entity_mesh_assets(world: &mut World, entity: Entity) {
    if world.get::<MeshCacheKey>(entity).is_some() {
        return;
    }
    let mesh_asset_id = world.get::<Mesh3d>(entity).map(|mesh| mesh.id());
    if let Some(mesh_asset_id) = mesh_asset_id {
        world.resource_mut::<Assets<Mesh>>().remove(mesh_asset_id);
    }
}

#[cfg(test)]
mod pp_098_dirty_taxonomy_tests {
    use super::*;
    use crate::plugins::modeling::definition::{
        DefinitionKind, DefinitionVisibility, Interface, OverridePolicy, ParameterDef,
        ParameterMetadata, ParameterSchema,
    };
    use serde_json::json;

    fn parameter(name: &str, geometry_affecting: bool) -> ParameterDef {
        ParameterDef {
            name: name.to_string(),
            param_type: ParamType::StringVal,
            default_value: json!("default"),
            override_policy: OverridePolicy::Overridable,
            geometry_affecting,
            metadata: ParameterMetadata::default(),
        }
    }

    fn registry_with_definition() -> (DefinitionSnapshot, DefinitionId) {
        let definition_id = DefinitionId("dirty.test".to_string());
        let definition = Definition {
            semantic_references: Default::default(),
            id: definition_id.clone(),
            base_definition_id: None,
            name: "Dirty Test".to_string(),
            definition_kind: DefinitionKind::Solid,
            definition_version: 1,
            interface: Interface {
                refinement: None,
                parameters: ParameterSchema(vec![
                    parameter("width", true),
                    parameter("finish_color", false),
                ]),
                void_declaration: None,
                host_capabilities: Vec::new(),
                hosted_requirements: Vec::new(),
                external_context_requirements: Vec::new(),
            },
            body: crate::plugins::modeling::definition::DefinitionBody::default(),
            material_assignment: None,
            visibility: DefinitionVisibility::PublicRoot,
            domain_data: Value::Null,
        };
        let mut registry = DefinitionSnapshot::default();
        registry.insert(definition);
        (registry, definition_id)
    }

    fn snapshot_with_override(
        element_id: ElementId,
        definition_id: DefinitionId,
        name: &str,
        value: Value,
    ) -> OccurrenceSnapshot {
        let mut identity = OccurrenceIdentity::new(definition_id, 1);
        identity.overrides.set(name, value);
        OccurrenceSnapshot::new(element_id, identity, "Occurrence")
    }

    #[test]
    fn occurrence_classification_default_marks_all_channels_dirty() {
        let classification = OccurrenceClassification::default();

        assert!(classification.mesh_dirty);
        assert!(classification.material_dirty);
        assert!(classification.transform_dirty);
    }

    #[test]
    fn occurrence_classification_clean_marks_all_channels_clean() {
        let classification = OccurrenceClassification::clean();

        assert!(!classification.mesh_dirty);
        assert!(!classification.material_dirty);
        assert!(!classification.transform_dirty);
    }

    #[test]
    fn occurrence_classification_channels_can_be_marked_independently() {
        let mut classification = OccurrenceClassification::clean();

        classification.mark_material_dirty();
        assert!(!classification.mesh_dirty);
        assert!(classification.material_dirty);
        assert!(!classification.transform_dirty);

        classification.mark_transform_dirty();
        assert!(!classification.mesh_dirty);
        assert!(classification.material_dirty);
        assert!(classification.transform_dirty);

        classification.mark_mesh_dirty();
        assert!(classification.mesh_dirty);
        assert!(classification.material_dirty);
        assert!(classification.transform_dirty);

        classification.clear_all();
        assert_eq!(
            (
                classification.mesh_dirty,
                classification.material_dirty,
                classification.transform_dirty
            ),
            (false, false, false)
        );
    }

    #[test]
    fn non_geometry_override_change_marks_material_not_mesh_dirty() {
        let (registry, definition_id) = registry_with_definition();
        let element_id = ElementId(1);
        let previous = snapshot_with_override(
            element_id,
            definition_id.clone(),
            "finish_color",
            json!("white"),
        );
        let next =
            snapshot_with_override(element_id, definition_id, "finish_color", json!("black"));

        let dirty = classify_occurrence_snapshot_change(&registry, &next, &previous);

        assert!(!dirty.mesh_dirty);
        assert!(dirty.material_dirty);
        assert!(!dirty.transform_dirty);
    }

    #[test]
    fn geometry_override_change_marks_mesh_dirty() {
        let (registry, definition_id) = registry_with_definition();
        let element_id = ElementId(2);
        let previous =
            snapshot_with_override(element_id, definition_id.clone(), "width", json!(1.0));
        let next = snapshot_with_override(element_id, definition_id, "width", json!(2.0));

        let dirty = classify_occurrence_snapshot_change(&registry, &next, &previous);

        assert!(dirty.mesh_dirty);
        assert!(!dirty.material_dirty);
        assert!(!dirty.transform_dirty);
    }
}

#[cfg(test)]
mod pp_098_representation_cache_tests {
    use super::*;

    fn key(id: &str, version: DefinitionVersion, hash: &str) -> MeshCacheKey {
        MeshCacheKey::new(
            DefinitionId(id.to_string()),
            version,
            GeometryParamsHash(hash.to_string()),
            RepresentationKind::PrimaryGeometry,
        )
    }

    #[test]
    fn representation_cache_default_capacity_is_1024() {
        let cache = RepresentationCache::default();
        assert_eq!(cache.capacity(), DEFAULT_REPRESENTATION_CACHE_CAPACITY);
        assert!(cache.is_empty());
    }

    #[test]
    fn representation_cache_hit_returns_same_native_asset_handle() {
        let mut cache = RepresentationCache::with_capacity(4);
        let key = key("window", 1, "blake3:a");
        let inserted = cache.insert(key.clone(), Handle::<Mesh>::default());
        let hit = cache.get(&key).expect("cache hit");

        assert_eq!(inserted.id(), hit.id());
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn representation_cache_evicts_least_recently_used_entry() {
        let mut cache = RepresentationCache::with_capacity(2);
        let a = key("window", 1, "blake3:a");
        let b = key("window", 1, "blake3:b");
        let c = key("window", 1, "blake3:c");

        cache.insert(a.clone(), Handle::<Mesh>::default());
        cache.insert(b.clone(), Handle::<Mesh>::default());
        assert!(cache.get(&a).is_some(), "hit should refresh recency");
        cache.insert(c.clone(), Handle::<Mesh>::default());

        assert!(cache.contains_key(&a));
        assert!(!cache.contains_key(&b));
        assert!(cache.contains_key(&c));
    }

    #[test]
    fn cache_eviction_preserves_live_mesh_and_collects_after_despawn() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>();
        let handle = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Cuboid::default()));
        let asset_id = handle.id();
        let entity = app.world_mut().spawn(Mesh3d(handle.clone())).id();
        let mut cache = RepresentationCache::with_capacity(1);
        cache.insert(key("first", 1, "a"), handle);
        cache.insert(key("second", 1, "b"), Handle::<Mesh>::default());
        for _ in 0..3 {
            app.update();
        }
        assert!(app.world().resource::<Assets<Mesh>>().contains(asset_id));
        app.world_mut().despawn(entity);
        for _ in 0..3 {
            app.update();
        }
        assert!(!app.world().resource::<Assets<Mesh>>().contains(asset_id));
    }

    #[test]
    fn representation_cache_invalidates_definition_entries() {
        let mut cache = RepresentationCache::with_capacity(4);
        let window_a = key("window", 1, "blake3:a");
        let window_b = key("window", 2, "blake3:b");
        let door = key("door", 1, "blake3:c");
        cache.insert(window_a.clone(), Handle::<Mesh>::default());
        cache.insert(window_b.clone(), Handle::<Mesh>::default());
        cache.insert(door.clone(), Handle::<Mesh>::default());

        let removed = cache.invalidate_definition(&DefinitionId("window".to_string()));

        assert_eq!(removed, 2);
        assert!(!cache.contains_key(&window_a));
        assert!(!cache.contains_key(&window_b));
        assert!(cache.contains_key(&door));
    }

    #[test]
    fn representation_cache_can_invalidate_one_definition_version() {
        let mut cache = RepresentationCache::with_capacity(4);
        let old = key("window", 1, "blake3:a");
        let current = key("window", 2, "blake3:b");
        cache.insert(old.clone(), Handle::<Mesh>::default());
        cache.insert(current.clone(), Handle::<Mesh>::default());

        let removed = cache.invalidate_definition_version(&DefinitionId("window".to_string()), 1);

        assert_eq!(removed, 1);
        assert!(!cache.contains_key(&old));
        assert!(cache.contains_key(&current));
    }

    #[test]
    fn changed_definition_propagation_invalidates_matching_cache_entries() {
        let mut app = App::new();
        app.init_resource::<ChangedDefinitions>()
            .init_resource::<RepresentationCache>()
            .add_systems(Update, propagate_definition_changes_with_commands);

        let window_key = key("window", 1, "blake3:a");
        let window_next_key = key("window", 2, "blake3:b");
        let door_key = key("door", 1, "blake3:c");
        {
            let mut cache = app.world_mut().resource_mut::<RepresentationCache>();
            cache.insert(window_key.clone(), Handle::<Mesh>::default());
            cache.insert(window_next_key.clone(), Handle::<Mesh>::default());
            cache.insert(door_key.clone(), Handle::<Mesh>::default());
        }

        let entity = app
            .world_mut()
            .spawn((
                OccurrenceIdentity::new(DefinitionId("window".to_string()), 1),
                OccurrenceClassification::clean(),
            ))
            .id();
        app.world_mut()
            .resource_mut::<ChangedDefinitions>()
            .mark_changed(DefinitionId("window".to_string()));

        app.update();

        let cache = app.world().resource::<RepresentationCache>();
        assert!(!cache.contains_key(&window_key));
        assert!(!cache.contains_key(&window_next_key));
        assert!(cache.contains_key(&door_key));
        assert!(app.world().entity(entity).contains::<NeedsEval>());
    }
}

#[cfg(test)]
mod pp_098_occurrence_cache_tests {
    use super::*;
    use bevy::{asset::RenderAssetUsages, mesh::PrimitiveTopology};
    use serde_json::json;

    use crate::plugins::modeling::definition::{
        CompoundDefinition, DefinitionBody, DefinitionKind, ExprNode, Interface, OverridePolicy,
        ParameterBinding, ParameterDef, ParameterMetadata, ParameterSchema,
        RectangularExtrusionEvaluator,
    };
    use crate::plugins::modeling::mesh_generation::{spawn_primitive_meshes, PlaneMaterial};

    fn numeric_parameter(name: &str, default_value: f64) -> ParameterDef {
        ParameterDef {
            name: name.to_string(),
            param_type: ParamType::Numeric,
            default_value: json!(default_value),
            override_policy: OverridePolicy::Overridable,
            geometry_affecting: true,
            metadata: ParameterMetadata::default(),
        }
    }

    fn string_parameter(name: &str, default_value: &str, geometry_affecting: bool) -> ParameterDef {
        ParameterDef {
            name: name.to_string(),
            param_type: ParamType::StringVal,
            default_value: json!(default_value),
            override_policy: OverridePolicy::Overridable,
            geometry_affecting,
            metadata: ParameterMetadata::default(),
        }
    }

    fn rectangular_definition() -> Definition {
        Definition {
            semantic_references: Default::default(),
            visibility: crate::plugins::modeling::definition::DefinitionVisibility::PublicRoot,
            id: DefinitionId("cached.window".to_string()),
            base_definition_id: None,
            name: "Cached Window".to_string(),
            definition_kind: DefinitionKind::Solid,
            definition_version: 1,
            interface: Interface {
                refinement: None,
                parameters: ParameterSchema(vec![
                    numeric_parameter("width", 2.0),
                    numeric_parameter("depth", 0.25),
                    numeric_parameter("height", 1.5),
                    string_parameter("finish_color", "white", false),
                ]),
                void_declaration: None,
                host_capabilities: Vec::new(),
                hosted_requirements: Vec::new(),
                external_context_requirements: Vec::new(),
            },
            body: DefinitionBody::new(
                vec![EvaluatorDecl::RectangularExtrusion(
                    RectangularExtrusionEvaluator {
                        width_param: "width".to_string(),
                        depth_param: "depth".to_string(),
                        height_param: "height".to_string(),
                    },
                )],
                Vec::new(),
                None,
            ),
            material_assignment: None,
            domain_data: Value::Null,
        }
    }

    fn rectangular_definition_with_version(version: DefinitionVersion) -> Definition {
        let mut definition = rectangular_definition();
        definition.definition_version = version;
        definition
    }

    fn malformed_rectangular_evaluator_definition() -> Definition {
        let mut definition = rectangular_definition();
        let Some(EvaluatorDecl::RectangularExtrusion(evaluator)) =
            definition.body.evaluators.first_mut()
        else {
            panic!("expected rectangular evaluator");
        };
        evaluator.width_param = "missing_width".to_string();
        definition
    }

    fn compound_definition(child_definition_id: DefinitionId) -> Definition {
        Definition {
            semantic_references: Default::default(),
            visibility: crate::plugins::modeling::definition::DefinitionVisibility::PublicRoot,
            id: DefinitionId("cached.body.compound".to_string()),
            base_definition_id: None,
            name: "Cached Compound".to_string(),
            definition_kind: DefinitionKind::Solid,
            definition_version: 1,
            interface: Interface {
                refinement: None,
                parameters: ParameterSchema(vec![numeric_parameter("left_width", 2.0)]),
                void_declaration: None,
                host_capabilities: Vec::new(),
                hosted_requirements: Vec::new(),
                external_context_requirements: Vec::new(),
            },
            body: DefinitionBody::new(
                Vec::new(),
                Vec::new(),
                Some(CompoundDefinition {
                    child_slots: vec![
                        ChildSlotDef {
                            slot_id: "left".to_string(),
                            role: "lite".to_string(),
                            definition_id: child_definition_id.clone(),
                            parameter_bindings: vec![ParameterBinding {
                                target_param: "width".to_string(),
                                expr: ExprNode::ParamRef {
                                    path: "left_width".to_string(),
                                }
                                .into(),
                            }],
                            transform_binding: TransformBinding::default(),
                            suppression_expr: None,
                            multiplicity: SlotMultiplicity::Single,
                        },
                        ChildSlotDef {
                            slot_id: "right".to_string(),
                            role: "lite".to_string(),
                            definition_id: child_definition_id,
                            parameter_bindings: vec![ParameterBinding {
                                target_param: "width".to_string(),
                                expr: ExprNode::Literal { value: json!(1.25) }.into(),
                            }],
                            transform_binding: TransformBinding::default(),
                            suppression_expr: None,
                            multiplicity: SlotMultiplicity::Single,
                        },
                    ],
                    ..Default::default()
                }),
            ),
            material_assignment: None,
            domain_data: Value::Null,
        }
    }

    #[test]
    fn slot_occurrence_context_uses_parent_bindings_for_child_overrides() {
        let mut child = rectangular_definition();
        for parameter in &mut child.interface.parameters.0 {
            if parameter.name == "width" {
                parameter.override_policy = OverridePolicy::Locked;
            }
        }
        let compound = compound_definition(child.id.clone());
        let mut registry = DefinitionSnapshot::default();
        registry.insert(child);
        registry.insert(compound.clone());

        let context = resolve_compound_slot_occurrence_context(&registry, &compound.id, "left")
            .expect("slot context should resolve");

        assert_eq!(context.definition_id.as_str(), "cached.window");
        assert_eq!(context.overrides.get("width"), Some(&json!(2.0)));
        registry
            .validate_bound_overrides(&context.definition_id, &context.overrides)
            .expect("bound slot overrides may drive locked parameters");
    }

    #[test]
    fn slot_occurrence_context_can_use_root_occurrence_overrides() {
        let child = rectangular_definition();
        let compound = compound_definition(child.id.clone());
        let mut registry = DefinitionSnapshot::default();
        registry.insert(child);
        registry.insert(compound.clone());

        let mut root_overrides = OverrideMap::default();
        root_overrides.set("left_width", json!(3.5));

        let context = resolve_compound_slot_occurrence_context_with_root_overrides(
            &registry,
            &compound.id,
            &root_overrides,
            "left",
        )
        .expect("slot context should resolve using root overrides");

        assert_eq!(context.definition_id.as_str(), "cached.window");
        assert_eq!(context.overrides.get("width"), Some(&json!(3.5)));
    }

    fn world_with_cache() -> World {
        let mut world = World::new();
        world.insert_resource(Assets::<Mesh>::default());
        world.insert_resource(RepresentationCache::default());
        world.insert_resource(PrimitiveMaterial(Handle::default()));
        world
    }

    fn generated_part_entity(world: &mut World, owner: ElementId, slot_path: &str) -> Entity {
        let mut query = world.query::<(Entity, &GeneratedOccurrencePart)>();
        query
            .iter(world)
            .find_map(|(entity, part)| {
                (part.owner == owner && part.slot_path == slot_path).then_some(entity)
            })
            .expect("generated occurrence part")
    }

    fn mesh_id_for_element(world: &mut World, element_id: ElementId) -> AssetId<Mesh> {
        let entity = crate::plugins::commands::find_entity_by_element_id(world, element_id)
            .expect("occurrence entity");
        world.entity(entity).get::<Mesh3d>().expect("mesh").id()
    }

    fn needs_mesh_count(world: &mut World) -> usize {
        let mut query = world.query_filtered::<Entity, With<NeedsMesh>>();
        query.iter(world).count()
    }

    #[test]
    fn regenerated_occurrence_preserves_selected_slot_without_authored_part_ids() {
        use crate::plugins::selection::Selected;
        let leaf = rectangular_definition();
        let compound = compound_definition(leaf.id.clone());
        let mut registry = DefinitionSnapshot::default();
        registry.insert(leaf);
        registry.insert(compound.clone());
        let identity = OccurrenceIdentity::new(compound.id.clone(), compound.definition_version);
        let mut world = world_with_cache();
        render_occurrence(
            &mut world,
            &registry,
            ElementId(10),
            &identity,
            Transform::IDENTITY,
            None,
        )
        .unwrap();
        let old = generated_part_entity(&mut world, ElementId(10), "left");
        world.entity_mut(old).insert(Selected);
        render_occurrence(
            &mut world,
            &registry,
            ElementId(10),
            &identity,
            Transform::from_xyz(1.0, 0.0, 0.0),
            None,
        )
        .unwrap();
        let new = generated_part_entity(&mut world, ElementId(10), "left");
        assert_ne!(old, new);
        assert!(world.get::<Selected>(new).is_some());
        assert!(world.get::<ElementId>(new).is_none());
        assert_eq!(
            world
                .query_filtered::<Entity, With<Selected>>()
                .iter(&world)
                .count(),
            1
        );
    }

    #[test]
    fn render_occurrence_attaches_cached_mesh_without_profile_extrusion() {
        let definition = rectangular_definition();
        let mut registry = DefinitionSnapshot::default();
        registry.insert(definition.clone());
        let identity =
            OccurrenceIdentity::new(definition.id.clone(), definition.definition_version);
        let resolved = registry
            .resolve_params_checked(&definition.id, &identity.overrides)
            .expect("resolved params");
        let state = evaluate_definition_state(&definition, &resolved).expect("state");
        let cache_key = mesh_cache_key_for_definition(&definition, &state.values);

        let mut world = world_with_cache();
        let cached_handle = world.resource_mut::<Assets<Mesh>>().add(Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        ));
        world
            .resource_mut::<RepresentationCache>()
            .insert(cache_key.clone(), cached_handle.clone());

        render_occurrence(
            &mut world,
            &registry,
            ElementId(1),
            &identity,
            Transform::from_translation(Vec3::new(3.0, 0.0, 2.0)),
            Some("cached"),
        )
        .expect("render occurrence");

        let entity = crate::plugins::commands::find_entity_by_element_id(&mut world, ElementId(1))
            .expect("occurrence entity");
        let entity_ref = world.entity(entity);
        assert_eq!(
            entity_ref.get::<Mesh3d>().expect("mesh").id(),
            cached_handle.id()
        );
        assert!(entity_ref.get::<MeshCacheKey>().is_some());
        assert!(entity_ref
            .get::<MeshMaterial3d<StandardMaterial>>()
            .is_some());
        assert!(entity_ref.get::<ProfileExtrusion>().is_none());
        assert!(entity_ref.get::<NeedsMesh>().is_none());
    }

    #[test]
    fn render_occurrence_materializes_cache_miss_as_shared_native_asset() {
        let definition = rectangular_definition();
        let mut registry = DefinitionSnapshot::default();
        registry.insert(definition.clone());
        let identity =
            OccurrenceIdentity::new(definition.id.clone(), definition.definition_version);
        let resolved = registry
            .resolve_params_checked(&definition.id, &identity.overrides)
            .expect("resolved params");
        let state = evaluate_definition_state(&definition, &resolved).expect("state");
        let cache_key = mesh_cache_key_for_definition(&definition, &state.values);
        let mut world = world_with_cache();

        render_occurrence(
            &mut world,
            &registry,
            ElementId(2),
            &identity,
            Transform::from_translation(Vec3::new(1.0, 0.0, 1.0)),
            Some("miss"),
        )
        .expect("render occurrence");

        let entity = crate::plugins::commands::find_entity_by_element_id(&mut world, ElementId(2))
            .expect("occurrence entity");
        let entity_ref = world.entity(entity);
        assert_eq!(entity_ref.get::<MeshCacheKey>(), Some(&cache_key));
        assert!(entity_ref.get::<ProfileExtrusion>().is_none());
        assert!(entity_ref.get::<NeedsMesh>().is_none());
        assert!(entity_ref.get::<Mesh3d>().is_some());
        assert_eq!(world.resource::<Assets<Mesh>>().len(), 1);
    }

    #[test]
    fn render_occurrence_cache_hit_short_circuits_rectangular_evaluator() {
        let definition = malformed_rectangular_evaluator_definition();
        let mut registry = DefinitionSnapshot::default();
        registry.insert(definition.clone());
        let identity =
            OccurrenceIdentity::new(definition.id.clone(), definition.definition_version);
        let resolved = registry
            .resolve_params_checked(&definition.id, &identity.overrides)
            .expect("resolved params");
        let resolved_values = resolved_param_values(&resolved);
        let cache_key = mesh_cache_key_for_definition(&definition, &resolved_values);

        let mut world = world_with_cache();
        let cached_handle = world.resource_mut::<Assets<Mesh>>().add(Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        ));
        world
            .resource_mut::<RepresentationCache>()
            .insert(cache_key, cached_handle.clone());

        render_occurrence(
            &mut world,
            &registry,
            ElementId(3),
            &identity,
            Transform::from_translation(Vec3::new(3.0, 0.0, 2.0)),
            Some("cached"),
        )
        .expect("cache hit render should not need rectangular evaluator params");

        let entity = crate::plugins::commands::find_entity_by_element_id(&mut world, ElementId(3))
            .expect("occurrence entity");
        let entity_ref = world.entity(entity);
        assert_eq!(
            entity_ref.get::<Mesh3d>().expect("mesh").id(),
            cached_handle.id()
        );
        assert!(entity_ref.get::<ProfileExtrusion>().is_none());
        assert!(entity_ref.get::<NeedsMesh>().is_none());
    }

    #[test]
    fn identical_occurrences_share_one_cached_mesh_handle() {
        let definition = rectangular_definition();
        let mut registry = DefinitionSnapshot::default();
        registry.insert(definition.clone());
        let identity =
            OccurrenceIdentity::new(definition.id.clone(), definition.definition_version);
        let resolved = registry
            .resolve_params_checked(&definition.id, &identity.overrides)
            .expect("resolved params");
        let resolved_values = resolved_param_values(&resolved);
        let cache_key = mesh_cache_key_for_definition(&definition, &resolved_values);

        let mut world = world_with_cache();
        let cached_handle = world.resource_mut::<Assets<Mesh>>().add(Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        ));
        world
            .resource_mut::<RepresentationCache>()
            .insert(cache_key, cached_handle.clone());

        for index in 0..12 {
            render_occurrence(
                &mut world,
                &registry,
                ElementId(100 + index),
                &identity,
                Transform::from_translation(Vec3::new(index as f32, 0.0, 0.0)),
                Some("cached"),
            )
            .expect("render occurrence");
        }

        assert_eq!(world.resource::<RepresentationCache>().len(), 1);
        for index in 0..12 {
            let entity = crate::plugins::commands::find_entity_by_element_id(
                &mut world,
                ElementId(100 + index),
            )
            .expect("occurrence entity");
            assert_eq!(
                world.entity(entity).get::<Mesh3d>().expect("mesh").id(),
                cached_handle.id()
            );
        }
        // Deletion/undo of one owner must leave the other eleven renderable.
        OccurrenceSnapshot::new(ElementId(100), identity.clone(), "cached").remove_from(&mut world);
        assert!(world
            .resource::<Assets<Mesh>>()
            .contains(cached_handle.id()));
        world.replace_definitions(registry);
        OccurrenceSnapshot::new(ElementId(100), identity, "cached").apply_to(&mut world);
        assert!(world
            .resource::<Assets<Mesh>>()
            .contains(cached_handle.id()));
        assert_eq!(world.resource::<RepresentationCache>().len(), 1);
    }

    #[test]
    fn occurrence_material_assignment_survives_capture_reload_and_cached_transform() {
        let inherited = MaterialAssignment::new("family_default");
        let assignment = material_assignment_from_value(&json!({
            "type": "single", "spec": "material_spec.v1/test-grade",
            "render": "material_def.v1/selected_finish"
        }))
        .unwrap();
        let mut definition = rectangular_definition();
        definition.material_assignment = Some(inherited.clone());
        let mut registry = DefinitionSnapshot::default();
        registry.insert(definition.clone());
        let identity = OccurrenceIdentity::new(definition.id.clone(), 1);
        let snapshot = OccurrenceSnapshot::new(ElementId(701), identity, "assigned");
        let mut world = world_with_cache();
        world.replace_definitions(registry.clone());
        snapshot.apply_to(&mut world);
        let entity =
            crate::plugins::commands::find_entity_by_element_id(&mut world, ElementId(701))
                .unwrap();
        crate::plugins::materials::set_authored_material_assignment(
            &mut world,
            entity,
            Some(assignment.clone()),
        );
        let factory = OccurrenceFactory;
        let captured = factory
            .capture_snapshot(&world.entity(entity), &world)
            .unwrap();
        assert_eq!(captured.material_assignment(), Some(assignment.clone()));
        let json = captured.to_json();
        assert!(json["identity"]["material_override"].is_object());
        let loaded = factory.from_persisted_json(&json).unwrap();
        let mut reopened = world_with_cache();
        reopened.replace_definitions(registry);
        loaded.apply_to(&mut reopened);
        let entity =
            crate::plugins::commands::find_entity_by_element_id(&mut reopened, ElementId(701))
                .unwrap();
        assert_eq!(
            reopened.get::<MaterialAssignment>(entity),
            Some(&assignment)
        );
        // Native transforms consume the same snapshot and retain the grade/render binding.
        let moved = loaded.translate_by(Vec3::new(1., 2., 3.));
        moved.apply_with_previous(&mut reopened, Some(&loaded));
        assert_eq!(
            reopened.get::<MaterialAssignment>(entity),
            Some(&assignment)
        );
        let changed = moved
            .set_material_assignment(Some(inherited.clone()))
            .unwrap();
        changed.apply_with_previous(&mut reopened, Some(&moved));
        assert_eq!(reopened.get::<MaterialAssignment>(entity), Some(&inherited));
        // Undo/redo snapshot application restores authored material, without changing design geometry.
        moved.apply_with_previous(&mut reopened, Some(&changed));
        assert_eq!(
            reopened.get::<MaterialAssignment>(entity),
            Some(&assignment)
        );
        changed.apply_with_previous(&mut reopened, Some(&moved));
        assert_eq!(reopened.get::<MaterialAssignment>(entity), Some(&inherited));
    }

    #[test]
    fn occurrence_material_capture_preserves_inheritance_and_legacy_component_edits() {
        let mut definition = rectangular_definition();
        let inherited = MaterialAssignment::new("default");
        let selected = MaterialAssignment::new("selected");
        definition.material_assignment = Some(inherited.clone());
        let mut registry = DefinitionSnapshot::default();
        registry.insert(definition.clone());
        let mut world = world_with_cache();
        world.replace_definitions(registry);
        OccurrenceSnapshot::new(
            ElementId(702),
            OccurrenceIdentity::new(definition.id.clone(), 1),
            "inherit",
        )
        .apply_to(&mut world);
        let entity =
            crate::plugins::commands::find_entity_by_element_id(&mut world, ElementId(702))
                .unwrap();
        let factory = OccurrenceFactory;
        let capture = |world: &World| {
            factory
                .capture_snapshot(&world.entity(entity), world)
                .unwrap()
        };
        assert!(capture(&world).to_json()["identity"]
            .get("material_override")
            .is_none());
        // Compatibility with existing plugin paths that wrote only the live component.
        world.entity_mut(entity).insert(selected.clone());
        let captured = capture(&world);
        assert_eq!(captured.material_assignment(), Some(selected.clone()));
        let loaded = factory.from_persisted_json(&captured.to_json()).unwrap();
        loaded.apply_to(&mut world);
        assert_eq!(world.get::<MaterialAssignment>(entity), Some(&selected));
        crate::plugins::materials::set_authored_material_assignment(&mut world, entity, None);
        assert_eq!(world.get::<MaterialAssignment>(entity), Some(&inherited));
        assert!(capture(&world).to_json()["identity"]
            .get("material_override")
            .is_none());
        // Old documents without the override remain readable and inherit their family.
        let old = factory
            .from_persisted_json(&capture(&world).to_json())
            .unwrap();
        old.apply_to(&mut world);
        assert_eq!(world.get::<MaterialAssignment>(entity), Some(&inherited));
    }

    #[test]
    fn occurrence_material_only_snapshot_change_keeps_cached_mesh_handle() {
        let definition = rectangular_definition();
        let mut registry = DefinitionSnapshot::default();
        registry.insert(definition.clone());
        let identity = OccurrenceIdentity::new(definition.id.clone(), 1);
        let params = registry
            .resolve_params_checked(&definition.id, &identity.overrides)
            .unwrap();
        let key = mesh_cache_key_for_definition(&definition, &resolved_param_values(&params));
        let mut world = world_with_cache();
        world.replace_definitions(registry);
        let mesh = world.resource_mut::<Assets<Mesh>>().add(Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        ));
        world
            .resource_mut::<RepresentationCache>()
            .insert(key, mesh.clone());
        let previous = OccurrenceSnapshot::new(ElementId(703), identity, "cached");
        previous.apply_to(&mut world);
        let assignment = MaterialAssignment::new("new_finish");
        let next = previous
            .set_property_json(
                "material_assignment",
                &serde_json::to_value(&assignment).unwrap(),
            )
            .unwrap();
        next.0.apply_with_previous(&mut world, Some(&previous));
        let entity =
            crate::plugins::commands::find_entity_by_element_id(&mut world, ElementId(703))
                .unwrap();
        assert_eq!(world.get::<Mesh3d>(entity).unwrap().id(), mesh.id());
        assert_eq!(world.get::<MaterialAssignment>(entity), Some(&assignment));
        assert_eq!(world.resource::<RepresentationCache>().len(), 1);
    }

    #[test]
    fn material_only_override_preserves_cached_mesh_handle() {
        let definition = rectangular_definition();
        let mut registry = DefinitionSnapshot::default();
        registry.insert(definition.clone());
        let identity =
            OccurrenceIdentity::new(definition.id.clone(), definition.definition_version);
        let resolved = registry
            .resolve_params_checked(&definition.id, &identity.overrides)
            .expect("resolved params");
        let resolved_values = resolved_param_values(&resolved);
        let cache_key = mesh_cache_key_for_definition(&definition, &resolved_values);

        let mut world = world_with_cache();
        world.replace_definitions(registry.clone());
        let cached_handle = world.resource_mut::<Assets<Mesh>>().add(Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        ));
        world
            .resource_mut::<RepresentationCache>()
            .insert(cache_key, cached_handle.clone());

        render_occurrence(
            &mut world,
            &registry,
            ElementId(200),
            &identity,
            Transform::from_translation(Vec3::new(3.0, 0.0, 2.0)),
            Some("cached"),
        )
        .expect("render occurrence");

        let previous = OccurrenceSnapshot::new(ElementId(200), identity.clone(), "cached");
        let mut next_identity = identity;
        next_identity.overrides.set("finish_color", json!("black"));
        let next = OccurrenceSnapshot::new(ElementId(200), next_identity, "cached");
        next.apply_with_previous(&mut world, Some(&previous));

        let entity =
            crate::plugins::commands::find_entity_by_element_id(&mut world, ElementId(200))
                .expect("occurrence entity");
        let entity_ref = world.entity(entity);
        assert_eq!(
            entity_ref.get::<Mesh3d>().expect("mesh").id(),
            cached_handle.id()
        );
        assert!(entity_ref.get::<NeedsMesh>().is_none());
        let classification = entity_ref
            .get::<OccurrenceClassification>()
            .expect("classification");
        assert!(!classification.mesh_dirty);
        assert!(classification.material_dirty);
    }

    #[test]
    fn geometry_override_regenerates_only_changed_occurrence_cache_entry() {
        let definition = rectangular_definition();
        let mut registry = DefinitionSnapshot::default();
        registry.insert(definition.clone());
        let identity =
            OccurrenceIdentity::new(definition.id.clone(), definition.definition_version);
        let resolved = registry
            .resolve_params_checked(&definition.id, &identity.overrides)
            .expect("resolved params");
        let resolved_values = resolved_param_values(&resolved);
        let default_key = mesh_cache_key_for_definition(&definition, &resolved_values);

        let mut next_identity = identity.clone();
        next_identity.overrides.set("width", json!(3.0));
        let changed_resolved = registry
            .resolve_params_checked(&definition.id, &next_identity.overrides)
            .expect("changed resolved params");
        let changed_values = resolved_param_values(&changed_resolved);
        let changed_key = mesh_cache_key_for_definition(&definition, &changed_values);
        assert_ne!(changed_key, default_key);

        let mut app = App::new();
        #[cfg(feature = "perf-stats")]
        app.init_resource::<crate::plugins::perf_stats::PerfStats>();
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<RepresentationCache>()
            .insert_resource(PrimitiveMaterial(Handle::default()))
            .insert_resource(PlaneMaterial(Handle::default()))
            .add_systems(Update, spawn_primitive_meshes::<ProfileExtrusion>);
        app.world_mut().replace_definitions(registry.clone());

        let cached_handle = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::new(
                PrimitiveTopology::TriangleList,
                RenderAssetUsages::default(),
            ));
        app.world_mut()
            .resource_mut::<RepresentationCache>()
            .insert(default_key.clone(), cached_handle.clone());

        {
            let world = app.world_mut();
            render_occurrence(
                world,
                &registry,
                ElementId(300),
                &identity,
                Transform::from_translation(Vec3::new(3.0, 0.0, 2.0)),
                Some("changed"),
            )
            .expect("render changed occurrence");
            render_occurrence(
                world,
                &registry,
                ElementId(301),
                &identity,
                Transform::from_translation(Vec3::new(6.0, 0.0, 2.0)),
                Some("unchanged"),
            )
            .expect("render unchanged occurrence");
        }

        let previous = OccurrenceSnapshot::new(ElementId(300), identity, "changed");
        let next = OccurrenceSnapshot::new(ElementId(300), next_identity, "changed");
        next.apply_with_previous(app.world_mut(), Some(&previous));

        {
            let world = app.world_mut();
            let changed_entity =
                crate::plugins::commands::find_entity_by_element_id(world, ElementId(300))
                    .expect("changed occurrence entity");
            let unchanged_entity =
                crate::plugins::commands::find_entity_by_element_id(world, ElementId(301))
                    .expect("unchanged occurrence entity");
            let changed_ref = world.entity(changed_entity);
            assert_eq!(changed_ref.get::<MeshCacheKey>(), Some(&changed_key));
            assert!(changed_ref.get::<NeedsMesh>().is_none());
            assert!(changed_ref.get::<Mesh3d>().is_some());

            let unchanged_ref = world.entity(unchanged_entity);
            assert_eq!(
                unchanged_ref.get::<Mesh3d>().expect("unchanged mesh").id(),
                cached_handle.id()
            );
            assert!(unchanged_ref.get::<NeedsMesh>().is_none());
            assert_eq!(
                world.resource::<RepresentationCache>().len(),
                2,
                "changed geometry is materialized once into its own shared native asset"
            );
        }

        app.update();

        let world = app.world_mut();
        let changed_entity =
            crate::plugins::commands::find_entity_by_element_id(world, ElementId(300))
                .expect("changed occurrence entity");
        let unchanged_entity =
            crate::plugins::commands::find_entity_by_element_id(world, ElementId(301))
                .expect("unchanged occurrence entity");
        let changed_mesh_id = world
            .entity(changed_entity)
            .get::<Mesh3d>()
            .expect("changed mesh")
            .id();
        assert_ne!(changed_mesh_id, cached_handle.id());
        assert!(world.entity(changed_entity).get::<NeedsMesh>().is_none());
        assert_eq!(
            world
                .resource_mut::<RepresentationCache>()
                .get(&changed_key)
                .expect("changed cache entry")
                .id(),
            changed_mesh_id
        );
        assert_eq!(world.resource::<RepresentationCache>().len(), 2);
        assert_eq!(
            world
                .entity(unchanged_entity)
                .get::<Mesh3d>()
                .expect("unchanged mesh")
                .id(),
            cached_handle.id()
        );
    }

    #[test]
    fn definition_version_bump_rebuilds_occurrences_with_one_new_cache_entry() {
        let definition_v1 = rectangular_definition_with_version(1);
        let definition_v2 = rectangular_definition_with_version(2);
        let mut registry_v1 = DefinitionSnapshot::default();
        registry_v1.insert(definition_v1.clone());
        let identity =
            OccurrenceIdentity::new(definition_v1.id.clone(), definition_v1.definition_version);
        let resolved_v1 = registry_v1
            .resolve_params_checked(&definition_v1.id, &identity.overrides)
            .expect("resolved v1 params");
        let values_v1 = resolved_param_values(&resolved_v1);
        let key_v1 = mesh_cache_key_for_definition(&definition_v1, &values_v1);

        let mut registry_v2 = DefinitionSnapshot::default();
        registry_v2.insert(definition_v2.clone());
        let resolved_v2 = registry_v2
            .resolve_params_checked(&definition_v2.id, &identity.overrides)
            .expect("resolved v2 params");
        let values_v2 = resolved_param_values(&resolved_v2);
        let key_v2 = mesh_cache_key_for_definition(&definition_v2, &values_v2);
        assert_ne!(key_v2, key_v1);

        let mut app = App::new();
        #[cfg(feature = "perf-stats")]
        app.init_resource::<crate::plugins::perf_stats::PerfStats>();
        app.init_resource::<ChangedDefinitions>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<RepresentationCache>()
            .insert_resource(PrimitiveMaterial(Handle::default()))
            .insert_resource(PlaneMaterial(Handle::default()))
            .replace_definitions(registry_v1.clone())
            .add_systems(
                Update,
                (
                    propagate_definition_changes_with_commands,
                    evaluate_occurrences,
                    spawn_primitive_meshes::<ProfileExtrusion>,
                )
                    .chain(),
            );

        let v1_handle = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::new(
                PrimitiveTopology::TriangleList,
                RenderAssetUsages::default(),
            ));
        app.world_mut()
            .resource_mut::<RepresentationCache>()
            .insert(key_v1.clone(), v1_handle.clone());

        {
            let world = app.world_mut();
            render_occurrence(
                world,
                &registry_v1,
                ElementId(400),
                &identity,
                Transform::from_translation(Vec3::new(0.0, 0.0, 1.0)),
                Some("versioned-a"),
            )
            .expect("render first occurrence");
            render_occurrence(
                world,
                &registry_v1,
                ElementId(401),
                &identity,
                Transform::from_translation(Vec3::new(4.0, 0.0, 1.0)),
                Some("versioned-b"),
            )
            .expect("render second occurrence");
        }

        for element_id in [ElementId(400), ElementId(401)] {
            let world = app.world_mut();
            let entity = crate::plugins::commands::find_entity_by_element_id(world, element_id)
                .expect("occurrence entity");
            assert_eq!(
                world.entity(entity).get::<Mesh3d>().expect("v1 mesh").id(),
                v1_handle.id()
            );
        }

        app.world_mut().replace_definitions(registry_v2);
        app.world_mut()
            .resource_mut::<ChangedDefinitions>()
            .mark_changed(definition_v1.id.clone());

        app.update();

        {
            let cache = app.world().resource::<RepresentationCache>();
            assert!(!cache.contains_key(&key_v1));
            assert!(cache.contains_key(&key_v2));
            assert_eq!(cache.len(), 1);
        }
        let v2_mesh_id = app
            .world_mut()
            .resource_mut::<RepresentationCache>()
            .get(&key_v2)
            .expect("v2 cache entry")
            .id();
        assert_ne!(v2_mesh_id, v1_handle.id());

        for element_id in [ElementId(400), ElementId(401)] {
            let world = app.world_mut();
            let entity = crate::plugins::commands::find_entity_by_element_id(world, element_id)
                .expect("occurrence entity");
            let entity_ref = world.entity(entity);
            assert_eq!(entity_ref.get::<MeshCacheKey>(), Some(&key_v2));
            assert_eq!(
                entity_ref.get::<Mesh3d>().expect("v2 mesh").id(),
                v2_mesh_id
            );
            assert!(entity_ref.get::<NeedsEval>().is_none());
            assert!(entity_ref.get::<NeedsMesh>().is_none());
        }
    }

    #[test]
    fn compound_geometry_change_regenerates_only_changed_child_cache_entry() {
        let child = rectangular_definition();
        let compound = compound_definition(child.id.clone());
        let mut registry = DefinitionSnapshot::default();
        registry.insert(child);
        registry.insert(compound.clone());
        let identity = OccurrenceIdentity::new(compound.id.clone(), compound.definition_version);

        let mut app = App::new();
        #[cfg(feature = "perf-stats")]
        app.init_resource::<crate::plugins::perf_stats::PerfStats>();
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<RepresentationCache>()
            .insert_resource(PrimitiveMaterial(Handle::default()))
            .insert_resource(PlaneMaterial(Handle::default()))
            .replace_definitions(registry.clone())
            .add_systems(Update, spawn_primitive_meshes::<ProfileExtrusion>);

        render_occurrence(
            app.world_mut(),
            &registry,
            ElementId(500),
            &identity,
            Transform::default(),
            Some("compound"),
        )
        .expect("render compound occurrence");
        app.update();

        let (left_key, left_mesh_id, right_key, right_mesh_id) = {
            let world = app.world_mut();
            let left = generated_part_entity(world, ElementId(500), "left");
            let right = generated_part_entity(world, ElementId(500), "right");
            let left_ref = world.entity(left);
            let right_ref = world.entity(right);
            (
                left_ref.get::<MeshCacheKey>().expect("left key").clone(),
                left_ref.get::<Mesh3d>().expect("left mesh").id(),
                right_ref.get::<MeshCacheKey>().expect("right key").clone(),
                right_ref.get::<Mesh3d>().expect("right mesh").id(),
            )
        };
        assert_ne!(left_key, right_key);
        assert_eq!(app.world().resource::<RepresentationCache>().len(), 2);

        let previous = OccurrenceSnapshot::new(ElementId(500), identity.clone(), "compound");
        let mut next_identity = identity;
        next_identity.overrides.set("left_width", json!(3.0));
        let next = OccurrenceSnapshot::new(ElementId(500), next_identity, "compound");
        next.apply_with_previous(app.world_mut(), Some(&previous));

        {
            let world = app.world_mut();
            let left = generated_part_entity(world, ElementId(500), "left");
            let right = generated_part_entity(world, ElementId(500), "right");
            let left_ref = world.entity(left);
            let right_ref = world.entity(right);
            assert_ne!(left_ref.get::<MeshCacheKey>(), Some(&left_key));
            assert_eq!(right_ref.get::<MeshCacheKey>(), Some(&right_key));
            assert!(left_ref.get::<NeedsMesh>().is_some());
            assert!(right_ref.get::<NeedsMesh>().is_some());
            assert_eq!(world.resource::<RepresentationCache>().len(), 2);
        }

        app.update();

        let world = app.world_mut();
        let left = generated_part_entity(world, ElementId(500), "left");
        let right = generated_part_entity(world, ElementId(500), "right");
        let left_ref = world.entity(left);
        let right_ref = world.entity(right);
        let next_left_key = left_ref.get::<MeshCacheKey>().expect("left key");
        let next_left_mesh_id = left_ref.get::<Mesh3d>().expect("left mesh").id();

        assert_ne!(next_left_key, &left_key);
        assert_ne!(next_left_mesh_id, left_mesh_id);
        assert_eq!(right_ref.get::<MeshCacheKey>(), Some(&right_key));
        assert_eq!(
            right_ref.get::<Mesh3d>().expect("right mesh").id(),
            right_mesh_id
        );
        assert!(left_ref.get::<NeedsMesh>().is_none());
        assert!(right_ref.get::<NeedsMesh>().is_none());
        assert_eq!(world.resource::<RepresentationCache>().len(), 3);
    }

    #[test]
    fn mixed_occurrence_edits_keep_cache_and_mesh_work_bounded() {
        const OCCURRENCE_COUNT: usize = 200;
        const FRAME_COUNT: usize = 100;
        const GEOMETRY_WIDTHS: [f64; 5] = [2.5, 3.0, 3.5, 4.0, 4.5];

        let definition = rectangular_definition();
        let mut registry = DefinitionSnapshot::default();
        registry.insert(definition.clone());
        let mut identities =
            vec![
                OccurrenceIdentity::new(definition.id.clone(), definition.definition_version);
                OCCURRENCE_COUNT
            ];

        let mut app = App::new();
        #[cfg(feature = "perf-stats")]
        app.init_resource::<crate::plugins::perf_stats::PerfStats>();
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<RepresentationCache>()
            .insert_resource(PrimitiveMaterial(Handle::default()))
            .insert_resource(PlaneMaterial(Handle::default()))
            .replace_definitions(registry.clone())
            .add_systems(Update, spawn_primitive_meshes::<ProfileExtrusion>);

        for (index, identity) in identities.iter().enumerate() {
            render_occurrence(
                app.world_mut(),
                &registry,
                ElementId(index as u64),
                identity,
                Transform::from_translation(Vec3::new(index as f32, 0.0, 0.0)),
                Some("soak"),
            )
            .expect("render occurrence");
        }
        assert_eq!(needs_mesh_count(app.world_mut()), 0);
        app.update();
        assert_eq!(needs_mesh_count(app.world_mut()), 0);
        assert_eq!(app.world().resource::<RepresentationCache>().len(), 1);

        let default_mesh_id = mesh_id_for_element(app.world_mut(), ElementId(0));
        for index in 1..OCCURRENCE_COUNT {
            assert_eq!(
                mesh_id_for_element(app.world_mut(), ElementId(index as u64)),
                default_mesh_id
            );
        }

        for frame in 0..FRAME_COUNT {
            let index = frame % OCCURRENCE_COUNT;
            let element_id = ElementId(index as u64);
            let previous_identity = identities[index].clone();
            let previous = OccurrenceSnapshot::new(element_id, previous_identity.clone(), "soak");
            let mut next_identity = previous_identity;

            if frame % 2 == 0 {
                let before_mesh_id = mesh_id_for_element(app.world_mut(), element_id);
                next_identity
                    .overrides
                    .set("finish_color", json!(format!("finish-{frame}")));
                let next = OccurrenceSnapshot::new(element_id, next_identity.clone(), "soak");
                next.apply_with_previous(app.world_mut(), Some(&previous));

                assert_eq!(needs_mesh_count(app.world_mut()), 0);
                assert_eq!(
                    mesh_id_for_element(app.world_mut(), element_id),
                    before_mesh_id
                );
            } else {
                let width = GEOMETRY_WIDTHS[(frame / 2) % GEOMETRY_WIDTHS.len()];
                next_identity.overrides.set("width", json!(width));
                let next = OccurrenceSnapshot::new(element_id, next_identity.clone(), "soak");
                next.apply_with_previous(app.world_mut(), Some(&previous));

                assert!(needs_mesh_count(app.world_mut()) <= 1);
                app.update();
                assert_eq!(needs_mesh_count(app.world_mut()), 0);
                assert!(
                    app.world().resource::<RepresentationCache>().len()
                        <= GEOMETRY_WIDTHS.len() + 1
                );
            }

            identities[index] = next_identity;
        }

        let mut distinct_mesh_ids = Vec::new();
        for index in 0..OCCURRENCE_COUNT {
            let mesh_id = mesh_id_for_element(app.world_mut(), ElementId(index as u64));
            if !distinct_mesh_ids.contains(&mesh_id) {
                distinct_mesh_ids.push(mesh_id);
            }
        }
        assert!(distinct_mesh_ids.len() <= GEOMETRY_WIDTHS.len() + 1);
        assert!(app.world().resource::<RepresentationCache>().len() <= GEOMETRY_WIDTHS.len() + 1);
    }
}

// ---------------------------------------------------------------------------
// Trig expression + rotation_euler_deg tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod trig_and_rotation_tests {
    use super::*;
    use crate::plugins::modeling::definition::{
        CompoundDefinition, DefinitionBody, DefinitionKind, ExprNode, Interface, OverridePolicy,
        ParameterDef, ParameterMetadata, ParameterSchema, RectangularExtrusionEvaluator,
        TransformBinding,
    };
    use serde_json::json;

    fn empty_values() -> HashMap<String, Value> {
        HashMap::new()
    }

    // -----------------------------------------------------------------------
    // Unit tests for Sin / Cos / Tan
    // -----------------------------------------------------------------------

    #[test]
    fn sin_30_degrees_is_approx_half() {
        let expr = ExprNode::Sin {
            value: Box::new(ExprNode::Literal { value: json!(30.0) }),
        };
        let result = evaluate_expr(&expr.into(), &empty_values(), &HashMap::new())
            .expect("sin(30) should evaluate")
            .as_f64()
            .expect("numeric");
        assert!((result - 0.5).abs() < 1e-6, "sin(30°) ≈ 0.5, got {result}");
    }

    #[test]
    fn cos_60_degrees_is_approx_half() {
        let expr = ExprNode::Cos {
            value: Box::new(ExprNode::Literal { value: json!(60.0) }),
        };
        let result = evaluate_expr(&expr.into(), &empty_values(), &HashMap::new())
            .expect("cos(60) should evaluate")
            .as_f64()
            .expect("numeric");
        assert!((result - 0.5).abs() < 1e-6, "cos(60°) ≈ 0.5, got {result}");
    }

    #[test]
    fn tan_45_degrees_is_approx_one() {
        let expr = ExprNode::Tan {
            value: Box::new(ExprNode::Literal { value: json!(45.0) }),
        };
        let result = evaluate_expr(&expr.into(), &empty_values(), &HashMap::new())
            .expect("tan(45) should evaluate")
            .as_f64()
            .expect("numeric");
        assert!((result - 1.0).abs() < 1e-6, "tan(45°) ≈ 1.0, got {result}");
    }

    // -----------------------------------------------------------------------
    // Compound slot child rotation test
    // -----------------------------------------------------------------------

    /// Build a leaf rectangular-extrusion definition.
    fn leaf_definition(id: &str) -> Definition {
        Definition {
            semantic_references: Default::default(),
            visibility: crate::plugins::modeling::definition::DefinitionVisibility::PublicRoot,
            id: DefinitionId(id.to_string()),
            base_definition_id: None,
            name: id.to_string(),
            definition_kind: DefinitionKind::Solid,
            definition_version: 1,
            interface: Interface {
                refinement: None,
                parameters: ParameterSchema(vec![
                    ParameterDef {
                        name: "width".to_string(),
                        param_type: ParamType::Numeric,
                        default_value: json!(1.0),
                        override_policy: OverridePolicy::Overridable,
                        geometry_affecting: true,
                        metadata: ParameterMetadata::default(),
                    },
                    ParameterDef {
                        name: "depth".to_string(),
                        param_type: ParamType::Numeric,
                        default_value: json!(0.2),
                        override_policy: OverridePolicy::Overridable,
                        geometry_affecting: true,
                        metadata: ParameterMetadata::default(),
                    },
                    ParameterDef {
                        name: "height".to_string(),
                        param_type: ParamType::Numeric,
                        default_value: json!(3.0),
                        override_policy: OverridePolicy::Overridable,
                        geometry_affecting: true,
                        metadata: ParameterMetadata::default(),
                    },
                ]),
                void_declaration: None,
                host_capabilities: Vec::new(),
                hosted_requirements: Vec::new(),
                external_context_requirements: Vec::new(),
            },
            body: DefinitionBody::new(
                vec![EvaluatorDecl::RectangularExtrusion(
                    RectangularExtrusionEvaluator {
                        width_param: "width".to_string(),
                        depth_param: "depth".to_string(),
                        height_param: "height".to_string(),
                    },
                )],
                Vec::new(),
                None,
            ),
            material_assignment: None,
            domain_data: Value::Null,
        }
    }

    /// Build a compound definition whose single child slot has
    /// `rotation_euler_deg = [0, 0, 90]` (90° about Z in the parent's local frame).
    fn compound_with_z_rotation(child_id: DefinitionId) -> Definition {
        Definition {
            semantic_references: Default::default(),
            visibility: crate::plugins::modeling::definition::DefinitionVisibility::PublicRoot,
            id: DefinitionId("rot.body.compound".to_string()),
            base_definition_id: None,
            name: "Rotation Compound".to_string(),
            definition_kind: DefinitionKind::Solid,
            definition_version: 1,
            interface: Interface {
                refinement: None,
                parameters: ParameterSchema(vec![]),
                void_declaration: None,
                host_capabilities: Vec::new(),
                hosted_requirements: Vec::new(),
                external_context_requirements: Vec::new(),
            },
            body: DefinitionBody::new(
                Vec::new(),
                Vec::new(),
                Some(CompoundDefinition {
                    child_slots: vec![ChildSlotDef {
                        slot_id: "member".to_string(),
                        role: "chord".to_string(),
                        definition_id: child_id,
                        parameter_bindings: Vec::new(),
                        transform_binding: TransformBinding {
                            translation_unit: None,
                            translation: None,
                            rotation_euler_deg: Some(vec![
                                ExprNode::Literal { value: json!(0.0) }.into(),
                                ExprNode::Literal { value: json!(0.0) }.into(),
                                ExprNode::Literal { value: json!(90.0) }.into(),
                            ]),
                        },
                        suppression_expr: None,
                        multiplicity: SlotMultiplicity::Single,
                    }],
                    ..Default::default()
                }),
            ),
            material_assignment: None,
            domain_data: Value::Null,
        }
    }

    #[test]
    fn child_slot_rotation_euler_deg_produces_90_deg_z_rotation() {
        let leaf = leaf_definition("rot.leaf");
        let compound = compound_with_z_rotation(leaf.id.clone());

        let mut registry = DefinitionSnapshot::default();
        registry.insert(leaf);
        registry.insert(compound.clone());

        let identity = OccurrenceIdentity::new(compound.id.clone(), compound.definition_version);

        let mut world = World::new();
        world.insert_resource(Assets::<Mesh>::default());
        world.insert_resource(RepresentationCache::default());
        world.insert_resource(PrimitiveMaterial(Handle::default()));

        render_occurrence(
            &mut world,
            &registry,
            ElementId(9000),
            &identity,
            Transform::IDENTITY,
            Some("rot-compound"),
        )
        .expect("render_occurrence with rotation should succeed");

        // Find the generated child part and check its ShapeRotation component.
        let mut query = world.query::<(&GeneratedOccurrencePart, &ShapeRotation)>();
        let (part, shape_rotation) = query
            .iter(&world)
            .find(|(part, _)| part.slot_path == "member")
            .expect("child part 'member' should be spawned");

        assert_eq!(part.slot_path, "member");

        let expected = Quat::from_rotation_z(90f32.to_radians());
        let actual = shape_rotation.0;
        // Quaternions q and -q represent the same rotation; check via dot product ≈ ±1.
        let dot = actual.dot(expected).abs();
        assert!(
            dot > 0.9999,
            "child rotation should be ≈ 90° about Z, dot={dot:.6}"
        );
    }

    #[test]
    fn child_slot_without_rotation_is_unaffected() {
        // Verify existing behavior: no rotation_euler_deg → identity rotation (parent's).
        let leaf = leaf_definition("norot.leaf");
        let compound = Definition {
            semantic_references: Default::default(),
            visibility: crate::plugins::modeling::definition::DefinitionVisibility::PublicRoot,
            id: DefinitionId("norot.body.compound".to_string()),
            base_definition_id: None,
            name: "No-Rotation Compound".to_string(),
            definition_kind: DefinitionKind::Solid,
            definition_version: 1,
            interface: Interface {
                refinement: None,
                parameters: ParameterSchema(vec![]),
                void_declaration: None,
                host_capabilities: Vec::new(),
                hosted_requirements: Vec::new(),
                external_context_requirements: Vec::new(),
            },
            body: DefinitionBody::new(
                Vec::new(),
                Vec::new(),
                Some(CompoundDefinition {
                    child_slots: vec![ChildSlotDef {
                        slot_id: "member".to_string(),
                        role: "chord".to_string(),
                        definition_id: leaf.id.clone(),
                        parameter_bindings: Vec::new(),
                        transform_binding: TransformBinding::default(),
                        suppression_expr: None,
                        multiplicity: SlotMultiplicity::Single,
                    }],
                    ..Default::default()
                }),
            ),
            material_assignment: None,
            domain_data: Value::Null,
        };

        let mut registry = DefinitionSnapshot::default();
        registry.insert(leaf);
        registry.insert(compound.clone());

        let identity = OccurrenceIdentity::new(compound.id.clone(), compound.definition_version);

        let mut world = World::new();
        world.insert_resource(Assets::<Mesh>::default());
        world.insert_resource(RepresentationCache::default());
        world.insert_resource(PrimitiveMaterial(Handle::default()));

        render_occurrence(
            &mut world,
            &registry,
            ElementId(9001),
            &identity,
            Transform::IDENTITY,
            Some("norot-compound"),
        )
        .expect("render_occurrence without rotation should succeed");

        let mut query = world.query::<(&GeneratedOccurrencePart, &ShapeRotation)>();
        let (_, shape_rotation) = query
            .iter(&world)
            .find(|(part, _)| part.slot_path == "member")
            .expect("child part 'member' should be spawned");

        let dot = shape_rotation.0.dot(Quat::IDENTITY).abs();
        assert!(
            dot > 0.9999,
            "without rotation_euler_deg the child should inherit parent identity rotation, dot={dot:.6}"
        );
    }
}

// ---------------------------------------------------------------------------
// occurrence_generated_bounds — coverage for Aabb+GlobalTransform path (fix #1)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod bounds_from_aabb_tests {
    use super::*;
    use bevy::math::{Vec3, Vec3A};

    /// Build a minimal `GlobalTransform` at the given translation (identity rotation/scale).
    fn global_transform_at(translation: Vec3) -> GlobalTransform {
        GlobalTransform::from(Transform::from_translation(translation))
    }

    /// Construct a `bevy::camera::primitives::Aabb` centered at `center` with given half-extents.
    fn make_aabb(center: Vec3, half: Vec3) -> bevy::camera::primitives::Aabb {
        bevy::camera::primitives::Aabb {
            center: Vec3A::from(center),
            half_extents: Vec3A::from(half),
        }
    }

    #[test]
    fn aabb_to_entity_bounds_identity_transform() {
        // Aabb centred at (1, 2, 3) with half_extents (0.5, 0.5, 0.5) in an entity
        // placed at origin → world bounds should be [0.5,1.5]×[1.5,2.5]×[2.5,3.5].
        let aabb = make_aabb(Vec3::new(1.0, 2.0, 3.0), Vec3::splat(0.5));
        let gt = global_transform_at(Vec3::ZERO);
        let bounds = aabb_to_entity_bounds(&aabb, &gt);
        assert!((bounds.min.x - 0.5).abs() < 1e-5, "min.x {}", bounds.min.x);
        assert!((bounds.max.x - 1.5).abs() < 1e-5, "max.x {}", bounds.max.x);
        assert!((bounds.min.y - 1.5).abs() < 1e-5, "min.y {}", bounds.min.y);
        assert!((bounds.max.y - 2.5).abs() < 1e-5, "max.y {}", bounds.max.y);
        assert!((bounds.min.z - 2.5).abs() < 1e-5, "min.z {}", bounds.min.z);
        assert!((bounds.max.z - 3.5).abs() < 1e-5, "max.z {}", bounds.max.z);
    }

    #[test]
    fn aabb_to_entity_bounds_with_translation() {
        // Aabb centred at origin with half_extents (1, 1, 1), entity translated by (5, 0, 0)
        // → world bounds should be [4, 6]×[-1,1]×[-1,1].
        let aabb = make_aabb(Vec3::ZERO, Vec3::ONE);
        let gt = global_transform_at(Vec3::new(5.0, 0.0, 0.0));
        let bounds = aabb_to_entity_bounds(&aabb, &gt);
        assert!((bounds.min.x - 4.0).abs() < 1e-5, "min.x {}", bounds.min.x);
        assert!((bounds.max.x - 6.0).abs() < 1e-5, "max.x {}", bounds.max.x);
    }

    /// Test that `occurrence_generated_bounds` returns `Some` when the root entity
    /// carries a Bevy `Aabb` (cached-mesh path, no ProfileExtrusion on it directly).
    #[test]
    fn occurrence_generated_bounds_from_root_aabb() {
        use bevy::math::Vec3A;

        let owner = ElementId(42);
        let mut world = World::new();

        // Spawn the root occurrence entity, giving it an ElementId, Transform/GlobalTransform,
        // and a pre-attached Aabb (in a real app Bevy computes this from the mesh asset;
        // we attach it directly to simulate the steady-state after one render frame).
        let gt = global_transform_at(Vec3::new(1.0, 0.0, 0.0));
        world.spawn((
            owner,
            OccurrenceIdentity::new(DefinitionId("test.bounds".into()), 1),
            Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)),
            gt,
            bevy::camera::primitives::Aabb {
                center: Vec3A::ZERO,
                half_extents: Vec3A::new(2.0, 1.5, 0.15),
            },
        ));

        let bounds = occurrence_generated_bounds(&world, owner)
            .expect("should return bounds when root entity has Aabb");

        let all = all_occurrence_generated_bounds(&world);
        assert_eq!(all.get(&owner), Some(&bounds));
        world.insert_resource(crate::capability_registry::CapabilityRegistry::default());
        let selected =
            crate::plugins::modeling::group::compute_group_bounds_from_world(&world, &[owner]);
        assert_eq!(
            selected,
            Some(bounds),
            "selection needs neither a Definition nor snapshot factory"
        );

        // World min.x = translate(1) + (-2) = -1.0
        assert!(
            (bounds.min.x - (-1.0)).abs() < 1e-4,
            "expected min.x ≈ -1.0, got {}",
            bounds.min.x
        );
        // World max.x = translate(1) + 2 = 3.0
        assert!(
            (bounds.max.x - 3.0).abs() < 1e-4,
            "expected max.x ≈ 3.0, got {}",
            bounds.max.x
        );
    }
}

#[cfg(test)]
mod frozen_mesh_occurrence_tests {
    use super::*;
    use serde_json::json;

    fn definition() -> Definition {
        serde_json::from_value(json!({
            "id":"test.frozen", "name":"Frozen product", "definition_kind":"Solid",
            "definition_version":1,
            "interface":{"parameters":[{"name":"snapshot_width","param_type":"Numeric",
                "default_value":1.2,"override_policy":"Locked","geometry_affecting":false,
                "metadata":{"unit":"m"}}]},
            "body":{"schema_version":1,"evaluators":[{"FrozenMesh":{
                "coordinate_unit":"mm", "vertices":[[0,0,0],[1200,0,0],[0,1400,0]],"faces":[[0,1,2]]}}],
                "representations":[{"kind":"PrimaryGeometry","role":"Body","update_policy":"Frozen"}]},
            "domain_data":{"source":{"digest":"sha256:fixture"},"fidelity":"L2_geometry"}
        })).unwrap()
    }
    fn world() -> World {
        let mut world = World::new();
        world.insert_resource(Assets::<Mesh>::default());
        world.insert_resource(RepresentationCache::default());
        world.insert_resource(PrimitiveMaterial(Handle::default()));
        world
    }
    #[test]
    fn rigid_rotation_orbits_the_occurrence_origin_with_an_off_center_body() {
        use crate::plugins::transform::{rigid_after, TransformMotion};
        let mut before = OccurrenceSnapshot::new(
            ElementId(1),
            OccurrenceIdentity::new(definition().id, 1),
            "offset body",
        );
        before.offset = Vec3::new(4., 7., -2.);
        let bounds = EntityBounds {
            min: Vec3::new(13., 5., 8.),
            max: Vec3::new(19., 9., 10.),
        };
        before.generated_bounds = Some(bounds);
        let pivot = Vec3::new(-3., 2., 6.);
        let rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let snapshot: BoxedEntity = before.clone().into();
        let after = rigid_after(
            std::iter::once(&snapshot),
            TransformMotion::Rotate(rotation),
            pivot,
        );
        let actual = after[0]
            .0
            .as_any()
            .downcast_ref::<OccurrenceSnapshot>()
            .unwrap();
        let place = |p| pivot + rotation * (p - pivot);
        assert!(actual.offset.abs_diff_eq(place(before.offset), 1e-5));
        assert!(actual.center().abs_diff_eq(place(bounds.center()), 1e-5));
    }

    #[test]
    fn frozen_mesh_occurrences_share_gpu_mesh_and_keep_local_placement_after_reload() {
        let def = definition();
        def.validate_with(|_| false).unwrap();
        let encoded = serde_json::to_value(&def).unwrap();
        assert!(encoded.get("evaluators").is_none());
        let def: Definition = serde_json::from_value(encoded).unwrap();
        let mut registry = DefinitionSnapshot::default();
        registry.insert(def.clone());
        let identity = OccurrenceIdentity::new(def.id, 1);
        let mut w = world();
        let rotated = Transform::from_xyz(5.0, 0.0, 3.0)
            .with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2));
        render_occurrence(&mut w, &registry, ElementId(1), &identity, rotated, None).unwrap();
        render_occurrence(
            &mut w,
            &registry,
            ElementId(2),
            &identity,
            Transform::IDENTITY,
            None,
        )
        .unwrap();
        let a = crate::plugins::commands::find_entity_by_element_id(&mut w, ElementId(1)).unwrap();
        let b = crate::plugins::commands::find_entity_by_element_id(&mut w, ElementId(2)).unwrap();
        assert_eq!(
            w.get::<Mesh3d>(a).unwrap().id(),
            w.get::<Mesh3d>(b).unwrap().id()
        );
        assert_eq!(w.resource::<Assets<Mesh>>().len(), 1);
        let bounds = occurrence_generated_bounds(&w, ElementId(1)).unwrap();
        assert!((bounds.min - Vec3::new(5.0, 0.0, 1.8)).length() < 1e-5);
        assert!((bounds.max - Vec3::new(5.0, 1.4, 3.0)).length() < 1e-5);
        // Cached reevaluation must update the immediate selection bounds too.
        render_occurrence(
            &mut w,
            &registry,
            ElementId(1),
            &identity,
            Transform::from_xyz(9.0, 0.0, 0.0),
            None,
        )
        .unwrap();
        let bounds = occurrence_generated_bounds(&w, ElementId(1)).unwrap();
        assert!((bounds.min.x - 9.0).abs() < 1e-5);
        assert_eq!(
            occurrence_geometry_part_count(&registry, &identity).unwrap(),
            1
        );
        let mut overrides = OverrideMap::default();
        overrides.set("snapshot_width", json!(2.0));
        let mut changed = identity;
        changed.overrides = overrides;
        assert!(validate_occurrence_geometry(&registry, &changed).is_err());
    }
    #[test]
    fn frozen_mesh_compound_parts_preserve_slot_transform_and_selection() {
        let child = definition();
        let root: Definition = serde_json::from_value(json!({
            "id":"test.compound", "name":"Compound frozen fixture", "definition_kind":"Solid", "definition_version":1,
            "interface":{"parameters":[]}, "body":{"schema_version":1, "compound":{"child_slots":[{
                "slot_id":"product", "role":"product", "definition_id":"test.frozen",
                "transform_binding":{"translation":[{"expr_kind":"literal","value":2},{"expr_kind":"literal","value":0},{"expr_kind":"literal","value":0}]},
                "multiplicity":"Single"}]}}, "domain_data":{}
        })).unwrap();
        let mut registry = DefinitionSnapshot::default();
        registry.insert(child);
        registry.insert(root.clone());
        let identity = OccurrenceIdentity::new(root.id, 1);
        let mut w = world();
        let transform = Transform::from_xyz(5.0, 0.0, 3.0)
            .with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2));
        render_occurrence(&mut w, &registry, ElementId(1), &identity, transform, None).unwrap();
        let entity = w
            .query::<(Entity, &GeneratedOccurrencePart)>()
            .iter(&w)
            .next()
            .unwrap()
            .0;
        assert!(w.get::<ElementId>(entity).is_none());
        w.entity_mut(entity)
            .insert(crate::plugins::selection::Selected);
        render_occurrence(&mut w, &registry, ElementId(1), &identity, transform, None).unwrap();
        let selected = w
            .query_filtered::<&GeneratedOccurrencePart, With<crate::plugins::selection::Selected>>()
            .iter(&w)
            .count();
        assert_eq!(selected, 1);
        let bounds = occurrence_generated_bounds(&w, ElementId(1)).unwrap();
        assert!((bounds.max.z - 1.0).abs() < 1e-5);
        assert_eq!(w.resource::<Assets<Mesh>>().len(), 1);
    }
    fn compound_of(id: &str, child: &str) -> Definition {
        serde_json::from_value(json!({
            "id":id, "name":id, "definition_kind":"Solid", "definition_version":1,
            "interface":{"parameters":[]}, "body":{"schema_version":1, "compound":{"child_slots":[{
                "slot_id":"product", "role":"product", "definition_id":child,
                "transform_binding":{"translation":[{"expr_kind":"literal","value":2},{"expr_kind":"literal","value":0},{"expr_kind":"literal","value":0}]},
                "multiplicity":"Single"}]}}, "domain_data":{}
        })).unwrap()
    }
    /// TALOS-ujbiiwlv: replacing a leaf FrozenMesh body left occurrences of the
    /// compounds built from it rendering and reporting the old geometry.
    #[test]
    fn leaf_definition_update_re_evaluates_compound_occurrences_transitively() {
        let mut leaf = definition();
        let mut registry = DefinitionSnapshot::default();
        registry.insert(leaf.clone());
        registry.insert(compound_of("test.compound", "test.frozen"));
        registry.insert(compound_of("test.outer", "test.compound"));
        let mut variant = compound_of("test.outer.variant", "test.compound");
        variant.base_definition_id = Some(DefinitionId("test.outer".into()));
        registry.insert(variant);
        registry.insert(compound_of("test.unrelated", "test.other"));
        let mut affected = registry
            .with_dependents(&[leaf.id.clone()])
            .into_iter()
            .map(|id| id.0)
            .collect::<Vec<_>>();
        affected.sort();
        assert_eq!(
            affected,
            [
                "test.compound",
                "test.frozen",
                "test.outer",
                "test.outer.variant"
            ]
        );

        let mut app = App::new();
        #[cfg(feature = "perf-stats")]
        app.init_resource::<crate::plugins::perf_stats::PerfStats>();
        app.init_resource::<ChangedDefinitions>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<RepresentationCache>()
            .insert_resource(PrimitiveMaterial(Handle::default()))
            .replace_definitions(registry.clone())
            .add_systems(
                Update,
                (
                    propagate_definition_changes_with_commands,
                    evaluate_occurrences,
                )
                    .chain(),
            );
        let identity = OccurrenceIdentity::new(DefinitionId("test.outer".into()), 1);
        render_occurrence(
            app.world_mut(),
            &registry,
            ElementId(1),
            &identity,
            Transform::IDENTITY,
            None,
        )
        .unwrap();
        let reach = |app: &App| {
            occurrence_generated_bounds(app.world(), ElementId(1))
                .unwrap()
                .max
                .x
        };
        assert!((reach(&app) - 5.2).abs() < 1e-5);

        // `definition.update` on the leaf: new body, bumped version, one mark.
        let mut encoded = serde_json::to_value(&leaf).unwrap();
        encoded["body"]["evaluators"][0]["FrozenMesh"]["vertices"] =
            json!([[0, 0, 0], [2400, 0, 0], [0, 1400, 0]]);
        encoded["definition_version"] = json!(2);
        leaf = serde_json::from_value(encoded).unwrap();
        app.world_mut().insert_definition(leaf.clone());
        app.world_mut()
            .resource_mut::<ChangedDefinitions>()
            .mark_changed(leaf.id.clone());
        app.update();

        assert!(
            (reach(&app) - 6.4).abs() < 1e-5,
            "compound occurrence still reports the old leaf geometry: {}",
            reach(&app)
        );
        let mut roots = app.world_mut().query::<(&ElementId, &OccurrenceIdentity)>();
        let (_, root) = roots.single(app.world()).unwrap();
        assert_eq!(
            root.definition_version, 1,
            "the authored instantiation version is not an evaluation stamp"
        );
    }
    #[test]
    fn deformable_mesh_renders_resized_bounds_and_rejects_invalid_edits_atomically() {
        let mut encoded = serde_json::to_value(definition()).unwrap();
        encoded["body"]["evaluators"] = json!([{"DeformableMesh":{
            "mesh":{"coordinate_unit":"m","vertices":[[-1,0,0],[-0.9,1,0],[0.9,1,0],[1,0,0]],"faces":[[0,1,2],[0,2,3]]},
            "axes":[{"axis":0,"parameter":"width","reference_value":2,
                "stations":[[-1,-0.5],[-0.9,-0.5],[0.9,0.5],[1,0.5]]}]}}]);
        encoded["interface"]["parameters"] = json!([{"name":"width","param_type":"Numeric",
            "default_value":2,"override_policy":"Overridable","geometry_affecting":true,"metadata":{"unit":"m"}}]);
        let def: Definition = serde_json::from_value(encoded).unwrap();
        def.validate_with(|_| false).unwrap();
        let mut registry = DefinitionSnapshot::default();
        registry.insert(def.clone());
        let mut identity = OccurrenceIdentity::new(def.id, 1);
        let mut w = world();
        let transform = Transform::from_xyz(5., 2., 0.)
            .with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2));
        render_occurrence(&mut w, &registry, ElementId(1), &identity, transform, None).unwrap();
        identity.overrides.set("width", json!(3.));
        render_occurrence(&mut w, &registry, ElementId(1), &identity, transform, None).unwrap();
        let bounds = occurrence_generated_bounds(&w, ElementId(1)).unwrap();
        assert!((bounds.min.z + 1.5).abs() < 1e-5 && (bounds.max.z - 1.5).abs() < 1e-5);
        identity.overrides.set("width", json!(0.1));
        assert!(
            render_occurrence(&mut w, &registry, ElementId(1), &identity, transform, None).is_err()
        );
        let unchanged = occurrence_generated_bounds(&w, ElementId(1)).unwrap();
        assert_eq!(bounds.min, unchanged.min);
        assert_eq!(bounds.max, unchanged.max);
    }
    #[test]
    fn frozen_mesh_bad_body_is_rejected_before_existing_geometry_changes() {
        let mut def = definition();
        let mut registry = DefinitionSnapshot::default();
        registry.insert(def.clone());
        let identity = OccurrenceIdentity::new(def.id.clone(), 1);
        let mut w = world();
        render_occurrence(
            &mut w,
            &registry,
            ElementId(1),
            &identity,
            Transform::IDENTITY,
            None,
        )
        .unwrap();
        def.interface.parameters.0[0].geometry_affecting = true;
        assert!(def.validate_with(|_| false).is_err());
        registry.insert(def);
        assert!(render_occurrence(
            &mut w,
            &registry,
            ElementId(1),
            &identity,
            Transform::IDENTITY,
            None
        )
        .is_err());
        assert_eq!(w.resource::<Assets<Mesh>>().len(), 1);
    }
}
