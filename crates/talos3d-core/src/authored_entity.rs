use std::{any::Any, fmt};

use bevy::prelude::*;
use serde_json::Value;

use crate::{
    capability_registry::SubobjectDisplayOverrides,
    plugins::{identity::ElementId, materials::MaterialAssignment},
};

// --- Shared helpers for AuthoredEntity implementations ---

/// Serialise a derived-geometry node together with its owning element id, the
/// shape every node factory's `from_persisted_json` reads back.
pub fn node_json_with_element_id<T: serde::Serialize>(
    element_id: crate::plugins::identity::ElementId,
    node: &T,
) -> Value {
    let mut value = serde_json::to_value(node).unwrap_or(Value::Null);
    if let Value::Object(map) = &mut value {
        map.insert("element_id".into(), Value::from(element_id.0));
    }
    value
}

pub fn property_field(
    name: &'static str,
    kind: PropertyValueKind,
    value: Option<PropertyValue>,
) -> PropertyFieldDef {
    property_field_with(name, name, kind, value, true)
}

pub fn property_field_with(
    name: &'static str,
    label: &'static str,
    kind: PropertyValueKind,
    value: Option<PropertyValue>,
    editable: bool,
) -> PropertyFieldDef {
    PropertyFieldDef {
        name,
        label,
        kind,
        value,
        editable,
    }
}

pub fn read_only_property_field(
    name: &'static str,
    label: &'static str,
    kind: PropertyValueKind,
    value: Option<PropertyValue>,
) -> PropertyFieldDef {
    property_field_with(name, label, kind, value, false)
}

pub fn invalid_property_error(entity_type: &str, valid_properties: &[&str]) -> String {
    format!(
        "Invalid property name for {entity_type}. Valid properties: {}",
        valid_properties.join(", ")
    )
}

pub fn scalar_from_json(value: &Value) -> Result<f32, String> {
    value
        .as_f64()
        .map(|v| v as f32)
        .ok_or_else(|| "Expected numeric value".to_string())
}

pub fn vec2_from_json(value: &Value) -> Result<Vec2, String> {
    if let Some(array) = value.as_array() {
        if array.len() == 2 {
            return Ok(Vec2::new(
                scalar_from_json(&array[0])?,
                scalar_from_json(&array[1])?,
            ));
        }
    }

    if let Some(object) = value.as_object() {
        return Ok(Vec2::new(
            object
                .get("x")
                .map(scalar_from_json)
                .transpose()?
                .ok_or_else(|| "Missing numeric field 'x'".to_string())?,
            object
                .get("y")
                .map(scalar_from_json)
                .transpose()?
                .ok_or_else(|| "Missing numeric field 'y'".to_string())?,
        ));
    }

    Err("Expected a Vec2 as [x, y] or {\"x\": ..., \"y\": ...}".to_string())
}

pub fn vec3_from_json(value: &Value) -> Result<Vec3, String> {
    if let Some(array) = value.as_array() {
        if array.len() == 3 {
            return Ok(Vec3::new(
                scalar_from_json(&array[0])?,
                scalar_from_json(&array[1])?,
                scalar_from_json(&array[2])?,
            ));
        }
    }

    if let Some(object) = value.as_object() {
        return Ok(Vec3::new(
            object
                .get("x")
                .map(scalar_from_json)
                .transpose()?
                .ok_or_else(|| "Missing numeric field 'x'".to_string())?,
            object
                .get("y")
                .map(scalar_from_json)
                .transpose()?
                .ok_or_else(|| "Missing numeric field 'y'".to_string())?,
            object
                .get("z")
                .map(scalar_from_json)
                .transpose()?
                .ok_or_else(|| "Missing numeric field 'z'".to_string())?,
        ));
    }

    Err("Expected a Vec3 as [x, y, z] or {\"x\": ..., \"y\": ..., \"z\": ...}".to_string())
}

#[derive(Debug, Clone, PartialEq)]
pub enum PropertyValueKind {
    Scalar,
    Vec2,
    Vec3,
    Text,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PropertyValue {
    Scalar(f32),
    Vec2(Vec2),
    Vec3(Vec3),
    Text(String),
}

impl PropertyValue {
    pub fn to_json(&self) -> Value {
        match self {
            Self::Scalar(value) => Value::from(*value),
            Self::Vec2(value) => Value::Array(vec![Value::from(value.x), Value::from(value.y)]),
            Self::Vec3(value) => Value::Array(vec![
                Value::from(value.x),
                Value::from(value.y),
                Value::from(value.z),
            ]),
            Self::Text(value) => Value::String(value.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PropertyFieldDef {
    pub name: &'static str,
    pub label: &'static str,
    pub kind: PropertyValueKind,
    pub value: Option<PropertyValue>,
    pub editable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum HandleKind {
    Vertex,
    Center,
    Control,
    Parameter,
}

impl HandleKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Vertex => "Vertex",
            Self::Center => "Center",
            Self::Control => "Control",
            Self::Parameter => "Parameter",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HandleInfo {
    pub id: String,
    pub position: Vec3,
    pub kind: HandleKind,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EntityBounds {
    pub min: Vec3,
    pub max: Vec3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushPullAffordance {
    Allowed,
    Blocked(PushPullBlockReason),
}

impl PushPullAffordance {
    pub fn is_allowed(self) -> bool {
        matches!(self, Self::Allowed)
    }

    pub fn status_hint(self) -> &'static str {
        match self {
            Self::Allowed => "G: push/pull",
            Self::Blocked(PushPullBlockReason::CapOnly) => "cap-only push/pull",
            Self::Blocked(PushPullBlockReason::PreserveSolidIntent) => {
                "solid-constrained push/pull"
            }
            Self::Blocked(PushPullBlockReason::UnsupportedFace) => "push/pull unavailable",
        }
    }

    pub fn blocked_feedback(self) -> &'static str {
        match self {
            Self::Allowed => "Push/pull is available for this face",
            Self::Blocked(PushPullBlockReason::CapOnly) => {
                "This solid preserves its semantics by allowing push/pull on caps only"
            }
            Self::Blocked(PushPullBlockReason::PreserveSolidIntent) => {
                "This face is constrained by the authored solid semantics and attached features"
            }
            Self::Blocked(PushPullBlockReason::UnsupportedFace) => {
                "Push/pull is unavailable for this face"
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushPullBlockReason {
    UnsupportedFace,
    CapOnly,
    PreserveSolidIntent,
}

impl EntityBounds {
    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    pub fn corners(&self) -> [Vec3; 8] {
        let min = self.min;
        let max = self.max;
        [
            Vec3::new(min.x, min.y, min.z),
            Vec3::new(min.x, min.y, max.z),
            Vec3::new(max.x, min.y, max.z),
            Vec3::new(max.x, min.y, min.z),
            Vec3::new(min.x, max.y, min.z),
            Vec3::new(min.x, max.y, max.z),
            Vec3::new(max.x, max.y, max.z),
            Vec3::new(max.x, max.y, min.z),
        ]
    }

    /// Bounds translated by `delta`.
    #[must_use]
    pub fn translated(&self, delta: Vec3) -> Self {
        Self {
            min: self.min + delta,
            max: self.max + delta,
        }
    }

    /// Conservative axis-aligned bounds of this box rotated about the origin.
    /// Its centre is exactly `rotation * self.center()`.
    #[must_use]
    pub fn rotated(&self, rotation: Quat) -> Self {
        self.map_corners(|corner| rotation * corner)
    }

    /// Conservative extent of these eight corners in a new frame.
    pub(crate) fn map_corners(&self, map: impl FnMut(Vec3) -> Vec3) -> Self {
        let corners = self.corners().map(map);
        Self {
            min: corners
                .into_iter()
                .fold(Vec3::splat(f32::INFINITY), Vec3::min),
            max: corners
                .into_iter()
                .fold(Vec3::splat(f32::NEG_INFINITY), Vec3::max),
        }
    }

    pub fn face_centers(&self) -> [(Vec3, Vec3); 6] {
        let center = self.center();
        [
            (Vec3::new(self.max.x, center.y, center.z), Vec3::X),
            (Vec3::new(self.min.x, center.y, center.z), -Vec3::X),
            (Vec3::new(center.x, self.max.y, center.z), Vec3::Y),
            (Vec3::new(center.x, self.min.y, center.z), -Vec3::Y),
            (Vec3::new(center.x, center.y, self.max.z), Vec3::Z),
            (Vec3::new(center.x, center.y, self.min.z), -Vec3::Z),
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityScope {
    AuthoredModel,
    DrawingMetadata,
}

/// How an [`AuthoredEntity`] responds to a rigid rotation, as declared by
/// [`AuthoredEntity::orientation_support`].
///
/// Frame composition and rigid-transform plans consult this so a snapshot that
/// cannot be oriented is reported rather than silently translated without
/// orientation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OrientationSupport {
    /// `rotate_by` rigidly orients every authored pose parameter of the snapshot.
    #[default]
    Honored,
    /// The snapshot owns no pose of its own: its geometry or relationships are
    /// derived from members, operands or a host that are transformed as their
    /// own snapshots, so `rotate_by` is intentionally the identity and nothing
    /// is lost.
    Derived,
    /// The snapshot carries an orientation it cannot rotate rigidly. Composing
    /// it into a rotated frame must be refused.
    Unsupported,
}

pub trait AuthoredEntity: Send + Sync + 'static {
    /// Whether [`Self::rotate_by`] honours orientation. See [`OrientationSupport`].
    fn orientation_support(&self) -> OrientationSupport {
        OrientationSupport::Honored
    }

    /// Core metadata decorators expose the capability-owned body for direct
    /// geometry comparison. `as_any` continues to identify the capability type.
    fn snapshot_body(&self) -> Option<&dyn AuthoredEntity> {
        None
    }

    fn as_any(&self) -> &dyn Any;
    fn type_name(&self) -> &'static str;
    fn creation_label(&self) -> Option<&'static str> {
        None
    }
    fn element_id(&self) -> ElementId;
    fn label(&self) -> String;

    /// Human-readable label in the active document units.
    fn label_in_units(&self, _unit: crate::plugins::units::DisplayUnit, _precision: u8) -> String {
        self.label()
    }
    fn center(&self) -> Vec3;
    /// Re-identify an independent copy of this pose. Implementations must remap
    /// internal references and decline when required relationships cannot travel.
    fn copy_with_ids(
        &self,
        _ids: &std::collections::HashMap<ElementId, ElementId>,
    ) -> Option<BoxedEntity> {
        None
    }

    /// Restore hosts before dependents. Capabilities may override this stage.
    /// Core stages: ordinary entities 2, derived bodies 3, assemblies 4, relations 5.
    fn dependency_order(&self) -> u8 {
        crate::plugins::commands::snapshot_dependency_order_by_name(self.type_name())
    }

    fn scope(&self) -> EntityScope {
        EntityScope::AuthoredModel
    }

    fn translate_by(&self, delta: Vec3) -> BoxedEntity;

    /// Translate this snapshot as part of moving its semantic parent.
    ///
    /// The default is ordinary world-space translation. Child snapshots that
    /// store parent-relative parameters can override this so an aggregate
    /// move translates the embedded parent frame without corrupting those
    /// local parameters.
    fn translate_with_parent(&self, delta: Vec3) -> BoxedEntity {
        self.translate_by(delta)
    }

    /// Rebind a parent-relative child to the exact transformed parent.
    fn with_transformed_parent(&self, _parent: &dyn AuthoredEntity) -> Option<BoxedEntity> {
        None
    }
    fn rotate_by(&self, rotation: Quat) -> BoxedEntity;
    fn scale_by(&self, factor: Vec3, center: Vec3) -> BoxedEntity;

    /// Push/pull a face by the given signed distance along the face normal.
    /// Returns None if this entity type doesn't support push/pull for the given face.
    fn push_pull(
        &self,
        _face_id: crate::capability_registry::FaceId,
        _distance: f32,
    ) -> Option<BoxedEntity> {
        None
    }

    /// Whether push/pull is semantically valid for the given face.
    /// Interaction code uses this to reflect authored constraints directly.
    fn push_pull_affordance(
        &self,
        _face_id: crate::capability_registry::FaceId,
    ) -> PushPullAffordance {
        PushPullAffordance::Blocked(PushPullBlockReason::UnsupportedFace)
    }

    /// Edit an authored boundary. None erases its owning feature; an empty
    /// result means a collapsed feature. Implementations own all shape rules.
    fn edit_boundary(
        &self,
        _boundary: &str,
        _distance: Option<f32>,
    ) -> Result<Vec<BoxedEntity>, String> {
        Err("This boundary has no authored edit operation".into())
    }

    fn transform_parent(&self) -> Option<ElementId> {
        None
    }

    /// Capability-owned host/aperture selection data for the Definition browser.
    fn hosting_selection_context(
        &self,
    ) -> Option<crate::plugins::hosting_contracts::HostedSelectionContext> {
        None
    }

    /// Domain-owned direction of the host's authored reference axis.
    fn hosted_axis(&self) -> Option<Vec3> {
        None
    }
    /// Parametric coordinate along the host for a world-space point.
    /// Capability-specific geometric edge margin. This is not a structural
    /// adequacy claim; None uses the registered host policy.
    fn hosting_edge_margin(&self) -> Option<f32> {
        None
    }
    fn position_along_host(&self, _point: Vec3) -> Option<f64> {
        None
    }

    fn property_fields(&self) -> Vec<PropertyFieldDef>;
    fn set_property_json(&self, property_name: &str, value: &Value) -> Result<BoxedEntity, String>;
    /// Core semantic metadata carried with authored geometry for history and storage.
    fn refinement_metadata(
        &self,
    ) -> Option<&crate::plugins::refinement::RefinementMetadataSnapshot> {
        None
    }

    fn material_assignment(&self) -> Option<MaterialAssignment> {
        None
    }
    fn set_material_assignment(
        &self,
        assignment: Option<MaterialAssignment>,
    ) -> Result<BoxedEntity, String> {
        Ok(crate::authored_material::with_material(
            self.box_clone(),
            assignment,
        ))
    }
    fn subobject_display_overrides(&self) -> Option<SubobjectDisplayOverrides> {
        None
    }
    fn set_subobject_display_overrides(
        &self,
        overrides: Option<SubobjectDisplayOverrides>,
    ) -> Result<BoxedEntity, String> {
        let _ = overrides;
        Err(format!(
            "{} snapshots do not support subobject display overrides",
            self.type_name()
        ))
    }

    fn handles(&self) -> Vec<HandleInfo>;
    fn bounds(&self) -> Option<EntityBounds> {
        None
    }
    /// Bounds of actual authored geometry after a world-to-frame rotation.
    /// Capabilities must project their geometry, not a world AABB. None means
    /// that this snapshot does not provide oriented validation bounds.
    fn bounds_in_frame(&self, _rotation: Quat) -> Option<EntityBounds> {
        None
    }
    fn snap_segments(&self) -> Vec<(Vec3, Vec3)> {
        Vec::new()
    }
    fn to_json(&self) -> Value;

    /// Fingerprint immutable authored content without constructing a second JSON
    /// geometry tree. Large native snapshots override this with typed serialization.
    /// This is transient plan identity, not the persisted project representation.
    fn plan_fingerprint(&self) -> Result<(blake3::Hash, usize), String> {
        snapshot_fingerprint(&self.to_json())
    }
    /// Immutable payloads shared by multiple snapshots, counted once per plan.
    fn plan_retained_assets(&self) -> Vec<(blake3::Hash, usize)> {
        Vec::new()
    }
    /// Optional direct authored comparison, avoiding capture/copy of large buffers.
    fn matches_entity(
        &self,
        _entity: &bevy::ecs::world::EntityRef,
        _world: &World,
    ) -> Option<bool> {
        None
    }

    fn to_persisted_json(&self) -> Value {
        self.to_json()
    }

    fn apply_to(&self, world: &mut World);
    fn apply_with_previous(&self, world: &mut World, _previous: Option<&dyn AuthoredEntity>) {
        self.apply_to(world);
    }
    fn remove_from(&self, world: &mut World);
    /// GPU presentation of this captured after-state over the before-state's
    /// existing mesh. World-space vertex snapshots need their relative pose.
    fn preview_transform_from(&self, _before: &dyn AuthoredEntity) -> Option<Transform> {
        self.preview_transform()
    }

    /// Small independent presentation metadata (e.g. guides/lights) may apply
    /// its captured snapshot without forcing unrelated meshes off GPU previews.
    fn isolated_snapshot_preview(&self) -> bool {
        false
    }

    fn preview_transform(&self) -> Option<Transform> {
        None
    }
    fn drag_handle(&self, _handle_id: &str, _cursor: Vec3) -> Option<BoxedEntity> {
        None
    }
    fn draw_preview(&self, gizmos: &mut Gizmos, color: Color);
    fn preview_line_count(&self) -> usize {
        0
    }
    fn sync_preview_entity(&self, _world: &mut World, _existing: Option<Entity>) -> Option<Entity> {
        None
    }
    fn cleanup_preview_entity(&self, world: &mut World, preview_entity: Entity) {
        let _ = world.despawn(preview_entity);
    }

    fn box_clone(&self) -> BoxedEntity;
    fn eq_snapshot(&self, other: &dyn AuthoredEntity) -> bool;
}

pub struct BoxedEntity(pub Box<dyn AuthoredEntity>);

impl Clone for BoxedEntity {
    fn clone(&self) -> Self {
        self.0.box_clone()
    }
}

impl PartialEq for BoxedEntity {
    fn eq(&self, other: &Self) -> bool {
        self.material_assignment() == other.material_assignment()
            && self
                .0
                .snapshot_body()
                .unwrap_or(self.0.as_ref())
                .eq_snapshot(other.0.snapshot_body().unwrap_or(other.0.as_ref()))
    }
}

impl fmt::Debug for BoxedEntity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoxedEntity")
            .field("type_name", &self.type_name())
            .field("element_id", &self.element_id())
            .finish()
    }
}

impl BoxedEntity {
    pub fn hosting_selection_context(
        &self,
    ) -> Option<crate::plugins::hosting_contracts::HostedSelectionContext> {
        self.0.hosting_selection_context()
    }
    pub fn hosted_axis(&self) -> Option<Vec3> {
        self.0.hosted_axis()
    }
    pub fn position_along_host(&self, point: Vec3) -> Option<f64> {
        self.0.position_along_host(point)
    }

    pub fn dependency_order(&self) -> u8 {
        self.0.dependency_order()
    }

    pub fn type_name(&self) -> &'static str {
        self.0.type_name()
    }

    pub fn element_id(&self) -> ElementId {
        self.0.element_id()
    }

    pub fn label(&self) -> String {
        self.0.label()
    }

    pub fn center(&self) -> Vec3 {
        self.0.center()
    }

    pub fn scope(&self) -> EntityScope {
        self.0.scope()
    }

    pub fn translate_by(&self, delta: Vec3) -> Self {
        self.0.translate_by(delta)
    }

    pub fn translate_with_parent(&self, delta: Vec3) -> Self {
        self.0.translate_with_parent(delta)
    }

    pub fn rotate_by(&self, rotation: Quat) -> Self {
        self.0.rotate_by(rotation)
    }

    pub fn orientation_support(&self) -> OrientationSupport {
        self.0.orientation_support()
    }

    pub fn scale_by(&self, factor: Vec3, center: Vec3) -> Self {
        self.0.scale_by(factor, center)
    }

    pub fn push_pull(
        &self,
        face_id: crate::capability_registry::FaceId,
        distance: f32,
    ) -> Option<Self> {
        self.0.push_pull(face_id, distance)
    }

    pub fn push_pull_affordance(
        &self,
        face_id: crate::capability_registry::FaceId,
    ) -> PushPullAffordance {
        self.0.push_pull_affordance(face_id)
    }

    pub fn transform_parent(&self) -> Option<ElementId> {
        self.0.transform_parent()
    }

    pub fn property_fields(&self) -> Vec<PropertyFieldDef> {
        self.0.property_fields()
    }

    pub fn set_property_json(&self, property_name: &str, value: &Value) -> Result<Self, String> {
        self.0.set_property_json(property_name, value)
    }

    pub fn material_assignment(&self) -> Option<MaterialAssignment> {
        self.0.material_assignment()
    }

    pub fn set_material_assignment(
        &self,
        assignment: Option<MaterialAssignment>,
    ) -> Result<Self, String> {
        self.0.set_material_assignment(assignment)
    }

    pub fn subobject_display_overrides(&self) -> Option<SubobjectDisplayOverrides> {
        self.0.subobject_display_overrides()
    }

    pub fn set_subobject_display_overrides(
        &self,
        overrides: Option<SubobjectDisplayOverrides>,
    ) -> Result<Self, String> {
        self.0.set_subobject_display_overrides(overrides)
    }

    pub fn handles(&self) -> Vec<HandleInfo> {
        self.0.handles()
    }

    pub fn bounds(&self) -> Option<EntityBounds> {
        self.0.bounds()
    }

    pub fn to_json(&self) -> Value {
        self.0.to_json()
    }

    pub fn to_persisted_json(&self) -> Value {
        self.0.to_persisted_json()
    }

    pub fn apply_to(&self, world: &mut World) {
        self.0.apply_to(world);
    }

    pub fn apply_with_previous(&self, world: &mut World, previous: Option<&Self>) {
        self.0
            .apply_with_previous(world, previous.map(|snapshot| snapshot.0.as_ref()));
    }

    pub fn remove_from(&self, world: &mut World) {
        self.0.remove_from(world);
    }

    pub fn preview_transform(&self) -> Option<Transform> {
        self.0.preview_transform()
    }

    pub fn drag_handle(&self, handle_id: &str, cursor: Vec3) -> Option<Self> {
        self.0.drag_handle(handle_id, cursor)
    }

    pub fn draw_preview(&self, gizmos: &mut Gizmos, color: Color) {
        self.0.draw_preview(gizmos, color);
    }

    pub fn preview_line_count(&self) -> usize {
        self.0.preview_line_count()
    }

    pub fn sync_preview_entity(
        &self,
        world: &mut World,
        existing: Option<Entity>,
    ) -> Option<Entity> {
        self.0.sync_preview_entity(world, existing)
    }

    pub fn cleanup_preview_entity(&self, world: &mut World, preview_entity: Entity) {
        self.0.cleanup_preview_entity(world, preview_entity);
    }
}

/// Stream a deterministic typed encoding into the plan hash and byte counter.
/// In particular, never allocate a serde_json::Value for every mesh vertex.
pub fn snapshot_fingerprint(
    value: &impl serde::Serialize,
) -> Result<(blake3::Hash, usize), String> {
    struct Writer {
        hash: blake3::Hasher,
        bytes: usize,
    }
    impl std::io::Write for Writer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.hash.update(bytes);
            self.bytes += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = Writer {
        hash: blake3::Hasher::new(),
        bytes: 0,
    };
    // MessagePack emits many small writes per vertex. Feed full blocks to
    // BLAKE3 while preserving the exact byte stream and retained-byte count.
    {
        use std::io::Write;
        let mut buffered = std::io::BufWriter::new(&mut writer);
        value
            .serialize(&mut rmp_serde::Serializer::new(&mut buffered).with_struct_map())
            .map_err(|error| error.to_string())?;
        buffered.flush().map_err(|error| error.to_string())?;
    }
    Ok((writer.hash.finalize(), writer.bytes))
}
