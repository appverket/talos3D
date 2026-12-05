//! Domain-neutral horizontal levels (Storey Plan Workspace 2.1, ADR-066 §2).
//!
//! `talos3d-core` owns the generic *mechanism*; domains project their own
//! meaning on it (an architecture `Storey` adds finish-floor versus structural
//! elevation, a naval deck or mezzanine reuses the datum unchanged). Core
//! contains no room, storey, wall or slab semantics.
//!
//! # Model
//!
//! * [`LevelDatum`] is an authored entity (`level_datum`): a gravity-aligned
//!   horizontal reference plane with an elevation, an explicit ordering, plan
//!   cut metadata and an optional bounded footprint.
//! * [`LevelMembership`] is an authored *relation entity* (`level_membership`)
//!   with its own stable identity, in the same shape as `SemanticRelation`. It
//!   links one member entity to one datum with a [`LevelMembershipScope`]
//!   (resident / spanning / exceptional) and an explicit
//!   [`LevelMembershipProvenance`] (derived / authored / authored override).
//!
//! Membership is **never inferred on read**. Elevation analysis only ever
//! produces a *proposal* ([`plan_level_proposal`]) that is previewed and
//! applied like any other edit; a derived membership may be refreshed by a
//! later explicit analysis but an authored one is never overwritten.
//!
//! # Invariants (per member)
//!
//! 1. at most one membership per `(member, datum)` pair;
//! 2. at most one *resident* membership (the member's home level);
//! 3. exceptional membership carries a rationale; and
//! 4. derived provenance is never exceptional.
//!
//! Both endpoints must exist; a datum is never a member and a membership is
//! never a member.
//!
//! # Lifecycle
//!
//! Deleting a datum or a member cascades to the memberships that reference it
//! (a membership cannot outlive an endpoint), through the shared delete
//! pipeline so undo restores them in dependency order. Deleting a datum never
//! deletes its members.
//!
//! # Mutation
//!
//! Direct `create_entity` / `set_property` / `delete_entities` work through the
//! command pipeline. Semantic edits (assign / move / remove / propose) are
//! typed edit requests (`core.level_membership_*`) that capture an immutable
//! [`AuthoredEditPlan`](crate::plugins::authored_edit_plan::AuthoredEditPlan)
//! shared by every surface.
//!
//! No viewport presentation is provided here: a level is metadata until a
//! batched, measured presentation is designed under the performance rules.

use std::{
    any::Any,
    collections::{BTreeMap, BTreeSet},
};

use bevy::{ecs::world::EntityRef, prelude::*};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    authored_entity::{
        invalid_property_error, property_field, read_only_property_field, scalar_from_json,
        AuthoredEntity, BoxedEntity, EntityBounds, EntityScope, HandleInfo, HandleKind,
        OrientationSupport, PropertyFieldDef, PropertyValue, PropertyValueKind,
    },
    capability_registry::{AuthoredEntityFactory, CapabilityRegistry, ModelSummaryAccumulator},
    plugins::{
        authored_edit_plan::{modifiers::EditPlanDraft, PlanContext},
        commands::{
            despawn_by_element_id, find_entity_by_element_id, find_entity_by_element_id_readonly,
        },
        identity::{ElementId, ElementIdAllocator},
        modeling::dependency_graph::EntityDependencies,
    },
};

/// Registered authored entity type name of a [`LevelDatum`].
pub const LEVEL_DATUM_TYPE: &str = "level_datum";
/// Registered authored entity type name of a [`LevelMembership`].
pub const LEVEL_MEMBERSHIP_TYPE: &str = "level_membership";
/// Identity of the built-in elevation analysis recorded on derived memberships.
pub const ELEVATION_ANALYSIS_ID: &str = "level_elevation_bounds.v1";
/// Default vertical tolerance (world units) of the elevation analysis.
pub const DEFAULT_ELEVATION_TOLERANCE: f32 = 0.05;
/// Upper bound on assignments in one request or proposal.
pub const MAX_LEVEL_ASSIGNMENTS: usize = 2048;

/// Edit request: assign, move or update memberships.
pub const REQUEST_ASSIGN: &str = "core.level_membership_assign";
/// Edit request: remove memberships.
pub const REQUEST_REMOVE: &str = "core.level_membership_remove";
/// Edit request: propose derived memberships from elevation analysis.
pub const REQUEST_PROPOSE: &str = "core.level_membership_propose";

// ---------------------------------------------------------------------------
// Components
// ---------------------------------------------------------------------------

/// Plan footprint (world X, Z) bounding where a datum applies.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct LevelExtent {
    /// Minimum corner as `[x, z]`.
    pub min: [f32; 2],
    /// Maximum corner as `[x, z]`.
    pub max: [f32; 2],
}

impl LevelExtent {
    fn validate(&self) -> Result<(), String> {
        let finite = self.min.iter().chain(&self.max).all(|v| v.is_finite());
        if !finite || self.min[0] >= self.max[0] || self.min[1] >= self.max[1] {
            return Err("extent must have finite min < max on both axes ([x, z])".into());
        }
        Ok(())
    }

    fn contains(&self, x: f32, z: f32, margin: f32) -> bool {
        x >= self.min[0] - margin
            && x <= self.max[0] + margin
            && z >= self.min[1] - margin
            && z <= self.max[1] + margin
    }

    fn translated(&self, dx: f32, dz: f32) -> Self {
        Self {
            min: [self.min[0] + dx, self.min[1] + dz],
            max: [self.max[0] + dx, self.max[1] + dz],
        }
    }

    fn scaled(&self, factor_x: f32, factor_z: f32, center: [f32; 2]) -> Self {
        let map = |value: f32, factor: f32, origin: f32| origin + (value - origin) * factor;
        let (x0, x1) = (
            map(self.min[0], factor_x, center[0]),
            map(self.max[0], factor_x, center[0]),
        );
        let (z0, z1) = (
            map(self.min[1], factor_z, center[1]),
            map(self.max[1], factor_z, center[1]),
        );
        Self {
            min: [x0.min(x1), z0.min(z1)],
            max: [x0.max(x1), z0.max(z1)],
        }
    }
}

/// A gravity-aligned horizontal reference plane. Identity is the entity's
/// [`ElementId`]; the datum owns no geometry.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LevelDatum {
    /// Human-readable name.
    pub label: String,
    /// Free-form domain tag (`"storey"`, `"deck"`, `"mezzanine"`, ...). Core
    /// attaches no meaning to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// World elevation (Y) of the plane.
    pub elevation: f32,
    /// Explicit ordering for presentation and navigation; ties fall back to
    /// elevation. Not required to agree with elevation (decks, mezzanines).
    #[serde(default)]
    pub ordering: i32,
    /// Height of the plan cut plane above the datum, when specified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut_offset: Option<f32>,
    /// Depth below the cut plane that remains visible in plan, when specified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_depth: Option<f32>,
    /// Optional bounded plan footprint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extent: Option<LevelExtent>,
}

impl LevelDatum {
    /// Reject non-finite or inconsistent values.
    pub fn validate(&self) -> Result<(), String> {
        if !self.elevation.is_finite() {
            return Err("elevation must be a finite number".into());
        }
        if self.label.trim().is_empty() {
            return Err("label must not be empty".into());
        }
        if self.cut_offset.is_some_and(|v| !v.is_finite()) {
            return Err("cut_offset must be a finite number".into());
        }
        if self.view_depth.is_some_and(|v| !v.is_finite() || v < 0.0) {
            return Err("view_depth must be a finite, non-negative number".into());
        }
        self.extent.as_ref().map_or(Ok(()), LevelExtent::validate)
    }

    fn center(&self) -> Vec3 {
        match &self.extent {
            Some(e) => Vec3::new(
                (e.min[0] + e.max[0]) * 0.5,
                self.elevation,
                (e.min[1] + e.max[1]) * 0.5,
            ),
            None => Vec3::new(0.0, self.elevation, 0.0),
        }
    }

    fn applies_at(&self, x: f32, z: f32, margin: f32) -> bool {
        self.extent
            .as_ref()
            .is_none_or(|e| e.contains(x, z, margin))
    }
}

/// How a member relates to a datum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum LevelMembershipScope {
    /// The member's home level. At most one per member.
    #[default]
    Resident,
    /// The member extends through this level from its home level.
    Spanning,
    /// An explicit exception (hung, suspended, off-level); requires rationale.
    Exceptional,
}

impl LevelMembershipScope {
    fn as_str(self) -> &'static str {
        match self {
            Self::Resident => "resident",
            Self::Spanning => "spanning",
            Self::Exceptional => "exceptional",
        }
    }
}

/// Where a membership came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LevelMembershipProvenance {
    /// Proposed by explicit elevation analysis; may be refreshed by a later
    /// explicit analysis.
    Derived,
    /// Authored directly; never overwritten by analysis.
    #[default]
    Authored,
    /// An authored change to a derived membership; never overwritten.
    AuthoredOverride,
}

impl LevelMembershipProvenance {
    fn as_str(self) -> &'static str {
        match self {
            Self::Derived => "derived",
            Self::Authored => "authored",
            Self::AuthoredOverride => "authored_override",
        }
    }

    /// Whether analysis must leave this membership alone.
    #[must_use]
    pub const fn is_authored(self) -> bool {
        !matches!(self, Self::Derived)
    }

    /// Provenance after a person edits a membership of this provenance.
    fn after_authored_edit(self) -> Self {
        match self {
            Self::Derived => Self::AuthoredOverride,
            other => other,
        }
    }
}

/// Evidence recorded by the elevation analysis that proposed a membership.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LevelDerivation {
    /// Analysis identity ([`ELEVATION_ANALYSIS_ID`]).
    pub analysis: String,
    /// Lowest world Y of the member at analysis time.
    pub member_base: f32,
    /// Highest world Y of the member at analysis time.
    pub member_top: f32,
    /// Elevation of the datum at analysis time.
    pub datum_elevation: f32,
    /// Vertical tolerance used.
    pub tolerance: f32,
}

/// An explicit, provenance-bearing relation between a member and a datum.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LevelMembership {
    /// The contained entity.
    pub member: ElementId,
    /// The [`LevelDatum`] entity.
    pub datum: ElementId,
    /// Resident, spanning or exceptional.
    #[serde(default)]
    pub scope: LevelMembershipScope,
    /// Derived, authored or authored override.
    #[serde(default)]
    pub provenance: LevelMembershipProvenance,
    /// Optional domain role label (`"floor"`, `"enclosure"`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Why this membership exists; required for exceptional membership.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
    /// Analysis evidence, kept on an override as the record of what was proposed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derivation: Option<LevelDerivation>,
}

/// Validate the memberships of **one member** against the per-member invariants.
fn check_member_invariants<'a>(
    member: ElementId,
    memberships: impl IntoIterator<Item = &'a LevelMembership>,
) -> Result<(), String> {
    let mut datums = BTreeSet::new();
    let mut resident: Option<ElementId> = None;
    for m in memberships {
        if !datums.insert(m.datum) {
            return Err(format!(
                "member {} already has a membership in datum {}",
                member.0, m.datum.0
            ));
        }
        match m.scope {
            LevelMembershipScope::Resident => {
                if let Some(existing) = resident.replace(m.datum) {
                    return Err(format!(
                        "member {} would be resident in both datum {} and datum {}; assign \
                         resident membership to move it, or remove one first",
                        member.0, existing.0, m.datum.0
                    ));
                }
            }
            LevelMembershipScope::Exceptional => {
                if m.rationale.as_deref().is_none_or(|r| r.trim().is_empty()) {
                    return Err(format!(
                        "exceptional membership of member {} in datum {} requires a rationale",
                        member.0, m.datum.0
                    ));
                }
                if m.provenance == LevelMembershipProvenance::Derived {
                    return Err("exceptional membership cannot be derived".into());
                }
            }
            LevelMembershipScope::Spanning => {}
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// World index
// ---------------------------------------------------------------------------

/// Read-only view of every datum and membership, built on demand. Never
/// cached: authored components remain the single source of truth.
#[derive(Debug, Clone, Default)]
pub struct LevelIndex {
    /// Datums ordered by `(ordering, elevation, id)`.
    pub datums: Vec<(ElementId, LevelDatum)>,
    /// Memberships ordered by id.
    pub memberships: BTreeMap<ElementId, LevelMembership>,
}

impl LevelIndex {
    /// Collect datums and memberships from the world.
    #[must_use]
    pub fn from_world(world: &World) -> Self {
        let mut index = Self::default();
        if let Some(mut q) = world.try_query::<(&ElementId, &LevelDatum)>() {
            index
                .datums
                .extend(q.iter(world).map(|(id, d)| (*id, d.clone())));
        }
        if let Some(mut q) = world.try_query::<(&ElementId, &LevelMembership)>() {
            index
                .memberships
                .extend(q.iter(world).map(|(id, m)| (*id, m.clone())));
        }
        index.datums.sort_by(|(ia, a), (ib, b)| {
            a.ordering
                .cmp(&b.ordering)
                .then(a.elevation.total_cmp(&b.elevation))
                .then(ia.0.cmp(&ib.0))
        });
        index
    }

    /// The datum with this id.
    #[must_use]
    pub fn datum(&self, id: ElementId) -> Option<&LevelDatum> {
        self.datums.iter().find(|(d, _)| *d == id).map(|(_, d)| d)
    }

    /// Memberships of one member, in id order.
    pub fn memberships_of_member(
        &self,
        member: ElementId,
    ) -> impl Iterator<Item = (ElementId, &LevelMembership)> {
        self.memberships
            .iter()
            .filter(move |(_, m)| m.member == member)
            .map(|(id, m)| (*id, m))
    }

    /// Memberships in one datum, in id order.
    pub fn memberships_of_datum(
        &self,
        datum: ElementId,
    ) -> impl Iterator<Item = (ElementId, &LevelMembership)> {
        self.memberships
            .iter()
            .filter(move |(_, m)| m.datum == datum)
            .map(|(id, m)| (*id, m))
    }

    /// The home level of a member, if it has one.
    #[must_use]
    pub fn resident_of(&self, member: ElementId) -> Option<(ElementId, &LevelMembership)> {
        self.memberships_of_member(member)
            .find(|(_, m)| m.scope == LevelMembershipScope::Resident)
    }
}

fn is_datum(world: &World, id: ElementId) -> bool {
    find_entity_by_element_id_readonly(world, id)
        .is_some_and(|entity| world.get::<LevelDatum>(entity).is_some())
}

/// A valid member exists and is neither a datum, a membership nor a relation.
fn check_member_candidate(world: &World, id: ElementId) -> Result<(), String> {
    let entity = find_entity_by_element_id_readonly(world, id)
        .ok_or_else(|| format!("member {} does not exist", id.0))?;
    let entity_ref = world.entity(entity);
    if entity_ref.contains::<LevelDatum>()
        || entity_ref.contains::<LevelMembership>()
        || entity_ref.contains::<crate::plugins::modeling::assembly::SemanticRelation>()
    {
        return Err(format!(
            "entity {} cannot be a level member (datums, memberships and relations are not contained)",
            id.0
        ));
    }
    Ok(())
}

fn check_endpoints(world: &World, member: ElementId, datum: ElementId) -> Result<(), String> {
    check_member_candidate(world, member)?;
    if !is_datum(world, datum) {
        return Err(format!("{} is not a level_datum", datum.0));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Snapshots
// ---------------------------------------------------------------------------

/// Authored snapshot of a [`LevelDatum`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LevelDatumSnapshot {
    /// Entity identity.
    pub element_id: ElementId,
    /// Authored datum state.
    pub datum: LevelDatum,
}

impl From<LevelDatumSnapshot> for BoxedEntity {
    fn from(snapshot: LevelDatumSnapshot) -> Self {
        Self(Box::new(snapshot))
    }
}

fn text_json<T: serde::de::DeserializeOwned>(value: &Value, what: &str) -> Result<T, String> {
    let parsed = match value.as_str() {
        Some(text) => serde_json::from_str(text).map_err(|e| e.to_string())?,
        None => value.clone(),
    };
    serde_json::from_value(parsed).map_err(|e| format!("{what} is invalid: {e}"))
}

fn optional_text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn optional_scalar(value: &Value) -> Result<Option<f32>, String> {
    if value.is_null() {
        return Ok(None);
    }
    scalar_from_json(value).map(Some)
}

impl AuthoredEntity for LevelDatumSnapshot {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn type_name(&self) -> &'static str {
        LEVEL_DATUM_TYPE
    }

    fn creation_label(&self) -> Option<&'static str> {
        Some("Create level datum")
    }

    fn element_id(&self) -> ElementId {
        self.element_id
    }

    fn label(&self) -> String {
        self.datum.label.clone()
    }

    fn center(&self) -> Vec3 {
        self.datum.center()
    }

    /// A datum is gravity-aligned. Its elevation is invariant under rotation
    /// about the vertical axis, so an unbounded datum honours any rigid
    /// rotation; a bounded axis-aligned footprint cannot be rotated rigidly.
    fn orientation_support(&self) -> OrientationSupport {
        if self.datum.extent.is_some() {
            OrientationSupport::Unsupported
        } else {
            OrientationSupport::Honored
        }
    }

    fn translate_by(&self, delta: Vec3) -> BoxedEntity {
        let mut s = self.clone();
        s.datum.elevation += delta.y;
        s.datum.extent = s.datum.extent.map(|e| e.translated(delta.x, delta.z));
        s.into()
    }

    fn rotate_by(&self, _rotation: Quat) -> BoxedEntity {
        self.clone().into()
    }

    fn scale_by(&self, factor: Vec3, center: Vec3) -> BoxedEntity {
        let mut s = self.clone();
        s.datum.elevation = center.y + (s.datum.elevation - center.y) * factor.y;
        let vertical = factor.y.abs();
        s.datum.cut_offset = s.datum.cut_offset.map(|v| v * vertical);
        s.datum.view_depth = s.datum.view_depth.map(|v| v * vertical);
        s.datum.extent = s
            .datum
            .extent
            .map(|e| e.scaled(factor.x, factor.z, [center.x, center.z]));
        s.into()
    }

    fn property_fields(&self) -> Vec<PropertyFieldDef> {
        let d = &self.datum;
        vec![
            property_field(
                "label",
                PropertyValueKind::Text,
                Some(PropertyValue::Text(d.label.clone())),
            ),
            property_field(
                "kind",
                PropertyValueKind::Text,
                Some(PropertyValue::Text(d.kind.clone().unwrap_or_default())),
            ),
            property_field(
                "elevation",
                PropertyValueKind::Scalar,
                Some(PropertyValue::Scalar(d.elevation)),
            ),
            property_field(
                "ordering",
                PropertyValueKind::Scalar,
                Some(PropertyValue::Scalar(d.ordering as f32)),
            ),
            property_field(
                "cut_offset",
                PropertyValueKind::Scalar,
                d.cut_offset.map(PropertyValue::Scalar),
            ),
            property_field(
                "view_depth",
                PropertyValueKind::Scalar,
                d.view_depth.map(PropertyValue::Scalar),
            ),
            property_field(
                "extent",
                PropertyValueKind::Text,
                Some(PropertyValue::Text(
                    d.extent
                        .as_ref()
                        .and_then(|e| serde_json::to_string(e).ok())
                        .unwrap_or_default(),
                )),
            ),
        ]
    }

    fn set_property_json(&self, property_name: &str, value: &Value) -> Result<BoxedEntity, String> {
        let mut s = self.clone();
        let d = &mut s.datum;
        match property_name {
            "label" => d.label = optional_text(value).ok_or("label must not be empty")?,
            "kind" => d.kind = optional_text(value),
            "elevation" => d.elevation = scalar_from_json(value)?,
            "ordering" => {
                d.ordering = value
                    .as_i64()
                    .or_else(|| value.as_f64().map(|v| v.round() as i64))
                    .and_then(|v| i32::try_from(v).ok())
                    .ok_or("ordering must be an integer")?;
            }
            "cut_offset" => d.cut_offset = optional_scalar(value)?,
            "view_depth" => d.view_depth = optional_scalar(value)?,
            "extent" => {
                d.extent = if value.is_null() || value.as_str().is_some_and(str::is_empty) {
                    None
                } else {
                    Some(text_json::<LevelExtent>(value, "extent")?)
                };
            }
            _ => {
                return Err(invalid_property_error(
                    LEVEL_DATUM_TYPE,
                    &[
                        "label",
                        "kind",
                        "elevation",
                        "ordering",
                        "cut_offset",
                        "view_depth",
                        "extent",
                    ],
                ))
            }
        }
        s.datum.validate()?;
        Ok(s.into())
    }

    fn handles(&self) -> Vec<HandleInfo> {
        let d = &self.datum;
        let c = d.center();
        let mut handles = vec![HandleInfo {
            id: "elevation".to_string(),
            position: c,
            kind: HandleKind::Center,
            label: "Level elevation".to_string(),
        }];
        if let Some(e) = &d.extent {
            for (id, label, x, z) in [
                ("extent_min", "Footprint minimum corner", e.min[0], e.min[1]),
                ("extent_max", "Footprint maximum corner", e.max[0], e.max[1]),
            ] {
                handles.push(HandleInfo {
                    id: id.to_string(),
                    position: Vec3::new(x, d.elevation, z),
                    kind: HandleKind::Vertex,
                    label: label.to_string(),
                });
            }
        }
        handles
    }

    fn drag_handle(&self, handle_id: &str, cursor: Vec3) -> Option<BoxedEntity> {
        let mut s = self.clone();
        match (handle_id, s.datum.extent.as_mut()) {
            ("elevation", _) => s.datum.elevation = cursor.y,
            ("extent_min", Some(e)) => e.min = [cursor.x, cursor.z],
            ("extent_max", Some(e)) => e.max = [cursor.x, cursor.z],
            _ => return None,
        }
        s.datum.validate().ok()?;
        Some(s.into())
    }

    fn bounds(&self) -> Option<EntityBounds> {
        let d = &self.datum;
        d.extent.as_ref().map(|e| EntityBounds {
            min: Vec3::new(e.min[0], d.elevation, e.min[1]),
            max: Vec3::new(e.max[0], d.elevation, e.max[1]),
        })
    }

    fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    fn apply_to(&self, world: &mut World) {
        match find_entity_by_element_id(world, self.element_id) {
            Some(entity) => {
                world.entity_mut(entity).insert(self.datum.clone());
            }
            None => {
                world.spawn((self.element_id, self.datum.clone()));
            }
        }
    }

    fn remove_from(&self, world: &mut World) {
        despawn_by_element_id(world, self.element_id);
    }

    fn isolated_snapshot_preview(&self) -> bool {
        true
    }

    fn draw_preview(&self, _gizmos: &mut Gizmos, _color: Color) {}

    fn box_clone(&self) -> BoxedEntity {
        self.clone().into()
    }

    fn eq_snapshot(&self, other: &dyn AuthoredEntity) -> bool {
        other
            .as_any()
            .downcast_ref::<Self>()
            .is_some_and(|other| self == other)
    }
}

/// Authored snapshot of a [`LevelMembership`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LevelMembershipSnapshot {
    /// Entity identity of the membership itself.
    pub element_id: ElementId,
    /// Authored membership state.
    pub membership: LevelMembership,
}

impl From<LevelMembershipSnapshot> for BoxedEntity {
    fn from(snapshot: LevelMembershipSnapshot) -> Self {
        Self(Box::new(snapshot))
    }
}

impl AuthoredEntity for LevelMembershipSnapshot {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn type_name(&self) -> &'static str {
        LEVEL_MEMBERSHIP_TYPE
    }

    fn creation_label(&self) -> Option<&'static str> {
        Some("Create level membership")
    }

    fn element_id(&self) -> ElementId {
        self.element_id
    }

    fn label(&self) -> String {
        let m = &self.membership;
        format!(
            "{} level membership ({} in {})",
            m.scope.as_str(),
            m.member.0,
            m.datum.0
        )
    }

    fn center(&self) -> Vec3 {
        Vec3::ZERO
    }

    /// A membership owns no pose: its endpoints are transformed as their own
    /// snapshots.
    fn orientation_support(&self) -> OrientationSupport {
        OrientationSupport::Derived
    }

    fn translate_by(&self, _delta: Vec3) -> BoxedEntity {
        self.clone().into()
    }

    fn rotate_by(&self, _rotation: Quat) -> BoxedEntity {
        self.clone().into()
    }

    fn scale_by(&self, _factor: Vec3, _center: Vec3) -> BoxedEntity {
        self.clone().into()
    }

    fn property_fields(&self) -> Vec<PropertyFieldDef> {
        let m = &self.membership;
        let text = |name, label, value: String| {
            read_only_property_field(
                name,
                label,
                PropertyValueKind::Text,
                Some(PropertyValue::Text(value)),
            )
        };
        vec![
            text("member", "member", m.member.0.to_string()),
            text("datum", "datum", m.datum.0.to_string()),
            text("scope", "scope", m.scope.as_str().to_string()),
            text(
                "provenance",
                "provenance",
                m.provenance.as_str().to_string(),
            ),
            property_field(
                "role",
                PropertyValueKind::Text,
                Some(PropertyValue::Text(m.role.clone().unwrap_or_default())),
            ),
            property_field(
                "rationale",
                PropertyValueKind::Text,
                Some(PropertyValue::Text(m.rationale.clone().unwrap_or_default())),
            ),
        ]
    }

    /// Editing the descriptive fields of a derived membership is an authored
    /// act: it becomes an authored override that analysis will not touch.
    /// Scope and endpoints change through `core.level_membership_assign`.
    fn set_property_json(&self, property_name: &str, value: &Value) -> Result<BoxedEntity, String> {
        let mut s = self.clone();
        let m = &mut s.membership;
        match property_name {
            "role" => m.role = optional_text(value),
            "rationale" => m.rationale = optional_text(value),
            "member" | "datum" | "scope" | "provenance" => {
                return Err(format!(
                    "{property_name} is read-only; change membership with the \
                     {REQUEST_ASSIGN} edit request"
                ))
            }
            _ => {
                return Err(invalid_property_error(
                    LEVEL_MEMBERSHIP_TYPE,
                    &["role", "rationale"],
                ))
            }
        }
        m.provenance = m.provenance.after_authored_edit();
        check_member_invariants(m.member, [&*m])?;
        Ok(s.into())
    }

    fn handles(&self) -> Vec<HandleInfo> {
        Vec::new()
    }

    fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    fn apply_to(&self, world: &mut World) {
        match find_entity_by_element_id(world, self.element_id) {
            Some(entity) => {
                world.entity_mut(entity).insert(self.membership.clone());
            }
            None => {
                world.spawn((self.element_id, self.membership.clone()));
            }
        }
    }

    fn remove_from(&self, world: &mut World) {
        despawn_by_element_id(world, self.element_id);
    }

    fn isolated_snapshot_preview(&self) -> bool {
        true
    }

    fn draw_preview(&self, _gizmos: &mut Gizmos, _color: Color) {}

    fn box_clone(&self) -> BoxedEntity {
        self.clone().into()
    }

    fn eq_snapshot(&self, other: &dyn AuthoredEntity) -> bool {
        other
            .as_any()
            .downcast_ref::<Self>()
            .is_some_and(|other| self == other)
    }
}

// ---------------------------------------------------------------------------
// Factories (create / persist / delete cascade)
// ---------------------------------------------------------------------------

/// `create_entity` request for a `level_datum`.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LevelDatumCreateRequest {
    /// Must be `"level_datum"`.
    #[serde(rename = "type", default)]
    pub entity_type: Option<String>,
    /// Human-readable name (alias `name`).
    #[serde(alias = "name")]
    pub label: Option<String>,
    /// Free-form domain tag.
    pub kind: Option<String>,
    /// World elevation (Y) of the plane.
    pub elevation: f32,
    /// Explicit ordering; defaults to 0 (ties fall back to elevation).
    #[serde(default)]
    pub ordering: i32,
    /// Plan cut plane height above the datum.
    pub cut_offset: Option<f32>,
    /// Visible depth below the cut plane.
    pub view_depth: Option<f32>,
    /// Optional plan footprint `{min:[x,z], max:[x,z]}`.
    pub extent: Option<LevelExtent>,
}

/// Factory for `level_datum` entities.
pub struct LevelDatumFactory;

impl AuthoredEntityFactory for LevelDatumFactory {
    fn type_name(&self) -> &'static str {
        LEVEL_DATUM_TYPE
    }

    fn creation_schema(&self) -> Option<Value> {
        #[cfg(feature = "model-api")]
        {
            serde_json::to_value(schemars::schema_for!(LevelDatumCreateRequest)).ok()
        }
        #[cfg(not(feature = "model-api"))]
        {
            None
        }
    }

    fn capture_snapshot(&self, entity_ref: &EntityRef, _world: &World) -> Option<BoxedEntity> {
        Some(
            LevelDatumSnapshot {
                element_id: *entity_ref.get::<ElementId>()?,
                datum: entity_ref.get::<LevelDatum>()?.clone(),
            }
            .into(),
        )
    }

    fn from_persisted_json(&self, data: &Value) -> Result<BoxedEntity, String> {
        let snapshot: LevelDatumSnapshot =
            serde_json::from_value(data.clone()).map_err(|e| e.to_string())?;
        snapshot.datum.validate()?;
        Ok(snapshot.into())
    }

    fn from_create_request(&self, world: &World, request: &Value) -> Result<BoxedEntity, String> {
        let request: LevelDatumCreateRequest = serde_json::from_value(request.clone())
            .map_err(|e| format!("Invalid level_datum request: {e}"))?;
        let datum = LevelDatum {
            label: request.label.unwrap_or_else(|| "Level".to_string()),
            kind: request.kind.filter(|k| !k.trim().is_empty()),
            elevation: request.elevation,
            ordering: request.ordering,
            cut_offset: request.cut_offset,
            view_depth: request.view_depth,
            extent: request.extent,
        };
        datum.validate()?;
        Ok(LevelDatumSnapshot {
            element_id: world
                .get_resource::<ElementIdAllocator>()
                .ok_or("ElementIdAllocator not available")?
                .next_id(),
            datum,
        }
        .into())
    }

    fn contribute_model_summary(&self, world: &World, summary: &mut ModelSummaryAccumulator) {
        count_into(
            world,
            summary,
            |q: &LevelDatum| q.elevation.is_finite(),
            LEVEL_DATUM_TYPE,
        );
    }
}

fn count_into<C: Component>(
    world: &World,
    summary: &mut ModelSummaryAccumulator,
    keep: impl Fn(&C) -> bool,
    type_name: &str,
) {
    let Some(mut q) = world.try_query::<&C>() else {
        return;
    };
    let n = q.iter(world).filter(|c| keep(c)).count();
    if n > 0 {
        *summary
            .entity_counts
            .entry(type_name.to_string())
            .or_default() += n;
    }
}

/// `create_entity` request for a `level_membership` (always authored).
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LevelMembershipCreateRequest {
    /// Must be `"level_membership"`.
    #[serde(rename = "type", default)]
    pub entity_type: Option<String>,
    /// ElementId of the contained entity.
    pub member: u64,
    /// ElementId of the `level_datum`.
    pub datum: u64,
    /// `resident` (default), `spanning` or `exceptional`.
    #[serde(default)]
    pub scope: LevelMembershipScope,
    /// Optional domain role label.
    pub role: Option<String>,
    /// Required for `exceptional`.
    pub rationale: Option<String>,
}

/// Factory for `level_membership` relation entities.
pub struct LevelMembershipFactory;

impl AuthoredEntityFactory for LevelMembershipFactory {
    fn type_name(&self) -> &'static str {
        LEVEL_MEMBERSHIP_TYPE
    }

    fn creation_schema(&self) -> Option<Value> {
        #[cfg(feature = "model-api")]
        {
            serde_json::to_value(schemars::schema_for!(LevelMembershipCreateRequest)).ok()
        }
        #[cfg(not(feature = "model-api"))]
        {
            None
        }
    }

    fn capture_snapshot(&self, entity_ref: &EntityRef, _world: &World) -> Option<BoxedEntity> {
        Some(
            LevelMembershipSnapshot {
                element_id: *entity_ref.get::<ElementId>()?,
                membership: entity_ref.get::<LevelMembership>()?.clone(),
            }
            .into(),
        )
    }

    fn from_persisted_json(&self, data: &Value) -> Result<BoxedEntity, String> {
        let snapshot: LevelMembershipSnapshot =
            serde_json::from_value(data.clone()).map_err(|e| e.to_string())?;
        check_member_invariants(snapshot.membership.member, [&snapshot.membership])?;
        Ok(snapshot.into())
    }

    fn from_create_request(&self, world: &World, request: &Value) -> Result<BoxedEntity, String> {
        let request: LevelMembershipCreateRequest = serde_json::from_value(request.clone())
            .map_err(|e| format!("Invalid level_membership request: {e}"))?;
        let membership = LevelMembership {
            member: ElementId(request.member),
            datum: ElementId(request.datum),
            scope: request.scope,
            provenance: LevelMembershipProvenance::Authored,
            role: request
                .role
                .as_deref()
                .and_then(|r| optional_text(&json!(r))),
            rationale: request
                .rationale
                .as_deref()
                .and_then(|r| optional_text(&json!(r))),
            derivation: None,
        };
        check_endpoints(world, membership.member, membership.datum)?;
        let index = LevelIndex::from_world(world);
        check_member_invariants(
            membership.member,
            index
                .memberships_of_member(membership.member)
                .map(|(_, m)| m)
                .chain([&membership]),
        )?;
        Ok(LevelMembershipSnapshot {
            element_id: world
                .get_resource::<ElementIdAllocator>()
                .ok_or("ElementIdAllocator not available")?
                .next_id(),
            membership,
        }
        .into())
    }

    fn contribute_model_summary(&self, world: &World, summary: &mut ModelSummaryAccumulator) {
        count_into(
            world,
            summary,
            |_: &LevelMembership| true,
            LEVEL_MEMBERSHIP_TYPE,
        );
    }

    /// A membership cannot outlive its member or its datum. Deleting a datum
    /// removes only its memberships, never its members.
    fn collect_delete_dependencies(
        &self,
        world: &World,
        requested_ids: &[ElementId],
        out: &mut Vec<ElementId>,
    ) {
        let Some(mut q) = world.try_query::<(&ElementId, &LevelMembership)>() else {
            return;
        };
        for (id, m) in q.iter(world) {
            if (requested_ids.contains(&m.member) || requested_ids.contains(&m.datum))
                && !out.contains(id)
            {
                out.push(*id);
            }
        }
    }

    fn dependency_edges(&self, world: &World, entity: Entity) -> EntityDependencies {
        world
            .get::<LevelMembership>(entity)
            .map_or_else(EntityDependencies::empty, |m| {
                EntityDependencies::empty()
                    .with_edge(m.member, "level_member")
                    .with_edge(m.datum, "level_datum")
            })
    }
}

// ---------------------------------------------------------------------------
// Edit planning (shared by MCP, UI and any other surface)
// ---------------------------------------------------------------------------

/// One requested membership.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LevelAssignment {
    /// ElementId of the contained entity.
    pub member: u64,
    /// ElementId of the target `level_datum`.
    pub datum: u64,
    /// `resident` (default), `spanning` or `exceptional`.
    #[serde(default)]
    pub scope: LevelMembershipScope,
    /// Domain role label; omit to keep, empty string to clear.
    pub role: Option<String>,
    /// Rationale; omit to keep, empty string to clear. Required for `exceptional`.
    pub rationale: Option<String>,
}

/// `core.level_membership_assign` input.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LevelAssignRequest {
    /// 1..=2048 assignments. A resident assignment to a different datum moves
    /// the member's existing resident membership (same membership id).
    pub assignments: Vec<LevelAssignment>,
}

/// `core.level_membership_remove` input. At least one selector is required;
/// selectors intersect.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LevelRemoveRequest {
    /// Membership ElementIds to remove.
    #[serde(default)]
    pub membership_ids: Vec<u64>,
    /// Remove memberships of this member.
    pub member: Option<u64>,
    /// Remove memberships in this datum.
    pub datum: Option<u64>,
}

/// `core.level_membership_propose` input.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LevelProposeRequest {
    /// Datums to analyse against; empty means every datum.
    #[serde(default)]
    pub datums: Vec<u64>,
    /// Members to analyse; empty means every authored entity with bounds.
    #[serde(default)]
    pub members: Vec<u64>,
    /// Vertical tolerance in world units (default 0.05).
    pub tolerance: Option<f32>,
    /// Also propose spanning memberships for levels a member passes through
    /// (default true).
    #[serde(default = "yes")]
    pub spanning: bool,
}

const fn yes() -> bool {
    true
}

/// Working copy of the memberships while a plan is assembled. Mutations are
/// recorded here and diffed into before/after snapshots only at the end, so
/// assign, remove and propose share one validation and snapshot path.
struct Working<'a> {
    world: &'a World,
    original: BTreeMap<ElementId, LevelMembership>,
    current: BTreeMap<ElementId, LevelMembership>,
    touched: BTreeSet<ElementId>,
    findings: Vec<String>,
    impacts: Vec<String>,
}

impl<'a> Working<'a> {
    fn new(world: &'a World) -> Self {
        let original = LevelIndex::from_world(world).memberships;
        Self {
            world,
            current: original.clone(),
            original,
            touched: BTreeSet::new(),
            findings: Vec::new(),
            impacts: Vec::new(),
        }
    }

    fn of_member(&self, member: ElementId) -> Vec<(ElementId, LevelMembership)> {
        self.current
            .iter()
            .filter(|(_, m)| m.member == member)
            .map(|(id, m)| (*id, m.clone()))
            .collect()
    }

    fn find(&self, member: ElementId, datum: ElementId) -> Option<(ElementId, LevelMembership)> {
        self.of_member(member)
            .into_iter()
            .find(|(_, m)| m.datum == datum)
    }

    fn resident(&self, member: ElementId) -> Option<(ElementId, LevelMembership)> {
        self.of_member(member)
            .into_iter()
            .find(|(_, m)| m.scope == LevelMembershipScope::Resident)
    }

    fn put(&mut self, id: ElementId, membership: LevelMembership) {
        self.touched.insert(id);
        self.current.insert(id, membership);
    }

    fn remove(&mut self, id: ElementId) {
        self.touched.insert(id);
        self.current.remove(&id);
    }

    fn new_id(&self) -> Result<ElementId, String> {
        Ok(self
            .world
            .get_resource::<ElementIdAllocator>()
            .ok_or("ElementIdAllocator not available")?
            .next_id())
    }

    /// Authored assignment: add, update or move, preserving identity.
    fn assign(&mut self, a: &LevelAssignment) -> Result<(), String> {
        let (member, datum) = (ElementId(a.member), ElementId(a.datum));
        check_endpoints(self.world, member, datum)?;
        let apply_text = |current: &mut Option<String>, requested: &Option<String>| {
            if let Some(text) = requested {
                *current = optional_text(&json!(text));
            }
        };
        let other_resident = (a.scope == LevelMembershipScope::Resident)
            .then(|| self.resident(member))
            .flatten()
            .filter(|(_, m)| m.datum != datum);
        match (self.find(member, datum), other_resident) {
            (Some((id, mut m)), None) => {
                m.scope = a.scope;
                apply_text(&mut m.role, &a.role);
                apply_text(&mut m.rationale, &a.rationale);
                m.provenance = m.provenance.after_authored_edit();
                self.put(id, m);
            }
            (Some(_), Some((_, resident))) => {
                return Err(format!(
                    "member {} already has a spanning/exceptional membership in datum {} and is \
                     resident in datum {}; remove one first",
                    member.0, datum.0, resident.datum.0
                ))
            }
            (None, Some((id, mut m))) => {
                self.impacts.push(format!(
                    "member {} moves from datum {} to datum {} (membership {} keeps its identity)",
                    member.0, m.datum.0, datum.0, id.0
                ));
                m.datum = datum;
                apply_text(&mut m.role, &a.role);
                apply_text(&mut m.rationale, &a.rationale);
                m.provenance = m.provenance.after_authored_edit();
                self.put(id, m);
            }
            (None, None) => {
                let id = self.new_id()?;
                let mut m = LevelMembership {
                    member,
                    datum,
                    scope: a.scope,
                    provenance: LevelMembershipProvenance::Authored,
                    role: None,
                    rationale: None,
                    derivation: None,
                };
                apply_text(&mut m.role, &a.role);
                apply_text(&mut m.rationale, &a.rationale);
                self.put(id, m);
            }
        }
        Ok(())
    }

    /// Validate touched members and diff into a draft.
    fn into_draft(
        self,
        request_kind: &str,
        intent: &str,
        mut assumptions: Vec<String>,
    ) -> Result<EditPlanDraft, String> {
        let touched_members: BTreeSet<ElementId> = self
            .touched
            .iter()
            .flat_map(|id| [self.original.get(id), self.current.get(id)])
            .flatten()
            .map(|m| m.member)
            .collect();
        for member in touched_members {
            check_member_invariants(member, self.current.values().filter(|m| m.member == member))?;
        }
        let (mut before, mut after) = (Vec::new(), Vec::new());
        let snapshot = |id: ElementId, membership: &LevelMembership| -> BoxedEntity {
            LevelMembershipSnapshot {
                element_id: id,
                membership: membership.clone(),
            }
            .into()
        };
        for id in &self.touched {
            let (old, new) = (self.original.get(id), self.current.get(id));
            if old == new {
                continue;
            }
            before.extend(old.map(|m| snapshot(*id, m)));
            after.extend(new.map(|m| snapshot(*id, m)));
        }
        if before.is_empty() && after.is_empty() {
            return Err(format!(
                "No level membership changes result from this request{}",
                if self.findings.is_empty() {
                    String::new()
                } else {
                    format!(": {}", self.findings.join("; "))
                }
            ));
        }
        assumptions.push(
            "Level membership is an explicit relation; it is never re-inferred on read".into(),
        );
        Ok(EditPlanDraft {
            source_artifacts: Vec::new(),
            context: PlanContext {
                planner_id: request_kind.into(),
                planner_version: 1,
                request_kind: request_kind.into(),
                mutation_scope: "level memberships".into(),
                intent: intent.into(),
                assumptions,
                findings: self.findings,
                derived_impacts: self.impacts,
                ..Default::default()
            },
            before,
            after,
            semantic_intents: Default::default(),
        })
    }
}

fn check_batch<T>(items: &[T], what: &str) -> Result<(), String> {
    if items.is_empty() || items.len() > MAX_LEVEL_ASSIGNMENTS {
        return Err(format!(
            "Supply between 1 and {MAX_LEVEL_ASSIGNMENTS} {what}"
        ));
    }
    Ok(())
}

/// Plan authored membership assignments (add, update, move).
pub fn plan_level_assignments(
    world: &World,
    request: LevelAssignRequest,
) -> Result<EditPlanDraft, String> {
    check_batch(&request.assignments, "assignments")?;
    let mut working = Working::new(world);
    for assignment in &request.assignments {
        working.assign(assignment)?;
    }
    working.into_draft(
        REQUEST_ASSIGN,
        "Assign entities to level datums",
        vec!["Assigning a derived membership makes it an authored override".into()],
    )
}

/// Plan removal of memberships. Members and datums are never removed.
pub fn plan_level_removal(
    world: &World,
    request: LevelRemoveRequest,
) -> Result<EditPlanDraft, String> {
    if request.membership_ids.is_empty() && request.member.is_none() && request.datum.is_none() {
        return Err("Supply membership_ids, member or datum".into());
    }
    let mut working = Working::new(world);
    for id in &request.membership_ids {
        if !working.current.contains_key(&ElementId(*id)) {
            return Err(format!("{id} is not a level_membership"));
        }
    }
    let selected: Vec<ElementId> = working
        .current
        .iter()
        .filter(|(id, m)| {
            (request.membership_ids.is_empty() || request.membership_ids.contains(&id.0))
                && request.member.is_none_or(|v| v == m.member.0)
                && request.datum.is_none_or(|v| v == m.datum.0)
        })
        .map(|(id, _)| *id)
        .collect();
    if selected.len() > MAX_LEVEL_ASSIGNMENTS {
        return Err(format!(
            "At most {MAX_LEVEL_ASSIGNMENTS} memberships per request"
        ));
    }
    for id in selected {
        working.remove(id);
    }
    working.into_draft(
        REQUEST_REMOVE,
        "Remove level memberships",
        vec!["Members and datums are unchanged".into()],
    )
}

/// Levels a member belongs to according to elevation, from its world bounds.
///
/// `datums` must be sorted by ascending elevation. The resident level is the
/// highest applicable datum at or below the member's base (within
/// `tolerance`); when `spanning`, each higher applicable datum strictly inside
/// the member's vertical extent is spanning. Datums with a bounded extent
/// apply only where the member's plan centre lies inside it.
#[must_use]
pub fn analyse_member_levels(
    datums: &[(ElementId, &LevelDatum)],
    bounds: &EntityBounds,
    tolerance: f32,
    spanning: bool,
) -> Vec<(ElementId, LevelMembershipScope, LevelDerivation)> {
    let centre = (bounds.min + bounds.max) * 0.5;
    let applicable: Vec<_> = datums
        .iter()
        .filter(|(_, d)| d.applies_at(centre.x, centre.z, tolerance))
        .collect();
    let derivation = |d: &LevelDatum| LevelDerivation {
        analysis: ELEVATION_ANALYSIS_ID.into(),
        member_base: bounds.min.y,
        member_top: bounds.max.y,
        datum_elevation: d.elevation,
        tolerance,
    };
    let Some(home) = applicable
        .iter()
        .rposition(|(_, d)| d.elevation <= bounds.min.y + tolerance)
    else {
        return Vec::new();
    };
    let (home_id, home_datum) = *applicable[home];
    let mut out = vec![(
        home_id,
        LevelMembershipScope::Resident,
        derivation(home_datum),
    )];
    if spanning {
        out.extend(
            applicable[home + 1..]
                .iter()
                .filter(|(_, d)| d.elevation < bounds.max.y - tolerance)
                .map(|(id, d)| (*id, LevelMembershipScope::Spanning, derivation(d))),
        );
    }
    out
}

/// Entity types that are not spatial members of a level.
const NON_MEMBER_TYPES: &[&str] = &[
    LEVEL_DATUM_TYPE,
    LEVEL_MEMBERSHIP_TYPE,
    "semantic_relation",
    "semantic_assembly",
    "guide_line",
    "dimension_line",
    "scene_light",
];

/// Authored members with world bounds, by id. One pass over the model; this is
/// a request-time analysis, never a per-frame path.
fn member_bounds(world: &World, only: &[u64]) -> Result<BTreeMap<ElementId, EntityBounds>, String> {
    let registry = world.resource::<CapabilityRegistry>();
    let mut bounds = BTreeMap::new();
    let Some(mut q) = world.try_query::<EntityRef>() else {
        return Ok(bounds);
    };
    for entity_ref in q.iter(world) {
        let Some(snapshot) = registry.capture_user_facing_snapshot(&entity_ref, world) else {
            continue;
        };
        if snapshot.scope() != EntityScope::AuthoredModel
            || NON_MEMBER_TYPES.contains(&snapshot.type_name())
            || (!only.is_empty() && !only.contains(&snapshot.element_id().0))
        {
            continue;
        }
        if let Some(b) = snapshot.0.bounds() {
            bounds.insert(snapshot.element_id(), b);
        }
    }
    if let Some(missing) = only
        .iter()
        .find(|id| !bounds.contains_key(&ElementId(**id)))
    {
        return Err(format!(
            "member {missing} is not an authored entity with bounds that can be analysed"
        ));
    }
    Ok(bounds)
}

/// Plan derived memberships from elevation analysis. Authored memberships are
/// never changed: a member with an authored resident level is skipped
/// entirely, and an authored membership in a datum is kept as it is. Derived
/// memberships of analysed members are created, refreshed, retargeted
/// (identity preserved) or removed when they no longer hold.
pub fn plan_level_proposal(
    world: &World,
    request: LevelProposeRequest,
) -> Result<EditPlanDraft, String> {
    let tolerance = request.tolerance.unwrap_or(DEFAULT_ELEVATION_TOLERANCE);
    if !tolerance.is_finite() || tolerance < 0.0 {
        return Err("tolerance must be a finite, non-negative number".into());
    }
    let index = LevelIndex::from_world(world);
    let mut datums: Vec<(ElementId, &LevelDatum)> = index
        .datums
        .iter()
        .filter(|(id, _)| request.datums.is_empty() || request.datums.contains(&id.0))
        .map(|(id, d)| (*id, d))
        .collect();
    if let Some(missing) = request
        .datums
        .iter()
        .find(|id| !datums.iter().any(|(d, _)| d.0 == **id))
    {
        return Err(format!("{missing} is not a level_datum"));
    }
    if datums.is_empty() {
        return Err("No level datums exist; create one with create_entity type level_datum".into());
    }
    datums.sort_by(|(ia, a), (ib, b)| a.elevation.total_cmp(&b.elevation).then(ia.0.cmp(&ib.0)));
    let analysed: BTreeSet<ElementId> = datums.iter().map(|(id, _)| *id).collect();

    let members = member_bounds(world, &request.members)?;
    let mut working = Working::new(world);
    for (member, bounds) in &members {
        propose_for_member(
            &mut working,
            *member,
            &analyse_member_levels(&datums, bounds, tolerance, request.spanning),
            &analysed,
        )?;
    }
    working.into_draft(
        REQUEST_PROPOSE,
        "Propose derived level memberships from elevation analysis",
        vec![
            format!(
                "Resident level is the highest applicable datum at or below the member's lowest \
                 point (tolerance {tolerance}); spanning levels lie strictly inside its vertical \
                 extent. This is a heuristic proposal, not a design decision."
            ),
            "Authored memberships are never overwritten".into(),
        ],
    )
}

fn propose_for_member(
    working: &mut Working<'_>,
    member: ElementId,
    desired: &[(ElementId, LevelMembershipScope, LevelDerivation)],
    analysed: &BTreeSet<ElementId>,
) -> Result<(), String> {
    if working
        .resident(member)
        .is_some_and(|(_, m)| m.provenance.is_authored())
    {
        working.findings.push(format!(
            "member {} has an authored resident level; derived proposal skipped",
            member.0
        ));
        return Ok(());
    }
    if desired.is_empty() {
        working.findings.push(format!(
            "member {} lies below every analysed datum",
            member.0
        ));
    }
    let mut stale: BTreeMap<ElementId, LevelMembership> = working
        .of_member(member)
        .into_iter()
        .filter(|(_, m)| {
            m.provenance == LevelMembershipProvenance::Derived && analysed.contains(&m.datum)
        })
        .collect();
    for (datum, scope, derivation) in desired {
        let fresh = |scope: LevelMembershipScope| LevelMembership {
            member,
            datum: *datum,
            scope,
            provenance: LevelMembershipProvenance::Derived,
            role: None,
            rationale: None,
            derivation: Some(derivation.clone()),
        };
        if let Some((id, existing)) = working.find(member, *datum) {
            stale.remove(&id);
            if existing.provenance == LevelMembershipProvenance::Derived {
                let refreshed = LevelMembership {
                    role: existing.role.clone(),
                    ..fresh(*scope)
                };
                working.put(id, refreshed);
            } else {
                working.findings.push(format!(
                    "member {} keeps its authored membership in datum {}",
                    member.0, datum.0
                ));
            }
            continue;
        }
        let reusable = (*scope == LevelMembershipScope::Resident)
            .then(|| {
                stale
                    .iter()
                    .find(|(_, m)| m.scope == LevelMembershipScope::Resident)
                    .map(|(id, _)| *id)
            })
            .flatten();
        let id = match reusable {
            Some(id) => {
                stale.remove(&id);
                id
            }
            None => working.new_id()?,
        };
        working.put(id, fresh(*scope));
    }
    for id in stale.into_keys() {
        working.remove(id);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

/// Filters for [`describe_levels`].
#[derive(Debug, Clone, Default)]
pub struct LevelQuery {
    /// Only this datum.
    pub datum: Option<u64>,
    /// Only memberships of this member (datums holding them are listed).
    pub member: Option<u64>,
}

/// Datums in order with their memberships, plus integrity findings for
/// memberships whose endpoints no longer exist (possible in imported files).
#[must_use]
pub fn describe_levels(world: &World, query: &LevelQuery) -> Value {
    let index = LevelIndex::from_world(world);
    let membership_json = |id: ElementId, m: &LevelMembership| {
        json!({
            "membership_id": id.0, "member": m.member.0, "datum": m.datum.0,
            "scope": m.scope.as_str(), "provenance": m.provenance.as_str(),
            "role": m.role, "rationale": m.rationale, "derivation": m.derivation,
        })
    };
    let levels: Vec<Value> = index
        .datums
        .iter()
        .filter(|(id, _)| query.datum.is_none_or(|d| d == id.0))
        .map(|(id, d)| {
            let memberships: Vec<Value> = index
                .memberships_of_datum(*id)
                .filter(|(_, m)| query.member.is_none_or(|v| v == m.member.0))
                .map(|(mid, m)| membership_json(mid, m))
                .collect();
            json!({
                "element_id": id.0, "label": d.label, "kind": d.kind,
                "elevation": d.elevation, "ordering": d.ordering,
                "cut_offset": d.cut_offset, "view_depth": d.view_depth, "extent": d.extent,
                "membership_count": memberships.len(), "memberships": memberships,
            })
        })
        .filter(|level| query.member.is_none() || level["membership_count"] != 0)
        .collect();
    let dangling: Vec<Value> = index
        .memberships
        .iter()
        .filter(|(_, m)| {
            !is_datum(world, m.datum) || check_member_candidate(world, m.member).is_err()
        })
        .map(|(id, m)| membership_json(*id, m))
        .collect();
    json!({
        "levels": levels,
        "dangling_memberships": dangling,
        "semantics": {
            "membership": "explicit authored relation; never inferred on read",
            "propose_with": REQUEST_PROPOSE,
            "edit_with": [REQUEST_ASSIGN, REQUEST_REMOVE],
        },
    })
}

// ---------------------------------------------------------------------------
// Registration
// ---------------------------------------------------------------------------

/// Register the three level edit requests. Called with the other built-in
/// planners by `register_model_api_edit_requests`.
#[cfg(feature = "model-api")]
pub fn register_requests(world: &mut World) {
    use crate::plugins::authored_edit_plan::requests::{
        EditRequestDescriptor, EditRequestRegistry,
    };

    fn descriptor<T: serde::de::DeserializeOwned + schemars::JsonSchema + 'static>(
        id: &'static str,
        description: &'static str,
        planner: fn(&World, T) -> Result<EditPlanDraft, String>,
    ) -> EditRequestDescriptor {
        EditRequestDescriptor::new(
            id,
            1,
            description,
            serde_json::to_value(schemars::schema_for!(T)).unwrap_or(Value::Null),
            move |world, value| {
                let request = serde_json::from_value(value)
                    .map_err(|e| format!("Invalid {id} request: {e}"))?;
                planner(world, request)
            },
        )
    }

    world.init_resource::<EditRequestRegistry>();
    let mut registry = world.resource_mut::<EditRequestRegistry>();
    for entry in [
        descriptor::<LevelAssignRequest>(
            REQUEST_ASSIGN,
            "Preview assigning entities to level datums: add, update scope/role/rationale, or move a resident membership (identity preserved). Authored assignment of a derived membership becomes an authored override. Apply the returned plan_id.",
            plan_level_assignments,
        ),
        descriptor::<LevelRemoveRequest>(
            REQUEST_REMOVE,
            "Preview removing level memberships by id, member or datum. Members and datums are never removed.",
            plan_level_removal,
        ),
        descriptor::<LevelProposeRequest>(
            REQUEST_PROPOSE,
            "Preview derived level memberships from elevation analysis of member bounds against datums. Derived memberships may be refreshed; authored ones are never overwritten. Nothing is inferred on read: apply the plan to record the proposal.",
            plan_level_proposal,
        ),
    ] {
        registry
            .register(entry)
            .expect("level edit requests register once");
    }
}

#[cfg(test)]
mod tests;
