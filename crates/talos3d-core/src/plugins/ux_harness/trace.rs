//! Opt-in, bounded evidence from the real input/presentation path. No planner
//! or domain behavior lives here. `present_ms` ends at Bevy's swapchain present
//! submission, not at physical display scanout (which this process cannot see).
use super::*;
use crate::plugins::{
    authored_edit_plan::{capture_snapshot_index, AuthoredEditPlan},
    history::{History, ModelRevision},
    transform::ActiveTransformPreview,
};
use bevy::render::{
    renderer::render_system, view::ExtractedWindow, Extract, ExtractSchedule, Render, RenderApp,
    RenderSystems,
};
use std::sync::{Arc, Mutex};

use crate::time::Instant;
const MAX_SAMPLES: usize = 128; // ux_drag admits at most 123 input steps.

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UxDragTrace {
    pub sequence: u64,
    pub timing_boundary: String,
    pub samples: Vec<UxDragTraceSample>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UxDragTraceSample {
    pub index: usize,
    pub action: String,
    pub grab_anchor: Option<[f32; 3]>,
    pub snap_label: Option<String>,
    pub snap_point: Option<[f32; 3]>,
    pub plan_id: Option<String>,
    pub digest: Option<String>,
    pub after_entity_ids: Vec<u64>,
    pub model_revision: ModelRevision,
    pub main_frame_ms: f64,
    /// None means a primary-window swapchain present was not observed.
    pub present_ms: Option<f64>,
    /// Present only for a release that had a captured candidate.
    pub committed_exact_candidate: Option<bool>,
    pub release_to_commit_ms: Option<f64>,
    pub preview_error: Option<String>,
}

#[derive(Resource, Default)]
struct TraceState {
    shared: Arc<Mutex<Option<UxDragTrace>>>,
    pending: Option<InputStamp>,
    frame: Option<RenderStamp>,
    /// An authored-handle commit that had not yet applied at its release frame.
    awaiting: Option<AwaitingCommit>,
}
/// Frames to wait for a deferred commit before reporting it as not applied.
const COMMIT_WAIT_FRAMES: u32 = 240;
struct AwaitingCommit {
    sequence: u64,
    index: usize,
    started: Instant,
    base: ModelRevision,
    after: crate::authored_entity::BoxedEntity,
    frames: u32,
}
struct InputStamp {
    sequence: u64,
    started: Instant,
    action: &'static str,
    release_plan: Option<Arc<AuthoredEditPlan>>,
    /// An authored-handle drag presented at release, and the revision it must
    /// advance by exactly one.
    release_property: Option<(crate::plugins::handles::PropertyDragTrace, ModelRevision)>,
}
#[derive(Resource, Clone)]
struct RenderStamp {
    shared: Arc<Mutex<Option<UxDragTrace>>>,
    sequence: u64,
    index: usize,
    started: Instant,
    had_surface: bool,
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<TraceState>()
        .add_systems(Last, record_main_frame);
    if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
        render_app
            .add_systems(ExtractSchedule, extract_trace)
            .add_systems(
                Render,
                (
                    before_present
                        .in_set(RenderSystems::Render)
                        .before(render_system),
                    after_present
                        .in_set(RenderSystems::Render)
                        .after(render_system),
                ),
            );
    }
}
pub(super) fn begin(world: &mut World, sequence: u64) {
    let mut state = world.resource_mut::<TraceState>();
    *state.shared.lock().unwrap() = Some(UxDragTrace {
        sequence,
        timing_boundary: "Bevy input injection to primary-window swapchain present submission; excludes HTTP and physical display scanout".into(),
        samples: Vec::new(),
    });
    state.pending = None;
    state.frame = None;
    state.awaiting = None;
}
pub(super) fn observe(world: &World) -> Option<UxDragTrace> {
    world
        .get_resource::<TraceState>()?
        .shared
        .lock()
        .unwrap()
        .clone()
}
pub(super) fn input(world: &mut World, step: &UxStep) {
    let Some(state) = world.get_resource::<TraceState>() else {
        return;
    };
    if !state
        .shared
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|t| t.sequence == step.sequence)
    {
        return;
    }
    let action = match step.action {
        UxStepAction::MovePointer(_) => "pointer_move",
        UxStepAction::MouseButton {
            state: ButtonState::Pressed,
            ..
        } => "press",
        UxStepAction::MouseButton {
            state: ButtonState::Released,
            ..
        } => "release",
        _ => "other",
    };
    let started = Instant::now();
    let release_plan = (action == "release")
        .then(|| {
            crate::plugins::transform::resolve_presented_placement(world).ok()?;
            world
                .get_resource::<ActiveTransformPreview>()
                .and_then(|p| p.plan.clone())
        })
        .flatten();
    let release_property = (action == "release")
        .then(|| {
            let trace = world
                .get_resource::<crate::plugins::handles::HandleInteractionState>()?
                .property_drag_trace()?;
            Some((trace, world.get_resource::<History>()?.revision_token()))
        })
        .flatten();
    world.resource_mut::<TraceState>().pending = Some(InputStamp {
        sequence: step.sequence,
        started,
        action,
        release_plan,
        release_property,
    });
}
/// Completes a release sample whose commit applied after the release frame, so
/// exactness and `release_to_commit_ms` describe the real commit, as for moves.
fn finalize_awaiting_commit(world: &mut World) {
    let Some(mut waiting) = world.resource_mut::<TraceState>().awaiting.take() else {
        return;
    };
    let Some(history) = world.get_resource::<History>() else {
        return;
    };
    let revision = history.revision_token();
    let advanced = revision.document_id == waiting.base.document_id
        && revision.revision > waiting.base.revision;
    if !advanced && waiting.frames < COMMIT_WAIT_FRAMES {
        waiting.frames += 1;
        world.resource_mut::<TraceState>().awaiting = Some(waiting);
        return;
    }
    let id = waiting.after.element_id();
    let exact = advanced
        && revision.revision == waiting.base.revision + 1
        && capture_snapshot_index(world, [id])
            .get(&id)
            .is_some_and(|(_, actual)| *actual == waiting.after);
    let elapsed = waiting.started.elapsed().as_secs_f64() * 1000.;
    let shared = world.resource::<TraceState>().shared.clone();
    let mut buffer = shared.lock().unwrap();
    if let Some(trace) = buffer.as_mut().filter(|t| t.sequence == waiting.sequence) {
        if let Some(sample) = trace.samples.get_mut(waiting.index) {
            sample.committed_exact_candidate = Some(exact);
            sample.release_to_commit_ms = exact.then_some(elapsed);
            sample.model_revision = revision;
        }
    }
}

fn record_main_frame(world: &mut World) {
    finalize_awaiting_commit(world);
    world.resource_mut::<TraceState>().frame = None;
    let Some(stamp) = world.resource_mut::<TraceState>().pending.take() else {
        return;
    };
    let Some(history) = world.get_resource::<History>() else {
        return;
    };
    let revision = history.revision_token();
    let active = world.get_resource::<ActiveTransformPreview>();
    let plan = stamp
        .release_plan
        .clone()
        .or_else(|| active.and_then(|p| p.plan.clone()));
    let property = stamp
        .release_property
        .as_ref()
        .map(|(t, _)| t.clone())
        .or_else(|| {
            world
                .get_resource::<crate::plugins::handles::HandleInteractionState>()?
                .property_drag_trace()
        });
    // A refused candidate never commits. Otherwise a not-yet-applied commit is
    // pending (None) until `finalize_awaiting_commit` sees it land.
    let property_committed = stamp.release_property.as_ref().and_then(|(trace, base)| {
        if trace.refusal.is_some() {
            return Some(false);
        }
        let id = trace.after.element_id();
        let applied = revision.document_id == base.document_id
            && revision.revision == base.revision + 1
            && capture_snapshot_index(world, [id])
                .get(&id)
                .is_some_and(|(_, actual)| *actual == trace.after);
        applied.then_some(true)
    });
    let committed = property_committed.or(stamp.release_plan.as_ref().map(|plan| {
        let captured =
            capture_snapshot_index(world, plan.after_snapshots().iter().map(|s| s.element_id()));
        revision.document_id == plan.base_model_revision().document_id
            && revision.revision == plan.base_model_revision().revision + 1
            && plan.after_snapshots().iter().all(|after| {
                captured
                    .get(&after.element_id())
                    .is_some_and(|(_, actual)| actual == after)
            })
    }));
    let elapsed = stamp.started.elapsed().as_secs_f64() * 1000.;
    let sample = UxDragTraceSample {
        index: 0,
        action: stamp.action.into(),
        grab_anchor: world
            .get_resource::<crate::plugins::transform::TransformState>()
            .and_then(|s| s.initial_cursor)
            .or(property.as_ref().map(|p| p.anchor))
            .map(|p| p.to_array()),
        snap_label: world
            .get_resource::<crate::plugins::inference::InferenceEngine>()
            .and_then(|e| e.best_label())
            .map(str::to_owned),
        snap_point: world
            .get_resource::<crate::plugins::snap::SnapResult>()
            .and_then(|s| s.target)
            .map(|p| p.to_array()),
        plan_id: plan
            .as_ref()
            .map(|p| p.plan_id().0.clone())
            .or(property.as_ref().map(|p| p.identity().0)),
        digest: plan
            .as_ref()
            .map(|p| p.digest().into())
            .or(property.as_ref().map(|p| p.identity().1)),
        after_entity_ids: plan
            .as_ref()
            .map(|p| {
                p.after_snapshots()
                    .iter()
                    .map(|s| s.element_id().0)
                    .collect()
            })
            .or(property.as_ref().map(|p| vec![p.after.element_id().0]))
            .unwrap_or_default(),
        model_revision: revision,
        main_frame_ms: elapsed,
        present_ms: None,
        committed_exact_candidate: committed,
        release_to_commit_ms: (committed == Some(true)).then_some(elapsed),
        preview_error: active
            .and_then(|a| a.refusal.clone())
            .or(property.as_ref().and_then(|p| p.refusal.clone())),
    };
    let shared = world.resource::<TraceState>().shared.clone();
    let index = {
        let mut buffer = shared.lock().unwrap();
        let Some(trace) = buffer.as_mut() else { return };
        if trace.sequence != stamp.sequence || trace.samples.len() == MAX_SAMPLES {
            return;
        }
        let index = trace.samples.len();
        trace.samples.push(UxDragTraceSample { index, ..sample });
        index
    };
    if let Some((trace, base)) = stamp
        .release_property
        .as_ref()
        .filter(|(trace, _)| trace.refusal.is_none() && property_committed.is_none())
    {
        world.resource_mut::<TraceState>().awaiting = Some(AwaitingCommit {
            sequence: stamp.sequence,
            index,
            started: stamp.started,
            base: base.clone(),
            after: trace.after.clone(),
            frames: 0,
        });
    }
    if primary_window_entity(world).is_ok() {
        world.resource_mut::<TraceState>().frame = Some(RenderStamp {
            shared,
            sequence: stamp.sequence,
            index,
            started: stamp.started,
            had_surface: false,
        });
    }
}
fn extract_trace(mut commands: Commands, state: Extract<Res<TraceState>>) {
    if let Some(frame) = &state.frame {
        commands.insert_resource(frame.clone());
    } else {
        commands.remove_resource::<RenderStamp>();
    }
}
// Bevy 0.20 extracts windows as render-world entities carrying `PrimaryWindow`.
type PrimaryExtractedWindow<'w, 's> = Query<'w, 's, &'static ExtractedWindow, With<PrimaryWindow>>;
fn before_present(stamp: Option<ResMut<RenderStamp>>, window: PrimaryExtractedWindow) {
    if let Some(mut stamp) = stamp {
        stamp.had_surface = window
            .single()
            .is_ok_and(|w| w.swap_chain_texture.is_some());
    }
}
fn after_present(stamp: Option<Res<RenderStamp>>, window: PrimaryExtractedWindow) {
    let Some(stamp) = stamp else { return };
    if !stamp.had_surface
        || !window
            .single()
            .is_ok_and(|w| w.swap_chain_texture.is_none())
    {
        return;
    }
    let mut shared = stamp.shared.lock().unwrap();
    if let Some(trace) = shared.as_mut().filter(|t| t.sequence == stamp.sequence) {
        if let Some(sample) = trace.samples.get_mut(stamp.index) {
            sample.present_ms = Some(stamp.started.elapsed().as_secs_f64() * 1000.);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        authored_entity::BoxedEntity,
        plugins::{
            authored_edit_plan::{queue_captured_plan, AuthoredEditPlanRegistry, PlanContext},
            history::{
                apply_pending_history_commands_for_test, PendingCommandQueue, SemanticEnforcement,
            },
            identity::ElementIdAllocator,
            modeling::{
                generic_factory::PrimitiveFactory,
                generic_snapshot::PrimitiveSnapshot,
                primitives::{BoxPrimitive, ShapeRotation},
            },
        },
    };

    #[test]
    fn release_trace_requires_exact_commit_and_does_not_invent_a_present() {
        for commit in [false, true] {
            let mut world = World::new();
            let mut registry = CapabilityRegistry::default();
            registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
            world.insert_resource(registry);
            world.init_resource::<History>();
            world.init_resource::<TraceState>();
            world.init_resource::<ActiveTransformPreview>();
            world.init_resource::<AuthoredEditPlanRegistry>();
            world.init_resource::<PendingCommandQueue>();
            world.init_resource::<SemanticEnforcement>();
            world.init_resource::<ElementIdAllocator>();
            let before: BoxedEntity = PrimitiveSnapshot {
                element_id: ElementId(1),
                primitive: BoxPrimitive {
                    centre: Vec3::ZERO,
                    half_extents: Vec3::splat(0.5),
                },
                rotation: ShapeRotation::default(),
                layer: None,
                material_assignment: None,
                opening_context: None,
                subobject_display_overrides: None,
            }
            .into();
            before.apply_to(&mut world);
            let after = before.translate_by(Vec3::X);
            let plan = AuthoredEditPlan::capture(
                &world,
                None,
                world.resource::<History>().revision_token(),
                PlanContext::default(),
                vec![before],
                vec![after],
                Default::default(),
            )
            .unwrap();
            let plan = world
                .resource_mut::<AuthoredEditPlanRegistry>()
                .publish(plan)
                .unwrap();
            world.resource_mut::<ActiveTransformPreview>().plan = Some(plan.clone());
            begin(&mut world, 1);
            input(
                &mut world,
                &UxStep {
                    sequence: 1,
                    action: UxStepAction::MouseButton {
                        position: Vec2::ZERO,
                        button: MouseButton::Left,
                        state: ButtonState::Released,
                    },
                },
            );
            world.resource_mut::<ActiveTransformPreview>().plan = None;
            if commit {
                queue_captured_plan(&mut world, plan.plan_id()).unwrap();
                apply_pending_history_commands_for_test(&mut world);
            }
            record_main_frame(&mut world);
            let result = observe(&world).unwrap();
            assert_eq!(result.samples.len(), 1);
            let sample = &result.samples[0];
            assert_eq!(sample.plan_id.as_deref(), Some(plan.plan_id().0.as_str()));
            assert_eq!(sample.committed_exact_candidate, Some(commit));
            assert_eq!(sample.release_to_commit_ms.is_some(), commit);
            assert_eq!(
                sample.present_ms, None,
                "headless evidence cannot claim a rendered frame"
            );
            begin(&mut world, 2);
            input(
                &mut world,
                &UxStep {
                    sequence: 1,
                    action: UxStepAction::MovePointer(Vec2::ZERO),
                },
            );
            record_main_frame(&mut world);
            assert!(
                observe(&world).unwrap().samples.is_empty(),
                "old input cannot leak into a new trace"
            );
        }
    }

    #[test]
    fn property_handle_drag_records_anchor_candidate_and_exact_commit() {
        for commit in [false, true] {
            let mut world = World::new();
            let mut registry = CapabilityRegistry::default();
            registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
            world.insert_resource(registry);
            world.init_resource::<History>();
            world.init_resource::<TraceState>();
            world.init_resource::<ActiveTransformPreview>();
            world.init_resource::<AuthoredEditPlanRegistry>();
            world.init_resource::<PendingCommandQueue>();
            world.init_resource::<SemanticEnforcement>();
            world.init_resource::<ElementIdAllocator>();
            world.init_resource::<crate::plugins::handles::HandleInteractionState>();
            let before: BoxedEntity = PrimitiveSnapshot {
                element_id: ElementId(1),
                primitive: BoxPrimitive {
                    centre: Vec3::ZERO,
                    half_extents: Vec3::splat(0.5),
                },
                rotation: ShapeRotation::default(),
                layer: None,
                material_assignment: None,
                opening_context: None,
                subobject_display_overrides: None,
            }
            .into();
            before.apply_to(&mut world);
            let after = before.translate_by(Vec3::X);
            let anchor = Vec3::new(0.5, 0.0, 0.0);
            crate::plugins::handles::set_property_drag_for_test(
                &mut world,
                before.clone(),
                after.clone(),
                "start",
                anchor,
            );
            begin(&mut world, 1);
            // A mid-drag sample already carries the candidate identity.
            input(
                &mut world,
                &UxStep {
                    sequence: 1,
                    action: UxStepAction::MovePointer(Vec2::ZERO),
                },
            );
            record_main_frame(&mut world);
            let live = observe(&world).unwrap().samples[0].clone();
            assert_eq!(live.grab_anchor, Some(anchor.to_array()));
            assert_eq!(live.after_entity_ids, vec![1]);
            assert!(live
                .plan_id
                .as_deref()
                .unwrap()
                .starts_with("property-drag:1:start:"));
            assert!(live.digest.is_some());
            assert_eq!(live.committed_exact_candidate, None);
            input(
                &mut world,
                &UxStep {
                    sequence: 1,
                    action: UxStepAction::MouseButton {
                        position: Vec2::ZERO,
                        button: MouseButton::Left,
                        state: ButtonState::Released,
                    },
                },
            );
            // The release ends the drag; the commit applies the presented after.
            world
                .resource_mut::<crate::plugins::handles::HandleInteractionState>()
                .clear_property_drag_for_test();
            if commit {
                let plan = AuthoredEditPlan::capture(
                    &world,
                    None,
                    world.resource::<History>().revision_token(),
                    PlanContext::default(),
                    vec![before],
                    vec![after],
                    Default::default(),
                )
                .unwrap();
                let plan = world
                    .resource_mut::<AuthoredEditPlanRegistry>()
                    .publish(plan)
                    .unwrap();
                queue_captured_plan(&mut world, plan.plan_id()).unwrap();
                apply_pending_history_commands_for_test(&mut world);
            }
            record_main_frame(&mut world);
            let samples = observe(&world).unwrap().samples;
            let release = samples.last().unwrap();
            assert_eq!(release.action, "release");
            // A commit that has not applied yet stays pending, never false.
            assert_eq!(release.committed_exact_candidate, commit.then_some(true));
            assert_eq!(release.plan_id, live.plan_id);
            assert_eq!(release.digest, live.digest);
            assert_eq!(release.release_to_commit_ms.is_some(), commit);
        }
    }

    /// The commit of an authored-handle drag may land after the release frame.
    /// The release sample must finalize when it applies (exact + latency), and
    /// a commit that never applies is reported as not exact after a bound.
    #[test]
    fn deferred_property_commit_finalizes_the_release_sample() {
        for lands in [true, false] {
            let mut world = World::new();
            let mut registry = CapabilityRegistry::default();
            registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
            world.insert_resource(registry);
            world.init_resource::<History>();
            world.init_resource::<TraceState>();
            world.init_resource::<ActiveTransformPreview>();
            world.init_resource::<AuthoredEditPlanRegistry>();
            world.init_resource::<PendingCommandQueue>();
            world.init_resource::<SemanticEnforcement>();
            world.init_resource::<ElementIdAllocator>();
            world.init_resource::<crate::plugins::handles::HandleInteractionState>();
            let before: BoxedEntity = PrimitiveSnapshot {
                element_id: ElementId(1),
                primitive: BoxPrimitive {
                    centre: Vec3::ZERO,
                    half_extents: Vec3::splat(0.5),
                },
                rotation: ShapeRotation::default(),
                layer: None,
                material_assignment: None,
                opening_context: None,
                subobject_display_overrides: None,
            }
            .into();
            before.apply_to(&mut world);
            let after = before.translate_by(Vec3::X);
            crate::plugins::handles::set_property_drag_for_test(
                &mut world,
                before.clone(),
                after.clone(),
                "start",
                Vec3::ZERO,
            );
            begin(&mut world, 1);
            input(
                &mut world,
                &UxStep {
                    sequence: 1,
                    action: UxStepAction::MouseButton {
                        position: Vec2::ZERO,
                        button: MouseButton::Left,
                        state: ButtonState::Released,
                    },
                },
            );
            world
                .resource_mut::<crate::plugins::handles::HandleInteractionState>()
                .clear_property_drag_for_test();
            // Release frame: the commit has not applied yet.
            record_main_frame(&mut world);
            let release = observe(&world).unwrap().samples[0].clone();
            assert_eq!(release.committed_exact_candidate, None);
            assert_eq!(release.model_revision.revision, 0);
            if lands {
                let plan = AuthoredEditPlan::capture(
                    &world,
                    None,
                    world.resource::<History>().revision_token(),
                    PlanContext::default(),
                    vec![before],
                    vec![after],
                    Default::default(),
                )
                .unwrap();
                let plan = world
                    .resource_mut::<AuthoredEditPlanRegistry>()
                    .publish(plan)
                    .unwrap();
                queue_captured_plan(&mut world, plan.plan_id()).unwrap();
                apply_pending_history_commands_for_test(&mut world);
                record_main_frame(&mut world);
                let done = observe(&world).unwrap().samples[0].clone();
                assert_eq!(done.committed_exact_candidate, Some(true));
                assert!(done.release_to_commit_ms.is_some());
                assert_eq!(done.model_revision.revision, 1);
            } else {
                for _ in 0..=COMMIT_WAIT_FRAMES {
                    record_main_frame(&mut world);
                }
                let done = observe(&world).unwrap().samples[0].clone();
                assert_eq!(done.committed_exact_candidate, Some(false));
                assert_eq!(done.release_to_commit_ms, None);
            }
        }
    }
}
