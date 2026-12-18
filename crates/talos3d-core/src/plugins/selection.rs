use crate::plugins::commands::find_entity_by_element_id_readonly;
use bevy::{
    ecs::{system::SystemParam, world::EntityRef},
    input::{mouse::MouseButtonInput, ButtonState},
    picking::prelude::*,
    prelude::*,
    window::{PrimaryWindow, WindowEvent},
};
use bevy_egui::{egui, EguiContexts};

use crate::{
    authored_entity::{EntityBounds, EntityScope},
    capability_registry::{CapabilityRegistry, HitCandidate, SubobjectSelection},
    plugins::{
        camera::{orbit_modifier_pressed, pan_modifier_pressed, OrbitCamera},
        command_registry::{
            CommandCategory, CommandDescriptor, CommandRegistryAppExt, CommandResult,
        },
        commands::DeleteEntitiesCommand,
        cursor::cursor_window_position,
        definition_preview_scene::PreviewOnly,
        face_edit::FaceEditContext,
        handles::HandleInteractionState,
        identity::ElementId,
        input_ownership::{InputOwnership, InputPhase},
        layers::{entity_on_visible_layer, LayerAssignment, LayerRegistry, DEFAULT_LAYER_NAME},
        lighting::{SceneLightNode, SceneLightObjectVisibility},
        modeling::{
            group::{
                collect_group_members_recursive, find_group_for_member, GroupEditContext,
                GroupEditMuted, GroupMembers,
            },
            occurrence::{GeneratedOccurrencePart, OccurrenceIdentity},
            primitive_trait::{ray_aabb_intersection, Primitive},
            primitives::ShapeRotation,
            profile_feature::{FaceProfileFeature, FeatureOperand},
            void_declaration::OpeningContext,
        },
        render_pipeline::WireframeSurfaceVisibilityOverride,
        tools::ActiveTool,
        transform::{
            ActiveTransformPreview, PivotPoint, TransformMode, TransformState,
            TransformVisualSystems,
        },
        ui::StatusBarData,
    },
};

/// How far above a plan symbol another surface must be to be picked instead.
const PLAN_SYMBOL_PICK_PRIORITY_M: f32 = 0.3;
const SELECTION_HIGHLIGHT_COLOR: Color = Color::srgb(0.15, 0.5, 1.0);
const ACTIVE_TRANSFORM_HIGHLIGHT_COLOR: Color = Color::srgba(1.0, 0.8, 0.2, 0.5);
const BOX_SELECT_WINDOW_COLOR: Color = Color::srgba(0.2, 0.5, 1.0, 0.15);
const BOX_SELECT_CROSSING_COLOR: Color = Color::srgba(0.2, 1.0, 0.5, 0.15);
const BOX_SELECT_WINDOW_BORDER: Color = Color::srgba(0.3, 0.6, 1.0, 0.8);
const BOX_SELECT_CROSSING_BORDER: Color = Color::srgba(0.3, 1.0, 0.6, 0.8);
const BOX_SELECT_DRAG_THRESHOLD: f32 = 5.0;
const SELECTION_CLICK_SLOP_PX: f32 = 6.0;
const SCREEN_BOUNDS_INTERIOR_MAX_AREA_PX2: f32 = 60.0 * 60.0;
const SCREEN_BOUNDS_OUTLINE_TOLERANCE_PX: f32 = 8.0;

type BoxSelectEntityQueryItem = (
    Entity,
    &'static ElementId,
    &'static GlobalTransform,
    Option<&'static Visibility>,
    Option<&'static LayerAssignment>,
    Has<GroupMembers>,
    Option<&'static bevy::camera::primitives::Aabb>,
    Has<SceneLightNode>,
    Has<GroupEditMuted>,
    Has<OpeningContext>,
    Option<&'static FaceProfileFeature>,
    Option<&'static ShapeRotation>,
);
type BoxSelectGeneratedOccurrenceQueryItem = (
    Entity,
    &'static GeneratedOccurrencePart,
    &'static GlobalTransform,
    Option<&'static Visibility>,
    Option<&'static bevy::camera::primitives::Aabb>,
);
type BoxSelectOccurrenceOwnerQueryItem = (
    Entity,
    &'static ElementId,
    Option<&'static LayerAssignment>,
    Has<GroupEditMuted>,
);
type GroupMembershipQueryItem = (Entity, &'static ElementId, &'static GroupMembers);

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum SelectionInputSystems {
    /// Buffers this frame's pointer edges for the systems below.
    PointerEvents,
    Marquee,
    Click,
    Escape,
}

pub struct SelectionPlugin;

impl Plugin for SelectionPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<DoubleClickTracker>()
            .init_resource::<DoubleClickSettings>()
            .init_resource::<BoxSelectState>()
            .init_resource::<SelectionPressCapture>()
            .init_resource::<SelectionPointerEvents>()
            .init_resource::<PreviousGroupEditContext>()
            .init_resource::<GroupEditFocusSettings>()
            .init_resource::<OccurrenceEditContext>()
            .init_resource::<PreviousOccurrenceEditContext>()
            .register_toggle_command(
                CommandDescriptor {
                    id: "view.toggle_group_focus_hide".to_string(),
                    label: "Hide Outside Active Group".to_string(),
                    description: "While editing a group, switch other geometry between muted and hidden focus presentation.".to_string(),
                    category: CommandCategory::View,
                    parameters: Some(serde_json::json!({
                        "type": "object",
                        "properties": {
                            "enabled": {
                                "type": "boolean",
                                "description": "Hide outside geometry when true; show it muted when false. Omit to toggle."
                            }
                        }
                    })),
                    default_shortcut: None,
                    icon: None,
                    hint: Some("Hide or mute geometry outside the group being edited".to_string()),
                    requires_selection: false,
                    show_in_menu: true,
                    version: 1,
                    activates_tool: None,
                    capability_id: None,
                },
                execute_toggle_group_focus_hide,
                group_focus_hides_outside,
            )
            .register_command(
                CommandDescriptor {
                    id: "modeling.enter_selected_group".to_string(),
                    label: "Enter Selected Group".to_string(),
                    description: "Descend into a selected group or occurrence, or edit a primitive — the same entry the double-click gesture performs. Imported meshes stay selected.".to_string(),
                    category: CommandCategory::Edit,
                    parameters: None,
                    default_shortcut: None,
                    icon: None,
                    hint: Some("Edit the parts inside the selected aggregate".to_string()),
                    requires_selection: true,
                    show_in_menu: true,
                    version: 1,
                    activates_tool: None,
                    capability_id: None,
                },
                execute_enter_selected_group,
            )
            .register_command(
                CommandDescriptor {
                    id: "modeling.edit_selected_faces".to_string(),
                    label: "Edit Faces".to_string(),
                    description: "Explicitly edit faces of the selected primitive, mesh or boolean result. Imported meshes never enter this mode automatically.".to_string(),
                    category: CommandCategory::Edit,
                    parameters: None, default_shortcut: None, icon: None, hint: None,
                    requires_selection: true, show_in_menu: true, version: 1,
                    activates_tool: None, capability_id: None,
                }, execute_edit_selected_faces,
            )
            .register_command(
                CommandDescriptor {
                    id: "modeling.exit_edit_context".to_string(),
                    label: "Exit Group".to_string(),
                    description: "Leave the innermost active face/occurrence/group edit context, like pressing Escape.".to_string(),
                    category: CommandCategory::Edit,
                    parameters: None,
                    default_shortcut: None,
                    icon: None,
                    hint: Some("Return to the parent editing context".to_string()),
                    requires_selection: false,
                    show_in_menu: true,
                    version: 1,
                    activates_tool: None,
                    capability_id: None,
                },
                execute_exit_edit_context,
            )
            .add_systems(
                Update,
                (
                    (
                        handle_box_select.in_set(SelectionInputSystems::Marquee),
                        handle_selection_click.in_set(SelectionInputSystems::Click),
                        draw_box_select_rect,
                    )
                        .chain()
                        .in_set(InputPhase::ToolInput)
                        .run_if(in_state(ActiveTool::Select)),
                    // Before modal input, so a click that confirms a modal
                    // transform is consumed there and never also selects.
                    collect_selection_pointer_events
                        .in_set(SelectionInputSystems::PointerEvents)
                        .after(InputPhase::SyncOwnership)
                        .before(InputPhase::ModalInput)
                        .before(handle_box_select)
                        .before(handle_selection_click),
                    handle_group_escape
                        .in_set(SelectionInputSystems::Escape)
                        .in_set(InputPhase::ToolInput)
                        .run_if(in_state(ActiveTool::Select)),
                    handle_delete_shortcut
                        .in_set(InputPhase::ToolInput)
                        .run_if(in_state(ActiveTool::Select)),
                    include_backfaces_for_selection_picking,
                    update_selection_status,
                    update_group_edit_muting
                        .after(SelectionInputSystems::Click)
                        .after(SelectionInputSystems::Escape),
                    draw_selected_outlines
                        .after(TransformVisualSystems::PreviewUpdate)
                        .before(TransformVisualSystems::PreviewDraw),
                ),
            )
            .add_systems(PostUpdate, normalize_selection_boundaries);
    }
}

#[derive(Resource, Default)]
pub(crate) struct BoxSelectState {
    drag_start: Option<Vec2>,
    is_dragging: bool,
    /// Set on the frame a box-drag completes so the click handler skips.
    just_completed: bool,
}

impl BoxSelectState {
    pub(crate) fn owns_pointer(&self) -> bool {
        self.is_dragging || self.just_completed
    }
}

#[derive(Resource, Default)]
struct SelectionPressCapture {
    face: Option<crate::capability_registry::FaceHitCandidate>,
    entity: Option<Entity>,
    cursor_screen: Option<Vec2>,
    additive: bool,
    step_out: bool,
}

#[derive(Component)]
pub struct Selected;

/// Presentation preference for geometry outside the active group-edit context.
///
/// Selectability is context-driven in both modes. This resource changes only
/// whether the non-interactive geometry remains visible as a muted reference or
/// is completely hidden for maximum focus.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GroupEditFocusSettings {
    pub hide_outside: bool,
}

/// Marks an authored product that remains directly selectable even when it is
/// nested inside physical groups.
///
/// Use this for independently editable semantic children whose own context
/// commands and transform contracts must remain reachable without entering
/// every aggregate group first.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct DirectSelection;

/// Redirects selection of one authored entity to another authored entity.
///
/// This is a runtime interaction contract, not model ownership or persistence.
/// Capabilities use it when a lower-level authored feature is visibly covered
/// by an independently editable semantic product. For example, an
/// architectural opening can proxy selection to the window occurrence that
/// fills it, keeping the product's hosting/context commands reachable without
/// making the opening a generated occurrence part.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionProxy(pub ElementId);

/// Apply a list-panel row click to the ECS selection set, mirroring viewport
/// selection semantics: exclusive by default, toggle when `additive` (the row
/// was clicked with Cmd/Ctrl or Shift held). Shared by every panel that drives
/// selection from a clickable list (Outliner, Layers, Dependency graph) so they
/// behave identically.
pub fn apply_click_selection(
    commands: &mut Commands,
    current: &std::collections::HashSet<Entity>,
    target: Entity,
    additive: bool,
) {
    if additive {
        if current.contains(&target) {
            commands.entity(target).remove::<Selected>();
        } else {
            commands.entity(target).insert(Selected);
        }
    } else {
        for entity in current {
            if *entity != target {
                commands.entity(*entity).remove::<Selected>();
            }
        }
        commands.entity(target).insert(Selected);
    }
}

/// Enforce the selection *boundary* rules on an already-selected entity, without
/// re-running viewport hit resolution.
///
/// [`resolve_entity_for_selection`] answers "the user clicked this pixel — which
/// aggregate did they mean?", so at root context it promotes a hit to its
/// top-level group. That is right for a raycast, and wrong for a selection the
/// user named explicitly: an Outliner/Layers row click, or a model-api
/// `set_selection`, already identifies the exact element. Re-resolving those
/// every frame collapsed every nested group, wall and opening up to the
/// outermost group, so only [`DirectSelection`] entities stayed selectable.
///
/// This keeps the entity the caller asked for and only drops it when it is
/// genuinely not selectable right now: muted, on a locked layer, or outside the
/// group being edited.
pub fn retain_selected_entity(world: &World, entity: Entity) -> Option<Entity> {
    if super::object_locks::entity_locked(world, entity) {
        return None;
    }
    let entity = redirect_selection_proxy_to_target(world, entity);
    if super::object_locks::entity_locked(world, entity)
        || world.get::<GroupEditMuted>(entity).is_some()
    {
        return None;
    }
    if world
        .get_resource::<crate::plugins::layers::LayerRegistry>()
        .is_some()
        && crate::plugins::layers::entity_on_locked_layer(world, entity)
    {
        return None;
    }

    if let Some(part) = world.get::<GeneratedOccurrencePart>(entity) {
        return resolve_generated_part_for_selection(world, entity, part);
    }
    if world
        .get_resource::<OccurrenceEditContext>()
        .is_some_and(|context| !context.is_root())
    {
        return None;
    }
    let element_id = world.get::<ElementId>(entity).copied()?;
    if world.get::<DirectSelection>(entity).is_some() {
        return Some(entity);
    }

    let edit_context = world
        .get_resource::<GroupEditContext>()
        .cloned()
        .unwrap_or_default();
    let Some(active_group_id) = edit_context.current_group() else {
        // At root every authored element is addressable on its own terms.
        return Some(entity);
    };

    // Inside an entered group, the context still bounds what may stay selected —
    // but anywhere in that group's subtree is fair game, not just direct
    // children, so naming a nested member explicitly keeps working.
    if element_id == active_group_id
        || collect_group_members_recursive(world, active_group_id).contains(&element_id)
    {
        return Some(entity);
    }

    None
}

fn normalize_selection_boundaries(world: &mut World) {
    let selected_entities: Vec<Entity> = world
        .query_filtered::<Entity, With<Selected>>()
        .iter(world)
        .collect();
    if selected_entities.is_empty() {
        return;
    }

    let mut target_entities = std::collections::HashSet::new();
    for entity in &selected_entities {
        if let Some(target) = retain_selected_entity(world, *entity) {
            target_entities.insert(target);
        }
    }

    if selected_entities.len() == target_entities.len()
        && selected_entities
            .iter()
            .all(|entity| target_entities.contains(entity))
    {
        return;
    }

    replace_selection(world, target_entities);
}

/// Filter that matches authored scene entities eligible for selection.
///
/// `Without<PreviewOnly>` ensures that synthetic preview-scene entities
/// (spawned by `DefinitionPreviewPlugin`) can never be selected by raycast
/// or box-select — even when they carry `GeneratedOccurrencePart`.
type MeshSelectableQueryFilter = (
    Or<(With<ElementId>, With<GeneratedOccurrencePart>)>,
    Without<PreviewOnly>,
    Without<OpeningContext>,
);

#[derive(SystemParam)]
struct SelectionHitTest<'w, 's> {
    ray_cast: MeshRayCast<'w, 's>,
    mesh_selectable_query: Query<'w, 's, (), MeshSelectableQueryFilter>,
    muted_query: Query<'w, 's, (), With<GroupEditMuted>>,
    visibility_query: Query<'w, 's, &'static Visibility>,
    wireframe_surface_visibility_query:
        Query<'w, 's, Option<&'static WireframeSurfaceVisibilityOverride>>,
    layer_assignment_query: Query<'w, 's, Option<&'static LayerAssignment>>,
    generated_part_query: Query<'w, 's, Option<&'static GeneratedOccurrencePart>>,
    element_layer_query: Query<'w, 's, (&'static ElementId, Option<&'static LayerAssignment>)>,
    layer_registry: Res<'w, LayerRegistry>,
    document_visibility: Option<Res<'w, crate::plugins::layers::DocumentVisibility>>,
    object_locks: Option<Res<'w, super::object_locks::DocumentLocks>>,
    element_id_query: Query<'w, 's, &'static ElementId>,
    face_profile_feature_query: Query<'w, 's, (), With<FaceProfileFeature>>,
}

/// Native WindowEvent retains pointer positions and button ordering even when
/// several clicks arrive between renders. MouseButtonInput is also consumed:
/// legacy injected input may emit that message without a WindowEvent.
/// Drain every frame, including when Select is inactive, so returning to Select
/// cannot replay events that belonged to another tool.
#[derive(Resource, Default)]
struct SelectionPointerEvents {
    edges: Vec<(ButtonState, Vec2, SelectionModifiers)>,
    last_position: Option<Vec2>,
}

#[derive(Clone, Copy)]
struct SelectionModifiers {
    additive: bool,
    individual: bool,
    navigation: bool,
}

impl SelectionModifiers {
    fn from_keys(keys: &ButtonInput<KeyCode>) -> Self {
        Self {
            additive: keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]),
            individual: keys.any_pressed([
                KeyCode::ControlLeft,
                KeyCode::ControlRight,
                KeyCode::SuperLeft,
                KeyCode::SuperRight,
            ]),
            navigation: orbit_modifier_pressed(keys) || pan_modifier_pressed(keys),
        }
    }
}

fn collect_selection_pointer_events(
    mut windows: MessageReader<WindowEvent>,
    mut buttons: MessageReader<MouseButtonInput>,
    keys: Res<ButtonInput<KeyCode>>,
    primary: Query<(Entity, &Window), With<PrimaryWindow>>,
    mut pointer: ResMut<SelectionPointerEvents>,
    active_tool: Option<Res<State<ActiveTool>>>,
    mut capture: ResMut<SelectionPressCapture>,
    mut tracker: ResMut<DoubleClickTracker>,
) {
    pointer.edges.clear();
    let Ok((window_id, window)) = primary.single() else {
        windows.clear();
        buttons.clear();
        return;
    };
    let fallback_position = cursor_window_position(window);
    let mut position = pointer.last_position.or(fallback_position);
    let events: Vec<_> = windows.read().collect();
    // ButtonInput already contains the END-of-frame keyboard state. Rewind
    // this ordered batch, then replay it to capture modifiers at each click.
    // Otherwise Cmd-down/click/Cmd-up between renders becomes a plain click.
    let mut event_keys = keys.clone();
    for event in events.iter().rev() {
        if let WindowEvent::KeyboardInput(event) = event {
            if event.window == window_id && !event.repeat {
                match event.state {
                    ButtonState::Pressed => event_keys.release(event.key_code),
                    ButtonState::Released => event_keys.press(event.key_code),
                }
            }
        }
    }
    for event in events {
        match event {
            WindowEvent::KeyboardInput(event) if event.window == window_id => match event.state {
                ButtonState::Pressed => event_keys.press(event.key_code),
                ButtonState::Released => event_keys.release(event.key_code),
            },
            WindowEvent::CursorMoved(event) if event.window == window_id => {
                position = Some(event.position);
            }
            WindowEvent::MouseButtonInput(event)
                if event.window == window_id && event.button == MouseButton::Left =>
            {
                if let Some(position) = position {
                    pointer.edges.push((
                        event.state,
                        position,
                        SelectionModifiers::from_keys(&event_keys),
                    ));
                }
            }
            _ => {}
        }
    }
    let native_edges = !pointer.edges.is_empty();
    for event in buttons.read() {
        if !native_edges && event.window == window_id && event.button == MouseButton::Left {
            if let Some(position) = fallback_position {
                pointer
                    .edges
                    .push((event.state, position, SelectionModifiers::from_keys(&keys)));
            }
        }
    }
    pointer.last_position = if native_edges {
        position
    } else {
        fallback_position.or(position)
    };
    if active_tool.is_some_and(|tool| *tool.get() != ActiveTool::Select) {
        pointer.edges.clear();
        *capture = SelectionPressCapture::default();
        tracker.last_click_entity = None;
    }
}

/// Queues a primary press edge as the native window would, for tests.
#[cfg(test)]
pub(crate) fn inject_press_edge_for_test(world: &mut World, position: Vec2) {
    world.init_resource::<SelectionPointerEvents>();
    world.init_resource::<SelectionPressCapture>();
    world.init_resource::<DoubleClickTracker>();
    world.resource_mut::<SelectionPointerEvents>().edges.push((
        ButtonState::Pressed,
        position,
        SelectionModifiers {
            additive: false,
            individual: false,
            navigation: false,
        },
    ));
}

/// Number of queued, unconsumed pointer edges, for tests.
#[cfg(test)]
pub(crate) fn pending_pointer_edges_for_test(world: &World) -> usize {
    world
        .get_resource::<SelectionPointerEvents>()
        .map_or(0, |pointer| pointer.edges.len())
}

/// Shared press-time coordinates for grips and object selection. The window's
/// current cursor may already be at the drag endpoint when this frame starts.
pub(crate) fn primary_press_position(world: &World) -> Option<Vec2> {
    world
        .get_resource::<SelectionPointerEvents>()?
        .edges
        .iter()
        .find_map(|(state, position, modifiers)| {
            (*state == ButtonState::Pressed && !modifiers.navigation).then_some(*position)
        })
}

pub(crate) fn consume_primary_pointer_gesture(world: &mut World) {
    if let Some(mut pointer) = world.get_resource_mut::<SelectionPointerEvents>() {
        pointer.edges.clear();
        cancel_selection_click(world);
    }
}

fn cancel_selection_click(world: &mut World) {
    *world.resource_mut::<SelectionPressCapture>() = SelectionPressCapture::default();
    world.resource_mut::<DoubleClickTracker>().last_click_entity = None;
}

fn handle_selection_click(world: &mut World) {
    let edges = std::mem::take(&mut world.resource_mut::<SelectionPointerEvents>().edges);
    let ownership = world.resource::<InputOwnership>();
    let handle_is_busy = world.resource::<HandleInteractionState>().is_busy();
    let box_dragging = world.resource::<BoxSelectState>().is_dragging;
    let box_just_completed = world.resource::<BoxSelectState>().just_completed;
    if !ownership.is_idle() || handle_is_busy || box_dragging || box_just_completed {
        cancel_selection_click(world);
        return;
    }
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    // Reuse the physical hit for stationary multi-clicks. Only semantic target
    // resolution repeats after descent; no new per-frame picking path is added.
    let mut cached_hit: Option<(Vec2, Option<Entity>)> = None;
    for (state, position, modifiers) in edges {
        if modifiers.navigation {
            cancel_selection_click(world);
            continue;
        }
        match state {
            ButtonState::Pressed => {
                let raw_hit = if let Some((_, hit)) = cached_hit.filter(|(p, _)| *p == position) {
                    hit
                } else {
                    let Some(ray) = viewport_pick_ray(world, position) else {
                        cancel_selection_click(world);
                        continue;
                    };
                    let hit = selection_hit_entity(world, ray, position);
                    cached_hit = Some((position, hit));
                    hit
                };
                capture_selection_press(
                    world,
                    raw_hit,
                    position,
                    modifiers.additive,
                    modifiers.individual,
                );
            }
            ButtonState::Released => complete_selection_release(world, position, now),
        }
    }
}

/// The orbit camera's pick ray through a window position.
pub(crate) fn viewport_pick_ray(world: &World, position: Vec2) -> Option<Ray3d> {
    let mut cameras =
        world.try_query_filtered::<(&Camera, &GlobalTransform), With<OrbitCamera>>()?;
    let (camera, transform) = cameras.iter(world).next()?;
    let ray = crate::plugins::scene_ray::pick_ray_at(camera, transform, position)?;
    Some(crate::plugins::drafting::plan_cut::below_plan_cut(
        world, ray,
    ))
}

/// Make `targets` exactly the selection. Entities already selected and still
/// targeted keep their `Selected` component untouched, so change detection
/// sees only real changes.
pub(crate) fn replace_selection(world: &mut World, targets: impl IntoIterator<Item = Entity>) {
    let targets: std::collections::HashSet<Entity> = targets.into_iter().collect();
    let current: Vec<Entity> = world
        .query_filtered::<Entity, With<Selected>>()
        .iter(world)
        .collect();
    for entity in current {
        if !targets.contains(&entity) {
            world.entity_mut(entity).remove::<Selected>();
        }
    }
    for entity in targets {
        if let Ok(mut entity) = world.get_entity_mut(entity) {
            entity.insert_if_new(Selected);
        }
    }
}

/// A right-click on an object addresses that object: when the pointer is over
/// something that is not already (part of) the selection, select it the way a
/// plain left click would, so the context menu and its "Properties…" entry act
/// on what was clicked. A right-click on empty space, on locked geometry or
/// inside the current selection leaves the selection unchanged.
///
/// Returns the individual authored object under the pointer (what a
/// Ctrl/Cmd-click would address) when it differs from the selected aggregate,
/// so the menu can offer that object's properties directly, e.g. a door
/// inside a building group.
///
/// One camera ray and the same hit/target resolution as a left click, run once
/// per right-click; no per-frame picking is added.
pub(crate) fn select_for_context_menu(world: &mut World, position: Vec2) -> Option<ElementId> {
    // By the time this runs the open menu has captured UI input; only a
    // running modal operator or face editing keeps the selection as it is.
    if world.resource::<InputOwnership>().is_modal()
        || world.resource::<FaceEditContext>().is_active()
    {
        return None;
    }
    let ray = viewport_pick_ray(world, position)?;
    let hit = selection_hit_entity(world, ray, position);
    let target = resolve_selection_click_target_with_individual(world, hit, false)
        .entity
        .filter(|entity| !super::object_locks::entity_locked(world, *entity))?;
    let individual = resolve_selection_click_target_with_individual(world, hit, true)
        .entity
        .filter(|entity| *entity != target)
        .and_then(|entity| world.get::<ElementId>(entity).copied());
    if world.get::<Selected>(target).is_some() {
        return individual;
    }
    // Panels follow the `Selected` component themselves (the Outliner reveals
    // the new selection, the inspector loads it); nothing is called here.
    replace_selection(world, [target]);
    individual
}

fn capture_selection_press(
    world: &mut World,
    raw_hit_entity: Option<Entity>,
    cursor_position: Vec2,
    additive: bool,
    individual: bool,
) -> Option<Entity> {
    if let Some(mut tracker) = world.get_resource_mut::<DoubleClickTracker>() {
        if tracker
            .last_click_position
            .is_some_and(|last| last.distance(cursor_position) > SELECTION_CLICK_SLOP_PX)
        {
            tracker.last_click_entity = None;
        }
    }
    let step_out = !additive
        && !individual
        && selection_has_outer_level(world)
        && click_is_outside_selection(world, raw_hit_entity, cursor_position);
    // Face/edge picking owns clicks inside the edited solid. Only a click
    // outside it belongs to object-level navigation.
    if world.resource::<FaceEditContext>().is_active() && !step_out {
        cancel_selection_click(world);
        return None;
    }
    let target = if step_out {
        None
    } else {
        resolve_selection_click_target_with_individual(world, raw_hit_entity, individual).entity
    };
    // A selected container does not authorize editing a descendant face.
    // Resolve group/occurrence boundaries first, then require the actual
    // hit component itself to have been selected by an earlier click.
    let face = if !additive
        && !step_out
        && target == raw_hit_entity
        && target.is_some_and(|e| world.get::<Selected>(e).is_some())
    {
        raw_hit_entity.and_then(|entity| {
            if world.get::<GeneratedOccurrencePart>(entity).is_some() {
                return None;
            }
            let registry = world.get_resource::<CapabilityRegistry>()?;
            let entity_ref = world.get_entity(entity).ok()?;
            let factory = registry
                .factories()
                .iter()
                .find(|f| f.allows_automatic_face_edit(&entity_ref))?;
            let ray = viewport_pick_ray(world, cursor_position)?;
            factory.hit_test_face(world, entity, ray)
        })
    } else {
        None
    };
    let mut press_capture = world.resource_mut::<SelectionPressCapture>();
    press_capture.face = face;
    press_capture.entity = target;
    press_capture.cursor_screen = Some(cursor_position);
    press_capture.additive = additive;
    press_capture.step_out = step_out;
    target
}

fn complete_selection_release(world: &mut World, cursor_position: Vec2, now: f64) {
    let mut press_capture = world.resource_mut::<SelectionPressCapture>();

    // An unmatched release (UI/modal capture or another window) is not a click.
    if press_capture.cursor_screen.is_none() {
        return;
    }
    let moved_too_far = press_capture
        .cursor_screen
        .map(|press| press.distance(cursor_position) > SELECTION_CLICK_SLOP_PX)
        .unwrap_or(false);
    let additive_selection = press_capture.additive;
    let hit_entity = press_capture.entity.take();
    let face = press_capture.face.take();
    let step_out = std::mem::take(&mut press_capture.step_out);
    press_capture.cursor_screen = None;
    press_capture.additive = false;

    if moved_too_far {
        world.resource_mut::<DoubleClickTracker>().last_click_entity = None;
        return;
    }
    world
        .resource_mut::<DoubleClickTracker>()
        .last_click_position = Some(cursor_position);

    if step_out {
        step_out_selection(world);
    } else if let Some(face) = face {
        crate::plugins::modeling::face_sketch::select_hit(world, face);
        world.resource_mut::<DoubleClickTracker>().last_click_entity = None;
    } else {
        complete_selection_click(world, hit_entity, additive_selection, now);
    }
}

/// Complete one press/release click as a single interaction transaction.
///
/// Group entry used to run independently on the press while ordinary selection
/// completed on release. The release then applied the target captured in the old
/// edit context, which could reselect the entered group or one of its ancestors.
/// Keeping selection and double-click entry together at the accepted release
/// boundary makes recursive descent consume one stable target at a time.
fn complete_selection_click(
    world: &mut World,
    hit_entity: Option<Entity>,
    additive_selection: bool,
    now: f64,
) {
    let hit_entity =
        hit_entity.filter(|entity| !super::object_locks::entity_locked(world, *entity));
    match hit_entity {
        Some(entity) if additive_selection => {
            if world.get::<Selected>(entity).is_some() {
                world.entity_mut(entity).remove::<Selected>();
            } else {
                world.entity_mut(entity).insert(Selected);
            }
        }
        Some(entity) => replace_selection(world, [entity]),
        None if !additive_selection => {
            crate::plugins::command_registry::clear_object_selection(world)
        }
        None => {}
    }

    handle_completed_double_click(world, hit_entity, now);
    crate::plugins::outliner::request_selection_reveal(world);
}

/// The object whose selection box bounds a plain click. An entered aggregate
/// remains the subject even when descent has cleared its Selected marker.
fn selection_subject(world: &mut World) -> Option<Entity> {
    if let Some(entity) = world.resource::<FaceEditContext>().entity {
        return Some(entity);
    }
    let selected: Vec<Entity> = world
        .query_filtered::<Entity, With<Selected>>()
        .iter(world)
        .collect();
    match selected.as_slice() {
        [entity] => return Some(*entity),
        [] => {}
        _ => return None,
    }
    let id = world
        .get_resource::<OccurrenceEditContext>()
        .and_then(|context| context.current_occurrence())
        .or_else(|| world.resource::<GroupEditContext>().current_group())?;
    find_entity_by_element_id_readonly(world, id)
}

fn click_is_outside_selection(world: &mut World, hit: Option<Entity>, position: Vec2) -> bool {
    let Some(subject) = selection_subject(world) else {
        return false;
    };
    // Match the selection box, including gaps between an assembly's parts.
    // Reuse authored bounds and Bevy's camera ray; no additional scene raycast,
    // per-frame geometry walk, or separate hierarchy is introduced.
    let ray = viewport_pick_ray(world, position);
    if let (Some(ray), Some(members)) = (ray, world.get::<GroupMembers>(subject)) {
        if !members.frame.is_identity() && world.contains_resource::<CapabilityRegistry>() {
            if let Some(bounds) =
                crate::plugins::modeling::group::compute_group_bounds_in_frame_from_world(
                    world,
                    &members.member_ids,
                    &members.frame,
                )
            {
                let inverse = members.frame.rotation.inverse();
                let local_ray = Ray3d::new(
                    inverse * (ray.origin - members.frame.translation),
                    Dir3::new_unchecked(inverse * *ray.direction),
                );
                return ray_aabb_intersection(local_ray, bounds.min, bounds.max).is_none();
            }
        }
    }
    let bounds = world
        .get_resource::<CapabilityRegistry>()
        .and_then(|registry| {
            world
                .get_entity(subject)
                .ok()
                .and_then(|entity| registry.capture_snapshot(&entity, world))
                .and_then(|snapshot| snapshot.bounds())
        });
    if let (Some(bounds), Some(ray)) = (bounds, ray) {
        return ray_aabb_intersection(ray, bounds.min, bounds.max).is_none();
    }
    !hit.is_some_and(|hit| {
        let hit = redirect_selection_proxy_to_target(world, hit);
        if hit == subject {
            return true;
        }
        let subject_id = world.get::<ElementId>(subject).copied();
        let hit_id = world
            .get::<GeneratedOccurrencePart>(hit)
            .map(|part| part.owner)
            .or_else(|| world.get::<ElementId>(hit).copied());
        subject_id.is_some()
            && (subject_id == hit_id
                || world.get::<GroupMembers>(subject).is_some()
                    && hit_id.is_some_and(|id| {
                        collect_group_members_recursive(world, subject_id.unwrap()).contains(&id)
                    }))
    })
}

/// Whether an outside click has somewhere to step out to: an entered edit
/// context, or a selected part of an aggregate. A top-level selection has
/// none, so an outside click there is an ordinary click: it selects what it
/// lands on, or clears the selection over empty space.
fn selection_has_outer_level(world: &mut World) -> bool {
    if world.resource::<FaceEditContext>().is_active()
        || !world.resource::<GroupEditContext>().is_root()
        || world
            .get_resource::<OccurrenceEditContext>()
            .is_some_and(|context| !context.is_root())
    {
        return true;
    }
    let selected: Vec<Entity> = world
        .query_filtered::<Entity, With<Selected>>()
        .iter(world)
        .collect();
    selected.iter().any(|entity| {
        world.get::<GeneratedOccurrencePart>(*entity).is_some()
            || world
                .get::<ElementId>(*entity)
                .is_some_and(|id| find_group_for_member(world, *id).is_some())
    })
}

/// Step to the enclosing authored aggregate without selecting the geometry
/// behind the click. Context exit is shared with Escape and the model command.
fn step_out_selection(world: &mut World) {
    if world.resource::<FaceEditContext>().is_active() {
        exit_edit_context(world);
        return;
    }
    let selected: Vec<Entity> = world
        .query_filtered::<Entity, With<Selected>>()
        .iter(world)
        .collect();
    if let [subject] = selected.as_slice() {
        let parent = world
            .get::<GeneratedOccurrencePart>(*subject)
            .map(|part| part.owner)
            .or_else(|| {
                world
                    .get::<ElementId>(*subject)
                    .and_then(|id| find_group_for_member(world, *id))
            });
        // Pop only the contexts that would exclude the parent selection.
        if let Some(parent) = parent {
            if world
                .get_resource::<OccurrenceEditContext>()
                .is_some_and(|context| context.stack.contains(&parent))
            {
                exit_edit_context(world);
            }
            while world.resource::<GroupEditContext>().stack.contains(&parent) {
                exit_edit_context(world);
            }
        }
        // exit_edit_context may have reselected the exited aggregate.
        let parent = parent.and_then(|id| find_entity_by_element_id_readonly(world, id));
        replace_selection(world, parent);
    } else {
        exit_edit_context(world);
    }
    world.insert_resource(PivotPoint::default());
    world.resource_mut::<DoubleClickTracker>().last_click_entity = None;
    crate::plugins::outliner::request_selection_reveal(world);
}

fn resolve_generated_part_for_selection(
    world: &World,
    entity: Entity,
    part: &GeneratedOccurrencePart,
) -> Option<Entity> {
    let owner = find_entity_by_element_id_readonly(world, part.owner)?;
    if crate::plugins::layers::entity_document_hidden(world, owner)
        || world
            .get_resource::<LayerRegistry>()
            .is_some_and(|_| crate::plugins::layers::entity_on_locked_layer(world, owner))
    {
        return None;
    }
    if let Some(active) = world
        .get_resource::<OccurrenceEditContext>()
        .and_then(|context| context.current_occurrence())
    {
        return (active == part.owner).then_some(entity);
    }
    resolve_entity_for_selection(world, owner)
}

pub fn resolve_entity_for_selection(world: &World, entity: Entity) -> Option<Entity> {
    if super::object_locks::entity_locked(world, entity) {
        return None;
    }
    let entity = redirect_selection_proxy_to_target(world, entity);
    if super::object_locks::entity_locked(world, entity)
        || world.get::<GroupEditMuted>(entity).is_some()
    {
        return None;
    }
    if world
        .get_resource::<crate::plugins::layers::LayerRegistry>()
        .is_some()
        && crate::plugins::layers::entity_on_locked_layer(world, entity)
    {
        return None;
    }

    if let Some(part) = world.get::<GeneratedOccurrencePart>(entity) {
        return resolve_generated_part_for_selection(world, entity, part);
    }
    if world
        .get_resource::<OccurrenceEditContext>()
        .is_some_and(|context| !context.is_root())
    {
        return None;
    }
    let element_id = world.get::<ElementId>(entity).copied()?;
    if world.get::<DirectSelection>(entity).is_some() {
        return Some(entity);
    }
    let edit_context = world
        .get_resource::<GroupEditContext>()
        .cloned()
        .unwrap_or_default();

    if edit_context.is_root() {
        return Some(redirect_hit_to_context_group(
            world,
            entity,
            element_id,
            &edit_context,
        ));
    }

    let Some(active_group_id) = edit_context.current_group() else {
        return Some(entity);
    };

    let redirected = redirect_hit_to_context_group(world, entity, element_id, &edit_context);
    if let Some(redirected_id) = world.get::<ElementId>(redirected).copied() {
        if is_direct_child_of_group(world, redirected_id, active_group_id) {
            return Some(redirected);
        }
    }
    if is_direct_child_of_group(world, element_id, active_group_id) {
        return Some(entity);
    }

    None
}

fn redirect_selection_proxy_to_target(world: &World, entity: Entity) -> Entity {
    let mut current = entity;
    let mut visited = std::collections::HashSet::new();
    visited.insert(current);

    loop {
        let Some(proxy) = world.get::<SelectionProxy>(current) else {
            return current;
        };
        let Some(target) = world.iter_entities().find_map(|candidate| {
            (candidate.get::<ElementId>().copied() == Some(proxy.0)).then_some(candidate.id())
        }) else {
            return current;
        };
        if !visited.insert(target) {
            return current;
        }
        current = target;
    }
}

#[derive(Default)]
struct SelectionClickTarget {
    entity: Option<Entity>,
}

#[cfg(test)]
fn individual_selection_requested(world: &World) -> bool {
    world
        .get_resource::<ButtonInput<KeyCode>>()
        .is_some_and(|keys| {
            [
                KeyCode::ControlLeft,
                KeyCode::ControlRight,
                KeyCode::SuperLeft,
                KeyCode::SuperRight,
            ]
            .iter()
            .any(|key| keys.pressed(*key))
        })
}

#[cfg(test)]
fn resolve_selection_click_target(
    world: &mut World,
    hit_entity: Option<Entity>,
) -> SelectionClickTarget {
    let individual = individual_selection_requested(world);
    resolve_selection_click_target_with_individual(world, hit_entity, individual)
}

fn resolve_selection_click_target_with_individual(
    world: &mut World,
    hit_entity: Option<Entity>,
    individual: bool,
) -> SelectionClickTarget {
    let Some(hit_entity) = hit_entity else {
        return SelectionClickTarget::default();
    };
    // In an entered occurrence the render part is the selectable subject.
    // Outside it, the stable authored owner still participates in group descent.
    if world
        .get_resource::<OccurrenceEditContext>()
        .is_some_and(|context| !context.is_root())
    {
        return SelectionClickTarget {
            entity: resolve_entity_for_selection(world, hit_entity),
        };
    }
    let entity = world
        .get::<GeneratedOccurrencePart>(hit_entity)
        .and_then(|part| find_entity_by_element_id_readonly(world, part.owner))
        .unwrap_or(hit_entity);
    let entity = redirect_selection_proxy_to_target(world, entity);
    let Some(element_id) = world.get::<ElementId>(entity).copied() else {
        return SelectionClickTarget::default();
    };
    let edit_context = world.resource::<GroupEditContext>().clone();

    // Ctrl/Cmd-click addresses the actual authored object through nested groups.
    // Generated occurrence parts still resolve to their stable authored owner.
    if individual {
        let eligible = resolve_entity_for_selection(world, entity).is_some();
        return SelectionClickTarget {
            entity: eligible.then_some(entity),
        };
    }

    // Preserve the user's explicit aggregate target across the two clicks of a
    // double-click. Group entities usually have no render mesh of their own, so
    // the second physical hit lands on a descendant. Re-resolving that leaf from
    // scratch can promote it to a larger ancestor (for example roof -> house)
    // before the double-click transaction gets a chance to enter the roof.
    if let Some(selected_group) = selected_group_containing(world, element_id) {
        return SelectionClickTarget {
            entity: Some(selected_group),
        };
    }

    if edit_context.is_root() {
        return SelectionClickTarget {
            entity: resolve_entity_for_selection(world, entity),
        };
    }

    let Some(active_group_id) = edit_context.current_group() else {
        return SelectionClickTarget {
            entity: Some(entity),
        };
    };

    let redirected = redirect_hit_to_context_group(world, entity, element_id, &edit_context);
    if let Some(redirected_id) = world.get::<ElementId>(redirected).copied() {
        if is_direct_child_of_group(world, redirected_id, active_group_id) {
            return SelectionClickTarget {
                entity: Some(redirected),
            };
        }
    }
    if is_direct_child_of_group(world, element_id, active_group_id) {
        return SelectionClickTarget {
            entity: Some(entity),
        };
    }

    // Outside geometry is never selected through an active context. The
    // accepted pointer release navigates out instead (see step_out_selection).
    SelectionClickTarget::default()
}

fn selected_group_containing(world: &World, hit_element_id: ElementId) -> Option<Entity> {
    let mut selected_query =
        world.try_query_filtered::<(Entity, &ElementId, &GroupMembers), With<Selected>>()?;
    let mut selected_groups = selected_query.iter(world);
    let (entity, group_id, _) = selected_groups.next()?;
    if selected_groups.next().is_some() {
        return None;
    }

    (*group_id == hit_element_id
        || collect_group_members_recursive(world, *group_id).contains(&hit_element_id))
    .then_some(entity)
}

#[derive(Resource, Default)]
struct DoubleClickTracker {
    last_click_time: f64,
    last_click_entity: Option<Entity>,
    last_click_position: Option<Vec2>,
}

pub const DEFAULT_DOUBLE_CLICK_THRESHOLD_SECONDS: f64 = 0.4;

/// How close together two clicks must land to count as a double-click.
///
/// A resource rather than a constant so automated UX runs can widen the window.
/// The gesture needs its two releases on separate frames (a press edge is only
/// visible for the frame it arrives in), so on a slow build three frames can
/// exceed 400 ms and descent becomes untestable through the live input path even
/// though it is correct. Interactive defaults are unchanged.
#[derive(Resource, Debug, Clone, Copy)]
pub struct DoubleClickSettings {
    pub threshold_seconds: f64,
}

impl Default for DoubleClickSettings {
    fn default() -> Self {
        Self {
            threshold_seconds: DEFAULT_DOUBLE_CLICK_THRESHOLD_SECONDS,
        }
    }
}

fn handle_completed_double_click(world: &mut World, clicked_entity: Option<Entity>, now: f64) {
    let Some(entity) = clicked_entity else {
        world.resource_mut::<DoubleClickTracker>().last_click_entity = None;
        return;
    };

    // Preserve the existing contract: double-click entry is available only for
    // one exclusively selected entity, never as a side effect of a multi-select.
    let selected: Vec<Entity> = world
        .query_filtered::<Entity, With<Selected>>()
        .iter(world)
        .collect();
    if selected.as_slice() != [entity] {
        world.resource_mut::<DoubleClickTracker>().last_click_entity = None;
        return;
    }

    let threshold_seconds = world
        .get_resource::<DoubleClickSettings>()
        .copied()
        .unwrap_or_default()
        .threshold_seconds;
    let is_double_click = {
        let mut tracker = world.resource_mut::<DoubleClickTracker>();
        let is_double_click = tracker.last_click_entity == Some(entity)
            && (now - tracker.last_click_time) < threshold_seconds;
        if is_double_click {
            // A double-click is a consumed pair. Resetting prevents a rapid third
            // click from being interpreted as another hierarchy transition.
            tracker.last_click_entity = None;
        } else {
            tracker.last_click_time = now;
            tracker.last_click_entity = Some(entity);
        }
        is_double_click
    };
    if !is_double_click {
        return;
    }

    enter_edit_context_for_entity(world, entity);
}

/// Descend one level into `entity`: group, occurrence, or face editing.
///
/// The double-click gesture and the `modeling.enter_selected_group` command both
/// call this, so a pointer descent and a scripted/keyboard descent cannot drift
/// apart. Returns which context was entered, or `None` when the entity has no
/// `ElementId` or has not opted into automatic face editing.
pub(crate) fn enter_edit_context_for_entity(
    world: &mut World,
    entity: Entity,
) -> Option<&'static str> {
    let element_id = world.get::<ElementId>(entity).copied()?;
    let is_group = world.get::<GroupMembers>(entity).is_some();
    let is_occurrence = world.get::<OccurrenceIdentity>(entity).is_some();

    let entered = if is_group {
        let mut context = world.resource::<GroupEditContext>().clone();
        context.enter(element_id);
        world.insert_resource(context);
        let mut occurrence_context = world.resource::<OccurrenceEditContext>().clone();
        occurrence_context.reset();
        world.insert_resource(occurrence_context);
        "group"
    } else if is_occurrence {
        let mut occurrence_context = world.resource::<OccurrenceEditContext>().clone();
        occurrence_context.enter(element_id);
        world.insert_resource(occurrence_context);
        // Keep the containing group stack so Escape returns to that group.
        "occurrence"
    } else {
        let entity_ref = world.get_entity(entity).ok()?;
        let allowed = world
            .get_resource::<CapabilityRegistry>()
            .is_some_and(|registry| {
                registry
                    .factories()
                    .iter()
                    .any(|factory| factory.allows_automatic_face_edit(&entity_ref))
            });
        if !allowed {
            return None;
        }
        world
            .resource_mut::<FaceEditContext>()
            .enter(entity, element_id);
        "face"
    };
    world.entity_mut(entity).remove::<Selected>();
    Some(entered)
}

/// Pop one level of edit context, mirroring the Escape key.
pub(crate) fn exit_edit_context(world: &mut World) -> &'static str {
    let occurrence_active = world
        .get_resource::<OccurrenceEditContext>()
        .is_some_and(|context| !context.is_root());
    let exited_entity = world
        .get_resource::<FaceEditContext>()
        .and_then(|context| context.entity)
        .or_else(|| {
            let id = world
                .get_resource::<OccurrenceEditContext>()
                .and_then(|context| context.current_occurrence())
                .or_else(|| world.resource::<GroupEditContext>().current_group())?;
            find_entity_by_element_id_readonly(world, id)
        });
    let exited = if world
        .get_resource::<FaceEditContext>()
        .is_some_and(|context| context.is_active())
    {
        world.resource_mut::<FaceEditContext>().exit();
        "face"
    } else if occurrence_active {
        let mut context = world.resource::<OccurrenceEditContext>().clone();
        context.exit();
        world.insert_resource(context);
        "occurrence"
    } else {
        let mut context = world.resource::<GroupEditContext>().clone();
        context.exit();
        world.insert_resource(context);
        "group"
    };
    replace_selection(world, exited_entity);
    if exited == "face" {
        crate::plugins::face_edit::clear_face_edit_transients(world);
    }
    if let Some(mut selection) = world.get_resource_mut::<SubobjectSelection>() {
        selection.refs.clear();
    }
    world.insert_resource(PivotPoint::default());
    world.resource_mut::<DoubleClickTracker>().last_click_entity = None;
    crate::plugins::outliner::request_selection_reveal(world);
    exited
}

fn execute_enter_selected_group(
    world: &mut World,
    _parameters: &serde_json::Value,
) -> Result<CommandResult, String> {
    let selected: Vec<Entity> = world
        .query_filtered::<Entity, With<Selected>>()
        .iter(world)
        .collect();
    let [entity] = selected.as_slice() else {
        return Err(
            "Select exactly one group, occurrence or solid to enter its edit context".to_string(),
        );
    };
    let entity = *entity;
    let element_id = world
        .get::<ElementId>(entity)
        .copied()
        .ok_or_else(|| "Selected entity has no element id".to_string())?;
    let entered = enter_edit_context_for_entity(world, entity)
        .ok_or_else(|| "Selected entity cannot be entered".to_string())?;
    Ok(CommandResult {
        output: Some(serde_json::json!({
            "entered": entered,
            "element_id": element_id.0,
        })),
        ..Default::default()
    })
}

fn execute_edit_selected_faces(
    world: &mut World,
    _: &serde_json::Value,
) -> Result<CommandResult, String> {
    use crate::plugins::modeling::{
        csg::CsgNode, editable_mesh::EditableMesh, primitives::TriangleMesh,
    };
    let selected: Vec<_> = world
        .query_filtered::<Entity, With<Selected>>()
        .iter(world)
        .collect();
    let [entity] = selected.as_slice() else {
        return Err("Select one object to edit its faces".into());
    };
    let entity = *entity;
    let entity_ref = world
        .get_entity(entity)
        .map_err(|_| "Object no longer exists")?;
    let supported = !entity_ref.contains::<GroupMembers>()
        && !entity_ref.contains::<OccurrenceIdentity>()
        && (entity_ref.contains::<TriangleMesh>()
            || entity_ref.contains::<EditableMesh>()
            || entity_ref.contains::<CsgNode>()
            || world
                .resource::<CapabilityRegistry>()
                .factories()
                .iter()
                .any(|factory| factory.allows_automatic_face_edit(&entity_ref)));
    if !supported {
        return Err(
            "Select a primitive or mesh; enter a group to select one of its objects first".into(),
        );
    }
    let id = *entity_ref
        .get::<ElementId>()
        .ok_or("Object has no identity")?;
    world.resource_mut::<FaceEditContext>().enter(entity, id);
    world.entity_mut(entity).remove::<Selected>();
    Ok(CommandResult {
        output: Some(serde_json::json!({"entered":"face", "element_id":id.0})),
        ..Default::default()
    })
}

fn execute_exit_edit_context(
    world: &mut World,
    _parameters: &serde_json::Value,
) -> Result<CommandResult, String> {
    let group_active = world
        .get_resource::<GroupEditContext>()
        .is_some_and(|context| !context.is_root());
    let occurrence_active = world
        .get_resource::<OccurrenceEditContext>()
        .is_some_and(|context| !context.is_root());
    let face_active = world
        .get_resource::<FaceEditContext>()
        .is_some_and(|context| context.is_active());
    if !group_active && !occurrence_active && !face_active {
        return Err("Already at the root edit context".to_string());
    }
    let exited = exit_edit_context(world);
    Ok(CommandResult {
        output: Some(serde_json::json!({ "exited": exited })),
        ..Default::default()
    })
}

fn group_focus_hides_outside(world: &World) -> bool {
    world
        .get_resource::<GroupEditFocusSettings>()
        .is_some_and(|settings| settings.hide_outside)
}

fn execute_toggle_group_focus_hide(
    world: &mut World,
    parameters: &serde_json::Value,
) -> Result<CommandResult, String> {
    let group_active = world
        .get_resource::<GroupEditContext>()
        .is_some_and(|context| !context.is_root());
    let occurrence_active = world
        .get_resource::<OccurrenceEditContext>()
        .is_some_and(|context| !context.is_root());
    if !group_active && !occurrence_active {
        return Err("Enter a group before changing focus presentation".to_string());
    }

    let hide_outside = {
        let mut settings = world
            .get_resource_mut::<GroupEditFocusSettings>()
            .ok_or_else(|| "Group focus settings are unavailable".to_string())?;
        settings.hide_outside = parameters
            .get("enabled")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(!settings.hide_outside);
        settings.hide_outside
    };

    if let Some(mut status) = world.get_resource_mut::<StatusBarData>() {
        status.selection_summary = if hide_outside {
            "Group focus: outside geometry hidden".to_string()
        } else {
            "Group focus: outside geometry muted".to_string()
        };
    }

    Ok(CommandResult {
        output: Some(serde_json::json!({ "hide_outside": hide_outside })),
        ..Default::default()
    })
}

/// Escape pops one edit-context level, delegating to the same
/// [`exit_edit_context`] the `modeling.exit_edit_context` command runs so the
/// key and the command cannot diverge. Face editing keeps its own Escape owner,
/// so this stays out of the way while a face context is active.
fn handle_group_escape(world: &mut World) {
    let ownership_idle = world.resource::<InputOwnership>().is_idle();
    let at_root = world.resource::<GroupEditContext>().is_root()
        && world.resource::<OccurrenceEditContext>().is_root();
    let face_active = world.resource::<FaceEditContext>().is_active();
    if !ownership_idle || at_root || face_active {
        return;
    }
    if !world
        .resource::<ButtonInput<KeyCode>>()
        .just_pressed(KeyCode::Escape)
    {
        return;
    }
    exit_edit_context(world);
}

fn handle_delete_shortcut(
    keys: Res<ButtonInput<KeyCode>>,
    selected_query: Query<&ElementId, With<Selected>>,
    ownership: Res<InputOwnership>,
    face_context: Option<Res<FaceEditContext>>,
    mut delete_entities_commands: MessageWriter<DeleteEntitiesCommand>,
) {
    if face_context.is_some_and(|context| context.is_active())
        || !ownership.keyboard_is_free()
        || (!keys.just_pressed(KeyCode::Delete) && !keys.just_pressed(KeyCode::Backspace))
    {
        return;
    }

    let element_ids: Vec<ElementId> = selected_query.iter().copied().collect();
    if element_ids.is_empty() {
        return;
    }

    delete_entities_commands.write(DeleteEntitiesCommand { element_ids });
}

fn update_selection_status(world: &mut World) {
    let selected: Vec<Entity> = world
        .query_filtered::<Entity, With<Selected>>()
        .iter(world)
        .collect();
    let mut summary = match selected.as_slice() {
        [] => "Nothing selected".to_string(),
        [entity] => {
            let label = crate::plugins::entity_labels::entity_label(world, *entity)
                .unwrap_or_else(|| "Element".into());
            format!("Selected: {label}")
        }
        entities => format!("{} elements selected", entities.len()),
    };
    if let Some(context) = world
        .get_resource::<FaceEditContext>()
        .filter(|c| c.is_active())
    {
        let edge_count = world
            .get_resource::<SubobjectSelection>()
            .map(|s| {
                s.refs
                    .iter()
                    .filter(|r| {
                        matches!(
                            r,
                            crate::capability_registry::SelectableSubobjectRef::Edge { .. }
                        )
                    })
                    .count()
            })
            .unwrap_or(0);
        summary = if edge_count > 0 {
            format!("{edge_count} edge(s) selected")
        } else if context.selected_face.is_some() {
            "Face selected".into()
        } else {
            "Select a face or edge".into()
        };
    }
    let context = world.resource::<GroupEditContext>();
    if !context.is_root() {
        let labels: Vec<String> = context
            .stack
            .iter()
            .filter_map(|id| {
                let entity = find_entity_by_element_id_readonly(world, *id)?;
                Some(world.get::<GroupMembers>(entity)?.name.clone())
            })
            .collect();
        if !labels.is_empty() {
            summary.push_str(&format!(" | Editing: {}", labels.join(" > ")));
        }
    }
    let context = world.resource::<OccurrenceEditContext>();
    if !context.is_root() {
        let labels: Vec<String> = context
            .stack
            .iter()
            .filter_map(|id| {
                let entity = find_entity_by_element_id_readonly(world, *id)?;
                Some(
                    world
                        .get::<OccurrenceIdentity>(entity)?
                        .definition_id
                        .as_str()
                        .to_string(),
                )
            })
            .collect();
        if !labels.is_empty() {
            summary.push_str(&format!(" | Editing Occurrence: {}", labels.join(" > ")));
        }
    }
    world.resource_mut::<StatusBarData>().selection_summary = summary;
}

fn draw_selected_outlines(
    world: &World,
    selected_query: Query<Entity, With<Selected>>,
    registry: Res<CapabilityRegistry>,
    transform_state: Res<TransformState>,
    active_transform_preview: Res<ActiveTransformPreview>,
    occurrence_edit_context: Res<OccurrenceEditContext>,
    mut gizmos: Gizmos,
) {
    let active_mode = transform_state.mode;
    let is_active_transform = !transform_state.is_idle();

    if let Some(active_occurrence_id) = occurrence_edit_context.current_occurrence() {
        if let Some(active_entity) = find_entity_by_element_id_readonly(world, active_occurrence_id)
        {
            if let Ok(active_ref) = world.get_entity(active_entity) {
                if let Some(bounds) = occurrence_generated_part_bounds(world, active_ref) {
                    draw_bounds_wireframe(&mut gizmos, &bounds, Color::srgb(0.2, 0.85, 1.0));
                }
            }
        }
    }

    // A move can mix transient `Transform` presentation with authored-snapshot
    // application for derived members. Recomputing a selected aggregate's bounds
    // from that mixed runtime state unions the old and new positions, making the
    // yellow extent stretch across the drag. The transform preview is the shared
    // semantic edit plan, so use its direct before/after members as the single
    // source of move feedback instead of asking each selection factory to infer it
    // again from the partially-presented world.
    if active_transform_preview.placement_bounds.is_some() {
        return; // The linked placement draws its cached extent and surface overlay.
    }
    if active_mode == TransformMode::Moving {
        if let Some(bounds) =
            moving_transform_feedback_bounds(&transform_state, &active_transform_preview)
        {
            draw_bounds_wireframe(&mut gizmos, &bounds, ACTIVE_TRANSFORM_HIGHLIGHT_COLOR);
        }
        return;
    }

    for entity in &selected_query {
        if !entity_is_visible(world, entity) {
            continue;
        }
        let Ok(entity_ref) = world.get_entity(entity) else {
            continue;
        };
        // Imported surface selection is rendered by a shared GPU mesh overlay.
        // Keep only its 12-edge extent here: copying all vertices and rebuilding
        // every triangle edge on every idle frame is both noisy and expensive.
        if !is_active_transform {
            if entity_ref.contains::<crate::plugins::modeling::primitives::TriangleMesh>() {
                if let Some(bounds) =
                    crate::plugins::modeling::snapshots::authored_triangle_mesh_bounds(&entity_ref)
                {
                    draw_bounds_wireframe(&mut gizmos, &bounds, SELECTION_HIGHLIGHT_COLOR);
                }
                continue;
            }
            if entity_ref.contains::<GroupMembers>() {
                if let Some(factory) = registry.factory_for("group") {
                    factory.draw_selection(world, entity, &mut gizmos, SELECTION_HIGHLIGHT_COLOR);
                }
                continue;
            }
        }
        let Some(snapshot) = registry.capture_snapshot(&entity_ref, world) else {
            continue;
        };
        let Some(factory) = registry.factory_for(snapshot.type_name()) else {
            continue;
        };

        if is_active_transform {
            match active_mode {
                TransformMode::Idle => {}
                TransformMode::Scaling => continue,
                TransformMode::Moving | TransformMode::Rotating => {
                    if snapshot.preview_transform().is_none() {
                        continue;
                    }
                }
            }
        }

        let color = if is_active_transform {
            ACTIVE_TRANSFORM_HIGHLIGHT_COLOR
        } else {
            SELECTION_HIGHLIGHT_COLOR
        };
        factory.draw_selection(world, entity, &mut gizmos, color);
    }
}

fn moving_transform_feedback_bounds(
    transform_state: &TransformState,
    active_preview: &ActiveTransformPreview,
) -> Option<EntityBounds> {
    if transform_state.mode != TransformMode::Moving {
        return None;
    }

    let direct_ids = transform_state
        .initial_snapshots
        .iter()
        .filter(|(_, snapshot)| snapshot.type_name() != "group")
        .map(|(_, snapshot)| snapshot.element_id())
        .collect::<std::collections::HashSet<_>>();

    active_preview
        .snapshots
        .iter()
        .filter(|snapshot| direct_ids.contains(&snapshot.element_id()))
        .filter_map(|snapshot| snapshot.bounds())
        .fold(None, |acc, bounds| {
            Some(match acc {
                Some(current) => EntityBounds {
                    min: current.min.min(bounds.min),
                    max: current.max.max(bounds.max),
                },
                None => bounds,
            })
        })
}

fn occurrence_generated_part_bounds(
    world: &World,
    entity_ref: EntityRef<'_>,
) -> Option<EntityBounds> {
    entity_ref.get::<OccurrenceIdentity>()?;
    let owner = entity_ref.get::<ElementId>().copied()?;
    crate::plugins::modeling::occurrence::occurrence_generated_bounds(world, owner)
}

fn draw_bounds_wireframe(gizmos: &mut Gizmos, bounds: &EntityBounds, color: Color) {
    let corners = bounds.corners();
    for i in 0..4 {
        gizmos.line(corners[i], corners[(i + 1) % 4], color);
        gizmos.line(corners[i + 4], corners[4 + (i + 1) % 4], color);
        gizmos.line(corners[i], corners[i + 4], color);
    }
}

fn entity_is_visible(world: &World, entity: Entity) -> bool {
    if super::object_locks::entity_locked(world, entity) {
        return false;
    }
    if crate::plugins::layers::entity_document_hidden(world, entity) {
        return false;
    }
    let Ok(entity_ref) = world.get_entity(entity) else {
        return false;
    };
    if entity_ref.contains::<GroupEditMuted>() {
        return false;
    }
    if !entity_on_visible_layer(world, entity) {
        return false;
    }
    if let Some(generated) = entity_ref.get::<GeneratedOccurrencePart>() {
        if let Some(owner_entity) = find_entity_by_element_id_readonly(world, generated.owner) {
            if !entity_on_visible_layer(world, owner_entity) {
                return false;
            }
        }
    }
    if entity_ref.get::<Visibility>().copied() != Some(Visibility::Hidden) {
        return true;
    }
    if entity_ref
        .get::<WireframeSurfaceVisibilityOverride>()
        .is_some()
    {
        return true;
    }

    entity_ref
        .get::<FeatureOperand>()
        .and_then(|operand| find_entity_by_element_id_readonly(world, operand.owner))
        .filter(|feature_entity| entity_on_visible_layer(world, *feature_entity))
        .and_then(|feature_entity| world.get_entity(feature_entity).ok())
        .is_some_and(|feature_ref| {
            feature_ref.get::<Visibility>().copied() != Some(Visibility::Hidden)
        })
}

fn mesh_entity_layer_visible_for_pick(
    entity: Entity,
    layer_assignment_query: &Query<Option<&LayerAssignment>>,
    generated_part_query: &Query<Option<&GeneratedOccurrencePart>>,
    element_layer_query: &Query<(&ElementId, Option<&LayerAssignment>)>,
    layer_registry: &LayerRegistry,
) -> bool {
    if !layer_assignment_query
        .get(entity)
        .ok()
        .flatten()
        .map(|assignment| layer_registry.is_visible(&assignment.layer))
        .unwrap_or(true)
    {
        return false;
    }

    let Ok(Some(generated)) = generated_part_query.get(entity) else {
        return true;
    };

    element_layer_query
        .iter()
        .find(|(element_id, _)| **element_id == generated.owner)
        .and_then(|(_, assignment)| assignment)
        .map(|assignment| layer_registry.is_visible(&assignment.layer))
        .unwrap_or(true)
}

/// Make every selectable authored mesh pickable from both faces.
///
/// Bevy culls backfaces for 3D mesh ray casts unless the entity carries
/// [`RayCastBackfaces`]. Culling is a rendering concept, not a selection one: it
/// makes pickability depend on triangle winding relative to the camera, so the
/// same visible surface answers a click from one orbit position and ignores it
/// from another. Single-sided authored plates (cladding courses, flashings,
/// gable panels, standing-seam ribs) and any inverted-winding mesh are picked
/// from one side only, and an inverted closed solid reports its *far* face, so a
/// nearer object loses the distance comparison. Both read to the user as
/// "selection depends on which way I'm looking".
///
/// Including backfaces cannot select through anything: `cast_ray` still returns
/// hits sorted by distance and callers take the nearest, so a front face still
/// wins whenever one exists. It only adds the near surface of meshes that
/// culling dropped entirely.
///
/// The `Without<RayCastBackfaces>` filter makes this a no-op once tagged, so
/// steady-state cost is zero rather than a per-frame sweep.
fn include_backfaces_for_selection_picking(
    mut commands: Commands,
    untagged: Query<
        Entity,
        (
            With<Mesh3d>,
            Without<RayCastBackfaces>,
            MeshSelectableQueryFilter,
        ),
    >,
) {
    for entity in &untagged {
        commands.entity(entity).try_insert(RayCastBackfaces);
    }
}

fn choose_selection_hit(
    custom_hit: Option<HitCandidate>,
    mesh_hit: Option<HitCandidate>,
    bounds_hit: Option<HitCandidate>,
) -> Option<HitCandidate> {
    [custom_hit, mesh_hit, bounds_hit]
        .into_iter()
        .flatten()
        .min_by(|left, right| left.distance.total_cmp(&right.distance))
}

fn selection_hit_entity(world: &mut World, ray: Ray3d, cursor_position: Vec2) -> Option<Entity> {
    let registry = world.resource::<CapabilityRegistry>();
    let custom_hit = registry
        .factories()
        .iter()
        .filter_map(|factory| factory.hit_test(world, ray))
        .filter(|hit| {
            entity_is_visible(world, hit.entity)
                && registry.is_user_facing_entity(world, hit.entity)
        })
        .min_by(|left, right| left.distance.total_cmp(&right.distance));
    let mut system_state: bevy::ecs::system::SystemState<SelectionHitTest> =
        bevy::ecs::system::SystemState::new(world);
    let mut hit_test = system_state
        .get_mut(world)
        .expect("selection hit-test system state should validate");
    let SelectionHitTest {
        ray_cast,
        mesh_selectable_query,
        muted_query,
        visibility_query,
        wireframe_surface_visibility_query,
        layer_assignment_query,
        generated_part_query,
        element_layer_query,
        layer_registry,
        document_visibility,
        object_locks,
        element_id_query,
        face_profile_feature_query,
    } = &mut hit_test;
    let mesh_hit = ray_cast
        .cast_ray(
            ray,
            &MeshRayCastSettings::default().with_filter(&|entity| {
                mesh_selectable_query.contains(entity)
                    && !object_locks.as_ref().is_some_and(|state| {
                        state.excludes(
                            element_id_query.get(entity).ok(),
                            generated_part_query
                                .get(entity)
                                .ok()
                                .flatten()
                                .map(|part| part.owner),
                        )
                    })
                    && !document_visibility.as_ref().is_some_and(|state| {
                        element_id_query
                            .get(entity)
                            .is_ok_and(|id| state.hidden.contains(id))
                            || generated_part_query
                                .get(entity)
                                .ok()
                                .flatten()
                                .is_some_and(|part| state.hidden.contains(&part.owner))
                    })
                    && !muted_query.contains(entity)
                    && !face_profile_feature_query.contains(entity)
                    && (visibility_query
                        .get(entity)
                        .map_or(true, |visibility| *visibility != Visibility::Hidden)
                        || wireframe_surface_visibility_query
                            .get(entity)
                            .ok()
                            .flatten()
                            .is_some())
                    && mesh_entity_layer_visible_for_pick(
                        entity,
                        layer_assignment_query,
                        generated_part_query,
                        element_layer_query,
                        layer_registry,
                    )
            }),
        )
        .first()
        .map(|(entity, hit)| HitCandidate {
            entity: *entity,
            distance: hit.distance,
        });
    system_state.apply(world);
    let symbol_hit = crate::plugins::drafting::plan_symbol_hit(world, ray)
        .filter(|(entity, _)| {
            entity_is_visible(world, *entity)
                && !super::object_locks::entity_locked(world, *entity)
                && world
                    .resource::<CapabilityRegistry>()
                    .is_user_facing_entity(world, *entity)
        })
        .map(|(entity, distance)| HitCandidate { entity, distance });
    // A plan symbol is drawn over the floor it stands on, whose finish may
    // sit a little above the item's base. The symbol the user sees wins over
    // that floor; only something standing clearly above it (a wall) is closer.
    let symbol_hit = symbol_hit.map(|hit| HitCandidate {
        distance: hit.distance - PLAN_SYMBOL_PICK_PRIORITY_M,
        ..hit
    });

    choose_selection_hit(custom_hit, mesh_hit, symbol_hit)
        .or_else(|| screen_bounds_hit(world, cursor_position))
        .or_else(|| snapshot_bounds_hit(world, ray))
        .map(|hit| hit.entity)
}

fn screen_bounds_hit(world: &mut World, cursor_position: Vec2) -> Option<HitCandidate> {
    let (camera, camera_transform) = {
        let mut camera_query =
            world.query_filtered::<(&Camera, &GlobalTransform), With<OrbitCamera>>();
        camera_query
            .iter(world)
            .next()
            .map(|(camera, transform)| (camera.clone(), *transform))?
    };
    let registry = world.resource::<CapabilityRegistry>();
    let mut query = world
        .try_query::<EntityRef>()
        .expect("EntityRef query should be available");

    query
        .iter(world)
        .filter_map(|entity_ref| {
            let entity = entity_ref.id();
            if entity_ref.contains::<PreviewOnly>()
                || entity_ref.contains::<OpeningContext>()
                || entity_ref.contains::<FaceProfileFeature>()
                || entity_ref.contains::<Mesh3d>()
                || entity_ref.contains::<GroupMembers>()
                || entity_ref.contains::<crate::plugins::modeling::primitives::TriangleMesh>()
                || !entity_is_visible(world, entity)
            {
                return None;
            }

            let snapshot = registry.capture_user_facing_snapshot(&entity_ref, world)?;
            if snapshot.scope() != EntityScope::AuthoredModel {
                return None;
            }
            let bounds = snapshot.bounds()?;
            let mut screen_min = Vec2::splat(f32::MAX);
            let mut screen_max = Vec2::splat(f32::MIN);
            let mut any_projected = false;
            for corner in bounds.corners() {
                let Ok(screen_pos) = camera.world_to_viewport(&camera_transform, corner) else {
                    continue;
                };
                screen_min = screen_min.min(screen_pos);
                screen_max = screen_max.max(screen_pos);
                any_projected = true;
            }
            if !any_projected
                || cursor_position.x < screen_min.x
                || cursor_position.x > screen_max.x
                || cursor_position.y < screen_min.y
                || cursor_position.y > screen_max.y
            {
                return None;
            }
            let score = screen_bounds_pick_score(cursor_position, screen_min, screen_max)?;
            Some(HitCandidate {
                entity,
                distance: score,
            })
        })
        .min_by(|left, right| left.distance.total_cmp(&right.distance))
}

fn screen_bounds_pick_score(cursor: Vec2, screen_min: Vec2, screen_max: Vec2) -> Option<f32> {
    let size = (screen_max - screen_min).max(Vec2::ONE);
    let area = size.x * size.y;
    if area <= SCREEN_BOUNDS_INTERIOR_MAX_AREA_PX2 {
        return Some(area);
    }

    let distance_to_outline = [
        (cursor.x - screen_min.x).abs(),
        (screen_max.x - cursor.x).abs(),
        (cursor.y - screen_min.y).abs(),
        (screen_max.y - cursor.y).abs(),
    ]
    .into_iter()
    .fold(f32::MAX, f32::min);

    (distance_to_outline <= SCREEN_BOUNDS_OUTLINE_TOLERANCE_PX)
        .then_some(area + distance_to_outline)
}

fn snapshot_bounds_hit(world: &mut World, ray: Ray3d) -> Option<HitCandidate> {
    let registry = world.resource::<CapabilityRegistry>();
    let mut query = world
        .try_query::<EntityRef>()
        .expect("EntityRef query should be available");

    query
        .iter(world)
        .filter_map(|entity_ref| {
            let entity = entity_ref.id();
            if entity_ref.contains::<PreviewOnly>()
                || entity_ref.contains::<OpeningContext>()
                || entity_ref.contains::<FaceProfileFeature>()
                || entity_ref.contains::<Mesh3d>()
                || entity_ref.contains::<GroupMembers>()
                || entity_ref.contains::<crate::plugins::modeling::primitives::TriangleMesh>()
                || entity_ref.contains::<OccurrenceIdentity>()
                || !entity_is_visible(world, entity)
            {
                return None;
            }

            let snapshot = registry.capture_user_facing_snapshot(&entity_ref, world)?;
            if snapshot.scope() != EntityScope::AuthoredModel {
                return None;
            }

            let bounds = snapshot.bounds()?;
            let distance = ray_aabb_intersection(ray, bounds.min, bounds.max)?;
            Some(HitCandidate { entity, distance })
        })
        .min_by(|left, right| left.distance.total_cmp(&right.distance))
}

// --- Box Select ---

#[derive(SystemParam)]
struct BoxSelectContext<'w, 's> {
    commands: Commands<'w, 's>,
    mouse_buttons: Res<'w, ButtonInput<MouseButton>>,
    keys: Res<'w, ButtonInput<KeyCode>>,
    window_query: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
    // Only the orbit (display) camera — not the off-screen screenshot camera, whose
    // 512² viewport would put the marquee rect (window cursor coords) in a different
    // space than the projected entities, so nothing ever matched.
    camera_query: Query<'w, 's, (&'static Camera, &'static GlobalTransform), With<OrbitCamera>>,
    box_state: ResMut<'w, BoxSelectState>,
    pointer_events: Res<'w, SelectionPointerEvents>,
    selected_query: Query<'w, 's, Entity, With<Selected>>,
    ownership: Res<'w, InputOwnership>,
    handle_state: Res<'w, HandleInteractionState>,
    face_edit_context: Res<'w, FaceEditContext>,
    layer_registry: Res<'w, LayerRegistry>,
    light_object_visibility: Res<'w, SceneLightObjectVisibility>,
    object_locks: Option<Res<'w, super::object_locks::DocumentLocks>>,
    entity_query: Query<'w, 's, BoxSelectEntityQueryItem>,
    generated_occurrence_query: Query<'w, 's, BoxSelectGeneratedOccurrenceQueryItem>,
    occurrence_owner_query:
        Query<'w, 's, BoxSelectOccurrenceOwnerQueryItem, With<OccurrenceIdentity>>,
    edit_context: Res<'w, GroupEditContext>,
    occurrence_context: Res<'w, OccurrenceEditContext>,
    group_query: Query<'w, 's, GroupMembershipQueryItem>,
}

fn handle_box_select(mut cx: BoxSelectContext) {
    cx.box_state.just_completed = false;

    if !cx.ownership.is_idle() || orbit_modifier_pressed(&cx.keys) || pan_modifier_pressed(&cx.keys)
    {
        clear_pending_box_select_click(&mut cx.box_state);
        return;
    }

    let Ok(window) = cx.window_query.single() else {
        return;
    };
    // Native motion and both button edges can arrive in a single frame. Use
    // captured event positions instead of the final folded button/cursor state.
    let press_position = cx
        .pointer_events
        .edges
        .iter()
        .find_map(|(state, p, _)| (*state == ButtonState::Pressed).then_some(*p));
    let release_position = cx
        .pointer_events
        .edges
        .iter()
        .rev()
        .find_map(|(state, p, _)| (*state == ButtonState::Released).then_some(*p));
    let Some(cursor_position) = release_position.or_else(|| cursor_window_position(window)) else {
        if cx.mouse_buttons.just_released(MouseButton::Left) {
            clear_pending_box_select_click(&mut cx.box_state);
        }
        return;
    };

    let left_pressed = cx.mouse_buttons.pressed(MouseButton::Left);
    let left_just_pressed = cx.mouse_buttons.just_pressed(MouseButton::Left);
    let left_just_released = cx.mouse_buttons.just_released(MouseButton::Left);
    if clear_box_select_when_button_idle(&mut cx.box_state, left_pressed, left_just_released) {
        return;
    }

    // Begin a marquee candidate on press. The candidate only becomes a marquee
    // while the button is still held and movement crosses the drag threshold.
    // Release before that is a plain click; a later press must never complete a
    // stale rectangle from an earlier interaction.
    if (left_just_pressed || press_position.is_some()) && !cx.handle_state.captures_pointer() {
        start_box_select_candidate(&mut cx.box_state, press_position.unwrap_or(cursor_position));
    }

    if let Some(start) = cx.box_state.drag_start {
        if (left_pressed || left_just_released)
            && (cursor_position - start).length() > BOX_SELECT_DRAG_THRESHOLD
        {
            cx.box_state.is_dragging = true;
        }

        let complete = cx.box_state.is_dragging && left_just_released;
        if complete {
            let end = cursor_position;
            let is_window_select = end.x >= start.x;

            let Some((camera, camera_transform)) = cx
                .camera_query
                .iter()
                .find(|(camera, _)| camera.is_active)
                .or_else(|| cx.camera_query.iter().next())
            else {
                clear_pending_box_select_click(&mut cx.box_state);
                return;
            };

            // The marquee corners come from the window cursor; compare them in the
            // same space as `world_to_viewport` (which the working click hit-test uses
            // directly against the window cursor). Do NOT subtract the viewport offset
            // here — that double-shifted the rect away from the projected entities.
            let rect_min = start.min(end);
            let rect_max = start.max(end);

            let additive =
                cx.keys.pressed(KeyCode::ShiftLeft) || cx.keys.pressed(KeyCode::ShiftRight);
            if let Some(entity) = cx.face_edit_context.entity {
                // Resolve only the component already entered, once on release.
                // The shared face selector owns the active plane and subobject refs.
                cx.commands.queue(move |world: &mut World| {
                    complete_face_marquee(
                        world,
                        entity,
                        rect_min,
                        rect_max,
                        is_window_select,
                        additive,
                    );
                });
                clear_pending_box_select_click(&mut cx.box_state);
                cx.box_state.just_completed = true;
                return;
            }
            if !additive {
                for entity in &cx.selected_query {
                    cx.commands.entity(entity).remove::<Selected>();
                }
            }

            for (
                entity,
                element_id,
                global_transform,
                visibility,
                layer_assignment,
                has_group_members,
                aabb,
                is_scene_light,
                is_muted,
                is_internal_opening,
                feature,
                rotation,
            ) in &cx.entity_query
            {
                if cx
                    .object_locks
                    .as_ref()
                    .is_some_and(|state| state.locked.contains(element_id))
                {
                    continue;
                }
                if visibility.copied() == Some(Visibility::Hidden) {
                    continue;
                }

                if is_scene_light && !cx.light_object_visibility.visible {
                    continue;
                }

                if is_muted {
                    continue;
                }

                if is_internal_opening {
                    continue;
                }

                let layer_name = layer_assignment
                    .map(|a| a.layer.as_str())
                    .unwrap_or(DEFAULT_LAYER_NAME);
                if !cx.layer_registry.is_visible(layer_name)
                    || cx.layer_registry.is_locked(layer_name)
                {
                    continue;
                }

                if has_group_members || !cx.occurrence_context.is_root() {
                    continue;
                }

                let Some(aabb) = aabb else {
                    continue;
                };

                // An evaluated feature mesh contains the supporting solid. Its
                // selection extent is the authored operand, not that whole mesh.
                let bounds = feature
                    .and_then(|f| {
                        f.current_operand(rotation.copied().unwrap_or_default().0)
                            .bounds(rotation.copied().unwrap_or_default().0)
                    })
                    .unwrap_or_else(|| aabb_to_world_bounds(aabb, global_transform));

                if entity_screen_bounds_match(
                    &bounds,
                    camera,
                    camera_transform,
                    rect_min,
                    rect_max,
                    is_window_select,
                ) {
                    let target = redirect_to_group_query(
                        entity,
                        *element_id,
                        &cx.edit_context,
                        &cx.group_query,
                    );
                    cx.commands.entity(target).insert(Selected);
                }
            }

            for (part_entity, generated, global_transform, visibility, aabb) in
                &cx.generated_occurrence_query
            {
                if cx
                    .object_locks
                    .as_ref()
                    .is_some_and(|state| state.locked.contains(&generated.owner))
                {
                    continue;
                }
                if visibility.copied() == Some(Visibility::Hidden) {
                    continue;
                }
                let Some(aabb) = aabb else {
                    continue;
                };
                let Some((owner_entity, owner_element_id, layer_assignment, owner_muted)) =
                    find_box_select_occurrence_owner(&cx.occurrence_owner_query, generated.owner)
                else {
                    continue;
                };
                if owner_muted
                    || cx
                        .occurrence_context
                        .current_occurrence()
                        .is_some_and(|active| active != generated.owner)
                {
                    continue;
                }
                let layer_name = layer_assignment
                    .map(|a| a.layer.as_str())
                    .unwrap_or(DEFAULT_LAYER_NAME);
                if !cx.layer_registry.is_visible(layer_name)
                    || cx.layer_registry.is_locked(layer_name)
                {
                    continue;
                }

                let bounds = aabb_to_world_bounds(aabb, global_transform);
                if entity_screen_bounds_match(
                    &bounds,
                    camera,
                    camera_transform,
                    rect_min,
                    rect_max,
                    is_window_select,
                ) {
                    let target =
                        if cx.occurrence_context.current_occurrence() == Some(generated.owner) {
                            part_entity
                        } else {
                            redirect_to_group_query(
                                owner_entity,
                                owner_element_id,
                                &cx.edit_context,
                                &cx.group_query,
                            )
                        };
                    cx.commands.entity(target).insert(Selected);
                }
            }

            cx.box_state.drag_start = None;
            cx.box_state.is_dragging = false;
            cx.box_state.just_completed = true;
        } else if left_just_released {
            clear_pending_box_select_click(&mut cx.box_state);
        }
    }
}

/// Project only the entered component's planar faces at release, never the scene
/// per frame. A fixed budget keeps imported topology from monopolizing input.
fn complete_face_marquee(
    world: &mut World,
    entity: Entity,
    rect_min: Vec2,
    rect_max: Vec2,
    window_select: bool,
    additive: bool,
) {
    use crate::capability_registry::FaceId;
    use crate::plugins::{
        face_edit::face_vertices_for_entity,
        modeling::{
            face_sketch::{planar_face_hit, select_hit},
            planar_body::PlanarBody,
        },
    };
    let Some(id) = world.get::<ElementId>(entity).copied() else {
        return;
    };
    let mut cameras = world.query_filtered::<(&Camera, &GlobalTransform), With<OrbitCamera>>();
    let Some((camera, transform)) = cameras.iter(world).find(|(c, _)| c.is_active) else {
        return;
    };
    let count = world
        .get::<FaceProfileFeature>(entity)
        .map(|f| 2 + f.side_face_count() as usize)
        .or_else(|| world.get::<PlanarBody>(entity).map(|b| b.surfaces.len()))
        .unwrap_or(256)
        .min(4096);
    let mut hits = Vec::new();
    let mut vertices_left = 65536usize;
    for i in 0..count {
        let face = FaceId(i as u32);
        let Some(vertices) = face_vertices_for_entity(world, entity, face) else {
            continue;
        };
        if vertices.len() > vertices_left {
            break;
        }
        vertices_left -= vertices.len();
        let points = vertices
            .iter()
            .map(|p| camera.world_to_viewport(transform, *p))
            .collect::<Result<Vec<_>, _>>();
        let Ok(points) = points else {
            continue;
        };
        if points.len() < 3 {
            continue;
        }
        let min = points
            .iter()
            .copied()
            .fold(Vec2::splat(f32::INFINITY), Vec2::min);
        let max = points
            .iter()
            .copied()
            .fold(Vec2::splat(f32::NEG_INFINITY), Vec2::max);
        let matches = if window_select {
            min.cmpge(rect_min).all() && max.cmple(rect_max).all()
        } else {
            max.cmpge(rect_min).all() && min.cmple(rect_max).all()
        };
        if matches {
            if let Ok(hit) = planar_face_hit(world, entity, id, face) {
                hits.push(hit);
            }
        }
    }
    let mut refs = if additive {
        world.resource::<SubobjectSelection>().refs.clone()
    } else {
        Vec::new()
    };
    for hit in &hits {
        for reference in crate::plugins::face_edit::face_selection_refs(id, hit, 1) {
            if !refs.contains(&reference) {
                refs.push(reference);
            }
        }
    }
    // Face editing has one active drawing/push-pull plane. Do not silently
    // retain an invisible multi-face selection with an ambiguous operation.
    if refs.len() > 1 {
        if let Some(mut status) = world.get_resource_mut::<StatusBarData>() {
            status.hint =
                "Box contains multiple faces; narrow it to one face for face editing".into();
        }
        return;
    }
    if refs.len() == 1 && hits.len() == 1 {
        select_hit(world, hits.remove(0));
    } else if !additive || !hits.is_empty() {
        world.resource_mut::<FaceEditContext>().selected_face = None;
    }
    world.resource_mut::<SubobjectSelection>().refs = refs;
}

fn start_box_select_candidate(box_state: &mut BoxSelectState, cursor_position: Vec2) {
    box_state.drag_start = Some(cursor_position);
    box_state.is_dragging = false;
}

fn clear_box_select_when_button_idle(
    box_state: &mut BoxSelectState,
    left_pressed: bool,
    left_just_released: bool,
) -> bool {
    if !left_pressed && !left_just_released {
        clear_pending_box_select_click(box_state);
        return true;
    }
    false
}

fn clear_pending_box_select_click(box_state: &mut BoxSelectState) {
    box_state.drag_start = None;
    box_state.is_dragging = false;
}

#[cfg(test)]
mod tests {
    mod object_lock_tests {
        include!("selection_object_lock_tests.rs");
    }
    use super::*;
    use crate::authored_entity::BoxedEntity;
    use crate::plugins::{
        layers::{LayerAssignment, LayerRegistry},
        modeling::{
            definition::DefinitionId,
            group::{GroupEditContext, GroupFrame, GroupMembers, GroupSnapshot},
            occurrence::GeneratedOccurrencePart,
            primitives::Polyline,
            snapshots::PolylineSnapshot,
        },
    };

    /// A single unindexed triangle wound counter-clockwise in the XY plane, so
    /// its front face points along -Z.
    fn single_sided_triangle() -> Mesh {
        Mesh::new(
            bevy::render::mesh::PrimitiveTopology::TriangleList,
            bevy::asset::RenderAssetUsages::default(),
        )
        .with_inserted_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [0.0, 1.0, 0.0]],
        )
    }

    /// The mechanism behind [`include_backfaces_for_selection_picking`]: a
    /// single-sided surface answers a ray from one side only while backfaces are
    /// culled, which is what made picking depend on the camera's orbit position.
    /// Including backfaces makes the same surface answer from both sides.
    #[test]
    fn culling_makes_single_sided_geometry_pickable_from_one_side_only() {
        use bevy::math::Affine3A;
        use bevy::picking::mesh_picking::ray_cast::Backfaces;

        let mesh = single_sided_triangle();
        let positions = match mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap() {
            bevy::render::mesh::VertexAttributeValues::Float32x3(values) => values.clone(),
            other => panic!("unexpected position attribute: {other:?}"),
        };
        let identity = Affine3A::IDENTITY;
        let from_front = Ray3d::new(Vec3::new(0.0, 0.0, -5.0), Dir3::Z);
        let from_back = Ray3d::new(Vec3::new(0.0, 0.0, 5.0), Dir3::NEG_Z);

        let cast = |ray, cull| {
            bevy::picking::mesh_picking::ray_cast::ray_mesh_intersection::<u32>(
                ray, &identity, &positions, None, None, None, cull,
            )
        };

        // Stated without depending on which winding Bevy calls "front": while
        // culling, exactly one of the two opposing rays finds the surface, so the
        // answer depends on where the camera is. Including backfaces, both do.
        let culled_hits = [from_front, from_back]
            .into_iter()
            .filter(|ray| cast(*ray, Backfaces::Cull).is_some())
            .count();
        let included_hits = [from_front, from_back]
            .into_iter()
            .filter(|ray| cast(*ray, Backfaces::Include).is_some())
            .count();

        assert_eq!(
            culled_hits, 1,
            "culling makes a single-sided surface pickable from one side only — \
             this is the view-orientation dependence"
        );
        assert_eq!(
            included_hits, 2,
            "including backfaces makes the same surface pickable from either side"
        );
    }

    /// Selection must actually opt every selectable authored mesh into
    /// double-sided picking, and must leave preview/void entities alone.
    #[test]
    fn backface_tagging_tolerates_a_project_reload_before_deferred_commands_apply() {
        let mut world = World::new();
        let entity = world.spawn((ElementId(1), Mesh3d(Handle::default()))).id();
        let mut system = IntoSystem::into_system(include_backfaces_for_selection_picking);
        system.initialize(&mut world);
        system
            .run_without_applying_deferred((), &mut world)
            .unwrap();
        world.despawn(entity);
        system.apply_deferred(&mut world);
    }

    #[test]
    fn selectable_authored_meshes_are_tagged_for_double_sided_picking() {
        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>()
            .add_systems(Update, include_backfaces_for_selection_picking);
        let mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(single_sided_triangle());

        let authored = app
            .world_mut()
            .spawn((ElementId(1), Mesh3d(mesh.clone())))
            .id();
        let generated = app
            .world_mut()
            .spawn((
                GeneratedOccurrencePart {
                    owner: ElementId(1),
                    slot_path: "slot".to_string(),
                    definition_id: DefinitionId("test.part".to_string()),
                },
                Mesh3d(mesh.clone()),
            ))
            .id();
        let preview = app
            .world_mut()
            .spawn((ElementId(2), Mesh3d(mesh.clone()), PreviewOnly))
            .id();
        let void = app
            .world_mut()
            .spawn((
                ElementId(3),
                Mesh3d(mesh.clone()),
                crate::plugins::modeling::void_declaration::OpeningContext::new(ElementId(1)),
            ))
            .id();
        let meshless = app.world_mut().spawn(ElementId(4)).id();

        app.update();

        assert!(
            app.world().get::<RayCastBackfaces>(authored).is_some(),
            "authored selectable meshes must be pickable from both faces"
        );
        assert!(
            app.world().get::<RayCastBackfaces>(generated).is_some(),
            "generated occurrence parts are selectable too"
        );
        assert!(
            app.world().get::<RayCastBackfaces>(preview).is_none(),
            "preview-scene geometry is never selectable"
        );
        assert!(
            app.world().get::<RayCastBackfaces>(void).is_none(),
            "declared voids are not pickable surfaces"
        );
        assert!(app.world().get::<RayCastBackfaces>(meshless).is_none());
    }

    fn selection_world_with_group() -> (World, Entity, Entity, ElementId, ElementId) {
        let mut world = World::new();
        world.insert_resource(LayerRegistry::default());
        world.insert_resource(GroupEditContext::default());

        let child_id = ElementId(10);
        let group_id = ElementId(20);
        let child = world.spawn(child_id).id();
        let group = world
            .spawn((
                group_id,
                GroupMembers {
                    name: "Group".to_string(),
                    member_ids: vec![child_id],
                    frame: Default::default(),
                    linked_model: None,
                },
            ))
            .id();

        (world, child, group, child_id, group_id)
    }

    #[test]
    fn release_before_drag_clears_pending_box_select_start() {
        let mut state = BoxSelectState {
            drag_start: Some(Vec2::new(120.0, 80.0)),
            is_dragging: false,
            just_completed: false,
        };

        clear_pending_box_select_click(&mut state);

        assert_eq!(state.drag_start, None);
        assert!(!state.is_dragging);
    }

    #[test]
    fn same_frame_tap_cannot_arm_later_box_select() {
        let mut state = BoxSelectState::default();

        // This mirrors the state after `just_pressed` starts a candidate. When
        // the same input frame also has `just_released`, the candidate must be
        // cleared so later cursor movement/clicks are not treated as a marquee.
        state.drag_start = Some(Vec2::new(64.0, 64.0));

        clear_pending_box_select_click(&mut state);

        assert!(state.drag_start.is_none());
        assert!(!state.is_dragging);
    }

    #[test]
    fn moving_feedback_follows_preview_without_stale_group_or_dependent_bounds() {
        let original_bounds = EntityBounds {
            min: Vec3::ZERO,
            max: Vec3::new(10.0, 5.0, 8.0),
        };
        let group: BoxedEntity = GroupSnapshot {
            element_id: ElementId(100),
            name: "Cottage".to_string(),
            member_ids: vec![ElementId(1)],
            frame: GroupFrame::identity(),
            composite: None,
            linked_model: None,
            cached_bounds: Some(original_bounds),
        }
        .into();
        let member: BoxedEntity = PolylineSnapshot {
            element_id: ElementId(1),
            primitive: Polyline {
                points: vec![original_bounds.min, original_bounds.max],
            },
            layer: None,
            elevation_metadata: None,
            material_assignment: None,
        }
        .into();
        let moved_member = member.translate_by(Vec3::new(20.0, 0.0, 0.0));
        let unrelated_dependent: BoxedEntity = PolylineSnapshot {
            element_id: ElementId(999),
            primitive: Polyline {
                points: vec![Vec3::splat(-100.0), Vec3::splat(-90.0)],
            },
            layer: None,
            elevation_metadata: None,
            material_assignment: None,
        }
        .into();

        let transform_state = TransformState {
            mode: TransformMode::Moving,
            initial_snapshots: vec![
                (Entity::PLACEHOLDER, group.clone()),
                (Entity::PLACEHOLDER, member),
            ],
            ..Default::default()
        };
        let active_preview = ActiveTransformPreview {
            // Group preview frames move, but their capture-time cached bounds are
            // intentionally stale. Including this snapshot recreates the old/new
            // stretched extent reported for the cottage.
            snapshots: vec![group, moved_member, unrelated_dependent],
            ..Default::default()
        };

        let feedback = moving_transform_feedback_bounds(&transform_state, &active_preview)
            .expect("the moved cottage member should provide preview bounds");

        assert_eq!(feedback.min, Vec3::new(20.0, 0.0, 0.0));
        assert_eq!(feedback.max, Vec3::new(30.0, 5.0, 8.0));
        assert_eq!(
            feedback.max - feedback.min,
            original_bounds.max - original_bounds.min
        );
    }

    #[test]
    fn button_idle_clears_stale_box_select_candidate() {
        let mut state = BoxSelectState {
            drag_start: Some(Vec2::new(20.0, 30.0)),
            is_dragging: false,
            just_completed: false,
        };

        assert!(clear_box_select_when_button_idle(&mut state, false, false));

        assert!(state.drag_start.is_none());
        assert!(!state.is_dragging);
    }

    #[test]
    fn generated_part_on_hidden_owner_layer_is_not_pick_visible() {
        let mut world = World::new();
        let mut registry = LayerRegistry::default();
        registry.create_layer("Hidden geometry".to_string());
        registry.layers.get_mut("Hidden geometry").unwrap().visible = false;
        world.insert_resource(registry);

        let owner_id = ElementId(42);
        world.spawn((
            owner_id,
            LayerAssignment::new("Hidden geometry"),
            Visibility::Inherited,
        ));
        let generated = world
            .spawn((
                GeneratedOccurrencePart {
                    owner: owner_id,
                    slot_path: "wall".to_string(),
                    definition_id: DefinitionId("test_definition".to_string()),
                },
                Visibility::Inherited,
            ))
            .id();

        assert!(!entity_is_visible(&world, generated));
    }

    #[test]
    fn wireframe_presentation_hidden_surface_remains_pick_visible() {
        let mut world = World::new();
        world.insert_resource(LayerRegistry::default());
        let entity = world
            .spawn((
                ElementId(7),
                Visibility::Hidden,
                WireframeSurfaceVisibilityOverride {
                    original: Visibility::Inherited,
                },
            ))
            .id();

        assert!(entity_is_visible(&world, entity));
    }

    #[test]
    fn new_press_restarts_stale_box_select_drag() {
        let mut state = BoxSelectState {
            drag_start: Some(Vec2::new(20.0, 30.0)),
            is_dragging: true,
            just_completed: false,
        };

        start_box_select_candidate(&mut state, Vec2::new(90.0, 110.0));

        assert_eq!(state.drag_start, Some(Vec2::new(90.0, 110.0)));
        assert!(!state.is_dragging);
    }

    #[test]
    fn large_screen_bounds_do_not_select_by_interior() {
        let score = screen_bounds_pick_score(
            Vec2::new(200.0, 200.0),
            Vec2::new(0.0, 0.0),
            Vec2::new(400.0, 400.0),
        );

        assert!(score.is_none());
    }

    #[test]
    fn large_screen_bounds_still_select_near_outline() {
        let score = screen_bounds_pick_score(
            Vec2::new(6.0, 200.0),
            Vec2::new(0.0, 0.0),
            Vec2::new(400.0, 400.0),
        );

        assert!(score.is_some());
    }

    #[test]
    fn small_screen_bounds_keep_interior_fallback() {
        let score = screen_bounds_pick_score(
            Vec2::new(20.0, 20.0),
            Vec2::new(0.0, 0.0),
            Vec2::new(40.0, 40.0),
        );

        assert_eq!(score, Some(1600.0));
    }

    #[test]
    fn root_click_on_group_member_selects_group() {
        let (mut world, child, group, _, _) = selection_world_with_group();

        let target = resolve_selection_click_target(&mut world, Some(child));

        assert_eq!(target.entity, Some(group));
    }

    #[test]
    fn direct_selection_child_bypasses_group_redirection() {
        let (mut world, child, _, _, _) = selection_world_with_group();
        world.entity_mut(child).insert(DirectSelection);

        let target = resolve_selection_click_target(&mut world, Some(child));

        assert_eq!(target.entity, Some(child));
    }

    #[test]
    fn selection_proxy_resolves_to_direct_semantic_product_inside_group() {
        let mut world = World::new();
        world.insert_resource(LayerRegistry::default());
        let opening_id = ElementId(10);
        let product_id = ElementId(11);
        let group_id = ElementId(20);
        let opening = world.spawn((opening_id, SelectionProxy(product_id))).id();
        let product = world.spawn((product_id, DirectSelection)).id();
        world.spawn((
            group_id,
            GroupMembers {
                name: "Hosted wall".to_string(),
                member_ids: vec![opening_id, product_id],
                frame: Default::default(),
                linked_model: None,
            },
        ));
        let mut context = GroupEditContext::default();
        context.enter(group_id);
        world.insert_resource(context);

        let target = resolve_selection_click_target(&mut world, Some(opening));

        assert_eq!(target.entity, Some(product));
    }

    #[test]
    fn selection_normalization_remaps_selected_proxy_to_product() {
        let mut world = World::new();
        world.insert_resource(LayerRegistry::default());
        world.insert_resource(GroupEditContext::default());
        let opening_id = ElementId(10);
        let product_id = ElementId(11);
        let opening = world
            .spawn((opening_id, SelectionProxy(product_id), Selected))
            .id();
        let product = world.spawn((product_id, DirectSelection)).id();

        normalize_selection_boundaries(&mut world);

        assert!(world.get::<Selected>(opening).is_none());
        assert!(world.get::<Selected>(product).is_some());
    }

    #[test]
    fn edit_context_click_on_direct_group_member_selects_member() {
        let (mut world, child, _, _, group_id) = selection_world_with_group();
        let mut context = GroupEditContext::default();
        context.enter(group_id);
        world.insert_resource(context);

        let target = resolve_selection_click_target(&mut world, Some(child));

        assert_eq!(target.entity, Some(child));
    }

    #[test]
    fn root_click_on_nested_group_member_selects_top_level_group() {
        let mut world = World::new();
        world.insert_resource(LayerRegistry::default());
        world.insert_resource(GroupEditContext::default());

        let child_id = ElementId(10);
        let nested_id = ElementId(20);
        let parent_id = ElementId(30);
        let child = world.spawn(child_id).id();
        world.spawn((
            nested_id,
            GroupMembers {
                name: "Nested".to_string(),
                member_ids: vec![child_id],
                frame: Default::default(),
                linked_model: None,
            },
        ));
        let parent = world
            .spawn((
                parent_id,
                GroupMembers {
                    name: "Parent".to_string(),
                    member_ids: vec![nested_id],
                    frame: Default::default(),
                    linked_model: None,
                },
            ))
            .id();

        let target = resolve_selection_click_target(&mut world, Some(child));

        assert_eq!(target.entity, Some(parent));
    }

    #[test]
    fn imported_mesh_double_click_keeps_object_selection_but_primitives_enter_faces() {
        use crate::plugins::modeling::{
            generic_factory::PrimitiveFactory,
            primitives::{BoxPrimitive, TriangleMesh},
        };
        let mut world = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
        world.insert_resource(registry);
        world.insert_resource(GroupEditContext::default());
        world.insert_resource(OccurrenceEditContext::default());
        world.insert_resource(FaceEditContext::default());
        world.insert_resource(DoubleClickTracker::default());
        let mesh = world
            .spawn((
                ElementId(1),
                TriangleMesh {
                    vertices: vec![],
                    faces: vec![],
                    normals: None,
                    name: Some("Imported material batch".into()),
                },
            ))
            .id();
        for time in [1.0, 1.1, 1.2, 1.3] {
            complete_selection_click(&mut world, Some(mesh), false, time);
        }
        assert!(world.get::<Selected>(mesh).is_some());
        assert!(!world.resource::<FaceEditContext>().is_active());
        assert!(execute_enter_selected_group(&mut world, &serde_json::Value::Null).is_err());
        let primitive = world
            .spawn((
                ElementId(2),
                BoxPrimitive {
                    centre: Vec3::ZERO,
                    half_extents: Vec3::ONE,
                },
            ))
            .id();
        complete_selection_click(&mut world, Some(primitive), false, 2.0);
        assert!(!world.resource::<FaceEditContext>().is_active());
        complete_selection_click(&mut world, Some(primitive), false, 2.1);
        assert_eq!(world.resource::<FaceEditContext>().entity, Some(primitive));
        world.resource_mut::<FaceEditContext>().exit();
        world.entity_mut(mesh).insert(Selected);
        execute_edit_selected_faces(&mut world, &serde_json::Value::Null).unwrap();
        assert_eq!(world.resource::<FaceEditContext>().entity, Some(mesh));
    }

    #[test]
    fn individual_click_reaches_leaf_even_when_ancestor_is_selected_and_survives_normalization() {
        let mut world = World::new();
        world.insert_resource(GroupEditContext::default());
        world.insert_resource(LayerRegistry::default());
        world.insert_resource(DoubleClickTracker::default());
        let child = world.spawn(ElementId(1)).id();
        let parent = world
            .spawn((
                ElementId(2),
                GroupMembers {
                    name: "Container".into(),
                    member_ids: vec![ElementId(1)],
                    frame: Default::default(),
                    linked_model: None,
                },
                Selected,
            ))
            .id();
        assert_eq!(
            resolve_selection_click_target(&mut world, Some(child)).entity,
            Some(parent)
        );
        let mut keys = ButtonInput::<KeyCode>::default();
        keys.press(KeyCode::SuperLeft);
        world.insert_resource(keys);
        let target = resolve_selection_click_target(&mut world, Some(child)).entity;
        assert_eq!(target, Some(child));
        complete_selection_click(&mut world, target, false, 1.0);
        normalize_selection_boundaries(&mut world);
        assert!(world.get::<Selected>(child).is_some());
        assert!(world.get::<Selected>(parent).is_none());
    }

    #[test]
    fn hidden_plain_geometry_is_not_resurrected_by_feature_operand_pick_exception() {
        let mut world = World::new();
        world.insert_resource(LayerRegistry::default());
        let entity = world.spawn((ElementId(1), Visibility::Hidden)).id();
        assert!(!entity_is_visible(&world, entity));
    }

    #[test]
    fn occurrence_descent_selects_parts_and_escape_restores_containing_group() {
        let mut world = World::new();
        world.insert_resource(LayerRegistry::default());
        world.insert_resource(GroupEditContext::default());
        world.insert_resource(OccurrenceEditContext::default());
        world.insert_resource(FaceEditContext::default());
        world.insert_resource(DoubleClickTracker::default());
        let occurrence = world
            .spawn((
                ElementId(20),
                OccurrenceIdentity::new(DefinitionId("compound".into()), 1),
            ))
            .id();
        let group = world
            .spawn((
                ElementId(30),
                GroupMembers {
                    name: "Assembly".into(),
                    member_ids: vec![ElementId(20)],
                    frame: Default::default(),
                    linked_model: None,
                },
            ))
            .id();
        let part = world
            .spawn(GeneratedOccurrencePart {
                owner: ElementId(20),
                slot_path: "member".into(),
                definition_id: DefinitionId("piece".into()),
            })
            .id();
        let unrelated = world
            .spawn((
                ElementId(40),
                OccurrenceIdentity::new(DefinitionId("compound".into()), 1),
            ))
            .id();
        let foreign_part = world
            .spawn(GeneratedOccurrencePart {
                owner: ElementId(40),
                slot_path: "member".into(),
                definition_id: DefinitionId("piece".into()),
            })
            .id();
        for time in [1.0, 1.1, 1.2, 1.3, 1.4] {
            let target = resolve_selection_click_target(&mut world, Some(part)).entity;
            complete_selection_click(&mut world, target, false, time);
        }
        assert!(world.get::<Selected>(part).is_some());
        assert!(world.get::<Selected>(occurrence).is_none());
        assert!(world.get::<Selected>(group).is_none());
        assert_eq!(
            world.resource::<GroupEditContext>().stack,
            vec![ElementId(30)]
        );
        assert_eq!(
            world.resource::<OccurrenceEditContext>().stack,
            vec![ElementId(20)]
        );
        assert_eq!(resolve_entity_for_selection(&world, part), Some(part));
        assert_eq!(retain_selected_entity(&world, part), Some(part));
        assert!(edit_entity_is_active(
            None,
            world.get::<GeneratedOccurrencePart>(part),
            Some(ElementId(30)),
            Some(ElementId(20)),
            &[ElementId(20), ElementId(40)]
        ));
        assert!(!edit_entity_is_active(
            Some(&ElementId(40)),
            None,
            Some(ElementId(30)),
            Some(ElementId(20)),
            &[ElementId(20), ElementId(40)]
        ));
        assert_eq!(resolve_entity_for_selection(&world, foreign_part), None);
        assert_eq!(resolve_entity_for_selection(&world, unrelated), None);
        let target = resolve_selection_click_target(&mut world, Some(part)).entity;
        complete_selection_click(&mut world, target, false, 1.5);
        assert!(!world.resource::<FaceEditContext>().is_active());
        assert_eq!(exit_edit_context(&mut world), "occurrence");
        assert_eq!(
            world.resource::<GroupEditContext>().stack,
            vec![ElementId(30)]
        );
        assert_eq!(resolve_entity_for_selection(&world, part), Some(occurrence));
    }

    // Exercise the real viewport consumer after Bevy has folded native events
    // into ButtonInput. A transaction-only test cannot detect lost input edges.
    fn native_selection_app() -> (App, Entity) {
        use crate::plugins::modeling::{
            generic_factory::PrimitiveFactory, primitives::BoxPrimitive,
        };
        use bevy::camera::{ComputedCameraValues, RenderTargetInfo};
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin))
            .init_resource::<LayerRegistry>()
            .init_resource::<GroupEditContext>()
            .init_resource::<OccurrenceEditContext>()
            .init_resource::<FaceEditContext>()
            .init_resource::<DoubleClickTracker>()
            .init_resource::<SelectionPressCapture>()
            .init_resource::<BoxSelectState>()
            .init_resource::<InputOwnership>()
            .init_resource::<HandleInteractionState>()
            .init_resource::<PivotPoint>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Messages<WindowEvent>>()
            .init_resource::<SelectionPointerEvents>()
            .configure_sets(
                Update,
                (InputPhase::ModalInput, InputPhase::ToolInput).chain(),
            )
            .add_systems(
                Update,
                (collect_selection_pointer_events, handle_selection_click)
                    .chain()
                    .in_set(InputPhase::ToolInput),
            );
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
        app.insert_resource(registry);
        let mut window = Window::default();
        window.resolution.set(800.0, 600.0);
        window.set_cursor_position(Some(Vec2::new(400.0, 300.0)));
        let window = app.world_mut().spawn((window, PrimaryWindow)).id();
        app.world_mut().spawn((
            Camera {
                computed: ComputedCameraValues {
                    clip_from_view: bevy::math::proj::perspective_infinite_reverse(
                        1.0,
                        800.0 / 600.0,
                        0.1,
                    ),
                    target_info: Some(RenderTargetInfo {
                        physical_size: UVec2::new(800, 600),
                        scale_factor: 1.0,
                    }),
                    ..default()
                },
                ..default()
            },
            GlobalTransform::from_translation(Vec3::new(0.0, 0.0, 5.0)),
            OrbitCamera::default(),
        ));
        app.world_mut().spawn((
            ElementId(10),
            BoxPrimitive {
                centre: Vec3::ZERO,
                half_extents: Vec3::splat(0.5),
            },
        ));
        for (id, name, member) in [(20, "Roof", 10), (30, "House", 20)] {
            app.world_mut().spawn((
                ElementId(id),
                GroupMembers {
                    name: name.into(),
                    member_ids: vec![ElementId(member)],
                    frame: default(),
                    linked_model: None,
                },
            ));
        }
        app.update();
        (app, window)
    }

    fn marquee_app(face_edit: bool) -> (App, Entity, Entity) {
        use crate::plugins::modeling::profile::Profile2d;
        let (mut app, window) = native_selection_app();
        app.init_resource::<SceneLightObjectVisibility>()
            .init_resource::<SubobjectSelection>()
            .add_systems(Update, handle_box_select.before(handle_selection_click));
        let feature = app
            .world_mut()
            .spawn((
                ElementId(40),
                FaceProfileFeature {
                    parent: ElementId(10),
                    anchor_origin: Vec3::ZERO,
                    profile: Profile2d::rectangle(1., 1.),
                    depth: 0.,
                    support_face: None,
                },
                ShapeRotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
                GlobalTransform::IDENTITY,
                // Evaluated wall, far larger than its authored one-metre feature.
                bevy::camera::primitives::Aabb::from_min_max(Vec3::splat(-10.), Vec3::splat(10.)),
            ))
            .id();
        app.world_mut()
            .query::<&mut GroupMembers>()
            .iter_mut(app.world_mut())
            .find(|g| g.name == "Roof")
            .unwrap()
            .member_ids
            .push(ElementId(40));
        app.world_mut().resource_mut::<GroupEditContext>().stack =
            vec![ElementId(30), ElementId(20)];
        if face_edit {
            app.world_mut()
                .resource_mut::<FaceEditContext>()
                .enter(feature, ElementId(40));
        }
        (app, window, feature)
    }

    fn marquee_drag(app: &mut App, window: Entity, start: Vec2, end: Vec2, hold: usize) {
        queue_native_cursor(app, window, start);
        queue_native_edges(app, window, &[ButtonState::Pressed]);
        app.update();
        for _ in 0..hold {
            app.update();
        }
        queue_native_cursor(app, window, end);
        app.update();
        assert!(
            app.world().resource::<BoxSelectState>().is_dragging,
            "held drag must show a rectangle"
        );
        queue_native_edges(app, window, &[ButtonState::Released]);
        app.update();
        assert!(app.world().resource::<BoxSelectState>().just_completed);
    }

    #[test]
    fn delayed_native_marquee_selects_authored_region_not_evaluated_wall_bounds() {
        let (mut app, window, feature) = marquee_app(false);
        marquee_drag(
            &mut app,
            window,
            Vec2::new(330., 230.),
            Vec2::new(470., 370.),
            90,
        );
        assert!(app.world().get::<Selected>(feature).is_some());
        assert!(!app.world().resource::<FaceEditContext>().is_active());
        // At root the same rectangle must respect the container boundary.
        app.world_mut().entity_mut(feature).remove::<Selected>();
        app.world_mut()
            .resource_mut::<GroupEditContext>()
            .stack
            .clear();
        marquee_drag(
            &mut app,
            window,
            Vec2::new(330., 230.),
            Vec2::new(470., 370.),
            0,
        );
        assert!(app.world().get::<Selected>(feature).is_none());
        let group = find_entity_by_element_id_readonly(app.world(), ElementId(30)).unwrap();
        assert!(app.world().get::<Selected>(group).is_some());
    }

    #[test]
    fn native_drag_coalesced_into_one_frame_still_selects_the_region() {
        let (mut app, window, feature) = marquee_app(false);
        queue_native_cursor(&mut app, window, Vec2::new(330., 230.));
        queue_native_edges(&mut app, window, &[ButtonState::Pressed]);
        queue_native_cursor(&mut app, window, Vec2::new(470., 370.));
        queue_native_edges(&mut app, window, &[ButtonState::Released]);
        app.update();
        assert!(app.world().resource::<BoxSelectState>().just_completed);
        assert!(app.world().get::<Selected>(feature).is_some());
    }

    #[test]
    fn right_click_selects_the_object_under_the_pointer_like_a_left_click() {
        let (mut app, _) = native_selection_app();
        let world = app.world_mut();
        let house = find_entity_by_element_id_readonly(world, ElementId(30)).unwrap();
        let other = world.spawn((ElementId(90), Selected)).id();
        // The open menu has already captured input when the pick runs.
        *world.resource_mut::<InputOwnership>() = InputOwnership::UiCapture;

        // Empty space keeps the current selection for the general menu.
        assert_eq!(select_for_context_menu(world, Vec2::new(5.0, 5.0)), None);
        assert!(world.get::<Selected>(other).is_some());
        assert!(world.get::<Selected>(house).is_none());

        // On the box: the same root-level target a left click resolves, and
        // the box itself is reported for a direct "Properties" entry.
        assert_eq!(
            select_for_context_menu(world, Vec2::new(400.0, 300.0)),
            Some(ElementId(10))
        );
        assert!(world.get::<Selected>(house).is_some());
        assert!(world.get::<Selected>(other).is_none());

        // Inside an existing multi-selection the selection is kept whole.
        world.entity_mut(other).insert(Selected);
        select_for_context_menu(world, Vec2::new(400.0, 300.0));
        assert!(world.get::<Selected>(house).is_some());
        assert!(world.get::<Selected>(other).is_some());
    }

    #[test]
    fn native_face_marquee_selects_cap_using_the_shared_face_command_contract() {
        use crate::capability_registry::{FaceId, GeneratedFaceRef, SelectableSubobjectRef};
        let (mut app, window, feature) = marquee_app(true);
        marquee_drag(
            &mut app,
            window,
            Vec2::new(330., 230.),
            Vec2::new(470., 370.),
            90,
        );
        let context = app.world().resource::<FaceEditContext>();
        assert_eq!(context.entity, Some(feature));
        assert_eq!(context.selected_face.as_ref().unwrap().face_id, FaceId(0));
        assert_eq!(
            app.world().resource::<SubobjectSelection>().refs,
            vec![SelectableSubobjectRef::Face {
                element_id: 40,
                face: GeneratedFaceRef::FeatureCap,
            }]
        );
        assert_eq!(
            app.world().resource::<GroupEditContext>().stack,
            vec![ElementId(30), ElementId(20)]
        );
        // A left-to-right partial box excludes the cap; crossing selects it.
        marquee_drag(
            &mut app,
            window,
            Vec2::new(400., 230.),
            Vec2::new(470., 370.),
            0,
        );
        assert!(app.world().resource::<SubobjectSelection>().refs.is_empty());
        marquee_drag(
            &mut app,
            window,
            Vec2::new(470., 370.),
            Vec2::new(400., 230.),
            0,
        );
        assert_eq!(
            app.world()
                .resource::<FaceEditContext>()
                .selected_face
                .as_ref()
                .unwrap()
                .face_id,
            FaceId(0)
        );
    }

    fn queue_native_edges(app: &mut App, window: Entity, states: &[bevy::input::ButtonState]) {
        use bevy::input::mouse::MouseButtonInput;
        for state in states {
            let event = MouseButtonInput {
                button: MouseButton::Left,
                state: *state,
                window,
            };
            app.world_mut()
                .resource_mut::<Messages<MouseButtonInput>>()
                .write(event);
            app.world_mut()
                .resource_mut::<Messages<WindowEvent>>()
                .write(WindowEvent::MouseButtonInput(event));
        }
    }

    fn queue_native_cursor(app: &mut App, window: Entity, position: Vec2) {
        app.world_mut()
            .get_mut::<Window>(window)
            .unwrap()
            .set_cursor_position(Some(position));
        app.world_mut()
            .resource_mut::<Messages<WindowEvent>>()
            .write(WindowEvent::CursorMoved(bevy::window::CursorMoved {
                window,
                position,
                delta: None,
            }));
    }

    #[test]
    fn native_same_frame_double_click_enters_exactly_one_group() {
        use bevy::input::ButtonState::{Pressed, Released};
        let (mut app, window) = native_selection_app();
        queue_native_edges(&mut app, window, &[Pressed, Released, Pressed, Released]);
        app.update();
        assert_eq!(
            app.world().resource::<GroupEditContext>().stack,
            vec![ElementId(30)]
        );
        // Do not replay retained Bevy messages on the next frame.
        app.update();
        assert_eq!(
            app.world().resource::<GroupEditContext>().stack,
            vec![ElementId(30)]
        );
        queue_native_edges(&mut app, window, &[Pressed, Released, Pressed, Released]);
        app.update();
        assert_eq!(
            app.world().resource::<GroupEditContext>().stack,
            vec![ElementId(30), ElementId(20)]
        );
    }

    #[test]
    fn native_face_selection_requires_descent_to_selected_leaf_component() {
        use ButtonState::{Pressed, Released};
        let (mut app, window) = native_selection_app();
        for (click, selected, stack) in [
            (1, Some(30), vec![]),
            (2, None, vec![ElementId(30)]),
            (3, Some(20), vec![ElementId(30)]),
            (4, None, vec![ElementId(30), ElementId(20)]),
            (5, Some(10), vec![ElementId(30), ElementId(20)]),
        ] {
            queue_native_edges(&mut app, window, &[Pressed, Released]);
            app.update();
            assert_eq!(
                app.world().resource::<GroupEditContext>().stack,
                stack,
                "click {click}"
            );
            assert!(
                !app.world().resource::<FaceEditContext>().is_active(),
                "click {click} bypassed a component boundary"
            );
            let selected_ids: Vec<_> = app
                .world_mut()
                .query_filtered::<&ElementId, With<Selected>>()
                .iter(app.world())
                .map(|id| id.0)
                .collect();
            assert_eq!(
                selected_ids,
                selected.into_iter().collect::<Vec<_>>(),
                "click {click}"
            );
        }
        queue_native_edges(&mut app, window, &[Pressed, Released]);
        app.update();
        let face = app.world().resource::<FaceEditContext>();
        assert_eq!(face.element_id, Some(ElementId(10)));
        assert!(face.selected_face.is_some());
        assert_eq!(
            app.world().resource::<GroupEditContext>().stack,
            vec![ElementId(30), ElementId(20)]
        );
    }

    #[test]
    fn quick_grip_drag_uses_press_position_and_does_not_deselect_the_assembly() {
        use crate::plugins::{
            authored_edit_plan::AuthoredEditPlanRegistry,
            handles::{handle_handle_pointer_input, HandleContext},
            history::History,
            snap::SnapResult,
            transform::{TransformMode, TransformPlugin, TransformState},
            ui::StatusBarData,
        };
        let (mut app, window) = native_selection_app();
        app.world_mut()
            .resource_mut::<CapabilityRegistry>()
            .register_factory(crate::plugins::modeling::group::GroupFactory);
        app.add_plugins(TransformPlugin)
            .init_resource::<crate::plugins::scene_ray::PickApertures>()
            .init_resource::<HandleContext>()
            .init_resource::<SnapResult>()
            .init_resource::<crate::plugins::cursor::CursorWorldPos>()
            .init_resource::<StatusBarData>()
            .init_resource::<History>()
            .init_resource::<AuthoredEditPlanRegistry>()
            .init_resource::<crate::plugins::face_edit::PushPullContext>();
        let selected = find_entity_by_element_id_readonly(app.world(), ElementId(30)).unwrap();
        app.world_mut().entity_mut(selected).insert(Selected);
        let camera_entity = app
            .world_mut()
            .query_filtered::<Entity, With<OrbitCamera>>()
            .single(app.world())
            .unwrap();
        app.world_mut()
            .entity_mut(camera_entity)
            .insert(Projection::default());
        let camera = app.world().get::<Camera>(camera_entity).unwrap();
        let transform = app.world().get::<GlobalTransform>(camera_entity).unwrap();
        let press = camera
            .world_to_viewport(transform, Vec3::splat(0.5))
            .unwrap();
        let end = press + Vec2::new(70., -30.);
        app.world_mut()
            .get_mut::<Window>(window)
            .unwrap()
            .set_cursor_position(Some(end));
        for (position, state) in [(press, ButtonState::Pressed), (end, ButtonState::Released)] {
            app.world_mut()
                .write_message(WindowEvent::CursorMoved(bevy::window::CursorMoved {
                    window,
                    position,
                    delta: None,
                }));
            app.world_mut()
                .write_message(WindowEvent::MouseButtonInput(MouseButtonInput {
                    window,
                    button: MouseButton::Left,
                    state,
                }));
        }
        let mut schedule = Schedule::default();
        schedule.add_systems(
            (
                collect_selection_pointer_events,
                handle_handle_pointer_input,
                handle_selection_click,
            )
                .chain(),
        );
        schedule.run(app.world_mut());
        assert_eq!(
            app.world().resource::<TransformState>().mode,
            TransformMode::Moving
        );
        assert!(app.world().resource::<TransformState>().confirm_on_release);
        assert!(app.world().get::<Selected>(selected).is_some());
        assert!(app
            .world()
            .resource::<SelectionPointerEvents>()
            .edges
            .is_empty());
    }

    #[test]
    fn public_ux_double_click_uses_the_native_ordered_pointer_path() {
        use crate::plugins::ux_harness::{
            enqueue_multi_click, UxHarnessPlugin, UxMultiClickRequest,
        };
        let (mut app, _) = native_selection_app();
        app.init_resource::<Messages<bevy::window::CursorMoved>>()
            .init_resource::<Messages<bevy::input::mouse::MouseMotion>>()
            .add_plugins(UxHarnessPlugin);
        enqueue_multi_click(
            app.world_mut(),
            UxMultiClickRequest {
                x: 400.0,
                y: 300.0,
                button: None,
                count: None,
                pairing_window_seconds: None,
            },
        )
        .unwrap();
        for _ in 0..5 {
            app.update();
        }
        assert_eq!(
            app.world().resource::<GroupEditContext>().stack,
            vec![ElementId(30)]
        );
    }

    #[test]
    fn native_split_frame_and_triple_clicks_preserve_button_order() {
        use ButtonState::{Pressed, Released};
        let (mut app, window) = native_selection_app();
        queue_native_edges(&mut app, window, &[Pressed]);
        app.update();
        queue_native_edges(&mut app, window, &[Released, Pressed]);
        app.update();
        assert!(app.world().resource::<GroupEditContext>().is_root());
        queue_native_edges(&mut app, window, &[Released, Pressed, Released]);
        app.update();
        assert_eq!(
            app.world().resource::<GroupEditContext>().stack,
            vec![ElementId(30)]
        );
        let roof = find_entity_by_element_id_readonly(app.world(), ElementId(20)).unwrap();
        assert!(
            app.world().get::<Selected>(roof).is_some(),
            "a third click selects the child; it does not consume another pair"
        );
    }

    #[test]
    fn native_ui_capture_cancels_pending_press_and_does_not_replay() {
        use ButtonState::{Pressed, Released};
        let (mut app, window) = native_selection_app();
        queue_native_edges(&mut app, window, &[Pressed]);
        app.update();
        app.insert_resource(InputOwnership::UiCapture);
        queue_native_edges(&mut app, window, &[Released, Pressed, Released]);
        app.update();
        app.insert_resource(InputOwnership::Idle);
        queue_native_edges(&mut app, window, &[Released]);
        app.update();
        assert!(app.world().resource::<GroupEditContext>().is_root());
        assert!(app
            .world_mut()
            .query_filtered::<Entity, With<Selected>>()
            .iter(app.world())
            .next()
            .is_none());
    }

    #[test]
    fn native_pointer_positions_reject_coalesced_drags_and_distant_click_pairs() {
        use bevy::window::CursorMoved;
        use ButtonState::{Pressed, Released};
        let (mut app, window) = native_selection_app();
        let move_to = |app: &mut App, position| {
            app.world_mut()
                .resource_mut::<Messages<WindowEvent>>()
                .write(WindowEvent::CursorMoved(CursorMoved {
                    window,
                    position,
                    delta: None,
                }));
        };
        move_to(&mut app, Vec2::new(400.0, 300.0));
        queue_native_edges(&mut app, window, &[Pressed]);
        move_to(&mut app, Vec2::new(415.0, 300.0));
        queue_native_edges(&mut app, window, &[Released]);
        app.update();
        assert!(app
            .world_mut()
            .query_filtered::<Entity, With<Selected>>()
            .iter(app.world())
            .next()
            .is_none());
        queue_native_edges(&mut app, window, &[Pressed, Released]);
        move_to(&mut app, Vec2::new(400.0, 300.0));
        queue_native_edges(&mut app, window, &[Pressed, Released]);
        app.update();
        assert!(
            app.world().resource::<GroupEditContext>().is_root(),
            "distant clicks on the same aggregate are not a double-click"
        );
    }

    #[test]
    fn injected_button_messages_and_foreign_window_events_are_not_confused() {
        use ButtonState::{Pressed, Released};
        let (mut app, window) = native_selection_app();
        let foreign = app.world_mut().spawn(Window::default()).id();
        queue_native_edges(&mut app, foreign, &[Pressed, Released, Pressed, Released]);
        app.update();
        assert!(app.world().resource::<GroupEditContext>().is_root());
        for state in [Pressed, Released, Pressed, Released] {
            // The public UX harness emits typed messages, not WindowEvent.
            app.world_mut()
                .resource_mut::<Messages<MouseButtonInput>>()
                .write(MouseButtonInput {
                    button: MouseButton::Left,
                    state,
                    window,
                });
        }
        app.update();
        assert_eq!(
            app.world().resource::<GroupEditContext>().stack,
            vec![ElementId(30)]
        );
    }

    #[test]
    fn completed_double_clicks_descend_nested_groups_without_reselecting_ancestors() {
        let mut world = World::new();
        world.insert_resource(LayerRegistry::default());
        world.insert_resource(GroupEditContext::default());
        world.insert_resource(OccurrenceEditContext::default());
        world.insert_resource(FaceEditContext::default());
        world.insert_resource(DoubleClickTracker::default());
        world.insert_resource(SelectionPressCapture::default());

        let roof_part_id = ElementId(10);
        let roof_group_id = ElementId(20);
        let building_group_id = ElementId(30);
        let roof_part = world.spawn(roof_part_id).id();
        let roof_group = world
            .spawn((
                roof_group_id,
                GroupMembers {
                    name: "Standing-seam gabled roof".to_string(),
                    member_ids: vec![roof_part_id],
                    frame: Default::default(),
                    linked_model: None,
                },
            ))
            .id();
        let building_group = world
            .spawn((
                building_group_id,
                GroupMembers {
                    name: "Building".to_string(),
                    member_ids: vec![roof_group_id],
                    frame: Default::default(),
                    linked_model: None,
                },
            ))
            .id();

        let click_roof_part = |world: &mut World, now| {
            let target = resolve_selection_click_target(world, Some(roof_part)).entity;
            complete_selection_click(world, target, false, now);
        };

        click_roof_part(&mut world, 1.0);
        assert!(world.get::<Selected>(building_group).is_some());
        assert!(world.resource::<GroupEditContext>().is_root());

        click_roof_part(&mut world, 1.1);
        assert_eq!(
            world.resource::<GroupEditContext>().stack,
            vec![building_group_id]
        );
        assert!(world.get::<Selected>(building_group).is_none());
        assert!(world.get::<Selected>(roof_group).is_none());

        click_roof_part(&mut world, 1.2);
        assert!(world.get::<Selected>(roof_group).is_some());
        assert!(world.get::<Selected>(building_group).is_none());

        click_roof_part(&mut world, 1.3);
        assert_eq!(
            world.resource::<GroupEditContext>().stack,
            vec![building_group_id, roof_group_id]
        );
        assert!(world.get::<Selected>(roof_group).is_none());
        assert!(world.get::<Selected>(building_group).is_none());

        click_roof_part(&mut world, 1.4);
        assert!(world.get::<Selected>(roof_part).is_some());
        assert!(world.get::<Selected>(roof_group).is_none());
        assert!(world.get::<Selected>(building_group).is_none());
        assert!(!world.resource::<FaceEditContext>().is_active());
    }

    #[test]
    fn reconciled_assembly_clicks_descend_house_wall_and_recipe_groups_stably() {
        use crate::plugins::modeling::{
            assembly::{AssemblyMemberRef, SemanticAssembly},
            group::reconcile_semantic_assembly_groups,
        };

        let mut world = World::new();
        world.insert_resource(LayerRegistry::default());
        world.insert_resource(GroupEditContext::default());
        world.insert_resource(OccurrenceEditContext::default());
        world.insert_resource(FaceEditContext::default());
        world.insert_resource(DoubleClickTracker::default());
        world.insert_resource(SelectionPressCapture::default());
        let mut allocator = crate::plugins::identity::ElementIdAllocator::default();
        allocator.set_next(300);
        world.insert_resource(allocator);

        let wall_id = ElementId(6);
        let recipe_group_id = ElementId(7);
        let wall_assembly_id = ElementId(250);
        let wall_group_id = ElementId(251);
        let house_assembly_id = ElementId(260);
        let house_group_id = ElementId(261);
        let wall = world.spawn(wall_id).id();
        let recipe_group = world
            .spawn((
                recipe_group_id,
                GroupMembers {
                    name: "wall recipe".into(),
                    member_ids: vec![wall_id],
                    frame: Default::default(),
                    linked_model: None,
                },
            ))
            .id();
        world.spawn((
            wall_assembly_id,
            SemanticAssembly {
                assembly_type: "wall_assembly".into(),
                label: "East exterior wall assembly".into(),
                members: vec![AssemblyMemberRef {
                    target: wall_id,
                    role: "exterior_wall".into(),
                }],
                parameters: serde_json::Value::Null,
                metadata: serde_json::Value::Null,
            },
        ));
        let wall_group = world
            .spawn((
                wall_group_id,
                GroupMembers {
                    name: "East exterior wall assembly".into(),
                    member_ids: vec![wall_id],
                    frame: Default::default(),
                    linked_model: None,
                },
            ))
            .id();
        world.spawn((
            house_assembly_id,
            SemanticAssembly {
                assembly_type: "house".into(),
                label: "House".into(),
                members: vec![AssemblyMemberRef {
                    target: wall_assembly_id,
                    role: "exterior_wall".into(),
                }],
                parameters: serde_json::Value::Null,
                metadata: serde_json::Value::Null,
            },
        ));
        let house_group = world
            .spawn((
                house_group_id,
                GroupMembers {
                    name: "House".into(),
                    member_ids: vec![wall_assembly_id],
                    frame: Default::default(),
                    linked_model: None,
                },
            ))
            .id();

        let report = reconcile_semantic_assembly_groups(&mut world);
        assert_eq!(report.linked_assemblies, 2);
        assert_eq!(report.rewritten_groups, 2);

        let click_wall = |world: &mut World, now| {
            let target =
                capture_selection_press(world, Some(wall), Vec2::new(320.0, 240.0), false, false);
            complete_selection_release(world, Vec2::new(320.0, 240.0), now);
            target
        };

        assert_eq!(click_wall(&mut world, 1.0), Some(house_group));
        assert!(world.get::<Selected>(house_group).is_some());
        assert_eq!(click_wall(&mut world, 1.1), Some(house_group));
        assert_eq!(
            world.resource::<GroupEditContext>().stack,
            vec![house_group_id]
        );

        assert_eq!(click_wall(&mut world, 1.2), Some(wall_group));
        assert!(world.get::<Selected>(wall_group).is_some());
        assert_eq!(click_wall(&mut world, 1.3), Some(wall_group));
        assert_eq!(
            world.resource::<GroupEditContext>().stack,
            vec![house_group_id, wall_group_id]
        );

        assert_eq!(click_wall(&mut world, 1.4), Some(recipe_group));
        assert!(world.get::<Selected>(recipe_group).is_some());
    }

    #[test]
    fn selected_roof_double_click_descends_one_level_instead_of_promoting_to_house() {
        let mut world = World::new();
        world.insert_resource(LayerRegistry::default());
        world.insert_resource(GroupEditContext::default());
        world.insert_resource(OccurrenceEditContext::default());
        world.insert_resource(FaceEditContext::default());
        world.insert_resource(DoubleClickTracker::default());
        world.insert_resource(SelectionPressCapture::default());

        let panel_id = ElementId(10);
        let covering_group_id = ElementId(15);
        let roof_group_id = ElementId(20);
        let wall_id = ElementId(25);
        let house_group_id = ElementId(30);
        let panel = world.spawn(panel_id).id();
        let covering_group = world
            .spawn((
                covering_group_id,
                GroupMembers {
                    name: "Roof covering".to_string(),
                    member_ids: vec![panel_id],
                    frame: Default::default(),
                    linked_model: None,
                },
            ))
            .id();
        let roof_group = world
            .spawn((
                roof_group_id,
                GroupMembers {
                    name: "Gabled roof".to_string(),
                    member_ids: vec![covering_group_id],
                    frame: Default::default(),
                    linked_model: None,
                },
                Selected,
            ))
            .id();
        world.spawn(wall_id);
        let house_group = world
            .spawn((
                house_group_id,
                GroupMembers {
                    name: "House".to_string(),
                    member_ids: vec![roof_group_id, wall_id],
                    frame: Default::default(),
                    linked_model: None,
                },
            ))
            .id();

        let click_panel = |world: &mut World, now| {
            let target =
                capture_selection_press(world, Some(panel), Vec2::new(320.0, 240.0), false, false);
            complete_selection_release(world, Vec2::new(320.0, 240.0), now);
            target
        };

        assert_eq!(click_panel(&mut world, 1.0), Some(roof_group));
        assert!(world.get::<Selected>(roof_group).is_some());
        assert!(world.get::<Selected>(house_group).is_none());

        assert_eq!(click_panel(&mut world, 1.1), Some(roof_group));
        assert_eq!(
            world.resource::<GroupEditContext>().stack,
            vec![roof_group_id]
        );
        assert!(world.get::<Selected>(roof_group).is_none());
        assert!(world.get::<Selected>(house_group).is_none());

        assert_eq!(click_panel(&mut world, 1.2), Some(covering_group));
        assert!(world.get::<Selected>(covering_group).is_some());
        assert_eq!(click_panel(&mut world, 1.3), Some(covering_group));
        assert_eq!(
            world.resource::<GroupEditContext>().stack,
            vec![roof_group_id, covering_group_id]
        );
        assert!(world.get::<Selected>(house_group).is_none());
    }

    #[test]
    fn native_outside_click_climbs_nested_selection_and_clears_at_root() {
        use ButtonState::{Pressed, Released};
        let (mut app, window) = native_selection_app();
        let roof = find_entity_by_element_id_readonly(app.world(), ElementId(20)).unwrap();
        let house = find_entity_by_element_id_readonly(app.world(), ElementId(30)).unwrap();
        // Reproduce a nested selection reached through viewport descent.
        app.world_mut()
            .resource_mut::<GroupEditContext>()
            .enter(ElementId(30));
        app.world_mut().entity_mut(roof).insert(Selected);
        queue_native_cursor(&mut app, window, Vec2::new(790.0, 590.0));
        queue_native_edges(&mut app, window, &[Pressed]);
        app.update();
        assert!(
            app.world().get::<Selected>(roof).is_some(),
            "press must not navigate"
        );
        queue_native_edges(&mut app, window, &[Released]);
        app.update();
        assert!(app.world().get::<Selected>(house).is_some());
        assert!(app.world().get::<Selected>(roof).is_none());
        assert!(app.world().resource::<GroupEditContext>().is_root());
        queue_native_edges(&mut app, window, &[Pressed, Released]);
        app.update();
        assert!(app.world().get::<Selected>(house).is_none());
    }

    /// With a top-level item selected, a click on another item selects it at
    /// once; there is no enclosing level to step out to first.
    #[test]
    fn a_click_on_another_top_level_item_selects_it() {
        let mut world = World::new();
        world.init_resource::<SelectionPressCapture>();
        world.init_resource::<DoubleClickTracker>();
        world.init_resource::<GroupEditContext>();
        world.init_resource::<FaceEditContext>();
        let first = world.spawn((ElementId(1), Selected)).id();
        let second = world.spawn(ElementId(2)).id();
        assert!(!selection_has_outer_level(&mut world));
        world.entity_mut(first).remove::<Selected>();
        world.entity_mut(second).insert(Selected);
        assert!(!selection_has_outer_level(&mut world));
        world
            .resource_mut::<GroupEditContext>()
            .enter(ElementId(30));
        assert!(selection_has_outer_level(&mut world));
    }

    #[test]
    fn native_outside_click_exits_face_editing_and_clears_subobjects() {
        use ButtonState::{Pressed, Released};
        let (mut app, window) = native_selection_app();
        let solid = find_entity_by_element_id_readonly(app.world(), ElementId(10)).unwrap();
        app.world_mut().insert_resource(SubobjectSelection {
            refs: vec![crate::capability_registry::SelectableSubobjectRef::Face {
                element_id: 10,
                face: crate::capability_registry::GeneratedFaceRef::BoxFace {
                    axis: 0,
                    positive: true,
                },
            }],
        });
        app.world_mut()
            .resource_mut::<FaceEditContext>()
            .enter(solid, ElementId(10));
        app.world_mut()
            .insert_resource(crate::plugins::face_edit::FaceDrawingContext {
                active: true,
                points: vec![Vec3::ZERO],
                ..Default::default()
            });
        // A drag that began outside must not dismiss face editing.
        queue_native_cursor(&mut app, window, Vec2::new(790.0, 590.0));
        queue_native_edges(&mut app, window, &[Pressed]);
        app.update();
        queue_native_cursor(&mut app, window, Vec2::new(700.0, 500.0));
        queue_native_edges(&mut app, window, &[Released]);
        app.update();
        assert!(app.world().resource::<FaceEditContext>().is_active());
        queue_native_edges(&mut app, window, &[Pressed, Released]);
        app.update();
        assert!(!app.world().resource::<FaceEditContext>().is_active());
        assert!(app.world().get::<Selected>(solid).is_some());
        assert!(app.world().resource::<SubobjectSelection>().refs.is_empty());
        assert!(
            !app.world()
                .resource::<crate::plugins::face_edit::FaceDrawingContext>()
                .active
        );
    }

    #[test]
    fn native_click_inside_assembly_bounds_preserves_context_and_shift_is_additive() {
        use crate::plugins::modeling::{group::GroupFactory, primitives::BoxPrimitive};
        use ButtonState::{Pressed, Released};
        let (mut app, window) = native_selection_app();
        app.world_mut()
            .resource_mut::<CapabilityRegistry>()
            .register_factory(GroupFactory);
        let solid = find_entity_by_element_id_readonly(app.world(), ElementId(10)).unwrap();
        // A gap between two pieces still lies inside the selected bounding box.
        app.world_mut()
            .get_mut::<BoxPrimitive>(solid)
            .unwrap()
            .centre
            .x = -1.0;
        app.world_mut().spawn((
            ElementId(11),
            BoxPrimitive {
                centre: Vec3::X,
                half_extents: Vec3::splat(0.25),
            },
        ));
        let roof = find_entity_by_element_id_readonly(app.world(), ElementId(20)).unwrap();
        app.world_mut()
            .get_mut::<GroupMembers>(roof)
            .unwrap()
            .member_ids
            .push(ElementId(11));
        app.world_mut()
            .resource_mut::<GroupEditContext>()
            .enter(ElementId(30));
        app.world_mut()
            .resource_mut::<GroupEditContext>()
            .enter(ElementId(20));
        queue_native_edges(&mut app, window, &[Pressed, Released]);
        app.update();
        assert_eq!(
            app.world().resource::<GroupEditContext>().stack,
            vec![ElementId(30), ElementId(20)]
        );
        queue_native_cursor(&mut app, window, Vec2::new(790.0, 590.0));
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ShiftLeft);
        queue_native_edges(&mut app, window, &[Pressed, Released]);
        app.update();
        assert_eq!(app.world().resource::<GroupEditContext>().stack.len(), 2);
    }

    fn queue_native_modifier(app: &mut App, window: Entity, key_code: KeyCode, state: ButtonState) {
        use bevy::input::keyboard::{Key, KeyboardInput, NativeKey};
        let event = KeyboardInput {
            key_code,
            logical_key: Key::Unidentified(NativeKey::Unidentified),
            state,
            text: None,
            repeat: false,
            window,
        };
        app.world_mut()
            .write_message(WindowEvent::KeyboardInput(event.clone()));
        app.world_mut().write_message(event);
    }

    #[test]
    fn native_command_click_retains_modifier_released_before_the_frame() {
        use ButtonState::{Pressed, Released};
        let (mut app, window) = native_selection_app();
        let parent = find_entity_by_element_id_readonly(app.world(), ElementId(30)).unwrap();
        app.world_mut().entity_mut(parent).insert(Selected);
        queue_native_modifier(&mut app, window, KeyCode::SuperLeft, Pressed);
        queue_native_edges(&mut app, window, &[Pressed, Released]);
        queue_native_modifier(&mut app, window, KeyCode::SuperLeft, Released);
        app.update();
        assert!(!app
            .world()
            .resource::<ButtonInput<KeyCode>>()
            .pressed(KeyCode::SuperLeft));
        let solid = find_entity_by_element_id_readonly(app.world(), ElementId(10)).unwrap();
        assert!(app.world().get::<Selected>(solid).is_some());
        assert!(app.world().get::<Selected>(parent).is_none());
        // The modifier must not leak into the next ordinary click.
        queue_native_edges(&mut app, window, &[Pressed, Released]);
        app.update();
        assert!(app.world().get::<Selected>(parent).is_some());
    }

    #[test]
    fn native_shift_click_retains_additive_modifier_released_before_the_frame() {
        use ButtonState::{Pressed, Released};
        let (mut app, window) = native_selection_app();
        let unrelated = app.world_mut().spawn((ElementId(40), Selected)).id();
        queue_native_modifier(&mut app, window, KeyCode::ShiftLeft, Pressed);
        queue_native_edges(&mut app, window, &[Pressed, Released]);
        queue_native_modifier(&mut app, window, KeyCode::ShiftLeft, Released);
        app.update();
        let parent = find_entity_by_element_id_readonly(app.world(), ElementId(30)).unwrap();
        assert!(app.world().get::<Selected>(parent).is_some());
        assert!(app.world().get::<Selected>(unrelated).is_some());
    }

    #[test]
    fn native_command_click_can_select_another_object_without_stepping_out() {
        use ButtonState::{Pressed, Released};
        let (mut app, window) = native_selection_app();
        let unrelated = app.world_mut().spawn((ElementId(40), Selected)).id();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::SuperLeft);
        queue_native_edges(&mut app, window, &[Pressed, Released]);
        app.update();
        let solid = find_entity_by_element_id_readonly(app.world(), ElementId(10)).unwrap();
        assert!(app.world().get::<Selected>(solid).is_some());
        assert!(app.world().get::<Selected>(unrelated).is_none());
    }

    #[test]
    fn native_outside_click_matches_the_rotated_group_selection_box() {
        use crate::plugins::modeling::{group::GroupFactory, primitives::BoxPrimitive};
        use ButtonState::{Pressed, Released};
        let (mut app, window) = native_selection_app();
        app.world_mut()
            .resource_mut::<CapabilityRegistry>()
            .register_factory(GroupFactory);
        let solid = find_entity_by_element_id_readonly(app.world(), ElementId(10)).unwrap();
        let rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
        app.world_mut()
            .get_mut::<BoxPrimitive>(solid)
            .unwrap()
            .half_extents = Vec3::new(1.5, 0.1, 0.1);
        app.world_mut()
            .entity_mut(solid)
            .insert((ShapeRotation(rotation), Mesh3d(Handle::default())));
        let roof = find_entity_by_element_id_readonly(app.world(), ElementId(20)).unwrap();
        app.world_mut()
            .get_mut::<GroupMembers>(roof)
            .unwrap()
            .frame
            .rotation = rotation;
        app.world_mut().entity_mut(roof).insert(Selected);
        let position = {
            let world = app.world_mut();
            let (camera, transform) = world
                .query_filtered::<(&Camera, &GlobalTransform), With<OrbitCamera>>()
                .single(world)
                .unwrap();
            camera
                .world_to_viewport(transform, Vec3::new(0.9, -0.9, 0.0))
                .unwrap()
        };
        queue_native_cursor(&mut app, window, position);
        queue_native_edges(&mut app, window, &[Pressed, Released]);
        app.update();
        let house = find_entity_by_element_id_readonly(app.world(), ElementId(30)).unwrap();
        assert!(
            app.world().get::<Selected>(house).is_some(),
            "outside oriented box, inside its world AABB"
        );
    }

    #[test]
    fn native_outside_click_exits_occurrence_without_selecting_background() {
        use ButtonState::{Pressed, Released};
        let (mut app, window) = native_selection_app();
        let owner = app
            .world_mut()
            .spawn((
                ElementId(50),
                OccurrenceIdentity::new(DefinitionId("compound".into()), 1),
            ))
            .id();
        app.world_mut()
            .resource_mut::<OccurrenceEditContext>()
            .enter(ElementId(50));
        queue_native_cursor(&mut app, window, Vec2::new(790.0, 590.0));
        queue_native_edges(&mut app, window, &[Pressed, Released]);
        app.update();
        assert!(app.world().resource::<OccurrenceEditContext>().is_root());
        assert!(app.world().get::<Selected>(owner).is_some());
    }

    #[test]
    fn group_focus_switches_outside_geometry_between_muted_hidden_and_restored() {
        let mut app = App::new();
        app.init_resource::<Assets<StandardMaterial>>()
            .init_resource::<PreviousGroupEditContext>()
            .init_resource::<PreviousOccurrenceEditContext>()
            .init_resource::<OccurrenceEditContext>()
            .insert_resource(GroupEditFocusSettings::default())
            .add_systems(Update, update_group_edit_muting);

        let original_material = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        let active_id = ElementId(10);
        let group_id = ElementId(20);
        let outside_id = ElementId(30);
        let active = app
            .world_mut()
            .spawn((
                active_id,
                Visibility::Visible,
                MeshMaterial3d(original_material.clone()),
            ))
            .id();
        app.world_mut().spawn((
            group_id,
            GroupMembers {
                name: "Active group".to_string(),
                member_ids: vec![active_id],
                frame: Default::default(),
                linked_model: None,
            },
        ));
        let outside = app
            .world_mut()
            .spawn((
                outside_id,
                Visibility::Visible,
                MeshMaterial3d(original_material.clone()),
            ))
            .id();
        let mut context = GroupEditContext::default();
        context.enter(group_id);
        app.insert_resource(context);

        app.update();
        assert!(app.world().get::<GroupEditMuted>(outside).is_some());
        assert_eq!(
            app.world().get::<Visibility>(outside),
            Some(&Visibility::Visible)
        );
        assert!(app.world().get::<MutedMaterialRestore>(outside).is_some());
        assert!(app.world().get::<GroupEditMuted>(active).is_none());

        app.world_mut()
            .resource_mut::<GroupEditFocusSettings>()
            .hide_outside = true;
        app.update();
        assert_eq!(
            app.world().get::<Visibility>(outside),
            Some(&Visibility::Hidden)
        );
        assert!(app
            .world()
            .get::<GroupEditVisibilityRestore>(outside)
            .is_some());
        assert!(app.world().get::<MutedMaterialRestore>(outside).is_none());

        app.world_mut()
            .resource_mut::<GroupEditFocusSettings>()
            .hide_outside = false;
        app.update();
        assert_eq!(
            app.world().get::<Visibility>(outside),
            Some(&Visibility::Visible)
        );
        assert!(app.world().get::<MutedMaterialRestore>(outside).is_some());

        app.insert_resource(GroupEditContext::default());
        app.update();
        assert!(app.world().get::<GroupEditMuted>(outside).is_none());
        assert!(app
            .world()
            .get::<GroupEditVisibilityRestore>(outside)
            .is_none());
        assert!(app.world().get::<MutedMaterialRestore>(outside).is_none());
        assert_eq!(
            app.world()
                .get::<MeshMaterial3d<StandardMaterial>>(outside)
                .expect("outside material should be restored")
                .0,
            original_material
        );
    }

    #[test]
    fn box_select_nested_group_member_selects_top_level_group_at_root() {
        let mut world = World::new();
        let child_id = ElementId(10);
        let nested_id = ElementId(20);
        let parent_id = ElementId(30);
        let child = world.spawn(child_id).id();
        world.spawn((
            nested_id,
            GroupMembers {
                name: "Nested".to_string(),
                member_ids: vec![child_id],
                frame: Default::default(),
                linked_model: None,
            },
        ));
        let parent = world
            .spawn((
                parent_id,
                GroupMembers {
                    name: "Parent".to_string(),
                    member_ids: vec![nested_id],
                    frame: Default::default(),
                    linked_model: None,
                },
            ))
            .id();
        let edit_context = GroupEditContext::default();
        let mut system_state: bevy::ecs::system::SystemState<Query<GroupMembershipQueryItem>> =
            bevy::ecs::system::SystemState::new(&mut world);
        let group_query = system_state
            .get(&world)
            .expect("group membership query should initialize in test world");

        let target = redirect_to_group_query(child, child_id, &edit_context, &group_query);

        assert_eq!(target, parent);
    }

    #[test]
    fn box_select_direct_group_member_selects_member_in_group_edit_context() {
        let (mut world, child, _, child_id, group_id) = selection_world_with_group();
        let mut edit_context = GroupEditContext::default();
        edit_context.enter(group_id);
        let mut system_state: bevy::ecs::system::SystemState<Query<GroupMembershipQueryItem>> =
            bevy::ecs::system::SystemState::new(&mut world);
        let group_query = system_state
            .get(&world)
            .expect("group membership query should initialize in test world");

        let target = redirect_to_group_query(child, child_id, &edit_context, &group_query);

        assert_eq!(target, child);
    }

    /// A row click in the Outliner/Layers panel, or a model-api `set_selection`,
    /// names one element. Normalization must leave it alone instead of promoting
    /// it to the enclosing group the way a viewport raycast does.
    #[test]
    fn selection_normalization_keeps_explicitly_named_group_member_at_root() {
        let (mut world, child, group, _, _) = selection_world_with_group();
        world.entity_mut(child).insert(Selected);

        normalize_selection_boundaries(&mut world);

        assert!(world.get::<Selected>(child).is_some());
        assert!(world.get::<Selected>(group).is_none());
    }

    /// The promotion that normalization used to apply belongs to viewport hit
    /// resolution, and must still happen there.
    #[test]
    fn viewport_click_still_promotes_group_member_to_group_at_root() {
        let (mut world, child, group, _, _) = selection_world_with_group();

        assert_eq!(resolve_entity_for_selection(&world, child), Some(group));
        assert_eq!(
            resolve_selection_click_target(&mut world, Some(child)).entity,
            Some(group)
        );
    }

    /// A nested group is a legitimate selection target in its own right — this is
    /// the case that collapsed to the outermost group for every non-`DirectSelection`
    /// element (roof, foundation, walls, openings).
    #[test]
    fn selection_normalization_keeps_nested_group_selected_at_root() {
        let mut world = World::new();
        world.insert_resource(LayerRegistry::default());
        world.insert_resource(GroupEditContext::default());

        let leaf_id = ElementId(10);
        let nested_id = ElementId(20);
        let house_id = ElementId(30);
        world.spawn(leaf_id);
        let nested = world
            .spawn((
                nested_id,
                GroupMembers {
                    name: "Roof".to_string(),
                    member_ids: vec![leaf_id],
                    frame: Default::default(),
                    linked_model: None,
                },
            ))
            .id();
        let house = world
            .spawn((
                house_id,
                GroupMembers {
                    name: "House".to_string(),
                    member_ids: vec![nested_id],
                    frame: Default::default(),
                    linked_model: None,
                },
            ))
            .id();
        world.entity_mut(nested).insert(Selected);

        normalize_selection_boundaries(&mut world);

        assert!(world.get::<Selected>(nested).is_some());
        assert!(world.get::<Selected>(house).is_none());
    }

    #[test]
    fn selection_normalization_keeps_direct_member_inside_group_edit_context() {
        let (mut world, child, group, _, group_id) = selection_world_with_group();
        let mut edit_context = GroupEditContext::default();
        edit_context.enter(group_id);
        world.insert_resource(edit_context);
        world.entity_mut(child).insert(Selected);

        normalize_selection_boundaries(&mut world);

        assert!(world.get::<Selected>(child).is_some());
        assert!(world.get::<Selected>(group).is_none());
    }

    #[test]
    fn selection_normalization_keeps_each_named_nested_member_at_root() {
        let mut world = World::new();
        world.insert_resource(LayerRegistry::default());
        world.insert_resource(GroupEditContext::default());

        let child_a_id = ElementId(10);
        let child_b_id = ElementId(11);
        let nested_id = ElementId(20);
        let parent_id = ElementId(30);
        let child_a = world.spawn(child_a_id).id();
        let child_b = world.spawn(child_b_id).id();
        world.spawn((
            nested_id,
            GroupMembers {
                name: "Nested".to_string(),
                member_ids: vec![child_a_id, child_b_id],
                frame: Default::default(),
                linked_model: None,
            },
        ));
        let parent = world
            .spawn((
                parent_id,
                GroupMembers {
                    name: "Parent".to_string(),
                    member_ids: vec![nested_id],
                    frame: Default::default(),
                    linked_model: None,
                },
            ))
            .id();
        world.entity_mut(child_a).insert(Selected);
        world.entity_mut(child_b).insert(Selected);

        normalize_selection_boundaries(&mut world);

        assert!(world.get::<Selected>(child_a).is_some());
        assert!(world.get::<Selected>(child_b).is_some());
        assert!(world.get::<Selected>(parent).is_none());
    }

    /// Entering a group still bounds the selection, but anywhere in that group's
    /// subtree stays selectable — naming a nested member must not drop it.
    #[test]
    fn selection_normalization_keeps_deep_member_inside_group_edit_context() {
        let mut world = World::new();
        world.insert_resource(LayerRegistry::default());

        let leaf_id = ElementId(10);
        let nested_id = ElementId(20);
        let active_id = ElementId(30);
        let outside_id = ElementId(40);
        let leaf = world.spawn(leaf_id).id();
        world.spawn((
            nested_id,
            GroupMembers {
                name: "Nested".to_string(),
                member_ids: vec![leaf_id],
                frame: Default::default(),
                linked_model: None,
            },
        ));
        world.spawn((
            active_id,
            GroupMembers {
                name: "Active".to_string(),
                member_ids: vec![nested_id],
                frame: Default::default(),
                linked_model: None,
            },
        ));
        let outside = world.spawn(outside_id).id();
        let mut edit_context = GroupEditContext::default();
        edit_context.enter(active_id);
        world.insert_resource(edit_context);
        world.entity_mut(leaf).insert(Selected);
        world.entity_mut(outside).insert(Selected);

        normalize_selection_boundaries(&mut world);

        assert!(world.get::<Selected>(leaf).is_some(), "deep member stays");
        assert!(
            world.get::<Selected>(outside).is_none(),
            "geometry outside the entered group is dropped"
        );
    }

    #[test]
    fn status_bar_shows_the_semantic_label_of_the_selected_entity() {
        use crate::plugins::{
            modeling::{
                generic_factory::PrimitiveFactory,
                primitives::{BoxPrimitive, ShapeRotation},
            },
            refinement::SemanticIntent,
        };
        let mut world = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
        world.insert_resource(registry);
        world.init_resource::<StatusBarData>();
        world.init_resource::<GroupEditContext>();
        world.init_resource::<OccurrenceEditContext>();
        let entity = world
            .spawn((
                ElementId(1),
                BoxPrimitive {
                    centre: Vec3::ZERO,
                    half_extents: Vec3::splat(0.5),
                },
                ShapeRotation::default(),
                Selected,
            ))
            .id();
        update_selection_status(&mut world);
        assert!(world
            .resource::<StatusBarData>()
            .selection_summary
            .starts_with("Selected: Box at"));
        world.entity_mut(entity).insert(SemanticIntent {
            parameters: serde_json::json!({"label": "Gable block"}),
            ..Default::default()
        });
        update_selection_status(&mut world);
        assert_eq!(
            world.resource::<StatusBarData>().selection_summary,
            "Selected: Gable block"
        );
    }
}

fn find_box_select_occurrence_owner<'a>(
    owner_query: &'a Query<BoxSelectOccurrenceOwnerQueryItem, With<OccurrenceIdentity>>,
    owner: ElementId,
) -> Option<(Entity, ElementId, Option<&'a LayerAssignment>, bool)> {
    owner_query
        .iter()
        .find(|(_, element_id, _, _)| **element_id == owner)
        .map(|(entity, element_id, layer_assignment, is_muted)| {
            (entity, *element_id, layer_assignment, is_muted)
        })
}

fn aabb_to_world_bounds(
    aabb: &bevy::camera::primitives::Aabb,
    transform: &GlobalTransform,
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
        let world_corner = transform.transform_point(*corner);
        world_min = world_min.min(world_corner);
        world_max = world_max.max(world_corner);
    }
    EntityBounds {
        min: world_min,
        max: world_max,
    }
}

fn entity_screen_bounds_match(
    bounds: &EntityBounds,
    camera: &Camera,
    camera_transform: &GlobalTransform,
    rect_min: Vec2,
    rect_max: Vec2,
    window_select: bool,
) -> bool {
    let corners = bounds.corners();
    let mut screen_min = Vec2::splat(f32::MAX);
    let mut screen_max = Vec2::splat(f32::MIN);
    let mut any_visible = false;

    for corner in &corners {
        if let Ok(screen_pos) = camera.world_to_viewport(camera_transform, *corner) {
            screen_min = screen_min.min(screen_pos);
            screen_max = screen_max.max(screen_pos);
            any_visible = true;
        }
    }

    if !any_visible {
        return false;
    }

    if window_select {
        // Window select: entity must be fully inside
        screen_min.x >= rect_min.x
            && screen_min.y >= rect_min.y
            && screen_max.x <= rect_max.x
            && screen_max.y <= rect_max.y
    } else {
        // Crossing select: entity must overlap
        screen_min.x <= rect_max.x
            && screen_max.x >= rect_min.x
            && screen_min.y <= rect_max.y
            && screen_max.y >= rect_min.y
    }
}

fn redirect_to_group_query(
    entity: Entity,
    element_id: ElementId,
    edit_context: &GroupEditContext,
    group_query: &Query<(Entity, &ElementId, &GroupMembers)>,
) -> Entity {
    if edit_context.is_root() {
        if let Some(group_id) = find_top_level_group_for_query(element_id, group_query) {
            if let Some((group_entity, _, _)) = group_query
                .iter()
                .find(|(_, group_eid, _)| **group_eid == group_id)
            {
                return group_entity;
            }
        }
        return entity;
    }

    let Some(active_group_id) = edit_context.current_group() else {
        return entity;
    };

    if is_direct_child_of_group_query(element_id, active_group_id, group_query) {
        return entity;
    }

    for (group_entity, group_eid, _) in group_query.iter() {
        if !is_direct_child_of_group_query(*group_eid, active_group_id, group_query) {
            continue;
        }
        let sub_members = collect_group_members_recursive_query(*group_eid, group_query);
        if sub_members.contains(&element_id) {
            return group_entity;
        }
    }

    entity
}

fn is_direct_child_of_group_query(
    element_id: ElementId,
    group_id: ElementId,
    group_query: &Query<(Entity, &ElementId, &GroupMembers)>,
) -> bool {
    group_query.iter().any(|(_, group_eid, members)| {
        *group_eid == group_id && members.member_ids.contains(&element_id)
    })
}

fn find_top_level_group_for_query(
    element_id: ElementId,
    group_query: &Query<(Entity, &ElementId, &GroupMembers)>,
) -> Option<ElementId> {
    use std::collections::HashSet;

    let mut current = element_id;
    let mut visited = HashSet::new();
    visited.insert(current);
    loop {
        let parent_id = group_query.iter().find_map(|(_, group_eid, members)| {
            members.member_ids.contains(&current).then_some(*group_eid)
        });
        match parent_id {
            Some(parent_id) => {
                if !visited.insert(parent_id) {
                    if current == element_id {
                        return None;
                    }
                    return Some(current);
                }
                current = parent_id;
            }
            None => {
                if current == element_id {
                    return None;
                }
                return Some(current);
            }
        }
    }
}

fn collect_group_members_recursive_query(
    group_id: ElementId,
    group_query: &Query<(Entity, &ElementId, &GroupMembers)>,
) -> Vec<ElementId> {
    let mut result = Vec::new();
    let mut stack = vec![group_id];
    let mut visited = std::collections::HashSet::new();

    while let Some(current) = stack.pop() {
        if !visited.insert(current) {
            continue;
        }
        for (_, group_eid, members) in group_query.iter() {
            if *group_eid != current {
                continue;
            }
            for member_id in &members.member_ids {
                result.push(*member_id);
                stack.push(*member_id);
            }
        }
    }

    result
}

/// Redirect a hit entity to its owning group if appropriate for the current editing context.
fn redirect_hit_to_context_group(
    world: &World,
    entity: Entity,
    element_id: ElementId,
    edit_context: &GroupEditContext,
) -> Entity {
    if let Some(active_group_id) = edit_context.current_group() {
        // Inside a group: if entity is a direct child, keep it; if it belongs to a sub-group, redirect
        if is_direct_child_of_group(world, element_id, active_group_id) {
            // Check if this child is itself a group — if so, it's already the right target
            return entity;
        }
        // Check if it's a descendant of a direct child sub-group
        let mut q = world.try_query::<EntityRef>().unwrap();
        for entity_ref in q.iter(world) {
            let Some(group_eid) = entity_ref.get::<ElementId>() else {
                continue;
            };
            if entity_ref.get::<GroupMembers>().is_none() {
                continue;
            }
            if is_direct_child_of_group(world, *group_eid, active_group_id) {
                // This is a sub-group that's a direct child of the active group
                let sub_members = collect_group_members_recursive(world, *group_eid);
                if sub_members.contains(&element_id) {
                    return entity_ref.id();
                }
            }
        }
        entity
    } else {
        // Root level: redirect to top-level group
        if let Some(group_id) = find_top_level_group_for(world, element_id) {
            let mut q = world.try_query::<EntityRef>().unwrap();
            if let Some(group_entity) = q
                .iter(world)
                .find(|e| e.get::<ElementId>().copied() == Some(group_id))
            {
                return group_entity.id();
            }
        }
        entity
    }
}

/// Check if an element is a direct child of the given group.
fn is_direct_child_of_group(world: &World, element_id: ElementId, group_id: ElementId) -> bool {
    let mut q = world.try_query::<EntityRef>().unwrap();
    q.iter(world).any(|e| {
        e.get::<ElementId>().copied() == Some(group_id)
            && e.get::<GroupMembers>()
                .is_some_and(|m| m.member_ids.contains(&element_id))
    })
}

/// Find the top-level group that (transitively) owns a given element.
///
/// Defends against cycles in the group-membership graph (a group whose
/// member chain eventually points back at itself). Cycles are not
/// supposed to exist, but a malformed import or a bug in group editing
/// could produce one, and the loop must not hang the app.
fn find_top_level_group_for(world: &World, element_id: ElementId) -> Option<ElementId> {
    use std::collections::HashSet;

    let mut current = element_id;
    let mut visited: HashSet<ElementId> = HashSet::new();
    visited.insert(current);
    loop {
        match find_group_for_member(world, current) {
            Some(parent_id) => {
                if !visited.insert(parent_id) {
                    // Cycle detected — bail out at the deepest unique
                    // ancestor we reached. Returning the last `current`
                    // matches the documented contract (a top-level
                    // group, even if the graph is malformed).
                    if current == element_id {
                        return None;
                    }
                    return Some(current);
                }
                current = parent_id;
            }
            None => {
                // current is not a member of any group
                if current == element_id {
                    return None; // The original element is top-level, no group
                }
                return Some(current);
            }
        }
    }
}

fn draw_box_select_rect(
    box_state: Res<BoxSelectState>,
    window_query: Query<&Window, With<PrimaryWindow>>,
    mut contexts: EguiContexts,
) {
    if !box_state.is_dragging {
        return;
    }
    let Some(start) = box_state.drag_start else {
        return;
    };
    let Ok(window) = window_query.single() else {
        return;
    };
    let Some(cursor_position) = cursor_window_position(window) else {
        return;
    };
    let Ok(ctx_ref) = contexts.ctx_mut() else {
        return;
    };

    let end = cursor_position;
    let is_window = end.x >= start.x;
    let border_color = if is_window {
        BOX_SELECT_WINDOW_BORDER
    } else {
        BOX_SELECT_CROSSING_BORDER
    };
    let fill_color = if is_window {
        BOX_SELECT_WINDOW_COLOR
    } else {
        BOX_SELECT_CROSSING_COLOR
    };

    let rect = egui::Rect::from_two_pos(egui::pos2(start.x, start.y), egui::pos2(end.x, end.y));
    let painter = ctx_ref.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("box_select_rect"),
    ));
    painter.rect_filled(rect, 0.0, egui_color(fill_color));
    painter.rect_stroke(
        rect,
        0.0,
        egui::Stroke::new(1.5, egui_color(border_color)),
        egui::StrokeKind::Outside,
    );
}

fn egui_color(color: Color) -> egui::Color32 {
    let srgba = color.to_srgba();
    egui::Color32::from_rgba_premultiplied(
        (srgba.red * 255.0).round() as u8,
        (srgba.green * 255.0).round() as u8,
        (srgba.blue * 255.0).round() as u8,
        (srgba.alpha * 255.0).round() as u8,
    )
}

// --- Group edit muting ---

#[derive(Resource, Default)]
struct PreviousGroupEditContext {
    stack: Vec<ElementId>,
    hide_outside: bool,
}

/// Stack of definition Occurrences being edited in place, outermost first.
///
/// Public so the UX harness can report drill-down depth; mutation stays inside
/// this module so group/occurrence/face entry keeps one owner.
#[derive(Resource, Debug, Clone, Default)]
pub struct OccurrenceEditContext {
    pub stack: Vec<ElementId>,
}

impl OccurrenceEditContext {
    fn is_root(&self) -> bool {
        self.stack.is_empty()
    }

    fn current_occurrence(&self) -> Option<ElementId> {
        self.stack.last().copied()
    }

    fn enter(&mut self, occurrence_id: ElementId) {
        self.stack.push(occurrence_id);
    }

    fn exit(&mut self) {
        self.stack.pop();
    }

    fn reset(&mut self) {
        self.stack.clear();
    }
}

#[derive(Resource, Default)]
struct PreviousOccurrenceEditContext {
    stack: Vec<ElementId>,
}

const MUTED_ALPHA: f32 = 0.15;

/// Stores an entity's real material handle while it is dimmed during group/
/// occurrence editing, so it can be restored on exit. Group-edit muting swaps the
/// entity to a single shared translucent "muted" material instead of mutating the
/// shared StandardMaterial asset in place — mutating the shared asset bled the
/// alpha across every entity that shares the same material id and produced
/// conflicting per-frame writes (active members forcing alpha 1.0, muted ones
/// forcing 0.15 on the *same* asset), which flickered the whole model between
/// transparent and opaque. Per-entity handle swap is conflict-free. See ADR-058
/// follow-up.
#[derive(Component)]
pub struct MutedMaterialRestore(pub Handle<StandardMaterial>);

/// Restores the entity's pre-focus visibility after hidden group focus ends.
/// `None` means the entity did not carry a local `Visibility` component before
/// focus mode inserted one.
#[derive(Component)]
pub(crate) struct GroupEditVisibilityRestore(pub(crate) Option<Visibility>);

fn update_group_edit_muting(
    mut commands: Commands,
    edit_context: Res<GroupEditContext>,
    focus_settings: Res<GroupEditFocusSettings>,
    occurrence_edit_context: Res<OccurrenceEditContext>,
    mut previous: ResMut<PreviousGroupEditContext>,
    mut previous_occurrence: ResMut<PreviousOccurrenceEditContext>,
    entity_query: Query<
        (
            Entity,
            Option<&ElementId>,
            Option<&GeneratedOccurrencePart>,
            Has<GroupEditMuted>,
            Option<&Visibility>,
            Option<&GroupEditVisibilityRestore>,
            Has<SceneLightNode>,
        ),
        (
            Or<(With<ElementId>, With<GeneratedOccurrencePart>)>,
            Without<PreviewOnly>,
        ),
    >,
    group_query: Query<(&ElementId, &GroupMembers)>,
    changed_groups: Query<(), Changed<GroupMembers>>,
    added_authored_entities: Query<(), Added<ElementId>>,
    added_generated_parts: Query<(), Added<GeneratedOccurrencePart>>,
    material_query: Query<
        (
            Entity,
            Option<&ElementId>,
            Option<&GeneratedOccurrencePart>,
            &MeshMaterial3d<StandardMaterial>,
            Option<&MutedMaterialRestore>,
        ),
        (
            Or<(With<ElementId>, With<GeneratedOccurrencePart>)>,
            Without<PreviewOnly>,
        ),
    >,
    added_materials: Query<(), Added<MeshMaterial3d<StandardMaterial>>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut muted_material: Local<Option<Handle<StandardMaterial>>>,
) {
    if edit_context.stack == previous.stack
        && focus_settings.hide_outside == previous.hide_outside
        && occurrence_edit_context.stack == previous_occurrence.stack
        && changed_groups.is_empty()
        && added_authored_entities.is_empty()
        && added_generated_parts.is_empty()
        && added_materials.is_empty()
    {
        return;
    }
    previous.stack = edit_context.stack.clone();
    previous.hide_outside = focus_settings.hide_outside;
    previous_occurrence.stack = occurrence_edit_context.stack.clone();

    // One shared translucent material for all dimmed entities. Built once.
    let muted_handle = muted_material
        .get_or_insert_with(|| {
            materials.add(StandardMaterial {
                base_color: Color::srgba(0.55, 0.55, 0.58, MUTED_ALPHA),
                alpha_mode: AlphaMode::Blend,
                unlit: true,
                cull_mode: None,
                ..default()
            })
        })
        .clone();

    // Restore an entity's real material handle that was saved when it was dimmed.
    let restore_entity =
        |commands: &mut Commands, entity: Entity, restore: &MutedMaterialRestore| {
            if let Ok(mut ec) = commands.get_entity(entity) {
                ec.try_insert(MeshMaterial3d::<StandardMaterial>(restore.0.clone()));
                ec.try_remove::<MutedMaterialRestore>();
            }
        };

    if edit_context.is_root() && occurrence_edit_context.is_root() {
        for (entity, _, _, is_muted, _, visibility_restore, _) in &entity_query {
            if is_muted {
                if let Ok(mut ec) = commands.get_entity(entity) {
                    ec.try_remove::<GroupEditMuted>();
                }
            }
            if let Some(restore) = visibility_restore {
                if let Ok(mut ec) = commands.get_entity(entity) {
                    if let Some(visibility) = restore.0 {
                        ec.try_insert(visibility);
                    } else {
                        ec.try_remove::<Visibility>();
                    }
                    ec.try_remove::<GroupEditVisibilityRestore>();
                }
            }
        }
        for (entity, _, _, _, restore) in &material_query {
            if let Some(restore) = restore {
                restore_entity(&mut commands, entity, restore);
            }
        }
    } else {
        let active_group_id = edit_context.current_group();
        let active_occurrence_id = occurrence_edit_context.current_occurrence();
        let active_members = active_group_id
            .map(|group_id| collect_members_recursive(&group_query, group_id))
            .unwrap_or_default();

        for (
            entity,
            element_id,
            generated_part,
            is_muted,
            visibility,
            visibility_restore,
            is_scene_light,
        ) in &entity_query
        {
            let is_active_member = edit_entity_is_active(
                element_id,
                generated_part,
                active_group_id,
                active_occurrence_id,
                &active_members,
            );

            if is_active_member && is_muted {
                if let Ok(mut ec) = commands.get_entity(entity) {
                    ec.try_remove::<GroupEditMuted>();
                }
            } else if !is_active_member && !is_muted {
                if let Ok(mut ec) = commands.get_entity(entity) {
                    ec.try_insert(GroupEditMuted);
                }
            }

            if !is_active_member && focus_settings.hide_outside && !is_scene_light {
                if let Ok(mut ec) = commands.get_entity(entity) {
                    if visibility_restore.is_none() {
                        ec.try_insert(GroupEditVisibilityRestore(visibility.copied()));
                    }
                    ec.try_insert(Visibility::Hidden);
                }
            } else if let Some(restore) = visibility_restore {
                if let Ok(mut ec) = commands.get_entity(entity) {
                    if let Some(visibility) = restore.0 {
                        ec.try_insert(visibility);
                    } else {
                        ec.try_remove::<Visibility>();
                    }
                    ec.try_remove::<GroupEditVisibilityRestore>();
                }
            }
        }

        for (entity, element_id, generated_part, mat_handle, restore) in &material_query {
            let should_mute = !focus_settings.hide_outside
                && !edit_entity_is_active(
                    element_id,
                    generated_part,
                    active_group_id,
                    active_occurrence_id,
                    &active_members,
                );

            if should_mute {
                // Swap to the shared muted material, remembering the real handle.
                // Skip if already dimmed (restore present) so we never save the
                // muted handle as the "original".
                if restore.is_none() {
                    if let Ok(mut ec) = commands.get_entity(entity) {
                        ec.try_insert(MutedMaterialRestore(mat_handle.0.clone()));
                        ec.try_insert(MeshMaterial3d::<StandardMaterial>(muted_handle.clone()));
                    }
                }
            } else if let Some(restore) = restore {
                restore_entity(&mut commands, entity, restore);
            }
        }
    }
}

fn edit_entity_is_active(
    element_id: Option<&ElementId>,
    generated_part: Option<&GeneratedOccurrencePart>,
    active_group_id: Option<ElementId>,
    active_occurrence_id: Option<ElementId>,
    active_group_members: &[ElementId],
) -> bool {
    if let Some(occurrence_id) = active_occurrence_id {
        return element_id.copied() == Some(occurrence_id)
            || generated_part.is_some_and(|part| part.owner == occurrence_id);
    }
    if let Some(group_id) = active_group_id {
        if let Some(element_id) = element_id {
            return *element_id == group_id || active_group_members.contains(element_id);
        }
        return generated_part.is_some_and(|part| active_group_members.contains(&part.owner));
    }

    false
}

fn collect_members_recursive(
    group_query: &Query<(&ElementId, &GroupMembers)>,
    group_id: ElementId,
) -> Vec<ElementId> {
    let mut result = Vec::new();
    let mut stack = vec![group_id];
    while let Some(id) = stack.pop() {
        for (eid, members) in group_query.iter() {
            if *eid == id {
                for member_id in &members.member_ids {
                    result.push(*member_id);
                    stack.push(*member_id);
                }
            }
        }
    }
    result
}
