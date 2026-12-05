//! TALOS-zuukqmpv: gaps found by the isolated MCP-only drafting acceptance run.
//! Guidance is served, exports are verifiable over MCP, undo/redo report what
//! they did, labels come from the semantic field, and the Draft plane
//! convention is stated. Everything goes through the same handlers the MCP
//! tools use.
use super::*;
use crate::plugins::authoring_guidance::GuidanceCardRegistry;
use crate::plugins::drafting::guidance::{register_guidance, DRAFTING_GUIDANCE_CARD_ID};
use crate::plugins::drafting_sheet::export_receipt::test_support::{mixed_draft_world, DRAFT_ID};

pub(super) fn tool_json(result: rmcp::model::CallToolResult) -> serde_json::Value {
    let encoded = serde_json::to_value(result).expect("serialize result");
    serde_json::from_str(
        encoded["content"][0]["text"]
            .as_str()
            .expect("text content"),
    )
    .expect("json payload")
}

pub(super) fn serve_world(world: World) -> (ModelApiServer, tokio::task::JoinHandle<()>) {
    let (sender, receiver) = mpsc::channel();
    let worker = tokio::task::spawn_blocking(move || {
        let mut world = world;
        while let Ok(request) = receiver.recv() {
            handle_model_api_request(&mut world, request);
        }
    });
    (
        ModelApiServer::new(ModelApiRequestSender::new(sender)),
        worker,
    )
}

fn world_with_drafting_card() -> World {
    let mut app = App::new();
    register_guidance(&mut app);
    let registry = app
        .world_mut()
        .remove_resource::<GuidanceCardRegistry>()
        .expect("registry");
    let mut world = init_model_api_test_world();
    world.insert_resource(registry);
    world
}

#[test]
fn drafting_guidance_card_is_served_and_every_must_read_resolves() {
    let world = world_with_drafting_card();
    let card = handle_get_guidance_card(&world, DRAFTING_GUIDANCE_CARD_ID.into())
        .expect("drafting card resolves");
    let body = card.body_markdown.expect("body");
    for required in [
        "drafting.toggle",
        "drafting.create_draft",
        "drafting.update_membership",
        "drafting.create_line",
        "drafting.create_text",
        "export_drawing",
        "export_drafting_sheet",
        "inspect_drawing_export",
        "SAVE / RELOAD",
        "get_render_settings",
        "toward_viewer",
    ] {
        assert!(body.contains(required), "card must cover {required}");
    }

    // Task-less sessions require it; every advertised id resolves.
    let snapshot = handle_get_capability_snapshot(&world, false);
    assert!(snapshot
        .must_read_guidance_card_ids
        .contains(&DRAFTING_GUIDANCE_CARD_ID.to_string()));
    for id in &snapshot.must_read_guidance_card_ids {
        assert!(
            handle_get_guidance_card(&world, id.clone()).is_ok(),
            "must-read card {id} must resolve"
        );
    }

    // A task that does not mention drafting lists it as optional, never drops it.
    let unrelated = handle_get_capability_snapshot_for_task(
        &world,
        false,
        &GuidanceTaskContext {
            task: Some("weather report summary".into()),
            element_classes: vec![],
        },
    );
    assert!(!unrelated
        .must_read_guidance_card_ids
        .contains(&DRAFTING_GUIDANCE_CARD_ID.to_string()));
    assert!(unrelated
        .optional_guidance
        .iter()
        .any(|entry| entry.id == DRAFTING_GUIDANCE_CARD_ID));
    let drafting = handle_get_capability_snapshot_for_task(
        &world,
        false,
        &GuidanceTaskContext {
            task: Some("export a drafting pdf".into()),
            element_classes: vec![],
        },
    );
    assert!(drafting
        .must_read_guidance_card_ids
        .contains(&DRAFTING_GUIDANCE_CARD_ID.to_string()));
}

#[tokio::test]
async fn drafting_guidance_is_in_the_packet_manifest_and_found_by_search() {
    let (sender, receiver) = mpsc::channel();
    let worker = tokio::task::spawn_blocking(move || {
        let mut world = world_with_drafting_card();
        world.insert_resource(ModelApiRuntimeInfo {
            instance_id: "drafting-guidance".into(),
            app_name: "test".into(),
            pid: 1,
            http_host: "127.0.0.1".into(),
            http_port: 24846,
            http_url: "http://127.0.0.1:24846/mcp".into(),
            registry_path: String::new(),
            started_at_unix_ms: 1,
            requested_port: None,
        });
        while let Ok(request) = receiver.recv() {
            handle_model_api_request(&mut world, request);
        }
    });
    let server = ModelApiServer::new(ModelApiRequestSender::new(sender));
    let welcome: AgentWelcome = server
        .negotiate_agent_session_tool(Parameters(AgentHello {
            task: Some("draft a mixed 2d 3d drawing".into()),
            ..Default::default()
        }))
        .await
        .unwrap()
        .into_typed()
        .unwrap();
    assert!(welcome
        .required_guidance_card_ids
        .contains(&DRAFTING_GUIDANCE_CARD_ID.to_string()));

    let first = tool_json(
        server
            .get_agent_guidance_packet_tool(Parameters(Default::default()))
            .await
            .unwrap(),
    );
    assert!(
        first.to_string().contains(DRAFTING_GUIDANCE_CARD_ID),
        "packet manifest lists the drafting card"
    );

    let found = tool_json(
        server
            .search_corpus_knowledge_tool(Parameters(KnowledgeSearchRequest {
                query: "how to export drawing pdf".into(),
                scope: Some("all".into()),
            }))
            .await
            .unwrap(),
    );
    let cards = found["guidance_cards"].as_array().expect("guidance_cards");
    assert!(cards
        .iter()
        .any(|card| card["card_id"] == DRAFTING_GUIDANCE_CARD_ID
            && card["next_tool"] == "get_guidance_card"));
    assert!(
        found.get("curation").is_none(),
        "a served operating-procedure card is not a missing-reference gap"
    );
    drop(server);
    worker.await.unwrap();
}

#[tokio::test]
async fn export_receipts_and_inspect_over_mcp() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (server, worker) = serve_world(mixed_draft_world());
    let svg = dir.path().join("mixed.svg");

    let receipt = tool_json(
        server
            .export_drafting_sheet_tool(Parameters(ExportDraftingSheetRequest {
                path: svg.display().to_string(),
                scale_denominator: Some(25.0),
            }))
            .await
            .unwrap(),
    );
    let on_disk = std::fs::read(&svg).expect("exported file");
    assert_eq!(receipt["bytes"], on_disk.len());
    assert!(receipt["digest"].as_str().unwrap().starts_with("blake3:"));
    assert_eq!(receipt["summary"]["scale_denominator"], 25.0);
    assert_eq!(receipt["summary"]["draft_id"], DRAFT_ID);
    assert_eq!(receipt["summary"]["projection"]["text_count"], 1);
    assert_eq!(receipt["summary"]["projection"]["model_member_count"], 1);
    assert_eq!(
        receipt["summary"]["draft_member_counts"]["annotation_2d"],
        2
    );
    assert_eq!(receipt["summary"]["output"]["entities"]["text"], 1);

    // export_drawing (the viewport entry point) is receipted as well.
    let pdf = dir.path().join("mixed.dxf");
    let pdf_receipt = tool_json(
        server
            .export_drawing_tool(Parameters(ExportDrawingRequest {
                path: pdf.display().to_string(),
            }))
            .await
            .unwrap(),
    );
    assert_eq!(pdf_receipt["format"], "dxf");
    assert_eq!(pdf_receipt["summary"]["output"]["well_formed"], true);

    // inspect returns the same summary and verifies the file.
    let inspected = tool_json(
        server
            .inspect_drawing_export_tool(Parameters(InspectDrawingExportRequest {
                path: svg.display().to_string(),
            }))
            .await
            .unwrap(),
    );
    assert_eq!(inspected["summary"], receipt["summary"]);
    assert_eq!(inspected["digest"], receipt["digest"]);
    assert_eq!(inspected["file"]["matches_receipt"], true);

    // A tampered file is reported, never described.
    std::fs::write(&svg, b"<svg>tampered</svg>").expect("tamper");
    let tampered = tool_json(
        server
            .inspect_drawing_export_tool(Parameters(InspectDrawingExportRequest {
                path: svg.display().to_string(),
            }))
            .await
            .unwrap(),
    );
    assert_eq!(tampered["file"]["matches_receipt"], false);
    assert!(!tampered.to_string().contains("tampered"));

    // Paths the session did not export are refused.
    let other = dir.path().join("other.svg");
    std::fs::write(&other, b"private").expect("write");
    for refused in [other.display().to_string(), "/etc/hosts".to_string()] {
        let error = server
            .inspect_drawing_export_tool(Parameters(InspectDrawingExportRequest { path: refused }))
            .await
            .expect_err("unregistered path must be refused");
        assert!(error
            .message
            .contains("not a drawing export produced by this session"));
    }
    drop(server);
    worker.await.unwrap();
}

#[test]
fn undo_and_redo_report_the_command_label_and_new_revision() {
    use crate::plugins::command_registry::execute_command_non_interactive;

    let mut world = init_model_api_test_world();
    let mut app = App::new();
    app.add_plugins(crate::plugins::command_registry::CommandRegistryPlugin);
    crate::plugins::command_registry::register_core_commands(&mut app);
    let registry = app
        .world_mut()
        .remove_resource::<crate::plugins::command_registry::CommandRegistry>()
        .expect("command registry");
    world.insert_resource(registry);
    handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 0.5, 0.0]),
            size: Some([1.0, 1.0, 1.0]),
            ..Default::default()
        },
    )
    .expect("create box");
    let before = world.resource::<History>().revision_token();

    let undone = execute_command_non_interactive(&mut world, "core.undo", &serde_json::json!({}))
        .expect("undo")
        .output
        .expect("undo output");
    assert_eq!(undone["action"], "undo");
    assert_eq!(undone["changed"], true);
    assert!(undone["label"]
        .as_str()
        .is_some_and(|label| !label.is_empty()));
    assert_ne!(undone["model_revision"]["revision"], before.revision);
    assert_eq!(undone["redo_available"], true);

    let redone = execute_command_non_interactive(&mut world, "core.redo", &serde_json::json!({}))
        .expect("redo")
        .output
        .expect("redo output");
    assert_eq!(redone["action"], "redo");
    assert_eq!(redone["label"], undone["label"]);
    assert!(
        redone["model_revision"]["revision"].as_u64()
            > undone["model_revision"]["revision"].as_u64()
    );

    let _ = execute_command_non_interactive(&mut world, "core.undo", &serde_json::json!({}));
    let nothing = execute_command_non_interactive(&mut world, "core.undo", &serde_json::json!({}))
        .expect("undo on empty history")
        .output
        .expect("output");
    assert_eq!(nothing["changed"], false);
    assert_eq!(nothing["reason"], "nothing_to_undo");
}

#[test]
fn semantic_label_is_what_list_entities_and_details_show() {
    let mut world = init_model_api_test_world();
    let id = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 0.5, 0.0]),
            size: Some([1.0, 1.0, 1.0]),
            semantic: Some(SemanticEntityAnnotationRequest {
                parameters: serde_json::json!({"label": "  Drafting test block A "}),
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .expect("create labelled box");
    let plain = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([3.0, 0.5, 0.0]),
            size: Some([1.0, 1.0, 1.0]),
            ..Default::default()
        },
    )
    .expect("create plain box");
    flush_model_api_write_pipeline(&mut world);

    let entries = list_entities(&world);
    let label_of = |id: u64| {
        entries
            .iter()
            .find(|entry| entry.element_id == id)
            .map(|entry| entry.label.clone())
            .expect("entry")
    };
    assert_eq!(label_of(id), "Drafting test block A");
    assert!(
        label_of(plain).starts_with("Box at"),
        "unlabelled keeps the fallback"
    );
    let details = get_entity_details(&world, ElementId(id)).expect("details");
    assert_eq!(details.label, "Drafting test block A");
}
