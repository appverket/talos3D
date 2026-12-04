//! Outliner panel — an indented, collapsible tree of the whole model's
//! aggregation structure.
//!
//! The panel is a *view* of the live ECS world. Each frame, while the panel is
//! open, `build_outliner_tree` walks the world and flattens the aggregation
//! hierarchy into an [`OutlinerTree`] arena resource. The egui renderer
//! ([`draw_outliner_window`]) — called from `egui_chrome` — reads that arena and
//! turns clicks into selection changes.
//!
//! Two containment mechanisms are unified into one tree:
//! - **Groups** (`GroupMembers`) aggregate other authored elements by
//!   `ElementId`, and may nest.
//! - **Compound occurrences** aggregate transient `GeneratedOccurrencePart`
//!   geometry under the owning occurrence.
//!
//! Display labels come from the generic `CapabilityRegistry::display_label`
//! path so any authored entity contributes its own `label()`/`type_name()`
//! without the outliner knowing about concrete entity kinds.

use crate::plugins::modeling::definition_assets::DefinitionWorldExt;
#[cfg(feature = "perf-stats")]
use crate::time::Instant;
use std::collections::{HashMap, HashSet};

use bevy::{ecs::world::EntityRef, prelude::*};
use bevy_egui::egui;
use serde_json::Value;

use crate::capability_registry::CapabilityRegistry;
#[cfg(feature = "perf-stats")]
use crate::plugins::perf_stats::add_outliner_build_time;
use crate::plugins::{
    command_registry::{
        queue_command_invocation_resource, CommandCategory, CommandDescriptor, CommandRegistry,
        CommandRegistryAppExt, CommandResult, PendingCommandInvocations,
    },
    egui_chrome::EguiChromeSystems,
    identity::ElementId,
    layers::entity_on_locked_layer,
    modeling::{
        assembly::SemanticRelation,
        group::{semantic_assembly_physical_group_links, GroupEditContext, GroupMembers},
        occurrence::{GeneratedOccurrencePart, OccurrenceIdentity},
    },
    selection::{OccurrenceEditContext, Selected},
    ui::StatusBarData,
};

const OUTLINER_DEFAULT_WIDTH: f32 = 280.0;
const OUTLINER_DEFAULT_HEIGHT: f32 = 420.0;
const OUTLINER_INDENT_PER_DEPTH: f32 = 14.0;
const OUTLINER_TOGGLE_WIDTH: f32 = 16.0;
const OUTLINER_ROW_HEIGHT: f32 = 22.0;

#[path = "outliner_interaction.rs"]
mod interaction;
use interaction::{can_group_selection, draw_row_context_menu, row_selection_action};

/// What kind of model element a tree row represents. Used only for the row
/// glyph/styling — selection and traversal do not depend on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutlinerKind {
    Group,
    Occurrence,
    Part,
    Leaf,
}

/// One row in the flattened outliner tree.
#[derive(Debug, Clone)]
pub struct OutlinerNode {
    /// Stable id used to key the per-row collapse state across frames.
    pub node_id: u64,
    /// Entity to (de)select when this row is clicked. Group members select their
    /// own row entity, including generated parts inside an occurrence.
    pub select_entity: Option<Entity>,
    pub label: String,
    pub kind: OutlinerKind,
    pub is_linked_model: bool,
    pub visibility_id: Option<u64>,
    pub explicitly_hidden: bool,
    pub effectively_hidden: bool,
    pub explicitly_locked: bool,
    pub effectively_locked: bool,
    /// Arena indices of child rows.
    pub children: Vec<usize>,
    /// Arena index of this row's parent, or `None` for a root row. Used to walk
    /// upwards when revealing a selection made outside the panel.
    pub parent: Option<usize>,
    /// This row is the group the user has descended into (the innermost entry on
    /// the group-edit stack), or an outer group on the way down to it.
    pub edit_context: OutlinerEditContext,
}

/// Where a row sits relative to the group the user has entered by
/// double-clicking down the hierarchy in the viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutlinerEditContext {
    #[default]
    Outside,
    /// An outer group on the edit stack — a container the user has passed through.
    Ancestor,
    /// The group currently being edited.
    Active,
}

/// Flattened arena of [`OutlinerNode`]s rebuilt each frame while the panel is
/// open. `roots` holds the indices of top-level rows.
#[derive(Resource, Debug, Clone, Default)]
pub struct OutlinerTree {
    pub nodes: Vec<OutlinerNode>,
    pub roots: Vec<usize>,
}

impl OutlinerTree {
    fn clear(&mut self) {
        self.nodes.clear();
        self.roots.clear();
    }
}

#[derive(Resource, Debug, Clone, Default)]
pub struct OutlinerWindowState {
    pub visible: bool,
    /// `node_id`s that are currently collapsed. Rows are expanded by default so
    /// the whole structure is visible the moment the panel opens.
    pub collapsed: HashSet<u64>,
    /// Selection observed on the previous build, so a change made *outside* the
    /// panel — a viewport click, a double-click descending into a group, a
    /// model-api call — can be revealed exactly once instead of every frame.
    last_selection: Vec<u64>,
    /// `node_id` of a row to scroll into view on the next draw.
    pending_reveal: Option<u64>,
    /// Set when the panel itself produced the selection change. Scrolling then
    /// would yank rows out from under the cursor mid-click; the clicked row is
    /// on screen already, so there is nothing to reveal.
    selection_from_panel: bool,
    /// A viewport click also reveals an unchanged selection after manual folding.
    reveal_requested: bool,
    /// Stable row identity; a Shift range never crosses this row's parent.
    selection_anchor: Option<u64>,
}

/// A pending selection change produced by a click on an outliner row.
#[derive(Debug, Clone)]
pub struct OutlinerSelectAction {
    pub target: Entity,
    pub additive: bool,
    /// Inclusive sibling range. Additive ranges add rather than toggle members.
    pub range: Option<Vec<Entity>>,
}

pub struct OutlinerPlugin;

impl Plugin for OutlinerPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<OutlinerWindowState>()
            .init_resource::<OutlinerTree>()
            .register_toggle_command(
                CommandDescriptor {
                    id: "view.toggle_outliner".to_string(),
                    label: "Outliner".to_string(),
                    description: "Show or hide the model outline tree.".to_string(),
                    category: CommandCategory::View,
                    parameters: None,
                    default_shortcut: Some("Ctrl/Cmd+Shift+O".to_string()),
                    icon: None,
                    hint: Some("Show or hide the model aggregation tree".to_string()),
                    requires_selection: false,
                    show_in_menu: true,
                    version: 1,
                    activates_tool: None,
                    capability_id: None,
                },
                execute_toggle_outliner,
                outliner_shown,
            )
            .add_systems(Update, build_outliner_tree.before(EguiChromeSystems));
    }
}

/// Reports whether the panel is open, so its menu row can show a checkmark.
fn outliner_shown(world: &World) -> bool {
    world
        .get_resource::<OutlinerWindowState>()
        .is_some_and(|state| state.visible)
}

pub fn execute_toggle_outliner(world: &mut World, _: &Value) -> Result<CommandResult, String> {
    let visible = {
        let mut state = world.resource_mut::<OutlinerWindowState>();
        state.visible = !state.visible;
        state.visible
    };
    if let Some(mut status) = world.get_resource_mut::<StatusBarData>() {
        let message = if visible {
            "Outliner opened"
        } else {
            "Outliner closed"
        };
        status.set_feedback(message.to_string(), 2.0);
    }
    Ok(CommandResult::empty())
}

/// One node of the model's aggregation tree, in nested form. Shared by the
/// Outliner panel (flattened into [`OutlinerTree`]) and the model-api
/// `outline_tree` tool (serialised to JSON) so the UI and API never drift.
#[derive(Debug, Clone)]
pub struct OutlineEntry {
    /// Stable id for UI collapse state: the `ElementId` for authored entities,
    /// or a synthetic hash for transient generated parts.
    pub node_id: u64,
    /// `ElementId` of the entity, or `None` for a transient generated part.
    pub element_id: Option<u64>,
    /// Entity to select when this row is activated, including transient parts.
    pub entity: Entity,
    pub label: String,
    pub kind: OutlinerKind,
    pub children: Vec<OutlineEntry>,
}

/// Walk the world and (re)build the flattened [`OutlinerTree`] used by the panel.
///
/// Runs only while the panel is visible; otherwise it just clears the arena so
/// stale entities are never rendered.
pub fn build_outliner_tree(world: &mut World) {
    let visible = world
        .get_resource::<OutlinerWindowState>()
        .map(|state| state.visible)
        .unwrap_or(false);
    if !visible {
        if let Some(mut state) = world.get_resource_mut::<OutlinerWindowState>() {
            state.last_selection.clear();
            state.pending_reveal = None;
            state.selection_from_panel = false;
            state.selection_anchor = None;
        }
        if let Some(mut tree) = world.get_resource_mut::<OutlinerTree>() {
            tree.clear();
        }
        return;
    }
    #[cfg(feature = "perf-stats")]
    let perf_start = Instant::now();

    let forest = collect_outline_forest(world);
    let mut nodes: Vec<OutlinerNode> = Vec::new();
    let roots: Vec<usize> = forest
        .iter()
        .map(|entry| flatten_entry(world, entry, &mut nodes))
        .collect();
    link_parents(&mut nodes);
    mark_edit_context(world, &mut nodes);
    let selected_node_ids = selected_node_ids(world, &nodes);
    reveal_selection_if_changed(world, &nodes, selected_node_ids);

    let mut tree = world.resource_mut::<OutlinerTree>();
    tree.nodes = nodes;
    tree.roots = roots;

    #[cfg(feature = "perf-stats")]
    if let Some(mut perf_stats) = world.get_resource_mut::<crate::plugins::perf_stats::PerfStats>()
    {
        add_outliner_build_time(&mut perf_stats, perf_start.elapsed());
    }
}

/// Fill in each row's `parent` from the child indices recorded during flattening.
fn link_parents(nodes: &mut [OutlinerNode]) {
    let edges: Vec<(usize, usize)> = nodes
        .iter()
        .enumerate()
        .flat_map(|(parent, node)| node.children.iter().map(move |child| (*child, parent)))
        .collect();
    for (child, parent) in edges {
        nodes[child].parent = Some(parent);
    }
}

/// Tag the rows on the group-edit stack so the panel can show *where the user
/// is* in the hierarchy, not just what is selected. Descending into a group by
/// double-clicking in the viewport is a navigation act, and the tree is where
/// that position should be legible.
fn mark_edit_context(world: &World, nodes: &mut [OutlinerNode]) {
    let mut stack = world
        .get_resource::<GroupEditContext>()
        .map(|context| context.stack.clone())
        .unwrap_or_default();
    if let Some(context) = world.get_resource::<OccurrenceEditContext>() {
        stack.extend(&context.stack);
    }
    if let Some(id) = world
        .get_resource::<crate::plugins::face_edit::FaceEditContext>()
        .and_then(|context| context.element_id)
    {
        stack.push(id);
    }
    let Some(active) = stack.last() else {
        return;
    };
    let ancestors: HashSet<u64> = stack.iter().map(|id| id.0).collect();
    for node in nodes.iter_mut() {
        node.edit_context = if node.node_id == active.0 {
            OutlinerEditContext::Active
        } else if ancestors.contains(&node.node_id) {
            OutlinerEditContext::Ancestor
        } else {
            OutlinerEditContext::Outside
        };
    }
}

/// `node_id`s of rows whose entity is currently selected, in row order.
fn selected_node_ids(world: &mut World, nodes: &[OutlinerNode]) -> Vec<u64> {
    let mut selected: HashSet<Entity> = world
        .query_filtered::<Entity, With<Selected>>()
        .iter(world)
        .collect();
    if let Some(entity) = world
        .get_resource::<crate::plugins::face_edit::FaceEditContext>()
        .and_then(|context| context.entity)
    {
        selected.insert(entity);
    }
    let mut ids: Vec<u64> = nodes
        .iter()
        .filter(|node| {
            node.select_entity
                .is_some_and(|entity| selected.contains(&entity))
        })
        .map(|node| node.node_id)
        .collect();
    // A double-click can enter an aggregate and remove its Selected marker in
    // one frame. Reveal that edit location even when no child has been picked.
    if ids.is_empty() {
        let active = world
            .get_resource::<OccurrenceEditContext>()
            .and_then(|context| context.stack.last().copied())
            .or_else(|| {
                world
                    .get_resource::<GroupEditContext>()
                    .and_then(|context| context.current_group())
            });
        if let Some(id) = active.filter(|id| nodes.iter().any(|node| node.node_id == id.0)) {
            ids.push(id.0);
        }
    }
    ids
}

/// When the selection changes, expand whatever is collapsed above it and queue a
/// scroll so the row is actually on screen. Without this a selection made in the
/// viewport can sit inside a collapsed branch, or hundreds of rows away, and the
/// panel looks like it simply did not respond.
pub(crate) fn request_selection_reveal(world: &mut World) {
    if let Some(mut state) = world.get_resource_mut::<OutlinerWindowState>() {
        state.reveal_requested = true;
    }
}

fn reveal_selection_if_changed(world: &mut World, nodes: &[OutlinerNode], selected: Vec<u64>) {
    let Some(mut state) = world.get_resource_mut::<OutlinerWindowState>() else {
        return;
    };
    // Consume the origin even for a no-op panel click. Otherwise it suppresses
    // the *next* viewport selection instead of the panel action that set it.
    let from_panel = std::mem::take(&mut state.selection_from_panel);
    let requested = std::mem::take(&mut state.reveal_requested);
    if from_panel && !requested {
        state.last_selection = selected;
        state.pending_reveal = None;
        return;
    }
    if state.last_selection == selected && !requested {
        return;
    }
    state.selection_anchor = None;
    let previous: HashSet<u64> = state.last_selection.iter().copied().collect();
    let focus = selected
        .iter()
        .find(|id| !previous.contains(id))
        .or_else(|| selected.first())
        .copied();

    let index_of: HashMap<u64, usize> = nodes
        .iter()
        .enumerate()
        .map(|(index, node)| (node.node_id, index))
        .collect();
    let mut expand: Vec<u64> = Vec::new();
    for node_id in &selected {
        let Some(&index) = index_of.get(node_id) else {
            continue;
        };
        let mut cursor = nodes[index].parent;
        while let Some(parent) = cursor {
            expand.push(nodes[parent].node_id);
            cursor = nodes[parent].parent;
        }
    }

    let mut state = world.resource_mut::<OutlinerWindowState>();
    for node_id in expand {
        state.collapsed.remove(&node_id);
    }
    state.pending_reveal = focus;
    state.last_selection = selected;
}

/// Flatten a nested [`OutlineEntry`] into the panel arena, returning its index.
/// Children are pushed before the parent so arena indices stay valid.
fn flatten_entry(world: &World, entry: &OutlineEntry, nodes: &mut Vec<OutlinerNode>) -> usize {
    let children: Vec<usize> = entry
        .children
        .iter()
        .map(|child| flatten_entry(world, child, nodes))
        .collect();
    nodes.push(OutlinerNode {
        node_id: entry.node_id,
        select_entity: (!super::object_locks::entity_locked(world, entry.entity)
            && !world
                .get_resource::<crate::plugins::layers::LayerRegistry>()
                .is_some_and(|_| entity_on_locked_layer(world, entry.entity)))
        .then_some(entry.entity),
        label: world
            .get::<GeneratedOccurrencePart>(entry.entity)
            .and_then(|part| {
                world
                    .try_definitions()
                    .and_then(|registry| registry.get(&part.definition_id))
            })
            .map(|definition| definition.name.clone())
            .unwrap_or_else(|| entry.label.clone()),
        kind: entry.kind,
        is_linked_model: matches!(entry.kind, OutlinerKind::Group)
            && world
                .get::<GroupMembers>(entry.entity)
                .and_then(|members| members.linked_model.as_ref())
                .is_some(),
        visibility_id: entry.element_id.filter(|_| {
            world
                .get::<crate::plugins::layers::LayerVisibilityExempt>(entry.entity)
                .is_none()
        }),
        explicitly_hidden: entry.element_id.is_some_and(|id| {
            world
                .get_resource::<crate::plugins::layers::ObjectVisibility>()
                .is_some_and(|state| state.hidden.contains(&ElementId(id)))
        }),
        effectively_hidden: crate::plugins::layers::entity_document_hidden(world, entry.entity),
        explicitly_locked: entry.element_id.is_some_and(|id| {
            world
                .get_resource::<super::object_locks::ObjectLocks>()
                .is_some_and(|state| state.locked.contains(&ElementId(id)))
        }),
        effectively_locked: super::object_locks::entity_locked(world, entry.entity),
        children,
        parent: None,
        edit_context: OutlinerEditContext::default(),
    });
    nodes.len() - 1
}

/// Build the model's aggregation tree as a nested forest of [`OutlineEntry`]
/// roots — the single source of truth shared by the Outliner panel and the
/// model-api `outline_tree` tool.
pub fn collect_outline_forest(world: &mut World) -> Vec<OutlineEntry> {
    // --- Phase A: structural data via mutable queries ---
    let mut entity_by_eid: HashMap<u64, Entity> = HashMap::new();
    let mut all_eids: Vec<(u64, Entity)> = Vec::new();
    {
        let mut query = world.query::<(Entity, &ElementId)>();
        for (entity, element_id) in query.iter(world) {
            entity_by_eid.insert(element_id.0, entity);
            all_eids.push((element_id.0, entity));
        }
    }

    let mut group_members: HashMap<u64, (String, Vec<u64>)> = HashMap::new();
    let mut member_set: HashSet<u64> = HashSet::new();
    {
        let mut query = world.query::<(&ElementId, &GroupMembers)>();
        for (element_id, members) in query.iter(world) {
            let member_ids: Vec<u64> = members.member_ids.iter().map(|id| id.0).collect();
            for id in &member_ids {
                member_set.insert(*id);
            }
            group_members.insert(element_id.0, (members.name.clone(), member_ids));
        }
    }

    let mut occurrence_set: HashSet<u64> = HashSet::new();
    {
        let mut query = world.query_filtered::<&ElementId, With<OccurrenceIdentity>>();
        for element_id in query.iter(world) {
            occurrence_set.insert(element_id.0);
        }
    }

    // A semantic assembly and its geometry-bearing physical group are two
    // authored facets of one user-facing aggregate. Present the physical group
    // row (which has bounds and can be selected/edited), not a duplicate leaf
    // for the semantic owner.
    let represented_assembly_set: HashSet<u64> = semantic_assembly_physical_group_links(world)
        .into_keys()
        .map(|element_id| element_id.0)
        .collect();

    // Relations are connectivity, not aggregation — keep them out of the tree.
    let mut relation_set: HashSet<u64> = HashSet::new();
    {
        let mut query = world.query_filtered::<&ElementId, With<SemanticRelation>>();
        for element_id in query.iter(world) {
            relation_set.insert(element_id.0);
        }
    }

    let mut parts_by_owner: HashMap<u64, Vec<(Entity, String)>> = HashMap::new();
    {
        let mut query = world.query::<(Entity, &GeneratedOccurrencePart)>();
        for (entity, part) in query.iter(world) {
            if entity_by_eid.contains_key(&part.owner.0) {
                parts_by_owner
                    .entry(part.owner.0)
                    .or_default()
                    .push((entity, part.slot_path.clone()));
            }
        }
        for parts in parts_by_owner.values_mut() {
            parts.sort_by(|a, b| a.1.cmp(&b.1));
        }
    }

    // --- Phase B: display labels via the lightweight metadata path ---
    let mut labels: HashMap<u64, String> = HashMap::new();
    {
        let registry = world.resource::<CapabilityRegistry>();
        for (eid, entity) in &all_eids {
            if let Ok(entity_ref) = world.get_entity(*entity) {
                let entity_ref: EntityRef = entity_ref;
                if let Some(label) = registry.display_label(&entity_ref, world) {
                    if !label.is_empty() {
                        labels.insert(*eid, label);
                    }
                }
            }
        }
    }

    // Metadata badge only, assembled once with the cached outliner forest.
    // No geometry/material mutation and no per-frame traversal.
    let (_, provisional) = crate::plugins::provisional_refinement::continuation::summary(world);
    for item in provisional.iter().filter(|v| v["state"] == "waiting") {
        for id in item["occurrence_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_u64())
        {
            if let Some(label) = labels.get_mut(&id) {
                *label = format!(
                    "[Provisional · {}] {}",
                    item["actual_component_state"]
                        .as_str()
                        .unwrap_or("Undeclared"),
                    label
                );
            }
        }
    }

    // --- Assemble the nested forest ---
    let ctx = BuildContext {
        entity_by_eid: &entity_by_eid,
        group_members: &group_members,
        occurrence_set: &occurrence_set,
        parts_by_owner: &parts_by_owner,
        labels: &labels,
    };

    let mut visited: HashSet<u64> = HashSet::new();
    let mut root_eids: Vec<u64> = all_eids
        .iter()
        .map(|(eid, _)| *eid)
        .filter(|eid| {
            !member_set.contains(eid)
                && !relation_set.contains(eid)
                && !represented_assembly_set.contains(eid)
        })
        .collect();
    root_eids.sort_by_key(|a| ctx.label_for(*a));

    let mut roots: Vec<OutlineEntry> = Vec::new();
    for eid in root_eids {
        if visited.contains(&eid) {
            continue;
        }
        roots.push(build_entry(&ctx, eid, &mut visited));
    }
    roots
}

struct BuildContext<'a> {
    entity_by_eid: &'a HashMap<u64, Entity>,
    group_members: &'a HashMap<u64, (String, Vec<u64>)>,
    occurrence_set: &'a HashSet<u64>,
    parts_by_owner: &'a HashMap<u64, Vec<(Entity, String)>>,
    labels: &'a HashMap<u64, String>,
}

impl BuildContext<'_> {
    fn label_for(&self, eid: u64) -> String {
        if let Some(label) = self.labels.get(&eid) {
            return label.clone();
        }
        if let Some((name, _)) = self.group_members.get(&eid) {
            if !name.is_empty() {
                return name.clone();
            }
        }
        format!("#{eid}")
    }
}

/// Recursively materialise the nested [`OutlineEntry`] for `eid` and its
/// children. `visited` prevents infinite recursion on (malformed) cyclic
/// group membership and stops an element appearing under two parents.
fn build_entry(ctx: &BuildContext, eid: u64, visited: &mut HashSet<u64>) -> OutlineEntry {
    visited.insert(eid);
    let entity = ctx.entity_by_eid[&eid];

    let mut children = Vec::new();

    if let Some((_, member_ids)) = ctx.group_members.get(&eid) {
        let mut members: Vec<u64> = member_ids
            .iter()
            .copied()
            .filter(|m| ctx.entity_by_eid.contains_key(m) && !visited.contains(m))
            .collect();
        members.sort_by_key(|a| ctx.label_for(*a));
        for member in members {
            if visited.contains(&member) {
                continue;
            }
            children.push(build_entry(ctx, member, visited));
        }
    }

    if let Some(parts) = ctx.parts_by_owner.get(&eid) {
        for (part_entity, label) in parts {
            children.push(OutlineEntry {
                node_id: part_node_id(eid, label),
                element_id: None,
                entity: *part_entity,
                label: label.clone(),
                kind: OutlinerKind::Part,
                children: Vec::new(),
            });
        }
    }

    let kind = if ctx.group_members.contains_key(&eid) {
        OutlinerKind::Group
    } else if ctx.occurrence_set.contains(&eid) {
        OutlinerKind::Occurrence
    } else {
        OutlinerKind::Leaf
    };

    OutlineEntry {
        node_id: eid,
        element_id: Some(eid),
        entity,
        label: ctx.label_for(eid),
        kind,
        children,
    }
}

fn part_node_id(owner: u64, slot: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    "generated_part".hash(&mut hasher);
    owner.hash(&mut hasher);
    slot.hash(&mut hasher);
    hasher.finish()
}

/// Stable lowercase tag for [`OutlinerKind`], used in the MCP JSON.
fn kind_str(kind: OutlinerKind) -> &'static str {
    match kind {
        OutlinerKind::Group => "group",
        OutlinerKind::Occurrence => "occurrence",
        OutlinerKind::Part => "part",
        OutlinerKind::Leaf => "leaf",
    }
}

/// Serialise the model's aggregation tree for the model-api `outline_tree`
/// tool. Shares [`collect_outline_forest`] with the panel so the UI and API
/// can never disagree about the model's structure.
pub fn outline_tree_json(world: &mut World) -> Value {
    fn entry_json(world: &World, entry: &OutlineEntry) -> Value {
        let explicitly_locked = entry.element_id.is_some_and(|id| {
            world
                .get_resource::<super::object_locks::ObjectLocks>()
                .is_some_and(|state| state.locked.contains(&ElementId(id)))
        });
        serde_json::json!({
            "element_id": entry.element_id,
            "label": entry.label,
            "kind": kind_str(entry.kind),
            "locked": super::object_locks::entity_locked(world, entry.entity),
            "explicitly_locked": explicitly_locked,
            "children": entry.children.iter().map(|entry| entry_json(world, entry)).collect::<Vec<_>>(),
        })
    }
    let roots = collect_outline_forest(world);
    serde_json::json!({
        "roots": roots.iter().map(|entry| entry_json(world, entry)).collect::<Vec<_>>(),
    })
}

/// Render the Outliner window. Returns a pending selection action if a row was
/// clicked this frame.
pub fn draw_outliner_window(
    ctx: &egui::Context,
    state: &mut OutlinerWindowState,
    tree: &OutlinerTree,
    selected: &HashSet<Entity>,
    pending_commands: &mut PendingCommandInvocations,
    command_registry: &CommandRegistry,
) -> Option<OutlinerSelectAction> {
    if !state.visible {
        return None;
    }

    let mut action: Option<OutlinerSelectAction> = None;
    let mut open = state.visible;
    egui::Window::new("Outliner")
        .id(egui::Id::new("talos_outliner_window"))
        .default_width(OUTLINER_DEFAULT_WIDTH)
        .default_height(OUTLINER_DEFAULT_HEIGHT)
        .resizable(true)
        .open(&mut open)
        .show(ctx, |ui| {
            if tree.roots.is_empty() {
                ui.weak("The model is empty.");
                return;
            }
            // Rows are expanded by default, so a real model opens as hundreds of
            // rows. Without a way to fold the tree, finding an assembly means
            // scrolling past every generated part in the model.
            ui.horizontal(|ui| {
                if ui.small_button("Collapse All").clicked() {
                    state.collapsed = tree
                        .nodes
                        .iter()
                        .filter(|node| !node.children.is_empty())
                        .map(|node| node.node_id)
                        .collect();
                }
                if ui.small_button("Expand All").clicked() {
                    state.collapsed.clear();
                }
            });
            let can_group = can_group_selection(tree, selected);
            if ui
                .add_enabled(can_group, egui::Button::new("Group Selected").small())
                .on_disabled_hover_text("Select two or more editable objects under the same parent")
                .clicked()
            {
                queue_command_invocation_resource(
                    pending_commands,
                    "modeling.group".to_string(),
                    serde_json::json!({}),
                );
            }
            ui.small("Shift-click: sibling range · Ctrl/Cmd-click: toggle");
            ui.small("Checked = shown");
            ui.separator();
            let visible_rows = collect_visible_outliner_rows(tree, state);
            // A selection made outside the panel is only communicated if the row
            // is on screen. Ancestors were expanded during the build, so the row
            // is in `visible_rows` and its offset is exact.
            let reveal_offset = state.pending_reveal.take().and_then(|node_id| {
                visible_rows
                    .iter()
                    .position(|(index, _)| tree.nodes[*index].node_id == node_id)
                    .map(|row| row as f32 * (OUTLINER_ROW_HEIGHT + ui.spacing().item_spacing.y))
            });
            let mut scroll_area = egui::ScrollArea::vertical().auto_shrink([false, false]);
            if let Some(offset) = reveal_offset {
                scroll_area = scroll_area.vertical_scroll_offset(offset);
            }
            scroll_area.show_rows(
                ui,
                OUTLINER_ROW_HEIGHT,
                visible_rows.len(),
                |ui, row_range| {
                    for row_index in row_range {
                        let (node_index, depth) = visible_rows[row_index];
                        render_outliner_row(
                            ui,
                            node_index,
                            tree,
                            state,
                            selected,
                            pending_commands,
                            command_registry,
                            &mut action,
                            depth,
                        );
                    }
                },
            );
        });
    state.visible = open;
    if action.is_some() {
        state.selection_from_panel = true;
    }
    action
}

fn collect_visible_outliner_rows(
    tree: &OutlinerTree,
    state: &OutlinerWindowState,
) -> Vec<(usize, usize)> {
    let mut rows = Vec::with_capacity(tree.nodes.len().min(256));
    for &root in &tree.roots {
        push_visible_outliner_row(tree, state, root, 0, &mut rows);
    }
    rows
}

fn push_visible_outliner_row(
    tree: &OutlinerTree,
    state: &OutlinerWindowState,
    idx: usize,
    depth: usize,
    rows: &mut Vec<(usize, usize)>,
) {
    let Some(node) = tree.nodes.get(idx) else {
        return;
    };
    rows.push((idx, depth));
    if node.children.is_empty() || state.collapsed.contains(&node.node_id) {
        return;
    }
    for &child in &node.children {
        push_visible_outliner_row(tree, state, child, depth + 1, rows);
    }
}

fn render_outliner_row(
    ui: &mut egui::Ui,
    idx: usize,
    tree: &OutlinerTree,
    state: &mut OutlinerWindowState,
    selected: &HashSet<Entity>,
    pending_commands: &mut PendingCommandInvocations,
    command_registry: &CommandRegistry,
    action: &mut Option<OutlinerSelectAction>,
    depth: usize,
) {
    let node = &tree.nodes[idx];
    let has_children = !node.children.is_empty();
    let node_id = node.node_id;
    let expanded = has_children && !state.collapsed.contains(&node_id);

    ui.push_id(node_id, |ui| {
        ui.horizontal(|ui| {
            ui.set_min_height(OUTLINER_ROW_HEIGHT);
            if let Some(id) = node.visibility_id {
                let mut shown = !node.explicitly_hidden;
                let response =
                    ui.checkbox(&mut shown, "")
                        .on_hover_text(if node.explicitly_hidden {
                            "Show this object (hidden parents and layers still apply)"
                        } else if node.effectively_hidden {
                            "Hidden by a parent or layer; this object's own visibility is on"
                        } else {
                            "Hide this object and its contents"
                        });
                if response.changed() {
                    queue_command_invocation_resource(
                        pending_commands,
                        "view.set_object_visibility".to_string(),
                        serde_json::json!({"element_ids": [id], "visible": shown}),
                    );
                }
            } else {
                ui.add_space(20.0);
            }
            if let Some(id) = node.visibility_id {
                let inherited = node.effectively_locked && !node.explicitly_locked;
                let icon = interaction::padlock_image(ui, node.effectively_locked);
                let tooltip = if inherited {
                    "Locked by a parent group; unlock that group first"
                } else if node.explicitly_locked {
                    "Unlock this object (parent locks still apply)"
                } else {
                    "Lock this object and its contents against viewport interaction"
                };
                let response = ui
                    .add_enabled(!inherited, egui::Button::image(icon).small().frame(false))
                    .on_hover_text(tooltip)
                    .on_disabled_hover_text(tooltip);
                if response.clicked() {
                    queue_command_invocation_resource(
                        pending_commands,
                        "view.set_object_locked".to_string(),
                        serde_json::json!({"element_ids":[id],"locked":!node.explicitly_locked}),
                    );
                }
            }
            ui.add_space(depth as f32 * OUTLINER_INDENT_PER_DEPTH);

            if has_children {
                if draw_disclosure_triangle(ui, expanded) {
                    if expanded {
                        state.collapsed.insert(node_id);
                    } else {
                        state.collapsed.remove(&node_id);
                    }
                }
            } else {
                ui.add_space(OUTLINER_TOGGLE_WIDTH);
            }

            let is_selected = node
                .select_entity
                .is_some_and(|select_entity| selected.contains(&select_entity));
            let mut text = egui::RichText::new(format!("{} {}", kind_glyph(node.kind), node.label));
            // The group being edited is *where you are*, which is a different fact
            // from what is selected — give it its own weight rather than reusing the
            // selection highlight and making the two indistinguishable.
            match node.edit_context {
                OutlinerEditContext::Active => {
                    text = text.strong().color(ui.visuals().hyperlink_color);
                }
                OutlinerEditContext::Ancestor => {
                    text = text.color(ui.visuals().weak_text_color());
                }
                OutlinerEditContext::Outside => {}
            }
            if node.effectively_hidden {
                text = text.color(ui.visuals().weak_text_color());
            }
            let response = ui.selectable_label(is_selected, text);
            if response.clicked() {
                *action = row_selection_action(tree, state, idx, ui.input(|i| i.modifiers));
            }
            // A context click on an existing selection must preserve the range.
            if response.clicked_by(egui::PointerButton::Secondary) && !is_selected {
                *action = row_selection_action(tree, state, idx, egui::Modifiers::NONE);
            }
            response.context_menu(|ui| {
                draw_row_context_menu(ui, node, tree, selected, pending_commands, command_registry);
            });
        });
    });
}

/// Paint a small disclosure triangle as a frameless clickable widget. Painted
/// (rather than a glyph) so it never depends on font coverage. Returns whether
/// it was clicked.
fn draw_disclosure_triangle(ui: &mut egui::Ui, expanded: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(OUTLINER_TOGGLE_WIDTH, 14.0),
        egui::Sense::click(),
    );
    let color = if response.hovered() {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    let center = rect.center();
    let points = if expanded {
        vec![
            center + egui::vec2(-4.0, -2.0),
            center + egui::vec2(4.0, -2.0),
            center + egui::vec2(0.0, 4.0),
        ]
    } else {
        vec![
            center + egui::vec2(-2.0, -4.0),
            center + egui::vec2(4.0, 0.0),
            center + egui::vec2(-2.0, 4.0),
        ]
    };
    ui.painter().add(egui::Shape::convex_polygon(
        points,
        color,
        egui::Stroke::NONE,
    ));
    response.clicked()
}

/// Row glyphs. Drawn from geometric shapes rather than ASCII stand-ins like
/// `[]` and `<>`, which read as tofu next to the rest of the icon-led chrome,
/// and chosen so group / occurrence / part / leaf stay distinguishable at a
/// glance and in a single font weight.
fn kind_glyph(kind: OutlinerKind) -> &'static str {
    match kind {
        OutlinerKind::Group => "\u{25a3}", // ▣ filled square in square
        OutlinerKind::Occurrence => "\u{25c8}", // ◈ diamond in diamond
        OutlinerKind::Part => "\u{2022}",  // • bullet
        OutlinerKind::Leaf => "\u{25ab}",  // ▫ small hollow square
    }
}

/// Apply an outliner click to the ECS selection set, mirroring viewport
/// selection semantics (exclusive by default, toggle when additive).
pub fn apply_outliner_selection(
    commands: &mut Commands,
    current: &HashSet<Entity>,
    action: OutlinerSelectAction,
) {
    let OutlinerSelectAction {
        target,
        additive,
        range,
    } = action;
    let toggle = additive && range.is_none();
    let targets: HashSet<Entity> = range.unwrap_or_else(|| vec![target]).into_iter().collect();
    commands.queue(move |world: &mut World| {
        if let Some(part) = world.get::<GeneratedOccurrencePart>(target).cloned() {
            let already_entered = world
                .get_resource::<OccurrenceEditContext>()
                .is_some_and(|context| context.stack.last() == Some(&part.owner));
            if !already_entered {
                if let Some(owner) =
                    crate::plugins::commands::find_entity_by_element_id(world, part.owner)
                {
                    world.init_resource::<GroupEditContext>();
                    world.init_resource::<OccurrenceEditContext>();
                    crate::plugins::selection::enter_edit_context_for_entity(world, owner);
                }
            }
        }
    });
    if !additive {
        for entity in current {
            if !targets.contains(entity) {
                commands.entity(*entity).remove::<Selected>();
            }
        }
    }
    for target in targets {
        if toggle && current.contains(&target) {
            commands.entity(target).remove::<Selected>();
        } else {
            commands.entity(target).insert(Selected);
        }
    }
}

#[cfg(test)]
mod tests {
    mod interaction_tests {
        include!("outliner_interaction_tests.rs");
    }
    use super::*;
    use crate::plugins::modeling::{
        assembly::SemanticRelation,
        definition::DefinitionId,
        group::{GroupEditContext, GroupFrame},
        occurrence::{GeneratedOccurrencePart, OccurrenceIdentity},
    };
    use serde_json::json;

    fn node_for(tree: &OutlinerTree, eid: u64) -> Option<&OutlinerNode> {
        tree.nodes.iter().find(|node| node.node_id == eid)
    }

    fn build(world: &mut World) -> OutlinerTree {
        world.insert_resource(OutlinerWindowState {
            visible: true,
            ..Default::default()
        });
        world.init_resource::<OutlinerTree>();
        world.init_resource::<CapabilityRegistry>();
        build_outliner_tree(world);
        world.resource::<OutlinerTree>().clone()
    }

    #[test]
    fn groups_aggregate_members_and_relations_are_excluded() {
        let mut world = World::new();
        // Group #1 aggregates #2 and #3.
        world.spawn((
            ElementId(1),
            GroupMembers {
                name: "Assembly".to_string(),
                member_ids: vec![ElementId(2), ElementId(3)],
                frame: crate::plugins::modeling::group::GroupFrame::default(),
                linked_model: None,
            },
        ));
        world.spawn(ElementId(2));
        world.spawn(ElementId(3));
        // Standalone root.
        world.spawn(ElementId(4));
        // A relation must never appear as an aggregation node.
        world.spawn((
            ElementId(5),
            SemanticRelation {
                source: ElementId(4),
                target: ElementId(1),
                relation_type: "hosted_on".to_string(),
                parameters: json!({}),
            },
        ));

        let tree = build(&mut world);

        let root_ids: Vec<u64> = tree.roots.iter().map(|i| tree.nodes[*i].node_id).collect();
        assert!(root_ids.contains(&1), "group should be a root");
        assert!(root_ids.contains(&4), "standalone element should be a root");
        assert!(!root_ids.contains(&2), "member must not be a root");
        assert!(!root_ids.contains(&3), "member must not be a root");
        assert!(!root_ids.contains(&5), "relation must be excluded");

        let group = node_for(&tree, 1).expect("group node");
        assert_eq!(group.kind, OutlinerKind::Group);
        assert_eq!(group.label, "Assembly");
        let child_ids: Vec<u64> = group
            .children
            .iter()
            .map(|i| tree.nodes[*i].node_id)
            .collect();
        assert_eq!(child_ids, vec![2, 3]);
    }

    #[test]
    fn occurrences_aggregate_generated_parts() {
        let mut world = World::new();
        let _occ = world
            .spawn((
                ElementId(10),
                OccurrenceIdentity::new(DefinitionId("window".to_string()), 1),
            ))
            .id();
        let generated = world
            .spawn(GeneratedOccurrencePart {
                owner: ElementId(10),
                slot_path: "glazing".to_string(),
                definition_id: DefinitionId("pane".to_string()),
            })
            .id();

        let tree = build(&mut world);

        let occurrence = node_for(&tree, 10).expect("occurrence node");
        assert_eq!(occurrence.kind, OutlinerKind::Occurrence);
        assert_eq!(occurrence.children.len(), 1, "one generated part");
        let part = &tree.nodes[occurrence.children[0]];
        assert_eq!(part.kind, OutlinerKind::Part);
        assert_eq!(part.label, "glazing");
        assert_eq!(part.select_entity, Some(generated));
        let mut queue = bevy::ecs::world::CommandQueue::default();
        apply_outliner_selection(
            &mut Commands::new(&mut queue, &world),
            &HashSet::new(),
            OutlinerSelectAction {
                target: generated,
                additive: false,
                range: None,
            },
        );
        queue.apply(&mut world);
        assert!(world.get::<Selected>(generated).is_some());
        assert_eq!(
            world.resource::<OccurrenceEditContext>().stack,
            vec![ElementId(10)]
        );
    }

    #[test]
    fn member_row_selects_member_at_root() {
        let mut world = World::new();
        let group = world
            .spawn((
                ElementId(1),
                GroupMembers {
                    name: "Assembly".to_string(),
                    member_ids: vec![ElementId(2)],
                    frame: GroupFrame::default(),
                    linked_model: None,
                },
            ))
            .id();
        let child = world.spawn(ElementId(2)).id();

        let tree = build(&mut world);

        let group_node = node_for(&tree, 1).expect("group node");
        let child_node = node_for(&tree, 2).expect("child node");
        assert_eq!(group_node.select_entity, Some(group));
        assert_eq!(child_node.select_entity, Some(child));
        assert_ne!(child_node.select_entity, Some(group));
    }

    #[test]
    fn member_row_selects_member_inside_own_group_edit_context() {
        let mut world = World::new();
        world.insert_resource({
            let mut context = GroupEditContext::default();
            context.enter(ElementId(1));
            context
        });
        world.spawn((
            ElementId(1),
            GroupMembers {
                name: "Assembly".to_string(),
                member_ids: vec![ElementId(2)],
                frame: GroupFrame::default(),
                linked_model: None,
            },
        ));
        let child = world.spawn(ElementId(2)).id();

        let tree = build(&mut world);

        let child_node = node_for(&tree, 2).expect("child node");
        assert_eq!(child_node.select_entity, Some(child));
    }

    /// Double-clicking down the hierarchy in the viewport selects a nested
    /// element. If its branch is collapsed the panel would silently show
    /// nothing, so the build expands the ancestors and queues the scroll.
    #[test]
    fn selection_made_outside_the_panel_expands_ancestors_and_queues_reveal() {
        let mut world = World::new();
        world.spawn((
            ElementId(1),
            GroupMembers {
                name: "House".to_string(),
                member_ids: vec![ElementId(2)],
                frame: GroupFrame::default(),
                linked_model: None,
            },
        ));
        world.spawn((
            ElementId(2),
            GroupMembers {
                name: "Roof".to_string(),
                member_ids: vec![ElementId(3)],
                frame: GroupFrame::default(),
                linked_model: None,
            },
        ));
        let leaf = world.spawn(ElementId(3)).id();
        world.insert_resource(OutlinerWindowState {
            visible: true,
            collapsed: HashSet::from([1, 2]),
            ..Default::default()
        });
        world.init_resource::<OutlinerTree>();
        world.init_resource::<CapabilityRegistry>();
        world.entity_mut(leaf).insert(Selected);

        build_outliner_tree(&mut world);

        let state = world.resource::<OutlinerWindowState>();
        assert!(!state.collapsed.contains(&1), "house expanded");
        assert!(!state.collapsed.contains(&2), "roof expanded");
        assert_eq!(state.pending_reveal, Some(3), "leaf queued for scroll");
        assert_eq!(state.last_selection, vec![3]);
    }

    /// Clicking a row inside the panel must not scroll the list — the row is
    /// already on screen, and moving it yanks the tree out from under the
    /// cursor between clicks.
    #[test]
    fn selection_made_by_clicking_a_row_does_not_scroll_the_panel() {
        let mut world = World::new();
        world.spawn((
            ElementId(1),
            GroupMembers {
                name: "House".to_string(),
                member_ids: vec![ElementId(2)],
                frame: GroupFrame::default(),
                linked_model: None,
            },
        ));
        let child = world.spawn(ElementId(2)).id();
        world.insert_resource(OutlinerWindowState {
            visible: true,
            selection_from_panel: true,
            ..Default::default()
        });
        world.init_resource::<OutlinerTree>();
        world.init_resource::<CapabilityRegistry>();
        world.entity_mut(child).insert(Selected);

        build_outliner_tree(&mut world);

        let state = world.resource::<OutlinerWindowState>();
        assert_eq!(state.pending_reveal, None, "panel click must not scroll");
        assert!(!state.selection_from_panel, "flag consumed");
        assert_eq!(state.last_selection, vec![2], "selection still tracked");
    }

    /// Re-revealing every frame would fight the user's own scrolling and
    /// re-expand branches they deliberately collapsed.
    #[test]
    fn unchanged_selection_does_not_re_reveal() {
        let mut world = World::new();
        let leaf = world.spawn(ElementId(3)).id();
        world.insert_resource(OutlinerWindowState {
            visible: true,
            ..Default::default()
        });
        world.init_resource::<OutlinerTree>();
        world.init_resource::<CapabilityRegistry>();
        world.entity_mut(leaf).insert(Selected);

        build_outliner_tree(&mut world);
        world.resource_mut::<OutlinerWindowState>().pending_reveal = None;
        world
            .resource_mut::<OutlinerWindowState>()
            .collapsed
            .insert(3);
        build_outliner_tree(&mut world);

        let state = world.resource::<OutlinerWindowState>();
        assert_eq!(state.pending_reveal, None, "no second reveal");
        assert!(state.collapsed.contains(&3), "user's collapse respected");
    }

    #[test]
    fn no_op_panel_click_does_not_suppress_next_external_selection() {
        let mut world = World::new();
        let first = world.spawn((ElementId(1), Selected)).id();
        let second = world.spawn(ElementId(2)).id();
        build(&mut world);
        world.resource_mut::<OutlinerWindowState>().pending_reveal = None;
        world
            .resource_mut::<OutlinerWindowState>()
            .selection_from_panel = true;
        build_outliner_tree(&mut world); // clicked the already-selected row
        world.entity_mut(first).remove::<Selected>();
        world.entity_mut(second).insert(Selected);
        build_outliner_tree(&mut world);
        assert_eq!(
            world.resource::<OutlinerWindowState>().pending_reveal,
            Some(2)
        );
    }

    #[test]
    fn reopening_panel_and_reclicking_selection_reveal_folded_ancestors() {
        let mut world = World::new();
        world.spawn((
            ElementId(1),
            GroupMembers {
                name: "Parent".into(),
                member_ids: vec![ElementId(2)],
                frame: default(),
                linked_model: None,
            },
        ));
        world.spawn((ElementId(2), Selected));
        build(&mut world);
        world
            .resource_mut::<OutlinerWindowState>()
            .collapsed
            .insert(1);
        request_selection_reveal(&mut world);
        build_outliner_tree(&mut world);
        assert!(!world
            .resource::<OutlinerWindowState>()
            .collapsed
            .contains(&1));
        world
            .resource_mut::<OutlinerWindowState>()
            .collapsed
            .insert(1);
        world.resource_mut::<OutlinerWindowState>().visible = false;
        build_outliner_tree(&mut world);
        world.resource_mut::<OutlinerWindowState>().visible = true;
        build_outliner_tree(&mut world);
        assert!(!world
            .resource::<OutlinerWindowState>()
            .collapsed
            .contains(&1));
        assert_eq!(
            world.resource::<OutlinerWindowState>().pending_reveal,
            Some(2)
        );
    }

    #[test]
    fn additive_selection_reveals_the_new_row_and_face_editing_reveals_its_object() {
        let mut world = World::new();
        world.spawn((ElementId(1), Selected));
        let second = world.spawn(ElementId(2)).id();
        build(&mut world);
        world.entity_mut(second).insert(Selected);
        build_outliner_tree(&mut world);
        assert_eq!(
            world.resource::<OutlinerWindowState>().pending_reveal,
            Some(2)
        );
        for id in [1, 2] {
            let entity =
                crate::plugins::commands::find_entity_by_element_id_readonly(&world, ElementId(id))
                    .unwrap();
            world.entity_mut(entity).remove::<Selected>();
        }
        let mut face = crate::plugins::face_edit::FaceEditContext::default();
        face.enter(second, ElementId(2));
        world.insert_resource(face);
        build_outliner_tree(&mut world);
        assert_eq!(
            world.resource::<OutlinerWindowState>().pending_reveal,
            Some(2)
        );
        assert_eq!(
            node_for(world.resource::<OutlinerTree>(), 2)
                .unwrap()
                .edit_context,
            OutlinerEditContext::Active
        );
    }

    #[test]
    fn egui_draw_reveals_a_selected_row_beyond_the_virtualized_first_page() {
        let mut world = World::new();
        for id in 1..=300 {
            world.spawn((
                ElementId(id),
                GroupMembers {
                    name: format!("Group {id:03}"),
                    member_ids: vec![],
                    frame: default(),
                    linked_model: None,
                },
            ));
        }
        let tree = build(&mut world);
        let target = tree.nodes.last().unwrap();
        let target_id = target.node_id;
        let label = target.label.clone();
        let selected = HashSet::from([target.select_entity.unwrap()]);
        let mut state = world.resource::<OutlinerWindowState>().clone();
        let ctx = egui::Context::default();
        let mut pending = PendingCommandInvocations::default();
        let registry = CommandRegistry::default();
        // Prime the window geometry before requesting the scroll, as in the app.
        for _ in 0..2 {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 600.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    draw_outliner_window(
                        ui.ctx(),
                        &mut state,
                        &tree,
                        &selected,
                        &mut pending,
                        &registry,
                    );
                },
            )
            .drop_without_applying_deltas();
        }
        state.pending_reveal = Some(target_id);
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                ..Default::default()
            },
            |ui| {
                draw_outliner_window(
                    ui.ctx(),
                    &mut state,
                    &tree,
                    &selected,
                    &mut pending,
                    &registry,
                );
            },
        );
        assert!(
            output.shapes.iter().any(|shape| match &shape.shape {
                egui::epaint::Shape::Text(text) =>
                    text.galley.job.text.contains(&label)
                        && shape.clip_rect.intersects(text.visual_bounding_rect()),
                _ => false,
            }),
            "the actual egui draw must include the revealed row inside the scroll clip"
        );
        assert_eq!(state.pending_reveal, None);
        output.drop_without_applying_deltas();
    }

    /// The entered group is a different fact from the selection, and the tree is
    /// where the user's position in the hierarchy should be readable.
    #[test]
    fn entered_group_and_its_ancestors_are_marked() {
        let mut world = World::new();
        world.spawn((
            ElementId(1),
            GroupMembers {
                name: "House".to_string(),
                member_ids: vec![ElementId(2)],
                frame: GroupFrame::default(),
                linked_model: None,
            },
        ));
        world.spawn((
            ElementId(2),
            GroupMembers {
                name: "Roof".to_string(),
                member_ids: vec![ElementId(3)],
                frame: GroupFrame::default(),
                linked_model: None,
            },
        ));
        world.spawn(ElementId(3));
        world.insert_resource({
            let mut context = GroupEditContext::default();
            context.enter(ElementId(1));
            context.enter(ElementId(2));
            context
        });

        let tree = build(&mut world);

        assert_eq!(
            node_for(&tree, 2).unwrap().edit_context,
            OutlinerEditContext::Active
        );
        assert_eq!(
            node_for(&tree, 1).unwrap().edit_context,
            OutlinerEditContext::Ancestor
        );
        assert_eq!(
            node_for(&tree, 3).unwrap().edit_context,
            OutlinerEditContext::Outside
        );
    }

    #[test]
    fn entering_a_collapsed_aggregate_reveals_it_without_a_selected_child() {
        let mut world = World::new();
        world.spawn((
            ElementId(1),
            GroupMembers {
                name: "Outer".into(),
                member_ids: vec![ElementId(2)],
                frame: default(),
                linked_model: None,
            },
        ));
        world.spawn((
            ElementId(2),
            GroupMembers {
                name: "Inner".into(),
                member_ids: vec![],
                frame: default(),
                linked_model: None,
            },
        ));
        build(&mut world);
        world
            .resource_mut::<OutlinerWindowState>()
            .collapsed
            .insert(1);
        let mut context = GroupEditContext::default();
        context.enter(ElementId(1));
        context.enter(ElementId(2));
        world.insert_resource(context);
        build_outliner_tree(&mut world);
        assert!(!world
            .resource::<OutlinerWindowState>()
            .collapsed
            .contains(&1));
        assert_eq!(
            world.resource::<OutlinerWindowState>().pending_reveal,
            Some(2)
        );
    }

    #[test]
    fn hidden_panel_yields_empty_tree() {
        let mut world = World::new();
        world.spawn(ElementId(1));
        world.insert_resource(OutlinerWindowState::default());
        world.init_resource::<OutlinerTree>();
        world.init_resource::<CapabilityRegistry>();
        build_outliner_tree(&mut world);
        assert!(world.resource::<OutlinerTree>().roots.is_empty());
    }

    #[test]
    fn toggle_command_flips_visibility() {
        let mut world = World::new();
        world.init_resource::<OutlinerWindowState>();
        execute_toggle_outliner(&mut world, &Value::Null).unwrap();
        assert!(world.resource::<OutlinerWindowState>().visible);
        execute_toggle_outliner(&mut world, &Value::Null).unwrap();
        assert!(!world.resource::<OutlinerWindowState>().visible);
    }

    #[test]
    fn outline_tree_json_nests_group_members() {
        let mut world = World::new();
        world.init_resource::<CapabilityRegistry>();
        world.spawn((
            ElementId(1),
            GroupMembers {
                name: "Assembly".to_string(),
                member_ids: vec![ElementId(2), ElementId(3)],
                frame: crate::plugins::modeling::group::GroupFrame::default(),
                linked_model: None,
            },
        ));
        world.spawn(ElementId(2));
        world.spawn(ElementId(3));

        let json = outline_tree_json(&mut world);
        let roots = json["roots"].as_array().expect("roots array");
        assert_eq!(roots.len(), 1, "group is the only root");
        let group = &roots[0];
        assert_eq!(group["element_id"], json!(1));
        assert_eq!(group["kind"], json!("group"));
        assert_eq!(group["label"], json!("Assembly"));
        let children = group["children"].as_array().expect("children array");
        let child_ids: Vec<u64> = children
            .iter()
            .map(|c| c["element_id"].as_u64().unwrap())
            .collect();
        assert_eq!(child_ids, vec![2, 3]);
        assert!(children.iter().all(|c| c["kind"] == json!("leaf")));
    }
}
