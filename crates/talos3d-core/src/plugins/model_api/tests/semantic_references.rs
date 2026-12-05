//! MCP-level, persistence and degradation tests for versioned semantic
//! references (PP-232 / PP-PDI-D). The vocabulary used here is a test-only
//! fixture; core ships no dictionary content.

use std::sync::Arc;

use super::semantic_reference_tools::*;
use super::*;
use crate::semantics::{
    AllowedConceptValue, ConceptDescription, ReferenceResolution, SemanticReference,
    SemanticVocabularyProvider, SemanticVocabularyProviders, UnresolvedReason,
};

const AUTH: &str = "test.vocab/classes";

fn reference(code: &str, version: &str) -> SemanticReference {
    SemanticReference::new(AUTH, code, version).expect("valid")
}

fn set(world: &mut World, target: Value, mode: &str, references: &[SemanticReference]) -> Value {
    let mut request = target;
    request["mode"] = json!(mode);
    request["references"] = serde_json::to_value(references).unwrap();
    let result = handle_set_semantic_references(world, serde_json::from_value(request).unwrap())
        .expect("set succeeds");
    serde_json::to_value(result).unwrap()
}

fn get(world: &World, selector: Value) -> GetSemanticReferencesResult {
    handle_get_semantic_references(world, serde_json::from_value(selector).unwrap())
        .expect("get succeeds")
}

fn codes(result: &GetSemanticReferencesResult, index: usize) -> Vec<String> {
    result.holders[index]
        .references
        .iter()
        .map(|r| format!("{}@{}", r.reference.code, r.reference.version))
        .collect()
}

fn entity(world: &mut World) -> u64 {
    handle_create_entity(
        world,
        json!({"type":"box","centre":[0.,0.,0.],"half_extents":[0.5,0.5,0.5]}),
    )
    .unwrap()
}

fn undo(world: &mut World) {
    world.resource_mut::<PendingCommandQueue>().queue_undo();
    flush_model_api_write_pipeline(world);
}

/// Pinned fixture: knows version `2` of `Wall` (multilingual, with values and
/// units) and nothing else.
struct FixtureProvider;
impl SemanticVocabularyProvider for FixtureProvider {
    fn name(&self) -> &str {
        "fixture"
    }
    fn handles(&self, authority: &str) -> bool {
        authority == AUTH
    }
    fn resolve(&self, reference: &SemanticReference) -> ReferenceResolution {
        if reference.version != "2" {
            return ReferenceResolution::Unresolved(UnresolvedReason::StaleVersion {
                pinned_version: "2".into(),
            });
        }
        if reference.code != "Wall" {
            return ReferenceResolution::Unresolved(UnresolvedReason::UnknownConcept);
        }
        ReferenceResolution::Resolved(ConceptDescription {
            kind: "class".into(),
            labels: [
                ("en".to_string(), "Wall".to_string()),
                ("sv".into(), "Vägg".into()),
            ]
            .into(),
            allowed_values: vec![AllowedConceptValue {
                code: "LOADBEARING".into(),
                labels: [("sv".to_string(), "Bärande".to_string())].into(),
            }],
            units: vec!["m".into()],
            snapshot_digest: Some("blake3:fixture".into()),
            ..Default::default()
        })
    }
    fn inspect(&self) -> Value {
        json!({"pinned_version": "2"})
    }
}

#[test]
fn entity_references_are_set_undone_redone_and_survive_save_reload() {
    let mut world = init_model_api_test_world();
    register_model_api_edit_requests(&mut world);
    let id = entity(&mut world);
    let target = json!({"element_id": id});

    set(&mut world, target.clone(), "add", &[reference("Wall", "2")]);
    set(
        &mut world,
        target.clone(),
        "add",
        &[reference("Wall", "1"), reference("Slab", "2")],
    );
    assert_eq!(
        codes(&get(&world, target.clone()), 0),
        ["Slab@2", "Wall@1", "Wall@2"]
    );

    // Version moves are explicit: remove the old, nothing is rewritten.
    set(
        &mut world,
        target.clone(),
        "remove",
        &[reference("Wall", "1")],
    );
    assert_eq!(codes(&get(&world, target.clone()), 0), ["Slab@2", "Wall@2"]);

    let depth = world.resource::<History>().undo_stack_len();
    let unchanged = set(&mut world, target.clone(), "add", &[reference("Wall", "2")]);
    assert_eq!(unchanged["changed"], false);
    assert_eq!(
        world.resource::<History>().undo_stack_len(),
        depth,
        "no-op adds no history"
    );

    undo(&mut world);
    assert_eq!(
        codes(&get(&world, target.clone()), 0),
        ["Slab@2", "Wall@1", "Wall@2"]
    );
    world.resource_mut::<PendingCommandQueue>().queue_redo();
    flush_model_api_write_pipeline(&mut world);
    assert_eq!(codes(&get(&world, target.clone()), 0), ["Slab@2", "Wall@2"]);

    let path = std::env::temp_dir().join(format!("talos-semref-{}.talos3d", uuid::Uuid::new_v4()));
    handle_save_project(&mut world, path.to_str().unwrap()).unwrap();
    let mut reloaded = init_model_api_test_world();
    register_model_api_edit_requests(&mut reloaded);
    handle_load_project(&mut reloaded, path.to_str().unwrap()).unwrap();
    assert_eq!(codes(&get(&reloaded, target), 0), ["Slab@2", "Wall@2"]);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn malformed_references_and_ambiguous_selectors_are_refused() {
    let mut world = init_model_api_test_world();
    register_model_api_edit_requests(&mut world);
    let id = entity(&mut world);
    let bad = SetSemanticReferencesRequest {
        element_id: Some(id),
        definition_id: None,
        parameter_name: None,
        property_set: None,
        property_name: None,
        references: vec![SemanticReference {
            authority: AUTH.into(),
            code: " ".into(),
            version: "1".into(),
        }],
        mode: ReferenceEditMode::Add,
    };
    assert!(handle_set_semantic_references(&mut world, bad)
        .unwrap_err()
        .contains("code"));
    assert!(
        handle_get_semantic_references(&world, GetSemanticReferencesRequest::default()).is_err()
    );
    assert!(handle_get_semantic_references(
        &world,
        serde_json::from_value(json!({"element_id": id, "definition_id": "x"})).unwrap()
    )
    .is_err());
}

#[test]
fn definition_and_parameter_references_are_versioned_and_persist() {
    let mut world = init_model_api_test_world();
    register_model_api_edit_requests(&mut world);
    let created = handle_create_definition(&mut world, make_rect_extrusion_request()).unwrap();
    let def = json!({"definition_id": created.definition_id});
    let width = json!({"definition_id": created.definition_id, "parameter_name": "width"});

    set(
        &mut world,
        def.clone(),
        "replace",
        &[reference("Wall", "2")],
    );
    set(
        &mut world,
        width,
        "replace",
        &[reference("OverallWidth", "2")],
    );
    let fetched = get(&world, def.clone());
    // Definition first, then declaration-order parameters that carry references.
    assert_eq!(codes(&fetched, 0), ["Wall@2"]);
    assert_eq!(codes(&fetched, 1), ["OverallWidth@2"]);
    assert_eq!(
        handle_get_definition(&world, created.definition_id.clone())
            .unwrap()
            .definition_version,
        3
    );

    let path =
        std::env::temp_dir().join(format!("talos-semref-def-{}.talos3d", uuid::Uuid::new_v4()));
    handle_save_project(&mut world, path.to_str().unwrap()).unwrap();
    let mut reloaded = init_model_api_test_world();
    register_model_api_edit_requests(&mut reloaded);
    handle_load_project(&mut reloaded, path.to_str().unwrap()).unwrap();
    let after = get(&reloaded, def);
    assert_eq!(codes(&after, 0), ["Wall@2"]);
    assert_eq!(codes(&after, 1), ["OverallWidth@2"]);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn definition_update_and_create_accept_references_and_reject_malformed_ones() {
    let mut world = init_model_api_test_world();
    let mut request = make_rect_extrusion_request();
    request["semantic_references"] = json!([{"authority": AUTH, "code": "Wall", "version": "2"}]);
    request["parameters"][0]["metadata"] =
        json!({"semantic_references": [{"authority": AUTH, "code": "W", "version": "2"}]});
    let created = handle_create_definition(&mut world, request).unwrap();
    assert_eq!(created.full["semantic_references"][0]["code"], "Wall");
    assert_eq!(
        created.full["interface"]["parameters"][0]["metadata"]["semantic_references"][0]["code"],
        "W"
    );
    let bad = handle_update_definition(
        &mut world,
        json!({"definition_id": created.definition_id,
               "semantic_references": [{"authority": AUTH, "code": "", "version": "1"}]}),
    );
    assert!(bad.is_err());
}

#[test]
fn reverse_lookup_finds_every_holder_many_to_many() {
    let mut world = init_model_api_test_world();
    register_model_api_edit_requests(&mut world);
    let (a, b, c) = (entity(&mut world), entity(&mut world), entity(&mut world));
    let shared = reference("Wall", "2");
    set(
        &mut world,
        json!({"element_id": a}),
        "add",
        &[shared.clone(), reference("Slab", "2")],
    );
    set(
        &mut world,
        json!({"element_id": b}),
        "add",
        &[shared.clone()],
    );
    set(
        &mut world,
        json!({"element_id": c}),
        "add",
        &[reference("Wall", "1")],
    );
    let def = handle_create_definition(&mut world, make_rect_extrusion_request()).unwrap();
    set(
        &mut world,
        json!({"definition_id": def.definition_id}),
        "add",
        &[shared.clone()],
    );

    let found = get(&world, json!({"reference": shared}));
    let holders: Vec<_> = found.holders.iter().map(|h| h.holder.clone()).collect();
    assert_eq!(
        holders,
        [
            SemanticReferenceHolder::Entity { element_id: a },
            SemanticReferenceHolder::Entity { element_id: b },
            SemanticReferenceHolder::Definition {
                definition_id: def.definition_id
            },
        ]
    );
    // One holder carries several references: many-to-many in both directions.
    assert_eq!(found.holders[0].references.len(), 2);
}

#[test]
fn explanation_degrades_without_provider_snapshot_or_version_but_never_fails() {
    let mut world = init_model_api_test_world();
    register_model_api_edit_requests(&mut world);
    let id = entity(&mut world);
    let target = json!({"element_id": id});
    set(
        &mut world,
        target.clone(),
        "add",
        &[
            reference("Wall", "1"),
            reference("Wall", "2"),
            reference("Ghost", "2"),
        ],
    );

    let resolution = |world: &World, code: &str, version: &str| {
        get(world, target.clone()).holders[0]
            .references
            .iter()
            .find(|r| r.reference.code == code && r.reference.version == version)
            .expect("present")
            .resolution
            .clone()
    };

    // No provider installed: stored, listed, unexplained.
    assert_eq!(
        resolution(&world, "Wall", "2"),
        ReferenceResolution::Unresolved(UnresolvedReason::NoProvider)
    );
    assert!(handle_inspect_semantic_vocabularies(&world)
        .vocabularies
        .is_empty());

    world
        .get_resource_or_insert_with(SemanticVocabularyProviders::default)
        .install(Arc::new(FixtureProvider));
    let ReferenceResolution::Resolved(description) = resolution(&world, "Wall", "2") else {
        panic!("pinned version resolves");
    };
    assert_eq!(description.labels["sv"], "Vägg");
    assert_eq!(description.allowed_values[0].labels["sv"], "Bärande");
    assert_eq!(description.units, ["m"]);
    assert_eq!(
        resolution(&world, "Wall", "1"),
        ReferenceResolution::Unresolved(UnresolvedReason::StaleVersion {
            pinned_version: "2".into()
        })
    );
    assert_eq!(
        resolution(&world, "Ghost", "2"),
        ReferenceResolution::Unresolved(UnresolvedReason::UnknownConcept)
    );
    // The stale binding was reported, not rewritten.
    assert_eq!(
        codes(&get(&world, target), 0),
        ["Ghost@2", "Wall@1", "Wall@2"]
    );
    assert_eq!(
        handle_inspect_semantic_vocabularies(&world).vocabularies[0].provenance,
        json!({"pinned_version": "2"})
    );
}

#[test]
fn unresolved_references_do_not_affect_definition_evaluation() {
    let mut world = init_model_api_test_world();
    register_model_api_edit_requests(&mut world);
    let mut request = make_rect_extrusion_request();
    request["semantic_references"] =
        json!([{"authority": "nobody.installed", "code": "X", "version": "9"}]);
    let created = handle_create_definition(&mut world, request).unwrap();
    let placed =
        handle_instantiate_definition(&mut world, json!({"definition_id": created.definition_id}))
            .expect("a Definition with unresolvable references still instantiates and evaluates");
    assert!(get_entity_details(&world, ElementId(placed.element_id)).is_some());
}

/// Register the same property-set schema the way a plugin does at build time.
fn register_fire_rating_schema(world: &mut World, definition_id: &str) {
    use crate::plugins::modeling::definition::DefinitionId;
    use crate::plugins::modeling::property_sets::{
        PropertyDef, PropertySetSchema, PropertySetSchemaRegistry, PropertyValueType,
    };
    world.init_resource::<PropertySetSchemaRegistry>();
    world.resource_mut::<PropertySetSchemaRegistry>().register(
        DefinitionId(definition_id.to_string()),
        vec![PropertySetSchema::new("Pset_Common")
            .with_property(PropertyDef::new("FireRating", PropertyValueType::Text))],
    );
    world.init_resource::<crate::plugins::modeling::property_sets::PropertyReferenceOverrides>();
}

#[test]
fn property_descriptor_references_are_set_undone_redone_and_persist() {
    let mut world = init_model_api_test_world();
    register_model_api_edit_requests(&mut world);
    let created = handle_create_definition(&mut world, make_rect_extrusion_request()).unwrap();
    register_fire_rating_schema(&mut world, &created.definition_id);
    let def = json!({"definition_id": created.definition_id});
    let property = json!({
        "definition_id": created.definition_id,
        "property_set": "Pset_Common",
        "property_name": "FireRating"
    });

    let first = set(
        &mut world,
        property.clone(),
        "replace",
        &[reference("FireRating", "2")],
    );
    assert_eq!(first["holder"]["kind"], "property");
    assert_eq!(first["changed"], true);
    set(
        &mut world,
        property.clone(),
        "add",
        &[reference("FireRating", "3")],
    );
    let fetched = get(&world, def.clone());
    assert_eq!(
        codes(&fetched, 1),
        ["FireRating@2", "FireRating@3"],
        "definition entry first, then the property descriptor"
    );

    let depth = world.resource::<History>().undo_stack_len();
    let unchanged = set(
        &mut world,
        property.clone(),
        "add",
        &[reference("FireRating", "3")],
    );
    assert_eq!(unchanged["changed"], false);
    assert_eq!(world.resource::<History>().undo_stack_len(), depth);

    undo(&mut world);
    assert_eq!(codes(&get(&world, def.clone()), 1), ["FireRating@2"]);
    world.resource_mut::<PendingCommandQueue>().queue_redo();
    flush_model_api_write_pipeline(&mut world);
    assert_eq!(
        codes(&get(&world, def.clone()), 1),
        ["FireRating@2", "FireRating@3"]
    );
    undo(&mut world);
    undo(&mut world);
    assert_eq!(get(&world, def.clone()).holders.len(), 1, "back to no refs");
    world.resource_mut::<PendingCommandQueue>().queue_redo();
    world.resource_mut::<PendingCommandQueue>().queue_redo();
    flush_model_api_write_pipeline(&mut world);

    // Reverse lookup sees the property holder.
    let holders = handle_get_semantic_references(
        &world,
        serde_json::from_value(json!({"reference": reference("FireRating", "2")})).unwrap(),
    )
    .unwrap()
    .holders;
    assert!(matches!(
        holders[0].holder,
        SemanticReferenceHolder::Property { .. }
    ));

    let path = std::env::temp_dir().join(format!(
        "talos-semref-prop-{}.talos3d",
        uuid::Uuid::new_v4()
    ));
    handle_save_project(&mut world, path.to_str().unwrap()).unwrap();
    let mut reloaded = init_model_api_test_world();
    register_model_api_edit_requests(&mut reloaded);
    register_fire_rating_schema(&mut reloaded, &created.definition_id);
    handle_load_project(&mut reloaded, path.to_str().unwrap()).unwrap();
    assert_eq!(
        codes(&get(&reloaded, def), 1),
        ["FireRating@2", "FireRating@3"]
    );
    std::fs::remove_file(path).unwrap();
}

#[test]
fn property_descriptor_setter_refuses_unknown_descriptors_and_mixed_selectors() {
    let mut world = init_model_api_test_world();
    register_model_api_edit_requests(&mut world);
    let created = handle_create_definition(&mut world, make_rect_extrusion_request()).unwrap();
    register_fire_rating_schema(&mut world, &created.definition_id);
    let refs = vec![reference("FireRating", "2")];
    let request = |extra: Value| {
        let mut value = json!({
            "definition_id": created.definition_id,
            "references": refs,
        });
        for (key, item) in extra.as_object().unwrap() {
            value[key] = item.clone();
        }
        serde_json::from_value::<SetSemanticReferencesRequest>(value).unwrap()
    };
    for bad in [
        json!({"property_set": "Pset_Common", "property_name": "Nope"}),
        json!({"property_set": "Other", "property_name": "FireRating"}),
        json!({"property_set": "Pset_Common"}),
        json!({"property_set": "Pset_Common", "property_name": "FireRating", "parameter_name": "width"}),
    ] {
        assert!(
            handle_set_semantic_references(&mut world, request(bad.clone())).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn clearing_a_registered_descriptor_survives_reload() {
    use crate::plugins::modeling::definition::DefinitionId;
    use crate::plugins::modeling::property_sets::{
        PropertyDescriptorKey, PropertySetSchemaRegistry,
    };
    let mut world = init_model_api_test_world();
    register_model_api_edit_requests(&mut world);
    let created = handle_create_definition(&mut world, make_rect_extrusion_request()).unwrap();
    // The registered schema itself declares a reference (as a plugin could).
    let register = |world: &mut World| {
        register_fire_rating_schema(world, &created.definition_id);
        let key = PropertyDescriptorKey {
            definition_id: DefinitionId(created.definition_id.clone()),
            property_set: "Pset_Common".into(),
            property_name: "FireRating".into(),
        };
        world
            .resource_mut::<PropertySetSchemaRegistry>()
            .set_property_references(&key, [reference("FireRating", "1")].into_iter().collect());
    };
    register(&mut world);
    set(
        &mut world,
        json!({"definition_id": created.definition_id, "property_set": "Pset_Common", "property_name": "FireRating"}),
        "replace",
        &[],
    );
    let def = json!({"definition_id": created.definition_id});
    assert_eq!(get(&world, def.clone()).holders.len(), 1);

    let path =
        std::env::temp_dir().join(format!("talos-semref-clr-{}.talos3d", uuid::Uuid::new_v4()));
    handle_save_project(&mut world, path.to_str().unwrap()).unwrap();
    let mut reloaded = init_model_api_test_world();
    register_model_api_edit_requests(&mut reloaded);
    register(&mut reloaded);
    handle_load_project(&mut reloaded, path.to_str().unwrap()).unwrap();
    assert_eq!(
        get(&reloaded, def).holders.len(),
        1,
        "the authored clear wins over the registered declaration"
    );
    std::fs::remove_file(path).unwrap();
}
