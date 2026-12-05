//! Golden vectors, mutation matrix, and reproducibility tests for the
//! canonical Definition encoding (PP-231 criteria 1, 2, and 6).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{json, Value};

use super::*;
use crate::plugins::materials::MaterialAssignment;
use crate::plugins::units::{ParameterUnit, Unit};

const GOLDEN_PATH: &str = "tests/fixtures/definition_identity/golden_vectors.json";
const CHILD_ENV: &str = "TALOS3D_DEFINITION_IDENTITY_CHILD";

fn digest_of(label: &str) -> ContentHash {
    ContentHash::blake3(label.as_bytes())
}

/// Digests the fixtures give to their dependencies.
fn dependency_table() -> BTreeMap<String, ContentHash> {
    ["frame.sash", "frame.casing", "hardware.lock"]
        .into_iter()
        .map(|id| (id.to_owned(), digest_of(id)))
        .collect()
}

fn resolver(
    table: &BTreeMap<String, ContentHash>,
) -> impl Fn(&DefinitionId) -> Option<ContentHash> + '_ {
    move |id| table.get(id.as_str()).cloned()
}

fn minimal_json() -> Value {
    json!({
        "id": "def.minimal",
        "name": "Minimal",
        "definition_kind": "Solid",
        "definition_version": 1,
        "interface": { "parameters": [] },
        "body": { "schema_version": 1, "evaluators": [], "representations": [] },
        "domain_data": null
    })
}

fn rich_json() -> Value {
    json!({
        "id": "def.rich",
        "base_definition_id": "frame.casing",
        "name": "Rich window",
        "definition_kind": "Solid",
        "definition_version": 7,
        "visibility": "public_variant",
        "interface": {
            "parameters": [
                {
                    "name": "width", "param_type": "Numeric", "default_value": 0.9,
                    "override_policy": "Overridable",
                    "metadata": {
                        "unit": serde_json::to_value(ParameterUnit::typed(Unit::M)).unwrap(),
                        "min": 0.3, "max": 3.0, "step": 0.05, "category": "size",
                        "scale_behavior": "scale_with_occurrence"
                    }
                },
                {
                    "name": "height", "param_type": "Numeric", "default_value": 1.2,
                    "override_policy": "Locked", "geometry_affecting": true,
                    "metadata": {}
                },
                {
                    "name": "finish", "param_type": { "Enum": ["white", "oak"] },
                    "default_value": "white", "override_policy": "Required",
                    "geometry_affecting": false, "metadata": { "category": "style" }
                },
                {
                    "name": "has_lock", "param_type": "Boolean", "default_value": true,
                    "override_policy": "Overridable", "metadata": {}
                }
            ],
            "void_declaration": serde_json::to_value(
                crate::plugins::modeling::void_declaration::VoidDeclaration::rectangular("width", "height")
            ).unwrap()
        },
        "body": {
            "schema_version": 1,
            "evaluators": [
                { "RectangularExtrusion": {
                    "width_param": "width", "depth_param": "height", "height_param": "height" } }
            ],
            "representations": [
                { "kind": "PrimaryGeometry", "role": "Body", "lod": "Detailed", "update_policy": "OnDemand" },
                { "kind": "Annotation", "role": { "Custom": "plan_symbol" } }
            ],
            "compound": {
                "child_slots": [
                    {
                        "slot_id": "sash", "role": "operable_leaf", "definition_id": "frame.sash",
                        "parameter_bindings": [
                            { "target_param": "width",
                              "expr": { "expr_kind": "reference", "path": "width" } }
                        ],
                        "transform_binding": {
                            "translation": [
                                { "expr_kind": "literal", "value": 0.0 },
                                { "expr_kind": "literal", "value": 0.025 },
                                { "expr_kind": "literal", "value": 1e-7 }
                            ],
                            "translation_unit": serde_json::to_value(Unit::M).unwrap()
                        }
                    },
                    {
                        "slot_id": "lock", "role": "hardware", "definition_id": "hardware.lock",
                        "suppression_expr": { "expr_kind": "reference", "path": "has_lock" }
                    }
                ],
                "anchors": [ { "id": "centre", "kind": "origin" } ],
                "derived_parameters": [
                    {
                        "name": "area", "param_type": "Numeric",
                        "expr": { "expr_kind": "literal", "value": 1.08 },
                        "dependencies": ["width", "height"]
                    }
                ],
                "constraints": [
                    {
                        "id": "wide_enough",
                        "expr": { "expr_kind": "reference", "path": "width" },
                        "dependencies": ["width"],
                        "severity": "Warning",
                        "message": "Window is narrow"
                    }
                ]
            }
        },
        "material_assignment": serde_json::to_value(MaterialAssignment::new("oak")).unwrap(),
        "domain_data": {
            "vendor": { "sku": "W-1", "tags": ["a", "b"], "ratio": 0.30000000000000004, "big": 1e300 },
            "note": "caf\u{e9} \u{1f600}"
        }
    })
}

/// `rich_json` plus versioned semantic references on the Definition and on a
/// parameter descriptor, deliberately authored out of canonical order.
fn referenced_json() -> Value {
    let mut value = rich_json();
    value["semantic_references"] = json!([
        { "authority": "dict.example/ifc", "code": "IfcWindow", "version": "4.3" },
        { "authority": "dict.example/bsdd", "code": "window", "version": "2024-01" },
        { "authority": "dict.example/ifc", "code": "IfcWindow", "version": "4.0" }
    ]);
    value["interface"]["parameters"][0]["metadata"]["semantic_references"] = json!([
        { "authority": "dict.example/bsdd", "code": "overall-width", "version": "2024-01" }
    ]);
    value
}

fn definition(value: &Value) -> Definition {
    serde_json::from_value(value.clone()).expect("fixture deserializes as a Definition")
}

fn digest(value: &Value) -> ContentHash {
    let table = dependency_table();
    definition(value)
        .semantic_digest(resolver(&table))
        .expect("fixture digest")
}

/// Reconstruct every JSON object with reversed key insertion order.
fn reverse_maps(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .rev()
                .map(|(k, v)| (k.clone(), reverse_maps(v)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(reverse_maps).collect()),
        other => other.clone(),
    }
}

// --- golden vectors (criterion 6) ----------------------------------------

struct Vector {
    name: &'static str,
    definition: Value,
}

fn vectors() -> Vec<Vector> {
    vec![
        Vector {
            name: "minimal",
            definition: minimal_json(),
        },
        Vector {
            name: "rich_with_dependencies",
            definition: rich_json(),
        },
        Vector {
            name: "rich_with_semantic_references",
            definition: referenced_json(),
        },
    ]
}

fn golden_file() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(GOLDEN_PATH)
}

fn compute_golden() -> Value {
    let table = dependency_table();
    let entries: Vec<Value> = vectors()
        .into_iter()
        .map(|vector| {
            let def = definition(&vector.definition);
            let bytes = def
                .canonical_semantic_bytes(resolver(&table))
                .expect("golden vector encodes");
            json!({
                "name": vector.name,
                "definition": vector.definition,
                "dependency_digests": table,
                "canonical": String::from_utf8(bytes.clone()).expect("canonical UTF-8"),
                "digest": ContentHash::blake3(&bytes),
            })
        })
        .collect();
    json!({
        "schema": DEFINITION_CANONICAL_SCHEMA,
        "description": "Input Definition wire JSON plus the dependency digests a resolver supplies; `canonical` is the exact byte string (RFC 8785 rules over the semantic projection) and `digest` is blake3 of those bytes. Regenerate only for a schema bump: TALOS3D_UPDATE_GOLDEN=1 cargo test -p talos3d-core definition_identity::tests::golden",
        "vectors": entries,
    })
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn golden_vectors_pin_the_encoding_contract() {
    let computed = compute_golden();
    if std::env::var_os("TALOS3D_UPDATE_GOLDEN").is_some() {
        let mut text = serde_json::to_string_pretty(&computed).expect("golden JSON");
        text.push('\n');
        std::fs::write(golden_file(), text).expect("write golden file");
        return;
    }
    let stored: Value =
        serde_json::from_str(&std::fs::read_to_string(golden_file()).expect("golden file exists"))
            .expect("golden file is JSON");
    assert_eq!(
        stored, computed,
        "canonical encoding drifted from the committed golden vectors; \
         an intentional change needs a new schema string"
    );
}

/// Verifies the committed bytes alone (no regeneration), including on wasm32.
#[test]
fn committed_golden_vectors_reproduce_from_their_inputs() {
    let stored: Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/definition_identity/golden_vectors.json"
    ))
    .expect("golden file is JSON");
    assert_eq!(stored["schema"], DEFINITION_CANONICAL_SCHEMA);
    let vectors = stored["vectors"].as_array().expect("vectors array");
    assert!(vectors.len() >= 2);
    for vector in vectors {
        let table: BTreeMap<String, ContentHash> =
            serde_json::from_value(vector["dependency_digests"].clone()).expect("digest table");
        let def = definition(&vector["definition"]);
        let bytes = def
            .canonical_semantic_bytes(resolver(&table))
            .expect("encodes");
        assert_eq!(
            String::from_utf8(bytes.clone()).expect("UTF-8"),
            vector["canonical"].as_str().expect("canonical text"),
            "vector {}",
            vector["name"]
        );
        assert_eq!(
            ContentHash::blake3(&bytes).as_str(),
            vector["digest"].as_str().expect("digest text")
        );
    }
}

#[test]
fn canonical_bytes_are_compact_sorted_and_free_of_local_fields() {
    let table = dependency_table();
    let text = String::from_utf8(
        definition(&rich_json())
            .canonical_semantic_bytes(resolver(&table))
            .unwrap(),
    )
    .unwrap();
    assert!(text.starts_with("{\"definition\":{"));
    assert!(text.ends_with("\"schema\":\"talos3d.definition.canonical/1\"}"));
    assert!(!text.contains("def.rich") && !text.contains("\"definition_version\""));
    assert!(!text.contains("frame.casing") && !text.contains("hardware.lock"));
    assert!(text.contains(digest_of("hardware.lock").as_str()));
    assert!(!text.contains(": ") && !text.contains(", "));
}

// --- reproducibility (criterion 1) ---------------------------------------

#[test]
fn independent_map_orderings_produce_identical_bytes_and_digest() {
    let forward = rich_json();
    let reversed = reverse_maps(&forward);
    // `serde_json::Map` keeps insertion order only under its `preserve_order`
    // feature, which another crate may enable; the encoder sorts regardless.
    assert_eq!(digest(&forward), digest(&reversed));
}

#[test]
fn repeated_runs_agree() {
    let first = digest(&rich_json());
    for _ in 0..16 {
        assert_eq!(first, digest(&rich_json()));
    }
    assert!(first.is_blake3());
}

#[test]
fn integral_float_and_integer_spellings_are_equivalent() {
    let mut a = minimal_json();
    let mut b = minimal_json();
    a["domain_data"] = json!({ "n": 2 });
    b["domain_data"] = json!({ "n": 2.0 });
    assert_eq!(digest(&a), digest(&b));
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn digest_is_reproducible_across_processes() {
    if std::env::var_os(CHILD_ENV).is_some() {
        println!("\nDIGEST={}", digest(&rich_json()));
        return;
    }
    let exe = std::env::current_exe().expect("test executable path");
    let mut seen = Vec::new();
    for _ in 0..3 {
        let output = std::process::Command::new(&exe)
            .args([
                "--exact",
                "plugins::modeling::definition_identity::tests::digest_is_reproducible_across_processes",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_ENV, "1")
            .output()
            .expect("spawn child test process");
        assert!(output.status.success(), "child failed: {output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let line = stdout
            .lines()
            .find_map(|line| line.strip_prefix("DIGEST="))
            .unwrap_or_else(|| panic!("child printed no digest: {stdout}"));
        seen.push(line.to_owned());
    }
    let local = digest(&rich_json());
    assert!(
        seen.iter().all(|d| d == local.as_str()),
        "{seen:?} vs {local}"
    );
}

// --- non-semantic changes (criterion 2, negative half) -------------------

#[test]
fn local_alias_version_and_library_placement_do_not_change_the_digest() {
    let base = digest(&rich_json());

    let mut renamed = rich_json();
    renamed["id"] = json!("def.some.other.local.alias");
    renamed["definition_version"] = json!(999);
    assert_eq!(base, digest(&renamed));

    // Residency, trust, library placement, cache paths, and timestamps are not
    // Definition fields. Pin the full top-level field set so that adding one
    // forces a conscious semantic/non-semantic decision here.
    let wire = serde_json::to_value(definition(&referenced_json())).unwrap();
    let mut keys: Vec<&str> = wire
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "base_definition_id",
            "body",
            "definition_kind",
            "definition_version",
            "domain_data",
            "id",
            "interface",
            "material_assignment",
            "name",
            "semantic_references",
            "visibility",
        ]
    );
}

// --- mutation matrix (criterion 2, positive half) ------------------------

/// Every entry changes exactly one semantic aspect named by ADR-068 §2 and
/// must change the digest.
fn mutation_matrix() -> Vec<(&'static str, &'static str, Option<Value>)> {
    vec![
        ("name", "/name", Some(json!("Other"))),
        ("kind", "/definition_kind", Some(json!("Annotation"))),
        ("visibility", "/visibility", Some(json!("internal_part"))),
        ("base removed", "/base_definition_id", None),
        (
            "base swapped to another dependency",
            "/base_definition_id",
            Some(json!("frame.sash")),
        ),
        (
            "param name",
            "/interface/parameters/0/name",
            Some(json!("w")),
        ),
        (
            "param type",
            "/interface/parameters/0/param_type",
            Some(json!("Boolean")),
        ),
        (
            "param default",
            "/interface/parameters/0/default_value",
            Some(json!(0.91)),
        ),
        (
            "param override policy",
            "/interface/parameters/0/override_policy",
            Some(json!("Locked")),
        ),
        (
            "param geometry_affecting",
            "/interface/parameters/1/geometry_affecting",
            Some(json!(false)),
        ),
        (
            "param unit",
            "/interface/parameters/0/metadata/unit",
            Some(serde_json::to_value(ParameterUnit::typed(Unit::Mm)).unwrap()),
        ),
        (
            "param min",
            "/interface/parameters/0/metadata/min",
            Some(json!(0.31)),
        ),
        (
            "param max",
            "/interface/parameters/0/metadata/max",
            Some(json!(3.1)),
        ),
        (
            "param step",
            "/interface/parameters/0/metadata/step",
            Some(json!(0.1)),
        ),
        (
            "param category",
            "/interface/parameters/0/metadata/category",
            Some(json!("other")),
        ),
        (
            "param mutability",
            "/interface/parameters/0/metadata/mutability",
            Some(json!("Derived")),
        ),
        (
            "param scale behavior",
            "/interface/parameters/0/metadata/scale_behavior",
            Some(json!("fixed_world")),
        ),
        (
            "enum variants",
            "/interface/parameters/2/param_type",
            Some(json!({ "Enum": ["white", "oak", "pine"] })),
        ),
        ("parameter order", "/interface/parameters", Some(json!([]))),
        ("void declaration", "/interface/void_declaration", None),
        (
            "evaluator",
            "/body/evaluators/0/RectangularExtrusion/width_param",
            Some(json!("height")),
        ),
        (
            "representation role",
            "/body/representations/0/role",
            Some(json!("Axis")),
        ),
        (
            "representation lod",
            "/body/representations/0/lod",
            Some(json!("Fabrication")),
        ),
        (
            "representation update policy",
            "/body/representations/0/update_policy",
            Some(json!("Frozen")),
        ),
        (
            "representation custom role",
            "/body/representations/1/role",
            Some(json!({ "Custom": "other" })),
        ),
        (
            "child slot definition (dependency digest)",
            "/body/compound/child_slots/0/definition_id",
            Some(json!("frame.casing")),
        ),
        (
            "child slot role",
            "/body/compound/child_slots/0/role",
            Some(json!("fixed_leaf")),
        ),
        (
            "child slot id",
            "/body/compound/child_slots/1/slot_id",
            Some(json!("latch")),
        ),
        (
            "child slot binding",
            "/body/compound/child_slots/0/parameter_bindings/0/target_param",
            Some(json!("height")),
        ),
        (
            "child slot translation",
            "/body/compound/child_slots/0/transform_binding/translation/2/value",
            Some(json!(2e-7)),
        ),
        (
            "child slot translation unit",
            "/body/compound/child_slots/0/transform_binding/translation_unit",
            Some(serde_json::to_value(Unit::Mm).unwrap()),
        ),
        (
            "child slot presence predicate",
            "/body/compound/child_slots/1/suppression_expr/path",
            Some(json!("other")),
        ),
        ("child slot removed", "/body/compound/child_slots/1", None),
        (
            "anchor",
            "/body/compound/anchors/0/kind",
            Some(json!("corner")),
        ),
        (
            "derived parameter",
            "/body/compound/derived_parameters/0/expr/value",
            Some(json!(1.09)),
        ),
        (
            "constraint severity",
            "/body/compound/constraints/0/severity",
            Some(json!("Error")),
        ),
        (
            "constraint message",
            "/body/compound/constraints/0/message",
            Some(json!("x")),
        ),
        ("compound removed", "/body/compound", None),
        ("material assignment", "/material_assignment", None),
        (
            "domain data leaf",
            "/domain_data/vendor/sku",
            Some(json!("W-2")),
        ),
        (
            "domain data nested array",
            "/domain_data/vendor/tags/1",
            Some(json!("c")),
        ),
        (
            "domain data unicode",
            "/domain_data/note",
            Some(json!("cafe\u{301} \u{1f600}")),
        ),
        (
            "domain data float precision",
            "/domain_data/vendor/ratio",
            Some(json!(0.3)),
        ),
    ]
}

fn apply(value: &Value, pointer: &str, replacement: &Option<Value>) -> Value {
    let mut mutated = value.clone();
    let (parent, key) = pointer.rsplit_once('/').expect("pointer has a parent");
    let parent = mutated
        .pointer_mut(parent)
        .unwrap_or_else(|| panic!("pointer parent missing: {pointer}"));
    match (parent, replacement) {
        (Value::Object(map), Some(new)) => {
            map.insert(key.to_owned(), new.clone());
        }
        (Value::Object(map), None) => {
            assert!(map.remove(key).is_some(), "{pointer} absent");
        }
        (Value::Array(items), Some(new)) => {
            let index: usize = key.parse().expect("array index");
            items[index] = new.clone();
        }
        (Value::Array(items), None) => {
            items.remove(key.parse::<usize>().expect("array index"));
        }
        _ => panic!("pointer {pointer} does not address a container member"),
    }
    mutated
}

#[test]
fn mutation_matrix_every_semantic_change_changes_the_digest() {
    let base = rich_json();
    let base_digest = digest(&base);
    let mut seen = BTreeMap::new();
    for (label, pointer, replacement) in mutation_matrix() {
        let mutated = apply(&base, pointer, &replacement);
        assert_ne!(
            mutated, base,
            "mutation '{label}' did not change the fixture"
        );
        let changed = digest(&mutated);
        assert_ne!(
            changed, base_digest,
            "mutation '{label}' ({pointer}) kept the digest"
        );
        if let Some(previous) = seen.insert(changed.clone(), label) {
            panic!("mutations '{previous}' and '{label}' collide on {changed}");
        }
    }
}

/// Complement of the curated matrix: perturb every leaf of the wire form and
/// require that any perturbation that still loads as a Definition either is a
/// declared non-semantic field or changes the digest. This catches fields the
/// encoding would silently drop.
#[test]
fn every_wire_leaf_is_semantic_or_declared_non_semantic() {
    fn leaves(value: &Value, path: String, out: &mut Vec<String>) {
        match value {
            Value::Object(map) => map.iter().for_each(|(k, v)| {
                leaves(
                    v,
                    format!("{path}/{}", k.replace('~', "~0").replace('/', "~1")),
                    out,
                )
            }),
            Value::Array(items) => items
                .iter()
                .enumerate()
                .for_each(|(i, v)| leaves(v, format!("{path}/{i}"), out)),
            _ => out.push(path),
        }
    }
    let (mut checked, mut unloadable) = (0, Vec::new());
    for base in [rich_json(), referenced_json()] {
        let base_digest = digest(&base);
        let mut paths = Vec::new();
        leaves(&base, String::new(), &mut paths);
        for path in paths {
            let leaf = base.pointer(&path).expect("leaf").clone();
            let perturbed = match leaf {
                Value::Bool(b) => json!(!b),
                Value::Number(n) => json!(n.as_f64().unwrap_or(0.0) * 2.0 + 1.0),
                Value::String(s) => json!(format!("{s}~")),
                _ => continue,
            };
            let (parent, key) = path.rsplit_once('/').expect("parent");
            let mut mutated = base.clone();
            match mutated.pointer_mut(parent).expect("parent exists") {
                Value::Object(map) => {
                    let key = key.replace("~1", "/").replace("~0", "~");
                    map.insert(key, perturbed);
                }
                Value::Array(items) => items[key.parse::<usize>().expect("index")] = perturbed,
                _ => unreachable!("leaf parent is a container"),
            }
            let Ok(def) = serde_json::from_value::<Definition>(mutated.clone()) else {
                unloadable.push(path);
                continue;
            };
            let table = dependency_table();
            let Ok(changed) = def.semantic_digest(resolver(&table)) else {
                // A perturbed dependency id is unresolved: also a (typed) change.
                continue;
            };
            checked += 1;
            let non_semantic = path == "/id" || path == "/definition_version";
            assert_eq!(
                changed == base_digest,
                non_semantic,
                "leaf {path}: digest {} the same but the field is {}semantic",
                if changed == base_digest {
                    "stayed"
                } else {
                    "changed, not"
                },
                if non_semantic { "non-" } else { "" },
            );
        }
    }
    assert!(
        checked >= 50,
        "only {checked} leaves checked; unloadable: {unloadable:?}"
    );
}

// --- dependencies --------------------------------------------------------

#[test]
fn dependencies_are_listed_in_declaration_order() {
    let deps: Vec<_> = definition(&rich_json())
        .definition_dependencies()
        .into_iter()
        .map(|d| (d.path, d.definition_id.0))
        .collect();
    assert_eq!(
        deps,
        vec![
            ("/base_definition_id".to_owned(), "frame.casing".to_owned()),
            (
                "/body/compound/child_slots/0/definition_id".to_owned(),
                "frame.sash".to_owned()
            ),
            (
                "/body/compound/child_slots/1/definition_id".to_owned(),
                "hardware.lock".to_owned()
            ),
        ]
    );
}

#[test]
fn unresolved_dependency_is_a_typed_error_not_a_fallback() {
    let error = definition(&rich_json())
        .semantic_digest(no_dependencies)
        .unwrap_err();
    assert_eq!(
        error,
        DefinitionIdentityError::UnresolvedDependency {
            path: "/base_definition_id".into(),
            definition_id: DefinitionId("frame.casing".into()),
        }
    );
}

#[test]
fn malformed_dependency_digest_is_rejected() {
    let error = definition(&rich_json())
        .semantic_digest(|_| Some(ContentHash::new("sha256:abcd")))
        .unwrap_err();
    assert!(matches!(
        error,
        DefinitionIdentityError::MalformedDependencyDigest { .. }
    ));
}

#[test]
fn dependency_free_definition_needs_no_resolver() {
    let digest = definition(&minimal_json())
        .semantic_digest(no_dependencies)
        .unwrap();
    assert!(digest.is_blake3());
}

#[test]
fn changing_a_dependency_digest_changes_the_dependent_digest() {
    let def = definition(&rich_json());
    let table = dependency_table();
    let mut changed = table.clone();
    changed.insert("hardware.lock".into(), digest_of("hardware.lock.v2"));
    assert_ne!(
        def.semantic_digest(resolver(&table)).unwrap(),
        def.semantic_digest(resolver(&changed)).unwrap()
    );
}

// --- semantic references (PP-232) ----------------------------------------

#[test]
fn semantic_references_are_in_the_digest_and_independent_of_order() {
    let base = digest(&referenced_json());
    assert_ne!(base, digest(&rich_json()), "references are semantic");

    let mut reordered = referenced_json();
    reordered["semantic_references"]
        .as_array_mut()
        .expect("array")
        .reverse();
    assert_eq!(base, digest(&reordered), "set order is not semantic");

    // A duplicate collapses; an explicitly empty set equals an absent one.
    let mut duplicated = referenced_json();
    let first = duplicated["semantic_references"][0].clone();
    duplicated["semantic_references"]
        .as_array_mut()
        .expect("array")
        .push(first);
    assert_eq!(base, digest(&duplicated));
    let mut empty = rich_json();
    empty["semantic_references"] = json!([]);
    assert_eq!(digest(&rich_json()), digest(&empty));
}

#[test]
fn every_semantic_reference_change_changes_the_digest() {
    let base = digest(&referenced_json());
    let mutations: [(&str, fn(&mut Value)); 5] = [
        ("version bump", |v| {
            v["semantic_references"][0]["version"] = json!("2025-01")
        }),
        ("code change", |v| {
            v["semantic_references"][0]["code"] = json!("door")
        }),
        ("authority change", |v| {
            v["semantic_references"][0]["authority"] = json!("dict.example/other")
        }),
        ("reference removed", |v| {
            v["semantic_references"]
                .as_array_mut()
                .expect("array")
                .pop();
        }),
        ("parameter reference version bump", |v| {
            v["interface"]["parameters"][0]["metadata"]["semantic_references"][0]["version"] =
                json!("2025-01")
        }),
    ];
    for (label, mutate) in mutations {
        let mut value = referenced_json();
        mutate(&mut value);
        assert_ne!(base, digest(&value), "{label} must change the digest");
    }
}

#[test]
fn definitions_without_references_keep_their_pre_pp232_wire_form() {
    let wire = serde_json::to_value(definition(&rich_json())).expect("wire");
    assert!(wire.get("semantic_references").is_none());
    assert!(wire
        .pointer("/interface/parameters/0/metadata/semantic_references")
        .is_none());
}
