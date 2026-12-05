//! Release identity, immutability, lineage, and dependency tests
//! (PP-231 criteria 3 to 5).

use serde_json::{json, Value};

use super::*;

fn def(alias: &str, name: &str, base: Option<&str>, children: &[&str]) -> Definition {
    let mut value = json!({
        "id": alias,
        "name": name,
        "definition_kind": "Solid",
        "definition_version": 1,
        "interface": { "parameters": [] },
        "body": { "schema_version": 1, "evaluators": [], "representations": [] },
        "domain_data": null
    });
    if let Some(base) = base {
        value["base_definition_id"] = json!(base);
    }
    if !children.is_empty() {
        value["body"]["compound"] = json!({
            "child_slots": children.iter().enumerate().map(|(i, child)| json!({
                "slot_id": format!("slot{i}"), "role": "part", "definition_id": child
            })).collect::<Vec<Value>>()
        });
    }
    serde_json::from_value(value).expect("fixture Definition")
}

fn leaf(alias: &str, name: &str) -> Definition {
    def(alias, name, None, &[])
}

#[test]
fn segments_accept_canonical_text_and_reject_everything_else() {
    for ok in ["acme", "a", "door-1.v2_x", "0abc"] {
        assert_eq!(ReleaseSegment::parse(ok).unwrap().as_str(), ok);
    }
    let too_long = "a".repeat(65);
    for bad in [
        "",
        "Acme",
        "-a",
        ".a",
        "a b",
        "a/b",
        "a@b",
        "caf\u{e9}",
        too_long.as_str(),
    ] {
        assert!(
            ReleaseSegment::parse(bad).is_err(),
            "{bad:?} should be rejected"
        );
    }
}

#[test]
fn reference_display_and_parse_round_trip() {
    let mut store = ReleaseStore::new();
    let identity = store
        .release(&leaf("x", "Door"), "acme", "door")
        .unwrap()
        .identity()
        .clone();
    let text = identity.to_string();
    assert!(text.starts_with("acme/door@blake3:"));
    assert_eq!(text.parse::<ReleasedDefinitionRef>().unwrap(), identity);
    for bad in [
        "acme/door",
        "acme@blake3:00",
        "acme/door@sha256:00",
        "/door@x",
        "a/b@blake3:ZZ",
    ] {
        assert!(bad.parse::<ReleasedDefinitionRef>().is_err(), "{bad}");
    }
}

#[test]
fn released_identity_has_name_and_digest_and_keeps_the_id_as_local_alias_only() {
    let mut store = ReleaseStore::new();
    let definition = leaf("def.local.17", "Door");
    let expected = definition.semantic_digest(no_dependencies).unwrap();
    let release = store.release(&definition, "acme", "door").unwrap();
    assert_eq!(release.identity().namespace.as_str(), "acme");
    assert_eq!(release.identity().name.as_str(), "door");
    assert_eq!(release.digest(), &expected);
    assert_eq!(release.local_alias().as_str(), "def.local.17");
    assert!(!String::from_utf8_lossy(release.canonical_bytes()).contains("def.local.17"));
    assert!(release.parent().is_none() && release.verify());
}

#[test]
fn same_content_from_another_local_alias_has_the_same_digest() {
    let mut a = ReleaseStore::new();
    let mut b = ReleaseStore::new();
    let first = a
        .release(&leaf("alias.one", "Door"), "acme", "door")
        .unwrap()
        .digest()
        .clone();
    let second = b
        .release(&leaf("alias.two", "Door"), "acme", "door")
        .unwrap()
        .digest()
        .clone();
    assert_eq!(first, second);
}

#[test]
fn unresolved_dependencies_block_release_with_typed_findings() {
    let mut store = ReleaseStore::new();
    let dependent = def("top", "Top", Some("base"), &["child.a", "child.b"]);
    let error = store.release(&dependent, "acme", "top").unwrap_err();
    let ReleaseError::Blocked(findings) = error else {
        panic!("expected Blocked");
    };
    let aliases: Vec<_> = findings
        .iter()
        .map(
            |ReleaseFinding::UnresolvedDependency {
                 path,
                 definition_id,
             }| { (path.as_str(), definition_id.as_str()) },
        )
        .collect();
    assert_eq!(
        aliases,
        [
            ("/base_definition_id", "base"),
            ("/body/compound/child_slots/0/definition_id", "child.a"),
            ("/body/compound/child_slots/1/definition_id", "child.b"),
        ]
    );
    assert!(store.is_empty(), "a blocked release must leave no trace");

    // Partially resolved: only the missing ones are reported.
    store
        .release(&leaf("base", "Base"), "acme", "base")
        .unwrap();
    store.release(&leaf("child.a", "A"), "acme", "a").unwrap();
    let ReleaseError::Blocked(findings) = store.release(&dependent, "acme", "top").unwrap_err()
    else {
        panic!("expected Blocked");
    };
    assert_eq!(findings.len(), 1);

    store.release(&leaf("child.b", "B"), "acme", "b").unwrap();
    let release = store.release(&dependent, "acme", "top").unwrap().clone();
    assert_eq!(release.dependencies().len(), 3);
    for dependency in release.dependencies() {
        assert!(store.get(&dependency.digest).is_some());
    }
}

#[test]
fn dependency_digest_commits_the_whole_tree() {
    let mut store = ReleaseStore::new();
    store
        .release(&leaf("part", "Part"), "acme", "part")
        .unwrap();
    let first = store
        .release(&def("top", "Top", None, &["part"]), "acme", "top")
        .unwrap()
        .digest()
        .clone();

    let mut other = ReleaseStore::new();
    other
        .release(&leaf("part", "Part changed"), "acme", "part")
        .unwrap();
    let second = other
        .release(&def("top", "Top", None, &["part"]), "acme", "top")
        .unwrap()
        .digest()
        .clone();
    assert_ne!(
        first, second,
        "an identical dependent over different dependency content must differ"
    );
}

#[test]
fn edits_create_a_new_digest_with_lineage_and_never_modify_the_old_release() {
    let mut store = ReleaseStore::new();
    let v1 = store
        .release(&leaf("d", "Door"), "acme", "door")
        .unwrap()
        .clone();
    let snapshot = (
        v1.canonical_bytes().to_vec(),
        v1.identity().clone(),
        v1.parent().cloned(),
    );

    let v2 = store
        .release(&leaf("d", "Door, revised"), "acme", "door")
        .unwrap()
        .clone();
    assert_ne!(v2.digest(), v1.digest());
    assert_eq!(v2.parent(), Some(v1.digest()));

    let old = store.get(v1.digest()).unwrap();
    assert_eq!(
        (
            old.canonical_bytes().to_vec(),
            old.identity().clone(),
            old.parent().cloned()
        ),
        snapshot
    );
    assert!(old.verify());

    let lineage: Vec<_> = store
        .lineage("acme", "door")
        .iter()
        .map(|r| r.digest().clone())
        .collect();
    assert_eq!(lineage, [v2.digest().clone(), v1.digest().clone()]);
    assert_eq!(store.head("acme", "door").unwrap().digest(), v2.digest());
    assert_eq!(store.len(), 2);
}

#[test]
fn re_releasing_identical_content_is_idempotent() {
    let mut store = ReleaseStore::new();
    let first = store
        .release(&leaf("d", "Door"), "acme", "door")
        .unwrap()
        .identity()
        .clone();
    let again = store
        .release(&leaf("d", "Door"), "acme", "door")
        .unwrap()
        .identity()
        .clone();
    assert_eq!(first, again);
    assert_eq!(store.len(), 1);
}

#[test]
fn lineage_cannot_return_to_an_ancestor_and_digests_have_one_owner() {
    let mut store = ReleaseStore::new();
    let v1 = store
        .release(&leaf("d", "Door"), "acme", "door")
        .unwrap()
        .identity()
        .clone();
    store.release(&leaf("d", "Door 2"), "acme", "door").unwrap();
    assert_eq!(
        store
            .release(&leaf("d", "Door"), "acme", "door")
            .unwrap_err(),
        ReleaseError::IdenticalToAncestor(v1.clone())
    );
    assert_eq!(
        store
            .release(&leaf("e", "Door"), "acme", "other")
            .unwrap_err(),
        ReleaseError::DigestOwnedByAnotherName { existing: v1 }
    );
    assert_eq!(store.len(), 2);
}

#[test]
fn dependents_keep_old_dependency_digests_until_explicitly_re_released() {
    let mut store = ReleaseStore::new();
    let part_v1 = store
        .release(&leaf("part", "Part"), "acme", "part")
        .unwrap()
        .digest()
        .clone();
    let top = def("top", "Top", None, &["part"]);
    let top_v1 = store.release(&top, "acme", "top").unwrap().clone();
    assert_eq!(top_v1.dependencies()[0].digest, part_v1);

    let part_v2 = store
        .release(&leaf("part", "Part v2"), "acme", "part")
        .unwrap()
        .digest()
        .clone();
    assert_eq!(
        store.get(top_v1.digest()).unwrap().dependencies()[0].digest,
        part_v1
    );

    let top_v2 = store.release(&top, "acme", "top").unwrap().clone();
    assert_eq!(top_v2.dependencies()[0].digest, part_v2);
    assert_eq!(top_v2.parent(), Some(top_v1.digest()));
}

#[test]
fn records_round_trip_through_json_and_rebuild_the_store() {
    let mut store = ReleaseStore::new();
    store
        .release(&leaf("part", "Part"), "acme", "part")
        .unwrap();
    store
        .release(&def("top", "Top", None, &["part"]), "acme", "top")
        .unwrap();
    store
        .release(&leaf("part", "Part v2"), "acme", "part")
        .unwrap();

    let json = serde_json::to_string(&store.records().collect::<Vec<_>>()).unwrap();
    let records: Vec<DefinitionRelease> = serde_json::from_str(&json).unwrap();
    let rebuilt = ReleaseStore::from_records(records).unwrap();
    assert_eq!(rebuilt.len(), 3);
    assert_eq!(
        rebuilt
            .lineage("acme", "part")
            .iter()
            .map(|r| r.digest())
            .collect::<Vec<_>>(),
        store
            .lineage("acme", "part")
            .iter()
            .map(|r| r.digest())
            .collect::<Vec<_>>()
    );
    assert!(rebuilt.records().all(DefinitionRelease::verify));
}

#[test]
fn tampered_records_are_rejected() {
    let mut store = ReleaseStore::new();
    store
        .release(&leaf("part", "Part"), "acme", "part")
        .unwrap();
    let mut wire: Value = serde_json::to_value(store.records().next().unwrap()).unwrap();

    let mut edited = wire.clone();
    edited["canonical"] = json!(edited["canonical"]
        .as_str()
        .unwrap()
        .replace("Part", "Evil"));
    assert!(serde_json::from_value::<DefinitionRelease>(edited).is_err());

    wire["identity"]["digest"] = json!(ContentHash::blake3(b"other"));
    assert!(serde_json::from_value::<DefinitionRelease>(wire).is_err());
}

#[test]
fn from_records_requires_parents_and_dependencies_to_precede() {
    let mut store = ReleaseStore::new();
    store
        .release(&leaf("part", "Part"), "acme", "part")
        .unwrap();
    store
        .release(&def("top", "Top", None, &["part"]), "acme", "top")
        .unwrap();
    store
        .release(&leaf("part", "Part v2"), "acme", "part")
        .unwrap();
    let records: Vec<DefinitionRelease> = store.records().cloned().collect();

    let without_first = records[1..].to_vec();
    assert!(matches!(
        ReleaseStore::from_records(without_first).unwrap_err(),
        ReleaseError::MissingDependency { .. }
    ));
    let orphan = vec![records[2].clone()];
    assert!(matches!(
        ReleaseStore::from_records(orphan).unwrap_err(),
        ReleaseError::MissingParent { .. }
    ));
}

#[test]
fn invalid_names_do_not_release() {
    let mut store = ReleaseStore::new();
    assert!(matches!(
        store
            .release(&leaf("d", "Door"), "Acme", "door")
            .unwrap_err(),
        ReleaseError::InvalidName(_)
    ));
    assert!(store.is_empty());
}
