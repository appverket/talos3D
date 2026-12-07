#[cfg(feature = "model-api")]
use crate::plugins::modeling::{
    definition::DefinitionLookup, definition_assets::DefinitionWorldExt,
};
use crate::time::{SystemTime, UNIX_EPOCH};
#[cfg(feature = "model-api")]
pub mod concept_tools;
#[cfg(feature = "model-api")]
pub(crate) mod document_dispatch;
#[cfg(feature = "model-api")]
pub(crate) mod geometry_measurement;
#[cfg(feature = "model-api")]
mod recipe_history;
#[cfg(feature = "model-api")]
pub mod semantic_reference_tools;

#[cfg(all(test, feature = "model-api"))]
use crate::plugins::history::apply_pending_history_commands;
use std::collections::HashMap;
#[cfg(feature = "model-api")]
use std::collections::{BTreeSet, HashSet};

#[cfg(feature = "model-api")]
use bevy::window::PrimaryWindow;
#[cfg(feature = "model-api")]
use bevy::winit::{EventLoopProxy, EventLoopProxyWrapper, WinitSettings, WinitUserEvent};
use bevy::{ecs::world::EntityRef, prelude::*};
use serde::{Deserialize, Serialize};
#[cfg(feature = "model-api")]
use serde_json::json;
use serde_json::Value;

#[cfg(feature = "model-api")]
use crate::authored_entity::AuthoredEntity;
use crate::authored_entity::{BoxedEntity, PropertyValueKind};
use crate::capability_registry::{CapabilityRegistry, SelectableSubobjectRef};
#[cfg(feature = "model-api")]
use crate::capability_registry::{
    FaceId, GeneratedEdgeRef, GeneratedFaceRef, SelectableSubobjectInfo, SubobjectDisplayOverrides,
    SubobjectSelection,
};
#[cfg(feature = "model-api")]
use crate::curation::api::{DraftMaterialSpecRequest, ListMaterialSpecsFilter, MaterialSpecInfo};
use crate::curation::MaterialSpecBody;
#[cfg(feature = "model-api")]
use crate::plugins::agent_skills::{
    AgentSkill, AgentSkillDraftRequest, AgentSkillId, AgentSkillRegistry, AgentSkillSearch,
    AgentSkillSummary,
};
#[cfg(feature = "model-api")]
use crate::plugins::authoring_guidance::{AuthoringGuidance, GuidanceReference};
#[cfg(feature = "model-api")]
use crate::plugins::command_registry::{
    CommandCategory, CommandDescriptor, CommandRegistryAppExt, CommandResult,
};
#[cfg(feature = "model-api")]
use crate::plugins::commands::find_entity_by_element_id_readonly;
#[cfg(feature = "model-api")]
use crate::plugins::hosting_contracts::{
    HostAffectedRegion, HostedInstantiationValidationRequest, HostingCheckId, HostingCheckStatus,
    HostingContractKindId, HostingValidationCheck, HostingValidationRequest,
    HostingValidationResult, HostingValidationStatus, MeasuredValue,
};
use crate::plugins::identity::ElementId;
#[cfg(feature = "model-api")]
use crate::plugins::identity::ElementIdAllocator;
use crate::plugins::materials::MaterialAssignment;
#[cfg(feature = "model-api")]
use crate::plugins::modeling::group::{
    collect_group_members_recursive, compute_group_bounds_from_world, group_frame,
    group_frame_change_snapshots, is_group, GroupFrame, GroupSnapshot,
};
use crate::plugins::modeling::group::{GroupEditContext, GroupMembers};
#[cfg(feature = "model-api")]
use crate::plugins::modeling::occurrence::HostedAnchor;
use crate::plugins::modeling::semantics::{geometry_semantics_for_snapshot, GeometrySemantics};
#[cfg(feature = "model-api")]
use crate::plugins::modeling::subobject_topology::{
    canonical_edge_indices, canonical_half_edge_index, evaluated_subobject_mesh,
    generated_edge_ref_for_half_edge, generated_face_ref_for_entity, resolve_edge_ref,
    resolve_face_ref,
};
#[cfg(feature = "model-api")]
use crate::plugins::render_pipeline::{EdgeDisplayMode, RenderSettings, RenderTonemapping};
#[cfg(feature = "model-api")]
use crate::plugins::transform::{prepare_transform_edit, TransformMode, TransformState};
#[cfg(feature = "model-api")]
use crate::plugins::{
    camera::{
        focus_orbit_camera_on_bounds, perspective_distance_to_orthographic_scale,
        restore_live_camera, CameraProjectionMode, OrbitCamera,
    },
    commands::{
        find_entity_by_element_id, ApplyEntityChangesCommand, BeginCommandGroup,
        CreateEntityCommand, DeleteEntitiesCommand, EndCommandGroup, ResolvedDeleteEntitiesCommand,
    },
    dimension_line::constrained_box_edge_dimension_line_point,
    document_properties::DocumentProperties,
    document_state::DocumentState,
    history::History,
    import::{import_file_now, ImportRegistry, ImporterDescriptor},
    layers::{LayerAssignment, LayerRegistry, LayerState},
    lighting::{
        create_daylight_rig, scene_light_object_exposed, SceneLightNode, SceneLightingSettings,
    },
    materials::{
        normalize_material_textures, MaterialDef, MaterialRegistry, TextureRef, TextureRegistry,
    },
    named_views::NamedViewRegistry,
    persistence::{load_project_from_path, save_project_to_path},
    selection::{retain_selected_entity, Selected},
    toolbar::{
        update_toolbar_layout_entry, ToolbarDock, ToolbarLayoutState, ToolbarRegistry,
        ToolbarSection,
    },
};

#[cfg(feature = "model-api")]
use std::{
    env, fs,
    net::TcpListener as StdTcpListener,
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex},
    thread,
};

#[cfg(feature = "model-api")]
use rmcp::{
    handler::server::{router::tool::ToolRouter, tool::ToolCallContext, wrapper::Parameters},
    model::{
        CallToolRequestParams, CallToolResult, Content, ListToolsResult, PaginatedRequestParams,
        ServerCapabilities, ServerInfo, Tool,
    },
    schemars::JsonSchema,
    service::RequestContext,
    tool, tool_router, ErrorData as McpError, RoleServer, ServerHandler,
};

// The unauthenticated stdio transport exists only in developer builds.
#[cfg(feature = "model-api-dev-hooks")]
use rmcp::{transport, ServiceExt};

#[cfg(all(feature = "model-api", not(target_arch = "wasm32")))]
use rmcp::transport::streamable_http_server::{
    session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
};

#[cfg(feature = "model-api")]
use tokio::sync::oneshot;
#[cfg(feature = "model-api")]
use tokio::time::{sleep, Duration};

#[cfg(feature = "model-api")]
pub struct ModelApiPlugin;

#[cfg(feature = "model-api")]
const CMD_MODEL_API_CREATE_ENTITY: &str = "modeling.create_entity_direct";
#[cfg(feature = "model-api")]
const CMD_MODEL_API_CREATE_BOX: &str = "modeling.create_box_direct";
#[cfg(feature = "model-api")]
const CMD_MODEL_API_DELETE_ENTITIES: &str = "core.delete_entities";
#[cfg(feature = "model-api")]
const CMD_MODEL_API_TRANSFORM_ENTITIES: &str = "modeling.transform_entities";
#[cfg(feature = "model-api")]
const CMD_MODEL_API_SET_ENTITY_PROPERTY: &str = "core.set_entity_property";

#[cfg(feature = "model-api")]
impl Plugin for ModelApiPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<super::provisional_refinement::ProvisionalRefinementPlugin>() {
            app.add_plugins(super::provisional_refinement::ProvisionalRefinementPlugin);
        }

        #[cfg(target_arch = "wasm32")]
        {
            install_browser_model_api(app);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (runtime_info, authentication, http_listener) = match resolve_model_api_runtime() {
                Ok(value) => value,
                Err(error) => {
                    eprintln!("failed to configure model API runtime: {error}");
                    return;
                }
            };
            match crate::plugins::knowledge_cloud::evaluation::from_environment(
                &runtime_info.instance_id,
            ) {
                Ok(Some(connection)) => {
                    app.insert_resource(connection);
                }
                Ok(None) => {}
                Err(error) => {
                    eprintln!("failed to configure evaluation admission: {error}");
                    return;
                }
            }
            let (sender, receiver) = mpsc::channel();
            let request_sender = ModelApiRequestSender::new(sender);
            configure_model_api_update_mode(app);
            app.insert_resource(ModelApiReceiver(Mutex::new(receiver)));
            app.insert_resource(ModelApiWakeHandle(request_sender.clone()));
            app.insert_resource(runtime_info.clone());
            app.insert_resource(authentication.clone());
            app.insert_resource(ModelApiDiscoveryCleanup::new(&runtime_info));
            register_shared_model_api_harness(app);
            // Requests can replace the document. Run at the frame boundary before
            // Update systems queue presentation work for the current entities;
            // World::flush cannot drain other systems' deferred command buffers.
            app.add_systems(First, poll_model_api_requests);
            app.add_systems(
                Startup,
                (
                    install_model_api_wake_proxy,
                    annotate_window_title_with_model_api_instance,
                )
                    .chain(),
            );
            // Load user-installed recipes and passages from disk into their
            // in-memory registries (Change-3 / Change-7). Runs after all
            // domain plugins have populated shipped content so installed assets
            // layer on top.
            app.add_systems(
                Startup,
                (
                    crate::plugins::knowledge_persistence::load_knowledge_on_startup,
                    load_session_recovery_on_startup_system,
                )
                    .chain(),
            );
            let candidate_authentication = ModelApiAuthentication::generate();
            let candidate_token = candidate_authentication
                .redeem_pairing_code(candidate_authentication.pairing_code_for_onboarding())
                .unwrap()
                .to_string();
            app.insert_resource(CandidateRuntimeConnection {
                url: format!(
                    "http://127.0.0.1:{}/mcp/candidate-runtime",
                    runtime_info.http_port
                ),
                bearer_token: candidate_token,
            });
            spawn_model_api_server(
                request_sender,
                runtime_info,
                authentication,
                candidate_authentication,
                http_listener,
            );
        }
    }
}

#[cfg(feature = "model-api")]
fn register_shared_model_api_harness(app: &mut App) {
    app.init_resource::<crate::plugins::knowledge_cloud::evaluation::Observations>();
    crate::plugins::knowledge_cloud::candidate_runtime::register(app);
    // Ensure the Semantic Procedural Session substrate (ADR-051) is
    // installed so `procedural_session.*` tools have resources to
    // operate on. Idempotent — `ProceduralSessionMcpPlugin` adds
    // `ProceduralSessionPlugin` only if not already present.
    app.add_plugins(crate::plugins::procedural_session_mcp::ProceduralSessionMcpPlugin);
    // Ensure the parametric component substrate (ParametricRegistry +
    // ParametricStore) exists so the `parametric.*` tools have resources
    // to operate on. Idempotent — domain plugins populate the registry.
    app.add_plugins(crate::plugins::parametric_mcp::ParametricMcpPlugin);
    // Live UX automation enters through Bevy's input messages, not model
    // mutation APIs, so agents can verify the same viewport paths users
    // exercise with pointer and keyboard input.
    app.add_plugins(crate::plugins::ux_harness::UxHarnessPlugin);
    // Register agent-grade direct mutation primitives as hidden commands.
    // The public low-level MCP mutation tools call these commands and
    // return CommandResult; normal UI surfaces stay on interactive commands.
    register_model_api_primitive_commands(app);
    register_model_api_edit_requests(app.world_mut());
    // Register the Model API tools a session may commit, so `eval`
    // accepts them and commit can route them to real geometry.
    {
        let mut session_tools =
            app.world_mut()
                .resource_mut::<crate::curation::procedural_session::SessionToolRegistry>();
        register_model_api_session_tools(&mut session_tools);
    }
}

#[cfg(feature = "model-api")]
#[derive(Resource, Clone)]
pub(crate) struct BrowserModelApi(pub(crate) server::ModelApiServer);

#[cfg(all(feature = "model-api", target_arch = "wasm32"))]
fn install_browser_model_api(app: &mut App) {
    let (sender, receiver) = mpsc::channel();
    let sender = ModelApiRequestSender::new(sender);
    let server = server::ModelApiServer::for_browser(sender);
    app.insert_resource(ModelApiReceiver(Mutex::new(receiver)))
        .insert_resource(BrowserModelApi(server))
        .insert_resource(ModelApiRuntimeInfo {
            instance_id: format!("browser-{}", js_sys::Date::now() as u64),
            app_name: "Talos3D".into(),
            pid: 0,
            http_host: "browser".into(),
            http_port: 0,
            http_url: "browser://attached-runtime".into(),
            registry_path: String::new(),
            started_at_unix_ms: js_sys::Date::now() as u128,
            requested_port: None,
        });
    register_shared_model_api_harness(app);
    app.add_systems(First, poll_model_api_requests);
    #[cfg(feature = "model-api")]
    app.add_systems(
        Update,
        crate::plugins::curation::browser_flush::flush_browser_outbox,
    );
}

#[cfg(feature = "model-api")]
fn configure_model_api_update_mode(app: &mut App) {
    // MCP requests wake the Bevy event loop explicitly. Use the desktop profile
    // so model-api sessions stay responsive without burning render frames while
    // idle or unfocused.
    app.insert_resource(WinitSettings::desktop_app());
}

#[cfg(feature = "model-api")]
#[derive(Clone)]
pub(super) struct ModelApiRequestSender {
    sender: mpsc::Sender<ModelApiRequest>,
    wake_proxy: Arc<Mutex<Option<EventLoopProxy<WinitUserEvent>>>>,
    #[cfg(test)]
    wake_count: Arc<std::sync::atomic::AtomicUsize>,
}

#[cfg(feature = "model-api")]
impl ModelApiRequestSender {
    fn new(sender: mpsc::Sender<ModelApiRequest>) -> Self {
        Self {
            sender,
            wake_proxy: Arc::new(Mutex::new(None)),
            #[cfg(test)]
            wake_count: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }

    fn set_wake_proxy(&self, proxy: EventLoopProxy<WinitUserEvent>) {
        if let Ok(mut guard) = self.wake_proxy.lock() {
            *guard = Some(proxy);
        }
    }

    fn send(&self, request: ModelApiRequest) -> Result<(), ()> {
        self.sender.send(request).map_err(|_| ())?;
        self.wake();
        Ok(())
    }

    /// Wake the Bevy event loop without enqueueing another model request.
    ///
    /// Most MCP calls need one frame to service their request. A screenshot
    /// needs several: flush UI state, queue the render capture, complete the
    /// GPU readback, and deliver the observer that writes the file. Keep those
    /// frames moving even when the app is unfocused and Winit is in its
    /// minute-long low-power wait mode.
    fn wake(&self) {
        #[cfg(test)]
        self.wake_count
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Ok(guard) = self.wake_proxy.lock() {
            if let Some(proxy) = guard.as_ref() {
                let _ = proxy.send_event(WinitUserEvent::WakeUp);
            }
        }
    }

    #[cfg(test)]
    fn wake_count(&self) -> usize {
        self.wake_count.load(std::sync::atomic::Ordering::Relaxed)
    }
}

#[cfg(feature = "model-api")]
impl std::fmt::Debug for ModelApiRequestSender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelApiRequestSender")
            .field(
                "wake_proxy_installed",
                &self.wake_proxy.lock().is_ok_and(|guard| guard.is_some()),
            )
            .finish()
    }
}

#[cfg(feature = "model-api")]
#[derive(Resource, Clone)]
struct ModelApiWakeHandle(ModelApiRequestSender);

#[cfg(feature = "model-api")]
fn install_model_api_wake_proxy(
    event_loop_proxy: Option<Res<EventLoopProxyWrapper>>,
    wake_handle: Res<ModelApiWakeHandle>,
) {
    if let Some(proxy) = event_loop_proxy {
        wake_handle.0.set_wake_proxy((**proxy).clone());
    }
}

#[cfg(feature = "model-api")]
fn register_model_api_primitive_commands(app: &mut App) {
    fn hidden_command(
        id: &str,
        label: &str,
        description: &str,
        category: CommandCategory,
        parameters: Value,
    ) -> CommandDescriptor {
        CommandDescriptor {
            id: id.to_string(),
            label: label.to_string(),
            description: description.to_string(),
            category,
            parameters: Some(parameters),
            default_shortcut: None,
            icon: None,
            hint: None,
            requires_selection: false,
            show_in_menu: false,
            version: 1,
            activates_tool: None,
            capability_id: Some("model-api".to_string()),
        }
    }

    app.register_command(
        hidden_command(
            CMD_MODEL_API_CREATE_ENTITY,
            "Create Entity Direct",
            "Create an authored entity from a typed JSON payload.",
            CommandCategory::Create,
            json!({
                "type": "object",
                "required": ["type"],
                "additionalProperties": true
            }),
        ),
        execute_model_api_create_entity_command,
    )
    .register_command(
        hidden_command(
            CMD_MODEL_API_CREATE_BOX,
            "Create Box Direct",
            "Create a box from explicit dimensions and transform values.",
            CommandCategory::Create,
            json!({
                "type": "object",
                "properties": {
                    "center": {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3},
                    "centre": {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3},
                    "half_extents": {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3},
                    "size": {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3},
                    "rotation": {"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4}
                }
            }),
        ),
        execute_model_api_create_box_command,
    )
    .register_command(
        hidden_command(
            CMD_MODEL_API_DELETE_ENTITIES,
            "Delete Entities Direct",
            "Delete explicit authored entities by element id.",
            CommandCategory::Edit,
            json!({
                "type": "object",
                "required": ["element_ids"],
                "properties": {
                    "element_ids": {"type": "array", "items": {"type": "integer"}}
                }
            }),
        ),
        execute_model_api_delete_entities_command,
    )
    .register_command(
        hidden_command(
            CMD_MODEL_API_TRANSFORM_ENTITIES,
            "Transform Entities Direct",
            "Apply an explicit move, rotate, or scale operation to authored entities.",
            CommandCategory::Edit,
            json!({
                "type": "object",
                "required": ["element_ids", "operation", "axis", "value"],
                "properties": {
                    "element_ids": {"type": "array", "items": {"type": "integer"}},
                    "operation": {"type": "string"},
                    "axis": {"type": ["string", "null"]},
                    "value": {}
                }
            }),
        ),
        execute_model_api_transform_entities_command,
    )
    .register_command(
        hidden_command(
            CMD_MODEL_API_SET_ENTITY_PROPERTY,
            "Set Entity Property Direct",
            "Set one JSON-authored property on an explicit entity.",
            CommandCategory::Edit,
            json!({
                "type": "object",
                "required": ["element_id", "property_name", "value"],
                "properties": {
                    "element_id": {"type": "integer"},
                    "property_name": {"type": "string"},
                    "value": {}
                }
            }),
        ),
        execute_model_api_set_entity_property_command,
    );
}

#[cfg(any(feature = "model-api", test))]
mod types;
#[cfg(any(feature = "model-api", test))]
pub use types::*;

pub fn get_editing_context(world: &World) -> EditingContextInfo {
    let edit_context = world.resource::<GroupEditContext>();
    let frame = edit_context.active_frame(world);
    let (ex, ey, ez) = frame.rotation.to_euler(bevy::math::EulerRot::XYZ);
    EditingContextInfo {
        frame_is_identity: frame.is_identity(),
        frame_origin: [
            frame.translation.x,
            frame.translation.y,
            frame.translation.z,
        ],
        frame_rotate_euler_deg: [ex.to_degrees(), ey.to_degrees(), ez.to_degrees()],
        is_root: edit_context.is_root(),
        stack: edit_context
            .stack
            .iter()
            .filter_map(|id| {
                let mut q = world.try_query::<EntityRef>().unwrap();
                let entity = q
                    .iter(world)
                    .find(|e| e.get::<ElementId>().copied() == Some(*id))?;
                let name = entity
                    .get::<GroupMembers>()
                    .map(|m| m.name.clone())
                    .unwrap_or_default();
                Some(EditingContextEntry {
                    element_id: id.0,
                    name,
                })
            })
            .collect(),
        breadcrumb: edit_context.breadcrumb(world),
    }
}

pub fn list_entities(world: &World) -> Vec<EntityEntry> {
    let mut entries = Vec::new();
    let registry = world.resource::<CapabilityRegistry>();

    let mut q = world.try_query::<EntityRef>().unwrap();
    for entity_ref in q.iter(world) {
        if let Some(element_id) = entity_ref.get::<ElementId>() {
            if crate::plugins::refinement::is_parked_refinement_entity(world, *element_id) {
                continue;
            }
        }
        let Some(snapshot) = registry.capture_user_facing_snapshot(&entity_ref, world) else {
            continue;
        };

        entries.push(EntityEntry {
            element_id: snapshot.element_id().0,
            entity_type: snapshot.type_name().to_string(),
            label: crate::plugins::entity_labels::snapshot_label(&entity_ref, &snapshot),
        });
    }

    entries.sort_by_key(|entry| entry.element_id);
    entries
}

pub fn get_entity_snapshot(world: &World, element_id: ElementId) -> Option<serde_json::Value> {
    capture_entity_snapshot(world, element_id).map(|snapshot| snapshot.to_json())
}

pub fn get_entity_details(world: &World, element_id: ElementId) -> Option<EntityDetails> {
    let snapshot = capture_entity_snapshot(world, element_id)?;
    Some(entity_details_from_snapshot(world, &snapshot))
}

pub fn get_entities_details(world: &World, element_ids: Vec<u64>) -> EntitiesDetailsResponse {
    let mut details = Vec::with_capacity(element_ids.len());
    let mut missing = Vec::new();

    for raw_id in element_ids {
        match get_entity_details(world, ElementId(raw_id)) {
            Some(entity_details) => details.push(entity_details),
            None => missing.push(raw_id),
        }
    }

    EntitiesDetailsResponse { details, missing }
}

pub fn model_summary(world: &World) -> ModelSummary {
    let summary = world
        .resource::<CapabilityRegistry>()
        .build_model_summary(world);
    ModelSummary {
        entity_counts: summary.entity_counts,
        assembly_counts: summary.assembly_counts,
        relation_counts: summary.relation_counts,
        bounding_box: bounding_box_from_points(&summary.bounding_points),
        metrics: summary.metrics,
    }
}

#[cfg(feature = "model-api")]
pub fn list_toolbars(world: &World) -> Vec<ToolbarDetails> {
    let Some(registry) = world.get_resource::<ToolbarRegistry>() else {
        return Vec::new();
    };
    let Some(layout_state) = world.get_resource::<ToolbarLayoutState>() else {
        return Vec::new();
    };
    toolbar_details_from_resources(registry, layout_state)
}

fn capture_entity_snapshot(
    world: &World,
    element_id: ElementId,
) -> Option<crate::authored_entity::BoxedEntity> {
    let mut q = world.try_query::<EntityRef>().unwrap();
    let entity_ref = q
        .iter(world)
        .find(|entity_ref| entity_ref.get::<ElementId>().copied() == Some(element_id))?;
    if crate::plugins::refinement::is_parked_refinement_entity(world, element_id) {
        return None;
    }
    world
        .resource::<CapabilityRegistry>()
        .capture_snapshot(&entity_ref, world)
}

fn entity_details_from_snapshot(world: &World, snapshot: &BoxedEntity) -> EntityDetails {
    let entity =
        crate::plugins::commands::find_entity_by_element_id_readonly(world, snapshot.element_id())
            .and_then(|id| world.get_entity(id).ok());
    EntityDetails {
        element_id: snapshot.element_id().0,
        entity_type: snapshot.type_name().to_string(),
        label: entity.as_ref().map_or_else(
            || snapshot.label(),
            |entity| crate::plugins::entity_labels::snapshot_label(entity, snapshot),
        ),
        snapshot: snapshot.to_json(),
        geometry_semantics: geometry_semantics_for_snapshot(world, snapshot),
        semantic: semantic_details_for_entity(world, snapshot.element_id()),
        semantic_shadow: semantic_shadow_for_entity(world, snapshot.element_id()),
        design_concept: entity
            .as_ref()
            .and_then(|e| e.get::<crate::semantics::ConceptAssignment>())
            .cloned(),
        published_anchors: entity
            .as_ref()
            .and_then(|e| e.get::<crate::semantics::PublishedAnchors>())
            .map(|p| p.anchors.clone())
            .unwrap_or_default(),
        anchor_bindings: entity
            .as_ref()
            .and_then(|e| e.get::<crate::semantics::SemanticBindings>())
            .map(|b| b.bindings.clone())
            .unwrap_or_default(),
        semantic_references: entity
            .as_ref()
            .and_then(|e| e.get::<crate::semantics::SemanticReferences>())
            .map(|r| r.references.clone())
            .unwrap_or_default(),
        properties: snapshot
            .property_fields()
            .into_iter()
            .map(|field| EntityPropertyDetails {
                name: field.name.to_string(),
                label: field.label.to_string(),
                kind: property_kind_name(&field.kind).to_string(),
                value: field
                    .value
                    .as_ref()
                    .map_or(serde_json::Value::Null, |value| value.to_json()),
                editable: field.editable,
            })
            .collect(),
    }
}

fn semantic_shadow_for_entity(
    world: &World,
    element_id: ElementId,
) -> Option<crate::plugins::semantic_shadow::SemanticShadow> {
    let mut q = world.try_query::<EntityRef>().unwrap();
    q.iter(world)
        .find(|entity_ref| entity_ref.get::<ElementId>().copied() == Some(element_id))?
        .get::<crate::plugins::semantic_shadow::SemanticShadow>()
        .cloned()
}

fn semantic_details_for_entity(
    world: &World,
    element_id: ElementId,
) -> Option<EntitySemanticDetails> {
    use crate::capability_registry::ElementClassAssignment;
    use crate::plugins::refinement::{
        AuthoringProvenance, RefinementStateComponent, SemanticIntent,
    };

    let mut q = world.try_query::<EntityRef>().unwrap();
    let entity_ref = q
        .iter(world)
        .find(|entity_ref| entity_ref.get::<ElementId>().copied() == Some(element_id))?;

    let assignment = entity_ref.get::<ElementClassAssignment>();
    let refinement_state = entity_ref.get::<RefinementStateComponent>();
    let semantic_intent = entity_ref.get::<SemanticIntent>();
    let provenance = entity_ref.get::<AuthoringProvenance>();
    let assembly_memberships = assembly_memberships_of(world, element_id);

    if assignment.is_none()
        && refinement_state.is_none()
        && semantic_intent.is_none()
        && provenance.is_none()
        && assembly_memberships.is_empty()
    {
        return None;
    }

    let semantic_roles = assignment
        .and_then(|assignment| {
            world
                .get_resource::<CapabilityRegistry>()
                .and_then(|registry| registry.element_class_descriptor(&assignment.element_class))
        })
        .map(|descriptor| {
            descriptor
                .semantic_roles
                .iter()
                .map(|role| role.0.clone())
                .collect()
        })
        .unwrap_or_default();

    Some(EntitySemanticDetails {
        element_class: assignment.map(|assignment| assignment.element_class.0.clone()),
        semantic_roles,
        refinement_state: refinement_state.map(|state| state.state.as_str().to_string()),
        parameters: semantic_intent
            .map(|intent| intent.parameters.clone())
            .unwrap_or(serde_json::Value::Null),
        unresolved_decisions: semantic_intent
            .map(|intent| intent.unresolved_decisions.clone())
            .unwrap_or_default(),
        source_refs: semantic_intent
            .map(|intent| intent.source_refs.clone())
            .unwrap_or_default(),
        authoring_rationale: provenance.and_then(|provenance| provenance.rationale.clone()),
        knowledge_revision: provenance.and_then(|provenance| provenance.knowledge_revision.clone()),
        assembly_memberships,
    })
}

/// Roles an entity plays in semantic assemblies. A member's role lives on the
/// assembly, so a reader of the member alone would otherwise not see it.
fn assembly_memberships_of(world: &World, element_id: ElementId) -> Vec<AssemblyMembershipDetails> {
    use crate::plugins::modeling::assembly::SemanticAssembly;
    let Some(mut query) = world.try_query::<(&ElementId, &SemanticAssembly)>() else {
        return Vec::new();
    };
    let mut memberships: Vec<_> = query
        .iter(world)
        .flat_map(|(assembly_id, assembly)| {
            assembly
                .members
                .iter()
                .filter(|member| member.target == element_id)
                .map(|member| AssemblyMembershipDetails {
                    assembly_id: assembly_id.0,
                    assembly_type: assembly.assembly_type.clone(),
                    role: member.role.clone(),
                })
        })
        .collect();
    memberships.sort_by(|a, b| (a.assembly_id, &a.role).cmp(&(b.assembly_id, &b.role)));
    memberships
}

#[cfg(feature = "model-api")]
fn toolbar_details_from_resources(
    registry: &ToolbarRegistry,
    layout_state: &ToolbarLayoutState,
) -> Vec<ToolbarDetails> {
    let mut toolbars = registry
        .toolbars()
        .filter_map(|descriptor| {
            let entry = layout_state.entries.get(&descriptor.id)?;
            Some(ToolbarDetails {
                id: descriptor.id.clone(),
                label: descriptor.label.clone(),
                dock: entry.dock.as_str().to_string(),
                order: entry.order,
                visible: entry.visible,
                sections: descriptor
                    .sections
                    .iter()
                    .map(toolbar_section_details)
                    .collect(),
            })
        })
        .collect::<Vec<_>>();
    toolbars.sort_by(|left, right| {
        left.dock
            .cmp(&right.dock)
            .then(left.order.cmp(&right.order))
            .then(left.label.cmp(&right.label))
    });
    toolbars
}

#[cfg(feature = "model-api")]
fn toolbar_section_details(section: &ToolbarSection) -> ToolbarSectionDetails {
    ToolbarSectionDetails {
        label: section.label.clone(),
        command_ids: section.command_ids.clone(),
    }
}

fn property_kind_name(kind: &PropertyValueKind) -> &'static str {
    match kind {
        PropertyValueKind::Scalar => "scalar",
        PropertyValueKind::Vec2 => "vec2",
        PropertyValueKind::Vec3 => "vec3",
        PropertyValueKind::Text => "text",
    }
}

fn bounding_box_from_points(points: &[Vec3]) -> Option<BoundingBox> {
    let first = points.first().copied()?;
    let (min, max) = points
        .iter()
        .copied()
        .fold((first, first), |(min, max), point| {
            (min.min(point), max.max(point))
        });

    Some(BoundingBox {
        min: [min.x, min.y, min.z],
        max: [max.x, max.y, max.z],
    })
}

#[cfg(feature = "model-api")]
mod request;
#[cfg(all(feature = "model-api", test))]
use request::handle_model_api_request;
#[cfg(feature = "model-api")]
use request::{
    poll_model_api_requests, ApiResult, ModelApiReceiver, ModelApiRequest, ObligationResolution,
    ResolveObligationRequest, ResolveObligationResult,
};

#[cfg(all(feature = "model-api", not(target_arch = "wasm32")))]
#[path = "model_api/transport.rs"]
mod runtime_transport;
#[cfg(all(feature = "model-api", not(target_arch = "wasm32")))]
use runtime_transport::{
    annotate_window_title_with_model_api_instance, resolve_model_api_runtime,
    spawn_model_api_server, ModelApiDiscoveryCleanup,
};

#[cfg(feature = "model-api")]
mod profiles;
#[cfg(feature = "model-api")]
pub use profiles::CapabilityProfile;
#[cfg(feature = "model-api")]
use profiles::{
    default_profile_from_env, profile_allows, profiles_containing, SessionProfileState,
};

#[cfg(feature = "model-api")]
mod guidance_delivery;
#[cfg(feature = "model-api")]
mod guidance_relevance;
#[cfg(feature = "model-api")]
mod guidance_session;
#[cfg(feature = "model-api")]
use guidance_delivery::{
    resource_digest, DeliveredGuidance, GuidanceDeliveryKind, GuidanceDeliveryRequest,
    GuidanceDeliveryStore, GuidanceResource,
};
#[cfg(feature = "model-api")]
pub use guidance_relevance::{GuidanceTaskContext, OptionalReason};
#[cfg(feature = "model-api")]
use guidance_session::{
    card_key, hook_tool_name, skill_key, GuidanceCompletionRequest, GuidancePreflightRequest,
    GuidanceSessionStore, GuidanceStateRequest, GUIDANCE_KEY,
};
#[cfg(feature = "model-api")]
pub use guidance_session::{
    AgentGuidanceState, GuidanceNextAction, GuidanceObligation, GuidancePhase, LifecycleHookEvent,
    LifecycleHookProjection,
};

#[cfg(feature = "model-api")]
mod server;
#[cfg(feature = "model-api")]
pub use server::*;

#[cfg(feature = "model-api")]
use crate::plugins::drafting::authoring::{
    active_drafting_frame, authoring_delta_to_world, authoring_rotation_axis,
};

#[cfg(feature = "model-api")]
fn handle_enter_group(world: &mut World, element_id: u64) -> Result<EditingContextInfo, String> {
    let eid = ElementId(element_id);
    // Verify the entity is a group
    let mut q = world.try_query::<EntityRef>().unwrap();
    let is_group = q
        .iter(world)
        .any(|e| e.get::<ElementId>().copied() == Some(eid) && e.get::<GroupMembers>().is_some());
    if !is_group {
        return Err(format!("Entity {element_id} is not a group"));
    }
    let mut edit_context = world.resource::<GroupEditContext>().clone();
    edit_context.enter(eid);
    world.insert_resource(edit_context);
    Ok(get_editing_context(world))
}

#[cfg(feature = "model-api")]
fn handle_exit_group(world: &mut World) -> Result<EditingContextInfo, String> {
    let mut edit_context = world.resource::<GroupEditContext>().clone();
    edit_context.exit();
    world.insert_resource(edit_context);
    Ok(get_editing_context(world))
}

#[cfg(feature = "model-api")]
fn handle_list_group_members(
    world: &World,
    element_id: u64,
) -> Result<Vec<GroupMemberEntry>, String> {
    let eid = ElementId(element_id);
    let mut q = world.try_query::<EntityRef>().unwrap();
    let members = q
        .iter(world)
        .find(|e| e.get::<ElementId>().copied() == Some(eid))
        .and_then(|e| e.get::<GroupMembers>().cloned())
        .ok_or_else(|| format!("Entity {element_id} is not a group"))?;

    let registry = world.resource::<CapabilityRegistry>();
    let entries: Vec<GroupMemberEntry> = members
        .member_ids
        .iter()
        .filter_map(|member_id| {
            let mut q = world.try_query::<EntityRef>().unwrap();
            let entity_ref = q
                .iter(world)
                .find(|e| e.get::<ElementId>().copied() == Some(*member_id))?;
            let snapshot = registry.capture_snapshot(&entity_ref, world)?;
            Some(GroupMemberEntry {
                element_id: member_id.0,
                entity_type: snapshot.type_name().to_string(),
                label: crate::plugins::entity_labels::snapshot_label(&entity_ref, &snapshot),
                is_group: entity_ref.get::<GroupMembers>().is_some(),
            })
        })
        .collect();
    Ok(entries)
}

// --- Layer Management Handlers ---

#[cfg(feature = "model-api")]
fn handle_list_layers(world: &World) -> Vec<LayerInfo> {
    let registry = world.resource::<LayerRegistry>();
    let state = world.resource::<LayerState>();
    registry
        .sorted_layers()
        .into_iter()
        .map(|def| LayerInfo {
            name: def.name.clone(),
            visible: def.visible,
            locked: def.locked,
            color: def.color,
            active: def.name == state.active_layer,
        })
        .collect()
}

#[cfg(feature = "model-api")]
fn handle_set_layer_visibility(
    world: &mut World,
    name: &str,
    visible: bool,
) -> Result<Vec<LayerInfo>, String> {
    {
        let mut registry = world.resource_mut::<LayerRegistry>();
        let def = registry
            .layers
            .get_mut(name)
            .ok_or_else(|| format!("Layer '{name}' not found"))?;
        def.visible = visible;
    }
    Ok(handle_list_layers(world))
}

#[cfg(feature = "model-api")]
fn handle_set_layer_locked(
    world: &mut World,
    name: &str,
    locked: bool,
) -> Result<Vec<LayerInfo>, String> {
    {
        let mut registry = world.resource_mut::<LayerRegistry>();
        let def = registry
            .layers
            .get_mut(name)
            .ok_or_else(|| format!("Layer '{name}' not found"))?;
        def.locked = locked;
    }
    Ok(handle_list_layers(world))
}

#[cfg(feature = "model-api")]
fn handle_assign_layer(
    world: &mut World,
    element_id: u64,
    layer_name: &str,
) -> Result<Vec<LayerInfo>, String> {
    // Ensure layer exists
    world
        .resource_mut::<LayerRegistry>()
        .ensure_layer(layer_name);

    let entity = find_entity_by_element_id(world, ElementId(element_id))
        .ok_or_else(|| format!("Entity not found: {element_id}"))?;

    // Insert or update LayerAssignment
    world
        .entity_mut(entity)
        .insert(LayerAssignment::new(layer_name));

    Ok(handle_list_layers(world))
}

#[cfg(feature = "model-api")]
fn handle_create_layer(world: &mut World, name: &str) -> Result<Vec<LayerInfo>, String> {
    {
        let mut registry = world.resource_mut::<LayerRegistry>();
        if registry.layers.contains_key(name) {
            return Err(format!("Layer '{name}' already exists"));
        }
        registry.create_layer(name.to_string());
    }
    Ok(handle_list_layers(world))
}

#[cfg(feature = "model-api")]
fn handle_rename_layer(
    world: &mut World,
    old_name: &str,
    new_name: &str,
) -> Result<Vec<LayerInfo>, String> {
    world
        .resource_mut::<LayerRegistry>()
        .rename_layer(old_name, new_name.to_string())?;

    // Re-home every object that referenced the old layer name.
    let to_update: Vec<Entity> = {
        let mut query = world.query::<(Entity, &LayerAssignment)>();
        query
            .iter(world)
            .filter(|(_, assignment)| assignment.layer == old_name)
            .map(|(entity, _)| entity)
            .collect()
    };
    for entity in to_update {
        world
            .entity_mut(entity)
            .insert(LayerAssignment::new(new_name));
    }

    {
        let mut state = world.resource_mut::<LayerState>();
        if state.active_layer == old_name {
            state.active_layer = new_name.to_string();
        }
    }

    Ok(handle_list_layers(world))
}

#[cfg(feature = "model-api")]
fn handle_delete_layer(world: &mut World, name: &str) -> Result<Vec<LayerInfo>, String> {
    // Move any objects on this layer back to Default before removing it, so no
    // assignment dangles to a non-existent layer.
    let to_update: Vec<Entity> = {
        let mut query = world.query::<(Entity, &LayerAssignment)>();
        query
            .iter(world)
            .filter(|(_, assignment)| assignment.layer == name)
            .map(|(entity, _)| entity)
            .collect()
    };

    world.resource_mut::<LayerRegistry>().delete_layer(name)?;

    for entity in to_update {
        world
            .entity_mut(entity)
            .insert(LayerAssignment::default_layer());
    }

    {
        let mut state = world.resource_mut::<LayerState>();
        if state.active_layer == name {
            state.active_layer = crate::plugins::layers::DEFAULT_LAYER_NAME.to_string();
        }
    }

    Ok(handle_list_layers(world))
}

// --- Named View Handlers ---

#[cfg(feature = "model-api")]
fn named_view_orthographic_scale(view: &crate::plugins::named_views::NamedView) -> f32 {
    view.orthographic_scale.unwrap_or_else(|| {
        if view.projection_mode == CameraProjectionMode::Isometric {
            view.radius.max(0.05)
        } else {
            perspective_distance_to_orthographic_scale(view.radius, view.focal_length_mm)
        }
    })
}

#[cfg(feature = "model-api")]
fn camera_projection_name(mode: CameraProjectionMode) -> String {
    match mode {
        CameraProjectionMode::Perspective => "perspective".to_string(),
        CameraProjectionMode::Isometric => "orthographic".to_string(),
    }
}

#[cfg(feature = "model-api")]
fn named_view_info_from_view(view: &crate::plugins::named_views::NamedView) -> NamedViewInfo {
    NamedViewInfo {
        name: view.name.clone(),
        description: view.description.clone(),
        focus: view.focus,
        radius: view.radius,
        orthographic_scale: named_view_orthographic_scale(view),
        yaw: view.yaw,
        pitch: view.pitch,
        projection: camera_projection_name(view.projection_mode),
        focal_length_mm: view.focal_length_mm,
    }
}

#[cfg(feature = "model-api")]
fn projection_mode_from_str(s: &str) -> Result<CameraProjectionMode, String> {
    match s.to_lowercase().as_str() {
        "perspective" => Ok(CameraProjectionMode::Perspective),
        "orthographic" | "isometric" => Ok(CameraProjectionMode::Isometric),
        other => Err(format!(
            "Unknown projection '{other}'. Expected 'perspective' or 'orthographic'."
        )),
    }
}

/// Snapshot of live `OrbitCamera` state we can read without keeping a borrow.
#[cfg(feature = "model-api")]
struct LiveCameraSnapshot {
    focus: bevy::math::Vec3,
    radius: f32,
    orthographic_scale: f32,
    yaw: f32,
    pitch: f32,
    projection_mode: CameraProjectionMode,
    focal_length_mm: f32,
    view_position: Option<bevy::math::Vec3>,
    view_forward: Option<bevy::math::Vec3>,
    view_up: Option<bevy::math::Vec3>,
    view_right: Option<bevy::math::Vec3>,
}

#[cfg(feature = "model-api")]
fn camera_state_info_from_live(snapshot: &LiveCameraSnapshot) -> CameraStateInfo {
    CameraStateInfo {
        focus: snapshot.focus.into(),
        radius: snapshot.radius,
        orthographic_scale: snapshot.orthographic_scale,
        yaw: snapshot.yaw,
        pitch: snapshot.pitch,
        projection: camera_projection_name(snapshot.projection_mode),
        focal_length_mm: snapshot.focal_length_mm,
        view_position: snapshot.view_position.map(Into::into),
        view_forward: snapshot.view_forward.map(Into::into),
        view_up: snapshot.view_up.map(Into::into),
        view_right: snapshot.view_right.map(Into::into),
    }
}

#[cfg(feature = "model-api")]
fn live_camera_snapshot(world: &World) -> LiveCameraSnapshot {
    let mut q = world
        .try_query::<(&OrbitCamera, Option<&Transform>)>()
        .unwrap();
    if let Some((orbit, transform)) = q.iter(world).next() {
        LiveCameraSnapshot {
            focus: orbit.focus,
            radius: orbit.radius,
            orthographic_scale: orbit.orthographic_scale,
            yaw: orbit.yaw,
            pitch: orbit.pitch,
            projection_mode: orbit.projection_mode,
            focal_length_mm: orbit.focal_length_mm,
            view_position: transform.map(|value| value.translation),
            view_forward: transform.map(|value| *value.forward()),
            view_up: transform.map(|value| *value.up()),
            view_right: transform.map(|value| *value.right()),
        }
    } else {
        let default = OrbitCamera::default();
        LiveCameraSnapshot {
            focus: default.focus,
            radius: default.radius,
            orthographic_scale: default.orthographic_scale,
            yaw: default.yaw,
            pitch: default.pitch,
            projection_mode: default.projection_mode,
            focal_length_mm: default.focal_length_mm,
            view_position: None,
            view_forward: None,
            view_up: None,
            view_right: None,
        }
    }
}

/// Build an `OrbitCamera` from optional `CameraParams`, falling back to the live camera state.
#[cfg(feature = "model-api")]
fn orbit_from_camera_params(
    world: &World,
    params: Option<&CameraParams>,
) -> Result<OrbitCamera, String> {
    let live = live_camera_snapshot(world);

    overlay_camera_params(
        OrbitCamera {
            focus: live.focus,
            radius: live.radius,
            orthographic_scale: live.orthographic_scale,
            yaw: live.yaw,
            pitch: live.pitch,
            projection_mode: live.projection_mode,
            focal_length_mm: live.focal_length_mm,
        },
        params,
    )
}

/// Apply only explicitly supplied fields to the caller's chosen camera baseline.
#[cfg(feature = "model-api")]
fn overlay_camera_params(
    base: OrbitCamera,
    params: Option<&CameraParams>,
) -> Result<OrbitCamera, String> {
    let Some(params) = params else {
        return Ok(base);
    };
    Ok(OrbitCamera {
        focus: params
            .focus
            .map(bevy::math::Vec3::from)
            .unwrap_or(base.focus),
        radius: params.radius.unwrap_or(base.radius),
        orthographic_scale: params.orthographic_scale.unwrap_or(base.orthographic_scale),
        yaw: params.yaw.unwrap_or(base.yaw),
        pitch: params.pitch.unwrap_or(base.pitch),
        projection_mode: match &params.projection {
            Some(projection) => projection_mode_from_str(projection)?,
            None => base.projection_mode,
        },
        focal_length_mm: params.focal_length_mm.unwrap_or(base.focal_length_mm),
    })
}

#[cfg(feature = "model-api")]
fn handle_view_list(world: &World) -> Vec<NamedViewInfo> {
    world
        .resource::<NamedViewRegistry>()
        .list()
        .iter()
        .map(named_view_info_from_view)
        .collect()
}

#[cfg(feature = "model-api")]
fn handle_view_save(
    world: &mut World,
    name: String,
    description: Option<String>,
    camera_params: Option<CameraParams>,
) -> Result<NamedViewInfo, String> {
    let orbit = orbit_from_camera_params(world, camera_params.as_ref())?;
    let mut view = crate::plugins::named_views::NamedView::from_orbit(&name, &orbit);
    view.description = description;

    world
        .resource_mut::<NamedViewRegistry>()
        .save(view.clone())?;

    Ok(named_view_info_from_view(&view))
}

#[cfg(feature = "model-api")]
fn handle_view_restore(world: &mut World, name: String) -> Result<NamedViewInfo, String> {
    // Read everything we need from the registry while we hold the immutable borrow.
    let (orbit_state, view_info) = {
        let registry = world.resource::<NamedViewRegistry>();
        let view = registry
            .get(&name)
            .ok_or_else(|| format!("No view named '{name}' exists"))?;
        (view.to_orbit(), named_view_info_from_view(view))
    };

    restore_live_camera(world, orbit_state)?;

    Ok(view_info)
}

#[cfg(feature = "model-api")]
fn handle_view_update(
    world: &mut World,
    name: String,
    new_name: Option<String>,
    description: Option<String>,
    camera_params: Option<CameraParams>,
) -> Result<NamedViewInfo, String> {
    // A flattened optional request can deserialize omitted camera fields as
    // Some(empty). Both that case and partial updates must retain the saved view,
    // regardless of where the user has navigated the live camera.
    let saved = world
        .resource::<NamedViewRegistry>()
        .get(&name)
        .ok_or_else(|| format!("No view named '{name}' exists"))?
        .to_orbit();
    let orbit = overlay_camera_params(saved, camera_params.as_ref())?;
    if let Some(target_name) = &new_name {
        if world
            .resource::<NamedViewRegistry>()
            .get(target_name)
            .is_some()
        {
            return Err(format!("A view named '{target_name}' already exists"));
        }
    }

    {
        let mut registry = world.resource_mut::<NamedViewRegistry>();
        let view = registry
            .get_mut(&name)
            .ok_or_else(|| format!("No view named '{name}' exists"))?;

        view.focus = orbit.focus.into();
        view.radius = orbit.radius;
        view.orthographic_scale = Some(orbit.orthographic_scale);
        view.yaw = orbit.yaw;
        view.pitch = orbit.pitch;
        view.projection_mode = orbit.projection_mode;
        view.focal_length_mm = orbit.focal_length_mm;

        if let Some(ref desc) = description {
            view.description = Some(desc.clone());
        }
    }

    // Rename if requested.
    if let Some(ref target_name) = new_name {
        world
            .resource_mut::<NamedViewRegistry>()
            .rename(&name, target_name)?;
    }

    let final_name = new_name.as_deref().unwrap_or(&name);
    let registry = world.resource::<NamedViewRegistry>();
    let view = registry
        .get(final_name)
        .ok_or_else(|| format!("View '{final_name}' not found after update"))?;
    Ok(named_view_info_from_view(view))
}

#[cfg(feature = "model-api")]
fn handle_view_delete(world: &mut World, name: String) -> Result<(), String> {
    world.resource_mut::<NamedViewRegistry>().delete(&name)
}

// --- Clipping Plane Handlers ---

#[cfg(feature = "model-api")]
fn clip_plane_info_from_world(world: &World, element_id: ElementId) -> Option<ClipPlaneInfo> {
    use crate::plugins::clipping_planes::ClipPlaneNode;

    let mut q = world.try_query::<(&ElementId, &ClipPlaneNode)>().unwrap();
    q.iter(world).find_map(|(eid, node)| {
        (*eid == element_id).then(|| ClipPlaneInfo {
            element_id: eid.0,
            name: node.name.clone(),
            origin: node.origin.into(),
            normal: node.normal.into(),
            active: node.active,
        })
    })
}

#[cfg(feature = "model-api")]
fn handle_clip_plane_list(world: &World) -> Vec<ClipPlaneInfo> {
    use crate::plugins::clipping_planes::ClipPlaneNode;

    let mut q = world.try_query::<(&ElementId, &ClipPlaneNode)>().unwrap();
    q.iter(world)
        .map(|(eid, node)| ClipPlaneInfo {
            element_id: eid.0,
            name: node.name.clone(),
            origin: node.origin.into(),
            normal: node.normal.into(),
            active: node.active,
        })
        .collect()
}

#[cfg(feature = "model-api")]
fn handle_clip_plane_create(
    world: &mut World,
    name: String,
    origin: [f32; 3],
    normal: [f32; 3],
    active: bool,
) -> ApiResult<u64> {
    use crate::plugins::clipping_planes::{ClipPlaneNode, ClipPlaneSnapshot};

    let element_id = world
        .resource::<crate::plugins::identity::ElementIdAllocator>()
        .next_id();

    let snapshot = ClipPlaneSnapshot {
        element_id,
        node: ClipPlaneNode {
            name,
            origin: bevy::math::Vec3::from(origin),
            normal: bevy::math::Vec3::from(normal),
            active,
        },
    };

    send_event(
        world,
        crate::plugins::commands::CreateEntityCommand {
            snapshot: snapshot.into(),
        },
    );
    flush_model_api_write_pipeline(world);

    clip_plane_info_from_world(world, element_id)
        .map(|_| element_id.0)
        .ok_or_else(|| "Failed to create clipping plane entity".to_string())
}

#[cfg(feature = "model-api")]
fn handle_clip_plane_update(
    world: &mut World,
    element_id: u64,
    name: Option<String>,
    origin: Option<[f32; 3]>,
    normal: Option<[f32; 3]>,
    active: Option<bool>,
) -> ApiResult<ClipPlaneInfo> {
    use serde_json::json;

    ensure_entity_exists(world, ElementId(element_id))?;

    // Apply each supplied field via set_property.
    if let Some(n) = name {
        handle_set_property(world, element_id, "name", json!(n))?;
    }
    if let Some([x, y, z]) = origin {
        handle_set_property(world, element_id, "origin_x", json!(x))?;
        handle_set_property(world, element_id, "origin_y", json!(y))?;
        handle_set_property(world, element_id, "origin_z", json!(z))?;
    }
    if let Some([x, y, z]) = normal {
        handle_set_property(world, element_id, "normal_x", json!(x))?;
        handle_set_property(world, element_id, "normal_y", json!(y))?;
        handle_set_property(world, element_id, "normal_z", json!(z))?;
    }
    if let Some(a) = active {
        handle_set_property(
            world,
            element_id,
            "active",
            json!(if a { "true" } else { "false" }),
        )?;
    }

    clip_plane_info_from_world(world, ElementId(element_id))
        .ok_or_else(|| format!("Clipping plane {element_id} not found after update"))
}

#[cfg(feature = "model-api")]
fn handle_clip_plane_toggle(
    world: &mut World,
    element_id: u64,
    active: bool,
) -> ApiResult<ClipPlaneInfo> {
    handle_clip_plane_update(world, element_id, None, None, None, Some(active))
}

// --- Material Handlers ---

/// Response entries report the corpus release their registry entry comes from.
#[cfg(feature = "model-api")]
mod corpus_served {
    use super::*;
    use crate::plugins::knowledge_cloud::{
        corpus_release, recipe_corpus_release, CorpusRelease, CorpusServed,
    };
    macro_rules! corpus_served {
        ($($ty:ty => $id:ident, $lookup:expr);* $(;)?) => {$(
            impl CorpusServed for $ty {
                fn corpus_slot(&mut self) -> (&str, &mut Option<CorpusRelease>) {
                    (&self.$id, &mut self.corpus_release)
                }
                fn lookup(world: &World, id: &str) -> Option<CorpusRelease> {
                    ($lookup)(world, id)
                }
            }
        )*};
    }
    fn of(kind: &'static str) -> impl Fn(&World, &str) -> Option<CorpusRelease> {
        move |world, id| corpus_release(world, kind, id)
    }
    corpus_served! {
        MaterialInfo => id, of("material.v1");
        ElementClassInfo => id, of("element_class.v1");
        GenerationPriorInfo => id, of("generation_prior.v1");
        CuratedAssetPathInfo => asset_id, of("curated_manifest.v1");
        DefinitionPathInfo => library_id, of("definition_library.v1");
        crate::plugins::parametric_mcp::ParametricTypeInfo => id, of("parametric_type.v1");
        RecipeFamilyInfo => id, recipe_corpus_release;
        RecipeRankingInfo => id, recipe_corpus_release;
    }
}

#[cfg(feature = "model-api")]
pub(crate) fn handle_list_materials(world: &World) -> Vec<MaterialInfo> {
    let texture_registry = world.resource::<TextureRegistry>();
    let mut materials = world
        .resource::<MaterialRegistry>()
        .all()
        .map(|def| MaterialInfo::summary(def, texture_registry))
        .collect::<Vec<_>>();
    crate::plugins::knowledge_cloud::stamp_corpus_releases(world, &mut materials);
    materials
}

#[cfg(feature = "model-api")]
fn handle_get_material(world: &World, id: &str) -> Result<MaterialInfo, String> {
    let texture_registry = world.resource::<TextureRegistry>();
    world
        .resource::<MaterialRegistry>()
        .get(id)
        .map(|def| MaterialInfo::from_def(def, texture_registry))
        .map(|mut info| {
            crate::plugins::knowledge_cloud::stamp_corpus_releases(
                world,
                std::slice::from_mut(&mut info),
            );
            info
        })
        .ok_or_else(|| format!("Material '{id}' not found"))
}

#[cfg(feature = "model-api")]
fn handle_create_material(
    world: &mut World,
    req: CreateMaterialRequest,
) -> Result<MaterialInfo, String> {
    let mut def = material_def_from_request(req);
    if let Some(mut textures) = world.get_resource_mut::<TextureRegistry>() {
        normalize_material_textures(&mut def, &mut textures);
    }
    let id = def.id.clone();
    world.resource_mut::<MaterialRegistry>().upsert(def);
    handle_get_material(world, &id)
}

#[cfg(feature = "model-api")]
fn handle_update_material(
    world: &mut World,
    id: &str,
    req: CreateMaterialRequest,
) -> Result<MaterialInfo, String> {
    let mut def = world
        .resource::<MaterialRegistry>()
        .get(id)
        .cloned()
        .ok_or_else(|| format!("Material '{id}' not found"))?;
    apply_request_to_def(req, &mut def);
    if let Some(mut textures) = world.get_resource_mut::<TextureRegistry>() {
        normalize_material_textures(&mut def, &mut textures);
    }
    world.resource_mut::<MaterialRegistry>().upsert(def);
    handle_get_material(world, id)
}

#[cfg(feature = "model-api")]
fn handle_delete_material(world: &mut World, id: &str) -> Result<String, String> {
    // Remove or downgrade assignments that explicitly reference this render material.
    let assignment_updates: Vec<(Entity, Option<MaterialAssignment>)> = {
        let mut q = world.query::<(Entity, &MaterialAssignment)>();
        q.iter(world)
            .filter(|(_, assignment)| assignment.contains_explicit_render_material_id(id))
            .map(|(entity, assignment)| {
                (entity, assignment.without_explicit_render_material_id(id))
            })
            .collect()
    };
    for (entity, assignment) in assignment_updates {
        crate::plugins::materials::set_authored_material_assignment(world, entity, assignment);
    }
    world
        .resource_mut::<MaterialRegistry>()
        .remove(id)
        .ok_or_else(|| format!("Material '{id}' not found"))?;
    Ok(id.to_string())
}

#[cfg(feature = "model-api")]
fn handle_apply_material(world: &mut World, req: ApplyMaterialRequest) -> Result<Vec<u64>, String> {
    if !world
        .resource::<MaterialRegistry>()
        .contains(&req.material_id)
    {
        return Err(format!("Material '{}' not found", req.material_id));
    }
    let updates = req
        .element_ids
        .iter()
        .map(|&eid| {
            let entity = find_entity_by_element_id(world, ElementId(eid))
                .ok_or_else(|| format!("Entity {eid} not found"))?;
            Ok((
                entity,
                Some(MaterialAssignment::new(req.material_id.clone())),
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    crate::plugins::materials::edit_material_assignments(world, updates)?;
    Ok(req.element_ids)
}

#[cfg(feature = "model-api")]
fn handle_assign_material(
    world: &mut World,
    req: AssignMaterialRequest,
) -> Result<AssignMaterialResponse, String> {
    if req.element_ids.is_empty() {
        return Err("assign_material requires at least one element_id".to_string());
    }

    let requested_id = req
        .material_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string);

    let has_material_payload = assign_material_request_has_material_payload(&req);
    let (material_id, created_material) = if has_material_payload {
        let mut def = MaterialDef::new(
            req.name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| "Assigned Material".to_string()),
        );
        let explicit_id = requested_id.is_some();
        if let Some(id) = requested_id {
            def.id = id;
        }
        if let Some(base_color) = req.base_color {
            def.base_color = base_color;
        }
        if let Some(perceptual_roughness) = req.perceptual_roughness {
            def.perceptual_roughness = perceptual_roughness;
        }
        if let Some(metallic) = req.metallic {
            def.metallic = metallic;
        }
        apply_assign_material_texture_refs(&req, &mut def)?;
        if let Some(mut textures) = world.get_resource_mut::<TextureRegistry>() {
            normalize_material_textures(&mut def, &mut textures);
        }
        // Without an explicit id, an identical existing material is reused, so
        // repeated assignments of one specification share one material identity.
        let identical = (!explicit_id)
            .then(|| {
                world
                    .resource::<MaterialRegistry>()
                    .all()
                    .find(|existing| {
                        let mut candidate = (*existing).clone();
                        candidate.id = def.id.clone();
                        candidate == def
                    })
                    .map(|existing| existing.id.clone())
            })
            .flatten();
        match identical {
            Some(material_id) => (material_id, false),
            None => {
                let material_id = def.id.clone();
                let created_material = !world.resource::<MaterialRegistry>().contains(&material_id);
                world.resource_mut::<MaterialRegistry>().upsert(def);
                (material_id, created_material)
            }
        }
    } else {
        let material_id = requested_id
            .ok_or_else(|| "assign_material requires material_id or base_color".to_string())?;
        if !world.resource::<MaterialRegistry>().contains(&material_id) {
            return Err(format!("Material '{material_id}' not found"));
        }
        (material_id, false)
    };

    let assignments = handle_set_material_assignment(
        world,
        SetMaterialAssignmentRequest {
            element_ids: req.element_ids,
            assignment: MaterialAssignment::new(material_id.clone()),
        },
    )?;

    Ok(AssignMaterialResponse {
        material_id,
        created_material,
        assignments,
    })
}

#[cfg(feature = "model-api")]
fn assign_material_request_has_material_payload(req: &AssignMaterialRequest) -> bool {
    req.base_color.is_some()
        || req.perceptual_roughness.is_some()
        || req.metallic.is_some()
        || req.base_color_texture.is_some()
        || req.normal_map_texture.is_some()
        || req.metallic_roughness_texture.is_some()
        || req.emissive_texture.is_some()
        || req.occlusion_texture.is_some()
}

#[cfg(feature = "model-api")]
fn apply_assign_material_texture_refs(
    req: &AssignMaterialRequest,
    def: &mut MaterialDef,
) -> Result<(), String> {
    def.base_color_texture =
        assign_material_texture_ref(req.base_color_texture.as_ref(), "base_color_texture")?;
    def.normal_map_texture =
        assign_material_texture_ref(req.normal_map_texture.as_ref(), "normal_map_texture")?;
    def.metallic_roughness_texture = assign_material_texture_ref(
        req.metallic_roughness_texture.as_ref(),
        "metallic_roughness_texture",
    )?;
    def.emissive_texture =
        assign_material_texture_ref(req.emissive_texture.as_ref(), "emissive_texture")?;
    def.occlusion_texture =
        assign_material_texture_ref(req.occlusion_texture.as_ref(), "occlusion_texture")?;
    Ok(())
}

#[cfg(feature = "model-api")]
fn assign_material_texture_ref(
    texture: Option<&AssignMaterialTextureRef>,
    field: &str,
) -> Result<Option<TextureRef>, String> {
    let Some(texture) = texture else {
        return Ok(None);
    };
    match (&texture.asset, &texture.embedded) {
        (Some(asset), None) => {
            let path = asset.path.trim();
            if path.is_empty() {
                Err(format!("{field}.asset.path must be non-empty"))
            } else {
                Ok(Some(TextureRef::AssetPath {
                    path: path.to_string(),
                }))
            }
        }
        (None, Some(embedded)) => {
            if embedded.data.is_empty() {
                Err(format!("{field}.embedded.data must be non-empty"))
            } else {
                Ok(Some(TextureRef::Embedded {
                    data: embedded.data.clone(),
                    mime: embedded
                        .mime
                        .clone()
                        .unwrap_or_else(|| "image/png".to_string()),
                }))
            }
        }
        (None, None) => Err(format!("{field} requires asset or embedded")),
        (Some(_), Some(_)) => Err(format!("{field} accepts only one of asset or embedded")),
    }
}

#[cfg(feature = "model-api")]
fn handle_remove_material(world: &mut World, element_ids: Vec<u64>) -> Result<Vec<u64>, String> {
    let updates = element_ids
        .iter()
        .map(|&eid| {
            let entity = find_entity_by_element_id(world, ElementId(eid))
                .ok_or_else(|| format!("Entity {eid} not found"))?;
            Ok((entity, None))
        })
        .collect::<Result<Vec<_>, String>>()?;
    crate::plugins::materials::edit_material_assignments(world, updates)?;
    Ok(element_ids)
}

#[cfg(feature = "model-api")]
fn handle_get_material_assignment(
    world: &World,
    element_id: u64,
) -> Result<EntityMaterialAssignmentInfo, String> {
    let entity = find_entity_by_element_id_readonly(world, ElementId(element_id))
        .ok_or_else(|| format!("Entity {element_id} not found"))?;
    Ok(EntityMaterialAssignmentInfo {
        element_id,
        assignment: world.entity(entity).get::<MaterialAssignment>().cloned(),
    })
}

#[cfg(feature = "model-api")]
fn handle_set_material_assignment(
    world: &mut World,
    request: SetMaterialAssignmentRequest,
) -> Result<Vec<EntityMaterialAssignmentInfo>, String> {
    crate::plugins::materials::validate_material_assignment(world, &request.assignment)?;

    let updates = request
        .element_ids
        .iter()
        .map(|&element_id| {
            let entity = find_entity_by_element_id(world, ElementId(element_id))
                .ok_or_else(|| format!("Entity {element_id} not found"))?;
            Ok((entity, Some(request.assignment.clone())))
        })
        .collect::<Result<Vec<_>, String>>()?;
    crate::plugins::materials::edit_material_assignments(world, updates)?;
    request
        .element_ids
        .into_iter()
        .map(|id| handle_get_material_assignment(world, id))
        .collect()
}

#[cfg(feature = "model-api")]
fn handle_get_texture_mapping(
    world: &World,
    request: GetTextureMappingRequest,
) -> Result<TextureMappingInfo, String> {
    match texture_mapping_target(request.material_id, request.element_id)? {
        TextureMappingTarget::Material(material_id) => {
            material_texture_mapping_info(world, &material_id)
        }
        TextureMappingTarget::Element(element_id) => {
            element_texture_mapping_info(world, element_id)
        }
    }
}

#[cfg(feature = "model-api")]
fn handle_update_texture_mapping(
    world: &mut World,
    request: UpdateTextureMappingRequest,
) -> Result<TextureMappingInfo, String> {
    let mapping = request.mapping.to_mapping()?;
    crate::plugins::materials::validate_texture_mapping(mapping)?;
    match texture_mapping_target(request.material_id, request.element_id)? {
        TextureMappingTarget::Material(material_id) => {
            let mut registry = world.resource_mut::<MaterialRegistry>();
            let def = registry
                .get_mut(&material_id)
                .ok_or_else(|| format!("Material '{material_id}' not found"))?;
            def.set_texture_mapping(mapping);
            material_texture_mapping_info(world, &material_id)
        }
        TextureMappingTarget::Element(element_id) => {
            let entity = find_entity_by_element_id(world, ElementId(element_id))
                .ok_or_else(|| format!("Entity {element_id} not found"))?;
            let mut assignment = world
                .entity(entity)
                .get::<MaterialAssignment>()
                .cloned()
                .ok_or_else(|| format!("Entity {element_id} has no material assignment"))?;
            assignment.set_texture_mapping_override(mapping)?;
            crate::plugins::materials::validate_material_assignment(world, &assignment)?;
            crate::plugins::materials::edit_material_assignments(
                world,
                vec![(entity, Some(assignment))],
            )?;
            element_texture_mapping_info(world, element_id)
        }
    }
}

#[cfg(feature = "model-api")]
fn handle_reset_texture_mapping(
    world: &mut World,
    request: ResetTextureMappingRequest,
) -> Result<TextureMappingInfo, String> {
    match texture_mapping_target(request.material_id, request.element_id)? {
        TextureMappingTarget::Material(material_id) => {
            let mut registry = world.resource_mut::<MaterialRegistry>();
            let def = registry
                .get_mut(&material_id)
                .ok_or_else(|| format!("Material '{material_id}' not found"))?;
            def.set_texture_mapping(crate::plugins::materials::TextureMapping::default());
            material_texture_mapping_info(world, &material_id)
        }
        TextureMappingTarget::Element(element_id) => {
            let entity = find_entity_by_element_id(world, ElementId(element_id))
                .ok_or_else(|| format!("Entity {element_id} not found"))?;
            let mut assignment = world
                .entity(entity)
                .get::<MaterialAssignment>()
                .cloned()
                .ok_or_else(|| format!("Entity {element_id} has no material assignment"))?;
            assignment.clear_texture_mapping_override();
            crate::plugins::materials::edit_material_assignments(
                world,
                vec![(entity, Some(assignment))],
            )?;
            element_texture_mapping_info(world, element_id)
        }
    }
}

#[cfg(feature = "model-api")]
enum TextureMappingTarget {
    Material(String),
    Element(u64),
}

#[cfg(feature = "model-api")]
fn texture_mapping_target(
    material_id: Option<String>,
    element_id: Option<u64>,
) -> Result<TextureMappingTarget, String> {
    match (
        material_id
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty()),
        element_id,
    ) {
        (Some(material_id), None) => Ok(TextureMappingTarget::Material(material_id)),
        (None, Some(element_id)) => Ok(TextureMappingTarget::Element(element_id)),
        (Some(_), Some(_)) => Err(
            "texture mapping requests must target either material_id or element_id, not both"
                .to_string(),
        ),
        (None, None) => {
            Err("texture mapping requests require material_id or element_id".to_string())
        }
    }
}

#[cfg(feature = "model-api")]
fn material_texture_mapping_info(
    world: &World,
    material_id: &str,
) -> Result<TextureMappingInfo, String> {
    let def = world
        .resource::<MaterialRegistry>()
        .get(material_id)
        .ok_or_else(|| format!("Material '{material_id}' not found"))?;
    let mapping = def.texture_mapping();
    Ok(TextureMappingInfo {
        target: "material".to_string(),
        material_id: Some(material_id.to_string()),
        element_id: None,
        source: "material_default".to_string(),
        mapping: TextureMappingDto::from_mapping(mapping),
        renderer_supported: mapping.renderer_supported(),
        renderer_note: mapping.renderer_support_note().map(str::to_string),
        assignment: None,
        uv_diagnostics: None,
    })
}

#[cfg(feature = "model-api")]
fn element_texture_mapping_info(
    world: &World,
    element_id: u64,
) -> Result<TextureMappingInfo, String> {
    let entity = find_entity_by_element_id_readonly(world, ElementId(element_id))
        .ok_or_else(|| format!("Entity {element_id} not found"))?;
    let assignment = world.entity(entity).get::<MaterialAssignment>().cloned();
    let spec_registry = world.get_resource::<crate::curation::MaterialSpecRegistry>();
    let material_id = assignment
        .as_ref()
        .and_then(|assignment| assignment.render_material_id(spec_registry));
    let (source, mapping) = if let Some(mapping) = assignment
        .as_ref()
        .and_then(MaterialAssignment::texture_mapping_override)
    {
        ("assignment_override".to_string(), mapping)
    } else if let Some(material_id) = material_id.as_ref() {
        let def = world
            .resource::<MaterialRegistry>()
            .get(material_id)
            .ok_or_else(|| format!("Material '{material_id}' not found"))?;
        ("material_default".to_string(), def.texture_mapping())
    } else {
        (
            "renderer_default".to_string(),
            crate::plugins::materials::TextureMapping::default(),
        )
    };
    Ok(TextureMappingInfo {
        target: "element".to_string(),
        material_id,
        element_id: Some(element_id),
        source,
        mapping: TextureMappingDto::from_mapping(mapping),
        renderer_supported: mapping.renderer_supported(),
        renderer_note: mapping.renderer_support_note().map(str::to_string),
        assignment,
        uv_diagnostics: Some(texture_uv_diagnostics(world, entity)),
    })
}

#[cfg(feature = "model-api")]
fn texture_uv_diagnostics(world: &World, entity: Entity) -> UvDiagnosticsInfo {
    let Some(mesh_handle) = world.entity(entity).get::<Mesh3d>() else {
        return UvDiagnosticsInfo {
            inspected: true,
            has_mesh: false,
            has_uv0: false,
            uv_count: 0,
            vertex_count: 0,
            degenerate: true,
            messages: vec!["entity has no Mesh3d component".to_string()],
        };
    };
    let Some(meshes) = world.get_resource::<Assets<Mesh>>() else {
        return UvDiagnosticsInfo {
            inspected: true,
            has_mesh: true,
            has_uv0: false,
            uv_count: 0,
            vertex_count: 0,
            degenerate: true,
            messages: vec!["Assets<Mesh> resource is unavailable".to_string()],
        };
    };
    let Some(mesh) = meshes.get(&mesh_handle.0) else {
        return UvDiagnosticsInfo {
            inspected: true,
            has_mesh: true,
            has_uv0: false,
            uv_count: 0,
            vertex_count: 0,
            degenerate: true,
            messages: vec!["mesh asset is not loaded".to_string()],
        };
    };
    let vertex_count = match mesh.attribute(Mesh::ATTRIBUTE_POSITION) {
        Some(bevy::mesh::VertexAttributeValues::Float32x3(values)) => values.len(),
        _ => 0,
    };
    let uvs = match mesh.attribute(Mesh::ATTRIBUTE_UV_0) {
        Some(bevy::mesh::VertexAttributeValues::Float32x2(values)) => values,
        _ => {
            return UvDiagnosticsInfo {
                inspected: true,
                has_mesh: true,
                has_uv0: false,
                uv_count: 0,
                vertex_count,
                degenerate: true,
                messages: vec!["mesh has no ATTRIBUTE_UV_0 Float32x2 data".to_string()],
            };
        }
    };
    let degenerate = uvs
        .first()
        .map(|first| uvs.iter().all(|uv| uv == first))
        .unwrap_or(true);
    let mut messages = Vec::new();
    if uvs.len() != vertex_count {
        messages.push(format!(
            "uv count {} does not match vertex count {}",
            uvs.len(),
            vertex_count
        ));
    }
    if degenerate {
        messages.push("all UV coordinates are identical".to_string());
    }
    if messages.is_empty() {
        messages.push("mesh has non-degenerate ATTRIBUTE_UV_0 data".to_string());
    }
    UvDiagnosticsInfo {
        inspected: true,
        has_mesh: true,
        has_uv0: true,
        uv_count: uvs.len(),
        vertex_count,
        degenerate,
        messages,
    }
}

#[cfg(feature = "model-api")]
fn parse_bim_material_ref(
    value: &str,
) -> Result<crate::plugins::modeling::bim_material_assignment::BimMaterialRef, String> {
    let id = value.trim();
    if id.is_empty() {
        return Err("material id must be non-empty".to_string());
    }
    Ok(crate::plugins::modeling::bim_material_assignment::BimMaterialRef::new(id))
}

#[cfg(feature = "model-api")]
fn parse_bim_layer_function(
    value: Option<&str>,
) -> Result<crate::plugins::modeling::bim_material_assignment::LayerFunction, String> {
    use crate::plugins::modeling::bim_material_assignment::LayerFunction;

    match value
        .unwrap_or("other")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "structural" => Ok(LayerFunction::Structural),
        "insulation" => Ok(LayerFunction::Insulation),
        "finish" => Ok(LayerFunction::Finish),
        "membrane" => Ok(LayerFunction::Membrane),
        "air" => Ok(LayerFunction::Air),
        "other" => Ok(LayerFunction::Other),
        other => Err(format!("Unsupported BIM material layer function '{other}'")),
    }
}

#[cfg(feature = "model-api")]
fn build_bim_layered_assignment(
    request: &BimMaterialAssignLayeredRequest,
) -> Result<crate::plugins::modeling::bim_material_assignment::BimMaterialAssignment, String> {
    use crate::plugins::modeling::bim_material_assignment::{
        BimMaterialAssignment, BimMaterialLayer, BimMaterialLayerSet,
    };

    if request.layers.is_empty() {
        return Err("layers must be non-empty".to_string());
    }
    let mut layers = Vec::with_capacity(request.layers.len());
    for layer in &request.layers {
        if !layer.thickness_m.is_finite() || layer.thickness_m <= 0.0 {
            return Err("layer thickness_m must be finite and greater than zero".to_string());
        }
        let mut parsed =
            BimMaterialLayer::new(parse_bim_material_ref(&layer.material)?, layer.thickness_m)
                .with_function(parse_bim_layer_function(layer.function.as_deref())?);
        if layer.is_ventilated.unwrap_or(false) {
            parsed = parsed.ventilated();
        }
        if let Some(label) = layer
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parsed = parsed.with_label(label);
        }
        layers.push(parsed);
    }
    let mut set = BimMaterialLayerSet::new(layers);
    if let Some(param) = request
        .total_thickness_param
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        set = set.with_total_thickness_param(param);
    }
    Ok(BimMaterialAssignment::LayerSet(set))
}

#[cfg(feature = "model-api")]
fn build_bim_constituent_assignment(
    request: &BimMaterialAssignConstituentsRequest,
) -> Result<crate::plugins::modeling::bim_material_assignment::BimMaterialAssignment, String> {
    use crate::plugins::modeling::bim_material_assignment::{
        BimMaterialAssignment, BimMaterialConstituent, BimMaterialConstituentSet,
    };

    if request.constituents.is_empty() {
        return Err("constituents must be non-empty".to_string());
    }
    let mut constituents = Vec::with_capacity(request.constituents.len());
    for constituent in &request.constituents {
        let mut parsed = BimMaterialConstituent::new(
            parse_bim_material_ref(&constituent.material)?,
            constituent.fraction,
        );
        if let Some(label) = constituent
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parsed = parsed.with_label(label);
        }
        constituents.push(parsed);
    }
    let set = BimMaterialConstituentSet::new(constituents);
    if !set.is_well_formed(1.0e-6) {
        return Err(
            "constituent fractions must be finite, within [0, 1], non-empty, and sum to 1.0"
                .to_string(),
        );
    }
    Ok(BimMaterialAssignment::ConstituentSet(set))
}

#[cfg(feature = "model-api")]
enum BimMaterialTarget {
    Definition(crate::plugins::modeling::definition::DefinitionId),
    Occurrence {
        element_id: u64,
        entity: Entity,
        definition_id: crate::plugins::modeling::definition::DefinitionId,
    },
}

#[cfg(feature = "model-api")]
fn resolve_bim_material_target(
    world: &World,
    definition_id: Option<&str>,
    element_id: Option<u64>,
) -> Result<BimMaterialTarget, String> {
    use crate::plugins::modeling::definition::DefinitionId;
    use crate::plugins::modeling::occurrence::OccurrenceIdentity;

    match (definition_id, element_id) {
        (Some(_), Some(_)) | (None, None) => {
            Err("provide exactly one of definition_id or element_id".to_string())
        }
        (Some(definition_id), None) => {
            let id = definition_id.trim();
            if id.is_empty() {
                return Err("definition_id must be non-empty".to_string());
            }
            let id = DefinitionId(id.to_string());
            world
                .definitions()
                .get(&id)
                .ok_or_else(|| format!("Definition '{}' not found", id))?;
            Ok(BimMaterialTarget::Definition(id))
        }
        (None, Some(element_id)) => {
            let entity = find_entity_by_element_id_readonly(world, ElementId(element_id))
                .ok_or_else(|| format!("Entity {element_id} not found"))?;
            let identity = world
                .entity(entity)
                .get::<OccurrenceIdentity>()
                .ok_or_else(|| {
                    format!("Entity {element_id} is not an occurrence and cannot carry a BIM material override")
                })?;
            world
                .definitions()
                .get(&identity.definition_id)
                .ok_or_else(|| format!("Definition '{}' not found", identity.definition_id))?;
            Ok(BimMaterialTarget::Occurrence {
                element_id,
                entity,
                definition_id: identity.definition_id.clone(),
            })
        }
    }
}

#[cfg(feature = "model-api")]
fn ensure_bim_material_registry(world: &mut World) {
    if world
        .get_resource::<crate::plugins::modeling::bim_material_assignment::BimMaterialAssignmentRegistry>()
        .is_none()
    {
        world.insert_resource(
            crate::plugins::modeling::bim_material_assignment::BimMaterialAssignmentRegistry::default(),
        );
    }
}

#[cfg(feature = "model-api")]
fn serialize_bim_assignment(
    assignment: Option<&crate::plugins::modeling::bim_material_assignment::BimMaterialAssignment>,
) -> Value {
    assignment
        .and_then(|assignment| serde_json::to_value(assignment).ok())
        .unwrap_or(Value::Null)
}

#[cfg(feature = "model-api")]
fn assign_bim_material(
    world: &mut World,
    definition_id: Option<&str>,
    element_id: Option<u64>,
    assignment: crate::plugins::modeling::bim_material_assignment::BimMaterialAssignment,
) -> Result<Value, String> {
    use crate::plugins::modeling::bim_material_assignment::{
        BimMaterialAssignmentOverride, BimMaterialAssignmentRegistry,
    };

    ensure_bim_material_registry(world);
    let target = resolve_bim_material_target(world, definition_id, element_id)?;
    match target {
        BimMaterialTarget::Definition(definition_id) => {
            let prior = world
                .resource_mut::<BimMaterialAssignmentRegistry>()
                .register(definition_id.clone(), assignment.clone());
            Ok(serde_json::json!({
                "target": "definition",
                "definition_id": definition_id.to_string(),
                "assignment": serialize_bim_assignment(Some(&assignment)),
                "prior": serialize_bim_assignment(prior.as_ref()),
            }))
        }
        BimMaterialTarget::Occurrence {
            element_id,
            entity,
            definition_id,
        } => {
            let prior = world
                .entity(entity)
                .get::<BimMaterialAssignmentOverride>()
                .map(|override_component| override_component.0.clone());
            world
                .entity_mut(entity)
                .insert(BimMaterialAssignmentOverride(assignment.clone()));
            Ok(serde_json::json!({
                "target": "element",
                "element_id": element_id,
                "definition_id": definition_id.to_string(),
                "assignment": serialize_bim_assignment(Some(&assignment)),
                "prior": serialize_bim_assignment(prior.as_ref()),
            }))
        }
    }
}

#[cfg(feature = "model-api")]
pub fn handle_bim_material_assign_layered(
    world: &mut World,
    request: BimMaterialAssignLayeredRequest,
) -> Result<Value, String> {
    let assignment = build_bim_layered_assignment(&request)?;
    assign_bim_material(
        world,
        request.definition_id.as_deref(),
        request.element_id,
        assignment,
    )
}

#[cfg(feature = "model-api")]
pub fn handle_bim_material_assign_constituents(
    world: &mut World,
    request: BimMaterialAssignConstituentsRequest,
) -> Result<Value, String> {
    let assignment = build_bim_constituent_assignment(&request)?;
    assign_bim_material(
        world,
        request.definition_id.as_deref(),
        request.element_id,
        assignment,
    )
}

#[cfg(feature = "model-api")]
pub fn handle_bim_material_get_effective(
    world: &mut World,
    request: BimMaterialGetEffectiveRequest,
) -> Result<Value, String> {
    use crate::plugins::modeling::bim_material_assignment::{
        effective_assignment, BimMaterialAssignmentOverride, BimMaterialAssignmentRegistry,
    };

    ensure_bim_material_registry(world);
    let target =
        resolve_bim_material_target(world, request.definition_id.as_deref(), request.element_id)?;
    let registry = world.resource::<BimMaterialAssignmentRegistry>();
    match target {
        BimMaterialTarget::Definition(definition_id) => {
            let assignment = registry.get(&definition_id);
            Ok(serde_json::json!({
                "target": "definition",
                "definition_id": definition_id.to_string(),
                "source": if assignment.is_some() { "definition" } else { "none" },
                "assignment": serialize_bim_assignment(assignment),
            }))
        }
        BimMaterialTarget::Occurrence {
            element_id,
            entity,
            definition_id,
        } => {
            let override_component = world.entity(entity).get::<BimMaterialAssignmentOverride>();
            let assignment = effective_assignment(registry, &definition_id, override_component);
            let source = if override_component.is_some() {
                "override"
            } else if assignment.is_some() {
                "definition"
            } else {
                "none"
            };
            Ok(serde_json::json!({
                "target": "element",
                "element_id": element_id,
                "definition_id": definition_id.to_string(),
                "source": source,
                "assignment": serialize_bim_assignment(assignment),
            }))
        }
    }
}

#[cfg(feature = "model-api")]
fn parse_quantity_provenance(
    input: &QuantityProvenanceInput,
) -> Result<crate::plugins::modeling::quantity_set::QuantityProvenance, String> {
    use crate::plugins::modeling::quantity_set::QuantityProvenance;

    match input.kind.trim().to_ascii_lowercase().as_str() {
        "authored_parameter" | "parameter" => {
            let parameter = input
                .parameter
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "authored_parameter provenance requires parameter".to_string())?;
            Ok(QuantityProvenance::AuthoredParameter {
                parameter: parameter.to_string(),
            })
        }
        "evaluator_node" | "evaluator" => {
            let node = input
                .node
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "evaluator_node provenance requires node".to_string())?;
            Ok(QuantityProvenance::EvaluatorNode {
                node: node.to_string(),
            })
        }
        "imported" | "import" => {
            let source = input
                .source
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "imported provenance requires source".to_string())?;
            Ok(QuantityProvenance::Imported {
                source: source.to_string(),
            })
        }
        "mesh_approximation" | "mesh" => Ok(QuantityProvenance::MeshApproximation),
        "user_override" | "user" => Ok(QuantityProvenance::UserOverride {
            rationale: input
                .rationale
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToString::to_string),
        }),
        other => Err(format!("Unsupported quantity provenance kind '{other}'")),
    }
}

#[cfg(feature = "model-api")]
fn parse_quantity_f64(field: &str, value: &Value) -> Result<f64, String> {
    let value = value
        .as_f64()
        .ok_or_else(|| format!("quantity field '{field}' must be a number"))?;
    if !value.is_finite() || value < 0.0 {
        return Err(format!(
            "quantity field '{field}' must be finite and non-negative"
        ));
    }
    Ok(value)
}

#[cfg(feature = "model-api")]
fn parse_quantity_count(field: &str, value: &Value) -> Result<u32, String> {
    let value = value
        .as_u64()
        .ok_or_else(|| format!("quantity field '{field}' must be an unsigned integer"))?;
    u32::try_from(value).map_err(|_| format!("quantity field '{field}' exceeds u32::MAX"))
}

#[cfg(feature = "model-api")]
fn normalized_quantity_field(field: &str) -> String {
    field.trim().to_ascii_lowercase()
}

#[cfg(feature = "model-api")]
fn set_primary_quantity_field(
    set: &mut crate::plugins::modeling::quantity_set::QuantitySet,
    field: &str,
    value: &Value,
    provenance: crate::plugins::modeling::quantity_set::QuantityProvenance,
) -> Result<(), String> {
    use crate::plugins::modeling::quantity_set::QuantityValue;

    match normalized_quantity_field(field).as_str() {
        "area_gross" | "area_gross_m2" => {
            set.area_gross_m2 = Some(QuantityValue::new(
                parse_quantity_f64(field, value)?,
                provenance,
            ));
        }
        "area_net" | "area_net_m2" => {
            set.area_net_m2 = Some(QuantityValue::new(
                parse_quantity_f64(field, value)?,
                provenance,
            ));
        }
        "volume_gross" | "volume_gross_m3" => {
            set.volume_gross_m3 = Some(QuantityValue::new(
                parse_quantity_f64(field, value)?,
                provenance,
            ));
        }
        "volume_net" | "volume_net_m3" => {
            set.volume_net_m3 = Some(QuantityValue::new(
                parse_quantity_f64(field, value)?,
                provenance,
            ));
        }
        "length" | "length_m" => {
            set.length_m = Some(QuantityValue::new(
                parse_quantity_f64(field, value)?,
                provenance,
            ));
        }
        "opening_area_deducted" | "opening_area_deducted_m2" => {
            set.opening_area_deducted_m2 = Some(QuantityValue::new(
                parse_quantity_f64(field, value)?,
                provenance,
            ));
        }
        "count" => {
            set.count = Some(QuantityValue::new(
                parse_quantity_count(field, value)?,
                provenance,
            ));
        }
        other => {
            return Err(format!("Unsupported primary quantity field '{other}'"));
        }
    }
    Ok(())
}

#[cfg(feature = "model-api")]
fn get_primary_quantity_field(
    set: &crate::plugins::modeling::quantity_set::QuantitySet,
    field: &str,
) -> Result<Value, String> {
    let value = match normalized_quantity_field(field).as_str() {
        "area_gross" | "area_gross_m2" => set
            .area_gross_m2
            .as_ref()
            .and_then(|value| serde_json::to_value(value).ok()),
        "area_net" | "area_net_m2" => set
            .area_net_m2
            .as_ref()
            .and_then(|value| serde_json::to_value(value).ok()),
        "volume_gross" | "volume_gross_m3" => set
            .volume_gross_m3
            .as_ref()
            .and_then(|value| serde_json::to_value(value).ok()),
        "volume_net" | "volume_net_m3" => set
            .volume_net_m3
            .as_ref()
            .and_then(|value| serde_json::to_value(value).ok()),
        "length" | "length_m" => set
            .length_m
            .as_ref()
            .and_then(|value| serde_json::to_value(value).ok()),
        "opening_area_deducted" | "opening_area_deducted_m2" => set
            .opening_area_deducted_m2
            .as_ref()
            .and_then(|value| serde_json::to_value(value).ok()),
        "count" => set
            .count
            .as_ref()
            .and_then(|value| serde_json::to_value(value).ok()),
        other => return Err(format!("Unsupported primary quantity field '{other}'")),
    };
    Ok(value.unwrap_or(Value::Null))
}

#[cfg(feature = "model-api")]
fn set_material_quantity_field(
    quantity: &mut crate::plugins::modeling::quantity_set::MaterialQuantity,
    field: &str,
    value: &Value,
    provenance: crate::plugins::modeling::quantity_set::QuantityProvenance,
) -> Result<(), String> {
    use crate::plugins::modeling::quantity_set::QuantityValue;

    match normalized_quantity_field(field).as_str() {
        "volume" | "volume_m3" => {
            quantity.volume_m3 = Some(QuantityValue::new(
                parse_quantity_f64(field, value)?,
                provenance,
            ));
        }
        "area" | "area_m2" => {
            quantity.area_m2 = Some(QuantityValue::new(
                parse_quantity_f64(field, value)?,
                provenance,
            ));
        }
        "length" | "length_m" => {
            quantity.length_m = Some(QuantityValue::new(
                parse_quantity_f64(field, value)?,
                provenance,
            ));
        }
        "mass" | "mass_kg" => {
            quantity.mass_kg = Some(QuantityValue::new(
                parse_quantity_f64(field, value)?,
                provenance,
            ));
        }
        "count" => {
            quantity.count = Some(QuantityValue::new(
                parse_quantity_count(field, value)?,
                provenance,
            ));
        }
        other => return Err(format!("Unsupported material quantity field '{other}'")),
    }
    Ok(())
}

#[cfg(feature = "model-api")]
fn get_material_quantity_field(
    quantity: &crate::plugins::modeling::quantity_set::MaterialQuantity,
    field: &str,
) -> Result<Value, String> {
    let value = match normalized_quantity_field(field).as_str() {
        "volume" | "volume_m3" => quantity
            .volume_m3
            .as_ref()
            .and_then(|value| serde_json::to_value(value).ok()),
        "area" | "area_m2" => quantity
            .area_m2
            .as_ref()
            .and_then(|value| serde_json::to_value(value).ok()),
        "length" | "length_m" => quantity
            .length_m
            .as_ref()
            .and_then(|value| serde_json::to_value(value).ok()),
        "mass" | "mass_kg" => quantity
            .mass_kg
            .as_ref()
            .and_then(|value| serde_json::to_value(value).ok()),
        "count" => quantity
            .count
            .as_ref()
            .and_then(|value| serde_json::to_value(value).ok()),
        other => return Err(format!("Unsupported material quantity field '{other}'")),
    };
    Ok(value.unwrap_or(Value::Null))
}

#[cfg(feature = "model-api")]
pub fn handle_quantity_set(
    world: &mut World,
    request: QuantitySetRequest,
) -> Result<Value, String> {
    use crate::plugins::modeling::quantity_set::{MaterialQuantity, QuantitySet};

    let entity = find_entity_by_element_id(world, ElementId(request.element_id))
        .ok_or_else(|| format!("Entity {} not found", request.element_id))?;
    if crate::plugins::refinement::is_parked_refinement_entity(world, ElementId(request.element_id))
    {
        return Err(format!(
            "Entity {} is in a parked refinement branch",
            request.element_id
        ));
    }
    if world.get::<QuantitySet>(entity).is_none() {
        world.entity_mut(entity).insert(QuantitySet::empty());
    }
    let provenance = parse_quantity_provenance(&request.provenance)?;
    let mut set = world
        .get_mut::<QuantitySet>(entity)
        .ok_or_else(|| "QuantitySet component missing after insert".to_string())?;
    if let Some(material) = request.material.as_deref() {
        let material = parse_bim_material_ref(material)?;
        let mut quantity = set
            .material_quantity(&material)
            .cloned()
            .unwrap_or_else(|| MaterialQuantity::new(material));
        set_material_quantity_field(&mut quantity, &request.field, &request.value, provenance)?;
        set.upsert_material_quantity(quantity);
    } else {
        set_primary_quantity_field(&mut set, &request.field, &request.value, provenance)?;
    }
    serde_json::to_value(&*set).map_err(|error| error.to_string())
}

#[cfg(feature = "model-api")]
pub fn handle_quantity_get(
    world: &mut World,
    request: QuantityGetRequest,
) -> Result<Value, String> {
    use crate::plugins::modeling::quantity_set::QuantitySet;

    let entity = find_entity_by_element_id_readonly(world, ElementId(request.element_id))
        .ok_or_else(|| format!("Entity {} not found", request.element_id))?;
    if crate::plugins::refinement::is_parked_refinement_entity(world, ElementId(request.element_id))
    {
        return Ok(Value::Null);
    }
    let Some(set) = world.entity(entity).get::<QuantitySet>() else {
        return Ok(Value::Null);
    };
    let Some(field) = request.field.as_deref() else {
        return serde_json::to_value(set).map_err(|error| error.to_string());
    };
    if let Some(material) = request.material.as_deref() {
        let material = parse_bim_material_ref(material)?;
        let Some(quantity) = set.material_quantity(&material) else {
            return Ok(Value::Null);
        };
        return get_material_quantity_field(quantity, field);
    }
    get_primary_quantity_field(set, field)
}

#[cfg(feature = "model-api")]
fn provenance_json(
    field: &str,
    material: Option<&str>,
    provenance: &crate::plugins::modeling::quantity_set::QuantityProvenance,
) -> Value {
    serde_json::json!({
        "field": field,
        "material": material,
        "provenance": provenance,
        "grounded": provenance.is_grounded(),
    })
}

#[cfg(feature = "model-api")]
pub fn handle_quantity_list_provenance(
    world: &mut World,
    request: QuantityListProvenanceRequest,
) -> Result<Value, String> {
    use crate::plugins::modeling::quantity_set::QuantitySet;

    let entity = find_entity_by_element_id_readonly(world, ElementId(request.element_id))
        .ok_or_else(|| format!("Entity {} not found", request.element_id))?;
    if crate::plugins::refinement::is_parked_refinement_entity(world, ElementId(request.element_id))
    {
        return Ok(Value::Array(Vec::new()));
    }
    let Some(set) = world.entity(entity).get::<QuantitySet>() else {
        return Ok(Value::Array(Vec::new()));
    };
    let mut out: Vec<Value> = set
        .provenances()
        .into_iter()
        .map(|(field, provenance)| provenance_json(field, None, provenance))
        .collect();
    for quantity in &set.material_quantities {
        let material = quantity.material.as_str();
        if let Some(value) = &quantity.volume_m3 {
            out.push(provenance_json(
                "volume_m3",
                Some(material),
                &value.provenance,
            ));
        }
        if let Some(value) = &quantity.area_m2 {
            out.push(provenance_json(
                "area_m2",
                Some(material),
                &value.provenance,
            ));
        }
        if let Some(value) = &quantity.length_m {
            out.push(provenance_json(
                "length_m",
                Some(material),
                &value.provenance,
            ));
        }
        if let Some(value) = &quantity.mass_kg {
            out.push(provenance_json(
                "mass_kg",
                Some(material),
                &value.provenance,
            ));
        }
        if let Some(value) = &quantity.count {
            out.push(provenance_json("count", Some(material), &value.provenance));
        }
    }
    Ok(Value::Array(out))
}

#[cfg(feature = "model-api")]
pub fn handle_quantity_check_invariants(
    world: &mut World,
    request: QuantityCheckInvariantsRequest,
) -> Result<Value, String> {
    use crate::plugins::modeling::quantity_set::QuantitySet;

    let entity = find_entity_by_element_id_readonly(world, ElementId(request.element_id))
        .ok_or_else(|| format!("Entity {} not found", request.element_id))?;
    if crate::plugins::refinement::is_parked_refinement_entity(world, ElementId(request.element_id))
    {
        return Ok(serde_json::json!({
            "has_quantity_set": false,
            "ok": true,
            "net_le_gross_violations": [],
            "area_deduction_consistent": true,
            "all_grounded": true,
            "parked_refinement_branch": true,
        }));
    }
    let Some(set) = world.entity(entity).get::<QuantitySet>() else {
        return Ok(serde_json::json!({
            "has_quantity_set": false,
            "ok": true,
            "net_le_gross_violations": [],
            "area_deduction_consistent": true,
            "all_grounded": true,
        }));
    };
    let tol = request.tolerance.unwrap_or(1.0e-6);
    if !tol.is_finite() || tol < 0.0 {
        return Err("tolerance must be finite and non-negative".to_string());
    }
    let net_le_gross_violations = set.net_le_gross_violations();
    let area_deduction_consistent = set.area_deduction_consistent(tol);
    let all_grounded = set.all_grounded();
    Ok(serde_json::json!({
        "has_quantity_set": true,
        "ok": net_le_gross_violations.is_empty() && area_deduction_consistent && all_grounded,
        "net_le_gross_violations": net_le_gross_violations,
        "area_deduction_consistent": area_deduction_consistent,
        "all_grounded": all_grounded,
    }))
}

#[cfg(feature = "model-api")]
fn handle_list_material_specs(
    world: &World,
    filter: ListMaterialSpecsFilter,
) -> Result<Vec<MaterialSpecInfo>, String> {
    Ok(crate::curation::api::list_material_specs(world, filter))
}

#[cfg(feature = "model-api")]
fn handle_get_material_spec(world: &World, asset_id: &str) -> Result<MaterialSpecInfo, String> {
    crate::curation::api::get_material_spec(world, asset_id).map_err(|failure| failure.message)
}

#[cfg(feature = "model-api")]
fn handle_create_material_spec(
    world: &mut World,
    request: DraftMaterialSpecRequest,
) -> Result<MaterialSpecInfo, String> {
    crate::curation::api::create_material_spec(world, request).map_err(|failure| failure.message)
}

#[cfg(feature = "model-api")]
fn handle_update_material_spec(
    world: &mut World,
    asset_id: &str,
    body: MaterialSpecBody,
    rationale: Option<String>,
) -> Result<MaterialSpecInfo, String> {
    crate::curation::api::update_material_spec(world, asset_id, body, rationale)
        .map_err(|failure| failure.message)
}

#[cfg(feature = "model-api")]
fn handle_save_material_spec(
    world: &mut World,
    asset_id: &str,
    scope: &str,
) -> Result<MaterialSpecInfo, String> {
    crate::curation::api::save_material_spec(world, asset_id, scope)
        .map_err(|failure| failure.message)
}

#[cfg(feature = "model-api")]
fn handle_publish_material_spec(
    world: &mut World,
    asset_id: &str,
) -> Result<MaterialSpecInfo, String> {
    crate::curation::api::publish_material_spec(world, asset_id).map_err(|failure| failure.message)
}

#[cfg(feature = "model-api")]
fn handle_delete_material_spec(world: &mut World, asset_id: &str) -> Result<String, String> {
    crate::curation::api::delete_material_spec(world, asset_id).map_err(|failure| failure.message)
}

#[cfg(feature = "model-api")]
fn ambient_light_info_from_settings(settings: &SceneLightingSettings) -> AmbientLightInfo {
    AmbientLightInfo {
        color: settings.ambient_color,
        brightness: settings.ambient_brightness,
        affects_lightmapped_meshes: settings.affects_lightmapped_meshes,
    }
}

#[cfg(feature = "model-api")]
fn scene_light_info_from_parts(
    element_id: ElementId,
    node: &SceneLightNode,
    transform: &Transform,
) -> SceneLightInfo {
    let (yaw, pitch, _roll) = transform.rotation.to_euler(EulerRot::YXZ);
    SceneLightInfo {
        element_id: element_id.0,
        name: node.name.clone(),
        kind: node.kind.as_str().to_string(),
        enabled: node.enabled,
        color: node.color,
        intensity: node.intensity,
        shadows_enabled: node.shadows_enabled,
        position: transform.translation.to_array(),
        yaw_deg: yaw.to_degrees(),
        pitch_deg: pitch.to_degrees(),
        range: node.range,
        radius: node.radius,
        inner_angle_deg: node.inner_angle_deg,
        outer_angle_deg: node.outer_angle_deg,
    }
}

#[cfg(feature = "model-api")]
fn scene_light_info_from_world(world: &World, element_id: ElementId) -> Option<SceneLightInfo> {
    let mut query = world.try_query::<(&ElementId, &SceneLightNode, &Transform)>()?;
    query.iter(world).find_map(|(current_id, node, transform)| {
        (*current_id == element_id)
            .then(|| scene_light_info_from_parts(*current_id, node, transform))
    })
}

#[cfg(feature = "model-api")]
fn handle_get_lighting_scene(world: &World) -> LightingSceneInfo {
    LightingSceneInfo {
        ambient: ambient_light_info_from_settings(world.resource::<SceneLightingSettings>()),
        lights: handle_list_lights(world),
    }
}

#[cfg(feature = "model-api")]
fn handle_list_lights(world: &World) -> Vec<SceneLightInfo> {
    let Some(mut query) = world.try_query::<(&ElementId, &SceneLightNode, &Transform)>() else {
        return Vec::new();
    };
    query
        .iter(world)
        .map(|(element_id, node, transform)| {
            scene_light_info_from_parts(*element_id, node, transform)
        })
        .collect()
}

#[cfg(feature = "model-api")]
fn handle_create_light(
    world: &mut World,
    request: CreateLightRequest,
) -> Result<SceneLightInfo, String> {
    let element_id = handle_create_entity(world, create_light_request_json(&request))?;
    scene_light_info_from_world(world, ElementId(element_id))
        .ok_or_else(|| format!("Light {element_id} was not found after creation"))
}

#[cfg(feature = "model-api")]
fn create_guide_line_request_json(request: &PlaceGuideLineRequest) -> Value {
    let mut request_json = json!({
        "type": "guide_line",
        "anchor": request.anchor,
        "visible": request.visible.unwrap_or(true),
        "label": request.label,
    });
    let object = request_json
        .as_object_mut()
        .expect("guide line create request should serialize as an object");
    if let Some(direction) = request.direction {
        object.insert("direction".to_string(), json!(direction));
    }
    if let Some(through) = request.through {
        object.insert("through".to_string(), json!(through));
    }
    if let Some(reference_direction) = request.reference_direction {
        object.insert(
            "reference_direction".to_string(),
            json!(reference_direction),
        );
    }
    if let Some(angle_degrees) = request.angle_degrees {
        object.insert("angle_degrees".to_string(), json!(angle_degrees));
    }
    if let Some(plane_normal) = request.plane_normal {
        object.insert("plane_normal".to_string(), json!(plane_normal));
    }
    if let Some(finite_length) = request.finite_length {
        object.insert("finite_length".to_string(), json!(finite_length));
    }
    request_json
}

#[cfg(feature = "model-api")]
fn create_dimension_line_request_json(request: &PlaceDimensionLineRequest) -> Value {
    let mut request_json = json!({
        "type": "dimension_line",
        "start": request.start,
        "end": request.end,
        "visible": request.visible.unwrap_or(true),
        "label": request.label,
    });
    let object = request_json
        .as_object_mut()
        .expect("dimension line create request should serialize as an object");
    if let Some(extension) = request.extension {
        object.insert("extension".to_string(), json!(extension));
    }
    if let Some(line_point) = request.line_point {
        object.insert("line_point".to_string(), json!(line_point));
    }
    if let Some(offset) = request.offset {
        object.insert("offset".to_string(), json!(offset));
    }
    if let Some(display_unit) = &request.display_unit {
        object.insert("display_unit".to_string(), json!(display_unit));
    }
    if let Some(precision) = request.precision {
        object.insert("precision".to_string(), json!(precision));
    }
    request_json
}

#[cfg(feature = "model-api")]
fn create_box_request_json(request: &CreateBoxRequest) -> Result<Value, String> {
    let center = request.center.unwrap_or([0.0, 0.0, 0.0]);
    let half_extents = match (request.half_extents, request.size) {
        (Some(_), Some(_)) => {
            return Err("create_box expects either `size` or `half_extents`, not both".to_string());
        }
        (Some(half_extents), None) => half_extents,
        (None, Some(size)) => {
            if size.iter().any(|value| !value.is_finite() || *value <= 0.0) {
                return Err(
                    "create_box `size` values must be finite and greater than zero".to_string(),
                );
            }
            [size[0] * 0.5, size[1] * 0.5, size[2] * 0.5]
        }
        (None, None) => {
            return Err("create_box requires either `size` or `half_extents`".to_string());
        }
    };
    if half_extents
        .iter()
        .any(|value| !value.is_finite() || *value <= 0.0)
    {
        return Err(
            "create_box `half_extents` values must be finite and greater than zero".to_string(),
        );
    }

    let mut request_json = json!({
        "type": "box",
        "centre": center,
        "half_extents": half_extents,
    });
    if let Some(rotation) = request.rotation {
        request_json
            .as_object_mut()
            .expect("box request should serialize as an object")
            .insert("rotation".to_string(), json!(rotation));
    }
    if let Some(semantic) = &request.semantic {
        request_json
            .as_object_mut()
            .expect("box request should serialize as an object")
            .insert(
                "semantic".to_string(),
                serde_json::to_value(semantic).map_err(|error| error.to_string())?,
            );
    }
    Ok(request_json)
}

#[cfg(feature = "model-api")]
fn boolean_request_json(base: u64, tool: u64, op: &str) -> Value {
    json!({
        "type": "csg",
        "operand_a": base,
        "operand_b": tool,
        "op": op,
    })
}

#[cfg(feature = "model-api")]
fn handle_update_light(
    world: &mut World,
    request: UpdateLightRequest,
) -> Result<SceneLightInfo, String> {
    let element_id = ElementId(request.element_id);
    let before = capture_snapshot_by_id(world, element_id)?;
    if before.type_name() != "scene_light" {
        return Err(format!(
            "Entity {} is not a scene light",
            request.element_id
        ));
    }

    let mut updated = before.clone();
    if let Some(name) = request.name {
        updated = updated.set_property_json("name", &json!(name))?;
    }
    if let Some(kind) = request.kind {
        updated = updated.set_property_json("kind", &json!(kind))?;
    }
    if let Some(enabled) = request.enabled {
        updated = updated.set_property_json("enabled", &json!(enabled))?;
    }
    if let Some(color) = request.color {
        updated = updated.set_property_json("color", &json!(color))?;
    }
    if let Some(intensity) = request.intensity {
        updated = updated.set_property_json("intensity", &json!(intensity))?;
    }
    if let Some(shadows_enabled) = request.shadows_enabled {
        updated = updated.set_property_json("shadows_enabled", &json!(shadows_enabled))?;
    }
    if let Some(position) = request.position {
        updated = updated.set_property_json("position", &json!(position))?;
    }
    if let Some(yaw_deg) = request.yaw_deg {
        updated = updated.set_property_json("yaw_deg", &json!(yaw_deg))?;
    }
    if let Some(pitch_deg) = request.pitch_deg {
        updated = updated.set_property_json("pitch_deg", &json!(pitch_deg))?;
    }
    if let Some(range) = request.range {
        updated = updated.set_property_json("range", &json!(range))?;
    }
    if let Some(radius) = request.radius {
        updated = updated.set_property_json("radius", &json!(radius))?;
    }
    if let Some(inner_angle_deg) = request.inner_angle_deg {
        updated = updated.set_property_json("inner_angle_deg", &json!(inner_angle_deg))?;
    }
    if let Some(outer_angle_deg) = request.outer_angle_deg {
        updated = updated.set_property_json("outer_angle_deg", &json!(outer_angle_deg))?;
    }

    send_event(
        world,
        ApplyEntityChangesCommand {
            label: "AI update light",
            before: vec![before],
            after: vec![updated],
        },
    );
    flush_model_api_write_pipeline(world);

    scene_light_info_from_world(world, element_id)
        .ok_or_else(|| format!("Light {} was not found after update", request.element_id))
}

#[cfg(feature = "model-api")]
fn handle_delete_light(world: &mut World, element_id: u64) -> Result<usize, String> {
    scene_light_info_from_world(world, ElementId(element_id))
        .ok_or_else(|| format!("Light {element_id} not found"))?;
    handle_delete_entities(world, vec![element_id])
}

#[cfg(feature = "model-api")]
fn handle_set_ambient_light(
    world: &mut World,
    request: AmbientLightUpdateRequest,
) -> Result<AmbientLightInfo, String> {
    let mut settings = world.resource::<SceneLightingSettings>().clone();
    if let Some(color) = request.color {
        settings.ambient_color = color;
    }
    if let Some(brightness) = request.brightness {
        settings.ambient_brightness = brightness.max(0.0);
    }
    if let Some(affects_lightmapped_meshes) = request.affects_lightmapped_meshes {
        settings.affects_lightmapped_meshes = affects_lightmapped_meshes;
    }
    let info = ambient_light_info_from_settings(&settings);
    world.insert_resource(settings);
    Ok(info)
}

#[cfg(feature = "model-api")]
fn handle_restore_default_light_rig(world: &mut World) -> Result<Vec<SceneLightInfo>, String> {
    let existing_ids = handle_list_lights(world)
        .into_iter()
        .map(|light| light.element_id)
        .collect::<Vec<_>>();
    if !existing_ids.is_empty() {
        handle_delete_entities(world, existing_ids)?;
    }

    send_event(
        world,
        BeginCommandGroup {
            label: "Restore default light rig",
        },
    );
    for snapshot in create_daylight_rig(world.resource::<ElementIdAllocator>()) {
        send_event(
            world,
            CreateEntityCommand {
                snapshot: snapshot.into(),
            },
        );
    }
    send_event(world, EndCommandGroup);
    flush_model_api_write_pipeline(world);

    Ok(handle_list_lights(world))
}

#[cfg(feature = "model-api")]
fn create_light_request_json(request: &CreateLightRequest) -> Value {
    let mut value = json!({
        "type": "scene_light",
        "kind": request.kind,
    });
    if let Some(name) = &request.name {
        value["name"] = json!(name);
    }
    if let Some(enabled) = request.enabled {
        value["enabled"] = json!(enabled);
    }
    if let Some(color) = request.color {
        value["color"] = json!(color);
    }
    if let Some(intensity) = request.intensity {
        value["intensity"] = json!(intensity);
    }
    if let Some(shadows_enabled) = request.shadows_enabled {
        value["shadows_enabled"] = json!(shadows_enabled);
    }
    if let Some(position) = request.position {
        value["position"] = json!(position);
    }
    if let Some(yaw_deg) = request.yaw_deg {
        value["yaw_deg"] = json!(yaw_deg);
    }
    if let Some(pitch_deg) = request.pitch_deg {
        value["pitch_deg"] = json!(pitch_deg);
    }
    if let Some(range) = request.range {
        value["range"] = json!(range);
    }
    if let Some(radius) = request.radius {
        value["radius"] = json!(radius);
    }
    if let Some(inner_angle_deg) = request.inner_angle_deg {
        value["inner_angle_deg"] = json!(inner_angle_deg);
    }
    if let Some(outer_angle_deg) = request.outer_angle_deg {
        value["outer_angle_deg"] = json!(outer_angle_deg);
    }
    value
}

#[cfg(feature = "model-api")]
fn handle_get_render_settings(world: &World) -> RenderSettingsInfo {
    RenderSettingsInfo::from_settings(world.resource::<RenderSettings>())
}

#[cfg(feature = "model-api")]
fn handle_get_perf_stats(_world: &World) -> PerfStatsInfo {
    #[cfg(feature = "perf-stats")]
    {
        let Some(stats) = _world.get_resource::<crate::plugins::perf_stats::PerfStats>() else {
            return PerfStatsInfo::disabled();
        };
        let frame_ms = if stats.fps > f32::EPSILON {
            1000.0 / stats.fps
        } else {
            0.0
        };
        return PerfStatsInfo {
            enabled: true,
            fps: stats.fps,
            frame_ms,
            transform_preview_ms: stats.transform_preview_ms,
            outliner_build_ms: stats.outliner_build_ms,
            outliner_draw_ms: stats.outliner_draw_ms,
            layers_build_ms: stats.layers_build_ms,
            layers_draw_ms: stats.layers_draw_ms,
            mesh_regen_count: stats.mesh_regen_count,
            gizmo_line_count: stats.gizmo_line_count,
        };
    }

    #[cfg(not(feature = "perf-stats"))]
    {
        PerfStatsInfo::disabled()
    }
}

#[cfg(feature = "model-api")]
fn handle_set_render_settings(
    world: &mut World,
    request: RenderSettingsUpdateRequest,
) -> Result<RenderSettingsInfo, String> {
    let mut settings = world.resource::<RenderSettings>().clone();

    if let Some(tonemapping) = request.tonemapping {
        settings.tonemapping = RenderTonemapping::from_str(&tonemapping)
            .ok_or_else(|| format!("Unknown tonemapping mode '{tonemapping}'"))?;
    }
    if let Some(exposure_ev100) = request.exposure_ev100 {
        settings.exposure_ev100 = exposure_ev100;
    }
    if let Some(ssao_enabled) = request.ssao_enabled {
        settings.ssao_enabled = ssao_enabled;
    }
    if let Some(thickness) = request.ssao_constant_object_thickness {
        settings.ssao_constant_object_thickness = thickness.max(0.0);
    }
    if let Some(quality) = request.ambient_occlusion_quality {
        settings.ambient_occlusion_quality = quality.min(3);
    }
    if let Some(bloom_enabled) = request.bloom_enabled {
        settings.bloom_enabled = bloom_enabled;
    }
    if let Some(value) = request.bloom_intensity {
        settings.bloom_intensity = value.max(0.0);
    }
    if let Some(value) = request.bloom_low_frequency_boost {
        settings.bloom_low_frequency_boost = value.clamp(0.0, 1.0);
    }
    if let Some(value) = request.bloom_low_frequency_boost_curvature {
        settings.bloom_low_frequency_boost_curvature = value.clamp(0.0, 1.0);
    }
    if let Some(value) = request.bloom_high_pass_frequency {
        settings.bloom_high_pass_frequency = value.clamp(0.0, 1.0);
    }
    if let Some(value) = request.bloom_threshold {
        settings.bloom_threshold = value.max(0.0);
    }
    if let Some(value) = request.bloom_threshold_softness {
        settings.bloom_threshold_softness = value.clamp(0.0, 1.0);
    }
    if let Some(scale) = request.bloom_scale {
        settings.bloom_scale = [scale[0].max(0.0), scale[1].max(0.0)];
    }
    if let Some(ssr_enabled) = request.ssr_enabled {
        settings.ssr_enabled = ssr_enabled;
    }
    if let Some(value) = request.ssr_perceptual_roughness_threshold {
        settings.ssr_perceptual_roughness_threshold = value.clamp(0.0, 1.0);
    }
    if let Some(value) = request.ssr_thickness {
        settings.ssr_thickness = value.max(0.0);
    }
    if let Some(value) = request.ssr_linear_steps {
        settings.ssr_linear_steps = value.max(1);
    }
    if let Some(value) = request.ssr_linear_march_exponent {
        settings.ssr_linear_march_exponent = value.max(0.1);
    }
    if let Some(value) = request.ssr_bisection_steps {
        settings.ssr_bisection_steps = value;
    }
    if let Some(value) = request.ssr_use_secant {
        settings.ssr_use_secant = value;
    }
    if let Some(mode) = request.edge_display_mode {
        let mode = EdgeDisplayMode::from_str(&mode)
            .ok_or_else(|| format!("Unknown edge display mode '{mode}'"))?;
        settings.set_edge_display_mode(mode);
    }
    if let Some(value) = request.wireframe_overlay_enabled {
        if value {
            settings.set_edge_display_mode(EdgeDisplayMode::Wireframe);
        } else if settings.edge_display_mode() == EdgeDisplayMode::Wireframe {
            settings.set_edge_display_mode(EdgeDisplayMode::Shaded);
        }
    }
    if let Some(value) = request.contour_overlay_enabled {
        settings.contour_overlay_enabled = value;
        if value {
            settings.set_edge_display_mode(EdgeDisplayMode::Shaded);
        }
    }
    if let Some(value) = request.visible_edge_overlay_enabled {
        if value {
            settings.set_edge_display_mode(EdgeDisplayMode::Outline);
        } else if settings.edge_display_mode() == EdgeDisplayMode::Outline {
            settings.set_edge_display_mode(EdgeDisplayMode::Shaded);
        }
    }
    if let Some(value) = request.grid_enabled {
        settings.grid_enabled = value;
    }
    if let Some(value) = request.background_rgb {
        settings.background_rgb = [
            value[0].clamp(0.0, 1.0),
            value[1].clamp(0.0, 1.0),
            value[2].clamp(0.0, 1.0),
        ];
    }
    if let Some(value) = request.paper_fill_enabled {
        settings.paper_fill_enabled = value;
        if value {
            settings.xray_enabled = false;
        }
    }
    if let Some(value) = request.xray_enabled {
        settings.xray_enabled = value;
        if value {
            settings.paper_fill_enabled = false;
        }
    }
    if let Some(value) = request.xray_surface_alpha {
        settings.xray_surface_alpha = value.clamp(0.02, 0.95);
    }

    let info = RenderSettingsInfo::from_settings(&settings);
    world.insert_resource(settings);
    Ok(info)
}

#[cfg(feature = "model-api")]
fn handle_get_camera(world: &World) -> CameraStateInfo {
    camera_state_info_from_live(&live_camera_snapshot(world))
}

#[cfg(feature = "model-api")]
fn handle_set_camera(world: &mut World, params: CameraParams) -> Result<CameraStateInfo, String> {
    let orbit = orbit_from_camera_params(world, Some(&params))?;
    restore_live_camera(world, orbit)?;
    crate::plugins::drafting::workspace::apply_active_draft_camera(world);
    Ok(camera_state_info_from_live(&live_camera_snapshot(world)))
}

#[cfg(feature = "model-api")]
fn material_def_from_request(req: CreateMaterialRequest) -> MaterialDef {
    let mut def = MaterialDef::new(req.name.clone());
    apply_request_to_def(req, &mut def);
    def
}

#[cfg(feature = "model-api")]
fn apply_request_to_def(req: CreateMaterialRequest, def: &mut MaterialDef) {
    use crate::plugins::materials::TextureRef;

    /// Convert an API texture field (base64 string + optional mime) into a
    /// `TextureRef::Embedded`.  Returns `None` when `data` is `None`.
    fn to_texture_ref(data: Option<String>, mime: Option<String>) -> Option<TextureRef> {
        data.map(|d| TextureRef::Embedded {
            data: d,
            mime: mime.unwrap_or_else(|| "image/png".to_string()),
        })
    }

    def.name = req.name;
    def.base_color = req.base_color;
    def.perceptual_roughness = req.perceptual_roughness;
    def.metallic = req.metallic;
    def.reflectance = req.reflectance;
    def.specular_tint = req.specular_tint;
    def.emissive = req.emissive;
    def.emissive_exposure_weight = req.emissive_exposure_weight;
    def.diffuse_transmission = req.diffuse_transmission;
    def.specular_transmission = req.specular_transmission;
    def.thickness = req.thickness;
    def.ior = req.ior;
    def.attenuation_distance = req.attenuation_distance;
    def.attenuation_color = req.attenuation_color;
    def.clearcoat = req.clearcoat;
    def.clearcoat_perceptual_roughness = req.clearcoat_perceptual_roughness;
    def.anisotropy_strength = req.anisotropy_strength;
    def.anisotropy_rotation = req.anisotropy_rotation_deg.to_radians();
    def.spec_ref = req.spec_ref.map(crate::curation::AssetId::new);
    def.alpha_mode = parse_alpha_mode(&req.alpha_mode);
    def.alpha_cutoff = req.alpha_cutoff;
    def.double_sided = req.double_sided;
    def.unlit = req.unlit;
    def.fog_enabled = req.fog_enabled;
    def.depth_bias = req.depth_bias;
    def.uv_scale = req.uv_scale;
    def.uv_offset = req.uv_offset;
    def.uv_rotation = req.uv_rotation_deg.to_radians();
    def.uv_flip = req.uv_flip;
    def.texture_projection = parse_texture_projection(&req.texture_projection)
        .unwrap_or(crate::plugins::materials::TextureProjection::Uv);
    def.texture_blend_sharpness = req.texture_blend_sharpness;
    def.base_color_texture = to_texture_ref(req.base_color_texture, req.base_color_texture_mime);
    def.normal_map_texture = to_texture_ref(req.normal_map_texture, req.normal_map_texture_mime);
    def.metallic_roughness_texture = to_texture_ref(
        req.metallic_roughness_texture,
        req.metallic_roughness_texture_mime,
    );
    def.emissive_texture = to_texture_ref(req.emissive_texture, req.emissive_texture_mime);
    def.occlusion_texture = to_texture_ref(req.occlusion_texture, req.occlusion_texture_mime);
}

#[cfg(feature = "model-api")]
fn parse_alpha_mode(s: &str) -> crate::plugins::materials::MaterialAlphaMode {
    use crate::plugins::materials::MaterialAlphaMode;
    match s.to_lowercase().as_str() {
        "mask" => MaterialAlphaMode::Mask,
        "blend" => MaterialAlphaMode::Blend,
        "premultiplied" => MaterialAlphaMode::Premultiplied,
        "add" => MaterialAlphaMode::Add,
        _ => MaterialAlphaMode::Opaque,
    }
}

// --- Selection Handlers ---

#[cfg(feature = "model-api")]
fn handle_get_instance_info(world: &World) -> InstanceInfo {
    let mut info = InstanceInfo::from(world.resource::<ModelApiRuntimeInfo>());
    info.local_project_storage = match crate::plugins::persistence::default_project_directory() {
        Ok(directory) => {
            serde_json::json!({"available":true,"default_directory":directory,"save_tool":"save_project","save_arguments":{},"open_tool":"load_project","note":"Omitting path saves the current file or creates a unique app-owned file. Keep the returned path for reopening. Storage lifetime follows the deployment configuration."})
        }
        Err(reason) => serde_json::json!({"available":false,"reason":reason}),
    };
    if let Some(store) = world.get_resource::<crate::plugins::curation::CurationReleaseStore>() {
        info.installed_app_remedies = store.installed_apps();
    }
    #[cfg(target_arch = "wasm32")]
    if let Some(title) = world
        .iter_entities()
        .filter_map(|e| e.get::<Window>())
        .next()
        .map(|w| w.title.clone())
    {
        info.app_name = title;
    }

    if let Some(releases) =
        world.get_resource::<crate::curation::corpus_release::InstalledCorpusReleases>()
    {
        info.shared_corpus_releases = releases.0.values().cloned().collect();
    }
    if let Some(document) = world.get_resource::<DocumentState>() {
        info.current_document_path = document
            .current_path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned());
        info.document_dirty = document.dirty;
    }
    if let Some(guidance) = world.get_resource::<AuthoringGuidance>() {
        if !guidance.is_empty() {
            info.authoring_guidance_id = Some(guidance.guidance_id.clone());
            info.authoring_guidance_version = Some(guidance.version);
            info.harness_drift_note = Some(format!(
                "This running app serves authoring guidance {} version {}. Treat this live MCP value as authoritative; if checkout docs/source claim a newer version, rebuild/restart before authoring.",
                guidance.guidance_id, guidance.version
            ));
        }
    }
    info
}

#[cfg(feature = "model-api")]
fn handle_get_selection(world: &mut World) -> Vec<u64> {
    let selected: Vec<(Entity, u64)> = {
        let mut query = world.query_filtered::<(Entity, &ElementId), With<Selected>>();
        query
            .iter(world)
            .map(|(entity, id)| (entity, id.0))
            .collect()
    };
    let registry = world.resource::<CapabilityRegistry>();
    selected
        .into_iter()
        .filter_map(|(entity, id)| registry.is_user_facing_entity(world, entity).then_some(id))
        .collect()
}

#[cfg(feature = "model-api")]
fn handle_set_selection(world: &mut World, element_ids: Vec<u64>) -> Result<Vec<u64>, String> {
    use std::collections::HashSet;

    let target_ids: HashSet<ElementId> = element_ids.iter().copied().map(ElementId).collect();

    // Verify every requested entity exists. User-facing eligibility is checked
    // after selection redirection so an internal authored feature may proxy to
    // the semantic product that users actually manipulate (for example, a
    // native wall opening filled by an architectural window occurrence).
    for eid in &target_ids {
        ensure_entity_exists(world, *eid)?;
    }

    // Remove Selected from all currently selected entities
    let currently_selected: Vec<Entity> = {
        let mut query = world.query_filtered::<Entity, With<Selected>>();
        query.iter(world).collect()
    };
    for entity in currently_selected {
        world.entity_mut(entity).remove::<Selected>();
    }

    // Add Selected to target entities
    let mut target_entities = HashSet::new();
    for eid in &target_ids {
        if let Some(entity) = find_entity_by_element_id(world, *eid) {
            // The caller named this element by id, so honour it. Viewport hit
            // resolution promotes to the enclosing top-level group, which would
            // turn every `set_selection` on a group, wall or opening into a
            // selection of the outermost group instead.
            if let Some(target) = retain_selected_entity(world, entity) {
                let Some(target_id) = world.get::<ElementId>(target).copied() else {
                    return Err(format!(
                        "Selection target for entity {} has no authored element ID",
                        eid.0
                    ));
                };
                ensure_user_editable_entity(world, target_id, "selected")?;
                target_entities.insert(target);
            }
        }
    }

    let mut result_ids = Vec::new();
    for entity in target_entities {
        if let Some(element_id) = world.get::<ElementId>(entity).copied() {
            world.entity_mut(entity).insert(Selected);
            result_ids.push(element_id.0);
        }
    }
    result_ids.sort();
    Ok(result_ids)
}

#[cfg(feature = "model-api")]
fn handle_list_subobjects(
    world: &mut World,
    element_id: u64,
) -> Result<Vec<SelectableSubobjectInfo>, String> {
    let eid = ElementId(element_id);
    ensure_user_editable_entity(world, eid, "subobject listing")?;
    let entity = find_entity_by_element_id(world, eid)
        .ok_or_else(|| format!("Element {element_id} not found"))?;
    let entity_ref = world
        .get_entity(entity)
        .map_err(|_| format!("Element {element_id} entity is not available"))?;
    if let Some(body) = entity_ref.get::<crate::plugins::modeling::planar_body::PlanarBody>() {
        let display = entity_ref.get::<SubobjectDisplayOverrides>();
        let mut refs: Vec<_> = body
            .surfaces
            .iter()
            .filter_map(|surface| surface.reference.clone())
            .map(|face| SelectableSubobjectRef::Face { element_id, face })
            .collect();
        refs.extend(
            body.boundary_edges(4096)
                .unwrap_or_default()
                .into_iter()
                .map(|(edge, _, _)| SelectableSubobjectRef::Edge { element_id, edge }),
        );
        return Ok(refs.into_iter().map(|reference| {
            let is_edge=matches!(&reference,SelectableSubobjectRef::Edge{..});
            let hidden=if let SelectableSubobjectRef::Edge{edge,..}=&reference {display.is_some_and(|o|o.is_edge_hidden(edge))} else {false};
            let editable=crate::plugins::modeling::boundary_edit::resolve(world,&reference).is_some();
            SelectableSubobjectInfo { label:reference.label(),reference,owner_element_id:element_id,selectable:!hidden,supports_transform:editable,supports_visibility_override:is_edge,hidden,
                unsupported_reason:(!editable).then(||"This boundary is generated; edit the owning object's parameters. Supported opening boundaries use modeling.edit_boundary or G; hiding changes display only.".into()) }
        }).collect());
    }
    let Some(mesh) = evaluated_subobject_mesh(&entity_ref) else {
        return Ok(vec![SelectableSubobjectInfo {
            reference: SelectableSubobjectRef::Entity { element_id },
            label: format!("entity:{element_id}"),
            owner_element_id: element_id,
            selectable: true,
            supports_transform: true,
            supports_visibility_override: false,
            hidden: false,
            unsupported_reason: Some(
                "Entity has no evaluated face/edge interaction body.".to_string(),
            ),
        }]);
    };

    let mut out = Vec::new();
    for face_index in 0..mesh.faces.len() as u32 {
        if mesh.faces[face_index as usize].half_edge == u32::MAX {
            continue;
        }
        if let Some(face_ref) = generated_face_ref_for_entity(&entity_ref, FaceId(face_index)) {
            out.push(SelectableSubobjectInfo {
                label: format!("face:{}", face_ref.label()),
                reference: SelectableSubobjectRef::Face {
                    element_id,
                    face: face_ref,
                },
                owner_element_id: element_id,
                selectable: true,
                supports_transform: true,
                supports_visibility_override: false,
                hidden: false,
                unsupported_reason: None,
            });
        }
    }

    let display_overrides = entity_ref.get::<SubobjectDisplayOverrides>();
    for canonical in canonical_edge_indices(&mesh) {
        let edge_ref = generated_edge_ref_for_half_edge(&mesh, &entity_ref, canonical);
        let hidden = display_overrides.is_some_and(|overrides| overrides.is_edge_hidden(&edge_ref));
        out.push(SelectableSubobjectInfo {
            label: edge_ref.label(),
            reference: SelectableSubobjectRef::Edge {
                element_id,
                edge: edge_ref,
            },
            owner_element_id: element_id,
            selectable: !hidden,
            supports_transform: false,
            supports_visibility_override: true,
            hidden,
            unsupported_reason: hidden.then(|| {
                "Hidden generated edges remain addressable by stable ref but are not viewport-pickable until shown."
                    .to_string()
            }),
        });
    }

    Ok(out)
}

#[cfg(feature = "model-api")]
fn handle_get_subobject_selection(world: &mut World) -> Vec<SelectableSubobjectRef> {
    if let Some(selection) = world.get_resource::<SubobjectSelection>() {
        if !selection.refs.is_empty() {
            return selection.refs.clone();
        }
    }
    handle_get_selection(world)
        .into_iter()
        .map(|element_id| SelectableSubobjectRef::Entity { element_id })
        .collect()
}

#[cfg(feature = "model-api")]
fn handle_set_subobject_selection(
    world: &mut World,
    refs: Vec<SelectableSubobjectRef>,
) -> Result<Vec<SelectableSubobjectRef>, String> {
    validate_subobject_refs(world, &refs)?;
    let entity_ids: Vec<u64> = refs
        .iter()
        .filter_map(|reference| match reference {
            SelectableSubobjectRef::Entity { element_id } => Some(*element_id),
            _ => None,
        })
        .collect();
    if !entity_ids.is_empty() {
        handle_set_selection(world, entity_ids)?;
    }
    world.insert_resource(SubobjectSelection { refs: refs.clone() });
    Ok(refs)
}

#[cfg(feature = "model-api")]
fn handle_expand_subobject_selection(
    world: &mut World,
    reference: SelectableSubobjectRef,
    mode: &str,
) -> Result<Vec<SelectableSubobjectRef>, String> {
    validate_subobject_refs(world, std::slice::from_ref(&reference))?;

    let element_id = reference.element_id();
    let entity = find_entity_by_element_id(world, ElementId(element_id))
        .ok_or_else(|| format!("Element {element_id} not found"))?;
    let entity_ref = world
        .get_entity(entity)
        .map_err(|_| format!("Element {element_id} entity is not available"))?;
    if let Some(body) = entity_ref.get::<crate::plugins::modeling::planar_body::PlanarBody>() {
        let edges = body
            .boundary_edges(4096)
            .ok_or("Boundary topology exceeds the interactive limit")?;
        let adjacent = |edge: &GeneratedEdgeRef| -> Vec<GeneratedFaceRef> {
            match edge {
                GeneratedEdgeRef::BetweenFaces { first, second, .. } => {
                    vec![first.clone(), second.clone()]
                }
                GeneratedEdgeRef::BoundaryOfFace { face, .. } => vec![face.clone()],
                _ => vec![],
            }
        };
        let mut refs = match (&reference, mode) {
            (SelectableSubobjectRef::Face { face, .. }, "bounding_edges") => edges
                .iter()
                .filter(|(edge, _, _)| adjacent(edge).contains(face))
                .map(|(edge, _, _)| SelectableSubobjectRef::Edge {
                    element_id,
                    edge: edge.clone(),
                })
                .collect::<Vec<_>>(),
            (SelectableSubobjectRef::Edge { edge, .. }, "connected_faces") => adjacent(edge)
                .into_iter()
                .map(|face| SelectableSubobjectRef::Face { element_id, face })
                .collect(),
            (_, "all_connected") => handle_list_subobjects(world, element_id)?
                .into_iter()
                .map(|s| s.reference)
                .collect(),
            _ => {
                return Err(
                    "Use bounding_edges for faces, connected_faces for edges, or all_connected"
                        .into(),
                );
            }
        };
        refs.sort_by_key(SelectableSubobjectRef::label);
        refs.dedup();
        return Ok(refs);
    }
    let Some(mesh) = evaluated_subobject_mesh(&entity_ref) else {
        return Err(format!(
            "Element {element_id} has no evaluated subobject topology to expand"
        ));
    };

    let mut refs = Vec::new();
    match (&reference, mode) {
        (SelectableSubobjectRef::Face { face, .. }, "bounding_edges") => {
            let face_id = resolve_face_ref(&entity_ref, &mesh, face)
                .ok_or_else(|| format!("Face '{}' was not found", face.label()))?;
            for half_edge in mesh.edges_of_face(face_id.0) {
                refs.push(SelectableSubobjectRef::Edge {
                    element_id,
                    edge: generated_edge_ref_for_half_edge(
                        &mesh,
                        &entity_ref,
                        canonical_half_edge_index(&mesh, half_edge),
                    ),
                });
            }
        }
        (SelectableSubobjectRef::Edge { edge, .. }, "connected_faces") => {
            let half_edge = resolve_edge_ref(&entity_ref, &mesh, edge)
                .ok_or_else(|| format!("Edge '{}' was not found", edge.label()))?;
            let (face_a, face_b) = mesh.faces_adjacent_to_edge(half_edge);
            for face_id in [Some(face_a), face_b].into_iter().flatten() {
                if let Some(face_ref) = generated_face_ref_for_entity(&entity_ref, FaceId(face_id))
                {
                    refs.push(SelectableSubobjectRef::Face {
                        element_id,
                        face: face_ref,
                    });
                }
            }
        }
        (
            SelectableSubobjectRef::Face { .. } | SelectableSubobjectRef::Edge { .. },
            "all_connected",
        ) => {
            refs = handle_list_subobjects(world, element_id)?
                .into_iter()
                .map(|info| info.reference)
                .collect();
        }
        (SelectableSubobjectRef::Face { .. }, other) => {
            return Err(format!(
                "Unsupported face expansion mode '{other}'. Use bounding_edges or all_connected."
            ));
        }
        (SelectableSubobjectRef::Edge { .. }, other) => {
            return Err(format!(
                "Unsupported edge expansion mode '{other}'. Use connected_faces or all_connected."
            ));
        }
        _ => {
            return Err(
                "Only face and edge subobject refs support expansion in PP-SUBSEL-1.".to_string(),
            );
        }
    }

    refs.sort_by_key(SelectableSubobjectRef::label);
    refs.dedup();
    Ok(refs)
}

#[cfg(feature = "model-api")]
fn handle_apply_subobject_edit(
    world: &mut World,
    reference: SelectableSubobjectRef,
    operation: String,
    parameters: Value,
) -> Result<SubobjectEditResult, String> {
    validate_subobject_refs(world, std::slice::from_ref(&reference))?;
    if matches!(
        operation.as_str(),
        "move" | "push_pull" | "erase" | "delete" | "close" | "hide" | "show"
    ) && (matches!(operation.as_str(), "hide" | "show")
        || crate::plugins::modeling::boundary_edit::resolve(world, &reference).is_some())
    {
        crate::plugins::modeling::boundary_edit::execute(
            world,
            reference.clone(),
            &operation,
            &parameters,
        )?;
        flush_model_api_write_pipeline(world);
        let edit_plan_kind = if matches!(operation.as_str(), "hide" | "show") {
            "generated_edge_display_override"
        } else {
            "authored_boundary_plan"
        };
        return Ok(SubobjectEditResult {
            reference,
            operation,
            applied: true,
            edit_plan_kind: edit_plan_kind.into(),
            unsupported_reason: None,
        });
    }

    if let SelectableSubobjectRef::Edge { element_id, edge } = &reference {
        if let Some(hidden) = subobject_visibility_target(&operation, &parameters)? {
            apply_edge_visibility_override(world, *element_id, edge.clone(), hidden)?;
            return Ok(SubobjectEditResult {
                reference,
                operation,
                applied: true,
                edit_plan_kind: "generated_edge_display_override".to_string(),
                unsupported_reason: None,
            });
        }
    }

    let (edit_plan_kind, unsupported_reason) = match &reference {
        SelectableSubobjectRef::Entity { .. } => (
            "entity_command_redirect".to_string(),
            Some("Use transform, set_property, or delete_entities for whole-entity edits.".to_string()),
        ),
        SelectableSubobjectRef::Handle { .. } => (
            "handle_edit_plan_missing".to_string(),
            Some("Handle-level API edit plans are not implemented in this PP-SUBSEL-1 slice.".to_string()),
        ),
        SelectableSubobjectRef::Face { .. } => (
            "face_edit_plan_missing".to_string(),
            Some("Face edits are available through viewport push/pull; Model API face edit plans are a follow-on slice.".to_string()),
        ),
        SelectableSubobjectRef::Edge { .. } => (
            "edge_edit_plan_missing".to_string(),
            Some(format!(
                "Operation '{operation}' needs a representation-specific generated-edge edit plan before it can modify authored state."
            )),
        ),
    };
    Ok(SubobjectEditResult {
        reference,
        operation,
        applied: false,
        edit_plan_kind,
        unsupported_reason,
    })
}

#[cfg(feature = "model-api")]
fn subobject_visibility_target(
    operation: &str,
    parameters: &Value,
) -> Result<Option<bool>, String> {
    match operation {
        "hide" => Ok(Some(true)),
        "show" => Ok(Some(false)),
        "set_visibility" | "visibility" => {
            if let Some(hidden) = parameters.get("hidden").and_then(Value::as_bool) {
                return Ok(Some(hidden));
            }
            if let Some(visible) = parameters.get("visible").and_then(Value::as_bool) {
                return Ok(Some(!visible));
            }
            Err("Visibility edits require boolean 'hidden' or 'visible' parameter.".to_string())
        }
        _ => Ok(None),
    }
}

#[cfg(feature = "model-api")]
fn apply_edge_visibility_override(
    world: &mut World,
    element_id: u64,
    edge: GeneratedEdgeRef,
    hidden: bool,
) -> Result<(), String> {
    let before = capture_snapshot_by_id(world, ElementId(element_id))?;
    let mut overrides = before.subobject_display_overrides().unwrap_or_default();
    overrides.set_edge_hidden(edge, hidden);
    let after =
        before.set_subobject_display_overrides((!overrides.is_empty()).then_some(overrides))?;
    send_event(
        world,
        ApplyEntityChangesCommand {
            label: if hidden {
                "Hide generated edge"
            } else {
                "Show generated edge"
            },
            before: vec![before],
            after: vec![after],
        },
    );
    flush_model_api_write_pipeline(world);
    Ok(())
}

#[cfg(feature = "model-api")]
fn validate_subobject_refs(world: &World, refs: &[SelectableSubobjectRef]) -> Result<(), String> {
    for reference in refs {
        let eid = ElementId(reference.element_id());
        ensure_user_editable_entity(world, eid, "subobject selection")?;
        let entity = find_entity_by_element_id_readonly(world, eid)
            .ok_or_else(|| format!("Element {} not found", eid.0))?;
        let entity_ref = world
            .get_entity(entity)
            .map_err(|_| format!("Element {} entity is not available", eid.0))?;
        match reference {
            SelectableSubobjectRef::Entity { .. } => {}
            SelectableSubobjectRef::Handle { .. } => {}
            SelectableSubobjectRef::Face { face, .. } => {
                if let Some(body) =
                    entity_ref.get::<crate::plugins::modeling::planar_body::PlanarBody>()
                {
                    if body
                        .surfaces
                        .iter()
                        .any(|surface| surface.reference.as_ref() == Some(face))
                    {
                        continue;
                    }
                    return Err(format!(
                        "Element {} has no surface '{}'",
                        eid.0,
                        face.label()
                    ));
                }
                let Some(mesh) = evaluated_subobject_mesh(&entity_ref) else {
                    return Err(format!("Element {} has no selectable faces", eid.0));
                };
                if resolve_face_ref(&entity_ref, &mesh, face).is_none() {
                    return Err(format!("Element {} has no face '{}'", eid.0, face.label()));
                }
            }
            SelectableSubobjectRef::Edge { edge, .. } => {
                if let Some(body) =
                    entity_ref.get::<crate::plugins::modeling::planar_body::PlanarBody>()
                {
                    if body
                        .boundary_edges(4096)
                        .unwrap_or_default()
                        .iter()
                        .any(|(candidate, _, _)| candidate == edge)
                    {
                        continue;
                    }
                    return Err(format!("Element {} has no edge '{}'", eid.0, edge.label()));
                }
                let Some(mesh) = evaluated_subobject_mesh(&entity_ref) else {
                    return Err(format!("Element {} has no selectable edges", eid.0));
                };
                if resolve_edge_ref(&entity_ref, &mesh, edge).is_none() {
                    return Err(format!("Element {} has no edge '{}'", eid.0, edge.label()));
                }
            }
        }
    }
    Ok(())
}

#[cfg(feature = "model-api")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpatialAxis {
    X,
    Y,
    Z,
}

#[cfg(feature = "model-api")]
impl SpatialAxis {
    fn parse(value: &str) -> ApiResult<Self> {
        match value.to_ascii_lowercase().as_str() {
            "x" => Ok(Self::X),
            "y" => Ok(Self::Y),
            "z" => Ok(Self::Z),
            _ => Err(format!("Invalid axis '{value}'. Valid axes: x, y, z")),
        }
    }

    fn unit_vector(self) -> Vec3 {
        match self {
            Self::X => Vec3::X,
            Self::Y => Vec3::Y,
            Self::Z => Vec3::Z,
        }
    }

    fn component(self, value: Vec3) -> f32 {
        match self {
            Self::X => value.x,
            Self::Y => value.y,
            Self::Z => value.z,
        }
    }

    fn bounds_min(self, bounds: crate::authored_entity::EntityBounds) -> f32 {
        self.component(bounds.min)
    }

    fn bounds_max(self, bounds: crate::authored_entity::EntityBounds) -> f32 {
        self.component(bounds.max)
    }
}

#[cfg(feature = "model-api")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpatialAlignMode {
    Min,
    Max,
    Center,
}

#[cfg(feature = "model-api")]
impl SpatialAlignMode {
    fn parse(value: &str) -> ApiResult<Self> {
        match value.to_ascii_lowercase().as_str() {
            "min" => Ok(Self::Min),
            "max" => Ok(Self::Max),
            "center" => Ok(Self::Center),
            _ => Err(format!(
                "Invalid align mode '{value}'. Valid modes: min, max, center"
            )),
        }
    }

    fn coordinate(self, axis: SpatialAxis, bounds: crate::authored_entity::EntityBounds) -> f32 {
        match self {
            Self::Min => axis.bounds_min(bounds),
            Self::Max => axis.bounds_max(bounds),
            Self::Center => axis.component(bounds.center()),
        }
    }
}

#[cfg(feature = "model-api")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpatialDistributeMode {
    Spacing,
    Gap,
}

#[cfg(feature = "model-api")]
impl SpatialDistributeMode {
    fn parse(value: &str) -> ApiResult<Self> {
        match value.to_ascii_lowercase().as_str() {
            "spacing" => Ok(Self::Spacing),
            "gap" => Ok(Self::Gap),
            _ => Err(format!(
                "Invalid distribute mode '{value}'. Valid modes: spacing, gap"
            )),
        }
    }
}

#[cfg(feature = "model-api")]
#[derive(Debug, Clone)]
struct SpatialEntityPlan {
    element_id: ElementId,
    snapshot: BoxedEntity,
    bounds: crate::authored_entity::EntityBounds,
    locked: bool,
}

#[cfg(feature = "model-api")]
fn handle_align_preview(
    world: &mut World,
    request: AlignRequest,
) -> ApiResult<Vec<SpatialPreviewEntry>> {
    preview_align(world, &request).map(|(entries, _, _)| entries)
}

#[cfg(feature = "model-api")]
fn handle_align_execute(
    world: &mut World,
    request: AlignRequest,
) -> ApiResult<Vec<SpatialPreviewEntry>> {
    let (entries, before, after) = preview_align(world, &request)?;
    apply_spatial_preview(world, "Align selection", before, after);
    Ok(entries)
}

#[cfg(feature = "model-api")]
fn handle_distribute_preview(
    world: &mut World,
    request: DistributeRequest,
) -> ApiResult<Vec<SpatialPreviewEntry>> {
    preview_distribute(world, &request).map(|(entries, _, _)| entries)
}

#[cfg(feature = "model-api")]
fn handle_distribute_execute(
    world: &mut World,
    request: DistributeRequest,
) -> ApiResult<Vec<SpatialPreviewEntry>> {
    let (entries, before, after) = preview_distribute(world, &request)?;
    apply_spatial_preview(world, "Distribute selection", before, after);
    Ok(entries)
}

#[cfg(feature = "model-api")]
fn preview_align(
    world: &World,
    request: &AlignRequest,
) -> ApiResult<(Vec<SpatialPreviewEntry>, Vec<BoxedEntity>, Vec<BoxedEntity>)> {
    let axis = SpatialAxis::parse(&request.axis)?;
    let mode = SpatialAlignMode::parse(&request.mode)?;
    let plans = gather_spatial_entity_plans(world, &request.element_ids)?;

    if plans.is_empty() {
        return Ok((Vec::new(), Vec::new(), Vec::new()));
    }

    let reference_bounds = match (request.reference_element_id, request.reference_value) {
        (_, Some(value)) => Some(value),
        (Some(element_id), None) => {
            let snapshot = capture_snapshot_by_id(world, ElementId(element_id))?;
            Some(mode.coordinate(axis, alignment_bounds(&snapshot)))
        }
        (None, None) => None,
    };

    let aggregate_bounds = plans
        .iter()
        .map(|plan| plan.bounds)
        .reduce(|acc, bounds| merge_bounds(Some(acc), bounds))
        .expect("plans is not empty");
    let target_value = reference_bounds.unwrap_or_else(|| mode.coordinate(axis, aggregate_bounds));

    let mut entries = Vec::with_capacity(plans.len());
    let mut before = Vec::new();
    let mut after = Vec::new();

    for plan in plans {
        let current_position = plan.snapshot.center().to_array();
        let proposed_snapshot =
            if plan.locked || Some(plan.element_id.0) == request.reference_element_id {
                plan.snapshot.clone()
            } else {
                let current_value = mode.coordinate(axis, plan.bounds);
                let delta = target_value - current_value;
                if delta.abs() < 1e-5 {
                    plan.snapshot.clone()
                } else {
                    plan.snapshot.translate_by(axis.unit_vector() * delta)
                }
            };

        if proposed_snapshot != plan.snapshot {
            before.push(plan.snapshot.clone());
            after.push(proposed_snapshot.clone());
        }

        entries.push(SpatialPreviewEntry {
            element_id: plan.element_id.0,
            current_position,
            proposed_position: proposed_snapshot.center().to_array(),
        });
    }

    Ok((entries, before, after))
}

#[cfg(feature = "model-api")]
fn preview_distribute(
    world: &World,
    request: &DistributeRequest,
) -> ApiResult<(Vec<SpatialPreviewEntry>, Vec<BoxedEntity>, Vec<BoxedEntity>)> {
    let axis = SpatialAxis::parse(&request.axis)?;
    let mode = SpatialDistributeMode::parse(&request.mode)?;
    let plans = gather_spatial_entity_plans(world, &request.element_ids)?;
    let movable_count = plans.iter().filter(|plan| !plan.locked).count();
    if movable_count < 3 {
        return Err("Distribute requires at least three movable entities".to_string());
    }

    let mut unlocked: Vec<&SpatialEntityPlan> = plans.iter().filter(|plan| !plan.locked).collect();
    unlocked.sort_by(|a, b| {
        axis.component(a.bounds.center())
            .total_cmp(&axis.component(b.bounds.center()))
    });

    let mut target_centers = std::collections::HashMap::<u64, f32>::new();
    match mode {
        SpatialDistributeMode::Spacing => {
            let first = unlocked.first().expect("at least three movable entities");
            let first_center = axis.component(first.bounds.center());
            let last_center = axis.component(unlocked.last().expect("non-empty").bounds.center());
            let step = request
                .value
                .unwrap_or_else(|| (last_center - first_center) / (unlocked.len() - 1) as f32);
            for (index, plan) in unlocked.iter().enumerate() {
                target_centers.insert(plan.element_id.0, first_center + step * index as f32);
            }
        }
        SpatialDistributeMode::Gap => {
            let first = unlocked.first().expect("at least three movable entities");
            let first_min = axis.bounds_min(first.bounds);
            let gap = if let Some(value) = request.value {
                value
            } else {
                let last = unlocked.last().expect("non-empty");
                let span = axis.bounds_max(last.bounds) - first_min;
                let total_size: f32 = unlocked
                    .iter()
                    .map(|plan| axis.bounds_max(plan.bounds) - axis.bounds_min(plan.bounds))
                    .sum();
                (span - total_size) / (unlocked.len() - 1) as f32
            };
            let mut current_min = first_min;
            for plan in unlocked {
                let size = axis.bounds_max(plan.bounds) - axis.bounds_min(plan.bounds);
                target_centers.insert(plan.element_id.0, current_min + size * 0.5);
                current_min += size + gap;
            }
        }
    }

    let mut entries = Vec::with_capacity(plans.len());
    let mut before = Vec::new();
    let mut after = Vec::new();
    for plan in plans {
        let current_position = plan.snapshot.center().to_array();
        let proposed_snapshot = if plan.locked {
            plan.snapshot.clone()
        } else if let Some(target_center) = target_centers.get(&plan.element_id.0) {
            let current_center = axis.component(plan.bounds.center());
            let delta = *target_center - current_center;
            if delta.abs() < 1e-5 {
                plan.snapshot.clone()
            } else {
                plan.snapshot.translate_by(axis.unit_vector() * delta)
            }
        } else {
            plan.snapshot.clone()
        };

        if proposed_snapshot != plan.snapshot {
            before.push(plan.snapshot.clone());
            after.push(proposed_snapshot.clone());
        }

        entries.push(SpatialPreviewEntry {
            element_id: plan.element_id.0,
            current_position,
            proposed_position: proposed_snapshot.center().to_array(),
        });
    }

    Ok((entries, before, after))
}

#[cfg(feature = "model-api")]
fn gather_spatial_entity_plans(
    world: &World,
    element_ids: &[u64],
) -> ApiResult<Vec<SpatialEntityPlan>> {
    let mut plans = Vec::with_capacity(element_ids.len());
    for element_id in element_ids {
        let element_id = ElementId(*element_id);
        let snapshot = capture_snapshot_by_id(world, element_id)?;
        let entity = find_entity_by_element_id_readonly(world, element_id)
            .ok_or_else(|| format!("Entity {} not found", element_id.0))?;
        let locked = crate::plugins::layers::entity_on_locked_layer(world, entity);
        plans.push(SpatialEntityPlan {
            element_id,
            bounds: alignment_bounds(&snapshot),
            snapshot,
            locked,
        });
    }
    Ok(plans)
}

#[cfg(feature = "model-api")]
#[cfg(feature = "model-api")]
fn alignment_bounds(snapshot: &BoxedEntity) -> crate::authored_entity::EntityBounds {
    snapshot.bounds().unwrap_or_else(|| {
        let center = snapshot.center();
        crate::authored_entity::EntityBounds {
            min: center,
            max: center,
        }
    })
}

#[cfg(feature = "model-api")]
fn apply_spatial_preview(
    world: &mut World,
    label: &'static str,
    before: Vec<BoxedEntity>,
    after: Vec<BoxedEntity>,
) {
    if before.is_empty() {
        return;
    }

    send_event(
        world,
        ApplyEntityChangesCommand {
            label,
            before,
            after,
        },
    );
    flush_model_api_write_pipeline(world);
}

// --- Face Subdivision Handler ---

#[cfg(feature = "model-api")]
fn handle_split_box_face(
    world: &mut World,
    element_id: u64,
    face_id: u32,
    split_position: f32,
) -> Result<SplitResult, String> {
    use crate::authored_entity::AuthoredEntity;
    use crate::capability_registry::FaceId;
    use crate::plugins::identity::ElementIdAllocator;
    use crate::plugins::modeling::{
        composite_solid::{CompositeSolid, SharedFace},
        generic_snapshot::PrimitiveSnapshot,
        group::GroupSnapshot,
        primitives::{BoxPrimitive, ShapeRotation},
    };

    if face_id > 5 {
        return Err(format!(
            "Invalid face_id {face_id}: must be 0-5 (-X,+X,-Y,+Y,-Z,+Z)"
        ));
    }
    if split_position <= 0.0 || split_position >= 1.0 {
        return Err(format!(
            "split_position must be strictly between 0.0 and 1.0, got {split_position}"
        ));
    }

    let eid = ElementId(element_id);
    let entity = find_entity_by_element_id(world, eid)
        .ok_or_else(|| format!("Entity not found: {element_id}"))?;

    // Read box primitive and rotation
    let box_prim = world
        .get::<BoxPrimitive>(entity)
        .cloned()
        .ok_or_else(|| format!("Entity {element_id} is not a box primitive"))?;
    let rotation = world
        .get::<ShapeRotation>(entity)
        .copied()
        .unwrap_or_default();

    let face = FaceId(face_id);
    let (face_axis, _face_sign) = face.box_axis_sign();

    // The two tangent axes of this face
    let tangent_axes: [usize; 2] = match face_axis {
        0 => [1, 2],
        1 => [0, 2],
        _ => [0, 1],
    };

    // For a face split, we split perpendicular to one of the tangent axes.
    // We use the first tangent axis as the split axis.
    let split_axis = tangent_axes[0];

    let half = [
        box_prim.half_extents.x,
        box_prim.half_extents.y,
        box_prim.half_extents.z,
    ];

    // Map 0.0-1.0 to the box extent range [-half, +half]
    let split_pos = -half[split_axis] + split_position * 2.0 * half[split_axis];

    // Compute the two new boxes
    let half_a = (split_pos + half[split_axis]) * 0.5;
    let half_b = (half[split_axis] - split_pos) * 0.5;
    let centre_a_local = (split_pos - half[split_axis]) * 0.5;
    let centre_b_local = (split_pos + half[split_axis]) * 0.5;

    let mut half_extents_a = box_prim.half_extents;
    let mut half_extents_b = box_prim.half_extents;
    let mut offset_a = Vec3::ZERO;
    let mut offset_b = Vec3::ZERO;

    match split_axis {
        0 => {
            half_extents_a.x = half_a;
            half_extents_b.x = half_b;
            offset_a.x = centre_a_local;
            offset_b.x = centre_b_local;
        }
        1 => {
            half_extents_a.y = half_a;
            half_extents_b.y = half_b;
            offset_a.y = centre_a_local;
            offset_b.y = centre_b_local;
        }
        _ => {
            half_extents_a.z = half_a;
            half_extents_b.z = half_b;
            offset_a.z = centre_a_local;
            offset_b.z = centre_b_local;
        }
    }

    let centre_a = box_prim.centre + rotation.0 * offset_a;
    let centre_b = box_prim.centre + rotation.0 * offset_b;

    let prim_a = BoxPrimitive {
        centre: centre_a,
        half_extents: half_extents_a,
    };
    let prim_b = BoxPrimitive {
        centre: centre_b,
        half_extents: half_extents_b,
    };

    let id_a = world.resource::<ElementIdAllocator>().next_id();
    let id_b = world.resource::<ElementIdAllocator>().next_id();
    let group_id = world.resource::<ElementIdAllocator>().next_id();

    let face_a = FaceId(split_axis as u32 * 2 + 1);
    let face_b = FaceId(split_axis as u32 * 2);

    let snapshot_a: PrimitiveSnapshot<BoxPrimitive> = PrimitiveSnapshot {
        element_id: id_a,
        primitive: prim_a,
        rotation,
        layer: None,
        material_assignment: None,
        opening_context: None,
        subobject_display_overrides: None,
    };
    let snapshot_b: PrimitiveSnapshot<BoxPrimitive> = PrimitiveSnapshot {
        element_id: id_b,
        primitive: prim_b,
        rotation,
        layer: None,
        material_assignment: None,
        opening_context: None,
        subobject_display_overrides: None,
    };
    let group_snapshot = GroupSnapshot {
        element_id: group_id,
        name: "Solid".to_string(),
        member_ids: vec![id_a, id_b],
        frame: GroupFrame::default(),
        composite: Some(CompositeSolid {
            shared_faces: vec![SharedFace {
                entity_a: id_a,
                face_a,
                entity_b: id_b,
                face_b,
            }],
        }),
        linked_model: None,
        cached_bounds: None,
    };

    // Begin undo group
    send_event(world, BeginCommandGroup { label: "Split Box" });

    // Delete original
    send_event(
        world,
        DeleteEntitiesCommand {
            element_ids: vec![eid],
        },
    );

    // Create two new boxes
    snapshot_a.apply_to(world);
    send_event(
        world,
        CreateEntityCommand {
            snapshot: snapshot_a.into(),
        },
    );

    snapshot_b.apply_to(world);
    send_event(
        world,
        CreateEntityCommand {
            snapshot: snapshot_b.into(),
        },
    );

    // Create the CompositeSolid group
    group_snapshot.apply_to(world);
    send_event(
        world,
        CreateEntityCommand {
            snapshot: group_snapshot.into(),
        },
    );

    // End undo group
    send_event(world, EndCommandGroup);

    flush_model_api_write_pipeline(world);

    Ok(SplitResult {
        box_a_element_id: id_a.0,
        box_b_element_id: id_b.0,
        group_element_id: group_id.0,
    })
}

// --- Screenshot Handler ---

#[cfg(feature = "model-api")]
fn handle_take_screenshot(
    world: &mut World,
    path: &str,
    include_ui: bool,
) -> Result<String, String> {
    use std::path::PathBuf;

    let path_buf = if path.trim().is_empty() {
        crate::plugins::persistence::default_project_directory()?
            .join("captures")
            .join(format!("capture-{}.png", uuid::Uuid::new_v4().simple()))
    } else {
        PathBuf::from(path)
    };
    let path_owned = path_buf.to_string_lossy().into_owned();
    if include_ui {
        crate::plugins::drawing_export::queue_app_window_export(world, &path_buf)?;
    } else {
        crate::plugins::drawing_export::queue_viewport_export(world, &path_buf)?;
    }

    Ok(path_owned)
}

/// Toggle the false-colour envelope pass. Presentation only: no authored data
/// changes, and every entity's real material is restored on disable.
#[cfg(feature = "model-api")]
fn handle_set_surface_debug_render(world: &mut World, enabled: bool) -> Result<bool, String> {
    let mut mode = world
        .get_resource_mut::<crate::plugins::surface_debug::SurfaceDebugRender>()
        .ok_or_else(|| "surface debug render is not available in this app".to_string())?;
    mode.enabled = enabled;
    Ok(enabled)
}

/// Derive an orthographic elevation profile from the authored meshes.
#[cfg(feature = "model-api")]
fn handle_get_elevation_profile(
    world: &mut World,
    direction: &str,
    resolution: Option<usize>,
) -> Result<serde_json::Value, String> {
    use crate::plugins::elevation_profile::{
        compute_elevation_profile, ElevationDirection, DEFAULT_RESOLUTION,
    };
    let direction = ElevationDirection::parse(direction).ok_or_else(|| {
        format!("unknown elevation direction '{direction}'; use north, south, east or west")
    })?;
    let profile =
        compute_elevation_profile(world, direction, resolution.unwrap_or(DEFAULT_RESOLUTION))
            .ok_or_else(|| "the model has no renderable geometry to project".to_string())?;
    serde_json::to_value(profile).map_err(|error| error.to_string())
}

/// Record what the author says each elevation will look like, before the
/// geometry exists. Stored on the assembly so it persists with the project and
/// is diffed against the built result by the `ElevationIntentFidelity`
/// validator.
#[cfg(feature = "model-api")]
fn handle_declare_elevation_intent(
    world: &mut World,
    element_id: Option<u64>,
    label: Option<String>,
    elevations: serde_json::Value,
) -> Result<serde_json::Value, String> {
    if !elevations.is_array() {
        return Err("`elevations` must be an array of per-elevation intent objects".to_string());
    }
    let declared = elevations.as_array().map(Vec::len).unwrap_or(0);

    // No target yet: the ordinary case, and the reason this tool takes no
    // element id. Declaring is meant to be the FIRST thing an author does, when
    // by definition nothing has been built to attach the description to.
    let Some(element_id) = element_id else {
        let intent_id = world
            .get_resource_or_insert_with(
                crate::plugins::elevation_intent::PendingElevationIntents::default,
            )
            .declare(label.clone(), elevations);
        return Ok(serde_json::json!({
            "intent_id": intent_id,
            "label": label,
            "declared_elevations": declared,
            "state": "pending",
            "next": "Author the semantic assembly, then bind this intent with bind_elevation_intent. Loaded capabilities may bind it automatically and validate their supported intent fields.",
        }));
    };

    bind_elevation_intent_to_assembly(world, element_id, elevations)?;
    Ok(serde_json::json!({
        "element_id": element_id,
        "declared_elevations": declared,
        "state": "bound",
        "next": "run_validation_v2 reports every elevation whose built result differs from what you declared here.",
    }))
}

/// Write an intent into the assembly's own parameters, where it persists with
/// the project and travels with the building it describes.
#[cfg(feature = "model-api")]
fn bind_elevation_intent_to_assembly(
    world: &mut World,
    element_id: u64,
    elevations: serde_json::Value,
) -> Result<(), String> {
    use crate::plugins::modeling::assembly::SemanticAssembly;

    let entity = find_entity_by_element_id(world, ElementId(element_id))
        .ok_or_else(|| format!("Entity {element_id} not found"))?;
    let mut assembly = world.get_mut::<SemanticAssembly>(entity).ok_or_else(|| {
        format!(
            "Entity {element_id} is not a semantic assembly. `create_assembly` returns both \
             `assembly_id` and `group_element_id`; elevation intent belongs on the \
             `assembly_id`. To declare an intent before any assembly exists, omit `element_id` \
             entirely - the intent is held until an assembly is there to bind it to."
        )
    })?;
    if let Some(map) = assembly.parameters.as_object_mut() {
        map.insert("elevation_intent".to_string(), elevations);
    } else {
        assembly.parameters = serde_json::json!({ "elevation_intent": elevations });
    }
    Ok(())
}

/// Attach a previously declared pending intent to a building assembly.
#[cfg(feature = "model-api")]
fn handle_bind_elevation_intent(
    world: &mut World,
    intent_id: u64,
    element_id: u64,
) -> Result<serde_json::Value, String> {
    let intent = world
        .get_resource_mut::<crate::plugins::elevation_intent::PendingElevationIntents>()
        .and_then(|mut pending| pending.take(intent_id))
        .ok_or_else(|| {
            format!("No pending elevation intent {intent_id}. It may already be bound, or was declared against an element_id and is already on that assembly.")
        })?;
    let declared = intent.elevations.as_array().map(Vec::len).unwrap_or(0);
    bind_elevation_intent_to_assembly(world, element_id, intent.elevations)?;
    Ok(serde_json::json!({
        "intent_id": intent_id,
        "element_id": element_id,
        "label": intent.label,
        "declared_elevations": declared,
        "state": "bound",
    }))
}

#[cfg(feature = "model-api")]
fn handle_export_drawing(world: &mut World, path: &str) -> Result<String, String> {
    #[cfg(target_arch = "wasm32")]
    {
        if std::path::Path::new(path)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        {
            crate::plugins::drawing_export::require_pdf_export_available(world)?;
        }
        return crate::plugins::drafting_sheet::export_sheet_to_data_url(
            world,
            path.into(),
            None,
            crate::plugins::drafting_sheet::ExportExtent::ViewContent,
        );
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let path_buf = crate::plugins::drawing_export::export_drawing_to_path(
            world,
            std::path::PathBuf::from(path),
        )?;
        Ok(path_buf.to_string_lossy().to_string())
    }
}

#[cfg(feature = "model-api")]
fn handle_export_drafting_sheet(
    world: &mut World,
    path: &str,
    scale_denominator: Option<f32>,
) -> Result<String, String> {
    #[cfg(target_arch = "wasm32")]
    return crate::plugins::drafting_sheet::export_sheet_to_data_url(
        world,
        path.into(),
        scale_denominator,
        crate::plugins::drafting_sheet::ExportExtent::DraftPaper,
    );
    #[cfg(not(target_arch = "wasm32"))]
    {
        let path_buf = crate::plugins::drafting_sheet::export_sheet_to_path_with_extent(
            world,
            std::path::PathBuf::from(path),
            scale_denominator,
            crate::plugins::drafting_sheet::ExportExtent::DraftPaper,
        )?;
        Ok(path_buf.to_string_lossy().to_string())
    }
}

#[cfg(feature = "model-api")]
fn handle_place_sheet_dimension(
    world: &mut World,
    request: PlaceSheetDimensionRequest,
) -> Result<u64, String> {
    use crate::plugins::drafting_sheet::{
        sheet_paper_to_world, sheet_view_from_active_camera, DEFAULT_MARGIN_MM,
        DEFAULT_SCALE_DENOMINATOR,
    };
    let scale = request
        .scale_denominator
        .unwrap_or(DEFAULT_SCALE_DENOMINATOR);
    let view = sheet_view_from_active_camera(world, scale, DEFAULT_MARGIN_MM).ok_or_else(|| {
        "no active orthographic camera — sheet dims require an ortho view".to_string()
    })?;

    let a_paper = Vec2::new(request.a[0], request.a[1]);
    let b_paper = Vec2::new(request.b[0], request.b[1]);
    let offset_paper = Vec2::new(request.offset[0], request.offset[1]);
    let midpoint_paper = (a_paper + b_paper) * 0.5;

    let a_world = sheet_paper_to_world(&view, a_paper)
        .ok_or_else(|| "degenerate sheet view — cannot inverse-project A".to_string())?;
    let b_world = sheet_paper_to_world(&view, b_paper)
        .ok_or_else(|| "degenerate sheet view — cannot inverse-project B".to_string())?;
    let mid_world = sheet_paper_to_world(&view, midpoint_paper)
        .ok_or_else(|| "degenerate sheet view — cannot inverse-project midpoint".to_string())?;
    let mid_plus_offset_world = sheet_paper_to_world(&view, midpoint_paper + offset_paper)
        .ok_or_else(|| "degenerate sheet view — cannot inverse-project offset".to_string())?;
    let offset_world = mid_plus_offset_world - mid_world;

    let direction = (b_world - a_world).try_normalize().unwrap_or(Vec3::X);
    let style = request
        .style
        .unwrap_or_else(|| "architectural_metric".to_string());

    let mut body = serde_json::json!({
        "type": "drafting_dimension",
        "kind": "linear",
        "direction": [direction.x, direction.y, direction.z],
        "a": [a_world.x, a_world.y, a_world.z],
        "b": [b_world.x, b_world.y, b_world.z],
        "offset": [offset_world.x, offset_world.y, offset_world.z],
        "style": style,
    });
    if let Some(text) = request.text_override {
        body["text_override"] = serde_json::Value::String(text);
    }

    handle_create_entity(world, body)
}

#[cfg(feature = "model-api")]
fn resolve_handle_position(
    world: &World,
    element_id: u64,
    handle_id: &str,
) -> Result<Vec3, String> {
    let handles = handle_list_handles(world, element_id)?;
    handles
        .into_iter()
        .find(|handle| handle.id == handle_id)
        .map(|handle| Vec3::new(handle.position.x, handle.position.y, handle.position.z))
        .ok_or_else(|| format!("Entity {element_id} has no handle '{handle_id}'"))
}

#[cfg(feature = "model-api")]
fn handle_place_dimension_between_handles(
    world: &mut World,
    request: PlaceDimensionBetweenHandlesRequest,
) -> Result<u64, String> {
    let start = resolve_handle_position(world, request.start_element_id, &request.start_handle_id)?;
    let end = resolve_handle_position(world, request.end_element_id, &request.end_handle_id)?;
    let line_point = constrained_handle_dimension_line_point(world, start, end, &request)
        .unwrap_or(request.line_point);
    let params = PlaceDimensionLineRequest {
        start: start.into(),
        end: end.into(),
        line_point,
        offset: request.offset,
        extension: request.extension,
        visible: request.visible,
        label: request.label,
        display_unit: request.display_unit,
        precision: request.precision,
    };
    handle_create_entity(world, create_dimension_line_request_json(&params))
}

#[cfg(feature = "model-api")]
fn constrained_handle_dimension_line_point(
    world: &World,
    start: Vec3,
    end: Vec3,
    request: &PlaceDimensionBetweenHandlesRequest,
) -> Option<Option<[f32; 3]>> {
    if request.start_element_id != request.end_element_id {
        return None;
    }
    let requested_line_point = request.line_point?;
    let bounds = capture_snapshot_by_id(world, ElementId(request.start_element_id))
        .ok()
        .and_then(|snapshot| snapshot.bounds())?;
    constrained_box_edge_dimension_line_point(
        start,
        end,
        Vec3::from_array(requested_line_point),
        bounds,
    )
    .map(|line_point| Some(line_point.into()))
}

#[cfg(feature = "model-api")]
fn handle_frame_model(world: &mut World) -> Result<BoundingBox, String> {
    let bounds = authored_model_bounds(world)
        .ok_or_else(|| "No authored entities with bounds available to frame".to_string())?;
    if !focus_orbit_camera_on_bounds(world, bounds) {
        return Err("No orbit camera available to frame the model".to_string());
    }
    Ok(BoundingBox {
        min: [bounds.min.x, bounds.min.y, bounds.min.z],
        max: [bounds.max.x, bounds.max.y, bounds.max.z],
    })
}

#[cfg(feature = "model-api")]
fn handle_frame_entities(world: &mut World, element_ids: &[u64]) -> Result<BoundingBox, String> {
    let snapshots = capture_snapshots_by_ids(world, &expand_framing_targets(world, element_ids))?;
    let model_snapshots = snapshots
        .iter()
        .filter(|(_, snapshot)| {
            snapshot.scope() == crate::authored_entity::EntityScope::AuthoredModel
        })
        .collect::<Vec<_>>();
    // Framing a Draft must fit its 2D annotations too, so annotations are only
    // dropped in favour of model geometry when no Draft is involved.
    let include_annotations = framing_includes_annotations(world, element_ids);
    let bounds = aggregate_snapshot_bounds(
        if model_snapshots.is_empty() || include_annotations {
            snapshots
                .iter()
                .map(|(_, snapshot)| snapshot)
                .collect::<Vec<_>>()
        } else {
            model_snapshots
                .into_iter()
                .map(|(_, snapshot)| snapshot)
                .collect()
        }
        .into_iter(),
    )
    .ok_or_else(|| "No bounded entities available to frame".to_string())?;
    if !focus_orbit_camera_on_bounds(world, bounds) {
        return Err("No orbit camera available to frame the entities".to_string());
    }
    Ok(BoundingBox {
        min: [bounds.min.x, bounds.min.y, bounds.min.z],
        max: [bounds.max.x, bounds.max.y, bounds.max.z],
    })
}

/// Draft ids stand for everything the Draft contains, so framing a Draft fits
/// its members (3D objects and 2D annotations) as well as the container.
#[cfg(feature = "model-api")]
fn expand_framing_targets(world: &World, element_ids: &[u64]) -> Vec<u64> {
    let mut expanded = element_ids.to_vec();
    for id in element_ids {
        if let Some(draft) =
            crate::plugins::commands::find_entity_by_element_id_readonly(world, ElementId(*id))
                .and_then(|entity| world.get::<crate::plugins::drafting::DraftNode>(entity))
        {
            // Stale members are reported by the Draft inspector, not framing.
            expanded.extend(
                draft
                    .members
                    .iter()
                    .filter(|member| {
                        crate::plugins::commands::find_entity_by_element_id_readonly(
                            world, **member,
                        )
                        .is_some()
                    })
                    .map(|member| member.0),
            );
        }
    }
    expanded.sort_unstable();
    expanded.dedup();
    expanded
}

/// Annotations take part in framing when a Draft is named, or while Drafting is
/// active (where 2D annotations are first-class drawing content).
#[cfg(feature = "model-api")]
fn framing_includes_annotations(world: &World, element_ids: &[u64]) -> bool {
    let drafting_active = world
        .get_resource::<crate::plugins::drafting::DraftingWorkspaceState>()
        .is_some_and(|state| state.is_active());
    drafting_active
        || element_ids.iter().any(|id| {
            crate::plugins::commands::find_entity_by_element_id_readonly(world, ElementId(*id))
                .is_some_and(|entity| {
                    world
                        .get::<crate::plugins::drafting::DraftNode>(entity)
                        .is_some()
                })
        })
}

#[cfg(feature = "model-api")]
fn handle_save_project(world: &mut World, path: &str) -> Result<String, String> {
    if path.trim().is_empty() {
        crate::plugins::persistence::save_project_managed(world)
    } else {
        save_project_to_path(world, std::path::PathBuf::from(path))
    }
    .map(|path| path.to_string_lossy().to_string())
}

#[cfg(feature = "model-api")]
fn handle_load_project(world: &mut World, path: &str) -> Result<String, String> {
    // An explicit load reads disk and replaces the document, including when
    // the path is unchanged. Dirty tracking cannot detect external file edits
    // or all transient authoring state, and is not a content identity check.
    load_project_from_path(world, std::path::PathBuf::from(path))
        .map(|path| path.to_string_lossy().to_string())
}

#[cfg(feature = "model-api")]
fn authored_model_bounds(world: &World) -> Option<crate::authored_entity::EntityBounds> {
    let registry = world.resource::<CapabilityRegistry>();
    let mut query = world.try_query::<EntityRef>()?;
    let mut aggregate = None;

    for entity_ref in query.iter(world) {
        if entity_ref.contains::<crate::plugins::definition_preview_scene::PreviewOnly>()
            || !scene_light_object_exposed(&entity_ref, world)
        {
            continue;
        }
        let Some(snapshot) = registry.capture_snapshot(&entity_ref, world) else {
            continue;
        };
        if snapshot.scope() != crate::authored_entity::EntityScope::AuthoredModel {
            continue;
        }
        let Some(bounds) = snapshot.bounds() else {
            continue;
        };
        aggregate = Some(merge_bounds(aggregate, bounds));
    }

    aggregate
}

#[cfg(feature = "model-api")]
fn aggregate_snapshot_bounds<'a>(
    snapshots: impl Iterator<Item = &'a BoxedEntity>,
) -> Option<crate::authored_entity::EntityBounds> {
    let mut aggregate = None;
    for snapshot in snapshots {
        let Some(bounds) = snapshot.bounds() else {
            continue;
        };
        aggregate = Some(merge_bounds(aggregate, bounds));
    }
    aggregate
}

#[cfg(feature = "model-api")]
fn merge_bounds(
    existing: Option<crate::authored_entity::EntityBounds>,
    bounds: crate::authored_entity::EntityBounds,
) -> crate::authored_entity::EntityBounds {
    match existing {
        Some(existing) => crate::authored_entity::EntityBounds {
            min: existing.min.min(bounds.min),
            max: existing.max.max(bounds.max),
        },
        None => bounds,
    }
}

#[cfg(feature = "model-api")]
fn handle_invoke_command(
    world: &mut World,
    command_id: &str,
    parameters: Value,
) -> Result<Value, String> {
    use crate::plugins::command_registry::{execute_command_non_interactive, CommandResult};

    // Route through the same canonical executor the UI uses, so an MCP
    // `invoke_command` is equivalent to triggering the command from a menu,
    // toolbar or shortcut. No user is present, so choosers are refused.
    let result: CommandResult = execute_command_non_interactive(world, command_id, &parameters)?;
    flush_model_api_write_pipeline(world);
    serde_json::to_value(result).map_err(|e| e.to_string())
}

#[cfg(feature = "model-api")]
pub fn handle_prepare_site_surface(
    world: &mut World,
    request: PrepareSiteSurfaceRequest,
) -> Result<crate::plugins::command_registry::CommandResult, String> {
    use crate::plugins::command_registry::{CommandRegistry, CommandResult};

    let previous_selection = if request.source_element_ids.is_empty() {
        None
    } else {
        Some(handle_get_selection(world))
    };

    if !request.source_element_ids.is_empty() {
        handle_set_selection(world, request.source_element_ids.clone())?;
    }

    let mut parameters = serde_json::Map::new();
    if let Some(name) = request.name {
        parameters.insert("name".to_string(), Value::String(name));
    }
    parameters.insert(
        "delete_source".to_string(),
        Value::Bool(request.delete_source),
    );
    parameters.insert(
        "center_at_origin".to_string(),
        Value::Bool(request.center_at_origin),
    );
    if !request.contour_layers.is_empty() {
        parameters.insert(
            "contour_layers".to_string(),
            Value::Array(
                request
                    .contour_layers
                    .iter()
                    .cloned()
                    .map(Value::String)
                    .collect(),
            ),
        );
    }
    if let Some(join_tolerance) = request.join_tolerance {
        parameters.insert("join_tolerance".to_string(), Value::from(join_tolerance));
    }
    if let Some(drape_sample_spacing) = request.drape_sample_spacing {
        parameters.insert(
            "drape_sample_spacing".to_string(),
            Value::from(drape_sample_spacing),
        );
    }
    if let Some(max_triangle_area) = request.max_triangle_area {
        parameters.insert(
            "max_triangle_area".to_string(),
            Value::from(max_triangle_area),
        );
    }
    if let Some(minimum_angle) = request.minimum_angle {
        parameters.insert("minimum_angle".to_string(), Value::from(minimum_angle));
    }
    if let Some(contour_interval) = request.contour_interval {
        parameters.insert(
            "contour_interval".to_string(),
            Value::from(contour_interval),
        );
    }

    let result = {
        let handler = world
            .resource::<CommandRegistry>()
            .handler_for("terrain.prepare_site_surface")
            .ok_or_else(|| "Unknown command: terrain.prepare_site_surface".to_string())?;
        let result: CommandResult = handler(world, &Value::Object(parameters))?;
        flush_model_api_write_pipeline(world);
        result
    };

    if let Some(previous_selection) = previous_selection {
        let _ = handle_set_selection(world, previous_selection);
    }

    Ok(result)
}

#[cfg(feature = "model-api")]
pub fn handle_terrain_cut_fill_analysis(
    world: &mut World,
    request: TerrainCutFillAnalysisRequest,
) -> Result<crate::plugins::command_registry::CommandResult, String> {
    use crate::plugins::command_registry::{CommandRegistry, CommandResult};

    let mut parameters = serde_json::Map::new();
    parameters.insert(
        "existing_surface_id".to_string(),
        Value::from(request.existing_surface_id),
    );
    if let Some(proposed_surface_id) = request.proposed_surface_id {
        parameters.insert(
            "proposed_surface_id".to_string(),
            Value::from(proposed_surface_id),
        );
    }
    if let Some(datum_y) = request.datum_y {
        parameters.insert("datum_y".to_string(), Value::from(datum_y));
    }
    if let Some(sample_spacing) = request.sample_spacing {
        parameters.insert("sample_spacing".to_string(), Value::from(sample_spacing));
    }
    if !request.boundary.is_empty() {
        parameters.insert(
            "boundary".to_string(),
            Value::Array(
                request
                    .boundary
                    .iter()
                    .map(|point| serde_json::json!([point[0], point[1]]))
                    .collect(),
            ),
        );
    }

    let handler = world
        .resource::<CommandRegistry>()
        .handler_for("terrain.cut_fill_analysis")
        .ok_or_else(|| "Unknown command: terrain.cut_fill_analysis".to_string())?;
    let result: CommandResult = handler(world, &Value::Object(parameters))?;
    flush_model_api_write_pipeline(world);
    Ok(result)
}

#[cfg(feature = "model-api")]
pub fn handle_terrain_elevation_at(
    world: &World,
    request: TerrainElevationAtRequest,
) -> Result<Value, String> {
    let registry = world
        .get_resource::<crate::capability_registry::TerrainProviderRegistry>()
        .ok_or_else(|| "Terrain provider registry is unavailable".to_string())?;
    let provider = registry
        .provider()
        .ok_or_else(|| "No terrain provider is registered".to_string())?;
    let elevation = provider
        .elevation_at(world, request.x, request.z)
        .ok_or_else(|| {
            format!(
                "No terrain elevation found at x={}, z={}",
                request.x, request.z
            )
        })?;
    Ok(serde_json::json!({
        "x": request.x,
        "z": request.z,
        "elevation": elevation,
    }))
}

// --- Semantic Assembly / Relation handlers ---

#[cfg(feature = "model-api")]
fn handle_list_vocabulary(world: &World) -> VocabularyInfo {
    handle_vocabulary(world, true)
}

#[cfg(feature = "model-api")]
fn handle_vocabulary(world: &World, include_project_drafts: bool) -> VocabularyInfo {
    let registry = world.resource::<CapabilityRegistry>();
    let mut assembly_patterns = registry
        .assembly_pattern_descriptors()
        .iter()
        .map(|descriptor| assembly_pattern_to_info(descriptor, false, None, true))
        .collect::<Vec<_>>();
    if let Some(drafts) = world
        .get_resource::<crate::plugins::assembly_pattern_drafts::AssemblyPatternDraftRegistry>()
        .filter(|_| include_project_drafts)
    {
        assembly_patterns.extend(
            drafts
                .list(
                    None,
                    Some(
                        crate::plugins::assembly_pattern_drafts::AssemblyPatternDraftStatus::Installed,
                    ),
                )
                .iter()
                .map(assembly_pattern_draft_to_pattern_info),
        );
    }
    VocabularyInfo {
        assembly_types: registry.assembly_type_descriptors().to_vec(),
        assembly_patterns,
        relation_types: registry.relation_type_descriptors().to_vec(),
    }
}

#[cfg(feature = "model-api")]
pub fn handle_create_assembly(
    world: &mut World,
    request: CreateAssemblyRequest,
) -> Result<CreateAssemblyResult, String> {
    use crate::plugins::modeling::assembly::{
        AssemblyMemberRef, AssemblySnapshot, RelationSnapshot, SemanticAssembly, SemanticRelation,
    };

    // Validate assembly_type against registered vocabulary.
    {
        let registry = world.resource::<CapabilityRegistry>();
        let valid_types: Vec<&str> = registry
            .assembly_type_descriptors()
            .iter()
            .map(|d| d.assembly_type.as_str())
            .collect();
        if !valid_types.contains(&request.assembly_type.as_str()) {
            return Err(format!(
                "Unknown assembly type '{}'. Registered types: {}",
                request.assembly_type,
                valid_types.join(", ")
            ));
        }
    }

    // Validate member targets exist.
    for m in &request.members {
        ensure_entity_exists(world, ElementId(m.target))?;
    }

    // Validate relation types and endpoints.
    {
        let registry = world.resource::<CapabilityRegistry>();
        let valid_rel_types: Vec<&str> = registry
            .relation_type_descriptors()
            .iter()
            .map(|d| d.relation_type.as_str())
            .collect();
        for rel in &request.relations {
            if !valid_rel_types.contains(&rel.relation_type.as_str()) {
                return Err(format!(
                    "Unknown relation type '{}'. Registered types: {}",
                    rel.relation_type,
                    valid_rel_types.join(", ")
                ));
            }
        }
    }
    for rel in &request.relations {
        ensure_entity_exists(world, ElementId(rel.source))?;
        ensure_entity_exists(world, ElementId(rel.target))?;
        // ADR-064 §5: previously this path validated only that the relation
        // *type name* was registered, never the endpoints. That is what made
        // an invalid semantic attachment acceptable through create_assembly.
        validate_relation_endpoints(
            world,
            &rel.relation_type,
            ElementId(rel.source),
            ElementId(rel.target),
        )?;
    }

    let assembly_id = world.resource::<ElementIdAllocator>().next_id();
    let members: Vec<AssemblyMemberRef> = request
        .members
        .iter()
        .map(|m| AssemblyMemberRef {
            target: ElementId(m.target),
            role: m.role.clone(),
        })
        .collect();
    let semantic_member_ids: Vec<ElementId> = members.iter().map(|member| member.target).collect();
    let group_member_ids = crate::plugins::modeling::group::canonical_physical_members_for_assembly(
        world,
        &semantic_member_ids,
    );
    let group_label = request.label.clone();
    let group_id =
        (!group_member_ids.is_empty()).then(|| world.resource::<ElementIdAllocator>().next_id());
    let group_snapshot = group_id
        .map(|group_id| physical_group_snapshot(world, group_id, group_label, group_member_ids));

    let assembly_snapshot = AssemblySnapshot {
        element_id: assembly_id,
        assembly: SemanticAssembly {
            assembly_type: request.assembly_type,
            label: request.label,
            members,
            parameters: request.parameters,
            metadata: request.metadata,
        },
        refinement_state: None,
        obligations: None,
        claim_grounding: None,
        authoring_provenance: None,
    };

    let physical_group_relation = group_id.map(|group_id| RelationSnapshot {
        element_id: world.resource::<ElementIdAllocator>().next_id(),
        relation: SemanticRelation {
            source: assembly_id,
            target: group_id,
            relation_type: crate::plugins::modeling::group::ASSEMBLY_PHYSICAL_GROUP_RELATION
                .to_string(),
            parameters: Value::Null,
        },
    });

    let mut relation_snapshots: Vec<RelationSnapshot> = Vec::new();
    for rel in &request.relations {
        let rel_id = world.resource::<ElementIdAllocator>().next_id();
        relation_snapshots.push(RelationSnapshot {
            element_id: rel_id,
            relation: SemanticRelation {
                source: ElementId(rel.source),
                target: ElementId(rel.target),
                relation_type: rel.relation_type.clone(),
                parameters: rel.parameters.clone(),
            },
        });
    }

    // Emit all creates as one command group for atomic undo.
    // The command pipeline handles apply_to — no eager world mutation here.
    send_event(
        world,
        BeginCommandGroup {
            label: "Create Assembly",
        },
    );

    send_event(
        world,
        CreateEntityCommand {
            snapshot: assembly_snapshot.into(),
        },
    );
    if let Some(snapshot) = group_snapshot {
        send_event(world, CreateEntityCommand { snapshot });
    }
    if let Some(snapshot) = physical_group_relation {
        send_event(
            world,
            CreateEntityCommand {
                snapshot: snapshot.into(),
            },
        );
    }

    let mut relation_ids = Vec::new();
    for snapshot in relation_snapshots {
        relation_ids.push(snapshot.element_id.0);
        send_event(
            world,
            CreateEntityCommand {
                snapshot: snapshot.into(),
            },
        );
    }

    send_event(world, EndCommandGroup);
    flush_model_api_write_pipeline(world);
    if let Some(group_id) = group_id {
        select_only_element(world, group_id);
    }

    Ok(CreateAssemblyResult {
        assembly_id: assembly_id.0,
        group_element_id: group_id.map(|id| id.0),
        relation_ids,
    })
}

#[cfg(feature = "model-api")]
pub fn handle_preview_semantic_assembly_from_selection(
    world: &mut World,
    request: SemanticAssemblyFromSelectionPreviewRequest,
) -> Result<SemanticAssemblyFromSelectionPreview, String> {
    let expand_groups = request.expand_groups.unwrap_or(true);
    let (source_element_ids, member_element_ids) =
        resolve_semantic_assembly_source_members(world, request.element_ids, expand_groups)?;

    let registry = world.resource::<CapabilityRegistry>();
    let mut assembly_options: Vec<SemanticAssemblyTypeOption> = registry
        .assembly_type_descriptors()
        .iter()
        .map(|descriptor| SemanticAssemblyTypeOption {
            assembly_type: descriptor.assembly_type.clone(),
            label: descriptor.label.clone(),
            description: descriptor.description.clone(),
            score: score_assembly_option(
                descriptor,
                request.query.as_deref(),
                request.assembly_type.as_deref(),
            ),
            expected_member_roles: descriptor.expected_member_roles.clone(),
        })
        .collect();
    assembly_options.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.label.cmp(&b.label))
            .then_with(|| a.assembly_type.cmp(&b.assembly_type))
    });

    let selected_assembly_type = request.assembly_type.clone().or_else(|| {
        assembly_options
            .first()
            .map(|option| option.assembly_type.clone())
    });
    let role_options = selected_assembly_type
        .as_deref()
        .and_then(|assembly_type| registry.assembly_type_descriptor(assembly_type))
        .map(|descriptor| role_options_for_descriptor(descriptor, member_element_ids.len()))
        .unwrap_or_default();
    let default_role = role_options
        .iter()
        .find(|option| option.suggested)
        .or_else(|| role_options.first())
        .map(|option| option.role.clone());

    Ok(SemanticAssemblyFromSelectionPreview {
        source_element_ids,
        member_element_ids,
        assembly_options,
        selected_assembly_type,
        role_options,
        default_role,
        prompt: "Choose the semantic assembly type, then choose what component role the selected geometry represents within that assembly.".into(),
    })
}

#[cfg(feature = "model-api")]
pub fn handle_create_semantic_assembly_from_selection(
    world: &mut World,
    request: CreateSemanticAssemblyFromSelectionRequest,
) -> Result<CreateSemanticAssemblyFromSelectionResult, String> {
    let expand_groups = request.expand_groups.unwrap_or(true);
    let (source_element_ids, member_element_ids) =
        resolve_semantic_assembly_source_members(world, request.element_ids, expand_groups)?;

    let descriptor = world
        .resource::<CapabilityRegistry>()
        .assembly_type_descriptor(&request.assembly_type)
        .cloned()
        .ok_or_else(|| {
            let valid = world
                .resource::<CapabilityRegistry>()
                .assembly_type_descriptors()
                .iter()
                .map(|descriptor| descriptor.assembly_type.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "Unknown assembly type '{}'. Registered types: {}",
                request.assembly_type, valid
            )
        })?;
    validate_member_role_for_assembly(&descriptor, &request.member_role)?;

    let label = request.label.unwrap_or_else(|| {
        format!(
            "{} ({})",
            descriptor.label,
            pluralize_members(member_element_ids.len())
        )
    });
    let mut metadata = request.metadata;
    merge_bottom_up_metadata(
        &mut metadata,
        &source_element_ids,
        &member_element_ids,
        &request.member_role,
    );

    let result = handle_create_assembly(
        world,
        CreateAssemblyRequest {
            assembly_type: request.assembly_type.clone(),
            label,
            members: member_element_ids
                .iter()
                .copied()
                .map(|target| AssemblyMemberRefRequest {
                    target,
                    role: request.member_role.clone(),
                })
                .collect(),
            parameters: request.parameters,
            metadata,
            relations: Vec::new(),
        },
    )?;

    let annotated_member_ids = if request.annotate_members.unwrap_or(true) {
        let component_role = request
            .component_role
            .as_deref()
            .unwrap_or(request.member_role.as_str());
        annotate_members_with_component_role(world, &member_element_ids, component_role)
    } else {
        Vec::new()
    };

    Ok(CreateSemanticAssemblyFromSelectionResult {
        assembly_id: result.assembly_id,
        group_element_id: result.group_element_id,
        relation_ids: result.relation_ids,
        assembly_type: request.assembly_type,
        member_role: request.member_role,
        member_element_ids,
        annotated_member_ids,
    })
}

#[cfg(feature = "model-api")]
fn resolve_semantic_assembly_source_members(
    world: &mut World,
    requested_element_ids: Vec<u64>,
    expand_groups: bool,
) -> Result<(Vec<u64>, Vec<u64>), String> {
    let source_element_ids = if requested_element_ids.is_empty() {
        handle_get_selection(world)
    } else {
        requested_element_ids
    };
    if source_element_ids.is_empty() {
        return Err(
            "Create Semantic Assembly requires a non-empty selection or explicit element_ids"
                .to_string(),
        );
    }

    let mut members = Vec::new();
    let mut seen = HashSet::new();
    for source_id in &source_element_ids {
        let source = ElementId(*source_id);
        ensure_user_editable_entity(world, source, "semantic assembly source")?;
        let expanded = if expand_groups {
            semantic_assembly_leaf_members(world, source)?
        } else {
            vec![source]
        };
        for member in expanded {
            ensure_user_editable_entity(world, member, "semantic assembly member")?;
            if seen.insert(member) {
                members.push(member.0);
            }
        }
    }

    if members.is_empty() {
        return Err("Create Semantic Assembly did not resolve any member geometry".to_string());
    }
    Ok((source_element_ids, members))
}

#[cfg(feature = "model-api")]
fn semantic_assembly_leaf_members(
    world: &World,
    element_id: ElementId,
) -> Result<Vec<ElementId>, String> {
    let Some(entity) = find_entity_by_element_id_readonly(world, element_id) else {
        return Err(format!("Entity {} not found", element_id.0));
    };
    if world.get::<GroupMembers>(entity).is_none() {
        return Ok(vec![element_id]);
    }

    let mut leaves = Vec::new();
    let mut stack = vec![element_id];
    while let Some(candidate) = stack.pop() {
        let Some(candidate_entity) = find_entity_by_element_id_readonly(world, candidate) else {
            continue;
        };
        if let Some(group) = world.get::<GroupMembers>(candidate_entity) {
            for member in group.member_ids.iter().rev() {
                stack.push(*member);
            }
        } else {
            leaves.push(candidate);
        }
    }
    Ok(leaves)
}

#[cfg(feature = "model-api")]
fn score_assembly_option(
    descriptor: &crate::capability_registry::AssemblyTypeDescriptor,
    query: Option<&str>,
    selected_assembly_type: Option<&str>,
) -> f32 {
    let mut score = if query.is_some() { 0.0 } else { 1.0 };
    if selected_assembly_type == Some(descriptor.assembly_type.as_str()) {
        score += 100.0;
    }
    let Some(query) = query.map(str::trim).filter(|query| !query.is_empty()) else {
        return score;
    };
    let haystack = format!(
        "{} {} {}",
        descriptor.assembly_type, descriptor.label, descriptor.description
    )
    .to_ascii_lowercase();
    for token in query
        .split_whitespace()
        .map(|token| token.to_ascii_lowercase())
    {
        if descriptor.assembly_type.eq_ignore_ascii_case(&token) {
            score += 12.0;
        } else if descriptor.label.to_ascii_lowercase().contains(&token) {
            score += 8.0;
        } else if haystack.contains(&token) {
            score += 3.0;
        }
    }
    score
}

#[cfg(feature = "model-api")]
fn role_options_for_descriptor(
    descriptor: &crate::capability_registry::AssemblyTypeDescriptor,
    member_count: usize,
) -> Vec<SemanticAssemblyRoleOption> {
    let roles = if descriptor.expected_member_roles.is_empty() {
        vec!["member".to_string()]
    } else {
        descriptor.expected_member_roles.clone()
    };

    roles
        .into_iter()
        .enumerate()
        .map(|(index, role)| {
            let role_descriptor = descriptor
                .member_role_descriptors
                .iter()
                .find(|descriptor| descriptor.role == role);
            let duplicate_role_policy = role_descriptor
                .map(|descriptor| duplicate_role_policy_label(descriptor.duplicate_role_policy))
                .unwrap_or("indexed_single_slots");
            let collection_friendly = duplicate_role_policy == "collection_slot_allowed";
            let suggested = if member_count > 1 {
                collection_friendly || (index == 0 && !descriptor.member_role_descriptors.iter().any(|d| duplicate_role_policy_label(d.duplicate_role_policy) == "collection_slot_allowed"))
            } else {
                index == 0
            };
            SemanticAssemblyRoleOption {
                role: role.clone(),
                label: role_label(&role),
                duplicate_role_policy: duplicate_role_policy.to_string(),
                suggested,
                rationale: if suggested && member_count > 1 && collection_friendly {
                    "Multiple selected members can be treated as one component collection for this role.".into()
                } else if suggested {
                    "Default role from the selected assembly type vocabulary.".into()
                } else {
                    "Available role from the selected assembly type vocabulary.".into()
                },
            }
        })
        .collect()
}

#[cfg(feature = "model-api")]
fn duplicate_role_policy_label(
    policy: crate::capability_registry::DuplicateRoleGroupingPolicy,
) -> &'static str {
    match policy {
        crate::capability_registry::DuplicateRoleGroupingPolicy::IndexedSingleSlots => {
            "indexed_single_slots"
        }
        crate::capability_registry::DuplicateRoleGroupingPolicy::CollectionSlotAllowed => {
            "collection_slot_allowed"
        }
    }
}

#[cfg(feature = "model-api")]
fn validate_member_role_for_assembly(
    descriptor: &crate::capability_registry::AssemblyTypeDescriptor,
    role: &str,
) -> Result<(), String> {
    if descriptor.expected_member_roles.is_empty()
        || descriptor
            .expected_member_roles
            .iter()
            .any(|expected| expected == role)
    {
        return Ok(());
    }
    Err(format!(
        "Role '{}' is not valid for assembly type '{}'. Valid roles: {}",
        role,
        descriptor.assembly_type,
        descriptor.expected_member_roles.join(", ")
    ))
}

#[cfg(feature = "model-api")]
fn role_label(role: &str) -> String {
    role.split('_')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(feature = "model-api")]
fn pluralize_members(count: usize) -> String {
    if count == 1 {
        "1 member".to_string()
    } else {
        format!("{count} members")
    }
}

#[cfg(feature = "model-api")]
fn merge_bottom_up_metadata(
    metadata: &mut Value,
    source_element_ids: &[u64],
    member_element_ids: &[u64],
    member_role: &str,
) {
    if !metadata.is_object() {
        *metadata = serde_json::json!({});
    }
    let object = metadata.as_object_mut().expect("metadata object");
    object.insert(
        "creation_mode".into(),
        Value::String("bottom_up_selection".into()),
    );
    object.insert(
        "source_element_ids".into(),
        Value::Array(
            source_element_ids
                .iter()
                .map(|id| Value::Number(serde_json::Number::from(*id)))
                .collect(),
        ),
    );
    object.insert(
        "member_element_ids".into(),
        Value::Array(
            member_element_ids
                .iter()
                .map(|id| Value::Number(serde_json::Number::from(*id)))
                .collect(),
        ),
    );
    object.insert("member_role".into(), Value::String(member_role.to_string()));
}

#[cfg(feature = "model-api")]
fn annotate_members_with_component_role(
    world: &mut World,
    member_element_ids: &[u64],
    component_role: &str,
) -> Vec<u64> {
    use crate::plugins::refinement::SemanticIntent;

    let mut annotated = Vec::new();
    for member_id in member_element_ids {
        let Some(entity) = find_entity_by_element_id(world, ElementId(*member_id)) else {
            continue;
        };
        let mut intent = world
            .get::<SemanticIntent>(entity)
            .cloned()
            .unwrap_or_default();
        set_component_role_parameter(&mut intent.parameters, component_role);
        world.entity_mut(entity).insert(intent);
        annotated.push(*member_id);
    }
    annotated
}

#[cfg(feature = "model-api")]
fn set_component_role_parameter(parameters: &mut Value, component_role: &str) {
    if !parameters.is_object() {
        let previous = std::mem::replace(parameters, serde_json::json!({}));
        if !previous.is_null() {
            parameters
                .as_object_mut()
                .expect("parameters object")
                .insert("_previous_parameters".into(), previous);
        }
    }
    parameters
        .as_object_mut()
        .expect("parameters object")
        .insert(
            "component_role".into(),
            Value::String(component_role.to_string()),
        );
}

#[cfg(feature = "model-api")]
fn physical_group_snapshot(
    world: &World,
    group_id: ElementId,
    name: String,
    member_ids: Vec<ElementId>,
) -> BoxedEntity {
    let cached_bounds = compute_group_bounds_from_world(world, &member_ids);
    GroupSnapshot {
        element_id: group_id,
        name,
        member_ids,
        frame: GroupFrame::default(),
        composite: None,
        linked_model: None,
        cached_bounds,
    }
    .into()
}

#[cfg(feature = "model-api")]
fn select_only_element(world: &mut World, element_id: ElementId) {
    let selected_entities: Vec<Entity> = {
        let mut query = world.query_filtered::<Entity, With<Selected>>();
        query.iter(world).collect()
    };
    for entity in selected_entities {
        world.entity_mut(entity).remove::<Selected>();
    }
    if let Some(entity) = find_entity_by_element_id(world, element_id) {
        world.entity_mut(entity).insert(Selected);
    }
}

#[cfg(feature = "model-api")]
fn move_recipe_semantics_from_anchor_to_group(
    world: &mut World,
    anchor_id: ElementId,
    group_id: ElementId,
) {
    use crate::capability_registry::ElementClassAssignment;
    use crate::plugins::refinement::{
        AuthoringProvenance, ObligationSet, RefinementStateComponent, SemanticIntent,
    };

    let Some(anchor_entity) = find_entity_by_element_id(world, anchor_id) else {
        return;
    };
    let Some(group_entity) = find_entity_by_element_id(world, group_id) else {
        return;
    };

    let assignment = world.get::<ElementClassAssignment>(anchor_entity).cloned();
    let refinement = world
        .get::<RefinementStateComponent>(anchor_entity)
        .cloned();
    let intent = world.get::<SemanticIntent>(anchor_entity).cloned();
    let provenance = world.get::<AuthoringProvenance>(anchor_entity).cloned();
    let obligations = world.get::<ObligationSet>(anchor_entity).cloned();

    {
        let mut group = world.entity_mut(group_entity);
        if let Some(assignment) = assignment.clone() {
            group.insert(assignment);
        }
        if let Some(refinement) = refinement {
            group.insert(refinement);
        }
        if let Some(intent) = intent {
            group.insert(intent);
        }
        if let Some(provenance) = provenance {
            group.insert(provenance);
        }
        if let Some(obligations) = obligations.clone() {
            group.insert(obligations);
        }
    }

    let mut anchor = world.entity_mut(anchor_entity);
    if assignment.is_some() {
        anchor.remove::<ElementClassAssignment>();
    }
    anchor.remove::<RefinementStateComponent>();
    anchor.remove::<SemanticIntent>();
    anchor.remove::<AuthoringProvenance>();
    // The locator retains the dimensional representation evidence governing its
    // setting-out contract. Other semantic claims belong only to the group.
    let dimensional = obligations.map(|mut set| {
        set.entries.retain(|entry| {
            matches!(
                entry.id.0.as_str(),
                "setting_out_reservation" | "coarse_envelope"
            )
        });
        set
    });
    anchor.remove::<ObligationSet>();
    if let Some(set) = dimensional.filter(|set| !set.entries.is_empty()) {
        anchor.insert(set);
    }
}

#[cfg(feature = "model-api")]
/// A governed recipe declares the element class it authors; instantiating it
/// as another class would emit geometry the class contract cannot govern, so
/// the mismatch is refused before anything is created.
fn ensure_recipe_target_class_before_create(
    world: &World,
    family_id: &str,
    target_class: &str,
) -> ApiResult<()> {
    let declared = world
        .get_resource::<crate::curation::RecipeArtifactRegistry>()
        .and_then(|registry| {
            registry.get_by_family(&crate::capability_registry::RecipeFamilyId(
                family_id.to_string(),
            ))
        })
        .map(|artifact| artifact.target_class.clone())
        .filter(|declared| !declared.is_empty());
    match declared {
        Some(declared) if declared != target_class => Err(format!(
            "recipe '{family_id}' authors element class '{declared}', not '{target_class}'; nothing was created. Instantiate it with target_class '{declared}' or select a recipe for '{target_class}'."
        )),
        _ => Ok(()),
    }
}

#[cfg(feature = "model-api")]
fn ensure_recipe_supports_target_state_before_create(
    world: &World,
    family_id: &str,
    target_state_str: &str,
) -> ApiResult<()> {
    use crate::capability_registry::RecipeFamilyId;
    use crate::plugins::refinement::RefinementState;

    let target_state = RefinementState::from_str(target_state_str)
        .ok_or_else(|| format!("Unknown refinement state: '{target_state_str}'"))?;
    let Some(artifact_registry) = world.get_resource::<crate::curation::RecipeArtifactRegistry>()
    else {
        return Ok(());
    };
    let Some(artifact) = artifact_registry.get_by_family(&RecipeFamilyId(family_id.to_string()))
    else {
        return Ok(());
    };
    if artifact.supported_refinement_states.is_empty()
        || artifact.supported_refinement_states.contains(&target_state)
    {
        return Ok(());
    }

    let supported_labels: Vec<&str> = artifact
        .supported_refinement_states
        .iter()
        .map(|s| s.as_str())
        .collect();
    Err(format!(
        "recipe '{family_id}' supports only refinement state(s) [{}] and cannot \
         produce '{}'. This recipe is capped at that level (e.g. a covering-only \
         shell with no structural framing is Schematic-max under the substrate \
         contract); select a recipe whose supported_refinement_states includes \
         '{}' (call select_recipe with that target_state), or build the missing \
         substrate (e.g. roof framing) first.",
        supported_labels.join(", "),
        target_state.as_str(),
        target_state.as_str(),
    ))
}

#[cfg(feature = "model-api")]
fn preferred_recipe_target_state(
    supported: &[crate::plugins::refinement::RefinementState],
) -> Option<crate::plugins::refinement::RefinementState> {
    use crate::plugins::refinement::RefinementState;

    if supported.is_empty() {
        return None;
    }
    if supported.contains(&RefinementState::Constructible) {
        return Some(RefinementState::Constructible);
    }
    supported.iter().min().copied()
}

#[cfg(feature = "model-api")]
fn recipe_supports_requested_or_lower_state(
    supported: &[crate::plugins::refinement::RefinementState],
    requested: Option<crate::plugins::refinement::RefinementState>,
) -> bool {
    let Some(requested) = requested else {
        return true;
    };
    supported.is_empty()
        || supported.contains(&requested)
        || supported.iter().any(|state| *state < requested)
}

#[cfg(feature = "model-api")]
fn recipe_exact_target_state_match(
    supported: &[crate::plugins::refinement::RefinementState],
    requested: Option<crate::plugins::refinement::RefinementState>,
) -> bool {
    requested.is_none_or(|requested| supported.is_empty() || supported.contains(&requested))
}

#[cfg(feature = "model-api")]
fn instantiate_hint_target_state(
    requested: Option<crate::plugins::refinement::RefinementState>,
    supported: &[crate::plugins::refinement::RefinementState],
) -> crate::plugins::refinement::RefinementState {
    if let Some(requested) = requested {
        if supported.is_empty() || supported.contains(&requested) {
            return requested;
        }
    }
    preferred_recipe_target_state(supported)
        .unwrap_or(crate::plugins::refinement::RefinementState::Constructible)
}

#[cfg(feature = "model-api")]
fn default_instantiate_recipe_target_state(world: &World, family_id: &str) -> String {
    use crate::capability_registry::{CapabilityRegistry, RecipeFamilyId};
    use crate::plugins::refinement::RefinementState;

    let family_id = RecipeFamilyId(family_id.to_string());
    if let Some(state) = world
        .get_resource::<crate::curation::RecipeArtifactRegistry>()
        .and_then(|registry| registry.get_by_family(&family_id))
        .and_then(|artifact| preferred_recipe_target_state(&artifact.supported_refinement_states))
    {
        return state.as_str().to_string();
    }

    if let Some(state) = world
        .get_resource::<CapabilityRegistry>()
        .and_then(|registry| registry.recipe_family_descriptor(&family_id))
        .and_then(|descriptor| {
            preferred_recipe_target_state(&descriptor.supported_refinement_levels)
        })
    {
        return state.as_str().to_string();
    }

    RefinementState::Constructible.as_str().to_string()
}

#[cfg(feature = "model-api")]
pub fn handle_get_assembly(world: &World, element_id: u64) -> Result<AssemblyDetails, String> {
    use crate::plugins::modeling::assembly::SemanticAssembly;

    let eid = ElementId(element_id);
    let mut q = world.try_query::<EntityRef>().unwrap();
    let entity_ref = q
        .iter(world)
        .find(|e| e.get::<ElementId>().copied() == Some(eid))
        .ok_or_else(|| format!("Entity {element_id} not found"))?;

    let assembly = entity_ref
        .get::<SemanticAssembly>()
        .ok_or_else(|| format!("Entity {element_id} is not a semantic assembly"))?;

    let members = enrich_assembly_members(world, assembly);

    Ok(AssemblyDetails {
        element_id,
        assembly_type: assembly.assembly_type.clone(),
        label: assembly.label.clone(),
        members,
        parameters: assembly.parameters.clone(),
        metadata: assembly.metadata.clone(),
    })
}

#[cfg(feature = "model-api")]
pub fn handle_list_assemblies(world: &World) -> Vec<AssemblyEntry> {
    use crate::plugins::modeling::assembly::SemanticAssembly;

    let mut entries = Vec::new();
    let mut q = world.try_query::<EntityRef>().unwrap();
    for entity_ref in q.iter(world) {
        let (Some(eid), Some(assembly)) = (
            entity_ref.get::<ElementId>(),
            entity_ref.get::<SemanticAssembly>(),
        ) else {
            continue;
        };
        entries.push(AssemblyEntry {
            element_id: eid.0,
            assembly_type: assembly.assembly_type.clone(),
            label: assembly.label.clone(),
            member_count: assembly.members.len(),
        });
    }
    entries.sort_by_key(|e| e.element_id);
    entries
}

#[cfg(feature = "model-api")]
pub fn handle_query_relations(
    world: &World,
    source: Option<u64>,
    target: Option<u64>,
    relation_type: Option<String>,
) -> Vec<RelationEntry> {
    use crate::plugins::modeling::assembly::SemanticRelation;

    let mut entries = Vec::new();
    let mut q = world.try_query::<EntityRef>().unwrap();
    for entity_ref in q.iter(world) {
        let (Some(eid), Some(rel)) = (
            entity_ref.get::<ElementId>(),
            entity_ref.get::<SemanticRelation>(),
        ) else {
            continue;
        };
        if let Some(src) = source {
            if rel.source.0 != src {
                continue;
            }
        }
        if let Some(tgt) = target {
            if rel.target.0 != tgt {
                continue;
            }
        }
        if let Some(ref rt) = relation_type {
            if &rel.relation_type != rt {
                continue;
            }
        }
        entries.push(RelationEntry {
            element_id: eid.0,
            source: rel.source.0,
            target: rel.target.0,
            relation_type: rel.relation_type.clone(),
            parameters: rel.parameters.clone(),
        });
    }
    entries.sort_by_key(|e| e.element_id);
    entries
}

#[cfg(feature = "model-api")]
pub fn handle_add_assembly_members(
    world: &mut World,
    request: AddAssemblyMembersRequest,
) -> ApiResult<AddAssemblyMembersResult> {
    use crate::plugins::modeling::assembly::{AssemblyMemberRef, AssemblySnapshot};
    let id = ElementId(request.assembly_id);
    for member in &request.members {
        ensure_entity_exists(world, ElementId(member.target))?;
    }
    let before = {
        let entity = find_entity_by_element_id_readonly(world, id)
            .ok_or_else(|| format!("Entity {} not found", id.0))?;
        AssemblySnapshot::capture(&world.entity(entity))
            .ok_or_else(|| format!("Entity {} is not a semantic assembly", id.0))?
    };
    let mut after = before.clone();
    let mut added = 0;
    for member in request.members {
        let member = AssemblyMemberRef {
            target: ElementId(member.target),
            role: member.role,
        };
        if !after.assembly.members.contains(&member) {
            after.assembly.members.push(member);
            added += 1;
        }
    }
    let member_count = after.assembly.members.len();
    if added > 0 {
        send_event(
            world,
            crate::plugins::commands::ApplyEntityChangesCommand {
                label: "Add assembly members",
                before: vec![before.into()],
                after: vec![after.into()],
            },
        );
        flush_model_api_write_pipeline(world);
    }
    Ok(AddAssemblyMembersResult {
        assembly_id: id.0,
        added,
        member_count,
    })
}

#[cfg(feature = "model-api")]
pub fn handle_list_assembly_members(
    world: &World,
    element_id: u64,
) -> Result<Vec<AssemblyMemberEntry>, String> {
    use crate::plugins::modeling::assembly::SemanticAssembly;

    let eid = ElementId(element_id);
    let mut q = world.try_query::<EntityRef>().unwrap();
    let entity_ref = q
        .iter(world)
        .find(|e| e.get::<ElementId>().copied() == Some(eid))
        .ok_or_else(|| format!("Entity {element_id} not found"))?;

    let assembly = entity_ref
        .get::<SemanticAssembly>()
        .ok_or_else(|| format!("Entity {element_id} is not a semantic assembly"))?;

    Ok(enrich_assembly_members(world, assembly))
}

#[cfg(feature = "model-api")]
fn enrich_assembly_members(
    world: &World,
    assembly: &crate::plugins::modeling::assembly::SemanticAssembly,
) -> Vec<AssemblyMemberEntry> {
    use crate::plugins::modeling::assembly::SemanticAssembly as SA;

    let registry = world.resource::<CapabilityRegistry>();
    assembly
        .members
        .iter()
        .map(|member| {
            let mut q = world.try_query::<EntityRef>().unwrap();
            let member_entity = q
                .iter(world)
                .find(|e| e.get::<ElementId>().copied() == Some(member.target));

            let (member_kind, member_type, label) = match member_entity {
                Some(ref entity_ref) if entity_ref.get::<SA>().is_some() => {
                    let sub_assembly = entity_ref.get::<SA>().unwrap();
                    (
                        "assembly".to_string(),
                        sub_assembly.assembly_type.clone(),
                        sub_assembly.label.clone(),
                    )
                }
                Some(ref entity_ref) => match registry.capture_snapshot(entity_ref, world) {
                    Some(snapshot) => (
                        "entity".to_string(),
                        snapshot.type_name().to_string(),
                        crate::plugins::entity_labels::snapshot_label(entity_ref, &snapshot),
                    ),
                    None => (
                        "entity".to_string(),
                        "unknown".to_string(),
                        format!("#{}", member.target.0),
                    ),
                },
                None => (
                    "unknown".to_string(),
                    "missing".to_string(),
                    format!("#{} (missing)", member.target.0),
                ),
            };

            AssemblyMemberEntry {
                target: member.target.0,
                role: member.role.clone(),
                member_kind,
                member_type,
                label,
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Definition / Occurrence handlers
// ---------------------------------------------------------------------------

#[cfg(feature = "model-api")]
fn parse_param_type(
    value: Option<&Value>,
) -> Result<crate::plugins::modeling::definition::ParamType, String> {
    use crate::plugins::modeling::definition::ParamType;

    match value.and_then(|value| value.as_str()).unwrap_or("Numeric") {
        "Numeric" => Ok(ParamType::Numeric),
        "Boolean" => Ok(ParamType::Boolean),
        "StringVal" => Ok(ParamType::StringVal),
        "AxisRef" => Ok(ParamType::AxisRef),
        "ParameterRef" => Err(
            "ParameterRef parameters must provide param_type as an object with side".to_string(),
        ),
        "Enum" => Err("Enum parameters must provide param_type as an object or array".to_string()),
        other => Err(format!("Unsupported param_type '{other}'")),
    }
}

#[cfg(feature = "model-api")]
fn parse_param_type_value(
    value: &Value,
) -> Result<crate::plugins::modeling::definition::ParamType, String> {
    use crate::plugins::modeling::definition::{BindingSide, ParamType};

    if let Some(string) = value.as_str() {
        return parse_param_type(Some(&Value::String(string.to_string())));
    }

    if let Some(object) = value.as_object() {
        let kind = object
            .get("kind")
            .and_then(|value| value.as_str())
            .unwrap_or("Numeric");
        return match kind {
            "Numeric" => Ok(ParamType::Numeric),
            "Boolean" => Ok(ParamType::Boolean),
            "StringVal" => Ok(ParamType::StringVal),
            "AxisRef" => Ok(ParamType::AxisRef),
            "ParameterRef" => {
                let side = object
                    .get("side")
                    .and_then(|value| value.as_str())
                    .ok_or_else(|| "ParameterRef param_type requires a 'side'".to_string())?;
                let side = match side {
                    "Host" => BindingSide::Host,
                    "Hosted" => BindingSide::Hosted,
                    other => {
                        return Err(format!(
                            "ParameterRef side must be Host or Hosted, got '{other}'"
                        ));
                    }
                };
                Ok(ParamType::ParameterRef { side })
            }
            "Enum" => {
                let variants = object
                    .get("variants")
                    .and_then(|value| value.as_array())
                    .ok_or_else(|| "Enum param_type requires a 'variants' array".to_string())?
                    .iter()
                    .map(|variant| {
                        variant
                            .as_str()
                            .map(str::to_string)
                            .ok_or_else(|| "Enum variants must be strings".to_string())
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(ParamType::Enum(variants))
            }
            other => Err(format!("Unsupported param_type '{other}'")),
        };
    }

    Err("param_type must be a string or object".to_string())
}

#[cfg(feature = "model-api")]
fn parse_override_policy(
    value: Option<&Value>,
) -> Result<crate::plugins::modeling::definition::OverridePolicy, String> {
    use crate::plugins::modeling::definition::OverridePolicy;

    match value
        .and_then(|value| value.as_str())
        .unwrap_or("Overridable")
    {
        "Locked" => Ok(OverridePolicy::Locked),
        "Overridable" => Ok(OverridePolicy::Overridable),
        "Required" => Ok(OverridePolicy::Required),
        other => Err(format!("Unsupported override_policy '{other}'")),
    }
}

/// Parse an optional `semantic_references` array into a validated set.
/// Absence yields an empty set; a malformed member is an error, never dropped.
#[cfg(feature = "model-api")]
fn parse_semantic_references(
    value: Option<&Value>,
) -> Result<crate::semantics::SemanticReferenceSet, String> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(Default::default());
    };
    let set: crate::semantics::SemanticReferenceSet = serde_json::from_value(value.clone())
        .map_err(|error| format!("Invalid semantic_references: {error}"))?;
    set.validate().map_err(|error| error.to_string())?;
    Ok(set)
}

#[cfg(feature = "model-api")]
fn parse_parameter_metadata(
    value: Option<&Value>,
) -> Result<crate::plugins::modeling::definition::ParameterMetadata, String> {
    use crate::plugins::modeling::definition::{
        ParameterMetadata, ParameterMutability, ParameterScaleBehavior,
    };
    use crate::plugins::units::ParameterUnit;

    let Some(value) = value else {
        return Ok(ParameterMetadata::default());
    };
    let object = value
        .as_object()
        .ok_or_else(|| "parameter metadata must be an object".to_string())?;
    let mutability = match object
        .get("mutability")
        .and_then(|value| value.as_str())
        .unwrap_or("Input")
    {
        "Input" => ParameterMutability::Input,
        "Derived" => ParameterMutability::Derived,
        other => return Err(format!("Unsupported parameter mutability '{other}'")),
    };
    let scale_behavior = object
        .get("scale_behavior")
        .and_then(|value| value.as_str())
        .map(|value| match value {
            "scale_with_occurrence" => Ok(ParameterScaleBehavior::ScaleWithOccurrence),
            "fixed_world" => Ok(ParameterScaleBehavior::FixedWorld),
            "ratio" => Ok(ParameterScaleBehavior::Ratio),
            "semantic" => Ok(ParameterScaleBehavior::Semantic),
            other => Err(format!("Unsupported parameter scale_behavior '{other}'")),
        })
        .transpose()?;

    Ok(ParameterMetadata {
        semantic_references: parse_semantic_references(object.get("semantic_references"))?,
        unit: object
            .get("unit")
            .map(|value| {
                serde_json::from_value::<ParameterUnit>(value.clone())
                    .map_err(|error| format!("Invalid parameter unit: {error}"))
            })
            .transpose()?,
        min: object.get("min").cloned(),
        max: object.get("max").cloned(),
        step: object.get("step").cloned(),
        category: object
            .get("category")
            .and_then(|value| value.as_str())
            .map(str::to_string),
        mutability,
        scale_behavior,
    })
}

#[cfg(feature = "model-api")]
fn parse_parameter_schema(
    value: Option<&Value>,
) -> Result<crate::plugins::modeling::definition::ParameterSchema, String> {
    use crate::plugins::modeling::definition::{ParameterDef, ParameterSchema};

    let Some(value) = value else {
        return Ok(ParameterSchema::default());
    };

    let parameters = value
        .as_array()
        .ok_or_else(|| "'parameters' must be an array".to_string())?
        .iter()
        .map(|parameter| {
            let object = parameter
                .as_object()
                .ok_or_else(|| "each parameter must be an object".to_string())?;
            let name = object
                .get("name")
                .and_then(|value| value.as_str())
                .ok_or_else(|| "parameter missing 'name'".to_string())?
                .to_string();
            let param_type = object
                .get("param_type")
                .map(parse_param_type_value)
                .transpose()?
                .unwrap_or(crate::plugins::modeling::definition::ParamType::Numeric);
            // Accept `default_value` (canonical) or `default` (alias).
            // `default_value` takes precedence if both are present.
            let default_value = object
                .get("default_value")
                .or_else(|| object.get("default"))
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            let override_policy = parse_override_policy(object.get("override_policy"))?;
            let geometry_affecting = object
                .get("geometry_affecting")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let metadata = parse_parameter_metadata(object.get("metadata"))?;
            Ok(ParameterDef {
                name,
                param_type,
                default_value,
                override_policy,
                geometry_affecting,
                metadata,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;

    Ok(ParameterSchema(parameters))
}

#[cfg(feature = "model-api")]
fn parse_optional_void_declaration(
    value: Option<&Value>,
) -> Result<Option<crate::plugins::modeling::void_declaration::VoidDeclaration>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    serde_json::from_value(value.clone())
        .map(Some)
        .map_err(|e| format!("void_declaration must be a typed VoidDeclaration JSON: {e}"))
}

#[cfg(feature = "model-api")]
fn parse_definition_kind(
    value: Option<&Value>,
) -> Result<crate::plugins::modeling::definition::DefinitionKind, String> {
    use crate::plugins::modeling::definition::DefinitionKind;

    match value.and_then(|value| value.as_str()).unwrap_or("Solid") {
        "Solid" => Ok(DefinitionKind::Solid),
        "Annotation" => Ok(DefinitionKind::Annotation),
        other => Err(format!("Unsupported definition_kind '{other}'")),
    }
}

#[cfg(feature = "model-api")]
fn parse_representation_kind(
    value: Option<&Value>,
) -> Result<crate::plugins::modeling::definition::RepresentationKind, String> {
    parse_representation_kind_label(
        value
            .and_then(|value| value.as_str())
            .unwrap_or("PrimaryGeometry"),
    )
}

#[cfg(feature = "model-api")]
fn parse_representation_kind_label(
    value: &str,
) -> Result<crate::plugins::modeling::definition::RepresentationKind, String> {
    use crate::plugins::modeling::definition::RepresentationKind;

    let label = value.trim();
    if label.is_empty() {
        return Err("representation kind must be non-empty".to_string());
    }
    match label.to_ascii_lowercase().as_str() {
        "primarygeometry" | "primary_geometry" | "primary" => {
            Ok(RepresentationKind::PrimaryGeometry)
        }
        "annotation" => Ok(RepresentationKind::Annotation),
        "reference" => Ok(RepresentationKind::Reference),
        other => Err(format!("Unsupported representation kind '{other}'")),
    }
}

#[cfg(feature = "model-api")]
fn parse_representation_role(
    value: Option<&Value>,
) -> Result<crate::plugins::modeling::definition::RepresentationRole, String> {
    parse_representation_role_label(value.and_then(|value| value.as_str()).unwrap_or("Body"))
}

#[cfg(feature = "model-api")]
fn parse_representation_role_label(
    value: &str,
) -> Result<crate::plugins::modeling::definition::RepresentationRole, String> {
    use crate::plugins::modeling::definition::RepresentationRole;

    let label = value.trim();
    if label.is_empty() {
        return Err("representation role must be non-empty".to_string());
    }
    Ok(match label.to_ascii_lowercase().as_str() {
        "body" => RepresentationRole::Body,
        "axis" => RepresentationRole::Axis,
        "footprint" | "foot_print" => RepresentationRole::Footprint,
        "boundingbox" | "bounding_box" | "box" => RepresentationRole::BoundingBox,
        "annotation" => RepresentationRole::Annotation,
        "cog" | "centerofgravity" | "center_of_gravity" | "centreofgravity"
        | "centre_of_gravity" => RepresentationRole::CoG,
        _ => RepresentationRole::Custom(label.to_string()),
    })
}

#[cfg(feature = "model-api")]
fn parse_level_of_detail_label(
    value: &str,
) -> Result<crate::plugins::modeling::definition::LevelOfDetail, String> {
    use crate::plugins::modeling::definition::LevelOfDetail;

    match value.trim().to_ascii_lowercase().as_str() {
        "conceptual" => Ok(LevelOfDetail::Conceptual),
        "schematic" => Ok(LevelOfDetail::Schematic),
        "detailed" | "detail" => Ok(LevelOfDetail::Detailed),
        "fabrication" | "fabrication_ready" => Ok(LevelOfDetail::Fabrication),
        other => Err(format!("Unsupported level of detail '{other}'")),
    }
}

#[cfg(feature = "model-api")]
fn parse_update_policy_label(
    value: &str,
) -> Result<crate::plugins::modeling::definition::UpdatePolicy, String> {
    use crate::plugins::modeling::definition::UpdatePolicy;

    match value.trim().to_ascii_lowercase().as_str() {
        "always" => Ok(UpdatePolicy::Always),
        "ondemand" | "on_demand" | "on-demand" => Ok(UpdatePolicy::OnDemand),
        "frozen" => Ok(UpdatePolicy::Frozen),
        other => Err(format!("Unsupported update policy '{other}'")),
    }
}

#[cfg(feature = "model-api")]
fn parse_representations(
    object: &serde_json::Map<String, Value>,
) -> Result<Vec<crate::plugins::modeling::definition::RepresentationDecl>, String> {
    use crate::plugins::modeling::definition::{
        RepresentationDecl, RepresentationKind, RepresentationRole,
    };

    if let Some(value) = object.get("representations") {
        return value
            .as_array()
            .ok_or_else(|| "'representations' must be an array".to_string())?
            .iter()
            .map(|representation| {
                let representation = representation
                    .as_object()
                    .ok_or_else(|| "each representation must be an object".to_string())?;
                let kind = parse_representation_kind(representation.get("kind"))?;
                let role = parse_representation_role(representation.get("role"))?;
                let lod = representation
                    .get("lod")
                    .and_then(|value| value.as_str())
                    .map(parse_level_of_detail_label)
                    .transpose()?;
                let update_policy = representation
                    .get("update_policy")
                    .and_then(|value| value.as_str())
                    .map(parse_update_policy_label)
                    .transpose()?;
                Ok(RepresentationDecl {
                    kind,
                    role,
                    lod,
                    update_policy,
                })
            })
            .collect();
    }

    Ok(vec![RepresentationDecl::new(
        RepresentationKind::PrimaryGeometry,
        RepresentationRole::Body,
    )])
}

#[cfg(feature = "model-api")]
fn parse_evaluators(
    object: &serde_json::Map<String, Value>,
) -> Result<Vec<crate::plugins::modeling::definition::EvaluatorDecl>, String> {
    use crate::plugins::modeling::definition::{EvaluatorDecl, RectangularExtrusionEvaluator};

    if let Some(value) = object.get("evaluators") {
        return value
            .as_array()
            .ok_or_else(|| "'evaluators' must be an array".to_string())?
            .iter()
            .map(|evaluator| {
                let evaluator = evaluator
                    .as_object()
                    .ok_or_else(|| "each evaluator must be an object".to_string())?;
                let kind = evaluator
                    .get("kind")
                    .and_then(|value| value.as_str())
                    .unwrap_or("RectangularExtrusion");
                match kind {
                    "RectangularExtrusion" => Ok(EvaluatorDecl::RectangularExtrusion(
                        RectangularExtrusionEvaluator {
                            width_param: evaluator
                                .get("width_param")
                                .and_then(|value| value.as_str())
                                .unwrap_or("width")
                                .to_string(),
                            depth_param: evaluator
                                .get("depth_param")
                                .and_then(|value| value.as_str())
                                .unwrap_or("depth")
                                .to_string(),
                            height_param: evaluator
                                .get("height_param")
                                .and_then(|value| value.as_str())
                                .unwrap_or("height")
                                .to_string(),
                        },
                    )),
                    other => Err(format!("Unsupported evaluator kind '{other}'")),
                }
            })
            .collect();
    }

    // Bind the default extrusion evaluator to the caller's ACTUAL parameter
    // names so a leaf can never silently render zero-size geometry from a
    // name mismatch. Resolution per axis: explicit `<axis>_param` override →
    // a param named exactly `<axis>` → a param whose name contains `<axis>`
    // (e.g. `width_mm`) → the param in that positional slot → the literal axis.
    let param_names: Vec<String> = object
        .get("parameters")
        .and_then(|value| value.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    p.get("name")
                        .and_then(|n| n.as_str())
                        .map(|s| s.to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    let resolve = |axis: &str, idx: usize| -> String {
        if let Some(explicit) = object
            .get(&format!("{axis}_param"))
            .and_then(|value| value.as_str())
        {
            return explicit.to_string();
        }
        if param_names.iter().any(|n| n == axis) {
            return axis.to_string();
        }
        if let Some(n) = param_names
            .iter()
            .find(|n| n.to_ascii_lowercase().contains(axis))
        {
            return n.clone();
        }
        if let Some(n) = param_names.get(idx) {
            return n.clone();
        }
        axis.to_string()
    };
    Ok(vec![EvaluatorDecl::RectangularExtrusion(
        RectangularExtrusionEvaluator {
            width_param: resolve("width", 0),
            height_param: resolve("height", 1),
            depth_param: resolve("depth", 2),
        },
    )])
}

#[cfg(feature = "model-api")]
fn parse_optional_compound(
    object: &serde_json::Map<String, Value>,
) -> Result<Option<crate::plugins::modeling::definition::CompoundDefinition>, String> {
    object
        .get("compound")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|error| format!("invalid 'compound': {error}"))
}

#[cfg(feature = "model-api")]
fn parse_optional_base_definition_id(
    object: &serde_json::Map<String, Value>,
) -> Result<Option<crate::plugins::modeling::definition::DefinitionId>, String> {
    object
        .get("base_definition_id")
        .map(|value| {
            if value.is_null() {
                Ok(None)
            } else {
                value
                    .as_str()
                    .map(|id| {
                        Some(crate::plugins::modeling::definition::DefinitionId(
                            id.to_string(),
                        ))
                    })
                    .ok_or_else(|| "'base_definition_id' must be a string or null".to_string())
            }
        })
        .transpose()
        .map(Option::flatten)
}

#[cfg(feature = "model-api")]
fn definition_to_entry(
    def: &crate::plugins::modeling::definition::Definition,
    effective_def: &crate::plugins::modeling::definition::Definition,
) -> DefinitionEntry {
    DefinitionEntry {
        definition_id: def.id.to_string(),
        name: def.name.clone(),
        definition_kind: format!("{:?}", effective_def.definition_kind),
        definition_version: def.definition_version,
        parameter_names: effective_def
            .interface
            .parameters
            .0
            .iter()
            .map(|p| p.name.clone())
            .collect(),
        full: serde_json::to_value(def).unwrap_or(serde_json::Value::Null),
        effective_full: serde_json::to_value(effective_def).unwrap_or(serde_json::Value::Null),
    }
}

#[cfg(feature = "model-api")]
fn definition_library_to_entry(
    library: &crate::plugins::modeling::definition::DefinitionLibrary,
) -> DefinitionLibraryEntry {
    let summary = library.summary();
    DefinitionLibraryEntry {
        library_id: summary.library_id,
        name: summary.name,
        scope: summary.scope,
        definition_count: summary.definition_count,
        source_path: summary.source_path,
        curator_release: None,
    }
}

#[cfg(feature = "model-api")]
fn draft_to_entry(
    definitions: &dyn crate::plugins::modeling::definition::DefinitionLookup,
    libraries: &crate::plugins::modeling::definition::DefinitionLibraryRegistry,
    draft: &crate::plugins::definition_authoring::DefinitionDraft,
) -> DefinitionDraftEntry {
    let effective_full = crate::plugins::definition_authoring::draft_effective_definition(
        definitions,
        libraries,
        draft,
    )
    .ok()
    .and_then(|effective| serde_json::to_value(effective).ok())
    .unwrap_or(Value::Null);

    DefinitionDraftEntry {
        draft_id: draft.draft_id.to_string(),
        source_definition_id: draft.source_definition_id.as_ref().map(ToString::to_string),
        source_library_id: draft.source_library_id.as_ref().map(ToString::to_string),
        definition_id: draft.working_copy.id.to_string(),
        name: draft.working_copy.name.clone(),
        definition_version: draft.working_copy.definition_version,
        dirty: draft.dirty,
        full: serde_json::to_value(&draft.working_copy).unwrap_or(Value::Null),
        effective_full,
        warnings: Vec::new(),
    }
}

#[cfg(feature = "model-api")]
fn compile_summary_to_result(
    effective_full: Value,
    summary: crate::plugins::definition_authoring::DefinitionCompileSummary,
) -> DefinitionCompileResult {
    DefinitionCompileResult {
        target_id: summary.target_id,
        effective_full,
        nodes: summary.nodes,
        edges: summary
            .edges
            .into_iter()
            .map(|edge| DefinitionCompileEdge {
                from: edge.from,
                to: edge.to,
            })
            .collect(),
        child_slot_count: summary.child_slot_count,
        collection_slots: summary
            .collection_slots
            .into_iter()
            .map(|slot| DefinitionCollectionSlotResult {
                slot_id: slot.slot_id,
                count: slot.count,
                layout: slot.layout,
            })
            .collect(),
        derived_parameter_count: summary.derived_parameter_count,
        constraint_count: summary.constraint_count,
        anchor_count: summary.anchor_count,
    }
}

#[cfg(feature = "model-api")]
fn definition_explain_value_to_result(value: Value) -> ApiResult<DefinitionExplainResult> {
    let object = value
        .as_object()
        .ok_or_else(|| "definition.explain result must be a JSON object".to_string())?;
    let raw_full = object.get("raw_full").cloned().unwrap_or(Value::Null);
    let effective_full = object.get("effective_full").cloned().unwrap_or(Value::Null);
    let local_parameter_names = serde_json::from_value::<Vec<String>>(
        object
            .get("local_parameter_names")
            .cloned()
            .unwrap_or_else(|| serde_json::json!([])),
    )
    .map_err(|error| error.to_string())?;
    let inherited_parameter_names = serde_json::from_value::<Vec<String>>(
        object
            .get("inherited_parameter_names")
            .cloned()
            .unwrap_or_else(|| serde_json::json!([])),
    )
    .map_err(|error| error.to_string())?;
    let local_child_slot_ids = serde_json::from_value::<Vec<String>>(
        object
            .get("local_child_slot_ids")
            .cloned()
            .unwrap_or_else(|| serde_json::json!([])),
    )
    .map_err(|error| error.to_string())?;
    let inherited_child_slot_ids = serde_json::from_value::<Vec<String>>(
        object
            .get("inherited_child_slot_ids")
            .cloned()
            .unwrap_or_else(|| serde_json::json!([])),
    )
    .map_err(|error| error.to_string())?;
    let resolved_collection_slots = serde_json::from_value::<Vec<Value>>(
        object
            .get("resolved_collection_slots")
            .cloned()
            .unwrap_or_else(|| serde_json::json!([])),
    )
    .map_err(|error| error.to_string())?;
    let compile_summary =
        serde_json::from_value::<crate::plugins::definition_authoring::DefinitionCompileSummary>(
            object
                .get("compile")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({})),
        )
        .map_err(|error| error.to_string())?;
    let compile = compile_summary_to_result(effective_full.clone(), compile_summary);

    Ok(DefinitionExplainResult {
        target_id: compile.target_id.clone(),
        raw_full,
        effective_full,
        local_parameter_names,
        inherited_parameter_names,
        local_child_slot_ids,
        inherited_child_slot_ids,
        resolved_collection_slots,
        compile,
    })
}

#[cfg(feature = "model-api")]
fn build_definition_from_object(
    object: &serde_json::Map<String, Value>,
) -> Result<crate::plugins::modeling::definition::Definition, String> {
    use crate::plugins::modeling::definition::{
        Definition, DefinitionBody, DefinitionId, Interface,
    };

    let name = object
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Missing 'name'".to_string())?
        .to_string();

    let legacy_body_present = object.contains_key("evaluators")
        || object.contains_key("representations")
        || object.contains_key("compound");
    let body = if let Some(value) = object.get("body") {
        if legacy_body_present {
            return Err(
                "Definition authoring input cannot contain both canonical 'body' and legacy evaluators/representations/compound fields"
                    .to_string(),
            );
        }
        serde_json::from_value::<DefinitionBody>(value.clone())
            .map_err(|error| format!("invalid canonical Definition 'body': {error}"))?
    } else {
        DefinitionBody::new(
            parse_evaluators(object)?,
            parse_representations(object)?,
            parse_optional_compound(object)?,
        )
    };
    body.validate_schema_version()?;

    Ok(Definition {
        semantic_references: parse_semantic_references(object.get("semantic_references"))?,
        id: DefinitionId::new(),
        base_definition_id: parse_optional_base_definition_id(object)?,
        name,
        definition_kind: parse_definition_kind(object.get("definition_kind"))?,
        definition_version: 1,
        interface: Interface {
            refinement: object
                .get("refinement")
                .map(|v| serde_json::from_value(v.clone()))
                .transpose()
                .map_err(|e| format!("Invalid component refinement: {e}"))?,
            parameters: parse_parameter_schema(object.get("parameters"))?,
            void_declaration: parse_optional_void_declaration(object.get("void_declaration"))?,
            host_capabilities: Vec::new(),
            hosted_requirements: Vec::new(),
            external_context_requirements: Vec::new(),
        },
        body,
        material_assignment: object
            .get("material_assignment")
            .map(crate::plugins::materials::material_assignment_option_from_value)
            .transpose()?
            .flatten(),
        visibility: crate::plugins::modeling::definition::DefinitionVisibility::PublicRoot,
        domain_data: object.get("domain_data").cloned().unwrap_or(Value::Null),
    })
}

#[cfg(feature = "model-api")]
fn resolve_definition_analysis_target(
    world: &World,
    object: &serde_json::Map<String, Value>,
) -> ApiResult<(
    crate::plugins::modeling::definition::DefinitionSnapshot,
    crate::plugins::modeling::definition::Definition,
)> {
    let definitions = world.definitions();
    let libraries =
        world.resource::<crate::plugins::modeling::definition::DefinitionLibraryRegistry>();

    if let Some(draft_id) = object.get("draft_id").and_then(Value::as_str) {
        let drafts =
            world.resource::<crate::plugins::definition_authoring::DefinitionDraftRegistry>();
        let draft = drafts
            .get(&crate::plugins::definition_authoring::DefinitionDraftId(
                draft_id.to_string(),
            ))
            .ok_or_else(|| format!("Definition draft '{}' not found", draft_id))?;
        let preview = crate::plugins::definition_authoring::preview_registry_for_draft(
            &definitions,
            libraries,
            draft,
        )?;
        Ok((preview, draft.working_copy.clone()))
    } else {
        let definition_id = object
            .get("definition_id")
            .and_then(Value::as_str)
            .ok_or_else(|| "Provide either 'draft_id' or 'definition_id'".to_string())?;
        let library_id = object.get("library_id").and_then(Value::as_str);
        let (definition, _, _, _) =
            crate::plugins::definition_authoring::resolve_definition_for_authoring(
                &definitions,
                libraries,
                definition_id,
                library_id,
            )?;
        let mut preview = definitions.snapshot();
        if let Some(library_id) = library_id {
            let library = libraries
                .get(&crate::plugins::modeling::definition::DefinitionLibraryId(
                    library_id.to_string(),
                ))
                .ok_or_else(|| format!("Definition library '{}' not found", library_id))?;
            for library_definition in library.definitions.values() {
                preview.insert(library_definition.clone());
            }
        }
        Ok((preview, definition))
    }
}

#[cfg(feature = "model-api")]
/// List definitions in the registry.
///
/// When `include_internal` is `false` (the default for MCP exposure and the
/// browser), `InternalPart` definitions are excluded so agents and users see
/// only user-facing families.  Pass `true` to retrieve the full set for
/// debugging, parent navigation, or migration work.
pub fn handle_list_definitions(world: &World) -> Vec<DefinitionEntry> {
    handle_list_definitions_filtered(world, false)
}

#[cfg(feature = "model-api")]
pub fn handle_list_definitions_filtered(
    world: &World,
    include_internal: bool,
) -> Vec<DefinitionEntry> {
    use crate::plugins::modeling::definition::DefinitionVisibility;
    let registry = world.definitions();
    registry
        .list()
        .into_iter()
        .filter(|definition| {
            include_internal || definition.visibility != DefinitionVisibility::InternalPart
        })
        .filter_map(|definition| {
            registry
                .effective_definition(&definition.id)
                .ok()
                .map(|effective| definition_to_entry(definition, &effective))
        })
        .collect()
}

#[cfg(feature = "model-api")]
pub fn handle_get_definition(world: &World, definition_id: String) -> ApiResult<DefinitionEntry> {
    use crate::plugins::modeling::definition::DefinitionId;
    let id = DefinitionId(definition_id.clone());
    let registry = world.definitions();
    let definition = registry
        .get(&id)
        .ok_or_else(|| format!("Definition '{definition_id}' not found"))?;
    let effective = registry.effective_definition(&id)?;
    Ok(definition_to_entry(definition, &effective))
}

#[cfg(feature = "model-api")]
pub fn handle_list_definition_libraries(world: &World) -> Vec<DefinitionLibraryEntry> {
    use crate::plugins::modeling::definition::DefinitionLibraryRegistry;

    let registry = world.resource::<DefinitionLibraryRegistry>();
    registry
        .list()
        .into_iter()
        .map(|library| DefinitionLibraryEntry {
            curator_release: registry.curator_release(&library.id).cloned(),
            ..definition_library_to_entry(library)
        })
        .collect()
}

#[cfg(feature = "model-api")]
pub fn handle_get_definition_library(world: &World, library_id: String) -> ApiResult<Value> {
    use crate::plugins::modeling::definition::{DefinitionLibraryId, DefinitionLibraryRegistry};

    let id = DefinitionLibraryId(library_id.clone());
    let library = world
        .resource::<DefinitionLibraryRegistry>()
        .get(&id)
        .ok_or_else(|| format!("Definition library '{library_id}' not found"))?;

    let mut value = serde_json::to_value(library).map_err(|error| error.to_string())?;
    value["shared_revision"] =
        serde_json::to_value(crate::plugins::knowledge_cloud::installed_revision(
            world,
            "definition_library.v1",
            &library_id,
        ))
        .map_err(|e| e.to_string())?;
    value["curator_release"] = serde_json::to_value(
        world
            .resource::<DefinitionLibraryRegistry>()
            .curator_release(&id),
    )
    .map_err(|e| e.to_string())?;
    value["project_adoption"] = json!({"next_tool":"definition.adopt", "library_id":library_id,
        "notice":"Inspect the component, then add its definition_id explicitly. Adoption pins a project copy and its dependencies in one undo step; placement is separate. Future library releases never silently update project components."});
    Ok(value)
}

#[cfg(feature = "model-api")]
pub fn handle_create_definition(world: &mut World, request: Value) -> ApiResult<DefinitionEntry> {
    use crate::plugins::commands::enqueue_create_definition;

    let obj = request
        .as_object()
        .ok_or_else(|| "definition.create expects a JSON object".to_string())?;

    let definition = build_definition_from_object(obj)?;
    if let Some(assignment) = &definition.material_assignment {
        crate::plugins::materials::validate_material_assignment(world, assignment)?;
    }
    let entry = {
        let registry = world.definitions();
        registry.validate_definition(&definition)?;
        let mut preview = registry.snapshot();
        preview.insert(definition.clone());
        let effective = preview.effective_definition(&definition.id)?;
        definition_to_entry(&definition, &effective)
    };
    enqueue_create_definition(world, definition);
    flush_model_api_write_pipeline(world);
    Ok(entry)
}

#[cfg(feature = "model-api")]
pub fn handle_update_definition(world: &mut World, request: Value) -> ApiResult<DefinitionEntry> {
    use crate::plugins::commands::enqueue_update_definition;
    use crate::plugins::modeling::definition::DefinitionId;

    let obj = request
        .as_object()
        .ok_or_else(|| "definition.update expects a JSON object".to_string())?;

    let id_str = obj
        .get("definition_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Missing 'definition_id'".to_string())?;
    let id = DefinitionId(id_str.to_string());

    let before = world
        .definitions()
        .get(&id)
        .cloned()
        .ok_or_else(|| format!("Definition '{id_str}' not found"))?;

    let mut after = before.clone();
    after.definition_version += 1;

    if let Some(name_val) = obj.get("name") {
        if let Some(n) = name_val.as_str() {
            after.name = n.to_string();
        }
    }

    if obj.contains_key("definition_kind") {
        after.definition_kind = parse_definition_kind(obj.get("definition_kind"))?;
    }

    if obj.contains_key("base_definition_id") {
        after.base_definition_id = parse_optional_base_definition_id(obj)?;
    }

    if let Some(value) = obj.get("refinement") {
        after.interface.refinement = if value.is_null() {
            None
        } else {
            Some(
                serde_json::from_value(value.clone())
                    .map_err(|e| format!("Invalid component refinement: {e}"))?,
            )
        };
    }

    if obj.contains_key("parameters") {
        after.interface.parameters = parse_parameter_schema(obj.get("parameters"))?;
    }

    if obj.contains_key("void_declaration") {
        after.interface.void_declaration =
            parse_optional_void_declaration(obj.get("void_declaration"))?;
    }

    let legacy_body_update = obj.contains_key("evaluators")
        || obj.contains_key("representations")
        || obj.contains_key("compound")
        || obj.contains_key("width_param")
        || obj.contains_key("depth_param")
        || obj.contains_key("height_param");
    if let Some(body) = obj.get("body") {
        if legacy_body_update {
            return Err(
                "Definition update cannot contain both canonical 'body' and legacy evaluators/representations/compound fields"
                    .to_string(),
            );
        }
        after.body = serde_json::from_value(body.clone())
            .map_err(|error| format!("invalid canonical Definition 'body': {error}"))?;
        after.body.validate_schema_version()?;
    } else {
        if obj.contains_key("evaluators")
            || obj.contains_key("width_param")
            || obj.contains_key("depth_param")
            || obj.contains_key("height_param")
        {
            after.body.evaluators = parse_evaluators(obj)?;
        }
        if obj.contains_key("representations") {
            after.body.representations = parse_representations(obj)?;
        }
        if obj.contains_key("compound") {
            after.body.compound = parse_optional_compound(obj)?;
        }
    }

    if let Some(value) = obj.get("material_assignment") {
        after.material_assignment =
            crate::plugins::materials::material_assignment_option_from_value(value)?;
        if let Some(assignment) = &after.material_assignment {
            crate::plugins::materials::validate_material_assignment(world, assignment)?;
        }
    }

    if obj.contains_key("domain_data") {
        after.domain_data = obj.get("domain_data").cloned().unwrap_or(Value::Null);
    }

    if obj.contains_key("semantic_references") {
        after.semantic_references = parse_semantic_references(obj.get("semantic_references"))?;
    }

    let entry = {
        let registry = world.definitions();
        registry.validate_definition(&after)?;
        let mut preview = registry.snapshot();
        preview.insert(after.clone());
        let effective = preview.effective_definition(&after.id)?;
        definition_to_entry(&after, &effective)
    };
    enqueue_update_definition(world, before, after);
    flush_model_api_write_pipeline(world);
    Ok(entry)
}

#[cfg(feature = "model-api")]
fn mutate_definition_representations<F>(
    world: &mut World,
    definition_id: &str,
    mutate: F,
) -> ApiResult<DefinitionEntry>
where
    F: FnOnce(&mut crate::plugins::modeling::definition::Definition) -> Result<(), String>,
{
    use crate::plugins::commands::enqueue_update_definition;
    use crate::plugins::modeling::definition::DefinitionId;

    let id_str = definition_id.trim();
    if id_str.is_empty() {
        return Err("definition_id must be non-empty".to_string());
    }
    let id = DefinitionId(id_str.to_string());
    let before = world
        .definitions()
        .get(&id)
        .cloned()
        .ok_or_else(|| format!("Definition '{id_str}' not found"))?;

    let mut after = before.clone();
    mutate(&mut after)?;
    after.definition_version += 1;

    let entry = {
        let registry = world.definitions();
        registry.validate_definition(&after)?;
        let mut preview = registry.snapshot();
        preview.insert(after.clone());
        let effective = preview.effective_definition(&after.id)?;
        definition_to_entry(&after, &effective)
    };
    enqueue_update_definition(world, before, after);
    flush_model_api_write_pipeline(world);
    Ok(entry)
}

#[cfg(feature = "model-api")]
fn find_representation_index(
    definition_name: &str,
    representations: &[crate::plugins::modeling::definition::RepresentationDecl],
    kind: &crate::plugins::modeling::definition::RepresentationKind,
    role: Option<&crate::plugins::modeling::definition::RepresentationRole>,
) -> Result<usize, String> {
    let matches: Vec<usize> = representations
        .iter()
        .enumerate()
        .filter_map(|(index, representation)| {
            if &representation.kind == kind && role.is_none_or(|role| &representation.role == role)
            {
                Some(index)
            } else {
                None
            }
        })
        .collect();
    match matches.as_slice() {
        [] => Err(format!(
            "Definition '{definition_name}' has no representation matching kind {:?}",
            kind
        )),
        [index] => Ok(*index),
        _ => Err(format!(
            "Definition '{definition_name}' has multiple representations matching kind {:?}; provide role",
            kind
        )),
    }
}

#[cfg(feature = "model-api")]
pub fn handle_representation_declare(
    world: &mut World,
    request: RepresentationDeclareRequest,
) -> ApiResult<DefinitionEntry> {
    use crate::plugins::modeling::definition::RepresentationDecl;

    let kind = parse_representation_kind_label(&request.kind)?;
    let role = request
        .role
        .as_deref()
        .map(parse_representation_role_label)
        .transpose()?
        .unwrap_or(crate::plugins::modeling::definition::RepresentationRole::Body);
    let lod = request
        .lod
        .as_deref()
        .map(parse_level_of_detail_label)
        .transpose()?;
    let update_policy = request
        .update_policy
        .as_deref()
        .map(parse_update_policy_label)
        .transpose()?;

    mutate_definition_representations(world, &request.definition_id, move |definition| {
        let declaration = RepresentationDecl {
            kind: kind.clone(),
            role: role.clone(),
            lod,
            update_policy,
        };
        if let Some(existing) = definition
            .body
            .representations
            .iter_mut()
            .find(|representation| representation.kind == kind && representation.role == role)
        {
            *existing = declaration;
        } else {
            definition.body.representations.push(declaration);
        }
        Ok(())
    })
}

#[cfg(feature = "model-api")]
pub fn handle_representation_set_lod(
    world: &mut World,
    request: RepresentationSetLodRequest,
) -> ApiResult<DefinitionEntry> {
    let kind = parse_representation_kind_label(&request.kind)?;
    let role = request
        .role
        .as_deref()
        .map(parse_representation_role_label)
        .transpose()?;
    let lod = parse_level_of_detail_label(&request.lod)?;

    mutate_definition_representations(world, &request.definition_id, move |definition| {
        let index = find_representation_index(
            &definition.name,
            &definition.body.representations,
            &kind,
            role.as_ref(),
        )?;
        definition.body.representations[index].lod = Some(lod);
        Ok(())
    })
}

#[cfg(feature = "model-api")]
pub fn handle_representation_set_update_policy(
    world: &mut World,
    request: RepresentationSetUpdatePolicyRequest,
) -> ApiResult<DefinitionEntry> {
    let kind = parse_representation_kind_label(&request.kind)?;
    let role = request
        .role
        .as_deref()
        .map(parse_representation_role_label)
        .transpose()?;
    let update_policy = parse_update_policy_label(&request.update_policy)?;

    mutate_definition_representations(world, &request.definition_id, move |definition| {
        let index = find_representation_index(
            &definition.name,
            &definition.body.representations,
            &kind,
            role.as_ref(),
        )?;
        definition.body.representations[index].update_policy = Some(update_policy);
        Ok(())
    })
}

#[cfg(feature = "model-api")]
pub fn handle_list_definition_drafts(world: &World) -> Vec<DefinitionDraftEntry> {
    let definitions = world.definitions();
    let libraries =
        world.resource::<crate::plugins::modeling::definition::DefinitionLibraryRegistry>();
    let drafts = world.resource::<crate::plugins::definition_authoring::DefinitionDraftRegistry>();
    drafts
        .list()
        .into_iter()
        .map(|draft| draft_to_entry(&definitions, libraries, draft))
        .collect()
}

#[cfg(feature = "model-api")]
pub fn handle_get_definition_draft(
    world: &World,
    draft_id: String,
) -> ApiResult<DefinitionDraftEntry> {
    let draft_id = crate::plugins::definition_authoring::DefinitionDraftId(draft_id);
    let definitions = world.definitions();
    let libraries =
        world.resource::<crate::plugins::modeling::definition::DefinitionLibraryRegistry>();
    let drafts = world.resource::<crate::plugins::definition_authoring::DefinitionDraftRegistry>();
    let draft = drafts
        .get(&draft_id)
        .ok_or_else(|| format!("Definition draft '{}' not found", draft_id))?;
    Ok(draft_to_entry(&definitions, libraries, draft))
}

#[cfg(feature = "model-api")]
pub fn handle_open_definition_draft(
    world: &mut World,
    request: Value,
) -> ApiResult<DefinitionDraftEntry> {
    let object = request
        .as_object()
        .ok_or_else(|| "definition.draft.open expects a JSON object".to_string())?;
    let definition_id = object
        .get("definition_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing 'definition_id'".to_string())?;
    let library_id = object.get("library_id").and_then(Value::as_str);

    let (definition, source_definition_id, source_library_id, _) = {
        let definitions = world.definitions();
        let libraries =
            world.resource::<crate::plugins::modeling::definition::DefinitionLibraryRegistry>();
        crate::plugins::definition_authoring::resolve_definition_for_authoring(
            &definitions,
            libraries,
            definition_id,
            library_id,
        )?
    };

    let draft_id = {
        let mut drafts =
            world.resource_mut::<crate::plugins::definition_authoring::DefinitionDraftRegistry>();
        drafts.insert(crate::plugins::definition_authoring::DefinitionDraft {
            draft_id: crate::plugins::definition_authoring::DefinitionDraftId::new(),
            source_definition_id,
            source_library_id,
            working_copy: definition,
            dirty: false,
        })
    };

    handle_get_definition_draft(world, draft_id.to_string())
}

#[cfg(feature = "model-api")]
pub fn handle_create_definition_draft(
    world: &mut World,
    request: Value,
) -> ApiResult<DefinitionDraftEntry> {
    let object = request
        .as_object()
        .ok_or_else(|| "definition.draft.create expects a JSON object".to_string())?;
    let definition = build_definition_from_object(object)?;

    {
        let registry = world.definitions();
        let mut preview = registry.snapshot();
        preview.insert(definition.clone());
        let _ = preview.effective_definition(&definition.id);
    }

    let draft_id = {
        let mut drafts =
            world.resource_mut::<crate::plugins::definition_authoring::DefinitionDraftRegistry>();
        drafts.insert(crate::plugins::definition_authoring::DefinitionDraft {
            draft_id: crate::plugins::definition_authoring::DefinitionDraftId::new(),
            source_definition_id: None,
            source_library_id: None,
            working_copy: definition,
            dirty: true,
        })
    };

    handle_get_definition_draft(world, draft_id.to_string())
}

#[cfg(feature = "model-api")]
pub fn handle_derive_definition_draft(
    world: &mut World,
    request: Value,
) -> ApiResult<DefinitionDraftEntry> {
    let object = request
        .as_object()
        .ok_or_else(|| "definition.draft.derive expects a JSON object".to_string())?;
    let definition_id = object
        .get("definition_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing 'definition_id'".to_string())?;
    let library_id = object.get("library_id").and_then(Value::as_str);

    let (base_definition, _, source_library_id, effective_base) = {
        let definitions = world.definitions();
        let libraries =
            world.resource::<crate::plugins::modeling::definition::DefinitionLibraryRegistry>();
        crate::plugins::definition_authoring::resolve_definition_for_authoring(
            &definitions,
            libraries,
            definition_id,
            library_id,
        )?
    };
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("{} Variant", base_definition.name));
    let definition = crate::plugins::definition_authoring::derive_definition_from_base(
        &base_definition,
        &effective_base,
        name,
    );

    let draft_id = {
        let mut drafts =
            world.resource_mut::<crate::plugins::definition_authoring::DefinitionDraftRegistry>();
        drafts.insert(crate::plugins::definition_authoring::DefinitionDraft {
            draft_id: crate::plugins::definition_authoring::DefinitionDraftId::new(),
            source_definition_id: None,
            source_library_id,
            working_copy: definition,
            dirty: true,
        })
    };

    handle_get_definition_draft(world, draft_id.to_string())
}

#[cfg(feature = "model-api")]
pub fn handle_patch_definition_draft(
    world: &mut World,
    request: Value,
) -> ApiResult<DefinitionDraftEntry> {
    let object = request
        .as_object()
        .ok_or_else(|| "definition.draft.patch expects a JSON object".to_string())?;
    let draft_id = crate::plugins::definition_authoring::DefinitionDraftId(
        object
            .get("draft_id")
            .and_then(Value::as_str)
            .ok_or_else(|| "Missing 'draft_id'".to_string())?
            .to_string(),
    );

    let patches = if let Some(patches_value) = object.get("patches") {
        serde_json::from_value::<Vec<crate::plugins::definition_authoring::DefinitionPatch>>(
            patches_value.clone(),
        )
        .map_err(|error| error.to_string())?
    } else if let Some(patch_value) = object.get("patch") {
        vec![
            serde_json::from_value::<crate::plugins::definition_authoring::DefinitionPatch>(
                patch_value.clone(),
            )
            .map_err(|error| error.to_string())?,
        ]
    } else {
        return Err("Provide either 'patch' or 'patches'".to_string());
    };

    let definitions = world.definitions().snapshot();
    let libraries = world
        .resource::<crate::plugins::modeling::definition::DefinitionLibraryRegistry>()
        .clone();
    let warnings = patches
        .iter()
        .filter_map(|patch| patch.deprecation_warning().map(str::to_string))
        .collect::<Vec<_>>();

    {
        let mut drafts =
            world.resource_mut::<crate::plugins::definition_authoring::DefinitionDraftRegistry>();
        for patch in patches {
            crate::plugins::definition_authoring::apply_patch_to_draft(
                &definitions,
                &libraries,
                &mut drafts,
                &draft_id,
                patch,
            )?;
        }
    }

    let mut entry = handle_get_definition_draft(world, draft_id.to_string())?;
    entry.warnings = warnings;
    Ok(entry)
}

#[cfg(feature = "model-api")]
pub fn handle_publish_definition_draft(
    world: &mut World,
    draft_id: String,
) -> ApiResult<DefinitionEntry> {
    let draft_id = crate::plugins::definition_authoring::DefinitionDraftId(draft_id);
    let definition = crate::plugins::definition_authoring::publish_draft(world, &draft_id)?;
    let registry = world.definitions();
    let effective = registry.effective_definition(&definition.id)?;
    Ok(definition_to_entry(&definition, &effective))
}

#[cfg(feature = "model-api")]
pub fn handle_validate_definition(
    world: &World,
    request: Value,
) -> ApiResult<DefinitionValidationResult> {
    let object = request
        .as_object()
        .ok_or_else(|| "definition.validate expects a JSON object".to_string())?;
    if let Some(draft_id) = object.get("draft_id").and_then(Value::as_str) {
        let definitions = world.definitions();
        let libraries =
            world.resource::<crate::plugins::modeling::definition::DefinitionLibraryRegistry>();
        let drafts =
            world.resource::<crate::plugins::definition_authoring::DefinitionDraftRegistry>();
        let draft = drafts
            .get(&crate::plugins::definition_authoring::DefinitionDraftId(
                draft_id.to_string(),
            ))
            .ok_or_else(|| format!("Definition draft '{}' not found", draft_id))?;
        let preview = crate::plugins::definition_authoring::preview_registry_for_draft(
            &definitions,
            libraries,
            draft,
        )?;
        Ok(definition_validation_outcome(
            &preview,
            crate::plugins::definition_authoring::validate_draft(&definitions, libraries, draft),
        ))
    } else {
        let definition_id = object
            .get("definition_id")
            .and_then(Value::as_str)
            .ok_or_else(|| "Provide either 'draft_id' or 'definition_id'".to_string())?;
        let library_id = object.get("library_id").and_then(Value::as_str);
        let definitions = world.definitions();
        let libraries =
            world.resource::<crate::plugins::modeling::definition::DefinitionLibraryRegistry>();
        let (definition, _, _, _) =
            crate::plugins::definition_authoring::resolve_definition_for_authoring(
                &definitions,
                libraries,
                definition_id,
                library_id,
            )?;
        let mut preview = definitions.snapshot();
        if let Some(library_id) = library_id {
            let library = libraries
                .get(&crate::plugins::modeling::definition::DefinitionLibraryId(
                    library_id.to_string(),
                ))
                .ok_or_else(|| format!("Definition library '{}' not found", library_id))?;
            for library_definition in library.definitions.values() {
                preview.insert(library_definition.clone());
            }
        }
        let validated = preview
            .validate_definition(&definition)
            .and_then(|_| preview.effective_definition(&definition.id));
        Ok(definition_validation_outcome(&preview, validated))
    }
}

/// Fold structural validation and a default-parameter evaluation into one
/// result. A Definition that validates structurally but cannot evaluate its own
/// defaults (unit mismatch, unresolved reference, ...) must not report `ok`:
/// consumers would otherwise discover and instantiate a body that fails.
#[cfg(feature = "model-api")]
fn definition_validation_outcome(
    registry: &dyn crate::plugins::modeling::definition::DefinitionLookup,
    validated: Result<crate::plugins::modeling::definition::Definition, String>,
) -> DefinitionValidationResult {
    let effective = match validated {
        Ok(effective) => effective,
        Err(error) => {
            return DefinitionValidationResult {
                ok: false,
                errors: vec![error],
                effective_full: None,
                default_evaluation: None,
            }
        }
    };
    let default_evaluation = evaluate_definition_defaults(registry, &effective);
    let errors = match &default_evaluation {
        DefaultEvaluation::Failed { error } => vec![format!(
            "Default evaluation failed (definition.instantiate with no overrides would be refused): {error}"
        )],
        DefaultEvaluation::Passed { .. } | DefaultEvaluation::Skipped { .. } => Vec::new(),
    };
    DefinitionValidationResult {
        ok: errors.is_empty(),
        errors,
        effective_full: Some(serde_json::to_value(effective).unwrap_or(Value::Null)),
        default_evaluation: Some(default_evaluation),
    }
}

/// Evaluate the complete body (derived parameters, constraints, child-slot
/// bindings and transforms) with the Definition's own defaults.
#[cfg(feature = "model-api")]
fn evaluate_definition_defaults(
    registry: &dyn crate::plugins::modeling::definition::DefinitionLookup,
    effective: &crate::plugins::modeling::definition::Definition,
) -> DefaultEvaluation {
    use crate::plugins::modeling::definition::OverridePolicy;
    if let Some(parameter) = effective
        .interface
        .parameters
        .0
        .iter()
        .find(|p| p.override_policy == OverridePolicy::Required && p.default_value.is_null())
    {
        return DefaultEvaluation::Skipped {
            reason: format!(
                "parameter '{}' is required and has no default; evaluate it through definition.instantiate with an override",
                parameter.name
            ),
        };
    }
    let identity = crate::plugins::modeling::occurrence::OccurrenceIdentity::new(
        effective.id.clone(),
        effective.definition_version,
    );
    match crate::plugins::modeling::occurrence::occurrence_geometry_part_count(registry, &identity)
    {
        Ok(part_count) => DefaultEvaluation::Passed { part_count },
        Err(error) => DefaultEvaluation::Failed { error },
    }
}

#[cfg(feature = "model-api")]
pub fn handle_compile_definition(
    world: &World,
    request: Value,
) -> ApiResult<DefinitionCompileResult> {
    let object = request
        .as_object()
        .ok_or_else(|| "definition.compile expects a JSON object".to_string())?;
    let (preview, definition) = resolve_definition_analysis_target(world, object)?;
    let effective = preview.effective_definition(&definition.id)?;
    let summary =
        crate::plugins::definition_authoring::compile_definition_summary(&preview, &definition)?;
    Ok(compile_summary_to_result(
        serde_json::to_value(effective).unwrap_or(Value::Null),
        summary,
    ))
}

#[cfg(feature = "model-api")]
pub fn handle_explain_definition(
    world: &World,
    request: Value,
) -> ApiResult<DefinitionExplainResult> {
    let object = request
        .as_object()
        .ok_or_else(|| "definition.explain expects a JSON object".to_string())?;
    let (preview, definition) = resolve_definition_analysis_target(world, object)?;
    let explained =
        crate::plugins::definition_authoring::explain_definition(&preview, &definition)?;
    definition_explain_value_to_result(explained)
}

#[cfg(feature = "model-api")]
pub fn handle_create_definition_library(
    world: &mut World,
    request: Value,
) -> ApiResult<DefinitionLibraryEntry> {
    use crate::plugins::modeling::definition::{DefinitionLibraryRegistry, DefinitionLibraryScope};

    let object = request
        .as_object()
        .ok_or_else(|| "definition.library.create expects a JSON object".to_string())?;
    let name = object
        .get("name")
        .and_then(|value| value.as_str())
        .ok_or_else(|| "Missing 'name'".to_string())?;
    let scope = match object
        .get("scope")
        .and_then(|value| value.as_str())
        .unwrap_or("DocumentLocal")
    {
        "DocumentLocal" => DefinitionLibraryScope::DocumentLocal,
        "ExternalFile" => DefinitionLibraryScope::ExternalFile,
        other => return Err(format!("Unsupported library scope '{other}'")),
    };
    let source_path = object
        .get("source_path")
        .and_then(|value| value.as_str())
        .map(str::to_string);

    let library_id = world
        .resource_mut::<DefinitionLibraryRegistry>()
        .create_library(name.to_string(), scope, source_path);
    let library = world
        .resource::<DefinitionLibraryRegistry>()
        .get(&library_id)
        .cloned()
        .ok_or_else(|| {
            format!(
                "Definition library '{}' not found after creation",
                library_id
            )
        })?;

    Ok(definition_library_to_entry(&library))
}

#[cfg(feature = "model-api")]
pub fn handle_add_definition_to_library(
    world: &mut World,
    request: Value,
) -> ApiResult<DefinitionLibraryEntry> {
    use crate::plugins::modeling::definition::{
        DefinitionId, DefinitionLibraryId, DefinitionLibraryRegistry,
    };

    let object = request
        .as_object()
        .ok_or_else(|| "definition.library.add_definition expects a JSON object".to_string())?;
    let library_id = DefinitionLibraryId(
        object
            .get("library_id")
            .and_then(|value| value.as_str())
            .ok_or_else(|| "Missing 'library_id'".to_string())?
            .to_string(),
    );
    let definition_id = DefinitionId(
        object
            .get("definition_id")
            .and_then(|value| value.as_str())
            .ok_or_else(|| "Missing 'definition_id'".to_string())?
            .to_string(),
    );

    let definitions_to_add = {
        let registry = world.definitions();
        let root_definition = registry
            .get(&definition_id)
            .cloned()
            .ok_or_else(|| format!("Definition '{}' not found", definition_id))?;
        let mut definitions = Vec::new();
        let mut stack = vec![root_definition];
        let mut seen = std::collections::HashSet::new();
        while let Some(definition) = stack.pop() {
            if !seen.insert(definition.id.clone()) {
                continue;
            }
            if let Some(base_definition_id) = &definition.base_definition_id {
                if let Some(base_definition) = registry.get(base_definition_id).cloned() {
                    stack.push(base_definition);
                }
            }
            if let Some(compound) = &definition.body.compound {
                for slot in &compound.child_slots {
                    if let Some(child_definition) = registry.get(&slot.definition_id).cloned() {
                        stack.push(child_definition);
                    }
                }
            }
            definitions.push(definition);
        }
        definitions
    };

    let mut libraries = world.resource_mut::<DefinitionLibraryRegistry>();
    for definition in definitions_to_add {
        libraries.add_definition(&library_id, definition)?;
    }

    let library = world
        .resource::<DefinitionLibraryRegistry>()
        .get(&library_id)
        .cloned()
        .ok_or_else(|| format!("Definition library '{}' not found", library_id))?;

    Ok(definition_library_to_entry(&library))
}

#[cfg(feature = "model-api")]
pub fn handle_import_definition_library(
    world: &mut World,
    path: &str,
) -> ApiResult<DefinitionLibraryEntry> {
    use crate::plugins::modeling::definition::{
        DefinitionLibraryFile, DefinitionLibraryRegistry, DefinitionLibraryScope,
    };

    let contents = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    let mut file: DefinitionLibraryFile =
        serde_json::from_str(&contents).map_err(|error| error.to_string())?;
    if file.version != DefinitionLibraryFile::VERSION {
        return Err(format!(
            "Unsupported definition library version {} (expected {})",
            file.version,
            DefinitionLibraryFile::VERSION
        ));
    }
    file.library.scope = DefinitionLibraryScope::ExternalFile;
    file.library.source_path = Some(path.to_string());

    world
        .resource_mut::<DefinitionLibraryRegistry>()
        .insert(file.library.clone());

    Ok(definition_library_to_entry(&file.library))
}

#[cfg(feature = "model-api")]
pub fn handle_export_definition_library(
    world: &World,
    library_id: &str,
    path: &str,
) -> ApiResult<String> {
    use crate::plugins::modeling::definition::{
        DefinitionLibraryFile, DefinitionLibraryId, DefinitionLibraryRegistry,
    };

    let id = DefinitionLibraryId(library_id.to_string());
    let library = world
        .resource::<DefinitionLibraryRegistry>()
        .get(&id)
        .cloned()
        .ok_or_else(|| format!("Definition library '{}' not found", library_id))?;

    let file = DefinitionLibraryFile {
        version: DefinitionLibraryFile::VERSION,
        library,
    };
    let json = serde_json::to_string_pretty(&file).map_err(|error| error.to_string())?;
    std::fs::write(path, json).map_err(|error| error.to_string())?;
    Ok(path.to_string())
}

#[cfg(feature = "model-api")]
pub fn handle_list_workspace_definition_libraries(
    world: &mut World,
    request: Value,
) -> ApiResult<Vec<DefinitionLibraryEntry>> {
    let object = request
        .as_object()
        .ok_or_else(|| "definition.library.workspace.list expects a JSON object".to_string())?;
    let library_files = workspace_library_files_from_request(object)?;
    let mut entries = Vec::new();
    for path in library_files {
        let library = read_workspace_definition_library_file(&path)?;
        entries.push(definition_library_to_entry(&library));
        world
            .resource_mut::<crate::plugins::modeling::definition::DefinitionLibraryRegistry>()
            .insert(library);
    }
    entries.sort_by(|left, right| left.source_path.cmp(&right.source_path));
    Ok(entries)
}

#[cfg(feature = "model-api")]
pub fn handle_create_workspace_definition_library(
    world: &mut World,
    request: Value,
) -> ApiResult<DefinitionLibraryEntry> {
    use crate::plugins::modeling::definition::{
        DefinitionDraftStatus, DefinitionLibrary, DefinitionLibraryId, DefinitionLibraryScope,
    };

    let object = request
        .as_object()
        .ok_or_else(|| "definition.library.workspace.create expects a JSON object".to_string())?;
    let workspace_root = required_string(object, "workspace_root")?;
    let name = required_string(object, "name")?;
    let library_root = crate::plugins::workspace_library_root::ensure_workspace_library_root(
        workspace_root.as_ref(),
    )
    .map_err(|error| error.to_string())?;
    let library_id = DefinitionLibraryId::new();
    let source_path = library_root
        .join(format!("{}.json", library_id.0))
        .to_string_lossy()
        .into_owned();
    let library = DefinitionLibrary {
        id: library_id,
        name: name.to_string(),
        scope: DefinitionLibraryScope::WorkspaceLibrary,
        source_path: Some(source_path),
        tags: Vec::new(),
        definitions: HashMap::new(),
        draft_status: DefinitionDraftStatus::default(),
    };
    write_workspace_definition_library_file(&library)?;
    world
        .resource_mut::<crate::plugins::modeling::definition::DefinitionLibraryRegistry>()
        .insert(library.clone());
    Ok(definition_library_to_entry(&library))
}

#[cfg(feature = "model-api")]
pub fn handle_import_workspace_definition_draft(
    world: &mut World,
    request: Value,
) -> ApiResult<DefinitionLibraryEntry> {
    upsert_workspace_definition_draft(world, request, "definition.library.workspace.import_draft")
}

#[cfg(feature = "model-api")]
pub fn handle_update_workspace_definition_draft(
    world: &mut World,
    request: Value,
) -> ApiResult<DefinitionLibraryEntry> {
    upsert_workspace_definition_draft(world, request, "definition.library.workspace.update_draft")
}

#[cfg(feature = "model-api")]
pub fn handle_delete_workspace_definition_draft(
    world: &mut World,
    request: Value,
) -> ApiResult<DefinitionLibraryEntry> {
    use crate::plugins::modeling::definition::{DefinitionId, DefinitionLibraryId};

    let object = request.as_object().ok_or_else(|| {
        "definition.library.workspace.delete_draft expects a JSON object".to_string()
    })?;
    let library_id = DefinitionLibraryId(required_string(object, "library_id")?.to_string());
    let definition_id = DefinitionId(required_string(object, "definition_id")?.to_string());
    let mut library = workspace_library_from_registry(world, &library_id)?;
    if library.definitions.remove(&definition_id).is_none() {
        return Err(format!(
            "Definition '{}' not found in workspace library '{}'",
            definition_id, library_id
        ));
    }
    write_workspace_definition_library_file(&library)?;
    world
        .resource_mut::<crate::plugins::modeling::definition::DefinitionLibraryRegistry>()
        .insert(library.clone());
    Ok(definition_library_to_entry(&library))
}

#[cfg(feature = "model-api")]
fn upsert_workspace_definition_draft(
    world: &mut World,
    request: Value,
    tool_name: &str,
) -> ApiResult<DefinitionLibraryEntry> {
    use crate::plugins::{
        definition_authoring::{validate_draft, DefinitionDraftId},
        modeling::definition::DefinitionLibraryId,
    };

    let object = request
        .as_object()
        .ok_or_else(|| format!("{tool_name} expects a JSON object"))?;
    let library_id = DefinitionLibraryId(required_string(object, "library_id")?.to_string());
    let draft_id = DefinitionDraftId(required_string(object, "draft_id")?.to_string());
    let draft = world
        .resource::<crate::plugins::definition_authoring::DefinitionDraftRegistry>()
        .get(&draft_id)
        .cloned()
        .ok_or_else(|| format!("Definition draft '{}' not found", draft_id))?;
    {
        let definitions = world.definitions();
        let libraries =
            world.resource::<crate::plugins::modeling::definition::DefinitionLibraryRegistry>();
        validate_draft(&definitions, libraries, &draft)?;
    }

    let mut library = workspace_library_from_registry(world, &library_id)?;
    library.insert(draft.working_copy);
    write_workspace_definition_library_file(&library)?;
    world
        .resource_mut::<crate::plugins::modeling::definition::DefinitionLibraryRegistry>()
        .insert(library.clone());
    Ok(definition_library_to_entry(&library))
}

#[cfg(feature = "model-api")]
fn workspace_library_files_from_request(
    object: &serde_json::Map<String, Value>,
) -> ApiResult<Vec<std::path::PathBuf>> {
    if let Some(workspace_root) = object.get("workspace_root").and_then(Value::as_str) {
        let library_root = crate::plugins::workspace_library_root::workspace_library_root_for(
            workspace_root.as_ref(),
        );
        return crate::plugins::workspace_library_root::list_workspace_library_files(&library_root)
            .map_err(|error| error.to_string());
    }

    let start_dir = object
        .get("start_dir")
        .and_then(Value::as_str)
        .unwrap_or(".");
    crate::plugins::workspace_library_root::discover_workspace_library_files(start_dir.as_ref())
        .map(|files| files.unwrap_or_default())
        .map_err(|error| error.to_string())
}

#[cfg(feature = "model-api")]
fn read_workspace_definition_library_file(
    path: &std::path::Path,
) -> ApiResult<crate::plugins::modeling::definition::DefinitionLibrary> {
    use crate::plugins::modeling::definition::{DefinitionLibraryFile, DefinitionLibraryScope};

    let contents = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    let mut file: DefinitionLibraryFile =
        serde_json::from_str(&contents).map_err(|error| error.to_string())?;
    if file.version != DefinitionLibraryFile::VERSION {
        return Err(format!(
            "Unsupported definition library version {} (expected {})",
            file.version,
            DefinitionLibraryFile::VERSION
        ));
    }
    file.library.scope = DefinitionLibraryScope::WorkspaceLibrary;
    file.library.source_path = Some(path.to_string_lossy().into_owned());
    Ok(file.library)
}

#[cfg(feature = "model-api")]
fn write_workspace_definition_library_file(
    library: &crate::plugins::modeling::definition::DefinitionLibrary,
) -> ApiResult<()> {
    use crate::plugins::modeling::definition::{DefinitionLibraryFile, DefinitionLibraryScope};

    if library.scope != DefinitionLibraryScope::WorkspaceLibrary {
        return Err(format!(
            "Definition library '{}' is not a workspace library",
            library.id
        ));
    }
    let source_path = library
        .source_path
        .as_ref()
        .ok_or_else(|| format!("Workspace library '{}' has no source_path", library.id))?;
    let path = std::path::Path::new(source_path);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let file = DefinitionLibraryFile {
        version: DefinitionLibraryFile::VERSION,
        library: library.clone(),
    };
    let json = serde_json::to_string_pretty(&file).map_err(|error| error.to_string())?;
    std::fs::write(path, json).map_err(|error| error.to_string())
}

#[cfg(feature = "model-api")]
fn workspace_library_from_registry(
    world: &World,
    library_id: &crate::plugins::modeling::definition::DefinitionLibraryId,
) -> ApiResult<crate::plugins::modeling::definition::DefinitionLibrary> {
    use crate::plugins::modeling::definition::{DefinitionLibraryRegistry, DefinitionLibraryScope};

    let library = world
        .resource::<DefinitionLibraryRegistry>()
        .get(library_id)
        .cloned()
        .ok_or_else(|| format!("Definition library '{}' not found", library_id))?;
    if library.scope != DefinitionLibraryScope::WorkspaceLibrary {
        return Err(format!(
            "Definition library '{}' is not a workspace library",
            library_id
        ));
    }
    if library.source_path.is_none() {
        return Err(format!(
            "Workspace library '{}' has no source_path",
            library_id
        ));
    }
    Ok(library)
}

#[cfg(feature = "model-api")]
fn ensure_definition_available_for_request(
    world: &mut World,
    object: &serde_json::Map<String, Value>,
) -> ApiResult<(String, Vec<String>)> {
    let definition_id = object
        .get("definition_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing definition_id".to_string())?;
    crate::plugins::definition_adoption::resolve_for_placement(
        world,
        definition_id,
        object.get("library_id").and_then(Value::as_str),
    )
}

#[cfg(feature = "model-api")]
pub fn handle_instantiate_definition(
    world: &mut World,
    request: Value,
) -> ApiResult<InstantiateDefinitionResult> {
    let object = request
        .as_object()
        .ok_or_else(|| "definition.instantiate expects a JSON object".to_string())?;
    let (definition_id, imported_definition_ids) =
        ensure_definition_available_for_request(world, object)?;

    let mut request = request;
    request["definition_id"] = json!(definition_id);
    let element_id = handle_place_occurrence(world, request)?;
    Ok(InstantiateDefinitionResult {
        element_id,
        definition_id,
        imported_definition_ids,
        relation_ids: Vec::new(),
    })
}

#[cfg(feature = "model-api")]
fn value_vec3(value: &Value, context: &str) -> Result<Vec3, String> {
    let [x, y, z] = serde_json::from_value::<[f32; 3]>(value.clone())
        .map_err(|_| format!("{context} must be a [x, y, z] array"))?;
    Ok(Vec3::new(x, y, z))
}

#[cfg(feature = "model-api")]
fn vec3_value(vector: Vec3) -> Value {
    serde_json::json!([vector.x, vector.y, vector.z])
}

#[cfg(feature = "model-api")]
fn quat_value(rotation: Quat) -> Value {
    serde_json::json!([rotation.x, rotation.y, rotation.z, rotation.w])
}

#[cfg(feature = "model-api")]
fn infer_host_thickness_from_snapshot(snapshot: &BoxedEntity) -> Option<f32> {
    let bounds = snapshot.bounds()?;
    let extents = bounds.max - bounds.min;
    Some(extents.x.min(extents.y).min(extents.z))
}

#[cfg(feature = "model-api")]
fn extract_host_axis_from_snapshot(snapshot: &BoxedEntity) -> Option<Vec3> {
    snapshot.hosted_axis()
}

#[cfg(feature = "model-api")]
fn infer_face_anchors(
    snapshot: &BoxedEntity,
    opening_center: Vec3,
) -> Option<(HostedAnchor, HostedAnchor, f32)> {
    let thickness = infer_host_thickness_from_snapshot(snapshot)?;
    let axis = extract_host_axis_from_snapshot(snapshot).unwrap_or_else(|| {
        let bounds = snapshot
            .bounds()
            .unwrap_or(crate::authored_entity::EntityBounds {
                min: opening_center,
                max: opening_center,
            });
        let extents = bounds.max - bounds.min;
        if extents.x <= extents.y && extents.x <= extents.z {
            Vec3::X
        } else if extents.y <= extents.x && extents.y <= extents.z {
            Vec3::Y
        } else {
            Vec3::Z
        }
    });
    let anchors = crate::plugins::hosting_contracts::hosted_face_anchors(
        opening_center,
        Some(axis),
        Some(thickness as f64),
    );
    Some((anchors[1].clone(), anchors[2].clone(), thickness))
}

#[cfg(feature = "model-api")]
fn infer_position_along_host(snapshot: &BoxedEntity, point: Vec3) -> Option<f64> {
    snapshot.position_along_host(point)
}

#[cfg(feature = "model-api")]
fn infer_host_rotation(snapshot: &BoxedEntity) -> Option<Quat> {
    crate::plugins::hosting_contracts::planar_host_rotation(extract_host_axis_from_snapshot(
        snapshot,
    )?)
}

#[cfg(feature = "model-api")]
#[derive(Debug, Clone, Copy)]
struct HostedOpeningAxes {
    normal: SpatialAxis,
    in_plane: [SpatialAxis; 2],
}

#[cfg(feature = "model-api")]
fn axis_extent(bounds: crate::authored_entity::EntityBounds, axis: SpatialAxis) -> f32 {
    axis.bounds_max(bounds) - axis.bounds_min(bounds)
}

#[cfg(feature = "model-api")]
fn shortest_positive_axis(bounds: crate::authored_entity::EntityBounds) -> Option<SpatialAxis> {
    [SpatialAxis::X, SpatialAxis::Y, SpatialAxis::Z]
        .into_iter()
        .filter(|axis| axis_extent(bounds, *axis) > f32::EPSILON)
        .min_by(|a, b| axis_extent(bounds, *a).total_cmp(&axis_extent(bounds, *b)))
}

#[cfg(feature = "model-api")]
fn hosted_opening_axes(
    host_bounds: crate::authored_entity::EntityBounds,
) -> Option<HostedOpeningAxes> {
    let normal = shortest_positive_axis(host_bounds)?;
    let in_plane = match normal {
        SpatialAxis::X => [SpatialAxis::Y, SpatialAxis::Z],
        SpatialAxis::Y => [SpatialAxis::X, SpatialAxis::Z],
        SpatialAxis::Z => [SpatialAxis::X, SpatialAxis::Y],
    };
    Some(HostedOpeningAxes { normal, in_plane })
}

#[cfg(feature = "model-api")]
fn axis_name(axis: SpatialAxis) -> &'static str {
    match axis {
        SpatialAxis::X => "x",
        SpatialAxis::Y => "y",
        SpatialAxis::Z => "z",
    }
}

#[cfg(feature = "model-api")]
fn validation_measured(value: impl Into<Value>, unit: &str) -> MeasuredValue {
    MeasuredValue {
        value: value.into(),
        unit: unit.to_string(),
    }
}

#[cfg(feature = "model-api")]
fn hosted_opening_check(
    id: &str,
    label: &str,
    status: HostingCheckStatus,
    message: impl Into<String>,
    measured_value: Option<MeasuredValue>,
    expected_value: Option<MeasuredValue>,
    affected_region: Option<&str>,
) -> HostingValidationCheck {
    use crate::plugins::modeling::definition::ConstraintSeverity;

    HostingValidationCheck {
        id: HostingCheckId(id.to_string()),
        label: label.to_string(),
        severity: if matches!(status, HostingCheckStatus::Warning) {
            ConstraintSeverity::Warning
        } else {
            ConstraintSeverity::Error
        },
        status,
        message: message.into(),
        measured_value,
        expected_value,
        affected_region: affected_region.map(|region| HostAffectedRegion(region.to_string())),
    }
}

#[cfg(feature = "model-api")]
fn status_from_hosting_checks(checks: &[HostingValidationCheck]) -> HostingValidationStatus {
    if checks
        .iter()
        .any(|check| matches!(check.status, HostingCheckStatus::Failed))
    {
        HostingValidationStatus::Blocked
    } else if checks
        .iter()
        .any(|check| matches!(check.status, HostingCheckStatus::Warning))
    {
        HostingValidationStatus::Warning
    } else {
        HostingValidationStatus::Passed
    }
}

#[cfg(feature = "model-api")]
fn opening_id_from_contract_parameters(parameters: &Value) -> Option<ElementId> {
    parameters
        .get("opening_element_id")
        .and_then(Value::as_u64)
        .map(ElementId)
}

#[cfg(feature = "model-api")]
fn opening_id_from_occurrence(world: &World, occurrence_id: ElementId) -> Option<ElementId> {
    use crate::plugins::modeling::occurrence::OccurrenceIdentity;

    let mut query = world.try_query::<EntityRef>()?;
    query
        .iter(world)
        .find(|entity_ref| entity_ref.get::<ElementId>().copied() == Some(occurrence_id))
        .and_then(|entity_ref| entity_ref.get::<OccurrenceIdentity>())
        .and_then(|identity| identity.hosting.as_ref())
        .and_then(|hosting| hosting.opening_element_id)
}

#[cfg(feature = "model-api")]
fn hosted_occurrence_placement_center(world: &World, occurrence_id: ElementId) -> Option<Vec3> {
    use crate::plugins::modeling::occurrence::OccurrenceIdentity;

    let mut query = world.try_query::<EntityRef>()?;
    let entity_ref = query
        .iter(world)
        .find(|entity_ref| entity_ref.get::<ElementId>().copied() == Some(occurrence_id))?;
    entity_ref
        .get::<Transform>()
        .map(|transform| transform.translation)
        .or_else(|| {
            entity_ref
                .get::<OccurrenceIdentity>()
                .and_then(|identity| identity.hosting.as_ref())
                .and_then(|hosting| hosting.anchor_position("opening.center"))
        })
}

#[cfg(feature = "model-api")]
fn aperture_host_validation_result(
    policy: &crate::plugins::hosting_contracts::HostedGeometryPolicy,
    contract_kind: HostingContractKindId,
    host_element_id: ElementId,
    hosted_element_id: ElementId,
    host_snapshot: Option<BoxedEntity>,
    opening_snapshot: Option<BoxedEntity>,
    hosted_center: Option<Vec3>,
) -> HostingValidationResult {
    let mut checks = Vec::new();

    let Some(host_snapshot) = host_snapshot else {
        checks.push(hosted_opening_check(
            "host.exists",
            "Host Exists",
            HostingCheckStatus::Failed,
            format!("Host entity {} does not exist.", host_element_id.0),
            None,
            None,
            Some("host"),
        ));
        return HostingValidationResult {
            contract_kind,
            host_element_id,
            hosted_element_id,
            status: status_from_hosting_checks(&checks),
            checks,
        };
    };
    let Some(opening_snapshot) = opening_snapshot else {
        checks.push(hosted_opening_check(
            "opening.exists",
            "Opening Exists",
            HostingCheckStatus::Failed,
            "Hosted apertures require an explicit opening entity.",
            None,
            None,
            Some("opening"),
        ));
        return HostingValidationResult {
            contract_kind,
            host_element_id,
            hosted_element_id,
            status: status_from_hosting_checks(&checks),
            checks,
        };
    };

    // Validate oblique hosts in their authored frame, projecting actual
    // geometry rather than rotating an already expanded world AABB.
    let frame = host_snapshot
        .hosted_axis()
        .and_then(|axis| axis.try_normalize())
        .map(|axis| Quat::from_rotation_arc(axis, Vec3::X));
    let projected = frame.and_then(|rotation| {
        Some((
            host_snapshot.0.bounds_in_frame(rotation)?,
            opening_snapshot.0.bounds_in_frame(rotation)?,
            hosted_center.map(|center| rotation * center),
        ))
    });
    let (host_bounds, opening_bounds, hosted_center) = projected.unwrap_or_else(|| {
        (
            alignment_bounds(&host_snapshot),
            alignment_bounds(&opening_snapshot),
            hosted_center,
        )
    });
    let Some(axes) = hosted_opening_axes(host_bounds) else {
        checks.push(hosted_opening_check(
            "host.thickness_axis",
            "Host Thickness Axis",
            HostingCheckStatus::Failed,
            "Host must have a measurable thickness axis.",
            None,
            None,
            Some("host"),
        ));
        return HostingValidationResult {
            contract_kind,
            host_element_id,
            hosted_element_id,
            status: status_from_hosting_checks(&checks),
            checks,
        };
    };

    let minimum_remaining_host = host_snapshot
        .0
        .hosting_edge_margin()
        .filter(|margin| margin.is_finite() && *margin >= 0.0)
        .unwrap_or(policy.minimum_remaining_host);
    let opening_center = opening_bounds.center();
    let host_thickness = axis_extent(host_bounds, axes.normal);
    let opening_thickness = axis_extent(opening_bounds, axes.normal);

    let axis_alignment_status =
        if (opening_thickness - host_thickness).abs() <= policy.geometry_tolerance {
            HostingCheckStatus::Passed
        } else {
            HostingCheckStatus::Failed
        };
    checks.push(hosted_opening_check(
        "opening.normal_alignment",
        "Opening Normal Alignment",
        axis_alignment_status,
        if axis_alignment_status == HostingCheckStatus::Passed {
            format!(
                "Opening cuts through the host thickness axis ({}).",
                axis_name(axes.normal)
            )
        } else {
            format!(
                "Opening must span the host thickness axis ({}) without rotating out of plane.",
                axis_name(axes.normal)
            )
        },
        Some(validation_measured(opening_thickness as f64, "model_units")),
        Some(validation_measured(host_thickness as f64, "model_units")),
        Some("opening"),
    ));

    let normal_min_delta = opening_bounds.min_axis(axes.normal) - host_bounds.min_axis(axes.normal);
    let normal_max_delta = host_bounds.max_axis(axes.normal) - opening_bounds.max_axis(axes.normal);
    let thickness_status = if normal_min_delta >= -policy.geometry_tolerance
        && normal_max_delta >= -policy.geometry_tolerance
    {
        HostingCheckStatus::Passed
    } else {
        HostingCheckStatus::Failed
    };
    checks.push(hosted_opening_check(
        "opening.thickness_containment",
        "Opening Thickness Containment",
        thickness_status,
        if thickness_status == HostingCheckStatus::Passed {
            "Opening depth is contained by the host thickness.".to_string()
        } else {
            "Opening cannot extend outside the host thickness.".to_string()
        },
        Some(validation_measured(opening_thickness as f64, "model_units")),
        Some(validation_measured(host_thickness as f64, "model_units")),
        Some("opening"),
    ));

    for axis in axes.in_plane {
        let remaining_min = opening_bounds.min_axis(axis) - host_bounds.min_axis(axis);
        let remaining_max = host_bounds.max_axis(axis) - opening_bounds.max_axis(axis);
        // Only the capability-selected edge can use the flush exception.
        let bottom_is_intentionally_flush = policy.flush_minimum_axis.as_deref()
            == Some(axis_name(axis))
            && remaining_min.abs() <= policy.geometry_tolerance;
        let remaining = if bottom_is_intentionally_flush {
            remaining_max
        } else {
            remaining_min.min(remaining_max)
        };
        let status = if remaining + policy.geometry_tolerance >= minimum_remaining_host {
            HostingCheckStatus::Passed
        } else {
            HostingCheckStatus::Failed
        };
        checks.push(hosted_opening_check(
            &format!("opening.remaining_wall.{}", axis_name(axis)),
            &format!("Remaining Host {}", axis_name(axis).to_uppercase()),
            status,
            if status == HostingCheckStatus::Passed {
                if bottom_is_intentionally_flush {
                    format!(
                        "Opening is flush with the host's bottom edge along {} and leaves host material above.",
                        axis_name(axis)
                    )
                } else {
                    format!(
                        "Opening leaves host material on both sides along {}.",
                        axis_name(axis)
                    )
                }
            } else {
                format!(
                    "Opening must leave at least {:.2} model units of host on both sides along {} (or be exactly flush with the bottom edge).",
                    minimum_remaining_host,
                    axis_name(axis)
                )
            },
            Some(validation_measured(remaining as f64, "model_units")),
            Some(validation_measured(
                minimum_remaining_host as f64,
                "model_units",
            )),
            Some("host"),
        ));
    }

    if let Some(hosted_center) = hosted_center {
        let mut worst_in_plane_delta = 0.0f32;
        for axis in axes.in_plane {
            worst_in_plane_delta = worst_in_plane_delta
                .max((axis.component(hosted_center) - axis.component(opening_center)).abs());
        }
        let out_of_plane_delta =
            (axes.normal.component(hosted_center) - axes.normal.component(opening_center)).abs();
        let in_plane_status = if worst_in_plane_delta <= policy.placement_tolerance {
            HostingCheckStatus::Passed
        } else {
            HostingCheckStatus::Failed
        };
        checks.push(hosted_opening_check(
            "hosted.center_in_opening",
            "Hosted Center In Opening",
            in_plane_status,
            if in_plane_status == HostingCheckStatus::Passed {
                "Hosted occurrence is centered in the opening plane.".to_string()
            } else {
                "Hosted occurrence center must stay in the authored opening.".to_string()
            },
            Some(validation_measured(
                worst_in_plane_delta as f64,
                "model_units",
            )),
            Some(validation_measured(
                policy.placement_tolerance as f64,
                "model_units",
            )),
            Some("opening"),
        ));

        let allowed_normal_offset = host_thickness * 0.5 + policy.placement_tolerance;
        let normal_status = if out_of_plane_delta <= allowed_normal_offset {
            HostingCheckStatus::Passed
        } else {
            HostingCheckStatus::Failed
        };
        checks.push(hosted_opening_check(
            "hosted.center_on_wall_depth",
            "Hosted Center On Wall Depth",
            normal_status,
            if normal_status == HostingCheckStatus::Passed {
                "Hosted occurrence remains within the host depth.".to_string()
            } else {
                "Hosted occurrence cannot be displaced clear of the host depth.".to_string()
            },
            Some(validation_measured(
                out_of_plane_delta as f64,
                "model_units",
            )),
            Some(validation_measured(
                allowed_normal_offset as f64,
                "model_units",
            )),
            Some("opening"),
        ));
    }

    HostingValidationResult {
        contract_kind,
        host_element_id,
        hosted_element_id,
        status: status_from_hosting_checks(&checks),
        checks,
    }
}

#[cfg(feature = "model-api")]
trait EntityBoundsAxisExt {
    fn min_axis(&self, axis: SpatialAxis) -> f32;
    fn max_axis(&self, axis: SpatialAxis) -> f32;
}

#[cfg(feature = "model-api")]
impl EntityBoundsAxisExt for crate::authored_entity::EntityBounds {
    fn min_axis(&self, axis: SpatialAxis) -> f32 {
        axis.component(self.min)
    }

    fn max_axis(&self, axis: SpatialAxis) -> f32 {
        axis.component(self.max)
    }
}

#[cfg(feature = "model-api")]
fn validate_preflight_hosted_aperture(
    world: &World,
    hosted_request: &Value,
    hosted_context: &crate::plugins::modeling::occurrence::HostedOccurrenceContext,
    relation_type: Option<&str>,
) -> ApiResult<()> {
    let Some(policy) = relation_type.and_then(|relation| {
        world
            .get_resource::<crate::plugins::hosting_contracts::HostedGeometryPolicies>()?
            .for_relation(relation)
    }) else {
        return Ok(());
    };
    let Some(host_id) = hosted_context.host_element_id else {
        return Ok(());
    };
    let Some(opening_id) = hosted_context.opening_element_id else {
        return Ok(());
    };

    let hosted_center = hosted_request
        .get("offset")
        .and_then(|value| serde_json::from_value::<[f32; 3]>(value.clone()).ok())
        .map(|[x, y, z]| Vec3::new(x, y, z));
    let result = aperture_host_validation_result(
        policy,
        HostingContractKindId(policy.contract_kind.clone()),
        host_id,
        ElementId(0),
        capture_entity_snapshot(world, host_id),
        capture_entity_snapshot(world, opening_id),
        hosted_center,
    );

    if result.status == HostingValidationStatus::Blocked {
        let failed = result
            .checks
            .iter()
            .filter(|check| check.status == HostingCheckStatus::Failed)
            .map(|check| format!("{}: {}", check.label, check.message))
            .collect::<Vec<_>>()
            .join("; ");
        return Err(format!(
            "Hosted wall opening failed host sanity checks: {failed}"
        ));
    }

    Ok(())
}

/// Validate one relation's endpoints against its registered descriptor.
///
/// ADR-064 §5: this compares **concepts** when both endpoints carry them, and
/// falls back to coarse entity type names when they do not. Comparing only
/// type names is what let `bargeboard attached_to wall_cladding` reduce to
/// `occurrence attached_to occurrence` and pass unconditionally.
#[cfg(feature = "model-api")]
fn validate_relation_endpoints(
    world: &World,
    relation_type: &str,
    source: ElementId,
    target: ElementId,
) -> ApiResult<()> {
    use crate::semantics::{evaluate, PlanIntent, SemanticGraph, SemanticPlan, Verdict};
    use crate::semantics::{BindTarget, PredicateId, WorldSemanticContext};

    // Coarse descriptor check first: cheap, and it still catches type-level
    // mistakes on unclassified geometry.
    let source_snapshot = capture_entity_snapshot(world, source);
    let target_snapshot = capture_entity_snapshot(world, target);
    if let (Some(source_snapshot), Some(target_snapshot)) = (&source_snapshot, &target_snapshot) {
        validate_relation_descriptor(
            world,
            relation_type,
            source_snapshot.type_name(),
            element_class_of(world, source).as_deref(),
            target_snapshot,
            element_class_of(world, target).as_deref(),
        )?;
    }

    // Concept-level admissibility. Skipped when no graph is installed or
    // neither endpoint claims a concept — unclassified geometry makes no
    // domain claim and is not governed.
    let Some(graph) = world.get_resource::<SemanticGraph>() else {
        return Ok(());
    };
    let context = WorldSemanticContext::new(world);
    let plan = SemanticPlan::none().with(PlanIntent::Bind {
        subject: source,
        predicate: PredicateId::new(relation_type),
        target: BindTarget::Entity(target),
    });
    match evaluate(graph, &context, &plan) {
        Verdict::Refuse(refusals) => Err(refusals
            .first()
            .map(|refusal| refusal.summary())
            .unwrap_or_else(|| "Relation refused by admissibility kernel.".to_string())),
        _ => Ok(()),
    }
}

/// The semantic class a relation endpoint claims: its element class, or for
/// a semantic assembly without one, its assembly type (a `foundation_system`
/// aggregate is a foundation system to a load-path relation).
#[cfg(feature = "model-api")]
fn element_class_of(world: &World, element_id: ElementId) -> Option<String> {
    let entity = crate::plugins::commands::find_entity_by_element_id_readonly(world, element_id)?;
    world
        .get::<crate::capability_registry::ElementClassAssignment>(entity)
        .map(|assignment| assignment.element_class.0.clone())
        .or_else(|| {
            world
                .get::<crate::plugins::modeling::assembly::SemanticAssembly>(entity)
                .map(|assembly| assembly.assembly_type.clone())
        })
}

/// Validate one endpoint against a descriptor's allowed-type list.
///
/// `valid_source_types` / `valid_target_types` mix two vocabularies: coarse
/// entity type names (`wall`, `occurrence`) and semantic element classes
/// (`wall_assembly`, `foundation_system`, `roof_system`). Matching only the
/// entity type made every element-class entry unreachable, so a slab annotated
/// `foundation_system` was rejected as a `bears_on` target purely because its
/// geometry is authored as a box. That pushed authors toward deleting the
/// load-path relation instead of recording it. Accept either vocabulary.
#[cfg(feature = "model-api")]
fn endpoint_type_allowed(
    allowed: &[String],
    entity_type: &str,
    element_class: Option<&str>,
) -> bool {
    allowed.is_empty()
        || allowed
            .iter()
            .any(|candidate| candidate == entity_type || Some(candidate.as_str()) == element_class)
}

#[cfg(feature = "model-api")]
fn validate_relation_descriptor(
    world: &World,
    relation_type: &str,
    source_type: &str,
    source_class: Option<&str>,
    target_snapshot: &BoxedEntity,
    target_class: Option<&str>,
) -> ApiResult<()> {
    let descriptor = world
        .resource::<CapabilityRegistry>()
        .relation_type_descriptors()
        .iter()
        .find(|descriptor| descriptor.relation_type == relation_type)
        .ok_or_else(|| format!("Unknown relation type '{relation_type}'"))?;

    if !endpoint_type_allowed(&descriptor.valid_source_types, source_type, source_class) {
        return Err(format!(
            "Relation '{}' does not allow source type '{}'{}; allowed source entity types or element classes: {}",
            relation_type,
            source_type,
            source_class
                .map(|class| format!(" (element class '{class}')"))
                .unwrap_or_default(),
            descriptor.valid_source_types.join(", ")
        ));
    }
    if !endpoint_type_allowed(
        &descriptor.valid_target_types,
        target_snapshot.type_name(),
        target_class,
    ) {
        return Err(format!(
            "Relation '{}' does not allow target type '{}'{}; allowed target entity types or element classes: {}",
            relation_type,
            target_snapshot.type_name(),
            target_class
                .map(|class| format!(" (element class '{class}')"))
                .unwrap_or_default(),
            descriptor.valid_target_types.join(", ")
        ));
    }

    Ok(())
}

#[cfg(feature = "model-api")]
fn build_relation_snapshot(
    world: &mut World,
    source: ElementId,
    target: ElementId,
    relation_type: String,
    parameters: Value,
) -> (
    ElementId,
    crate::plugins::modeling::assembly::RelationSnapshot,
) {
    use crate::plugins::modeling::assembly::{RelationSnapshot, SemanticRelation};

    let relation_id = world.resource_mut::<ElementIdAllocator>().next_id();
    (
        relation_id,
        RelationSnapshot {
            element_id: relation_id,
            relation: SemanticRelation {
                source,
                target,
                relation_type,
                parameters,
            },
        },
    )
}

#[cfg(feature = "model-api")]
fn parse_hosting_element_id(
    hosting: &serde_json::Map<String, Value>,
    field: &str,
) -> ApiResult<Option<ElementId>> {
    let Some(value) = hosting.get(field) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }

    let parsed = value
        .as_u64()
        .or_else(|| value.as_i64().and_then(|number| u64::try_from(number).ok()))
        .or_else(|| {
            value.as_f64().and_then(|number| {
                (number.is_finite()
                    && number >= 0.0
                    && number.fract() == 0.0
                    // Largest integer that an IEEE-754 JSON number can carry
                    // without silently rounding to a different element id.
                    && number <= 9_007_199_254_740_991.0)
                    .then_some(number as u64)
            })
        })
        .or_else(|| value.as_str().and_then(|text| text.parse::<u64>().ok()))
        .ok_or_else(|| {
            format!("hosting.{field} must be a non-negative integer element id; received {value}")
        })?;
    Ok(Some(ElementId(parsed)))
}

#[cfg(feature = "model-api")]
fn prepare_hosted_occurrence_request(
    world: &World,
    object: &serde_json::Map<String, Value>,
) -> ApiResult<(Value, Option<String>, Option<ElementId>, Value)> {
    use crate::plugins::modeling::definition::{DefinitionId, OverridePolicy};
    use crate::plugins::modeling::occurrence::{HostedAnchor, HostedOccurrenceContext};

    let hosting = object
        .get("hosting")
        .and_then(Value::as_object)
        .ok_or_else(|| "Hosted instantiation requires a 'hosting' object".to_string())?;

    let host_element_id = parse_hosting_element_id(hosting, "host_element_id")?;
    let opening_element_id = parse_hosting_element_id(hosting, "opening_element_id")?;
    let policies =
        world.get_resource::<crate::plugins::hosting_contracts::HostedGeometryPolicies>();
    let relation_type = hosting
        .get("relation_type")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| host_element_id.and_then(|_| policies?.default_relation_type.clone()));
    let policy = relation_type
        .as_deref()
        .and_then(|relation| policies?.for_relation(relation));
    let thickness_parameter = policy.and_then(|policy| policy.thickness_parameter.as_deref());

    let mut anchors_by_id: HashMap<String, HostedAnchor> = HashMap::new();
    if let Some(anchor_object) = hosting.get("anchors").and_then(Value::as_object) {
        for (id, position) in anchor_object {
            anchors_by_id.insert(
                id.clone(),
                HostedAnchor {
                    id: id.clone(),
                    kind: None,
                    position: serde_json::from_value::<[f32; 3]>(position.clone()).map_err(
                        |_| format!("hosting.anchors['{id}'] must be a [x, y, z] array"),
                    )?,
                },
            );
        }
    }

    if let Some(opening_id) = opening_element_id {
        let opening_snapshot = capture_entity_snapshot(world, opening_id)
            .ok_or_else(|| format!("Opening entity {} not found", opening_id.0))?;
        anchors_by_id
            .entry("opening.center".to_string())
            .or_insert_with(|| HostedAnchor {
                id: "opening.center".to_string(),
                kind: Some("opening_center".to_string()),
                position: opening_snapshot.center().to_array(),
            });
    }

    let mut inferred_host_thickness = thickness_parameter
        .and_then(|parameter| hosting.get(parameter))
        .and_then(Value::as_f64)
        .map(|value| value as f32);

    if let Some(host_id) = host_element_id {
        let host_snapshot = capture_entity_snapshot(world, host_id)
            .ok_or_else(|| format!("Host entity {} not found", host_id.0))?;
        let opening_center = anchors_by_id
            .get("opening.center")
            .map(HostedAnchor::vec3)
            .unwrap_or_else(|| host_snapshot.center());
        if let Some((exterior, interior, thickness)) =
            infer_face_anchors(&host_snapshot, opening_center)
        {
            anchors_by_id.entry(exterior.id.clone()).or_insert(exterior);
            anchors_by_id.entry(interior.id.clone()).or_insert(interior);
            if inferred_host_thickness.is_none() {
                inferred_host_thickness = Some(thickness);
            }
        }
    }

    let local_offset = object
        .get("offset")
        .map(|value| value_vec3(value, "offset"))
        .transpose()?
        .unwrap_or(Vec3::ZERO);
    let placement_origin = anchors_by_id
        .get("opening.center")
        .map(HostedAnchor::vec3)
        .or_else(|| {
            host_element_id
                .and_then(|host_id| capture_entity_snapshot(world, host_id))
                .map(|snapshot| snapshot.center())
        })
        .ok_or_else(|| {
            "Hosted instantiation requires either hosting.anchors['opening.center'], opening_element_id, or host_element_id"
                .to_string()
        })?;

    let definition_id = object
        .get("definition_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing 'definition_id'".to_string())?;
    let definition = world
        .definitions()
        .get(&DefinitionId(definition_id.to_string()))
        .ok_or_else(|| format!("Definition '{}' not found", definition_id))?;

    let mut overrides = object
        .get("overrides")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(thickness_parameter) =
        thickness_parameter.filter(|parameter| !overrides.contains_key(*parameter))
    {
        if let Some(parameter) = definition.interface.parameters.get(thickness_parameter) {
            if parameter.override_policy != OverridePolicy::Locked {
                if let Some(thickness) = inferred_host_thickness {
                    overrides.insert(
                        thickness_parameter.to_string(),
                        Value::from(thickness as f64),
                    );
                }
            }
        }
    }

    let mut request_object = object.clone();
    if let Some(host_id) = host_element_id {
        if let Some(host_snapshot) = capture_entity_snapshot(world, host_id) {
            if let Some(rotation) = infer_host_rotation(&host_snapshot) {
                request_object
                    .entry("rotation".to_string())
                    .or_insert_with(|| quat_value(rotation));
            }
        }
    }
    request_object.insert(
        "offset".to_string(),
        vec3_value(placement_origin + local_offset),
    );
    if !overrides.is_empty() {
        request_object.insert("overrides".to_string(), Value::Object(overrides));
    }

    let hosted_context = HostedOccurrenceContext {
        host_element_id,
        opening_element_id,
        binding: None,
        anchors: anchors_by_id.into_values().collect(),
    };
    request_object.insert(
        "hosting".to_string(),
        serde_json::to_value(&hosted_context).map_err(|error| error.to_string())?,
    );

    let mut relation_parameters = hosting
        .get("relation_parameters")
        .cloned()
        .unwrap_or_else(|| Value::Object(Default::default()));
    if let (Some(host_id), Some(relation_type)) = (host_element_id, relation_type.as_ref()) {
        if relation_parameters.is_null() {
            relation_parameters = Value::Object(Default::default());
        }
        let object = relation_parameters.as_object_mut().ok_or_else(|| {
            "hosting.relation_parameters must be an object when provided".to_string()
        })?;
        if let Some(opening_id) = opening_element_id {
            object
                .entry("opening_element_id".to_string())
                .or_insert(Value::from(opening_id.0));
        }
        if let Some(host_snapshot) = capture_entity_snapshot(world, host_id) {
            if let Some(opening_center) = hosted_context.anchor_position("opening.center") {
                if let Some(position_along_wall) =
                    infer_position_along_host(&host_snapshot, opening_center)
                {
                    if let Some(parameter) =
                        policy.and_then(|policy| policy.position_parameter.as_ref())
                    {
                        object
                            .entry(parameter.clone())
                            .or_insert(Value::from(position_along_wall));
                    }
                }
            }
            validate_relation_descriptor(
                world,
                relation_type,
                "occurrence",
                None,
                &host_snapshot,
                host_element_id
                    .and_then(|id| element_class_of(world, id))
                    .as_deref(),
            )?;
        }
    }

    Ok((
        Value::Object(request_object),
        relation_type,
        host_element_id,
        relation_parameters,
    ))
}

#[cfg(feature = "model-api")]
pub fn handle_instantiate_hosted_definition(
    world: &mut World,
    request: Value,
) -> ApiResult<InstantiateDefinitionResult> {
    use crate::plugins::commands::enqueue_apply_void_placement;
    use crate::plugins::modeling::definition::DefinitionId;
    use crate::plugins::modeling::occurrence::HostedOccurrenceContext;
    use crate::plugins::modeling::void_declaration::plan_void_placement;

    let object = request
        .as_object()
        .ok_or_else(|| "definition.instantiate_hosted expects a JSON object".to_string())?;
    let (definition_id, imported_definition_ids) =
        ensure_definition_available_for_request(world, object)?;
    let mut resolved = object.clone();
    resolved.insert("definition_id".into(), json!(definition_id));
    let (hosted_request, relation_type, host_element_id, relation_parameters) =
        prepare_hosted_occurrence_request(world, &resolved)?;

    let hosted_context: HostedOccurrenceContext = hosted_request
        .get("hosting")
        .cloned()
        .ok_or_else(|| "Hosted request missing resolved hosting context".to_string())
        .and_then(|value| {
            serde_json::from_value(value)
                .map_err(|error| format!("Invalid hosting context: {error}"))
        })?;
    if let Some(relation_type) = relation_type.as_deref() {
        let validators = world
            .resource::<CapabilityRegistry>()
            .hosted_instantiation_validators(relation_type)
            .cloned()
            .collect::<Vec<_>>();
        let validation_request = HostedInstantiationValidationRequest {
            relation_type: relation_type.to_string(),
            definition_id: DefinitionId(definition_id.clone()),
            host_element_id: hosted_context.host_element_id,
            opening_element_id: hosted_context.opening_element_id,
        };
        for descriptor in validators {
            (descriptor.validator)(validation_request.clone(), world).map_err(|error| {
                format!(
                    "Hosted instantiation rejected by '{}': {error}",
                    descriptor.id.0
                )
            })?;
        }
    }
    validate_preflight_hosted_aperture(
        world,
        &hosted_request,
        &hosted_context,
        relation_type.as_deref(),
    )?;
    let (element_id, occurrence_snapshot) =
        build_occurrence_snapshot_for_place(world, hosted_request)?;

    let relation_snapshots =
        if let (Some(relation_type), Some(host_element_id)) = (relation_type, host_element_id) {
            vec![build_relation_snapshot(
                world,
                ElementId(element_id),
                host_element_id,
                relation_type,
                relation_parameters,
            )]
        } else {
            Vec::new()
        };
    let relation_ids: Vec<u64> = relation_snapshots
        .iter()
        .map(|(relation_id, _)| relation_id.0)
        .collect();
    let relation_entities: Vec<BoxedEntity> = relation_snapshots
        .into_iter()
        .map(|(_, relation_snapshot)| relation_snapshot.into())
        .collect();
    let void_outcome = match (
        hosted_context.host_element_id,
        hosted_context.opening_element_id,
    ) {
        (Some(host), Some(opening)) => {
            let definition_key = DefinitionId(definition_id.clone());
            let definition = world.definitions().effective_definition(&definition_key)?;
            if definition.interface.void_declaration.is_some() {
                Some(
                    plan_void_placement(
                        definition.interface.void_declaration.as_ref(),
                        &definition_key,
                        host,
                        ElementId(element_id),
                        opening,
                    )
                    .map_err(|error| error.to_string())?,
                )
            } else {
                None
            }
        }
        _ => None,
    };

    // Admission, atomicity and undo are shared with the interactive path: a
    // governed Draft admits this placement through its policy, and a refusal
    // leaves the model and History untouched instead of reporting ids for
    // elements that were never created.
    let creations: Vec<BoxedEntity> = std::iter::once(occurrence_snapshot)
        .chain(relation_entities)
        .collect();
    crate::plugins::hosting_contracts::commit_hosted_placement(
        world,
        "Instantiate hosted definition",
        hosted_context.host_element_id,
        hosted_context.opening_element_id,
        creations,
        |world| {
            if let Some(outcome) = void_outcome {
                enqueue_apply_void_placement(world, outcome);
            }
        },
    )?;

    Ok(InstantiateDefinitionResult {
        element_id,
        definition_id,
        imported_definition_ids,
        relation_ids,
    })
}

#[cfg(feature = "model-api")]
pub fn handle_place_occurrence(world: &mut World, request: Value) -> ApiResult<u64> {
    use crate::plugins::modeling::occurrence::HostedOccurrenceContext;

    let hosting = request
        .get("hosting")
        .and_then(|value| serde_json::from_value::<HostedOccurrenceContext>(value.clone()).ok());
    let (result_id, snapshot) = build_occurrence_snapshot_for_place(world, request)?;
    crate::plugins::hosting_contracts::commit_hosted_placement(
        world,
        "Place occurrence",
        hosting.as_ref().and_then(|context| context.host_element_id),
        hosting
            .as_ref()
            .and_then(|context| context.opening_element_id),
        vec![snapshot],
        |_| {},
    )?;
    Ok(result_id)
}

#[cfg(feature = "model-api")]
fn build_occurrence_snapshot_for_place(
    world: &mut World,
    request: Value,
) -> ApiResult<(u64, BoxedEntity)> {
    use crate::plugins::identity::ElementIdAllocator;
    use crate::plugins::modeling::definition::DefinitionId;
    use crate::plugins::modeling::occurrence::{
        HostedOccurrenceContext, OccurrenceIdentity, OccurrenceSnapshot,
    };

    let obj = request
        .as_object()
        .ok_or_else(|| "occurrence.place expects a JSON object".to_string())?;

    let def_id_str = obj
        .get("definition_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Missing 'definition_id'".to_string())?;
    let def_id = DefinitionId(def_id_str.to_string());

    let def_version = world
        .definitions()
        .get(&def_id)
        .ok_or_else(|| format!("Definition '{def_id_str}' not found"))?
        .definition_version;

    let mut identity = OccurrenceIdentity::new(def_id, def_version);

    if let Some(overrides_val) = obj.get("overrides") {
        if let Some(map) = overrides_val.as_object() {
            for (k, v) in map {
                identity.overrides.set(k.clone(), v.clone());
            }
        }
    }
    if obj.contains_key("domain_data") {
        identity.domain_data = obj.get("domain_data").cloned().unwrap_or(Value::Null);
    }
    if let Some(hosting) = obj.get("hosting") {
        identity.hosting = Some(
            serde_json::from_value::<HostedOccurrenceContext>(hosting.clone())
                .map_err(|error| format!("Invalid hosting context: {error}"))?,
        );
    }
    {
        let registry = world.definitions();
        registry.validate_overrides(&identity.definition_id, &identity.overrides)?;
        crate::plugins::modeling::occurrence::validate_occurrence_geometry(&registry, &identity)?;
    }

    let label = obj
        .get("label")
        .and_then(|v| v.as_str())
        .unwrap_or("Occurrence")
        .to_string();

    let offset = obj
        .get("offset")
        .and_then(|v| serde_json::from_value::<[f32; 3]>(v.clone()).ok())
        .map(|[x, y, z]| bevy::prelude::Vec3::new(x, y, z))
        .unwrap_or(bevy::prelude::Vec3::ZERO);
    let rotation = obj
        .get("rotation")
        .and_then(|v| serde_json::from_value::<[f32; 4]>(v.clone()).ok())
        .map(|[x, y, z, w]| Quat::from_xyzw(x, y, z, w))
        .unwrap_or(Quat::IDENTITY);

    let element_id = world.resource_mut::<ElementIdAllocator>().next_id();
    let mut snapshot = OccurrenceSnapshot::new(element_id, identity, label);
    snapshot.offset = offset;
    snapshot.rotation = rotation;

    let result_id = element_id.0;
    Ok((result_id, snapshot.into()))
}

#[cfg(feature = "model-api")]
pub fn handle_update_occurrence_overrides(
    world: &mut World,
    element_id: u64,
    overrides: Value,
) -> ApiResult<Value> {
    use crate::plugins::{authored_edit_plan::AuthoredEditPlanRegistry, history::History};
    crate::plugins::authored_edit_plan::requests::ensure_authored_base(world)?;
    let draft = prepare_occurrence_override_request(world, element_id, overrides)?;
    let result = draft.after[0].to_json();
    let plan = draft
        .capture(world, None, world.resource::<History>().revision_token())
        .map_err(|error| error.to_string())?;
    let plan = world
        .resource_mut::<AuthoredEditPlanRegistry>()
        .publish(plan)
        .map_err(|error| error.to_string())?;
    apply_captured_plan_and_flush(world, &plan)?;
    Ok(result)
}

#[cfg(feature = "model-api")]
pub fn prepare_occurrence_override_request(
    world: &World,
    element_id: u64,
    overrides: Value,
) -> Result<crate::plugins::authored_edit_plan::modifiers::EditPlanDraft, String> {
    use crate::plugins::{
        authored_edit_plan::{modifiers::EditPlanDraft, PlanContext},
        modeling::occurrence::{validate_occurrence_geometry, OccurrenceSnapshot},
    };
    let eid = ElementId(element_id);
    ensure_user_editable_entity(world, eid, "edited")?;
    let map = overrides
        .as_object()
        .ok_or("Occurrence overrides must be an object")?;
    if map.is_empty() || map.len() > 128 {
        return Err("Supply between 1 and 128 occurrence overrides".into());
    }
    let before = capture_entity_snapshot(world, eid)
        .ok_or_else(|| format!("Entity {element_id} not found"))?;
    let mut next = before
        .0
        .as_any()
        .downcast_ref::<OccurrenceSnapshot>()
        .ok_or_else(|| format!("Entity {element_id} is not an occurrence"))?
        .clone();
    let original_identity = next.identity.clone();
    for (name, value) in map {
        next.identity.overrides.set(name.clone(), value.clone());
    }
    let registry = world.definitions();
    registry.validate_overrides(&next.identity.definition_id, &next.identity.overrides)?;
    validate_occurrence_geometry(&registry, &next.identity)?;
    crate::plugins::modeling::occurrence::validate_geometry_control_changes(
        &registry,
        &original_identity,
        &next.identity,
    )?;
    let after: BoxedEntity = next.into();
    let mut before_snapshots = vec![before];
    let mut after_snapshots = vec![after.clone()];
    append_host_opening_sync_snapshots(
        world,
        eid,
        &after,
        &mut before_snapshots,
        &mut after_snapshots,
    )?;
    let mut draft = EditPlanDraft {
        source_artifacts: Vec::new(),
        context: PlanContext {
            planner_id: "core.occurrence_parameters".into(),
            planner_version: 1,
            request_kind: "core.occurrence_parameters".into(),
            mutation_scope: "occurrence controls and dependent openings".into(),
            intent: "Edit occurrence parameters".into(),
            ..Default::default()
        },
        before: before_snapshots,
        after: after_snapshots,
        semantic_intents: crate::semantics::SemanticPlan::none(),
    };
    crate::plugins::authored_edit_plan::modifiers::apply_edit_modifiers(
        world,
        &crate::plugins::authored_edit_plan::modifiers::EditModifierRequest::new(
            "core.occurrence_parameters",
            &eid,
        ),
        &mut draft,
        &[],
    );
    if !draft.context.refusals.is_empty() {
        return Err(draft.context.refusals.join("; "));
    }
    Ok(draft)
}

#[cfg(feature = "model-api")]
pub fn handle_set_occurrence_material_override(
    world: &mut World,
    request: SetOccurrenceMaterialOverrideRequest,
) -> ApiResult<Value> {
    crate::plugins::materials::validate_material_assignment(world, &request.assignment)?;
    handle_occurrence_material_override(world, request.element_id, Some(request.assignment))
}

#[cfg(feature = "model-api")]
pub fn handle_clear_occurrence_material_override(
    world: &mut World,
    request: ClearOccurrenceMaterialOverrideRequest,
) -> ApiResult<Value> {
    handle_occurrence_material_override(world, request.element_id, None)
}

#[cfg(feature = "model-api")]
fn handle_occurrence_material_override(
    world: &mut World,
    element_id: u64,
    assignment: Option<MaterialAssignment>,
) -> ApiResult<Value> {
    use crate::plugins::commands::enqueue_apply_entity_changes;

    let eid = ElementId(element_id);
    let before = capture_entity_snapshot(world, eid)
        .ok_or_else(|| format!("Entity {element_id} not found"))?;

    let mut after = occurrence_snapshot(&before)
        .ok_or_else(|| format!("Entity {element_id} is not an occurrence"))?
        .clone();
    after.identity.material_override = assignment;
    let after_json = after.to_json();

    enqueue_apply_entity_changes(
        world,
        ApplyEntityChangesCommand {
            label: "Update occurrence material override",
            before: vec![before],
            after: vec![BoxedEntity(Box::new(after))],
        },
    );

    flush_model_api_write_pipeline(world);
    Ok(after_json)
}

#[cfg(feature = "model-api")]
fn occurrence_snapshot(
    snapshot: &BoxedEntity,
) -> Option<&crate::plugins::modeling::occurrence::OccurrenceSnapshot> {
    snapshot
        .0
        .as_any()
        .downcast_ref::<crate::plugins::modeling::occurrence::OccurrenceSnapshot>()
}

#[cfg(feature = "model-api")]
fn relation_dimension_axes(
    host_snapshot: Option<&BoxedEntity>,
    opening_snapshot: &BoxedEntity,
) -> Option<(SpatialAxis, SpatialAxis, SpatialAxis)> {
    let host_bounds = host_snapshot
        .and_then(BoxedEntity::bounds)
        .unwrap_or_else(|| alignment_bounds(opening_snapshot));
    let axes = hosted_opening_axes(host_bounds)?;
    let height_axis = if axes.in_plane.contains(&SpatialAxis::Y) {
        SpatialAxis::Y
    } else {
        axes.in_plane[1]
    };
    let width_axis = axes
        .in_plane
        .into_iter()
        .find(|axis| *axis != height_axis)
        .unwrap_or(axes.in_plane[0]);
    Some((width_axis, height_axis, axes.normal))
}

#[cfg(feature = "model-api")]
fn set_axis_value(values: &mut [f32; 3], axis: SpatialAxis, value: f32) {
    match axis {
        SpatialAxis::X => values[0] = value,
        SpatialAxis::Y => values[1] = value,
        SpatialAxis::Z => values[2] = value,
    }
}

#[cfg(feature = "model-api")]
fn ensure_json_object(value: &mut Value) {
    if !value.is_object() {
        *value = Value::Object(Default::default());
    }
}

#[cfg(feature = "model-api")]
fn opening_size_from_occurrence(
    world: &World,
    identity: &crate::plugins::modeling::occurrence::OccurrenceIdentity,
) -> ApiResult<Option<(f32, f32)>> {
    use crate::plugins::modeling::void_declaration::VoidShape;

    let registry = world.definitions();
    let definition = registry.effective_definition(&identity.definition_id)?;
    let Some(void_declaration) = definition.interface.void_declaration.as_ref() else {
        return Ok(None);
    };
    let VoidShape::Rectangular {
        width_param,
        height_param,
    } = &void_declaration.shape
    else {
        return Ok(None);
    };
    let resolved = registry.resolve_params_checked(&identity.definition_id, &identity.overrides)?;
    let width = resolved
        .get(width_param)
        .and_then(|param| param.value.as_f64())
        .ok_or_else(|| {
            format!(
                "Void width parameter '{}' must resolve to a number",
                width_param
            )
        })? as f32;
    let height = resolved
        .get(height_param)
        .and_then(|param| param.value.as_f64())
        .ok_or_else(|| {
            format!(
                "Void height parameter '{}' must resolve to a number",
                height_param
            )
        })? as f32;
    if width <= 0.0 || height <= 0.0 {
        return Err("Hosted occurrence void dimensions must be greater than zero".to_string());
    }
    Ok(Some((width, height)))
}

#[cfg(feature = "model-api")]
fn append_host_opening_sync_snapshots(
    world: &World,
    occurrence_id: ElementId,
    occurrence_after: &BoxedEntity,
    before_snapshots: &mut Vec<BoxedEntity>,
    after_snapshots: &mut Vec<BoxedEntity>,
) -> ApiResult<()> {
    use crate::plugins::modeling::assembly::{RelationSnapshot, SemanticRelation};

    let Some(snapshot) = occurrence_snapshot(occurrence_after) else {
        return Ok(());
    };
    let Some(hosting) = snapshot.identity.hosting.as_ref() else {
        return Ok(());
    };
    let Some((opening_width, opening_height)) =
        opening_size_from_occurrence(world, &snapshot.identity)?
    else {
        return Ok(());
    };

    if let Some(opening_id) = hosting.opening_element_id {
        if let Some(opening_before) = capture_entity_snapshot(world, opening_id) {
            if opening_before.type_name() == "box" {
                let host_before = hosting
                    .host_element_id
                    .and_then(|id| capture_entity_snapshot(world, id));
                if let Some((width_axis, height_axis, _normal_axis)) =
                    relation_dimension_axes(host_before.as_ref(), &opening_before)
                {
                    let json = opening_before.to_json();
                    if let Some(raw_half_extents) = json.get("half_extents") {
                        let mut half_extents: [f32; 3] =
                            serde_json::from_value(raw_half_extents.clone()).map_err(|_| {
                                "Opening proxy half_extents must be a [x, y, z] array".to_string()
                            })?;
                        set_axis_value(&mut half_extents, width_axis, opening_width * 0.5);
                        set_axis_value(&mut half_extents, height_axis, opening_height * 0.5);
                        let opening_after = opening_before
                            .set_property_json("half_extents", &json!(half_extents))?;
                        before_snapshots.push(opening_before);
                        after_snapshots.push(opening_after);
                    }
                }
            }
        }
    }

    let Some(mut query) = world.try_query::<(&ElementId, &SemanticRelation)>() else {
        return Ok(());
    };
    for (relation_id, relation) in query.iter(world) {
        if relation.source != occurrence_id || relation.relation_type != "hosted_on" {
            continue;
        }
        let mut parameters = relation.parameters.clone();
        ensure_json_object(&mut parameters);
        if let Some(object) = parameters.as_object_mut() {
            object.insert("window_width_m".to_string(), json!(opening_width));
            object.insert("opening_width_m".to_string(), json!(opening_width));
            object.insert("window_height_m".to_string(), json!(opening_height));
            object.insert("opening_height_m".to_string(), json!(opening_height));
        }
        if parameters == relation.parameters {
            continue;
        }
        before_snapshots.push(
            RelationSnapshot {
                element_id: *relation_id,
                relation: relation.clone(),
            }
            .into(),
        );
        after_snapshots.push(
            RelationSnapshot {
                element_id: *relation_id,
                relation: SemanticRelation {
                    parameters,
                    ..relation.clone()
                },
            }
            .into(),
        );
    }
    Ok(())
}

#[cfg(feature = "model-api")]
fn copy_effective_definition_tree(
    registry: &dyn crate::plugins::modeling::definition::DefinitionLookup,
    source_id: &crate::plugins::modeling::definition::DefinitionId,
    root_name: Option<&str>,
    copy_dependencies: bool,
    copied: &mut HashMap<
        crate::plugins::modeling::definition::DefinitionId,
        crate::plugins::modeling::definition::DefinitionId,
    >,
    definitions: &mut Vec<crate::plugins::modeling::definition::Definition>,
) -> ApiResult<crate::plugins::modeling::definition::DefinitionId> {
    use crate::plugins::modeling::definition::DefinitionId;

    if let Some(existing) = copied.get(source_id) {
        return Ok(existing.clone());
    }

    let source = registry.effective_definition(source_id)?;
    let new_id = DefinitionId::new();
    copied.insert(source_id.clone(), new_id.clone());

    let mut copy = source.clone();
    copy.id = new_id.clone();
    copy.base_definition_id = None;
    copy.definition_version = 1;
    copy.name = root_name
        .map(str::to_string)
        .unwrap_or_else(|| format!("{} Copy", source.name));

    if copy_dependencies {
        if let Some(compound) = copy.body.compound.as_mut() {
            for slot in &mut compound.child_slots {
                let child_new_id = copy_effective_definition_tree(
                    registry,
                    &slot.definition_id,
                    None,
                    true,
                    copied,
                    definitions,
                )?;
                slot.definition_id = child_new_id;
            }
        }
    }

    definitions.push(copy);
    Ok(new_id)
}

#[cfg(feature = "model-api")]
pub fn handle_make_occurrence_unique(
    world: &mut World,
    request: OccurrenceMakeUniqueRequest,
) -> ApiResult<MakeOccurrenceUniqueResult> {
    use crate::plugins::commands::{enqueue_apply_entity_changes, enqueue_create_definition};
    use crate::plugins::history::PendingCommandQueue;

    let occurrence_id = ElementId(request.element_id);
    let before = capture_entity_snapshot(world, occurrence_id)
        .ok_or_else(|| format!("Entity {} not found", request.element_id))?;
    let occurrence = occurrence_snapshot(&before)
        .ok_or_else(|| format!("Entity {} is not an occurrence", request.element_id))?;
    let previous_definition_id = occurrence.identity.definition_id.clone();

    let mut copied = HashMap::new();
    let mut copied_definitions = Vec::new();
    let new_definition_id = {
        let registry = world.definitions();
        copy_effective_definition_tree(
            &registry,
            &previous_definition_id,
            request.name.as_deref(),
            request.copy_dependencies,
            &mut copied,
            &mut copied_definitions,
        )?
    };

    let mut preview = world.definitions().snapshot();
    for definition in &copied_definitions {
        preview.validate_definition(definition)?;
        preview.insert(definition.clone());
    }

    let new_definition = copied_definitions
        .iter()
        .find(|definition| definition.id == new_definition_id)
        .ok_or_else(|| "Copied root definition was not generated".to_string())?;

    let mut after_occurrence = occurrence.clone();
    after_occurrence.identity.definition_id = new_definition_id.clone();
    after_occurrence.identity.definition_version = new_definition.definition_version;
    preview.validate_overrides(
        &after_occurrence.identity.definition_id,
        &after_occurrence.identity.overrides,
    )?;

    let copied_definition_ids = copied_definitions
        .iter()
        .map(|definition| definition.id.to_string())
        .collect::<Vec<_>>();

    world
        .resource_mut::<PendingCommandQueue>()
        .begin_group("Make occurrence unique");
    for definition in copied_definitions {
        enqueue_create_definition(world, definition);
    }
    enqueue_apply_entity_changes(
        world,
        ApplyEntityChangesCommand {
            label: "Make occurrence unique",
            before: vec![before],
            after: vec![BoxedEntity(Box::new(after_occurrence))],
        },
    );
    world.resource_mut::<PendingCommandQueue>().end_group();
    flush_model_api_write_pipeline(world);

    Ok(MakeOccurrenceUniqueResult {
        element_id: request.element_id,
        previous_definition_id: previous_definition_id.to_string(),
        new_definition_id: new_definition_id.to_string(),
        copied_definition_ids,
    })
}

#[cfg(feature = "model-api")]
pub fn handle_occurrence_validate_host_fit(
    world: &World,
    request: ValidateHostFitRequest,
) -> ApiResult<HostingValidationResult> {
    let contract_kind = HostingContractKindId(request.contract_kind);
    let registry = world
        .get_resource::<CapabilityRegistry>()
        .ok_or_else(|| "CapabilityRegistry is not available".to_string())?;
    let validation_request = HostingValidationRequest {
        contract_kind: contract_kind.clone(),
        host_element_id: ElementId(request.host_element_id),
        hosted_element_id: ElementId(request.hosted_element_id),
        contract_parameters: request.contract_parameters,
    };
    if let Some(descriptor) = registry.hosting_contract_descriptor(&contract_kind) {
        return Ok((descriptor.validator)(validation_request, world));
    }

    // A relation type such as `hosted_on` is the name hosted placements are
    // recorded under, so agents naturally validate with it; it resolves to the
    // contract that governs that relation.
    if let Some(policy) = world
        .get_resource::<crate::plugins::hosting_contracts::HostedGeometryPolicies>()
        .and_then(|policies| policies.for_contract_or_relation(&contract_kind.0))
    {
        let validation_request = HostingValidationRequest {
            contract_kind: HostingContractKindId(policy.contract_kind.clone()),
            ..validation_request
        };
        let opening_id = opening_id_from_contract_parameters(
            &validation_request.contract_parameters,
        )
        .or_else(|| opening_id_from_occurrence(world, validation_request.hosted_element_id));
        return Ok(aperture_host_validation_result(
            policy,
            validation_request.contract_kind,
            validation_request.host_element_id,
            validation_request.hosted_element_id,
            capture_entity_snapshot(world, validation_request.host_element_id),
            opening_id.and_then(|id| capture_entity_snapshot(world, id)),
            hosted_occurrence_placement_center(world, validation_request.hosted_element_id)
                .or_else(|| {
                    capture_entity_snapshot(world, validation_request.hosted_element_id)
                        .map(|snapshot| snapshot.center())
                }),
        ));
    }

    Err(format!(
        "Hosting contract '{}' is not registered. Registered contract kinds: [{}]",
        contract_kind.0,
        registered_hosting_contract_kinds(world).join(", ")
    ))
}

/// Every hosting contract kind a validation request can name, sorted.
#[cfg(feature = "model-api")]
fn registered_hosting_contract_kinds(world: &World) -> Vec<String> {
    let mut kinds: Vec<String> = world
        .get_resource::<CapabilityRegistry>()
        .map(|registry| {
            registry
                .hosting_contract_descriptors()
                .into_iter()
                .map(|info| info.kind.0)
                .collect()
        })
        .unwrap_or_default();
    if let Some(policies) =
        world.get_resource::<crate::plugins::hosting_contracts::HostedGeometryPolicies>()
    {
        kinds.extend(policies.contract_kinds().map(str::to_string));
    }
    kinds.sort();
    kinds.dedup();
    kinds
}

#[cfg(feature = "model-api")]
pub fn handle_definition_validate_host_contract(
    world: &World,
    request: ValidateDefinitionHostContractRequest,
) -> ApiResult<HostingValidationResult> {
    let definition_id = crate::plugins::modeling::definition::DefinitionId(request.definition_id);
    let definitions = world
        .try_definitions()
        .ok_or_else(|| "DefinitionSnapshot is not available".to_string())?;
    definitions
        .get(&definition_id)
        .ok_or_else(|| format!("Definition '{}' not found", definition_id.0))?;

    handle_occurrence_validate_host_fit(
        world,
        ValidateHostFitRequest {
            contract_kind: request.contract_kind,
            host_element_id: request.host_element_id,
            hosted_element_id: request.hosted_element_id,
            contract_parameters: request.contract_parameters,
        },
    )
}

#[cfg(feature = "model-api")]
pub fn handle_resolve_occurrence(world: &World, element_id: u64) -> ApiResult<Value> {
    use crate::plugins::modeling::occurrence::OccurrenceIdentity;

    let eid = ElementId(element_id);
    let mut q = world.try_query::<EntityRef>().unwrap();
    let entity_ref = q
        .iter(world)
        .find(|e| e.get::<ElementId>().copied() == Some(eid))
        .ok_or_else(|| format!("Entity {element_id} not found"))?;

    let identity = entity_ref
        .get::<OccurrenceIdentity>()
        .ok_or_else(|| format!("Entity {element_id} is not an occurrence"))?
        .clone();
    drop(q);

    let registry = world.definitions();
    let resolved = registry.resolve_params_checked(&identity.definition_id, &identity.overrides)?;

    Ok(serde_json::to_value(resolved).unwrap_or(serde_json::Value::Null))
}

#[cfg(feature = "model-api")]
pub fn handle_explain_occurrence(
    world: &World,
    element_id: u64,
) -> ApiResult<OccurrenceExplainResult> {
    use crate::plugins::modeling::{
        occurrence::{GeneratedOccurrencePart, OccurrenceIdentity, OccurrencePlacement},
        profile::ProfileExtrusion,
    };

    let eid = ElementId(element_id);
    let mut q = world.try_query::<EntityRef>().unwrap();
    let entity_ref = q
        .iter(world)
        .find(|e| e.get::<ElementId>().copied() == Some(eid))
        .ok_or_else(|| format!("Entity {element_id} not found"))?;

    let identity = entity_ref
        .get::<OccurrenceIdentity>()
        .ok_or_else(|| format!("Entity {element_id} is not an occurrence"))?
        .clone();
    let transform = entity_ref
        .get::<OccurrencePlacement>()
        .map(|p| p.0)
        .or_else(|| entity_ref.get::<Transform>().copied())
        .unwrap_or_default();
    drop(q);

    let registry = world.definitions();
    let definition = registry
        .get(&identity.definition_id)
        .ok_or_else(|| format!("Definition '{}' not found", identity.definition_id))?;
    let resolved = registry.resolve_params_checked(&identity.definition_id, &identity.overrides)?;
    let anchors = definition
        .body
        .compound
        .as_ref()
        .map(|compound| {
            compound
                .anchors
                .iter()
                .map(|anchor| serde_json::to_value(anchor).unwrap_or(Value::Null))
                .collect()
        })
        .unwrap_or_default();

    let label = get_entity_snapshot(world, eid)
        .and_then(|value| {
            value
                .get("label")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| "Occurrence".to_string());

    let mut generated_query = world
        .try_query::<(
            &GeneratedOccurrencePart,
            Option<&ProfileExtrusion>,
            &Transform,
        )>()
        .ok_or_else(|| "Failed to create generated part query".to_string())?;
    let generated_parts = generated_query
        .iter(world)
        .filter(|(generated, _, _)| generated.owner == eid)
        .map(|(generated, extrusion, local)| {
            let world_pose = GlobalTransform::from(transform).mul_transform(*local);
            let profile = extrusion.map(|e| e.profile.bounds_2d());
            GeneratedOccurrencePartEntry {
                slot_path: generated.slot_path.clone(),
                definition_id: generated.definition_id.to_string(),
                center: world_pose.translation().to_array(),
                profile_min: profile.map(|(min, _)| min.to_array()),
                profile_max: profile.map(|(_, max)| max.to_array()),
                height: extrusion.map(|e| e.height),
                local_to_world: world_pose.to_matrix().to_cols_array_2d(),
            }
        })
        .collect();

    Ok(OccurrenceExplainResult {
        element_id,
        label,
        definition_id: identity.definition_id.to_string(),
        definition_version: identity.definition_version,
        domain_data: identity.domain_data.clone(),
        hosting: serde_json::to_value(&identity.hosting).unwrap_or(Value::Null),
        transform: serde_json::json!({
            "translation": [transform.translation.x, transform.translation.y, transform.translation.z],
            "rotation": [transform.rotation.x, transform.rotation.y, transform.rotation.z, transform.rotation.w],
            "scale": [transform.scale.x, transform.scale.y, transform.scale.z],
        }),
        resolved_parameters: serde_json::to_value(resolved).unwrap_or(Value::Null),
        anchors,
        generated_parts,
        evaluation_error: crate::plugins::modeling::occurrence::validate_occurrence_geometry(
            &registry, &identity,
        )
        .err(),
    })
}

// ---------------------------------------------------------------------------
// Array handlers
// ---------------------------------------------------------------------------

#[cfg(feature = "model-api")]
fn handle_array_create_linear(
    world: &mut World,
    source_id: u64,
    count: u32,
    spacing: [f32; 3],
) -> ApiResult<u64> {
    use crate::plugins::modeling::array::{LinearArrayNode, LinearArraySnapshot};

    ensure_entity_exists(world, ElementId(source_id))?;

    let array_id = world
        .resource::<crate::plugins::identity::ElementIdAllocator>()
        .next_id();

    let snapshot = LinearArraySnapshot {
        element_id: array_id,
        node: LinearArrayNode {
            source: ElementId(source_id),
            count: count.max(2),
            spacing: bevy::math::Vec3::from(spacing),
        },
    };

    send_event(
        world,
        crate::plugins::commands::CreateEntityCommand {
            snapshot: snapshot.into(),
        },
    );
    flush_model_api_write_pipeline(world);

    get_entity_snapshot(world, array_id)
        .map(|_| array_id.0)
        .ok_or_else(|| "Failed to create linear array entity".to_string())
}

#[cfg(feature = "model-api")]
fn handle_array_create_polar(
    world: &mut World,
    source_id: u64,
    count: u32,
    axis: [f32; 3],
    total_angle_degrees: f32,
    center: [f32; 3],
) -> ApiResult<u64> {
    use crate::plugins::modeling::array::{PolarArrayNode, PolarArraySnapshot};

    ensure_entity_exists(world, ElementId(source_id))?;

    let array_id = world
        .resource::<crate::plugins::identity::ElementIdAllocator>()
        .next_id();

    let snapshot = PolarArraySnapshot {
        element_id: array_id,
        node: PolarArrayNode {
            source: ElementId(source_id),
            count: count.max(2),
            axis: bevy::math::Vec3::from(axis),
            total_angle_degrees,
            center: bevy::math::Vec3::from(center),
        },
    };

    send_event(
        world,
        crate::plugins::commands::CreateEntityCommand {
            snapshot: snapshot.into(),
        },
    );
    flush_model_api_write_pipeline(world);

    get_entity_snapshot(world, array_id)
        .map(|_| array_id.0)
        .ok_or_else(|| "Failed to create polar array entity".to_string())
}

#[cfg(feature = "model-api")]
fn handle_array_update(
    world: &mut World,
    element_id: u64,
    count: Option<u32>,
    spacing: Option<[f32; 3]>,
    axis: Option<[f32; 3]>,
    total_angle_degrees: Option<f32>,
    center: Option<[f32; 3]>,
) -> ApiResult<Value> {
    use crate::authored_entity::AuthoredEntity;
    use crate::plugins::commands::ApplyEntityChangesCommand;
    use crate::plugins::modeling::array::{LinearArraySnapshot, PolarArraySnapshot};

    let eid = ElementId(element_id);
    let before = capture_snapshot_by_id(world, eid)?;

    // Attempt linear array first, then polar.
    if let Some(linear_snap) = before.0.as_any().downcast_ref::<LinearArraySnapshot>() {
        let mut updated = linear_snap.clone();
        if let Some(c) = count {
            updated.node.count = c.max(2);
        }
        if let Some(s) = spacing {
            updated.node.spacing = bevy::math::Vec3::from(s);
        }
        let after_json = updated.to_json();
        let after: crate::authored_entity::BoxedEntity = updated.into();
        send_event(
            world,
            ApplyEntityChangesCommand {
                label: "Update linear array",
                before: vec![before],
                after: vec![after],
            },
        );
        flush_model_api_write_pipeline(world);
        return Ok(after_json);
    }

    if let Some(polar_snap) = before.0.as_any().downcast_ref::<PolarArraySnapshot>() {
        let mut updated = polar_snap.clone();
        if let Some(c) = count {
            updated.node.count = c.max(2);
        }
        if let Some(a) = axis {
            updated.node.axis = bevy::math::Vec3::from(a);
        }
        if let Some(angle) = total_angle_degrees {
            updated.node.total_angle_degrees = angle;
        }
        if let Some(ctr) = center {
            updated.node.center = bevy::math::Vec3::from(ctr);
        }
        let after_json = updated.to_json();
        let after: crate::authored_entity::BoxedEntity = updated.into();
        send_event(
            world,
            ApplyEntityChangesCommand {
                label: "Update polar array",
                before: vec![before],
                after: vec![after],
            },
        );
        flush_model_api_write_pipeline(world);
        return Ok(after_json);
    }

    Err(format!(
        "Entity {element_id} is not a linear or polar array node"
    ))
}

#[cfg(feature = "model-api")]
fn handle_array_dissolve(world: &mut World, element_id: u64) -> ApiResult<u64> {
    use crate::plugins::commands::{CreateEntityCommand, ResolvedDeleteEntitiesCommand};
    use crate::plugins::identity::ElementIdAllocator;
    use crate::plugins::modeling::array::EvaluatedArray;
    use crate::plugins::modeling::primitives::TriangleMesh;
    use crate::plugins::modeling::snapshots::TriangleMeshSnapshot;

    let eid = ElementId(element_id);

    let evaluated = {
        let mut q = world
            .try_query::<(Entity, &ElementId, &EvaluatedArray)>()
            .unwrap();
        q.iter(world)
            .find(|(_, id, _)| **id == eid)
            .map(|(_, _, ev)| ev.clone())
            .ok_or_else(|| {
                format!(
                    "Entity {element_id} is not an evaluated array node (has it been evaluated yet?)"
                )
            })?
    };

    send_event(
        world,
        ResolvedDeleteEntitiesCommand {
            element_ids: vec![eid],
        },
    );

    let faces: Vec<[u32; 3]> = evaluated
        .indices
        .chunks(3)
        .filter(|c| c.len() == 3)
        .map(|c| [c[0], c[1], c[2]])
        .collect();

    let new_id = world.resource::<ElementIdAllocator>().next_id();
    let tri_mesh = TriangleMesh {
        vertices: evaluated.vertices.clone(),
        faces,
        normals: Some(evaluated.normals.clone()),
        name: None,
    };
    let snapshot = TriangleMeshSnapshot {
        element_id: new_id,
        primitive: tri_mesh,
        layer: None,
        material_assignment: None,
        semantic_shadow: None,
    };

    send_event(
        world,
        CreateEntityCommand {
            snapshot: snapshot.into(),
        },
    );
    flush_model_api_write_pipeline(world);
    Ok(new_id.0)
}

#[cfg(feature = "model-api")]
fn handle_array_get(world: &World, element_id: u64) -> ApiResult<Value> {
    use crate::authored_entity::AuthoredEntity;
    use crate::plugins::modeling::array::{LinearArrayNode, PolarArrayNode};

    let eid = ElementId(element_id);
    let mut q = world.try_query::<bevy::ecs::world::EntityRef>().unwrap();
    let entity_ref = q
        .iter(world)
        .find(|e| e.get::<ElementId>().copied() == Some(eid))
        .ok_or_else(|| format!("Entity {element_id} not found"))?;

    if let Some(node) = entity_ref.get::<LinearArrayNode>() {
        use crate::plugins::modeling::array::LinearArraySnapshot;
        let snap = LinearArraySnapshot {
            element_id: eid,
            node: node.clone(),
        };
        return Ok(snap.to_json());
    }
    if let Some(node) = entity_ref.get::<PolarArrayNode>() {
        use crate::plugins::modeling::array::PolarArraySnapshot;
        let snap = PolarArraySnapshot {
            element_id: eid,
            node: node.clone(),
        };
        return Ok(snap.to_json());
    }

    Err(format!(
        "Entity {element_id} is not a linear or polar array node"
    ))
}

// ---------------------------------------------------------------------------
// Mirror handlers
// ---------------------------------------------------------------------------

#[cfg(feature = "model-api")]
fn handle_mirror_create(
    world: &mut World,
    source_id: u64,
    plane_str: Option<String>,
    plane_origin: Option<[f32; 3]>,
    plane_normal: Option<[f32; 3]>,
    merge: Option<bool>,
) -> ApiResult<u64> {
    use crate::plugins::modeling::mirror::{MirrorNode, MirrorSnapshot};

    // Verify source exists.
    ensure_entity_exists(world, ElementId(source_id))?;

    let plane = build_mirror_plane(plane_str, plane_origin, plane_normal)?;
    let mirror_id = world
        .resource::<crate::plugins::identity::ElementIdAllocator>()
        .next_id();

    let snapshot = MirrorSnapshot {
        element_id: mirror_id,
        mirror_node: MirrorNode {
            source: ElementId(source_id),
            plane,
            merge: merge.unwrap_or(false),
        },
    };

    send_event(
        world,
        crate::plugins::commands::CreateEntityCommand {
            snapshot: snapshot.into(),
        },
    );
    flush_model_api_write_pipeline(world);

    get_entity_snapshot(world, mirror_id)
        .map(|_| mirror_id.0)
        .ok_or_else(|| "Failed to create mirror entity".to_string())
}

#[cfg(feature = "model-api")]
fn handle_mirror_update(
    world: &mut World,
    element_id: u64,
    plane_str: Option<String>,
    plane_origin: Option<[f32; 3]>,
    plane_normal: Option<[f32; 3]>,
    merge: Option<bool>,
) -> ApiResult<Value> {
    use crate::authored_entity::AuthoredEntity;
    use crate::plugins::commands::ApplyEntityChangesCommand;
    use crate::plugins::modeling::mirror::MirrorSnapshot;

    let eid = ElementId(element_id);
    let before = capture_snapshot_by_id(world, eid)?;
    let mirror_snap = before
        .0
        .as_any()
        .downcast_ref::<MirrorSnapshot>()
        .ok_or_else(|| format!("Entity {element_id} is not a mirror node"))?
        .clone();

    let mut updated = mirror_snap;

    // Only replace the plane when the caller provided plane parameters.
    if plane_str.is_some() || plane_origin.is_some() || plane_normal.is_some() {
        updated.mirror_node.plane = build_mirror_plane(plane_str, plane_origin, plane_normal)?;
    }
    if let Some(m) = merge {
        updated.mirror_node.merge = m;
    }

    let after_json = updated.to_json();
    let after: crate::authored_entity::BoxedEntity = updated.into();

    send_event(
        world,
        ApplyEntityChangesCommand {
            label: "Update mirror",
            before: vec![before],
            after: vec![after],
        },
    );
    flush_model_api_write_pipeline(world);
    Ok(after_json)
}

#[cfg(feature = "model-api")]
fn handle_mirror_dissolve(world: &mut World, element_id: u64) -> ApiResult<u64> {
    use crate::plugins::commands::{CreateEntityCommand, ResolvedDeleteEntitiesCommand};
    use crate::plugins::identity::ElementIdAllocator;
    use crate::plugins::modeling::mirror::EvaluatedMirror;
    use crate::plugins::modeling::primitives::TriangleMesh;
    use crate::plugins::modeling::snapshots::TriangleMeshSnapshot;

    let eid = ElementId(element_id);

    // Capture the evaluated geometry before deletion.
    let evaluated = {
        let mut q = world
            .try_query::<(Entity, &ElementId, &EvaluatedMirror)>()
            .unwrap();
        q.iter(world)
            .find(|(_, id, _)| **id == eid)
            .map(|(_, _, ev)| ev.clone())
            .ok_or_else(|| {
                format!(
                    "Entity {element_id} is not an evaluated mirror node (has it been evaluated yet?)"
                )
            })?
    };

    // Delete the mirror entity.
    send_event(
        world,
        ResolvedDeleteEntitiesCommand {
            element_ids: vec![eid],
        },
    );

    // Convert the flat index buffer to [u32; 3] face triples.
    let faces: Vec<[u32; 3]> = evaluated
        .indices
        .chunks(3)
        .filter(|c| c.len() == 3)
        .map(|c| [c[0], c[1], c[2]])
        .collect();

    // Create an independent TriangleMesh with the reflected geometry.
    let new_id = world.resource::<ElementIdAllocator>().next_id();
    let tri_mesh = TriangleMesh {
        vertices: evaluated.vertices.clone(),
        faces,
        normals: Some(evaluated.normals.clone()),
        name: None,
    };
    let snapshot = TriangleMeshSnapshot {
        element_id: new_id,
        primitive: tri_mesh,
        layer: None,
        material_assignment: None,
        semantic_shadow: None,
    };

    send_event(
        world,
        CreateEntityCommand {
            snapshot: snapshot.into(),
        },
    );
    flush_model_api_write_pipeline(world);
    Ok(new_id.0)
}

#[cfg(feature = "model-api")]
fn handle_mirror_get(world: &World, element_id: u64) -> ApiResult<Value> {
    use crate::authored_entity::AuthoredEntity;
    use crate::plugins::modeling::mirror::{MirrorNode, MirrorSnapshot};

    let eid = ElementId(element_id);
    let mut q = world.try_query::<bevy::ecs::world::EntityRef>().unwrap();
    let entity_ref = q
        .iter(world)
        .find(|e| e.get::<ElementId>().copied() == Some(eid))
        .ok_or_else(|| format!("Entity {element_id} not found"))?;

    let mirror_node = entity_ref
        .get::<MirrorNode>()
        .ok_or_else(|| format!("Entity {element_id} is not a mirror node"))?
        .clone();
    let snap = MirrorSnapshot {
        element_id: eid,
        mirror_node,
    };
    Ok(snap.to_json())
}

/// Build a `MirrorPlane` from the optional API parameters.
///
/// Priority: `plane_str` shortcut → `plane_origin` + `plane_normal` → XZ default.
#[cfg(feature = "model-api")]
fn build_mirror_plane(
    plane_str: Option<String>,
    plane_origin: Option<[f32; 3]>,
    plane_normal: Option<[f32; 3]>,
) -> ApiResult<crate::plugins::modeling::mirror::MirrorPlane> {
    use crate::plugins::modeling::mirror::MirrorPlane;

    if let Some(s) = plane_str {
        return MirrorPlane::try_from(s.as_str());
    }
    if let (Some(origin), Some(normal)) = (plane_origin, plane_normal) {
        return Ok(MirrorPlane::new(
            bevy::math::Vec3::from(origin),
            bevy::math::Vec3::from(normal),
        ));
    }
    Ok(MirrorPlane::xz())
}

#[cfg(feature = "model-api")]
pub(crate) fn flush_model_api_write_pipeline(world: &mut World) {
    crate::plugins::commands::flush_queued_commands(world);
}

/// `SessionStepExecutor` that routes committed Semantic Procedural Session
/// steps to the existing Model API world handlers, so a session commit
/// produces real geometry / authored entities (ADR-051, PP-SPS-3/4).
///
/// Supported step tools include `create_box`, `create_entity`,
/// `definition.create`, `definition.instantiate`, `occurrence.place`,
/// `parametric.create`, `set_property`, plus read-only checks such as
/// `model_summary` and `run_validation_v2`. Mutating tools return the same
/// response shape as their MCP handler, with `occurrence.place` additionally
/// exposing an `element_id` object field so recipe steps can bind it without a
/// parallel execution contract.
#[cfg(feature = "model-api")]
pub struct ModelApiStepExecutor;

#[cfg(feature = "model-api")]
impl crate::plugins::procedural_session_mcp::SessionStepExecutor for ModelApiStepExecutor {
    fn supports_atomic_step(&self, tool: &crate::curation::McpToolId) -> bool {
        document_dispatch::atomic_step(tool.as_str())
    }

    fn prepare_transaction(&self, world: &World) -> Result<(), String> {
        if crate::plugins::commands::has_pending_command_events(world) {
            return Err("Pending user command events must finish before procedural commit".into());
        }
        Ok(())
    }
    fn execute(
        &mut self,
        world: &mut World,
        tool: &crate::curation::McpToolId,
        args: &serde_json::Map<String, Value>,
    ) -> Result<Value, crate::curation::ToolDispatchError> {
        document_dispatch::execute(world, tool.as_str(), Value::Object(args.clone()), false)
            .map_err(|error| crate::curation::ToolDispatchError::new("native_step_failed", error))
    }
}

/// Register `SessionToolDescriptor`s for the Model API tools a procedural
/// session may commit. Called from `ModelApiPlugin::build` so `eval`
/// accepts these tools and dry-run projections have a sensible stub shape.
#[cfg(feature = "model-api")]
pub fn register_model_api_session_tools(
    registry: &mut crate::curation::procedural_session::SessionToolRegistry,
) {
    use crate::curation::procedural_session::SessionToolDescriptor;
    use crate::curation::McpToolId;
    registry.register(SessionToolDescriptor {
        tool: McpToolId::new("create_box"),
        mutates: true,
        default_stub: Some(serde_json::json!({ "element_id": 0 })),
        creates_obligations: Vec::new(),
        satisfies_obligation_ids: Vec::new(),
    });
    registry.register(SessionToolDescriptor {
        tool: McpToolId::new("create_entity"),
        mutates: true,
        default_stub: Some(serde_json::json!({ "element_id": 0 })),
        creates_obligations: Vec::new(),
        satisfies_obligation_ids: Vec::new(),
    });
    registry.register(SessionToolDescriptor {
        tool: McpToolId::new("definition.create"),
        mutates: true,
        default_stub: Some(serde_json::json!({
            "definition_id": "definition:test",
            "name": "Definition",
            "definition_kind": "Solid",
            "definition_version": 1,
            "parameter_names": [],
            "full": {},
            "effective_full": {}
        })),
        creates_obligations: Vec::new(),
        satisfies_obligation_ids: Vec::new(),
    });
    registry.register(SessionToolDescriptor {
        tool: McpToolId::new("definition.instantiate"),
        mutates: true,
        default_stub: Some(serde_json::json!({
            "element_id": 0,
            "definition_id": "definition:test",
            "imported_definition_ids": [],
            "relation_ids": []
        })),
        creates_obligations: Vec::new(),
        satisfies_obligation_ids: Vec::new(),
    });
    registry.register(SessionToolDescriptor {
        tool: McpToolId::new("occurrence.place"),
        mutates: true,
        default_stub: Some(serde_json::json!({ "element_id": 0 })),
        creates_obligations: Vec::new(),
        satisfies_obligation_ids: Vec::new(),
    });
    registry.register(SessionToolDescriptor {
        tool: McpToolId::new("parametric.create"),
        mutates: true,
        default_stub: Some(serde_json::json!({
            "snapshot": {
                "instance_id": 0,
                "type_id": "",
                "label": "",
                "drivers": {},
                "derived": {}
            },
            "element_ids": []
        })),
        creates_obligations: Vec::new(),
        satisfies_obligation_ids: Vec::new(),
    });
    registry.register(SessionToolDescriptor {
        tool: McpToolId::new("set_property"),
        mutates: true,
        default_stub: Some(serde_json::json!({ "ok": true })),
        creates_obligations: Vec::new(),
        satisfies_obligation_ids: Vec::new(),
    });
    registry.register(SessionToolDescriptor {
        tool: McpToolId::new("model_summary"),
        mutates: false,
        default_stub: Some(serde_json::json!({
            "entity_counts": {},
            "assembly_counts": {},
            "relation_counts": {},
            "bounding_box": null,
            "metrics": {}
        })),
        creates_obligations: Vec::new(),
        satisfies_obligation_ids: Vec::new(),
    });
    registry.register(SessionToolDescriptor {
        tool: McpToolId::new("run_validation_v2"),
        mutates: false,
        default_stub: Some(serde_json::json!([])),
        creates_obligations: Vec::new(),
        satisfies_obligation_ids: Vec::new(),
    });
    document_dispatch::register_session_tools(registry);
}

#[cfg(feature = "model-api")]
fn execute_model_api_create_entity_command(
    world: &mut World,
    parameters: &Value,
) -> Result<CommandResult, String> {
    let element_id = handle_create_entity(world, parameters.clone())?;
    Ok(CommandResult {
        created: vec![element_id],
        output: Some(json!({ "element_id": element_id })),
        ..CommandResult::default()
    })
}

#[cfg(feature = "model-api")]
fn execute_model_api_create_box_command(
    world: &mut World,
    parameters: &Value,
) -> Result<CommandResult, String> {
    let request: CreateBoxRequest =
        serde_json::from_value(parameters.clone()).map_err(|e| e.to_string())?;
    let element_id = handle_create_box(world, request)?;
    Ok(CommandResult {
        created: vec![element_id],
        output: Some(json!({ "element_id": element_id })),
        ..CommandResult::default()
    })
}

#[cfg(feature = "model-api")]
fn execute_model_api_delete_entities_command(
    world: &mut World,
    parameters: &Value,
) -> Result<CommandResult, String> {
    let request: DeleteEntitiesRequest =
        serde_json::from_value(parameters.clone()).map_err(|e| e.to_string())?;
    let requested_ids = request.element_ids.clone();
    let recursive = request.recursive;
    let deleted_count = handle_delete_entities_with_options(world, request.element_ids, recursive)?;
    Ok(CommandResult {
        deleted: requested_ids,
        output: Some(json!({
            "deleted_count": deleted_count,
            "recursive": recursive,
        })),
        ..CommandResult::default()
    })
}

#[cfg(feature = "model-api")]
fn execute_model_api_transform_entities_command(
    world: &mut World,
    parameters: &Value,
) -> Result<CommandResult, String> {
    let request: TransformToolRequest =
        serde_json::from_value(parameters.clone()).map_err(|e| e.to_string())?;
    let (modified, snapshots) = handle_transform_with_modified(world, request)?;
    Ok(CommandResult {
        modified,
        output: Some(Value::Array(snapshots)),
        ..CommandResult::default()
    })
}

#[cfg(feature = "model-api")]
fn execute_model_api_set_entity_property_command(
    world: &mut World,
    parameters: &Value,
) -> Result<CommandResult, String> {
    let request: SetPropertyRequest =
        serde_json::from_value(parameters.clone()).map_err(|e| e.to_string())?;
    let updated = handle_set_property(
        world,
        request.element_id,
        &request.property_name,
        request.value,
    )?;
    Ok(CommandResult {
        modified: vec![request.element_id],
        output: Some(updated),
        ..CommandResult::default()
    })
}

/// `create_entity` takes a free-form `BTreeMap<String, Value>`, so its nested
/// fields have no typed schema — strict MCP clients serialize numbers and arrays
/// as JSON-encoded *strings* (e.g. `"[0, 22, 0]"`, `"0.9"`). Recursively decode
/// any string that is actually a JSON number/array/object back to its real type
/// so factory parsing (frame arrays, vertices, sizes, etc.) sees the right type.
/// Plain words (`"group"`, `"extension_wing"`) and bare booleans are left alone.
#[cfg(feature = "model-api")]
fn coerce_stringified_json(value: &mut Value) {
    match value {
        Value::String(s) => {
            let trimmed = s.trim();
            let looks_like_json = trimmed.starts_with('[')
                || trimmed.starts_with('{')
                || trimmed.parse::<f64>().is_ok();
            if looks_like_json {
                if let Ok(mut parsed) = serde_json::from_str::<Value>(trimmed) {
                    if !parsed.is_string() && !parsed.is_boolean() {
                        coerce_stringified_json(&mut parsed);
                        *value = parsed;
                    }
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(coerce_stringified_json),
        Value::Object(map) => map.values_mut().for_each(coerce_stringified_json),
        _ => {}
    }
}

#[cfg(feature = "model-api")]
fn handle_entity_creation_schema(world: &World, entity_type: String) -> Result<Value, String> {
    let registry = world.resource::<CapabilityRegistry>();
    let factory = registry
        .factory_for(&entity_type.to_ascii_lowercase())
        .ok_or_else(|| "Unknown entity type; inspect registered capabilities".to_string())?;
    let schema = factory.creation_schema().ok_or_else(|| {
        "CreationSchemaUnavailable: this factory does not advertise its native input contract"
            .to_string()
    })?;
    Ok(
        serde_json::json!({"entity_type":factory.type_name(),"next_tool":"create_entity",
        "payload_schema":schema,"scope":"native_geometry_protocol",
        "notice":"This describes wire fields, not a curated domain path or permission to bypass authoring obligations."}),
    )
}

#[cfg(feature = "model-api")]
pub fn handle_create_entity(world: &mut World, json: Value) -> Result<u64, String> {
    let mut request_json = json;
    coerce_stringified_json(&mut request_json);
    let object = request_json
        .as_object_mut()
        .ok_or_else(|| "create_entity expects a JSON object".to_string())?;
    let semantic_annotation = object
        .remove("semantic")
        .map(serde_json::from_value::<SemanticEntityAnnotationRequest>)
        .transpose()
        .map_err(|error| format!("Invalid semantic annotation: {error}"))?;
    // Defect 2 (atomic create): validate the semantic annotation BEFORE any
    // geometry is created. An invalid `element_class` / `refinement_state` now
    // rejects the whole call and leaves no orphan box behind, instead of
    // silently creating an un-annotated box and only reporting that the
    // annotation was dropped.
    let validated_semantic = semantic_annotation
        .as_ref()
        .map(|annotation| validate_semantic_annotation(world, annotation))
        .transpose()?;
    let entity_type = required_string(object, "type")?.to_ascii_lowercase();
    let registry = world.resource::<CapabilityRegistry>();
    let factory = registry.factory_for(&entity_type).ok_or_else(|| {
        let valid_types: Vec<&str> = registry.factories().iter().map(|f| f.type_name()).collect();
        format!(
            "Invalid entity type '{entity_type}'. Valid types: {}",
            valid_types.join(", ")
        )
    })?;
    let snapshot = factory.from_create_request(world, &request_json)?;
    if let Some(refusal) = crate::plugins::drafting::refuse_generic_creation(world, &snapshot) {
        return Err(refusal.to_error_message());
    }
    let snapshot = match (semantic_annotation, validated_semantic) {
        (Some(annotation), Some(validated)) => crate::authored_material::with_refinement(
            snapshot,
            semantic_annotation_metadata(annotation, validated),
            true,
        ),
        _ => snapshot,
    };
    let element_id = snapshot.element_id();
    send_event(
        world,
        crate::plugins::commands::CreateEntityCommand { snapshot },
    );

    flush_model_api_write_pipeline(world);

    get_entity_snapshot(world, element_id)
        .map(|_| element_id.0)
        .ok_or_else(|| format!("Failed to create entity of type '{entity_type}'"))
}

/// How a requested `element_class` term resolves against the registered
/// vocabulary. Domain-neutral: derived entirely from the `CapabilityRegistry`,
/// so core never hardcodes domain nouns such as `door` or `window`.
#[cfg(feature = "model-api")]
pub(crate) enum ElementClassResolution {
    /// Registered as a first-class semantic element class.
    Registered,
    /// Not an element class, but a recognised native modeling term that already
    /// has an authoring path: a registered entity factory and/or assembly
    /// pattern names it (e.g. `door`/`window` → the `opening` entity type and
    /// the hosted-opening assembly patterns). Annotating it as a
    /// `semantic.element_class` is wrong; the native path should be used.
    NativeNonClass {
        entity_types: Vec<String>,
        assembly_pattern_ids: Vec<String>,
    },
    /// Not recognised anywhere — a genuine candidate for corpus expansion.
    Unknown,
}

#[cfg(feature = "model-api")]
fn assembly_pattern_names_term(
    descriptor: &crate::capability_registry::AssemblyPatternDescriptor,
    needle: &str,
) -> bool {
    // Match the term against what the pattern *is* (its id, tags, and label
    // words) — not `target_types`, which name the element classes the pattern
    // composes with (e.g. `wall_assembly`) rather than aliases of the term.
    let matches = |s: &str| s.eq_ignore_ascii_case(needle);
    matches(&descriptor.pattern_id)
        || descriptor.tags.iter().any(|tag| matches(tag))
        || descriptor
            .label
            .split(|c: char| !c.is_alphanumeric())
            .any(matches)
}

/// Classify a requested `element_class` term using only registry data.
#[cfg(feature = "model-api")]
pub(crate) fn resolve_element_class_term(world: &World, term: &str) -> ElementClassResolution {
    use crate::capability_registry::ElementClassId;

    let Some(registry) = world.get_resource::<CapabilityRegistry>() else {
        return ElementClassResolution::Unknown;
    };
    if registry
        .element_class_descriptor(&ElementClassId(term.to_string()))
        .is_some()
    {
        return ElementClassResolution::Registered;
    }

    let needle = term.trim();
    let factory_type_names: Vec<String> = registry
        .factories()
        .iter()
        .map(|factory| factory.type_name().to_string())
        .collect();
    let matched_patterns: Vec<&crate::capability_registry::AssemblyPatternDescriptor> = registry
        .assembly_pattern_descriptors()
        .iter()
        .filter(|descriptor| assembly_pattern_names_term(descriptor, needle))
        .collect();

    let mut entity_types: Vec<String> = factory_type_names
        .iter()
        .filter(|type_name| type_name.eq_ignore_ascii_case(needle))
        .cloned()
        .collect();
    // Surface the native entity type(s) the matched patterns are authored on,
    // so the agent learns to use e.g. `entity_type: "opening"` for a door.
    for pattern in &matched_patterns {
        for target in &pattern.target_types {
            let is_factory = factory_type_names
                .iter()
                .any(|type_name| type_name.eq_ignore_ascii_case(target));
            let already = entity_types
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(target));
            if is_factory && !already {
                entity_types.push(target.clone());
            }
        }
    }
    let assembly_pattern_ids: Vec<String> = matched_patterns
        .iter()
        .map(|descriptor| descriptor.pattern_id.clone())
        .collect();

    if entity_types.is_empty() && assembly_pattern_ids.is_empty() {
        ElementClassResolution::Unknown
    } else {
        ElementClassResolution::NativeNonClass {
            entity_types,
            assembly_pattern_ids,
        }
    }
}

#[cfg(feature = "model-api")]
fn registered_element_class_ids(world: &World) -> Vec<String> {
    world
        .get_resource::<CapabilityRegistry>()
        .map(|registry| {
            let mut ids: Vec<String> = registry
                .element_class_descriptors()
                .iter()
                .map(|descriptor| descriptor.id.0.clone())
                .collect();
            ids.sort();
            ids
        })
        .unwrap_or_default()
}

/// Build the agent-facing rejection message when a `semantic.element_class`
/// fails validation. Distinguishes a recognised native non-class term (point
/// at the existing path) from a wholly unregistered class (list the registered
/// classes). This keeps the annotation surface in agreement with
/// `discover_curated_paths` / `request_corpus_expansion`.
#[cfg(feature = "model-api")]
fn unknown_element_class_message(world: &World, term: &str) -> String {
    match resolve_element_class_term(world, term) {
        ElementClassResolution::NativeNonClass {
            entity_types,
            assembly_pattern_ids,
        } => {
            let mut hint = String::new();
            if !entity_types.is_empty() {
                hint.push_str(&format!(
                    " Model it as entity_type {entity_types:?} via create_entity (e.g. hosted_on a wall), not as a semantic element_class."
                ));
            }
            if !assembly_pattern_ids.is_empty() {
                hint.push_str(&format!(
                    " Curated assembly pattern(s) cover it: {assembly_pattern_ids:?}."
                ));
            }
            format!(
                "'{term}' is not a registered semantic element_class; it is a recognised native modeling term.{hint}"
            )
        }
        // Registered should never reach here (only called on a failed lookup),
        // but fall through to the unknown listing if it somehow does.
        ElementClassResolution::Registered | ElementClassResolution::Unknown => {
            let registered = registered_element_class_ids(world);
            format!(
                "Unknown element_class '{term}'. It is not a registered semantic element class. \
                 Registered element classes: [{}]. If this names knowledge that is genuinely \
                 missing, report it with request_corpus_expansion instead of annotating \
                 un-curated geometry.",
                registered.join(", ")
            )
        }
    }
}

/// Parsed, registry-validated semantic annotation fields, produced by
/// [`validate_semantic_annotation`] before any geometry is created.
#[cfg(feature = "model-api")]
pub(crate) struct ValidatedSemanticAnnotation {
    pub(crate) element_class: Option<crate::capability_registry::ElementClassId>,
    pub(crate) refinement_state: Option<crate::plugins::refinement::RefinementState>,
}

/// Validate a semantic annotation request against the registry without
/// mutating the world. Returns the parsed `element_class` / `refinement_state`
/// so the caller can both gate creation (atomicity) and apply the components
/// afterwards without re-parsing.
#[cfg(feature = "model-api")]
pub(crate) fn validate_semantic_annotation(
    world: &World,
    annotation: &SemanticEntityAnnotationRequest,
) -> Result<ValidatedSemanticAnnotation, String> {
    use crate::capability_registry::ElementClassId;
    use crate::plugins::refinement::RefinementState;

    let refinement_state = annotation
        .refinement_state
        .as_deref()
        .map(|state| {
            RefinementState::from_str(state).ok_or_else(|| {
                format!(
                    "Invalid refinement_state '{state}'. Valid states: Conceptual, Schematic, Constructible, Detailed, FabricationReady"
                )
            })
        })
        .transpose()?;

    let element_class = match annotation.element_class.as_deref() {
        Some(term) => match resolve_element_class_term(world, term) {
            ElementClassResolution::Registered => Some(ElementClassId(term.to_string())),
            _ => return Err(unknown_element_class_message(world, term)),
        },
        None => None,
    };

    Ok(ValidatedSemanticAnnotation {
        element_class,
        refinement_state,
    })
}

#[cfg(feature = "model-api")]
pub(crate) fn apply_semantic_annotation(
    world: &mut World,
    element_id: ElementId,
    annotation: SemanticEntityAnnotationRequest,
    validated: ValidatedSemanticAnnotation,
) -> Result<(), String> {
    let mut q = world.try_query::<(Entity, &ElementId)>().unwrap();
    let entity = q
        .iter(world)
        .find_map(|(entity, id)| (*id == element_id).then_some(entity))
        .ok_or_else(|| format!("Entity {} not found after creation", element_id.0))?;

    semantic_annotation_metadata(annotation, validated).apply_overlay(world, entity);
    Ok(())
}

#[cfg(feature = "model-api")]
fn semantic_annotation_metadata(
    annotation: SemanticEntityAnnotationRequest,
    validated: ValidatedSemanticAnnotation,
) -> crate::plugins::refinement::RefinementMetadataSnapshot {
    use crate::plugins::refinement::*;
    let state = (annotation.refinement_state.is_some() || annotation.element_class.is_some())
        .then_some(RefinementStateComponent {
            state: validated
                .refinement_state
                .unwrap_or(RefinementState::Conceptual),
        });
    let intent = (!annotation.parameters.is_null()
        || !annotation.unresolved_decisions.is_empty()
        || !annotation.source_refs.is_empty())
    .then_some(SemanticIntent {
        parameters: annotation.parameters,
        unresolved_decisions: annotation.unresolved_decisions,
        source_refs: annotation.source_refs,
    });
    crate::plugins::refinement::RefinementMetadataSnapshot {
        state,
        class: validated.element_class.map(|element_class| {
            crate::capability_registry::ElementClassAssignment {
                element_class,
                active_recipe: None,
            }
        }),
        obligations: None,
        grounding: None,
        setting_out: None,
        provenance: annotation.rationale.map(|rationale| AuthoringProvenance {
            knowledge_revision: None,
            mode: AuthoringMode::Freeform,
            rationale: Some(rationale),
        }),
        intent,
    }
}

#[cfg(feature = "model-api")]
pub fn handle_create_box(world: &mut World, request: CreateBoxRequest) -> Result<u64, String> {
    let json = create_box_request_json(&request)?;
    handle_create_entity(world, json)
}

#[cfg(feature = "model-api")]
pub fn handle_import_file(
    world: &mut World,
    path: &str,
    format_hint: Option<&str>,
) -> Result<Vec<u64>, String> {
    let element_ids = import_file_now(world, std::path::Path::new(path), format_hint)?;
    flush_model_api_write_pipeline(world);
    Ok(element_ids)
}

#[cfg(feature = "model-api")]
pub fn handle_accept_semantic_shadow_candidate(
    world: &mut World,
    request: AcceptSemanticShadowCandidateRequest,
) -> Result<EntityDetails, String> {
    use crate::plugins::semantic_shadow::SemanticShadowCandidateStatus;

    let element_id = ElementId(request.element_id);
    let mut q = world.try_query::<(Entity, &ElementId)>().unwrap();
    let entity = q
        .iter(world)
        .find_map(|(entity, id)| (*id == element_id).then_some(entity))
        .ok_or_else(|| format!("Entity {} not found", request.element_id))?;

    let shadow = world
        .get::<crate::plugins::semantic_shadow::SemanticShadow>(entity)
        .cloned()
        .ok_or_else(|| format!("Entity {} has no semantic shadow", request.element_id))?;
    let candidate = shadow
        .candidates
        .iter()
        .find(|candidate| candidate.id == request.candidate_id)
        .cloned()
        .ok_or_else(|| {
            format!(
                "Entity {} semantic shadow has no candidate '{}'",
                request.element_id, request.candidate_id
            )
        })?;
    let element_class = request
        .element_class
        .or(candidate.element_class)
        .ok_or_else(|| {
            format!(
                "Semantic shadow candidate '{}' does not name a native element_class",
                request.candidate_id
            )
        })?;

    let annotation = SemanticEntityAnnotationRequest {
        element_class: Some(element_class),
        refinement_state: request
            .refinement_state
            .or_else(|| Some("Conceptual".to_string())),
        parameters: request.parameters.unwrap_or(candidate.parameters),
        unresolved_decisions: candidate.unresolved_decisions,
        source_refs: candidate.source_refs,
        rationale: request.rationale.or_else(|| {
            Some(format!(
                "Accepted semantic shadow candidate '{}'",
                request.candidate_id
            ))
        }),
    };
    let validated = validate_semantic_annotation(world, &annotation)?;
    apply_semantic_annotation(world, element_id, annotation, validated)?;

    let mut q = world.try_query::<(Entity, &ElementId)>().unwrap();
    let entity = q
        .iter(world)
        .find_map(|(entity, id)| (*id == element_id).then_some(entity))
        .ok_or_else(|| format!("Entity {} not found", request.element_id))?;
    if let Some(mut shadow) =
        world.get_mut::<crate::plugins::semantic_shadow::SemanticShadow>(entity)
    {
        if let Some(candidate) = shadow
            .candidates
            .iter_mut()
            .find(|candidate| candidate.id == request.candidate_id)
        {
            candidate.status = SemanticShadowCandidateStatus::AcceptedNativeClaim;
        }
    }

    get_entity_details(world, element_id).ok_or_else(|| {
        format!(
            "Entity {} not found after semantic shadow acceptance",
            element_id.0
        )
    })
}

#[cfg(feature = "model-api")]
pub fn handle_delete_entities(world: &mut World, element_ids: Vec<u64>) -> Result<usize, String> {
    handle_delete_entities_with_options(world, element_ids, true)
}

#[cfg(feature = "model-api")]
pub fn handle_delete_entities_with_options(
    world: &mut World,
    element_ids: Vec<u64>,
    recursive: bool,
) -> Result<usize, String> {
    if element_ids.is_empty() {
        return Err("No entities found for the given IDs".to_string());
    }

    let ids: Vec<ElementId> = element_ids.into_iter().map(ElementId).collect();
    for element_id in &ids {
        ensure_user_editable_entity(world, *element_id, "deleted")?;
    }

    let expanded_ids = if recursive {
        world
            .resource::<CapabilityRegistry>()
            .expand_delete_ids(world, &ids)
    } else {
        crate::plugins::modeling::assembly::expand_assembly_representation_delete_ids(world, &ids)
    };
    let deleted_count = expanded_ids.len();
    send_event(
        world,
        ResolvedDeleteEntitiesCommand {
            element_ids: expanded_ids,
        },
    );
    flush_model_api_write_pipeline(world);
    Ok(deleted_count)
}

#[cfg(feature = "model-api")]
pub fn handle_transform(
    world: &mut World,
    request: TransformToolRequest,
) -> Result<Vec<Value>, String> {
    handle_transform_with_modified(world, request).map(|(_, snapshots)| snapshots)
}

#[cfg(feature = "model-api")]
fn handle_transform_with_modified(
    world: &mut World,
    request: TransformToolRequest,
) -> Result<(Vec<u64>, Vec<Value>), String> {
    use crate::plugins::authored_edit_plan::AuthoredEditPlanRegistry;
    crate::plugins::authored_edit_plan::requests::ensure_authored_base(world)?;
    let draft = prepare_transform_request(world, request)?;
    let changed = draft.before != draft.after;
    let plan = draft
        .capture(
            world,
            None,
            world
                .resource::<crate::plugins::history::History>()
                .revision_token(),
        )
        .map_err(|e| e.to_string())?;
    let plan = world
        .resource_mut::<AuthoredEditPlanRegistry>()
        .publish(plan)
        .map_err(|e| e.to_string())?;
    let modified = if changed {
        plan.after_snapshots()
            .iter()
            .map(|s| s.element_id().0)
            .collect()
    } else {
        Vec::new()
    };
    let snapshots = plan.after_snapshots().iter().map(|s| s.to_json()).collect();
    if changed {
        apply_captured_plan_and_flush(world, &plan)?;
    }
    Ok((modified, snapshots))
}

#[cfg(feature = "model-api")]
fn apply_captured_plan_and_flush(
    world: &mut World,
    plan: &crate::plugins::authored_edit_plan::AuthoredEditPlan,
) -> Result<(), String> {
    use crate::plugins::{authored_edit_plan::queue_captured_plan, history::History};
    let revision = world.resource::<History>().revision_token();
    let depth = world.resource::<History>().undo_stack_len();
    queue_captured_plan(world, plan.plan_id()).map_err(|e| e.to_string())?;
    flush_model_api_write_pipeline(world);
    if world.resource::<History>().undo_stack_len() != depth + 1
        || world.resource::<History>().revision_token().revision != revision.revision + 1
    {
        return Err("Captured edit was refused by the history preflight".into());
    }
    Ok(())
}

#[cfg(feature = "model-api")]
/// Register the built-in edit request planners without starting a transport.
/// Headless domain integrations must also install commands, history and their
/// authored entity factories. Call once per app composition.
pub fn register_model_api_edit_requests(world: &mut World) {
    world.init_resource::<crate::plugins::authored_edit_plan::requests::EditRequestRegistry>();
    crate::plugins::foreign_source::register_requests(world);
    crate::plugins::modeling::level_datum::register_requests(world);
    world.resource_mut::<crate::plugins::authored_edit_plan::requests::EditRequestRegistry>()
        .register(crate::plugins::authored_edit_plan::requests::EditRequestDescriptor::new(
            "core.occurrence_parameters", 1,
            "Preview typed Definition occurrence control edits, complete body evaluation and dependent openings. Apply the captured plan_id; unknown, locked, invalid or stale edits are refused.",
            json!({"type":"object", "required":["element_id","overrides"], "additionalProperties":false,
                "properties":{"element_id":{"type":"integer","minimum":0}, "overrides":{"type":"object","minProperties":1,"maxProperties":128}}}),
            |world, parameters| {
                let id = parameters.get("element_id").and_then(Value::as_u64).ok_or("element_id must be a non-negative integer")?;
                let overrides = parameters.get("overrides").cloned().ok_or("overrides is required")?;
                prepare_occurrence_override_request(world, id, overrides)
            },
        )).expect("unique occurrence parameters request");

    world.resource_mut::<crate::plugins::authored_edit_plan::requests::EditRequestRegistry>()
        .register(crate::plugins::authored_edit_plan::requests::EditRequestDescriptor::new(
            "core.semantic", 1,
            "Preview concept assignment/downgrade, declared anchor publication, and explicit anchor binding. Captures existing semantic components; does not place geometry or claim a geometry resolver. Apply only the returned plan_id.",
            serde_json::to_value(rmcp::schemars::schema_for!(crate::semantics::SemanticPlan)).expect("semantic schema"),
            |world, parameters| {
                let semantic_intents: crate::semantics::SemanticPlan = serde_json::from_value(parameters)
                    .map_err(|error| format!("Invalid semantic request: {error}"))?;
                if semantic_intents.intents.is_empty() || semantic_intents.intents.len() > 128 {
                    return Err("Supply between 1 and 128 semantic intents".into());
                }
                for intent in &semantic_intents.intents {
                    if let crate::semantics::PlanIntent::PublishAnchors { anchors, .. } = intent {
                        if anchors.len() > 128 {
                            return Err("At most 128 anchor identities may be published per intent".into());
                        }
                    }
                    let id = match intent {
                        crate::semantics::PlanIntent::AssignConcept { entity, .. }
                        | crate::semantics::PlanIntent::RemoveConcept { entity, .. }
                        | crate::semantics::PlanIntent::PublishAnchors { entity, .. }
                        | crate::semantics::PlanIntent::SetSemanticReferences { entity, .. } => *entity,
                        crate::semantics::PlanIntent::Bind { subject, .. } => *subject,
                    };
                    ensure_user_editable_entity(world, id, "semantically edited")?;
                }
                Ok(crate::plugins::authored_edit_plan::modifiers::EditPlanDraft {
                    source_artifacts: Vec::new(),
                    context: crate::plugins::authored_edit_plan::PlanContext {
                        planner_id: "core.semantic".into(), planner_version: 1,
                        request_kind: "core.semantic".into(), mutation_scope: "semantic components".into(),
                        intent: "Edit declared meaning and anchor bindings".into(),
                        assumptions: vec!["Declared anchor identity does not prove resolved geometry or engineering validity".into()],
                        ..Default::default()
                    },
                    before: Vec::new(), after: Vec::new(), semantic_intents,
                })
            },
        )).expect("unique core semantic request");
    world.resource_mut::<crate::plugins::authored_edit_plan::requests::EditRequestRegistry>()
            .register(crate::plugins::authored_edit_plan::requests::EditRequestDescriptor::new(
                "core.transform", 1, "Move, rotate or scale authored selection with registered semantic modifiers and dependent snapshots.",
                serde_json::to_value(rmcp::schemars::schema_for!(TransformToolRequest)).expect("transform schema"),
                |world, parameters| {
                    let request = serde_json::from_value(parameters).map_err(|e| format!("Invalid transform request: {e}"))?;
                    prepare_transform_request(world, request)
                },
            )).expect("unique core transform request");
}

#[cfg(feature = "model-api")]
fn prepare_transform_request(
    world: &World,
    request: TransformToolRequest,
) -> Result<crate::plugins::authored_edit_plan::modifiers::EditPlanDraft, String> {
    for element_id in &request.element_ids {
        ensure_user_editable_entity(world, ElementId(*element_id), "transformed")?;
    }

    // A group transforms as a rigid unit (ADR-058): its recursive members all
    // move/rotate together and the group's local frame is updated, so its
    // contents — authored axis-aligned in the rectified local frame — inherit
    // the orientation (e.g. a wing's gable ends pick up the wing angle). Plain
    // entities keep the existing per-element behaviour.
    let (group_ids, plain_ids): (Vec<u64>, Vec<u64>) = request
        .element_ids
        .iter()
        .copied()
        .partition(|id| is_group(world, ElementId(*id)));

    let mut before: Vec<BoxedEntity> = Vec::new();
    let mut after: Vec<BoxedEntity> = Vec::new();

    // The frame the request's free deltas and unconstrained rotations are read
    // in. Identity outside Drafting, so world-space requests are unchanged.
    let authoring = active_drafting_frame(world).unwrap_or_default();

    if !plain_ids.is_empty() {
        let snapshots = capture_snapshots_by_ids(world, &plain_ids)?;
        let plain_after = apply_transform_request(&snapshots, &request, &authoring)?;
        before.extend(snapshots.into_iter().map(|(_, snapshot)| snapshot));
        after.extend(plain_after);
    }
    for group_id in &group_ids {
        let (group_before, group_after) =
            transform_group_as_unit(world, ElementId(*group_id), &request, &authoring)?;
        before.extend(group_before);
        after.extend(group_after);
    }

    if before.is_empty() {
        return Err("No entities found for the given IDs".to_string());
    }

    let mode = match normalized_transform_operation(&request.operation).as_str() {
        "move" => TransformMode::Moving,
        "rotate" => TransformMode::Rotating,
        "scale" => TransformMode::Scaling,
        operation => {
            return Err(format!(
                "Invalid transform operation '{operation}'. Valid operations: move, rotate, scale"
            ));
        }
    };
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
    Ok(prepare_transform_edit(world, &state, before, after))
}

#[cfg(feature = "model-api")]
pub fn handle_set_property(
    world: &mut World,
    element_id: u64,
    property_name: &str,
    value: Value,
) -> Result<Value, String> {
    ensure_user_editable_entity(world, ElementId(element_id), "edited")?;
    let snapshot = capture_snapshot_by_id(world, ElementId(element_id))?;
    if snapshot.type_name() == "occurrence" && property_name != "label" {
        let mut overrides = serde_json::Map::new();
        overrides.insert(property_name.to_string(), value);
        return handle_update_occurrence_overrides(world, element_id, Value::Object(overrides));
    }
    crate::plugins::authored_edit_plan::requests::ensure_authored_base(world)?;
    let updated = snapshot.set_property_json(property_name, &value)?;
    // Name the edit for history: "Set circle radius", not a generic plan label.
    let intent = format!(
        "Set {} {}",
        crate::plugins::authored_edit_plan::entity_noun(snapshot.type_name()),
        property_name.replace('_', " ")
    );
    let mut draft = crate::plugins::commands::prepare_entity_changes(
        world,
        ApplyEntityChangesCommand {
            label: "AI set property",
            before: vec![snapshot],
            after: vec![updated.clone()],
        },
    )?;
    draft.context.intent = intent;
    let plan = draft
        .capture(
            world,
            None,
            world
                .resource::<crate::plugins::history::History>()
                .revision_token(),
        )
        .map_err(|error| error.to_string())?;
    world.init_resource::<crate::plugins::authored_edit_plan::AuthoredEditPlanRegistry>();
    let plan = world
        .resource_mut::<crate::plugins::authored_edit_plan::AuthoredEditPlanRegistry>()
        .publish(plan)
        .map_err(|error| error.to_string())?;
    apply_captured_plan_and_flush(world, &plan)?;
    Ok(updated.to_json())
}

#[cfg(feature = "model-api")]
pub fn handle_list_handles(world: &World, element_id: u64) -> Result<Vec<HandleInfo>, String> {
    let snapshot = capture_snapshot_by_id(world, ElementId(element_id))?;
    Ok(snapshot
        .handles()
        .into_iter()
        .map(|handle| HandleInfo {
            id: handle.id,
            position: handle.position.into(),
            kind: handle.kind.as_str().to_string(),
            label: handle.label,
        })
        .collect())
}

/// ADR-026 Phase 6a MCP handler: read a single BIM property-set
/// value. Returns the typed `PropertyValue` JSON, or `Value::Null`
/// when the entity has no `PropertySetMap` component or the
/// requested property is not authored.
#[cfg(feature = "model-api")]
pub fn handle_bim_property_set_get(
    world: &mut World,
    element_id: u64,
    set_name: &str,
    property_name: &str,
) -> Result<Value, String> {
    use crate::plugins::modeling::property_sets::PropertySetMap;
    let entity = find_entity_by_element_id(world, ElementId(element_id))
        .ok_or_else(|| format!("element {element_id} not found"))?;
    let Some(map) = world.get::<PropertySetMap>(entity) else {
        return Ok(Value::Null);
    };
    Ok(map
        .get(set_name, property_name)
        .map(|v| serde_json::to_value(v).unwrap_or(Value::Null))
        .unwrap_or(Value::Null))
}

/// ADR-026 Phase 6a MCP handler: write a single BIM property-set
/// value. Validates the value against the
/// `PropertySetSchemaRegistry` for the given definition id and
/// emits a `PropertySetChanged` message on success. Returns the
/// prior value as JSON (or `Value::Null`).
///
/// Per ADR-026 §1 this handler does NOT invalidate the mesh cache:
/// the data lives in `PropertySetMap`, a sibling component to
/// `OccurrenceIdentity`; the geometry-evaluation pipeline never
/// queries it.
#[cfg(feature = "model-api")]
pub fn handle_bim_property_set_set(
    world: &mut World,
    element_id: u64,
    definition_id: &str,
    set_name: &str,
    property_name: &str,
    value: Value,
) -> Result<Value, String> {
    use crate::plugins::modeling::definition::DefinitionId;
    use crate::plugins::modeling::property_sets::{
        set_property_validated, PropertySetChangeKind, PropertySetChanged, PropertySetMap,
        PropertySetSchemaRegistry, PropertyValue,
    };
    use bevy::ecs::message::Messages;

    let entity = find_entity_by_element_id(world, ElementId(element_id))
        .ok_or_else(|| format!("element {element_id} not found"))?;
    let parsed_value: PropertyValue = serde_json::from_value(value).map_err(|e| {
        format!(
            "value must be a typed PropertyValue JSON ({{\"text\": ...}} / \
             {{\"number\": ...}} / etc.); got error: {e}"
        )
    })?;
    let def_id = DefinitionId(definition_id.to_string());

    // Ensure the entity has a PropertySetMap; insert empty if not.
    if world.get::<PropertySetMap>(entity).is_none() {
        world.entity_mut(entity).insert(PropertySetMap::default());
    }

    // Validate against the registered schema, then mutate.
    let prior = {
        let registry_clone: PropertySetSchemaRegistry = world
            .get_resource::<PropertySetSchemaRegistry>()
            .cloned()
            .unwrap_or_default();
        let mut map_view = world
            .get_mut::<PropertySetMap>(entity)
            .ok_or_else(|| "PropertySetMap component missing after insert".to_string())?;
        set_property_validated(
            &mut map_view,
            &registry_clone,
            &def_id,
            set_name,
            property_name,
            parsed_value,
        )?
    };

    // Emit PropertySetChanged message. The geometry pipeline does
    // not consume this message — only validation, export, and AI
    // inspection surfaces do.
    let kind = match &prior {
        Some(p) => PropertySetChangeKind::Updated { prior: p.clone() },
        None => PropertySetChangeKind::Created,
    };
    if let Some(mut messages) = world.get_resource_mut::<Messages<PropertySetChanged>>() {
        messages.write(PropertySetChanged {
            element_id: ElementId(element_id),
            set_name: set_name.to_string(),
            property_name: property_name.to_string(),
            kind,
        });
    }

    // No flush_model_api_write_pipeline call: per ADR-026 §1 the
    // write must NOT invalidate the mesh cache, and there is no
    // dirty marker to flush.

    Ok(prior
        .map(|v| serde_json::to_value(v).unwrap_or(Value::Null))
        .unwrap_or(Value::Null))
}

#[cfg(feature = "model-api")]
fn parse_exchange_system(
    system: &str,
) -> Result<crate::plugins::modeling::exchange_identity::ExchangeSystem, String> {
    use crate::plugins::modeling::exchange_identity::ExchangeSystem;
    let label = system.trim();
    if label.is_empty() {
        return Err("exchange system must be non-empty".to_string());
    }
    Ok(match label.to_ascii_lowercase().as_str() {
        "ifc" => ExchangeSystem::Ifc,
        "revit" => ExchangeSystem::Revit,
        "dwg" => ExchangeSystem::Dwg,
        "cobie" => ExchangeSystem::Cobie,
        _ => ExchangeSystem::Custom(label.to_string()),
    })
}

/// ADR-026 Phase 6b MCP handler: assign a stable BIM exchange id to an
/// entity if no id exists for that exchange system. Returns
/// `Value::Null` on success.
#[cfg(feature = "model-api")]
pub fn handle_bim_exchange_identity_assign(
    world: &mut World,
    element_id: u64,
    system: &str,
    exchange_id: &str,
) -> Result<Value, String> {
    use crate::plugins::modeling::exchange_identity::{ExchangeId, ExchangeIdentityMap};

    let exchange_id = exchange_id.trim();
    if exchange_id.is_empty() {
        return Err("exchange_id must be non-empty".to_string());
    }
    let system = parse_exchange_system(system)?;
    let entity = find_entity_by_element_id(world, ElementId(element_id))
        .ok_or_else(|| format!("element {element_id} not found"))?;
    if world.get::<ExchangeIdentityMap>(entity).is_none() {
        world
            .entity_mut(entity)
            .insert(ExchangeIdentityMap::empty());
    }
    let mut map = world
        .get_mut::<ExchangeIdentityMap>(entity)
        .ok_or_else(|| "ExchangeIdentityMap component missing after insert".to_string())?;
    map.assign_if_absent(system, ExchangeId::new(exchange_id))
        .map_err(|e| e.to_string())?;
    Ok(Value::Null)
}

/// ADR-026 Phase 6b MCP handler: read one BIM exchange id from an
/// entity. Returns the id string, or `Value::Null` if that system has
/// not been assigned.
#[cfg(feature = "model-api")]
pub fn handle_bim_exchange_identity_get(
    world: &mut World,
    element_id: u64,
    system: &str,
) -> Result<Value, String> {
    use crate::plugins::modeling::exchange_identity::ExchangeIdentityMap;

    let system = parse_exchange_system(system)?;
    let entity = find_entity_by_element_id(world, ElementId(element_id))
        .ok_or_else(|| format!("element {element_id} not found"))?;
    let Some(map) = world.get::<ExchangeIdentityMap>(entity) else {
        return Ok(Value::Null);
    };
    Ok(map
        .get(&system)
        .map(|id| Value::String(id.as_str().to_string()))
        .unwrap_or(Value::Null))
}

/// ADR-026 Phase 6b MCP handler: list all BIM exchange identities
/// assigned to an entity as a JSON object keyed by exchange system
/// label.
#[cfg(feature = "model-api")]
pub fn handle_bim_exchange_identity_list(
    world: &mut World,
    element_id: u64,
) -> Result<Value, String> {
    use crate::plugins::modeling::exchange_identity::ExchangeIdentityMap;

    let entity = find_entity_by_element_id(world, ElementId(element_id))
        .ok_or_else(|| format!("element {element_id} not found"))?;
    let Some(map) = world.get::<ExchangeIdentityMap>(entity) else {
        return Ok(serde_json::json!({}));
    };
    let mut entries: Vec<(&str, &str)> = map
        .iter()
        .map(|(system, exchange_id)| (system.as_label(), exchange_id.as_str()))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    let mut out = serde_json::Map::new();
    for (system, exchange_id) in entries {
        out.insert(system.to_string(), Value::String(exchange_id.to_string()));
    }
    Ok(Value::Object(out))
}

/// ADR-026 Phase 6f MCP handler: write a `VoidDeclaration` into a
/// Definition interface. Returns the prior declaration as JSON, or
/// `Value::Null` if no prior was declared.
#[cfg(feature = "model-api")]
pub fn handle_bim_void_declare_for_definition(
    world: &mut World,
    definition_id: &str,
    declaration: Value,
) -> Result<Value, String> {
    use crate::plugins::commands::enqueue_update_definition;
    use crate::plugins::modeling::definition::DefinitionId;
    use crate::plugins::modeling::void_declaration::VoidDeclaration;

    let parsed: VoidDeclaration = serde_json::from_value(declaration)
        .map_err(|e| format!("declaration must be a typed VoidDeclaration JSON: {e}"))?;
    let id = DefinitionId(definition_id.to_string());
    let before = world
        .definitions()
        .get(&id)
        .cloned()
        .ok_or_else(|| format!("Definition '{definition_id}' not found"))?;
    let prior = before.interface.void_declaration.clone();
    let mut after = before.clone();
    after.definition_version += 1;
    after.interface.void_declaration = Some(parsed);
    {
        let registry = world.definitions();
        registry.validate_definition(&after)?;
    }
    enqueue_update_definition(world, before, after);
    flush_model_api_write_pipeline(world);
    Ok(prior
        .map(|v| serde_json::to_value(v).unwrap_or(Value::Null))
        .unwrap_or(Value::Null))
}

/// ADR-026 Phase 6f MCP handler: plan an atomic void placement.
/// Returns a JSON object `{ opening_element, filling_link, opening_context }`.
#[cfg(feature = "model-api")]
pub fn handle_bim_void_plan_placement(
    world: &mut World,
    filling_definition: &str,
    host_element_id: u64,
    filling_element_id: u64,
) -> Result<Value, String> {
    use crate::plugins::identity::ElementIdAllocator;
    use crate::plugins::modeling::definition::DefinitionId;
    use crate::plugins::modeling::void_declaration::plan_void_placement;

    let definition_id = DefinitionId(filling_definition.to_string());
    let definition = world.definitions().effective_definition(&definition_id)?;
    let host = ElementId(host_element_id);
    let filling = ElementId(filling_element_id);
    ensure_entity_exists(world, host)?;
    ensure_entity_exists(world, filling)?;
    let next_opening_id = world.resource::<ElementIdAllocator>().next_id();
    let outcome = plan_void_placement(
        definition.interface.void_declaration.as_ref(),
        &definition_id,
        host,
        filling,
        next_opening_id,
    )
    .map_err(|e| e.to_string())?;
    Ok(serde_json::json!({
        "opening_element": outcome.opening_element.0,
        "filling_link": {
            "opening": outcome.filling_link.opening.0,
        },
        "opening_context": {
            "host": outcome.opening_context.host.0,
            "filling": outcome.opening_context.filling.map(|f| f.0),
        },
    }))
}

/// ADR-026 Phase 6g MCP handler: validate + insert a
/// `SpatialMembership` component on the child entity. Returns
/// `Value::Null` on success.
#[cfg(feature = "model-api")]
pub fn handle_bim_spatial_assign(
    world: &mut World,
    child_element_id: u64,
    container_element_id: u64,
    container_kind: &str,
) -> Result<Value, String> {
    use crate::plugins::modeling::spatial_container::{
        validate_assignment, SpatialContainerKind, SpatialContainerKindRegistry,
        SpatialContainmentGraph, SpatialMembership,
    };

    let child = ElementId(child_element_id);
    let container = ElementId(container_element_id);
    let child_entity = find_entity_by_element_id(world, child)
        .ok_or_else(|| format!("child {child_element_id} not found"))?;
    ensure_entity_exists(world, container)?;

    // Build the current containment graph from existing SpatialMembership
    // components.
    let mut graph = SpatialContainmentGraph::new();
    if let Some(mut q) = world.try_query::<(&ElementId, &SpatialMembership)>() {
        for (id, m) in q.iter(world) {
            graph.parent_of.insert(*id, m.container);
        }
    }
    let kinds = world
        .get_resource::<SpatialContainerKindRegistry>()
        .cloned()
        .unwrap_or_default();
    let kind = SpatialContainerKind::new(container_kind);
    validate_assignment(&graph, &kinds, &kind, child, container).map_err(|e| e.to_string())?;
    world
        .entity_mut(child_entity)
        .insert(SpatialMembership::in_container(container));
    Ok(Value::Null)
}

/// ADR-026 Phase 6g MCP handler: list the registered spatial
/// container kinds.
#[cfg(feature = "model-api")]
pub fn handle_bim_spatial_list_kind_registry(world: &mut World) -> Result<Value, String> {
    use crate::plugins::modeling::spatial_container::SpatialContainerKindRegistry;
    let kinds = world
        .get_resource::<SpatialContainerKindRegistry>()
        .map(|r| {
            let mut v: Vec<String> = r.kinds.iter().map(|k| k.as_str().to_string()).collect();
            v.sort();
            v
        })
        .unwrap_or_default();
    Ok(Value::Array(kinds.into_iter().map(Value::String).collect()))
}

#[cfg(feature = "model-api")]
fn handle_set_toolbar_layout(
    world: &mut World,
    updates: Vec<ToolbarLayoutUpdate>,
) -> Result<Vec<ToolbarDetails>, String> {
    let Some(registry) = world.get_resource::<ToolbarRegistry>().cloned() else {
        return Err("Toolbar registry is unavailable".to_string());
    };
    if world.get_resource::<ToolbarLayoutState>().is_none() {
        return Err("Toolbar layout state is unavailable".to_string());
    }

    world.resource_scope(|world, mut layout_state: Mut<ToolbarLayoutState>| {
        let mut doc_props = world.resource_mut::<DocumentProperties>();
        for update in &updates {
            if !registry
                .toolbars()
                .any(|descriptor| descriptor.id == update.toolbar_id)
            {
                return Err(format!("Unknown toolbar: {}", update.toolbar_id));
            }
            if update.toolbar_id == "core" && update.visible == Some(false) {
                return Err("The core toolbar cannot be hidden".to_string());
            }
            let dock = update.dock.as_deref().map(parse_toolbar_dock).transpose()?;
            update_toolbar_layout_entry(
                &mut layout_state,
                &mut doc_props,
                &update.toolbar_id,
                dock,
                update.order,
                update.visible,
            )?;
        }
        Ok::<(), String>(())
    })?;

    let layout_state = world.resource::<ToolbarLayoutState>();
    Ok(toolbar_details_from_resources(&registry, layout_state))
}

/// Document properties as served to agents. Serialization redacts credentials
/// at the serde boundary (`crate::secrets`), so this cannot disclose one.
#[cfg(feature = "model-api")]
fn handle_get_document_properties(world: &World) -> serde_json::Value {
    serde_json::to_value(world.resource::<DocumentProperties>()).unwrap_or_default()
}

#[cfg(feature = "model-api")]
fn handle_set_document_properties(
    world: &mut World,
    partial: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let current_json = serde_json::to_value(world.resource::<DocumentProperties>().clone())
        .map_err(|e| e.to_string())?;
    let merged = merge_json(current_json, partial);
    let updated: DocumentProperties = serde_json::from_value(merged).map_err(|e| e.to_string())?;
    world.insert_resource(updated.clone());
    serde_json::to_value(updated).map_err(|e| e.to_string())
}

#[cfg(feature = "model-api")]
fn parse_toolbar_dock(value: &str) -> Result<ToolbarDock, String> {
    ToolbarDock::from_str(value).ok_or_else(|| {
        format!("Invalid toolbar dock: {value}. Expected one of top, bottom, left, right, floating")
    })
}

#[cfg(feature = "model-api")]
fn merge_json(base: serde_json::Value, patch: serde_json::Value) -> serde_json::Value {
    match (base, patch) {
        (serde_json::Value::Object(mut base_map), serde_json::Value::Object(patch_map)) => {
            for (key, patch_value) in patch_map {
                let base_value = base_map.remove(&key).unwrap_or(serde_json::Value::Null);
                base_map.insert(key, merge_json(base_value, patch_value));
            }
            serde_json::Value::Object(base_map)
        }
        (_, patch) => patch,
    }
}

#[cfg(feature = "model-api")]
fn capture_snapshots_by_ids(
    world: &World,
    element_ids: &[u64],
) -> ApiResult<Vec<(ElementId, BoxedEntity)>> {
    if element_ids.is_empty() {
        return Err("No entities found for the given IDs".to_string());
    }

    let selected_ids = element_ids
        .iter()
        .copied()
        .map(ElementId)
        .collect::<std::collections::HashSet<_>>();

    let snapshots = element_ids
        .iter()
        .map(|element_id| {
            let element_id = ElementId(*element_id);
            let snapshot = capture_snapshot_by_id(world, element_id)?;
            Ok((element_id, snapshot))
        })
        .collect::<ApiResult<Vec<_>>>()?;

    Ok(snapshots
        .into_iter()
        .filter(|(_, snapshot)| {
            snapshot
                .transform_parent()
                .map(|parent_id| !selected_ids.contains(&parent_id))
                .unwrap_or(true)
        })
        .collect())
}

#[cfg(feature = "model-api")]
fn capture_snapshot_by_id(world: &World, element_id: ElementId) -> ApiResult<BoxedEntity> {
    capture_entity_snapshot(world, element_id)
        .ok_or_else(|| format!("Entity not found: {}", element_id.0))
}

#[cfg(feature = "model-api")]
fn ensure_entity_exists(world: &World, element_id: ElementId) -> ApiResult<()> {
    if capture_entity_snapshot(world, element_id).is_some() {
        Ok(())
    } else {
        Err(format!("Entity not found: {}", element_id.0))
    }
}

#[cfg(feature = "model-api")]
fn ensure_user_editable_entity(
    world: &World,
    element_id: ElementId,
    operation: &str,
) -> ApiResult<()> {
    ensure_entity_exists(world, element_id)?;
    if let Some((instance_root_id, source_id)) =
        crate::plugins::modeling::linked_model::linked_model_source_owner(world, element_id)
    {
        if element_id != instance_root_id {
            return Err(format!(
                "Entity {} is source-owned linked-model content (source id {}) and cannot be {operation} directly; edit source document or transform linked instance root {} instead",
                element_id.0, source_id.0, instance_root_id.0
            ));
        }
    }
    let Some(entity) = find_entity_by_element_id_readonly(world, element_id) else {
        return Err(format!("Entity not found: {}", element_id.0));
    };
    if world
        .resource::<CapabilityRegistry>()
        .is_user_facing_entity(world, entity)
    {
        Ok(())
    } else {
        Err(format!(
            "Entity {} is an internal wall opening proxy and cannot be {operation}; edit the host wall or owning occurrence instead",
            element_id.0
        ))
    }
}

// PP70/PP71/PP72 refinement handlers operate on any entity carrying an
// `ElementId`, whether or not a factory is registered for it (e.g. foundation
// entities registered as descriptor-driven recipes without a bespoke factory).
#[cfg(feature = "model-api")]
fn ensure_refinable_entity_exists(world: &World, element_id: ElementId) -> ApiResult<()> {
    let mut q = world.try_query::<&ElementId>().unwrap();
    if q.iter(world).any(|id| *id == element_id) {
        Ok(())
    } else {
        Err(format!("Entity not found: {}", element_id.0))
    }
}

/// World-space translation for a transform request, read in the authoring frame.
///
/// A free `[x, y, z]` delta is authored in whatever frame the client is drawing
/// in, exactly like an unconstrained viewport drag: inside Drafting that is the
/// active Draft plane, so `[2, 0, 0]` runs along the plane's tangent and
/// `[0, 1, 0]` lifts out of the sheet. An explicit `axis` stays a world axis,
/// matching the viewport's X/Y/Z constraints. Outside Drafting the frame is the
/// identity and this is the long-standing world-space behaviour.
#[cfg(feature = "model-api")]
pub(crate) fn transform_move_delta(
    request: &TransformToolRequest,
    authoring: &GroupFrame,
) -> ApiResult<Vec3> {
    Ok(match parse_axis(request.axis.as_deref())? {
        Some(axis) => axis.unit_vector() * scalar_from_value(&request.value)?,
        None => authoring_delta_to_world(authoring, vec3_from_value(&request.value)?),
    })
}

/// Rotation for a transform request, read in the authoring frame.
///
/// An unconstrained rotation turns about the drawing plane's view-facing
/// normal, which is the authoring frame's local `+Y` — the same axis the
/// viewport's unconstrained rotate gesture uses. That reduces to
/// [`Quat::from_rotation_y`] outside Drafting and on a plan Draft.
#[cfg(feature = "model-api")]
pub(crate) fn transform_rotation(
    request: &TransformToolRequest,
    authoring: &GroupFrame,
) -> ApiResult<Quat> {
    let radians = scalar_from_value(&request.value)?.to_radians();
    Ok(match parse_axis(request.axis.as_deref())? {
        Some(AxisName::X) => Quat::from_rotation_x(radians),
        Some(AxisName::Y) => Quat::from_rotation_y(radians),
        Some(AxisName::Z) => Quat::from_rotation_z(radians),
        _ => Quat::from_axis_angle(authoring_rotation_axis(authoring), radians),
    })
}

#[cfg(feature = "model-api")]
fn apply_transform_request(
    snapshots: &[(ElementId, BoxedEntity)],
    request: &TransformToolRequest,
    authoring: &GroupFrame,
) -> ApiResult<Vec<BoxedEntity>> {
    let axis = parse_axis(request.axis.as_deref())?;
    match normalized_transform_operation(&request.operation).as_str() {
        "move" => {
            let delta = transform_move_delta(request, authoring)?;
            Ok(snapshots
                .iter()
                .map(|(_, snapshot)| snapshot.translate_by(delta))
                .collect())
        }
        "rotate" => {
            let rotation = transform_rotation(request, authoring)?;
            match request.pivot {
                // Rotate rigidly about an explicit pivot so a multi-element
                // selection orients in place. rotate_by rotates the centre about
                // the world origin and accumulates orientation; translate the
                // post-rotation centre to its rotated-about-pivot target.
                Some(p) => {
                    let pivot = Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32);
                    Ok(snapshots
                        .iter()
                        .map(|(_, snapshot)| {
                            let c = snapshot.center();
                            let target = pivot + rotation * (c - pivot);
                            let rotated = snapshot.rotate_by(rotation);
                            rotated.translate_by(target - rotated.center())
                        })
                        .collect())
                }
                None => Ok(snapshots
                    .iter()
                    .map(|(_, snapshot)| snapshot.rotate_by(rotation))
                    .collect()),
            }
        }
        "scale" => {
            let center = snapshots
                .iter()
                .map(|(_, snapshot)| snapshot.center())
                .fold(Vec3::ZERO, |sum, center| sum + center)
                / snapshots.len() as f32;
            let factor_value = scalar_from_value(&request.value)?;
            let factor = match axis {
                Some(AxisName::X) => Vec3::new(factor_value, 1.0, 1.0),
                Some(AxisName::Y) => Vec3::new(1.0, factor_value, 1.0),
                Some(AxisName::Z) => Vec3::new(1.0, 1.0, factor_value),
                None => Vec3::splat(factor_value),
            };
            Ok(snapshots
                .iter()
                .map(|(_, snapshot)| snapshot.scale_by(factor, center))
                .collect())
        }
        operation => Err(format!(
            "Invalid transform operation '{operation}'. Valid operations: move, rotate, scale"
        )),
    }
}

#[cfg(feature = "model-api")]
fn normalized_transform_operation(operation: &str) -> String {
    match operation.trim().to_ascii_lowercase().as_str() {
        // MCP placement objects use `translate`, so accept the natural synonym
        // here rather than making agents discover it through failed calls.
        "translate" => "move".to_string(),
        other => other.to_string(),
    }
}

#[cfg(feature = "model-api")]
fn placement_has_effect(placement: &InstantiateRecipePlacement) -> bool {
    placement.translate.iter().any(|v| v.abs() > 1e-9)
        || placement.rotate_euler_deg.iter().any(|v| v.abs() > 1e-9)
}

#[cfg(feature = "model-api")]
fn apply_instantiate_recipe_placement(
    world: &mut World,
    root: ElementId,
    created_element_ids: &[u64],
    anchor_centre: [f64; 3],
    placement: &InstantiateRecipePlacement,
) -> ApiResult<()> {
    let mut ids = Vec::with_capacity(created_element_ids.len() + 1);
    ids.push(root.0);
    ids.extend(created_element_ids.iter().copied());

    if !placement_has_effect(placement) {
        return Ok(());
    }

    let rot = placement.rotate_euler_deg;
    let q = Quat::from_euler(
        EulerRot::XYZ,
        (rot[0] as f32).to_radians(),
        (rot[1] as f32).to_radians(),
        (rot[2] as f32).to_radians(),
    );
    let pivot = Vec3::new(
        anchor_centre[0] as f32,
        anchor_centre[1] as f32,
        anchor_centre[2] as f32,
    );
    let translate = Vec3::new(
        placement.translate[0] as f32,
        placement.translate[1] as f32,
        placement.translate[2] as f32,
    );

    let mut before = Vec::new();
    let mut after = Vec::new();
    for id in ids {
        if let Ok(snap) = capture_snapshot_by_id(world, ElementId(id)) {
            let c = snap.center();
            let target = pivot + q * (c - pivot) + translate;
            let rotated = snap.rotate_by(q);
            let moved = rotated.translate_by(target - rotated.center());
            before.push(snap);
            after.push(moved);
        }
    }

    if !before.is_empty() {
        send_event(
            world,
            ApplyEntityChangesCommand {
                label: "recipe placement transform",
                before,
                after,
            },
        );
    }
    Ok(())
}

/// Transform a whole group as a rigid body (ADR-058): rigidly move/rotate every
/// leaf member, and update the local frame of the group and any nested subgroup,
/// so the assembly keeps its internal rectified authoring space. Returns
/// (before, after) snapshots for the command/history pipeline.
#[cfg(feature = "model-api")]
fn transform_group_as_unit(
    world: &World,
    group_id: ElementId,
    request: &TransformToolRequest,
    authoring: &GroupFrame,
) -> ApiResult<(Vec<BoxedEntity>, Vec<BoxedEntity>)> {
    let frame = group_frame(world, group_id).unwrap_or_default();
    let all_member_ids = collect_group_members_recursive(world, group_id);

    // Effective pivot: explicit request pivot > the group's frame origin >
    // the group's aggregate bounds centre.
    let pivot = match request.pivot {
        Some(p) => Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32),
        None if !frame.is_identity() => frame.translation,
        None => compute_group_bounds_from_world(world, &[group_id])
            .map(|b| b.center())
            .unwrap_or(Vec3::ZERO),
    };

    // Leaf members get the rigid transform; reuse apply_transform_request with the
    // pivot filled in so the rigid-rotate math is shared (DRY) with multi-select.
    let leaf_ids: Vec<u64> = all_member_ids
        .iter()
        .filter(|id| !is_group(world, **id))
        .map(|id| id.0)
        .collect();
    let mut pivoted = request.clone();
    pivoted.pivot = Some([pivot.x as f64, pivot.y as f64, pivot.z as f64]);
    let leaf_snaps = capture_snapshots_by_ids(world, &leaf_ids)?;
    use crate::plugins::transform::{rigid_after, TransformMotion};
    let motion = match normalized_transform_operation(&request.operation).as_str() {
        "move" => Some(TransformMotion::Move(transform_move_delta(
            request, authoring,
        )?)),
        "rotate" => Some(TransformMotion::Rotate(transform_rotation(
            request, authoring,
        )?)),
        _ => None,
    };
    let leaf_after = match motion {
        Some(motion) => rigid_after(leaf_snaps.iter().map(|(_, s)| s), motion, pivot),
        None => apply_transform_request(&leaf_snaps, &pivoted, authoring)?,
    };

    let mut before: Vec<BoxedEntity> = leaf_snaps.into_iter().map(|(_, s)| s).collect();
    let mut after: Vec<BoxedEntity> = leaf_after;

    // Update this group's frame and every nested subgroup's frame, rigidly.
    let mut group_targets = vec![group_id];
    group_targets.extend(
        all_member_ids
            .iter()
            .copied()
            .filter(|id| is_group(world, *id)),
    );
    for gid in group_targets {
        let old = group_frame(world, gid).unwrap_or_default();
        let new = transform_group_frame(&old, request, pivot, authoring)?;
        if let Some((b, a)) = group_frame_change_snapshots(world, gid, new) {
            before.push(b);
            after.push(a);
        }
    }
    Ok((before, after))
}

/// Apply a transform request rigidly to a group's local frame.
#[cfg(feature = "model-api")]
fn transform_group_frame(
    old: &GroupFrame,
    request: &TransformToolRequest,
    pivot: Vec3,
    authoring: &GroupFrame,
) -> ApiResult<GroupFrame> {
    // Reject a malformed axis for every operation, including the scale branch
    // below, which does not otherwise consult it.
    parse_axis(request.axis.as_deref())?;
    match normalized_transform_operation(&request.operation).as_str() {
        "move" => Ok(old.translated(transform_move_delta(request, authoring)?)),
        // The same rigid frame math the snapshots use: rotation about the
        // pivot is a rotation about the origin conjugated by the pivot shift.
        "rotate" => {
            let rotation = transform_rotation(request, authoring)?;
            Ok(old.translated(-pivot).rotated(rotation).translated(pivot))
        }
        // Assembly scale repositions members but leaves the authoring frame's
        // orientation/origin unchanged.
        "scale" => Ok(*old),
        operation => Err(format!(
            "Invalid transform operation '{operation}'. Valid operations: move, rotate, scale"
        )),
    }
}

#[cfg(feature = "model-api")]
#[derive(Clone, Copy)]
enum AxisName {
    X,
    Y,
    Z,
}

#[cfg(feature = "model-api")]
impl AxisName {
    fn unit_vector(self) -> Vec3 {
        match self {
            Self::X => Vec3::X,
            Self::Y => Vec3::Y,
            Self::Z => Vec3::Z,
        }
    }
}

#[cfg(feature = "model-api")]
fn parse_axis(axis: Option<&str>) -> ApiResult<Option<AxisName>> {
    match axis.map(|axis| axis.to_ascii_uppercase()) {
        None => Ok(None),
        Some(axis) if axis == "X" => Ok(Some(AxisName::X)),
        Some(axis) if axis == "Y" => Ok(Some(AxisName::Y)),
        Some(axis) if axis == "Z" => Ok(Some(AxisName::Z)),
        Some(axis) => Err(format!("Invalid axis '{axis}'. Valid axes: X, Y, Z")),
    }
}

#[cfg(feature = "model-api")]
fn scalar_from_value(value: &Value) -> ApiResult<f32> {
    value
        .as_f64()
        .map(|value| value as f32)
        .ok_or_else(|| "Expected a numeric value".to_string())
}

#[cfg(feature = "model-api")]
fn vec3_from_value(value: &Value) -> ApiResult<Vec3> {
    if let Some(array) = value.as_array() {
        if array.len() == 3 {
            return Ok(Vec3::new(
                scalar_from_value(&array[0])?,
                scalar_from_value(&array[1])?,
                scalar_from_value(&array[2])?,
            ));
        }
    }
    if let Some(object) = value.as_object() {
        return Ok(Vec3::new(
            required_f32(object, "x")?,
            required_f32(object, "y")?,
            required_f32(object, "z")?,
        ));
    }
    Err("Expected a Vec3 as [x, y, z] or {\"x\": ..., \"y\": ..., \"z\": ...}".to_string())
}

#[cfg(feature = "model-api")]
fn required_string<'a>(
    object: &'a serde_json::Map<String, Value>,
    field: &str,
) -> ApiResult<&'a str> {
    object
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Missing or invalid string field '{field}'"))
}

#[cfg(feature = "model-api")]
fn required_f32(object: &serde_json::Map<String, Value>, field: &str) -> ApiResult<f32> {
    object
        .get(field)
        .map(scalar_from_value)
        .transpose()?
        .ok_or_else(|| format!("Missing or invalid numeric field '{field}'"))
}

#[cfg(feature = "model-api")]
fn send_event<E: Message>(world: &mut World, event: E) {
    world.resource_mut::<Messages<E>>().write(event);
}

// ---------------------------------------------------------------------------
// Refinement handlers (PP70)
// ---------------------------------------------------------------------------

#[cfg(feature = "model-api")]
fn handle_get_refinement_state(world: &World, element_id: u64) -> ApiResult<RefinementStateInfo> {
    use crate::plugins::refinement::RefinementStateComponent;

    let eid = ElementId(element_id);
    ensure_refinable_entity_exists(world, eid)?;

    let state = {
        let mut q = world.try_query::<(EntityRef,)>().unwrap();
        q.iter(world)
            .find_map(|(entity_ref,)| {
                if entity_ref.get::<ElementId>().copied() != Some(eid) {
                    return None;
                }
                Some(
                    entity_ref
                        .get::<RefinementStateComponent>()
                        .map(|c| c.state)
                        .unwrap_or_default(),
                )
            })
            .unwrap_or_default()
    };

    Ok(RefinementStateInfo {
        element_id,
        state: state.as_str().to_string(),
    })
}

#[cfg(feature = "model-api")]
fn handle_get_setting_out_contract(
    world: &World,
    element_id: u64,
) -> ApiResult<SettingOutContractInfo> {
    ensure_refinable_entity_exists(world, ElementId(element_id))?;
    let entity = find_entity_by_element_id_readonly(world, ElementId(element_id))
        .ok_or_else(|| format!("Entity {element_id} not found"))?;
    let contract = world
        .get::<crate::plugins::refinement::SettingOutContract>(entity)
        .cloned()
        .ok_or_else(|| format!("Entity {element_id} has no SettingOutContract"))?;
    Ok(SettingOutContractInfo {
        element_id,
        contract,
    })
}

#[cfg(feature = "model-api")]
fn handle_set_setting_out_contract(
    world: &mut World,
    request: SetSettingOutContractRequest,
) -> ApiResult<SettingOutContractInfo> {
    ensure_refinable_entity_exists(world, ElementId(request.element_id))?;
    request.contract.validate()?;
    let entity = find_entity_by_element_id_readonly(world, ElementId(request.element_id))
        .ok_or_else(|| format!("Entity {} not found", request.element_id))?;
    if let Some(existing) = world.get::<crate::plugins::refinement::SettingOutContract>(entity) {
        if request.contract.revision <= existing.revision {
            return Err(format!(
                "stale SettingOutContract revision {}: entity {} is already at revision {}; submit a newer revision",
                request.contract.revision, request.element_id, existing.revision
            ));
        }
    }
    let before = crate::plugins::refinement::SettingOutContractSnapshot::capture(
        world,
        entity,
        ElementId(request.element_id),
    );
    world.entity_mut(entity).insert(request.contract.clone());
    let after = crate::plugins::refinement::SettingOutContractSnapshot::capture(
        world,
        entity,
        ElementId(request.element_id),
    );
    send_event(
        world,
        BeginCommandGroup {
            label: "Set Setting-Out Contract",
        },
    );
    send_event(
        world,
        ApplyEntityChangesCommand {
            label: "Set Setting-Out Contract",
            before: vec![before.into()],
            after: vec![after.into()],
        },
    );
    send_event(world, EndCommandGroup);
    flush_model_api_write_pipeline(world);
    Ok(SettingOutContractInfo {
        element_id: request.element_id,
        contract: request.contract,
    })
}

#[cfg(feature = "model-api")]
fn handle_get_obligations(world: &World, element_id: u64) -> ApiResult<Vec<ObligationInfo>> {
    use crate::plugins::refinement::{ObligationSet, ObligationStatus};

    let eid = ElementId(element_id);
    ensure_refinable_entity_exists(world, eid)?;

    let mut q = world.try_query::<(EntityRef,)>().unwrap();
    let entry = q.iter(world).find_map(|(entity_ref,)| {
        if entity_ref.get::<ElementId>().copied() != Some(eid) {
            return None;
        }
        let set = entity_ref.get::<ObligationSet>()?;
        Some(
            set.entries
                .iter()
                .map(|o| ObligationInfo {
                    id: o.id.0.clone(),
                    role: o.role.0.clone(),
                    required_by_state: o.required_by_state.as_str().to_string(),
                    status: match &o.status {
                        ObligationStatus::Unresolved => "Unresolved".to_string(),
                        ObligationStatus::SatisfiedBy(id) => format!("SatisfiedBy:{id}"),
                        ObligationStatus::Deferred(reason) => format!("Deferred:{reason}"),
                        ObligationStatus::Waived(rationale) => format!("Waived:{rationale}"),
                    },
                })
                .collect::<Vec<_>>(),
        )
    });

    Ok(entry.unwrap_or_default())
}

/// Change 2 — `resolve_obligation` world handler.
///
/// Locates the entity's `ObligationSet`, finds the obligation by id, validates
/// the resolution (e.g. the `SatisfiedBy` child must exist), applies it, and
/// records the mutation through the command/history pipeline so it is undoable.
#[cfg(feature = "model-api")]
pub fn handle_resolve_obligation(
    world: &mut World,
    request: ResolveObligationRequest,
) -> ApiResult<ResolveObligationResult> {
    use crate::plugins::commands::{ApplyEntityChangesCommand, BeginCommandGroup, EndCommandGroup};
    use crate::plugins::refinement::{ObligationSet, ObligationStatus};

    let eid = ElementId(request.element_id);
    ensure_refinable_entity_exists(world, eid)?;

    // Locate the entity.
    let entity = {
        let mut q = world.try_query::<(Entity, &ElementId)>().unwrap();
        q.iter(world)
            .find(|(_, id)| **id == eid)
            .map(|(entity, _)| entity)
            .ok_or_else(|| format!("Entity {} not found", request.element_id))?
    };

    // Validate: entity must have an ObligationSet.
    if world.get::<ObligationSet>(entity).is_none() {
        return Err(format!(
            "Entity {} has no ObligationSet; promote it to a refinement state that \
             materialises class obligations before resolving them",
            request.element_id
        ));
    }

    // For SatisfiedBy: validate the child entity exists.
    if let ObligationResolution::SatisfiedBy {
        element_id: child_id,
    } = &request.resolution
    {
        let child_eid = ElementId(*child_id);
        let child_exists = {
            let mut q = world.try_query::<(&ElementId,)>().unwrap();
            q.iter(world).any(|(id,)| *id == child_eid)
        };
        if !child_exists {
            return Err(format!(
                "Child entity {} not found; cannot record SatisfiedBy resolution",
                child_id
            ));
        }
    }

    // Snapshot the obligation set BEFORE the mutation for history.
    use crate::plugins::refinement::ObligationSetSnapshot;
    let before_snap = ObligationSetSnapshot::capture(world, entity, request.element_id);

    // Apply the resolution.
    let new_status = {
        let mut set = world.get_mut::<ObligationSet>(entity).ok_or_else(|| {
            format!(
                "ObligationSet disappeared for entity {}",
                request.element_id
            )
        })?;

        let obligation = set
            .entries
            .iter_mut()
            .find(|o| o.id.0 == request.obligation_id)
            .ok_or_else(|| {
                format!(
                    "Obligation '{}' not found on entity {}",
                    request.obligation_id, request.element_id
                )
            })?;

        obligation.status = match &request.resolution {
            ObligationResolution::SatisfiedBy {
                element_id: child_id,
            } => ObligationStatus::SatisfiedBy(*child_id),
            ObligationResolution::Deferred { reason } => ObligationStatus::Deferred(reason.clone()),
            ObligationResolution::Waived { rationale } => {
                ObligationStatus::Waived(rationale.clone())
            }
        };

        match &obligation.status {
            ObligationStatus::SatisfiedBy(id) => format!("SatisfiedBy:{id}"),
            ObligationStatus::Deferred(r) => format!("Deferred:{r}"),
            ObligationStatus::Waived(r) => format!("Waived:{r}"),
            ObligationStatus::Unresolved => "Unresolved".into(),
        }
    };

    // Snapshot AFTER the mutation and record through the history pipeline.
    let after_snap = ObligationSetSnapshot::capture(world, entity, request.element_id);

    world
        .resource_mut::<Messages<BeginCommandGroup>>()
        .write(BeginCommandGroup {
            label: "Resolve Obligation",
        });
    world
        .resource_mut::<Messages<ApplyEntityChangesCommand>>()
        .write(ApplyEntityChangesCommand {
            label: "Resolve Obligation",
            before: vec![before_snap.into()],
            after: vec![after_snap.into()],
        });
    world
        .resource_mut::<Messages<EndCommandGroup>>()
        .write(EndCommandGroup);

    // Build the result with the full updated obligation set.
    let obligations = world
        .get::<ObligationSet>(entity)
        .map(|set| set.entries.iter().map(obligation_to_info).collect())
        .unwrap_or_default();

    Ok(ResolveObligationResult {
        element_id: request.element_id,
        obligation_id: request.obligation_id,
        new_status,
        obligations,
    })
}

#[cfg(feature = "model-api")]
fn handle_get_authoring_provenance(
    world: &World,
    element_id: u64,
) -> ApiResult<AuthoringProvenanceInfo> {
    use crate::plugins::refinement::{AuthoringMode, AuthoringProvenance};

    let eid = ElementId(element_id);
    ensure_refinable_entity_exists(world, eid)?;

    let mut q = world.try_query::<(EntityRef,)>().unwrap();
    let entry = q
        .iter(world)
        .find_map(|(entity_ref,)| {
            if entity_ref.get::<ElementId>().copied() != Some(eid) {
                return None;
            }
            let prov = entity_ref.get::<AuthoringProvenance>()?;
            let mode_str = match &prov.mode {
                AuthoringMode::Freeform => "Freeform".to_string(),
                AuthoringMode::ViaRecipe(id) => format!("ViaRecipe:{}", id.0),
                AuthoringMode::Imported(src) => format!("Imported:{}", src.0),
                AuthoringMode::Refined(parent_id) => format!("Refined:{parent_id}"),
            };
            Some(AuthoringProvenanceInfo {
                element_id,
                mode: mode_str,
                rationale: prov.rationale.clone(),
                knowledge_revision: prov.knowledge_revision.clone(),
            })
        })
        .unwrap_or_else(|| AuthoringProvenanceInfo {
            element_id,
            mode: "Unrecorded".to_string(),
            rationale: None,
            knowledge_revision: None,
        });

    Ok(entry)
}

#[cfg(feature = "model-api")]
pub fn handle_get_claim_grounding(
    world: &World,
    element_id: u64,
    path_filter: Option<String>,
) -> ApiResult<Vec<ClaimGroundingEntry>> {
    use crate::capability_registry::{effective_promotion_critical_paths, ElementClassAssignment};
    use crate::plugins::refinement::{ClaimGrounding, RefinementStateComponent};

    let eid = ElementId(element_id);
    ensure_refinable_entity_exists(world, eid)?;

    // Compute the effective promotion-critical paths for this entity (PP71).
    // If no class assignment exists, falls back to an empty set (PP70 behaviour).
    let critical_paths: std::collections::HashSet<String> = {
        let mut q = world.try_query::<(EntityRef,)>().unwrap();
        q.iter(world)
            .find_map(|(entity_ref,)| {
                if entity_ref.get::<ElementId>().copied() != Some(eid) {
                    return None;
                }
                let assignment = entity_ref.get::<ElementClassAssignment>()?;
                let state = entity_ref
                    .get::<RefinementStateComponent>()
                    .map(|c| c.state)
                    .unwrap_or_default();
                let registry = world.get_resource::<CapabilityRegistry>()?;
                let class_desc = registry.element_class_descriptor(&assignment.element_class)?;
                let recipe_desc = crate::capability_registry::element_refinement(
                    world,
                    entity_ref.id(),
                    assignment.active_recipe.as_ref(),
                );
                let paths = effective_promotion_critical_paths(class_desc, recipe_desc, state);
                Some(paths.into_iter().map(|p| p.0).collect())
            })
            .unwrap_or_default()
    };

    let mut q = world.try_query::<(EntityRef,)>().unwrap();
    let entries = q
        .iter(world)
        .find_map(|(entity_ref,)| {
            if entity_ref.get::<ElementId>().copied() != Some(eid) {
                return None;
            }
            let grounding = entity_ref.get::<ClaimGrounding>()?;
            let iter = grounding.claims.iter().filter_map(|(path, record)| {
                if let Some(ref filter) = path_filter {
                    if &path.0 != filter {
                        return None;
                    }
                }
                let grounding_json = serde_json::to_value(&record.grounding).unwrap_or_default();
                let is_promotion_critical = critical_paths.contains(&path.0);
                Some(ClaimGroundingEntry {
                    path: path.0.clone(),
                    grounding: grounding_json,
                    set_at: record.set_at,
                    set_by: record.set_by.as_ref().map(|a| a.0.clone()),
                    is_promotion_critical,
                })
            });
            Some(iter.collect::<Vec<_>>())
        })
        .unwrap_or_default();

    Ok(entries)
}

#[cfg(feature = "model-api")]
pub fn handle_promote_refinement(
    world: &mut World,
    element_id: u64,
    target_state_str: String,
    recipe_id: Option<String>,
    overrides: serde_json::Value,
) -> ApiResult<PromoteRefinementResult> {
    promote_refinement_structured(world, element_id, target_state_str, recipe_id, overrides)
        .map_err(|e| e.to_string())
}

/// Every `ElementId` currently present in the world. Snapshotted before and
/// after recipe execution to attribute created elements to the call.
#[cfg(feature = "model-api")]
fn collect_element_ids(world: &mut World) -> std::collections::HashSet<u64> {
    // Register the component so the query can be built even on a world where
    // no ElementId entity has been spawned yet.
    world.register_component::<ElementId>();
    let mut q = world.try_query::<(&ElementId,)>().unwrap();
    q.iter(world).map(|(id,)| id.0).collect()
}

/// Like [`handle_promote_refinement`] but preserves the structured
/// [`PromoteError`] so `instantiate_recipe` can distinguish a recoverable
/// obligation-gate block from a real failure.
///
/// A gate block AFTER recipe execution produced side effects (script steps ran
/// or elements were created) returns `Ok` with `promotion_blocked` set and the
/// created element ids: the geometry is valid and persists; only the
/// refinement claim failed. A bare error here read as "nothing happened" and a
/// blind retry duplicated geometry. A gate block with no side effects remains
/// an error, preserving plain promote semantics.
#[cfg(feature = "model-api")]
fn promote_refinement_structured(
    world: &mut World,
    element_id: u64,
    target_state_str: String,
    recipe_id: Option<String>,
    overrides: serde_json::Value,
) -> Result<PromoteRefinementResult, crate::plugins::refinement::PromoteError> {
    use crate::plugins::refinement::PromoteError;
    if crate::plugins::commands::has_pending_command_events(world) {
        return Err(PromoteError::Other(
            "Pending user command events must finish before promotion".into(),
        ));
    }
    let transaction =
        crate::plugins::history::HistoryTransaction::begin(world).map_err(PromoteError::Other)?;
    let run = |world: &mut World| {
        let result = promote_refinement_in_transaction(
            world,
            element_id,
            target_state_str,
            recipe_id.clone(),
            overrides,
        );
        flush_model_api_write_pipeline(world);
        result
    };
    let result = match recipe_id.clone() {
        Some(recipe_id) => crate::plugins::drafting::with_creation_origin(
            world,
            crate::plugins::drafting::CreationOrigin::CuratedRecipe { recipe_id },
            run,
        ),
        None => run(world),
    };
    // An obligation block deliberately retains discoverable obligations and any
    // explicitly reported partial result. Other failures roll back all effects.
    let retain =
        result.is_ok() || matches!(&result, Err(PromoteError::ObligationsUnsatisfied { .. }));
    transaction.finish_named(world, retain, "Promote refinement");
    result
}

#[cfg(feature = "model-api")]
fn promote_refinement_in_transaction(
    world: &mut World,
    element_id: u64,
    target_state_str: String,
    recipe_id: Option<String>,
    overrides: serde_json::Value,
) -> Result<PromoteRefinementResult, crate::plugins::refinement::PromoteError> {
    use crate::plugins::refinement::{
        apply_promote_refinement_with_links, ClaimPath, PromoteError, PromoteRefinementRequest,
        RecipeId, RefinementState, RefinementStateComponent,
    };

    let transaction_history_depth = world
        .get_resource::<crate::plugins::history::History>()
        .map(crate::plugins::history::History::undo_stack_len)
        .unwrap_or_default();
    let target_state = RefinementState::from_str(&target_state_str)
        .ok_or_else(|| format!("Unknown refinement state: '{target_state_str}'"))?;

    let eid = ElementId(element_id);
    ensure_refinable_entity_exists(world, eid)?;
    let entity = find_entity_by_element_id_readonly(world, eid)
        .ok_or_else(|| format!("Entity {element_id} not found"))?;
    let setting_out_evaluation = world
        .get::<crate::capability_registry::ElementClassAssignment>(entity)
        .filter(|assignment| setting_out_policy_applies(world, entity, &assignment.element_class.0))
        .map(|assignment| {
            evaluate_setting_out(world, entity, eid, &assignment.element_class.0, &overrides)
        });
    if setting_out_evaluation.as_ref().is_some_and(|evaluation| {
        matches!(
            evaluation.resolution.source,
            crate::plugins::refinement::SettingOutThicknessSource::CorpusGap
        )
    }) {
        ensure_setting_out_thickness_corpus_gap(world, element_id)?;
        return Err(crate::plugins::refinement::PromoteError::Other(
            "Cannot promote under-specified element: a durable CorpusGap was recorded because no explicit SettingOutContract, authored stack/physical thickness, or evidence-backed thickness prior exists".to_string(),
        ));
    }
    if let Some(impact) = setting_out_evaluation
        .as_ref()
        .and_then(|evaluation| evaluation.impact.as_ref())
        .filter(|impact| impact.accepted_choice.is_none())
    {
        return Err(crate::plugins::refinement::PromoteError::Other(format!(
            "DimensionImpact requires explicit acceptance before recipe execution: {:.1} mm stack exceeds {:.1} mm reservation by {:.1} mm; choose dimension_impact_choice preserve_exterior_envelope, preserve_interior_clear, or preserve_governing_grid",
            impact.required_thickness_mm, impact.reserved_thickness_mm, impact.excess_mm
        )));
    }
    let resolved_setting_out_contract =
        setting_out_evaluation.and_then(|evaluation| evaluation.resolved_contract);
    let before_ids = collect_element_ids(world);

    // If the recipe_id matches a body in the RecipeArtifactRegistry, execute it
    // now before delegating to apply_promote_refinement for the state-machine
    // update. Draft-only recipes (RecipeDraftRegistry only) are not executable
    // — they must be installed via install_recipe_from_session_export first.
    //
    // Three body cases:
    //   AuthoringScript → replay via replay_with_lookup; capture step count.
    //   NativeFnRef with fn registered → no-op here; apply_promote_refinement
    //     invokes the generate fn from CapabilityRegistry.
    //   NativeFnRef with fn NOT registered → hard error (not a silent no-op);
    //     the recipe path is broken; caller must request_corpus_expansion.
    let mut script_steps_run: usize = 0;
    let mut declared_links = Vec::new();
    if let Some(recipe_id) = recipe_id.as_deref() {
        // Fetch the installed artifact, capturing body kind + script + state
        // support in one immutable borrow so we can use `&mut world` after.
        #[derive(Clone)]
        enum ArtifactBody {
            Script(crate::curation::authoring_script::AuthoringScript),
            NativeResolvable,
            NativeUnresolvable { fn_id: String },
        }

        let artifact_lookup: Option<(
            Vec<crate::plugins::refinement::RefinementState>,
            ArtifactBody,
        )> = {
            let fid = crate::capability_registry::RecipeFamilyId(recipe_id.to_string());
            world
                .get_resource::<crate::curation::RecipeArtifactRegistry>()
                .and_then(|reg| reg.get_by_family(&fid))
                .map(|artifact| {
                    let supported = artifact.supported_refinement_states.clone();
                    let body = match &artifact.body {
                        crate::curation::recipes::RecipeBody::AuthoringScript { script } => {
                            ArtifactBody::Script(script.clone())
                        }
                        crate::curation::recipes::RecipeBody::NativeFnRef { fn_id, .. } => {
                            // Check whether the generate fn is actually registered.
                            let has_fn = world
                                .get_resource::<crate::capability_registry::CapabilityRegistry>()
                                .and_then(|reg| reg.recipe_family_descriptor(&fid))
                                .is_some();
                            if has_fn {
                                ArtifactBody::NativeResolvable
                            } else {
                                ArtifactBody::NativeUnresolvable {
                                    fn_id: fn_id.0.clone(),
                                }
                            }
                        }
                    };
                    (supported, body)
                })
        };

        match artifact_lookup {
            Some((supported, body)) => {
                // Enforcement teeth (ADR-042 substrate contract): a recipe that
                // explicitly declares which refinement states it supports MUST NOT
                // be used to reach a state outside that set.
                if !supported.is_empty() && !supported.contains(&target_state) {
                    let supported_labels: Vec<&str> =
                        supported.iter().map(|s| s.as_str()).collect();
                    return Err(PromoteError::Other(format!(
                        "recipe '{recipe_id}' supports only refinement state(s) [{}] and cannot \
                         produce '{}'. This recipe is capped at that level (e.g. a covering-only \
                         shell with no structural framing is Schematic-max under the substrate \
                         contract); select a recipe whose supported_refinement_states includes \
                         '{}' (call select_recipe with that target_state), or build the missing \
                         substrate (e.g. roof framing) first.",
                        supported_labels.join(", "),
                        target_state.as_str(),
                        target_state.as_str(),
                    )));
                }
                match body {
                    ArtifactBody::Script(script) => {
                        let params: serde_json::Map<String, serde_json::Value> =
                            overrides.as_object().cloned().unwrap_or_default();
                        let mut executor = ModelApiStepExecutor;
                        let report = match crate::plugins::procedural_session_mcp::replay_recipe(
                            world,
                            &mut executor,
                            &script,
                            params,
                            element_id,
                        ) {
                            Ok(report) => report,
                            Err(error) => {
                                crate::plugins::history::rollback_to_undo_depth(
                                    world,
                                    transaction_history_depth,
                                );
                                return Err(PromoteError::Other(format!(
                                    "AuthoringScript replay failed and was rolled back: {error}"
                                )));
                            }
                        };
                        script_steps_run = report.steps_run.len();
                        declared_links =
                            crate::plugins::procedural_session_mcp::declared_satisfaction_links(
                                &report,
                            );
                    }
                    ArtifactBody::NativeResolvable => {
                        // The generate fn is registered; apply_promote_refinement
                        // will invoke it below — nothing to do here.
                    }
                    ArtifactBody::NativeUnresolvable { fn_id } => {
                        return Err(PromoteError::Other(format!(
                            "recipe '{recipe_id}' has a NativeFnRef body (fn_id='{fn_id}') but \
                             no generate function is registered in CapabilityRegistry. This \
                             execution path is not available. To fill the gap: call \
                             request_corpus_expansion to declare the corpus gap, then provide \
                             an AuthoringScript body via install_recipe_from_session_export."
                        )));
                    }
                }
            }
            None => {
                // Recipe id not found in RecipeArtifactRegistry.
                // Check if it is a draft (not yet installed).
                if world
                    .get_resource::<crate::plugins::recipe_drafts::RecipeDraftRegistry>()
                    .and_then(|registry| registry.get(recipe_id))
                    .is_some()
                {
                    return Err(PromoteError::Other(format!(
                        "recipe draft '{recipe_id}' is a draft only; install it first with install_recipe_from_session_export"
                    )));
                }
                // Unknown recipe id — not a draft, not an artifact.
                // Let apply_promote_refinement proceed (it treats it as a hint
                // for obligation resolution); the id will be recorded on the
                // refinement branch as the requested recipe. This preserves
                // backward-compatible behaviour for recipe ids supplied at
                // promote time without a prior install step (native-only recipes
                // shipped in CapabilityRegistry but not yet mirrored into
                // RecipeArtifactRegistry reach this branch too).
            }
        }
    }

    // Capture current state before promote.
    let previous_state = {
        let mut q = world.try_query::<(EntityRef,)>().unwrap();
        q.iter(world)
            .find_map(|(entity_ref,)| {
                if entity_ref.get::<ElementId>().copied() != Some(eid) {
                    return None;
                }
                Some(
                    entity_ref
                        .get::<RefinementStateComponent>()
                        .map(|c| c.state)
                        .unwrap_or_default(),
                )
            })
            .unwrap_or_default()
    };

    if target_state == previous_state && recipe_id.is_some() {
        let mut created_element_ids: Vec<u64> = collect_element_ids(world)
            .difference(&before_ids)
            .copied()
            .collect();
        created_element_ids.sort_unstable();
        if script_steps_run > 0 || !created_element_ids.is_empty() {
            if let Some(contract) = resolved_setting_out_contract.clone() {
                apply_recipe_setting_out_contract(world, eid, contract)?;
            }
            return Ok(PromoteRefinementResult {
                element_id,
                previous_state: previous_state.as_str().to_string(),
                new_state: previous_state.as_str().to_string(),
                script_steps_run,
                created_element_ids,
                promotion_blocked: None,
            });
        }
    }

    let overrides_map: std::collections::HashMap<ClaimPath, serde_json::Value> = overrides
        .as_object()
        .map(|obj| {
            obj.iter()
                .map(|(k, v)| (ClaimPath(k.clone()), v.clone()))
                .collect()
        })
        .unwrap_or_default();

    let request = PromoteRefinementRequest {
        entity_element_id: element_id,
        target_state,
        recipe_id: recipe_id.map(RecipeId),
        overrides: overrides_map,
    };

    let promote_result = apply_promote_refinement_with_links(world, request, declared_links);
    flush_model_api_write_pipeline(world);

    // Elements the recipe body created (script replay above or native
    // `generate` inside apply_promote_refinement). They persist regardless of
    // whether the gate passed, so they must be attributed in every outcome.
    let mut created_element_ids: Vec<u64> = collect_element_ids(world)
        .difference(&before_ids)
        .copied()
        .collect();
    created_element_ids.sort_unstable();

    match promote_result {
        Ok(new_state) => {
            if let Some(contract) = resolved_setting_out_contract.clone() {
                apply_recipe_setting_out_contract(world, eid, contract)?;
            }
            Ok(PromoteRefinementResult {
                element_id,
                previous_state: previous_state.as_str().to_string(),
                new_state: new_state.as_str().to_string(),
                script_steps_run,
                created_element_ids,
                promotion_blocked: None,
            })
        }
        Err(PromoteError::ObligationsUnsatisfied {
            unsatisfied_obligations,
            message,
        }) if script_steps_run > 0 || !created_element_ids.is_empty() => {
            if let Some(contract) = resolved_setting_out_contract {
                apply_recipe_setting_out_contract(world, eid, contract)?;
            }
            Ok(PromoteRefinementResult {
                element_id,
                previous_state: previous_state.as_str().to_string(),
                new_state: previous_state.as_str().to_string(),
                script_steps_run,
                created_element_ids,
                promotion_blocked: Some(PromotionBlockedInfo {
                    unsatisfied_obligations,
                    obligation_element_id: Some(element_id),
                    message,
                }),
            })
        }
        Err(e) if !created_element_ids.is_empty() => {
            crate::plugins::history::rollback_to_undo_depth(world, transaction_history_depth);
            Err(PromoteError::Other(format!(
                "{e}; recipe execution created {} element(s) {:?}, but the failed promotion was rolled back atomically",
                created_element_ids.len(),
                created_element_ids
            )))
        }
        Err(e) => Err(e),
    }
}

/// Recipe-resolved reservations participate in the same compound history entry.
#[cfg(feature = "model-api")]
fn apply_recipe_setting_out_contract(
    world: &mut World,
    id: ElementId,
    mut contract: crate::plugins::refinement::SettingOutContract,
) -> ApiResult<()> {
    use crate::plugins::refinement::{
        SettingOutContract, SettingOutContractSnapshot, SettingOutSource,
    };
    let entity = find_entity_by_element_id_readonly(world, id)
        .ok_or_else(|| format!("Entity {} not found", id.0))?;
    // A reservation proposed from authored geometry was measured before the
    // recipe ran, when the root was only its locator; reserve what the
    // recipe's governing physical representation actually is.
    if contract.source == SettingOutSource::AuthoredPhysical {
        if let Ok(Some(thickness)) = governing_physical_thickness_mm(world, id) {
            contract.reserved_negative_offset_mm = thickness * 0.5;
            contract.reserved_positive_offset_mm = thickness * 0.5;
        }
    }
    if world.get::<SettingOutContract>(entity) == Some(&contract) {
        return Ok(());
    }
    let before = SettingOutContractSnapshot::capture(world, entity, id);
    world.entity_mut(entity).insert(contract);
    let after = SettingOutContractSnapshot::capture(world, entity, id);
    send_event(
        world,
        ApplyEntityChangesCommand {
            label: "Resolve recipe setting-out",
            before: vec![before.into()],
            after: vec![after.into()],
        },
    );
    flush_model_api_write_pipeline(world);
    Ok(())
}

/// `instantiate_recipe`: one-call path from a discovered recipe family to placed
/// geometry. Creates a coarse semantic root of `target_class` (the identity
/// anchor) carrying the recipe parameters, then runs the recipe's `generate`
/// function via the same promote path, returning the root plus every element the
/// recipe created. Thin wrapper — no generation logic is duplicated here.
#[cfg(feature = "model-api")]
fn handle_instantiate_recipe(
    world: &mut World,
    request: InstantiateRecipeRequest,
) -> ApiResult<InstantiateRecipeResult> {
    let family = crate::capability_registry::RecipeFamilyId(request.family_id.clone());
    let installed = world
        .get_resource::<crate::curation::RecipeArtifactRegistry>()
        .is_some_and(|registry| registry.get_by_family(&family).is_some());
    let native = world
        .get_resource::<CapabilityRegistry>()
        .is_some_and(|registry| registry.recipe_family_descriptor(&family).is_some());
    if !installed && !native {
        return Err(format!(
            "Recipe '{}' is not installed or registered. Use select_recipe/discover_curated_paths for an executable path; draft or unknown recipe IDs cannot create ViaRecipe provenance.",
            request.family_id
        ));
    }
    // The recipe needs intermediate results to place and group its outputs.
    // Isolate that history, then accept one complete edit or restore the prior
    // undo/redo branch on failure. Pending human commands must not join it.
    if crate::plugins::commands::has_pending_command_events(world) {
        return Err("Pending user command events must finish before recipe creation".into());
    }
    let transaction = crate::plugins::history::HistoryTransaction::begin(world)?;
    // Executing an installed curated recipe is governed corpus content, not
    // freeform creation: declare it so an active Draft policy may admit it.
    let origin = crate::plugins::drafting::CreationOrigin::CuratedRecipe {
        recipe_id: request.family_id.clone(),
    };
    let result = crate::plugins::drafting::with_creation_origin(world, origin, |world| {
        instantiate_recipe_in_transaction(world, request)
    });
    transaction.finish_named(world, result.is_ok(), "Instantiate recipe");
    result
}

#[cfg(feature = "model-api")]
fn instantiate_recipe_in_transaction(
    world: &mut World,
    request: InstantiateRecipeRequest,
) -> ApiResult<InstantiateRecipeResult> {
    let transaction_history_depth = world
        .get_resource::<crate::plugins::history::History>()
        .map(crate::plugins::history::History::undo_stack_len)
        .unwrap_or_default();
    let target_state = request
        .target_state
        .clone()
        .unwrap_or_else(|| default_instantiate_recipe_target_state(world, &request.family_id));
    let placement = request
        .placement
        .clone()
        .unwrap_or(InstantiateRecipePlacement {
            translate: [0.0, 0.0, 0.0],
            rotate_euler_deg: [0.0, 0.0, 0.0],
        });

    let before = collect_element_ids(world);
    ensure_recipe_supports_target_state_before_create(
        world,
        &request.family_id,
        target_state.as_str(),
    )?;
    ensure_recipe_target_class_before_create(world, &request.family_id, &request.target_class)?;

    // 1. Create the coarse identity-anchor root carrying the element class +
    //    recipe parameters in the recipe's local frame. The recipe generates
    //    sub-element geometry in that same local frame; placement is applied
    //    after generation as one rigid transform to the root and all generated
    //    members.
    // Size the coarse identity-anchor box so the recipe generates geometry at
    // the intended scale (recipes derive sub-element geometry from the root's
    // extent). Use length_mm/height_mm/thickness_mm when present (mm→m), else a
    // footprint_polygon's bounding box, else a 1 m fallback cube.
    let mm = |key: &str| request.parameters.get(key).and_then(|v| v.as_f64());
    let half_extents: [f64; 3] = if let (Some(l), Some(h)) = (mm("length_mm"), mm("height_mm")) {
        let t = mm("thickness_mm").unwrap_or(200.0);
        [l / 2000.0, h / 2000.0, t / 2000.0]
    } else if let Some(poly) = request
        .parameters
        .get("footprint_polygon")
        .and_then(|v| v.as_array())
    {
        let pts: Vec<(f64, f64)> = poly
            .iter()
            .filter_map(|p| p.as_array())
            .filter_map(|a| Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?)))
            .collect();
        if pts.len() >= 3 {
            let (mut xmin, mut xmax, mut zmin, mut zmax) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
            for (x, z) in &pts {
                xmin = xmin.min(*x);
                xmax = xmax.max(*x);
                zmin = zmin.min(*z);
                zmax = zmax.max(*z);
            }
            // Footprint coordinates are world units (metres).
            [
                ((xmax - xmin) / 2.0).max(0.1),
                0.1,
                ((zmax - zmin) / 2.0).max(0.1),
            ]
        } else {
            [0.5, 0.5, 0.5]
        }
    } else {
        [0.5, 0.5, 0.5]
    };
    // Anchor-as-locator: recipes parameterized by absolute coordinates (a
    // min/max footprint or a cx/cy/cz opening centre) position their generated
    // geometry directly from those params, so the identity-anchor root is only a
    // semantic locator — its extent is unused. Place it at the geometry centroid
    // with a negligible extent so it does not render as a stray placeholder box
    // (previously a 1 m fallback cube stranded at the world origin). Recipes that
    // instead derive geometry from the anchor extent (length_mm / footprint
    // polygon) keep the computed extent above.
    let num = |k: &str| {
        request
            .parameters
            .get(k)
            .and_then(serde_json::Value::as_f64)
    };
    let (anchor_centre, half_extents): ([f64; 3], [f64; 3]) =
        if let (Some(min_x), Some(max_x), Some(min_z), Some(max_z)) =
            (num("min_x"), num("max_x"), num("min_z"), num("max_z"))
        {
            let y = num("top_datum_m")
                .or_else(|| num("eave_y_m"))
                .unwrap_or(0.0);
            (
                [(min_x + max_x) / 2.0, y, (min_z + max_z) / 2.0],
                [0.01, 0.01, 0.01],
            )
        } else if let (Some(cx), Some(cy), Some(cz)) = (num("cx"), num("cy"), num("cz")) {
            ([cx, cy, cz], [0.01, 0.01, 0.01])
        } else {
            ([0.0, 0.0, 0.0], half_extents)
        };
    // The box factory's raw create request uses `centre` + `half_extents`
    // (the create_box tool normalises `center`/`size`, but handle_create_entity
    // bypasses that normalisation).
    let create_json = serde_json::json!({
        "type": "box",
        "centre": anchor_centre,
        "half_extents": half_extents,
        "semantic": {
            "element_class": request.target_class,
            "refinement_state": "Conceptual",
            "parameters": request.parameters,
        }
    });
    let root = handle_create_entity(world, create_json)?;

    // 2. Run the curated recipe via the existing promote path; recipe parameters
    //    are passed as overrides so the generate fn can read them. The recipe's
    //    `generate` creates sub-element geometry even when the promotion is then
    //    gated on unresolved obligations, so capture the result (don't `?`) — the
    //    placement rotation below must apply to the generated geometry regardless
    //    of whether the gate passed (the agent resolves obligations and re-promotes
    //    separately).
    let promote_result = promote_refinement_structured(
        world,
        root,
        target_state,
        Some(request.family_id.clone()),
        request.parameters.clone(),
    );

    // Obligation gates are a structured partial success and remain available
    // for the caller to resolve. Every other failure aborts the whole
    // instantiation, including the root anchor created above.
    if let Err(error @ PromoteError::Other(_)) = &promote_result {
        crate::plugins::history::rollback_to_undo_depth(world, transaction_history_depth);
        return Err(format!(
            "{error}; instantiate_recipe rolled back its root anchor and all generated elements"
        ));
    }

    // 3. Created ids = everything new since the snapshot, excluding the root.
    let after = collect_element_ids(world);
    let mut created_element_ids: Vec<u64> = after
        .difference(&before)
        .copied()
        .filter(|id| *id != root)
        .collect();
    created_element_ids.sort_unstable();

    // 4. Honour placement by applying one rigid transform to the generated
    //    assembly and root locator. Recipes emit geometry in their local frame;
    //    placement.translate is the world-space translation of that local frame.
    //    Applying placement after generation is the only reliable way to keep
    //    root, generated members, and rotation coherent for both script-backed
    //    and native recipes.
    if let Err(error) = apply_instantiate_recipe_placement(
        world,
        ElementId(root),
        &created_element_ids,
        anchor_centre,
        &placement,
    ) {
        crate::plugins::history::rollback_to_undo_depth(world, transaction_history_depth);
        return Err(format!(
            "Recipe placement failed and instantiate_recipe was rolled back: {error}"
        ));
    }
    if placement_has_effect(&placement) {
        flush_model_api_write_pipeline(world);
    }

    // Recipe roots are semantic locators, not visible construction geometry.
    // Some recipes need a sized root during generation. Replace that transient
    // representation with a geometry-free locator before computing group bounds.
    if let Err(error) = recipe_history::finalize_locator(world, ElementId(root)) {
        crate::plugins::history::rollback_to_undo_depth(world, transaction_history_depth);
        return Err(format!(
            "Recipe root finalization failed and instantiate_recipe was rolled back: {error}"
        ));
    }
    flush_model_api_write_pipeline(world);

    // Resolve the promotion outcome only after geometry was recorded and the
    // placement rotation applied. An obligation-gate block is partial success:
    // the root anchor (and any generated sub-elements) persist and carry a
    // resolvable ObligationSet, so the result must say what was created.
    use crate::plugins::refinement::PromoteError;
    let promote = match promote_result {
        Ok(promote) => promote,
        Err(PromoteError::ObligationsUnsatisfied {
            unsatisfied_obligations,
            message,
        }) => PromoteRefinementResult {
            element_id: root,
            previous_state: "Conceptual".to_string(),
            new_state: "Conceptual".to_string(),
            script_steps_run: 0,
            created_element_ids: Vec::new(),
            promotion_blocked: Some(PromotionBlockedInfo {
                unsatisfied_obligations,
                obligation_element_id: Some(root),
                message,
            }),
        },
        // Other failures are handled transactionally before placement above.
        Err(e) => {
            crate::plugins::history::rollback_to_undo_depth(world, transaction_history_depth);
            return Err(format!("{e}; instantiate_recipe was rolled back"));
        }
    };

    let group_element_id = if created_element_ids.is_empty() {
        None
    } else {
        let group_id = world.resource::<ElementIdAllocator>().next_id();
        let mut member_ids = Vec::with_capacity(created_element_ids.len() + 1);
        member_ids.push(ElementId(root));
        member_ids.extend(created_element_ids.iter().copied().map(ElementId));
        let snapshot = physical_group_snapshot(
            world,
            group_id,
            format!("{} assembly", request.target_class),
            member_ids,
        );
        send_event(world, CreateEntityCommand { snapshot });
        flush_model_api_write_pipeline(world);
        select_only_element(world, group_id);
        Some(group_id.0)
    };

    recipe_history::finalize(
        world,
        ElementId(root),
        &created_element_ids,
        group_element_id.map(ElementId),
        &request.family_id,
    );
    // The owner group now exists, so a physically derived reservation can be
    // measured on what the recipe authored instead of its locator.
    let root_entity = find_entity_by_element_id_readonly(world, ElementId(root));
    if let Some(contract) = root_entity
        .and_then(|entity| world.get::<crate::plugins::refinement::SettingOutContract>(entity))
        .cloned()
    {
        apply_recipe_setting_out_contract(world, ElementId(root), contract)?;
    }

    // 5. Run validation on the semantic aggregate when the recipe produced one.
    //    Failures here are surfaced as structured findings, not as a hard error:
    //    placement succeeded; the caller decides whether to address obligations.
    let validation_target = group_element_id.unwrap_or(root);
    let findings = handle_run_validation(world, validation_target).unwrap_or_default();

    // `move_recipe_semantics_from_anchor_to_group` relocates the ObligationSet
    // onto the group, so a block must point the agent at the group rather than
    // at the anchor it named.
    let promotion_blocked = promote
        .promotion_blocked
        .map(|blocked| PromotionBlockedInfo {
            obligation_element_id: group_element_id.or(blocked.obligation_element_id),
            ..blocked
        });

    Ok(InstantiateRecipeResult {
        root_element_id: root,
        group_element_id,
        created_element_ids,
        state: promote.new_state,
        steps_run_count: promote.script_steps_run,
        recipe_id_used: Some(request.family_id.clone()),
        findings,
        promotion_blocked,
    })
}

#[cfg(feature = "model-api")]
fn handle_preview_demote_refinement(
    world: &World,
    element_id: u64,
    target_state_str: String,
) -> ApiResult<crate::plugins::refinement::RefinementDemotionPlan> {
    let target_state = crate::plugins::refinement::RefinementState::from_str(&target_state_str)
        .ok_or_else(|| format!("Unknown refinement state: '{target_state_str}'"))?;
    crate::plugins::refinement::build_refinement_demotion_plan(
        world,
        vec![element_id],
        target_state,
    )
}

#[cfg(feature = "model-api")]
fn handle_demote_refinement(
    world: &mut World,
    request: DemoteRefinementRequest,
) -> ApiResult<DemoteRefinementResult> {
    use crate::plugins::refinement::{
        apply_refinement_demotion_plan, RefinementState, RefinementStateComponent,
    };

    let target_state = RefinementState::from_str(&request.target_state)
        .ok_or_else(|| format!("Unknown refinement state: '{}'", request.target_state))?;
    let element_id = request.element_id;

    let eid = ElementId(element_id);
    ensure_refinable_entity_exists(world, eid)?;

    let previous_state = {
        let mut q = world.try_query::<(EntityRef,)>().unwrap();
        q.iter(world)
            .find_map(|(entity_ref,)| {
                if entity_ref.get::<ElementId>().copied() != Some(eid) {
                    return None;
                }
                Some(
                    entity_ref
                        .get::<RefinementStateComponent>()
                        .map(|c| c.state)
                        .unwrap_or_default(),
                )
            })
            .unwrap_or_default()
    };

    let plan = crate::plugins::refinement::build_refinement_demotion_plan(
        world,
        vec![element_id],
        target_state,
    )?;
    if let Some(expected) = request.preview_plan_id.as_deref() {
        if expected != plan.plan_id {
            return Err(format!(
                "Demotion preview is stale: expected plan '{}' but current plan is '{}'; preview it again",
                expected, plan.plan_id
            ));
        }
    }
    if let Some(expected) = request.base_model_revision {
        if expected != plan.base_model_revision {
            return Err(format!(
                "Demotion preview is stale: model revision changed from {} to {}; preview it again",
                expected, plan.base_model_revision
            ));
        }
    }
    apply_refinement_demotion_plan(world, &plan)?;
    flush_model_api_write_pipeline(world);

    Ok(DemoteRefinementResult {
        element_id,
        previous_state: previous_state.as_str().to_string(),
        new_state: target_state.as_str().to_string(),
    })
}

#[cfg(feature = "model-api")]
fn handle_inspect_refinement_branches(
    world: &World,
    element_id: u64,
) -> ApiResult<Vec<RefinementBranchApiInfo>> {
    use crate::plugins::refinement::list_refinement_branches;

    let eid = ElementId(element_id);
    ensure_refinable_entity_exists(world, eid)?;
    Ok(list_refinement_branches(world, eid)
        .into_iter()
        .map(|branch| RefinementBranchApiInfo {
            root_element_id: branch.root_element_id,
            parent_element_id: branch.parent_element_id,
            child_element_id: branch.child_element_id,
            target_state: branch.target_state.as_str().to_string(),
            recipe_id: branch.recipe_id.map(|recipe_id| recipe_id.0),
            status: branch.status.as_str().to_string(),
            basis: branch.basis,
            compatibility: branch.compatibility,
        })
        .collect())
}

#[cfg(feature = "model-api")]
fn handle_rebase_refinement_branch(
    world: &mut World,
    request: crate::plugins::refinement::RefinementBranchRebaseRequest,
) -> ApiResult<RefinementBranchRebaseResult> {
    use crate::plugins::refinement::rebase_refinement_branch;

    ensure_refinable_entity_exists(world, ElementId(request.parent_element_id))?;
    ensure_refinable_entity_exists(world, ElementId(request.child_element_id))?;
    let result = rebase_refinement_branch(world, request)?;
    flush_model_api_write_pipeline(world);
    Ok(result)
}

#[cfg(feature = "model-api")]
fn handle_regenerate_refinement_branch(
    world: &mut World,
    request: RegenerateRefinementBranchRequest,
) -> ApiResult<PromoteRefinementResult> {
    use crate::plugins::refinement::{discard_refinement_branch, list_refinement_branches};

    if !request.confirm_discard_parked_branch {
        return Err("Regeneration permanently discards the parked branch. Set confirm_discard_parked_branch=true, or use rebase_refinement_branch to preserve authored overrides.".to_string());
    }
    let parent = ElementId(request.parent_element_id);
    let child = ElementId(request.child_element_id);
    ensure_refinable_entity_exists(world, parent)?;
    ensure_refinable_entity_exists(world, child)?;
    let branch = list_refinement_branches(world, parent)
        .into_iter()
        .find(|branch| {
            branch.child_element_id == child.0
                && branch.status == crate::plugins::refinement::RefinementBranchStatus::Parked
        })
        .ok_or_else(|| {
            format!(
                "Refinement branch {} -> {} is not parked or does not exist",
                parent.0, child.0
            )
        })?;
    let target_state = branch.target_state.as_str().to_string();
    let recipe_id = branch.recipe_id.map(|recipe_id| recipe_id.0);
    discard_refinement_branch(world, parent, child)?;
    promote_refinement_structured(world, parent.0, target_state, recipe_id, request.overrides)
        .map_err(|error| error.to_string())
}

#[cfg(feature = "model-api")]
fn handle_discard_refinement_branch(
    world: &mut World,
    parent_element_id: u64,
    child_element_id: u64,
) -> ApiResult<DiscardRefinementBranchResult> {
    use crate::plugins::refinement::discard_refinement_branch;

    ensure_refinable_entity_exists(world, ElementId(parent_element_id))?;
    ensure_refinable_entity_exists(world, ElementId(child_element_id))?;
    let discarded_element_ids = discard_refinement_branch(
        world,
        ElementId(parent_element_id),
        ElementId(child_element_id),
    )?;
    flush_model_api_write_pipeline(world);
    Ok(DiscardRefinementBranchResult {
        parent_element_id,
        child_element_id,
        discarded_element_ids,
    })
}

#[cfg(feature = "model-api")]
pub fn handle_run_validation(
    world: &World,
    element_id: u64,
) -> ApiResult<Vec<ValidationFindingInfo>> {
    use crate::plugins::refinement::{
        validate_declared_state_obligations, ObligationSet, RefinementStateComponent,
    };

    let eid = ElementId(element_id);
    ensure_refinable_entity_exists(world, eid)?;
    if crate::plugins::refinement::is_parked_refinement_entity(world, eid) {
        return Ok(Vec::new());
    }

    let (state, obligations) = {
        let mut q = world.try_query::<(EntityRef,)>().unwrap();
        q.iter(world)
            .find_map(|(entity_ref,)| {
                if entity_ref.get::<ElementId>().copied() != Some(eid) {
                    return None;
                }
                let state = entity_ref
                    .get::<RefinementStateComponent>()
                    .map(|c| c.state)
                    .unwrap_or_default();
                let obligations = entity_ref
                    .get::<ObligationSet>()
                    .cloned()
                    .unwrap_or_default();
                Some((state, obligations))
            })
            .unwrap_or_default()
    };

    let mut infos: Vec<ValidationFindingInfo> =
        validate_declared_state_obligations(element_id, state, &obligations)
            .into_iter()
            .map(|f| ValidationFindingInfo {
                finding_id: f.finding_id,
                entity_element_id: f.entity_element_id,
                validator: f.validator,
                severity: f.severity.as_str().to_string(),
                message: f.message,
                rationale: f.rationale,
                obligation_id: f.obligation_id.map(|id| id.0),
                passage_ref: None,
            })
            .collect();

    // A recipe locator may reserve a physical envelope represented by a linked
    // authored entity. Resolve only explicit, active and structurally connected
    // satisfaction evidence; never compare the locator glyph to that envelope.
    if let Some(entity) = find_entity_by_element_id_readonly(world, eid) {
        if let Some(contract) = world.get::<crate::plugins::refinement::SettingOutContract>(entity)
        {
            match governing_physical_thickness_mm(world, eid) {
                Ok(Some(actual_thickness_mm)) => {
                    let reserved_thickness_mm = contract.reserved_thickness_mm();
                    let drift_mm = (actual_thickness_mm - reserved_thickness_mm).abs();
                    if drift_mm > contract.tolerance_mm {
                        infos.push(ValidationFindingInfo {
                            finding_id: format!("setting_out_contract_drift:{element_id}"),
                            entity_element_id: element_id,
                            validator: "SettingOutContractDrift".into(), severity: "Error".into(),
                            message: format!("Element thickness is {actual_thickness_mm:.1} mm but its setting-out contract reserves {reserved_thickness_mm:.1} mm (drift {drift_mm:.1} mm exceeds tolerance {:.1} mm)", contract.tolerance_mm),
                            rationale: "Refinement must preserve the governing datum and locked dimensions; measure the explicit active physical representation rather than a recipe locator".into(),
                            obligation_id: None, passage_ref: contract.source_ref.clone(),
                        });
                    }
                }
                Err(reason) => infos.push(ValidationFindingInfo {
                    finding_id: format!("setting_out_physical_binding:{element_id}"),
                    entity_element_id: element_id,
                    validator: "SettingOutPhysicalBinding".into(), severity: "Error".into(),
                    message: reason,
                    rationale: "An explicit physical representation must resolve uniquely to an active authored member of this refinement; broken evidence cannot fall back to a locator".into(),
                    obligation_id: None, passage_ref: contract.source_ref.clone(),
                }),
                Ok(None) => infos.push(ValidationFindingInfo {
                    finding_id: format!("setting_out_physical_binding:{element_id}"),
                    entity_element_id: element_id,
                    validator: "SettingOutPhysicalBinding".into(), severity: "Error".into(),
                    message: format!("Element {element_id} has no measurable authored physical representation for its setting-out contract"),
                    rationale: "A reserved envelope requires an authored physical body or an explicit active representation binding".into(),
                    obligation_id: None, passage_ref: contract.source_ref.clone(),
                }),
            }
        }
    }

    // PP74: also dispatch to every registered ConstraintDescriptor whose
    // applicability matches this entity. No dirty-propagation cache yet —
    // validators are invoked directly each call. A system-scheduled cache
    // with change-detection lives behind `validation_sweep_system` and is
    // a follow-on from here.
    use crate::capability_registry::{CapabilityRegistry, ElementClassAssignment};
    if let Some(registry) = world.get_resource::<CapabilityRegistry>() {
        let mut q = world
            .try_query::<(bevy::prelude::Entity, &ElementId)>()
            .unwrap();
        if let Some(entity) = q
            .iter(world)
            .find_map(|(e, id)| if *id == eid { Some(e) } else { None })
        {
            let entity_class = world
                .get::<ElementClassAssignment>(entity)
                .map(|a| a.element_class.clone());
            let entity_state = world
                .get::<RefinementStateComponent>(entity)
                .map(|c| c.state)
                .unwrap_or_default();

            for descriptor in registry.constraint_descriptors() {
                if !descriptor.applicability.element_classes.is_empty() {
                    let matches = entity_class
                        .as_ref()
                        .map(|c| descriptor.applicability.element_classes.contains(c))
                        .unwrap_or(false);
                    if !matches {
                        continue;
                    }
                }
                if let Some(required) = descriptor.applicability.required_state {
                    if entity_state < required {
                        continue;
                    }
                }
                let raw_findings = (descriptor.validator)(entity, world);
                for f in raw_findings {
                    infos.push(ValidationFindingInfo {
                        finding_id: f.id.0,
                        entity_element_id: f.subject,
                        validator: f.constraint_id.0,
                        severity: f.severity.as_str().to_string(),
                        message: f.message,
                        rationale: f.rationale,
                        obligation_id: None,
                        passage_ref: f.backlink.as_ref().map(|p| p.0.clone()),
                    });
                }
            }
        }
    }

    Ok(infos)
}

#[cfg(feature = "model-api")]
fn handle_explain_finding(_world: &World, finding_id: String) -> ApiResult<serde_json::Value> {
    // PP70 scaffold: derive rationale from the finding_id prefix.
    // The richer per-finding lookup with caching lands in PP74.
    if finding_id.starts_with("declared_state_obligations:") {
        Ok(serde_json::json!({
            "finding_id": finding_id,
            "validator": "DeclaredStateRequiresResolvedObligations",
            "rationale": "Entities at Schematic state must have primary-structure obligations \
                          resolved or at least flagged. At Constructible or higher, all \
                          obligations must be in a terminal status (SatisfiedBy, Deferred, \
                          or Waived). This ensures that design intent is captured before \
                          geometry generation proceeds.",
            "source": "ADR-038 §11 / PP70 acceptance criteria"
        }))
    } else {
        Err(format!(
            "Unknown finding_id '{finding_id}'. Only findings produced by run_validation are known to this endpoint."
        ))
    }
}

// ---------------------------------------------------------------------------
// Descriptor discovery handlers (PP71)
// ---------------------------------------------------------------------------

/// [`handle_list_element_classes_unstamped`] with every entry's corpus release filled in.
#[cfg(feature = "model-api")]
pub fn handle_list_element_classes(world: &World) -> Vec<ElementClassInfo> {
    let mut classes = handle_list_element_classes_unstamped(world);
    crate::plugins::knowledge_cloud::stamp_corpus_releases(world, &mut classes);
    classes
}

#[cfg(feature = "model-api")]
fn handle_list_element_classes_unstamped(world: &World) -> Vec<ElementClassInfo> {
    use crate::capability_registry::CapabilityRegistry;
    use crate::plugins::refinement::RefinementState;
    let Some(registry) = world.get_resource::<CapabilityRegistry>() else {
        return Vec::new();
    };
    // Iterate refinement states in monotonic order so the served ladder is
    // ordered and deterministic (the descriptor stores them in HashMaps).
    const STATES: [RefinementState; 5] = [
        RefinementState::Conceptual,
        RefinementState::Schematic,
        RefinementState::Constructible,
        RefinementState::Detailed,
        RefinementState::FabricationReady,
    ];
    registry
        .element_class_descriptors()
        .iter()
        .map(|d| {
            let mut obligations_by_state = Vec::new();
            for state in STATES {
                let obligations: Vec<ClassObligationTemplateInfo> = d
                    .class_min_obligations
                    .get(&state)
                    .map(|templates| {
                        templates
                            .iter()
                            .map(|t| ClassObligationTemplateInfo {
                                id: t.id.0.clone(),
                                role: t.role.0.clone(),
                                required_by_state: t.required_by_state.as_str().to_string(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let promotion_critical_paths: Vec<String> = d
                    .class_min_promotion_critical_paths
                    .get(&state)
                    .map(|paths| paths.iter().map(|p| p.0.clone()).collect())
                    .unwrap_or_default();
                if obligations.is_empty() && promotion_critical_paths.is_empty() {
                    continue;
                }
                obligations_by_state.push(ClassStateObligationsInfo {
                    refinement_state: state.as_str().to_string(),
                    obligations,
                    promotion_critical_paths,
                });
            }
            ElementClassInfo {
                corpus_release: None,
                id: d.id.0.clone(),
                label: d.label.clone(),
                description: d.description.clone(),
                semantic_roles: d.semantic_roles.iter().map(|r| r.0.clone()).collect(),
                obligations_by_state,
            }
        })
        .collect()
}

#[cfg(feature = "model-api")]
pub fn handle_get_capability_snapshot(world: &World, expanded: bool) -> CapabilitySnapshotInfo {
    handle_get_capability_snapshot_for_task(world, expanded, &GuidanceTaskContext::default())
}

/// Capability snapshot whose must-read set is selected for `context`.
///
/// Substrate cards and proactive passages are always required. Registry cards
/// and bootstrap-mandatory skills are ranked by declared relevance to the task
/// (see `guidance_relevance`); untagged items and task-less sessions keep every
/// item required. Whatever is not required is listed in `optional_guidance`.
#[cfg(feature = "model-api")]
pub fn handle_get_capability_snapshot_for_task(
    world: &World,
    expanded: bool,
    context: &GuidanceTaskContext,
) -> CapabilitySnapshotInfo {
    use crate::capability_registry::CapabilityRegistry;
    use crate::curation::{CuratedManifestRegistry, MaterialSpecRegistry, SourceRegistry};
    use crate::plugins::assembly_pattern_drafts::AssemblyPatternDraftRegistry;
    use crate::plugins::corpus_gap::CorpusGapQueue;
    use crate::plugins::recipe_drafts::RecipeDraftRegistry;
    use crate::relational::registry::ParametricRegistry;

    let id_limit = if expanded { usize::MAX } else { 12 };
    let gap_limit = if expanded { usize::MAX } else { 8 };
    let guidance_limit: usize = 12;

    let take_ids = |mut ids: Vec<String>| {
        ids.sort();
        ids.truncate(id_limit);
        ids
    };

    let element_class_ids = world
        .get_resource::<CapabilityRegistry>()
        .map(|registry| {
            registry
                .element_class_descriptors()
                .iter()
                .map(|d| d.id.0.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut recipe_family_ids = world
        .get_resource::<CapabilityRegistry>()
        .map(|registry| {
            registry
                .recipe_family_descriptors(None)
                .into_iter()
                .map(|d| d.id.0.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    // Fold in installed `RecipeArtifactRegistry` recipes (registered via
    // `install_recipe_from_session_export`). These are durable, executable
    // recipes that the shipped `CapabilityRegistry.recipe_family_descriptors`
    // path does not know about. Without this, the snapshot reports
    // `recipe_family_count: 0` and lists every class under `no_curated_paths`
    // even when an executable recipe exists for it — actively misdirecting an
    // MCP-only agent to `request_corpus_expansion` for knowledge it already has.
    // `installed_recipe_classes` is reused below to suppress those false gaps.
    let mut installed_recipe_classes: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    if let Some(artifact_registry) = world.get_resource::<crate::curation::RecipeArtifactRegistry>()
    {
        let already: std::collections::HashSet<String> =
            recipe_family_ids.iter().cloned().collect();
        for artifact in artifact_registry.iter() {
            installed_recipe_classes.insert(artifact.target_class.clone());
            let family_id = artifact.execution_family_id().0;
            if !already.contains(&family_id) && !recipe_family_ids.contains(&family_id) {
                recipe_family_ids.push(family_id);
            }
        }
    }
    let session_recipe_draft_ids = world
        .get_resource::<RecipeDraftRegistry>()
        .map(|registry| {
            registry
                .snapshot()
                .into_iter()
                .map(|draft| draft.id)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let assembly_pattern_draft_ids = world
        .get_resource::<AssemblyPatternDraftRegistry>()
        .map(|registry| {
            registry
                .snapshot()
                .into_iter()
                .map(|draft| draft.id)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let parametric_type_ids = world
        .get_resource::<ParametricRegistry>()
        .map(|registry| {
            registry
                .list_public()
                .into_iter()
                .map(|(id, _)| id)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    // A public parametric type only closes an authoring gap when it can emit
    // geometry. Public derivation-only types remain discoverable through
    // `parametric.list_types`, but `parametric.create` cannot materialize them
    // without a representation and therefore must not suppress CorpusGap
    // guidance in the capability snapshot.
    let executable_public_parametric_types = world
        .get_resource::<ParametricRegistry>()
        .map(|registry| {
            registry
                .list_public()
                .into_iter()
                .filter(|(id, _)| {
                    registry
                        .get(id)
                        .is_some_and(|definition| definition.representation.is_some())
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let catalog_provider_ids = world
        .get_resource::<CapabilityRegistry>()
        .map(|registry| {
            registry
                .catalog_provider_descriptors()
                .iter()
                .map(|d| d.id.0.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let generation_prior_ids = world
        .get_resource::<CapabilityRegistry>()
        .map(|registry| {
            registry
                .generation_prior_descriptors(None)
                .into_iter()
                .map(|d| d.id.0.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let constraint_ids = world
        .get_resource::<CapabilityRegistry>()
        .map(|registry| {
            registry
                .constraint_descriptors()
                .iter()
                .map(|d| d.id.0.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let corpus_gap_ids = world
        .get_resource::<CorpusGapQueue>()
        .map(|queue| {
            queue
                .list()
                .iter()
                .map(|gap| gap.id.0.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let source_ids = world
        .get_resource::<SourceRegistry>()
        .map(|registry| {
            registry
                .iter()
                .map(|entry| format!("{}@{}", entry.source_id.as_str(), entry.revision.as_str()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let curated_manifest_ids = world
        .get_resource::<CuratedManifestRegistry>()
        .map(|registry| {
            registry
                .iter()
                .map(|manifest| manifest.meta.id.as_str().to_string())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let material_spec_ids = world
        .get_resource::<MaterialSpecRegistry>()
        .map(|registry| {
            registry
                .iter()
                .map(|spec| spec.meta.id.as_str().to_string())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let material_ids = world
        .get_resource::<crate::plugins::materials::MaterialRegistry>()
        .map(|registry| registry.all().map(|def| def.id.clone()).collect::<Vec<_>>())
        .unwrap_or_default();
    let agent_skill_ids = world
        .get_resource::<AgentSkillRegistry>()
        .map(|registry| {
            registry
                .list()
                .into_iter()
                .map(|skill| skill.id.0.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    // Most agent skills are task-ranked by the session welcome. A small number
    // are safety-critical substrate contracts explicitly declared mandatory by
    // the installing app/domain. Preserve that distinction in the snapshot so
    // evolving knowledge can become mandatory without bloating the stable
    // onboarding handshake or forcing every installed skill into every session.
    // The active guidance's namespace (`<domain>.<name>`) is the composition's
    // own domain: a tag naming it declares "every task served here".
    let guidance_namespace = world
        .get_resource::<AuthoringGuidance>()
        .filter(|guidance| !guidance.is_empty())
        .and_then(|guidance| guidance.guidance_id.split('.').next().map(str::to_string));
    let relevance = guidance_relevance::TaskRelevance::new(
        context,
        world.get_resource::<crate::plugins::authoring_guidance::DiscoveryAliases>(),
        guidance_namespace.as_deref(),
    );
    let mut optional_guidance = Vec::new();
    let must_read_agent_skill_ids = world
        .get_resource::<AgentSkillRegistry>()
        .map(|registry| {
            let mandatory = registry
                .list()
                .into_iter()
                .filter(|skill| skill.must_read_at_bootstrap)
                .collect::<Vec<_>>();
            let selection = guidance_relevance::select_required(
                relevance.as_ref(),
                mandatory
                    .iter()
                    .map(|skill| (skill.id.0.as_str(), skill.task_tags.as_slice())),
                usize::MAX,
            );
            optional_guidance.extend(
                selection
                    .optional
                    .into_iter()
                    .map(|entry| OptionalGuidanceRef::new(OptionalGuidanceRef::SKILL, entry)),
            );
            selection.required
        })
        .unwrap_or_default();

    let mut must_read_guidance_card_ids = Vec::new();
    let mut guidance_overrides = Vec::new();
    must_read_guidance_card_ids.push("dkg.snapshot.start".into());
    must_read_guidance_card_ids.push("dkg.curator.notification".into());
    must_read_guidance_card_ids.push("dkg.provisional.components".into());
    must_read_guidance_card_ids.push("dkg.authoring_run_contract".into());
    must_read_guidance_card_ids.push("dkg.trajectory_eval".into());
    must_read_guidance_card_ids.push("dkg.no_curated_path".into());
    // Data-driven proactive "skill" cards come next, before the authoring
    // override + references, so generic generative authoring knowledge can be
    // read up front rather than only after a validator backlink surfaces it
    // reactively. The global snapshot does not advertise jurisdiction-scoped
    // passages before the task context has selected a region; scoped passages
    // stay addressable through guidance/passages and should be pulled by
    // region-aware discovery or gap closeout.
    let proactive_passage_card_ids: Vec<String> = world
        .get_resource::<crate::plugins::corpus_gap::CorpusPassageRegistry>()
        .map(|registry| {
            registry
                .globally_proactive_passages()
                .into_iter()
                .map(|(passage_ref, _)| proactive_passage_card_id(passage_ref))
                .collect()
        })
        .unwrap_or_default();
    must_read_guidance_card_ids.extend(proactive_passage_card_ids.iter().cloned());
    // Cards synthesized from the active guidance (its pointer card and one
    // card per reference) only point back at the canonical contract, which
    // the bootstrap already requires as one resource. They stay retrievable
    // on demand but are not separate read obligations.
    let mut guidance_pointer_card_ids = std::collections::HashSet::new();
    if let Some(guidance) = world.get_resource::<AuthoringGuidance>() {
        if !guidance.is_empty() {
            let id = authoring_guidance_card_id(&guidance.guidance_id);
            guidance_pointer_card_ids.insert(id.clone());
            guidance_pointer_card_ids
                .extend(guidance.references.iter().map(guidance_reference_card_id));
            guidance_overrides.push(CapabilitySnapshotFact {
                classification: "guidance_override".into(),
                id,
                summary: format!(
                    "Active authoring guidance version {} is prompt-text authoritative.",
                    guidance.version
                ),
            });
        }
    }
    // Substrate cards and proactive passages are decisive must-reads and are
    // never subject to task selection or the budget; registry cards get what
    // remains of the base budget, most relevant first.
    let mut seen_cards = std::collections::HashSet::new();
    must_read_guidance_card_ids.retain(|id| seen_cards.insert(id.clone()));
    if let Some(registry) =
        world.get_resource::<crate::plugins::authoring_guidance::GuidanceCardRegistry>()
    {
        let budget = (guidance_limit + proactive_passage_card_ids.len())
            .saturating_sub(must_read_guidance_card_ids.len());
        let selection = guidance_relevance::select_required(
            relevance.as_ref(),
            registry
                .cards()
                .filter(|card| {
                    !guidance_pointer_card_ids.contains(&card.id) && !seen_cards.contains(&card.id)
                })
                .map(|card| (card.id.as_str(), card.task_tags.as_slice())),
            budget,
        );
        must_read_guidance_card_ids.extend(selection.required);
        optional_guidance.extend(
            selection
                .optional
                .into_iter()
                .map(|entry| OptionalGuidanceRef::new(OptionalGuidanceRef::CARD, entry)),
        );
    }

    // Session-contract guarantee: the snapshot must never advertise a guidance
    // card id that `get_guidance_card` cannot resolve. The dynamic
    // authoring-guidance and reference cards are produced from the same
    // `AuthoringGuidance` resource by `guidance_cards`, so they normally all
    // resolve; filtering against the registered set keeps the contract intact
    // even if a future id source is added without a matching card.
    let registered_card_ids: std::collections::HashSet<String> = guidance_cards(world)
        .into_iter()
        .map(|card| card.id)
        .collect();
    must_read_guidance_card_ids.retain(|id| registered_card_ids.contains(id));
    optional_guidance.retain(|entry| {
        entry.kind != OptionalGuidanceRef::CARD || registered_card_ids.contains(&entry.id)
    });
    // Before-mutation cards are not filtered against the registered set: an
    // unresolvable declaration must surface as an explicit blocking gap.
    let must_read_before_mutation_card_ids: Vec<String> = world
        .get_resource::<crate::plugins::authoring_guidance::MutationPrerequisiteCards>()
        .map(|registry| {
            registry
                .card_ids()
                .filter(|id| !must_read_guidance_card_ids.contains(id))
                .cloned()
                .collect()
        })
        .unwrap_or_default();

    let mut no_curated_paths = Vec::new();
    if let Some(registry) = world.get_resource::<CapabilityRegistry>() {
        for class in registry.element_class_descriptors() {
            let lookup_class_ids = recipe_lookup_class_ids(registry, &class.id.0);
            let recipe_count = lookup_class_ids
                .iter()
                .map(|lookup_class| registry.recipe_family_descriptors(Some(lookup_class)).len())
                .sum::<usize>();
            // A class has a curated executable path if a shipped native recipe
            // OR a durable installed `RecipeArtifactRegistry` recipe targets it.
            // Only the genuine absence of both is a corpus gap.
            let has_installed_recipe = lookup_class_ids
                .iter()
                .any(|lookup_class| installed_recipe_classes.contains(&lookup_class.0));
            let has_executable_public_parametric = lookup_class_ids.iter().any(|lookup_class| {
                executable_public_parametric_types
                    .iter()
                    .any(|(id, label)| parametric_class_token_match(&lookup_class.0, id, label))
            });
            if recipe_count == 0 && !has_installed_recipe && !has_executable_public_parametric {
                // The route is identical for every gap in this list and is
                // stated once in `curated_gap_route`; repeating it per entry
                // was the single largest block of the onboarding handshake.
                no_curated_paths.push(NoCuratedPathInfo {
                    element_class: class.id.0.clone(),
                    missing_artifact_kind: "recipe_or_executable_asset".into(),
                    suggested_next_tool: "request_corpus_expansion".into(),
                    gap_record_is_terminal: false,
                    required_next_tools: Vec::new(),
                    completion_criteria: Vec::new(),
                    guidance_card_ids: Vec::new(),
                    related_installed_or_learned_asset_ids: session_recipe_draft_ids
                        .iter()
                        .chain(assembly_pattern_draft_ids.iter())
                        .take(if expanded { 16 } else { 4 })
                        .cloned()
                        .collect(),
                });
            }
        }
    }
    no_curated_paths.sort_by(|a, b| a.element_class.cmp(&b.element_class));
    let no_curated_path_count = no_curated_paths.len();
    no_curated_paths.truncate(gap_limit);
    let curated_gap_route = (!no_curated_paths.is_empty()).then(|| CuratedGapRoute {
        applies_to: "no_curated_paths".into(),
        suggested_next_tool: "request_corpus_expansion".into(),
        gap_record_is_terminal: false,
        required_next_tools: curated_gap_required_next_tools(),
        completion_criteria: curated_gap_completion_criteria(),
        guidance_card_id_fields: vec![
            "must_read_guidance_card_ids".into(),
            "already_read_guidance_card_ids".into(),
        ],
    });

    let summary = CapabilitySnapshotSummary {
        element_class_count: element_class_ids.len(),
        recipe_family_count: recipe_family_ids.len(),
        session_recipe_draft_count: session_recipe_draft_ids.len(),
        assembly_pattern_draft_count: assembly_pattern_draft_ids.len(),
        parametric_type_count: parametric_type_ids.len(),
        catalog_provider_count: catalog_provider_ids.len(),
        generation_prior_count: generation_prior_ids.len(),
        constraint_count: constraint_ids.len(),
        corpus_gap_count: corpus_gap_ids.len(),
        source_count: source_ids.len(),
        curated_manifest_count: curated_manifest_ids.len(),
        material_spec_count: material_spec_ids.len(),
        material_count: material_ids.len(),
        agent_skill_count: agent_skill_ids.len(),
        // Released reference records live only in the cloud skill index; the
        // serving tool adds them (see `get_capability_snapshot_tool`).
        agent_skill_reference_record_count: 0,
        agent_skill_shared_count: 0,
        no_curated_path_count,
    };

    let computed = CapabilitySnapshotComputed {
        element_class_ids: take_ids(element_class_ids),
        recipe_family_ids: take_ids(recipe_family_ids),
        session_recipe_draft_ids: take_ids(session_recipe_draft_ids),
        assembly_pattern_draft_ids: take_ids(assembly_pattern_draft_ids),
        parametric_type_ids: take_ids(parametric_type_ids),
        catalog_provider_ids: take_ids(catalog_provider_ids),
        generation_prior_ids: take_ids(generation_prior_ids),
        constraint_ids: take_ids(constraint_ids),
        corpus_gap_ids: take_ids(corpus_gap_ids),
        source_ids: take_ids(source_ids),
        curated_manifest_ids: take_ids(curated_manifest_ids),
        material_spec_ids: take_ids(material_spec_ids),
        material_ids: take_ids(material_ids),
        agent_skill_ids: take_ids(agent_skill_ids),
        corpus_revisions: Default::default(),
        maturity_flags: vec![
            "computed:registry_counts".into(),
            "computed:no_curated_path_summaries".into(),
            "guidance_override:does_not_unlock_promotion".into(),
            "evidence_backed:empty_until_runtime_evidence_refs_land".into(),
        ],
    };

    let mut computed = computed;
    computed.corpus_revisions = snapshot_corpus_revisions(world, &computed);
    let mut snapshot = CapabilitySnapshotInfo {
        snapshot_version: 1,
        expanded,
        size_budget_bytes: 16 * 1024,
        estimated_json_bytes: 0,
        summary,
        computed,
        evidence_backed: Vec::new(),
        guidance_overrides,
        no_curated_paths,
        curated_gap_route,
        must_read_guidance_card_ids,
        must_read_agent_skill_ids,
        // Read state is session state; the serving tool projects it through the
        // guidance read ledger (see `get_capability_snapshot_tool`).
        already_read_guidance_card_ids: Vec::new(),
        already_read_agent_skill_ids: Vec::new(),
        optional_guidance,
        must_read_before_mutation_card_ids,
        next_tools: capability_snapshot_next_tools(),
    };
    // The default snapshot is an onboarding handshake with a hard byte budget,
    // not merely an item-count target. Preserve the authoritative total in
    // `summary` and deterministically trim only trailing summaries until the
    // encoded response fits. Expanded diagnostic snapshots stay complete.
    loop {
        // A shared route with nothing to route is dead weight.
        if snapshot.no_curated_paths.is_empty() {
            snapshot.curated_gap_route = None;
        }
        let previous_estimate = snapshot.estimated_json_bytes;
        snapshot.estimated_json_bytes = serde_json::to_vec(&snapshot)
            .map(|bytes| bytes.len())
            .unwrap_or_default();
        if snapshot.estimated_json_bytes != previous_estimate {
            continue;
        }
        if snapshot.expanded || snapshot.estimated_json_bytes <= snapshot.size_budget_bytes {
            break;
        }
        if snapshot.no_curated_paths.is_empty() {
            // Provenance is still one expanded call away; say so once.
            if snapshot.computed.corpus_revisions.is_empty() {
                break;
            }
            snapshot.computed.corpus_revisions.clear();
            snapshot
                .computed
                .maturity_flags
                .push("truncated:corpus_revisions(read expanded=true)".into());
            snapshot.estimated_json_bytes = 0;
            continue;
        }
        snapshot.no_curated_paths.pop();
        snapshot.estimated_json_bytes = 0;
    }
    snapshot
}

/// Corpus revisions behind the ids a snapshot lists, keyed by id field.
#[cfg(feature = "model-api")]
fn snapshot_corpus_revisions(
    world: &World,
    computed: &CapabilitySnapshotComputed,
) -> std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>> {
    use crate::plugins::knowledge_cloud::{corpus_release, recipe_corpus_release, CorpusRelease};
    let of = |kind: &'static str| move |world: &World, id: &str| corpus_release(world, kind, id);
    let groups: [(
        &str,
        &[String],
        &dyn Fn(&World, &str) -> Option<CorpusRelease>,
    ); 7] = [
        (
            "element_class_ids",
            &computed.element_class_ids,
            &of("element_class.v1"),
        ),
        (
            "recipe_family_ids",
            &computed.recipe_family_ids,
            &recipe_corpus_release,
        ),
        (
            "parametric_type_ids",
            &computed.parametric_type_ids,
            &of("parametric_type.v1"),
        ),
        (
            "catalog_provider_ids",
            &computed.catalog_provider_ids,
            &of("catalog.v1"),
        ),
        (
            "generation_prior_ids",
            &computed.generation_prior_ids,
            &of("generation_prior.v1"),
        ),
        (
            "constraint_ids",
            &computed.constraint_ids,
            &of("constraint_rule.v1"),
        ),
        ("material_ids", &computed.material_ids, &of("material.v1")),
    ];
    groups
        .into_iter()
        .filter_map(|(field, ids, lookup)| {
            let served: std::collections::BTreeMap<_, _> = ids
                .iter()
                .filter_map(|id| Some((id.clone(), lookup(world, id)?.revision.content_hash)))
                .collect();
            (!served.is_empty()).then(|| (field.to_string(), served))
        })
        .collect()
}

/// Canonical `next_tools` steering list for the capability snapshot. The
/// serving tool handler filters it to the session's active capability profile
/// (see `get_capability_snapshot_tool`); every entry must stay inside the
/// default `authoring` profile so default sessions get the full steer
/// unfiltered (enforced by a membership test).
#[cfg(feature = "model-api")]
fn capability_snapshot_next_tools() -> Vec<String> {
    [
        "get_refinement_overview",
        "component.find_fallback",
        "component.continuations",
        "list_edit_requests",
        "preview_edit_plan",
        "inspect_edit_plan",
        "apply_edit_plan",
        "list_element_classes",
        "discover_curated_paths",
        "select_recipe",
        "plan_refinement_goal",
        "list_refinement_goals",
        "parametric.list_types",
        "list_corpus_gaps",
        "request_corpus_expansion",
        "search_corpus_knowledge",
        "get_harness_incident_status",
        "report_harness_retry_outcome",
        "materialize_learned_asset",
        "definition.create",
        "definition.instantiate",
        "definition.instantiate_hosted",
        "bim_void.declare_for_definition",
        "bim_void.plan_placement",
        "list_guidance_cards",
        "get_guidance_card",
        "list_agent_skills",
        "find_agent_skills",
        "get_agent_skill",
        "get_authoring_guidance",
    ]
    .map(String::from)
    .to_vec()
}

#[cfg(feature = "model-api")]
fn curated_gap_required_next_tools() -> Vec<String> {
    [
        "request_corpus_expansion",
        "get_harness_incident_status",
        "get_agent_corpus_status",
        "search_corpus_knowledge",
        "discover_curated_paths",
        "report_harness_retry_outcome",
    ]
    .map(String::from)
    .to_vec()
}

#[cfg(feature = "model-api")]
fn curated_gap_completion_criteria() -> Vec<String> {
    vec![
        "Gap is recorded; local-only capture is not a queued curator repair.".into(),
        "Talos's curator acquires grounded knowledge, independently evaluates a candidate and releases an immutable remedy.".into(),
        "Reference coverage and executable authoring coverage are separate: a grounding passage does not close a missing geometry or engineering path.".into(),
        "The user's agent rediscovers the released path and plans a fresh attempt against the current model; no failed edit is replayed automatically.".into(),
        "Report the actual retry outcome; geometry requires an executable path, validation and screenshot review.".into(),
    ]
}

#[cfg(feature = "model-api")]
fn recipe_draft_has_materialization_path(
    draft: &crate::plugins::recipe_drafts::RecipeDraftArtifact,
) -> bool {
    let has_geometry_claim = draft
        .runtime_claims
        .iter()
        .any(|claim| claim.claim_id == "geometry_emission" && claim.is_evidence_backed());
    has_geometry_claim && draft.draft_script.get("parametric_create").is_some()
}

#[cfg(feature = "model-api")]
fn element_class_alias_target(
    registry: &crate::capability_registry::CapabilityRegistry,
    class_id: &crate::capability_registry::ElementClassId,
) -> Option<crate::capability_registry::ElementClassId> {
    let descriptor = registry.element_class_descriptor(class_id)?;
    let alias = descriptor
        .description
        .split_once("Alias of `")
        .and_then(|(_, tail)| tail.split_once('`'))
        .map(|(alias, _)| alias.trim())
        .filter(|alias| !alias.is_empty())?;
    let alias_id = crate::capability_registry::ElementClassId(alias.to_string());
    registry
        .element_class_descriptor(&alias_id)
        .is_some()
        .then_some(alias_id)
}

#[cfg(feature = "model-api")]
fn recipe_lookup_class_ids(
    registry: &crate::capability_registry::CapabilityRegistry,
    element_class: &str,
) -> Vec<crate::capability_registry::ElementClassId> {
    let class_id = crate::capability_registry::ElementClassId(element_class.to_string());
    let mut classes = vec![class_id.clone()];
    if let Some(alias_id) = element_class_alias_target(registry, &class_id) {
        if !classes.iter().any(|existing| existing == &alias_id) {
            classes.push(alias_id);
        }
    }
    classes
}

#[cfg(feature = "model-api")]
pub fn handle_list_recipe_families(
    world: &World,
    element_class: Option<String>,
) -> Vec<RecipeFamilyInfo> {
    handle_list_recipe_families_with_options(world, element_class, false)
}

/// [`handle_list_recipe_families_with_options_unstamped`] with every entry's corpus release filled in.
#[cfg(feature = "model-api")]
pub fn handle_list_recipe_families_with_options(
    world: &World,
    element_class: Option<String>,
    include_session_drafts: bool,
) -> Vec<RecipeFamilyInfo> {
    let mut families = handle_list_recipe_families_with_options_unstamped(
        world,
        element_class,
        include_session_drafts,
    );
    crate::plugins::knowledge_cloud::stamp_corpus_releases(world, &mut families);
    families
}

#[cfg(feature = "model-api")]
fn handle_list_recipe_families_with_options_unstamped(
    world: &World,
    element_class: Option<String>,
    include_session_drafts: bool,
) -> Vec<RecipeFamilyInfo> {
    use crate::capability_registry::{CapabilityRegistry, ElementClassId};
    use crate::plugins::recipe_drafts::{RecipeDraftRegistry, RecipeDraftStatus};

    let lookup_filters = world
        .get_resource::<CapabilityRegistry>()
        .map(|registry| match element_class.as_deref() {
            Some(class) => recipe_lookup_class_ids(registry, class),
            None => Vec::new(),
        })
        .unwrap_or_else(|| {
            element_class
                .as_deref()
                .map(|class| vec![ElementClassId(class.to_string())])
                .unwrap_or_default()
        });

    let mut families: Vec<RecipeFamilyInfo> = world
        .get_resource::<CapabilityRegistry>()
        .map(|registry| {
            let descriptors = if element_class.is_some() {
                lookup_filters
                    .iter()
                    .flat_map(|filter| registry.recipe_family_descriptors(Some(filter)))
                    .collect::<Vec<_>>()
            } else {
                registry.recipe_family_descriptors(None)
            };
            descriptors
                .into_iter()
                .map(|d| RecipeFamilyInfo {
                    corpus_release: None,
                    id: d.id.0.clone(),
                    target_class: d.target_class.0.clone(),
                    label: d.label.clone(),
                    description: d.description.clone(),
                    supported_refinement_levels: d
                        .supported_refinement_levels
                        .iter()
                        .map(|s| s.as_str().to_string())
                        .collect(),
                    parameters: d
                        .parameters
                        .iter()
                        .map(|p| RecipeParameterInfo {
                            name: p.name.clone(),
                            value_schema: p.value_schema.clone(),
                            default: p.default.clone(),
                        })
                        .collect(),
                    is_session_draft: false,
                    // Shipped native descriptors have a registered generate fn
                    // by definition — they are only visible through this path
                    // when their plugin is loaded, so executable is always true.
                    executable: true,
                    execution_path: Some("instantiate_recipe".into()),
                })
                .collect()
        })
        .unwrap_or_default();

    // Keep list_recipe_families consistent with select_recipe for the
    // artifact-backed execution path. Product apps often mirror shipped native
    // descriptors into RecipeArtifactRegistry while the native CapabilityRegistry
    // is not the public source a client sees. Region-scoped learned artifacts
    // are intentionally not listed here because this request has no context
    // field; callers should use select_recipe/discover_curated_paths with a
    // jurisdiction/region scope to retrieve those progressively.
    if let Some(artifact_registry) = world.get_resource::<crate::curation::RecipeArtifactRegistry>()
    {
        let mut emitted: std::collections::HashSet<String> =
            families.iter().map(|family| family.id.clone()).collect();
        for (_asset_id, artifact) in artifact_registry.entries.iter().filter(|(_, artifact)| {
            element_class.as_deref().is_none_or(|_| {
                lookup_filters
                    .iter()
                    .any(|class| artifact.target_class == class.0)
            }) && artifact.meta.provenance.jurisdiction.is_none()
        }) {
            let family_id = artifact.execution_family_id().0;
            if !emitted.insert(family_id.clone()) {
                continue;
            }
            let parameters = match artifact.body.script() {
                Some(script) => {
                    params_from_schema(&script.parameter_schema, Some(&script.parameter_defaults))
                }
                None => params_from_schema(&artifact.parameter_schema, None),
            };
            families.push(RecipeFamilyInfo {
                corpus_release: None,
                id: family_id,
                target_class: artifact.target_class.clone(),
                label: artifact
                    .meta
                    .provenance
                    .rationale
                    .clone()
                    .unwrap_or_else(|| artifact.target_class.clone()),
                description: artifact
                    .meta
                    .provenance
                    .rationale
                    .clone()
                    .unwrap_or_else(|| artifact.target_class.clone()),
                supported_refinement_levels: artifact
                    .supported_refinement_states
                    .iter()
                    .map(|state| state.as_str().to_string())
                    .collect(),
                parameters,
                is_session_draft: false,
                executable: true,
                execution_path: Some("instantiate_recipe".into()),
            });
        }
    }

    if include_session_drafts {
        if let Some(registry) = world.get_resource::<RecipeDraftRegistry>() {
            let drafts = if element_class.is_some() {
                lookup_filters
                    .iter()
                    .flat_map(|class| {
                        registry.list(Some(class.0.as_str()), Some(RecipeDraftStatus::Installed))
                    })
                    .collect::<Vec<_>>()
            } else {
                registry.list(None, Some(RecipeDraftStatus::Installed))
            };
            families.extend(drafts.into_iter().map(|draft| {
                let executable = recipe_draft_has_materialization_path(&draft);
                RecipeFamilyInfo {
                    corpus_release: None,
                    id: draft.id,
                    target_class: draft.target_class,
                    label: draft.label,
                    description: draft.description,
                    supported_refinement_levels: draft.supported_refinement_levels,
                    parameters: draft
                        .parameters
                        .into_iter()
                        .map(|parameter| RecipeParameterInfo {
                            name: parameter.name,
                            value_schema: parameter.value_schema,
                            default: parameter.default,
                        })
                        .collect(),
                    is_session_draft: true,
                    executable,
                    execution_path: executable.then(|| "materialize_learned_asset".to_string()),
                }
            }));
        }
    }

    families
}

#[cfg(feature = "model-api")]
/// Extract `RecipeParameterInfo`s from a JSON-Schema object value.
///
/// Reads parameter names + per-property value schemas from
/// `schema["properties"]`. Defaults are taken from `defaults` when supplied
/// (the AuthoringScript `parameter_defaults` map, which the replay engine
/// actually merges), otherwise from a top-level `schema["defaults"]` map or a
/// per-property `"default"` key. Domain-neutral: it interprets only the
/// generic schema shape, never the meaning of any parameter.
#[cfg(feature = "model-api")]
fn params_from_schema(
    schema: &serde_json::Value,
    defaults: Option<&std::collections::BTreeMap<String, serde_json::Value>>,
) -> Vec<RecipeParameterInfo> {
    let Some(props) = schema.get("properties").and_then(|p| p.as_object()) else {
        return Vec::new();
    };
    let schema_defaults = schema.get("defaults").and_then(|d| d.as_object());
    props
        .iter()
        .map(|(name, value_schema)| {
            let default = defaults
                .and_then(|d| d.get(name).cloned())
                .or_else(|| schema_defaults.and_then(|d| d.get(name).cloned()))
                .or_else(|| value_schema.get("default").cloned());
            RecipeParameterInfo {
                name: name.clone(),
                value_schema: value_schema.clone(),
                default,
            }
        })
        .collect()
}

/// Build the `how_to_instantiate` hint, enumerating known parameter names
/// (with defaults) so a caller can pass them without trial-and-error.
#[cfg(feature = "model-api")]
fn instantiate_hint(
    family_id: &str,
    target_class: &str,
    target_state: crate::plugins::refinement::RefinementState,
    parameters: &[RecipeParameterInfo],
) -> String {
    let call = |parameters: &str| {
        format!(
            "Call instantiate_recipe {{ family_id: {family_id:?}, target_class: {target_class:?}, target_state: {:?}, {parameters} }}",
            target_state.as_str()
        )
    };
    if parameters.is_empty() {
        return call(INSTANTIATE_HINT_PARAMETERS_PLACEHOLDER);
    }
    format!(
        "{}{INSTANTIATE_HINT_DEFAULTS_NOTE}",
        call(&instantiate_hint_parameters(parameters))
    )
}

#[cfg(feature = "model-api")]
const INSTANTIATE_HINT_PARAMETERS_PLACEHOLDER: &str = "parameters: {...}";
#[cfg(feature = "model-api")]
const INSTANTIATE_HINT_DEFAULTS_NOTE: &str = " (omitted params fall back to the defaults shown)";
#[cfg(feature = "model-api")]
const INSTANTIATE_HINT_OMITTED_NOTE: &str =
    " (parameters omitted here: read them through omitted_detail.retrieve first)";

#[cfg(feature = "model-api")]
fn instantiate_hint_parameters(parameters: &[RecipeParameterInfo]) -> String {
    let rendered: Vec<String> = parameters
        .iter()
        .map(|p| match &p.default {
            Some(d) => format!("{}={}", p.name, d),
            None => format!("{}=<required>", p.name),
        })
        .collect();
    format!("parameters: {{ {} }}", rendered.join(", "))
}

/// Recipe paths whose full parameter schema stays inline in
/// `discover_curated_paths`; lower-ranked entries carry an exact route.
#[cfg(feature = "model-api")]
pub(crate) const DISCOVERY_RECIPE_PARAMETER_DETAIL_LIMIT: usize = 3;

/// Longest label kept on a lower-ranked discovery entry whose route returns it.
#[cfg(feature = "model-api")]
pub(crate) const DISCOVERY_COMPACT_LABEL_CHARS: usize = 120;

/// Bound a discovery response: below the top-ranked entries, replace each
/// parameter schema (and shorten an overlong label) behind a
/// `list_recipe_families { family_id }` route, but only when that route returns
/// exactly the omitted detail. Anything the route cannot reproduce (for example
/// a region-scoped artifact) stays inline.
#[cfg(feature = "model-api")]
fn bound_recipe_ranking_detail(world: &World, rankings: &mut [RecipeRankingInfo]) {
    if rankings.len() <= DISCOVERY_RECIPE_PARAMETER_DETAIL_LIMIT {
        return;
    }
    let families = handle_list_recipe_families_with_options(world, None, true);
    for ranking in rankings
        .iter_mut()
        .skip(DISCOVERY_RECIPE_PARAMETER_DETAIL_LIMIT)
    {
        let mut routed = families.iter().filter(|family| {
            family.id == ranking.id && (ranking.is_session_draft || !family.is_session_draft)
        });
        let (Some(family), None) = (routed.next(), routed.next()) else {
            continue;
        };
        let mut fields = Vec::new();
        let mut parameter_count = 0;
        if !ranking.parameters.is_empty() && family.parameters == ranking.parameters {
            let inline = instantiate_hint_parameters(&ranking.parameters);
            if ranking.how_to_instantiate.contains(&inline) {
                ranking.how_to_instantiate = ranking
                    .how_to_instantiate
                    .replace(&inline, INSTANTIATE_HINT_PARAMETERS_PLACEHOLDER)
                    .replace(
                        INSTANTIATE_HINT_DEFAULTS_NOTE,
                        INSTANTIATE_HINT_OMITTED_NOTE,
                    );
            }
            parameter_count = std::mem::take(&mut ranking.parameters).len();
            fields.push("parameters".to_string());
        }
        if family.label == ranking.label
            && ranking.label.chars().count() > DISCOVERY_COMPACT_LABEL_CHARS
        {
            ranking.label = ranking
                .label
                .chars()
                .take(DISCOVERY_COMPACT_LABEL_CHARS)
                .chain(std::iter::once('…'))
                .collect();
            fields.push("label".to_string());
        }
        if fields.is_empty() {
            continue;
        }
        let mut arguments = serde_json::json!({ "family_id": ranking.id });
        if ranking.is_session_draft {
            arguments["include_session_drafts"] = serde_json::Value::Bool(true);
        }
        ranking.omitted_detail = Some(OmittedRecipeDetail {
            fields,
            parameter_count,
            retrieve: DetailRoute {
                tool: "list_recipe_families".into(),
                arguments,
            },
        });
    }
}

/// Path kind that serves full `curated_assets` entries; others repeat them compactly.
#[cfg(feature = "model-api")]
pub(crate) const CURATED_ASSETS_OWNER_PATH_KIND: &str = "recipe";
/// Path kind that serves full `parametric_types` entries; others repeat them compactly.
#[cfg(feature = "model-api")]
pub(crate) const PARAMETRIC_TYPES_OWNER_PATH_KIND: &str = "parametric";

/// Compact a section this path kind does not own, and say so explicitly with
/// the exact call that returns its full entries.
#[cfg(feature = "model-api")]
fn compact_shared_section<T>(
    request: &CuratedPathDiscoveryRequest,
    path_kind: &str,
    section: &str,
    owner_path_kind: &str,
    entries: &mut [T],
    omitted_fields: &[&str],
    note: &str,
    compact: impl FnMut(&mut T),
) -> Option<CompactSectionRef> {
    if path_kind == owner_path_kind || entries.is_empty() {
        return None;
    }
    entries.iter_mut().for_each(compact);
    let mut arguments = serde_json::json!({ "path_kind": owner_path_kind });
    if let Some(element_class) = &request.element_class {
        arguments["element_class"] = element_class.as_str().into();
    }
    if let Some(query) = &request.query {
        arguments["query"] = query.as_str().into();
    }
    if !request.context.is_null() {
        arguments["context"] = request.context.clone();
    }
    Some(CompactSectionRef {
        section: section.into(),
        owner_path_kind: owner_path_kind.into(),
        entries: entries.len(),
        omitted_fields: omitted_fields
            .iter()
            .map(|field| field.to_string())
            .collect(),
        note: note.into(),
        retrieve: DetailRoute {
            tool: "discover_curated_paths".into(),
            arguments,
        },
    })
}

#[cfg(feature = "model-api")]
fn recipe_selection_query_terms(context: &serde_json::Value, element_class: &str) -> Vec<String> {
    let mut raw = Vec::new();
    for key in ["query", "prompt", "description", "brief"] {
        if let Some(value) = context.get(key) {
            match value {
                serde_json::Value::String(text) => raw.push(text.as_str()),
                serde_json::Value::Array(items) => {
                    for item in items {
                        if let Some(text) = item.as_str() {
                            raw.push(text);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    let class_tokens: std::collections::HashSet<String> = element_class
        .split(['_', '.', ' '])
        .filter(|token| token.len() >= 3)
        .map(|token| token.to_ascii_lowercase())
        .collect();
    let mut terms = Vec::new();
    for text in raw {
        for token in text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|token| token.chars().count() >= 3)
        {
            let token = token.to_lowercase();
            if CLASS_TOKEN_STOPWORDS.contains(&token.as_str()) || class_tokens.contains(&token) {
                continue;
            }
            if !terms.contains(&token) {
                terms.push(token);
            }
        }
    }
    terms
}

#[cfg(feature = "model-api")]
fn requested_jurisdiction(context: &serde_json::Value) -> Option<String> {
    ["jurisdiction", "region", "locale"]
        .into_iter()
        .filter_map(|key| context.get(key))
        .find_map(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_ascii_uppercase())
}

#[cfg(feature = "model-api")]
fn jurisdiction_matches_request(asset_jurisdiction: Option<&str>, requested: Option<&str>) -> bool {
    match (asset_jurisdiction, requested) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(asset), Some(requested)) => asset.eq_ignore_ascii_case(requested),
    }
}

#[cfg(feature = "model-api")]
fn recipe_query_relevance_boost(id: &str, label: &str, query_terms: &[String]) -> f32 {
    if query_terms.is_empty() {
        return 0.0;
    }
    let haystack = format!("{} {}", id.to_lowercase(), label.to_lowercase());
    let matches = query_terms
        .iter()
        .filter(|term| haystack.contains(term.as_str()))
        .count() as f32;
    (matches * 0.15).min(0.75)
}

/// [`handle_select_recipe_unstamped`] with every entry's corpus release filled in.
#[cfg(feature = "model-api")]
pub fn handle_select_recipe(
    world: &World,
    element_class: String,
    context: serde_json::Value,
) -> ApiResult<Vec<RecipeRankingInfo>> {
    let mut rankings = handle_select_recipe_unstamped(world, element_class, context)?;
    crate::plugins::knowledge_cloud::stamp_corpus_releases(world, &mut rankings);
    Ok(rankings)
}

#[cfg(feature = "model-api")]
fn handle_select_recipe_unstamped(
    world: &World,
    element_class: String,
    context: serde_json::Value,
) -> ApiResult<Vec<RecipeRankingInfo>> {
    use crate::capability_registry::{CapabilityRegistry, ElementClassId};
    use crate::plugins::recipe_drafts::RecipeDraftRegistry;
    use crate::plugins::refinement::RefinementState;

    let include_session_drafts = context
        .get("include_session_drafts")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let registry = world.get_resource::<CapabilityRegistry>();
    if registry.is_none() && !include_session_drafts {
        return Err("CapabilityRegistry not found".to_string());
    }

    let class_id = ElementClassId(element_class.clone());
    let lookup_class_ids = registry
        .map(|registry| recipe_lookup_class_ids(registry, &element_class))
        .unwrap_or_else(|| vec![class_id.clone()]);

    // Optionally filter by target_state from the context object.
    let target_state: Option<RefinementState> = context
        .get("target_state")
        .and_then(|v| v.as_str())
        .and_then(RefinementState::from_str);
    let requested_jurisdiction = requested_jurisdiction(&context);

    // PP76: consult registered GenerationPriorDescriptors scoped to
    // RecipeSelection for this element class.  Each prior is called with the
    // evaluation context derived from the request JSON; the resulting weights
    // are multiplied together (all priors must agree).  If no priors match,
    // weight defaults to 1.0 (neutral — original PP71 behaviour).
    //
    // The terrain_slope_foundation prior registered by talos3d-architecture-core
    // reproduces the behaviour previously hard-coded here (the PP72 TODO stub).
    use crate::capability_registry::{PriorContext, PriorScope};

    let prior_context = PriorContext::from_json(&context);
    let query_terms = recipe_selection_query_terms(&context, &element_class);
    let recipe_selection_priors: Vec<_> = registry
        .map(|registry| {
            registry
                .generation_prior_descriptors(Some(&class_id))
                .into_iter()
                .filter(|d| matches!(&d.scope, PriorScope::RecipeSelection { .. }))
                .collect()
        })
        .unwrap_or_default();

    let mut viable: Vec<RecipeRankingInfo> = registry
        .map(|registry| {
            lookup_class_ids
                .iter()
                .flat_map(|lookup_class| registry.recipe_family_descriptors(Some(lookup_class)))
                .filter(|d| {
                    recipe_supports_requested_or_lower_state(
                        &d.supported_refinement_levels,
                        target_state,
                    )
                })
                .filter_map(|d| {
                    // Evaluate all applicable priors for this recipe family.  A prior
                    // is applicable when its scope matches either "all families for the
                    // class" (recipe_family: None) or exactly this family.
                    let weight = recipe_selection_priors
                        .iter()
                        .filter(|p| match &p.scope {
                            PriorScope::RecipeSelection { recipe_family, .. } => {
                                recipe_family.is_none()
                                    || recipe_family.as_ref().map(|rf| rf.0.as_str())
                                        == Some(d.id.0.as_str())
                            }
                            _ => false,
                        })
                        .map(|p| (p.prior_fn)(&prior_context).weight)
                        .fold(1.0_f32, |acc, w| acc * w);
                    let mut weight =
                        weight + recipe_query_relevance_boost(&d.id.0, &d.label, &query_terms);
                    let exact_target_state = recipe_exact_target_state_match(
                        &d.supported_refinement_levels,
                        target_state,
                    );
                    if !exact_target_state {
                        weight *= 0.45;
                    }
                    if weight <= 0.0 {
                        return None;
                    }
                    let parameters: Vec<RecipeParameterInfo> = d
                        .parameters
                        .iter()
                        .map(|p| RecipeParameterInfo {
                            name: p.name.clone(),
                            value_schema: p.value_schema.clone(),
                            default: p.default.clone(),
                        })
                        .collect();
                    let hint_target_state =
                        instantiate_hint_target_state(target_state, &d.supported_refinement_levels);
                    Some(RecipeRankingInfo {
                        corpus_release: None,
                        omitted_detail: None,
                        how_to_instantiate: instantiate_hint(
                            &d.id.0,
                            &d.target_class.0,
                            hint_target_state,
                            &parameters,
                        ),
                        id: d.id.0.clone(),
                        target_class: d.target_class.0.clone(),
                        label: d.label.clone(),
                        weight,
                        is_session_draft: false,
                        executable: true,
                        execution_path: Some("instantiate_recipe".into()),
                        parameters,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    if include_session_drafts {
        if let Some(registry) = world.get_resource::<RecipeDraftRegistry>() {
            viable.extend(
                lookup_class_ids
                    .iter()
                    .flat_map(|lookup_class| registry.installed_for_class(&lookup_class.0))
                    .filter(|draft| {
                        jurisdiction_matches_request(
                            draft.jurisdiction.as_deref(),
                            requested_jurisdiction.as_deref(),
                        )
                    })
                    .filter(|draft| {
                        let supported: Vec<RefinementState> = draft
                            .supported_refinement_levels
                            .iter()
                            .filter_map(|state| RefinementState::from_str(state))
                            .collect();
                        recipe_supports_requested_or_lower_state(&supported, target_state)
                    })
                    .map(|draft| {
                        let supported: Vec<RefinementState> = draft
                            .supported_refinement_levels
                            .iter()
                            .filter_map(|state| RefinementState::from_str(state))
                            .collect();
                        let executable = recipe_draft_has_materialization_path(&draft);
                        let execution_path =
                            executable.then(|| "materialize_learned_asset".to_string());
                        let how_to_instantiate = if executable {
                            format!(
                                "Call materialize_learned_asset {{ asset_id: {:?}, overrides: {{...}} }}; do not call instantiate_recipe for session drafts",
                                draft.meta.id.as_str()
                            )
                        } else {
                            format!(
                                "Draft only — use get_recipe_draft {{ recipe_draft_id: {:?} }} to review; not executable until it has draft_script.parametric_create plus an evidence-backed geometry_emission runtime claim",
                                draft.id
                            )
                        };
                        let relevance_boost =
                            recipe_query_relevance_boost(&draft.id, &draft.label, &query_terms);
                        let exact_target_state =
                            recipe_exact_target_state_match(&supported, target_state);
                        let mut weight = if executable { 0.75 } else { 0.25 } + relevance_boost;
                        if !exact_target_state {
                            weight *= 0.45;
                        }
                        RecipeRankingInfo { corpus_release: None,
                            omitted_detail: None,
                            how_to_instantiate,
                            id: draft.id,
                            target_class: draft.target_class,
                            label: draft.label,
                            // Executable learned assets still rank below shipped recipes;
                            // non-executable drafts are consultable only.
                            weight,
                            is_session_draft: true,
                            executable,
                            execution_path,
                            parameters: draft
                                .parameters
                                .into_iter()
                                .map(|parameter| RecipeParameterInfo {
                                    name: parameter.name,
                                    value_schema: parameter.value_schema,
                                    default: parameter.default,
                                })
                                .collect(),
                        }
                    }),
            );
        }
    }

    // Change 1 — surface installed RecipeArtifactRegistry recipes.
    //
    // Installed `AuthoringScript` recipes (registered via
    // `install_recipe_from_session_export`) live in `RecipeArtifactRegistry`
    // but are invisible through `CapabilityRegistry.recipe_family_descriptors`
    // (which only contains shipped native recipes). Without this block, an
    // agent that installs a `roof_system` recipe and then calls
    // `select_recipe{element_class:"roof_system"}` would still get an empty
    // result.
    //
    // We build a set of ids already emitted (from native families above) and
    // only add artifacts not yet present — deduplication guard.
    {
        let already_emitted: std::collections::HashSet<String> =
            viable.iter().map(|r| r.id.clone()).collect();

        if let Some(artifact_registry) =
            world.get_resource::<crate::curation::RecipeArtifactRegistry>()
        {
            for (_asset_id, artifact) in lookup_class_ids
                .iter()
                .flat_map(|lookup_class| artifact_registry.artifacts_for_class(&lookup_class.0))
            {
                if !jurisdiction_matches_request(
                    artifact
                        .meta
                        .provenance
                        .jurisdiction
                        .as_ref()
                        .map(|jurisdiction| jurisdiction.as_str()),
                    requested_jurisdiction.as_deref(),
                ) {
                    continue;
                }
                if let Some(ts) = target_state {
                    if !recipe_supports_requested_or_lower_state(
                        &artifact.supported_refinement_states,
                        Some(ts),
                    ) {
                        continue;
                    }
                }

                // Derive a family id from the asset id (e.g. `installed_recipe/foo` → `foo`).
                let family_id = artifact.execution_family_id().0;

                if already_emitted.contains(&family_id) {
                    continue;
                }

                let prior_weight = recipe_selection_priors
                    .iter()
                    .filter(|p| match &p.scope {
                        PriorScope::RecipeSelection { recipe_family, .. } => {
                            recipe_family.is_none()
                                || recipe_family.as_ref().map(|rf| rf.0.as_str())
                                    == Some(family_id.as_str())
                        }
                        _ => false,
                    })
                    .map(|p| (p.prior_fn)(&prior_context).weight)
                    .fold(1.0_f32, |acc, w| acc * w);
                if prior_weight <= 0.0 {
                    continue;
                }

                // Surface the recipe's declared parameters so a caller can
                // pass them up front. AuthoringScript bodies carry the schema
                // (+ defaults) under `script`; native bodies mirror it on the
                // artifact's top-level `parameter_schema`.
                let parameters = match artifact.body.script() {
                    Some(script) => params_from_schema(
                        &script.parameter_schema,
                        Some(&script.parameter_defaults),
                    ),
                    None => params_from_schema(&artifact.parameter_schema, None),
                };
                let hint_target_state = instantiate_hint_target_state(
                    target_state,
                    &artifact.supported_refinement_states,
                );
                let exact_target_state = recipe_exact_target_state_match(
                    &artifact.supported_refinement_states,
                    target_state,
                );

                viable.push(RecipeRankingInfo {
                    corpus_release: None,
                    omitted_detail: None,
                    how_to_instantiate: instantiate_hint(
                        &family_id,
                        &artifact.target_class,
                        hint_target_state,
                        &parameters,
                    ),
                    id: family_id.clone(),
                    target_class: artifact.target_class.clone(),
                    label: artifact
                        .meta
                        .provenance
                        .rationale
                        .clone()
                        .unwrap_or_else(|| artifact.target_class.clone()),
                    // Installed/learned recipes rank slightly below shipped ones.
                    weight: {
                        let mut weight = (0.9 * prior_weight)
                            + recipe_query_relevance_boost(
                                &family_id,
                                artifact
                                    .meta
                                    .provenance
                                    .rationale
                                    .as_deref()
                                    .unwrap_or(&artifact.target_class),
                                &query_terms,
                            );
                        if !exact_target_state {
                            weight *= 0.45;
                        }
                        weight
                    },
                    is_session_draft: false,
                    executable: true,
                    execution_path: Some("instantiate_recipe".into()),
                    parameters,
                });
            }
        }
    }

    // Sort descending by weight so the highest-weight recipe comes first.
    viable.sort_by(|a, b| {
        b.weight
            .partial_cmp(&a.weight)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    Ok(viable)
}

/// Generic class-suffix tokens that are NOT discriminating: they are shared
/// across unrelated element classes (`roof_system`, `foundation_system`) and a
/// dotted type id like `architecture.roof.system.gable` contains them too, so
/// matching on them yields false positives (e.g. `foundation_system` returning
/// the gable roof type). They are stripped before matching so only the head
/// noun (`roof`, `foundation`, `wall`) drives discovery.
#[cfg(feature = "model-api")]
const CLASS_TOKEN_STOPWORDS: &[&str] = &[
    "system",
    "assembly",
    "type",
    "element",
    "component",
    "member",
    "unit",
    "the",
    "and",
];

/// True when a parametric type (`id` + human `label`) should surface for an
/// element-class noun. The class is split on `_`/`.`/space into tokens; tokens
/// shorter than 3 chars or in [`CLASS_TOKEN_STOPWORDS`] are dropped, and a match
/// requires at least one remaining token to appear (case-insensitively) in the
/// id or label. A class made up entirely of stopwords/short tokens matches
/// nothing rather than everything.
#[cfg(feature = "model-api")]
fn parametric_class_token_match(class: &str, id: &str, label: &str) -> bool {
    let id_l = id.to_ascii_lowercase();
    let label_l = label.to_ascii_lowercase();
    class
        .split(['_', '.', ' '])
        .filter(|tok| tok.len() >= 3)
        .map(|tok| tok.to_ascii_lowercase())
        .filter(|tok| !CLASS_TOKEN_STOPWORDS.contains(&tok.as_str()))
        .any(|tok| id_l.contains(&tok) || label_l.contains(&tok))
}

/// [`handle_discover_curated_paths_unstamped`] with every entry's corpus release filled in.
#[cfg(feature = "model-api")]
pub fn handle_discover_curated_paths(
    world: &World,
    request: CuratedPathDiscoveryRequest,
) -> ApiResult<CuratedPathDiscoveryInfo> {
    let mut info = handle_discover_curated_paths_unstamped(world, request)?;
    crate::plugins::knowledge_cloud::stamp_corpus_releases(world, &mut info.recipe_rankings);
    crate::plugins::knowledge_cloud::stamp_corpus_releases(world, &mut info.parametric_types);
    crate::plugins::knowledge_cloud::stamp_corpus_releases(world, &mut info.definition_assets);
    crate::plugins::knowledge_cloud::stamp_corpus_releases(world, &mut info.curated_assets);
    crate::plugins::knowledge_cloud::stamp_corpus_releases(world, &mut info.generation_priors);
    Ok(info)
}

#[cfg(feature = "model-api")]
fn handle_discover_curated_paths_unstamped(
    world: &World,
    request: CuratedPathDiscoveryRequest,
) -> ApiResult<CuratedPathDiscoveryInfo> {
    use crate::capability_registry::{CapabilityRegistry, ElementClassId};
    use crate::curation::CuratedManifestRegistry;
    use crate::plugins::assembly_pattern_drafts::AssemblyPatternDraftRegistry;
    use crate::plugins::modeling::definition::DefinitionLibraryRegistry;
    use crate::plugins::recipe_drafts::RecipeDraftRegistry;
    use crate::relational::registry::ParametricRegistry;

    let path_kind = request
        .path_kind
        .as_deref()
        .map(str::trim)
        .filter(|kind| !kind.is_empty())
        .unwrap_or("recipe")
        .to_ascii_lowercase();
    let request_is_native_non_class = request.element_class.as_deref().is_some_and(|term| {
        matches!(
            resolve_element_class_term(world, term),
            ElementClassResolution::NativeNonClass { .. }
        )
    });
    let guidance_card_ids =
        guidance_card_ids_for_discovery(world, request.element_class.as_deref());
    let requested_jurisdiction = requested_jurisdiction(&request.context);
    let mut related_asset_ids = Vec::new();
    if let Some(registry) = world.get_resource::<RecipeDraftRegistry>() {
        related_asset_ids.extend(
            registry
                .snapshot()
                .into_iter()
                .filter(|draft| {
                    jurisdiction_matches_request(
                        draft.jurisdiction.as_deref(),
                        requested_jurisdiction.as_deref(),
                    )
                })
                .map(|draft| draft.meta.id.as_str().to_string()),
        );
    }
    if let Some(registry) = world.get_resource::<AssemblyPatternDraftRegistry>() {
        related_asset_ids.extend(
            registry
                .snapshot()
                .into_iter()
                .filter(|draft| {
                    jurisdiction_matches_request(
                        draft.jurisdiction.as_deref(),
                        requested_jurisdiction.as_deref(),
                    )
                })
                .map(|draft| draft.meta.id.as_str().to_string()),
        );
    }
    related_asset_ids.sort();
    related_asset_ids.truncate(12);

    let mut recipe_rankings = Vec::new();
    let mut parametric_types = Vec::new();
    let mut definition_assets = Vec::new();
    let mut curated_assets = discover_matching_curated_assets(
        world,
        world
            .get_resource::<CuratedManifestRegistry>()
            .into_iter()
            .flat_map(|registry| registry.iter()),
        request.element_class.as_deref(),
        requested_jurisdiction.as_deref(),
    );
    let mut generation_priors = Vec::new();

    // Surface the public parametric types whose id/label match an element-class
    // noun. The match is token-based, not a raw substring: an element class such
    // as `roof_system` is split on `_` into {`roof`, `system`} and matched
    // case-insensitively against the dotted type ids (`architecture.roof.*`) and
    // labels (`Gable Roof System`). A raw `id.contains("roof_system")` never
    // matched the dotted namespace, which is how the gable/truss roof knowledge
    // became invisible to an agent discovering by the `roof_system` noun.
    //
    let collect_parametric_types = |needle: Option<&str>| -> Vec<_> {
        world
            .get_resource::<ParametricRegistry>()
            .map(|registry| {
                registry
                    .list_public()
                    .into_iter()
                    .filter(|(id, label)| match needle {
                        None => true,
                        Some(class) => parametric_class_token_match(class, id, label),
                    })
                    .filter_map(|(id, _)| {
                        Some(crate::plugins::parametric_mcp::type_info(
                            registry.get(&id)?,
                            registry.placement_contract(&id),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };

    match path_kind.as_str() {
        "recipe" => {
            let mut context = request.context.clone();
            if let Some(query) = request.query.as_deref() {
                match &mut context {
                    serde_json::Value::Object(map) => {
                        map.entry("query".to_string())
                            .or_insert_with(|| serde_json::Value::String(query.to_string()));
                    }
                    _ => {
                        context = serde_json::json!({ "query": query });
                    }
                }
            }
            let element_classes = match request.element_class.as_ref() {
                Some(element_class) => vec![element_class.clone()],
                None => world
                    .get_resource::<CapabilityRegistry>()
                    .map(|registry| {
                        registry
                            .recipe_family_descriptors(None)
                            .into_iter()
                            .map(|descriptor| descriptor.target_class.0.clone())
                            .collect::<std::collections::BTreeSet<_>>()
                            .into_iter()
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default(),
            };
            for element_class in &element_classes {
                recipe_rankings.extend(handle_select_recipe(
                    world,
                    element_class.clone(),
                    context.clone(),
                )?);
            }
            recipe_rankings.sort_by(|left, right| {
                right
                    .weight
                    .partial_cmp(&left.weight)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| left.id.cmp(&right.id))
            });
            recipe_rankings.truncate(12);
            // Even on the default `recipe` query, surface matching parametric
            // types so a single discover_curated_paths call reveals the geometry
            // path (e.g. the gable roof system + its trusses for `roof_system`)
            // instead of reporting a bare no-curated-path that hides them.
            parametric_types = collect_parametric_types(request.element_class.as_deref());
            if !request_is_native_non_class
                && !recipe_rankings.iter().any(|ranking| ranking.executable)
                && !query_specific_parametric_beats_recipes(
                    request.query.as_deref(),
                    &parametric_types,
                    &recipe_rankings,
                )
            {
                if let Some(element_class) = request.element_class.as_ref() {
                    bridge_recipe_rankings_from_curated_targets(
                        world,
                        element_class,
                        &context,
                        request.query.as_deref(),
                        &curated_assets,
                        &mut recipe_rankings,
                    )?;
                }
            }
        }
        "parametric" => {
            curated_assets.retain(|asset| {
                curated_path_matches_request(world, asset, request.element_class.as_deref())
                    && jurisdiction_matches_request(
                        asset.jurisdiction.as_deref(),
                        requested_jurisdiction.as_deref(),
                    )
            });
            parametric_types = collect_parametric_types(request.element_class.as_deref());
        }
        "definition" => {
            definition_assets = world
                .get_resource::<DefinitionLibraryRegistry>()
                .map(|registry| {
                    let mut assets = Vec::new();
                    for library in registry.list() {
                        let mut resolver = world.try_definitions()
                            .map(|r| r.snapshot()).unwrap_or_default();
                        for definition in library.definitions.values() {
                            resolver.insert(definition.clone());
                        }

                        let curator_release = registry.curator_release(&library.id);
                        // A release declares the element classes it serves; those
                        // are part of what discovery matches, like names and ids.
                        let declared: Vec<&str> = curator_release
                            .map(|info| {
                                info.element_classes
                                    .iter()
                                    .map(String::as_str)
                                    .chain(info.title.as_deref())
                                    .collect()
                            })
                            .unwrap_or_default();
                        for definition in library.definitions.values() {
                            if !definition.visibility.is_public() {
                                continue;
                            }
                            let definition_kind = format!("{:?}", definition.definition_kind);
                            if !request.element_class.as_deref().is_none_or(|needle| {
                                let mut texts = vec![
                                    library.id.0.as_str(),
                                    library.name.as_str(),
                                    definition.id.as_str(),
                                    definition.name.as_str(),
                                    definition_kind.as_str(),
                                ];
                                texts.extend(declared.iter().copied());
                                curated_path_text_matches(world, needle, &texts)
                            }) {
                                continue;
                            }
                            let effective = resolver.effective_definition(&definition.id);
                            let hosted = effective.as_ref().is_ok_and(|definition| definition.interface.void_declaration.is_some());
                            let tool = if hosted {
                                "definition.instantiate_hosted"
                            } else {
                                // Library assets require import before occurrence placement.
                                "definition.instantiate"
                            };
                            let instantiate_tool = (effective.is_ok() && profile_tool_catalog().router.has_route(tool))
                                .then(|| tool.to_string());
                            let how_to_instantiate = match effective {
                                Err(error) => format!("Definition is not executable: {error}. Repair its library dependencies before instantiation."),
                                Ok(_) if instantiate_tool.is_none() => "No registered instantiation tool; inspect guidance and report the missing capability.".to_string(),
                                Ok(_) => format!(
                                    "Call {tool} with definition_id {:?} and library_id {:?}.{}",
                                    definition.id.to_string(), library.id.to_string(),
                                    if hosted {
                                        " First create the native host and its opening, then supply hosting; this Definition declares a void and must not be placed unhosted or substituted with boxes."
                                    } else {
                                        " Inspect definition.library.get for parameter controls; library_id imports the Definition when needed."
                                    }
                                ),
                            };
                            assets.push(DefinitionPathInfo { corpus_release: None,
                                library_id: library.id.to_string(),
                                library_name: library.name.clone(),
                                definition_id: definition.id.to_string(),
                                name: definition.name.clone(),
                                definition_kind,
                                instantiate_tool,
                                required_profile: None,
                                how_to_instantiate,
                                curator_release: curator_release.cloned(),
                            });
                        }
                    }
                    assets.sort_by(|left, right| {
                        left.library_id
                            .cmp(&right.library_id)
                            .then(left.definition_id.cmp(&right.definition_id))
                    });
                    assets
                })
                .unwrap_or_default();
        }
        "prior" => {
            let class_id = request
                .element_class
                .as_ref()
                .map(|class| ElementClassId(class.clone()));
            generation_priors = world
                .get_resource::<CapabilityRegistry>()
                .map(|registry| {
                    registry
                        .generation_prior_descriptors(class_id.as_ref())
                        .into_iter()
                        .map(|prior| GenerationPriorInfo {
                            corpus_release: None,
                            id: prior.id.0.clone(),
                            label: prior.label.clone(),
                            description: prior.description.clone(),
                            scope: serde_json::to_value(&prior.scope)
                                .unwrap_or(serde_json::Value::Null),
                            license: prior.source_provenance.license.as_str().to_string(),
                            source_version: prior.source_provenance.source_version.clone(),
                        })
                        .collect()
                })
                .unwrap_or_default();
        }
        other => {
            return Err(format!(
                "unknown path_kind '{other}'; expected recipe, parametric, definition, or prior"
            ));
        }
    }

    // Defect 1 (vocabulary surfaces must agree): if the requested term is not a
    // registered element class but is a recognised native modeling term (e.g.
    // `door`/`window` → the `opening` entity type + hosted-opening patterns),
    // surface that explicitly instead of advertising a spurious corpus gap that
    // the create_box / create_entity annotation surface would later reject.
    let non_class_term = match request.element_class.as_deref() {
        Some(term) => match resolve_element_class_term(world, term) {
            ElementClassResolution::NativeNonClass {
                entity_types,
                assembly_pattern_ids,
            } => {
                let mut message = format!(
                    "'{term}' is not a registered semantic element_class; it is a recognised native modeling term."
                );
                if !entity_types.is_empty() {
                    message.push_str(&format!(
                        " Author it as entity_type {entity_types:?} via create_entity (e.g. hosted_on a wall)."
                    ));
                }
                if !assembly_pattern_ids.is_empty() {
                    message.push_str(&format!(
                        " Curated assembly pattern(s) cover it: {assembly_pattern_ids:?} (inspect via list_vocabulary)."
                    ));
                }
                message.push_str(
                    " Use the native entity and any typed Definition returned by the definition path; do not annotate a box with this element_class or bridge through an unrelated recipe target. Native modeling support does not prove complete reference, catalog or procedural coverage: notify the curator with request_corpus_expansion for a specific missing requirement.",
                );
                Some(NonClassTermInfo {
                    term: term.to_string(),
                    message,
                    native_entity_types: entity_types,
                    assembly_pattern_ids,
                })
            }
            _ => None,
        },
        None => None,
    };

    let query_selects_derivation_only_parametric =
        query_specific_derivation_only_parametric_beats_paths(
            request.query.as_deref(),
            &parametric_types,
            &recipe_rankings,
        );
    let has_materializable_path = recipe_rankings.iter().any(|ranking| ranking.executable)
        || parametric_types.iter().any(|path| path.executable)
        || definition_assets
            .iter()
            .any(|asset| asset.instantiate_tool.is_some())
        || !generation_priors.is_empty();
    let definition_next_tool = definition_assets
        .iter()
        .filter_map(|asset| asset.instantiate_tool.as_deref())
        .min_by_key(|tool| {
            if *tool == "definition.instantiate_hosted" {
                0
            } else {
                1
            }
        });
    related_asset_ids.extend(curated_assets.iter().map(|asset| asset.asset_id.clone()));
    related_asset_ids.extend(
        parametric_types
            .iter()
            .filter(|path| !path.executable)
            .map(|path| path.id.clone()),
    );
    related_asset_ids.sort();
    related_asset_ids.dedup();
    related_asset_ids.truncate(12);
    // A recognised native non-class term is not a gap: it already has a path.
    let no_curated_path = (non_class_term.is_none()
        && (!has_materializable_path || query_selects_derivation_only_parametric))
        .then(|| NoCuratedPathInfo {
            element_class: request
                .element_class
                .clone()
                .unwrap_or_else(|| "<unspecified>".into()),
            missing_artifact_kind: format!("{path_kind}_curated_path"),
            suggested_next_tool: "request_corpus_expansion".into(),
            gap_record_is_terminal: false,
            required_next_tools: curated_gap_required_next_tools(),
            completion_criteria: curated_gap_completion_criteria(),
            guidance_card_ids: guidance_card_ids.clone(),
            related_installed_or_learned_asset_ids: related_asset_ids.clone(),
        });
    let suggested_next_tool = if let Some(non_class_term) = &non_class_term {
        if let ("definition", Some(tool)) = (path_kind.as_str(), definition_next_tool) {
            tool
        } else if non_class_term.native_entity_types.is_empty() {
            "list_vocabulary"
        } else {
            "create_entity"
        }
    } else if query_selects_derivation_only_parametric {
        "request_corpus_expansion"
    } else if has_materializable_path {
        match path_kind.as_str() {
            "recipe"
                if query_specific_parametric_beats_recipes(
                    request.query.as_deref(),
                    &parametric_types,
                    &recipe_rankings,
                ) =>
            {
                "parametric.create"
            }
            "recipe" if !recipe_rankings.is_empty() => "instantiate_recipe",
            "parametric" if parametric_types.iter().any(|path| path.executable) => {
                "parametric.create"
            }
            "definition" => definition_next_tool.unwrap_or("get_guidance_card"),
            "prior" if !generation_priors.is_empty() => "list_generation_priors",
            _ => "get_guidance_card",
        }
    } else {
        "request_corpus_expansion"
    };

    let suggested_next_tool = suggested_next_tool.to_string();
    // Bound the response only after every routing decision above has used
    // the full entries.
    bound_recipe_ranking_detail(world, &mut recipe_rankings);
    let compact_sections = [
        compact_shared_section(
            &request,
            &path_kind,
            "curated_assets",
            CURATED_ASSETS_OWNER_PATH_KIND,
            &mut curated_assets,
            &["target_types", "how_to_use"],
            "Curated knowledge assets are grounding only and not executable: none is an instantiate_recipe input.",
            |asset| {
                asset.target_types.clear();
                asset.how_to_use.clear();
            },
        ),
        compact_shared_section(
            &request,
            &path_kind,
            "parametric_types",
            PARAMETRIC_TYPES_OWNER_PATH_KIND,
            &mut parametric_types,
            &["placement_contract", "how_to_use"],
            "Identity and executability are kept: call an executable type through its execution_path with its id; derivation-only types keep their warning. Placement contracts and use notes are served by the owner.",
            crate::plugins::parametric_mcp::ParametricTypeInfo::compact,
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    Ok(CuratedPathDiscoveryInfo {
        path_kind,
        element_class: request.element_class,
        recipe_rankings,
        parametric_types,
        definition_assets,
        curated_assets,
        generation_priors,
        related_asset_ids,
        no_curated_path,
        non_class_term,
        suggested_next_tool,
        required_profile: None,
        guidance_card_ids,
        compact_sections,
    })
}

#[cfg(feature = "model-api")]
fn query_specific_parametric_beats_recipes(
    query: Option<&str>,
    parametric_types: &[crate::plugins::parametric_mcp::ParametricTypeInfo],
    recipe_rankings: &[RecipeRankingInfo],
) -> bool {
    let Some(query) = query else {
        return false;
    };
    if parametric_types.is_empty() {
        return false;
    }
    let query_terms = bridge_tokens(query);
    if query_terms.is_empty() {
        return false;
    }
    let overlap = |text: &str| -> usize {
        let tokens = bridge_tokens(text);
        query_terms
            .iter()
            .filter(|term| tokens.iter().any(|candidate| candidate == *term))
            .count()
    };
    let best_parametric = parametric_types
        .iter()
        .filter(|path| path.executable)
        .map(|path| overlap(&format!("{} {}", path.id, path.label)))
        .max()
        .unwrap_or(0);
    let best_recipe = recipe_rankings
        .iter()
        .map(|ranking| overlap(&format!("{} {}", ranking.id, ranking.label)))
        .max()
        .unwrap_or(0);

    best_parametric >= 2 && best_parametric > best_recipe
}

#[cfg(feature = "model-api")]
fn query_specific_derivation_only_parametric_beats_paths(
    query: Option<&str>,
    parametric_types: &[crate::plugins::parametric_mcp::ParametricTypeInfo],
    recipe_rankings: &[RecipeRankingInfo],
) -> bool {
    let Some(query) = query else {
        return false;
    };
    let query_terms = bridge_tokens(query);
    if query_terms.is_empty() {
        return false;
    }
    let overlap = |text: &str| -> usize {
        let tokens = bridge_tokens(text);
        query_terms
            .iter()
            .filter(|term| tokens.iter().any(|candidate| candidate == *term))
            .count()
    };
    let best_derivation_only = parametric_types
        .iter()
        .filter(|path| !path.executable)
        .map(|path| overlap(&format!("{} {}", path.id, path.label)))
        .max()
        .unwrap_or(0);
    let best_executable = parametric_types
        .iter()
        .filter(|path| path.executable)
        .map(|path| overlap(&format!("{} {}", path.id, path.label)))
        .max()
        .unwrap_or(0);
    let best_recipe = recipe_rankings
        .iter()
        .filter(|ranking| ranking.executable)
        .map(|ranking| overlap(&format!("{} {}", ranking.id, ranking.label)))
        .max()
        .unwrap_or(0);

    best_derivation_only >= 2
        && best_derivation_only > best_executable
        && best_derivation_only > best_recipe
}

#[cfg(feature = "model-api")]
fn discover_matching_curated_assets<'a>(
    world: &World,
    manifests: impl Iterator<Item = &'a crate::curation::CuratedManifest>,
    element_class: Option<&str>,
    requested_jurisdiction: Option<&str>,
) -> Vec<CuratedAssetPathInfo> {
    let mut assets: Vec<_> = manifests
        .filter(|manifest| {
            if !jurisdiction_matches_request(
                manifest
                    .meta
                    .provenance
                    .jurisdiction
                    .as_ref()
                    .map(|jurisdiction| jurisdiction.as_str()),
                requested_jurisdiction,
            ) {
                return false;
            }
            element_class.is_none_or(|needle| {
                curated_path_text_matches(
            world,
                    needle,
                    &[
                        manifest.meta.id.as_str(),
                        manifest.manifest_kind.as_str(),
                        &manifest.body.to_string(),
                    ],
                )
            })
        })
        .map(|manifest| CuratedAssetPathInfo { corpus_release: None,
            asset_id: manifest.meta.id.as_str().to_string(),
            manifest_kind: manifest.manifest_kind.as_str().to_string(),
            jurisdiction: manifest
                .meta
                .provenance
                .jurisdiction
                .as_ref()
                .map(|jurisdiction| jurisdiction.as_str().to_string()),
            label: manifest
                .body
                .get("label")
                .and_then(Value::as_str)
                .or_else(|| manifest.body.get("name").and_then(Value::as_str))
                .map(str::to_string),
            target_types: curated_manifest_target_types(&manifest.body),
            executable: false,
            how_to_use: "Curated knowledge asset only: inspect the manifest/pattern and use it to ground a draft or parametric/definition authoring path; it is not directly executable via instantiate_recipe.".into(),
        })
        .collect();
    assets.sort_by(|left, right| left.asset_id.cmp(&right.asset_id));
    assets.truncate(12);
    assets
}

#[cfg(feature = "model-api")]
fn bridge_recipe_rankings_from_curated_targets(
    world: &World,
    requested_element_class: &str,
    context: &serde_json::Value,
    query: Option<&str>,
    curated_assets: &[CuratedAssetPathInfo],
    recipe_rankings: &mut Vec<RecipeRankingInfo>,
) -> ApiResult<()> {
    let mut target_classes: Vec<String> = curated_assets
        .iter()
        .flat_map(|asset| asset.target_types.iter().cloned())
        .filter(|target| target != requested_element_class)
        .collect();
    target_classes.sort();
    target_classes.dedup();

    let mut emitted: std::collections::HashSet<String> = recipe_rankings
        .iter()
        .map(|ranking| ranking.id.clone())
        .collect();
    let bridge_terms = curated_bridge_terms(requested_element_class, query, curated_assets);
    let requested_head = requested_head_token(requested_element_class);
    let mut candidates = Vec::new();
    for target_class in target_classes {
        let bridged = handle_select_recipe(world, target_class.clone(), context.clone())?;
        for mut ranking in bridged.into_iter().filter(|ranking| ranking.executable) {
            if !emitted.insert(ranking.id.clone()) {
                continue;
            }
            let relevance =
                bridged_recipe_relevance(&ranking, target_class.as_str(), &bridge_terms);
            let head_target_match = requested_head
                .as_ref()
                .is_some_and(|head| class_text_contains_token(&ranking.target_class, head));
            if relevance < 2 && !(relevance >= 1 && head_target_match) {
                continue;
            }
            ranking.weight = (ranking.weight * 0.45) + (relevance as f32 * 0.12);
            ranking.how_to_instantiate = format!(
                "Discovered through a curated asset matching requested term {requested_element_class:?}; instantiate this compatible target_class {target_class:?}. {}",
                ranking.how_to_instantiate
            );
            candidates.push(ranking);
        }
    }
    if let Some(head) = requested_head {
        let has_head_target = candidates
            .iter()
            .any(|ranking| class_text_contains_token(&ranking.target_class, &head));
        if has_head_target {
            candidates.retain(|ranking| class_text_contains_token(&ranking.target_class, &head));
        }
    }
    recipe_rankings.append(&mut candidates);
    recipe_rankings.sort_by(|a, b| {
        b.weight
            .partial_cmp(&a.weight)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(())
}

#[cfg(feature = "model-api")]
fn curated_bridge_terms(
    requested_element_class: &str,
    query: Option<&str>,
    curated_assets: &[CuratedAssetPathInfo],
) -> Vec<String> {
    let mut terms = bridge_tokens(requested_element_class);
    if let Some(query) = query {
        terms.extend(bridge_tokens(query));
    }
    for asset in curated_assets {
        terms.extend(bridge_tokens(&asset.asset_id));
        if let Some(label) = &asset.label {
            terms.extend(bridge_tokens(label));
        }
    }
    terms.sort();
    terms.dedup();
    terms
}

#[cfg(feature = "model-api")]
fn bridged_recipe_relevance(
    ranking: &RecipeRankingInfo,
    target_class: &str,
    bridge_terms: &[String],
) -> usize {
    let haystack = bridge_tokens(&format!(
        "{} {} {}",
        ranking.id, ranking.label, target_class
    ));
    bridge_terms
        .iter()
        // A target-class token alone is not evidence of compatible content.
        .filter(|term| !class_text_contains_token(target_class, term))
        .filter(|term| haystack.iter().any(|candidate| candidate == *term))
        .count()
}

#[cfg(feature = "model-api")]
fn requested_head_token(value: &str) -> Option<String> {
    value
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .map(str::trim)
        .filter(|token| token.len() >= 3)
        .map(|token| token.to_ascii_lowercase())
        .filter(|token| !CLASS_TOKEN_STOPWORDS.contains(&token.as_str()))
        .last()
}

#[cfg(feature = "model-api")]
fn class_text_contains_token(value: &str, token: &str) -> bool {
    value
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .map(str::trim)
        .filter(|candidate| candidate.len() >= 3)
        .map(|candidate| candidate.to_ascii_lowercase())
        .any(|candidate| candidate == token)
}

#[cfg(feature = "model-api")]
fn bridge_tokens(value: &str) -> Vec<String> {
    const STOPWORDS: &[&str] = &[
        "assembly",
        "asset",
        "class",
        "component",
        "curated",
        "manifest",
        "pattern",
        "recipe",
        "system",
        "target",
        "type",
    ];
    let mut tokens: Vec<String> = value
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .map(str::trim)
        .filter(|token| token.len() >= 3)
        .map(|token| token.to_ascii_lowercase())
        .filter(|token| !STOPWORDS.contains(&token.as_str()))
        .collect();
    tokens.sort();
    tokens.dedup();
    tokens
}

#[cfg(feature = "model-api")]
fn curated_manifest_target_types(body: &Value) -> Vec<String> {
    let mut targets = Vec::new();
    for key in ["target_types", "target_classes"] {
        if let Some(values) = body.get(key).and_then(Value::as_array) {
            targets.extend(
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_string),
            );
        }
    }
    targets.sort();
    targets.dedup();
    targets
}

#[cfg(feature = "model-api")]
fn curated_path_matches_request(
    world: &World,
    asset: &CuratedAssetPathInfo,
    element_class: Option<&str>,
) -> bool {
    element_class.is_none_or(|needle| {
        curated_path_text_matches(
            world,
            needle,
            &[
                &asset.asset_id,
                &asset.manifest_kind,
                asset.label.as_deref().unwrap_or_default(),
                &asset.how_to_use,
            ],
        )
    })
}

#[cfg(feature = "model-api")]
fn curated_path_text_matches(world: &World, needle: &str, haystacks: &[&str]) -> bool {
    let aliases = curated_path_aliases(world, needle);
    haystacks.iter().any(|haystack| {
        let normalized = normalize_curated_path_text(haystack);
        aliases
            .iter()
            .any(|alias| !alias.is_empty() && normalized.contains(alias))
    })
}

#[cfg(feature = "model-api")]
fn curated_path_aliases(world: &World, needle: &str) -> Vec<String> {
    let mut aliases = vec![normalize_curated_path_text(needle)];
    if let Some(registry) =
        world.get_resource::<crate::plugins::authoring_guidance::DiscoveryAliases>()
    {
        aliases.extend(registry.aliases(needle).iter().cloned());
    }
    aliases.sort();
    aliases.dedup();
    aliases
}

#[cfg(feature = "model-api")]
fn normalize_curated_path_text(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

#[cfg(feature = "model-api")]
fn guidance_card_ids_for_discovery(world: &World, element_class: Option<&str>) -> Vec<String> {
    let mut ids = vec![
        "dkg.snapshot.start".into(),
        "dkg.curator.notification".into(),
        "dkg.authoring_run_contract".into(),
        "dkg.trajectory_eval".into(),
        "mcp_tool:discover_curated_paths".into(),
        "dkg.design_resources".into(),
        "dkg.no_curated_path".into(),
        "dkg.close_gap".into(),
    ];
    if let Some(registry) =
        world.get_resource::<crate::plugins::authoring_guidance::GuidanceCardRegistry>()
    {
        ids.extend(
            registry
                .cards()
                .filter(|card| {
                    element_class
                        .is_some_and(|class| card.task_tags.iter().any(|tag| class.contains(tag)))
                })
                .map(|card| card.id.clone()),
        );
    }
    ids
}

#[cfg(feature = "model-api")]
pub fn handle_list_guidance_cards(world: &World, task: Option<String>) -> Vec<GuidanceCardInfo> {
    let mut cards = guidance_cards(world);
    if let Some(task) = task {
        cards.retain(|card| {
            card.task_tags
                .iter()
                .any(|tag| tag.contains(&task) || task.contains(tag))
        });
    }
    cards
}

#[cfg(feature = "model-api")]
pub fn handle_get_guidance_card(world: &World, card_id: String) -> ApiResult<GuidanceCardInfo> {
    lookup_guidance_card(world, &card_id)
        .ok_or_else(|| format!("guidance card not found: '{card_id}'"))
}

#[cfg(feature = "model-api")]
fn lookup_guidance_card(world: &World, card_id: &str) -> Option<GuidanceCardInfo> {
    guidance_cards(world)
        .into_iter()
        .find(|card| card.id == card_id)
}

/// Card id for the active authoring guidance. Shared by the capability snapshot
/// and the guidance-card registry so the two never diverge.
#[cfg(feature = "model-api")]
fn authoring_guidance_card_id(guidance_id: &str) -> String {
    format!("authoring_guidance:{guidance_id}")
}

/// Card id for a single authoring-guidance reference (`{kind}:{target}`, e.g.
/// `mcp_tool:select_recipe`). Shared by the snapshot and the registry.
#[cfg(feature = "model-api")]
fn guidance_reference_card_id(reference: &GuidanceReference) -> String {
    format!("{}:{}", reference.kind, reference.target)
}

/// Stable guidance-card id for a proactive corpus passage. Namespaced under
/// `passage:` so it never collides with DKG or authoring-reference ids.
#[cfg(feature = "model-api")]
fn proactive_passage_card_id(passage_ref: &str) -> String {
    format!("passage:{passage_ref}")
}

/// Every guidance card resolvable through `get_guidance_card`: the static DKG
/// cards plus the dynamic cards derived from the active [`AuthoringGuidance`]
/// resource. The capability snapshot's `must_read_guidance_card_ids` are drawn
/// from this same set, so every advertised id resolves here.
#[cfg(feature = "model-api")]
fn guidance_cards(world: &World) -> Vec<GuidanceCardInfo> {
    let mut cards = dkc_guidance_cards();
    if let Some(registry) =
        world.get_resource::<crate::plugins::authoring_guidance::GuidanceCardRegistry>()
    {
        for card in registry.cards() {
            cards.retain(|existing| existing.id != card.id);
            cards.push(card.clone());
        }
    }
    // Data-driven proactive "skill" cards: any corpus passage that flagged
    // itself proactive (in its JSON) is surfaced as an up-front must-read
    // guidance card. Core stays domain-neutral — it never inspects which
    // passage this is, only that the data asked to be surfaced. The full
    // passage text remains available via `lookup_source_passage`.
    if let Some(passages) =
        world.get_resource::<crate::plugins::corpus_gap::CorpusPassageRegistry>()
    {
        for (passage_ref, proactive) in passages.proactive_passages() {
            let mut task_tags = proactive.task_tags.clone();
            if task_tags.is_empty() {
                task_tags = vec!["authoring".into(), "substrate".into()];
            }
            cards.push(GuidanceCardInfo {
                id: proactive_passage_card_id(passage_ref),
                title: proactive.title.clone(),
                task_tags,
                summary: proactive.summary.clone(),
                referenced_tool_ids: vec!["lookup_source_passage".into()],
                next_card_ids: Vec::new(),
                json_examples: vec![serde_json::json!({ "passage_ref": passage_ref })],
                body_markdown: None,
                ..GuidanceCardInfo::default()
            });
        }
    }
    if let Some(guidance) = world.get_resource::<AuthoringGuidance>() {
        if !guidance.is_empty() {
            cards.push(GuidanceCardInfo {
                id: authoring_guidance_card_id(&guidance.guidance_id),
                title: "Active Authoring Guidance".into(),
                task_tags: vec!["authoring".into(), "guidance".into()],
                summary: format!(
                    "Authoring guidance version {} is prompt-text authoritative. \
                     get_agent_guidance_packet already delivers that contract; \
                     get_authoring_guidance returns its structured detail on demand.",
                    guidance.version
                ),
                referenced_tool_ids: vec!["get_authoring_guidance".into()],
                next_card_ids: Vec::new(),
                json_examples: Vec::new(),
                body_markdown: None,
                ..GuidanceCardInfo::default()
            });
            for reference in &guidance.references {
                let referenced_tool_ids = if reference.kind == "mcp_tool" {
                    vec![reference.target.clone()]
                } else {
                    Vec::new()
                };
                cards.push(GuidanceCardInfo {
                    id: guidance_reference_card_id(reference),
                    title: format!("Authoring reference: {}", reference.target),
                    task_tags: vec!["authoring".into(), reference.kind.clone()],
                    summary: reference.note.clone().unwrap_or_else(|| {
                        format!(
                            "Active authoring guidance points at {} '{}'.",
                            reference.kind, reference.target
                        )
                    }),
                    referenced_tool_ids,
                    next_card_ids: Vec::new(),
                    json_examples: Vec::new(),
                    body_markdown: None,
                    ..GuidanceCardInfo::default()
                });
            }
            // On-demand chapter cards. Populated by capability crates via
            // `AuthoringGuidance.guidance_chapters`; served by `get_guidance_card`
            // and indexed in `prompt_text`. Core stays domain-neutral: it
            // converts the chapter definitions without inspecting their content.
            for chapter in &guidance.guidance_chapters {
                cards.push(GuidanceCardInfo {
                    id: chapter.id.clone(),
                    title: chapter.title.clone(),
                    task_tags: chapter.task_tags.clone(),
                    summary: chapter.summary.clone(),
                    referenced_tool_ids: vec!["get_guidance_card".into()],
                    next_card_ids: Vec::new(),
                    json_examples: vec![serde_json::json!({
                        "card_id": chapter.id
                    })],
                    body_markdown: Some(chapter.body_markdown.clone()),
                    ..GuidanceCardInfo::default()
                });
            }
        }
    }
    // Active guidance and chapters override summary cards with the same id.
    cards
        .into_iter()
        .map(|card| (card.id.clone(), card))
        .collect::<std::collections::BTreeMap<_, _>>()
        .into_values()
        .collect()
}

#[cfg(feature = "model-api")]
pub fn handle_list_agent_skills(world: &World, filter: AgentSkillSearch) -> Vec<AgentSkillSummary> {
    world
        .get_resource::<AgentSkillRegistry>()
        .map(|registry| {
            registry
                .search(filter)
                .into_iter()
                .map(AgentSkill::summary_info)
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(feature = "model-api")]
pub fn handle_get_agent_skill(world: &World, skill_id: String) -> ApiResult<AgentSkill> {
    world
        .get_resource::<AgentSkillRegistry>()
        .and_then(|registry| registry.get(&AgentSkillId(skill_id.clone())).cloned())
        .ok_or_else(|| format!("agent skill not found: '{skill_id}'"))
}

#[cfg(feature = "model-api")]
pub fn handle_save_agent_skill_draft(
    world: &mut World,
    request: AgentSkillDraftRequest,
) -> ApiResult<AgentSkill> {
    if request.title.trim().is_empty() {
        return Err("agent skill title must not be empty".into());
    }
    if request.summary.trim().is_empty() {
        return Err("agent skill summary must not be empty".into());
    }
    if request.body_markdown.trim().is_empty() {
        return Err("agent skill body_markdown must not be empty".into());
    }
    if !world.contains_resource::<AgentSkillRegistry>() {
        world.insert_resource(AgentSkillRegistry::default());
    }
    let skill = request.into_skill();
    if world
        .resource::<AgentSkillRegistry>()
        .get(&skill.id)
        .is_some_and(|s| {
            s.trust_level == crate::plugins::agent_skills::AgentSkillTrustLevel::Shipped
        })
    {
        return Err(
            "A draft cannot overwrite a shipped skill; contribute a new cloud revision".into(),
        );
    }
    let before = world.resource::<AgentSkillRegistry>().clone();
    let mut after = before.clone();
    after.insert_private(skill.clone())?;
    crate::plugins::knowledge_assets::apply_knowledge_update(
        world,
        before,
        after,
        "Save project agent skill",
    );
    Ok(world
        .resource::<AgentSkillRegistry>()
        .get(&skill.id)
        .unwrap()
        .clone())
}

#[cfg(feature = "model-api")]
fn dkc_guidance_cards() -> Vec<GuidanceCardInfo> {
    vec![
        GuidanceCardInfo {
            id: "mcp_tool:select_recipe".into(),
            title: "Select Recipe".into(),
            task_tags: vec!["recipe".into(), "anti_bluff".into()],
            summary: "Probe executable recipe families for the element_class and target_state; an empty result is not permission to hand-roll geometry.".into(),
            referenced_tool_ids: vec!["select_recipe".into()],
            next_card_ids: vec!["mcp_tool:discover_curated_paths".into(), "dkg.no_curated_path".into()],
            json_examples: vec![serde_json::json!({
                "element_class": "component",
                "context": { "target_state": "Constructible", "include_session_drafts": true }
            })],
            body_markdown: None,
        ..GuidanceCardInfo::default()
        },
        GuidanceCardInfo {
            id: "mcp_tool:get_capability_snapshot".into(),
            title: "Get Capability Snapshot".into(),
            task_tags: vec!["discovery".into(), "authoring".into()],
            summary: "Read the live authoring surface: registry counts, known gaps, curated manifests, must-read guidance cards, and next tools.".into(),
            referenced_tool_ids: vec!["get_capability_snapshot".into()],
            next_card_ids: vec!["mcp_tool:discover_curated_paths".into()],
            json_examples: vec![serde_json::json!({ "expanded": true })],
            body_markdown: None,
        ..GuidanceCardInfo::default()
        },
        GuidanceCardInfo {
            id: "mcp_tool:discover_curated_paths".into(),
            title: "Discover Curated Paths".into(),
            task_tags: vec!["discovery".into(), "curation".into()],
            summary: "Search the current runtime for recipes, public parametric types, reusable definitions, priors, and curated manifests related to an element class.".into(),
            referenced_tool_ids: vec!["discover_curated_paths".into()],
            next_card_ids: vec!["dkg.no_curated_path".into(), "dkg.close_gap".into()],
            json_examples: vec![
                serde_json::json!({
                    "path_kind": "parametric",
                    "element_class": "component",
                    "context": { "target_state": "Constructible" }
                }),
                serde_json::json!({
                    "path_kind": "definition",
                    "element_class": "component"
                }),
            ],
            body_markdown: None,
        ..GuidanceCardInfo::default()
        },
        GuidanceCardInfo {
            id: "mcp_tool:request_corpus_expansion".into(),
            title: "Request Corpus Expansion".into(),
            task_tags: vec!["gap".into(), "curation".into()],
            summary: "Notify the Talos curator of a specific missing requirement; retain curation.event_id and verify its submission and release status. If curation.status is capture_unavailable, call report_harness_incident with curation.fallback.arguments.".into(),
            referenced_tool_ids: vec!["request_corpus_expansion".into(), "report_harness_incident".into()],
            next_card_ids: vec!["dkg.curator.notification".into()],
            json_examples: vec![serde_json::json!({
                "element_class": "component",
                "kind": "recipe",
                "rationale": "Missing an executable path for the requested refinement state; preserve the blocked intent."
            })],
            body_markdown: None,
        ..GuidanceCardInfo::default()
        },
        GuidanceCardInfo {
            id: "mcp_tool:definition.create".into(),
            title: "Create Definition".into(),
            task_tags: vec!["definition".into(), "authoring".into()],
            summary: "Author reusable families when no matching Definition exists and the domain knowledge has been grounded.".into(),
            referenced_tool_ids: vec!["definition.create".into()],
            next_card_ids: vec!["dkg.close_gap".into()],
            json_examples: vec![serde_json::json!({ "name": "Grounded family name" })],
            body_markdown: None,
        ..GuidanceCardInfo::default()
        },
        GuidanceCardInfo {
            id: "mcp_tool:definition.draft.derive".into(),
            title: "Derive Definition Draft".into(),
            task_tags: vec!["definition".into(), "derivation".into()],
            summary: "Derive variants from existing reusable families when topology mostly matches and only parameters or bounded details change.".into(),
            referenced_tool_ids: vec!["definition.draft.derive".into()],
            next_card_ids: vec!["dkg.close_gap".into()],
            json_examples: vec![serde_json::json!({ "base_definition_id": "def_..." })],
            body_markdown: None,
        ..GuidanceCardInfo::default()
        },
        GuidanceCardInfo {
            id: "canonical_decision:decisions/ADR-042-Agentic-Knowledge-Curation-And-Construction-Expertise.md".into(),
            title: "ADR-042 Curation Gate".into(),
            task_tags: vec!["anti_bluff".into(), "curation".into()],
            summary: "Domain expertise must be represented as evidence-backed curation assets; missing executable knowledge blocks promotion instead of allowing primitive substitutions.".into(),
            referenced_tool_ids: vec!["request_corpus_expansion".into(), "save_recipe_draft".into(), "save_assembly_pattern_draft".into()],
            next_card_ids: vec!["dkg.no_curated_path".into()],
            json_examples: Vec::new(),
            body_markdown: None,
        ..GuidanceCardInfo::default()
        },
        GuidanceCardInfo {
            id: "dkg.curator.notification".into(),
            title: "Notify The Curator And Verify Delivery".into(),
            task_tags: vec!["authoring".into(), "curation".into(), "gap".into(), "bootstrap".into()],
            summary: "A cold user agent reports missing knowledge or a broken harness through MCP, verifies the per-event receipt, and consumes a released remedy. It never publishes shared knowledge itself.".into(),
            referenced_tool_ids: vec![
                "get_agent_curation_status".into(), "request_corpus_expansion".into(),
                "search_corpus_knowledge".into(), "report_harness_incident".into(),
                "submit_pending_harness_incidents".into(), "get_harness_incident_status".into(),
                "lookup_source_passage".into(), "report_harness_retry_outcome".into(),
                "set_session_profile".into(),
            ],
            next_card_ids: vec!["dkg.close_gap".into(), "dkg.provisional.components".into()],
            json_examples: vec![
                json!({"kind":"passage","rationale":"Missing source-backed reference for the requested dimensions and applicability; retain the blocked intent."}),
                json!({"event_id":"use curation.event_id or the report receipt event_id"}),
                json!({"kind":"execution_failure","applicability":{"capability_id":"observed.capability","gap_kind":"runtime_failure"},"failure_code":"observed_failure_code","app_revision":"observed-runtime-revision"}),
            ],
            body_markdown: Some(r#"You are the user's authoring agent. The Talos harness curator owns shared acquisition, proposals and governed release. This procedure is available through MCP; no development checkout, host shell, local skill installation or Admin login is required to notify it.

1. Read `get_agent_curation_status`. Existing host consent and authentication control export. Do not enable sharing or claim a local record is queued. If the host advertises a curator-readiness command, discover it with `list_commands` and use `invoke_command` for its readiness/next action. If an advertised tool is outside the current profile, use `set_session_profile` with `profile: full` before declaring it missing; changing a profile does not grant curator publication authority.
2. For missing knowledge, call `request_corpus_expansion` with `kind` and a specific `rationale`; `element_class` and `jurisdiction` are optional. A known native entity may still lack product, reference, procedural or validation coverage. `search_corpus_knowledge` can also report a coverage miss automatically: inspect its `curation` receipt before creating a duplicate. For broken tools/guidance or runtime failures use `report_harness_incident` with bounded public failure/applicability identifiers, observed `app_revision`, and an optional concise `knowledge_request`. Omit private project geometry, customer facts, credentials and transcripts.
3. Retain the receipt's `event_id` (nested under `curation` for expansion/search), not the local `gap-N` identifier. `recorded_locally: true` is capture only. `notification_status: submitted` and `submitted: true` establish intake for this exact event, not repair. A batch `submitted_count` alone does not prove that this event was delivered. If local-only, use `submit_pending_harness_incidents` under existing consent, then `get_harness_incident_status` with the same `event_id`. Reuse event identities for transport retries; do not flood the curator with duplicate requests.
4. Once this exact event is confirmed submitted, tell the user in English: "The curator has been notified that a new component is needed in the shared knowledge library. I will continue this part of the task when a suitable component becomes available." Name the missing component and continue independent work where possible. Do not ask the user to manufacture, upload or approve an unavailable component. If delivery is not confirmed, report that accurately instead of saying the curator was notified. Check `get_harness_incident_status`. Queued/leased work has no usable remedy yet. A stopped/inconclusive attempt requires inspection of the returned diagnostics or host recovery before a new bounded attempt; never replay an uncertain mutation or claim success. Preserve the blocked intent and continue independent work where possible.
5. After a compatible release, tell the user the component is available and resume the retained task. Refresh the corpus, discover the exact asset/revision and read its applicability. For Definitions use explicit project adoption through the advertised library tools; existing authorization to complete the task remains valid. Pin reference retrieval with `lookup_source_passage` and the released `content_hash`; use the advertised executable path for geometry. Re-plan against the current project, validate and inspect the actual result, then call `report_harness_retry_outcome`. Reference knowledge alone cannot close a missing executable or engineering path. Only an actually successful retry closes the user task.

For non-blocking interim components, read `dkg.provisional.components` before placement. Its protocol retains honest lower-level content while the curator works.

Acquisition/draft instructions elsewhere apply to the curator or an explicitly assigned curation role. A user agent must not author or publish shared assets as a substitute for this loop. Private project authoring remains allowed."#.into()),
            phase: Some("requirements".into()),
            success_criteria: vec!["The agent can name the notification tool, retain the event identity, distinguish capture/intake/release/retry, and identify the curator as the shared repair owner.".into()],
            ..GuidanceCardInfo::default()
        },
        GuidanceCardInfo {
            id: "dkg.provisional.components".into(),
            title: "Continue With Provisional Components".into(),
            task_tags: vec!["authoring".into(), "refinement".into(), "curation".into()],
            summary: "Use the highest compatible available component maturity while the curator develops the target; keep actual content, delivery and replacement authorization explicit.".into(),
            referenced_tool_ids: vec!["component.find_fallback".into(), "component.defer".into(), "component.continuations".into(), "component.set_automatic".into(), "component.replace_provisional".into(), "component.upgrade_revision".into(), "get_refinement_overview".into()],
            next_card_ids: vec!["dkg.curator.notification".into()],
            body_markdown: Some(r#"Progressive interim components: call `get_refinement_overview` to separate active content from requested goals. Call `component.find_fallback` with the element class and requested state; it searches highest to lowest using `interface.refinement` declarations, never render LOD or names. Inspect/adopt the returned Definition, then place linked occurrences. If no compatible Definition is available, a user-authorized private archetype may be authored at Conceptual with LLMHeuristic grounding, explicit assumptions and an open CorpusGap; this is not shared publication. For the complete provisional workflow, call `set_session_profile` with profile `full` (or use discovered registered commands). After recording the gap, call `component.defer` with the occurrence ids, requested state, real event_id, gap_id and rationale. Use auto_replace only when the user has authorized unchanged provisional replacement. The outliner and refinement status mark provisional content. Continue independent work. New admitted library releases trigger current-state planning; compatible unchanged scopes are replaced through the same captured plan/history path. Edited controls, hosts, changed envelopes, incompatible families and ambiguous releases require re-planning. `component.continuations` exposes receipts and outcomes. Manual preview requires pausing automatic replacement first. For explicit replacement or authorization controls, select the full MCP profile or invoke the corresponding discovered command. Undoing an automatic replacement restores the interim component with automatic replacement paused. A replaced component never promotes its host/model; validate obligations and actual geometry before claiming a higher level. Never claim curator intake from a local-only receipt. A component already replaced can follow a later released revision of the same asset: `component.continuations` lists `available_revision_upgrades` (and `component.find_fallback` lists `revision_upgrades` per class) with the compatibility outcome; call `component.upgrade_revision` with continuation_id (or occurrence_ids) and the exact expected_revision, preview first. It adopts the revision as a new project Definition and relinks the occurrences in one undoable edit; a lower refinement state, a different family, changed hosting, incompatible controls or an envelope outside the host void are refused with the failed check named. A replacement applied through automatic authorization also applies a curator release that declares itself a remedy of the exact revision in use; undoing that upgrade pauses the automation and redo restores it. Human users inspect and pause/resume this work in Refinement > Provisional components. `component.set_automatic` uses the same durable authorization; resume refuses intervening edits. `interface.refinement` contains element_class, compatibility_key, resolved_state and unresolved_decisions; Definition create/update accept it as top-level refinement. A successor must match the declared family, controls, hosting interface and reserved envelope. Shared successors can add resolved geometry or semantic/catalog content; changing only the maturity label is invalid."#.into()),
            ..GuidanceCardInfo::default()
        },
        GuidanceCardInfo {
            id: "dkg.snapshot.start".into(),
            title: "Start With Capability Snapshot".into(),
            task_tags: vec!["discovery".into(), "authoring".into()],
            summary: "Call get_capability_snapshot before authoring so current registries, gaps, and must-read cards are visible.".into(),
            referenced_tool_ids: vec!["get_capability_snapshot".into()],
            next_card_ids: vec![
                "dkg.curator.notification".into(),
                "dkg.authoring_run_contract".into(),
                "dkg.trajectory_eval".into(),
                "dkg.design_resources".into(),
                "dkg.no_curated_path".into(),
            ],
            json_examples: vec![serde_json::json!({ "expanded": false })],
            body_markdown: None,
            phase: Some("requirements".into()),
            required_trajectory_tool_ids: vec![
                "get_instance_info".into(),
                "get_agent_guidance_packet".into(),
                "get_capability_snapshot".into(),
            ],
            success_criteria: vec![
                "The agent knows the active instance, guidance version, capability profile, known gaps, and must-read cards before editing.".into(),
                "The final report names any required guidance card or skill that could not be fetched.".into(),
            ],
            stop_conditions: vec![
                "The connected instance is not the intended Talos3D app.".into(),
                "A must-read guidance card or skill id returned by the snapshot cannot be resolved.".into(),
            ],
            observability_events: vec![
                "instance_id and guidance version read".into(),
                "capability profile and must-read cards captured".into(),
            ],
            recommended_profile: Some("inspection before edits; authoring only when writing".into()),
            ..GuidanceCardInfo::default()
        },
        GuidanceCardInfo {
            id: "dkg.authoring_run_contract".into(),
            title: "Authoring Run Contract".into(),
            task_tags: vec![
                "authoring".into(),
                "contract".into(),
                "eval".into(),
                "closeout".into(),
            ],
            summary: "Before claiming completion, produce an auditable contract: intent, resources discovered, selected path, executed tools, validations, target-framed screenshots, unresolved gaps, and final claim.".into(),
            referenced_tool_ids: vec![
                "get_instance_info".into(),
                "get_authoring_guidance".into(),
                "get_capability_snapshot".into(),
                "get_guidance_card".into(),
                "get_agent_skill".into(),
                "discover_curated_paths".into(),
                "run_validation_v2".into(),
                "get_world_aabb".into(),
                "check_overlaps".into(),
                "check_floating".into(),
                "check_clearance".into(),
                "take_screenshot".into(),
            ],
            next_card_ids: vec![
                "dkg.trajectory_eval".into(),
                "dkg.design_resources".into(),
                "dkg.no_curated_path".into(),
            ],
            json_examples: vec![serde_json::json!({
                "authoring_run_contract": {
                    "intent": "<user goal and target refinement>",
                    "resources_discovered": ["<recipe/parametric/definition/prior/gap ids>"],
                    "selected_path": "<executable recipe | parametric | definition | corpus gap>",
                    "executed_tool_summary": ["<important tool calls>"],
                    "validation": ["run_validation_v2", "AABB checks", "target-framed screenshot review"],
                    "unresolved_gaps": [],
                    "final_claim": "<what can safely be trusted>"
                }
            })],
            body_markdown: Some(
                "Treat every non-trivial MCP authoring episode as a small SDLC run, not \
                 as a single prompt-response. The agent must be able to summarize: \
                 requirements/intent, architecture or typology decision, discovered resources, \
                 implementation path, validation evidence, target-framed screenshot evidence, \
                 unresolved gaps, and final claim. Read live tool schemas before calling write, \
                 validation, or curation tools: required fields such as element_ids, registered \
                 element classes, enum/status values, and scope strings are contract data, not \
                 guesses. If a call fails schema validation, repair the next call from the error \
                 instead of retrying the same payload. A green entity count is not evidence. A \
                 screenshot path is not evidence unless the image visibly frames the target \
                 assembly and exposes the requested visible cues; images that are blank, \
                 all-black, near-uniform, or mostly show terrain, shadows, clipped geometry, or \
                 unrelated objects are failed verification and must be retaken after reframing, \
                 rendering diagnosis, or repairing. A missing curated path is not permission \
                 to improvise. If any required evidence is unavailable, close with a gap or a \
                 blocked claim instead of promoting the model."
                    .into(),
            ),
            phase: Some("review".into()),
            required_trajectory_tool_ids: vec![
                "get_instance_info".into(),
                "get_agent_guidance_packet".into(),
                "get_capability_snapshot".into(),
                "discover_curated_paths".into(),
                "run_validation_v2".into(),
                "take_screenshot".into(),
            ],
            success_criteria: vec![
                "Final response or saved trace lists intent, resources, selected path, validations, target-framed screenshots, unresolved gaps, and final claim.".into(),
                "Every Schematic+ construction claim is backed by an executable/materializable path, hosted Definition, explicit assembly pattern, or open CorpusGap.".into(),
                "Validation and visual inspection are both reported, and screenshots actually show the authored target rather than mostly terrain, shadow, or cropped context.".into(),
                "Tool calls use required ids, registered element classes, and exact schema enums/scopes rather than repeated malformed guesses.".into(),
            ],
            stop_conditions: vec![
                "The final claim would require knowledge that is neither discoverable nor acquired.".into(),
                "The agent skipped must-read guidance or cannot reconstruct the selected path.".into(),
                "Validation is green only because the model avoided relevant element classes or obligations.".into(),
                "Screenshots are blank/all-black/near-uniform or do not visibly frame the target assembly or requested material/finish cues.".into(),
            ],
            observability_events: vec![
                "guidance ids and versions read".into(),
                "curated path discovery results captured".into(),
                "validation findings and target-framed screenshot paths captured".into(),
                "unresolved CorpusGap ids captured".into(),
            ],
            recommended_profile: Some("authoring for model writes; inspection for audit-only work".into()),
            ..GuidanceCardInfo::default()
        },
        GuidanceCardInfo {
            id: "dkg.trajectory_eval".into(),
            title: "Trajectory Eval Rubric".into(),
            task_tags: vec![
                "trajectory".into(),
                "eval".into(),
                "qa".into(),
                "observability".into(),
            ],
            summary: "Evaluate not only what the agent produced, but whether it followed the required MCP trajectory: bootstrap, progressive disclosure, curated-path choice, validation, target-visible screenshots, and gap closeout.".into(),
            referenced_tool_ids: vec![
                "get_instance_info".into(),
                "get_authoring_guidance".into(),
                "get_capability_snapshot".into(),
                "get_guidance_card".into(),
                "get_agent_skill".into(),
                "discover_curated_paths".into(),
                "request_corpus_expansion".into(),
                "run_validation_v2".into(),
                "take_screenshot".into(),
            ],
            next_card_ids: vec![
                "dkg.authoring_run_contract".into(),
                "dkg.close_gap".into(),
            ],
            json_examples: vec![serde_json::json!({
                "trajectory_scores": {
                    "bootstrap": "pass",
                    "progressive_disclosure": "pass",
                    "curated_path_selection": "pass|gap",
                    "verification": "pass",
                    "hallucination_or_bluffing": "fail_if_any"
                }
            })],
            body_markdown: Some(
                "A fluent final model can still fail if the agent skipped the trajectory. \
                 Score the run on: (1) bootstrap read the instance, guidance, snapshot, and \
                 must-read cards/skills; (2) progressive disclosure fetched only task-relevant \
                 deep context; (3) each element class probed curated paths before geometry; \
                 (4) unsupported claims became CorpusGaps rather than primitive stand-ins; \
                 (5) validation, AABB checks where relevant, terrain samples where relevant, \
                 and screenshots that visibly frame the target assembly were performed and are \
                 not blank/all-black/near-uniform; (6) the final claim matches the evidence, \
                 including requested visible material/finish cues or explicit unresolved gaps."
                    .into(),
            ),
            phase: Some("qa".into()),
            required_trajectory_tool_ids: vec![
                "get_instance_info".into(),
                "get_agent_guidance_packet".into(),
                "get_capability_snapshot".into(),
                "discover_curated_paths".into(),
                "run_validation_v2".into(),
                "take_screenshot".into(),
            ],
            success_criteria: vec![
                "The authoring path can be reviewed from tool-call evidence, not inferred from the final geometry.".into(),
                "Unsupported or missing knowledge is visible as CorpusGap state or an explicit blocked claim.".into(),
                "Verification covers both deterministic validators and visual/geometric inspection of nonblank, target-framed images.".into(),
            ],
            stop_conditions: vec![
                "The agent cannot identify which curated path or gap justified a promoted element.".into(),
                "A higher refinement state is claimed without strictly more resolved content.".into(),
                "Screenshots or validators contradict the final claim, are blank/all-black/near-uniform, crop the target, or mostly show terrain/shadow/unrelated context.".into(),
            ],
            observability_events: vec![
                "required trajectory tool ids seen".into(),
                "selected execution path and executable flags captured".into(),
                "validation/target-framed screenshot evidence captured".into(),
            ],
            recommended_profile: Some("inspection for trajectory audit; authoring for repair".into()),
            ..GuidanceCardInfo::default()
        },
        GuidanceCardInfo {
            id: "dkg.design_resources".into(),
            title: "Start From Design Resources".into(),
            task_tags: vec![
                "design".into(),
                "authoring".into(),
                "discovery".into(),
                "morphology".into(),
                "curation".into(),
            ],
            summary: "Before authoring geometry, select or acquire a typology/resource and derive positive invariants; do not brute-force arbitrary primitives and wait for validators or screenshots to reject them.".into(),
            referenced_tool_ids: vec![
                "get_capability_snapshot".into(),
                "discover_curated_paths".into(),
                "acquire_corpus_passage".into(),
                "request_corpus_expansion".into(),
                "save_recipe_draft".into(),
                "save_assembly_pattern_draft".into(),
                "definition.create".into(),
                "run_validation_v2".into(),
                "take_screenshot".into(),
            ],
            next_card_ids: vec![
                "dkg.no_curated_path".into(),
                "dkg.close_gap".into(),
                "dkg.executable_asset".into(),
            ],
            json_examples: vec![serde_json::json!({
                "element_class": "component",
                "path_kind": "prior",
                "context": {
                    "target_state": "Conceptual",
                    "derive_positive_invariants": true
                }
            })],
            body_markdown: Some(
                "Use MCP as a progressive-disclosure design-resource harness:\n\
                 1. Identify the element class, intended typology/system, target refinement \
                 state, and context.\n\
                 2. Discover resources with recipe, parametric, definition, and prior path \
                 kinds. Prefer executable or materializable resources when they exist.\n\
                 3. Convert resources into positive invariants: what must be true for the \
                 design to make sense physically, visually, and semantically.\n\
                 4. If the resource is missing, notify the Talos curator through request_corpus_expansion \
                 and follow dkg.curator.notification. The curator acquires and proposes shared \
                 knowledge through governed MCP; the user agent consumes the released remedy. \
                 Do not bury missing reusable knowledge inside one-off primitive geometry.\n\
                 5. Author from the resource-backed invariant checklist. Validation and \
                 screenshots are evidence that the design was realized, not a brute-force \
                 search strategy and not a blacklist of every absurd shape to avoid."
                    .into(),
            ),
            ..GuidanceCardInfo::default()
        },
        GuidanceCardInfo {
            id: "dkg.no_curated_path".into(),
            title: "No Curated Path Is A Gap".into(),
            task_tags: vec!["gap".into(), "anti_bluff".into()],
            summary: "Empty discovery is explicit NoCuratedPath; request corpus expansion is only the opening step, never completion.".into(),
            referenced_tool_ids: vec![
                "discover_curated_paths".into(),
                "request_corpus_expansion".into(),
            ],
            next_card_ids: vec!["dkg.close_gap".into()],
            json_examples: vec![serde_json::json!({
                "path_kind": "recipe",
                "element_class": "component",
                "context": { "target_state": "Constructible" }
            })],
            body_markdown: None,
        ..GuidanceCardInfo::default()
        },
        GuidanceCardInfo {
            id: "dkg.close_gap".into(),
            title: "Close The Gap As Knowledge".into(),
            task_tags: vec!["curation".into(), "draft".into()],
            summary: "Talos's curator owns acquisition and release. The user's agent reports the gap and retries with reviewed knowledge. For an assigned curator: acquire evidence, normalize vocabulary into reusable aliases, classify scope (generic vs jurisdiction/standard/product/catalog), install the right corpus asset, and prove rediscovery; consultable-only drafts and one-off geometry do not close authoring gaps.".into(),
            referenced_tool_ids: vec![
                "discover_curated_paths".into(),
                "select_recipe".into(),
                "acquire_corpus_passage".into(),
                "lookup_source_passage".into(),
                "list_catalog_providers".into(),
                "catalog_query".into(),
                "save_recipe_draft".into(),
                "save_assembly_pattern_draft".into(),
                "definition.create".into(),
                "definition.instantiate_hosted".into(),
                "bim_void.declare_for_definition".into(),
                "parametric.create".into(),
                "materialize_learned_asset".into(),
            ],
            next_card_ids: vec!["dkg.executable_asset".into()],
            json_examples: vec![serde_json::json!({
                "scope": "project",
                "label": "Learned component family",
                "target_class": "component",
                "jurisdiction": "<region-or-jurisdiction-if-known>",
                "source_passage_refs": []
            })],
            body_markdown: Some(
                "Ownership: the user's agent records gaps through request_corpus_expansion or search_corpus_knowledge, checks get_harness_incident_status, and retries after reviewed release. Local-only is not queued repair. A reference passage is grounding, not an executable recipe. The acquisition instructions below apply to the Talos curator or an explicitly assigned acquisition task; use the curation profile for draft tools.\n\nWhen domain practice affects geometry, semantics, validation, or procurement, close the gap as scoped knowledge, not as a local modeling trick.\n\nScope every claim before saving it: generic physical principle; jurisdiction or region; code/standard/regulatory source; manufacturer or product line; off-the-shelf catalog row; or project-only assumption. Use the most specific applicable scope. Do not hard-code any country into the harness: infer the project/request region when explicit, otherwise keep the knowledge generic or ask/record the region gap. For physical dimensions, interfaces, materials, tolerances and product configurations, prefer region-applicable regulations, standards, supplier catalogs, and manufacturer instructions before generic defaults.\n\nRetrieve progressively and narrowly. First discover by element class, path kind, target state, region/jurisdiction when known, and the natural user terms plus normalized terms. Read only the guidance cards, passages, catalog rows, and Definitions needed for the next authoring decision; do not flood the agent context with a whole regional corpus.\n\nChoose the corpus asset by reuse shape: parametric family for sized systems such as repeated components or layered assemblies; Definition library entry for composable parts such as parts, fixtures, hosted components, and reusable product assemblies; recipe or assembly pattern for domain procedures and layered systems; catalog row/material spec for procurement and BOM identity; validator or rule pack for hard requirements.\n\nBOM-relevant knowledge must preserve catalog/provider identity and off-the-shelf dimensions where available. Do not invent component dimensions, material thicknesses, connection requirements or product sizes from generic memory when the prompt or project locale implies a regional supply chain. If evidence is missing, record the CorpusGap and leave the value as an explicit assumption instead of promoting it.\n\nAfter saving passages/drafts/Definitions/catalog-backed assets, rediscover using the natural user terms and the normalized English terms, then use the discovered executable or consultable path.".into(),
            ),
        ..GuidanceCardInfo::default()
        },

        GuidanceCardInfo {
            id: "dkg.executable_asset".into(),
            title: "Executable Learned Assets".into(),
            task_tags: vec!["execution".into(), "geometry".into()],
            summary: "A learned asset closes an authoring gap only after it has an executable path, evidence-backed geometry claim, validation, and screenshot review.".into(),
            referenced_tool_ids: vec![
                "materialize_learned_asset".into(),
                "parametric.create".into(),
                "run_validation_v2".into(),
                "take_screenshot".into(),
            ],
            next_card_ids: Vec::new(),
            json_examples: vec![serde_json::json!({ "asset_id": "recipe_draft.v1/learned.asset", "overrides": {} })],
            body_markdown: None,
        ..GuidanceCardInfo::default()
        },
        GuidanceCardInfo {
            id: "dkg.local_frames".into(),
            title: "Author Angled Volumes In A Local Frame".into(),
            task_tags: vec!["authoring".into(), "groups".into(), "geometry".into()],
            summary: "To build an angled or compound volume (wings meeting at a non-90 degree \
angle, a tilted block), do NOT compute rotated world coordinates by hand. Make a group with a \
local frame, enter it, and author everything AXIS-ALIGNED in clean local coords — the frame \
carries the angle so every wall and gable-end inherits it and can never be left at the wrong \
angle. Either set frame_rotate_euler_deg on the group at create time, or build axis-aligned and \
then `transform` the whole group as one rigid unit about its junction corner. get_editing_context \
reports the active frame. ADR-058.".into(),
            referenced_tool_ids: vec![
                "create_entity".into(),
                "enter_group".into(),
                "exit_group".into(),
                "transform".into(),
                "get_editing_context".into(),
            ],
            next_card_ids: Vec::new(),
            json_examples: vec![
                serde_json::json!({
                    "type": "group",
                    "name": "living_wing",
                    "frame_origin": [12.0, 0.0, 4.0],
                    "frame_rotate_euler_deg": [0.0, 18.0, 0.0]
                }),
                serde_json::json!({
                    "element_ids": ["<group_id>"],
                    "operation": "rotate",
                    "axis": "Y",
                    "value": 18.0,
                    "pivot": [12.0, 0.0, 4.0]
                }),
            ],
            body_markdown: None,
        ..GuidanceCardInfo::default()
        },
    ]
}

// ---------------------------------------------------------------------------
// PP74: Constraint layer handlers
// ---------------------------------------------------------------------------

#[cfg(feature = "model-api")]
fn handle_list_constraints(world: &World, _scope: Option<String>) -> Vec<ConstraintInfo> {
    use crate::capability_registry::CapabilityRegistry;

    let Some(registry) = world.get_resource::<CapabilityRegistry>() else {
        return Vec::new();
    };
    registry
        .constraint_descriptors()
        .iter()
        .map(|d| ConstraintInfo {
            id: d.id.0.clone(),
            label: d.label.clone(),
            description: d.description.clone(),
            default_severity: d.default_severity.as_str().to_string(),
            rationale: d.rationale.clone(),
            element_classes: d
                .applicability
                .element_classes
                .iter()
                .map(|c| c.0.clone())
                .collect(),
            required_state: d
                .applicability
                .required_state
                .map(|s| s.as_str().to_string()),
        })
        .collect()
}

/// Return current validation findings for the requested scope.
///
/// The scheduled `Findings` cache is useful for `explain_finding_v2`, but the
/// MCP-facing validation tool must not report success merely because that cache
/// is missing or stale. Compute direct findings first, then merge any cached
/// sweep findings that are not already represented.
#[cfg(feature = "model-api")]
fn handle_run_validation_v2(world: &World, element_id: Option<u64>) -> Vec<ValidationFindingInfo> {
    use crate::plugins::validation::Findings;

    let mut current = Vec::new();
    if let Some(eid) = element_id {
        if crate::plugins::refinement::is_parked_refinement_entity(world, ElementId(eid)) {
            return Vec::new();
        }
        if let Ok(findings) = handle_run_validation(world, eid) {
            current.extend(findings);
        }
    } else {
        for eid in validation_element_ids(world) {
            if let Ok(findings) = handle_run_validation(world, eid) {
                merge_unique_validation_findings(&mut current, findings);
            }
        }
    }

    if let Some(findings) = world.get_resource::<Findings>() {
        let cached: Vec<ValidationFindingInfo> = if let Some(eid) = element_id {
            findings
                .cache
                .iter()
                .filter(move |((_, e), _)| *e == eid)
                .flat_map(|(_, v)| v.iter())
                .map(finding_to_info)
                .collect()
        } else {
            findings.all().map(finding_to_info).collect()
        };
        merge_unique_validation_findings(&mut current, cached);
    }

    current.sort_by(|a, b| {
        a.entity_element_id
            .cmp(&b.entity_element_id)
            .then_with(|| a.finding_id.cmp(&b.finding_id))
    });
    current
}

#[cfg(feature = "model-api")]
fn validation_element_ids(world: &World) -> Vec<u64> {
    let mut ids = Vec::new();
    // A world that has never held an authored entity has no `ElementId`
    // registered, so the query cannot be built. That is an empty document, not
    // an error — unwrapping here panicked the model-api worker and closed the
    // response channel.
    let Some(mut q) = world.try_query::<&ElementId>() else {
        return ids;
    };
    for id in q.iter(world) {
        if crate::plugins::refinement::is_parked_refinement_entity(world, *id) {
            continue;
        }
        ids.push(id.0);
    }
    ids.sort_unstable();
    ids.dedup();
    ids
}

#[cfg(feature = "model-api")]
fn merge_unique_validation_findings(
    target: &mut Vec<ValidationFindingInfo>,
    findings: impl IntoIterator<Item = ValidationFindingInfo>,
) {
    let mut seen: HashSet<String> = target
        .iter()
        .map(|finding| finding.finding_id.clone())
        .collect();
    for finding in findings {
        if seen.insert(finding.finding_id.clone()) {
            target.push(finding);
        }
    }
}

/// Convert a `Finding` to the MCP-facing `ValidationFindingInfo`.
#[cfg(feature = "model-api")]
fn finding_to_info(f: &crate::capability_registry::Finding) -> ValidationFindingInfo {
    ValidationFindingInfo {
        finding_id: f.id.0.clone(),
        entity_element_id: f.subject,
        validator: f.constraint_id.0.clone(),
        severity: f.severity.as_str().to_string(),
        message: f.message.clone(),
        rationale: f.rationale.clone(),
        // obligation_id not carried on PP74 Finding; left None here.
        // The finding_id encodes obligation identity in its string format.
        obligation_id: None,
        // Surface the grounding passage so an agent can follow it with
        // `lookup_source_passage` and read the knowledge behind the finding.
        passage_ref: f.backlink.as_ref().map(|p| p.0.clone()),
    }
}

/// Look up a finding by `FindingId` in the `Findings` index and return a rich
/// explanation JSON object.
#[cfg(feature = "model-api")]
fn handle_explain_finding_v2(world: &World, finding_id: String) -> ApiResult<serde_json::Value> {
    use crate::capability_registry::{CapabilityRegistry, FindingId};
    use crate::plugins::validation::Findings;

    let fid = FindingId(finding_id.clone());

    let Some(findings) = world.get_resource::<Findings>() else {
        return Err("Findings resource not initialised; run a validation sweep first".into());
    };

    let Some(finding) = findings.index.get(&fid) else {
        return Err(format!("Unknown finding_id '{finding_id}'"));
    };

    let constraint_rationale = world
        .get_resource::<CapabilityRegistry>()
        .and_then(|r| r.constraint_descriptor(&finding.constraint_id))
        .map(|c| c.rationale.clone())
        .unwrap_or_else(|| finding.rationale.clone());

    Ok(serde_json::json!({
        "finding_id": finding.id.0,
        "constraint_id": finding.constraint_id.0,
        "subject_element_id": finding.subject,
        "severity": finding.severity.as_str(),
        "message": finding.message,
        "rationale": constraint_rationale,
        "backlink": finding.backlink.as_ref().map(|p| &p.0),
        "emitted_at": finding.emitted_at,
    }))
}

#[cfg(feature = "model-api")]
fn handle_preview_promotion(
    world: &mut World,
    element_id: u64,
    target_state_str: String,
    recipe_id: Option<String>,
    overrides: serde_json::Value,
) -> ApiResult<PreviewPromotionResult> {
    let plan = build_refinement_promotion_plan(
        world,
        element_id,
        target_state_str.clone(),
        recipe_id,
        overrides,
    )?;
    if plan.corpus_gap_required {
        ensure_setting_out_thickness_corpus_gap(world, element_id)?;
    }

    Ok(PreviewPromotionResult {
        element_id,
        would_transition_to: target_state_str,
        obligation_set: plan.obligations.clone(),
        findings: plan.findings.clone(),
        plan,
    })
}

#[cfg(feature = "model-api")]
fn ensure_setting_out_thickness_corpus_gap(world: &mut World, element_id: u64) -> ApiResult<()> {
    let element_class = find_entity_by_element_id_readonly(world, ElementId(element_id))
        .and_then(|entity| world.get::<crate::capability_registry::ElementClassAssignment>(entity))
        .map(|assignment| assignment.element_class.0.clone());
    let already_recorded = world
        .get_resource::<crate::plugins::corpus_gap::CorpusGapQueue>()
        .is_some_and(|queue| {
            queue.list().iter().any(|gap| {
                gap.element_class == element_class
                    && gap.missing_artifact_kind == "setting_out_thickness_prior"
            })
        });
    if already_recorded {
        return Ok(());
    }
    handle_request_corpus_expansion(
        world,
        element_class,
        active_jurisdiction(world, &serde_json::Value::Null),
        "setting_out_thickness_prior".to_string(),
        format!(
            "Entity {element_id} needs a new envelope reservation but has no explicit SettingOutContract, authored stack/physical thickness, or evidence-backed construction-system/jurisdiction prior"
        ),
    )?;
    Ok(())
}

#[cfg(feature = "model-api")]
fn current_model_revision(world: &World) -> u64 {
    world
        .get_resource::<History>()
        .map(History::model_revision)
        .unwrap_or(0)
}

#[cfg(feature = "model-api")]
fn refinement_capability_snapshot_fingerprint(world: &World) -> String {
    let snapshot = handle_get_capability_snapshot(world, true);
    let bytes = serde_json::to_vec(&snapshot).unwrap_or_default();
    blake3::hash(&bytes).to_hex().to_string()
}

#[cfg(feature = "model-api")]
fn has_executable_refinement_path(
    world: &World,
    recipe_id: Option<&str>,
    target_state: crate::plugins::refinement::RefinementState,
) -> bool {
    let Some(recipe_id) = recipe_id else {
        return false;
    };
    let family_id = crate::capability_registry::RecipeFamilyId(recipe_id.to_string());
    let native = world
        .get_resource::<crate::capability_registry::CapabilityRegistry>()
        .and_then(|registry| registry.recipe_family_descriptor(&family_id))
        .is_some_and(|recipe| recipe.supported_refinement_levels.contains(&target_state));
    let scripted = world
        .get_resource::<crate::curation::RecipeArtifactRegistry>()
        .and_then(|registry| registry.get_by_family(&family_id))
        .is_some_and(|artifact| {
            artifact.supported_refinement_states.contains(&target_state)
                && matches!(
                    artifact.body,
                    crate::curation::recipes::RecipeBody::AuthoringScript { .. }
                )
        });
    native || scripted
}

#[cfg(feature = "model-api")]
#[derive(Debug, Clone)]
struct SettingOutEvaluation {
    resolution: crate::plugins::refinement::SettingOutResolution,
    impact: Option<crate::plugins::refinement::DimensionImpact>,
    resolved_contract: Option<crate::plugins::refinement::SettingOutContract>,
}

#[cfg(feature = "model-api")]
fn override_number(overrides: &serde_json::Value, keys: &[&str]) -> Option<f64> {
    let object = overrides.as_object()?;
    keys.iter().find_map(|key| object.get(*key)?.as_f64())
}

#[cfg(feature = "model-api")]
fn override_text<'a>(overrides: &'a serde_json::Value, keys: &[&str]) -> Option<&'a str> {
    let object = overrides.as_object()?;
    keys.iter().find_map(|key| object.get(*key)?.as_str())
}

#[cfg(feature = "model-api")]
fn authored_stack_thickness_mm(
    overrides: &serde_json::Value,
    policy: Option<&crate::plugins::refinement::SettingOutPolicy>,
) -> Option<f64> {
    let mut thickness_keys = vec!["stack_thickness_mm", "total_thickness_mm"];
    thickness_keys.extend(
        policy
            .into_iter()
            .flat_map(|policy| policy.thickness_aliases.iter().map(String::as_str)),
    );
    if let Some(thickness) = override_number(overrides, &thickness_keys) {
        return (thickness > 0.0).then_some(thickness);
    }
    let layers = overrides
        .as_object()?
        .get("layers")
        .or_else(|| {
            policy?
                .layer_aliases
                .iter()
                .find_map(|key| overrides.get(key))
        })?
        .as_array()?;
    let thickness = layers
        .iter()
        .filter_map(|layer| {
            layer
                .get("thickness_mm")
                .and_then(serde_json::Value::as_f64)
                .or_else(|| {
                    layer
                        .get("thickness")
                        .and_then(serde_json::Value::as_f64)
                        .map(|metres| metres * 1_000.0)
                })
        })
        .sum::<f64>();
    (thickness > 0.0).then_some(thickness)
}

/// Resolve physical representation through existing refinement satisfaction
/// evidence. Assembly membership is generic; no wall parameter or class is used.
#[cfg(feature = "model-api")]
fn governing_physical_thickness_mm(world: &World, root: ElementId) -> Result<Option<f64>, String> {
    use crate::plugins::{
        modeling::assembly::SemanticAssembly,
        refinement::{
            is_parked_refinement_entity, query_refined_into, ObligationSet, ObligationStatus,
        },
    };
    fn in_active_scope(world: &World, root: ElementId, target: ElementId) -> bool {
        let mut visited = std::collections::BTreeSet::new();
        let mut pending = vec![root];
        while let Some(id) = pending.pop() {
            if !visited.insert(id.0) || is_parked_refinement_entity(world, id) {
                continue;
            }
            if id == target {
                return true;
            }
            pending.extend(query_refined_into(world, id));
            if let Some(entity) = find_entity_by_element_id_readonly(world, id) {
                if let Some(assembly) = world.get::<SemanticAssembly>(entity) {
                    pending.extend(assembly.members.iter().map(|member| member.target));
                }
                if let Some(group) =
                    world.get::<crate::plugins::modeling::group::GroupMembers>(entity)
                {
                    pending.extend(group.member_ids.iter().copied());
                }
            }
        }
        false
    }
    let mut visited = std::collections::BTreeSet::new();
    let mut current = root;
    loop {
        if !visited.insert(current.0) {
            return Err(format!(
                "Cyclic setting-out physical representation at element {}",
                current.0
            ));
        }
        let entity = find_entity_by_element_id_readonly(world, current).ok_or_else(|| {
            format!(
                "Setting-out physical representation {} is missing",
                current.0
            )
        })?;
        if is_parked_refinement_entity(world, current) {
            return Err(format!(
                "Setting-out physical representation {} is parked",
                current.0
            ));
        }
        let direct_bindings = world.get::<ObligationSet>(entity);
        // Older instantiate_recipe captures relocated all obligations onto the
        // owner group. Resolve that persisted evidence, never the locator AABB.
        // A unique semantic owner is required and the target is still checked
        // against this locator's active refinement subtree below.
        let owners: Vec<_> = world
            .iter_entities()
            .filter(|candidate| {
                candidate
                    .get::<crate::plugins::modeling::group::GroupMembers>()
                    .is_some_and(|group| group.member_ids.contains(&current))
                    && candidate
                        .get::<crate::capability_registry::ElementClassAssignment>()
                        .is_some()
                    && candidate
                        .get::<ElementId>()
                        .is_some_and(|id| !is_parked_refinement_entity(world, *id))
            })
            .collect();
        let legacy_owners: &[_] = if direct_bindings.is_none() {
            &owners
        } else {
            &[]
        };
        if legacy_owners.len() > 1 {
            return Err(format!(
                "Ambiguous semantic owners for setting-out locator {}",
                current.0
            ));
        }
        // A recipe locator's bindings name members of its classed owner group,
        // so their scope is the owner's subtree, not the bare locator's.
        let scope_root = (owners.len() == 1)
            .then(|| owners.first())
            .flatten()
            .and_then(|owner| owner.get::<ElementId>().copied())
            .unwrap_or(current);
        let bindings = direct_bindings.or_else(|| {
            legacy_owners
                .first()
                .and_then(|owner| owner.get::<ObligationSet>())
        });
        let targets = bindings
            .into_iter()
            .flat_map(|set| &set.entries)
            .filter(|entry| {
                matches!(
                    entry.id.0.as_str(),
                    "setting_out_reservation" | "coarse_envelope"
                )
            })
            .filter_map(|entry| match entry.status {
                ObligationStatus::SatisfiedBy(id) => Some(id),
                _ => None,
            })
            .collect::<std::collections::BTreeSet<_>>();
        if targets.len() > 1 {
            return Err(format!(
                "Ambiguous setting-out physical representations for element {}: {:?}; coarse_envelope and setting_out_reservation must be satisfied by the same physical element (the one whose thickness sets out the assembly)",
                current.0, targets
            ));
        }
        let Some(target) = targets.into_iter().next().map(ElementId) else {
            let thickness = direct_authored_physical_thickness_mm(world, current);
            return if current != root && thickness.is_none() {
                Err(format!(
                    "Setting-out physical representation {} has no measurable authored thickness",
                    current.0
                ))
            } else {
                Ok(thickness)
            };
        };
        if target == current {
            return direct_authored_physical_thickness_mm(world, current).map(Some)
                .ok_or_else(|| format!("Setting-out physical representation {} has no measurable authored thickness", current.0));
        }
        if find_entity_by_element_id_readonly(world, target).is_none() {
            return Err(format!(
                "Setting-out physical representation {} is missing",
                target.0
            ));
        }
        if !in_active_scope(world, scope_root, target) {
            return Err(format!(
                "Setting-out physical representation {} is not an active member of refinement {}",
                target.0, current.0
            ));
        }
        current = target;
    }
}

#[cfg(feature = "model-api")]
fn authored_physical_thickness_mm(world: &World, element_id: ElementId) -> Option<f64> {
    governing_physical_thickness_mm(world, element_id)
        .ok()
        .flatten()
}

#[cfg(feature = "model-api")]
fn direct_authored_physical_thickness_mm(world: &World, element_id: ElementId) -> Option<f64> {
    let snapshot = capture_entity_snapshot(world, element_id)?;
    let fields = snapshot.property_fields();
    if let Some(thickness) = fields
        .iter()
        .find(|field| field.name == "total_thickness")
        .or_else(|| fields.iter().find(|field| field.name == "thickness"))
        .and_then(|field| field.value.clone())
        .and_then(|value| match value {
            crate::authored_entity::PropertyValue::Scalar(value) => Some(value as f64),
            _ => None,
        })
    {
        return (thickness > 0.0).then_some(thickness * 1_000.0);
    }
    infer_host_thickness_from_snapshot(&snapshot)
        .map(|thickness| thickness as f64 * 1_000.0)
        .filter(|thickness| *thickness > 0.0)
}

#[cfg(feature = "model-api")]
fn active_jurisdiction(world: &World, overrides: &serde_json::Value) -> Option<String> {
    override_text(overrides, &["jurisdiction", "region"])
        .map(str::to_string)
        .or_else(|| {
            world
                .get_resource::<crate::semantics::ActiveJurisdiction>()
                .and_then(|active| active.0.as_ref())
                .map(|tag| tag.as_str().to_string())
        })
}

#[cfg(feature = "model-api")]
fn parse_dimension_impact_choice(
    overrides: &serde_json::Value,
) -> Option<crate::plugins::refinement::DimensionImpactChoiceKind> {
    use crate::plugins::refinement::DimensionImpactChoiceKind;
    match override_text(overrides, &["dimension_impact_choice"])? {
        "preserve_exterior_envelope" => Some(DimensionImpactChoiceKind::PreserveExteriorEnvelope),
        "preserve_interior_clear" => Some(DimensionImpactChoiceKind::PreserveInteriorClear),
        "preserve_governing_grid" => Some(DimensionImpactChoiceKind::PreserveGoverningGrid),
        _ => None,
    }
}

#[cfg(feature = "model-api")]
fn contract_for_dimension_choice(
    contract: &crate::plugins::refinement::SettingOutContract,
    required_thickness_mm: f64,
    choice: crate::plugins::refinement::DimensionImpactChoiceKind,
) -> crate::plugins::refinement::SettingOutContract {
    use crate::plugins::refinement::{
        DimensionImpactChoiceKind, SettingOutDatum, SettingOutLockedDimension,
    };
    let mut resolved = contract.clone();
    resolved.revision = resolved.revision.saturating_add(1);
    resolved.locked_dimensions.clear();
    match choice {
        DimensionImpactChoiceKind::PreserveExteriorEnvelope => {
            resolved.datum = SettingOutDatum::ExteriorFace;
            resolved.reserved_negative_offset_mm = required_thickness_mm;
            resolved.reserved_positive_offset_mm = 0.0;
            resolved
                .locked_dimensions
                .insert(SettingOutLockedDimension::ExteriorEnvelope);
        }
        DimensionImpactChoiceKind::PreserveInteriorClear => {
            resolved.datum = SettingOutDatum::InteriorFace;
            resolved.reserved_negative_offset_mm = 0.0;
            resolved.reserved_positive_offset_mm = required_thickness_mm;
            resolved
                .locked_dimensions
                .insert(SettingOutLockedDimension::InteriorClear);
        }
        DimensionImpactChoiceKind::PreserveGoverningGrid => {
            resolved.datum = SettingOutDatum::Centreline;
            resolved.reserved_negative_offset_mm = required_thickness_mm * 0.5;
            resolved.reserved_positive_offset_mm = required_thickness_mm * 0.5;
            resolved
                .locked_dimensions
                .insert(SettingOutLockedDimension::Grid);
        }
    }
    resolved
}

#[cfg(feature = "model-api")]
fn evaluate_setting_out(
    world: &World,
    entity: Entity,
    element_id: ElementId,
    element_class: &str,
    overrides: &serde_json::Value,
) -> SettingOutEvaluation {
    use crate::plugins::refinement::{
        DimensionImpact, DimensionImpactChoice, DimensionImpactChoiceKind, SettingOutContract,
        SettingOutDatum, SettingOutLockedDimension, SettingOutResolution, SettingOutSource,
        SettingOutThicknessPriorRegistry, SettingOutThicknessSource,
    };

    let existing_contract = world.get::<SettingOutContract>(entity).cloned();
    let policy = world
        .get_resource::<crate::plugins::refinement::SettingOutPolicies>()
        .and_then(|registry| registry.for_class(element_class));
    let stack_thickness = authored_stack_thickness_mm(overrides, policy);
    let physical_thickness = authored_physical_thickness_mm(world, element_id);
    let mut system_keys = vec!["system", "system_id"];
    system_keys.extend(
        policy
            .into_iter()
            .flat_map(|policy| policy.system_aliases.iter().map(String::as_str)),
    );
    let construction_system = override_text(overrides, &system_keys)
        .map(str::to_string)
        .or_else(|| {
            world
                .get::<crate::plugins::refinement::SemanticIntent>(entity)
                .and_then(|intent| override_text(&intent.parameters, &system_keys))
                .map(str::to_string)
        });
    let jurisdiction = active_jurisdiction(world, overrides);
    let prior = world
        .get_resource::<SettingOutThicknessPriorRegistry>()
        .and_then(|registry| {
            registry
                .select(
                    element_class,
                    construction_system.as_deref(),
                    jurisdiction.as_deref(),
                )
                .cloned()
        });

    let (required_thickness_mm, source, source_ref) = if let Some(thickness) = stack_thickness {
        (
            Some(thickness),
            SettingOutThicknessSource::AuthoredStack,
            None,
        )
    } else if let Some(contract) = existing_contract.as_ref() {
        (
            Some(contract.reserved_thickness_mm()),
            SettingOutThicknessSource::ExplicitContract,
            contract.source_ref.clone(),
        )
    } else if let Some(thickness) = physical_thickness {
        (
            Some(thickness),
            SettingOutThicknessSource::AuthoredPhysical,
            None,
        )
    } else if let Some(prior) = prior.as_ref() {
        (
            Some(prior.thickness_mm),
            SettingOutThicknessSource::EvidenceBackedPrior,
            Some(prior.source_ref.clone()),
        )
    } else {
        (None, SettingOutThicknessSource::CorpusGap, None)
    };

    let proposed_contract = if existing_contract.is_none() {
        required_thickness_mm.map(|thickness| {
            if let Some(prior) = prior
                .as_ref()
                .filter(|_| matches!(source, SettingOutThicknessSource::EvidenceBackedPrior))
            {
                SettingOutContract {
                    revision: 1,
                    datum: SettingOutDatum::Centreline,
                    locked_dimensions: BTreeSet::from([SettingOutLockedDimension::Grid]),
                    reserved_negative_offset_mm: prior.negative_offset_mm,
                    reserved_positive_offset_mm: prior.positive_offset_mm,
                    source: SettingOutSource::Prior,
                    confidence: prior.confidence,
                    tolerance_mm: 1.0,
                    source_ref: Some(prior.source_ref.clone()),
                }
            } else {
                SettingOutContract {
                    revision: 1,
                    datum: SettingOutDatum::Centreline,
                    locked_dimensions: BTreeSet::from([SettingOutLockedDimension::Grid]),
                    reserved_negative_offset_mm: thickness * 0.5,
                    reserved_positive_offset_mm: thickness * 0.5,
                    source: SettingOutSource::AuthoredPhysical,
                    confidence: 1.0,
                    tolerance_mm: 1.0,
                    source_ref: None,
                }
            }
        })
    } else {
        None
    };

    let governing = existing_contract
        .clone()
        .or_else(|| proposed_contract.clone());
    let accepted_choice = parse_dimension_impact_choice(overrides);
    let impact = governing.as_ref().and_then(|contract| {
        let required = required_thickness_mm?;
        let reserved = contract.reserved_thickness_mm();
        let excess = required - reserved;
        (excess > contract.tolerance_mm.max(0.0)).then(|| DimensionImpact {
            reserved_thickness_mm: reserved,
            required_thickness_mm: required,
            excess_mm: excess,
            conflicts: contract
                .locked_dimensions
                .iter()
                .map(|locked| format!("{locked:?}"))
                .collect(),
            choices: vec![
                DimensionImpactChoice {
                    choice: DimensionImpactChoiceKind::PreserveExteriorEnvelope,
                    effect:
                        "keep the exterior face fixed and consume/reduce interior clear dimension"
                            .to_string(),
                },
                DimensionImpactChoice {
                    choice: DimensionImpactChoiceKind::PreserveInteriorClear,
                    effect: "keep the interior face fixed and expand the exterior envelope"
                        .to_string(),
                },
                DimensionImpactChoice {
                    choice: DimensionImpactChoiceKind::PreserveGoverningGrid,
                    effect:
                        "keep the centre/grid datum fixed and distribute growth across both faces"
                            .to_string(),
                },
            ],
            accepted_choice,
        })
    });
    let resolved_contract = match (&governing, required_thickness_mm, accepted_choice, &impact) {
        (Some(contract), Some(required), Some(choice), Some(_)) => {
            Some(contract_for_dimension_choice(contract, required, choice))
        }
        (Some(contract), _, _, _) => Some(contract.clone()),
        _ => None,
    };
    SettingOutEvaluation {
        resolution: SettingOutResolution {
            required_thickness_mm,
            source,
            source_ref,
            governing_contract: existing_contract,
            proposed_contract,
        },
        impact,
        resolved_contract,
    }
}

#[cfg(feature = "model-api")]
fn build_refinement_promotion_plan(
    world: &World,
    element_id: u64,
    target_state_str: String,
    recipe_id: Option<String>,
    overrides: serde_json::Value,
) -> ApiResult<RefinementPromotionPlanInfo> {
    use crate::capability_registry::{
        effective_obligations, CapabilityRegistry, ElementClassAssignment,
    };
    use crate::plugins::refinement::{
        resolve_refinement_subtree, validate_declared_state_obligations, Obligation, ObligationSet,
        ObligationStatus, RefinementState, RefinementStateComponent,
    };

    let target_state = RefinementState::from_str(&target_state_str)
        .ok_or_else(|| format!("Unknown refinement state: '{target_state_str}'"))?;

    let eid = ElementId(element_id);
    ensure_refinable_entity_exists(world, eid)?;
    let entity = find_entity_by_element_id_readonly(world, eid)
        .ok_or_else(|| format!("Entity not found: {element_id}"))?;

    let current_state = world
        .get::<RefinementStateComponent>(entity)
        .map(|component| component.state)
        .unwrap_or_default();
    if target_state <= current_state {
        return Err(format!(
            "Cannot promote from {} to {} — target must be higher",
            current_state.as_str(),
            target_state.as_str()
        ));
    }

    let subtree = resolve_refinement_subtree(world, eid)?;
    let assignment = world.get::<ElementClassAssignment>(entity).cloned();
    let registry = world.get_resource::<CapabilityRegistry>();
    let requested_recipe_id = recipe_id.clone();
    let effective_recipe_id = requested_recipe_id.clone().or_else(|| {
        assignment
            .as_ref()
            .and_then(|assignment| assignment.active_recipe.as_ref())
            .map(|id| id.0.clone())
    });
    let recipe_descriptor = registry.and_then(|registry| {
        effective_recipe_id.as_ref().and_then(|id| {
            registry
                .recipe_family_descriptor(&crate::capability_registry::RecipeFamilyId(id.clone()))
        })
    });
    let class_descriptor = registry.and_then(|registry| {
        assignment
            .as_ref()
            .and_then(|assignment| registry.element_class_descriptor(&assignment.element_class))
    });

    let setting_out_evaluation = assignment
        .as_ref()
        .filter(|assignment| setting_out_policy_applies(world, entity, &assignment.element_class.0))
        .map(|assignment| {
            evaluate_setting_out(world, entity, eid, &assignment.element_class.0, &overrides)
        });

    let mut missing_inputs = Vec::new();
    if setting_out_evaluation.as_ref().is_some_and(|evaluation| {
        matches!(
            evaluation.resolution.source,
            crate::plugins::refinement::SettingOutThicknessSource::CorpusGap
        )
    }) {
        missing_inputs.push(
            "CorpusGap: no explicit setting-out contract, authored stack/physical thickness, or evidence-backed thickness prior"
                .to_string(),
        );
    }
    if let Some(impact) = setting_out_evaluation
        .as_ref()
        .and_then(|evaluation| evaluation.impact.as_ref())
        .filter(|impact| impact.accepted_choice.is_none())
    {
        missing_inputs.push(format!(
            "DimensionImpact: required stack is {:.1} mm but reservation is {:.1} mm; explicitly choose preserve_exterior_envelope, preserve_interior_clear, or preserve_governing_grid",
            impact.required_thickness_mm, impact.reserved_thickness_mm
        ));
    }
    if let Some(recipe_id) = requested_recipe_id.as_deref() {
        if world
            .get_resource::<crate::plugins::recipe_drafts::RecipeDraftRegistry>()
            .and_then(|registry| registry.get(recipe_id))
            .is_some()
        {
            missing_inputs.push(format!(
                "recipe draft '{recipe_id}' is consultable but not executable"
            ));
        } else if recipe_descriptor.is_none()
            && !has_executable_refinement_path(world, Some(recipe_id), target_state)
        {
            missing_inputs.push(format!("unknown recipe family '{recipe_id}'"));
        }
    }
    if let (Some(assignment), Some(recipe)) = (&assignment, recipe_descriptor) {
        if assignment.element_class != recipe.target_class {
            missing_inputs.push(format!(
                "recipe '{}' targets '{}' but entity is assigned to '{}'",
                recipe.id.0, recipe.target_class.0, assignment.element_class.0
            ));
        }
    }
    if let Some(recipe) = recipe_descriptor {
        if !recipe.supported_refinement_levels.contains(&target_state) {
            missing_inputs.push(format!(
                "recipe '{}' does not support target state {}",
                recipe.id.0,
                target_state.as_str()
            ));
        }
        let override_keys = overrides
            .as_object()
            .map(|object| {
                object
                    .keys()
                    .cloned()
                    .collect::<std::collections::BTreeSet<_>>()
            })
            .unwrap_or_default();
        for parameter in &recipe.parameters {
            if parameter.default.is_none() && !override_keys.contains(&parameter.name) {
                missing_inputs.push(format!(
                    "missing required recipe parameter '{}'",
                    parameter.name
                ));
            }
        }
    }

    let obligation_templates = class_descriptor
        .map(|class| {
            let family = effective_recipe_id
                .as_ref()
                .map(|id| crate::capability_registry::RecipeFamilyId(id.clone()));
            let recipe =
                crate::capability_registry::element_refinement(world, entity, family.as_ref());
            effective_obligations(class, recipe, target_state)
        })
        .unwrap_or_default();
    let class_resolution_predicate_available = class_descriptor.is_some_and(|class| {
        class
            .class_min_obligations
            .get(&target_state)
            .is_some_and(|obligations| !obligations.is_empty())
            && class
                .class_min_promotion_critical_paths
                .get(&target_state)
                .is_some_and(|paths| !paths.is_empty())
    });
    let assembly_resolution_predicate_available = world
        .get::<crate::plugins::modeling::assembly::SemanticAssembly>(entity)
        .and_then(|assembly| {
            registry.and_then(|registry| registry.assembly_type_descriptor(&assembly.assembly_type))
        })
        .is_some_and(|descriptor| !descriptor.member_obligations.is_empty());
    let resolution_predicate_available =
        class_resolution_predicate_available || assembly_resolution_predicate_available;
    // A registered assembly-composition contract is itself an executable path:
    // the existing shared member plan can prove or refuse the root claim
    // without generating replacement geometry.
    let executable_path_available = assembly_resolution_predicate_available
        || has_executable_refinement_path(world, effective_recipe_id.as_deref(), target_state);
    if !resolution_predicate_available {
        missing_inputs.push(format!(
            "element class '{}' has no enforceable {} resolution predicate",
            assignment
                .as_ref()
                .map(|assignment| assignment.element_class.0.as_str())
                .unwrap_or("unassigned"),
            target_state.as_str()
        ));
    }
    if !executable_path_available {
        missing_inputs.push(format!(
            "no executable curated path can produce {} content for element {element_id}",
            target_state.as_str()
        ));
    }
    let mut obligation_set = ObligationSet {
        entries: obligation_templates
            .into_iter()
            .map(|template| Obligation {
                id: template.id,
                role: template.role,
                required_by_state: template.required_by_state,
                status: ObligationStatus::Unresolved,
            })
            .collect(),
    };

    // Assembly member-composition obligations (ADR-042 anti-bluff gate).
    // For a SemanticAssembly whose type declares member obligations, evaluate
    // them against live membership. All in-force obligations are surfaced in
    // the obligation set (and thus the findings ladder); the *unmet* ones are
    // pushed into `missing_inputs` so `can_commit` reflects that promoting past
    // a level whose sub-structure is absent is not a clean commit.
    {
        use crate::plugins::modeling::assembly::SemanticAssembly;
        use crate::plugins::refinement::evaluate_assembly_member_obligations;

        let assembly = world.get::<SemanticAssembly>(entity).cloned();
        if let (Some(assembly), Some(registry)) = (assembly, registry) {
            if let Some(descriptor) = registry.assembly_type_descriptor(&assembly.assembly_type) {
                if !descriptor.member_obligations.is_empty() {
                    let evaluated = evaluate_assembly_member_obligations(
                        world,
                        &assembly,
                        &descriptor.member_obligations,
                        target_state,
                    );
                    for ob in evaluated {
                        if matches!(ob.status, ObligationStatus::Unresolved) {
                            missing_inputs.push(format!(
                                "assembly obligation '{}' unmet: {}",
                                ob.id.0, ob.detail
                            ));
                        }
                        obligation_set.entries.push(Obligation {
                            id: ob.id,
                            role: ob.role,
                            required_by_state: ob.required_by_state,
                            status: ob.status,
                        });
                    }
                }
            }
        }
    }

    let obligations: Vec<ObligationInfo> = obligation_set
        .entries
        .iter()
        .map(obligation_to_info)
        .collect();
    let findings: Vec<ValidationFindingInfo> =
        validate_declared_state_obligations(element_id, target_state, &obligation_set)
            .into_iter()
            .map(refinement_finding_to_info)
            .collect();

    let validators = promotion_plan_validators(world, entity, target_state);
    // The stable root carries the active refinement claim. Existing active
    // descendants are inside the affected/inspection scope but are not silently
    // relabelled; recipes may regenerate or add descendants during commit.
    let changed_entities = vec![PromotionPlanEntityChangeInfo {
        element_id: Some(element_id),
        action: "set_refinement_state".to_string(),
        reason: format!("promote the explicit root to {}", target_state.as_str()),
    }];
    let generated_entities = recipe_descriptor
        .map(|recipe| {
            vec![PromotionPlanEntityChangeInfo {
                element_id: None,
                action: "invoke_recipe".to_string(),
                reason: format!("recipe '{}' may create children during commit", recipe.id.0),
            }]
        })
        .unwrap_or_default();
    let mut derived_graph_additions = changed_entities
        .iter()
        .filter_map(|change| change.element_id)
        .map(|id| format!("refinement_state:{id}:{}", target_state.as_str()))
        .collect::<Vec<_>>();
    derived_graph_additions.extend(
        obligations
            .iter()
            .map(|obligation| format!("obligation:{element_id}:{}", obligation.id)),
    );
    derived_graph_additions.extend(
        validators
            .iter()
            .map(|validator| format!("validator:{}", validator.id)),
    );
    if let Some(recipe_id) = effective_recipe_id.as_ref() {
        derived_graph_additions.push(format!("recipe_generate:{recipe_id}"));
    }
    derived_graph_additions.sort();
    derived_graph_additions.dedup();

    Ok(RefinementPromotionPlanInfo {
        plan_id: format!(
            "promotion:{element_id}:{}:{}:{}",
            current_state.as_str(),
            target_state.as_str(),
            effective_recipe_id.as_deref().unwrap_or("-")
        ),
        base_model_revision: current_model_revision(world),
        capability_snapshot_fingerprint: refinement_capability_snapshot_fingerprint(world),
        target: RefinementPromotionTargetInfo {
            kind: "refinement_subtree".to_string(),
            root_element_id: element_id,
        },
        affected_scope: RefinementPromotionScopeInfo {
            root_element_id: subtree.root_element_id,
            default_selected_element_ids: subtree.active_element_ids,
            editable: true,
            project_wide: false,
        },
        current_state: current_state.as_str().to_string(),
        target_state: target_state.as_str().to_string(),
        recipe_id: effective_recipe_id,
        default_commit_policy: "require_clean".to_string(),
        supported_commit_policies: vec![
            "require_clean".to_string(),
            "accept_with_waivers".to_string(),
            "accept_partial".to_string(),
        ],
        changed_entities,
        generated_entities,
        parked_entities: Vec::new(),
        removed_entities: Vec::new(),
        obligations,
        validators,
        missing_inputs: missing_inputs.clone(),
        findings,
        derived_graph_additions,
        resolution_predicate_available,
        executable_path_available,
        setting_out_resolution: setting_out_evaluation
            .as_ref()
            .map(|evaluation| evaluation.resolution.clone()),
        dimension_impact: setting_out_evaluation
            .as_ref()
            .and_then(|evaluation| evaluation.impact.clone()),
        corpus_gap_required: setting_out_evaluation.as_ref().is_some_and(|evaluation| {
            matches!(
                evaluation.resolution.source,
                crate::plugins::refinement::SettingOutThicknessSource::CorpusGap
            )
        }),
        can_commit: missing_inputs.is_empty(),
    })
}

#[cfg(feature = "model-api")]
fn deliverable_inference(
    deliverable: crate::plugins::refinement::RefinementDeliverable,
) -> (
    crate::plugins::refinement::RefinementState,
    f32,
    Vec<crate::plugins::refinement::RefinementInferenceAlternative>,
) {
    use crate::plugins::refinement::{
        RefinementDeliverable as Deliverable, RefinementInferenceAlternative, RefinementState,
    };
    let alternative = |target_state, confidence, rationale: &str| RefinementInferenceAlternative {
        target_state,
        confidence,
        rationale: rationale.to_string(),
    };
    match deliverable {
        Deliverable::MassingStudy => (RefinementState::Conceptual, 0.98, Vec::new()),
        Deliverable::DesignStudy => (RefinementState::Schematic, 0.90, Vec::new()),
        Deliverable::PermitSet => (
            RefinementState::Schematic,
            0.72,
            vec![alternative(
                RefinementState::Detailed,
                0.45,
                "some jurisdictions require locally resolved permit details",
            )],
        ),
        Deliverable::Estimate => (
            RefinementState::Constructible,
            0.78,
            vec![alternative(
                RefinementState::Schematic,
                0.38,
                "an early order-of-magnitude estimate may use coordinated system intent",
            )],
        ),
        Deliverable::FrameDrawing | Deliverable::QuantityTakeoff => {
            (RefinementState::Constructible, 0.96, Vec::new())
        }
        Deliverable::CoordinationModel => (
            RefinementState::Detailed,
            0.84,
            vec![alternative(
                RefinementState::Schematic,
                0.36,
                "early coordination may need only principal systems and datums",
            )],
        ),
        Deliverable::InterfaceDetail => (RefinementState::Detailed, 0.96, Vec::new()),
        Deliverable::ShopTicket | Deliverable::CncOutput => {
            (RefinementState::FabricationReady, 0.99, Vec::new())
        }
    }
}

#[cfg(feature = "model-api")]
fn explicitness_target(
    explicitness: crate::plugins::refinement::RefinementRequestedExplicitness,
) -> crate::plugins::refinement::RefinementState {
    use crate::plugins::refinement::{
        RefinementRequestedExplicitness as Explicitness, RefinementState,
    };
    match explicitness {
        Explicitness::ChooseSystem => RefinementState::Schematic,
        Explicitness::DeclareSpacing
        | Explicitness::ModelMembers
        | Explicitness::QuantityBearingMaterials => RefinementState::Constructible,
        Explicitness::ResolveJunctions => RefinementState::Detailed,
        Explicitness::ProduceFabricationData => RefinementState::FabricationReady,
    }
}

#[cfg(feature = "model-api")]
fn context_inference(
    world: &World,
    scopes: &[crate::plugins::refinement::RefinementInferenceScope],
) -> Option<(
    crate::plugins::refinement::RefinementState,
    crate::plugins::refinement::RefinementInferenceEvidence,
)> {
    use crate::plugins::refinement::{
        list_refinement_branches, RefinementInferenceEvidence, RefinementState,
        RefinementStateComponent, SemanticIntent,
    };
    let mut target = RefinementState::Conceptual;
    let mut details = Vec::new();
    let mut has_signal = false;
    for scope in scopes {
        let root = ElementId(scope.scope.root_element_id);
        let Some(entity) = find_entity_by_element_id_readonly(world, root) else {
            continue;
        };
        let active = world
            .get::<RefinementStateComponent>(entity)
            .map(|state| state.state)
            .unwrap_or_default();
        if active > RefinementState::Conceptual {
            target = target.max(active);
            has_signal = true;
            details.push(format!("entity {} is actively {}", root.0, active.as_str()));
        }
        for branch in list_refinement_branches(world, root)
            .into_iter()
            .filter(|branch| {
                branch.status == crate::plugins::refinement::RefinementBranchStatus::Parked
            })
        {
            target = target.max(branch.target_state);
            has_signal = true;
            details.push(format!(
                "entity {} has a parked {} branch",
                root.0,
                branch.target_state.as_str()
            ));
        }
        if let Some(intent) = world.get::<SemanticIntent>(entity) {
            if intent
                .parameters
                .as_object()
                .is_some_and(|parameters| !parameters.is_empty())
            {
                target = target.max(RefinementState::Schematic);
                has_signal = true;
                details.push(format!("entity {} has authored system facets", root.0));
            }
            if !intent.unresolved_decisions.is_empty() {
                has_signal = true;
                details.push(format!(
                    "entity {} has {} unresolved decision(s)",
                    root.0,
                    intent.unresolved_decisions.len()
                ));
            }
        }
    }
    has_signal.then(|| {
        (
            target,
            RefinementInferenceEvidence {
                kind: "selected_scope_context".to_string(),
                detail: details.join("; "),
                confidence: 0.68,
                source_ref: None,
            },
        )
    })
}

#[cfg(feature = "model-api")]
fn handle_infer_refinement_goal(
    world: &mut World,
    request: crate::plugins::refinement::InferRefinementGoalRequest,
) -> ApiResult<RefinementGoalInfo> {
    use crate::plugins::refinement::{
        RefinementInferenceAlternative, RefinementInferenceEvidence, RefinementState,
    };

    if request.selected_scopes.is_empty() {
        return Err("Outcome inference requires at least one selected scope".to_string());
    }
    let (target_state, evidence, confidence, alternatives, assumption_refs) = if let Some(target) =
        request.explicit_target
    {
        (
            target,
            vec![RefinementInferenceEvidence {
                kind: "explicit_outcome".to_string(),
                detail: format!("the user explicitly selected {}", target.as_str()),
                confidence: 1.0,
                source_ref: None,
            }],
            1.0,
            Vec::new(),
            Vec::new(),
        )
    } else if let Some(deliverable) = request.deliverable {
        let (target, confidence, alternatives) = deliverable_inference(deliverable);
        (
            target,
            vec![RefinementInferenceEvidence {
                kind: "downstream_deliverable".to_string(),
                detail: format!("requested deliverable: {deliverable:?}"),
                confidence,
                source_ref: None,
            }],
            confidence,
            alternatives,
            vec![format!(
                "deliverable_mapping:{deliverable:?}:{}",
                target.as_str()
            )],
        )
    } else if !request.requested_explicitness.is_empty() {
        let target = request
            .requested_explicitness
            .iter()
            .copied()
            .map(explicitness_target)
            .max()
            .unwrap_or(RefinementState::Conceptual);
        (
            target,
            vec![RefinementInferenceEvidence {
                kind: "requested_explicitness".to_string(),
                detail: format!("requested decisions: {:?}", request.requested_explicitness),
                confidence: 0.94,
                source_ref: None,
            }],
            0.94,
            Vec::new(),
            Vec::new(),
        )
    } else if let Some((target, evidence)) = context_inference(world, &request.selected_scopes) {
        (target, vec![evidence], 0.68, Vec::new(), Vec::new())
    } else if let Some(prior) = request.evidence_backed_prior.as_ref() {
        if prior.source_ref.trim().is_empty() {
            return Err("A refinement prior is not evidence-backed without source_ref".into());
        }
        let confidence = prior.confidence.clamp(0.0, 1.0);
        (
            prior.target_state,
            vec![RefinementInferenceEvidence {
                kind: "evidence_backed_prior".to_string(),
                detail: prior.rationale.clone(),
                confidence,
                source_ref: Some(prior.source_ref.clone()),
            }],
            confidence,
            Vec::new(),
            vec![format!("prior:{}", prior.source_ref)],
        )
    } else {
        (
                RefinementState::Conceptual,
                vec![RefinementInferenceEvidence {
                    kind: "no_signal_fallback".to_string(),
                    detail: "no explicit outcome, deliverable, explicitness, selected-scope context, or evidence-backed prior was supplied".to_string(),
                    confidence: 0.40,
                    source_ref: None,
                }],
                0.40,
                vec![RefinementInferenceAlternative {
                    target_state: RefinementState::Schematic,
                    confidence: 0.20,
                    rationale: "choose coordinated design intent if system decisions are intended"
                        .to_string(),
                }],
                vec!["fallback:conceptual_until_outcome_is_clear".to_string()],
            )
    };

    let requested_outcomes = if request.requested_outcomes.is_empty() {
        vec!["the requested scoped outcome".to_string()]
    } else {
        request.requested_outcomes
    };
    let targets = request
        .selected_scopes
        .into_iter()
        .map(|scope| RefinementGoalTargetRequest {
            scope: scope.scope,
            element_class: None,
            target_state: target_state.as_str().to_string(),
            recipe_id: scope.recipe_id,
            overrides: scope.overrides,
        })
        .collect();
    handle_create_refinement_goal(
        world,
        CreateRefinementGoalRequest {
            requested_outcomes,
            targets,
            inference_evidence: evidence,
            inference_confidence: confidence,
            inference_alternatives: alternatives,
            assumption_refs,
        },
    )
}

#[cfg(feature = "model-api")]
fn resolve_refinement_goal_scope(
    world: &World,
    requested_root: ElementId,
) -> ApiResult<(ElementId, String)> {
    use crate::capability_registry::ElementClassAssignment;
    use crate::plugins::modeling::assembly::SemanticAssembly;

    let requested_entity = find_entity_by_element_id_readonly(world, requested_root)
        .ok_or_else(|| format!("Entity {} not found", requested_root.0))?;
    if let Some(assignment) = world.get::<ElementClassAssignment>(requested_entity) {
        return Ok((requested_root, assignment.element_class.0.clone()));
    }

    if let Some(assembly) = world.get::<SemanticAssembly>(requested_entity) {
        let registered = world
            .get_resource::<CapabilityRegistry>()
            .is_some_and(|registry| {
                registry
                    .assembly_type_descriptor(&assembly.assembly_type)
                    .is_some()
            });
        if registered {
            return Ok((requested_root, assembly.assembly_type.clone()));
        }
    }

    // Recipe execution leaves a tiny stable locator in the generated physical
    // group and moves the semantic claim to that group. Selecting either one
    // should therefore target the same refinement aggregate.
    let mut aggregate_candidates = Vec::new();
    for candidate in world.iter_entities() {
        let Some(group) = candidate.get::<GroupMembers>() else {
            continue;
        };
        if !group.member_ids.contains(&requested_root) {
            continue;
        }
        let (Some(id), Some(assignment)) = (
            candidate.get::<ElementId>(),
            candidate.get::<ElementClassAssignment>(),
        ) else {
            continue;
        };
        aggregate_candidates.push((*id, assignment.element_class.0.clone()));
    }
    aggregate_candidates.sort_by_key(|(id, _)| id.0);
    aggregate_candidates.dedup();
    match aggregate_candidates.as_slice() {
        [(aggregate_id, element_class)] => Ok((*aggregate_id, element_class.clone())),
        [] => Err(format!(
            "Entity {} is neither an assigned refinement aggregate nor a registered semantic assembly",
            requested_root.0
        )),
        candidates => Err(format!(
            "Entity {} belongs to multiple refinement aggregates {:?}; select the intended aggregate",
            requested_root.0,
            candidates.iter().map(|(id, _)| id.0).collect::<Vec<_>>()
        )),
    }
}

#[cfg(feature = "model-api")]
pub(crate) fn handle_create_refinement_goal(
    world: &mut World,
    request: CreateRefinementGoalRequest,
) -> ApiResult<RefinementGoalInfo> {
    use crate::plugins::refinement::{
        resolve_refinement_subtree, ClaimPath, RecipeId, RefinementGoal, RefinementGoalRegistry,
        RefinementGoalScopeKind, RefinementGoalStatus, RefinementGoalTarget, RefinementState,
    };

    if request.requested_outcomes.is_empty() {
        return Err("A refinement goal requires at least one requested outcome".into());
    }
    if request.targets.is_empty() {
        return Err("A refinement goal requires at least one explicit target scope".into());
    }

    let base_model_revision = current_model_revision(world);
    let capability_snapshot_fingerprint = refinement_capability_snapshot_fingerprint(world);
    let mut targets = Vec::with_capacity(request.targets.len());
    let mut target_plans = Vec::with_capacity(request.targets.len());

    for mut target in request.targets {
        let target_state = RefinementState::from_str(&target.target_state)
            .ok_or_else(|| format!("Unknown refinement state: '{}'", target.target_state))?;
        let requested_eid = ElementId(target.scope.root_element_id);
        let (eid, assigned_class) = resolve_refinement_goal_scope(world, requested_eid)?;
        target.scope.root_element_id = eid.0;
        let entity = find_entity_by_element_id_readonly(world, eid)
            .ok_or_else(|| format!("Entity {} not found", eid.0))?;
        if target
            .element_class
            .as_ref()
            .is_some_and(|requested| requested != &assigned_class)
        {
            return Err(format!(
                "Entity {} is assigned to '{}' rather than requested class '{}'",
                eid.0,
                assigned_class,
                target.element_class.as_deref().unwrap_or_default()
            ));
        }
        let captured_element_ids = match target.scope.kind {
            RefinementGoalScopeKind::Entity => vec![eid.0],
            RefinementGoalScopeKind::RefinementSubtree => {
                resolve_refinement_subtree(world, eid)?.active_element_ids
            }
        };
        let overrides = target
            .overrides
            .as_object()
            .map(|object| {
                object
                    .iter()
                    .map(|(key, value)| (ClaimPath(key.clone()), value.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let recipe_id = target.recipe_id.map(RecipeId);
        let current_state = world
            .get::<crate::plugins::refinement::RefinementStateComponent>(entity)
            .map(|state| state.state)
            .unwrap_or_default();
        if current_state < target_state {
            let plan = build_refinement_promotion_plan(
                world,
                eid.0,
                target_state.as_str().to_string(),
                recipe_id.as_ref().map(|id| id.0.clone()),
                target.overrides.clone(),
            )?;
            if plan.corpus_gap_required {
                ensure_setting_out_thickness_corpus_gap(world, eid.0)?;
            }
            target_plans.push(plan);
        }
        targets.push(RefinementGoalTarget {
            scope: target.scope,
            element_class: assigned_class,
            target_state,
            recipe_id,
            overrides,
            captured_element_ids,
        });
    }

    let goal_id = {
        let mut registry = world
            .get_resource_mut::<RefinementGoalRegistry>()
            .ok_or_else(|| "RefinementGoalRegistry is not initialised".to_string())?;
        registry.allocate_id()
    };
    let inference_confidence =
        if request.inference_confidence == 0.0 && request.inference_evidence.is_empty() {
            1.0
        } else {
            request.inference_confidence.clamp(0.0, 1.0)
        };
    let goal = RefinementGoal {
        goal_id,
        requested_outcomes: request.requested_outcomes,
        proposed_targets: targets,
        inference_evidence: request.inference_evidence,
        inference_confidence,
        inference_alternatives: request.inference_alternatives,
        assumption_refs: request.assumption_refs,
        base_model_revision,
        capability_snapshot_fingerprint,
        status: RefinementGoalStatus::Candidate,
    };
    world
        .resource_mut::<RefinementGoalRegistry>()
        .insert(goal.clone())?;
    Ok(refinement_goal_info(world, &goal, Some(target_plans)))
}

#[cfg(feature = "model-api")]
fn refinement_goal_info(
    world: &World,
    goal: &crate::plugins::refinement::RefinementGoal,
    captured_plans: Option<Vec<RefinementPromotionPlanInfo>>,
) -> RefinementGoalInfo {
    use crate::plugins::refinement::{refinement_goal_coverage, RefinementStateComponent};

    let target_plans = captured_plans.unwrap_or_else(|| {
        goal.proposed_targets
            .iter()
            .filter_map(|target| {
                let entity = find_entity_by_element_id_readonly(
                    world,
                    ElementId(target.scope.root_element_id),
                )?;
                let current = world
                    .get::<RefinementStateComponent>(entity)
                    .map(|state| state.state)
                    .unwrap_or_default();
                (current < target.target_state)
                    .then(|| {
                        let overrides = serde_json::Value::Object(
                            target
                                .overrides
                                .iter()
                                .map(|(path, value)| (path.0.clone(), value.clone()))
                                .collect(),
                        );
                        build_refinement_promotion_plan(
                            world,
                            target.scope.root_element_id,
                            target.target_state.as_str().to_string(),
                            target.recipe_id.as_ref().map(|id| id.0.clone()),
                            overrides,
                        )
                        .ok()
                    })
                    .flatten()
            })
            .collect()
    });
    let outcomes = goal.requested_outcomes.join(", ");
    let target_count = goal.proposed_targets.len();
    let highest_target = goal
        .proposed_targets
        .iter()
        .map(|target| target.target_state)
        .max()
        .unwrap_or_default();
    let promise = match highest_target {
        crate::plugins::refinement::RefinementState::Conceptual => {
            "massing intent: footprint, envelope, placement, and rough form"
        }
        crate::plugins::refinement::RefinementState::Schematic => {
            "coordinated design intent: selected systems, principal structure, and datums"
        }
        crate::plugins::refinement::RefinementState::Constructible => {
            "explicit buildable parts and quantity-bearing materials"
        }
        crate::plugins::refinement::RefinementState::Detailed => {
            "resolved interfaces, junctions, fixings, and local tolerances"
        }
        crate::plugins::refinement::RefinementState::FabricationReady => {
            "fabrication-ready cut data, piece marks, grades, and production outputs"
        }
    };
    let why = goal
        .inference_evidence
        .first()
        .map(|evidence| evidence.detail.as_str())
        .unwrap_or("the explicit target supplied with the goal");
    let readback = format!(
        "I understood {outcomes} for {target_count} selected scope(s) as {promise}, because {why}; confidence {:.0}%—review the scoped plan before applying.",
        goal.inference_confidence.clamp(0.0, 1.0) * 100.0
    );
    RefinementGoalInfo {
        goal: goal.clone(),
        coverage: refinement_goal_coverage(world, goal),
        target_plans,
        readback,
    }
}

#[cfg(feature = "model-api")]
fn handle_list_refinement_goals(world: &World) -> Vec<RefinementGoalInfo> {
    world
        .get_resource::<crate::plugins::refinement::RefinementGoalRegistry>()
        .map(|registry| {
            registry
                .iter()
                .map(|goal| refinement_goal_info(world, goal, None))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(feature = "model-api")]
fn validate_refinement_goal_fence(
    world: &World,
    goal: &crate::plugins::refinement::RefinementGoal,
) -> ApiResult<()> {
    let revision = current_model_revision(world);
    if revision != goal.base_model_revision {
        return Err(format!(
            "Refinement goal '{}' is stale: model revision changed from {} to {}; preview it again",
            goal.goal_id.0, goal.base_model_revision, revision
        ));
    }
    let fingerprint = refinement_capability_snapshot_fingerprint(world);
    if fingerprint != goal.capability_snapshot_fingerprint {
        return Err(format!(
            "Refinement goal '{}' is stale: capability snapshot changed; preview it again",
            goal.goal_id.0
        ));
    }
    for target in &goal.proposed_targets {
        let current_ids = match target.scope.kind {
            crate::plugins::refinement::RefinementGoalScopeKind::Entity => {
                vec![target.scope.root_element_id]
            }
            crate::plugins::refinement::RefinementGoalScopeKind::RefinementSubtree => {
                crate::plugins::refinement::resolve_refinement_subtree(
                    world,
                    ElementId(target.scope.root_element_id),
                )?
                .active_element_ids
            }
        };
        if current_ids != target.captured_element_ids {
            return Err(format!(
                "Refinement goal '{}' is stale: captured scope for {} changed from {:?} to {:?}",
                goal.goal_id.0,
                target.scope.root_element_id,
                target.captured_element_ids,
                current_ids
            ));
        }
    }
    Ok(())
}

#[cfg(feature = "model-api")]
pub(crate) fn handle_apply_refinement_goal(
    world: &mut World,
    goal_id: &str,
) -> ApiResult<ApplyRefinementGoalResult> {
    use crate::plugins::refinement::{
        refinement_goal_coverage, RefinementGoalRegistry, RefinementGoalStatus,
        RefinementStateComponent,
    };

    let goal = world
        .get_resource::<RefinementGoalRegistry>()
        .and_then(|registry| registry.get(goal_id))
        .cloned()
        .ok_or_else(|| format!("Unknown refinement goal '{goal_id}'"))?;
    if !matches!(
        goal.status,
        RefinementGoalStatus::Candidate | RefinementGoalStatus::Accepted
    ) {
        return Err(format!(
            "Refinement goal '{goal_id}' cannot be applied from status {}",
            goal.status.as_str()
        ));
    }
    validate_refinement_goal_fence(world, &goal)?;
    if goal.status == RefinementGoalStatus::Candidate {
        world
            .resource_mut::<RefinementGoalRegistry>()
            .get_mut(goal_id)
            .expect("goal exists")
            .status = RefinementGoalStatus::Accepted;
    }

    let mut applied_targets = Vec::new();
    let mut blocked_targets = Vec::new();
    for target in &goal.proposed_targets {
        let element_id = target.scope.root_element_id;
        let current = find_entity_by_element_id_readonly(world, ElementId(element_id))
            .and_then(|entity| world.get::<RefinementStateComponent>(entity))
            .map(|state| state.state)
            .unwrap_or_default();
        if current >= target.target_state {
            applied_targets.push(element_id);
            continue;
        }
        let overrides = serde_json::Value::Object(
            target
                .overrides
                .iter()
                .map(|(path, value)| (path.0.clone(), value.clone()))
                .collect(),
        );
        match promote_refinement_structured(
            world,
            element_id,
            target.target_state.as_str().to_string(),
            target.recipe_id.as_ref().map(|id| id.0.clone()),
            overrides,
        ) {
            Ok(result) if result.promotion_blocked.is_none() => applied_targets.push(element_id),
            Ok(result) => blocked_targets.push(RefinementGoalApplyBlock {
                element_id,
                reason: result
                    .promotion_blocked
                    .map(|blocked| blocked.message)
                    .unwrap_or_else(|| "promotion did not reach target".into()),
            }),
            Err(error) => blocked_targets.push(RefinementGoalApplyBlock {
                element_id,
                reason: error.to_string(),
            }),
        }
    }
    let status = if blocked_targets.is_empty() {
        RefinementGoalStatus::Applied
    } else if applied_targets.is_empty() {
        RefinementGoalStatus::Blocked
    } else {
        RefinementGoalStatus::PartiallyApplied
    };
    world
        .resource_mut::<RefinementGoalRegistry>()
        .get_mut(goal_id)
        .expect("goal exists")
        .status = status;
    let updated = world
        .resource::<RefinementGoalRegistry>()
        .get(goal_id)
        .cloned()
        .expect("goal exists");
    Ok(ApplyRefinementGoalResult {
        goal_id: goal_id.to_string(),
        status: status.as_str().to_string(),
        applied_targets,
        blocked_targets,
        coverage: refinement_goal_coverage(world, &updated),
    })
}

#[cfg(feature = "model-api")]
fn obligation_to_info(obligation: &crate::plugins::refinement::Obligation) -> ObligationInfo {
    ObligationInfo {
        id: obligation.id.0.clone(),
        role: obligation.role.0.clone(),
        required_by_state: obligation.required_by_state.as_str().to_string(),
        status: match &obligation.status {
            crate::plugins::refinement::ObligationStatus::Unresolved => "Unresolved".to_string(),
            crate::plugins::refinement::ObligationStatus::SatisfiedBy(id) => {
                format!("SatisfiedBy:{id}")
            }
            crate::plugins::refinement::ObligationStatus::Deferred(reason) => {
                format!("Deferred:{reason}")
            }
            crate::plugins::refinement::ObligationStatus::Waived(rationale) => {
                format!("Waived:{rationale}")
            }
        },
    }
}

#[cfg(feature = "model-api")]
fn refinement_finding_to_info(
    finding: crate::plugins::refinement::ValidationFinding,
) -> ValidationFindingInfo {
    ValidationFindingInfo {
        finding_id: finding.finding_id,
        entity_element_id: finding.entity_element_id,
        validator: finding.validator,
        severity: finding.severity.as_str().to_string(),
        message: finding.message,
        rationale: finding.rationale,
        obligation_id: finding.obligation_id.map(|id| id.0),
        passage_ref: None,
    }
}

#[cfg(feature = "model-api")]
fn promotion_plan_validators(
    world: &World,
    entity: Entity,
    target_state: crate::plugins::refinement::RefinementState,
) -> Vec<PromotionPlanValidatorInfo> {
    use crate::capability_registry::{CapabilityRegistry, ElementClassAssignment};

    let Some(registry) = world.get_resource::<CapabilityRegistry>() else {
        return Vec::new();
    };
    let entity_class = world
        .get::<ElementClassAssignment>(entity)
        .map(|assignment| assignment.element_class.clone());
    registry
        .constraint_descriptors()
        .iter()
        .filter(|descriptor| {
            if !descriptor.applicability.element_classes.is_empty() {
                let matches_class = entity_class
                    .as_ref()
                    .map(|class| descriptor.applicability.element_classes.contains(class))
                    .unwrap_or(false);
                if !matches_class {
                    return false;
                }
            }
            descriptor
                .applicability
                .required_state
                .is_none_or(|required| target_state >= required)
        })
        .map(|descriptor| PromotionPlanValidatorInfo {
            id: descriptor.id.0.clone(),
            label: descriptor.label.clone(),
            role: descriptor.role.as_str().to_string(),
            default_severity: descriptor.default_severity.as_str().to_string(),
            required_state: descriptor
                .applicability
                .required_state
                .map(|state| state.as_str().to_string()),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// PP75: Catalog provider handlers
// ---------------------------------------------------------------------------

/// Return a summary of every registered catalog provider.
#[cfg(feature = "model-api")]
pub fn handle_list_catalog_providers(world: &World) -> Vec<CatalogProviderInfo> {
    use crate::capability_registry::CapabilityRegistry;

    let Some(registry) = world.get_resource::<CapabilityRegistry>() else {
        return Vec::new();
    };
    registry
        .catalog_provider_descriptors()
        .iter()
        .map(|d| CatalogProviderInfo {
            id: d.id.0.clone(),
            label: d.label.clone(),
            description: d.description.clone(),
            category: d.category.as_str().to_string(),
            region: d.region.clone(),
            license: d.license.as_str().to_string(),
            source_version: d.source_version.clone(),
            query_contract: crate::plugins::knowledge_cloud::catalog_query_contract(world, &d.id.0),
        })
        .collect()
}

/// Query a catalog provider by id, passing the raw JSON filter through.
///
/// Dynamically installed providers validate their discoverable exact-field contract.
/// Legacy providers retain their separately advertised provider-defined behavior.
#[cfg(feature = "model-api")]
pub fn handle_catalog_query(
    world: &World,
    provider_id: String,
    filter: serde_json::Value,
) -> ApiResult<Vec<CatalogRowInfo>> {
    use crate::capability_registry::{CapabilityRegistry, CatalogProviderId};

    let registry = world
        .get_resource::<CapabilityRegistry>()
        .ok_or_else(|| "CapabilityRegistry not found".to_string())?;

    let pid = CatalogProviderId(provider_id.clone());
    let descriptor = registry
        .catalog_provider_descriptor(&pid)
        .ok_or_else(|| format!("Unknown catalog provider '{provider_id}'"))?;

    crate::plugins::knowledge_cloud::validate_catalog_filter(world, &provider_id, &filter)?;
    let rows = (descriptor.query_fn)(&filter);

    let result: Vec<CatalogRowInfo> = rows
        .into_iter()
        .map(|row| CatalogRowInfo {
            row_id: row.row_id.0,
            category: row.category.as_str().to_string(),
            data: row.data,
            license: row.provenance.license.as_str().to_string(),
            source_version: row.provenance.source_version,
        })
        .collect();
    crate::plugins::knowledge_cloud::evaluation::catalog_query(
        world,
        &provider_id,
        &filter,
        &serde_json::to_value(&result).map_err(|e| e.to_string())?,
    );
    Ok(result)
}

// ---------------------------------------------------------------------------
// PP76: Generation prior handlers
// ---------------------------------------------------------------------------

/// Return a summary of every registered generation prior, optionally filtered
/// by scope.
///
/// `scope_filter` may carry keys `element_class` (string) and/or `claim_path`
/// (string). If absent or empty, all priors are returned.
/// [`handle_list_generation_priors_unstamped`] with every entry's corpus release filled in.
#[cfg(feature = "model-api")]
pub fn handle_list_generation_priors(
    world: &World,
    scope_filter: Option<serde_json::Value>,
) -> Vec<GenerationPriorInfo> {
    let mut priors = handle_list_generation_priors_unstamped(world, scope_filter);
    crate::plugins::knowledge_cloud::stamp_corpus_releases(world, &mut priors);
    priors
}

#[cfg(feature = "model-api")]
fn handle_list_generation_priors_unstamped(
    world: &World,
    scope_filter: Option<serde_json::Value>,
) -> Vec<GenerationPriorInfo> {
    use crate::capability_registry::{CapabilityRegistry, ElementClassId};

    let Some(registry) = world.get_resource::<CapabilityRegistry>() else {
        return Vec::new();
    };

    // Derive optional element-class filter from the scope_filter object.
    let element_class_filter: Option<ElementClassId> = scope_filter
        .as_ref()
        .and_then(|v| v.get("element_class"))
        .and_then(|v| v.as_str())
        .map(|s| ElementClassId(s.to_owned()));

    registry
        .generation_prior_descriptors(element_class_filter.as_ref())
        .into_iter()
        .map(|d| GenerationPriorInfo {
            corpus_release: None,
            id: d.id.0.clone(),
            label: d.label.clone(),
            description: d.description.clone(),
            scope: serde_json::to_value(&d.scope).unwrap_or_default(),
            license: d.source_provenance.license.as_str().to_string(),
            source_version: d.source_provenance.source_version.clone(),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// PP78: Corpus operations handlers
// ---------------------------------------------------------------------------

/// Return summaries of all unresolved corpus gaps.
#[cfg(feature = "model-api")]
pub fn handle_list_corpus_gaps(world: &World) -> Vec<CorpusGapInfo> {
    use crate::plugins::corpus_gap::CorpusGapQueue;

    let Some(queue) = world.get_resource::<CorpusGapQueue>() else {
        return Vec::new();
    };
    queue.list().iter().map(corpus_gap_to_info).collect()
}

/// Push a new corpus gap and return the created entry.
#[cfg(feature = "model-api")]
pub fn handle_request_corpus_expansion(
    world: &mut World,
    element_class: Option<String>,
    jurisdiction: Option<String>,
    kind: String,
    rationale: String,
) -> ApiResult<CorpusGapInfo> {
    use crate::curation::AssetKindId;
    use crate::plugins::corpus_gap::{CorpusGap, CorpusGapId, CorpusGapQueue};
    use crate::time::{SystemTime, UNIX_EPOCH};

    // A native modeling path does not establish reference, product, procedural
    // or validation coverage. An explicit scoped request must reach the curator
    // even when its subject is a native term rather than a semantic class.
    let reported_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let gap = CorpusGap {
        id: CorpusGapId(String::new()), // overwritten by queue.push
        element_class: element_class.clone(),
        kind: Some(AssetKindId::new(kind.clone())),
        jurisdiction: jurisdiction.clone(),
        missing_artifact_kind: kind.clone(),
        context: serde_json::json!({ "rationale": rationale }),
        reported_by: "agent".into(),
        reported_at,
    };

    if !world.contains_resource::<CorpusGapQueue>() {
        world.insert_resource(CorpusGapQueue::default());
    }
    let id = world.resource_mut::<CorpusGapQueue>().push(gap);

    // Re-borrow to read back the just-inserted gap, then flush to disk.
    let (info, snapshot) = {
        let queue = world.resource::<CorpusGapQueue>();
        let gap = queue.list().iter().find(|g| g.id == id).unwrap();
        let info = corpus_gap_to_info(gap);
        let snapshot = queue.snapshot();
        (info, snapshot)
    };
    let instance_id = world_instance_id(world);
    crate::plugins::knowledge_persistence::persist_session_corpus_gaps(&instance_id, &snapshot);
    Ok(info)
}

/// Look up a passage in the `CorpusPassageRegistry`.
/// Search existing bundled/project grounding without uploading its contents.
/// Work is linear in reference text only when explicitly queried, never per frame.
#[cfg(feature = "model-api")]
pub(crate) fn handle_search_local_corpus_passages(world: &World, query: &str) -> serde_json::Value {
    use crate::plugins::agent_skill_cloud::{lexical_relevance, query_terms};
    let query = query.trim().to_lowercase();
    let raw_terms: Vec<_> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    if raw_terms.is_empty() {
        return serde_json::json!({"passages":[],"guidance_cards":[],"truncated":false});
    }
    let guidance_cards = search_guidance_cards(world, &raw_terms);
    let terms = query_terms(&query);
    // Released passages are found by their corpus asset id as well as their
    // runtime id, and pinned to the installed revision.
    let releases: std::collections::BTreeMap<_, _> =
        crate::plugins::knowledge_cloud::corpus_releases_of(world, "corpus_passage.v1")
            .into_iter()
            .collect();
    let mut hits = Vec::new();
    if let Some(registry) =
        world.get_resource::<crate::plugins::corpus_gap::CorpusPassageRegistry>()
    {
        for (id, entry) in registry.iter() {
            let persisted = entry.persisted.as_ref();
            let pack = persisted
                .and_then(|p| p.meta.as_ref())
                .and_then(|meta| meta.pack_membership.as_ref())
                .map(|p| p.pack_id.0.as_str())
                .unwrap_or_default();
            let release = releases
                .get(id)
                .filter(|_| entry.scope == crate::curation::Scope::Shipped);
            let searchable = format!(
                "{id} {} {pack} {} {} {} {}",
                release.map_or("", |r| r.revision.asset_id.as_str()),
                entry.text,
                entry.provenance.source,
                persisted
                    .and_then(|p| p.source_version.as_deref())
                    .unwrap_or_default(),
                persisted
                    .and_then(|p| p.jurisdiction.as_deref())
                    .unwrap_or_default(),
            )
            .to_lowercase();
            // A reference passage is short: one of two terms is a useful partial
            // hit (reported in matched_terms), not a coverage miss.
            let Some(rank) = lexical_relevance(&query, &terms, &searchable, 1) else {
                continue;
            };
            let mut hit = serde_json::json!({"passage_ref":id,"citation":entry.provenance.source,
                "scope":crate::plugins::knowledge_assets::scope_as_str(entry.scope),
                "trust":format!("{:?}",entry.trust).to_ascii_lowercase(),"delivery":"local_registry",
                "matched_terms":rank.1,"query_terms":terms.len(),
                "executable":false,"next_tool":"lookup_source_passage","arguments":{"passage_ref":id}});
            if let Some(release) = release {
                hit["delivery"] = release.served_from.clone().into();
                hit["corpus_release"] = serde_json::to_value(release).unwrap_or_default();
                hit["arguments"] = serde_json::json!({"passage_ref":release.revision.asset_id,
                    "content_hash":release.revision.content_hash});
            }
            hits.push((rank, hit));
        }
    }
    hits.sort_by(|(a, x), (b, y)| {
        b.cmp(a)
            .then_with(|| x["passage_ref"].as_str().cmp(&y["passage_ref"].as_str()))
    });
    let truncated = hits.len() > 32;
    let hits: Vec<_> = hits.into_iter().take(32).map(|(_, hit)| hit).collect();
    serde_json::json!({"passages":hits,"guidance_cards":guidance_cards,"truncated":truncated})
}

/// Compiled meta-guidance (how to use Talos's own tools) matching every
/// meaningful query term. These are served by `get_guidance_card`; they are
/// operating procedure, not reference passages, so they are reported beside
/// the passages and never count as missing reference coverage.
#[cfg(feature = "model-api")]
fn search_guidance_cards(world: &World, terms: &[&str]) -> Vec<serde_json::Value> {
    const FILLER: [&str; 12] = [
        "the", "how", "and", "for", "with", "use", "can", "into", "does", "what", "when", "using",
    ];
    let meaningful: Vec<&str> = terms
        .iter()
        .copied()
        .filter(|term| term.len() >= 3 && !FILLER.contains(term))
        .collect();
    if meaningful.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<_> = guidance_cards(world)
        .into_iter()
        .filter(|card| {
            let searchable = format!(
                "{} {} {} {}",
                card.id,
                card.title,
                card.task_tags.join(" "),
                card.summary
            )
            .to_lowercase();
            let words: std::collections::BTreeSet<_> = searchable
                .split(|c: char| !c.is_alphanumeric())
                .filter(|t| !t.is_empty())
                .collect();
            meaningful.iter().all(|term| words.contains(term))
        })
        .map(|card| {
            serde_json::json!({
                "card_id": card.id, "title": card.title, "summary": card.summary,
                "executable": false, "next_tool": "get_guidance_card",
                "arguments": {"card_id": card.id},
            })
        })
        .collect();
    hits.sort_by(|a, b| a["card_id"].as_str().cmp(&b["card_id"].as_str()));
    hits.truncate(5);
    hits
}

#[cfg(feature = "model-api")]
pub fn handle_lookup_source_passage(
    world: &World,
    passage_ref: String,
) -> ApiResult<PassageLookupInfo> {
    use crate::capability_registry::PassageRef;
    use crate::plugins::corpus_gap::CorpusPassageRegistry;

    let registry = world
        .get_resource::<CorpusPassageRegistry>()
        .ok_or_else(|| "CorpusPassageRegistry not found in world".to_string())?;

    let pref = PassageRef(passage_ref.clone());
    let entry = registry
        .get(&pref)
        .ok_or_else(|| format!("passage '{passage_ref}' not found in CorpusPassageRegistry"))?;

    let legacy_snapshot = crate::plugins::knowledge_cloud::legacy_get(
        world,
        crate::plugins::knowledge_cloud::LegacyRequest {
            kind: "corpus_passage.v1".into(),
            id: passage_ref.clone(),
        },
    )
    .ok();
    let trust = if legacy_snapshot.is_some() {
        "legacy_unreviewed".into()
    } else {
        format!("{:?}", entry.trust).to_ascii_lowercase()
    };
    Ok(PassageLookupInfo {
        legacy_snapshot,
        scope: crate::plugins::knowledge_assets::scope_as_str(entry.scope).into(),
        trust,
        passage_ref,
        text: entry.text.clone(),
        source: entry.provenance.source.clone(),
        source_version: entry.provenance.source_version.clone(),
        jurisdiction: entry.provenance.jurisdiction.clone(),
        license: entry
            .persisted
            .as_ref()
            .and_then(|p| p.license.clone())
            .unwrap_or_else(|| entry.provenance.license.as_str().to_string()),
        recorded_metadata: entry
            .persisted
            .as_ref()
            .and_then(|p| p.meta.as_ref())
            .map(serde_json::to_value)
            .transpose()
            .map_err(|e| e.to_string())?,
    })
}

/// Resolve the legacy drafting entry point without directing agents to source code.
/// Governed dynamic validator publication is not yet supported; reference coverage
/// alone cannot make a rule executable.
#[cfg(feature = "model-api")]
pub fn handle_draft_rule_pack(
    world: &World,
    chunk_id: String,
    element_class: String,
) -> ApiResult<DraftRulePackInfo> {
    use crate::capability_registry::PassageRef;
    use crate::plugins::corpus_gap::CorpusPassageRegistry;

    let registry = world
        .get_resource::<CorpusPassageRegistry>()
        .ok_or_else(|| "CorpusPassageRegistry not found in world".to_string())?;
    registry
        .get(&PassageRef(chunk_id.clone()))
        .ok_or_else(|| format!("chunk_id '{chunk_id}' not found in CorpusPassageRegistry"))?;

    Ok(DraftRulePackInfo {
        status: "CorpusGap".into(),
        executable: false,
        backlink: chunk_id.clone(),
        suggested_next_tool: "request_corpus_expansion".into(),
        suggested_arguments: serde_json::json!({
            "element_class": element_class,
            "kind": "rule_pack",
            "rationale": format!("Governed dynamic validator authoring and delivery are unavailable for source passage {chunk_id}. Reference coverage is not executable validation.")
        }),
        notes: vec![
            "No validator was created, registered, reviewed or released.".into(),
            "Report the missing dynamic capability through MCP and preserve the unresolved validation intent. The curator owns shared knowledge repair; application source access is not an authoring path.".into(),
        ],
    })
}

/// Check all registered constraint backlinks against the `CorpusPassageRegistry`.
#[cfg(feature = "model-api")]
pub fn handle_check_rule_pack_backlinks(world: &World) -> BacklinkCheckReportInfo {
    use crate::plugins::corpus_gap::resolve_all_rule_pack_backlinks;

    let report = resolve_all_rule_pack_backlinks(world);
    BacklinkCheckReportInfo {
        total: report.total,
        resolved: report.resolved,
        broken: report
            .broken
            .into_iter()
            .map(|b| BrokenBacklinkInfo {
                constraint_id: b.constraint_id,
                passage_ref: b.passage_ref,
            })
            .collect(),
    }
}

#[cfg(feature = "model-api")]
pub fn handle_list_recipe_drafts(
    world: &World,
    target_class: Option<String>,
    status: Option<String>,
) -> ApiResult<Vec<RecipeDraftInfo>> {
    use crate::plugins::recipe_drafts::{RecipeDraftRegistry, RecipeDraftStatus};

    let parsed_status = status
        .as_deref()
        .map(|value| {
            RecipeDraftStatus::from_str(value)
                .ok_or_else(|| format!("unknown recipe draft status '{value}'"))
        })
        .transpose()?;

    let Some(registry) = world.get_resource::<RecipeDraftRegistry>() else {
        return Ok(Vec::new());
    };

    Ok(registry
        .list(target_class.as_deref(), parsed_status)
        .iter()
        .map(recipe_draft_to_info)
        .collect())
}

#[cfg(feature = "model-api")]
pub fn handle_get_recipe_draft(
    world: &World,
    recipe_draft_id: String,
) -> ApiResult<RecipeDraftInfo> {
    use crate::plugins::recipe_drafts::RecipeDraftRegistry;

    let registry = world
        .get_resource::<RecipeDraftRegistry>()
        .ok_or_else(|| "RecipeDraftRegistry not found in world".to_string())?;
    let draft = registry
        .get(&recipe_draft_id)
        .ok_or_else(|| format!("recipe draft not found: '{recipe_draft_id}'"))?;
    Ok(recipe_draft_to_info(draft))
}

#[cfg(feature = "model-api")]
pub fn handle_save_recipe_draft(
    world: &mut World,
    request: SaveRecipeDraftRequest,
) -> ApiResult<RecipeDraftInfo> {
    use crate::plugins::corpus_gap::{CorpusGapQueue, CorpusPassageRegistry};
    use crate::plugins::knowledge_assets::KnowledgeResidency;
    use crate::plugins::recipe_drafts::{
        recipe_draft_meta_for, RecipeDraftArtifact, RecipeDraftParameter, RecipeDraftRegistry,
        RecipeDraftStatus,
    };

    if let Some(ref gap_id) = request.gap_id {
        let Some(queue) = world.get_resource::<CorpusGapQueue>() else {
            return Err("CorpusGapQueue not found in world".to_string());
        };
        let found = queue.list().iter().any(|gap| gap.id.0 == *gap_id);
        if !found {
            return Err(format!("unknown corpus gap id '{gap_id}'"));
        }
    }

    if !request.source_passage_refs.is_empty() {
        let registry = world
            .get_resource::<CorpusPassageRegistry>()
            .ok_or_else(|| "CorpusPassageRegistry not found in world".to_string())?;
        for passage_ref in &request.source_passage_refs {
            let found = registry
                .iter()
                .any(|(registered_ref, _)| registered_ref == passage_ref.as_str());
            if !found {
                return Err(format!(
                    "unknown source passage ref '{passage_ref}'; source_passage_refs must use \
                     refs returned by acquire_corpus_passage, not raw URLs"
                ));
            }
        }
    }

    let status = match request.status.as_deref() {
        Some(value) => RecipeDraftStatus::from_str(value)
            .ok_or_else(|| format!("unknown recipe draft status '{value}'"))?,
        None => request
            .recipe_draft_id
            .as_deref()
            .and_then(|id| {
                world
                    .get_resource::<RecipeDraftRegistry>()
                    .and_then(|registry| registry.get(id))
                    .map(|draft| draft.status)
            })
            .unwrap_or(RecipeDraftStatus::Drafted),
    };
    let scope = crate::plugins::knowledge_assets::parse_draft_scope(request.scope.as_deref())?;

    world.init_resource::<RecipeDraftRegistry>();
    let saved = world
        .resource_mut::<RecipeDraftRegistry>()
        .save(RecipeDraftArtifact {
            id: request.recipe_draft_id.unwrap_or_default(),
            meta: crate::plugins::knowledge_assets::default_recipe_draft_meta(),
            residency: if scope == crate::curation::Scope::Session {
                KnowledgeResidency::SessionCache
            } else {
                KnowledgeResidency::ProjectFile
            },
            label: request.label,
            description: request.description,
            target_class: request.target_class,
            supported_refinement_levels: request.supported_refinement_levels,
            parameters: request
                .parameters
                .into_iter()
                .map(|parameter| RecipeDraftParameter {
                    name: parameter.name,
                    value_schema: parameter.value_schema,
                    default: parameter.default,
                })
                .collect(),
            jurisdiction: request.jurisdiction,
            gap_id: request.gap_id,
            source_passage_refs: request.source_passage_refs,
            evidence_slots: request.evidence_slots,
            runtime_claims: request.runtime_claims,
            acquisition_context: request.acquisition_context,
            draft_script: request.draft_script,
            notes: request.notes,
            status,
            created_at: 0,
            updated_at: 0,
        });
    if saved.meta.scope != scope {
        let mut saved = saved;
        saved.meta = recipe_draft_meta_for(&saved, scope);
        let saved = world.resource_mut::<RecipeDraftRegistry>().save(saved);
        let instance_id = world_instance_id(world);
        crate::plugins::knowledge_persistence::persist_session_recipe_draft(&instance_id, &saved);
        return Ok(recipe_draft_to_info(&saved));
    }

    let instance_id = world_instance_id(world);
    crate::plugins::knowledge_persistence::persist_session_recipe_draft(&instance_id, &saved);
    Ok(recipe_draft_to_info(&saved))
}

#[cfg(feature = "model-api")]
pub fn handle_set_recipe_draft_status(
    world: &mut World,
    recipe_draft_id: String,
    status: String,
) -> ApiResult<RecipeDraftInfo> {
    use crate::plugins::recipe_drafts::{RecipeDraftRegistry, RecipeDraftStatus};

    let status = RecipeDraftStatus::from_str(&status)
        .ok_or_else(|| format!("unknown recipe draft status '{status}'"))?;
    let updated = {
        let mut registry = world
            .get_resource_mut::<RecipeDraftRegistry>()
            .ok_or_else(|| "RecipeDraftRegistry not found in world".to_string())?;
        registry.set_status(&recipe_draft_id, status)?
    };
    let instance_id = world_instance_id(world);
    crate::plugins::knowledge_persistence::persist_session_recipe_draft(&instance_id, &updated);
    Ok(recipe_draft_to_info(&updated))
}

#[cfg(feature = "model-api")]
pub fn handle_list_assembly_pattern_drafts(
    world: &World,
    target_type: Option<String>,
    status: Option<String>,
) -> ApiResult<Vec<AssemblyPatternDraftInfo>> {
    use crate::plugins::assembly_pattern_drafts::{
        AssemblyPatternDraftRegistry, AssemblyPatternDraftStatus,
    };

    let parsed_status = status
        .as_deref()
        .map(|value| {
            AssemblyPatternDraftStatus::from_str(value)
                .ok_or_else(|| format!("unknown assembly pattern draft status '{value}'"))
        })
        .transpose()?;

    let Some(registry) = world.get_resource::<AssemblyPatternDraftRegistry>() else {
        return Ok(Vec::new());
    };

    Ok(registry
        .list(target_type.as_deref(), parsed_status)
        .iter()
        .map(assembly_pattern_draft_to_info)
        .collect())
}

#[cfg(feature = "model-api")]
pub fn handle_get_assembly_pattern_draft(
    world: &World,
    assembly_pattern_draft_id: String,
) -> ApiResult<AssemblyPatternDraftInfo> {
    use crate::plugins::assembly_pattern_drafts::AssemblyPatternDraftRegistry;

    let registry = world
        .get_resource::<AssemblyPatternDraftRegistry>()
        .ok_or_else(|| "AssemblyPatternDraftRegistry not found in world".to_string())?;
    let draft = registry.get(&assembly_pattern_draft_id).ok_or_else(|| {
        format!("assembly pattern draft not found: '{assembly_pattern_draft_id}'")
    })?;
    Ok(assembly_pattern_draft_to_info(draft))
}

#[cfg(feature = "model-api")]
pub fn handle_save_assembly_pattern_draft(
    world: &mut World,
    request: SaveAssemblyPatternDraftRequest,
) -> ApiResult<AssemblyPatternDraftInfo> {
    use crate::capability_registry::{AssemblyPatternLayerDescriptor, AssemblyPatternRelationRule};
    use crate::plugins::assembly_pattern_drafts::{
        assembly_pattern_draft_meta_for, AssemblyPatternDraftArtifact,
        AssemblyPatternDraftRegistry, AssemblyPatternDraftStatus,
    };
    use crate::plugins::corpus_gap::{CorpusGapQueue, CorpusPassageRegistry};
    use crate::plugins::knowledge_assets::KnowledgeResidency;

    if let Some(ref gap_id) = request.gap_id {
        let Some(queue) = world.get_resource::<CorpusGapQueue>() else {
            return Err("CorpusGapQueue not found in world".to_string());
        };
        let found = queue.list().iter().any(|gap| gap.id.0 == *gap_id);
        if !found {
            return Err(format!("unknown corpus gap id '{gap_id}'"));
        }
    }

    if !request.source_passage_refs.is_empty() {
        let registry = world
            .get_resource::<CorpusPassageRegistry>()
            .ok_or_else(|| "CorpusPassageRegistry not found in world".to_string())?;
        for passage_ref in &request.source_passage_refs {
            let found = registry
                .iter()
                .any(|(registered_ref, _)| registered_ref == passage_ref.as_str());
            if !found {
                return Err(format!(
                    "unknown source passage ref '{passage_ref}'; source_passage_refs must use \
                     refs returned by acquire_corpus_passage, not raw URLs"
                ));
            }
        }
    }

    if request.target_types.is_empty() {
        return Err("assembly pattern drafts require at least one target_type".to_string());
    }

    let status = match request.status.as_deref() {
        Some(value) => AssemblyPatternDraftStatus::from_str(value)
            .ok_or_else(|| format!("unknown assembly pattern draft status '{value}'"))?,
        None => request
            .assembly_pattern_draft_id
            .as_deref()
            .and_then(|id| {
                world
                    .get_resource::<AssemblyPatternDraftRegistry>()
                    .and_then(|registry| registry.get(id))
                    .map(|draft| draft.status)
            })
            .unwrap_or(AssemblyPatternDraftStatus::Drafted),
    };
    let scope = crate::plugins::knowledge_assets::parse_draft_scope(request.scope.as_deref())?;

    world.init_resource::<AssemblyPatternDraftRegistry>();
    let saved =
        world
            .resource_mut::<AssemblyPatternDraftRegistry>()
            .save(AssemblyPatternDraftArtifact {
                id: request.assembly_pattern_draft_id.unwrap_or_default(),
                meta: crate::plugins::knowledge_assets::default_assembly_pattern_draft_meta(),
                residency: if scope == crate::curation::Scope::Session {
                    KnowledgeResidency::SessionCache
                } else {
                    KnowledgeResidency::ProjectFile
                },
                label: request.label,
                description: request.description,
                target_types: request.target_types,
                axis: request.axis,
                layers: request
                    .layers
                    .into_iter()
                    .map(|layer| AssemblyPatternLayerDescriptor {
                        layer_id: layer.layer_id,
                        label: layer.label,
                        role: layer.role,
                        material_hint: layer.material_hint,
                        optional: layer.optional,
                    })
                    .collect(),
                relation_rules: request
                    .relation_rules
                    .into_iter()
                    .map(|rule| AssemblyPatternRelationRule {
                        relation_type: rule.relation_type,
                        source_layer_id: rule.source_layer_id,
                        target_layer_id: rule.target_layer_id,
                        required: rule.required,
                        rationale: rule.rationale,
                        // Agent-drafted patterns declare no general
                        // counterpart; a curator links one during promotion.
                        derives_from_proposition: None,
                    })
                    .collect(),
                root_layer_ids: request.root_layer_ids,
                requires_support_path: request.requires_support_path,
                tags: request.tags,
                parameter_schema: request.parameter_schema,
                jurisdiction: request.jurisdiction,
                gap_id: request.gap_id,
                source_passage_refs: request.source_passage_refs,
                evidence_slots: request.evidence_slots,
                runtime_claims: request.runtime_claims,
                acquisition_context: request.acquisition_context,
                notes: request.notes,
                status,
                created_at: 0,
                updated_at: 0,
            });
    if saved.meta.scope != scope {
        let mut saved = saved;
        saved.meta = assembly_pattern_draft_meta_for(&saved, scope);
        let saved = world
            .resource_mut::<AssemblyPatternDraftRegistry>()
            .save(saved);
        let instance_id = world_instance_id(world);
        crate::plugins::knowledge_persistence::persist_session_assembly_pattern_draft(
            &instance_id,
            &saved,
        );
        return Ok(assembly_pattern_draft_to_info(&saved));
    }

    let instance_id = world_instance_id(world);
    crate::plugins::knowledge_persistence::persist_session_assembly_pattern_draft(
        &instance_id,
        &saved,
    );
    Ok(assembly_pattern_draft_to_info(&saved))
}

#[cfg(feature = "model-api")]
pub fn handle_set_assembly_pattern_draft_status(
    world: &mut World,
    assembly_pattern_draft_id: String,
    status: String,
) -> ApiResult<AssemblyPatternDraftInfo> {
    use crate::plugins::assembly_pattern_drafts::{
        AssemblyPatternDraftRegistry, AssemblyPatternDraftStatus,
    };

    let status = AssemblyPatternDraftStatus::from_str(&status)
        .ok_or_else(|| format!("unknown assembly pattern draft status '{status}'"))?;
    let updated = {
        let mut registry = world
            .get_resource_mut::<AssemblyPatternDraftRegistry>()
            .ok_or_else(|| "AssemblyPatternDraftRegistry not found in world".to_string())?;
        registry.set_status(&assembly_pattern_draft_id, status)?
    };
    let instance_id = world_instance_id(world);
    crate::plugins::knowledge_persistence::persist_session_assembly_pattern_draft(
        &instance_id,
        &updated,
    );
    Ok(assembly_pattern_draft_to_info(&updated))
}

#[cfg(feature = "model-api")]
pub fn handle_materialize_learned_asset(
    world: &mut World,
    request: MaterializeLearnedAssetRequest,
) -> ApiResult<MaterializeLearnedAssetResult> {
    use crate::plugins::knowledge_assets::RuntimeCapabilityClaim;
    use crate::plugins::recipe_drafts::RecipeDraftRegistry;

    let draft = world
        .get_resource::<RecipeDraftRegistry>()
        .and_then(|registry| {
            registry.snapshot().into_iter().find(|draft| {
                draft.meta.id.as_str() == request.asset_id || draft.id == request.asset_id
            })
        })
        .ok_or_else(|| format!("learned asset not found: '{}'", request.asset_id))?;

    let mut evidence_backed_claim_ids: Vec<String> = draft
        .runtime_claims
        .iter()
        .filter(|claim| claim.is_evidence_backed())
        .map(|claim| claim.claim_id.clone())
        .collect();
    if !evidence_backed_claim_ids
        .iter()
        .any(|id| id == "geometry_emission")
    {
        return Err(
            "learned asset cannot materialize: missing evidence-backed geometry_emission runtime claim"
                .into(),
        );
    }

    let parametric_value = draft
        .draft_script
        .get("parametric_create")
        .cloned()
        .ok_or_else(|| {
            "learned asset cannot materialize: draft_script.parametric_create is missing"
                .to_string()
        })?;
    let mut parametric_request: crate::plugins::parametric_mcp::CreateParametricRequest =
        serde_json::from_value(parametric_value)
            .map_err(|error| format!("invalid parametric_create payload: {error}"))?;
    for (key, value) in request.overrides {
        parametric_request.overrides.insert(key, value);
    }
    if request.placement.is_some() {
        parametric_request.placement = request.placement;
    }

    let response = crate::plugins::parametric_mcp::world_create(world, parametric_request)?;
    let last_verified = crate::time::SystemTime::now()
        .duration_since(crate::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);

    if let Some(mut registry) = world.get_resource_mut::<RecipeDraftRegistry>() {
        let mut refreshed = draft.clone();
        for claim in &mut refreshed.runtime_claims {
            if claim.claim_id == "geometry_emission" {
                claim.last_verified = Some(last_verified);
                if claim.verification_method.is_none() {
                    claim.verification_method = Some("parametric.create replay".into());
                }
            }
        }
        if !refreshed
            .runtime_claims
            .iter()
            .any(RuntimeCapabilityClaim::is_evidence_backed)
        {
            refreshed.runtime_claims.push(RuntimeCapabilityClaim {
                claim_id: "geometry_emission".into(),
                capability: "materializes_geometry".into(),
                evidence_refs: draft
                    .runtime_claims
                    .iter()
                    .flat_map(|claim| claim.evidence_refs.clone())
                    .collect(),
                last_verified: Some(last_verified),
                verification_method: Some("parametric.create replay".into()),
            });
        }
        let saved = registry.save(refreshed);
        evidence_backed_claim_ids = saved
            .runtime_claims
            .iter()
            .filter(|claim| claim.is_evidence_backed())
            .map(|claim| claim.claim_id.clone())
            .collect();
    }

    Ok(MaterializeLearnedAssetResult {
        asset_id: draft.meta.id.as_str().to_string(),
        execution_path: "parametric.create".into(),
        element_ids: response.element_ids,
        evidence_backed_claim_ids,
        last_verified,
    })
}

#[cfg(feature = "model-api")]
fn corpus_gap_to_info(gap: &crate::plugins::corpus_gap::CorpusGap) -> CorpusGapInfo {
    CorpusGapInfo {
        id: gap.id.0.clone(),
        element_class: gap.element_class.clone(),
        kind: gap.kind.as_ref().map(|kind| kind.as_str().to_string()),
        jurisdiction: gap.jurisdiction.clone(),
        missing_artifact_kind: gap.missing_artifact_kind.clone(),
        context: gap.context.clone(),
        reported_by: gap.reported_by.clone(),
        reported_at: gap.reported_at,
        status: "open".into(),
        gap_record_is_terminal: false,
        required_next_tools: curated_gap_required_next_tools(),
        completion_criteria: curated_gap_completion_criteria(),
    }
}

#[cfg(feature = "model-api")]
fn recipe_draft_to_info(
    draft: &crate::plugins::recipe_drafts::RecipeDraftArtifact,
) -> RecipeDraftInfo {
    RecipeDraftInfo {
        id: draft.id.clone(),
        curation: draft_curation_to_info(
            &draft.meta,
            draft.residency.clone(),
            draft.evidence_slots.len(),
            &draft.runtime_claims,
        ),
        label: draft.label.clone(),
        description: draft.description.clone(),
        target_class: draft.target_class.clone(),
        supported_refinement_levels: draft.supported_refinement_levels.clone(),
        parameters: draft
            .parameters
            .iter()
            .map(|parameter| RecipeParameterInfo {
                name: parameter.name.clone(),
                value_schema: parameter.value_schema.clone(),
                default: parameter.default.clone(),
            })
            .collect(),
        jurisdiction: draft.jurisdiction.clone(),
        gap_id: draft.gap_id.clone(),
        source_passage_refs: draft.source_passage_refs.clone(),
        evidence_slots: draft.evidence_slots.clone(),
        runtime_claims: draft.runtime_claims.clone(),
        acquisition_context: draft.acquisition_context.clone(),
        draft_script: draft.draft_script.clone(),
        notes: draft.notes.clone(),
        status: draft.status.as_str().to_string(),
        consultable: matches!(
            draft.status,
            crate::plugins::recipe_drafts::RecipeDraftStatus::Installed
        ),
        created_at: draft.created_at,
        updated_at: draft.updated_at,
    }
}

#[cfg(feature = "model-api")]
fn draft_curation_to_info(
    meta: &crate::curation::CurationMeta,
    residency: crate::plugins::knowledge_assets::KnowledgeResidency,
    evidence_slot_count: usize,
    runtime_claims: &[crate::plugins::knowledge_assets::RuntimeCapabilityClaim],
) -> CurationAssetInfo {
    CurationAssetInfo {
        asset_id: meta.id.as_str().to_string(),
        kind: meta.kind.as_str().to_string(),
        scope: crate::plugins::knowledge_assets::scope_as_str(meta.scope).to_string(),
        trust: crate::plugins::knowledge_assets::trust_as_str(meta.trust).to_string(),
        validation: crate::plugins::knowledge_assets::validation_as_str(&meta.validation)
            .to_string(),
        residency,
        evidence_ref_count: meta.provenance.evidence.len(),
        evidence_slot_count,
        runtime_claim_count: runtime_claims.len(),
        evidence_backed_runtime_claim_count: runtime_claims
            .iter()
            .filter(|claim| claim.is_evidence_backed())
            .count(),
    }
}

#[cfg(feature = "model-api")]
fn assembly_pattern_to_info(
    pattern: &crate::capability_registry::AssemblyPatternDescriptor,
    is_session_draft: bool,
    status: Option<String>,
    consultable: bool,
) -> AssemblyPatternInfo {
    AssemblyPatternInfo {
        id: pattern.pattern_id.clone(),
        label: pattern.label.clone(),
        description: pattern.description.clone(),
        target_types: pattern.target_types.clone(),
        axis: pattern.axis.clone(),
        layers: pattern
            .layers
            .iter()
            .map(|layer| AssemblyPatternLayerInfo {
                layer_id: layer.layer_id.clone(),
                label: layer.label.clone(),
                role: layer.role.clone(),
                material_hint: layer.material_hint.clone(),
                optional: layer.optional,
            })
            .collect(),
        relation_rules: pattern
            .relation_rules
            .iter()
            .map(|rule| AssemblyPatternRelationRuleInfo {
                relation_type: rule.relation_type.clone(),
                source_layer_id: rule.source_layer_id.clone(),
                target_layer_id: rule.target_layer_id.clone(),
                required: rule.required,
                rationale: rule.rationale.clone(),
            })
            .collect(),
        root_layer_ids: pattern.root_layer_ids.clone(),
        requires_support_path: pattern.requires_support_path,
        tags: pattern.tags.clone(),
        parameter_schema: pattern.parameter_schema.clone(),
        is_session_draft,
        status,
        consultable,
    }
}

#[cfg(feature = "model-api")]
fn assembly_pattern_draft_to_pattern_info(
    draft: &crate::plugins::assembly_pattern_drafts::AssemblyPatternDraftArtifact,
) -> AssemblyPatternInfo {
    assembly_pattern_to_info(
        &draft.to_descriptor(),
        true,
        Some(draft.status.as_str().to_string()),
        matches!(
            draft.status,
            crate::plugins::assembly_pattern_drafts::AssemblyPatternDraftStatus::Installed
        ),
    )
}

#[cfg(feature = "model-api")]
fn assembly_pattern_draft_to_info(
    draft: &crate::plugins::assembly_pattern_drafts::AssemblyPatternDraftArtifact,
) -> AssemblyPatternDraftInfo {
    AssemblyPatternDraftInfo {
        id: draft.id.clone(),
        curation: draft_curation_to_info(
            &draft.meta,
            draft.residency.clone(),
            draft.evidence_slots.len(),
            &draft.runtime_claims,
        ),
        label: draft.label.clone(),
        description: draft.description.clone(),
        target_types: draft.target_types.clone(),
        axis: draft.axis.clone(),
        layers: draft
            .layers
            .iter()
            .map(|layer| AssemblyPatternLayerInfo {
                layer_id: layer.layer_id.clone(),
                label: layer.label.clone(),
                role: layer.role.clone(),
                material_hint: layer.material_hint.clone(),
                optional: layer.optional,
            })
            .collect(),
        relation_rules: draft
            .relation_rules
            .iter()
            .map(|rule| AssemblyPatternRelationRuleInfo {
                relation_type: rule.relation_type.clone(),
                source_layer_id: rule.source_layer_id.clone(),
                target_layer_id: rule.target_layer_id.clone(),
                required: rule.required,
                rationale: rule.rationale.clone(),
            })
            .collect(),
        root_layer_ids: draft.root_layer_ids.clone(),
        requires_support_path: draft.requires_support_path,
        tags: draft.tags.clone(),
        parameter_schema: draft.parameter_schema.clone(),
        jurisdiction: draft.jurisdiction.clone(),
        gap_id: draft.gap_id.clone(),
        source_passage_refs: draft.source_passage_refs.clone(),
        evidence_slots: draft.evidence_slots.clone(),
        runtime_claims: draft.runtime_claims.clone(),
        acquisition_context: draft.acquisition_context.clone(),
        notes: draft.notes.clone(),
        status: draft.status.as_str().to_string(),
        consultable: matches!(
            draft.status,
            crate::plugins::assembly_pattern_drafts::AssemblyPatternDraftStatus::Installed
        ),
        created_at: draft.created_at,
        updated_at: draft.updated_at,
    }
}

// -----------------------------------------------------------------------
// Private helpers
// -----------------------------------------------------------------------

/// Startup system: recover session-scoped recipe/assembly drafts and corpus
/// gaps persisted by a previous run of this instance. Runs chained after
/// [`load_knowledge_on_startup`](crate::plugins::knowledge_persistence::load_knowledge_on_startup)
/// so recovered drafts layer on top of shipped + installed knowledge.
#[cfg(feature = "model-api")]
fn load_session_recovery_on_startup_system(world: &mut World) {
    let instance_id = world_instance_id(world);
    crate::plugins::knowledge_persistence::load_session_recovery_on_startup(world, &instance_id);
}

/// Return the running instance id, used to namespace session-recovery paths.
/// Falls back to `"default"` when the resource is absent (e.g. in tests).
#[cfg(feature = "model-api")]
fn world_instance_id(world: &World) -> String {
    world
        .get_resource::<ModelApiRuntimeInfo>()
        .map(|info| info.instance_id.clone())
        .unwrap_or_else(|| "default".to_string())
}

// -----------------------------------------------------------------------
// Geometric validators (Item C)
// -----------------------------------------------------------------------

/// Resolve an element id to its world-space AABB using the snapshot bounds.
/// Returns `None` when the entity has no geometry.
#[cfg(feature = "model-api")]
fn element_world_aabb(world: &World, element_id: u64) -> Option<ElementAabb> {
    let bounds = capture_entity_snapshot(world, ElementId(element_id))
        .and_then(|snapshot| snapshot.bounds())
        .or_else(|| render_component_world_bounds(world, ElementId(element_id)))?;
    Some(ElementAabb {
        element_id,
        min: [
            bounds.min.x as f64,
            bounds.min.y as f64,
            bounds.min.z as f64,
        ],
        max: [
            bounds.max.x as f64,
            bounds.max.y as f64,
            bounds.max.z as f64,
        ],
    })
}

/// Resolve bounds from Bevy's rendered mesh components when an authored
/// snapshot deliberately has no semantic bounds.
///
/// Adaptive geometry such as a terrain-conforming foundation returns `None`
/// from `AuthoredEntity::bounds()` so generic transform handles cannot move it
/// as a rigid box. It still has a rendered `Aabb`; geometric validation must
/// inspect that real mesh instead of reporting the live element as missing.
#[cfg(feature = "model-api")]
fn render_component_world_bounds(
    world: &World,
    element_id: ElementId,
) -> Option<crate::authored_entity::EntityBounds> {
    let entity = crate::plugins::commands::find_entity_by_element_id_readonly(world, element_id)?;
    let aabb = world.get::<bevy::camera::primitives::Aabb>(entity)?;
    let transform = world.get::<GlobalTransform>(entity)?;
    let center = Vec3::from(aabb.center);
    let half = Vec3::from(aabb.half_extents);
    let mut min = Vec3::splat(f32::MAX);
    let mut max = Vec3::splat(f32::MIN);
    for x in [-half.x, half.x] {
        for y in [-half.y, half.y] {
            for z in [-half.z, half.z] {
                let corner = transform.transform_point(center + Vec3::new(x, y, z));
                min = min.min(corner);
                max = max.max(corner);
            }
        }
    }
    Some(crate::authored_entity::EntityBounds { min, max })
}

/// Combine two [`ElementAabb`]s into their union.
#[cfg(feature = "model-api")]
fn merge_element_aabb(a: &ElementAabb, b: &ElementAabb) -> ElementAabb {
    ElementAabb {
        element_id: 0, // combined has no single owner
        min: [
            a.min[0].min(b.min[0]),
            a.min[1].min(b.min[1]),
            a.min[2].min(b.min[2]),
        ],
        max: [
            a.max[0].max(b.max[0]),
            a.max[1].max(b.max[1]),
            a.max[2].max(b.max[2]),
        ],
    }
}

/// Collect the world AABBs for all authored entities (used when the caller
/// passes an empty element_ids list).
#[cfg(feature = "model-api")]
/// Entity types that carry bounds but are not solid geometry; excluded from
/// the default candidate set of the geometric validators (explicit
/// `element_ids` still resolve them via `element_world_aabb`).
#[cfg(feature = "model-api")]
const NON_SOLID_ENTITY_TYPES: &[&str] = &[
    "scene_light",
    "guide_line",
    "dimension_line",
    "level_datum",
    "level_membership",
];

#[cfg(feature = "model-api")]
fn all_entity_aabbs(world: &World) -> Vec<ElementAabb> {
    let registry = world.resource::<CapabilityRegistry>();
    let mut q = match world.try_query::<EntityRef>() {
        Some(q) => q,
        None => return Vec::new(),
    };
    q.iter(world)
        .filter_map(|entity_ref| {
            let eid = entity_ref.get::<ElementId>()?.0;
            let snapshot = registry.capture_snapshot(&entity_ref, world)?;
            if snapshot.scope() != crate::authored_entity::EntityScope::AuthoredModel {
                return None;
            }
            if NON_SOLID_ENTITY_TYPES.contains(&snapshot.type_name()) {
                return None;
            }
            element_world_aabb(world, eid)
        })
        .collect()
}

/// Check whether two AABBs intersect and, if so, return the overlap volume and extents.
#[cfg(feature = "model-api")]
fn aabb_intersection(a: &ElementAabb, b: &ElementAabb) -> Option<([f64; 3], f64)> {
    let ix_min = a.min[0].max(b.min[0]);
    let iy_min = a.min[1].max(b.min[1]);
    let iz_min = a.min[2].max(b.min[2]);
    let ix_max = a.max[0].min(b.max[0]);
    let iy_max = a.max[1].min(b.max[1]);
    let iz_max = a.max[2].min(b.max[2]);
    let dx = ix_max - ix_min;
    let dy = iy_max - iy_min;
    let dz = iz_max - iz_min;
    if dx > 0.0 && dy > 0.0 && dz > 0.0 {
        Some(([dx, dy, dz], dx * dy * dz))
    } else {
        None
    }
}

/// AABB-distance between two elements: the shortest gap between their bounding
/// boxes in world space.  Zero means they touch or overlap.
#[cfg(feature = "model-api")]
fn aabb_distance(a: &ElementAabb, b: &ElementAabb) -> f64 {
    let dx = (a.min[0].max(b.min[0]) - a.max[0].min(b.max[0])).max(0.0);
    let dy = (a.min[1].max(b.min[1]) - a.max[1].min(b.max[1])).max(0.0);
    let dz = (a.min[2].max(b.min[2]) - a.max[2].min(b.max[2])).max(0.0);
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Maximum number of element pairs checked by `check_overlaps` before
/// returning a truncated result.
#[cfg(feature = "model-api")]
const OVERLAP_PAIR_CAP: usize = 500;
/// AABB intersections thinner than this (0.1 mm) on any axis are face contact.
const OVERLAP_CONTACT_DEPTH_M: f64 = 1e-4;

#[cfg(feature = "model-api")]
pub fn handle_get_world_aabb(
    world: &World,
    request: GetWorldAabbRequest,
) -> ApiResult<GetWorldAabbResult> {
    if request.element_ids.is_empty() {
        return Err("element_ids must be non-empty".to_string());
    }
    let mut elements = Vec::with_capacity(request.element_ids.len());
    let mut errors = Vec::new();
    for &eid in &request.element_ids {
        match element_world_aabb(world, eid) {
            Some(aabb) => elements.push(aabb),
            None => errors.push(AabbError {
                element_id: eid,
                reason: "no geometry / entity not found".to_string(),
            }),
        }
    }
    let combined = elements
        .iter()
        .cloned()
        .reduce(|acc, b| merge_element_aabb(&acc, &b));
    Ok(GetWorldAabbResult {
        elements,
        errors,
        combined,
    })
}

#[cfg(feature = "model-api")]
pub fn handle_check_overlaps(
    world: &World,
    request: CheckOverlapsRequest,
) -> ApiResult<CheckOverlapsResult> {
    // Build the candidate set.
    let aabbs: Vec<ElementAabb> = if request.element_ids.is_empty() {
        all_entity_aabbs(world)
    } else {
        request
            .element_ids
            .iter()
            .filter_map(|&eid| element_world_aabb(world, eid))
            .collect()
    };

    // Build the group-membership set so we can exclude parent/child containment.
    // We collect (group_id -> member_ids) from GroupMembers components.
    let mut group_pairs: std::collections::HashSet<(u64, u64)> = std::collections::HashSet::new();
    {
        let mut q = match world.try_query::<EntityRef>() {
            Some(q) => q,
            None => {
                return Ok(CheckOverlapsResult {
                    overlaps: Vec::new(),
                    truncated: false,
                    pairs_checked: 0,
                });
            }
        };
        for entity_ref in q.iter(world) {
            let Some(group_eid) = entity_ref.get::<ElementId>().map(|e| e.0) else {
                continue;
            };
            let Some(members) = entity_ref.get::<GroupMembers>() else {
                continue;
            };
            for member_id in members.member_ids.iter() {
                // Both orderings so the lookup below is order-independent.
                group_pairs.insert((group_eid, member_id.0));
                group_pairs.insert((member_id.0, group_eid));
            }
        }
    }

    // Sweep and prune along x: only pairs whose x-extents meet can intersect,
    // so every pair is decided while work grows with real proximity rather
    // than n². The cap bounds reported overlaps, not pairs examined, so a
    // large member set is still checked completely.
    let n = aabbs.len();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&i, &j| aabbs[i].min[0].total_cmp(&aabbs[j].min[0]));
    let ids: std::collections::HashSet<u64> = aabbs.iter().map(|a| a.element_id).collect();
    let group_pairs_in_set = group_pairs
        .iter()
        .filter(|(a, b)| a < b && ids.contains(a) && ids.contains(b))
        .count();
    let pairs_checked =
        (n.saturating_mul(n.saturating_sub(1)) / 2).saturating_sub(group_pairs_in_set);

    let mut overlaps = Vec::new();
    let mut truncated = false;
    'outer: for (position, &i) in order.iter().enumerate() {
        let a = &aabbs[i];
        for &j in &order[position + 1..] {
            let b = &aabbs[j];
            if b.min[0] >= a.max[0] {
                break;
            }
            if group_pairs.contains(&(a.element_id, b.element_id)) {
                continue;
            }
            if let Some((extents, volume)) = aabb_intersection(a, b) {
                // Members in face contact intersect by float noise; that is
                // contact, not interpenetration, and must not crowd the report.
                if extents.iter().copied().fold(f64::INFINITY, f64::min) < OVERLAP_CONTACT_DEPTH_M {
                    continue;
                }
                if overlaps.len() >= OVERLAP_PAIR_CAP {
                    truncated = true;
                    break 'outer;
                }
                let (first, second) = if a.element_id <= b.element_id {
                    (a, b)
                } else {
                    (b, a)
                };
                overlaps.push(OverlapEntry {
                    a: first.element_id,
                    b: second.element_id,
                    overlap_volume: volume,
                    overlap_extents: extents,
                });
            }
        }
    }

    Ok(CheckOverlapsResult {
        overlaps,
        truncated,
        pairs_checked,
    })
}

#[cfg(feature = "model-api")]
pub fn handle_check_floating(
    world: &World,
    request: CheckFloatingRequest,
) -> ApiResult<CheckFloatingResult> {
    const DEFAULT_TOLERANCE: f64 = 0.01;
    let tolerance = request.tolerance_m.unwrap_or(DEFAULT_TOLERANCE);

    let candidates: Vec<ElementAabb> = if request.element_ids.is_empty() {
        all_entity_aabbs(world)
    } else {
        request
            .element_ids
            .iter()
            .filter_map(|&eid| element_world_aabb(world, eid))
            .collect()
    };

    // Use y=0 as ground; talos3d-terrain is in a separate crate and we cannot
    // call its elevation function from core without adding a dependency.
    let ground_assumption = "y=0 (terrain elevation function not reachable from core)".to_string();

    let mut floating = Vec::new();
    for candidate in &candidates {
        let bottom = candidate.min[1];
        // Find the highest AABB top among other elements that is below `bottom`.
        let nearest_support = candidates
            .iter()
            .filter(|other| other.element_id != candidate.element_id)
            .filter(|other| {
                // The support must spatially underlie the candidate in XZ.
                other.max[0] > candidate.min[0]
                    && other.min[0] < candidate.max[0]
                    && other.max[2] > candidate.min[2]
                    && other.min[2] < candidate.max[2]
                    && other.max[1] <= bottom
            })
            .max_by(|a, b| {
                a.max[1]
                    .partial_cmp(&b.max[1])
                    .unwrap_or(std::cmp::Ordering::Equal)
            });

        let support_top = nearest_support.map(|s| s.max[1]).unwrap_or(0.0);
        let gap = bottom - support_top;
        if gap > tolerance {
            floating.push(FloatingEntry {
                element_id: candidate.element_id,
                gap_m: gap,
                nearest_support: nearest_support.map(|s| s.element_id),
            });
        }
    }

    Ok(CheckFloatingResult {
        floating,
        ground_assumption,
    })
}

#[cfg(feature = "model-api")]
pub fn handle_check_clearance(
    world: &World,
    request: CheckClearanceRequest,
) -> ApiResult<CheckClearanceResult> {
    let aabb_a = element_world_aabb(world, request.a)
        .ok_or_else(|| format!("element {} has no geometry", request.a))?;
    let aabb_b = element_world_aabb(world, request.b)
        .ok_or_else(|| format!("element {} has no geometry", request.b))?;
    let actual_m = aabb_distance(&aabb_a, &aabb_b);
    Ok(CheckClearanceResult {
        a: request.a,
        b: request.b,
        actual_m,
        min_m: request.min_m,
        pass: actual_m >= request.min_m,
    })
}

#[cfg(test)]
mod tests;

#[cfg(feature = "model-api")]
fn setting_out_policy_applies(world: &World, entity: Entity, class: &str) -> bool {
    world
        .get::<crate::plugins::refinement::SettingOutContract>(entity)
        .is_some()
        || world
            .get_resource::<crate::plugins::refinement::SettingOutPolicies>()
            .is_some_and(|registry| registry.for_class(class).is_some())
}

#[cfg(feature = "model-api")]
pub(crate) fn missing_knowledge_tools(required: &[String]) -> Vec<String> {
    let available = server::profile_tool_catalog()
        .tools_for(CapabilityProfile::Full)
        .iter()
        .map(|tool| tool.name.as_ref())
        .collect::<std::collections::HashSet<_>>();
    required
        .iter()
        .filter(|id| !available.contains(id.as_str()))
        .cloned()
        .collect()
}

#[cfg(feature = "model-api")]
pub(crate) fn browser_tool_definitions(server: &server::ModelApiServer) -> Vec<Value> {
    server::profile_tool_catalog()
        .tools_for(server.profile_state.get())
        .iter()
        .map(|tool| serde_json::to_value(tool).expect("MCP tool schema is serializable"))
        .collect()
}

#[cfg(feature = "model-api")]
pub(super) fn constant_time_bytes_equal(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0_u8, |difference, (left, right)| {
            difference | (left ^ right)
        })
        == 0
}

#[cfg(feature = "model-api")]
fn handle_list_project_knowledge(world: &World, request: ProjectKnowledgeIndexRequest) -> Value {
    let mut rows = Vec::new();
    if let Some(registry) =
        world.get_resource::<crate::plugins::corpus_gap::CorpusPassageRegistry>()
    {
        for (id, p) in registry.iter().filter(|(_, p)| {
            matches!(
                p.scope,
                crate::curation::Scope::Session | crate::curation::Scope::Project
            )
        }) {
            rows.push(json!({"kind":"passage","id":id,"scope":crate::plugins::knowledge_assets::scope_as_str(p.scope),"trust":format!("{:?}",p.trust).to_ascii_lowercase(),"next_tool":"lookup_source_passage","arguments":{"passage_ref":id}}));
        }
    }
    if let Some(registry) = world.get_resource::<crate::curation::RecipeArtifactRegistry>() {
        for p in registry.iter().filter(|p| {
            matches!(
                p.meta.scope,
                crate::curation::Scope::Session | crate::curation::Scope::Project
            )
        }) {
            rows.push(json!({"kind":"recipe","id":p.meta.id.0,"scope":crate::plugins::knowledge_assets::scope_as_str(p.meta.scope),"trust":format!("{:?}",p.meta.trust).to_ascii_lowercase(),"target_class":p.target_class,"next_tool":"discover_curated_paths","arguments":{"element_class":p.target_class,"path_kind":"recipe"}}));
        }
    }
    rows.sort_by(|a, b| {
        a["kind"]
            .as_str()
            .cmp(&b["kind"].as_str())
            .then(a["id"].as_str().cmp(&b["id"].as_str()))
    });
    let total = rows.len();
    let limit = request.limit.unwrap_or(40).clamp(1, 100);
    let offset = request.offset.min(total);
    let page: Vec<_> = rows.into_iter().skip(offset).take(limit).collect();
    let end = offset + page.len();
    json!({"layer":"private_project_context","items":page,"total":total,"next_offset":if end<total {Some(end)} else {None},"publication":"none; shared releases require separate confidentiality, rights and evidence review"})
}

#[cfg(all(test, feature = "model-api"))]
mod explicit_rotation_axis_tests {
    use super::*;
    #[test]
    fn explicit_y_is_world_axis_in_an_elevation_draft() {
        let frame = GroupFrame {
            translation: Vec3::ZERO,
            rotation: Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
        };
        let mut request = TransformToolRequest {
            element_ids: vec![1],
            operation: "rotate".into(),
            axis: Some("Y".into()),
            value: json!(90),
            pivot: None,
        };
        let explicit = transform_rotation(&request, &frame).unwrap();
        assert!((explicit * Vec3::X).distance(Vec3::NEG_Z) < 1e-5);
        request.axis = None;
        let unconstrained = transform_rotation(&request, &frame).unwrap();
        assert!((unconstrained * Vec3::X).distance(Vec3::Y) < 1e-5);
    }
}

#[cfg(all(test, feature = "model-api"))]
mod setting_out_physical_binding_tests {
    use super::*;
    use crate::plugins::refinement::RefinementState;
    use crate::plugins::{
        modeling::{
            assembly::{AssemblyMemberRef, SemanticAssembly, SemanticRelation},
            generic_factory::PrimitiveFactory,
            primitives::{BoxPrimitive, ShapeRotation},
        },
        refinement::{
            Obligation, ObligationId, ObligationSet, ObligationStatus, SemanticRole,
            SettingOutContract, SettingOutDatum, SettingOutSource,
        },
    };
    fn obligation(id: &str, target: u64) -> Obligation {
        Obligation {
            id: ObligationId(id.into()),
            role: SemanticRole("envelope".into()),
            required_by_state: RefinementState::Conceptual,
            status: ObligationStatus::SatisfiedBy(target),
        }
    }
    #[test]
    fn physical_binding_measures_active_member_and_reports_drift_or_broken_evidence() {
        let mut world = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
        world.insert_resource(registry);
        let root = world
            .spawn((
                ElementId(1),
                BoxPrimitive {
                    centre: Vec3::ZERO,
                    half_extents: Vec3::splat(0.01),
                },
                ShapeRotation::default(),
                ObligationSet {
                    entries: vec![
                        obligation("setting_out_reservation", 2),
                        obligation("coarse_envelope", 2),
                    ],
                },
                SettingOutContract {
                    revision: 1,
                    datum: SettingOutDatum::Centreline,
                    locked_dimensions: Default::default(),
                    reserved_negative_offset_mm: 139.1,
                    reserved_positive_offset_mm: 139.1,
                    source: SettingOutSource::User,
                    confidence: 1.0,
                    tolerance_mm: 0.5,
                    source_ref: None,
                },
            ))
            .id();
        let physical = world
            .spawn((
                ElementId(2),
                BoxPrimitive {
                    centre: Vec3::ZERO,
                    half_extents: Vec3::new(2.0, 1.5, 0.1391),
                },
                ShapeRotation::default(),
            ))
            .id();
        let assembly = world
            .spawn((
                ElementId(3),
                SemanticAssembly {
                    assembly_type: "arbitrary_capability".into(),
                    label: "Envelope representation".into(),
                    members: vec![AssemblyMemberRef {
                        target: ElementId(2),
                        role: "physical_body".into(),
                    }],
                    parameters: json!({}),
                    metadata: json!({}),
                },
            ))
            .id();
        let branch = world
            .spawn((
                ElementId(4),
                SemanticRelation {
                    source: ElementId(1),
                    target: ElementId(3),
                    relation_type: "refined_into".into(),
                    parameters: json!({}),
                },
            ))
            .id();
        assert!(
            (governing_physical_thickness_mm(&world, ElementId(1))
                .unwrap()
                .unwrap()
                - 278.2)
                .abs()
                < 1e-3
        );
        assert!(!handle_run_validation(&world, 1)
            .unwrap()
            .iter()
            .any(|f| f.validator.starts_with("SettingOut")));
        // Exercise the exact final instantiate_recipe metadata grouping stage,
        // not only the preceding promotion. The locator contract survives it.
        use crate::capability_registry::{ElementClassAssignment, ElementClassId};
        use crate::plugins::modeling::group::GroupMembers;
        world.entity_mut(root).insert(ElementClassAssignment {
            element_class: ElementClassId("arbitrary_capability".into()),
            active_recipe: None,
        });
        world
            .get_mut::<ObligationSet>(root)
            .unwrap()
            .entries
            .push(obligation("other_claim", 3));
        let group = world
            .spawn((
                ElementId(5),
                GroupMembers {
                    name: "Recipe outputs".into(),
                    member_ids: vec![ElementId(1), ElementId(3)],
                    frame: Default::default(),
                    linked_model: None,
                },
            ))
            .id();
        move_recipe_semantics_from_anchor_to_group(&mut world, ElementId(1), ElementId(5));
        assert_eq!(world.get::<ObligationSet>(root).unwrap().entries.len(), 2);
        assert_eq!(world.get::<ObligationSet>(group).unwrap().entries.len(), 3);
        assert!(world.get::<ElementClassAssignment>(root).is_none());
        assert!(
            (governing_physical_thickness_mm(&world, ElementId(1))
                .unwrap()
                .unwrap()
                - 278.2)
                .abs()
                < 1e-3
        );
        // A saved project from before this repair has bindings only on the group.
        let retained = world.get::<ObligationSet>(root).unwrap().clone();
        world.entity_mut(root).remove::<ObligationSet>();
        assert!(
            (governing_physical_thickness_mm(&world, ElementId(1))
                .unwrap()
                .unwrap()
                - 278.2)
                .abs()
                < 1e-3
        );
        world.get_mut::<ObligationSet>(group).unwrap().entries[0] =
            obligation("setting_out_reservation", 999);
        assert!(governing_physical_thickness_mm(&world, ElementId(1))
            .unwrap_err()
            .contains("Ambiguous"));
        world.entity_mut(group).insert(retained.clone());
        let duplicate = world
            .spawn((
                ElementId(6),
                world.get::<GroupMembers>(group).unwrap().clone(),
                world.get::<ElementClassAssignment>(group).unwrap().clone(),
            ))
            .id();
        assert!(governing_physical_thickness_mm(&world, ElementId(1))
            .unwrap_err()
            .contains("Ambiguous semantic owners"));
        world.despawn(duplicate);
        world.entity_mut(root).insert(retained);
        world.despawn(group);
        world
            .get_mut::<BoxPrimitive>(physical)
            .unwrap()
            .half_extents
            .z = 0.15;
        assert!(handle_run_validation(&world, 1)
            .unwrap()
            .iter()
            .any(|f| f.validator == "SettingOutContractDrift"));
        world
            .get_mut::<BoxPrimitive>(physical)
            .unwrap()
            .half_extents
            .z = 0.1391;
        world.get_mut::<ObligationSet>(root).unwrap().entries[1] = obligation("coarse_envelope", 3);
        assert!(governing_physical_thickness_mm(&world, ElementId(1))
            .unwrap_err()
            .contains("Ambiguous"));
        world.get_mut::<ObligationSet>(root).unwrap().entries =
            vec![obligation("setting_out_reservation", 999)];
        assert!(handle_run_validation(&world, 1)
            .unwrap()
            .iter()
            .any(|f| f.validator == "SettingOutPhysicalBinding" && f.message.contains("missing")));
        world.get_mut::<ObligationSet>(root).unwrap().entries =
            vec![obligation("setting_out_reservation", 2)];
        world
            .get_mut::<SemanticAssembly>(assembly)
            .unwrap()
            .members
            .clear();
        assert!(governing_physical_thickness_mm(&world, ElementId(1))
            .unwrap_err()
            .contains("not an active member"));
        world
            .get_mut::<SemanticAssembly>(assembly)
            .unwrap()
            .members
            .push(AssemblyMemberRef {
                target: ElementId(2),
                role: "body".into(),
            });
        world.entity_mut(physical).insert((
            ObligationSet {
                entries: vec![obligation("setting_out_reservation", 1)],
            },
            SemanticAssembly {
                assembly_type: "bad_cycle".into(),
                label: "Invalid".into(),
                members: vec![AssemblyMemberRef {
                    target: ElementId(1),
                    role: "body".into(),
                }],
                parameters: json!({}),
                metadata: json!({}),
            },
        ));
        assert!(governing_physical_thickness_mm(&world, ElementId(1))
            .unwrap_err()
            .contains("Cyclic"));
        world
            .entity_mut(physical)
            .remove::<(ObligationSet, SemanticAssembly)>();
        world
            .entity_mut(branch)
            .insert(crate::plugins::refinement::RefinementBranch {
                root_element_id: 1,
                parent_element_id: 1,
                child_element_id: 3,
                target_state: RefinementState::Schematic,
                recipe_id: None,
                status: crate::plugins::refinement::RefinementBranchStatus::Parked,
                basis: Default::default(),
            });
        assert!(governing_physical_thickness_mm(&world, ElementId(1))
            .unwrap_err()
            .contains("not an active member"));
        world
            .entity_mut(branch)
            .remove::<crate::plugins::refinement::RefinementBranch>();
        world.entity_mut(physical).remove::<BoxPrimitive>();
        assert!(governing_physical_thickness_mm(&world, ElementId(1))
            .unwrap_err()
            .contains("no measurable authored thickness"));
        world.despawn(branch);
        assert!(governing_physical_thickness_mm(&world, ElementId(1))
            .unwrap_err()
            .contains("not an active member"));
        world.entity_mut(root).remove::<ObligationSet>();
        assert!(
            (governing_physical_thickness_mm(&world, ElementId(1))
                .unwrap()
                .unwrap()
                - 20.0)
                .abs()
                < 1e-3,
            "an undelegated physical body must still be measured directly"
        );
        world.entity_mut(root).remove::<BoxPrimitive>();
        assert!(handle_run_validation(&world, 1)
            .unwrap()
            .iter()
            .any(|f| f.validator == "SettingOutPhysicalBinding"));
    }
}
