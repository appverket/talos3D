use super::*;

/// Tools of the isolated candidate-runtime credential: candidate evaluation
/// plus read-only inventory of the shared legacy and released knowledge a
/// curator migrates (never private project data, edits, install or evaluation
/// of a legacy asset).
pub(super) const CANDIDATE_RUNTIME_TOOLS: &[&str] = &[
    "get_knowledge_payload_schema",
    "check_knowledge_candidate",
    "evaluate_knowledge_candidate",
    "list_legacy_knowledge_assets",
    "get_legacy_knowledge_asset",
    "list_agent_skills",
    "get_agent_skill",
    "get_agent_skill_resource",
];

#[cfg(feature = "model-api")]
#[derive(Debug, Clone)]
pub(crate) struct ModelApiServer {
    pub(super) sender: ModelApiRequestSender,
    pub(super) tool_router: ToolRouter<Self>,
    /// Active capability profile gating which tools this session advertises
    /// and accepts. Shared (`Arc`) so the stateless HTTP transport's
    /// per-request server instances see profile switches made by earlier
    /// requests on the same endpoint.
    pub(super) profile_state: SessionProfileState,
    /// Server-owned guidance trajectory shared by the endpoint's stateless
    /// HTTP request handlers. Hooks are optional views over this state.
    pub(super) guidance_state: GuidanceSessionStore,
    pub(super) guidance_delivery: GuidanceDeliveryStore,
    pub(super) transport_security: ModelApiTransportSecurity,
    /// Embedded document execution has no telemetry, filesystem or network
    /// authority. The outer ordinary MCP call owns incident delivery.
    pub(super) document_execution: bool,
    pub(super) candidate_only: bool,
}

#[cfg(feature = "model-api")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ModelApiTransportSecurity {
    LocalStdio,
    InstanceBearerHttp,
    #[cfg(target_arch = "wasm32")]
    BrowserAttachedRelay,
}

#[cfg(feature = "model-api")]
impl ModelApiTransportSecurity {
    pub(super) fn session_info(self, loopback: bool) -> SessionSecurityInfo {
        match self {
            #[cfg(target_arch = "wasm32")]
            Self::BrowserAttachedRelay => SessionSecurityInfo {
                transport_scope: "browser_attached_relay".into(),
                authentication_assurance: "authenticated_host_and_session_bound_relay_bearer".into(),
                authorization_assurance: "attached_browser_session_only".into(),
                delegated_identity: false, capability_profile_is_authorization: false,
                note: "Browser executor inherits access from the hosted application and session-bound relay. Profiles filter tools; they do not grant access to another user's project.".into(),
            },
            Self::LocalStdio => SessionSecurityInfo {
                transport_scope: "local_stdio_process_channel".to_string(),
                authentication_assurance: "inherited_parent_process_channel".to_string(),
                authorization_assurance: "local_process_possession_only".to_string(),
                delegated_identity: false,
                capability_profile_is_authorization: false,
                note: "The stdio transport inherits its trust from the process that launched Talos3D; it does not establish a delegated user or agent identity. Capability profiles remain tool-surface filters, not authorization grants."
                    .to_string(),
            },
            Self::InstanceBearerHttp => SessionSecurityInfo {
                transport_scope: if loopback {
                    "local_loopback_http"
                } else {
                    "network_http"
                }
                .to_string(),
                authentication_assurance:
                    "instance_bound_ephemeral_bearer_from_one_time_pairing".to_string(),
                authorization_assurance:
                    "local_user_mediated_pairing_for_this_running_instance".to_string(),
                delegated_identity: false,
                capability_profile_is_authorization: false,
                note: "Every HTTP MCP request passed the random per-process bearer check. That bearer was issued only after a single-use pairing grant from the local Talos3D UX was redeemed. Local desktop user presence authorizes this instance handoff; it does not establish a named user or delegated agent identity. Remote/shared deployments must use MCP OAuth discovery and user consent instead. Capability profiles remain independent tool-surface filters."
                    .to_string(),
            },
        }
    }
}

#[cfg(feature = "model-api")]
impl ModelApiServer {
    /// Record what a guidance response delivered in the session ledger and
    /// attach the compact live state to paged responses.
    fn guidance_delivery_result(
        &self,
        mut page: DeliveredGuidance,
        session_id: Option<String>,
        guidance_available: Option<bool>,
    ) -> Result<CallToolResult, McpError> {
        self.guidance_state
            .record_delivery(
                session_id.as_deref(),
                &page.completed,
                page.response_bytes,
                guidance_available,
            )
            .map_err(|e| McpError::invalid_params(e, None))?;
        if page.value.get("delivery").is_some() {
            page.value["live_guidance_state"] = self
                .guidance_state
                .snapshot()
                .map(|state| {
                    serde_json::json!({
                        "guidance_session_id": state.guidance_session_id,
                        "phase": state.phase,
                        "blocking_obligations": state.blocking_obligations.len(),
                        "onboarding_metrics": state.onboarding_metrics,
                        "refresh_tool": "get_agent_guidance_state"
                    })
                })
                .unwrap_or(serde_json::Value::Null);
        }
        // One content block: duplicating structuredContent and text can itself
        // exceed a provider's inline response limit.
        json_tool_result(page.value)
    }

    fn active_guidance_session(&self) -> Option<String> {
        self.guidance_state
            .snapshot()
            .map(|state| state.guidance_session_id)
    }

    async fn corpus_connection(&self) -> crate::plugins::agent_skills::AgentCorpusConnection {
        self.round_trip(ModelApiRequest::AgentCorpusConnection)
            .await
            .unwrap_or_default()
    }
    /// The verified local corpus cache, when the host enabled it.
    #[cfg(not(target_arch = "wasm32"))]
    async fn local_corpus(
        &self,
    ) -> Option<crate::plugins::knowledge_cloud::local_corpus::LocalCorpus> {
        self.round_trip(ModelApiRequest::LocalCorpus)
            .await
            .ok()
            .flatten()
    }
    async fn knowledge_connection(
        &self,
    ) -> Result<
        (
            crate::plugins::agent_skills::AgentCorpusConnection,
            Option<crate::plugins::knowledge_cloud::evaluation::Scope>,
        ),
        McpError,
    > {
        let connection = self
            .round_trip(ModelApiRequest::EvaluationKnowledgeConnection)
            .await
            .map_err(|e| McpError::internal_error(e, None))?;
        Ok(match connection {
            Some(c) => (c.corpus, Some(c.scope)),
            None => (self.corpus_connection().await, None),
        })
    }
    async fn curation_context(
        &self,
    ) -> (
        crate::plugins::curation::CurationConnection,
        crate::plugins::curation::CurationReleaseStore,
    ) {
        self.round_trip(ModelApiRequest::CurationContext)
            .await
            .unwrap_or_default()
    }
    async fn curation_status(
        &self,
        refresh: bool,
        observation: Option<&crate::plugins::curation::RemedyKey>,
        artifact_id: Option<&str>,
    ) -> Value {
        let (connection, store) = self.curation_context().await;
        store.bind(&connection);
        let configured = !connection.base_url.is_empty();
        if refresh && configured {
            let _ = store.reconcile(&connection).await;
        }
        let tools = profile_tool_catalog()
            .tools_for(CapabilityProfile::Full)
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        let mut status = store.status_for(configured, &tools, observation, artifact_id);
        let (policy, _, incident_connection, corpus) = self
            .round_trip(ModelApiRequest::HarnessIncidentContext)
            .await
            .unwrap_or_default();
        status["shared_export_enabled"] = json!(policy.export_enabled);
        status["shared_export"] = policy.export_report(
            crate::plugins::curation::reporting::credential_ready(&incident_connection, &corpus),
        );
        status
    }
    async fn capture_knowledge_gap(&self, topic: String, question: String, kind: String) -> Value {
        let unavailable = |reason: &str| knowledge_gap_fallback(&topic, &question, &kind, reason);
        let Ok((policy, store, connection, corpus)) = self
            .round_trip(ModelApiRequest::HarnessIncidentContext)
            .await
        else {
            return unavailable("Private incident host unavailable");
        };
        let (p, st, c, credential) = (
            policy.clone(),
            store.clone(),
            connection.clone(),
            corpus.bearer_token.clone(),
        );
        let (t, q, k) = (topic.clone(), question.clone(), kind.clone());
        let record = move || st.report_gap(t, q, k, &p, &c, credential.as_deref());
        #[cfg(not(target_arch = "wasm32"))]
        let result = tokio::task::spawn_blocking(record)
            .await
            .unwrap_or_else(|_| Err("Capture unavailable".into()));
        #[cfg(target_arch = "wasm32")]
        let result = record();
        match result {
            Ok(mut receipt) => {
                receipt = store
                    .notify_curator(receipt, &policy, &connection, &corpus)
                    .await;
                receipt
            }
            Err(reason) => unavailable(&reason),
        }
    }

    async fn capture_operation_failure(&self, capability: &'static str) -> Value {
        if self.document_execution {
            return json!({"status":"document_execution_observation","submission":"not_attempted"});
        }
        let Ok((policy, store, connection, corpus)) = self
            .round_trip(ModelApiRequest::HarnessIncidentContext)
            .await
        else {
            return json!({"status":"capture_unavailable"});
        };
        let (p, st, c, credential) = (
            policy.clone(),
            store.clone(),
            connection.clone(),
            corpus.bearer_token.clone(),
        );
        let record = move || st.report_operation_failure(capability, &p, &c, credential.as_deref());
        #[cfg(not(target_arch = "wasm32"))]
        let result = tokio::task::spawn_blocking(record)
            .await
            .unwrap_or_else(|_| Err("Capture unavailable".into()));
        #[cfg(target_arch = "wasm32")]
        let result = record();
        match result {
            Ok(mut receipt) => {
                receipt = store
                    .notify_curator(receipt, &policy, &connection, &corpus)
                    .await;
                receipt["note"] = json!(
                    "An unsuccessful operation was observed; its cause is not yet diagnosed. No arguments, error text or geometry were exported."
                );
                receipt
            }
            Err(_) => json!({"status":"capture_unavailable"}),
        }
    }

    /// The live skill index, or the verified local snapshot when the backend
    /// could not be reached. The boolean reports a cache answer.
    async fn skill_index_or_cached(
        &self,
        live: Result<crate::plugins::agent_skill_cloud::SkillIndex, String>,
    ) -> (
        Result<crate::plugins::agent_skill_cloud::SkillIndex, String>,
        bool,
    ) {
        #[cfg(not(target_arch = "wasm32"))]
        if live.is_err() {
            if let Some(cached) = self
                .local_corpus()
                .await
                .and_then(|local| local.cached_skill_index())
            {
                return (Ok(cached), true);
            }
        }
        (live, false)
    }

    /// A skill bundle by exact revision: the verified local copy first (blobs
    /// are immutable), then the network.
    async fn skill_bundle_local_first(
        &self,
        connection: &crate::plugins::agent_skills::AgentCorpusConnection,
        hash: &str,
    ) -> Result<crate::plugins::agent_skill_cloud::SkillBundle, String> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(bundle) = self
            .local_corpus()
            .await
            .and_then(|local| local.cached_skill_bundle(hash))
        {
            return Ok(bundle);
        }
        crate::plugins::agent_skill_cloud::bundle(connection, hash).await
    }

    async fn cloud_skill_list(
        &self,
        filter: crate::plugins::agent_skills::AgentSkillSearch,
    ) -> (Vec<crate::plugins::agent_skills::AgentSkillSummary>, Value) {
        use crate::plugins::agent_skill_cloud as cloud;
        let local = self.request_list_agent_skills(filter.clone()).await;
        let connection = self.corpus_connection().await;
        let (_, store) = self.curation_context().await;
        let index = cloud::index(&connection).await.and_then(|index| {
            store.observe_skill_index(&connection, &index)?;
            Ok(index)
        });
        let mut status = cloud::status(&index);
        let (index, from_cache) = self.skill_index_or_cached(index).await;
        if from_cache {
            status["served_from_local_cache"] = json!(true);
        }
        (merge_skill_list(local, index, &store, &filter), status)
    }

    /// Skills an agent can list, from the verified local cache only (no network).
    async fn cached_skill_list(&self) -> Vec<crate::plugins::agent_skills::AgentSkillSummary> {
        let filter = crate::plugins::agent_skills::AgentSkillSearch::default();
        let local = self.request_list_agent_skills(filter.clone()).await;
        let (_, store) = self.curation_context().await;
        let (index, _) = self.skill_index_or_cached(Err("cache only".into())).await;
        merge_skill_list(local, index, &store, &filter)
    }
}

/// Local skills overlaid by the released cloud index: withdrawn revisions and
/// ids are removed, and a released copy replaces a local one with its id.
#[cfg(feature = "model-api")]
fn merge_skill_list(
    local: Vec<crate::plugins::agent_skills::AgentSkillSummary>,
    index: Result<crate::plugins::agent_skill_cloud::SkillIndex, String>,
    store: &crate::plugins::curation::CurationReleaseStore,
    filter: &crate::plugins::agent_skills::AgentSkillSearch,
) -> Vec<crate::plugins::agent_skills::AgentSkillSummary> {
    let mut by_id = local
        .into_iter()
        .map(|s| (s.id.clone(), s))
        .collect::<std::collections::BTreeMap<_, _>>();
    by_id.retain(|id, _| !store.skill_fallback_blocked(id.as_str()));
    if let Ok(mut index) = index {
        index.skills.retain(|entry| {
            !store.revision_withdrawn(&format!("skill:{}", entry.skill.id), &entry.content_hash)
        });
        for id in &index.withdrawn_skill_ids {
            by_id.remove(id);
        }
        for skill in index.filter(filter) {
            by_id.insert(skill.id.clone(), skill);
        }
    }
    by_id.into_values().collect()
}

/// Process-wide frozen tool catalog: the sanitized router plus one frozen,
/// sorted, sanitized tool list per capability profile. Built once; server
/// instances clone the (cheap, `Arc`-backed) router and share the lists.
#[cfg(feature = "model-api")]
pub(super) struct ProfileToolCatalog {
    pub(super) router: ToolRouter<ModelApiServer>,
    lists: [std::sync::Arc<Vec<Tool>>; CapabilityProfile::ALL.len()],
}

#[cfg(feature = "model-api")]
impl ProfileToolCatalog {
    /// The frozen tool list advertised under `profile`.
    pub(super) fn tools_for(&self, profile: CapabilityProfile) -> &std::sync::Arc<Vec<Tool>> {
        &self.lists[profile.index()]
    }
}

#[cfg(feature = "model-api")]
/// Size up to which an MCP client keeps a tool result inline.
pub(super) const MAX_RESULT_SIZE_CHARS: u64 = 400_000;

pub(super) fn profile_tool_catalog() -> &'static ProfileToolCatalog {
    static CATALOG: std::sync::OnceLock<ProfileToolCatalog> = std::sync::OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut router = ModelApiServer::tool_router();
        // Sanitize every tool's input schema so the catalog is valid for
        // strict MCP clients (Claude Code / the Anthropic tool API). schemars
        // renders `serde_json::Value` fields as boolean (`true`) or type-less
        // schemas, and a single such schema makes strict clients silently drop
        // the ENTIRE server's tool list. We ensure the top level is
        // `type: object` and rewrite boolean JSON-Schema nodes into their
        // object equivalents.
        for route in router.map.values_mut() {
            let schema = std::sync::Arc::make_mut(&mut route.attr.input_schema);
            sanitize_tool_input_schema(schema);
            // Agents may have MCP and no file tools; a client that spills a
            // large result to a local file leaves them unable to read it.
            let mut meta = route.attr.meta.take().unwrap_or_default();
            meta.0.insert(
                "anthropic/maxResultSizeChars".into(),
                serde_json::Value::from(MAX_RESULT_SIZE_CHARS),
            );
            route.attr.meta = Some(meta);
        }
        let all = router.list_all();
        let lists = CapabilityProfile::ALL.map(|profile| {
            std::sync::Arc::new(
                all.iter()
                    .filter(|tool| profile_allows(profile, tool.name.as_ref()))
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        });
        ProfileToolCatalog { router, lists }
    })
}

/// Ensure a tool's top-level input schema is a valid `type: object` schema and
/// that no nested JSON-Schema node is a bare boolean (which strict MCP clients
/// reject). Operates in place on the rmcp `JsonObject` (a `serde_json::Map`).
#[cfg(feature = "model-api")]
fn sanitize_tool_input_schema(schema: &mut serde_json::Map<String, serde_json::Value>) {
    schema
        .entry("type")
        .or_insert_with(|| serde_json::Value::String("object".to_string()));
    let mut wrapper = serde_json::Value::Object(std::mem::take(schema));
    sanitize_schema_node(&mut wrapper);
    if let serde_json::Value::Object(map) = wrapper {
        *schema = map;
    }
}

/// Recursively rewrite boolean JSON-Schema nodes (`true`/`false`) into object
/// schemas, recursing only into positions that actually hold subschemas so
/// non-schema data (enum/const/required/default) is never touched.
#[cfg(feature = "model-api")]
fn sanitize_schema_node(node: &mut serde_json::Value) {
    match node {
        serde_json::Value::Bool(allowed) => {
            let mut map = serde_json::Map::new();
            if !*allowed {
                map.insert(
                    "not".to_string(),
                    serde_json::Value::Object(serde_json::Map::new()),
                );
            }
            *node = serde_json::Value::Object(map);
        }
        serde_json::Value::Object(map) => {
            for key in ["properties", "$defs", "definitions"] {
                if let Some(serde_json::Value::Object(children)) = map.get_mut(key) {
                    for child in children.values_mut() {
                        sanitize_schema_node(child);
                    }
                }
            }
            for key in [
                "additionalProperties",
                "not",
                "contains",
                "propertyNames",
                "if",
                "then",
                "else",
            ] {
                if let Some(child) = map.get_mut(key) {
                    sanitize_schema_node(child);
                }
            }
            if let Some(items) = map.get_mut("items") {
                match items {
                    serde_json::Value::Array(arr) => {
                        for child in arr.iter_mut() {
                            sanitize_schema_node(child);
                        }
                    }
                    other => sanitize_schema_node(other),
                }
            }
            for key in ["allOf", "anyOf", "oneOf", "prefixItems"] {
                if let Some(serde_json::Value::Array(arr)) = map.get_mut(key) {
                    for child in arr.iter_mut() {
                        sanitize_schema_node(child);
                    }
                }
            }
        }
        _ => {}
    }
}

#[cfg(feature = "model-api")]
tokio::task_local! { static REQUEST_ACCESS: (bool, bool); }

#[cfg(feature = "model-api")]
impl ModelApiServer {
    #[cfg(target_arch = "wasm32")]
    pub(super) fn for_browser(sender: ModelApiRequestSender) -> Self {
        let mut server = Self::new(sender);
        server.transport_security = ModelApiTransportSecurity::BrowserAttachedRelay;
        server
    }

    pub(super) fn new(sender: ModelApiRequestSender) -> Self {
        Self {
            sender,
            tool_router: profile_tool_catalog().router.clone(),
            profile_state: SessionProfileState::new(default_profile_from_env()),
            guidance_state: GuidanceSessionStore::default(),
            guidance_delivery: GuidanceDeliveryStore::default(),
            transport_security: ModelApiTransportSecurity::LocalStdio,
            document_execution: false,
            candidate_only: false,
        }
    }

    /// Build a server bound to an existing session profile state. The HTTP
    /// transport creates one state for each initialized MCP session.
    #[cfg(test)]
    pub(super) fn with_profile_state(
        sender: ModelApiRequestSender,
        profile_state: SessionProfileState,
    ) -> Self {
        Self {
            sender,
            tool_router: profile_tool_catalog().router.clone(),
            profile_state,
            guidance_state: GuidanceSessionStore::default(),
            guidance_delivery: GuidanceDeliveryStore::default(),
            transport_security: ModelApiTransportSecurity::LocalStdio,
            document_execution: false,
            candidate_only: false,
        }
    }

    pub(super) fn with_authenticated_http_profile_state(
        sender: ModelApiRequestSender,
        profile_state: SessionProfileState,
    ) -> Self {
        Self {
            sender,
            tool_router: profile_tool_catalog().router.clone(),
            profile_state,
            guidance_state: GuidanceSessionStore::default(),
            guidance_delivery: GuidanceDeliveryStore::default(),
            transport_security: ModelApiTransportSecurity::InstanceBearerHttp,
            document_execution: false,
            candidate_only: false,
        }
    }

    /// Native MCP and the peerless browser adapter must enforce the same admission
    /// and observe exactly the same successful calls. The authored-base guard
    /// remains scoped to the actual dispatch to avoid races with native gestures.
    async fn dispatch_checked(
        &self,
        name: &str,
        observed: Option<serde_json::Map<String, Value>>,
        call: impl std::future::Future<Output = Result<CallToolResult, McpError>>,
    ) -> Result<CallToolResult, McpError> {
        self.tool_call_allowed(name)?;
        self.guidance_call_allowed(name)?;
        use super::profiles::{tool_category, ToolCategory};
        let read = matches!(
            tool_category(name),
            ToolCategory::SessionContract | ToolCategory::Inspection | ToolCategory::Validation
        ) || matches!(
            name,
            "load_project"
                | "open_project"
                | "list_commands"
                | "invoke_command"
                | "set_selection"
                | "get_world_aabb"
                | "set_camera"
                | "get_document_properties"
                | "definition.get"
                | "definition.list"
                | "definition.library.list"
                | "definition.library.get"
                | "occurrence.explain"
                | "get_camera"
                | "frame_entities"
                | "frame_model"
                | "get_render_settings"
                | "get_perf_stats"
                | "list_entities"
        );
        let result = REQUEST_ACCESS
            .scope((tool_requires_authored_base(name), !read), call)
            .await?;
        if result.is_error != Some(true) && name != "get_guidance_card" {
            self.guidance_state.observe_success(name, observed.as_ref());
        }
        Ok(result)
    }

    /// Gate for incoming tool calls: a tool outside the active profile is
    /// rejected with a structured error naming the profiles that contain it,
    /// so the absence is obvious instead of silently shrunk. Unknown tools
    /// fall through to the router's own "tool not found" error.
    pub(super) fn tool_call_allowed(&self, tool_name: &str) -> Result<(), McpError> {
        if self.candidate_only {
            return if CANDIDATE_RUNTIME_TOOLS.contains(&tool_name) {
                Ok(())
            } else {
                Err(McpError::invalid_params(
                    "This credential permits isolated candidate evaluation only",
                    None,
                ))
            };
        }
        let profile = self.profile_state.get();
        if profile_allows(profile, tool_name) || !profile_tool_catalog().router.has_route(tool_name)
        {
            return Ok(());
        }
        let profiles = profiles_containing(tool_name);
        let profiles = if profiles.is_empty() {
            "full".to_string()
        } else {
            format!("{}, full", profiles.join(", "))
        };
        Err(McpError::invalid_params(
            format!(
                "tool '{tool_name}' exists but is outside the active capability profile \
                 '{}'; it is available in profiles: {profiles}. Call set_session_profile \
                 (e.g. {{\"profile\":\"full\"}}) to switch, then retry.",
                profile.name()
            ),
            None,
        ))
    }

    /// Once an agent negotiates a live guidance session, enforce its required
    /// bootstrap before model mutation. Legacy non-negotiating clients remain
    /// compatible; the generated onboarding path always negotiates first.
    pub(super) fn guidance_call_allowed(&self, tool_name: &str) -> Result<(), McpError> {
        let Some(block) = self.guidance_state.router_preflight(tool_name) else {
            return Ok(());
        };
        Err(McpError::invalid_params(
            block.reason.clone(),
            serde_json::to_value(block).ok(),
        ))
    }

    /// Single round-trip to the app world: build a request variant around a
    /// fresh oneshot sender, post it, and await the reply. Every `request_*`
    /// wrapper funnels through here so channel-failure handling lives in one
    /// place.
    async fn round_trip<T>(
        &self,
        build: impl FnOnce(oneshot::Sender<T>) -> ModelApiRequest,
    ) -> Result<T, String> {
        let (response, receiver) = oneshot::channel();
        let mut request = build(response);
        let (needs_base, needs_edit) = REQUEST_ACCESS
            .try_with(|value| *value)
            .unwrap_or((false, false));
        let guard_receiver = if needs_base || needs_edit {
            let (response, receiver) = oneshot::channel();
            request = ModelApiRequest::Guarded {
                needs_base,
                needs_edit,
                request: Box::new(request),
                response,
            };
            Some(receiver)
        } else {
            None
        };
        self.sender
            .send(request)
            .map_err(|_| "model API request channel closed".to_string())?;
        if let Some(receiver) = guard_receiver {
            self.receive_with_wake(receiver).await??;
        }
        self.receive_with_wake(receiver).await
    }

    async fn receive_with_wake<T>(&self, mut receiver: oneshot::Receiver<T>) -> Result<T, String> {
        #[cfg(target_arch = "wasm32")]
        return receiver
            .await
            .map_err(|_| "model API response channel closed".to_string());
        #[cfg(not(target_arch = "wasm32"))]
        loop {
            tokio::select! {
                result = &mut receiver => {
                    return result.map_err(|_| "model API response channel closed".to_string());
                }
                _ = sleep(Duration::from_millis(100)) => {
                    // A request normally needs one Bevy update. In an
                    // unfocused desktop app Winit can return to low-power mode
                    // before that update services the channel, making ordinary
                    // inspection calls appear to hang for tens of seconds.
                    // Keep waking until this request's oneshot response arrives.
                    self.sender.wake();
                }
            }
        }
    }

    /// Shared body for MCP tools that serialize their typed params and route
    /// them through a registered command: serialize -> invoke -> JSON result.
    async fn typed_command_tool<P: serde::Serialize>(
        &self,
        command_id: &str,
        params: P,
    ) -> Result<CallToolResult, McpError> {
        let parameters = serde_json::to_value(params)
            .map_err(|error| McpError::invalid_params(error.to_string(), None))?;
        let result = self
            .request_invoke_command(command_id.to_string(), parameters)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    async fn request_get_instance_info(&self) -> Result<InstanceInfo, String> {
        self.round_trip(ModelApiRequest::GetInstanceInfo).await
    }

    async fn request_list_entities(&self) -> Result<Vec<EntityEntry>, String> {
        self.round_trip(ModelApiRequest::ListEntities).await
    }

    async fn request_get_entity(
        &self,
        element_id: u64,
    ) -> Result<Option<serde_json::Value>, String> {
        self.round_trip(|response| ModelApiRequest::GetEntity {
            element_id,
            response,
        })
        .await
    }

    async fn request_explain_design(
        &self,
        element_id: u64,
    ) -> ApiResult<crate::plugins::design_explanation::DesignExplanation> {
        self.round_trip(|response| ModelApiRequest::ExplainDesign {
            element_id,
            response,
        })
        .await?
    }

    async fn request_get_entity_details(
        &self,
        element_id: u64,
    ) -> Result<Option<EntityDetails>, String> {
        self.round_trip(|response| ModelApiRequest::GetEntityDetails {
            element_id,
            response,
        })
        .await
    }

    async fn request_get_entities_details(
        &self,
        element_ids: Vec<u64>,
    ) -> Result<EntitiesDetailsResponse, String> {
        self.round_trip(|response| ModelApiRequest::GetEntitiesDetails {
            element_ids,
            response,
        })
        .await
    }

    async fn request_model_summary(&self) -> Result<ModelSummary, String> {
        self.round_trip(ModelApiRequest::ModelSummary).await
    }

    async fn request_outline_tree(&self) -> Result<Value, String> {
        self.round_trip(ModelApiRequest::OutlineTree).await
    }

    async fn request_list_importers(&self) -> Result<Vec<ImporterDescriptor>, String> {
        self.round_trip(ModelApiRequest::ListImporters).await
    }

    async fn request_create_entity(&self, json: Value) -> ApiResult<u64> {
        self.round_trip(|response| ModelApiRequest::CreateEntity { json, response })
            .await?
    }

    async fn request_import_file(
        &self,
        path: String,
        format_hint: Option<String>,
    ) -> ApiResult<Vec<u64>> {
        self.round_trip(|response| ModelApiRequest::ImportFile {
            path,
            format_hint,
            response,
        })
        .await?
    }

    async fn request_accept_semantic_shadow_candidate(
        &self,
        request: AcceptSemanticShadowCandidateRequest,
    ) -> ApiResult<EntityDetails> {
        self.round_trip(|response| ModelApiRequest::AcceptSemanticShadowCandidate {
            request,
            response,
        })
        .await?
    }

    async fn request_list_handles(&self, element_id: u64) -> ApiResult<Vec<HandleInfo>> {
        self.round_trip(|response| ModelApiRequest::ListHandles {
            element_id,
            response,
        })
        .await?
    }

    async fn request_bim_property_set_get(
        &self,
        element_id: u64,
        set_name: String,
        property_name: String,
    ) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::BimPropertySetGet {
            element_id,
            set_name,
            property_name,
            response,
        })
        .await?
    }

    async fn request_bim_property_set_set(
        &self,
        element_id: u64,
        definition_id: String,
        set_name: String,
        property_name: String,
        value: Value,
    ) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::BimPropertySetSet {
            element_id,
            definition_id,
            set_name,
            property_name,
            value,
            response,
        })
        .await?
    }

    async fn request_bim_exchange_identity_assign(
        &self,
        element_id: u64,
        system: String,
        exchange_id: String,
    ) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::BimExchangeIdentityAssign {
            element_id,
            system,
            exchange_id,
            response,
        })
        .await?
    }

    async fn request_bim_exchange_identity_get(
        &self,
        element_id: u64,
        system: String,
    ) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::BimExchangeIdentityGet {
            element_id,
            system,
            response,
        })
        .await?
    }

    async fn request_bim_exchange_identity_list(&self, element_id: u64) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::BimExchangeIdentityList {
            element_id,
            response,
        })
        .await?
    }

    async fn request_bim_void_declare_for_definition(
        &self,
        definition_id: String,
        declaration: Value,
    ) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::BimVoidDeclareForDefinition {
            definition_id,
            declaration,
            response,
        })
        .await?
    }

    async fn request_bim_void_plan_placement(
        &self,
        filling_definition: String,
        host_element_id: u64,
        filling_element_id: u64,
    ) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::BimVoidPlanPlacement {
            filling_definition,
            host_element_id,
            filling_element_id,
            response,
        })
        .await?
    }

    async fn request_bim_spatial_assign(
        &self,
        child_element_id: u64,
        container_element_id: u64,
        container_kind: String,
    ) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::BimSpatialAssign {
            child_element_id,
            container_element_id,
            container_kind,
            response,
        })
        .await?
    }

    async fn request_bim_spatial_list_kind_registry(&self) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::BimSpatialListKindRegistry { response })
            .await?
    }

    async fn request_get_document_properties(&self) -> Result<serde_json::Value, String> {
        self.round_trip(ModelApiRequest::GetDocumentProperties)
            .await
    }

    async fn request_set_document_properties(
        &self,
        partial: serde_json::Value,
    ) -> ApiResult<serde_json::Value> {
        self.round_trip(|response| ModelApiRequest::SetDocumentProperties { partial, response })
            .await?
    }

    async fn request_list_toolbars(&self) -> Result<Vec<ToolbarDetails>, String> {
        self.round_trip(ModelApiRequest::ListToolbars).await
    }

    async fn request_set_toolbar_layout(
        &self,
        updates: Vec<ToolbarLayoutUpdate>,
    ) -> ApiResult<Vec<ToolbarDetails>> {
        self.round_trip(|response| ModelApiRequest::SetToolbarLayout { updates, response })
            .await?
    }

    async fn request_list_commands(&self) -> Result<Value, String> {
        self.round_trip(ModelApiRequest::ListCommands).await
    }

    async fn request_invoke_command(
        &self,
        command_id: String,
        parameters: Value,
    ) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::InvokeCommand {
            command_id,
            parameters,
            response,
        })
        .await?
    }

    async fn request_prepare_site_surface(
        &self,
        request: PrepareSiteSurfaceRequest,
    ) -> ApiResult<crate::plugins::command_registry::CommandResult> {
        self.round_trip(|response| ModelApiRequest::PrepareSiteSurface { request, response })
            .await?
    }

    async fn request_terrain_cut_fill_analysis(
        &self,
        request: TerrainCutFillAnalysisRequest,
    ) -> ApiResult<crate::plugins::command_registry::CommandResult> {
        self.round_trip(|response| ModelApiRequest::TerrainCutFillAnalysis { request, response })
            .await?
    }

    async fn request_terrain_elevation_at(
        &self,
        request: TerrainElevationAtRequest,
    ) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::TerrainElevationAt { request, response })
            .await?
    }

    async fn request_get_editing_context(&self) -> Result<EditingContextInfo, String> {
        self.round_trip(ModelApiRequest::GetEditingContext).await
    }

    async fn request_enter_group(&self, element_id: u64) -> ApiResult<EditingContextInfo> {
        self.round_trip(|response| ModelApiRequest::EnterGroup {
            element_id,
            response,
        })
        .await?
    }

    async fn request_exit_group(&self) -> ApiResult<EditingContextInfo> {
        self.round_trip(ModelApiRequest::ExitGroup).await?
    }

    async fn request_list_group_members(
        &self,
        element_id: u64,
    ) -> ApiResult<Vec<GroupMemberEntry>> {
        self.round_trip(|response| ModelApiRequest::ListGroupMembers {
            element_id,
            response,
        })
        .await?
    }

    // --- Layer Management ---

    async fn request_list_layers(&self) -> Result<Vec<LayerInfo>, String> {
        self.round_trip(ModelApiRequest::ListLayers).await
    }

    async fn request_set_layer_visibility(
        &self,
        name: String,
        visible: bool,
    ) -> ApiResult<Vec<LayerInfo>> {
        self.round_trip(|response| ModelApiRequest::SetLayerVisibility {
            name,
            visible,
            response,
        })
        .await?
    }

    async fn request_set_layer_locked(
        &self,
        name: String,
        locked: bool,
    ) -> ApiResult<Vec<LayerInfo>> {
        self.round_trip(|response| ModelApiRequest::SetLayerLocked {
            name,
            locked,
            response,
        })
        .await?
    }

    async fn request_assign_layer(
        &self,
        element_id: u64,
        layer_name: String,
    ) -> ApiResult<Vec<LayerInfo>> {
        self.round_trip(|response| ModelApiRequest::AssignLayer {
            element_id,
            layer_name,
            response,
        })
        .await?
    }

    async fn request_create_layer(&self, name: String) -> ApiResult<Vec<LayerInfo>> {
        self.round_trip(|response| ModelApiRequest::CreateLayer { name, response })
            .await?
    }

    async fn request_rename_layer(
        &self,
        old_name: String,
        new_name: String,
    ) -> ApiResult<Vec<LayerInfo>> {
        self.round_trip(|response| ModelApiRequest::RenameLayer {
            old_name,
            new_name,
            response,
        })
        .await?
    }

    async fn request_delete_layer(&self, name: String) -> ApiResult<Vec<LayerInfo>> {
        self.round_trip(|response| ModelApiRequest::DeleteLayer { name, response })
            .await?
    }

    async fn request_dependency_graph(&self) -> Result<Value, String> {
        self.round_trip(ModelApiRequest::DependencyGraph).await
    }

    async fn request_entity_dependencies(&self, element_id: u64) -> Result<Value, String> {
        self.round_trip(|response| ModelApiRequest::EntityDependencies {
            element_id,
            response,
        })
        .await
    }

    // --- Named Views ---

    async fn request_view_list(&self) -> Result<Vec<NamedViewInfo>, String> {
        self.round_trip(ModelApiRequest::ViewList).await
    }

    async fn request_view_save(
        &self,
        name: String,
        description: Option<String>,
        camera_params: Option<CameraParams>,
    ) -> ApiResult<NamedViewInfo> {
        self.round_trip(|response| ModelApiRequest::ViewSave {
            name,
            description,
            camera_params,
            response,
        })
        .await?
    }

    async fn request_view_restore(&self, name: String) -> ApiResult<NamedViewInfo> {
        self.round_trip(|response| ModelApiRequest::ViewRestore { name, response })
            .await?
    }

    async fn request_view_update(
        &self,
        name: String,
        new_name: Option<String>,
        description: Option<String>,
        camera_params: Option<CameraParams>,
    ) -> ApiResult<NamedViewInfo> {
        self.round_trip(|response| ModelApiRequest::ViewUpdate {
            name,
            new_name,
            description,
            camera_params,
            response,
        })
        .await?
    }

    async fn request_view_delete(&self, name: String) -> ApiResult<()> {
        self.round_trip(|response| ModelApiRequest::ViewDelete { name, response })
            .await?
    }

    // --- Clipping Planes ---

    async fn request_clip_plane_create(
        &self,
        name: String,
        origin: [f32; 3],
        normal: [f32; 3],
        active: bool,
    ) -> ApiResult<u64> {
        self.round_trip(|response| ModelApiRequest::ClipPlaneCreate {
            name,
            origin,
            normal,
            active,
            response,
        })
        .await?
    }

    async fn request_clip_plane_update(
        &self,
        element_id: u64,
        name: Option<String>,
        origin: Option<[f32; 3]>,
        normal: Option<[f32; 3]>,
        active: Option<bool>,
    ) -> ApiResult<ClipPlaneInfo> {
        self.round_trip(|response| ModelApiRequest::ClipPlaneUpdate {
            element_id,
            name,
            origin,
            normal,
            active,
            response,
        })
        .await?
    }

    async fn request_clip_plane_list(&self) -> Result<Vec<ClipPlaneInfo>, String> {
        self.round_trip(ModelApiRequest::ClipPlaneList).await
    }

    async fn request_clip_plane_toggle(
        &self,
        element_id: u64,
        active: bool,
    ) -> ApiResult<ClipPlaneInfo> {
        self.round_trip(|response| ModelApiRequest::ClipPlaneToggle {
            element_id,
            active,
            response,
        })
        .await?
    }

    // --- Materials ---

    async fn request_list_materials(&self) -> Result<Vec<MaterialInfo>, String> {
        self.round_trip(ModelApiRequest::ListMaterials).await
    }

    async fn request_get_material(&self, id: String) -> ApiResult<MaterialInfo> {
        self.round_trip(|response| ModelApiRequest::GetMaterial { id, response })
            .await?
    }

    async fn request_create_material(
        &self,
        request: CreateMaterialRequest,
    ) -> ApiResult<MaterialInfo> {
        self.round_trip(|response| ModelApiRequest::CreateMaterial { request, response })
            .await?
    }

    async fn request_update_material(
        &self,
        id: String,
        request: CreateMaterialRequest,
    ) -> ApiResult<MaterialInfo> {
        self.round_trip(|response| ModelApiRequest::UpdateMaterial {
            id,
            request,
            response,
        })
        .await?
    }

    async fn request_delete_material(&self, id: String) -> ApiResult<String> {
        self.round_trip(|response| ModelApiRequest::DeleteMaterial { id, response })
            .await?
    }

    async fn request_apply_material(&self, request: ApplyMaterialRequest) -> ApiResult<Vec<u64>> {
        self.round_trip(|response| ModelApiRequest::ApplyMaterial { request, response })
            .await?
    }

    async fn request_assign_material(
        &self,
        request: AssignMaterialRequest,
    ) -> ApiResult<AssignMaterialResponse> {
        self.round_trip(|response| ModelApiRequest::AssignMaterial { request, response })
            .await?
    }

    async fn request_remove_material(&self, element_ids: Vec<u64>) -> ApiResult<Vec<u64>> {
        self.round_trip(|response| ModelApiRequest::RemoveMaterial {
            element_ids,
            response,
        })
        .await?
    }

    async fn request_get_material_assignment(
        &self,
        element_id: u64,
    ) -> ApiResult<EntityMaterialAssignmentInfo> {
        self.round_trip(|response| ModelApiRequest::GetMaterialAssignment {
            element_id,
            response,
        })
        .await?
    }

    async fn request_set_material_assignment(
        &self,
        request: SetMaterialAssignmentRequest,
    ) -> ApiResult<Vec<EntityMaterialAssignmentInfo>> {
        self.round_trip(|response| ModelApiRequest::SetMaterialAssignment { request, response })
            .await?
    }

    async fn request_get_texture_mapping(
        &self,
        request: GetTextureMappingRequest,
    ) -> ApiResult<TextureMappingInfo> {
        self.round_trip(|response| ModelApiRequest::GetTextureMapping { request, response })
            .await?
    }

    async fn request_update_texture_mapping(
        &self,
        request: UpdateTextureMappingRequest,
    ) -> ApiResult<TextureMappingInfo> {
        self.round_trip(|response| ModelApiRequest::UpdateTextureMapping { request, response })
            .await?
    }

    async fn request_reset_texture_mapping(
        &self,
        request: ResetTextureMappingRequest,
    ) -> ApiResult<TextureMappingInfo> {
        self.round_trip(|response| ModelApiRequest::ResetTextureMapping { request, response })
            .await?
    }

    async fn request_bim_material_assign_layered(
        &self,
        request: BimMaterialAssignLayeredRequest,
    ) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::BimMaterialAssignLayered { request, response })
            .await?
    }

    async fn request_bim_material_assign_constituents(
        &self,
        request: BimMaterialAssignConstituentsRequest,
    ) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::BimMaterialAssignConstituents {
            request,
            response,
        })
        .await?
    }

    async fn request_bim_material_get_effective(
        &self,
        request: BimMaterialGetEffectiveRequest,
    ) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::BimMaterialGetEffective { request, response })
            .await?
    }

    async fn request_quantity_set(&self, request: QuantitySetRequest) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::QuantitySet { request, response })
            .await?
    }

    async fn request_quantity_get(&self, request: QuantityGetRequest) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::QuantityGet { request, response })
            .await?
    }

    async fn request_quantity_list_provenance(
        &self,
        request: QuantityListProvenanceRequest,
    ) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::QuantityListProvenance { request, response })
            .await?
    }

    async fn request_quantity_check_invariants(
        &self,
        request: QuantityCheckInvariantsRequest,
    ) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::QuantityCheckInvariants { request, response })
            .await?
    }

    async fn request_list_material_specs(
        &self,
        filter: ListMaterialSpecsFilter,
    ) -> ApiResult<Vec<MaterialSpecInfo>> {
        self.round_trip(|response| ModelApiRequest::ListMaterialSpecs { filter, response })
            .await?
    }

    async fn request_get_material_spec(&self, asset_id: String) -> ApiResult<MaterialSpecInfo> {
        self.round_trip(|response| ModelApiRequest::GetMaterialSpec { asset_id, response })
            .await?
    }

    async fn request_create_material_spec(
        &self,
        request: DraftMaterialSpecRequest,
    ) -> ApiResult<MaterialSpecInfo> {
        self.round_trip(|response| ModelApiRequest::CreateMaterialSpec { request, response })
            .await?
    }

    async fn request_update_material_spec(
        &self,
        asset_id: String,
        body: MaterialSpecBody,
        rationale: Option<String>,
    ) -> ApiResult<MaterialSpecInfo> {
        self.round_trip(|response| ModelApiRequest::UpdateMaterialSpec {
            asset_id,
            body,
            rationale,
            response,
        })
        .await?
    }

    async fn request_save_material_spec(
        &self,
        asset_id: String,
        scope: String,
    ) -> ApiResult<MaterialSpecInfo> {
        self.round_trip(|response| ModelApiRequest::SaveMaterialSpec {
            asset_id,
            scope,
            response,
        })
        .await?
    }

    async fn request_publish_material_spec(&self, asset_id: String) -> ApiResult<MaterialSpecInfo> {
        self.round_trip(|response| ModelApiRequest::PublishMaterialSpec { asset_id, response })
            .await?
    }

    async fn request_delete_material_spec(&self, asset_id: String) -> ApiResult<String> {
        self.round_trip(|response| ModelApiRequest::DeleteMaterialSpec { asset_id, response })
            .await?
    }

    async fn request_get_lighting_scene(&self) -> Result<LightingSceneInfo, String> {
        self.round_trip(ModelApiRequest::GetLightingScene).await
    }

    async fn request_list_lights(&self) -> Result<Vec<SceneLightInfo>, String> {
        self.round_trip(ModelApiRequest::ListLights).await
    }

    async fn request_create_light(&self, request: CreateLightRequest) -> ApiResult<SceneLightInfo> {
        self.round_trip(|response| ModelApiRequest::CreateLight { request, response })
            .await?
    }

    async fn request_update_light(&self, request: UpdateLightRequest) -> ApiResult<SceneLightInfo> {
        self.round_trip(|response| ModelApiRequest::UpdateLight { request, response })
            .await?
    }

    async fn request_delete_light(&self, element_id: u64) -> ApiResult<usize> {
        self.round_trip(|response| ModelApiRequest::DeleteLight {
            element_id,
            response,
        })
        .await?
    }

    async fn request_set_ambient_light(
        &self,
        request: AmbientLightUpdateRequest,
    ) -> ApiResult<AmbientLightInfo> {
        self.round_trip(|response| ModelApiRequest::SetAmbientLight { request, response })
            .await?
    }

    async fn request_restore_default_light_rig(&self) -> ApiResult<Vec<SceneLightInfo>> {
        self.round_trip(|response| ModelApiRequest::RestoreDefaultLightRig { response })
            .await?
    }

    async fn request_get_render_settings(&self) -> Result<RenderSettingsInfo, String> {
        self.round_trip(ModelApiRequest::GetRenderSettings).await
    }

    async fn request_get_perf_stats(&self) -> Result<PerfStatsInfo, String> {
        self.round_trip(ModelApiRequest::GetPerfStats).await
    }

    async fn request_set_render_settings(
        &self,
        request: RenderSettingsUpdateRequest,
    ) -> ApiResult<RenderSettingsInfo> {
        self.round_trip(|response| ModelApiRequest::SetRenderSettings { request, response })
            .await?
    }

    async fn request_get_camera(&self) -> Result<CameraStateInfo, String> {
        self.round_trip(ModelApiRequest::GetCamera).await
    }

    async fn request_set_camera(&self, params: CameraParams) -> ApiResult<CameraStateInfo> {
        self.round_trip(|response| ModelApiRequest::SetCamera { params, response })
            .await?
    }

    // --- Selection ---

    async fn request_get_selection(&self) -> Result<Vec<u64>, String> {
        self.round_trip(ModelApiRequest::GetSelection).await
    }

    async fn request_set_selection(&self, element_ids: Vec<u64>) -> ApiResult<Vec<u64>> {
        self.round_trip(|response| ModelApiRequest::SetSelection {
            element_ids,
            response,
        })
        .await?
    }

    async fn request_list_subobjects(
        &self,
        element_id: u64,
    ) -> ApiResult<Vec<SelectableSubobjectInfo>> {
        self.round_trip(|response| ModelApiRequest::ListSubobjects {
            element_id,
            response,
        })
        .await?
    }

    async fn request_get_subobject_selection(&self) -> Result<Vec<SelectableSubobjectRef>, String> {
        self.round_trip(|response| ModelApiRequest::GetSubobjectSelection { response })
            .await
    }

    async fn request_set_subobject_selection(
        &self,
        refs: Vec<SelectableSubobjectRef>,
    ) -> ApiResult<Vec<SelectableSubobjectRef>> {
        self.round_trip(|response| ModelApiRequest::SetSubobjectSelection { refs, response })
            .await?
    }

    async fn request_expand_subobject_selection(
        &self,
        reference: SelectableSubobjectRef,
        mode: String,
    ) -> ApiResult<Vec<SelectableSubobjectRef>> {
        self.round_trip(|response| ModelApiRequest::ExpandSubobjectSelection {
            reference,
            mode,
            response,
        })
        .await?
    }

    async fn request_apply_subobject_edit(
        &self,
        reference: SelectableSubobjectRef,
        operation: String,
        parameters: Value,
    ) -> ApiResult<SubobjectEditResult> {
        self.round_trip(|response| ModelApiRequest::ApplySubobjectEdit {
            reference,
            operation,
            parameters,
            response,
        })
        .await?
    }

    async fn request_ux_observe(&self) -> ApiResult<crate::plugins::ux_harness::UxHarnessSnapshot> {
        self.round_trip(|response| ModelApiRequest::UxObserve { response })
            .await?
    }

    async fn request_ux_move_pointer(
        &self,
        request: crate::plugins::ux_harness::UxPointerMoveRequest,
    ) -> ApiResult<crate::plugins::ux_harness::UxInputResult> {
        self.round_trip(|response| ModelApiRequest::UxMovePointer { request, response })
            .await?
    }

    async fn request_ux_click(
        &self,
        request: crate::plugins::ux_harness::UxClickRequest,
    ) -> ApiResult<crate::plugins::ux_harness::UxInputResult> {
        self.round_trip(|response| ModelApiRequest::UxClick { request, response })
            .await?
    }

    async fn request_ux_double_click(
        &self,
        request: crate::plugins::ux_harness::UxMultiClickRequest,
    ) -> ApiResult<crate::plugins::ux_harness::UxInputResult> {
        self.round_trip(|response| ModelApiRequest::UxDoubleClick { request, response })
            .await?
    }

    async fn request_ux_drag(
        &self,
        request: crate::plugins::ux_harness::UxDragRequest,
    ) -> ApiResult<crate::plugins::ux_harness::UxInputResult> {
        self.round_trip(|response| ModelApiRequest::UxDrag { request, response })
            .await?
    }

    async fn request_ux_press_key(
        &self,
        request: crate::plugins::ux_harness::UxPressKeyRequest,
    ) -> ApiResult<crate::plugins::ux_harness::UxInputResult> {
        self.round_trip(|response| ModelApiRequest::UxPressKey { request, response })
            .await?
    }

    async fn request_align_preview(
        &self,
        request: AlignRequest,
    ) -> ApiResult<Vec<SpatialPreviewEntry>> {
        self.round_trip(|response| ModelApiRequest::AlignPreview { request, response })
            .await?
    }

    async fn request_align_execute(
        &self,
        request: AlignRequest,
    ) -> ApiResult<Vec<SpatialPreviewEntry>> {
        self.round_trip(|response| ModelApiRequest::AlignExecute { request, response })
            .await?
    }

    async fn request_distribute_preview(
        &self,
        request: DistributeRequest,
    ) -> ApiResult<Vec<SpatialPreviewEntry>> {
        self.round_trip(|response| ModelApiRequest::DistributePreview { request, response })
            .await?
    }

    async fn request_distribute_execute(
        &self,
        request: DistributeRequest,
    ) -> ApiResult<Vec<SpatialPreviewEntry>> {
        self.round_trip(|response| ModelApiRequest::DistributeExecute { request, response })
            .await?
    }

    // --- Face Subdivision ---

    async fn request_split_box_face(
        &self,
        element_id: u64,
        face_id: u32,
        split_position: f32,
    ) -> ApiResult<SplitResult> {
        self.round_trip(|response| ModelApiRequest::SplitBoxFace {
            element_id,
            face_id,
            split_position,
            response,
        })
        .await?
    }

    // --- Screenshot ---

    async fn request_take_screenshot(&self, path: String, include_ui: bool) -> ApiResult<String> {
        let saved_path = self
            .round_trip(|response| ModelApiRequest::TakeScreenshot {
                path,
                include_ui,
                response,
            })
            .await??;

        #[cfg(target_arch = "wasm32")]
        {
            Ok(saved_path)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            wait_for_written_file(&saved_path, &self.sender).await?;
            if let Some(warning) =
                crate::plugins::drawing_export::screenshot_quality_warning_for_path(
                    std::path::Path::new(&saved_path),
                )?
            {
                return Err(format!(
                    "Screenshot '{saved_path}' is not valid visual evidence: {warning}"
                ));
            }
            Ok(saved_path)
        }
    }

    async fn request_export_drawing(&self, path: String) -> ApiResult<(String, Option<Value>)> {
        let saved_path = self
            .round_trip(|response| ModelApiRequest::ExportDrawing { path, response })
            .await??;

        #[cfg(not(target_arch = "wasm32"))]
        wait_for_written_file(&saved_path, &self.sender).await?;
        let receipt = self.request_drawing_export_receipt(&saved_path).await;
        Ok((saved_path, receipt))
    }

    /// Receipt of an export that finished writing. Browser exports (data URLs)
    /// have no file and no receipt.
    async fn request_drawing_export_receipt(&self, saved_path: &str) -> Option<Value> {
        if saved_path.starts_with("data:") {
            return None;
        }
        let path = saved_path.to_string();
        self.round_trip(|response| ModelApiRequest::DrawingExportReceipt { path, response })
            .await
            .ok()?
            .ok()?
    }

    async fn request_export_drafting_sheet(
        &self,
        path: String,
        scale_denominator: Option<f32>,
    ) -> ApiResult<(String, Option<Value>)> {
        let saved_path = self
            .round_trip(|response| ModelApiRequest::ExportDraftingSheet {
                path,
                scale_denominator,
                response,
            })
            .await??;

        #[cfg(not(target_arch = "wasm32"))]
        wait_for_written_file(&saved_path, &self.sender).await?;
        let receipt = self.request_drawing_export_receipt(&saved_path).await;
        Ok((saved_path, receipt))
    }

    async fn request_place_sheet_dimension(
        &self,
        request: PlaceSheetDimensionRequest,
    ) -> ApiResult<u64> {
        self.round_trip(|response| ModelApiRequest::PlaceSheetDimension { request, response })
            .await?
    }

    async fn request_place_dimension_between_handles(
        &self,
        request: PlaceDimensionBetweenHandlesRequest,
    ) -> ApiResult<u64> {
        self.round_trip(|response| ModelApiRequest::PlaceDimensionBetweenHandles {
            request,
            response,
        })
        .await?
    }

    async fn request_save_project(&self, path: String) -> ApiResult<String> {
        self.round_trip(|response| ModelApiRequest::SaveProject { path, response })
            .await?
    }

    async fn request_frame_model(&self) -> ApiResult<BoundingBox> {
        self.round_trip(|response| ModelApiRequest::FrameModel { response })
            .await?
    }

    async fn request_get_elevation_profile(
        &self,
        direction: String,
        resolution: Option<usize>,
    ) -> ApiResult<serde_json::Value> {
        self.round_trip(|response| ModelApiRequest::GetElevationProfile {
            direction,
            resolution,
            response,
        })
        .await?
    }

    async fn request_declare_elevation_intent(
        &self,
        element_id: Option<u64>,
        label: Option<String>,
        elevations: serde_json::Value,
    ) -> ApiResult<serde_json::Value> {
        self.round_trip(|response| ModelApiRequest::DeclareElevationIntent {
            element_id,
            label,
            elevations,
            response,
        })
        .await?
    }

    async fn request_bind_elevation_intent(
        &self,
        intent_id: u64,
        element_id: u64,
    ) -> ApiResult<serde_json::Value> {
        self.round_trip(|response| ModelApiRequest::BindElevationIntent {
            intent_id,
            element_id,
            response,
        })
        .await?
    }

    async fn request_set_surface_debug_render(&self, enabled: bool) -> ApiResult<bool> {
        self.round_trip(|response| ModelApiRequest::SetSurfaceDebugRender { enabled, response })
            .await?
    }

    async fn request_frame_entities(&self, element_ids: Vec<u64>) -> ApiResult<BoundingBox> {
        self.round_trip(|response| ModelApiRequest::FrameEntities {
            element_ids,
            response,
        })
        .await?
    }

    async fn request_load_project(&self, path: String) -> ApiResult<String> {
        self.round_trip(|response| ModelApiRequest::LoadProject { path, response })
            .await?
    }

    // --- Semantic Assembly / Relation requests ---

    async fn request_resolve_domain_term(
        &self,
        request: super::concept_tools::ResolveDomainTermRequest,
    ) -> Result<super::concept_tools::ResolveDomainTermResult, String> {
        self.round_trip(|response| ModelApiRequest::ResolveDomainTerm { request, response })
            .await
    }

    async fn request_assign_concept(
        &self,
        request: super::concept_tools::AssignConceptRequest,
    ) -> ApiResult<super::concept_tools::AssignConceptResult> {
        self.round_trip(|response| ModelApiRequest::AssignConcept { request, response })
            .await?
    }

    async fn request_get_semantic_references(
        &self,
        request: super::semantic_reference_tools::GetSemanticReferencesRequest,
    ) -> ApiResult<super::semantic_reference_tools::GetSemanticReferencesResult> {
        self.round_trip(|response| ModelApiRequest::GetSemanticReferences { request, response })
            .await?
    }

    async fn request_set_semantic_references(
        &self,
        request: super::semantic_reference_tools::SetSemanticReferencesRequest,
    ) -> ApiResult<super::semantic_reference_tools::SetSemanticReferencesResult> {
        self.round_trip(|response| ModelApiRequest::SetSemanticReferences { request, response })
            .await?
    }

    async fn request_inspect_semantic_vocabularies(
        &self,
    ) -> Result<super::semantic_reference_tools::InspectSemanticVocabulariesResult, String> {
        self.round_trip(|response| ModelApiRequest::InspectSemanticVocabularies { response })
            .await
    }

    async fn request_publish_anchors(
        &self,
        request: super::concept_tools::PublishAnchorsRequest,
    ) -> ApiResult<super::concept_tools::PublishAnchorsResult> {
        self.round_trip(|response| ModelApiRequest::PublishAnchors { request, response })
            .await?
    }

    async fn request_list_vocabulary(
        &self,
        include_project_drafts: bool,
    ) -> Result<VocabularyInfo, String> {
        self.round_trip(|response| ModelApiRequest::ListVocabulary {
            include_project_drafts,
            response,
        })
        .await
    }

    async fn request_create_assembly(
        &self,
        request: CreateAssemblyRequest,
    ) -> ApiResult<CreateAssemblyResult> {
        self.round_trip(|response| ModelApiRequest::CreateAssembly { request, response })
            .await?
    }

    async fn request_add_assembly_members(
        &self,
        request: AddAssemblyMembersRequest,
    ) -> ApiResult<AddAssemblyMembersResult> {
        self.round_trip(|response| ModelApiRequest::AddAssemblyMembers { request, response })
            .await?
    }

    async fn request_preview_semantic_assembly_from_selection(
        &self,
        request: SemanticAssemblyFromSelectionPreviewRequest,
    ) -> ApiResult<SemanticAssemblyFromSelectionPreview> {
        self.round_trip(
            |response| ModelApiRequest::PreviewSemanticAssemblyFromSelection { request, response },
        )
        .await?
    }

    async fn request_create_semantic_assembly_from_selection(
        &self,
        request: CreateSemanticAssemblyFromSelectionRequest,
    ) -> ApiResult<CreateSemanticAssemblyFromSelectionResult> {
        self.round_trip(
            |response| ModelApiRequest::CreateSemanticAssemblyFromSelection { request, response },
        )
        .await?
    }

    async fn request_get_assembly(&self, element_id: u64) -> ApiResult<AssemblyDetails> {
        self.round_trip(|response| ModelApiRequest::GetAssembly {
            element_id,
            response,
        })
        .await?
    }

    async fn request_list_assemblies(&self) -> Result<Vec<AssemblyEntry>, String> {
        self.round_trip(ModelApiRequest::ListAssemblies).await
    }

    async fn request_list_levels(
        &self,
        datum: Option<u64>,
        member: Option<u64>,
    ) -> Result<Value, String> {
        self.round_trip(|response| ModelApiRequest::ListLevels {
            datum,
            member,
            response,
        })
        .await
    }

    async fn request_query_relations(
        &self,
        source: Option<u64>,
        target: Option<u64>,
        relation_type: Option<String>,
    ) -> Result<Vec<RelationEntry>, String> {
        self.round_trip(|response| ModelApiRequest::QueryRelations {
            source,
            target,
            relation_type,
            response,
        })
        .await
    }

    async fn request_list_assembly_members(
        &self,
        element_id: u64,
    ) -> ApiResult<Vec<AssemblyMemberEntry>> {
        self.round_trip(|response| ModelApiRequest::ListAssemblyMembers {
            element_id,
            response,
        })
        .await?
    }

    // --- Refinement requests (PP70) ---

    async fn request_get_refinement_state(
        &self,
        element_id: u64,
    ) -> ApiResult<RefinementStateInfo> {
        self.round_trip(|response| ModelApiRequest::GetRefinementState {
            element_id,
            response,
        })
        .await?
    }

    async fn request_get_obligations(&self, element_id: u64) -> ApiResult<Vec<ObligationInfo>> {
        self.round_trip(|response| ModelApiRequest::GetObligations {
            element_id,
            response,
        })
        .await?
    }

    async fn request_resolve_obligation(
        &self,
        request: super::request::ResolveObligationRequest,
    ) -> ApiResult<super::request::ResolveObligationResult> {
        self.round_trip(|response| ModelApiRequest::ResolveObligation { request, response })
            .await?
    }

    async fn request_get_authoring_provenance(
        &self,
        element_id: u64,
    ) -> ApiResult<AuthoringProvenanceInfo> {
        self.round_trip(|response| ModelApiRequest::GetAuthoringProvenance {
            element_id,
            response,
        })
        .await?
    }

    async fn request_get_claim_grounding(
        &self,
        element_id: u64,
        path: Option<String>,
    ) -> ApiResult<Vec<ClaimGroundingEntry>> {
        self.round_trip(|response| ModelApiRequest::GetClaimGrounding {
            element_id,
            path,
            response,
        })
        .await?
    }

    async fn request_promote_refinement(
        &self,
        element_id: u64,
        target_state: String,
        recipe_id: Option<String>,
        overrides: serde_json::Value,
    ) -> ApiResult<PromoteRefinementResult> {
        self.round_trip(|response| ModelApiRequest::PromoteRefinement {
            element_id,
            target_state,
            recipe_id,
            overrides,
            response,
        })
        .await?
    }

    async fn request_get_setting_out_contract(
        &self,
        element_id: u64,
    ) -> ApiResult<SettingOutContractInfo> {
        self.round_trip(|response| ModelApiRequest::GetSettingOutContract {
            element_id,
            response,
        })
        .await?
    }

    async fn request_set_setting_out_contract(
        &self,
        request: SetSettingOutContractRequest,
    ) -> ApiResult<SettingOutContractInfo> {
        self.round_trip(|response| ModelApiRequest::SetSettingOutContract { request, response })
            .await?
    }

    async fn request_create_refinement_goal(
        &self,
        request: CreateRefinementGoalRequest,
    ) -> ApiResult<RefinementGoalInfo> {
        self.round_trip(|response| ModelApiRequest::CreateRefinementGoal { request, response })
            .await?
    }

    async fn request_infer_refinement_goal(
        &self,
        request: crate::plugins::refinement::InferRefinementGoalRequest,
    ) -> ApiResult<RefinementGoalInfo> {
        self.round_trip(|response| ModelApiRequest::InferRefinementGoal { request, response })
            .await?
    }

    async fn request_list_refinement_goals(&self) -> Vec<RefinementGoalInfo> {
        self.round_trip(|response| ModelApiRequest::ListRefinementGoals { response })
            .await
            .unwrap_or_default()
    }

    async fn request_apply_refinement_goal(
        &self,
        goal_id: String,
    ) -> ApiResult<ApplyRefinementGoalResult> {
        self.round_trip(|response| ModelApiRequest::ApplyRefinementGoal { goal_id, response })
            .await?
    }

    async fn request_demote_refinement(
        &self,
        request: DemoteRefinementRequest,
    ) -> ApiResult<DemoteRefinementResult> {
        self.round_trip(|response| ModelApiRequest::DemoteRefinement { request, response })
            .await?
    }

    async fn request_preview_demote_refinement(
        &self,
        element_id: u64,
        target_state: String,
    ) -> ApiResult<crate::plugins::refinement::RefinementDemotionPlan> {
        self.round_trip(|response| ModelApiRequest::PreviewDemoteRefinement {
            element_id,
            target_state,
            response,
        })
        .await?
    }

    async fn request_inspect_refinement_branches(
        &self,
        element_id: u64,
    ) -> ApiResult<Vec<RefinementBranchApiInfo>> {
        self.round_trip(|response| ModelApiRequest::InspectRefinementBranches {
            element_id,
            response,
        })
        .await?
    }

    async fn request_rebase_refinement_branch(
        &self,
        request: crate::plugins::refinement::RefinementBranchRebaseRequest,
    ) -> ApiResult<RefinementBranchRebaseResult> {
        self.round_trip(|response| ModelApiRequest::RebaseRefinementBranch { request, response })
            .await?
    }

    async fn request_regenerate_refinement_branch(
        &self,
        request: RegenerateRefinementBranchRequest,
    ) -> ApiResult<PromoteRefinementResult> {
        self.round_trip(|response| ModelApiRequest::RegenerateRefinementBranch {
            request,
            response,
        })
        .await?
    }

    async fn request_discard_refinement_branch(
        &self,
        parent_element_id: u64,
        child_element_id: u64,
    ) -> ApiResult<DiscardRefinementBranchResult> {
        self.round_trip(|response| ModelApiRequest::DiscardRefinementBranch {
            parent_element_id,
            child_element_id,
            response,
        })
        .await?
    }

    async fn request_run_validation(
        &self,
        element_id: u64,
    ) -> ApiResult<Vec<ValidationFindingInfo>> {
        self.round_trip(|response| ModelApiRequest::RunValidation {
            element_id,
            response,
        })
        .await?
    }

    async fn request_explain_finding(&self, finding_id: String) -> ApiResult<serde_json::Value> {
        self.round_trip(|response| ModelApiRequest::ExplainFinding {
            finding_id,
            response,
        })
        .await?
    }

    async fn request_occurrence_validate_host_fit(
        &self,
        request: ValidateHostFitRequest,
    ) -> ApiResult<HostingValidationResult> {
        self.round_trip(|response| ModelApiRequest::OccurrenceValidateHostFit { request, response })
            .await?
    }

    async fn request_definition_validate_host_contract(
        &self,
        request: ValidateDefinitionHostContractRequest,
    ) -> ApiResult<HostingValidationResult> {
        self.round_trip(|response| ModelApiRequest::DefinitionValidateHostContract {
            request,
            response,
        })
        .await?
    }

    // --- Descriptor discovery requests (PP71) ---

    async fn request_list_element_classes(&self) -> Vec<ElementClassInfo> {
        self.round_trip(ModelApiRequest::ListElementClasses)
            .await
            .unwrap_or_default()
    }

    async fn request_get_capability_snapshot(
        &self,
        expanded: bool,
        context: GuidanceTaskContext,
    ) -> CapabilitySnapshotInfo {
        self.round_trip(|response| ModelApiRequest::GetCapabilitySnapshot {
            expanded,
            context,
            response,
        })
        .await
        .unwrap_or_else(|_| CapabilitySnapshotInfo::empty(expanded))
    }

    async fn request_list_recipe_families(
        &self,
        element_class: Option<String>,
        include_session_drafts: bool,
    ) -> Vec<RecipeFamilyInfo> {
        self.round_trip(|response| ModelApiRequest::ListRecipeFamilies {
            element_class,
            include_session_drafts,
            response,
        })
        .await
        .unwrap_or_default()
    }

    async fn request_select_recipe(
        &self,
        element_class: String,
        context: serde_json::Value,
    ) -> ApiResult<Vec<RecipeRankingInfo>> {
        self.round_trip(|response| ModelApiRequest::SelectRecipe {
            element_class,
            context,
            response,
        })
        .await?
    }

    async fn request_discover_curated_paths(
        &self,
        request: CuratedPathDiscoveryRequest,
    ) -> ApiResult<CuratedPathDiscoveryInfo> {
        let mut result = self
            .round_trip(|response| ModelApiRequest::DiscoverCuratedPaths { request, response })
            .await??;
        result.for_profile(self.profile_state.get());
        Ok(result)
    }

    async fn request_instantiate_recipe(
        &self,
        request: InstantiateRecipeRequest,
    ) -> ApiResult<InstantiateRecipeResult> {
        self.round_trip(|response| ModelApiRequest::InstantiateRecipe {
            request: Box::new(request),
            response,
        })
        .await?
    }

    // --- PP74 requests ---

    async fn request_list_constraints(&self, scope: Option<String>) -> Vec<ConstraintInfo> {
        self.round_trip(|response| ModelApiRequest::ListConstraints { scope, response })
            .await
            .unwrap_or_default()
    }

    // --- PP75 requests ---

    async fn request_list_catalog_providers(&self) -> Vec<CatalogProviderInfo> {
        self.round_trip(ModelApiRequest::ListCatalogProviders)
            .await
            .unwrap_or_default()
    }

    // --- PP76 requests ---

    async fn request_list_generation_priors(
        &self,
        scope_filter: Option<serde_json::Value>,
    ) -> Vec<GenerationPriorInfo> {
        self.round_trip(|response| ModelApiRequest::ListGenerationPriors {
            scope_filter,
            response,
        })
        .await
        .unwrap_or_default()
    }

    // --- PP78 requests ---

    async fn request_list_corpus_gaps(&self) -> Vec<CorpusGapInfo> {
        self.round_trip(ModelApiRequest::ListCorpusGaps)
            .await
            .unwrap_or_default()
    }

    async fn request_request_corpus_expansion(
        &self,
        element_class: Option<String>,
        jurisdiction: Option<String>,
        kind: String,
        rationale: String,
    ) -> ApiResult<CorpusGapInfo> {
        self.round_trip(|response| ModelApiRequest::RequestCorpusExpansion {
            element_class,
            jurisdiction,
            kind,
            rationale,
            response,
        })
        .await?
    }

    async fn request_lookup_source_passage(
        &self,
        passage_ref: String,
    ) -> ApiResult<PassageLookupInfo> {
        self.round_trip(|response| ModelApiRequest::LookupSourcePassage {
            passage_ref,
            response,
        })
        .await?
    }

    async fn request_draft_rule_pack(
        &self,
        chunk_id: String,
        element_class: String,
    ) -> ApiResult<DraftRulePackInfo> {
        self.round_trip(|response| ModelApiRequest::DraftRulePack {
            chunk_id,
            element_class,
            response,
        })
        .await?
    }

    async fn request_check_rule_pack_backlinks(&self) -> BacklinkCheckReportInfo {
        self.round_trip(ModelApiRequest::CheckRulePackBacklinks)
            .await
            .unwrap_or_else(|_| BacklinkCheckReportInfo {
                total: 0,
                resolved: 0,
                broken: Vec::new(),
            })
    }

    async fn request_list_recipe_drafts(
        &self,
        target_class: Option<String>,
        status: Option<String>,
    ) -> ApiResult<Vec<RecipeDraftInfo>> {
        self.round_trip(|response| ModelApiRequest::ListRecipeDrafts {
            target_class,
            status,
            response,
        })
        .await?
    }

    async fn request_get_recipe_draft(
        &self,
        recipe_draft_id: String,
    ) -> ApiResult<RecipeDraftInfo> {
        self.round_trip(|response| ModelApiRequest::GetRecipeDraft {
            recipe_draft_id,
            response,
        })
        .await?
    }

    async fn request_save_recipe_draft(
        &self,
        request: SaveRecipeDraftRequest,
    ) -> ApiResult<RecipeDraftInfo> {
        self.round_trip(|response| ModelApiRequest::SaveRecipeDraft { request, response })
            .await?
    }

    async fn request_set_recipe_draft_status(
        &self,
        recipe_draft_id: String,
        status: String,
    ) -> ApiResult<RecipeDraftInfo> {
        self.round_trip(|response| ModelApiRequest::SetRecipeDraftStatus {
            recipe_draft_id,
            status,
            response,
        })
        .await?
    }

    async fn request_list_assembly_pattern_drafts(
        &self,
        target_type: Option<String>,
        status: Option<String>,
    ) -> ApiResult<Vec<AssemblyPatternDraftInfo>> {
        self.round_trip(|response| ModelApiRequest::ListAssemblyPatternDrafts {
            target_type,
            status,
            response,
        })
        .await?
    }

    async fn request_get_assembly_pattern_draft(
        &self,
        assembly_pattern_draft_id: String,
    ) -> ApiResult<AssemblyPatternDraftInfo> {
        self.round_trip(|response| ModelApiRequest::GetAssemblyPatternDraft {
            assembly_pattern_draft_id,
            response,
        })
        .await?
    }

    async fn request_save_assembly_pattern_draft(
        &self,
        request: SaveAssemblyPatternDraftRequest,
    ) -> ApiResult<AssemblyPatternDraftInfo> {
        self.round_trip(|response| ModelApiRequest::SaveAssemblyPatternDraft { request, response })
            .await?
    }

    async fn request_set_assembly_pattern_draft_status(
        &self,
        assembly_pattern_draft_id: String,
        status: String,
    ) -> ApiResult<AssemblyPatternDraftInfo> {
        self.round_trip(|response| ModelApiRequest::SetAssemblyPatternDraftStatus {
            assembly_pattern_draft_id,
            status,
            response,
        })
        .await?
    }

    async fn request_materialize_learned_asset(
        &self,
        request: MaterializeLearnedAssetRequest,
    ) -> ApiResult<MaterializeLearnedAssetResult> {
        self.round_trip(|response| ModelApiRequest::MaterializeLearnedAsset { request, response })
            .await?
    }

    async fn request_catalog_query(
        &self,
        provider_id: String,
        filter: serde_json::Value,
    ) -> ApiResult<Vec<CatalogRowInfo>> {
        self.round_trip(|response| ModelApiRequest::CatalogQuery {
            provider_id,
            filter,
            response,
        })
        .await?
    }

    async fn request_list_guidance_cards(&self, task: Option<String>) -> Vec<GuidanceCardInfo> {
        self.round_trip(|response| ModelApiRequest::ListGuidanceCards { task, response })
            .await
            .unwrap_or_default()
    }

    async fn request_get_guidance_card(&self, card_id: String) -> ApiResult<GuidanceCardInfo> {
        let advertised_session = self.guidance_state.required_card_session(&card_id);
        let card = self
            .round_trip(|response| ModelApiRequest::GetGuidanceCard {
                card_id: card_id.clone(),
                response,
            })
            .await?;
        if let Some(card) = card {
            return Ok(card);
        }
        let mut error = format!("guidance card not found: '{card_id}'");
        if advertised_session.is_some()
            && advertised_session == self.guidance_state.required_card_session(&card_id)
        {
            // This path runs only on a proven missing required card, never on
            // normal discovery, refusals or an arbitrary caller-supplied id.
            match self.capture_missing_required_guidance().await {
                Ok(receipt) => error.push_str(&format!(
                    "; harness incident recorded locally (event_id: {}). Export remains host-controlled; no repair has run.",
                    receipt["event_id"].as_str().unwrap_or_default()
                )),
                Err(()) => error.push_str(
                    "; automatic private incident capture unavailable. The guidance failure remains unresolved.",
                ),
            }
        }
        Err(error)
    }

    async fn capture_missing_required_guidance(&self) -> Result<Value, ()> {
        let (policy, store, connection, corpus) = self
            .round_trip(ModelApiRequest::HarnessIncidentContext)
            .await
            .map_err(|_| ())?;
        let (p, st, c, credential) = (
            policy.clone(),
            store.clone(),
            connection.clone(),
            corpus.bearer_token.clone(),
        );
        let record = move || st.report_missing_required_guidance(&p, &c, credential.as_deref());
        // Persistence (including fsync) must never run on the Bevy/UI thread
        // or a native async executor thread. Await the bounded write so the
        // error receipt is truthful and no detached write can be lost at exit.
        #[cfg(not(target_arch = "wasm32"))]
        let result = tokio::task::spawn_blocking(record).await.map_err(|_| ())?;
        // Browser storage is in-memory; configured native paths are refused.
        #[cfg(target_arch = "wasm32")]
        let result = record();
        let mut receipt = result.map_err(|_| ())?;
        receipt["submission"] = store
            .submit(&policy, &connection, &corpus)
            .await
            .unwrap_or_else(|_| json!({"status":"delivery_unavailable"}));
        Ok(receipt)
    }

    async fn request_list_agent_skills(
        &self,
        filter: crate::plugins::agent_skills::AgentSkillSearch,
    ) -> Vec<crate::plugins::agent_skills::AgentSkillSummary> {
        self.round_trip(|response| ModelApiRequest::ListAgentSkills { filter, response })
            .await
            .unwrap_or_default()
    }

    async fn request_get_agent_skill(
        &self,
        skill_id: String,
    ) -> ApiResult<crate::plugins::agent_skills::AgentSkill> {
        self.round_trip(|response| ModelApiRequest::GetAgentSkill { skill_id, response })
            .await?
    }

    async fn request_save_agent_skill_draft(
        &self,
        request: crate::plugins::agent_skills::AgentSkillDraftRequest,
    ) -> ApiResult<crate::plugins::agent_skills::AgentSkill> {
        self.round_trip(|response| ModelApiRequest::SaveAgentSkillDraft { request, response })
            .await?
    }

    async fn request_run_validation_v2(
        &self,
        element_id: Option<u64>,
    ) -> Vec<ValidationFindingInfo> {
        self.round_trip(|response| ModelApiRequest::RunValidationV2 {
            element_id,
            response,
        })
        .await
        .unwrap_or_default()
    }

    async fn request_explain_finding_v2(&self, finding_id: String) -> ApiResult<serde_json::Value> {
        self.round_trip(|response| ModelApiRequest::ExplainFindingV2 {
            finding_id,
            response,
        })
        .await?
    }

    async fn request_preview_promotion(
        &self,
        element_id: u64,
        target_state: String,
        recipe_id: Option<String>,
        overrides: serde_json::Value,
    ) -> ApiResult<PreviewPromotionResult> {
        self.round_trip(|response| ModelApiRequest::PreviewPromotion {
            element_id,
            target_state,
            recipe_id,
            overrides,
            response,
        })
        .await?
    }

    #[allow(dead_code)]
    async fn request_list_definitions(&self) -> Result<Vec<DefinitionEntry>, String> {
        self.request_list_definitions_opt(false).await
    }

    async fn request_list_definitions_opt(
        &self,
        include_internal: bool,
    ) -> Result<Vec<DefinitionEntry>, String> {
        self.round_trip(|response| ModelApiRequest::ListDefinitions {
            include_internal,
            response,
        })
        .await
    }

    async fn request_get_definition(&self, definition_id: String) -> ApiResult<DefinitionEntry> {
        self.round_trip(|response| ModelApiRequest::GetDefinition {
            definition_id,
            response,
        })
        .await?
    }

    async fn request_create_definition(&self, request: Value) -> ApiResult<DefinitionEntry> {
        self.round_trip(|response| ModelApiRequest::CreateDefinition { request, response })
            .await?
    }

    async fn request_update_definition(&self, request: Value) -> ApiResult<DefinitionEntry> {
        self.round_trip(|response| ModelApiRequest::UpdateDefinition { request, response })
            .await?
    }

    async fn request_representation_declare(
        &self,
        request: RepresentationDeclareRequest,
    ) -> ApiResult<DefinitionEntry> {
        self.round_trip(|response| ModelApiRequest::RepresentationDeclare { request, response })
            .await?
    }

    async fn request_representation_set_lod(
        &self,
        request: RepresentationSetLodRequest,
    ) -> ApiResult<DefinitionEntry> {
        self.round_trip(|response| ModelApiRequest::RepresentationSetLod { request, response })
            .await?
    }

    async fn request_representation_set_update_policy(
        &self,
        request: RepresentationSetUpdatePolicyRequest,
    ) -> ApiResult<DefinitionEntry> {
        self.round_trip(|response| ModelApiRequest::RepresentationSetUpdatePolicy {
            request,
            response,
        })
        .await?
    }

    async fn request_list_definition_drafts(&self) -> Result<Vec<DefinitionDraftEntry>, String> {
        self.round_trip(ModelApiRequest::ListDefinitionDrafts).await
    }

    async fn request_get_definition_draft(
        &self,
        draft_id: String,
    ) -> ApiResult<DefinitionDraftEntry> {
        self.round_trip(|response| ModelApiRequest::GetDefinitionDraft { draft_id, response })
            .await?
    }

    async fn request_open_definition_draft(
        &self,
        request: Value,
    ) -> ApiResult<DefinitionDraftEntry> {
        self.round_trip(|response| ModelApiRequest::OpenDefinitionDraft { request, response })
            .await?
    }

    async fn request_create_definition_draft(
        &self,
        request: Value,
    ) -> ApiResult<DefinitionDraftEntry> {
        self.round_trip(|response| ModelApiRequest::CreateDefinitionDraft { request, response })
            .await?
    }

    async fn request_derive_definition_draft(
        &self,
        request: Value,
    ) -> ApiResult<DefinitionDraftEntry> {
        self.round_trip(|response| ModelApiRequest::DeriveDefinitionDraft { request, response })
            .await?
    }

    async fn request_patch_definition_draft(
        &self,
        request: Value,
    ) -> ApiResult<DefinitionDraftEntry> {
        self.round_trip(|response| ModelApiRequest::PatchDefinitionDraft { request, response })
            .await?
    }

    async fn request_publish_definition_draft(
        &self,
        draft_id: String,
    ) -> ApiResult<DefinitionEntry> {
        self.round_trip(|response| ModelApiRequest::PublishDefinitionDraft { draft_id, response })
            .await?
    }

    async fn request_validate_definition(
        &self,
        request: Value,
    ) -> ApiResult<DefinitionValidationResult> {
        self.round_trip(|response| ModelApiRequest::ValidateDefinition { request, response })
            .await?
    }

    async fn request_compile_definition(
        &self,
        request: Value,
    ) -> ApiResult<DefinitionCompileResult> {
        self.round_trip(|response| ModelApiRequest::CompileDefinition { request, response })
            .await?
    }

    async fn request_explain_definition(
        &self,
        request: Value,
    ) -> ApiResult<DefinitionExplainResult> {
        self.round_trip(|response| ModelApiRequest::ExplainDefinition { request, response })
            .await?
    }

    async fn request_list_definition_libraries(
        &self,
    ) -> Result<Vec<DefinitionLibraryEntry>, String> {
        self.round_trip(ModelApiRequest::ListDefinitionLibraries)
            .await
    }

    async fn request_get_definition_library(&self, library_id: String) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::GetDefinitionLibrary {
            library_id,
            response,
        })
        .await?
    }

    async fn request_create_definition_library(
        &self,
        request: Value,
    ) -> ApiResult<DefinitionLibraryEntry> {
        self.round_trip(|response| ModelApiRequest::CreateDefinitionLibrary { request, response })
            .await?
    }

    async fn request_add_definition_to_library(
        &self,
        request: Value,
    ) -> ApiResult<DefinitionLibraryEntry> {
        self.round_trip(|response| ModelApiRequest::AddDefinitionToLibrary { request, response })
            .await?
    }

    async fn request_import_definition_library(
        &self,
        path: String,
    ) -> ApiResult<DefinitionLibraryEntry> {
        self.round_trip(|response| ModelApiRequest::ImportDefinitionLibrary { path, response })
            .await?
    }

    async fn request_export_definition_library(
        &self,
        library_id: String,
        path: String,
    ) -> ApiResult<String> {
        self.round_trip(|response| ModelApiRequest::ExportDefinitionLibrary {
            library_id,
            path,
            response,
        })
        .await?
    }

    async fn request_list_workspace_definition_libraries(
        &self,
        request: Value,
    ) -> ApiResult<Vec<DefinitionLibraryEntry>> {
        self.round_trip(
            |response| ModelApiRequest::ListWorkspaceDefinitionLibraries { request, response },
        )
        .await?
    }

    async fn request_create_workspace_definition_library(
        &self,
        request: Value,
    ) -> ApiResult<DefinitionLibraryEntry> {
        self.round_trip(
            |response| ModelApiRequest::CreateWorkspaceDefinitionLibrary { request, response },
        )
        .await?
    }

    async fn request_import_workspace_definition_draft(
        &self,
        request: Value,
    ) -> ApiResult<DefinitionLibraryEntry> {
        self.round_trip(|response| ModelApiRequest::ImportWorkspaceDefinitionDraft {
            request,
            response,
        })
        .await?
    }

    async fn request_update_workspace_definition_draft(
        &self,
        request: Value,
    ) -> ApiResult<DefinitionLibraryEntry> {
        self.round_trip(|response| ModelApiRequest::UpdateWorkspaceDefinitionDraft {
            request,
            response,
        })
        .await?
    }

    async fn request_delete_workspace_definition_draft(
        &self,
        request: Value,
    ) -> ApiResult<DefinitionLibraryEntry> {
        self.round_trip(|response| ModelApiRequest::DeleteWorkspaceDefinitionDraft {
            request,
            response,
        })
        .await?
    }

    async fn request_instantiate_definition(
        &self,
        request: Value,
    ) -> ApiResult<InstantiateDefinitionResult> {
        self.round_trip(|response| ModelApiRequest::InstantiateDefinition { request, response })
            .await?
    }

    async fn request_instantiate_hosted_definition(
        &self,
        request: Value,
    ) -> ApiResult<InstantiateDefinitionResult> {
        self.round_trip(|response| ModelApiRequest::InstantiateHostedDefinition {
            request,
            response,
        })
        .await?
    }

    async fn request_place_occurrence(&self, request: Value) -> ApiResult<u64> {
        self.round_trip(|response| ModelApiRequest::PlaceOccurrence { request, response })
            .await?
    }

    async fn request_update_occurrence_overrides(
        &self,
        element_id: u64,
        overrides: Value,
    ) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::UpdateOccurrenceOverrides {
            element_id,
            overrides,
            response,
        })
        .await?
    }

    async fn request_set_occurrence_material_override(
        &self,
        request: SetOccurrenceMaterialOverrideRequest,
    ) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::SetOccurrenceMaterialOverride {
            request,
            response,
        })
        .await?
    }

    async fn request_clear_occurrence_material_override(
        &self,
        request: ClearOccurrenceMaterialOverrideRequest,
    ) -> ApiResult<Value> {
        self.round_trip(
            |response| ModelApiRequest::ClearOccurrenceMaterialOverride { request, response },
        )
        .await?
    }

    async fn request_make_occurrence_unique(
        &self,
        request: OccurrenceMakeUniqueRequest,
    ) -> ApiResult<MakeOccurrenceUniqueResult> {
        self.round_trip(|response| ModelApiRequest::MakeOccurrenceUnique { request, response })
            .await?
    }

    async fn request_explain_occurrence(
        &self,
        element_id: u64,
    ) -> ApiResult<OccurrenceExplainResult> {
        self.round_trip(|response| ModelApiRequest::ExplainOccurrence {
            element_id,
            response,
        })
        .await?
    }

    async fn request_resolve_occurrence(&self, element_id: u64) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::ResolveOccurrence {
            element_id,
            response,
        })
        .await?
    }

    // --- Array requests ---

    async fn request_array_create_linear(
        &self,
        source_id: u64,
        count: u32,
        spacing: [f32; 3],
    ) -> ApiResult<u64> {
        self.round_trip(|response| ModelApiRequest::ArrayCreateLinear {
            source_id,
            count,
            spacing,
            response,
        })
        .await?
    }

    async fn request_array_create_polar(
        &self,
        source_id: u64,
        count: u32,
        axis: [f32; 3],
        total_angle_degrees: f32,
        center: [f32; 3],
    ) -> ApiResult<u64> {
        self.round_trip(|response| ModelApiRequest::ArrayCreatePolar {
            source_id,
            count,
            axis,
            total_angle_degrees,
            center,
            response,
        })
        .await?
    }

    async fn request_array_update(
        &self,
        element_id: u64,
        count: Option<u32>,
        spacing: Option<[f32; 3]>,
        axis: Option<[f32; 3]>,
        total_angle_degrees: Option<f32>,
        center: Option<[f32; 3]>,
    ) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::ArrayUpdate {
            element_id,
            count,
            spacing,
            axis,
            total_angle_degrees,
            center,
            response,
        })
        .await?
    }

    async fn request_array_dissolve(&self, element_id: u64) -> ApiResult<u64> {
        self.round_trip(|response| ModelApiRequest::ArrayDissolve {
            element_id,
            response,
        })
        .await?
    }

    async fn request_array_get(&self, element_id: u64) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::ArrayGet {
            element_id,
            response,
        })
        .await?
    }

    // --- Mirror requests ---

    async fn request_mirror_create(
        &self,
        source_id: u64,
        plane_str: Option<String>,
        plane_origin: Option<[f32; 3]>,
        plane_normal: Option<[f32; 3]>,
        merge: Option<bool>,
    ) -> ApiResult<u64> {
        self.round_trip(|response| ModelApiRequest::MirrorCreate {
            source_id,
            plane_str,
            plane_origin,
            plane_normal,
            merge,
            response,
        })
        .await?
    }

    async fn request_mirror_update(
        &self,
        element_id: u64,
        plane_str: Option<String>,
        plane_origin: Option<[f32; 3]>,
        plane_normal: Option<[f32; 3]>,
        merge: Option<bool>,
    ) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::MirrorUpdate {
            element_id,
            plane_str,
            plane_origin,
            plane_normal,
            merge,
            response,
        })
        .await?
    }

    async fn request_mirror_dissolve(&self, element_id: u64) -> ApiResult<u64> {
        self.round_trip(|response| ModelApiRequest::MirrorDissolve {
            element_id,
            response,
        })
        .await?
    }

    async fn request_mirror_get(&self, element_id: u64) -> ApiResult<Value> {
        self.round_trip(|response| ModelApiRequest::MirrorGet {
            element_id,
            response,
        })
        .await?
    }

    async fn request_get_authoring_guidance(&self) -> Result<AuthoringGuidance, String> {
        self.round_trip(ModelApiRequest::GetAuthoringGuidance).await
    }

    // --- Semantic Procedural Session (ADR-051, PP-SPS-3) ---

    async fn request_procedural_session_create(
        &self,
        request: crate::plugins::procedural_session_mcp::SessionCreateRequest,
    ) -> Result<crate::plugins::procedural_session_mcp::SessionCreateResponse, String> {
        self.round_trip(|response| ModelApiRequest::ProceduralSessionCreate { request, response })
            .await
    }

    async fn request_procedural_session_eval(
        &self,
        request: crate::plugins::procedural_session_mcp::SessionEvalRequest,
    ) -> Result<crate::curation::EvalReport, String> {
        self.round_trip(|response| ModelApiRequest::ProceduralSessionEval { request, response })
            .await?
            .map_err(|e| format!("{e}"))
    }

    async fn request_procedural_session_snapshot(
        &self,
        request: crate::plugins::procedural_session_mcp::SessionSnapshotRequest,
    ) -> Result<crate::curation::SessionSnapshot, String> {
        self.round_trip(|response| ModelApiRequest::ProceduralSessionSnapshot { request, response })
            .await?
            .map_err(|e| format!("{e}"))
    }

    async fn request_procedural_session_commit(
        &self,
        request: crate::plugins::procedural_session_mcp::SessionCommitRequest,
    ) -> Result<crate::curation::CommitReport, String> {
        self.round_trip(|response| ModelApiRequest::ProceduralSessionCommit { request, response })
            .await?
            .map_err(|e| format!("{e}"))
    }

    async fn request_procedural_session_export(
        &self,
        request: crate::plugins::procedural_session_mcp::SessionExportRequest,
    ) -> Result<crate::curation::ExportHandle, String> {
        self.round_trip(|response| ModelApiRequest::ProceduralSessionExport { request, response })
            .await?
            .map_err(|e| format!("{e}"))
    }

    // --- Parametric components (RELATIONAL_PARAMETRIC_SUBSTRATE, PP-RPS-7 UX) ---

    async fn request_parametric_list_types(
        &self,
    ) -> Result<Vec<crate::plugins::parametric_mcp::ParametricTypeInfo>, String> {
        self.round_trip(|response| ModelApiRequest::ParametricListTypes { response })
            .await
    }

    async fn request_parametric_create(
        &self,
        request: crate::plugins::parametric_mcp::CreateParametricRequest,
    ) -> Result<crate::plugins::parametric_mcp::CreateParametricResponse, String> {
        self.round_trip(|response| ModelApiRequest::ParametricCreate { request, response })
            .await?
    }

    async fn request_parametric_inspect(
        &self,
        request: crate::plugins::parametric_mcp::InspectParametricRequest,
    ) -> Result<crate::relational::registry::ParametricSnapshot, String> {
        self.round_trip(|response| ModelApiRequest::ParametricInspect { request, response })
            .await?
    }

    async fn request_parametric_set_driver(
        &self,
        request: crate::plugins::parametric_mcp::SetParametricDriverRequest,
    ) -> Result<crate::plugins::parametric_mcp::SetDriverResponse, String> {
        self.round_trip(|response| ModelApiRequest::ParametricSetDriver { request, response })
            .await?
    }

    async fn request_parametric_transform(
        &self,
        request: crate::plugins::parametric_mcp::ParametricTransformRequest,
    ) -> Result<crate::relational::transform::TransformOutcome, String> {
        self.round_trip(|response| ModelApiRequest::ParametricTransform { request, response })
            .await?
    }

    async fn request_parametric_explain(
        &self,
        request: crate::plugins::parametric_mcp::ExplainParametricRequest,
    ) -> Result<crate::plugins::parametric_mcp::ExplainParametricResponse, String> {
        self.round_trip(|response| ModelApiRequest::ParametricExplain { request, response })
            .await?
    }

    // --- Knowledge persistence bridges (Change-2 / Change-3 / Change-7) ---

    async fn request_install_recipe_from_session_export(
        &self,
        request: super::request::InstallRecipeFromSessionExportRequest,
    ) -> Result<super::request::InstallRecipeResult, String> {
        self.round_trip(|response| ModelApiRequest::InstallRecipeFromSessionExport {
            request,
            response,
        })
        .await?
    }

    async fn request_list_persisted_recipes(
        &self,
    ) -> Result<Vec<super::request::PersistedRecipeInfo>, String> {
        let recipes = self
            .round_trip(|response| ModelApiRequest::ListPersistedRecipes { response })
            .await?;
        Ok(recipes)
    }

    async fn request_acquire_corpus_passage(
        &self,
        request: super::request::AcquireCorpusPassageRequest,
    ) -> Result<super::request::AcquireCorpusPassageResult, String> {
        self.round_trip(|response| ModelApiRequest::AcquireCorpusPassage { request, response })
            .await?
    }

    // --- Geometric validators (Item C) ---

    async fn request_get_world_aabb(
        &self,
        request: GetWorldAabbRequest,
    ) -> Result<GetWorldAabbResult, String> {
        self.round_trip(|response| ModelApiRequest::GetWorldAabb { request, response })
            .await?
    }

    async fn request_check_overlaps(
        &self,
        request: CheckOverlapsRequest,
    ) -> Result<CheckOverlapsResult, String> {
        self.round_trip(|response| ModelApiRequest::CheckOverlaps { request, response })
            .await?
    }

    async fn request_check_floating(
        &self,
        request: CheckFloatingRequest,
    ) -> Result<CheckFloatingResult, String> {
        self.round_trip(|response| ModelApiRequest::CheckFloating { request, response })
            .await?
    }

    async fn request_check_clearance(
        &self,
        request: CheckClearanceRequest,
    ) -> Result<CheckClearanceResult, String> {
        self.round_trip(|response| ModelApiRequest::CheckClearance { request, response })
            .await?
    }
}

#[cfg(feature = "model-api")]
pub(super) fn released_knowledge_action(value: &mut Value, available: &[Value]) {
    let Some(first) = available.first() else {
        return;
    };
    value["no_curated_path"] = Value::Null;
    // Released-but-not-installed data is a usable discovery path, not a gap.
    // Put the next step before the potentially long local-registry sections.
    value["action_required"] = json!({
        "status":"released_assets_available",
        "instruction":"Inspect the released asset candidates before reporting missing coverage. Install an applicable exact revision, rediscover its runtime IDs, then explicitly adopt it into the project. Installation alone does not change the model.",
        "candidate_count":available.len(),
        "all_candidates_field":"released_knowledge_assets",
        "candidates":available.iter().take(8).map(|entry| json!({
            "title":entry["asset"]["title"],
            "summary":entry["asset"]["summary"],
            "tool":"get_knowledge_asset",
            "arguments":entry["arguments"],
            "install_tool":"install_knowledge_asset"
        })).collect::<Vec<_>>()
    });
    value["suggested_next_tool"] = json!("get_knowledge_asset");
    value["suggested_next_arguments"] = first["arguments"].clone();
}

/// A knowledge gap the host could not record never dead-ends: it names the
/// bounded local reason and the exact `report_harness_incident` arguments for
/// the same normalized corpus-gap incident.
#[cfg(feature = "model-api")]
pub(super) fn knowledge_gap_fallback(
    topic: &str,
    question: &str,
    kind: &str,
    reason: &str,
) -> Value {
    let (incident, _) =
        crate::plugins::curation::reporting::knowledge_gap_incident(topic, question, kind);
    let reason: String = reason.chars().take(240).collect();
    json!({
        "status":"capture_unavailable",
        "recorded":false,
        "reason":reason,
        "note":"The knowledge gap was not recorded; no repair is queued. Report it with report_harness_incident using fallback.arguments, then inspect get_harness_incident_status.",
        "fallback":{"tool":"report_harness_incident","arguments":incident}
    })
}

#[cfg(feature = "model-api")]
/// An exact-revision retrieval refusal, keeping its repair route as error data.
fn retrieval_error(error: crate::plugins::knowledge_cloud::RetrievalError) -> McpError {
    McpError::invalid_params(error.message, error.data)
}

fn json_tool_result<T: Serialize>(value: T) -> Result<CallToolResult, McpError> {
    let content = Content::json(value)?;
    Ok(CallToolResult::success(vec![content]))
}

#[cfg(feature = "model-api")]
fn structured_json_tool_result<T: Serialize>(value: T) -> Result<CallToolResult, McpError> {
    let value = serde_json::to_value(value)
        .map_err(|error| McpError::internal_error(error.to_string(), None))?;
    Ok(CallToolResult::structured(value))
}

#[cfg(feature = "model-api")]
pub(super) fn drawing_export_tool_result(
    path: String,
    receipt: Option<serde_json::Value>,
) -> Result<CallToolResult, McpError> {
    if let Some((mime, data)) = path
        .strip_prefix("data:")
        .and_then(|s| s.split_once(";base64,"))
    {
        return json_tool_result(
            serde_json::json!({"transport":"browser_memory", "mime_type":mime, "data_base64":data}),
        );
    }
    // The receipt (bytes, digest, content summary) is flattened beside `path`.
    let mut payload = receipt.unwrap_or_else(|| serde_json::json!({}));
    payload["path"] = serde_json::Value::String(path);
    json_tool_result(payload)
}

#[cfg(feature = "model-api")]
pub(super) fn screenshot_tool_result(path: String) -> Result<CallToolResult, McpError> {
    use base64::Engine as _;

    if let Some(encoded) = path.strip_prefix("data:image/png;base64,") {
        return Ok(CallToolResult::success(vec![
            Content::json(
                serde_json::json!({"transport":"browser_memory","mime_type":"image/png"}),
            )?,
            Content::image(encoded.to_string(), "image/png"),
        ]));
    }
    let mime_type = std::path::Path::new(&path)
        .extension()
        .and_then(|extension| extension.to_str())
        .and_then(|extension| match extension.to_ascii_lowercase().as_str() {
            "png" => Some("image/png"),
            "jpg" | "jpeg" => Some("image/jpeg"),
            "webp" => Some("image/webp"),
            _ => None,
        });
    let mut content = vec![Content::json(serde_json::json!({ "path": path.clone() }))?];
    if let Some(mime_type) = mime_type {
        let bytes = std::fs::read(&path).map_err(|error| {
            McpError::internal_error(
                format!("screenshot was saved but could not be read back from {path}: {error}"),
                None,
            )
        })?;
        const MAX_INLINE_SCREENSHOT_BYTES: usize = 12 * 1024 * 1024;
        if bytes.len() <= MAX_INLINE_SCREENSHOT_BYTES {
            content.push(Content::image(
                base64::engine::general_purpose::STANDARD.encode(bytes),
                mime_type,
            ));
        } else {
            content.push(Content::text(format!(
                "Screenshot exceeds the {MAX_INLINE_SCREENSHOT_BYTES}-byte inline limit; use the returned path from a local client."
            )));
        }
    }
    Ok(CallToolResult::success(content))
}

#[cfg(feature = "model-api")]
fn guidance_observation(
    name: &str,
    args: Option<&serde_json::Map<String, Value>>,
) -> Option<serde_json::Map<String, Value>> {
    // Never clone model payloads just to track bootstrap progress.
    let key = match name {
        "get_guidance_card" => "card_id",
        "get_agent_skill" => "skill_id",
        "discover_curated_paths" => "path_kind",
        _ => return None,
    };
    Some(serde_json::Map::from_iter([(
        key.to_owned(),
        args?.get(key)?.clone(),
    )]))
}

#[cfg(feature = "model-api")]
fn tool_requires_authored_base(name: &str) -> bool {
    use super::profiles::{tool_category, ToolCategory};
    // Guard in the app world, in the same dispatch as the request. A
    // separate precheck RPC could race a new native gesture.
    let guarded = !matches!(
        tool_category(name),
        ToolCategory::SessionContract
            | ToolCategory::Capture
            | ToolCategory::Discovery
            | ToolCategory::UxAutomation
            | ToolCategory::Presentation
    );
    guarded && !matches!(name, "list_edit_requests" | "inspect_edit_plan")
}

#[cfg(feature = "model-api")]
include!(concat!(env!("OUT_DIR"), "/mcp_without_peer.rs"));

// Hand-written (instead of `#[tool_handler]`) so tools/list and tools/call are
// gated by the session's active capability profile.
#[cfg(feature = "model-api")]
impl ServerHandler for ModelApiServer {
    fn get_info(&self) -> ServerInfo {
        let profile = self.profile_state.get();
        let catalog = profile_tool_catalog();
        let mut info = ServerInfo::default();
        if self.candidate_only {
            info.instructions = Some("Isolated candidate runtime. Read get_knowledge_payload_schema for the candidate kind and candidate_runtime.v1. Check and render candidate data in disposable registries and documents. This connection has no project inspection, model-edit, publication, profile-switch or filesystem authority. Self-tests are not independent acceptance.".into());
            info.capabilities = ServerCapabilities::builder().enable_tools().build();
            return info;
        }
        info.instructions = Some(format!(
            "Read and write access to the Talos3D authored model. \
             Before editing: get_instance_info, negotiate_agent_session with your task, then \
             get_agent_guidance_packet and the discovery paths it requests. \
             list_agent_skills/get_agent_skill read released cloud knowledge; check \
             get_agent_corpus_status at task boundaries for newer revisions. Only the harness \
             curator may add shared knowledge, through its authorized Talos3D MCP connection. \
             User agents report gaps and consume released knowledge; they do not submit \
             shared contributions. Private project facts remain private project knowledge. \
             The tool surface is gated by a capability profile; this session advertises the '{}' profile \
             ({} of {} tools). Call set_session_profile to switch profiles \
             (authoring, inspection, curation, ux-automation, full).",
            profile.name(),
            catalog.tools_for(profile).len(),
            catalog.tools_for(CapabilityProfile::Full).len(),
        ));
        info.capabilities = ServerCapabilities::builder()
            .enable_tools()
            .enable_tool_list_changed()
            .build();
        info
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let tool_name = request.name.to_string();
        let observed = guidance_observation(&tool_name, request.arguments.as_ref());
        let tcc = ToolCallContext::new(self, request, context);
        self.dispatch_checked(&tool_name, observed, self.tool_router.call(tcc))
            .await
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult {
            tools: profile_tool_catalog()
                .tools_for(self.profile_state.get())
                .iter()
                .filter(|tool| {
                    !self.candidate_only || CANDIDATE_RUNTIME_TOOLS.contains(&tool.name.as_ref())
                })
                .cloned()
                .collect(),
            next_cursor: None,
            meta: None,
        })
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tool_call_allowed(name).ok()?;
        self.tool_router.get(name).cloned()
    }
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(super) struct SetSessionProfileRequest {
    /// Profile to activate: `authoring` (default), `inspection`, `curation`,
    /// `ux-automation`, `focused-authoring`, or `full`. Omit to report the current profile without
    /// changing it.
    #[serde(default)]
    pub(super) profile: Option<String>,
}

/// Client features declared during the Talos3D-native session handshake.
#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AgentClientCapabilities {
    /// The client can fetch and follow Talos3D agent skills.
    #[serde(default)]
    pub agent_skills: bool,
    /// The client supports MCP resources and prompts in addition to tools.
    #[serde(default)]
    pub mcp_resources_and_prompts: bool,
    /// The client can inspect image results such as screenshots.
    #[serde(default)]
    pub images: bool,
    /// The client can receive asynchronous invalidation notifications.
    #[serde(default)]
    pub notifications: bool,
    /// The client can ask the user for approval during the session.
    #[serde(default)]
    pub interactive_approval: bool,
    /// The client can install or was initialized with lifecycle hooks that
    /// invoke MCP tools. This only enables a projection descriptor; the live
    /// Talos3D server remains authoritative when hooks are unavailable.
    #[serde(default)]
    pub lifecycle_hooks: bool,
}

/// Agent-to-Talos3D half of the welcome/session-negotiation contract.
#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AgentHello {
    /// Human-readable client or agent name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    /// Client version, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_version: Option<String>,
    /// Protocol projection used by the client, normally `mcp`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
    /// The user's current task or intent. It selects the task-relevant
    /// required guidance (by declared tags) and bounded skill recommendations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// Element classes the task targets, when the client already knows them
    /// (for example from `list_element_classes`). They select class-tagged
    /// guidance in addition to the task text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub element_classes: Vec<String>,
    /// Desired capability profile. Negotiation reports the change; it never
    /// silently switches profiles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_profile: Option<String>,
    /// knowledge_review permits inspection; knowledge_use also permits validated
    /// asset consumption and failure/retry reports. Both deny model edits after
    /// profile changes. Default authoring keeps the full mandatory bootstrap.
    #[serde(default)]
    pub guidance_scope: super::guidance_session::GuidanceScope,
    /// Approximate context budget available to the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_budget_tokens: Option<u32>,
    /// `user_delegated`, `autonomous`, or `unspecified`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation_mode: Option<String>,
    #[serde(default)]
    pub supports: AgentClientCapabilities,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionSecurityInfo {
    pub transport_scope: String,
    pub authentication_assurance: String,
    pub authorization_assurance: String,
    pub delegated_identity: bool,
    pub capability_profile_is_authorization: bool,
    pub note: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentBootstrapStep {
    pub order: u32,
    pub action: String,
    pub required: bool,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<serde_json::Value>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentWelcomeRefreshInfo {
    pub knowledge_epoch: Option<String>,
    pub revision_anchor: String,
    pub refresh_triggers: Vec<String>,
    pub refresh_tools: Vec<String>,
    pub notifications_available: bool,
    pub note: String,
}

/// Talos3D-to-agent half of the welcome/session-negotiation contract.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentWelcome {
    pub contract: String,
    pub contract_version: u32,
    pub hello: AgentHello,
    pub instance: InstanceInfo,
    pub security: SessionSecurityInfo,
    pub active_profile: String,
    pub requested_profile: Option<String>,
    pub requested_profile_available: bool,
    pub profile_change_required: bool,
    pub available_profiles: Vec<SessionProfileSummary>,
    pub capability_snapshot: CapabilitySnapshotInfo,
    pub required_guidance_card_ids: Vec<String>,
    pub recommended_agent_skills: Vec<crate::plugins::agent_skills::AgentSkillSummary>,
    pub skill_fallback_tools: Vec<String>,
    pub bootstrap_steps: Vec<AgentBootstrapStep>,
    pub required_invariants: Vec<String>,
    pub refresh: AgentWelcomeRefreshInfo,
    pub warnings: Vec<String>,
    /// Compact live state for progressive disclosure. This is initialized by
    /// `negotiate_agent_session` and refreshed by
    /// `get_agent_guidance_state`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guidance_state: Option<AgentGuidanceState>,
    /// Optional client-specific lifecycle projection generated from the same
    /// server-owned contract. It contains no domain rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle_hook_projection: Option<LifecycleHookProjection>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentGuidancePacket {
    pub contract: String,
    pub contract_version: u32,
    /// False means the running app composition did not install canonical
    /// authoring guidance. The returned state remains blocked from mutation.
    pub authoritative_guidance_available: bool,
    /// Every resource the bootstrap requires, by immutable identity (key and
    /// sha256) and MCP retrieval tool. Units delivered inline by the packet
    /// satisfy exactly the same read obligations as the retrieval tool.
    pub manifest: Vec<serde_json::Value>,
    /// Served-size accounting for this packet snapshot.
    pub composition: serde_json::Value,
}

#[cfg(feature = "model-api")]
fn relevant_agent_skills(
    hello: &AgentHello,
    must_read_ids: &[String],
    skills: Vec<crate::plugins::agent_skills::AgentSkillSummary>,
) -> Vec<crate::plugins::agent_skills::AgentSkillSummary> {
    // Every MCP client can fetch procedure text through get_agent_skill.
    // Native provider skill support must not gate the shared learning route.
    const STOP_WORDS: &[&str] = &[
        "and", "the", "for", "with", "from", "into", "inspect", "author", "create", "make",
        "model", "system",
    ];
    let task_tokens = hello
        .task
        .as_deref()
        .unwrap_or_default()
        .split(|character: char| !character.is_alphanumeric())
        .filter(|token| token.len() >= 3)
        .map(str::to_ascii_lowercase)
        .filter(|token| !STOP_WORDS.contains(&token.as_str()))
        .collect::<Vec<_>>();
    let mut scored = skills
        .into_iter()
        .filter(|skill| !skill.is_reference_pointer())
        .filter_map(|skill| {
            let mut score = usize::from(must_read_ids.contains(&skill.id)) * 100;
            let searchable = format!(
                "{} {} {} {}",
                skill.id,
                skill.title,
                skill.summary,
                skill.task_tags.join(" ")
            )
            .to_ascii_lowercase()
            .split(|character: char| !character.is_alphanumeric())
            .filter(|token| token.len() >= 3)
            .map(str::to_string)
            .collect::<HashSet<_>>();
            score += task_tokens
                .iter()
                .filter(|token| searchable.contains(token.as_str()))
                .count();
            (score > 0).then_some((score, skill))
        })
        .collect::<Vec<_>>();
    scored.sort_by(|(left_score, left), (right_score, right)| {
        right_score
            .cmp(left_score)
            .then_with(|| left.id.cmp(&right.id))
    });
    let limit = if hello
        .context_budget_tokens
        .is_some_and(|budget| budget < 8_000)
    {
        2
    } else {
        5
    };
    scored
        .into_iter()
        .take(limit)
        .map(|(_, skill)| skill)
        .collect()
}

#[cfg(feature = "model-api")]
pub(super) fn assemble_agent_welcome(
    hello: AgentHello,
    instance: InstanceInfo,
    profile: CapabilityProfile,
    mut snapshot: CapabilitySnapshotInfo,
    skills: Vec<crate::plugins::agent_skills::AgentSkillSummary>,
    security: SessionSecurityInfo,
) -> AgentWelcome {
    let knowledge_review =
        hello.guidance_scope != super::guidance_session::GuidanceScope::Authoring;
    if knowledge_review {
        snapshot.must_read_guidance_card_ids.clear();
        snapshot.must_read_agent_skill_ids.clear();
        snapshot.optional_guidance.clear();
        snapshot.must_read_before_mutation_card_ids.clear();
    }
    snapshot.next_tools.retain(|tool| {
        profile_allows(profile, tool)
            && (!knowledge_review
                || super::guidance_session::knowledge_scope_tool(hello.guidance_scope, tool))
    });
    let requested_profile = hello.requested_profile.clone();
    let parsed_requested = requested_profile
        .as_deref()
        .and_then(CapabilityProfile::from_name);
    let requested_profile_available = requested_profile.is_none() || parsed_requested.is_some();
    let profile_change_required = parsed_requested.is_some_and(|requested| requested != profile);
    let catalog = profile_tool_catalog();
    let available_profiles = CapabilityProfile::ALL
        .map(|candidate| SessionProfileSummary {
            name: candidate.name().to_string(),
            description: candidate.description().to_string(),
            tool_count: catalog.tools_for(candidate).len(),
        })
        .to_vec();
    let required_guidance_card_ids = snapshot.must_read_guidance_card_ids.clone();
    let welcome_digest = serde_json::to_vec(&(&snapshot, &skills))
        .map(|bytes| format!("blake3:{}", blake3::hash(&bytes).to_hex()))
        .unwrap_or_else(|_| "digest-unavailable".to_string());
    let recommended_agent_skills = if knowledge_review {
        Vec::new()
    } else {
        relevant_agent_skills(&hello, &snapshot.must_read_agent_skill_ids, skills)
    };
    let mut warnings = Vec::new();
    if requested_profile.is_some() && !requested_profile_available {
        warnings.push(format!(
            "Requested profile {:?} is unknown; choose one of the available profiles.",
            requested_profile.as_deref().unwrap_or_default()
        ));
    }
    if !hello.supports.images {
        warnings.push(
            "This client reported no image support; use structured geometric checks, but visual verification still requires an image-capable reviewer."
                .to_string(),
        );
    }

    let mut bootstrap_steps = Vec::new();
    if profile_change_required {
        bootstrap_steps.push(AgentBootstrapStep {
            order: 1,
            action: "set_session_profile".to_string(),
            required: false,
            reason: "The requested profile differs from the active profile; Talos3D does not switch it implicitly."
                .to_string(),
            arguments: parsed_requested.map(|requested| serde_json::json!({"profile": requested.name()})),
        });
    }
    bootstrap_steps.push(AgentBootstrapStep {
        order: bootstrap_steps.len() as u32 + 1,
        action: "get_agent_guidance_packet".to_string(),
        required: true,
        reason: "Load canonical guidance and required cards/skills; follow every returned page until delivery_complete."
            .to_string(),
        arguments: None,
    });
    for skill in &recommended_agent_skills {
        if snapshot.must_read_agent_skill_ids.contains(&skill.id) {
            continue;
        }
        bootstrap_steps.push(AgentBootstrapStep {
            order: bootstrap_steps.len() as u32 + 1,
            action: "get_agent_skill".to_string(),
            required: snapshot.must_read_agent_skill_ids.contains(&skill.id),
            reason: "Fetch a bounded operating procedure relevant to this task.".to_string(),
            arguments: Some(serde_json::json!({"skill_id": skill.id})),
        });
    }
    for path_kind in ["recipe", "parametric", "definition", "prior"]
        .into_iter()
        .filter(|_| !knowledge_review)
    {
        bootstrap_steps.push(AgentBootstrapStep {
            order: bootstrap_steps.len() as u32 + 1,
            action: "discover_curated_paths".to_string(),
            required: hello.task.is_some(),
            reason: format!(
                "Probe the {path_kind} path before authoring; an empty relevant result is a first-class corpus gap."
            ),
            arguments: hello
                .task
                .as_ref()
                .map(|task| serde_json::json!({"path_kind": path_kind, "query": task})),
        });
    }

    let guidance_revision = instance
        .authoring_guidance_id
        .as_deref()
        .zip(instance.authoring_guidance_version)
        .map(|(id, version)| format!("{id}@{version}"))
        .unwrap_or_else(|| "no-authoring-guidance-reported".to_string());
    let revision_anchor = format!(
        "welcome-v1;guidance={guidance_revision};snapshot-v{};profile={};scope={:?};content={welcome_digest}",
        snapshot.snapshot_version,
        profile.name(),
        hello.guidance_scope
    );

    AgentWelcome {
        contract: "talos3d.agent-welcome".to_string(),
        contract_version: 2,
        hello: hello.clone(),
        instance,
        security,
        active_profile: profile.name().to_string(),
        requested_profile,
        requested_profile_available,
        profile_change_required,
        available_profiles,
        capability_snapshot: snapshot,
        required_guidance_card_ids,
        recommended_agent_skills,
        skill_fallback_tools: vec![
            "list_guidance_cards".to_string(),
            "get_guidance_card".to_string(),
            "get_agent_skill".to_string(),
            "get_agent_skill_resource".to_string(),
            "get_agent_corpus_status".to_string(),
            "discover_curated_paths".to_string(),
        ],
        bootstrap_steps,
        required_invariants: if knowledge_review { super::guidance_session::knowledge_scope_invariants(hello.guidance_scope) } else { vec![
            "Confirm AgentWelcome.instance.instance_id before acting.".to_string(),
            "Check get_agent_corpus_status at task boundaries, after learning and before authoring; fetch changed skill revisions and their pinned resources. Cloud outage means freshness is unverified.".to_string(),
            "Only the harness curator adds shared knowledge through its authorized Talos3D MCP connection and independent review/release. User agents report CorpusGaps and consume releases. Do not substitute source changes, seed files, direct publication or a component-specific app rebuild. Private project facts remain private project knowledge.".to_string(),
            "Treat get_authoring_guidance from the running instance as authoritative."
                .to_string(),
            "Use curated recipes, parametrics, definitions, and priors when present; report a CorpusGap instead of bluffing missing construction knowledge."
                .to_string(),
            "Use the same structured command/edit-plan path as human interaction; validate geometry and inspect rendered output before declaring success."
                .to_string(),
        ] },
        refresh: AgentWelcomeRefreshInfo {
            knowledge_epoch: None,
            revision_anchor,
            refresh_triggers: vec![
                "reconnect".to_string(),
                "task_change".to_string(),
                "profile_change".to_string(),
                "tools_list_changed".to_string(),
                "missing_or_stale_guidance".to_string(),
                "curated_path_or_corpus_gap_change".to_string(),
            ],
            refresh_tools: vec![
                "negotiate_agent_session".to_string(),
                "get_instance_info".to_string(),
                "get_capability_snapshot".to_string(),
            ],
            notifications_available: false,
            note: "The current substrate has no single authoritative mutable-knowledge epoch or general knowledge-invalidation notification stream. Cache by stable ids and exposed revisions; repeat negotiation on the listed triggers."
                .to_string(),
        },
        warnings,
        guidance_state: None,
        lifecycle_hook_projection: None,
    }
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionProfileSummary {
    pub name: String,
    pub description: String,
    pub tool_count: usize,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionProfileInfo {
    pub active_profile: String,
    /// Whether this call changed the active profile (false when reporting or
    /// re-selecting the already-active profile).
    pub changed: bool,
    /// Tools advertised under the active profile.
    pub tool_count: usize,
    /// Tools in the full surface (`full` profile).
    pub total_tool_count: usize,
    pub available_profiles: Vec<SessionProfileSummary>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct GetEntityRequest {
    pub(super) element_id: u64,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct GetEntitiesRequest {
    pub(super) element_ids: Vec<u64>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct DeleteEntitiesRequest {
    pub(super) element_ids: Vec<u64>,
    /// When true (the default), delete expansion follows capability-owned
    /// semantics such as deleting group members with the group. Set false to
    /// delete only the explicitly listed entity shells.
    #[serde(default = "default_true")]
    pub(super) recursive: bool,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct FrameEntitiesRequest {
    pub(super) element_ids: Vec<u64>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ImportFileRequest {
    pub(super) path: String,
    pub(super) format_hint: Option<String>,
}

/// Explicit schema for `TransformToolRequest::value`: a number (rotate degrees /
/// scale factor / axis move distance) or a 3-number `[x,y,z]` vector (free move).
/// Replaces the type-less schema that `serde_json::Value` would otherwise emit,
/// which strict MCP tool-call serializers drop.
#[cfg(feature = "model-api")]
fn transform_value_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "description": "Number (rotate degrees, scale factor, or axis move distance) or a [x,y,z] array of 3 numbers (free move).",
        "oneOf": [
            { "type": "number" },
            { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
        ]
    })
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransformToolRequest {
    pub element_ids: Vec<u64>,
    pub operation: String,
    pub axis: Option<String>,
    /// rotate: angle in degrees (number); scale: factor (number); move: distance
    /// along `axis` (number) or a free `[dx,dy,dz]` vector (array of 3 numbers).
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "transform_value_schema")
    )]
    pub value: Value,
    /// Optional world-space pivot `[x,y,z]` for `rotate`. When given, the
    /// selection is rotated rigidly about this point (e.g. a wing's junction
    /// corner) instead of the world origin — so a whole assembly orients in
    /// place. Ignored for non-rotate operations.
    #[serde(default)]
    pub pivot: Option<[f64; 3]>,
}

#[cfg(feature = "model-api")]
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PreviewEditPlanRequest {
    request_kind: String,
    #[schemars(schema_with = "crate::plugins::json_schema_shapes::object")]
    parameters: Value,
}
#[cfg(feature = "model-api")]
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct EditPlanIdRequest {
    plan_id: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SetPropertyRequest {
    pub(super) element_id: u64,
    pub(super) property_name: String,
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::any_value")
    )]
    pub(super) value: Value,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ListHandlesRequest {
    pub(super) element_id: u64,
}

/// ADR-026 Phase 6a: read a single BIM property-set value from an
/// authored entity.
#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct BimPropertySetGetRequest {
    pub(super) element_id: u64,
    pub(super) set_name: String,
    pub(super) property_name: String,
}

/// ADR-026 Phase 6a: write a single BIM property-set value on an
/// authored entity. The write is schema-validated against the
/// `PropertySetSchemaRegistry` for the entity's Definition; type
/// mismatches and unknown set/property names are rejected.
#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct BimPropertySetSetRequest {
    pub(super) element_id: u64,
    /// Definition id used to look up the property-set schema. Must
    /// be the id of a Definition that has registered schemas via
    /// `PropertySetSchemaRegistry`.
    pub(super) definition_id: String,
    pub(super) set_name: String,
    pub(super) property_name: String,
    /// Property value, encoded with the standard `PropertyValue`
    /// JSON shape (`{"number": 0.18}` / `{"text": "REI60"}` /
    /// `{"boolean": true}` / `{"integer": 60}` / `{"enum": "A1"}`
    /// / `{"json": ...}`).
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::any_value")
    )]
    pub(super) value: Value,
}

/// ADR-026 Phase 6b: assign a stable BIM exchange identifier to an
/// authored entity if the system slot is currently empty.
#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct BimExchangeIdentityAssignRequest {
    pub(super) element_id: u64,
    /// Exchange system label: `ifc`, `revit`, `dwg`, `cobie`, or a
    /// custom system name.
    pub(super) system: String,
    pub(super) exchange_id: String,
}

/// ADR-026 Phase 6b: read a single BIM exchange identifier.
#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct BimExchangeIdentityGetRequest {
    pub(super) element_id: u64,
    /// Exchange system label: `ifc`, `revit`, `dwg`, `cobie`, or a
    /// custom system name.
    pub(super) system: String,
}

/// ADR-026 Phase 6b: list all exchange identifiers assigned to an entity.
#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct BimExchangeIdentityListRequest {
    pub(super) element_id: u64,
}

/// ADR-026 Phase 6f: write a `VoidDeclaration` into a
/// Definition interface so placing that Definition cuts a void in its
/// host.
#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct BimVoidDeclareForDefinitionRequest {
    pub(super) definition_id: String,
    /// JSON-encoded `VoidDeclaration` (shape, placement, exchange_role).
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::object")
    )]
    pub(super) declaration: Value,
}

/// ADR-026 Phase 6f: plan an atomic void placement.
#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct BimVoidPlanPlacementRequest {
    pub(super) filling_definition: String,
    pub(super) host_element_id: u64,
    pub(super) filling_element_id: u64,
}

/// ADR-026 Phase 6g: assign an entity to a spatial container.
#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct BimSpatialAssignRequest {
    pub(super) child_element_id: u64,
    pub(super) container_element_id: u64,
    /// Kind label of the container (`"storey"`, `"space"`, …). Must
    /// be registered in the `SpatialContainerKindRegistry`.
    pub(super) container_kind: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SetToolbarLayoutRequest {
    pub(super) updates: Vec<ToolbarLayoutUpdate>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct InvokeCommandRequest {
    pub(super) command_id: String,
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::object")
    )]
    pub(super) parameters: Value,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrepareSiteSurfaceRequest {
    #[serde(default)]
    pub source_element_ids: Vec<u64>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub delete_source: bool,
    #[serde(default = "default_true")]
    pub center_at_origin: bool,
    #[serde(default)]
    pub contour_layers: Vec<String>,
    #[serde(default)]
    pub join_tolerance: Option<f32>,
    #[serde(default)]
    pub drape_sample_spacing: Option<f32>,
    #[serde(default)]
    pub max_triangle_area: Option<f32>,
    #[serde(default)]
    pub minimum_angle: Option<f32>,
    #[serde(default)]
    pub contour_interval: Option<f32>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainCutFillAnalysisRequest {
    pub existing_surface_id: u64,
    #[serde(default)]
    pub proposed_surface_id: Option<u64>,
    #[serde(default)]
    pub datum_y: Option<f32>,
    #[serde(default)]
    pub sample_spacing: Option<f32>,
    #[serde(default)]
    pub boundary: Vec<[f32; 2]>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainElevationAtRequest {
    pub x: f32,
    pub z: f32,
}

pub(super) fn default_true() -> bool {
    true
}

fn is_zero(v: &usize) -> bool {
    *v == 0
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct EnterGroupRequest {
    pub(super) element_id: u64,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ListGroupMembersRequest {
    pub(super) element_id: u64,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SetLayerVisibilityRequest {
    pub(super) name: String,
    pub(super) visible: bool,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SetLayerLockedRequest {
    pub(super) name: String,
    pub(super) locked: bool,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct AssignLayerRequest {
    pub(super) element_id: u64,
    pub(super) layer_name: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct CreateLayerRequest {
    pub(super) name: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct RenameLayerRequest {
    pub(super) old_name: String,
    pub(super) new_name: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct DeleteLayerRequest {
    pub(super) name: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct EntityDependenciesRequest {
    pub(super) element_id: u64,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct GetMaterialRequest {
    pub(super) id: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct UpdateMaterialRequest {
    pub(super) id: String,
    #[serde(flatten)]
    pub(super) material: CreateMaterialRequest,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct DeleteMaterialRequest {
    pub(super) id: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct RemoveMaterialRequest {
    pub(super) element_ids: Vec<u64>,
}

// --- Named View request types ---

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ViewSaveRequest {
    pub(super) name: String,
    pub(super) description: Option<String>,
    #[serde(flatten)]
    pub(super) camera: Option<CameraParams>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct ViewRestoreRequest {
    pub(super) name: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct ViewUpdateRequest {
    pub(super) name: String,
    pub(super) new_name: Option<String>,
    pub(super) description: Option<String>,
    #[serde(flatten)]
    pub(super) camera: Option<CameraParams>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct ViewDeleteRequest {
    pub(super) name: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SetSelectionRequest {
    pub(super) element_ids: Vec<u64>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Deserialize)]
pub(super) struct EntityCreationSchemaRequest {
    pub entity_type: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ListSubobjectsRequest {
    pub(super) element_id: u64,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SetSubobjectSelectionRequest {
    pub(super) refs: Vec<SelectableSubobjectRef>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ExpandSubobjectSelectionRequest {
    pub(super) reference: SelectableSubobjectRef,
    pub(super) mode: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ApplySubobjectEditRequest {
    pub(super) reference: SelectableSubobjectRef,
    pub(super) operation: String,
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::object")
    )]
    pub(super) parameters: Value,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct AlignRequest {
    pub(super) element_ids: Vec<u64>,
    pub(super) axis: String,
    pub(super) mode: String,
    pub(super) reference_element_id: Option<u64>,
    pub(super) reference_value: Option<f32>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct DistributeRequest {
    pub(super) element_ids: Vec<u64>,
    pub(super) axis: String,
    pub(super) mode: String,
    pub(super) value: Option<f32>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct SpatialPreviewEntry {
    pub(super) element_id: u64,
    pub(super) current_position: [f32; 3],
    pub(super) proposed_position: [f32; 3],
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SplitBoxFaceRequest {
    pub(super) element_id: u64,
    pub(super) face_id: u32,
    /// Split position from 0.0 to 1.0 along the split axis.
    pub(super) split_position: f32,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct TakeScreenshotRequest {
    /// Optional output path. Omit for a unique capture in the app-owned project directory.
    #[serde(default = "default_screenshot_path")]
    pub(super) path: String,
    /// Include egui app chrome and panels instead of returning the cropped modeling viewport.
    #[serde(default)]
    pub(super) include_ui: bool,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct DeclareElevationIntentRequest {
    /// The building assembly to bind to, when one already exists. OMIT IT to
    /// declare before building anything — the normal case.
    #[serde(default)]
    pub(super) element_id: Option<u64>,
    /// Optional name for the building this describes. Only needed when more
    /// than one intent is pending at once; it is matched against the assembly's
    /// label to decide which description belongs to which building.
    #[serde(default)]
    pub(super) label: Option<String>,
    /// One object per elevation; see the tool description for the fields.
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::object_array")
    )]
    pub(super) elevations: serde_json::Value,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct BindElevationIntentRequest {
    /// The `intent_id` returned by `declare_elevation_intent`.
    pub(super) intent_id: u64,
    /// The building assembly's `assembly_id`.
    pub(super) element_id: u64,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct GetElevationProfileRequest {
    /// Which face to look square on to: north, south, east or west. At
    /// `north_axis_deg = 0` Talos3D uses North = +Z, East = -X, South = -Z,
    /// West = +X.
    pub(super) direction: String,
    /// Sample columns across the elevation width. Defaults to 256.
    #[serde(default)]
    pub(super) resolution: Option<usize>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SetSurfaceDebugRenderRequest {
    /// True to paint every mesh a flat false colour (magenta = no resolved
    /// material); false to restore the authored materials.
    pub(super) enabled: bool,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ExportDrawingRequest {
    /// File path to save the exported drawing. Supports PNG, PDF, SVG, and the `svd` alias.
    #[serde(default = "crate::plugins::drawing_export::default_drawing_export_path")]
    pub(super) path: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct InspectDrawingExportRequest {
    /// Path returned by a drawing export receipt in this session.
    pub(super) path: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ExportDraftingSheetRequest {
    /// File path to save the drafting sheet. Extension decides the format
    /// (svg, pdf, dxf, png).
    pub path: String,
    /// Architectural drawing scale denominator (e.g. 50 for a 1:50 plan).
    /// Defaults to 50 if omitted.
    #[serde(default)]
    pub scale_denominator: Option<f32>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ExportFidelityRequest {
    /// Optional surface id, e.g. drawing.png, drawing.pdf, drawing.svg,
    /// drawing.dxf, or definition_library.json. Omit with `path` to infer from
    /// extension; omit both to list every known export surface.
    #[serde(default)]
    pub(super) surface: Option<String>,
    /// Optional file path whose extension is used to infer the export surface.
    #[serde(default)]
    pub(super) path: Option<String>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct PlaceSheetDimensionRequest {
    /// Paper-mm endpoint A in the current sheet's 2D frame.
    pub a: [f32; 2],
    /// Paper-mm endpoint B.
    pub b: [f32; 2],
    /// Paper-mm offset vector from the midpoint of a..b to the dim line.
    /// Use e.g. `[0, -15]` for "15 mm below" or `[15, 0]` for "15 mm right".
    pub offset: [f32; 2],
    /// Optional dim style name. Defaults to the registry's current default.
    #[serde(default)]
    pub style: Option<String>,
    /// Optional text override. If unset, the dim renders the measured value
    /// using the style's number format.
    #[serde(default)]
    pub text_override: Option<String>,
    /// Drawing scale denominator used to interpret the paper-mm inputs.
    /// Defaults to 50 (i.e. 1:50).
    #[serde(default)]
    pub scale_denominator: Option<f32>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SaveProjectRequest {
    /// Omit to save the current file, or a new file in the app-owned directory
    /// disclosed by get_instance_info.local_project_storage.
    #[serde(default)]
    pub(super) path: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct LoadProjectRequest {
    pub(super) path: String,
}

// --- Clipping Plane request types ---

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ClipPlaneCreateRequest {
    /// Display name for the clipping plane.
    #[serde(default = "default_clip_plane_name")]
    pub(super) name: String,
    /// Point on the plane in world space `[x, y, z]`. Defaults to origin.
    #[serde(default)]
    pub(super) origin: [f32; 3],
    /// Normal pointing toward the visible side `[x, y, z]`. Defaults to `[0,1,0]` (up).
    #[serde(default = "default_clip_plane_normal")]
    pub(super) normal: [f32; 3],
    /// Whether the plane is active immediately. Defaults to `true`.
    #[serde(default = "default_true")]
    pub(super) active: bool,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ClipPlaneUpdateRequest {
    pub(super) element_id: u64,
    pub(super) name: Option<String>,
    pub(super) origin: Option<[f32; 3]>,
    pub(super) normal: Option<[f32; 3]>,
    pub(super) active: Option<bool>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ClipPlaneToggleRequest {
    pub(super) element_id: u64,
    pub(super) active: bool,
}

#[cfg(feature = "model-api")]
fn default_clip_plane_name() -> String {
    "Section".to_string()
}

#[cfg(feature = "model-api")]
fn default_clip_plane_normal() -> [f32; 3] {
    [0.0, 1.0, 0.0]
}

#[cfg(feature = "model-api")]
fn default_screenshot_path() -> String {
    String::new()
}

#[cfg(feature = "model-api")]
async fn wait_for_written_file(
    path: &str,
    wake_handle: &ModelApiRequestSender,
) -> Result<(), String> {
    const ATTEMPTS: usize = 600;
    const POLL_INTERVAL_MS: u64 = 100;
    const STABLE_POLLS_REQUIRED: usize = 3;

    let mut last_size = None;
    let mut stable_polls = 0usize;

    for _ in 0..ATTEMPTS {
        match std::fs::metadata(path).map(|metadata| metadata.len()) {
            Ok(size) if size > 0 => {
                if last_size == Some(size) {
                    stable_polls += 1;
                } else {
                    last_size = Some(size);
                    stable_polls = 1;
                }
                if stable_polls >= STABLE_POLLS_REQUIRED {
                    return Ok(());
                }
            }
            _ => {
                last_size = None;
                stable_polls = 0;
            }
        }
        // Screenshot/export work crosses multiple Bevy render frames. A
        // model-api app may be unfocused, where Winit's desktop low-power mode
        // otherwise waits up to a minute between frames. Explicitly wake each
        // polling interval so one request deterministically reaches disk.
        wake_handle.wake();
        sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
    }

    Err(format!(
        "Viewport export was requested but '{path}' was not written within {} ms",
        ATTEMPTS as u64 * POLL_INTERVAL_MS
    ))
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ToolbarLayoutUpdate {
    pub(super) toolbar_id: String,
    pub(super) dock: Option<String>,
    pub(super) order: Option<u32>,
    pub(super) visible: Option<bool>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct HandlePosition {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) z: f32,
}

#[cfg(feature = "model-api")]
impl From<Vec3> for HandlePosition {
    fn from(position: Vec3) -> Self {
        Self {
            x: position.x,
            y: position.y,
            z: position.z,
        }
    }
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HandleInfo {
    pub(super) id: String,
    pub(super) position: HandlePosition,
    pub(super) kind: String,
    pub(super) label: String,
}

// --- Element class / recipe family types (PP71) ---

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(super) struct CapabilitySnapshotRequest {
    /// Include full ids and a larger gap list for diagnostic sessions.
    #[serde(default)]
    pub(super) expanded: bool,
}

/// Bounded dynamic-knowledge discovery snapshot (PP-DKC-1).
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CapabilitySnapshotInfo {
    pub snapshot_version: u32,
    pub expanded: bool,
    pub size_budget_bytes: usize,
    pub estimated_json_bytes: usize,
    pub summary: CapabilitySnapshotSummary,
    pub computed: CapabilitySnapshotComputed,
    pub evidence_backed: Vec<CapabilitySnapshotFact>,
    pub guidance_overrides: Vec<CapabilitySnapshotFact>,
    pub no_curated_paths: Vec<NoCuratedPathInfo>,
    /// Routing shared by every `no_curated_paths` entry. The route is stated
    /// once instead of repeated per gap, which is the same knowledge at a
    /// fraction of the bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curated_gap_route: Option<CuratedGapRoute>,
    /// Required guidance cards this session has **not** read yet. With an
    /// active guidance session the list is projected through the one
    /// digest-keyed read ledger, so a resource already delivered (inline in
    /// `get_agent_guidance_packet` or through its retrieval tool) is not
    /// re-advertised as outstanding work.
    pub must_read_guidance_card_ids: Vec<String>,
    #[serde(default)]
    pub must_read_agent_skill_ids: Vec<String>,
    /// Required cards whose current revision is already read. Fetching one
    /// again transfers the same bytes twice; a newer revision moves it back to
    /// `must_read_guidance_card_ids`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub already_read_guidance_card_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub already_read_agent_skill_ids: Vec<String>,
    /// Installed cards and skills that are not in the required set for the
    /// negotiated task, each with the reason and its retrieval tool. Nothing
    /// leaves the required set without appearing here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub optional_guidance: Vec<OptionalGuidanceRef>,
    /// Cards the active contract requires before the first model mutation.
    /// They gate mutation, not bootstrap or read-only discovery.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub must_read_before_mutation_card_ids: Vec<String>,
    pub next_tools: Vec<String>,
}

/// A guidance resource that exists but is not a read obligation for this task.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OptionalGuidanceRef {
    /// `guidance_card` or `agent_skill`.
    pub kind: String,
    pub id: String,
    pub reason: OptionalReason,
}

impl OptionalGuidanceRef {
    pub const CARD: &'static str = "guidance_card";
    pub const SKILL: &'static str = "agent_skill";

    pub(super) fn new(kind: &str, (id, reason): (String, OptionalReason)) -> Self {
        Self {
            kind: kind.to_string(),
            id,
            reason,
        }
    }

    /// Packet manifest entry: same key and retrieval shape as a required
    /// resource of the same kind, marked `required: false`.
    pub(super) fn manifest_entry(&self) -> serde_json::Value {
        let (key, tool, argument) = if self.kind == Self::SKILL {
            (skill_key(&self.id), "get_agent_skill", "skill_id")
        } else {
            (card_key(&self.id), "get_guidance_card", "card_id")
        };
        serde_json::json!({
            "key": key,
            "kind": self.kind,
            "id": self.id,
            "required": false,
            "reason": self.reason,
            "retrieval": {"tool": tool, "arguments": {argument: self.id}},
        })
    }
}

impl CapabilitySnapshotInfo {
    /// Replace the skill counts with those of `skills` (the served listing):
    /// procedures in `agent_skill_*`, reference records counted apart.
    pub(super) fn count_agent_skills(
        &mut self,
        skills: &[crate::plugins::agent_skills::AgentSkillSummary],
    ) {
        let (references, procedures): (Vec<_>, Vec<_>) = skills
            .iter()
            .partition(|skill| skill.is_reference_pointer());
        let limit = if self.expanded {
            usize::MAX
        } else {
            self.computed.agent_skill_ids.len().max(12)
        };
        let mut ids: Vec<String> = procedures.iter().map(|skill| skill.id.clone()).collect();
        ids.sort();
        ids.truncate(limit);
        self.summary.agent_skill_count = procedures.len();
        self.summary.agent_skill_reference_record_count = references.len();
        self.summary.agent_skill_shared_count = skills
            .iter()
            .filter(|skill| {
                skill
                    .source_path
                    .as_deref()
                    .is_some_and(|path| path.starts_with("cloud:"))
            })
            .count();
        self.computed.agent_skill_ids = ids;
        self.estimated_json_bytes = serde_json::to_vec(&*self).map_or(0, |bytes| bytes.len());
    }

    pub(super) fn empty(expanded: bool) -> Self {
        Self {
            snapshot_version: 1,
            expanded,
            size_budget_bytes: 16 * 1024,
            estimated_json_bytes: 0,
            summary: CapabilitySnapshotSummary::default(),
            computed: CapabilitySnapshotComputed::default(),
            evidence_backed: Vec::new(),
            guidance_overrides: Vec::new(),
            no_curated_paths: Vec::new(),
            curated_gap_route: None,
            must_read_guidance_card_ids: Vec::new(),
            must_read_agent_skill_ids: Vec::new(),
            already_read_guidance_card_ids: Vec::new(),
            already_read_agent_skill_ids: Vec::new(),
            optional_guidance: Vec::new(),
            must_read_before_mutation_card_ids: Vec::new(),
            next_tools: vec![
                "list_element_classes".into(),
                "select_recipe".into(),
                "request_corpus_expansion".into(),
                "get_harness_incident_status".into(),
                "search_corpus_knowledge".into(),
                "materialize_learned_asset".into(),
                "list_agent_skills".into(),
                "get_agent_skill".into(),
            ],
        }
    }
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CapabilitySnapshotSummary {
    pub element_class_count: usize,
    pub recipe_family_count: usize,
    pub session_recipe_draft_count: usize,
    pub assembly_pattern_draft_count: usize,
    pub parametric_type_count: usize,
    pub catalog_provider_count: usize,
    pub generation_prior_count: usize,
    pub constraint_count: usize,
    pub corpus_gap_count: usize,
    pub source_count: usize,
    pub curated_manifest_count: usize,
    /// Architectural material specifications (`material_spec_ids`); render
    /// materials are counted separately in `material_count`.
    pub material_spec_count: usize,
    /// Render materials served by `list_materials`, compiled and corpus-installed.
    #[serde(default)]
    pub material_count: usize,
    /// Operating-procedure skills listed by `list_agent_skills`.
    #[serde(default)]
    pub agent_skill_count: usize,
    /// Reference-passage skill records, hidden from `list_agent_skills` unless
    /// `include_references=true`. With `agent_skill_count` this is every skill
    /// that listing serves, compiled and shared.
    #[serde(default)]
    pub agent_skill_reference_record_count: usize,
    /// Of those skills, the ones served from the shared corpus; equals
    /// `released_skill_count` in `get_agent_corpus_status` when every released
    /// skill is served.
    #[serde(default)]
    pub agent_skill_shared_count: usize,
    pub no_curated_path_count: usize,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CapabilitySnapshotComputed {
    pub element_class_ids: Vec<String>,
    pub recipe_family_ids: Vec<String>,
    pub session_recipe_draft_ids: Vec<String>,
    pub assembly_pattern_draft_ids: Vec<String>,
    pub parametric_type_ids: Vec<String>,
    pub catalog_provider_ids: Vec<String>,
    pub generation_prior_ids: Vec<String>,
    pub constraint_ids: Vec<String>,
    pub corpus_gap_ids: Vec<String>,
    pub source_ids: Vec<String>,
    pub curated_manifest_ids: Vec<String>,
    pub material_spec_ids: Vec<String>,
    #[serde(default)]
    pub material_ids: Vec<String>,
    #[serde(default)]
    pub agent_skill_ids: Vec<String>,
    /// For each id list above (keyed by its field name), the listed ids served
    /// from the shared corpus, each with its installed revision (content hash)
    /// for `get_knowledge_asset`. A listed id absent here is compiled into the
    /// app or authored in the project.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub corpus_revisions:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    pub maturity_flags: Vec<String>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CapabilitySnapshotFact {
    /// `computed`, `evidence_backed`, or `guidance_override`.
    pub classification: String,
    pub id: String,
    pub summary: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NoCuratedPathInfo {
    pub element_class: String,
    pub missing_artifact_kind: String,
    pub suggested_next_tool: String,
    #[serde(default)]
    pub gap_record_is_terminal: bool,
    /// Carried inline when this gap is the response (`discover_curated_paths`).
    /// A list of gaps states the identical route once in
    /// [`CapabilitySnapshotInfo::curated_gap_route`] instead.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_next_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub completion_criteria: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guidance_card_ids: Vec<String>,
    pub related_installed_or_learned_asset_ids: Vec<String>,
}

/// The one corpus-gap route for a whole list of gaps. Identical per-gap
/// routing, criteria and card ids are stated here once; each entry keeps only
/// what differs (its class, missing artifact kind and related asset ids).
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CuratedGapRoute {
    /// Field this route applies to, so the shared block is unambiguous.
    pub applies_to: String,
    pub suggested_next_tool: String,
    pub gap_record_is_terminal: bool,
    pub required_next_tools: Vec<String>,
    pub completion_criteria: Vec<String>,
    /// Where the relevant guidance card ids are listed in this same response.
    pub guidance_card_id_fields: Vec<String>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ElementClassInfo {
    pub id: String,
    pub label: String,
    pub description: String,
    pub semantic_roles: Vec<String>,
    /// Per-refinement-state obligation ladder: what must be resolved before an
    /// entity of this class can legitimately claim each level. Ordered from
    /// `Conceptual` upward; only states that carry obligations or
    /// promotion-critical claim paths are included. An MCP-only agent reads this
    /// to know the per-level requirements without source access.
    #[serde(default)]
    pub obligations_by_state: Vec<ClassStateObligationsInfo>,
    /// The shared-corpus release this entry is served from; null when it is
    /// compiled into the app or authored in the project.
    #[serde(default)]
    pub corpus_release: Option<crate::plugins::knowledge_cloud::CorpusRelease>,
}

/// The obligations and promotion-critical claim paths an element class requires
/// at one refinement state.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClassStateObligationsInfo {
    /// Refinement state label (`Conceptual` … `FabricationReady`).
    pub refinement_state: String,
    /// Class-minimum obligations that must be resolved by this state.
    pub obligations: Vec<ClassObligationTemplateInfo>,
    /// Claim paths that are promotion-critical at this state (must be grounded
    /// before promotion).
    pub promotion_critical_paths: Vec<String>,
}

/// A single class-minimum obligation template (no live status).
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClassObligationTemplateInfo {
    pub id: String,
    pub role: String,
    pub required_by_state: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecipeParameterInfo {
    pub name: String,
    pub value_schema: serde_json::Value,
    pub default: Option<serde_json::Value>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecipeFamilyInfo {
    pub id: String,
    pub target_class: String,
    pub label: String,
    pub description: String,
    pub supported_refinement_levels: Vec<String>,
    pub parameters: Vec<RecipeParameterInfo>,
    #[serde(default)]
    pub is_session_draft: bool,
    /// True when this family can emit geometry through the named execution path.
    /// Computed from the actual body type + whether the native fn is registered.
    #[serde(default)]
    pub executable: bool,
    /// MCP tool to call to materialise this family, when executable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_path: Option<String>,
    /// The shared-corpus release this entry is served from; null when it is
    /// compiled into the app or authored in the project.
    #[serde(default)]
    pub corpus_release: Option<crate::plugins::knowledge_cloud::CorpusRelease>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecipeRankingInfo {
    pub id: String,
    pub target_class: String,
    pub label: String,
    /// Tie weight — 1.0 for all viable recipes in PP71 (real priors land in PP76).
    pub weight: f32,
    #[serde(default)]
    pub is_session_draft: bool,
    /// True only when this ranking can emit geometry through the named execution path.
    #[serde(default)]
    pub executable: bool,
    /// MCP tool that can materialise this ranking, when executable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_path: Option<String>,
    /// Declared parameters (name, value schema, default) the agent can pass
    /// to `instantiate_recipe`. Surfaced here so a caller can discover the
    /// accepted parameters up front instead of probing by trial-and-error.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<RecipeParameterInfo>,
    /// Set when a bounded response (`discover_curated_paths`) shortened this
    /// lower-ranked entry. The route returns this family's full detail; call it
    /// before `instantiate_recipe` when `fields` includes `parameters`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omitted_detail: Option<OmittedRecipeDetail>,
    /// One-line hint for how to instantiate or materialise this path.
    pub how_to_instantiate: String,
    /// The shared-corpus release this entry is served from; null when it is
    /// compiled into the app or authored in the project.
    #[serde(default)]
    pub corpus_release: Option<crate::plugins::knowledge_cloud::CorpusRelease>,
}

/// A tool call that returns detail a bounded response left out.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DetailRoute {
    pub tool: String,
    pub arguments: serde_json::Value,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OmittedRecipeDetail {
    /// Fields left out (`parameters`) or shortened (`label`).
    pub fields: Vec<String>,
    /// Number of declared parameters left out.
    pub parameter_count: usize,
    pub retrieve: DetailRoute,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecipeDraftInfo {
    pub id: String,
    pub curation: CurationAssetInfo,
    pub label: String,
    pub description: String,
    pub target_class: String,
    pub supported_refinement_levels: Vec<String>,
    pub parameters: Vec<RecipeParameterInfo>,
    pub jurisdiction: Option<String>,
    pub gap_id: Option<String>,
    pub source_passage_refs: Vec<String>,
    #[serde(default)]
    pub evidence_slots: Vec<crate::plugins::knowledge_assets::EvidenceSlot>,
    #[serde(default)]
    pub runtime_claims: Vec<crate::plugins::knowledge_assets::RuntimeCapabilityClaim>,
    pub acquisition_context: serde_json::Value,
    pub draft_script: serde_json::Value,
    pub notes: Vec<String>,
    pub status: String,
    pub consultable: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RefinementStateInfo {
    pub element_id: u64,
    pub state: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ObligationInfo {
    pub id: String,
    pub role: String,
    pub required_by_state: String,
    /// `"Unresolved"`, `"SatisfiedBy:<id>"`, `"Deferred:<reason>"`, or `"Waived:<rationale>"`.
    pub status: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AuthoringProvenanceInfo {
    pub element_id: u64,
    /// `"Unrecorded"` when no component exists; otherwise `"Freeform"`,
    /// `"ViaRecipe:<id>"`, `"Imported:<ref>"`, or `"Refined:<id>"`.
    pub mode: String,
    pub rationale: Option<String>,
    /// Installed corpus asset id, kind and content hash that generated the
    /// entity; absent for compiled-in or hand-authored content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub knowledge_revision: Option<crate::plugins::refinement::KnowledgeRevisionRef>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClaimGroundingEntry {
    pub path: String,
    /// JSON-encoded `Grounding` variant.
    pub grounding: serde_json::Value,
    pub set_at: i64,
    pub set_by: Option<String>,
    /// Always `false` in PP70; PP74 wires in element-class descriptor merge.
    pub is_promotion_critical: bool,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ValidationFindingInfo {
    pub finding_id: String,
    pub entity_element_id: u64,
    pub validator: String,
    pub severity: String,
    pub message: String,
    pub rationale: String,
    pub obligation_id: Option<String>,
    /// Backlink to the source passage that grounds this finding, if the
    /// constraint set one. Agents follow it with `lookup_source_passage` to read
    /// the construction knowledge behind the finding. Carrying it here is what
    /// makes the passage corpus reactively discoverable from a failed check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passage_ref: Option<String>,
}

// --- PP74 response types ---

/// Info for a single registered constraint, returned by `list_constraints`.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConstraintInfo {
    pub id: String,
    pub label: String,
    pub description: String,
    pub default_severity: String,
    pub rationale: String,
    /// Element classes this constraint applies to (empty = all).
    pub element_classes: Vec<String>,
    /// Required refinement state filter (`None` = any state).
    pub required_state: Option<String>,
}

// --- PP75 response types ---

/// Summary of a registered catalog provider, returned by `list_catalog_providers`.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CatalogProviderInfo {
    pub id: String,
    pub label: String,
    pub description: String,
    /// `CatalogCategory::as_str()` — e.g. `"dimensional_lumber"`.
    pub category: String,
    pub region: Option<String>,
    /// `LicenseTag::as_str()` — e.g. `"cc0"`.
    pub license: String,
    pub source_version: String,
    /// Runtime-owned supported filters and declaration probe.
    #[serde(default)]
    pub query_contract: serde_json::Value,
}

/// A single row returned by `catalog_query`.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CatalogRowInfo {
    pub row_id: String,
    /// `CatalogCategory::as_str()`.
    pub category: String,
    pub data: serde_json::Value,
    /// `LicenseTag::as_str()`.
    pub license: String,
    pub source_version: String,
}

// --- PP76 response types ---

/// Summary of a registered generation prior, returned by `list_generation_priors`.
///
/// Does not carry the `prior_fn` closure — use the descriptor directly when
/// you need to evaluate the prior at runtime.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GenerationPriorInfo {
    pub id: String,
    pub label: String,
    pub description: String,
    /// Serialised `PriorScope` as a JSON object (includes `"kind"` discriminant).
    pub scope: serde_json::Value,
    /// `LicenseTag::as_str()` from the descriptor's `source_provenance`.
    pub license: String,
    /// Version label from the descriptor's `source_provenance`.
    pub source_version: String,
    /// The shared-corpus release this entry is served from; null when it is
    /// compiled into the app or authored in the project.
    #[serde(default)]
    pub corpus_release: Option<crate::plugins::knowledge_cloud::CorpusRelease>,
}

// --- PP78 response types ---

/// Serialisable summary of a [`CorpusGap`] entry, returned by corpus-ops MCP tools.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CorpusGapInfo {
    pub id: String,
    pub element_class: Option<String>,
    pub kind: Option<String>,
    pub jurisdiction: Option<String>,
    pub missing_artifact_kind: String,
    pub context: serde_json::Value,
    pub reported_by: String,
    pub reported_at: i64,
    /// Open until a usable knowledge asset is installed and, for authoring tasks,
    /// proven executable. Creating this record is not itself completion.
    pub status: String,
    #[serde(default)]
    pub gap_record_is_terminal: bool,
    #[serde(default)]
    pub required_next_tools: Vec<String>,
    #[serde(default)]
    pub completion_criteria: Vec<String>,
}

/// Serialisable passage lookup result, returned by `lookup_source_passage`.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PassageLookupInfo {
    /// Exact shared legacy snapshot, including its payload and hash. This is
    /// unreviewed migration provenance, never a released cloud revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_snapshot: Option<serde_json::Value>,
    pub scope: String,
    pub trust: String,
    pub passage_ref: String,
    pub text: String,
    pub source: String,
    pub source_version: String,
    pub jurisdiction: Option<String>,
    /// Original recorded license declaration when available; otherwise the tag.
    pub license: String,
    /// Recorded legacy provenance/pack metadata, not independent review proof.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_metadata: Option<serde_json::Value>,
}

/// Explicit unavailable dynamic-rule-pack result from the legacy drafting entry point.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DraftRulePackInfo {
    pub status: String,
    pub executable: bool,
    pub backlink: String,
    pub suggested_next_tool: String,
    pub suggested_arguments: serde_json::Value,
    pub notes: Vec<String>,
}

/// Backlink check summary, returned by `check_rule_pack_backlinks`.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BacklinkCheckReportInfo {
    pub total: usize,
    pub resolved: usize,
    pub broken: Vec<BrokenBacklinkInfo>,
}

/// A single unresolvable backlink entry in a [`BacklinkCheckReportInfo`].
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrokenBacklinkInfo {
    pub constraint_id: String,
    pub passage_ref: String,
}

/// Result of a `preview_promotion` call.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PreviewPromotionResult {
    pub element_id: u64,
    pub would_transition_to: String,
    /// Obligations that would be present after promotion.
    pub obligation_set: Vec<ObligationInfo>,
    /// Validator findings that would be produced after promotion.
    pub findings: Vec<ValidationFindingInfo>,
    pub plan: RefinementPromotionPlanInfo,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RefinementPromotionPlanInfo {
    pub plan_id: String,
    pub base_model_revision: u64,
    pub capability_snapshot_fingerprint: String,
    pub target: RefinementPromotionTargetInfo,
    pub affected_scope: RefinementPromotionScopeInfo,
    pub current_state: String,
    pub target_state: String,
    pub recipe_id: Option<String>,
    pub default_commit_policy: String,
    pub supported_commit_policies: Vec<String>,
    pub changed_entities: Vec<PromotionPlanEntityChangeInfo>,
    pub generated_entities: Vec<PromotionPlanEntityChangeInfo>,
    pub parked_entities: Vec<PromotionPlanEntityChangeInfo>,
    pub removed_entities: Vec<PromotionPlanEntityChangeInfo>,
    pub obligations: Vec<ObligationInfo>,
    pub validators: Vec<PromotionPlanValidatorInfo>,
    pub missing_inputs: Vec<String>,
    pub findings: Vec<ValidationFindingInfo>,
    pub derived_graph_additions: Vec<String>,
    pub resolution_predicate_available: bool,
    pub executable_path_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setting_out_resolution: Option<crate::plugins::refinement::SettingOutResolution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dimension_impact: Option<crate::plugins::refinement::DimensionImpact>,
    #[serde(default)]
    pub corpus_gap_required: bool,
    pub can_commit: bool,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RefinementGoalInfo {
    pub goal: crate::plugins::refinement::RefinementGoal,
    pub coverage: Vec<crate::plugins::refinement::RefinementGoalCoverageEntry>,
    pub target_plans: Vec<RefinementPromotionPlanInfo>,
    pub readback: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SettingOutContractInfo {
    pub element_id: u64,
    pub contract: crate::plugins::refinement::SettingOutContract,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ApplyRefinementGoalResult {
    pub goal_id: String,
    pub status: String,
    pub applied_targets: Vec<u64>,
    pub blocked_targets: Vec<RefinementGoalApplyBlock>,
    pub coverage: Vec<crate::plugins::refinement::RefinementGoalCoverageEntry>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RefinementGoalApplyBlock {
    pub element_id: u64,
    pub reason: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RefinementPromotionTargetInfo {
    pub kind: String,
    pub root_element_id: u64,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RefinementPromotionScopeInfo {
    pub root_element_id: u64,
    pub default_selected_element_ids: Vec<u64>,
    pub editable: bool,
    pub project_wide: bool,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PromotionPlanEntityChangeInfo {
    pub element_id: Option<u64>,
    pub action: String,
    pub reason: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PromotionPlanValidatorInfo {
    pub id: String,
    pub label: String,
    pub role: String,
    pub default_severity: String,
    pub required_state: Option<String>,
}

/// The promotion gate blocked the refinement claim AFTER the recipe body
/// executed: the recipe's geometry WAS created and persists in the model (see
/// the result's `created_element_ids`); only the refinement state did not
/// advance. Do NOT retry the call — that duplicates geometry. Instead resolve
/// each listed obligation with `resolve_obligation`, then call
/// `promote_refinement` again (without the recipe id) to re-run the gate.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PromotionBlockedInfo {
    /// Obligation ids still blocking the target state; each is resolvable via
    /// `resolve_obligation` (the entity already carries the ObligationSet).
    pub unsatisfied_obligations: Vec<String>,
    /// Element that carries the `ObligationSet` — the element to pass to
    /// `resolve_obligation`.
    ///
    /// This is not always the element the caller named. `instantiate_recipe`
    /// moves the recipe's semantics from the root anchor onto the physical
    /// group it creates, so the obligations end up on the group. Without this
    /// field an agent would retry against `root_element_id`, find no
    /// obligations there, and conclude the recovery path was broken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub obligation_element_id: Option<u64>,
    /// Human-readable gate message explaining how to proceed.
    pub message: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PromoteRefinementResult {
    pub element_id: u64,
    pub previous_state: String,
    /// The refinement state the entity now occupies. Equal to
    /// `previous_state` when `promotion_blocked` is set.
    pub new_state: String,
    /// Number of `AuthoringScript` steps executed during this promotion.
    /// Zero when the body was a `NativeFnRef` or no recipe was supplied.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub script_steps_run: usize,
    /// Element ids created by recipe execution during this promotion (script
    /// replay or native `generate`). These persist even when the promotion
    /// gate subsequently blocks (`promotion_blocked` set).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub created_element_ids: Vec<u64>,
    /// Set when the recipe body executed but the obligation gate blocked the
    /// state advance — partial success, not failure. See [`PromotionBlockedInfo`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promotion_blocked: Option<PromotionBlockedInfo>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DemoteRefinementResult {
    pub element_id: u64,
    pub previous_state: String,
    pub new_state: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RefinementBranchApiInfo {
    pub root_element_id: u64,
    pub parent_element_id: u64,
    pub child_element_id: u64,
    pub target_state: String,
    pub recipe_id: Option<String>,
    pub status: String,
    pub basis: crate::plugins::refinement::RefinementBranchBasis,
    pub compatibility: crate::plugins::refinement::RefinementBranchCompatibility,
}

pub type RefinementBranchRebaseResult = crate::plugins::refinement::RefinementBranchRebaseResult;

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DiscardRefinementBranchResult {
    pub parent_element_id: u64,
    pub child_element_id: u64,
    pub discarded_element_ids: Vec<u64>,
}

// --- Refinement request types (PP70) ---

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct RefinementEntityRequest {
    pub(super) element_id: u64,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ClaimGroundingRequest {
    pub(super) element_id: u64,
    pub(super) path: Option<String>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct PromoteRefinementRequest {
    pub(super) element_id: u64,
    pub(super) target_state: String,
    pub(super) recipe_id: Option<String>,
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::optional_object")
    )]
    pub(super) overrides: Option<serde_json::Value>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SetSettingOutContractRequest {
    pub(super) element_id: u64,
    pub(super) contract: crate::plugins::refinement::SettingOutContract,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct RefinementGoalTargetRequest {
    pub(crate) scope: crate::plugins::refinement::RefinementGoalScope,
    pub(crate) element_class: Option<String>,
    pub(crate) target_state: String,
    pub(crate) recipe_id: Option<String>,
    #[serde(default)]
    pub(crate) overrides: serde_json::Value,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CreateRefinementGoalRequest {
    pub(crate) requested_outcomes: Vec<String>,
    pub(crate) targets: Vec<RefinementGoalTargetRequest>,
    #[serde(default)]
    pub(crate) inference_evidence: Vec<crate::plugins::refinement::RefinementInferenceEvidence>,
    #[serde(default)]
    pub(crate) inference_confidence: f32,
    #[serde(default)]
    pub(crate) inference_alternatives:
        Vec<crate::plugins::refinement::RefinementInferenceAlternative>,
    #[serde(default)]
    pub(crate) assumption_refs: Vec<String>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct RefinementGoalIdRequest {
    pub(super) goal_id: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct DemoteRefinementRequest {
    pub(super) element_id: u64,
    pub(super) target_state: String,
    #[serde(default)]
    pub(super) preview_plan_id: Option<String>,
    #[serde(default)]
    pub(super) base_model_revision: Option<u64>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct InspectRefinementBranchesRequest {
    pub(super) element_id: u64,
}

pub type RebaseRefinementBranchRequest = crate::plugins::refinement::RefinementBranchRebaseRequest;

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct RegenerateRefinementBranchRequest {
    pub(super) parent_element_id: u64,
    pub(super) child_element_id: u64,
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::object")
    )]
    pub(super) overrides: serde_json::Value,
    pub(super) confirm_discard_parked_branch: bool,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct DiscardRefinementBranchRequest {
    pub(super) parent_element_id: u64,
    pub(super) child_element_id: u64,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ExplainFindingRequest {
    pub(super) finding_id: String,
}

// --- PP71 request parameter structs ---

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ListRecipeFamiliesRequest {
    /// Filter to this element class id, or omit for all families.
    pub(super) element_class: Option<String>,
    /// Return only the family with this id (for example one named by
    /// `discover_curated_paths` `omitted_detail.retrieve`).
    #[serde(default)]
    pub(super) family_id: Option<String>,
    /// Include session-installed recipe drafts in the response.
    #[serde(default)]
    pub(super) include_session_drafts: bool,
}

/// Request for the `instantiate_recipe` convenience tool.
///
/// Creates a semantic element of `target_class` and immediately runs
/// the named recipe's `generate` function to populate geometry.
#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct InstantiateRecipeRequest {
    /// Recipe family id (from `select_recipe` / `list_recipe_families`).
    pub(super) family_id: String,
    /// Element class of the root semantic entity to create (e.g. `"wall_assembly"`).
    pub(super) target_class: String,
    /// Recipe parameters (e.g. `{"length_mm": 4000, "height_mm": 2700}`).
    /// Driver keys and units are recipe-specific; consult `list_recipe_families`
    /// for the parameter schema.
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(with = "std::collections::BTreeMap<String, serde_json::Value>")
    )]
    pub(super) parameters: serde_json::Value,
    /// Optional placement. `translate` is in **metres** (world coordinates).
    #[serde(default)]
    pub(super) placement: Option<InstantiateRecipePlacement>,
    /// Target refinement state. If omitted, defaults to `Constructible` only
    /// when the recipe supports it; otherwise the lowest declared supported
    /// state is used.
    pub(super) target_state: Option<String>,
}

/// Placement override for `instantiate_recipe`.
#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct InstantiateRecipePlacement {
    /// World-space translation in metres.
    #[serde(default)]
    pub(super) translate: [f64; 3],
    /// Euler angles in degrees (XYZ order), applied to the whole generated
    /// result. The recipe lays out its sub-elements in the host frame, so e.g.
    /// `[0,90,0]` turns an X-running wall into a Z-running one — use this to
    /// place the perpendicular walls of a rectangular building.
    #[serde(default)]
    pub(super) rotate_euler_deg: [f64; 3],
}

/// Response from `instantiate_recipe`.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct InstantiateRecipeResult {
    /// Element id of the root semantic entity that was created.
    pub root_element_id: u64,
    /// Element id of the physical aggregate group containing the root and all
    /// generated elements. Select or transform this id to move the instantiated
    /// structure as a unit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_element_id: Option<u64>,
    /// All element ids created by the recipe `generate` function (may be empty if
    /// the recipe generates no sub-elements, but `root_element_id` is always present).
    pub created_element_ids: Vec<u64>,
    /// The refinement state the root entity now occupies. Stays at the
    /// creation state ("Schematic") when `promotion_blocked` is set.
    pub state: String,
    /// Number of `AuthoringScript` steps executed during instantiation.
    /// Zero for `NativeFnRef`-bodied recipes.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub steps_run_count: usize,
    /// The recipe family id that was used for instantiation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe_id_used: Option<String>,
    /// Validation findings on the root entity after instantiation.
    /// Empty when no validators fire or no recipe was run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<ValidationFindingInfo>,
    /// Set when the recipe executed (geometry above was created and persists)
    /// but the promotion gate blocked the refinement claim — partial success.
    /// Do NOT retry instantiate_recipe (that duplicates geometry); resolve the
    /// listed obligations on `root_element_id`, then re-promote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promotion_blocked: Option<PromotionBlockedInfo>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SelectRecipeRequest {
    pub(super) element_class: String,
    /// Context object — expected keys: `target_state` (required), `jurisdiction` (optional).
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::object")
    )]
    pub(super) context: serde_json::Value,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CuratedPathDiscoveryRequest {
    /// `recipe`, `parametric`, `definition`, or `prior`. Defaults to `recipe`.
    #[serde(default)]
    pub path_kind: Option<String>,
    /// Element class or concept id the caller wants to author.
    #[serde(default)]
    pub element_class: Option<String>,
    /// Natural-language search terms from the authoring prompt. Discovery uses
    /// these to rank matching curated paths without treating generic class
    /// words as discriminators.
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::object")
    )]
    pub context: serde_json::Value,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CuratedPathDiscoveryInfo {
    pub path_kind: String,
    pub element_class: Option<String>,
    pub recipe_rankings: Vec<RecipeRankingInfo>,
    pub parametric_types: Vec<crate::plugins::parametric_mcp::ParametricTypeInfo>,
    pub definition_assets: Vec<DefinitionPathInfo>,
    pub curated_assets: Vec<CuratedAssetPathInfo>,
    pub generation_priors: Vec<GenerationPriorInfo>,
    pub related_asset_ids: Vec<String>,
    pub no_curated_path: Option<NoCuratedPathInfo>,
    /// Present when the requested `element_class` is not a registered semantic
    /// element class but is a recognised native modeling term (e.g. `door` /
    /// `window`, which are authored as `opening` entities, not element classes).
    /// When set, `no_curated_path` is `None`: this is not a corpus gap, it is a
    /// pointer to the existing native path. Keeps discovery in agreement with
    /// the `create_box` / `create_entity` semantic-annotation surface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub non_class_term: Option<NonClassTermInfo>,
    pub suggested_next_tool: String,
    /// Switch to this profile before continuing with the discovered execution path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_profile: Option<String>,
    pub guidance_card_ids: Vec<String>,
    /// Sections this path kind repeats from another kind in compact form.
    /// Each names the kind that serves the full entries and the exact call.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compact_sections: Vec<CompactSectionRef>,
}

/// A discovery section shown in compact form because another path kind owns
/// its full entries. Entry identities and executability are kept here; only
/// the listed fields are left out.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CompactSectionRef {
    pub section: String,
    pub owner_path_kind: String,
    pub entries: usize,
    pub omitted_fields: Vec<String>,
    pub note: String,
    pub retrieve: DetailRoute,
}

impl CuratedPathDiscoveryInfo {
    /// Project recommendations through the same composed catalog used for calls.
    /// A gated path is a profile transition, not a corpus gap or a made-up tool.
    pub(super) fn for_profile(&mut self, profile: CapabilityProfile) {
        let catalog = profile_tool_catalog();
        let required_profile = |tool: &str| {
            if catalog
                .tools_for(profile)
                .iter()
                .any(|entry| entry.name == tool)
            {
                None
            } else {
                CapabilityProfile::ALL
                    .into_iter()
                    .find(|candidate| {
                        catalog
                            .tools_for(*candidate)
                            .iter()
                            .any(|entry| entry.name == tool)
                    })
                    .map(|candidate| candidate.name().to_string())
            }
        };
        if !catalog.router.has_route(&self.suggested_next_tool) {
            self.suggested_next_tool = "get_guidance_card".into();
        } else if let Some(required) = required_profile(&self.suggested_next_tool) {
            self.required_profile = Some(required);
            self.suggested_next_tool = "set_session_profile".into();
        }
        for asset in &mut self.definition_assets {
            if let Some(tool) = asset.instantiate_tool.as_deref() {
                asset.required_profile = required_profile(tool);
                if let Some(required) = &asset.required_profile {
                    asset.how_to_instantiate = format!(
                        "First call set_session_profile with profile {required:?}. {}",
                        asset.how_to_instantiate
                    );
                }
            }
        }
        if let Some(gap) = &mut self.no_curated_path {
            if required_profile(&gap.suggested_next_tool).is_some() {
                gap.suggested_next_tool = "set_session_profile".into();
            }
        }
    }
}

/// Describes a requested term that is not a registered element class but does
/// have a native modeling path. Returned by `discover_curated_paths` instead of
/// a spurious `NoCuratedPath` gap.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NonClassTermInfo {
    pub term: String,
    /// Human/agent-readable explanation of why this is not an element class and
    /// what to do instead.
    pub message: String,
    /// Native entity type(s) this term is authored as (e.g. `["opening"]`).
    pub native_entity_types: Vec<String>,
    /// Curated assembly pattern id(s) that already cover this term.
    pub assembly_pattern_ids: Vec<String>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CuratedAssetPathInfo {
    pub asset_id: String,
    pub manifest_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jurisdiction: Option<String>,
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub target_types: Vec<String>,
    pub executable: bool,
    /// Empty in a compact section (see `compact_sections`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub how_to_use: String,
    /// The shared-corpus release this entry is served from; null when it is
    /// compiled into the app or authored in the project.
    #[serde(default)]
    pub corpus_release: Option<crate::plugins::knowledge_cloud::CorpusRelease>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DefinitionPathInfo {
    pub library_id: String,
    pub library_name: String,
    pub definition_id: String,
    pub name: String,
    pub definition_kind: String,
    /// Registered execution path. None means the current app cannot instantiate it.
    pub instantiate_tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_profile: Option<String>,
    pub how_to_instantiate: String,
    /// Present when this Definition came from a curator release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curator_release: Option<crate::plugins::modeling::definition::CuratorReleaseInfo>,
    /// The shared-corpus release this entry is served from; null when it is
    /// compiled into the app or authored in the project.
    #[serde(default)]
    pub corpus_release: Option<crate::plugins::knowledge_cloud::CorpusRelease>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(super) struct ListGuidanceCardsRequest {
    pub(super) task: Option<String>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct GetGuidanceCardRequest {
    pub(super) card_id: String,
    #[serde(default)]
    pub(super) cursor: Option<String>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(super) struct ListAgentSkillsRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) query: Option<String>,
    #[serde(default)]
    pub(super) tags: Vec<String>,
    /// Also list reference-passage records (no procedure or validation tools;
    /// their passages are served by `search_corpus_knowledge`). Default false.
    #[serde(default)]
    pub(super) include_references: bool,
}

impl From<ListAgentSkillsRequest> for crate::plugins::agent_skills::AgentSkillSearch {
    fn from(request: ListAgentSkillsRequest) -> Self {
        Self {
            query: request.query,
            tags: request.tags,
        }
    }
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct GetAgentSkillRequest {
    pub(super) skill_id: String,
}

pub use crate::plugins::authoring_guidance::GuidanceCardInfo;

// --- PP74 request parameter structs ---

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ListConstraintsRequest {
    /// Optional scope filter. Currently ignored in PP74 (all constraints returned).
    pub(super) scope: Option<String>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct RunValidationV2Request {
    /// Element id to validate, or omit / `null` for whole model.
    pub(super) element_id: Option<u64>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ExplainFindingV2Request {
    pub(super) finding_id: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct PreviewPromotionRequest {
    pub(super) element_id: u64,
    pub(super) target_state: String,
    pub(super) recipe_id: Option<String>,
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::object")
    )]
    pub(super) overrides: serde_json::Value,
}

// --- PP75 request parameter structs ---

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct CatalogQueryRequest {
    /// Id of the provider to query (as returned by `list_catalog_providers`).
    pub(super) provider_id: String,
    /// Equality filters from list_catalog_providers.query_contract. Unknown dynamic fields/types are errors. Provider region is metadata; use probe_catalog_scope for a declaration comparison.
    #[serde(default = "empty_catalog_filter")]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::object")
    )]
    pub(super) filter: serde_json::Value,
}

fn empty_catalog_filter() -> serde_json::Value {
    json!({})
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CatalogScopeProbeRequest {
    pub provider_id: String,
    /// Opaque scope identifier to compare literally with provider-authored metadata.
    pub requested_scope: String,
}

// --- PP76 request parameter structs ---

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(super) struct ListGenerationPriorsRequest {
    /// Optional scope filter. Recognised keys: `element_class` (string),
    /// `claim_path` (string). Absent or empty object returns all priors.
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::optional_object")
    )]
    pub(super) scope_filter: Option<serde_json::Value>,
}

// --- PP78 request parameter structs ---

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(super) struct RequestCorpusExpansionRequest {
    pub(super) element_class: Option<String>,
    pub(super) jurisdiction: Option<String>,
    /// What kind of artifact is missing: `"rule_pack"`, `"catalog"`, `"passage"`,
    /// `"recipe"`, `"definition"` (also spelled `"definition_library"`), …
    pub(super) kind: String,
    /// Free-form rationale for the request.
    pub(super) rationale: String,
}

#[cfg(feature = "model-api")]
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub(super) struct KnowledgeSearchRequest {
    pub query: String,
    /// all (default) includes bundled/project passages; shared requests shared-cloud coverage only.
    #[serde(default)]
    pub scope: Option<String>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct LookupSourcePassageRequest {
    pub(super) passage_ref: String,
    /// Optional immutable cloud revision returned by search_corpus_knowledge.
    #[serde(default)]
    pub(super) content_hash: Option<String>,
    /// Exact shared legacy snapshot identity from curator inspection or a local
    /// lookup. Mutually exclusive with the released cloud content_hash.
    #[serde(default)]
    pub(super) legacy_snapshot_sha256: Option<String>,
}

#[cfg(feature = "model-api")]
impl LookupSourcePassageRequest {
    pub(super) fn verify_local_snapshot(&self, info: &PassageLookupInfo) -> Result<(), String> {
        if let Some(expected) = &self.legacy_snapshot_sha256 {
            if self.content_hash.is_some() {
                return Err(
                    "Choose released content_hash or legacy_snapshot_sha256, not both".into(),
                );
            }
            if info
                .legacy_snapshot
                .as_ref()
                .and_then(|v| v["snapshot_sha256"].as_str())
                != Some(expected.as_str())
            {
                return Err(
                    "Shared legacy passage snapshot unavailable or changed; no revision fallback"
                        .into(),
                );
            }
        }
        Ok(())
    }
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct DraftRulePackRequest {
    /// The passage ref / chunk id to anchor the skeleton.
    pub(super) chunk_id: String,
    /// The element class the validator will apply to.
    pub(super) element_class: String,
}

// --- PP92 request parameter structs ---

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(super) struct ListRecipeDraftsRequest {
    pub(super) target_class: Option<String>,
    pub(super) status: Option<String>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct GetRecipeDraftRequest {
    pub(super) recipe_draft_id: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SaveRecipeDraftRequest {
    pub(super) recipe_draft_id: Option<String>,
    /// Curation semantic scope. Defaults to project so acquired knowledge can
    /// survive project save/load and later MCP sessions.
    pub(super) scope: Option<String>,
    pub(super) label: String,
    pub(super) description: String,
    pub(super) target_class: String,
    #[serde(default)]
    pub(super) supported_refinement_levels: Vec<String>,
    #[serde(default)]
    pub(super) parameters: Vec<RecipeParameterInfo>,
    pub(super) jurisdiction: Option<String>,
    pub(super) gap_id: Option<String>,
    #[serde(default)]
    pub(super) source_passage_refs: Vec<String>,
    #[serde(default)]
    pub(super) evidence_slots: Vec<crate::plugins::knowledge_assets::EvidenceSlot>,
    #[serde(default)]
    pub(super) runtime_claims: Vec<crate::plugins::knowledge_assets::RuntimeCapabilityClaim>,
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::object")
    )]
    pub(super) acquisition_context: serde_json::Value,
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::any_value")
    )]
    pub(super) draft_script: serde_json::Value,
    #[serde(default)]
    pub(super) notes: Vec<String>,
    pub(super) status: Option<String>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SetRecipeDraftStatusRequest {
    pub(super) recipe_draft_id: String,
    pub(super) status: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(super) struct ListAssemblyPatternDraftsRequest {
    pub(super) target_type: Option<String>,
    pub(super) status: Option<String>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct GetAssemblyPatternDraftRequest {
    pub(super) assembly_pattern_draft_id: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SaveAssemblyPatternDraftRequest {
    pub(super) assembly_pattern_draft_id: Option<String>,
    /// Curation semantic scope. Defaults to project so acquired knowledge can
    /// survive project save/load and later MCP sessions.
    pub(super) scope: Option<String>,
    pub(super) label: String,
    pub(super) description: String,
    #[serde(default)]
    pub(super) target_types: Vec<String>,
    pub(super) axis: String,
    #[serde(default)]
    pub(super) layers: Vec<AssemblyPatternLayerInfo>,
    #[serde(default)]
    pub(super) relation_rules: Vec<AssemblyPatternRelationRuleInfo>,
    #[serde(default)]
    pub(super) root_layer_ids: Vec<String>,
    #[serde(default)]
    pub(super) requires_support_path: bool,
    #[serde(default)]
    pub(super) tags: Vec<String>,
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::object")
    )]
    pub(super) parameter_schema: serde_json::Value,
    pub(super) jurisdiction: Option<String>,
    pub(super) gap_id: Option<String>,
    #[serde(default)]
    pub(super) source_passage_refs: Vec<String>,
    #[serde(default)]
    pub(super) evidence_slots: Vec<crate::plugins::knowledge_assets::EvidenceSlot>,
    #[serde(default)]
    pub(super) runtime_claims: Vec<crate::plugins::knowledge_assets::RuntimeCapabilityClaim>,
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::object")
    )]
    pub(super) acquisition_context: serde_json::Value,
    #[serde(default)]
    pub(super) notes: Vec<String>,
    pub(super) status: Option<String>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SetAssemblyPatternDraftStatusRequest {
    pub(super) assembly_pattern_draft_id: String,
    pub(super) status: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MaterializeLearnedAssetRequest {
    pub(super) asset_id: String,
    #[serde(default)]
    pub(super) overrides: std::collections::BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) placement: Option<crate::relational::registry::Placement>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MaterializeLearnedAssetResult {
    pub asset_id: String,
    pub execution_path: String,
    pub element_ids: Vec<u64>,
    pub evidence_backed_claim_ids: Vec<String>,
    pub last_verified: i64,
}

// --- Assembly / Relation request types ---

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateAssemblyRequest {
    pub assembly_type: String,
    pub label: String,
    pub members: Vec<AssemblyMemberRefRequest>,
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::object")
    )]
    pub parameters: Value,
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::object")
    )]
    pub metadata: Value,
    #[serde(default)]
    pub relations: Vec<CreateRelationRequest>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddAssemblyMembersRequest {
    /// The semantic assembly (`assembly_id` from create_assembly).
    pub assembly_id: u64,
    /// Members to append, each with its role. Repeating an existing
    /// target+role pair is a no-op.
    pub members: Vec<AssemblyMemberRefRequest>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AddAssemblyMembersResult {
    pub assembly_id: u64,
    pub added: usize,
    pub member_count: usize,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssemblyMemberRefRequest {
    pub target: u64,
    pub role: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SemanticAssemblyFromSelectionPreviewRequest {
    /// Optional explicit source ids. Empty means the current selection.
    #[serde(default)]
    pub element_ids: Vec<u64>,
    /// Optional search text used to rank assembly type options.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// Optional assembly type whose member roles should be returned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assembly_type: Option<String>,
    /// Expand selected groups to recursive leaf members. Defaults to true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expand_groups: Option<bool>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateSemanticAssemblyFromSelectionRequest {
    pub assembly_type: String,
    pub member_role: String,
    /// Optional label. Defaults to the assembly type label plus member count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Optional explicit source ids. Empty means the current selection.
    #[serde(default)]
    pub element_ids: Vec<u64>,
    /// Expand selected groups to recursive leaf members. Defaults to true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expand_groups: Option<bool>,
    /// Add SemanticIntent.parameters.component_role to each member. Defaults to true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotate_members: Option<bool>,
    /// Override the member component role annotation. Defaults to member_role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component_role: Option<String>,
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::object")
    )]
    pub parameters: Value,
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::object")
    )]
    pub metadata: Value,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRelationRequest {
    pub source: u64,
    pub target: u64,
    #[serde(rename = "type")]
    pub relation_type: String,
    #[serde(default)]
    pub parameters: Value,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct GetAssemblyRequest {
    pub(super) element_id: u64,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ListLevelsRequest {
    /// Only this level_datum.
    pub(super) datum: Option<u64>,
    /// Only levels holding memberships of this member.
    pub(super) member: Option<u64>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct QueryRelationsRequest {
    pub(super) source: Option<u64>,
    pub(super) target: Option<u64>,
    pub(super) relation_type: Option<String>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ListAssemblyMembersRequest {
    pub(super) element_id: u64,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct DefinitionGetRequest {
    pub(super) definition_id: String,
    #[serde(default)]
    pub(super) library_id: Option<String>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct DefinitionDraftIdRequest {
    pub(super) draft_id: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct DefinitionLibraryGetRequest {
    pub(super) library_id: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct DefinitionLibraryPathRequest {
    pub(super) path: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct DefinitionLibraryExportRequest {
    pub(super) library_id: String,
    pub(super) path: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct OccurrenceUpdateOverridesRequest {
    pub(super) element_id: u64,
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::object")
    )]
    pub(super) overrides: Value,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OccurrenceMakeUniqueRequest {
    pub(super) element_id: u64,
    pub(super) name: Option<String>,
    #[serde(default = "default_copy_definition_dependencies")]
    pub(super) copy_dependencies: bool,
}

#[cfg(feature = "model-api")]
fn default_copy_definition_dependencies() -> bool {
    true
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct OccurrenceResolveRequest {
    pub(super) element_id: u64,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidateHostFitRequest {
    pub(super) contract_kind: String,
    pub(super) host_element_id: u64,
    pub(super) hosted_element_id: u64,
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::object")
    )]
    pub(super) contract_parameters: Value,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidateDefinitionHostContractRequest {
    pub(super) definition_id: String,
    pub(super) contract_kind: String,
    pub(super) host_element_id: u64,
    pub(super) hosted_element_id: u64,
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::object")
    )]
    pub(super) contract_parameters: Value,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct ArrayCreateLinearRequest {
    /// Source entity ID to array.
    pub(super) source: u64,
    /// Number of copies (includes the original). Minimum 2.
    pub(super) count: u32,
    /// Spacing vector [x, y, z] — direction × distance between successive copies.
    pub(super) spacing: [f32; 3],
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct ArrayCreatePolarRequest {
    /// Source entity ID to array.
    pub(super) source: u64,
    /// Number of copies (includes the original). Minimum 2.
    pub(super) count: u32,
    /// Rotation axis [x, y, z]. Defaults to [0, 1, 0] (Y axis).
    pub(super) axis: Option<[f32; 3]>,
    /// Total sweep angle in degrees. Defaults to 360.0 (full circle).
    pub(super) total_angle_degrees: Option<f32>,
    /// Centre point of rotation [x, y, z]. Defaults to [0, 0, 0].
    pub(super) center: Option<[f32; 3]>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct ArrayUpdateRequest {
    /// Element ID of the array node to update.
    pub(super) element_id: u64,
    /// New copy count (minimum 2).
    pub(super) count: Option<u32>,
    /// New spacing vector [x, y, z] (linear array only).
    pub(super) spacing: Option<[f32; 3]>,
    /// New rotation axis [x, y, z] (polar array only).
    pub(super) axis: Option<[f32; 3]>,
    /// New total angle in degrees (polar array only).
    pub(super) total_angle_degrees: Option<f32>,
    /// New centre of rotation [x, y, z] (polar array only).
    pub(super) center: Option<[f32; 3]>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct ArrayEntityRequest {
    /// Element ID of the array node.
    pub(super) element_id: u64,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct MirrorCreateRequest {
    /// Source entity ID to mirror.
    pub(super) source: u64,
    /// Mirror plane shortcut: "XY", "XZ", or "YZ". Takes priority over plane_origin/plane_normal.
    pub(super) plane: Option<String>,
    /// Mirror plane origin [x, y, z]. Used when `plane` is not set.
    pub(super) plane_origin: Option<[f32; 3]>,
    /// Mirror plane normal [x, y, z]. Used when `plane` is not set.
    pub(super) plane_normal: Option<[f32; 3]>,
    /// Whether to merge vertices at the seam (default: false).
    #[serde(default)]
    pub(super) merge: bool,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct MirrorUpdateRequest {
    /// Element ID of the MirrorNode to update.
    pub(super) element_id: u64,
    /// Mirror plane shortcut: "XY", "XZ", or "YZ".
    pub(super) plane: Option<String>,
    /// Mirror plane origin [x, y, z].
    pub(super) plane_origin: Option<[f32; 3]>,
    /// Mirror plane normal [x, y, z].
    pub(super) plane_normal: Option<[f32; 3]>,
    /// Whether to merge vertices at the seam.
    pub(super) merge: Option<bool>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct MirrorEntityRequest {
    /// Element ID of the MirrorNode.
    pub(super) element_id: u64,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub(super) struct GetAgentSkillResourceRequest {
    pub content_hash: String,
    pub path: String,
}

#[cfg(feature = "model-api")]
#[tool_router(router = tool_router)]
impl ModelApiServer {
    #[tool(
        name = "list_project_knowledge",
        description = "List private project/session passages and learned recipes separately from shipped corpus (curation/full profile). Bounded index only; use returned next tools for content. This does not publish or share anything."
    )]
    pub(super) async fn list_project_knowledge_tool(
        &self,
        Parameters(request): Parameters<ProjectKnowledgeIndexRequest>,
    ) -> Result<CallToolResult, McpError> {
        let index = self
            .round_trip(|response| ModelApiRequest::ListProjectKnowledge { request, response })
            .await
            .map_err(|e| McpError::internal_error(e, None))?;
        json_tool_result(index)
    }

    #[tool(
        name = "get_instance_info",
        description = "Get runtime identification for this Talos3D instance, including instance_id, MCP HTTP port, URL, registry manifest path, and pid."
    )]
    pub(super) async fn get_instance_info_tool(&self) -> Result<CallToolResult, McpError> {
        let info = self
            .request_get_instance_info()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(info)
    }

    #[tool(
        name = "negotiate_agent_session",
        description = "Negotiate a Talos3D-native agent session after transport authentication. Send client capabilities, task, and optional requested profile; receive a compact live welcome containing exact instance identity, active/available profiles, honest security assurance, capability snapshot, required guidance, optional skill recommendations, ordered bootstrap steps, and refresh triggers. This call reports the authentication already enforced by the transport; it does not silently switch profiles or establish delegated user identity."
    )]
    pub(super) async fn negotiate_agent_session_tool(
        &self,
        Parameters(hello): Parameters<AgentHello>,
    ) -> Result<CallToolResult, McpError> {
        let instance = self
            .request_get_instance_info()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        let context = GuidanceTaskContext {
            task: hello.task.clone(),
            element_classes: hello.element_classes.clone(),
        };
        let snapshot = self
            .request_get_capability_snapshot(false, context.clone())
            .await;
        let (skills, cloud_status) = self
            .cloud_skill_list(crate::plugins::agent_skills::AgentSkillSearch::default())
            .await;
        let loopback = matches!(
            instance.http_host.as_str(),
            "127.0.0.1" | "::1" | "localhost"
        );
        let security = self.transport_security.session_info(loopback);
        let mut welcome = assemble_agent_welcome(
            hello,
            instance,
            self.profile_state.get(),
            snapshot,
            skills,
            security,
        );
        let mut guidance_state = self.guidance_state.start_scoped(
            welcome.refresh.revision_anchor.clone(),
            welcome.hello.task.clone(),
            welcome.required_guidance_card_ids.clone(),
            welcome
                .capability_snapshot
                .must_read_agent_skill_ids
                .clone(),
            welcome.required_invariants.clone(),
            welcome.hello.guidance_scope,
        );
        self.guidance_state.set_task_selection(
            context,
            welcome.capability_snapshot.optional_guidance.clone(),
        );
        self.guidance_state.set_mutation_prerequisites(
            welcome
                .capability_snapshot
                .must_read_before_mutation_card_ids
                .clone(),
        );
        // The welcome states the invariants once, at top level. The live state
        // keeps them for `get_agent_guidance_state` and hook rehydration.
        guidance_state.required_invariants = Vec::new();
        welcome.guidance_state = Some(guidance_state);
        if welcome.hello.supports.lifecycle_hooks {
            welcome.lifecycle_hook_projection = Some(LifecycleHookProjection::codex());
        }
        let mut value = serde_json::to_value(welcome)
            .map_err(|e| McpError::internal_error(e.to_string(), None))?;
        value["cloud_corpus"] = cloud_status;
        value["curation"] = self.curation_status(true, None, None).await;
        json_tool_result(value)
    }

    #[tool(
        name = "get_agent_guidance_packet",
        description = "Load the canonical guidance and every required card/skill once, after negotiate_agent_session. The first page has a manifest of required resources (key, sha256, retrieval tool); pages carry whole resources or ordered semantic parts. Resources in completed_resource_keys are read; do not fetch them again. Follow next_tool/next_arguments until delivery_complete. No filesystem tools are needed."
    )]
    pub(super) async fn get_agent_guidance_packet_tool(
        &self,
        Parameters(params): Parameters<GuidanceDeliveryRequest>,
    ) -> Result<CallToolResult, McpError> {
        let Some(state) = self.guidance_state.snapshot() else {
            return Err(McpError::invalid_params(
                "no active guidance session; call negotiate_agent_session first",
                None,
            ));
        };
        let session_id = Some(state.guidance_session_id.clone());
        if let Some(cursor) = params.cursor {
            let page = self
                .guidance_delivery
                .resume(
                    GuidanceDeliveryKind::Packet,
                    session_id.clone(),
                    "",
                    &cursor,
                )
                .map_err(|e| McpError::invalid_params(e, None))?;
            return self.guidance_delivery_result(page, session_id, None);
        }
        self.guidance_state
            .check_session(session_id.as_deref())
            .map_err(|e| McpError::invalid_params(e, None))?;
        let guidance = self
            .request_get_authoring_guidance()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        let available = !guidance.is_empty();
        let authoring = state.scope == super::guidance_session::GuidanceScope::Authoring;
        let mut resources = vec![if authoring {
            GuidanceResource::new(
                GUIDANCE_KEY.into(),
                "authoring_guidance",
                guidance.guidance_id.clone(),
                serde_json::json!({"tool": "get_authoring_guidance"}),
                guidance.canonical_contract(),
            )
        } else {
            GuidanceResource::new(
                GUIDANCE_KEY.into(),
                "knowledge_contract",
                format!("{:?}", state.scope).to_ascii_lowercase(),
                serde_json::json!({"tool": "get_agent_guidance_packet"}),
                serde_json::json!({
                    "guidance_id": if state.scope == super::guidance_session::GuidanceScope::KnowledgeUse { "talos3d.knowledge-use" } else { "talos3d.knowledge-review" },
                    "version": 1,
                    "scope": state.scope,
                    "authoring_guidance_revision": {"id": guidance.guidance_id, "version": guidance.version},
                    "prompt_text": super::guidance_session::knowledge_scope_invariants(state.scope).join("\n\n"),
                    "on_demand_tools": ["list_guidance_cards", "get_guidance_card", "list_agent_skills", "get_agent_skill", "get_agent_corpus_status"],
                }),
            )
        }];
        let mut unavailable = Vec::new();
        for card_id in self.guidance_state.required_cards() {
            match self.request_get_guidance_card(card_id.clone()).await {
                Ok(card) => resources.push(GuidanceResource::new(
                    card_key(&card_id),
                    "guidance_card",
                    card_id.clone(),
                    serde_json::json!({"tool": "get_guidance_card", "arguments": {"card_id": card_id}}),
                    serde_json::to_value(card)
                        .map_err(|e| McpError::internal_error(e.to_string(), None))?,
                )),
                Err(error) => unavailable.push((card_key(&card_id), card_id, error)),
            }
        }
        for skill_id in self.guidance_state.required_skills() {
            match self.agent_skill_value(skill_id.clone()).await {
                Ok(skill) => resources.push(GuidanceResource::new(
                    skill_key(&skill_id),
                    "agent_skill",
                    skill_id.clone(),
                    serde_json::json!({"tool": "get_agent_skill", "arguments": {"skill_id": skill_id}}),
                    skill,
                )),
                Err(error) => unavailable.push((skill_key(&skill_id), skill_id, error.message.to_string())),
            }
        }
        self.guidance_state
            .observe_revisions(
                session_id.as_deref(),
                resources
                    .iter()
                    .map(|r| (r.key.as_str(), r.digest.as_str())),
            )
            .map_err(|e| McpError::invalid_params(e, None))?;
        let mut manifest = resources
            .iter()
            .map(|resource| resource.manifest_entry(true))
            .collect::<Vec<_>>();
        for (key, id, error) in unavailable {
            self.guidance_state
                .mark_unavailable(session_id.as_deref(), &key, error.clone())
                .map_err(|e| McpError::invalid_params(e, None))?;
            manifest.push(serde_json::json!({
                "key": key, "id": id, "required": true, "available": false,
                "error": error, "next_tool": "report_harness_incident",
            }));
        }
        if authoring {
            manifest.extend(
                self.guidance_state
                    .optional_guidance()
                    .iter()
                    .map(OptionalGuidanceRef::manifest_entry),
            );
            // Cards required before the first mutation are listed by identity,
            // not inlined: they gate model edits, not the bootstrap.
            for card_id in self.guidance_state.mutation_prerequisites() {
                let key = card_key(&card_id);
                match self.request_get_guidance_card(card_id.clone()).await {
                    Ok(card) => {
                        let resource = GuidanceResource::new(
                            key.clone(),
                            "guidance_card",
                            card_id.clone(),
                            serde_json::json!({"tool": "get_guidance_card", "arguments": {"card_id": card_id}}),
                            serde_json::to_value(card)
                                .map_err(|e| McpError::internal_error(e.to_string(), None))?,
                        );
                        self.guidance_state
                            .observe_revisions(
                                session_id.as_deref(),
                                [(resource.key.as_str(), resource.digest.as_str())],
                            )
                            .map_err(|e| McpError::invalid_params(e, None))?;
                        let mut entry = resource.manifest_entry(false);
                        entry["required_before"] = serde_json::json!("first_model_mutation");
                        manifest.push(entry);
                    }
                    Err(error) => {
                        self.guidance_state
                            .mark_unavailable(session_id.as_deref(), &key, error.clone())
                            .map_err(|e| McpError::invalid_params(e, None))?;
                        manifest.push(serde_json::json!({
                            "key": key, "id": card_id, "required": false,
                            "required_before": "first_model_mutation", "available": false,
                            "error": error, "next_tool": "report_harness_incident",
                        }));
                    }
                }
            }
        }
        let header = serde_json::to_value(AgentGuidancePacket {
            contract: "talos3d.agent-guidance-packet".to_string(),
            contract_version: 2,
            authoritative_guidance_available: available,
            manifest,
            composition: serde_json::json!({
                "resources": resources.len(),
                "resource_bytes": resources.iter().map(|r| r.bytes).sum::<usize>(),
            }),
        })
        .map_err(|e| McpError::internal_error(e.to_string(), None))?;
        let serde_json::Value::Object(header) = header else {
            unreachable!("packet header serializes as an object")
        };
        let page = self
            .guidance_delivery
            .begin(
                GuidanceDeliveryKind::Packet,
                session_id.clone(),
                "",
                header,
                resources,
                available,
            )
            .map_err(|e| McpError::internal_error(e, None))?;
        self.guidance_delivery_result(page, session_id, Some(available))
    }

    #[tool(
        name = "get_agent_guidance_state",
        description = "Return the compact current phase, satisfied/blocking obligations, and exact next MCP actions for the active guidance session. Use after task/profile changes, a blocked call, reconnect, or context compaction; it does not repeat the full guidance corpus."
    )]
    pub(super) async fn get_agent_guidance_state_tool(
        &self,
        Parameters(_params): Parameters<GuidanceStateRequest>,
    ) -> Result<CallToolResult, McpError> {
        let state = self.guidance_state.snapshot().ok_or_else(|| {
            McpError::invalid_params(
                "no active guidance session; call negotiate_agent_session first",
                None,
            )
        })?;
        let mut value = serde_json::to_value(state)
            .map_err(|error| McpError::internal_error(error.to_string(), None))?;
        value["curation"] = self.curation_status(false, None, None).await;
        structured_json_tool_result(value)
    }

    #[tool(
        name = "agent_guidance_preflight",
        description = "Codex lifecycle-hook projection for PreToolUse. Pass the proposed Talos3D tool name/input; returns the Codex hook decision shape plus compact live guidance. This is an ergonomic guard only—the Model API repeats admission server-side."
    )]
    pub(super) async fn agent_guidance_preflight_tool(
        &self,
        Parameters(params): Parameters<GuidancePreflightRequest>,
    ) -> Result<CallToolResult, McpError> {
        let proposed_tool = hook_tool_name(&params.proposed_tool);
        let payload = if let Some(block) = self.guidance_state.hook_preflight(proposed_tool) {
            serde_json::json!({
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "deny",
                    "permissionDecisionReason": block.reason,
                    "additionalContext": block.guidance_state.compact_context,
                }
            })
        } else {
            let context = self
                .guidance_state
                .snapshot()
                .map(|state| state.compact_context)
                .unwrap_or_else(|| {
                    "No guidance session is active; negotiate before any model mutation."
                        .to_string()
                });
            serde_json::json!({
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "additionalContext": context,
                }
            })
        };
        structured_json_tool_result(payload)
    }

    #[tool(
        name = "agent_guidance_after_compact",
        description = "Codex lifecycle-hook projection for PostCompact. Returns a bounded additionalContext payload that rehydrates the current Talos3D instance revision, phase, obligations, and exact next action."
    )]
    pub(super) async fn agent_guidance_after_compact_tool(
        &self,
        Parameters(_params): Parameters<GuidanceStateRequest>,
    ) -> Result<CallToolResult, McpError> {
        let context = self
            .guidance_state
            .snapshot()
            .map(|state| state.compact_context)
            .unwrap_or_else(|| {
                "No Talos3D guidance session is active. Call negotiate_agent_session before model mutation."
                    .to_string()
            });
        structured_json_tool_result(serde_json::json!({
            "hookSpecificOutput": {
                "hookEventName": "PostCompact",
                "additionalContext": context,
            }
        }))
    }

    #[tool(
        name = "agent_guidance_completion_check",
        description = "Codex lifecycle-hook projection for Stop. If the active session authored model state but lacks the required structured checks or rendered evidence, returns a continuation decision with the exact missing work."
    )]
    pub(super) async fn agent_guidance_completion_check_tool(
        &self,
        Parameters(params): Parameters<GuidanceCompletionRequest>,
    ) -> Result<CallToolResult, McpError> {
        if !params.stop_hook_active {
            if let Some(block) = self.guidance_state.completion_block() {
                return structured_json_tool_result(serde_json::json!({
                    "decision": "block",
                    "reason": block.reason,
                    "hookSpecificOutput": {
                        "hookEventName": "Stop",
                        "additionalContext": block.guidance_state.compact_context,
                    }
                }));
            }
        }
        let context = self
            .guidance_state
            .snapshot()
            .map(|state| state.compact_context)
            .unwrap_or_else(|| "No active Talos3D guidance session.".to_string());
        structured_json_tool_result(serde_json::json!({
            "continue": true,
            "hookSpecificOutput": {
                "hookEventName": "Stop",
                "additionalContext": context,
            }
        }))
    }

    #[tool(
        name = "set_session_profile",
        description = "Switch (or report) this session's capability profile, which gates the \
            advertised MCP tool surface. Profiles: 'authoring' (default; the standard \
            authoring loop), 'inspection' (read-only inspection + validation + capture), \
            'curation' (knowledge curation: drafts, libraries, specs, passages, legacy inspection and candidate evaluation), \
            'ux-automation' (UI/view/clip-plane/toolbar automation), 'focused-authoring' (bounded semantic/curated loop), 'full' (every tool). \
            Omit 'profile' to report the current profile without changing it. On change the \
            stdio emits tools/list_changed; HTTP clients should re-fetch tools/list."
    )]
    pub(super) async fn set_session_profile_tool(
        &self,
        Parameters(params): Parameters<SetSessionProfileRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let before = self.profile_state.get();
        let result = self.set_session_profile_without_peer(params).await?;
        #[cfg(not(target_arch = "wasm32"))]
        if before != self.profile_state.get()
            && context
                .extensions
                .get::<axum::http::request::Parts>()
                .is_none()
        {
            let _ = context.peer.notify_tool_list_changed().await;
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (context, before);
        Ok(result)
    }

    async fn set_session_profile_without_peer(
        &self,
        params: SetSessionProfileRequest,
    ) -> Result<CallToolResult, McpError> {
        let mut changed = false;
        if let Some(requested) = params.profile.as_deref() {
            let profile = CapabilityProfile::from_name(requested).ok_or_else(|| {
                McpError::invalid_params(
                    format!(
                        "unknown capability profile {requested:?}; known profiles: {}",
                        CapabilityProfile::ALL
                            .map(CapabilityProfile::name)
                            .join(", ")
                    ),
                    None,
                )
            })?;
            changed = self.profile_state.set(profile);
            // HTTP callers re-fetch tools/list from the explicit changed result.
            // This also supports clients without a standalone SSE listener.
        }
        let catalog = profile_tool_catalog();
        let active = self.profile_state.get();
        json_tool_result(SessionProfileInfo {
            active_profile: active.name().to_string(),
            changed,
            tool_count: catalog.tools_for(active).len(),
            total_tool_count: catalog.tools_for(CapabilityProfile::Full).len(),
            available_profiles: CapabilityProfile::ALL
                .map(|profile| SessionProfileSummary {
                    name: profile.name().to_string(),
                    description: profile.description().to_string(),
                    tool_count: catalog.tools_for(profile).len(),
                })
                .to_vec(),
        })
    }

    #[tool(
        name = "list_entities",
        description = "List all authored entities in the model."
    )]
    pub(super) async fn list_entities_tool(&self) -> Result<CallToolResult, McpError> {
        let entities = self
            .request_list_entities()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(entities)
    }

    #[tool(
        name = "get_entity",
        description = "Get a full entity snapshot by element ID."
    )]
    pub(super) async fn get_entity_tool(
        &self,
        Parameters(params): Parameters<GetEntityRequest>,
    ) -> Result<CallToolResult, McpError> {
        let snapshot = self
            .request_get_entity(params.element_id)
            .await
            .map_err(|error| McpError::internal_error(error, None))?
            .ok_or_else(|| {
                McpError::invalid_params(format!("entity {} not found", params.element_id), None)
            })?;
        json_tool_result(snapshot)
    }

    #[tool(
        name = "list_edit_requests",
        description = "Discover capability-owned semantic edit requests and their typed schemas. Preview a request, inspect its exact captured plan, then apply its plan_id."
    )]
    pub(super) async fn list_edit_requests_tool(&self) -> Result<CallToolResult, McpError> {
        let parameters = Value::Null;
        let value = self
            .round_trip(|response| ModelApiRequest::EditPlan {
                action: "list".into(),
                parameters,
                response,
            })
            .await
            .map_err(|e| McpError::internal_error(e, None))?
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "preview_edit_plan",
        description = "Capture an immutable edit candidate through the same semantic modifiers as the viewport. Does not mutate the authored model. Returns exact snapshots, digest, base revision and admissibility; geometry_reviewed remains false."
    )]
    pub(super) async fn preview_edit_plan_tool(
        &self,
        Parameters(params): Parameters<PreviewEditPlanRequest>,
    ) -> Result<CallToolResult, McpError> {
        let parameters = serde_json::to_value(params)
            .map_err(|e| McpError::invalid_params(e.to_string(), None))?;
        let value = self
            .round_trip(|response| ModelApiRequest::EditPlan {
                action: "preview".into(),
                parameters,
                response,
            })
            .await
            .map_err(|e| McpError::internal_error(e, None))?
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "inspect_edit_plan",
        description = "Inspect a retained immutable candidate by plan_id. Superseded, consumed and evicted IDs fail. This does not replan or revalidate."
    )]
    pub(super) async fn inspect_edit_plan_tool(
        &self,
        Parameters(params): Parameters<EditPlanIdRequest>,
    ) -> Result<CallToolResult, McpError> {
        let parameters = serde_json::to_value(params)
            .map_err(|e| McpError::invalid_params(e.to_string(), None))?;
        let value = self
            .round_trip(|response| ModelApiRequest::EditPlan {
                action: "inspect".into(),
                parameters,
                response,
            })
            .await
            .map_err(|e| McpError::internal_error(e, None))?
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "apply_edit_plan",
        description = "Apply an exact captured plan_id once, as one undoable history item. Refuses stale bases, active gestures and semantic refusals. Never replans."
    )]
    pub(super) async fn apply_edit_plan_tool(
        &self,
        Parameters(params): Parameters<EditPlanIdRequest>,
    ) -> Result<CallToolResult, McpError> {
        let parameters = serde_json::to_value(params)
            .map_err(|e| McpError::invalid_params(e.to_string(), None))?;
        let value = self
            .round_trip(|response| ModelApiRequest::EditPlan {
                action: "apply".into(),
                parameters,
                response,
            })
            .await
            .map_err(|e| McpError::internal_error(e, None))?
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "get_foreign_sources",
        description = "Inspect retained foreign source manifests, producer/release/license assertions and typed import losses. Supply a digest and include_bytes=true for exact retained input bytes (max 64 KiB). Read-only; native interpretation requires a reviewed edit plan."
    )]
    pub(super) async fn get_foreign_sources_tool(
        &self,
        Parameters(request): Parameters<crate::plugins::foreign_source::GetForeignSourcesRequest>,
    ) -> Result<CallToolResult, McpError> {
        let value = self
            .round_trip(|response| ModelApiRequest::GetForeignSources { request, response })
            .await
            .map_err(|e| McpError::internal_error(e, None))?
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "explain_design",
        description = "Explain one element's controls, recorded creation, direct dependencies, evidence and unresolved choices. Same bounded read projection as the property inspector; includes model revision, omitted counts and last validation sweep. Evidence presence is not proof of applicability. Refresh after changes; does not perform edits or validation."
    )]
    pub(super) async fn explain_design_tool(
        &self,
        Parameters(params): Parameters<GetEntityRequest>,
    ) -> Result<CallToolResult, McpError> {
        let value = self
            .request_explain_design(params.element_id)
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "get_entity_details",
        description = "Get an entity snapshot plus a normalized property list by element ID."
    )]
    pub(super) async fn get_entity_details_tool(
        &self,
        Parameters(params): Parameters<GetEntityRequest>,
    ) -> Result<CallToolResult, McpError> {
        let details = self
            .request_get_entity_details(params.element_id)
            .await
            .map_err(|error| McpError::internal_error(error, None))?
            .ok_or_else(|| {
                McpError::invalid_params(format!("entity {} not found", params.element_id), None)
            })?;
        json_tool_result(details)
    }

    #[tool(
        name = "get_entities_details",
        description = "Get normalized details for multiple entities by element ID in one call. Returns {details, missing}; useful for inspecting generated assembly members without repeated MCP round trips."
    )]
    pub(super) async fn get_entities_details_tool(
        &self,
        Parameters(params): Parameters<GetEntitiesRequest>,
    ) -> Result<CallToolResult, McpError> {
        if params.element_ids.is_empty() {
            return Err(McpError::invalid_params(
                "element_ids must contain at least one id".to_string(),
                None,
            ));
        }
        let details = self
            .request_get_entities_details(params.element_ids)
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(details)
    }

    #[tool(
        name = "model_summary",
        description = "Get aggregate information about the authored model."
    )]
    pub(super) async fn model_summary_tool(&self) -> Result<CallToolResult, McpError> {
        let summary = self
            .request_model_summary()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(summary)
    }

    #[tool(
        name = "outline_tree",
        description = "Get the model's aggregation structure as a nested tree (the same structure shown in the Outliner panel). Returns `{\"roots\":[{element_id,label,kind,children}]}` where `kind` is one of group/occurrence/part/leaf; groups nest their members and compound occurrences nest their generated parts."
    )]
    pub(super) async fn outline_tree_tool(&self) -> Result<CallToolResult, McpError> {
        let outline = self
            .request_outline_tree()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(outline)
    }

    #[tool(
        name = "list_importers",
        description = "List all registered file importers."
    )]
    pub(super) async fn list_importers_tool(&self) -> Result<CallToolResult, McpError> {
        let importers = self
            .request_list_importers()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(importers)
    }

    #[tool(
        name = "inspect_element_geometry",
        description = "Read bounded evaluated world-space triangle vertices and normals for one directly meshed element. Alternatively provide bounded pairs for minimum evaluated surface distances, solid interference (penetration depth and separation of the members' solids) and nearest triangles. Use pairs to verify joints between members that meet at an angle: penetration_depth_m > 0 means the members interpenetrate (ends not cut or mitred), minimum_surface_distance_m > 0 means a gap. Intended contact and tolerance remain the caller's judgment. Omit element_id and pairs to read the contract. Pages include a whole-mesh fingerprint; never combine different fingerprints. Uses native render meshes, not AABBs or authored parameter claims. Unsupported/aggregate geometry is an explicit error. No construction or release approval."
    )]
    pub(super) async fn inspect_element_geometry_tool(
        &self,
        Parameters(request): Parameters<geometry_measurement::Request>,
    ) -> Result<CallToolResult, McpError> {
        let value = self
            .round_trip(|response| ModelApiRequest::InspectElementGeometry { request, response })
            .await
            .map_err(|e| McpError::internal_error(e, None))?
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "get_entity_creation_schema",
        description = "Retrieve a registered native entity factory's actual creation payload schema before using create_entity. Native wire metadata only; domain recipes and obligations still apply. Missing schemas return an explicit unsupported result."
    )]
    pub(super) async fn entity_creation_schema_tool(
        &self,
        Parameters(params): Parameters<EntityCreationSchemaRequest>,
    ) -> Result<CallToolResult, McpError> {
        let value = self
            .round_trip(|response| ModelApiRequest::EntityCreationSchema {
                entity_type: params.entity_type,
                response,
            })
            .await
            .map_err(|e| McpError::internal_error(e, None))?
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "create_entity",
        description = "Create an authored entity through the command pipeline. First retrieve get_entity_creation_schema for its type; supply the payload directly, including type. Do not discover fields by repeated failed creation. Domain recipes and obligations still apply. Returns CommandResult."
    )]
    pub(super) async fn create_entity_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_invoke_command(CMD_MODEL_API_CREATE_ENTITY.to_string(), json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "create_box",
        description = "Create a box primitive through the command pipeline. Accepts `center` (or `centre`) plus either `size` or `half_extents`, with optional quaternion `rotation`. Returns CommandResult."
    )]
    pub(super) async fn create_box_tool(
        &self,
        Parameters(params): Parameters<CreateBoxRequest>,
    ) -> Result<CallToolResult, McpError> {
        self.typed_command_tool(CMD_MODEL_API_CREATE_BOX, params)
            .await
    }

    #[tool(
        name = "import_file",
        description = "Import a supported file from disk and return the created entity IDs."
    )]
    pub(super) async fn import_file_tool(
        &self,
        Parameters(params): Parameters<ImportFileRequest>,
    ) -> Result<CallToolResult, McpError> {
        let element_ids = self
            .request_import_file(params.path, params.format_hint)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(element_ids)
    }

    #[tool(
        name = "semantic_shadow.accept_candidate",
        description = "Accept an inferred semantic shadow candidate for an imported entity and write the resulting native semantic annotation through the model API path."
    )]
    pub(super) async fn accept_semantic_shadow_candidate_tool(
        &self,
        Parameters(params): Parameters<AcceptSemanticShadowCandidateRequest>,
    ) -> Result<CallToolResult, McpError> {
        let details = self
            .request_accept_semantic_shadow_candidate(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(details)
    }

    #[tool(
        name = "delete_entities",
        description = "Delete one or more entities by element ID through the command pipeline. By default recursive=true, so capability delete expansion applies (for example, deleting a group may delete its members). Use recursive=false to delete only the explicitly listed entity shells. Returns CommandResult. HAZARD: a recipe's `root_element_id` owns everything that recipe produced, so a recursive delete that merely REFERENCES a root marker destroys the whole recipe output - including geometry that is a member of some other assembly. Deleting an assembly you built from root markers can therefore take real walls and slabs with it. Pass recursive=false when removing an assembly shell you no longer want, and delete recipe output only by deliberately naming its root."
    )]
    pub(super) async fn delete_entities_tool(
        &self,
        Parameters(params): Parameters<DeleteEntitiesRequest>,
    ) -> Result<CallToolResult, McpError> {
        self.typed_command_tool(CMD_MODEL_API_DELETE_ENTITIES, params)
            .await
    }

    #[tool(
        name = "transform",
        description = "Move, rotate, or scale entities through the command pipeline. Returns CommandResult. \
LOCAL FRAMES (ADR-058): if an element_id is a GROUP, the whole assembly transforms as a rigid unit — every \
nested member moves/rotates together about `pivot` (default: the group's frame origin, else its bounds centre) \
and the group's local authoring frame is recorded. This is how you give a whole wing its angle in one call: \
build the wing axis-aligned inside a group, then rotate the GROUP about the junction corner — every wall and \
gable inherits the angle, so gable ends can never be left at the wrong angle. rotate `value` is degrees; \
`pivot` is world-space [x,y,z]."
    )]
    pub(super) async fn transform_tool(
        &self,
        Parameters(params): Parameters<TransformToolRequest>,
    ) -> Result<CallToolResult, McpError> {
        self.typed_command_tool(CMD_MODEL_API_TRANSFORM_ENTITIES, params)
            .await
    }

    #[tool(
        name = "set_property",
        description = "Set a single authored property on an entity through the command pipeline. Returns CommandResult."
    )]
    pub(super) async fn set_property_tool(
        &self,
        Parameters(params): Parameters<SetPropertyRequest>,
    ) -> Result<CallToolResult, McpError> {
        self.typed_command_tool(CMD_MODEL_API_SET_ENTITY_PROPERTY, params)
            .await
    }

    #[tool(
        name = "set_entity_property",
        description = "Deprecated alias of set_property. Use set_property instead."
    )]
    pub(super) async fn set_entity_property_tool(
        &self,
        Parameters(params): Parameters<SetPropertyRequest>,
    ) -> Result<CallToolResult, McpError> {
        self.set_property_tool(Parameters(params)).await
    }

    #[tool(
        name = "list_handles",
        description = "List the read-only edit handles for an entity."
    )]
    pub(super) async fn list_handles_tool(
        &self,
        Parameters(params): Parameters<ListHandlesRequest>,
    ) -> Result<CallToolResult, McpError> {
        let handles = self
            .request_list_handles(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(handles)
    }

    #[tool(
        name = "bim_property_set.get",
        description = "ADR-026 Phase 6a: read a single BIM property-set value from an entity. \
                       Returns the typed PropertyValue JSON (e.g. {\"text\": \"REI60\"}) or \
                       null if the entity has no PropertySetMap or the requested property is \
                       not authored."
    )]
    pub(super) async fn bim_property_set_get_tool(
        &self,
        Parameters(params): Parameters<BimPropertySetGetRequest>,
    ) -> Result<CallToolResult, McpError> {
        let value = self
            .request_bim_property_set_get(params.element_id, params.set_name, params.property_name)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "bim_property_set.set",
        description = "ADR-026 Phase 6a: write a single BIM property-set value on an entity. \
                       The value is schema-validated against the PropertySetSchemaRegistry \
                       for the given definition_id; type mismatches and unknown set/property \
                       names are rejected. Per ADR-026 §1 this write does NOT invalidate the \
                       mesh cache. Returns the prior value (or null) for rollback / diff."
    )]
    pub(super) async fn bim_property_set_set_tool(
        &self,
        Parameters(params): Parameters<BimPropertySetSetRequest>,
    ) -> Result<CallToolResult, McpError> {
        let prior = self
            .request_bim_property_set_set(
                params.element_id,
                params.definition_id,
                params.set_name,
                params.property_name,
                params.value,
            )
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(prior)
    }

    #[tool(
        name = "bim_exchange_identity.assign",
        description = "ADR-026 Phase 6b: assign a stable BIM exchange identifier to an entity. \
                       Uses assign-if-absent semantics: if the requested system already has an \
                       id, the call errors instead of regenerating it. Returns null on success."
    )]
    pub(super) async fn bim_exchange_identity_assign_tool(
        &self,
        Parameters(params): Parameters<BimExchangeIdentityAssignRequest>,
    ) -> Result<CallToolResult, McpError> {
        let value = self
            .request_bim_exchange_identity_assign(
                params.element_id,
                params.system,
                params.exchange_id,
            )
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "bim_exchange_identity.get",
        description = "ADR-026 Phase 6b: read one exchange identifier from an entity for a \
                       system label (`ifc`, `revit`, `dwg`, `cobie`, or custom). Returns the \
                       id string or null if the entity has no id for that system."
    )]
    pub(super) async fn bim_exchange_identity_get_tool(
        &self,
        Parameters(params): Parameters<BimExchangeIdentityGetRequest>,
    ) -> Result<CallToolResult, McpError> {
        let value = self
            .request_bim_exchange_identity_get(params.element_id, params.system)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "bim_exchange_identity.list",
        description = "ADR-026 Phase 6b: list all stable BIM exchange identifiers assigned to \
                       an entity. Returns an object keyed by exchange system label."
    )]
    pub(super) async fn bim_exchange_identity_list_tool(
        &self,
        Parameters(params): Parameters<BimExchangeIdentityListRequest>,
    ) -> Result<CallToolResult, McpError> {
        let value = self
            .request_bim_exchange_identity_list(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "bim_void.declare_for_definition",
        description = "ADR-026 Phase 6f: write a VoidDeclaration into a Definition's interface so \
                       placing that Definition cuts a void in its host. The declaration is the \
                       JSON shape of `VoidDeclaration` (kind=Rectangular|Profile, placement, \
                       exchange_role). Returns the prior inline declaration if any was previously \
                       declared (for diff / rollback), or null."
    )]
    pub(super) async fn bim_void_declare_for_definition_tool(
        &self,
        Parameters(params): Parameters<BimVoidDeclareForDefinitionRequest>,
    ) -> Result<CallToolResult, McpError> {
        let prior = self
            .request_bim_void_declare_for_definition(params.definition_id, params.declaration)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(prior)
    }

    #[tool(
        name = "bim_void.plan_placement",
        description = "ADR-026 Phase 6f: plan an atomic void placement. Validates that the \
                       filling Definition has an inline VoidDeclaration, that host != filling, \
                       and returns the planned OpeningContext + VoidLink components plus the \
                       freshly-allocated opening element id. The caller applies the plan in a \
                       single command per ADR-026 §Consequences."
    )]
    pub(super) async fn bim_void_plan_placement_tool(
        &self,
        Parameters(params): Parameters<BimVoidPlanPlacementRequest>,
    ) -> Result<CallToolResult, McpError> {
        let plan = self
            .request_bim_void_plan_placement(
                params.filling_definition,
                params.host_element_id,
                params.filling_element_id,
            )
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(plan)
    }

    #[tool(
        name = "bim_spatial.assign",
        description = "ADR-026 Phase 6g: assign an entity to a spatial container, enforcing the \
                       three-invariant contract (registered kind, no cycles, single-parent). \
                       Inserts a SpatialMembership component on the child entity on success. \
                       Returns null on success; errors out if the kind is unregistered, the \
                       child already has a parent, or the assignment would create a cycle."
    )]
    pub(super) async fn bim_spatial_assign_tool(
        &self,
        Parameters(params): Parameters<BimSpatialAssignRequest>,
    ) -> Result<CallToolResult, McpError> {
        let value = self
            .request_bim_spatial_assign(
                params.child_element_id,
                params.container_element_id,
                params.container_kind,
            )
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "bim_spatial.list_kind_registry",
        description = "ADR-026 Phase 6g: list the registered spatial container kinds. Returns a \
                       JSON array of strings (e.g. [\"storey\", \"space\", \"zone\"])."
    )]
    pub(super) async fn bim_spatial_list_kind_registry_tool(
        &self,
    ) -> Result<CallToolResult, McpError> {
        let kinds = self
            .request_bim_spatial_list_kind_registry()
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(kinds)
    }

    #[tool(
        name = "get_document_properties",
        description = "Get the current document properties (units, grid, snap, domain defaults)."
    )]
    pub(super) async fn get_document_properties_tool(&self) -> Result<CallToolResult, McpError> {
        let props = self
            .request_get_document_properties()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(props)
    }

    #[tool(
        name = "set_document_properties",
        description = "Merge partial JSON into document properties. Only provided fields are updated."
    )]
    pub(super) async fn set_document_properties_tool(
        &self,
        Parameters(partial): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let updated = self
            .request_set_document_properties(partial)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(updated)
    }

    #[tool(
        name = "list_toolbars",
        description = "List registered toolbars, their sections, and current layout state."
    )]
    pub(super) async fn list_toolbars_tool(&self) -> Result<CallToolResult, McpError> {
        let toolbars = self
            .request_list_toolbars()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(toolbars)
    }

    #[tool(
        name = "set_toolbar_layout",
        description = "Update toolbar dock, order, or visibility and return the resulting layout."
    )]
    pub(super) async fn set_toolbar_layout_tool(
        &self,
        Parameters(params): Parameters<SetToolbarLayoutRequest>,
    ) -> Result<CallToolResult, McpError> {
        let toolbars = self
            .request_set_toolbar_layout(params.updates)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(toolbars)
    }

    #[tool(
        name = "list_commands",
        description = "List all registered commands with their descriptors, parameter schemas, and capability ownership."
    )]
    pub(super) async fn list_commands_tool(&self) -> Result<CallToolResult, McpError> {
        let commands = self
            .request_list_commands()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(commands)
    }

    #[tool(
        name = "invoke_command",
        description = "Execute a registered command by ID with optional parameters. Returns a CommandResult with created/modified/deleted entity IDs."
    )]
    pub(super) async fn invoke_command_tool(
        &self,
        Parameters(params): Parameters<InvokeCommandRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_invoke_command(params.command_id, params.parameters)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "prepare_site_surface",
        description = "Repair selected or explicitly listed contour entities, create elevation curves, and generate a draped terrain surface. This wraps the terrain.prepare_site_surface command in a dedicated MCP tool."
    )]
    pub(super) async fn prepare_site_surface_tool(
        &self,
        Parameters(params): Parameters<PrepareSiteSurfaceRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_prepare_site_surface(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "cut_fill_analysis",
        description = "Compute terrain cut, fill, and net volumes between an existing terrain surface and either a proposed terrain surface or horizontal datum. This wraps the terrain.cut_fill_analysis command in a dedicated MCP tool."
    )]
    pub(super) async fn cut_fill_analysis_tool(
        &self,
        Parameters(params): Parameters<TerrainCutFillAnalysisRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_terrain_cut_fill_analysis(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "elevation_at",
        description = "Return terrain elevation at world X/Z coordinates using the registered TerrainProvider."
    )]
    pub(super) async fn elevation_at_tool(
        &self,
        Parameters(params): Parameters<TerrainElevationAtRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_terrain_elevation_at(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "get_editing_context",
        description = "Get the current group editing context: whether at root or inside a group, with a breadcrumb path."
    )]
    pub(super) async fn get_editing_context_tool(&self) -> Result<CallToolResult, McpError> {
        let context = self
            .request_get_editing_context()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(context)
    }

    #[tool(
        name = "enter_group",
        description = "Enter a group for editing — work in its LOCAL coordinate frame (ADR-058). While inside, \
geometry you author is interpreted in the group's rectified local frame and composed to world by the group's \
frame, AND is auto-added to the group. So to build an angled volume: create_entity {type:group, \
frame_rotate_euler_deg:[0,deg,0], frame_origin:[x,y,z]} (or rotate the group later with `transform`), enter it, \
then author everything AXIS-ALIGNED in clean local coords — the frame carries the angle. get_editing_context \
reports the active frame. Returns the updated editing context. Call exit_group when done."
    )]
    pub(super) async fn enter_group_tool(
        &self,
        Parameters(params): Parameters<EnterGroupRequest>,
    ) -> Result<CallToolResult, McpError> {
        let context = self
            .request_enter_group(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(context)
    }

    #[tool(
        name = "exit_group",
        description = "Exit the current group editing context and return to its parent. At root level this is a no-op."
    )]
    pub(super) async fn exit_group_tool(&self) -> Result<CallToolResult, McpError> {
        let context = self
            .request_exit_group()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(context)
    }

    #[tool(
        name = "list_group_members",
        description = "List the direct members of a group by element ID."
    )]
    pub(super) async fn list_group_members_tool(
        &self,
        Parameters(params): Parameters<ListGroupMembersRequest>,
    ) -> Result<CallToolResult, McpError> {
        let members = self
            .request_list_group_members(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(members)
    }

    // --- Layer Management ---

    #[tool(
        name = "list_layers",
        description = "List all layers with their visibility, locked state, color, and whether each is the active layer."
    )]
    pub(super) async fn list_layers_tool(&self) -> Result<CallToolResult, McpError> {
        let layers = self
            .request_list_layers()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(layers)
    }

    #[tool(
        name = "set_layer_visibility",
        description = "Toggle a layer's visibility on or off."
    )]
    pub(super) async fn set_layer_visibility_tool(
        &self,
        Parameters(params): Parameters<SetLayerVisibilityRequest>,
    ) -> Result<CallToolResult, McpError> {
        let layers = self
            .request_set_layer_visibility(params.name, params.visible)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(layers)
    }

    #[tool(
        name = "set_layer_locked",
        description = "Toggle a layer's locked state. Locked layers block selection and editing."
    )]
    pub(super) async fn set_layer_locked_tool(
        &self,
        Parameters(params): Parameters<SetLayerLockedRequest>,
    ) -> Result<CallToolResult, McpError> {
        let layers = self
            .request_set_layer_locked(params.name, params.locked)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(layers)
    }

    #[tool(
        name = "assign_layer",
        description = "Move an entity to a different layer by name."
    )]
    pub(super) async fn assign_layer_tool(
        &self,
        Parameters(params): Parameters<AssignLayerRequest>,
    ) -> Result<CallToolResult, McpError> {
        let layers = self
            .request_assign_layer(params.element_id, params.layer_name)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(layers)
    }

    #[tool(
        name = "create_layer",
        description = "Create a new layer. Returns the updated layer list."
    )]
    pub(super) async fn create_layer_tool(
        &self,
        Parameters(params): Parameters<CreateLayerRequest>,
    ) -> Result<CallToolResult, McpError> {
        let layers = self
            .request_create_layer(params.name)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(layers)
    }

    #[tool(
        name = "rename_layer",
        description = "Rename a layer and move every object on it onto the new name. The Default layer cannot be renamed. Returns the updated layer list."
    )]
    pub(super) async fn rename_layer_tool(
        &self,
        Parameters(params): Parameters<RenameLayerRequest>,
    ) -> Result<CallToolResult, McpError> {
        let layers = self
            .request_rename_layer(params.old_name, params.new_name)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(layers)
    }

    #[tool(
        name = "delete_layer",
        description = "Delete a layer, moving any objects on it back to the Default layer. The Default layer cannot be deleted. Returns the updated layer list."
    )]
    pub(super) async fn delete_layer_tool(
        &self,
        Parameters(params): Parameters<DeleteLayerRequest>,
    ) -> Result<CallToolResult, McpError> {
        let layers = self
            .request_delete_layer(params.name)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(layers)
    }

    // --- Dependency Graph (read-only) ---

    #[tool(
        name = "dependency_graph",
        description = "Get the model's change-propagation dependency graph (ADR-007). Returns `{nodes:[{element_id,label,depends_on_count,dependent_count}], edges:[{dependent,dependency,role}], topological_order, has_cycle, node_count, edge_count}`. An edge `dependent → dependency` means the dependent must be re-evaluated when the dependency changes; `topological_order` is null when `has_cycle` is true."
    )]
    pub(super) async fn dependency_graph_tool(&self) -> Result<CallToolResult, McpError> {
        let graph = self
            .request_dependency_graph()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(graph)
    }

    #[tool(
        name = "entity_dependencies",
        description = "Inspect one entity's place in the dependency graph: `{element_id, label, depends_on:[{element_id,label,role}], dependents:[{element_id,label}], propagates_to:[{element_id,label}]}`. `depends_on` is what it directly consumes, `dependents` is what directly consumes it, and `propagates_to` is the full transitive set that a change to it would dirty."
    )]
    pub(super) async fn entity_dependencies_tool(
        &self,
        Parameters(params): Parameters<EntityDependenciesRequest>,
    ) -> Result<CallToolResult, McpError> {
        let deps = self
            .request_entity_dependencies(params.element_id)
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(deps)
    }

    // --- Named Views ---

    #[tool(name = "view_list", description = "List all named views.")]
    pub(super) async fn view_list_tool(&self) -> Result<CallToolResult, McpError> {
        let views = self
            .request_view_list()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(views)
    }

    #[tool(
        name = "view_save",
        description = "Save the current camera position as a named view, or save explicit camera parameters."
    )]
    pub(super) async fn view_save_tool(
        &self,
        Parameters(params): Parameters<ViewSaveRequest>,
    ) -> Result<CallToolResult, McpError> {
        let view = self
            .request_view_save(params.name, params.description, params.camera)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(view)
    }

    #[tool(
        name = "view_restore",
        description = "Restore the camera to a previously saved named view."
    )]
    pub(super) async fn view_restore_tool(
        &self,
        Parameters(params): Parameters<ViewRestoreRequest>,
    ) -> Result<CallToolResult, McpError> {
        let view = self
            .request_view_restore(params.name)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(view)
    }

    #[tool(
        name = "view_update",
        description = "Update a named view's name, description, or camera parameters."
    )]
    pub(super) async fn view_update_tool(
        &self,
        Parameters(params): Parameters<ViewUpdateRequest>,
    ) -> Result<CallToolResult, McpError> {
        let view = self
            .request_view_update(
                params.name,
                params.new_name,
                params.description,
                params.camera,
            )
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(view)
    }

    #[tool(name = "view_delete", description = "Delete a named view by name.")]
    pub(super) async fn view_delete_tool(
        &self,
        Parameters(params): Parameters<ViewDeleteRequest>,
    ) -> Result<CallToolResult, McpError> {
        self.request_view_delete(params.name)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(serde_json::json!({"ok": true}))
    }

    // --- Clipping Planes ---

    #[tool(
        name = "clip_plane_create",
        description = "Create a section-view clipping plane as drawing metadata. Geometry on the side opposite to the normal is hidden. Returns the new element_id."
    )]
    pub(super) async fn clip_plane_create_tool(
        &self,
        Parameters(params): Parameters<ClipPlaneCreateRequest>,
    ) -> Result<CallToolResult, McpError> {
        let element_id = self
            .request_clip_plane_create(params.name, params.origin, params.normal, params.active)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(serde_json::json!({ "element_id": element_id }))
    }

    #[tool(
        name = "clip_plane_update",
        description = "Update a section-view clipping plane's name, origin, normal, or active state."
    )]
    pub(super) async fn clip_plane_update_tool(
        &self,
        Parameters(params): Parameters<ClipPlaneUpdateRequest>,
    ) -> Result<CallToolResult, McpError> {
        let info = self
            .request_clip_plane_update(
                params.element_id,
                params.name,
                params.origin,
                params.normal,
                params.active,
            )
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(info)
    }

    #[tool(
        name = "clip_plane_list",
        description = "List all section-view clipping planes and their active state."
    )]
    pub(super) async fn clip_plane_list_tool(&self) -> Result<CallToolResult, McpError> {
        let planes = self
            .request_clip_plane_list()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(planes)
    }

    #[tool(
        name = "clip_plane_toggle",
        description = "Activate or deactivate a section-view clipping plane by element_id."
    )]
    pub(super) async fn clip_plane_toggle_tool(
        &self,
        Parameters(params): Parameters<ClipPlaneToggleRequest>,
    ) -> Result<CallToolResult, McpError> {
        let info = self
            .request_clip_plane_toggle(params.element_id, params.active)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(info)
    }

    // --- Materials ---

    #[tool(
        name = "list_materials",
        description = "Inventory the project material registry: per material the id, name, PBR \
            properties, UV tiling and which texture slots are bound. It is metadata only and \
            carries no inline texture payloads or encoded image data. Call get_material for one \
            material's full details, including its texture references. corpus_release names the shared-corpus asset and revision an entry is served from; null means compiled into the app or authored in the project."
    )]
    pub(super) async fn list_materials_tool(&self) -> Result<CallToolResult, McpError> {
        let materials = self
            .request_list_materials()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(materials)
    }

    #[tool(
        name = "get_material",
        description = "Get full details for a specific material by id."
    )]
    pub(super) async fn get_material_tool(
        &self,
        Parameters(params): Parameters<GetMaterialRequest>,
    ) -> Result<CallToolResult, McpError> {
        let material = self
            .request_get_material(params.id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(material)
    }

    #[tool(
        name = "create_material",
        description = "Create a new material in the project registry. Specify PBR properties (base_color as [r,g,b,a], perceptual_roughness, metallic, reflectance, emissive as [r,g,b]), alpha_mode (opaque/blend/mask), UV tiling (uv_scale as [x,y], uv_rotation_deg), and optional texture file paths."
    )]
    pub(super) async fn create_material_tool(
        &self,
        Parameters(params): Parameters<CreateMaterialRequest>,
    ) -> Result<CallToolResult, McpError> {
        let material = self
            .request_create_material(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(material)
    }

    #[tool(
        name = "update_material",
        description = "Update an existing material's properties. Takes the same fields as create_material plus the material id."
    )]
    pub(super) async fn update_material_tool(
        &self,
        Parameters(params): Parameters<UpdateMaterialRequest>,
    ) -> Result<CallToolResult, McpError> {
        let material = self
            .request_update_material(params.id, params.material)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(material)
    }

    #[tool(
        name = "delete_material",
        description = "Delete a material from the registry and remove its assignment from all entities."
    )]
    pub(super) async fn delete_material_tool(
        &self,
        Parameters(params): Parameters<DeleteMaterialRequest>,
    ) -> Result<CallToolResult, McpError> {
        let id = self
            .request_delete_material(params.id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(id)
    }

    #[tool(
        name = "apply_material",
        description = "Apply a material to one or more entities by element_id. Pass material_id and element_ids array."
    )]
    pub(super) async fn apply_material_tool(
        &self,
        Parameters(params): Parameters<ApplyMaterialRequest>,
    ) -> Result<CallToolResult, McpError> {
        let applied = self
            .request_apply_material(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(applied)
    }

    #[tool(
        name = "assign_material",
        description = "Assign a material to one or more entities. Pass material_id to use an existing registry material, or pass base_color and/or texture references such as base_color_texture: { asset: { path } } with optional name, perceptual_roughness, and metallic to create a project material and assign it."
    )]
    pub(super) async fn assign_material_tool(
        &self,
        Parameters(params): Parameters<AssignMaterialRequest>,
    ) -> Result<CallToolResult, McpError> {
        if self.document_execution
            && [
                &params.base_color_texture,
                &params.normal_map_texture,
                &params.metallic_roughness_texture,
                &params.emissive_texture,
                &params.occlusion_texture,
            ]
            .iter()
            .any(|texture| texture.is_some())
        {
            return Err(McpError::invalid_params(
                "Recipe execution cannot attach texture files; assign base_color, perceptual_roughness and metallic",
                None,
            ));
        }
        let assigned = self
            .request_assign_material(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(assigned)
    }

    #[tool(
        name = "remove_material_assignment",
        description = "Remove the material assignment from entities, reverting them to the default material."
    )]
    pub(super) async fn remove_material_tool(
        &self,
        Parameters(params): Parameters<RemoveMaterialRequest>,
    ) -> Result<CallToolResult, McpError> {
        let removed = self
            .request_remove_material(params.element_ids)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(removed)
    }

    #[tool(
        name = "get_material_assignment",
        description = "Get the authored material assignment for one entity by element_id."
    )]
    pub(super) async fn get_material_assignment_tool(
        &self,
        Parameters(params): Parameters<GetMaterialAssignmentRequest>,
    ) -> Result<CallToolResult, McpError> {
        let assignment = self
            .request_get_material_assignment(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(assignment)
    }

    #[tool(
        name = "set_material_assignment",
        description = "Set a typed material assignment for one or more entities. Supports single bindings and ordered layer sets."
    )]
    pub(super) async fn set_material_assignment_tool(
        &self,
        Parameters(params): Parameters<SetMaterialAssignmentRequest>,
    ) -> Result<CallToolResult, McpError> {
        let updated = self
            .request_set_material_assignment(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(updated)
    }

    #[tool(
        name = "get_texture_mapping",
        description = "Inspect texture mapping for either a material_id default or an element_id assignment. Exactly one target is required; element targets include UV diagnostics."
    )]
    pub(super) async fn get_texture_mapping_tool(
        &self,
        Parameters(params): Parameters<GetTextureMappingRequest>,
    ) -> Result<CallToolResult, McpError> {
        let info = self
            .request_get_texture_mapping(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(info)
    }

    #[tool(
        name = "update_texture_mapping",
        description = "Patch texture mapping for either a material_id default or an element_id assignment override. Exactly one target is required. Mapping supports projection, uv_scale, uv_offset, uv_rotation_deg, flip_u, flip_v, and blend_sharpness."
    )]
    pub(super) async fn update_texture_mapping_tool(
        &self,
        Parameters(params): Parameters<UpdateTextureMappingRequest>,
    ) -> Result<CallToolResult, McpError> {
        let info = self
            .request_update_texture_mapping(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(info)
    }

    #[tool(
        name = "reset_texture_mapping",
        description = "Reset texture mapping for either a material_id default or an element_id assignment override. Material targets reset to renderer defaults; element targets clear the assignment override."
    )]
    pub(super) async fn reset_texture_mapping_tool(
        &self,
        Parameters(params): Parameters<ResetTextureMappingRequest>,
    ) -> Result<CallToolResult, McpError> {
        let info = self
            .request_reset_texture_mapping(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(info)
    }

    #[tool(
        name = "bim_material.assign_layered",
        description = "ADR-026 Phase 6d: assign a BIM layered material build-up. \
                       Provide exactly one target: definition_id for the type-level default, \
                       or element_id for an occurrence override."
    )]
    pub(super) async fn bim_material_assign_layered_tool(
        &self,
        Parameters(params): Parameters<BimMaterialAssignLayeredRequest>,
    ) -> Result<CallToolResult, McpError> {
        let value = self
            .request_bim_material_assign_layered(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "bim_material.assign_constituents",
        description = "ADR-026 Phase 6d: assign a BIM constituent material set. \
                       Provide exactly one target: definition_id for the type-level default, \
                       or element_id for an occurrence override. Fractions must sum to 1.0."
    )]
    pub(super) async fn bim_material_assign_constituents_tool(
        &self,
        Parameters(params): Parameters<BimMaterialAssignConstituentsRequest>,
    ) -> Result<CallToolResult, McpError> {
        let value = self
            .request_bim_material_assign_constituents(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "bim_material.get_effective",
        description = "ADR-026 Phase 6d: resolve the effective BIM material assignment. \
                       With element_id, returns occurrence override first and then definition default. \
                       With definition_id, returns the definition default."
    )]
    pub(super) async fn bim_material_get_effective_tool(
        &self,
        Parameters(params): Parameters<BimMaterialGetEffectiveRequest>,
    ) -> Result<CallToolResult, McpError> {
        let value = self
            .request_bim_material_get_effective(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "quantity.set",
        description = "ADR-026 Phase 6e: set one typed quantity on an entity. \
                       For per-material quantities, pass material plus field \
                       volume_m3, area_m2, length_m, mass_kg, or count."
    )]
    pub(super) async fn quantity_set_tool(
        &self,
        Parameters(params): Parameters<QuantitySetRequest>,
    ) -> Result<CallToolResult, McpError> {
        let value = self
            .request_quantity_set(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "quantity.get",
        description = "ADR-026 Phase 6e: get an entity QuantitySet, or one field. \
                       Omit field for the full set; pass material to read a per-material field."
    )]
    pub(super) async fn quantity_get_tool(
        &self,
        Parameters(params): Parameters<QuantityGetRequest>,
    ) -> Result<CallToolResult, McpError> {
        let value = self
            .request_quantity_get(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "quantity.list_provenance",
        description = "ADR-026 Phase 6e: list provenance records for all set primary and material quantities on an entity."
    )]
    pub(super) async fn quantity_list_provenance_tool(
        &self,
        Parameters(params): Parameters<QuantityListProvenanceRequest>,
    ) -> Result<CallToolResult, McpError> {
        let value = self
            .request_quantity_list_provenance(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "quantity.check_invariants",
        description = "ADR-026 Phase 6e: check gross/net, opening deduction, and grounded-provenance invariants for an entity QuantitySet."
    )]
    pub(super) async fn quantity_check_invariants_tool(
        &self,
        Parameters(params): Parameters<QuantityCheckInvariantsRequest>,
    ) -> Result<CallToolResult, McpError> {
        let value = self
            .request_quantity_check_invariants(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "list_material_specs",
        description = "List curated construction material specs. Optional filters: scope, trust, classification."
    )]
    pub(super) async fn list_material_specs_tool(
        &self,
        Parameters(params): Parameters<ListMaterialSpecsFilter>,
    ) -> Result<CallToolResult, McpError> {
        let specs = self
            .request_list_material_specs(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(specs)
    }

    #[tool(
        name = "get_material_spec",
        description = "Get a curated material spec by asset_id."
    )]
    pub(super) async fn get_material_spec_tool(
        &self,
        Parameters(params): Parameters<GetMaterialSpecRequest>,
    ) -> Result<CallToolResult, McpError> {
        let spec = self
            .request_get_material_spec(params.asset_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(spec)
    }

    #[tool(
        name = "create_material_spec",
        description = "Create a project-scope draft MaterialSpec. Provide body plus optional asset_id, author, and rationale."
    )]
    pub(super) async fn create_material_spec_tool(
        &self,
        Parameters(params): Parameters<DraftMaterialSpecRequest>,
    ) -> Result<CallToolResult, McpError> {
        let spec = self
            .request_create_material_spec(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(spec)
    }

    #[tool(
        name = "update_material_spec",
        description = "Replace the body of an existing MaterialSpec draft."
    )]
    pub(super) async fn update_material_spec_tool(
        &self,
        Parameters(params): Parameters<UpdateMaterialSpecRequest>,
    ) -> Result<CallToolResult, McpError> {
        let spec = self
            .request_update_material_spec(params.asset_id, params.body, params.rationale)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(spec)
    }

    #[tool(
        name = "save_material_spec",
        description = "Change the scope of a MaterialSpec draft or project asset."
    )]
    pub(super) async fn save_material_spec_tool(
        &self,
        Parameters(params): Parameters<SaveMaterialSpecRequest>,
    ) -> Result<CallToolResult, McpError> {
        let spec = self
            .request_save_material_spec(params.asset_id, params.scope)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(spec)
    }

    #[tool(
        name = "publish_material_spec",
        description = "Publish a MaterialSpec when its publication-policy floor passes."
    )]
    pub(super) async fn publish_material_spec_tool(
        &self,
        Parameters(params): Parameters<GetMaterialSpecRequest>,
    ) -> Result<CallToolResult, McpError> {
        let spec = self
            .request_publish_material_spec(params.asset_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(spec)
    }

    #[tool(
        name = "delete_material_spec",
        description = "Delete a non-shipped MaterialSpec by asset_id."
    )]
    pub(super) async fn delete_material_spec_tool(
        &self,
        Parameters(params): Parameters<DeleteMaterialSpecRequest>,
    ) -> Result<CallToolResult, McpError> {
        let asset_id = self
            .request_delete_material_spec(params.asset_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(asset_id)
    }

    #[tool(
        name = "get_lighting_scene",
        description = "Get ambient scene lighting settings and all authored light entities."
    )]
    pub(super) async fn get_lighting_scene_tool(&self) -> Result<CallToolResult, McpError> {
        let lighting = self
            .request_get_lighting_scene()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(lighting)
    }

    #[tool(
        name = "list_lights",
        description = "List all authored light entities in the current scene."
    )]
    pub(super) async fn list_lights_tool(&self) -> Result<CallToolResult, McpError> {
        let lights = self
            .request_list_lights()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(lights)
    }

    #[tool(
        name = "create_light",
        description = "Create an authored light entity. kind must be directional, point, or spot."
    )]
    pub(super) async fn create_light_tool(
        &self,
        Parameters(params): Parameters<CreateLightRequest>,
    ) -> Result<CallToolResult, McpError> {
        let light = self
            .request_create_light(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(light)
    }

    #[tool(
        name = "place_guide_line",
        description = "Create a construction guide line from an anchor plus direction, a through point, or an angle relative to a reference direction on a plane."
    )]
    pub(super) async fn place_guide_line_tool(
        &self,
        Parameters(params): Parameters<PlaceGuideLineRequest>,
    ) -> Result<CallToolResult, McpError> {
        let element_id = self
            .request_create_entity(create_guide_line_request_json(&params))
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(element_id)
    }

    #[tool(
        name = "place_dimension_line",
        description = "Create a drawing dimension annotation from start and end points, then place the visible dimension line with line_point or offset. Optionally override extension, units, and precision."
    )]
    pub(super) async fn place_dimension_line_tool(
        &self,
        Parameters(params): Parameters<PlaceDimensionLineRequest>,
    ) -> Result<CallToolResult, McpError> {
        let element_id = self
            .request_create_entity(create_dimension_line_request_json(&params))
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(element_id)
    }

    #[tool(
        name = "place_dimension_between_handles",
        description = "Create a dimension line between two authored handles, such as `corner_0` and `corner_1` on a box. Use `list_handles` to discover stable handle ids, then place the visible line with `line_point` or `offset`."
    )]
    pub(super) async fn place_dimension_between_handles_tool(
        &self,
        Parameters(params): Parameters<PlaceDimensionBetweenHandlesRequest>,
    ) -> Result<CallToolResult, McpError> {
        let element_id = self
            .request_place_dimension_between_handles(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(element_id)
    }

    #[tool(
        name = "boolean_union",
        description = "Combine two solids into one by adding their volumes together. Both operands become hidden and a new combined solid is created. The result preserves the parametric operands so either can still be edited."
    )]
    pub(super) async fn boolean_union_tool(
        &self,
        Parameters(params): Parameters<BooleanOperationRequest>,
    ) -> Result<CallToolResult, McpError> {
        let element_id = self
            .request_create_entity(boolean_request_json(params.base, params.tool, "union"))
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(element_id)
    }

    #[tool(
        name = "boolean_difference",
        description = "Subtract the tool solid from the base solid. The tool volume is removed from the base. Both operands become hidden and a new result solid is created. Use this for cutting holes, openings, recesses, or any subtractive operation."
    )]
    pub(super) async fn boolean_difference_tool(
        &self,
        Parameters(params): Parameters<BooleanOperationRequest>,
    ) -> Result<CallToolResult, McpError> {
        let element_id = self
            .request_create_entity(boolean_request_json(params.base, params.tool, "difference"))
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(element_id)
    }

    #[tool(
        name = "boolean_intersection",
        description = "Keep only the volume where two solids overlap. Both operands become hidden and a new result solid containing only the shared volume is created."
    )]
    pub(super) async fn boolean_intersection_tool(
        &self,
        Parameters(params): Parameters<BooleanOperationRequest>,
    ) -> Result<CallToolResult, McpError> {
        let element_id = self
            .request_create_entity(boolean_request_json(
                params.base,
                params.tool,
                "intersection",
            ))
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(element_id)
    }

    #[tool(
        name = "update_light",
        description = "Update an authored light entity by element_id."
    )]
    pub(super) async fn update_light_tool(
        &self,
        Parameters(params): Parameters<UpdateLightRequest>,
    ) -> Result<CallToolResult, McpError> {
        let light = self
            .request_update_light(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(light)
    }

    #[tool(
        name = "delete_light",
        description = "Delete an authored light entity by element_id."
    )]
    pub(super) async fn delete_light_tool(
        &self,
        Parameters(params): Parameters<DeleteLightRequest>,
    ) -> Result<CallToolResult, McpError> {
        let deleted = self
            .request_delete_light(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(deleted)
    }

    #[tool(
        name = "set_ambient_light",
        description = "Update ambient scene lighting without changing authored light entities."
    )]
    pub(super) async fn set_ambient_light_tool(
        &self,
        Parameters(params): Parameters<AmbientLightUpdateRequest>,
    ) -> Result<CallToolResult, McpError> {
        let ambient = self
            .request_set_ambient_light(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(ambient)
    }

    #[tool(
        name = "restore_default_light_rig",
        description = "Replace existing authored lights with the default daylight rig."
    )]
    pub(super) async fn restore_default_light_rig_tool(&self) -> Result<CallToolResult, McpError> {
        let lights = self
            .request_restore_default_light_rig()
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(lights)
    }

    #[tool(
        name = "get_render_settings",
        description = "Get the current viewport renderer settings, including tonemapping, exposure, post-processing, drawing overlays, grid visibility, paper fill, X-ray surface transparency, and background color."
    )]
    pub(super) async fn get_render_settings_tool(&self) -> Result<CallToolResult, McpError> {
        let settings = self
            .request_get_render_settings()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(settings)
    }

    #[tool(
        name = "get_perf_stats",
        description = "Get the latest viewport performance sample. Requires the app to be built with the perf-stats feature for live FPS and CPU overlay counters; otherwise returns enabled=false."
    )]
    pub(super) async fn get_perf_stats_tool(&self) -> Result<CallToolResult, McpError> {
        let stats = self
            .request_get_perf_stats()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(stats)
    }

    #[tool(
        name = "set_render_settings",
        description = "Update viewport renderer settings. Pass any subset of tonemapping, exposure, post-processing, drawing overlays, grid visibility, paper fill, X-ray surface transparency, and background color fields."
    )]
    pub(super) async fn set_render_settings_tool(
        &self,
        Parameters(params): Parameters<RenderSettingsUpdateRequest>,
    ) -> Result<CallToolResult, McpError> {
        let settings = self
            .request_set_render_settings(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(settings)
    }

    #[tool(
        name = "get_camera",
        description = "Get the live orbit camera state for the active viewport."
    )]
    pub(super) async fn get_camera_tool(&self) -> Result<CallToolResult, McpError> {
        let camera = self
            .request_get_camera()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(camera)
    }

    #[tool(
        name = "set_camera",
        description = "Update the live orbit camera directly. Any omitted fields keep their current value."
    )]
    pub(super) async fn set_camera_tool(
        &self,
        Parameters(params): Parameters<CameraParams>,
    ) -> Result<CallToolResult, McpError> {
        let camera = self
            .request_set_camera(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(camera)
    }

    // --- Selection ---

    #[tool(
        name = "get_selection",
        description = "Get the element IDs of all currently selected entities."
    )]
    pub(super) async fn get_selection_tool(&self) -> Result<CallToolResult, McpError> {
        let selection = self
            .request_get_selection()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(selection)
    }

    #[tool(
        name = "set_selection",
        description = "Replace the current selection with the given element IDs."
    )]
    pub(super) async fn set_selection_tool(
        &self,
        Parameters(params): Parameters<SetSelectionRequest>,
    ) -> Result<CallToolResult, McpError> {
        let selection = self
            .request_set_selection(params.element_ids)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(selection)
    }

    #[tool(
        name = "list_subobjects",
        description = "List stable generated face and edge subobject refs for an entity. Returns authored/evaluated refs, not transient render triangle ids."
    )]
    pub(super) async fn list_subobjects_tool(
        &self,
        Parameters(params): Parameters<ListSubobjectsRequest>,
    ) -> Result<CallToolResult, McpError> {
        let subobjects = self
            .request_list_subobjects(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(subobjects)
    }

    #[tool(
        name = "get_subobject_selection",
        description = "Get the current selection as stable subobject refs. Whole-entity selection is returned as entity refs."
    )]
    pub(super) async fn get_subobject_selection_tool(&self) -> Result<CallToolResult, McpError> {
        let selection = self
            .request_get_subobject_selection()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(selection)
    }

    #[tool(
        name = "set_subobject_selection",
        description = "Replace the current subobject selection with stable entity, face, edge, or handle refs."
    )]
    pub(super) async fn set_subobject_selection_tool(
        &self,
        Parameters(params): Parameters<SetSubobjectSelectionRequest>,
    ) -> Result<CallToolResult, McpError> {
        let selection = self
            .request_set_subobject_selection(params.refs)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(selection)
    }

    #[tool(
        name = "expand_subobject_selection",
        description = "Expand a face or edge ref using SketchUp-style modes: bounding_edges, connected_faces, or all_connected."
    )]
    pub(super) async fn expand_subobject_selection_tool(
        &self,
        Parameters(params): Parameters<ExpandSubobjectSelectionRequest>,
    ) -> Result<CallToolResult, McpError> {
        let selection = self
            .request_expand_subobject_selection(params.reference, params.mode)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(selection)
    }

    #[tool(
        name = "apply_subobject_edit",
        description = "Edit a stable generated boundary through its authored owner. Rectangular opening reveals and face-profile sides support move/push_pull (parameters.distance in metres along the boundary normal, or delta [x,y,z]); erase/delete/close removes the owning opening or feature. hide/show persist edge visibility only. Unsupported and hosted-product boundaries return an explanation. Use modeling.inspect_boundary via invoke_command to discover the target, axis and capabilities."
    )]
    pub(super) async fn apply_subobject_edit_tool(
        &self,
        Parameters(params): Parameters<ApplySubobjectEditRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_apply_subobject_edit(params.reference, params.operation, params.parameters)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "ux_observe",
        description = "Observe the live UX state: pending injected input steps, selected element IDs, primary window/cursor coordinates, and projected screen bounds for user-facing model entities."
    )]
    pub(super) async fn ux_observe_tool(&self) -> Result<CallToolResult, McpError> {
        let snapshot = self
            .request_ux_observe()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(snapshot)
    }

    #[tool(
        name = "ux_move_pointer",
        description = "Queue a pointer move through the live Bevy input path using primary-window logical pixel coordinates."
    )]
    pub(super) async fn ux_move_pointer_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::ux_harness::UxPointerMoveRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_ux_move_pointer(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "ux_click",
        description = "Queue a pointer move, mouse press, and mouse release through the live Bevy input path. Coordinates are primary-window logical pixels."
    )]
    pub(super) async fn ux_click_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::ux_harness::UxClickRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_ux_click(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "ux_double_click",
        description = "Queue a multi-click gesture (default 2 press/release pairs) at one position as a single request, so the presses land on consecutive frames and register as a double-click. Use this to drive group/occurrence descent; two separate ux_click calls are too far apart in wall-clock time to pair."
    )]
    pub(super) async fn ux_double_click_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::ux_harness::UxMultiClickRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_ux_double_click(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "ux_drag",
        description = "Queue a live pointer drag through the Bevy input path. Use primary-window logical pixel coordinates, optional button left/right/middle, and optional step count."
    )]
    pub(super) async fn ux_drag_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::ux_harness::UxDragRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_ux_drag(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "ux_press_key",
        description = "Queue a key press and release through the live Bevy input path. Supports letters (case is preserved; uppercase and shifted symbols are sent with Shift held), digits, KeyG/Digit1-style names, period, minus, space, Tab, Escape, Delete, Backspace, Enter, ShiftLeft, and ShiftRight."
    )]
    pub(super) async fn ux_press_key_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::ux_harness::UxPressKeyRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_ux_press_key(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "align_preview",
        description = "Preview multi-entity axis alignment without applying it. Supports min, max, or center alignment on x, y, or z."
    )]
    pub(super) async fn align_preview_tool(
        &self,
        Parameters(params): Parameters<AlignRequest>,
    ) -> Result<CallToolResult, McpError> {
        let preview = self
            .request_align_preview(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(preview)
    }

    #[tool(
        name = "align_execute",
        description = "Align multiple entities along x, y, or z using min, max, or center semantics. Returns the applied positions."
    )]
    pub(super) async fn align_execute_tool(
        &self,
        Parameters(params): Parameters<AlignRequest>,
    ) -> Result<CallToolResult, McpError> {
        let preview = self
            .request_align_execute(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(preview)
    }

    #[tool(
        name = "distribute_preview",
        description = "Preview equal spacing or equal gap distribution along x, y, or z without applying it."
    )]
    pub(super) async fn distribute_preview_tool(
        &self,
        Parameters(params): Parameters<DistributeRequest>,
    ) -> Result<CallToolResult, McpError> {
        let preview = self
            .request_distribute_preview(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(preview)
    }

    #[tool(
        name = "distribute_execute",
        description = "Distribute multiple entities along x, y, or z using equal center spacing or equal edge gaps. Returns the applied positions."
    )]
    pub(super) async fn distribute_execute_tool(
        &self,
        Parameters(params): Parameters<DistributeRequest>,
    ) -> Result<CallToolResult, McpError> {
        let preview = self
            .request_distribute_execute(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(preview)
    }

    // --- Face Subdivision ---

    #[tool(
        name = "split_box_face",
        description = "Split a box entity into two boxes along a face axis. face_id 0-5 maps to -X,+X,-Y,+Y,-Z,+Z. split_position is 0.0-1.0 along the split axis. Returns the new element IDs for the two boxes and the CompositeSolid group."
    )]
    pub(super) async fn split_box_face_tool(
        &self,
        Parameters(params): Parameters<SplitBoxFaceRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_split_box_face(params.element_id, params.face_id, params.split_position)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    // --- Screenshot ---

    #[tool(
        name = "take_screenshot",
        description = "Capture a screenshot, save it to disk (omit path for a unique app-owned capture), and return both its path and inline image content for PNG/JPEG/WebP so network-only agents can inspect the pixels. By default the image is cropped to the active modeling viewport so app chrome is excluded, while authored viewport annotations such as dimensions remain visible. Pass include_ui=true to capture the full app window with egui panels and chrome for UX validation. PDF and SVG return the saved path."
    )]
    pub(super) async fn take_screenshot_tool(
        &self,
        Parameters(params): Parameters<TakeScreenshotRequest>,
    ) -> Result<CallToolResult, McpError> {
        let path = self
            .request_take_screenshot(params.path, params.include_ui)
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        screenshot_tool_result(path)
    }

    #[tool(
        name = "export_drawing",
        description = "VIEW export: write the current drawing view to PNG, PDF, DXF or SVG. The page is the drawn content plus margin (view-fitted), NOT the Draft paper, so a small drawing gives a small page. To write the Draft paper size (for example A4) use export_drafting_sheet. SVG is also accepted via the legacy `svd` file extension alias. Returns the saved path plus a receipt on native (bytes, blake3 digest, content summary, and summary.page stating the extent written; verify later with inspect_drawing_export); browsers return transport=browser_memory, mime_type and data_base64. Browser drawing exports require an orthographic camera."
    )]
    pub(super) async fn export_drawing_tool(
        &self,
        Parameters(params): Parameters<ExportDrawingRequest>,
    ) -> Result<CallToolResult, McpError> {
        let (path, receipt) = self
            .request_export_drawing(params.path)
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        drawing_export_tool_result(path, receipt)
    }

    #[tool(
        name = "export_drafting_sheet",
        description = "PAPER export: capture the current orthographic camera into a paper-mm DraftingSheet and export it. With an active Draft the page is that Draft's paper size (for example A4 297 x 210 mm) with the content centred at the Draft's scale; with no active Draft there is no paper, so the page is the content plus margin. summary.page reports the extent written, the Draft paper, and whether the content fits it. Extension selects the writer: .svg (paper-mm native), .pdf, .dxf (mm), or .png. Optional `scale_denominator` overrides the Draft scale (1:N), defaulting to the Draft scale, else 1:50. Refuses perspective cameras. Native returns path plus a receipt (bytes, blake3 digest, content summary; see inspect_drawing_export); browsers return transport=browser_memory, mime_type and data_base64. export_drawing is the view-fitted export instead."
    )]
    pub(super) async fn export_drafting_sheet_tool(
        &self,
        Parameters(params): Parameters<ExportDraftingSheetRequest>,
    ) -> Result<CallToolResult, McpError> {
        let (path, receipt) = self
            .request_export_drafting_sheet(params.path, params.scale_denominator)
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        drawing_export_tool_result(path, receipt)
    }

    #[tool(
        name = "inspect_drawing_export",
        description = "Verify a drawing export this session produced. Returns the export receipt: bytes, blake3 digest, and a content summary computed from the generated output (projected line count, text count, layers, annotation counts by kind, model-member count, sheet size and scale), plus whether the file on disk still matches the receipt. Compare it with drafting.inspect_drafts member_counts. Read-only and restricted to files written by export_drawing, export_drafting_sheet or core.export_drawing_* in this session; any other path is refused and file contents are never returned."
    )]
    pub(super) async fn inspect_drawing_export_tool(
        &self,
        Parameters(params): Parameters<InspectDrawingExportRequest>,
    ) -> Result<CallToolResult, McpError> {
        let path = params.path;
        let receipt = self
            .round_trip(|response| ModelApiRequest::InspectDrawingExport { path, response })
            .await
            .map_err(|error| McpError::internal_error(error.to_string(), None))?
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(receipt)
    }

    #[tool(
        name = "export.fidelity.describe",
        description = "Describe what an export surface preserves, degrades, or omits. Accepts optional surface or path; omit both to list all known manifests."
    )]
    pub(super) async fn export_fidelity_describe_tool(
        &self,
        Parameters(params): Parameters<ExportFidelityRequest>,
    ) -> Result<CallToolResult, McpError> {
        let manifests = if let Some(surface) = params.surface {
            vec![
                crate::plugins::export_fidelity::export_fidelity_manifest_for_surface(&surface)
                    .ok_or_else(|| {
                        McpError::invalid_params(
                            format!("unknown export fidelity surface: {surface}"),
                            None,
                        )
                    })?,
            ]
        } else if let Some(path) = params.path {
            vec![
                crate::plugins::export_fidelity::export_fidelity_manifest_for_path(&path)
                    .ok_or_else(|| {
                        McpError::invalid_params(
                            format!("could not infer export fidelity surface from path: {path}"),
                            None,
                        )
                    })?,
            ]
        } else {
            crate::plugins::export_fidelity::all_export_fidelity_manifests()
        };
        json_tool_result(manifests)
    }

    #[tool(
        name = "place_sheet_dimension",
        description = "Place a linear dimension in paper-millimetre coordinates on the DraftingSheet captured from the current orthographic view. `a`, `b`, and `offset` are 2D paper-mm vectors in the sheet's frame; they are inverse-projected to world-space and stored as a regular drafting_dimension. Refuses perspective cameras. Returns the created element id."
    )]
    pub(super) async fn place_sheet_dimension_tool(
        &self,
        Parameters(params): Parameters<PlaceSheetDimensionRequest>,
    ) -> Result<CallToolResult, McpError> {
        let element_id = self
            .request_place_sheet_dimension(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(element_id)
    }

    #[tool(
        name = "declare_elevation_intent",
        description = "Declare per-view design intent before geometry exists. Omit element_id to create a pending intent_id, or supply a semantic assembly id to persist the intent on it. elevations is an array of capability-defined intent objects; Core stores them verbatim. Bind a pending record with bind_elevation_intent. Loaded capabilities define automatic binding and validation; consult their guidance for supported fields and obligations."
    )]
    pub(super) async fn declare_elevation_intent_tool(
        &self,
        Parameters(params): Parameters<DeclareElevationIntentRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_declare_elevation_intent(params.element_id, params.label, params.elevations)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "bind_elevation_intent",
        description = "Attach a pending view intent to a semantic assembly using intent_id and element_id. Use the assembly_id returned by create_assembly. The description persists with that assembly; capability validators interpret its fields."
    )]
    pub(super) async fn bind_elevation_intent_tool(
        &self,
        Parameters(params): Parameters<BindElevationIntentRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_bind_elevation_intent(params.intent_id, params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "get_elevation_profile",
        description = "Project authored geometry into an orthographic elevation profile: sampled outline heights, apexes, material bands and visible material coverage. This geometry-derived representation excludes viewport gizmos and overlays. Use it to compare shape and appearance between runs; loaded capabilities define domain-specific form obligations."
    )]
    pub(super) async fn get_elevation_profile_tool(
        &self,
        Parameters(params): Parameters<GetElevationProfileRequest>,
    ) -> Result<CallToolResult, McpError> {
        let profile = self
            .request_get_elevation_profile(params.direction, params.resolution)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(profile)
    }

    #[tool(
        name = "set_surface_debug_render",
        description = "Toggle the false-colour material diagnostic pass, then inspect with take_screenshot. Resolved material ids receive distinct flat colours; surfaces without resolved materials appear magenta. This reports appearance assignments, not domain finish obligations. Capability validators determine which surfaces require materials. Presentation only; disable it before further authoring."
    )]
    pub(super) async fn set_surface_debug_render_tool(
        &self,
        Parameters(params): Parameters<SetSurfaceDebugRenderRequest>,
    ) -> Result<CallToolResult, McpError> {
        let enabled = self
            .request_set_surface_debug_render(params.enabled)
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(serde_json::json!({
            "surface_debug_render": enabled,
            "legend": "magenta = no resolved material; every other flat colour is one distinct resolved material id",
            "reading_it": "Magenta means no resolved material. Capability validators determine whether a surface requires a finish; a clean validation run does not imply zero magenta.",
        }))
    }

    #[tool(
        name = "frame_model",
        description = "Frame the orbit camera around the authored model and return the fitted bounding box."
    )]
    pub(super) async fn frame_model_tool(&self) -> Result<CallToolResult, McpError> {
        let bounds = self
            .request_frame_model()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(bounds)
    }

    #[tool(
        name = "frame_entities",
        description = "Frame the orbit camera around the given authored entities and return the fitted bounding box."
    )]
    pub(super) async fn frame_entities_tool(
        &self,
        Parameters(params): Parameters<FrameEntitiesRequest>,
    ) -> Result<CallToolResult, McpError> {
        let bounds = self
            .request_frame_entities(params.element_ids)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(bounds)
    }

    #[tool(
        name = "save_project",
        description = "Save the current project and return its resolved path. Omit path to save the current file or create a unique file in the app-owned directory disclosed by get_instance_info.local_project_storage. An explicit path still performs Save As."
    )]
    pub(super) async fn save_project_tool(
        &self,
        Parameters(params): Parameters<SaveProjectRequest>,
    ) -> Result<CallToolResult, McpError> {
        let path = self
            .request_save_project(params.path)
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(serde_json::json!({ "path": path }))
    }

    #[tool(
        name = "save_model",
        description = "Alias for save_project. Omit path to save the current file or create a unique app-owned project file; returns the resolved path for subsequent load_project."
    )]
    pub(super) async fn save_model_tool(
        &self,
        Parameters(params): Parameters<SaveProjectRequest>,
    ) -> Result<CallToolResult, McpError> {
        let path = self
            .request_save_project(params.path)
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(serde_json::json!({ "path": path }))
    }

    #[tool(
        name = "load_project",
        description = "Explicitly reload a Talos3D project from disk, even when the same clean document is already open, and return its resolved path. Replaces unsaved state and invalidates old edit proposals. Inspect get_instance_info to read the current path without reloading."
    )]
    pub(super) async fn load_project_tool(
        &self,
        Parameters(params): Parameters<LoadProjectRequest>,
    ) -> Result<CallToolResult, McpError> {
        let path = self
            .request_load_project(params.path)
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(serde_json::json!({ "path": path }))
    }

    // --- Semantic Assembly / Relation tools ---

    #[tool(
        name = "resolve_domain_term",
        description = "Resolve a word (any locale, e.g. 'bargeboard', 'vindskiva') to concepts. Returns EVERY candidate, never a nearest guess; two matches mean real ambiguity you must resolve. Each reports its contrasts, system, and the anchor kinds it must attach to plus who publishes them. Empty result = CorpusGap, not permission to improvise."
    )]
    pub(super) async fn resolve_domain_term_tool(
        &self,
        params: Parameters<super::concept_tools::ResolveDomainTermRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_resolve_domain_term(params.0)
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "assign_concept",
        description = "Claim a concept for an entity. This arms the admissibility kernel: its relations are then checked on every mutation path, interactive and MCP alike. Returns the anchor obligations it now carries. Removing a concept is an explicit downgrade, not a way around a refusal."
    )]
    pub(super) async fn assign_concept_tool(
        &self,
        params: Parameters<super::concept_tools::AssignConceptRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_assign_concept(params.0)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "publish_anchors",
        description = "Declare the anchors a host offers (e.g. a gable roof publishing arch.anchor.roof.rake_edge per gable end). Guests resolve against these; a host publishing no matching anchor offers nothing to attach to. Identity is publisher+kind+role, excluding coordinates, so regeneration invalidates dependents rather than detaching them."
    )]
    pub(super) async fn publish_anchors_tool(
        &self,
        params: Parameters<super::concept_tools::PublishAnchorsRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_publish_anchors(params.0)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "get_semantic_references",
        description = "Read versioned external vocabulary references ({authority, code, version}) of an entity (element_id), a Definition with its parameter/property descriptors (definition_id), or find every holder of one exact reference (reference). Each reference comes with the explanation an installed vocabulary provider gives from its pinned offline snapshot (multilingual labels, allowed values, units) or the reason it degraded (no provider, missing or stale snapshot, unknown concept). References are non-authoritative and never affect evaluation."
    )]
    pub(super) async fn get_semantic_references_tool(
        &self,
        params: Parameters<super::semantic_reference_tools::GetSemanticReferencesRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_get_semantic_references(params.0)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "set_semantic_references",
        description = "Replace (default), add or remove versioned external vocabulary references on an entity (element_id; one undoable edit plan), a Definition (definition_id), one of its parameters (definition_id + parameter_name), or one of its property-set descriptors (definition_id + property_set + property_name; undoable and saved with the project). Changing a vocabulary version is always this explicit edit: add the new reference and remove the old; nothing ever rewrites a binding for you."
    )]
    pub(super) async fn set_semantic_references_tool(
        &self,
        params: Parameters<super::semantic_reference_tools::SetSemanticReferencesRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_set_semantic_references(params.0)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "inspect_semantic_vocabularies",
        description = "List the installed offline vocabulary providers and the provenance of their pinned content (authority, pinned versions, content digests, counts). Empty means references are stored but cannot be explained."
    )]
    pub(super) async fn inspect_semantic_vocabularies_tool(
        &self,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_inspect_semantic_vocabularies()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "list_vocabulary",
        description = "List registered assembly types, member-role and parameter contracts, and relation types with endpoint restrictions. Knowledge-review/use scopes exclude project pattern drafts. Read this before choosing assembly or relation type names; element classes are a different registry."
    )]
    pub(super) async fn list_vocabulary_tool(&self) -> Result<CallToolResult, McpError> {
        let vocab = self
            .request_list_vocabulary(
                self.guidance_state
                    .snapshot()
                    .map(|s| s.scope)
                    .unwrap_or_default()
                    == super::guidance_session::GuidanceScope::Authoring,
            )
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(vocab)
    }

    #[tool(
        name = "create_assembly",
        description = "Create a semantic assembly with typed members and optionally create relations. Also creates and selects a physical group for the same members so the aggregate can be selected and transformed as one unit. The entire operation is one undoable unit. It returns TWO ids and they are not interchangeable: `assembly_id` is the semantic assembly (what validators evaluate and what `declare_elevation_intent` expects), while `group_element_id` is the physical group (what you transform or plant). `assembly_type` must be one of the registered assembly types - call `list_vocabulary` for valid assembly types, member roles and relation endpoint restrictions; element-class names are NOT assembly types. Prefer real leaf geometry as members: a recipe's `created_element_ids`, not its `root_element_id` marker."
    )]
    pub(super) async fn create_assembly_tool(
        &self,
        Parameters(params): Parameters<CreateAssemblyRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_create_assembly(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "add_assembly_members",
        description = "Append members with roles to an existing semantic assembly (assembly_id from create_assembly), as one undoable edit. Use it to give every member a role, for example once per iteration of a recipe loop that creates repeated members. Targets must exist; repeating an existing target+role pair is a no-op. Does not change the physical group."
    )]
    pub(super) async fn add_assembly_members_tool(
        &self,
        Parameters(params): Parameters<AddAssemblyMembersRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_add_assembly_members(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "preview_semantic_assembly_from_selection",
        description = "Preview the bottom-up Create Semantic Assembly flow for the current selection or explicit element IDs. Expands selected groups, returns searchable/ranked assembly type options, and returns valid member-role choices for the selected assembly type without mutating the model."
    )]
    pub(super) async fn preview_semantic_assembly_from_selection_tool(
        &self,
        Parameters(params): Parameters<SemanticAssemblyFromSelectionPreviewRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_preview_semantic_assembly_from_selection(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "create_semantic_assembly_from_selection",
        description = "Create a semantic assembly from the current selection or explicit element IDs after the user has chosen an assembly type and member role. Expands selected groups by default, annotates primitive members with component_role, creates a semantic assembly plus physical group, selects the new group, and commits as one undoable operation."
    )]
    pub(super) async fn create_semantic_assembly_from_selection_tool(
        &self,
        Parameters(params): Parameters<CreateSemanticAssemblyFromSelectionRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_create_semantic_assembly_from_selection(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "get_assembly",
        description = "Get full details of a semantic assembly by element ID, including members enriched with entity type and label."
    )]
    pub(super) async fn get_assembly_tool(
        &self,
        Parameters(params): Parameters<GetAssemblyRequest>,
    ) -> Result<CallToolResult, McpError> {
        let details = self
            .request_get_assembly(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(details)
    }

    #[tool(
        name = "list_assemblies",
        description = "List all semantic assemblies in the model with their type, label, and member count."
    )]
    pub(super) async fn list_assemblies_tool(&self) -> Result<CallToolResult, McpError> {
        let assemblies = self
            .request_list_assemblies()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(assemblies)
    }

    #[tool(
        name = "list_levels",
        description = "List level_datum entities in order with their provenance-bearing level_membership relations (scope resident/spanning/exceptional; provenance derived/authored/authored_override) and any dangling memberships. Membership is explicit and never inferred on read; propose derived memberships with the core.level_membership_propose edit request (list_edit_requests), edit with core.level_membership_assign / core.level_membership_remove. Create datums and memberships with create_entity (types level_datum, level_membership; see get_entity_creation_schema)."
    )]
    pub(super) async fn list_levels_tool(
        &self,
        Parameters(params): Parameters<ListLevelsRequest>,
    ) -> Result<CallToolResult, McpError> {
        let levels = self
            .request_list_levels(params.datum, params.member)
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(levels)
    }

    #[tool(
        name = "query_relations",
        description = "Query semantic relations, optionally filtering by source element ID, target element ID, or relation type."
    )]
    pub(super) async fn query_relations_tool(
        &self,
        Parameters(params): Parameters<QueryRelationsRequest>,
    ) -> Result<CallToolResult, McpError> {
        let relations = self
            .request_query_relations(params.source, params.target, params.relation_type)
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(relations)
    }

    #[tool(
        name = "list_assembly_members",
        description = "List the members of a specific assembly with their roles, types, and labels."
    )]
    pub(super) async fn list_assembly_members_tool(
        &self,
        Parameters(params): Parameters<ListAssemblyMembersRequest>,
    ) -> Result<CallToolResult, McpError> {
        let members = self
            .request_list_assembly_members(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(members)
    }

    // --- Refinement tools (PP70) ---

    #[tool(
        name = "get_refinement_state",
        description = "Get the declared refinement maturity of an entity. Returns one of: Conceptual, Schematic, Constructible, Detailed, FabricationReady."
    )]
    pub(super) async fn get_refinement_state_tool(
        &self,
        Parameters(params): Parameters<RefinementEntityRequest>,
    ) -> Result<CallToolResult, McpError> {
        let info = self
            .request_get_refinement_state(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(info)
    }

    #[tool(
        name = "get_obligations",
        description = "Get the obligation list for an entity, showing what sub-elements or claims must be resolved at each refinement state."
    )]
    pub(super) async fn get_obligations_tool(
        &self,
        Parameters(params): Parameters<RefinementEntityRequest>,
    ) -> Result<CallToolResult, McpError> {
        let obligations = self
            .request_get_obligations(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(obligations)
    }

    #[tool(
        name = "resolve_obligation",
        description = "Record that a per-entity class obligation is met (SatisfiedBy a sub-element), \
            or explicitly Deferred / Waived with a reason. \
            \n\nPromotion to a refinement level gates on every in-force obligation \
            (required_by_state <= target_state) being resolved. An Unresolved obligation \
            blocks the promotion; use this tool to clear the block before calling \
            promote_refinement. \
            \n\nResolution variants: \
            `{ satisfied_by: { element_id: <u64> } }` — child element satisfies the obligation; \
            `{ deferred: { reason: \"<string>\" } }` — obligation intentionally deferred; \
            `{ waived: { rationale: \"<string>\" } }` — obligation explicitly out of scope. \
            \n\nThe change is recorded through the history pipeline and is undoable. \
            Returns the updated obligation set for the entity."
    )]
    pub(super) async fn resolve_obligation_tool(
        &self,
        Parameters(params): Parameters<super::request::ResolveObligationRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_resolve_obligation(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "get_authoring_provenance",
        description = "Get the authoring provenance for an entity — how it was created (Freeform, ViaRecipe, Imported, or Refined from a coarser entity)."
    )]
    pub(super) async fn get_authoring_provenance_tool(
        &self,
        Parameters(params): Parameters<RefinementEntityRequest>,
    ) -> Result<CallToolResult, McpError> {
        let provenance = self
            .request_get_authoring_provenance(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(provenance)
    }

    #[tool(
        name = "get_claim_grounding",
        description = "Get per-claim grounding for an entity, optionally filtered to a specific claim path. Members generated from shared knowledge carry a runtime-stamped ReleasedKnowledge grounding with asset_id, asset_kind and the exact content_hash that produced them; agents cannot supply it. The is_promotion_critical flag is false in PP70 (element-class descriptors land in PP74)."
    )]
    pub(super) async fn get_claim_grounding_tool(
        &self,
        Parameters(params): Parameters<ClaimGroundingRequest>,
    ) -> Result<CallToolResult, McpError> {
        let entries = self
            .request_get_claim_grounding(params.element_id, params.path)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(entries)
    }

    #[tool(
        name = "get_setting_out_contract",
        description = "Read the invariant datum, locked dimensions, signed envelope reservations, provenance, confidence, and tolerance governing refinement of an entity."
    )]
    pub(super) async fn get_setting_out_contract_tool(
        &self,
        Parameters(params): Parameters<RefinementEntityRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_get_setting_out_contract(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "set_setting_out_contract",
        description = "Set an explicit provenance-bearing setting-out contract before refinement. Offsets are millimetres on the negative and positive side of the invariant datum. Promotion preserves it silently when a resolved stack fits; an incompatible stack is blocked with DimensionImpact choices."
    )]
    pub(super) async fn set_setting_out_contract_tool(
        &self,
        Parameters(request): Parameters<SetSettingOutContractRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_set_setting_out_contract(request)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "promote_refinement",
        description = "Promote an entity to a higher refinement state. When `recipe_id` is \
            supplied, the named recipe's `generate` function runs synchronously, creating \
            sub-element geometry (occurrences, relations, etc.) and satisfying obligations. \
            Available recipes are discovered via `select_recipe` or `list_recipe_families`; \
            prefer `instantiate_recipe` to create a new element AND run its recipe in one call. \
            The promotion is undoable. \
            \n\nIf the response carries `promotion_blocked`, the recipe's geometry WAS created \
            (see `created_element_ids`) but the obligation gate blocked the state advance \
            (`new_state` == `previous_state`). Do NOT re-run the recipe; resolve the listed \
            obligations with `resolve_obligation`, then promote again without `recipe_id`."
    )]
    pub(super) async fn promote_refinement_tool(
        &self,
        Parameters(params): Parameters<PromoteRefinementRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_promote_refinement(
                params.element_id,
                params.target_state,
                params.recipe_id,
                params.overrides.unwrap_or_default(),
            )
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "infer_refinement_goal",
        description = "Infer and persist a Candidate scoped refinement goal from structured ordered evidence: explicit target, downstream deliverable, requested explicitness, selected-scope context, evidence-backed prior, then Conceptual fallback. This is not keyword matching: requested_outcomes is read-back text and nouns alone do not force a level. Returns provenance, confidence, alternatives, coverage, plans, and a one-line user-language read-back."
    )]
    pub(super) async fn infer_refinement_goal_tool(
        &self,
        Parameters(request): Parameters<crate::plugins::refinement::InferRefinementGoalRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_infer_refinement_goal(request)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "plan_refinement_goal",
        description = "Create a persisted Candidate refinement goal for explicit Entity or RefinementSubtree scopes. Returns the exact revision-fenced promotion plans, provenance, scoped coverage, capability fingerprint, and one-line outcome read-back. This does not mutate active refinement state; after review, apply_refinement_goal is the explicit acceptance and commit action."
    )]
    pub(super) async fn plan_refinement_goal_tool(
        &self,
        Parameters(params): Parameters<CreateRefinementGoalRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_create_refinement_goal(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "list_refinement_goals",
        description = "List persisted refinement goals with active scoped coverage and their captured promotion plans. Goal progress is separate from active refinement truth."
    )]
    pub(super) async fn list_refinement_goals_tool(&self) -> Result<CallToolResult, McpError> {
        json_tool_result(self.request_list_refinement_goals().await)
    }

    #[tool(
        name = "apply_refinement_goal",
        description = "Explicitly accept and commit a Candidate scoped refinement goal, or resume an already Accepted goal, through its exact captured target plans. Refuses stale revisions/capability snapshots and never expands selection to unrelated entities. Returns applied and blocked targets plus coverage."
    )]
    pub(super) async fn apply_refinement_goal_tool(
        &self,
        Parameters(params): Parameters<RefinementGoalIdRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_apply_refinement_goal(params.goal_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "preview_demote_refinement",
        description = "Preview an explicit demotion without mutation. Returns the revision-fenced target scope and exact higher-detail branches that commit will park. Pass its plan_id as preview_plan_id and base_model_revision to demote_refinement after review."
    )]
    pub(super) async fn preview_demote_refinement_tool(
        &self,
        Parameters(params): Parameters<DemoteRefinementRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_preview_demote_refinement(params.element_id, params.target_state)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "demote_refinement",
        description = "Explicitly commit a demotion using the same shared plan returned by preview_demote_refinement. Supply preview_plan_id and base_model_revision from that preview. Generated refinement branches are parked, not deleted, and the demotion is undoable; intervening model changes are refused."
    )]
    pub(super) async fn demote_refinement_tool(
        &self,
        Parameters(params): Parameters<DemoteRefinementRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_demote_refinement(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "inspect_refinement_branches",
        description = "List active and parked refinement branches for an entity. Parked branches are dormant but inspectable. Reactivation requires compatible native inputs and the same target state; inspect compatibility and available_actions. Changed native inputs or legacy basis require regeneration."
    )]
    pub(super) async fn inspect_refinement_branches_tool(
        &self,
        Parameters(params): Parameters<InspectRefinementBranchesRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_inspect_refinement_branches(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "rebase_refinement_branch",
        description = "Explicitly three-way rebase a PARKED refinement branch over current generator controls. The stored branch basis is the merge base. Supply current authored controls and the new generator controls. Conflicts are returned without mutation unless each path is listed in confirm_authored_wins; confirmed authored values win and are never silently dropped. The branch remains parked after rebase. Changed native inputs, dimensional contracts or legacy basis require regeneration; parameter-only rebase cannot validate old geometry."
    )]
    pub(super) async fn rebase_refinement_branch_tool(
        &self,
        Parameters(request): Parameters<RebaseRefinementBranchRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_rebase_refinement_branch(request)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "regenerate_refinement_branch",
        description = "Explicitly replace a PARKED stale refinement branch with current generator output. This permanently discards the parked subtree before regenerating, so confirm_discard_parked_branch must be true. Inspect available_actions first; parameter-only rebase is available only when native inputs and dimensional contracts remain compatible. Preserve required authored choices explicitly before discarding."
    )]
    pub(super) async fn regenerate_refinement_branch_tool(
        &self,
        Parameters(request): Parameters<RegenerateRefinementBranchRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_regenerate_refinement_branch(request)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "discard_refinement_branch",
        description = "Permanently discard a parked refinement branch by parent_element_id and child_element_id. Active branches must be demoted/parked before they can be discarded."
    )]
    pub(super) async fn discard_refinement_branch_tool(
        &self,
        Parameters(params): Parameters<DiscardRefinementBranchRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_discard_refinement_branch(params.parent_element_id, params.child_element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "run_validation",
        description = "Run the registered validators against an entity and return findings. In PP70 this runs only the DeclaredStateRequiresResolvedObligations validator."
    )]
    pub(super) async fn run_validation_tool(
        &self,
        Parameters(params): Parameters<RefinementEntityRequest>,
    ) -> Result<CallToolResult, McpError> {
        let findings = self
            .request_run_validation(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(findings)
    }

    #[tool(
        name = "explain_finding",
        description = "Return the rationale for a specific validator finding by finding_id."
    )]
    pub(super) async fn explain_finding_tool(
        &self,
        Parameters(params): Parameters<ExplainFindingRequest>,
    ) -> Result<CallToolResult, McpError> {
        let explanation = self
            .request_explain_finding(params.finding_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(explanation)
    }

    // --- Descriptor discovery tools (PP71) ---

    #[tool(
        name = "list_element_classes",
        description = "List all registered element classes (e.g. wall_assembly, foundation_system). \
            Each entry includes the id, label, description, and semantic roles. corpus_release names the shared-corpus asset and revision an entry is served from; null means compiled into the app or authored in the project."
    )]
    pub(super) async fn list_element_classes_tool(&self) -> Result<CallToolResult, McpError> {
        let classes = self.request_list_element_classes().await;
        json_tool_result(classes)
    }

    #[tool(
        name = "get_capability_snapshot",
        description = "Return a bounded dynamic-knowledge capability index for progressive MCP discovery. \
            The default response is compact: counts, short id lists, first-class no-curated-path summaries \
            with one shared curated_gap_route, outstanding must-read guidance card ids, and agentic \
            run-contract pointers. must_read_* lists only resources this session has NOT read yet; \
            resources already delivered (inline in get_agent_guidance_packet or through their retrieval \
            tool) are reported under already_read_* and need not be fetched again. A changed revision \
            moves one back to must_read. Pass expanded=true for diagnostics. computed.corpus_revisions maps each listed id served from the shared corpus to its installed revision."
    )]
    pub(super) async fn get_capability_snapshot_tool(
        &self,
        Parameters(params): Parameters<CapabilitySnapshotRequest>,
    ) -> Result<CallToolResult, McpError> {
        // The negotiated task selects the same required set the session
        // bootstrapped with; before negotiation nothing is task-scoped.
        let context = self.guidance_state.task_context().unwrap_or_default();
        let mut snapshot = self
            .request_get_capability_snapshot(params.expanded, context)
            .await;
        // Session-contract invariant: next_tools must only name tools the
        // active profile actually advertises, so a gated session is never
        // steered toward a tool it cannot call.
        let profile = self.profile_state.get();
        let scope = self
            .guidance_state
            .snapshot()
            .map(|state| state.scope)
            .unwrap_or_default();
        let knowledge_review = scope != super::guidance_session::GuidanceScope::Authoring;
        if knowledge_review {
            snapshot.must_read_guidance_card_ids.clear();
            snapshot.must_read_agent_skill_ids.clear();
            snapshot.optional_guidance.clear();
            snapshot.must_read_before_mutation_card_ids.clear();
        }
        // One read state owns every obligation. Advertising a resource the
        // bootstrap already delivered as still-must-read is what makes an
        // agent transfer the same guidance bytes a second time.
        let (cards, read_cards) = self
            .guidance_state
            .partition_reads(snapshot.must_read_guidance_card_ids, card_key);
        snapshot.must_read_guidance_card_ids = cards;
        snapshot.already_read_guidance_card_ids = read_cards;
        let (skills, read_skills) = self
            .guidance_state
            .partition_reads(snapshot.must_read_agent_skill_ids, skill_key);
        snapshot.must_read_agent_skill_ids = skills;
        snapshot.already_read_agent_skill_ids = read_skills;
        snapshot.next_tools.retain(|tool| {
            profile_allows(profile, tool)
                && (!knowledge_review || super::guidance_session::knowledge_scope_tool(scope, tool))
        });
        // Count skills as `list_agent_skills` serves them, so the snapshot
        // agrees with that listing and with the released skill total.
        snapshot.count_agent_skills(&self.cached_skill_list().await);
        json_tool_result(snapshot)
    }

    #[tool(
        name = "list_recipe_families",
        description = "List registered recipe families. Pass element_class to filter to a specific \
            class (e.g. 'wall_assembly'), or family_id to read one family. Each entry includes the id, \
            label, parameters, and supported refinement levels. Set include_session_drafts=true to \
            append installed session drafts. corpus_release names the shared-corpus asset and revision an entry is served from; null means compiled into the app or authored in the project."
    )]
    pub(super) async fn list_recipe_families_tool(
        &self,
        Parameters(params): Parameters<ListRecipeFamiliesRequest>,
    ) -> Result<CallToolResult, McpError> {
        let mut families = self
            .request_list_recipe_families(params.element_class, params.include_session_drafts)
            .await;
        if let Some(family_id) = params.family_id.as_deref() {
            families.retain(|family| family.id == family_id);
        }
        json_tool_result(families)
    }

    #[tool(
        name = "select_recipe",
        description = "Return viable recipe families for an element class, ranked by weight. \
            In PP71 all viable recipes tie at 1.0 (real priors land in PP76). \
            Viable means the recipe's supported_refinement_levels includes the target_state. \
            Context schema: { target_state: string, jurisdiction?: string, region?: string, \
            locale?: string, include_session_drafts?: bool }. Region-scoped learned recipes \
            are returned only when the requested jurisdiction/region/locale matches; generic \
            recipes remain visible. corpus_release names the shared-corpus asset and revision an entry is served from; null means compiled into the app or authored in the project."
    )]
    pub(super) async fn select_recipe_tool(
        &self,
        Parameters(params): Parameters<SelectRecipeRequest>,
    ) -> Result<CallToolResult, McpError> {
        let ranking = self
            .request_select_recipe(params.element_class, params.context)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(ranking)
    }

    #[tool(
        name = "list_legacy_knowledge_assets",
        description = "List shared legacy knowledge candidates for curator migration. Excludes private project/occurrence data and already installed dynamic assets. Portable=false means a native callback cannot be migrated as executable data. Listing grants no publication authority."
    )]
    pub(super) async fn list_legacy_knowledge_assets_tool(
        &self,
    ) -> Result<CallToolResult, McpError> {
        json_tool_result(
            self.round_trip(|response| ModelApiRequest::ListLegacyKnowledgeAssets { response })
                .await
                .map_err(|e| McpError::internal_error(e, None))?,
        )
    }
    #[tool(
        name = "get_legacy_knowledge_asset",
        description = "Read one shared legacy asset as bounded structured data with a snapshot hash. Inspect evidence and rights independently; embedded trust/review labels are not approval. No filesystem access or model creation is required."
    )]
    pub(super) async fn get_legacy_knowledge_asset_tool(
        &self,
        Parameters(request): Parameters<crate::plugins::knowledge_cloud::LegacyRequest>,
    ) -> Result<CallToolResult, McpError> {
        json_tool_result(
            self.round_trip(|response| ModelApiRequest::GetLegacyKnowledgeAsset {
                request,
                response,
            })
            .await
            .map_err(|e| McpError::internal_error(e, None))?
            .map_err(|e| McpError::invalid_params(e, None))?,
        )
    }

    #[tool(
        name = "get_knowledge_payload_schema",
        description = "Read the runtime-derived wire schema for a portable knowledge payload kind. Supports catalog.v1, recipe.v1, parametric_type.v1, definition_library.v1 and corpus_passage.v1. Use candidate_runtime.v1 for the isolated evaluation request schema and exact supported native tool schemas. No domain facts, source access or authoring guidance are needed to inspect the schema."
    )]
    pub(super) async fn get_knowledge_payload_schema_tool(
        &self,
        Parameters(request): Parameters<crate::plugins::knowledge_cloud::PayloadSchemaRequest>,
    ) -> Result<CallToolResult, McpError> {
        json_tool_result(
            self.round_trip(|response| ModelApiRequest::KnowledgePayloadSchema {
                kind: request.kind,
                response,
            })
            .await
            .map_err(|e| McpError::internal_error(e, None))?
            .map_err(|e| McpError::invalid_params(e, None))?,
        )
    }

    #[tool(
        name = "check_knowledge_candidate",
        description = "Check a typed candidate through the runtime payload decoder in disposable registries, without installation, publication or model edits. Parametric driver cases return evaluated member geometry. For catalog.v1, supply up to 16 catalog_queries object filters to execute actual native queries in disposable registries and inspect catalog_cases (counts, up to 100 rows each, full result hashes). Recipe/Definition checks are structural only. Independent source review and rendered authoring acceptance remain required."
    )]
    pub(super) async fn check_knowledge_candidate_tool(
        &self,
        Parameters(request): Parameters<crate::plugins::knowledge_cloud::CandidateCheck>,
    ) -> Result<CallToolResult, McpError> {
        json_tool_result(
            self.round_trip(|response| ModelApiRequest::CheckKnowledgeCandidate {
                request,
                response,
            })
            .await
            .map_err(|e| McpError::internal_error(e, None))?
            .map_err(|e| McpError::invalid_params(e, None))?,
        )
    }

    #[tool(
        name = "evaluate_legacy_knowledge_asset",
        description = "Inspect an exact shared legacy parametric snapshot in an isolated GPU scene without manufacturing a publication candidate. Pass the id and snapshot_sha256 from get_legacy_knowledge_asset; rights and evidence remain unresolved. Optional drivers, placement and ordered edits. Rejects changed snapshots and private assets. Never installs, submits, reviews or publishes knowledge or edits the user model."
    )]
    pub(super) async fn evaluate_legacy_knowledge_asset_tool(
        &self,
        Parameters(input): Parameters<
            crate::plugins::knowledge_cloud::candidate_runtime::LegacyEvaluation,
        >,
    ) -> Result<CallToolResult, McpError> {
        let receipt = self
            .round_trip(|response| ModelApiRequest::GetLegacyKnowledgeAsset {
                request: crate::plugins::knowledge_cloud::LegacyRequest {
                    kind: "parametric_type.v1".into(),
                    id: input.id.clone(),
                },
                response,
            })
            .await
            .map_err(|e| McpError::internal_error(e, None))?
            .map_err(|e| McpError::invalid_params(e, None))?;
        let request =
            crate::plugins::knowledge_cloud::candidate_runtime::from_legacy(input, receipt)
                .map_err(|e| McpError::invalid_params(e, None))?;
        self.evaluate_knowledge_candidate_tool(Parameters(request))
            .await
    }

    #[tool(
        name = "evaluate_knowledge_candidate",
        description = "Execute a bounded parametric candidate in a disposable scene using ordinary create/driver handlers, report AABB checks and return an isolated GPU image. An isolated self-test: never installs, submits, reviews or publishes candidate knowledge, and never edits the user document. Plain preview supports parametric_type.v1, at most128 members and16 driver edits. Scenarios also support portable recipe.v1 and definition_library.v1, including compound parts through the ordinary occurrence renderer. Optional scenario uses up to32 flat AuthoringScript calls in an empty native document to observe create/edit/assembly/delete, undo/redo and an in-memory native save/reopen. Call get_knowledge_payload_schema with kind candidate_runtime.v1 for exact request and tool schemas before writing a scenario. An expected rejection leaving an empty scene returns explicit no-geometry observations without an image or visual-acceptance claim. Neutral render materials; no rights, structural or independent qualification. Unsupported operations remain capability gaps."
    )]
    pub(super) async fn evaluate_knowledge_candidate_tool(
        &self,
        Parameters(request): Parameters<
            crate::plugins::knowledge_cloud::candidate_runtime::Request,
        >,
    ) -> Result<CallToolResult, McpError> {
        // One bounded offline computation. The frame thread only uploads the
        // prepared meshes; it never runs candidate expressions or serializes
        // observations. No private document data enters the worker.
        static SLOT: std::sync::OnceLock<std::sync::Arc<tokio::sync::Semaphore>> =
            std::sync::OnceLock::new();
        let permit = SLOT
            .get_or_init(|| std::sync::Arc::new(tokio::sync::Semaphore::new(1)))
            .clone()
            .try_acquire_owned()
            .map_err(|_| McpError::invalid_params("Candidate evaluator busy", None))?;
        let classes = self
            .round_trip(|response| ModelApiRequest::CandidateRuntimeClasses { response })
            .await
            .map_err(|e| McpError::internal_error(e, None))?;
        let (scene, _permit) = tokio::task::spawn_blocking(move || {
            (
                crate::plugins::knowledge_cloud::candidate_runtime::evaluate_in(request, classes),
                permit,
            )
        })
        .await
        .map_err(|e| McpError::internal_error(e.to_string(), None))?;
        let scene = scene.map_err(|e| McpError::invalid_params(e, None))?;
        let (report, png) = self
            .round_trip(|response| ModelApiRequest::EvaluateKnowledgeCandidate {
                scene: Box::new(scene),
                response,
            })
            .await
            .map_err(|e| McpError::internal_error(e, None))?
            .map_err(|e| McpError::invalid_params(e, None))?;
        let mut content = vec![Content::json(
            crate::plugins::knowledge_cloud::candidate_runtime::compact_scenario_report(report),
        )?];
        if let Some(png) = png {
            content.push(Content::image(png, "image/png"));
        }
        Ok(CallToolResult::success(content))
    }

    #[tool(
        name = "get_knowledge_runtime_observations",
        description = "Read the bounded native knowledge lifecycle chain: signed list_knowledge_assets discovery (including empty results), exact get_knowledge_asset reads, installation, catalog queries, supported asset use and verification (inspect_element_geometry, get_world_aabb, check_overlaps, check_floating and check_clearance runs over elements the asset authored, one event per exact revision). Discovery/read response hashes bind actual MCP results. Hashes prove which runtime revision was used, not source rights or semantic acceptance. No credentials or evaluation arm labels are returned."
    )]
    pub(super) async fn knowledge_observations_tool(&self) -> Result<CallToolResult, McpError> {
        let value = self
            .round_trip(ModelApiRequest::KnowledgeObservations)
            .await
            .map_err(|e| McpError::internal_error(e, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "list_knowledge_assets",
        description = "List signed current dynamic knowledge assets and retire installed revisions that have changed or been withdrawn. This retrieves data independently of app builds; it does not edit the model. Use get_knowledge_asset to inspect applicability and install_knowledge_asset to load a compatible exact revision."
    )]
    pub(super) async fn list_knowledge_assets_tool(&self) -> Result<CallToolResult, McpError> {
        let (connection, scope) = self.knowledge_connection().await?;
        let (_, store) = self.curation_context().await;
        let index =
            crate::plugins::knowledge_cloud::index_scoped(&connection, &store, scope.as_ref())
                .await
                .map_err(|e| McpError::internal_error(e, None))?;
        let result = self
            .round_trip(|response| ModelApiRequest::ReconcileKnowledgeAssets { index, response })
            .await
            .map_err(|e| McpError::internal_error(e, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "get_knowledge_asset",
        description = "Read the exact signed released knowledge asset by asset_id (the corpus asset id: the `id` of a list_knowledge_assets entry or the `asset_id` of a corpus_release marker) and content_hash. A `knowledge:<hex>` artifact id is resolved when it names exactly one current release; otherwise the error routes to the right id. Returns typed data, applicability, limitations and evidence. Does not install or instantiate it; a release is not a verified project outcome. installed=true means this exact revision is already served: rediscover it with next_tool instead of reinstalling."
    )]
    pub(super) async fn get_knowledge_asset_tool(
        &self,
        Parameters(request): Parameters<crate::plugins::knowledge_cloud::AssetRequest>,
    ) -> Result<CallToolResult, McpError> {
        let (connection, scope) = self.knowledge_connection().await?;
        let (_, store) = self.curation_context().await;
        let asset = crate::plugins::knowledge_cloud::retrieve_scoped(
            &connection,
            &store,
            &request,
            scope.as_ref(),
        )
        .await
        .map_err(retrieval_error)?;
        let value = self
            .round_trip(|response| ModelApiRequest::InspectKnowledgeAsset {
                admitted: Box::new(asset),
                response,
            })
            .await
            .map_err(|e| McpError::internal_error(e, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "install_knowledge_asset",
        description = "Fetch and install one exact current signed knowledge revision into the application registries without rebuilding the app or modifying model entities. Accepts identity only, never caller-supplied asset bytes or trust labels. Rediscover and use the resulting path; validate the authored result separately."
    )]
    pub(super) async fn install_knowledge_asset_tool(
        &self,
        Parameters(request): Parameters<crate::plugins::knowledge_cloud::AssetRequest>,
    ) -> Result<CallToolResult, McpError> {
        let (connection, scope) = self.knowledge_connection().await?;
        let (_, store) = self.curation_context().await;
        let admitted = Box::new(
            crate::plugins::knowledge_cloud::retrieve_scoped(
                &connection,
                &store,
                &request,
                scope.as_ref(),
            )
            .await
            .map_err(retrieval_error)?,
        );
        let missing = super::missing_knowledge_tools(
            crate::plugins::knowledge_cloud::required_tools(&admitted),
        );
        if !missing.is_empty() {
            return Err(McpError::invalid_params(
                "Knowledge requires unavailable runtime tools",
                Some(json!({"missing_required_tool_ids":missing,"route":"CapabilityGap"})),
            ));
        }
        let result = self
            .round_trip(|response| ModelApiRequest::InstallKnowledgeAsset { admitted, response })
            .await
            .map_err(|e| McpError::internal_error(e, None))?
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "discover_curated_paths",
        description = "Additive dynamic-knowledge discovery endpoint. Returns existing curated \
            paths plus an explicit NoCuratedPath gap candidate when recipe, parametric, or prior \
            coverage is missing. Put task scope in context: target_state, jurisdiction/region/locale, \
            and include_session_drafts. Scoped learned assets are filtered to the requested region \
            so discovery stays progressive instead of flooding the agent with every jurisdiction pack. \
            Responses are bounded: only the top-ranked recipes inline their parameter schema, the \
            rest carry omitted_detail.retrieve; a section owned by another path kind is listed \
            compactly under compact_sections with the call that returns its full entries. corpus_release names the shared-corpus asset and revision an entry is served from; null means compiled into the app or authored in the project."
    )]
    pub(super) async fn discover_curated_paths_tool(
        &self,
        Parameters(params): Parameters<CuratedPathDiscoveryRequest>,
    ) -> Result<CallToolResult, McpError> {
        let requested = params.clone();
        let (connection, scope) = self.knowledge_connection().await?;
        let (_, store) = self.curation_context().await;
        let remote =
            crate::plugins::knowledge_cloud::index_scoped(&connection, &store, scope.as_ref())
                .await;
        if let Ok(index) = &remote {
            self.round_trip(|response| ModelApiRequest::ReconcileKnowledgeAssets {
                index: index.clone(),
                response,
            })
            .await
            .map_err(|e| McpError::internal_error(e, None))?;
        }
        let discovery = self
            .request_discover_curated_paths(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        let mut value = serde_json::to_value(&discovery)
            .map_err(|e| McpError::internal_error(e.to_string(), None))?;
        let mut available = Vec::new();
        if let Ok(index) = &remote {
            for entry in &index.assets {
                if entry.asset["path_kind"] != discovery.path_kind {
                    continue;
                }
                if let Some(class) = requested.element_class.as_deref() {
                    if !entry.asset["element_classes"].as_array().is_some_and(|v| {
                        v.iter()
                            .any(|v| v.as_str().is_some_and(|v| v.eq_ignore_ascii_case(class)))
                    }) {
                        continue;
                    }
                }
                available.push(json!({"asset":entry.asset,"content_hash":entry.content_hash,"executable":false,"installable":true,"next_tool":"install_knowledge_asset","arguments":{"asset_id":entry.asset["id"],"content_hash":entry.content_hash},"note":"Reviewed portable data; install and rediscover execution/applicability before authoring."}));
            }
        }
        value["cloud_knowledge_available"] = json!(remote.is_ok());
        if let Err(error) = &remote {
            value["cloud_knowledge_error"] = json!(error);
            value["coverage_status"] = json!("unknown_remote_corpus_unavailable");
        }
        released_knowledge_action(&mut value, &available);
        value["released_knowledge_assets"] = json!(available);
        if discovery.no_curated_path.is_some() && available.is_empty() && remote.is_ok() {
            let topic = requested
                .element_class
                .unwrap_or_else(|| "unspecified_knowledge".into());
            let question = requested
                .query
                .filter(|q| !q.trim().is_empty())
                .unwrap_or_else(|| format!("Missing {} coverage for {topic}", discovery.path_kind));
            value["curation"] = self
                .capture_knowledge_gap(topic, question, discovery.path_kind)
                .await;
        }
        json_tool_result(value)
    }

    #[tool(
        name = "instantiate_recipe",
        description = "Create a semantic element and immediately run a curated recipe to generate \
            its sub-element geometry as one undo/redo operation, with recipe provenance on every output. This is the preferred one-call alternative \
            to the two-step pattern of `create_entity` + `promote_refinement { recipe_id }`. \
            \n\nRequired: `family_id` (recipe family id from `select_recipe`), `target_class` \
            (element class, e.g. `\"wall_assembly\"`), `parameters` (recipe-specific driver map, \
            e.g. `{\"length_mm\": 4000, \"height_mm\": 2700, \"thickness_mm\": 140}`). \
            \nOptional: `placement` (`{ translate: [x,y,z] }` in **metres**), \
            `target_state` (if omitted, uses `\"Constructible\"` only when the recipe supports it; \
            otherwise uses the lowest declared supported state). \
            \n\nReturns `{ root_element_id, group_element_id, created_element_ids, state }`. \
            `root_element_id` is the semantic anchor and may be a tiny marker; do not use it \
            as the visible wall/roof/foundation member of a larger building assembly when \
            `group_element_id` or `created_element_ids` are present. For validation-relevant \
            assemblies, add the aggregate `group_element_id` or the actual generated elements \
            as members. The aggregate carries the recipe's semantics when present. \
            \n\nIf the response carries `promotion_blocked`, the geometry WAS created (it is \
            listed in `created_element_ids`) but the promotion gate blocked the refinement \
            claim on the listed `unsatisfied_obligations`. Do NOT retry this call — that \
            duplicates geometry. Resolve each obligation with `resolve_obligation` on \
            `promotion_blocked.obligation_element_id`, then call `promote_refinement` on that element."
    )]
    pub(super) async fn instantiate_recipe_tool(
        &self,
        Parameters(params): Parameters<InstantiateRecipeRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = match self.request_instantiate_recipe(params).await {
            Ok(value) => value,
            Err(error) => {
                let receipt = self.capture_operation_failure("instantiate_recipe").await;
                return Err(McpError::invalid_params(
                    error,
                    Some(json!({"curation":receipt})),
                ));
            }
        };
        json_tool_result(result)
    }

    // --- PP74: Constraint layer tools ---

    #[tool(
        name = "list_constraints",
        description = "List all registered constraint descriptors. Each entry includes the id, \
            label, description, default_severity, rationale, and applicability filter. Pass \
            scope to filter (not yet interpreted in PP74 — all constraints returned)."
    )]
    pub(super) async fn list_constraints_tool(
        &self,
        Parameters(params): Parameters<ListConstraintsRequest>,
    ) -> Result<CallToolResult, McpError> {
        let constraints = self.request_list_constraints(params.scope).await;
        json_tool_result(constraints)
    }

    #[tool(
        name = "run_validation_v2",
        description = "Run all registered constraints against an entity (or the whole model if \
            element_id is omitted). Returns findings from the PP74 orchestration engine. \
            Forces a fresh sweep before returning."
    )]
    pub(super) async fn run_validation_v2_tool(
        &self,
        Parameters(params): Parameters<RunValidationV2Request>,
    ) -> Result<CallToolResult, McpError> {
        let findings = self.request_run_validation_v2(params.element_id).await;
        json_tool_result(findings)
    }

    #[tool(
        name = "explain_finding_v2",
        description = "Look up a finding by its finding_id and return the full rationale, \
            constraint id, subject entity, and backlink. Reads from the Findings cache \
            populated by the last validation sweep."
    )]
    pub(super) async fn explain_finding_v2_tool(
        &self,
        Parameters(params): Parameters<ExplainFindingV2Request>,
    ) -> Result<CallToolResult, McpError> {
        let explanation = self
            .request_explain_finding_v2(params.finding_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(explanation)
    }

    #[tool(
        name = "preview_promotion",
        description = "Preview the obligation set and validation findings that would result from \
            promoting an entity to a target state, without permanently mutating the world. \
            Returns a read-only promotion plan and leaves the active graph unchanged."
    )]
    pub(super) async fn preview_promotion_tool(
        &self,
        Parameters(params): Parameters<PreviewPromotionRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_preview_promotion(
                params.element_id,
                params.target_state,
                params.recipe_id,
                params.overrides,
            )
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    // --- PP75: Catalog providers ---

    #[tool(
        name = "list_catalog_providers",
        description = "List all registered catalog providers. Each entry includes the id, label, \
            description, category, region, license, source_version and query_contract. Read supported filter fields/types before querying; probe_catalog_scope compares provider scope declarations."
    )]
    pub(super) async fn list_catalog_providers_tool(&self) -> Result<CallToolResult, McpError> {
        let providers = self.request_list_catalog_providers().await;
        json_tool_result(providers)
    }

    // --- PP76: Generation priors ---

    #[tool(
        name = "list_generation_priors",
        description = "List all registered generation priors. Each entry includes id, label, \
            description, scope (as a JSON object with a 'kind' discriminant), license, and \
            source_version. Pass an optional scope_filter object with 'element_class' or \
            'claim_path' keys to narrow the results; omit it to return all priors. corpus_release names the shared-corpus asset and revision an entry is served from; null means compiled into the app or authored in the project."
    )]
    pub(super) async fn list_generation_priors_tool(
        &self,
        Parameters(params): Parameters<ListGenerationPriorsRequest>,
    ) -> Result<CallToolResult, McpError> {
        let priors = self
            .request_list_generation_priors(params.scope_filter)
            .await;
        json_tool_result(priors)
    }

    #[tool(
        name = "catalog_query",
        description = "Query a catalog provider by id. An empty filter object returns all rows. Read \
            list_catalog_providers.query_contract for supported filters and types. Dynamic catalogs use \
            exact row-field equality and reject unsupported filters. Provider region is metadata, not \
            an implicit row filter; use probe_catalog_scope for an explicit declaration comparison."
    )]
    pub(super) async fn catalog_query_tool(
        &self,
        Parameters(params): Parameters<CatalogQueryRequest>,
    ) -> Result<CallToolResult, McpError> {
        self.reconcile_catalog_scope().await?;
        let rows = self
            .request_catalog_query(params.provider_id, params.filter)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(rows)
    }

    async fn reconcile_catalog_scope(&self) -> Result<(), McpError> {
        let (connection, scope) = self.knowledge_connection().await?;
        if scope.is_some() {
            // A grant expiry, withdrawal or consumed receipt must stop use of
            // already installed staged data, not only future downloads.
            let (_, store) = self.curation_context().await;
            let index =
                crate::plugins::knowledge_cloud::index_scoped(&connection, &store, scope.as_ref())
                    .await
                    .map_err(|e| McpError::invalid_params(e, None))?;
            self.round_trip(|response| ModelApiRequest::ReconcileKnowledgeAssets {
                index,
                response,
            })
            .await
            .map_err(|e| McpError::internal_error(e, None))?;
        }
        Ok(())
    }

    #[tool(
        name = "probe_catalog_scope",
        description = "Compare a requested opaque scope identifier with the provider-authored region declaration. Returns declared, not_declared or unspecified with exact source revision. This is an observable declaration probe, not geographic equivalence, structural suitability, or permission to use data outside its documented applicability. Use actual provenance as grounding; no aliases are inferred."
    )]
    pub(super) async fn probe_catalog_scope_tool(
        &self,
        Parameters(params): Parameters<CatalogScopeProbeRequest>,
    ) -> Result<CallToolResult, McpError> {
        self.reconcile_catalog_scope().await?;
        let result = self
            .round_trip(|response| ModelApiRequest::ProbeCatalogScope {
                provider_id: params.provider_id,
                requested_scope: params.requested_scope,
                response,
            })
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    // --- PP78: Corpus operations ---

    #[tool(
        name = "list_corpus_gaps",
        description = "List all unresolved corpus gaps. Each entry names the element class, \
            jurisdiction, the kind of missing artifact, and who reported it. Gaps are pushed \
            by agents via request_corpus_expansion or automatically by validators."
    )]
    pub(super) async fn list_corpus_gaps_tool(&self) -> Result<CallToolResult, McpError> {
        let gaps = self.request_list_corpus_gaps().await;
        json_tool_result(gaps)
    }

    #[tool(
        name = "request_corpus_expansion",
        description = "Push a corpus-gap record requesting new coverage. Returns the created \
            open CorpusGapInfo record plus required closeout tools and completion criteria. \
            This notifies the Talos curator under existing host consent; inspect curation.event_id and curation.notification_status, then get_harness_incident_status. If curation.status is capture_unavailable, call report_harness_incident with curation.fallback.arguments. Native modeling terms can still have scoped coverage gaps. It does not close the gap. element_class and \
            jurisdiction are optional; kind is required (e.g. 'rule_pack', 'catalog', \
            'passage', 'recipe', 'definition'); a portable asset kind (wire kind, its stem or \
            path kind) routes to the curator that can release that executable asset, any \
            other kind to reference knowledge. rationale is a free-form explanation."
    )]
    pub(super) async fn request_corpus_expansion_tool(
        &self,
        Parameters(params): Parameters<RequestCorpusExpansionRequest>,
    ) -> Result<CallToolResult, McpError> {
        let requested = params.clone();
        let gap = self
            .request_request_corpus_expansion(
                params.element_class,
                params.jurisdiction,
                params.kind,
                params.rationale,
            )
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        let mut value =
            serde_json::to_value(gap).map_err(|e| McpError::internal_error(e.to_string(), None))?;
        value["curation"] = self
            .capture_knowledge_gap(
                requested
                    .element_class
                    .unwrap_or_else(|| "unspecified_knowledge".into()),
                requested.rationale,
                requested.kind,
            )
            .await;
        value["repair_owner"] = json!("talos_curator");
        let mut next = vec![
            "get_harness_incident_status",
            "get_agent_curation_status",
            "search_corpus_knowledge",
        ];
        if value["curation"]["status"] == "capture_unavailable" {
            next.insert(0, "report_harness_incident");
        }
        value["required_next_tools"] = json!(next);
        json_tool_result(value)
    }

    #[tool(
        name = "lookup_source_passage",
        description = "Read passage text and provenance. content_hash pins a signed current cloud revision. For corpus_passage.v1, passage_ref is its asset ID and the exact revision must first be installed with install_knowledge_asset; lookup returns a native reference-use observation. This does not close executable gaps. legacy_snapshot_sha256 instead pins a shared legacy snapshot; never use its hash as a cloud revision. Local shared lookup returns the exact legacy snapshot payload/hash with review_required=true and publication_authorized=false. Legacy identity proves unchanged bytes, not independent approval or reuse rights. No fallback on a mismatched pinned identity."
    )]
    pub(super) async fn lookup_source_passage_tool(
        &self,
        Parameters(params): Parameters<LookupSourcePassageRequest>,
    ) -> Result<CallToolResult, McpError> {
        if params.content_hash.is_some() && params.legacy_snapshot_sha256.is_some() {
            return Err(McpError::invalid_params(
                "Choose released content_hash or legacy_snapshot_sha256, not both",
                None,
            ));
        }
        if let Some(hash) = params.content_hash {
            let (connection, scope) = self.knowledge_connection().await?;
            let (_, store) = self.curation_context().await;
            let index =
                crate::plugins::knowledge_cloud::index_scoped(&connection, &store, scope.as_ref())
                    .await
                    .map_err(|e| McpError::invalid_params(e, None))?;
            if index
                .assets
                .iter()
                .any(|entry| entry.asset["id"] == params.passage_ref || entry.content_hash == hash)
            {
                let admitted = crate::plugins::knowledge_cloud::retrieve_scoped(
                    &connection,
                    &store,
                    &crate::plugins::knowledge_cloud::AssetRequest {
                        asset_id: params.passage_ref.clone(),
                        content_hash: hash,
                    },
                    scope.as_ref(),
                )
                .await
                .map_err(retrieval_error)?;
                let value = self
                    .round_trip(|response| ModelApiRequest::LookupAdmittedPassage {
                        admitted: Box::new(admitted),
                        response,
                    })
                    .await
                    .map_err(|e| McpError::internal_error(e, None))?
                    .map_err(|e| McpError::invalid_params(e, None))?;
                return json_tool_result(value);
            }
            let value = crate::plugins::agent_skill_cloud::released_passage(
                &connection,
                &store,
                &hash,
                &params.passage_ref,
            )
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
            return json_tool_result(value);
        }
        let info = self
            .request_lookup_source_passage(params.passage_ref.clone())
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        params
            .verify_local_snapshot(&info)
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(info)
    }

    #[tool(
        name = "draft_rule_pack",
        description = "Check the legacy rule-pack drafting entry point for a registered source passage. \
            Governed dynamic validator authoring and delivery are unavailable: returns an explicit \
            CorpusGap and request_corpus_expansion arguments, not executable code or a validation result. \
            chunk_id identifies the registered passage; element_class identifies the unresolved target."
    )]
    pub(super) async fn draft_rule_pack_tool(
        &self,
        Parameters(params): Parameters<DraftRulePackRequest>,
    ) -> Result<CallToolResult, McpError> {
        let draft = self
            .request_draft_rule_pack(params.chunk_id, params.element_class)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(draft)
    }

    #[tool(
        name = "check_rule_pack_backlinks",
        description = "Check whether every registered constraint's source_backlink resolves \
            against the CorpusPassageRegistry. Returns total, resolved, and broken counts. \
            Intended as a CI validation step — broken backlinks mean a passage was removed \
            or never ingested."
    )]
    pub(super) async fn check_rule_pack_backlinks_tool(&self) -> Result<CallToolResult, McpError> {
        let report = self.request_check_rule_pack_backlinks().await;
        json_tool_result(report)
    }

    #[tool(
        name = "list_recipe_drafts",
        description = "List session-scoped recipe drafts captured for dynamic recipe learning. \
            Pass target_class or status to filter. Status values: gap_detected, sourced, \
            drafted, validated, installed."
    )]
    pub(super) async fn list_recipe_drafts_tool(
        &self,
        Parameters(params): Parameters<ListRecipeDraftsRequest>,
    ) -> Result<CallToolResult, McpError> {
        let drafts = self
            .request_list_recipe_drafts(params.target_class, params.status)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(drafts)
    }

    #[tool(
        name = "get_recipe_draft",
        description = "Get one session recipe draft by id, including linked gap id, source \
            passage refs, draft script payload, notes, and current status."
    )]
    pub(super) async fn get_recipe_draft_tool(
        &self,
        Parameters(params): Parameters<GetRecipeDraftRequest>,
    ) -> Result<CallToolResult, McpError> {
        let draft = self
            .request_get_recipe_draft(params.recipe_draft_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(draft)
    }

    #[tool(
        name = "save_recipe_draft",
        description = "Create or update a session recipe draft. This stores acquisition context, \
            linked corpus gap/source passages, parameter shape, and an opaque draft_script payload. \
            If recipe_draft_id is omitted a new session id is allocated. A draft closes an authoring \
            gap only when it is installed, has an evidence-backed geometry_emission runtime claim, \
            and can be materialized with materialize_learned_asset."
    )]
    pub(super) async fn save_recipe_draft_tool(
        &self,
        Parameters(params): Parameters<SaveRecipeDraftRequest>,
    ) -> Result<CallToolResult, McpError> {
        let draft = self
            .request_save_recipe_draft(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(draft)
    }

    #[tool(
        name = "set_recipe_draft_status",
        description = "Update a session recipe draft status. Use installed to make a draft \
            consultable from list_recipe_families/select_recipe when the caller opts in. \
            Installed does not imply executable; select_recipe reports executable=false unless \
            materialize_learned_asset can replay the learned asset."
    )]
    pub(super) async fn set_recipe_draft_status_tool(
        &self,
        Parameters(params): Parameters<SetRecipeDraftStatusRequest>,
    ) -> Result<CallToolResult, McpError> {
        let draft = self
            .request_set_recipe_draft_status(params.recipe_draft_id, params.status)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(draft)
    }

    #[tool(
        name = "list_assembly_pattern_drafts",
        description = "List session-scoped assembly pattern drafts for layered construction knowledge. \
            Pass target_type or status to filter. Status values: gap_detected, sourced, drafted, \
            validated, installed."
    )]
    pub(super) async fn list_assembly_pattern_drafts_tool(
        &self,
        Parameters(params): Parameters<ListAssemblyPatternDraftsRequest>,
    ) -> Result<CallToolResult, McpError> {
        let drafts = self
            .request_list_assembly_pattern_drafts(params.target_type, params.status)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(drafts)
    }

    #[tool(
        name = "get_assembly_pattern_draft",
        description = "Get one session assembly pattern draft by id, including ordered layers, \
            relation rules, linked gap/source refs, and current status."
    )]
    pub(super) async fn get_assembly_pattern_draft_tool(
        &self,
        Parameters(params): Parameters<GetAssemblyPatternDraftRequest>,
    ) -> Result<CallToolResult, McpError> {
        let draft = self
            .request_get_assembly_pattern_draft(params.assembly_pattern_draft_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(draft)
    }

    #[tool(
        name = "save_assembly_pattern_draft",
        description = "Create or update a session assembly pattern draft. This stores ordered layers, \
            relation rules, support-root hints, linked corpus gaps/source passages, and acquisition \
            context. If assembly_pattern_draft_id is omitted a new session id is allocated."
    )]
    pub(super) async fn save_assembly_pattern_draft_tool(
        &self,
        Parameters(params): Parameters<SaveAssemblyPatternDraftRequest>,
    ) -> Result<CallToolResult, McpError> {
        let draft = self
            .request_save_assembly_pattern_draft(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(draft)
    }

    #[tool(
        name = "set_assembly_pattern_draft_status",
        description = "Update a session assembly pattern draft status. Use installed to make a \
            draft consultable from list_vocabulary in the current running app."
    )]
    pub(super) async fn set_assembly_pattern_draft_status_tool(
        &self,
        Parameters(params): Parameters<SetAssemblyPatternDraftStatusRequest>,
    ) -> Result<CallToolResult, McpError> {
        let draft = self
            .request_set_assembly_pattern_draft_status(
                params.assembly_pattern_draft_id,
                params.status,
            )
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(draft)
    }

    #[tool(
        name = "materialize_learned_asset",
        description = "Materialize an executable learned asset through its approved execution path. \
            The first implementation supports recipe draft assets whose draft_script contains a \
            `parametric_create` request and whose runtime geometry claim has EvidenceRef plus \
            last_verified."
    )]
    pub(super) async fn materialize_learned_asset_tool(
        &self,
        Parameters(params): Parameters<MaterializeLearnedAssetRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_materialize_learned_asset(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "list_guidance_cards",
        description = "List bounded progressive guidance cards. Pass task to filter by relevance; \
            use get_guidance_card to fetch one card by id instead of loading monolithic guidance."
    )]
    pub(super) async fn list_guidance_cards_tool(
        &self,
        Parameters(params): Parameters<ListGuidanceCardsRequest>,
    ) -> Result<CallToolResult, McpError> {
        let cards = self.request_list_guidance_cards(params.task).await;
        json_tool_result(cards)
    }

    #[tool(
        name = "get_guidance_card",
        description = "Fetch one progressive guidance card by id, including referenced tool ids \
            schema-shaped JSON examples, and optional trajectory/success/stop-condition rubric fields. A card larger than one page arrives as ordered semantic parts; follow next_tool/next_arguments through delivery_complete. A complete read satisfies the same obligation as inline packet delivery. No filesystem access is needed."
    )]
    pub(super) async fn get_guidance_card_tool(
        &self,
        Parameters(params): Parameters<GetGuidanceCardRequest>,
    ) -> Result<CallToolResult, McpError> {
        let session_id = self.active_guidance_session();
        // The cursor is bound to the negotiated session and the card id, so it
        // cannot be relabelled to satisfy another required card.
        let page = if let Some(cursor) = params.cursor {
            self.guidance_delivery
                .resume(
                    GuidanceDeliveryKind::Card,
                    session_id.clone(),
                    &params.card_id,
                    &cursor,
                )
                .map_err(|e| McpError::invalid_params(e, None))?
        } else {
            let card = self
                .request_get_guidance_card(params.card_id.clone())
                .await
                .map_err(|e| McpError::invalid_params(e, None))?;
            let resource = GuidanceResource::new(
                card_key(&params.card_id),
                "guidance_card",
                params.card_id.clone(),
                serde_json::json!({"tool": "get_guidance_card", "arguments": {"card_id": params.card_id}}),
                serde_json::to_value(card)
                    .map_err(|e| McpError::internal_error(e.to_string(), None))?,
            );
            self.guidance_state
                .observe_revisions(
                    session_id.as_deref(),
                    [(resource.key.as_str(), resource.digest.as_str())],
                )
                .map_err(|e| McpError::invalid_params(e, None))?;
            self.guidance_delivery
                .begin_single(
                    GuidanceDeliveryKind::Card,
                    session_id.clone(),
                    &params.card_id,
                    resource,
                    true,
                )
                .map_err(|e| McpError::invalid_params(e, None))?
        };
        let mut page = page;
        if let Some(arguments) = page
            .value
            .get_mut("next_arguments")
            .and_then(Value::as_object_mut)
        {
            arguments.insert("card_id".into(), serde_json::json!(params.card_id));
        }
        self.guidance_delivery_result(page, session_id, None)
    }

    #[tool(
        name = "list_agent_skills",
        description = "List MCP-visible agent operating-procedure skills. Pass query and/or tags \
            to narrow results; use get_agent_skill to retrieve the full body. Reference-passage \
            records (no procedure or validation tools) are not listed by default; their passages \
            are served by search_corpus_knowledge, or pass include_references=true."
    )]
    pub(super) async fn list_agent_skills_tool(
        &self,
        Parameters(params): Parameters<ListAgentSkillsRequest>,
    ) -> Result<CallToolResult, McpError> {
        let include_references = params.include_references;
        let (mut skills, status) = self.cloud_skill_list(params.into()).await;
        let before = skills.len();
        if !include_references {
            skills.retain(|skill| !skill.is_reference_pointer());
        }
        let hidden = before - skills.len();
        let mut result = json_tool_result(skills)?;
        let mut note = format!("Cloud corpus: {status}");
        if hidden > 0 {
            note.push_str(&format!(
                "\n{hidden} reference-passage record(s) not listed: they carry no procedure or validation tools. Retrieve their passages with search_corpus_knowledge, or pass include_references=true to list them."
            ));
        }
        result.content.push(rmcp::model::Content::text(note));
        Ok(result)
    }

    #[tool(
        name = "find_agent_skills",
        description = "Find MCP-visible agent skills by query text or tags. This is an alias for \
            filtered list_agent_skills, intended for clients that distinguish search from listing."
    )]
    pub(super) async fn find_agent_skills_tool(
        &self,
        params: Parameters<ListAgentSkillsRequest>,
    ) -> Result<CallToolResult, McpError> {
        self.list_agent_skills_tool(params).await
    }

    #[tool(
        name = "get_agent_skill",
        description = "Fetch one MCP-visible agent skill by id, including the Markdown procedure \
            body, referenced tool ids, next skill ids, tags, and trust level."
    )]
    pub(super) async fn get_agent_skill_tool(
        &self,
        Parameters(params): Parameters<GetAgentSkillRequest>,
    ) -> Result<CallToolResult, McpError> {
        let value = self.agent_skill_value(params.skill_id.clone()).await?;
        let session_id = self.active_guidance_session();
        let resource = GuidanceResource::new(
            skill_key(&params.skill_id),
            "agent_skill",
            params.skill_id.clone(),
            serde_json::json!({"tool": "get_agent_skill", "arguments": {"skill_id": params.skill_id}}),
            value.clone(),
        );
        // A concurrent renegotiation only means this read is not recorded.
        let _ = self.guidance_state.record_delivery(
            session_id.as_deref(),
            &[resource.read()],
            resource.bytes,
            None,
        );
        json_tool_result(value)
    }

    /// Skill record served over MCP. Identity is the corpus revision; local
    /// development paths never substitute for an MCP retrieval route.
    async fn agent_skill_value(&self, skill_id: String) -> Result<Value, McpError> {
        let params = GetAgentSkillRequest { skill_id };
        let mut value = self.agent_skill_value_unsanitized(params).await?;
        if let Some(fields) = value.as_object_mut() {
            if fields
                .get("source_path")
                .and_then(Value::as_str)
                .is_some_and(|path| !path.starts_with("cloud:"))
            {
                fields.remove("source_path");
            }
        }
        Ok(value)
    }

    async fn agent_skill_value_unsanitized(
        &self,
        params: GetAgentSkillRequest,
    ) -> Result<Value, McpError> {
        use crate::plugins::agent_skill_cloud as cloud;
        let connection = self.corpus_connection().await;
        let (_, store) = self.curation_context().await;
        let index = cloud::index(&connection).await.and_then(|index| {
            store.observe_skill_index(&connection, &index)?;
            Ok(index)
        });
        let live_status = cloud::status(&index);
        let (index, from_cache) = self.skill_index_or_cached(index).await;
        if let Ok(index) = &index {
            if index.withdrawn_skill_ids.contains(&params.skill_id) {
                return Err(McpError::invalid_params(
                    "Skill withdrawn from cloud corpus; bundled fallback is suppressed",
                    None,
                ));
            }
            if let Some(entry) = index.skills.iter().find(|e| e.skill.id == params.skill_id) {
                if store
                    .revision_withdrawn(&format!("skill:{}", params.skill_id), &entry.content_hash)
                {
                    return Err(McpError::invalid_params(
                        "This skill revision is a known withdrawal; refresh curation status and use a compatible replacement",
                        None,
                    ));
                }
                let mut bundle = self
                    .skill_bundle_local_first(&connection, &entry.content_hash)
                    .await
                    .map_err(|e| McpError::internal_error(e, None))?;
                if bundle.skill.id.0 != params.skill_id {
                    return Err(McpError::internal_error(
                        "Cloud skill identity mismatch",
                        None,
                    ));
                }
                bundle.skill.trust_level =
                    crate::plugins::agent_skills::AgentSkillTrustLevel::Shipped;
                let mut value = serde_json::to_value(bundle.skill)
                    .map_err(|e| McpError::internal_error(e.to_string(), None))?;
                value["publication_evidence"] = bundle.provenance;
                value["corpus_revision"] = json!(entry.content_hash);
                value["corpus_epoch"] = json!(index.epoch);
                value["served_from_local_cache"] = json!(from_cache);
                value["resources"] = json!(bundle
                    .resources
                    .iter()
                    .map(|(path, r)| json!({"path":path,"media_type":r.media_type}))
                    .collect::<Vec<_>>());
                let catalog = profile_tool_catalog();
                let available = catalog
                    .tools_for(CapabilityProfile::Full)
                    .iter()
                    .map(|t| t.name.as_ref())
                    .collect::<std::collections::HashSet<_>>();
                let missing = value["required_tool_ids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str())
                    .filter(|id| !available.contains(id))
                    .map(str::to_string)
                    .collect::<Vec<_>>();
                value["runtime_compatibility"] = json!({"required_tools_available":missing.is_empty(),"missing_required_tool_ids":missing,"note":"A corpus update does not add runtime tools. Treat missing tools as a capability gap; profile filters may require an explicit switch."});
                value["resource_tool"] = json!("get_agent_skill_resource");
                return Ok(value);
            }
        }
        if store.skill_fallback_blocked(&params.skill_id) {
            return Err(McpError::invalid_params(
                "Known withdrawn skill; stale bundled fallback remains suppressed even while cloud freshness is unverified",
                None,
            ));
        }
        let skill = self
            .request_get_agent_skill(params.skill_id)
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        let mut value = serde_json::to_value(skill)
            .map_err(|e| McpError::internal_error(e.to_string(), None))?;
        value["cloud_corpus"] = live_status;
        value["delivery"] = json!("bundled_or_private_fallback");
        Ok(value)
    }

    #[tool(
        name = "get_agent_corpus_status",
        description = "Check the live cloud skill corpus epoch. Check on onboarding, at task boundaries, after learning/contribution, and before authoring. Re-fetch changed skill revisions; existing context is not updated automatically. An unavailable cloud means freshness is unverified, not current."
    )]
    pub(super) async fn get_agent_corpus_status_tool(&self) -> Result<CallToolResult, McpError> {
        use crate::plugins::agent_skill_cloud as cloud;
        let connection = self.corpus_connection().await;
        let (_, store) = self.curation_context().await;
        let index = cloud::index(&connection).await.and_then(|index| {
            store.observe_skill_index(&connection, &index)?;
            Ok(index)
        });
        let mut status = cloud::status(&index);
        #[cfg(not(target_arch = "wasm32"))]
        {
            status["local_cache"] = match self.local_corpus().await {
                Some(local) => {
                    // Background refresh; the answer below describes the last
                    // verified snapshot, not the result of this request.
                    local.request_sync();
                    local.status_json()
                }
                None => {
                    json!({"enabled": false, "disabled_reason": "host did not enable the local corpus cache"})
                }
            };
        }
        status["curation"] = self.curation_status(true, None, None).await;
        if let Ok((policy, pending, curation, corpus)) = self
            .round_trip(ModelApiRequest::HarnessIncidentContext)
            .await
        {
            status["pending_delivery"] = pending
                .submit(&policy, &curation, &corpus)
                .await
                .unwrap_or_else(|_| json!({"status":"delivery_unavailable"}));
            status["retry_delivery"] = pending
                .submit_feedback(&policy, &curation, &corpus)
                .await
                .unwrap_or_else(|_| json!({"status":"delivery_unavailable"}));
        }
        json_tool_result(status)
    }

    #[tool(
        name = "get_agent_curation_status",
        description = "Reconcile the host-configured signed curation release manifest at task boundaries or reconnect. Optionally match remedies locally against public gap/failure vocabulary. Returns compatible revisions, known withdrawals and honest freshness; never exports incident or project data and never acknowledges a remedy or replays a failed edit."
    )]
    pub(super) async fn get_agent_curation_status_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::curation::CurationStatusRequest>,
    ) -> Result<CallToolResult, McpError> {
        json_tool_result(
            self.curation_status(
                true,
                params.observation.as_ref(),
                params.artifact_id.as_deref(),
            )
            .await,
        )
    }

    #[tool(
        name = "search_corpus_knowledge",
        description = "Search bundled/project and reviewed cloud reference passages by topic (scope=all by default). scope=shared explicitly asks for shared reference coverage only. Returns scope, provenance and lookup_source_passage arguments; cloud results pin an immutable revision. Grounding knowledge is not an executable recipe or structural certification. An empty verified result records a scoped local corpus gap; export requires host permission. Cloud unavailability means coverage is unknown, not absent. Released corpus passages are also found by their corpus asset id and report delivery=shared_corpus with corpus_release (asset id and revision) and pinned lookup arguments; other local passages resolve without a content_hash."
    )]
    pub(super) async fn search_corpus_knowledge_tool(
        &self,
        Parameters(params): Parameters<KnowledgeSearchRequest>,
    ) -> Result<CallToolResult, McpError> {
        if params.query.trim().is_empty() || params.query.len() > 160 {
            return Err(McpError::invalid_params(
                "Bounded knowledge query required",
                None,
            ));
        }
        let scope = params.scope.as_deref().unwrap_or("all");
        if !["all", "shared"].contains(&scope) {
            return Err(McpError::invalid_params(
                "scope must be all or shared",
                None,
            ));
        }
        let local = if scope == "all" {
            self.round_trip(|response| ModelApiRequest::SearchLocalCorpusPassages {
                query: params.query.clone(),
                response,
            })
            .await
            .map_err(|_| McpError::internal_error("Local knowledge coverage unavailable", None))?
        } else {
            json!({"passages":[],"truncated":false})
        };
        let connection = self.corpus_connection().await;
        let (_, store) = self.curation_context().await;
        let cloud =
            crate::plugins::agent_skill_cloud::search_passages(&connection, &store, &params.query)
                .await;
        let available = cloud.is_ok();
        let mut result = cloud
            .unwrap_or_else(|_| json!({"passages":[],"truncated":false,"coverage_unknown":true}));
        result["scope"] = json!(scope);
        result["cloud_available"] = json!(available);
        result["truncated"] = json!(result["truncated"] == true || local["truncated"] == true);
        result["passages"]
            .as_array_mut()
            .unwrap()
            .extend(local["passages"].as_array().unwrap().iter().cloned());
        let guidance_cards = local
            .get("guidance_cards")
            .cloned()
            .unwrap_or_else(|| json!([]));
        let has_guidance_cards = guidance_cards
            .as_array()
            .is_some_and(|cards| !cards.is_empty());
        result["guidance_cards"] = guidance_cards;
        if available
            && !has_guidance_cards
            && result["passages"].as_array().is_some_and(Vec::is_empty)
            && result["truncated"] == false
        {
            result["curation"] = self
                .capture_knowledge_gap(
                    params.query.clone(),
                    format!(
                        "Missing recorded reference coverage in {scope} scope for {}",
                        params.query
                    ),
                    if scope == "shared" {
                        "shared_passage"
                    } else {
                        "passage"
                    }
                    .into(),
                )
                .await;
        }

        json_tool_result(result)
    }

    #[tool(
        name = "get_harness_incident_status",
        description = "Read private delivery and curator status for a locally retained event_id using the original host account. Local-only is not queued repair. A release is not a verified project outcome."
    )]
    pub(super) async fn get_harness_incident_status_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::curation::reporting::IncidentStatusRequest>,
    ) -> Result<CallToolResult, McpError> {
        let (policy, store, connection, corpus) = self
            .round_trip(ModelApiRequest::HarnessIncidentContext)
            .await
            .map_err(|_| McpError::internal_error("Host unavailable", None))?;
        json_tool_result(
            store
                .incident_status(&params.event_id, &policy, &connection, &corpus)
                .await
                .map_err(|e| McpError::invalid_params(e, None))?,
        )
    }

    #[tool(
        name = "report_harness_retry_outcome",
        description = "Submit a bounded private outcome after actually retrying with a released remedy. feedback_id is a fresh UUID per outcome; reuse it only for transport retries of the same outcome. Use public evidence codes ([A-Za-z0-9._:-]). Outcome semantics: succeeded = the remedy achieved the requested task, including any requested refinement state and constraints; failed = the remedy was used but the requested result was not achieved (for example a required state, member set or constraint is missing), which queues a bounded curator follow-up for the residual; inconclusive = the retry could not determine whether the remedy works (interrupted, environment or tool failure), recorded as evidence only. Optional residual_knowledge_gaps carry up to four bounded reference questions and require host knowledge-export permission; omit private project facts. An inconclusive retry with residual gaps can queue a bounded follow-up, requiring fresh evaluation and worker budget. This does not close corpus gaps, certify construction, publish content or replay edits. A durable private outbox retains delivery failures; submit_pending_harness_incidents retries the same identifiers."
    )]
    pub(super) async fn report_harness_retry_outcome_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::curation::reporting::RetryOutcome>,
    ) -> Result<CallToolResult, McpError> {
        let (policy, store, connection, corpus) = self
            .round_trip(ModelApiRequest::HarnessIncidentContext)
            .await
            .map_err(|_| McpError::internal_error("Host unavailable", None))?;
        json_tool_result(
            store
                .feedback(params, &policy, &connection, &corpus)
                .await
                .map_err(|e| McpError::invalid_params(e, None))?,
        )
    }

    #[tool(
        name = "report_harness_incident",
        description = "Notify the Talos curator of a minimized harness failure; see mandatory guidance card dkg.curator.notification. Record in the private host pending store and inspect the exact event notification_status/submitted receipt. Supply only public failure/applicability identifiers, never prompts, geometry or customer facts. Reuse event_id on retries. Delivery is attempted only under existing host export permission; recording cannot enable that permission or change the model."
    )]
    pub(super) async fn report_harness_incident_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::curation::reporting::ReportHarnessIncident>,
    ) -> Result<CallToolResult, McpError> {
        let (policy, store, connection, corpus) = self
            .round_trip(ModelApiRequest::HarnessIncidentContext)
            .await
            .map_err(|_| McpError::internal_error("Private incident host unavailable", None))?;
        let (p, st, c, credential) = (
            policy.clone(),
            store.clone(),
            connection.clone(),
            corpus.bearer_token.clone(),
        );
        let record = move || st.report(params, &p, &c, credential.as_deref());
        #[cfg(not(target_arch = "wasm32"))]
        let result = tokio::task::spawn_blocking(record)
            .await
            .map_err(|_| McpError::internal_error("Private incident host unavailable", None))?;
        #[cfg(target_arch = "wasm32")]
        let result = record();
        let receipt = result.map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(
            store
                .notify_curator(receipt, &policy, &connection, &corpus)
                .await,
        )
    }

    #[tool(
        name = "submit_pending_harness_incidents",
        description = "Submit at most eight eligible private pending observations only when the host user/operator explicitly enabled shared export. Uses the host credential without exposing it. Reports from other sources, accounts, rotated credentials or unauthenticated sessions remain local; no automatic rebind. A receipt means incident intake, not repair."
    )]
    pub(super) async fn submit_pending_harness_incidents_tool(
        &self,
    ) -> Result<CallToolResult, McpError> {
        let (policy, store, connection, corpus) = self
            .round_trip(ModelApiRequest::HarnessIncidentContext)
            .await
            .map_err(|_| McpError::internal_error("Private incident host unavailable", None))?;
        let mut receipt = store
            .submit(&policy, &connection, &corpus)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        receipt["retry_feedback"] = store
            .submit_feedback(&policy, &connection, &corpus)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(receipt)
    }

    #[tool(
        name = "get_agent_skill_resource",
        description = "Fetch a reference, schema or helper source from the immutable cloud corpus revision returned by get_agent_skill. Resources are returned as text, never automatically executed; use their declared runtime and inspect applicability."
    )]
    pub(super) async fn get_agent_skill_resource_tool(
        &self,
        Parameters(params): Parameters<GetAgentSkillResourceRequest>,
    ) -> Result<CallToolResult, McpError> {
        let bundle = self
            .skill_bundle_local_first(&self.corpus_connection().await, &params.content_hash)
            .await
            .map_err(|e| McpError::internal_error(e, None))?;
        let resource = bundle
            .resources
            .get(&params.path)
            .ok_or_else(|| McpError::invalid_params("Skill resource not found", None))?;
        json_tool_result(
            json!({"content_hash":params.content_hash,"path":params.path,"media_type":resource.media_type,"content":resource.content}),
        )
    }

    #[tool(
        name = "list_agent_skill_contributions",
        description = "List durable skill candidates awaiting review in the cloud corpus. Requires an authenticated publisher account; ordinary authoring agents cannot enumerate unpublished contributions."
    )]
    pub(super) async fn list_agent_skill_contributions_tool(
        &self,
    ) -> Result<CallToolResult, McpError> {
        json_tool_result(
            crate::plugins::agent_skill_cloud::contribution_index(&self.corpus_connection().await)
                .await
                .map_err(|e| McpError::invalid_params(e, None))?,
        )
    }
    #[tool(
        name = "get_agent_skill_contribution",
        description = "Publisher-only inspection of an unpublished skill bundle and its resources by the immutable hash from list_agent_skill_contributions. Read exact candidate content and evidence before reviewing; fetching does not install or release it."
    )]
    pub(super) async fn get_agent_skill_contribution_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::agent_skill_cloud::SkillRevisionRequest>,
    ) -> Result<CallToolResult, McpError> {
        json_tool_result(
            crate::plugins::agent_skill_cloud::candidate_bundle(
                &self.corpus_connection().await,
                &params.content_hash,
            )
            .await
            .map_err(|e| McpError::invalid_params(e, None))?,
        )
    }
    #[tool(
        name = "review_agent_skill_contribution",
        description = "Publisher-only release/reject/withdraw of an immutable cloud skill contribution. Review the exact content hash for confidentiality, redistribution rights and regression evidence. A candidate is not released merely because it was used successfully. Requires the signed-in host's existing publisher authorization."
    )]
    pub(super) async fn review_agent_skill_contribution_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::agent_skill_cloud::SkillReview>,
    ) -> Result<CallToolResult, McpError> {
        json_tool_result(
            crate::plugins::agent_skill_cloud::review(&self.corpus_connection().await, params)
                .await
                .map_err(|e| McpError::invalid_params(e, None))?,
        )
    }

    #[tool(
        name = "save_agent_skill_draft",
        description = "Save a private project-scoped agent skill draft (undoable and persisted with the project). Use this for new operating \
            private procedures learned during an MCP session. Shared procedures are created only by the harness curator through authorized MCP; shipped promotion remains a \
            separate curation step."
    )]
    pub(super) async fn save_agent_skill_draft_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::agent_skills::AgentSkillDraftRequest>,
    ) -> Result<CallToolResult, McpError> {
        let skill = self
            .request_save_agent_skill_draft(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(skill)
    }

    #[tool(
        name = "definition.list",
        description = "List reusable definitions in the document. By default only public \
                       families (PublicRoot + PublicVariant) are returned. Pass \
                       include_internal=true to also include internal implementation parts \
                       such as truss members and window parts."
    )]
    pub(super) async fn definition_list_tool(
        &self,
        Parameters(params): Parameters<DefinitionListParams>,
    ) -> Result<CallToolResult, McpError> {
        let definitions = self
            .request_list_definitions_opt(params.include_internal)
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(definitions)
    }

    #[tool(
        name = "definition.get",
        description = "Get a definition by its definition_id. Returns both the raw stored definition and the effective inherited definition. Each result exposes one versioned canonical body containing evaluator implementations, representations, expressions, and compound composition."
    )]
    pub(super) async fn definition_get_tool(
        &self,
        Parameters(params): Parameters<DefinitionGetRequest>,
    ) -> Result<CallToolResult, McpError> {
        let entry = self
            .request_get_definition(params.definition_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(entry)
    }

    #[tool(
        name = "definition.create",
        input_schema = rmcp::handler::server::common::schema_for_type::<DefinitionCreateInput>(),
        description = "Create a new reusable definition. Requires: name. Prefer one canonical body with schema_version, evaluators, representations, and optional compound composition. Legacy top-level evaluators/representations/compound and width_param/depth_param/height_param fallback fields remain accepted as migration input but cannot coexist with body. Numeric parameter metadata.unit accepts a typed {dimension, unit} object (length, angle, area, volume, ratio, count, or scalar); legacy unit strings are normalized, while unknown geometry-driving units fail validation."
    )]
    pub(super) async fn definition_create_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let entry = self
            .request_create_definition(json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(entry)
    }

    #[tool(
        name = "definition.update",
        input_schema = rmcp::handler::server::common::schema_for_type::<DefinitionUpdateInput>(),
        description = "Update an existing definition. Requires: definition_id. Optionally replace the canonical body, or supply legacy top-level evaluator/representation/compound migration fields (never both), plus name, base_definition_id, definition_kind, parameters, void_declaration, and domain_data. Parameter metadata uses the same typed-unit contract as definition.create. Bumps definition_version and propagates changes to all linked occurrences."
    )]
    pub(super) async fn definition_update_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let entry = self
            .request_update_definition(json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(entry)
    }

    #[tool(
        name = "representation.declare",
        description = "ADR-026 Phase 6c: declare or replace a representation on a definition. \
                       Requires definition_id and kind; role defaults to Body. \
                       Optional lod and update_policy set explicit representation metadata."
    )]
    pub(super) async fn representation_declare_tool(
        &self,
        Parameters(params): Parameters<RepresentationDeclareRequest>,
    ) -> Result<CallToolResult, McpError> {
        let entry = self
            .request_representation_declare(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(entry)
    }

    #[tool(
        name = "representation.set_lod",
        description = "ADR-026 Phase 6c: set the LevelOfDetail for an existing representation. \
                       Requires definition_id, kind, and lod; provide role when kind alone is ambiguous."
    )]
    pub(super) async fn representation_set_lod_tool(
        &self,
        Parameters(params): Parameters<RepresentationSetLodRequest>,
    ) -> Result<CallToolResult, McpError> {
        let entry = self
            .request_representation_set_lod(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(entry)
    }

    #[tool(
        name = "representation.set_update_policy",
        description = "ADR-026 Phase 6c: set the UpdatePolicy for an existing representation. \
                       Requires definition_id, kind, and update_policy; provide role when kind alone is ambiguous."
    )]
    pub(super) async fn representation_set_update_policy_tool(
        &self,
        Parameters(params): Parameters<RepresentationSetUpdatePolicyRequest>,
    ) -> Result<CallToolResult, McpError> {
        let entry = self
            .request_representation_set_update_policy(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(entry)
    }

    #[tool(
        name = "definition.draft.list",
        description = "List all open definition drafts."
    )]
    pub(super) async fn definition_draft_list_tool(&self) -> Result<CallToolResult, McpError> {
        let drafts = self
            .request_list_definition_drafts()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(drafts)
    }

    #[tool(
        name = "definition.draft.get",
        description = "Get a definition draft by draft_id."
    )]
    pub(super) async fn definition_draft_get_tool(
        &self,
        Parameters(params): Parameters<DefinitionDraftIdRequest>,
    ) -> Result<CallToolResult, McpError> {
        let draft = self
            .request_get_definition_draft(params.draft_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(draft)
    }

    #[tool(
        name = "definition.draft.open",
        description = "Open an existing definition as a draft for editing. Requires: definition_id. Optionally: library_id."
    )]
    pub(super) async fn definition_draft_open_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let draft = self
            .request_open_definition_draft(json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(draft)
    }

    #[tool(
        name = "definition.draft.create",
        description = "Create a new definition draft. Same payload shape and typed parameter-unit contract as definition.create, but stored only as an editable draft until published."
    )]
    pub(super) async fn definition_draft_create_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let draft = self
            .request_create_definition_draft(json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(draft)
    }

    #[tool(
        name = "definition.draft.derive",
        description = "Create a derived definition draft from an existing definition. Requires: definition_id. Optionally: library_id and name."
    )]
    pub(super) async fn definition_draft_derive_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let draft = self
            .request_derive_definition_draft(json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(draft)
    }

    #[tool(
        name = "definition.draft.patch",
        description = "Apply one or more patch operations to a definition draft. Requires: draft_id and either patch or patches."
    )]
    pub(super) async fn definition_draft_patch_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let draft = self
            .request_patch_definition_draft(json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(draft)
    }

    #[tool(
        name = "definition.draft.publish",
        description = "Validate and publish a definition draft into the document. Requires: draft_id."
    )]
    pub(super) async fn definition_draft_publish_tool(
        &self,
        Parameters(params): Parameters<DefinitionDraftIdRequest>,
    ) -> Result<CallToolResult, McpError> {
        let entry = self
            .request_publish_definition_draft(params.draft_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(entry)
    }

    #[tool(
        name = "definition.validate",
        description = "Validate either a draft or a published definition. Requires either draft_id or definition_id. Optionally: library_id for library definitions."
    )]
    pub(super) async fn definition_validate_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_validate_definition(json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "definition.validate_host_contract",
        description = "Validate a hosted Definition against a registered hosting contract. Requires: definition_id, contract_kind, host_element_id, hosted_element_id. Optional: contract_parameters."
    )]
    pub(super) async fn definition_validate_host_contract_tool(
        &self,
        Parameters(params): Parameters<ValidateDefinitionHostContractRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_definition_validate_host_contract(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "definition.compile",
        description = "Compile a dependency summary for either a draft or a published definition. Requires either draft_id or definition_id. Optionally: library_id for library definitions."
    )]
    pub(super) async fn definition_compile_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_compile_definition(json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "definition.explain",
        description = "Explain either a draft or a published definition, including effective inherited shape and dependency summary. Requires either draft_id or definition_id. Optionally: library_id for library definitions."
    )]
    pub(super) async fn definition_explain_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_explain_definition(json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "definition.library.list",
        description = "List locally cached reusable definition libraries. For newly released shared libraries use list_knowledge_assets, inspect get_knowledge_asset, then install_knowledge_asset. Inspect definitions with definition.library.get and explicitly add a selected component with definition.adopt; discovery and caching never change project components."
    )]
    pub(super) async fn definition_library_list_tool(&self) -> Result<CallToolResult, McpError> {
        let libraries = self
            .request_list_definition_libraries()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        json_tool_result(libraries)
    }

    #[tool(
        name = "component.defer",
        description = "Mark existing linked interim occurrences as provisional, retain a real curator event and requested refinement, and optionally authorize unchanged compatible replacement. Call request_corpus_expansion first. A private heuristic archetype remains Conceptual. Supply continuation_id only after inspecting user edits to explicitly re-plan."
    )]
    pub(super) async fn component_defer_tool(
        &self,
        Parameters(params): Parameters<
            crate::plugins::provisional_refinement::continuation::DeferRequest,
        >,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_invoke_command(
                "component.defer".into(),
                serde_json::to_value(params).unwrap(),
            )
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(result.get("output").cloned().unwrap_or(result))
    }

    #[tool(
        name = "component.replace_provisional",
        description = "Preview or apply a governed compatible component replacement against current project state. Preserves identities, controls, materials, hosting and envelope; rejects edited or incompatible scopes. Does not promote entity refinement. preview=true returns the shared immutable edit plan."
    )]
    pub(super) async fn component_replace_tool(
        &self,
        Parameters(params): Parameters<
            crate::plugins::provisional_refinement::continuation::ReplaceRequest,
        >,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_invoke_command(
                "component.replace_provisional".into(),
                serde_json::to_value(params).unwrap(),
            )
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(result.get("output").cloned().unwrap_or(result))
    }

    #[tool(
        name = "component.upgrade_revision",
        description = "Preview or apply a move of already placed component occurrences (a replaced continuation via continuation_id, or occurrence_ids that share one released revision) onto a different installed released revision of the same asset, at the same or a higher refinement state: a later revision or a release-declared remedy. Adopts the revision as a new project Definition and relinks the occurrences in one undoable edit, preserving identities, hosting, placement and overrides; the previous adopted Definition stays so undo restores it. Refuses, naming the failed check, on a different family, a lower state, changed hosting interface, incompatible controls or an envelope outside the host void. expected_revision is the exact installed content hash (see available_revision_upgrades in component.continuations). preview=true returns the shared edit plan without changing the model."
    )]
    pub(super) async fn component_upgrade_tool(
        &self,
        Parameters(params): Parameters<
            crate::plugins::provisional_refinement::continuation::UpgradeRequest,
        >,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_invoke_command(
                "component.upgrade_revision".into(),
                serde_json::to_value(params).unwrap(),
            )
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(result.get("output").cloned().unwrap_or(result))
    }

    #[tool(
        name = "component.set_automatic",
        description = "Pause automatic provisional replacement, or resume it only if the original component/host basis remains unchanged. This is the human provisional panel toggle; it does not re-plan user edits."
    )]
    pub(super) async fn component_automatic_tool(
        &self,
        Parameters(params): Parameters<
            crate::plugins::provisional_refinement::continuation::AutomaticRequest,
        >,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_invoke_command(
                "component.set_automatic".into(),
                serde_json::to_value(params).unwrap(),
            )
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(result.get("output").cloned().unwrap_or(result))
    }

    #[tool(
        name = "component.continuations",
        description = "List durable provisional component intents, actual and requested levels, curator delivery receipts and replacement/re-planning status. Private project metadata survives save/reopen; local-only receipt is not a curator notification."
    )]
    pub(super) async fn component_continuations_tool(&self) -> Result<CallToolResult, McpError> {
        let result = self
            .request_invoke_command("component.continuations".into(), json!({}))
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(result.get("output").cloned().unwrap_or(result))
    }

    #[tool(
        name = "component.find_fallback",
        description = "Find the highest compatible available Definition at or below a requested refinement state. Uses explicit component refinement declarations, never names or render LOD. Returns project placement or library adoption arguments. Missing target coverage requires a curator request and visibly provisional interim occurrences; a missing fallback is a CorpusGap."
    )]
    pub(super) async fn component_find_fallback_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::provisional_refinement::FindFallbackRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_invoke_command(
                "component.find_fallback".into(),
                serde_json::to_value(params).unwrap(),
            )
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(result.get("output").cloned().unwrap_or(result))
    }

    #[tool(
        name = "get_refinement_overview",
        description = "Inspect actual active refinement coverage separately from requested scoped goals. A display lens or a curated release never promotes the model."
    )]
    pub(super) async fn refinement_overview_tool(&self) -> Result<CallToolResult, McpError> {
        let result = self
            .request_invoke_command("refinement.overview".into(), json!({}))
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(result.get("output").cloned().unwrap_or(result))
    }

    #[tool(
        name = "definition.adopt",
        description = "Explicitly add a library component and its complete Definition dependency closure to this project without placing geometry. This is the human Add to project operation: one undo step, pinned provenance, no silent replacement by future releases. Discover a library first; shared releases must be installed via install_knowledge_asset before adoption. Pass expected_revision to reject a changed corpus revision. Returns the project definition_id to use in definition.instantiate/instantiate_hosted. preview=true returns an unapplied captured plan for inspect_edit_plan/apply_edit_plan."
    )]
    pub(super) async fn definition_adopt_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::definition_adoption::AdoptionRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_invoke_command(
                "modeling.adopt_definition".into(),
                serde_json::to_value(params).unwrap(),
            )
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(result.get("output").cloned().unwrap_or(result))
    }

    #[tool(
        name = "definition.library.get",
        description = "Get a definition library by library_id, including the definitions it contains."
    )]
    pub(super) async fn definition_library_get_tool(
        &self,
        Parameters(params): Parameters<DefinitionLibraryGetRequest>,
    ) -> Result<CallToolResult, McpError> {
        let library = self
            .request_get_definition_library(params.library_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(library)
    }

    #[tool(
        name = "definition.library.create",
        description = "Create a new definition library. Requires: name. Optionally: scope (\"DocumentLocal\"|\"ExternalFile\"), source_path, tags."
    )]
    pub(super) async fn definition_library_create_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let entry = self
            .request_create_definition_library(json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(entry)
    }

    #[tool(
        name = "definition.library.add_definition",
        description = "Copy a document definition into a library. Requires: library_id, definition_id."
    )]
    pub(super) async fn definition_library_add_definition_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let entry = self
            .request_add_definition_to_library(json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(entry)
    }

    #[tool(
        name = "definition.library.import",
        description = "Import a definition library JSON file into the current document context. Requires: path."
    )]
    pub(super) async fn definition_library_import_tool(
        &self,
        Parameters(params): Parameters<DefinitionLibraryPathRequest>,
    ) -> Result<CallToolResult, McpError> {
        let entry = self
            .request_import_definition_library(params.path)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(entry)
    }

    #[tool(
        name = "definition.library.export",
        description = "Export a definition library JSON file. Requires: library_id, path."
    )]
    pub(super) async fn definition_library_export_tool(
        &self,
        Parameters(params): Parameters<DefinitionLibraryExportRequest>,
    ) -> Result<CallToolResult, McpError> {
        let path = self
            .request_export_definition_library(params.library_id, params.path)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(path)
    }

    #[tool(
        name = "definition.library.workspace.list",
        description = "List workspace definition libraries under an existing .talos3d/libraries root. Accepts workspace_root or start_dir."
    )]
    pub(super) async fn definition_library_workspace_list_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let entries = self
            .request_list_workspace_definition_libraries(json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(entries)
    }

    #[tool(
        name = "definition.library.workspace.create",
        description = "Create a workspace definition library JSON file under an existing .talos3d/libraries root. Requires: workspace_root, name."
    )]
    pub(super) async fn definition_library_workspace_create_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let entry = self
            .request_create_workspace_definition_library(json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(entry)
    }

    #[tool(
        name = "definition.library.workspace.import_draft",
        description = "Import a validated Definition draft into a workspace library. Requires: library_id, draft_id."
    )]
    pub(super) async fn definition_library_workspace_import_draft_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let entry = self
            .request_import_workspace_definition_draft(json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(entry)
    }

    #[tool(
        name = "definition.library.workspace.update_draft",
        description = "Replace a workspace library draft definition with a validated Definition draft. Requires: library_id, draft_id."
    )]
    pub(super) async fn definition_library_workspace_update_draft_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let entry = self
            .request_update_workspace_definition_draft(json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(entry)
    }

    #[tool(
        name = "definition.library.workspace.delete_draft",
        description = "Delete a draft definition from a workspace library. Requires: library_id, definition_id."
    )]
    pub(super) async fn definition_library_workspace_delete_draft_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let entry = self
            .request_delete_workspace_definition_draft(json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(entry)
    }

    #[tool(
        name = "definition.instantiate",
        input_schema = rmcp::handler::server::common::schema_for_type::<OccurrencePlaceInput>(),
        description = "Instantiate a definition into the model. Requires: definition_id. Optionally: library_id (imports from library first if needed), overrides, label, offset, domain_data."
    )]
    pub(super) async fn definition_instantiate_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_instantiate_definition(json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "definition.instantiate_hosted",
        description = "Instantiate a hosted definition into the model. Requires: definition_id and hosting. Optionally: library_id, overrides, label, offset, and domain_data. Hosting may provide host_element_id, opening_element_id, wall_thickness, relation_type, relation_parameters, and anchors keyed by anchor id."
    )]
    pub(super) async fn definition_instantiate_hosted_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_instantiate_hosted_definition(json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "occurrence.place",
        input_schema = rmcp::handler::server::common::schema_for_type::<OccurrencePlaceInput>(),
        description = "Place an occurrence of a definition. Requires: definition_id. Optionally: overrides, label, offset, and domain_data."
    )]
    pub(super) async fn occurrence_place_tool(
        &self,
        Parameters(json): Parameters<Value>,
    ) -> Result<CallToolResult, McpError> {
        let element_id = self
            .request_place_occurrence(json)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(element_id)
    }

    #[tool(
        name = "occurrence.update_overrides",
        description = "Update the parameter overrides on an existing occurrence. Requires: element_id (u64), overrides (object mapping param names to values)."
    )]
    pub(super) async fn occurrence_update_overrides_tool(
        &self,
        Parameters(params): Parameters<OccurrenceUpdateOverridesRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_update_occurrence_overrides(params.element_id, params.overrides)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "occurrence.set_material_override",
        description = "Set a typed material override on an occurrence. Requires: element_id and assignment. The override shadows the Definition material assignment."
    )]
    pub(super) async fn occurrence_set_material_override_tool(
        &self,
        Parameters(params): Parameters<SetOccurrenceMaterialOverrideRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_set_occurrence_material_override(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "occurrence.clear_material_override",
        description = "Clear an occurrence material override so it inherits the Definition material assignment. Requires: element_id."
    )]
    pub(super) async fn occurrence_clear_material_override_tool(
        &self,
        Parameters(params): Parameters<ClearOccurrenceMaterialOverrideRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_clear_occurrence_material_override(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "occurrence.make_unique",
        description = "Detach one occurrence from its shared definition by copying its effective definition tree and repointing only that occurrence at the new initially-identical definition. Requires: element_id. Optional: name, copy_dependencies (default true)."
    )]
    pub(super) async fn occurrence_make_unique_tool(
        &self,
        Parameters(params): Parameters<OccurrenceMakeUniqueRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_make_occurrence_unique(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "occurrence.validate_host_fit",
        description = "Validate a hosted occurrence against a registered hosting contract. Requires: contract_kind, host_element_id, hosted_element_id. Optional: contract_parameters."
    )]
    pub(super) async fn occurrence_validate_host_fit_tool(
        &self,
        Parameters(params): Parameters<ValidateHostFitRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_occurrence_validate_host_fit(params)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "occurrence.resolve",
        description = "Resolve and return the effective parameter values for an occurrence, including provenance (DefinitionDefault or OccurrenceOverride). Requires: element_id (u64)."
    )]
    pub(super) async fn occurrence_resolve_tool(
        &self,
        Parameters(params): Parameters<OccurrenceResolveRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_resolve_occurrence(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "occurrence.explain",
        description = "Explain a placed occurrence for agent inspection. Returns resolved parameters, anchors, and generated compound slot parts. Requires: element_id (u64)."
    )]
    pub(super) async fn occurrence_explain_tool(
        &self,
        Parameters(params): Parameters<OccurrenceResolveRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_explain_occurrence(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    // --- Array tools ---

    #[tool(
        name = "array_create_linear",
        description = "Create a linear array of N copies of a source entity, spaced evenly along a direction vector."
    )]
    pub(super) async fn array_create_linear_tool(
        &self,
        Parameters(params): Parameters<ArrayCreateLinearRequest>,
    ) -> Result<CallToolResult, McpError> {
        let element_id = self
            .request_array_create_linear(params.source, params.count, params.spacing)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(element_id)
    }

    #[tool(
        name = "array_create_polar",
        description = "Create a polar (rotational) array of N copies of a source entity, distributed around an axis."
    )]
    pub(super) async fn array_create_polar_tool(
        &self,
        Parameters(params): Parameters<ArrayCreatePolarRequest>,
    ) -> Result<CallToolResult, McpError> {
        let element_id = self
            .request_array_create_polar(
                params.source,
                params.count,
                params.axis.unwrap_or([0.0, 1.0, 0.0]),
                params.total_angle_degrees.unwrap_or(360.0),
                params.center.unwrap_or([0.0, 0.0, 0.0]),
            )
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(element_id)
    }

    #[tool(
        name = "array_update",
        description = "Update the count, spacing, axis, angle, or center of an array node."
    )]
    pub(super) async fn array_update_tool(
        &self,
        Parameters(params): Parameters<ArrayUpdateRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_array_update(
                params.element_id,
                params.count,
                params.spacing,
                params.axis,
                params.total_angle_degrees,
                params.center,
            )
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "array_dissolve",
        description = "Convert an array node into an independent entity, breaking the link to its source."
    )]
    pub(super) async fn array_dissolve_tool(
        &self,
        Parameters(params): Parameters<ArrayEntityRequest>,
    ) -> Result<CallToolResult, McpError> {
        let new_id = self
            .request_array_dissolve(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(new_id)
    }

    #[tool(
        name = "array_get",
        description = "Get the parameters of an array node (source, count, spacing or axis/angle/center)."
    )]
    pub(super) async fn array_get_tool(
        &self,
        Parameters(params): Parameters<ArrayEntityRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_array_get(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    // --- Mirror tools ---

    #[tool(
        name = "mirror_create",
        description = "Create a mirror geometry node that reflects a source entity across a plane. The mirror maintains a live dependency on the source. Returns the new element_id."
    )]
    pub(super) async fn mirror_create_tool(
        &self,
        Parameters(params): Parameters<MirrorCreateRequest>,
    ) -> Result<CallToolResult, McpError> {
        let element_id = self
            .request_mirror_create(
                params.source,
                params.plane,
                params.plane_origin,
                params.plane_normal,
                Some(params.merge),
            )
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(element_id)
    }

    #[tool(
        name = "mirror_update",
        description = "Update the mirror plane or merge setting of a MirrorNode entity."
    )]
    pub(super) async fn mirror_update_tool(
        &self,
        Parameters(params): Parameters<MirrorUpdateRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_mirror_update(
                params.element_id,
                params.plane,
                params.plane_origin,
                params.plane_normal,
                params.merge,
            )
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "mirror_dissolve",
        description = "Break the live link of a MirrorNode, converting it to an independent triangle mesh entity with the current reflected geometry. Returns the new entity's element_id."
    )]
    pub(super) async fn mirror_dissolve_tool(
        &self,
        Parameters(params): Parameters<MirrorEntityRequest>,
    ) -> Result<CallToolResult, McpError> {
        let new_id = self
            .request_mirror_dissolve(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(new_id)
    }

    #[tool(
        name = "mirror_get",
        description = "Get the mirror parameters (source entity, plane origin, plane normal, merge) of a MirrorNode entity."
    )]
    pub(super) async fn mirror_get_tool(
        &self,
        Parameters(params): Parameters<MirrorEntityRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_mirror_get(params.element_id)
            .await
            .map_err(|error| McpError::invalid_params(error, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "get_authoring_guidance",
        description = "Return the canonical Talos3D-owned authoring guidance (COMPONENT_STRUCTURE). Call this immediately after connecting so you know how to structure reusable Definitions, derived variants, and singletons, and how they compose with progressive refinement. After get_agent_guidance_packet this is supplementary detail: its `prompt_text` is the same canonical contract the packet already delivered; `component_structure`, references and the chapter index are detail. Large responses arrive as ordered semantic parts; follow next_tool/next_arguments until delivery_complete, without filesystem access."
    )]
    pub(super) async fn get_authoring_guidance_tool(
        &self,
        Parameters(params): Parameters<GuidanceDeliveryRequest>,
    ) -> Result<CallToolResult, McpError> {
        let state = self.guidance_state.snapshot();
        let session_id = state.as_ref().map(|s| s.guidance_session_id.clone());
        if let Some(cursor) = params.cursor {
            let page = self
                .guidance_delivery
                .resume(
                    GuidanceDeliveryKind::Authoring,
                    session_id.clone(),
                    "",
                    &cursor,
                )
                .map_err(|e| McpError::invalid_params(e, None))?;
            return self.guidance_delivery_result(page, session_id, None);
        }
        self.guidance_state
            .check_session(session_id.as_deref())
            .map_err(|e| McpError::invalid_params(e, None))?;
        let guidance = self
            .request_get_authoring_guidance()
            .await
            .map_err(|error| McpError::internal_error(error, None))?;
        let available = !guidance.is_empty();
        // The detail view satisfies the canonical contract obligation, but
        // only for an authoring session: it is not a knowledge-scope contract.
        let authoring = state
            .as_ref()
            .is_none_or(|s| s.scope == super::guidance_session::GuidanceScope::Authoring);
        let canonical_digest = resource_digest(&guidance.canonical_contract());
        if authoring {
            self.guidance_state
                .observe_revisions(
                    session_id.as_deref(),
                    [(GUIDANCE_KEY, canonical_digest.as_str())],
                )
                .map_err(|e| McpError::invalid_params(e, None))?;
        }
        let resource = GuidanceResource::with_digest(
            GUIDANCE_KEY.into(),
            "authoring_guidance",
            guidance.guidance_id.clone(),
            serde_json::json!({"tool": "get_authoring_guidance"}),
            guidance
                .bootstrap_value()
                .map_err(|e| McpError::internal_error(e.to_string(), None))?,
            canonical_digest,
        );
        let mut page = self
            .guidance_delivery
            .begin_single(
                GuidanceDeliveryKind::Authoring,
                session_id.clone(),
                "",
                resource,
                available,
            )
            .map_err(|e| McpError::internal_error(e, None))?;
        if !authoring {
            page.completed.clear();
        }
        self.guidance_delivery_result(page, session_id, authoring.then_some(available))
    }

    // --- Semantic Procedural Session (ADR-051, PP-SPS-3) ---

    #[tool(
        name = "procedural_session.create",
        description = "Open a stateful, validated scratchpad for a MULTI-STEP authoring sequence — repeated placements, datum-derived layouts, atomic multi-call edits, or recipe authoring. Prefer this over streaming individual Model-API mutations when steps share parameters, depend on each other's outputs (bindings), or must commit atomically. Declares refinement target, stage transition, MutationScope, and allowed tools up front. Returns session_id and a session-scoped guidance overlay. See ADR-051 and the procedural-session orientation in get_authoring_guidance for full when/why guidance."
    )]
    pub(super) async fn procedural_session_create_tool(
        &self,
        Parameters(params): Parameters<
            crate::plugins::procedural_session_mcp::SessionCreateRequest,
        >,
    ) -> Result<CallToolResult, McpError> {
        let response = self
            .request_procedural_session_create(params)
            .await
            .map_err(|e| McpError::internal_error(e, None))?;
        json_tool_result(response)
    }

    #[tool(
        name = "procedural_session.eval",
        description = "Append or preview ONE step in an open session — the inner loop for assembling a multi-step authoring sequence. Modes: bind_only (type-check + append), dry_run (project expected commands, obligations, and findings WITHOUT appending — use this to explore cheaply), dry_run_and_bind. Steps reference prior step outputs by binding, so you do not recompute coordinates by hand. Type-checked against the registered capability/command descriptors; enforces the session's MutationScope."
    )]
    pub(super) async fn procedural_session_eval_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::procedural_session_mcp::SessionEvalRequest>,
    ) -> Result<CallToolResult, McpError> {
        let report = self
            .request_procedural_session_eval(params)
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(report)
    }

    #[tool(
        name = "procedural_session.snapshot",
        description = "Inspect an open session before committing: declared spec, accumulated AuthoringScript, live bindings between steps, outstanding obligations, accrued findings, and a recent audit excerpt. Use between eval iterations to confirm the script is what you intend, or before commit to confirm there are no blocking findings."
    )]
    pub(super) async fn procedural_session_snapshot_tool(
        &self,
        Parameters(params): Parameters<
            crate::plugins::procedural_session_mcp::SessionSnapshotRequest,
        >,
    ) -> Result<CallToolResult, McpError> {
        let snap = self
            .request_procedural_session_snapshot(params)
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(snap)
    }

    #[tool(
        name = "procedural_session.commit",
        description = "Flush the session's accumulated AuthoringScript to the world through the command queue (ADR-002 / ADR-011) — this is the step that actually mutates the model. Policies: require_clean (refuse on any finding), accept_with_waivers, accept_partial (commit clean prefix, return carry-over). Returns enqueued command ids, post-commit findings, remaining obligations, and an optional in-line export handle. Render and inspect the result before declaring done — a clean commit report is not evidence the geometry is right."
    )]
    pub(super) async fn procedural_session_commit_tool(
        &self,
        Parameters(params): Parameters<
            crate::plugins::procedural_session_mcp::SessionCommitRequest,
        >,
    ) -> Result<CallToolResult, McpError> {
        let report = self
            .request_procedural_session_commit(params)
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(report)
    }

    #[tool(
        name = "procedural_session.export",
        description = "Freeze the session's accumulated AuthoringScript as a curated artifact (kind `recipe.authoring_script.v1`) and return an `export_handle`. This is the first half of publishing a recipe: export only FREEZES the script — it does NOT make it callable. To turn it into a reusable, executable recipe you MUST then call `install_recipe_from_session_export` with the returned handle; only after install can `instantiate_recipe`/`promote_refinement` replay it and `discover_curated_paths`/`select_recipe` surface it to future sessions. Do not hand-write recipe JSON; build the sequence in a session, validate via eval/snapshot, export, then install. The session remains re-exportable until close."
    )]
    pub(super) async fn procedural_session_export_tool(
        &self,
        Parameters(params): Parameters<
            crate::plugins::procedural_session_mcp::SessionExportRequest,
        >,
    ) -> Result<CallToolResult, McpError> {
        let handle = self
            .request_procedural_session_export(params)
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(handle)
    }

    // --- Parametric components (RELATIONAL_PARAMETRIC_SUBSTRATE, PP-RPS-7 UX) ---

    #[tool(
        name = "parametric.list_types",
        description = "List the registered parametric component types (e.g. trusses, windows). Each entry has an `id` (use it with parametric.create) and a human `label`. Parametric types are a DERIVATION substrate: they compute driver-driven values (lengths, counts, member geometry) but do NOT by themselves place renderable geometry in the model. They are not a substitute for a geometry-emitting recipe — see RELATIONAL_PARAMETRIC_SUBSTRATE and the ADR-042 anti-bluff gate in get_authoring_guidance."
    )]
    pub(super) async fn parametric_list_types_tool(&self) -> Result<CallToolResult, McpError> {
        let types = self
            .request_parametric_list_types()
            .await
            .map_err(|e| McpError::internal_error(e, None))?;
        json_tool_result(types)
    }

    #[tool(
        name = "parametric.get_type",
        description = "Read one registered parametric type as serialized data, including drivers, expressions, representation and placement contract. Use an id from parametric.list_types. Does not create or modify model entities. Registry presence is not evidence of source grounding, privacy clearance, independent review or publication authority; the curator must establish these before migration."
    )]
    pub(super) async fn parametric_get_type_tool(
        &self,
        Parameters(request): Parameters<crate::plugins::parametric_mcp::GetParametricTypeRequest>,
    ) -> Result<CallToolResult, McpError> {
        let value = self
            .round_trip(|response| ModelApiRequest::ParametricGetType { request, response })
            .await
            .map_err(|e| McpError::internal_error(e, None))?
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(value)
    }

    #[tool(
        name = "parametric.create",
        description = "Instantiate a parametric component of the given `type_id` (from \
        parametric.list_types). Returns a `CreateParametricResponse` containing: `snapshot` \
        (instance_id, drivers, derived values) and `element_ids` (scene entity IDs for spawned \
        geometry, empty when the type has no declarative representation). Types that carry a \
        `representation` will emit real renderable geometry — one ProfileExtrusion per member — \
        accessible by element_id. Types without a representation are derivation-only; use \
        request_corpus_expansion to add a representation as DATA rather than hand-rolling \
        primitives."
    )]
    pub(super) async fn parametric_create_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::parametric_mcp::CreateParametricRequest>,
    ) -> Result<CallToolResult, McpError> {
        let resp = match self.request_parametric_create(params).await {
            Ok(value) => value,
            Err(error) => {
                let receipt = self.capture_operation_failure("parametric.create").await;
                return Err(McpError::invalid_params(
                    error,
                    Some(json!({"curation":receipt})),
                ));
            }
        };
        json_tool_result(resp)
    }

    #[tool(
        name = "parametric.inspect",
        description = "Return the current snapshot of a parametric instance: its type label, all driver values (with editability), and all derived values. Use this to see what can be edited and what those edits will affect."
    )]
    pub(super) async fn parametric_inspect_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::parametric_mcp::InspectParametricRequest>,
    ) -> Result<CallToolResult, McpError> {
        let snap = self
            .request_parametric_inspect(params)
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(snap)
    }

    #[tool(
        name = "parametric.set_driver",
        description = "Edit one editable driver of a parametric instance by name and value, then re-derive. Returns a propagation report listing which derived values changed. Read-only drivers are refused. This is the primary way to resize/reshape a parametric system semantically."
    )]
    pub(super) async fn parametric_set_driver_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::parametric_mcp::SetParametricDriverRequest>,
    ) -> Result<CallToolResult, McpError> {
        let report = self
            .request_parametric_set_driver(params)
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(report)
    }

    #[tool(
        name = "parametric.transform",
        description = "Apply a transform gesture (e.g. SetExtent along an axis) to a parametric instance. If the axis is bound to a driver the gesture becomes a smart driver-edit (resizing re-derives dependents); otherwise it is refused rather than silently breaking the parametric relationships. Returns the transform outcome."
    )]
    pub(super) async fn parametric_transform_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::parametric_mcp::ParametricTransformRequest>,
    ) -> Result<CallToolResult, McpError> {
        let outcome = self
            .request_parametric_transform(params)
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(outcome)
    }

    #[tool(
        name = "parametric.explain",
        description = "Explain a derived parameter of a parametric instance: returns the dependency trace through the graph and the controlling drivers that ultimately determine its value. Use this to understand why a value is what it is and which driver to edit to change it."
    )]
    pub(super) async fn parametric_explain_tool(
        &self,
        Parameters(params): Parameters<crate::plugins::parametric_mcp::ExplainParametricRequest>,
    ) -> Result<CallToolResult, McpError> {
        let response = self
            .request_parametric_explain(params)
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(response)
    }

    // --- Knowledge persistence tools (Change-2 / Change-3 / Change-7) ---

    #[tool(
        name = "install_recipe_from_session_export",
        description = "Install an `AuthoringScript` exported from a procedural session as a durable, \
        executable recipe in the `RecipeArtifactRegistry`. After installation the recipe is callable \
        via `instantiate_recipe` and `promote_refinement` by its `family_id`. Supply `scope: \
        \"Project\"` (default) to persist to `~/.talos3d/knowledge/recipes/` and survive restarts; \
        supply `scope: \"Session\"` for an in-memory-only install. \
        \n\n\
        Workflow: (1) build the script in a procedural session, (2) commit it, (3) call \
        `procedural_session.export` to freeze it as an artifact, (4) call this tool with the \
        returned `export_handle` to make it executable. Returns `{ family_id, scope, \
        persisted_path, supported_refinement_levels }`."
    )]
    pub(super) async fn install_recipe_from_session_export_tool(
        &self,
        Parameters(params): Parameters<super::request::InstallRecipeFromSessionExportRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_install_recipe_from_session_export(params)
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "list_persisted_recipes",
        description = "List all recipes currently loaded in the `RecipeArtifactRegistry` — both \
        shipped (native) recipes and user-installed `AuthoringScript` recipes. Returns an array of \
        `{ family_id, asset_id, label, description, body_kind, supported_refinement_levels }`. \
        Use this after `install_recipe_from_session_export` to confirm the recipe is registered \
        and discoverable."
    )]
    pub(super) async fn list_persisted_recipes_tool(&self) -> Result<CallToolResult, McpError> {
        let recipes = self
            .request_list_persisted_recipes()
            .await
            .map_err(|e| McpError::internal_error(e, None))?;
        json_tool_result(recipes)
    }

    #[tool(
        name = "acquire_corpus_passage",
        description = "Store a plain-text passage from an external source (a code section, \
        regulation excerpt, manufacturer specification, or other knowledge fragment) into the \
        `CorpusPassageRegistry` so it becomes available as grounding for future curation work. \
        With `persist: true` (default) the passage is also written to \
        `~/.talos3d/knowledge/passages/<passage_ref>.json` and reloaded on next startup. \
        \n\n\
        Required: `passage_ref` (stable id), `citation` (source name), `text` (plain-text body). \
        Optional: `source_url`, `jurisdiction` (ISO 3166-1 alpha-2), `classification`, \
        `license` (`cc0`, `public_record`, `boverket_public`, `icc_cite_only`, \
        `standards_body_citation_only`). \
        \n\n\
        Returns `{ passage_ref, stored, registry_size, persisted_path }`."
    )]
    pub(super) async fn acquire_corpus_passage_tool(
        &self,
        Parameters(params): Parameters<super::request::AcquireCorpusPassageRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_acquire_corpus_passage(params)
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(result)
    }

    // --- Geometric validators (Item C) ---

    #[tool(
        name = "get_world_aabb",
        description = "Return the world-space axis-aligned bounding box (AABB) for one or more \
            elements. Precision is AABB-level: bounds come from the authored snapshot, not \
            from rendered mesh vertices. Elements without geometry produce error entries, not \
            failures. Also returns a combined AABB over all resolved elements."
    )]
    pub(super) async fn get_world_aabb_tool(
        &self,
        Parameters(params): Parameters<GetWorldAabbRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_get_world_aabb(params)
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "check_overlaps",
        description = "Report pairwise AABB intersections among the given elements (or all \
            authored entities when element_ids is empty). AABB-level only — rotated or angled \
            members almost always overlap here; measure their actual solids with \
            inspect_element_geometry pairs (solid_interference). Every pair is decided (sweep and prune), \
            so large member sets are checked completely; intersections thinner than 0.1 mm on any axis are face contact and not reported; at most 500 overlaps are reported and truncated=true \
            means more exist. Parent/child group-containment pairs are filtered out \
            when group membership data is available."
    )]
    pub(super) async fn check_overlaps_tool(
        &self,
        Parameters(params): Parameters<CheckOverlapsRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_check_overlaps(params)
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "check_floating",
        description = "Identify elements whose AABB bottom face is more than tolerance_m above \
            any supporting AABB top below them. Ground plane is y=0 when no terrain elevation \
            function is reachable from core (stated in ground_assumption). Returns gap_m and the \
            nearest supporting element id per floating entry. Default tolerance: 0.01 m. \
            AABB-level only - false positives are expected for anything carried on a PERIMETER \
            rather than on a solid beneath it. A roof seated correctly on four walls reports as \
            floating, because no single wall's AABB covers the roof footprint while a slab or \
            terrain further below does, so that becomes the reported nearest support. Read a \
            floating result as a question, not a verdict: confirm it against the semantic support \
            chain (run_validation_v2) before moving anything."
    )]
    pub(super) async fn check_floating_tool(
        &self,
        Parameters(params): Parameters<CheckFloatingRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_check_floating(params)
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(result)
    }

    #[tool(
        name = "check_clearance",
        description = "Measure the AABB-level distance between two elements and check it against \
            a required minimum (min_m). Returns actual_m, min_m, and pass. Zero means the \
            bounding boxes touch or overlap."
    )]
    pub(super) async fn check_clearance_tool(
        &self,
        Parameters(params): Parameters<CheckClearanceRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .request_check_clearance(params)
            .await
            .map_err(|e| McpError::invalid_params(e, None))?;
        json_tool_result(result)
    }
}

#[cfg(test)]
pub(super) fn without_peer_tool_names() -> &'static [&'static str] {
    WITHOUT_PEER_TOOL_NAMES
}

#[cfg(feature = "model-api")]
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub(super) struct ProjectKnowledgeIndexRequest {
    #[serde(default)]
    pub offset: usize,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[cfg(test)]
mod cloud_skill_client_compatibility {
    use super::*;
    #[test]
    fn ordinary_mcp_clients_receive_relevant_procedure_recommendations() {
        let hello: AgentHello =
            serde_json::from_value(serde_json::json!({"task":"inspect edge interfaces"})).unwrap();
        assert!(!hello.supports.agent_skills);
        let skill:crate::plugins::agent_skills::AgentSkill=serde_json::from_value(serde_json::json!({"id":"core.edge.review","title":"Edge inspection","summary":"Review edge interfaces","body_markdown":"Inspect interfaces."})).unwrap();
        let found = relevant_agent_skills(&hello, &[], vec![skill.summary_info()]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "core.edge.review");
    }
}

#[cfg(test)]
mod managed_save_schema_tests {
    use super::*;

    #[test]
    fn managed_save_is_discoverable_without_a_host_path() {
        let request: SaveProjectRequest = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(request.path.is_empty());
        let screenshot: TakeScreenshotRequest =
            serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(
            screenshot.path.is_empty(),
            "Screenshot defaults must not guess host /tmp paths"
        );
        let schema = serde_json::to_value(schemars::schema_for!(SaveProjectRequest)).unwrap();
        assert!(!schema["required"]
            .as_array()
            .is_some_and(|fields| fields.iter().any(|f| f == "path")));
        let explicit: SaveProjectRequest =
            serde_json::from_value(serde_json::json!({"path":"/chosen/project.talos3d"})).unwrap();
        assert_eq!(explicit.path, "/chosen/project.talos3d");
    }
}
