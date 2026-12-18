//! [`DraftingPlugin`] — Bevy plugin that registers the drafting capability,
//! the `DimensionAnnotationFactory` authored-entity factory, the one Drafting
//! workspace transition/inspection commands, style commands, and the
//! persistence sync system.
//!
//! Follows the pattern established by `dimension_line.rs` but for the new
//! dimension type. Runs alongside the legacy plugin; legacy dims are
//! independently persisted under `dimension_annotations` while new dims go
//! under `drafting_annotations`.

use std::collections::HashMap;

use bevy::prelude::*;
use serde_json::Value;

use crate::{
    capability_registry::CapabilityRegistryAppExt,
    plugins::{
        command_registry::{
            CommandCategory, CommandDescriptor, CommandRegistryAppExt, CommandResult,
        },
        document_properties::DocumentProperties,
        drawing_export::DRAFTING_CAPABILITY_ID as DRAWING_EXPORT_CAPABILITY_ID,
        identity::ElementId,
    },
};

use super::{
    annotation::{
        DimensionAnnotationFactory, DimensionAnnotationNode, DimensionAnnotationSnapshot,
    },
    draft::{DraftFactory, DraftSyncState},
    style::DimensionStyleRegistry,
    visibility::DraftingVisibility,
};

/// Capability ID the drafting plugin's commands attach to. Re-exports the
/// existing id registered by `drawing_export.rs` so dimension authoring and
/// vector export share the "2D Drafting" workbench. The plugin does NOT
/// register its own capability descriptor to avoid the double-registration
/// panic in `CapabilityRegistry`.
pub const DRAFTING_CAPABILITY_ID: &str = DRAWING_EXPORT_CAPABILITY_ID;

/// Domain_defaults key under which drafting annotations persist. Distinct from
/// the legacy `dimension_annotations` key used by `dimension_line.rs`.
pub const DRAFTING_ANNOTATIONS_KEY: &str = "drafting_annotations";

pub struct DraftingPlugin;

#[derive(Resource, Default)]
struct DraftingAnnotationSyncState {
    last_serialized: Option<Value>,
}

impl Plugin for DraftingPlugin {
    fn build(&self, app: &mut App) {
        super::guidance::register_guidance(app);
        app.init_resource::<DimensionStyleRegistry>()
            .init_resource::<DraftingVisibility>()
            .init_resource::<super::workspace::DraftingWorkspaceState>()
            .init_resource::<super::plan_cut::PlanCutState>()
            .init_resource::<DraftingAnnotationSyncState>()
            .init_resource::<DraftSyncState>()
            .init_resource::<super::policy::DraftPolicyRegistry>()
            .register_authored_entity_factory(DimensionAnnotationFactory)
            .register_authored_entity_factory(DraftFactory)
            // The "drafting" capability descriptor is owned by
            // drawing_export.rs. This plugin attaches commands to that same
            // capability rather than registering a duplicate, which would
            // panic at startup.
            .register_toggle_command(
                CommandDescriptor {
                    id: "drafting.toggle".to_string(),
                    label: "Floor Plan Mode".to_string(),
                    description: "Enter or exit Floor Plan mode using the unified Drafting workspace"
                        .to_string(),
                    category: CommandCategory::View,
                    parameters: Some(serde_json::json!({
                        "type": "object",
                        "properties": {
                            "enabled": {
                                "type": "boolean",
                                "description": "Set Drafting active or inactive. Omit to toggle."
                            }
                        },
                        "additionalProperties": false
                    })),
                    default_shortcut: None,
                    icon: Some("icon.dimensions".to_string()),
                    hint: Some(
                        "Toggle the orthographic black-on-white Floor Plan workspace".to_string(),
                    ),
                    requires_selection: false,
                    show_in_menu: true,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                super::workspace::execute_toggle_drafting_workspace,
                super::workspace::drafting_workspace_active,
            )
            .register_command(
                CommandDescriptor {
                    id: "drafting.set_plan_level".to_string(),
                    label: "Show Plan Level".to_string(),
                    description: "Show one plan level (storey) in Floor Plan mode: the view is bounded just below that level's floor and cut at its cut height (default 1.2 m) above it. drafting.inspect lists the levels under plan_cut.levels.".to_string(),
                    category: CommandCategory::View,
                    parameters: Some(serde_json::json!({
                        "type": "object",
                        "properties": {
                            "level": {
                                "type": ["string", "null"],
                                "description": "Level key from plan_cut.levels. null shows the lowest level."
                            }
                        },
                        "additionalProperties": false
                    })),
                    default_shortcut: None,
                    icon: None,
                    hint: Some("Choose which storey the floor plan shows".to_string()),
                    requires_selection: false,
                    show_in_menu: false,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                super::plan_cut::execute_set_plan_level,
            )
            .register_command(
                CommandDescriptor {
                    id: "drafting.list_stencil".to_string(),
                    label: "List Floor Plan Stencil".to_string(),
                    description: "List the Definitions (document and loaded libraries) that carry a plan symbol and can be placed on a floor plan: furniture, appliances, fixtures. Each item gives definition_id, library_id, category, and whether it is a 3D object with a plan symbol or 2D only. Place one with drafting.place_stencil_item.".to_string(),
                    category: CommandCategory::View,
                    parameters: Some(serde_json::json!({
                        "type": "object",
                        "properties": {
                            "query": {"type": "string", "description": "Match name, category or id."},
                            "category": {"type": "string"}
                        },
                        "additionalProperties": false
                    })),
                    default_shortcut: None,
                    icon: None,
                    hint: Some("List furniture and fixtures with floor plan symbols".to_string()),
                    requires_selection: false,
                    show_in_menu: false,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                super::stencil::execute_list_stencil,
            )
            .register_command(
                CommandDescriptor {
                    id: "drafting.place_stencil_item".to_string(),
                    label: "Place Stencil Item".to_string(),
                    description: "Place a stencil item (from drafting.list_stencil) at plan position at:[x, z] metres, standing on the floor of the plan level Floor Plan mode shows (ground outside the mode), turned yaw_deg about the vertical, with optional parameter overrides. Creates an ordinary occurrence through modeling.instantiate_definition; undoable.".to_string(),
                    category: CommandCategory::Create,
                    parameters: Some(serde_json::json!({
                        "type": "object",
                        "properties": {
                            "definition_id": {"type": "string"},
                            "library_id": {"type": ["string", "null"]},
                            "at": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2},
                            "overrides": {"type": ["object", "null"], "description": "Parameter values for this item, such as width, depth or a door's leaf_type and swing."},
                            "label": {"type": ["string", "null"]},
                            "yaw_deg": {"type": "number", "default": 0}
                        },
                        "required": ["definition_id", "at"],
                        "additionalProperties": false
                    })),
                    default_shortcut: None,
                    icon: None,
                    hint: Some("Place furniture or a fixture on the floor plan".to_string()),
                    requires_selection: false,
                    show_in_menu: false,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                super::stencil::execute_place_stencil_item,
            )
            .register_command(
                CommandDescriptor {
                    id: "drafting.flip_plan_symbol".to_string(),
                    label: "Flip Plan Symbol".to_string(),
                    description: "Mirror the plan symbol of the selected (or given) occurrences about their footprint centre: axis x flips side to side (e.g. a door's hinge), axis z front to back (e.g. a door's swing). Undoable; the 3D body is unchanged.".to_string(),
                    category: CommandCategory::Edit,
                    parameters: Some(serde_json::json!({
                        "type": "object",
                        "properties": {
                            "axis": {"type": "string", "enum": ["x", "z"], "default": "x"},
                            "element_ids": {"type": "array", "items": {"type": "integer"}, "description": "Occurrences to flip; defaults to the selection."}
                        },
                        "additionalProperties": false
                    })),
                    default_shortcut: None,
                    icon: None,
                    hint: Some("Flip the floor plan symbol (door hinge or swing side)".to_string()),
                    requires_selection: false,
                    show_in_menu: true,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                super::plan_symbols::execute_flip_plan_symbol,
            )
            .register_command(
                CommandDescriptor {
                    id: "drafting.set_plan_cut".to_string(),
                    label: "Set Floor Plan Cut".to_string(),
                    description: "Set the horizontal plan cut used while Floor Plan mode shows a plan view. Everything above the cut is hidden; cut geometry is drawn as section. The cut is session presentation state, never a model element.".to_string(),
                    category: CommandCategory::View,
                    parameters: Some(serde_json::json!({
                        "type": "object",
                        "properties": {
                            "elevation_m": {
                                "type": ["number", "null"],
                                "description": "World elevation (Y, metres) of the cut. null returns to the active level's default (its floor plus 1.2 m)."
                            },
                            "enabled": {
                                "type": "boolean",
                                "description": "false shows the uncut model in Floor Plan mode."
                            }
                        },
                        "additionalProperties": false
                    })),
                    default_shortcut: None,
                    icon: None,
                    hint: Some("Choose the plan cut height".to_string()),
                    requires_selection: false,
                    show_in_menu: false,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                super::plan_cut::execute_set_plan_cut,
            )
            .register_command(
                CommandDescriptor {
                    id: "drafting.inspect".to_string(),
                    label: "Inspect Drafting".to_string(),
                    description: "Inspect the authoritative Drafting workspace state".to_string(),
                    category: CommandCategory::View,
                    parameters: None,
                    default_shortcut: None,
                    icon: None,
                    hint: None,
                    requires_selection: false,
                    show_in_menu: false,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                super::workspace::execute_inspect_drafting_workspace,
            )
            .register_command(
                CommandDescriptor {
                    id: "drafting.create_draft".to_string(),
                    label: "Create Draft".to_string(),
                    description: "Create and select a durable Draft metadata container. Members remain referenced authored entities; no geometry is copied.".to_string(),
                    category: CommandCategory::Create,
                    parameters: Some(serde_json::json!({
                        "type": "object",
                        "properties": {
                            "name": {"type": "string", "default": "Draft"},
                            "origin": {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3},
                            "normal": {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3},
                            "tangent": {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3},
                            "scale_denominator": {"type": "number", "exclusiveMinimum": 0, "default": 50},
                            "paper_width_mm": {"type": "number", "exclusiveMinimum": 0, "default": 297},
                            "paper_height_mm": {"type": "number", "exclusiveMinimum": 0, "default": 210},
                            "margin_mm": {"type": "number", "minimum": 0, "default": 10},
                            "default_layer": {"type": "string", "default": "Default"},
                            "default_dimension_style": {"type": "string", "default": "architectural_metric"},
                            "members": {"type": "array", "items": {"type": "integer", "minimum": 0}, "default": []},
                            "policy_id": {"type": "string", "description": "Registered Draft policy giving model-bearing strokes meaning (see drafting.list_model_intents). The plane is then derived from policy_scope."},
                            "policy_scope": {"description": "Policy-defined scope, e.g. the referenced level."}
                        },
                        "additionalProperties": false
                    })),
                    default_shortcut: None,
                    icon: None,
                    hint: Some("Create the semantic container for one drawing".to_string()),
                    requires_selection: false,
                    show_in_menu: true,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                super::draft::execute_create_draft,
            )
            .register_command(
                CommandDescriptor {
                    id: "drafting.select_draft".to_string(),
                    label: "Select Draft".to_string(),
                    description: "Select the Draft consumed by the one Drafting workspace and DrawingScene pipeline.".to_string(),
                    category: CommandCategory::View,
                    parameters: Some(serde_json::json!({
                        "type": "object",
                        "required": ["draft_id"],
                        "properties": {"draft_id": {"type": "integer", "minimum": 0}},
                        "additionalProperties": false
                    })),
                    default_shortcut: None,
                    icon: None,
                    hint: None,
                    requires_selection: false,
                    show_in_menu: false,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                super::draft::execute_select_draft,
            )
            .register_command(
                CommandDescriptor {
                    id: "drafting.update_membership".to_string(),
                    label: "Update Draft Membership".to_string(),
                    description: "Add, remove, or replace stable authored-entity references in a Draft without taking geometry ownership.".to_string(),
                    category: CommandCategory::Edit,
                    parameters: Some(serde_json::json!({
                        "type": "object",
                        "required": ["member_ids"],
                        "properties": {
                            "draft_id": {"type": "integer", "minimum": 0, "description": "Omit to use the active Draft"},
                            "mode": {"type": "string", "enum": ["add", "remove", "replace"], "default": "add"},
                            "member_ids": {"type": "array", "items": {"type": "integer", "minimum": 0}}
                        },
                        "additionalProperties": false
                    })),
                    default_shortcut: None,
                    icon: None,
                    hint: None,
                    requires_selection: false,
                    show_in_menu: false,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                super::draft::execute_update_membership,
            )
            .register_command(
                CommandDescriptor {
                    id: "drafting.preview_model_request".to_string(),
                    label: "Preview Model Request".to_string(),
                    description: "Resolve a typed model-bearing gesture through the Draft's policy into one exact AuthoredEditPlan, or refuse with assumptions/CorpusGap. Never mutates; apply the returned plan_id with apply_edit_plan. The pointer tool consumes the same planner.".to_string(),
                    category: CommandCategory::Edit,
                    parameters: Some(serde_json::json!({
                        "type": "object",
                        "required": ["intent", "shape"],
                        "properties": {
                            "draft_id": {"type": "integer", "minimum": 0, "description": "Omit to use the active Draft"},
                            "intent": {"type": "string", "description": "Intent id from drafting.list_model_intents"},
                            "shape": {"type": "object", "description": "{kind:point,at:[u,v]} | {kind:line,a,b} | {kind:rectangle,a,b} | {kind:polyline,points,closed?} in Draft-plane coordinates"},
                            "parameters": {"type": "object", "description": "Values required by the intent's parameter_schema"}
                        },
                        "additionalProperties": false
                    })),
                    default_shortcut: None,
                    icon: None,
                    hint: None,
                    requires_selection: false,
                    show_in_menu: false,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                super::policy::execute_preview_model_request,
            )
            .register_command(
                CommandDescriptor {
                    id: "drafting.list_model_intents".to_string(),
                    label: "List Model Intents".to_string(),
                    description: "List the typed model intents the active Draft's policy admits, with parameter schemas, and every registered Draft policy.".to_string(),
                    category: CommandCategory::View,
                    parameters: None,
                    default_shortcut: None,
                    icon: None,
                    hint: None,
                    requires_selection: false,
                    show_in_menu: false,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                super::policy::execute_list_model_intents,
            )
            .register_command(
                CommandDescriptor {
                    id: "drafting.inspect_drafts".to_string(),
                    label: "Inspect Drafts".to_string(),
                    description: "Inspect all Drafts, active selection, resolved 3D/2D members, and stale references.".to_string(),
                    category: CommandCategory::View,
                    parameters: None,
                    default_shortcut: None,
                    icon: None,
                    hint: None,
                    requires_selection: false,
                    show_in_menu: false,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                super::draft::execute_inspect_drafts,
            )
            .register_command(
                CommandDescriptor {
                    id: "drafting.set_preset_arch_imperial".to_string(),
                    label: "Arch (imperial)".to_string(),
                    description: "Set architectural imperial as the default drafting style"
                        .to_string(),
                    category: CommandCategory::View,
                    parameters: None,
                    default_shortcut: None,
                    icon: None,
                    hint: None,
                    requires_selection: false,
                    show_in_menu: true,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                |world, _| execute_set_preset(world, "architectural_imperial"),
            )
            .register_command(
                CommandDescriptor {
                    id: "drafting.set_preset_arch_metric".to_string(),
                    label: "Arch (metric)".to_string(),
                    description: "Set architectural metric as the default drafting style"
                        .to_string(),
                    category: CommandCategory::View,
                    parameters: None,
                    default_shortcut: None,
                    icon: None,
                    hint: None,
                    requires_selection: false,
                    show_in_menu: true,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                |world, _| execute_set_preset(world, "architectural_metric"),
            )
            .register_command(
                CommandDescriptor {
                    id: "drafting.set_preset_eng_mm".to_string(),
                    label: "Eng (mm)".to_string(),
                    description: "Set engineering mm as the default drafting style".to_string(),
                    category: CommandCategory::View,
                    parameters: None,
                    default_shortcut: None,
                    icon: None,
                    hint: None,
                    requires_selection: false,
                    show_in_menu: true,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                |world, _| execute_set_preset(world, "engineering_mm"),
            )
            .register_command(
                CommandDescriptor {
                    id: "drafting.set_preset_eng_inch".to_string(),
                    label: "Eng (inch)".to_string(),
                    description: "Set engineering inch as the default drafting style".to_string(),
                    category: CommandCategory::View,
                    parameters: None,
                    default_shortcut: None,
                    icon: None,
                    hint: None,
                    requires_selection: false,
                    show_in_menu: true,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                |world, _| execute_set_preset(world, "engineering_inch"),
            )
            // Legacy `dimension_line` entities are first-class annotations
            // consumed directly by the DrawingScene; they are never copied
            // into a second `drafting_dimension` entity (that duplicate had
            // an unrelated offset and doubled every dimension).
            .add_systems(
                Update,
                (sync_drafting_annotations, super::draft::sync_drafts).chain(),
            )
            .add_systems(
                Update,
                super::workspace::enforce_drafting_workspace_invariants,
            )
            .add_systems(
                Update,
                super::workspace::enforce_active_draft_camera_alignment
                    .after(crate::plugins::camera::CameraViewUpdateSet),
            )
            .add_systems(
                Update,
                super::plan_cut::sync_plan_cut_plane
                    .after(super::workspace::sync_active_draft_plane_on_change),
            );
        app.add_systems(
            Update,
            super::workspace::sync_active_draft_plane_on_change.after(super::draft::sync_drafts),
        );
        super::plan_symbols::register_plan_symbols(app);
        app.init_resource::<super::stencil::StencilCache>()
            .init_resource::<super::stencil::StencilPanelState>()
            .add_systems(
                Update,
                (
                    super::stencil::refresh_stencil_cache
                        .run_if(super::stencil::stencil_panel_shown),
                    super::stencil::resolve_stencil_drop,
                ),
            );
        super::primitive::register_draft_primitive_support(app);
        app.add_plugins(super::primitive_tool::DraftPrimitiveToolPlugin);
        app.add_plugins(super::model_tool::DraftModelToolPlugin);
    }
}

fn execute_set_preset(world: &mut World, preset: &str) -> Result<CommandResult, String> {
    let mut registry = world.resource_mut::<DimensionStyleRegistry>();
    if registry.get(preset).is_none() {
        return Err(format!("style '{preset}' not registered"));
    }
    registry.set_default(preset);
    Ok(CommandResult::empty())
}

/// A replaced document must replay metadata even when its bytes are unchanged.
pub(crate) fn reset_metadata_sync(world: &mut World) {
    world.insert_resource(DraftingAnnotationSyncState::default());
}

/// Bidirectional sync between ECS entities (`ElementId` + `DimensionAnnotationNode`)
/// and `DocumentProperties.domain_defaults[DRAFTING_ANNOTATIONS_KEY]`.
/// Mirrors the pattern in `dimension_line.rs::sync_dimension_annotations`.
pub(crate) fn sync_drafting_annotations(world: &mut World) {
    world.init_resource::<DraftingAnnotationSyncState>();
    // DocumentProperties is owned by the persistence/document_state plugins;
    // during early boot before those init, skip quietly.
    if !world.contains_resource::<DocumentProperties>() {
        return;
    }
    let saved = {
        let doc_props = world.resource::<DocumentProperties>();
        doc_props
            .domain_defaults
            .get(DRAFTING_ANNOTATIONS_KEY)
            .cloned()
    };
    let saved_changed = {
        let sync_state = world.resource::<DraftingAnnotationSyncState>();
        saved != sync_state.last_serialized
    };

    if saved_changed {
        match saved.as_ref() {
            Some(value) => {
                let Some(snapshots) = deserialize_annotations(value) else {
                    world
                        .resource_mut::<DraftingAnnotationSyncState>()
                        .last_serialized = saved.clone();
                    return;
                };
                apply_annotations_to_world(world, &snapshots);
            }
            None => apply_annotations_to_world(world, &[]),
        }
        world
            .resource_mut::<DraftingAnnotationSyncState>()
            .last_serialized = saved.clone();
    }

    let serialized = serialize_annotations_from_world(world);
    {
        let mut doc_props = world.resource_mut::<DocumentProperties>();
        match &serialized {
            Some(value) => {
                if doc_props.domain_defaults.get(DRAFTING_ANNOTATIONS_KEY) != Some(value) {
                    doc_props
                        .domain_defaults
                        .insert(DRAFTING_ANNOTATIONS_KEY.to_string(), value.clone());
                }
            }
            None => {
                doc_props.domain_defaults.remove(DRAFTING_ANNOTATIONS_KEY);
            }
        }
    }
    world
        .resource_mut::<DraftingAnnotationSyncState>()
        .last_serialized = serialized;
}

fn serialize_annotations_from_world(world: &mut World) -> Option<Value> {
    let mut query = world.query::<(&ElementId, &DimensionAnnotationNode)>();
    let mut snapshots: Vec<DimensionAnnotationSnapshot> = query
        .iter(world)
        .map(|(element_id, node)| DimensionAnnotationSnapshot {
            element_id: *element_id,
            kind: node.kind.clone(),
            a: node.a,
            b: node.b,
            offset: node.offset,
            style_name: node.style_name.clone(),
            text_override: node.text_override.clone(),
            visible: node.visible,
        })
        .collect();
    if snapshots.is_empty() {
        return None;
    }
    snapshots.sort_by_key(|s| s.element_id.0);
    serde_json::to_value(snapshots).ok()
}

fn deserialize_annotations(value: &Value) -> Option<Vec<DimensionAnnotationSnapshot>> {
    let mut snapshots: Vec<DimensionAnnotationSnapshot> =
        serde_json::from_value(value.clone()).ok()?;
    snapshots.sort_by_key(|s| s.element_id.0);
    Some(snapshots)
}

fn apply_annotations_to_world(world: &mut World, snapshots: &[DimensionAnnotationSnapshot]) {
    let mut existing_query = world.query::<(Entity, &ElementId, &DimensionAnnotationNode)>();
    let mut existing = existing_query
        .iter(world)
        .map(|(entity, element_id, node)| (element_id.0, (entity, node.clone())))
        .collect::<HashMap<_, _>>();

    for snapshot in snapshots {
        let node = DimensionAnnotationNode {
            kind: snapshot.kind.clone(),
            a: snapshot.a,
            b: snapshot.b,
            offset: snapshot.offset,
            style_name: snapshot.style_name.clone(),
            text_override: snapshot.text_override.clone(),
            visible: snapshot.visible,
        };
        if let Some((entity, existing_node)) = existing.remove(&snapshot.element_id.0) {
            if existing_node != node {
                world.entity_mut(entity).insert(node);
            }
        } else {
            world.spawn((snapshot.element_id, node));
        }
    }

    for (_, (entity, _)) in existing {
        let _ = world.despawn(entity);
    }
}

/// Query helper: collect (node, ElementId) pairs for all currently-visible
/// drafting annotations, honouring both the per-annotation `visible` flag and
/// the global `DraftingVisibility` resource.
pub fn visible_annotations(world: &World) -> Vec<(ElementId, DimensionAnnotationNode)> {
    let visibility = world
        .get_resource::<DraftingVisibility>()
        .cloned()
        .unwrap_or_default();
    let Some(mut query) = world.try_query::<(&ElementId, &DimensionAnnotationNode)>() else {
        return Vec::new();
    };
    query
        .iter(world)
        .filter(|(_, node)| node.visible)
        .filter(|(_, node)| visibility.is_visible(&node.style_name, node.kind.tag()))
        .map(|(id, node)| (*id, node.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::{command_registry::CommandRegistry, drafting::kind::DimensionKind};

    #[test]
    fn sync_writes_and_reads_back() {
        let mut app = App::new();
        app.init_resource::<DocumentProperties>()
            .init_resource::<DraftingAnnotationSyncState>()
            .init_resource::<crate::plugins::identity::ElementIdAllocator>()
            .init_resource::<DimensionStyleRegistry>()
            .init_resource::<DraftingVisibility>();

        let element_id = ElementId(1);
        app.world_mut().spawn((
            element_id,
            DimensionAnnotationNode {
                kind: DimensionKind::Linear { direction: Vec3::X },
                a: Vec3::ZERO,
                b: Vec3::new(4.572, 0.0, 0.0),
                offset: Vec3::new(0.0, 0.5, 0.0),
                style_name: "architectural_imperial".into(),
                text_override: None,
                visible: true,
            },
        ));

        // Run the sync system once.
        app.add_systems(Update, sync_drafting_annotations);
        app.update();

        let props = app.world().resource::<DocumentProperties>();
        let stored = props
            .domain_defaults
            .get(DRAFTING_ANNOTATIONS_KEY)
            .expect("persisted");
        assert!(stored.is_array());
    }

    /// Regression (zuukqmpv run 1): one UI Dimension gesture produced both a
    /// `dimension_line` and a `drafting_dimension` whose offset pointed out of
    /// the plan plane. A dimension is exactly one entity.
    #[test]
    fn one_dimension_gesture_creates_exactly_one_entity() {
        use crate::{
            capability_registry::CapabilityRegistry,
            plugins::{
                commands::{CommandPlugin, CreateEntityCommand},
                dimension_line::{sync_dimension_annotations, DimensionLineSnapshot},
                history::HistoryPlugin,
                identity::ElementIdAllocator,
            },
        };
        let mut app = App::new();
        app.add_plugins((
            bevy::state::app::StatesPlugin,
            HistoryPlugin,
            CommandPlugin,
            DraftingPlugin,
        ))
        .init_state::<crate::plugins::tools::ActiveTool>()
        .insert_resource(ElementIdAllocator::default())
        .init_resource::<CapabilityRegistry>()
        .init_resource::<DocumentProperties>()
        .add_systems(Update, sync_dimension_annotations);
        app.world_mut().write_message(CreateEntityCommand {
            snapshot: DimensionLineSnapshot {
                element_id: ElementId(9),
                start: Vec3::ZERO,
                end: Vec3::new(2.0, 0.0, 0.0),
                line_point: Vec3::new(1.0, 0.0, 0.5),
                extension: 0.1,
                visible: true,
                label: None,
                display_unit: None,
                precision: None,
            }
            .into(),
        });
        for _ in 0..4 {
            app.update();
        }
        let world = app.world_mut();
        let legacy = world
            .query::<&crate::plugins::dimension_line::DimensionLineNode>()
            .iter(world)
            .count();
        let unified = world
            .query::<&DimensionAnnotationNode>()
            .iter(world)
            .count();
        assert_eq!(
            (legacy, unified),
            (1, 0),
            "the gesture must not be mirrored into a second dimension entity"
        );
    }

    #[test]
    fn draft_commands_publish_typed_agent_schemas() {
        let mut app = App::new();
        app.add_plugins(DraftingPlugin);
        let registry = app.world().resource::<CommandRegistry>();
        let floor_plan_mode = registry
            .get("drafting.toggle")
            .expect("Floor Plan mode command must be registered");
        assert_eq!(floor_plan_mode.label, "Floor Plan Mode");
        assert!(floor_plan_mode.show_in_menu);
        for id in [
            "drafting.create_draft",
            "drafting.select_draft",
            "drafting.update_membership",
            "drafting.inspect_drafts",
            "drafting.create_line",
            "drafting.create_polyline",
            "drafting.create_rectangle",
            "drafting.create_circle",
            "drafting.create_text",
            "drafting.inspect_primitives",
        ] {
            let descriptor = registry.get(id).unwrap_or_else(|| panic!("missing {id}"));
            assert_eq!(
                descriptor.capability_id.as_deref(),
                Some(DRAFTING_CAPABILITY_ID)
            );
            if !id.starts_with("drafting.inspect") {
                assert!(descriptor.parameters.is_some(), "{id} needs a typed schema");
            }
            if id.starts_with("drafting.create_") && id != "drafting.create_draft" {
                assert!(descriptor.activates_tool.is_some(), "{id} needs a UI tool");
            }
        }
        assert!(registry.duplicate_ids().is_empty());
    }
}
