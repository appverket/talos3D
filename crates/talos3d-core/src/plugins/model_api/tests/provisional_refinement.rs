//! Developer regressions; synthetic assets are never corpus publication evidence.
use super::*;
use crate::plugins::refinement::RefinementState;
use crate::plugins::{
    curation::{
        reporting::{HarnessIncidentPolicy, HarnessIncidentStore},
        CurationConnection,
    },
    knowledge_cloud as cloud,
    modeling::definition::{
        Definition, DefinitionDraftStatus, DefinitionLibrary, DefinitionLibraryId,
        DefinitionLibraryScope,
    },
    provisional_refinement::{
        self as provisional,
        continuation::{self, DeferRequest, ReplaceRequest},
    },
};
use sha2::{Digest, Sha256};
fn definition(id: &str, state: RefinementState) -> Definition {
    serde_json::from_value(json!({"id":id,"name":"Synthetic test component","definition_kind":"Solid","definition_version":1,
        "interface":{"refinement":{"element_class":"test_component","compatibility_key":"unit-test-family","resolved_state":state},"parameters":[
        {"name":"width","param_type":"Numeric","default_value":1.0,"override_policy":"Overridable","metadata":{"unit":{"dimension":"length","unit":"m"}}},
        {"name":"height","param_type":"Numeric","default_value":1.0,"override_policy":"Overridable","metadata":{"unit":{"dimension":"length","unit":"m"}}},
        {"name":"depth","param_type":"Numeric","default_value":0.1,"override_policy":"Overridable","metadata":{"unit":{"dimension":"length","unit":"m"}}}]},
        "body":{"schema_version":1,"evaluators":[{"RectangularExtrusion":{"width_param":"width","height_param":"height","depth_param":"depth"}}]},"domain_data":{}})).unwrap()
}
fn fixture() -> (World, u64, String) {
    let mut w = init_model_api_test_world();
    w.insert_definition(definition("interim", RefinementState::Conceptual));
    let id = handle_place_occurrence(
        &mut w,
        json!({"definition_id":"interim","offset":[2.,0.,3.]}),
    )
    .unwrap();
    let store = HarnessIncidentStore::default();
    let policy = HarnessIncidentPolicy::default();
    let receipt=store.report(serde_json::from_value(json!({"kind":"corpus_gap","applicability":{"element_class":"test_component","gap_kind":"missing_knowledge"},"failure_code":"test_component_gap","app_revision":"unit-fixture"})).unwrap(),&policy,&CurationConnection::default(),None).unwrap();
    w.insert_resource(store);
    w.insert_resource(policy);
    (w, id, receipt["event_id"].as_str().unwrap().into())
}
fn deferred(w: &mut World, id: u64, event: &str, auto: bool) -> String {
    continuation::defer(
        w,
        DeferRequest {
            occurrence_ids: vec![id],
            requested_state: RefinementState::Schematic,
            event_id: event.into(),
            gap_id: "gap-test".into(),
            rationale: "Synthetic test intent".into(),
            refinement_goal_id: None,
            auto_replace: auto,
            continuation_id: None,
        },
    )
    .unwrap()["continuation"]["id"]
        .as_str()
        .unwrap()
        .into()
}
fn release(w: &mut World, changed: bool) -> String {
    release_library(w, "unit-library", "", changed, |_| {})
}
/// Installs a governed Schematic release whose root `customize` may make
/// incompatible or more fully resolved.
fn release_library(
    w: &mut World,
    library: &str,
    prefix: &str,
    changed: bool,
    customize: impl FnOnce(&mut Definition),
) -> String {
    let mut root = definition(&format!("{prefix}resolved"), RefinementState::Schematic);
    customize(&mut root);
    let part_id = format!("{prefix}part");
    let mut part = definition(&part_id, RefinementState::Conceptual);
    part.visibility = crate::plugins::modeling::definition::DefinitionVisibility::InternalPart;
    for p in &mut part.interface.parameters.0 {
        p.default_value = json!(0.02);
    }
    if changed {
        root.body.compound=Some(serde_json::from_value(json!({"child_slots":[{"slot_id":"resolved_part","role":"detail","definition_id":part_id}]})).unwrap());
    }
    let lib = DefinitionLibrary {
        id: DefinitionLibraryId(library.into()),
        name: "Synthetic unit fixture".into(),
        scope: DefinitionLibraryScope::ExternalFile,
        source_path: None,
        tags: vec![],
        definitions: [root, part]
            .into_iter()
            .map(|d| (d.id.clone(), d))
            .collect(),
        draft_status: DefinitionDraftStatus::Active,
    };
    let asset = cloud::Asset {
        schema: cloud::SCHEMA.into(),
        id: lib.id.0.clone(),
        kind: "definition_library.v1".into(),
        title: "Synthetic unit fixture".into(),
        description: "Developer regression only".into(),
        element_classes: vec!["test_component".into()],
        path_kind: "definition".into(),
        required_tool_ids: vec![],
        payload: serde_json::to_value(lib).unwrap(),
        applicability: "Unit test only".into(),
        limitations: vec![],
        evidence: vec!["Synthetic fixture".into()],
        redistribution_rights: "Original fixture".into(),
        contains_private_context: false,
    };
    let bytes = serde_json::to_vec(&asset).unwrap();
    let revision = hex::encode(Sha256::digest(&bytes));
    cloud::install(
        w,
        cloud::admit_revision(
            &bytes,
            library,
            &revision,
            &json!("definition_library.v1"),
            None,
        )
        .unwrap(),
    )
    .unwrap();
    revision
}
fn replace_request(id: &str, revision: &str, preview: bool) -> ReplaceRequest {
    ReplaceRequest {
        continuation_id: id.into(),
        library_id: "unit-library".into(),
        definition_id: "resolved".into(),
        expected_revision: revision.into(),
        preview,
    }
}
#[test]
fn highest_available_level_is_explicit_and_never_derived_from_lod_or_name() {
    let (mut w, _, _) = fixture();
    let mut unknown = definition(
        "FabricationReady named thing",
        RefinementState::FabricationReady,
    );
    unknown.interface.refinement = None;
    w.insert_definition(unknown);
    w.insert_definition(definition("schematic", RefinementState::Schematic));
    let query = provisional::FindFallbackRequest {
        element_class: "test_component".into(),
        target_state: RefinementState::Constructible,
        compatibility_key: None,
        controls: Default::default(),
    };
    let found = provisional::find_fallback(&w, &query).unwrap();
    assert_eq!(found["best_available_state"], "Schematic");
    assert_eq!(found["candidates"][0]["definition_id"], "schematic");
    assert_eq!(found["definitions_with_undeclared_refinement"], 1);
    let mut incompatible = query;
    incompatible
        .controls
        .insert("absent_control".into(), json!(1));
    assert_eq!(
        provisional::find_fallback(&w, &incompatible).unwrap()["state"],
        "CorpusGap"
    );
}
#[test]
fn continuation_is_durable_and_local_capture_is_not_curator_intake() {
    let (mut w, id, event) = fixture();
    w.remove_resource::<HarnessIncidentPolicy>(); // unconfigured/offline host
    let key = deferred(&mut w, id, &event, false);
    let state = continuation::list(&w).unwrap();
    assert_eq!(
        state["continuations"][0]["delivery_receipt"]["submitted"],
        false
    );
    let encoded = serde_json::to_vec(
        &w.resource::<crate::plugins::persistence::ProjectExtensions>()
            .0,
    )
    .unwrap();
    let mut reopened = init_model_api_test_world();
    reopened.insert_resource(crate::plugins::persistence::ProjectExtensions(
        serde_json::from_slice(&encoded).unwrap(),
    ));
    assert_eq!(
        continuation::list(&reopened).unwrap()["continuations"][0]["id"],
        key
    );
}
#[test]
fn automatic_replacement_ignores_incompatible_sibling_releases() {
    let (mut w, id, event) = fixture();
    deferred(&mut w, id, &event, true);
    release_library(&mut w, "wide-library", "wide-", true, |root| {
        // A locked control the occurrence cannot honour.
        let width = &mut root.interface.parameters.0[0];
        width.default_value = json!(2.0);
        width.override_policy = crate::plugins::modeling::definition::OverridePolicy::Locked;
    });
    continuation::advance(&mut w);
    let state = continuation::list(&w).unwrap();
    assert_eq!(state["continuations"][0]["state"], "waiting", "{state}");
    let notice = state["notices"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap();
    assert!(
        notice
            .as_str()
            .unwrap()
            .contains("locks changed control width"),
        "{notice}"
    );
    release(&mut w, true);
    continuation::advance(&mut w);
    let state = continuation::list(&w).unwrap();
    assert_eq!(state["continuations"][0]["state"], "replaced", "{state}");
    assert_eq!(
        state["continuations"][0]["replacement"]["library_id"],
        "unit-library"
    );
}
/// The fixture occurrence filling a stand-in host feature: a 4 m box around
/// it, so only the hosting relation and the feature's bounds matter.
fn hosted_fixture() -> (World, u64, String) {
    let (mut w, id, event) = fixture();
    let [host, opening] = [[2., 9., 3.], [2., 0., 3.]].map(|centre| {
        handle_create_entity(
            &mut w,
            json!({"type":"box","centre":centre,"half_extents":[2.,2.,2.]}),
        )
        .unwrap()
    });
    let mut q = w.query::<(
        &ElementId,
        &mut crate::plugins::modeling::occurrence::OccurrenceIdentity,
    )>();
    for (eid, mut identity) in q.iter_mut(&mut w) {
        if eid.0 == id {
            identity.hosting = Some(
                serde_json::from_value(
                    json!({"host_element_id":host,"opening_element_id":opening,"anchors":[]}),
                )
                .unwrap(),
            );
        }
    }
    (w, id, event)
}
/// Moves the resolved detail part 0.3 m off the component's own envelope.
fn projecting_part(root: &mut Definition) {
    root.body.compound=Some(serde_json::from_value(json!({"child_slots":[{"slot_id":"resolved_part","role":"detail","definition_id":"part",
        "transform_binding":{"translation":[{"expr":{"op":"lit","q":{"unit":"m","value":0.6}},"expr_kind":"scalar"},{"expr":{"op":"lit","q":{"unit":"m","value":0.6}},"expr_kind":"scalar"},{"expr":{"op":"lit","q":{"unit":"m","value":0.6}},"expr_kind":"scalar"}],"translation_unit":"m"}}]})).unwrap());
}
#[test]
fn successor_may_grow_only_into_the_host_feature_void() {
    let (mut w, id, event) = fixture();
    deferred(&mut w, id, &event, true);
    release_library(&mut w, "unit-library", "", false, projecting_part);
    continuation::advance(&mut w);
    let state = continuation::list(&w).unwrap();
    assert_eq!(state["continuations"][0]["state"], "waiting", "{state}");
    let notice = state["notices"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap();
    assert!(
        notice.as_str().unwrap().contains("reserved envelope"),
        "{notice}"
    );

    let (mut w, id, event) = hosted_fixture();
    deferred(&mut w, id, &event, true);
    release_library(&mut w, "unit-library", "", false, projecting_part);
    continuation::advance(&mut w);
    let state = continuation::list(&w).unwrap();
    assert_eq!(state["continuations"][0]["state"], "replaced", "{state}");
}
fn through_opening(root: &mut Definition) {
    root.interface.hosted_requirements = vec![serde_json::from_value(json!({"requirement_id":"through_opening","interaction_kinds":["through_penetration"],"penetration":{"feature_role":"opening","requires_void_declaration":true,"clearance_parameters":["width","height"]}})).unwrap()];
}
#[test]
fn declared_hosted_requirement_needs_a_satisfying_current_placement() {
    let (mut w, id, event) = fixture();
    deferred(&mut w, id, &event, true);
    release_library(&mut w, "unit-library", "", true, through_opening);
    continuation::advance(&mut w);
    let state = continuation::list(&w).unwrap();
    assert_eq!(state["continuations"][0]["state"], "waiting", "{state}");
    let notice = state["notices"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap();
    assert!(notice.as_str().unwrap().contains("not hosted"), "{notice}");

    let (mut w, id, event) = hosted_fixture();
    deferred(&mut w, id, &event, true);
    release_library(&mut w, "unit-library", "", true, through_opening);
    continuation::advance(&mut w);
    let state = continuation::list(&w).unwrap();
    assert_eq!(state["continuations"][0]["state"], "replaced", "{state}");
}
#[test]
fn automatic_replacement_preserves_identity_placement_and_undo_pauses_it() {
    let (mut w, id, event) = fixture();
    let key = deferred(&mut w, id, &event, true);
    let before = get_entity_snapshot(&w, ElementId(id)).unwrap();
    let original = crate::plugins::authored_edit_plan::capture_snapshot(&w, ElementId(id)).unwrap();
    let original = original
        .0
        .as_any()
        .downcast_ref::<crate::plugins::modeling::occurrence::OccurrenceSnapshot>()
        .unwrap()
        .clone();
    release(&mut w, true);
    continuation::advance(&mut w);
    let state = continuation::list(&w).unwrap();
    assert_eq!(state["continuations"][0]["state"], "replaced", "{state}");
    let after = get_entity_snapshot(&w, ElementId(id)).unwrap();
    assert_ne!(after, before);
    let replaced = crate::plugins::authored_edit_plan::capture_snapshot(&w, ElementId(id)).unwrap();
    let replaced = replaced
        .0
        .as_any()
        .downcast_ref::<crate::plugins::modeling::occurrence::OccurrenceSnapshot>()
        .unwrap();
    assert_eq!(replaced.element_id, original.element_id);
    assert_eq!(replaced.offset, original.offset);
    assert_eq!(replaced.rotation, original.rotation);
    assert_eq!(replaced.scale, original.scale);
    assert_eq!(replaced.label, original.label);
    assert_eq!(replaced.layer, original.layer);
    assert_eq!(
        serde_json::to_value(&replaced.identity.hosting).unwrap(),
        serde_json::to_value(&original.identity.hosting).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&replaced.identity.material_override).unwrap(),
        serde_json::to_value(&original.identity.material_override).unwrap()
    );
    assert!(state["notices"][&key].is_string(), "{state}");
    w.resource_mut::<PendingCommandQueue>().queue_undo();
    flush_model_api_write_pipeline(&mut w);
    assert_eq!(get_entity_snapshot(&w, ElementId(id)).unwrap(), before);
    // The installed-component notice no longer describes the restored interim.
    let undone = continuation::list(&w).unwrap();
    assert_eq!(undone["continuations"][0]["state"], "waiting");
    assert!(undone["notices"][&key].is_null(), "{undone}");
    continuation::advance(&mut w);
    let state = continuation::list(&w).unwrap();
    assert_eq!(state["continuations"][0]["intent"]["auto_replace"], false);
    assert_eq!(state["continuations"][0]["id"], key);
    w.resource_mut::<PendingCommandQueue>().queue_redo();
    flush_model_api_write_pipeline(&mut w);
    assert_eq!(get_entity_snapshot(&w, ElementId(id)).unwrap(), after);
}
#[test]
fn user_edits_refuse_replacement_and_stale_preview_cannot_commit() {
    let (mut w, id, event) = fixture();
    let key = deferred(&mut w, id, &event, false);
    let revision = release(&mut w, true);
    let preview = continuation::replace(&mut w, replace_request(&key, &revision, true)).unwrap();
    handle_set_property(&mut w, id, "width", json!(1.2)).unwrap();
    let edited = get_entity_snapshot(&w, ElementId(id)).unwrap();
    assert!(
        continuation::replace(&mut w, replace_request(&key, &revision, false))
            .unwrap_err()
            .contains("edited")
    );
    let plan = crate::plugins::authored_edit_plan::PlanId(
        preview["plan"]["plan_id"].as_str().unwrap().into(),
    );
    assert!(crate::plugins::authored_edit_plan::queue_captured_plan(&mut w, &plan).is_err());
    assert_eq!(get_entity_snapshot(&w, ElementId(id)).unwrap(), edited);
}
#[test]
fn identical_content_cannot_masquerade_as_refinement_and_withdrawal_refuses_preview() {
    let (mut w, id, event) = fixture();
    let key = deferred(&mut w, id, &event, false);
    let revision = release(&mut w, false);
    assert!(
        continuation::replace(&mut w, replace_request(&key, &revision, false))
            .unwrap_err()
            .contains("identical geometry")
    );
    let revision = release(&mut w, true);
    let preview = continuation::replace(&mut w, replace_request(&key, &revision, true)).unwrap();
    cloud::reconcile(
        &mut w,
        &cloud::Index {
            schema: cloud::SCHEMA.into(),
            epoch: 2,
            assets: vec![],
            withdrawn_asset_ids: vec!["unit-library".into()],
            evaluation_scope: None,
            released: Some(true),
        },
    );
    assert!(crate::plugins::authored_edit_plan::queue_captured_plan(
        &mut w,
        &crate::plugins::authored_edit_plan::PlanId(
            preview["plan"]["plan_id"].as_str().unwrap().into()
        )
    )
    .is_err());
}
#[test]
fn overview_cache_and_requested_goal_are_not_promotion() {
    let (mut w, id, event) = fixture();
    deferred(&mut w, id, &event, false);
    provisional::update_overview(&mut w);
    let v = w
        .resource::<provisional::RefinementOverview>()
        .value
        .clone();
    assert_eq!(v["requested_target"], "Schematic");
    assert_ne!(v["actual_summary"], "Schematic");
    let recomputations = w
        .resource::<provisional::RefinementOverview>()
        .recompute_count;
    for _ in 0..1000 {
        provisional::update_overview(&mut w);
    }
    assert_eq!(w.resource::<provisional::RefinementOverview>().value, v);
    assert_eq!(
        w.resource::<provisional::RefinementOverview>()
            .recompute_count,
        recomputations
    );
}

#[test]
fn pause_resume_uses_the_captured_basis_and_refuses_user_edits() {
    let (mut w, id, event) = fixture();
    let key = deferred(&mut w, id, &event, true);
    continuation::set_automatic(&mut w, &key, false).unwrap();
    assert_eq!(
        continuation::list(&w).unwrap()["continuations"][0]["intent"]["auto_replace"],
        false
    );
    continuation::set_automatic(&mut w, &key, true).unwrap();
    handle_set_property(&mut w, id, "width", json!(1.2)).unwrap();
    continuation::set_automatic(&mut w, &key, false).unwrap();
    assert!(continuation::set_automatic(&mut w, &key, true)
        .unwrap_err()
        .contains("changed"));
}
#[test]
fn inherited_maturity_is_discovered_and_locked_controls_are_not_compatible() {
    let (mut w, _, _) = fixture();
    let mut derived = definition("derived", RefinementState::Conceptual);
    derived.base_definition_id = Some(crate::plugins::modeling::definition::DefinitionId(
        "interim".into(),
    ));
    derived.interface.refinement = None;
    w.insert_definition(derived);
    let mut query = provisional::FindFallbackRequest {
        element_class: "test_component".into(),
        target_state: RefinementState::Schematic,
        compatibility_key: None,
        controls: Default::default(),
    };
    assert!(
        provisional::find_fallback(&w, &query).unwrap()["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["definition_id"] == "derived")
    );
    let mut locked = definition("locked", RefinementState::Schematic);
    locked.interface.parameters.0[0].override_policy =
        crate::plugins::modeling::definition::OverridePolicy::Locked;
    w.insert_definition(locked);
    query.controls.insert("width".into(), json!(1.0));
    assert_eq!(
        provisional::find_fallback(&w, &query).unwrap()["best_available_state"],
        "Conceptual"
    );
}

#[test]
fn resolved_semantic_content_can_increase_without_changing_geometry() {
    let (mut w, id, event) = fixture();
    let key = deferred(&mut w, id, &event, false);
    // The test adds generic semantic evidence to the synthetic component;
    // this is not a curated asset or a construction claim.
    let mut root = definition("resolved", RefinementState::Schematic);
    root.domain_data = json!({"resolved_interface":{"fixture":true}});
    let lib = DefinitionLibrary {
        id: DefinitionLibraryId("unit-library".into()),
        name: "Synthetic unit fixture".into(),
        scope: DefinitionLibraryScope::ExternalFile,
        source_path: None,
        tags: vec![],
        definitions: [root].into_iter().map(|d| (d.id.clone(), d)).collect(),
        draft_status: DefinitionDraftStatus::Active,
    };
    let asset = cloud::Asset {
        schema: cloud::SCHEMA.into(),
        id: lib.id.0.clone(),
        kind: "definition_library.v1".into(),
        title: "Synthetic unit fixture".into(),
        description: "Developer regression only".into(),
        element_classes: vec!["test_component".into()],
        path_kind: "definition".into(),
        required_tool_ids: vec![],
        payload: serde_json::to_value(lib).unwrap(),
        applicability: "Unit test only".into(),
        limitations: vec![],
        evidence: vec!["Synthetic fixture".into()],
        redistribution_rights: "Original fixture".into(),
        contains_private_context: false,
    };
    let bytes = serde_json::to_vec(&asset).unwrap();
    let revision = hex::encode(Sha256::digest(&bytes));
    cloud::install(
        &mut w,
        cloud::admit_revision(
            &bytes,
            "unit-library",
            &revision,
            &json!("definition_library.v1"),
            None,
        )
        .unwrap(),
    )
    .unwrap();
    continuation::replace(&mut w, replace_request(&key, &revision, false)).unwrap();
    provisional::update_overview(&mut w);
    assert_eq!(
        w.resource::<provisional::RefinementOverview>().value["requested_target"],
        "Schematic"
    );
    // This fixture contains only the replaced component: its resolved content
    // is now Schematic, but replacement must not invent an entity-level claim.
    assert_eq!(
        w.resource::<provisional::RefinementOverview>().value["actual_summary"],
        "Schematic"
    );
    let entity = w
        .iter_entities()
        .find(|e| e.get::<ElementId>() == Some(&ElementId(id)))
        .unwrap();
    assert!(entity
        .get::<crate::plugins::refinement::RefinementStateComponent>()
        .is_none());
}

#[test]
fn browser_mcp_installs_generic_continuation_commands_without_architecture_ui() {
    let mut app = App::new();
    app.add_plugins(crate::plugins::browser_mcp::BrowserMcpPlugin);
    let registry = app
        .world()
        .resource::<crate::plugins::command_registry::CommandRegistry>();
    for command in [
        "component.find_fallback",
        "component.defer",
        "component.continuations",
        "component.replace_provisional",
        "component.set_automatic",
        "refinement.overview",
    ] {
        assert!(
            registry.get(command).is_some(),
            "missing generic command {command}"
        );
    }
    assert!(registry.duplicate_ids().is_empty());
    assert!(!app.is_plugin_added::<crate::plugins::refinement_controls::RefinementControlsPlugin>());
}

#[test]
fn overview_reads_definition_maturity_without_inventing_an_entity_claim() {
    let (mut w, id, _) = fixture();
    let entity = w
        .iter_entities()
        .find(|e| e.get::<ElementId>() == Some(&ElementId(id)))
        .unwrap()
        .id();
    w.entity_mut(entity)
        .remove::<crate::plugins::refinement::RefinementStateComponent>();
    provisional::update_overview(&mut w);
    assert_eq!(
        w.resource::<provisional::RefinementOverview>().value["active_coverage"]["Conceptual"],
        1
    );
    assert!(w
        .entity(entity)
        .get::<crate::plugins::refinement::RefinementStateComponent>()
        .is_none());
}
