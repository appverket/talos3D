#[cfg(feature = "perf-stats")]
use crate::time::Instant;
use std::collections::{HashMap, HashSet};
use std::f32::consts::PI;
use std::sync::Arc;

use bevy::{ecs::system::SystemParam, prelude::*, window::PrimaryWindow};

#[cfg(feature = "perf-stats")]
use crate::plugins::perf_stats::{add_gizmo_line_count, add_transform_preview_time, PerfStats};
use crate::{
    authored_entity::AuthoredEntity,
    authored_entity::BoxedEntity,
    capability_registry::CapabilityRegistry,
    plugins::{
        authored_edit_plan::{
            modifiers::{
                apply_edit_modifiers, EditModifierRequest, EditPlanDraft, EditPlanModifiers,
                OrderedEditModifier,
            },
            queue_captured_plan, AuthoredEditPlan, AuthoredEditPlanRegistry, InteractionId,
            PlanContext,
        },
        camera::OrbitCamera,
        commands::{
            find_entity_by_element_id_readonly, ApplyEntityChangesCommand, CreateEntityCommand,
        },
        cursor::{cursor_window_position, CursorWorldPos},
        drafting::authoring::{
            active_drafting_frame, active_drafting_plane, authoring_drag_plane_normal,
            authoring_rotation_axis,
        },
        face_edit::{FaceEditContext, PushPullContext, PushPullFace},
        history::{History, ModelRevision},
        identity::ElementId,
        inference::InferenceEngine,
        input_ownership::{InputOwnership, InputPhase, ModalKind},
        modeling::{
            bsp_csg::BooleanOp,
            csg::{CsgNode, CsgParentMap, CsgSnapshot},
            generic_snapshot::PrimitiveSnapshot,
            group::GroupMembers,
            group::GroupSnapshot,
            profile::ProfileExtrusion,
        },
        scene_ray,
        selection::Selected,
        snap::SnapResult,
        tools::ActiveTool,
        ui::StatusBarData,
    },
};

// Below this size normal detailed linked previews remain inexpensive.
const LINKED_PLACEMENT_MIN_MEMBERS: usize = 256;
const ROTATION_SNAP_INCREMENT_RADIANS: f32 = PI / 12.0;
const AXIS_LINE_LENGTH_METRES: f32 = 50.0;
const AXIS_X_COLOR: Color = Color::srgb(0.95, 0.3, 0.3);
const AXIS_Y_COLOR: Color = Color::srgb(0.35, 0.9, 0.35);
const AXIS_Z_COLOR: Color = Color::srgb(0.35, 0.55, 0.95);
const TRANSFORM_PREVIEW_COLOR: Color = Color::srgb(1.0, 0.8, 0.2);
const FEATURE_PUSH_PULL_EPSILON: f32 = 0.001;

mod copies;

pub struct TransformPlugin;

impl Plugin for TransformPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TransformState>()
            .init_resource::<ActiveTransformPreview>()
            .init_resource::<TransformPreviewModifiers>()
            .init_resource::<EditPlanModifiers>()
            .init_resource::<PivotPoint>()
            .configure_sets(
                Update,
                TransformVisualSystems::PreviewUpdate.before(TransformVisualSystems::PreviewDraw),
            )
            .configure_sets(
                Update,
                TransformVisualSystems::PreviewDraw.before(TransformVisualSystems::ConstraintDraw),
            )
            .add_systems(
                Update,
                (
                    activate_pending_transform
                        .in_set(InputPhase::ToolInput)
                        .before(crate::plugins::selection::SelectionInputSystems::Escape)
                        .run_if(in_state(ActiveTool::Select)),
                    handle_transform_input
                        .before(arm_scale_drag_on_mouse_press)
                        .in_set(InputPhase::ModalInput)
                        .run_if(in_state(ActiveTool::Select)),
                    arm_scale_drag_on_mouse_press
                        .in_set(InputPhase::ModalInput)
                        .before(cancel_transform)
                        .run_if(in_state(ActiveTool::Select)),
                    update_transform_preview
                        .after(confirm_transform)
                        .before(update_transform_status)
                        .in_set(InputPhase::ModalInput)
                        .in_set(TransformVisualSystems::PreviewUpdate)
                        .run_if(in_state(ActiveTool::Select)),
                    confirm_transform
                        .in_set(InputPhase::ModalInput)
                        .run_if(in_state(ActiveTool::Select)),
                    cancel_transform
                        .before(confirm_transform)
                        .in_set(InputPhase::ModalInput)
                        .run_if(in_state(ActiveTool::Select)),
                    update_transform_status
                        .in_set(InputPhase::ModalInput)
                        .run_if(in_state(ActiveTool::Select)),
                    draw_transform_preview
                        .in_set(TransformVisualSystems::PreviewDraw)
                        .run_if(in_state(ActiveTool::Select)),
                    draw_transform_constraint
                        .in_set(TransformVisualSystems::ConstraintDraw)
                        .run_if(in_state(ActiveTool::Select)),
                    draw_rotation_protractor
                        .in_set(TransformVisualSystems::ConstraintDraw)
                        .run_if(in_state(ActiveTool::Select)),
                    draw_scale_guides
                        .in_set(TransformVisualSystems::ConstraintDraw)
                        .run_if(in_state(ActiveTool::Select)),
                ),
            );
    }
}

#[derive(Resource, Default, Clone)]
pub struct ActiveTransformPreview {
    pub snapshots: Vec<BoxedEntity>,
    pub live_snapshot_application: bool,
    pub extra_originals: Vec<BoxedEntity>,
    /// The exact immutable candidate currently presented by the viewport.
    pub plan: Option<Arc<AuthoredEditPlan>>,
    pub interaction: Option<(InteractionId, ModelRevision)>,
    pub display_value: Option<f32>,
    pub refusal: Option<String>,
    #[doc(hidden)]
    pub placement_bounds: Option<crate::authored_entity::EntityBounds>,
    pub last_motion: Option<(TransformMotion, ModelRevision)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[doc(hidden)]
pub enum TransformMotion {
    Move(Vec3),
    Rotate(Quat),
    Scale(Vec3),
}

fn measured_motion(world: &World) -> Option<(TransformMotion, f32)> {
    let state = world.resource::<TransformState>();
    let numeric = state
        .numeric_buffer
        .as_deref()
        .and_then(|v| v.parse::<f32>().ok());
    let center = effective_pivot(state, world.resource::<PivotPoint>())?;
    match state.mode {
        TransformMode::Moving => move_delta(world, state, numeric)
            .map(|d| (TransformMotion::Move(d), numeric.unwrap_or(d.length()))),
        TransformMode::Rotating => rotation_delta(world, state, center, numeric).map(|v| {
            (
                TransformMotion::Rotate(rotation_quat(state.axis, v)),
                v.to_degrees(),
            )
        }),
        TransformMode::Scaling => scale_factor(world, state, center, numeric).map(|v| {
            (
                TransformMotion::Scale(v),
                display_scale_value(state.axis, v),
            )
        }),
        TransformMode::Idle => None,
    }
}

fn current_motion(world: &World) -> Option<TransformMotion> {
    measured_motion(world).map(|(motion, _)| motion)
}

pub type TransformPreviewModifier = fn(&World, &TransformState, &mut Vec<BoxedEntity>);

#[derive(Resource, Default, Clone)]
pub struct TransformPreviewModifiers {
    modifiers: Vec<OrderedEditModifier>,
}

impl TransformPreviewModifiers {
    pub fn register(&mut self, modifier: TransformPreviewModifier) {
        self.register_with_priority(0, modifier);
    }

    /// Register a semantic transform modifier with an explicit ordering
    /// priority. Higher-priority modifiers run first.
    ///
    /// More-specific child contracts (for example a window hosted by a wall)
    /// must be able to rewrite the direct edit before broader aggregate
    /// contracts (for example a building planted on terrain) interpret it.
    pub fn register_with_priority(&mut self, priority: i32, modifier: TransformPreviewModifier) {
        let id = format!("legacy.transform.{}", self.modifiers.len());
        self.modifiers.push(OrderedEditModifier::new(
            id,
            priority,
            "transform",
            move |world, request, draft| {
                if let Some(state) = request.payload::<TransformState>() {
                    modifier(world, state, &mut draft.after);
                }
            },
        ));
        self.modifiers
            .sort_by_key(|entry| std::cmp::Reverse(entry.priority()));
    }

    /// Audit the compatibility callbacks without exposing mutable registration.
    pub fn registered_modifiers(&self) -> impl Iterator<Item = (&str, i32)> {
        self.modifiers
            .iter()
            .map(|entry| (entry.id(), entry.priority()))
    }
}

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum TransformVisualSystems {
    PreviewUpdate,
    PreviewDraw,
    ConstraintDraw,
}

/// System set for the generic G/R/S transform shortcut systems.
/// Face-edit push/pull is ordered `.before(TransformShortcuts)` so it can
/// consume the G key before `begin_move` sees it.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct TransformShortcuts;

#[derive(Resource, Default, Clone)]
pub struct TransformState {
    pub mode: TransformMode,
    pub axis: AxisConstraint,
    pub numeric_buffer: Option<String>,
    pub move_source_ids: Arc<HashSet<ElementId>>,
    pub copy_mode: bool,
    pub copy_ids: HashMap<ElementId, ElementId>,
    pub copy_error: Option<String>,
    pub copy_originals: Vec<Entity>,
    pub initial_cursor: Option<Vec3>,
    pub initial_snapshots: Vec<(Entity, BoxedEntity)>,
    pub preview_entities: Vec<(ElementId, Entity)>,
    pub pivot_override: Option<Vec3>,
    pub confirm_on_release: bool,
    /// When set, the transform activates as soon as the cursor enters the viewport.
    pub pending_mode: Option<TransformMode>,
    /// Explicit grab anchor for an insertion gesture started from chrome.
    pub pending_options: Option<TransformStartOptions>,
}

impl TransformState {
    /// Returns true when no transform operation is actively running.
    /// Note: pending state (waiting for cursor to enter viewport) is still considered idle
    /// so that handles and visual feedback remain visible.
    pub fn is_idle(&self) -> bool {
        self.mode == TransformMode::Idle
    }

    pub fn is_pending(&self) -> bool {
        self.pending_mode.is_some()
    }

    pub fn clear(&mut self) {
        self.mode = TransformMode::Idle;
        self.axis = AxisConstraint::None;
        self.numeric_buffer = None;
        self.move_source_ids = Default::default();
        self.copy_mode = false;
        self.copy_ids.clear();
        self.copy_error = None;
        self.copy_originals.clear();
        self.initial_cursor = None;
        self.initial_snapshots.clear();
        self.preview_entities.clear();
        self.pivot_override = None;
        self.confirm_on_release = false;
        self.pending_mode = None;
        self.pending_options = None;
    }
}

/// The pivot point is the center of rotation and scale operations.
/// Click a handle to set it; it resets when the selection changes.
/// When not set, defaults to the center of the selection.
#[derive(Resource, Default, Clone, Copy)]
pub struct PivotPoint {
    pub position: Option<Vec3>,
}

#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
pub enum TransformMode {
    #[default]
    Idle,
    Moving,
    Rotating,
    Scaling,
}

#[derive(Debug, Default, PartialEq, Clone, Copy)]
pub enum AxisConstraint {
    #[default]
    None,
    X,
    Y,
    Z,
    PlaneYZ,
    PlaneXZ,
    PlaneXY,
    /// Constrain movement to an arbitrary direction (e.g., face normal for push/pull).
    Custom(Vec3),
}

struct TransformPreview {
    draft: Option<EditPlanDraft>,
    after: Vec<BoxedEntity>,
    display_value: Option<f32>,
}

#[derive(Clone, Copy, Default)]
pub struct TransformStartOptions {
    pub axis: AxisConstraint,
    pub initial_cursor: Option<Vec3>,
    pub pivot_override: Option<Vec3>,
    pub confirm_on_release: bool,
}

pub fn start_transform_mode(world: &mut World, mode: TransformMode) -> Result<(), String> {
    start_transform_mode_with_options(world, mode, TransformStartOptions::default())
}

pub fn start_transform_mode_with_options(
    world: &mut World,
    mode: TransformMode,
    options: TransformStartOptions,
) -> Result<(), String> {
    if !world.resource::<InputOwnership>().is_idle() {
        return Err("Input is owned by another system".to_string());
    }
    if !world.resource::<TransformState>().is_idle() {
        return Err("A transform is already active".to_string());
    }

    let initial_snapshots = collect_selected_snapshots(world);
    if initial_snapshots.is_empty() {
        return Err("No selection to transform".to_string());
    }

    // An unconstrained rotation inside Drafting turns in the Draft plane, so the
    // gesture, the measured angle, and the committed edit all agree on one axis.
    let held_axis = (mode == TransformMode::Moving && options.axis == AxisConstraint::None)
        .then(|| {
            world
                .get_resource::<ButtonInput<KeyCode>>()
                .and_then(held_move_axis)
        })
        .flatten();
    let axis = held_axis
        .map(|(_, axis)| axis)
        .unwrap_or_else(|| drafting_rotation_axis(world, mode, options.axis));

    // A large linked instance is manipulated as one placement. Capture its
    // extent once; only the displayed rigid pose changes during the gesture.
    let placement_bounds = if matches!(mode, TransformMode::Moving | TransformMode::Rotating)
        && world.resource::<PushPullContext>().active_face.is_none()
    {
        let selected = world
            .query_filtered::<Entity, With<Selected>>()
            .single(world)
            .ok();
        selected
            .and_then(|entity| world.get::<GroupMembers>(entity))
            .filter(|group| {
                group.linked_model.as_ref().is_some_and(|link| {
                    // A host-added member (for example, an adaptive foundation) can
                    // deform independently. Keep it on the detailed preview path.
                    if link.source_to_scene_ids.len() < LINKED_PLACEMENT_MIN_MEMBERS {
                        return false;
                    }
                    let mapped: HashSet<_> = link
                        .source_to_scene_ids
                        .iter()
                        .map(|m| m.scene_id)
                        .collect();
                    initial_snapshots
                        .iter()
                        .all(|(_, s)| mapped.contains(&s.element_id()))
                })
            })
            .and_then(|group| {
                crate::plugins::modeling::group::compute_group_bounds_from_world(
                    world,
                    &group.member_ids,
                )
            })
    } else {
        None
    };
    let start_pivot = options
        .pivot_override
        .or_else(|| world.resource::<PivotPoint>().position)
        .or_else(|| placement_bounds.map(|bounds| bounds.center()))
        .or_else(|| selection_center(&initial_snapshots));
    let rotation_plane_cursor = (mode == TransformMode::Rotating)
        .then(|| start_pivot.and_then(|center| rotation_cursor_on_plane(world, center, axis)))
        .flatten();
    let Some(initial_cursor) = initial_transform_cursor_for_mode(
        mode,
        options.initial_cursor,
        rotation_plane_cursor,
        current_transform_cursor(world),
    ) else {
        return Err("Cursor is not over the modeling viewport".to_string());
    };

    begin_plan_interaction(world)?;
    if let Some((key, _)) = held_axis {
        // Startup already applied this physical press. Modal input may still
        // run in the same frame (for example when started by a command).
        if let Some(messages) =
            world.get_resource::<Messages<bevy::input::keyboard::KeyboardInput>>()
        {
            let end = messages.oldest_message_count() + messages.len();
            world.init_resource::<TransformKeyboardCursor>();
            world.resource_mut::<TransformKeyboardCursor>().seeded_axis = Some((key, end));
        } else {
            world
                .resource_mut::<ButtonInput<KeyCode>>()
                .clear_just_pressed(key);
        }
    }
    world
        .resource_mut::<ActiveTransformPreview>()
        .placement_bounds = placement_bounds;
    let free_move = world.resource::<PushPullContext>().active_face.is_none();
    let mut transform_state = world.resource_mut::<TransformState>();
    transform_state.mode = mode;
    transform_state.axis = axis;
    transform_state.numeric_buffer = None;
    transform_state.initial_cursor = Some(initial_cursor);
    if mode == TransformMode::Moving && free_move {
        transform_state.move_source_ids = Arc::new(
            initial_snapshots
                .iter()
                .map(|(_, s)| s.element_id())
                .collect(),
        );
    }
    transform_state.initial_snapshots = initial_snapshots;
    transform_state.pivot_override = start_pivot;
    transform_state.confirm_on_release = options.confirm_on_release;

    // Immediately set InputOwnership so other systems in this same frame
    // see Modal and don't process stale input events.
    *world.resource_mut::<InputOwnership>() = InputOwnership::Modal(ModalKind::Transform);
    if world
        .get_resource::<ButtonInput<KeyCode>>()
        .is_some_and(|keys| keys.pressed(KeyCode::AltLeft) || keys.pressed(KeyCode::AltRight))
    {
        copies::toggle(world);
    }

    Ok(())
}

fn initial_transform_cursor_for_mode(
    mode: TransformMode,
    explicit_cursor: Option<Vec3>,
    rotation_plane_cursor: Option<Vec3>,
    fallback_cursor: Option<Vec3>,
) -> Option<Vec3> {
    match mode {
        TransformMode::Rotating => {
            // Rotation is defined by the cursor ray projected onto the active
            // plane through the pivot. Widget handles are presentation, so an
            // explicit handle cursor must not override that semantic cursor.
            rotation_plane_cursor
                .or(explicit_cursor)
                .or(fallback_cursor)
        }
        _ => explicit_cursor.or(fallback_cursor),
    }
}

fn activate_pending_transform(world: &mut World) {
    let pending_mode = world.resource::<TransformState>().pending_mode;
    let Some(mode) = pending_mode else {
        return;
    };

    // Cancel pending on Escape
    if world
        .resource::<ButtonInput<KeyCode>>()
        .just_pressed(KeyCode::Escape)
    {
        let interaction = world
            .resource_mut::<ActiveTransformPreview>()
            .interaction
            .take();
        if let Some((id, _)) = interaction {
            world.resource_mut::<AuthoredEditPlanRegistry>().cancel(&id);
        }
        *world.resource_mut::<ActiveTransformPreview>() = ActiveTransformPreview::default();
        world.resource_mut::<TransformState>().clear();
        crate::plugins::modeling::linked_model::finish_linked_placement_gesture(world, false);
        world.resource_mut::<StatusBarData>().hint.clear();
        world
            .resource_mut::<ButtonInput<KeyCode>>()
            .clear_just_pressed(KeyCode::Escape);
        return;
    }

    // A toolbar/menu release can still own input while the cursor already
    // lies over the viewport. Retain the pending operation until that owner
    // releases it, instead of clearing it on a failed activation attempt.
    if !world.resource::<InputOwnership>().is_idle() {
        return;
    }

    // File-picker confirmation must not become placement confirmation. Wait
    // for the native dialog's Enter/mouse press to be released before arming.
    let keys = world.resource::<ButtonInput<KeyCode>>();
    if keys.pressed(KeyCode::Enter)
        || keys.pressed(KeyCode::NumpadEnter)
        || world
            .get_resource::<ButtonInput<MouseButton>>()
            .is_some_and(|buttons| buttons.pressed(MouseButton::Left))
    {
        return;
    }

    if world
        .get_resource::<crate::plugins::history::PendingCommandQueue>()
        .is_some_and(|queue| !queue.is_empty())
    {
        return;
    }

    // Try to activate — this succeeds once the cursor is over the viewport
    if current_transform_cursor(world).is_some() {
        let options = world
            .resource::<TransformState>()
            .pending_options
            .unwrap_or_default();
        // Native insertion can still be queued for history this frame. Retain
        // the gesture and anchor until its authored base is committed.
        if start_transform_mode_with_options(world, mode, options).is_ok() {
            let mut state = world.resource_mut::<TransformState>();
            state.pending_mode = None;
            state.pending_options = None;
        }
    } else {
        // Show pending status
        let mode_label = match mode {
            TransformMode::Moving => "Move",
            TransformMode::Rotating => "Rotate",
            TransformMode::Scaling => "Scale",
            TransformMode::Idle => return,
        };
        world.resource_mut::<StatusBarData>().hint =
            format!("{mode_label}: move cursor to viewport · Esc cancel");
    }
}

#[derive(Resource, Default)]
struct TransformKeyboardCursor {
    reader: bevy::ecs::message::MessageCursor<bevy::input::keyboard::KeyboardInput>,
    seeded_axis: Option<(KeyCode, usize)>,
}

fn handle_transform_input(world: &mut World) {
    world.init_resource::<TransformKeyboardCursor>();
    let native_events = world.resource_scope(|world, mut cursor: Mut<TransformKeyboardCursor>| {
        world
            .get_resource::<Messages<bevy::input::keyboard::KeyboardInput>>()
            .map(|events| {
                let seeded = cursor.seeded_axis.take();
                cursor
                    .reader
                    .read_with_id(events)
                    .filter(|(event, id)| {
                        !seeded.is_some_and(|(key, end)| event.key_code == key && id.id < end)
                    })
                    .map(|(event, _)| event.clone())
                    .collect::<Vec<_>>()
            })
    });
    if !world.resource::<InputOwnership>().is_modal() {
        copies::input(world, native_events.as_deref().unwrap_or_default());
        return;
    }

    let keys = world.resource::<ButtonInput<KeyCode>>();
    let shift_pressed = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    // Preserve native text order and keyboard-layout meaning (e.g. Swedish
    // minus lives on the physical Slash key). ButtonInput folds repeated keys
    // in one frame and cannot represent a typed measurement faithfully.
    // Use one delivery source for the session. A native message and the
    // ButtonInput edge derived from it can arrive in different updates.
    let just_pressed: Vec<KeyCode> = if let Some(events) = native_events {
        events
            .iter()
            .filter(|event| {
                event.state == bevy::input::ButtonState::Pressed
                    && !(event.repeat
                        && (axis_for_key(event.key_code, shift_pressed).is_some()
                            || matches!(event.key_code, KeyCode::AltLeft | KeyCode::AltRight)))
            })
            .map(|event| {
                let text = event.text.as_deref().or_else(|| {
                    if let bevy::input::keyboard::Key::Character(text) = &event.logical_key {
                        Some(text.as_str())
                    } else {
                        None
                    }
                });
                match text {
                    Some("0") => KeyCode::Digit0,
                    Some("1") => KeyCode::Digit1,
                    Some("2") => KeyCode::Digit2,
                    Some("3") => KeyCode::Digit3,
                    Some("4") => KeyCode::Digit4,
                    Some("5") => KeyCode::Digit5,
                    Some("6") => KeyCode::Digit6,
                    Some("7") => KeyCode::Digit7,
                    Some("8") => KeyCode::Digit8,
                    Some("9") => KeyCode::Digit9,
                    Some("-") => KeyCode::Minus,
                    Some(".") | Some(",") => KeyCode::Period,
                    _ => event.key_code,
                }
            })
            .collect()
    } else {
        keys.get_just_pressed().copied().collect()
    };

    if just_pressed
        .iter()
        .any(|k| matches!(k, KeyCode::AltLeft | KeyCode::AltRight))
    {
        copies::toggle(world);
    }
    let mut transform_state = world.resource_mut::<TransformState>();

    for key in just_pressed {
        if let Some(axis) = axis_for_key(key, shift_pressed) {
            transform_state.axis = if shift_pressed {
                axis
            } else {
                toggle_axis(transform_state.axis, axis)
            };
            continue;
        }
        match key {
            KeyCode::Digit0 | KeyCode::Numpad0 => {
                push_numeric_char(&mut transform_state.numeric_buffer, '0')
            }
            KeyCode::Digit1 | KeyCode::Numpad1 => {
                push_numeric_char(&mut transform_state.numeric_buffer, '1')
            }
            KeyCode::Digit2 | KeyCode::Numpad2 => {
                push_numeric_char(&mut transform_state.numeric_buffer, '2')
            }
            KeyCode::Digit3 | KeyCode::Numpad3 => {
                push_numeric_char(&mut transform_state.numeric_buffer, '3')
            }
            KeyCode::Digit4 | KeyCode::Numpad4 => {
                push_numeric_char(&mut transform_state.numeric_buffer, '4')
            }
            KeyCode::Digit5 | KeyCode::Numpad5 => {
                push_numeric_char(&mut transform_state.numeric_buffer, '5')
            }
            KeyCode::Digit6 | KeyCode::Numpad6 => {
                push_numeric_char(&mut transform_state.numeric_buffer, '6')
            }
            KeyCode::Digit7 | KeyCode::Numpad7 => {
                push_numeric_char(&mut transform_state.numeric_buffer, '7')
            }
            KeyCode::Digit8 | KeyCode::Numpad8 => {
                push_numeric_char(&mut transform_state.numeric_buffer, '8')
            }
            KeyCode::Digit9 | KeyCode::Numpad9 => {
                push_numeric_char(&mut transform_state.numeric_buffer, '9')
            }
            KeyCode::Period | KeyCode::NumpadDecimal | KeyCode::NumpadComma => {
                if !transform_state
                    .numeric_buffer
                    .as_deref()
                    .unwrap_or_default()
                    .contains('.')
                {
                    push_numeric_char(&mut transform_state.numeric_buffer, '.');
                }
            }
            KeyCode::Minus | KeyCode::NumpadSubtract => {
                push_minus(&mut transform_state.numeric_buffer)
            }
            KeyCode::Backspace | KeyCode::NumpadBackspace => {
                pop_numeric_char(&mut transform_state.numeric_buffer)
            }
            _ => {}
        }
    }
}

fn update_transform_preview(world: &mut World) {
    #[cfg(feature = "perf-stats")]
    let start = Instant::now();
    if world.resource::<TransformState>().is_idle() {
        return;
    }
    if world
        .get_resource::<crate::plugins::modeling::boundary_edit::BoundarySession>()
        .is_some_and(|s| s.0.is_some())
    {
        let state = world.resource::<TransformState>().clone();
        let pp = world.resource::<PushPullContext>().active_face.clone();
        let numeric = state
            .numeric_buffer
            .as_deref()
            .and_then(|v| v.parse::<f32>().ok());
        if let Some(distance) = pp
            .as_ref()
            .and_then(|pp| push_pull_distance(world, &state, pp, numeric))
        {
            match crate::plugins::modeling::boundary_edit::preview(world, distance) {
                Ok(after) => {
                    let mut active = world.resource_mut::<ActiveTransformPreview>();
                    active.snapshots = after;
                    active.display_value = Some(distance);
                    active.refusal = None;
                }
                Err(error) => {
                    crate::plugins::modeling::boundary_edit::restore(world);
                    world
                        .resource_mut::<crate::plugins::modeling::boundary_edit::BoundarySession>()
                        .0
                        .as_mut()
                        .unwrap()
                        .presented = None;
                    world.resource_mut::<ActiveTransformPreview>().refusal = Some(error.clone());
                    world.resource_mut::<StatusBarData>().hint = error;
                }
            }
        }
        #[cfg(feature = "perf-stats")]
        {
            add_transform_preview_time(&mut world.resource_mut::<PerfStats>(), start.elapsed());
        }
        return;
    }
    if world
        .resource::<ActiveTransformPreview>()
        .placement_bounds
        .is_some()
        && matches!(current_motion(world), Some(TransformMotion::Rotate(q)) if !(q * Vec3::Y).abs_diff_eq(Vec3::Y, 1e-5))
    {
        let mut active = world.resource_mut::<ActiveTransformPreview>();
        active.placement_bounds = None;
        active.last_motion = None;
    }
    if world
        .resource::<ActiveTransformPreview>()
        .placement_bounds
        .is_some()
    {
        let revision = world.resource::<History>().revision_token();
        if let Some((motion, value)) = measured_motion(world) {
            let mut active = world.resource_mut::<ActiveTransformPreview>();
            if active
                .interaction
                .as_ref()
                .is_some_and(|(_, base)| *base == revision)
            {
                if active
                    .last_motion
                    .as_ref()
                    .is_none_or(|(old, _)| *old != motion)
                {
                    active.plan = None;
                    active.refusal = None;
                }
                active.last_motion = Some((motion, revision));
                active.display_value = Some(value);
            } else {
                active.last_motion = None;
                active.plan = None;
                active.refusal = Some("The model changed during placement".into());
            }
        }
        return;
    }
    // Leaving the viewport is not a rejected edit. Retain the last valid
    // presentation and candidate until input resumes or the user cancels.
    if world.resource::<TransformState>().mode == TransformMode::Moving
        && world.resource::<PushPullContext>().active_face.is_none()
        && current_motion(world).is_none()
    {
        return;
    }
    // A stationary gesture (including a refused candidate) must not rebuild and
    // serialize thousands of members every frame. Revision changes invalidate
    // this cache; commit still checks the captured authored base independently.
    if world.resource::<PushPullContext>().active_face.is_none() {
        if let Some(motion) = current_motion(world) {
            let key = (motion, world.resource::<History>().revision_token());
            if world
                .resource::<ActiveTransformPreview>()
                .last_motion
                .as_ref()
                == Some(&key)
            {
                return;
            }
            world.resource_mut::<ActiveTransformPreview>().last_motion = Some(key);
        }
    }
    // Modifiers read authored data. Remove last frame's non-rigid presentation
    // before planning so a dependent never becomes its own next-frame base.
    if world.resource::<PushPullContext>().active_face.is_none() {
        if let Err(reason) = restore_captured_presentation(world) {
            invalidate_transform_candidate(world, &reason);
            return;
        }
    }
    let Some(preview) = compute_preview(world) else {
        invalidate_transform_candidate(world, "No candidate at this cursor");
        return;
    };
    let push_pull = world.resource::<PushPullContext>().active_face.is_some();
    if !push_pull {
        if let Err(error) = publish_transform_candidate(world, &preview) {
            invalidate_transform_candidate(world, &error);
            return;
        }
    }
    world.resource_mut::<ActiveTransformPreview>().display_value = preview.display_value;

    let before = &world.resource::<TransformState>().initial_snapshots;
    let by_id = before
        .iter()
        .map(|(_, s)| (s.element_id(), s))
        .collect::<HashMap<_, _>>();
    let live_snapshot_application = preview_requires_snapshot_application(&preview.after)
        || preview.after.iter().any(|after| {
            after.type_name() != "group"
                && !after.0.isolated_snapshot_preview()
                && by_id.get(&after.element_id()).is_some_and(|before| {
                    after.0.preview_transform_from(before.0.as_ref()).is_none()
                })
        });
    remember_preview_extra_originals(world, &preview.after);
    restore_live_snapshot_preview_on_transition(world, live_snapshot_application);
    {
        let mut active_preview = world.resource_mut::<ActiveTransformPreview>();
        active_preview.snapshots = preview.after.clone();
        active_preview.live_snapshot_application = live_snapshot_application;
    }

    let push_pull_face = world.resource::<PushPullContext>().active_face.clone();
    let is_push_pull = push_pull_face.is_some();
    let mode = world.resource::<TransformState>().mode;

    if is_push_pull {
        // Push/pull genuinely deforms geometry (face extrusion) — this cannot
        // be represented as a Transform change, so apply directly to the entity.
        let pairs: Vec<_> = world
            .resource::<TransformState>()
            .initial_snapshots
            .iter()
            .map(|(_, s)| s.clone())
            .zip(preview.after.iter().cloned())
            .collect();
        for (before, after) in &pairs {
            after.apply_with_previous(world, Some(before));
        }
        if let Some(pp) = push_pull_face {
            sync_feature_push_pull_preview(world, &pp, preview.display_value.unwrap_or(0.0));
        }
        return;
    }

    if live_snapshot_application {
        restore_preview_transforms(world);
        apply_live_snapshot_preview(world, &preview.after);
        #[cfg(feature = "perf-stats")]
        {
            let elapsed = start.elapsed();
            let mut perf_stats = world.resource_mut::<PerfStats>();
            add_transform_preview_time(&mut perf_stats, elapsed);
        }
        return;
    }

    // For Move/Rotate/Scale: update only the entity's Transform component.
    // The geometry is never mutated — confirm/cancel simply restores the
    // original Transform, and the history system applies real changes.
    if matches!(
        mode,
        TransformMode::Moving | TransformMode::Rotating | TransformMode::Scaling
    ) {
        let is_scaling = mode == TransformMode::Scaling;
        let preview_transforms: Vec<_> = world
            .resource::<TransformState>()
            .initial_snapshots
            .iter()
            .zip(preview.after.iter())
            .filter_map(|((entity, before), after)| {
                let mut transform = after.0.preview_transform_from(before.0.as_ref())?;
                if is_scaling {
                    if let Some(scale) = preview_scale(before, after) {
                        transform = transform.with_scale(scale);
                    }
                }
                Some((*entity, transform))
            })
            .collect();

        for (entity, transform) in preview_transforms {
            if let Ok(mut entity_mut) = world.get_entity_mut(entity) {
                entity_mut.insert(transform);
            }
        }

        // Members that can't be represented by a rigid Transform are handled by
        // `live_snapshot_application` above. Keeping this path transform-only is
        // important: a selected semantic aggregate must not be split between
        // transient `Transform` previews and authored snapshot mutations.
        let live_preview: Vec<BoxedEntity> = world
            .resource::<TransformState>()
            .initial_snapshots
            .iter()
            .zip(preview.after.iter())
            .filter(|((_, _), after)| after.preview_transform().is_none())
            .map(|((_, _), after)| after.clone())
            .collect();
        for snapshot in &live_preview {
            snapshot.apply_to(world);
        }
    }

    #[cfg(feature = "perf-stats")]
    {
        let elapsed = start.elapsed();
        let mut perf_stats = world.resource_mut::<PerfStats>();
        add_transform_preview_time(&mut perf_stats, elapsed);
    }
}

/// Restore only state owned by this presentation. Never overwrite an external
/// authored edit, even when a legacy writer forgot to advance History.
fn restore_captured_presentation(world: &mut World) -> Result<(), String> {
    use crate::plugins::authored_edit_plan::capture_snapshot_index;
    if world
        .resource::<ActiveTransformPreview>()
        .placement_bounds
        .is_some()
    {
        // Bounds presentation never writes authored or render components.
        // The queued plan still preflights every original at commit.
        return Ok(());
    }
    let active = world.resource::<ActiveTransformPreview>().clone();
    let Some((_, base)) = &active.interaction else {
        return Ok(());
    };
    let current_revision = world.resource::<History>().revision_token();
    if current_revision.document_id != base.document_id {
        return Err("The document was replaced; this gesture is stale".into());
    }
    let originals = world
        .resource::<TransformState>()
        .initial_snapshots
        .iter()
        .map(|(_, s)| s.clone())
        .chain(active.extra_originals.iter().cloned())
        .collect::<Vec<_>>();
    let after = active
        .snapshots
        .iter()
        .map(|s| (s.element_id(), s))
        .collect::<HashMap<_, _>>();
    let mut changed = current_revision != *base;
    let mut mismatches = Vec::new();
    let matching =
        crate::plugins::authored_edit_plan::matching_snapshot_entities(world, &originals);
    let current_snapshots = capture_snapshot_index(
        world,
        originals
            .iter()
            .map(BoxedEntity::element_id)
            .filter(|id| !matching.contains_key(id)),
    );
    for before in originals {
        let current_entry = current_snapshots.get(&before.element_id());
        let current = current_entry.map(|(_, snapshot)| snapshot);
        if matching.contains_key(&before.element_id()) || current == Some(&before) {
            if let (Some(entity), Some(transform)) = (
                matching
                    .get(&before.element_id())
                    .copied()
                    .or_else(|| current_entry.map(|(entity, _)| *entity)),
                before.preview_transform(),
            ) {
                world.entity_mut(entity).insert(transform);
            }
        } else if (active.live_snapshot_application
            || before.type_name() == "group"
            || before.0.isolated_snapshot_preview())
            && current == after.get(&before.element_id()).copied()
        {
            before.apply_to(world);
        } else {
            changed = true;
            mismatches.push(format!(
                "{} ({})",
                before.element_id().0,
                before.type_name()
            ));
        }
    }
    world
        .resource_mut::<ActiveTransformPreview>()
        .live_snapshot_application = false;
    if changed {
        Err(format!(
            "The authored model changed during the gesture; preview again. Changed: {}",
            mismatches.join(", ")
        ))
    } else {
        Ok(())
    }
}

/// A native command arriving while a gesture is active gets the restored
/// authored base. It cannot commit on top of transient dependent geometry.
pub(crate) fn cancel_for_external_command(world: &mut World) {
    if !world
        .get_resource::<TransformState>()
        .is_some_and(|s| !s.is_idle())
    {
        return;
    }
    let push_pull = world.resource::<PushPullContext>().active_face.clone();
    if let Some(id) = push_pull.as_ref().and_then(|p| p.live_csg) {
        teardown_live_csg(world, id);
    }
    restore_previews_and_clear_session(world, push_pull.is_some());
}

fn begin_plan_interaction(world: &mut World) -> Result<(), String> {
    crate::plugins::document_state::require_editable(world)?;
    let base = world.resource::<History>().revision_token();
    let id = world
        .resource_mut::<AuthoredEditPlanRegistry>()
        .begin_interaction(base.clone())
        .map_err(|e| e.to_string())?;
    world.resource_mut::<ActiveTransformPreview>().interaction = Some((id, base));
    Ok(())
}

fn publish_transform_candidate(
    world: &mut World,
    preview: &TransformPreview,
) -> Result<(), String> {
    if world
        .resource::<ActiveTransformPreview>()
        .interaction
        .is_none()
    {
        begin_plan_interaction(world)?;
    }
    let (interaction, base) = world
        .resource::<ActiveTransformPreview>()
        .interaction
        .clone()
        .unwrap();
    let draft = preview
        .draft
        .as_ref()
        .expect("ordinary transform has a draft");
    let mut context = draft.context.clone();
    let (before, after) = if world.resource::<TransformState>().copy_mode {
        context.request_kind = "copy".into();
        context.intent = "Place transform copy".into();
        context.mutation_scope = "copies".into();
        (
            Vec::new(),
            copies::candidate(world.resource::<TransformState>(), draft)?,
        )
    } else {
        (draft.before.clone(), draft.after.clone())
    };
    let plan = AuthoredEditPlan::capture(
        world,
        Some(interaction),
        base,
        context,
        before,
        after,
        draft.semantic_intents.clone(),
    )
    .map_err(|e| e.to_string())?;
    if world
        .resource::<ActiveTransformPreview>()
        .plan
        .as_ref()
        .is_some_and(|active| {
            active.digest() == plan.digest()
                && world
                    .resource::<AuthoredEditPlanRegistry>()
                    .get(active.plan_id())
                    .is_some()
        })
    {
        return Ok(());
    }
    let plan = world
        .resource_mut::<AuthoredEditPlanRegistry>()
        .publish(plan)
        .map_err(|e| e.to_string())?;
    let mut active = world.resource_mut::<ActiveTransformPreview>();
    active.refusal = (!plan.can_commit()).then(|| plan.context().findings.join("; "));
    active.plan = Some(plan);
    Ok(())
}

fn invalidate_transform_candidate(world: &mut World, reason: &str) {
    let interaction = world
        .resource::<ActiveTransformPreview>()
        .interaction
        .clone();
    if let Some((id, _)) = interaction {
        world
            .resource_mut::<AuthoredEditPlanRegistry>()
            .discard_candidate(&id);
    }
    let mut active = world.resource_mut::<ActiveTransformPreview>();
    active.plan = None;
    active.snapshots.clear();
    active.live_snapshot_application = false;
    active.refusal = Some(reason.into());
}

/// A semantic modifier can make consecutive drag frames use different preview
/// paths. For example, a valid hosted-window position adds non-rigid opening
/// and relation snapshots, while an invalid position intentionally collapses
/// back to the original rigid occurrence only. Before switching from live
/// snapshot application to the rigid `Transform` path, restore every authored
/// snapshot touched by the live preview. Otherwise the authored snapshots can
/// look reverted while generated occurrence parts or dependent meshes remain
/// at the last valid preview position.
fn restore_live_snapshot_preview_on_transition(
    world: &mut World,
    next_live_snapshot_application: bool,
) {
    let was_live_snapshot_application = world
        .resource::<ActiveTransformPreview>()
        .live_snapshot_application;
    if !was_live_snapshot_application || next_live_snapshot_application {
        return;
    }

    let originals = world
        .resource::<TransformState>()
        .initial_snapshots
        .iter()
        .map(|(_, snapshot)| snapshot.clone())
        .collect::<Vec<_>>();
    for snapshot in &originals {
        snapshot.apply_to(world);
    }

    let extra_originals = world
        .resource::<ActiveTransformPreview>()
        .extra_originals
        .clone();
    for snapshot in &extra_originals {
        snapshot.apply_to(world);
    }
}

fn preview_requires_snapshot_application(after: &[BoxedEntity]) -> bool {
    after.iter().any(|snapshot| {
        snapshot.type_name() != "group"
            && !snapshot.0.isolated_snapshot_preview()
            && snapshot.preview_transform().is_none()
    })
}

fn apply_live_snapshot_preview(world: &mut World, after: &[BoxedEntity]) {
    let before_by_id = world
        .resource::<TransformState>()
        .initial_snapshots
        .iter()
        .map(|(_, snapshot)| (snapshot.element_id(), snapshot.clone()))
        .collect::<HashMap<_, _>>();

    let entities = world
        .query::<(Entity, &ElementId)>()
        .iter(world)
        .map(|(entity, id)| (*id, entity))
        .collect::<HashMap<_, _>>();
    for snapshot in after {
        let previous = before_by_id.get(&snapshot.element_id());
        // Imported immutable meshes keep their GPU pose even when small hosted
        // dependents require authored presentation. Both consume this same plan;
        // never materialize every mesh just because a relation needs updating.
        if snapshot
            .0
            .as_any()
            .is::<crate::plugins::modeling::snapshots::RigidMeshSnapshot>()
        {
            if let (Some(previous), Some(entity)) = (previous, entities.get(&snapshot.element_id()))
            {
                if let Some(pose) = snapshot.0.preview_transform_from(previous.0.as_ref()) {
                    world.entity_mut(*entity).insert(pose);
                    continue;
                }
            }
        }
        snapshot.apply_with_previous(world, previous);
    }
}

fn remember_preview_extra_originals(world: &mut World, after: &[BoxedEntity]) {
    let initial_ids = world
        .resource::<TransformState>()
        .initial_snapshots
        .iter()
        .map(|(_, snapshot)| snapshot.element_id())
        .collect::<HashSet<_>>();
    let remembered_ids = world
        .resource::<ActiveTransformPreview>()
        .extra_originals
        .iter()
        .map(BoxedEntity::element_id)
        .collect::<HashSet<_>>();
    let to_capture = after
        .iter()
        .map(BoxedEntity::element_id)
        .filter(|id| !initial_ids.contains(id) && !remembered_ids.contains(id))
        .collect::<Vec<_>>();
    if to_capture.is_empty() {
        return;
    }

    let registry = world.resource::<CapabilityRegistry>();
    let mut captured = Vec::new();
    for element_id in to_capture {
        let Some(entity) = find_entity_by_element_id_readonly(world, element_id) else {
            continue;
        };
        let Ok(entity_ref) = world.get_entity(entity) else {
            continue;
        };
        if let Some(snapshot) = registry.capture_snapshot(&entity_ref, world) {
            captured.push(snapshot);
        }
    }
    if !captured.is_empty() {
        world
            .resource_mut::<ActiveTransformPreview>()
            .extra_originals
            .extend(captured);
    }
}

fn arm_scale_drag_on_mouse_press(world: &mut World) {
    if !world.resource::<InputOwnership>().is_modal() {
        return;
    }

    let mouse_buttons = world.resource::<ButtonInput<MouseButton>>();
    if !should_rebase_scale_drag(world.resource::<TransformState>(), mouse_buttons) {
        return;
    }

    let Some(cursor) = current_transform_cursor(world) else {
        return;
    };

    let mut transform_state = world.resource_mut::<TransformState>();
    transform_state.initial_cursor = Some(cursor);
    transform_state.confirm_on_release = true;
}

fn confirm_transform(world: &mut World) {
    if !world.resource::<InputOwnership>().is_modal() {
        return;
    }
    if world.resource::<TransformState>().is_idle() {
        return;
    }

    let confirm = {
        let mouse_buttons = world.resource::<ButtonInput<MouseButton>>();
        let keys = world.resource::<ButtonInput<KeyCode>>();
        should_confirm_transform(world.resource::<TransformState>(), mouse_buttons, keys)
    };
    if !confirm {
        return;
    }
    // The click that places the edit is not also a selection click: without
    // this, confirming over empty space deselected what was just moved.
    crate::plugins::selection::consume_primary_pointer_gesture(world);

    if let Some(gesture) = world
        .get_resource::<crate::plugins::modeling::boundary_edit::BoundarySession>()
        .and_then(|s| s.0.clone())
    {
        let Some(plan) = gesture.presented else {
            return;
        };
        let closed = !plan
            .after
            .iter()
            .any(|s| s.element_id() == gesture.binding.target);
        restore_previews_and_clear_session(world, true);
        crate::plugins::modeling::boundary_edit::enqueue(world, plan);
        deselect_all_after_push_pull(world, true);
        if closed {
            world.resource_mut::<FaceEditContext>().selected_face = None;
            world
                .resource_mut::<crate::capability_registry::SubobjectSelection>()
                .refs
                .clear();
        }
        return;
    }
    if world.resource::<PushPullContext>().active_face.is_none() {
        confirm_captured_transform(world);
        return;
    }
    // Feature push/pull still has a separate type-migration/CSG finalization
    // contract. It uses the presented snapshots, never a fresh release replan.
    let active = world.resource::<ActiveTransformPreview>();
    let preview = TransformPreview {
        after: active.snapshots.clone(),
        display_value: active.display_value,
        draft: None,
    };
    let mut before = world
        .resource::<TransformState>()
        .initial_snapshots
        .iter()
        .map(|(_, snapshot)| snapshot.clone())
        .collect::<Vec<_>>();
    before.extend(
        world
            .resource::<ActiveTransformPreview>()
            .extra_originals
            .iter()
            .cloned(),
    );
    let label = if world.resource::<PushPullContext>().active_face.is_some() {
        "Push/Pull face"
    } else {
        transform_label(world.resource::<TransformState>().mode)
    };
    let after = preview.after;

    if before != after {
        world
            .resource_mut::<Messages<ApplyEntityChangesCommand>>()
            .write(ApplyEntityChangesCommand {
                label,
                before,
                after,
            });
    }

    // Store last distance for Tab-repeat (distance echo)
    if let Some(display_value) = preview.display_value {
        let mode = world.resource::<TransformState>().mode;
        let mut engine = world.resource_mut::<InferenceEngine>();
        engine.last_distance = Some(display_value);
        engine.last_mode = Some(mode);
    }

    // Capture push/pull info before cleanup
    let push_pull_face = world.resource::<PushPullContext>().active_face.clone();
    let push_pull_distance = preview.display_value;

    let was_push_pull = push_pull_face.is_some();

    restore_previews_and_clear_session(world, was_push_pull);

    // Finalize push/pull with authored boolean feature creation when needed.
    if let Some(pp) = &push_pull_face {
        let distance = push_pull_distance.unwrap_or(0.0);
        if let Some(parent_id) = pp.feature_parent {
            world
                .resource_mut::<CsgParentMap>()
                .parents
                .remove(&pp.element_id);

            if distance.abs() <= FEATURE_PUSH_PULL_EPSILON {
                if let Some(live_csg_id) = pp.live_csg {
                    teardown_live_csg(world, live_csg_id);
                }
            } else {
                let csg_snapshot = CsgSnapshot {
                    element_id: pp.live_csg.unwrap_or_else(|| {
                        world
                            .resource::<crate::plugins::identity::ElementIdAllocator>()
                            .next_id()
                    }),
                    csg_node: CsgNode {
                        operand_a: parent_id,
                        operand_b: pp.element_id,
                        op: if distance < 0.0 {
                            BooleanOp::Difference
                        } else {
                            BooleanOp::Union
                        },
                    },
                };
                world
                    .resource_mut::<Messages<CreateEntityCommand>>()
                    .write(CreateEntityCommand {
                        snapshot: csg_snapshot.into(),
                    });
                world.resource_mut::<FaceEditContext>().exit();
            }
        }
    }

    // After push/pull confirm, deselect the entity and stay in face edit mode
    deselect_all_after_push_pull(world, was_push_pull);
}

// A modifier may discover an external dependent or constrain a requested
// pose. In that case show the detailed candidate before accepting the edit.
fn same_placement_presentation(requested: &BoxedEntity, resolved: &BoxedEntity) -> bool {
    if requested == resolved {
        return true;
    }
    let close = |a: Vec3, b: Vec3| a.abs_diff_eq(b, 1e-4);
    if let (Some(a), Some(b)) = (group_snapshot(requested), group_snapshot(resolved)) {
        return close(a.frame.translation, b.frame.translation)
            && a.frame.rotation.angle_between(b.frame.rotation).abs() < 1e-4;
    }
    match (requested.preview_transform(), resolved.preview_transform()) {
        (Some(a), Some(b))
            if close(a.translation, b.translation)
                && close(a.scale, b.scale)
                && (a.rotation.abs_diff_eq(b.rotation, 1e-5)
                    || a.rotation.abs_diff_eq(-b.rotation, 1e-5)) =>
        {
            // Hosting reconciliation also updates the declared attachment and
            // can carry the previous derived AABB. Definition, parameters and
            // pose are the inputs that determine the occurrence geometry.
            use crate::plugins::modeling::occurrence::OccurrenceSnapshot;
            if let (Some(a), Some(b)) = (
                requested.0.as_any().downcast_ref::<OccurrenceSnapshot>(),
                resolved.0.as_any().downcast_ref::<OccurrenceSnapshot>(),
            ) {
                return a.identity.definition_id == b.identity.definition_id
                    && a.identity.definition_version == b.identity.definition_version
                    && a.identity.overrides.0 == b.identity.overrides.0;
            }
            match (requested.bounds(), resolved.bounds()) {
                (Some(a), Some(b)) => close(a.min, b.min) && close(a.max, b.max),
                (None, None) => true,
                _ => false,
            }
        }
        _ => false,
    }
}

pub(crate) fn resolve_presented_placement(world: &mut World) -> Result<(), String> {
    let Some(active) = world.get_resource::<ActiveTransformPreview>() else {
        return Ok(());
    };
    if active.placement_bounds.is_none() || active.plan.is_some() {
        return Ok(());
    }
    let Some((motion, revision)) = &active.last_motion else {
        return Ok(());
    };
    if *revision != world.resource::<History>().revision_token() {
        return Err("The model changed during placement".into());
    }
    let state = world.resource::<TransformState>();
    let mut preview = TransformPreview {
        after: rigid_after(
            state.initial_snapshots.iter().map(|(_, s)| s),
            *motion,
            state.pivot_override.expect("placement pivot"),
        ),
        display_value: active.display_value,
        draft: None,
    };
    let requested = preview.after.clone();
    finish_transform_draft(world, state, &mut preview);
    let by_id: HashMap<_, _> = requested.iter().map(|s| (s.element_id(), s)).collect();
    let adjustment = preview.after.iter().find(|s| {
        by_id
            .get(&s.element_id())
            .is_none_or(|before| !same_placement_presentation(before, s))
    });
    if adjustment.is_some() || requested.len() != preview.after.len() {
        if let Some(s) = adjustment {
            debug!(
                "Detailed placement feedback required for {} {}",
                s.type_name(),
                s.element_id().0
            );
        }
        world
            .resource_mut::<ActiveTransformPreview>()
            .placement_bounds = None;
        world.resource_mut::<ActiveTransformPreview>().last_motion = None;
        world.resource_mut::<TransformState>().confirm_on_release = false;
        return Err("Review the adjusted placement and press Enter to confirm".into());
    }
    publish_transform_candidate(world, &preview)
}

fn confirm_captured_transform(world: &mut World) {
    if let Err(error) = resolve_presented_placement(world) {
        invalidate_transform_candidate(world, &error);
        return;
    }
    let active = world.resource::<ActiveTransformPreview>().clone();
    let Some(ref plan) = active.plan else {
        return;
    };
    let mode = world.resource::<TransformState>().mode;
    // Presentation is transient. Preflight compares the captured authored base,
    // not the displayed pose. Queue before cancelling its registry interaction.
    let restored = restore_captured_presentation(world);
    let result = if let Err(error) = restored {
        Err(error)
    } else if !plan.can_commit() {
        Err(plan.context().findings.join("; "))
    } else if plan.before_snapshots() == plan.after_snapshots() {
        Ok(())
    } else if world.resource::<TransformState>().copy_mode {
        copies::commit(world, plan, &active)
    } else {
        queue_captured_plan(world, plan.plan_id()).map_err(|e| e.to_string())
    };
    if let Err(error) = &result {
        warn!("Transform confirmation refused: {error}");
        world.resource_mut::<StatusBarData>().hint = format!("Edit refused: {error}");
        world.resource_mut::<ActiveTransformPreview>().last_motion = None;
        return;
    }
    restore_previews_and_clear_session(world, false);
    crate::plugins::modeling::linked_model::finish_linked_placement_gesture(world, true);
    match result {
        Ok(()) => {
            if let Some(value) = active.display_value {
                let mut engine = world.resource_mut::<InferenceEngine>();
                engine.last_distance = Some(value);
                engine.last_mode = Some(mode);
            }
        }
        Err(error) => world.resource_mut::<StatusBarData>().hint = format!("Edit refused: {error}"),
    }
}

/// Shared modal-session teardown for confirm and cancel: restore live-geometry
/// previews (push/pull, and members previewed via `apply_to` such as conforming
/// foundations) from their initial snapshots so any follow-up command applies
/// from a clean base, restore rigid Transform previews, and clear all transform
/// session state.
fn restore_previews_and_clear_session(world: &mut World, was_push_pull: bool) {
    crate::plugins::modeling::boundary_edit::restore(world);
    if let Some(mut s) =
        world.get_resource_mut::<crate::plugins::modeling::boundary_edit::BoundarySession>()
    {
        s.0 = None;
    }

    if was_push_pull {
        let live_snapshot_application = world
            .resource::<ActiveTransformPreview>()
            .live_snapshot_application;
        let originals: Vec<_> = world
            .resource::<TransformState>()
            .initial_snapshots
            .iter()
            .filter(|(_, s)| {
                was_push_pull || live_snapshot_application || s.preview_transform().is_none()
            })
            .map(|(_, s)| s.clone())
            .collect();
        for snapshot in &originals {
            snapshot.apply_to(world);
        }
        let extra_originals = world
            .resource::<ActiveTransformPreview>()
            .extra_originals
            .clone();
        for snapshot in &extra_originals {
            snapshot.apply_to(world);
        }

        // Move/Rotate/Scale only modify the entity's Transform — restore it.
        restore_preview_transforms(world);
    } else {
        let _ = restore_captured_presentation(world);
    }
    copies::clear_originals(world);
    cleanup_preview_entities(world);
    world
        .resource_mut::<ActiveTransformPreview>()
        .snapshots
        .clear();
    world
        .resource_mut::<ActiveTransformPreview>()
        .live_snapshot_application = false;
    world
        .resource_mut::<ActiveTransformPreview>()
        .extra_originals
        .clear();
    let interaction = world
        .resource_mut::<ActiveTransformPreview>()
        .interaction
        .take();
    if let Some((id, _)) = interaction {
        world.resource_mut::<AuthoredEditPlanRegistry>().cancel(&id);
    }
    *world.resource_mut::<ActiveTransformPreview>() = ActiveTransformPreview::default();
    world.resource_mut::<TransformState>().clear();
    world.resource_mut::<PushPullContext>().active_face = None;
    world.resource_mut::<StatusBarData>().hint.clear();
}

/// After a push/pull confirm or cancel, deselect everything while staying in
/// face edit mode.
fn deselect_all_after_push_pull(world: &mut World, was_push_pull: bool) {
    if !was_push_pull {
        return;
    }
    let mut query = world.query_filtered::<Entity, With<Selected>>();
    let entities: Vec<Entity> = query.iter(world).collect();
    for entity in entities {
        world.entity_mut(entity).remove::<Selected>();
    }
}

fn cancel_transform(world: &mut World) {
    if !world.resource::<InputOwnership>().is_modal() {
        return;
    }

    // Pending state is cancelled in activate_pending_transform
    if world.resource::<TransformState>().mode == TransformMode::Idle {
        return;
    }

    let cancel = world
        .resource::<ButtonInput<KeyCode>>()
        .just_pressed(KeyCode::Escape);
    if !cancel {
        return;
    }

    let push_pull_face = world.resource::<PushPullContext>().active_face.clone();
    let was_push_pull = push_pull_face.is_some();

    // Tear down live CSG on cancel
    if let Some(pp) = &push_pull_face {
        if let Some(live_csg_id) = pp.live_csg {
            teardown_live_csg(world, live_csg_id);
        }
    }

    restore_previews_and_clear_session(world, was_push_pull);
    crate::plugins::modeling::linked_model::finish_linked_placement_gesture(world, false);

    // After push/pull cancel, deselect the entity and stay in face edit mode
    deselect_all_after_push_pull(world, was_push_pull);
}

/// Remove a live CSG node and restore its operands to visible, non-operand state.
fn teardown_live_csg(world: &mut World, csg_element_id: ElementId) {
    use crate::plugins::commands::find_entity_by_element_id;
    use crate::plugins::modeling::csg::CsgOperand;

    if let Some(csg_entity) = find_entity_by_element_id(world, csg_element_id) {
        if let Some(csg_node) = world.get::<CsgNode>(csg_entity).cloned() {
            for operand_id in [csg_node.operand_a, csg_node.operand_b] {
                if let Some(op_entity) = find_entity_by_element_id(world, operand_id) {
                    world.entity_mut(op_entity).remove::<CsgOperand>();
                    world.entity_mut(op_entity).insert(Visibility::Visible);
                }
            }
        }
        world.despawn(csg_entity);
    }
}

fn update_transform_status(world: &mut World) {
    if let Some(reason) = &world.resource::<ActiveTransformPreview>().refusal {
        let hint = format!("Edit refused: {reason} · Esc cancel");
        world.resource_mut::<StatusBarData>().hint = hint;
        return;
    }
    let display_value = world.resource::<ActiveTransformPreview>().display_value;
    let state = world.resource::<TransformState>();
    let inference = world.resource::<InferenceEngine>();
    let is_push_pull = world.resource::<PushPullContext>().active_face.is_some();
    let mode_label = match state.mode {
        TransformMode::Idle => return,
        TransformMode::Moving if is_push_pull => "Push/Pull",
        TransformMode::Moving if state.copy_mode => "Move copy",
        TransformMode::Rotating if state.copy_mode => "Rotate copy",
        TransformMode::Moving => "Move",
        TransformMode::Rotating => "Rotate",
        TransformMode::Scaling => "Scale",
    };

    let axis_label = axis_status_label(state.axis);
    let hint = match state.mode {
        TransformMode::Moving => display_value
            .map(|value| format!("{mode_label}{axis_label}: {value:.2}m"))
            .unwrap_or_else(|| format!("{mode_label}{axis_label}: cursor")),
        TransformMode::Rotating => display_value
            .map(|value| format!("{mode_label}{axis_label}: {value:.1}\u{b0}"))
            .unwrap_or_else(|| format!("{mode_label}{axis_label}: cursor")),
        TransformMode::Scaling => display_value
            .map(|value| format!("{mode_label}{axis_label}: {value:.2}\u{d7}"))
            .unwrap_or_else(|| format!("{mode_label}{axis_label}: cursor")),
        TransformMode::Idle => String::new(),
    };

    let extra_hint = match state.mode {
        TransformMode::Rotating => " · Alt/Option copy · Ctrl snap 15\u{b0} · X/Y/Z plane",
        TransformMode::Scaling => " · Shift uniform",
        TransformMode::Moving if !is_push_pull => {
            " · Alt/Option copy · X/Y/Z axis · Shift holds inference · type distance"
        }
        _ => "",
    };
    let confirm_hint = if state.confirm_on_release {
        "Release confirm"
    } else {
        "Enter confirm"
    };
    let mut parts = vec![format!("{hint}{extra_hint} · {confirm_hint} · Esc cancel")];
    if let Some(label) = inference.best_label() {
        parts.push(label.to_string());
    }
    if inference.last_mode == Some(state.mode) {
        if let Some(last_dist) = inference.last_distance {
            parts.push(format!("Tab: {last_dist:.2}m"));
        }
    }
    world.resource_mut::<StatusBarData>().hint = parts.join(" | ");
}

fn draw_transform_constraint(
    pivot_point: Res<PivotPoint>,
    transform_state: Res<TransformState>,
    active: Res<ActiveTransformPreview>,
    push_pull: Res<PushPullContext>,
    mut gizmos: Gizmos,
    #[cfg(feature = "perf-stats")] mut perf_stats: ResMut<PerfStats>,
) {
    if transform_state.is_idle() || transform_state.axis == AxisConstraint::None {
        return;
    }
    // During push/pull the constraint axis is the face normal — the user
    // already sees the face moving, so the big axis line is visual noise.
    if push_pull.active_face.is_some() {
        return;
    }

    let Some(center) = effective_pivot(&transform_state, &pivot_point) else {
        return;
    };
    let (direction, color) = constraint_visual(transform_state.axis);
    if matches!(
        transform_state.axis,
        AxisConstraint::X | AxisConstraint::Y | AxisConstraint::Z
    ) {
        if let (Some(origin), Some((TransformMotion::Move(delta), _))) =
            (transform_state.initial_cursor, &active.last_motion)
        {
            crate::plugins::inference::draw_dotted_trail(&mut gizmos, origin, *delta, color);
            #[cfg(feature = "perf-stats")]
            add_gizmo_line_count(&mut perf_stats, 16);
            return;
        }
    }
    gizmos.line(
        center - direction * AXIS_LINE_LENGTH_METRES,
        center + direction * AXIS_LINE_LENGTH_METRES,
        color,
    );
    #[cfg(feature = "perf-stats")]
    add_gizmo_line_count(&mut perf_stats, 1);
}

/// Rigid placement relative to the captured scene. Both the bounds and the
/// selected GPU mesh instances consume this pose until the edit is committed.
pub(crate) fn linked_placement_preview_pose(world: &World) -> Option<Transform> {
    let active = world.get_resource::<ActiveTransformPreview>()?;
    active.placement_bounds?;
    let Some((motion, _)) = &active.last_motion else {
        return Some(Transform::IDENTITY);
    };
    match *motion {
        TransformMotion::Move(delta) => Some(Transform::from_translation(delta)),
        TransformMotion::Rotate(rotation) => {
            let pivot = world.resource::<TransformState>().pivot_override?;
            Some(Transform::from_translation(pivot - rotation * pivot).with_rotation(rotation))
        }
        TransformMotion::Scale(_) => None,
    }
}

fn draw_transform_preview(world: &World, mut gizmos: Gizmos) {
    // During push/pull the real entity mesh is updated live — no gizmo
    // outline needed.
    if world.resource::<PushPullContext>().active_face.is_some() {
        return;
    }

    if let Some(pose) = linked_placement_preview_pose(world) {
        let bounds = world
            .resource::<ActiveTransformPreview>()
            .placement_bounds
            .unwrap();
        gizmos.cube(
            pose * Transform::from_translation(bounds.center()).with_scale(bounds.max - bounds.min),
            TRANSFORM_PREVIEW_COLOR,
        );
        return;
    }
    let mode = world.resource::<TransformState>().mode;
    let live_transform_preview = mode != TransformMode::Idle;

    for snapshot in &world.resource::<ActiveTransformPreview>().snapshots {
        if live_transform_preview && snapshot.preview_transform().is_some() {
            continue;
        }
        snapshot.draw_preview(&mut gizmos, TRANSFORM_PREVIEW_COLOR);
    }
}

fn sync_feature_push_pull_preview(world: &mut World, pp: &PushPullFace, distance: f32) {
    let Some(parent_id) = pp.feature_parent else {
        return;
    };

    if distance.abs() <= FEATURE_PUSH_PULL_EPSILON {
        if let Some(live_csg_id) = pp.live_csg {
            teardown_live_csg(world, live_csg_id);
            if let Some(active_face) = world.resource_mut::<PushPullContext>().active_face.as_mut()
            {
                active_face.live_csg = None;
            }
        }
        return;
    }

    let op = if distance < 0.0 {
        BooleanOp::Difference
    } else {
        BooleanOp::Union
    };

    let live_csg_id = if let Some(existing_id) = pp.live_csg {
        existing_id
    } else {
        let new_id = world
            .resource::<crate::plugins::identity::ElementIdAllocator>()
            .next_id();
        if let Some(active_face) = world.resource_mut::<PushPullContext>().active_face.as_mut() {
            active_face.live_csg = Some(new_id);
        }
        new_id
    };

    CsgSnapshot {
        element_id: live_csg_id,
        csg_node: CsgNode {
            operand_a: parent_id,
            operand_b: pp.element_id,
            op,
        },
    }
    .apply_to(world);
}

fn compute_preview(world: &World) -> Option<TransformPreview> {
    let state = world.resource::<TransformState>().clone();
    if state.is_idle() {
        return None;
    }

    let center = effective_pivot(&state, world.resource::<PivotPoint>())?;
    let numeric_value = state
        .numeric_buffer
        .as_deref()
        .and_then(|buffer| buffer.parse::<f32>().ok());

    let mut preview = match state.mode {
        TransformMode::Moving => {
            let push_pull = world.resource::<PushPullContext>().active_face.clone();
            if let Some(pp) = &push_pull {
                let distance = push_pull_distance(world, &state, pp, numeric_value)?;
                let delta = pp.normal * distance;
                // Push/pull mode: project delta onto face normal for signed distance
                Some(TransformPreview {
                    draft: None,
                    after: state
                        .initial_snapshots
                        .iter()
                        .map(|(_, snapshot)| {
                            feature_push_pull_snapshot(snapshot, pp, distance).unwrap_or_else(
                                || {
                                    snapshot
                                        .push_pull(pp.face_id, distance)
                                        .unwrap_or_else(|| snapshot.translate_by(delta))
                                },
                            )
                        })
                        .collect(),
                    display_value: numeric_value.or(Some(distance)),
                })
            } else {
                let delta = move_delta(world, &state, numeric_value)?;
                Some(TransformPreview {
                    draft: None,
                    after: rigid_after(
                        state.initial_snapshots.iter().map(|(_, s)| s),
                        TransformMotion::Move(delta),
                        center,
                    ),
                    display_value: numeric_value.or_else(|| Some(delta.length())),
                })
            }
        }
        TransformMode::Rotating => {
            let delta_radians = rotation_delta(world, &state, center, numeric_value)?;
            let rotation = rotation_quat(state.axis, delta_radians);
            Some(TransformPreview {
                draft: None,
                after: rigid_after(
                    state.initial_snapshots.iter().map(|(_, s)| s),
                    TransformMotion::Rotate(rotation),
                    center,
                ),
                display_value: Some(delta_radians.to_degrees()),
            })
        }
        TransformMode::Scaling => {
            let factor = scale_factor(world, &state, center, numeric_value)?;
            let display_value =
                numeric_value.or_else(|| Some(display_scale_value(state.axis, factor)));
            Some(TransformPreview {
                draft: None,
                after: state
                    .initial_snapshots
                    .iter()
                    .map(|(_, snapshot)| scale_preview_snapshot(snapshot, factor, center))
                    .collect(),
                display_value,
            })
        }
        TransformMode::Idle => return None,
    }?;
    finish_transform_draft(world, &state, &mut preview);
    Some(preview)
}

pub(crate) fn rigid_after<'a>(
    originals: impl Iterator<Item = &'a BoxedEntity> + Clone,
    motion: TransformMotion,
    pivot: Vec3,
) -> Vec<BoxedEntity> {
    let ids: HashSet<_> = originals.clone().map(BoxedEntity::element_id).collect();
    let mut after: Vec<_> = originals
        .clone()
        .map(|s| match motion {
            TransformMotion::Move(delta)
                if s.transform_parent().is_some_and(|p| ids.contains(&p)) =>
            {
                s.translate_with_parent(delta)
            }
            TransformMotion::Move(delta) => translate_preview_snapshot(s, delta),
            TransformMotion::Rotate(rotation) => rotate_preview_snapshot(s, rotation, pivot),
            TransformMotion::Scale(_) => unreachable!("rigid placement"),
        })
        .collect();
    if matches!(motion, TransformMotion::Rotate(_)) {
        let parents: HashMap<_, _> = after
            .iter()
            .enumerate()
            .map(|(i, s)| (s.element_id(), i))
            .collect();
        for (i, original) in originals.enumerate() {
            if let Some(parent) = original.transform_parent().and_then(|id| parents.get(&id)) {
                if let Some(child) = original
                    .0
                    .with_transformed_parent(after[*parent].0.as_ref())
                {
                    after[i] = child;
                }
            }
        }
    }
    after
}

fn finish_transform_draft(world: &World, state: &TransformState, preview: &mut TransformPreview) {
    let draft = prepare_transform_edit(
        world,
        state,
        state
            .initial_snapshots
            .iter()
            .map(|(_, snapshot)| snapshot.clone())
            .collect(),
        std::mem::take(&mut preview.after),
    );
    preview.after = draft.after.clone();
    preview.draft = Some(draft);
}

#[cfg(test)]
fn apply_transform_preview_modifiers(
    world: &World,
    state: &TransformState,
    after: &mut Vec<BoxedEntity>,
) {
    let draft = prepare_transform_edit(
        world,
        state,
        state
            .initial_snapshots
            .iter()
            .map(|(_, snapshot)| snapshot.clone())
            .collect(),
        std::mem::take(after),
    );
    *after = draft.after;
}

/// Shared pure planning stage for the viewport, Model API and linked placement.
/// The interaction layer chooses presentation only; callbacks see the original
/// complete TransformState through the compatibility adapter.
pub fn prepare_transform_edit(
    world: &World,
    state: &TransformState,
    before: Vec<BoxedEntity>,
    after: Vec<BoxedEntity>,
) -> EditPlanDraft {
    let mut draft = EditPlanDraft {
        source_artifacts: Vec::new(),
        context: PlanContext {
            planner_id: "core.transform".into(),
            planner_version: 1,
            request_kind: "transform".into(),
            mutation_scope: "selection_and_dependents".into(),
            intent: transform_label(state.mode).into(),
            ..Default::default()
        },
        before,
        after,
        semantic_intents: crate::semantics::SemanticPlan::none(),
    };
    let legacy = world
        .get_resource::<TransformPreviewModifiers>()
        .map(|registry| registry.modifiers.as_slice())
        .unwrap_or_default();
    apply_edit_modifiers(
        world,
        &EditModifierRequest::new("transform", state),
        &mut draft,
        legacy,
    );
    draft
}

/// Apply the registered semantic transform modifiers to a command/API edit
/// plan and expand its `before` side with any dependent snapshots introduced
/// by those modifiers.
///
/// Viewport preview/commit already uses the same modifier registry. Command
/// surfaces must call this helper before emitting `ApplyEntityChangesCommand`
/// so hosting, placement, dependency, and reseating invariants cannot diverge
/// between interactive and agent-authored edits.
pub fn apply_transform_plan_modifiers(
    world: &World,
    mode: TransformMode,
    before: &mut Vec<BoxedEntity>,
    after: &mut Vec<BoxedEntity>,
) {
    let initial_snapshots = before
        .iter()
        .filter_map(|snapshot| {
            find_entity_by_element_id_readonly(world, snapshot.element_id())
                .map(|entity| (entity, snapshot.clone()))
        })
        .collect();
    let state = TransformState {
        mode,
        initial_snapshots,
        ..Default::default()
    };
    let draft =
        prepare_transform_edit(world, &state, std::mem::take(before), std::mem::take(after));
    *before = draft.before;
    *after = draft.after;
}

fn group_snapshot(snapshot: &BoxedEntity) -> Option<&GroupSnapshot> {
    snapshot.0.as_any().downcast_ref::<GroupSnapshot>()
}

/// Rigid move of one snapshot. Aggregates (groups) move their own authoring
/// frame through the same `AuthoredEntity::translate_by` every other snapshot
/// uses, so preview and committed edits share one plan.
fn translate_preview_snapshot(snapshot: &BoxedEntity, delta: Vec3) -> BoxedEntity {
    snapshot.translate_by(delta)
}

/// Rigid rotation of one snapshot about `pivot`, via `AuthoredEntity::rotate_by`.
fn rotate_preview_snapshot(snapshot: &BoxedEntity, rotation: Quat, pivot: Vec3) -> BoxedEntity {
    // Rotate geometry in place AND orbit center around the pivot.
    let rotated = snapshot.rotate_by(rotation);
    let offset = snapshot.center() - pivot;
    let orbited_offset = rotation * offset;
    let translation = (pivot + orbited_offset) - rotated.center();
    rotated.translate_by(translation)
}

fn scale_preview_snapshot(snapshot: &BoxedEntity, factor: Vec3, center: Vec3) -> BoxedEntity {
    if group_snapshot(snapshot).is_some() {
        // Assembly scale repositions members but leaves group authoring frames'
        // orientation/origin unchanged, matching the MCP transform contract.
        snapshot.clone()
    } else {
        snapshot.scale_by(factor, center)
    }
}

fn feature_push_pull_snapshot(
    snapshot: &BoxedEntity,
    pp: &PushPullFace,
    distance: f32,
) -> Option<BoxedEntity> {
    let _ = pp.feature_parent?;
    let anchor_origin = pp.feature_anchor_origin?;
    if distance.abs() <= FEATURE_PUSH_PULL_EPSILON {
        return Some(snapshot.clone());
    }
    let profile = snapshot
        .0
        .as_any()
        .downcast_ref::<PrimitiveSnapshot<ProfileExtrusion>>()?;
    let height = distance.abs().max(0.005);

    Some(
        PrimitiveSnapshot {
            element_id: profile.element_id,
            primitive: ProfileExtrusion {
                centre: anchor_origin + pp.normal * (distance * 0.5),
                profile: profile.primitive.profile.clone(),
                height,
            },
            rotation: profile.rotation,
            layer: profile.layer.clone(),
            material_assignment: profile.material_assignment.clone(),
            opening_context: profile.opening_context,
            subobject_display_overrides: profile.subobject_display_overrides.clone(),
        }
        .into(),
    )
}

fn move_delta(world: &World, state: &TransformState, numeric_value: Option<f32>) -> Option<Vec3> {
    let initial_cursor = state.initial_cursor?;
    // Explicit axis distances are complete input, even when the pointer is over
    // chrome or that axis points into the view. Never require a ground hit first.
    if let Some(value) = numeric_value {
        if matches!(
            state.axis,
            AxisConstraint::X | AxisConstraint::Y | AxisConstraint::Z | AxisConstraint::Custom(_)
        ) {
            return Some(numeric_move_delta(state.axis, Vec3::ZERO, value));
        }
    }
    let target = world
        .get_resource::<SnapResult>()
        .and_then(|snap| snap.target);
    let current_cursor = target
        .or_else(|| move_cursor_on_drag_plane(world, initial_cursor, state.axis))
        .or_else(|| current_transform_cursor(world))?;
    let delta = current_cursor - initial_cursor;
    // A free gesture can snap in three dimensions. Preserve the historical
    // horizontal fallback only for a cursor with no inferred target.
    // In an elevation the ground is edge-on and the drag plane is the view
    // plane itself; that plane is already the constraint, so keep its vertical.
    let on_view_plane = state.axis == AxisConstraint::None
        && current_move_drag_plane_normal(world, state.axis)
            .is_some_and(|normal| normal != drafting_move_plane_normal(world));
    let constrained_delta = if state.axis == AxisConstraint::None && on_view_plane {
        delta
    } else if state.axis == AxisConstraint::None && active_drafting_frame(world).is_some() {
        // On a drawing a free move slides along the sheet. A snap to a point
        // above or below it (a roof ridge, a foundation corner) supplies only
        // its position on the drawing, never a lift off the floor.
        let normal = drafting_move_plane_normal(world);
        delta - normal * delta.dot(normal)
    } else if state.axis == AxisConstraint::None && target.is_some() {
        delta
    } else {
        apply_move_constraint(delta, state.axis)
    };
    Some(numeric_value.map_or(constrained_delta, |value| {
        numeric_move_delta(state.axis, constrained_delta, value)
    }))
}

/// A bounded camera-ray/plane projection, shared by all move grips and the
/// semantic preview. In an elevation the ground is edge-on, so use the view
/// plane through the grab point. Axis drags use a plane containing that axis.
fn move_drag_plane_normal(preferred: Vec3, view_forward: Vec3, axis: AxisConstraint) -> Vec3 {
    let axis_direction = match axis {
        AxisConstraint::X => Some(Vec3::X),
        AxisConstraint::Y => Some(Vec3::Y),
        AxisConstraint::Z => Some(Vec3::Z),
        AxisConstraint::Custom(direction) => direction.try_normalize(),
        _ => None,
    };
    if let Some(direction) = axis_direction {
        return (view_forward - direction * view_forward.dot(direction))
            .try_normalize()
            .unwrap_or(view_forward);
    }
    let preferred = match axis {
        AxisConstraint::PlaneXY => Vec3::Z,
        AxisConstraint::PlaneXZ => Vec3::Y,
        AxisConstraint::PlaneYZ => Vec3::X,
        _ => preferred,
    };
    if preferred.dot(view_forward).abs() >= 0.1 {
        preferred
    } else {
        view_forward
    }
}

/// Normal of the plane a Move drag resolves against for the current camera.
fn current_move_drag_plane_normal(world: &World, axis: AxisConstraint) -> Option<Vec3> {
    let mut camera_query = world.try_query_filtered::<&GlobalTransform, With<OrbitCamera>>()?;
    let camera_transform = camera_query.iter(world).next()?;
    Some(move_drag_plane_normal(
        drafting_move_plane_normal(world),
        *camera_transform.forward(),
        axis,
    ))
}

/// Cursor on the manipulator drag plane through `anchor`, with no ground hit
/// required. Shared by transform Move grips and authored handles so an
/// elevation view (ground edge-on) can still start and drive a drag.
pub(crate) fn manipulator_cursor_on_drag_plane(
    world: &World,
    anchor: Vec3,
    axis: AxisConstraint,
) -> Option<Vec3> {
    let normal = current_move_drag_plane_normal(world, axis)?;
    cursor_on_parallel_plane(world, anchor, normal)
}

fn move_cursor_on_drag_plane(world: &World, anchor: Vec3, axis: AxisConstraint) -> Option<Vec3> {
    let normal = current_move_drag_plane_normal(world, axis)?;
    // Preserve grid snapping for a free drag already on its drawing plane.
    let preferred = drafting_move_plane_normal(world);
    let plane_origin = active_drafting_plane(world).map_or(Vec3::ZERO, |plane| plane.origin);
    if axis == AxisConstraint::None
        && normal == preferred
        && (anchor - plane_origin).dot(preferred).abs() <= 0.05
    {
        if let Some(cursor) = current_transform_cursor(world) {
            return Some(cursor);
        }
    }
    cursor_on_parallel_plane(world, anchor, normal)
}

/// Normal of the surface an unconstrained Moving drag resolves against.
///
/// The world ground plane outside Drafting; the plane the user is drawing on
/// inside it. There is no second plane authority: this is the same
/// [`DrawingPlane`](crate::plugins::cursor::DrawingPlane) the cursor, the
/// snapping stack, and 2D authoring already project against.
pub(crate) fn drafting_move_plane_normal(world: &World) -> Vec3 {
    active_drafting_frame(world).map_or(Vec3::Y, |frame| authoring_drag_plane_normal(&frame))
}

/// The rotation axis an unconstrained Rotating drag should use inside Drafting.
///
/// `-normal` points out of the sheet toward the viewer, so a screen-space
/// rotation gesture reads the same way on any Draft plane and reduces to the
/// existing `+Y` default for a plan Draft. Returning an
/// [`AxisConstraint::Custom`] keeps every downstream path — angle measurement,
/// quaternion construction, protractor drawing — on the code it already uses.
pub(crate) fn drafting_rotation_axis(
    world: &World,
    mode: TransformMode,
    requested: AxisConstraint,
) -> AxisConstraint {
    if mode != TransformMode::Rotating || requested != AxisConstraint::None {
        return requested;
    }
    match active_drafting_frame(world) {
        Some(frame) => AxisConstraint::Custom(authoring_rotation_axis(&frame)),
        None => requested,
    }
}

/// World point where the cursor ray crosses the plane through `anchor` with
/// `normal`. Lets a Moving drag track the cursor at the grab depth so handles on
/// objects sitting off the drawing surface don't teleport the object to where
/// their screen ray would hit that surface.
fn cursor_on_parallel_plane(world: &World, anchor: Vec3, normal: Vec3) -> Option<Vec3> {
    let mut window_query = world.try_query_filtered::<&Window, With<PrimaryWindow>>()?;
    let window = window_query.single(world).ok()?;
    let mut camera_query =
        world.try_query_filtered::<(&Camera, &GlobalTransform), With<OrbitCamera>>()?;
    let (camera, camera_transform) = camera_query
        .iter(world)
        .find(|(camera, _)| camera.is_active)
        .or_else(|| camera_query.iter(world).next())?;
    let viewport_cursor = cursor_window_position(window)?;
    let ray = camera
        .viewport_to_world(camera_transform, viewport_cursor)
        .ok()?;
    scene_ray::project_ray_to_plane(ray, anchor, normal)
}

fn push_pull_distance(
    world: &World,
    state: &TransformState,
    pp: &PushPullFace,
    numeric_value: Option<f32>,
) -> Option<f32> {
    if let Some(value) = numeric_value {
        return Some(value);
    }

    // Geometric inference sets the moving face's plane, irrespective of where
    // the cursor grabbed it or which side of its screen projection the target is.
    // The drag-plane origin is the current face centroid frozen at gesture start.
    let snap = world.resource::<SnapResult>();
    if !matches!(
        snap.kind,
        crate::plugins::snap::SnapKind::None | crate::plugins::snap::SnapKind::Grid
    ) {
        if let Some(target) = snap.position.filter(|point| point.is_finite()) {
            // Authored feature planes avoid accumulated precision loss from
            // averaging a tessellated cap, and make support-plane snaps exactly flush.
            if let Some(feature) = state
                .initial_snapshots
                .iter()
                .find_map(|(entity, snapshot)| {
                    (*entity == pp.entity && !world.get_resource::<crate::plugins::modeling::boundary_edit::BoundarySession>().is_some_and(|s|s.0.is_some()))
                        .then(|| {
                            snapshot.0.as_any().downcast_ref::<
                    crate::plugins::modeling::profile_feature::FaceProfileFeatureSnapshot,
                >()
                        })
                        .flatten()
                })
            {
                let depth = (target - feature.feature.anchor_origin).dot(pp.normal);
                // Recovered planar boundaries can differ slightly from their
                // authored support plane. Use the same coplanarity tolerance
                // as PlanarBody; explicit numeric entry remains exact above.
                let depth = if depth.abs()
                    <= crate::plugins::modeling::planar_body::PLANAR_SURFACE_DISTANCE_TOLERANCE
                {
                    0.0
                } else {
                    depth
                };
                return Some(depth - feature.feature.depth);
            }
            return Some((target - pp.drag_plane.origin).dot(pp.normal));
        }
    }
    let initial_cursor = state.initial_cursor?;
    let current_cursor = current_transform_cursor(world)?;
    let world_distance = (current_cursor - initial_cursor).dot(pp.normal);

    let screen_sign = pp.screen_normal.and_then(|screen_normal| {
        let current_cursor_screen = current_viewport_cursor(world)?;
        let initial_cursor_screen = pp.initial_cursor_screen?;
        let screen_delta = current_cursor_screen - initial_cursor_screen;
        (screen_delta.length_squared() > 1e-6)
            .then_some(screen_delta.dot(screen_normal).signum())
            .filter(|sign| *sign != 0.0)
    });

    Some(world_distance.abs() * screen_sign.unwrap_or_else(|| world_distance.signum()))
}

fn rotation_delta(
    world: &World,
    state: &TransformState,
    center: Vec3,
    numeric_value: Option<f32>,
) -> Option<f32> {
    if let Some(value) = numeric_value {
        return Some(value.to_radians());
    }

    let initial_cursor = state.initial_cursor?;
    let current_cursor = rotation_cursor_on_plane(world, center, state.axis)
        .or_else(|| current_transform_cursor(world))?;

    // Project cursor offsets onto the rotation plane determined by axis constraint.
    // Default (None/Y) = rotate around Y axis in XZ plane.
    // X = rotate around X axis in YZ plane.
    // Z = rotate around Z axis in XY plane.
    let (start_2d, current_2d) =
        rotation_plane_project(initial_cursor - center, current_cursor - center, state.axis);

    let start_vector = normalized_vector_or_default(start_2d);
    let current_vector = normalized_vector_or_default(current_2d);

    let mut delta_radians =
        current_vector.y.atan2(current_vector.x) - start_vector.y.atan2(start_vector.x);
    delta_radians = normalize_angle(delta_radians);

    let keys = world.resource::<ButtonInput<KeyCode>>();
    let snap_rotate = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
    if snap_rotate {
        delta_radians = snap_angle(delta_radians, ROTATION_SNAP_INCREMENT_RADIANS);
    }

    Some(delta_radians)
}

/// Builds the rotation quaternion for the given axis constraint and angle.
pub(crate) fn rotation_quat(axis: AxisConstraint, delta_radians: f32) -> Quat {
    match axis {
        AxisConstraint::X | AxisConstraint::PlaneYZ => Quat::from_rotation_x(delta_radians),
        AxisConstraint::Z | AxisConstraint::PlaneXY => Quat::from_rotation_z(delta_radians),
        AxisConstraint::Custom(dir) => Quat::from_axis_angle(dir, delta_radians),
        _ => Quat::from_rotation_y(delta_radians),
    }
}

/// Projects 3D offsets onto a 2D plane for angle computation.
/// Returns (start_2d, current_2d) in the chosen rotation plane.
/// The projection axes are chosen so that positive atan2 delta matches the
/// right-hand-rule quaternion rotation direction for each axis.
fn rotation_plane_project(
    start_offset: Vec3,
    current_offset: Vec3,
    axis: AxisConstraint,
) -> (Vec2, Vec2) {
    match axis {
        // Rotate around X axis → project onto YZ plane.
        // Quat::from_rotation_x(+) sends +Y → +Z, so use (y, z) for atan2(z, y).
        AxisConstraint::X | AxisConstraint::PlaneYZ => (
            Vec2::new(start_offset.y, start_offset.z),
            Vec2::new(current_offset.y, current_offset.z),
        ),
        // Rotate around Z axis → project onto XY plane.
        // Quat::from_rotation_z(+) sends +X → +Y, so use (x, y) for atan2(y, x).
        AxisConstraint::Z | AxisConstraint::PlaneXY => (
            Vec2::new(start_offset.x, start_offset.y),
            Vec2::new(current_offset.x, current_offset.y),
        ),
        // Default: rotate around Y axis → project onto XZ plane.
        // Quat::from_rotation_y(+) sends +X → -Z, so use (x, -z) for atan2(-z, x).
        AxisConstraint::Custom(dir) => {
            // Build a tangent frame around the custom axis
            let up = if dir.y.abs() > 0.9 { Vec3::X } else { Vec3::Y };
            let tangent = dir.cross(up).normalize();
            let bitangent = tangent.cross(dir).normalize();
            (
                Vec2::new(start_offset.dot(tangent), start_offset.dot(bitangent)),
                Vec2::new(current_offset.dot(tangent), current_offset.dot(bitangent)),
            )
        }
        AxisConstraint::None | AxisConstraint::Y | AxisConstraint::PlaneXZ => (
            Vec2::new(start_offset.x, -start_offset.z),
            Vec2::new(current_offset.x, -current_offset.z),
        ),
    }
}

fn scale_factor(
    world: &World,
    state: &TransformState,
    center: Vec3,
    numeric_value: Option<f32>,
) -> Option<Vec3> {
    let keys = world.resource::<ButtonInput<KeyCode>>();
    let shift_held = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    // Shift overrides axis constraint to produce uniform scaling
    let effective_axis = if shift_held {
        AxisConstraint::None
    } else {
        state.axis
    };

    if let Some(value) = numeric_value {
        return Some(numeric_scale_factor(effective_axis, value));
    }

    let initial_cursor = state.initial_cursor?;
    let current_cursor = current_transform_cursor(world)?;
    let initial_offset = initial_cursor - center;
    let current_offset = current_cursor - center;

    Some(cursor_scale_factor(
        effective_axis,
        initial_offset,
        current_offset,
    ))
}

fn current_transform_cursor(world: &World) -> Option<Vec3> {
    if world.resource::<PushPullContext>().active_face.is_some() {
        let cursor_world_pos = world.resource::<CursorWorldPos>();
        if let Some(position) = cursor_world_pos.snapped.or(cursor_world_pos.raw) {
            return Some(position);
        }
    } else {
        let snap_result = world.resource::<SnapResult>();
        if let Some(position) = snap_result.position.or(snap_result.raw_position) {
            return Some(position);
        }
    }

    world
        .resource::<CursorWorldPos>()
        .snapped
        .or(world.resource::<CursorWorldPos>().raw)
}

fn current_viewport_cursor(world: &World) -> Option<Vec2> {
    let mut window_query = world.try_query_filtered::<&Window, With<PrimaryWindow>>()?;
    let window = window_query.single(world).ok()?;
    // The cursor is reported in window space and no longer needs the camera to
    // convert it, but callers still treat "no orbit camera" as "no usable
    // cursor", so keep that guard rather than widening the contract.
    let mut camera_query = world.try_query_filtered::<&Camera, With<OrbitCamera>>()?;
    camera_query
        .iter(world)
        .find(|camera| camera.is_active)
        .or_else(|| camera_query.iter(world).next())?;
    cursor_window_position(window)
}

fn rotation_cursor_on_plane(world: &World, center: Vec3, axis: AxisConstraint) -> Option<Vec3> {
    let mut window_query = world.try_query_filtered::<&Window, With<PrimaryWindow>>()?;
    let window = window_query.single(world).ok()?;
    let mut camera_query =
        world.try_query_filtered::<(&Camera, &GlobalTransform), With<OrbitCamera>>()?;
    let (camera, camera_transform) = camera_query
        .iter(world)
        .find(|(camera, _)| camera.is_active)
        .or_else(|| camera_query.iter(world).next())?;
    let viewport_cursor = cursor_window_position(window)?;
    let ray = camera
        .viewport_to_world(camera_transform, viewport_cursor)
        .ok()?;
    rotation_cursor_on_plane_from_ray(ray, center, axis)
}

fn rotation_cursor_on_plane_from_queries(
    window_query: &Query<&Window, With<PrimaryWindow>>,
    camera_query: &Query<(&Camera, &GlobalTransform), With<Camera>>,
    center: Vec3,
    axis: AxisConstraint,
) -> Option<Vec3> {
    let window = window_query.single().ok()?;
    let (camera, camera_transform) = camera_query
        .iter()
        .find(|(camera, _)| camera.is_active)
        .or_else(|| camera_query.iter().next())?;
    let viewport_cursor = cursor_window_position(window)?;
    let ray = camera
        .viewport_to_world(camera_transform, viewport_cursor)
        .ok()?;
    rotation_cursor_on_plane_from_ray(ray, center, axis)
}

fn rotation_cursor_on_plane_from_ray(
    ray: Ray3d,
    center: Vec3,
    axis: AxisConstraint,
) -> Option<Vec3> {
    scene_ray::project_ray_to_plane(ray, center, rotation_plane_normal(axis))
}

fn rotation_plane_normal(axis: AxisConstraint) -> Vec3 {
    match axis {
        AxisConstraint::X | AxisConstraint::PlaneYZ => Vec3::X,
        AxisConstraint::Z | AxisConstraint::PlaneXY => Vec3::Z,
        AxisConstraint::Custom(dir) => dir.normalize_or_zero(),
        AxisConstraint::None | AxisConstraint::Y | AxisConstraint::PlaneXZ => Vec3::Y,
    }
}

fn restore_preview_transforms(world: &mut World) {
    let original_transforms = world
        .resource::<TransformState>()
        .initial_snapshots
        .iter()
        .filter_map(|(entity, snapshot)| {
            snapshot
                .preview_transform()
                .map(|transform| (*entity, transform))
        })
        .collect::<Vec<_>>();

    for (entity, transform) in original_transforms {
        if let Ok(mut entity_mut) = world.get_entity_mut(entity) {
            entity_mut.insert(transform);
        }
    }
}

#[cfg(test)]
fn sync_preview_entities(world: &mut World, snapshots: &[BoxedEntity]) {
    let existing = {
        let mut state = world.resource_mut::<TransformState>();
        std::mem::take(&mut state.preview_entities)
    };
    let mut existing_by_id: HashMap<ElementId, Entity> = existing.into_iter().collect();
    let mut updated = Vec::new();

    for snapshot in snapshots {
        let element_id = snapshot.element_id();
        let preview_entity =
            snapshot.sync_preview_entity(world, existing_by_id.remove(&element_id));
        if let Some(preview_entity) = preview_entity {
            updated.push((element_id, preview_entity));
        }
    }

    for (element_id, preview_entity) in existing_by_id {
        if let Some(snapshot) = snapshots
            .iter()
            .find(|snapshot| snapshot.element_id() == element_id)
        {
            snapshot.cleanup_preview_entity(world, preview_entity);
        } else {
            let _ = world.despawn(preview_entity);
        }
    }

    world.resource_mut::<TransformState>().preview_entities = updated;
}

fn cleanup_preview_entities(world: &mut World) {
    let preview_entities = {
        let mut state = world.resource_mut::<TransformState>();
        std::mem::take(&mut state.preview_entities)
    };

    if preview_entities.is_empty() {
        return;
    }
    let snapshots_by_id = world
        .resource::<TransformState>()
        .initial_snapshots
        .iter()
        .map(|(_, snapshot)| (snapshot.element_id(), snapshot.clone()))
        .collect::<HashMap<_, _>>();

    for (element_id, preview_entity) in preview_entities {
        if let Some(snapshot) = snapshots_by_id.get(&element_id) {
            snapshot.cleanup_preview_entity(world, preview_entity);
        } else {
            let _ = world.despawn(preview_entity);
        }
    }
}

fn collect_selected_snapshots(world: &mut World) -> Vec<(Entity, BoxedEntity)> {
    let selected_entities = {
        let mut query = world.query_filtered::<Entity, With<Selected>>();
        query.iter(world).collect::<Vec<_>>()
    };

    if selected_entities.is_empty() {
        return Vec::new();
    }
    let index = crate::plugins::modeling::group::element_entity_index(world);
    let registry = world.resource::<CapabilityRegistry>();
    let selected_set: HashSet<_> = selected_entities.iter().copied().collect();
    let mut pending: Vec<_> = selected_entities
        .into_iter()
        .rev()
        .map(|e| (e, false))
        .collect();
    let mut visited = HashSet::new();
    let mut snapshots = Vec::new();
    while let Some((entity, member)) = pending.pop() {
        if visited.contains(&entity) {
            continue;
        }
        let entity_ref = world.entity(entity);
        let Some(snapshot) = registry.capture_edit_snapshot(&entity_ref, world) else {
            continue;
        };
        if let Some(group) = entity_ref.get::<GroupMembers>() {
            pending.extend(
                group
                    .member_ids
                    .iter()
                    .rev()
                    .filter_map(|id| index.get(id).map(|e| (*e, true))),
            );
        } else if !member
            && snapshot
                .transform_parent()
                .and_then(|id| index.get(&id))
                .is_some_and(|parent| selected_set.contains(parent))
        {
            continue;
        }
        visited.insert(entity);
        snapshots.push((
            entity,
            crate::plugins::modeling::snapshots::share_mesh_snapshot(snapshot),
        ));
    }
    snapshots
}

fn selection_center(initial_snapshots: &[(Entity, BoxedEntity)]) -> Option<Vec3> {
    let centers = initial_snapshots
        .iter()
        .filter_map(|(_, snapshot)| {
            group_snapshot(snapshot)
                .is_none()
                .then_some(snapshot.center())
        })
        .collect::<Vec<_>>();
    if centers.is_empty() {
        return None;
    }

    Some(
        centers
            .iter()
            .copied()
            .fold(Vec3::ZERO, |sum, center| sum + center)
            / centers.len() as f32,
    )
}

fn effective_pivot(state: &TransformState, pivot_point: &PivotPoint) -> Option<Vec3> {
    state
        .pivot_override
        .or(pivot_point.position)
        .or_else(|| selection_center(&state.initial_snapshots))
}

fn transform_label(mode: TransformMode) -> &'static str {
    match mode {
        TransformMode::Idle => "Transform",
        TransformMode::Moving => "Move selection",
        TransformMode::Rotating => "Rotate selection",
        TransformMode::Scaling => "Scale selection",
    }
}

fn axis_for_key(key: KeyCode, plane: bool) -> Option<AxisConstraint> {
    match (key, plane) {
        (KeyCode::KeyX, false) => Some(AxisConstraint::X),
        (KeyCode::KeyY, false) => Some(AxisConstraint::Y),
        (KeyCode::KeyZ, false) => Some(AxisConstraint::Z),
        (KeyCode::KeyX, true) => Some(AxisConstraint::PlaneYZ),
        (KeyCode::KeyY, true) => Some(AxisConstraint::PlaneXZ),
        (KeyCode::KeyZ, true) => Some(AxisConstraint::PlaneXY),
        _ => None,
    }
}

fn held_move_axis(keys: &ButtonInput<KeyCode>) -> Option<(KeyCode, AxisConstraint)> {
    let mut held = [KeyCode::KeyX, KeyCode::KeyY, KeyCode::KeyZ]
        .into_iter()
        .filter(|key| keys.pressed(*key));
    let key = held.next()?;
    if held.next().is_some() {
        return None;
    }
    let shift = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    Some((key, axis_for_key(key, shift)?))
}

fn toggle_axis(current: AxisConstraint, axis: AxisConstraint) -> AxisConstraint {
    if current == axis {
        AxisConstraint::None
    } else {
        axis
    }
}

fn push_numeric_char(buffer: &mut Option<String>, character: char) {
    buffer.get_or_insert_with(String::new).push(character);
}

fn push_minus(buffer: &mut Option<String>) {
    let value = buffer.get_or_insert_with(String::new);
    if value.starts_with('-') {
        value.remove(0);
    } else {
        value.insert(0, '-');
    }
}

fn pop_numeric_char(buffer: &mut Option<String>) {
    let Some(value) = buffer.as_mut() else {
        return;
    };
    value.pop();
    if value.is_empty() || value == "-" {
        *buffer = None;
    }
}

fn axis_status_label(axis: AxisConstraint) -> &'static str {
    match axis {
        AxisConstraint::None => "",
        AxisConstraint::X => " X",
        AxisConstraint::Y => " Y",
        AxisConstraint::Z => " Z",
        AxisConstraint::PlaneYZ => " YZ",
        AxisConstraint::PlaneXZ => " XZ",
        AxisConstraint::PlaneXY => " XY",
        AxisConstraint::Custom(_) => " Custom",
    }
}

fn constraint_visual(axis: AxisConstraint) -> (Vec3, Color) {
    match axis {
        AxisConstraint::X => (Vec3::X, AXIS_X_COLOR),
        AxisConstraint::Y => (Vec3::Y, AXIS_Y_COLOR),
        AxisConstraint::Z => (Vec3::Z, AXIS_Z_COLOR),
        AxisConstraint::PlaneYZ => (Vec3::X, AXIS_X_COLOR),
        AxisConstraint::PlaneXZ => (Vec3::Y, AXIS_Y_COLOR),
        AxisConstraint::PlaneXY => (Vec3::Z, AXIS_Z_COLOR),
        AxisConstraint::Custom(dir) => (dir, Color::srgb(0.9, 0.6, 0.2)),
        AxisConstraint::None => (Vec3::ZERO, Color::WHITE),
    }
}

fn apply_move_constraint(delta: Vec3, axis: AxisConstraint) -> Vec3 {
    match axis {
        AxisConstraint::None | AxisConstraint::PlaneXZ => Vec3::new(delta.x, 0.0, delta.z),
        AxisConstraint::X => Vec3::new(delta.x, 0.0, 0.0),
        AxisConstraint::Y => Vec3::new(0.0, delta.y, 0.0),
        AxisConstraint::Z => Vec3::new(0.0, 0.0, delta.z),
        AxisConstraint::PlaneYZ => Vec3::new(0.0, delta.y, delta.z),
        AxisConstraint::PlaneXY => Vec3::new(delta.x, delta.y, 0.0),
        AxisConstraint::Custom(dir) => dir * delta.dot(dir),
    }
}

fn numeric_move_delta(axis: AxisConstraint, constrained_delta: Vec3, value: f32) -> Vec3 {
    match axis {
        AxisConstraint::X => Vec3::X * value,
        AxisConstraint::Y => Vec3::Y * value,
        AxisConstraint::Z => Vec3::Z * value,
        AxisConstraint::Custom(dir) => dir * value,
        _ => constrained_delta
            .try_normalize()
            .map(|direction| direction * value)
            .unwrap_or(Vec3::ZERO),
    }
}

fn numeric_scale_factor(axis: AxisConstraint, value: f32) -> Vec3 {
    match axis {
        AxisConstraint::None | AxisConstraint::Custom(_) => Vec3::splat(value),
        AxisConstraint::X => Vec3::new(value, 1.0, 1.0),
        AxisConstraint::Y => Vec3::new(1.0, value, 1.0),
        AxisConstraint::Z => Vec3::new(1.0, 1.0, value),
        AxisConstraint::PlaneYZ => Vec3::new(1.0, value, value),
        AxisConstraint::PlaneXZ => Vec3::new(value, 1.0, value),
        AxisConstraint::PlaneXY => Vec3::new(value, value, 1.0),
    }
}

fn should_rebase_scale_drag(
    state: &TransformState,
    mouse_buttons: &ButtonInput<MouseButton>,
) -> bool {
    state.mode == TransformMode::Scaling
        && !state.confirm_on_release
        && mouse_buttons.just_pressed(MouseButton::Left)
}

fn should_confirm_transform(
    state: &TransformState,
    mouse_buttons: &ButtonInput<MouseButton>,
    keys: &ButtonInput<KeyCode>,
) -> bool {
    // A fast drag can release before its first preview is ready. Button state
    // persists across frames; the one-frame release edge does not.
    (state.confirm_on_release && !mouse_buttons.pressed(MouseButton::Left))
        || (!state.confirm_on_release
            && state.mode != TransformMode::Scaling
            && mouse_buttons.just_pressed(MouseButton::Left))
        || keys.just_pressed(KeyCode::Enter)
        || keys.just_pressed(KeyCode::NumpadEnter)
}

fn cursor_scale_factor(axis: AxisConstraint, initial_offset: Vec3, current_offset: Vec3) -> Vec3 {
    match axis {
        AxisConstraint::None | AxisConstraint::Custom(_) => {
            let factor = ratio_2d(initial_offset.xz().length(), current_offset.xz().length());
            Vec3::splat(factor)
        }
        AxisConstraint::X => Vec3::new(ratio_1d(initial_offset.x, current_offset.x), 1.0, 1.0),
        AxisConstraint::Y => Vec3::new(1.0, ratio_1d(initial_offset.y, current_offset.y), 1.0),
        AxisConstraint::Z => Vec3::new(1.0, 1.0, ratio_1d(initial_offset.z, current_offset.z)),
        AxisConstraint::PlaneYZ => {
            let factor = ratio_2d(
                Vec2::new(initial_offset.y, initial_offset.z).length(),
                Vec2::new(current_offset.y, current_offset.z).length(),
            );
            Vec3::new(1.0, factor, factor)
        }
        AxisConstraint::PlaneXZ => {
            let factor = ratio_2d(initial_offset.xz().length(), current_offset.xz().length());
            Vec3::new(factor, 1.0, factor)
        }
        AxisConstraint::PlaneXY => {
            let factor = ratio_2d(
                Vec2::new(initial_offset.x, initial_offset.y).length(),
                Vec2::new(current_offset.x, current_offset.y).length(),
            );
            Vec3::new(factor, factor, 1.0)
        }
    }
}

/// Compute the visual scale factor for the Transform preview by comparing
/// the before/after bounding boxes.  Returns `None` when bounds are
/// unavailable or degenerate, in which case the wireframe gizmo provides
/// the visual feedback instead.
fn preview_scale(before: &BoxedEntity, after: &BoxedEntity) -> Option<Vec3> {
    let bb = before.bounds()?;
    let ab = after.bounds()?;
    let bs = bb.max - bb.min;
    let a = ab.max - ab.min;
    let safe_div = |num: f32, den: f32| -> f32 {
        if den.abs() > f32::EPSILON {
            num / den
        } else {
            1.0
        }
    };
    Some(Vec3::new(
        safe_div(a.x, bs.x),
        safe_div(a.y, bs.y),
        safe_div(a.z, bs.z),
    ))
}

fn display_scale_value(axis: AxisConstraint, factor: Vec3) -> f32 {
    match axis {
        AxisConstraint::None | AxisConstraint::Custom(_) => factor.x,
        AxisConstraint::X => factor.x,
        AxisConstraint::Y => factor.y,
        AxisConstraint::Z => factor.z,
        AxisConstraint::PlaneYZ => factor.y,
        AxisConstraint::PlaneXZ => factor.x,
        AxisConstraint::PlaneXY => factor.x,
    }
}

fn ratio_1d(initial: f32, current: f32) -> f32 {
    if initial.abs() <= f32::EPSILON {
        1.0
    } else {
        current / initial
    }
}

fn ratio_2d(initial: f32, current: f32) -> f32 {
    if initial <= f32::EPSILON {
        1.0
    } else {
        current / initial
    }
}

fn normalized_vector_or_default(vector: Vec2) -> Vec2 {
    vector.try_normalize().unwrap_or(Vec2::X)
}

fn normalize_angle(angle: f32) -> f32 {
    let tau = PI * 2.0;
    ((angle + PI).rem_euclid(tau)) - PI
}

fn snap_angle(angle: f32, increment: f32) -> f32 {
    (angle / increment).round() * increment
}

// --- Rotation Protractor ---

const PROTRACTOR_COLOR: Color = Color::srgb(0.42, 0.95, 0.58);
const PROTRACTOR_SEGMENTS: usize = 48;
const PROTRACTOR_TICK_COUNT: usize = 24; // every 15 degrees
const PROTRACTOR_MIN_RADIUS: f32 = 0.1;
const PROTRACTOR_MAX_RADIUS: f32 = 100.0;
/// Fraction of camera distance used as protractor radius (~120px at typical FOV).
const PROTRACTOR_SCREEN_FACTOR: f32 = 0.12;
const PROTRACTOR_TICK_INNER: f32 = 0.9;
const PROTRACTOR_TICK_INNER_MAJOR: f32 = 0.82;

#[derive(SystemParam)]
struct RotationProtractorContext<'w, 's> {
    transform_state: Res<'w, TransformState>,
    pivot_point: Res<'w, PivotPoint>,
    keys: Res<'w, ButtonInput<KeyCode>>,
    window_query: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
    camera_query: Query<'w, 's, (&'static Camera, &'static GlobalTransform), With<Camera>>,
    gizmos: Gizmos<'w, 's>,
    #[cfg(feature = "perf-stats")]
    perf_stats: ResMut<'w, PerfStats>,
}

fn draw_rotation_protractor(mut cx: RotationProtractorContext) {
    if cx.transform_state.mode != TransformMode::Rotating {
        return;
    }

    let Some(center) = effective_pivot(&cx.transform_state, &cx.pivot_point) else {
        return;
    };
    let Some(initial_cursor) = cx.transform_state.initial_cursor else {
        return;
    };

    let axis = cx.transform_state.axis;

    // Project initial offset onto the rotation plane (for angle computation)
    let (initial_2d, _) =
        rotation_plane_project(initial_cursor - center, initial_cursor - center, axis);

    // Compute viewport-adaptive radius from camera distance
    let radius = cx
        .camera_query
        .iter()
        .next()
        .map(|(_, cam_tf)| {
            let camera_distance = (cam_tf.translation() - center).length();
            (camera_distance * PROTRACTOR_SCREEN_FACTOR)
                .clamp(PROTRACTOR_MIN_RADIUS, PROTRACTOR_MAX_RADIUS)
        })
        .unwrap_or(2.0);

    // Choose the protractor color based on axis constraint
    let protractor_color = match axis {
        AxisConstraint::X | AxisConstraint::PlaneYZ => AXIS_X_COLOR,
        AxisConstraint::Z | AxisConstraint::PlaneXY => AXIS_Z_COLOR,
        _ => PROTRACTOR_COLOR, // default green for Y/None
    };
    let dim_color = Color::srgba(
        protractor_color.to_linear().red,
        protractor_color.to_linear().green,
        protractor_color.to_linear().blue,
        0.35,
    );

    #[cfg(feature = "perf-stats")]
    let mut line_count = 0usize;

    // Draw outer circle in the correct plane
    let mut previous = None;
    for index in 0..=PROTRACTOR_SEGMENTS {
        let angle = (index as f32 / PROTRACTOR_SEGMENTS as f32) * std::f32::consts::TAU;
        let point = center + protractor_point(angle, radius, axis);
        if let Some(previous) = previous {
            cx.gizmos.line(previous, point, dim_color);
            #[cfg(feature = "perf-stats")]
            {
                line_count += 1;
            }
        }
        previous = Some(point);
    }

    // Draw tick marks at 15-degree intervals
    for tick in 0..PROTRACTOR_TICK_COUNT {
        let angle = (tick as f32 / PROTRACTOR_TICK_COUNT as f32) * std::f32::consts::TAU;
        let is_major = tick % 6 == 0;
        let inner_factor = if is_major {
            PROTRACTOR_TICK_INNER_MAJOR
        } else {
            PROTRACTOR_TICK_INNER
        };
        let inner = center + protractor_point(angle, radius * inner_factor, axis);
        let outer = center + protractor_point(angle, radius, axis);
        cx.gizmos.line(inner, outer, dim_color);
        #[cfg(feature = "perf-stats")]
        {
            line_count += 1;
        }
    }

    // Draw initial angle radial line
    let start_angle = initial_2d.y.atan2(initial_2d.x);
    let start_point = center + protractor_point(start_angle, radius, axis);
    cx.gizmos.line(center, start_point, dim_color);
    #[cfg(feature = "perf-stats")]
    {
        line_count += 1;
    }

    // Compute current angle from numeric input or the cursor ray projected onto
    // the same rotation plane used by the transform. Using ground/snap cursor
    // points here only works in Top view; in oblique views it makes the widget
    // sweep disagree with the object rotation.
    let current_cursor =
        rotation_cursor_on_plane_from_queries(&cx.window_query, &cx.camera_query, center, axis);

    let current_angle_opt: Option<f32> = cx
        .transform_state
        .numeric_buffer
        .as_deref()
        .and_then(|buffer| buffer.parse::<f32>().ok())
        .map(|degrees| start_angle + degrees.to_radians())
        .or_else(|| {
            let cursor = current_cursor?;
            let (_, current_2d) =
                rotation_plane_project(initial_cursor - center, cursor - center, axis);
            let start_vec = normalized_vector_or_default(initial_2d);
            let current_vec = normalized_vector_or_default(current_2d);
            let mut delta = current_vec.y.atan2(current_vec.x) - start_vec.y.atan2(start_vec.x);
            delta = normalize_angle(delta);
            let snap_rotate =
                cx.keys.pressed(KeyCode::ControlLeft) || cx.keys.pressed(KeyCode::ControlRight);
            if snap_rotate {
                delta = snap_angle(delta, ROTATION_SNAP_INCREMENT_RADIANS);
            }
            Some(start_angle + delta)
        });

    if let Some(current_angle) = current_angle_opt {
        let current_point = center + protractor_point(current_angle, radius, axis);
        cx.gizmos.line(center, current_point, protractor_color);
        #[cfg(feature = "perf-stats")]
        {
            line_count += 1;
        }

        // Draw sweep arc
        let delta = normalize_angle(current_angle - start_angle);
        let arc_segments = ((delta.abs() / std::f32::consts::TAU) * PROTRACTOR_SEGMENTS as f32)
            .ceil()
            .max(2.0) as usize;
        let mut arc_prev = None;
        for index in 0..=arc_segments {
            let t = index as f32 / arc_segments as f32;
            let angle = start_angle + delta * t;
            let point = center + protractor_point(angle, radius, axis);
            if let Some(prev) = arc_prev {
                cx.gizmos.line(prev, point, protractor_color);
                #[cfg(feature = "perf-stats")]
                {
                    line_count += 1;
                }
            }
            arc_prev = Some(point);
        }
    }

    // Draw rotation axis indicator line through center
    let axis_direction = rotation_axis_direction(axis);
    if axis_direction != Vec3::ZERO {
        let axis_color = match axis {
            AxisConstraint::X | AxisConstraint::PlaneYZ => AXIS_X_COLOR,
            AxisConstraint::Z | AxisConstraint::PlaneXY => AXIS_Z_COLOR,
            _ => AXIS_Y_COLOR,
        };
        let half = radius * 0.3;
        cx.gizmos.line(
            center - axis_direction * half,
            center + axis_direction * half,
            axis_color,
        );
        #[cfg(feature = "perf-stats")]
        {
            line_count += 1;
        }
    }

    #[cfg(feature = "perf-stats")]
    if line_count > 0 {
        add_gizmo_line_count(&mut cx.perf_stats, line_count);
    }
}

/// Convert an angle + radius to a 3D point offset in the correct rotation plane.
/// Matches `rotation_plane_project` conventions so the protractor visual
/// sweeps in the same direction as the quaternion rotation.
fn protractor_point(angle: f32, radius: f32, axis: AxisConstraint) -> Vec3 {
    let (cos, sin) = (angle.cos() * radius, angle.sin() * radius);
    match axis {
        // Rotate around X → disc in YZ plane: angle=0 at +Y, increases toward +Z
        AxisConstraint::X | AxisConstraint::PlaneYZ => Vec3::new(0.0, cos, sin),
        // Rotate around Z → disc in XY plane: angle=0 at +X, increases toward +Y
        AxisConstraint::Z | AxisConstraint::PlaneXY => Vec3::new(cos, sin, 0.0),
        // Custom axis: build tangent frame
        AxisConstraint::Custom(dir) => {
            let up = if dir.y.abs() > 0.9 { Vec3::X } else { Vec3::Y };
            let tangent = dir.cross(up).normalize();
            let bitangent = tangent.cross(dir).normalize();
            tangent * cos + bitangent * sin
        }
        // Rotate around Y → disc in XZ plane: angle=0 at +X, increases toward -Z
        _ => Vec3::new(cos, 0.0, -sin),
    }
}

/// Returns the unit vector along the rotation axis.
fn rotation_axis_direction(axis: AxisConstraint) -> Vec3 {
    match axis {
        AxisConstraint::X | AxisConstraint::PlaneYZ => Vec3::X,
        AxisConstraint::Z | AxisConstraint::PlaneXY => Vec3::Z,
        AxisConstraint::Y | AxisConstraint::PlaneXZ => Vec3::Y,
        AxisConstraint::Custom(dir) => dir,
        AxisConstraint::None => Vec3::ZERO,
    }
}

// --- Scale Guides ---

const SCALE_REFERENCE_COLOR: Color = Color::srgba(1.0, 0.8, 0.2, 0.4);
const SCALE_ACTIVE_COLOR: Color = Color::srgb(1.0, 0.8, 0.2);

fn draw_scale_guides(
    transform_state: Res<TransformState>,
    pivot_point: Res<PivotPoint>,
    cursor_world_pos: Res<CursorWorldPos>,
    snap_result: Res<SnapResult>,
    mut gizmos: Gizmos,
    #[cfg(feature = "perf-stats")] mut perf_stats: ResMut<PerfStats>,
) {
    if transform_state.mode != TransformMode::Scaling {
        return;
    }

    let Some(center) = effective_pivot(&transform_state, &pivot_point) else {
        return;
    };
    let Some(initial_cursor) = transform_state.initial_cursor else {
        return;
    };
    let current_cursor = snap_result
        .position
        .or(snap_result.raw_position)
        .or(cursor_world_pos.snapped)
        .or(cursor_world_pos.raw);

    // Reference line: pivot to initial cursor
    gizmos.line(center, initial_cursor, SCALE_REFERENCE_COLOR);

    // Active line: pivot through current cursor
    if let Some(current) = current_cursor {
        let direction = (current - center).try_normalize().unwrap_or(Vec3::X);
        let initial_distance = (initial_cursor - center).length();
        let current_distance = (current - center).length();
        let line_end = center + direction * current_distance.max(initial_distance * 0.1);
        gizmos.line(center, line_end, SCALE_ACTIVE_COLOR);
    }

    #[cfg(feature = "perf-stats")]
    add_gizmo_line_count(&mut perf_stats, 2);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authored_entity::{AuthoredEntity, EntityBounds, HandleInfo, PropertyFieldDef};
    use crate::plugins::modeling::group::{GroupFrame, GroupSnapshot};
    use crate::plugins::tools::Preview;
    use bevy::camera::CameraProjection;
    use serde_json::Value;
    use std::sync::Mutex;

    #[derive(Resource, Default)]
    struct ModifierOrder(Mutex<Vec<&'static str>>);

    fn record_generic_modifier(
        world: &World,
        _state: &TransformState,
        _after: &mut Vec<BoxedEntity>,
    ) {
        world
            .resource::<ModifierOrder>()
            .0
            .lock()
            .unwrap()
            .push("generic");
    }

    fn record_specialized_modifier(
        world: &World,
        _state: &TransformState,
        _after: &mut Vec<BoxedEntity>,
    ) {
        world
            .resource::<ModifierOrder>()
            .0
            .lock()
            .unwrap()
            .push("specialized");
    }

    #[test]
    fn aggregate_move_translates_children_with_their_selected_parent() {
        let parent: BoxedEntity = TestRigidSnapshot {
            element_id: ElementId(1),
            ..Default::default()
        }
        .into();
        let child: BoxedEntity = TestRigidSnapshot {
            element_id: ElementId(2),
            parent: Some(ElementId(1)),
            ..Default::default()
        }
        .into();
        let mut world = World::new();
        world.init_resource::<PivotPoint>();
        world.init_resource::<PushPullContext>();
        world.insert_resource(SnapResult {
            position: Some(Vec3::Y * 8.5),
            target: Some(Vec3::Y * 8.5),
            ..Default::default()
        });
        for (members, expected) in [
            (vec![parent.clone(), child.clone()], true),
            (vec![child.clone()], false),
        ] {
            world.insert_resource(TransformState {
                mode: TransformMode::Moving,
                axis: AxisConstraint::Y,
                initial_cursor: Some(Vec3::ZERO),
                initial_snapshots: members
                    .into_iter()
                    .map(|s| (Entity::PLACEHOLDER, s))
                    .collect(),
                ..Default::default()
            });
            let preview = compute_preview(&world).unwrap();
            let child = preview
                .after
                .iter()
                .find(|s| s.element_id() == ElementId(2))
                .unwrap();
            assert_eq!(
                child
                    .0
                    .as_any()
                    .downcast_ref::<TestRigidSnapshot>()
                    .unwrap()
                    .translated_with_parent,
                expected
            );
        }
    }

    #[test]
    fn move_plane_is_stable_in_front_pitched_and_perspective_views() {
        for forward in [Vec3::NEG_Z, Vec3::new(0., -0.25, -1.).normalize()] {
            for axis in [AxisConstraint::None, AxisConstraint::X, AxisConstraint::Y] {
                let normal = move_drag_plane_normal(Vec3::Y, forward, axis);
                let anchor = Vec3::new(0., 8., 0.);
                for perspective in [false, true] {
                    let eye = anchor - forward * 20.;
                    let desired = anchor + Vec3::X * 2.;
                    let ray = if perspective {
                        Ray3d::new(eye, Dir3::new(desired - eye).unwrap())
                    } else {
                        Ray3d::new(eye + Vec3::X * 2., Dir3::new(forward).unwrap())
                    };
                    let hit = scene_ray::project_ray_to_plane(ray, anchor, normal).unwrap();
                    assert!(hit.is_finite());
                    let expected = if axis == AxisConstraint::Y {
                        Vec3::ZERO
                    } else {
                        Vec3::X * 2.
                    };
                    assert!(apply_move_constraint(hit - anchor, axis).distance(expected) < 1e-4);
                }
            }
        }
    }

    #[test]
    fn explicit_axis_distance_works_without_any_cursor_or_ground_hit() {
        let world = World::new();
        for (axis, direction) in [
            (AxisConstraint::X, Vec3::X),
            (AxisConstraint::Y, Vec3::Y),
            (AxisConstraint::Z, Vec3::Z),
        ] {
            let state = TransformState {
                axis,
                initial_cursor: Some(Vec3::ZERO),
                ..default()
            };
            assert_eq!(
                move_delta(&world, &state, Some(-2.5)),
                Some(direction * -2.5)
            );
        }
    }

    #[test]
    fn vertical_move_uses_surface_inference_without_changing_horizontal_position() {
        let mut world = World::new();
        world.insert_resource(SnapResult {
            target: Some(Vec3::new(20.0, 8.5, -30.0)),
            ..Default::default()
        });
        let state = TransformState {
            mode: TransformMode::Moving,
            axis: AxisConstraint::Y,
            initial_cursor: Some(Vec3::new(2.0, 0.0, 3.0)),
            ..Default::default()
        };
        assert_eq!(move_delta(&world, &state, None), Some(Vec3::Y * 8.5));
        assert_eq!(move_delta(&world, &state, Some(9.0)), Some(Vec3::Y * 9.0));
    }

    /// In Floor Plan view a free move slides an item along the floor. A snap
    /// to a point above or below it moves it on the plan only, never through
    /// the floor.
    #[test]
    fn a_floor_plan_move_stays_on_the_floor_when_it_snaps_off_it() {
        let plane = crate::plugins::drafting::draft::default_plan_plane();
        let mut world = World::new();
        world.insert_resource(crate::plugins::cursor::DrawingPlane {
            origin: plane.origin,
            normal: plane.normal,
            tangent: plane.tangent,
            bitangent: plane.bitangent,
        });
        world.insert_resource(SnapResult {
            target: Some(Vec3::new(2.0, -1.5, 4.0)),
            ..Default::default()
        });
        let state = TransformState {
            mode: TransformMode::Moving,
            axis: AxisConstraint::None,
            initial_cursor: Some(Vec3::ZERO),
            ..Default::default()
        };
        assert_eq!(
            move_delta(&world, &state, None),
            Some(Vec3::new(2.0, -1.5, 4.0)),
            "outside Floor Plan a free snap is three-dimensional"
        );
        let mut drafting = crate::plugins::drafting::DraftingWorkspaceState::default();
        drafting.activate_for_test();
        world.insert_resource(drafting);
        let delta = move_delta(&world, &state, None).expect("delta");
        assert!(
            delta.abs_diff_eq(Vec3::new(2.0, 0.0, 4.0), 1e-5),
            "{delta:?}"
        );
    }

    fn linked_mesh_world() -> (World, BoxedEntity, BoxedEntity, Entity) {
        use crate::plugins::{
            history::{PendingCommandQueue, SemanticEnforcement},
            identity::ElementIdAllocator,
            modeling::{
                assembly::{RelationFactory, RelationSnapshot, SemanticRelation},
                group::{GroupFactory, LinkedModelRef},
                primitives::TriangleMesh,
                snapshots::{TriangleMeshFactory, TriangleMeshSnapshot},
            },
        };
        let mut world = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(TriangleMeshFactory);
        registry.register_factory(GroupFactory);
        registry.register_factory(RelationFactory);
        world.insert_resource(registry);
        world.init_resource::<PivotPoint>();
        world.init_resource::<PushPullContext>();
        world.init_resource::<ActiveTransformPreview>();
        world.init_resource::<History>();
        world.init_resource::<AuthoredEditPlanRegistry>();
        world.init_resource::<SnapResult>();
        world.init_resource::<StatusBarData>();
        world.init_resource::<InferenceEngine>();
        world.init_resource::<PendingCommandQueue>();
        world.init_resource::<SemanticEnforcement>();
        world.init_resource::<ElementIdAllocator>();
        #[cfg(feature = "perf-stats")]
        world.init_resource::<PerfStats>();
        world.init_resource::<CursorWorldPos>();
        world.init_resource::<InputOwnership>();
        world.init_resource::<TransformState>();
        world.init_resource::<ButtonInput<MouseButton>>();
        world.init_resource::<ButtonInput<KeyCode>>();
        let mut window = Window::default();
        window.resolution.set(800., 600.);
        window.set_cursor_position(Some(Vec2::new(600., 300.)));
        world.spawn((window, PrimaryWindow));
        let mut projection = OrthographicProjection::default_3d();
        projection.area = Rect::new(-4., -3., 4., 3.);
        let mut camera = Camera::default();
        camera.computed.clip_from_view = projection.get_clip_from_view();
        camera.computed.target_info = Some(bevy::camera::RenderTargetInfo {
            physical_size: UVec2::new(800, 600),
            scale_factor: 1.,
        });
        world.spawn((
            camera,
            GlobalTransform::from(Transform::from_xyz(0., 0., 10.)),
            OrbitCamera::default(),
        ));
        let mesh: BoxedEntity = TriangleMeshSnapshot {
            element_id: ElementId(2),
            primitive: TriangleMesh {
                vertices: (0..180_000)
                    .map(|i| Vec3::new((i % 300) as f32 * 0.01, (i / 300) as f32 * 0.01, 0.))
                    .collect(),
                faces: (0..60_000).map(|i| [i * 3, i * 3 + 1, i * 3 + 2]).collect(),
                normals: None,
                name: Some("large imported mesh".into()),
            },
            layer: None,
            material_assignment: None,
            semantic_shadow: None,
        }
        .into();
        mesh.apply_to(&mut world);
        RelationSnapshot {
            element_id: ElementId(3),
            relation: SemanticRelation {
                relation_type: "test_metadata".into(),
                source: ElementId(2),
                target: ElementId(2),
                parameters: serde_json::Value::Null,
            },
        }
        .apply_to(&mut world);
        let group: BoxedEntity = GroupSnapshot {
            element_id: ElementId(1),
            name: "linked assembly".into(),
            member_ids: vec![ElementId(2), ElementId(3)],
            frame: GroupFrame::default(),
            composite: None,
            cached_bounds: None,
            linked_model: Some(LinkedModelRef {
                path: "fixture.talos3d".into(),
                source_root_id: ElementId(1),
                source_root_is_document: true,
                source_to_scene_ids: vec![],
                content_hash: 42,
            }),
        }
        .into();
        group.apply_to(&mut world);
        let group_entity = find_entity_by_element_id_readonly(&world, ElementId(1)).unwrap();
        let mesh_entity = find_entity_by_element_id_readonly(&world, ElementId(2)).unwrap();
        world.entity_mut(group_entity).insert(Selected);
        (world, group, mesh, mesh_entity)
    }

    #[test]
    fn large_linked_mesh_move_presents_shared_plan_cancels_and_undoes() {
        use crate::plugins::{
            authored_edit_plan::capture_snapshot,
            history::{apply_pending_history_commands_for_test as drain, PendingCommandQueue},
        };
        let (mut world, group, mesh, mesh_entity) = linked_mesh_world();
        let start = |world: &mut World| {
            start_transform_mode_with_options(
                world,
                TransformMode::Moving,
                TransformStartOptions {
                    initial_cursor: Some(Vec3::ZERO),
                    ..default()
                },
            )
            .unwrap();
        };
        start(&mut world);
        update_transform_preview(&mut world);
        let active = world.resource::<ActiveTransformPreview>();
        assert!(active.refusal.is_none(), "{:?}", active.refusal);
        assert!(
            active.live_snapshot_application,
            "metadata exercises mixed presentation"
        );
        let plan = active
            .plan
            .clone()
            .expect("large selection must fit the registry");
        assert_eq!(
            world.get::<Transform>(mesh_entity).unwrap().translation,
            Vec3::X * 2.
        );
        assert_eq!(
            capture_snapshot(&world, ElementId(2)),
            Some(mesh.clone()),
            "GPU preview must not rewrite authored vertices"
        );
        update_transform_preview(&mut world);
        assert!(
            Arc::ptr_eq(
                &plan,
                world
                    .resource::<ActiveTransformPreview>()
                    .plan
                    .as_ref()
                    .unwrap()
            ),
            "stationary frames retain the candidate"
        );
        let window_entity = world
            .query_filtered::<Entity, With<PrimaryWindow>>()
            .single(&world)
            .unwrap();
        world
            .get_mut::<Window>(window_entity)
            .unwrap()
            .set_cursor_position(None);
        update_transform_preview(&mut world);
        assert_eq!(
            world.get::<Transform>(mesh_entity).unwrap().translation,
            Vec3::X * 2.
        );
        assert!(world.resource::<ActiveTransformPreview>().refusal.is_none());
        world
            .get_mut::<Window>(window_entity)
            .unwrap()
            .set_cursor_position(Some(Vec2::new(600., 300.)));
        restore_previews_and_clear_session(&mut world, false);
        assert_eq!(
            *world.get::<Transform>(mesh_entity).unwrap(),
            Transform::IDENTITY
        );
        assert_eq!(capture_snapshot(&world, ElementId(2)), Some(mesh.clone()));
        *world.resource_mut::<InputOwnership>() = InputOwnership::Idle;
        start(&mut world);
        update_transform_preview(&mut world);
        let captured = world
            .resource::<ActiveTransformPreview>()
            .plan
            .clone()
            .unwrap();
        world.resource_mut::<TransformState>().confirm_on_release = true;
        // Native release already elapsed while the large aggregate preview was
        // being prepared: no just_released event remains in this frame.
        assert!(!world
            .resource::<ButtonInput<MouseButton>>()
            .just_released(MouseButton::Left));
        confirm_transform(&mut world);
        assert!(world.resource::<TransformState>().is_idle());
        drain(&mut world);
        for after in captured.after_snapshots() {
            assert_eq!(
                capture_snapshot(&world, after.element_id()).as_ref(),
                Some(after)
            );
        }
        world.resource_mut::<PendingCommandQueue>().queue_undo();
        drain(&mut world);
        assert_eq!(capture_snapshot(&world, ElementId(2)), Some(mesh));
        assert_eq!(capture_snapshot(&world, ElementId(1)), Some(group));
    }

    #[cfg(feature = "model-api")]
    #[test]
    fn withdrawn_harness_dependency_restores_native_preview_without_mesh_invalidation() {
        use crate::plugins::{
            authored_edit_plan::{capture_snapshot, dependencies::HarnessPlannerBindings},
            curation::{
                CurationConnection, CurationReleaseStore, ReleaseArtifact, ReleaseManifest,
                RELEASE_SCHEMA,
            },
            history::{apply_pending_history_commands_for_test as drain, PendingCommandQueue},
            modeling::{
                mesh_generation::{triangle_mesh_asset, NeedsMesh},
                primitives::TriangleMesh,
            },
        };
        let (mut world, group, mesh, mesh_entity) = linked_mesh_world();
        let store = CurationReleaseStore::default();
        store.bind(&CurationConnection {
            base_url: "https://curation.example.test/v1/curation".into(),
            trusted_public_keys: vec!["ab".repeat(32)],
        });
        let manifest = |sequence, withdrawn| ReleaseManifest {
            schema: RELEASE_SCHEMA.into(),
            sequence,
            releases: vec![ReleaseArtifact {
                runtime_required: false,
                artifact_id: "skill:test.transform".into(),
                revision: "r1".into(),
                remedy_keys: vec![],
                required_tool_ids: vec![],
                withdrawn,
                refresh_required: withdrawn,
            }],
        };
        store.accept(manifest(1, false)).unwrap();
        let dependency = store.pin_dependency("skill:test.transform", "r1").unwrap();
        let pinned = serde_json::to_value(&dependency).unwrap();
        let mut bindings = HarnessPlannerBindings::default();
        bindings
            .bind("core.transform", 1, vec![dependency])
            .unwrap();
        world.insert_resource(bindings);
        world.insert_resource(store.clone());

        // Seed the real render asset once. NeedsMesh is the mesh-generation gate;
        // every subsequent preview/confirmation step must leave it absent.
        let render = triangle_mesh_asset(world.get::<TriangleMesh>(mesh_entity).unwrap());
        let positions = render
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap()
            .to_vec();
        world.init_resource::<Assets<Mesh>>();
        let handle = world.resource_mut::<Assets<Mesh>>().add(render);
        world
            .entity_mut(mesh_entity)
            .insert((Mesh3d(handle.clone()), Transform::IDENTITY))
            .remove::<NeedsMesh>();
        let assert_render_reused = |world: &World| {
            assert_eq!(world.get::<Mesh3d>(mesh_entity).unwrap().id(), handle.id());
            assert!(
                world.get::<NeedsMesh>(mesh_entity).is_none(),
                "preview/refusal must queue zero geometry rebuilds"
            );
            let meshes = world.resource::<Assets<Mesh>>();
            assert_eq!(meshes.len(), 1);
            assert_eq!(
                meshes
                    .get(&handle)
                    .unwrap()
                    .attribute(Mesh::ATTRIBUTE_POSITION)
                    .unwrap()
                    .as_float3()
                    .unwrap(),
                positions.as_slice()
            );
        };
        let base_revision = world.resource::<History>().revision_token();
        let base_depth = world.resource::<History>().undo_stack_len();
        start_transform_mode_with_options(
            &mut world,
            TransformMode::Moving,
            TransformStartOptions {
                initial_cursor: Some(Vec3::ZERO),
                ..default()
            },
        )
        .unwrap();
        update_transform_preview(&mut world);
        let captured = world
            .resource::<ActiveTransformPreview>()
            .plan
            .clone()
            .unwrap();
        assert_eq!(
            serde_json::to_value(&captured.context().harness_dependencies).unwrap(),
            serde_json::json!([pinned])
        );
        assert_eq!(
            world.get::<Transform>(mesh_entity).unwrap().translation,
            Vec3::X * 2.
        );
        assert_eq!(capture_snapshot(&world, ElementId(2)), Some(mesh.clone()));
        assert_render_reused(&world);
        update_transform_preview(&mut world);
        assert!(Arc::ptr_eq(
            &captured,
            world
                .resource::<ActiveTransformPreview>()
                .plan
                .as_ref()
                .unwrap()
        ));
        assert_render_reused(&world);

        store.accept(manifest(2, true)).unwrap();
        world.resource_mut::<TransformState>().confirm_on_release = true;
        confirm_transform(&mut world);
        assert_eq!(
            *world.get::<Transform>(mesh_entity).unwrap(),
            Transform::IDENTITY
        );
        assert!(world
            .resource::<StatusBarData>()
            .hint
            .to_lowercase()
            .contains("withdraw"));
        assert!(world.resource::<PendingCommandQueue>().is_empty());
        drain(&mut world);
        assert_eq!(world.resource::<History>().revision_token(), base_revision);
        assert_eq!(world.resource::<History>().undo_stack_len(), base_depth);
        assert_eq!(capture_snapshot(&world, ElementId(2)), Some(mesh));
        assert_eq!(capture_snapshot(&world, ElementId(1)), Some(group));
        assert_render_reused(&world);
    }

    fn map_large_linked_fixture(world: &mut World) -> Entity {
        use crate::plugins::modeling::group::LinkedModelIdMapping;
        let root = find_entity_by_element_id_readonly(world, ElementId(1)).unwrap();
        let count = LINKED_PLACEMENT_MIN_MEMBERS as u64;
        for id in 4..=count {
            world.spawn((
                ElementId(id),
                GroupMembers {
                    name: "subgroup".into(),
                    member_ids: vec![],
                    frame: GroupFrame::identity(),
                    linked_model: None,
                },
            ));
        }
        let mut group = world.get_mut::<GroupMembers>(root).unwrap();
        group.member_ids.extend((4..=count).map(ElementId));
        group.linked_model.as_mut().unwrap().source_to_scene_ids = (1..=count)
            .map(|id| LinkedModelIdMapping {
                source_id: ElementId(id),
                scene_id: ElementId(id),
            })
            .collect();
        root
    }

    #[test]
    fn linked_placement_presents_one_pose_and_commits_the_last_displayed_angle() {
        use crate::plugins::{
            authored_edit_plan::capture_snapshot,
            history::{apply_pending_history_commands_for_test as drain, PendingCommandQueue},
        };
        let (mut world, _, mesh, _) = linked_mesh_world();
        let root = map_large_linked_fixture(&mut world);
        let pivot = Vec3::new(10., 2., -5.);
        let start = |world: &mut World| {
            start_transform_mode_with_options(
                world,
                TransformMode::Rotating,
                TransformStartOptions {
                    initial_cursor: Some(Vec3::X),
                    pivot_override: Some(pivot),
                    ..default()
                },
            )
            .unwrap()
        };
        start(&mut world);
        for degrees in [9, 90] {
            world.resource_mut::<TransformState>().numeric_buffer = Some(degrees.to_string());
            update_transform_preview(&mut world);
            assert!(world.resource::<ActiveTransformPreview>().plan.is_none());
            let pose = linked_placement_preview_pose(&world).unwrap();
            let q = Quat::from_rotation_y((degrees as f32).to_radians());
            assert!(pose
                .transform_point(Vec3::X)
                .abs_diff_eq(pivot + q * (Vec3::X - pivot), 1e-5));
            assert_eq!(capture_snapshot(&world, ElementId(2)), Some(mesh.clone()));
        }
        restore_previews_and_clear_session(&mut world, false);
        assert!(linked_placement_preview_pose(&world).is_none());
        *world.resource_mut::<InputOwnership>() = InputOwnership::Idle;
        start(&mut world);
        world.resource_mut::<TransformState>().numeric_buffer = Some("90".into());
        update_transform_preview(&mut world);
        let pose = linked_placement_preview_pose(&world).unwrap();
        // New input has not been presented and cannot change the released pose.
        world.resource_mut::<TransformState>().numeric_buffer = Some("180".into());
        confirm_captured_transform(&mut world);
        drain(&mut world);
        let frame = world.get::<GroupMembers>(root).unwrap().frame;
        assert!(frame.rotation.abs_diff_eq(pose.rotation, 1e-6));
        assert!(frame.translation.abs_diff_eq(pose.translation, 1e-5));
        let native = world
            .get::<crate::plugins::modeling::primitives::TriangleMesh>(
                find_entity_by_element_id_readonly(&world, ElementId(2)).unwrap(),
            )
            .unwrap();
        assert!(native.vertices[0].abs_diff_eq(pose.transform_point(Vec3::ZERO), 1e-5));
        world.resource_mut::<PendingCommandQueue>().queue_undo();
        drain(&mut world);
        assert_eq!(capture_snapshot(&world, ElementId(2)), Some(mesh));
    }

    #[test]
    fn held_y_preserves_linked_preview_and_committed_horizontal_position() {
        use crate::plugins::history::apply_pending_history_commands_for_test as drain;
        use bevy::input::{
            keyboard::{Key, KeyboardInput},
            ButtonState,
        };
        let keydown = |world: &mut World, repeat| {
            world
                .resource_mut::<Messages<KeyboardInput>>()
                .write(KeyboardInput {
                    key_code: KeyCode::KeyY,
                    logical_key: Key::Character("y".into()),
                    state: ButtonState::Pressed,
                    text: Some("y".into()),
                    repeat,
                    window: Entity::PLACEHOLDER,
                });
        };
        for preheld in [false, true] {
            let (mut world, _, _, _) = linked_mesh_world();
            let root = map_large_linked_fixture(&mut world);
            world.init_resource::<Messages<KeyboardInput>>();
            if preheld {
                world
                    .resource_mut::<ButtonInput<KeyCode>>()
                    .press(KeyCode::KeyY);
                keydown(&mut world, false);
            }
            start_transform_mode_with_options(
                &mut world,
                TransformMode::Moving,
                TransformStartOptions {
                    initial_cursor: Some(Vec3::ZERO),
                    ..default()
                },
            )
            .unwrap();
            if !preheld {
                keydown(&mut world, false);
            }
            for i in 1..=4 {
                if i == 2 {
                    // ButtonInput can expose the already-delivered native
                    // press on a later update. It must not unlock the axis.
                    world
                        .resource_mut::<ButtonInput<KeyCode>>()
                        .press(KeyCode::KeyY);
                } else if i > 2 {
                    world.resource_mut::<ButtonInput<KeyCode>>().clear();
                    keydown(&mut world, true);
                }
                handle_transform_input(&mut world);
                world.resource_mut::<SnapResult>().target = Some(Vec3::new(8., i as f32, -12.));
                update_transform_preview(&mut world);
                assert_eq!(
                    linked_placement_preview_pose(&world).unwrap().translation,
                    Vec3::Y * i as f32
                );
            }
            confirm_captured_transform(&mut world);
            drain(&mut world);
            assert_eq!(
                world.get::<GroupMembers>(root).unwrap().frame.translation,
                Vec3::Y * 4.
            );
        }
    }

    #[test]
    fn transform_modifier_priority_runs_specialized_contract_first() {
        let mut world = World::new();
        world.insert_resource(ModifierOrder::default());
        let mut modifiers = TransformPreviewModifiers::default();
        modifiers.register(record_generic_modifier);
        modifiers.register_with_priority(100, record_specialized_modifier);
        world.insert_resource(modifiers);

        apply_transform_preview_modifiers(&world, &TransformState::default(), &mut Vec::new());

        assert_eq!(
            *world.resource::<ModifierOrder>().0.lock().unwrap(),
            vec!["specialized", "generic"]
        );
    }

    #[test]
    fn shared_modifier_stage_matches_api_snapshots_and_actual_rigid_presentation() {
        use crate::plugins::authored_edit_plan::capture_snapshot;
        use crate::plugins::modeling::{
            generic_factory::PrimitiveFactory,
            primitives::{BoxPrimitive, ShapeRotation},
        };
        let mut world = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
        world.insert_resource(registry);
        world.init_resource::<PivotPoint>();
        world.init_resource::<PushPullContext>();
        world.init_resource::<ActiveTransformPreview>();
        world.init_resource::<History>();
        world.init_resource::<AuthoredEditPlanRegistry>();
        world.init_resource::<SnapResult>();
        world.insert_resource(CursorWorldPos {
            raw: Some(Vec3::new(2., 0., 0.)),
            ..Default::default()
        });
        #[cfg(feature = "perf-stats")]
        world.init_resource::<PerfStats>();
        let mut originals = Vec::new();
        for id in 1..=2 {
            let snapshot: BoxedEntity = PrimitiveSnapshot {
                element_id: ElementId(id),
                primitive: BoxPrimitive {
                    centre: Vec3::new(0., id as f32, 0.),
                    half_extents: Vec3::splat(0.5),
                },
                rotation: ShapeRotation::default(),
                layer: None,
                material_assignment: None,
                opening_context: None,
                subobject_display_overrides: None,
            }
            .into();
            snapshot.apply_to(&mut world);
            originals.push((
                find_entity_by_element_id_readonly(&world, ElementId(id)).unwrap(),
                snapshot,
            ));
        }
        let mut modifiers = TransformPreviewModifiers::default();
        modifiers.register(|_, state, after| {
            assert_eq!(state.mode, TransformMode::Moving);
            for snapshot in after {
                *snapshot = snapshot.translate_by(Vec3::Y);
            }
        });
        world.insert_resource(modifiers);
        world.insert_resource(TransformState {
            mode: TransformMode::Moving,
            axis: AxisConstraint::X,
            initial_cursor: Some(Vec3::ZERO),
            numeric_buffer: Some("2".into()),
            initial_snapshots: originals.clone(),
            ..Default::default()
        });
        update_transform_preview(&mut world);
        let displayed = world.resource::<ActiveTransformPreview>().snapshots.clone();
        let mut api_before: Vec<_> = originals.iter().map(|(_, s)| s.clone()).collect();
        let mut api_after = api_before
            .iter()
            .map(|s| s.translate_by(Vec3::X * 2.))
            .collect();
        apply_transform_plan_modifiers(
            &world,
            TransformMode::Moving,
            &mut api_before,
            &mut api_after,
        );
        assert_eq!(
            displayed
                .iter()
                .map(BoxedEntity::to_json)
                .collect::<Vec<_>>(),
            api_after
                .iter()
                .map(BoxedEntity::to_json)
                .collect::<Vec<_>>()
        );
        for ((entity, before), after) in originals.iter().zip(&displayed) {
            assert_eq!(
                world.get::<Transform>(*entity).unwrap(),
                &after.preview_transform().unwrap(),
                "the presentation must consume the shared final snapshot"
            );
            assert_eq!(
                capture_snapshot(&world, before.element_id()).as_ref(),
                Some(before),
                "rigid presentation must leave authored primitive state unchanged"
            );
        }
    }

    /// The vertical-lift plane (camera-facing, through the grab point) must turn
    /// vertical cursor movement into vertical world movement: aiming the ray higher
    /// (less downward) yields a higher Y than aiming it lower. This is the property
    /// the ground-plane projection lacks.
    #[test]
    fn vertical_axis_plane_tracks_cursor_height() {
        let anchor = Vec3::new(0.0, 2.0, 0.0);
        // Camera looking along -Z, so the horizontalised forward is (0,0,-1) and the
        // vertical plane normal is its (non-zero) horizontal part.
        let normal = Vec3::new(0.0, 0.0, -1.0).normalize();
        let origin = Vec3::new(0.0, 5.0, 10.0);
        let aim_low = Ray3d::new(origin, Dir3::new(Vec3::new(0.0, -0.6, -1.0)).unwrap());
        let aim_high = Ray3d::new(origin, Dir3::new(Vec3::new(0.0, -0.2, -1.0)).unwrap());
        let y_low = scene_ray::project_ray_to_plane(aim_low, anchor, normal)
            .unwrap()
            .y;
        let y_high = scene_ray::project_ray_to_plane(aim_high, anchor, normal)
            .unwrap()
            .y;
        assert!(
            y_high > y_low,
            "aiming higher must lift more: y_high={y_high} y_low={y_low}"
        );
    }

    /// A Moving drag must track the cursor on the horizontal plane through the GRAB
    /// height. Projecting an elevated handle's own screen ray onto that plane returns
    /// (approximately) the handle — no jump on grab — whereas projecting the same ray
    /// onto y=0 lands far away (the bug this fixes for objects planted high on terrain).
    #[test]
    fn move_cursor_plane_at_grab_height_does_not_jump() {
        // Handle high above the ground, camera looking down at it from -Z and above.
        let handle = Vec3::new(4.0, 12.0, 3.0);
        let cam = Vec3::new(4.0, 22.0, 25.0);
        let ray = Ray3d::new(cam, Dir3::new(handle - cam).unwrap());

        let at_grab_height =
            scene_ray::project_ray_to_plane(ray, Vec3::new(0.0, handle.y, 0.0), Vec3::Y).unwrap();
        let at_ground = scene_ray::project_ray_to_plane(ray, Vec3::ZERO, Vec3::Y).unwrap();

        // Grab-height projection returns the handle itself (no jump).
        assert!(
            at_grab_height.distance(handle) < 1e-3,
            "grab-height projection should equal the handle, got {at_grab_height:?}"
        );
        // The y=0 projection is far away horizontally — the teleport we are avoiding.
        let ground_offset = Vec2::new(at_ground.x - handle.x, at_ground.z - handle.z).length();
        assert!(
            ground_offset > 5.0,
            "y=0 projection should be far from the elevated handle, offset={ground_offset}"
        );
    }

    #[test]
    fn rotation_cursor_uses_pivot_height_plane_for_oblique_y_rotation() {
        let center = Vec3::new(0.0, 10.0, 0.0);
        let target_on_rotation_plane = Vec3::new(0.0, 10.0, -2.0);
        let camera = Vec3::new(0.0, 24.0, 18.0);
        let ray = Ray3d::new(
            camera,
            Dir3::new(target_on_rotation_plane - camera).unwrap(),
        );

        let on_rotation_plane =
            rotation_cursor_on_plane_from_ray(ray, center, AxisConstraint::None)
                .expect("rotation plane hit");
        let on_ground =
            scene_ray::project_ray_to_plane(ray, Vec3::ZERO, Vec3::Y).expect("ground hit");

        assert!(
            on_rotation_plane.distance(target_on_rotation_plane) < 0.001,
            "rotation cursor should stay on the pivot-height rotation plane"
        );
        assert!(
            Vec2::new(
                on_ground.x - target_on_rotation_plane.x,
                on_ground.z - target_on_rotation_plane.z,
            )
            .length()
                > 5.0,
            "oblique ground projection should be visibly different from the rotation plane"
        );

        let (start_2d, current_2d) =
            rotation_plane_project(Vec3::X, on_rotation_plane - center, AxisConstraint::None);
        let delta = current_2d.y.atan2(current_2d.x) - start_2d.y.atan2(start_2d.x);
        assert!(
            (delta - std::f32::consts::FRAC_PI_2).abs() < 0.001,
            "pointing from +X toward -Z should be a positive Y-rotation delta"
        );
    }

    #[test]
    fn rotation_start_and_drag_use_same_oblique_plane_cursor() {
        let center = Vec3::new(0.0, 10.0, 0.0);
        let target_on_rotation_plane = Vec3::new(2.0, 10.0, 0.0);
        let camera = Vec3::new(0.0, 24.0, 18.0);
        let ray = Ray3d::new(
            camera,
            Dir3::new(target_on_rotation_plane - camera).unwrap(),
        );

        let initial_on_plane = rotation_cursor_on_plane_from_ray(ray, center, AxisConstraint::None)
            .expect("initial plane hit");
        let current_on_plane = rotation_cursor_on_plane_from_ray(ray, center, AxisConstraint::None)
            .expect("current plane hit");
        let old_ground_initial =
            scene_ray::project_ray_to_plane(ray, Vec3::ZERO, Vec3::Y).expect("ground hit");

        let (start_2d, current_2d) = rotation_plane_project(
            initial_on_plane - center,
            current_on_plane - center,
            AxisConstraint::None,
        );
        let no_drag_delta = current_2d.y.atan2(current_2d.x) - start_2d.y.atan2(start_2d.x);
        assert!(
            no_drag_delta.abs() < 0.001,
            "starting rotation and first drag frame must use the same plane cursor"
        );

        let (old_start_2d, same_current_2d) = rotation_plane_project(
            old_ground_initial - center,
            current_on_plane - center,
            AxisConstraint::None,
        );
        let old_delta =
            same_current_2d.y.atan2(same_current_2d.x) - old_start_2d.y.atan2(old_start_2d.x);
        assert!(
            old_delta.abs() > 0.5,
            "the old ground-plane initial cursor would jump immediately in oblique view"
        );
    }

    #[test]
    fn rotation_start_prefers_plane_cursor_over_explicit_widget_cursor() {
        let center = Vec3::new(0.0, 10.0, 0.0);
        let current_on_plane = Vec3::new(2.0, 10.0, 0.0);
        let explicit_widget_cursor = Vec3::new(0.0, 0.0, 2.0);
        let fallback_cursor = Vec3::new(-3.0, 0.0, 4.0);

        let chosen = initial_transform_cursor_for_mode(
            TransformMode::Rotating,
            Some(explicit_widget_cursor),
            Some(current_on_plane),
            Some(fallback_cursor),
        )
        .expect("rotation start cursor");

        assert!(
            chosen.abs_diff_eq(current_on_plane, 1e-6),
            "rotation startup must use the shared pivot-plane cursor, not a presentation handle cursor"
        );

        let (start_2d, current_2d) = rotation_plane_project(
            chosen - center,
            current_on_plane - center,
            AxisConstraint::None,
        );
        let fixed_delta = current_2d.y.atan2(current_2d.x) - start_2d.y.atan2(start_2d.x);
        assert!(
            fixed_delta.abs() < 0.001,
            "first drag frame should not rotate when the cursor has not moved"
        );

        let (old_start_2d, same_current_2d) = rotation_plane_project(
            explicit_widget_cursor - center,
            current_on_plane - center,
            AxisConstraint::None,
        );
        let stale_explicit_delta =
            same_current_2d.y.atan2(same_current_2d.x) - old_start_2d.y.atan2(old_start_2d.x);
        assert!(
            stale_explicit_delta.abs() > 0.5,
            "a stale explicit widget cursor would still cause the oblique first-frame jump"
        );
    }

    #[derive(Resource, Default)]
    struct AppliedSnapshotIds(Vec<ElementId>);

    #[derive(Clone)]
    struct TestPreviewSnapshot {
        element_id: ElementId,
    }

    impl AuthoredEntity for TestPreviewSnapshot {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }

        fn type_name(&self) -> &'static str {
            "test_preview"
        }

        fn element_id(&self) -> ElementId {
            self.element_id
        }

        fn label(&self) -> String {
            "Test Preview".to_string()
        }

        fn center(&self) -> Vec3 {
            Vec3::ZERO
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
            Vec::new()
        }

        fn set_property_json(
            &self,
            _property_name: &str,
            _value: &Value,
        ) -> Result<BoxedEntity, String> {
            Ok(self.clone().into())
        }

        fn handles(&self) -> Vec<HandleInfo> {
            Vec::new()
        }

        fn to_json(&self) -> Value {
            Value::Null
        }

        fn apply_to(&self, world: &mut World) {
            if let Some(mut applied) = world.get_resource_mut::<AppliedSnapshotIds>() {
                applied.0.push(self.element_id);
            }
        }

        fn remove_from(&self, _world: &mut World) {}

        fn draw_preview(&self, _gizmos: &mut Gizmos, _color: Color) {}

        fn sync_preview_entity(
            &self,
            world: &mut World,
            existing: Option<Entity>,
        ) -> Option<Entity> {
            if let Some(existing) = existing {
                return Some(existing);
            }
            Some(world.spawn((Preview, Name::new("test-preview"))).id())
        }

        fn cleanup_preview_entity(&self, world: &mut World, preview_entity: Entity) {
            let _ = world.despawn(preview_entity);
        }

        fn box_clone(&self) -> BoxedEntity {
            self.clone().into()
        }

        fn eq_snapshot(&self, other: &dyn AuthoredEntity) -> bool {
            other
                .as_any()
                .downcast_ref::<Self>()
                .map(|snapshot| snapshot.element_id == self.element_id)
                .unwrap_or(false)
        }
    }

    impl From<TestPreviewSnapshot> for BoxedEntity {
        fn from(snapshot: TestPreviewSnapshot) -> Self {
            BoxedEntity(Box::new(snapshot))
        }
    }

    #[derive(Clone)]
    struct TestRigidSnapshot {
        element_id: ElementId,
        parent: Option<ElementId>,
        translated_with_parent: bool,
    }

    impl Default for TestRigidSnapshot {
        fn default() -> Self {
            Self {
                element_id: ElementId(0),
                parent: None,
                translated_with_parent: false,
            }
        }
    }

    impl AuthoredEntity for TestRigidSnapshot {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }

        fn type_name(&self) -> &'static str {
            "test_rigid"
        }

        fn element_id(&self) -> ElementId {
            self.element_id
        }

        fn label(&self) -> String {
            "Test Rigid".to_string()
        }

        fn center(&self) -> Vec3 {
            Vec3::ZERO
        }

        fn translate_by(&self, _delta: Vec3) -> BoxedEntity {
            self.clone().into()
        }

        fn transform_parent(&self) -> Option<ElementId> {
            self.parent
        }

        fn translate_with_parent(&self, _delta: Vec3) -> BoxedEntity {
            let mut next = self.clone();
            next.translated_with_parent = true;
            next.into()
        }

        fn rotate_by(&self, _rotation: Quat) -> BoxedEntity {
            self.clone().into()
        }

        fn scale_by(&self, _factor: Vec3, _center: Vec3) -> BoxedEntity {
            self.clone().into()
        }

        fn property_fields(&self) -> Vec<PropertyFieldDef> {
            Vec::new()
        }

        fn set_property_json(
            &self,
            _property_name: &str,
            _value: &Value,
        ) -> Result<BoxedEntity, String> {
            Ok(self.clone().into())
        }

        fn handles(&self) -> Vec<HandleInfo> {
            Vec::new()
        }

        fn to_json(&self) -> Value {
            Value::Null
        }

        fn apply_to(&self, world: &mut World) {
            world
                .resource_mut::<AppliedSnapshotIds>()
                .0
                .push(self.element_id);
        }

        fn remove_from(&self, _world: &mut World) {}

        fn preview_transform(&self) -> Option<Transform> {
            Some(Transform::IDENTITY)
        }

        fn draw_preview(&self, _gizmos: &mut Gizmos, _color: Color) {}

        fn box_clone(&self) -> BoxedEntity {
            self.clone().into()
        }

        fn eq_snapshot(&self, other: &dyn AuthoredEntity) -> bool {
            other
                .as_any()
                .downcast_ref::<Self>()
                .map(|snapshot| snapshot.element_id == self.element_id)
                .unwrap_or(false)
        }
    }

    impl From<TestRigidSnapshot> for BoxedEntity {
        fn from(snapshot: TestRigidSnapshot) -> Self {
            BoxedEntity(Box::new(snapshot))
        }
    }

    fn transform_input_world(state: TransformState, keys: ButtonInput<KeyCode>) -> World {
        let mut world = World::new();
        world.insert_resource(InputOwnership::Modal(ModalKind::Transform));
        world.insert_resource(state);
        world.insert_resource(keys);
        world
    }

    fn press_key(key: KeyCode) -> ButtonInput<KeyCode> {
        let mut keys = ButtonInput::<KeyCode>::default();
        keys.press(key);
        keys
    }

    fn press_shift_key(key: KeyCode) -> ButtonInput<KeyCode> {
        let mut keys = ButtonInput::<KeyCode>::default();
        keys.press(KeyCode::ShiftLeft);
        keys.press(key);
        keys
    }

    fn assert_vec3_near(actual: Vec3, expected: Vec3) {
        assert!(
            actual.abs_diff_eq(expected, 0.0001),
            "expected {expected:?}, got {actual:?}"
        );
    }

    #[test]
    fn pending_mode_is_idle_for_visual_systems() {
        let mut state = TransformState::default();
        assert!(state.is_idle());
        assert!(!state.is_pending());

        // Set pending mode — should still be considered idle for visual systems
        state.pending_mode = Some(TransformMode::Rotating);
        assert!(
            state.is_idle(),
            "pending state should still be idle for visuals"
        );
        assert!(state.is_pending());

        // Active transform is not idle
        state.mode = TransformMode::Rotating;
        state.pending_mode = None;
        assert!(!state.is_idle());
        assert!(!state.is_pending());
    }

    #[test]
    fn pending_mode_switches_on_different_key() {
        let mut state = TransformState {
            pending_mode: Some(TransformMode::Rotating),
            ..Default::default()
        };

        // Switching to Scale should update pending_mode
        state.pending_mode = Some(TransformMode::Scaling);
        assert_eq!(state.pending_mode, Some(TransformMode::Scaling));
        assert!(state.is_idle());
    }

    #[test]
    fn menu_transform_waits_for_chrome_and_escape_does_not_exit_component() {
        let mut world = World::new();
        world.insert_resource(TransformState {
            pending_mode: Some(TransformMode::Rotating),
            ..Default::default()
        });
        world.insert_resource(InputOwnership::UiCapture);
        world.init_resource::<ButtonInput<KeyCode>>();
        world.init_resource::<ActiveTransformPreview>();
        world.init_resource::<StatusBarData>();
        activate_pending_transform(&mut world);
        assert_eq!(
            world.resource::<TransformState>().pending_mode,
            Some(TransformMode::Rotating)
        );
        world
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        activate_pending_transform(&mut world);
        assert!(!world.resource::<TransformState>().is_pending());
        assert!(
            !world
                .resource::<ButtonInput<KeyCode>>()
                .just_pressed(KeyCode::Escape),
            "the same Escape must not reach the later group-exit handler"
        );
    }

    #[test]
    fn clear_resets_pending_mode() {
        let mut state = TransformState {
            pending_mode: Some(TransformMode::Rotating),
            ..Default::default()
        };
        state.clear();
        assert!(state.is_idle());
        assert!(!state.is_pending());
        assert_eq!(state.pending_mode, None);
    }

    #[test]
    fn face_push_pull_numeric_input_preserves_native_order_and_layout_minus() {
        use bevy::input::keyboard::{Key, KeyboardInput};
        let mut world = transform_input_world(
            TransformState {
                mode: TransformMode::Moving,
                ..Default::default()
            },
            ButtonInput::default(),
        );
        world.init_resource::<Messages<KeyboardInput>>();
        for (code, text) in [
            (KeyCode::Slash, "-"),
            (KeyCode::Digit0, "0"),
            (KeyCode::Period, "."),
            (KeyCode::Digit4, "4"),
            (KeyCode::Digit0, "0"),
            (KeyCode::Digit0, "0"),
        ] {
            world
                .resource_mut::<Messages<KeyboardInput>>()
                .write(KeyboardInput {
                    key_code: code,
                    logical_key: Key::Character(text.into()),
                    state: bevy::input::ButtonState::Pressed,
                    text: Some(text.into()),
                    repeat: false,
                    window: Entity::PLACEHOLDER,
                });
        }
        // Winit may deliver input before the message buffers advance in First.
        world.resource_mut::<Messages<KeyboardInput>>().update();
        handle_transform_input(&mut world);
        assert_eq!(
            world.resource::<TransformState>().numeric_buffer.as_deref(),
            Some("-0.400")
        );
        handle_transform_input(&mut world);
        assert_eq!(
            world.resource::<TransformState>().numeric_buffer.as_deref(),
            Some("-0.400")
        );
    }

    #[test]
    fn axis_input_toggles_axes_and_shift_selects_exclusion_planes() {
        let mut world = transform_input_world(
            TransformState {
                mode: TransformMode::Moving,
                ..Default::default()
            },
            press_key(KeyCode::KeyX),
        );
        handle_transform_input(&mut world);
        assert_eq!(world.resource::<TransformState>().axis, AxisConstraint::X);

        let mut world = transform_input_world(
            TransformState {
                mode: TransformMode::Moving,
                axis: AxisConstraint::X,
                ..Default::default()
            },
            press_key(KeyCode::KeyX),
        );
        handle_transform_input(&mut world);
        assert_eq!(
            world.resource::<TransformState>().axis,
            AxisConstraint::None
        );

        let mut world = transform_input_world(
            TransformState {
                mode: TransformMode::Moving,
                ..Default::default()
            },
            press_shift_key(KeyCode::KeyX),
        );
        handle_transform_input(&mut world);
        assert_eq!(
            world.resource::<TransformState>().axis,
            AxisConstraint::PlaneYZ
        );
    }

    #[test]
    fn numeric_buffer_supports_negative_decimal_backspace_flow() {
        let mut buffer = None;
        push_minus(&mut buffer);
        push_numeric_char(&mut buffer, '2');
        push_numeric_char(&mut buffer, '.');
        push_numeric_char(&mut buffer, '5');
        assert_eq!(buffer.as_deref(), Some("-2.5"));

        pop_numeric_char(&mut buffer);
        assert_eq!(buffer.as_deref(), Some("-2."));
        pop_numeric_char(&mut buffer);
        assert_eq!(buffer.as_deref(), Some("-2"));
        pop_numeric_char(&mut buffer);
        assert_eq!(buffer, None);
    }

    #[test]
    fn move_constraints_keep_default_xz_plane_and_exact_axis_numeric_values() {
        assert_vec3_near(
            apply_move_constraint(Vec3::new(1.0, 2.0, 3.0), AxisConstraint::None),
            Vec3::new(1.0, 0.0, 3.0),
        );
        assert_vec3_near(
            apply_move_constraint(Vec3::new(1.0, 2.0, 3.0), AxisConstraint::PlaneYZ),
            Vec3::new(0.0, 2.0, 3.0),
        );
        assert_vec3_near(
            numeric_move_delta(AxisConstraint::X, Vec3::ZERO, -2.5),
            Vec3::new(-2.5, 0.0, 0.0),
        );
    }

    #[test]
    fn numeric_scale_factor_supports_uniform_axis_and_plane_constraints() {
        assert_vec3_near(
            numeric_scale_factor(AxisConstraint::None, 2.0),
            Vec3::splat(2.0),
        );
        assert_vec3_near(
            numeric_scale_factor(AxisConstraint::Y, 0.5),
            Vec3::new(1.0, 0.5, 1.0),
        );
        assert_vec3_near(
            numeric_scale_factor(AxisConstraint::PlaneXY, 1.5),
            Vec3::new(1.5, 1.5, 1.0),
        );
    }

    #[test]
    fn rotating_group_preview_updates_group_frame_about_pivot() {
        let group = GroupSnapshot {
            element_id: ElementId(10),
            name: "group".to_string(),
            member_ids: vec![ElementId(1)],
            frame: GroupFrame {
                translation: Vec3::new(10.0, 0.0, 0.0),
                rotation: Quat::IDENTITY,
            },
            linked_model: None,
            composite: None,
            cached_bounds: None,
        };

        let rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let updated = rotate_preview_snapshot(&group.into(), rotation, Vec3::ZERO);
        let updated = updated
            .0
            .as_any()
            .downcast_ref::<GroupSnapshot>()
            .expect("group preview should remain a group snapshot");

        assert_vec3_near(
            updated.frame.translation,
            rotation * Vec3::new(10.0, 0.0, 0.0),
        );
        assert!(updated.frame.rotation.abs_diff_eq(rotation, 1e-5));
    }

    #[test]
    fn selection_center_ignores_group_frame_snapshots() {
        let member: BoxedEntity = TestPreviewSnapshot {
            element_id: ElementId(1),
        }
        .into();
        let group: BoxedEntity = GroupSnapshot {
            element_id: ElementId(10),
            name: "group".to_string(),
            member_ids: vec![ElementId(1)],
            frame: GroupFrame::identity(),
            composite: None,
            linked_model: None,
            cached_bounds: Some(EntityBounds {
                min: Vec3::new(100.0, 0.0, 0.0),
                max: Vec3::new(100.0, 0.0, 0.0),
            }),
        }
        .into();

        let center =
            selection_center(&[(Entity::PLACEHOLDER, group), (Entity::PLACEHOLDER, member)])
                .expect("member snapshot should provide a center");

        assert_vec3_near(center, Vec3::ZERO);
    }

    #[test]
    fn non_rigid_preview_member_forces_single_snapshot_application_path() {
        let rigid_before: BoxedEntity = TestRigidSnapshot {
            element_id: ElementId(1),
            ..Default::default()
        }
        .into();
        let non_rigid_before: BoxedEntity = TestPreviewSnapshot {
            element_id: ElementId(2),
        }
        .into();
        let rigid_after: BoxedEntity = TestRigidSnapshot {
            element_id: ElementId(1),
            ..Default::default()
        }
        .into();
        let non_rigid_after: BoxedEntity = TestPreviewSnapshot {
            element_id: ElementId(2),
        }
        .into();

        let mut world = World::new();
        world.insert_resource(AppliedSnapshotIds::default());
        world.insert_resource(TransformState {
            initial_snapshots: vec![
                (Entity::PLACEHOLDER, rigid_before),
                (Entity::PLACEHOLDER, non_rigid_before),
            ],
            ..Default::default()
        });

        let after = vec![rigid_after, non_rigid_after];
        assert!(
            preview_requires_snapshot_application(&after),
            "a non-group authored snapshot without preview_transform must switch the whole preview to authored snapshot application"
        );

        apply_live_snapshot_preview(&mut world, &after);

        let applied = &world.resource::<AppliedSnapshotIds>().0;
        assert_eq!(
            applied,
            &vec![ElementId(1), ElementId(2)],
            "rigid and non-rigid members must be applied through the same preview path"
        );
    }

    #[test]
    fn leaving_live_snapshot_preview_restores_originals_before_rigid_preview() {
        let original_occurrence: BoxedEntity = TestRigidSnapshot {
            element_id: ElementId(1),
            ..Default::default()
        }
        .into();
        let original_dependent: BoxedEntity = TestPreviewSnapshot {
            element_id: ElementId(2),
        }
        .into();

        let mut world = World::new();
        world.insert_resource(AppliedSnapshotIds::default());
        world.insert_resource(TransformState {
            initial_snapshots: vec![(Entity::PLACEHOLDER, original_occurrence)],
            ..Default::default()
        });
        world.insert_resource(ActiveTransformPreview {
            live_snapshot_application: true,
            extra_originals: vec![original_dependent],
            ..Default::default()
        });

        restore_live_snapshot_preview_on_transition(&mut world, false);

        assert_eq!(
            world.resource::<AppliedSnapshotIds>().0,
            vec![ElementId(1), ElementId(2)],
            "switching to a rigid invalid-candidate preview must restore both the selected entity and every dependent snapshot touched by the previous live frame"
        );
    }

    #[test]
    fn group_frame_snapshots_do_not_force_full_snapshot_preview_by_themselves() {
        let group: BoxedEntity = GroupSnapshot {
            element_id: ElementId(10),
            name: "group".to_string(),
            member_ids: vec![ElementId(1)],
            frame: GroupFrame::identity(),
            composite: None,
            linked_model: None,
            cached_bounds: None,
        }
        .into();
        let rigid: BoxedEntity = TestRigidSnapshot {
            element_id: ElementId(1),
            ..Default::default()
        }
        .into();

        assert!(
            !preview_requires_snapshot_application(&[group, rigid]),
            "invisible group frame snapshots may be applied live without forcing all visible members off the transform preview path"
        );
    }

    #[test]
    fn preview_entities_are_reused_and_cleaned_up() {
        let mut world = World::new();
        world.insert_resource(TransformState::default());
        world.resource_mut::<TransformState>().initial_snapshots = vec![(
            Entity::PLACEHOLDER,
            TestPreviewSnapshot {
                element_id: ElementId(1),
            }
            .into(),
        )];

        let snapshots = vec![TestPreviewSnapshot {
            element_id: ElementId(1),
        }
        .into()];
        sync_preview_entities(&mut world, &snapshots);

        let preview_entity = world.resource::<TransformState>().preview_entities[0].1;
        assert!(world.entity(preview_entity).contains::<Preview>());

        sync_preview_entities(&mut world, &snapshots);
        let reused_entity = world.resource::<TransformState>().preview_entities[0].1;
        assert_eq!(reused_entity, preview_entity);

        cleanup_preview_entities(&mut world);
        assert!(world
            .resource::<TransformState>()
            .preview_entities
            .is_empty());
        assert!(!world.entities().contains(preview_entity));
    }

    #[test]
    fn scaling_rebases_on_mouse_press_instead_of_confirming() {
        let state = TransformState {
            mode: TransformMode::Scaling,
            ..Default::default()
        };
        let mut mouse_buttons = ButtonInput::<MouseButton>::default();
        let keys = ButtonInput::<KeyCode>::default();
        mouse_buttons.press(MouseButton::Left);

        assert!(should_rebase_scale_drag(&state, &mouse_buttons));
        assert!(!should_confirm_transform(&state, &mouse_buttons, &keys));
    }

    #[test]
    fn scaling_confirms_on_release_after_drag_is_armed() {
        let state = TransformState {
            mode: TransformMode::Scaling,
            confirm_on_release: true,
            ..Default::default()
        };
        let mut mouse_buttons = ButtonInput::<MouseButton>::default();
        let keys = ButtonInput::<KeyCode>::default();
        mouse_buttons.press(MouseButton::Left);
        mouse_buttons.release(MouseButton::Left);

        assert!(should_confirm_transform(&state, &mouse_buttons, &keys));
    }
}

#[cfg(test)]
mod lifecycle_tests;
