use bevy::{
    camera::Projection,
    ecs::system::SystemParam,
    gizmos::config::{GizmoConfigGroup, GizmoConfigStore},
    prelude::*,
    window::PrimaryWindow,
};

use crate::{
    authored_entity::{BoxedEntity, EntityBounds, HandleKind},
    capability_registry::CapabilityRegistry,
    plugins::{
        camera::OrbitCamera,
        commands::ApplyEntityChangesCommand,
        cursor::{cursor_window_position, CursorWorldPos},
        face_edit::FaceEditContext,
        input_ownership::{InputOwnership, InputPhase},
        modeling::group::{compute_group_bounds_in_frame_from_world, GroupFrame, GroupMembers},
        scene_ray::PickApertures,
        selection::Selected,
        snap::SnapResult,
        tools::ActiveTool,
        transform::{
            start_transform_mode_with_options, AxisConstraint, PivotPoint, TransformMode,
            TransformStartOptions, TransformState, TransformVisualSystems,
        },
        ui::StatusBarData,
    },
};

#[cfg(feature = "perf-stats")]
use crate::plugins::perf_stats::{add_gizmo_line_count, PerfStats};

const HANDLE_SCREEN_DIAMETER_PX: f32 = 12.0;

const HANDLE_DRAG_THRESHOLD_PX: f32 = 6.0;
const HANDLE_MOVE_COLOR: Color = Color::srgb(0.95, 0.95, 0.95);
const HANDLE_SCALE_COLOR: Color = Color::srgb(1.0, 0.82, 0.28);
const HANDLE_ENDPOINT_COLOR: Color = Color::srgb(0.42, 0.92, 1.0);
const HANDLE_ROTATE_COLOR: Color = Color::srgb(0.45, 0.94, 0.55);
const HANDLE_PARAMETER_COLOR: Color = Color::srgb(1.0, 0.82, 0.28);
/// Yaw rotate grip: cyan, clearly distinct from white move spheres and gold scale cubes.
const HANDLE_ROTATE_GRIP_COLOR: Color = Color::srgb(0.30, 0.78, 1.0);
/// Vertical-lift grip: violet, so the "up" grip reads apart from the white corner grips.
const HANDLE_VERTICAL_COLOR: Color = Color::srgb(0.74, 0.55, 1.0);
/// Highlight applied to any hovered/grabbed grip. A fixed high-contrast colour (not a
/// brightness multiply) so it is visible even on the near-white move grips.
const HANDLE_HIGHLIGHT_COLOR: Color = Color::srgb(1.0, 0.85, 0.1);
/// Hovered/grabbed grips are drawn this much larger so the grab is obvious.
const HANDLE_HIGHLIGHT_SCALE: f32 = 1.6;
/// Preview colour for a candidate the shared edit planner refuses.
const HANDLE_REFUSED_COLOR: Color = Color::srgb(0.95, 0.2, 0.15);
const PIVOT_COLOR: Color = Color::srgb(0.96, 0.35, 0.8);
const ROTATE_RING_COLOR: Color = Color::srgb(0.42, 0.95, 0.58);
const ROTATE_RING_SEGMENTS: usize = 24;
const MOVE_HANDLE_HINT: &str =
    "Move (M): drag a grip or a point on an edge · X/Y/Z lock axis · Shift+X/Y/Z lock plane · type distance · Esc cancel";
const GUIDE_HANDLE_HINT: &str =
    "Drag the guide anchor to move · edit anchor/direction in Properties · Shift+G hides guides";
const COMBINED_HANDLE_HINT: &str =
    "Drag any grip to move · X/Y/Z lock axis · the top grip to lift · the ring grip to rotate · M/R/S to narrow";
const PLAN_HANDLE_HINT: &str =
    "Drag the item or a corner grip to move · drag the ring grip to rotate (Ctrl snaps 15°) · R rotate · M move";

/// Gizmo config group for the selection manipulator (corner/lift/rotate grips,
/// the yaw ring, and the pivot marker). Configured at startup with a strongly
/// negative `depth_bias` so the gizmo always draws ON TOP of the model — the
/// grips and the back of the ring stay visible and grabbable through the object,
/// the way SketchUp/Blender manipulators do.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct HandleGizmos;

pub struct HandlesPlugin;

impl Plugin for HandlesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<HandleContext>()
            .init_resource::<HandleInteractionState>()
            .init_resource::<PickApertures>()
            .init_gizmo_group::<HandleGizmos>()
            .add_systems(Startup, configure_handle_gizmos)
            .add_systems(
                Update,
                (
                    reset_handle_context_on_selection_change,
                    sync_handle_display_mode
                        .in_set(InputPhase::HandleInput)
                        .run_if(in_state(ActiveTool::Select)),
                    update_hovered_handle
                        .in_set(InputPhase::HandleInput)
                        .run_if(in_state(ActiveTool::Select)),
                    handle_handle_pointer_input
                        .in_set(InputPhase::HandleInput)
                        .run_if(in_state(ActiveTool::Select)),
                    update_property_handle_drag
                        .in_set(InputPhase::HandleInput)
                        .run_if(in_state(ActiveTool::Select)),
                    update_handle_status.run_if(in_state(ActiveTool::Select)),
                )
                    .chain(),
            )
            .add_systems(
                Update,
                (
                    draw_property_handle_preview
                        .after(TransformVisualSystems::PreviewDraw)
                        .run_if(in_state(ActiveTool::Select)),
                    draw_pivot_indicator
                        .after(TransformVisualSystems::PreviewDraw)
                        .run_if(in_state(ActiveTool::Select)),
                    draw_rotate_ring
                        .after(TransformVisualSystems::PreviewDraw)
                        .run_if(in_state(ActiveTool::Select)),
                    draw_selected_handles
                        .after(TransformVisualSystems::PreviewDraw)
                        .run_if(in_state(ActiveTool::Select)),
                ),
            );
    }
}

/// Draw the manipulator gizmo on top of the model. Runs once after the gizmo
/// plugin initialises. `depth_bias = -1.0` puts it in front of all depth, so the
/// grips and the far side of the yaw ring are never hidden behind the geometry.
fn configure_handle_gizmos(mut config_store: ResMut<GizmoConfigStore>) {
    let (config, _ext) = config_store.config_mut::<HandleGizmos>();
    config.depth_bias = -1.0;
}

pub fn arm_move_handles(world: &mut World) -> Result<(), String> {
    // This is an explicit command (including toolbar/menu clicks), not a raw
    // viewport gesture. UI capture may initiate it, but must not hide an
    // existing modal operation underneath the pointer's chrome ownership.
    if world.resource::<InputOwnership>().is_modal()
        || !world.resource::<TransformState>().is_idle()
        || world
            .resource::<HandleInteractionState>()
            .property_drag_active()
    {
        return Err("Input is owned by another system".to_string());
    }

    let has_selection = {
        let mut query = world.query_filtered::<Entity, With<Selected>>();
        query.iter(world).next().is_some()
    };
    if !has_selection {
        return Err("No selection to transform".to_string());
    }

    world.resource_mut::<HandleContext>().display_mode = HandleDisplayMode::Move;
    clear_pending_handle_press(world);
    world.resource_mut::<StatusBarData>().hint = MOVE_HANDLE_HINT.to_string();
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HandleDisplayMode {
    /// Unified SketchUp-style manipulator: move corner grips + a vertical-lift
    /// grip + a yaw rotate ring/grip shown together, so the user grabs different
    /// grips to move vs rotate without switching modes. Default on selection.
    #[default]
    Combined,
    Move,
    Scale,
    Rotate,
}

#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HandleContext {
    pub display_mode: HandleDisplayMode,
}

#[derive(Resource, Default)]
pub struct HandleInteractionState {
    hovered: Option<ResolvedHandle>,
    pressed: Option<PendingHandlePress>,
    property_drag: Option<PropertyHandleDrag>,
}

impl HandleInteractionState {
    pub fn is_busy(&self) -> bool {
        self.pressed.is_some() || self.property_drag.is_some()
    }

    pub fn captures_pointer(&self) -> bool {
        self.hovered.is_some() || self.pressed.is_some() || self.property_drag.is_some()
    }

    #[cfg(test)]
    pub(crate) fn clear_property_drag_for_test(&mut self) {
        self.property_drag = None;
    }

    pub fn property_drag_active(&self) -> bool {
        self.property_drag.is_some()
    }

    /// The live authored-handle drag, for the UX trace. It reports the same
    /// facts a transform drag does: the grab anchor, a stable candidate
    /// identity and digest, and the presented after-snapshot.
    pub(crate) fn property_drag_trace(&self) -> Option<PropertyDragTrace> {
        self.property_drag.as_ref().map(|drag| PropertyDragTrace {
            anchor: drag.anchor,
            handle_id: drag.handle_id.clone(),
            after: drag.current.clone(),
            refusal: drag.refusal.clone(),
        })
    }
}

/// Presented state of an authored-handle (property) drag.
#[derive(Debug, Clone)]
pub(crate) struct PropertyDragTrace {
    pub(crate) anchor: Vec3,
    pub(crate) handle_id: String,
    pub(crate) after: BoxedEntity,
    /// The shared planner's refusal of this candidate, if any.
    pub(crate) refusal: Option<String>,
}

impl PropertyDragTrace {
    /// Identity of the presented candidate: element, handle and content digest.
    pub(crate) fn identity(&self) -> (String, String) {
        let digest = blake3::hash(self.after.to_json().to_string().as_bytes())
            .to_hex()
            .to_string();
        (
            format!(
                "property-drag:{}:{}:{}",
                self.after.element_id().0,
                self.handle_id,
                &digest[..16]
            ),
            digest,
        )
    }
}

#[derive(Clone)]
struct ResolvedHandle {
    entity: Entity,
    id: String,
    label: String,
    position: Vec3,
    render_style: HandleRenderStyle,
    interaction: HandleInteraction,
    screen_position: Vec2,
}

impl ResolvedHandle {
    fn matches(&self, entity: Entity, handle_id: &str) -> bool {
        self.entity == entity && self.id == handle_id
    }
}

#[derive(Clone)]
struct PendingHandlePress {
    handle: ResolvedHandle,
    pressed_cursor_screen: Vec2,
}

#[derive(Clone, Copy)]
enum HandleRenderStyle {
    Move,
    Scale,
    Rotate,
    /// Yaw rotate grip on the combined gizmo's ring (cyan diamond).
    RotateGrip,
    /// Vertical-lift grip on the combined gizmo (violet sphere above the box).
    VerticalLift,
    Vertex,
    Center,
    Control,
    Parameter,
}

#[derive(Clone)]
enum HandleInteraction {
    Authored {
        handle_id: String,
    },
    Transform {
        mode: TransformMode,
        axis: AxisConstraint,
        pivot_override: Option<Vec3>,
    },
}

#[derive(Clone)]
struct PropertyHandleDrag {
    label: String,
    before: BoxedEntity,
    current: BoxedEntity,
    handle_id: String,
    /// World grab point; anchors the drag plane when no ground hit exists.
    anchor: Vec3,
    /// Why the shared edit planner refuses the presented candidate, if it does.
    refusal: Option<String>,
    /// The candidate `refusal` was computed for; planning reruns only on change.
    validated: Option<BoxedEntity>,
    preview_entity: Option<Entity>,
}

#[derive(SystemParam)]
struct HandleViewportQuery<'w, 's> {
    window_query: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
    camera_query: Query<
        'w,
        's,
        (
            &'static Camera,
            &'static GlobalTransform,
            &'static Projection,
        ),
        With<OrbitCamera>,
    >,
}

#[derive(SystemParam)]
struct RotateRingContext<'w, 's> {
    selected_query: Query<'w, 's, Entity, With<Selected>>,
    registry: Res<'w, CapabilityRegistry>,
    handle_context: Res<'w, HandleContext>,
    transform_state: Res<'w, TransformState>,
    pivot_point: Res<'w, PivotPoint>,
    viewport: HandleViewportQuery<'w, 's>,
}

#[derive(SystemParam)]
struct SelectedHandleContext<'w, 's> {
    selected_query: Query<'w, 's, Entity, With<Selected>>,
    registry: Res<'w, CapabilityRegistry>,
    handle_context: Res<'w, HandleContext>,
    pivot_point: Res<'w, PivotPoint>,
    ownership: Res<'w, InputOwnership>,
    viewport: HandleViewportQuery<'w, 's>,
    handle_state: Res<'w, HandleInteractionState>,
}

#[derive(SystemParam)]
struct HoverHandleContext<'w, 's> {
    selected_query: Query<'w, 's, Entity, With<Selected>>,
    registry: Res<'w, CapabilityRegistry>,
    handle_context: Res<'w, HandleContext>,
    pivot_point: Res<'w, PivotPoint>,
    ownership: Res<'w, InputOwnership>,
    face_edit_context: Res<'w, FaceEditContext>,
    viewport: HandleViewportQuery<'w, 's>,
    handle_state: Res<'w, HandleInteractionState>,
    apertures: Res<'w, PickApertures>,
}

impl HandleViewportQuery<'_, '_> {
    fn first_camera(&self) -> Option<(&Camera, &GlobalTransform, &Projection)> {
        self.camera_query.iter().next()
    }

    fn cursor_and_camera(&self) -> Option<(Vec2, &Camera, &GlobalTransform, &Projection)> {
        let window = self.window_query.single().ok()?;
        let cursor_position = cursor_window_position(window)?;
        let (camera, camera_transform, projection) = self.camera_query.iter().next()?;
        Some((cursor_position, camera, camera_transform, projection))
    }
}

fn reset_handle_context_on_selection_change(
    mut commands: Commands,
    added_selection: Query<(), Added<Selected>>,
    mut removed_selection: RemovedComponents<Selected>,
    mut handle_context: ResMut<HandleContext>,
    mut handle_state: ResMut<HandleInteractionState>,
    mut pivot_point: ResMut<PivotPoint>,
) {
    if added_selection.is_empty() && removed_selection.read().next().is_none() {
        return;
    }

    if let Some(drag) = handle_state.property_drag.take() {
        if let Some(preview_entity) = drag.preview_entity {
            commands.entity(preview_entity).despawn();
        }
    }
    handle_state.hovered = None;
    handle_state.pressed = None;
    handle_context.display_mode = HandleDisplayMode::Combined;
    pivot_point.position = None;
}

fn sync_handle_display_mode(
    keys: Res<ButtonInput<KeyCode>>,
    transform_state: Res<TransformState>,
    face_edit_context: Res<FaceEditContext>,
    mut handle_context: ResMut<HandleContext>,
) {
    // Allow mode switching in idle or pending state
    if transform_state.mode != TransformMode::Idle {
        return;
    }

    // Don't respond to G/S/R when a modifier key is held (Cmd+G = Group, etc.)
    let has_modifier = keys.pressed(KeyCode::SuperLeft)
        || keys.pressed(KeyCode::SuperRight)
        || keys.pressed(KeyCode::ControlLeft)
        || keys.pressed(KeyCode::ControlRight)
        || keys.pressed(KeyCode::AltLeft)
        || keys.pressed(KeyCode::AltRight);
    if has_modifier {
        return;
    }

    // In face edit mode, G is reserved for push/pull — don't switch handle mode
    let face_editing = face_edit_context.is_active();

    if keys.just_pressed(KeyCode::KeyM) && !face_editing {
        handle_context.display_mode = HandleDisplayMode::Move;
    } else if keys.just_pressed(KeyCode::KeyS) {
        handle_context.display_mode = HandleDisplayMode::Scale;
    } else if keys.just_pressed(KeyCode::KeyR) {
        handle_context.display_mode = HandleDisplayMode::Rotate;
    }
}

fn update_hovered_handle(world: &World, mut commands: Commands, hover_handles: HoverHandleContext) {
    // Compute only the hovered handle, then update ONLY that field. This system
    // previously rebuilt and `insert_resource`'d the whole HandleInteractionState
    // from a stale read every frame, which clobbered the `pressed` field that the
    // (separately scheduled) press handler sets — so a pending press never survived
    // to the next frame and a handle drag could never start.
    let new_hovered: Option<ResolvedHandle> = if !hover_handles.ownership.is_idle()
        || hover_handles.face_edit_context.is_active()
        || hover_handles.handle_state.property_drag.is_some()
    {
        None
    } else if let Some((cursor_position, camera, camera_transform, _projection)) =
        hover_handles.viewport.cursor_and_camera()
    {
        selected_resolved_handles(
            world,
            &hover_handles.selected_query,
            &hover_handles.registry,
            camera,
            camera_transform,
            hover_handles.handle_context.display_mode,
            hover_handles.pivot_point.position,
        )
        .into_iter()
        .pipe_nearest(cursor_position, hover_handles.apertures.handle_px)
        .or_else(|| inferred_move_handle(world, camera, camera_transform, cursor_position))
    } else {
        None
    };

    commands.queue(move |world: &mut World| {
        world.resource_mut::<HandleInteractionState>().hovered = new_hovered;
    });
}

/// Screen-distance quantum for grip picking. Grips drawn at the same place
/// (a wall endpoint and the aggregate corner grips behind it) differ only by
/// projection float noise; anything closer than this counts as a tie.
const GRIP_TIE_PX: f32 = 0.5;

/// Deterministic grip pick. Nearest grip within `aperture` wins; grips within
/// [`GRIP_TIE_PX`] of each other tie, and a tie goes to the authored grip (an
/// endpoint with its own drag, or a Center grip) over an aggregate transform
/// corner. Remaining ties keep list order, so the result never depends on
/// float noise.
trait NearestHandle: Iterator<Item = ResolvedHandle> + Sized {
    fn pipe_nearest(self, pointer: Vec2, aperture: f32) -> Option<ResolvedHandle> {
        let candidates: Vec<(f32, ResolvedHandle)> = self
            .filter_map(|handle| {
                let distance = handle.screen_position.distance(pointer);
                (distance <= aperture).then_some((distance, handle))
            })
            .collect();
        let nearest = candidates.iter().map(|(d, _)| *d).min_by(f32::total_cmp)?;
        candidates
            .into_iter()
            .filter(|(distance, _)| *distance <= nearest + GRIP_TIE_PX)
            .min_by(|(ld, left), (rd, right)| {
                let rank = |handle: &ResolvedHandle| {
                    !matches!(handle.interaction, HandleInteraction::Authored { .. })
                };
                rank(left).cmp(&rank(right)).then(ld.total_cmp(rd))
            })
            .map(|(_, handle)| handle)
    }
}

impl<I: Iterator<Item = ResolvedHandle>> NearestHandle for I {}

fn inferred_move_handle(
    world: &World,
    camera: &Camera,
    transform: &GlobalTransform,
    pointer: Vec2,
) -> Option<ResolvedHandle> {
    let (entity, position) = world
        .get_resource::<crate::plugins::inference::InferenceEngine>()?
        .move_anchor?;
    let screen_position = camera.world_to_viewport(transform, position).ok()?;
    if screen_position.distance(pointer) > world.resource::<PickApertures>().handle_px {
        return None;
    }
    Some(ResolvedHandle {
        entity,
        id: "inferred_move_anchor".into(),
        label: "Move from this point".into(),
        position,
        screen_position,
        render_style: HandleRenderStyle::Move,
        interaction: HandleInteraction::Transform {
            mode: TransformMode::Moving,
            axis: AxisConstraint::None,
            pivot_override: None,
        },
    })
}

fn pick_handle_at_press(world: &mut World, position: Vec2) -> Option<ResolvedHandle> {
    // Resolve at most the selected grips, once per press. No scene ray-cast or
    // new per-frame geometry traversal is introduced.
    let mut params = bevy::ecs::system::SystemState::<HoverHandleContext>::new(world);
    let context = params.get(world).ok()?;
    if context.face_edit_context.is_active() {
        return None;
    }
    let (camera, transform, _) = context.viewport.first_camera()?;
    selected_resolved_handles(
        world,
        &context.selected_query,
        &context.registry,
        camera,
        transform,
        context.handle_context.display_mode,
        context.pivot_point.position,
    )
    .into_iter()
    .pipe_nearest(position, context.apertures.handle_px)
    .or_else(|| inferred_move_handle(world, camera, transform, position))
    .or_else(|| plan_symbol_move_handle(world, position))
}

/// In Floor Plan view a selected item is drawn by its plan symbol. Pressing
/// anywhere on that symbol grabs the item to move it in the plan, the way a
/// drawing is moved on paper; a press elsewhere still box-selects.
fn plan_symbol_move_handle(world: &World, pointer: Vec2) -> Option<ResolvedHandle> {
    let ray = crate::plugins::selection::viewport_pick_ray(world, pointer)?;
    let (entity, distance) = crate::plugins::drafting::plan_symbol_hit(world, ray)?;
    world.get::<Selected>(entity)?;
    Some(ResolvedHandle {
        entity,
        id: "plan_symbol_move".into(),
        label: "Move".into(),
        position: ray.get_point(distance),
        screen_position: pointer,
        render_style: HandleRenderStyle::Move,
        interaction: HandleInteraction::Transform {
            mode: TransformMode::Moving,
            axis: AxisConstraint::None,
            pivot_override: None,
        },
    })
}

pub(crate) fn handle_handle_pointer_input(world: &mut World) {
    if !world.resource::<InputOwnership>().is_idle() {
        clear_pending_handle_press(world);
        return;
    }

    if world
        .resource::<HandleInteractionState>()
        .property_drag
        .is_some()
    {
        return;
    }

    let press_position = crate::plugins::selection::primary_press_position(world);
    let pressed_handle = press_position.and_then(|position| pick_handle_at_press(world, position));
    let (left_pressed, left_released, cursor_screen, hovered_handle) = {
        let mouse_buttons = world.resource::<ButtonInput<MouseButton>>();
        let left_pressed =
            press_position.is_some() || mouse_buttons.just_pressed(MouseButton::Left);
        let left_released = mouse_buttons.just_released(MouseButton::Left);
        let cursor_screen = current_cursor_screen(world);
        let hovered_handle = if press_position.is_some() {
            pressed_handle
        } else {
            world.resource::<HandleInteractionState>().hovered.clone()
        };
        (left_pressed, left_released, cursor_screen, hovered_handle)
    };

    // Native window edges and ButtonInput can deliver the same press in
    // successive updates. Keep the point actually indicated on mouse-down.
    if left_pressed && world.resource::<HandleInteractionState>().pressed.is_none() {
        world.resource_mut::<HandleInteractionState>().pressed =
            hovered_handle.map(|handle| PendingHandlePress {
                handle,
                pressed_cursor_screen: press_position.or(cursor_screen).unwrap_or(Vec2::ZERO),
            });
        if world.resource::<HandleInteractionState>().pressed.is_some() {
            crate::plugins::selection::consume_primary_pointer_gesture(world);
        }
    }

    let Some(pending) = world.resource::<HandleInteractionState>().pressed.clone() else {
        return;
    };

    let Some(cursor_screen) = cursor_screen else {
        return;
    };

    if cursor_screen.distance(pending.pressed_cursor_screen) >= HANDLE_DRAG_THRESHOLD_PX {
        begin_handle_drag(world, pending);
        world.resource_mut::<HandleInteractionState>().pressed = None;
        return;
    }

    if left_released {
        world.resource_mut::<PivotPoint>().position = Some(pending.handle.position);
        world.resource_mut::<HandleInteractionState>().pressed = None;
    }
}

fn begin_handle_drag(world: &mut World, pending: PendingHandlePress) {
    // A front view need not intersect the ground plane to start a drag: the
    // manipulator falls back to a plane through the grab point.
    let cursor_world = handle_drag_cursor(world, pending.handle.position).or_else(|| {
        matches!(
            pending.handle.interaction,
            HandleInteraction::Transform { .. }
        )
        .then_some(pending.handle.position)
    });
    let Some(cursor_world) = cursor_world else {
        return;
    };
    let display_mode = world.resource::<HandleContext>().display_mode;

    // Capture geometry only when an authored drag starts. Transform grips carry
    // identity and position, never a mesh copy for every vertex on every frame.
    let authored_snapshot = if matches!(
        pending.handle.interaction,
        HandleInteraction::Authored { .. }
    ) {
        world
            .get_entity(pending.handle.entity)
            .ok()
            .and_then(|entity_ref| {
                world
                    .resource::<CapabilityRegistry>()
                    .capture_snapshot(&entity_ref, world)
            })
    } else {
        None
    };
    if let (HandleInteraction::Authored { handle_id }, Some(snapshot)) =
        (&pending.handle.interaction, authored_snapshot.as_ref())
    {
        if let Some(after) = snapshot.drag_handle(handle_id, cursor_world) {
            let mut preview_entity = None;
            preview_entity = after.sync_preview_entity(world, preview_entity);
            world.resource_mut::<HandleInteractionState>().property_drag =
                Some(PropertyHandleDrag {
                    label: pending.handle.label.clone(),
                    before: snapshot.clone(),
                    current: after,
                    handle_id: handle_id.clone(),
                    anchor: pending.handle.position,
                    refusal: None,
                    validated: None,
                    preview_entity,
                });
            return;
        }
    }

    let start_result = match pending.handle.interaction.clone() {
        HandleInteraction::Transform {
            mode,
            axis,
            pivot_override,
        } => start_transform_mode_with_options(
            world,
            mode,
            TransformStartOptions {
                axis,
                initial_cursor: transform_handle_initial_cursor(
                    mode,
                    pending.handle.position,
                    Some(cursor_world),
                ),
                pivot_override,
                confirm_on_release: true,
            },
        ),
        // Combined is the default Select-tool manipulator, so a displayed grip
        // must move exactly as it does once Move is armed (M). A Vertex grip
        // reaches here only when the entity has no property drag for it (for
        // example a box corner), and then it grabs the whole selection like the
        // aggregate corner grip drawn at the same place.
        HandleInteraction::Authored { .. } => match display_mode {
            HandleDisplayMode::Move | HandleDisplayMode::Combined
                if matches!(
                    pending.handle.render_style,
                    HandleRenderStyle::Center | HandleRenderStyle::Vertex
                ) =>
            {
                start_transform_mode_with_options(
                    world,
                    TransformMode::Moving,
                    TransformStartOptions {
                        initial_cursor: transform_handle_initial_cursor(
                            TransformMode::Moving,
                            pending.handle.position,
                            Some(cursor_world),
                        ),
                        confirm_on_release: true,
                        ..default()
                    },
                )
            }
            HandleDisplayMode::Rotate
                if matches!(pending.handle.render_style, HandleRenderStyle::Center) =>
            {
                start_transform_mode_with_options(
                    world,
                    TransformMode::Rotating,
                    TransformStartOptions {
                        initial_cursor: Some(cursor_world),
                        confirm_on_release: true,
                        ..default()
                    },
                )
            }
            HandleDisplayMode::Scale
                if matches!(pending.handle.render_style, HandleRenderStyle::Vertex) =>
            {
                start_transform_mode_with_options(
                    world,
                    TransformMode::Scaling,
                    TransformStartOptions {
                        initial_cursor: transform_handle_initial_cursor(
                            TransformMode::Scaling,
                            pending.handle.position,
                            Some(cursor_world),
                        ),
                        pivot_override: Some(mirrored_pivot(
                            authored_snapshot
                                .as_ref()
                                .map(|snapshot| snapshot.center())
                                .unwrap_or(pending.handle.position),
                            pending.handle.position,
                        )),
                        confirm_on_release: true,
                        ..default()
                    },
                )
            }
            _ => {
                world.resource_mut::<PivotPoint>().position = Some(pending.handle.position);
                return;
            }
        },
    };

    if let Err(reason) = &start_result {
        // Never fail silently: a grip that cannot start says why.
        if let Some(mut status) = world.get_resource_mut::<StatusBarData>() {
            status.hint = format!("Cannot drag {}: {reason}", pending.handle.label);
        }
        world.resource_mut::<PivotPoint>().position = Some(pending.handle.position);
    }
}

/// Installs a presented authored-handle drag, for trace tests.
#[cfg(test)]
pub(crate) fn set_property_drag_for_test(
    world: &mut World,
    before: BoxedEntity,
    current: BoxedEntity,
    handle_id: &str,
    anchor: Vec3,
) {
    world.resource_mut::<HandleInteractionState>().property_drag = Some(PropertyHandleDrag {
        label: "test".into(),
        before,
        current,
        handle_id: handle_id.into(),
        anchor,
        refusal: None,
        validated: None,
        preview_entity: None,
    });
}

/// Which grip family [`begin_grip_drag_for_test`] presses.
#[cfg(test)]
#[derive(Debug, Clone, Copy)]
pub(crate) enum TestGrip {
    /// Aggregate transform Move corner.
    MoveCorner,
    /// Authored Center grip (for example a wall's), which starts a Move in
    /// Move display mode.
    AuthoredCenter,
}

/// Starts a drag exactly as a pressed grip does, for tests that must exercise
/// the presentation path through the real begin/update/confirm systems rather
/// than a hand-built `TransformState`.
#[cfg(test)]
pub(crate) fn begin_grip_drag_for_test(
    world: &mut World,
    entity: Entity,
    position: Vec3,
    grip: TestGrip,
) {
    let (render_style, interaction) = match grip {
        TestGrip::MoveCorner => (
            HandleRenderStyle::Move,
            HandleInteraction::Transform {
                mode: TransformMode::Moving,
                axis: AxisConstraint::None,
                pivot_override: None,
            },
        ),
        TestGrip::AuthoredCenter => (
            HandleRenderStyle::Center,
            HandleInteraction::Authored {
                handle_id: "center".into(),
            },
        ),
    };
    begin_handle_drag(
        world,
        PendingHandlePress {
            handle: ResolvedHandle {
                entity,
                id: "grip_test".into(),
                label: "Move".into(),
                position,
                screen_position: Vec2::ZERO,
                render_style,
                interaction,
            },
            pressed_cursor_screen: Vec2::ZERO,
        },
    );
}

fn transform_handle_initial_cursor(
    mode: TransformMode,
    handle_position: Vec3,
    fallback_cursor: Option<Vec3>,
) -> Option<Vec3> {
    match mode {
        TransformMode::Moving | TransformMode::Scaling => Some(handle_position),
        TransformMode::Rotating | TransformMode::Idle => fallback_cursor,
    }
}

/// Plans the presented candidate through the same entry the commit uses
/// ([`prepare_entity_changes`]) so a refusal is shown while dragging, not
/// discovered at release. Runs only when the candidate changed.
fn validate_property_drag(world: &mut World, drag: &mut PropertyHandleDrag) {
    if drag.validated.as_ref() == Some(&drag.current) {
        return;
    }
    drag.validated = Some(drag.current.clone());
    drag.refusal = crate::plugins::commands::prepare_entity_changes(
        world,
        ApplyEntityChangesCommand {
            label: "Drag handle",
            before: vec![drag.before.clone()],
            after: vec![drag.current.clone()],
        },
    )
    .err();
    if let (Some(reason), Some(mut status)) =
        (&drag.refusal, world.get_resource_mut::<StatusBarData>())
    {
        status.hint = format!("Cannot {}: {reason}", drag.label.to_lowercase());
    }
}

fn update_property_handle_drag(world: &mut World) {
    let Some(mut drag) = take_property_handle_drag(world) else {
        return;
    };

    let cancel = world
        .resource::<ButtonInput<KeyCode>>()
        .just_pressed(KeyCode::Escape);
    if cancel {
        cleanup_property_drag_preview(world, &mut drag);
        return;
    }

    if let Some(cursor_world) = handle_drag_cursor(world, drag.anchor) {
        if let Some(after) = drag.before.drag_handle(&drag.handle_id, cursor_world) {
            drag.current = after;
        }
    }

    drag.preview_entity = drag
        .current
        .sync_preview_entity(world, drag.preview_entity.take());
    validate_property_drag(world, &mut drag);

    let confirm = {
        let mouse_buttons = world.resource::<ButtonInput<MouseButton>>();
        let keys = world.resource::<ButtonInput<KeyCode>>();
        // A quick drag may cross the threshold after the release event's
        // frame. The button's current state still proves the gesture ended.
        !mouse_buttons.pressed(MouseButton::Left)
            || keys.just_pressed(KeyCode::Enter)
            || keys.just_pressed(KeyCode::NumpadEnter)
    };

    if confirm {
        if let Some(reason) = drag.refusal.clone() {
            // The same planner refuses here as on the command/MCP route; the
            // gesture ends with no edit and a visible reason.
            if let Some(mut status) = world.get_resource_mut::<StatusBarData>() {
                status.set_feedback(format!("{} refused: {reason}", drag.label), 6.0);
            }
        } else if drag.before != drag.current {
            world
                .resource_mut::<Messages<ApplyEntityChangesCommand>>()
                .write(ApplyEntityChangesCommand {
                    label: "Drag handle",
                    before: vec![drag.before.clone()],
                    after: vec![drag.current.clone()],
                });
        }
        cleanup_property_drag_preview(world, &mut drag);
        return;
    }

    world.resource_mut::<HandleInteractionState>().property_drag = Some(drag);
}

fn update_handle_status(
    selected_query: Query<Option<&crate::plugins::guide_line::GuideLineNode>, With<Selected>>,
    handle_context: Res<HandleContext>,
    handle_state: Res<HandleInteractionState>,
    ownership: Res<InputOwnership>,
    drafting: Option<Res<crate::plugins::drafting::DraftingWorkspaceState>>,
    mut status_bar_data: ResMut<StatusBarData>,
) {
    if !ownership.is_idle() {
        return;
    }
    let in_plan = drafting.is_some_and(|state| state.is_active());

    if let Some(drag) = &handle_state.property_drag {
        status_bar_data.hint = match &drag.refusal {
            Some(reason) => format!("Refused: {reason} · Release does nothing · Esc cancel"),
            None => format!("Drag {} · Release confirm · Esc cancel", drag.label),
        };
        return;
    }

    if let Some(pending) = &handle_state.pressed {
        status_bar_data.hint = format!("Pivot/drag {} · Esc cancel", pending.handle.label);
        return;
    }

    if let Some(handle) = &handle_state.hovered {
        status_bar_data.command_hint = Some(handle.label.clone());
    } else if status_bar_data.command_hint.is_some() {
        status_bar_data.command_hint = None;
    } else if !selected_query.is_empty()
        && matches!(
            handle_context.display_mode,
            HandleDisplayMode::Combined | HandleDisplayMode::Move
        )
    {
        status_bar_data.hint = if selected_query.iter().all(|guide| guide.is_some()) {
            GUIDE_HANDLE_HINT.to_string()
        } else {
            match handle_context.display_mode {
                HandleDisplayMode::Combined if in_plan => PLAN_HANDLE_HINT.to_string(),
                HandleDisplayMode::Combined => COMBINED_HANDLE_HINT.to_string(),
                _ => MOVE_HANDLE_HINT.to_string(),
            }
        };
    } else if status_bar_data.hint == MOVE_HANDLE_HINT
        || status_bar_data.hint == COMBINED_HANDLE_HINT
        || status_bar_data.hint == PLAN_HANDLE_HINT
        || status_bar_data.hint == GUIDE_HANDLE_HINT
    {
        status_bar_data.hint.clear();
    }
}

fn draw_property_handle_preview(
    handle_state: Res<HandleInteractionState>,
    mut gizmos: Gizmos,
    #[cfg(feature = "perf-stats")] mut perf_stats: ResMut<PerfStats>,
) {
    let Some(drag) = &handle_state.property_drag else {
        return;
    };

    let color = if drag.refusal.is_some() {
        HANDLE_REFUSED_COLOR
    } else {
        HANDLE_PARAMETER_COLOR
    };
    drag.current.draw_preview(&mut gizmos, color);
    #[cfg(feature = "perf-stats")]
    add_gizmo_line_count(&mut perf_stats, drag.current.preview_line_count());
}

fn draw_pivot_indicator(
    pivot_point: Res<PivotPoint>,
    selected_query: Query<Entity, With<Selected>>,
    viewport: HandleViewportQuery,
    mut gizmos: Gizmos<HandleGizmos>,
    #[cfg(feature = "perf-stats")] mut perf_stats: ResMut<PerfStats>,
) {
    if selected_query.is_empty() {
        return;
    }
    let Some(position) = pivot_point.position else {
        return;
    };
    let Some((camera, camera_transform, projection)) = viewport.first_camera() else {
        return;
    };
    let radius = handle_world_radius(camera, camera_transform, projection, position) * 1.2;
    draw_diamond_handle(&mut gizmos, position, radius, PIVOT_COLOR);
    #[cfg(feature = "perf-stats")]
    add_gizmo_line_count(&mut perf_stats, 4);
}

fn draw_rotate_ring(
    world: &World,
    rotate_ring: RotateRingContext,
    mut gizmos: Gizmos<HandleGizmos>,
) {
    if !matches!(
        rotate_ring.handle_context.display_mode,
        HandleDisplayMode::Rotate | HandleDisplayMode::Combined
    ) || !rotate_ring.transform_state.is_idle()
        || rotate_ring.selected_query.is_empty()
    {
        return;
    }

    let Some((camera, camera_transform, projection)) = rotate_ring.viewport.first_camera() else {
        return;
    };

    let selected_entities = rotate_ring.selected_query.iter().collect::<Vec<_>>();
    let bounds = selected_entities
        .iter()
        .filter_map(|entity| {
            let entity_ref = world.get_entity(*entity).ok()?;
            entity_handle_bounds(world, &rotate_ring.registry, &entity_ref)
        })
        .collect::<Vec<_>>();

    // Combined gizmo: draw the yaw ring around the selection footprint at the same
    // radius the rotate grip sits on, so ring + grip read as one rotate affordance.
    if rotate_ring.handle_context.display_mode == HandleDisplayMode::Combined {
        let ring = if selected_entities.len() == 1 {
            let entity = selected_entities[0];
            world
                .get_entity(entity)
                .ok()
                .and_then(|entity_ref| {
                    raw_mesh_handle_bounds(&entity_ref)
                        .map(|local| TransformHandleBounds {
                            local,
                            frame: GroupFrame::identity(),
                        })
                        .or_else(|| {
                            rotate_ring
                                .registry
                                .capture_snapshot(&entity_ref, world)
                                .and_then(|snapshot| {
                                    transform_handle_bounds(world, &entity_ref, &snapshot)
                                })
                        })
                })
                .map(|bounds| (bounds.world_center(), yaw_ring_radius(&bounds.local)))
        } else {
            union_handle_bounds(&bounds).map(|bounds| (bounds.center(), yaw_ring_radius(&bounds)))
        };
        if let Some((center, radius)) = ring {
            draw_ring(&mut gizmos, center, radius, ROTATE_RING_COLOR);
        }
        return;
    }

    // Rotate mode: compact ring centred on the pivot/selection centre.
    let center = rotate_ring
        .pivot_point
        .position
        .or_else(|| union_handle_bounds(&bounds).map(|bounds| bounds.center()));
    let Some(center) = center else {
        return;
    };

    let radius = handle_world_radius(camera, camera_transform, projection, center) * 3.0;
    draw_ring(&mut gizmos, center, radius, ROTATE_RING_COLOR);
}

fn draw_selected_handles(
    world: &World,
    selected_handles: SelectedHandleContext,
    mut gizmos: Gizmos<HandleGizmos>,
) {
    if !selected_handles.ownership.is_idle()
        || selected_handles.selected_query.is_empty()
        || selected_handles.handle_state.property_drag.is_some()
    {
        return;
    }

    let Some((camera, camera_transform, projection)) = selected_handles.viewport.first_camera()
    else {
        return;
    };

    for handle in selected_resolved_handles(
        world,
        &selected_handles.selected_query,
        &selected_handles.registry,
        camera,
        camera_transform,
        selected_handles.handle_context.display_mode,
        selected_handles.pivot_point.position,
    ) {
        let highlighted = selected_handles
            .handle_state
            .hovered
            .as_ref()
            .map(|hovered| hovered.matches(handle.entity, &handle.id))
            .unwrap_or(false)
            || selected_handles
                .handle_state
                .pressed
                .as_ref()
                .map(|pressed| pressed.handle.matches(handle.entity, &handle.id))
                .unwrap_or(false);
        let radius = handle_world_radius(camera, camera_transform, projection, handle.position);
        draw_handle(&mut gizmos, &handle, radius, highlighted);
    }
}

fn selected_resolved_handles(
    world: &World,
    selected_query: &Query<Entity, With<Selected>>,
    registry: &CapabilityRegistry,
    camera: &Camera,
    camera_transform: &GlobalTransform,
    display_mode: HandleDisplayMode,
    pivot_position: Option<Vec3>,
) -> Vec<ResolvedHandle> {
    let mut handles = selected_resolved_handles_unfiltered(
        world,
        selected_query,
        registry,
        camera,
        camera_transform,
        display_mode,
        pivot_position,
    );
    // Drafting looks straight along the drawing plane's normal. A grip that
    // moves along that normal sits on top of the object's centre and pushes it
    // out of the plan (through the floor or above the cut), so it is not shown.
    if let Some(frame) = crate::plugins::drafting::authoring::active_drafting_frame(world) {
        let normal = crate::plugins::drafting::authoring::authoring_rotation_axis(&frame);
        handles.retain(|handle| !moves_along(handle, normal));
    }
    handles
}

/// Whether `handle` moves its object only along `direction`.
fn moves_along(handle: &ResolvedHandle, direction: Vec3) -> bool {
    let HandleInteraction::Transform {
        mode: TransformMode::Moving,
        axis,
        ..
    } = &handle.interaction
    else {
        return false;
    };
    let along = match axis {
        AxisConstraint::X => Vec3::X,
        AxisConstraint::Y => Vec3::Y,
        AxisConstraint::Z => Vec3::Z,
        AxisConstraint::Custom(axis) => *axis,
        _ => return false,
    };
    along.normalize_or_zero().dot(direction).abs() > 0.999
}

fn selected_resolved_handles_unfiltered(
    world: &World,
    selected_query: &Query<Entity, With<Selected>>,
    registry: &CapabilityRegistry,
    camera: &Camera,
    camera_transform: &GlobalTransform,
    display_mode: HandleDisplayMode,
    pivot_position: Option<Vec3>,
) -> Vec<ResolvedHandle> {
    let selected = selected_query.iter().collect::<Vec<_>>();
    if selected.len() > 1 {
        return aggregate_transform_handles(
            world,
            registry,
            &selected,
            display_mode,
            pivot_position,
        )
        .into_iter()
        .flat_map(|handles| project_handles(camera, camera_transform, handles))
        .collect();
    }

    selected
        .into_iter()
        .filter_map(|entity| {
            resolve_entity_handles(
                world,
                registry,
                entity,
                camera,
                camera_transform,
                display_mode,
                pivot_position,
            )
        })
        .flatten()
        .collect()
}

fn resolve_entity_handles(
    world: &World,
    registry: &CapabilityRegistry,
    entity: Entity,
    camera: &Camera,
    camera_transform: &GlobalTransform,
    display_mode: HandleDisplayMode,
    pivot_position: Option<Vec3>,
) -> Option<Vec<ResolvedHandle>> {
    let entity_ref = world.get_entity(entity).ok()?;
    if let Some(bounds) = raw_mesh_handle_bounds(&entity_ref) {
        return Some(project_handles(
            camera,
            camera_transform,
            bounds_only_handles(entity, bounds, display_mode, pivot_position),
        ));
    }
    let snapshot = registry.capture_snapshot(&entity_ref, world)?;
    let transform_bounds = transform_handle_bounds(world, &entity_ref, &snapshot);
    let viewport_offset = camera
        .logical_viewport_rect()
        .map(|rect| rect.min)
        .unwrap_or(Vec2::ZERO);
    let handles = build_display_handles(
        entity,
        &snapshot,
        display_mode,
        pivot_position,
        transform_bounds,
    )?
    .into_iter()
    .filter_map(|handle| project_handle(camera, camera_transform, viewport_offset, handle))
    .collect::<Vec<_>>();
    Some(handles)
}

fn project_handles(
    camera: &Camera,
    camera_transform: &GlobalTransform,
    handles: Vec<ResolvedHandle>,
) -> Vec<ResolvedHandle> {
    let viewport_offset = camera
        .logical_viewport_rect()
        .map(|rect| rect.min)
        .unwrap_or(Vec2::ZERO);
    handles
        .into_iter()
        .filter_map(|handle| project_handle(camera, camera_transform, viewport_offset, handle))
        .collect()
}

fn project_handle(
    camera: &Camera,
    camera_transform: &GlobalTransform,
    viewport_offset: Vec2,
    handle: ResolvedHandle,
) -> Option<ResolvedHandle> {
    let viewport_pos = camera
        .world_to_viewport(camera_transform, handle.position)
        .ok()?;
    Some(ResolvedHandle {
        screen_position: viewport_pos + viewport_offset,
        ..handle
    })
}

fn aggregate_transform_handles(
    world: &World,
    registry: &CapabilityRegistry,
    selected: &[Entity],
    display_mode: HandleDisplayMode,
    pivot_position: Option<Vec3>,
) -> Option<Vec<ResolvedHandle>> {
    let bounds: Vec<_> = selected
        .iter()
        .filter_map(|entity| {
            let entity_ref = world.get_entity(*entity).ok()?;
            entity_handle_bounds(world, registry, &entity_ref)
        })
        .collect();
    let bounds = union_handle_bounds(&bounds)?;
    Some(bounds_only_handles(
        *selected.first()?,
        bounds,
        display_mode,
        pivot_position,
    ))
}

fn raw_mesh_handle_bounds(entity: &EntityRef<'_>) -> Option<EntityBounds> {
    if entity.contains::<crate::plugins::modeling::mesh_generation::DerivedGeometry>() {
        return None;
    }
    crate::plugins::modeling::snapshots::authored_triangle_mesh_bounds(entity)
}

fn entity_handle_bounds(
    world: &World,
    registry: &CapabilityRegistry,
    entity: &EntityRef<'_>,
) -> Option<EntityBounds> {
    raw_mesh_handle_bounds(entity).or_else(|| registry.capture_snapshot(entity, world)?.bounds())
}

fn bounds_only_handles(
    entity: Entity,
    bounds: EntityBounds,
    display_mode: HandleDisplayMode,
    pivot: Option<Vec3>,
) -> Vec<ResolvedHandle> {
    match display_mode {
        HandleDisplayMode::Combined => {
            let mut handles = move_handles(entity, bounds);
            handles.push(vertical_lift_handle(entity, bounds));
            handles.push(rotate_ring_grip(
                entity,
                bounds,
                pivot.unwrap_or(bounds.center()),
            ));
            handles
        }
        HandleDisplayMode::Move => move_handles(entity, bounds),
        HandleDisplayMode::Scale => scale_handles(entity, bounds),
        HandleDisplayMode::Rotate => rotate_handles(entity, pivot.unwrap_or(bounds.center())),
    }
}

fn build_display_handles(
    entity: Entity,
    snapshot: &BoxedEntity,
    display_mode: HandleDisplayMode,
    pivot_position: Option<Vec3>,
    transform_bounds: Option<TransformHandleBounds>,
) -> Option<Vec<ResolvedHandle>> {
    let mut handles = snapshot
        .handles()
        .into_iter()
        .map(|handle| ResolvedHandle {
            entity,
            id: handle.id.clone(),
            label: handle.label.clone(),
            position: handle.position,
            render_style: authored_render_style(handle.kind),
            interaction: HandleInteraction::Authored {
                handle_id: handle.id,
            },
            screen_position: Vec2::ZERO,
        })
        .collect::<Vec<_>>();

    let Some(transform_bounds) = transform_bounds else {
        return Some(handles);
    };
    let bounds = transform_bounds.local;

    match display_mode {
        HandleDisplayMode::Combined => {
            // Unified manipulator: ground-plane move corners + a vertical-lift grip
            // + a yaw rotate grip on the ring, all grabbable without switching modes.
            handles.extend(transform_bounds.map_handles(move_handles(entity, bounds)));
            handles.push(transform_bounds.map_handle(vertical_lift_handle(entity, bounds)));
            let mut rotate_grip =
                transform_bounds.map_handle(rotate_ring_grip(entity, bounds, bounds.center()));
            set_transform_handle_pivot(
                &mut rotate_grip,
                pivot_position.unwrap_or_else(|| transform_bounds.world_center()),
            );
            handles.push(rotate_grip);
        }
        HandleDisplayMode::Move => {
            handles.extend(transform_bounds.map_handles(move_handles(entity, bounds)));
        }
        HandleDisplayMode::Scale => {
            // Scaling remains world-axis aligned until the semantic transform plan
            // can express scaling in an arbitrary group frame. Rotating only the
            // scale presentation would make a local-looking grip perform a different
            // world-space edit.
            if let Some(world_bounds) = snapshot.bounds() {
                handles.extend(scale_handles(entity, world_bounds));
            }
        }
        HandleDisplayMode::Rotate => {
            handles.extend(rotate_handles(
                entity,
                pivot_position.unwrap_or_else(|| transform_bounds.world_center()),
            ));
        }
    }

    Some(handles)
}

#[derive(Debug, Clone, Copy)]
struct TransformHandleBounds {
    /// Bounds in the coordinate system described by `frame`.
    local: EntityBounds,
    frame: GroupFrame,
}

impl TransformHandleBounds {
    fn world_center(&self) -> Vec3 {
        self.frame.point_to_world(self.local.center())
    }

    fn map_handles(&self, handles: Vec<ResolvedHandle>) -> Vec<ResolvedHandle> {
        handles
            .into_iter()
            .map(|handle| self.map_handle(handle))
            .collect()
    }

    fn map_handle(&self, mut handle: ResolvedHandle) -> ResolvedHandle {
        handle.position = self.frame.point_to_world(handle.position);
        if let HandleInteraction::Transform { pivot_override, .. } = &mut handle.interaction {
            if let Some(pivot) = pivot_override {
                *pivot = self.frame.point_to_world(*pivot);
            }
        }
        handle
    }
}

fn transform_handle_bounds(
    world: &World,
    entity_ref: &EntityRef<'_>,
    snapshot: &BoxedEntity,
) -> Option<TransformHandleBounds> {
    if let Some(group) = entity_ref.get::<GroupMembers>() {
        if !group.frame.is_identity() {
            if let Some(local) =
                compute_group_bounds_in_frame_from_world(world, &group.member_ids, &group.frame)
            {
                return Some(TransformHandleBounds {
                    local,
                    frame: group.frame,
                });
            }
        }
    }

    snapshot.bounds().map(|local| TransformHandleBounds {
        local,
        frame: GroupFrame::identity(),
    })
}

fn set_transform_handle_pivot(handle: &mut ResolvedHandle, pivot: Vec3) {
    if let HandleInteraction::Transform { pivot_override, .. } = &mut handle.interaction {
        *pivot_override = Some(pivot);
    }
}

fn move_handles(entity: Entity, bounds: EntityBounds) -> Vec<ResolvedHandle> {
    bounds
        .corners()
        .into_iter()
        .enumerate()
        .map(|(index, position)| ResolvedHandle {
            entity,
            id: format!("move_corner_{index}"),
            label: "Move".to_string(),
            position,
            render_style: HandleRenderStyle::Move,
            interaction: HandleInteraction::Transform {
                mode: TransformMode::Moving,
                axis: AxisConstraint::None,
                pivot_override: None,
            },
            screen_position: Vec2::ZERO,
        })
        .collect()
}

fn scale_handles(entity: Entity, bounds: EntityBounds) -> Vec<ResolvedHandle> {
    let center = bounds.center();
    let mut handles = bounds
        .corners()
        .into_iter()
        .enumerate()
        .map(|(index, position)| ResolvedHandle {
            entity,
            id: format!("scale_corner_{index}"),
            label: "Scale".to_string(),
            position,
            render_style: HandleRenderStyle::Scale,
            interaction: HandleInteraction::Transform {
                mode: TransformMode::Scaling,
                axis: AxisConstraint::None,
                pivot_override: Some(mirrored_pivot(center, position)),
            },
            screen_position: Vec2::ZERO,
        })
        .collect::<Vec<_>>();

    handles.extend(bounds.face_centers().into_iter().enumerate().map(
        |(index, (position, normal))| {
            let axis = axis_for_direction(normal);
            ResolvedHandle {
                entity,
                id: format!("scale_face_{index}"),
                label: format!("Scale {}", axis_label(axis)),
                position,
                render_style: HandleRenderStyle::Scale,
                interaction: HandleInteraction::Transform {
                    mode: TransformMode::Scaling,
                    axis,
                    pivot_override: Some(mirrored_pivot(center, position)),
                },
                screen_position: Vec2::ZERO,
            }
        },
    ));

    handles
}

fn rotate_handles(entity: Entity, position: Vec3) -> Vec<ResolvedHandle> {
    vec![ResolvedHandle {
        entity,
        id: "rotate_center".to_string(),
        label: "Rotate".to_string(),
        position,
        render_style: HandleRenderStyle::Rotate,
        interaction: HandleInteraction::Transform {
            mode: TransformMode::Rotating,
            axis: AxisConstraint::None,
            pivot_override: Some(position),
        },
        screen_position: Vec2::ZERO,
    }]
}

/// Combined-gizmo grip that raises/lowers the object along world Y. Placed at the
/// top-face centre of the bounding box, above the white corner move grips. The Y move
/// is driven by a camera-facing vertical plane (see `transform::move_drag_plane_normal`).
fn vertical_lift_handle(entity: Entity, bounds: EntityBounds) -> ResolvedHandle {
    // face_centers()[2] is the +Y face centre (see EntityBounds::face_centers).
    let (top_face, _) = bounds.face_centers()[2];
    ResolvedHandle {
        entity,
        id: "move_vertical".to_string(),
        label: "Lift".to_string(),
        position: top_face,
        render_style: HandleRenderStyle::VerticalLift,
        interaction: HandleInteraction::Transform {
            mode: TransformMode::Moving,
            axis: AxisConstraint::Y,
            pivot_override: None,
        },
        screen_position: Vec2::ZERO,
    }
}

/// Horizontal (XZ) radius of the yaw ring that encircles a bounding box's footprint.
/// Shared by the ring visual and the rotate grip so the grip always sits on the ring.
fn yaw_ring_radius(bounds: &EntityBounds) -> f32 {
    let span = (bounds.max.x - bounds.min.x).max(bounds.max.z - bounds.min.z);
    (span * 0.5 * 1.2).max(0.4)
}

/// Axis-aligned union of the selection's bounding boxes (for the combined yaw ring).
fn union_handle_bounds(bounds: &[EntityBounds]) -> Option<EntityBounds> {
    bounds.iter().copied().reduce(|a, b| EntityBounds {
        min: a.min.min(b.min),
        max: a.max.max(b.max),
    })
}

/// Combined-gizmo grip that rotates the object about world vertical (yaw). Sits on
/// the +X point of the yaw ring drawn by `draw_rotate_ring`; rotation pivots about
/// the selection centre (or the explicit pivot when one is set).
fn rotate_ring_grip(entity: Entity, bounds: EntityBounds, pivot: Vec3) -> ResolvedHandle {
    let center = bounds.center();
    let radius = yaw_ring_radius(&bounds);
    ResolvedHandle {
        entity,
        id: "rotate_yaw".to_string(),
        label: "Rotate".to_string(),
        position: Vec3::new(center.x + radius, center.y, center.z),
        render_style: HandleRenderStyle::RotateGrip,
        interaction: HandleInteraction::Transform {
            mode: TransformMode::Rotating,
            axis: AxisConstraint::Y,
            pivot_override: Some(pivot),
        },
        screen_position: Vec2::ZERO,
    }
}

fn authored_render_style(kind: HandleKind) -> HandleRenderStyle {
    match kind {
        HandleKind::Vertex => HandleRenderStyle::Vertex,
        HandleKind::Center => HandleRenderStyle::Center,
        HandleKind::Control => HandleRenderStyle::Control,
        HandleKind::Parameter => HandleRenderStyle::Parameter,
    }
}

fn axis_for_direction(direction: Vec3) -> AxisConstraint {
    let absolute = direction.abs();
    if absolute.x >= absolute.y && absolute.x >= absolute.z {
        AxisConstraint::X
    } else if absolute.y >= absolute.z {
        AxisConstraint::Y
    } else {
        AxisConstraint::Z
    }
}

fn axis_label(axis: AxisConstraint) -> &'static str {
    match axis {
        AxisConstraint::X => "X",
        AxisConstraint::Y => "Y",
        AxisConstraint::Z => "Z",
        AxisConstraint::PlaneYZ => "YZ",
        AxisConstraint::PlaneXZ => "XZ",
        AxisConstraint::PlaneXY => "XY",
        AxisConstraint::Custom(_) => "Custom",
        AxisConstraint::None => "Uniform",
    }
}

fn draw_handle(
    gizmos: &mut Gizmos<HandleGizmos>,
    handle: &ResolvedHandle,
    radius: f32,
    highlighted: bool,
) {
    let color = handle_color(handle.render_style, highlighted);
    // Grow the grip when hovered/grabbed so the grab is unmistakable (the old
    // brightness-only cue was invisible on the near-white move grips).
    let radius = if highlighted {
        radius * HANDLE_HIGHLIGHT_SCALE
    } else {
        radius
    };
    match handle.render_style {
        HandleRenderStyle::Scale => draw_cube_handle(gizmos, handle.position, radius, color),
        // Rotate grip reads as a flat diamond on the yaw ring (distinct from spheres).
        HandleRenderStyle::RotateGrip => {
            draw_diamond_handle(gizmos, handle.position, radius * 1.4, color)
        }
        HandleRenderStyle::Move
        | HandleRenderStyle::Rotate
        | HandleRenderStyle::VerticalLift
        | HandleRenderStyle::Vertex
        | HandleRenderStyle::Center
        | HandleRenderStyle::Control
        | HandleRenderStyle::Parameter => {
            draw_sphere_handle(gizmos, handle.position, radius, color)
        }
    }
}

fn handle_color(style: HandleRenderStyle, highlighted: bool) -> Color {
    // A grabbed/hovered grip always uses one fixed high-contrast colour so the cue is
    // visible regardless of the grip's resting colour (white move grips clamped the old
    // brightness multiply to no visible change).
    if highlighted {
        return HANDLE_HIGHLIGHT_COLOR;
    }

    match style {
        HandleRenderStyle::Move => HANDLE_MOVE_COLOR,
        HandleRenderStyle::Scale => HANDLE_SCALE_COLOR,
        HandleRenderStyle::Rotate => HANDLE_ROTATE_COLOR,
        HandleRenderStyle::RotateGrip => HANDLE_ROTATE_GRIP_COLOR,
        HandleRenderStyle::VerticalLift => HANDLE_VERTICAL_COLOR,
        HandleRenderStyle::Vertex => HANDLE_ENDPOINT_COLOR,
        HandleRenderStyle::Center => HANDLE_MOVE_COLOR,
        HandleRenderStyle::Control => HANDLE_ROTATE_COLOR,
        HandleRenderStyle::Parameter => HANDLE_PARAMETER_COLOR,
    }
}

fn handle_world_radius(
    camera: &Camera,
    camera_transform: &GlobalTransform,
    projection: &Projection,
    handle_position: Vec3,
) -> f32 {
    let viewport_height = camera
        .logical_viewport_size()
        .map(|size| size.y.max(1.0))
        .unwrap_or(1.0);
    let diameter = match projection {
        Projection::Perspective(perspective) => {
            let distance = camera_transform
                .affine()
                .inverse()
                .transform_point3(handle_position)
                .z
                .abs()
                .max(0.001);
            2.0 * distance
                * (perspective.fov * 0.5).tan()
                * (HANDLE_SCREEN_DIAMETER_PX / viewport_height)
        }
        Projection::Orthographic(orthographic) => {
            let height = (orthographic.area.max.y - orthographic.area.min.y).abs();
            height * (HANDLE_SCREEN_DIAMETER_PX / viewport_height)
        }
        _ => {
            // Custom or unknown projection: fall back to a reasonable default
            HANDLE_SCREEN_DIAMETER_PX / viewport_height
        }
    };

    // Never cap in metres: site-scale views otherwise reduce a grip to a pixel.
    (diameter * 0.5).max(f32::EPSILON)
}

fn draw_cube_handle(gizmos: &mut Gizmos<HandleGizmos>, center: Vec3, radius: f32, color: Color) {
    gizmos.cube(
        Transform::from_translation(center).with_scale(Vec3::splat(radius * 2.0)),
        color,
    );
}

fn draw_sphere_handle(gizmos: &mut Gizmos<HandleGizmos>, center: Vec3, radius: f32, color: Color) {
    gizmos
        .sphere(Isometry3d::from_translation(center), radius, color)
        .resolution(10);
}

fn draw_diamond_handle(gizmos: &mut Gizmos<HandleGizmos>, center: Vec3, radius: f32, color: Color) {
    let half = radius;
    let corners = [
        center + Vec3::new(0.0, 0.0, -half),
        center + Vec3::new(-half, 0.0, 0.0),
        center + Vec3::new(0.0, 0.0, half),
        center + Vec3::new(half, 0.0, 0.0),
    ];
    draw_loop(gizmos, corners, color);
}

fn draw_loop(gizmos: &mut Gizmos<HandleGizmos>, corners: [Vec3; 4], color: Color) {
    for index in 0..corners.len() {
        let next = (index + 1) % corners.len();
        gizmos.line(corners[index], corners[next], color);
    }
}

fn current_cursor_screen(world: &mut World) -> Option<Vec2> {
    let mut window_query = world.query_filtered::<&Window, With<PrimaryWindow>>();
    let window = window_query.single(world).ok()?;
    cursor_window_position(window)
}

/// Cursor for a handle drag anchored at `anchor`. Snapping and the ground-plane
/// cursor win when present; otherwise (for example a front-on elevation whose
/// view ray is parallel to the ground) use the shared manipulator drag plane
/// through the grab point, never a second set of movement rules.
fn handle_drag_cursor(world: &World, anchor: Vec3) -> Option<Vec3> {
    current_cursor_world(world).or_else(|| {
        crate::plugins::transform::manipulator_cursor_on_drag_plane(
            world,
            anchor,
            AxisConstraint::None,
        )
    })
}

fn current_cursor_world(world: &World) -> Option<Vec3> {
    let snap_result = world.resource::<SnapResult>();
    if let Some(position) = snap_result.position.or(snap_result.raw_position) {
        return Some(position);
    }

    world
        .resource::<CursorWorldPos>()
        .snapped
        .or(world.resource::<CursorWorldPos>().raw)
}

fn take_property_handle_drag(world: &mut World) -> Option<PropertyHandleDrag> {
    world
        .resource_mut::<HandleInteractionState>()
        .property_drag
        .take()
}

fn clear_pending_handle_press(world: &mut World) {
    world.resource_mut::<HandleInteractionState>().pressed = None;
}

fn cleanup_property_drag_preview(world: &mut World, drag: &mut PropertyHandleDrag) {
    if let Some(preview_entity) = drag.preview_entity.take() {
        drag.current.cleanup_preview_entity(world, preview_entity);
    }
    world.resource_mut::<HandleInteractionState>().property_drag = None;
}

fn mirrored_pivot(center: Vec3, handle_position: Vec3) -> Vec3 {
    center - (handle_position - center)
}

fn draw_ring(gizmos: &mut Gizmos<HandleGizmos>, center: Vec3, radius: f32, color: Color) {
    let mut previous = None;
    for index in 0..=ROTATE_RING_SEGMENTS {
        let angle = (index as f32 / ROTATE_RING_SEGMENTS as f32) * std::f32::consts::TAU;
        let point = center + Vec3::new(angle.cos() * radius, 0.0, angle.sin() * radius);
        if let Some(previous) = previous {
            gizmos.line(previous, point, color);
        }
        previous = Some(point);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        capability_registry::CapabilityRegistry,
        plugins::{
            identity::ElementId,
            modeling::{
                group::GroupSnapshot,
                primitives::Polyline,
                snapshots::{PolylineFactory, PolylineSnapshot},
            },
        },
    };

    fn boxed_polyline(id: u64, a: Vec3, b: Vec3) -> BoxedEntity {
        PolylineSnapshot {
            element_id: ElementId(id),
            primitive: Polyline { points: vec![a, b] },
            layer: None,
            elevation_metadata: None,
            material_assignment: None,
        }
        .into()
    }

    #[test]
    fn floor_plan_hides_only_the_grip_that_leaves_the_drawing_plane() {
        let plane = crate::plugins::drafting::draft::default_plan_plane();
        let plan = crate::plugins::drafting::authoring::plane_authoring_frame(
            &crate::plugins::cursor::DrawingPlane {
                origin: plane.origin,
                normal: plane.normal,
                tangent: plane.tangent,
                bitangent: plane.bitangent,
            },
        );
        let normal = crate::plugins::drafting::authoring::authoring_rotation_axis(&plan);
        let bounds = EntityBounds {
            min: Vec3::new(-0.45, 0.0, -0.05),
            max: Vec3::new(0.45, 2.1, 0.05),
        };
        let entity = Entity::from_raw_u32(1).unwrap();
        let handles = bounds_only_handles(entity, bounds, HandleDisplayMode::Combined, None);
        let hidden: Vec<_> = handles
            .iter()
            .filter(|handle| moves_along(handle, normal))
            .map(|handle| handle.id.as_str())
            .collect();
        assert_eq!(
            hidden,
            ["move_vertical"],
            "only the lift grip leaves the plan"
        );
    }

    #[test]
    fn guide_anchor_display_drag_preview_and_commit_share_the_authored_snapshot() {
        use crate::plugins::guide_line::{GuideLineFactory, GuideLineNode, GuideLineSnapshot};
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(GuideLineFactory);
        world.insert_resource(registry);
        world.init_resource::<HandleContext>();
        world.init_resource::<HandleInteractionState>();
        world.init_resource::<InputOwnership>();
        world.init_resource::<StatusBarData>();
        world.init_resource::<SnapResult>();
        world.init_resource::<CursorWorldPos>();
        world.init_resource::<ButtonInput<KeyCode>>();
        world.init_resource::<ButtonInput<MouseButton>>();
        world.init_resource::<Messages<ApplyEntityChangesCommand>>();
        let before: BoxedEntity = GuideLineSnapshot {
            element_id: ElementId(1),
            anchor: Vec3::ZERO,
            direction: Vec3::Z,
            finite_length: None,
            visible: true,
            label: None,
        }
        .into();
        before.apply_to(&mut world);
        let entity = world
            .query_filtered::<Entity, With<GuideLineNode>>()
            .single(&world)
            .unwrap();
        world.entity_mut(entity).insert(Selected);
        world.run_system_once(update_handle_status).unwrap();
        assert_eq!(world.resource::<StatusBarData>().hint, GUIDE_HANDLE_HINT);
        let handles =
            build_display_handles(entity, &before, HandleDisplayMode::Combined, None, None)
                .unwrap();
        assert_eq!(
            handles.len(),
            1,
            "no inert grips at artificial infinite endpoints"
        );
        assert_eq!(handles[0].id, "anchor");
        let target = Vec3::new(2.0, 0.0, 3.0);
        world.resource_mut::<SnapResult>().position = Some(target);
        begin_handle_drag(
            &mut world,
            PendingHandlePress {
                handle: handles[0].clone(),
                pressed_cursor_screen: Vec2::ZERO,
            },
        );
        let preview = world
            .resource::<HandleInteractionState>()
            .property_drag
            .as_ref()
            .unwrap()
            .current
            .clone();
        assert_eq!(preview, before.translate_by(target));
        assert_eq!(
            world.get::<GuideLineNode>(entity).unwrap().anchor,
            Vec3::ZERO
        );
        world
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        world
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        update_property_handle_drag(&mut world);
        let edits: Vec<_> = world
            .resource_mut::<Messages<ApplyEntityChangesCommand>>()
            .drain()
            .collect();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].before[0], before);
        assert_eq!(edits[0].after[0], preview);
        assert!(!world
            .resource::<HandleInteractionState>()
            .property_drag_active());
        edits[0].after[0].apply_to(&mut world);
        assert_eq!(world.get::<GuideLineNode>(entity).unwrap().anchor, target);
        edits[0].before[0].apply_to(&mut world);
        assert_eq!(
            world.get::<GuideLineNode>(entity).unwrap().anchor,
            Vec3::ZERO
        );
        // Exercise the scheduled pointer-to-preview path when release was
        // already consumed before the pending press crosses the threshold.
        let mut window = Window::default();
        window.set_cursor_position(Some(Vec2::new(100.0, 100.0)));
        world.spawn((window, PrimaryWindow));
        world.resource_mut::<ButtonInput<MouseButton>>().clear();
        world.resource_mut::<HandleInteractionState>().pressed = Some(PendingHandlePress {
            handle: handles[0].clone(),
            pressed_cursor_screen: Vec2::ZERO,
        });
        let mut schedule = Schedule::default();
        schedule.add_systems((handle_handle_pointer_input, update_property_handle_drag).chain());
        schedule.run(&mut world);
        assert!(!world.resource::<HandleInteractionState>().is_busy());
        let late_edits: Vec<_> = world
            .resource_mut::<Messages<ApplyEntityChangesCommand>>()
            .drain()
            .collect();
        assert_eq!(late_edits.len(), 1);
        assert_eq!(late_edits[0].before[0], before);
        assert_eq!(late_edits[0].after[0], preview);
    }

    #[test]
    fn authored_guide_drag_works_front_on_without_a_ground_hit() {
        use crate::plugins::{
            camera::OrbitCamera,
            guide_line::{GuideLineFactory, GuideLineNode, GuideLineSnapshot},
        };
        use bevy::camera::CameraProjection as _;
        let mut world = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(GuideLineFactory);
        world.insert_resource(registry);
        world.init_resource::<HandleContext>();
        world.init_resource::<HandleInteractionState>();
        world.init_resource::<InputOwnership>();
        world.init_resource::<SnapResult>();
        world.init_resource::<CursorWorldPos>();
        world.init_resource::<ButtonInput<KeyCode>>();
        world.init_resource::<ButtonInput<MouseButton>>();
        world.init_resource::<Messages<ApplyEntityChangesCommand>>();
        let before: BoxedEntity = GuideLineSnapshot {
            element_id: ElementId(1),
            anchor: Vec3::new(0.0, 0.0, 0.5),
            direction: Vec3::Z,
            finite_length: None,
            visible: true,
            label: None,
        }
        .into();
        before.apply_to(&mut world);
        let entity = world
            .query_filtered::<Entity, With<GuideLineNode>>()
            .single(&world)
            .unwrap();
        // Front-on orthographic view: the ray is parallel to the ground.
        let mut window = Window::default();
        window.resolution.set(800., 600.);
        window.set_cursor_position(Some(Vec2::new(600., 200.)));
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
        let handles =
            build_display_handles(entity, &before, HandleDisplayMode::Combined, None, None)
                .unwrap();
        begin_handle_drag(
            &mut world,
            PendingHandlePress {
                handle: handles[0].clone(),
                pressed_cursor_screen: Vec2::ZERO,
            },
        );
        let drag = world
            .resource::<HandleInteractionState>()
            .property_drag
            .as_ref()
            .expect("authored drag must start without a ground hit");
        // Plane through the grab point facing the camera: x=2, y=1 at z=0.5.
        let expected = before.translate_by(Vec3::new(2.0, 1.0, 0.0));
        assert!(drag.current.handles()[0]
            .position
            .abs_diff_eq(expected.handles()[0].position, 1e-4));
        let previewed = drag.current.clone();
        // A later cursor position keeps driving the same preview/commit plan.
        world
            .query::<&mut Window>()
            .single_mut(&mut world)
            .unwrap()
            .set_cursor_position(Some(Vec2::new(500., 300.)));
        world
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        world
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        update_property_handle_drag(&mut world);
        let edits: Vec<_> = world
            .resource_mut::<Messages<ApplyEntityChangesCommand>>()
            .drain()
            .collect();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].before[0], before);
        assert!(edits[0].after[0].handles()[0]
            .position
            .abs_diff_eq(Vec3::new(1.0, 0.0, 0.5), 1e-4));
        assert_ne!(
            edits[0].after[0], previewed,
            "commit follows the later cursor"
        );
    }

    #[test]
    fn stacked_grips_resolve_to_the_authored_endpoint_regardless_of_float_noise() {
        let grip = |id: &str, screen: Vec2, interaction: HandleInteraction| ResolvedHandle {
            entity: Entity::from_bits(1),
            id: id.into(),
            label: id.into(),
            position: Vec3::ZERO,
            screen_position: screen,
            render_style: HandleRenderStyle::Vertex,
            interaction,
        };
        let corner = HandleInteraction::Transform {
            mode: TransformMode::Moving,
            axis: AxisConstraint::None,
            pivot_override: None,
        };
        let endpoint = HandleInteraction::Authored {
            handle_id: "start".into(),
        };
        let pointer = Vec2::new(496., 504.);
        // Either order, and with the transform corners marginally nearer.
        for offset in [0.0_f32, 0.2, -0.2] {
            for authored_first in [true, false] {
                let mut grips = vec![
                    grip(
                        "start",
                        pointer + Vec2::new(offset.abs() + 0.3, 0.),
                        endpoint.clone(),
                    ),
                    grip("front", pointer + Vec2::new(0.1, 0.), corner.clone()),
                    grip("back", pointer, corner.clone()),
                ];
                if !authored_first {
                    grips.reverse();
                }
                let picked = grips.into_iter().pipe_nearest(pointer, 12.0).unwrap();
                assert_eq!(picked.id, "start", "offset {offset} first {authored_first}");
            }
        }
        // A corner clearly nearer than the aperture-tie still wins.
        let far_endpoint = grip("start", pointer + Vec2::new(6., 0.), endpoint);
        let near_corner = grip("front", pointer, corner);
        assert_eq!(
            vec![far_endpoint, near_corner]
                .into_iter()
                .pipe_nearest(pointer, 12.0)
                .unwrap()
                .id,
            "front"
        );
    }

    #[test]
    fn planner_refusal_is_visible_while_dragging_and_release_commits_nothing() {
        use crate::plugins::{
            authored_edit_plan::modifiers::{EditPlanModifiers, OrderedEditModifier},
            guide_line::{GuideLineFactory, GuideLineNode, GuideLineSnapshot},
        };
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(GuideLineFactory);
        world.insert_resource(registry);
        // Stand-in for hosting validation: the same planner entry the command
        // and MCP routes use refuses a candidate that strands a hosted opening.
        let mut modifiers = EditPlanModifiers::default();
        modifiers
            .register(OrderedEditModifier::new(
                "test.hosting",
                100,
                "core.authored_changes",
                |_, _, draft| {
                    let strands = draft
                        .after
                        .iter()
                        .any(|s| s.handles().iter().any(|h| h.position.x > 1.0));
                    if strands {
                        draft
                            .context
                            .refusals
                            .push("hosted opening #4 would fall outside the wall".into());
                    }
                },
            ))
            .unwrap();
        world.insert_resource(modifiers);
        world.init_resource::<HandleContext>();
        world.init_resource::<HandleInteractionState>();
        world.init_resource::<InputOwnership>();
        world.init_resource::<StatusBarData>();
        world.init_resource::<SnapResult>();
        world.init_resource::<CursorWorldPos>();
        world.init_resource::<ButtonInput<KeyCode>>();
        world.init_resource::<ButtonInput<MouseButton>>();
        world.init_resource::<Messages<ApplyEntityChangesCommand>>();
        let before: BoxedEntity = GuideLineSnapshot {
            element_id: ElementId(1),
            anchor: Vec3::ZERO,
            direction: Vec3::Z,
            finite_length: None,
            visible: true,
            label: None,
        }
        .into();
        before.apply_to(&mut world);
        let entity = world
            .query_filtered::<Entity, With<GuideLineNode>>()
            .single(&world)
            .unwrap();
        world.entity_mut(entity).insert(Selected);
        let handles =
            build_display_handles(entity, &before, HandleDisplayMode::Combined, None, None)
                .unwrap();
        let drag_to = |world: &mut World, x: f32| {
            world.resource_mut::<SnapResult>().position = Some(Vec3::new(x, 0.0, 0.0));
            world
                .resource_mut::<ButtonInput<MouseButton>>()
                .press(MouseButton::Left);
            update_property_handle_drag(world);
            world.run_system_once(update_handle_status).unwrap();
        };
        world
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        world.resource_mut::<SnapResult>().position = Some(Vec3::new(0.5, 0.0, 0.0));
        begin_handle_drag(
            &mut world,
            PendingHandlePress {
                handle: handles[0].clone(),
                pressed_cursor_screen: Vec2::ZERO,
            },
        );
        // Valid candidate: no refusal.
        drag_to(&mut world, 0.5);
        let drag = world.resource::<HandleInteractionState>();
        assert_eq!(drag.property_drag_trace().unwrap().refusal, None);
        // Invalid candidate: refusal shown in trace data and status bar.
        drag_to(&mut world, 2.0);
        let trace = world
            .resource::<HandleInteractionState>()
            .property_drag_trace()
            .unwrap();
        let reason = trace.refusal.expect("refusal visible while dragging");
        assert!(reason.contains("hosted opening #4"));
        assert!(world.resource::<StatusBarData>().hint.contains(&reason));
        // Release: nothing is committed, and the reason stays visible.
        world
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        update_property_handle_drag(&mut world);
        assert_eq!(
            world
                .resource_mut::<Messages<ApplyEntityChangesCommand>>()
                .drain()
                .count(),
            0
        );
        assert!(!world
            .resource::<HandleInteractionState>()
            .property_drag_active());
        assert!(
            crate::plugins::ui::hint_text(world.resource::<StatusBarData>())
                .contains("hosted opening #4")
        );
    }

    #[test]
    fn move_grips_keep_their_screen_size_at_site_and_detail_scales() {
        let mut camera = Camera::default();
        camera.computed.target_info = Some(bevy::camera::RenderTargetInfo {
            physical_size: UVec2::new(800, 600),
            scale_factor: 1.,
        });
        for height in [0.5, 50., 1000.] {
            let mut projection = OrthographicProjection::default_3d();
            projection.area = Rect::new(-height, -height / 2., height, height / 2.);
            let radius = handle_world_radius(
                &camera,
                &GlobalTransform::IDENTITY,
                &Projection::Orthographic(projection),
                Vec3::ZERO,
            );
            assert!((radius * 2. / height * 600. - HANDLE_SCREEN_DIAMETER_PX).abs() < 1e-4);
        }
    }

    #[test]
    fn move_command_from_chrome_arms_handles_without_releasing_ui_capture() {
        let mut world = World::new();
        world.insert_resource(InputOwnership::UiCapture);
        world.init_resource::<TransformState>();
        world.init_resource::<HandleInteractionState>();
        world.init_resource::<HandleContext>();
        world.init_resource::<StatusBarData>();
        world.spawn(Selected);

        arm_move_handles(&mut world).expect("toolbar Move command");
        assert_eq!(
            world.resource::<HandleContext>().display_mode,
            HandleDisplayMode::Move
        );
        assert!(world.resource::<InputOwnership>().is_ui_capture());

        // Chrome owns the pointer while a transform remains active beneath it.
        // A toolbar command must not clear/re-arm that ongoing gesture.
        world.resource_mut::<TransformState>().mode = TransformMode::Moving;
        assert!(arm_move_handles(&mut world).is_err());
        world.resource_mut::<TransformState>().mode = TransformMode::Idle;
        world.insert_resource(InputOwnership::Modal(
            crate::plugins::input_ownership::ModalKind::HandleDrag,
        ));
        assert!(arm_move_handles(&mut world).is_err());
    }

    #[test]
    fn move_and_scale_handles_use_handle_position_as_anchor() {
        let handle_position = Vec3::new(1.0, 2.0, 3.0);
        let fallback = Some(Vec3::new(9.0, 9.0, 9.0));

        assert_eq!(
            transform_handle_initial_cursor(TransformMode::Moving, handle_position, fallback),
            Some(handle_position)
        );
        assert_eq!(
            transform_handle_initial_cursor(TransformMode::Scaling, handle_position, fallback),
            Some(handle_position)
        );
    }

    #[test]
    fn rotate_handles_keep_cursor_based_anchor() {
        let handle_position = Vec3::new(1.0, 2.0, 3.0);
        let fallback = Some(Vec3::new(9.0, 9.0, 9.0));

        assert_eq!(
            transform_handle_initial_cursor(TransformMode::Rotating, handle_position, fallback),
            fallback
        );
    }

    #[test]
    fn large_import_uses_bounded_transform_grips_without_snapshot_factory() {
        use crate::plugins::modeling::{
            primitives::TriangleMesh, snapshots::TriangleMeshBoundsCache,
        };
        let mut world = World::new();
        let mut vertices = vec![Vec3::ZERO; 100_000];
        vertices[0] = Vec3::new(5.0, 3.0, 6.0);
        let entity = world
            .spawn((
                ElementId(1),
                TriangleMesh {
                    vertices,
                    faces: vec![],
                    normals: None,
                    name: None,
                },
            ))
            .id();
        let cache =
            TriangleMeshBoundsCache::new(&world.entity(entity).get_ref::<TriangleMesh>().unwrap());
        world.entity_mut(entity).insert(cache);
        // Empty registry deliberately cannot capture any snapshot. The actual
        // display/hover path must still resolve this large raw mesh.
        let registry = CapabilityRegistry::default();
        assert!(resolve_entity_handles(
            &world,
            &registry,
            entity,
            &Camera::default(),
            &GlobalTransform::IDENTITY,
            HandleDisplayMode::Combined,
            None
        )
        .is_some());
        let handles = aggregate_transform_handles(
            &world,
            &registry,
            &[entity],
            HandleDisplayMode::Combined,
            None,
        )
        .unwrap();
        assert_eq!(handles.len(), 10);
        assert!(handles
            .iter()
            .all(|handle| matches!(handle.interaction, HandleInteraction::Transform { .. })));
        let bounds = entity_handle_bounds(&world, &registry, &world.entity(entity)).unwrap();
        assert_eq!(bounds.max, Vec3::new(5.0, 3.0, 6.0));
        world.increment_change_tick();
        world.get_mut::<TriangleMesh>(entity).unwrap().vertices[0] = Vec3::splat(9.0);
        assert_eq!(
            entity_handle_bounds(&world, &registry, &world.entity(entity))
                .unwrap()
                .max,
            Vec3::splat(9.0)
        );
    }

    #[test]
    fn group_handles_follow_the_same_oriented_frame_as_the_selection_box() {
        let snapshot = boxed_polyline(1, Vec3::ZERO, Vec3::new(2.0, 1.0, 4.0));
        let local = snapshot.bounds().unwrap();
        let frame = GroupFrame {
            translation: Vec3::new(10.0, 0.0, -3.0),
            rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
        };
        let transform_bounds = TransformHandleBounds { local, frame };

        let handles = build_display_handles(
            Entity::from_bits(10),
            &snapshot,
            HandleDisplayMode::Combined,
            None,
            Some(transform_bounds),
        )
        .unwrap();
        let move_handles = handles
            .iter()
            .filter(|handle| handle.id.starts_with("move_corner_"))
            .collect::<Vec<_>>();

        assert_eq!(move_handles.len(), 8);
        for (handle, local_corner) in move_handles.iter().zip(local.corners()) {
            assert!(handle
                .position
                .abs_diff_eq(frame.point_to_world(local_corner), 1e-5));
        }

        let rotate_grip = handles
            .iter()
            .find(|handle| handle.id == "rotate_yaw")
            .unwrap();
        let expected_grip =
            frame.point_to_world(local.center() + Vec3::X * yaw_ring_radius(&local));
        assert!(rotate_grip.position.abs_diff_eq(expected_grip, 1e-5));
        match rotate_grip.interaction {
            HandleInteraction::Transform {
                pivot_override: Some(pivot),
                ..
            } => assert!(pivot.abs_diff_eq(frame.point_to_world(local.center()), 1e-5)),
            _ => panic!("rotate grip must retain a world-space group pivot"),
        }
    }

    #[test]
    fn rotated_group_resolves_transform_bounds_in_its_selection_frame() {
        let mut world = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(PolylineFactory);
        world.insert_resource(registry);

        let local = EntityBounds {
            min: Vec3::ZERO,
            max: Vec3::new(2.0, 1.0, 4.0),
        };
        let frame = GroupFrame {
            translation: Vec3::new(10.0, 0.0, -3.0),
            rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
        };
        world.spawn((
            ElementId(1),
            Polyline {
                points: vec![
                    frame.point_to_world(local.min),
                    frame.point_to_world(local.max),
                ],
            },
        ));
        let group_entity = world
            .spawn((
                ElementId(2),
                GroupMembers {
                    name: "Cottage".into(),
                    member_ids: vec![ElementId(1)],
                    frame,
                    linked_model: None,
                },
            ))
            .id();
        let snapshot: BoxedEntity = GroupSnapshot {
            element_id: ElementId(2),
            name: "Cottage".into(),
            member_ids: vec![ElementId(1)],
            frame,
            composite: None,
            linked_model: None,
            cached_bounds: Some(EntityBounds {
                min: Vec3::new(10.0, 0.0, -5.0),
                max: Vec3::new(14.0, 1.0, -3.0),
            }),
        }
        .into();

        let entity_ref = world.entity(group_entity);
        let resolved = transform_handle_bounds(&world, &entity_ref, &snapshot).unwrap();

        assert!(resolved.local.min.abs_diff_eq(local.min, 1e-5));
        assert!(resolved.local.max.abs_diff_eq(local.max, 1e-5));
        assert_eq!(resolved.frame, frame);
    }
}
