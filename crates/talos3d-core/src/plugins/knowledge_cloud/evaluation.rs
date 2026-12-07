//! Host-owned scoped admission and bounded runtime evidence. No MCP setter.
use super::*;
use std::sync::Mutex;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub manifest_sha256: String,
    pub contract_sha256: String,
    pub slot_id: String,
    pub nonce: String,
    pub arm: String,
    pub native_instance_id: String,
}
impl Scope {
    pub fn digest(&self) -> String {
        digest(&serde_json::to_value(self).unwrap())
    }
}
// Do not derive Debug/Serialize: credentials and arm labels stay host-private.
#[derive(Resource, Clone)]
pub struct Connection {
    pub corpus: AgentCorpusConnection,
    pub scope: Scope,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    base_url: String,
    bearer_token: String,
    trusted_public_keys: Vec<String>,
    evaluation_scope: Scope,
}
fn hash(v: &str) -> bool {
    v.len() == 64
        && v.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn parse(raw: &str, instance: &str) -> Result<Connection, String> {
    if raw.len() > 8192 {
        return Err("Evaluation configuration exceeds bound".into());
    }
    let c: Config = serde_json::from_str(raw).map_err(|_| "Invalid evaluation configuration")?;
    let valid_url = c
        .base_url
        .strip_prefix("http://127.0.0.1:")
        .and_then(|s| s.split_once("/v1/evaluation-stage/"))
        .is_some_and(|(port, attempt)| {
            port.parse::<u16>().is_ok_and(|p| p > 0)
                && uuid::Uuid::parse_str(attempt).is_ok_and(|id| id.to_string() == attempt)
        });
    if !valid_url
        || c.bearer_token.is_empty()
        || c.bearer_token.len() > 4096
        || c.trusted_public_keys.is_empty()
        || c.trusted_public_keys.len() > 8
        || !c.trusted_public_keys.iter().all(|k| hash(k))
        || !hash(&c.evaluation_scope.manifest_sha256)
        || !hash(&c.evaluation_scope.contract_sha256)
        || !hash(&c.evaluation_scope.nonce)
        || !matches!(c.evaluation_scope.arm.as_str(), "baseline" | "candidate")
        || c.evaluation_scope.slot_id.is_empty()
        || c.evaluation_scope.slot_id.len() > 128
        || c.evaluation_scope.native_instance_id != instance
    {
        return Err(
            "Evaluation requires an exact loopback stage, scope, instance and signing key".into(),
        );
    }
    Ok(Connection {
        corpus: AgentCorpusConnection {
            base_url: c.base_url,
            bearer_token: Some(c.bearer_token),
            trusted_public_keys: c.trusted_public_keys,
        },
        scope: c.evaluation_scope,
    })
}
/// Whether this build honors `TALOS3D_EVALUATION_KNOWLEDGE_CONNECTION`.
pub(crate) const EVALUATION_ENVIRONMENT_ENABLED: bool = cfg!(feature = "model-api-dev-hooks");
/// Invalid opt-in stops MCP startup, never falls back to ordinary admission.
#[cfg(not(target_arch = "wasm32"))]
pub fn from_environment(instance: &str) -> Result<Option<Connection>, String> {
    // Acceptance wiring: commercial builds never read it, so the environment
    // cannot redirect ordinary admission to a scoped evaluation service.
    if !EVALUATION_ENVIRONMENT_ENABLED {
        return Ok(None);
    }
    let Some(raw) = std::env::var_os("TALOS3D_EVALUATION_KNOWLEDGE_CONNECTION") else {
        return Ok(None);
    };
    if std::env::var("TALOS3D_PROJECT_AUTO_CONNECT").as_deref() != Ok("0")
        || !std::env::var("TALOS3D_STATE_DIR").is_ok_and(|p| std::path::Path::new(&p).is_absolute())
    {
        return Err("Evaluation requires isolated state and disabled project auto-connect".into());
    }
    parse(
        raw.to_str()
            .ok_or("Invalid evaluation configuration encoding")?,
        instance,
    )
    .map(Some)
}
pub fn validate_index(index: &Index, expected: Option<&Scope>) -> Result<(), String> {
    match expected {
        None if index.evaluation_scope.is_none() && index.released != Some(false) => Ok(()),
        Some(scope)
            if index.evaluation_scope.as_ref() == Some(scope)
                && index.released == Some(false)
                && index.assets.iter().all(|e| {
                    e.asset["asset_kind"].as_str().is_some_and(|kind| {
                        talos3d_knowledge_protocol::portable_path_kind(kind).is_some()
                    })
                }) =>
        {
            Ok(())
        }
        _ => Err(
            "Knowledge index scope mismatch; evaluation content is not a production release".into(),
        ),
    }
}
#[derive(Resource, Default)]
pub struct Observations(Mutex<Log>);
#[derive(Default)]
struct Log {
    records: Vec<Value>,
    head: String,
    overflow: bool,
}
fn digest(v: &Value) -> String {
    hex::encode(Sha256::digest(serde_json::to_vec(v).unwrap()))
}
pub const LIFECYCLE_OPERATIONS: [&str; 4] = [
    "list_knowledge_assets",
    "get_knowledge_asset",
    "install",
    "catalog_query",
];

pub fn record(world: &World, event: Value) {
    let Some(log) = world.get_resource::<Observations>() else {
        return;
    };
    let mut log = log.0.lock().expect("knowledge observation lock");
    if log.records.len() >= 256 {
        log.overflow = true;
        return;
    }
    let item = json!({"sequence":log.records.len()+1,"previous_sha256":log.head,"event":event});
    log.head = digest(&item);
    log.records.push(item);
}
/// Record that a verification tool inspected elements an installed corpus
/// asset authored, one event per exact revision, so the runtime chain links
/// discovery, installation and execution to the checks run on the output.
/// An empty `element_ids` means a whole-scene check.
pub fn verification(world: &World, tool: &str, element_ids: &[u64], result: &Value) {
    use crate::plugins::{identity::ElementId, refinement::AuthoringProvenance};
    if world.get_resource::<Observations>().is_none() {
        return;
    }
    let mut inspected: BTreeMap<(String, String, String), Vec<u64>> = BTreeMap::new();
    let Some(mut query) = world.try_query::<(&ElementId, &AuthoringProvenance)>() else {
        return;
    };
    for (id, provenance) in query.iter(world) {
        let Some(revision) = &provenance.knowledge_revision else {
            continue;
        };
        if element_ids.is_empty() || element_ids.contains(&id.0) {
            inspected
                .entry((
                    revision.asset_id.clone(),
                    revision.asset_kind.clone(),
                    revision.content_hash.clone(),
                ))
                .or_default()
                .push(id.0);
        }
    }
    let response_sha256 = digest(result);
    for ((asset_id, asset_kind, content_hash), mut ids) in inspected {
        ids.sort_unstable();
        record(
            world,
            json!({"operation":"verification","tool":tool,"asset_id":asset_id,
                "asset_kind":asset_kind,"content_hash":content_hash,
                "inspected_element_ids":ids,"response_sha256":response_sha256}),
        );
    }
}

pub fn catalog_query(world: &World, provider: &str, filter: &Value, result: &Value) {
    let installed = world.get_resource::<InstalledAssets>().and_then(|assets| {
        assets
            .0
            .iter()
            .find(|(_, a)| a.kind == "catalog.v1" && a.runtime_id == provider)
    });
    record(
        world,
        json!({"operation":"catalog_query","provider_id":provider,
        "asset_id":installed.map(|(id,_)|id),"content_hash":installed.map(|(_,a)|&a.revision),
        "request_sha256":digest(filter),"response_sha256":digest(result),"row_count":result.as_array().map(Vec::len)}),
    );
}
/// Successful native execution is evidence of use, not a geometric verdict.
/// An agent cannot supply the installed revision or write this observation.
pub fn asset_execution(
    world: &World,
    kind: &str,
    runtime_id: &str,
    operation: &str,
    request: &Value,
    result: &Value,
) {
    let Some((id, asset)) = world
        .get_resource::<InstalledAssets>()
        .and_then(|assets| assets.by_runtime(kind, runtime_id))
    else {
        return;
    };
    let mut event = json!({"operation":operation, "asset_id":id,
        "asset_kind":kind, "content_hash":asset.revision,
        "request_sha256":digest(request), "response_sha256":digest(result),
        "execution_succeeded":true});
    // Bind authored elements to the exact revision that produced them, so a
    // reviewer need not infer provenance from request/response hashes.
    let ids = authored_element_ids(result);
    if !ids.is_empty() {
        event["authored_element_ids"] = json!(ids);
    }
    record(world, event);
}
/// Element ids reported by any executable path's result shape.
fn authored_element_ids(result: &Value) -> Vec<u64> {
    let mut ids: Vec<u64> = ["element_id", "root_element_id", "group_element_id"]
        .iter()
        .filter_map(|key| result[key].as_u64())
        .chain(
            ["element_ids", "created_element_ids"]
                .iter()
                .filter_map(|key| result[key].as_array())
                .flatten()
                .filter_map(Value::as_u64),
        )
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}
pub fn catalog_scope_probe(world: &World, provider: &str, requested: &str, result: &Value) {
    record(
        world,
        json!({"operation":"catalog_scope_probe","provider_id":provider,"requested_scope":requested,
        "declared_scope":result["declared_scope"],"decision":result["decision"],"comparison":result["comparison"],
        "asset_id":result["asset_id"],"content_hash":result["content_hash"],
        "request_sha256":digest(&json!({"provider_id":provider,"requested_scope":requested})),"response_sha256":digest(result)}),
    );
}
pub fn snapshot(world: &World) -> Value {
    let Some(log) = world.get_resource::<Observations>() else {
        return json!({"complete":false});
    };
    let log = log.0.lock().expect("knowledge observation lock");
    json!({"schema":"talos3d.knowledge-observations.v1","complete":!log.overflow,
        "records":log.records,"head_sha256":log.head})
}
#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> Value {
        json!({"base_url":"http://127.0.0.1:1234/v1/evaluation-stage/00000000-0000-0000-0000-000000000001",
            "bearer_token":"synthetic","trusted_public_keys":["ab".repeat(32)],
            "evaluation_scope":{"manifest_sha256":"aa".repeat(32),"contract_sha256":"bb".repeat(32),
                "slot_id":"opaque-1","nonce":"cc".repeat(32),"arm":"candidate","native_instance_id":"test-native"}})
    }
    #[test]
    fn host_scope_is_exact_and_loopback_only() {
        let original = config();
        assert!(parse(&original.to_string(), "test-native").is_ok());
        assert!(parse(&original.to_string(), "other").is_err());
        for url in [
            "https://example.com/stage",
            "http://127.0.0.1.evil:1234/v1/evaluation-stage/00000000-0000-0000-0000-000000000001",
            "http://127.0.0.1:0/v1/evaluation-stage/00000000-0000-0000-0000-000000000001",
        ] {
            let mut c = original.clone();
            c["base_url"] = json!(url);
            assert!(parse(&c.to_string(), "test-native").is_err());
        }
    }
    #[test]
    fn production_rejects_stage_and_every_binding_is_checked() {
        let scope = parse(&config().to_string(), "test-native").unwrap().scope;
        let mut index = Index {
            schema: SCHEMA.into(),
            epoch: 1,
            assets: vec![],
            withdrawn_asset_ids: vec![],
            evaluation_scope: Some(scope.clone()),
            released: Some(false),
        };
        assert!(validate_index(&index, None).is_err());
        assert!(validate_index(&index, Some(&scope)).is_ok());
        for field in [
            "manifest_sha256",
            "contract_sha256",
            "slot_id",
            "nonce",
            "arm",
            "native_instance_id",
        ] {
            let mut changed = serde_json::to_value(&scope).unwrap();
            changed[field] = json!("changed");
            index.evaluation_scope = Some(serde_json::from_value(changed).unwrap());
            assert!(validate_index(&index, Some(&scope)).is_err());
        }
        index.evaluation_scope = Some(scope.clone());
        index.released = Some(true);
        assert!(validate_index(&index, Some(&scope)).is_err());
        index.evaluation_scope = None;
        index.released = None;
        assert!(validate_index(&index, None).is_ok());
        assert!(validate_index(&index, Some(&scope)).is_err());
    }
    #[test]
    fn staged_portable_kinds_preserve_scope_and_unknown_kinds_fail() {
        let scope = parse(&config().to_string(), "test-native").unwrap().scope;
        let mut index = Index {
            schema: SCHEMA.into(),
            epoch: 1,
            assets: vec![],
            withdrawn_asset_ids: vec![],
            evaluation_scope: Some(scope.clone()),
            released: Some(false),
        };
        for kind in [
            "catalog.v1",
            "recipe.v1",
            "parametric_type.v1",
            "definition_library.v1",
            "corpus_passage.v1",
            "element_class.v1",
            "generation_prior.v1",
            "assembly_type.v1",
            "relation_type.v1",
            "assembly_pattern.v1",
            "concept_graph.v1",
        ] {
            index.assets.push(IndexEntry {
                content_hash: "a".repeat(64),
                asset: json!({"asset_kind":kind}),
                sequence: 1,
            });
            assert!(validate_index(&index, Some(&scope)).is_ok());
            assert!(validate_index(&index, None).is_err());
        }
        index.assets[0].asset["asset_kind"] = json!("native_fn_ref");
        assert!(validate_index(&index, Some(&scope)).is_err());
    }
    #[test]
    fn execution_witness_requires_installed_kind_and_binds_native_revision() {
        let mut world = World::new();
        world.init_resource::<Observations>();
        asset_execution(
            &world,
            "recipe.v1",
            "test",
            "instantiate_recipe",
            &json!({}),
            &json!({}),
        );
        assert_eq!(snapshot(&world)["records"].as_array().unwrap().len(), 0);
        world.init_resource::<InstalledAssets>();
        world.resource_mut::<InstalledAssets>().0.insert(
            "asset.test".into(),
            InstalledAsset {
                revision: "b".repeat(64),
                kind: "recipe.v1".into(),
                runtime_id: "test".into(),
                catalog_contract: None,
                owned_payload: None,
                released: true,
            },
        );
        asset_execution(
            &world,
            "parametric_type.v1",
            "test",
            "parametric.create",
            &json!({}),
            &json!({}),
        );
        assert_eq!(snapshot(&world)["records"].as_array().unwrap().len(), 0);
        asset_execution(
            &world,
            "recipe.v1",
            "test",
            "instantiate_recipe",
            &json!({"input":1}),
            &json!({"result":2}),
        );
        let value = snapshot(&world);
        let event = &value["records"][0]["event"];
        assert_eq!(event["content_hash"], "b".repeat(64));
        assert_eq!(event["asset_id"], "asset.test");
        assert_eq!(event["request_sha256"], digest(&json!({"input":1})));
        assert_eq!(event["response_sha256"], digest(&json!({"result":2})));
        assert!(event.get("authored_element_ids").is_none());
        let result = json!({"root_element_id":7,"group_element_id":9,"created_element_ids":[8,7]});
        asset_execution(
            &world,
            "recipe.v1",
            "test",
            "instantiate_recipe",
            &json!({}),
            &result,
        );
        let value = snapshot(&world);
        assert_eq!(
            value["records"][1]["event"]["authored_element_ids"],
            json!([7, 8, 9])
        );
    }
    #[test]
    fn verification_links_checks_to_the_revisions_that_authored_the_inspected_elements() {
        use crate::plugins::{
            identity::ElementId,
            refinement::{AuthoringProvenance, KnowledgeRevisionRef},
        };
        let mut world = World::new();
        world.init_resource::<Observations>();
        let revision = |hash: &str| AuthoringProvenance {
            knowledge_revision: Some(KnowledgeRevisionRef {
                asset_id: "cladding".into(),
                asset_kind: "recipe.v1".into(),
                content_hash: hash.into(),
            }),
            ..Default::default()
        };
        world.spawn((ElementId(1), revision("r1")));
        world.spawn((ElementId(2), revision("r1")));
        world.spawn((ElementId(3), AuthoringProvenance::default()));
        verification(&world, "check_overlaps", &[2, 3], &json!({"overlaps":[]}));
        verification(&world, "check_floating", &[3], &json!({}));
        let records = snapshot(&world)["records"].clone();
        assert_eq!(
            records.as_array().unwrap().len(),
            1,
            "hand-authored checks record nothing"
        );
        let event = &records[0]["event"];
        assert_eq!(event["operation"], "verification");
        assert_eq!(event["content_hash"], "r1");
        assert_eq!(event["inspected_element_ids"], json!([2]));
    }
    #[test]
    fn bounded_observations_fail_closed_on_overflow() {
        let mut world = World::new();
        world.init_resource::<Observations>();
        record(&world, json!({"operation":"unit"}));
        let v = snapshot(&world);
        assert_eq!(v["head_sha256"], digest(&v["records"][0]));
        for _ in 0..256 {
            record(&world, json!({}));
        }
        assert_eq!(snapshot(&world)["complete"], false);
        assert_eq!(snapshot(&world)["records"].as_array().unwrap().len(), 256);
    }
}
