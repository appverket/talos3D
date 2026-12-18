use std::collections::HashMap;

use bevy::{ecs::world::EntityRef, prelude::*};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::capability_registry::CapabilityRegistry;
use crate::plugins::{
    camera::focus_orbit_camera_on_bounds,
    commands::DeleteEntitiesCommand,
    history::{History, PendingCommandQueue},
    identity::ElementId,
    lighting::scene_light_object_exposed,
    palette::PaletteState,
    persistence::{open_recent_project, recover_project_from_path},
    selection::Selected,
    tools::ActiveTool,
    transform::PivotPoint,
};

use crate::plugins::icons;

pub struct CommandRegistryPlugin;

impl Plugin for CommandRegistryPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CommandRegistry>()
            .init_resource::<IconRegistry>()
            .init_resource::<ViewportContextCommandRegistry>()
            .init_resource::<PendingCommandInvocations>()
            .init_resource::<CommandToggleStates>()
            .add_systems(Startup, setup_core_icons)
            .add_systems(
                Update,
                (
                    crate::plugins::keymap::dispatch_command_shortcuts,
                    execute_pending_commands,
                )
                    .chain()
                    .in_set(crate::plugins::input_ownership::InputPhase::ToolInput),
            )
            .add_systems(
                Update,
                refresh_command_toggle_states
                    .before(crate::plugins::egui_chrome::EguiChromeSystems),
            );
        app.add_plugins(crate::plugins::clipboard::ClipboardPlugin);
        app.add_plugins(crate::plugins::model_export::ModelExportPlugin);
        crate::plugins::keymap::register(app);
        register_core_commands(app);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CommandCategory {
    File,
    Create,
    Tools,
    Edit,
    View,
    Custom(String),
}

impl CommandCategory {
    pub fn label(&self) -> &str {
        match self {
            Self::File => "File",
            Self::Create => "Create",
            Self::Tools => "Tools",
            Self::Edit => "Edit",
            Self::View => "View",
            Self::Custom(label) => label.as_str(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandDescriptor {
    pub id: String,
    pub label: String,
    pub description: String,
    pub category: CommandCategory,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parameters: Option<Value>,
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_shortcut: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    pub requires_selection: bool,
    pub show_in_menu: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activates_tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capability_id: Option<String>,
}

fn default_version() -> u32 {
    1
}

/// Structured result from command execution, suitable for AI inspection and
/// programmatic callers.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CommandResult {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub created: Vec<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modified: Vec<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deleted: Vec<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<Value>,
}

impl CommandResult {
    pub fn empty() -> Self {
        Self::default()
    }
}

pub type CommandHandler = fn(&mut World, &Value) -> Result<CommandResult, String>;

/// Reports whether a toggle-like command is currently *on*.
///
/// A command that flips a mode — a panel, a display overlay, the projection —
/// has a state the user needs to see. Without this the only way to learn whether
/// wireframe is on is to toggle it and watch the viewport. The probe lives with
/// the command's own plugin, which is the only place that knows where that state
/// is kept, and menus read it generically rather than special-casing ids.
pub type CommandStateProbe = fn(&World) -> bool;

/// One selectable value of a [`CommandChoiceSpec`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandChoice {
    /// Value sent as the command parameter.
    pub value: String,
    /// Label shown in menus.
    pub label: String,
}

impl CommandChoice {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
        }
    }
}

/// Reports which choice of a [`CommandChoiceSpec`] is currently active.
pub type CommandChoiceProbe = fn(&World) -> Option<String>;

/// Declares that one string parameter of a command selects exactly one value
/// out of a closed set.
///
/// Menus render such a command as a submenu with one radio-style row per
/// choice, each invoking the same command with `{parameter: value}` and the
/// active one checked. Invoking the command without arguments keeps whatever
/// behaviour the handler defines (for example cycling), so keyboard and agent
/// callers are unaffected.
#[derive(Debug, Clone)]
pub struct CommandChoiceSpec {
    pub parameter: String,
    pub choices: Vec<CommandChoice>,
    pub current: CommandChoiceProbe,
}

/// Menu model of a choice command: what to list and what is checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandChoiceMenu {
    pub parameter: String,
    pub choices: Vec<CommandChoice>,
    pub current: Option<String>,
}

impl CommandChoiceMenu {
    /// Whether `choice` is the active one.
    pub fn is_checked(&self, choice: &CommandChoice) -> bool {
        self.current.as_deref() == Some(choice.value.as_str())
    }

    /// Command parameters that select `choice`.
    pub fn parameters_for(&self, choice: &CommandChoice) -> Value {
        serde_json::json!({ self.parameter.as_str(): choice.value })
    }

    /// `(label, checked)` rows in display order.
    pub fn rows(&self) -> Vec<(&str, bool)> {
        self.choices
            .iter()
            .map(|choice| (choice.label.as_str(), self.is_checked(choice)))
            .collect()
    }
}

#[derive(Clone)]
struct RegisteredCommand {
    preset: Option<Value>,
    descriptor: CommandDescriptor,
    handler: CommandHandler,
    state_probe: Option<CommandStateProbe>,
    choice_spec: Option<CommandChoiceSpec>,
}

/// Current on/off state of every command that declared a [`CommandStateProbe`],
/// refreshed once per frame so UI draw passes can show it without world access.
#[derive(Resource, Default, Debug, Clone)]
pub struct CommandToggleStates {
    states: HashMap<String, bool>,
    choice_menus: HashMap<String, CommandChoiceMenu>,
    /// Runtime menu labels that replace a descriptor's static label, such as
    /// "Undo Move circle" for `core.undo`.
    dynamic_labels: HashMap<String, String>,
}

impl CommandToggleStates {
    /// The label a menu shows for `descriptor`: its runtime label when one is
    /// published (undo/redo name the edit), otherwise the static one.
    pub fn label_for<'a>(&'a self, descriptor: &'a CommandDescriptor) -> &'a str {
        self.dynamic_labels
            .get(&descriptor.id)
            .map_or(descriptor.label.as_str(), String::as_str)
    }

    /// `Some(true)`/`Some(false)` for a toggle-like command, `None` for a plain
    /// action that has no on/off state to show.
    pub fn get(&self, command_id: &str) -> Option<bool> {
        self.states.get(command_id).copied()
    }

    /// Menu model for a command registered with a [`CommandChoiceSpec`].
    pub fn choice_menu(&self, command_id: &str) -> Option<&CommandChoiceMenu> {
        self.choice_menus.get(command_id)
    }
}

/// Refresh [`CommandToggleStates`] from every registered probe.
pub fn refresh_command_toggle_states(world: &mut World) {
    let probes: Vec<(String, CommandStateProbe)> = {
        let Some(registry) = world.get_resource::<CommandRegistry>() else {
            return;
        };
        registry
            .commands
            .iter()
            .filter_map(|command| {
                command
                    .state_probe
                    .map(|probe| (command.descriptor.id.clone(), probe))
            })
            .collect()
    };
    let states: HashMap<String, bool> = probes
        .into_iter()
        .map(|(id, probe)| {
            let state = probe(world);
            (id, state)
        })
        .collect();
    let choice_menus = choice_menus_from_registry(world);
    let dynamic_labels = history_command_labels(world);
    world.insert_resource(CommandToggleStates {
        states,
        choice_menus,
        dynamic_labels,
    });
}

/// "Undo <edit>" / "Redo <edit>" labels from the live history stacks, so the
/// Edit menu names what the next undo or redo will do.
fn history_command_labels(world: &World) -> HashMap<String, String> {
    let mut labels = HashMap::new();
    if let Some(history) = world.get_resource::<crate::plugins::history::History>() {
        if let Some(label) = history.next_undo_label() {
            labels.insert("core.undo".to_string(), format!("Undo {label}"));
        }
        if let Some(label) = history.next_redo_label() {
            labels.insert("core.redo".to_string(), format!("Redo {label}"));
        }
    }
    labels
}

/// Evaluate every registered choice probe against the current world.
fn choice_menus_from_registry(world: &World) -> HashMap<String, CommandChoiceMenu> {
    let Some(registry) = world.get_resource::<CommandRegistry>() else {
        return HashMap::new();
    };
    registry
        .commands
        .iter()
        .filter_map(|command| {
            let spec = command.choice_spec.as_ref()?;
            Some((
                command.descriptor.id.clone(),
                CommandChoiceMenu {
                    parameter: spec.parameter.clone(),
                    choices: spec.choices.clone(),
                    current: (spec.current)(world),
                },
            ))
        })
        .collect()
}

#[derive(Resource, Default)]
pub struct CommandRegistry {
    commands: Vec<RegisteredCommand>,
    index_by_id: HashMap<String, usize>,
    /// Command IDs that were registered more than once. The first registration
    /// wins; later ones are rejected and recorded here so startup validation can
    /// fail fast. Command IDs are required to be globally unique.
    duplicate_ids: Vec<String>,
}

/// Ordered command ids contributed to the viewport's right-click menu.
///
/// Core owns presentation and command dispatch; capability plugins own the
/// semantics of the contributed commands. Keeping this separate from
/// [`CommandDescriptor`] avoids turning a viewport-specific presentation hint
/// into part of the serialized command schema.
#[derive(Resource, Default, Debug, Clone)]
pub struct ViewportContextCommandRegistry {
    pub(crate) predicates: HashMap<String, fn(&mut World) -> bool>,
    command_ids: Vec<String>,
}

impl ViewportContextCommandRegistry {
    pub fn command_ids(&self) -> impl Iterator<Item = &str> {
        self.command_ids.iter().map(String::as_str)
    }

    fn register(&mut self, command_id: impl Into<String>) {
        let command_id = command_id.into();
        if !self.command_ids.iter().any(|id| id == &command_id) {
            self.command_ids.push(command_id);
        }
    }
}

impl CommandRegistry {
    pub fn commands(&self) -> impl Iterator<Item = &CommandDescriptor> {
        self.commands.iter().map(|command| &command.descriptor)
    }

    pub fn get(&self, id: &str) -> Option<&CommandDescriptor> {
        self.index_by_id
            .get(id)
            .and_then(|index| self.commands.get(*index))
            .map(|command| &command.descriptor)
    }

    /// IDs that were registered more than once (uniqueness violations).
    pub fn duplicate_ids(&self) -> &[String] {
        &self.duplicate_ids
    }

    fn register(
        &mut self,
        descriptor: CommandDescriptor,
        handler: CommandHandler,
        state_probe: Option<CommandStateProbe>,
    ) {
        if self.index_by_id.contains_key(&descriptor.id) {
            // Reject the duplicate (first registration is canonical) and record
            // it; validate_registry turns this into a hard failure.
            self.duplicate_ids.push(descriptor.id.clone());
            return;
        }
        let index = self.commands.len();
        self.index_by_id.insert(descriptor.id.clone(), index);
        self.commands.push(RegisteredCommand {
            preset: None,
            descriptor,
            handler,
            state_probe,
            choice_spec: None,
        });
    }

    /// Whether menus can show `id`'s current state: a check mark from a
    /// state probe, or the checked row of a choice submenu.
    pub fn shows_menu_state(&self, id: &str) -> bool {
        self.index_by_id
            .get(id)
            .and_then(|index| self.commands.get(*index))
            .is_some_and(|command| command.state_probe.is_some() || command.choice_spec.is_some())
    }

    pub fn handler_for(&self, id: &str) -> Option<CommandHandler> {
        self.index_by_id
            .get(id)
            .and_then(|index| self.commands.get(*index))
            .map(|command| command.handler)
    }

    /// Export all registered command descriptors as a JSON value.
    /// Used by MCP tool discovery and the command schema API.
    pub fn export_schema(&self) -> Value {
        let descriptors: Vec<&CommandDescriptor> = self.commands().collect();
        serde_json::to_value(descriptors).unwrap_or_default()
    }
}

#[derive(Resource, Default, Clone)]
pub struct IconRegistry {
    icons: HashMap<String, Handle<Image>>,
}

impl IconRegistry {
    pub fn register(&mut self, id: impl Into<String>, handle: Handle<Image>) {
        self.icons.insert(id.into(), handle);
    }

    pub fn get(&self, id: &str) -> Option<Handle<Image>> {
        self.icons.get(id).cloned()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingCommandInvocation {
    pub id: String,
    pub parameters: Value,
}

/// Serialized form of a command invocation, suitable for replay, macro capture,
/// and AI tooling. Matches the canonical JSON shape defined in COMMAND_SYSTEM.md.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SerializedCommand {
    pub command: String,
    pub version: u32,
    pub parameters: Value,
}

impl SerializedCommand {
    pub fn from_invocation(
        invocation: &PendingCommandInvocation,
        registry: &CommandRegistry,
    ) -> Self {
        let version = registry.get(&invocation.id).map(|d| d.version).unwrap_or(1);
        Self {
            command: invocation.id.clone(),
            version,
            parameters: invocation.parameters.clone(),
        }
    }

    pub fn to_invocation(&self) -> PendingCommandInvocation {
        PendingCommandInvocation {
            id: self.command.clone(),
            parameters: self.parameters.clone(),
        }
    }
}

/// Serializable interaction event for direct interaction injection
/// (future: AI agent direct control layer).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "interaction")]
pub enum SerializedInteraction {
    #[serde(rename = "pointer_drag")]
    PointerDrag {
        button: String,
        start: [f64; 2],
        end: [f64; 2],
        #[serde(default)]
        modifiers: Vec<String>,
    },
    #[serde(rename = "keyboard_input")]
    KeyboardInput {
        key: String,
        #[serde(default)]
        modifiers: Vec<String>,
    },
}

#[derive(Resource, Default)]
pub struct PendingCommandInvocations {
    invocations: Vec<PendingCommandInvocation>,
}

#[cfg(test)]
impl PendingCommandInvocations {
    pub(crate) fn is_empty(&self) -> bool {
        self.invocations.is_empty()
    }
}

pub trait CommandRegistryAppExt {
    fn register_command(
        &mut self,
        descriptor: CommandDescriptor,
        handler: CommandHandler,
    ) -> &mut Self;

    /// Register a parameterless shortcut to a shared handler with fixed arguments.
    fn register_command_preset(
        &mut self,
        descriptor: CommandDescriptor,
        handler: CommandHandler,
        preset: Value,
    ) -> &mut Self;
    /// Keep a previous command id callable without a second palette or menu row.
    fn register_command_alias(&mut self, alias: &str, target: &str) -> &mut Self;

    /// Register a command that flips a mode, together with the probe that
    /// reports whether it is currently on, so menus can show a checkmark
    /// instead of leaving the user to toggle it and watch what happens.
    fn register_toggle_command(
        &mut self,
        descriptor: CommandDescriptor,
        handler: CommandHandler,
        state_probe: CommandStateProbe,
    ) -> &mut Self;

    /// Register a command whose `choice.parameter` picks one value out of a
    /// closed set. Menus show it as a radio-style submenu bound to the same
    /// command, with the active value checked.
    fn register_choice_command(
        &mut self,
        descriptor: CommandDescriptor,
        handler: CommandHandler,
        choice: CommandChoiceSpec,
    ) -> &mut Self;

    /// Evaluate this condition once when the user opens the viewport menu.
    fn register_viewport_context_command_if(
        &mut self,
        id: &str,
        applies: fn(&mut World) -> bool,
    ) -> &mut Self;

    /// Expose an already-registered command in the viewport context menu.
    fn register_viewport_context_command(&mut self, command_id: impl Into<String>) -> &mut Self;
}

impl CommandRegistryAppExt for App {
    fn register_command_preset(
        &mut self,
        descriptor: CommandDescriptor,
        handler: CommandHandler,
        preset: Value,
    ) -> &mut Self {
        let id = descriptor.id.clone();
        let mut registry = self.world_mut().get_resource_or_init::<CommandRegistry>();
        if registry.get(&id).is_none() {
            registry.register(descriptor, handler, None);
            registry.commands.last_mut().unwrap().preset = Some(preset);
        } else {
            registry.duplicate_ids.push(id);
        }
        self
    }

    fn register_viewport_context_command_if(
        &mut self,
        id: &str,
        applies: fn(&mut World) -> bool,
    ) -> &mut Self {
        self.register_viewport_context_command(id);
        self.world_mut()
            .resource_mut::<ViewportContextCommandRegistry>()
            .predicates
            .insert(id.to_owned(), applies);
        self
    }

    fn register_command_alias(&mut self, alias: &str, target: &str) -> &mut Self {
        let mut registry = self.world_mut().resource_mut::<CommandRegistry>();
        let index = registry.index_by_id[target];
        if registry.index_by_id.contains_key(alias) {
            registry.duplicate_ids.push(alias.to_owned());
        } else {
            registry.index_by_id.insert(alias.to_owned(), index);
        }
        self
    }

    fn register_command(
        &mut self,
        descriptor: CommandDescriptor,
        handler: CommandHandler,
    ) -> &mut Self {
        if !self.world().contains_resource::<CommandRegistry>() {
            self.init_resource::<CommandRegistry>();
        }
        self.world_mut()
            .resource_mut::<CommandRegistry>()
            .register(descriptor, handler, None);
        self
    }

    fn register_toggle_command(
        &mut self,
        descriptor: CommandDescriptor,
        handler: CommandHandler,
        state_probe: CommandStateProbe,
    ) -> &mut Self {
        if !self.world().contains_resource::<CommandRegistry>() {
            self.init_resource::<CommandRegistry>();
        }
        self.world_mut().resource_mut::<CommandRegistry>().register(
            descriptor,
            handler,
            Some(state_probe),
        );
        self
    }

    fn register_choice_command(
        &mut self,
        descriptor: CommandDescriptor,
        handler: CommandHandler,
        choice: CommandChoiceSpec,
    ) -> &mut Self {
        let id = descriptor.id.clone();
        // A rejected duplicate must not hand its choices to the first command.
        let is_new = self
            .world()
            .get_resource::<CommandRegistry>()
            .is_none_or(|registry| registry.get(&id).is_none());
        self.register_command(descriptor, handler);
        if is_new {
            let mut registry = self.world_mut().resource_mut::<CommandRegistry>();
            if let Some(index) = registry.index_by_id.get(&id).copied() {
                registry.commands[index].choice_spec = Some(choice);
            }
        }
        self
    }

    fn register_viewport_context_command(&mut self, command_id: impl Into<String>) -> &mut Self {
        if !self
            .world()
            .contains_resource::<ViewportContextCommandRegistry>()
        {
            self.init_resource::<ViewportContextCommandRegistry>();
        }
        self.world_mut()
            .resource_mut::<ViewportContextCommandRegistry>()
            .register(command_id);
        self
    }
}

/// Resolve contributed viewport-context commands in contribution order.
pub fn viewport_context_commands<'a>(
    commands: &'a CommandRegistry,
    context_commands: &'a ViewportContextCommandRegistry,
    selection_count: usize,
) -> Vec<&'a CommandDescriptor> {
    context_commands
        .command_ids()
        .filter_map(|id| commands.get(id))
        .filter(|descriptor| !descriptor.requires_selection || selection_count > 0)
        .collect()
}

pub fn queue_command_invocation(world: &mut World, id: impl Into<String>, parameters: Value) {
    queue_command_invocation_resource(
        &mut world.resource_mut::<PendingCommandInvocations>(),
        id,
        parameters,
    );
}

pub fn queue_command_invocation_resource(
    pending: &mut PendingCommandInvocations,
    id: impl Into<String>,
    parameters: Value,
) {
    pending.invocations.push(PendingCommandInvocation {
        id: id.into(),
        parameters,
    });
}

fn permitted_in_document(world: &World, descriptor: &CommandDescriptor) -> bool {
    !world.contains_resource::<super::document_state::ReadOnlyDocument>()
        || descriptor.category == CommandCategory::View
        || matches!(
            descriptor.id.as_str(),
            "core.open"
                | "core.open_recent"
                | "core.select_tool"
                | "core.select_all"
                | "core.deselect"
                | "core.show_command_palette"
                | "core.zoom_to_extents"
                | "core.zoom_to_selection"
                | "talos3d.private_projects"
        )
}

pub fn command_enabled(world: &World, descriptor: &CommandDescriptor) -> bool {
    permitted_in_document(world, descriptor)
        && (!descriptor.requires_selection || selection_count(world) > 0)
}

pub fn selection_count(world: &World) -> usize {
    let mut q = world.try_query::<EntityRef>().unwrap();
    q.iter(world)
        .filter(|entity_ref| entity_ref.contains::<Selected>())
        .count()
}

pub fn activate_tool_command(world: &mut World, tool: ActiveTool) -> Result<CommandResult, String> {
    world.resource_mut::<NextState<ActiveTool>>().set(tool);
    Ok(CommandResult::empty())
}

pub fn ordered_menu_categories(registry: &CommandRegistry) -> Vec<CommandCategory> {
    let mut categories = Vec::new();
    for descriptor in registry
        .commands()
        .filter(|descriptor| descriptor.show_in_menu)
    {
        if categories
            .iter()
            .all(|category| category != &descriptor.category)
        {
            categories.push(descriptor.category.clone());
        }
    }
    categories
}

pub fn register_core_commands(app: &mut App) {
    app.register_command(
        CommandDescriptor {
            id: "core.select_tool".to_string(),
            label: "Select Tool".to_string(),
            description: "Activate the select tool".to_string(),
            category: CommandCategory::Edit,
            parameters: None,
            default_shortcut: Some("Esc".to_string()),
            icon: Some("icon.select".to_string()),
            hint: Some("Activate the select tool".to_string()),
            requires_selection: false,
            show_in_menu: true,
            version: 1,
            activates_tool: Some("Select".to_string()),
            capability_id: None,
        },
        execute_select_tool,
    )
    .register_command(
        CommandDescriptor {
            id: "core.undo".to_string(),
            label: "Undo".to_string(),
            description: "Undo the last command".to_string(),
            category: CommandCategory::Edit,
            parameters: None,
            default_shortcut: Some("Ctrl/Cmd+Z".to_string()),
            icon: Some("icon.undo".to_string()),
            hint: Some("Undo the most recent change".to_string()),
            requires_selection: false,
            show_in_menu: true,
            version: 1,
            activates_tool: None,
            capability_id: None,
        },
        execute_undo,
    )
    .register_command(
        CommandDescriptor {
            id: "core.redo".to_string(),
            label: "Redo".to_string(),
            description: "Redo the last undone command".to_string(),
            category: CommandCategory::Edit,
            parameters: None,
            default_shortcut: Some("Ctrl/Cmd+Shift+Z".to_string()),
            icon: Some("icon.redo".to_string()),
            hint: Some("Redo the last undone command".to_string()),
            requires_selection: false,
            show_in_menu: true,
            version: 1,
            activates_tool: None,
            capability_id: None,
        },
        execute_redo,
    )
    .register_command(
        CommandDescriptor {
            id: "core.delete".to_string(),
            label: "Delete".to_string(),
            description: "Delete the selected entities".to_string(),
            category: CommandCategory::Edit,
            parameters: None,
            default_shortcut: Some("Delete".to_string()),
            icon: Some("icon.delete".to_string()),
            hint: Some("Delete the current selection".to_string()),
            requires_selection: true,
            show_in_menu: true,
            version: 1,
            activates_tool: None,
            capability_id: None,
        },
        execute_delete,
    )
    .register_command(
        CommandDescriptor {
            id: "core.select_all".to_string(),
            label: "Select All".to_string(),
            description: "Select all authored entities".to_string(),
            category: CommandCategory::Edit,
            parameters: None,
            default_shortcut: Some("Ctrl/Cmd+A".to_string()),
            icon: Some("icon.select_all".to_string()),
            hint: Some("Select all authored entities".to_string()),
            requires_selection: false,
            show_in_menu: true,
            version: 1,
            activates_tool: None,
            capability_id: None,
        },
        execute_select_all,
    )
    .register_command(
        CommandDescriptor {
            id: "core.deselect".to_string(),
            label: "Deselect".to_string(),
            description: "Clear the current selection".to_string(),
            category: CommandCategory::Edit,
            parameters: None,
            default_shortcut: Some("Esc, Ctrl/Cmd+Shift+A".to_string()),
            icon: Some("icon.deselect".to_string()),
            hint: Some("Clear the current selection".to_string()),
            requires_selection: true,
            show_in_menu: true,
            version: 1,
            activates_tool: None,
            capability_id: None,
        },
        execute_deselect,
    )
    .register_command(
        CommandDescriptor {
            id: "core.zoom_to_extents".to_string(),
            label: "Zoom To Extents".to_string(),
            description: "Frame the camera on all authored entities.".to_string(),
            category: CommandCategory::View,
            parameters: None,
            default_shortcut: Some("Home".to_string()),
            icon: Some("icon.zoom_extents".to_string()),
            hint: Some("Frame the camera on the full model extents".to_string()),
            requires_selection: false,
            show_in_menu: true,
            version: 1,
            activates_tool: None,
            capability_id: None,
        },
        execute_zoom_to_extents,
    )
    .register_command(
        CommandDescriptor {
            id: "core.zoom_to_selection".to_string(),
            label: "Zoom To Selection".to_string(),
            description: "Frame the camera on the current selection.".to_string(),
            category: CommandCategory::View,
            parameters: None,
            default_shortcut: Some("Shift+Home".to_string()),
            icon: Some("icon.zoom_selection".to_string()),
            hint: Some("Frame the camera on the current selection".to_string()),
            requires_selection: true,
            show_in_menu: true,
            version: 1,
            activates_tool: None,
            capability_id: None,
        },
        execute_zoom_to_selection,
    )
    .register_command(
        CommandDescriptor {
            id: "core.show_properties".to_string(),
            label: "Properties\u{2026}".to_string(),
            description: "Open the editable property sheet for an object (selecting it) or for the current selection.".to_string(),
            category: CommandCategory::View,
            parameters: Some(serde_json::json!({
                "type": "object",
                "properties": {"element_id": {"type": "integer", "minimum": 0}}
            })),
            default_shortcut: None,
            icon: None,
            hint: Some("Show and edit the properties of the selected object".to_string()),
            requires_selection: false,
            show_in_menu: true,
            version: 1,
            activates_tool: None,
            capability_id: None,
        },
        super::property_edit::execute_show_properties,
    )
    .register_command(
        CommandDescriptor {
            id: "core.show_command_palette".to_string(),
            label: "Show Command Palette".to_string(),
            description: "Open the command panel.".to_string(),
            category: CommandCategory::View,
            parameters: None,
            default_shortcut: Some(if cfg!(target_os = "macos") {
                "Cmd+K".to_string()
            } else {
                "Ctrl+K".to_string()
            }),
            icon: None,
            hint: Some("Search commands, tools, and categories".to_string()),
            requires_selection: false,
            show_in_menu: true,
            version: 1,
            activates_tool: None,
            capability_id: None,
        },
        execute_show_command_palette,
    )
    .register_command(
        CommandDescriptor {
            id: "core.set_pivot".to_string(),
            label: "Set Pivot".to_string(),
            description: "Set the active transform pivot to explicit X Y Z coordinates".to_string(),
            category: CommandCategory::Edit,
            parameters: Some(serde_json::json!({
                "type": "object",
                "required": ["x", "y", "z"],
                "properties": {
                    "x": {"type": "number"},
                    "y": {"type": "number"},
                    "z": {"type": "number"}
                }
            })),
            default_shortcut: None,
            icon: Some("icon.crosshair".to_string()),
            hint: Some("Type `Set Pivot x y z` in the palette to set a custom pivot".to_string()),
            requires_selection: true,
            show_in_menu: false,
            version: 1,
            activates_tool: None,
            capability_id: None,
        },
        execute_set_pivot,
    )
    .register_command(
        CommandDescriptor {
            id: "core.clear_pivot".to_string(),
            label: "Clear Pivot".to_string(),
            description: "Clear the active transform pivot and return to the selection centroid"
                .to_string(),
            category: CommandCategory::Edit,
            parameters: None,
            default_shortcut: None,
            icon: Some("icon.crosshair".to_string()),
            hint: Some("Clear the active transform pivot".to_string()),
            requires_selection: false,
            show_in_menu: true,
            version: 1,
            activates_tool: None,
            capability_id: None,
        },
        execute_clear_pivot,
    )
    .register_command(
        CommandDescriptor {
            id: "core.new".to_string(),
            label: "New".to_string(),
            description: "Create a new empty project".to_string(),
            category: CommandCategory::File,
            parameters: None,
            default_shortcut: Some("Ctrl/Cmd+N".to_string()),
            icon: Some("icon.new".to_string()),
            hint: Some("Create a new empty Talos3D project".to_string()),
            requires_selection: false,
            show_in_menu: true,
            version: 1,
            activates_tool: None,
            capability_id: None,
        },
        execute_new,
    )
    .register_command(
        CommandDescriptor {
            id: "core.open".to_string(),
            label: "Open...".to_string(),
            description: "Open a project file".to_string(),
            category: CommandCategory::File,
            parameters: None,
            default_shortcut: Some("Ctrl/Cmd+O".to_string()),
            icon: Some("icon.open".to_string()),
            hint: Some("Open a Talos3D project file".to_string()),
            requires_selection: false,
            show_in_menu: true,
            version: 1,
            activates_tool: None,
            capability_id: None,
        },
        execute_open,
    )
    .register_command(
        CommandDescriptor {
            id: "core.open_recent".to_string(),
            label: "Open Recent".to_string(),
            description: "Open a project from the persistent recent-file list".to_string(),
            category: CommandCategory::File,
            parameters: Some(serde_json::json!({
                "type": "object",
                "required": ["path"],
                "properties": {"path": {"type": "string"}}
            })),
            default_shortcut: None,
            icon: Some("icon.open".to_string()),
            hint: Some("Open a recently used Talos3D project".to_string()),
            requires_selection: false,
            show_in_menu: false,
            version: 1,
            activates_tool: None,
            capability_id: None,
        },
        execute_open_recent,
    )
    .register_command(
        CommandDescriptor {
            id: "core.recover_autosave".to_string(),
            label: "Recover Autosave".to_string(),
            description: "Restore a crash-recovery autosave as a dirty project".to_string(),
            category: CommandCategory::File,
            parameters: Some(serde_json::json!({
                "type": "object",
                "required": ["path"],
                "properties": {"path": {"type": "string"}}
            })),
            default_shortcut: None,
            icon: Some("icon.open".to_string()),
            hint: Some("Recover work from an autosaved project snapshot".to_string()),
            requires_selection: false,
            show_in_menu: false,
            version: 1,
            activates_tool: None,
            capability_id: None,
        },
        execute_recover_autosave,
    )
    .register_command(
        CommandDescriptor {
            id: "core.save".to_string(),
            label: "Save".to_string(),
            description: "Save the current project".to_string(),
            category: CommandCategory::File,
            parameters: None,
            default_shortcut: Some("Ctrl/Cmd+S".to_string()),
            icon: Some("icon.save".to_string()),
            hint: Some("Save the current Talos3D project".to_string()),
            requires_selection: false,
            show_in_menu: true,
            version: 1,
            activates_tool: None,
            capability_id: None,
        },
        execute_save,
    )
    .register_command(
        CommandDescriptor {
            id: "core.save_as".to_string(),
            label: "Save As...".to_string(),
            description: "Save the project to a new file".to_string(),
            category: CommandCategory::File,
            parameters: None,
            default_shortcut: Some("Ctrl/Cmd+Shift+S".to_string()),
            icon: Some("icon.save".to_string()),
            hint: Some("Save the Talos3D project to a new file".to_string()),
            requires_selection: false,
            show_in_menu: true,
            version: 1,
            activates_tool: None,
            capability_id: None,
        },
        execute_save_as,
    );
}

fn setup_core_icons(mut images: ResMut<Assets<Image>>, mut icon_registry: ResMut<IconRegistry>) {
    let icon_names = [
        ("icon.select", "mouse_pointer"),
        ("icon.undo", "undo"),
        ("icon.redo", "redo"),
        ("icon.delete", "trash"),
        ("icon.move", "move"),
        ("icon.rotate", "rotate"),
        ("icon.scale", "scale"),
        ("icon.save", "save"),
        ("icon.export", "export"),
        ("icon.load", "folder_open"),
        ("icon.create", "plus"),
        ("icon.view", "scan"),
        ("icon.new", "file_plus"),
        ("icon.open", "folder_open"),
        ("icon.import", "import"),
        ("icon.select_all", "box_select"),
        ("icon.deselect", "deselect"),
        ("icon.crosshair", "crosshair"),
        ("icon.zoom_extents", "zoom_extents"),
        ("icon.zoom_selection", "zoom_selection"),
        ("icon.group", "group"),
        ("icon.ungroup", "ungroup"),
        ("icon.create_box", "create_box"),
        ("icon.create_cylinder", "create_cylinder"),
        ("icon.create_sphere", "create_sphere"),
        ("icon.create_plane", "create_plane"),
        ("icon.create_polyline", "create_polyline"),
        ("icon.create_fillet", "create_fillet"),
        ("icon.create_chamfer", "create_chamfer"),
        ("icon.tape", "ruler"),
        ("icon.dimension", "dimension"),
        ("icon.dimensions", "dimensions"),
        ("icon.guide_line", "guide_line"),
        ("icon.guide_lines", "guide_lines"),
        ("icon.view_perspective", "view_perspective"),
        ("icon.view_orthographic", "view_orthographic"),
        ("icon.view_isometric", "view_isometric"),
        ("icon.view_front", "view_front"),
        ("icon.view_back", "view_back"),
        ("icon.view_top", "view_top"),
        ("icon.view_bottom", "view_bottom"),
        ("icon.view_left", "view_left"),
        ("icon.view_right", "view_right"),
        ("icon.view_wireframe", "view_wireframe"),
        ("icon.view_outline", "view_outline"),
        ("icon.view_grid", "view_grid"),
        ("icon.view_paper", "view_paper"),
        ("icon.view_xray", "view_xray"),
        ("icon.compass", "compass"),
        ("icon.definitions", "definitions"),
        ("icon.materials", "materials"),
        ("icon.agent_connect", "agent_connect"),
        ("icon.assistant", "assistant"),
    ];

    let size = bevy::render::render_resource::Extent3d {
        width: icons::ICON_SIZE,
        height: icons::ICON_SIZE,
        depth_or_array_layers: 1,
    };

    for (id, icon_name) in icon_names {
        let rgba = icons::render_icon(icon_name);
        let image = Image::new(
            size,
            bevy::render::render_resource::TextureDimension::D2,
            rgba,
            bevy::render::render_resource::TextureFormat::Rgba8UnormSrgb,
            bevy::asset::RenderAssetUsages::default(),
        );
        icon_registry.register(id, images.add(image));
    }
}

/// Canonical command executor: the single point where a command id is resolved
/// to its handler and run against the world. Every surface — UI menus/toolbars/
/// shortcuts (via [`execute_pending_commands`]) and the MCP API (`invoke_command`)
/// — routes through this function, guaranteeing that the same command produces
/// the same result regardless of how it was triggered.
pub fn execute_command(
    world: &mut World,
    id: &str,
    parameters: &Value,
) -> Result<CommandResult, String> {
    let registry = world.resource::<CommandRegistry>();
    let command = registry
        .index_by_id
        .get(id)
        .map(|index| &registry.commands[*index])
        .ok_or_else(|| format!("Unknown command: {id}"))?;
    if !permitted_in_document(world, &command.descriptor) {
        return Err("This document is read-only.".into());
    }
    let handler = command.handler;
    let preset = command.preset.clone();
    handler(world, preset.as_ref().unwrap_or(parameters))
}

/// Execute a command for a caller with no user present (MCP/model API).
///
/// Identical to [`execute_command`], except that anything that would open a
/// native dialog fails with a structured error rather than blocking.
pub fn execute_command_non_interactive(
    world: &mut World,
    id: &str,
    parameters: &Value,
) -> Result<CommandResult, String> {
    let already_marked = crate::plugins::native_dialog::is_non_interactive(world);
    if !already_marked {
        world.insert_resource(crate::plugins::native_dialog::NonInteractiveInvocation);
    }
    let result = execute_command(world, id, parameters);
    if !already_marked {
        world.remove_resource::<crate::plugins::native_dialog::NonInteractiveInvocation>();
    }
    result
}

fn execute_pending_commands(world: &mut World) {
    let invocations = std::mem::take(
        &mut world
            .resource_mut::<PendingCommandInvocations>()
            .invocations,
    );

    for invocation in invocations {
        let label = world
            .resource::<CommandRegistry>()
            .get(&invocation.id)
            .map(|descriptor| descriptor.label.clone())
            .unwrap_or_else(|| invocation.id.clone());
        if let Some(mut status_bar_data) =
            world.get_resource_mut::<crate::plugins::ui::StatusBarData>()
        {
            status_bar_data.begin_command(label);
        }
        let result = execute_command(world, &invocation.id, &invocation.parameters);
        if let Some(mut status_bar_data) =
            world.get_resource_mut::<crate::plugins::ui::StatusBarData>()
        {
            status_bar_data.clear_command_busy();
            if let Err(error) = result {
                status_bar_data.set_feedback(error, 2.0);
            }
        }
    }
}

/// Queue an undo or redo, drain the history queue (the same drain the
/// per-frame system runs, so ordering with already queued commands is
/// unchanged) and report what it did: the command label and the new revision.
fn run_history_action(
    world: &mut World,
    queue: impl FnOnce(&mut PendingCommandQueue),
) -> Result<CommandResult, String> {
    if !world.contains_resource::<History>() {
        queue(&mut world.resource_mut::<PendingCommandQueue>());
        return Ok(CommandResult::empty());
    }
    world.resource_mut::<History>().take_last_outcome();
    queue(&mut world.resource_mut::<PendingCommandQueue>());
    crate::plugins::history::apply_pending_history_commands(world);
    let mut history = world.resource_mut::<History>();
    let outcome = history.take_last_outcome();
    let output = serde_json::json!({
        "action": outcome.as_ref().map(|o| o.action),
        "changed": outcome.as_ref().is_some_and(|o| o.label.is_some() && o.reason.is_none()),
        "label": outcome.as_ref().and_then(|o| o.label.clone()),
        "reason": outcome.as_ref().and_then(|o| o.reason),
        "model_revision": history.revision_token(),
        "undo_available": history.undo_stack_len() > 0,
        "redo_available": history.redo_stack_len() > 0,
        "next_undo_label": history.next_undo_label(),
        "next_redo_label": history.next_redo_label(),
    });
    Ok(CommandResult {
        output: Some(output),
        ..CommandResult::empty()
    })
}

fn execute_undo(world: &mut World, _: &Value) -> Result<CommandResult, String> {
    run_history_action(world, PendingCommandQueue::queue_undo)
}

fn execute_select_tool(world: &mut World, _: &Value) -> Result<CommandResult, String> {
    activate_tool_command(world, ActiveTool::Select)
}

fn execute_redo(world: &mut World, _: &Value) -> Result<CommandResult, String> {
    run_history_action(world, PendingCommandQueue::queue_redo)
}

fn execute_delete(world: &mut World, _: &Value) -> Result<CommandResult, String> {
    let mut q = world.try_query::<EntityRef>().unwrap();
    let element_ids: Vec<ElementId> = q
        .iter(world)
        .filter(|entity_ref| entity_ref.contains::<Selected>())
        .filter_map(|entity_ref| entity_ref.get::<ElementId>().copied())
        .collect();
    if element_ids.is_empty() {
        return Err("No selection to delete".to_string());
    }
    world
        .resource_mut::<Messages<DeleteEntitiesCommand>>()
        .write(DeleteEntitiesCommand { element_ids });
    Ok(CommandResult::empty())
}

fn execute_select_all(world: &mut World, _: &Value) -> Result<CommandResult, String> {
    use crate::plugins::layers::{LayerAssignment, LayerRegistry};

    let registry = world.resource::<LayerRegistry>();
    let mut q = world.try_query::<EntityRef>().unwrap();
    let entities: Vec<Entity> = q
        .iter(world)
        .filter(|entity_ref| {
            if !entity_ref.contains::<ElementId>() {
                return false;
            }
            // Skip entities on hidden or locked layers
            let layer_name = entity_ref
                .get::<LayerAssignment>()
                .map(|a| a.layer.as_str())
                .unwrap_or(crate::plugins::layers::DEFAULT_LAYER_NAME);
            registry.is_visible(layer_name) && !registry.is_locked(layer_name)
        })
        .filter(|entity_ref| {
            // Skip hidden entities
            entity_ref.get::<Visibility>().copied() != Some(Visibility::Hidden)
        })
        .filter(|entity_ref| scene_light_object_exposed(entity_ref, world))
        .map(|entity_ref| entity_ref.id())
        .collect();
    for entity in entities {
        world.entity_mut(entity).insert(Selected);
    }
    Ok(CommandResult::empty())
}

fn execute_deselect(world: &mut World, _: &Value) -> Result<CommandResult, String> {
    clear_object_selection(world);
    Ok(CommandResult::empty())
}

pub(crate) fn clear_object_selection(world: &mut World) {
    crate::plugins::selection::replace_selection(world, []);
    world.insert_resource(PivotPoint::default());
}

fn execute_zoom_to_extents(world: &mut World, _: &Value) -> Result<CommandResult, String> {
    frame_camera_for_entities(world, false)
}

/// Frame the whole model after a document is opened. Failure is not worth
/// failing the open over — a badly framed camera is recoverable, a rejected
/// document is not.
pub(crate) fn frame_camera_on_document_open(world: &mut World) {
    if let Err(error) = frame_camera_for_entities(world, false) {
        debug!("Could not frame the camera on document open: {error}");
    }
}

fn execute_zoom_to_selection(world: &mut World, _: &Value) -> Result<CommandResult, String> {
    frame_camera_for_entities(world, true)
}

fn execute_show_command_palette(world: &mut World, _: &Value) -> Result<CommandResult, String> {
    world.resource_mut::<PaletteState>().show();
    Ok(CommandResult::empty())
}

/// Frame the whole model without a status message, for a view change that
/// reports itself (entering Floor Plan Mode).
pub(crate) fn frame_camera_on_model_quietly(world: &mut World) -> bool {
    snapshot_bounds_for_entities(world, false)
        .is_some_and(|bounds| focus_orbit_camera_on_bounds(world, bounds))
}

fn frame_camera_for_entities(
    world: &mut World,
    selected_only: bool,
) -> Result<CommandResult, String> {
    let Some(bounds) = snapshot_bounds_for_entities(world, selected_only) else {
        return Err(if selected_only {
            "No selected geometry to frame".to_string()
        } else {
            "No authored geometry to frame".to_string()
        });
    };
    if !focus_orbit_camera_on_bounds(world, bounds) {
        return Err("No orbit camera is available".to_string());
    }
    if let Some(mut status_bar_data) = world.get_resource_mut::<crate::plugins::ui::StatusBarData>()
    {
        status_bar_data.set_feedback(
            if selected_only {
                "Camera framed on selection".to_string()
            } else {
                "Camera framed on model extents".to_string()
            },
            2.0,
        );
    }
    Ok(CommandResult::empty())
}

fn snapshot_bounds_for_entities(
    world: &World,
    selected_only: bool,
) -> Option<crate::authored_entity::EntityBounds> {
    let registry = world.get_resource::<CapabilityRegistry>()?;
    let mut q = world.try_query::<EntityRef>().unwrap();
    let snapshots = q
        .iter(world)
        .filter(|entity_ref| entity_ref.contains::<ElementId>())
        .filter(|entity_ref| !selected_only || entity_ref.contains::<Selected>())
        .filter(|entity_ref| scene_light_object_exposed(entity_ref, world))
        .filter_map(|entity_ref| registry.capture_snapshot(&entity_ref, world))
        .collect::<Vec<_>>();

    let model_snapshots = snapshots
        .iter()
        .filter(|snapshot| snapshot.scope() == crate::authored_entity::EntityScope::AuthoredModel)
        .collect::<Vec<_>>();
    let bounds_source = if selected_only && model_snapshots.is_empty() {
        snapshots.iter().collect::<Vec<_>>()
    } else {
        model_snapshots
    };

    bounds_source
        .into_iter()
        .filter_map(|snapshot| snapshot.bounds())
        .reduce(|acc, bounds| crate::authored_entity::EntityBounds {
            min: acc.min.min(bounds.min),
            max: acc.max.max(bounds.max),
        })
}

fn execute_set_pivot(world: &mut World, parameters: &Value) -> Result<CommandResult, String> {
    let x = parameters
        .get("x")
        .and_then(Value::as_f64)
        .ok_or_else(|| "Set Pivot requires numeric x, y, z parameters".to_string())?
        as f32;
    let y = parameters
        .get("y")
        .and_then(Value::as_f64)
        .ok_or_else(|| "Set Pivot requires numeric x, y, z parameters".to_string())?
        as f32;
    let z = parameters
        .get("z")
        .and_then(Value::as_f64)
        .ok_or_else(|| "Set Pivot requires numeric x, y, z parameters".to_string())?
        as f32;
    if selection_count(world) == 0 {
        return Err("Select an entity before setting a pivot".to_string());
    }

    world.resource_mut::<PivotPoint>().position = Some(Vec3::new(x, y, z));
    if let Some(mut status_bar_data) = world.get_resource_mut::<crate::plugins::ui::StatusBarData>()
    {
        status_bar_data.set_feedback(format!("Pivot set to ({x:.2}, {y:.2}, {z:.2})"), 2.0);
    }
    Ok(CommandResult::empty())
}

fn execute_clear_pivot(world: &mut World, _: &Value) -> Result<CommandResult, String> {
    world.resource_mut::<PivotPoint>().position = None;
    if let Some(mut status_bar_data) = world.get_resource_mut::<crate::plugins::ui::StatusBarData>()
    {
        status_bar_data.set_feedback("Pivot cleared".to_string(), 2.0);
    }
    Ok(CommandResult::empty())
}

fn execute_new(world: &mut World, _: &Value) -> Result<CommandResult, String> {
    crate::plugins::persistence::new_document(world);
    Ok(CommandResult::empty())
}

fn execute_open(world: &mut World, _: &Value) -> Result<CommandResult, String> {
    match crate::plugins::persistence::open_project_dialog(world) {
        Ok(Some(())) => Ok(CommandResult::empty()),
        Ok(None) => Ok(CommandResult::empty()),
        Err(e) => Err(e),
    }
}

fn execute_open_recent(world: &mut World, parameters: &Value) -> Result<CommandResult, String> {
    let path = parameters
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.trim().is_empty())
        .ok_or_else(|| "Open Recent requires a non-empty path".to_string())?;
    let path = open_recent_project(world, path.into())?;
    Ok(CommandResult {
        output: Some(serde_json::json!({"path": path})),
        ..CommandResult::empty()
    })
}

fn execute_recover_autosave(
    world: &mut World,
    parameters: &Value,
) -> Result<CommandResult, String> {
    let path = parameters
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.trim().is_empty())
        .ok_or_else(|| "Recover Autosave requires a non-empty path".to_string())?;
    let path = recover_project_from_path(world, path.into())?;
    Ok(CommandResult {
        output: Some(serde_json::json!({"recovery_path": path})),
        ..CommandResult::empty()
    })
}

fn execute_save(world: &mut World, _: &Value) -> Result<CommandResult, String> {
    crate::plugins::persistence::save_project_now(world).map(|()| CommandResult::empty())
}

fn execute_save_as(world: &mut World, _: &Value) -> Result<CommandResult, String> {
    match crate::plugins::persistence::save_as_now(world) {
        Ok(Some(())) => Ok(CommandResult::empty()),
        Ok(None) => Ok(CommandResult::empty()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::{
        lighting::{SceneLightNode, SceneLightObjectVisibility},
        palette::filtered_commands,
        transform::PivotPoint,
        ui::StatusBarData,
    };

    struct TestCommandPlugin;

    impl Plugin for TestCommandPlugin {
        fn build(&self, app: &mut App) {
            app.register_command(
                CommandDescriptor {
                    id: "test.custom".to_string(),
                    label: "Custom Test Command".to_string(),
                    description: "Command registered by a test capability".to_string(),
                    category: CommandCategory::Custom("Test".to_string()),
                    parameters: None,
                    default_shortcut: Some("T".to_string()),
                    icon: None,
                    hint: Some("Exercise custom command registration".to_string()),
                    requires_selection: false,
                    show_in_menu: true,
                    version: 1,
                    activates_tool: None,
                    capability_id: None,
                },
                execute_noop,
            );
            app.register_command(
                CommandDescriptor {
                    id: "test.fail".to_string(),
                    label: "Fail Test Command".to_string(),
                    description: "Command registered to test failure feedback".to_string(),
                    category: CommandCategory::Custom("Test".to_string()),
                    parameters: None,
                    default_shortcut: None,
                    icon: None,
                    hint: None,
                    requires_selection: false,
                    show_in_menu: false,
                    version: 1,
                    activates_tool: None,
                    capability_id: None,
                },
                execute_fail,
            );
        }
    }

    fn execute_noop(_: &mut World, _: &Value) -> Result<CommandResult, String> {
        Ok(CommandResult::empty())
    }

    fn execute_fail(_: &mut World, _: &Value) -> Result<CommandResult, String> {
        Err("intentional failure".to_string())
    }

    #[test]
    fn custom_commands_appear_in_palette_and_menu_views() {
        let mut app = App::new();
        app.add_plugins(CommandRegistryPlugin)
            .add_plugins(TestCommandPlugin);

        let registry = app.world().resource::<CommandRegistry>();
        let palette_entries = filtered_commands(registry, "custom");
        assert_eq!(palette_entries.len(), 1);
        assert_eq!(palette_entries[0].id, "test.custom");

        let categories = ordered_menu_categories(registry);
        assert!(categories.contains(&CommandCategory::Custom("Test".to_string())));
    }

    #[test]
    fn queued_command_failure_replaces_busy_state_with_feedback() {
        let mut app = App::new();
        app.add_plugins(CommandRegistryPlugin)
            .add_plugins(TestCommandPlugin)
            .init_resource::<Assets<Image>>()
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(crate::plugins::egui_chrome::EguiWantsInput::default())
            .insert_resource(StatusBarData::default());

        queue_command_invocation(app.world_mut(), "test.fail", serde_json::json!({}));
        app.update();

        let status = app.world().resource::<StatusBarData>();
        assert!(!status.command_busy());
        assert_eq!(
            crate::plugins::ui::hint_text(status),
            "intentional failure".to_string()
        );
    }

    #[test]
    fn core_pivot_commands_update_the_pivot_resource() {
        let mut app = App::new();
        app.add_plugins(CommandRegistryPlugin)
            .init_resource::<Assets<Image>>()
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(crate::plugins::egui_chrome::EguiWantsInput::default())
            .insert_resource(PivotPoint::default())
            .insert_resource(StatusBarData::default());

        queue_command_invocation(
            app.world_mut(),
            "core.set_pivot",
            serde_json::json!({"x": 1.0, "y": 2.0, "z": 3.0}),
        );
        app.world_mut().spawn(Selected);
        app.update();
        assert_eq!(
            app.world().resource::<PivotPoint>().position,
            Some(Vec3::new(1.0, 2.0, 3.0)),
        );

        queue_command_invocation(app.world_mut(), "core.clear_pivot", serde_json::json!({}));
        app.update();
        assert_eq!(app.world().resource::<PivotPoint>().position, None);
    }

    fn minimal_descriptor(id: &str) -> CommandDescriptor {
        CommandDescriptor {
            id: id.to_string(),
            label: id.to_string(),
            description: String::new(),
            category: CommandCategory::Edit,
            parameters: None,
            version: 1,
            default_shortcut: None,
            icon: None,
            hint: None,
            requires_selection: false,
            show_in_menu: false,
            activates_tool: None,
            capability_id: None,
        }
    }

    #[test]
    fn duplicate_command_ids_are_rejected_and_recorded() {
        let mut registry = CommandRegistry::default();
        registry.register(minimal_descriptor("dup"), execute_noop, None);
        registry.register(minimal_descriptor("dup"), execute_noop, None);

        // First registration is canonical; the duplicate is dropped but recorded.
        assert_eq!(registry.commands().count(), 1);
        assert!(registry.get("dup").is_some());
        assert_eq!(registry.duplicate_ids(), &["dup".to_string()]);
    }

    #[test]
    fn viewport_context_contributions_resolve_registered_enabled_commands_once() {
        let mut app = App::new();
        app.add_plugins(CommandRegistryPlugin);
        let mut descriptor = minimal_descriptor("test.context");
        descriptor.label = "Context Action".to_string();
        descriptor.requires_selection = true;
        app.register_command(descriptor, execute_noop)
            .register_viewport_context_command("missing.command")
            .register_viewport_context_command("test.context")
            .register_viewport_context_command("test.context");

        let commands = app.world().resource::<CommandRegistry>();
        let context = app.world().resource::<ViewportContextCommandRegistry>();
        assert!(viewport_context_commands(commands, context, 0).is_empty());

        let resolved = viewport_context_commands(commands, context, 1);
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].id, "test.context");
        assert_eq!(context.command_ids().count(), 2);
    }

    #[test]
    fn ui_and_api_paths_execute_the_same_handler() {
        // The MCP `invoke_command` path calls `execute_command` directly; the UI
        // queues an invocation that `execute_pending_commands` runs through the
        // same `execute_command`. Both must produce identical world state.
        use crate::plugins::transform::PivotPoint;

        fn run(via_api: bool) -> Option<Vec3> {
            let mut app = App::new();
            app.add_plugins(CommandRegistryPlugin)
                .init_resource::<Assets<Image>>()
                .init_resource::<ButtonInput<KeyCode>>()
                .insert_resource(crate::plugins::egui_chrome::EguiWantsInput::default())
                .insert_resource(PivotPoint::default())
                .insert_resource(StatusBarData::default());
            app.world_mut().spawn(Selected);
            let params = serde_json::json!({"x": 4.0, "y": 5.0, "z": 6.0});
            if via_api {
                execute_command(app.world_mut(), "core.set_pivot", &params).unwrap();
            } else {
                queue_command_invocation(app.world_mut(), "core.set_pivot", params);
                app.update();
            }
            app.world().resource::<PivotPoint>().position
        }

        let api = run(true);
        let ui = run(false);
        assert_eq!(api, Some(Vec3::new(4.0, 5.0, 6.0)));
        assert_eq!(api, ui);
    }

    #[test]
    fn reference_validation_passes_for_registered_commands() {
        use crate::plugins::toolbar::{
            ToolbarDescriptor, ToolbarDock, ToolbarRegistry, ToolbarSection,
        };
        let mut app = App::new();
        app.add_plugins(CommandRegistryPlugin);
        let registry = app.world().resource::<CommandRegistry>();

        // A toolbar/menu that only references commands CommandRegistryPlugin
        // registers must validate clean; an unknown id must be flagged.
        let mut toolbars = ToolbarRegistry::default();
        toolbars.register(ToolbarDescriptor {
            id: "t".to_string(),
            label: "t".to_string(),
            default_dock: ToolbarDock::Top,
            default_visible: true,
            sections: vec![ToolbarSection {
                label: "s".to_string(),
                command_ids: vec![
                    "core.undo".to_string(),
                    "core.redo".to_string(),
                    "core.delete".to_string(),
                ],
            }],
        });
        assert!(crate::plugins::keymap::reference_problems(
            registry,
            &toolbars,
            &["core.select_all"]
        )
        .is_empty());
        assert_eq!(
            crate::plugins::keymap::reference_problems(registry, &toolbars, &["does.not_exist"])
                .len(),
            1
        );
    }

    #[test]
    fn serialized_command_round_trips_through_json() {
        let cmd = SerializedCommand {
            command: "architectural.create_wall".to_string(),
            version: 1,
            parameters: serde_json::json!({
                "start": [0.0, 0.0],
                "end": [5.0, 0.0],
                "height": 3.0,
                "thickness": 0.2
            }),
        };

        let json = serde_json::to_string(&cmd).unwrap();
        let deserialized: SerializedCommand = serde_json::from_str(&json).unwrap();

        assert_eq!(deserialized.command, "architectural.create_wall");
        assert_eq!(deserialized.version, 1);
        assert_eq!(deserialized.parameters["height"], 3.0);
    }

    #[test]
    fn command_descriptor_serializes_to_json() {
        let descriptor = CommandDescriptor {
            id: "core.delete".to_string(),
            label: "Delete".to_string(),
            description: "Delete selected entities".to_string(),
            category: CommandCategory::Edit,
            parameters: None,
            version: 1,
            default_shortcut: Some("Delete".to_string()),
            icon: None,
            hint: None,
            requires_selection: true,
            show_in_menu: true,
            activates_tool: None,
            capability_id: None,
        };

        let json = serde_json::to_value(&descriptor).unwrap();
        assert_eq!(json["id"], "core.delete");
        assert_eq!(json["category"], "Edit");
        assert_eq!(json["version"], 1);
        assert!(json.get("parameters").is_none());
    }

    #[test]
    fn serialized_command_from_invocation_uses_registry_version() {
        let mut registry = CommandRegistry::default();
        registry.register(
            CommandDescriptor {
                id: "test.v2".to_string(),
                label: "Test".to_string(),
                description: "Test".to_string(),
                category: CommandCategory::Edit,
                parameters: None,
                version: 2,
                default_shortcut: None,
                icon: None,
                hint: None,
                requires_selection: false,
                show_in_menu: false,
                activates_tool: None,
                capability_id: None,
            },
            execute_noop,
            None,
        );

        let invocation = PendingCommandInvocation {
            id: "test.v2".to_string(),
            parameters: serde_json::json!({}),
        };

        let serialized = SerializedCommand::from_invocation(&invocation, &registry);
        assert_eq!(serialized.version, 2);
    }

    #[test]
    fn export_schema_includes_all_registered_commands() {
        let mut app = App::new();
        app.add_plugins(CommandRegistryPlugin)
            .add_plugins(TestCommandPlugin);

        let registry = app.world().resource::<CommandRegistry>();
        let schema = registry.export_schema();
        let commands = schema.as_array().unwrap();

        // Should contain core commands + the test command
        assert!(commands.len() > 1);

        let test_cmd = commands.iter().find(|c| c["id"] == "test.custom");
        assert!(test_cmd.is_some());
        let test_cmd = test_cmd.unwrap();
        assert_eq!(test_cmd["label"], "Custom Test Command");
        assert_eq!(test_cmd["version"], 1);
    }

    #[test]
    fn select_all_skips_hidden_light_objects_by_default() {
        let mut app = App::new();
        app.add_plugins(CommandRegistryPlugin)
            .init_resource::<Assets<Image>>()
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(crate::plugins::layers::LayerRegistry::default())
            .insert_resource(SceneLightObjectVisibility::default())
            .insert_resource(crate::plugins::egui_chrome::EguiWantsInput::default());

        app.world_mut().spawn(ElementId(1));
        app.world_mut()
            .spawn((ElementId(2), SceneLightNode::default()));

        queue_command_invocation(app.world_mut(), "core.select_all", Value::Null);
        app.update();

        let selected_ids: Vec<u64> = {
            let mut query = app.world_mut().query::<(&ElementId, &Selected)>();
            query.iter(app.world()).map(|(id, _)| id.0).collect()
        };
        assert_eq!(selected_ids, vec![1]);
    }

    #[test]
    fn select_all_includes_light_objects_when_exposed() {
        let mut app = App::new();
        app.add_plugins(CommandRegistryPlugin)
            .init_resource::<Assets<Image>>()
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(crate::plugins::layers::LayerRegistry::default())
            .insert_resource(SceneLightObjectVisibility { visible: true })
            .insert_resource(crate::plugins::egui_chrome::EguiWantsInput::default());

        app.world_mut().spawn(ElementId(1));
        app.world_mut()
            .spawn((ElementId(2), SceneLightNode::default()));

        queue_command_invocation(app.world_mut(), "core.select_all", Value::Null);
        app.update();

        let mut selected_ids: Vec<u64> = {
            let mut query = app.world_mut().query::<(&ElementId, &Selected)>();
            query.iter(app.world()).map(|(id, _)| id.0).collect()
        };
        selected_ids.sort();
        assert_eq!(selected_ids, vec![1, 2]);
    }
    #[derive(Resource, Default)]
    struct TestChoice(String);

    fn test_choice_descriptor() -> CommandDescriptor {
        CommandDescriptor {
            id: "test.choice".to_string(),
            label: "Pick".to_string(),
            description: "choice command".to_string(),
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

    fn test_choice_spec() -> CommandChoiceSpec {
        CommandChoiceSpec {
            parameter: "mode".to_string(),
            choices: vec![
                CommandChoice::new("a", "Alpha"),
                CommandChoice::new("b", "Beta"),
            ],
            current: |world| Some(world.resource::<TestChoice>().0.clone()),
        }
    }

    #[test]
    fn choice_command_menu_model_lists_choices_with_current_checked() {
        let mut app = App::new();
        app.init_resource::<CommandRegistry>()
            .insert_resource(TestChoice("b".to_string()))
            .register_choice_command(test_choice_descriptor(), execute_noop, test_choice_spec());
        refresh_command_toggle_states(app.world_mut());

        let states = app.world().resource::<CommandToggleStates>();
        let menu = states.choice_menu("test.choice").expect("choice menu");
        assert_eq!(menu.rows(), vec![("Alpha", false), ("Beta", true)]);
        assert_eq!(
            menu.parameters_for(&menu.choices[0]),
            serde_json::json!({"mode": "a"})
        );
        assert!(states.choice_menu("core.new").is_none());
    }

    #[test]
    fn duplicate_choice_registration_does_not_override_first() {
        let mut app = App::new();
        app.init_resource::<CommandRegistry>()
            .insert_resource(TestChoice::default())
            .register_command(test_choice_descriptor(), execute_noop)
            .register_choice_command(test_choice_descriptor(), execute_noop, test_choice_spec());
        refresh_command_toggle_states(app.world_mut());
        assert!(app
            .world()
            .resource::<CommandToggleStates>()
            .choice_menu("test.choice")
            .is_none());
    }
}
