//! Domain-neutral Draft policy hook (ADR-026, ADR-067).
//!
//! A [`DraftPolicy`] is how a domain capability gives *model-bearing* strokes
//! and shapes drawn in a Draft a meaning, without core knowing what the domain
//! is. A policy maps a [`DraftGesture`] (a typed intent plus a plane-coordinate
//! shape) to exactly one of:
//!
//! - a [`ResolvedRequest`]: a registered edit request kind and its parameters,
//!   which core then plans through the shared
//!   [`EditRequestRegistry`](crate::plugins::authored_edit_plan::requests::EditRequestRegistry)
//!   into one exact `AuthoredEditPlan`; or
//! - a [`PolicyRefusal`] carrying assumptions, unresolved decisions and, where
//!   no governed path exists, a [`CorpusGapHint`].
//!
//! Nothing here persists geometry. The only durable state is the
//! [`DraftPolicyBinding`] on the Draft, so a model-bearing gesture can never
//! become parallel drawing geometry: ordinary labels, lines and dimensions stay
//! Draft annotations created through the annotation commands.
//!
//! The interactive tool (`model_tool`), the MCP command
//! `drafting.preview_model_request` and any other client call the same
//! [`plan_model_request`], so a gesture and an agent request with the same
//! inputs yield the same request, assumptions and plan content.

use std::{collections::BTreeMap, sync::Arc};

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::plugins::{
    authored_edit_plan::{requests::EditRequestRegistry, AuthoredEditPlan, InteractionId},
    commands::find_entity_by_element_id_readonly,
    history::{History, ModelRevision},
    identity::ElementId,
};

use super::{
    draft::{active_draft_snapshot, DraftNode, DraftPlane},
    workspace::DraftingWorkspaceState,
};

/// Durable association of a Draft with a registered policy and its scope.
///
/// `scope` is opaque to core; the policy validates and normalises it when the
/// Draft is created ([`DraftPolicy::bind`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftPolicyBinding {
    /// Registered [`DraftPolicy::id`].
    pub policy_id: String,
    /// Policy-defined scope, for example a referenced level.
    #[serde(default)]
    pub scope: Value,
}

/// Which pointer gesture a model intent consumes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftShapeKind {
    /// One click.
    Point,
    /// Two clicks, start and end.
    Line,
    /// Two opposite corners.
    Rectangle,
    /// Any number of clicks, finished explicitly; optionally closed.
    Polyline,
}

/// A plane-coordinate shape. Coordinates are Draft-plane `(u, v)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DraftShape {
    /// A single point.
    Point {
        /// Position.
        at: Vec2,
    },
    /// A straight segment.
    Line {
        /// Start.
        a: Vec2,
        /// End.
        b: Vec2,
    },
    /// An axis-aligned (in plane coordinates) rectangle.
    Rectangle {
        /// One corner.
        a: Vec2,
        /// The opposite corner.
        b: Vec2,
    },
    /// A polyline, optionally closed.
    Polyline {
        /// Vertices.
        points: Vec<Vec2>,
        /// Whether the last vertex connects back to the first.
        #[serde(default)]
        closed: bool,
    },
}

impl DraftShape {
    /// The gesture kind this shape was drawn with.
    #[must_use]
    pub const fn kind(&self) -> DraftShapeKind {
        match self {
            Self::Point { .. } => DraftShapeKind::Point,
            Self::Line { .. } => DraftShapeKind::Line,
            Self::Rectangle { .. } => DraftShapeKind::Rectangle,
            Self::Polyline { .. } => DraftShapeKind::Polyline,
        }
    }

    /// Ordered vertices; a rectangle yields its four corners.
    #[must_use]
    pub fn vertices(&self) -> Vec<Vec2> {
        match self {
            Self::Point { at } => vec![*at],
            Self::Line { a, b } => vec![*a, *b],
            Self::Rectangle { a, b } => {
                vec![*a, Vec2::new(b.x, a.y), *b, Vec2::new(a.x, b.y)]
            }
            Self::Polyline { points, .. } => points.clone(),
        }
    }

    /// Whether the vertices form a closed ring.
    #[must_use]
    pub const fn is_closed(&self) -> bool {
        match self {
            Self::Rectangle { .. } => true,
            Self::Polyline { closed, .. } => *closed,
            Self::Point { .. } | Self::Line { .. } => false,
        }
    }

    /// Reject non-finite coordinates and degenerate shapes before any policy
    /// sees them.
    pub fn validate(&self) -> Result<(), String> {
        let vertices = self.vertices();
        if vertices.iter().any(|v| !v.is_finite()) {
            return Err("shape coordinates must be finite".into());
        }
        let min = match self {
            Self::Point { .. } => 1,
            Self::Line { .. } => 2,
            Self::Rectangle { .. } => 4,
            Self::Polyline { closed: true, .. } => 3,
            Self::Polyline { .. } => 2,
        };
        if vertices.len() < min {
            return Err(format!(
                "a {:?} shape needs at least {min} vertices",
                self.kind()
            ));
        }
        if matches!(self, Self::Line { a, b } if a.distance(*b) < 1e-4)
            || matches!(self, Self::Rectangle { a, b } if (*b - *a).abs().min_element() < 1e-4)
        {
            return Err("shape is degenerate".into());
        }
        Ok(())
    }
}

/// One typed model intent a policy admits, discoverable by agents and shown by
/// the pointer tool. The intent, not visual resemblance, distinguishes a model
/// request from an annotation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftIntentDescriptor {
    /// Stable intent id, unique within the policy.
    pub id: String,
    /// Short human label.
    pub label: String,
    /// What applying the resulting plan does.
    pub description: String,
    /// The gesture it consumes.
    pub shape: DraftShapeKind,
    /// JSON Schema (object) of the extra values the caller must supply. The
    /// pointer tool renders it as inputs; agents pass the same object.
    pub parameter_schema: Value,
}

/// A typed model-bearing gesture: an intent, a shape and caller parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftGesture {
    /// Intent id from [`DraftPolicy::intents`].
    pub intent: String,
    /// The drawn shape in Draft-plane coordinates.
    pub shape: DraftShape,
    /// Caller-supplied values; never defaulted from domain knowledge.
    #[serde(default)]
    pub parameters: Map<String, Value>,
}

/// What a policy sees while resolving a gesture.
#[derive(Debug, Clone, Copy)]
pub struct DraftPolicyContext<'a> {
    /// The Draft the gesture was drawn in.
    pub draft_id: ElementId,
    /// The Draft's plane (the one shared coordinate transform).
    pub plane: &'a DraftPlane,
    /// The Draft's policy scope.
    pub scope: &'a Value,
}

impl DraftPolicyContext<'_> {
    /// Convert Draft-plane coordinates to world space with the shared plane.
    #[must_use]
    pub fn to_world(&self, uv: Vec2) -> Vec3 {
        self.plane.to_world(uv)
    }
}

/// A gesture resolved to a registered edit request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedRequest {
    /// Registered request kind (`list_edit_requests`).
    pub request_kind: String,
    /// Exact request parameters.
    pub parameters: Value,
    /// Interpretation choices the policy made, surfaced before apply.
    #[serde(default)]
    pub assumptions: Vec<String>,
}

/// Pointer to a missing governed capability.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CorpusGapHint {
    /// The element class or intent that has no governed path.
    pub element_class: String,
    /// Why the route is missing.
    pub reason: String,
}

/// Why a model-bearing gesture was not turned into a plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PolicyRefusal {
    /// Stable machine code, e.g. `unsupported_intent`, `missing_parameters`.
    pub code: String,
    /// Human-readable explanation.
    pub message: String,
    /// Assumptions that were in force when refusing.
    #[serde(default)]
    pub assumptions: Vec<String>,
    /// Decisions the caller must supply before a retry can succeed.
    #[serde(default)]
    pub unresolved_decisions: Vec<String>,
    /// Supported alternatives, for example an annotation command.
    #[serde(default)]
    pub alternatives: Vec<String>,
    /// Set when no curated path exists for the intent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corpus_gap: Option<CorpusGapHint>,
    /// The request kind that was attempted, if resolution got that far.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_kind: Option<String>,
}

impl PolicyRefusal {
    /// One-string rendering for error channels: the message followed by the
    /// full structured refusal as JSON.
    #[must_use]
    pub fn to_error_message(&self) -> String {
        format!(
            "{} {}",
            self.message,
            serde_json::to_string(self).unwrap_or_default()
        )
    }

    /// A refusal with only a code and message.
    #[must_use]
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            assumptions: Vec::new(),
            unresolved_decisions: Vec::new(),
            alternatives: Vec::new(),
            corpus_gap: None,
            request_kind: None,
        }
    }
}

/// A policy's answer for one gesture.
#[derive(Debug, Clone, PartialEq)]
pub enum PolicyResolution {
    /// Plan this request through the shared planner path.
    Request(ResolvedRequest),
    /// Do not mutate; explain why.
    Refused(PolicyRefusal),
}

/// Result of validating a policy scope at Draft creation.
#[derive(Debug, Clone)]
pub struct BoundScope {
    /// The normalised scope to persist.
    pub scope: Value,
    /// The plane the scope dictates, if any.
    pub plane: Option<DraftPlane>,
}

/// Whether a policy admits creating one entity type through the generic
/// (primitive) creation path while its Draft is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenericCreation {
    /// Create as usual, for example an entity that carries no model geometry.
    Allow,
    /// Refuse and point at the policy's typed intents.
    Refuse,
}

/// A governed reason for model-bearing creation that is not generic freeform
/// authoring.
///
/// A caller declares the origin around the creations it queues
/// ([`with_creation_origin`]) and the active policy decides, through
/// [`DraftPolicy::admit_creation`], whether it governs that placement. Core only
/// carries the facts; the domain policy owns what they mean.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreationOrigin {
    /// A Definition occurrence (and its relations) placed into an existing
    /// host feature.
    HostedPlacement {
        /// The host element the product is hosted on.
        host: ElementId,
        /// The existing host feature (opening) the product fills, if any.
        opening: Option<ElementId>,
    },
    /// Execution of a curated, installed recipe.
    CuratedRecipe {
        /// Recipe family or recipe identity being executed.
        recipe_id: String,
    },
}

impl CreationOrigin {
    /// Stable machine name used in refusals and diagnostics.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::HostedPlacement { .. } => "hosted_placement",
            Self::CuratedRecipe { .. } => "curated_recipe",
        }
    }
}

/// The [`CreationOrigin`] in force for the creations being queued right now.
#[derive(Resource, Debug, Default, Clone)]
pub struct ActiveCreationOrigin(Option<CreationOrigin>);

impl ActiveCreationOrigin {
    /// The declared origin, if any.
    #[must_use]
    pub fn get(&self) -> Option<&CreationOrigin> {
        self.0.as_ref()
    }
}

/// Run `f` with `origin` declared for every creation it queues or flushes.
/// Nested scopes restore the enclosing origin.
pub fn with_creation_origin<R>(
    world: &mut World,
    origin: CreationOrigin,
    f: impl FnOnce(&mut World) -> R,
) -> R {
    let previous = world
        .get_resource_or_insert_with(ActiveCreationOrigin::default)
        .0
        .replace(origin);
    let result = f(world);
    world.resource_mut::<ActiveCreationOrigin>().0 = previous;
    result
}

/// A domain's meaning for model-bearing strokes in a Draft.
pub trait DraftPolicy: Send + Sync {
    /// Stable identifier persisted on Drafts.
    fn id(&self) -> &str;
    /// Short human label.
    fn label(&self) -> &str;
    /// The typed intents this policy admits.
    fn intents(&self) -> Vec<DraftIntentDescriptor>;
    /// Whether `entity_type` may be created through the generic creation path
    /// (viewport primitive tools, `create_entity`, duplication, import) while
    /// this policy's Draft is active. Drawing annotations are never asked: they
    /// are not model content. The default refuses every model entity, so
    /// floorplan content can only arrive through the typed intents.
    fn generic_creation(&self, _entity_type: &str) -> GenericCreation {
        GenericCreation::Refuse
    }
    /// Whether `entity_type` may be created under a declared [`CreationOrigin`]
    /// while this policy's Draft is active, for example a product placed into a
    /// host feature the policy governs. `scope` is the Draft's bound scope.
    /// Consulted before [`generic_creation`](Self::generic_creation); the default
    /// admits nothing, so an origin never widens a policy that did not opt in.
    fn admit_creation(
        &self,
        _world: &World,
        _scope: &Value,
        _origin: &CreationOrigin,
        _entity_type: &str,
    ) -> GenericCreation {
        GenericCreation::Refuse
    }
    /// Authored elements this policy's Draft scopes into its drawing scene, in
    /// addition to the Draft's explicit members. Model content created through
    /// typed intents is owned by the model, not listed on the Draft, so the
    /// policy says which of it the Draft shows. Called once per scene build.
    fn scene_members(&self, _world: &World, _scope: &Value) -> Vec<ElementId> {
        Vec::new()
    }
    /// Validate `scope` against the current model and derive the Draft plane.
    fn bind(&self, world: &World, scope: &Value) -> Result<BoundScope, String>;
    /// Map one gesture to a registered request or a refusal. Must be pure with
    /// respect to the world and cheap: it runs on every live-preview update.
    fn resolve(
        &self,
        world: &World,
        context: &DraftPolicyContext<'_>,
        gesture: &DraftGesture,
    ) -> PolicyResolution;
}

/// Registered Draft policies.
#[derive(Resource, Default)]
pub struct DraftPolicyRegistry {
    policies: BTreeMap<String, Arc<dyn DraftPolicy>>,
}

impl DraftPolicyRegistry {
    /// Register a policy once.
    pub fn register(&mut self, policy: impl DraftPolicy + 'static) -> Result<(), String> {
        let id = policy.id().to_string();
        if self.policies.contains_key(&id) {
            return Err(format!("Duplicate draft policy: {id}"));
        }
        self.policies.insert(id, Arc::new(policy));
        Ok(())
    }

    /// Whether `id` is registered.
    #[must_use]
    pub fn contains(&self, id: &str) -> bool {
        self.policies.contains_key(id)
    }

    /// Look a policy up.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<Arc<dyn DraftPolicy>> {
        self.policies.get(id).cloned()
    }

    /// Agent-facing description of every policy and intent.
    #[must_use]
    pub fn descriptors(&self) -> Vec<Value> {
        self.policies
            .values()
            .map(|p| json!({"policy_id": p.id(), "label": p.label(), "intents": p.intents()}))
            .collect()
    }
}

/// Register `policy` on `world` unless one with the same id already exists
/// (safe to call from repeated startup).
pub fn register_draft_policy(world: &mut World, policy: impl DraftPolicy + 'static) {
    let mut registry = world.get_resource_or_insert_with(DraftPolicyRegistry::default);
    if !registry.contains(policy.id()) {
        registry
            .register(policy)
            .expect("checked for an existing registration");
    }
}

/// A gesture resolved and planned: the request and its exact candidate plan.
#[derive(Debug)]
pub struct ModelPlan {
    /// The policy that interpreted the gesture.
    pub policy_id: String,
    /// The resolved request.
    pub request: ResolvedRequest,
    /// The captured, not yet published, plan.
    pub plan: AuthoredEditPlan,
}

/// Interaction binding for a live candidate (see `AuthoredEditPlanRegistry`).
pub type CandidateInteraction = (InteractionId, ModelRevision);

fn refusal_for_planner(request: &ResolvedRequest, error: String) -> PolicyRefusal {
    PolicyRefusal {
        code: "planner_refused".into(),
        message: error,
        assumptions: request.assumptions.clone(),
        request_kind: Some(request.request_kind.clone()),
        ..PolicyRefusal::new("planner_refused", "")
    }
}

/// The Draft a request targets: `draft_id` or the active Draft.
fn resolve_draft(
    world: &World,
    draft_id: Option<ElementId>,
) -> Result<(ElementId, DraftNode), PolicyRefusal> {
    if let Some(id) = draft_id {
        let node = find_entity_by_element_id_readonly(world, id)
            .and_then(|entity| world.get::<DraftNode>(entity))
            .ok_or_else(|| {
                PolicyRefusal::new("unknown_draft", format!("{} is not a Draft", id.0))
            })?;
        return Ok((id, node.clone()));
    }
    active_draft_snapshot(world)
        .map(|s| (s.element_id, s.node))
        .ok_or_else(|| {
            PolicyRefusal::new(
                "no_active_draft",
                "Select a Draft (drafting.select_draft) or pass draft_id",
            )
        })
}

/// Resolve `gesture` through the Draft's policy and plan the resulting request.
///
/// This is the only place a model-bearing gesture becomes a plan. It never
/// mutates the model. With `interaction` the plan joins that live interaction;
/// without it the plan is standalone.
pub fn plan_model_request(
    world: &World,
    draft_id: Option<ElementId>,
    gesture: &DraftGesture,
    interaction: Option<CandidateInteraction>,
) -> Result<ModelPlan, PolicyRefusal> {
    let (draft_id, node) = resolve_draft(world, draft_id)?;
    let Some(binding) = node.policy.as_ref() else {
        let mut refusal = PolicyRefusal::new(
            "no_policy",
            "This Draft has no model policy, so strokes in it are annotations only",
        );
        refusal.alternatives = vec![
            "drafting.create_line / create_rectangle / create_circle / create_text for annotations"
                .into(),
        ];
        return Err(refusal);
    };
    let policy = world
        .get_resource::<DraftPolicyRegistry>()
        .and_then(|r| r.get(&binding.policy_id))
        .ok_or_else(|| {
            PolicyRefusal::new(
                "unknown_policy",
                format!("Draft policy '{}' is not registered", binding.policy_id),
            )
        })?;
    gesture
        .shape
        .validate()
        .map_err(|e| PolicyRefusal::new("invalid_shape", e))?;
    let context = DraftPolicyContext {
        draft_id,
        plane: &node.plane,
        scope: &binding.scope,
    };
    let request = match policy.resolve(world, &context, gesture) {
        PolicyResolution::Request(request) => request,
        PolicyResolution::Refused(refusal) => return Err(refusal),
    };
    let base = world
        .get_resource::<History>()
        .ok_or_else(|| PolicyRefusal::new("no_history", "History is unavailable"))?
        .revision_token();
    let registry = world.get_resource::<EditRequestRegistry>().ok_or_else(|| {
        PolicyRefusal::new(
            "no_request_registry",
            "No edit request registry is installed",
        )
    })?;
    let draft = registry
        .prepare(world, &request.request_kind, request.parameters.clone())
        .map_err(|e| refusal_for_planner(&request, e))?;
    let (interaction_id, base) = match interaction {
        Some((id, base)) => (Some(id), base),
        None => (None, base),
    };
    let plan = draft
        .capture(world, interaction_id, base)
        .map_err(|e| refusal_for_planner(&request, e.to_string()))?;
    Ok(ModelPlan {
        policy_id: binding.policy_id.clone(),
        request,
        plan,
    })
}

/// Agent- and UI-facing description of a planned (or refused) gesture.
#[must_use]
pub fn describe_model_plan(result: &Result<ModelPlan, PolicyRefusal>) -> Value {
    match result {
        Ok(planned) => json!({
            "status": "planned",
            "policy_id": planned.policy_id,
            "request_kind": planned.request.request_kind,
            "resolved_parameters": planned.request.parameters,
            "policy_assumptions": planned.request.assumptions,
            "can_apply": planned.plan.can_commit(),
            "mutated": false,
        }),
        Err(refusal) => json!({
            "status": "refused",
            "refusal": refusal,
            "can_apply": false,
            "mutated": false,
        }),
    }
}

/// The active Draft's policy binding, if any.
#[must_use]
pub fn active_policy_binding(world: &World) -> Option<DraftPolicyBinding> {
    world
        .get_resource::<DraftingWorkspaceState>()?
        .active_draft_id()?;
    active_draft_snapshot(world)?.node.policy
}

/// Intents the active Draft's policy admits.
#[must_use]
pub fn active_policy_intents(world: &World) -> Vec<DraftIntentDescriptor> {
    let Some(binding) = active_policy_binding(world) else {
        return Vec::new();
    };
    world
        .get_resource::<DraftPolicyRegistry>()
        .and_then(|r| r.get(&binding.policy_id))
        .map(|p| p.intents())
        .unwrap_or_default()
}

/// Why generic creation of `snapshot` is refused in the active policy Draft,
/// or `None` when it may proceed.
///
/// This is the single predicate behind the viewport primitive tools, the
/// agent `create_entity` surface and every other creation entry point, so a
/// model-bearing shape cannot bypass the policy through a generic route.
/// Drawing metadata (labels, dimensions, plane primitives) is never refused.
/// Honors the [`ActiveCreationOrigin`] declared by the caller.
/// Pure: it never mutates.
#[must_use]
pub fn refuse_generic_creation(
    world: &World,
    snapshot: &crate::authored_entity::BoxedEntity,
) -> Option<PolicyRefusal> {
    let origin = world
        .get_resource::<ActiveCreationOrigin>()
        .and_then(ActiveCreationOrigin::get);
    refuse_creation_under(world, origin, snapshot)
}

/// Preflight a whole multi-creation operation under `origin`: the first
/// refusal of any snapshot, or `None` when every creation is admitted.
///
/// Callers that return ids for what they create run this before queuing the
/// first command, so a refusal never leaves a partial operation behind.
#[must_use]
pub fn refuse_creation_batch<'a>(
    world: &World,
    origin: Option<&CreationOrigin>,
    snapshots: impl IntoIterator<Item = &'a crate::authored_entity::BoxedEntity>,
) -> Option<PolicyRefusal> {
    snapshots
        .into_iter()
        .find_map(|snapshot| refuse_creation_under(world, origin, snapshot))
}

fn refuse_creation_under(
    world: &World,
    origin: Option<&CreationOrigin>,
    snapshot: &crate::authored_entity::BoxedEntity,
) -> Option<PolicyRefusal> {
    if snapshot.scope() == crate::authored_entity::EntityScope::DrawingMetadata {
        return None;
    }
    // Gate only while the Drafting workspace is on with a selected Draft: the
    // selection alone persists after Drafting is left.
    super::authoring::active_draft_membership_target(world)?;
    let binding = active_policy_binding(world)?;
    let entity_type = snapshot.type_name();
    let Some(policy) = world
        .get_resource::<DraftPolicyRegistry>()
        .and_then(|r| r.get(&binding.policy_id))
    else {
        return Some(PolicyRefusal::new(
            "unknown_policy",
            format!(
                "Draft policy '{}' is not registered, so '{entity_type}' cannot be created in this Draft",
                binding.policy_id
            ),
        ));
    };
    if origin.is_some_and(|origin| {
        policy.admit_creation(world, &binding.scope, origin, entity_type) == GenericCreation::Allow
    }) {
        return None;
    }
    if policy.generic_creation(entity_type) == GenericCreation::Allow {
        return None;
    }
    let intents = policy.intents();
    let mut refusal = PolicyRefusal::new(
        "generic_creation_refused",
        format!(
            "'{entity_type}' cannot be created directly in a '{}' Draft: model content here goes through the policy's typed intents",
            binding.policy_id
        ),
    );
    if let Some(origin) = origin {
        refusal.assumptions.push(format!(
            "creation origin '{}' is not governed by this Draft's scope",
            origin.kind()
        ));
    }
    refusal.alternatives = intents
        .iter()
        .map(|i| {
            format!(
                "drafting.preview_model_request intent '{}': {}",
                i.id, i.description
            )
        })
        .chain(["drafting.create_* for labels, lines and dimensions (annotations)".to_string()])
        .collect();
    refusal.unresolved_decisions = vec![
        "Use a typed intent (drafting.list_model_intents), or deselect the Draft to author unrelated 3D content".into(),
    ];
    Some(refusal)
}

/// Show a refusal where an interactive creation entry point has no error
/// channel.
pub fn report_creation_refusal(world: &mut World, refusal: &PolicyRefusal) {
    warn!("refused generic creation: {}", refusal.message);
    if let Some(mut status) = world.get_resource_mut::<crate::plugins::ui::StatusBarData>() {
        status.set_feedback(refusal.message.clone(), 4.0);
    }
}

/// Parameters of `drafting.preview_model_request`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewParameters {
    #[serde(default)]
    draft_id: Option<u64>,
    #[serde(flatten)]
    gesture: DraftGesture,
}

/// Plan `gesture` and publish the candidate so it can be reviewed and applied
/// with the ordinary `apply_edit_plan` path. Shared by the command and the
/// pointer tool's review step; never mutates the model.
pub fn preview_model_request(
    world: &mut World,
    draft_id: Option<ElementId>,
    gesture: &DraftGesture,
) -> Result<Value, String> {
    crate::plugins::authored_edit_plan::requests::ensure_authored_base(world)?;
    let result = plan_model_request(world, draft_id, gesture, None);
    let mut out = describe_model_plan(&result);
    if let Ok(planned) = result {
        let plan = world
            .resource_mut::<crate::plugins::authored_edit_plan::AuthoredEditPlanRegistry>()
            .publish(planned.plan)
            .map_err(|e| e.to_string())?;
        out["plan"] = crate::plugins::authored_edit_plan::requests::describe(&plan);
        out["apply_with"] = json!({"tool": "apply_edit_plan", "plan_id": plan.plan_id()});
    }
    Ok(out)
}

pub(crate) fn execute_preview_model_request(
    world: &mut World,
    parameters: &Value,
) -> Result<crate::plugins::command_registry::CommandResult, String> {
    let parsed: PreviewParameters = serde_json::from_value(parameters.clone())
        .map_err(|e| format!("Invalid model request: {e}"))?;
    let output = preview_model_request(world, parsed.draft_id.map(ElementId), &parsed.gesture)?;
    Ok(crate::plugins::command_registry::CommandResult {
        output: Some(output),
        ..Default::default()
    })
}

pub(crate) fn execute_list_model_intents(
    world: &mut World,
    _parameters: &Value,
) -> Result<crate::plugins::command_registry::CommandResult, String> {
    let binding = active_policy_binding(world);
    Ok(crate::plugins::command_registry::CommandResult {
        output: Some(json!({
            "active_policy": binding,
            "intents": active_policy_intents(world),
            "registered_policies": world
                .get_resource::<DraftPolicyRegistry>()
                .map(DraftPolicyRegistry::descriptors)
                .unwrap_or_default(),
            "annotations": "Ordinary text, lines, rectangles, circles and dimensions stay Draft annotations (drafting.create_*); only a typed intent here can become model content.",
        })),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangle_vertices_are_ordered_corners() {
        let shape = DraftShape::Rectangle {
            a: Vec2::new(0.0, 0.0),
            b: Vec2::new(4.0, 3.0),
        };
        assert_eq!(
            shape.vertices(),
            vec![
                Vec2::new(0.0, 0.0),
                Vec2::new(4.0, 0.0),
                Vec2::new(4.0, 3.0),
                Vec2::new(0.0, 3.0)
            ]
        );
        assert!(shape.is_closed());
        assert!(shape.validate().is_ok());
    }

    #[test]
    fn degenerate_and_non_finite_shapes_are_rejected() {
        assert!(DraftShape::Line {
            a: Vec2::ZERO,
            b: Vec2::ZERO
        }
        .validate()
        .is_err());
        assert!(DraftShape::Point {
            at: Vec2::new(f32::NAN, 0.0)
        }
        .validate()
        .is_err());
        assert!(DraftShape::Polyline {
            points: vec![Vec2::ZERO, Vec2::X],
            closed: true
        }
        .validate()
        .is_err());
    }

    #[test]
    fn shape_json_round_trips_with_a_kind_tag() {
        let shape = DraftShape::Polyline {
            points: vec![Vec2::ZERO, Vec2::X],
            closed: false,
        };
        let value = serde_json::to_value(&shape).unwrap();
        assert_eq!(value["kind"], "polyline");
        assert_eq!(serde_json::from_value::<DraftShape>(value).unwrap(), shape);
    }
}
