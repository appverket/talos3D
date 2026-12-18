//! Unified keyboard map: the single source of truth that turns command
//! descriptors into dispatchable keyboard shortcuts.
//!
//! Every command/tool shortcut is declared once, in its [`CommandDescriptor`]'s
//! `default_shortcut` field. That same string drives three things that used to
//! drift apart:
//!
//! * **Display** — tooltips, menus and the palette render `default_shortcut`.
//! * **Dispatch** — [`dispatch_command_shortcuts`] parses it and invokes the
//!   command. There are no longer per-plugin `KeyCode` handlers competing for
//!   the same key.
//! * **Conflict detection** — [`install_keymap`] parses every descriptor at
//!   startup and refuses to boot (debug) / logs an error (release) if two
//!   commands claim the same chord. A clash can no longer be introduced
//!   silently: add a duplicate and the app fails fast.
//!
//! Modal interaction keys (Esc/Enter/Delete/Tab/arrows) are intentionally *not*
//! commands — they are owned by the active modal system and are excluded from
//! both dispatch and conflict detection.

use std::collections::HashMap;

use bevy::prelude::*;
use serde_json::Value;

use crate::plugins::{
    command_registry::{
        queue_command_invocation_resource, CommandDescriptor, CommandRegistry,
        PendingCommandInvocations,
    },
    egui_chrome::{
        all_menu_command_ids, ungrouped_menu_command_ids, ChromeInputCapture, EguiWantsInput,
        MenuGroupRegistry,
    },
    face_edit::FaceEditContext,
    input_ownership::InputOwnership,
    toolbar::ToolbarRegistry,
    tools::ActiveTool,
    transform::TransformState,
};

/// A normalized keyboard chord: one primary key plus modifier flags.
/// `primary` is Cmd on macOS and Ctrl elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub key: KeyCode,
    pub primary: bool,
    pub shift: bool,
    pub alt: bool,
}

/// Where a shortcut is allowed to fire. Derived deterministically from the
/// descriptor (see [`context_for`]) so dispatch and conflict detection always
/// agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutContext {
    /// Fires whenever input is idle, regardless of the active tool
    /// (undo, save, group, zoom, ...).
    Global,
    /// Activates a tool; fires whenever input is idle, in any tool.
    Tool,
    /// Transform shortcuts (move/rotate/scale): only while the Select tool is
    /// active and no transform is already running.
    Select,
    /// Handled by an owning modal system (Esc/Enter/Delete/...). Never
    /// dispatched here, and excluded from conflict detection.
    Modal,
}

/// Keys that belong to modal interaction grammar rather than the command
/// system. Listing one of these in a `default_shortcut` is purely
/// documentation; the owning system handles the actual press.
const MODAL_KEYS: &[KeyCode] = &[
    KeyCode::Escape,
    KeyCode::Enter,
    KeyCode::NumpadEnter,
    KeyCode::Delete,
    KeyCode::Backspace,
    KeyCode::NumpadBackspace,
    KeyCode::Tab,
    KeyCode::ArrowUp,
    KeyCode::ArrowDown,
    KeyCode::ArrowLeft,
    KeyCode::ArrowRight,
];

#[derive(Clone)]
struct Binding {
    chord: KeyChord,
    context: ShortcutContext,
    command_id: String,
}

/// Resolved keyboard map built from the [`CommandRegistry`] at startup.
#[derive(Resource, Default)]
pub struct Keymap {
    bindings: Vec<Binding>,
}

/// A detected clash between two commands claiming the same dispatchable chord.
#[derive(Debug, Clone)]
pub struct ShortcutConflict {
    pub chord: KeyChord,
    pub first: String,
    pub second: String,
}

impl std::fmt::Display for ShortcutConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "`{}` and `{}` both bind {:?}",
            self.first, self.second, self.chord
        )
    }
}

/// Register the keymap systems on the app. Called from `CommandRegistryPlugin`
/// after all commands are registered.
pub fn register(app: &mut App) {
    app.init_resource::<Keymap>()
        .add_systems(Startup, install_keymap);
}

fn letter_key(c: char) -> Option<KeyCode> {
    Some(match c.to_ascii_uppercase() {
        'A' => KeyCode::KeyA,
        'B' => KeyCode::KeyB,
        'C' => KeyCode::KeyC,
        'D' => KeyCode::KeyD,
        'E' => KeyCode::KeyE,
        'F' => KeyCode::KeyF,
        'G' => KeyCode::KeyG,
        'H' => KeyCode::KeyH,
        'I' => KeyCode::KeyI,
        'J' => KeyCode::KeyJ,
        'K' => KeyCode::KeyK,
        'L' => KeyCode::KeyL,
        'M' => KeyCode::KeyM,
        'N' => KeyCode::KeyN,
        'O' => KeyCode::KeyO,
        'P' => KeyCode::KeyP,
        'Q' => KeyCode::KeyQ,
        'R' => KeyCode::KeyR,
        'S' => KeyCode::KeyS,
        'T' => KeyCode::KeyT,
        'U' => KeyCode::KeyU,
        'V' => KeyCode::KeyV,
        'W' => KeyCode::KeyW,
        'X' => KeyCode::KeyX,
        'Y' => KeyCode::KeyY,
        'Z' => KeyCode::KeyZ,
        _ => return None,
    })
}

fn is_letter_key(key: KeyCode) -> bool {
    matches!(
        key,
        KeyCode::KeyA
            | KeyCode::KeyB
            | KeyCode::KeyC
            | KeyCode::KeyD
            | KeyCode::KeyE
            | KeyCode::KeyF
            | KeyCode::KeyG
            | KeyCode::KeyH
            | KeyCode::KeyI
            | KeyCode::KeyJ
            | KeyCode::KeyK
            | KeyCode::KeyL
            | KeyCode::KeyM
            | KeyCode::KeyN
            | KeyCode::KeyO
            | KeyCode::KeyP
            | KeyCode::KeyQ
            | KeyCode::KeyR
            | KeyCode::KeyS
            | KeyCode::KeyT
            | KeyCode::KeyU
            | KeyCode::KeyV
            | KeyCode::KeyW
            | KeyCode::KeyX
            | KeyCode::KeyY
            | KeyCode::KeyZ
    )
}

fn parse_key(token: &str) -> Option<KeyCode> {
    let token = token.trim();
    if token.chars().count() == 1 {
        return letter_key(token.chars().next().unwrap());
    }
    Some(match token {
        "Esc" | "Escape" => KeyCode::Escape,
        "Enter" | "Return" => KeyCode::Enter,
        "Tab" => KeyCode::Tab,
        "Delete" | "Del" => KeyCode::Delete,
        "Backspace" => KeyCode::Backspace,
        "Home" => KeyCode::Home,
        "End" => KeyCode::End,
        "Space" => KeyCode::Space,
        _ => return None,
    })
}

fn parse_chord(spec: &str) -> Option<KeyChord> {
    let mut primary = false;
    let mut shift = false;
    let mut alt = false;
    let mut key = None;
    for part in spec.split('+') {
        match part.trim() {
            "Ctrl/Cmd" | "Cmd" | "Ctrl" | "Super" | "Control" | "Command" => primary = true,
            "Shift" => shift = true,
            "Alt" | "Option" => alt = true,
            other => key = parse_key(other),
        }
    }
    Some(KeyChord {
        key: key?,
        primary,
        shift,
        alt,
    })
}

/// Parse a `default_shortcut` string into its chords. Multiple alternative
/// chords are comma-separated (e.g. `"Esc, Ctrl/Cmd+D"`).
pub fn parse_shortcut(spec: &str) -> Vec<KeyChord> {
    spec.split(',').filter_map(parse_chord).collect()
}

/// Deterministically classify a chord's [`ShortcutContext`] from its
/// descriptor. Shared by dispatch and conflict detection so they never
/// disagree.
fn context_for(descriptor: &CommandDescriptor, chord: &KeyChord) -> ShortcutContext {
    if MODAL_KEYS.contains(&chord.key) {
        return ShortcutContext::Modal;
    }
    let has_modifier = chord.primary || chord.shift || chord.alt;
    if has_modifier {
        ShortcutContext::Global
    } else if descriptor.activates_tool.is_some() {
        ShortcutContext::Tool
    } else if is_letter_key(chord.key) {
        ShortcutContext::Select
    } else {
        ShortcutContext::Global
    }
}

fn descriptor_bindings(descriptor: &CommandDescriptor) -> Vec<Binding> {
    let Some(spec) = descriptor.default_shortcut.as_deref() else {
        return Vec::new();
    };
    parse_shortcut(spec)
        .into_iter()
        .map(|chord| Binding {
            chord,
            context: context_for(descriptor, &chord),
            command_id: descriptor.id.clone(),
        })
        .collect()
}

fn collect_bindings(registry: &CommandRegistry) -> Vec<Binding> {
    registry.commands().flat_map(descriptor_bindings).collect()
}

/// Two dispatchable bindings conflict when they share a chord. The Select tool
/// in its idle state makes Global, Tool and Select contexts all live at once,
/// so any shared chord between distinct commands is a real ambiguity. Modal
/// bindings are excluded (they are not dispatched here).
fn detect_conflicts(bindings: &[Binding]) -> Vec<ShortcutConflict> {
    let mut seen: HashMap<KeyChord, &str> = HashMap::new();
    let mut conflicts = Vec::new();
    for binding in bindings
        .iter()
        .filter(|binding| binding.context != ShortcutContext::Modal)
    {
        match seen.get(&binding.chord) {
            Some(first) if *first != binding.command_id => conflicts.push(ShortcutConflict {
                chord: binding.chord,
                first: (*first).to_string(),
                second: binding.command_id.clone(),
            }),
            Some(_) => {}
            None => {
                seen.insert(binding.chord, &binding.command_id);
            }
        }
    }
    conflicts
}

/// Integrity problems that are meaningful in ANY world: duplicate command IDs
/// and conflicting shortcuts. These are computed only from registered commands,
/// so a partially-assembled world (e.g. a unit test) never yields false
/// positives. Pure, so it is unit-testable.
pub(crate) fn intrinsic_problems(registry: &CommandRegistry) -> Vec<String> {
    let mut problems = Vec::new();
    for id in registry.duplicate_ids() {
        problems.push(format!("command id `{id}` is registered more than once"));
    }
    let bindings = collect_bindings(registry);
    for conflict in detect_conflicts(&bindings) {
        problems.push(format!("shortcut conflict: {conflict}"));
    }
    problems.extend(unsatisfiable_menu_problems(registry));
    problems.extend(stateless_toggle_menu_problems(registry));
    problems
}

/// Menu toggles that cannot show whether they are on.
///
/// A row that turns a mode, overlay or panel on and off must carry a check
/// mark while it is on, as every other toggle in the menus does; without it
/// the user cannot tell that the row is a toggle, or which way it is set.
/// Commands named `*.toggle*` are toggles by convention, and must be
/// registered with `register_toggle_command`. (`*.show_*` names are not:
/// "Show Command Palette" opens something rather than switching a state.)
pub(crate) fn stateless_toggle_menu_problems(registry: &CommandRegistry) -> Vec<String> {
    registry
        .commands()
        .filter(|descriptor| descriptor.show_in_menu)
        .filter(|descriptor| {
            descriptor
                .id
                .rsplit('.')
                .next()
                .is_some_and(|action| action.starts_with("toggle"))
        })
        .filter(|descriptor| !registry.shows_menu_state(&descriptor.id))
        .map(|descriptor| {
            format!(
                "menu toggle `{}` cannot show whether it is on; register it with \
                 register_toggle_command",
                descriptor.id
            )
        })
        .collect()
}

/// Menu items that cannot possibly succeed.
///
/// A menu click invokes its command with `{}` — there is nowhere for a menu row
/// to collect arguments. So a command with required parameters is dead on click
/// unless it activates a tool (the tool gathers the arguments interactively)
/// instead of running immediately. Six such rows shipped: the whole terrain
/// planting family plus `core.set_pivot` and `terrain.cut_fill_analysis`, each
/// of which could only ever return "Missing required parameter".
///
/// These commands are still valuable over MCP, where a caller supplies the
/// arguments; the defect is showing them in a menu. `show_in_menu: false` is the
/// fix, not deleting the command.
pub(crate) fn unsatisfiable_menu_problems(registry: &CommandRegistry) -> Vec<String> {
    registry
        .commands()
        .filter(|descriptor| descriptor.show_in_menu && descriptor.activates_tool.is_none())
        .filter_map(|descriptor| {
            let required = descriptor
                .parameters
                .as_ref()?
                .get("required")?
                .as_array()
                .filter(|required| !required.is_empty())?;
            let names: Vec<String> = required
                .iter()
                .filter_map(|name| name.as_str().map(str::to_string))
                .collect();
            Some(format!(
                "command `{}` is shown in a menu but requires parameters [{}] a menu click \
                 cannot supply; set show_in_menu: false or give it a tool",
                descriptor.id,
                names.join(", ")
            ))
        })
        .collect()
}

/// Reference-integrity problems: toolbar/menu items that point at a command id
/// that is not registered. Only valid against a fully-assembled registry, so the
/// caller gates this on the app being complete.
pub(crate) fn reference_problems(
    registry: &CommandRegistry,
    toolbars: &ToolbarRegistry,
    menu_command_ids: &[&str],
) -> Vec<String> {
    let mut problems = Vec::new();
    for toolbar in toolbars.toolbars() {
        for section in &toolbar.sections {
            for command_id in &section.command_ids {
                if registry.get(command_id).is_none() {
                    problems.push(format!(
                        "toolbar `{}` references unknown command `{command_id}`",
                        toolbar.id
                    ));
                }
            }
        }
    }
    for command_id in menu_command_ids {
        if registry.get(command_id).is_none() {
            problems.push(format!("menu references unknown command `{command_id}`"));
        }
    }
    problems
}

fn install_keymap(world: &mut World) {
    // Uniqueness of command IDs and shortcuts is the hard guarantee: fail fast in
    // debug so a clash can never ship, log loudly in release.
    let intrinsic = intrinsic_problems(world.resource::<CommandRegistry>());
    if !intrinsic.is_empty() {
        let report = intrinsic.join("; ");
        if cfg!(debug_assertions) {
            panic!("Command/shortcut uniqueness violated: {report}");
        } else {
            error!("Command/shortcut uniqueness violated: {report}");
        }
    }

    // Reference integrity (toolbar/menu items point at real commands) needs the
    // full plugin set; ToolbarRegistry presence signals the app is assembled (it
    // is absent in unit-test worlds that mount only the command registry). This
    // is reported loudly but is non-fatal, so an unusual plugin combination can
    // never brick startup.
    if world.get_resource::<ToolbarRegistry>().is_some() {
        let menu_command_ids = all_menu_command_ids();
        let registry = world.resource::<CommandRegistry>();
        let toolbars = world.resource::<ToolbarRegistry>();
        let references = reference_problems(registry, toolbars, &menu_command_ids);
        if !references.is_empty() {
            error!(
                "Toolbar/menu reference integrity: {}",
                references.join("; ")
            );
        }
    }

    if let Some(menu_groups) = world.get_resource::<MenuGroupRegistry>() {
        let ungrouped =
            ungrouped_menu_command_ids(world.resource::<CommandRegistry>(), menu_groups);
        if !ungrouped.is_empty() {
            error!(
                "Menu commands without a named group (shown under \"More\"): {}",
                ungrouped.join(", ")
            );
        }
    }

    let bindings = collect_bindings(world.resource::<CommandRegistry>());
    world.insert_resource(Keymap { bindings });
}

fn primary_pressed(keys: &ButtonInput<KeyCode>) -> bool {
    if cfg!(target_os = "macos") {
        keys.pressed(KeyCode::SuperLeft) || keys.pressed(KeyCode::SuperRight)
    } else {
        keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight)
    }
}

/// Recover modifier state at each press, rather than at the end of the frame.
/// A native Cmd+Z press and both releases can all arrive between two renders.
fn pressed_chords(
    keys: &ButtonInput<KeyCode>,
    events: &[bevy::input::keyboard::KeyboardInput],
) -> Vec<KeyChord> {
    use bevy::input::ButtonState;
    let chord = |state: &ButtonInput<KeyCode>, key| KeyChord {
        key,
        primary: primary_pressed(state),
        shift: state.pressed(KeyCode::ShiftLeft) || state.pressed(KeyCode::ShiftRight),
        alt: state.pressed(KeyCode::AltLeft) || state.pressed(KeyCode::AltRight),
    };
    if events.is_empty() {
        return keys
            .get_just_pressed()
            .map(|key| chord(keys, *key))
            .collect();
    }
    let mut state = keys.clone();
    for event in events.iter().rev().filter(|e| !e.repeat) {
        match event.state {
            ButtonState::Pressed => state.release(event.key_code),
            ButtonState::Released => state.press(event.key_code),
        }
    }
    let mut result = Vec::new();
    for event in events {
        match event.state {
            ButtonState::Pressed => {
                state.press(event.key_code);
                if !event.repeat {
                    result.push(chord(&state, event.key_code));
                }
            }
            ButtonState::Released => state.release(event.key_code),
        }
    }
    result
}

/// The single dispatch path for command/tool keyboard shortcuts. Reads the
/// resolved [`Keymap`], matches the pressed chord against the current context,
/// and queues the command for execution.
#[allow(clippy::too_many_arguments)]
pub fn dispatch_command_shortcuts(
    keys: Option<Res<ButtonInput<KeyCode>>>,
    keymap: Res<Keymap>,
    events: Option<Res<Messages<bevy::input::keyboard::KeyboardInput>>>,
    mut event_cursor: Local<
        bevy::ecs::message::MessageCursor<bevy::input::keyboard::KeyboardInput>,
    >,
    chrome_capture: Option<Res<ChromeInputCapture>>,
    egui_wants_input: Option<Res<EguiWantsInput>>,
    ownership: Option<Res<InputOwnership>>,
    active_tool: Option<Res<State<ActiveTool>>>,
    transform_state: Option<Res<TransformState>>,
    face_edit_context: Option<Res<FaceEditContext>>,
    mut pending: ResMut<PendingCommandInvocations>,
) {
    // Drain even while a modal or text field owns input: shortcuts must never
    // replay when that owner releases the keyboard.
    let events = events
        .map(|events| event_cursor.read(&events).cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    let Some(keys) = keys else {
        return;
    };
    let chords = pressed_chords(&keys, &events);
    if chrome_capture
        .map(|capture| capture.wants_any_keyboard_input())
        .unwrap_or(false)
        || egui_wants_input
            .map(|e| e.wants_any_keyboard_input())
            .unwrap_or(false)
    {
        return;
    }
    let ownership = ownership.map(|o| o.clone()).unwrap_or_default();
    if !ownership.keyboard_is_free() {
        return;
    }

    let in_select = active_tool
        .map(|tool| *tool.get() == ActiveTool::Select)
        .unwrap_or(true);
    let transform_idle = transform_state.map(|state| state.is_idle()).unwrap_or(true);
    let face_editing = face_edit_context
        .map(|context| context.is_active())
        .unwrap_or(false);

    for binding in &keymap.bindings {
        let chord = binding.chord;
        if !chords.contains(&chord) {
            continue;
        }
        if face_editing
            && matches!(
                chord.key,
                KeyCode::KeyL | KeyCode::KeyC | KeyCode::KeyP | KeyCode::KeyG
            )
            && !chord.primary
            && !chord.alt
            && !chord.shift
        {
            continue;
        }
        let allowed = match binding.context {
            ShortcutContext::Global | ShortcutContext::Tool => true,
            // Move is also the way out of a drawing tool with a selection.
            // Otherwise M silently does nothing and later clicks keep drawing.
            // A transform follows the pointer, so it starts only with the
            // pointer in the viewport.
            ShortcutContext::Select => {
                ownership.is_idle()
                    && (in_select || binding.command_id == "modeling.move")
                    && transform_idle
                    && !face_editing
            }
            ShortcutContext::Modal => false,
        };
        if allowed {
            queue_command_invocation_resource(
                &mut pending,
                binding.command_id.clone(),
                Value::Null,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor(id: &str, shortcut: &str, activates_tool: Option<&str>) -> CommandDescriptor {
        use crate::plugins::command_registry::CommandCategory;
        CommandDescriptor {
            id: id.to_string(),
            label: id.to_string(),
            description: String::new(),
            category: CommandCategory::Edit,
            parameters: None,
            version: 1,
            default_shortcut: Some(shortcut.to_string()),
            icon: None,
            hint: None,
            requires_selection: false,
            show_in_menu: true,
            activates_tool: activates_tool.map(str::to_string),
            capability_id: None,
        }
    }

    #[test]
    fn move_can_leave_guide_creation_but_never_steals_a_modal_gesture() {
        let mut app = App::new();
        app.insert_resource(State::new(ActiveTool::PlaceGuideLine))
            .insert_resource(Keymap {
                bindings: descriptor_bindings(&descriptor("modeling.move", "M", None)),
            })
            .init_resource::<InputOwnership>()
            .init_resource::<PendingCommandInvocations>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_systems(Update, dispatch_command_shortcuts);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyM);
        app.update();
        assert!(!app
            .world()
            .resource::<PendingCommandInvocations>()
            .is_empty());
        app.world_mut()
            .insert_resource(PendingCommandInvocations::default());
        app.world_mut().insert_resource(InputOwnership::Modal(
            crate::plugins::input_ownership::ModalKind::Transform,
        ));
        app.update();
        assert!(app
            .world()
            .resource::<PendingCommandInvocations>()
            .is_empty());
    }

    /// With the pointer resting on a panel or the toolbar, the keyboard still
    /// works: global shortcuts fire, but a transform, which follows the
    /// pointer, waits for the viewport. A focused text field takes everything.
    #[test]
    fn shortcuts_do_not_depend_on_where_the_pointer_rests() {
        let mut app = App::new();
        let bindings = [
            descriptor("core.undo", "Cmd+Z", None),
            descriptor("modeling.rotate", "R", None),
        ]
        .iter()
        .flat_map(descriptor_bindings)
        .collect();
        app.insert_resource(State::new(ActiveTool::Select))
            .insert_resource(Keymap {
                bindings,
                ..Default::default()
            })
            .insert_resource(InputOwnership::PointerOverUi)
            .init_resource::<PendingCommandInvocations>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_systems(Update, dispatch_command_shortcuts);
        let primary = if cfg!(target_os = "macos") {
            KeyCode::SuperLeft
        } else {
            KeyCode::ControlLeft
        };
        let queued = |app: &mut App, keys: &[KeyCode]| {
            app.world_mut()
                .insert_resource(PendingCommandInvocations::default());
            let mut input = ButtonInput::<KeyCode>::default();
            for key in keys {
                input.press(*key);
            }
            app.world_mut().insert_resource(input);
            app.update();
            !app.world()
                .resource::<PendingCommandInvocations>()
                .is_empty()
        };
        assert!(queued(&mut app, &[primary, KeyCode::KeyZ]), "undo fires");
        assert!(!queued(&mut app, &[KeyCode::KeyR]), "rotate waits");
        app.world_mut().insert_resource(InputOwnership::UiCapture);
        assert!(
            !queued(&mut app, &[primary, KeyCode::KeyZ]),
            "text field owns keys"
        );
        app.world_mut().insert_resource(InputOwnership::Idle);
        assert!(queued(&mut app, &[KeyCode::KeyR]), "rotate in the viewport");
    }

    #[test]
    fn face_editing_owns_shape_and_push_pull_shortcuts() {
        let mut app = App::new();
        let bindings = [
            descriptor("guide", "G", Some("GuideLine")),
            descriptor("circle", "C", Some("Circle")),
        ]
        .iter()
        .flat_map(descriptor_bindings)
        .collect();
        app.insert_resource(Keymap {
            bindings,
            ..Default::default()
        });
        app.init_resource::<PendingCommandInvocations>();
        app.init_resource::<ButtonInput<KeyCode>>();
        let mut context = FaceEditContext::default();
        context.entity = Some(Entity::PLACEHOLDER);
        app.insert_resource(context);
        app.add_systems(Update, dispatch_command_shortcuts);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyG);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyC);
        app.update();
        assert!(app
            .world()
            .resource::<PendingCommandInvocations>()
            .is_empty());
    }

    #[test]
    fn native_shortcut_keeps_modifiers_when_the_whole_chord_arrives_in_one_frame() {
        use bevy::input::{
            keyboard::{Key, KeyboardInput},
            ButtonState,
        };
        let primary = if cfg!(target_os = "macos") {
            KeyCode::SuperLeft
        } else {
            KeyCode::ControlLeft
        };
        let event = |key_code, state| KeyboardInput {
            key_code,
            state,
            logical_key: Key::Unidentified(bevy::input::keyboard::NativeKey::Unidentified),
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        };
        let events = [
            event(primary, ButtonState::Pressed),
            event(KeyCode::KeyZ, ButtonState::Pressed),
            event(KeyCode::KeyZ, ButtonState::Released),
            event(primary, ButtonState::Released),
        ];
        let result = pressed_chords(&ButtonInput::default(), &events);
        assert!(result.contains(&KeyChord {
            key: KeyCode::KeyZ,
            primary: true,
            shift: false,
            alt: false
        }));
        assert!(!result.contains(&KeyChord {
            key: KeyCode::KeyZ,
            primary: false,
            shift: false,
            alt: false
        }));
        let mut app = App::new();
        app.init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<PendingCommandInvocations>()
            .add_message::<KeyboardInput>()
            .insert_resource(Keymap {
                bindings: descriptor_bindings(&descriptor("core.undo", "Ctrl/Cmd+Z", None)),
            })
            .add_systems(Update, dispatch_command_shortcuts);
        for event in events {
            app.world_mut().write_message(event);
        }
        app.update();
        assert!(!app
            .world()
            .resource::<PendingCommandInvocations>()
            .is_empty());
        app.world_mut()
            .insert_resource(PendingCommandInvocations::default());
        app.update();
        assert!(
            app.world()
                .resource::<PendingCommandInvocations>()
                .is_empty(),
            "no replay next frame"
        );
    }

    #[test]
    fn parses_modifier_chords() {
        assert_eq!(
            parse_shortcut("Ctrl/Cmd+Shift+Z"),
            vec![KeyChord {
                key: KeyCode::KeyZ,
                primary: true,
                shift: true,
                alt: false,
            }]
        );
        assert_eq!(
            parse_shortcut("Esc, Ctrl/Cmd+D"),
            vec![
                KeyChord {
                    key: KeyCode::Escape,
                    primary: false,
                    shift: false,
                    alt: false,
                },
                KeyChord {
                    key: KeyCode::KeyD,
                    primary: true,
                    shift: false,
                    alt: false,
                },
            ]
        );
    }

    #[test]
    fn classifies_contexts() {
        let tool = descriptor("guide", "G", Some("PlaceGuideLine"));
        let mv = descriptor("move", "M", None);
        let global = descriptor("undo", "Ctrl/Cmd+Z", None);
        let modal = descriptor("delete", "Delete", None);
        let zoom = descriptor("zoom", "Home", None);

        assert_eq!(descriptor_bindings(&tool)[0].context, ShortcutContext::Tool);
        assert_eq!(descriptor_bindings(&mv)[0].context, ShortcutContext::Select);
        assert_eq!(
            descriptor_bindings(&global)[0].context,
            ShortcutContext::Global
        );
        assert_eq!(
            descriptor_bindings(&modal)[0].context,
            ShortcutContext::Modal
        );
        assert_eq!(
            descriptor_bindings(&zoom)[0].context,
            ShortcutContext::Global
        );
    }

    #[test]
    fn move_on_g_clashes_with_guide_on_g() {
        let bindings: Vec<Binding> = [
            descriptor("modeling.move", "G", None),
            descriptor("guide_lines.place", "G", Some("PlaceGuideLine")),
        ]
        .iter()
        .flat_map(descriptor_bindings)
        .collect();
        assert_eq!(detect_conflicts(&bindings).len(), 1);
    }

    #[test]
    fn move_on_m_has_no_clash_with_guide_on_g() {
        let bindings: Vec<Binding> = [
            descriptor("modeling.move", "M", None),
            descriptor("guide_lines.place", "G", Some("PlaceGuideLine")),
        ]
        .iter()
        .flat_map(descriptor_bindings)
        .collect();
        assert!(detect_conflicts(&bindings).is_empty());
    }

    #[test]
    fn reference_problems_flag_unknown_command_ids() {
        use crate::plugins::toolbar::{
            ToolbarDescriptor, ToolbarDock, ToolbarRegistry, ToolbarSection,
        };
        let registry = CommandRegistry::default(); // empty: nothing is registered
        let mut toolbars = ToolbarRegistry::default();
        toolbars.register(ToolbarDescriptor {
            id: "core".to_string(),
            label: "Core".to_string(),
            default_dock: ToolbarDock::Top,
            default_visible: true,
            sections: vec![ToolbarSection {
                label: "X".to_string(),
                command_ids: vec!["core.undo".to_string()],
            }],
        });

        let problems = reference_problems(&registry, &toolbars, &["modeling.move"]);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("core.undo")));
        assert!(problems.iter().any(|p| p.contains("modeling.move")));
    }

    /// A menu row cannot carry arguments, so a command that requires them and
    /// does not activate a tool can only ever fail when clicked.
    #[test]
    fn menu_commands_requiring_parameters_are_reported() {
        use crate::plugins::command_registry::{
            CommandCategory, CommandDescriptor, CommandRegistryAppExt, CommandResult,
        };
        use serde_json::Value;

        fn noop(_: &mut World, _: &Value) -> Result<CommandResult, String> {
            Ok(CommandResult::empty())
        }
        fn descriptor(
            id: &str,
            show_in_menu: bool,
            activates_tool: Option<&str>,
        ) -> CommandDescriptor {
            CommandDescriptor {
                id: id.to_string(),
                label: id.to_string(),
                description: String::new(),
                category: CommandCategory::Edit,
                parameters: Some(serde_json::json!({
                    "type": "object",
                    "required": ["target_id"],
                    "properties": {"target_id": {"type": "integer"}}
                })),
                default_shortcut: None,
                icon: None,
                hint: None,
                requires_selection: false,
                show_in_menu,
                version: 1,
                activates_tool: activates_tool.map(str::to_string),
                capability_id: None,
            }
        }

        let mut app = App::new();
        app.init_resource::<CommandRegistry>()
            .register_command(descriptor("test.dead_menu_row", true, None), noop)
            .register_command(descriptor("test.api_only", false, None), noop)
            .register_command(
                descriptor("test.tool_gathers_args", true, Some("SomeTool")),
                noop,
            );

        let problems = unsatisfiable_menu_problems(app.world().resource::<CommandRegistry>());

        assert_eq!(problems.len(), 1, "got: {problems:?}");
        assert!(problems[0].contains("test.dead_menu_row"));
        assert!(problems[0].contains("target_id"));
    }

    #[test]
    fn menu_toggles_must_show_their_state() {
        use crate::plugins::command_registry::{
            CommandCategory, CommandDescriptor, CommandRegistryAppExt, CommandResult,
        };
        fn noop(_: &mut World, _: &serde_json::Value) -> Result<CommandResult, String> {
            Ok(CommandResult::default())
        }
        fn descriptor(id: &str) -> CommandDescriptor {
            CommandDescriptor {
                id: id.to_string(),
                label: id.to_string(),
                description: String::new(),
                category: CommandCategory::View,
                parameters: None,
                default_shortcut: None,
                icon: None,
                hint: None,
                requires_selection: false,
                show_in_menu: true,
                version: 1,
                activates_tool: None,
                capability_id: None,
            }
        }

        let mut app = App::new();
        app.init_resource::<CommandRegistry>()
            .register_command(descriptor("test.toggle_plain"), noop)
            .register_command(descriptor("test.show_plain"), noop)
            .register_toggle_command(descriptor("test.toggle_probed"), noop, |_| true)
            .register_command(descriptor("test.action"), noop);

        let problems = stateless_toggle_menu_problems(app.world().resource::<CommandRegistry>());

        assert_eq!(problems.len(), 1, "got: {problems:?}");
        assert!(problems[0].contains("test.toggle_plain"));
    }

    #[test]
    fn menu_command_ids_are_unique() {
        let ids = all_menu_command_ids();
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(
            ids.len(),
            sorted.len(),
            "menu defines a duplicate command id"
        );
        assert!(!ids.is_empty());
    }

    #[test]
    fn modifier_distinguishes_chords() {
        // Plain D (tool), Cmd+D (deselect) and Cmd+Shift+D (definitions) must
        // not be treated as conflicts.
        let bindings: Vec<Binding> = [
            descriptor("dim", "D", Some("PlaceDimensionLine")),
            descriptor("deselect", "Ctrl/Cmd+D", None),
            descriptor("definitions", "Ctrl/Cmd+Shift+D", None),
        ]
        .iter()
        .flat_map(descriptor_bindings)
        .collect();
        assert!(detect_conflicts(&bindings).is_empty());
    }
}
