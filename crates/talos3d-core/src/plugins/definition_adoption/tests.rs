use super::*;
use crate::plugins::{
    definition_authoring::blank_definition,
    history::{
        apply_pending_history_commands_for_test as drain, PendingCommandQueue, SemanticEnforcement,
    },
    modeling::definition::{DefinitionDraftStatus, DefinitionLookup, DefinitionSnapshot},
};

fn world() -> World {
    let mut world = World::new();
    world.init_definitions();
    world.init_resource::<History>();
    world.init_resource::<PendingCommandQueue>();
    world.init_resource::<SemanticEnforcement>();
    world.init_resource::<DefinitionLibraryRegistry>();
    world
}
fn definition(id: &str, base: Option<&str>) -> Definition {
    let mut d = blank_definition(id);
    d.id = DefinitionId(id.into());
    d.base_definition_id = base.map(|v| DefinitionId(v.into()));
    d
}
fn library(world: &mut World, definitions: Vec<Definition>) {
    world
        .resource_mut::<DefinitionLibraryRegistry>()
        .insert(DefinitionLibrary {
            id: DefinitionLibraryId("test-library".into()),
            name: "Components".into(),
            scope: DefinitionLibraryScope::ExternalFile,
            source_path: None,
            tags: vec![],
            definitions: definitions.into_iter().map(|d| (d.id.clone(), d)).collect(),
            draft_status: DefinitionDraftStatus::Active,
        });
}
fn request(id: &str) -> AdoptionRequest {
    AdoptionRequest {
        library_id: "test-library".into(),
        definition_id: id.into(),
        expected_revision: None,
        preview: false,
    }
}
fn metadata(world: &World) -> Option<Value> {
    world
        .get_resource::<ProjectExtensions>()
        .and_then(|e| e.0.get(LOCK_KEY))
        .cloned()
}

#[test]
fn adoption_is_dependency_complete_dry_collision_safe_and_one_undo_step() {
    let mut w = world();
    let mut old = definition("root", None);
    old.name = "Existing project design".into();
    w.insert_definition(old.clone());
    library(
        &mut w,
        vec![
            definition("part", None),
            definition("root", Some("part")),
            definition("variant", Some("part")),
        ],
    );
    let first = adopt(&mut w, request("root")).unwrap();
    let id = DefinitionId(first["definition_id"].as_str().unwrap().into());
    assert_ne!(id.0, "root");
    assert_eq!(w.definitions().get(&old.id).unwrap().name, old.name);
    let base = w
        .definitions()
        .get(&id)
        .unwrap()
        .base_definition_id
        .clone()
        .unwrap();
    assert!(w.definitions().get(&base).is_some());
    assert_eq!(w.resource::<History>().undo_stack_len(), 1);
    let saved = metadata(&w);
    w.resource_mut::<PendingCommandQueue>().queue_undo();
    drain(&mut w);
    assert!(w.definitions().get(&id).is_none());
    assert!(w.definitions().get(&base).is_none());
    assert!(metadata(&w).is_none());
    assert_eq!(w.definitions().get(&old.id).unwrap().name, old.name);
    w.resource_mut::<PendingCommandQueue>().queue_redo();
    drain(&mut w);
    assert_eq!(metadata(&w), saved);
    let second = adopt(&mut w, request("variant")).unwrap();
    assert_eq!(
        second["imported_definition_ids"].as_array().unwrap().len(),
        1
    );
    let variant = DefinitionId(second["definition_id"].as_str().unwrap().into());
    assert_eq!(
        w.definitions()
            .get(&variant)
            .unwrap()
            .base_definition_id
            .as_ref(),
        Some(&base)
    );
    let steps = w.resource::<History>().undo_stack_len();
    assert_eq!(
        adopt(&mut w, request("root")).unwrap()["state"],
        "already_added"
    );
    assert_eq!(w.resource::<History>().undo_stack_len(), steps);
    // The pinned closure and inline project metadata survive their persistence encoding.
    let snapshot: DefinitionSnapshot =
        serde_json::from_slice(&serde_json::to_vec(&w.definitions().snapshot()).unwrap()).unwrap();
    assert_eq!(
        snapshot.get(&variant).unwrap().base_definition_id.as_ref(),
        Some(&base)
    );
}

#[test]
fn failed_closure_and_forged_release_leave_no_partial_import() {
    let mut w = world();
    library(&mut w, vec![definition("root", Some("missing"))]);
    assert!(adopt(&mut w, request("root")).is_err());
    assert_eq!(w.definitions().list().len(), 0);
    assert_eq!(w.resource::<History>().undo_stack_len(), 0);
    library(
        &mut w,
        vec![
            definition("root", Some("other")),
            definition("other", Some("root")),
        ],
    );
    assert!(adopt(&mut w, request("root"))
        .unwrap_err()
        .contains("Cyclic"));
    assert_eq!(w.definitions().list().len(), 0);
    let mut lib = w
        .resource::<DefinitionLibraryRegistry>()
        .get(&DefinitionLibraryId("test-library".into()))
        .unwrap()
        .clone();
    lib.scope = DefinitionLibraryScope::SharedRelease;
    w.resource_mut::<DefinitionLibraryRegistry>().insert(lib);
    assert!(adopt(&mut w, request("root"))
        .unwrap_err()
        .contains("admitted revision"));
}

#[test]
fn new_library_content_never_replaces_adopted_definitions_and_preview_is_stale_safe() {
    let mut w = world();
    library(&mut w, vec![definition("root", None)]);
    let first = adopt(&mut w, request("root")).unwrap();
    let old_id = DefinitionId(first["definition_id"].as_str().unwrap().into());
    let mut changed = definition("root", None);
    changed.name = "New release".into();
    library(&mut w, vec![changed]);
    let mut preview = request("root");
    preview.preview = true;
    let result = adopt(&mut w, preview).unwrap();
    assert_eq!(result["state"], "preview_only");
    assert_eq!(w.definitions().list().len(), 1);
    let plan = authored_edit_plan::PlanId(result["plan_id"].as_str().unwrap().into());
    // Even a legacy metadata writer without history must invalidate the captured before-state.
    w.resource_mut::<ProjectExtensions>()
        .0
        .insert(LOCK_KEY.into(), json!({"unexpected":{}}));
    assert!(authored_edit_plan::queue_captured_plan(&mut w, &plan).is_err());
    assert_eq!(w.definitions().get(&old_id).unwrap().name, "root");
    let mut exact = request("root");
    exact.expected_revision = Some("not-admitted".into());
    assert!(adopt(&mut w, exact)
        .unwrap_err()
        .contains("revision changed"));
}

#[test]
fn locally_modified_pin_is_not_silently_reused() {
    let mut w = world();
    library(&mut w, vec![definition("root", None)]);
    let first = adopt(&mut w, request("root")).unwrap();
    let id = DefinitionId(first["definition_id"].as_str().unwrap().into());
    let mut edited = w.definitions().get(&id).unwrap().clone();
    edited.name = "Local edit".into();
    w.insert_definition(edited);
    assert!(adopt(&mut w, request("root"))
        .unwrap_err()
        .contains("edited locally"));
    assert_eq!(w.definitions().get(&id).unwrap().name, "Local edit");
}

#[cfg(feature = "model-api")]
#[test]
fn shared_component_withdrawal_blocks_preview_and_redo_but_preserves_adopted_project() {
    use crate::plugins::knowledge_cloud as cloud;
    use sha2::{Digest, Sha256};
    let mut w = world();
    library(
        &mut w,
        vec![definition("part", None), definition("root", Some("part"))],
    );
    let lib = w
        .resource::<DefinitionLibraryRegistry>()
        .get(&DefinitionLibraryId("test-library".into()))
        .unwrap()
        .clone();
    w.resource_mut::<DefinitionLibraryRegistry>()
        .remove(&lib.id);
    // Synthetic decoder fixture only, not a publication or functional acceptance.
    let asset = cloud::Asset {
        schema: cloud::SCHEMA.into(),
        id: "test-library".into(),
        kind: "definition_library.v1".into(),
        title: "Synthetic unit fixture".into(),
        description: "Lifecycle regression fixture".into(),
        element_classes: vec![],
        path_kind: "definition".into(),
        required_tool_ids: vec![],
        payload: serde_json::to_value(lib).unwrap(),
        applicability: "Unit test only".into(),
        limitations: vec![],
        evidence: vec!["Synthetic unit fixture".into()],
        redistribution_rights: "Original unit fixture".into(),
        contains_private_context: false,
    };
    let bytes = serde_json::to_vec(&asset).unwrap();
    let revision = hex::encode(Sha256::digest(&bytes));
    let install = |w: &mut World| {
        let receipt = cloud::install(
            w,
            cloud::admit_revision(
                &bytes,
                "test-library",
                &revision,
                &json!("definition_library.v1"),
                None,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(receipt["runtime_id"], "test-library");
        assert!(w
            .resource::<DefinitionLibraryRegistry>()
            .get(&DefinitionLibraryId(
                receipt["runtime_id"].as_str().unwrap().into()
            ))
            .is_some());
    };
    install(&mut w);
    let mut preview = request("root");
    preview.preview = true;
    preview.expected_revision = Some(revision.clone());
    let result = adopt(&mut w, preview).unwrap();
    let empty = cloud::Index {
        schema: cloud::SCHEMA.into(),
        epoch: 2,
        assets: vec![],
        withdrawn_asset_ids: vec!["test-library".into()],
        evaluation_scope: None,
        released: Some(true),
    };
    cloud::reconcile(&mut w, &empty);
    assert!(authored_edit_plan::queue_captured_plan(
        &mut w,
        &authored_edit_plan::PlanId(result["plan_id"].as_str().unwrap().into())
    )
    .is_err());
    install(&mut w);
    let added = adopt(&mut w, request("root")).unwrap();
    let id = DefinitionId(added["definition_id"].as_str().unwrap().into());
    assert_eq!(
        released_library_for_execution(&w, &id.0).as_deref(),
        Some("test-library")
    );
    let base = w
        .definitions()
        .get(&id)
        .unwrap()
        .base_definition_id
        .clone()
        .unwrap();
    let original = w.definitions().get(&base).unwrap().clone();
    let mut edited = original.clone();
    edited.name = "Project change".into();
    w.insert_definition(edited);
    assert!(released_library_for_execution(&w, &id.0).is_none());
    w.insert_definition(original);
    cloud::reconcile(&mut w, &empty);
    assert!(w.definitions().get(&id).is_some());
    w.resource_mut::<PendingCommandQueue>().queue_undo();
    drain(&mut w);
    assert!(w.definitions().get(&id).is_none());
    w.resource_mut::<PendingCommandQueue>().queue_redo();
    drain(&mut w);
    assert!(w.definitions().get(&id).is_none());
}

#[test]
fn grouped_adoptions_redo_in_order_and_failed_transactions_remove_provenance() {
    use crate::plugins::history::HistoryTransaction;
    let mut w = world();
    library(
        &mut w,
        vec![
            definition("part", None),
            definition("one", Some("part")),
            definition("two", Some("part")),
        ],
    );
    let transaction = HistoryTransaction::begin(&mut w).unwrap();
    adopt(&mut w, request("one")).unwrap();
    adopt(&mut w, request("two")).unwrap();
    transaction.finish(&mut w, false);
    assert!(metadata(&w).is_none());
    assert!(w.definitions().list().is_empty());
    let transaction = HistoryTransaction::begin(&mut w).unwrap();
    adopt(&mut w, request("one")).unwrap();
    adopt(&mut w, request("two")).unwrap();
    transaction.finish(&mut w, true);
    let saved = metadata(&w);
    assert_eq!(w.resource::<History>().undo_stack_len(), 1);
    w.resource_mut::<PendingCommandQueue>().queue_undo();
    drain(&mut w);
    assert!(metadata(&w).is_none());
    assert!(w.definitions().list().is_empty());
    w.resource_mut::<PendingCommandQueue>().queue_redo();
    drain(&mut w);
    assert_eq!(w.definitions().list().len(), 3);
    assert_eq!(metadata(&w), saved);
}

#[test]
fn component_palette_action_opens_picker_without_mutating_the_project() {
    let mut w = world();
    let result = execute(&mut w, &json!({})).unwrap();
    assert_eq!(result.output.unwrap()["state"], "select_component");
    assert!(
        w.resource::<crate::plugins::definition_browser::DefinitionsWindowState>()
            .visible
    );
    assert!(w.definitions().list().is_empty());
    assert_eq!(w.resource::<History>().undo_stack_len(), 0);
}

#[test]
fn adopting_an_object_brings_its_plan_symbol_without_a_cycle() {
    use crate::plugins::modeling::plan_symbol::PlanRepresentation;
    let mut w = world();
    let mut washer = definition("washer", None);
    washer.body.plan = Some(PlanRepresentation {
        paired_definition: Some(DefinitionId("washer_symbol".into())),
        ..Default::default()
    });
    let mut symbol = definition("washer_symbol", None);
    symbol.body.plan = Some(
        serde_json::from_value(serde_json::json!({
            "paired_definition": "washer",
            "linework": [{"type": "circle", "center": [0, 0], "radius": 0.25}]
        }))
        .unwrap(),
    );
    library(&mut w, vec![washer, symbol]);
    let adopted = adopt(&mut w, request("washer")).unwrap();
    assert_eq!(
        adopted["imported_definition_ids"].as_array().unwrap().len(),
        2
    );
    let root = DefinitionId(adopted["definition_id"].as_str().unwrap().into());
    let definitions = w.definitions();
    let root = definitions.get(&root).unwrap();
    let symbol = crate::plugins::modeling::plan_symbol::resolve_plan_symbol(&definitions, root)
        .expect("the adopted object resolves its adopted symbol");
    assert_ne!(symbol.id, root.id);
    assert!(symbol.id.0.starts_with("adopted-"));
    assert_eq!(symbol.body.plan.as_ref().unwrap().paired_definition, None);

    // Adopting the symbol alone imports only the symbol.
    let alone = adopt(&mut w, request("washer_symbol")).unwrap();
    assert!(alone["imported_definition_ids"].as_array().unwrap().len() <= 1);
}

/// A released symbol library reaches the Floor Plan stencil with no rebuild,
/// and a release whose symbol pair is incomplete is refused whole.
#[test]
#[cfg(feature = "model-api")]
fn released_symbol_library_reaches_the_stencil_and_pairs_must_be_complete() {
    use crate::plugins::knowledge_cloud as cloud;
    use crate::plugins::modeling::plan_symbol::PlanRepresentation;
    use sha2::{Digest, Sha256};
    let release = |definitions: Vec<Definition>| -> Result<Value, String> {
        let mut w = world();
        let lib = DefinitionLibrary {
            id: DefinitionLibraryId("symbols".into()),
            name: "Plan symbols".into(),
            scope: DefinitionLibraryScope::SharedRelease,
            source_path: None,
            tags: vec![],
            definitions: definitions.into_iter().map(|d| (d.id.clone(), d)).collect(),
            draft_status: DefinitionDraftStatus::Active,
        };
        // Synthetic decoder fixture only, not a publication or functional acceptance.
        let asset = cloud::Asset {
            schema: cloud::SCHEMA.into(),
            id: "symbols".into(),
            kind: "definition_library.v1".into(),
            title: "Synthetic unit fixture".into(),
            description: "Stencil delivery regression fixture".into(),
            element_classes: vec![],
            path_kind: "definition".into(),
            required_tool_ids: vec![],
            payload: serde_json::to_value(lib).unwrap(),
            applicability: "Unit test only".into(),
            limitations: vec![],
            evidence: vec!["Synthetic unit fixture".into()],
            redistribution_rights: "Original unit fixture".into(),
            contains_private_context: false,
        };
        let bytes = serde_json::to_vec(&asset).unwrap();
        let revision = hex::encode(Sha256::digest(&bytes));
        cloud::install(
            &mut w,
            cloud::admit_revision(
                &bytes,
                "symbols",
                &revision,
                &json!("definition_library.v1"),
                None,
            )
            .unwrap(),
        )?;
        let entries = crate::plugins::drafting::stencil::stencil_entries(&w);
        Ok(json!(entries
            .iter()
            .map(|e| json!([e.definition_id.0, e.library_id, e.category]))
            .collect::<Vec<_>>()))
    };
    let mut washer = definition("washer", None);
    washer.body.plan = Some(PlanRepresentation {
        paired_definition: Some(DefinitionId("washer_symbol".into())),
        category: Some("Laundry".into()),
        ..Default::default()
    });
    let mut symbol = definition("washer_symbol", None);
    symbol.body.plan = Some(
        serde_json::from_value(json!({
            "paired_definition": "washer",
            "linework": [{"type": "circle", "center": [0, 0], "radius": 0.25}]
        }))
        .unwrap(),
    );
    assert_eq!(
        release(vec![washer.clone(), symbol]).unwrap(),
        json!([["washer", "symbols", "Laundry"]])
    );
    let error = release(vec![washer]).unwrap_err();
    assert!(error.contains("same release"), "{error}");
}

#[test]
fn stencil_items_rest_their_lowest_point_on_the_floor() {
    use crate::plugins::modeling::occurrence::OccurrenceIdentity;
    let mut w = world();
    let mut washer = definition("washer", None);
    washer.interface.parameters = serde_json::from_value(json!([
        {"name":"width","param_type":"Numeric","default_value":0.6,"override_policy":"Overridable"},
        {"name":"depth","param_type":"Numeric","default_value":0.6,"override_policy":"Overridable"},
        {"name":"height","param_type":"Numeric","default_value":0.85,"override_policy":"Overridable"}
    ]))
    .unwrap();
    washer.body.evaluators = serde_json::from_value(json!([{"RectangularExtrusion":
        {"width_param":"width","depth_param":"depth","height_param":"height"}}]))
    .unwrap();
    w.insert_definition(washer);
    let identity = OccurrenceIdentity::new(DefinitionId("washer".into()), 1);
    // A rectangular extrusion is centred on its origin: placed by its origin,
    // half of it would sit below the floor.
    let lift = |frame: Quat, rotation: Quat| {
        crate::plugins::definition_browser::rest_lift(&w.definitions(), &identity, frame, rotation)
            .unwrap()
    };
    let up = |v: Vec3| assert!(v.abs_diff_eq(Vec3::new(0.0, 0.425, 0.0), 1e-5), "{v}");
    up(lift(Quat::IDENTITY, Quat::from_rotation_y(0.7)));
    // In a flipped authoring frame (a Draft plane facing down) the stored
    // offset is frame-local: the lift must still be up in the world.
    let flipped = Quat::from_rotation_x(std::f32::consts::PI);
    up(flipped * lift(flipped, flipped.inverse() * Quat::from_rotation_y(0.7)));
}

#[test]
fn a_control_only_the_plan_symbol_reads_is_an_effective_edit() {
    use crate::plugins::modeling::occurrence::{
        validate_geometry_control_changes, OccurrenceIdentity,
    };
    let mut w = world();
    let mut door = definition("door", None);
    door.interface.parameters = serde_json::from_value(json!([
        {"name":"width","param_type":"Numeric","default_value":0.9,"override_policy":"Overridable"},
        {"name":"depth","param_type":"Numeric","default_value":0.1,"override_policy":"Overridable"},
        {"name":"height","param_type":"Numeric","default_value":2.1,"override_policy":"Overridable"},
        {"name":"swing","param_type":"StringVal","default_value":"in","override_policy":"Overridable"},
        {"name":"colour","param_type":"StringVal","default_value":"white","override_policy":"Overridable"}
    ]))
    .unwrap();
    door.body.evaluators = serde_json::from_value(json!([{"RectangularExtrusion":
        {"width_param":"width","depth_param":"depth","height_param":"height"}}]))
    .unwrap();
    door.body.plan = Some(
        serde_json::from_value(json!({"linework": [{"type": "polyline", "points":
            [["min_x", 0.0], ["min_x", "if(swing == \"out\", 1, -1) * width"]]}]}))
        .unwrap(),
    );
    w.insert_definition(door);
    let before = OccurrenceIdentity::new(DefinitionId("door".into()), 1);
    let edit = |name: &str, value: &str| {
        let mut after = before.clone();
        after.overrides.set(name.to_string(), json!(value));
        validate_geometry_control_changes(&w.definitions(), &before, &after)
    };
    // The plan view draws the swing, so the edit is real.
    edit("swing", "out").unwrap();
    // A control nothing reads is still refused.
    assert!(edit("colour", "red")
        .unwrap_err()
        .contains("does not change the evaluated body"));
}
