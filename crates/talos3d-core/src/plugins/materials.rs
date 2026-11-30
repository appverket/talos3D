/// Material system for Talos3D.
///
/// Provides a `MaterialRegistry` (project-level resource), a `MaterialAssignment`
/// ECS component that links any authored entity to a named material, and systems
/// that keep Bevy's `StandardMaterial` handles in sync with the registry.
use crate::plugins::modeling::{
    definition::DefinitionLookup, definition_assets::DefinitionWorldExt,
};
use std::collections::BTreeMap;

use base64::prelude::*;
use bevy::{
    asset::RenderAssetUsages,
    image::{CompressedImageFormats, ImageType},
    math::Affine2,
    prelude::*,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::curation::{AssetId, ContentHash, EvidenceRef, MaterialSpecRegistry};
use crate::plugins::registry_generation::RegistryGeneration;
use crate::plugins::texture_mipmaps::{material_texture_sampler, with_full_mip_chain};

pub const BUILTIN_MATERIAL_BLUE_TINT_GLAZING_80: &str = "builtin.glass.blue_tint_glazing_80";
pub const BUILTIN_MATERIAL_WINDOW_DARK_GASKET: &str = "builtin.window.dark_gasket";
pub const BUILTIN_MATERIAL_WINDOW_WHITE_FRAME: &str = "builtin.window.white_frame";
pub const BUILTIN_MATERIAL_WINDOW_HARDWARE_STEEL: &str = "builtin.window.hardware_steel";
pub const MATERIAL_DEF_KIND: &str = "material_def.v1";

pub fn is_builtin_material_id(id: &str) -> bool {
    id.starts_with("builtin.")
}

// ─── Alpha mode ───────────────────────────────────────────────────────────────

#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MaterialAlphaMode {
    #[default]
    Opaque,
    Mask,
    Blend,
    Premultiplied,
    Add,
}

impl MaterialAlphaMode {
    pub fn to_bevy(&self, cutoff: f32) -> AlphaMode {
        match self {
            Self::Opaque => AlphaMode::Opaque,
            Self::Mask => AlphaMode::Mask(cutoff),
            Self::Blend => AlphaMode::Blend,
            Self::Premultiplied => AlphaMode::Premultiplied,
            Self::Add => AlphaMode::Add,
        }
    }
}

// ─── Texture assets ──────────────────────────────────────────────────────────

#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(transparent)]
pub struct TextureAssetId(pub String);

impl TextureAssetId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum TextureSourceFormat {
    Png,
    Jpeg,
    Ktx2,
    Webp,
    Hdr,
    Exr,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum TextureColorSpace {
    #[default]
    Srgb,
    Linear,
    Data,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, PartialOrd, Ord,
)]
#[serde(rename_all = "snake_case")]
pub enum TextureChannelIntent {
    #[default]
    BaseColor,
    Normal,
    MetallicRoughness,
    Emissive,
    Occlusion,
    Generic,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TexturePayload {
    Embedded { data: String, mime: String },
    AssetPath(String),
}

impl TexturePayload {
    fn load(
        &self,
        asset_server: &AssetServer,
        images: &mut Assets<Image>,
    ) -> Option<Handle<Image>> {
        match self {
            Self::AssetPath(path) => Some(asset_server.load(path.clone())),
            Self::Embedded { data, mime } => {
                let bytes = BASE64_STANDARD.decode(data).ok()?;
                let image_type = match mime.as_str() {
                    "image/png" => ImageType::MimeType("image/png"),
                    "image/jpeg" | "image/jpg" => ImageType::MimeType("image/jpeg"),
                    "image/webp" => ImageType::MimeType("image/webp"),
                    _ => ImageType::MimeType("image/png"),
                };
                let image = Image::from_buffer(
                    &bytes,
                    image_type,
                    CompressedImageFormats::NONE,
                    true,
                    // Material UV scale/offset describes tiling; clamping to the
                    // last texel makes most of a scaled surface appear flat.
                    material_texture_sampler(),
                    RenderAssetUsages::RENDER_WORLD,
                )
                .ok()?;
                // Tiled finishes are minified as soon as the camera pulls
                // back; without mips their fine lines alias into moiré.
                Some(images.add(with_full_mip_chain(image)))
            }
        }
    }

    fn label(&self) -> &str {
        match self {
            Self::AssetPath(path) => path.split('/').next_back().unwrap_or(path),
            Self::Embedded { .. } => "<embedded>",
        }
    }

    fn source_format(&self) -> TextureSourceFormat {
        match self {
            Self::Embedded { mime, .. } => match mime.as_str() {
                "image/png" => TextureSourceFormat::Png,
                "image/jpeg" | "image/jpg" => TextureSourceFormat::Jpeg,
                "image/webp" => TextureSourceFormat::Webp,
                _ => TextureSourceFormat::Unknown,
            },
            Self::AssetPath(path) => {
                let lower = path.to_lowercase();
                if lower.ends_with(".png") {
                    TextureSourceFormat::Png
                } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
                    TextureSourceFormat::Jpeg
                } else if lower.ends_with(".ktx2") {
                    TextureSourceFormat::Ktx2
                } else if lower.ends_with(".webp") {
                    TextureSourceFormat::Webp
                } else if lower.ends_with(".hdr") {
                    TextureSourceFormat::Hdr
                } else if lower.ends_with(".exr") {
                    TextureSourceFormat::Exr
                } else {
                    TextureSourceFormat::Unknown
                }
            }
        }
    }

    fn content_hash(&self) -> ContentHash {
        let mut hasher = blake3::Hasher::new();
        match self {
            Self::Embedded { data, mime } => {
                hasher.update(b"embedded:");
                hasher.update(mime.as_bytes());
                hasher.update(b":");
                hasher.update(data.as_bytes());
            }
            Self::AssetPath(path) => {
                hasher.update(b"asset_path:");
                hasher.update(path.as_bytes());
            }
        }
        ContentHash::new(format!("blake3:{}", hasher.finalize().to_hex()))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TextureAsset {
    pub id: TextureAssetId,
    pub content_hash: ContentHash,
    pub source_format: TextureSourceFormat,
    pub color_space: TextureColorSpace,
    pub channel_intent: TextureChannelIntent,
    pub dimensions: Option<[u32; 2]>,
    pub payload: TexturePayload,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<EvidenceRef>,
}

#[derive(Resource, Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TextureRegistry {
    entries: BTreeMap<TextureAssetId, TextureAsset>,
    #[serde(skip)]
    by_fingerprint:
        BTreeMap<(ContentHash, TextureColorSpace, TextureChannelIntent), TextureAssetId>,
}

impl TextureRegistry {
    pub fn get(&self, id: &TextureAssetId) -> Option<&TextureAsset> {
        self.entries.get(id)
    }

    pub fn all(&self) -> impl Iterator<Item = &TextureAsset> {
        self.entries.values()
    }

    pub fn insert(&mut self, asset: TextureAsset) -> TextureAssetId {
        let id = asset.id.clone();
        self.by_fingerprint.insert(
            (
                asset.content_hash.clone(),
                asset.color_space,
                asset.channel_intent,
            ),
            id.clone(),
        );
        self.entries.insert(id.clone(), asset);
        id
    }

    pub fn referenced_subset(&self, ids: &std::collections::BTreeSet<TextureAssetId>) -> Self {
        let mut subset = Self::default();
        for id in ids {
            if let Some(asset) = self.entries.get(id) {
                subset.insert(asset.clone());
            }
        }
        subset
    }

    pub fn rebuild_fingerprint_index(&mut self) {
        self.by_fingerprint.clear();
        for asset in self.entries.values() {
            self.by_fingerprint.insert(
                (
                    asset.content_hash.clone(),
                    asset.color_space,
                    asset.channel_intent,
                ),
                asset.id.clone(),
            );
        }
    }

    pub fn intern_embedded(
        &mut self,
        data: String,
        mime: String,
        color_space: TextureColorSpace,
        channel_intent: TextureChannelIntent,
    ) -> TextureAssetId {
        self.intern_payload(
            TexturePayload::Embedded { data, mime },
            color_space,
            channel_intent,
        )
    }

    pub fn intern_payload(
        &mut self,
        payload: TexturePayload,
        color_space: TextureColorSpace,
        channel_intent: TextureChannelIntent,
    ) -> TextureAssetId {
        fn color_space_key(color_space: TextureColorSpace) -> &'static str {
            match color_space {
                TextureColorSpace::Srgb => "srgb",
                TextureColorSpace::Linear => "linear",
                TextureColorSpace::Data => "data",
            }
        }

        fn channel_intent_key(channel_intent: TextureChannelIntent) -> &'static str {
            match channel_intent {
                TextureChannelIntent::BaseColor => "base_color",
                TextureChannelIntent::Normal => "normal",
                TextureChannelIntent::MetallicRoughness => "metallic_roughness",
                TextureChannelIntent::Emissive => "emissive",
                TextureChannelIntent::Occlusion => "occlusion",
                TextureChannelIntent::Generic => "generic",
            }
        }

        let hash = payload.content_hash();
        let fingerprint = (hash.clone(), color_space, channel_intent);
        if let Some(existing) = self.by_fingerprint.get(&fingerprint) {
            return existing.clone();
        }
        let id = TextureAssetId::new(format!(
            "texture.v1/{}/{}/{}",
            color_space_key(color_space),
            channel_intent_key(channel_intent),
            hash.as_str()
        ));
        self.insert(TextureAsset {
            id: id.clone(),
            content_hash: hash,
            source_format: payload.source_format(),
            color_space,
            channel_intent,
            dimensions: None,
            payload,
            provenance: None,
        });
        id
    }
}

// ─── TextureRef ──────────────────────────────────────────────────────────────

/// A reference to a texture, either embedded in the project file or pointing to
/// a bundled app asset.
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TextureRef {
    /// Reference into the shared `TextureRegistry`.
    TextureAsset { id: TextureAssetId },
    /// User-uploaded texture embedded as base64 in the project file.
    /// `mime` is e.g. `"image/png"`, `"image/jpeg"`.
    Embedded { data: String, mime: String },
    /// Path to a bundled app asset, resolved via Bevy's `AssetServer`.
    ///
    /// Wrapped in a struct variant rather than a newtype tuple so that the
    /// outer `#[serde(tag = "type")]` internally-tagged representation can
    /// serialise it — internal tagging disallows newtype-of-non-struct
    /// variants. The `path` field is the only payload.
    AssetPath { path: String },
}

impl TextureRef {
    /// Load as a Bevy `Image` handle.  Embedded textures are decoded and inserted
    /// directly into `images`; asset paths go through the asset server.
    pub fn load(
        &self,
        asset_server: &AssetServer,
        images: &mut Assets<Image>,
        registry: Option<&TextureRegistry>,
    ) -> Option<Handle<Image>> {
        match self {
            TextureRef::TextureAsset { id } => registry
                .and_then(|registry| registry.get(id))
                .and_then(|asset| asset.payload.load(asset_server, images)),
            TextureRef::AssetPath { path } => {
                TexturePayload::AssetPath(path.clone()).load(asset_server, images)
            }
            TextureRef::Embedded { data, mime } => TexturePayload::Embedded {
                data: data.clone(),
                mime: mime.clone(),
            }
            .load(asset_server, images),
        }
    }

    /// Returns a short display label (filename or `"<embedded>"`).
    pub fn label<'a>(&'a self, registry: Option<&'a TextureRegistry>) -> &'a str {
        match self {
            TextureRef::TextureAsset { id } => registry
                .and_then(|registry| registry.get(id))
                .map(|asset| asset.payload.label())
                .unwrap_or(id.as_str()),
            TextureRef::AssetPath { path: p } => p.split('/').next_back().unwrap_or(p),
            TextureRef::Embedded { .. } => "<embedded>",
        }
    }
}

// ─── TextureCache ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TextureCacheKey {
    pub path: String,
    pub channel: TextureChannelIntent,
}

impl TextureCacheKey {
    pub fn new(path: impl Into<String>, channel: TextureChannelIntent) -> Self {
        Self {
            path: path.into(),
            channel,
        }
    }
}

#[derive(Resource, Debug, Clone, Default)]
pub struct TextureCache {
    handles: BTreeMap<TextureCacheKey, Handle<Image>>,
}

impl TextureCache {
    pub fn get(&self, key: &TextureCacheKey) -> Option<&Handle<Image>> {
        self.handles.get(key)
    }

    pub fn insert(&mut self, key: TextureCacheKey, handle: Handle<Image>) -> Option<Handle<Image>> {
        self.handles.insert(key, handle)
    }

    pub fn get_or_insert_with(
        &mut self,
        key: TextureCacheKey,
        load: impl FnOnce() -> Option<Handle<Image>>,
    ) -> Option<Handle<Image>> {
        if let Some(handle) = self.get(&key) {
            return Some(handle.clone());
        }
        let handle = load()?;
        self.insert(key, handle.clone());
        Some(handle)
    }

    pub fn load_asset_path(
        &mut self,
        path: &str,
        channel: TextureChannelIntent,
        asset_server: &AssetServer,
    ) -> Handle<Image> {
        let key = TextureCacheKey::new(path, channel);
        self.get_or_insert_with(key, || Some(asset_server.load(path.to_string())))
            .expect("asset path texture loads always return a handle")
    }

    pub fn load_texture_ref(
        &mut self,
        texture: &TextureRef,
        intent: TextureChannelIntent,
        asset_server: &AssetServer,
        images: &mut Assets<Image>,
        registry: Option<&TextureRegistry>,
    ) -> Option<Handle<Image>> {
        match texture {
            TextureRef::AssetPath { path } => {
                Some(self.load_asset_path(path, intent, asset_server))
            }
            TextureRef::TextureAsset { id } => {
                let asset = registry.and_then(|registry| registry.get(id))?;
                match &asset.payload {
                    TexturePayload::AssetPath(path) => {
                        Some(self.load_asset_path(path, asset.channel_intent, asset_server))
                    }
                    TexturePayload::Embedded { .. } => asset.payload.load(asset_server, images),
                }
            }
            TextureRef::Embedded { .. } => texture.load(asset_server, images, registry),
        }
    }

    pub fn contains(&self, key: &TextureCacheKey) -> bool {
        self.handles.contains_key(key)
    }

    pub fn len(&self) -> usize {
        self.handles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.handles.is_empty()
    }
}

fn load_material_texture(
    texture: Option<&TextureRef>,
    intent: TextureChannelIntent,
    asset_server: &AssetServer,
    images: &mut Assets<Image>,
    texture_registry: Option<&TextureRegistry>,
    texture_cache: &mut Option<&mut TextureCache>,
) -> Option<Handle<Image>> {
    let texture = texture?;
    if let Some(cache) = texture_cache.as_deref_mut() {
        cache.load_texture_ref(texture, intent, asset_server, images, texture_registry)
    } else {
        texture.load(asset_server, images, texture_registry)
    }
}

// ─── TextureMapping ──────────────────────────────────────────────────────────

#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TextureProjection {
    Triplanar,
    Planar,
    Box,
    #[default]
    Uv,
}

fn default_mapping_scale() -> Vec3 {
    Vec3::ONE
}

fn default_mapping_blend_sharpness() -> f32 {
    4.0
}

#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TextureMapping {
    #[serde(default)]
    pub projection: TextureProjection,
    #[serde(default = "default_mapping_scale")]
    #[cfg_attr(feature = "model-api", schemars(with = "[f32; 3]"))]
    pub scale: Vec3,
    #[serde(default)]
    #[cfg_attr(feature = "model-api", schemars(with = "[f32; 3]"))]
    pub offset: Vec3,
    #[serde(default)]
    pub rotation: f32,
    #[serde(default = "default_mapping_blend_sharpness")]
    pub blend_sharpness: f32,
    #[serde(default)]
    pub flip_u: bool,
    #[serde(default)]
    pub flip_v: bool,
}

impl Default for TextureMapping {
    fn default() -> Self {
        Self {
            projection: TextureProjection::Uv,
            scale: default_mapping_scale(),
            offset: Vec3::ZERO,
            rotation: 0.0,
            blend_sharpness: default_mapping_blend_sharpness(),
            flip_u: false,
            flip_v: false,
        }
    }
}

impl TextureMapping {
    pub fn renderer_supported(&self) -> bool {
        self.projection == TextureProjection::Uv
    }

    pub fn renderer_support_note(&self) -> Option<&'static str> {
        match self.projection {
            TextureProjection::Uv => None,
            TextureProjection::Triplanar => Some(
                "triplanar projection is authored but not yet rendered by the Bevy StandardMaterial path",
            ),
            TextureProjection::Planar => Some(
                "planar projection is authored but not yet rendered by the Bevy StandardMaterial path",
            ),
            TextureProjection::Box => Some(
                "box projection is authored but not yet rendered by the Bevy StandardMaterial path",
            ),
        }
    }
}

#[derive(Component, Debug, Clone, Copy, Default)]
pub struct NeedsUv;

// ─── MaterialDef ─────────────────────────────────────────────────────────────

fn default_attenuation_distance() -> f32 {
    f32::INFINITY
}

fn serialize_attenuation_distance<S>(value: &f32, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    if value.is_finite() {
        serializer.serialize_f32(*value)
    } else {
        serializer.serialize_none()
    }
}

fn deserialize_attenuation_distance<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<f32>::deserialize(deserializer)?.unwrap_or(f32::INFINITY))
}

/// The data definition of a material.  Serialisable, stored in `MaterialRegistry`.
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaterialDef {
    /// Stable unique identifier (UUID-like string).
    pub id: String,
    /// Human-readable name shown in the browser.
    pub name: String,

    // --- PBR base properties ---
    /// Base colour as linear RGBA.
    pub base_color: [f32; 4],
    pub perceptual_roughness: f32,
    pub metallic: f32,
    /// Specular reflectance at normal incidence (0–1).
    pub reflectance: f32,
    /// Specular tint for non-metallic highlights.
    pub specular_tint: [f32; 3],
    /// Emissive colour (RGB, HDR values > 1 allowed).
    pub emissive: [f32; 3],
    pub emissive_exposure_weight: f32,
    /// Thin-surface diffuse transmission (translucency).
    pub diffuse_transmission: f32,
    /// Specular transmission / refraction.
    pub specular_transmission: f32,
    /// Thickness of the transmissive volume in metres.
    pub thickness: f32,
    /// Index of refraction.
    pub ior: f32,
    /// Average absorption distance through the transmissive volume.
    #[serde(
        default = "default_attenuation_distance",
        serialize_with = "serialize_attenuation_distance",
        deserialize_with = "deserialize_attenuation_distance"
    )]
    pub attenuation_distance: f32,
    /// Resulting color after travelling `attenuation_distance`.
    pub attenuation_color: [f32; 3],
    /// Strength of the clearcoat layer.
    pub clearcoat: f32,
    /// Roughness of the clearcoat layer.
    pub clearcoat_perceptual_roughness: f32,
    /// Strength of anisotropy in tangent space.
    pub anisotropy_strength: f32,
    /// Optional curated construction-material link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_ref: Option<AssetId>,

    // --- Transparency ---
    pub alpha_mode: MaterialAlphaMode,
    /// Threshold used when `alpha_mode == Mask`.
    pub alpha_cutoff: f32,

    // --- Textures ---
    pub base_color_texture: Option<TextureRef>,
    pub normal_map_texture: Option<TextureRef>,
    pub metallic_roughness_texture: Option<TextureRef>,
    pub emissive_texture: Option<TextureRef>,
    pub occlusion_texture: Option<TextureRef>,

    // --- UV tiling / transform ---
    /// Multiply UV coords by this scale (creates tiling).  `[1,1]` = no tiling.
    pub uv_scale: [f32; 2],
    /// Additive UV offset after scaling/rotation.
    #[serde(default)]
    pub uv_offset: [f32; 2],
    /// Additional UV rotation in radians.
    pub uv_rotation: f32,
    /// Flip sampled texture coordinates around the U/V axes.
    #[serde(default)]
    pub uv_flip: [bool; 2],
    #[serde(default)]
    pub texture_projection: TextureProjection,
    #[serde(default = "default_mapping_blend_sharpness")]
    pub texture_blend_sharpness: f32,
    /// Anisotropy direction in radians relative to the mesh tangent.
    pub anisotropy_rotation: f32,

    // --- Double-sided rendering ---
    pub double_sided: bool,
    /// Ignore lighting and render as pure base color/emissive.
    pub unlit: bool,
    /// Whether this material participates in scene fog.
    pub fog_enabled: bool,
    /// Bias applied to material depth to help with overlays and z-fighting.
    pub depth_bias: f32,
}

impl Default for MaterialDef {
    fn default() -> Self {
        Self {
            id: uuid_v4(),
            name: "New Material".to_string(),
            base_color: [0.78, 0.82, 0.88, 1.0],
            perceptual_roughness: 0.85,
            metallic: 0.0,
            reflectance: 0.5,
            specular_tint: [1.0, 1.0, 1.0],
            emissive: [0.0, 0.0, 0.0],
            emissive_exposure_weight: 1.0,
            diffuse_transmission: 0.0,
            specular_transmission: 0.0,
            thickness: 0.0,
            ior: 1.5,
            attenuation_distance: f32::INFINITY,
            attenuation_color: [1.0, 1.0, 1.0],
            clearcoat: 0.0,
            clearcoat_perceptual_roughness: 0.5,
            anisotropy_strength: 0.0,
            spec_ref: None,
            alpha_mode: MaterialAlphaMode::Opaque,
            alpha_cutoff: 0.5,
            base_color_texture: None,
            normal_map_texture: None,
            metallic_roughness_texture: None,
            emissive_texture: None,
            occlusion_texture: None,
            uv_scale: [1.0, 1.0],
            uv_offset: [0.0, 0.0],
            uv_rotation: 0.0,
            uv_flip: [false, false],
            texture_projection: TextureProjection::Uv,
            texture_blend_sharpness: default_mapping_blend_sharpness(),
            anisotropy_rotation: 0.0,
            double_sided: false,
            unlit: false,
            fog_enabled: true,
            depth_bias: 0.0,
        }
    }
}

impl MaterialDef {
    pub fn asset_id(&self) -> AssetId {
        material_def_asset_id(&self.id)
    }

    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Default::default()
        }
    }

    pub fn texture_mapping(&self) -> TextureMapping {
        TextureMapping {
            projection: self.texture_projection,
            scale: Vec3::new(self.uv_scale[0], self.uv_scale[1], 1.0),
            offset: Vec3::new(self.uv_offset[0], self.uv_offset[1], 0.0),
            rotation: self.uv_rotation,
            blend_sharpness: self.texture_blend_sharpness,
            flip_u: self.uv_flip[0],
            flip_v: self.uv_flip[1],
        }
    }

    pub fn set_texture_mapping(&mut self, mapping: TextureMapping) {
        self.texture_projection = mapping.projection;
        self.uv_scale = [mapping.scale.x, mapping.scale.y];
        self.uv_offset = [mapping.offset.x, mapping.offset.y];
        self.uv_rotation = mapping.rotation;
        self.uv_flip = [mapping.flip_u, mapping.flip_v];
        self.texture_blend_sharpness = mapping.blend_sharpness;
    }

    pub fn with_texture_mapping(&self, mapping: TextureMapping) -> Self {
        let mut next = self.clone();
        next.set_texture_mapping(mapping);
        next
    }

    /// Build a Bevy `StandardMaterial` from this definition.
    ///
    /// `images` is required so that embedded textures can be decoded and
    /// inserted directly into the asset store without going through the file
    /// system.
    pub fn to_standard_material(
        &self,
        asset_server: &AssetServer,
        images: &mut Assets<Image>,
        texture_registry: Option<&TextureRegistry>,
        mut texture_cache: Option<&mut TextureCache>,
    ) -> StandardMaterial {
        let [r, g, b, a] = self.base_color;
        let [sr, sg, sb] = self.specular_tint;
        let [er, eg, eb] = self.emissive;
        let [ar, ag, ab] = self.attenuation_color;

        let uv_transform = if self.texture_projection == TextureProjection::Uv
            && (self.uv_scale != [1.0f32, 1.0f32]
                || self.uv_offset != [0.0f32, 0.0f32]
                || self.uv_rotation != 0.0
                || self.uv_flip != [false, false])
        {
            let scale = Vec2::new(
                if self.uv_flip[0] {
                    -self.uv_scale[0]
                } else {
                    self.uv_scale[0]
                },
                if self.uv_flip[1] {
                    -self.uv_scale[1]
                } else {
                    self.uv_scale[1]
                },
            );
            let translation = Vec2::new(
                self.uv_offset[0] + if self.uv_flip[0] { 1.0 } else { 0.0 },
                self.uv_offset[1] + if self.uv_flip[1] { 1.0 } else { 0.0 },
            );
            Affine2::from_scale_angle_translation(scale, self.uv_rotation, translation)
        } else {
            Affine2::IDENTITY
        };

        StandardMaterial {
            base_color: Color::srgba(r, g, b, a),
            base_color_texture: load_material_texture(
                self.base_color_texture.as_ref(),
                TextureChannelIntent::BaseColor,
                asset_server,
                images,
                texture_registry,
                &mut texture_cache,
            ),
            emissive: LinearRgba::new(er, eg, eb, self.emissive_exposure_weight),
            emissive_texture: load_material_texture(
                self.emissive_texture.as_ref(),
                TextureChannelIntent::Emissive,
                asset_server,
                images,
                texture_registry,
                &mut texture_cache,
            ),
            perceptual_roughness: self.perceptual_roughness,
            metallic: self.metallic,
            metallic_roughness_texture: load_material_texture(
                self.metallic_roughness_texture.as_ref(),
                TextureChannelIntent::MetallicRoughness,
                asset_server,
                images,
                texture_registry,
                &mut texture_cache,
            ),
            reflectance: self.reflectance,
            specular_tint: Color::srgb(sr, sg, sb),
            normal_map_texture: load_material_texture(
                self.normal_map_texture.as_ref(),
                TextureChannelIntent::Normal,
                asset_server,
                images,
                texture_registry,
                &mut texture_cache,
            ),
            occlusion_texture: load_material_texture(
                self.occlusion_texture.as_ref(),
                TextureChannelIntent::Occlusion,
                asset_server,
                images,
                texture_registry,
                &mut texture_cache,
            ),
            diffuse_transmission: self.diffuse_transmission,
            specular_transmission: self.specular_transmission,
            thickness: self.thickness,
            ior: self.ior,
            attenuation_distance: self.attenuation_distance,
            attenuation_color: Color::srgb(ar, ag, ab),
            clearcoat: self.clearcoat,
            clearcoat_perceptual_roughness: self.clearcoat_perceptual_roughness,
            anisotropy_strength: self.anisotropy_strength,
            anisotropy_rotation: self.anisotropy_rotation,
            alpha_mode: self.alpha_mode.to_bevy(self.alpha_cutoff),
            // Render double-sided. Talos3D meshes are commonly open surfaces
            // (triangle_mesh roofs, planes), and the default primitive material is
            // already double-sided (cull_mode None) — so an *applied* material
            // must be too, otherwise a roof sheet vanishes when viewed from its
            // back side (single-winding open surface + back-face culling). Closed
            // solids are unaffected (their interior faces are self-occluded).
            // `double_sided: true` also flips back-face normals so both sides are
            // lit correctly rather than appearing dark from one side.
            double_sided: true,
            cull_mode: None,
            unlit: self.unlit,
            fog_enabled: self.fog_enabled,
            depth_bias: self.depth_bias,
            uv_transform,
            ..default()
        }
    }

    /// Returns a compact summary string for UI display.
    pub fn summary(&self) -> String {
        let alpha = match self.alpha_mode {
            MaterialAlphaMode::Opaque => String::new(),
            MaterialAlphaMode::Blend => format!(", α={:.0}%", self.base_color[3] * 100.0),
            _ => format!(", {:?}", self.alpha_mode),
        };
        format!(
            "R={:.2} M={:.2}{}",
            self.perceptual_roughness, self.metallic, alpha
        )
    }
}

// ─── MaterialRegistry ─────────────────────────────────────────────────────────

/// Project-level catalogue of material definitions.  Serialisable so it is
/// saved with the project file.
#[derive(Resource, Debug, Clone, Serialize, Deserialize, Default)]
pub struct MaterialRegistry {
    /// Ordered by insertion time (BTreeMap gives stable JSON output).
    materials: BTreeMap<String, MaterialDef>,
    /// Iteration order (insertion order).
    order: Vec<String>,
    /// Change stamp for UI caches; see [`RegistryGeneration`].
    #[serde(skip)]
    generation: RegistryGeneration,
}

impl MaterialRegistry {
    // --- Read access ---

    /// Current change stamp. Differs from the stamp of any prior observation
    /// if the registry could have changed since.
    pub fn generation(&self) -> RegistryGeneration {
        self.generation
    }

    pub fn get(&self, id: &str) -> Option<&MaterialDef> {
        self.materials.get(id)
    }

    /// Mutable material access. Conservatively bumps the change stamp because
    /// the caller may edit the material through the returned reference.
    pub fn get_mut(&mut self, id: &str) -> Option<&mut MaterialDef> {
        self.generation.bump();
        self.materials.get_mut(id)
    }

    /// All materials in insertion order.
    pub fn all(&self) -> impl Iterator<Item = &MaterialDef> {
        self.order.iter().filter_map(|id| self.materials.get(id))
    }

    pub fn count(&self) -> usize {
        self.materials.len()
    }

    pub fn contains(&self, id: &str) -> bool {
        self.materials.contains_key(id)
    }

    // --- Write access ---

    /// Insert or replace a material definition.  Returns the id.
    pub fn upsert(&mut self, def: MaterialDef) -> String {
        let id = def.id.clone();
        if !self.materials.contains_key(&id) {
            self.order.push(id.clone());
        }
        self.materials.insert(id.clone(), def);
        self.generation.bump();
        id
    }

    /// Create a new material with a generated id.  Returns the new definition.
    pub fn create(&mut self, name: impl Into<String>) -> &MaterialDef {
        let def = MaterialDef::new(name);
        let id = def.id.clone();
        self.upsert(def);
        self.materials.get(&id).unwrap()
    }

    /// Remove a material by id.  Returns the removed definition if it existed.
    pub fn remove(&mut self, id: &str) -> Option<MaterialDef> {
        if let Some(def) = self.materials.remove(id) {
            self.order.retain(|i| i != id);
            self.generation.bump();
            Some(def)
        } else {
            None
        }
    }

    /// Generate a unique name like "Material 1", "Material 2", …
    pub fn generate_unique_name(&self) -> String {
        for i in 1.. {
            let candidate = format!("Material {i}");
            if !self.materials.values().any(|m| m.name == candidate) {
                return candidate;
            }
        }
        unreachable!()
    }
}

impl MaterialDef {
    /// Whether any texture slot is set. Texture references are file, bundle or
    /// byte based and cannot travel as portable data.
    pub fn has_textures(&self) -> bool {
        [
            &self.base_color_texture,
            &self.normal_map_texture,
            &self.metallic_roughness_texture,
            &self.emissive_texture,
            &self.occlusion_texture,
        ]
        .iter()
        .any(|t| t.is_some())
    }

    /// Pure checks for a parameter/procedural material delivered as data.
    pub fn validate_portable(&self) -> Result<(), String> {
        if self.id.trim().is_empty() || self.name.trim().is_empty() {
            return Err("Material id and name must be non-empty".into());
        }
        if self.has_textures() {
            return Err("Textured materials are not portable; only parameter/procedural materials can be delivered as data".into());
        }
        let unit = |v: f32| v.is_finite() && (0.0..=1.0).contains(&v);
        let scalars = [
            self.perceptual_roughness,
            self.metallic,
            self.reflectance,
            self.diffuse_transmission,
            self.specular_transmission,
            self.clearcoat,
            self.clearcoat_perceptual_roughness,
            self.alpha_cutoff,
        ];
        if !scalars.into_iter().all(unit) || self.base_color.iter().any(|c| !c.is_finite()) {
            return Err("Material scalar parameters must be finite and within [0, 1]".into());
        }
        let finite = self
            .specular_tint
            .iter()
            .chain(&self.emissive)
            .chain(&self.attenuation_color)
            .chain(&self.uv_scale)
            .chain(&self.uv_offset)
            .chain([
                &self.thickness,
                &self.ior,
                &self.anisotropy_strength,
                &self.anisotropy_rotation,
                &self.uv_rotation,
                &self.depth_bias,
                &self.emissive_exposure_weight,
                &self.texture_blend_sharpness,
            ])
            .all(|v| v.is_finite());
        if !finite || self.attenuation_distance.is_nan() || self.ior < 1.0 {
            return Err("Material parameters must be finite and ior at least 1".into());
        }
        Ok(())
    }
}

pub fn material_texture_asset_ids(
    material: &MaterialDef,
) -> std::collections::BTreeSet<TextureAssetId> {
    [
        material.base_color_texture.as_ref(),
        material.normal_map_texture.as_ref(),
        material.metallic_roughness_texture.as_ref(),
        material.emissive_texture.as_ref(),
        material.occlusion_texture.as_ref(),
    ]
    .into_iter()
    .flatten()
    .filter_map(|texture| match texture {
        TextureRef::TextureAsset { id } => Some(id.clone()),
        TextureRef::Embedded { .. } | TextureRef::AssetPath { .. } => None,
    })
    .collect()
}

pub fn normalize_material_textures(material: &mut MaterialDef, registry: &mut TextureRegistry) {
    fn normalize_slot(
        slot: &mut Option<TextureRef>,
        registry: &mut TextureRegistry,
        color_space: TextureColorSpace,
        intent: TextureChannelIntent,
    ) {
        let Some(texture) = slot.take() else {
            return;
        };
        *slot = Some(match texture {
            TextureRef::TextureAsset { id } => TextureRef::TextureAsset { id },
            TextureRef::AssetPath { path } => TextureRef::AssetPath { path },
            TextureRef::Embedded { data, mime } => TextureRef::TextureAsset {
                id: registry.intern_embedded(data, mime, color_space, intent),
            },
        });
    }

    normalize_slot(
        &mut material.base_color_texture,
        registry,
        TextureColorSpace::Srgb,
        TextureChannelIntent::BaseColor,
    );
    normalize_slot(
        &mut material.normal_map_texture,
        registry,
        TextureColorSpace::Data,
        TextureChannelIntent::Normal,
    );
    normalize_slot(
        &mut material.metallic_roughness_texture,
        registry,
        TextureColorSpace::Data,
        TextureChannelIntent::MetallicRoughness,
    );
    normalize_slot(
        &mut material.emissive_texture,
        registry,
        TextureColorSpace::Srgb,
        TextureChannelIntent::Emissive,
    );
    normalize_slot(
        &mut material.occlusion_texture,
        registry,
        TextureColorSpace::Data,
        TextureChannelIntent::Occlusion,
    );
}

// ─── MaterialAssignment component ────────────────────────────────────────────

pub fn material_def_asset_id(material_id: &str) -> AssetId {
    AssetId::new(format!("{MATERIAL_DEF_KIND}/{material_id}"))
}

pub fn material_id_from_asset_id(asset_id: &AssetId) -> Option<&str> {
    asset_id
        .as_str()
        .strip_prefix(concat!("material_def.v1", "/"))
}

#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MaterialBinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec: Option<AssetId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render: Option<AssetId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mapping: Option<TextureMapping>,
}

impl MaterialBinding {
    pub fn render_only(material_id: impl AsRef<str>) -> Self {
        Self {
            spec: None,
            render: Some(material_def_asset_id(material_id.as_ref())),
            mapping: None,
        }
    }

    pub fn render_material_id(&self, specs: Option<&MaterialSpecRegistry>) -> Option<String> {
        if let Some(render) = &self.render {
            return material_id_from_asset_id(render).map(str::to_string);
        }
        let spec_id = self.spec.as_ref()?;
        let spec = specs?.get(spec_id)?;
        spec.body
            .default_rendering_hint
            .as_ref()
            .and_then(material_id_from_asset_id)
            .map(str::to_string)
    }

    pub fn explicit_render_material_id(&self) -> Option<String> {
        self.render
            .as_ref()
            .and_then(material_id_from_asset_id)
            .map(str::to_string)
    }

    pub fn texture_mapping_override(&self) -> Option<TextureMapping> {
        self.mapping
    }

    pub fn contains_explicit_render_material_id(&self, material_id: &str) -> bool {
        self.render
            .as_ref()
            .and_then(material_id_from_asset_id)
            .map(|candidate| candidate == material_id)
            .unwrap_or(false)
    }

    pub fn without_explicit_render_material_id(&self, material_id: &str) -> Option<Self> {
        let mut next = self.clone();
        if next.contains_explicit_render_material_id(material_id) {
            next.render = None;
        }
        if next.spec.is_none() && next.render.is_none() {
            None
        } else {
            Some(next)
        }
    }

    pub fn is_empty(&self) -> bool {
        self.spec.is_none() && self.render.is_none()
    }
}

#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MaterialLayer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness_mm: Option<f32>,
    #[serde(default)]
    pub binding: MaterialBinding,
}

#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MaterialLayerSet {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<MaterialLayer>,
}

/// ECS component carrying authored render/material semantics for an entity.
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MaterialAssignment {
    Single(MaterialBinding),
    LayerSet(MaterialLayerSet),
}

impl MaterialAssignment {
    pub fn new(material_id: impl Into<String>) -> Self {
        Self::Single(MaterialBinding::render_only(material_id.into()))
    }

    pub fn render_material_id(&self, specs: Option<&MaterialSpecRegistry>) -> Option<String> {
        match self {
            Self::Single(binding) => binding.render_material_id(specs),
            Self::LayerSet(layer_set) => layer_set
                .layers
                .iter()
                .find_map(|layer| layer.binding.render_material_id(specs)),
        }
    }

    pub fn texture_mapping_override(&self) -> Option<TextureMapping> {
        match self {
            Self::Single(binding) => binding.texture_mapping_override(),
            Self::LayerSet(layer_set) => layer_set
                .layers
                .iter()
                .find_map(|layer| layer.binding.texture_mapping_override()),
        }
    }

    pub fn set_texture_mapping_override(&mut self, mapping: TextureMapping) -> Result<(), String> {
        match self {
            Self::Single(binding) => {
                binding.mapping = Some(mapping);
                Ok(())
            }
            Self::LayerSet(layer_set) => {
                let Some(layer) = layer_set
                    .layers
                    .iter_mut()
                    .find(|layer| !layer.binding.is_empty())
                else {
                    return Err(
                        "layer-set assignment has no material binding to carry a mapping override"
                            .to_string(),
                    );
                };
                layer.binding.mapping = Some(mapping);
                Ok(())
            }
        }
    }

    pub fn clear_texture_mapping_override(&mut self) {
        match self {
            Self::Single(binding) => {
                binding.mapping = None;
            }
            Self::LayerSet(layer_set) => {
                for layer in &mut layer_set.layers {
                    layer.binding.mapping = None;
                }
            }
        }
    }

    pub fn contains_explicit_render_material_id(&self, material_id: &str) -> bool {
        match self {
            Self::Single(binding) => binding.contains_explicit_render_material_id(material_id),
            Self::LayerSet(layer_set) => layer_set.layers.iter().any(|layer| {
                layer
                    .binding
                    .contains_explicit_render_material_id(material_id)
            }),
        }
    }

    pub fn explicit_render_material_ids(&self) -> Vec<String> {
        match self {
            Self::Single(binding) => binding.explicit_render_material_id().into_iter().collect(),
            Self::LayerSet(layer_set) => layer_set
                .layers
                .iter()
                .filter_map(|layer| layer.binding.explicit_render_material_id())
                .collect(),
        }
    }

    pub fn referenced_spec_ids(&self) -> Vec<AssetId> {
        match self {
            Self::Single(binding) => binding.spec.iter().cloned().collect(),
            Self::LayerSet(layer_set) => layer_set
                .layers
                .iter()
                .filter_map(|layer| layer.binding.spec.clone())
                .collect(),
        }
    }

    pub fn without_explicit_render_material_id(&self, material_id: &str) -> Option<Self> {
        match self {
            Self::Single(binding) => binding
                .without_explicit_render_material_id(material_id)
                .map(Self::Single),
            Self::LayerSet(layer_set) => {
                let layers = layer_set
                    .layers
                    .iter()
                    .filter_map(|layer| {
                        layer
                            .binding
                            .without_explicit_render_material_id(material_id)
                            .map(|binding| MaterialLayer {
                                name: layer.name.clone(),
                                thickness_mm: layer.thickness_mm,
                                binding,
                            })
                    })
                    .collect::<Vec<_>>();
                if layers.is_empty() {
                    None
                } else {
                    Some(Self::LayerSet(MaterialLayerSet { layers }))
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Self::Single(binding) => binding.is_empty(),
            Self::LayerSet(layer_set) => {
                layer_set.layers.is_empty()
                    || layer_set
                        .layers
                        .iter()
                        .all(|layer| layer.binding.is_empty())
            }
        }
    }
}

pub fn material_assignment_from_value(value: &Value) -> Option<MaterialAssignment> {
    if value.is_null() {
        return None;
    }
    serde_json::from_value::<MaterialAssignment>(value.clone())
        .ok()
        .or_else(|| {
            value
                .get("material_id")
                .and_then(Value::as_str)
                .map(MaterialAssignment::new)
        })
}

pub fn material_assignment_option_from_value(
    value: &Value,
) -> Result<Option<MaterialAssignment>, String> {
    if value.is_null() {
        return Ok(None);
    }
    if let Some(material_id) = value.as_str() {
        let material_id = material_id.trim();
        return if material_id.is_empty() {
            Ok(None)
        } else {
            Ok(Some(MaterialAssignment::new(material_id)))
        };
    }
    material_assignment_from_value(value)
        .map(Some)
        .ok_or_else(|| {
            "Expected a material assignment object, material id string, or null".to_string()
        })
}

pub fn material_assignment_to_value(assignment: &MaterialAssignment) -> Value {
    serde_json::to_value(assignment).unwrap_or(Value::Null)
}

pub fn material_assignment_display_id(assignment: Option<&MaterialAssignment>) -> Option<String> {
    assignment.and_then(|assignment| assignment.render_material_id(None))
}

/// Keep an occurrence's authored binding and its derived ECS material together.
/// Clearing an occurrence override restores its Definition's inherited material.
/// Other authored entity types retain their existing component capture behavior.
pub(crate) fn set_authored_material_assignment(
    world: &mut World,
    entity: Entity,
    assignment: Option<MaterialAssignment>,
) {
    use crate::plugins::modeling::occurrence::OccurrenceIdentity;
    let inherited = world
        .get::<OccurrenceIdentity>(entity)
        .and_then(|identity| {
            world
                .try_definitions()
                .and_then(|r| r.effective_definition(&identity.definition_id).ok())
                .and_then(|d| {
                    crate::plugins::modeling::occurrence::resolve_occurrence_material_assignment(
                        &d, None,
                    )
                })
        });
    let is_occurrence = if let Some(mut identity) = world.get_mut::<OccurrenceIdentity>(entity) {
        identity.material_override = assignment.clone();
        true
    } else {
        false
    };
    let effective = if is_occurrence {
        assignment.or(inherited)
    } else {
        assignment
    };
    match effective {
        Some(assignment) => {
            world.entity_mut(entity).insert(assignment);
        }
        None => {
            world.entity_mut(entity).remove::<MaterialAssignment>();
        }
    }
}

/// Material history retains only bindings and never rebuilds geometry.
/// UI and MCP use the same validated, atomic batch and history command.
struct MaterialAssignmentCommand {
    changes: Vec<(
        crate::plugins::identity::ElementId,
        Option<MaterialAssignment>,
        Option<MaterialAssignment>,
    )>,
}

impl crate::plugins::history::EditorCommand for MaterialAssignmentCommand {
    fn label(&self) -> &'static str {
        "Assign material"
    }
    fn apply(&mut self, world: &mut World) {
        self.restore(world, false);
    }
    fn undo(&mut self, world: &mut World) {
        self.restore(world, true);
    }
}

impl MaterialAssignmentCommand {
    fn restore(&self, world: &mut World, before: bool) {
        let entities: std::collections::HashMap<_, _> = world
            .query::<(Entity, &crate::plugins::identity::ElementId)>()
            .iter(world)
            .map(|(entity, id)| (*id, entity))
            .collect();
        for (id, old, new) in &self.changes {
            if let Some(entity) = entities.get(id) {
                set_authored_material_assignment(
                    world,
                    *entity,
                    if before { old } else { new }.clone(),
                );
            }
        }
    }
}

pub(crate) fn edit_material_assignments(
    world: &mut World,
    updates: Vec<(Entity, Option<MaterialAssignment>)>,
) -> Result<(), String> {
    use crate::capability_registry::CapabilityRegistry;
    use crate::plugins::{
        history::PendingCommandQueue, identity::ElementId, modeling::occurrence::OccurrenceIdentity,
    };
    let mut changes = Vec::new();
    let mut seen = std::collections::HashSet::new();
    // Validate every target before accepting any part of a batch.
    for (entity, assignment) in updates {
        if let Some(assignment) = &assignment {
            validate_material_assignment(world, assignment)?;
        }
        let entity_ref = world
            .get_entity(entity)
            .map_err(|_| "Material target no longer exists")?;
        let id = *entity_ref
            .get::<ElementId>()
            .ok_or("Material target is not authored")?;
        if !seen.insert(id) {
            return Err(format!("Duplicate material target {}", id.0));
        }
        if crate::plugins::object_locks::entity_locked(world, entity) {
            return Err(format!("Entity {} is locked", id.0));
        }
        if world
            .resource::<CapabilityRegistry>()
            .capture_edit_snapshot(&entity_ref, world)
            .is_none()
        {
            return Err(format!(
                "Entity {} has no persistent authored snapshot",
                id.0
            ));
        }
        let before = entity_ref
            .get::<OccurrenceIdentity>()
            .map(|identity| identity.material_override.clone())
            .unwrap_or_else(|| entity_ref.get::<MaterialAssignment>().cloned());
        if before != assignment {
            changes.push((id, before, assignment));
        }
    }
    if !changes.is_empty() {
        world
            .resource_mut::<PendingCommandQueue>()
            .push_command(Box::new(MaterialAssignmentCommand { changes }));
        crate::plugins::history::apply_pending_history_commands(world);
    }
    Ok(())
}

// ─── Bevy material handles cache ─────────────────────────────────────────────

/// Maps `material_id + effective texture mapping → Handle<StandardMaterial>`.
/// Populated lazily when materials are applied to entities.
#[derive(Resource, Default)]
pub struct MaterialHandleCache(pub BTreeMap<String, Handle<StandardMaterial>>);

fn material_handle_cache_key(material_id: &str, mapping: Option<TextureMapping>) -> String {
    let Some(mapping) = mapping else {
        return material_id.to_string();
    };
    format!(
        "{material_id}|mapping={}",
        serde_json::to_string(&mapping).unwrap_or_else(|_| "invalid".to_string())
    )
}

fn material_id_from_handle_cache_key(key: &str) -> &str {
    key.split_once("|mapping=")
        .map(|(material_id, _)| material_id)
        .unwrap_or(key)
}

// ─── Plugin ───────────────────────────────────────────────────────────────────

pub struct MaterialPlugin;

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum MaterialSyncSet {
    ApplyAssignments,
}

impl Plugin for MaterialPlugin {
    fn build(&self, app: &mut App) {
        use crate::plugins::command_registry::{
            CommandCategory, CommandDescriptor, CommandRegistryAppExt,
        };

        app.init_resource::<MaterialRegistry>()
            .init_resource::<TextureRegistry>()
            .init_resource::<TextureCache>()
            .init_resource::<MaterialHandleCache>()
            .add_systems(Startup, seed_builtin_materials)
            .add_systems(
                Update,
                (
                    rebuild_changed_material_handles,
                    apply_material_assignments,
                    revert_removed_material_assignments,
                )
                    .chain()
                    .in_set(MaterialSyncSet::ApplyAssignments)
                    .after(crate::plugins::modeling::mesh_generation::MeshGenerationSet::Generate),
            )
            .register_command(
                CommandDescriptor {
                    id: "materials.apply_to_selection".to_string(),
                    label: "Apply Material".to_string(),
                    description: "Apply a material to all selected entities".to_string(),
                    category: CommandCategory::Edit,
                    parameters: Some(serde_json::json!({
                        "type": "object",
                        "properties": {
                            "material_id": { "type": "string" }
                        },
                        "required": ["material_id"]
                    })),
                    default_shortcut: None,
                    icon: None,
                    hint: Some("Apply the chosen material to selected entities".to_string()),
                    requires_selection: true,
                    show_in_menu: false,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some("materials".to_string()),
                },
                execute_apply_material_to_selection,
            )
            .register_command(
                CommandDescriptor {
                    id: "materials.set_assignment_on_selection".to_string(),
                    label: "Set Material Assignment".to_string(),
                    description: "Apply a typed material assignment to all selected entities"
                        .to_string(),
                    category: CommandCategory::Edit,
                    parameters: Some(serde_json::json!({
                        "type": "object",
                        "properties": {
                            "assignment": { "type": "object" }
                        },
                        "required": ["assignment"]
                    })),
                    default_shortcut: None,
                    icon: None,
                    hint: Some("Apply a single-material or layered assignment".to_string()),
                    requires_selection: true,
                    show_in_menu: false,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some("materials".to_string()),
                },
                execute_set_material_assignment_to_selection,
            )
            .register_command(
                CommandDescriptor {
                    id: "materials.clear_assignment_on_selection".to_string(),
                    label: "Clear Material Assignment".to_string(),
                    description: "Remove material assignments from all selected entities"
                        .to_string(),
                    category: CommandCategory::Edit,
                    parameters: None,
                    default_shortcut: None,
                    icon: None,
                    hint: Some("Clear layered or single material assignments".to_string()),
                    requires_selection: true,
                    show_in_menu: false,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some("materials".to_string()),
                },
                execute_clear_material_assignment_on_selection,
            )
            .register_toggle_command(
                CommandDescriptor {
                    id: "materials.toggle_browser".to_string(),
                    label: "Materials".to_string(),
                    description: "Show or hide the Materials browser".to_string(),
                    category: CommandCategory::View,
                    parameters: None,
                    default_shortcut: Some("Ctrl/Cmd+Shift+M".to_string()),
                    icon: Some("icon.materials".to_string()),
                    hint: Some("Browse and edit project materials".to_string()),
                    requires_selection: false,
                    show_in_menu: true,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some("materials".to_string()),
                },
                execute_toggle_materials_browser,
                materials_browser_shown,
            );
    }
}

pub fn ensure_builtin_materials(registry: &mut MaterialRegistry) {
    registry.upsert(MaterialDef {
        id: BUILTIN_MATERIAL_BLUE_TINT_GLAZING_80.to_string(),
        name: "Blue Tint Glazing 80%".to_string(),
        base_color: [0.70, 0.84, 1.0, 0.8],
        perceptual_roughness: 0.08,
        metallic: 0.0,
        reflectance: 0.18,
        specular_tint: [0.88, 0.94, 1.0],
        emissive: [0.0, 0.0, 0.0],
        emissive_exposure_weight: 1.0,
        diffuse_transmission: 0.0,
        specular_transmission: 0.85,
        thickness: 0.024,
        ior: 1.52,
        attenuation_distance: 0.5,
        attenuation_color: [0.72, 0.88, 1.0],
        clearcoat: 0.0,
        clearcoat_perceptual_roughness: 0.03,
        anisotropy_strength: 0.0,
        spec_ref: None,
        alpha_mode: MaterialAlphaMode::Blend,
        alpha_cutoff: 0.5,
        base_color_texture: None,
        normal_map_texture: None,
        metallic_roughness_texture: None,
        emissive_texture: None,
        occlusion_texture: None,
        uv_scale: [1.0, 1.0],
        uv_offset: [0.0, 0.0],
        uv_rotation: 0.0,
        uv_flip: [false, false],
        texture_projection: TextureProjection::Uv,
        texture_blend_sharpness: default_mapping_blend_sharpness(),
        anisotropy_rotation: 0.0,
        double_sided: true,
        unlit: false,
        fog_enabled: true,
        depth_bias: 0.0,
    });

    registry.upsert(MaterialDef {
        id: BUILTIN_MATERIAL_WINDOW_WHITE_FRAME.to_string(),
        name: "Window White Painted Frame".to_string(),
        base_color: [0.96, 0.965, 0.94, 1.0],
        perceptual_roughness: 0.36,
        metallic: 0.0,
        reflectance: 0.58,
        specular_tint: [1.0, 0.98, 0.94],
        emissive: [0.0, 0.0, 0.0],
        emissive_exposure_weight: 1.0,
        diffuse_transmission: 0.0,
        specular_transmission: 0.0,
        thickness: 0.0,
        ior: 1.45,
        attenuation_distance: f32::INFINITY,
        attenuation_color: [1.0, 1.0, 1.0],
        clearcoat: 0.18,
        clearcoat_perceptual_roughness: 0.18,
        anisotropy_strength: 0.0,
        spec_ref: None,
        alpha_mode: MaterialAlphaMode::Opaque,
        alpha_cutoff: 0.5,
        base_color_texture: None,
        normal_map_texture: None,
        metallic_roughness_texture: None,
        emissive_texture: None,
        occlusion_texture: None,
        uv_scale: [1.0, 1.0],
        uv_offset: [0.0, 0.0],
        uv_rotation: 0.0,
        uv_flip: [false, false],
        texture_projection: TextureProjection::Uv,
        texture_blend_sharpness: default_mapping_blend_sharpness(),
        anisotropy_rotation: 0.0,
        double_sided: false,
        unlit: false,
        fog_enabled: true,
        depth_bias: 0.0,
    });

    registry.upsert(MaterialDef {
        id: BUILTIN_MATERIAL_WINDOW_DARK_GASKET.to_string(),
        name: "Window Dark Rubber Gasket".to_string(),
        base_color: [0.035, 0.038, 0.036, 1.0],
        perceptual_roughness: 0.74,
        metallic: 0.0,
        reflectance: 0.08,
        specular_tint: [0.9, 0.9, 0.9],
        emissive: [0.0, 0.0, 0.0],
        emissive_exposure_weight: 1.0,
        diffuse_transmission: 0.0,
        specular_transmission: 0.0,
        thickness: 0.0,
        ior: 1.45,
        attenuation_distance: f32::INFINITY,
        attenuation_color: [1.0, 1.0, 1.0],
        clearcoat: 0.0,
        clearcoat_perceptual_roughness: 0.4,
        anisotropy_strength: 0.0,
        spec_ref: None,
        alpha_mode: MaterialAlphaMode::Opaque,
        alpha_cutoff: 0.5,
        base_color_texture: None,
        normal_map_texture: None,
        metallic_roughness_texture: None,
        emissive_texture: None,
        occlusion_texture: None,
        uv_scale: [1.0, 1.0],
        uv_offset: [0.0, 0.0],
        uv_rotation: 0.0,
        uv_flip: [false, false],
        texture_projection: TextureProjection::Uv,
        texture_blend_sharpness: default_mapping_blend_sharpness(),
        anisotropy_rotation: 0.0,
        double_sided: false,
        unlit: false,
        fog_enabled: true,
        depth_bias: 0.0,
    });

    registry.upsert(MaterialDef {
        id: BUILTIN_MATERIAL_WINDOW_HARDWARE_STEEL.to_string(),
        name: "Window Brushed Steel Hardware".to_string(),
        base_color: [0.62, 0.64, 0.63, 1.0],
        perceptual_roughness: 0.28,
        metallic: 1.0,
        reflectance: 0.5,
        specular_tint: [0.95, 0.96, 0.95],
        emissive: [0.0, 0.0, 0.0],
        emissive_exposure_weight: 1.0,
        diffuse_transmission: 0.0,
        specular_transmission: 0.0,
        thickness: 0.0,
        ior: 1.45,
        attenuation_distance: f32::INFINITY,
        attenuation_color: [1.0, 1.0, 1.0],
        clearcoat: 0.12,
        clearcoat_perceptual_roughness: 0.22,
        anisotropy_strength: 0.35,
        spec_ref: None,
        alpha_mode: MaterialAlphaMode::Opaque,
        alpha_cutoff: 0.5,
        base_color_texture: None,
        normal_map_texture: None,
        metallic_roughness_texture: None,
        emissive_texture: None,
        occlusion_texture: None,
        uv_scale: [1.0, 1.0],
        uv_offset: [0.0, 0.0],
        uv_rotation: 0.0,
        uv_flip: [false, false],
        texture_projection: TextureProjection::Uv,
        texture_blend_sharpness: default_mapping_blend_sharpness(),
        anisotropy_rotation: 0.0,
        double_sided: false,
        unlit: false,
        fog_enabled: true,
        depth_bias: 0.0,
    });
}

// ─── Command handlers ─────────────────────────────────────────────────────────

fn execute_apply_material_to_selection(
    world: &mut World,
    params: &Value,
) -> Result<crate::plugins::command_registry::CommandResult, String> {
    let material_id = params["material_id"]
        .as_str()
        .ok_or("material_id is required")?
        .to_string();

    if !world.resource::<MaterialRegistry>().contains(&material_id) {
        return Err(format!("Material '{material_id}' not found"));
    }

    let selected_entities: Vec<Entity> = {
        let mut q = world.query_filtered::<Entity, With<crate::plugins::selection::Selected>>();
        q.iter(world).collect()
    };
    let count = selected_entities.len();
    edit_material_assignments(
        world,
        selected_entities
            .into_iter()
            .map(|entity| (entity, Some(MaterialAssignment::new(material_id.clone()))))
            .collect(),
    )?;
    Ok(crate::plugins::command_registry::CommandResult {
        output: Some(serde_json::json!({ "applied_to": count })),
        ..Default::default()
    })
}

fn execute_set_material_assignment_to_selection(
    world: &mut World,
    params: &Value,
) -> Result<crate::plugins::command_registry::CommandResult, String> {
    let assignment = params
        .get("assignment")
        .and_then(material_assignment_from_value)
        .ok_or("assignment is required")?;
    validate_material_assignment(world, &assignment)?;

    let selected_entities: Vec<Entity> = {
        let mut q = world.query_filtered::<Entity, With<crate::plugins::selection::Selected>>();
        q.iter(world).collect()
    };
    let count = selected_entities.len();
    edit_material_assignments(
        world,
        selected_entities
            .into_iter()
            .map(|entity| (entity, Some(assignment.clone())))
            .collect(),
    )?;
    Ok(crate::plugins::command_registry::CommandResult {
        output: Some(serde_json::json!({ "applied_to": count })),
        ..Default::default()
    })
}

fn execute_clear_material_assignment_on_selection(
    world: &mut World,
    _params: &Value,
) -> Result<crate::plugins::command_registry::CommandResult, String> {
    let selected_entities: Vec<Entity> = {
        let mut q = world.query_filtered::<Entity, With<crate::plugins::selection::Selected>>();
        q.iter(world).collect()
    };
    let count = selected_entities.len();
    edit_material_assignments(
        world,
        selected_entities
            .into_iter()
            .map(|entity| (entity, None))
            .collect(),
    )?;
    Ok(crate::plugins::command_registry::CommandResult {
        output: Some(serde_json::json!({ "cleared": count })),
        ..Default::default()
    })
}

pub fn validate_material_assignment(
    world: &World,
    assignment: &MaterialAssignment,
) -> Result<(), String> {
    if assignment.is_empty() {
        return Err("material assignment is empty; clear the assignment instead".to_string());
    }
    for material_id in assignment.explicit_render_material_ids() {
        if !world.resource::<MaterialRegistry>().contains(&material_id) {
            return Err(format!("Material '{material_id}' not found"));
        }
    }
    let spec_ids = assignment.referenced_spec_ids();
    if !spec_ids.is_empty() {
        let registry = world
            .get_resource::<MaterialSpecRegistry>()
            .ok_or_else(|| "MaterialSpecRegistry not installed".to_string())?;
        for spec_id in spec_ids {
            if registry.get(&spec_id).is_none() {
                return Err(format!("MaterialSpec '{}' not found", spec_id));
            }
        }
    }
    if let Some(mapping) = assignment.texture_mapping_override() {
        validate_texture_mapping(mapping)?;
    }
    Ok(())
}

pub fn validate_texture_mapping(mapping: TextureMapping) -> Result<(), String> {
    if !mapping.scale.x.is_finite()
        || !mapping.scale.y.is_finite()
        || !mapping.scale.z.is_finite()
        || mapping.scale.x == 0.0
        || mapping.scale.y == 0.0
    {
        return Err("texture mapping scale values must be finite and non-zero".to_string());
    }
    if !mapping.offset.x.is_finite()
        || !mapping.offset.y.is_finite()
        || !mapping.offset.z.is_finite()
        || !mapping.rotation.is_finite()
        || !mapping.blend_sharpness.is_finite()
    {
        return Err(
            "texture mapping offset, rotation, and blend_sharpness must be finite".to_string(),
        );
    }
    if mapping.blend_sharpness <= 0.0 {
        return Err("texture mapping blend_sharpness must be greater than zero".to_string());
    }
    Ok(())
}

fn execute_toggle_materials_browser(
    world: &mut World,
    params: &Value,
) -> Result<crate::plugins::command_registry::CommandResult, String> {
    let mut visible = None;
    if let Some(mut state) =
        world.get_resource_mut::<crate::plugins::material_browser::MaterialsWindowState>()
    {
        if let Some(visible) = params.get("visible").and_then(Value::as_bool) {
            state.visible = visible;
        } else {
            state.visible = !state.visible;
        }
        visible = Some(state.visible);
    }
    Ok(crate::plugins::command_registry::CommandResult {
        output: Some(serde_json::json!({ "visible": visible })),
        ..crate::plugins::command_registry::CommandResult::default()
    })
}

// ─── Systems ─────────────────────────────────────────────────────────────────

fn seed_builtin_materials(
    mut registry: ResMut<MaterialRegistry>,
    defaults: Option<Res<BuiltinMaterialDefaults>>,
) {
    ensure_builtin_materials(&mut registry);
    if let Some(defaults) = defaults {
        defaults.seed(&mut registry);
    }
}

/// When the registry changes, invalidate cached handles so they are rebuilt.
fn rebuild_changed_material_handles(
    registry: Res<MaterialRegistry>,
    texture_registry: Res<TextureRegistry>,
    spec_registry: Option<Res<MaterialSpecRegistry>>,
    mut cache: ResMut<MaterialHandleCache>,
    mut std_materials: ResMut<Assets<StandardMaterial>>,
    _images: ResMut<Assets<Image>>,
) {
    if !registry.is_changed()
        && !texture_registry.is_changed()
        && !spec_registry
            .as_ref()
            .is_some_and(|registry| registry.is_changed())
    {
        return;
    }
    // Remove handles for definitions that have changed or no longer exist.
    let ids_to_remove: Vec<String> = cache
        .0
        .keys()
        .filter(|key| !registry.contains(material_id_from_handle_cache_key(key)))
        .cloned()
        .collect();
    for id in ids_to_remove {
        if let Some(handle) = cache.0.remove(&id) {
            std_materials.remove(handle.id());
        }
    }
    // Invalidate (remove) existing handles so they are rebuilt fresh.
    // The apply system will recreate them when entities need them.
    let ids = registry.all().map(|m| m.id.clone()).collect::<Vec<_>>();
    let keys_to_remove = cache
        .0
        .keys()
        .filter(|key| {
            ids.iter()
                .any(|id| id == material_id_from_handle_cache_key(key))
        })
        .cloned()
        .collect::<Vec<_>>();
    for key in keys_to_remove {
        if let Some(handle) = cache.0.remove(&key) {
            std_materials.remove(handle.id());
        }
    }
}

/// Assign the correct `StandardMaterial` handle to every entity that carries a
/// `MaterialAssignment` and whose assignment has changed.
///
/// When the registry itself changes (e.g. a material colour is edited), ALL
/// entities with a `MaterialAssignment` must be re-patched, not just those
/// whose component changed — otherwise entities with an unchanged assignment
/// would keep a now-stale (or removed) handle.
fn apply_material_assignments(
    mut commands: Commands,
    registry: Res<MaterialRegistry>,
    texture_registry: Res<TextureRegistry>,
    mut texture_cache: ResMut<TextureCache>,
    spec_registry: Option<Res<MaterialSpecRegistry>>,
    mut cache: ResMut<MaterialHandleCache>,
    mut std_materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    asset_server: Res<AssetServer>,
    primitive_material: Option<Res<crate::plugins::modeling::mesh_generation::PrimitiveMaterial>>,
    changed_query: Query<
        (Entity, &MaterialAssignment),
        Or<(Changed<MaterialAssignment>, Added<Mesh3d>)>,
    >,
    all_query: Query<(Entity, &MaterialAssignment)>,
    surface_debug: Option<Res<crate::plugins::surface_debug::SurfaceDebugRender>>,
) {
    // The surface-debug pass owns every mesh material while it is active. Without
    // this guard a later registry change re-applies authored materials over the
    // debug colours, so finished surfaces silently revert while unfinished ones
    // stay flagged — the exact half-applied render that makes the debug view
    // untrustworthy. Leaving debug mode re-marks every assignment, so nothing is
    // lost by skipping here.
    if surface_debug.is_some_and(|mode| mode.enabled) {
        return;
    }

    // Choose the effective iterator: when the registry itself changed we must
    // visit every assigned entity; otherwise only those with a changed component.
    let registry_changed = registry.is_changed()
        || texture_registry.is_changed()
        || spec_registry
            .as_ref()
            .is_some_and(|spec_registry| spec_registry.is_changed());

    let iter: Box<dyn Iterator<Item = (Entity, &MaterialAssignment)>> = if registry_changed {
        Box::new(all_query.iter())
    } else {
        Box::new(changed_query.iter())
    };

    for (entity, assignment) in iter {
        let handle = assignment
            .render_material_id(spec_registry.as_deref())
            .and_then(|material_id| {
                let def = registry.get(&material_id)?;
                let mapping_override = assignment.texture_mapping_override();
                let cache_key = material_handle_cache_key(&material_id, mapping_override);
                let handle = cache
                    .0
                    .entry(cache_key)
                    .or_insert_with(|| {
                        let effective_def = mapping_override
                            .map(|mapping| def.with_texture_mapping(mapping))
                            .unwrap_or_else(|| def.clone());
                        std_materials.add(effective_def.to_standard_material(
                            &asset_server,
                            &mut images,
                            Some(&texture_registry),
                            Some(&mut texture_cache),
                        ))
                    })
                    .clone();
                Some(handle)
            })
            .or_else(|| {
                primitive_material
                    .as_ref()
                    .map(|material| material.0.clone())
            });
        commands.queue(move |world: &mut World| {
            if let (Some(handle), Ok(mut entity_mut)) =
                (handle.clone(), world.get_entity_mut(entity))
            {
                entity_mut.insert(MeshMaterial3d::<StandardMaterial>(handle));
            }
        });
    }
}

/// When a `MaterialAssignment` is removed, revert the entity to the default
/// primitive material.
fn revert_removed_material_assignments(
    mut commands: Commands,
    primitive_material: Option<Res<crate::plugins::modeling::mesh_generation::PrimitiveMaterial>>,
    mut removed: RemovedComponents<MaterialAssignment>,
) {
    let Some(prim_mat) = primitive_material else {
        return;
    };
    for entity in removed.read() {
        let handle = prim_mat.0.clone();
        commands.queue(move |world: &mut World| {
            if let Ok(mut entity_mut) = world.get_entity_mut(entity) {
                // A snapshot/recovery may remove then reassign in one frame.
                // The removal event must not overwrite the new authored finish.
                if !entity_mut.contains::<MaterialAssignment>() {
                    entity_mut.insert(MeshMaterial3d::<StandardMaterial>(handle));
                }
            }
        });
    }
}

// ─── UUID helper ─────────────────────────────────────────────────────────────

fn uuid_v4() -> String {
    use crate::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    // Simple pseudo-random id based on memory address + time.
    let ptr = uuid_v4 as *const () as usize;
    format!("mat-{:x}-{:x}", ptr ^ (nanos as usize), nanos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_mesh_material_is_replaced_by_authored_assignment_in_same_frame() {
        use crate::plugins::modeling::mesh_generation::MeshGenerationSet;
        #[derive(Component)]
        struct PendingMesh;
        fn attach_default(
            mut commands: Commands,
            q: Query<Entity, With<PendingMesh>>,
            mut assets: ResMut<Assets<StandardMaterial>>,
        ) {
            for e in &q {
                commands
                    .entity(e)
                    .insert(MeshMaterial3d(assets.add(StandardMaterial::default())))
                    .remove::<PendingMesh>();
            }
        }
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()));
        app.init_resource::<Assets<Image>>()
            .init_resource::<Assets<StandardMaterial>>();
        app.add_plugins(MaterialPlugin);
        app.add_systems(Update, attach_default.in_set(MeshGenerationSet::Generate));
        let mut finish = MaterialDef::new("Fixture finish");
        finish.id = "fixture.finish".into();
        finish.base_color = [0.01, 0.03, 0.09, 1.0];
        app.world_mut()
            .resource_mut::<MaterialRegistry>()
            .upsert(finish.clone());
        let e = app
            .world_mut()
            .spawn((PendingMesh, MaterialAssignment::new("fixture.finish")))
            .id();
        app.update();
        let handle = app
            .world()
            .get::<MeshMaterial3d<StandardMaterial>>(e)
            .unwrap()
            .0
            .clone();
        assert_eq!(
            app.world()
                .resource::<Assets<StandardMaterial>>()
                .get(&handle)
                .unwrap()
                .base_color,
            Color::srgba(0.01, 0.03, 0.09, 1.0)
        );
        let fallback = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        app.world_mut().insert_resource(
            crate::plugins::modeling::mesh_generation::PrimitiveMaterial(fallback),
        );
        app.world_mut().entity_mut(e).remove::<MaterialAssignment>();
        app.world_mut()
            .entity_mut(e)
            .insert(MaterialAssignment::new("fixture.finish"));
        app.update();
        // Meshes can be attached after the assignment was already synchronized
        // (cached geometry, document restore and preview construction).
        app.world_mut().entity_mut(e).insert((
            Mesh3d(Handle::default()),
            MeshMaterial3d(Handle::<StandardMaterial>::default()),
        ));
        for _ in 0..20 {
            app.update();
        }
        assert_eq!(
            app.world()
                .get::<MeshMaterial3d<StandardMaterial>>(e)
                .unwrap()
                .0,
            handle
        );
    }

    #[test]
    fn embedded_material_texture_tiles_beyond_unit_uvs() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()));
        let payload = TexturePayload::Embedded {
            // Small generated two-tone tile: exercise the actual PNG decode path.
            data: "iVBORw0KGgoAAAANSUhEUgAAABAAAACACAIAAACN9351AAAANElEQVR4nO3LMQEAIAzAsClGMV6Ghh58yZ850fwPN+phI0EQBEEQBEEQBEEQBEEQBEEQigdbnIqqnsP9nAAAAABJRU5ErkJggg==".into(),
            mime: "image/png".into(),
        };
        let mut images = Assets::<Image>::default();
        let handle = payload
            .load(app.world().resource::<AssetServer>(), &mut images)
            .unwrap();
        let image = images.get(&handle).unwrap();
        assert_eq!(image.width(), 16);
        assert_eq!(image.height(), 128);
        let bevy::image::ImageSampler::Descriptor(sampler) = &image.sampler else {
            panic!("material sampler must be explicit");
        };
        assert_eq!(
            sampler.address_mode_u,
            bevy::image::ImageAddressMode::Repeat
        );
        assert_eq!(
            sampler.address_mode_v,
            bevy::image::ImageAddressMode::Repeat
        );
        // The decoded texture carries its whole mip chain (16×128 → 1×1) so a
        // minified finish blends instead of aliasing.
        assert_eq!(image.texture_descriptor.mip_level_count, 8);
        assert_eq!(sampler.mipmap_filter, bevy::image::ImageFilterMode::Linear);
        assert!(sampler.anisotropy_clamp > 1);
    }

    #[test]
    fn selection_material_commands_update_authored_occurrence_binding() {
        use crate::plugins::{
            identity::ElementId,
            modeling::{definition::DefinitionId, occurrence::OccurrenceIdentity},
            selection::Selected,
        };
        let mut world = World::new();
        let mut capabilities = crate::capability_registry::CapabilityRegistry::default();
        capabilities.register_factory(crate::plugins::modeling::occurrence::OccurrenceFactory);
        world.insert_resource(capabilities);
        world.init_resource::<crate::plugins::history::History>();
        world.init_resource::<crate::plugins::history::PendingCommandQueue>();
        let mut registry = MaterialRegistry::default();
        registry.upsert(MaterialDef {
            id: "finish".to_string(),
            ..Default::default()
        });
        world.insert_resource(registry);
        let entity = world
            .spawn((
                ElementId(801),
                OccurrenceIdentity::new(DefinitionId("family".to_string()), 1),
                Selected,
            ))
            .id();
        let assignment = MaterialAssignment::new("finish");
        execute_set_material_assignment_to_selection(
            &mut world,
            &serde_json::json!({"assignment": assignment}),
        )
        .unwrap();
        assert_eq!(
            world
                .get::<OccurrenceIdentity>(entity)
                .unwrap()
                .material_override,
            Some(assignment.clone())
        );
        execute_clear_material_assignment_on_selection(&mut world, &Value::Null).unwrap();
        assert!(
            world
                .get::<OccurrenceIdentity>(entity)
                .unwrap()
                .material_override
                .is_none()
        );
        execute_apply_material_to_selection(
            &mut world,
            &serde_json::json!({"material_id": "finish"}),
        )
        .unwrap();
        assert_eq!(
            world
                .get::<OccurrenceIdentity>(entity)
                .unwrap()
                .material_override,
            Some(assignment)
        );
    }

    #[test]
    fn builtin_materials_are_seeded_with_stable_ids() {
        let mut registry = MaterialRegistry::default();
        ensure_builtin_materials(&mut registry);

        assert!(registry.contains(BUILTIN_MATERIAL_BLUE_TINT_GLAZING_80));
    }

    #[test]
    fn material_def_accepts_null_attenuation_distance_from_json() {
        let material = MaterialDef::new("Null attenuation");
        let mut value = serde_json::to_value(&material).expect("material should serialize");
        value["attenuation_distance"] = Value::Null;

        let parsed: MaterialDef =
            serde_json::from_value(value).expect("null attenuation should deserialize");

        assert!(parsed.attenuation_distance.is_infinite());
    }

    #[test]
    fn material_def_bridges_existing_uv_fields_to_texture_mapping() {
        let mut material = MaterialDef::new("Mapping bridge");
        material.set_texture_mapping(TextureMapping {
            projection: TextureProjection::Planar,
            scale: Vec3::new(0.25, 0.065, 0.25),
            offset: Vec3::new(1.0, 0.0, -2.0),
            rotation: 0.5,
            blend_sharpness: 8.0,
            flip_u: true,
            flip_v: false,
        });

        assert_eq!(material.uv_scale, [0.25, 0.065]);
        assert_eq!(material.uv_offset, [1.0, 0.0]);
        assert_eq!(material.uv_rotation, 0.5);
        assert_eq!(material.uv_flip, [true, false]);
        assert_eq!(
            material.texture_mapping(),
            TextureMapping {
                projection: TextureProjection::Planar,
                scale: Vec3::new(0.25, 0.065, 1.0),
                offset: Vec3::new(1.0, 0.0, 0.0),
                rotation: 0.5,
                blend_sharpness: 8.0,
                flip_u: true,
                flip_v: false,
            }
        );
    }

    #[test]
    fn texture_mapping_round_trips_projection_scale_and_offset() {
        let mapping = TextureMapping {
            projection: TextureProjection::Triplanar,
            scale: Vec3::new(0.25, 0.065, 0.25),
            offset: Vec3::new(1.0, 0.0, -2.0),
            rotation: 0.5,
            blend_sharpness: 8.0,
            flip_u: true,
            flip_v: true,
        };
        let parsed: TextureMapping =
            serde_json::from_value(serde_json::to_value(mapping).unwrap()).unwrap();

        assert_eq!(parsed, mapping);
    }

    #[test]
    fn texture_asset_paths_classify_supported_source_formats() {
        for (path, expected) in [
            ("textures/brick.png", TextureSourceFormat::Png),
            ("textures/wood.JPEG", TextureSourceFormat::Jpeg),
            ("textures/compressed.KTX2", TextureSourceFormat::Ktx2),
            ("textures/albedo.webp", TextureSourceFormat::Webp),
            ("textures/studio.hdr", TextureSourceFormat::Hdr),
            ("textures/height.exr", TextureSourceFormat::Exr),
            ("textures/raw.bin", TextureSourceFormat::Unknown),
        ] {
            assert_eq!(
                TexturePayload::AssetPath(path.to_string()).source_format(),
                expected,
                "{path} should classify as {expected:?}"
            );
        }
    }

    #[test]
    fn texture_cache_reuses_path_channel_keys() {
        let mut cache = TextureCache::default();
        let base_key =
            TextureCacheKey::new("textures/brick_orm.png", TextureChannelIntent::BaseColor);
        let roughness_key = TextureCacheKey::new(
            "textures/brick_orm.png",
            TextureChannelIntent::MetallicRoughness,
        );

        assert!(cache.is_empty());
        cache.insert(base_key.clone(), Handle::<Image>::default());

        assert!(cache.contains(&base_key));
        assert!(!cache.contains(&roughness_key));
        assert!(cache.get(&base_key).is_some());
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn texture_cache_loader_runs_once_per_path_channel_key() {
        let mut cache = TextureCache::default();
        let key = TextureCacheKey::new("textures/brick.png", TextureChannelIntent::BaseColor);
        let mut load_count = 0;

        let first = cache
            .get_or_insert_with(key.clone(), || {
                load_count += 1;
                Some(Handle::<Image>::default())
            })
            .expect("first load should insert handle");
        let second = cache
            .get_or_insert_with(key, || {
                load_count += 1;
                Some(Handle::<Image>::default())
            })
            .expect("second load should reuse handle");

        assert_eq!(load_count, 1);
        assert_eq!(cache.len(), 1);
        assert_eq!(first.id(), second.id());
    }

    #[test]
    fn material_assignment_prefers_explicit_render_then_spec_hint() {
        let mut specs = MaterialSpecRegistry::default();
        let spec_id = crate::curation::MaterialSpec::asset_id_for("c24");
        specs.insert(crate::curation::MaterialSpec::draft(
            spec_id.clone(),
            crate::curation::MaterialSpecBody {
                display_name: "C24".into(),
                default_rendering_hint: Some(material_def_asset_id("oak_finish")),
                ..Default::default()
            },
            crate::plugins::refinement::AgentId("codex".into()),
            None,
        ));

        let hinted = MaterialAssignment::Single(MaterialBinding {
            spec: Some(spec_id),
            render: None,
            mapping: None,
        });
        assert_eq!(
            hinted.render_material_id(Some(&specs)).as_deref(),
            Some("oak_finish")
        );

        let explicit = MaterialAssignment::Single(MaterialBinding {
            spec: None,
            render: Some(material_def_asset_id("paint_white")),
            mapping: None,
        });
        assert_eq!(
            explicit.render_material_id(Some(&specs)).as_deref(),
            Some("paint_white")
        );
    }

    #[test]
    fn removing_explicit_render_keeps_spec_binding_when_present() {
        let assignment = MaterialAssignment::Single(MaterialBinding {
            spec: Some(crate::curation::MaterialSpec::asset_id_for("gypsum_board")),
            render: Some(material_def_asset_id("paint_white")),
            mapping: None,
        });

        let stripped = assignment
            .without_explicit_render_material_id("paint_white")
            .expect("spec binding should remain");

        match stripped {
            MaterialAssignment::Single(binding) => {
                assert!(binding.spec.is_some());
                assert!(binding.render.is_none());
            }
            other => panic!("expected single binding, got {other:?}"),
        }
    }

    #[test]
    fn material_assignment_json_round_trips_single_and_layer_set_forms() {
        let single = MaterialAssignment::Single(MaterialBinding {
            spec: Some(crate::curation::MaterialSpec::asset_id_for("c24")),
            render: Some(material_def_asset_id("oak_finish")),
            mapping: None,
        });
        let single_value = material_assignment_to_value(&single);
        assert_eq!(material_assignment_from_value(&single_value), Some(single));

        let layered = MaterialAssignment::LayerSet(MaterialLayerSet {
            layers: vec![
                MaterialLayer {
                    name: Some("structure".to_string()),
                    thickness_mm: Some(45.0),
                    binding: MaterialBinding {
                        spec: Some(crate::curation::MaterialSpec::asset_id_for("c24")),
                        render: Some(material_def_asset_id("oak_finish")),
                        mapping: None,
                    },
                },
                MaterialLayer {
                    name: Some("finish".to_string()),
                    thickness_mm: Some(12.5),
                    binding: MaterialBinding {
                        spec: None,
                        render: Some(material_def_asset_id("paint_white")),
                        mapping: None,
                    },
                },
            ],
        });
        let layered_value = material_assignment_to_value(&layered);
        assert_eq!(
            material_assignment_from_value(&layered_value),
            Some(layered)
        );
    }

    #[test]
    fn normalize_material_textures_reuses_matching_payload_and_binding_metadata() {
        let mut texture_registry = TextureRegistry::default();

        let mut first = MaterialDef::new("First");
        first.base_color_texture = Some(TextureRef::Embedded {
            data: "abc123".to_string(),
            mime: "image/png".to_string(),
        });
        normalize_material_textures(&mut first, &mut texture_registry);

        let mut second = MaterialDef::new("Second");
        second.base_color_texture = Some(TextureRef::Embedded {
            data: "abc123".to_string(),
            mime: "image/png".to_string(),
        });
        normalize_material_textures(&mut second, &mut texture_registry);

        let first_id = match first.base_color_texture.as_ref() {
            Some(TextureRef::TextureAsset { id }) => id.clone(),
            other => panic!("expected normalized texture asset, got {other:?}"),
        };
        let second_id = match second.base_color_texture.as_ref() {
            Some(TextureRef::TextureAsset { id }) => id.clone(),
            other => panic!("expected normalized texture asset, got {other:?}"),
        };

        assert_eq!(first_id, second_id);
        assert_eq!(texture_registry.entries.len(), 1);
    }

    #[test]
    fn normalize_material_textures_keeps_distinct_binding_semantics() {
        let mut texture_registry = TextureRegistry::default();
        let shared_texture = TextureRef::Embedded {
            data: "same-bytes".to_string(),
            mime: "image/png".to_string(),
        };
        let mut material = MaterialDef::new("Semantic Split");
        material.base_color_texture = Some(shared_texture.clone());
        material.normal_map_texture = Some(shared_texture);

        normalize_material_textures(&mut material, &mut texture_registry);

        let base_id = match material.base_color_texture.as_ref() {
            Some(TextureRef::TextureAsset { id }) => id.clone(),
            other => panic!("expected base color texture asset, got {other:?}"),
        };
        let normal_id = match material.normal_map_texture.as_ref() {
            Some(TextureRef::TextureAsset { id }) => id.clone(),
            other => panic!("expected normal texture asset, got {other:?}"),
        };

        assert_ne!(base_id, normal_id);
        assert_eq!(texture_registry.entries.len(), 2);
        assert_eq!(
            texture_registry
                .get(&base_id)
                .expect("base texture should exist")
                .channel_intent,
            TextureChannelIntent::BaseColor
        );
        assert_eq!(
            texture_registry
                .get(&normal_id)
                .expect("normal texture should exist")
                .color_space,
            TextureColorSpace::Data
        );
    }
}

/// Reports whether this panel is open, so its menu row can show a checkmark.
fn materials_browser_shown(world: &World) -> bool {
    world
        .get_resource::<crate::plugins::material_browser::MaterialsWindowState>()
        .is_some_and(|state| state.visible)
}

/// Material presets supplied by loaded capabilities. Retained across documents.
#[derive(Resource, Debug, Clone, Default)]
pub struct BuiltinMaterialDefaults(BTreeMap<String, MaterialDef>);

impl BuiltinMaterialDefaults {
    pub fn insert(&mut self, material: MaterialDef) {
        self.0.insert(material.id.clone(), material);
    }

    /// Remove a preset; returns it when present.
    pub fn remove(&mut self, id: &str) -> Option<MaterialDef> {
        self.0.remove(id)
    }

    /// Every preset, ordered by id.
    pub fn iter(&self) -> impl Iterator<Item = &MaterialDef> {
        self.0.values()
    }

    pub fn seed(&self, registry: &mut MaterialRegistry) {
        for material in self.0.values() {
            registry.upsert(material.clone());
        }
    }
}

/// Restore public and capability-supplied material presets after document replacement.
pub fn reseed_builtin_materials(world: &mut World) {
    let defaults = world
        .get_resource::<BuiltinMaterialDefaults>()
        .cloned()
        .unwrap_or_default();
    if let Some(mut registry) = world.get_resource_mut::<MaterialRegistry>() {
        ensure_builtin_materials(&mut registry);
        defaults.seed(&mut registry);
    }
}

#[cfg(test)]
mod capability_default_tests {
    use super::*;
    #[test]
    fn capability_defaults_survive_document_registry_replacement() {
        let mut world = World::new();
        let mut material = MaterialDef::new("Mechanical coating");
        material.id = "builtin.mechanical.coating".into();
        let mut defaults = BuiltinMaterialDefaults::default();
        defaults.insert(material.clone());
        world.insert_resource(defaults);
        for _ in 0..2 {
            world.insert_resource(MaterialRegistry::default());
            reseed_builtin_materials(&mut world);
            assert_eq!(
                world
                    .resource::<MaterialRegistry>()
                    .get(&material.id)
                    .unwrap()
                    .name,
                material.name
            );
        }
    }
}

/// Read a bundled dependency through the same asset namespace as the renderer.
/// A document cannot cause publication to read arbitrary host filesystem paths.
pub(crate) fn portable_asset_bytes(world: &World, path: &str) -> Result<Vec<u8>, String> {
    let p = std::path::Path::new(path);
    if path.is_empty()
        || path.contains([':', '\\'])
        || !p
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
    {
        return Err("Texture must be relative to the app asset directory".into());
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let server = world
            .get_resource::<AssetServer>()
            .ok_or("Texture asset service unavailable")?;
        let source = server
            .get_source(bevy::asset::io::AssetSourceId::Default)
            .map_err(|e| e.to_string())?;
        bevy::tasks::block_on(async {
            let mut file = source
                .reader()
                .read(p)
                .await
                .map_err(|e| format!("Cannot read texture {path}: {e}"))?;
            let mut data = Vec::new();
            file.read_to_end(&mut data)
                .await
                .map_err(|e| e.to_string())?;
            Ok(data)
        })
    }
    #[cfg(target_arch = "wasm32")]
    {
        browser_texture_source(world, path)
    }
}

// Browser asset readers are asynchronous. Keep source bytes off the frame loop;
// a capture retries after the first read instead of writing a dangling path.
#[cfg(target_arch = "wasm32")]
fn browser_texture_source(world: &World, path: &str) -> Result<Vec<u8>, String> {
    use std::cell::RefCell;
    use std::collections::HashMap;
    type Pending = Option<Result<Vec<u8>, String>>;
    thread_local! { static SOURCES: RefCell<HashMap<String, Pending>> = RefCell::default(); }
    let server = world
        .get_resource::<AssetServer>()
        .ok_or("Texture asset service unavailable")?
        .clone();
    SOURCES.with(|set| {
        let mut cache = set.borrow_mut();
        if let Some(item) = cache.get(path) {
            if let Some(Ok(bytes)) = item {
                return Ok(bytes.clone());
            }
            if let Some(Err(_)) = item {
                let Some(Some(Err(e))) = cache.remove(path) else {
                    unreachable!()
                };
                return Err(e);
            }
            return Err(format!(
                "Loading texture {path}; try saving again in a moment"
            ));
        }
        cache.insert(path.to_owned(), None);
        let name = path.to_owned();
        wasm_bindgen_futures::spawn_local(async move {
            let result = async {
                let source = server
                    .get_source(bevy::asset::io::AssetSourceId::Default)
                    .map_err(|e| e.to_string())?;
                let mut reader = source
                    .reader()
                    .read(std::path::Path::new(&name))
                    .await
                    .map_err(|e| format!("Cannot read texture {name}: {e}"))?;
                let mut bytes = Vec::new();
                reader
                    .read_to_end(&mut bytes)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(bytes)
            }
            .await;
            SOURCES.with(|s| {
                let mut cache = s.borrow_mut();
                // Cap retained source copies between documents; in-flight reads are preserved.
                if cache
                    .values()
                    .filter_map(|x| x.as_ref()?.as_ref().ok())
                    .map(Vec::len)
                    .sum::<usize>()
                    > 128 * 1024 * 1024
                {
                    cache.retain(|_, v| v.is_none());
                }
                cache.insert(name, Some(result));
            });
        });
        Err(format!(
            "Loading texture {path}; try saving again in a moment"
        ))
    })
}

pub(crate) fn portable_texture_registry(
    world: &World,
    source: &TextureRegistry,
) -> Result<TextureRegistry, String> {
    let mut out = TextureRegistry::default();
    for original in source.all() {
        let mut asset = original.clone();
        if let TexturePayload::AssetPath(path) = &asset.payload {
            let bytes = portable_asset_bytes(world, path)?;
            let mime = image::guess_format(&bytes)
                .map_err(|_| format!("Cannot identify texture: {path}"))?
                .to_mime_type();
            asset.payload = TexturePayload::Embedded {
                data: BASE64_STANDARD.encode(bytes),
                mime: mime.to_owned(),
            };
            asset.content_hash = asset.payload.content_hash();
        }
        out.insert(asset);
    }
    Ok(out)
}

/// The editable snapshot owns image bytes, even if a local material originally
/// picked a bundled asset path. Both shell captures and file saves call this.
pub(crate) fn embed_saved_textures(
    world: &World,
    material: &mut MaterialDef,
    source: &TextureRegistry,
    out: &mut TextureRegistry,
) -> Result<(), String> {
    for slot in [
        &mut material.base_color_texture,
        &mut material.normal_map_texture,
        &mut material.metallic_roughness_texture,
        &mut material.occlusion_texture,
        &mut material.emissive_texture,
    ] {
        let path = match slot.as_ref() {
            Some(TextureRef::TextureAsset { id }) => {
                if out.get(id).is_some() {
                    continue;
                }
                let asset = source
                    .get(id)
                    .ok_or("Cannot save: a referenced texture is missing")?;
                match &asset.payload {
                    TexturePayload::Embedded { .. } => {
                        out.insert(asset.clone());
                        continue;
                    }
                    TexturePayload::AssetPath(p) => p.clone(),
                }
            }
            Some(TextureRef::AssetPath { path }) => path.clone(),
            _ => continue,
        };
        let bytes = portable_asset_bytes(world, &path)?;
        let mime = image::guess_format(&bytes)
            .map_err(|_| format!("Cannot identify texture: {path}"))?
            .to_mime_type();
        *slot = Some(TextureRef::Embedded {
            data: BASE64_STANDARD.encode(bytes),
            mime: mime.into(),
        });
    }
    normalize_material_textures(material, out);
    Ok(())
}
