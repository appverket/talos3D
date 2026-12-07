use super::*;

/// Host-owned connection to the fixed, isolated candidate MCP surface. Never
/// serialize this into discovery files, logs, project files or agent prompts.
#[cfg(feature = "model-api")]
#[derive(Resource, Clone)]
pub struct CandidateRuntimeConnection {
    pub url: String,
    pub bearer_token: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Resource, Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelApiRuntimeInfo {
    pub instance_id: String,
    pub app_name: String,
    pub pid: u32,
    pub http_host: String,
    pub http_port: u16,
    pub http_url: String,
    pub registry_path: String,
    pub started_at_unix_ms: u128,
    pub requested_port: Option<u16>,
}

/// Local-desktop pairing state for the HTTP MCP transport.
///
/// The user-visible handoff contains only a single-use pairing code. Redeeming
/// that code yields the separate bearer accepted by the MCP endpoint. Neither
/// value is serialized, logged, or written to discovery manifests.
#[cfg(feature = "model-api")]
#[derive(Resource, Clone)]
pub struct ModelApiAuthentication {
    pairing_code: Arc<str>,
    access_token: Arc<str>,
    paired: Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(feature = "model-api")]
impl ModelApiAuthentication {
    pub(super) fn generate() -> Self {
        // Two independent UUIDv4 values provide 244 random bits after UUID
        // version/variant bits. The prefix makes accidental credential-type
        // confusion visible without weakening the random portion.
        let random_secret = || {
            format!(
                "talos3d_{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            )
        };
        Self {
            pairing_code: Arc::from(random_secret()),
            access_token: Arc::from(random_secret()),
            paired: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    #[cfg(feature = "model-api-dev-hooks")]
    pub(super) fn from_configured_token(pairing_code: String) -> Result<Self, String> {
        if pairing_code.len() < 32 {
            return Err("TALOS3D_MODEL_API_TOKEN must contain at least 32 characters".to_string());
        }
        if pairing_code.chars().any(char::is_whitespace) {
            return Err("TALOS3D_MODEL_API_TOKEN must not contain whitespace".to_string());
        }
        let generated = Self::generate();
        Ok(Self {
            pairing_code: Arc::from(pairing_code),
            ..generated
        })
    }

    pub(crate) fn is_paired(&self) -> bool {
        self.paired.load(std::sync::atomic::Ordering::Acquire)
    }

    pub(crate) fn pairing_code_for_onboarding(&self) -> &str {
        &self.pairing_code
    }

    pub(super) fn redeem_pairing_code(&self, provided: &str) -> Option<&str> {
        if !super::constant_time_bytes_equal(provided.as_bytes(), self.pairing_code.as_bytes()) {
            return None;
        }
        self.paired
            .compare_exchange(
                false,
                true,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
            )
            .ok()
            .map(|_| self.access_token.as_ref())
    }

    pub(super) fn authorization_header_matches(&self, provided: &str) -> bool {
        self.paired.load(std::sync::atomic::Ordering::Acquire)
            && super::constant_time_bytes_equal(
                provided.as_bytes(),
                format!("Bearer {}", self.access_token).as_bytes(),
            )
    }

    #[cfg(test)]
    pub(super) fn from_test_credentials(
        pairing_code: &str,
        access_token: &str,
        paired: bool,
    ) -> Self {
        Self {
            pairing_code: Arc::from(pairing_code),
            access_token: Arc::from(access_token),
            paired: Arc::new(std::sync::atomic::AtomicBool::new(paired)),
        }
    }
}

#[cfg(feature = "model-api")]
impl std::fmt::Debug for ModelApiAuthentication {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ModelApiAuthentication")
            .field("pairing_code", &"<redacted>")
            .field("access_token", &"<redacted>")
            .field(
                "paired",
                &self.paired.load(std::sync::atomic::Ordering::Relaxed),
            )
            .finish()
    }
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EntityEntry {
    pub element_id: u64,
    pub entity_type: String,
    pub label: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelSummary {
    pub entity_counts: HashMap<String, usize>,
    pub assembly_counts: HashMap<String, usize>,
    pub relation_counts: HashMap<String, usize>,
    pub bounding_box: Option<BoundingBox>,
    /// Domain-specific metrics contributed by capabilities.
    pub metrics: HashMap<String, serde_json::Value>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BoundingBox {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EntityPropertyDetails {
    pub name: String,
    pub label: String,
    pub kind: String,
    pub value: serde_json::Value,
    pub editable: bool,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EntityDetails {
    pub element_id: u64,
    pub entity_type: String,
    pub label: String,
    pub snapshot: serde_json::Value,
    pub geometry_semantics: Option<GeometrySemantics>,
    pub semantic: Option<EntitySemanticDetails>,
    pub semantic_shadow: Option<crate::plugins::semantic_shadow::SemanticShadow>,
    #[serde(default)]
    pub design_concept: Option<crate::semantics::ConceptAssignment>,
    #[serde(default)]
    pub published_anchors: Vec<crate::semantics::PublishedAnchor>,
    #[serde(default)]
    pub anchor_bindings: Vec<crate::semantics::SemanticBinding>,
    /// Versioned external concept references (ADR-068 §4).
    #[serde(default)]
    pub semantic_references: crate::semantics::SemanticReferenceSet,
    pub properties: Vec<EntityPropertyDetails>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EntitiesDetailsResponse {
    pub details: Vec<EntityDetails>,
    pub missing: Vec<u64>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SubobjectEditResult {
    pub reference: SelectableSubobjectRef,
    pub operation: String,
    pub applied: bool,
    pub edit_plan_kind: String,
    pub unsupported_reason: Option<String>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EntitySemanticDetails {
    pub element_class: Option<String>,
    pub semantic_roles: Vec<String>,
    pub refinement_state: Option<String>,
    pub parameters: serde_json::Value,
    pub unresolved_decisions: Vec<crate::plugins::refinement::UnresolvedDecisionRecord>,
    pub source_refs: Vec<crate::plugins::refinement::SemanticSourceRef>,
    pub authoring_rationale: Option<String>,
    /// Exact installed corpus revision (asset id, kind, content hash) that
    /// generated this entity; absent for compiled-in or hand-authored content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub knowledge_revision: Option<crate::plugins::refinement::KnowledgeRevisionRef>,
    /// Semantic assemblies this entity is a member of, with its role in each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assembly_memberships: Vec<AssemblyMembershipDetails>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AssemblyMembershipDetails {
    pub assembly_id: u64,
    pub assembly_type: String,
    pub role: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolbarSectionDetails {
    pub label: String,
    pub command_ids: Vec<String>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolbarDetails {
    pub id: String,
    pub label: String,
    pub dock: String,
    pub order: u32,
    pub visible: bool,
    pub sections: Vec<ToolbarSectionDetails>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct InstanceInfo {
    #[serde(default)]
    pub installed_app_remedies: std::collections::BTreeMap<String, String>,
    /// Reviewed shared release identities; private project assets are separate.
    #[serde(default)]
    pub shared_corpus_releases: Vec<crate::curation::corpus_release::CorpusReleaseInfo>,
    pub instance_id: String,
    pub app_name: String,
    pub pid: u32,
    pub http_host: String,
    pub http_port: u16,
    pub http_url: String,
    pub registry_path: String,
    pub started_at_unix_ms: u128,
    pub requested_port: Option<u16>,
    /// Absolute path of the document already open in this instance, if any.
    /// Agents should treat a matching clean document as satisfying an "open"
    /// instruction instead of redundantly rebuilding the same scene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_document_path: Option<String>,
    /// Whether the open document contains unsaved changes.
    #[serde(default)]
    pub document_dirty: bool,
    /// App-owned local storage discovery; does not create a directory or file.
    #[serde(default)]
    pub local_project_storage: serde_json::Value,
    /// Length unit of the world/scene coordinate system. Geometry primitives
    /// (`create_box` center/size, occurrence offsets, frame/bbox values) are in
    /// this unit (metres). Architectural recipe/parametric drivers named `*_mm`
    /// are millimetres and converted internally. Stated here so agents never
    /// have to calibrate by trial.
    pub world_length_unit: String,
    /// One-line units rule for authoring (geometry in metres; `*_mm` drivers in mm).
    pub units_note: String,
    /// Authoring guidance id served by this running app, if one is installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authoring_guidance_id: Option<String>,
    /// Authoring guidance version served by this running app, if one is installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authoring_guidance_version: Option<u32>,
    /// Drift/audit note for MCP-only agents. The running value is authoritative;
    /// if local docs/source claim a newer version, rebuild/restart the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_drift_note: Option<String>,
}

#[cfg(feature = "model-api")]
impl From<&ModelApiRuntimeInfo> for InstanceInfo {
    fn from(value: &ModelApiRuntimeInfo) -> Self {
        Self {
            shared_corpus_releases: Vec::new(),
            installed_app_remedies: Default::default(),
            instance_id: value.instance_id.clone(),
            app_name: value.app_name.clone(),
            pid: value.pid,
            http_host: value.http_host.clone(),
            http_port: value.http_port,
            http_url: value.http_url.clone(),
            registry_path: value.registry_path.clone(),
            started_at_unix_ms: value.started_at_unix_ms,
            requested_port: value.requested_port,
            current_document_path: None,
            document_dirty: false,
            local_project_storage: serde_json::Value::Null,
            world_length_unit: "m".to_string(),
            units_note: "World/scene geometry is in METRES (create_box, occurrence offsets, frame bboxes). Recipe/parametric drivers named *_mm are MILLIMETRES, converted internally.".to_string(),
            authoring_guidance_id: None,
            authoring_guidance_version: None,
            harness_drift_note: None,
        }
    }
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EditingContextInfo {
    pub is_root: bool,
    pub stack: Vec<EditingContextEntry>,
    pub breadcrumb: String,
    /// Active local authoring frame (ADR-058): the product of the entered groups'
    /// frames. When `frame_is_identity` is false, coordinates you pass to create
    /// tools are interpreted in this rectified local frame and composed to world
    /// by `frame_origin` (metres) + `frame_rotate_euler_deg` (degrees, XYZ).
    #[serde(default)]
    pub frame_is_identity: bool,
    #[serde(default)]
    pub frame_origin: [f32; 3],
    #[serde(default)]
    pub frame_rotate_euler_deg: [f32; 3],
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EditingContextEntry {
    pub element_id: u64,
    pub name: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GroupMemberEntry {
    pub element_id: u64,
    pub entity_type: String,
    pub label: String,
    pub is_group: bool,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LayerInfo {
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub color: Option<[f32; 4]>,
    pub active: bool,
}

// --- Clip Plane types ---

/// Information about an authored clipping plane.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClipPlaneInfo {
    pub element_id: u64,
    pub name: String,
    /// Point on the plane in world space.
    pub origin: [f32; 3],
    /// Normal pointing toward the visible side.
    pub normal: [f32; 3],
    /// Whether this plane is currently cutting the view.
    pub active: bool,
}

// --- Named View types ---

/// A serialisable description of a saved camera position.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NamedViewInfo {
    pub name: String,
    pub description: Option<String>,
    pub focus: [f32; 3],
    pub radius: f32,
    pub orthographic_scale: f32,
    pub yaw: f32,
    pub pitch: f32,
    /// `"perspective"` or `"orthographic"`.
    pub projection: String,
    pub focal_length_mm: f32,
}

/// Partial camera parameters for saving or updating a named view.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CameraParams {
    pub focus: Option<[f32; 3]>,
    pub radius: Option<f32>,
    pub orthographic_scale: Option<f32>,
    pub yaw: Option<f32>,
    pub pitch: Option<f32>,
    /// `"perspective"` or `"orthographic"`.
    pub projection: Option<String>,
    pub focal_length_mm: Option<f32>,
}

/// Live camera state for the active orbit camera.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CameraStateInfo {
    pub focus: [f32; 3],
    pub radius: f32,
    pub orthographic_scale: f32,
    pub yaw: f32,
    pub pitch: f32,
    /// `"perspective"` or `"orthographic"`.
    pub projection: String,
    pub focal_length_mm: f32,
    /// Actual live camera transform after presentation constraints such as an
    /// active Draft plane have been applied. Orbit yaw/pitch remain available
    /// as navigation-controller state but cannot represent arbitrary roll.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_position: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_forward: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_up: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_right: Option<[f32; 3]>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SplitResult {
    pub box_a_element_id: u64,
    pub box_b_element_id: u64,
    pub group_element_id: u64,
}

// --- Material types ---

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MaterialInfo {
    /// False for inventory responses: null texture data then means omitted, not absent.
    #[serde(default = "default_true")]
    pub texture_payloads_included: bool,
    /// Present authored texture slots, even when binary payloads are omitted.
    #[serde(default)]
    pub texture_slots: Vec<String>,
    pub id: String,
    pub asset_id: String,
    pub name: String,
    pub spec_ref: Option<String>,
    pub base_color: [f32; 4],
    pub perceptual_roughness: f32,
    pub metallic: f32,
    pub reflectance: f32,
    pub specular_tint: [f32; 3],
    pub emissive: [f32; 3],
    pub emissive_exposure_weight: f32,
    pub diffuse_transmission: f32,
    pub specular_transmission: f32,
    pub thickness: f32,
    pub ior: f32,
    pub attenuation_distance: f32,
    pub attenuation_color: [f32; 3],
    pub clearcoat: f32,
    pub clearcoat_perceptual_roughness: f32,
    pub anisotropy_strength: f32,
    pub anisotropy_rotation_deg: f32,
    pub alpha_mode: String,
    pub double_sided: bool,
    pub unlit: bool,
    pub fog_enabled: bool,
    pub depth_bias: f32,
    pub uv_scale: [f32; 2],
    pub uv_offset: [f32; 2],
    pub uv_rotation_deg: f32,
    pub uv_flip: [bool; 2],
    pub texture_projection: String,
    pub texture_blend_sharpness: f32,
    pub texture_mapping_renderer_supported: bool,
    pub texture_mapping_renderer_note: Option<String>,
    /// Base64-encoded image data (no data-URI prefix) or `null`.
    pub base_color_texture: Option<String>,
    pub base_color_texture_mime: Option<String>,
    /// Base64-encoded image data (no data-URI prefix) or `null`.
    pub normal_map_texture: Option<String>,
    pub normal_map_texture_mime: Option<String>,
    /// Base64-encoded image data (no data-URI prefix) or `null`.
    pub metallic_roughness_texture: Option<String>,
    pub metallic_roughness_texture_mime: Option<String>,
    /// Base64-encoded image data (no data-URI prefix) or `null`.
    pub emissive_texture: Option<String>,
    pub emissive_texture_mime: Option<String>,
    /// Base64-encoded image data (no data-URI prefix) or `null`.
    pub occlusion_texture: Option<String>,
    pub occlusion_texture_mime: Option<String>,
    /// The shared-corpus release this entry is served from; null when it is
    /// compiled into the app or authored in the project.
    #[serde(default)]
    #[cfg(feature = "model-api")]
    pub corpus_release: Option<crate::plugins::knowledge_cloud::CorpusRelease>,
}

impl MaterialInfo {
    #[cfg(feature = "model-api")]
    pub(super) fn from_def(def: &MaterialDef, texture_registry: &TextureRegistry) -> Self {
        Self::project(def, texture_registry, true)
    }

    #[cfg(feature = "model-api")]
    pub(super) fn summary(def: &MaterialDef, texture_registry: &TextureRegistry) -> Self {
        Self::project(def, texture_registry, false)
    }

    #[cfg(feature = "model-api")]
    fn project(
        def: &MaterialDef,
        texture_registry: &TextureRegistry,
        include_payloads: bool,
    ) -> Self {
        fn tex_data(t: &Option<TextureRef>, texture_registry: &TextureRegistry) -> Option<String> {
            match t {
                Some(TextureRef::TextureAsset { id }) => {
                    texture_registry.get(id).map(|asset| match &asset.payload {
                        crate::plugins::materials::TexturePayload::Embedded { data, .. } => {
                            data.clone()
                        }
                        crate::plugins::materials::TexturePayload::AssetPath(path) => path.clone(),
                    })
                }
                Some(TextureRef::Embedded { data, .. }) => Some(data.clone()),
                Some(TextureRef::AssetPath { path: p }) => Some(p.clone()),
                None => None,
            }
        }
        fn tex_mime(t: &Option<TextureRef>, texture_registry: &TextureRegistry) -> Option<String> {
            match t {
                Some(TextureRef::TextureAsset { id }) => {
                    texture_registry
                        .get(id)
                        .and_then(|asset| match &asset.payload {
                            crate::plugins::materials::TexturePayload::Embedded {
                                mime, ..
                            } => Some(mime.clone()),
                            crate::plugins::materials::TexturePayload::AssetPath(_) => None,
                        })
                }
                Some(TextureRef::Embedded { mime, .. }) => Some(mime.clone()),
                Some(TextureRef::AssetPath { .. }) => None,
                None => None,
            }
        }

        // Do not clone large embedded strings merely to discard them afterward.
        let payload = |texture: &Option<TextureRef>| {
            include_payloads
                .then(|| tex_data(texture, texture_registry))
                .flatten()
        };
        let texture_slots = [
            ("base_color", &def.base_color_texture),
            ("normal_map", &def.normal_map_texture),
            ("metallic_roughness", &def.metallic_roughness_texture),
            ("emissive", &def.emissive_texture),
            ("occlusion", &def.occlusion_texture),
        ]
        .into_iter()
        .filter_map(|(name, value)| value.as_ref().map(|_| name.to_owned()))
        .collect();
        Self {
            corpus_release: None,
            texture_payloads_included: include_payloads,
            texture_slots,
            id: def.id.clone(),
            asset_id: def.asset_id().to_string(),
            name: def.name.clone(),
            spec_ref: def.spec_ref.as_ref().map(|id| id.as_str().to_string()),
            base_color: def.base_color,
            perceptual_roughness: def.perceptual_roughness,
            metallic: def.metallic,
            reflectance: def.reflectance,
            specular_tint: def.specular_tint,
            emissive: def.emissive,
            emissive_exposure_weight: def.emissive_exposure_weight,
            diffuse_transmission: def.diffuse_transmission,
            specular_transmission: def.specular_transmission,
            thickness: def.thickness,
            ior: def.ior,
            attenuation_distance: def.attenuation_distance,
            attenuation_color: def.attenuation_color,
            clearcoat: def.clearcoat,
            clearcoat_perceptual_roughness: def.clearcoat_perceptual_roughness,
            anisotropy_strength: def.anisotropy_strength,
            anisotropy_rotation_deg: def.anisotropy_rotation.to_degrees(),
            alpha_mode: format!("{:?}", def.alpha_mode),
            double_sided: def.double_sided,
            unlit: def.unlit,
            fog_enabled: def.fog_enabled,
            depth_bias: def.depth_bias,
            uv_scale: def.uv_scale,
            uv_offset: def.uv_offset,
            uv_rotation_deg: def.uv_rotation.to_degrees(),
            uv_flip: def.uv_flip,
            texture_projection: texture_projection_name(def.texture_projection).to_string(),
            texture_blend_sharpness: def.texture_blend_sharpness,
            texture_mapping_renderer_supported: def.texture_mapping().renderer_supported(),
            texture_mapping_renderer_note: def
                .texture_mapping()
                .renderer_support_note()
                .map(str::to_string),
            base_color_texture: payload(&def.base_color_texture),
            base_color_texture_mime: tex_mime(&def.base_color_texture, texture_registry),
            normal_map_texture: payload(&def.normal_map_texture),
            normal_map_texture_mime: tex_mime(&def.normal_map_texture, texture_registry),
            metallic_roughness_texture: payload(&def.metallic_roughness_texture),
            metallic_roughness_texture_mime: tex_mime(
                &def.metallic_roughness_texture,
                texture_registry,
            ),
            emissive_texture: payload(&def.emissive_texture),
            emissive_texture_mime: tex_mime(&def.emissive_texture, texture_registry),
            occlusion_texture: payload(&def.occlusion_texture),
            occlusion_texture_mime: tex_mime(&def.occlusion_texture, texture_registry),
        }
    }
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TextureMappingDto {
    #[serde(default = "default_texture_projection")]
    pub projection: String,
    #[serde(default = "default_uv_scale")]
    pub uv_scale: [f32; 2],
    #[serde(default)]
    pub uv_offset: [f32; 2],
    #[serde(default)]
    pub uv_rotation_deg: f32,
    #[serde(default)]
    pub flip_u: bool,
    #[serde(default)]
    pub flip_v: bool,
    #[serde(default = "default_texture_blend_sharpness")]
    pub blend_sharpness: f32,
}

impl TextureMappingDto {
    #[cfg(feature = "model-api")]
    pub(super) fn from_mapping(mapping: crate::plugins::materials::TextureMapping) -> Self {
        Self {
            projection: texture_projection_name(mapping.projection).to_string(),
            uv_scale: [mapping.scale.x, mapping.scale.y],
            uv_offset: [mapping.offset.x, mapping.offset.y],
            uv_rotation_deg: mapping.rotation.to_degrees(),
            flip_u: mapping.flip_u,
            flip_v: mapping.flip_v,
            blend_sharpness: mapping.blend_sharpness,
        }
    }

    #[cfg(feature = "model-api")]
    pub(super) fn to_mapping(&self) -> Result<crate::plugins::materials::TextureMapping, String> {
        let projection = parse_texture_projection(&self.projection)?;
        Ok(crate::plugins::materials::TextureMapping {
            projection,
            scale: Vec3::new(self.uv_scale[0], self.uv_scale[1], 1.0),
            offset: Vec3::new(self.uv_offset[0], self.uv_offset[1], 0.0),
            rotation: self.uv_rotation_deg.to_radians(),
            blend_sharpness: self.blend_sharpness,
            flip_u: self.flip_u,
            flip_v: self.flip_v,
        })
    }
}

#[cfg(feature = "model-api")]
pub(super) fn texture_projection_name(
    projection: crate::plugins::materials::TextureProjection,
) -> &'static str {
    match projection {
        crate::plugins::materials::TextureProjection::Uv => "uv",
        crate::plugins::materials::TextureProjection::Planar => "planar",
        crate::plugins::materials::TextureProjection::Box => "box",
        crate::plugins::materials::TextureProjection::Triplanar => "triplanar",
    }
}

#[cfg(feature = "model-api")]
pub(super) fn parse_texture_projection(
    projection: &str,
) -> Result<crate::plugins::materials::TextureProjection, String> {
    match projection.trim().to_lowercase().as_str() {
        "" | "uv" => Ok(crate::plugins::materials::TextureProjection::Uv),
        "planar" => Ok(crate::plugins::materials::TextureProjection::Planar),
        "box" => Ok(crate::plugins::materials::TextureProjection::Box),
        "triplanar" => Ok(crate::plugins::materials::TextureProjection::Triplanar),
        other => Err(format!(
            "unsupported texture projection '{other}'; expected uv, planar, box, or triplanar"
        )),
    }
}

fn default_texture_projection() -> String {
    "uv".to_string()
}

fn default_texture_blend_sharpness() -> f32 {
    4.0
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CreateMaterialRequest {
    pub name: String,
    #[serde(default)]
    pub spec_ref: Option<String>,
    #[serde(default = "default_base_color")]
    pub base_color: [f32; 4],
    #[serde(default = "default_roughness")]
    pub perceptual_roughness: f32,
    #[serde(default)]
    pub metallic: f32,
    #[serde(default = "default_reflectance")]
    pub reflectance: f32,
    #[serde(default = "default_specular_tint")]
    pub specular_tint: [f32; 3],
    #[serde(default)]
    pub emissive: [f32; 3],
    #[serde(default = "default_emissive_exposure_weight")]
    pub emissive_exposure_weight: f32,
    #[serde(default)]
    pub diffuse_transmission: f32,
    #[serde(default)]
    pub specular_transmission: f32,
    #[serde(default)]
    pub thickness: f32,
    #[serde(default = "default_ior")]
    pub ior: f32,
    #[serde(default = "default_attenuation_distance")]
    pub attenuation_distance: f32,
    #[serde(default = "default_attenuation_color")]
    pub attenuation_color: [f32; 3],
    #[serde(default)]
    pub clearcoat: f32,
    #[serde(default = "default_clearcoat_roughness")]
    pub clearcoat_perceptual_roughness: f32,
    #[serde(default)]
    pub anisotropy_strength: f32,
    #[serde(default)]
    pub anisotropy_rotation_deg: f32,
    #[serde(default = "default_alpha_mode")]
    pub alpha_mode: String,
    #[serde(default = "default_alpha_cutoff")]
    pub alpha_cutoff: f32,
    #[serde(default)]
    pub double_sided: bool,
    #[serde(default)]
    pub unlit: bool,
    #[serde(default = "default_true")]
    pub fog_enabled: bool,
    #[serde(default)]
    pub depth_bias: f32,
    #[serde(default = "default_uv_scale")]
    pub uv_scale: [f32; 2],
    #[serde(default)]
    pub uv_offset: [f32; 2],
    #[serde(default)]
    pub uv_rotation_deg: f32,
    #[serde(default)]
    pub uv_flip: [bool; 2],
    #[serde(default = "default_texture_projection")]
    pub texture_projection: String,
    #[serde(default = "default_texture_blend_sharpness")]
    pub texture_blend_sharpness: f32,
    /// Base64-encoded image data.  Defaults to `"image/png"` if
    /// `base_color_texture_mime` is not provided.
    pub base_color_texture: Option<String>,
    #[serde(default)]
    pub base_color_texture_mime: Option<String>,
    pub normal_map_texture: Option<String>,
    #[serde(default)]
    pub normal_map_texture_mime: Option<String>,
    pub metallic_roughness_texture: Option<String>,
    #[serde(default)]
    pub metallic_roughness_texture_mime: Option<String>,
    pub emissive_texture: Option<String>,
    #[serde(default)]
    pub emissive_texture_mime: Option<String>,
    pub occlusion_texture: Option<String>,
    #[serde(default)]
    pub occlusion_texture_mime: Option<String>,
}

fn default_base_color() -> [f32; 4] {
    [0.78, 0.82, 0.88, 1.0]
}
fn default_roughness() -> f32 {
    0.85
}
fn default_reflectance() -> f32 {
    0.5
}
fn default_specular_tint() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}
fn default_emissive_exposure_weight() -> f32 {
    1.0
}
fn default_ior() -> f32 {
    1.5
}

fn default_true() -> bool {
    true
}
fn default_attenuation_distance() -> f32 {
    f32::INFINITY
}
fn default_attenuation_color() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}
fn default_clearcoat_roughness() -> f32 {
    0.5
}
fn default_alpha_mode() -> String {
    "opaque".to_string()
}
fn default_alpha_cutoff() -> f32 {
    0.5
}
fn default_uv_scale() -> [f32; 2] {
    [1.0, 1.0]
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ApplyMaterialRequest {
    pub material_id: String,
    pub element_ids: Vec<u64>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AssignMaterialRequest {
    pub element_ids: Vec<u64>,
    #[serde(default)]
    pub material_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub base_color: Option<[f32; 4]>,
    #[serde(default)]
    pub perceptual_roughness: Option<f32>,
    #[serde(default)]
    pub metallic: Option<f32>,
    #[serde(default)]
    pub base_color_texture: Option<AssignMaterialTextureRef>,
    #[serde(default)]
    pub normal_map_texture: Option<AssignMaterialTextureRef>,
    #[serde(default)]
    pub metallic_roughness_texture: Option<AssignMaterialTextureRef>,
    #[serde(default)]
    pub emissive_texture: Option<AssignMaterialTextureRef>,
    #[serde(default)]
    pub occlusion_texture: Option<AssignMaterialTextureRef>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AssignMaterialTextureRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<AssignMaterialAssetTextureRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedded: Option<AssignMaterialEmbeddedTextureRef>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AssignMaterialAssetTextureRef {
    pub path: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AssignMaterialEmbeddedTextureRef {
    pub data: String,
    #[serde(default)]
    pub mime: Option<String>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AssignMaterialResponse {
    pub material_id: String,
    pub created_material: bool,
    pub assignments: Vec<EntityMaterialAssignmentInfo>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GetMaterialAssignmentRequest {
    pub element_id: u64,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SetMaterialAssignmentRequest {
    pub element_ids: Vec<u64>,
    pub assignment: MaterialAssignment,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SetOccurrenceMaterialOverrideRequest {
    pub element_id: u64,
    pub assignment: MaterialAssignment,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClearOccurrenceMaterialOverrideRequest {
    pub element_id: u64,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EntityMaterialAssignmentInfo {
    pub element_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignment: Option<MaterialAssignment>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GetTextureMappingRequest {
    #[serde(default)]
    pub material_id: Option<String>,
    #[serde(default)]
    pub element_id: Option<u64>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UpdateTextureMappingRequest {
    #[serde(default)]
    pub material_id: Option<String>,
    #[serde(default)]
    pub element_id: Option<u64>,
    pub mapping: TextureMappingDto,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResetTextureMappingRequest {
    #[serde(default)]
    pub material_id: Option<String>,
    #[serde(default)]
    pub element_id: Option<u64>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UvDiagnosticsInfo {
    pub inspected: bool,
    pub has_mesh: bool,
    pub has_uv0: bool,
    pub uv_count: usize,
    pub vertex_count: usize,
    pub degenerate: bool,
    pub messages: Vec<String>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TextureMappingInfo {
    pub target: String,
    pub material_id: Option<String>,
    pub element_id: Option<u64>,
    pub source: String,
    pub mapping: TextureMappingDto,
    pub renderer_supported: bool,
    pub renderer_note: Option<String>,
    pub assignment: Option<MaterialAssignment>,
    pub uv_diagnostics: Option<UvDiagnosticsInfo>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BimMaterialLayerInput {
    pub material: String,
    pub thickness_m: f64,
    pub function: Option<String>,
    pub is_ventilated: Option<bool>,
    pub label: Option<String>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BimMaterialConstituentInput {
    pub material: String,
    pub fraction: f64,
    pub label: Option<String>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BimMaterialAssignLayeredRequest {
    pub definition_id: Option<String>,
    pub element_id: Option<u64>,
    pub layers: Vec<BimMaterialLayerInput>,
    pub total_thickness_param: Option<String>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BimMaterialAssignConstituentsRequest {
    pub definition_id: Option<String>,
    pub element_id: Option<u64>,
    pub constituents: Vec<BimMaterialConstituentInput>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BimMaterialGetEffectiveRequest {
    pub definition_id: Option<String>,
    pub element_id: Option<u64>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuantityProvenanceInput {
    pub kind: String,
    pub parameter: Option<String>,
    pub node: Option<String>,
    pub source: Option<String>,
    pub rationale: Option<String>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuantitySetRequest {
    pub element_id: u64,
    pub field: String,
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::any_value")
    )]
    pub value: Value,
    pub material: Option<String>,
    pub provenance: QuantityProvenanceInput,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuantityGetRequest {
    pub element_id: u64,
    pub field: Option<String>,
    pub material: Option<String>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuantityListProvenanceRequest {
    pub element_id: u64,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuantityCheckInvariantsRequest {
    pub element_id: u64,
    pub tolerance: Option<f64>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GetMaterialSpecRequest {
    pub asset_id: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UpdateMaterialSpecRequest {
    pub asset_id: String,
    pub body: MaterialSpecBody,
    #[serde(default)]
    pub rationale: Option<String>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SaveMaterialSpecRequest {
    pub asset_id: String,
    pub scope: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DeleteMaterialSpecRequest {
    pub asset_id: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AmbientLightInfo {
    pub color: [f32; 3],
    pub brightness: f32,
    pub affects_lightmapped_meshes: bool,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SceneLightInfo {
    pub element_id: u64,
    pub name: String,
    pub kind: String,
    pub enabled: bool,
    pub color: [f32; 3],
    pub intensity: f32,
    pub shadows_enabled: bool,
    pub position: [f32; 3],
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub range: f32,
    pub radius: f32,
    pub inner_angle_deg: f32,
    pub outer_angle_deg: f32,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LightingSceneInfo {
    pub ambient: AmbientLightInfo,
    pub lights: Vec<SceneLightInfo>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CreateLightRequest {
    pub kind: String,
    pub name: Option<String>,
    pub enabled: Option<bool>,
    pub color: Option<[f32; 3]>,
    pub intensity: Option<f32>,
    pub shadows_enabled: Option<bool>,
    pub position: Option<[f32; 3]>,
    pub yaw_deg: Option<f32>,
    pub pitch_deg: Option<f32>,
    pub range: Option<f32>,
    pub radius: Option<f32>,
    pub inner_angle_deg: Option<f32>,
    pub outer_angle_deg: Option<f32>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct UpdateLightRequest {
    pub element_id: u64,
    pub name: Option<String>,
    pub kind: Option<String>,
    pub enabled: Option<bool>,
    pub color: Option<[f32; 3]>,
    pub intensity: Option<f32>,
    pub shadows_enabled: Option<bool>,
    pub position: Option<[f32; 3]>,
    pub yaw_deg: Option<f32>,
    pub pitch_deg: Option<f32>,
    pub range: Option<f32>,
    pub radius: Option<f32>,
    pub inner_angle_deg: Option<f32>,
    pub outer_angle_deg: Option<f32>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DeleteLightRequest {
    pub element_id: u64,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlaceGuideLineRequest {
    pub anchor: [f32; 3],
    pub direction: Option<[f32; 3]>,
    pub through: Option<[f32; 3]>,
    pub reference_direction: Option<[f32; 3]>,
    pub angle_degrees: Option<f32>,
    pub plane_normal: Option<[f32; 3]>,
    pub finite_length: Option<f32>,
    pub visible: Option<bool>,
    pub label: Option<String>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlaceDimensionLineRequest {
    pub start: [f32; 3],
    pub end: [f32; 3],
    pub line_point: Option<[f32; 3]>,
    pub offset: Option<f32>,
    pub extension: Option<f32>,
    pub visible: Option<bool>,
    pub label: Option<String>,
    pub display_unit: Option<String>,
    pub precision: Option<u8>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct CreateBoxRequest {
    #[serde(default, alias = "centre")]
    pub center: Option<[f32; 3]>,
    #[serde(default)]
    pub half_extents: Option<[f32; 3]>,
    #[serde(default)]
    pub size: Option<[f32; 3]>,
    /// Optional quaternion as `[x, y, z, w]`.
    #[serde(default)]
    pub rotation: Option<[f32; 4]>,
    /// Optional semantic annotation attached after geometric creation.
    #[serde(default)]
    pub semantic: Option<SemanticEntityAnnotationRequest>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SemanticEntityAnnotationRequest {
    #[serde(default)]
    pub element_class: Option<String>,
    #[serde(default)]
    pub refinement_state: Option<String>,
    #[serde(default)]
    pub parameters: serde_json::Value,
    #[serde(default)]
    pub unresolved_decisions: Vec<crate::plugins::refinement::UnresolvedDecisionRecord>,
    #[serde(default)]
    pub source_refs: Vec<crate::plugins::refinement::SemanticSourceRef>,
    #[serde(default)]
    pub rationale: Option<String>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AcceptSemanticShadowCandidateRequest {
    pub element_id: u64,
    pub candidate_id: String,
    #[serde(default)]
    pub element_class: Option<String>,
    #[serde(default)]
    pub refinement_state: Option<String>,
    #[serde(default)]
    #[cfg_attr(
        feature = "model-api",
        schemars(schema_with = "crate::plugins::json_schema_shapes::optional_object")
    )]
    pub parameters: Option<serde_json::Value>,
    #[serde(default)]
    pub rationale: Option<String>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlaceDimensionBetweenHandlesRequest {
    pub start_element_id: u64,
    pub start_handle_id: String,
    pub end_element_id: u64,
    pub end_handle_id: String,
    pub line_point: Option<[f32; 3]>,
    pub offset: Option<f32>,
    pub extension: Option<f32>,
    pub visible: Option<bool>,
    pub label: Option<String>,
    pub display_unit: Option<String>,
    pub precision: Option<u8>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BooleanOperationRequest {
    /// Element ID of the base solid (the body that remains / is modified).
    pub base: u64,
    /// Element ID of the tool solid (the body that cuts, adds, or intersects).
    pub tool: u64,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct AmbientLightUpdateRequest {
    pub color: Option<[f32; 3]>,
    pub brightness: Option<f32>,
    pub affects_lightmapped_meshes: Option<bool>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RenderSettingsInfo {
    pub tonemapping: String,
    pub exposure_ev100: f32,
    pub ssao_enabled: bool,
    pub ssao_constant_object_thickness: f32,
    pub ambient_occlusion_quality: u8,
    pub bloom_enabled: bool,
    pub bloom_intensity: f32,
    pub bloom_low_frequency_boost: f32,
    pub bloom_low_frequency_boost_curvature: f32,
    pub bloom_high_pass_frequency: f32,
    pub bloom_threshold: f32,
    pub bloom_threshold_softness: f32,
    pub bloom_scale: [f32; 2],
    pub ssr_enabled: bool,
    pub ssr_perceptual_roughness_threshold: f32,
    pub ssr_thickness: f32,
    pub ssr_linear_steps: u32,
    pub ssr_linear_march_exponent: f32,
    pub ssr_bisection_steps: u32,
    pub ssr_use_secant: bool,
    pub edge_display_mode: String,
    pub wireframe_overlay_enabled: bool,
    pub contour_overlay_enabled: bool,
    pub visible_edge_overlay_enabled: bool,
    pub grid_enabled: bool,
    pub background_rgb: [f32; 3],
    pub paper_fill_enabled: bool,
    pub xray_enabled: bool,
    pub xray_surface_alpha: f32,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PerfStatsInfo {
    pub enabled: bool,
    pub fps: f32,
    pub frame_ms: f32,
    pub transform_preview_ms: f32,
    pub outliner_build_ms: f32,
    pub outliner_draw_ms: f32,
    pub layers_build_ms: f32,
    pub layers_draw_ms: f32,
    pub mesh_regen_count: usize,
    pub gizmo_line_count: usize,
}

impl PerfStatsInfo {
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            fps: 0.0,
            frame_ms: 0.0,
            transform_preview_ms: 0.0,
            outliner_build_ms: 0.0,
            outliner_draw_ms: 0.0,
            layers_build_ms: 0.0,
            layers_draw_ms: 0.0,
            mesh_regen_count: 0,
            gizmo_line_count: 0,
        }
    }
}

impl RenderSettingsInfo {
    #[cfg(feature = "model-api")]
    pub(super) fn from_settings(settings: &RenderSettings) -> Self {
        Self {
            tonemapping: settings.tonemapping.as_str().to_string(),
            exposure_ev100: settings.exposure_ev100,
            ssao_enabled: settings.ssao_enabled,
            ssao_constant_object_thickness: settings.ssao_constant_object_thickness,
            ambient_occlusion_quality: settings.ambient_occlusion_quality,
            bloom_enabled: settings.bloom_enabled,
            bloom_intensity: settings.bloom_intensity,
            bloom_low_frequency_boost: settings.bloom_low_frequency_boost,
            bloom_low_frequency_boost_curvature: settings.bloom_low_frequency_boost_curvature,
            bloom_high_pass_frequency: settings.bloom_high_pass_frequency,
            bloom_threshold: settings.bloom_threshold,
            bloom_threshold_softness: settings.bloom_threshold_softness,
            bloom_scale: settings.bloom_scale,
            ssr_enabled: settings.ssr_enabled,
            ssr_perceptual_roughness_threshold: settings.ssr_perceptual_roughness_threshold,
            ssr_thickness: settings.ssr_thickness,
            ssr_linear_steps: settings.ssr_linear_steps,
            ssr_linear_march_exponent: settings.ssr_linear_march_exponent,
            ssr_bisection_steps: settings.ssr_bisection_steps,
            ssr_use_secant: settings.ssr_use_secant,
            edge_display_mode: settings.edge_display_mode().as_str().to_string(),
            wireframe_overlay_enabled: settings.wireframe_overlay_enabled,
            contour_overlay_enabled: settings.contour_overlay_enabled,
            visible_edge_overlay_enabled: settings.visible_edge_overlay_enabled,
            grid_enabled: settings.grid_enabled,
            background_rgb: settings.background_rgb,
            paper_fill_enabled: settings.paper_fill_enabled,
            xray_enabled: settings.xray_enabled,
            xray_surface_alpha: settings.xray_surface_alpha,
        }
    }
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct RenderSettingsUpdateRequest {
    pub tonemapping: Option<String>,
    pub exposure_ev100: Option<f32>,
    pub ssao_enabled: Option<bool>,
    pub ssao_constant_object_thickness: Option<f32>,
    pub ambient_occlusion_quality: Option<u8>,
    pub bloom_enabled: Option<bool>,
    pub bloom_intensity: Option<f32>,
    pub bloom_low_frequency_boost: Option<f32>,
    pub bloom_low_frequency_boost_curvature: Option<f32>,
    pub bloom_high_pass_frequency: Option<f32>,
    pub bloom_threshold: Option<f32>,
    pub bloom_threshold_softness: Option<f32>,
    pub bloom_scale: Option<[f32; 2]>,
    pub ssr_enabled: Option<bool>,
    pub ssr_perceptual_roughness_threshold: Option<f32>,
    pub ssr_thickness: Option<f32>,
    pub ssr_linear_steps: Option<u32>,
    pub ssr_linear_march_exponent: Option<f32>,
    pub ssr_bisection_steps: Option<u32>,
    pub ssr_use_secant: Option<bool>,
    pub edge_display_mode: Option<String>,
    pub wireframe_overlay_enabled: Option<bool>,
    pub contour_overlay_enabled: Option<bool>,
    pub visible_edge_overlay_enabled: Option<bool>,
    pub grid_enabled: Option<bool>,
    pub background_rgb: Option<[f32; 3]>,
    pub paper_fill_enabled: Option<bool>,
    pub xray_enabled: Option<bool>,
    pub xray_surface_alpha: Option<f32>,
}

// --- Definition / Occurrence types ---

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DefinitionEntry {
    pub definition_id: String,
    pub name: String,
    pub definition_kind: String,
    pub definition_version: u32,
    pub parameter_names: Vec<String>,
    pub full: serde_json::Value,
    pub effective_full: serde_json::Value,
}

/// Optional parameters for the `definition.list` MCP tool.
///
/// All fields default to `false` / `None` so the tool can be called with no
/// arguments (matching the previous no-argument signature).
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct DefinitionListParams {
    /// When `true`, `InternalPart` definitions (implementation parts such as
    /// truss members and window parts) are included in the result. Defaults
    /// to `false` so the default listing only shows user-facing public families.
    #[serde(default)]
    pub include_internal: bool,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RepresentationDeclareRequest {
    pub definition_id: String,
    pub kind: String,
    pub role: Option<String>,
    pub lod: Option<String>,
    pub update_policy: Option<String>,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RepresentationSetLodRequest {
    pub definition_id: String,
    pub kind: String,
    pub role: Option<String>,
    pub lod: String,
}

#[cfg(feature = "model-api")]
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RepresentationSetUpdatePolicyRequest {
    pub definition_id: String,
    pub kind: String,
    pub role: Option<String>,
    pub update_policy: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DefinitionLibraryEntry {
    pub library_id: String,
    pub name: String,
    pub scope: String,
    pub definition_count: usize,
    pub source_path: Option<String>,
    /// Present when the hosted curator released this library: revision, when
    /// this app received it and the failure modes it declares to remedy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curator_release: Option<crate::plugins::modeling::definition::CuratorReleaseInfo>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct InstantiateDefinitionResult {
    pub element_id: u64,
    pub definition_id: String,
    pub imported_definition_ids: Vec<String>,
    #[serde(default)]
    pub relation_ids: Vec<u64>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MakeOccurrenceUniqueResult {
    pub element_id: u64,
    pub previous_definition_id: String,
    pub new_definition_id: String,
    pub copied_definition_ids: Vec<String>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DefinitionDraftEntry {
    pub draft_id: String,
    pub source_definition_id: Option<String>,
    pub source_library_id: Option<String>,
    pub definition_id: String,
    pub name: String,
    pub definition_version: u32,
    pub dirty: bool,
    pub full: Value,
    pub effective_full: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DefinitionValidationResult {
    pub ok: bool,
    pub errors: Vec<String>,
    pub effective_full: Option<Value>,
    /// Outcome of evaluating the body with the Definition's own defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_evaluation: Option<DefaultEvaluation>,
}

/// Result of evaluating a Definition body with no occurrence overrides.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DefaultEvaluation {
    /// Every expression, binding and child slot resolved.
    Passed {
        /// Number of generated geometry parts.
        part_count: usize,
    },
    /// The body cannot be evaluated with its defaults.
    Failed {
        /// Evaluator diagnostic naming the failing expression.
        error: String,
    },
    /// Defaults are insufficient by design (required parameters).
    Skipped {
        /// Why no default evaluation was attempted.
        reason: String,
    },
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DefinitionCompileEdge {
    pub from: String,
    pub to: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DefinitionCompileResult {
    pub target_id: String,
    pub effective_full: Value,
    pub nodes: Vec<String>,
    pub edges: Vec<DefinitionCompileEdge>,
    pub child_slot_count: usize,
    #[serde(default)]
    pub collection_slots: Vec<DefinitionCollectionSlotResult>,
    pub derived_parameter_count: usize,
    pub constraint_count: usize,
    pub anchor_count: usize,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DefinitionCollectionSlotResult {
    pub slot_id: String,
    pub count: Value,
    pub layout: Value,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DefinitionExplainResult {
    pub target_id: String,
    pub raw_full: Value,
    pub effective_full: Value,
    pub local_parameter_names: Vec<String>,
    pub inherited_parameter_names: Vec<String>,
    pub local_child_slot_ids: Vec<String>,
    pub inherited_child_slot_ids: Vec<String>,
    #[serde(default)]
    pub resolved_collection_slots: Vec<Value>,
    pub compile: DefinitionCompileResult,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GeneratedOccurrencePartEntry {
    pub slot_path: String,
    pub definition_id: String,
    pub center: [f32; 3],
    /// Profile dimensions are local to the representation; frozen meshes have none.
    pub profile_min: Option<[f32; 2]>,
    pub profile_max: Option<[f32; 2]>,
    pub height: Option<f32>,
    /// Full affine placement preserves rotation, non-uniform scale and reflection.
    pub local_to_world: [[f32; 4]; 4],
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OccurrenceExplainResult {
    pub element_id: u64,
    pub label: String,
    pub definition_id: String,
    pub definition_version: u32,
    pub domain_data: Value,
    pub hosting: Value,
    pub transform: Value,
    pub resolved_parameters: Value,
    pub anchors: Vec<Value>,
    pub generated_parts: Vec<GeneratedOccurrencePartEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evaluation_error: Option<String>,
}

// --- Assembly / Relation types ---

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AssemblyPatternLayerInfo {
    pub layer_id: String,
    pub label: String,
    pub role: String,
    pub material_hint: Option<String>,
    pub optional: bool,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AssemblyPatternRelationRuleInfo {
    pub relation_type: String,
    pub source_layer_id: String,
    pub target_layer_id: String,
    pub required: bool,
    pub rationale: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AssemblyPatternInfo {
    pub id: String,
    pub label: String,
    pub description: String,
    pub target_types: Vec<String>,
    pub axis: String,
    pub layers: Vec<AssemblyPatternLayerInfo>,
    pub relation_rules: Vec<AssemblyPatternRelationRuleInfo>,
    pub root_layer_ids: Vec<String>,
    pub requires_support_path: bool,
    pub tags: Vec<String>,
    pub parameter_schema: serde_json::Value,
    #[serde(default)]
    pub is_session_draft: bool,
    pub status: Option<String>,
    pub consultable: bool,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CurationAssetInfo {
    pub asset_id: String,
    pub kind: String,
    pub scope: String,
    pub trust: String,
    pub validation: String,
    pub residency: crate::plugins::knowledge_assets::KnowledgeResidency,
    pub evidence_ref_count: usize,
    pub evidence_slot_count: usize,
    pub runtime_claim_count: usize,
    pub evidence_backed_runtime_claim_count: usize,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AssemblyPatternDraftInfo {
    pub id: String,
    pub curation: CurationAssetInfo,
    pub label: String,
    pub description: String,
    pub target_types: Vec<String>,
    pub axis: String,
    pub layers: Vec<AssemblyPatternLayerInfo>,
    pub relation_rules: Vec<AssemblyPatternRelationRuleInfo>,
    pub root_layer_ids: Vec<String>,
    pub requires_support_path: bool,
    pub tags: Vec<String>,
    pub parameter_schema: serde_json::Value,
    pub jurisdiction: Option<String>,
    pub gap_id: Option<String>,
    pub source_passage_refs: Vec<String>,
    #[serde(default)]
    pub evidence_slots: Vec<crate::plugins::knowledge_assets::EvidenceSlot>,
    #[serde(default)]
    pub runtime_claims: Vec<crate::plugins::knowledge_assets::RuntimeCapabilityClaim>,
    pub acquisition_context: serde_json::Value,
    pub notes: Vec<String>,
    pub status: String,
    pub consultable: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VocabularyInfo {
    pub assembly_types: Vec<crate::capability_registry::AssemblyTypeDescriptor>,
    pub assembly_patterns: Vec<AssemblyPatternInfo>,
    pub relation_types: Vec<crate::capability_registry::RelationTypeDescriptor>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SemanticAssemblyFromSelectionPreview {
    pub source_element_ids: Vec<u64>,
    pub member_element_ids: Vec<u64>,
    pub assembly_options: Vec<SemanticAssemblyTypeOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_assembly_type: Option<String>,
    pub role_options: Vec<SemanticAssemblyRoleOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_role: Option<String>,
    pub prompt: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SemanticAssemblyTypeOption {
    pub assembly_type: String,
    pub label: String,
    pub description: String,
    pub score: f32,
    pub expected_member_roles: Vec<String>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SemanticAssemblyRoleOption {
    pub role: String,
    pub label: String,
    pub duplicate_role_policy: String,
    pub suggested: bool,
    pub rationale: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AssemblyEntry {
    pub element_id: u64,
    pub assembly_type: String,
    pub label: String,
    pub member_count: usize,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AssemblyDetails {
    pub element_id: u64,
    pub assembly_type: String,
    pub label: String,
    pub members: Vec<AssemblyMemberEntry>,
    pub parameters: serde_json::Value,
    pub metadata: serde_json::Value,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AssemblyMemberEntry {
    pub target: u64,
    pub role: String,
    /// "entity" or "assembly"
    pub member_kind: String,
    /// The entity type_name or assembly_type.
    pub member_type: String,
    pub label: String,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RelationEntry {
    pub element_id: u64,
    pub source: u64,
    pub target: u64,
    pub relation_type: String,
    pub parameters: serde_json::Value,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CreateAssemblyResult {
    pub assembly_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_element_id: Option<u64>,
    pub relation_ids: Vec<u64>,
}

#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CreateSemanticAssemblyFromSelectionResult {
    pub assembly_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_element_id: Option<u64>,
    pub relation_ids: Vec<u64>,
    pub assembly_type: String,
    pub member_role: String,
    pub member_element_ids: Vec<u64>,
    pub annotated_member_ids: Vec<u64>,
}

// -----------------------------------------------------------------------
// Geometric validator DTOs (Item C)
// -----------------------------------------------------------------------

/// Request for `get_world_aabb`.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GetWorldAabbRequest {
    /// Element ids to query.  Must be non-empty.
    pub element_ids: Vec<u64>,
}

/// AABB for one element in world space (f64 for precision in responses).
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ElementAabb {
    pub element_id: u64,
    /// World-space minimum corner [x, y, z].
    pub min: [f64; 3],
    /// World-space maximum corner [x, y, z].
    pub max: [f64; 3],
}

/// Error entry for an element that has no geometry.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AabbError {
    pub element_id: u64,
    pub reason: String,
}

/// Response for `get_world_aabb`.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GetWorldAabbResult {
    /// Per-element results (only elements with geometry).
    pub elements: Vec<ElementAabb>,
    /// Elements for which no AABB could be determined.
    pub errors: Vec<AabbError>,
    /// Combined AABB of all elements that had geometry, or null.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub combined: Option<ElementAabb>,
}

/// Request for `check_overlaps`.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CheckOverlapsRequest {
    /// Subset of element ids to check.  If empty, all entities with geometry
    /// are used. Every pair is decided; at most 500 overlaps are reported, with
    /// `truncated` set when more exist.
    #[serde(default)]
    pub element_ids: Vec<u64>,
}

/// One overlapping pair.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OverlapEntry {
    pub a: u64,
    pub b: u64,
    /// Volume of the AABB intersection (m³).
    pub overlap_volume: f64,
    /// Extents of the intersection region [dx, dy, dz] (m).
    pub overlap_extents: [f64; 3],
}

/// Response for `check_overlaps`.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CheckOverlapsResult {
    pub overlaps: Vec<OverlapEntry>,
    /// True when more than the reported maximum of overlaps exist.
    pub truncated: bool,
    /// Number of element pairs decided (all non-containment pairs).
    pub pairs_checked: usize,
}

/// Request for `check_floating`.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CheckFloatingRequest {
    /// Subset of element ids to check.  If empty, all entities with geometry.
    #[serde(default)]
    pub element_ids: Vec<u64>,
    /// Elements whose AABB bottom is more than this many metres above the
    /// nearest support (or y=0 ground plane) are reported.  Default: 0.01 m.
    #[serde(default)]
    pub tolerance_m: Option<f64>,
}

/// One floating element.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FloatingEntry {
    pub element_id: u64,
    /// Gap between this element's AABB bottom and its nearest support (m).
    pub gap_m: f64,
    /// Element id of the nearest potential support below, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nearest_support: Option<u64>,
}

/// Response for `check_floating`.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CheckFloatingResult {
    pub floating: Vec<FloatingEntry>,
    /// Ground-plane assumption used when no terrain elevation function is
    /// reachable from core: "y=0" or "terrain_elevation_fn".
    pub ground_assumption: String,
}

/// Request for `check_clearance`.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckClearanceRequest {
    pub a: u64,
    pub b: u64,
    /// Minimum required clearance in metres.
    pub min_m: f64,
}

/// Response for `check_clearance`.
#[cfg_attr(feature = "model-api", derive(JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CheckClearanceResult {
    pub a: u64,
    pub b: u64,
    /// Actual AABB-level distance between the two elements (m).
    /// Zero means their AABBs touch or overlap.
    pub actual_m: f64,
    pub min_m: f64,
    pub pass: bool,
}

#[cfg(all(test, feature = "model-api"))]
mod material_inventory_tests {
    use super::*;
    use crate::plugins::materials::MaterialRegistry;
    use bevy::prelude::World;

    #[test]
    fn inventory_does_not_serialize_embedded_textures_and_explicit_read_is_lossless() {
        let mut world = World::new();
        world.insert_resource(TextureRegistry::default());
        world.insert_resource(MaterialRegistry::default());
        let mut material = MaterialDef::new("Synthetic inventory payload test");
        material.id = "synthetic-inventory".into();
        material.base_color_texture = Some(TextureRef::Embedded {
            data: "X".repeat(1024 * 1024),
            mime: "image/png".into(),
        });
        material.normal_map_texture = Some(TextureRef::AssetPath {
            path: "synthetic-normal.png".into(),
        });
        let original = material.clone();
        world.resource_mut::<MaterialRegistry>().upsert(material);
        let inventory = super::super::handle_list_materials(&world);
        let row = &inventory[0];
        assert!(!row.texture_payloads_included);
        assert_eq!(row.texture_slots, ["base_color", "normal_map"]);
        assert!(row.base_color_texture.is_none());
        assert!(row.normal_map_texture.is_none());
        assert_eq!(row.base_color_texture_mime.as_deref(), Some("image/png"));
        assert_eq!(row.base_color, original.base_color);
        assert!(serde_json::to_vec(&inventory).unwrap().len() < 4096);
        let full = super::super::handle_get_material(&world, &original.id).unwrap();
        assert!(full.texture_payloads_included);
        assert_eq!(
            full.base_color_texture.as_deref(),
            Some("X".repeat(1024 * 1024).as_str())
        );
        assert_eq!(
            full.normal_map_texture.as_deref(),
            Some("synthetic-normal.png")
        );
        assert_eq!(
            world.resource::<MaterialRegistry>().get(&original.id),
            Some(&original)
        );
    }
}

// Advertised schemas use the canonical semantic types. Handlers retain the
// existing JSON parser so migration fields and explicit null updates survive.
#[cfg(feature = "model-api")]
#[derive(JsonSchema)]
#[allow(dead_code)]
pub(super) struct DefinitionInputFields {
    /// Honest component maturity and interchangeable design family; independent of render LOD.
    pub refinement: Option<crate::plugins::provisional_refinement::ComponentRefinement>,
    pub void_declaration: Option<crate::plugins::modeling::void_declaration::VoidDeclaration>,
    pub body: Option<crate::plugins::modeling::definition::DefinitionBody>,
    pub definition_kind: Option<crate::plugins::modeling::definition::DefinitionKind>,
    pub base_definition_id: Option<String>,
    pub parameters: Option<Vec<crate::plugins::modeling::definition::ParameterDef>>,
    pub domain_data: Option<serde_json::Map<String, Value>>,
    pub material_assignment: Option<crate::plugins::materials::MaterialAssignment>,
    /// Versioned external concept references `{authority, code, version}`; non-authoritative.
    pub semantic_references: Option<crate::semantics::SemanticReferenceSet>,
}

#[cfg(feature = "model-api")]
#[derive(JsonSchema)]
#[allow(dead_code)]
pub(super) struct DefinitionCreateInput {
    pub name: String,
    #[serde(flatten)]
    pub fields: DefinitionInputFields,
}

#[cfg(feature = "model-api")]
#[derive(JsonSchema)]
#[allow(dead_code)]
pub(super) struct DefinitionUpdateInput {
    pub definition_id: String,
    pub name: Option<String>,
    #[serde(flatten)]
    pub fields: DefinitionInputFields,
}

#[cfg(feature = "model-api")]
#[derive(JsonSchema)]
#[allow(dead_code)]
pub(super) struct OccurrencePlaceInput {
    pub definition_id: String,
    pub library_id: Option<String>,
    pub overrides: Option<serde_json::Map<String, Value>>,
    pub offset: Option<[f32; 3]>,
    pub rotation: Option<[f32; 4]>,
    pub label: Option<String>,
    pub domain_data: Option<serde_json::Map<String, Value>>,
    pub hosting: Option<serde_json::Map<String, Value>>,
}
