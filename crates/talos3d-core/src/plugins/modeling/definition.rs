//! Reusable Definition Foundation (PP51).
//!
//! A `Definition` is a parameterised, versioned template for a reusable modeled element.
//! A `DefinitionSnapshot` holds all live definitions and can resolve parameter
//! values for a given set of occurrence overrides.

use crate::time::{SystemTime, UNIX_EPOCH};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fmt,
    sync::atomic::{AtomicU64, Ordering},
};

use bevy::prelude::*;
use serde::{de, Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::void_declaration::VoidDeclaration;
use crate::plugins::{
    hosting_contracts::{HostCapabilityDeclaration, HostedRequirementDeclaration},
    materials::MaterialAssignment,
    registry_generation::RegistryGeneration,
    units::ParameterUnit,
};
use crate::relational::param_expr::{CmpOp, Env, Predicate, Quantity, ScalarExpr};
use crate::semantics::SemanticReferenceSet;

// ---------------------------------------------------------------------------
// Global counters
// ---------------------------------------------------------------------------

static DEFINITION_COUNTER: AtomicU64 = AtomicU64::new(0);
static DEFINITION_LIBRARY_COUNTER: AtomicU64 = AtomicU64::new(0);

// ---------------------------------------------------------------------------
// Identifier helpers
// ---------------------------------------------------------------------------

fn allocate_stable_id(prefix: &str, counter: &AtomicU64) -> String {
    let counter = counter.fetch_add(1, Ordering::Relaxed);
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    format!("{prefix}-{timestamp_ms}-{counter}")
}

// ---------------------------------------------------------------------------
// DefinitionId
// ---------------------------------------------------------------------------

/// Unique, stable string identifier for a `Definition`.
///
/// Generated from a millisecond-precision timestamp combined with a
/// process-global monotonic counter, giving uniqueness across restarts.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct DefinitionId(pub String);

impl DefinitionId {
    /// Allocate a new, globally unique `DefinitionId`.
    pub fn new() -> Self {
        Self(allocate_stable_id("def", &DEFINITION_COUNTER))
    }

    /// Borrow the raw string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for DefinitionId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for DefinitionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

// ---------------------------------------------------------------------------
// DefinitionLibraryId
// ---------------------------------------------------------------------------

/// Unique identifier for a reusable definition library.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct DefinitionLibraryId(pub String);

impl DefinitionLibraryId {
    pub fn new() -> Self {
        Self(allocate_stable_id("lib", &DEFINITION_LIBRARY_COUNTER))
    }
}

impl Default for DefinitionLibraryId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for DefinitionLibraryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

// ---------------------------------------------------------------------------
// DefinitionVersion
// ---------------------------------------------------------------------------

/// Monotonically increasing version stamp on a `Definition`.
pub type DefinitionVersion = u32;

/// Stable digest of the geometry-affecting parameter values for a
/// Definition occurrence.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GeometryParamsHash(pub String);

impl GeometryParamsHash {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

// ---------------------------------------------------------------------------
// DefinitionKind
// ---------------------------------------------------------------------------

/// Broad category of what a `Definition` produces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub enum DefinitionKind {
    /// A volumetric solid element (walls, slabs, columns, …).
    Solid,
    /// A 2-D annotation or symbol.
    Annotation,
}

// ---------------------------------------------------------------------------
// ParamType
// ---------------------------------------------------------------------------

/// The value type of a definition parameter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub enum ParamType {
    /// Floating-point numeric value.
    Numeric,
    /// Boolean flag.
    Boolean,
    /// One of a fixed set of string variants.
    Enum(Vec<String>),
    /// Arbitrary UTF-8 text.
    StringVal,
    /// Reference to a declared host-frame axis.
    AxisRef,
    /// Reference to a parameter on either the host or hosted side of a contract.
    ParameterRef { side: BindingSide },
}

/// Which side of a hosting contract a parameter reference targets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub enum BindingSide {
    Host,
    Hosted,
}

// ---------------------------------------------------------------------------
// OverridePolicy
// ---------------------------------------------------------------------------

/// Governs how an occurrence may modify a parameter's default value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub enum OverridePolicy {
    /// The occurrence may not change this value.
    Locked,
    /// The occurrence may freely change this value.
    Overridable,
    /// The occurrence must supply a value (no built-in default is meaningful).
    Required,
}

// ---------------------------------------------------------------------------
// Parameter metadata
// ---------------------------------------------------------------------------

/// Distinguishes direct author inputs from system-computed parameters.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub enum ParameterMutability {
    #[default]
    Input,
    Derived,
}

/// How a parameter should respond when an occurrence is resized or scaled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub enum ParameterScaleBehavior {
    /// The value represents an overall product extent and may be stretched.
    ScaleWithOccurrence,
    /// The value is a construction/product constant in model units.
    FixedWorld,
    /// The value is dimensionless and survives scale unchanged.
    Ratio,
    /// The value is semantic state, not dimensional geometry.
    #[default]
    Semantic,
    /// The value drives a host opening or penetration feature.
    OpeningDriver,
    /// The value preserves an authored semantic anchor during resize.
    AnchorPreserving,
    /// The value reflows repeated members by count or spacing policy.
    RepeatOrReflow,
    /// The value is computed from other authored parameters.
    Derived,
}

/// Extended metadata used by agents and UI when authoring parameters.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct ParameterMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<ParameterUnit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default)]
    pub mutability: ParameterMutability,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_behavior: Option<ParameterScaleBehavior>,
    /// Versioned external concept references for this parameter (ADR-068 §4).
    #[serde(default, skip_serializing_if = "SemanticReferenceSet::is_empty")]
    pub semantic_references: SemanticReferenceSet,
}

// ---------------------------------------------------------------------------
// ParameterDef
// ---------------------------------------------------------------------------

/// Declaration of a single typed parameter within a `Definition`'s interface.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct ParameterDef {
    /// Machine-readable name, used as the key in override maps.
    pub name: String,
    /// Value type.
    pub param_type: ParamType,
    /// Default value used when no occurrence override is present.
    pub default_value: serde_json::Value,
    /// Whether and how occurrences may override this parameter.
    pub override_policy: OverridePolicy,
    /// Whether this parameter can affect generated geometry.
    ///
    /// PP-098 uses this to separate cache-key inputs from material /
    /// presentation-only inputs. The default is `true` so older
    /// project files keep conservative invalidation semantics.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub geometry_affecting: bool,
    /// Optional metadata for authoring and validation.
    #[serde(default)]
    pub metadata: ParameterMetadata,
}

fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

/// `skip_serializing_if` helper for `Definition::visibility`.
/// Omits the field from JSON when it holds the default `PublicRoot` or
/// `PublicVariant` so that only `InternalPart` entries appear on the wire.
/// Actually, we only skip the write when it is the default `PublicRoot`
/// (to keep round-trips compact while still preserving `PublicVariant`).
fn definition_visibility_is_public(v: &DefinitionVisibility) -> bool {
    *v == DefinitionVisibility::PublicRoot
}

impl ParameterDef {
    /// Return the typed migration finding for a retained unit spelling that is
    /// not part of the shared unit vocabulary.
    pub fn unit_finding(&self) -> Option<ParameterUnitFinding> {
        self.metadata
            .unit
            .as_ref()
            .and_then(ParameterUnit::unknown_legacy_value)
            .map(|value| ParameterUnitFinding::UnknownLegacy {
                parameter: self.name.clone(),
                value: value.to_string(),
                blocks_executable_fidelity: self.geometry_affecting,
            })
    }

    pub fn validate_value(&self, value: &Value, context: &str) -> Result<(), String> {
        validate_param_type(&self.param_type, value, context)?;

        if let Some(min) = &self.metadata.min {
            validate_numeric_bound(value, min, true, context)?;
        }
        if let Some(max) = &self.metadata.max {
            validate_numeric_bound(value, max, false, context)?;
        }

        Ok(())
    }
}

/// Typed finding emitted when legacy parameter-unit metadata cannot be safely
/// normalized. Importers can carry this directly into their degradation list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ParameterUnitFinding {
    UnknownLegacy {
        parameter: String,
        value: String,
        blocks_executable_fidelity: bool,
    },
}

// ---------------------------------------------------------------------------
// ParameterSchema
// ---------------------------------------------------------------------------

/// Ordered list of `ParameterDef`s forming the full interface of a `Definition`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct ParameterSchema(pub Vec<ParameterDef>);

impl ParameterSchema {
    /// Look up a parameter definition by name.
    pub fn get(&self, name: &str) -> Option<&ParameterDef> {
        self.0.iter().find(|p| p.name == name)
    }
}

// ---------------------------------------------------------------------------
// RepresentationKind / RepresentationRole / RepresentationDecl
// ---------------------------------------------------------------------------

/// Higher-level semantic purpose of a representation within a
/// definition. Matches ADR-026 §5 `RepresentationKind`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub enum RepresentationKind {
    /// The primary geometry used for rendering and analysis.
    PrimaryGeometry,
    /// A 2-D annotation layer.
    Annotation,
    /// A lightweight reference geometry (e.g. snap axis).
    Reference,
}

/// The per-representation geometric/export tag. Matches ADR-026 §5
/// `RepresentationRole`; export packs inspect this to pick the right
/// output (`Body` for the IFC `IfcShapeRepresentation` identifier
/// `"Body"`, etc.).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub enum RepresentationRole {
    /// Full volumetric body — the primary solid geometry.
    Body,
    /// Centre-line or reference axis.
    Axis,
    /// Horizontal footprint projection.
    Footprint,
    /// Axis-aligned bounding-box proxy.
    BoundingBox,
    /// 2D annotation symbol (line work, hatching, leaders, dimensions).
    /// Per ADR-026 §5; maps to the IFC `"Annotation"` representation
    /// identifier.
    Annotation,
    /// Centre-of-gravity point. Per ADR-026 §5; maps to the IFC
    /// `"CoG"` representation identifier.
    CoG,
    /// Vendor-, workflow-, or export-pack-specific representation tag.
    /// The string is opaque to core; export packs interpret it.
    Custom(String),
}

/// Level-of-detail hint for a representation. Coarse enum; export
/// packs map to format-specific LOD scales (LOD100…LOD500 in IFC,
/// 1:50/1:20/1:10 in dimensioned drawings, etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub enum LevelOfDetail {
    /// Conceptual-stage massing — schematic only.
    Conceptual,
    /// Schematic-stage representation. Default.
    #[default]
    Schematic,
    /// Detailed representation suitable for documentation drawings.
    Detailed,
    /// Fabrication-ready representation.
    Fabrication,
}

/// Declares how a representation should be (re-)evaluated when its
/// inputs change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub enum UpdatePolicy {
    /// Re-evaluate eagerly on every parameter change. Default — matches
    /// existing behaviour for all representations registered before
    /// ADR-026 §5.
    #[default]
    Always,
    /// Re-evaluate on demand only (e.g. when the export pipeline
    /// requests it). Suitable for expensive or rarely-needed outputs
    /// like quantity takeoff or detailed shop drawings.
    OnDemand,
    /// Snapshot at first evaluation; never re-evaluate. Used for
    /// imported representations whose authoring upstream is unknown.
    Frozen,
}

/// Declaration pairing a higher-level `RepresentationKind`, an
/// export-facing `RepresentationRole`, an optional `LevelOfDetail`
/// hint, and an `UpdatePolicy`.
///
/// `lod` and `update_policy` are `Option`-defaulted so existing call
/// sites that only set `kind` and `role` continue to compile.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct RepresentationDecl {
    pub kind: RepresentationKind,
    pub role: RepresentationRole,
    /// Optional LOD hint. `None` is treated as
    /// `LevelOfDetail::Schematic` by readers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lod: Option<LevelOfDetail>,
    /// Optional re-evaluation policy. `None` is treated as
    /// `UpdatePolicy::Always` by readers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_policy: Option<UpdatePolicy>,
}

impl RepresentationDecl {
    /// Construct a representation with default LOD (`Schematic`) and
    /// update policy (`Always`). Preserves backward compatibility with
    /// existing call sites.
    pub fn new(kind: RepresentationKind, role: RepresentationRole) -> Self {
        Self {
            kind,
            role,
            lod: None,
            update_policy: None,
        }
    }

    /// Construct a representation with explicit LOD + update policy.
    pub fn new_detailed(
        kind: RepresentationKind,
        role: RepresentationRole,
        lod: LevelOfDetail,
        update_policy: UpdatePolicy,
    ) -> Self {
        Self {
            kind,
            role,
            lod: Some(lod),
            update_policy: Some(update_policy),
        }
    }

    /// Effective LOD, with the documented `Schematic` default.
    pub fn effective_lod(&self) -> LevelOfDetail {
        self.lod.unwrap_or_default()
    }

    /// Effective update policy, with the documented `Always` default.
    pub fn effective_update_policy(&self) -> UpdatePolicy {
        self.update_policy.unwrap_or_default()
    }
}

// ---------------------------------------------------------------------------
// Evaluators
// ---------------------------------------------------------------------------

/// Parameters needed to evaluate a rectangular prism via `ProfileExtrusion`.
///
/// Each field names the corresponding parameter in the definition's
/// `ParameterSchema` — the values are resolved at evaluation time.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct RectangularExtrusionEvaluator {
    /// Parameter name for the X dimension (width).
    pub width_param: String,
    /// Parameter name for the Y dimension (depth / length).
    pub depth_param: String,
    /// Parameter name for the Z dimension (height).
    pub height_param: String,
}

/// Discriminated union of all supported evaluator strategies.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub enum EvaluatorDecl {
    /// Extrude a rectangular `Profile2d` to produce a box-like solid.
    RectangularExtrusion(RectangularExtrusionEvaluator),
    /// A bounded, expression-driven polygon in local X/Z, extruded along Y.
    /// This is part of the canonical body, not a separately persisted evaluator.
    PolygonExtrusion(PolygonExtrusionEvaluator),
    /// Fixed evaluated geometry. No family logic or dimension editing is implied.
    FrozenMesh(FrozenMeshEvaluator),
    /// Measured topology with bounded, monotone, piecewise-linear dimensional controls.
    DeformableMesh(DeformableMeshEvaluator),
}

/// A local-space, unit-typed geometry snapshot inside the canonical body.
/// Importers own provenance and loss records; core knows no source vocabulary.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct FrozenMeshEvaluator {
    pub coordinate_unit: crate::plugins::units::Unit,
    pub vertices: Vec<[f64; 3]>,
    pub faces: Vec<[u32; 3]>,
}

/// A measured mesh with explicit deformation stations. Topology never changes.
/// This does not infer manufacturing or family rules from imported geometry.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct DeformableMeshEvaluator {
    pub mesh: FrozenMeshEvaluator,
    pub axes: Vec<MeshAxisDeformation>,
    /// Authored dimensional displacement fields, evaluated only when dirty.
    /// Empty for legacy station-only meshes. Each field has one dimensionless
    /// vector per source vertex; it does not infer semantic construction rules.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vertex_fields: Vec<MeshVertexField>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct MeshVertexField {
    pub parameter: String,
    pub reference_value: f64,
    pub weights: Vec<[f64; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct MeshAxisDeformation {
    /// 0=X, 1=Y, 2=Z in the mesh's local frame.
    pub axis: usize,
    pub parameter: String,
    /// Parameter value at which the measured mesh is reproduced exactly.
    pub reference_value: f64,
    /// [source coordinate, dimension-change weight]. Target coordinate is
    /// source + weight * (parameter - reference_value). Equal adjacent weights
    /// preserve that region's measured width; all stations must stay ordered.
    pub stations: Vec<[f64; 2]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct PolygonExtrusionEvaluator {
    /// Explicit coordinate unit for literals and dimensionless expressions.
    /// Dimensional expressions must produce this same length unit.
    pub coordinate_unit: crate::plugins::units::Unit,
    pub profile_xz: Vec<[BodyExpr; 2]>,
    pub height: BodyExpr,
}

// ---------------------------------------------------------------------------
// Compound-definition graph
// ---------------------------------------------------------------------------

/// Minimal expression tree used for derived values, bindings, and constraints.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub enum ExprNode {
    Literal {
        value: Value,
    },
    ParamRef {
        path: String,
    },
    Add {
        left: Box<ExprNode>,
        right: Box<ExprNode>,
    },
    Sub {
        left: Box<ExprNode>,
        right: Box<ExprNode>,
    },
    Mul {
        left: Box<ExprNode>,
        right: Box<ExprNode>,
    },
    Div {
        left: Box<ExprNode>,
        right: Box<ExprNode>,
    },
    Min {
        left: Box<ExprNode>,
        right: Box<ExprNode>,
    },
    Max {
        left: Box<ExprNode>,
        right: Box<ExprNode>,
    },
    Eq {
        left: Box<ExprNode>,
        right: Box<ExprNode>,
    },
    Gt {
        left: Box<ExprNode>,
        right: Box<ExprNode>,
    },
    Lt {
        left: Box<ExprNode>,
        right: Box<ExprNode>,
    },
    And {
        nodes: Vec<ExprNode>,
    },
    IfElse {
        condition: Box<ExprNode>,
        when_true: Box<ExprNode>,
        when_false: Box<ExprNode>,
    },
    /// Sine of an angle in degrees; returns a dimensionless number.
    Sin {
        value: Box<ExprNode>,
    },
    /// Cosine of an angle in degrees; returns a dimensionless number.
    Cos {
        value: Box<ExprNode>,
    },
    /// Tangent of an angle in degrees; returns a dimensionless number.
    Tan {
        value: Box<ExprNode>,
    },
}

/// Canonical expression carried by a [`DefinitionBody`].
///
/// Numeric arithmetic delegates to the relational substrate's unit-aware
/// [`ScalarExpr`]. The remaining variants are the deliberately small value
/// layer needed by compound Definitions: direct typed references, equality,
/// boolean conjunction, and a bounded conditional. `ExprNode` is accepted only
/// by this type's deserializer as a compatibility input and is never emitted by
/// new serialization.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "expr_kind", rename_all = "snake_case")]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub enum BodyExpr {
    Scalar {
        expr: ScalarExpr,
    },
    Predicate {
        predicate: Predicate,
    },
    Literal {
        value: Value,
    },
    Reference {
        path: String,
    },
    Equals {
        left: Box<BodyExpr>,
        right: Box<BodyExpr>,
    },
    All {
        nodes: Vec<BodyExpr>,
    },
    Conditional {
        condition: Box<BodyExpr>,
        when_true: Box<BodyExpr>,
        when_false: Box<BodyExpr>,
    },
    /// A retained legacy construct that could not be translated without
    /// guessing. Validation and evaluation reject this variant with the
    /// recorded reason; serialization keeps the original input inspectable.
    UnsupportedLegacy {
        original: ExprNode,
        reason: String,
    },
}

impl<'de> Deserialize<'de> for BodyExpr {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        if value.get("expr_kind").is_some() {
            #[derive(Deserialize)]
            #[serde(tag = "expr_kind", rename_all = "snake_case")]
            enum CanonicalBodyExpr {
                Scalar {
                    expr: ScalarExpr,
                },
                Predicate {
                    predicate: Predicate,
                },
                Literal {
                    value: Value,
                },
                Reference {
                    path: String,
                },
                Equals {
                    left: Box<BodyExpr>,
                    right: Box<BodyExpr>,
                },
                All {
                    nodes: Vec<BodyExpr>,
                },
                Conditional {
                    condition: Box<BodyExpr>,
                    when_true: Box<BodyExpr>,
                    when_false: Box<BodyExpr>,
                },
                UnsupportedLegacy {
                    original: ExprNode,
                    reason: String,
                },
            }

            return serde_json::from_value::<CanonicalBodyExpr>(value)
                .map(|expr| match expr {
                    CanonicalBodyExpr::Scalar { expr } => Self::Scalar { expr },
                    CanonicalBodyExpr::Predicate { predicate } => Self::Predicate { predicate },
                    CanonicalBodyExpr::Literal { value } => Self::Literal { value },
                    CanonicalBodyExpr::Reference { path } => Self::Reference { path },
                    CanonicalBodyExpr::Equals { left, right } => Self::Equals { left, right },
                    CanonicalBodyExpr::All { nodes } => Self::All { nodes },
                    CanonicalBodyExpr::Conditional {
                        condition,
                        when_true,
                        when_false,
                    } => Self::Conditional {
                        condition,
                        when_true,
                        when_false,
                    },
                    CanonicalBodyExpr::UnsupportedLegacy { original, reason } => {
                        Self::UnsupportedLegacy { original, reason }
                    }
                })
                .map_err(de::Error::custom);
        }

        serde_json::from_value::<ExprNode>(value)
            .map(BodyExpr::from)
            .map_err(de::Error::custom)
    }
}

impl From<ExprNode> for BodyExpr {
    fn from(expr: ExprNode) -> Self {
        match expr {
            ExprNode::Literal { value } => value
                .as_f64()
                .map(|value| Self::Scalar {
                    expr: ScalarExpr::contextual_lit(value),
                })
                .unwrap_or(Self::Literal { value }),
            ExprNode::ParamRef { path } => Self::Reference { path },
            ExprNode::Eq { left, right } => Self::Equals {
                left: Box::new(Self::from(*left)),
                right: Box::new(Self::from(*right)),
            },
            ExprNode::And { nodes } => Self::All {
                nodes: nodes.into_iter().map(Self::from).collect(),
            },
            conditional @ ExprNode::IfElse { .. } => {
                if let Ok(expr) = legacy_scalar_expr(conditional.clone()) {
                    Self::Scalar { expr }
                } else {
                    let ExprNode::IfElse {
                        condition,
                        when_true,
                        when_false,
                    } = conditional
                    else {
                        unreachable!()
                    };
                    Self::Conditional {
                        condition: Box::new(Self::from(*condition)),
                        when_true: Box::new(Self::from(*when_true)),
                        when_false: Box::new(Self::from(*when_false)),
                    }
                }
            }
            ExprNode::Gt { left, right } => legacy_comparison(CmpOp::Gt, *left, *right),
            ExprNode::Lt { left, right } => legacy_comparison(CmpOp::Lt, *left, *right),
            numeric => match legacy_scalar_expr(numeric.clone()) {
                Ok(expr) => Self::Scalar { expr },
                Err(reason) => Self::UnsupportedLegacy {
                    original: numeric,
                    reason,
                },
            },
        }
    }
}

fn legacy_comparison(op: CmpOp, left: ExprNode, right: ExprNode) -> BodyExpr {
    let original = || match op {
        CmpOp::Gt => ExprNode::Gt {
            left: Box::new(left.clone()),
            right: Box::new(right.clone()),
        },
        CmpOp::Lt => ExprNode::Lt {
            left: Box::new(left.clone()),
            right: Box::new(right.clone()),
        },
        // Legacy ExprNode only exposed strict greater-than/less-than.
        _ => unreachable!("legacy comparison only supports gt/lt"),
    };
    match (
        legacy_scalar_expr(left.clone()),
        legacy_scalar_expr(right.clone()),
    ) {
        (Ok(lhs), Ok(rhs)) => BodyExpr::Predicate {
            predicate: Predicate::Cmp {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            },
        },
        (Err(left_reason), Err(right_reason)) => BodyExpr::UnsupportedLegacy {
            original: original(),
            reason: format!("left operand: {left_reason}; right operand: {right_reason}"),
        },
        (Err(reason), _) | (_, Err(reason)) => BodyExpr::UnsupportedLegacy {
            original: original(),
            reason,
        },
    }
}

fn legacy_scalar_expr(expr: ExprNode) -> Result<ScalarExpr, String> {
    let binary = |left: Box<ExprNode>,
                  right: Box<ExprNode>,
                  make: fn(Box<ScalarExpr>, Box<ScalarExpr>) -> ScalarExpr|
     -> Result<ScalarExpr, String> {
        Ok(make(
            Box::new(legacy_scalar_expr(*left)?),
            Box::new(legacy_scalar_expr(*right)?),
        ))
    };
    match expr {
        ExprNode::Literal { value } => value
            .as_f64()
            .map(ScalarExpr::contextual_lit)
            .ok_or_else(|| "non-numeric literal in scalar expression".to_string()),
        ExprNode::ParamRef { path } => {
            Ok(ScalarExpr::param(path.rsplit('.').next().unwrap_or(&path)))
        }
        ExprNode::Add { left, right } => {
            binary(left, right, |lhs, rhs| ScalarExpr::Add { lhs, rhs })
        }
        ExprNode::Sub { left, right } => {
            binary(left, right, |lhs, rhs| ScalarExpr::Sub { lhs, rhs })
        }
        ExprNode::Mul { left, right } => {
            binary(left, right, |lhs, rhs| ScalarExpr::Mul { lhs, rhs })
        }
        ExprNode::Div { left, right } => {
            binary(left, right, |lhs, rhs| ScalarExpr::Div { lhs, rhs })
        }
        ExprNode::Min { left, right } => {
            binary(left, right, |lhs, rhs| ScalarExpr::Min { lhs, rhs })
        }
        ExprNode::Max { left, right } => {
            binary(left, right, |lhs, rhs| ScalarExpr::Max { lhs, rhs })
        }
        ExprNode::Sin { value } => Ok(ScalarExpr::Sin {
            expr: Box::new(legacy_angle_expr(*value)?),
        }),
        ExprNode::Cos { value } => Ok(ScalarExpr::Cos {
            expr: Box::new(legacy_angle_expr(*value)?),
        }),
        ExprNode::Tan { value } => Ok(ScalarExpr::Tan {
            expr: Box::new(legacy_angle_expr(*value)?),
        }),
        ExprNode::IfElse {
            condition,
            when_true,
            when_false,
        } => Ok(ScalarExpr::If {
            cond: Box::new(legacy_predicate(*condition)?),
            then: Box::new(legacy_scalar_expr(*when_true)?),
            els: Box::new(legacy_scalar_expr(*when_false)?),
        }),
        other => Err(format!(
            "legacy construct '{}' is not a bounded scalar expression",
            legacy_expr_kind(&other)
        )),
    }
}

fn legacy_predicate(expr: ExprNode) -> Result<Predicate, String> {
    let comparison = |op: CmpOp, left: Box<ExprNode>, right: Box<ExprNode>| {
        Ok(Predicate::Cmp {
            op,
            lhs: Box::new(legacy_scalar_expr(*left)?),
            rhs: Box::new(legacy_scalar_expr(*right)?),
        })
    };
    match expr {
        ExprNode::Literal { value } => value
            .as_bool()
            .map(|value| Predicate::Bool { value })
            .ok_or_else(|| "predicate literal must be boolean".to_string()),
        ExprNode::ParamRef { path } => Ok(Predicate::BoolParam {
            name: path.rsplit('.').next().unwrap_or(&path).to_string(),
        }),
        ExprNode::Eq { left, right } => comparison(CmpOp::Eq, left, right),
        ExprNode::Gt { left, right } => comparison(CmpOp::Gt, left, right),
        ExprNode::Lt { left, right } => comparison(CmpOp::Lt, left, right),
        ExprNode::And { nodes } => Ok(Predicate::And {
            children: nodes
                .into_iter()
                .map(legacy_predicate)
                .collect::<Result<Vec<_>, _>>()?,
        }),
        other => Err(format!(
            "legacy construct '{}' is not a bounded predicate",
            legacy_expr_kind(&other)
        )),
    }
}

fn legacy_angle_expr(expr: ExprNode) -> Result<ScalarExpr, String> {
    match expr {
        ExprNode::Literal { value } => value
            .as_f64()
            .map(|value| ScalarExpr::lit(Quantity::deg(value)))
            .ok_or_else(|| "non-numeric literal in angle expression".to_string()),
        other => legacy_scalar_expr(other),
    }
}

fn legacy_expr_kind(expr: &ExprNode) -> &'static str {
    match expr {
        ExprNode::Literal { .. } => "literal",
        ExprNode::ParamRef { .. } => "param_ref",
        ExprNode::Add { .. } => "add",
        ExprNode::Sub { .. } => "sub",
        ExprNode::Mul { .. } => "mul",
        ExprNode::Div { .. } => "div",
        ExprNode::Min { .. } => "min",
        ExprNode::Max { .. } => "max",
        ExprNode::Eq { .. } => "eq",
        ExprNode::Gt { .. } => "gt",
        ExprNode::Lt { .. } => "lt",
        ExprNode::And { .. } => "and",
        ExprNode::IfElse { .. } => "if_else",
        ExprNode::Sin { .. } => "sin",
        ExprNode::Cos { .. } => "cos",
        ExprNode::Tan { .. } => "tan",
    }
}

impl BodyExpr {
    pub fn evaluate(
        &self,
        values: &HashMap<String, Value>,
        units: &HashMap<String, crate::plugins::units::Unit>,
    ) -> Result<Value, String> {
        match self {
            Self::Scalar { expr } => {
                let env = body_scalar_env(values, units);
                expr.eval(&env)
                    .map(|quantity| Value::from(quantity.value))
                    .map_err(|error| error.to_string())
            }
            Self::Predicate { predicate } => {
                let env = body_scalar_env(values, units);
                predicate
                    .eval(&env)
                    .map(Value::Bool)
                    .map_err(|error| error.to_string())
            }
            Self::Literal { value } => Ok(value.clone()),
            Self::Reference { path } => lookup_body_value(path, values),
            Self::Equals { left, right } => Ok(Value::Bool(
                left.evaluate(values, units)? == right.evaluate(values, units)?,
            )),
            Self::All { nodes } => {
                for node in nodes {
                    if !node.evaluate(values, units)?.as_bool().ok_or_else(|| {
                        "all expression child must evaluate to boolean".to_string()
                    })? {
                        return Ok(Value::Bool(false));
                    }
                }
                Ok(Value::Bool(true))
            }
            Self::Conditional {
                condition,
                when_true,
                when_false,
            } => {
                if condition
                    .evaluate(values, units)?
                    .as_bool()
                    .ok_or_else(|| "conditional expression guard must be boolean".to_string())?
                {
                    when_true.evaluate(values, units)
                } else {
                    when_false.evaluate(values, units)
                }
            }
            Self::UnsupportedLegacy { reason, .. } => {
                Err(format!("unsupported legacy expression: {reason}"))
            }
        }
    }

    pub fn unsupported_legacy_reason(&self) -> Option<&str> {
        match self {
            Self::UnsupportedLegacy { reason, .. } => Some(reason),
            _ => None,
        }
    }

    /// Unit produced by the selected numeric path, if this expression is
    /// dimensional. Used to propagate units to derived parameters before
    /// evaluating downstream expressions.
    pub fn evaluated_unit(
        &self,
        values: &HashMap<String, Value>,
        units: &HashMap<String, crate::plugins::units::Unit>,
    ) -> Result<Option<crate::plugins::units::Unit>, String> {
        match self {
            Self::Scalar { expr } => expr
                .eval(&body_scalar_env(values, units))
                .map(|quantity| Some(quantity.unit))
                .map_err(|error| error.to_string()),
            Self::Reference { path } => Ok(units
                .get(path)
                .or_else(|| path.rsplit('.').next().and_then(|name| units.get(name)))
                .copied()),
            Self::Conditional {
                condition,
                when_true,
                when_false,
            } => {
                if condition
                    .evaluate(values, units)?
                    .as_bool()
                    .ok_or_else(|| "conditional expression guard must be boolean".to_string())?
                {
                    when_true.evaluated_unit(values, units)
                } else {
                    when_false.evaluated_unit(values, units)
                }
            }
            _ => Ok(None),
        }
    }

    pub fn dependencies(&self) -> BTreeSet<String> {
        let mut dependencies = BTreeSet::new();
        self.collect_dependencies(&mut dependencies);
        dependencies
    }

    fn collect_dependencies(&self, dependencies: &mut BTreeSet<String>) {
        match self {
            Self::Scalar { expr } => dependencies.extend(expr.dependencies()),
            Self::Predicate { predicate } => dependencies.extend(predicate.dependencies()),
            Self::Literal { .. } => {}
            Self::Reference { path } => {
                dependencies.insert(path.clone());
            }
            Self::Equals { left, right } => {
                left.collect_dependencies(dependencies);
                right.collect_dependencies(dependencies);
            }
            Self::All { nodes } => {
                for node in nodes {
                    node.collect_dependencies(dependencies);
                }
            }
            Self::Conditional {
                condition,
                when_true,
                when_false,
            } => {
                condition.collect_dependencies(dependencies);
                when_true.collect_dependencies(dependencies);
                when_false.collect_dependencies(dependencies);
            }
            Self::UnsupportedLegacy { original, .. } => {
                collect_legacy_dependencies(original, dependencies)
            }
        }
    }

    fn collect_unsupported_legacy(&self, path: &str, findings: &mut Vec<DefinitionBodyFinding>) {
        match self {
            Self::Equals { left, right } => {
                left.collect_unsupported_legacy(&format!("{path}.left"), findings);
                right.collect_unsupported_legacy(&format!("{path}.right"), findings);
            }
            Self::All { nodes } => {
                for (index, node) in nodes.iter().enumerate() {
                    node.collect_unsupported_legacy(&format!("{path}.nodes[{index}]"), findings);
                }
            }
            Self::Conditional {
                condition,
                when_true,
                when_false,
            } => {
                condition.collect_unsupported_legacy(&format!("{path}.condition"), findings);
                when_true.collect_unsupported_legacy(&format!("{path}.when_true"), findings);
                when_false.collect_unsupported_legacy(&format!("{path}.when_false"), findings);
            }
            Self::UnsupportedLegacy { reason, .. } => {
                findings.push(DefinitionBodyFinding::UnsupportedLegacyExpression {
                    path: path.to_string(),
                    reason: reason.clone(),
                });
            }
            Self::Scalar { .. }
            | Self::Predicate { .. }
            | Self::Literal { .. }
            | Self::Reference { .. } => {}
        }
    }
}

fn body_scalar_env(
    values: &HashMap<String, Value>,
    units: &HashMap<String, crate::plugins::units::Unit>,
) -> Env {
    values
        .iter()
        .filter_map(|(name, value)| {
            value
                .as_f64()
                .or_else(|| value.as_bool().map(|value| if value { 1.0 } else { 0.0 }))
                .map(|value| {
                    (
                        name.clone(),
                        Quantity {
                            value,
                            unit: units
                                .get(name)
                                .copied()
                                .unwrap_or(crate::plugins::units::Unit::Dimensionless),
                        },
                    )
                })
        })
        .collect()
}

fn collect_legacy_dependencies(expr: &ExprNode, dependencies: &mut BTreeSet<String>) {
    match expr {
        ExprNode::Literal { .. } => {}
        ExprNode::ParamRef { path } => {
            dependencies.insert(path.clone());
        }
        ExprNode::Add { left, right }
        | ExprNode::Sub { left, right }
        | ExprNode::Mul { left, right }
        | ExprNode::Div { left, right }
        | ExprNode::Min { left, right }
        | ExprNode::Max { left, right }
        | ExprNode::Eq { left, right }
        | ExprNode::Gt { left, right }
        | ExprNode::Lt { left, right } => {
            collect_legacy_dependencies(left, dependencies);
            collect_legacy_dependencies(right, dependencies);
        }
        ExprNode::And { nodes } => {
            for node in nodes {
                collect_legacy_dependencies(node, dependencies);
            }
        }
        ExprNode::IfElse {
            condition,
            when_true,
            when_false,
        } => {
            collect_legacy_dependencies(condition, dependencies);
            collect_legacy_dependencies(when_true, dependencies);
            collect_legacy_dependencies(when_false, dependencies);
        }
        ExprNode::Sin { value } | ExprNode::Cos { value } | ExprNode::Tan { value } => {
            collect_legacy_dependencies(value, dependencies)
        }
    }
}

fn lookup_body_value(path: &str, values: &HashMap<String, Value>) -> Result<Value, String> {
    values
        .get(path)
        .or_else(|| path.rsplit('.').next().and_then(|name| values.get(name)))
        .cloned()
        .ok_or_else(|| format!("Expression references unknown parameter '{path}'"))
}

/// Machine-readable anchor name exposed by a definition.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct AnchorDef {
    pub id: String,
    pub kind: String,
}

/// A derived parameter computed from other parameters in the definition graph.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct DerivedParameterDef {
    pub name: String,
    pub param_type: ParamType,
    pub expr: BodyExpr,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub metadata: ParameterMetadata,
}

/// Severity level for machine-checkable definition invariants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub enum ConstraintSeverity {
    Warning,
    Error,
}

/// A named invariant over inputs, derived parameters, or child slots.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct ConstraintDef {
    pub id: String,
    pub expr: BodyExpr,
    #[serde(default)]
    pub dependencies: Vec<String>,
    pub severity: ConstraintSeverity,
    pub message: String,
}

/// Binding from a parent expression into a child slot parameter.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct ParameterBinding {
    pub target_param: String,
    pub expr: BodyExpr,
}

/// Placement binding for a child slot relative to its parent.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct TransformBinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation: Option<Vec<BodyExpr>>,
    /// Explicit source unit for translation expressions. Omitted legacy
    /// bindings retain their established raw world-metre convention.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation_unit: Option<crate::plugins::units::Unit>,
    /// Intrinsic XYZ Euler rotation in degrees applied to the child part in
    /// the parent's local frame. Must contain exactly 3 expressions when
    /// present; corresponds to `Quat::from_euler(EulerRot::XYZ, rx, ry, rz)`
    /// after converting each value to radians.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation_euler_deg: Option<Vec<BodyExpr>>,
}

// ---------------------------------------------------------------------------
// Slot multiplicity (PP-097 PP-DPROMOTE-3a slice 1)
// ---------------------------------------------------------------------------

/// Reference to a declared host-frame axis. Matches the
/// `ParamType::AxisRef` parameter convention; carrying a typed
/// newtype here keeps `SlotLayout` self-documenting without
/// forcing every layout author to remember the stringly-typed
/// convention.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct AxisRef(pub String);

/// Reference to a parameter on either the host or hosted side of
/// a hosting contract. Same lift-out-of-`ParamType` motivation as
/// `AxisRef`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct ParameterRef {
    pub side: BindingSide,
    pub name: String,
}

/// How many children a `Collection` slot expands into. `Fixed`
/// resolves at definition time; `DerivedFromExpr` resolves at
/// occurrence-evaluation time and must yield a non-negative
/// integer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub enum SlotCount {
    Fixed(u32),
    DerivedFromExpr(BodyExpr),
}

/// Layout strategy for a `Collection` slot. PP-097 slice 1 ships
/// the data shape; the evaluation expansion (turning N children
/// into N evaluated occurrences with their resolved transforms)
/// lands in slice 2.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub enum SlotLayout {
    /// N children laid out along an axis with constant spacing.
    Linear {
        axis: AxisRef,
        spacing: BodyExpr,
        #[serde(default)]
        origin: TransformBinding,
    },
    /// N×M children laid out on a 2D grid.
    Grid {
        axis_u: AxisRef,
        count_u: BodyExpr,
        spacing_u: BodyExpr,
        axis_v: AxisRef,
        count_v: BodyExpr,
        spacing_v: BodyExpr,
        #[serde(default)]
        origin: TransformBinding,
    },
    /// Children spaced according to a host-supplied parameter
    /// along an axis (e.g. truss spacing driven by a roof
    /// system's parameter).
    BySpacingFromHost {
        host_param: ParameterRef,
        axis: AxisRef,
    },
    /// Pattern-named layout (e.g. "3x2", "horizontal-3"). The
    /// pattern string is interpreted by domain-specific layout
    /// providers in slice 2.
    LitePattern { pattern: BodyExpr },
}

/// Whether a child slot stands for a single child or a
/// deterministic collection of N children.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub enum SlotMultiplicity {
    /// One child. The default; existing slots round-trip as
    /// `Single` after a deserialize-from-old-JSON without the
    /// `multiplicity` key.
    #[default]
    Single,
    /// N children laid out per a `SlotLayout`. The generated
    /// children expose stable indexed `slot_path`s of the form
    /// `slot_id[index]` (slice 2 — the evaluation expansion).
    Collection {
        layout: SlotLayout,
        count: SlotCount,
    },
}

impl SlotMultiplicity {
    /// Returns `true` for any `Collection` variant.
    pub fn is_collection(&self) -> bool {
        matches!(self, Self::Collection { .. })
    }
}

/// Errors produced by [`ChildSlotDef::validate_multiplicity`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlotMultiplicityValidationError {
    /// `Collection { count: Fixed(0), .. }` is rejected at
    /// validation. Authors who want a slot to be empty should
    /// use the existing `suppression_expr` on a `Single` slot;
    /// `count: DerivedFromExpr(...)` is allowed to evaluate to 0
    /// at runtime per the agreement.
    FixedZeroCount { slot_id: String },
    /// A `Collection` slot must not have a `suppression_expr`.
    /// Authors should set the count instead.
    SuppressionOnCollection { slot_id: String },
}

impl std::fmt::Display for SlotMultiplicityValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FixedZeroCount { slot_id } => write!(
                f,
                "slot '{slot_id}': SlotCount::Fixed(0) is rejected; \
                 use a Single slot with `suppression_expr` for an empty slot, \
                 or DerivedFromExpr that evaluates to 0 at runtime",
            ),
            Self::SuppressionOnCollection { slot_id } => write!(
                f,
                "slot '{slot_id}': Collection slots cannot carry \
                 `suppression_expr`; set `count` instead",
            ),
        }
    }
}

impl std::error::Error for SlotMultiplicityValidationError {}

/// A reusable child slot within a compound definition.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct ChildSlotDef {
    pub slot_id: String,
    pub role: String,
    pub definition_id: DefinitionId,
    #[serde(default)]
    pub parameter_bindings: Vec<ParameterBinding>,
    #[serde(default)]
    pub transform_binding: TransformBinding,
    /// Presence condition, despite the historical name: the slot's child is
    /// generated only when this predicate evaluates true and omitted when it
    /// is false. For an optional part controlled by a boolean `has_x`, use the
    /// predicate `has_x` itself, not its negation. Omit for an always-present
    /// slot. Not allowed on Collection slots; set their `count` instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suppression_expr: Option<BodyExpr>,
    /// PP-097 slice 1: whether this slot stands for a single child
    /// (default, backwards compatible) or a deterministic
    /// collection of N children. `#[serde(default)]` keeps
    /// pre-PP-097 project files and bundled libraries loading as
    /// `Single` without migration.
    #[serde(default)]
    pub multiplicity: SlotMultiplicity,
}

impl ChildSlotDef {
    /// Validate the multiplicity-related invariants spelled out
    /// in the PP-097 acceptance criteria.
    pub fn validate_multiplicity(&self) -> Result<(), SlotMultiplicityValidationError> {
        match &self.multiplicity {
            SlotMultiplicity::Single => Ok(()),
            SlotMultiplicity::Collection { count, .. } => {
                if matches!(count, SlotCount::Fixed(0)) {
                    return Err(SlotMultiplicityValidationError::FixedZeroCount {
                        slot_id: self.slot_id.clone(),
                    });
                }
                if self.suppression_expr.is_some() {
                    return Err(SlotMultiplicityValidationError::SuppressionOnCollection {
                        slot_id: self.slot_id.clone(),
                    });
                }
                Ok(())
            }
        }
    }
}

/// Composition graph attached to a root definition.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct CompoundDefinition {
    #[serde(default)]
    pub child_slots: Vec<ChildSlotDef>,
    #[serde(default)]
    pub anchors: Vec<AnchorDef>,
    #[serde(default)]
    pub derived_parameters: Vec<DerivedParameterDef>,
    #[serde(default)]
    pub constraints: Vec<ConstraintDef>,
    /// Accepted `SemanticRelationTemplate`s harvested by PP-A2DB-2
    /// slice A's adapter classification. On Occurrence creation, the
    /// `materialize_relation_templates` helper walks these and spawns
    /// authored first-class `SemanticRelation` entities with
    /// endpoints resolved through the slot realization map.
    ///
    /// `#[serde(default, skip_serializing_if = "Vec::is_empty")]`
    /// keeps pre-PP-A2DB-2 project files loading and keeps Definitions
    /// without templates bit-stable in serialized form.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relation_templates: Vec<crate::plugins::promotion::SemanticRelationTemplate>,
}

/// Current canonical Definition-body schema.
pub const DEFINITION_BODY_SCHEMA_VERSION: u32 = 1;

fn default_definition_body_schema_version() -> u32 {
    DEFINITION_BODY_SCHEMA_VERSION
}

/// The single persisted authority for executable and representational content
/// of a Definition.
///
/// Legacy documents stored `evaluators`, `representations`, and `compound` as
/// peer top-level fields. `Definition` deserialization deterministically moves
/// those fields into this body; serialization emits only this body. Specialized
/// evaluators remain implementation declarations inside it and do not acquire
/// ids, stores, or a lifecycle separate from the owning Definition.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct DefinitionBody {
    #[serde(default = "default_definition_body_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub evaluators: Vec<EvaluatorDecl>,
    #[serde(default)]
    pub representations: Vec<RepresentationDecl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compound: Option<CompoundDefinition>,
    /// 2D plan symbol and 2D/3D pairing: `{"linework": [stroke...],
    /// "paired_definition": id}`. Strokes (metres, local `[x, z]` seen from
    /// above): `{"type":"polyline","points":[[x,z]...],"closed":bool}`,
    /// `{"type":"arc","center":[x,z],"radius":r,"start_deg":a,"sweep_deg":s}`,
    /// `{"type":"circle","center":[x,z],"radius":r}`,
    /// `{"type":"repeat","count":n,"step":[dx,dz],"strokes":[...]}`; each
    /// drawn stroke takes optional `"weight"`: `fine` | `medium` | `heavy`.
    /// Any number may be an expression string over the occurrence footprint
    /// (`min_x max_x min_z max_z min_y max_y width depth height`), its
    /// parameters (numbers, flags and text such as `swing == "out"`), and `i` inside a repeat, e.g. `"if(swing_out, -width, width)"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "model-api", schemars(with = "Option<serde_json::Value>"))]
    pub plan: Option<super::plan_symbol::PlanRepresentation>,
}

/// A machine-readable reason why a migrated Definition body cannot be safely
/// executed or published.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "finding_kind", rename_all = "snake_case")]
pub enum DefinitionBodyFinding {
    UnsupportedLegacyExpression {
        path: String,
        reason: String,
    },
    UnknownDerivedDependency {
        derived_parameter: String,
        dependency: String,
    },
    DerivedDependencyCycle {
        cycle: Vec<String>,
    },
}

impl Default for DefinitionBody {
    fn default() -> Self {
        Self {
            schema_version: DEFINITION_BODY_SCHEMA_VERSION,
            evaluators: Vec::new(),
            representations: Vec::new(),
            compound: None,
            plan: None,
        }
    }
}

impl DefinitionBody {
    pub fn new(
        evaluators: Vec<EvaluatorDecl>,
        representations: Vec<RepresentationDecl>,
        compound: Option<CompoundDefinition>,
    ) -> Self {
        Self {
            schema_version: DEFINITION_BODY_SCHEMA_VERSION,
            evaluators,
            representations,
            compound,
            plan: None,
        }
    }

    pub fn validate_schema_version(&self) -> Result<(), String> {
        if let Some(plan) = &self.plan {
            plan.validate()?;
        }
        if self.schema_version == DEFINITION_BODY_SCHEMA_VERSION {
            Ok(())
        } else {
            Err(format!(
                "unsupported Definition body schema version {}; supported version is {}",
                self.schema_version, DEFINITION_BODY_SCHEMA_VERSION
            ))
        }
    }
}

// ---------------------------------------------------------------------------
// Interface
// ---------------------------------------------------------------------------

/// The public interface of a `Definition` — the set of parameters that
/// occurrences may query and override, plus any external-context
/// requirements harvested from boundary-spanning relations during
/// SemanticAssembly promotion.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct Interface {
    /// Resolved content supplied by this component, independent of render LOD.
    /// Absence means unknown, never an inferred construction claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refinement: Option<crate::plugins::provisional_refinement::ComponentRefinement>,
    pub parameters: ParameterSchema,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub void_declaration: Option<VoidDeclaration>,
    /// Generic host capabilities this Definition can offer when an occurrence
    /// is selected as A in an A-hosts-B workflow.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub host_capabilities: Vec<HostCapabilityDeclaration>,
    /// Generic hosted requirements this Definition needs another element to
    /// satisfy when the occurrence is placed as B in an A-hosts-B workflow.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosted_requirements: Vec<HostedRequirementDeclaration>,
    /// External-context requirements (`HostContract`,
    /// `RequiredContext`, `AdvisoryContext`) produced by PP-A2DB-2
    /// slice B's classifier. Populated during emission via
    /// `with_external_context_requirements`. Slice C2 will consume
    /// these to bind `HostContract` requirements into the hosting-
    /// contract substrate; slice C4 will exercise their persistence
    /// round-trip end-to-end.
    ///
    /// `#[serde(default, skip_serializing_if = "Vec::is_empty")]`
    /// keeps old project files loading and keeps projects without
    /// any requirements bit-stable in the serialized output.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_context_requirements: Vec<crate::plugins::promotion::ExternalContextRequirement>,
}

impl Interface {
    /// Builder helper for Definitions that advertise host capabilities.
    pub fn with_host_capabilities(mut self, capabilities: Vec<HostCapabilityDeclaration>) -> Self {
        self.host_capabilities = capabilities;
        self
    }

    /// Builder helper for Definitions that must be hosted by another element.
    pub fn with_hosted_requirements(
        mut self,
        requirements: Vec<HostedRequirementDeclaration>,
    ) -> Self {
        self.hosted_requirements = requirements;
        self
    }

    /// Builder helper for emitters: stamp the slice B requirements
    /// onto the Definition's interface during body construction.
    pub fn with_external_context_requirements(
        mut self,
        requirements: Vec<crate::plugins::promotion::ExternalContextRequirement>,
    ) -> Self {
        self.external_context_requirements = requirements;
        self
    }

    /// PP-A2DB-2 slice C2: filter
    /// `external_context_requirements` to entries whose
    /// `classification` is `HostContract`. Lets validators /
    /// instantiation paths walk just the hosting-contract subset
    /// without re-implementing the filter at every call site.
    pub fn iter_host_contract_requirements(
        &self,
    ) -> impl Iterator<Item = &crate::plugins::promotion::ExternalContextRequirement> + '_ {
        self.external_context_requirements.iter().filter(|req| {
            matches!(
                req.classification,
                crate::plugins::promotion::ExternalRelationClassification::HostContract
            )
        })
    }
}

// ---------------------------------------------------------------------------
// Definition
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// DefinitionVisibility
// ---------------------------------------------------------------------------

/// Controls whether a `Definition` is advertised as a top-level public family
/// in the browser and MCP discovery, or is an internal composition part.
///
/// Per ADR-025 amendment 2026-05-21 and the Parametric Component Unification
/// Agreement: the Definition browser and `definition.list` MCP tool default to
/// showing only `PublicRoot` and `PublicVariant`; `InternalPart` definitions
/// are reachable through parent navigation, composition, and the optional
/// `include_internal` path — but are not advertised as user-pickable families.
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum DefinitionVisibility {
    /// Top-level reusable family; shown in the browser and discovery by default.
    #[default]
    PublicRoot,
    /// A shallow specialisation of a `PublicRoot` (e.g. a colour variant).
    /// Shown alongside its root in default discovery.
    PublicVariant,
    /// An internal implementation part (e.g. a shared truss member, window
    /// frame). Excluded from default browser/MCP listing; always reachable
    /// through composition, parent links, and the `include_internal` path.
    InternalPart,
}

impl DefinitionVisibility {
    /// Returns `true` for `PublicRoot` and `PublicVariant` — the set shown in
    /// the default browser listing and default MCP discovery.
    #[inline]
    pub fn is_public(self) -> bool {
        matches!(self, Self::PublicRoot | Self::PublicVariant)
    }

    /// Returns `true` only for `InternalPart`.
    #[inline]
    pub fn is_internal(self) -> bool {
        matches!(self, Self::InternalPart)
    }
}

/// A fully described, versioned template for a reusable modeled element.
///
/// `Definition`s are immutable once published; the `definition_version` is
/// bumped on every edit and used to propagate changes to all occurrences.
#[derive(Debug, Clone, Asset, TypePath)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct Definition {
    /// Globally unique identifier.
    pub id: DefinitionId,
    /// Optional reusable base definition that this definition specializes.
    pub base_definition_id: Option<DefinitionId>,
    /// Human-readable name displayed in the UI.
    pub name: String,
    /// Broad category of what this definition produces.
    pub definition_kind: DefinitionKind,
    /// Monotonically increasing version; bump whenever the definition changes.
    pub definition_version: DefinitionVersion,
    /// Typed parameter interface exposed to occurrences.
    pub interface: Interface,
    /// Canonical executable and representational body. This is the only
    /// persisted authority for evaluators, representations, expressions, and
    /// compound slots.
    pub body: DefinitionBody,
    /// Default material assignment for occurrences of this Definition.
    ///
    /// Per ADR-026 / ADR-043 / ADR-044 and the material architecture
    /// agreement, material is a first-class core slot rather than a
    /// `domain_data.architectural.material_assignment.material_id`
    /// JSON poke. PP-099 / PP-MATREL-1 slice 1 lands the data shape
    /// additively; legacy JSON sites continue to work in parallel
    /// until follow-up slices migrate them and remove the helper.
    pub material_assignment: Option<MaterialAssignment>,
    /// Visibility governs default browser and MCP discovery exposure.
    ///
    /// Defaults to `PublicRoot` so every existing persisted `Definition`
    /// round-trips as a public family — backward compatible.
    #[cfg_attr(feature = "model-api", schemars(default))]
    pub visibility: DefinitionVisibility,
    /// Domain-specific extension payload owned by higher-level products.
    ///
    /// Core treats this as opaque JSON and round-trips it unchanged.
    #[cfg_attr(feature = "model-api", schemars(default))]
    pub domain_data: Value,
    /// Versioned, non-authoritative references to external vocabulary
    /// concepts (ADR-068 §4). Many-to-many; part of the semantic digest.
    /// Omitted from the wire form when empty so existing digests are stable.
    #[cfg_attr(feature = "model-api", schemars(default))]
    pub semantic_references: SemanticReferenceSet,
}

impl Serialize for Definition {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        #[derive(Serialize)]
        struct DefinitionWire<'a> {
            id: &'a DefinitionId,
            #[serde(skip_serializing_if = "Option::is_none")]
            base_definition_id: &'a Option<DefinitionId>,
            name: &'a str,
            definition_kind: &'a DefinitionKind,
            definition_version: DefinitionVersion,
            interface: &'a Interface,
            body: &'a DefinitionBody,
            #[serde(skip_serializing_if = "Option::is_none")]
            material_assignment: &'a Option<MaterialAssignment>,
            #[serde(skip_serializing_if = "definition_visibility_is_public")]
            visibility: &'a DefinitionVisibility,
            domain_data: &'a Value,
            #[serde(skip_serializing_if = "SemanticReferenceSet::is_empty")]
            semantic_references: &'a SemanticReferenceSet,
        }

        DefinitionWire {
            id: &self.id,
            base_definition_id: &self.base_definition_id,
            name: &self.name,
            definition_kind: &self.definition_kind,
            definition_version: self.definition_version,
            interface: &self.interface,
            body: &self.body,
            material_assignment: &self.material_assignment,
            visibility: &self.visibility,
            domain_data: &self.domain_data,
            semantic_references: &self.semantic_references,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Definition {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct DefinitionWire {
            id: DefinitionId,
            #[serde(default)]
            base_definition_id: Option<DefinitionId>,
            name: String,
            definition_kind: DefinitionKind,
            definition_version: DefinitionVersion,
            interface: Interface,
            #[serde(default)]
            body: Option<DefinitionBody>,
            #[serde(default)]
            evaluators: Option<Vec<EvaluatorDecl>>,
            #[serde(default)]
            representations: Option<Vec<RepresentationDecl>>,
            #[serde(default)]
            compound: Option<CompoundDefinition>,
            #[serde(default)]
            material_assignment: Option<MaterialAssignment>,
            #[serde(default)]
            visibility: DefinitionVisibility,
            #[serde(default)]
            domain_data: Value,
            #[serde(default)]
            semantic_references: SemanticReferenceSet,
        }

        let wire = DefinitionWire::deserialize(deserializer)?;
        let legacy_body_present =
            wire.evaluators.is_some() || wire.representations.is_some() || wire.compound.is_some();
        if wire.body.is_some() && legacy_body_present {
            return Err(de::Error::custom(
                "Definition cannot contain both canonical 'body' and legacy evaluators/representations/compound fields",
            ));
        }
        let body = wire.body.unwrap_or_else(|| DefinitionBody {
            schema_version: DEFINITION_BODY_SCHEMA_VERSION,
            evaluators: wire.evaluators.unwrap_or_default(),
            representations: wire.representations.unwrap_or_default(),
            compound: wire.compound,
            plan: None,
        });
        body.validate_schema_version().map_err(de::Error::custom)?;

        Ok(Self {
            id: wire.id,
            base_definition_id: wire.base_definition_id,
            name: wire.name,
            definition_kind: wire.definition_kind,
            definition_version: wire.definition_version,
            interface: wire.interface,
            body,
            material_assignment: wire.material_assignment,
            visibility: wire.visibility,
            domain_data: wire.domain_data,
            semantic_references: wire.semantic_references,
        })
    }
}

/// Provenance reported by `Definition::resolve_material_assignment` and
/// downstream `occurrence.resolve` callers, describing where the
/// resolved `MaterialAssignment` originated.
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaterialProvenance {
    /// No material assignment is set anywhere in the resolution chain.
    None,
    /// The Definition's `material_assignment` default is in effect.
    DefinitionDefault,
    /// The OccurrenceIdentity's `material_override` is shadowing the
    /// Definition default.
    OccurrenceOverride,
    /// The Definition inherits a material from a base definition (no
    /// override at this level). Reserved for use once
    /// `merge_definition` resolves a non-trivial inheritance chain.
    InheritedSpecialization,
}

impl Definition {
    /// Returns `true` when this definition is `PublicRoot` — the primary
    /// user-facing top-level family.  Convenience wrapper for
    /// `visibility == DefinitionVisibility::PublicRoot`.
    #[inline]
    pub fn is_public_root(&self) -> bool {
        self.visibility == DefinitionVisibility::PublicRoot
    }

    /// Returns `true` when this definition is an `InternalPart`, i.e. it
    /// should be excluded from default browser and MCP discovery listings.
    #[inline]
    pub fn is_internal(&self) -> bool {
        self.visibility == DefinitionVisibility::InternalPart
    }

    /// Compute the deterministic digest PP-098 uses for future mesh cache keys.
    ///
    /// Only parameters marked `geometry_affecting` contribute to the hash.
    /// Parameter names are sorted so authoring-order churn does not split the
    /// cache, and nested JSON object keys are canonicalized before hashing.
    pub fn geometry_params_hash(
        &self,
        resolved_params: &HashMap<String, Value>,
    ) -> GeometryParamsHash {
        let mut params: Vec<&ParameterDef> = self
            .interface
            .parameters
            .0
            .iter()
            .filter(|param| param.geometry_affecting)
            .collect();
        params.sort_by(|left, right| left.name.cmp(&right.name));

        let mut hasher = blake3::Hasher::new();
        hash_tag(&mut hasher, "talos3d.geometry_params_hash.v1");
        for param in params {
            hash_tag(&mut hasher, "param");
            hash_str(&mut hasher, &param.name);
            let value = resolved_params
                .get(&param.name)
                .unwrap_or(&param.default_value);
            hash_canonical_json_value(&mut hasher, value);
        }

        GeometryParamsHash(format!("blake3:{}", hasher.finalize().to_hex()))
    }

    /// Resolve the effective material assignment for an occurrence of
    /// this Definition, given an optional `OccurrenceIdentity::material_override`.
    ///
    /// Resolution rule (per PP-099 acceptance):
    /// `OccurrenceIdentity.material_override` shadows
    /// `Definition.material_assignment`. The returned tuple's
    /// `MaterialProvenance` reports which slot the resolved binding came
    /// from, including `None` when neither side carries an assignment.
    pub fn resolve_material_assignment<'a>(
        &'a self,
        occurrence_override: Option<&'a MaterialAssignment>,
    ) -> (Option<&'a MaterialAssignment>, MaterialProvenance) {
        if let Some(over) = occurrence_override {
            return (Some(over), MaterialProvenance::OccurrenceOverride);
        }
        match &self.material_assignment {
            Some(default) => (Some(default), MaterialProvenance::DefinitionDefault),
            None => (None, MaterialProvenance::None),
        }
    }

    /// Migrate a legacy
    /// `domain_data.architectural.material_assignment.material_id`
    /// JSON poke into the new `Definition.material_assignment` slot.
    ///
    /// Behavior (PP-099 / PP-MATREL-1 slice 2):
    /// - If `self.material_assignment` is already `Some`, this is a
    ///   no-op (one-shot, idempotent — the new field always wins).
    /// - Otherwise, if `domain_data.architectural.material_assignment.material_id`
    ///   is a non-empty string `M`, the field is populated with
    ///   `Some(MaterialAssignment::Single(MaterialBinding::render_only(M)))`.
    /// - The legacy `domain_data` block is **not** stripped on
    ///   migration. Existing readers that consult
    ///   `domain_data.architectural.material_assignment` continue to
    ///   see the legacy data until slice 3 rewires them to prefer
    ///   the new slot.
    ///
    /// Returns `true` when migration produced a change, `false`
    /// otherwise. The boolean lets callers (e.g. project load,
    /// bundled-library seed) report aggregate counts without
    /// reparsing.
    pub fn migrate_legacy_material_assignment(&mut self) -> bool {
        if self.material_assignment.is_some() {
            return false;
        }
        let material_id = self
            .domain_data
            .get("architectural")
            .and_then(|a| a.get("material_assignment"))
            .and_then(|ma| ma.get("material_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let Some(material_id) = material_id else {
            return false;
        };
        self.material_assignment = Some(MaterialAssignment::Single(
            crate::plugins::materials::MaterialBinding::render_only(material_id),
        ));
        true
    }

    /// Stamp `templates` onto the Definition's compound body. If the
    /// Definition was a leaf, this upgrades it to compound with an
    /// otherwise-empty body. Returns `self` so it composes with other
    /// builder helpers.
    pub fn with_relation_templates(
        mut self,
        templates: Vec<crate::plugins::promotion::SemanticRelationTemplate>,
    ) -> Self {
        let compound = self
            .body
            .compound
            .get_or_insert_with(CompoundDefinition::default);
        compound.relation_templates = templates;
        self
    }

    /// Inspect the canonical body for migration or dependency defects that
    /// would make execution ambiguous. The result is deterministic and
    /// machine-readable so importers can report unsupported legacy content
    /// without guessing at a replacement.
    pub fn body_findings(&self) -> Vec<DefinitionBodyFinding> {
        let mut findings = Vec::new();
        for (index, evaluator) in self.body.evaluators.iter().enumerate() {
            if let EvaluatorDecl::PolygonExtrusion(polygon) = evaluator {
                polygon.height.collect_unsupported_legacy(
                    &format!("body.evaluators[{index}].height"),
                    &mut findings,
                );
                for (point, axes) in polygon.profile_xz.iter().enumerate() {
                    for (axis, expr) in axes.iter().enumerate() {
                        expr.collect_unsupported_legacy(
                            &format!("body.evaluators[{index}].profile_xz[{point}][{axis}]"),
                            &mut findings,
                        );
                    }
                }
            }
        }
        let Some(compound) = &self.body.compound else {
            return findings;
        };
        let input_names: HashSet<&str> = self
            .interface
            .parameters
            .0
            .iter()
            .map(|parameter| parameter.name.as_str())
            .collect();
        let derived_names: HashSet<&str> = compound
            .derived_parameters
            .iter()
            .map(|derived| derived.name.as_str())
            .collect();
        let mut derived_graph: HashMap<String, BTreeSet<String>> = HashMap::new();

        for derived in &compound.derived_parameters {
            let path = format!("derived_parameters.{}.expr", derived.name);
            derived
                .expr
                .collect_unsupported_legacy(&path, &mut findings);
            let dependencies = derived
                .expr
                .dependencies()
                .into_iter()
                .map(|dependency| canonical_dependency_name(&dependency).to_string())
                .collect::<BTreeSet<_>>();
            for dependency in &dependencies {
                if !input_names.contains(dependency.as_str())
                    && !derived_names.contains(dependency.as_str())
                {
                    findings.push(DefinitionBodyFinding::UnknownDerivedDependency {
                        derived_parameter: derived.name.clone(),
                        dependency: dependency.clone(),
                    });
                }
            }
            derived_graph.insert(
                derived.name.clone(),
                dependencies
                    .into_iter()
                    .filter(|dependency| derived_names.contains(dependency.as_str()))
                    .collect(),
            );
        }

        if let Some(cycle) = first_dependency_cycle(&derived_graph) {
            findings.push(DefinitionBodyFinding::DerivedDependencyCycle { cycle });
        }

        for constraint in &compound.constraints {
            constraint.expr.collect_unsupported_legacy(
                &format!("constraints.{}.expr", constraint.id),
                &mut findings,
            );
        }
        for slot in &compound.child_slots {
            let slot_path = format!("child_slots.{}", slot.slot_id);
            for binding in &slot.parameter_bindings {
                binding.expr.collect_unsupported_legacy(
                    &format!("{slot_path}.parameter_bindings.{}", binding.target_param),
                    &mut findings,
                );
            }
            collect_transform_unsupported(
                &slot.transform_binding,
                &format!("{slot_path}.transform_binding"),
                &mut findings,
            );
            if let Some(expr) = &slot.suppression_expr {
                expr.collect_unsupported_legacy(
                    &format!("{slot_path}.suppression_expr"),
                    &mut findings,
                );
            }
            if let SlotMultiplicity::Collection { count, layout } = &slot.multiplicity {
                if let SlotCount::DerivedFromExpr(expr) = count {
                    expr.collect_unsupported_legacy(
                        &format!("{slot_path}.multiplicity.count"),
                        &mut findings,
                    );
                }
                collect_layout_unsupported(
                    layout,
                    &format!("{slot_path}.multiplicity.layout"),
                    &mut findings,
                );
            }
        }
        findings
    }

    /// Validate internal structure and cross-definition references.
    pub fn validate_with<F>(&self, mut has_definition: F) -> Result<(), String>
    where
        F: FnMut(&DefinitionId) -> bool,
    {
        if let Some(refinement) = &self.interface.refinement {
            refinement.validate()?;
        }
        self.body.validate_schema_version()?;
        if self.body.evaluators.len() > 1 {
            return Err("A Definition body supports one geometry evaluator; use compound child slots for multiple parts".into());
        }
        for evaluator in &self.body.evaluators {
            if let EvaluatorDecl::FrozenMesh(mesh) = evaluator {
                super::frozen_mesh::evaluate(mesh)?;
                if self
                    .interface
                    .parameters
                    .0
                    .iter()
                    .any(|p| p.geometry_affecting)
                {
                    return Err(
                        "Frozen mesh parameters must be metadata only (geometry_affecting=false)"
                            .into(),
                    );
                }
                if !self
                    .body
                    .representations
                    .iter()
                    .any(|r| r.update_policy == Some(UpdatePolicy::Frozen))
                {
                    return Err("Frozen mesh requires an explicitly Frozen representation".into());
                }
            }
            if let EvaluatorDecl::DeformableMesh(mesh) = evaluator {
                super::deformable_mesh::validate(mesh)?;
                for parameter in mesh
                    .axes
                    .iter()
                    .map(|a| &a.parameter)
                    .chain(mesh.vertex_fields.iter().map(|f| &f.parameter))
                {
                    if !self
                        .interface
                        .parameters
                        .0
                        .iter()
                        .any(|p| &p.name == parameter && p.geometry_affecting)
                    {
                        return Err(format!(
                            "Deformable mesh requires geometry parameter '{}'",
                            parameter
                        ));
                    }
                }
            }
            if let EvaluatorDecl::PolygonExtrusion(polygon) = evaluator {
                super::polygon_evaluator::length_scale(polygon.coordinate_unit)?;
                if !(3..=256).contains(&polygon.profile_xz.len()) {
                    return Err("Polygon extrusion requires 3..=256 vertices".into());
                }
            }
        }
        if let Some(finding) = self.body_findings().into_iter().next() {
            return Err(format!(
                "Definition '{}' body finding: {finding:?}",
                self.name
            ));
        }
        let mut parameter_names = HashSet::new();
        for param in &self.interface.parameters.0 {
            if !parameter_names.insert(param.name.clone()) {
                return Err(format!(
                    "Definition '{}' contains duplicate parameter '{}'",
                    self.name, param.name
                ));
            }

            if !(param.override_policy == OverridePolicy::Required && param.default_value.is_null())
            {
                param.validate_value(
                    &param.default_value,
                    &format!("default value for parameter '{}'", param.name),
                )?;
            }

            if let Some(ParameterUnitFinding::UnknownLegacy {
                value,
                blocks_executable_fidelity: true,
                ..
            }) = param.unit_finding()
            {
                return Err(format!(
                    "Geometry-affecting parameter '{}' has unknown legacy unit '{}'; resolve it to a typed unit before validation or publication",
                    param.name, value
                ));
            }
        }

        if let Some(compound) = &self.body.compound {
            let mut anchor_ids = HashSet::new();
            for anchor in &compound.anchors {
                if !anchor_ids.insert(anchor.id.clone()) {
                    return Err(format!(
                        "Definition '{}' contains duplicate anchor '{}'",
                        self.name, anchor.id
                    ));
                }
            }

            let mut derived_names = HashSet::new();
            for derived in &compound.derived_parameters {
                if parameter_names.contains(&derived.name)
                    || !derived_names.insert(derived.name.clone())
                {
                    return Err(format!(
                        "Definition '{}' contains duplicate derived parameter '{}'",
                        self.name, derived.name
                    ));
                }
            }

            let mut constraint_ids = HashSet::new();
            for constraint in &compound.constraints {
                if !constraint_ids.insert(constraint.id.clone()) {
                    return Err(format!(
                        "Definition '{}' contains duplicate constraint '{}'",
                        self.name, constraint.id
                    ));
                }
            }

            let mut child_slot_ids = HashSet::new();
            for slot in &compound.child_slots {
                if !child_slot_ids.insert(slot.slot_id.clone()) {
                    return Err(format!(
                        "Definition '{}' contains duplicate child slot '{}'",
                        self.name, slot.slot_id
                    ));
                }
                if slot.definition_id == self.id {
                    return Err(format!(
                        "Definition '{}' cannot reference itself in child slot '{}'",
                        self.name, slot.slot_id
                    ));
                }
                if !has_definition(&slot.definition_id) {
                    return Err(format!(
                        "Definition '{}' child slot '{}' references missing definition '{}'",
                        self.name, slot.slot_id, slot.definition_id
                    ));
                }
                slot.validate_multiplicity()
                    .map_err(|error| error.to_string())?;
                if let Some(unit) = slot.transform_binding.translation_unit {
                    super::polygon_evaluator::length_scale(unit)?;
                }
                if let Some(translation) = &slot.transform_binding.translation {
                    if translation.len() != 3 {
                        return Err(format!(
                            "Definition '{}' child slot '{}' translation must contain exactly 3 expressions",
                            self.name, slot.slot_id
                        ));
                    }
                }
                if let Some(rotation) = &slot.transform_binding.rotation_euler_deg {
                    if rotation.len() != 3 {
                        return Err(format!(
                            "Definition '{}' child slot '{}' rotation_euler_deg must contain exactly 3 expressions",
                            self.name, slot.slot_id
                        ));
                    }
                }
            }
        }

        if self.base_definition_id.as_ref() == Some(&self.id) {
            return Err(format!(
                "Definition '{}' cannot inherit from itself",
                self.name
            ));
        }
        if let Some(base_definition_id) = &self.base_definition_id {
            if !has_definition(base_definition_id) {
                return Err(format!(
                    "Definition '{}' references missing base definition '{}'",
                    self.name, base_definition_id
                ));
            }
        }

        Ok(())
    }
}

fn canonical_dependency_name(path: &str) -> &str {
    path.rsplit('.').next().unwrap_or(path)
}

fn first_dependency_cycle(graph: &HashMap<String, BTreeSet<String>>) -> Option<Vec<String>> {
    fn visit(
        node: &str,
        graph: &HashMap<String, BTreeSet<String>>,
        states: &mut HashMap<String, u8>,
        stack: &mut Vec<String>,
    ) -> Option<Vec<String>> {
        match states.get(node).copied().unwrap_or_default() {
            1 => {
                let start = stack.iter().position(|name| name == node).unwrap_or(0);
                let mut cycle = stack[start..].to_vec();
                cycle.push(node.to_string());
                return Some(cycle);
            }
            2 => return None,
            _ => {}
        }
        states.insert(node.to_string(), 1);
        stack.push(node.to_string());
        if let Some(dependencies) = graph.get(node) {
            for dependency in dependencies {
                if let Some(cycle) = visit(dependency, graph, states, stack) {
                    return Some(cycle);
                }
            }
        }
        stack.pop();
        states.insert(node.to_string(), 2);
        None
    }

    let mut nodes = graph.keys().cloned().collect::<Vec<_>>();
    nodes.sort();
    let mut states = HashMap::new();
    let mut stack = Vec::new();
    for node in nodes {
        if let Some(cycle) = visit(&node, graph, &mut states, &mut stack) {
            return Some(cycle);
        }
    }
    None
}

fn collect_transform_unsupported(
    transform: &TransformBinding,
    path: &str,
    findings: &mut Vec<DefinitionBodyFinding>,
) {
    if let Some(translation) = &transform.translation {
        for (index, expr) in translation.iter().enumerate() {
            expr.collect_unsupported_legacy(&format!("{path}.translation[{index}]"), findings);
        }
    }
    if let Some(rotation) = &transform.rotation_euler_deg {
        for (index, expr) in rotation.iter().enumerate() {
            expr.collect_unsupported_legacy(
                &format!("{path}.rotation_euler_deg[{index}]"),
                findings,
            );
        }
    }
}

fn collect_layout_unsupported(
    layout: &SlotLayout,
    path: &str,
    findings: &mut Vec<DefinitionBodyFinding>,
) {
    match layout {
        SlotLayout::Linear {
            spacing, origin, ..
        } => {
            spacing.collect_unsupported_legacy(&format!("{path}.spacing"), findings);
            collect_transform_unsupported(origin, &format!("{path}.origin"), findings);
        }
        SlotLayout::Grid {
            count_u,
            spacing_u,
            count_v,
            spacing_v,
            origin,
            ..
        } => {
            for (name, expr) in [
                ("count_u", count_u),
                ("spacing_u", spacing_u),
                ("count_v", count_v),
                ("spacing_v", spacing_v),
            ] {
                expr.collect_unsupported_legacy(&format!("{path}.{name}"), findings);
            }
            collect_transform_unsupported(origin, &format!("{path}.origin"), findings);
        }
        SlotLayout::LitePattern { pattern } => {
            pattern.collect_unsupported_legacy(&format!("{path}.pattern"), findings);
        }
        SlotLayout::BySpacingFromHost { .. } => {}
    }
}

fn hash_tag(hasher: &mut blake3::Hasher, tag: &str) {
    hash_str(hasher, tag);
}

fn hash_str(hasher: &mut blake3::Hasher, value: &str) {
    hasher.update(&(value.len() as u64).to_le_bytes());
    hasher.update(value.as_bytes());
}

fn hash_canonical_json_value(hasher: &mut blake3::Hasher, value: &Value) {
    match value {
        Value::Null => hash_tag(hasher, "null"),
        Value::Bool(value) => {
            hash_tag(hasher, "bool");
            hasher.update(&[*value as u8]);
        }
        Value::Number(value) => {
            hash_tag(hasher, "number");
            hash_str(hasher, &value.to_string());
        }
        Value::String(value) => {
            hash_tag(hasher, "string");
            hash_str(hasher, value);
        }
        Value::Array(values) => {
            hash_tag(hasher, "array");
            hasher.update(&(values.len() as u64).to_le_bytes());
            for value in values {
                hash_canonical_json_value(hasher, value);
            }
        }
        Value::Object(values) => {
            hash_tag(hasher, "object");
            hasher.update(&(values.len() as u64).to_le_bytes());
            let mut entries: Vec<_> = values.iter().collect();
            entries.sort_by(|(left, _), (right, _)| left.cmp(right));
            for (key, value) in entries {
                hash_str(hasher, key);
                hash_canonical_json_value(hasher, value);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Libraries
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub enum DefinitionLibraryScope {
    DocumentLocal,
    /// Reusable definitions resident under a workspace library root
    /// (`<workspace-root>/.talos3d/libraries/<library-id>/...`),
    /// shared by everyone working in that workspace. Per
    /// `LIBRARY_PUBLICATION_BOUNDARY_AGREEMENT.md` (PP-100),
    /// workspace libraries may carry both mutable drafts and
    /// (eventually) immutable released revisions; PP-LIBPUB-1 slice
    /// 1 only adds the residency variant — released revisions land
    /// in PP-LIBPUB-2.
    WorkspaceLibrary,
    /// Signature-verified dynamic corpus library.
    SharedRelease,
    Bundled,
    ExternalFile,
}

/// Validation lifecycle for a workspace-library draft definition,
/// per `LIBRARY_PUBLICATION_BOUNDARY_AGREEMENT.md` (PP-100). A draft
/// can persist with `Blocked` status when host-contract / structural
/// validation fails; the agreement requires this so blocked
/// migration drafts can be staged for repair without being lost.
///
/// This is a per-`DefinitionLibrary` aggregate placeholder for slice
/// 1. Per-definition draft status, content-addressed
///    `DefinitionRevision`, and the `LockPolicy`/`SnapshotPolicy`
///    orthogonal axes land in PP-LIBPUB-2.
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
#[derive(Default)]
pub enum DefinitionDraftStatus {
    /// Draft is structurally valid (or has not been validated) and
    /// can be instantiated.
    #[default]
    Active,
    /// Draft persists in a blocked state — typically a host-contract
    /// failure during migration. Blocked drafts cannot become the
    /// resolved dependency for any occurrence until validation
    /// passes, but they are preserved on disk so users / agents can
    /// repair them rather than restart from scratch.
    Blocked {
        /// Human-readable reason. Slice 1 uses a free-form string;
        /// slice 2 will replace this with structured
        /// `HostingValidationResult` / Definition validation
        /// payloads.
        reason: String,
    },
}

impl DefinitionDraftStatus {
    pub fn is_blocked(&self) -> bool {
        matches!(self, Self::Blocked { .. })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct DefinitionLibrary {
    pub id: DefinitionLibraryId,
    pub name: String,
    pub scope: DefinitionLibraryScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub definitions: HashMap<DefinitionId, Definition>,
    /// PP-100 / PP-LIBPUB-1: workspace-library draft validation
    /// status. Defaults to `Active`; existing project files and
    /// bundled libraries omit the field and serde fills the default.
    /// Only meaningful when `scope == WorkspaceLibrary`; for other
    /// scopes the field is preserved verbatim across save/load but
    /// is not consulted by readers in slice 1.
    #[serde(default)]
    pub draft_status: DefinitionDraftStatus,
}

impl DefinitionLibrary {
    pub fn summary(&self) -> DefinitionLibrarySummary {
        DefinitionLibrarySummary {
            library_id: self.id.to_string(),
            name: self.name.clone(),
            scope: format!("{:?}", self.scope),
            definition_count: self.definitions.len(),
            source_path: self.source_path.clone(),
        }
    }

    pub fn get(&self, definition_id: &DefinitionId) -> Option<&Definition> {
        self.definitions.get(definition_id)
    }

    pub fn insert(&mut self, definition: Definition) {
        self.definitions.insert(definition.id.clone(), definition);
    }

    /// Run the PP-099 slice 2 legacy-material migration across every
    /// definition in the library. Returns the ids of definitions that
    /// were migrated, in deterministic order so callers can log a
    /// stable advisory.
    pub fn migrate_legacy_material_assignments(&mut self) -> Vec<DefinitionId> {
        let mut migrated: Vec<DefinitionId> = self
            .definitions
            .iter_mut()
            .filter_map(|(id, def)| def.migrate_legacy_material_assignment().then(|| id.clone()))
            .collect();
        migrated.sort_by(|a, b| a.0.cmp(&b.0));
        migrated
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DefinitionLibrarySummary {
    pub library_id: String,
    pub name: String,
    pub scope: String,
    pub definition_count: usize,
    pub source_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DefinitionLibraryFile {
    pub version: u32,
    pub library: DefinitionLibrary,
}

impl DefinitionLibraryFile {
    pub const VERSION: u32 = 1;
}

/// Provenance of a curator-released library: what the user sees marking the
/// library as curator-released and tying it to the failure modes it addresses.
/// Derived from the signed corpus and release manifest, never project data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct CuratorReleaseInfo {
    /// Exact released revision (content hash).
    pub revision: String,
    /// Unix seconds when this app first admitted this revision.
    pub first_seen_unix: u64,
    /// Public artifact id of the release manifest entry, when declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_id: Option<String>,
    /// Release title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Element classes the release declares it serves.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub element_classes: Vec<String>,
    /// Sequence of the signed manifest that declares this release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_sequence: Option<u64>,
    /// Public failure/gap keys this release declares it remedies, each as
    /// ordered `field -> value` pairs (for example `element_class`, `gap_kind`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remedies: Vec<std::collections::BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, Resource)]
pub struct DefinitionLibraryRegistry {
    libraries: HashMap<DefinitionLibraryId, DefinitionLibrary>,
    /// Curator-release provenance projection; derived, never persisted.
    #[serde(skip)]
    curator_releases: HashMap<DefinitionLibraryId, CuratorReleaseInfo>,
    /// Change stamp for UI caches; see [`RegistryGeneration`].
    #[serde(skip)]
    generation: RegistryGeneration,
}

impl DefinitionLibraryRegistry {
    /// Project bytes cannot assert current shared release admission.
    pub fn demote_unverified_shared_scopes(&mut self) {
        for library in self.libraries.values_mut() {
            if matches!(
                library.scope,
                DefinitionLibraryScope::Bundled | DefinitionLibraryScope::SharedRelease
            ) {
                library.scope = DefinitionLibraryScope::DocumentLocal;
                self.generation.bump();
            }
        }
    }

    pub fn remove(&mut self, id: &DefinitionLibraryId) -> Option<DefinitionLibrary> {
        let old = self.libraries.remove(id);
        if old.is_some() {
            self.curator_releases.remove(id);
            self.generation.bump();
        }
        old
    }

    /// Curator-release provenance of a library, if it is one.
    pub fn curator_release(&self, id: &DefinitionLibraryId) -> Option<&CuratorReleaseInfo> {
        self.curator_releases.get(id)
    }

    /// Set or clear provenance. Bumps the change stamp only on a real change.
    pub fn set_curator_release(
        &mut self,
        id: &DefinitionLibraryId,
        info: Option<CuratorReleaseInfo>,
    ) {
        if !self.libraries.contains_key(id) {
            return;
        }
        let changed = match info {
            Some(info) => {
                self.curator_releases
                    .insert(id.clone(), info.clone())
                    .as_ref()
                    != Some(&info)
            }
            None => self.curator_releases.remove(id).is_some(),
        };
        if changed {
            self.generation.bump();
        }
    }

    /// Current change stamp. Differs from the stamp of any prior observation
    /// if the registry could have changed since.
    pub fn generation(&self) -> RegistryGeneration {
        self.generation
    }

    pub fn insert(&mut self, library: DefinitionLibrary) {
        self.libraries.insert(library.id.clone(), library);
        self.generation.bump();
    }

    pub fn create_library(
        &mut self,
        name: impl Into<String>,
        scope: DefinitionLibraryScope,
        source_path: Option<String>,
    ) -> DefinitionLibraryId {
        let library = DefinitionLibrary {
            id: DefinitionLibraryId::new(),
            name: name.into(),
            scope,
            source_path,
            tags: vec![],
            definitions: HashMap::new(),
            draft_status: DefinitionDraftStatus::default(),
        };
        let id = library.id.clone();
        self.insert(library);
        id
    }

    pub fn get(&self, id: &DefinitionLibraryId) -> Option<&DefinitionLibrary> {
        self.libraries.get(id)
    }

    /// Mutable library access. Conservatively bumps the change stamp because
    /// the caller may edit the library through the returned reference.
    pub fn get_mut(&mut self, id: &DefinitionLibraryId) -> Option<&mut DefinitionLibrary> {
        self.generation.bump();
        self.libraries.get_mut(id)
    }

    pub fn list(&self) -> Vec<&DefinitionLibrary> {
        self.libraries.values().collect()
    }

    pub fn add_definition(
        &mut self,
        library_id: &DefinitionLibraryId,
        definition: Definition,
    ) -> Result<(), String> {
        let library = self
            .libraries
            .get_mut(library_id)
            .ok_or_else(|| format!("Definition library '{}' not found", library_id))?;
        library.insert(definition);
        self.generation.bump();
        Ok(())
    }

    /// Run the PP-099 slice 2 legacy-material migration across every
    /// definition in every library. Returns a per-library map keyed
    /// by `DefinitionLibraryId` whose value is the deterministic list
    /// of migrated definition ids in that library. Empty libraries
    /// are omitted from the map.
    pub fn migrate_legacy_material_assignments(
        &mut self,
    ) -> Vec<(DefinitionLibraryId, Vec<DefinitionId>)> {
        self.generation.bump();
        let mut report: Vec<(DefinitionLibraryId, Vec<DefinitionId>)> = self
            .libraries
            .iter_mut()
            .filter_map(|(id, library)| {
                let migrated = library.migrate_legacy_material_assignments();
                if migrated.is_empty() {
                    None
                } else {
                    Some((id.clone(), migrated))
                }
            })
            .collect();
        report.sort_by(|(a, _), (b, _)| a.0.cmp(&b.0));
        report
    }
}

// ---------------------------------------------------------------------------
// Override resolution types
// ---------------------------------------------------------------------------

/// Records where a resolved parameter value came from.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ValueProvenance {
    /// Value came from the definition's default.
    DefinitionDefault,
    /// Value was supplied by the occurrence as an override.
    OccurrenceOverride,
}

/// A fully resolved parameter value together with its provenance.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedParam {
    /// The resolved JSON value.
    pub value: serde_json::Value,
    /// Whether the value came from the definition or an occurrence override.
    pub provenance: ValueProvenance,
}

/// A map of parameter name → override value supplied by an occurrence.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OverrideMap(pub HashMap<String, serde_json::Value>);

impl OverrideMap {
    /// Return the override for the named parameter, if any.
    pub fn get(&self, name: &str) -> Option<&serde_json::Value> {
        self.0.get(name)
    }

    /// Insert or update an override.
    pub fn set(&mut self, name: impl Into<String>, value: serde_json::Value) {
        self.0.insert(name.into(), value);
    }

    /// Remove an override, returning its previous value if any.
    pub fn remove(&mut self, name: &str) -> Option<serde_json::Value> {
        self.0.remove(name)
    }

    /// Returns `true` if the map contains an override for `name`.
    pub fn contains(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }
}

// ---------------------------------------------------------------------------
// DefinitionSnapshot
// ---------------------------------------------------------------------------

/// Detached authored snapshot used for transactions, validation and persistence.
/// Live Definitions are owned by Bevy `Assets<Definition>`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DefinitionSnapshot {
    definitions: HashMap<DefinitionId, Definition>,
    /// Change stamp for UI caches; see [`RegistryGeneration`].
    #[serde(skip)]
    generation: RegistryGeneration,
}

impl DefinitionSnapshot {
    pub fn into_definitions(self) -> impl Iterator<Item = Definition> {
        self.definitions.into_values()
    }

    /// Current change stamp. Differs from the stamp of any prior observation
    /// if the registry could have changed since.
    pub fn generation(&self) -> RegistryGeneration {
        self.generation
    }

    /// Insert or replace a definition.
    pub fn insert(&mut self, def: Definition) {
        self.definitions.insert(def.id.clone(), def);
        self.generation.bump();
    }

    /// Look up a definition by id.
    pub fn get(&self, id: &DefinitionId) -> Option<&Definition> {
        self.definitions.get(id)
    }

    /// Return references to all registered definitions in arbitrary order.
    pub fn list(&self) -> Vec<&Definition> {
        self.definitions.values().collect()
    }

    /// Remove a definition, returning it if it existed.
    pub fn remove(&mut self, id: &DefinitionId) -> Option<Definition> {
        self.generation.bump();
        self.definitions.remove(id)
    }

    /// Run the PP-099 slice 2 legacy-material migration across every
    /// definition in the registry. Returns the ids of definitions
    /// that were migrated, in deterministic order so callers can log
    /// a stable advisory.
    pub fn migrate_legacy_material_assignments(&mut self) -> Vec<DefinitionId> {
        self.generation.bump();
        let mut migrated: Vec<DefinitionId> = self
            .definitions
            .iter_mut()
            .filter_map(|(id, def)| def.migrate_legacy_material_assignment().then(|| id.clone()))
            .collect();
        migrated.sort_by(|a, b| a.0.cmp(&b.0));
        migrated
    }
}

/// Shared semantic resolver for native live assets and detached authored snapshots.
/// Storage never changes Definition inheritance, constraints or override semantics.
pub trait DefinitionLookup {
    /// Runtime binding; detached snapshots intentionally have no asset identity.
    fn handle(&self, _id: &DefinitionId) -> Option<Handle<Definition>> {
        None
    }
    fn get(&self, id: &DefinitionId) -> Option<&Definition>;
    fn list(&self) -> Vec<&Definition>;
    fn generation(&self) -> RegistryGeneration;

    fn snapshot(&self) -> DefinitionSnapshot {
        DefinitionSnapshot {
            definitions: self
                .list()
                .into_iter()
                .map(|d| (d.id.clone(), d.clone()))
                .collect(),
            generation: self.generation(),
        }
    }

    /// `ids` plus every registered Definition whose evaluated content depends
    /// on one of them, transitively: compounds that place it in a child slot
    /// and variants derived from it through `base_definition_id`.
    ///
    /// A dependent keeps its own `definition_version`; this closure is how a
    /// change to a shared child reaches the occurrences of its consumers.
    fn with_dependents(&self, ids: &[DefinitionId]) -> HashSet<DefinitionId> {
        let mut dependents: HashMap<&DefinitionId, Vec<&DefinitionId>> = HashMap::new();
        for definition in self.list() {
            let slots =
                definition.body.compound.iter().flat_map(|compound| {
                    compound.child_slots.iter().map(|slot| &slot.definition_id)
                });
            for dependency in definition.base_definition_id.iter().chain(slots) {
                dependents
                    .entry(dependency)
                    .or_default()
                    .push(&definition.id);
            }
        }
        let mut closure = HashSet::new();
        let mut pending: Vec<DefinitionId> = ids.to_vec();
        while let Some(id) = pending.pop() {
            if let Some(direct) = dependents.get(&id) {
                pending.extend(
                    direct
                        .iter()
                        .filter(|dependent| !closure.contains(**dependent))
                        .map(|dependent| (*dependent).clone()),
                );
            }
            closure.insert(id);
        }
        closure
    }

    /// Validate a definition against the current registry.
    fn validate_definition(&self, def: &Definition) -> Result<(), String> {
        def.validate_with(|id| id == &def.id || self.get(id).is_some())?;

        let mut preview = self.snapshot();
        preview.insert(def.clone());
        let _ = preview.effective_definition(&def.id)?;
        Ok(())
    }

    /// Validate occurrence overrides against the target definition.
    fn validate_overrides(&self, id: &DefinitionId, overrides: &OverrideMap) -> Result<(), String> {
        self.validate_param_overrides(id, overrides, false)
    }

    /// Validate bound parameter values produced by an owning definition.
    ///
    /// Internal definition bindings are allowed to drive locked child
    /// parameters because those values are part of the family definition, not
    /// user-authored occurrence overrides.
    fn validate_bound_overrides(
        &self,
        id: &DefinitionId,
        overrides: &OverrideMap,
    ) -> Result<(), String> {
        self.validate_param_overrides(id, overrides, true)
    }

    fn validate_param_overrides(
        &self,
        id: &DefinitionId,
        overrides: &OverrideMap,
        allow_locked: bool,
    ) -> Result<(), String> {
        let def = self.effective_definition(id)?;

        for (name, value) in &overrides.0 {
            let parameter =
                def.interface.parameters.get(name).ok_or_else(|| {
                    format!("Definition '{}' has no parameter '{}'", def.name, name)
                })?;

            if !allow_locked && parameter.override_policy == OverridePolicy::Locked {
                return Err(format!(
                    "Parameter '{}' on definition '{}' is locked and cannot be overridden",
                    name, def.name
                ));
            }

            parameter.validate_value(value, &format!("override for parameter '{}'", name))?;
        }

        Ok(())
    }

    /// Resolve the effective parameter values for an occurrence and fail on
    /// invalid or missing required parameters.
    fn resolve_params_checked(
        &self,
        id: &DefinitionId,
        overrides: &OverrideMap,
    ) -> Result<HashMap<String, ResolvedParam>, String> {
        self.resolve_params_checked_internal(id, overrides, false)
    }

    /// Resolve effective parameter values when the inputs come from internal
    /// definition bindings instead of direct occurrence overrides.
    fn resolve_bound_params_checked(
        &self,
        id: &DefinitionId,
        overrides: &OverrideMap,
    ) -> Result<HashMap<String, ResolvedParam>, String> {
        self.resolve_params_checked_internal(id, overrides, true)
    }

    fn resolve_params_checked_internal(
        &self,
        id: &DefinitionId,
        overrides: &OverrideMap,
        allow_locked: bool,
    ) -> Result<HashMap<String, ResolvedParam>, String> {
        let def = self.effective_definition(id)?;
        self.validate_param_overrides(id, overrides, allow_locked)?;

        let mut resolved = HashMap::new();
        for param_def in &def.interface.parameters.0 {
            let (value, provenance) = if let Some(override_value) = overrides.get(&param_def.name) {
                (override_value.clone(), ValueProvenance::OccurrenceOverride)
            } else {
                if param_def.override_policy == OverridePolicy::Required
                    && param_def.default_value.is_null()
                {
                    return Err(format!(
                        "Definition '{}' requires an override for parameter '{}'",
                        def.name, param_def.name
                    ));
                }
                (
                    param_def.default_value.clone(),
                    ValueProvenance::DefinitionDefault,
                )
            };

            if !(param_def.override_policy == OverridePolicy::Required && value.is_null()) {
                param_def
                    .validate_value(&value, &format!("resolved value for '{}'", param_def.name))?;
            }

            resolved.insert(param_def.name.clone(), ResolvedParam { value, provenance });
        }

        Ok(resolved)
    }

    /// Resolve the effective parameter values for an occurrence.
    fn resolve_params(
        &self,
        id: &DefinitionId,
        overrides: &OverrideMap,
    ) -> Option<HashMap<String, ResolvedParam>> {
        self.resolve_params_checked(id, overrides).ok()
    }

    /// Resolve a definition together with any base-definition ancestry.
    fn effective_definition(&self, id: &DefinitionId) -> Result<Definition, String> {
        self.effective_definition_internal(id, &mut Vec::new())
    }

    fn effective_definition_internal(
        &self,
        id: &DefinitionId,
        stack: &mut Vec<DefinitionId>,
    ) -> Result<Definition, String> {
        if stack.contains(id) {
            let mut cycle = stack.iter().map(ToString::to_string).collect::<Vec<_>>();
            cycle.push(id.to_string());
            return Err(format!(
                "Definition inheritance cycle detected: {}",
                cycle.join(" -> ")
            ));
        }

        let definition = self
            .get(id)
            .cloned()
            .ok_or_else(|| format!("Definition '{}' not found", id))?;
        stack.push(id.clone());
        let effective = if let Some(base_definition_id) = &definition.base_definition_id {
            let base = self.effective_definition_internal(base_definition_id, stack)?;
            merge_definition(base, definition)
        } else {
            definition
        };
        stack.pop();
        Ok(effective)
    }
}

impl DefinitionLookup for DefinitionSnapshot {
    fn get(&self, id: &DefinitionId) -> Option<&Definition> {
        self.get(id)
    }
    fn list(&self) -> Vec<&Definition> {
        self.list()
    }
    fn generation(&self) -> RegistryGeneration {
        self.generation
    }
}

fn merge_definition(base: Definition, child: Definition) -> Definition {
    let Definition {
        id,
        base_definition_id,
        name,
        definition_kind,
        definition_version,
        interface,
        body,
        material_assignment,
        // Visibility comes from the child (the specialised definition).
        visibility,
        domain_data,
        semantic_references,
    } = child;

    let DefinitionBody {
        schema_version,
        evaluators,
        representations,
        compound,
        plan,
    } = body;

    let interface = merge_interface(base.interface, interface);

    // A specialization keeps its own external references; with none of its own
    // it inherits the base's (same rule as evaluators/representations).
    let semantic_references = if semantic_references.is_empty() {
        base.semantic_references
    } else {
        semantic_references
    };

    Definition {
        semantic_references,
        id,
        base_definition_id,
        name,
        definition_kind,
        definition_version,
        interface,
        body: DefinitionBody {
            schema_version,
            evaluators: if evaluators.is_empty() {
                base.body.evaluators
            } else {
                evaluators
            },
            representations: if representations.is_empty() {
                base.body.representations
            } else {
                representations
            },
            compound: merge_compound_definition(base.body.compound, compound),
            plan: plan.or(base.body.plan),
        },
        material_assignment: material_assignment.or(base.material_assignment),
        visibility,
        domain_data: merge_json_values(base.domain_data, domain_data),
    }
}

fn merge_interface(base: Interface, child: Interface) -> Interface {
    // External-context requirements: the child wins when it has any;
    // otherwise inherit from the base. This keeps the "promotion
    // recorded these requirements on the parent and the derived
    // variant didn't override" case clean while still allowing a
    // derived definition to clear or replace the requirement set.
    let external_context_requirements = if !child.external_context_requirements.is_empty() {
        child.external_context_requirements
    } else {
        base.external_context_requirements
    };
    Interface {
        refinement: child.refinement.or(base.refinement),
        parameters: merge_parameter_schema(base.parameters, child.parameters),
        void_declaration: child.void_declaration.or(base.void_declaration),
        host_capabilities: if child.host_capabilities.is_empty() {
            base.host_capabilities
        } else {
            child.host_capabilities
        },
        hosted_requirements: if child.hosted_requirements.is_empty() {
            base.hosted_requirements
        } else {
            child.hosted_requirements
        },
        external_context_requirements,
    }
}

fn merge_parameter_schema(base: ParameterSchema, child: ParameterSchema) -> ParameterSchema {
    let mut merged = base.0;
    for parameter in child.0 {
        if let Some(existing) = merged.iter_mut().find(|entry| entry.name == parameter.name) {
            *existing = parameter;
        } else {
            merged.push(parameter);
        }
    }
    ParameterSchema(merged)
}

fn merge_compound_definition(
    base: Option<CompoundDefinition>,
    child: Option<CompoundDefinition>,
) -> Option<CompoundDefinition> {
    match (base, child) {
        (Some(base), Some(child)) => Some(CompoundDefinition {
            child_slots: merge_named_items(base.child_slots, child.child_slots, |slot| {
                slot.slot_id.clone()
            }),
            anchors: merge_named_items(base.anchors, child.anchors, |anchor| anchor.id.clone()),
            derived_parameters: merge_named_items(
                base.derived_parameters,
                child.derived_parameters,
                |derived| derived.name.clone(),
            ),
            constraints: merge_named_items(base.constraints, child.constraints, |constraint| {
                constraint.id.clone()
            }),
            // Same inherit-or-replace semantics as `merge_interface`'s
            // external_context_requirements: a derived definition with
            // a non-empty template list overrides; otherwise inherit
            // from base.
            relation_templates: if !child.relation_templates.is_empty() {
                child.relation_templates
            } else {
                base.relation_templates
            },
        }),
        (Some(base), None) => Some(base),
        (None, Some(child)) => Some(child),
        (None, None) => None,
    }
}

fn merge_named_items<T, F>(base: Vec<T>, child: Vec<T>, key: F) -> Vec<T>
where
    F: Fn(&T) -> String,
{
    let mut merged = base;
    for item in child {
        let item_key = key(&item);
        if let Some(existing) = merged.iter_mut().find(|entry| key(entry) == item_key) {
            *existing = item;
        } else {
            merged.push(item);
        }
    }
    merged
}

fn merge_json_values(base: Value, child: Value) -> Value {
    match (base, child) {
        (base, Value::Null) => base,
        (Value::Object(mut base_map), Value::Object(child_map)) => {
            for (key, value) in child_map {
                let merged_value = if let Some(existing) = base_map.remove(&key) {
                    merge_json_values(existing, value)
                } else {
                    value
                };
                base_map.insert(key, merged_value);
            }
            Value::Object(base_map)
        }
        (_, child) => child,
    }
}

// ---------------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------------

fn validate_param_type(param_type: &ParamType, value: &Value, context: &str) -> Result<(), String> {
    match param_type {
        ParamType::Numeric if value.is_number() => Ok(()),
        ParamType::Boolean if value.is_boolean() => Ok(()),
        ParamType::StringVal if value.is_string() => Ok(()),
        ParamType::AxisRef if value.is_string() => Ok(()),
        ParamType::ParameterRef { .. } if value.is_string() => Ok(()),
        ParamType::Enum(variants) => {
            let Some(string_value) = value.as_str() else {
                return Err(format!("{context} must be a string enum value"));
            };
            if variants.iter().any(|variant| variant == string_value) {
                Ok(())
            } else {
                Err(format!(
                    "{context} must be one of [{}]",
                    variants.join(", ")
                ))
            }
        }
        ParamType::Numeric => Err(format!("{context} must be numeric")),
        ParamType::Boolean => Err(format!("{context} must be boolean")),
        ParamType::StringVal => Err(format!("{context} must be a string")),
        ParamType::AxisRef => Err(format!("{context} must be a host-frame axis reference")),
        ParamType::ParameterRef { side } => Err(format!(
            "{context} must be a parameter reference on the {side:?} side"
        )),
    }
}

fn validate_numeric_bound(
    value: &Value,
    bound: &Value,
    is_min: bool,
    context: &str,
) -> Result<(), String> {
    let Some(value) = value.as_f64() else {
        return Ok(());
    };
    let Some(bound) = bound.as_f64() else {
        return Ok(());
    };

    let is_valid = if is_min {
        value >= bound
    } else {
        value <= bound
    };
    if is_valid {
        Ok(())
    } else if is_min {
        Err(format!("{context} must be >= {bound}"))
    } else {
        Err(format!("{context} must be <= {bound}"))
    }
}

#[cfg(test)]
mod canonical_definition_body_tests {
    use super::*;
    use serde_json::json;

    fn legacy_definition_with_expr(expr: ExprNode) -> Value {
        json!({
            "id": "test.legacy-body",
            "name": "Legacy body",
            "definition_kind": "Solid",
            "definition_version": 7,
            "interface": {
                "parameters": [{
                    "name": "width",
                    "param_type": "Numeric",
                    "default_value": 2.0,
                    "override_policy": "Overridable",
                    "metadata": {
                        "unit": {"dimension": "length", "unit": "m"}
                    }
                }]
            },
            "evaluators": [],
            "representations": [],
            "compound": {
                "derived_parameters": [{
                    "name": "half_width",
                    "param_type": "Numeric",
                    "expr": serde_json::to_value(expr).unwrap(),
                    "dependencies": ["width"]
                }]
            },
            "domain_data": null
        })
    }

    #[test]
    fn legacy_peer_fields_migrate_and_reserialize_as_one_versioned_body() {
        let legacy = legacy_definition_with_expr(ExprNode::Div {
            left: Box::new(ExprNode::ParamRef {
                path: "self.width".into(),
            }),
            right: Box::new(ExprNode::Literal { value: json!(2.0) }),
        });
        let definition: Definition = serde_json::from_value(legacy).unwrap();
        assert_eq!(
            definition.body.schema_version,
            DEFINITION_BODY_SCHEMA_VERSION
        );
        let derived = &definition
            .body
            .compound
            .as_ref()
            .unwrap()
            .derived_parameters[0];
        assert_eq!(
            derived.expr.dependencies(),
            BTreeSet::from(["width".into()])
        );

        let encoded = serde_json::to_value(&definition).unwrap();
        assert_eq!(encoded["body"]["schema_version"], json!(1));
        assert!(encoded.get("evaluators").is_none());
        assert!(encoded.get("representations").is_none());
        assert!(encoded.get("compound").is_none());
        assert_eq!(
            encoded["body"]["compound"]["derived_parameters"][0]["expr"]["expr_kind"],
            json!("scalar")
        );

        let reloaded: Definition = serde_json::from_value(encoded).unwrap();
        let expr = &reloaded.body.compound.as_ref().unwrap().derived_parameters[0].expr;
        let value = expr
            .evaluate(
                &HashMap::from([("width".into(), json!(2.0))]),
                &HashMap::from([("width".into(), crate::plugins::units::Unit::M)]),
            )
            .unwrap();
        assert_eq!(value, json!(1.0));
    }

    #[test]
    fn legacy_nested_boolean_conditional_migrates_to_scalar_body_expression() {
        let expression = ExprNode::Mul {
            left: Box::new(ExprNode::ParamRef {
                path: "self.width".into(),
            }),
            right: Box::new(ExprNode::IfElse {
                condition: Box::new(ExprNode::ParamRef {
                    path: "self.enabled".into(),
                }),
                when_true: Box::new(ExprNode::Literal { value: json!(0.5) }),
                when_false: Box::new(ExprNode::Literal { value: json!(0.25) }),
            }),
        };
        let mut legacy = legacy_definition_with_expr(expression);
        legacy["interface"]["parameters"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": "enabled",
                "param_type": "Boolean",
                "default_value": true,
                "override_policy": "Overridable"
            }));

        let definition: Definition = serde_json::from_value(legacy).unwrap();
        assert!(definition.body_findings().is_empty());
        let expr = &definition
            .body
            .compound
            .as_ref()
            .unwrap()
            .derived_parameters[0]
            .expr;
        assert!(matches!(expr, BodyExpr::Scalar { .. }));

        let units = HashMap::from([("width".into(), crate::plugins::units::Unit::M)]);
        let enabled = expr
            .evaluate(
                &HashMap::from([
                    ("width".into(), json!(2.0)),
                    ("enabled".into(), json!(true)),
                ]),
                &units,
            )
            .unwrap();
        let disabled = expr
            .evaluate(
                &HashMap::from([
                    ("width".into(), json!(2.0)),
                    ("enabled".into(), json!(false)),
                ]),
                &units,
            )
            .unwrap();
        assert_eq!(enabled, json!(1.0));
        assert_eq!(disabled, json!(0.5));
    }

    #[test]
    fn canonical_and_legacy_body_authorities_cannot_coexist() {
        let mut value = legacy_definition_with_expr(ExprNode::Literal { value: json!(1.0) });
        value["body"] = json!({"schema_version": 1});
        let error = serde_json::from_value::<Definition>(value).unwrap_err();
        assert!(error
            .to_string()
            .contains("both canonical 'body' and legacy"));
    }

    #[test]
    fn unsupported_body_schema_version_is_rejected_during_load() {
        let mut value = legacy_definition_with_expr(ExprNode::Literal { value: json!(1.0) });
        value.as_object_mut().unwrap().remove("evaluators");
        value.as_object_mut().unwrap().remove("representations");
        value.as_object_mut().unwrap().remove("compound");
        value["body"] = json!({"schema_version": 99});
        let error = serde_json::from_value::<Definition>(value).unwrap_err();
        assert!(error
            .to_string()
            .contains("unsupported Definition body schema version 99"));
    }

    #[test]
    fn unsafe_legacy_construct_becomes_a_typed_blocking_finding() {
        let legacy = legacy_definition_with_expr(ExprNode::Add {
            left: Box::new(ExprNode::Eq {
                left: Box::new(ExprNode::ParamRef {
                    path: "width".into(),
                }),
                right: Box::new(ExprNode::Literal { value: json!(1.0) }),
            }),
            right: Box::new(ExprNode::Literal { value: json!(2.0) }),
        });
        let definition: Definition = serde_json::from_value(legacy).unwrap();
        assert!(matches!(
            definition.body_findings().as_slice(),
            [DefinitionBodyFinding::UnsupportedLegacyExpression { path, .. }]
                if path == "derived_parameters.half_width.expr"
        ));
        assert!(definition.validate_with(|_| false).is_err());
    }

    #[test]
    fn derived_dependencies_are_extracted_and_cycles_are_typed() {
        let definition = Definition {
            semantic_references: Default::default(),
            id: DefinitionId("test.cycle".into()),
            base_definition_id: None,
            name: "Cycle".into(),
            definition_kind: DefinitionKind::Solid,
            definition_version: 1,
            interface: Interface::default(),
            body: DefinitionBody::new(
                Vec::new(),
                Vec::new(),
                Some(CompoundDefinition {
                    derived_parameters: vec![
                        DerivedParameterDef {
                            name: "a".into(),
                            param_type: ParamType::Numeric,
                            expr: BodyExpr::Reference { path: "b".into() },
                            dependencies: Vec::new(),
                            metadata: ParameterMetadata::default(),
                        },
                        DerivedParameterDef {
                            name: "b".into(),
                            param_type: ParamType::Numeric,
                            expr: BodyExpr::Reference { path: "a".into() },
                            dependencies: Vec::new(),
                            metadata: ParameterMetadata::default(),
                        },
                    ],
                    ..Default::default()
                }),
            ),
            material_assignment: None,
            visibility: DefinitionVisibility::PublicRoot,
            domain_data: Value::Null,
        };
        assert!(definition.body_findings().iter().any(|finding| matches!(
            finding,
            DefinitionBodyFinding::DerivedDependencyCycle { cycle }
                if cycle == &vec!["a".to_string(), "b".to_string(), "a".to_string()]
        )));
    }
}

#[cfg(test)]
mod adr_026_phase_6c_tests {
    use super::*;

    #[test]
    fn representation_decl_new_uses_no_lod_or_policy_field() {
        let decl = RepresentationDecl::new(
            RepresentationKind::PrimaryGeometry,
            RepresentationRole::Body,
        );
        assert!(decl.lod.is_none());
        assert!(decl.update_policy.is_none());
    }

    #[test]
    fn representation_decl_effective_defaults_to_schematic_and_always() {
        let decl = RepresentationDecl::new(
            RepresentationKind::PrimaryGeometry,
            RepresentationRole::Body,
        );
        assert_eq!(decl.effective_lod(), LevelOfDetail::Schematic);
        assert_eq!(decl.effective_update_policy(), UpdatePolicy::Always);
    }

    #[test]
    fn representation_decl_new_detailed_carries_lod_and_policy() {
        let decl = RepresentationDecl::new_detailed(
            RepresentationKind::Reference,
            RepresentationRole::CoG,
            LevelOfDetail::Conceptual,
            UpdatePolicy::OnDemand,
        );
        assert_eq!(decl.lod, Some(LevelOfDetail::Conceptual));
        assert_eq!(decl.update_policy, Some(UpdatePolicy::OnDemand));
        assert_eq!(decl.effective_lod(), LevelOfDetail::Conceptual);
        assert_eq!(decl.effective_update_policy(), UpdatePolicy::OnDemand);
    }

    #[test]
    fn representation_role_new_variants_exist_and_serialize() {
        for kind in [
            RepresentationRole::Body,
            RepresentationRole::Axis,
            RepresentationRole::Footprint,
            RepresentationRole::BoundingBox,
            RepresentationRole::Annotation,
            RepresentationRole::CoG,
            RepresentationRole::Custom("vendor.qto".into()),
        ] {
            let json = serde_json::to_string(&kind).unwrap();
            let parsed: RepresentationRole = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, kind);
        }
    }

    #[test]
    fn representation_decl_round_trips_with_optional_fields_omitted() {
        let decl = RepresentationDecl::new(
            RepresentationKind::Annotation,
            RepresentationRole::Annotation,
        );
        let json = serde_json::to_string(&decl).unwrap();
        // Optional fields should be skipped on serialize when None.
        assert!(!json.contains("\"lod\""));
        assert!(!json.contains("\"update_policy\""));
        let parsed: RepresentationDecl = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.kind, decl.kind);
        assert_eq!(parsed.role, decl.role);
        assert!(parsed.lod.is_none());
        assert!(parsed.update_policy.is_none());
    }

    #[test]
    fn representation_decl_round_trips_with_optional_fields_set() {
        let decl = RepresentationDecl::new_detailed(
            RepresentationKind::PrimaryGeometry,
            RepresentationRole::Footprint,
            LevelOfDetail::Detailed,
            UpdatePolicy::Frozen,
        );
        let json = serde_json::to_string(&decl).unwrap();
        let parsed: RepresentationDecl = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.lod, Some(LevelOfDetail::Detailed));
        assert_eq!(parsed.update_policy, Some(UpdatePolicy::Frozen));
    }

    #[test]
    fn level_of_detail_default_is_schematic() {
        let lod: LevelOfDetail = Default::default();
        assert_eq!(lod, LevelOfDetail::Schematic);
    }

    #[test]
    fn update_policy_default_is_always() {
        let pol: UpdatePolicy = Default::default();
        assert_eq!(pol, UpdatePolicy::Always);
    }
}

#[cfg(test)]
mod pp_dhost_param_type_tests {
    use super::*;
    use crate::plugins::units::{ParameterUnit, QuantityDimension, Unit};
    use serde_json::json;

    #[test]
    fn existing_param_types_still_deserialize_from_library_json() {
        for (json_value, expected) in [
            (json!("Numeric"), ParamType::Numeric),
            (json!("Boolean"), ParamType::Boolean),
            (json!("StringVal"), ParamType::StringVal),
            (
                json!({"Enum": ["a", "b"]}),
                ParamType::Enum(vec!["a".into(), "b".into()]),
            ),
        ] {
            let parsed: ParamType = serde_json::from_value(json_value).unwrap();
            assert_eq!(parsed, expected);
        }
    }

    #[test]
    fn hosting_reference_param_types_round_trip() {
        for param_type in [
            ParamType::AxisRef,
            ParamType::ParameterRef {
                side: BindingSide::Host,
            },
            ParamType::ParameterRef {
                side: BindingSide::Hosted,
            },
        ] {
            let json = serde_json::to_value(&param_type).unwrap();
            let parsed: ParamType = serde_json::from_value(json).unwrap();
            assert_eq!(parsed, param_type);
        }
    }

    #[test]
    fn hosting_reference_param_types_validate_string_references() {
        let axis = ParameterDef {
            name: "host_normal_axis".into(),
            param_type: ParamType::AxisRef,
            default_value: json!("host.normal"),
            override_policy: OverridePolicy::Locked,
            geometry_affecting: true,
            metadata: ParameterMetadata::default(),
        };
        axis.validate_value(&json!("host.normal"), "axis").unwrap();
        assert!(axis.validate_value(&json!(42), "axis").is_err());

        let parameter_ref = ParameterDef {
            name: "host_wall_thickness".into(),
            param_type: ParamType::ParameterRef {
                side: BindingSide::Host,
            },
            default_value: json!("wall_thickness"),
            override_policy: OverridePolicy::Locked,
            geometry_affecting: true,
            metadata: ParameterMetadata::default(),
        };
        parameter_ref
            .validate_value(&json!("wall_thickness"), "parameter reference")
            .unwrap();
        assert!(parameter_ref
            .validate_value(&json!(false), "parameter reference")
            .is_err());
    }

    #[test]
    fn parameter_geometry_affecting_defaults_true_for_legacy_json() {
        let parameter: ParameterDef = serde_json::from_value(json!({
            "name": "finish_color",
            "param_type": "StringVal",
            "default_value": "white",
            "override_policy": "Overridable"
        }))
        .unwrap();

        assert!(parameter.geometry_affecting);
    }

    #[test]
    fn parameter_geometry_affecting_false_round_trips_explicitly() {
        let parameter = ParameterDef {
            name: "finish_color".into(),
            param_type: ParamType::StringVal,
            default_value: json!("white"),
            override_policy: OverridePolicy::Overridable,
            geometry_affecting: false,
            metadata: ParameterMetadata::default(),
        };

        let value = serde_json::to_value(&parameter).unwrap();
        assert_eq!(value["geometry_affecting"], json!(false));
        let back: ParameterDef = serde_json::from_value(value).unwrap();
        assert!(!back.geometry_affecting);
    }

    #[test]
    fn parameter_scale_behavior_round_trips_explicitly() {
        let parameter: ParameterDef = serde_json::from_value(json!({
            "name": "frame_face_width",
            "param_type": "Numeric",
            "default_value": 0.05,
            "override_policy": "Overridable",
            "metadata": {
                "unit": "m",
                "mutability": "Input",
                "scale_behavior": "fixed_world"
            }
        }))
        .unwrap();

        assert_eq!(
            parameter.metadata.scale_behavior,
            Some(ParameterScaleBehavior::FixedWorld)
        );
        assert_eq!(
            parameter.metadata.unit,
            Some(ParameterUnit::Typed {
                dimension: QuantityDimension::Length,
                unit: Unit::M,
            })
        );
        let value = serde_json::to_value(&parameter).unwrap();
        assert_eq!(value["metadata"]["scale_behavior"], json!("fixed_world"));
        assert_eq!(
            value["metadata"]["unit"],
            json!({"dimension": "length", "unit": "m"})
        );
    }

    #[test]
    fn unknown_legacy_unit_emits_typed_finding_and_blocks_geometry_definition() {
        let parameter: ParameterDef = serde_json::from_value(json!({
            "name": "width",
            "param_type": "Numeric",
            "default_value": 1.0,
            "override_policy": "Overridable",
            "metadata": { "unit": "furlong" }
        }))
        .unwrap();

        assert_eq!(
            parameter.unit_finding(),
            Some(ParameterUnitFinding::UnknownLegacy {
                parameter: "width".into(),
                value: "furlong".into(),
                blocks_executable_fidelity: true,
            })
        );

        let definition = Definition {
            semantic_references: Default::default(),
            id: DefinitionId("unknown-unit".into()),
            base_definition_id: None,
            name: "Unknown unit".into(),
            definition_kind: DefinitionKind::Solid,
            definition_version: 1,
            interface: Interface {
                refinement: None,
                parameters: ParameterSchema(vec![parameter]),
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

        let error = definition.validate_with(|_| false).unwrap_err();
        assert!(error.contains("unknown legacy unit 'furlong'"));
    }

    #[test]
    fn unknown_legacy_unit_is_retained_for_non_geometry_metadata() {
        let mut parameter: ParameterDef = serde_json::from_value(json!({
            "name": "catalog_value",
            "param_type": "Numeric",
            "default_value": 1.0,
            "override_policy": "Overridable",
            "geometry_affecting": false,
            "metadata": { "unit": "vendor_widget" }
        }))
        .unwrap();

        assert!(matches!(
            parameter.unit_finding(),
            Some(ParameterUnitFinding::UnknownLegacy {
                blocks_executable_fidelity: false,
                ..
            })
        ));
        assert!(parameter
            .validate_value(&json!(1.0), "catalog_value")
            .is_ok());

        parameter.metadata.unit = Some(ParameterUnit::typed(Unit::Count));
        assert_eq!(
            serde_json::to_value(&parameter).unwrap()["metadata"]["unit"],
            json!({"dimension": "count", "unit": "count"})
        );
    }

    #[test]
    fn hosted_occurrence_contract_scale_behaviors_cover_smart_resize_roles() {
        for (behavior, expected_json) in [
            (
                ParameterScaleBehavior::ScaleWithOccurrence,
                "scale_with_occurrence",
            ),
            (ParameterScaleBehavior::FixedWorld, "fixed_world"),
            (ParameterScaleBehavior::Ratio, "ratio"),
            (ParameterScaleBehavior::Semantic, "semantic"),
            (ParameterScaleBehavior::OpeningDriver, "opening_driver"),
            (
                ParameterScaleBehavior::AnchorPreserving,
                "anchor_preserving",
            ),
            (ParameterScaleBehavior::RepeatOrReflow, "repeat_or_reflow"),
            (ParameterScaleBehavior::Derived, "derived"),
        ] {
            let value = serde_json::to_value(behavior).unwrap();
            assert_eq!(value, json!(expected_json));
            let parsed: ParameterScaleBehavior = serde_json::from_value(value).unwrap();
            assert_eq!(parsed, behavior);
        }
    }

    #[test]
    fn hosted_occurrence_contract_interface_defaults_are_backward_compatible() {
        let interface: Interface = serde_json::from_value(json!({
            "parameters": []
        }))
        .unwrap();

        assert!(interface.host_capabilities.is_empty());
        assert!(interface.hosted_requirements.is_empty());
    }
}

// === PP-A2DB-2 slice C1: external_context_requirements on Interface =======

#[cfg(test)]
mod pp_a2db_2_external_context_tests {
    use super::*;
    use crate::plugins::identity::ElementId;
    use crate::plugins::promotion::{
        ExternalContextRequirement, ExternalRelationClassification, RelationEndpoint,
    };
    use serde_json::json;

    fn sample_requirement() -> ExternalContextRequirement {
        ExternalContextRequirement {
            relation_type: "hosted_on_wall".into(),
            classification: ExternalRelationClassification::HostContract,
            endpoint_in_definition: RelationEndpoint::Slot("frame".into()),
            descriptor_id: Some("hosted_on_wall".into()),
            host_contract_kind: None,
            source_relation_id: ElementId(30),
        }
    }

    #[test]
    fn interface_default_has_empty_external_context_requirements() {
        let i = Interface::default();
        assert!(i.external_context_requirements.is_empty());
    }

    #[test]
    fn interface_with_external_context_requirements_builder_writes_field() {
        let req = sample_requirement();
        let i = Interface::default().with_external_context_requirements(vec![req.clone()]);
        assert_eq!(i.external_context_requirements, vec![req]);
    }

    #[test]
    fn interface_skips_serializing_empty_external_context_requirements() {
        let i = Interface::default();
        let json = serde_json::to_string(&i).unwrap();
        assert!(
            !json.contains("external_context_requirements"),
            "an empty list should not appear in the serialized form to keep \
             pre-PP-A2DB-2 project files bit-stable; got: {json}"
        );
    }

    #[test]
    fn interface_serializes_non_empty_external_context_requirements() {
        let i = Interface::default().with_external_context_requirements(vec![sample_requirement()]);
        let json = serde_json::to_string(&i).unwrap();
        assert!(json.contains("external_context_requirements"));
        assert!(json.contains("hosted_on_wall"));
        // Round-trip.
        let back: Interface = serde_json::from_str(&json).unwrap();
        assert_eq!(back.external_context_requirements.len(), 1);
        assert_eq!(
            back.external_context_requirements[0].classification,
            ExternalRelationClassification::HostContract
        );
    }

    #[test]
    fn interface_loads_pre_pp_a2db_2_project_with_field_missing() {
        // Simulate an old project file that predates the new field.
        let legacy = json!({
            "parameters": [],
            "void_declaration": null,
        });
        let i: Interface = serde_json::from_value(legacy).unwrap();
        assert!(i.external_context_requirements.is_empty());
    }

    #[test]
    fn merge_interface_inherits_requirements_from_base_when_child_is_empty() {
        let base =
            Interface::default().with_external_context_requirements(vec![sample_requirement()]);
        let child = Interface::default();
        let merged = merge_interface(base.clone(), child);
        assert_eq!(
            merged.external_context_requirements,
            base.external_context_requirements
        );
    }

    #[test]
    fn merge_interface_replaces_requirements_when_child_has_any() {
        let base =
            Interface::default().with_external_context_requirements(vec![sample_requirement()]);
        let other = ExternalContextRequirement {
            relation_type: "near_room".into(),
            classification: ExternalRelationClassification::AdvisoryContext,
            endpoint_in_definition: RelationEndpoint::SelfRoot,
            descriptor_id: None,
            host_contract_kind: None,
            source_relation_id: ElementId(31),
        };
        let child = Interface::default().with_external_context_requirements(vec![other.clone()]);
        let merged = merge_interface(base, child);
        assert_eq!(merged.external_context_requirements, vec![other]);
    }
}

// === PP-097 PP-DPROMOTE-3a slice 1: slot multiplicity data shape ============

#[cfg(test)]
mod pp_097_slot_multiplicity_tests {
    use super::*;
    use serde_json::json;

    fn slot_with(multiplicity: SlotMultiplicity) -> ChildSlotDef {
        ChildSlotDef {
            slot_id: "lite".to_string(),
            role: "lite".to_string(),
            definition_id: DefinitionId("pane".to_string()),
            parameter_bindings: Vec::new(),
            transform_binding: TransformBinding::default(),
            suppression_expr: None,
            multiplicity,
        }
    }

    #[test]
    fn slot_multiplicity_default_is_single() {
        let m = SlotMultiplicity::default();
        assert!(matches!(m, SlotMultiplicity::Single));
        assert!(!m.is_collection());
    }

    #[test]
    fn slot_multiplicity_collection_reports_is_collection() {
        let m = SlotMultiplicity::Collection {
            layout: SlotLayout::Linear {
                axis: AxisRef("x".into()),
                spacing: ExprNode::Literal { value: json!(1.0) }.into(),
                origin: TransformBinding::default(),
            },
            count: SlotCount::Fixed(3),
        };
        assert!(m.is_collection());
    }

    #[test]
    fn child_slot_default_loads_pre_pp097_json_as_single() {
        // Pre-PP-097 JSON: no `multiplicity` key.
        let legacy = json!({
            "slot_id": "frame",
            "role": "frame",
            "definition_id": "lib.frame",
            "parameter_bindings": [],
            "transform_binding": {},
            "suppression_expr": null,
        });
        let slot: ChildSlotDef = serde_json::from_value(legacy).unwrap();
        assert!(matches!(slot.multiplicity, SlotMultiplicity::Single));
    }

    #[test]
    fn child_slot_collection_round_trips_through_serde() {
        let original = slot_with(SlotMultiplicity::Collection {
            layout: SlotLayout::Linear {
                axis: AxisRef("u".into()),
                spacing: ExprNode::Literal { value: json!(0.5) }.into(),
                origin: TransformBinding::default(),
            },
            count: SlotCount::Fixed(4),
        });
        let json = serde_json::to_string(&original).unwrap();
        assert!(json.contains("Collection"));
        let back: ChildSlotDef = serde_json::from_str(&json).unwrap();
        assert!(back.multiplicity.is_collection());
    }

    #[test]
    fn validate_rejects_fixed_zero_collection_count() {
        let slot = slot_with(SlotMultiplicity::Collection {
            layout: SlotLayout::Linear {
                axis: AxisRef("u".into()),
                spacing: ExprNode::Literal { value: json!(0.5) }.into(),
                origin: TransformBinding::default(),
            },
            count: SlotCount::Fixed(0),
        });
        let err = slot.validate_multiplicity().unwrap_err();
        assert!(matches!(
            err,
            SlotMultiplicityValidationError::FixedZeroCount { .. }
        ));
    }

    #[test]
    fn validate_rejects_collection_with_suppression_expr() {
        let mut slot = slot_with(SlotMultiplicity::Collection {
            layout: SlotLayout::Linear {
                axis: AxisRef("u".into()),
                spacing: ExprNode::Literal { value: json!(0.5) }.into(),
                origin: TransformBinding::default(),
            },
            count: SlotCount::Fixed(2),
        });
        slot.suppression_expr = Some(
            ExprNode::Literal {
                value: json!(false),
            }
            .into(),
        );
        let err = slot.validate_multiplicity().unwrap_err();
        assert!(matches!(
            err,
            SlotMultiplicityValidationError::SuppressionOnCollection { .. }
        ));
    }

    #[test]
    fn validate_accepts_single_with_suppression_expr() {
        let mut slot = slot_with(SlotMultiplicity::Single);
        slot.suppression_expr = Some(ExprNode::Literal { value: json!(true) }.into());
        assert!(slot.validate_multiplicity().is_ok());
    }

    #[test]
    fn validate_accepts_derived_count_zero_at_definition_time() {
        // DerivedFromExpr is evaluated at runtime; the validator
        // should not pre-reject expressions that may resolve to 0.
        // (The agreement requires runtime errors via
        // ConstraintSeverity::Error when the expression evaluates
        // to a negative or non-integer value; that's the
        // evaluation-time validator's job in slice 2.)
        let slot = slot_with(SlotMultiplicity::Collection {
            layout: SlotLayout::Linear {
                axis: AxisRef("u".into()),
                spacing: ExprNode::Literal { value: json!(0.5) }.into(),
                origin: TransformBinding::default(),
            },
            count: SlotCount::DerivedFromExpr(ExprNode::Literal { value: json!(0.0) }.into()),
        });
        assert!(slot.validate_multiplicity().is_ok());
    }

    #[test]
    fn slot_layout_grid_round_trips() {
        let layout = SlotLayout::Grid {
            axis_u: AxisRef("u".into()),
            count_u: ExprNode::Literal { value: json!(3) }.into(),
            spacing_u: ExprNode::Literal { value: json!(0.5) }.into(),
            axis_v: AxisRef("v".into()),
            count_v: ExprNode::Literal { value: json!(2) }.into(),
            spacing_v: ExprNode::Literal { value: json!(0.4) }.into(),
            origin: TransformBinding::default(),
        };
        let json_str = serde_json::to_string(&layout).unwrap();
        let back: SlotLayout = serde_json::from_str(&json_str).unwrap();
        match back {
            SlotLayout::Grid {
                count_u, count_v, ..
            } => match (count_u, count_v) {
                (
                    BodyExpr::Scalar {
                        expr: ScalarExpr::ContextualLit { value: u },
                    },
                    BodyExpr::Scalar {
                        expr: ScalarExpr::ContextualLit { value: v },
                    },
                ) => {
                    assert_eq!(u, 3.0);
                    assert_eq!(v, 2.0);
                }
                other => panic!("count_u/count_v should round-trip as Literal: {other:?}"),
            },
            _ => panic!("expected Grid layout after round-trip"),
        }
    }

    #[test]
    fn slot_layout_by_spacing_from_host_round_trips() {
        let layout = SlotLayout::BySpacingFromHost {
            host_param: ParameterRef {
                side: BindingSide::Host,
                name: "truss_spacing_mm".into(),
            },
            axis: AxisRef("x".into()),
        };
        let json = serde_json::to_string(&layout).unwrap();
        let back: SlotLayout = serde_json::from_str(&json).unwrap();
        match back {
            SlotLayout::BySpacingFromHost { host_param, axis } => {
                assert_eq!(host_param.side, BindingSide::Host);
                assert_eq!(host_param.name, "truss_spacing_mm");
                assert_eq!(axis.0, "x");
            }
            _ => panic!("expected BySpacingFromHost after round-trip"),
        }
    }
}

// === PP-098 PP-INSTANCE-1 slice 2: geometry parameter hashing ==============

#[cfg(test)]
mod pp_098_geometry_param_hash_tests {
    use super::*;
    use serde_json::{json, Map};
    use std::collections::HashMap;

    fn parameter(name: &str, default_value: Value, geometry_affecting: bool) -> ParameterDef {
        ParameterDef {
            name: name.to_string(),
            param_type: ParamType::StringVal,
            default_value,
            override_policy: OverridePolicy::Overridable,
            geometry_affecting,
            metadata: ParameterMetadata::default(),
        }
    }

    fn definition_with_params(params: Vec<ParameterDef>) -> Definition {
        Definition {
            semantic_references: Default::default(),
            visibility: DefinitionVisibility::PublicRoot,
            id: DefinitionId("hash.test".to_string()),
            base_definition_id: None,
            name: "Hash Test".to_string(),
            definition_kind: DefinitionKind::Solid,
            definition_version: 1,
            interface: Interface {
                refinement: None,
                parameters: ParameterSchema(params),
                void_declaration: None,
                host_capabilities: Vec::new(),
                hosted_requirements: Vec::new(),
                external_context_requirements: Vec::new(),
            },
            body: crate::plugins::modeling::definition::DefinitionBody::default(),
            material_assignment: None,
            domain_data: Value::Null,
        }
    }

    #[test]
    fn geometry_params_hash_ignores_non_geometry_parameters() {
        let definition = definition_with_params(vec![
            parameter("finish_color", json!("white"), false),
            parameter("width", json!(1.0), true),
        ]);
        let mut values = HashMap::new();
        values.insert("width".to_string(), json!(2.0));
        values.insert("finish_color".to_string(), json!("red"));
        let red = definition.geometry_params_hash(&values);

        values.insert("finish_color".to_string(), json!("blue"));
        let blue = definition.geometry_params_hash(&values);

        values.insert("width".to_string(), json!(3.0));
        let wider = definition.geometry_params_hash(&values);

        assert_eq!(red, blue);
        assert_ne!(red, wider);
    }

    #[test]
    fn geometry_params_hash_uses_defaults_for_missing_resolved_values() {
        let definition = definition_with_params(vec![
            parameter("finish_color", json!("white"), false),
            parameter("width", json!(1.0), true),
        ]);
        let empty = HashMap::new();
        let from_defaults = definition.geometry_params_hash(&empty);

        let mut explicit = HashMap::new();
        explicit.insert("width".to_string(), json!(1.0));
        explicit.insert("finish_color".to_string(), json!("black"));
        let from_explicit = definition.geometry_params_hash(&explicit);

        assert_eq!(from_defaults, from_explicit);
    }

    #[test]
    fn geometry_params_hash_is_independent_of_parameter_declaration_order() {
        let first = definition_with_params(vec![
            parameter("width", json!(1.0), true),
            parameter("height", json!(2.0), true),
        ]);
        let second = definition_with_params(vec![
            parameter("height", json!(2.0), true),
            parameter("width", json!(1.0), true),
        ]);
        let mut values = HashMap::new();
        values.insert("width".to_string(), json!(3.0));
        values.insert("height".to_string(), json!(4.0));

        assert_eq!(
            first.geometry_params_hash(&values),
            second.geometry_params_hash(&values)
        );
    }

    #[test]
    fn geometry_params_hash_canonicalizes_nested_object_keys() {
        let definition = definition_with_params(vec![parameter("profile", json!(null), true)]);

        let mut object_a = Map::new();
        object_a.insert("outer".to_string(), json!({"width": 3.0, "height": 4.0}));
        object_a.insert("inner".to_string(), json!({"height": 1.0, "width": 2.0}));

        let mut object_b = Map::new();
        object_b.insert("inner".to_string(), json!({"width": 2.0, "height": 1.0}));
        object_b.insert("outer".to_string(), json!({"height": 4.0, "width": 3.0}));

        let mut values_a = HashMap::new();
        values_a.insert("profile".to_string(), Value::Object(object_a));
        let mut values_b = HashMap::new();
        values_b.insert("profile".to_string(), Value::Object(object_b));

        assert_eq!(
            definition.geometry_params_hash(&values_a),
            definition.geometry_params_hash(&values_b)
        );
    }
}

// === PP-099 PP-MATREL-1 slice 1: material assignment relocation ============

#[cfg(test)]
mod pp_099_material_assignment_relocation_tests {
    use super::*;
    use crate::plugins::materials::{
        MaterialAssignment, MaterialBinding, MaterialLayer, MaterialLayerSet,
    };
    use serde_json::json;

    fn blank_definition_with_id(id: &str) -> Definition {
        Definition {
            semantic_references: Default::default(),
            visibility: DefinitionVisibility::PublicRoot,
            id: DefinitionId(id.to_string()),
            base_definition_id: None,
            name: format!("Test {id}"),
            definition_kind: DefinitionKind::Solid,
            definition_version: 1,
            interface: Interface {
                refinement: None,
                parameters: ParameterSchema::default(),
                void_declaration: None,
                host_capabilities: Vec::new(),
                hosted_requirements: Vec::new(),
                external_context_requirements: Vec::new(),
            },
            body: crate::plugins::modeling::definition::DefinitionBody::default(),
            material_assignment: None,
            domain_data: serde_json::Value::Null,
        }
    }

    fn single(material_id: &str) -> MaterialAssignment {
        MaterialAssignment::Single(MaterialBinding::render_only(material_id))
    }

    #[test]
    fn definition_default_has_no_material_assignment() {
        let def = blank_definition_with_id("a");
        assert!(def.material_assignment.is_none());
    }

    #[test]
    fn definition_loads_legacy_json_without_material_assignment_field() {
        // A pre-PP-099 definition serialized without the field must
        // still deserialize cleanly with `material_assignment: None`.
        let legacy = json!({
            "id": "lib.window",
            "name": "Window",
            "definition_kind": "Solid",
            "definition_version": 1,
            "interface": {
                "parameters": [],
                "external_context_requirements": []
            },
            "evaluators": [],
            "representations": [],
            "domain_data": null
        });
        let def: Definition = serde_json::from_value(legacy).unwrap();
        assert!(def.material_assignment.is_none());
    }

    #[test]
    fn definition_with_single_binding_round_trips_through_serde() {
        let mut def = blank_definition_with_id("b");
        def.material_assignment = Some(single("oak.solid"));
        let bytes = serde_json::to_string(&def).unwrap();
        // The serialized form should expose a `material_assignment`
        // tagged-union shape rather than nesting it under domain_data.
        assert!(bytes.contains("material_assignment"));
        let back: Definition = serde_json::from_str(&bytes).unwrap();
        assert!(matches!(
            back.material_assignment,
            Some(MaterialAssignment::Single(_))
        ));
        let render = back
            .material_assignment
            .as_ref()
            .and_then(|a| a.render_material_id(None));
        assert_eq!(render.as_deref(), Some("oak.solid"));
    }

    #[test]
    fn definition_with_layer_set_round_trips_through_serde() {
        let mut def = blank_definition_with_id("wall");
        def.material_assignment = Some(MaterialAssignment::LayerSet(MaterialLayerSet {
            layers: vec![
                MaterialLayer {
                    name: Some("gypsum_outer".into()),
                    thickness_mm: Some(13.0),
                    binding: MaterialBinding::render_only("gypsum.gwb"),
                },
                MaterialLayer {
                    name: Some("studs_with_insulation".into()),
                    thickness_mm: Some(140.0),
                    binding: MaterialBinding::render_only("rockwool.batt"),
                },
                MaterialLayer {
                    name: Some("vapour_barrier".into()),
                    thickness_mm: Some(0.2),
                    binding: MaterialBinding::render_only("polyethylene.vapour"),
                },
                MaterialLayer {
                    name: Some("gypsum_inner".into()),
                    thickness_mm: Some(13.0),
                    binding: MaterialBinding::render_only("gypsum.gwb"),
                },
            ],
        }));
        let bytes = serde_json::to_string(&def).unwrap();
        let back: Definition = serde_json::from_str(&bytes).unwrap();
        match &back.material_assignment {
            Some(MaterialAssignment::LayerSet(set)) => {
                assert_eq!(set.layers.len(), 4);
                let names: Vec<_> = set.layers.iter().map(|l| l.name.clone()).collect();
                assert_eq!(
                    names,
                    vec![
                        Some("gypsum_outer".into()),
                        Some("studs_with_insulation".into()),
                        Some("vapour_barrier".into()),
                        Some("gypsum_inner".into()),
                    ]
                );
            }
            other => panic!("expected LayerSet after round-trip, got {other:?}"),
        }
    }

    #[test]
    fn occurrence_identity_default_has_no_material_override() {
        use crate::plugins::modeling::occurrence::OccurrenceIdentity;
        let identity = OccurrenceIdentity::new(DefinitionId("d".into()), 1);
        assert!(identity.material_override.is_none());
    }

    #[test]
    fn occurrence_identity_loads_legacy_json_without_material_override_field() {
        use crate::plugins::modeling::occurrence::OccurrenceIdentity;
        let legacy = json!({
            "definition_id": "lib.window",
            "definition_version": 1,
            "overrides": {},
            "domain_data": null
        });
        let identity: OccurrenceIdentity = serde_json::from_value(legacy).unwrap();
        assert!(identity.material_override.is_none());
    }

    #[test]
    fn occurrence_identity_with_material_override_round_trips() {
        use crate::plugins::modeling::occurrence::OccurrenceIdentity;
        let mut identity = OccurrenceIdentity::new(DefinitionId("d".into()), 1);
        identity.material_override = Some(single("walnut.veneer"));
        let bytes = serde_json::to_string(&identity).unwrap();
        assert!(bytes.contains("material_override"));
        let back: OccurrenceIdentity = serde_json::from_str(&bytes).unwrap();
        let render = back
            .material_override
            .as_ref()
            .and_then(|a| a.render_material_id(None));
        assert_eq!(render.as_deref(), Some("walnut.veneer"));
    }

    #[test]
    fn resolve_returns_none_when_neither_default_nor_override_is_set() {
        let def = blank_definition_with_id("e");
        let (resolved, prov) = def.resolve_material_assignment(None);
        assert!(resolved.is_none());
        assert_eq!(prov, MaterialProvenance::None);
    }

    #[test]
    fn resolve_returns_definition_default_when_override_absent() {
        let mut def = blank_definition_with_id("f");
        def.material_assignment = Some(single("oak.solid"));
        let (resolved, prov) = def.resolve_material_assignment(None);
        assert_eq!(prov, MaterialProvenance::DefinitionDefault);
        assert_eq!(
            resolved.and_then(|a| a.render_material_id(None)).as_deref(),
            Some("oak.solid"),
        );
    }

    #[test]
    fn resolve_override_shadows_definition_default() {
        let mut def = blank_definition_with_id("g");
        def.material_assignment = Some(single("oak.solid"));
        let over = single("walnut.veneer");
        let (resolved, prov) = def.resolve_material_assignment(Some(&over));
        assert_eq!(prov, MaterialProvenance::OccurrenceOverride);
        assert_eq!(
            resolved.and_then(|a| a.render_material_id(None)).as_deref(),
            Some("walnut.veneer"),
        );
    }

    #[test]
    fn resolve_override_reports_override_provenance_even_with_no_default() {
        let def = blank_definition_with_id("h");
        let over = single("brushed.steel");
        let (resolved, prov) = def.resolve_material_assignment(Some(&over));
        assert_eq!(prov, MaterialProvenance::OccurrenceOverride);
        assert_eq!(
            resolved.and_then(|a| a.render_material_id(None)).as_deref(),
            Some("brushed.steel"),
        );
    }

    #[test]
    fn merge_definition_child_material_overrides_base() {
        // When the child definition has a material_assignment and the
        // base also has one, the child wins (mirrors how `evaluators`,
        // `representations`, and other declarable slots merge).
        let mut base = blank_definition_with_id("base");
        base.material_assignment = Some(single("base.material"));
        let mut child = blank_definition_with_id("child");
        child.base_definition_id = Some(base.id.clone());
        child.material_assignment = Some(single("child.material"));

        let merged = merge_definition(base, child);
        let render = merged
            .material_assignment
            .as_ref()
            .and_then(|a| a.render_material_id(None));
        assert_eq!(render.as_deref(), Some("child.material"));
    }

    #[test]
    fn merge_definition_inherits_base_material_when_child_unset() {
        // If the derived (child) definition does not set its own
        // material_assignment, the merge should inherit the base's.
        let mut base = blank_definition_with_id("base2");
        base.material_assignment = Some(single("base.material"));
        let mut child = blank_definition_with_id("child2");
        child.base_definition_id = Some(base.id.clone());
        child.material_assignment = None;

        let merged = merge_definition(base, child);
        let render = merged
            .material_assignment
            .as_ref()
            .and_then(|a| a.render_material_id(None));
        assert_eq!(render.as_deref(), Some("base.material"));
    }

    // === PP-099 PP-MATREL-1 slice 2: load-path migration tests ============

    fn legacy_material_def(id: &str, legacy_material_id: &str) -> Definition {
        let mut def = blank_definition_with_id(id);
        def.domain_data = json!({
            "architectural": {
                "material_assignment": { "material_id": legacy_material_id }
            }
        });
        def
    }

    #[test]
    fn migrate_no_op_when_no_legacy_data_present() {
        let mut def = blank_definition_with_id("clean");
        let migrated = def.migrate_legacy_material_assignment();
        assert!(!migrated);
        assert!(def.material_assignment.is_none());
    }

    #[test]
    fn migrate_populates_new_field_from_legacy_material_id() {
        let mut def = legacy_material_def("legacy", "builtin.glass.blue_tint_glazing_80");
        let migrated = def.migrate_legacy_material_assignment();
        assert!(migrated);
        let render = def
            .material_assignment
            .as_ref()
            .and_then(|a| a.render_material_id(None));
        assert_eq!(
            render.as_deref(),
            Some("builtin.glass.blue_tint_glazing_80")
        );
    }

    #[test]
    fn migrate_leaves_legacy_domain_data_intact() {
        // Slice 2 design: don't strip on migration. Existing readers
        // that consult `domain_data.architectural.material_assignment`
        // continue to see the legacy data until slice 3 rewires them.
        let mut def = legacy_material_def("legacy", "builtin.oak");
        def.migrate_legacy_material_assignment();
        let still_there = def
            .domain_data
            .get("architectural")
            .and_then(|a| a.get("material_assignment"))
            .and_then(|ma| ma.get("material_id"))
            .and_then(serde_json::Value::as_str);
        assert_eq!(still_there, Some("builtin.oak"));
    }

    #[test]
    fn migrate_is_idempotent_when_new_field_already_set() {
        // If the new field is already set, the migration is a no-op
        // even if legacy data is also present (the new field always
        // wins).
        let mut def = legacy_material_def("both", "loser.material");
        def.material_assignment = Some(single("winner.material"));
        let migrated = def.migrate_legacy_material_assignment();
        assert!(!migrated);
        let render = def
            .material_assignment
            .as_ref()
            .and_then(|a| a.render_material_id(None));
        assert_eq!(render.as_deref(), Some("winner.material"));
    }

    #[test]
    fn migrate_treats_empty_or_missing_legacy_string_as_no_op() {
        // Empty string and missing material_id key both leave the
        // new field None.
        let mut empty = blank_definition_with_id("empty_legacy");
        empty.domain_data = json!({
            "architectural": { "material_assignment": { "material_id": "  " } }
        });
        assert!(!empty.migrate_legacy_material_assignment());
        assert!(empty.material_assignment.is_none());

        let mut shapeless = blank_definition_with_id("shapeless_legacy");
        shapeless.domain_data = json!({
            "architectural": { "material_assignment": { "other": 1 } }
        });
        assert!(!shapeless.migrate_legacy_material_assignment());
        assert!(shapeless.material_assignment.is_none());
    }

    #[test]
    fn migrate_running_twice_is_a_no_op_after_first_pass() {
        let mut def = legacy_material_def("twice", "builtin.copper");
        assert!(def.migrate_legacy_material_assignment());
        // Second pass should report no change because the new field
        // is now populated.
        assert!(!def.migrate_legacy_material_assignment());
    }

    #[test]
    fn registry_bulk_migration_returns_sorted_ids() {
        let mut registry = DefinitionSnapshot::default();
        registry.insert(legacy_material_def("zeta.def", "z"));
        registry.insert(legacy_material_def("alpha.def", "a"));
        registry.insert(blank_definition_with_id("clean.def"));

        let migrated = registry.migrate_legacy_material_assignments();
        let ids: Vec<&str> = migrated.iter().map(|id| id.0.as_str()).collect();
        assert_eq!(ids, vec!["alpha.def", "zeta.def"]);

        // Idempotent: a second pass yields no migrations.
        assert!(registry.migrate_legacy_material_assignments().is_empty());
    }

    #[test]
    fn library_bulk_migration_visits_every_definition() {
        let mut library = DefinitionLibrary {
            id: DefinitionLibraryId("lib.test".to_string()),
            name: "Test".to_string(),
            scope: DefinitionLibraryScope::DocumentLocal,
            source_path: None,
            tags: Vec::new(),
            definitions: HashMap::new(),
            draft_status: DefinitionDraftStatus::default(),
        };
        library.insert(legacy_material_def("foo.legacy", "foo.material"));
        library.insert(legacy_material_def("bar.legacy", "bar.material"));
        library.insert(blank_definition_with_id("baz.clean"));

        let migrated = library.migrate_legacy_material_assignments();
        let ids: Vec<&str> = migrated.iter().map(|id| id.0.as_str()).collect();
        assert_eq!(ids, vec!["bar.legacy", "foo.legacy"]);

        // After migration, the new field is populated on the migrated
        // entries and untouched on the clean entry.
        let foo = library.get(&DefinitionId("foo.legacy".into())).unwrap();
        let render = foo
            .material_assignment
            .as_ref()
            .and_then(|a| a.render_material_id(None));
        assert_eq!(render.as_deref(), Some("foo.material"));
        assert!(library
            .get(&DefinitionId("baz.clean".into()))
            .unwrap()
            .material_assignment
            .is_none());
    }

    #[test]
    fn library_registry_bulk_migration_reports_per_library() {
        let mut registry = DefinitionLibraryRegistry::default();
        let lib_a_id = DefinitionLibraryId("lib.a".to_string());
        let lib_b_id = DefinitionLibraryId("lib.b".to_string());

        let mut lib_a = DefinitionLibrary {
            id: lib_a_id.clone(),
            name: "A".to_string(),
            scope: DefinitionLibraryScope::DocumentLocal,
            source_path: None,
            tags: Vec::new(),
            definitions: HashMap::new(),
            draft_status: DefinitionDraftStatus::default(),
        };
        lib_a.insert(legacy_material_def("a1", "amat1"));
        lib_a.insert(blank_definition_with_id("a2_clean"));

        let mut lib_b = DefinitionLibrary {
            id: lib_b_id.clone(),
            name: "B".to_string(),
            scope: DefinitionLibraryScope::DocumentLocal,
            source_path: None,
            tags: Vec::new(),
            definitions: HashMap::new(),
            draft_status: DefinitionDraftStatus::default(),
        };
        lib_b.insert(blank_definition_with_id("b1_clean"));

        registry.insert(lib_a);
        registry.insert(lib_b);

        let report = registry.migrate_legacy_material_assignments();
        assert_eq!(
            report.len(),
            1,
            "lib.b had no legacy data, should be omitted"
        );
        let (reported_id, ids) = &report[0];
        assert_eq!(reported_id, &lib_a_id);
        let id_strs: Vec<&str> = ids.iter().map(|id| id.0.as_str()).collect();
        assert_eq!(id_strs, vec!["a1"]);
    }
}

// === PP-100 PP-LIBPUB-1 slice 1: workspace-library data shape =============

#[cfg(test)]
mod pp_100_workspace_library_tests {
    use super::*;
    use serde_json::json;

    fn empty_library_with_scope(id: &str, scope: DefinitionLibraryScope) -> DefinitionLibrary {
        DefinitionLibrary {
            id: DefinitionLibraryId(id.to_string()),
            name: format!("Library {id}"),
            scope,
            source_path: None,
            tags: Vec::new(),
            definitions: HashMap::new(),
            draft_status: DefinitionDraftStatus::default(),
        }
    }

    #[test]
    fn definition_draft_status_default_is_active() {
        let status = DefinitionDraftStatus::default();
        assert_eq!(status, DefinitionDraftStatus::Active);
        assert!(!status.is_blocked());
    }

    #[test]
    fn workspace_library_scope_round_trips_through_serde() {
        let lib = empty_library_with_scope("ws.acme", DefinitionLibraryScope::WorkspaceLibrary);
        let bytes = serde_json::to_string(&lib).unwrap();
        assert!(bytes.contains("WorkspaceLibrary"));
        let back: DefinitionLibrary = serde_json::from_str(&bytes).unwrap();
        assert_eq!(back.scope, DefinitionLibraryScope::WorkspaceLibrary);
    }

    #[test]
    fn legacy_library_json_without_draft_status_field_loads_as_active() {
        // A pre-PP-100 bundled-library JSON serializes without the
        // `draft_status` key. Serde must default it to Active so the
        // file deserializes unchanged.
        let legacy = json!({
            "id": "reference.body.compound-parts-library",
            "name": "Reference Compound Parts Library",
            "scope": "Bundled",
            "tags": [],
            "definitions": {}
        });
        let lib: DefinitionLibrary = serde_json::from_value(legacy).unwrap();
        assert_eq!(lib.scope, DefinitionLibraryScope::Bundled);
        assert_eq!(lib.draft_status, DefinitionDraftStatus::Active);
    }

    #[test]
    fn legacy_library_scope_variants_still_deserialize() {
        // PP-100 only ADDS a variant; existing scope values must
        // continue to deserialize cleanly (no rename, no untagged
        // shape change).
        let document_local: DefinitionLibrary = serde_json::from_value(json!({
            "id": "doc.lib",
            "name": "Project local",
            "scope": "DocumentLocal",
            "tags": [],
            "definitions": {}
        }))
        .unwrap();
        assert_eq!(document_local.scope, DefinitionLibraryScope::DocumentLocal);

        let bundled: DefinitionLibrary = serde_json::from_value(json!({
            "id": "bundle.lib",
            "name": "Bundled",
            "scope": "Bundled",
            "tags": [],
            "definitions": {}
        }))
        .unwrap();
        assert_eq!(bundled.scope, DefinitionLibraryScope::Bundled);

        let external: DefinitionLibrary = serde_json::from_value(json!({
            "id": "ext.lib",
            "name": "External",
            "scope": "ExternalFile",
            "tags": [],
            "definitions": {}
        }))
        .unwrap();
        assert_eq!(external.scope, DefinitionLibraryScope::ExternalFile);
    }

    #[test]
    fn blocked_draft_status_round_trips_with_reason() {
        let mut lib = empty_library_with_scope("ws.team", DefinitionLibraryScope::WorkspaceLibrary);
        lib.draft_status = DefinitionDraftStatus::Blocked {
            reason: "host_contract validation failed during migration: \
                     wall_opening clearance envelope (id=op.1) collides with \
                     adjacent column"
                .to_string(),
        };
        let bytes = serde_json::to_string(&lib).unwrap();
        assert!(bytes.contains("blocked"));
        let back: DefinitionLibrary = serde_json::from_str(&bytes).unwrap();
        match &back.draft_status {
            DefinitionDraftStatus::Blocked { reason } => {
                assert!(reason.contains("clearance envelope"));
                assert!(reason.contains("op.1"));
            }
            other => panic!("expected Blocked draft_status after round-trip, got {other:?}"),
        }
        assert!(back.draft_status_is_blocked_helper_check());
    }

    #[test]
    fn create_library_assigns_default_draft_status() {
        let mut registry = DefinitionLibraryRegistry::default();
        let id = registry.create_library(
            "Workspace test",
            DefinitionLibraryScope::WorkspaceLibrary,
            None,
        );
        let lib = registry.get(&id).expect("library should exist");
        assert_eq!(lib.draft_status, DefinitionDraftStatus::Active);
        assert_eq!(lib.scope, DefinitionLibraryScope::WorkspaceLibrary);
    }

    /// Helper used by `blocked_draft_status_round_trips_with_reason`
    /// — illustrates that the blocked check is inspectable on a
    /// loaded library, not just on the freshly-constructed value.
    impl DefinitionLibrary {
        fn draft_status_is_blocked_helper_check(&self) -> bool {
            self.draft_status.is_blocked()
        }
    }
}
