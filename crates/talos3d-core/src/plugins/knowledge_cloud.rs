//! Governed, typed knowledge data delivered independently of application builds.
//! Network/signature admission occurs off the ECS thread. Only admitted payloads
//! enter the runtime registries; a caller cannot submit raw bytes as a release.
use super::{agent_skill_cloud as cloud, agent_skills::AgentCorpusConnection};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub mod declarative_prior;
pub mod evaluation;
#[cfg(not(target_arch = "wasm32"))]
pub mod local_corpus;
pub mod registry_kinds;

pub use talos3d_knowledge_protocol::{Asset, SCHEMA};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IndexEntry {
    pub content_hash: String,
    pub asset: Value,
    pub sequence: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Index {
    pub schema: String,
    pub epoch: i64,
    pub assets: Vec<IndexEntry>,
    pub withdrawn_asset_ids: Vec<String>,
    #[serde(default)]
    pub evaluation_scope: Option<evaluation::Scope>,
    #[serde(default)]
    pub released: Option<bool>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct AssetRequest {
    pub asset_id: String,
    pub content_hash: String,
}
/// Created only by verified retrieval, never deserialized from an MCP argument.
#[derive(Clone, Debug)]
pub struct AdmittedAsset {
    asset: Asset,
    revision: String,
    scope_sha256: Option<String>,
    /// The artifact id the caller named when it differs from the asset id,
    /// so a read response can say how the request was resolved.
    resolved_from: Option<String>,
}
impl AdmittedAsset {
    /// An admitted copy outside any release lookup (candidate checks and
    /// disposable registries). It establishes no release authority.
    pub(crate) fn unscoped(asset: Asset, revision: String) -> Self {
        Self {
            asset,
            revision,
            scope_sha256: None,
            resolved_from: None,
        }
    }
    /// Content hash of the admitted revision.
    #[must_use]
    pub fn revision(&self) -> &str {
        &self.revision
    }
}
#[derive(Resource, Default)]
pub struct InstalledAssets(BTreeMap<String, InstalledAsset>);
#[derive(Clone)]
struct InstalledAsset {
    revision: String,
    kind: String,
    runtime_id: String,
    catalog_contract: Option<Value>,
    /// Exact payload of a registry-kind asset, so withdrawal and replacement
    /// remove precisely what this revision contributed.
    owned_payload: Option<Value>,
    /// False for a copy admitted under an evaluation scope (not a release).
    released: bool,
}

/// The shared-corpus asset a registry entry the app serves was installed from.
///
/// Derived from the installed-asset ledger at read time, so it is the same for
/// every registry kind and never persisted into project bytes. A served entry
/// without one is compiled into the app or authored in the project.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct CorpusRelease {
    /// `shared_corpus` for a released revision, `evaluation_scope` for a copy
    /// admitted only for candidate evaluation.
    pub served_from: String,
    /// Read the exact asset with `get_knowledge_asset(asset_id, content_hash)`.
    #[serde(flatten)]
    pub revision: crate::plugins::refinement::KnowledgeRevisionRef,
}

impl InstalledAsset {
    fn release(&self, asset_id: &str) -> CorpusRelease {
        CorpusRelease {
            served_from: if self.released {
                "shared_corpus"
            } else {
                "evaluation_scope"
            }
            .into(),
            revision: crate::plugins::refinement::KnowledgeRevisionRef {
                asset_id: asset_id.to_owned(),
                asset_kind: self.kind.clone(),
                content_hash: self.revision.clone(),
            },
        }
    }
}

/// The corpus release `kind`/`runtime_id` is served from, if any.
#[must_use]
pub fn corpus_release(world: &World, kind: &str, runtime_id: &str) -> Option<CorpusRelease> {
    let (asset_id, asset) = world
        .get_resource::<InstalledAssets>()?
        .by_runtime(kind, runtime_id)?;
    Some(asset.release(asset_id))
}

/// The corpus release that executes recipe family `family_id`. The installed
/// artifact runs in preference to a native descriptor with the same family.
#[must_use]
pub fn recipe_corpus_release(world: &World, family_id: &str) -> Option<CorpusRelease> {
    let artifact = world
        .get_resource::<crate::curation::RecipeArtifactRegistry>()?
        .get_by_family(&crate::capability_registry::RecipeFamilyId(
            family_id.to_owned(),
        ))?;
    corpus_release(world, "recipe.v1", &artifact.meta.id.0)
}

/// The installed revision of knowledge asset `asset_id`, if installed.
#[must_use]
pub fn installed_asset_revision<'a>(world: &'a World, asset_id: &str) -> Option<&'a str> {
    world
        .get_resource::<InstalledAssets>()?
        .0
        .get(asset_id)
        .map(|asset| asset.revision.as_str())
}

/// Every installed corpus asset of `kind`, as `(runtime_id, release)`.
pub fn corpus_releases_of(world: &World, kind: &str) -> Vec<(String, CorpusRelease)> {
    world
        .get_resource::<InstalledAssets>()
        .into_iter()
        .flat_map(|assets| assets.0.iter())
        .filter(|(_, asset)| asset.kind == kind)
        .map(|(id, asset)| (asset.runtime_id.clone(), asset.release(id)))
        .collect()
}

/// A served registry entry that reports its corpus release.
pub trait CorpusServed {
    /// Entry identity and the slot its release is written to.
    fn corpus_slot(&mut self) -> (&str, &mut Option<CorpusRelease>);
    /// The release behind `runtime_id`.
    fn lookup(world: &World, runtime_id: &str) -> Option<CorpusRelease>;
}

/// Fill every entry's corpus release from the installed-asset ledger.
pub fn stamp_corpus_releases<T: CorpusServed>(world: &World, entries: &mut [T]) {
    for entry in entries {
        let (id, slot) = entry.corpus_slot();
        *slot = T::lookup(world, id);
    }
}

impl InstalledAssets {
    /// The installed asset whose runtime registration (recipe family, catalog
    /// provider, parametric type) is `runtime_id`.
    fn by_runtime(&self, kind: &str, runtime_id: &str) -> Option<(&String, &InstalledAsset)> {
        self.0
            .iter()
            .find(|(_, a)| a.kind == kind && a.runtime_id == runtime_id)
    }
}

/// For each refinement state a recipe supports, the obligations in force on its
/// target class (class minimum plus the recipe's own specializations) and which
/// of them the recipe declares a satisfier for through `obligation_satisfied`
/// postconditions. Undeclared obligations stay unresolved after execution, so
/// an agent can tell before authoring whether a recipe can reach a state.
fn recipe_obligation_coverage(
    world: &World,
    recipe: &crate::curation::RecipeArtifact,
    refinement: &crate::capability_registry::RefinementSpecializations,
) -> Value {
    use crate::capability_registry::{effective_obligations, CapabilityRegistry, ElementClassId};
    use crate::curation::authoring_script::{ArgExpr, Postcondition};
    let Some(class) = world
        .get_resource::<CapabilityRegistry>()
        .and_then(|registry| {
            registry.element_class_descriptor(&ElementClassId(recipe.target_class.clone()))
        })
    else {
        return json!({"status":"unknown_target_class"});
    };
    let mut declared = std::collections::BTreeSet::new();
    let mut computed_declarations = 0;
    for condition in recipe
        .body
        .script()
        .map_or(&[][..], |s| &s.postconditions[..])
    {
        if let Postcondition::ObligationSatisfied {
            obligation_id_expr, ..
        } = condition
        {
            match obligation_id_expr {
                ArgExpr::Literal {
                    value: Value::String(id),
                } => {
                    declared.insert(id.clone());
                }
                _ => computed_declarations += 1,
            }
        }
    }
    let states: serde_json::Map<String, Value> = recipe
        .supported_refinement_states
        .iter()
        .map(|state| {
            let required: Vec<String> = effective_obligations(class, Some(refinement), *state)
                .into_iter()
                .map(|o| o.id.0)
                .collect();
            let undeclared: Vec<&String> = required
                .iter()
                .filter(|id| !declared.contains(*id))
                .collect();
            (
                state.as_str().to_string(),
                json!({"in_force":required,"undeclared":undeclared,
                    "covered":undeclared.is_empty()}),
            )
        })
        .collect();
    json!({"by_state":states,"computed_declarations":computed_declarations,
        "notice":"Undeclared obligations remain unresolved after execution and block promotion unless resolved, deferred or waived explicitly. Prefer a variant that covers the requested state."})
}

/// Exact shared-knowledge revision behind a runtime registration, when it was
/// installed from the governed corpus rather than compiled in.
pub fn installed_revision(
    world: &World,
    kind: &str,
    runtime_id: &str,
) -> Option<crate::plugins::refinement::KnowledgeRevisionRef> {
    let (id, asset) = world
        .get_resource::<InstalledAssets>()?
        .by_runtime(kind, runtime_id)?;
    Some(crate::plugins::refinement::KnowledgeRevisionRef {
        asset_id: id.clone(),
        asset_kind: asset.kind.clone(),
        content_hash: asset.revision.clone(),
    })
}

/// Content-addressed reuse of candidate assets this runtime already decoded.
///
/// Agents otherwise retype large assets between calls, and an independent
/// reviewer must evaluate the exact submitted bytes. A reference resolves only
/// to an asset whose canonical serialization hashes to the given content hash,
/// so it can never substitute different content. Bounded and process-local; a
/// miss asks for the exact asset object once.
pub mod asset_ref {
    use super::Asset;
    use serde::{de::Error as _, Deserialize, Deserializer};
    use serde_json::Value;
    use sha2::{Digest, Sha256};
    use std::collections::VecDeque;
    use std::sync::{Mutex, OnceLock};

    /// A bounded, most-recent-first store of decoded assets keyed by revision.
    struct Retained {
        entries: OnceLock<Mutex<VecDeque<(String, Asset)>>>,
        max: usize,
    }
    impl Retained {
        const fn new(max: usize) -> Self {
            Self {
                entries: OnceLock::new(),
                max,
            }
        }
        fn insert(&self, revision: String, asset: &Asset) {
            let mut entries = self
                .entries
                .get_or_init(Default::default)
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            entries.retain(|(r, _)| *r != revision);
            entries.push_back((revision, asset.clone()));
            while entries.len() > self.max {
                entries.pop_front();
            }
        }
        fn find(&self, revision: &str) -> Option<Asset> {
            let entries = self
                .entries
                .get()?
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            entries
                .iter()
                .find(|(r, _)| r == revision)
                .map(|(_, asset)| asset.clone())
        }
    }
    /// Assets a runtime tool decoded in this app session.
    static DECODED: Retained = Retained::new(16);
    /// Shared releases this app admitted, keyed by their released content hash,
    /// so a reviewer can execute a pinned baseline from its exact bytes.
    static RELEASED: Retained = Retained::new(64);

    /// The same canonical revision `check_knowledge_candidate` reports.
    pub fn revision(asset: &Asset) -> Option<String> {
        serde_json::to_vec(asset)
            .ok()
            .map(|bytes| hex::encode(Sha256::digest(bytes)))
    }

    pub fn retain(asset: &Asset) {
        if let Some(revision) = revision(asset) {
            DECODED.insert(revision, asset);
        }
    }

    /// Records a shared release whose bytes matched `content_hash` on admission.
    pub(super) fn retain_release(content_hash: &str, asset: &Asset) {
        RELEASED.insert(content_hash.to_owned(), asset);
    }

    pub fn resolve(revision: &str) -> Option<Asset> {
        DECODED.find(revision).or_else(|| RELEASED.find(revision))
    }

    /// Accepts the asset object, the same object serialized as a JSON string,
    /// or `{"asset_ref": "<content_hash>"}` naming an asset this runtime decoded
    /// or a shared release this app admitted.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Asset, D::Error> {
        let mut value = Value::deserialize(deserializer)?;
        if let Value::String(text) = &value {
            value = serde_json::from_str(text).map_err(D::Error::custom)?;
        }
        if let Some(object) = value.as_object().filter(|o| o.len() == 1) {
            if let Some(reference) = object.get("asset_ref") {
                let reference = reference
                    .as_str()
                    .ok_or_else(|| D::Error::custom("asset_ref must be a content_hash string"))?;
                return resolve(reference).ok_or_else(|| {
                    D::Error::custom(format!(
                        "asset_ref {reference} is neither a recently decoded asset nor a shared release admitted by this app; pass the exact asset object once"
                    ))
                });
            }
        }
        let asset: Asset = serde_json::from_value(value).map_err(D::Error::custom)?;
        retain(&asset);
        Ok(asset)
    }

    /// Schema of the accepted `asset` forms.
    #[derive(Deserialize, schemars::JsonSchema)]
    #[serde(untagged)]
    #[allow(dead_code)]
    pub enum AssetOrRef {
        Asset(Asset),
        Ref {
            /// content_hash of an asset this runtime already checked or
            /// evaluated in this app session (for example the exact candidate
            /// under review), or the released content_hash of a shared release
            /// this app admitted (for example a pinned baseline). Resolves only
            /// to byte-identical content.
            asset_ref: String,
        },
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CandidateCheck {
    /// The candidate asset, or `{"asset_ref": "<content_hash>"}` to reuse an
    /// asset this runtime already decoded, or a shared release this app
    /// admitted, without resending it.
    #[serde(deserialize_with = "asset_ref::deserialize")]
    #[schemars(with = "asset_ref::AssetOrRef")]
    pub asset: Asset,
    /// Parametric driver cases only. An empty list checks defaults.
    #[serde(default)]
    pub driver_cases: Vec<BTreeMap<String, Value>>,
    /// Catalog-only filters executed by the ordinary runtime query handler in disposable registries.
    /// At most 16 object filters. Returns actual counts, bounded rows and result hashes; not acceptance.
    #[serde(default)]
    pub catalog_queries: Vec<BTreeMap<String, Value>>,
}

/// Uses the same decoder/validation as admission, in disposable registries.
/// No entity, release, trust decision or project state escapes this check.
pub fn check_candidate(world: &World, request: CandidateCheck) -> Result<Value, String> {
    request
        .asset
        .validate_envelope()
        .map_err(|error| error.to_string())?;
    let missing = super::model_api::missing_knowledge_tools(&request.asset.required_tool_ids);
    if !missing.is_empty() {
        return Err(json!({"code":"MissingRequiredRuntimeTools","missing_required_tool_ids":missing,
            "route":"CapabilityGap","notice":"Candidate requirements must name actual MCP tools. Inspect live schemas; never invent aliases. No installation or publication."}).to_string());
    }
    let mut checked = check_payload(world, request)?;
    checked["envelope_validation"] = json!("passed");
    Ok(checked)
}

// Payload inspection is also used for exact server-owned legacy snapshots whose
// provenance/rights remain unresolved. It never establishes candidate eligibility.
fn check_payload(world: &World, request: CandidateCheck) -> Result<Value, String> {
    let bytes = serde_json::to_vec(&request.asset).map_err(|e| e.to_string())?;
    if request.driver_cases.len() > 16 || request.catalog_queries.len() > 16 {
        return Err("Candidate or case limit exceeded".into());
    }
    let revision = hex::encode(Sha256::digest(&bytes));
    let mut scratch = World::new();
    // Disposable registries route the same kinds as the live world.
    if let Some(kinds) = world.get_resource::<registry_kinds::KnowledgeKindRegistry>() {
        scratch.insert_resource(kinds.clone());
    }
    let installation = install_payload(
        &mut scratch,
        AdmittedAsset::unscoped(request.asset.clone(), revision.clone()),
    )?;
    let mut cases = Vec::new();
    if request.asset.kind == "parametric_type.v1" {
        let definition: crate::relational::registry::ParametricTypeDef =
            decode(request.asset.payload["definition"].clone())?;
        let inputs = if request.driver_cases.is_empty() {
            vec![BTreeMap::new()]
        } else {
            request.driver_cases
        };
        for drivers in inputs {
            let members = definition.evaluate_representation(&drivers).ok_or(
                "No emitting representation: this candidate cannot close an executable path gap",
            )??;
            cases.push(
                json!({"drivers":drivers,"members":members.iter().map(|m| json!({
                "size":m.size,"translate":m.translate,"rotate_euler_deg":m.rotate_euler_deg,
                "profile_xz":m.profile_xz,"label":m.label
            })).collect::<Vec<_>>()}),
            );
        }
    } else if !request.driver_cases.is_empty() {
        return Err("Driver cases apply only to parametric_type.v1".into());
    }
    let mut catalog_cases = Vec::new();
    if !request.catalog_queries.is_empty() && request.asset.kind != "catalog.v1" {
        return Err("Catalog query cases apply only to catalog.v1".into());
    }
    for filter in request.catalog_queries {
        let filter = serde_json::to_value(filter).map_err(|e| e.to_string())?;
        let rows = super::model_api::handle_catalog_query(
            &scratch,
            request.asset.runtime_id().into_owned(),
            filter.clone(),
        )?;
        let result = serde_json::to_value(&rows).map_err(|e| e.to_string())?;
        let bytes = serde_json::to_vec(&result).map_err(|e| e.to_string())?;
        catalog_cases.push(json!({"filter":filter,"row_count":rows.len(),
            "rows":rows.iter().take(100).collect::<Vec<_>>(),"rows_truncated":rows.len()>100,
            "response_sha256":hex::encode(Sha256::digest(bytes))}));
    }
    Ok(
        json!({"catalog_cases":catalog_cases,"content_hash":revision,"payload_validation":"passed", "structural_validation":"passed","parametric_cases":cases,"execution":installation["execution"],
        "installed":false,"released":false,"model_modified":false,
        "limitations":["No independent source, rights or applicability approval.",
            "No rendered model, placement, load-bearing or construction acceptance.",
            "Recipe and Definition bodies are structurally checked; this does not execute an authoring episode."],
        "next_step":"Use independent review and runtime acceptance appropriate to the declared asset scope; never treat this check as publication approval."}),
    )
}

pub async fn index(
    c: &AgentCorpusConnection,
    store: &super::curation::CurationReleaseStore,
) -> Result<Index, String> {
    index_scoped(c, store, None).await
}
/// Verify signed index bytes: signature against the trusted keys, supported
/// schema, bounds and release scope. Shared by live retrieval and the local
/// corpus cache so both apply identical admission rules.
pub(crate) fn decode_index(
    bytes: &[u8],
    trusted_keys: &[String],
    scope: Option<&evaluation::Scope>,
) -> Result<Index, String> {
    let value = cloud::verify_signed_json(bytes, trusted_keys)?;
    let index: Index = serde_json::from_value(value).map_err(|e| e.to_string())?;
    if index.schema != SCHEMA || index.assets.len() > 1000 || index.withdrawn_asset_ids.len() > 1000
    {
        return Err("Unsupported knowledge index".into());
    }
    evaluation::validate_index(&index, scope)?;
    Ok(index)
}
pub async fn index_scoped(
    c: &AgentCorpusConnection,
    store: &super::curation::CurationReleaseStore,
    scope: Option<&evaluation::Scope>,
) -> Result<Index, String> {
    let bytes = cloud::request(c, "/assets", None).await?;
    let index = decode_index(&bytes, &c.trusted_public_keys, scope)?;
    store.observe_knowledge_index(c, index.epoch, &index.withdrawn_asset_ids)?;
    Ok(index)
}
pub async fn retrieve(
    c: &AgentCorpusConnection,
    store: &super::curation::CurationReleaseStore,
    request: &AssetRequest,
) -> Result<AdmittedAsset, RetrievalError> {
    retrieve_scoped(c, store, request, None).await
}

/// Admit exact revision bytes for `asset_id`: the content hash must match the
/// bytes, and the decoded asset must carry the indexed identity and kind and
/// no private context. The only constructor of [`AdmittedAsset`].
pub(crate) fn admit_revision(
    bytes: &[u8],
    asset_id: &str,
    content_hash: &str,
    indexed_kind: &Value,
    scope: Option<&evaluation::Scope>,
) -> Result<AdmittedAsset, String> {
    if content_hash.len() != 64 || !content_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid knowledge revision".into());
    }
    if hex::encode(Sha256::digest(bytes)) != content_hash {
        return Err("Knowledge checksum mismatch".into());
    }
    let asset: Asset = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if asset.schema != SCHEMA
        || asset.id != asset_id
        || *indexed_kind != asset.kind
        || asset.contains_private_context
    {
        return Err("Knowledge release identity mismatch".into());
    }
    // Only unscoped shared releases; scoped retrievals stay private.
    if scope.is_none() {
        asset_ref::retain_release(content_hash, &asset);
    }
    Ok(AdmittedAsset {
        asset,
        revision: content_hash.to_owned(),
        scope_sha256: scope.map(evaluation::Scope::digest),
        resolved_from: None,
    })
}
/// A refused exact-revision retrieval. `data` carries a machine-readable route
/// (for example how to name the asset) when the caller can repair the request.
#[derive(Clone, Debug, PartialEq)]
pub struct RetrievalError {
    pub message: String,
    pub data: Option<Value>,
}
impl RetrievalError {
    fn routed(message: String, data: Value) -> Self {
        Self {
            message,
            data: Some(data),
        }
    }
}
impl From<String> for RetrievalError {
    fn from(message: String) -> Self {
        Self {
            message,
            data: None,
        }
    }
}
impl From<&str> for RetrievalError {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}
impl From<RetrievalError> for String {
    fn from(error: RetrievalError) -> Self {
        error.message
    }
}
impl std::fmt::Display for RetrievalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Prefix of the stable artifact id a signed index entry carries beside its
/// corpus asset id (`asset.artifact_id`).
const ARTIFACT_ID_PREFIX: &str = "knowledge:";
const EXPECTED_ASSET_ID: &str = "the `id` of a list_knowledge_assets entry (the corpus asset id, e.g. `corpus_passage.v1/<passage>` or `stair_straight`), or the `asset_id` of a `corpus_release` marker";

/// Whether `entry` is named by the artifact-form id `name`: its declared
/// `artifact_id`, or `knowledge:<content_hash>`.
fn names_artifact(entry: &IndexEntry, name: &str) -> bool {
    entry.asset["artifact_id"] == name
        || name.strip_prefix(ARTIFACT_ID_PREFIX) == Some(entry.content_hash.as_str())
}

/// Resolve a request against the current signed index to the entry it names.
///
/// `asset_id` is the corpus asset id. An artifact id (`knowledge:<hex>`) is
/// resolved when it names exactly one current entry at the requested revision;
/// every other mismatch says what was given and how to name the asset, and
/// never reports a released asset as unreleased.
pub(crate) fn resolve_request<'a>(
    index: &'a Index,
    request: &AssetRequest,
) -> Result<&'a IndexEntry, RetrievalError> {
    let given = request.asset_id.as_str();
    let by_id: Vec<_> = index
        .assets
        .iter()
        .filter(|e| e.asset["id"] == given)
        .collect();
    let artifact_form = by_id.is_empty() && given.starts_with(ARTIFACT_ID_PREFIX);
    let named: Vec<_> = if artifact_form {
        index
            .assets
            .iter()
            .filter(|e| names_artifact(e, given))
            .collect()
    } else {
        by_id
    };
    let exact: Vec<_> = named
        .iter()
        .filter(|e| e.content_hash == request.content_hash)
        .collect();
    // An asset id names one release; an artifact id resolves only when unambiguous.
    match exact.as_slice() {
        [entry] => return Ok(entry),
        [entry, ..] if !artifact_form => return Ok(entry),
        _ => {}
    }
    let current: Vec<_> = named
        .iter()
        .map(|e| json!({"asset_id":e.asset["id"],"artifact_id":e.asset["artifact_id"],"content_hash":e.content_hash}))
        .collect();
    // Clients may show only the message, so it carries the exact next call.
    let retry = named
        .iter()
        .map(|e| {
            format!(
                "get_knowledge_asset(asset_id={}, content_hash=\"{}\")",
                e.asset["id"], e.content_hash
            )
        })
        .collect::<Vec<_>>()
        .join(" or ");
    if artifact_form {
        let message = if current.is_empty() {
            format!("`{given}` is an artifact id, not a corpus asset id, and no current release declares it. asset_id takes {EXPECTED_ASSET_ID}. Map an artifact id to its asset id with list_knowledge_assets (each entry lists `id` beside `artifact_id`); for a reference passage use search_corpus_knowledge, which returns pinned lookup arguments.")
        } else {
            format!("`{given}` is an artifact id, not a corpus asset id, and it names a current release at a different revision than requested (or several releases). asset_id takes the corpus asset id. Call {retry}.")
        };
        return Err(RetrievalError::routed(
            message,
            json!({"route":"ArtifactIdGiven","given_asset_id":given,
                "requested_content_hash":request.content_hash,
                "expected_asset_id":EXPECTED_ASSET_ID,"current":current,
                "next_tool": if current.is_empty() {"list_knowledge_assets"} else {"get_knowledge_asset"},
                "passage_tool":"search_corpus_knowledge"}),
        ));
    }
    if !current.is_empty() {
        return Err(RetrievalError::routed(
            format!("Asset `{given}` is released, but not at content_hash `{}`. Call {retry} for the current revision.", request.content_hash),
            json!({"route":"RevisionNotCurrent","asset_id":given,
                "requested_content_hash":request.content_hash,"current":current,
                "next_tool":"get_knowledge_asset"}),
        ));
    }
    let withdrawn = index.withdrawn_asset_ids.iter().any(|w| w == given);
    Err(RetrievalError::routed(
        if withdrawn {
            format!("Asset `{given}` has been withdrawn from the shared corpus; rediscover a current path.")
        } else {
            format!("No current release has asset_id `{given}`. asset_id takes {EXPECTED_ASSET_ID}; list_knowledge_assets lists every current one.")
        },
        json!({"route": if withdrawn {"Withdrawn"} else {"UnknownAssetId"},
            "given_asset_id":given,"expected_asset_id":EXPECTED_ASSET_ID,
            "next_tool":"list_knowledge_assets"}),
    ))
}

pub async fn retrieve_scoped(
    c: &AgentCorpusConnection,
    store: &super::curation::CurationReleaseStore,
    request: &AssetRequest,
    scope: Option<&evaluation::Scope>,
) -> Result<AdmittedAsset, RetrievalError> {
    let before = index_scoped(c, store, scope).await?;
    let expected = resolve_request(&before, request)?;
    if request.content_hash.len() != 64
        || !request.content_hash.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("Invalid knowledge revision".into());
    }
    let asset_id = expected.asset["id"]
        .as_str()
        .ok_or("Knowledge index entry has no asset id")?
        .to_owned();
    let bytes = cloud::request(c, &format!("/revisions/{}", request.content_hash), None).await?;
    let mut admitted = admit_revision(
        &bytes,
        &asset_id,
        &request.content_hash,
        &expected.asset["asset_kind"],
        scope,
    )?;
    let latest = index_scoped(c, store, scope).await?;
    if !latest
        .assets
        .iter()
        .any(|e| e.asset["id"] == admitted.asset.id && e.content_hash == request.content_hash)
    {
        return Err("Knowledge changed or was withdrawn during retrieval; rediscover".into());
    }
    if asset_id != request.asset_id {
        admitted.resolved_from = Some(request.asset_id.clone());
    }
    Ok(admitted)
}
pub fn required_tools(admitted: &AdmittedAsset) -> &[String] {
    &admitted.asset.required_tool_ids
}
pub fn inspect(world: &World, admitted: &AdmittedAsset) -> Value {
    let released = admitted.scope_sha256.is_none();
    let installed = installed_asset_revision(world, &admitted.asset.id);
    let current = installed == Some(admitted.revision.as_str());
    let mut value = json!({"asset":admitted.asset,"content_hash":admitted.revision,
        "delivery":"verified_dynamic_corpus","released":released,
        "installed":current,"installed_revision":installed});
    if current {
        value["next_tool"] = json!(rediscovery_tool(&admitted.asset.kind));
        value["next_step"] = json!("This exact revision is already installed and served; rediscover it through next_tool. Do not install it again.");
    } else {
        value["next_tool"] = json!("install_knowledge_asset");
    }
    if let Some(given) = &admitted.resolved_from {
        value["resolved_from"] = json!({"given_asset_id":given,"asset_id":admitted.asset.id,
            "note":"The artifact id was resolved through the signed index. asset_id takes the corpus asset id; use asset.id next time."});
    }
    if released {
        value["release_note"] = json!("released=true is the release decision: this revision is live for every user. Limitations, rights and evidence are the submitter's statements from submission time; wording there about review before release describes the submission, not the current release state.");
    }
    value
}

/// The read tool that serves entries of an installed asset kind.
fn rediscovery_tool(kind: &str) -> &'static str {
    match kind {
        "recipe.v1" => "select_recipe",
        "element_class.v1" => "list_element_classes",
        "generation_prior.v1" => "list_generation_priors",
        "material.v1" => "list_materials",
        "parametric_type.v1" => "parametric.list_types",
        "definition_library.v1" => "definition_library_list",
        "catalog.v1" => "list_catalog_providers",
        "corpus_passage.v1" => "lookup_source_passage",
        "constraint_rule.v1" => "get_capability_snapshot",
        _ => "discover_curated_paths",
    }
}
/// Record the exact admitted read response without installing the asset.
pub fn inspect_observed(world: &mut World, admitted: AdmittedAsset) -> Value {
    world.init_resource::<evaluation::Observations>();
    let value = inspect(world, &admitted);
    let installed = value["installed"] == true;
    evaluation::record(
        world,
        json!({"operation":"get_knowledge_asset","asset_id":admitted.asset.id,
        "asset_kind":admitted.asset.kind,"content_hash":admitted.revision,
        "response_sha256":hex::encode(Sha256::digest(serde_json::to_vec(&value).unwrap())),
        "released":admitted.scope_sha256.is_none(),"installed":installed}),
    );
    value
}

/// Resolve only an admitted, currently installed typed passage revision.
/// A metadata read is reference use, never executable or geometric acceptance.
pub fn read_installed_passage(world: &World, admitted: AdmittedAsset) -> Result<Value, String> {
    let a = &admitted.asset;
    if a.kind != "corpus_passage.v1" {
        return Err("Pinned source lookup requires corpus_passage.v1".into());
    }
    let rid = a.runtime_id();
    let installed = world
        .get_resource::<InstalledAssets>()
        .and_then(|assets| assets.0.get(&a.id));
    if !installed.is_some_and(|v| {
        v.kind == a.kind && v.revision == admitted.revision && v.runtime_id == *rid
    }) {
        return Err("Install the exact current passage revision before lookup".into());
    }
    let info = super::model_api::handle_lookup_source_passage(world, rid.to_string())?;
    let mut value = serde_json::to_value(info).map_err(|e| e.to_string())?;
    value["content_hash"] = json!(admitted.revision);
    value["delivery"] = json!("verified_dynamic_corpus");
    value["released"] = json!(admitted.scope_sha256.is_none());
    evaluation::asset_execution(
        world,
        &a.kind,
        &rid,
        "lookup_source_passage",
        &json!({"passage_ref":*rid,"content_hash":admitted.revision}),
        &value,
    );
    Ok(value)
}

/// Strict payload decoder shared by candidate checks and installation. A field
/// the runtime would ignore (unknown or misplaced, e.g. a nested copy of a
/// top-level option) is refused with its path instead of silently dropping a
/// declared constraint.
/// Recipe payload fields that carry the construction system's refinement
/// specialisation beside the executable recipe artifact.
const RECIPE_REFINEMENT_FIELDS: [&str; 2] = [
    "obligation_specializations",
    "promotion_critical_path_specializations",
];

/// Strictly decode a portable recipe payload and its optional specialisation.
fn decode_recipe(
    payload: &Value,
) -> Result<
    (
        crate::curation::RecipeArtifact,
        crate::capability_registry::RefinementSpecializations,
    ),
    String,
> {
    let mut artifact = payload.clone();
    let mut refinement = serde_json::Map::new();
    if let Some(map) = artifact.as_object_mut() {
        for key in RECIPE_REFINEMENT_FIELDS {
            if let Some(value) = map.remove(key) {
                refinement.insert(key.into(), value);
            }
        }
    }
    let refinement: crate::capability_registry::RefinementSpecializations =
        decode(Value::Object(refinement))?;
    refinement.validate()?;
    Ok((decode(artifact)?, refinement))
}

fn decode<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, String> {
    let mut ignored = Vec::new();
    let decoded = serde_ignored::deserialize(v, |path| ignored.push(path.to_string()))
        .map_err(|e| e.to_string())?;
    if !ignored.is_empty() {
        return Err(json!({"code":"UnknownPayloadFields","ignored_paths":ignored,
            "notice":"The runtime decoder does not read these fields, so they would have no effect. Move or remove them; get_knowledge_payload_schema returns the exact accepted shape."}).to_string());
    }
    Ok(decoded)
}

#[derive(Deserialize, schemars::JsonSchema)]
struct CatalogData {
    id: String,
    label: String,
    description: String,
    category: crate::capability_registry::CatalogCategory,
    region: Option<String>,
    license: crate::capability_registry::LicenseTag,
    source_version: String,
    rows: Vec<crate::capability_registry::CatalogRow>,
}

fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n)
            if n.is_i64() || n.is_u64() || n.as_f64().is_some_and(|x| x.fract() == 0.0) =>
        {
            "integer"
        }
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}
// Compare integer/float encodings without rounding a large integer through f64.
fn catalog_value_equal(left: &Value, right: &Value) -> bool {
    fn integer_float(integer: &serde_json::Number, float: f64) -> bool {
        if !float.is_finite() || float.fract() != 0.0 {
            return false;
        }
        if let Some(value) = integer.as_u64() {
            return float >= 0.0 && float < 18446744073709551616.0 && float as u64 == value;
        }
        integer.as_i64().is_some_and(|value| {
            float >= -9223372036854775808.0 && float < 0.0 && float as i64 == value
        })
    }
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => {
            if a == b {
                return true;
            }
            if a.is_f64() && !b.is_f64() {
                return integer_float(b, a.as_f64().unwrap());
            }
            if b.is_f64() && !a.is_f64() {
                return integer_float(a, b.as_f64().unwrap());
            }
            false
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| catalog_value_equal(x, y))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, v)| b.get(k).is_some_and(|other| catalog_value_equal(v, other)))
        }
        _ => left == right,
    }
}
fn build_catalog_query_contract(data: &CatalogData) -> Result<Value, String> {
    let mut fields: BTreeMap<String, std::collections::BTreeSet<String>> = BTreeMap::new();
    for row in &data.rows {
        let object = row
            .data
            .as_object()
            .ok_or("Catalog row data must be an object")?;
        for (key, value) in object {
            fields
                .entry(key.clone())
                .or_default()
                .insert(json_type(value).into());
        }
    }
    let properties: serde_json::Map<String, Value> = fields
        .into_iter()
        .map(|(key, types)| (key, json!({"type":types})))
        .collect();
    Ok(
        json!({"filter_mode":"exact_row_field_equality","filter_schema":{"type":"object","properties":properties,"additionalProperties":false},
        "scope_probe_tool":"probe_catalog_scope","scope_semantics":"Compare opaque scope declarations literally; no geographic equivalence or suitability is inferred. Provider region is metadata, not an implicit row field."}),
    )
}
pub fn catalog_query_contract(world: &World, provider: &str) -> Value {
    world.get_resource::<InstalledAssets>().and_then(|assets|assets.by_runtime("catalog.v1", provider))
        .and_then(|(_, a)|a.catalog_contract.clone()).unwrap_or_else(||json!({"filter_mode":"provider_defined","filter_schema":null,
            "scope_probe_tool":"probe_catalog_scope","scope_semantics":"Opaque provider declaration only; unknown provider filtering behavior is not scope evidence."}))
}
pub fn validate_catalog_filter(
    world: &World,
    provider: &str,
    filter: &Value,
) -> Result<(), String> {
    let contract = catalog_query_contract(world, provider);
    if contract["filter_mode"] != "exact_row_field_equality" {
        return Ok(());
    }
    let object=filter.as_object().ok_or_else(||json!({"code":"InvalidCatalogFilter","expected":"object","next_tool":"list_catalog_providers"}).to_string())?;
    for (field, value) in object {
        let types = contract["filter_schema"]["properties"][field]["type"].as_array();
        if !types.is_some_and(|types| {
            types.iter().any(|t| {
                t.as_str() == Some(json_type(value)) || (t == "number" && value.is_number())
            })
        }) {
            return Err(json!({"code":"UnsupportedCatalogFilter","provider_id":provider,"field":field,"value_type":json_type(value),
                "next_tool":"list_catalog_providers","scope_probe_tool":"probe_catalog_scope","notice":"Unsupported fields/types are not empty query results or scope decisions."}).to_string());
        }
    }
    Ok(())
}
pub fn probe_catalog_scope(
    world: &World,
    provider: &str,
    requested: &str,
) -> Result<Value, String> {
    use crate::capability_registry::{CapabilityRegistry, CatalogProviderId};
    if requested.trim().is_empty() || requested.len() > 256 {
        return Err("Bounded nonempty scope identifier required".into());
    }
    let descriptor = world
        .get_resource::<CapabilityRegistry>()
        .and_then(|r| r.catalog_provider_descriptor(&CatalogProviderId(provider.into())))
        .ok_or_else(|| format!("Unknown catalog provider '{provider}'"))?;
    let installed = world
        .get_resource::<InstalledAssets>()
        .and_then(|r| r.by_runtime("catalog.v1", provider));
    let declared = descriptor
        .region
        .as_deref()
        .filter(|v| !v.trim().is_empty());
    let decision = match declared {
        None => "unspecified",
        Some(scope) if scope == requested => "declared",
        Some(_) => "not_declared",
    };
    let result = json!({"provider_id":provider,"requested_scope":requested,"declared_scope":declared,"decision":decision,
        "comparison":"literal_provider_declaration","compatibility_established":false,
        "notice":"This compares the curator/provider declaration only. Not declared is not a geographic exclusion or a structural, market or regulatory suitability verdict. No scope aliases or equivalences are inferred.",
        "source_version":descriptor.source_version,"asset_id":installed.map(|(id,_)|id),"content_hash":installed.map(|(_,a)|&a.revision)});
    evaluation::catalog_scope_probe(world, provider, requested, &result);
    Ok(result)
}

/// Runtime wire shapes, not domain facts or publication approval.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PayloadSchemaRequest {
    pub kind: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ParametricPayload {
    definition: crate::relational::registry::ParametricTypeDef,
    #[serde(default)]
    placement_contract: Option<crate::relational::registry::ParametricPlacementContract>,
    /// Optional applicability range per driver (driver unit). parametric.create
    /// and driver edits outside a range are refused before geometry is emitted.
    #[serde(default)]
    driver_bounds: BTreeMap<String, crate::relational::registry::DriverBounds>,
    /// Optional construction-system obligations per member element class: what
    /// members of that class must resolve at each refinement state beyond the
    /// element class minimum (for example every material layer at Constructible).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    refinement_specializations:
        BTreeMap<String, crate::capability_registry::RefinementSpecializations>,
}

pub fn payload_schema(world: &World, kind: &str) -> Result<Value, String> {
    if kind == "candidate_runtime.v1" {
        let factories: Vec<_> = world
            .get_resource::<crate::capability_registry::CapabilityRegistry>()
            .into_iter()
            .flat_map(|r| r.factories())
            .filter(|f| f.supports_isolated_evaluation())
            .map(|f| json!({"type":f.type_name(),"creation_schema":f.creation_schema()}))
            .collect();
        return Ok(json!({"kind":kind,
            "request_schema":schemars::schema_for!(candidate_runtime::Request),
            "execution":super::model_api::document_dispatch::contract(),
            "candidate_kinds":["parametric_type.v1","recipe.v1","definition_library.v1"],
            "vocabulary_tool":"list_vocabulary",
            "post_reopen_observations":{"read_only":true,"maximum_calls":32,"result_path":"round_trip.observations","state_path":"round_trip.after_reopen"},
            "observation_contract":{"schema":"talos3d.candidate-scenario-observation.v2","states":"Each state_ref resolves in observed_states in the same response; identical complete native snapshots are transmitted once.","empty_rejection":"An actual failed operation may yield an empty rendered scene, with explicit execution_error and no geometry checks."},
            "geometry_types":["box","profile_extrusion","occurrence"],
            "native_entity_factories":factories,
            "capability_geometry":"Additional native meshes are evaluated through explicitly opted-in capability factories. Native hosting policies and validators are preserved. No file-backed factory or user document is transferred.",
            "knowledge_observation_operations":evaluation::LIFECYCLE_OPERATIONS,"candidate_checks":candidate_checks(),"next_tool":"evaluate_knowledge_candidate"}));
    }
    let (payload, constraints) = match kind {
        registry if registry_kinds::handler(world, registry).is_some() => {
            let handler = registry_kinds::handler(world, registry).expect("checked above");
            ((handler.payload_schema)(), handler.constraints.to_vec())
        }
        "catalog.v1" => (
            serde_json::to_value(schemars::schema_for!(CatalogData)).unwrap(),
            vec![
                "payload.id must equal asset.id",
                "At most 10000 catalog rows",
                "A release cannot replace an unowned runtime catalog",
            ],
        ),
        "parametric_type.v1" => (
            serde_json::to_value(schemars::schema_for!(ParametricPayload)).unwrap(),
            vec![
                "payload.definition.id must equal asset.id",
                "An executable path requires a valid emitting representation",
                "A release cannot overwrite a private/internal type",
                "Optional refinement_specializations map a member element_class to the obligations and promotion-critical paths that construction system must resolve per refinement state beyond the class minimum; each class must be declared by a member semantic, and required_by_state must equal the state key",
            ],
        ),
        "recipe.v1" => {
            let mut schema =
                serde_json::to_value(schemars::schema_for!(crate::curation::RecipeArtifact))
                    .unwrap();
            schema["allOf"] = json!([{"properties":{"body":{"properties":{"kind":{"const":"authoring_script"}}}}}]);
            let refinement = serde_json::to_value(schemars::schema_for!(
                crate::capability_registry::RefinementSpecializations
            ))
            .unwrap();
            for key in RECIPE_REFINEMENT_FIELDS {
                schema["properties"][key] = refinement["properties"][key].clone();
            }
            if let Some(defs) = refinement.get("$defs").and_then(Value::as_object) {
                for (name, def) in defs {
                    schema["$defs"][name] = def.clone();
                }
            }
            (schema,vec!["Optional obligation_specializations / promotion_critical_path_specializations declare what this construction system must resolve at each refinement state beyond the element class minimum (for example every material layer of the system at Constructible). required_by_state must equal the state key", "payload.meta.id must equal asset.id; opaque IDs are executable family IDs, legacy kind/family IDs use the family suffix. check_knowledge_candidate returns the exact execution arguments", "Only authoring_script recipe bodies are portable; native function references are not executable releases", "Script structure must pass the native validator", "Declare which created element resolves each obligation in force at the target state with an obligation_satisfied postcondition: obligation_id_expr names the obligation and by_step names a step that binds the element it created as element_id. Instantiation and promotion then record those obligations as satisfied; undeclared obligations stay unresolved and block promotion. A postcondition that depends on a step skipped by its precondition asserts nothing, so optional steps can carry conditional declarations. coarse_envelope and setting_out_reservation, when declared, must name the same step: that element's thickness sets out the assembly", "Relations between elements (for example bears_on to a foundation or hosted_on to an existing wall) are emitted with create_assembly's relations list, each {source, target, type}; source and target may come from script parameters (ids of existing project elements the user supplies) or earlier step outputs, composed with array and object argument expressions. The reserved parameter target_element_id names the refinement root the recipe runs for (the element whose obligations, such as bears_on, check relations it is the source of); it is supplied at execution and must not be declared", "Members can carry a material identity with assign_material (material_id, or name with base_color, perceptual_roughness and metallic); texture files are not available to recipes", "Give every member a role: create the semantic assembly once, then call add_assembly_members (assembly_id, members [{target, role}]) for members created later, including once per iteration of a repeat loop"])
        }
        "definition_library.v1" => (
            serde_json::to_value(schemars::schema_for!(
                super::modeling::definition::DefinitionLibrary
            ))
            .unwrap(),
            vec![
                "payload.id must equal asset.id",
                "Between 1 and 1000 definitions, with map keys matching definition ids",
                "Dependencies must resolve within the library",
                "Use canonical Definition body; legacy migration fields are not authoring inputs",
                "Scope and source_path are assigned by signed admission, never candidate authority",
            ],
        ),
        "corpus_passage.v1" => (
            serde_json::to_value(schemars::schema_for!(
                super::knowledge_persistence::PersistedPassage
            ))
            .unwrap(),
            vec![
                "passage_ref must equal asset.id",
                "Nonempty text, citation and explicit license are required",
                "Published scope is assigned by signed admission, never candidate metadata",
            ],
        ),
        _ => {
            return Err(
                "Unsupported portable knowledge kind; discover a supported kind through MCP".into(),
            )
        }
    };
    Ok(json!({
        "kind": kind,
        "envelope_contract": talos3d_knowledge_protocol::contract_manifest(),
        "asset_schema": talos3d_knowledge_protocol::asset_schema(),
        "payload_schema": payload,
        "constraints": constraints,
        "next_tool": "check_knowledge_candidate",
        "candidate_checks":candidate_checks(),
        "notice": "This is the runtime decoder contract. Supply independently grounded data and rights; schema validity is not evidence or release approval."
    }))
}

fn candidate_checks() -> Value {
    let schema = serde_json::to_value(schemars::schema_for!(CandidateCheck)).unwrap();
    json!({"catalog.v1":{"tool":"check_knowledge_candidate","query_field":"catalog_queries",
        "consumer_tool":"catalog_query","required_tools_checked":true,"maximum_queries":16,"query_schema":schema["properties"]["catalog_queries"],
        "result_path":"catalog_cases","scope":"Disposable native catalog queries; not independent acceptance or publication"}})
}

pub fn install(world: &mut World, admitted: AdmittedAsset) -> Result<Value, String> {
    admitted
        .asset
        .validate_envelope()
        .map_err(|error| error.to_string())?;
    install_payload(world, admitted)
}

// Internal decoder shared by admitted assets and disposable legacy inspection.
// Never expose this as an admission, publication or model-edit API.
fn install_payload(world: &mut World, admitted: AdmittedAsset) -> Result<Value, String> {
    use crate::capability_registry::DynamicSpecializations;
    use crate::curation::{RecipeArtifact, RecipeArtifactRegistry, Scope, Trust};
    use crate::plugins::modeling::definition::{
        DefinitionLibrary, DefinitionLibraryRegistry, DefinitionLibraryScope,
    };
    use crate::relational::registry::ParametricRegistry;
    let a = admitted.asset;
    let mut catalog_contract = None;
    let mut owned_payload = None;
    // Parse and validate the complete supported payload before any registry mutation.
    let mut execution = Value::Null;
    // The identity the runtime registers; the asset id may be a kind-qualified alias.
    let rid = a.runtime_id().into_owned();
    let runtime_id = match a.kind.as_str() {
        "parametric_type.v1" => {
            let payload: ParametricPayload = decode(a.payload.clone())?;
            let definition = payload.definition;
            let contract = payload.placement_contract;
            let bounds = payload.driver_bounds;
            let refinement = payload.refinement_specializations;
            if definition.id != rid {
                return Err("Parametric identity must match asset identity".into());
            }
            let member_classes: std::collections::BTreeSet<&str> = definition
                .representation
                .iter()
                .flat_map(|r| &r.members)
                .filter_map(|m| m.semantic.as_ref()?.element_class.as_deref())
                .collect();
            for (class, spec) in &refinement {
                if !member_classes.contains(class.as_str()) {
                    return Err(format!(
                        "refinement_specializations names element class '{class}', which no member declares"
                    ));
                }
                spec.validate()
                    .map_err(|e| format!("refinement_specializations.{class}: {e}"))?;
            }
            crate::relational::registry::DriverBounds::validate_all(&definition, &bounds)?;
            // Exercise expression/driver validation through the existing substrate.
            if let Some(result) = definition.evaluate_representation(&BTreeMap::new()) {
                result?;
            }
            if world
                .get_resource::<ParametricRegistry>()
                .and_then(|r| r.get(&rid))
                .is_some_and(|d| !d.public)
            {
                return Err("Dynamic release cannot overwrite a private/internal type".into());
            }
            world.init_resource::<ParametricRegistry>();
            let mut registry = world.resource_mut::<ParametricRegistry>();
            registry.remove(&definition.id);
            registry.register(definition);
            if let Some(contract) = contract {
                registry.register_placement_contract(&rid, contract);
            }
            registry.register_driver_bounds(&rid, bounds)?;
            registry.register_knowledge_revision(&rid, &admitted.revision);
            world.init_resource::<DynamicSpecializations>();
            let mut installed = world.resource_mut::<DynamicSpecializations>();
            installed.parametric.remove(&rid);
            if !refinement.is_empty() {
                installed.parametric.insert(rid.clone(), refinement);
            }
            rid.clone()
        }
        "definition_library.v1" => {
            let mut library: DefinitionLibrary = decode(a.payload.clone())?;
            if library.id.0 != rid {
                return Err("Library identity must match asset identity".into());
            }
            if world
                .get_resource::<DefinitionLibraryRegistry>()
                .and_then(|r| r.get(&library.id))
                .is_some_and(|l| {
                    !matches!(
                        l.scope,
                        DefinitionLibraryScope::Bundled | DefinitionLibraryScope::SharedRelease
                    )
                })
            {
                return Err("Dynamic release cannot overwrite a private library".into());
            }
            if library.definitions.is_empty() || library.definitions.len() > 1000 {
                return Err("Bounded nonempty definition library required".into());
            }
            for (id, definition) in &library.definitions {
                if id != &definition.id {
                    return Err("Library definition key/identity mismatch".into());
                }
                definition
                    .validate_with(|dependency| library.definitions.contains_key(dependency))?;
                if let Some(paired) = definition
                    .body
                    .plan
                    .as_ref()
                    .and_then(|plan| plan.paired_definition.as_ref())
                {
                    if !library.definitions.contains_key(paired) {
                        return Err(format!(
                            "Plan symbol pair '{}' of '{}' must be in the same release",
                            paired, id
                        ));
                    }
                }
            }
            {
                use super::curator_library::{
                    admission, ReleaseAdmission, ReleasedLibraryCandidate,
                };
                let definition_ids: Vec<&str> =
                    library.definitions.keys().map(|d| d.0.as_str()).collect();
                match admission(
                    world,
                    &ReleasedLibraryCandidate {
                        library_id: &rid,
                        revision: &admitted.revision,
                        definition_ids: &definition_ids,
                    },
                ) {
                    ReleaseAdmission::Admit => {}
                    ReleaseAdmission::HoldForApproval => {
                        return Err("Release is held until the user approves it".into())
                    }
                    ReleaseAdmission::Reject(reason) => return Err(reason),
                }
            }
            library.scope = DefinitionLibraryScope::SharedRelease;
            library.source_path = Some(format!("corpus:{}@{}", rid, admitted.revision));
            world.init_resource::<DefinitionLibraryRegistry>();
            world
                .resource_mut::<DefinitionLibraryRegistry>()
                .insert(library);
            world.init_resource::<super::curator_library::CuratorLibraryLedger>();
            world
                .resource_mut::<super::curator_library::CuratorLibraryLedger>()
                .record_installed(&rid, &admitted.revision, super::curator_library::now_unix());
            rid.clone()
        }
        "recipe.v1" => {
            let (mut recipe, refinement): (RecipeArtifact, _) = decode_recipe(&a.payload)?;
            if recipe.meta.id.0 != rid || !recipe.body.is_authoring_script() {
                return Err("Portable recipe identity/body required".into());
            }
            if world
                .get_resource::<RecipeArtifactRegistry>()
                .and_then(|r| r.get(&recipe.meta.id))
                .is_some_and(|r| r.meta.scope != Scope::Shipped)
            {
                return Err("Dynamic release cannot overwrite a private recipe".into());
            }
            let family = recipe.execution_family_id();
            if family.0.trim().is_empty() {
                return Err("Recipe executable family identity is empty".into());
            }
            if world
                .get_resource::<RecipeArtifactRegistry>()
                .and_then(|r| r.get_by_family(&family))
                .is_some_and(|other| other.meta.id.0 != rid)
            {
                return Err("Recipe executable identity collides with another asset; use a distinct identity".into());
            }
            execution = json!({"tool":"instantiate_recipe","arguments":{"family_id":family.0,"target_class":recipe.target_class},"required_parameters":recipe.body.script().map(|s|s.parameter_schema["required"].clone()),"supported_refinement_states":recipe.supported_refinement_states,"notice":"Supply parameters and choose a supported target_state. Use this exact executable identity. Candidate checks install only in scratch registries; geometry and applicability still require execution and review."});
            execution["obligation_coverage"] =
                recipe_obligation_coverage(world, &recipe, &refinement);
            recipe
                .body
                .script()
                .ok_or("Portable script required")?
                .validate_structure()
                .map_err(|e| e.to_string())?;
            recipe.meta.scope = Scope::Shipped;
            recipe.meta.trust = Trust::Published;
            world.init_resource::<DynamicSpecializations>();
            {
                let mut installed = world.resource_mut::<DynamicSpecializations>();
                installed.recipes.remove(&family);
                if !refinement.is_empty() {
                    installed.recipes.insert(family.clone(), refinement);
                }
            }
            world.init_resource::<RecipeArtifactRegistry>();
            world
                .resource_mut::<RecipeArtifactRegistry>()
                .insert(recipe);
            rid.clone()
        }
        "catalog.v1" => {
            use crate::capability_registry::{
                CapabilityRegistry, CatalogProviderDescriptor, CatalogProviderId,
            };
            let data: CatalogData = decode(a.payload.clone())?;
            if data.id != rid || data.rows.len() > 10000 {
                return Err("Catalog identity/size mismatch".into());
            }
            catalog_contract = Some(build_catalog_query_contract(&data)?);
            let id = CatalogProviderId(data.id);
            // Corpus knowledge wins over a compiled catalog with the same id:
            // that is how compiled catalogs migrate to the corpus. The payload
            // id equals the asset id, so no other corpus asset can claim it.
            let provider = CatalogProviderDescriptor {
                id: id.clone(),
                label: data.label,
                description: data.description,
                category: data.category,
                region: data.region,
                license: data.license,
                source_version: data.source_version,
                query_fn: std::sync::Arc::new(move |filter| {
                    data.rows
                        .iter()
                        .filter(|row| {
                            filter.as_object().is_none_or(|f| {
                                f.iter().all(|(k, v)| {
                                    row.data
                                        .get(k)
                                        .is_some_and(|value| catalog_value_equal(value, v))
                                })
                            })
                        })
                        .cloned()
                        .collect()
                }),
            };
            world.init_resource::<CapabilityRegistry>();
            let mut registry = world.resource_mut::<CapabilityRegistry>();
            registry.remove_catalog_provider(&id);
            registry.register_catalog_provider(provider);
            rid.clone()
        }
        "corpus_passage.v1" => {
            let mut passage: super::knowledge_persistence::PersistedPassage =
                decode(a.payload.clone())?;
            if passage.passage_ref != rid
                || passage.text.trim().is_empty()
                || passage.citation.trim().is_empty()
                || passage
                    .license
                    .as_deref()
                    .is_none_or(|v| v.trim().is_empty())
            {
                return Err("Passage identity/text required".into());
            }
            // Published scope comes from signed admission, never candidate labels.
            let mut meta = passage.meta.clone().unwrap_or_else(|| {
                crate::curation::CurationMeta::new(
                    crate::curation::AssetId::new(&rid),
                    crate::curation::AssetKindId::new("corpus_passage.v1"),
                    crate::curation::Provenance::freeform(crate::plugins::refinement::AgentId(
                        "harness-curator".into(),
                    )),
                )
                .with_scope(Scope::Shipped)
                .with_trust(Trust::Published)
            });
            meta.scope = Scope::Shipped;
            meta.trust = Trust::Published;
            meta.provenance.rationale = Some(format!(
                "{}\nAdmitted dynamic release {}",
                meta.provenance.rationale.as_deref().unwrap_or(""),
                admitted.revision
            ));
            meta.validation = crate::curation::ValidationStatus::Passing;
            passage.meta = Some(meta);
            world.init_resource::<super::corpus_gap::CorpusPassageRegistry>();
            let mut registry = world.resource_mut::<super::corpus_gap::CorpusPassageRegistry>();
            if registry
                .get(&crate::capability_registry::PassageRef(rid.clone()))
                .is_some_and(|p| p.scope != Scope::Shipped)
            {
                return Err("Dynamic release cannot overwrite a private passage".into());
            }
            registry.remove_released(&rid);
            registry.register_released(passage)?;
            rid.clone()
        }
        kind => {
            let handler = registry_kinds::handler(world, kind).ok_or(
                "Knowledge kind has no compatible dynamic installer; record a runtime gap",
            )?;
            let previous = world
                .get_resource::<InstalledAssets>()
                .and_then(|r| r.0.get(&a.id))
                .filter(|r| r.kind == a.kind)
                .and_then(|r| r.owned_payload.clone());
            (handler.install)(world, &rid, &a.payload, previous.as_ref())?;
            owned_payload = Some(a.payload.clone());
            rid.clone()
        }
    };
    evaluation::record(
        world,
        json!({"operation":"install", "asset_id":a.id,
        "content_hash":admitted.revision,"runtime_id":runtime_id,"kind":a.kind,
        "scope_sha256":admitted.scope_sha256}),
    );
    world.init_resource::<InstalledAssets>();
    world.resource_mut::<InstalledAssets>().0.insert(
        a.id.clone(),
        InstalledAsset {
            revision: admitted.revision.clone(),
            kind: a.kind.clone(),
            runtime_id: runtime_id.clone(),
            catalog_contract,
            owned_payload,
            released: admitted.scope_sha256.is_none(),
        },
    );
    Ok(
        json!({"asset_id":a.id,"runtime_id":runtime_id,"kind":a.kind,"content_hash":admitted.revision,"installed":true,"model_modified":false,"execution":execution,"next_step":"Rediscover the registered path and use its advertised authoring tool. Installation is not a verified model outcome."}),
    )
}

/// A document load replaces its private registry, not verified session releases.
/// Only copies already admitted in this process are eligible; project bytes are
/// deliberately not a trust source. Private document identities take precedence.
pub fn retain_session_libraries(
    world: &World,
    target: &mut super::modeling::definition::DefinitionLibraryRegistry,
) {
    use super::modeling::definition::{DefinitionLibraryRegistry, DefinitionLibraryScope};
    let (Some(installed), Some(libraries)) = (
        world.get_resource::<InstalledAssets>(),
        world.get_resource::<DefinitionLibraryRegistry>(),
    ) else {
        return;
    };
    for library in libraries.list() {
        if library.scope == DefinitionLibraryScope::SharedRelease
            && installed.0.get(&library.id.0).is_some_and(|asset| {
                asset.kind == "definition_library.v1"
                    && library.source_path.as_deref()
                        == Some(format!("corpus:{}@{}", library.id.0, asset.revision).as_str())
            })
            && target.get(&library.id).is_none()
        {
            target.insert(library.clone());
            target
                .set_curator_release(&library.id, libraries.curator_release(&library.id).cloned());
        }
    }
}

/// Record the public metadata a signed index declares for each released
/// Definition library (artifact id, title, element classes). Hosts call this
/// for every verified index, including the cached one at startup.
pub fn note_release_index(world: &mut World, index: &Index) {
    use super::curator_library::{CuratorLibraryLedger, IndexMeta};
    let metas = index
        .assets
        .iter()
        .filter(|e| e.asset["asset_kind"] == "definition_library.v1")
        .filter_map(|e| {
            let id = e.asset["id"].as_str()?;
            Some((
                id.to_owned(),
                IndexMeta {
                    revision: e.content_hash.clone(),
                    artifact_id: e.asset["artifact_id"].as_str().map(str::to_owned),
                    title: e.asset["title"].as_str().map(str::to_owned),
                    element_classes: e.asset["element_classes"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|c| c.as_str().map(str::to_owned))
                                .collect()
                        })
                        .unwrap_or_default(),
                },
            ))
        })
        .collect();
    world.init_resource::<CuratorLibraryLedger>();
    world
        .resource_mut::<CuratorLibraryLedger>()
        .note_index(metas);
}

/// Remove an installed released library whose exact revision the signed
/// manifest withdrew. The next verified index keeps it from returning.
pub(crate) fn withdraw_library(world: &mut World, library_id: &str) {
    if let Some(mut registry) =
        world.get_resource_mut::<super::modeling::definition::DefinitionLibraryRegistry>()
    {
        registry.remove(&super::modeling::definition::DefinitionLibraryId(
            library_id.to_owned(),
        ));
    }
    if let Some(mut installed) = world.get_resource_mut::<InstalledAssets>() {
        installed.0.remove(library_id);
    }
}

pub fn reconcile(world: &mut World, index: &Index) -> Value {
    let removed: Vec<_> = world
        .get_resource::<InstalledAssets>()
        .map(|r| {
            r.0.iter()
                .filter(|(id, a)| {
                    !index
                        .assets
                        .iter()
                        .any(|e| e.asset["id"] == id.as_str() && e.content_hash == a.revision)
                })
                .map(|(id, a)| (id.clone(), a.clone()))
                .collect()
        })
        .unwrap_or_default();
    note_release_index(world, index);
    for (id, a) in &removed {
        if a.kind == "definition_library.v1" {
            world.init_resource::<super::curator_library::CuratorLibraryLedger>();
            world
                .resource_mut::<super::curator_library::CuratorLibraryLedger>()
                .record_removed(
                    id,
                    &a.revision,
                    // Gone without a replacement revision is a withdrawal.
                    index.withdrawn_asset_ids.iter().any(|w| w == id)
                        || !index.assets.iter().any(|e| e.asset["id"] == id.as_str()),
                    super::curator_library::now_unix(),
                );
        }
        match a.kind.as_str() {
            "parametric_type.v1" => {
                if let Some(mut r) =
                    world.get_resource_mut::<crate::relational::registry::ParametricRegistry>()
                {
                    r.remove(&a.runtime_id);
                }
                if let Some(mut installed) =
                    world.get_resource_mut::<crate::capability_registry::DynamicSpecializations>()
                {
                    installed.parametric.remove(&a.runtime_id);
                }
            }
            "definition_library.v1" => {
                if let Some(mut r) = world
                    .get_resource_mut::<super::modeling::definition::DefinitionLibraryRegistry>()
                {
                    r.remove(&super::modeling::definition::DefinitionLibraryId(
                        a.runtime_id.clone(),
                    ));
                }
            }
            "recipe.v1" => {
                let removed = world
                    .get_resource_mut::<crate::curation::RecipeArtifactRegistry>()
                    .and_then(|mut r| r.remove(&crate::curation::AssetId::new(&a.runtime_id)));
                if let (Some(recipe), Some(mut installed)) = (
                    removed,
                    world.get_resource_mut::<crate::capability_registry::DynamicSpecializations>(),
                ) {
                    installed.recipes.remove(&recipe.execution_family_id());
                }
            }
            "catalog.v1" => {
                if let Some(mut r) =
                    world.get_resource_mut::<crate::capability_registry::CapabilityRegistry>()
                {
                    r.remove_catalog_provider(&crate::capability_registry::CatalogProviderId(
                        a.runtime_id.clone(),
                    ));
                }
            }
            "corpus_passage.v1" => {
                if let Some(mut r) =
                    world.get_resource_mut::<super::corpus_gap::CorpusPassageRegistry>()
                {
                    r.remove_released(&a.runtime_id);
                }
            }
            kind => {
                if let (Some(handler), Some(payload)) =
                    (registry_kinds::handler(world, kind), &a.owned_payload)
                {
                    (handler.withdraw)(world, payload);
                }
            }
        }
        world.resource_mut::<InstalledAssets>().0.remove(id);
    }
    let result = json!({"epoch":index.epoch,"removed":removed.iter().map(|(id,_)|id).collect::<Vec<_>>(),
        "assets":index.assets,"model_modified":false,"delivery":"verified_dynamic_corpus",
        "released":index.evaluation_scope.is_none(),"complete":true});
    world.init_resource::<evaluation::Observations>();
    evaluation::record(
        world,
        json!({"operation":"list_knowledge_assets","epoch":index.epoch,
        "asset_count":index.assets.len(),"complete":true,"released":index.evaluation_scope.is_none(),
        "response_sha256":hex::encode(Sha256::digest(serde_json::to_vec(&result).unwrap()))}),
    );
    result
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct LegacyRequest {
    pub kind: String,
    pub id: String,
}

/// Legacy-inventory kind of compiled agent skills. They are not corpus assets:
/// the curator submits them as skill bundles, but they use the same snapshot
/// read and digest as every portable kind.
pub const AGENT_SKILL_KIND: &str = "agent_skill";

/// Migration capture includes only shared registries; never document-local
/// Definitions, occurrences, project passages, or ephemeral parametric types.
pub fn legacy_list(world: &World) -> Value {
    let installed = world.get_resource::<InstalledAssets>();
    let mut items = Vec::new();
    let mut add = |kind: &str, id: &str, label: &str, portable: bool, gap: Option<&str>| {
        // Installed under any asset id (plain or kind-qualified): match its runtime id.
        if installed.is_some_and(|r| r.by_runtime(kind, id).is_some()) {
            return;
        }
        let mut item = json!({"id":id,"kind":kind,"label":label,"portable":portable,"review_required":true,"next_tool":"get_legacy_knowledge_asset","arguments":{"kind":kind,"id":id}});
        if let Some(gap) = gap {
            item["gap"] = json!(gap);
        }
        items.push(item);
    };
    if let Some(r) = world.get_resource::<crate::relational::registry::ParametricRegistry>() {
        for (id, label) in r.list_public() {
            add("parametric_type.v1", &id, &label, true, None);
        }
    }
    if let Some(r) = world.get_resource::<super::modeling::definition::DefinitionLibraryRegistry>()
    {
        for l in r.list() {
            if l.scope == super::modeling::definition::DefinitionLibraryScope::Bundled {
                add("definition_library.v1", &l.id.0, &l.name, true, None);
            }
        }
    }
    if let Some(r) = world.get_resource::<crate::curation::RecipeArtifactRegistry>() {
        for a in r.iter() {
            if a.meta.scope == crate::curation::Scope::Shipped {
                add(
                    "recipe.v1",
                    &a.meta.id.0,
                    &a.meta.id.0,
                    a.body.is_authoring_script(),
                    None,
                );
            }
        }
    }
    if let Some(r) = world.get_resource::<super::corpus_gap::CorpusPassageRegistry>() {
        for (id, p) in r.iter() {
            if p.scope == crate::curation::Scope::Shipped {
                add("corpus_passage.v1", id, id, true, None);
            }
        }
    }
    if let Some(r) = world.get_resource::<crate::capability_registry::CapabilityRegistry>() {
        for p in r.catalog_provider_descriptors() {
            add("catalog.v1", &p.id.0, &p.label, true, None);
        }
    }
    if let Some(r) = world.get_resource::<super::agent_skills::AgentSkillRegistry>() {
        for skill in r.migration_candidates() {
            // A bootstrap contract is compiled substrate, never a remote skill.
            let gap = skill
                .must_read_at_bootstrap
                .then_some("bootstrap_skill_cannot_be_a_remote_skill");
            add(
                AGENT_SKILL_KIND,
                &skill.id.0,
                &skill.title,
                gap.is_none(),
                gap,
            );
        }
    }
    let handlers = registry_kinds::handlers(world);
    for handler in &handlers {
        for item in (handler.legacy_list)(world) {
            add(
                handler.kind,
                &item.id,
                &item.label,
                item.gap.is_none(),
                item.gap,
            );
        }
    }
    items.sort_by(|a, b| {
        a["kind"]
            .as_str()
            .cmp(&b["kind"].as_str())
            .then(a["id"].as_str().cmp(&b["id"].as_str()))
    });
    let mut portable_kinds: Vec<&str> = talos3d_knowledge_protocol::KINDS
        .iter()
        .map(|(kind, _)| *kind)
        .chain(handlers.iter().map(|h| h.kind))
        .chain([AGENT_SKILL_KIND])
        .collect();
    portable_kinds.sort_unstable();
    portable_kinds.dedup();
    json!({"assets":items,"coverage":{"portable_kinds":portable_kinds,"excluded_private_content":["document_definitions","occurrences","project_passages","private_parametric_types"],"inspection_only_kinds":[],"unsupported_dynamic_kinds":registry_kinds::UNSUPPORTED_NATIVE,"procedures":"Inspect list_agent_skills and exact resources separately; this inventory is not exhaustive of every compiled registry."},"publication_authorized":false,"notice":"Legacy shared content is a migration candidate, not independently reviewed knowledge. Resolve evidence, rights, applicability and limitations before curator submission. Unsupported native bodies must become explicit gaps."})
}
pub fn legacy_get(world: &World, request: LegacyRequest) -> Result<Value, String> {
    if !legacy_list(world)["assets"].as_array().is_some_and(|v| {
        v.iter()
            .any(|a| a["id"] == request.id && a["kind"] == request.kind)
    }) {
        return Err("Not an exposed shared legacy asset".into());
    }
    let payload = match request.kind.as_str() {
        "parametric_type.v1" => {
            // Snapshot the decodable payload shape, not the inspection wrapper.
            let inspection = super::parametric_mcp::world_get_type(
                world,
                super::parametric_mcp::GetParametricTypeRequest {
                    type_id: request.id.clone(),
                },
            )?;
            let bounds = world
                .get_resource::<crate::relational::registry::ParametricRegistry>()
                .and_then(|r| r.driver_bounds(&request.id).cloned())
                .unwrap_or_default();
            json!({"definition":inspection["definition"],
                "placement_contract":inspection["placement_contract"],"driver_bounds":bounds})
        }
        "definition_library.v1" => serde_json::to_value(
            world
                .resource::<super::modeling::definition::DefinitionLibraryRegistry>()
                .get(&super::modeling::definition::DefinitionLibraryId(
                    request.id.clone(),
                ))
                .ok_or("Missing library")?,
        )
        .map_err(|e| e.to_string())?,
        "recipe.v1" => serde_json::to_value(
            world
                .resource::<crate::curation::RecipeArtifactRegistry>()
                .get(&crate::curation::AssetId::new(&request.id))
                .ok_or("Missing recipe")?,
        )
        .map_err(|e| e.to_string())?,
        "corpus_passage.v1" => {
            let p = world
                .resource::<super::corpus_gap::CorpusPassageRegistry>()
                .get(&crate::capability_registry::PassageRef(request.id.clone()))
                .ok_or("Missing passage")?;
            match &p.persisted {
                Some(p) => serde_json::to_value(p).map_err(|e| e.to_string())?,
                None => {
                    json!({"passage_ref":request.id,"text":p.text,"citation":p.provenance.source,"source_version":p.provenance.source_version,"jurisdiction":p.provenance.jurisdiction,"license":p.provenance.license.as_str()})
                }
            }
        }
        "catalog.v1" => {
            let p = world
                .resource::<crate::capability_registry::CapabilityRegistry>()
                .catalog_provider_descriptor(&crate::capability_registry::CatalogProviderId(
                    request.id.clone(),
                ))
                .ok_or("Missing catalog")?;
            json!({"id":p.id.0,"label":p.label,"description":p.description,"category":p.category,"region":p.region,"license":p.license,"source_version":p.source_version,"rows":(p.query_fn)(&json!({}))})
        }
        AGENT_SKILL_KIND => world
            .resource::<super::agent_skills::AgentSkillRegistry>()
            .migration_candidates()
            .find(|s| s.id.0 == request.id)
            .ok_or("Missing skill")?
            .legacy_bundle()?,
        kind => (registry_kinds::handler(world, kind)
            .ok_or("Unsupported legacy kind")?
            .legacy_get)(world, &request.id)?,
    };
    let bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
    if bytes.len() > cloud::MAX_BYTES {
        return Err("Legacy asset exceeds capture bound".into());
    }
    let snapshot_sha256 = hex::encode(Sha256::digest(bytes));
    let runtime_inspection = (request.kind == "parametric_type.v1").then(|| json!({
        "next_tool":"evaluate_legacy_knowledge_asset", "arguments":{"id":request.id,"snapshot_sha256":snapshot_sha256},
        "purpose":"Inspection-only runtime observations; do not invent candidate rights or evidence", "rights":"unresolved", "publication_candidate":false
    }));
    Ok(
        json!({"kind":request.kind,"id":request.id,"payload":payload,"snapshot_sha256":snapshot_sha256,
        "review_required":true,"publication_authorized":false,"runtime_inspection":runtime_inspection}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, artifact: &str, hash: &str) -> IndexEntry {
        IndexEntry {
            content_hash: hash.into(),
            asset: json!({"id":id,"artifact_id":artifact,"asset_kind":"element_class.v1"}),
            sequence: 1,
        }
    }
    fn route(index: &Index, asset_id: &str, hash: &str) -> Result<String, Value> {
        resolve_request(
            index,
            &AssetRequest {
                asset_id: asset_id.into(),
                content_hash: hash.into(),
            },
        )
        .map(|e| e.asset["id"].as_str().unwrap().to_owned())
        .map_err(|e| {
            assert!(
                !e.message.contains("not currently released"),
                "{}",
                e.message
            );
            e.data.unwrap()
        })
    }

    /// An asset id resolves as before; an artifact id resolves only when it
    /// names one current release at the requested revision; every refusal
    /// names its route and never calls a released asset unreleased.
    #[test]
    fn request_resolution_maps_artifact_ids_and_routes_mismatches() {
        let (h1, h2) = ("1".repeat(64), "2".repeat(64));
        let artifact = format!("knowledge:{}", "e".repeat(64));
        let mut index = Index {
            schema: SCHEMA.into(),
            epoch: 1,
            assets: vec![entry("stair_straight", &artifact, &h1)],
            withdrawn_asset_ids: vec!["retired".into()],
            evaluation_scope: None,
            released: Some(true),
        };
        assert_eq!(
            route(&index, "stair_straight", &h1).unwrap(),
            "stair_straight"
        );
        assert_eq!(route(&index, &artifact, &h1).unwrap(), "stair_straight");
        assert_eq!(
            route(&index, &format!("knowledge:{h1}"), &h1).unwrap(),
            "stair_straight"
        );

        let stale = route(&index, "stair_straight", &h2).unwrap_err();
        assert_eq!(stale["route"], "RevisionNotCurrent");
        assert_eq!(stale["current"][0]["content_hash"], h1);

        let mapped = route(&index, &artifact, &h2).unwrap_err();
        assert_eq!(mapped["route"], "ArtifactIdGiven");
        assert_eq!(mapped["current"][0]["asset_id"], "stair_straight");
        assert_eq!(mapped["next_tool"], "get_knowledge_asset");

        let unknown = route(&index, &format!("knowledge:{h2}"), &h2).unwrap_err();
        assert_eq!(unknown["route"], "ArtifactIdGiven");
        assert_eq!(unknown["current"], json!([]));
        assert_eq!(unknown["next_tool"], "list_knowledge_assets");

        assert_eq!(
            route(&index, "nope", &h1).unwrap_err()["route"],
            "UnknownAssetId"
        );
        assert_eq!(
            route(&index, "retired", &h1).unwrap_err()["route"],
            "Withdrawn"
        );

        // Two releases declaring one artifact id at one revision are ambiguous.
        index.assets.push(entry("stair_copy", &artifact, &h1));
        let ambiguous = route(&index, &artifact, &h1).unwrap_err();
        assert_eq!(ambiguous["route"], "ArtifactIdGiven");
        assert_eq!(ambiguous["current"].as_array().unwrap().len(), 2);
    }
    fn passage(revision: &str) -> AdmittedAsset {
        AdmittedAsset {
            revision: revision.into(),
            scope_sha256: None,
            resolved_from: None,
            asset: Asset {
                schema: SCHEMA.into(),
                id: "test.dynamic.passage".into(),
                kind: "corpus_passage.v1".into(),
                title: "Synthetic fixture".into(),
                description: "Registry lifecycle unit fixture".into(),
                element_classes: vec![],
                path_kind: "passage".into(),
                required_tool_ids: vec![],
                payload: json!({"passage_ref":"test.dynamic.passage","text":revision,
                    "citation":"Synthetic unit fixture","license":"cc0"}),
                applicability: "Unit tests".into(),
                limitations: vec![],
                evidence: vec!["Synthetic".into()],
                redistribution_rights: "Original synthetic fixture".into(),
                contains_private_context: false,
            },
        }
    }
    /// An MCP-only agent can tell which served registry entries are the
    /// shared-corpus copy, with the exact revision, across tools and kinds; and
    /// released passages are found by search and pinned to their revision.
    #[test]
    fn served_entries_report_their_corpus_release_and_search_finds_released_passages() {
        use crate::capability_registry::{
            CapabilityRegistry, ElementClassDescriptor, ElementClassId,
        };
        use crate::plugins::model_api as api;
        let mut world = World::new();
        world.init_resource::<evaluation::Observations>();
        world.init_resource::<CapabilityRegistry>();
        world.init_resource::<crate::plugins::materials::MaterialRegistry>();
        world.init_resource::<crate::plugins::materials::TextureRegistry>();
        world
            .resource_mut::<CapabilityRegistry>()
            .register_element_class(ElementClassDescriptor {
                id: ElementClassId("compiled.class".into()),
                label: "Compiled".into(),
                description: String::new(),
                semantic_roles: vec![],
                class_min_obligations: Default::default(),
                class_min_promotion_critical_paths: Default::default(),
                parameter_schema: json!({}),
            });
        let mut put = |kind: &str, id: &str, payload: Value, revision: &str| {
            let mut admitted = passage(revision);
            admitted.asset.kind = kind.into();
            admitted.asset.id = id.into();
            admitted.asset.path_kind = talos3d_knowledge_protocol::portable_path_kind(kind)
                .unwrap()
                .into();
            admitted.asset.payload = payload;
            install(&mut world, admitted.clone()).unwrap_or_else(|e| panic!("{kind}: {e}"));
            admitted
        };
        put(
            "element_class.v1",
            "corpus.class",
            json!({"id":"corpus.class","label":"Corpus",
            "description":"d","semantic_roles":[],"class_min_obligations":{},
            "class_min_promotion_critical_paths":{},"parameter_schema":{"type":"object"}}),
            "class-r1",
        );
        put(
            "material.v1",
            "corpus.material",
            serde_json::to_value(crate::plugins::materials::MaterialDef {
                id: "corpus.material".into(),
                name: "Corpus".into(),
                ..crate::plugins::materials::MaterialDef::default()
            })
            .unwrap(),
            "material-r1",
        );
        put(
            "constraint_rule.v1",
            "corpus.rule",
            json!({"id":"corpus.rule","label":"Rule",
            "element_class":"corpus.class","parameter_path":"/height",
            "requirement":{"comparator":"gte","value":2.0},"unit":"m","from_state":"Schematic",
            "severity":"Warning","message":"Too low","rationale":"synthetic","citation":"synthetic/1"}),
            "rule-r1",
        );
        let legacy = "SYN_8:22_riser_max";
        let passage_id =
            talos3d_knowledge_protocol::identity::qualified_asset_id("corpus_passage.v1", legacy);
        let released_passage = put(
            "corpus_passage.v1",
            &passage_id,
            json!({"passage_ref":legacy,
            "text":"The rise of stair treads in dwellings shall be at most 200 mm.",
            "citation":"Synthetic code 8:22","license":"cc0"}),
            "passage-r1",
        );

        let shared = |release: &Option<CorpusRelease>| {
            release
                .as_ref()
                .map(|r| (r.served_from.clone(), r.revision.content_hash.clone()))
        };
        let classes = api::handle_list_element_classes(&world);
        let class = |id: &str| classes.iter().find(|c| c.id == id).unwrap();
        assert_eq!(
            shared(&class("corpus.class").corpus_release),
            Some(("shared_corpus".into(), "class-r1".into()))
        );
        assert_eq!(class("compiled.class").corpus_release, None);
        let materials = api::handle_list_materials(&world);
        let material = materials
            .iter()
            .find(|m| m.id == "corpus.material")
            .unwrap();
        assert_eq!(
            material.corpus_release.as_ref().unwrap().revision.asset_id,
            "corpus.material"
        );
        let snapshot = api::handle_get_capability_snapshot(&world, true);
        let revisions = &snapshot.computed.corpus_revisions;
        assert_eq!(revisions["constraint_ids"]["corpus.rule"], "rule-r1");
        assert_eq!(revisions["element_class_ids"]["corpus.class"], "class-r1");
        assert!(!revisions["element_class_ids"].contains_key("compiled.class"));
        assert_eq!(revisions["material_ids"]["corpus.material"], "material-r1");
        assert_eq!(
            snapshot.summary.material_count,
            snapshot.computed.material_ids.len()
        );
        assert!(snapshot.summary.material_count >= 1);

        // Released passages: by corpus asset id, runtime id and natural terms.
        // "riser height": one of two terms is a partial hit, not a coverage miss.
        for query in [
            passage_id.as_str(),
            legacy,
            "stair tread",
            "riser",
            "riser height",
        ] {
            let found = api::handle_search_local_corpus_passages(&world, query);
            let hit = found["passages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["passage_ref"] == legacy)
                .unwrap_or_else(|| panic!("{query}: {found}"));
            assert_eq!(hit["delivery"], "shared_corpus", "{query}");
            assert_eq!(hit["corpus_release"]["content_hash"], "passage-r1");
            assert_eq!(
                hit["arguments"],
                json!({"passage_ref":passage_id,"content_hash":"passage-r1"})
            );
        }
        assert!(
            api::handle_search_local_corpus_passages(&world, "invoice")["passages"]
                .as_array()
                .unwrap()
                .is_empty()
        );

        // An installed revision is not offered for installation again.
        let read = inspect(&world, &released_passage);
        assert_eq!(
            (read["installed"].clone(), read["next_tool"].clone()),
            (json!(true), json!("lookup_source_passage"))
        );
        assert!(read["release_note"].is_string());
        let mut newer = released_passage.clone();
        newer.revision = "passage-r2".into();
        let read = inspect(&world, &newer);
        assert_eq!(
            (
                read["installed"].clone(),
                read["next_tool"].clone(),
                read["installed_revision"].clone()
            ),
            (
                json!(false),
                json!("install_knowledge_asset"),
                json!("passage-r1")
            )
        );

        // A copy admitted for candidate evaluation is not a shared release.
        let mut scoped = passage("scoped-r1");
        scoped.scope_sha256 = Some("e".repeat(64));
        install(&mut world, scoped).unwrap();
        assert_eq!(
            corpus_release(&world, "corpus_passage.v1", "test.dynamic.passage")
                .unwrap()
                .served_from,
            "evaluation_scope"
        );
        let found = api::handle_search_local_corpus_passages(&world, "test.dynamic.passage");
        assert_eq!(
            found["passages"][0]["delivery"], "evaluation_scope",
            "{found}"
        );
    }

    /// A passage whose legacy id the asset id grammar cannot hold is carried
    /// under a kind-qualified asset id and still resolves by its legacy id.
    #[test]
    fn passage_with_ungrammatical_legacy_id_installs_under_qualified_id_and_resolves() {
        let legacy = "synthetic:source:1";
        let mut admitted = passage("colon-rev");
        admitted.asset.id =
            talos3d_knowledge_protocol::identity::qualified_asset_id("corpus_passage.v1", legacy);
        admitted.asset.payload["passage_ref"] = json!(legacy);
        let asset_id = admitted.asset.id.clone();
        assert!(talos3d_knowledge_protocol::identity::is_valid_asset_id(
            &asset_id
        ));
        let mut world = World::new();
        world.init_resource::<evaluation::Observations>();
        let receipt = install(&mut world, admitted.clone()).unwrap();
        assert_eq!(receipt["runtime_id"], legacy);
        assert_eq!(receipt["asset_id"], json!(asset_id));
        assert!(world
            .resource::<crate::plugins::corpus_gap::CorpusPassageRegistry>()
            .get(&crate::capability_registry::PassageRef(legacy.into()))
            .is_some());
        assert_eq!(
            installed_revision(&world, "corpus_passage.v1", legacy).map(|r| r.asset_id),
            Some(asset_id.clone())
        );
        assert!(read_installed_passage(&world, admitted.clone()).is_ok());
        // A payload naming another identity is still refused.
        let mut wrong = admitted;
        wrong.asset.payload["passage_ref"] = json!("synthetic:other");
        assert!(install(&mut world, wrong).is_err());
    }

    #[test]
    fn candidate_asset_reference_resolves_only_retained_exact_content() {
        let asset = passage("asset-ref-fixture").asset;
        let revision = asset_ref::revision(&asset).unwrap();
        let unknown = "f".repeat(64);
        let miss = serde_json::from_value::<CandidateCheck>(json!({"asset":{"asset_ref":unknown}}));
        assert!(miss.err().unwrap().to_string().contains("neither"));
        // Decoding the object (also when sent as a JSON string) retains it.
        let text = serde_json::to_string(&asset).unwrap();
        let inline: CandidateCheck = serde_json::from_value(json!({ "asset": text })).unwrap();
        assert_eq!(asset_ref::revision(&inline.asset).unwrap(), revision);
        let by_ref: CandidateCheck =
            serde_json::from_value(json!({"asset":{"asset_ref":revision}})).unwrap();
        assert_eq!(asset_ref::revision(&by_ref.asset).unwrap(), revision);
        let evaluated: candidate_runtime::Request =
            serde_json::from_value(json!({"asset":{"asset_ref":revision}})).unwrap();
        assert_eq!(asset_ref::revision(&evaluated.asset).unwrap(), revision);
    }

    #[test]
    fn admitted_shared_release_resolves_by_its_released_content_hash() {
        let asset = passage("asset-ref-release").asset;
        // Released bytes need not be the canonical re-serialization.
        let bytes = serde_json::to_vec_pretty(&asset).unwrap();
        let hash = hex::encode(Sha256::digest(&bytes));
        assert_ne!(Some(hash.clone()), asset_ref::revision(&asset));
        assert!(asset_ref::resolve(&hash).is_none());
        admit_revision(&bytes, &asset.id, &hash, &json!(asset.kind), None).unwrap();
        let baseline: candidate_runtime::Request =
            serde_json::from_value(json!({"asset":{"asset_ref":hash}})).unwrap();
        assert_eq!(baseline.asset.id, asset.id);
        // Scoped (private) retrievals are not exposed by reference.
        let private = passage("asset-ref-private").asset;
        let bytes = serde_json::to_vec_pretty(&private).unwrap();
        let hash = hex::encode(Sha256::digest(&bytes));
        let scope: evaluation::Scope = serde_json::from_value(json!({"manifest_sha256":"m","contract_sha256":"c","slot_id":"s","nonce":"n","arm":"a","native_instance_id":"i"})).unwrap();
        admit_revision(
            &bytes,
            &private.id,
            &hash,
            &json!(private.kind),
            Some(&scope),
        )
        .unwrap();
        assert!(asset_ref::resolve(&hash).is_none());
    }

    #[test]
    fn misplaced_or_unknown_payload_fields_are_refused_not_dropped() {
        use crate::relational::component::{ComponentParams, DriverPolicy};
        use crate::relational::{
            param_expr::Unit, registry::ParametricTypeDef, transform::TransformBindings,
        };
        let definition = ParametricTypeDef {
            id: "test.strict".into(),
            label: "Strict".into(),
            params: ComponentParams::default().driver("w", DriverPolicy::Editable),
            driver_units: BTreeMap::from([("w".into(), Unit::Mm)]),
            defaults: BTreeMap::from([("w".into(), 100.0)]),
            derivations: BTreeMap::new(),
            transform: TransformBindings::default(),
            public: true,
            representation: None,
        };
        let bounds = json!({"w":{"min":100,"max":100}});
        let mut nested = serde_json::to_value(&definition).unwrap();
        nested["driver_bounds"] = bounds.clone();
        let error = decode::<ParametricPayload>(json!({"definition":nested}))
            .err()
            .expect("a bound nested inside definition must not be silently dropped");
        let error: Value = serde_json::from_str(&error).unwrap();
        assert_eq!(error["code"], "UnknownPayloadFields");
        assert_eq!(error["ignored_paths"], json!(["definition.driver_bounds"]));
        let placed =
            decode::<ParametricPayload>(json!({"definition":definition,"driver_bounds":bounds}))
                .unwrap_or_else(|e| panic!("top-level bounds decode: {e}"));
        assert_eq!(placed.driver_bounds.len(), 1);

        // Installation records the exact admitted revision for later grounding.
        let mut admitted = passage("strict-rev");
        admitted.asset.id = "test.strict".into();
        admitted.asset.kind = "parametric_type.v1".into();
        admitted.asset.path_kind = "parametric".into();
        admitted.asset.payload = json!({"definition":definition,"driver_bounds":bounds});
        let mut world = World::new();
        world.init_resource::<evaluation::Observations>();
        install(&mut world, admitted).unwrap();
        assert_eq!(
            world
                .resource::<crate::relational::registry::ParametricRegistry>()
                .knowledge_revision("test.strict"),
            Some("strict-rev")
        );

        let mut asset = passage("r").asset;
        asset.payload["unread"] = json!(true);
        let refused = check_candidate(
            &World::new(),
            CandidateCheck {
                asset,
                driver_cases: vec![],
                catalog_queries: vec![],
            },
        )
        .err()
        .expect("candidate checks share the strict installer decoder");
        assert!(
            refused.contains("UnknownPayloadFields") && refused.contains("unread"),
            "{refused}"
        );
    }

    #[test]
    fn portable_recipes_carry_construction_system_obligations() {
        use crate::capability_registry::{
            effective_obligations, recipe_refinement, ElementClassDescriptor, ObligationTemplate,
            RecipeFamilyId,
        };
        use crate::curation::provenance::{Confidence, Lineage, Provenance};
        use crate::curation::{AssetId, AssetKindId, CurationMeta, RecipeArtifact, RecipeBody};
        use crate::plugins::refinement::{AgentId, ObligationId, RefinementState, SemanticRole};
        use std::collections::HashMap;
        let script = serde_json::from_value(json!({"parameter_schema":{"type":"object"},
            "allowed_tools":["create_box"],"mutation_scope":{"kind":"project_root"},
            "steps":[{"id":"frame","tool":"create_box","args":{}}],
            "postconditions":[{"postcondition":"obligation_satisfied",
                "obligation_id_expr":{"expr":"literal","value":"structure"},"by_step":"frame"}]}))
        .unwrap();
        let recipe = RecipeArtifact {
            meta: CurationMeta::new(
                AssetId("system".into()),
                AssetKindId("recipe.v1".into()),
                Provenance {
                    author: AgentId("unit-test".into()),
                    confidence: Confidence::High,
                    lineage: Lineage::Freeform,
                    rationale: None,
                    jurisdiction: None,
                    catalog_dependencies: vec![],
                    evidence: vec![],
                },
            ),
            body: RecipeBody::AuthoringScript { script },
            parameter_schema: json!({}),
            target_class: "fixture".into(),
            supported_refinement_states: vec![RefinementState::Constructible],
            tests: vec![],
        };
        let mut admitted = passage("system-r1");
        admitted.asset.id = "system".into();
        admitted.asset.kind = "recipe.v1".into();
        admitted.asset.path_kind = "recipe".into();
        admitted.asset.payload = serde_json::to_value(&recipe).unwrap();
        admitted.asset.payload["obligation_specializations"] = json!({"Constructible":[
            {"id":"member_section","role":"primary_structure","required_by_state":"Constructible"}]});
        admitted.asset.payload["promotion_critical_path_specializations"] =
            json!({"Constructible":["member_section"]});
        let mut world = World::new();
        world.init_resource::<evaluation::Observations>();
        world.insert_resource(crate::capability_registry::CapabilityRegistry::default());
        world
            .resource_mut::<crate::capability_registry::CapabilityRegistry>()
            .register_element_class(ElementClassDescriptor {
                class_min_obligations: HashMap::from([(
                    RefinementState::Constructible,
                    vec![ObligationTemplate {
                        id: ObligationId("structure".into()),
                        role: SemanticRole("primary_structure".into()),
                        required_by_state: RefinementState::Constructible,
                    }],
                )]),
                id: crate::capability_registry::ElementClassId("fixture".into()),
                label: "Fixture".into(),
                description: String::new(),
                semantic_roles: vec![],
                class_min_promotion_critical_paths: HashMap::new(),
                parameter_schema: json!({}),
            });
        let installed = install(&mut world, admitted.clone()).unwrap();
        // The install response says which in-force obligations stay undeclared.
        let coverage = &installed["execution"]["obligation_coverage"]["by_state"]["Constructible"];
        assert_eq!(coverage["in_force"], json!(["structure", "member_section"]));
        assert_eq!(coverage["undeclared"], json!(["member_section"]));
        assert_eq!(coverage["covered"], json!(false));
        let family = recipe.execution_family_id();
        // Recipe outputs are stamped with the exact installed revision.
        let revision = installed_revision(&world, "recipe.v1", &family.0).unwrap();
        assert_eq!(
            (revision.asset_id.as_str(), revision.content_hash.as_str()),
            ("system", "system-r1")
        );
        assert!(installed_revision(&world, "catalog.v1", &family.0).is_none());
        let class = ElementClassDescriptor {
            class_min_obligations: HashMap::from([(
                RefinementState::Constructible,
                vec![ObligationTemplate {
                    id: ObligationId("structure".into()),
                    role: SemanticRole("primary_structure".into()),
                    required_by_state: RefinementState::Constructible,
                }],
            )]),
            id: crate::capability_registry::ElementClassId("fixture".into()),
            label: "Fixture".into(),
            description: String::new(),
            semantic_roles: vec![],
            class_min_promotion_critical_paths: HashMap::new(),
            parameter_schema: json!({}),
        };
        let ids = |world: &World| {
            effective_obligations(
                &class,
                recipe_refinement(world, &family),
                RefinementState::Constructible,
            )
            .into_iter()
            .map(|o| o.id.0)
            .collect::<Vec<_>>()
        };
        assert_eq!(ids(&world), ["structure", "member_section"]);
        assert_eq!(
            recipe_refinement(&world, &family)
                .unwrap()
                .critical_paths_at(RefinementState::Constructible)
                .len(),
            1
        );
        // Keys and declared states must agree; unknown fields are refused.
        for (key, value) in [
            (
                "obligation_specializations",
                json!({"Constructible":[
                {"id":"x","role":"r","required_by_state":"Detailed"}]}),
            ),
            (
                "obligation_specializations",
                json!({"Constructible":[
                {"id":"x","role":"r","required_by_state":"Constructible","extra":1}]}),
            ),
        ] {
            let mut bad = admitted.clone();
            bad.asset.payload[key] = value;
            assert!(install(&mut World::new(), bad).is_err());
        }
        // A revision without specialisation clears the previous one.
        let mut plain = admitted.clone();
        plain.revision = "system-r2".into();
        let map = plain.asset.payload.as_object_mut().unwrap();
        map.remove("obligation_specializations");
        map.remove("promotion_critical_path_specializations");
        install(&mut world, plain).unwrap();
        assert_eq!(ids(&world), ["structure"]);
        assert!(recipe_refinement(&world, &RecipeFamilyId("missing".into())).is_none());
    }

    #[test]
    fn released_parametric_members_carry_system_obligations() {
        use crate::capability_registry::{
            effective_obligations, element_refinement, CapabilityRegistry, ElementClassDescriptor,
            ElementClassId,
        };
        use crate::plugins::parametric_mcp::{world_create, CreateParametricRequest};
        use crate::plugins::refinement::RefinementState;
        use crate::relational::component::{ComponentParams, DriverPolicy};
        use crate::relational::param_expr::{Quantity, ScalarExpr, Unit};
        use crate::relational::registry::{
            ParametricMember, ParametricMemberSemantic, ParametricRepresentation, ParametricTypeDef,
        };
        let mut app = bevy::app::App::new();
        app.add_plugins(crate::plugins::parametric_mcp::ParametricMcpPlugin);
        app.init_resource::<crate::plugins::identity::ElementIdAllocator>();
        app.init_resource::<CapabilityRegistry>();
        app.init_resource::<evaluation::Observations>();
        let w = app.world_mut();
        let class = ElementClassDescriptor {
            id: ElementClassId("test_panel".into()),
            label: "Panel".into(),
            description: String::new(),
            semantic_roles: vec![],
            class_min_obligations: std::collections::HashMap::new(),
            class_min_promotion_critical_paths: std::collections::HashMap::new(),
            parameter_schema: Value::Null,
        };
        w.resource_mut::<CapabilityRegistry>()
            .register_element_class(class.clone());
        let lit = |mm| ScalarExpr::lit(Quantity::mm(mm));
        let definition = ParametricTypeDef {
            id: "test.panel".into(),
            label: "Panel".into(),
            params: ComponentParams::default().driver("w", DriverPolicy::Editable),
            driver_units: BTreeMap::from([("w".into(), Unit::Mm)]),
            defaults: BTreeMap::from([("w".into(), 1000.0)]),
            derivations: BTreeMap::new(),
            transform: Default::default(),
            public: true,
            representation: Some(ParametricRepresentation {
                members: vec![ParametricMember {
                    size: [ScalarExpr::param("w"), lit(200.0), lit(100.0)],
                    translate: [lit(0.0), lit(0.0), lit(0.0)],
                    rotate_euler_deg: [lit(0.0), lit(0.0), lit(0.0)],
                    profile_xz: Vec::new(),
                    label: Some("panel".into()),
                    semantic: Some(ParametricMemberSemantic {
                        element_class: Some("test_panel".into()),
                        refinement_state: Some("Schematic".into()),
                        parameters: json!({}),
                        rationale: None,
                        concept: None,
                    }),
                }],
            }),
        };
        let spec = json!({"obligation_specializations":{"Constructible":[
            {"id":"panel_layers","role":"layer_composition","required_by_state":"Constructible"}]}});
        let admitted = |classes: Value| {
            let mut a = passage("panel-r1");
            a.asset.id = "test.panel".into();
            a.asset.kind = "parametric_type.v1".into();
            a.asset.path_kind = "parametric".into();
            a.asset.payload = json!({"definition":definition,"refinement_specializations":classes});
            a
        };
        assert!(install(w, admitted(json!({"other_class":spec})))
            .unwrap_err()
            .contains("no member declares"));
        install(w, admitted(json!({"test_panel":spec}))).unwrap();
        let created = world_create(
            w,
            CreateParametricRequest {
                type_id: "test.panel".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let entity = w
            .query::<(Entity, &crate::plugins::identity::ElementId)>()
            .iter(w)
            .find_map(|(e, id)| (id.0 == created.element_ids[0]).then_some(e))
            .unwrap();
        let ids = |w: &World| {
            effective_obligations(
                &class,
                element_refinement(w, entity, None),
                RefinementState::Constructible,
            )
            .into_iter()
            .map(|o| o.id.0)
            .collect::<Vec<_>>()
        };
        assert_eq!(ids(w), ["panel_layers"]);
        // A revision without specialisation clears it for existing members too.
        install(w, admitted(json!({}))).unwrap();
        assert!(ids(w).is_empty());
    }

    /// Compiled migration-candidate skills are served through the same snapshot
    /// read and digest as every portable kind; nothing else is exposed.
    #[test]
    fn compiled_agent_skill_snapshots_are_listed_and_read_like_portable_kinds() {
        use super::super::agent_skills::{
            AgentSkill, AgentSkillId, AgentSkillRegistry, AgentSkillTrustLevel,
            MIGRATION_CANDIDATE_TAG,
        };
        let skill =
            |id: &str, tags: &[&str], bootstrap: bool, trust: AgentSkillTrustLevel| AgentSkill {
                id: AgentSkillId(id.into()),
                title: format!("Title {id}"),
                summary: "Synthetic".into(),
                task_tags: tags.iter().map(|t| (*t).to_owned()).collect(),
                must_read_at_bootstrap: bootstrap,
                referenced_tool_ids: vec![],
                required_tool_ids: vec![],
                forbidden_tool_ids: vec![],
                validation_tool_ids: vec![],
                success_criteria: vec!["done".into()],
                stop_conditions: vec![],
                screenshot_requirements: vec![],
                common_failure_modes: vec![],
                regression_prompt_ids: vec![],
                next_skill_ids: vec![],
                body_markdown: "Body".into(),
                trust_level: trust,
                source_path: Some("/local/path.md".into()),
            };
        let mut registry = AgentSkillRegistry::default();
        for s in [
            skill(
                "synthetic.candidate",
                &[MIGRATION_CANDIDATE_TAG],
                false,
                AgentSkillTrustLevel::Shipped,
            ),
            skill(
                "synthetic.bootstrap",
                &[MIGRATION_CANDIDATE_TAG],
                true,
                AgentSkillTrustLevel::Shipped,
            ),
            skill(
                "synthetic.ordinary",
                &["x"],
                false,
                AgentSkillTrustLevel::Shipped,
            ),
            skill(
                "synthetic.private",
                &[MIGRATION_CANDIDATE_TAG],
                false,
                AgentSkillTrustLevel::ProjectDraft,
            ),
        ] {
            registry.insert(s);
        }
        let mut world = World::new();
        world.insert_resource(registry);
        let listing = legacy_list(&world);
        let entries: Vec<_> = listing["assets"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|a| a["kind"] == "agent_skill")
            .collect();
        assert_eq!(entries.len(), 2, "{listing}");
        let find = |id: &str| entries.iter().find(|a| a["id"] == id).copied().unwrap();
        assert_eq!(find("synthetic.candidate")["portable"], true);
        assert_eq!(find("synthetic.bootstrap")["portable"], false);
        assert_eq!(
            find("synthetic.bootstrap")["gap"],
            "bootstrap_skill_cannot_be_a_remote_skill"
        );
        assert!(listing["coverage"]["portable_kinds"]
            .as_array()
            .unwrap()
            .contains(&json!("agent_skill")));

        let read = |id: &str| {
            legacy_get(
                &world,
                LegacyRequest {
                    kind: "agent_skill".into(),
                    id: id.into(),
                },
            )
        };
        let snapshot = read("synthetic.candidate").unwrap();
        let payload = &snapshot["payload"];
        assert_eq!(payload["schema"], "talos3d.agent-skill-bundle.v1");
        assert_eq!(payload["skill"]["id"], "synthetic.candidate");
        assert!(
            payload["skill"].get("source_path").is_none(),
            "a local path is not content"
        );
        assert_eq!(payload["resources"], json!({}));
        // The digest is over exactly the payload bytes served, as for every kind.
        assert_eq!(
            snapshot["snapshot_sha256"],
            hex::encode(Sha256::digest(serde_json::to_vec(payload).unwrap()))
        );
        assert_eq!(
            read("synthetic.candidate").unwrap()["snapshot_sha256"],
            snapshot["snapshot_sha256"]
        );
        for hidden in [
            "synthetic.ordinary",
            "synthetic.private",
            "synthetic.missing",
        ] {
            assert!(read(hidden).is_err(), "{hidden}");
        }
        assert!(legacy_get(
            &world,
            LegacyRequest {
                kind: "recipe.v1".into(),
                id: "synthetic.candidate".into()
            }
        )
        .is_err());
    }

    #[test]
    fn legacy_pattern_capture_is_exact_and_portable() {
        use crate::capability_registry::{AssemblyPatternDescriptor, CapabilityRegistry};
        let pattern = AssemblyPatternDescriptor {
            pattern_id: "synthetic.pattern".into(),
            label: "Synthetic".into(),
            description: "Test-only shared descriptor".into(),
            target_types: vec!["synthetic".into()],
            axis: "test".into(),
            layers: vec![],
            relation_rules: vec![],
            root_layer_ids: vec![],
            requires_support_path: false,
            tags: vec![],
            parameter_schema: json!({"type":"object"}),
        };
        let mut world = World::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_assembly_pattern(pattern.clone());
        world.insert_resource(registry);
        let listing = legacy_list(&world);
        let item = &listing["assets"][0];
        assert_eq!(item["portable"], true);
        let capture = legacy_get(
            &world,
            LegacyRequest {
                kind: "assembly_pattern.v1".into(),
                id: pattern.pattern_id.clone(),
            },
        )
        .unwrap();
        assert_eq!(capture["payload"], serde_json::to_value(pattern).unwrap());
        assert_eq!(capture["publication_authorized"], false);
        assert!(capture["runtime_inspection"].is_null());
        let bytes = serde_json::to_vec(&capture["payload"]).unwrap();
        assert_eq!(
            capture["snapshot_sha256"],
            hex::encode(Sha256::digest(bytes))
        );
        assert!(payload_schema(&World::new(), "assembly_pattern.v1").is_ok());
        assert!(payload_schema(&World::new(), "native_fn_ref").is_err());
        assert!(legacy_get(
            &world,
            LegacyRequest {
                kind: "assembly_pattern.v1".into(),
                id: "private.draft".into()
            }
        )
        .is_err());
    }

    #[test]
    fn legacy_passage_export_decodes_as_a_corpus_passage_keeping_its_source_version() {
        use crate::capability_registry::{CorpusProvenance, LicenseTag, PassageRef};
        use crate::plugins::corpus_gap::CorpusPassageRegistry;
        use crate::plugins::knowledge_persistence::{
            build_provenance_for_passage, PersistedPassage,
        };
        let mut registry = CorpusPassageRegistry::default();
        registry.register(
            PassageRef("synthetic.compiled.passage".into()),
            "Synthetic compiled passage text",
            CorpusProvenance {
                source: "Synthetic source".into(),
                source_version: "2026-01".into(),
                jurisdiction: Some("scope-A".into()),
                ingested_at: 0,
                license: LicenseTag::Cc0,
                backlink: None,
                supersedes: Vec::new(),
            },
        );
        let mut world = World::new();
        world.insert_resource(registry);
        let capture = legacy_get(
            &world,
            LegacyRequest {
                kind: "corpus_passage.v1".into(),
                id: "synthetic.compiled.passage".into(),
            },
        )
        .unwrap();
        // The installer decodes migrated passages with this exact decoder.
        let passage: PersistedPassage = decode(capture["payload"].clone()).unwrap();
        assert_eq!(passage.source_version.as_deref(), Some("2026-01"));
        assert_eq!(
            build_provenance_for_passage(&passage).source_version,
            "2026-01"
        );
        assert_eq!(serde_json::to_value(&passage).unwrap(), capture["payload"]);
    }

    #[test]
    fn catalog_payload_schema_uses_actual_decoder_types() {
        let response = payload_schema(&World::new(), "catalog.v1").unwrap();
        let schema = &response["payload_schema"];
        assert_eq!(
            schema,
            &serde_json::to_value(schemars::schema_for!(CatalogData)).unwrap()
        );
        assert!(schema["required"]
            .as_array()
            .unwrap()
            .contains(&json!("rows")));
        assert_eq!(
            schema["properties"]["rows"]["items"]["$ref"],
            "#/$defs/CatalogRow"
        );
        for name in [
            "CatalogRow",
            "CorpusProvenance",
            "LicenseTag",
            "CatalogCategory",
        ] {
            assert!(schema["$defs"][name].is_object(), "{name}");
        }
        assert!(schema["$defs"]["CorpusProvenance"]["required"]
            .as_array()
            .unwrap()
            .contains(&json!("supersedes")));
        assert_eq!(response["next_tool"], "check_knowledge_candidate");
        assert!(payload_schema(&World::new(), "unknown.v1").is_err());
        assert!(payload_schema(&World::new(), "recipe.v1").is_ok());
    }

    #[test]
    fn definition_schema_states_that_slot_conditions_mean_presence() {
        let response = payload_schema(&World::new(), "definition_library.v1").unwrap();
        let slot = &response["payload_schema"]["$defs"]["ChildSlotDef"]["properties"];
        let text = slot["suppression_expr"]["description"].as_str().unwrap();
        assert!(
            text.contains("generated only when this predicate evaluates true"),
            "{text}"
        );
    }

    #[test]
    fn portable_payload_schemas_resolve_every_reference_and_stay_bounded() {
        fn check_refs(value: &Value, root: &Value) {
            match value {
                Value::Object(fields) => {
                    if let Some(reference) = fields.get("$ref").and_then(Value::as_str) {
                        let pointer = reference.strip_prefix('#').expect("local schema reference");
                        assert!(root.pointer(pointer).is_some(), "unresolved {reference}");
                    }
                    for child in fields.values() {
                        check_refs(child, root);
                    }
                }
                Value::Array(children) => {
                    for child in children {
                        check_refs(child, root);
                    }
                }
                _ => (),
            }
        }
        for kind in [
            "catalog.v1",
            "parametric_type.v1",
            "recipe.v1",
            "definition_library.v1",
            "corpus_passage.v1",
        ] {
            let response = payload_schema(&World::new(), kind).unwrap();
            for field in ["asset_schema", "payload_schema"] {
                check_refs(&response[field], &response[field]);
            }
            let bytes = serde_json::to_vec(&response).unwrap().len();
            eprintln!("{kind}: {bytes} schema bytes");
            assert!(bytes < 200_000, "{kind}: {bytes}");
            assert_eq!(response["next_tool"], "check_knowledge_candidate");
        }
        let recipe = payload_schema(&World::new(), "recipe.v1").unwrap();
        assert_eq!(
            recipe["payload_schema"]["allOf"][0]["properties"]["body"]["properties"]["kind"]
                ["const"],
            "authoring_script"
        );
        let parametric = payload_schema(&World::new(), "parametric_type.v1").unwrap();
        assert_eq!(
            parametric["payload_schema"]["required"],
            json!(["definition"])
        );
        // Curators can declare an enforced applicability envelope per driver.
        assert!(parametric["payload_schema"]["properties"]["driver_bounds"].is_object());
        let library = payload_schema(&World::new(), "definition_library.v1").unwrap();
        let properties = &library["payload_schema"]["$defs"]["Definition"]["properties"];
        assert!(properties["body"].is_object());
        assert!(properties.get("evaluators").is_none());
        let unit = &library["payload_schema"]["$defs"]["ParameterUnit"];
        let variants = unit["anyOf"].as_array().expect("unit decoder is untagged");
        assert!(variants.iter().any(|v| v["type"] == "string"));
        assert!(variants.iter().any(
            |v| v["properties"]["dimension"].is_object() && v["properties"]["unit"].is_object()
        ));
        assert!(variants
            .iter()
            .all(|v| v["properties"].get("Typed").is_none()));
        let required = library["payload_schema"]["$defs"]["Definition"]["required"]
            .as_array()
            .unwrap();
        assert!(required.contains(&json!("body")));
        assert!(!required.contains(&json!("visibility")));
        let passage = payload_schema(&World::new(), "corpus_passage.v1").unwrap();
        assert!(passage["payload_schema"]["properties"]["proactive_guidance"].is_object());
    }

    #[test]
    fn candidate_check_rejects_envelope_mismatch_before_payload_admission() {
        let mut asset = passage("synthetic").asset;
        asset.path_kind = "recipe_or_executable_asset".into();
        let error = check_candidate(
            &World::new(),
            CandidateCheck {
                catalog_queries: vec![],
                asset,
                driver_cases: vec![],
            },
        )
        .unwrap_err();
        let detail: Value = serde_json::from_str(&error).unwrap();
        assert_eq!(detail["error"], "invalid_knowledge_envelope");
        assert_eq!(detail["violations"][0]["pointer"], "/path_kind");
        assert_eq!(detail["violations"][0]["expected"], "passage");
    }

    #[test]
    fn candidate_and_installation_share_exact_runtime_tool_requirements() {
        let mut asset = passage("candidate").asset;
        asset.required_tool_ids = vec!["lookup_source_passage".into()];
        assert!(
            super::super::model_api::missing_knowledge_tools(&asset.required_tool_ids).is_empty()
        );
        assert!(check_candidate(
            &World::new(),
            CandidateCheck {
                asset: asset.clone(),
                driver_cases: vec![],
                catalog_queries: vec![]
            }
        )
        .is_ok());
        asset.required_tool_ids = vec!["invented_test_alias".into()];
        let expected = super::super::model_api::missing_knowledge_tools(&asset.required_tool_ids);
        let error = check_candidate(
            &World::new(),
            CandidateCheck {
                asset,
                driver_cases: vec![],
                catalog_queries: vec![],
            },
        )
        .unwrap_err();
        let error: Value = serde_json::from_str(&error).unwrap();
        assert_eq!(error["missing_required_tool_ids"], json!(expected));
    }

    #[test]
    fn candidate_protocol_is_discoverable_without_source() {
        let schema = serde_json::to_value(schemars::schema_for!(CandidateCheck)).unwrap();
        assert_eq!(
            schema["$defs"]["Asset"]["properties"]["schema"]["enum"],
            json!([SCHEMA])
        );
    }
    #[test]
    fn candidate_check_is_not_admission_and_rejects_private_content() {
        let asset = passage("candidate").asset;
        let checked = check_candidate(
            &World::new(),
            CandidateCheck {
                catalog_queries: vec![],
                asset: asset.clone(),
                driver_cases: vec![],
            },
        )
        .unwrap();
        assert_eq!(checked["installed"], false);
        assert_eq!(checked["released"], false);
        assert_eq!(checked["model_modified"], false);
        assert_eq!(
            checked["content_hash"],
            hex::encode(Sha256::digest(serde_json::to_vec(&asset).unwrap()))
        );
        let mut private = asset;
        private.contains_private_context = true;
        assert!(check_candidate(
            &World::new(),
            CandidateCheck {
                catalog_queries: vec![],
                asset: private,
                driver_cases: vec![]
            }
        )
        .is_err());
    }

    #[test]
    fn discovery_and_exact_reads_have_native_evidence_even_when_empty() {
        let mut world = World::new();
        let mut index = Index {
            schema: SCHEMA.into(),
            epoch: 1,
            assets: vec![],
            withdrawn_asset_ids: vec![],
            evaluation_scope: None,
            released: Some(true),
        };
        let empty = reconcile(&mut world, &index);
        assert_eq!(empty["assets"], json!([]));
        assert_eq!(empty["complete"], true);
        let log = evaluation::snapshot(&world);
        assert_eq!(
            log["records"][0]["event"]["operation"],
            "list_knowledge_assets"
        );
        assert_eq!(log["records"][0]["event"]["asset_count"], 0);
        assert_eq!(
            log["records"][0]["event"]["response_sha256"],
            hex::encode(Sha256::digest(serde_json::to_vec(&empty).unwrap()))
        );
        let admitted = passage("revision-read");
        index.assets.push(IndexEntry {
            content_hash: admitted.revision.clone(),
            asset: json!({"id":admitted.asset.id,"kind":admitted.asset.kind}),
            sequence: 1,
        });
        let discovered = reconcile(&mut world, &index);
        let inspected = inspect_observed(&mut world, admitted.clone());
        assert_eq!(inspected, inspect(&world, &admitted));
        assert!(world.get_resource::<InstalledAssets>().is_none());
        let log = evaluation::snapshot(&world);
        assert_eq!(log["records"].as_array().unwrap().len(), 3);
        assert_eq!(
            log["records"][1]["event"]["response_sha256"],
            hex::encode(Sha256::digest(serde_json::to_vec(&discovered).unwrap()))
        );
        let event = &log["records"][2]["event"];
        assert_eq!(event["operation"], "get_knowledge_asset");
        assert_eq!(event["content_hash"], "revision-read");
        assert_eq!(
            event["response_sha256"],
            hex::encode(Sha256::digest(serde_json::to_vec(&inspected).unwrap()))
        );
        assert_eq!(
            payload_schema(&World::new(), "candidate_runtime.v1").unwrap()
                ["knowledge_observation_operations"],
            json!(evaluation::LIFECYCLE_OPERATIONS)
        );
    }

    #[test]
    fn typed_passage_reads_require_exact_installed_revision_and_record_reference_use() {
        let mut world = World::new();
        world.init_resource::<evaluation::Observations>();
        let one = passage("revision-one");
        assert!(read_installed_passage(&world, one.clone()).is_err());
        install(&mut world, one.clone()).unwrap();
        let read = read_installed_passage(&world, one.clone()).unwrap();
        assert_eq!(read["content_hash"], "revision-one");
        assert_eq!(read["text"], one.asset.payload["text"]);
        assert_eq!(read["released"], true);
        let snapshot = evaluation::snapshot(&world);
        let event = &snapshot["records"][1]["event"];
        assert_eq!(event["operation"], "lookup_source_passage");
        assert_eq!(event["asset_kind"], "corpus_passage.v1");
        assert_eq!(event["content_hash"], "revision-one");
        assert_eq!(
            event["response_sha256"],
            hex::encode(Sha256::digest(serde_json::to_vec(&read).unwrap()))
        );
        let two = passage("revision-two");
        assert!(read_installed_passage(&world, two.clone()).is_err());
        install(&mut world, two.clone()).unwrap();
        assert!(read_installed_passage(&world, one.clone()).is_err());
        assert_eq!(
            read_installed_passage(&world, two.clone()).unwrap()["content_hash"],
            "revision-two"
        );
        let mut wrong = two;
        wrong.asset.kind = "recipe.v1".into();
        assert!(read_installed_passage(&world, wrong).is_err());
        let mut staged = one;
        staged.scope_sha256 = Some("scope".into());
        install(&mut world, staged.clone()).unwrap();
        assert_eq!(
            read_installed_passage(&world, staged).unwrap()["released"],
            false
        );
    }

    #[test]
    fn replacement_and_withdrawal_update_only_shared_registries() {
        let mut world = World::new();
        let entity = world.spawn_empty().id();
        install(&mut world, passage("revision-one")).unwrap();
        install(&mut world, passage("revision-two")).unwrap();
        let registry = world.resource::<super::super::corpus_gap::CorpusPassageRegistry>();
        assert_eq!(
            registry
                .get(&crate::capability_registry::PassageRef(
                    "test.dynamic.passage".into()
                ))
                .unwrap()
                .text,
            "revision-two"
        );
        let index = Index {
            schema: SCHEMA.into(),
            epoch: 3,
            evaluation_scope: None,
            released: None,
            assets: vec![],
            withdrawn_asset_ids: vec!["test.dynamic.passage".into()],
        };
        let result = reconcile(&mut world, &index);
        assert_eq!(result["removed"], json!(["test.dynamic.passage"]));
        assert!(world.get_entity(entity).is_ok());
        assert!(world
            .resource::<super::super::corpus_gap::CorpusPassageRegistry>()
            .get(&crate::capability_registry::PassageRef(
                "test.dynamic.passage".into()
            ))
            .is_none());
    }
    #[test]
    fn invalid_update_preserves_previous_revision() {
        let mut world = World::new();
        install(&mut world, passage("revision-one")).unwrap();
        let mut invalid = passage("revision-two");
        invalid.asset.payload["license"] = Value::Null;
        assert!(install(&mut world, invalid).is_err());
        assert_eq!(
            world.resource::<InstalledAssets>().0["test.dynamic.passage"].revision,
            "revision-one"
        );
    }
    #[test]
    fn dynamic_release_cannot_overwrite_private_passage() {
        let mut world = World::new();
        world.init_resource::<super::super::corpus_gap::CorpusPassageRegistry>();
        let private = decode(passage("private").asset.payload).unwrap();
        world
            .resource_mut::<super::super::corpus_gap::CorpusPassageRegistry>()
            .register_private(private)
            .unwrap();
        assert!(install(&mut world, passage("shared")).is_err());
        assert!(world.get_resource::<InstalledAssets>().is_none());
    }

    #[test]
    fn catalog_numeric_equality_preserves_large_integer_precision() {
        assert!(catalog_value_equal(&json!(7), &json!(7.0)));
        assert!(catalog_value_equal(&json!(-7), &json!(-7.0)));
        assert!(catalog_value_equal(&json!({"a":[7]}), &json!({"a":[7.0]})));
        assert!(!catalog_value_equal(
            &json!(9007199254740993u64),
            &json!(9007199254740992.0)
        ));
        assert!(!catalog_value_equal(
            &json!(u64::MAX),
            &json!(18446744073709551616.0)
        ));
        assert!(!catalog_value_equal(
            &json!(i64::MIN),
            &json!(-9223372036854777856.0)
        ));
        assert!(!catalog_value_equal(&json!(7), &json!(7.5)));
        assert_eq!(json_type(&json!(7.0)), "integer");
        assert_eq!(json_type(&json!(7.5)), "number");
    }

    #[test]
    fn candidate_catalog_queries_use_native_filters_without_admission() {
        let mut candidate = passage("catalog-r1");
        candidate.asset.id = "test.catalog".into();
        candidate.asset.kind = "catalog.v1".into();
        candidate.asset.path_kind = "catalog".into();
        candidate.asset.payload = json!({"id":"test.catalog","label":"Synthetic catalog",
        "description":"Synthetic contract fixture","category":{"kind":"Other","value":"fixture"},
        "region":"scope-A","license":{"kind":"Cc0"},"source_version":"one","rows":[{
            "row_id":"row-one","category":{"kind":"Other","value":"fixture"},
            "data":{"size":7,"label":"sample"},
            "provenance":{"source":"Synthetic fixture","source_version":"one","jurisdiction":"scope-A",
                "ingested_at":0,"license":{"kind":"Cc0"},"backlink":null,"supersedes":[]}
        }]});
        let run = |filters: Value| {
            check_candidate(
                &World::new(),
                CandidateCheck {
                    asset: candidate.asset.clone(),
                    driver_cases: vec![],
                    catalog_queries: serde_json::from_value(filters).unwrap(),
                },
            )
        };
        let checked = run(json!([{"size":7},{"size":8}])).unwrap();
        assert_eq!(checked["catalog_cases"][0]["row_count"], 1);
        assert_eq!(checked["catalog_cases"][0]["rows"][0]["data"]["size"], 7);
        assert_eq!(checked["catalog_cases"][1]["row_count"], 0);
        assert_eq!(checked["catalog_cases"][1]["rows"], json!([]));
        assert_eq!(checked["installed"], false);
        assert_eq!(checked["released"], false);
        assert_eq!(checked["model_modified"], false);
        let mut world = World::new();
        install(&mut world, candidate.clone()).unwrap();
        let native = super::super::model_api::handle_catalog_query(
            &world,
            "test.catalog".into(),
            json!({"size":7}),
        )
        .unwrap();
        assert_eq!(
            checked["catalog_cases"][0]["response_sha256"],
            hex::encode(Sha256::digest(
                serde_json::to_vec(&serde_json::to_value(&native).unwrap()).unwrap()
            ))
        );
        assert!(run(json!([{"unknown":1}])).is_err());
        assert!(run(json!([{"size":"wrong-type"}])).is_err());
        assert!(run(json!(vec![json!({}); 17])).is_err());
        assert!(check_candidate(
            &World::new(),
            CandidateCheck {
                asset: passage("other").asset,
                driver_cases: vec![],
                catalog_queries: vec![BTreeMap::new()]
            }
        )
        .is_err());
        let advertised = payload_schema(&World::new(), "catalog.v1").unwrap();
        assert_eq!(
            advertised["candidate_checks"]["catalog.v1"]["query_schema"]["items"]["type"],
            "object"
        );
        assert_eq!(
            payload_schema(&World::new(), "candidate_runtime.v1").unwrap()["candidate_checks"],
            advertised["candidate_checks"]
        );
    }

    #[test]
    fn dynamic_catalog_filters_and_scope_are_explicit_and_revision_bound() {
        let mut candidate = passage("catalog-r1");
        candidate.asset.id = "test.catalog".into();
        candidate.asset.kind = "catalog.v1".into();
        candidate.asset.path_kind = "catalog".into();
        candidate.asset.payload = json!({"id":"test.catalog","label":"Synthetic catalog",
        "description":"Synthetic contract fixture","category":{"kind":"Other","value":"fixture"},
        "region":"scope-A","license":{"kind":"Cc0"},"source_version":"one","rows":[{
            "row_id":"row-one","category":{"kind":"Other","value":"fixture"},
            "data":{"size":7,"label":"sample"},
            "provenance":{"source":"Synthetic fixture","source_version":"one","jurisdiction":"scope-A",
                "ingested_at":0,"license":{"kind":"Cc0"},"backlink":null,"supersedes":[]}
        }]});
        let mut world = World::new();
        world.init_resource::<evaluation::Observations>();
        install(&mut world, candidate.clone()).unwrap();
        let contract = catalog_query_contract(&world, "test.catalog");
        assert_eq!(
            contract["filter_schema"]["properties"]["size"]["type"],
            json!(["integer"])
        );
        assert!(contract["filter_schema"]["properties"]["region"].is_null());
        for invalid in [
            json!({"region":"scope-A"}),
            json!({"size":"7"}),
            json!({"typo":7}),
            Value::Null,
        ] {
            assert!(crate::plugins::model_api::handle_catalog_query(
                &world,
                "test.catalog".into(),
                invalid
            )
            .is_err());
        }
        for (filter, count) in [
            (json!({}), 1),
            (json!({"size":7}), 1),
            (json!({"size":7.0}), 1),
            (json!({"size":8}), 0),
        ] {
            assert_eq!(
                crate::plugins::model_api::handle_catalog_query(
                    &world,
                    "test.catalog".into(),
                    filter
                )
                .unwrap()
                .len(),
                count
            );
        }
        for (scope, decision) in [
            ("scope-A", "declared"),
            ("scope-B", "not_declared"),
            ("SCOPE-A", "not_declared"),
        ] {
            let response = probe_catalog_scope(&world, "test.catalog", scope).unwrap();
            assert_eq!(response["decision"], decision);
            assert_eq!(response["content_hash"], "catalog-r1");
            assert_eq!(response["asset_id"], "test.catalog");
            assert_eq!(response["compatibility_established"], false);
            let snapshot = evaluation::snapshot(&world);
            let event = &snapshot["records"].as_array().unwrap().last().unwrap()["event"];
            assert_eq!(event["operation"], "catalog_scope_probe");
            assert_eq!(event["requested_scope"], scope);
            assert_eq!(event["decision"], decision);
            assert!(event["response_sha256"].as_str().unwrap().len() == 64);
        }
        assert!(probe_catalog_scope(&world, "missing", "scope-A").is_err());
        assert!(probe_catalog_scope(&world, "test.catalog", " ").is_err());
        candidate.revision = "catalog-r2".into();
        candidate.asset.payload["region"] = Value::Null;
        candidate.asset.payload["rows"][0]["data"] = json!({"new_field":true});
        install(&mut world, candidate).unwrap();
        assert!(validate_catalog_filter(&world, "test.catalog", &json!({"size":7})).is_err());
        assert!(
            validate_catalog_filter(&world, "test.catalog", &json!({"new_field":true})).is_ok()
        );
        let result = probe_catalog_scope(&world, "test.catalog", "scope-A").unwrap();
        assert_eq!(result["decision"], "unspecified");
        assert_eq!(result["content_hash"], "catalog-r2");
    }

    #[test]
    fn corpus_catalog_replaces_a_compiled_catalog_with_the_same_id() {
        use crate::capability_registry::{CapabilityRegistry, CatalogProviderId};
        let mut candidate = passage("catalog-one");
        candidate.asset.id = "test.catalog".into();
        candidate.asset.kind = "catalog.v1".into();
        candidate.asset.path_kind = "catalog".into();
        candidate.asset.payload = json!({"id":"test.catalog","label":"Synthetic catalog",
            "description":"Admission unit fixture","category":{"kind":"Other","value":"fixture"},
            "region":null,"license":{"kind":"Cc0"},"source_version":"one","rows":[]});
        let mut world = World::new();
        world.init_resource::<evaluation::Observations>();
        install(&mut world, candidate.clone()).unwrap();
        let rows = crate::plugins::model_api::handle_catalog_query(
            &world,
            "test.catalog".into(),
            json!({}),
        )
        .unwrap();
        assert!(rows.is_empty());
        let observations = evaluation::snapshot(&world);
        assert_eq!(observations["records"][0]["event"]["operation"], "install");
        assert_eq!(
            observations["records"][1]["event"]["content_hash"],
            "catalog-one"
        );
        assert_eq!(
            observations["records"][1]["event"]["operation"],
            "catalog_query"
        );
        assert_eq!(observations["records"][1]["event"]["row_count"], 0);
        candidate.asset.payload["source_version"] = json!("two");
        install(&mut world, candidate.clone()).unwrap();
        // A corpus revision replaces a compiled catalog with the same id.
        world.remove_resource::<InstalledAssets>();
        candidate.asset.payload["source_version"] = json!("migrated-from-compiled");
        install(&mut world, candidate).unwrap();
        assert_eq!(
            world
                .resource::<CapabilityRegistry>()
                .catalog_provider_descriptor(&CatalogProviderId("test.catalog".into()))
                .unwrap()
                .source_version,
            "migrated-from-compiled"
        );
        assert!(world.get_resource::<InstalledAssets>().is_some());
    }
}

#[path = "knowledge_candidate.rs"]
pub mod candidate_runtime;
