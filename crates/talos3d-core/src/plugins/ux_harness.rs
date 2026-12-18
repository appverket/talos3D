use std::collections::VecDeque;

mod trace;
pub use trace::{UxDragTrace, UxDragTraceSample};

use bevy::{
    ecs::{message::Messages, world::EntityRef},
    input::{
        keyboard::{Key, KeyCode, KeyboardInput},
        mouse::{MouseButton, MouseButtonInput, MouseMotion},
        ButtonState,
    },
    prelude::*,
    window::{CursorMoved, PrimaryWindow, WindowEvent},
};
use serde::{Deserialize, Serialize};

#[cfg(feature = "model-api")]
use rmcp::schemars::JsonSchema;

use crate::{
    authored_entity::EntityScope,
    capability_registry::CapabilityRegistry,
    plugins::{
        camera::OrbitCamera,
        cursor::cursor_window_position,
        egui_chrome::{ChromeInputCapture, EguiWantsInput, ViewportContextMenu},
        identity::ElementId,
        input_ownership::{InputOwnership, InputPhase},
        material_browser::MaterialsWindowState,
        tools::ActiveTool,
    },
};

pub struct UxHarnessPlugin;

impl Plugin for UxHarnessPlugin {
    fn build(&self, app: &mut App) {
        trace::install(app);
        app.add_message::<WindowEvent>()
            .init_resource::<UxHarnessState>()
            .add_systems(
                Update,
                process_ux_harness_step
                    .after(InputPhase::SyncOwnership)
                    .before(crate::plugins::cursor::CursorSystems::UpdateWorldPosition)
                    // Pointer/button/key edges are valid for one frame. Inject them
                    // before the earliest modal/viewport consumer so transform
                    // confirmation, handle hover/press, selection, and tools all
                    // see the same input.
                    .before(InputPhase::ModalInput)
                    .before(crate::plugins::selection::SelectionInputSystems::PointerEvents),
            );
    }
}

#[derive(Resource, Default)]
struct UxHarnessState {
    next_sequence: u64,
    completed_sequence: u64,
    steps: VecDeque<UxStep>,
    last_error: Option<String>,
}

#[derive(Debug, Clone)]
struct UxStep {
    sequence: u64,
    action: UxStepAction,
}

#[derive(Debug, Clone)]
enum UxStepAction {
    MovePointer(Vec2),
    MouseButton {
        position: Vec2,
        button: MouseButton,
        state: ButtonState,
    },
    Key {
        key_code: KeyCode,
        logical_key: Key,
        state: ButtonState,
    },
    /// Set the double-click pairing window for the frames of one gesture.
    SetDoubleClickWindow(f64),
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UxPointerMoveRequest {
    pub x: f32,
    pub y: f32,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UxClickRequest {
    pub x: f32,
    pub y: f32,
    #[serde(default)]
    pub button: Option<String>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UxMultiClickRequest {
    pub x: f32,
    pub y: f32,
    #[serde(default)]
    pub button: Option<String>,
    /// Number of press/release pairs; defaults to 2 (a double-click), max 5.
    #[serde(default)]
    pub count: Option<u32>,
    /// Widen the double-click pairing window (seconds) **for this gesture only**;
    /// the interactive default is restored on the frame after the last release.
    ///
    /// Injected input needs one frame per button edge, so on a build that ticks
    /// slowly the default 0.4 s window cannot be met and descent looks broken when
    /// it is not. The override is scoped because leaving it wide would make later
    /// ordinary single clicks pair into accidental double-clicks.
    #[serde(default)]
    pub pairing_window_seconds: Option<f64>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UxDragRequest {
    pub start: [f32; 2],
    pub end: [f32; 2],
    #[serde(default)]
    pub button: Option<String>,
    #[serde(default)]
    pub steps: Option<u32>,
    /// Record a bounded per-input candidate and render-present trace, returned
    /// by ux_observe. Timing starts at Bevy input injection, excluding HTTP.
    #[serde(default)]
    pub trace: bool,
    /// Hold one modifier across the gesture, including its activating press.
    #[serde(default)]
    pub modifier: Option<String>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UxPressKeyRequest {
    pub key_code: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UxInputResult {
    pub sequence: u64,
    pub queued_steps: usize,
    pub pending_steps: usize,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UxHarnessSnapshot {
    pub pending_steps: usize,
    pub completed_sequence: u64,
    pub last_error: Option<String>,
    pub input_ownership: String,
    pub chrome_pointer: bool,
    pub chrome_keyboard: bool,
    pub egui_pointer: bool,
    pub egui_keyboard: bool,
    pub viewport_context_menu_open: bool,
    pub materials_window_visible: bool,
    pub window: Option<UxWindowSnapshot>,
    pub cursor: Option<UxCursorSnapshot>,
    pub active_tool: Option<String>,
    pub selected_element_ids: Vec<u64>,
    /// Element ids of the group-edit stack, outermost first. Empty at root.
    ///
    /// Without this an automated UX test cannot tell "the double-click descended
    /// one level" from "the double-click did nothing but the click reselected the
    /// same aggregate" — both leave `selected_element_ids` unchanged. Progressive
    /// drill-down is only assertable once the active context is observable.
    pub group_edit_stack: Vec<u64>,
    /// Element ids of the occurrence-edit stack, outermost first.
    pub occurrence_edit_stack: Vec<u64>,
    /// Whether face editing is active (the leaf level of drill-down).
    pub face_edit_active: bool,
    pub entities: Vec<UxEntityProjection>,
    /// Exact candidate presented by the native transform path, if supported.
    #[serde(default)]
    pub active_edit_plan: Option<UxActiveEditPlan>,
    #[serde(default)]
    pub preview_error: Option<String>,
    #[serde(default)]
    pub drag_trace: Option<UxDragTrace>,
    /// Resolved viewport inference and semantic boundary owner during a gesture.
    #[serde(default)]
    pub inference: Option<UxInferenceSnapshot>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UxInferenceSnapshot {
    pub kind: String,
    pub raw_position: Option<[f32; 3]>,
    pub position: Option<[f32; 3]>,
    pub target: Option<[f32; 3]>,
    pub hovered_element_id: Option<u64>,
    pub boundary_owner: Option<u64>,
    pub boundary_target: Option<u64>,
    pub label: Option<String>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UxActiveEditPlan {
    pub plan_id: String,
    pub digest: String,
    pub base_model_revision: crate::plugins::history::ModelRevision,
    pub can_commit: bool,
    pub presentation: String,
    pub after_entity_ids: Vec<u64>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UxWindowSnapshot {
    pub width: f32,
    pub height: f32,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UxCursorSnapshot {
    pub window: [f32; 2],
    pub viewport: [f32; 2],
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UxEntityProjection {
    pub element_id: u64,
    pub entity_type: String,
    pub label: String,
    pub selected: bool,
    pub world_bounds: Option<UxBounds3>,
    pub screen_bounds: Option<UxRect>,
    pub screen_center: Option<[f32; 2]>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UxBounds3 {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UxRect {
    pub min: [f32; 2],
    pub max: [f32; 2],
}

pub fn enqueue_pointer_move(
    world: &mut World,
    request: UxPointerMoveRequest,
) -> Result<UxInputResult, String> {
    enqueue_steps(
        world,
        vec![UxStepAction::MovePointer(Vec2::new(request.x, request.y))],
    )
}

pub fn enqueue_click(world: &mut World, request: UxClickRequest) -> Result<UxInputResult, String> {
    let button = parse_mouse_button(request.button.as_deref())?;
    let position = Vec2::new(request.x, request.y);
    enqueue_steps(
        world,
        vec![
            UxStepAction::MovePointer(position),
            UxStepAction::MouseButton {
                position,
                button,
                state: ButtonState::Pressed,
            },
            UxStepAction::MouseButton {
                position,
                button,
                state: ButtonState::Released,
            },
        ],
    )
}

/// Queue N clicks at one position as a single gesture.
///
/// `ux_click` cannot express a double-click: each MCP round trip costs far more
/// wall-clock than `DOUBLE_CLICK_THRESHOLD_SECONDS`, so two separate calls always
/// read as two unrelated clicks and group descent can never be driven — or
/// regression-tested — from the live UX surface. Queuing both press/release pairs
/// in one request puts them on consecutive frames, which is what the gesture
/// actually requires.
pub fn enqueue_multi_click(
    world: &mut World,
    request: UxMultiClickRequest,
) -> Result<UxInputResult, String> {
    let button = parse_mouse_button(request.button.as_deref())?;
    if let Some(window_seconds) = request.pairing_window_seconds {
        if !(0.0..=30.0).contains(&window_seconds) {
            return Err("pairing_window_seconds must be between 0 and 30".to_string());
        }
    }
    let count = request.count.unwrap_or(2).clamp(1, 5);
    let position = Vec2::new(request.x, request.y);
    let mut actions = vec![UxStepAction::MovePointer(position)];
    if let Some(window_seconds) = request.pairing_window_seconds {
        actions.push(UxStepAction::SetDoubleClickWindow(window_seconds));
    }
    for _ in 0..count {
        actions.push(UxStepAction::MouseButton {
            position,
            button,
            state: ButtonState::Pressed,
        });
        actions.push(UxStepAction::MouseButton {
            position,
            button,
            state: ButtonState::Released,
        });
    }
    if request.pairing_window_seconds.is_some() {
        actions.push(UxStepAction::SetDoubleClickWindow(
            crate::plugins::selection::DEFAULT_DOUBLE_CLICK_THRESHOLD_SECONDS,
        ));
    }
    enqueue_steps(world, actions)
}

pub fn enqueue_drag(world: &mut World, request: UxDragRequest) -> Result<UxInputResult, String> {
    let button = parse_mouse_button(request.button.as_deref())?;
    let start = Vec2::new(request.start[0], request.start[1]);
    let end = Vec2::new(request.end[0], request.end[1]);
    let step_count = request.steps.unwrap_or(12).clamp(1, 120);
    let modifier = request
        .modifier
        .as_deref()
        .map(parse_key_code)
        .transpose()?;
    if modifier
        .as_ref()
        .is_some_and(|(_, key)| !matches!(key, Key::Alt | Key::Shift))
    {
        return Err("Supported drag modifiers are Alt and Shift".into());
    }
    let mut actions = Vec::new();
    if let Some((code, key)) = &modifier {
        actions.push(UxStepAction::Key {
            key_code: *code,
            logical_key: key.clone(),
            state: ButtonState::Pressed,
        });
    }
    actions.push(UxStepAction::MovePointer(start));
    actions.push(UxStepAction::MouseButton {
        position: start,
        button,
        state: ButtonState::Pressed,
    });
    for index in 1..=step_count {
        let t = index as f32 / step_count as f32;
        actions.push(UxStepAction::MovePointer(start.lerp(end, t)));
    }
    actions.push(UxStepAction::MouseButton {
        position: end,
        button,
        state: ButtonState::Released,
    });
    if let Some((code, key)) = modifier {
        actions.push(UxStepAction::Key {
            key_code: code,
            logical_key: key,
            state: ButtonState::Released,
        });
    }
    let result = enqueue_steps(world, actions)?;
    if request.trace {
        trace::begin(world, result.sequence);
    }
    Ok(result)
}

pub fn enqueue_press_key(
    world: &mut World,
    request: UxPressKeyRequest,
) -> Result<UxInputResult, String> {
    let (key_code, logical_key) = parse_key_code(&request.key_code)?;
    let press = |state| UxStepAction::Key {
        key_code,
        logical_key: logical_key.clone(),
        state,
    };
    let mut actions = vec![press(ButtonState::Pressed), press(ButtonState::Released)];
    if requires_shift(&logical_key) {
        // A shifted character reaches the app the way a real keyboard delivers
        // it: Shift down, the character (already carrying its case in
        // `logical_key`/`text`), Shift up. Modifier consumers such as the
        // egui modifier state therefore agree with the typed text.
        let shift = |state| UxStepAction::Key {
            key_code: KeyCode::ShiftLeft,
            logical_key: Key::Shift,
            state,
        };
        actions.insert(0, shift(ButtonState::Pressed));
        actions.push(shift(ButtonState::Released));
    }
    enqueue_steps(world, actions)
}

/// Whether typing this logical key on a US layout needs Shift held.
fn requires_shift(key: &Key) -> bool {
    let Key::Character(value) = key else {
        return false;
    };
    let mut chars = value.chars();
    match (chars.next(), chars.next()) {
        (Some(ch), None) => ch.is_ascii_uppercase() || shifted_symbol_base(ch).is_some(),
        _ => false,
    }
}

/// US-layout shifted symbols and the unshifted physical key that produces them.
fn shifted_symbol_base(ch: char) -> Option<char> {
    Some(match ch {
        '!' => '1',
        '@' => '2',
        '#' => '3',
        '$' => '4',
        '%' => '5',
        '^' => '6',
        '&' => '7',
        '(' => '9',
        ')' => '0',
        '_' => '-',
        '+' => '=',
        ':' => ';',
        '"' => '\'',
        '<' => ',',
        '>' => '.',
        '?' => '/',
        _ => return None,
    })
}

pub fn observe_ux(world: &mut World) -> Result<UxHarnessSnapshot, String> {
    let (pending_steps, completed_sequence, last_error) = world
        .get_resource::<UxHarnessState>()
        .map(|state| {
            (
                state.steps.len(),
                state.completed_sequence,
                state.last_error.clone(),
            )
        })
        .unwrap_or_default();
    let (window, cursor) = observe_window_cursor(world);
    let selected_element_ids = selected_element_ids(world);
    let entities = observe_entity_projections(world);

    Ok(UxHarnessSnapshot {
        pending_steps,
        completed_sequence,
        last_error,
        input_ownership: world
            .get_resource::<InputOwnership>()
            .map(|ownership| format!("{ownership:?}"))
            .unwrap_or_else(|| "Unavailable".to_string()),
        chrome_pointer: world
            .get_resource::<ChromeInputCapture>()
            .map(|capture| capture.wants_any_pointer_input())
            .unwrap_or(false),
        chrome_keyboard: world
            .get_resource::<ChromeInputCapture>()
            .map(|capture| capture.wants_any_keyboard_input())
            .unwrap_or(false),
        egui_pointer: world
            .get_resource::<EguiWantsInput>()
            .map(|wants| wants.wants_any_pointer_input())
            .unwrap_or(false),
        egui_keyboard: world
            .get_resource::<EguiWantsInput>()
            .map(|wants| wants.wants_any_keyboard_input())
            .unwrap_or(false),
        viewport_context_menu_open: world
            .get_resource::<ViewportContextMenu>()
            .map(|menu| menu.is_open())
            .unwrap_or(false),
        materials_window_visible: world
            .get_resource::<MaterialsWindowState>()
            .map(|state| state.visible)
            .unwrap_or(false),
        window,
        cursor,
        active_tool: active_tool(world),
        selected_element_ids,
        group_edit_stack: world
            .get_resource::<crate::plugins::modeling::group::GroupEditContext>()
            .map(|context| context.stack.iter().map(|id| id.0).collect())
            .unwrap_or_default(),
        occurrence_edit_stack: world
            .get_resource::<crate::plugins::selection::OccurrenceEditContext>()
            .map(|context| context.stack.iter().map(|id| id.0).collect())
            .unwrap_or_default(),
        face_edit_active: world
            .get_resource::<crate::plugins::face_edit::FaceEditContext>()
            .is_some_and(|context| context.is_active()),
        entities,
        active_edit_plan: world
            .get_resource::<crate::plugins::transform::ActiveTransformPreview>()
            .and_then(|active| {
                active.plan.as_ref().map(|plan| UxActiveEditPlan {
                    plan_id: plan.plan_id().0.clone(),
                    digest: plan.digest().into(),
                    base_model_revision: plan.base_model_revision().clone(),
                    can_commit: plan.can_commit(),
                    presentation: if active.live_snapshot_application {
                        "authored_snapshot_preview"
                    } else {
                        "rigid_transform_preview"
                    }
                    .into(),
                    after_entity_ids: plan
                        .after_snapshots()
                        .iter()
                        .map(|s| s.element_id().0)
                        .collect(),
                })
            }),
        preview_error: world
            .get_resource::<crate::plugins::transform::ActiveTransformPreview>()
            .and_then(|active| active.refusal.clone()),
        drag_trace: trace::observe(world),
        inference: world
            .get_resource::<crate::plugins::snap::SnapResult>()
            .map(|snap| {
                let binding = world
                    .get_resource::<crate::plugins::modeling::boundary_edit::BoundarySession>()
                    .and_then(|session| session.0.as_ref())
                    .map(|gesture| &gesture.binding);
                UxInferenceSnapshot {
                    kind: format!("{:?}", snap.kind),
                    raw_position: snap.raw_position.map(|p| p.to_array()),
                    position: snap.position.map(|p| p.to_array()),
                    target: snap.target.map(|p| p.to_array()),
                    hovered_element_id: world
                        .get_resource::<crate::plugins::cursor::CursorWorldPos>()
                        .and_then(|cursor| cursor.hovered_element_id)
                        .map(|id| id.0),
                    boundary_owner: binding.map(|binding| binding.owner.0),
                    boundary_target: binding.map(|binding| binding.target.0),
                    label: world
                        .get_resource::<crate::plugins::inference::InferenceEngine>()
                        .and_then(|engine| engine.best_label())
                        .map(str::to_string),
                }
            }),
    })
}

fn enqueue_steps(world: &mut World, actions: Vec<UxStepAction>) -> Result<UxInputResult, String> {
    if actions.is_empty() {
        return Err("No UX input steps requested".to_string());
    }
    let mut state = world.resource_mut::<UxHarnessState>();
    state.next_sequence += 1;
    let sequence = state.next_sequence;
    let queued_steps = actions.len();
    for action in actions {
        state.steps.push_back(UxStep { sequence, action });
    }
    Ok(UxInputResult {
        sequence,
        queued_steps,
        pending_steps: state.steps.len(),
    })
}

fn process_ux_harness_step(world: &mut World) {
    let Some(step) = pop_next_step(world) else {
        return;
    };
    trace::input(world, &step);
    let result = apply_step(world, &step.action);
    let mut state = world.resource_mut::<UxHarnessState>();
    state.completed_sequence = step.sequence;
    if let Err(error) = result {
        state.last_error = Some(error);
    }
    let steps_remaining = !state.steps.is_empty();
    if steps_remaining {
        request_harness_wake(world);
    }
}

/// Keep the event loop running while synthetic input is still queued.
///
/// One step is applied per `Update` because press/release edges are only visible
/// for the frame they arrive in. The app runs `WinitSettings::desktop_app()`, so
/// without an explicit wake the loop sleeps between steps and the queue drains at
/// the rate of unrelated MCP traffic instead of at frame rate. Multi-frame
/// gestures then fall apart: the two clicks of a double-click landed seconds
/// apart and never paired inside `DOUBLE_CLICK_THRESHOLD_SECONDS`, so group
/// descent could not be driven — or regression-tested — from this surface at all.
fn request_harness_wake(world: &mut World) {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(proxy) = world.get_resource::<bevy::winit::EventLoopProxyWrapper>() {
        let _ = proxy.send_event(bevy::winit::WinitUserEvent::WakeUp);
    }
}

fn pop_next_step(world: &mut World) -> Option<UxStep> {
    world
        .get_resource_mut::<UxHarnessState>()
        .and_then(|mut state| state.steps.pop_front())
}

fn apply_step(world: &mut World, action: &UxStepAction) -> Result<(), String> {
    match action {
        UxStepAction::SetDoubleClickWindow(seconds) => {
            world
                .resource_mut::<crate::plugins::selection::DoubleClickSettings>()
                .threshold_seconds = *seconds;
            Ok(())
        }
        UxStepAction::MovePointer(position) => move_pointer(world, *position),
        UxStepAction::MouseButton {
            position,
            button,
            state,
        } => {
            move_pointer(world, *position)?;
            let window = primary_window_entity(world)?;
            let event = MouseButtonInput {
                button: *button,
                state: *state,
                window,
            };
            world
                .resource_mut::<Messages<MouseButtonInput>>()
                .write(event);
            world
                .resource_mut::<Messages<WindowEvent>>()
                .write(WindowEvent::MouseButtonInput(event));
            let mut buttons = world.resource_mut::<ButtonInput<MouseButton>>();
            match state {
                ButtonState::Pressed => buttons.press(*button),
                ButtonState::Released => buttons.release(*button),
            }
            Ok(())
        }
        UxStepAction::Key {
            key_code,
            logical_key,
            state,
        } => {
            let window = primary_window_entity(world)?;
            world
                .resource_mut::<Messages<KeyboardInput>>()
                .write(KeyboardInput {
                    key_code: *key_code,
                    logical_key: logical_key.clone(),
                    state: *state,
                    text: match (logical_key, *state) {
                        (Key::Character(value), ButtonState::Pressed) => Some(value.clone()),
                        _ => None,
                    },
                    repeat: false,
                    window,
                });
            let mut keys = world.resource_mut::<ButtonInput<KeyCode>>();
            match state {
                ButtonState::Pressed => keys.press(*key_code),
                ButtonState::Released => keys.release(*key_code),
            }
            Ok(())
        }
    }
}

fn move_pointer(world: &mut World, position: Vec2) -> Result<(), String> {
    let (window_entity, previous) = {
        let mut window_query = world.query_filtered::<(Entity, &mut Window), With<PrimaryWindow>>();
        let (window_entity, mut window) = window_query
            .single_mut(world)
            .map_err(|_| "UX harness requires exactly one primary window".to_string())?;
        let previous = cursor_window_position(&window);
        window.set_cursor_position(Some(position));
        (window_entity, previous)
    };
    let event = CursorMoved {
        window: window_entity,
        position,
        delta: previous.map(|prev| position - prev),
    };
    world
        .resource_mut::<Messages<CursorMoved>>()
        .write(event.clone());
    world
        .resource_mut::<Messages<WindowEvent>>()
        .write(WindowEvent::CursorMoved(event));
    if let Some(previous) = previous {
        world
            .resource_mut::<Messages<MouseMotion>>()
            .write(MouseMotion {
                delta: position - previous,
            });
    }
    Ok(())
}

fn primary_window_entity(world: &mut World) -> Result<Entity, String> {
    let mut window_query = world.query_filtered::<Entity, With<PrimaryWindow>>();
    window_query
        .single(world)
        .map_err(|_| "UX harness requires exactly one primary window".to_string())
}

fn parse_mouse_button(value: Option<&str>) -> Result<MouseButton, String> {
    match value.unwrap_or("left").to_ascii_lowercase().as_str() {
        "left" => Ok(MouseButton::Left),
        "right" => Ok(MouseButton::Right),
        "middle" => Ok(MouseButton::Middle),
        other => Err(format!(
            "Unsupported mouse button '{other}'. Expected left, right, or middle."
        )),
    }
}

fn parse_key_code(value: &str) -> Result<(KeyCode, Key), String> {
    let normalized = if value == " " { value } else { value.trim() };
    if normalized == " " {
        return Ok((KeyCode::Space, Key::Space));
    }
    if normalized.len() == 1 {
        let ch = normalized
            .chars()
            .next()
            .expect("one-character key string has a char");
        // The logical key keeps the requested case: egui builds typed text from
        // it, so lowercasing here made capitals and shifted symbols unreachable.
        return key_code_for_character(ch)
            .map(|key_code| (key_code, Key::Character(ch.to_string().into())));
    }
    match normalized.to_ascii_lowercase().as_str() {
        value if value.starts_with("digit") && value.len() == 6 => {
            let ch = value.chars().last().unwrap();
            key_code_for_character(ch).map(|code| (code, Key::Character(ch.to_string().into())))
        }
        "alt" | "option" | "altleft" => Ok((KeyCode::AltLeft,Key::Alt)),
        "shift" => Ok((KeyCode::ShiftLeft,Key::Shift)),
        "period" => Ok((KeyCode::Period, Key::Character(".".into()))),
        "minus" => Ok((KeyCode::Minus, Key::Character("-".into()))),
        "tab" => Ok((KeyCode::Tab, Key::Tab)),
        "escape" | "esc" => Ok((KeyCode::Escape, Key::Escape)),
        "delete" | "del" => Ok((KeyCode::Delete, Key::Delete)),
        "backspace" => Ok((KeyCode::Backspace, Key::Backspace)),
        "enter" | "return" => Ok((KeyCode::Enter, Key::Enter)),
        "shiftleft" | "shift_left" | "leftshift" | "left_shift" => {
            Ok((KeyCode::ShiftLeft, Key::Shift))
        }
        "shiftright" | "shift_right" | "rightshift" | "right_shift" => {
            Ok((KeyCode::ShiftRight, Key::Shift))
        }
        value if value.starts_with("key") && value.len() == 4 => {
            let ch = value.chars().nth(3).expect("keyX has a char");
            key_code_for_letter(ch).map(|key_code| {
                (
                    key_code,
                    Key::Character(ch.to_ascii_lowercase().to_string().into()),
                )
            })
        }
        other => Err(format!(
            "Unsupported key_code '{other}'. Use a letter, KeyG-style name, Escape, Delete, Backspace, Enter, ShiftLeft, or ShiftRight."
        )),
    }
}

fn key_code_for_character(ch: char) -> Result<KeyCode, String> {
    match ch {
        '0' => Ok(KeyCode::Digit0),
        '1' => Ok(KeyCode::Digit1),
        '2' => Ok(KeyCode::Digit2),
        '3' => Ok(KeyCode::Digit3),
        '4' => Ok(KeyCode::Digit4),
        '5' => Ok(KeyCode::Digit5),
        '6' => Ok(KeyCode::Digit6),
        '7' => Ok(KeyCode::Digit7),
        '8' => Ok(KeyCode::Digit8),
        '9' => Ok(KeyCode::Digit9),
        '*' => Ok(KeyCode::NumpadMultiply),
        '/' => Ok(KeyCode::Slash),
        '.' => Ok(KeyCode::Period),
        '-' => Ok(KeyCode::Minus),
        ',' => Ok(KeyCode::Comma),
        '=' => Ok(KeyCode::Equal),
        ';' => Ok(KeyCode::Semicolon),
        '\'' => Ok(KeyCode::Quote),
        '\\' => Ok(KeyCode::Backslash),
        _ => match shifted_symbol_base(ch) {
            Some(base) => key_code_for_character(base),
            None => key_code_for_letter(ch),
        },
    }
}

fn key_code_for_letter(ch: char) -> Result<KeyCode, String> {
    match ch.to_ascii_lowercase() {
        'a' => Ok(KeyCode::KeyA),
        'b' => Ok(KeyCode::KeyB),
        'c' => Ok(KeyCode::KeyC),
        'd' => Ok(KeyCode::KeyD),
        'e' => Ok(KeyCode::KeyE),
        'f' => Ok(KeyCode::KeyF),
        'g' => Ok(KeyCode::KeyG),
        'h' => Ok(KeyCode::KeyH),
        'i' => Ok(KeyCode::KeyI),
        'j' => Ok(KeyCode::KeyJ),
        'k' => Ok(KeyCode::KeyK),
        'l' => Ok(KeyCode::KeyL),
        'm' => Ok(KeyCode::KeyM),
        'n' => Ok(KeyCode::KeyN),
        'o' => Ok(KeyCode::KeyO),
        'p' => Ok(KeyCode::KeyP),
        'q' => Ok(KeyCode::KeyQ),
        'r' => Ok(KeyCode::KeyR),
        's' => Ok(KeyCode::KeyS),
        't' => Ok(KeyCode::KeyT),
        'u' => Ok(KeyCode::KeyU),
        'v' => Ok(KeyCode::KeyV),
        'w' => Ok(KeyCode::KeyW),
        'x' => Ok(KeyCode::KeyX),
        'y' => Ok(KeyCode::KeyY),
        'z' => Ok(KeyCode::KeyZ),
        other => Err(format!("Unsupported letter key '{other}'.")),
    }
}

fn observe_window_cursor(
    world: &mut World,
) -> (Option<UxWindowSnapshot>, Option<UxCursorSnapshot>) {
    let mut window_query = world.query_filtered::<&Window, With<PrimaryWindow>>();
    let Ok(window) = window_query.single(world) else {
        return (None, None);
    };
    let window_snapshot = Some(UxWindowSnapshot {
        width: window.width(),
        height: window.height(),
    });
    let Some(window_cursor) = cursor_window_position(window) else {
        return (window_snapshot, None);
    };
    let viewport_cursor = viewport_position(world, window_cursor).unwrap_or(window_cursor);
    (
        window_snapshot,
        Some(UxCursorSnapshot {
            window: vec2_array(window_cursor),
            viewport: vec2_array(viewport_cursor),
        }),
    )
}

fn viewport_position(world: &mut World, window_position: Vec2) -> Option<Vec2> {
    let mut camera_query = world.query::<(&Camera, Option<&OrbitCamera>)>();
    camera_query
        .iter(world)
        .find(|(camera, orbit)| camera.is_active && orbit.is_some())
        .or_else(|| camera_query.iter(world).next())
        .map(|(camera, _)| match camera.logical_viewport_rect() {
            Some(rect) => window_position - rect.min,
            None => window_position,
        })
}

fn selected_element_ids(world: &mut World) -> Vec<u64> {
    let mut query = world.query_filtered::<&ElementId, With<crate::plugins::selection::Selected>>();
    let mut ids: Vec<u64> = query.iter(world).map(|id| id.0).collect();
    ids.sort_unstable();
    ids
}

fn active_tool(world: &World) -> Option<String> {
    world
        .get_resource::<State<ActiveTool>>()
        .map(|tool| format!("{:?}", tool.get()))
}

#[cfg(test)]
pub(crate) fn observe_entity_projections_for_test(world: &mut World) -> Vec<UxEntityProjection> {
    observe_entity_projections(world)
}

fn observe_entity_projections(world: &mut World) -> Vec<UxEntityProjection> {
    let camera = active_camera(world);
    let selected = selected_element_ids(world);
    let registry = world.resource::<CapabilityRegistry>();
    let mut query = world
        .try_query::<EntityRef>()
        .expect("EntityRef query should be available");
    let mut entries = Vec::new();

    for entity_ref in query.iter(world) {
        if !registry.is_user_facing_entity(world, entity_ref.id()) {
            continue;
        }
        let Some(snapshot) = registry.capture_snapshot(&entity_ref, world) else {
            continue;
        };
        if snapshot.scope() != EntityScope::AuthoredModel {
            continue;
        }
        let bounds = snapshot.bounds();
        let screen_bounds = camera.as_ref().and_then(|camera| {
            bounds.and_then(|bounds| project_bounds(bounds, &camera.0, &camera.1))
        });
        let screen_center = camera
            .as_ref()
            .and_then(|camera| project_world_point(snapshot.center(), &camera.0, &camera.1));
        let element_id = snapshot.element_id().0;
        entries.push(UxEntityProjection {
            element_id,
            entity_type: snapshot.type_name().to_string(),
            label: crate::plugins::entity_labels::snapshot_label(&entity_ref, &snapshot),
            selected: selected.contains(&element_id),
            world_bounds: bounds.map(bounds3),
            screen_bounds,
            screen_center,
        });
    }
    entries.sort_by_key(|entry| entry.element_id);
    entries
}

fn active_camera(world: &mut World) -> Option<(Camera, GlobalTransform)> {
    let mut camera_query = world.query::<(&Camera, &GlobalTransform, Option<&OrbitCamera>)>();
    camera_query
        .iter(world)
        .find(|(camera, _, orbit)| camera.is_active && orbit.is_some())
        .or_else(|| camera_query.iter(world).next())
        .map(|(camera, transform, _)| (camera.clone(), *transform))
}

fn project_bounds(
    bounds: crate::authored_entity::EntityBounds,
    camera: &Camera,
    camera_transform: &GlobalTransform,
) -> Option<UxRect> {
    let mut min = Vec2::splat(f32::INFINITY);
    let mut max = Vec2::splat(f32::NEG_INFINITY);
    let mut any = false;
    for corner in bounds.corners() {
        if let Some(point) = project_world_point(corner, camera, camera_transform) {
            min = min.min(Vec2::from(point));
            max = max.max(Vec2::from(point));
            any = true;
        }
    }
    any.then_some(UxRect {
        min: vec2_array(min),
        max: vec2_array(max),
    })
}

fn project_world_point(
    point: Vec3,
    camera: &Camera,
    camera_transform: &GlobalTransform,
) -> Option<[f32; 2]> {
    // `world_to_viewport` already offsets by `logical_viewport_rect().min`, so the
    // result is in the same window/render-target space as `cursor_window_position`
    // and as the coordinates `ux_click` accepts. Adding the origin again shifted
    // every reported projection away from the pixel that actually picks it.
    let screen = camera.world_to_viewport(camera_transform, point).ok()?;
    Some(vec2_array(screen))
}

fn bounds3(bounds: crate::authored_entity::EntityBounds) -> UxBounds3 {
    UxBounds3 {
        min: bounds.min.into(),
        max: bounds.max.into(),
    }
}

fn vec2_array(value: Vec2) -> [f32; 2] {
    [value.x, value.y]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Resource, Default)]
    struct HandlePhasePressObserved(bool);

    #[derive(Resource, Default)]
    struct ModalPhaseReleaseObserved(bool);

    fn observe_modal_phase_release(
        buttons: Res<ButtonInput<MouseButton>>,
        mut observed: ResMut<ModalPhaseReleaseObserved>,
    ) {
        observed.0 |= buttons.just_released(MouseButton::Left);
    }

    fn observe_handle_phase_press(
        buttons: Res<ButtonInput<MouseButton>>,
        mut observed: ResMut<HandlePhasePressObserved>,
    ) {
        observed.0 |= buttons.just_pressed(MouseButton::Left);
    }

    #[test]
    fn injected_press_reaches_handle_phase_in_the_same_frame() {
        let mut app = App::new();
        app.init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<Messages<CursorMoved>>()
            .init_resource::<Messages<MouseMotion>>()
            .init_resource::<Messages<MouseButtonInput>>()
            .init_resource::<HandlePhasePressObserved>()
            .init_resource::<ModalPhaseReleaseObserved>()
            .configure_sets(
                Update,
                (
                    InputPhase::SyncOwnership,
                    InputPhase::ModalInput,
                    InputPhase::HandleInput,
                    InputPhase::ToolInput,
                )
                    .chain(),
            )
            // Register the consumer before the harness to prove the explicit
            // phase edge, rather than relying on system insertion order.
            .add_systems(
                Update,
                observe_handle_phase_press.in_set(InputPhase::HandleInput),
            )
            .add_systems(
                Update,
                observe_modal_phase_release.in_set(InputPhase::ModalInput),
            )
            .add_plugins(UxHarnessPlugin);
        app.world_mut().spawn((Window::default(), PrimaryWindow));

        enqueue_click(
            app.world_mut(),
            UxClickRequest {
                x: 40.0,
                y: 60.0,
                button: None,
            },
        )
        .expect("click should enqueue");

        app.update(); // pointer move
        assert!(!app.world().resource::<HandlePhasePressObserved>().0);
        app.update(); // mouse press
        assert!(
            app.world().resource::<HandlePhasePressObserved>().0,
            "the one-frame press edge must be visible to handle consumers"
        );
        app.update(); // mouse release
        assert!(
            app.world().resource::<ModalPhaseReleaseObserved>().0,
            "the one-frame release edge must be visible to modal confirmation"
        );
    }

    /// Text exactly as egui derives it from keyboard messages: `bevy_egui`
    /// emits `Event::Text(logical_key)` for each pressed `Key::Character`.
    fn egui_text(events: &[KeyboardInput]) -> String {
        events
            .iter()
            .filter(|event| event.state.is_pressed())
            .filter_map(|event| match &event.logical_key {
                Key::Character(value) => Some(value.to_string()),
                Key::Space => Some(" ".into()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn typed_characters_keep_case_and_shifted_symbols() {
        let mut app = App::new();
        app.init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<Messages<KeyboardInput>>()
            .add_plugins(UxHarnessPlugin);
        app.world_mut().spawn((Window::default(), PrimaryWindow));
        let mut typed = String::new();
        let mut cursor = app
            .world()
            .resource::<Messages<KeyboardInput>>()
            .get_cursor();
        for ch in "Studio A_1 (B)".chars() {
            enqueue_press_key(
                app.world_mut(),
                UxPressKeyRequest {
                    key_code: ch.to_string(),
                },
            )
            .expect("character key should enqueue");
            let mut frames = 0;
            while !app.world().resource::<UxHarnessState>().steps.is_empty() && frames < 16 {
                app.update();
                let messages = app.world().resource::<Messages<KeyboardInput>>();
                let frame: Vec<KeyboardInput> = cursor.read(messages).cloned().collect();
                typed.push_str(&egui_text(&frame));
                frames += 1;
            }
        }
        assert_eq!(typed, "Studio A_1 (B)");
    }

    #[test]
    fn shifted_characters_are_resolved_to_physical_keys() {
        assert!(requires_shift(&Key::Character("S".into())));
        assert!(requires_shift(&Key::Character("(".into())));
        assert!(!requires_shift(&Key::Character("s".into())));
        assert!(!requires_shift(&Key::Character("1".into())));
        let (code, key) = parse_key_code("S").expect("parses");
        assert_eq!(code, KeyCode::KeyS);
        assert_eq!(key, Key::Character("S".into()));
        let (code, _) = parse_key_code("(").expect("parses");
        assert_eq!(code, KeyCode::Digit9);
    }
}
