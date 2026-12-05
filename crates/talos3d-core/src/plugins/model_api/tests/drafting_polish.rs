//! TALOS-vzwlbjes: drafting polish from isolated acceptance run 3. Every test
//! goes through the same handlers the MCP tools use.
use super::drafting_gaps::{serve_world, tool_json};
use super::*;
use crate::plugins::drafting::{
    draft::DraftFactory,
    primitive::{
        DraftCircleFactory, DraftLineFactory, DraftPolylineFactory, DraftRectangleFactory,
        DraftTextFactory,
    },
    DimPrimitive, DimensionStyleRegistry, DraftCircle, DraftLine, DraftNode, DraftPolyline,
    DraftPrimitiveGeometry, DraftPrimitiveNode, DraftRectangle, DraftText, DraftingWorkspaceState,
};
use crate::plugins::drafting_sheet::export_receipt::test_support::mixed_draft_world;
use serde_json::json;

const LINE: u64 = 21;
const RECTANGLE: u64 = 22;
const CIRCLE: u64 = 23;
const TEXT: u64 = 24;
const POLYLINE: u64 = 25;
const DRAFT: u64 = 30;

fn annotation(geometry: DraftPrimitiveGeometry) -> DraftPrimitiveNode {
    DraftPrimitiveNode {
        geometry,
        layer: "Default".into(),
        style_name: "architectural_metric".into(),
        visible: true,
    }
}

/// A model-api world holding one Draft with one annotation of every kind.
fn annotation_world() -> World {
    let mut world = init_model_api_test_world();
    {
        let mut registry = world.resource_mut::<CapabilityRegistry>();
        registry.register_factory(DraftFactory);
        registry.register_factory(DraftLineFactory);
        registry.register_factory(DraftPolylineFactory);
        registry.register_factory(DraftRectangleFactory);
        registry.register_factory(DraftCircleFactory);
        registry.register_factory(DraftTextFactory);
    }
    world.init_resource::<DimensionStyleRegistry>();
    world.init_resource::<DraftingWorkspaceState>();
    world.resource_mut::<ElementIdAllocator>().set_next(100);
    let geometries = [
        (
            LINE,
            DraftPrimitiveGeometry::Line(DraftLine {
                a: Vec2::new(0.0, 0.0),
                b: Vec2::new(2.0, 0.0),
            }),
        ),
        (
            RECTANGLE,
            DraftPrimitiveGeometry::Rectangle(DraftRectangle {
                center: Vec2::new(1.0, 1.0),
                half_extents: Vec2::new(1.0, 0.5),
                rotation_rad: 0.0,
            }),
        ),
        (
            CIRCLE,
            DraftPrimitiveGeometry::Circle(DraftCircle {
                center: Vec2::new(4.0, 4.0),
                radius: 1.0,
            }),
        ),
        (
            TEXT,
            DraftPrimitiveGeometry::Text(DraftText {
                anchor: Vec2::new(0.0, 3.0),
                content: "NOTE".into(),
                rotation_rad: 0.0,
            }),
        ),
        (
            POLYLINE,
            DraftPrimitiveGeometry::Polyline(DraftPolyline {
                points: vec![Vec2::ZERO, Vec2::new(1.0, 0.0), Vec2::new(1.0, 1.0)],
                closed: false,
            }),
        ),
    ];
    let mut draft = DraftNode::new("Polish");
    for (id, geometry) in geometries {
        world.spawn((ElementId(id), annotation(geometry)));
        draft.members.push(ElementId(id));
    }
    world.spawn((ElementId(DRAFT), draft));
    world
}

fn geometry_of(world: &World, id: u64) -> serde_json::Value {
    get_entity_details(world, ElementId(id))
        .expect("details")
        .snapshot["node"]["geometry"]
        .clone()
}

fn set(world: &mut World, id: u64, name: &str, value: serde_json::Value) {
    let depth = world.resource::<History>().undo_stack_len();
    handle_set_property(world, id, name, value)
        .unwrap_or_else(|error| panic!("set {name} on {id}: {error}"));
    assert_eq!(
        world.resource::<History>().undo_stack_len(),
        depth + 1,
        "{name} on {id} is exactly one undoable step"
    );
}

fn undo(world: &mut World) {
    world.resource_mut::<PendingCommandQueue>().queue_undo();
    crate::plugins::history::apply_pending_history_commands_for_test(world);
}

fn redo(world: &mut World) {
    world.resource_mut::<PendingCommandQueue>().queue_redo();
    crate::plugins::history::apply_pending_history_commands_for_test(world);
}

#[test]
fn every_annotation_kind_is_editable_in_place_as_one_undo_step_each() {
    let mut world = annotation_world();

    // They are listed as editable properties, not only settable.
    let editable = |world: &World, id: u64| -> Vec<String> {
        get_entity_details(world, ElementId(id))
            .expect("details")
            .properties
            .into_iter()
            .filter(|property| property.editable)
            .map(|property| property.name)
            .collect()
    };
    for (id, names) in [
        (LINE, vec!["a", "b"]),
        (RECTANGLE, vec!["center", "size", "rotation_rad"]),
        (CIRCLE, vec!["center", "radius"]),
        (TEXT, vec!["anchor", "content", "rotation_rad"]),
        (POLYLINE, vec!["points", "closed"]),
    ] {
        let listed = editable(&world, id);
        for name in names {
            assert!(
                listed.iter().any(|n| n == name),
                "{id}: {name} in {listed:?}"
            );
        }
        assert!(
            listed.iter().any(|n| n == "layer"),
            "{id}: layer stays editable"
        );
    }

    set(&mut world, CIRCLE, "radius", json!(2.5));
    assert_eq!(geometry_of(&world, CIRCLE)["radius"], 2.5);
    set(&mut world, RECTANGLE, "size", json!([6.0, 2.0]));
    assert_eq!(
        geometry_of(&world, RECTANGLE)["half_extents"],
        json!([3.0, 1.0])
    );
    set(&mut world, LINE, "b", json!([5.0, 1.0]));
    assert_eq!(geometry_of(&world, LINE)["b"], json!([5.0, 1.0]));
    set(&mut world, TEXT, "content", json!("REVISED"));
    assert_eq!(geometry_of(&world, TEXT)["content"], "REVISED");
    set(&mut world, POLYLINE, "closed", json!(true));
    set(
        &mut world,
        POLYLINE,
        "points",
        json!([[0.0, 0.0], [3.0, 0.0], [3.0, 3.0], [0.0, 3.0]]),
    );
    assert_eq!(
        geometry_of(&world, POLYLINE)["points"]
            .as_array()
            .map(Vec::len),
        Some(4)
    );

    // The inspector shows the edited value.
    let radius = get_entity_details(&world, ElementId(CIRCLE))
        .expect("details")
        .properties
        .into_iter()
        .find(|property| property.name == "radius")
        .expect("radius");
    assert_eq!(radius.value, json!(2.5));

    // Each edit undoes on its own, newest first.
    undo(&mut world);
    undo(&mut world);
    assert_eq!(geometry_of(&world, POLYLINE)["closed"], false);
    assert_eq!(
        geometry_of(&world, POLYLINE)["points"]
            .as_array()
            .map(Vec::len),
        Some(3)
    );
    for _ in 0..4 {
        undo(&mut world);
    }
    assert_eq!(geometry_of(&world, CIRCLE)["radius"], 1.0);
    assert_eq!(geometry_of(&world, LINE)["b"], json!([2.0, 0.0]));
    assert_eq!(geometry_of(&world, TEXT)["content"], "NOTE");
    assert_eq!(
        geometry_of(&world, RECTANGLE)["half_extents"],
        json!([1.0, 0.5])
    );
    redo(&mut world);
    assert_eq!(geometry_of(&world, CIRCLE)["radius"], 2.5);
}

#[test]
fn invalid_annotation_edits_are_refused_without_a_history_step() {
    let mut world = annotation_world();
    let depth = world.resource::<History>().undo_stack_len();
    for (id, name, value) in [
        (CIRCLE, "radius", json!(-1.0)),
        (CIRCLE, "radius", json!("big")),
        (RECTANGLE, "size", json!([0.0, 2.0])),
        (LINE, "b", json!([0.0, 0.0])),
        (TEXT, "content", json!("   ")),
        (CIRCLE, "no_such_property", json!(1)),
        (LINE, "radius", json!(1.0)),
    ] {
        assert!(
            handle_set_property(&mut world, id, name, value.clone()).is_err(),
            "{id} {name}={value} must be refused"
        );
    }
    assert_eq!(world.resource::<History>().undo_stack_len(), depth);
    assert_eq!(geometry_of(&world, CIRCLE)["radius"], 1.0);
    let error = handle_set_property(&mut world, LINE, "radius", json!(1.0)).unwrap_err();
    assert!(
        error.contains("a, b"),
        "error lists the valid names: {error}"
    );
}

#[test]
fn annotation_edits_persist_through_the_authored_snapshot() {
    let mut world = annotation_world();
    set(&mut world, CIRCLE, "radius", json!(3.0));
    set(&mut world, TEXT, "content", json!("PERSISTED"));
    let registry = world.resource::<CapabilityRegistry>();
    for (id, type_name, key, expected) in [
        (CIRCLE, "draft_circle", "radius", json!(3.0)),
        (TEXT, "draft_text", "content", json!("PERSISTED")),
    ] {
        let snapshot = capture_entity_snapshot(&world, ElementId(id)).expect("snapshot");
        // The same JSON the document persists, restored through the factory.
        let restored = registry
            .factory_for(type_name)
            .expect("factory")
            .from_persisted_json(&snapshot.to_json())
            .expect("restore");
        assert_eq!(restored.to_json()["node"]["geometry"][key], expected);
    }
}

/// The one scene live Drafting and every export consume, built from `world`.
fn scene_with_ortho_camera(world: &mut World) -> crate::plugins::drafting_sheet::DrawingScene {
    use bevy::camera::{OrthographicProjection, Projection};
    let existing: Vec<Entity> = world
        .query_filtered::<Entity, With<crate::plugins::camera::OrbitCamera>>()
        .iter(world)
        .collect();
    for entity in existing {
        world.despawn(entity);
    }
    {
        let mut orthographic = OrthographicProjection::default_3d();
        orthographic.area = Rect::from_center_size(Vec2::ZERO, Vec2::new(40.0, 40.0));
        let mut orbit = crate::plugins::camera::OrbitCamera::default();
        orbit.projection_mode = crate::plugins::camera::CameraProjectionMode::Isometric;
        orbit.radius = 10.0;
        world.spawn((
            orbit,
            GlobalTransform::from(
                Transform::from_xyz(0.0, 0.0, 10.0).looking_at(Vec3::ZERO, Vec3::Y),
            ),
            Projection::Orthographic(orthographic),
        ));
    }
    let view = crate::plugins::drafting_sheet::sheet_view_from_active_camera(world, 50.0, 10.0)
        .expect("ortho view");
    crate::plugins::drafting_sheet::build_drawing_scene(world, &view).expect("scene")
}

#[test]
fn drawing_scene_reflects_an_edited_annotation() {
    let mut world = annotation_world();
    world
        .resource_mut::<DraftingWorkspaceState>()
        .select_draft(Some(ElementId(DRAFT)));
    let extent = |scene: &crate::plugins::drafting_sheet::DrawingScene| {
        scene
            .annotations
            .iter()
            .flat_map(|annotation| annotation.primitives.iter())
            .filter_map(|primitive| match primitive {
                DimPrimitive::LineSegment { a, b, .. } => Some([*a, *b]),
                _ => None,
            })
            .flatten()
            .fold(0.0_f32, |max, point| {
                max.max(point.x.abs()).max(point.y.abs())
            })
    };
    let texts = |scene: &crate::plugins::drafting_sheet::DrawingScene| -> Vec<String> {
        scene
            .annotations
            .iter()
            .flat_map(|annotation| annotation.primitives.iter())
            .filter_map(|primitive| match primitive {
                DimPrimitive::Text { content, .. } => Some(content.clone()),
                _ => None,
            })
            .collect()
    };
    let before = scene_with_ortho_camera(&mut world);
    assert_eq!(texts(&before), vec!["NOTE".to_string()]);

    set(&mut world, TEXT, "content", json!("EDITED"));
    set(&mut world, CIRCLE, "radius", json!(4.0));
    let after = scene_with_ortho_camera(&mut world);
    assert_eq!(texts(&after), vec!["EDITED".to_string()]);
    assert!(
        extent(&after) > extent(&before),
        "the larger circle is projected"
    );
}

// ---------------------------------------------------------------------------
// Item 2: view export vs paper export.
// ---------------------------------------------------------------------------

fn close(value: &serde_json::Value, expected: f64) -> bool {
    value.as_f64().is_some_and(|v| (v - expected).abs() < 0.6)
}

#[tokio::test]
async fn view_export_and_paper_export_state_which_page_they_write() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (server, worker) = serve_world(mixed_draft_world());

    let view = tool_json(
        server
            .export_drawing_tool(Parameters(ExportDrawingRequest {
                path: dir.path().join("view.svg").display().to_string(),
            }))
            .await
            .unwrap(),
    );
    let page = &view["summary"]["page"];
    assert_eq!(page["extent"], "view_content");
    assert_eq!(page["draft_paper_mm"], json!([297.0, 210.0]));
    assert!(page["note"]
        .as_str()
        .unwrap()
        .contains("export_drafting_sheet"));
    let view_width = view["summary"]["sheet_mm"][0].as_f64().unwrap();
    assert!(
        view_width < 297.0,
        "view export is content-fitted, got {view_width}"
    );
    assert_eq!(view["summary"]["sheet_mm"], page["content_mm"]);

    for format in ["svg", "pdf", "dxf", "png"] {
        let paper = tool_json(
            server
                .export_drafting_sheet_tool(Parameters(ExportDraftingSheetRequest {
                    path: dir
                        .path()
                        .join(format!("paper.{format}"))
                        .display()
                        .to_string(),
                    scale_denominator: None,
                }))
                .await
                .unwrap(),
        );
        let summary = &paper["summary"];
        assert_eq!(summary["page"]["extent"], "draft_paper", "{format}");
        assert_eq!(summary["sheet_mm"], json!([297.0, 210.0]), "{format}");
        assert_eq!(summary["page"]["content_fits_paper"], true, "{format}");
        assert!(
            summary["page"]["note"].as_str().unwrap().contains("297"),
            "{format}"
        );
        if format == "svg" || format == "pdf" {
            // The page size the file itself declares, not only the receipt.
            let size = &summary["output"]["size_mm"];
            assert!(
                close(&size[0], 297.0) && close(&size[1], 210.0),
                "{format}: {size}"
            );
        }
        // Same content either way: the paper only changes the page.
        assert_eq!(
            summary["projection"], view["summary"]["projection"],
            "{format}"
        );
    }

    // Content larger than the paper is reported, never silently accepted.
    let large = tool_json(
        server
            .export_drafting_sheet_tool(Parameters(ExportDraftingSheetRequest {
                path: dir.path().join("large.svg").display().to_string(),
                scale_denominator: Some(1.0),
            }))
            .await
            .unwrap(),
    );
    assert_eq!(large["summary"]["page"]["content_fits_paper"], false);
    assert!(large["summary"]["page"]["note"]
        .as_str()
        .unwrap()
        .contains("clipped"));
    drop(server);
    worker.await.unwrap();
}

#[tokio::test]
async fn paper_export_without_a_draft_says_there_is_no_paper() {
    let mut world = mixed_draft_world();
    let draft = {
        let mut query = world.query::<(Entity, &DraftNode)>();
        query
            .iter(&world)
            .next()
            .map(|(entity, _)| entity)
            .expect("draft")
    };
    world.despawn(draft);
    world
        .resource_mut::<DraftingWorkspaceState>()
        .select_draft(None);
    let dir = tempfile::tempdir().expect("tempdir");
    let (server, worker) = serve_world(world);
    let receipt = tool_json(
        server
            .export_drafting_sheet_tool(Parameters(ExportDraftingSheetRequest {
                path: dir.path().join("none.svg").display().to_string(),
                scale_denominator: None,
            }))
            .await
            .unwrap(),
    );
    let page = &receipt["summary"]["page"];
    assert_eq!(page["extent"], "view_content");
    assert!(page.get("draft_paper_mm").is_none());
    assert!(page["note"].as_str().unwrap().contains("no Draft"));
    drop(server);
    worker.await.unwrap();
}

#[test]
fn export_tools_and_card_say_which_page_each_writes() {
    let mut app = App::new();
    crate::plugins::drafting::guidance::register_guidance(&mut app);
    let card = handle_get_guidance_card(
        app.world(),
        crate::plugins::drafting::guidance::DRAFTING_GUIDANCE_CARD_ID.into(),
    )
    .expect("card");
    let body = card.body_markdown.expect("body");
    assert!(body.contains("VIEW export"));
    assert!(body.contains("PAPER export"));
    assert!(body.contains("summary.page"));
    let tools = super::server::profile_tool_catalog().router.list_all();
    let describe = |name: &str| {
        tools
            .iter()
            .find(|tool| tool.name == name)
            .and_then(|tool| tool.description.as_deref().map(str::to_owned))
            .unwrap_or_default()
    };
    assert!(describe("export_drawing").contains("VIEW export"));
    assert!(describe("export_drawing").contains("export_drafting_sheet"));
    assert!(describe("export_drafting_sheet").contains("PAPER export"));
}

// ---------------------------------------------------------------------------
// Item 3: undo/redo name the edit.
// ---------------------------------------------------------------------------

fn box_world_with_registry() -> (World, u64) {
    let mut world = init_model_api_test_world();
    let id = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 0.5, 0.0]),
            size: Some([1.0, 1.0, 1.0]),
            ..Default::default()
        },
    )
    .expect("create box");
    flush_model_api_write_pipeline(&mut world);
    (world, id)
}

#[test]
fn captured_plans_label_history_with_the_edit_and_its_subject() {
    let (mut world, id) = box_world_with_registry();
    handle_transform(
        &mut world,
        TransformToolRequest {
            element_ids: vec![id],
            operation: "move".into(),
            axis: None,
            value: json!([2.0, 0.0, 0.0]),
            pivot: None,
        },
    )
    .expect("move");
    assert_eq!(
        world.resource::<History>().next_undo_label().as_deref(),
        Some("Move box")
    );

    handle_set_property(&mut world, id, "half_extents", json!([0.5, 1.5, 0.5]))
        .expect("set property");
    let label = world
        .resource::<History>()
        .next_undo_label()
        .expect("label");
    assert_eq!(label, "Set box half extents");
    assert_ne!(label, "Apply captured edit plan");

    // Undo then redo report the same names through the command receipts.
    let outcome = |world: &mut World, command: &str| {
        let mut app = App::new();
        app.add_plugins(crate::plugins::command_registry::CommandRegistryPlugin);
        crate::plugins::command_registry::register_core_commands(&mut app);
        let registry = app
            .world_mut()
            .remove_resource::<crate::plugins::command_registry::CommandRegistry>()
            .expect("command registry");
        world.insert_resource(registry);
        crate::plugins::command_registry::execute_command_non_interactive(
            world,
            command,
            &json!({}),
        )
        .expect("command")
        .output
        .expect("output")
    };
    let undone = outcome(&mut world, "core.undo");
    assert_eq!(undone["label"], "Set box half extents");
    assert_eq!(undone["next_undo_label"], "Move box");
    assert_eq!(undone["next_redo_label"], "Set box half extents");
    let undone_move = outcome(&mut world, "core.undo");
    assert_eq!(undone_move["label"], "Move box");
    let redone = outcome(&mut world, "core.redo");
    assert_eq!(redone["label"], "Move box");
    assert_eq!(redone["next_undo_label"], "Move box");
}

#[test]
fn annotation_edits_are_named_in_history_by_kind() {
    let mut world = annotation_world();
    set(&mut world, CIRCLE, "radius", json!(2.0));
    assert_eq!(
        world.resource::<History>().next_undo_label().as_deref(),
        Some("Set circle radius")
    );
    handle_transform(
        &mut world,
        TransformToolRequest {
            element_ids: vec![CIRCLE],
            operation: "move".into(),
            axis: None,
            value: json!([1.0, 0.0, 0.0]),
            pivot: None,
        },
    )
    .expect("move annotation");
    assert_eq!(
        world.resource::<History>().next_undo_label().as_deref(),
        Some("Move circle")
    );
}

#[test]
fn history_menu_names_the_next_undo_and_redo() {
    use crate::plugins::command_registry::{
        refresh_command_toggle_states, CommandRegistry, CommandToggleStates,
    };
    let mut world = annotation_world();
    let mut app = App::new();
    app.add_plugins(crate::plugins::command_registry::CommandRegistryPlugin);
    crate::plugins::command_registry::register_core_commands(&mut app);
    let registry = app
        .world_mut()
        .remove_resource::<CommandRegistry>()
        .expect("command registry");
    world.insert_resource(registry);
    let descriptor = |world: &World, id: &str| {
        world
            .resource::<CommandRegistry>()
            .commands()
            .find(|descriptor| descriptor.id == id)
            .cloned()
            .expect("descriptor")
    };

    // Nothing to name yet: the static labels.
    refresh_command_toggle_states(&mut world);
    let undo = descriptor(&world, "core.undo");
    assert_eq!(
        world.resource::<CommandToggleStates>().label_for(&undo),
        "Undo"
    );

    set(&mut world, CIRCLE, "radius", json!(2.0));
    refresh_command_toggle_states(&mut world);
    let states = world.resource::<CommandToggleStates>();
    assert_eq!(states.label_for(&undo), "Undo Set circle radius");
    assert_eq!(states.label_for(&descriptor(&world, "core.redo")), "Redo");

    undo_via_queue(&mut world);
    refresh_command_toggle_states(&mut world);
    let states = world.resource::<CommandToggleStates>();
    assert_eq!(
        states.label_for(&descriptor(&world, "core.redo")),
        "Redo Set circle radius"
    );
}

fn undo_via_queue(world: &mut World) {
    undo(world);
}

// ---------------------------------------------------------------------------
// Item 5: one label resolver.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn ux_observe_and_list_entities_agree_on_semantic_labels() {
    let (mut world, plain) = box_world_with_registry();
    let labelled = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([3.0, 0.5, 0.0]),
            size: Some([1.0, 1.0, 1.0]),
            semantic: Some(SemanticEntityAnnotationRequest {
                parameters: json!({"label": " Polish block "}),
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .expect("create labelled box");
    flush_model_api_write_pipeline(&mut world);
    let listed = list_entities(&world);
    let list_label = |id: u64| {
        listed
            .iter()
            .find(|entry| entry.element_id == id)
            .map(|entry| entry.label.clone())
            .expect("entry")
    };

    let observed = crate::plugins::ux_harness::observe_entity_projections_for_test(&mut world);
    let observe_label = |id: u64| {
        observed
            .iter()
            .find(|entry| entry.element_id == id)
            .map(|entry| entry.label.clone())
            .expect("projection")
    };
    assert_eq!(list_label(labelled), "Polish block");
    assert_eq!(observe_label(labelled), "Polish block");
    // Without an author label every surface keeps the same geometric fallback.
    assert_eq!(observe_label(plain), list_label(plain));
    assert!(observe_label(plain).starts_with("Box at"));
}
