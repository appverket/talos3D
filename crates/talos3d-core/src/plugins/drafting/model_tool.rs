//! Pointer presentation for typed model-bearing Draft gestures.
//!
//! This module owns no domain behavior. It collects plane-coordinate points in
//! the shared [`DrawingPlane`], builds a [`DraftGesture`] and asks
//! [`plan_model_request`] -- the same function behind
//! `drafting.preview_model_request` -- for the exact `AuthoredEditPlan`.
//!
//! # Live preview and cost
//!
//! While the pointer moves, the candidate plan for "points so far plus the
//! cursor" is drawn with the Bevy gizmo batch from the plan's own after
//! snapshots (`AuthoredEntity::draw_preview`). No mesh is built and no entity
//! is spawned. Re-planning is bounded: it runs only when the quantised gesture,
//! parameters or model revision changed, and at most once per
//! [`LIVE_REPLAN_INTERVAL_SECS`]. A stationary cursor costs nothing.
//! [`DraftModelToolState::replans`] counts planner runs so tests can assert it.
//!
//! The final point (or Enter for a polyline) re-plans the exact gesture
//! without throttling and enters review. Apply queues that very plan through
//! `queue_captured_plan`, exactly as `apply_edit_plan` does.

use std::sync::Arc;

use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts};
use serde_json::{Map, Value};

use crate::plugins::{
    authored_edit_plan::{queue_captured_plan, AuthoredEditPlan, AuthoredEditPlanRegistry},
    command_registry::{
        activate_tool_command, CommandCategory, CommandDescriptor, CommandRegistryAppExt,
        CommandResult,
    },
    cursor::{CursorWorldPos, DrawingPlane},
    history::History,
    input_ownership::InputOwnership,
    tools::ActiveTool,
    ui::StatusBarData,
};

use super::{
    plugin::DRAFTING_CAPABILITY_ID,
    policy::{
        active_policy_intents, plan_model_request, CandidateInteraction, DraftGesture,
        DraftIntentDescriptor, DraftShape, DraftShapeKind, PolicyRefusal, ResolvedRequest,
    },
    workspace::DraftingWorkspaceState,
};

/// Minimum time between live re-plans.
pub const LIVE_REPLAN_INTERVAL_SECS: f64 = 0.05;
const PREVIEW_COLOR: Color = Color::srgb(0.1, 0.35, 0.85);
const REFUSED_COLOR: Color = Color::srgb(0.85, 0.2, 0.15);
/// Gesture coordinates are compared at this resolution (metres).
const QUANTUM: f32 = 1e-3;

/// A planned candidate for the current gesture.
#[derive(Debug, Clone)]
pub struct ToolCandidate {
    /// The published candidate plan (replaced on every re-plan).
    pub plan: Arc<AuthoredEditPlan>,
    /// The request the policy resolved.
    pub request: ResolvedRequest,
}

/// Session state of the model-request tool.
#[derive(Resource, Default)]
pub struct DraftModelToolState {
    /// Selected intent id.
    pub intent: Option<String>,
    /// Clicked points in Draft-plane coordinates.
    pub points: Vec<Vec2>,
    /// Close a polyline gesture.
    pub closed: bool,
    /// Parameter text per schema property, as typed.
    pub param_text: std::collections::BTreeMap<String, String>,
    /// Live interaction owning the candidate plans.
    pub interaction: Option<CandidateInteraction>,
    /// Latest candidate, if the gesture currently plans.
    pub candidate: Option<ToolCandidate>,
    /// Latest refusal, if it does not.
    pub refusal: Option<PolicyRefusal>,
    /// The gesture is complete and awaiting Apply or Cancel.
    pub review: bool,
    /// How many times the planner ran (cost evidence for tests).
    pub replans: u32,
    last_key: Option<String>,
    last_replan_at: Option<f64>,
    /// Feedback line shown in the panel.
    pub feedback: String,
    apply_requested: bool,
    cancel_requested: bool,
    finish_requested: bool,
}

impl DraftModelToolState {
    /// Request Apply on the next drive step (the panel button and Enter).
    pub fn request_apply(&mut self) {
        self.apply_requested = true;
    }
}

pub(crate) struct DraftModelToolPlugin;

impl Plugin for DraftModelToolPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<DraftModelToolState>()
            .register_command(
                CommandDescriptor {
                    id: "drafting.place_model_request".to_string(),
                    label: "Draft Model Request".to_string(),
                    description: "Activate the pointer tool that draws a typed model-bearing request in the active Draft. The Draft's policy resolves the stroke to an exact plan, previews it, and refuses what it cannot ground. Ordinary lines and rectangles stay annotations (drafting.create_*).".to_string(),
                    category: CommandCategory::Create,
                    parameters: None,
                    default_shortcut: None,
                    icon: None,
                    hint: Some("Draw wall runs, rooms, floors and openings through the Draft policy".to_string()),
                    requires_selection: false,
                    show_in_menu: true,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                execute_activate,
            )
            .add_systems(OnEnter(ActiveTool::PlaceDraftModelRequest), begin_tool)
            .add_systems(OnExit(ActiveTool::PlaceDraftModelRequest), end_tool)
            .add_systems(
                Update,
                (
                    show_panel,
                    drive_tool.after(crate::plugins::snap::SnapSystems::Resolve),
                    draw_preview,
                )
                    .chain()
                    .run_if(tool_active),
            );
    }
}

fn tool_active(active: Res<State<ActiveTool>>) -> bool {
    *active.get() == ActiveTool::PlaceDraftModelRequest
}

fn execute_activate(world: &mut World, _: &Value) -> Result<CommandResult, String> {
    let active = world
        .get_resource::<DraftingWorkspaceState>()
        .is_some_and(DraftingWorkspaceState::is_active);
    if !active {
        return Err("enter Drafting before activating the model request tool".into());
    }
    if active_policy_intents(world).is_empty() {
        return Err(
            "the active Draft has no model policy; its strokes are annotations only. Create a Draft with policy_id (see drafting.list_model_intents)"
                .into(),
        );
    }
    activate_tool_command(world, ActiveTool::PlaceDraftModelRequest)
}

fn begin_tool(world: &mut World) {
    let first = active_policy_intents(world).into_iter().next();
    let mut state = world.resource_mut::<DraftModelToolState>();
    *state = DraftModelToolState {
        intent: first.map(|i| i.id),
        ..Default::default()
    };
    let mut status = world.resource_mut::<StatusBarData>();
    status.tool_name = "Draft Model Request".into();
    status.hint =
        "Pick an intent, click points; Enter finishes a polyline; Apply reviews the plan".into();
}

fn end_tool(world: &mut World) {
    tool_cancel(world);
}

/// The selected intent's descriptor.
#[must_use]
pub fn selected_intent(world: &World) -> Option<DraftIntentDescriptor> {
    let id = world.resource::<DraftModelToolState>().intent.clone()?;
    active_policy_intents(world)
        .into_iter()
        .find(|i| i.id == id)
}

/// Convert panel text into the parameter object from the intent's schema:
/// numbers and booleans parse, everything else stays a string; empty fields
/// are omitted so the policy reports them as unresolved instead of defaulting.
#[must_use]
pub fn parameters_from_text(
    schema: &Value,
    text: &std::collections::BTreeMap<String, String>,
) -> Map<String, Value> {
    let mut out = Map::new();
    let properties = schema.get("properties").and_then(Value::as_object);
    for (name, raw) in text {
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        let kind = properties
            .and_then(|p| p.get(name))
            .and_then(|p| p.get("type"))
            .and_then(Value::as_str);
        let value = match kind {
            Some("number" | "integer") => match raw.parse::<f64>() {
                Ok(n) => serde_json::json!(n),
                Err(_) => Value::String(raw.to_string()),
            },
            Some("boolean") => Value::Bool(matches!(raw, "true" | "1" | "yes")),
            _ => Value::String(raw.to_string()),
        };
        out.insert(name.clone(), value);
    }
    out
}

/// Build the gesture for the points clicked so far, completed by `cursor`
/// while live, or exactly as clicked when `cursor` is `None`. Returns `None`
/// until the shape has enough vertices to plan.
#[must_use]
pub fn build_gesture(
    intent: &DraftIntentDescriptor,
    points: &[Vec2],
    cursor: Option<Vec2>,
    closed: bool,
    parameters: Map<String, Value>,
) -> Option<DraftGesture> {
    let mut vertices = points.to_vec();
    if let Some(cursor) = cursor {
        if vertices
            .last()
            .is_none_or(|last| last.distance(cursor) >= QUANTUM)
        {
            vertices.push(cursor);
        }
    }
    let shape = match intent.shape {
        DraftShapeKind::Point => DraftShape::Point {
            at: *vertices.first()?,
        },
        DraftShapeKind::Line => DraftShape::Line {
            a: *vertices.first()?,
            b: *vertices.get(1)?,
        },
        DraftShapeKind::Rectangle => DraftShape::Rectangle {
            a: *vertices.first()?,
            b: *vertices.get(1)?,
        },
        DraftShapeKind::Polyline => DraftShape::Polyline {
            points: vertices,
            closed,
        },
    };
    shape.validate().ok()?;
    Some(DraftGesture {
        intent: intent.id.clone(),
        shape,
        parameters,
    })
}

fn gesture_key(gesture: &DraftGesture, revision: u64) -> String {
    let quantised = |v: Vec2| {
        (
            (v.x / QUANTUM).round() as i64,
            (v.y / QUANTUM).round() as i64,
        )
    };
    let vertices: Vec<_> = gesture
        .shape
        .vertices()
        .into_iter()
        .map(quantised)
        .collect();
    format!(
        "{}|{:?}|{:?}|{}|{}",
        gesture.intent,
        vertices,
        gesture.shape.is_closed(),
        Value::Object(gesture.parameters.clone()),
        revision
    )
}

/// Re-plan the current gesture if it changed. `now` is monotonic seconds;
/// `final_gesture` skips the throttle and uses exactly the clicked points.
/// Returns whether the planner ran.
pub fn tool_refresh(
    world: &mut World,
    cursor: Option<Vec2>,
    now: f64,
    final_gesture: bool,
) -> Result<bool, String> {
    let Some(intent) = selected_intent(world) else {
        return Ok(false);
    };
    let (points, closed, text) = {
        let s = world.resource::<DraftModelToolState>();
        (s.points.clone(), s.closed, s.param_text.clone())
    };
    let parameters = parameters_from_text(&intent.parameter_schema, &text);
    let live_cursor = if final_gesture { None } else { cursor };
    let Some(gesture) = build_gesture(&intent, &points, live_cursor, closed, parameters) else {
        clear_candidate(world);
        return Ok(false);
    };
    let revision = world.resource::<History>().revision_token();
    let key = gesture_key(&gesture, revision.revision);
    {
        let s = world.resource::<DraftModelToolState>();
        if s.last_key.as_deref() == Some(&key) {
            return Ok(false);
        }
        if !final_gesture
            && s.last_replan_at
                .is_some_and(|at| now - at < LIVE_REPLAN_INTERVAL_SECS)
        {
            return Ok(false);
        }
    }
    let interaction = match world.resource::<DraftModelToolState>().interaction.clone() {
        Some((id, base)) if base == revision => (id, base),
        stale => {
            if let Some((id, _)) = stale {
                world.resource_mut::<AuthoredEditPlanRegistry>().cancel(&id);
            }
            let id = world
                .resource_mut::<AuthoredEditPlanRegistry>()
                .begin_interaction(revision.clone())
                .map_err(|e| e.to_string())?;
            (id, revision)
        }
    };
    let planned = plan_model_request(world, None, &gesture, Some(interaction.clone()));
    let published = match planned {
        Ok(planned) => {
            let request = planned.request.clone();
            let plan = world
                .resource_mut::<AuthoredEditPlanRegistry>()
                .publish(planned.plan)
                .map_err(|e| e.to_string())?;
            Ok(ToolCandidate { plan, request })
        }
        Err(refusal) => {
            world
                .resource_mut::<AuthoredEditPlanRegistry>()
                .discard_candidate(&interaction.0);
            Err(refusal)
        }
    };
    let mut s = world.resource_mut::<DraftModelToolState>();
    s.replans += 1;
    s.interaction = Some(interaction);
    s.last_key = Some(key);
    s.last_replan_at = Some(now);
    match published {
        Ok(candidate) => {
            s.candidate = Some(candidate);
            s.refusal = None;
        }
        Err(refusal) => {
            s.candidate = None;
            s.refusal = Some(refusal);
        }
    }
    Ok(true)
}

fn clear_candidate(world: &mut World) {
    let interaction = world.resource::<DraftModelToolState>().interaction.clone();
    if let Some((id, _)) = interaction {
        world
            .resource_mut::<AuthoredEditPlanRegistry>()
            .discard_candidate(&id);
    }
    let mut s = world.resource_mut::<DraftModelToolState>();
    s.candidate = None;
    s.refusal = None;
    s.last_key = None;
}

/// Add a clicked point. Completing the intent's shape enters review with the
/// exact, unthrottled plan. Returns whether the gesture is now in review.
pub fn tool_push_point(world: &mut World, point: Vec2, now: f64) -> Result<bool, String> {
    let Some(intent) = selected_intent(world) else {
        return Err("no model intent is selected".into());
    };
    if world.resource::<DraftModelToolState>().review {
        return Ok(true);
    }
    world
        .resource_mut::<DraftModelToolState>()
        .points
        .push(point);
    let complete = match intent.shape {
        DraftShapeKind::Point => 1,
        DraftShapeKind::Line | DraftShapeKind::Rectangle => 2,
        DraftShapeKind::Polyline => usize::MAX,
    };
    if world.resource::<DraftModelToolState>().points.len() >= complete {
        return tool_finish(world, now).map(|()| true);
    }
    tool_refresh(world, Some(point), now, false)?;
    Ok(false)
}

/// Finish the gesture: exact re-plan, then review.
pub fn tool_finish(world: &mut World, now: f64) -> Result<(), String> {
    tool_refresh(world, None, now, true)?;
    let mut s = world.resource_mut::<DraftModelToolState>();
    s.review = true;
    s.feedback = if s.candidate.is_some() {
        "Review the plan, then Apply.".into()
    } else {
        "Refused; nothing was changed.".into()
    };
    Ok(())
}

/// Apply the reviewed plan. Refused or stale plans change nothing.
pub fn tool_apply(world: &mut World) -> Result<(), String> {
    let (plan, review) = {
        let s = world.resource::<DraftModelToolState>();
        (s.candidate.as_ref().map(|c| c.plan.clone()), s.review)
    };
    let plan = plan
        .filter(|_| review)
        .ok_or("there is no reviewed plan to apply")?;
    if !plan.can_commit() {
        return Err("the plan has refusals and cannot be applied".into());
    }
    queue_captured_plan(world, plan.plan_id()).map_err(|e| e.to_string())?;
    let mut s = world.resource_mut::<DraftModelToolState>();
    s.feedback = "Applied.".into();
    s.interaction = None;
    s.candidate = None;
    s.points.clear();
    s.review = false;
    s.last_key = None;
    Ok(())
}

/// Abandon the gesture and release its interaction.
pub fn tool_cancel(world: &mut World) {
    let interaction = world
        .resource_mut::<DraftModelToolState>()
        .interaction
        .take();
    if let Some((id, _)) = interaction {
        if let Some(mut registry) = world.get_resource_mut::<AuthoredEditPlanRegistry>() {
            registry.cancel(&id);
        }
    }
    let mut s = world.resource_mut::<DraftModelToolState>();
    s.candidate = None;
    s.refusal = None;
    s.points.clear();
    s.review = false;
    s.last_key = None;
}

fn drive_tool(world: &mut World) {
    let now = world
        .get_resource::<Time<Real>>()
        .map_or(0.0, |t| t.elapsed_secs_f64());
    let (apply, cancel, finish) = {
        let mut s = world.resource_mut::<DraftModelToolState>();
        (
            std::mem::take(&mut s.apply_requested),
            std::mem::take(&mut s.cancel_requested),
            std::mem::take(&mut s.finish_requested),
        )
    };
    let report = |world: &mut World, result: Result<(), String>| {
        if let Err(e) = result {
            world.resource_mut::<DraftModelToolState>().feedback = e;
        }
    };
    if cancel {
        tool_cancel(world);
        return;
    }
    if apply {
        let result = tool_apply(world);
        report(world, result);
        return;
    }
    if finish {
        let result = tool_finish(world, now);
        report(world, result);
        return;
    }
    let idle = world.resource::<InputOwnership>().is_idle();
    let keys = world.resource::<ButtonInput<KeyCode>>();
    let (escape, enter) = (
        keys.just_pressed(KeyCode::Escape),
        keys.just_pressed(KeyCode::Enter),
    );
    let clicked = world
        .resource::<ButtonInput<MouseButton>>()
        .just_pressed(MouseButton::Left);
    if !idle {
        return;
    }
    let review = world.resource::<DraftModelToolState>().review;
    if escape {
        if review || !world.resource::<DraftModelToolState>().points.is_empty() {
            tool_cancel(world);
        } else {
            world
                .resource_mut::<NextState<ActiveTool>>()
                .set(ActiveTool::Select);
        }
        return;
    }
    if review {
        if enter {
            let result = tool_apply(world);
            report(world, result);
        }
        return;
    }
    let cursor = world
        .resource::<CursorWorldPos>()
        .snapped
        .map(|p| world.resource::<DrawingPlane>().project_to_2d(p));
    let polyline = selected_intent(world).is_some_and(|i| i.shape == DraftShapeKind::Polyline);
    if enter && polyline && world.resource::<DraftModelToolState>().points.len() >= 2 {
        let result = tool_finish(world, now);
        report(world, result);
    } else if clicked {
        if let Some(point) = cursor {
            let result = tool_push_point(world, point, now).map(|_| ());
            report(world, result);
        }
    } else if cursor.is_some() && !world.resource::<DraftModelToolState>().points.is_empty() {
        let result = tool_refresh(world, cursor, now, false).map(|_| ());
        report(world, result);
    }
}

fn show_panel(
    mut contexts: EguiContexts,
    mut state: ResMut<DraftModelToolState>,
    registry: Res<super::policy::DraftPolicyRegistry>,
    workspace: Res<DraftingWorkspaceState>,
    drafts: Query<(
        &crate::plugins::identity::ElementId,
        &super::draft::DraftNode,
    )>,
) {
    let Ok(ctx) = contexts.ctx_mut() else { return };
    let intents: Vec<DraftIntentDescriptor> = workspace
        .active_draft_id()
        .and_then(|id| drafts.iter().find(|(e, _)| **e == id))
        .and_then(|(_, node)| node.policy.as_ref())
        .and_then(|b| registry.get(&b.policy_id))
        .map(|p| p.intents())
        .unwrap_or_default();
    egui::Window::new("Draft model request")
        .anchor(egui::Align2::LEFT_TOP, [12.0, 48.0])
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            let selected = state.intent.clone();
            let label = intents
                .iter()
                .find(|i| Some(&i.id) == selected.as_ref())
                .map_or("Choose intent", |i| i.label.as_str());
            egui::ComboBox::from_label("Intent")
                .selected_text(label)
                .show_ui(ui, |ui| {
                    for intent in &intents {
                        if ui
                            .selectable_label(selected.as_ref() == Some(&intent.id), &intent.label)
                            .clicked()
                            && selected.as_ref() != Some(&intent.id)
                        {
                            state.intent = Some(intent.id.clone());
                            state.points.clear();
                            state.review = false;
                        }
                    }
                });
            if let Some(intent) = intents
                .iter()
                .find(|i| Some(&i.id) == state.intent.as_ref())
            {
                ui.label(&intent.description);
                if let Some(props) = intent
                    .parameter_schema
                    .get("properties")
                    .and_then(Value::as_object)
                {
                    for (name, schema) in props {
                        let description = schema
                            .get("description")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        ui.horizontal(|ui| {
                            ui.label(name).on_hover_text(description);
                            ui.text_edit_singleline(
                                state.param_text.entry(name.clone()).or_default(),
                            );
                        });
                    }
                }
                if intent.shape == DraftShapeKind::Polyline {
                    ui.checkbox(&mut state.closed, "Close the run");
                }
            }
            if let Some(refusal) = state.refusal.clone() {
                ui.colored_label(
                    egui::Color32::LIGHT_RED,
                    format!("{}: {}", refusal.code, refusal.message),
                );
                for d in &refusal.unresolved_decisions {
                    ui.label(format!("Needs: {d}"));
                }
                for a in &refusal.alternatives {
                    ui.label(format!("Instead: {a}"));
                }
                if let Some(gap) = &refusal.corpus_gap {
                    ui.label(format!(
                        "Corpus gap: {} ({})",
                        gap.element_class, gap.reason
                    ));
                }
            }
            if let Some(candidate) = state.candidate.clone() {
                let ctx = candidate.plan.context();
                ui.strong(&ctx.intent);
                for line in candidate
                    .request
                    .assumptions
                    .iter()
                    .chain(&ctx.assumptions)
                    .chain(&ctx.unresolved_decisions)
                    .chain(&ctx.findings)
                    .chain(&ctx.refusals)
                    .chain(&ctx.derived_impacts)
                {
                    ui.label(line);
                }
            }
            if !state.feedback.is_empty() {
                ui.label(&state.feedback);
            }
            ui.horizontal(|ui| {
                let can_apply = state.review
                    && state
                        .candidate
                        .as_ref()
                        .is_some_and(|c| c.plan.can_commit());
                if ui
                    .add_enabled(can_apply, egui::Button::new("Apply"))
                    .clicked()
                {
                    state.apply_requested = true;
                }
                if ui
                    .add_enabled(
                        state.intent.is_some() && !state.review && state.points.len() >= 2,
                        egui::Button::new("Finish"),
                    )
                    .clicked()
                {
                    state.finish_requested = true;
                }
                if ui.button("Cancel").clicked() {
                    state.cancel_requested = true;
                }
            });
        });
}

fn draw_preview(state: Res<DraftModelToolState>, plane: Res<DrawingPlane>, mut gizmos: Gizmos) {
    if let Some(candidate) = &state.candidate {
        for snapshot in candidate.plan.after_snapshots() {
            snapshot.draw_preview(&mut gizmos, PREVIEW_COLOR);
        }
    } else if state.refusal.is_some() {
        for pair in state.points.windows(2) {
            gizmos.line(
                plane.to_world(pair[0]),
                plane.to_world(pair[1]),
                REFUSED_COLOR,
            );
        }
    }
}

/// Last clicked point, for inference.
pub(crate) fn inference_origin(world: &World) -> Option<Vec3> {
    let point = *world.get_resource::<DraftModelToolState>()?.points.last()?;
    Some(world.resource::<DrawingPlane>().to_world(point))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        capability_registry::CapabilityRegistry,
        plugins::{
            authored_edit_plan::requests::{EditRequestDescriptor, EditRequestRegistry},
            commands::{find_entity_by_element_id_readonly, flush_queued_commands},
            document_properties::DocumentProperties,
            drafting::{
                draft::{execute_create_draft, DraftFactory, DraftNode, DraftSnapshot},
                policy::{
                    preview_model_request, BoundScope, CorpusGapHint, DraftPolicy,
                    DraftPolicyContext, DraftPolicyRegistry, PolicyResolution,
                },
            },
            history::{HistoryPlugin, PendingCommandQueue},
            identity::{ElementId, ElementIdAllocator},
        },
    };
    use serde_json::json;

    /// Neutral stub: a "segment" intent plans one extra Draft named by length.
    struct StubPolicy;
    impl DraftPolicy for StubPolicy {
        fn id(&self) -> &str {
            "test.stub"
        }
        fn label(&self) -> &str {
            "Stub"
        }
        fn intents(&self) -> Vec<DraftIntentDescriptor> {
            vec![DraftIntentDescriptor {
                id: "segment".into(),
                label: "Segment".into(),
                description: "stub".into(),
                shape: DraftShapeKind::Line,
                parameter_schema: json!({"type":"object","properties":{"width":{"type":"number"}}}),
            }]
        }
        fn bind(&self, _: &World, scope: &Value) -> Result<BoundScope, String> {
            let y = scope
                .get("elevation")
                .and_then(Value::as_f64)
                .ok_or("scope.elevation required")?;
            Ok(BoundScope {
                scope: scope.clone(),
                plane: Some(
                    DrawingPlane::try_from_origin_normal_tangent(
                        Vec3::new(0.0, y as f32, 0.0),
                        Vec3::NEG_Y,
                        Vec3::X,
                    )
                    .unwrap(),
                ),
            })
        }
        fn resolve(
            &self,
            _: &World,
            ctx: &DraftPolicyContext<'_>,
            g: &DraftGesture,
        ) -> PolicyResolution {
            if g.intent != "segment" {
                let mut r = PolicyRefusal::new("unsupported_intent", "no stub planner");
                r.corpus_gap = Some(CorpusGapHint {
                    element_class: g.intent.clone(),
                    reason: "none".into(),
                });
                return PolicyResolution::Refused(r);
            }
            let Some(width) = g.parameters.get("width").and_then(Value::as_f64) else {
                let mut r = PolicyRefusal::new("missing_parameters", "width is required");
                r.unresolved_decisions = vec!["width".into()];
                return PolicyResolution::Refused(r);
            };
            let DraftShape::Line { a, b } = g.shape else {
                return PolicyResolution::Refused(PolicyRefusal::new("invalid_shape", "line"));
            };
            let (wa, wb) = (ctx.to_world(a), ctx.to_world(b));
            PolicyResolution::Request(ResolvedRequest {
                request_kind: "test.segment".into(),
                parameters: json!({"from":[wa.x,wa.z],"to":[wb.x,wb.z],"width":width}),
                assumptions: vec!["stub assumption".into()],
            })
        }
    }

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins(crate::plugins::commands::CommandPlugin)
            .add_plugins(HistoryPlugin)
            .insert_resource(ElementIdAllocator::default())
            .insert_resource(DocumentProperties::default())
            .init_resource::<super::super::draft::DraftSyncState>()
            .init_resource::<DraftingWorkspaceState>()
            .init_resource::<DrawingPlane>()
            .init_resource::<DraftModelToolState>()
            .init_resource::<DraftPolicyRegistry>();
        let mut caps = CapabilityRegistry::default();
        caps.register_factory(DraftFactory);
        app.insert_resource(caps);
        app.world_mut()
            .resource_mut::<DraftPolicyRegistry>()
            .register(StubPolicy)
            .unwrap();
        app.world_mut()
            .resource_mut::<EditRequestRegistry>()
            .register(EditRequestDescriptor::new(
                "test.segment",
                1,
                "stub",
                json!({"type":"object"}),
                |world, v| {
                    let len = v["width"].as_f64().unwrap_or(0.0);
                    let id = world.resource::<ElementIdAllocator>().next_id();
                    Ok(
                        crate::plugins::authored_edit_plan::modifiers::EditPlanDraft {
                            source_artifacts: Vec::new(),
                            context: crate::plugins::authored_edit_plan::PlanContext {
                                planner_id: "test.segment".into(),
                                planner_version: 1,
                                harness_dependencies: Vec::new(),
                                request_kind: "test.segment".into(),
                                mutation_scope: "one draft".into(),
                                intent: "Make a segment".into(),
                                assumptions: Vec::new(),
                                unresolved_decisions: Vec::new(),
                                obligations: Vec::new(),
                                findings: Vec::new(),
                                refusals: Vec::new(),
                                derived_impacts: Vec::new(),
                                presentation_hints: Vec::new(),
                            },
                            before: Vec::new(),
                            after: vec![DraftSnapshot {
                                element_id: id,
                                node: DraftNode::new(format!("seg {len}")),
                            }
                            .into()],
                            semantic_intents: Default::default(),
                        },
                    )
                },
            ))
            .unwrap();
        app
    }

    fn policy_draft(app: &mut App) -> ElementId {
        let result = execute_create_draft(
            app.world_mut(),
            &json!({"name":"Plan","policy_id":"test.stub","policy_scope":{"elevation":3.0}}),
        )
        .expect("create");
        flush_queued_commands(app.world_mut());
        ElementId(result.created[0])
    }

    fn drafts(world: &mut World) -> usize {
        world.query::<&DraftNode>().iter(world).count()
    }

    #[test]
    fn policy_scope_derives_the_plane_and_rejects_a_supplied_one() {
        let mut app = app();
        let id = policy_draft(&mut app);
        let node = app
            .world()
            .get::<DraftNode>(find_entity_by_element_id_readonly(app.world(), id).unwrap())
            .unwrap();
        assert_eq!(node.plane.origin.y, 3.0);
        assert_eq!(node.policy.as_ref().unwrap().policy_id, "test.stub");
        let err = execute_create_draft(
            app.world_mut(),
            &json!({"policy_id":"test.stub","policy_scope":{"elevation":0.0},"origin":[0,0,0]}),
        )
        .unwrap_err();
        assert!(err.contains("derived"), "{err}");
        assert!(execute_create_draft(app.world_mut(), &json!({"policy_id":"nope"})).is_err());
    }

    #[test]
    fn unbound_draft_refuses_without_mutation() {
        let mut app = app();
        execute_create_draft(app.world_mut(), &json!({"name":"Plain"})).unwrap();
        flush_queued_commands(app.world_mut());
        let gesture = DraftGesture {
            intent: "segment".into(),
            shape: DraftShape::Line {
                a: Vec2::ZERO,
                b: Vec2::X,
            },
            parameters: Map::new(),
        };
        let out = preview_model_request(app.world_mut(), None, &gesture).unwrap();
        assert_eq!(out["status"], "refused");
        assert_eq!(out["refusal"]["code"], "no_policy");
        assert_eq!(drafts(app.world_mut()), 1);
    }

    #[test]
    fn preview_publishes_an_applicable_plan_and_refusals_carry_decisions() {
        let mut app = app();
        policy_draft(&mut app);
        let mut gesture = DraftGesture {
            intent: "segment".into(),
            shape: DraftShape::Line {
                a: Vec2::ZERO,
                b: Vec2::new(2.0, 0.0),
            },
            parameters: Map::new(),
        };
        let refused = preview_model_request(app.world_mut(), None, &gesture).unwrap();
        assert_eq!(refused["refusal"]["code"], "missing_parameters");
        assert_eq!(refused["refusal"]["unresolved_decisions"][0], "width");
        gesture.intent = "stair".into();
        let gap = preview_model_request(app.world_mut(), None, &gesture).unwrap();
        assert_eq!(gap["refusal"]["corpus_gap"]["element_class"], "stair");
        assert_eq!(drafts(app.world_mut()), 1, "refusals never mutate");

        gesture.intent = "segment".into();
        gesture.parameters.insert("width".into(), json!(0.2));
        let out = preview_model_request(app.world_mut(), None, &gesture).unwrap();
        assert_eq!(out["status"], "planned");
        assert_eq!(out["resolved_parameters"]["to"], json!([2.0, 0.0]));
        let plan_id = out["apply_with"]["plan_id"].as_str().unwrap().to_string();
        let plan = app
            .world()
            .resource::<AuthoredEditPlanRegistry>()
            .get(&crate::plugins::authored_edit_plan::PlanId(plan_id))
            .expect("published");
        queue_captured_plan(app.world_mut(), plan.plan_id()).unwrap();
        flush_queued_commands(app.world_mut());
        assert_eq!(drafts(app.world_mut()), 2);
        app.world_mut()
            .resource_mut::<PendingCommandQueue>()
            .queue_undo();
        flush_queued_commands(app.world_mut());
        assert_eq!(drafts(app.world_mut()), 1);
    }

    fn select_segment(app: &mut App, width: &str) {
        let id = policy_draft(app);
        app.world_mut()
            .resource_mut::<DraftingWorkspaceState>()
            .select_draft(Some(id));
        let mut s = app.world_mut().resource_mut::<DraftModelToolState>();
        s.intent = Some("segment".into());
        s.param_text.insert("width".into(), width.into());
    }

    #[test]
    fn pointer_gesture_and_preview_command_resolve_the_same_request() {
        let mut app = app();
        select_segment(&mut app, "0.2");
        let w = app.world_mut();
        assert!(!tool_push_point(w, Vec2::ZERO, 0.0).unwrap());
        assert!(tool_push_point(w, Vec2::new(2.0, 0.0), 1.0).unwrap());
        let candidate = w
            .resource::<DraftModelToolState>()
            .candidate
            .clone()
            .expect("plans");
        let gesture = DraftGesture {
            intent: "segment".into(),
            shape: DraftShape::Line {
                a: Vec2::ZERO,
                b: Vec2::new(2.0, 0.0),
            },
            parameters: parameters_from_text(
                &json!({"properties":{"width":{"type":"number"}}}),
                &[("width".to_string(), "0.2".to_string())].into(),
            ),
        };
        let via_command = preview_model_request(w, None, &gesture).unwrap();
        assert_eq!(
            via_command["resolved_parameters"],
            candidate.request.parameters
        );
        assert_eq!(
            via_command["plan"]["created_ids"].as_array().unwrap().len(),
            candidate.plan.created_ids().len()
        );
        tool_apply(w).unwrap();
        flush_queued_commands(w);
        assert_eq!(drafts(w), 2);
    }

    #[test]
    fn live_preview_replans_only_on_change_and_never_mutates() {
        let mut app = app();
        select_segment(&mut app, "0.2");
        let w = app.world_mut();
        tool_push_point(w, Vec2::ZERO, 0.0).unwrap();
        let cursor = Some(Vec2::new(1.0, 0.0));
        assert!(tool_refresh(w, cursor, 1.0, false).unwrap());
        let replans = w.resource::<DraftModelToolState>().replans;
        // Stationary cursor: zero planner runs, plan identity preserved.
        let id = w
            .resource::<DraftModelToolState>()
            .candidate
            .as_ref()
            .unwrap()
            .plan
            .plan_id()
            .clone();
        for t in 0..100 {
            assert!(!tool_refresh(w, cursor, 2.0 + f64::from(t), false).unwrap());
        }
        assert_eq!(w.resource::<DraftModelToolState>().replans, replans);
        assert_eq!(
            w.resource::<DraftModelToolState>()
                .candidate
                .as_ref()
                .unwrap()
                .plan
                .plan_id(),
            &id
        );
        // Moving inside the throttle window does not plan; after it, it does.
        assert!(!tool_refresh(w, Some(Vec2::new(1.5, 0.0)), 1.0 + 0.01, false).unwrap());
        assert!(tool_refresh(w, Some(Vec2::new(1.5, 0.0)), 200.0, false).unwrap());
        // Only one live candidate is retained in the registry per interaction.
        assert_eq!(drafts(w), 1);
        tool_cancel(w);
        assert!(w.resource::<AuthoredEditPlanRegistry>().get(&id).is_none());
    }

    #[test]
    fn unresolved_parameters_refuse_in_review_and_apply_changes_nothing() {
        let mut app = app();
        select_segment(&mut app, "");
        let w = app.world_mut();
        tool_push_point(w, Vec2::ZERO, 0.0).unwrap();
        assert!(tool_push_point(w, Vec2::X, 1.0).unwrap());
        let s = w.resource::<DraftModelToolState>();
        assert_eq!(s.refusal.as_ref().unwrap().code, "missing_parameters");
        assert!(s.candidate.is_none());
        assert!(tool_apply(w).is_err());
        assert_eq!(drafts(w), 1);
    }
}
