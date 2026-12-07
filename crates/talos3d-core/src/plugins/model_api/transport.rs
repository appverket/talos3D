use super::*;

#[cfg(feature = "model-api")]
const MODEL_API_DEFAULT_HTTP_PORT: u16 = 24842;
#[cfg(feature = "model-api")]
const MODEL_API_DEFAULT_HTTP_HOST: &str = "127.0.0.1";
#[cfg(feature = "model-api")]
const MODEL_API_INSTANCE_ENV: &str = "TALOS3D_INSTANCE_ID";
#[cfg(feature = "model-api")]
const MODEL_API_PORT_ENV: &str = "TALOS3D_MODEL_API_PORT";
#[cfg(feature = "model-api")]
const MODEL_API_REGISTRY_DIR_ENV: &str = "TALOS3D_INSTANCE_REGISTRY_DIR";
#[cfg(feature = "model-api")]
const MODEL_API_DEFAULT_REGISTRY_DIR: &str = "/tmp/talos3d-instances";
#[cfg(feature = "model-api-dev-hooks")]
const MODEL_API_MCP_CONFIG_PATHS_ENV: &str = "TALOS3D_MCP_CONFIG_PATHS";
#[cfg(feature = "model-api-dev-hooks")]
const MODEL_API_WRITE_MCP_CONFIG_ENV: &str = "TALOS3D_WRITE_MCP_CONFIG";
#[cfg(feature = "model-api-dev-hooks")]
const MODEL_API_MCP_HEADERS_HELPER_ENV: &str = "TALOS3D_MCP_HEADERS_HELPER";
#[cfg(feature = "model-api-dev-hooks")]
const MODEL_API_MCP_SERVER_NAME: &str = "talos3d";
#[cfg(feature = "model-api-dev-hooks")]
const MODEL_API_TOKEN_ENV: &str = "TALOS3D_MODEL_API_TOKEN";

#[cfg(feature = "model-api")]
#[derive(Resource, Debug)]
pub(super) struct ModelApiDiscoveryCleanup {
    registry_path: PathBuf,
    #[cfg(feature = "model-api-dev-hooks")]
    mcp_config_paths: Vec<PathBuf>,
    #[cfg(feature = "model-api-dev-hooks")]
    http_url: String,
}

#[cfg(feature = "model-api")]
impl ModelApiDiscoveryCleanup {
    pub(super) fn new(runtime_info: &ModelApiRuntimeInfo) -> Self {
        Self {
            registry_path: PathBuf::from(&runtime_info.registry_path),
            #[cfg(feature = "model-api-dev-hooks")]
            mcp_config_paths: if should_write_mcp_config() {
                mcp_config_paths()
            } else {
                Vec::new()
            },
            #[cfg(feature = "model-api-dev-hooks")]
            http_url: runtime_info.http_url.clone(),
        }
    }
}

#[cfg(feature = "model-api")]
impl Drop for ModelApiDiscoveryCleanup {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_file(&self.registry_path) {
            if error.kind() != std::io::ErrorKind::NotFound {
                eprintln!(
                    "failed to remove MCP instance registry {}: {error}",
                    self.registry_path.display()
                );
            }
        }
        #[cfg(feature = "model-api-dev-hooks")]
        for path in &self.mcp_config_paths {
            if let Err(error) = remove_matching_mcp_client_config(path, &self.http_url) {
                eprintln!(
                    "failed to clean MCP client config {}: {error}",
                    path.display()
                );
            }
        }
    }
}

/// Unauthenticated stdio MCP transport for developer launches (the client that
/// spawned the process owns it). Never compiled into commercial builds.
#[cfg(feature = "model-api-dev-hooks")]
fn spawn_stdio_transport(sender: ModelApiRequestSender) {
    let spawn_result = thread::Builder::new()
        .name("talos3d-model-api".to_string())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    eprintln!("failed to build model API runtime: {error}");
                    return;
                }
            };

            runtime.block_on(async move {
                let server = ModelApiServer::new(sender);
                let transport = transport::stdio();
                match server.serve(transport).await {
                    Ok(service) => {
                        if let Err(error) = service.waiting().await {
                            eprintln!("model API server failed while waiting: {error}");
                        }
                    }
                    Err(error) => {
                        let message = error.to_string();
                        if !message.contains("connection closed") {
                            eprintln!("failed to start model API server: {message}");
                        }
                    }
                }
            });
        });

    if let Err(error) = spawn_result {
        eprintln!("failed to spawn model API server thread: {error}");
    }
}

#[cfg(feature = "model-api")]
pub(super) fn spawn_model_api_server(
    sender: ModelApiRequestSender,
    runtime_info: ModelApiRuntimeInfo,
    authentication: ModelApiAuthentication,
    candidate_authentication: ModelApiAuthentication,
    http_listener: StdTcpListener,
) {
    // The stdio transport inherits the launching process's trust and has no
    // credential, so it exists only in developer builds.
    #[cfg(feature = "model-api-dev-hooks")]
    spawn_stdio_transport(sender.clone());
    let http_sender = sender;

    // HTTP transport for streamable MCP clients
    let spawn_result = thread::Builder::new()
        .name("talos3d-model-api-http".to_string())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    eprintln!("failed to build model API HTTP runtime: {error}");
                    return;
                }
            };

            runtime.block_on(async move {
                let ct = tokio_util::sync::CancellationToken::new();
                let router = model_api_http_router(
                    http_sender.clone(),
                    runtime_info.http_port,
                    authentication,
                    default_profile_from_env(),
                    ct.clone(),
                )
                .merge(candidate_runtime_http_router(
                    http_sender,
                    runtime_info.http_port,
                    candidate_authentication,
                    ct.clone(),
                ));
                let addr = format!("{}:{}", runtime_info.http_host, runtime_info.http_port);
                let tcp_listener = match tokio::net::TcpListener::from_std(http_listener) {
                    Ok(listener) => listener,
                    Err(error) => {
                        eprintln!("failed to adopt model API HTTP listener on {addr}: {error}");
                        return;
                    }
                };
                eprintln!(
                    "talos3d instance {} MCP {} registry {}",
                    runtime_info.instance_id, runtime_info.http_url, runtime_info.registry_path
                );
                if let Err(error) = axum::serve(tcp_listener, router)
                    .with_graceful_shutdown(async move { ct.cancelled_owned().await })
                    .await
                {
                    eprintln!("model API HTTP server failed: {error}");
                }
            });
        });

    if let Err(error) = spawn_result {
        eprintln!("failed to spawn model API HTTP thread: {error}");
    }
}

/// Separate capability credential. There is deliberately no pairing route or
/// mutable profile on this endpoint, and the ordinary document token cannot
/// authenticate here (nor can this token authenticate on the ordinary routes).
#[cfg(feature = "model-api")]
pub(super) fn candidate_runtime_http_router(
    sender: ModelApiRequestSender,
    port: u16,
    authentication: ModelApiAuthentication,
    cancellation: tokio_util::sync::CancellationToken,
) -> axum::Router {
    let mut manager = LocalSessionManager::default();
    manager.session_config.keep_alive = Some(std::time::Duration::from_secs(30 * 60));
    let service = StreamableHttpService::new(
        move || {
            let mut server = ModelApiServer::with_authenticated_http_profile_state(
                sender.clone(),
                SessionProfileState::new(CapabilityProfile::Full),
            );
            server.candidate_only = true;
            Ok(server)
        },
        std::sync::Arc::new(manager),
        StreamableHttpServerConfig::default()
            .with_stateful_mode(true)
            .with_cancellation_token(cancellation),
    );
    axum::Router::new()
        .route_service("/mcp/candidate-runtime", service)
        .layer(axum::middleware::from_fn_with_state(
            LocalAccessGuard::for_port(port, authentication),
            enforce_local_access,
        ))
}

/// Loopback access guard for the model-api HTTP transport.
///
/// The server binds to `127.0.0.1`, but loopback binding alone does not stop a
/// malicious web page: a site the user visits can have the browser POST
/// JSON-RPC to `http://127.0.0.1:<port>/mcp` (a DNS-rebinding / cross-origin
/// drive-by), driving the full MCP tool surface — including file-path save/load
/// — with no authentication. This guard enforces the MCP Streamable-HTTP
/// requirement to validate `Origin` and reject non-loopback hosts.
///
/// A random per-process bearer credential is enforced after these browser and
/// host checks. The two layers are complementary: authentication does not make
/// an attacker-controlled `Origin` or rebinding `Host` acceptable.
/// The same authenticated router is used in production and HTTP contract tests.
/// A service is created once per MCP initialize, never once per endpoint.
#[cfg(feature = "model-api")]
pub(super) fn model_api_http_router(
    sender: ModelApiRequestSender,
    port: u16,
    authentication: ModelApiAuthentication,
    default_profile: CapabilityProfile,
    cancellation: tokio_util::sync::CancellationToken,
) -> axum::Router {
    let config = StreamableHttpServerConfig::default()
        .with_stateful_mode(true)
        .with_cancellation_token(cancellation);
    let profile_service = |profile: CapabilityProfile| {
        let sender = sender.clone();
        let mut manager = LocalSessionManager::default();
        // Bound abandoned clients; DELETE closes promptly. Reinitialize after
        // expiry (404) to obtain a new session at the endpoint's initial profile.
        manager.session_config.keep_alive = Some(std::time::Duration::from_secs(30 * 60));
        StreamableHttpService::new(
            move || {
                Ok(ModelApiServer::with_authenticated_http_profile_state(
                    sender.clone(),
                    SessionProfileState::new(profile),
                ))
            },
            std::sync::Arc::new(manager),
            config.clone(),
        )
    };
    let guard = LocalAccessGuard::for_port(port, authentication.clone());
    let mut router = axum::Router::new().route_service("/mcp", profile_service(default_profile));
    for profile in CapabilityProfile::ALL {
        router = router.route_service(
            format!("/mcp/{}", profile.name()).as_str(),
            profile_service(profile),
        );
    }
    router
        .merge(
            axum::Router::new()
                .route("/mcp/pair", axum::routing::post(redeem_local_pairing))
                .with_state(authentication),
        )
        .layer(axum::middleware::from_fn_with_state(
            guard,
            enforce_local_access,
        ))
}

#[cfg(feature = "model-api")]
#[derive(Clone)]
struct LocalAccessGuard {
    allowed_hosts: std::sync::Arc<Vec<String>>,
    allowed_origins: std::sync::Arc<Vec<String>>,
    authentication: ModelApiAuthentication,
}

#[cfg(feature = "model-api")]
impl LocalAccessGuard {
    fn for_port(port: u16, authentication: ModelApiAuthentication) -> Self {
        Self {
            allowed_hosts: std::sync::Arc::new(vec![
                format!("127.0.0.1:{port}"),
                format!("localhost:{port}"),
                format!("[::1]:{port}"),
            ]),
            allowed_origins: std::sync::Arc::new(vec![
                format!("http://127.0.0.1:{port}"),
                format!("http://localhost:{port}"),
                format!("http://[::1]:{port}"),
            ]),
            authentication,
        }
    }
}

#[cfg(feature = "model-api")]
fn bearer_authentication_allowed(
    headers: &axum::http::HeaderMap,
    authentication: &ModelApiAuthentication,
) -> bool {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|provided| authentication.authorization_header_matches(provided))
}

#[cfg(feature = "model-api")]
#[derive(Debug, serde::Deserialize)]
struct LocalPairingRequest {
    pairing_code: String,
    #[serde(default)]
    agent_name: Option<String>,
}

#[cfg(feature = "model-api")]
#[derive(Debug, serde::Serialize)]
struct LocalPairingResponse {
    access_token: String,
    token_type: &'static str,
    expires_when: &'static str,
    authentication_assurance: &'static str,
}

#[cfg(feature = "model-api")]
async fn redeem_local_pairing(
    axum::extract::State(authentication): axum::extract::State<ModelApiAuthentication>,
    axum::Json(request): axum::Json<LocalPairingRequest>,
) -> Result<axum::Json<LocalPairingResponse>, axum::http::StatusCode> {
    let _agent_name = request.agent_name;
    let access_token = authentication
        .redeem_pairing_code(&request.pairing_code)
        .ok_or(axum::http::StatusCode::UNAUTHORIZED)?
        .to_string();
    Ok(axum::Json(LocalPairingResponse {
        access_token,
        token_type: "Bearer",
        expires_when: "talos3d_instance_process_exits",
        authentication_assurance: "local_user_mediated_one_time_pairing",
    }))
}

/// Pure access decision, factored out so it can be unit-tested without an HTTP
/// harness. Returns `true` only when the request looks like a local,
/// same-origin (or non-browser) client.
#[cfg(feature = "model-api")]
fn local_access_allowed(
    headers: &axum::http::HeaderMap,
    allowed_hosts: &[String],
    allowed_origins: &[String],
) -> bool {
    // DNS-rebinding defense: the Host header must name a loopback authority we
    // actually bound. A site that resolves its own name to 127.0.0.1 still
    // sends its own name in Host, so this rejects it. Absent Host is rejected;
    // legitimate loopback clients always send it.
    let host_ok = headers
        .get(axum::http::header::HOST)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|host| allowed_hosts.iter().any(|allowed| allowed == host));
    if !host_ok {
        return false;
    }

    // Cross-origin defense: browsers attach Origin on cross-origin fetch/XHR;
    // non-browser MCP clients omit it. If present, it must be a loopback origin
    // we serve.
    match headers.get(axum::http::header::ORIGIN) {
        Some(origin) => origin
            .to_str()
            .ok()
            .is_some_and(|origin| allowed_origins.iter().any(|allowed| allowed == origin)),
        None => true,
    }
}

#[cfg(feature = "model-api")]
async fn enforce_local_access(
    axum::extract::State(guard): axum::extract::State<LocalAccessGuard>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Result<axum::response::Response, axum::http::StatusCode> {
    if !local_access_allowed(
        request.headers(),
        &guard.allowed_hosts,
        &guard.allowed_origins,
    ) {
        return Err(axum::http::StatusCode::FORBIDDEN);
    }
    if request.uri().path() != "/mcp/pair"
        && !bearer_authentication_allowed(request.headers(), &guard.authentication)
    {
        return Err(axum::http::StatusCode::UNAUTHORIZED);
    }
    Ok(next.run(request).await)
}

#[cfg(feature = "model-api")]
pub(super) fn resolve_model_api_runtime(
) -> Result<(ModelApiRuntimeInfo, ModelApiAuthentication, StdTcpListener), String> {
    let app_name = current_app_name();
    let pid = std::process::id();
    let started_at_unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("system clock error: {error}"))?
        .as_millis();
    let instance_id = env::var(MODEL_API_INSTANCE_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| format!("{app_name}-{pid}-{started_at_unix_ms}"));
    let requested_port = env::var(MODEL_API_PORT_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(|value| {
            value.parse::<u16>().map_err(|error| {
                format!(
                    "invalid {} value {:?}: {}",
                    MODEL_API_PORT_ENV, value, error
                )
            })
        })
        .transpose()?;
    let registry_dir = env::var(MODEL_API_REGISTRY_DIR_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(MODEL_API_DEFAULT_REGISTRY_DIR));

    let listener = bind_model_api_listener(requested_port)?;
    listener
        .set_nonblocking(true)
        .map_err(|error| format!("failed to configure model API HTTP listener: {error}"))?;
    let http_port = listener
        .local_addr()
        .map_err(|error| format!("failed to read model API HTTP listener address: {error}"))?
        .port();
    let http_url = format!("http://{MODEL_API_DEFAULT_HTTP_HOST}:{http_port}/mcp");
    let registry_path = write_instance_registry_manifest(
        &registry_dir,
        &instance_id,
        &app_name,
        pid,
        http_port,
        started_at_unix_ms,
        requested_port,
    )?;
    let runtime_info = ModelApiRuntimeInfo {
        instance_id,
        app_name,
        pid,
        http_host: MODEL_API_DEFAULT_HTTP_HOST.to_string(),
        http_port,
        http_url,
        registry_path: registry_path.display().to_string(),
        started_at_unix_ms,
        requested_port,
    };
    let authentication = model_api_authentication()?;
    #[cfg(feature = "model-api-dev-hooks")]
    write_local_mcp_client_configs(&runtime_info);

    Ok((runtime_info, authentication, listener))
}

/// Commercial builds always use a fresh random pairing code that only the
/// in-app onboarding prompt shows; no environment variable can preset it.
#[cfg(all(feature = "model-api", not(feature = "model-api-dev-hooks")))]
fn model_api_authentication() -> Result<ModelApiAuthentication, String> {
    Ok(ModelApiAuthentication::generate())
}

/// Developer launchers may preset the pairing code (`TALOS3D_MODEL_API_TOKEN`)
/// so they can pair a disposable instance without the visible prompt.
#[cfg(feature = "model-api-dev-hooks")]
fn model_api_authentication() -> Result<ModelApiAuthentication, String> {
    Ok(env::var(MODEL_API_TOKEN_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(ModelApiAuthentication::from_configured_token)
        .transpose()?
        .unwrap_or_else(ModelApiAuthentication::generate))
}

#[cfg(feature = "model-api")]
fn bind_model_api_listener(requested_port: Option<u16>) -> Result<StdTcpListener, String> {
    let preferred_port = requested_port.unwrap_or(MODEL_API_DEFAULT_HTTP_PORT);
    let preferred_addr = format!("{MODEL_API_DEFAULT_HTTP_HOST}:{preferred_port}");
    match StdTcpListener::bind(&preferred_addr) {
        Ok(listener) => Ok(listener),
        Err(error) if requested_port.is_none() && preferred_port == MODEL_API_DEFAULT_HTTP_PORT => {
            let fallback_addr = format!("{MODEL_API_DEFAULT_HTTP_HOST}:0");
            let listener = StdTcpListener::bind(&fallback_addr).map_err(|fallback_error| {
                format!(
                    "failed to bind model API HTTP on {preferred_addr} ({error}) and fallback {fallback_addr} ({fallback_error})"
                )
            })?;
            eprintln!(
                "model API default port {} was busy; using auto-assigned port {}",
                MODEL_API_DEFAULT_HTTP_PORT,
                listener
                    .local_addr()
                    .map_err(|addr_error| format!(
                        "failed to read fallback listener address: {addr_error}"
                    ))?
                    .port()
            );
            Ok(listener)
        }
        Err(error) => Err(format!(
            "failed to bind model API HTTP on {preferred_addr}: {error}"
        )),
    }
}

#[cfg(feature = "model-api")]
fn current_app_name() -> String {
    env::current_exe()
        .ok()
        .and_then(|path| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
        })
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "talos3d".to_string())
}

#[cfg(feature = "model-api")]
fn write_instance_registry_manifest(
    registry_dir: &Path,
    instance_id: &str,
    app_name: &str,
    pid: u32,
    http_port: u16,
    started_at_unix_ms: u128,
    requested_port: Option<u16>,
) -> Result<PathBuf, String> {
    fs::create_dir_all(registry_dir).map_err(|error| {
        format!(
            "failed to create instance registry directory {}: {error}",
            registry_dir.display()
        )
    })?;
    let registry_path = registry_dir.join(format!("{instance_id}.json"));
    let manifest = serde_json::json!({
        "instance_id": instance_id,
        "app_name": app_name,
        "pid": pid,
        "http_host": MODEL_API_DEFAULT_HTTP_HOST,
        "http_port": http_port,
        "http_url": format!("http://{MODEL_API_DEFAULT_HTTP_HOST}:{http_port}/mcp"),
        "registry_path": registry_path.display().to_string(),
        "started_at_unix_ms": started_at_unix_ms,
        "requested_port": requested_port,
        "authentication": {
            "type": "local_one_time_pairing_then_bearer",
            "required": true,
            "pairing_endpoint": format!("http://{MODEL_API_DEFAULT_HTTP_HOST}:{http_port}/mcp/pair"),
            "pairing_grant_delivery": "authenticated_in_app_onboarding_prompt",
            "access_token_delivery": "one_time_pairing_response",
            "remote_requirement": "oauth_2_1_authorization_code_pkce_with_mcp_discovery"
        }
    });
    let bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|error| format!("failed to serialize instance manifest: {error}"))?;
    fs::write(&registry_path, bytes).map_err(|error| {
        format!(
            "failed to write instance manifest {}: {error}",
            registry_path.display()
        )
    })?;
    Ok(registry_path)
}

#[cfg(feature = "model-api-dev-hooks")]
fn write_local_mcp_client_configs(runtime_info: &ModelApiRuntimeInfo) {
    if !should_write_mcp_config() {
        return;
    }

    for path in mcp_config_paths() {
        if let Err(error) = write_mcp_client_config(&path, &runtime_info.http_url) {
            eprintln!(
                "failed to write MCP client config {}: {error}",
                path.display()
            );
        }
    }
}

#[cfg(feature = "model-api-dev-hooks")]
fn should_write_mcp_config() -> bool {
    !env::var(MODEL_API_WRITE_MCP_CONFIG_ENV)
        .ok()
        .is_some_and(|value| matches!(value.to_ascii_lowercase().as_str(), "0" | "false" | "no"))
}

#[cfg(feature = "model-api-dev-hooks")]
fn mcp_config_paths() -> Vec<PathBuf> {
    if let Ok(value) = env::var(MODEL_API_MCP_CONFIG_PATHS_ENV) {
        let paths: Vec<PathBuf> = env::split_paths(&value).collect();
        if !paths.is_empty() {
            return paths;
        }
    }

    let current_dir = match env::current_dir() {
        Ok(path) => path,
        Err(_) => return Vec::new(),
    };
    default_mcp_config_paths_from(&current_dir)
}

#[cfg(feature = "model-api-dev-hooks")]
fn default_mcp_config_paths_from(current_dir: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for dir in current_dir.ancestors() {
        if is_talos3d_core_root(dir) || is_talos3d_workspace_root(dir) {
            let path = dir.join(".mcp.json");
            if seen.insert(path.clone()) {
                paths.push(path);
            }
        }
    }
    paths
}

#[cfg(feature = "model-api-dev-hooks")]
fn is_talos3d_core_root(dir: &Path) -> bool {
    dir.join("docs/MCP_MODEL_API.md").is_file()
        && dir.join("app/Cargo.toml").is_file()
        && dir.join("crates/talos3d-core").is_dir()
}

#[cfg(feature = "model-api-dev-hooks")]
fn is_talos3d_workspace_root(dir: &Path) -> bool {
    dir.join("AGENTS.md").is_file()
        && dir.join("talos3d-core/docs/MCP_MODEL_API.md").is_file()
        && dir.join("talos3d-core/app/Cargo.toml").is_file()
}

#[cfg(feature = "model-api-dev-hooks")]
fn write_mcp_client_config(path: &Path, http_url: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let existing = match fs::read_to_string(path) {
        Ok(contents) => Some(contents),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.to_string()),
    };
    let headers_helper = env::var(MODEL_API_MCP_HEADERS_HELPER_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty());
    let config =
        merged_mcp_client_config(existing.as_deref(), http_url, headers_helper.as_deref())?;
    let bytes = serde_json::to_vec_pretty(&config)
        .map_err(|error| format!("failed to serialize MCP client config: {error}"))?;
    fs::write(path, [bytes.as_slice(), b"\n"].concat()).map_err(|error| error.to_string())
}

#[cfg(feature = "model-api-dev-hooks")]
fn remove_matching_mcp_client_config(path: &Path, http_url: &str) -> Result<(), String> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    let mut root = serde_json::from_str::<serde_json::Value>(&contents)
        .map_err(|error| format!("existing config is not valid JSON: {error}"))?;
    let Some(servers) = root
        .get_mut("mcpServers")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return Ok(());
    };
    let remove = servers
        .get(MODEL_API_MCP_SERVER_NAME)
        .and_then(serde_json::Value::as_object)
        .and_then(|server| server.get("url").or_else(|| server.get("http_url")))
        .and_then(serde_json::Value::as_str)
        == Some(http_url);
    if !remove {
        return Ok(());
    }
    servers.remove(MODEL_API_MCP_SERVER_NAME);
    let bytes = serde_json::to_vec_pretty(&root)
        .map_err(|error| format!("failed to serialize MCP client config: {error}"))?;
    fs::write(path, [bytes.as_slice(), b"\n"].concat()).map_err(|error| error.to_string())
}

#[cfg(feature = "model-api-dev-hooks")]
fn merged_mcp_client_config(
    existing: Option<&str>,
    http_url: &str,
    headers_helper: Option<&str>,
) -> Result<serde_json::Value, String> {
    let mut root = match existing {
        Some(contents) if !contents.trim().is_empty() => {
            serde_json::from_str::<serde_json::Value>(contents)
                .map_err(|error| format!("existing config is not valid JSON: {error}"))?
        }
        _ => serde_json::json!({}),
    };
    if !root.is_object() {
        root = serde_json::json!({});
    }
    let object = root.as_object_mut().expect("root was normalized to object");
    let servers = object
        .entry("mcpServers")
        .or_insert_with(|| serde_json::json!({}));
    if !servers.is_object() {
        *servers = serde_json::json!({});
    }
    // Refresh discovery facts in place so client-owned fields on the entry,
    // such as auth headers, survive a relaunch.
    let server = servers
        .as_object_mut()
        .expect("mcpServers was normalized to object")
        .entry(MODEL_API_MCP_SERVER_NAME)
        .or_insert_with(|| serde_json::json!({}));
    if !server.is_object() {
        *server = serde_json::json!({});
    }
    let server = server
        .as_object_mut()
        .expect("talos3d server was normalized to object");
    server.insert("type".into(), "http".into());
    server.insert("url".into(), http_url.into());
    if let Some(helper) = headers_helper {
        server.insert("headersHelper".into(), helper.into());
    }
    Ok(root)
}

#[cfg(feature = "model-api")]
pub(super) fn annotate_window_title_with_model_api_instance(
    runtime_info: Res<ModelApiRuntimeInfo>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) {
    let Ok(mut window) = windows.single_mut() else {
        return;
    };
    if window.title.contains(&runtime_info.instance_id) {
        return;
    }
    window.title = format!(
        "{} [{} @ {}]",
        window.title, runtime_info.instance_id, runtime_info.http_port
    );
}

#[cfg(all(test, feature = "model-api"))]
mod tests {
    use super::*;
    use axum::http::{header, HeaderMap, HeaderValue};

    fn guard() -> LocalAccessGuard {
        LocalAccessGuard::for_port(
            24842,
            ModelApiAuthentication::from_test_credentials(
                "test-pairing-code-that-is-long-enough",
                "test-session-token",
                true,
            ),
        )
    }

    fn allowed(headers: &HeaderMap) -> bool {
        let g = guard();
        local_access_allowed(headers, &g.allowed_hosts, &g.allowed_origins)
    }

    fn authenticated(headers: &HeaderMap) -> bool {
        let g = guard();
        bearer_authentication_allowed(headers, &g.authentication)
    }

    #[test]
    fn exact_instance_bearer_is_authenticated() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer test-session-token"),
        );
        assert!(authenticated(&headers));
    }

    #[test]
    fn missing_bearer_is_not_authenticated() {
        assert!(!authenticated(&HeaderMap::new()));
    }

    #[test]
    fn wrong_bearer_is_not_authenticated() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer another-session-token"),
        );
        assert!(!authenticated(&headers));
    }

    #[test]
    fn generated_credentials_are_unique_and_redacted() {
        let first = ModelApiAuthentication::generate();
        let second = ModelApiAuthentication::generate();
        assert_ne!(
            first.pairing_code_for_onboarding(),
            second.pairing_code_for_onboarding()
        );
        assert!(first.pairing_code_for_onboarding().starts_with("talos3d_"));
        assert!(!format!("{first:?}").contains(first.pairing_code_for_onboarding()));
    }

    #[test]
    fn pairing_code_is_single_use_and_separate_from_access_token() {
        let authentication = ModelApiAuthentication::from_test_credentials(
            "test-pairing-code-that-is-long-enough",
            "separate-access-token",
            false,
        );
        assert!(!authentication.authorization_header_matches("Bearer separate-access-token"));
        assert_eq!(
            authentication.redeem_pairing_code("test-pairing-code-that-is-long-enough"),
            Some("separate-access-token")
        );
        assert!(authentication.authorization_header_matches("Bearer separate-access-token"));
        assert_eq!(
            authentication.redeem_pairing_code("test-pairing-code-that-is-long-enough"),
            None,
            "the user-mediated handoff must not be replayable"
        );
        assert_eq!(
            authentication.redeem_pairing_code("wrong-pairing-code"),
            None
        );
    }

    #[cfg(feature = "model-api-dev-hooks")]
    #[test]
    fn configured_credential_requires_strong_header_safe_value() {
        assert!(ModelApiAuthentication::from_configured_token("too-short".to_string()).is_err());
        assert!(ModelApiAuthentication::from_configured_token(
            "long-enough-token-that-contains whitespace".to_string()
        )
        .is_err());
        assert!(ModelApiAuthentication::from_configured_token(
            "repeatable-test-token-0123456789abcdef".to_string()
        )
        .is_ok());
    }

    #[test]
    fn loopback_client_without_origin_is_allowed() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:24842"));
        assert!(allowed(&headers));
    }

    #[test]
    fn localhost_host_alias_is_allowed() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("localhost:24842"));
        assert!(allowed(&headers));
    }

    #[test]
    fn same_origin_loopback_request_is_allowed() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:24842"));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:24842"),
        );
        assert!(allowed(&headers));
    }

    #[test]
    fn missing_host_is_rejected() {
        let headers = HeaderMap::new();
        assert!(!allowed(&headers));
    }

    #[test]
    fn dns_rebinding_host_is_rejected() {
        // Attacker site whose name resolves to 127.0.0.1 still carries its own
        // authority in the Host header.
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("evil.example:24842"));
        assert!(!allowed(&headers));
    }

    #[test]
    fn cross_origin_browser_request_is_rejected() {
        // Host is spoofable-but-correct via proxies; the Origin attached by a
        // browser on a cross-origin fetch is what blocks the drive-by.
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:24842"));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://evil.example"),
        );
        assert!(!allowed(&headers));
    }

    #[test]
    fn wrong_loopback_port_is_rejected() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:9999"));
        assert!(!allowed(&headers));
    }

    #[cfg(feature = "model-api-dev-hooks")]
    #[test]
    fn mcp_client_config_merge_preserves_existing_servers() {
        let existing = r#"{
  "mcpServers": {
    "other": { "command": "other-mcp" }
  }
}"#;

        let config = merged_mcp_client_config(Some(existing), "http://127.0.0.1:24842/mcp", None)
            .expect("config should merge");

        assert_eq!(
            config["mcpServers"]["talos3d"]["url"],
            "http://127.0.0.1:24842/mcp"
        );
        assert_eq!(config["mcpServers"]["other"]["command"], "other-mcp");
    }

    #[cfg(feature = "model-api-dev-hooks")]
    #[test]
    fn mcp_client_config_merge_refreshes_url_and_keeps_client_fields() {
        let existing = r#"{
  "mcpServers": {
    "talos3d": {
      "url": "http://127.0.0.1:24917/mcp",
      "headers": { "X-Client": "kept" }
    }
  }
}"#;

        let config = merged_mcp_client_config(Some(existing), "http://127.0.0.1:24842/mcp", None)
            .expect("config should merge");
        let server = &config["mcpServers"]["talos3d"];
        assert_eq!(server["type"], "http");
        assert_eq!(server["url"], "http://127.0.0.1:24842/mcp");
        assert_eq!(server["headers"]["X-Client"], "kept");
        assert!(server.get("headersHelper").is_none());

        let config = merged_mcp_client_config(
            Some(existing),
            "http://127.0.0.1:24842/mcp",
            Some("/opt/talos3d/mcp-auth headers"),
        )
        .expect("config should merge");
        assert_eq!(
            config["mcpServers"]["talos3d"]["headersHelper"],
            "/opt/talos3d/mcp-auth headers"
        );
    }

    #[cfg(feature = "model-api-dev-hooks")]
    #[test]
    fn default_mcp_config_paths_include_core_and_outer_workspace_roots() {
        let temp = tempfile::tempdir().expect("tempdir should be created");
        let workspace = temp.path();
        let core = workspace.join("talos3d-core");
        fs::create_dir_all(core.join("docs")).expect("docs dir should be created");
        fs::create_dir_all(core.join("app")).expect("app dir should be created");
        fs::create_dir_all(core.join("crates/talos3d-core")).expect("crate dir should be created");
        fs::write(workspace.join("AGENTS.md"), "").expect("workspace marker should be written");
        fs::write(core.join("docs/MCP_MODEL_API.md"), "")
            .expect("MCP doc marker should be written");
        fs::write(core.join("app/Cargo.toml"), "").expect("app marker should be written");

        let paths = default_mcp_config_paths_from(&core.join("app"));

        assert_eq!(
            paths,
            vec![core.join(".mcp.json"), workspace.join(".mcp.json")]
        );
    }

    #[cfg(feature = "model-api-dev-hooks")]
    #[test]
    fn cleanup_removes_only_matching_runtime_discovery_records() {
        let temp = tempfile::tempdir().expect("tempdir should be created");
        let registry_path = temp.path().join("instance.json");
        let matching_config = temp.path().join("matching.mcp.json");
        let newer_config = temp.path().join("newer.mcp.json");
        fs::write(&registry_path, "{}").expect("registry should be written");
        fs::write(
            &matching_config,
            r#"{"mcpServers":{"talos3d":{"url":"http://127.0.0.1:24842/mcp"},"other":{"command":"ok"}}}"#,
        )
        .expect("matching config should be written");
        fs::write(
            &newer_config,
            r#"{"mcpServers":{"talos3d":{"url":"http://127.0.0.1:24999/mcp"}}}"#,
        )
        .expect("newer config should be written");

        {
            let cleanup = ModelApiDiscoveryCleanup {
                registry_path: registry_path.clone(),
                mcp_config_paths: vec![matching_config.clone(), newer_config.clone()],
                http_url: "http://127.0.0.1:24842/mcp".into(),
            };
            drop(cleanup);
        }

        assert!(!registry_path.exists());
        let matching: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(matching_config).unwrap()).unwrap();
        assert!(matching["mcpServers"].get("talos3d").is_none());
        assert_eq!(matching["mcpServers"]["other"]["command"], "ok");
        let newer: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(newer_config).unwrap()).unwrap();
        assert_eq!(
            newer["mcpServers"]["talos3d"]["url"],
            "http://127.0.0.1:24999/mcp"
        );
    }

    /// Developer-only environment wiring must be compiled out of commercial
    /// builds, not merely unset. Set every hook and prove it has no effect.
    #[cfg(not(feature = "model-api-dev-hooks"))]
    #[test]
    fn commercial_runtime_ignores_every_developer_environment_hook() {
        static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = ENV.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let temp = tempfile::tempdir().expect("tempdir should be created");
        let config = temp.path().join("client.mcp.json");
        let preset = "preset-pairing-code-0123456789abcdef0123";
        let vars = [
            ("TALOS3D_MODEL_API_TOKEN", preset.to_string()),
            ("TALOS3D_MCP_CONFIG_PATHS", config.display().to_string()),
            ("TALOS3D_MCP_HEADERS_HELPER", "/bin/false".to_string()),
            ("TALOS3D_MODEL_API_PORT", "0".to_string()),
            (
                "TALOS3D_INSTANCE_REGISTRY_DIR",
                temp.path().display().to_string(),
            ),
        ];
        for (key, value) in &vars {
            env::set_var(key, value);
        }
        let resolved = resolve_model_api_runtime();
        for (key, _) in &vars {
            env::remove_var(key);
        }
        let (runtime, authentication, listener) = resolved.expect("runtime should resolve");

        assert!(
            authentication.redeem_pairing_code(preset).is_none(),
            "an environment variable must not preset the pairing code"
        );
        assert!(!config.exists(), "no MCP client config may be written");
        assert!(
            listener
                .local_addr()
                .expect("bound address")
                .ip()
                .is_loopback(),
            "the listener must be loopback-only"
        );
        assert_eq!(runtime.http_host, "127.0.0.1");
        assert!(authentication
            .pairing_code_for_onboarding()
            .starts_with("talos3d_"));
        assert!(!authentication.is_paired());
    }
}
