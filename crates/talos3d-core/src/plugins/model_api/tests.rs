use super::*;
use crate::capability_registry::CapabilityRegistry;
#[cfg(feature = "model-api")]
use crate::importers::obj::ObjImporter;
#[cfg(feature = "model-api")]
use crate::plugins::command_registry::{execute_command, CommandRegistry};
#[cfg(feature = "model-api")]
use crate::plugins::commands::find_entity_by_element_id_readonly;
use crate::plugins::modeling::definition_assets::DefinitionWorldExt;
#[cfg(feature = "model-api")]
use crate::plugins::modeling::snapshots::TriangleMeshFactory;
#[cfg(feature = "model-api")]
use crate::plugins::modeling::{
    fillet::{ChamferFactory, FilletFactory},
    primitives::{CylinderPrimitive, SpherePrimitive},
};
use crate::plugins::modeling::{
    generic_factory::PrimitiveFactory,
    primitives::{BoxPrimitive, PlanePrimitive, Polyline, ShapeRotation},
    profile::{Profile2d, ProfileExtrusion},
    snapshots::PolylineFactory,
};
#[cfg(feature = "model-api")]
use crate::plugins::{
    commands::{
        ApplyEntityChangesCommand, BeginCommandGroup, CreateBoxCommand, CreateCylinderCommand,
        CreateEntityCommand, CreatePlaneCommand, CreatePolylineCommand, CreateSphereCommand,
        CreateTriangleMeshCommand, DeleteEntitiesCommand, EndCommandGroup,
        ResolvedDeleteEntitiesCommand,
    },
    dimension_line::{DimensionLineFactory, DimensionLineVisibility},
    document_properties::DocumentProperties,
    document_state::DocumentState,
    guide_line::{GuideLineFactory, GuideLineVisibility},
    history::{History, PendingCommandQueue},
    identity::ElementIdAllocator,
    import::ImportRegistry,
    persistence::OpaquePersistedEntities,
    property_edit::PropertyEditState,
    toolbar::{
        ToolbarDescriptor, ToolbarDock, ToolbarLayoutEntry, ToolbarLayoutState, ToolbarRegistry,
        ToolbarSection,
    },
    tools::ActiveTool,
    transform::{TransformMode, TransformPreviewModifiers, TransformState},
};
use serde_json::json;
#[cfg(feature = "model-api")]
use serde_json::Value;
#[cfg(feature = "model-api")]
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn list_entities_and_model_summary_reflect_authored_world() {
    let mut world = World::new();
    let mut registry = CapabilityRegistry::default();
    registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
    registry.register_factory(PrimitiveFactory::<PlanePrimitive>::new());
    registry.register_factory(PolylineFactory);
    world.insert_resource(registry);

    world.spawn((
        ElementId(1),
        BoxPrimitive {
            centre: Vec3::new(2.0, 1.0, 1.5),
            half_extents: Vec3::new(0.5, 0.5, 0.5),
        },
        ShapeRotation::default(),
    ));
    world.spawn((
        ElementId(2),
        PlanePrimitive {
            corner_a: Vec2::new(-1.0, -2.0),
            corner_b: Vec2::new(3.0, 2.0),
            elevation: 0.4,
        },
        ShapeRotation(Quat::from_rotation_y(0.2)),
    ));
    world.spawn((
        ElementId(3),
        Polyline {
            points: vec![Vec3::ZERO, Vec3::new(1.0, 0.0, 1.0)],
        },
    ));

    let entities = list_entities(&world);
    assert_eq!(entities.len(), 3);
    assert_eq!(entities[0].entity_type, "box");
    assert_eq!(entities[1].entity_type, "plane");
    assert_eq!(entities[2].entity_type, "polyline");

    let summary = model_summary(&world);
    assert_eq!(summary.entity_counts.get("box"), Some(&1));
    assert_eq!(summary.entity_counts.get("plane"), Some(&1));
    assert_eq!(summary.entity_counts.get("polyline"), Some(&1));
    assert!(summary.bounding_box.is_some());
}

#[test]
fn model_summary_uses_primitive_extents_not_only_centres() {
    let mut world = World::new();
    let mut registry = CapabilityRegistry::default();
    registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
    registry.register_factory(PrimitiveFactory::<ProfileExtrusion>::new());
    world.insert_resource(registry);

    world.spawn((
        ElementId(1),
        BoxPrimitive {
            centre: Vec3::new(10.0, 2.0, -3.0),
            half_extents: Vec3::new(2.0, 0.5, 4.0),
        },
        ShapeRotation::default(),
    ));
    world.spawn((
        ElementId(2),
        ProfileExtrusion {
            centre: Vec3::ZERO,
            profile: Profile2d::rectangle(4.0, 0.2),
            height: 1.0,
        },
        ShapeRotation(Quat::from_rotation_z(std::f32::consts::FRAC_PI_4)),
    ));

    let bounding_box = model_summary(&world)
        .bounding_box
        .expect("summary should contain authored primitive bounds");

    assert!(
        bounding_box.min[0] <= -1.4,
        "min x = {:?}",
        bounding_box.min
    );
    assert!(
        bounding_box.max[0] >= 12.0,
        "max x = {:?}",
        bounding_box.max
    );
    assert!(
        bounding_box.min[1] <= -1.4,
        "min y = {:?}",
        bounding_box.min
    );
    assert!(bounding_box.max[1] >= 2.5, "max y = {:?}", bounding_box.max);
    assert_eq!(bounding_box.min[2], -7.0);
    assert_eq!(bounding_box.max[2], 1.0);
}

#[cfg(feature = "model-api")]
#[test]
fn list_element_classes_exposes_per_state_obligation_ladder() {
    use crate::capability_registry::{ElementClassDescriptor, ElementClassId, ObligationTemplate};
    use crate::plugins::refinement::{ClaimPath, ObligationId, RefinementState, SemanticRole};
    use std::collections::HashMap;

    let mut class_min_obligations: HashMap<RefinementState, Vec<ObligationTemplate>> =
        HashMap::new();
    class_min_obligations.insert(
        RefinementState::Constructible,
        vec![ObligationTemplate {
            id: ObligationId("structure".into()),
            role: SemanticRole("primary_structure".into()),
            required_by_state: RefinementState::Constructible,
        }],
    );
    let mut class_min_promotion_critical_paths: HashMap<RefinementState, Vec<ClaimPath>> =
        HashMap::new();
    class_min_promotion_critical_paths.insert(
        RefinementState::Constructible,
        vec![ClaimPath("thickness_mm".into())],
    );

    let mut registry = CapabilityRegistry::default();
    registry.register_element_class(ElementClassDescriptor {
        id: ElementClassId("wall_assembly".into()),
        label: "Wall Assembly".into(),
        description: "test".into(),
        semantic_roles: vec![SemanticRole("primary_structure".into())],
        class_min_obligations,
        class_min_promotion_critical_paths,
        parameter_schema: serde_json::json!({}),
    });

    let mut world = World::new();
    world.insert_resource(registry);

    let classes = handle_list_element_classes(&world);
    assert_eq!(classes.len(), 1);
    // Only the Constructible state carries content, so exactly one rung is
    // surfaced through the MCP-facing handler.
    let ladder = &classes[0].obligations_by_state;
    assert_eq!(ladder.len(), 1);
    assert_eq!(ladder[0].refinement_state, "Constructible");
    assert_eq!(ladder[0].obligations.len(), 1);
    assert_eq!(ladder[0].obligations[0].id, "structure");
    assert_eq!(ladder[0].obligations[0].role, "primary_structure");
    assert_eq!(ladder[0].obligations[0].required_by_state, "Constructible");
    assert_eq!(
        ladder[0].promotion_critical_paths,
        vec!["thickness_mm".to_string()]
    );
}

#[cfg(feature = "model-api")]
/// The snapshot counts skills exactly as `list_agent_skills` serves them:
/// procedures, reference records and the shared-corpus subset.
#[test]
fn capability_snapshot_counts_served_skills_by_kind_and_source() {
    let skill = |id: &str, cloud: bool, reference: bool| {
        serde_json::from_value::<crate::plugins::agent_skills::AgentSkillSummary>(serde_json::json!({
            "id": id, "title": id, "summary": "s", "task_tags": [],
            "must_read_at_bootstrap": false,
            "referenced_tool_ids": if reference { serde_json::json!([]) } else { serde_json::json!(["create_box"]) },
            "required_tool_ids": if reference { serde_json::json!(["lookup_source_passage"]) } else { serde_json::json!([]) },
            "forbidden_tool_ids": [], "validation_tool_ids": [], "success_criteria": [],
            "stop_conditions": [], "trust_level": "reviewed",
            "source_path": cloud.then(|| format!("cloud:{}", "a".repeat(64))),
        }))
        .unwrap()
    };
    let skills = [
        skill("procedure.shared", true, false),
        skill("procedure.compiled", false, false),
        skill("reference.shared", true, true),
    ];
    assert!(skills[2].is_reference_pointer() && !skills[0].is_reference_pointer());
    let mut snapshot = CapabilitySnapshotInfo::empty(false);
    snapshot.count_agent_skills(&skills);
    assert_eq!(snapshot.summary.agent_skill_count, 2);
    assert_eq!(snapshot.summary.agent_skill_reference_record_count, 1);
    assert_eq!(snapshot.summary.agent_skill_shared_count, 2);
    assert_eq!(
        snapshot.computed.agent_skill_ids,
        vec![
            "procedure.compiled".to_string(),
            "procedure.shared".to_string()
        ]
    );
}

#[cfg(feature = "model-api")]
#[test]
fn capability_snapshot_reports_registry_counts_and_no_curated_paths() {
    use crate::capability_registry::{
        CatalogCategory, CatalogProviderDescriptor, CatalogProviderId, ElementClassDescriptor,
        ElementClassId, LicenseTag,
    };
    use crate::plugins::authoring_guidance::{
        AuthoringGuidance, ComponentStructurePolicy, GuidanceReference,
    };
    use crate::plugins::refinement::SemanticRole;
    use std::sync::Arc;

    let mut world = World::new();
    let mut registry = CapabilityRegistry::default();
    registry.register_element_class(ElementClassDescriptor {
        id: ElementClassId("wall_assembly".into()),
        label: "Wall Assembly".into(),
        description: "test".into(),
        semantic_roles: vec![SemanticRole("primary_structure".into())],
        class_min_obligations: std::collections::HashMap::new(),
        class_min_promotion_critical_paths: std::collections::HashMap::new(),
        parameter_schema: json!({}),
    });
    registry.register_catalog_provider(CatalogProviderDescriptor {
        id: CatalogProviderId("dimensional_lumber_metric".into()),
        label: "Metric lumber".into(),
        description: "test".into(),
        category: CatalogCategory::DimensionalLumber,
        region: Some("SE_EU".into()),
        license: LicenseTag::Cc0,
        source_version: "test".into(),
        query_fn: Arc::new(|_| Vec::new()),
    });
    world.insert_resource(registry);
    world.insert_resource(AuthoringGuidance {
        guidance_id: "test.guidance".into(),
        version: 1,
        prompt_text: "Use curated paths.".into(),
        component_structure: ComponentStructurePolicy::default(),
        references: vec![GuidanceReference {
            kind: "tool".into(),
            target: "request_corpus_expansion".into(),
            note: None,
        }],
        guidance_chapters: Vec::new(),
    });

    let snapshot = handle_get_capability_snapshot(&world, false);
    assert_eq!(snapshot.summary.element_class_count, 1);
    assert_eq!(snapshot.summary.recipe_family_count, 0);
    assert_eq!(snapshot.summary.catalog_provider_count, 1);
    assert_eq!(snapshot.summary.no_curated_path_count, 1);
    assert!(snapshot
        .computed
        .element_class_ids
        .contains(&"wall_assembly".to_string()));
    assert!(snapshot.no_curated_paths.iter().any(|gap| {
        gap.element_class == "wall_assembly"
            && gap.suggested_next_tool == "request_corpus_expansion"
    }));
    assert!(snapshot
        .guidance_overrides
        .iter()
        .all(|fact| fact.classification == "guidance_override"));
    assert!(!snapshot
        .must_read_guidance_card_ids
        .contains(&"dkg.visual_morphology".to_string()));
    assert!(!snapshot
        .must_read_guidance_card_ids
        .contains(&"dkg.building_skeleton".to_string()));
    assert!(snapshot
        .must_read_guidance_card_ids
        .contains(&"dkg.authoring_run_contract".to_string()));
    assert!(snapshot
        .must_read_guidance_card_ids
        .contains(&"dkg.trajectory_eval".to_string()));
    assert!(snapshot.estimated_json_bytes <= snapshot.size_budget_bytes);
}

#[cfg(feature = "model-api")]
#[test]
fn capability_snapshot_enforces_byte_budget_as_registries_grow() {
    use crate::capability_registry::{ElementClassDescriptor, ElementClassId};
    use crate::plugins::authoring_guidance::{
        AuthoringGuidance, ComponentStructurePolicy, GuidanceReference,
    };
    use crate::plugins::refinement::SemanticRole;

    const CLASSES: usize = 64;
    let mut world = World::new();
    let mut registry = CapabilityRegistry::default();
    for index in 0..CLASSES {
        registry.register_element_class(ElementClassDescriptor {
            id: ElementClassId(format!(
                "unresolved_architectural_system_{index}_with_a_descriptive_registry_identifier"
            )),
            label: format!("Unresolved system {index}"),
            description: "test".into(),
            semantic_roles: vec![SemanticRole("system".into())],
            class_min_obligations: Default::default(),
            class_min_promotion_critical_paths: Default::default(),
            parameter_schema: json!({}),
        });
    }
    world.insert_resource(registry);
    // Registered capability cards are must-read and grow the snapshot.
    let mut cards = crate::plugins::authoring_guidance::GuidanceCardRegistry::default();
    for index in 0..11 {
        cards.insert(crate::plugins::authoring_guidance::GuidanceCardInfo {
            id: format!("card_{index}_{}", "descriptive_target_".repeat(14)),
            ..Default::default()
        });
    }
    world.insert_resource(cards);
    world.insert_resource(AuthoringGuidance {
        guidance_id: "test.large-guidance-registry".into(),
        version: 1,
        prompt_text: "Use curated paths.".into(),
        component_structure: ComponentStructurePolicy::default(),
        references: (0..11)
            .map(|index| GuidanceReference {
                kind: "mcp_tool".into(),
                target: format!("tool_{index}_{}", "descriptive_target_".repeat(14)),
                note: None,
            })
            .collect(),
        guidance_chapters: Vec::new(),
    });

    let snapshot = handle_get_capability_snapshot(&world, false);
    // The authoritative total survives; only trailing summaries are trimmed.
    assert_eq!(snapshot.summary.no_curated_path_count, CLASSES);
    assert!(snapshot.no_curated_paths.len() < CLASSES);
    assert!(snapshot.estimated_json_bytes <= snapshot.size_budget_bytes);
    assert_eq!(
        serde_json::to_vec(&snapshot)
            .expect("snapshot serializes")
            .len(),
        snapshot.estimated_json_bytes
    );
    // Trimming never leaves a gap list without its shared route, and never
    // leaves a route behind with nothing to route.
    assert!(!snapshot.no_curated_paths.is_empty());
    assert!(snapshot.curated_gap_route.is_some());
    let empty = handle_get_capability_snapshot(&World::new(), false);
    assert!(empty.no_curated_paths.is_empty());
    assert!(empty.curated_gap_route.is_none());
}

/// An executable public parametric type is a genuine geometry-producing path,
/// so the session snapshot must not contradict `discover_curated_paths` by
/// advertising a CorpusGap for the same class. Public derivation-only and
/// private evaluator types do not close that gap.
#[cfg(feature = "model-api")]
#[test]
fn capability_snapshot_counts_only_geometry_emitting_public_parametrics_as_curated_paths() {
    use crate::capability_registry::{ElementClassDescriptor, ElementClassId};
    use crate::plugins::refinement::SemanticRole;
    use crate::relational::{
        component::ComponentParams,
        registry::{ParametricRegistry, ParametricRepresentation, ParametricTypeDef},
        transform::TransformBindings,
    };

    let element_class = |id: &str, label: &str| ElementClassDescriptor {
        id: ElementClassId(id.into()),
        label: label.into(),
        description: "test".into(),
        semantic_roles: vec![SemanticRole("system".into())],
        class_min_obligations: Default::default(),
        class_min_promotion_critical_paths: Default::default(),
        parameter_schema: json!({}),
    };
    let parametric =
        |id: &str, label: &str, public: bool, representation: Option<ParametricRepresentation>| {
            ParametricTypeDef {
                id: id.into(),
                label: label.into(),
                params: ComponentParams::default(),
                driver_units: Default::default(),
                defaults: Default::default(),
                derivations: Default::default(),
                transform: TransformBindings::default(),
                public,
                representation,
            }
        };

    let mut registry = CapabilityRegistry::default();
    registry.register_element_class(element_class("rainwater_system", "Rainwater System"));
    registry.register_element_class(element_class("roof_system", "Roof System"));
    registry.register_element_class(element_class("wall_assembly", "Wall Assembly"));

    let mut parametrics = ParametricRegistry::default();
    parametrics.register(parametric(
        "architecture.rainwater.system.half_round",
        "Half-Round Rainwater System",
        true,
        Some(ParametricRepresentation { members: vec![] }),
    ));
    parametrics.register(parametric(
        "architecture.roof.system.derivation_only",
        "Roof System Derivation Only",
        true,
        None,
    ));
    parametrics.register(parametric(
        "architecture.wall.assembly.private",
        "Private Wall Assembly Evaluator",
        false,
        Some(ParametricRepresentation { members: vec![] }),
    ));

    let mut world = World::new();
    world.insert_resource(registry);
    world.insert_resource(parametrics);

    let snapshot = handle_get_capability_snapshot(&world, false);
    assert_eq!(snapshot.summary.no_curated_path_count, 2);
    assert!(!snapshot
        .no_curated_paths
        .iter()
        .any(|gap| gap.element_class == "rainwater_system"));
    assert!(snapshot
        .no_curated_paths
        .iter()
        .any(|gap| gap.element_class == "roof_system"));
    assert!(snapshot
        .no_curated_paths
        .iter()
        .any(|gap| gap.element_class == "wall_assembly"));
}

/// Session-contract gate: every `must_read_guidance_card_id` the snapshot
/// advertises must resolve through `get_guidance_card`. Regression guard for the
/// case where dynamic authoring-guidance / reference ids (e.g.
/// `mcp_tool:select_recipe`) were advertised but unregistered.
#[cfg(feature = "model-api")]
#[test]
fn capability_snapshot_must_read_card_ids_all_resolve() {
    use crate::plugins::authoring_guidance::{
        AuthoringGuidance, ComponentStructurePolicy, GuidanceReference,
    };

    let mut world = World::new();
    world.insert_resource(CapabilityRegistry::default());
    world.insert_resource(AuthoringGuidance {
        guidance_id: "test.guidance".into(),
        version: 3,
        prompt_text: "Probe curated paths before authoring.".into(),
        component_structure: ComponentStructurePolicy::default(),
        references: vec![
            GuidanceReference {
                kind: "mcp_tool".into(),
                target: "select_recipe".into(),
                note: Some("Probe recipes before hand-rolling geometry.".into()),
            },
            GuidanceReference {
                kind: "mcp_tool".into(),
                target: "request_corpus_expansion".into(),
                note: None,
            },
        ],
        guidance_chapters: Vec::new(),
    });

    let snapshot = handle_get_capability_snapshot(&world, false);

    // Reference cards only point back at the canonical guidance, which the
    // bootstrap already requires; they are on-demand, not read obligations,
    // but must still resolve when an agent follows one.
    for reference in [
        "mcp_tool:select_recipe",
        "mcp_tool:request_corpus_expansion",
    ] {
        assert!(
            !snapshot
                .must_read_guidance_card_ids
                .iter()
                .any(|id| id == reference),
            "{reference} must not be a must-read obligation"
        );
        assert!(handle_get_guidance_card(&world, reference.into()).is_ok());
    }
    assert!(!snapshot.must_read_guidance_card_ids.is_empty());

    // The core contract: every advertised id resolves through get_guidance_card.
    for id in &snapshot.must_read_guidance_card_ids {
        let card = handle_get_guidance_card(&world, id.clone());
        assert!(
            card.is_ok(),
            "must_read_guidance_card_id '{id}' did not resolve through get_guidance_card: {:?}",
            card.err()
        );
        assert_eq!(&card.unwrap().id, id);
    }
}

/// A corpus passage that flags itself proactive (in its data) must be surfaced
/// as an up-front must-read guidance card by the capability snapshot, and that
/// card must resolve through `get_guidance_card`. This is the data-driven
/// "skill" hook: an agent reads the generative knowledge before authoring
/// instead of only discovering it reactively via a validator backlink. Core
/// stays domain-neutral — it never inspects which passage this is.
#[cfg(feature = "model-api")]
#[test]
fn proactive_passage_surfaces_as_must_read_skill_card() {
    use crate::capability_registry::PassageRef;
    use crate::plugins::corpus_gap::{CorpusPassageRegistry, ProactivePassageGuidance};
    use crate::plugins::knowledge_persistence::{build_provenance_for_passage, PersistedPassage};

    let prov = |passage_ref: &str, jurisdiction: Option<&str>| {
        build_provenance_for_passage(&PersistedPassage {
            meta: None,
            passage_ref: passage_ref.into(),
            text: String::new(),
            citation: "test".into(),
            source_url: None,
            jurisdiction: jurisdiction.map(str::to_string),
            classification: None,
            license: Some("cc0".into()),
            source_version: None,
            proactive_guidance: None,
        })
    };

    let mut world = World::new();
    world.insert_resource(CapabilityRegistry::default());

    let mut passages = CorpusPassageRegistry::default();
    // A plain passage (no proactive flag) must NOT be promoted.
    passages.register(
        PassageRef("REACTIVE_ONLY_PASSAGE".into()),
        "Some reactively-discoverable detail.",
        prov("REACTIVE_ONLY_PASSAGE", None),
    );
    // A proactive passage MUST be promoted to a must-read card.
    passages.register_with_guidance(
        PassageRef("SKILL_SUBSTRATE_CHAIN".into()),
        "Full generative substrate-chain text lives here.",
        prov("SKILL_SUBSTRATE_CHAIN", None),
        Some(ProactivePassageGuidance {
            title: "Read first: build top-down along the substrate chain".into(),
            summary: "Frame establishes pitch; covering is derived from the frame face.".into(),
            task_tags: vec!["authoring".into(), "substrate".into()],
            priority: 1,
        }),
    );
    // A jurisdiction-scoped proactive passage is still directly retrievable,
    // but the global snapshot must not push it before a task/request region is
    // known.
    passages.register_with_guidance(
        PassageRef("SE_REGION_SPECIFIC_DETAIL".into()),
        "Swedish jurisdiction-specific construction detail.",
        prov("SE_REGION_SPECIFIC_DETAIL", Some("SE")),
        Some(ProactivePassageGuidance {
            title: "Swedish region-specific detail".into(),
            summary: "Use only when the request context selects SE.".into(),
            task_tags: vec!["authoring".into(), "region".into()],
            priority: 0,
        }),
    );
    world.insert_resource(passages);

    let snapshot = handle_get_capability_snapshot(&world, false);

    assert!(
        snapshot
            .must_read_guidance_card_ids
            .iter()
            .any(|id| id == "passage:SKILL_SUBSTRATE_CHAIN"),
        "proactive passage should be advertised as a must-read card, got {:?}",
        snapshot.must_read_guidance_card_ids
    );
    assert!(
        !snapshot
            .must_read_guidance_card_ids
            .iter()
            .any(|id| id == "passage:REACTIVE_ONLY_PASSAGE"),
        "a passage without the proactive flag must NOT be advertised as must-read"
    );
    assert!(
        !snapshot
            .must_read_guidance_card_ids
            .iter()
            .any(|id| id == "passage:SE_REGION_SPECIFIC_DETAIL"),
        "a region-scoped passage must not be advertised by the global snapshot"
    );

    // Every advertised card — including the new skill card — must resolve.
    for id in &snapshot.must_read_guidance_card_ids {
        let card = handle_get_guidance_card(&world, id.clone());
        assert!(
            card.is_ok(),
            "must_read_guidance_card_id '{id}' did not resolve: {:?}",
            card.err()
        );
    }

    // The resolved skill card carries the decisive summary and points the agent
    // at lookup_source_passage for the full text.
    let card = handle_get_guidance_card(&world, "passage:SKILL_SUBSTRATE_CHAIN".into())
        .expect("skill card resolves");
    assert!(card.summary.contains("derived from the frame face"));
    assert!(card
        .referenced_tool_ids
        .iter()
        .any(|t| t == "lookup_source_passage"));
    let region_card = handle_get_guidance_card(&world, "passage:SE_REGION_SPECIFIC_DETAIL".into())
        .expect("region-scoped card remains directly retrievable");
    assert!(region_card.summary.contains("SE"));
}

#[test]
fn internal_void_proxies_are_hidden_from_user_model_listing_and_summary() {
    use crate::plugins::modeling::void_declaration::OpeningContext;

    let mut world = World::new();
    let mut registry = CapabilityRegistry::default();
    registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
    world.insert_resource(registry);

    world.spawn((
        ElementId(1),
        BoxPrimitive {
            centre: Vec3::new(0.0, 1.5, 0.0),
            half_extents: Vec3::new(3.0, 1.5, 0.15),
        },
        ShapeRotation::default(),
    ));
    world.spawn((
        ElementId(2),
        BoxPrimitive {
            centre: Vec3::new(0.0, 1.2, 0.0),
            half_extents: Vec3::new(0.6, 0.8, 0.15),
        },
        ShapeRotation::default(),
        OpeningContext {
            host: ElementId(1),
            filling: Some(ElementId(3)),
        },
    ));

    let entities = list_entities(&world);
    assert_eq!(entities.len(), 1);
    assert_eq!(entities[0].element_id, 1);

    let summary = model_summary(&world);
    assert_eq!(summary.entity_counts.get("box"), Some(&1));
}

#[test]
fn get_entity_snapshot_returns_serialized_snapshot() {
    let mut world = World::new();
    let mut registry = CapabilityRegistry::default();
    registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
    registry.register_factory(PrimitiveFactory::<PlanePrimitive>::new());
    registry.register_factory(PolylineFactory);
    world.insert_resource(registry);

    world.spawn((
        ElementId(7),
        PlanePrimitive {
            corner_a: Vec2::new(-1.0, -2.0),
            corner_b: Vec2::new(3.0, 2.0),
            elevation: 0.4,
        },
        ShapeRotation(Quat::from_rotation_y(0.2)),
    ));

    let snapshot =
        get_entity_snapshot(&world, ElementId(7)).expect("plane snapshot should be present");

    // PrimitiveSnapshot::to_json() serialises the primitive itself.
    let expected = serde_json::to_value(&PlanePrimitive {
        corner_a: Vec2::new(-1.0, -2.0),
        corner_b: Vec2::new(3.0, 2.0),
        elevation: 0.4,
    })
    .unwrap();

    assert_eq!(snapshot, expected);
    assert!(get_entity_snapshot(&world, ElementId(999)).is_none());
}

#[test]
fn get_entity_details_returns_normalized_property_list() {
    let mut world = World::new();
    let mut registry = CapabilityRegistry::default();
    registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
    world.insert_resource(registry);

    world.spawn((
        ElementId(3),
        BoxPrimitive {
            centre: Vec3::new(1.0, 2.0, 3.0),
            half_extents: Vec3::new(4.0, 5.0, 6.0),
        },
        ShapeRotation::default(),
    ));

    let details = get_entity_details(&world, ElementId(3)).expect("box details should be present");

    assert_eq!(details.entity_type, "box");
    assert_eq!(
        details
            .geometry_semantics
            .as_ref()
            .map(|semantics| &semantics.role),
        Some(&crate::plugins::modeling::semantics::GeometryRole::SolidRoot)
    );
    assert_eq!(
        details
            .geometry_semantics
            .as_ref()
            .and_then(|semantics| semantics
                .evaluated_body
                .as_ref()
                .and_then(|body| body.volume)),
        Some(960.0)
    );
    assert_eq!(details.properties.len(), 3);
    assert_eq!(details.properties[0].name, "center");
    assert_eq!(details.properties[0].kind, "vec3");
    assert_eq!(details.properties[0].value, json!([1.0, 2.0, 3.0]));
    assert!(details.properties[0].editable);
    assert_eq!(details.properties[1].name, "half_extents");
    assert_eq!(details.properties[2].name, "material");
    assert_eq!(details.properties[2].kind, "text");
}

#[test]
fn get_entities_details_returns_bulk_details_and_missing_ids() {
    let mut world = World::new();
    let mut registry = CapabilityRegistry::default();
    registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
    world.insert_resource(registry);

    for (id, x) in [(3, 1.0), (4, 2.0)] {
        world.spawn((
            ElementId(id),
            BoxPrimitive {
                centre: Vec3::new(x, 2.0, 3.0),
                half_extents: Vec3::new(0.5, 0.5, 0.5),
            },
            ShapeRotation::default(),
        ));
    }

    let response = get_entities_details(&world, vec![4, 999, 3]);

    let returned_ids: Vec<u64> = response
        .details
        .iter()
        .map(|details| details.element_id)
        .collect();
    assert_eq!(returned_ids, vec![4, 3]);
    assert_eq!(response.missing, vec![999]);
}

#[cfg(feature = "model-api")]
fn init_model_api_test_world() -> World {
    let mut world = World::new();
    let mut policies = crate::plugins::refinement::SettingOutPolicies::default();
    policies.register(crate::plugins::refinement::SettingOutPolicy {
        element_class: "wall_assembly".into(),
        thickness_aliases: vec!["wall_thickness_mm".into(), "wall/thickness_mm".into()],
        layer_aliases: vec!["wall_layers".into()],
        system_aliases: vec![
            "construction_system".into(),
            "construction_system_id".into(),
            "top_level_construction_system".into(),
            "wall_system".into(),
            "structural_system".into(),
        ],
    });
    world.insert_resource(policies);
    world.insert_resource(Messages::<CreateBoxCommand>::default());
    world.insert_resource(Messages::<CreateCylinderCommand>::default());
    world.insert_resource(Messages::<CreateSphereCommand>::default());
    world.insert_resource(Messages::<CreatePlaneCommand>::default());
    world.insert_resource(Messages::<CreatePolylineCommand>::default());
    world.insert_resource(Messages::<CreateTriangleMeshCommand>::default());
    world.insert_resource(Messages::<CreateEntityCommand>::default());
    world.insert_resource(Messages::<DeleteEntitiesCommand>::default());
    world.insert_resource(Messages::<ResolvedDeleteEntitiesCommand>::default());
    world.insert_resource(Messages::<ApplyEntityChangesCommand>::default());
    world.insert_resource(Messages::<BeginCommandGroup>::default());
    world.insert_resource(Messages::<EndCommandGroup>::default());
    world.insert_resource(PendingCommandQueue::default());
    world.insert_resource(History::default());
    world.init_resource::<crate::plugins::authored_edit_plan::AuthoredEditPlanRegistry>();
    world.init_resource::<crate::plugins::authored_edit_plan::requests::EditRequestRegistry>();
    world.insert_resource(crate::plugins::refinement::RefinementGoalRegistry::default());
    world.insert_resource(TextureRegistry::default());
    world.insert_resource(MaterialRegistry::default());
    world.insert_resource(ElementIdAllocator::default());
    world.insert_resource(DocumentState::default());
    world.insert_resource(OpaquePersistedEntities::default());
    world.insert_resource(DimensionLineVisibility::default());
    world.insert_resource(GuideLineVisibility::default());
    world.insert_resource(PropertyEditState::default());
    world.insert_resource(TransformState::default());
    world.insert_resource(NextState::<ActiveTool>::default());
    world.insert_resource(crate::plugins::storage::Storage(Box::new(
        crate::plugins::storage::LocalFileBackend,
    )));
    let mut import_registry = ImportRegistry::default();
    import_registry.register_importer(ObjImporter);
    world.insert_resource(import_registry);
    world.insert_resource(DocumentProperties::default());
    world.insert_resource(crate::plugins::named_views::NamedViewRegistry::default());
    let mut toolbar_registry = ToolbarRegistry::default();
    toolbar_registry.register(ToolbarDescriptor {
        id: "core".to_string(),
        label: "Core".to_string(),
        default_dock: ToolbarDock::Top,
        default_visible: true,
        sections: vec![ToolbarSection {
            label: "Select".to_string(),
            command_ids: vec!["core.select_tool".to_string()],
        }],
    });
    toolbar_registry.register(ToolbarDescriptor {
        id: "modeling".to_string(),
        label: "Modeling".to_string(),
        default_dock: ToolbarDock::Left,
        default_visible: true,
        sections: vec![ToolbarSection {
            label: "Primitives".to_string(),
            command_ids: vec!["modeling.place_box".to_string()],
        }],
    });
    world.insert_resource(toolbar_registry);
    let mut toolbar_layout_state = ToolbarLayoutState::default();
    toolbar_layout_state.entries.insert(
        "core".to_string(),
        ToolbarLayoutEntry {
            dock: ToolbarDock::Top,
            row: 0,
            order: 0,
            visible: true,
        },
    );
    toolbar_layout_state.entries.insert(
        "modeling".to_string(),
        ToolbarLayoutEntry {
            dock: ToolbarDock::Left,
            row: 0,
            order: 0,
            visible: true,
        },
    );
    world.insert_resource(toolbar_layout_state);
    let mut registry = CapabilityRegistry::default();
    registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
    registry.register_factory(PrimitiveFactory::<CylinderPrimitive>::new());
    registry.register_factory(PrimitiveFactory::<SpherePrimitive>::new());
    registry.register_factory(PrimitiveFactory::<PlanePrimitive>::new());
    registry.register_factory(PolylineFactory);
    registry.register_factory(TriangleMeshFactory);
    registry.register_factory(FilletFactory);
    registry.register_factory(ChamferFactory);
    registry.register_factory(GuideLineFactory);
    registry.register_factory(DimensionLineFactory);
    registry.register_factory(crate::plugins::lighting::SceneLightFactory);
    registry.register_factory(crate::plugins::modeling::occurrence::OccurrenceFactory);
    registry.register_factory(crate::plugins::modeling::level_datum::LevelDatumFactory);
    registry.register_factory(crate::plugins::modeling::level_datum::LevelMembershipFactory);
    world.insert_resource(registry);
    world.replace_definitions(crate::plugins::modeling::definition::DefinitionSnapshot::default());
    world.insert_resource(
        crate::plugins::modeling::definition::DefinitionLibraryRegistry::default(),
    );
    world.insert_resource(crate::plugins::definition_authoring::DefinitionDraftRegistry::default());
    world.insert_resource(crate::plugins::modeling::occurrence::ChangedDefinitions::default());
    world.insert_resource(crate::plugins::camera::CameraControlsState::default());
    world.insert_resource(RenderSettings::default());
    world.insert_resource(SceneLightingSettings::default());
    world.insert_resource(crate::plugins::drawing_export::ViewportExportState::default());
    world.insert_resource(Assets::<Mesh>::default());
    world.insert_resource(crate::plugins::layers::LayerRegistry::default());
    world.insert_resource(crate::plugins::materials::MaterialRegistry::default());
    world.spawn((
        Camera::default(),
        OrbitCamera::default(),
        Transform::default(),
        GlobalTransform::default(),
        Projection::Perspective(PerspectiveProjection::default()),
    ));
    world
}

#[cfg(feature = "model-api")]
fn test_wall_setting_out_contract() -> crate::plugins::refinement::SettingOutContract {
    use crate::plugins::refinement::{
        SettingOutContract, SettingOutDatum, SettingOutLockedDimension, SettingOutSource,
    };
    SettingOutContract {
        revision: 1,
        datum: SettingOutDatum::Centreline,
        locked_dimensions: [SettingOutLockedDimension::Grid].into_iter().collect(),
        reserved_negative_offset_mm: 150.0,
        reserved_positive_offset_mm: 150.0,
        source: SettingOutSource::User,
        confidence: 1.0,
        tolerance_mm: 1.0,
        source_ref: None,
    }
}

#[cfg(feature = "model-api")]
#[test]
fn create_box_semantic_annotation_is_inspectable_and_survives_transform() {
    use crate::capability_registry::{ElementClassDescriptor, ElementClassId};
    use crate::plugins::refinement::{SemanticRole, SemanticSourceRef, UnresolvedDecisionRecord};

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_element_class(ElementClassDescriptor {
            id: ElementClassId("conceptual_building_block".to_string()),
            label: "Conceptual Building Block".to_string(),
            description: "Test conceptual massing class".to_string(),
            semantic_roles: vec![SemanticRole("conceptual_massing".to_string())],
            class_min_obligations: std::collections::HashMap::new(),
            class_min_promotion_critical_paths: std::collections::HashMap::new(),
            parameter_schema: json!({"type": "object"}),
        });

    let element_id = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 1.5, 0.0]),
            half_extents: None,
            size: Some([8.0, 3.0, 10.0]),
            rotation: None,
            semantic: Some(SemanticEntityAnnotationRequest {
                element_class: Some("conceptual_building_block".to_string()),
                refinement_state: None,
                parameters: json!({
                    "label": "Main villa",
                    "height_mm": 3000,
                    "footprint_polygon_xz": [[-4, -5], [4, -5], [4, 5], [-4, 5]]
                }),
                unresolved_decisions: vec![UnresolvedDecisionRecord {
                    id: "orientation".to_string(),
                    question: "Which way should the main glazing face?".to_string(),
                    reason: "No site view or sun-path input has been provided.".to_string(),
                    grounding: "unresolved(CorpusGap)".to_string(),
                }],
                source_refs: vec![SemanticSourceRef {
                    reference: "user-prompt".to_string(),
                    claim: "Primary villa massing requested by the user.".to_string(),
                    grounding: "user-specified".to_string(),
                }],
                rationale: Some("Initial co-creative conceptual massing block".to_string()),
            }),
        },
    )
    .expect("semantic conceptual block should be creatable");

    let original = get_entity_snapshot(&world, ElementId(element_id)).unwrap();
    world.resource_mut::<PendingCommandQueue>().queue_undo();
    flush_model_api_write_pipeline(&mut world);
    assert!(get_entity_snapshot(&world, ElementId(element_id)).is_none());
    world.resource_mut::<PendingCommandQueue>().queue_redo();
    flush_model_api_write_pipeline(&mut world);
    assert_eq!(
        get_entity_snapshot(&world, ElementId(element_id)).unwrap(),
        original,
        "creation redo must restore semantic authorities with geometry"
    );
    handle_delete_entities(&mut world, vec![element_id]).unwrap();
    world.resource_mut::<PendingCommandQueue>().queue_undo();
    flush_model_api_write_pipeline(&mut world);
    assert_eq!(
        get_entity_snapshot(&world, ElementId(element_id)).unwrap(),
        original,
        "deletion undo must restore semantic authorities with geometry"
    );
    let factory = world
        .resource::<CapabilityRegistry>()
        .factory_for("box")
        .unwrap();
    let entity =
        crate::plugins::commands::find_entity_by_element_id(&mut world, ElementId(element_id))
            .unwrap();
    let captured = world
        .resource::<CapabilityRegistry>()
        .capture_snapshot(&world.entity(entity), &world)
        .unwrap();
    let restored = factory
        .from_persisted_json(&captured.to_persisted_json())
        .unwrap();
    assert_eq!(
        restored, captured,
        "persisted envelope must preserve semantic authorities"
    );

    let details = get_entity_details(&world, ElementId(element_id))
        .expect("created conceptual block should be inspectable");
    let semantic = details
        .semantic
        .expect("semantic details should be exposed");
    assert_eq!(
        semantic.element_class.as_deref(),
        Some("conceptual_building_block")
    );
    assert_eq!(semantic.refinement_state.as_deref(), Some("Conceptual"));
    assert_eq!(semantic.semantic_roles, vec!["conceptual_massing"]);
    assert_eq!(semantic.parameters["label"], json!("Main villa"));
    assert_eq!(semantic.unresolved_decisions.len(), 1);
    assert_eq!(
        semantic.unresolved_decisions[0].grounding,
        "unresolved(CorpusGap)"
    );

    handle_transform(
        &mut world,
        TransformToolRequest {
            element_ids: vec![element_id],
            operation: "move".to_string(),
            axis: None,
            value: json!([12.0, 0.0, 0.0]),
            pivot: None,
        },
    )
    .expect("conceptual block should use the existing transform path");

    let moved = get_entity_details(&world, ElementId(element_id))
        .expect("moved conceptual block should remain inspectable");
    assert_eq!(moved.snapshot["centre"], json!([12.0, 1.5, 0.0]));
    assert_eq!(
        moved
            .semantic
            .as_ref()
            .and_then(|semantic| semantic.element_class.as_deref()),
        Some("conceptual_building_block")
    );
}

#[cfg(feature = "model-api")]
#[test]
fn direct_model_api_primitives_are_hidden_commands_with_command_result() {
    let mut app = App::new();
    register_model_api_primitive_commands(&mut app);
    let command_registry = app
        .world_mut()
        .remove_resource::<CommandRegistry>()
        .expect("primitive command registration should initialize registry");

    let mut world = init_model_api_test_world();
    world.insert_resource(command_registry);

    let descriptor = world
        .resource::<CommandRegistry>()
        .get(CMD_MODEL_API_CREATE_BOX)
        .expect("direct create_box command should be registered");
    assert!(!descriptor.show_in_menu);
    assert!(descriptor.default_shortcut.is_none());

    let command_result = execute_command(
        &mut world,
        CMD_MODEL_API_CREATE_BOX,
        &json!({
            "center": [4.0, 5.0, 6.0],
            "size": [2.0, 2.0, 2.0]
        }),
    )
    .expect("hidden command should execute the same direct primitive");
    assert_eq!(command_result.created.len(), 1);
    let command_element_id = command_result.created[0];
    assert_eq!(
        command_result
            .output
            .as_ref()
            .and_then(|output| output.get("element_id"))
            .and_then(Value::as_u64),
        Some(command_element_id)
    );
    let details = get_entity_details(&world, ElementId(command_element_id))
        .expect("created box details should exist");
    assert_eq!(details.entity_type, "box");
}

#[cfg(feature = "model-api")]
#[test]
fn guide_line_create_round_trip_through_model_api() {
    let mut world = init_model_api_test_world();

    let element_id = handle_create_entity(
        &mut world,
        json!({
            "type": "guide_line",
            "anchor": [2.0, 0.0, 3.0],
            "direction": [0.0, 0.0, 5.0],
            "finite_length": 4.0,
            "label": "Survey axis"
        }),
    )
    .expect("guide line should be created");

    let snapshot = get_entity_snapshot(&world, ElementId(element_id))
        .expect("guide line snapshot should exist");
    assert_eq!(snapshot["anchor"], json!([2.0, 0.0, 3.0]));
    assert_eq!(snapshot["finite_length"], json!(4.0));
    assert_eq!(snapshot["label"], json!("Survey axis"));

    let details =
        get_entity_details(&world, ElementId(element_id)).expect("guide line details should exist");
    assert_eq!(details.entity_type, "guide_line");
    assert!(details
        .properties
        .iter()
        .any(|property| property.name == "direction"));

    let entities = list_entities(&world);
    assert!(entities
        .iter()
        .any(|entry| entry.element_id == element_id && entry.entity_type == "guide_line"));
}

#[cfg(feature = "model-api")]
#[test]
fn guide_line_request_json_supports_angle_contract() {
    let request = PlaceGuideLineRequest {
        anchor: [1.0, 1.0, 1.0],
        direction: None,
        through: None,
        reference_direction: Some([1.0, 0.0, 0.0]),
        angle_degrees: Some(45.0),
        plane_normal: Some([0.0, 1.0, 0.0]),
        finite_length: Some(2.5),
        visible: Some(true),
        label: Some("Top Face 45".to_string()),
    };

    let json = create_guide_line_request_json(&request);
    assert_eq!(json["anchor"], json!([1.0, 1.0, 1.0]));
    assert_eq!(json["reference_direction"], json!([1.0, 0.0, 0.0]));
    assert_eq!(json["angle_degrees"], json!(45.0));
    assert_eq!(json["plane_normal"], json!([0.0, 1.0, 0.0]));
    assert_eq!(json["finite_length"], json!(2.5));
    assert!(json.get("direction").is_none());
    assert!(json.get("through").is_none());
}

/// Regression (zuukqmpv run 1): `frame_entities` on a Draft fitted only its 3D
/// members and ignored the 2D annotations drawn in it.
#[cfg(feature = "model-api")]
#[test]
fn frame_entities_on_a_draft_fits_its_annotations_as_well_as_its_model_members() {
    use crate::plugins::drafting::{DraftFactory, DraftNode};

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_factory(DraftFactory);
    let box_id = handle_create_entity(
        &mut world,
        json!({"type": "box", "centre": [-10.0, 1.0, 0.0], "half_extents": [1.0, 1.0, 1.0]}),
    )
    .expect("box");
    let dimension_id = handle_create_entity(
        &mut world,
        json!({
            "type": "dimension_line",
            "start": [30.0, 0.0, 0.0],
            "end": [34.0, 0.0, 0.0],
        }),
    )
    .expect("dimension");
    let mut draft = DraftNode::new("Mixed");
    draft.members = vec![ElementId(box_id), ElementId(dimension_id)];
    draft
        .normalize_and_validate()
        .expect("draft should be valid");
    world.spawn((ElementId(900), draft));

    let framed = handle_frame_entities(&mut world, &[900]).expect("frame the draft");
    assert!(
        framed.min[0] <= -11.0 + 1e-3,
        "model member fitted: {framed:?}"
    );
    assert!(
        framed.max[0] >= 34.0 - 1e-3,
        "2D annotation fitted: {framed:?}"
    );
}

#[cfg(feature = "model-api")]
#[test]
fn dimension_line_create_round_trip_through_model_api() {
    let mut world = init_model_api_test_world();

    let element_id = handle_create_entity(
        &mut world,
        json!({
            "type": "dimension_line",
            "start": [0.0, 0.0, 0.0],
            "end": [2.0, 0.0, 0.0],
            "extension": 0.3,
            "label": "Width",
            "display_unit": "cm",
            "precision": 1
        }),
    )
    .expect("dimension line should be created");

    let snapshot = get_entity_snapshot(&world, ElementId(element_id))
        .expect("dimension line snapshot should exist");
    assert_eq!(snapshot["start"], json!([0.0, 0.0, 0.0]));
    assert_eq!(snapshot["end"], json!([2.0, 0.0, 0.0]));
    let line_point = snapshot["line_point"]
        .as_array()
        .expect("line_point should serialize as an array");
    assert_eq!(line_point.len(), 3);
    // Per the "project true 3D dim geometry" fix, the offset for a
    // horizontal dimension on the world XY plane goes along +Z.
    assert!((line_point[0].as_f64().expect("x should be numeric") - 1.0).abs() < 1e-5);
    assert!(line_point[1].as_f64().expect("y should be numeric").abs() < 1e-5);
    assert!((line_point[2].as_f64().expect("z should be numeric") - 0.36).abs() < 1e-5);
    let offset = snapshot["offset"]
        .as_f64()
        .expect("offset should serialize as numeric");
    assert!((offset - 0.36).abs() < 1e-5);
    let extension = snapshot["extension"]
        .as_f64()
        .expect("extension should be numeric");
    assert!((extension - 0.3).abs() < 1e-5);
    assert_eq!(snapshot["label"], json!("Width"));
    assert_eq!(snapshot["display_unit"], json!("cm"));
    assert_eq!(snapshot["precision"], json!(1));
    assert_eq!(snapshot["length"], json!(2.0));

    let details = get_entity_details(&world, ElementId(element_id))
        .expect("dimension line details should exist");
    assert_eq!(details.entity_type, "dimension_line");
    assert!(details
        .properties
        .iter()
        .any(|property| property.name == "extension"));
    assert!(details
        .properties
        .iter()
        .any(|property| property.name == "length"));

    let entities = list_entities(&world);
    assert!(entities
        .iter()
        .any(|entry| { entry.element_id == element_id && entry.entity_type == "dimension_line" }));
}

#[cfg(feature = "model-api")]
#[test]
fn agent_workflow_create_box_dimension_camera_and_screenshot_is_supported() {
    let mut world = init_model_api_test_world();

    let box_id = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 1.0, 0.0]),
            half_extents: None,
            size: Some([4.0, 2.0, 1.0]),
            rotation: None,
            semantic: None,
        },
    )
    .expect("create_box should create a primitive");

    let box_snapshot =
        get_entity_snapshot(&world, ElementId(box_id)).expect("box snapshot should exist");
    assert_eq!(box_snapshot["centre"], json!([0.0, 1.0, 0.0]));
    assert_eq!(box_snapshot["half_extents"], json!([2.0, 1.0, 0.5]));

    let dimension_id = handle_place_dimension_between_handles(
        &mut world,
        PlaceDimensionBetweenHandlesRequest {
            start_element_id: box_id,
            start_handle_id: "corner_0".to_string(),
            end_element_id: box_id,
            end_handle_id: "corner_3".to_string(),
            line_point: None,
            offset: Some(0.5),
            extension: Some(0.25),
            visible: Some(true),
            label: Some("Width".to_string()),
            display_unit: Some("mm".to_string()),
            precision: Some(0),
        },
    )
    .expect("handle-based dimension should be created");

    let dimension_snapshot = get_entity_snapshot(&world, ElementId(dimension_id))
        .expect("dimension snapshot should exist");
    assert_eq!(dimension_snapshot["start"], json!([-2.0, 0.0, -0.5]));
    assert_eq!(dimension_snapshot["end"], json!([2.0, 0.0, -0.5]));
    assert_eq!(dimension_snapshot["label"], json!("Width"));

    let camera = handle_set_camera(
        &mut world,
        CameraParams {
            focus: Some([0.0, 1.0, 0.0]),
            radius: Some(8.0),
            orthographic_scale: Some(3.0),
            yaw: Some(0.75),
            pitch: Some(-0.4),
            projection: Some("orthographic".to_string()),
            focal_length_mm: Some(35.0),
        },
    )
    .expect("set_camera should update the live orbit camera");
    assert_eq!(camera.focus, [0.0, 1.0, 0.0]);
    assert_eq!(camera.projection, "orthographic");
    assert_eq!(camera.orthographic_scale, 3.0);
    let controls = world.resource::<crate::plugins::camera::CameraControlsState>();
    assert_eq!(controls.projection_mode, CameraProjectionMode::Isometric);
    assert_eq!(controls.focal_length_mm, 35.0);
    assert!(controls.pending_view_preset.is_none());
    assert!(camera.view_position.is_some());
    assert!(camera.view_forward.is_some());
    assert!(camera.view_up.is_some());
    assert!(camera.view_right.is_some());

    let camera_snapshot = handle_get_camera(&world);
    assert_eq!(camera_snapshot.yaw, 0.75);
    assert_eq!(camera_snapshot.pitch, -0.4);
    assert_eq!(camera_snapshot.view_position, camera.view_position);
    assert_eq!(camera_snapshot.view_forward, camera.view_forward);

    let screenshot_path = std::env::temp_dir().join(format!(
        "talos3d-model-api-workflow-{}.png",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time should be monotonic")
            .as_millis()
    ));
    let saved_path = handle_take_screenshot(&mut world, screenshot_path.to_str().unwrap(), false)
        .expect("take_screenshot should queue a capture");
    assert_eq!(saved_path, screenshot_path.to_string_lossy().to_string());
    assert!(world
        .resource::<crate::plugins::drawing_export::ViewportExportState>()
        .pending
        .is_some());
}

#[cfg(feature = "model-api")]
#[test]
fn align_preview_and_execute_match_reference_edge() {
    let mut world = init_model_api_test_world();
    let left = handle_create_entity(
        &mut world,
        json!({"type": "box", "centre": [0.0, 0.0, 0.0], "half_extents": [1.0, 1.0, 1.0]}),
    )
    .expect("left box should be created");
    let reference = handle_create_entity(
        &mut world,
        json!({"type": "box", "centre": [5.0, 3.0, 0.0], "half_extents": [1.0, 2.0, 1.0]}),
    )
    .expect("reference box should be created");
    let right = handle_create_entity(
        &mut world,
        json!({"type": "box", "centre": [10.0, 0.5, 0.0], "half_extents": [1.0, 0.5, 1.0]}),
    )
    .expect("right box should be created");

    let request = AlignRequest {
        element_ids: vec![left, reference, right],
        axis: "y".to_string(),
        mode: "max".to_string(),
        reference_element_id: Some(reference),
        reference_value: None,
    };
    let preview = handle_align_preview(&mut world, request.clone()).expect("preview should work");
    let preview_left = preview
        .iter()
        .find(|entry| entry.element_id == left)
        .expect("left preview should exist");
    assert_eq!(preview_left.proposed_position, [0.0, 4.0, 0.0]);

    handle_align_execute(&mut world, request).expect("execute should work");

    let left_snapshot =
        capture_snapshot_by_id(&world, ElementId(left)).expect("left snapshot should exist");
    let reference_snapshot = capture_snapshot_by_id(&world, ElementId(reference))
        .expect("reference snapshot should exist");
    let right_snapshot =
        capture_snapshot_by_id(&world, ElementId(right)).expect("right snapshot should exist");

    assert_eq!(alignment_bounds(&left_snapshot).max.y, 5.0);
    assert_eq!(alignment_bounds(&reference_snapshot).max.y, 5.0);
    assert_eq!(alignment_bounds(&right_snapshot).max.y, 5.0);
}

#[cfg(feature = "model-api")]
#[test]
fn distribute_execute_evenly_spaces_centers() {
    let mut world = init_model_api_test_world();
    let first = handle_create_entity(
        &mut world,
        json!({"type": "box", "centre": [0.0, 0.0, 0.0], "half_extents": [1.0, 1.0, 1.0]}),
    )
    .expect("first box should be created");
    let middle = handle_create_entity(
        &mut world,
        json!({"type": "box", "centre": [3.0, 0.0, 0.0], "half_extents": [1.0, 1.0, 1.0]}),
    )
    .expect("middle box should be created");
    let last = handle_create_entity(
        &mut world,
        json!({"type": "box", "centre": [12.0, 0.0, 0.0], "half_extents": [1.0, 1.0, 1.0]}),
    )
    .expect("last box should be created");

    let preview = handle_distribute_preview(
        &mut world,
        DistributeRequest {
            element_ids: vec![first, middle, last],
            axis: "x".to_string(),
            mode: "spacing".to_string(),
            value: None,
        },
    )
    .expect("preview should work");
    let middle_preview = preview
        .iter()
        .find(|entry| entry.element_id == middle)
        .expect("middle preview should exist");
    assert_eq!(middle_preview.proposed_position, [6.0, 0.0, 0.0]);

    handle_distribute_execute(
        &mut world,
        DistributeRequest {
            element_ids: vec![first, middle, last],
            axis: "x".to_string(),
            mode: "spacing".to_string(),
            value: None,
        },
    )
    .expect("execute should work");

    let middle_snapshot =
        capture_snapshot_by_id(&world, ElementId(middle)).expect("middle snapshot should exist");
    assert_eq!(middle_snapshot.center(), Vec3::new(6.0, 0.0, 0.0));
}

#[cfg(feature = "model-api")]
fn write_temp_obj(contents: &str) -> std::path::PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock should be after epoch")
        .as_nanos();
    let path = std::env::temp_dir().join(format!("talos3d-model-api-{unique}.obj"));
    fs::write(&path, contents).expect("temp obj should be written");
    path
}

#[cfg(feature = "model-api")]
fn temp_json_path(stem: &str) -> std::path::PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock should be after epoch")
        .as_nanos();
    std::env::temp_dir().join(format!("{stem}-{unique}.json"))
}

#[cfg(feature = "model-api")]
#[test]
fn handle_dimension_between_box_corners_constrains_line_point_to_adjacent_edge_direction() {
    let mut world = init_model_api_test_world();

    let box_id = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 1.0, 0.0]),
            half_extents: None,
            size: Some([4.0, 2.0, 1.0]),
            rotation: None,
            semantic: None,
        },
    )
    .expect("create_box should create a primitive");

    let dimension_id = handle_place_dimension_between_handles(
        &mut world,
        PlaceDimensionBetweenHandlesRequest {
            start_element_id: box_id,
            start_handle_id: "corner_0".to_string(),
            end_element_id: box_id,
            end_handle_id: "corner_3".to_string(),
            line_point: Some([0.0, 0.4, -0.2]),
            offset: None,
            extension: Some(0.25),
            visible: Some(true),
            label: None,
            display_unit: None,
            precision: None,
        },
    )
    .expect("handle-based dimension should be created");

    let dimension_snapshot = get_entity_snapshot(&world, ElementId(dimension_id))
        .expect("dimension snapshot should exist");
    assert_eq!(dimension_snapshot["start"], json!([-2.0, 0.0, -0.5]));
    assert_eq!(dimension_snapshot["end"], json!([2.0, 0.0, -0.5]));
    let line_point = dimension_snapshot["line_point"]
        .as_array()
        .expect("line_point should serialize as a coordinate array");
    let coordinates: Vec<f64> = line_point
        .iter()
        .map(|value| value.as_f64().expect("coordinate should be numeric"))
        .collect();
    assert_eq!(coordinates.len(), 3);
    assert!((coordinates[0] - 0.0).abs() < 1e-6);
    assert!((coordinates[1] - 0.0).abs() < 1e-6);
    assert!(
        (coordinates[2] + 1.22).abs() < 1e-5,
        "expected constrained line_point to project outside the nearest adjacent box side, got {coordinates:?}"
    );
}

#[cfg(feature = "model-api")]
#[test]
fn write_handlers_create_transform_delete_and_list_handles() {
    let mut world = init_model_api_test_world();

    let box_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [1.0, 2.0, 3.0],
            "half_extents": [0.5, 0.75, 1.0]
        }),
    )
    .expect("box should be created");
    assert_eq!(box_id, 0);

    let transformed = handle_transform(
        &mut world,
        TransformToolRequest {
            element_ids: vec![box_id],
            operation: "move".to_string(),
            axis: Some("X".to_string()),
            value: json!(2.5),
            pivot: None,
        },
    )
    .expect("transform should succeed");
    assert_eq!(transformed.len(), 1);

    let box_snapshot =
        get_entity_snapshot(&world, ElementId(box_id)).expect("box snapshot should exist");
    assert_eq!(box_snapshot["centre"], json!([3.5, 2.0, 3.0]));

    handle_transform(
        &mut world,
        TransformToolRequest {
            element_ids: vec![box_id],
            operation: "translate".to_string(),
            axis: None,
            value: json!([0.0, 0.5, -1.0]),
            pivot: None,
        },
    )
    .expect("translate should be accepted as a move alias");
    let box_snapshot =
        get_entity_snapshot(&world, ElementId(box_id)).expect("box snapshot should exist");
    assert_eq!(box_snapshot["centre"], json!([3.5, 2.5, 2.0]));

    let handles = handle_list_handles(&world, box_id).expect("box handles should exist");
    assert_eq!(handles.len(), 9);
    assert_eq!(handles[0].kind, "Vertex");

    let deleted_count =
        handle_delete_entities(&mut world, vec![box_id]).expect("delete should remove the box");
    assert_eq!(deleted_count, 1);
    assert!(get_entity_snapshot(&world, ElementId(box_id)).is_none());
}

#[cfg(feature = "model-api")]
fn mirrored_transform_plan_modifier(
    world: &World,
    state: &TransformState,
    after: &mut Vec<BoxedEntity>,
) {
    if state.mode != TransformMode::Moving {
        return;
    }
    let Some((_, original)) = state.initial_snapshots.first() else {
        return;
    };
    let Some(primary) = after
        .iter()
        .find(|snapshot| snapshot.element_id() == original.element_id())
        .cloned()
    else {
        return;
    };
    let delta = primary.center() - original.center();
    if delta.x > 5.0 {
        if let Some(index) = after
            .iter()
            .position(|snapshot| snapshot.element_id() == original.element_id())
        {
            after[index] = original.clone();
        }
        return;
    }

    let dependent_id = ElementId(1);
    let Some(entity) = find_entity_by_element_id_readonly(world, dependent_id) else {
        return;
    };
    let Ok(entity_ref) = world.get_entity(entity) else {
        return;
    };
    let Some(dependent) = world
        .resource::<CapabilityRegistry>()
        .capture_snapshot(&entity_ref, world)
    else {
        return;
    };
    after.push(dependent.translate_by(delta));
}

#[cfg(feature = "model-api")]
#[test]
fn model_api_transform_uses_registered_plan_modifiers_for_dependents_and_rejection() {
    let mut world = init_model_api_test_world();
    world.insert_resource(TransformPreviewModifiers::default());
    world
        .resource_mut::<TransformPreviewModifiers>()
        .register(mirrored_transform_plan_modifier);

    let primary = handle_create_entity(
        &mut world,
        json!({"type":"box","centre":[0.0,0.5,0.0],"half_extents":[0.5,0.5,0.5]}),
    )
    .unwrap();
    let dependent = handle_create_entity(
        &mut world,
        json!({"type":"box","centre":[0.0,1.5,0.0],"half_extents":[0.5,0.5,0.5]}),
    )
    .unwrap();
    assert_eq!(dependent, 1);

    let result = execute_model_api_transform_entities_command(
        &mut world,
        &json!({
            "element_ids": [primary],
            "operation": "move",
            "axis": "x",
            "value": 2.0
        }),
    )
    .unwrap();
    assert_eq!(
        result.modified,
        vec![primary, dependent],
        "dependent snapshots must be reported by command/API surfaces"
    );
    assert_eq!(
        result.output.unwrap().as_array().unwrap().len(),
        2,
        "dependent snapshot belongs to the plan"
    );
    assert_eq!(
        get_entity_snapshot(&world, ElementId(primary)).unwrap()["centre"],
        json!([2.0, 0.5, 0.0])
    );
    assert_eq!(
        get_entity_snapshot(&world, ElementId(dependent)).unwrap()["centre"],
        json!([2.0, 1.5, 0.0])
    );

    handle_transform(
        &mut world,
        TransformToolRequest {
            element_ids: vec![primary],
            operation: "move".into(),
            axis: Some("x".into()),
            value: json!(10.0),
            pivot: None,
        },
    )
    .unwrap();
    assert_eq!(
        get_entity_snapshot(&world, ElementId(primary)).unwrap()["centre"],
        json!([2.0, 0.5, 0.0]),
        "modifier rejection must keep the authored primary unchanged"
    );
    assert_eq!(
        get_entity_snapshot(&world, ElementId(dependent)).unwrap()["centre"],
        json!([2.0, 1.5, 0.0]),
        "rejected plans must not move dependents"
    );
}

#[cfg(feature = "model-api")]
#[test]
fn write_handlers_create_and_edit_sphere() {
    let mut world = init_model_api_test_world();

    let sphere_id = handle_create_entity(
        &mut world,
        json!({
            "type": "sphere",
            "centre": [0.0, 1.0, 0.0],
            "radius": 1.25
        }),
    )
    .expect("sphere should be created");

    let details =
        get_entity_details(&world, ElementId(sphere_id)).expect("sphere details should exist");
    assert_eq!(details.entity_type, "sphere");

    let updated = handle_set_property(&mut world, sphere_id, "radius", json!(2.5))
        .expect("setting sphere radius should succeed");
    assert_eq!(updated["radius"], json!(2.5));

    let summary = model_summary(&world);
    assert_eq!(summary.entity_counts.get("sphere"), Some(&1));
}

#[cfg(feature = "model-api")]
#[test]
fn write_handlers_create_and_edit_fillet_and_chamfer() {
    let mut world = init_model_api_test_world();

    let fillet_source_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 0.0, 0.0],
            "half_extents": [1.0, 1.0, 1.0]
        }),
    )
    .expect("fillet source should be created");
    let chamfer_source_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [4.0, 0.0, 0.0],
            "half_extents": [1.0, 1.0, 1.0]
        }),
    )
    .expect("chamfer source should be created");

    let fillet_id = handle_create_entity(
        &mut world,
        json!({
            "type": "fillet",
            "source": fillet_source_id,
            "radius": 0.2,
            "segments": 4
        }),
    )
    .expect("fillet should be created");
    let chamfer_id = handle_create_entity(
        &mut world,
        json!({
            "type": "chamfer",
            "source": chamfer_source_id,
            "distance": 0.15
        }),
    )
    .expect("chamfer should be created");

    let fillet_updated = handle_set_property(&mut world, fillet_id, "radius", json!(0.35))
        .expect("setting fillet radius should succeed");
    assert!(
        (fillet_updated["radius"].as_f64().unwrap_or_default() - 0.35).abs() < 1e-5,
        "fillet radius should be updated"
    );

    let segments_updated = handle_set_property(&mut world, fillet_id, "segments", json!(6.0))
        .expect("setting fillet segments should succeed");
    assert_eq!(segments_updated["segments"], json!(6));

    let chamfer_updated = handle_set_property(&mut world, chamfer_id, "distance", json!(0.25))
        .expect("setting chamfer distance should succeed");
    assert!(
        (chamfer_updated["distance"].as_f64().unwrap_or_default() - 0.25).abs() < 1e-5,
        "chamfer distance should be updated"
    );

    let fillet_details =
        get_entity_details(&world, ElementId(fillet_id)).expect("fillet details should exist");
    assert_eq!(fillet_details.entity_type, "fillet");

    let chamfer_details =
        get_entity_details(&world, ElementId(chamfer_id)).expect("chamfer details should exist");
    assert_eq!(chamfer_details.entity_type, "chamfer");

    let summary = model_summary(&world);
    assert_eq!(summary.entity_counts.get("fillet"), Some(&1));
    assert_eq!(summary.entity_counts.get("chamfer"), Some(&1));
}

#[cfg(feature = "model-api")]
#[test]
fn set_property_validates_entity_specific_fields() {
    let mut world = init_model_api_test_world();
    let box_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 0.0, 0.0],
            "half_extents": [1.0, 2.0, 3.0]
        }),
    )
    .expect("box should be created");

    let updated = handle_set_property(&mut world, box_id, "half_extents", json!([4.0, 5.0, 6.0]))
        .expect("setting box half extents should succeed");
    assert_eq!(updated["half_extents"], json!([4.0, 5.0, 6.0]));

    let error = handle_set_property(&mut world, box_id, "radius", json!(1.0))
        .expect_err("invalid box property should fail");
    assert!(error.contains("Valid properties: center, half_extents"));
}

#[cfg(feature = "model-api")]
#[test]
fn source_owned_linked_member_rejects_direct_property_edit() {
    use crate::plugins::modeling::group::{
        GroupFactory, GroupFrame, GroupSnapshot, LinkedModelIdMapping, LinkedModelRef,
    };

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_factory(GroupFactory);
    let member_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 0.0, 0.0],
            "half_extents": [1.0, 2.0, 3.0]
        }),
    )
    .unwrap();
    let root_id = ElementId(900);
    GroupSnapshot {
        element_id: root_id,
        name: "Linked placement subject".to_string(),
        member_ids: vec![ElementId(member_id)],
        frame: GroupFrame::identity(),
        composite: None,
        linked_model: Some(LinkedModelRef {
            source_root_is_document: false,
            path: "linked.talos3d".to_string(),
            source_root_id: ElementId(10),
            source_to_scene_ids: vec![
                LinkedModelIdMapping {
                    source_id: ElementId(10),
                    scene_id: root_id,
                },
                LinkedModelIdMapping {
                    source_id: ElementId(11),
                    scene_id: ElementId(member_id),
                },
            ],
            content_hash: 42,
        }),
        cached_bounds: None,
    }
    .apply_to(&mut world);

    let error = handle_set_property(
        &mut world,
        member_id,
        "half_extents",
        json!([4.0, 5.0, 6.0]),
    )
    .expect_err("source-owned linked member should be read-only");
    assert!(error.contains("source-owned linked-model content"));
    assert!(error.contains("transform linked instance root 900"));

    let updated = handle_set_property(&mut world, root_id.0, "name", json!("Moved link"))
        .expect("the host-owned instance root remains editable");
    assert_eq!(updated["Group"]["name"], "Moved link");
}

#[cfg(feature = "model-api")]
#[test]
fn toolbar_handlers_list_and_update_toolbar_layout() {
    let mut world = init_model_api_test_world();

    let listed = list_toolbars(&world);
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].id, "modeling");

    let updated = handle_set_toolbar_layout(
        &mut world,
        vec![ToolbarLayoutUpdate {
            toolbar_id: "modeling".to_string(),
            dock: Some("bottom".to_string()),
            order: Some(3),
            visible: Some(false),
        }],
    )
    .expect("toolbar layout update should succeed");

    let modeling = updated
        .iter()
        .find(|toolbar| toolbar.id == "modeling")
        .expect("modeling toolbar should be listed");
    assert_eq!(modeling.dock, "bottom");
    assert_eq!(modeling.order, 3);
    assert!(!modeling.visible);

    let error = handle_set_toolbar_layout(
        &mut world,
        vec![ToolbarLayoutUpdate {
            toolbar_id: "core".to_string(),
            dock: None,
            order: None,
            visible: Some(false),
        }],
    )
    .expect_err("core toolbar should remain visible");
    assert!(error.contains("cannot be hidden"));
}

#[cfg(feature = "model-api")]
#[test]
fn poll_model_api_requests_services_channel_queries() {
    let mut world = init_model_api_test_world();
    world.spawn((
        ElementId(1),
        PlanePrimitive {
            corner_a: Vec2::ZERO,
            corner_b: Vec2::new(4.0, 2.0),
            elevation: 0.0,
        },
        ShapeRotation::default(),
    ));

    let (sender, receiver) = mpsc::channel();
    world.insert_resource(ModelApiReceiver(Mutex::new(receiver)));

    let (list_response, list_receiver) = oneshot::channel();
    sender
        .send(ModelApiRequest::ListEntities(list_response))
        .expect("list request should send");

    let (summary_response, summary_receiver) = oneshot::channel();
    sender
        .send(ModelApiRequest::ModelSummary(summary_response))
        .expect("summary request should send");

    poll_model_api_requests(&mut world);

    let list = list_receiver
        .blocking_recv()
        .expect("list response should arrive");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].entity_type, "plane");

    let summary = summary_receiver
        .blocking_recv()
        .expect("summary response should arrive");
    assert_eq!(summary.entity_counts.get("plane"), Some(&1));
}

#[cfg(feature = "model-api")]
#[test]
fn model_api_configures_reactive_update_mode_for_explicit_wakeups() {
    let mut app = App::new();
    configure_model_api_update_mode(&mut app);

    let settings = app.world().resource::<bevy::winit::WinitSettings>();
    assert!(matches!(
        settings.focused_mode,
        bevy::winit::UpdateMode::Reactive { .. }
    ));
    assert!(matches!(
        settings.unfocused_mode,
        bevy::winit::UpdateMode::Reactive { .. }
    ));
}

#[cfg(feature = "model-api")]
#[tokio::test]
async fn model_api_round_trip_keeps_waking_until_response_arrives() {
    let (sender, receiver) = mpsc::channel();
    let request_sender = ModelApiRequestSender::new(sender);
    let wake_probe = request_sender.clone();
    let worker = tokio::task::spawn_blocking(move || {
        let request = receiver.recv().expect("request should arrive");
        // Simulate an unfocused desktop event loop that did not service the
        // first wake immediately.
        std::thread::sleep(std::time::Duration::from_millis(350));
        let mut world = init_model_api_test_world();
        world.insert_resource(ModelApiRuntimeInfo {
            instance_id: "wake-loop-test".into(),
            app_name: "talos3d-test".into(),
            pid: 1,
            http_host: "127.0.0.1".into(),
            http_port: 24999,
            http_url: "http://127.0.0.1:24999/mcp".into(),
            registry_path: "/tmp/talos3d-instances/wake-loop-test.json".into(),
            started_at_unix_ms: 1,
            requested_port: Some(24999),
        });
        handle_model_api_request(&mut world, request);
    });

    let server = ModelApiServer::new(request_sender);
    server
        .get_instance_info_tool()
        .await
        .expect("delayed response should still complete");
    worker.await.expect("worker should complete");

    assert!(
        wake_probe.wake_count() >= 3,
        "ordinary round trips must keep the Winit event loop awake while awaiting their response"
    );
}

#[cfg(feature = "model-api")]
#[test]
fn import_handlers_list_importers_and_create_triangle_meshes() {
    use crate::capability_registry::{ElementClassDescriptor, ElementClassId};
    use crate::plugins::refinement::SemanticRole;
    use crate::plugins::semantic_shadow::SemanticShadowCandidateStatus;

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_element_class(ElementClassDescriptor {
            id: ElementClassId("imported_foreign_geometry".to_string()),
            label: "Imported Foreign Geometry".to_string(),
            description: "Foreign import context accepted into native semantic inspection."
                .to_string(),
            semantic_roles: vec![SemanticRole("foreign_context".to_string())],
            class_min_obligations: std::collections::HashMap::new(),
            class_min_promotion_critical_paths: std::collections::HashMap::new(),
            parameter_schema: json!({}),
        });

    let importers = world.resource::<ImportRegistry>().list_importers();
    assert_eq!(importers.len(), 1);
    assert_eq!(importers[0].format_name, "Wavefront OBJ");
    assert_eq!(importers[0].extensions, vec!["obj"]);

    let path = write_temp_obj("o Imported\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n");
    let imported_ids = handle_import_file(&mut world, path.to_str().unwrap_or_default(), None)
        .expect("OBJ import should succeed");
    assert_eq!(imported_ids.len(), 1);

    let snapshot = get_entity_snapshot(&world, ElementId(imported_ids[0]))
        .expect("triangle mesh snapshot should exist");
    assert_eq!(
        snapshot["TriangleMesh"]["primitive"]["name"],
        json!("Imported")
    );
    assert_eq!(
        snapshot["TriangleMesh"]["semantic_shadow"]["candidates"][0]["status"],
        json!("inferred")
    );
    assert_eq!(
        snapshot["TriangleMesh"]["semantic_shadow"]["gaps"][0]["category"],
        json!("unsupported_semantics")
    );
    let details = get_entity_details(&world, ElementId(imported_ids[0]))
        .expect("triangle mesh details should exist");
    assert!(details.semantic.is_none());
    let shadow = details
        .semantic_shadow
        .expect("imported triangle mesh should carry semantic shadow");
    assert_eq!(
        shadow.candidates[0].element_class.as_deref(),
        Some("imported_foreign_geometry")
    );
    assert_eq!(
        shadow.candidates[0].status,
        SemanticShadowCandidateStatus::Inferred
    );

    let accepted = handle_accept_semantic_shadow_candidate(
        &mut world,
        AcceptSemanticShadowCandidateRequest {
            element_id: imported_ids[0],
            candidate_id: "imported_foreign_geometry".to_string(),
            element_class: None,
            refinement_state: Some("Conceptual".to_string()),
            parameters: None,
            rationale: None,
        },
    )
    .expect("semantic shadow candidate should accept through model API path");
    let semantic = accepted
        .semantic
        .expect("accepted shadow should become native semantic details");
    assert_eq!(
        semantic.element_class.as_deref(),
        Some("imported_foreign_geometry")
    );
    assert_eq!(semantic.semantic_roles, vec!["foreign_context".to_string()]);
    assert_eq!(
        accepted.semantic_shadow.unwrap().candidates[0].status,
        SemanticShadowCandidateStatus::AcceptedNativeClaim
    );

    let entities = list_entities(&world);
    assert_eq!(entities.len(), 1);
    assert_eq!(entities[0].entity_type, "triangle_mesh");

    let _ = fs::remove_file(path);
}

#[cfg(feature = "model-api")]
#[tokio::test]
async fn mcp_tools_return_structured_model_data() {
    let (sender, receiver) = mpsc::channel();
    let worker_handle = tokio::task::spawn_blocking(move || {
        let mut world = init_model_api_test_world();
        let mut command_app = App::new();
        register_model_api_primitive_commands(&mut command_app);
        let command_registry = command_app
            .world_mut()
            .remove_resource::<CommandRegistry>()
            .expect("primitive command registration should initialize registry");
        world.insert_resource(command_registry);
        world.spawn((
            ElementId(10),
            BoxPrimitive {
                centre: Vec3::new(1.0, 1.0, 1.0),
                half_extents: Vec3::splat(0.5),
            },
            ShapeRotation::default(),
        ));
        world.spawn((
            ElementId(11),
            PlanePrimitive {
                corner_a: Vec2::new(-1.0, -1.0),
                corner_b: Vec2::new(1.0, 1.0),
                elevation: 0.0,
            },
            ShapeRotation::default(),
        ));

        while let Ok(request) = receiver.recv() {
            handle_model_api_request(&mut world, request);
        }
    });

    let server = ModelApiServer::new(ModelApiRequestSender::new(sender));
    let tools = server.tool_router.list_all();
    let tool_names: std::collections::BTreeSet<_> =
        tools.iter().map(|tool| tool.name.clone()).collect();
    assert!(tool_names.contains("list_entities"));
    assert!(tool_names.contains("create_entity"));
    assert!(tool_names.contains("create_box"));
    assert!(tool_names.contains("get_texture_mapping"));
    assert!(tool_names.contains("update_texture_mapping"));
    assert!(tool_names.contains("reset_texture_mapping"));
    assert!(tool_names.contains("semantic_shadow.accept_candidate"));
    assert!(tool_names.contains("place_dimension_between_handles"));
    assert!(tool_names.contains("get_camera"));
    assert!(tool_names.contains("set_camera"));
    assert!(tool_names.contains("take_screenshot"));
    assert!(tool_names.contains("export_drawing"));
    assert!(tool_names.contains("export.fidelity.describe"));

    let manifests: Vec<crate::plugins::export_fidelity::ExportFidelityManifest> = server
        .export_fidelity_describe_tool(Parameters(ExportFidelityRequest {
            surface: Some("drawing.pdf".into()),
            path: None,
        }))
        .await
        .expect("export fidelity tool should succeed")
        .into_typed()
        .expect("export fidelity result should deserialize");
    assert_eq!(manifests.len(), 1);
    assert_eq!(manifests[0].surface_id, "drawing.pdf");

    let listed: Vec<EntityEntry> = server
        .list_entities_tool()
        .await
        .expect("list_entities tool should succeed")
        .into_typed()
        .expect("list_entities result should deserialize");
    assert_eq!(listed.len(), 2);

    let box_snapshot: serde_json::Value = server
        .get_entity_tool(Parameters(GetEntityRequest { element_id: 10 }))
        .await
        .expect("get_entity tool should succeed")
        .into_typed()
        .expect("get_entity result should deserialize");
    assert!(
        box_snapshot.is_object(),
        "box snapshot should be a JSON object"
    );
    assert_eq!(box_snapshot["centre"], serde_json::json!([1.0, 1.0, 1.0]));

    let box_details: EntityDetails = server
        .get_entity_details_tool(Parameters(GetEntityRequest { element_id: 10 }))
        .await
        .expect("get_entity_details tool should succeed")
        .into_typed()
        .expect("get_entity_details result should deserialize");
    assert_eq!(box_details.entity_type, "box");
    // center, half_extents, and the material property added to all
    // primitive snapshots (see PP-021).
    assert_eq!(box_details.properties.len(), 3);
    let prop_names: Vec<&str> = box_details
        .properties
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    assert!(prop_names.contains(&"center"));
    assert!(prop_names.contains(&"half_extents"));
    assert!(prop_names.contains(&"material"));

    let bulk_details: EntitiesDetailsResponse = server
        .get_entities_details_tool(Parameters(GetEntitiesRequest {
            element_ids: vec![10, 999],
        }))
        .await
        .expect("get_entities_details tool should succeed")
        .into_typed()
        .expect("get_entities_details result should deserialize");
    assert_eq!(bulk_details.details.len(), 1);
    assert_eq!(bulk_details.details[0].element_id, 10);
    assert_eq!(bulk_details.missing, vec![999]);

    let summary: ModelSummary = server
        .model_summary_tool()
        .await
        .expect("model_summary tool should succeed")
        .into_typed()
        .expect("model_summary result should deserialize");
    assert_eq!(summary.entity_counts.get("box"), Some(&1));
    assert_eq!(summary.entity_counts.get("plane"), Some(&1));

    let importers: Vec<ImporterDescriptor> = server
        .list_importers_tool()
        .await
        .expect("list_importers tool should succeed")
        .into_typed()
        .expect("list_importers result should deserialize");
    assert_eq!(importers.len(), 1);
    assert_eq!(importers[0].format_name, "Wavefront OBJ");

    let obj_path = write_temp_obj("o FromTool\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n");
    let imported_ids: Vec<u64> = server
        .import_file_tool(Parameters(ImportFileRequest {
            path: obj_path.to_string_lossy().to_string(),
            format_hint: None,
        }))
        .await
        .expect("import_file tool should succeed")
        .into_typed()
        .expect("import_file result should deserialize");
    assert_eq!(imported_ids.len(), 1);

    let imported_snapshot: Value = server
        .get_entity_tool(Parameters(GetEntityRequest {
            element_id: imported_ids[0],
        }))
        .await
        .expect("get_entity for imported triangle mesh should succeed")
        .into_typed()
        .expect("imported get_entity result should deserialize");
    assert_eq!(
        imported_snapshot["TriangleMesh"]["primitive"]["name"],
        json!("FromTool")
    );

    let property_result: CommandResult = server
        .set_entity_property_tool(Parameters(SetPropertyRequest {
            element_id: 10,
            property_name: "half_extents".to_string(),
            value: json!([2.0, 2.0, 2.0]),
        }))
        .await
        .expect("set_entity_property tool should succeed")
        .into_typed()
        .expect("set_entity_property result should deserialize");
    assert_eq!(property_result.modified, vec![10]);
    let updated_snapshot = property_result
        .output
        .expect("set_entity_property should include updated snapshot output");
    assert_eq!(updated_snapshot["half_extents"], json!([2.0, 2.0, 2.0]));

    let toolbars: Vec<ToolbarDetails> = server
        .list_toolbars_tool()
        .await
        .expect("list_toolbars tool should succeed")
        .into_typed()
        .expect("list_toolbars result should deserialize");
    assert_eq!(toolbars.len(), 2);

    let updated_toolbars: Vec<ToolbarDetails> = server
        .set_toolbar_layout_tool(Parameters(SetToolbarLayoutRequest {
            updates: vec![ToolbarLayoutUpdate {
                toolbar_id: "modeling".to_string(),
                dock: Some("right".to_string()),
                order: Some(4),
                visible: Some(true),
            }],
        }))
        .await
        .expect("set_toolbar_layout tool should succeed")
        .into_typed()
        .expect("set_toolbar_layout result should deserialize");
    let modeling_toolbar = updated_toolbars
        .iter()
        .find(|toolbar| toolbar.id == "modeling")
        .expect("modeling toolbar should be returned");
    assert_eq!(modeling_toolbar.dock, "right");
    assert_eq!(modeling_toolbar.order, 4);

    let _ = fs::remove_file(obj_path);

    drop(server);
    worker_handle.await.expect("worker should stop cleanly");
}

#[cfg(feature = "model-api")]
/// End-to-end demonstration (ADR-051): build a parametric post-and-beam
/// pavilion entirely through the `procedural_session.*` MCP tools, with
/// commit producing real geometry via `ModelApiStepExecutor`.
///
/// This drives the exact `ModelApiServer` tool entry points an external
/// MCP client hits, against a real world, and asserts the committed
/// structure exists.
#[cfg(feature = "model-api")]
#[tokio::test]
async fn procedural_session_builds_post_and_beam_pavilion_through_mcp() {
    use crate::curation::procedural_session::{
        ProceduralSessionConfig, ProceduralSessionRegistry, SessionToolRegistry,
    };
    use crate::curation::{ArgExpr, McpToolId, StepId};
    use crate::plugins::procedural_session_mcp::{
        SessionCommitRequest, SessionCreateRequest, SessionEvalRequest, SessionExportRequest,
    };

    let (sender, receiver) = mpsc::channel();
    let worker_handle = tokio::task::spawn_blocking(move || {
        let mut world = init_model_api_test_world();
        // Install the Semantic Procedural Session substrate + the
        // Model API session-tool descriptors (as ModelApiPlugin does).
        world.insert_resource(ProceduralSessionRegistry::default());
        world.insert_resource(ProceduralSessionConfig::default());
        let mut session_tools = SessionToolRegistry::default();
        register_model_api_session_tools(&mut session_tools);
        world.insert_resource(session_tools);

        while let Ok(request) = receiver.recv() {
            handle_model_api_request(&mut world, request);
        }
    });

    let server = ModelApiServer::new(ModelApiRequestSender::new(sender));

    // The five session tools are registered on the MCP surface.
    let tool_names: std::collections::BTreeSet<_> = server
        .tool_router
        .list_all()
        .iter()
        .map(|t| t.name.clone())
        .collect();
    for expected in [
        "procedural_session.create",
        "procedural_session.eval",
        "procedural_session.snapshot",
        "procedural_session.commit",
        "procedural_session.export",
    ] {
        assert!(tool_names.contains(expected), "missing MCP tool {expected}");
    }

    // The procedural interpreter must be able to run the read-only checks an
    // MCP authoring agent uses before saving generated geometry.
    let pure_query_spec = crate::curation::procedural_session::SessionSpec {
        refinement_target: None,
        stage_transition: crate::curation::procedural_session::StageTransition::PureQuery,
        mutation_scope: crate::curation::MutationScope::None,
        allowed_tools: [
            McpToolId::new("model_summary"),
            McpToolId::new("run_validation_v2"),
        ]
        .into_iter()
        .collect(),
        seed: Some(2),
        parameter_schema: None,
    };
    let pure_query: crate::plugins::procedural_session_mcp::SessionCreateResponse = server
        .procedural_session_create_tool(Parameters(SessionCreateRequest {
            spec: pure_query_spec,
        }))
        .await
        .expect("pure query session create should succeed")
        .into_typed()
        .expect("pure query create response should deserialize");
    for (id, tool) in [
        ("summary_check", "model_summary"),
        ("validation_check", "run_validation_v2"),
    ] {
        server
            .procedural_session_eval_tool(Parameters(SessionEvalRequest {
                session_id: pure_query.session_id.clone(),
                step: crate::curation::procedural_session::EvalStep {
                    id: StepId::new(id),
                    tool: McpToolId::new(tool),
                    args: Default::default(),
                    bindings: Default::default(),
                    essential: true,
                    precondition: None,
                },
                mode: crate::curation::procedural_session::EvalMode::BindOnly,
            }))
            .await
            .expect("read-only procedural check should bind");
    }
    let pure_commit: crate::curation::CommitReport = server
        .procedural_session_commit_tool(Parameters(SessionCommitRequest {
            commit_id: None,
            session_id: pure_query.session_id.clone(),
            options: crate::curation::CommitOptions::default(),
        }))
        .await
        .expect("read-only procedural checks should commit")
        .into_typed()
        .expect("pure query commit report should deserialize");
    assert_eq!(pure_commit.steps_run.len(), 2);

    // 1. Open a session for net-new top-level authoring: ProjectRoot
    //    scope, (none) -> Conceptual, only `create_box` allowed.
    let mut spec = crate::curation::procedural_session::SessionSpec::for_new_structure(
        [McpToolId::new("create_box")].into_iter().collect(),
    );
    spec.seed = Some(1);
    let create_req = SessionCreateRequest { spec };
    let create_result: crate::plugins::procedural_session_mcp::SessionCreateResponse = server
        .procedural_session_create_tool(Parameters(create_req))
        .await
        .expect("session create should succeed")
        .into_typed()
        .expect("create response should deserialize");
    let session_id = create_result.session_id.clone();

    // 2. Procedurally generate the structure: a 3 (X) x 2 (Z) post-and-
    //    beam frame. This loop is the "agent's" procedural generation;
    //    each step is appended to the in-flight AuthoringScript.
    let nx = 3usize; // column lines along X
    let nz = 2usize; // column lines along Z
    let bay_x = 3.0f32;
    let bay_z = 4.0f32;
    let col_h = 3.0f32;
    let col_w = 0.3f32;
    let beam_h = 0.4f32;

    let box_step = |id: String, center: [f32; 3], size: [f32; 3]| SessionEvalRequest {
        session_id: session_id.clone(),
        step: crate::curation::procedural_session::EvalStep {
            id: StepId::new(id),
            tool: McpToolId::new("create_box"),
            args: [
                (
                    "center".to_string(),
                    ArgExpr::Literal {
                        value: json!(center),
                    },
                ),
                ("size".to_string(), ArgExpr::Literal { value: json!(size) }),
            ]
            .into_iter()
            .collect(),
            bindings: Default::default(),
            essential: true,
            precondition: None,
        },
        mode: crate::curation::procedural_session::EvalMode::BindOnly,
    };

    let mut expected_boxes = 0usize;

    // Columns.
    for ix in 0..nx {
        for iz in 0..nz {
            let x = ix as f32 * bay_x;
            let z = iz as f32 * bay_z;
            let req = box_step(
                format!("col_{ix}_{iz}"),
                [x, col_h / 2.0, z],
                [col_w, col_h, col_w],
            );
            server
                .procedural_session_eval_tool(Parameters(req))
                .await
                .expect("eval column step should succeed");
            expected_boxes += 1;
        }
    }
    // Longitudinal beams (along X) at the top, one per Z line per bay.
    for iz in 0..nz {
        for ix in 0..(nx - 1) {
            let x = (ix as f32 + 0.5) * bay_x;
            let z = iz as f32 * bay_z;
            let req = box_step(
                format!("beam_x_{ix}_{iz}"),
                [x, col_h + beam_h / 2.0, z],
                [bay_x, beam_h, col_w],
            );
            server
                .procedural_session_eval_tool(Parameters(req))
                .await
                .expect("eval longitudinal beam step should succeed");
            expected_boxes += 1;
        }
    }
    // Transverse beams (along Z) at the top, one per X line per bay.
    for ix in 0..nx {
        for iz in 0..(nz - 1) {
            let x = ix as f32 * bay_x;
            let z = (iz as f32 + 0.5) * bay_z;
            let req = box_step(
                format!("beam_z_{ix}_{iz}"),
                [x, col_h + beam_h / 2.0, z],
                [col_w, beam_h, bay_z],
            );
            server
                .procedural_session_eval_tool(Parameters(req))
                .await
                .expect("eval transverse beam step should succeed");
            expected_boxes += 1;
        }
    }
    // 3*2 columns + (nx-1)*nz + nx*(nz-1) beams = 6 + 4 + 3 = 13.
    assert_eq!(expected_boxes, 13);

    // 3. Snapshot: the accumulated AuthoringScript holds all steps,
    //    nothing has touched the model yet.
    let snap: crate::curation::SessionSnapshot = server
        .procedural_session_snapshot_tool(Parameters(
            crate::plugins::procedural_session_mcp::SessionSnapshotRequest {
                session_id: session_id.clone(),
            },
        ))
        .await
        .expect("snapshot should succeed")
        .into_typed()
        .expect("snapshot should deserialize");
    assert_eq!(snap.script.steps.len(), expected_boxes);

    // Pre-commit: the model is still empty.
    let pre: ModelSummary = server
        .model_summary_tool()
        .await
        .expect("model_summary should succeed")
        .into_typed()
        .expect("summary should deserialize");
    assert_eq!(pre.entity_counts.get("box").copied().unwrap_or(0), 0);

    // 4. Commit: replay the script through the command queue. The
    //    ModelApiStepExecutor turns each step into a real create_box.
    let commit: crate::curation::CommitReport = server
        .procedural_session_commit_tool(Parameters(SessionCommitRequest {
            commit_id: None,
            session_id: session_id.clone(),
            options: crate::curation::CommitOptions::default(), // require_clean
        }))
        .await
        .expect("commit should succeed")
        .into_typed()
        .expect("commit report should deserialize");
    assert_eq!(commit.steps_run.len(), expected_boxes);
    assert_eq!(commit.tagged_calls.len(), expected_boxes);
    assert!(commit.remaining_obligations.is_empty());

    // 5. The model now contains the committed structure.
    let post: ModelSummary = server
        .model_summary_tool()
        .await
        .expect("model_summary should succeed")
        .into_typed()
        .expect("summary should deserialize");
    assert_eq!(
        post.entity_counts.get("box").copied().unwrap_or(0),
        expected_boxes,
        "committed pavilion should have created {expected_boxes} boxes"
    );

    // 6. Export the procedure as a reusable AuthoringScript artifact.
    let handle: crate::curation::ExportHandle = server
        .procedural_session_export_tool(Parameters(SessionExportRequest {
            session_id: session_id.clone(),
            target: crate::curation::ExportTarget::AuthoringScript,
            metadata: crate::curation::ExportMetadata {
                name: "post_and_beam_pavilion_3x2".to_string(),
                description: "Parametric post-and-beam pavilion, 3x2 bays".to_string(),
                additional_postconditions: vec![],
            },
        }))
        .await
        .expect("export should succeed")
        .into_typed()
        .expect("export handle should deserialize");
    assert_eq!(handle.kind.as_str(), "recipe.authoring_script.v1");

    drop(server);
    worker_handle.await.expect("worker should stop cleanly");
}

#[cfg(feature = "model-api")]
#[test]
fn recipe_step_executor_materializes_registered_parametric_geometry() {
    use crate::curation::McpToolId;
    use crate::plugins::procedural_session_mcp::SessionStepExecutor;
    use crate::relational::param_expr::ScalarExpr;
    use crate::relational::registry::{
        ParametricMember, ParametricRegistry, ParametricRepresentation, ParametricStore,
        ParametricTypeDef,
    };

    let mut world = init_model_api_test_world();
    world.insert_resource(ParametricRegistry::default());
    world.insert_resource(ParametricStore::default());
    let mut type_def = ParametricTypeDef {
        id: "test.recipe_parametric".into(),
        label: "Recipe parametric fixture".into(),
        params: Default::default(),
        driver_units: Default::default(),
        defaults: Default::default(),
        derivations: Default::default(),
        transform: Default::default(),
        public: true,
        representation: Some(ParametricRepresentation {
            members: vec![ParametricMember {
                size: [
                    ScalarExpr::contextual_lit(1000.0),
                    ScalarExpr::contextual_lit(200.0),
                    ScalarExpr::contextual_lit(100.0),
                ],
                translate: [
                    ScalarExpr::contextual_lit(0.0),
                    ScalarExpr::contextual_lit(0.0),
                    ScalarExpr::contextual_lit(0.0),
                ],
                rotate_euler_deg: [
                    ScalarExpr::contextual_lit(0.0),
                    ScalarExpr::contextual_lit(0.0),
                    ScalarExpr::contextual_lit(0.0),
                ],
                profile_xz: Vec::new(),
                label: Some("member".into()),
                semantic: None,
            }],
        }),
    };
    // No declared drivers are needed for this fixed test representation.
    type_def.public = true;
    world
        .resource_mut::<ParametricRegistry>()
        .register(type_def);

    let args = serde_json::json!({ "type_id": "test.recipe_parametric" })
        .as_object()
        .unwrap()
        .clone();
    let mut executor = ModelApiStepExecutor;
    let response = executor
        .execute(&mut world, &McpToolId::new("parametric.create"), &args)
        .expect("recipe step should execute the registered parametric type");

    let ids = response["element_ids"]
        .as_array()
        .expect("parametric response element ids");
    assert_eq!(ids.len(), 1);
    let element_id = ElementId(ids[0].as_u64().expect("numeric element id"));
    let entity = find_entity_by_element_id_readonly(&world, element_id)
        .expect("materialized parametric member");
    assert!(world.get::<ProfileExtrusion>(entity).is_some());

    let mut tools = crate::curation::procedural_session::SessionToolRegistry::default();
    register_model_api_session_tools(&mut tools);
    assert!(tools.get(&McpToolId::new("parametric.create")).is_some());
    for reusable_tool in [
        "definition.create",
        "definition.instantiate",
        "occurrence.place",
    ] {
        assert!(
            tools.get(&McpToolId::new(reusable_tool)).is_some(),
            "session registry must expose reusable recipe step {reusable_tool}"
        );
    }
}

#[cfg(feature = "model-api")]
#[tokio::test]
async fn get_authoring_guidance_tool_returns_resource_contents() {
    use crate::plugins::authoring_guidance::{
        AntiPattern, AuthoringGuidance, ComponentStructurePolicy, DeriveRule, GuidanceReference,
        ReuseRule, StageExpectation,
    };

    let (sender, receiver) = mpsc::channel();
    let worker_handle = tokio::task::spawn_blocking(move || {
        let mut world = init_model_api_test_world();
        world.insert_resource(AuthoringGuidance {
            guidance_id: "test.component_structure".to_string(),
            version: 7,
            prompt_text: "Rule A: reuse Definition. Rule B: derive variant.".to_string(),
            component_structure: ComponentStructurePolicy {
                reuse_rule: ReuseRule {
                    summary: "reuse when role + topology match".to_string(),
                    placement_override_allowlist: vec!["position".to_string()],
                    family_parameter_allowlist: vec![],
                },
                derive_rule: DeriveRule {
                    summary: "derive on material topology change".to_string(),
                    variance_threshold: 0.25,
                },
                stage_expectations: vec![StageExpectation {
                    refinement_state: "conceptual".to_string(),
                    guidance: "coarse shells only".to_string(),
                }],
                anti_patterns: vec![AntiPattern {
                    id: "repeated_singletons".to_string(),
                    summary: "same role, no shared Definition".to_string(),
                }],
            },
            references: vec![GuidanceReference {
                kind: "canonical_markdown".to_string(),
                target: "talos3d-architecture/docs/authoring/COMPONENT_STRUCTURE.md".to_string(),
                note: None,
            }],
            guidance_chapters: Vec::new(),
        });

        while let Ok(request) = receiver.recv() {
            handle_model_api_request(&mut world, request);
        }
    });

    let server = ModelApiServer::new(ModelApiRequestSender::new(sender));
    let tool_names: std::collections::BTreeSet<_> = server
        .tool_router
        .list_all()
        .iter()
        .map(|tool| tool.name.clone())
        .collect();
    assert!(
        tool_names.contains("get_authoring_guidance"),
        "get_authoring_guidance tool should be registered"
    );

    let guidance: AuthoringGuidance = server
        .get_authoring_guidance_tool(Parameters(GuidanceDeliveryRequest::default()))
        .await
        .expect("get_authoring_guidance tool should succeed")
        .into_typed()
        .expect("guidance should deserialize");

    assert_eq!(guidance.guidance_id, "test.component_structure");
    assert_eq!(guidance.version, 7);
    assert!(guidance.prompt_text.contains("Rule A"));
    assert_eq!(guidance.component_structure.anti_patterns.len(), 1);
    assert_eq!(
        guidance.component_structure.derive_rule.variance_threshold,
        0.25
    );
    assert_eq!(guidance.references.len(), 1);

    drop(server);
    worker_handle.await.expect("worker should stop cleanly");
}

#[cfg(feature = "model-api")]
#[tokio::test]
async fn get_authoring_guidance_tool_returns_default_when_unset() {
    use crate::plugins::authoring_guidance::AuthoringGuidance;

    let (sender, receiver) = mpsc::channel();
    let worker_handle = tokio::task::spawn_blocking(move || {
        let mut world = init_model_api_test_world();
        // Intentionally do not insert AuthoringGuidance — the handler
        // should fall back to AuthoringGuidance::default().
        while let Ok(request) = receiver.recv() {
            handle_model_api_request(&mut world, request);
        }
    });

    let server = ModelApiServer::new(ModelApiRequestSender::new(sender));
    let guidance: AuthoringGuidance = server
        .get_authoring_guidance_tool(Parameters(GuidanceDeliveryRequest::default()))
        .await
        .expect("get_authoring_guidance tool should succeed")
        .into_typed()
        .expect("default guidance should deserialize");
    assert!(guidance.is_empty());
    assert_eq!(guidance.version, 0);

    drop(server);
    worker_handle.await.expect("worker should stop cleanly");
}

/// Drain a guidance packet the way an MCP client is instructed to and return
/// pages plus reassembled resources by ledger key.
#[cfg(feature = "model-api")]
async fn drain_guidance_packet(
    server: &ModelApiServer,
) -> (
    Vec<serde_json::Value>,
    std::collections::BTreeMap<String, serde_json::Value>,
) {
    let mut pages = Vec::new();
    let mut request = GuidanceDeliveryRequest::default();
    loop {
        let response: serde_json::Value = server
            .get_agent_guidance_packet_tool(Parameters(request))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert!(
            serde_json::to_vec(&response).unwrap().len() <= super::guidance_delivery::PAGE_BYTES,
            "page exceeds the response budget"
        );
        let done = response["delivery_complete"] == true;
        let next = response["next_arguments"].clone();
        pages.push(response);
        if done {
            break;
        }
        request = serde_json::from_value(next).unwrap();
    }
    let resources = super::guidance_delivery::reassemble(&pages);
    (pages, resources)
}

#[cfg(feature = "model-api")]
#[tokio::test]
async fn negotiate_agent_session_tool_composes_live_world_state() {
    let (sender, receiver) = mpsc::channel();
    let worker_handle = tokio::task::spawn_blocking(move || {
        let mut world = init_model_api_test_world();
        world.insert_resource(ModelApiRuntimeInfo {
            instance_id: "welcome-tool-test".to_string(),
            app_name: "talos3d-test".to_string(),
            pid: 77,
            http_host: "127.0.0.1".to_string(),
            http_port: 24842,
            http_url: "http://127.0.0.1:24842/mcp".to_string(),
            registry_path: "/tmp/talos3d-instances/welcome-tool-test.json".to_string(),
            started_at_unix_ms: 1,
            requested_port: Some(24842),
        });
        world.insert_resource(AgentSkillRegistry::default());
        world.insert_resource(crate::plugins::authoring_guidance::AuthoringGuidance {
            guidance_id: "test.guidance".to_string(),
            version: 1,
            prompt_text: "Use the live guidance harness.".to_string(),
            component_structure:
                crate::plugins::authoring_guidance::ComponentStructurePolicy::default(),
            references: Vec::new(),
            guidance_chapters: Vec::new(),
        });

        while let Ok(request) = receiver.recv() {
            handle_model_api_request(&mut world, request);
        }
    });

    let server = ModelApiServer::new(ModelApiRequestSender::new(sender));
    let welcome: AgentWelcome = server
        .negotiate_agent_session_tool(Parameters(AgentHello {
            agent_name: Some("test-client".to_string()),
            task: Some("inspect the model".to_string()),
            requested_profile: Some("inspection".to_string()),
            supports: AgentClientCapabilities {
                images: true,
                lifecycle_hooks: true,
                ..Default::default()
            },
            ..Default::default()
        }))
        .await
        .expect("session negotiation tool should succeed")
        .into_typed()
        .expect("welcome should deserialize");

    assert_eq!(welcome.instance.instance_id, "welcome-tool-test");
    assert_eq!(welcome.active_profile, "authoring");
    assert!(welcome.profile_change_required);
    assert_eq!(welcome.contract_version, 2);
    assert!(welcome
        .bootstrap_steps
        .iter()
        .any(|step| step.action == "get_agent_guidance_packet" && step.required));
    assert_eq!(
        welcome.guidance_state.as_ref().map(|state| state.phase),
        Some(GuidancePhase::Bootstrap)
    );
    assert_eq!(
        welcome
            .lifecycle_hook_projection
            .as_ref()
            .map(|projection| projection.dialect.as_str()),
        Some("codex-hooks/v1")
    );

    let (pages, resources) = drain_guidance_packet(&server).await;
    let packet: AgentGuidancePacket = serde_json::from_value(pages[0].clone()).unwrap();
    assert_eq!(packet.contract_version, 2);
    assert_eq!(
        resources.len(),
        1 + welcome.required_guidance_card_ids.len()
            + welcome.capability_snapshot.must_read_agent_skill_ids.len()
    );
    assert_eq!(packet.manifest.len(), resources.len());
    for entry in &packet.manifest {
        let key = entry["key"].as_str().unwrap();
        assert_eq!(
            entry["sha256"],
            super::guidance_delivery::resource_digest(&resources[key]),
            "{key}"
        );
    }
    assert!(packet.authoritative_guidance_available);
    assert_eq!(
        server.guidance_state.snapshot().unwrap().phase,
        GuidancePhase::Discover
    );

    let preflight: serde_json::Value = server
        .agent_guidance_preflight_tool(Parameters(GuidancePreflightRequest {
            proposed_tool: "mcp__talos3d__create_box".to_string(),
            proposed_input: serde_json::json!({}),
            client_session_id: Some("cold-test".to_string()),
            turn_id: Some("turn-1".to_string()),
        }))
        .await
        .expect("preflight projection should return hook JSON")
        .into_typed()
        .expect("preflight hook JSON should deserialize");
    assert_eq!(
        preflight
            .pointer("/hookSpecificOutput/permissionDecision")
            .and_then(serde_json::Value::as_str),
        Some("deny")
    );

    let denied = server
        .call_without_peer("create_box", serde_json::json!({}))
        .await
        .expect_err("browser dispatch must enforce the same guidance barrier as HTTP");
    assert!(
        denied.message.contains("guidance")
            || denied
                .data
                .as_ref()
                .is_some_and(|data| data.to_string().contains("GuidanceBlock"))
    );
    drop(server);
    worker_handle.await.expect("worker should stop cleanly");
}

// -----------------------------------------------------------------------
// PP51 — Definition / Occurrence tests
// -----------------------------------------------------------------------

#[cfg(feature = "model-api")]
fn make_rect_extrusion_request() -> serde_json::Value {
    json!({
        "name": "TestWall",
        "definition_kind": "Solid",
        "width_param": "width",
        "depth_param": "depth",
        "height_param": "height",
        "parameters": [
            { "name": "width",  "param_type": "Numeric", "default_value": 4.0, "override_policy": "Overridable" },
            { "name": "depth",  "param_type": "Numeric", "default_value": 0.3, "override_policy": "Overridable" },
            { "name": "height", "param_type": "Numeric", "default_value": 3.0, "override_policy": "Overridable" }
        ]
    })
}

#[cfg(feature = "model-api")]
fn make_compound_window_request(child_definition_id: &str) -> serde_json::Value {
    json!({
        "name": "CompoundWindow",
        "definition_kind": "Solid",
        "evaluators": [],
        "parameters": [
            { "name": "overall_width", "param_type": "Numeric", "default_value": 1.2, "override_policy": "Overridable", "metadata": { "unit": "m" } },
            { "name": "overall_height", "param_type": "Numeric", "default_value": 1.4, "override_policy": "Overridable", "metadata": { "unit": "m" } },
            { "name": "wall_thickness", "param_type": "Numeric", "default_value": 0.2, "override_policy": "Overridable", "metadata": { "unit": "m" } },
            { "name": "finish_color", "param_type": "StringVal", "default_value": "white", "override_policy": "Overridable" }
        ],
        "void_declaration": {
            "shape": { "kind": "rectangular", "width_param": "overall_width", "height_param": "overall_height" },
            "placement": { "translation": [0.0, 0.0, 0.0], "yaw_radians": 0.0 },
            "exchange_role": "Opening"
        },
        "compound": {
            "anchors": [
                { "id": "opening.exterior_face", "kind": "host_exterior_face" },
                { "id": "opening.interior_face", "kind": "host_interior_face" }
            ],
            "derived_parameters": [
                {
                    "name": "clear_width",
                    "param_type": "Numeric",
                    "expr": { "kind": "param_ref", "path": "overall_width" },
                    "dependencies": ["overall_width"],
                    "metadata": { "unit": "m", "mutability": "Derived" }
                }
            ],
            "constraints": [
                {
                    "id": "width_positive",
                    "expr": {
                        "kind": "gt",
                        "left": { "kind": "param_ref", "path": "overall_width" },
                        "right": { "kind": "literal", "value": 0.5 }
                    },
                    "dependencies": ["overall_width"],
                    "severity": "Error",
                    "message": "Window width must stay positive"
                }
            ],
            "child_slots": [
                {
                    "slot_id": "frame",
                    "role": "frame",
                    "definition_id": child_definition_id,
                    "parameter_bindings": [
                        { "target_param": "width", "expr": { "kind": "param_ref", "path": "overall_width" } },
                        { "target_param": "depth", "expr": { "kind": "literal", "value": 0.14 } },
                        { "target_param": "height", "expr": { "kind": "param_ref", "path": "overall_height" } }
                    ],
                    "transform_binding": {
                        "translation": [
                            { "kind": "literal", "value": 0.0 },
                            { "kind": "literal", "value": 0.0 },
                            { "kind": "literal", "value": 0.0 }
                        ]
                    }
                }
            ]
        },
        "domain_data": {
            "architectural": {
                "void_declaration": { "kind": "opening", "parameters": { "host": "wall" } }
            }
        }
    })
}

#[cfg(feature = "model-api")]
fn make_locked_member_request() -> serde_json::Value {
    json!({
        "name": "LockedMember",
        "definition_kind": "Solid",
        "width_param": "width",
        "depth_param": "depth",
        "height_param": "height",
        "parameters": [
            { "name": "width",  "param_type": "Numeric", "default_value": 0.2, "override_policy": "Locked" },
            { "name": "depth",  "param_type": "Numeric", "default_value": 0.1, "override_policy": "Locked" },
            { "name": "height", "param_type": "Numeric", "default_value": 0.5, "override_policy": "Locked" }
        ]
    })
}

#[cfg(feature = "model-api")]
fn make_definition_variant_request(base_definition_id: &str) -> serde_json::Value {
    json!({
        "name": "TestWall Greyline",
        "base_definition_id": base_definition_id,
        "parameters": [
            { "name": "height", "param_type": "Numeric", "default_value": 4.5, "override_policy": "Locked" },
            { "name": "finish_color", "param_type": "StringVal", "default_value": "greyline", "override_policy": "Locked" }
        ],
        "domain_data": {
            "catalog": {
                "finish": "greyline"
            }
        }
    })
}

#[cfg(feature = "model-api")]
#[test]
fn definition_create_and_list_round_trip() {
    let mut world = init_model_api_test_world();

    assert!(handle_list_definitions(&world).is_empty());

    let entry = handle_create_definition(&mut world, make_rect_extrusion_request())
        .expect("create definition should succeed");

    assert_eq!(entry.name, "TestWall");
    assert_eq!(entry.definition_kind, "Solid");
    assert_eq!(entry.definition_version, 1);
    assert_eq!(entry.parameter_names, vec!["width", "depth", "height"]);

    let all = handle_list_definitions(&world);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].definition_id, entry.definition_id);
}

#[cfg(feature = "model-api")]
#[test]
fn definition_get_returns_full_definition() {
    let mut world = init_model_api_test_world();

    let created = handle_create_definition(&mut world, make_rect_extrusion_request())
        .expect("create definition should succeed");

    let fetched = handle_get_definition(&world, created.definition_id.clone())
        .expect("get definition should succeed");

    assert_eq!(fetched.definition_id, created.definition_id);
    assert_eq!(fetched.name, "TestWall");
    assert_eq!(
        fetched.full["interface"]["parameters"][0]["name"],
        json!("width")
    );
    assert_eq!(
        fetched.effective_full["interface"]["parameters"][0]["name"],
        json!("width")
    );
    assert_eq!(fetched.full["body"]["schema_version"], json!(1));
    assert!(fetched.full.get("evaluators").is_none());
    assert!(fetched.full.get("representations").is_none());
    assert!(fetched.full.get("compound").is_none());
}

#[cfg(feature = "model-api")]
#[test]
fn definition_create_and_update_accept_one_canonical_body_authority() {
    let mut world = init_model_api_test_world();
    let mut request = make_rect_extrusion_request();
    let object = request.as_object_mut().unwrap();
    object.remove("width_param");
    object.remove("depth_param");
    object.remove("height_param");
    request["body"] = json!({
        "schema_version": 1,
        "evaluators": [{
            "RectangularExtrusion": {
                "width_param": "width",
                "depth_param": "depth",
                "height_param": "height"
            }
        }]
    });

    let created = handle_create_definition(&mut world, request)
        .expect("canonical body create should succeed");
    assert_eq!(created.full["body"]["schema_version"], json!(1));
    assert!(created.full.get("evaluators").is_none());

    let updated = handle_update_definition(
        &mut world,
        json!({
            "definition_id": created.definition_id.clone(),
            "body": {
                "schema_version": 1,
                "evaluators": created.full["body"]["evaluators"].clone(),
                "representations": [{"kind": "Reference", "role": "Axis"}]
            }
        }),
    )
    .expect("canonical body update should succeed");
    assert_eq!(
        updated.full["body"]["representations"][0]["role"],
        json!("Axis")
    );

    let error = handle_update_definition(
        &mut world,
        json!({
            "definition_id": updated.definition_id,
            "body": {"schema_version": 1},
            "compound": null
        }),
    )
    .unwrap_err();
    assert!(error.contains("both canonical 'body' and legacy"));
}

#[cfg(feature = "model-api")]
#[test]
fn representation_declare_adds_and_replaces_definition_representation() {
    let mut world = init_model_api_test_world();
    let created = handle_create_definition(&mut world, make_rect_extrusion_request())
        .expect("create definition should succeed");

    let updated = handle_representation_declare(
        &mut world,
        RepresentationDeclareRequest {
            definition_id: created.definition_id.clone(),
            kind: "Annotation".into(),
            role: Some("Annotation".into()),
            lod: Some("Detailed".into()),
            update_policy: Some("OnDemand".into()),
        },
    )
    .expect("representation declaration should succeed");

    assert_eq!(updated.definition_version, created.definition_version + 1);
    let representations = updated.full["body"]["representations"].as_array().unwrap();
    assert!(representations.iter().any(|representation| {
        representation["kind"] == json!("Annotation")
            && representation["role"] == json!("Annotation")
            && representation["lod"] == json!("Detailed")
            && representation["update_policy"] == json!("OnDemand")
    }));

    let replaced = handle_representation_declare(
        &mut world,
        RepresentationDeclareRequest {
            definition_id: created.definition_id.clone(),
            kind: "annotation".into(),
            role: Some("annotation".into()),
            lod: Some("Fabrication".into()),
            update_policy: Some("Frozen".into()),
        },
    )
    .expect("representation replacement should succeed");
    let annotation_reps: Vec<_> = replaced.full["body"]["representations"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|representation| representation["kind"] == json!("Annotation"))
        .collect();
    assert_eq!(annotation_reps.len(), 1);
    assert_eq!(annotation_reps[0]["lod"], json!("Fabrication"));
    assert_eq!(annotation_reps[0]["update_policy"], json!("Frozen"));
}

#[cfg(feature = "model-api")]
#[test]
fn representation_set_lod_and_policy_update_existing_declaration() {
    let mut world = init_model_api_test_world();
    let created = handle_create_definition(
            &mut world,
            json!({
                "name": "RepresentedWall",
                "definition_kind": "Solid",
                "representations": [
                    { "kind": "PrimaryGeometry", "role": "Body" },
                    { "kind": "Reference", "role": "Axis", "lod": "Conceptual", "update_policy": "OnDemand" }
                ]
            }),
        )
        .expect("create definition should succeed");

    let with_lod = handle_representation_set_lod(
        &mut world,
        RepresentationSetLodRequest {
            definition_id: created.definition_id.clone(),
            kind: "Reference".into(),
            role: None,
            lod: "Fabrication".into(),
        },
    )
    .expect("lod update should succeed");
    let axis = with_lod.full["body"]["representations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|representation| representation["role"] == json!("Axis"))
        .unwrap();
    assert_eq!(axis["lod"], json!("Fabrication"));

    let with_policy = handle_representation_set_update_policy(
        &mut world,
        RepresentationSetUpdatePolicyRequest {
            definition_id: created.definition_id.clone(),
            kind: "reference".into(),
            role: Some("axis".into()),
            update_policy: "Frozen".into(),
        },
    )
    .expect("policy update should succeed");
    let axis = with_policy.full["body"]["representations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|representation| representation["role"] == json!("Axis"))
        .unwrap();
    assert_eq!(axis["update_policy"], json!("Frozen"));
}

#[cfg(feature = "model-api")]
#[test]
fn representation_tools_report_missing_or_ambiguous_targets() {
    let mut world = init_model_api_test_world();
    let created = handle_create_definition(
        &mut world,
        json!({
            "name": "AmbiguousBody",
            "definition_kind": "Solid",
            "representations": [
                { "kind": "PrimaryGeometry", "role": "Body" },
                { "kind": "PrimaryGeometry", "role": "Axis" }
            ]
        }),
    )
    .expect("create definition should succeed");

    let err = handle_representation_set_lod(
        &mut world,
        RepresentationSetLodRequest {
            definition_id: created.definition_id.clone(),
            kind: "PrimaryGeometry".into(),
            role: None,
            lod: "Detailed".into(),
        },
    )
    .unwrap_err();
    assert!(err.contains("provide role"));

    let err = handle_representation_set_update_policy(
        &mut world,
        RepresentationSetUpdatePolicyRequest {
            definition_id: "missing".into(),
            kind: "PrimaryGeometry".into(),
            role: Some("Body".into()),
            update_policy: "Always".into(),
        },
    )
    .unwrap_err();
    assert!(err.contains("not found"));
}

#[cfg(feature = "model-api")]
#[test]
fn definition_variants_inherit_effective_shape_and_parameters() {
    let mut world = init_model_api_test_world();

    let base = handle_create_definition(&mut world, make_rect_extrusion_request())
        .expect("base definition should be created");
    let variant = handle_create_definition(
        &mut world,
        make_definition_variant_request(&base.definition_id),
    )
    .expect("variant definition should be created");

    assert_eq!(
        variant.full["base_definition_id"],
        json!(base.definition_id.clone())
    );
    assert_eq!(
        variant.effective_full["interface"]["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .map(|parameter| parameter["name"].as_str().unwrap_or_default())
            .collect::<Vec<_>>(),
        vec!["width", "depth", "height", "finish_color"]
    );
    assert_eq!(
        variant.effective_full["interface"]["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|parameter| parameter["name"] == json!("height"))
            .unwrap()["default_value"],
        json!(4.5)
    );

    let occurrence_id = handle_place_occurrence(
        &mut world,
        json!({ "definition_id": variant.definition_id, "label": "VariantWall" }),
    )
    .expect("variant occurrence should be placed");
    let resolved =
        handle_resolve_occurrence(&world, occurrence_id).expect("variant should resolve");
    assert_eq!(resolved["height"]["value"], json!(4.5));
    assert_eq!(resolved["finish_color"]["value"], json!("greyline"));
}

#[cfg(feature = "model-api")]
#[test]
fn definition_draft_lifecycle_creates_patches_validates_and_publishes() {
    let mut world = init_model_api_test_world();

    let draft = handle_create_definition_draft(&mut world, make_rect_extrusion_request())
        .expect("draft should be created");
    assert!(draft.dirty);

    let patched = handle_patch_definition_draft(
        &mut world,
        json!({
            "draft_id": draft.draft_id,
            "patches": [
                { "op": "set_name", "name": "DraftWall" },
                { "op": "set_parameter_default", "name": "height", "default_value": 4.25 }
            ]
        }),
    )
    .expect("draft should be patched");
    assert_eq!(patched.name, "DraftWall");
    assert_eq!(
        patched.effective_full["interface"]["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|parameter| parameter["name"] == json!("height"))
            .unwrap()["default_value"],
        json!(4.25)
    );

    let validation = handle_validate_definition(&world, json!({ "draft_id": patched.draft_id }))
        .expect("draft validation should succeed");
    assert!(validation.ok);

    let published = handle_publish_definition_draft(&mut world, patched.draft_id.clone())
        .expect("draft should publish");
    assert_eq!(published.name, "DraftWall");
    assert_eq!(
        published.effective_full["interface"]["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|parameter| parameter["name"] == json!("height"))
            .unwrap()["default_value"],
        json!(4.25)
    );
}

#[cfg(feature = "model-api")]
#[test]
fn definition_parameter_units_migrate_and_expose_typed_metadata() {
    let mut world = init_model_api_test_world();
    let mut request = make_rect_extrusion_request();
    request["parameters"][0]["metadata"] = json!({ "unit": "metres" });
    request["parameters"][1]["metadata"] =
        json!({ "unit": { "dimension": "length", "unit": "cm" } });

    let created = handle_create_definition(&mut world, request)
        .expect("legacy and typed parameter units should be accepted");
    let parameters = created.full["interface"]["parameters"].as_array().unwrap();
    assert_eq!(
        parameters[0]["metadata"]["unit"],
        json!({"dimension": "length", "unit": "m"})
    );
    assert_eq!(
        parameters[1]["metadata"]["unit"],
        json!({"dimension": "length", "unit": "cm"})
    );
}

#[cfg(feature = "model-api")]
#[test]
fn definition_parameter_unknown_unit_is_preserved_but_fails_validation() {
    let mut world = init_model_api_test_world();
    let request = json!({
        "name": "UnknownUnitDefinition",
        "definition_kind": "Solid",
        "parameters": [{
            "name": "width",
            "param_type": "Numeric",
            "default_value": 1.0,
            "override_policy": "Overridable",
            "metadata": { "unit": "furlong" }
        }]
    });

    let error = handle_create_definition(&mut world, request)
        .expect_err("unknown geometry-driving units must fail Definition validation");
    assert!(error.contains("unknown legacy unit 'furlong'"));
}

#[cfg(feature = "model-api")]
#[test]
fn definition_draft_patch_sets_core_material_assignment_and_warns_for_legacy() {
    let mut world = init_model_api_test_world();

    let draft = handle_create_definition_draft(&mut world, make_rect_extrusion_request())
        .expect("draft should be created");
    let assignment = MaterialAssignment::new("oak_finish");
    let assignment_json = serde_json::to_value(&assignment).expect("assignment serializes");

    let patched = handle_patch_definition_draft(
        &mut world,
        json!({
            "draft_id": draft.draft_id,
            "patch": {
                "op": "set_material_assignment",
                "assignment": assignment_json
            }
        }),
    )
    .expect("typed material patch should apply");

    assert_eq!(patched.full["material_assignment"], assignment_json);
    assert!(patched.warnings.is_empty());
    assert!(
        patched.full["domain_data"]
            .get("architectural")
            .and_then(|a| a.get("material_assignment"))
            .is_none(),
        "typed material patch should not write legacy architecture domain_data"
    );

    let cleared = handle_patch_definition_draft(
        &mut world,
        json!({
            "draft_id": patched.draft_id,
            "patch": { "op": "remove_material_assignment" }
        }),
    )
    .expect("remove material patch should apply");
    assert!(cleared.full.get("material_assignment").is_none());

    let legacy = handle_patch_definition_draft(
        &mut world,
        json!({
            "draft_id": cleared.draft_id,
            "patch": {
                "op": "set_domain_data_material",
                "material_id": "builtin.glass.blue_tint_glazing_80"
            }
        }),
    )
    .expect("legacy material patch remains accepted for one release cycle");
    assert_eq!(legacy.warnings.len(), 1);
    assert!(legacy.warnings[0].contains("SetDomainDataMaterial is deprecated"));
}

#[cfg(feature = "model-api")]
#[test]
fn derived_definition_draft_can_be_compiled_and_explained() {
    let mut world = init_model_api_test_world();

    let base = handle_create_definition(&mut world, make_rect_extrusion_request())
        .expect("base definition should be created");
    let draft = handle_derive_definition_draft(
        &mut world,
        json!({
            "definition_id": base.definition_id,
            "name": "DerivedWall"
        }),
    )
    .expect("derived draft should be created");

    handle_patch_definition_draft(
        &mut world,
        json!({
            "draft_id": draft.draft_id,
            "patch": { "op": "set_parameter_default", "name": "height", "default_value": 5.0 }
        }),
    )
    .expect("derived draft should accept inherited parameter overrides");

    let compile = handle_compile_definition(&world, json!({ "draft_id": draft.draft_id }))
        .expect("compile should succeed");
    assert!(compile.nodes.iter().any(|node| node == "param:height"));

    let explain = handle_explain_definition(&world, json!({ "draft_id": draft.draft_id }))
        .expect("explain should succeed");
    assert_eq!(
        explain.effective_full["interface"]["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|parameter| parameter["name"] == json!("height"))
            .unwrap()["default_value"],
        json!(5.0)
    );
    assert!(explain
        .local_parameter_names
        .iter()
        .any(|name| name == "height"));
    assert!(explain
        .inherited_parameter_names
        .iter()
        .any(|name| name == "width"));
}

#[cfg(feature = "model-api")]
#[test]
fn compound_definition_round_trips_with_domain_data() {
    let mut world = init_model_api_test_world();

    let child = handle_create_definition(&mut world, make_rect_extrusion_request())
        .expect("child definition should be created");

    let compound = handle_create_definition(
        &mut world,
        make_compound_window_request(&child.definition_id),
    )
    .expect("compound definition should succeed");

    let fetched = handle_get_definition(&world, compound.definition_id.clone())
        .expect("compound definition should be retrievable");

    assert_eq!(
        fetched.full["body"]["compound"]["child_slots"][0]["role"],
        json!("frame")
    );
    assert_eq!(
        fetched.full["domain_data"]["architectural"]["void_declaration"]["kind"],
        json!("opening")
    );
}

#[cfg(feature = "model-api")]
#[test]
fn compound_occurrence_generates_child_slot_geometry() {
    use crate::plugins::modeling::{
        occurrence::GeneratedOccurrencePart, profile::ProfileExtrusion,
    };

    let mut world = init_model_api_test_world();

    let child = handle_create_definition(&mut world, make_locked_member_request())
        .expect("locked child definition should be created");
    let compound = handle_create_definition(
        &mut world,
        make_compound_window_request(&child.definition_id),
    )
    .expect("compound definition should be created");

    let occurrence_id = handle_place_occurrence(
        &mut world,
        json!({
            "definition_id": compound.definition_id,
            "overrides": {
                "overall_width": 1.8,
                "overall_height": 1.6
            }
        }),
    )
    .expect("compound occurrence should be placed");

    let owner = ElementId(occurrence_id);
    let generated_parts: Vec<(GeneratedOccurrencePart, ProfileExtrusion)> = world
        .query::<(&GeneratedOccurrencePart, &ProfileExtrusion)>()
        .iter(&world)
        .map(|(generated, extrusion)| (generated.clone(), extrusion.clone()))
        .collect();

    assert_eq!(generated_parts.len(), 1);
    assert_eq!(generated_parts[0].0.owner, owner);
    assert_eq!(generated_parts[0].0.slot_path, "frame");
    let (min, max) = generated_parts[0].1.profile.bounds_2d();
    assert_eq!(max.x - min.x, 1.8);
    assert_eq!(max.y - min.y, 0.14);
    assert_eq!(generated_parts[0].1.height, 1.6);
}

#[cfg(feature = "model-api")]
#[test]
fn collection_slot_linear_expands_with_indexed_slot_paths() {
    use crate::plugins::modeling::{
        occurrence::GeneratedOccurrencePart, profile::ProfileExtrusion,
    };

    let mut world = init_model_api_test_world();

    let child = handle_create_definition(&mut world, make_locked_member_request())
        .expect("locked child definition should be created");
    let mut request = make_compound_window_request(&child.definition_id);
    let slot = &mut request["compound"]["child_slots"][0];
    slot["slot_id"] = json!("muntin");
    slot["multiplicity"] = json!({
        "Collection": {
            "layout": {
                "Linear": {
                    "axis": "x",
                    "spacing": {
                        "kind": "div",
                        "left": { "kind": "param_ref", "path": "overall_width" },
                        "right": { "kind": "literal", "value": 6.0 }
                    },
                    "origin": {
                        "translation": [
                            {
                                "kind": "mul",
                                "left": { "kind": "param_ref", "path": "overall_width" },
                                "right": { "kind": "literal", "value": -0.5 }
                            },
                            { "kind": "literal", "value": 0.0 },
                            { "kind": "literal", "value": 0.0 }
                        ]
                    }
                }
            },
            "count": { "Fixed": 5 }
        }
    });
    let compound = handle_create_definition(&mut world, request)
        .expect("compound definition should be created");

    let occurrence_id = handle_place_occurrence(
        &mut world,
        json!({
            "definition_id": compound.definition_id,
            "overrides": {
                "overall_width": 1.8,
                "overall_height": 1.6
            }
        }),
    )
    .expect("compound occurrence should be placed");

    let mut generated_parts: Vec<(GeneratedOccurrencePart, ProfileExtrusion)> = world
        .query::<(&GeneratedOccurrencePart, &ProfileExtrusion)>()
        .iter(&world)
        .map(|(generated, extrusion)| (generated.clone(), extrusion.clone()))
        .collect();
    generated_parts.sort_by(|left, right| left.0.slot_path.cmp(&right.0.slot_path));

    assert_eq!(generated_parts.len(), 5);
    assert_eq!(
        generated_parts
            .iter()
            .map(|(generated, _)| generated.slot_path.as_str())
            .collect::<Vec<_>>(),
        vec![
            "muntin[0]",
            "muntin[1]",
            "muntin[2]",
            "muntin[3]",
            "muntin[4]"
        ]
    );
    assert_eq!(generated_parts[0].0.owner, ElementId(occurrence_id));
    let centers = generated_parts
        .iter()
        .map(|(_, extrusion)| (extrusion.centre.x * 10.0).round() / 10.0)
        .collect::<Vec<_>>();
    assert_eq!(centers, vec![-0.6, -0.3, 0.0, 0.3, 0.6]);

    let explanation =
        handle_explain_occurrence(&world, occurrence_id).expect("explain should succeed");
    assert_eq!(explanation.generated_parts.len(), 5);
    assert_eq!(explanation.generated_parts[0].slot_path, "muntin[0]");
}

#[cfg(feature = "model-api")]
#[test]
fn collection_slot_grid_expands_deterministically() {
    use crate::plugins::modeling::{
        occurrence::GeneratedOccurrencePart, profile::ProfileExtrusion,
    };

    let mut world = init_model_api_test_world();

    let child = handle_create_definition(&mut world, make_locked_member_request())
        .expect("locked child definition should be created");
    let mut request = make_compound_window_request(&child.definition_id);
    let slot = &mut request["compound"]["child_slots"][0];
    slot["slot_id"] = json!("lite");
    slot["multiplicity"] = json!({
        "Collection": {
            "layout": {
                "Grid": {
                    "axis_u": "x",
                    "count_u": { "kind": "literal", "value": 3.0 },
                    "spacing_u": { "kind": "literal", "value": 0.25 },
                    "axis_v": "y",
                    "count_v": { "kind": "literal", "value": 2.0 },
                    "spacing_v": { "kind": "literal", "value": 0.4 },
                    "origin": {
                        "translation": [
                            { "kind": "literal", "value": -0.5 },
                            { "kind": "literal", "value": -0.6 },
                            { "kind": "literal", "value": 0.0 }
                        ]
                    }
                }
            },
            "count": { "Fixed": 6 }
        }
    });
    let compound = handle_create_definition(&mut world, request)
        .expect("compound definition should be created");

    handle_place_occurrence(
        &mut world,
        json!({ "definition_id": compound.definition_id }),
    )
    .expect("grid compound occurrence should be placed");

    let mut generated_parts: Vec<(GeneratedOccurrencePart, ProfileExtrusion)> = world
        .query::<(&GeneratedOccurrencePart, &ProfileExtrusion)>()
        .iter(&world)
        .map(|(generated, extrusion)| (generated.clone(), extrusion.clone()))
        .collect();
    generated_parts.sort_by(|left, right| left.0.slot_path.cmp(&right.0.slot_path));
    assert_eq!(
        generated_parts
            .iter()
            .map(|(generated, _)| generated.slot_path.as_str())
            .collect::<Vec<_>>(),
        vec!["lite[0]", "lite[1]", "lite[2]", "lite[3]", "lite[4]", "lite[5]"]
    );
    assert!((generated_parts[0].1.centre.x - -0.25).abs() < 0.0001);
    assert!((generated_parts[0].1.centre.y - -0.2).abs() < 0.0001);
    assert!((generated_parts[5].1.centre.x - 0.25).abs() < 0.0001);
    assert!((generated_parts[5].1.centre.y - 0.2).abs() < 0.0001);
}

#[cfg(feature = "model-api")]
#[test]
fn collection_slot_by_spacing_and_lite_pattern_expand_deterministically() {
    use crate::plugins::modeling::{
        occurrence::GeneratedOccurrencePart, profile::ProfileExtrusion,
    };

    let mut world = init_model_api_test_world();

    let child = handle_create_definition(&mut world, make_locked_member_request())
        .expect("locked child definition should be created");

    let mut by_spacing_request = make_compound_window_request(&child.definition_id);
    let slot = &mut by_spacing_request["compound"]["child_slots"][0];
    slot["slot_id"] = json!("truss");
    slot["multiplicity"] = json!({
        "Collection": {
            "layout": {
                "BySpacingFromHost": {
                    "host_param": { "side": "Host", "name": "wall_thickness" },
                    "axis": "z"
                }
            },
            "count": { "Fixed": 3 }
        }
    });
    let by_spacing = handle_create_definition(&mut world, by_spacing_request)
        .expect("by-spacing compound definition should be created");
    handle_place_occurrence(
        &mut world,
        json!({
            "definition_id": by_spacing.definition_id,
            "overrides": { "wall_thickness": 0.2 }
        }),
    )
    .expect("by-spacing occurrence should be placed");

    let mut generated_parts: Vec<(GeneratedOccurrencePart, ProfileExtrusion)> = world
        .query::<(&GeneratedOccurrencePart, &ProfileExtrusion)>()
        .iter(&world)
        .filter(|(generated, _)| generated.slot_path.starts_with("truss"))
        .map(|(generated, extrusion)| (generated.clone(), extrusion.clone()))
        .collect();
    generated_parts.sort_by(|left, right| left.0.slot_path.cmp(&right.0.slot_path));
    assert_eq!(
        generated_parts
            .iter()
            .map(|(generated, _)| generated.slot_path.as_str())
            .collect::<Vec<_>>(),
        vec!["truss[0]", "truss[1]", "truss[2]"]
    );
    let z_centers = generated_parts
        .iter()
        .map(|(_, extrusion)| (extrusion.centre.z * 10.0).round() / 10.0)
        .collect::<Vec<_>>();
    assert_eq!(z_centers, vec![0.2, 0.4, 0.6]);

    let mut lite_request = make_compound_window_request(&child.definition_id);
    let slot = &mut lite_request["compound"]["child_slots"][0];
    slot["slot_id"] = json!("pane");
    slot["multiplicity"] = json!({
        "Collection": {
            "layout": {
                "LitePattern": {
                    "pattern": { "kind": "literal", "value": "3x2" }
                }
            },
            "count": { "Fixed": 6 }
        }
    });
    let lite = handle_create_definition(&mut world, lite_request)
        .expect("lite compound definition should be created");
    handle_place_occurrence(&mut world, json!({ "definition_id": lite.definition_id }))
        .expect("lite occurrence should be placed");

    let mut generated_parts: Vec<(GeneratedOccurrencePart, ProfileExtrusion)> = world
        .query::<(&GeneratedOccurrencePart, &ProfileExtrusion)>()
        .iter(&world)
        .filter(|(generated, _)| generated.slot_path.starts_with("pane"))
        .map(|(generated, extrusion)| (generated.clone(), extrusion.clone()))
        .collect();
    generated_parts.sort_by(|left, right| left.0.slot_path.cmp(&right.0.slot_path));
    assert_eq!(
        generated_parts
            .iter()
            .map(|(generated, _)| generated.slot_path.as_str())
            .collect::<Vec<_>>(),
        vec!["pane[0]", "pane[1]", "pane[2]", "pane[3]", "pane[4]", "pane[5]"]
    );
    assert_eq!(generated_parts[0].1.centre.x, 0.0);
    assert_eq!(generated_parts[0].1.centre.y, 0.0);
    assert_eq!(generated_parts[5].1.centre.x, 2.0);
    assert_eq!(generated_parts[5].1.centre.y, 1.0);
}

#[cfg(feature = "model-api")]
#[test]
fn draft_patch_sets_and_removes_child_slot_multiplicity_summary() {
    let mut world = init_model_api_test_world();

    let child = handle_create_definition(&mut world, make_locked_member_request())
        .expect("locked child definition should be created");
    let draft = handle_create_definition_draft(
        &mut world,
        make_compound_window_request(&child.definition_id),
    )
    .expect("compound draft should be created");

    handle_patch_definition_draft(
        &mut world,
        json!({
            "draft_id": draft.draft_id,
            "patch": {
                "op": "set_child_slot_multiplicity",
                "slot_id": "frame",
                "multiplicity": {
                    "Collection": {
                        "layout": {
                            "BySpacingFromHost": {
                                "host_param": { "side": "Host", "name": "wall_thickness" },
                                "axis": "z"
                            }
                        },
                        "count": { "Fixed": 2 }
                    }
                }
            }
        }),
    )
    .expect("draft should accept multiplicity patch");

    let compile = handle_compile_definition(&world, json!({ "draft_id": draft.draft_id }))
        .expect("compile should succeed");
    assert_eq!(compile.collection_slots.len(), 1);
    assert_eq!(compile.collection_slots[0].slot_id, "frame");

    let explain = handle_explain_definition(&world, json!({ "draft_id": draft.draft_id }))
        .expect("explain should succeed");
    assert_eq!(explain.resolved_collection_slots.len(), 1);
    assert_eq!(
        explain.resolved_collection_slots[0]["slot_id"],
        json!("frame")
    );
    assert_eq!(explain.resolved_collection_slots[0]["count"], json!(2));
    assert_eq!(
        explain.resolved_collection_slots[0]["instances"][0]["slot_path"],
        json!("frame[0]")
    );
    let translation = explain.resolved_collection_slots[0]["instances"][1]["translation"]
        .as_array()
        .expect("translation should be an array");
    assert_eq!(translation[0], json!(0.0));
    assert_eq!(translation[1], json!(0.0));
    assert!((translation[2].as_f64().unwrap() - 0.4).abs() < 0.0001);

    handle_patch_definition_draft(
        &mut world,
        json!({
            "draft_id": draft.draft_id,
            "patch": { "op": "remove_child_slot_multiplicity", "slot_id": "frame" }
        }),
    )
    .expect("draft should remove multiplicity patch");

    let compile = handle_compile_definition(&world, json!({ "draft_id": draft.draft_id }))
        .expect("compile should succeed");
    assert!(compile.collection_slots.is_empty());
}

#[cfg(feature = "model-api")]
#[test]
fn draft_patch_sets_parameter_geometry_affecting() {
    let mut world = init_model_api_test_world();

    let child = handle_create_definition(&mut world, make_locked_member_request())
        .expect("locked child definition should be created");
    let draft = handle_create_definition_draft(
        &mut world,
        make_compound_window_request(&child.definition_id),
    )
    .expect("compound draft should be created");

    let patched = handle_patch_definition_draft(
        &mut world,
        json!({
            "draft_id": draft.draft_id,
            "patch": {
                "op": "set_parameter_geometry_affecting",
                "name": "finish_color",
                "geometry_affecting": false
            }
        }),
    )
    .expect("draft should accept geometry_affecting patch");

    let parameter = patched.full["interface"]["parameters"]
        .as_array()
        .expect("parameters should be an array")
        .iter()
        .find(|parameter| parameter["name"] == json!("finish_color"))
        .expect("finish_color parameter should exist");
    assert_eq!(parameter["geometry_affecting"], json!(false));
}

#[cfg(feature = "model-api")]
#[test]
fn occurrence_explain_reports_generated_parts_and_resolved_values() {
    let mut world = init_model_api_test_world();

    let child = handle_create_definition(&mut world, make_locked_member_request())
        .expect("locked child definition should be created");
    let compound = handle_create_definition(
        &mut world,
        make_compound_window_request(&child.definition_id),
    )
    .expect("compound definition should be created");

    let occurrence_id = handle_place_occurrence(
        &mut world,
        json!({
            "definition_id": compound.definition_id,
            "label": "Window A",
            "overrides": {
                "overall_width": 1.5,
                "overall_height": 1.25,
                "finish_color": "red"
            },
            "domain_data": {
                "architectural": {
                    "host_occurrence": "wall-42"
                }
            }
        }),
    )
    .expect("compound occurrence should be placed");

    let explanation =
        handle_explain_occurrence(&world, occurrence_id).expect("explain should succeed");

    assert_eq!(explanation.label, "Window A");
    assert_eq!(explanation.generated_parts.len(), 1);
    assert_eq!(explanation.generated_parts[0].slot_path, "frame");
    assert_eq!(
        explanation.generated_parts[0].definition_id,
        child.definition_id
    );
    assert_eq!(
        explanation.resolved_parameters["finish_color"]["value"],
        json!("red")
    );
    assert_eq!(explanation.anchors.len(), 2);
    assert_eq!(
        explanation.domain_data["architectural"]["host_occurrence"],
        json!("wall-42")
    );
}

#[cfg(feature = "model-api")]
#[test]
fn definition_update_bumps_version_and_propagates() {
    let mut world = init_model_api_test_world();

    let created = handle_create_definition(&mut world, make_rect_extrusion_request())
        .expect("create definition should succeed");

    let updated = handle_update_definition(
        &mut world,
        json!({
            "definition_id": created.definition_id,
            "name": "RenamedWall"
        }),
    )
    .expect("update definition should succeed");

    assert_eq!(updated.definition_version, 2);
    assert_eq!(updated.name, "RenamedWall");

    // Place an occurrence, then update the definition again — occurrence
    // should be marked dirty (ChangedDefinitions resource updated).
    let occ_id = handle_place_occurrence(
        &mut world,
        json!({ "definition_id": created.definition_id }),
    )
    .expect("place occurrence should succeed");
    let _ = occ_id; // placement succeeded (expect() already asserted this)

    handle_update_definition(
        &mut world,
        json!({
            "definition_id": created.definition_id,
            "name": "FinalWall"
        }),
    )
    .expect("second update should succeed");

    // ChangedDefinitions should have been drained by flush_model_api_write_pipeline
    // (which calls apply_pending_history_commands), but the UpdateDefinition command's
    // apply() calls mark_changed. Since flush runs synchronously we verify
    // the definition version rather than the transient resource.
    let after = handle_get_definition(&world, created.definition_id.clone())
        .expect("get after second update should succeed");
    assert_eq!(after.definition_version, 3);
    assert_eq!(after.name, "FinalWall");
}

#[cfg(feature = "model-api")]
#[test]
fn occurrence_place_and_resolve_returns_provenance() {
    let mut world = init_model_api_test_world();

    let def = handle_create_definition(&mut world, make_rect_extrusion_request())
        .expect("create definition should succeed");

    // Place with no overrides — all values should be DefinitionDefault.
    let occ_id = handle_place_occurrence(
        &mut world,
        json!({ "definition_id": def.definition_id, "label": "Wall1" }),
    )
    .expect("place occurrence should succeed");

    let resolved =
        handle_resolve_occurrence(&world, occ_id).expect("resolve occurrence should succeed");

    assert_eq!(resolved["width"]["value"], json!(4.0));
    assert_eq!(resolved["width"]["provenance"], json!("DefinitionDefault"));
    assert_eq!(resolved["height"]["value"], json!(3.0));
}

#[cfg(feature = "model-api")]
#[test]
fn occurrence_update_overrides_changes_only_the_target() {
    let mut world = init_model_api_test_world();

    let def = handle_create_definition(&mut world, make_rect_extrusion_request())
        .expect("create definition should succeed");

    let occ_a = handle_place_occurrence(
        &mut world,
        json!({ "definition_id": def.definition_id, "label": "WallA" }),
    )
    .expect("place occurrence A should succeed");

    let occ_b = handle_place_occurrence(
        &mut world,
        json!({ "definition_id": def.definition_id, "label": "WallB" }),
    )
    .expect("place occurrence B should succeed");

    // Override height only on A.
    handle_update_occurrence_overrides(&mut world, occ_a, json!({ "height": 5.0 }))
        .expect("update overrides should succeed");

    let resolved_a = handle_resolve_occurrence(&world, occ_a).expect("resolve A should succeed");
    let resolved_b = handle_resolve_occurrence(&world, occ_b).expect("resolve B should succeed");

    // A has an override, B still uses the definition default.
    assert_eq!(resolved_a["height"]["value"], json!(5.0));
    assert_eq!(
        resolved_a["height"]["provenance"],
        json!("OccurrenceOverride")
    );
    assert_eq!(resolved_b["height"]["value"], json!(3.0));
    assert_eq!(
        resolved_b["height"]["provenance"],
        json!("DefinitionDefault")
    );
}

#[cfg(feature = "model-api")]
#[test]
fn occurrence_control_modifiers_are_shared_by_inspector_and_api() {
    use crate::plugins::authored_edit_plan::{
        modifiers::{EditPlanModifiers, OrderedEditModifier},
        requests,
    };
    let mut world = init_model_api_test_world();
    register_model_api_edit_requests(&mut world);
    world.init_resource::<EditPlanModifiers>();
    let definition = handle_create_definition(&mut world, make_rect_extrusion_request()).unwrap();
    let id = handle_place_occurrence(
        &mut world,
        json!({"definition_id": definition.definition_id}),
    )
    .unwrap();
    let dependent = handle_place_occurrence(
        &mut world,
        json!({"definition_id": definition.definition_id}),
    )
    .unwrap();
    let original = capture_entity_snapshot(&world, ElementId(dependent)).unwrap();
    world
        .resource_mut::<EditPlanModifiers>()
        .register(OrderedEditModifier::new(
            "test.dependent",
            0,
            "core.occurrence_parameters",
            move |world, request, draft| {
                assert_eq!(request.payload::<ElementId>(), Some(&ElementId(id)));
                draft.after.push(
                    capture_entity_snapshot(world, ElementId(dependent))
                        .unwrap()
                        .translate_by(Vec3::Y),
                );
            },
        ))
        .unwrap();
    let preview = requests::preview(
        &mut world,
        "core.occurrence_parameters",
        json!({"element_id":id,"overrides":{"height":5.0}}),
    )
    .unwrap();
    assert_eq!(preview.before_snapshots().len(), 2);
    assert_eq!(
        capture_entity_snapshot(&world, ElementId(dependent)).unwrap(),
        original
    );
    handle_update_occurrence_overrides(&mut world, id, json!({"height":5.0})).unwrap();
    for expected in preview.after_snapshots() {
        assert_eq!(
            capture_entity_snapshot(&world, expected.element_id()).unwrap(),
            *expected
        );
    }
    world.resource_mut::<PendingCommandQueue>().queue_undo();
    apply_pending_history_commands(&mut world);
    assert_eq!(
        capture_entity_snapshot(&world, ElementId(dependent)).unwrap(),
        original
    );
    world
        .resource_mut::<EditPlanModifiers>()
        .register(OrderedEditModifier::new(
            "test.refusal",
            100,
            "core.occurrence_parameters",
            |_, _, draft| {
                draft.context.refusals.push("Dependent edit refused".into());
            },
        ))
        .unwrap();
    let revision = world.resource::<History>().revision_token();
    assert!(
        handle_update_occurrence_overrides(&mut world, id, json!({"height":4.0}))
            .unwrap_err()
            .contains("Dependent edit refused")
    );
    assert!(requests::preview(
        &mut world,
        "core.occurrence_parameters",
        json!({"element_id":id,"overrides":{"height":4.0}})
    )
    .is_err());
    assert_eq!(world.resource::<History>().revision_token(), revision);
}

#[cfg(feature = "model-api")]
#[test]
fn occurrence_material_override_tools_set_and_clear_core_slot() {
    let mut world = init_model_api_test_world();
    for id in ["oak_finish", "walnut_finish"] {
        world
            .resource_mut::<crate::plugins::materials::MaterialRegistry>()
            .upsert(MaterialDef {
                id: id.to_string(),
                name: id.to_string(),
                ..Default::default()
            });
    }

    let def = handle_create_definition(&mut world, make_rect_extrusion_request())
        .expect("create definition should succeed");
    let occ_id = handle_place_occurrence(
        &mut world,
        json!({ "definition_id": def.definition_id, "label": "MaterialOverrideWall" }),
    )
    .expect("place occurrence should succeed");

    let assignment = MaterialAssignment::new("oak_finish");
    let updated = handle_set_occurrence_material_override(
        &mut world,
        SetOccurrenceMaterialOverrideRequest {
            element_id: occ_id,
            assignment: assignment.clone(),
        },
    )
    .expect("set occurrence material override should succeed");
    assert_eq!(
        serde_json::from_value::<MaterialAssignment>(
            updated["identity"]["material_override"].clone()
        )
        .expect("override should serialize as a typed assignment"),
        assignment
    );

    let cleared = handle_clear_occurrence_material_override(
        &mut world,
        ClearOccurrenceMaterialOverrideRequest { element_id: occ_id },
    )
    .expect("clear occurrence material override should succeed");
    assert!(cleared["identity"].get("material_override").is_none());
}

#[cfg(feature = "model-api")]
#[test]
fn hosted_occurrence_resize_updates_opening_proxy_and_relation() {
    let mut world = init_model_api_test_world();
    register_hosted_on_relation(&mut world);

    let host_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [4.0, 1.5, 0.0],
            "half_extents": [2.0, 1.5, 0.15]
        }),
    )
    .expect("host should be created");
    let opening_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [4.0, 1.2, 0.0],
            "half_extents": [0.6, 0.8, 0.15]
        }),
    )
    .expect("opening proxy should be created");

    let child = handle_create_definition(&mut world, make_locked_member_request())
        .expect("locked child definition should be created");
    let compound = handle_create_definition(
        &mut world,
        make_compound_window_request(&child.definition_id),
    )
    .expect("compound definition should be created");
    let instantiated = handle_instantiate_hosted_definition(
        &mut world,
        json!({
            "definition_id": compound.definition_id,
            "label": "HostedWindow",
            "hosting": {
                "host_element_id": host_id,
                "opening_element_id": opening_id
            }
        }),
    )
    .expect("hosted occurrence should be instantiated");

    handle_update_occurrence_overrides(
        &mut world,
        instantiated.element_id,
        json!({
            "overall_width": 0.9,
            "overall_height": 1.1
        }),
    )
    .expect("hosted resize should update occurrence and opening");

    let opening_snapshot = capture_entity_snapshot(&world, ElementId(opening_id))
        .expect("opening proxy should still exist");
    let half_extents: [f32; 3] =
        serde_json::from_value(opening_snapshot.to_json()["half_extents"].clone())
            .expect("box half extents should be present");
    assert!((half_extents[0] - 0.45).abs() < 1e-5);
    assert!((half_extents[1] - 0.55).abs() < 1e-5);
    assert!((half_extents[2] - 0.15).abs() < 1e-5);

    let relations = handle_query_relations(
        &world,
        Some(instantiated.element_id),
        Some(host_id),
        Some("hosted_on".to_string()),
    );
    assert_eq!(relations.len(), 1);
    assert!((relations[0].parameters["window_width_m"].as_f64().unwrap() - 0.9).abs() < 1e-5);
    assert!((relations[0].parameters["window_height_m"].as_f64().unwrap() - 1.1).abs() < 1e-5);
}

#[cfg(feature = "model-api")]
#[test]
fn hosted_instantiation_admission_rejects_before_creating_occurrence_or_relation() {
    use std::sync::Arc;

    use crate::plugins::hosting_contracts::{
        HostedInstantiationValidatorDescriptor, HostingValidatorId,
    };

    let mut world = init_model_api_test_world();
    register_hosted_on_relation(&mut world);
    world
        .resource_mut::<CapabilityRegistry>()
        .register_hosted_instantiation_validator(HostedInstantiationValidatorDescriptor {
            id: HostingValidatorId("test.typed-hosted-product".to_string()),
            relation_type: "hosted_on".to_string(),
            validator: Arc::new(|request, _| {
                Err(format!(
                    "Definition '{}' is not an executable hosted product",
                    request.definition_id.0
                ))
            }),
        });

    let host_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [4.0, 1.5, 0.0],
            "half_extents": [2.0, 1.5, 0.15]
        }),
    )
    .expect("host should be created");
    let opening_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [4.0, 1.2, 0.0],
            "half_extents": [0.6, 0.8, 0.15]
        }),
    )
    .expect("opening proxy should be created");
    let definition = handle_create_definition(&mut world, make_rect_extrusion_request())
        .expect("definition should be created");

    let error = handle_instantiate_hosted_definition(
        &mut world,
        json!({
            "definition_id": definition.definition_id,
            "hosting": {
                "host_element_id": host_id,
                "opening_element_id": opening_id
            }
        }),
    )
    .expect_err("capability admission must reject before authoring");

    assert!(error.contains("test.typed-hosted-product"), "{error}");
    assert!(
        error.contains("not an executable hosted product"),
        "{error}"
    );
    let occurrence_count = world
        .query::<&crate::plugins::modeling::occurrence::OccurrenceIdentity>()
        .iter(&world)
        .count();
    assert_eq!(occurrence_count, 0);
    assert!(handle_query_relations(&world, None, None, Some("hosted_on".to_string())).is_empty());
}

#[cfg(feature = "model-api")]
#[test]
fn occurrence_make_unique_copies_definition_tree_and_repoints_only_target() {
    let mut world = init_model_api_test_world();

    let child = handle_create_definition(&mut world, make_locked_member_request())
        .expect("locked child definition should be created");
    let compound = handle_create_definition(
        &mut world,
        make_compound_window_request(&child.definition_id),
    )
    .expect("compound definition should be created");

    let occ_a = handle_place_occurrence(
        &mut world,
        json!({ "definition_id": compound.definition_id, "label": "WindowA" }),
    )
    .expect("occurrence A should be placed");
    let occ_b = handle_place_occurrence(
        &mut world,
        json!({ "definition_id": compound.definition_id, "label": "WindowB" }),
    )
    .expect("occurrence B should be placed");

    let result = handle_make_occurrence_unique(
        &mut world,
        OccurrenceMakeUniqueRequest {
            element_id: occ_a,
            name: Some("WindowA Unique".to_string()),
            copy_dependencies: true,
        },
    )
    .expect("make unique should succeed");

    assert_eq!(result.previous_definition_id, compound.definition_id);
    assert_ne!(result.new_definition_id, compound.definition_id);
    assert_eq!(result.copied_definition_ids.len(), 2);

    let explained_a =
        handle_explain_occurrence(&world, occ_a).expect("A should explain after make unique");
    let explained_b =
        handle_explain_occurrence(&world, occ_b).expect("B should explain after make unique");

    assert_eq!(explained_a.definition_id, result.new_definition_id);
    assert_eq!(explained_b.definition_id, compound.definition_id);
    assert_eq!(explained_a.generated_parts.len(), 1);
    assert_eq!(explained_b.generated_parts.len(), 1);
    assert_ne!(
        explained_a.generated_parts[0].definition_id,
        child.definition_id
    );
    assert_eq!(
        explained_b.generated_parts[0].definition_id,
        child.definition_id
    );

    let copied = handle_get_definition(&world, result.new_definition_id.clone())
        .expect("copied definition should exist");
    assert_eq!(copied.name, "WindowA Unique");
}

#[cfg(feature = "model-api")]
#[test]
fn definition_library_workflow_exports_imports_and_instantiates() {
    let mut source_world = init_model_api_test_world();
    let base_definition =
        handle_create_definition(&mut source_world, make_rect_extrusion_request())
            .expect("base definition should be created");
    let definition = handle_create_definition(
        &mut source_world,
        make_definition_variant_request(&base_definition.definition_id),
    )
    .expect("variant definition should be created");

    let library =
        handle_create_definition_library(&mut source_world, json!({ "name": "Window Library" }))
            .expect("library should be created");
    handle_add_definition_to_library(
        &mut source_world,
        json!({
            "library_id": library.library_id,
            "definition_id": definition.definition_id
        }),
    )
    .expect("definition should be added to library");

    let listed = handle_list_definition_libraries(&source_world);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].definition_count, 2);

    let export_path = temp_json_path("talos3d-definition-library");
    handle_export_definition_library(
        &source_world,
        &library.library_id,
        export_path.to_str().unwrap_or_default(),
    )
    .expect("library should export");

    let mut target_world = init_model_api_test_world();
    let imported = handle_import_definition_library(
        &mut target_world,
        export_path.to_str().unwrap_or_default(),
    )
    .expect("library should import");
    let instantiated = handle_instantiate_definition(
        &mut target_world,
        json!({
            "library_id": imported.library_id,
            "definition_id": definition.definition_id,
            "label": "ImportedWall",
            "overrides": { "width": 4.2 }
        }),
    )
    .expect("definition should instantiate from library");

    assert_ne!(instantiated.definition_id, definition.definition_id);
    assert_eq!(instantiated.imported_definition_ids.len(), 2);
    assert!(instantiated
        .imported_definition_ids
        .contains(&instantiated.definition_id));
    assert!(target_world
        .definitions()
        .get(&crate::plugins::modeling::definition::DefinitionId(
            definition.definition_id.clone()
        ))
        .is_none());

    let resolved = handle_resolve_occurrence(&target_world, instantiated.element_id)
        .expect("instantiated occurrence should resolve");
    assert_eq!(resolved["width"]["value"], json!(4.2));
    assert_eq!(resolved["height"]["value"], json!(4.5));
    assert_eq!(resolved["finish_color"]["value"], json!("greyline"));

    // Actual document capture/load, including inline adoption provenance and geometry.
    let saved = crate::plugins::persistence::capture_project_file_bytes(&mut target_world).unwrap();
    let mut reopened = init_model_api_test_world();
    crate::plugins::persistence::open_project_bytes(&mut reopened, &saved).unwrap();
    let reopened_result = handle_resolve_occurrence(&reopened, instantiated.element_id).unwrap();
    assert_eq!(reopened_result["width"]["value"], json!(4.2));
    assert_eq!(reopened_result["height"]["value"], json!(4.5));
    assert_eq!(
        reopened
            .resource::<crate::plugins::persistence::ProjectExtensions>()
            .0,
        target_world
            .resource::<crate::plugins::persistence::ProjectExtensions>()
            .0
    );
    let _ = fs::remove_file(export_path);
}

#[cfg(feature = "model-api")]
fn register_hosted_on_relation(world: &mut World) {
    use crate::plugins::hosting_contracts::{HostedGeometryPolicies, HostedGeometryPolicy};
    let mut policies = HostedGeometryPolicies::default();
    policies.default_relation_type = Some("hosted_on".into());
    policies.register(HostedGeometryPolicy {
        relation_type: "hosted_on".into(),
        contract_kind: "fixture::host_aperture".into(),
        minimum_remaining_host: 0.05,
        geometry_tolerance: 0.01,
        placement_tolerance: 0.02,
        flush_minimum_axis: Some("y".into()),
        thickness_parameter: Some("wall_thickness".into()),
        position_parameter: Some("position_along_wall".into()),
    });
    world.insert_resource(policies);
    // The real ModelingPlugin installs this factory. Captured edit plans must
    // be able to recapture dependent relations for before-state guards.
    world
        .resource_mut::<CapabilityRegistry>()
        .register_factory(crate::plugins::modeling::assembly::RelationFactory);
    world
        .resource_mut::<CapabilityRegistry>()
        .register_relation_type(crate::capability_registry::RelationTypeDescriptor {
            relation_type: "hosted_on".to_string(),
            label: "Hosted On".to_string(),
            description: "Hosted relation for occurrence placement".to_string(),
            valid_source_types: vec!["occurrence".to_string()],
            valid_target_types: vec!["box".to_string()],
            parameter_schema: json!({}),
            participates_in_dependency_graph: true,
            external_classification: None,
            host_contract_kind: None,
        });
}

#[cfg(feature = "model-api")]
#[test]
fn workspace_definition_library_tools_persist_draft_crud_to_files() {
    let mut world = init_model_api_test_world();
    let temp = tempfile::tempdir().expect("temp workspace should be created");
    fs::create_dir(temp.path().join(".talos3d")).expect("workspace marker should be created");
    let workspace_root = temp.path().to_string_lossy().to_string();

    let created = handle_create_workspace_definition_library(
        &mut world,
        json!({
            "workspace_root": workspace_root,
            "name": "Workspace Drafts"
        }),
    )
    .expect("workspace library should be created");
    assert_eq!(created.scope, "WorkspaceLibrary");
    let source_path = created
        .source_path
        .clone()
        .expect("workspace library should have a source path");
    assert!(std::path::Path::new(&source_path).is_file());

    let listed = handle_list_workspace_definition_libraries(
        &mut world,
        json!({ "start_dir": temp.path().join("nested").to_string_lossy() }),
    )
    .expect("workspace libraries should list from a nested start dir");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].library_id, created.library_id);

    let draft = handle_create_definition_draft(&mut world, make_rect_extrusion_request())
        .expect("draft should be created");
    let imported = handle_import_workspace_definition_draft(
        &mut world,
        json!({
            "library_id": created.library_id,
            "draft_id": draft.draft_id
        }),
    )
    .expect("draft should import into workspace library");
    assert_eq!(imported.definition_count, 1);

    let patched = handle_patch_definition_draft(
        &mut world,
        json!({
            "draft_id": draft.draft_id,
            "patch": { "op": "set_name", "name": "WorkspaceWall" }
        }),
    )
    .expect("draft should patch before update");
    let updated = handle_update_workspace_definition_draft(
        &mut world,
        json!({
            "library_id": created.library_id,
            "draft_id": patched.draft_id
        }),
    )
    .expect("workspace draft should update");
    assert_eq!(updated.definition_count, 1);

    let library_json = std::fs::read_to_string(&source_path).expect("library file should read");
    assert!(library_json.contains("WorkspaceWall"));

    let deleted = handle_delete_workspace_definition_draft(
        &mut world,
        json!({
            "library_id": created.library_id,
            "definition_id": patched.definition_id
        }),
    )
    .expect("workspace draft should delete");
    assert_eq!(deleted.definition_count, 0);

    let library_json = std::fs::read_to_string(&source_path).expect("library file should read");
    assert!(!library_json.contains("WorkspaceWall"));
}

#[cfg(feature = "model-api")]
#[test]
fn hosted_element_ids_accept_lossless_json_encodings_and_reject_lossy_values() {
    for value in [json!(24), json!(24.0), json!("24")] {
        let hosting = json!({ "opening_element_id": value });
        let parsed = parse_hosting_element_id(
            hosting.as_object().expect("hosting fixture is an object"),
            "opening_element_id",
        )
        .expect("lossless element id should parse");
        assert_eq!(parsed, Some(ElementId(24)));
    }

    for value in [
        json!(-1),
        json!(24.5),
        json!(9_007_199_254_740_992.0),
        json!("twenty-four"),
        json!([]),
    ] {
        let hosting = json!({ "opening_element_id": value });
        let error = parse_hosting_element_id(
            hosting.as_object().expect("hosting fixture is an object"),
            "opening_element_id",
        )
        .expect_err("lossy element id must not be silently discarded");
        assert!(error.contains("non-negative integer element id"));
    }
}

#[cfg(feature = "model-api")]
#[test]
fn hosted_definition_instantiation_derives_anchors_and_relation() {
    use crate::plugins::history::PendingCommandQueue;
    use crate::plugins::modeling::void_declaration::{OpeningContext, VoidLink};
    use bevy::prelude::Visibility;

    let mut world = init_model_api_test_world();
    register_hosted_on_relation(&mut world);

    let host_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [4.0, 1.5, 0.0],
            "half_extents": [2.0, 1.5, 0.15]
        }),
    )
    .expect("host should be created");
    let opening_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [4.0, 1.2, 0.0],
            "half_extents": [0.6, 0.8, 0.15]
        }),
    )
    .expect("opening proxy should be created");

    let child = handle_create_definition(&mut world, make_locked_member_request())
        .expect("locked child definition should be created");
    let compound = handle_create_definition(
        &mut world,
        make_compound_window_request(&child.definition_id),
    )
    .expect("compound definition should be created");

    let instantiated = handle_instantiate_hosted_definition(
        &mut world,
        json!({
            "definition_id": compound.definition_id,
            "label": "HostedWindow",
            "hosting": {
                "host_element_id": host_id,
                "opening_element_id": opening_id
            }
        }),
    )
    .expect("hosted occurrence should be instantiated");

    assert_eq!(instantiated.relation_ids.len(), 1);

    let resolved = handle_resolve_occurrence(&world, instantiated.element_id)
        .expect("hosted occurrence should resolve");
    let wall_thickness = resolved["wall_thickness"]["value"]
        .as_f64()
        .expect("wall_thickness should resolve to a number");
    assert!((wall_thickness - 0.3).abs() < 1e-5);

    let explanation = handle_explain_occurrence(&world, instantiated.element_id)
        .expect("hosted occurrence explanation should succeed");
    assert_eq!(explanation.label, "HostedWindow");
    assert_eq!(explanation.hosting["host_element_id"], json!(host_id));
    assert_eq!(explanation.hosting["opening_element_id"], json!(opening_id));
    assert!(explanation.hosting["anchors"]
        .as_array()
        .is_some_and(|anchors| anchors.len() >= 3));

    let relations = handle_query_relations(
        &world,
        Some(instantiated.element_id),
        Some(host_id),
        Some("hosted_on".to_string()),
    );
    assert_eq!(relations.len(), 1);
    assert_eq!(
        relations[0].parameters["opening_element_id"],
        json!(opening_id)
    );

    let details = get_entity_details(&world, ElementId(instantiated.element_id))
        .expect("hosted occurrence details should resolve");
    assert_eq!(details.entity_type, "occurrence");
    assert_eq!(details.label, "HostedWindow");

    let opening_entity = find_entity_by_element_id(&mut world, ElementId(opening_id))
        .expect("opening entity should exist");
    assert_eq!(
        world.get::<OpeningContext>(opening_entity),
        Some(&OpeningContext {
            host: ElementId(host_id),
            filling: Some(ElementId(instantiated.element_id)),
        })
    );
    assert_eq!(
        world.get::<Visibility>(opening_entity),
        Some(&Visibility::Hidden),
        "linked opening proxies are implementation geometry and must not render"
    );
    let user_entities = list_entities(&world);
    assert!(
        user_entities
            .iter()
            .any(|entry| entry.element_id == host_id && entry.entity_type == "box"),
        "the host wall proxy should remain user-facing"
    );
    assert!(
        user_entities.iter().any(|entry| {
            entry.element_id == instantiated.element_id && entry.entity_type == "occurrence"
        }),
        "the filling occurrence should remain user-facing"
    );
    assert!(
        user_entities
            .iter()
            .all(|entry| entry.element_id != opening_id),
        "the opening proxy should be internal after it is linked to the filling"
    );
    let selection_error = handle_set_selection(&mut world, vec![opening_id])
        .expect_err("internal opening proxy should not be selectable");
    assert!(selection_error.contains("internal wall opening proxy"));
    world
        .entity_mut(opening_entity)
        .insert(crate::plugins::selection::SelectionProxy(ElementId(
            instantiated.element_id,
        )));
    assert_eq!(
        handle_set_selection(&mut world, vec![opening_id])
            .expect("a selection proxy should redirect the internal opening to its filling"),
        vec![instantiated.element_id]
    );
    assert_eq!(
        handle_get_selection(&mut world),
        vec![instantiated.element_id],
        "the MCP selection surface must expose the semantic hosted product"
    );
    let transform_error = handle_transform(
        &mut world,
        TransformToolRequest {
            element_ids: vec![opening_id],
            operation: "move".to_string(),
            axis: Some("X".to_string()),
            value: json!(0.25),
            pivot: None,
        },
    )
    .expect_err("internal opening proxy should not be transformable");
    assert!(transform_error.contains("internal wall opening proxy"));
    let filling_entity = find_entity_by_element_id(&mut world, ElementId(instantiated.element_id))
        .expect("filling entity should exist");
    assert_eq!(
        world.get::<VoidLink>(filling_entity),
        Some(&VoidLink {
            opening: ElementId(opening_id),
        })
    );

    world.resource_mut::<PendingCommandQueue>().queue_undo();
    apply_pending_history_commands(&mut world);

    assert!(get_entity_details(&world, ElementId(instantiated.element_id)).is_none());
    assert!(get_entity_details(&world, ElementId(instantiated.relation_ids[0])).is_none());
    assert!(get_entity_details(&world, ElementId(opening_id)).is_some());
    let opening_entity = find_entity_by_element_id(&mut world, ElementId(opening_id))
        .expect("opening entity should remain after undo");
    assert!(world.get::<OpeningContext>(opening_entity).is_none());
    assert_eq!(
        world.get::<Visibility>(opening_entity),
        Some(&Visibility::Visible)
    );
}

#[cfg(feature = "model-api")]
#[test]
fn hosted_opening_proxy_stays_internal_after_project_round_trip() {
    use crate::plugins::modeling::void_declaration::OpeningContext;
    use bevy::prelude::Visibility;

    let mut source_world = init_model_api_test_world();
    register_hosted_on_relation(&mut source_world);

    let host_id = handle_create_entity(
        &mut source_world,
        json!({
            "type": "box",
            "centre": [4.0, 1.5, 0.0],
            "half_extents": [2.0, 1.5, 0.15]
        }),
    )
    .expect("host should be created");
    let opening_id = handle_create_entity(
        &mut source_world,
        json!({
            "type": "box",
            "centre": [4.0, 1.2, 0.0],
            "half_extents": [0.6, 0.8, 0.15]
        }),
    )
    .expect("opening proxy should be created");

    let child = handle_create_definition(&mut source_world, make_locked_member_request())
        .expect("locked child definition should be created");
    let compound = handle_create_definition(
        &mut source_world,
        make_compound_window_request(&child.definition_id),
    )
    .expect("compound definition should be created");
    let instantiated = handle_instantiate_hosted_definition(
        &mut source_world,
        json!({
            "definition_id": compound.definition_id,
            "label": "HostedWindow",
            "hosting": {
                "host_element_id": host_id,
                "opening_element_id": opening_id
            }
        }),
    )
    .expect("hosted occurrence should be instantiated");

    let path = temp_json_path("talos3d-hosted-opening-proxy-roundtrip").with_extension("talos3d");
    handle_save_project(&mut source_world, path.to_str().unwrap_or_default())
        .expect("project should save");

    let mut loaded_world = init_model_api_test_world();
    register_hosted_on_relation(&mut loaded_world);
    handle_load_project(&mut loaded_world, path.to_str().unwrap_or_default())
        .expect("project should load");

    let opening_entity = find_entity_by_element_id(&mut loaded_world, ElementId(opening_id))
        .expect("opening entity should be reloaded for the void relationship");
    assert_eq!(
        loaded_world.get::<OpeningContext>(opening_entity),
        Some(&OpeningContext {
            host: ElementId(host_id),
            filling: Some(ElementId(instantiated.element_id)),
        })
    );
    assert_eq!(
        loaded_world.get::<Visibility>(opening_entity),
        Some(&Visibility::Hidden),
        "persisted opening proxies must remain non-rendering after load"
    );

    let user_entities = list_entities(&loaded_world);
    assert!(
        user_entities
            .iter()
            .all(|entry| entry.element_id != opening_id),
        "persisted opening proxy must remain hidden from user-facing entity lists"
    );
    let selection_error = handle_set_selection(&mut loaded_world, vec![opening_id])
        .expect_err("persisted internal opening proxy should not be selectable");
    assert!(selection_error.contains("internal wall opening proxy"));

    let _ = fs::remove_file(path);
}

#[cfg(feature = "model-api")]
#[test]
fn hosted_definition_instantiation_rejects_perpendicular_opening_proxy() {
    let mut world = init_model_api_test_world();
    register_hosted_on_relation(&mut world);

    let host_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [4.0, 1.5, 0.0],
            "half_extents": [2.0, 1.5, 0.15]
        }),
    )
    .expect("host should be created");
    let perpendicular_opening_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [4.0, 1.2, 0.0],
            "half_extents": [0.6, 0.15, 0.8]
        }),
    )
    .expect("opening proxy should be created");

    let child = handle_create_definition(&mut world, make_locked_member_request())
        .expect("locked child definition should be created");
    let compound = handle_create_definition(
        &mut world,
        make_compound_window_request(&child.definition_id),
    )
    .expect("compound definition should be created");

    let err = handle_instantiate_hosted_definition(
        &mut world,
        json!({
            "definition_id": compound.definition_id,
            "label": "BadHostedWindow",
            "hosting": {
                "host_element_id": host_id,
                "opening_element_id": perpendicular_opening_id
            }
        }),
    )
    .expect_err("perpendicular opening should be rejected");

    assert!(err.contains("Opening Normal Alignment"), "{err}");
    assert!(err.contains("Opening Thickness Containment"), "{err}");
}

#[cfg(feature = "model-api")]
#[test]
fn hosted_definition_instantiation_requires_remaining_wall_around_opening() {
    let mut world = init_model_api_test_world();
    register_hosted_on_relation(&mut world);

    let host_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [4.0, 1.5, 0.0],
            "half_extents": [2.0, 1.5, 0.15]
        }),
    )
    .expect("host should be created");
    let edge_to_edge_opening_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [4.0, 1.5, 0.0],
            "half_extents": [2.0, 1.0, 0.15]
        }),
    )
    .expect("opening proxy should be created");

    let child = handle_create_definition(&mut world, make_locked_member_request())
        .expect("locked child definition should be created");
    let compound = handle_create_definition(
        &mut world,
        make_compound_window_request(&child.definition_id),
    )
    .expect("compound definition should be created");

    let err = handle_instantiate_hosted_definition(
        &mut world,
        json!({
            "definition_id": compound.definition_id,
            "label": "BadHostedWindow",
            "hosting": {
                "host_element_id": host_id,
                "opening_element_id": edge_to_edge_opening_id
            }
        }),
    )
    .expect_err("edge-to-edge opening should be rejected");

    assert!(err.contains("Remaining Host X"), "{err}");
}

#[cfg(feature = "model-api")]
#[test]
fn hosted_definition_instantiation_allows_opening_flush_with_host_bottom() {
    // A door reaches the floor: its opening is flush with the host wall's
    // own bottom edge (sill_height = 0), with normal margin on every other
    // side. This must be accepted — flush-with-bottom is a universal,
    // intentional architectural pattern (doors, floor-to-ceiling openings),
    // not the same "insufficient remaining wall" error as an opening that
    // merely comes too close to an edge by accident. This is deliberately
    // NOT an edge-to-edge case on any other axis: X keeps a healthy 1.05 m
    // margin on both sides, and the Y-axis TOP keeps a full 1.0 m margin —
    // only the Y-axis BOTTOM is flush, so this does not relax the check that
    // `hosted_definition_instantiation_requires_remaining_wall_around_opening`
    // (immediately above) relies on for the edge-to-edge X case.
    let mut world = init_model_api_test_world();
    register_hosted_on_relation(&mut world);

    let host_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [4.0, 1.5, 0.0],
            "half_extents": [2.0, 1.5, 0.15]
        }),
    )
    .expect("host should be created");
    let floor_flush_opening_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [4.0, 1.0, 0.0],
            "half_extents": [0.45, 1.0, 0.15]
        }),
    )
    .expect("opening proxy should be created");

    let child = handle_create_definition(&mut world, make_locked_member_request())
        .expect("locked child definition should be created");
    let compound = handle_create_definition(
        &mut world,
        make_compound_window_request(&child.definition_id),
    )
    .expect("compound definition should be created");

    handle_instantiate_hosted_definition(
        &mut world,
        json!({
            "definition_id": compound.definition_id,
            "label": "FloorFlushDoor",
            "hosting": {
                "host_element_id": host_id,
                "opening_element_id": floor_flush_opening_id
            }
        }),
    )
    .expect("opening flush with the host's bottom edge should be accepted, like a door reaching the floor");
}

#[cfg(feature = "model-api")]
#[test]
fn occurrence_validate_host_fit_uses_capability_geometry_policy() {
    let mut world = init_model_api_test_world();
    register_hosted_on_relation(&mut world);

    let host_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [4.0, 1.5, 0.0],
            "half_extents": [2.0, 1.5, 0.15]
        }),
    )
    .expect("host should be created");
    let opening_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [4.0, 1.2, 0.0],
            "half_extents": [0.6, 0.8, 0.15]
        }),
    )
    .expect("opening proxy should be created");

    let child = handle_create_definition(&mut world, make_locked_member_request())
        .expect("locked child definition should be created");
    let compound = handle_create_definition(
        &mut world,
        make_compound_window_request(&child.definition_id),
    )
    .expect("compound definition should be created");
    let instantiated = handle_instantiate_hosted_definition(
        &mut world,
        json!({
            "definition_id": compound.definition_id,
            "label": "HostedWindow",
            "hosting": {
                "host_element_id": host_id,
                "opening_element_id": opening_id
            }
        }),
    )
    .expect("hosted occurrence should be instantiated");

    let result = handle_occurrence_validate_host_fit(
        &world,
        ValidateHostFitRequest {
            contract_kind: "fixture::host_aperture".to_string(),
            host_element_id: host_id,
            hosted_element_id: instantiated.element_id,
            contract_parameters: json!({
                "opening_element_id": opening_id
            }),
        },
    )
    .expect("fallback validator should run");

    assert_eq!(result.status, HostingValidationStatus::Passed);
    assert!(result
        .checks
        .iter()
        .any(|check| check.id.0 == "opening.normal_alignment"));
}

#[cfg(feature = "model-api")]
#[test]
fn definition_and_occurrence_round_trip_through_project_persistence() {
    let mut source_world = init_model_api_test_world();
    let definition = handle_create_definition(&mut source_world, make_rect_extrusion_request())
        .expect("definition should be created");
    let occurrence_id = handle_place_occurrence(
        &mut source_world,
        json!({
            "definition_id": definition.definition_id,
            "label": "RoundTripWall",
            "overrides": { "height": 4.5 },
            "domain_data": {
                "architectural": { "exchange_identity_map": { "GlobalId": "rt-1" } }
            }
        }),
    )
    .expect("occurrence should be created");

    let path = temp_json_path("talos3d-roundtrip-project").with_extension("talos3d");
    handle_save_project(&mut source_world, path.to_str().unwrap_or_default())
        .expect("project should save");

    let mut loaded_world = init_model_api_test_world();
    handle_load_project(&mut loaded_world, path.to_str().unwrap_or_default())
        .expect("project should load");

    let loaded_definition = handle_get_definition(&loaded_world, definition.definition_id.clone())
        .expect("definition should load");
    assert_eq!(loaded_definition.full["name"], json!("TestWall"));
    assert_eq!(
        loaded_definition.full["interface"]["parameters"],
        handle_get_definition(&source_world, definition.definition_id.clone())
            .expect("source definition should exist")
            .full["interface"]["parameters"]
    );

    let resolved = handle_resolve_occurrence(&loaded_world, occurrence_id)
        .expect("loaded occurrence should resolve");
    assert_eq!(resolved["height"]["value"], json!(4.5));
    assert_eq!(
        resolved["height"]["provenance"],
        json!("OccurrenceOverride")
    );

    let explanation = handle_explain_occurrence(&loaded_world, occurrence_id)
        .expect("loaded occurrence explanation should succeed");
    assert_eq!(explanation.label, "RoundTripWall");
    assert_eq!(
        explanation.domain_data["architectural"]["exchange_identity_map"]["GlobalId"],
        json!("rt-1")
    );

    let _ = fs::remove_file(path);
}

#[cfg(feature = "model-api")]
#[test]
fn primitive_round_trip_through_project_persistence() {
    let mut source_world = init_model_api_test_world();
    let sphere_id = handle_create_entity(
        &mut source_world,
        json!({
            "type": "sphere",
            "centre": [1.5, 2.0, -0.5],
            "radius": 0.75
        }),
    )
    .expect("sphere should be created");

    let path = temp_json_path("talos3d-primitive-roundtrip").with_extension("talos3d");
    handle_save_project(&mut source_world, path.to_str().unwrap_or_default())
        .expect("project should save");

    let mut loaded_world = init_model_api_test_world();
    handle_load_project(&mut loaded_world, path.to_str().unwrap_or_default())
        .expect("project should load");

    let snapshot = get_entity_snapshot(&loaded_world, ElementId(sphere_id))
        .expect("loaded sphere snapshot should exist");
    assert_eq!(snapshot["centre"], json!([1.5, 2.0, -0.5]));
    assert_eq!(snapshot["radius"], json!(0.75));

    let _ = fs::remove_file(path);
}

#[cfg(feature = "model-api")]
#[test]
fn explicit_reload_replaces_transient_state_even_when_the_document_is_marked_clean() {
    use crate::relational::registry::ParametricStore;
    let mut world = init_model_api_test_world();
    handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 0.0, 0.0],
            "half_extents": [1.0, 1.0, 1.0]
        }),
    )
    .expect("box should be created");
    let path = temp_json_path("talos3d-idempotent-load").with_extension("talos3d");
    handle_save_project(&mut world, path.to_str().unwrap_or_default())
        .expect("project should save");

    let transient_id = handle_create_entity(
        &mut world,
        json!({
            "type": "sphere",
            "centre": [3.0, 0.0, 0.0],
            "radius": 0.5
        }),
    )
    .expect("transient marker should be created");
    world.init_resource::<ParametricStore>();
    let instance_id = world
        .resource_mut::<ParametricStore>()
        .instantiate("transient");
    let before_revision = world.resource::<History>().revision_token();
    world.resource_mut::<DocumentState>().dirty = false;

    let opened = handle_load_project(&mut world, path.to_str().unwrap_or_default())
        .expect("explicit same-path load should read the saved document");

    assert_eq!(opened, path.to_string_lossy());
    assert!(
        get_entity_snapshot(&world, ElementId(transient_id)).is_none(),
        "unsaved transient state must not survive an explicit reload"
    );
    assert!(world
        .resource::<ParametricStore>()
        .get(instance_id)
        .is_none());
    assert_ne!(
        world.resource::<History>().revision_token(),
        before_revision
    );
    assert!(!world.resource::<DocumentState>().dirty);

    // Same path and clean state must not conceal a changed/missing file.
    fs::remove_file(&path).expect("fixture should exist");
    let saved_state = list_entities(&world);
    let revision = world.resource::<History>().revision_token();
    assert!(handle_load_project(&mut world, path.to_str().unwrap()).is_err());
    assert_eq!(list_entities(&world), saved_state);
    assert_eq!(world.resource::<History>().revision_token(), revision);

    let _ = fs::remove_file(path);
}

/// A current-version project whose primitive entity record omits the
/// newer `element_id` / `rotation` fields (a legacy-shaped record)
/// still loads: `upgrade_legacy_entity_record` backfills them. Built
/// via the real serializer so it stays correct across format-version
/// bumps (v1 hand-rolled files are intentionally rejected — see
/// `persistence::tests::project_version_one_is_rejected_after_opening_feature_format_bump`).
#[cfg(feature = "model-api")]
#[test]
fn legacy_primitive_record_upgrades_and_loads() {
    // Produce a valid current-version project containing a sphere.
    let mut source_world = init_model_api_test_world();
    handle_create_entity(
        &mut source_world,
        json!({ "type": "sphere", "centre": [0.0, 0.0, 0.0], "radius": 1.25 }),
    )
    .expect("sphere should be created");
    let path = temp_json_path("talos3d-legacy-primitive").with_extension("talos3d");
    handle_save_project(&mut source_world, path.to_str().unwrap_or_default())
        .expect("project should save");

    // Strip the newer per-record fields to simulate a legacy record
    // inside an otherwise current-version file.
    let mut project: Value =
        crate::plugins::project_codec::decode(&fs::read(&path).expect("saved project should read"))
            .expect("saved project should parse");
    for entity in project["entities"].as_array_mut().expect("entities array") {
        if entity["type"] == json!("sphere") {
            let data = entity["data"].as_object_mut().expect("entity data object");
            data.remove("element_id");
            data.remove("rotation");
        }
    }
    fs::write(
        &path,
        serde_json::to_vec_pretty(&project).expect("project should serialize"),
    )
    .expect("project should write");

    let mut world = init_model_api_test_world();
    handle_load_project(&mut world, path.to_str().unwrap_or_default())
        .expect("legacy-shaped record should upgrade and load");

    let entities = list_entities(&world);
    assert!(entities.iter().any(|entity| entity.entity_type == "sphere"));

    let _ = fs::remove_file(path);
}

#[cfg(feature = "model-api")]
#[test]
fn failed_load_does_not_clear_existing_scene() {
    let mut world = init_model_api_test_world();
    let box_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 0.0, 0.0],
            "half_extents": [1.0, 1.0, 1.0]
        }),
    )
    .expect("box should be created");

    // Build a valid current-version project file, then inject an
    // unparseable entity (a scene_light missing its element_id). The
    // load fails during entity parsing — which happens *before*
    // `clear_scene` — so the existing box must survive. Built via the
    // real serializer so the version gate is passed and the test
    // exercises the intended mid-load failure path.
    let path = temp_json_path("talos3d-invalid-load").with_extension("talos3d");
    let mut empty_world = init_model_api_test_world();
    handle_save_project(&mut empty_world, path.to_str().unwrap_or_default())
        .expect("baseline project should save");
    let mut project: Value = crate::plugins::project_codec::decode(
        &fs::read(&path).expect("baseline project should read"),
    )
    .expect("baseline project should parse");
    project["entities"] = json!([{ "type": "scene_light", "data": {} }]);
    fs::write(
        &path,
        serde_json::to_vec_pretty(&project).expect("invalid project should serialize"),
    )
    .expect("invalid project should write");

    let error = handle_load_project(&mut world, path.to_str().unwrap_or_default())
        .expect_err("invalid project should fail to load");
    assert!(
        error.contains("Missing element_id"),
        "expected an entity-parse error, got: {error}"
    );
    assert!(get_entity_snapshot(&world, ElementId(box_id)).is_some());

    let _ = fs::remove_file(path);
}

#[cfg(feature = "model-api")]
#[test]
fn non_geometric_fields_do_not_set_mesh_dirty() {
    use crate::plugins::modeling::occurrence::{OccurrenceClassification, OccurrenceIdentity};

    let mut world = init_model_api_test_world();

    let def = handle_create_definition(&mut world, make_rect_extrusion_request())
        .expect("create definition should succeed");

    let occ_id = handle_place_occurrence(&mut world, json!({ "definition_id": def.definition_id }))
        .expect("place occurrence should succeed");

    let eid = ElementId(occ_id);

    // Manually set mesh_dirty = false to simulate a clean state.
    let entity = {
        let mut q = world.query::<(bevy::prelude::Entity, &ElementId)>();
        q.iter(&world)
            .find_map(|(e, id)| (*id == eid).then_some(e))
            .expect("occurrence entity should exist")
    };
    world
        .entity_mut(entity)
        .insert(OccurrenceClassification::clean());

    // Directly mutate opaque domain data on the component. This must not
    // force a geometry re-evaluation.
    {
        let mut identity = world.get_mut::<OccurrenceIdentity>(entity).unwrap();
        identity.domain_data = json!({
            "architectural": {
                "property_set_map": { "Pset_BuildingCommon": { "IsExternal": true } },
                "exchange_identity_map": { "GlobalId": "abc" }
            }
        });
    }

    // mesh_dirty must remain false.
    let cls = world.get::<OccurrenceClassification>(entity).unwrap();
    assert!(
        !cls.mesh_dirty,
        "modifying domain_data must not set mesh_dirty"
    );
}

#[cfg(feature = "model-api")]
#[test]
fn non_geometry_override_update_marks_material_dirty_without_mesh_dirty() {
    use crate::plugins::modeling::occurrence::OccurrenceClassification;

    let mut world = init_model_api_test_world();
    let mut request = make_rect_extrusion_request();
    request["parameters"].as_array_mut().unwrap().push(json!({
        "name": "finish_color",
        "param_type": "StringVal",
        "default_value": "white",
        "override_policy": "Overridable",
        "geometry_affecting": false
    }));
    let def =
        handle_create_definition(&mut world, request).expect("create definition should succeed");
    let occ_id = handle_place_occurrence(&mut world, json!({ "definition_id": def.definition_id }))
        .expect("place occurrence should succeed");
    let eid = ElementId(occ_id);
    let entity = {
        let mut q = world.query::<(bevy::prelude::Entity, &ElementId)>();
        q.iter(&world)
            .find_map(|(e, id)| (*id == eid).then_some(e))
            .expect("occurrence entity should exist")
    };
    world
        .entity_mut(entity)
        .insert(OccurrenceClassification::clean());

    handle_update_occurrence_overrides(&mut world, occ_id, json!({ "finish_color": "black" }))
        .expect("non-geometry override update should succeed");

    let classification = world
        .get::<OccurrenceClassification>(entity)
        .expect("classification should still exist");
    assert!(!classification.mesh_dirty);
    assert!(classification.material_dirty);
    assert!(!classification.transform_dirty);
}

#[cfg(feature = "model-api")]
#[test]
fn render_settings_round_trip_and_validate() {
    let mut world = init_model_api_test_world();

    let initial = handle_get_render_settings(&world);
    assert_eq!(initial.tonemapping, "agx");
    assert_eq!(initial.edge_display_mode, "shaded");

    let updated = handle_set_render_settings(
        &mut world,
        RenderSettingsUpdateRequest {
            tonemapping: Some("blender_filmic".to_string()),
            exposure_ev100: Some(1.5),
            ssao_enabled: Some(false),
            bloom_enabled: Some(true),
            bloom_intensity: Some(0.42),
            ssr_enabled: Some(true),
            ssr_linear_steps: Some(24),
            wireframe_overlay_enabled: Some(true),
            contour_overlay_enabled: Some(true),
            visible_edge_overlay_enabled: Some(true),
            grid_enabled: Some(false),
            background_rgb: Some([1.0, 1.0, 1.0]),
            xray_enabled: Some(true),
            xray_surface_alpha: Some(0.25),
            ..Default::default()
        },
    )
    .expect("render settings update should succeed");

    assert_eq!(updated.tonemapping, "blender_filmic");
    assert_eq!(updated.exposure_ev100, 1.5);
    assert!(!updated.ssao_enabled);
    assert!(updated.ssr_enabled);
    assert_eq!(updated.ssr_linear_steps, 24);
    assert_eq!(updated.edge_display_mode, "outline");
    assert!(!updated.wireframe_overlay_enabled);
    assert!(!updated.contour_overlay_enabled);
    assert!(updated.visible_edge_overlay_enabled);
    assert!(!updated.grid_enabled);
    assert_eq!(updated.background_rgb, [1.0, 1.0, 1.0]);
    assert!(updated.xray_enabled);
    assert_eq!(updated.xray_surface_alpha, 0.25);
    assert!(!updated.paper_fill_enabled);

    let wireframe = handle_set_render_settings(
        &mut world,
        RenderSettingsUpdateRequest {
            edge_display_mode: Some("wireframe".to_string()),
            ..Default::default()
        },
    )
    .expect("edge display mode should accept wireframe");
    assert_eq!(wireframe.edge_display_mode, "wireframe");
    assert!(wireframe.wireframe_overlay_enabled);
    assert!(!wireframe.visible_edge_overlay_enabled);

    let paper = handle_set_render_settings(
        &mut world,
        RenderSettingsUpdateRequest {
            paper_fill_enabled: Some(true),
            ..Default::default()
        },
    )
    .expect("paper fill should disable xray mode");
    assert!(paper.paper_fill_enabled);
    assert!(!paper.xray_enabled);

    let clamped = handle_set_render_settings(
        &mut world,
        RenderSettingsUpdateRequest {
            xray_enabled: Some(true),
            xray_surface_alpha: Some(2.0),
            ..Default::default()
        },
    )
    .expect("xray alpha should clamp to supported transparency bounds");
    assert!(clamped.xray_enabled);
    assert!(!clamped.paper_fill_enabled);
    assert_eq!(clamped.xray_surface_alpha, 0.95);

    let error = handle_set_render_settings(
        &mut world,
        RenderSettingsUpdateRequest {
            tonemapping: Some("not-a-tonemapper".to_string()),
            ..Default::default()
        },
    )
    .expect_err("invalid tonemapping should fail");
    assert!(error.contains("Unknown tonemapping mode"));
}

#[cfg(all(feature = "model-api", not(feature = "perf-stats")))]
#[test]
fn perf_stats_report_disabled_when_feature_is_not_enabled() {
    let world = init_model_api_test_world();

    let stats = handle_get_perf_stats(&world);

    assert!(!stats.enabled);
    assert_eq!(stats.fps, 0.0);
    assert_eq!(stats.frame_ms, 0.0);
}

#[cfg(feature = "model-api")]
#[test]
fn lighting_round_trip_and_restore_default_rig() {
    let mut world = init_model_api_test_world();

    let created = handle_create_light(
        &mut world,
        CreateLightRequest {
            kind: "spot".to_string(),
            name: Some("Workbench Spot".to_string()),
            enabled: Some(true),
            color: Some([0.7, 0.8, 1.0]),
            intensity: Some(3200.0),
            shadows_enabled: Some(true),
            position: Some([2.0, 3.5, 1.0]),
            yaw_deg: Some(-45.0),
            pitch_deg: Some(-30.0),
            range: Some(14.0),
            radius: Some(0.12),
            inner_angle_deg: Some(12.0),
            outer_angle_deg: Some(24.0),
        },
    )
    .expect("create_light should succeed");

    assert_eq!(created.kind, "spot");
    assert_eq!(created.name, "Workbench Spot");
    assert_eq!(created.position, [2.0, 3.5, 1.0]);

    let listed = handle_list_lights(&world);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].element_id, created.element_id);

    let updated = handle_update_light(
        &mut world,
        UpdateLightRequest {
            element_id: created.element_id,
            name: Some("Workbench Fill".to_string()),
            kind: Some("point".to_string()),
            enabled: Some(false),
            color: Some([1.0, 0.9, 0.75]),
            intensity: Some(1800.0),
            shadows_enabled: Some(false),
            position: Some([1.0, 2.0, 3.0]),
            yaw_deg: Some(0.0),
            pitch_deg: Some(0.0),
            range: Some(10.0),
            radius: Some(0.3),
            inner_angle_deg: Some(8.0),
            outer_angle_deg: Some(18.0),
        },
    )
    .expect("update_light should succeed");

    assert_eq!(updated.name, "Workbench Fill");
    assert_eq!(updated.kind, "point");
    assert!(!updated.enabled);
    assert_eq!(updated.position, [1.0, 2.0, 3.0]);
    assert_eq!(updated.radius, 0.3);

    let ambient = handle_set_ambient_light(
        &mut world,
        AmbientLightUpdateRequest {
            color: Some([0.25, 0.3, 0.4]),
            brightness: Some(18.0),
            affects_lightmapped_meshes: Some(false),
        },
    )
    .expect("ambient update should succeed");
    assert_eq!(ambient.color, [0.25, 0.3, 0.4]);
    assert_eq!(ambient.brightness, 18.0);
    assert!(!ambient.affects_lightmapped_meshes);

    let scene = handle_get_lighting_scene(&world);
    assert_eq!(scene.lights.len(), 1);
    assert_eq!(scene.ambient.color, [0.25, 0.3, 0.4]);

    let restored =
        handle_restore_default_light_rig(&mut world).expect("restore_default_light_rig works");
    assert_eq!(restored.len(), 2);
    assert!(restored.iter().any(|light| light.name == "Sun Key"));
    assert!(restored.iter().any(|light| light.name == "Sky Fill"));

    let removed = handle_delete_light(&mut world, restored[0].element_id)
        .expect("delete_light should succeed");
    assert_eq!(removed, 1);
    assert_eq!(handle_list_lights(&world).len(), 1);
}

#[cfg(feature = "model-api")]
#[test]
fn knowledge_search_includes_bundled_references_without_exporting_text() {
    let mut world = World::new();
    seed_recipe_draft_corpus(&mut world);
    let found = handle_search_local_corpus_passages(&world, "mono truss");
    assert_eq!(found["passages"].as_array().unwrap().len(), 1);
    assert_eq!(
        handle_search_local_corpus_passages(&world, "mono-truss")["passages"],
        found["passages"]
    );
    assert!(
        handle_search_local_corpus_passages(&world, "---")["passages"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let hit = &found["passages"][0];
    assert_eq!(hit["delivery"], "local_registry");
    assert!(hit.get("content_hash").is_none());
    assert!(hit.get("text").is_none());
    let passage =
        handle_lookup_source_passage(&world, hit["passage_ref"].as_str().unwrap().into()).unwrap();
    assert!(passage.text.contains("continuous support path"));
    assert!(
        handle_search_local_corpus_passages(&world, "unrecorded subject")["passages"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[cfg(feature = "model-api")]
fn seed_recipe_draft_corpus(world: &mut World) {
    use crate::capability_registry::{CorpusProvenance, LicenseTag, PassageRef};
    use crate::plugins::corpus_gap::{CorpusGapQueue, CorpusPassageRegistry};

    world.insert_resource(CorpusGapQueue::default());
    let mut passages = CorpusPassageRegistry::default();
    passages.register(
        PassageRef("SE/mono_truss".into()),
        "Mono-pitch trusses require a continuous support path into the wall frame.",
        CorpusProvenance {
            source: "test corpus".into(),
            source_version: "2026-04-22".into(),
            jurisdiction: Some("SE".into()),
            ingested_at: 0,
            license: LicenseTag::PublicRecord,
            backlink: None,
            supersedes: Vec::new(),
        },
    );
    passages.register(
            PassageRef("SE/rainscreen_wall".into()),
            "Ventilated wood cladding requires a backing support layer and a continuous drainage cavity.",
            CorpusProvenance {
                source: "test corpus".into(),
                source_version: "2026-04-22".into(),
                jurisdiction: Some("SE".into()),
                ingested_at: 0,
                license: LicenseTag::PublicRecord,
                backlink: None,
                supersedes: Vec::new(),
            },
        );
    world.insert_resource(passages);
}

#[cfg(feature = "model-api")]
fn save_recipe_draft_fixture(
    world: &mut World,
    recipe_draft_id: Option<String>,
    status: Option<&str>,
) -> RecipeDraftInfo {
    let gap = handle_request_corpus_expansion(
        world,
        Some("roof_system".into()),
        Some("SE".into()),
        "recipe".into(),
        "need mono roof framing".into(),
    )
    .expect("roof_system is a registered class — gap should record");
    handle_save_recipe_draft(
        world,
        SaveRecipeDraftRequest {
            recipe_draft_id,
            scope: Some("project".into()),
            label: "Mono Roof Draft".into(),
            description: "Session draft for a mono-pitch roof framing recipe".into(),
            target_class: "roof_system".into(),
            supported_refinement_levels: vec!["Constructible".into()],
            parameters: vec![RecipeParameterInfo {
                name: "span_mm".into(),
                value_schema: serde_json::json!({ "type": "number", "minimum": 1 }),
                default: Some(serde_json::json!(6000)),
            }],
            jurisdiction: Some("SE".into()),
            gap_id: Some(gap.id),
            source_passage_refs: vec!["SE/mono_truss".into()],
            evidence_slots: vec![crate::plugins::knowledge_assets::EvidenceSlot {
                claim_path: "roof_system/framing_strategy".into(),
                description: "Ground the learned roof framing strategy.".into(),
                required: true,
                evidence_ref: None,
            }],
            runtime_claims: Vec::new(),
            acquisition_context: serde_json::json!({
                "assembly_strategy": "mono_truss",
                "siding_support": "rainscreen"
            }),
            draft_script: serde_json::json!({
                "kind": "authoring_script_draft",
                "steps": ["TODO"]
            }),
            notes: vec!["Needs constructability validation".into()],
            status: status.map(str::to_string),
        },
    )
    .expect("recipe draft should save")
}

#[cfg(feature = "model-api")]
fn save_assembly_pattern_draft_fixture(
    world: &mut World,
    assembly_pattern_draft_id: Option<String>,
    status: Option<&str>,
) -> AssemblyPatternDraftInfo {
    let gap = handle_request_corpus_expansion(
        world,
        Some("wall_assembly".into()),
        Some("SE".into()),
        "assembly_pattern".into(),
        "need ventilated rainscreen wall pattern".into(),
    )
    .expect("wall_assembly is a registered class — gap should record");
    handle_save_assembly_pattern_draft(
        world,
        SaveAssemblyPatternDraftRequest {
            assembly_pattern_draft_id,
            scope: Some("project".into()),
            label: "Ventilated Rainscreen Wall".into(),
            description: "Session draft for a ventilated exterior wall assembly pattern".into(),
            target_types: vec!["wall_assembly".into()],
            axis: "exterior_to_interior".into(),
            layers: vec![
                AssemblyPatternLayerInfo {
                    layer_id: "cedar_siding".into(),
                    label: "Cedar Siding".into(),
                    role: "exterior_finish".into(),
                    material_hint: Some("cedar".into()),
                    optional: false,
                },
                AssemblyPatternLayerInfo {
                    layer_id: "ventilated_battens".into(),
                    label: "Ventilated Battens".into(),
                    role: "drainage_cavity".into(),
                    material_hint: Some("timber_battens".into()),
                    optional: false,
                },
                AssemblyPatternLayerInfo {
                    layer_id: "stud_frame".into(),
                    label: "Stud Frame".into(),
                    role: "primary_structure".into(),
                    material_hint: Some("light_frame_studs".into()),
                    optional: false,
                },
            ],
            relation_rules: vec![
                AssemblyPatternRelationRuleInfo {
                    relation_type: "supported_by".into(),
                    source_layer_id: "cedar_siding".into(),
                    target_layer_id: "ventilated_battens".into(),
                    required: true,
                    rationale: "Siding needs a backing support layer.".into(),
                },
                AssemblyPatternRelationRuleInfo {
                    relation_type: "fastened_to".into(),
                    source_layer_id: "cedar_siding".into(),
                    target_layer_id: "ventilated_battens".into(),
                    required: true,
                    rationale: "Siding fastens to battens.".into(),
                },
            ],
            root_layer_ids: vec!["stud_frame".into()],
            requires_support_path: true,
            tags: vec!["wall".into(), "rainscreen".into()],
            parameter_schema: serde_json::json!({}),
            jurisdiction: Some("SE".into()),
            gap_id: Some(gap.id),
            source_passage_refs: vec!["SE/rainscreen_wall".into()],
            evidence_slots: vec![crate::plugins::knowledge_assets::EvidenceSlot {
                claim_path: "wall_assembly/layers".into(),
                description: "Ground the learned layer ordering.".into(),
                required: true,
                evidence_ref: None,
            }],
            runtime_claims: Vec::new(),
            acquisition_context: serde_json::json!({
                "assembly_strategy": "ventilated_rainscreen"
            }),
            notes: vec!["Needs continuity rules later".into()],
            status: status.map(str::to_string),
        },
    )
    .expect("assembly pattern draft should save")
}

#[cfg(feature = "model-api")]
#[test]
fn recipe_draft_round_trip_with_gap_and_source_refs() {
    let mut world = init_model_api_test_world();
    seed_recipe_draft_corpus(&mut world);

    let saved = save_recipe_draft_fixture(&mut world, None, Some("drafted"));
    assert_eq!(saved.status, "drafted");
    assert_eq!(saved.curation.scope, "project");
    assert_eq!(saved.curation.kind, "recipe_draft.v1");
    assert_eq!(saved.curation.evidence_slot_count, 1);
    assert_eq!(saved.target_class, "roof_system");
    assert_eq!(saved.source_passage_refs, vec!["SE/mono_truss".to_string()]);

    let fetched = handle_get_recipe_draft(&world, saved.id.clone()).expect("draft should load");
    assert_eq!(fetched.id, saved.id);
    assert_eq!(fetched.gap_id, saved.gap_id);
    assert_eq!(
        fetched.notes,
        vec!["Needs constructability validation".to_string()]
    );

    let filtered =
        handle_list_recipe_drafts(&world, Some("roof_system".into()), Some("drafted".into()))
            .expect("list_recipe_drafts should succeed");
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].id, saved.id);
}

#[cfg(feature = "model-api")]
#[test]
fn curation_shaped_drafts_and_gaps_survive_project_reload() {
    let mut source = init_model_api_test_world();
    seed_recipe_draft_corpus(&mut source);
    let saved = save_recipe_draft_fixture(&mut source, None, Some("installed"));
    let path = std::env::temp_dir().join(format!(
        "talos3d-dkc-roundtrip-{}.talos3d",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    crate::plugins::persistence::save_project_to_path(&mut source, path.clone())
        .expect("project should save");

    let mut target = init_model_api_test_world();
    seed_recipe_draft_corpus(&mut target);
    crate::plugins::persistence::load_project_from_path(&mut target, path.clone())
        .expect("project should load");
    let _ = std::fs::remove_file(path);

    let loaded = handle_get_recipe_draft(&target, saved.id).expect("draft should reload");
    assert_eq!(loaded.curation.asset_id, saved.curation.asset_id);
    assert_eq!(loaded.curation.scope, "project");
    assert_eq!(loaded.gap_id, saved.gap_id);

    let gaps = handle_list_corpus_gaps(&target);
    assert_eq!(gaps.len(), 1);
    assert_eq!(gaps[0].kind.as_deref(), Some("recipe"));
}

#[cfg(feature = "model-api")]
#[test]
fn curation_shaped_draft_cache_rebuilds_the_same_asset_view() {
    let mut registry = crate::plugins::recipe_drafts::RecipeDraftRegistry::default();
    let mut draft = crate::plugins::recipe_drafts::RecipeDraftArtifact {
        id: "recipe-draft-cache-test".into(),
        meta: crate::plugins::knowledge_assets::default_recipe_draft_meta(),
        residency: crate::plugins::knowledge_assets::KnowledgeResidency::SessionCache,
        label: "Cached".into(),
        description: "Cached draft".into(),
        target_class: "roof_system".into(),
        supported_refinement_levels: vec!["Constructible".into()],
        parameters: Vec::new(),
        jurisdiction: Some("SE".into()),
        gap_id: Some("gap-1".into()),
        source_passage_refs: Vec::new(),
        evidence_slots: Vec::new(),
        runtime_claims: Vec::new(),
        acquisition_context: serde_json::Value::Null,
        draft_script: serde_json::Value::Null,
        notes: Vec::new(),
        status: crate::plugins::recipe_drafts::RecipeDraftStatus::Drafted,
        created_at: 0,
        updated_at: 0,
    };
    draft.meta = crate::plugins::recipe_drafts::recipe_draft_meta_for(
        &draft,
        crate::curation::Scope::Project,
    );
    let saved = registry.save(draft);
    let snapshot = registry.snapshot();

    let mut restored = crate::plugins::recipe_drafts::RecipeDraftRegistry::default();
    restored.restore(snapshot);
    let reloaded = restored.get(&saved.id).expect("draft should restore");
    assert_eq!(reloaded.meta.id, saved.meta.id);
    assert_eq!(reloaded.meta.scope, crate::curation::Scope::Project);
}

#[cfg(feature = "model-api")]
#[test]
fn instance_info_reports_live_authoring_guidance_version() {
    use crate::plugins::authoring_guidance::{AuthoringGuidance, ComponentStructurePolicy};
    use crate::plugins::model_api::types::ModelApiRuntimeInfo;

    let mut world = World::new();
    world.insert_resource(ModelApiRuntimeInfo {
        instance_id: "test-instance".into(),
        app_name: "Talos3D Test".into(),
        pid: 42,
        http_host: "127.0.0.1".into(),
        http_port: 24901,
        http_url: "http://127.0.0.1:24901/mcp".into(),
        registry_path: "/tmp/talos3d-instances/test-instance.json".into(),
        started_at_unix_ms: 123,
        requested_port: Some(24901),
    });
    world.insert_resource(AuthoringGuidance {
        guidance_id: "test.guidance".into(),
        version: 7,
        prompt_text: "Read the live guidance.".into(),
        component_structure: ComponentStructurePolicy::default(),
        references: Vec::new(),
        guidance_chapters: Vec::new(),
    });

    let info = handle_get_instance_info(&world);

    assert_eq!(info.authoring_guidance_id.as_deref(), Some("test.guidance"));
    assert_eq!(info.authoring_guidance_version, Some(7));
    assert!(info
        .harness_drift_note
        .as_deref()
        .is_some_and(|note| note.contains("rebuild/restart")));
}

#[cfg(feature = "model-api")]
#[test]
fn instance_info_reports_current_document_identity_and_dirty_state() {
    use crate::plugins::model_api::types::ModelApiRuntimeInfo;

    let mut world = World::new();
    world.insert_resource(ModelApiRuntimeInfo {
        instance_id: "test-instance".into(),
        app_name: "Talos3D Test".into(),
        pid: 42,
        http_host: "127.0.0.1".into(),
        http_port: 24901,
        http_url: "http://127.0.0.1:24901/mcp".into(),
        registry_path: "/tmp/talos3d-instances/test-instance.json".into(),
        started_at_unix_ms: 123,
        requested_port: Some(24901),
    });
    world.insert_resource(DocumentState {
        current_path: Some(std::path::PathBuf::from("/models/site.talos3d")),
        dirty: true,
    });

    let info = handle_get_instance_info(&world);

    assert_eq!(
        info.current_document_path.as_deref(),
        Some("/models/site.talos3d")
    );
    assert!(info.document_dirty);
}

#[cfg(feature = "model-api")]
#[test]
fn no_curated_path_discovery_and_guidance_cards_are_explicit() {
    let world = init_model_api_test_world();
    let discovery = handle_discover_curated_paths(
        &world,
        CuratedPathDiscoveryRequest {
            path_kind: Some("recipe".into()),
            element_class: Some("roof_system".into()),
            query: None,
            context: serde_json::json!({ "target_state": "Constructible" }),
        },
    )
    .expect("discovery should succeed");
    let gap = discovery
        .no_curated_path
        .expect("missing recipe path should be first-class");
    assert_eq!(gap.suggested_next_tool, "request_corpus_expansion");
    assert!(!gap.gap_record_is_terminal);
    assert!(gap
        .required_next_tools
        .iter()
        .any(|tool| tool == "get_harness_incident_status"));
    assert!(gap
        .completion_criteria
        .iter()
        .any(|criterion| criterion.contains("a grounding passage does not close")));
    assert!(discovery
        .guidance_card_ids
        .contains(&"dkg.no_curated_path".to_string()));
    assert!(discovery
        .guidance_card_ids
        .contains(&"dkg.design_resources".to_string()));
    assert!(discovery
        .guidance_card_ids
        .contains(&"dkg.authoring_run_contract".to_string()));
    let run_contract_card = handle_get_guidance_card(&world, "dkg.authoring_run_contract".into())
        .expect("authoring run contract card should fetch");
    assert!(run_contract_card
        .required_trajectory_tool_ids
        .contains(&"get_capability_snapshot".to_string()));
    assert!(run_contract_card
        .success_criteria
        .iter()
        .any(|criterion| criterion.contains("Final response")));
    assert!(run_contract_card
        .success_criteria
        .iter()
        .any(|criterion| criterion.contains("actually show the authored target")));
    assert!(run_contract_card
        .success_criteria
        .iter()
        .any(|criterion| criterion.contains("exact schema enums/scopes")));
    assert!(run_contract_card
        .stop_conditions
        .iter()
        .any(|condition| condition.contains("skipped must-read guidance")));
    assert!(run_contract_card
        .stop_conditions
        .iter()
        .any(|condition| condition.contains("requested material/finish cues")));
    assert!(run_contract_card
        .stop_conditions
        .iter()
        .any(|condition| condition.contains("blank/all-black/near-uniform")));
    let run_contract_body = run_contract_card
        .body_markdown
        .as_deref()
        .expect("authoring run card should explain schema and screenshot requirements");
    assert!(run_contract_body.contains("Read live tool schemas"));
    assert!(run_contract_body.contains("required fields such as element_ids"));
    assert!(run_contract_body.contains("registered element classes"));
    assert!(run_contract_body.contains("blank"));
    assert!(run_contract_body.contains("all-black"));
    assert!(run_contract_body.contains("near-uniform"));
    assert_eq!(run_contract_card.phase.as_deref(), Some("review"));
    let trajectory_card = handle_get_guidance_card(&world, "dkg.trajectory_eval".into())
        .expect("trajectory eval card should fetch");
    assert!(trajectory_card
        .summary
        .contains("whether it followed the required MCP trajectory"));
    assert!(trajectory_card
        .observability_events
        .iter()
        .any(|event| event.contains("target-framed screenshot")));
    let trajectory_body = trajectory_card
        .body_markdown
        .as_deref()
        .expect("trajectory eval card should include QA body");
    assert!(trajectory_body.contains("blank/all-black/near-uniform"));
    assert!(trajectory_card
        .stop_conditions
        .iter()
        .any(|condition| condition.contains("blank/all-black/near-uniform")));
    let design_card = handle_get_guidance_card(&world, "dkg.design_resources".into())
        .expect("design resources card should fetch");
    assert!(design_card.summary.contains("derive positive invariants"));
    assert!(design_card
        .summary
        .contains("do not brute-force arbitrary primitives"));
    let design_body = design_card
        .body_markdown
        .as_deref()
        .expect("design resources card should carry the progressive-disclosure loop");
    assert!(design_body.contains("progressive-disclosure design-resource harness"));
    assert!(design_body.contains("positive invariants"));
    assert!(design_body.contains("notify the Talos curator"));
    assert!(design_body.contains("dkg.curator.notification"));
    assert!(design_body.contains("not a brute-force"));
    for id in [
        "dkg.building_skeleton",
        "dkg.visual_morphology",
        "dkg.terrain_foundation",
    ] {
        assert!(handle_get_guidance_card(&world, id.into()).is_err());
        assert!(!discovery.guidance_card_ids.contains(&id.to_string()));
    }

    let catalog = server::profile_tool_catalog();
    let known_tools = catalog
        .tools_for(CapabilityProfile::Full)
        .iter()
        .map(|tool| tool.name.to_string())
        .collect::<std::collections::BTreeSet<_>>();
    for card in handle_list_guidance_cards(&world, None) {
        for tool_id in &card.referenced_tool_ids {
            assert!(
                known_tools.contains(tool_id.as_str()),
                "guidance card {} references unknown tool {}",
                card.id,
                tool_id
            );
        }
        for example in &card.json_examples {
            assert!(example.is_object());
        }
    }
    let card =
        handle_get_guidance_card(&world, "dkg.close_gap".into()).expect("card should fetch by id");
    assert!(card
        .referenced_tool_ids
        .contains(&"save_recipe_draft".to_string()));
    assert!(card
        .referenced_tool_ids
        .contains(&"catalog_query".to_string()));
    assert!(card
        .referenced_tool_ids
        .contains(&"definition.create".to_string()));
    assert!(card
        .referenced_tool_ids
        .contains(&"discover_curated_paths".to_string()));
    assert!(card
        .referenced_tool_ids
        .contains(&"materialize_learned_asset".to_string()));
    assert!(
        card.summary.contains("normalize") && card.summary.contains("rediscovery"),
        "close-gap guidance must require vocabulary normalization and rediscovery proof"
    );
    assert!(
        card.summary.contains("jurisdiction") && card.summary.contains("catalog"),
        "close-gap guidance must require scope classification for regional/catalog knowledge"
    );
    let body = card
        .body_markdown
        .as_deref()
        .expect("close-gap guidance should explain scoped corpus acquisition");
    assert!(body.contains("Do not hard-code any country"));
    assert!(body.contains("Retrieve progressively and narrowly"));
    assert!(body.contains("region-applicable regulations"));
    assert!(body.contains("off-the-shelf"));
    assert!(body.contains("BOM"));
    assert!(body.contains("Definition library"));
    assert!(body.contains("parametric family"));
    assert!(
        !body.contains("For Swedish framing"),
        "close-gap guidance must stay region-keyed, not country-hard-coded"
    );
}

#[cfg(feature = "model-api")]
#[test]
fn prior_discovery_surfaces_parameter_defaulting_knowledge() {
    use crate::capability_registry::{
        CorpusProvenance, ElementClassId, GenerationPriorDescriptor, LicenseTag, PriorEvaluation,
        PriorId, PriorScope,
    };
    use crate::plugins::refinement::ClaimPath;
    use std::sync::Arc;

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_generation_prior(GenerationPriorDescriptor {
            id: PriorId("schematic_top_plate_bearing_datum".into()),
            label: "Schematic top-plate bearing datum".into(),
            description: "Use the load-bearing wall top plane as the Schematic bearing datum."
                .into(),
            scope: PriorScope::ParameterDefaulting {
                element_class: ElementClassId("top_plate".into()),
                claim_path: ClaimPath("bearing_datum".into()),
            },
            source_provenance: CorpusProvenance {
                source: "test".into(),
                source_version: "1".into(),
                jurisdiction: None,
                ingested_at: 0,
                license: LicenseTag::Cc0,
                backlink: None,
                supersedes: Vec::new(),
            },
            prior_fn: Arc::new(|_| PriorEvaluation {
                weight: 1.0,
                suggestion: Some(serde_json::json!({"target_state_ceiling": "Schematic"})),
                rationale: "Schematic datum knowledge".into(),
            }),
        });

    let discovery = handle_discover_curated_paths(
        &world,
        CuratedPathDiscoveryRequest {
            path_kind: Some("prior".into()),
            element_class: Some("top_plate".into()),
            query: Some("top plate bearing datum".into()),
            context: serde_json::json!({"target_state": "Schematic"}),
        },
    )
    .expect("prior discovery should succeed");

    assert_eq!(discovery.generation_priors.len(), 1);
    assert_eq!(
        discovery.generation_priors[0].id,
        "schematic_top_plate_bearing_datum"
    );
    assert!(discovery.no_curated_path.is_none());
    assert_eq!(discovery.suggested_next_tool, "list_generation_priors");
}

#[cfg(feature = "model-api")]
#[test]
fn discover_curated_paths_blank_path_kind_defaults_to_recipe() {
    let world = init_model_api_test_world();
    let discovery = handle_discover_curated_paths(
        &world,
        CuratedPathDiscoveryRequest {
            path_kind: Some("  ".into()),
            element_class: Some("roof_system".into()),
            query: None,
            context: serde_json::json!({ "target_state": "Constructible" }),
        },
    )
    .expect("blank optional path_kind should use the documented recipe default");

    assert_eq!(discovery.path_kind, "recipe");
}

#[cfg(feature = "model-api")]
#[test]
fn recipe_discovery_without_element_class_searches_bounded_registered_targets() {
    use crate::capability_registry::{
        ElementClassId, GenerateInput, GenerateOutput, RecipeFamilyDescriptor, RecipeFamilyId,
    };
    use crate::plugins::refinement::RefinementState;
    use std::sync::Arc;

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_recipe_family(RecipeFamilyDescriptor {
            id: RecipeFamilyId("test_cottage".into()),
            target_class: ElementClassId("building".into()),
            label: "Test cottage".into(),
            description: "A bounded task-discovery fixture".into(),
            parameters: Vec::new(),
            supported_refinement_levels: vec![RefinementState::Schematic],
            obligation_specializations: Default::default(),
            promotion_critical_path_specializations: Default::default(),
            generate: Arc::new(
                |_: GenerateInput, _: &mut World| -> Result<GenerateOutput, String> {
                    Ok(GenerateOutput::default())
                },
            ),
        });
    let discovery = handle_discover_curated_paths(
        &world,
        CuratedPathDiscoveryRequest {
            path_kind: Some("recipe".into()),
            element_class: None,
            query: Some("Swedish cottage with planted foundation".into()),
            context: serde_json::json!({ "target_state": "Schematic" }),
        },
    )
    .expect("task-only welcome discovery must be directly executable");

    assert_eq!(discovery.path_kind, "recipe");
    assert!(!discovery.recipe_rankings.is_empty());
    assert!(discovery.recipe_rankings.len() <= 12);
}

#[cfg(feature = "model-api")]
#[test]
fn drawing_result_returns_browser_bytes_without_a_filesystem_path() {
    use base64::Engine as _;
    let bytes = b"%PDF-1.4\nfixture";
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    let result = super::server::drawing_export_tool_result(
        format!("data:application/pdf;base64,{data}"),
        None,
    )
    .unwrap();
    let encoded = serde_json::to_value(result).unwrap();
    let payload: serde_json::Value =
        serde_json::from_str(encoded["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["transport"], "browser_memory");
    assert_eq!(payload["mime_type"], "application/pdf");
    assert!(payload.get("path").is_none());
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(payload["data_base64"].as_str().unwrap())
            .unwrap(),
        bytes
    );
    let native = super::server::drawing_export_tool_result("drawing.pdf".into(), None).unwrap();
    let encoded = serde_json::to_value(native).unwrap();
    let payload: serde_json::Value =
        serde_json::from_str(encoded["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["path"], "drawing.pdf");
}

#[cfg(feature = "model-api")]
#[test]
fn screenshot_result_inlines_raster_for_network_only_agents() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("network-proof.png");
    std::fs::write(&path, [0x89, b'P', b'N', b'G']).expect("fixture should write");

    let result = screenshot_tool_result(path.display().to_string()).expect("result should encode");
    let encoded = serde_json::to_value(result).expect("result should serialize");
    let content = encoded["content"].as_array().expect("content array");
    assert_eq!(content.len(), 2);
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["mimeType"], "image/png");
    assert!(!content[1]["data"].as_str().unwrap_or_default().is_empty());
}

#[cfg(feature = "model-api")]
#[test]
fn curated_path_discovery_matches_aliases_and_curated_manifests() {
    use crate::curation::provenance::{Confidence, Lineage, Provenance};
    use crate::curation::{
        CuratedManifest, CuratedManifestRegistry, CurationMeta, ManifestKindId, Scope, Trust,
    };
    use crate::plugins::refinement::AgentId;
    use crate::relational::{
        component::ComponentParams,
        registry::{ParametricRegistry, ParametricTypeDef},
        transform::TransformBindings,
    };

    let mut world = init_model_api_test_world();
    let mut parametrics = ParametricRegistry::default();
    parametrics.register(ParametricTypeDef {
        id: "architecture.roof.system.gable".into(),
        label: "Gable Roof System".into(),
        params: ComponentParams::default(),
        driver_units: Default::default(),
        defaults: Default::default(),
        derivations: Default::default(),
        transform: TransformBindings::default(),
        public: true,
        representation: None,
    });
    world.insert_resource(parametrics);

    let kind = ManifestKindId::new("assembly_pattern.v2");
    let asset_id = CuratedManifest::asset_id_for(&kind, "closed_gable_end_wall");
    let manifest = CuratedManifest {
        meta: CurationMeta::new(
            asset_id.clone(),
            CuratedManifest::asset_kind(),
            Provenance {
                author: AgentId("test".into()),
                confidence: Confidence::High,
                lineage: Lineage::Freeform,
                rationale: None,
                jurisdiction: None,
                catalog_dependencies: Vec::new(),
                evidence: Vec::new(),
            },
        )
        .with_scope(Scope::Project)
        .with_trust(Trust::Draft),
        manifest_kind: kind,
        body: json!({
            "label": "Closed gable end wall",
            "target_classes": ["roof_system", "wall_assembly"],
            "slots": []
        }),
    };
    let mut manifests = CuratedManifestRegistry::default();
    manifests.insert(manifest);
    world.insert_resource(manifests);

    let parametric = handle_discover_curated_paths(
        &world,
        CuratedPathDiscoveryRequest {
            path_kind: Some("parametric".into()),
            element_class: Some("roof_system".into()),
            query: None,
            context: json!({}),
        },
    )
    .expect("parametric discovery should succeed");
    let gable_type = parametric
        .parametric_types
        .iter()
        .find(|ty| ty.id == "architecture.roof.system.gable")
        .expect("curated derivation-only type remains visible");
    assert!(!gable_type.executable);
    assert_eq!(gable_type.execution_path, None);
    assert!(parametric.no_curated_path.is_some());
    assert_eq!(parametric.suggested_next_tool, "request_corpus_expansion");

    let recipe = handle_discover_curated_paths(
        &world,
        CuratedPathDiscoveryRequest {
            path_kind: Some("recipe".into()),
            element_class: Some("roof_system".into()),
            query: None,
            context: json!({}),
        },
    )
    .expect("recipe discovery should succeed");
    assert!(recipe
        .curated_assets
        .iter()
        .any(|asset| asset.asset_id == asset_id.as_str()));
    assert!(recipe.no_curated_path.is_some());
    assert_eq!(recipe.suggested_next_tool, "request_corpus_expansion");
}

#[cfg(feature = "model-api")]
#[test]
fn consultable_curated_assets_do_not_close_materializable_path_gap() {
    use crate::curation::provenance::{Confidence, Lineage, Provenance};
    use crate::curation::{
        CuratedManifest, CuratedManifestRegistry, CurationMeta, ManifestKindId, Scope, Trust,
    };
    use crate::plugins::refinement::AgentId;

    let mut world = init_model_api_test_world();
    let kind = ManifestKindId::new("construction_system_manifest.v1");
    let asset_id = CuratedManifest::asset_id_for(&kind, "house.simple_cottage");
    let manifest = CuratedManifest {
        meta: CurationMeta::new(
            asset_id.clone(),
            CuratedManifest::asset_kind(),
            Provenance {
                author: AgentId("test".into()),
                confidence: Confidence::High,
                lineage: Lineage::Freeform,
                rationale: None,
                jurisdiction: None,
                catalog_dependencies: Vec::new(),
                evidence: Vec::new(),
            },
        )
        .with_scope(Scope::Project)
        .with_trust(Trust::Draft),
        manifest_kind: kind,
        body: json!({
            "label": "Simple cottage grounding notes",
            "target_classes": ["house"],
            "slots": []
        }),
    };
    let mut manifests = CuratedManifestRegistry::default();
    manifests.insert(manifest);
    world.insert_resource(manifests);

    let discovery = handle_discover_curated_paths(
        &world,
        CuratedPathDiscoveryRequest {
            path_kind: Some("recipe".into()),
            element_class: Some("house".into()),
            query: None,
            context: json!({}),
        },
    )
    .expect("discovery should succeed");

    assert!(
        discovery
            .curated_assets
            .iter()
            .any(|asset| asset.asset_id == asset_id.as_str()),
        "consultable grounding asset should still be returned"
    );
    let gap = discovery
        .no_curated_path
        .expect("consultable-only assets must not close a materializable path gap");
    assert_eq!(gap.suggested_next_tool, "request_corpus_expansion");
    assert_eq!(discovery.suggested_next_tool, "request_corpus_expansion");
}

#[cfg(feature = "model-api")]
#[test]
fn curated_asset_target_types_bridge_to_scoped_executable_recipes() {
    use crate::curation::authoring_script::{AuthoringScript, MutationScope};
    use crate::curation::{
        provenance::{Confidence, Lineage, Provenance},
        scope_trust::{Scope, Trust},
        AssetId, AssetKindId, CuratedManifest, CuratedManifestRegistry, CurationMeta,
        ManifestKindId, RecipeArtifact, RecipeArtifactRegistry, RecipeBody, RECIPE_ARTIFACT_KIND,
    };
    use crate::plugins::refinement::{AgentId, RefinementState};

    let mut world = init_model_api_test_world();

    let kind = ManifestKindId::new("assembly_pattern.v2");
    let asset_id = CuratedManifest::asset_id_for(&kind, "closed_gable_end_wall");
    let manifest = CuratedManifest {
        meta: CurationMeta::new(
            asset_id,
            CuratedManifest::asset_kind(),
            Provenance {
                author: AgentId("test".into()),
                confidence: Confidence::High,
                lineage: Lineage::Freeform,
                rationale: None,
                jurisdiction: None,
                catalog_dependencies: Vec::new(),
                evidence: Vec::new(),
            },
        )
        .with_scope(Scope::Project)
        .with_trust(Trust::Draft),
        manifest_kind: kind,
        body: json!({
            "label": "Closed gable end wall",
            "target_types": ["roof_system", "wall_assembly"],
            "tags": ["gable", "closed_shell"]
        }),
    };
    let mut manifests = CuratedManifestRegistry::default();
    manifests.insert(manifest);
    world.insert_resource(manifests);

    let artifact = RecipeArtifact {
        meta: CurationMeta::new(
            AssetId("installed_recipe/gable_infill".into()),
            AssetKindId(RECIPE_ARTIFACT_KIND.into()),
            Provenance {
                author: AgentId("test_agent".into()),
                confidence: Confidence::Medium,
                lineage: Lineage::Freeform,
                rationale: Some("Scoped gable infill recipe fixture".into()),
                jurisdiction: Some(crate::curation::JurisdictionTag::new("SE")),
                catalog_dependencies: Vec::new(),
                evidence: Vec::new(),
            },
        )
        .with_scope(Scope::Project)
        .with_trust(Trust::Draft),
        body: RecipeBody::AuthoringScript {
            script: AuthoringScript::stub(MutationScope::None),
        },
        parameter_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "min_x": { "type": "number" },
                "max_x": { "type": "number" }
            }
        }),
        target_class: "wall_assembly".into(),
        supported_refinement_states: vec![RefinementState::Constructible],
        tests: Vec::new(),
    };
    let mut registry = RecipeArtifactRegistry::default();
    registry.insert(artifact);
    world.insert_resource(registry);

    let unscoped = handle_discover_curated_paths(
        &world,
        CuratedPathDiscoveryRequest {
            path_kind: Some("recipe".into()),
            element_class: Some("gable_end_wall".into()),
            query: Some("closed gable end wall".into()),
            context: json!({ "target_state": "Constructible" }),
        },
    )
    .expect("unscoped discovery should succeed");
    assert!(unscoped
        .curated_assets
        .iter()
        .any(|asset| asset.target_types.contains(&"wall_assembly".to_string())));
    assert!(
        unscoped
            .recipe_rankings
            .iter()
            .all(|ranking| ranking.id != "gable_infill"),
        "region-scoped bridged recipe must not leak into unscoped discovery"
    );
    assert!(unscoped.no_curated_path.is_some());

    let scoped = handle_discover_curated_paths(
        &world,
        CuratedPathDiscoveryRequest {
            path_kind: Some("recipe".into()),
            element_class: Some("gable_end_wall".into()),
            query: Some("closed gable end wall".into()),
            context: json!({ "target_state": "Constructible", "region": "se" }),
        },
    )
    .expect("scoped discovery should succeed");
    let ranking = scoped
        .recipe_rankings
        .iter()
        .find(|ranking| ranking.id == "gable_infill")
        .expect("scoped bridge should surface compatible executable recipe");
    assert_eq!(ranking.target_class, "wall_assembly");
    assert_eq!(
        ranking.execution_path.as_deref(),
        Some("instantiate_recipe")
    );
    assert!(ranking
        .how_to_instantiate
        .contains("Discovered through a curated asset"));
    assert!(scoped
        .recipe_rankings
        .iter()
        .all(|ranking| ranking.target_class == "wall_assembly"));
    assert!(scoped
        .recipe_rankings
        .iter()
        .all(|ranking| ranking.id != "window_unit" && ranking.id != "door_unit"));
    assert!(scoped.no_curated_path.is_none());
    assert_eq!(scoped.suggested_next_tool, "instantiate_recipe");

    use std::collections::BTreeMap;

    use crate::relational::{
        registry::{ParametricRegistry, ParametricTypeDef},
        transform::TransformBindings,
        ComponentParams,
    };

    let mut parametrics = ParametricRegistry::default();
    parametrics.register(ParametricTypeDef {
        id: "architecture.roof.covering.standing_seam_gable".into(),
        label: "Standing-Seam Gable Roof Covering (Falsat Plattak)".into(),
        params: ComponentParams::default(),
        driver_units: BTreeMap::new(),
        defaults: BTreeMap::new(),
        derivations: BTreeMap::new(),
        transform: TransformBindings::default(),
        public: true,
        representation: None,
    });
    world.insert_resource(parametrics);

    let parametric_specific = handle_discover_curated_paths(
        &world,
        CuratedPathDiscoveryRequest {
            path_kind: Some("recipe".into()),
            element_class: Some("roof_system".into()),
            query: Some("Falsat Plattak standing seam metal roof".into()),
            context: json!({ "target_state": "Constructible", "region": "se" }),
        },
    )
    .expect("parametric-specific discovery should succeed");
    assert_eq!(
        parametric_specific.suggested_next_tool,
        "request_corpus_expansion"
    );
    let standing_seam = parametric_specific
        .parametric_types
        .iter()
        .find(|path| path.id == "architecture.roof.covering.standing_seam_gable")
        .expect("derivation-only curated type remains discoverable");
    assert!(!standing_seam.executable);
    assert_eq!(standing_seam.execution_path, None);
    assert!(standing_seam.how_to_use.contains("cannot emit geometry"));
    assert!(parametric_specific.no_curated_path.is_some());
    assert!(
        parametric_specific.recipe_rankings.is_empty(),
        "query-specific parametric discovery must not backfill cross-class recipe bridges: {:?}",
        parametric_specific.recipe_rankings
    );
}

#[cfg(feature = "model-api")]
#[test]
fn agent_skill_handlers_list_get_and_save_drafts() {
    use crate::plugins::agent_skills::{
        AgentSkill, AgentSkillDraftRequest, AgentSkillId, AgentSkillRegistry, AgentSkillTrustLevel,
    };

    let mut world = init_model_api_test_world();
    let mut registry = AgentSkillRegistry::default();
    registry.insert(AgentSkill {
        id: AgentSkillId("architecture.skill.window_authoring".into()),
        title: "Window Authoring".into(),
        summary: "Hosted window workflow".into(),
        task_tags: vec!["window".into(), "hosted_component".into()],
        must_read_at_bootstrap: true,
        referenced_tool_ids: vec!["definition.instantiate_hosted".into()],
        required_tool_ids: vec!["get_capability_snapshot".into()],
        forbidden_tool_ids: vec!["create_box".into()],
        validation_tool_ids: vec!["run_validation_v2".into(), "take_screenshot".into()],
        success_criteria: vec!["Hosted opening validates and renders.".into()],
        stop_conditions: vec!["No host wall is selected.".into()],
        screenshot_requirements: vec!["Exterior face view after placement.".into()],
        common_failure_modes: vec!["Free-floating window occurrence.".into()],
        regression_prompt_ids: vec!["window-hosted-opening-basic".into()],
        next_skill_ids: vec![],
        body_markdown: "Use Definition occurrences for hosted windows.".into(),
        trust_level: AgentSkillTrustLevel::Shipped,
        source_path: Some("assets/agent_skills/architecture_authoring.v1.json".into()),
    });
    world.insert_resource(registry);

    let snapshot = handle_get_capability_snapshot(&world, false);
    assert_eq!(
        snapshot.must_read_agent_skill_ids,
        vec!["architecture.skill.window_authoring".to_string()],
        "only skills explicitly declared mandatory belong in the global bootstrap list"
    );

    let found = handle_list_agent_skills(
        &world,
        crate::plugins::agent_skills::AgentSkillSearch {
            query: Some("window".into()),
            tags: vec!["hosted_component".into()],
        },
    );
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, "architecture.skill.window_authoring");
    assert!(found[0]
        .success_criteria
        .contains(&"Hosted opening validates and renders.".to_string()));

    let skill = handle_get_agent_skill(&world, "architecture.skill.window_authoring".into())
        .expect("skill should fetch by id");
    assert!(skill
        .referenced_tool_ids
        .contains(&"definition.instantiate_hosted".to_string()));

    let forged: AgentSkillDraftRequest =
        serde_json::from_value(serde_json::to_value(&skill).unwrap()).unwrap();
    assert!(handle_save_agent_skill_draft(&mut world, forged).is_err());
    assert_eq!(
        handle_get_agent_skill(&world, skill.id.0.clone())
            .unwrap()
            .body_markdown,
        skill.body_markdown
    );

    let draft = handle_save_agent_skill_draft(
        &mut world,
        AgentSkillDraftRequest {
            id: Some("project.skill.opening_review".into()),
            title: "Opening Review".into(),
            summary: "Review hosted openings before promotion.".into(),
            task_tags: vec!["opening".into()],
            must_read_at_bootstrap: false,
            referenced_tool_ids: vec!["run_validation_v2".into()],
            required_tool_ids: vec!["get_capability_snapshot".into()],
            forbidden_tool_ids: vec!["create_box".into()],
            validation_tool_ids: vec!["run_validation_v2".into()],
            success_criteria: vec!["Validation findings are resolved.".into()],
            stop_conditions: vec!["Opening host cannot be resolved.".into()],
            screenshot_requirements: vec!["Opening close-up.".into()],
            common_failure_modes: vec!["Bare void without hosted product.".into()],
            regression_prompt_ids: vec!["opening-review-basic".into()],
            next_skill_ids: vec!["architecture.skill.window_authoring".into()],
            body_markdown: "Run validation and inspect rendered geometry.".into(),
            source_path: None,
        },
    )
    .expect("draft should save");
    assert_eq!(draft.id.0, "project.skill.opening_review");
    assert_eq!(draft.trust_level, AgentSkillTrustLevel::ProjectDraft);
    assert!(draft.forbidden_tool_ids.contains(&"create_box".to_string()));
}

#[cfg(feature = "model-api")]
#[test]
fn executable_learned_asset_materializes_through_parametric_path() {
    use crate::curation::{EvidenceRef, SourceId, SourceRevision};
    use crate::plugins::knowledge_assets::RuntimeCapabilityClaim;
    use crate::plugins::refinement::{ClaimPath, Grounding, HeuristicTag};
    use crate::relational::param_expr::{Quantity, ScalarExpr, Unit};
    use crate::relational::registry::{
        ParametricMember, ParametricRegistry, ParametricRepresentation, ParametricStore,
    };

    let mut world = init_model_api_test_world();
    seed_recipe_draft_corpus(&mut world);
    world.insert_resource(ParametricRegistry::default());
    world.insert_resource(ParametricStore::default());

    let expr_mm = |value| ScalarExpr::lit(Quantity::mm(value));
    let expr_deg = |value| ScalarExpr::lit(Quantity::deg(value));
    let parametric_create = crate::plugins::parametric_mcp::CreateParametricRequest {
        type_id: "learned_roof_block".into(),
        overrides: std::collections::BTreeMap::new(),
        placement: None,
        representation: Some(ParametricRepresentation {
            members: vec![ParametricMember {
                size: [expr_mm(1000.0), expr_mm(200.0), expr_mm(800.0)],
                translate: [expr_mm(0.0), expr_mm(0.0), expr_mm(0.0)],
                rotate_euler_deg: [expr_deg(0.0), expr_deg(0.0), expr_deg(0.0)],
                profile_xz: Vec::new(),
                label: Some("learned_member".into()),
                semantic: None,
            }],
        }),
        defaults: std::collections::BTreeMap::new(),
        driver_units: std::collections::BTreeMap::from([("span_mm".into(), Unit::Mm)]),
        derivations: std::collections::BTreeMap::new(),
        label: Some("Learned Roof Block".into()),
    };

    let evidence = EvidenceRef {
        source_id: SourceId::new("test.source"),
        revision: SourceRevision::new("v1"),
        claim_path: Some(ClaimPath("runtime/geometry_emission".into())),
        excerpt_ref: None,
        grounding_kind: Grounding::LLMHeuristic {
            rationale: "fixture verifies the parametric replay path".into(),
            heuristic_tag: HeuristicTag("test.learned_asset".into()),
        },
    };
    let saved = handle_save_recipe_draft(
        &mut world,
        SaveRecipeDraftRequest {
            recipe_draft_id: Some("learned-roof-block".into()),
            scope: Some("project".into()),
            label: "Learned Roof Block".into(),
            description: "Executable learned asset fixture".into(),
            target_class: "roof_system".into(),
            supported_refinement_levels: vec!["Conceptual".into()],
            parameters: Vec::new(),
            jurisdiction: Some("SE".into()),
            gap_id: None,
            source_passage_refs: Vec::new(),
            evidence_slots: Vec::new(),
            runtime_claims: vec![RuntimeCapabilityClaim::verified_geometry_emission(
                vec![evidence],
                1,
                "fixture",
            )],
            acquisition_context: serde_json::json!({ "proof_point": "PP-DKC-6" }),
            draft_script: serde_json::json!({
                "parametric_create": serde_json::to_value(parametric_create).unwrap()
            }),
            notes: Vec::new(),
            status: Some("installed".into()),
        },
    )
    .expect("learned asset should save");

    // The asset is saved under jurisdiction "SE", and jurisdiction-scoped
    // knowledge is deliberately withheld until the caller names the region
    // (see `jurisdiction_matches_request`) so SE-specific construction rules are
    // never handed to a request that has not selected SE. Ask as an agent
    // building in Sweden would.
    let ranking = handle_select_recipe(
        &world,
        "roof_system".into(),
        serde_json::json!({
            "target_state": "Conceptual",
            "include_session_drafts": true,
            "jurisdiction": "SE"
        }),
    )
    .expect("select_recipe should surface executable learned asset");
    assert_eq!(ranking.len(), 1);
    assert!(ranking[0].is_session_draft);
    assert!(ranking[0].executable);
    assert_eq!(
        ranking[0].execution_path.as_deref(),
        Some("materialize_learned_asset")
    );
    assert!(ranking[0]
        .how_to_instantiate
        .contains("materialize_learned_asset"));

    let result = handle_materialize_learned_asset(
        &mut world,
        MaterializeLearnedAssetRequest {
            asset_id: saved.curation.asset_id,
            overrides: std::collections::BTreeMap::new(),
            placement: None,
        },
    )
    .expect("learned asset should materialize");

    assert_eq!(result.execution_path, "parametric.create");
    assert_eq!(result.element_ids.len(), 1);
    assert!(result
        .evidence_backed_claim_ids
        .contains(&"geometry_emission".to_string()));
}

#[cfg(feature = "model-api")]
#[test]
fn recipe_draft_rejects_unknown_gap_id() {
    let mut world = init_model_api_test_world();
    seed_recipe_draft_corpus(&mut world);

    let error = handle_save_recipe_draft(
        &mut world,
        SaveRecipeDraftRequest {
            recipe_draft_id: None,
            scope: Some("project".into()),
            label: "Mono Roof Draft".into(),
            description: "Invalid gap linkage".into(),
            target_class: "roof_system".into(),
            supported_refinement_levels: vec!["Constructible".into()],
            parameters: Vec::new(),
            jurisdiction: Some("SE".into()),
            gap_id: Some("gap-999".into()),
            source_passage_refs: vec!["SE/mono_truss".into()],
            evidence_slots: Vec::new(),
            runtime_claims: Vec::new(),
            acquisition_context: serde_json::Value::Null,
            draft_script: serde_json::Value::Null,
            notes: Vec::new(),
            status: Some("drafted".into()),
        },
    )
    .expect_err("unknown gap id must fail");

    assert!(error.contains("unknown corpus gap id"));
}

#[cfg(feature = "model-api")]
#[test]
fn recipe_draft_rejects_unknown_passage_ref() {
    let mut world = init_model_api_test_world();
    seed_recipe_draft_corpus(&mut world);

    let gap = handle_request_corpus_expansion(
        &mut world,
        Some("roof_system".into()),
        Some("SE".into()),
        "recipe".into(),
        "need mono roof framing".into(),
    )
    .expect("roof_system is a registered class — gap should record");

    let error = handle_save_recipe_draft(
        &mut world,
        SaveRecipeDraftRequest {
            recipe_draft_id: None,
            scope: Some("project".into()),
            label: "Mono Roof Draft".into(),
            description: "Invalid source linkage".into(),
            target_class: "roof_system".into(),
            supported_refinement_levels: vec!["Constructible".into()],
            parameters: Vec::new(),
            jurisdiction: Some("SE".into()),
            gap_id: Some(gap.id),
            source_passage_refs: vec!["SE/missing".into()],
            evidence_slots: Vec::new(),
            runtime_claims: Vec::new(),
            acquisition_context: serde_json::Value::Null,
            draft_script: serde_json::Value::Null,
            notes: Vec::new(),
            status: Some("drafted".into()),
        },
    )
    .expect_err("unknown source passage ref must fail");

    assert!(error.contains("unknown source passage ref"));
    assert!(error.contains("not raw URLs"));
}

#[cfg(feature = "model-api")]
#[test]
fn draft_rule_pack_reports_dynamic_gap_without_source_code_workflow() {
    let mut world = init_model_api_test_world();
    seed_recipe_draft_corpus(&mut world);
    let draft = handle_draft_rule_pack(&world, "SE/mono_truss".into(), "roof_system".into())
        .expect("existing passage should resolve to an explicit dynamic capability gap");
    assert_eq!(draft.status, "CorpusGap");
    assert!(!draft.executable);
    assert_eq!(draft.backlink, "SE/mono_truss");
    assert_eq!(draft.suggested_next_tool, "request_corpus_expansion");
    assert_eq!(draft.suggested_arguments["kind"], "rule_pack");
    assert_eq!(draft.suggested_arguments["element_class"], "roof_system");
    let wire = serde_json::to_value(draft).unwrap();
    assert!(wire.get("rust_skeleton").is_none());
    assert!(!wire.to_string().contains("Plugin::build"));
    assert!(handle_draft_rule_pack(&world, "unknown".into(), "roof_system".into()).is_err());
}

#[cfg(feature = "model-api")]
#[test]
fn installed_recipe_drafts_are_consultable_from_recipe_discovery() {
    let mut world = init_model_api_test_world();
    seed_recipe_draft_corpus(&mut world);

    let installed = save_recipe_draft_fixture(
        &mut world,
        Some("draft-installed".into()),
        Some("installed"),
    );
    let _drafted =
        save_recipe_draft_fixture(&mut world, Some("draft-pending".into()), Some("drafted"));

    let families =
        handle_list_recipe_families_with_options(&world, Some("roof_system".into()), true);
    assert_eq!(families.len(), 1);
    assert_eq!(families[0].id, installed.id);
    assert!(families[0].is_session_draft);

    let ranking = handle_select_recipe(
        &world,
        "roof_system".into(),
        serde_json::json!({
            "target_state": "Constructible",
            "include_session_drafts": true,
            "jurisdiction": "SE"
        }),
    )
    .expect("select_recipe should surface installed drafts");
    assert_eq!(ranking.len(), 1);
    assert_eq!(ranking[0].id, installed.id);
    assert!(ranking[0].is_session_draft);
    assert!(!ranking[0].executable);
    assert!(ranking[0].execution_path.is_none());
    assert!(ranking[0]
        .how_to_instantiate
        .contains("not executable until"));
}

#[cfg(feature = "model-api")]
#[test]
fn select_recipe_omits_prior_vetoed_families() {
    use crate::capability_registry::{
        CorpusProvenance, ElementClassId, GenerateOutput, GenerationPriorDescriptor, LicenseTag,
        PassageRef, PriorEvaluation, PriorId, PriorScope, RecipeFamilyDescriptor, RecipeFamilyId,
    };

    fn recipe(id: &str) -> RecipeFamilyDescriptor {
        RecipeFamilyDescriptor {
            id: RecipeFamilyId(id.into()),
            target_class: ElementClassId("wall_assembly".into()),
            label: id.into(),
            description: "test recipe".into(),
            parameters: Vec::new(),
            supported_refinement_levels: vec![
                crate::plugins::refinement::RefinementState::Constructible,
            ],
            obligation_specializations: std::collections::HashMap::new(),
            promotion_critical_path_specializations: std::collections::HashMap::new(),
            generate: std::sync::Arc::new(|_, _| Ok(GenerateOutput::default())),
        }
    }

    let mut world = World::new();
    let mut registry = CapabilityRegistry::default();
    registry.register_recipe_family(recipe("compatible_wall"));
    registry.register_recipe_family(recipe("incompatible_wall"));
    registry.register_generation_prior(GenerationPriorDescriptor {
        id: PriorId("test_veto_incompatible_wall".into()),
        label: "Test Veto".into(),
        description: "Veto one recipe to prove select_recipe removes it.".into(),
        scope: PriorScope::RecipeSelection {
            element_class: ElementClassId("wall_assembly".into()),
            recipe_family: Some(RecipeFamilyId("incompatible_wall".into())),
        },
        source_provenance: CorpusProvenance {
            source: "test".into(),
            source_version: "test".into(),
            jurisdiction: None,
            ingested_at: 0,
            license: LicenseTag::Cc0,
            backlink: None::<PassageRef>,
            supersedes: Vec::new(),
        },
        prior_fn: std::sync::Arc::new(|_| PriorEvaluation {
            weight: 0.0,
            suggestion: None,
            rationale: "incompatible with active facet".into(),
        }),
    });
    world.insert_resource(registry);

    let ranking = handle_select_recipe(
        &world,
        "wall_assembly".into(),
        serde_json::json!({ "target_state": "Constructible" }),
    )
    .expect("recipe selection should succeed");

    assert_eq!(ranking.len(), 1);
    assert_eq!(ranking[0].id, "compatible_wall");
}

#[cfg(feature = "model-api")]
#[test]
fn promote_refinement_rejects_session_recipe_draft_ids() {
    let mut world = init_model_api_test_world();
    seed_recipe_draft_corpus(&mut world);
    let installed = save_recipe_draft_fixture(
        &mut world,
        Some("draft-installed".into()),
        Some("installed"),
    );

    let element_id = world.resource_mut::<ElementIdAllocator>().next_id();
    world.spawn((element_id,));

    let error = handle_promote_refinement(
        &mut world,
        element_id.0,
        "Constructible".into(),
        Some(installed.id),
        serde_json::json!({}),
    )
    .expect_err("draft recipe ids must not execute");

    assert!(
        error.contains("draft only") && error.contains("install"),
        "session/draft recipe ids must be rejected by promote with install guidance, got: {error}"
    );
}

/// Enforcement teeth: a recipe that explicitly declares its supported
/// refinement states must NOT be usable to reach a state outside that set.
/// This is what stops a covering-only / frameless roof shell (now declared
/// `["Schematic"]` in data) from being instantiated or promoted to
/// Constructible+, where it would masquerade as a resolved roof with no
/// structural-framing substrate. Regression guard for the iter23 trap where a
/// frameless gable shell auto-promoted to Constructible.
#[cfg(feature = "model-api")]
#[test]
fn promote_refinement_rejects_recipe_beyond_supported_states() {
    use crate::curation::authoring_script::{AuthoringScript, MutationScope};
    use crate::curation::{
        provenance::{Confidence, Lineage, Provenance},
        scope_trust::{Scope, Trust},
        AssetId, AssetKindId, CurationMeta, RecipeArtifact, RecipeArtifactRegistry, RecipeBody,
        RECIPE_ARTIFACT_KIND,
    };
    use crate::plugins::refinement::{AgentId, RefinementState};

    let mut world = init_model_api_test_world();

    // A Schematic-capped recipe (e.g. a covering-only shell with no frame).
    let asset_id = AssetId("installed_recipe/capped_shell".into());
    let artifact = RecipeArtifact {
        meta: CurationMeta::new(
            asset_id,
            AssetKindId(RECIPE_ARTIFACT_KIND.into()),
            Provenance {
                author: AgentId("test_agent".into()),
                confidence: Confidence::Medium,
                lineage: Lineage::Freeform,
                rationale: Some("covering-only shell, Schematic max".into()),
                jurisdiction: None,
                catalog_dependencies: Vec::new(),
                evidence: Vec::new(),
            },
        )
        .with_scope(Scope::Project)
        .with_trust(Trust::Draft),
        body: RecipeBody::AuthoringScript {
            script: AuthoringScript::stub(MutationScope::None),
        },
        parameter_schema: serde_json::Value::Null,
        target_class: "roof_system".into(),
        supported_refinement_states: vec![RefinementState::Schematic],
        tests: Vec::new(),
    };
    let mut registry = RecipeArtifactRegistry::default();
    registry.insert(artifact);
    world.insert_resource(registry);

    let element_id = world.resource_mut::<ElementIdAllocator>().next_id();
    world.spawn((element_id,));

    let error = handle_promote_refinement(
        &mut world,
        element_id.0,
        "Constructible".into(),
        Some("capped_shell".into()),
        serde_json::json!({}),
    )
    .expect_err("a Schematic-capped recipe must not reach Constructible");

    assert!(
        error.contains("supports only") && error.contains("Constructible"),
        "rejection must name the supported-state cap and the refused target, got: {error}"
    );

    // The same recipe to its supported state must NOT be rejected by the gate.
    // (It may still fail later for unrelated reasons; we only assert the gate
    // message is absent.)
    let to_schematic = handle_promote_refinement(
        &mut world,
        element_id.0,
        "Schematic".into(),
        Some("capped_shell".into()),
        serde_json::json!({}),
    );
    if let Err(e) = to_schematic {
        assert!(
            !e.contains("supports only"),
            "promoting to a supported state must not trip the supported-states gate, got: {e}"
        );
    }
}

#[cfg(feature = "model-api")]
#[test]
fn preview_promotion_returns_read_only_refinement_plan() {
    use crate::capability_registry::{
        ElementClassAssignment, ElementClassDescriptor, ElementClassId, ObligationTemplate,
    };
    use crate::plugins::modeling::assembly::SemanticRelation;
    use crate::plugins::refinement::{
        ObligationId, ObligationSet, RefinementState, RefinementStateComponent, SemanticRole,
    };

    let mut world = init_model_api_test_world();
    let mut class_min_obligations = std::collections::HashMap::new();
    class_min_obligations.insert(
        RefinementState::Schematic,
        vec![ObligationTemplate {
            id: ObligationId("primary_structure".to_string()),
            role: SemanticRole("primary_structure".to_string()),
            required_by_state: RefinementState::Schematic,
        }],
    );
    world
        .resource_mut::<CapabilityRegistry>()
        .register_element_class(ElementClassDescriptor {
            id: ElementClassId("generic_building_part".to_string()),
            label: "Generic Building Part".to_string(),
            description: "Test class".to_string(),
            semantic_roles: Vec::new(),
            class_min_obligations,
            class_min_promotion_critical_paths: std::collections::HashMap::new(),
            parameter_schema: serde_json::json!({"type": "object"}),
        });

    let root = world
        .spawn((
            ElementId(100),
            ElementClassAssignment {
                element_class: ElementClassId("generic_building_part".to_string()),
                active_recipe: None,
            },
        ))
        .id();
    world.spawn((ElementId(101),));
    world.spawn((
        ElementId(200),
        SemanticRelation {
            source: ElementId(100),
            target: ElementId(101),
            relation_type: "refined_into".to_string(),
            parameters: serde_json::Value::Null,
        },
    ));

    let result = handle_preview_promotion(
        &mut world,
        100,
        "Schematic".to_string(),
        None,
        serde_json::json!({}),
    )
    .expect("promotion preview should produce a plan");

    assert!(world.get::<RefinementStateComponent>(root).is_none());
    assert!(world.get::<ObligationSet>(root).is_none());
    assert_eq!(
        result.plan.affected_scope.default_selected_element_ids,
        vec![100, 101]
    );
    assert!(result.plan.affected_scope.editable);
    assert!(!result.plan.affected_scope.project_wide);
    assert_eq!(result.plan.default_commit_policy, "require_clean");
    assert!(result
        .plan
        .supported_commit_policies
        .contains(&"accept_with_waivers".to_string()));
    assert_eq!(result.plan.changed_entities.len(), 1);
    assert_eq!(result.plan.changed_entities[0].element_id, Some(100));
    assert_eq!(result.obligation_set.len(), 1);
    assert_eq!(result.findings.len(), 1);
    assert_eq!(result.findings[0].severity, "warning");
    assert!(!result.plan.can_commit);
    assert!(!result.plan.resolution_predicate_available);
    assert!(!result.plan.executable_path_available);
    assert!(result
        .plan
        .missing_inputs
        .iter()
        .any(|input| input.contains("no enforceable")));
    assert!(result
        .plan
        .missing_inputs
        .iter()
        .any(|input| input.contains("no executable curated path")));
}

#[cfg(feature = "model-api")]
#[test]
fn refinement_goal_plan_and_explicit_apply_is_scoped_and_revision_fenced() {
    use std::sync::Arc;

    use crate::capability_registry::{
        ElementClassAssignment, ElementClassDescriptor, ElementClassId, GenerateOutput,
        ObligationTemplate, RecipeFamilyDescriptor, RecipeFamilyId,
    };
    use crate::plugins::refinement::{
        ClaimPath, ObligationId, RefinementGoalScope, RefinementGoalScopeKind,
        RefinementGoalStatus, RefinementState, RefinementStateComponent, SemanticRole,
    };

    let mut world = init_model_api_test_world();
    let mut class_min_obligations = std::collections::HashMap::new();
    class_min_obligations.insert(
        RefinementState::Schematic,
        vec![ObligationTemplate {
            id: ObligationId("system_intent".into()),
            role: SemanticRole("primary_structure".into()),
            required_by_state: RefinementState::Schematic,
        }],
    );
    let mut critical_paths = std::collections::HashMap::new();
    critical_paths.insert(
        RefinementState::Schematic,
        vec![ClaimPath("construction_system".into())],
    );
    {
        let mut registry = world.resource_mut::<CapabilityRegistry>();
        registry.register_element_class(ElementClassDescriptor {
            id: ElementClassId("wall_assembly".into()),
            label: "Wall Assembly".into(),
            description: "Test wall".into(),
            semantic_roles: Vec::new(),
            class_min_obligations,
            class_min_promotion_critical_paths: critical_paths,
            parameter_schema: json!({"type": "object"}),
        });
        let mut recipe_obligations = std::collections::HashMap::new();
        recipe_obligations.insert(RefinementState::Schematic, Vec::new());
        registry.register_recipe_family(RecipeFamilyDescriptor {
            id: RecipeFamilyId("schematic_wall".into()),
            target_class: ElementClassId("wall_assembly".into()),
            label: "Schematic Wall".into(),
            description: "Resolves system intent".into(),
            parameters: Vec::new(),
            supported_refinement_levels: vec![RefinementState::Schematic],
            obligation_specializations: recipe_obligations,
            promotion_critical_path_specializations: std::collections::HashMap::new(),
            generate: Arc::new(|_input, _world| {
                Ok(GenerateOutput {
                    satisfaction_links: vec![(ObligationId("system_intent".into()), 999)],
                    grounding_updates: std::collections::HashMap::new(),
                })
            }),
        });
    }

    let selected = world
        .spawn((
            ElementId(300),
            ElementClassAssignment {
                element_class: ElementClassId("wall_assembly".into()),
                active_recipe: None,
            },
            RefinementStateComponent {
                state: RefinementState::Conceptual,
            },
            test_wall_setting_out_contract(),
        ))
        .id();
    let unrelated = world
        .spawn((
            ElementId(301),
            ElementClassAssignment {
                element_class: ElementClassId("wall_assembly".into()),
                active_recipe: None,
            },
            RefinementStateComponent {
                state: RefinementState::Conceptual,
            },
            test_wall_setting_out_contract(),
        ))
        .id();

    let planned = handle_create_refinement_goal(
        &mut world,
        CreateRefinementGoalRequest {
            requested_outcomes: vec!["coordinate the selected wall system".into()],
            targets: vec![RefinementGoalTargetRequest {
                scope: RefinementGoalScope {
                    kind: RefinementGoalScopeKind::Entity,
                    root_element_id: 300,
                },
                element_class: Some("wall_assembly".into()),
                target_state: "Schematic".into(),
                recipe_id: Some("schematic_wall".into()),
                overrides: json!({}),
            }],
            inference_evidence: Vec::new(),
            inference_confidence: 1.0,
            inference_alternatives: Vec::new(),
            assumption_refs: Vec::new(),
        },
    )
    .expect("goal plan");
    assert_eq!(planned.goal.status, RefinementGoalStatus::Candidate);
    assert_eq!(
        planned.goal.proposed_targets[0].captured_element_ids,
        vec![300]
    );
    assert!(planned.target_plans[0].resolution_predicate_available);
    assert!(planned.target_plans[0].executable_path_available);
    assert!(planned.target_plans[0].can_commit);
    assert_eq!(
        world
            .get::<RefinementStateComponent>(selected)
            .unwrap()
            .state,
        RefinementState::Conceptual
    );

    let applied = handle_apply_refinement_goal(&mut world, &planned.goal.goal_id.0)
        .expect("explicitly accept and apply candidate goal");
    assert_eq!(applied.status, "applied");
    assert_eq!(applied.applied_targets, vec![300]);
    assert_eq!(
        world
            .get::<RefinementStateComponent>(selected)
            .unwrap()
            .state,
        RefinementState::Schematic
    );
    assert_eq!(
        world
            .get::<RefinementStateComponent>(unrelated)
            .unwrap()
            .state,
        RefinementState::Conceptual
    );

    let stale_candidate = handle_create_refinement_goal(
        &mut world,
        CreateRefinementGoalRequest {
            requested_outcomes: vec!["coordinate the other wall".into()],
            targets: vec![RefinementGoalTargetRequest {
                scope: RefinementGoalScope {
                    kind: RefinementGoalScopeKind::Entity,
                    root_element_id: 301,
                },
                element_class: Some("wall_assembly".into()),
                target_state: "Schematic".into(),
                recipe_id: Some("schematic_wall".into()),
                overrides: json!({}),
            }],
            inference_evidence: Vec::new(),
            inference_confidence: 1.0,
            inference_alternatives: Vec::new(),
            assumption_refs: Vec::new(),
        },
    )
    .expect("second goal plan");
    handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 0.0, 0.0]),
            half_extents: Some([0.5, 0.5, 0.5]),
            size: None,
            rotation: None,
            semantic: None,
        },
    )
    .expect("intervening model mutation");
    let stale_error = handle_apply_refinement_goal(&mut world, &stale_candidate.goal.goal_id.0)
        .expect_err("old goal must be fenced after another model mutation");
    assert!(stale_error.contains("model revision changed"));
}

#[cfg(feature = "model-api")]
#[test]
fn wall_setting_out_preserves_envelope_and_requires_explicit_dimension_impact_choice() {
    use std::sync::Arc;

    use crate::capability_registry::{
        ElementClassAssignment, ElementClassDescriptor, ElementClassId, GenerateOutput,
        ObligationTemplate, RecipeFamilyDescriptor, RecipeFamilyId,
    };
    use crate::plugins::refinement::{
        ClaimPath, ObligationId, RefinementState, RefinementStateComponent, SemanticRole,
        SettingOutContract, SettingOutDatum, SettingOutLockedDimension, SettingOutSource,
    };

    let mut world = init_model_api_test_world();
    let mut class_min_obligations = std::collections::HashMap::new();
    class_min_obligations.insert(
        RefinementState::Schematic,
        vec![ObligationTemplate {
            id: ObligationId("wall_system_selected".into()),
            role: SemanticRole("envelope_system".into()),
            required_by_state: RefinementState::Schematic,
        }],
    );
    let mut critical_paths = std::collections::HashMap::new();
    critical_paths.insert(
        RefinementState::Schematic,
        vec![ClaimPath("construction_system".into())],
    );
    {
        let mut registry = world.resource_mut::<CapabilityRegistry>();
        registry.register_element_class(ElementClassDescriptor {
            id: ElementClassId("wall_assembly".into()),
            label: "Wall Assembly".into(),
            description: "Test wall".into(),
            semantic_roles: Vec::new(),
            class_min_obligations,
            class_min_promotion_critical_paths: critical_paths,
            parameter_schema: json!({"type": "object"}),
        });
        let mut recipe_obligations = std::collections::HashMap::new();
        recipe_obligations.insert(RefinementState::Schematic, Vec::new());
        registry.register_recipe_family(RecipeFamilyDescriptor {
            id: RecipeFamilyId("schematic_wall".into()),
            target_class: ElementClassId("wall_assembly".into()),
            label: "Schematic wall".into(),
            description: "Selects a wall system".into(),
            parameters: Vec::new(),
            supported_refinement_levels: vec![RefinementState::Schematic],
            obligation_specializations: recipe_obligations,
            promotion_critical_path_specializations: std::collections::HashMap::new(),
            generate: Arc::new(|_input, _world| {
                Ok(GenerateOutput {
                    satisfaction_links: vec![(ObligationId("wall_system_selected".into()), 700)],
                    grounding_updates: std::collections::HashMap::new(),
                })
            }),
        });
    }

    let entity = world
        .spawn((
            ElementId(700),
            BoxPrimitive {
                centre: Vec3::ZERO,
                // The conceptual body reserves the complete 300 mm envelope.
                half_extents: Vec3::new(2.0, 1.5, 0.15),
            },
            ShapeRotation::default(),
            ElementClassAssignment {
                element_class: ElementClassId("wall_assembly".into()),
                active_recipe: None,
            },
            RefinementStateComponent {
                state: RefinementState::Conceptual,
            },
            SettingOutContract {
                revision: 1,
                datum: SettingOutDatum::Centreline,
                locked_dimensions: [SettingOutLockedDimension::ExteriorEnvelope]
                    .into_iter()
                    .collect(),
                reserved_negative_offset_mm: 150.0,
                reserved_positive_offset_mm: 150.0,
                source: SettingOutSource::User,
                confidence: 1.0,
                tolerance_mm: 0.5,
                source_ref: None,
            },
        ))
        .id();

    let fitting = handle_preview_promotion(
        &mut world,
        700,
        "Schematic".into(),
        Some("schematic_wall".into()),
        json!({"stack_thickness_mm": 300.0}),
    )
    .expect("a stack inside the reservation should preview silently");
    assert!(fitting.plan.dimension_impact.is_none());
    assert!(fitting.plan.can_commit);

    let incompatible = handle_preview_promotion(
        &mut world,
        700,
        "Schematic".into(),
        Some("schematic_wall".into()),
        json!({"stack_thickness_mm": 400.0}),
    )
    .expect("an incompatible stack should return choices, not mutate the wall");
    let impact = incompatible
        .plan
        .dimension_impact
        .expect("DimensionImpact is required");
    assert_eq!(impact.excess_mm, 100.0);
    assert!(impact.accepted_choice.is_none());
    assert_eq!(impact.choices.len(), 3);
    assert!(!incompatible.plan.can_commit);
    assert_eq!(
        world
            .get::<SettingOutContract>(entity)
            .unwrap()
            .reserved_thickness_mm(),
        300.0,
        "preview must be read-only"
    );

    let accepted = handle_promote_refinement(
        &mut world,
        700,
        "Schematic".into(),
        Some("schematic_wall".into()),
        json!({
            "stack_thickness_mm": 400.0,
            "dimension_impact_choice": "preserve_exterior_envelope"
        }),
    )
    .expect("an explicit dimensional choice should permit promotion");
    assert_eq!(accepted.new_state, "Schematic");
    let contract = world.get::<SettingOutContract>(entity).unwrap();
    assert_eq!(contract.datum, SettingOutDatum::ExteriorFace);
    assert_eq!(contract.reserved_thickness_mm(), 400.0);
    assert!(contract
        .locked_dimensions
        .contains(&SettingOutLockedDimension::ExteriorEnvelope));

    let drift = handle_run_validation(&world, 700).expect("validation");
    assert!(drift
        .iter()
        .any(|finding| finding.validator == "SettingOutContractDrift"));
}

#[cfg(feature = "model-api")]
#[test]
fn under_specified_wall_records_durable_setting_out_corpus_gap() {
    use crate::capability_registry::{
        ElementClassAssignment, ElementClassDescriptor, ElementClassId, ObligationTemplate,
    };
    use crate::plugins::modeling::assembly::SemanticAssembly;
    use crate::plugins::refinement::{ClaimPath, ObligationId, RefinementState, SemanticRole};

    let mut world = init_model_api_test_world();
    let mut obligations = std::collections::HashMap::new();
    obligations.insert(
        RefinementState::Schematic,
        vec![ObligationTemplate {
            id: ObligationId("wall_system_selected".into()),
            role: SemanticRole("envelope_system".into()),
            required_by_state: RefinementState::Schematic,
        }],
    );
    let mut critical_paths = std::collections::HashMap::new();
    critical_paths.insert(
        RefinementState::Schematic,
        vec![ClaimPath("construction_system".into())],
    );
    world
        .resource_mut::<CapabilityRegistry>()
        .register_element_class(ElementClassDescriptor {
            id: ElementClassId("wall_assembly".into()),
            label: "Wall Assembly".into(),
            description: "Test wall".into(),
            semantic_roles: Vec::new(),
            class_min_obligations: obligations,
            class_min_promotion_critical_paths: critical_paths,
            parameter_schema: json!({"type": "object"}),
        });
    world.spawn((
        ElementId(710),
        SemanticAssembly {
            assembly_type: "wall".into(),
            label: "Unspecified wall".into(),
            members: Vec::new(),
            parameters: json!({}),
            metadata: json!({}),
        },
        ElementClassAssignment {
            element_class: ElementClassId("wall_assembly".into()),
            active_recipe: None,
        },
    ));

    let preview = handle_preview_promotion(&mut world, 710, "Schematic".into(), None, json!({}))
        .expect("the preview should surface a gap instead of hand-rolling a thickness");
    assert!(preview.plan.corpus_gap_required);
    assert!(!preview.plan.can_commit);
    let gaps = world
        .resource::<crate::plugins::corpus_gap::CorpusGapQueue>()
        .list();
    assert_eq!(gaps.len(), 1);
    assert_eq!(gaps[0].missing_artifact_kind, "setting_out_thickness_prior");
}

#[cfg(feature = "model-api")]
#[test]
fn evidence_backed_wall_prior_proposes_a_full_conceptual_envelope() {
    use crate::capability_registry::{
        ElementClassAssignment, ElementClassDescriptor, ElementClassId,
    };
    use crate::plugins::modeling::assembly::SemanticAssembly;
    use crate::plugins::refinement::{
        SettingOutSource, SettingOutThicknessPrior, SettingOutThicknessPriorRegistry,
        SettingOutThicknessSource,
    };

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_element_class(ElementClassDescriptor {
            id: ElementClassId("wall_assembly".into()),
            label: "Wall Assembly".into(),
            description: "Test wall".into(),
            semantic_roles: Vec::new(),
            class_min_obligations: std::collections::HashMap::new(),
            class_min_promotion_critical_paths: std::collections::HashMap::new(),
            parameter_schema: json!({"type": "object"}),
        });
    let mut priors = SettingOutThicknessPriorRegistry::default();
    priors
        .register(SettingOutThicknessPrior {
            prior_id: "se.test.light_frame".into(),
            element_class: "wall_assembly".into(),
            construction_system_id: Some("platform_light_frame".into()),
            jurisdiction: Some("SE".into()),
            thickness_mm: 300.0,
            negative_offset_mm: 150.0,
            positive_offset_mm: 150.0,
            source_ref: "se.test.wall-envelope.v1".into(),
            confidence: 0.9,
        })
        .expect("valid evidence-backed prior");
    world.insert_resource(priors);
    world.spawn((
        ElementId(720),
        SemanticAssembly {
            assembly_type: "wall".into(),
            label: "Swedish light-frame wall".into(),
            members: Vec::new(),
            parameters: json!({}),
            metadata: json!({}),
        },
        ElementClassAssignment {
            element_class: ElementClassId("wall_assembly".into()),
            active_recipe: None,
        },
    ));

    let plan = build_refinement_promotion_plan(
        &world,
        720,
        "Schematic".into(),
        None,
        json!({
            "construction_system": "platform_light_frame",
            "jurisdiction": "SE"
        }),
    )
    .expect("prior-backed plan");
    assert!(!plan.corpus_gap_required);
    let resolution = plan.setting_out_resolution.expect("resolution");
    assert_eq!(
        resolution.source,
        SettingOutThicknessSource::EvidenceBackedPrior
    );
    assert_eq!(resolution.required_thickness_mm, Some(300.0));
    let proposed = resolution.proposed_contract.expect("proposed contract");
    assert_eq!(proposed.source, SettingOutSource::Prior);
    assert_eq!(proposed.reserved_thickness_mm(), 300.0);
    assert_eq!(
        proposed.source_ref.as_deref(),
        Some("se.test.wall-envelope.v1")
    );
}

#[cfg(feature = "model-api")]
#[test]
fn setting_out_contract_edit_is_revision_fenced_and_undoable() {
    use crate::plugins::refinement::{
        SettingOutContract, SettingOutDatum, SettingOutLockedDimension, SettingOutSource,
    };

    let mut world = init_model_api_test_world();
    let entity = world.spawn((ElementId(730),)).id();
    let contract = SettingOutContract {
        revision: 1,
        datum: SettingOutDatum::Centreline,
        locked_dimensions: [SettingOutLockedDimension::Grid].into_iter().collect(),
        reserved_negative_offset_mm: 199.0,
        reserved_positive_offset_mm: 199.0,
        source: SettingOutSource::User,
        confidence: 1.0,
        tolerance_mm: 1.0,
        source_ref: None,
    };

    handle_set_setting_out_contract(
        &mut world,
        SetSettingOutContractRequest {
            element_id: 730,
            contract: contract.clone(),
        },
    )
    .expect("setting-out edit");
    assert_eq!(world.get::<SettingOutContract>(entity), Some(&contract));
    assert_eq!(world.resource::<History>().model_revision(), 1);

    world.resource_mut::<PendingCommandQueue>().queue_undo();
    flush_model_api_write_pipeline(&mut world);
    assert!(world.get::<SettingOutContract>(entity).is_none());
    assert_eq!(world.resource::<History>().model_revision(), 2);
}

#[cfg(feature = "model-api")]
#[test]
fn outcome_inference_is_ordered_scoped_and_does_not_treat_nouns_as_levels() {
    use std::sync::Arc;

    use crate::capability_registry::{
        ElementClassAssignment, ElementClassDescriptor, ElementClassId, GenerateOutput,
        ObligationTemplate, RecipeFamilyDescriptor, RecipeFamilyId,
    };
    use crate::plugins::refinement::{
        ClaimPath, InferRefinementGoalRequest, ObligationId, RefinementDeliverable,
        RefinementGoalScope, RefinementGoalScopeKind, RefinementInferenceScope, RefinementState,
        RefinementStateComponent, SemanticRole,
    };

    let mut world = init_model_api_test_world();
    let mut class_min_obligations = std::collections::HashMap::new();
    class_min_obligations.insert(
        RefinementState::Constructible,
        vec![ObligationTemplate {
            id: ObligationId("explicit_frame_members".into()),
            role: SemanticRole("primary_structure".into()),
            required_by_state: RefinementState::Constructible,
        }],
    );
    let mut critical_paths = std::collections::HashMap::new();
    critical_paths.insert(
        RefinementState::Constructible,
        vec![ClaimPath("framing/member_schedule".into())],
    );
    let mut registry = world.resource_mut::<CapabilityRegistry>();
    registry.register_element_class(ElementClassDescriptor {
        id: ElementClassId("wall_assembly".into()),
        label: "Wall Assembly".into(),
        description: "Test wall".into(),
        semantic_roles: Vec::new(),
        class_min_obligations,
        class_min_promotion_critical_paths: critical_paths,
        parameter_schema: json!({"type": "object"}),
    });
    registry.register_recipe_family(RecipeFamilyDescriptor {
        id: RecipeFamilyId("frame_wall".into()),
        target_class: ElementClassId("wall_assembly".into()),
        label: "Frame Wall".into(),
        description: "Produces explicit frame members".into(),
        parameters: Vec::new(),
        supported_refinement_levels: vec![RefinementState::Constructible],
        obligation_specializations: std::collections::HashMap::new(),
        promotion_critical_path_specializations: std::collections::HashMap::new(),
        generate: Arc::new(|_input, _world| Ok(GenerateOutput::default())),
    });
    drop(registry);

    for element_id in [400, 401] {
        world.spawn((
            ElementId(element_id),
            ElementClassAssignment {
                element_class: ElementClassId("wall_assembly".into()),
                active_recipe: None,
            },
            RefinementStateComponent {
                state: RefinementState::Conceptual,
            },
            test_wall_setting_out_contract(),
        ));
    }
    let scope = |root_element_id, recipe_id: Option<&str>| RefinementInferenceScope {
        scope: RefinementGoalScope {
            kind: RefinementGoalScopeKind::Entity,
            root_element_id,
        },
        recipe_id: recipe_id.map(str::to_string),
        overrides: json!({}),
    };

    let noun_only = handle_infer_refinement_goal(
        &mut world,
        InferRefinementGoalRequest {
            requested_outcomes: vec!["truss roof".into()],
            selected_scopes: vec![scope(400, None)],
            explicit_target: None,
            deliverable: None,
            requested_explicitness: Vec::new(),
            evidence_backed_prior: None,
        },
    )
    .expect("noun-only request falls back honestly");
    assert_eq!(
        noun_only.goal.proposed_targets[0].target_state,
        RefinementState::Conceptual
    );
    assert_eq!(
        noun_only.goal.inference_evidence[0].kind,
        "no_signal_fallback"
    );

    let massing = handle_infer_refinement_goal(
        &mut world,
        InferRefinementGoalRequest {
            requested_outcomes: vec!["cottage massing study".into()],
            selected_scopes: vec![scope(401, None)],
            explicit_target: None,
            deliverable: Some(RefinementDeliverable::MassingStudy),
            requested_explicitness: Vec::new(),
            evidence_backed_prior: None,
        },
    )
    .expect("massing inference");
    assert_eq!(
        massing.goal.proposed_targets[0].target_state,
        RefinementState::Conceptual
    );
    assert!(massing.readback.contains("footprint, envelope, placement"));

    let framing = handle_infer_refinement_goal(
        &mut world,
        InferRefinementGoalRequest {
            requested_outcomes: vec!["frame blueprints for the selected walls".into()],
            selected_scopes: vec![scope(400, Some("frame_wall"))],
            explicit_target: None,
            deliverable: Some(RefinementDeliverable::FrameDrawing),
            requested_explicitness: Vec::new(),
            evidence_backed_prior: None,
        },
    )
    .expect("frame drawing inference");
    assert_eq!(framing.goal.proposed_targets.len(), 1);
    assert_eq!(
        framing.goal.proposed_targets[0].target_state,
        RefinementState::Constructible
    );
    assert_eq!(framing.goal.proposed_targets[0].scope.root_element_id, 400);
    assert!(framing.readback.contains("explicit buildable parts"));
    assert!(framing.target_plans[0].can_commit);

    let explicit_beats_deliverable = handle_infer_refinement_goal(
        &mut world,
        InferRefinementGoalRequest {
            requested_outcomes: vec!["keep this at coordinated design intent".into()],
            selected_scopes: vec![scope(401, None)],
            explicit_target: Some(RefinementState::Schematic),
            deliverable: Some(RefinementDeliverable::ShopTicket),
            requested_explicitness: Vec::new(),
            evidence_backed_prior: None,
        },
    )
    .expect("explicit target remains a candidate even when reachability blocks commit");
    assert_eq!(
        explicit_beats_deliverable.goal.proposed_targets[0].target_state,
        RefinementState::Schematic
    );
    assert_eq!(
        explicit_beats_deliverable.goal.inference_evidence[0].kind,
        "explicit_outcome"
    );
    assert!(!explicit_beats_deliverable.target_plans[0].can_commit);
}

#[cfg(feature = "model-api")]
#[test]
fn refinement_goal_inference_accepts_registered_semantic_assembly_scope() {
    use crate::plugins::refinement::{
        InferRefinementGoalRequest, RefinementGoalScope, RefinementGoalScopeKind,
        RefinementInferenceScope, RefinementState,
    };

    let mut world = init_model_api_test_world();
    register_house_with_member_obligations(&mut world);
    spawn_house_assembly(&mut world, 450, Vec::new());

    let inferred = handle_infer_refinement_goal(
        &mut world,
        InferRefinementGoalRequest {
            requested_outcomes: vec!["develop the whole cottage".into()],
            selected_scopes: vec![RefinementInferenceScope {
                scope: RefinementGoalScope {
                    kind: RefinementGoalScopeKind::RefinementSubtree,
                    root_element_id: 450,
                },
                recipe_id: None,
                overrides: json!({}),
            }],
            explicit_target: Some(RefinementState::Schematic),
            deliverable: None,
            requested_explicitness: Vec::new(),
            evidence_backed_prior: None,
        },
    )
    .expect("registered house assembly is a valid whole-building scope");

    assert_eq!(inferred.goal.proposed_targets[0].element_class, "house");
    assert_eq!(inferred.goal.proposed_targets[0].scope.root_element_id, 450);
    assert_eq!(
        inferred.goal.proposed_targets[0].captured_element_ids,
        vec![450]
    );
    assert!(inferred.readback.contains("coordinated design intent"));
    assert_eq!(inferred.coverage.len(), 1);
    assert!(
        !inferred.target_plans[0].can_commit,
        "the valid scope must still refuse a bluff promotion until house systems exist"
    );
}

#[cfg(feature = "model-api")]
#[test]
fn refinement_goal_inference_resolves_recipe_locator_to_semantic_aggregate() {
    use crate::capability_registry::{
        ElementClassAssignment, ElementClassDescriptor, ElementClassId,
    };
    use crate::plugins::modeling::group::{GroupFrame, GroupMembers};
    use crate::plugins::refinement::{
        InferRefinementGoalRequest, RefinementGoalScope, RefinementGoalScopeKind,
        RefinementInferenceScope, RefinementState, RefinementStateComponent,
    };

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_element_class(ElementClassDescriptor {
            id: ElementClassId("conceptual_building_block".into()),
            label: "Conceptual building block".into(),
            description: "Test recipe aggregate".into(),
            semantic_roles: Vec::new(),
            class_min_obligations: std::collections::HashMap::new(),
            class_min_promotion_critical_paths: std::collections::HashMap::new(),
            parameter_schema: json!({"type": "object"}),
        });
    world.spawn((ElementId(460),));
    world.spawn((
        ElementId(461),
        GroupMembers {
            name: "Conceptual cottage assembly".into(),
            member_ids: vec![ElementId(460)],
            frame: GroupFrame::default(),
            linked_model: None,
        },
        ElementClassAssignment {
            element_class: ElementClassId("conceptual_building_block".into()),
            active_recipe: None,
        },
        RefinementStateComponent {
            state: RefinementState::Conceptual,
        },
    ));

    let inferred = handle_infer_refinement_goal(
        &mut world,
        InferRefinementGoalRequest {
            requested_outcomes: vec!["develop the selected cottage mass".into()],
            selected_scopes: vec![RefinementInferenceScope {
                scope: RefinementGoalScope {
                    kind: RefinementGoalScopeKind::RefinementSubtree,
                    root_element_id: 460,
                },
                recipe_id: None,
                overrides: json!({}),
            }],
            explicit_target: Some(RefinementState::Schematic),
            deliverable: None,
            requested_explicitness: Vec::new(),
            evidence_backed_prior: None,
        },
    )
    .expect("recipe locator resolves to its semantic aggregate");

    assert_eq!(inferred.goal.proposed_targets[0].scope.root_element_id, 461);
    assert_eq!(
        inferred.goal.proposed_targets[0].element_class,
        "conceptual_building_block"
    );
    assert_eq!(
        inferred.goal.proposed_targets[0].captured_element_ids,
        vec![461]
    );
}

/// Register a "house" assembly type carrying the ADR-042 member-composition
/// ladder used by the anti-bluff promotion tests below.
#[cfg(feature = "model-api")]
fn register_house_with_member_obligations(world: &mut World) {
    use crate::capability_registry::{AssemblyMemberObligationTemplate, AssemblyTypeDescriptor};
    use crate::plugins::refinement::{ObligationId, RefinementState, SemanticRole};

    let member_obligations = vec![
        AssemblyMemberObligationTemplate {
            id: ObligationId("house_has_foundation".into()),
            role: SemanticRole("primary_structure".into()),
            member_role: "foundation".into(),
            min_count: 1,
            required_by_state: RefinementState::Schematic,
            member_tracks_target_state: true,
        },
        AssemblyMemberObligationTemplate {
            id: ObligationId("house_has_exterior_walls".into()),
            role: SemanticRole("primary_structure".into()),
            member_role: "exterior_wall".into(),
            min_count: 1,
            required_by_state: RefinementState::Schematic,
            member_tracks_target_state: true,
        },
        AssemblyMemberObligationTemplate {
            id: ObligationId("house_has_roof".into()),
            role: SemanticRole("envelope".into()),
            member_role: "roof_element".into(),
            min_count: 1,
            required_by_state: RefinementState::Schematic,
            member_tracks_target_state: true,
        },
    ];

    world
        .resource_mut::<CapabilityRegistry>()
        .register_assembly_type(AssemblyTypeDescriptor {
            assembly_type: "house".into(),
            label: "House".into(),
            description: "A house".into(),
            expected_member_types: vec!["wall".into()],
            expected_member_roles: vec![
                "foundation".into(),
                "exterior_wall".into(),
                "roof_element".into(),
            ],
            member_role_descriptors: Vec::new(),
            expected_relation_types: Vec::new(),
            parameter_schema: serde_json::json!({}),
            member_obligations,
        });
}

#[cfg(feature = "model-api")]
fn spawn_member(
    world: &mut World,
    element_id: u64,
    state: crate::plugins::refinement::RefinementState,
) {
    use crate::plugins::refinement::RefinementStateComponent;
    world.spawn((ElementId(element_id), RefinementStateComponent { state }));
}

#[cfg(feature = "model-api")]
fn spawn_house_assembly(world: &mut World, element_id: u64, members: Vec<(&str, u64)>) {
    use crate::plugins::modeling::assembly::{AssemblyMemberRef, SemanticAssembly};
    use crate::plugins::refinement::{RefinementState, RefinementStateComponent};

    let members = members
        .into_iter()
        .map(|(role, target)| AssemblyMemberRef {
            target: ElementId(target),
            role: role.into(),
        })
        .collect();
    world.spawn((
        ElementId(element_id),
        SemanticAssembly {
            assembly_type: "house".into(),
            label: "Test House".into(),
            members,
            parameters: serde_json::Value::Null,
            metadata: serde_json::Value::Null,
        },
        RefinementStateComponent {
            state: RefinementState::Conceptual,
        },
    ));
}

#[cfg(feature = "model-api")]
#[test]
fn create_assembly_creates_selected_physical_group_for_members() {
    use crate::plugins::modeling::group::GroupMembers;

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_factory(crate::plugins::modeling::group::GroupFactory);
    world
        .resource_mut::<CapabilityRegistry>()
        .register_factory(crate::plugins::modeling::assembly::AssemblyFactory);
    register_house_with_member_obligations(&mut world);
    let foundation = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 0.25, 0.0],
            "half_extents": [4.0, 0.25, 3.0]
        }),
    )
    .expect("foundation should be creatable");
    let wall = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 1.75, -3.0],
            "half_extents": [4.0, 1.5, 0.15]
        }),
    )
    .expect("wall should be creatable");

    let result = handle_create_assembly(
        &mut world,
        CreateAssemblyRequest {
            assembly_type: "house".into(),
            label: "Swedish Cottage".into(),
            members: vec![
                AssemblyMemberRefRequest {
                    target: foundation,
                    role: "foundation".into(),
                },
                AssemblyMemberRefRequest {
                    target: wall,
                    role: "exterior_wall".into(),
                },
            ],
            parameters: Value::Null,
            metadata: Value::Null,
            relations: Vec::new(),
        },
    )
    .expect("assembly should be creatable");
    // A member read on its own reports the role it plays in the assembly.
    let memberships = get_entity_details(&world, ElementId(wall))
        .and_then(|details| details.semantic)
        .expect("a member exposes semantic details")
        .assembly_memberships;
    assert_eq!(memberships.len(), 1);
    assert_eq!(
        (
            memberships[0].assembly_type.as_str(),
            memberships[0].role.as_str()
        ),
        ("house", "exterior_wall")
    );
    let group_id = ElementId(result.group_element_id.expect("physical group id"));
    let group_entity = find_entity_by_element_id_readonly(&world, group_id)
        .expect("physical group entity should exist");
    let members = world
        .get::<GroupMembers>(group_entity)
        .expect("physical group should have members");
    assert_eq!(
        members.member_ids,
        vec![ElementId(foundation), ElementId(wall)]
    );
    assert_eq!(handle_get_selection(&mut world), vec![group_id.0]);
}

#[cfg(feature = "model-api")]
#[test]
fn nested_assemblies_build_one_physical_tree_and_outliner_shows_every_child() {
    use crate::plugins::{
        modeling::group::GroupMembers,
        outliner::{collect_outline_forest, OutlinerKind},
    };

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_factory(crate::plugins::modeling::group::GroupFactory);
    world
        .resource_mut::<CapabilityRegistry>()
        .register_factory(crate::plugins::modeling::assembly::AssemblyFactory);
    register_house_with_member_obligations(&mut world);

    let mut child_assembly_ids = Vec::new();
    let mut child_group_ids = Vec::new();
    let mut wall_ids = Vec::new();
    for (index, cardinal) in ["East", "West", "South", "North"].into_iter().enumerate() {
        let wall_id = ElementId(
            handle_create_entity(
                &mut world,
                json!({
                    "type": "box",
                    "centre": [index as f32 * 2.0, 1.0, 0.0],
                    "half_extents": [0.5, 1.0, 0.1]
                }),
            )
            .expect("wall stand-in should be creatable"),
        );
        wall_ids.push(wall_id);
        let result = handle_create_assembly(
            &mut world,
            CreateAssemblyRequest {
                assembly_type: "house".into(),
                label: format!("{cardinal} exterior wall assembly"),
                members: vec![AssemblyMemberRefRequest {
                    target: wall_id.0,
                    role: "exterior_wall".into(),
                }],
                parameters: Value::Null,
                metadata: Value::Null,
                relations: Vec::new(),
            },
        )
        .expect("child assembly should be creatable");
        child_assembly_ids.push(ElementId(result.assembly_id));
        child_group_ids.push(ElementId(
            result.group_element_id.expect("child physical group"),
        ));
    }

    let house = handle_create_assembly(
        &mut world,
        CreateAssemblyRequest {
            assembly_type: "house".into(),
            label: "Four-wall house".into(),
            members: child_assembly_ids
                .iter()
                .map(|assembly_id| AssemblyMemberRefRequest {
                    target: assembly_id.0,
                    role: "exterior_wall".into(),
                })
                .collect(),
            parameters: Value::Null,
            metadata: Value::Null,
            relations: Vec::new(),
        },
    )
    .expect("parent assembly should be creatable");
    let house_group_id = ElementId(house.group_element_id.expect("house physical group"));
    let house_group_entity = find_entity_by_element_id_readonly(&world, house_group_id)
        .expect("house group should exist");
    assert_eq!(
        world
            .get::<GroupMembers>(house_group_entity)
            .expect("house group members")
            .member_ids,
        child_group_ids,
        "semantic assembly owners must resolve to their geometry-bearing groups"
    );

    let forest = collect_outline_forest(&mut world);
    let house_node = forest
        .iter()
        .find(|entry| entry.element_id == Some(house_group_id.0))
        .expect("physical house group should be an outliner root");
    assert_eq!(house_node.kind, OutlinerKind::Group);
    assert_eq!(house_node.children.len(), 4);
    assert_eq!(
        house_node
            .children
            .iter()
            .map(|entry| entry.label.as_str())
            .collect::<Vec<_>>(),
        vec![
            "East exterior wall assembly",
            "North exterior wall assembly",
            "South exterior wall assembly",
            "West exterior wall assembly",
        ]
    );
    for semantic_owner in child_assembly_ids
        .iter()
        .copied()
        .chain(std::iter::once(ElementId(house.assembly_id)))
    {
        assert!(
            forest
                .iter()
                .all(|entry| entry.element_id != Some(semantic_owner.0)),
            "paired semantic owners must not appear as duplicate outliner roots"
        );
    }

    for wall_id in wall_ids {
        let parents: Vec<ElementId> = world
            .iter_entities()
            .filter_map(|entity_ref| {
                let group_id = entity_ref.get::<ElementId>()?;
                let members = entity_ref.get::<GroupMembers>()?;
                members.member_ids.contains(&wall_id).then_some(*group_id)
            })
            .collect();
        assert_eq!(parents.len(), 1, "each wall must have one physical parent");
    }
}

#[cfg(feature = "model-api")]
#[test]
fn delete_entities_can_delete_group_shell_without_members() {
    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_factory(crate::plugins::modeling::group::GroupFactory);
    world
        .resource_mut::<CapabilityRegistry>()
        .register_factory(crate::plugins::modeling::assembly::AssemblyFactory);
    world
        .resource_mut::<CapabilityRegistry>()
        .register_factory(crate::plugins::modeling::assembly::RelationFactory);
    register_house_with_member_obligations(&mut world);
    let foundation = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 0.25, 0.0],
            "half_extents": [4.0, 0.25, 3.0]
        }),
    )
    .expect("foundation should be creatable");
    let wall = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 1.75, -3.0],
            "half_extents": [4.0, 1.5, 0.15]
        }),
    )
    .expect("wall should be creatable");

    let result = handle_create_assembly(
        &mut world,
        CreateAssemblyRequest {
            assembly_type: "house".into(),
            label: "Grouped members".into(),
            members: vec![
                AssemblyMemberRefRequest {
                    target: foundation,
                    role: "foundation".into(),
                },
                AssemblyMemberRefRequest {
                    target: wall,
                    role: "exterior_wall".into(),
                },
            ],
            parameters: Value::Null,
            metadata: Value::Null,
            relations: Vec::new(),
        },
    )
    .expect("assembly should be creatable");
    let group_id = result.group_element_id.expect("physical group id");
    let assembly_id = result.assembly_id;

    let deleted_count = handle_delete_entities_with_options(&mut world, vec![group_id], false)
        .expect("non-recursive delete should remove the paired aggregate shell");

    assert_eq!(deleted_count, 3);
    assert!(get_entity_snapshot(&world, ElementId(group_id)).is_none());
    assert!(
        get_entity_snapshot(&world, ElementId(assembly_id)).is_none(),
        "deleting a physical assembly group must also remove its semantic owner"
    );
    assert!(world.iter_entities().all(|entity_ref| {
        entity_ref
            .get::<crate::plugins::modeling::assembly::SemanticRelation>()
            .is_none_or(|relation| {
                relation.relation_type
                    != crate::plugins::modeling::group::ASSEMBLY_PHYSICAL_GROUP_RELATION
            })
    }));
    assert!(get_entity_snapshot(&world, ElementId(foundation)).is_some());
    assert!(get_entity_snapshot(&world, ElementId(wall)).is_some());
}

#[cfg(feature = "model-api")]
#[test]
fn preview_semantic_assembly_from_selection_expands_group_and_lists_roles() {
    use crate::capability_registry::{
        AssemblyMemberRoleDescriptor, AssemblyTypeDescriptor, DuplicateRoleGroupingPolicy,
    };
    use crate::plugins::modeling::group::GroupMembers;

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_factory(crate::plugins::modeling::group::GroupFactory);
    world
        .resource_mut::<CapabilityRegistry>()
        .register_assembly_type(AssemblyTypeDescriptor {
            assembly_type: "wall_assembly".into(),
            label: "Wall Assembly".into(),
            description: "Layered wall assembly".into(),
            expected_member_types: vec!["box".into()],
            expected_member_roles: vec!["stud".into(), "cladding".into()],
            member_role_descriptors: vec![AssemblyMemberRoleDescriptor {
                role: "stud".into(),
                duplicate_role_policy: DuplicateRoleGroupingPolicy::CollectionSlotAllowed,
                role_vocabulary_version: Some("test".into()),
            }],
            expected_relation_types: Vec::new(),
            parameter_schema: serde_json::json!({}),
            member_obligations: Vec::new(),
        });
    let stud_a = handle_create_entity(
        &mut world,
        json!({"type": "box", "centre": [0.0, 1.5, 0.0], "half_extents": [0.025, 1.5, 0.05]}),
    )
    .unwrap();
    let stud_b = handle_create_entity(
        &mut world,
        json!({"type": "box", "centre": [0.6, 1.5, 0.0], "half_extents": [0.025, 1.5, 0.05]}),
    )
    .unwrap();
    let group_id = 500;
    world.spawn((
        ElementId(group_id),
        GroupMembers {
            name: "Stud group".into(),
            member_ids: vec![ElementId(stud_a), ElementId(stud_b)],
            frame: Default::default(),
            linked_model: None,
        },
    ));

    let preview = handle_preview_semantic_assembly_from_selection(
        &mut world,
        SemanticAssemblyFromSelectionPreviewRequest {
            element_ids: vec![group_id],
            query: Some("wall".into()),
            assembly_type: Some("wall_assembly".into()),
            expand_groups: Some(true),
        },
    )
    .expect("preview should resolve group members");

    assert_eq!(preview.source_element_ids, vec![group_id]);
    assert_eq!(preview.member_element_ids, vec![stud_a, stud_b]);
    assert_eq!(
        preview.assembly_options.first().unwrap().assembly_type,
        "wall_assembly"
    );
    assert_eq!(preview.default_role.as_deref(), Some("stud"));
    let stud_role = preview
        .role_options
        .iter()
        .find(|option| option.role == "stud")
        .expect("stud role option");
    assert!(stud_role.suggested);
    assert_eq!(stud_role.duplicate_role_policy, "collection_slot_allowed");
}

#[cfg(feature = "model-api")]
#[test]
fn create_semantic_assembly_from_selection_uses_role_and_marks_members() {
    use crate::capability_registry::{
        AssemblyMemberRoleDescriptor, AssemblyTypeDescriptor, DuplicateRoleGroupingPolicy,
    };
    use crate::plugins::modeling::assembly::SemanticAssembly;
    use crate::plugins::modeling::group::GroupMembers;
    use crate::plugins::refinement::SemanticIntent;

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_factory(crate::plugins::modeling::group::GroupFactory);
    world
        .resource_mut::<CapabilityRegistry>()
        .register_assembly_type(AssemblyTypeDescriptor {
            assembly_type: "wall_assembly".into(),
            label: "Wall Assembly".into(),
            description: "Layered wall assembly".into(),
            expected_member_types: vec!["box".into()],
            expected_member_roles: vec!["stud".into(), "cladding".into()],
            member_role_descriptors: vec![AssemblyMemberRoleDescriptor {
                role: "stud".into(),
                duplicate_role_policy: DuplicateRoleGroupingPolicy::CollectionSlotAllowed,
                role_vocabulary_version: Some("test".into()),
            }],
            expected_relation_types: Vec::new(),
            parameter_schema: serde_json::json!({}),
            member_obligations: Vec::new(),
        });
    let stud_a = handle_create_entity(
        &mut world,
        json!({"type": "box", "centre": [0.0, 1.5, 0.0], "half_extents": [0.025, 1.5, 0.05]}),
    )
    .unwrap();
    let stud_b = handle_create_entity(
        &mut world,
        json!({"type": "box", "centre": [0.6, 1.5, 0.0], "half_extents": [0.025, 1.5, 0.05]}),
    )
    .unwrap();

    let result = handle_create_semantic_assembly_from_selection(
        &mut world,
        CreateSemanticAssemblyFromSelectionRequest {
            assembly_type: "wall_assembly".into(),
            member_role: "stud".into(),
            label: Some("North wall studs".into()),
            element_ids: vec![stud_a, stud_b],
            expand_groups: Some(true),
            annotate_members: Some(true),
            component_role: None,
            parameters: Value::Null,
            metadata: Value::Null,
        },
    )
    .expect("semantic assembly should be created");

    assert_eq!(result.assembly_type, "wall_assembly");
    assert_eq!(result.member_role, "stud");
    assert_eq!(result.member_element_ids, vec![stud_a, stud_b]);
    assert_eq!(result.annotated_member_ids, vec![stud_a, stud_b]);
    assert!(result.group_element_id.is_some());

    let assembly_entity =
        find_entity_by_element_id_readonly(&world, ElementId(result.assembly_id)).unwrap();
    let assembly = world
        .get::<SemanticAssembly>(assembly_entity)
        .expect("semantic assembly component");
    assert_eq!(assembly.assembly_type, "wall_assembly");
    assert_eq!(assembly.members.len(), 2);
    assert!(assembly.members.iter().all(|member| member.role == "stud"));
    assert_eq!(
        assembly.metadata["creation_mode"],
        json!("bottom_up_selection")
    );

    let group_entity = find_entity_by_element_id_readonly(
        &world,
        ElementId(result.group_element_id.expect("group id")),
    )
    .unwrap();
    let group = world
        .get::<GroupMembers>(group_entity)
        .expect("physical group");
    assert_eq!(group.member_ids, vec![ElementId(stud_a), ElementId(stud_b)]);

    for member_id in [stud_a, stud_b] {
        let entity = find_entity_by_element_id_readonly(&world, ElementId(member_id)).unwrap();
        let intent = world.get::<SemanticIntent>(entity).unwrap();
        assert_eq!(intent.parameters["component_role"], json!("stud"));
    }
}

#[cfg(feature = "model-api")]
#[test]
fn create_semantic_assembly_from_selection_rejects_invalid_role() {
    use crate::capability_registry::AssemblyTypeDescriptor;

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_assembly_type(AssemblyTypeDescriptor {
            assembly_type: "wall_assembly".into(),
            label: "Wall Assembly".into(),
            description: "Layered wall assembly".into(),
            expected_member_types: vec!["box".into()],
            expected_member_roles: vec!["stud".into()],
            member_role_descriptors: Vec::new(),
            expected_relation_types: Vec::new(),
            parameter_schema: serde_json::json!({}),
            member_obligations: Vec::new(),
        });
    let box_id = handle_create_entity(
        &mut world,
        json!({"type": "box", "centre": [0.0, 0.5, 0.0], "half_extents": [0.1, 0.5, 0.1]}),
    )
    .unwrap();

    let error = handle_create_semantic_assembly_from_selection(
        &mut world,
        CreateSemanticAssemblyFromSelectionRequest {
            assembly_type: "wall_assembly".into(),
            member_role: "roof_tile".into(),
            label: None,
            element_ids: vec![box_id],
            expand_groups: None,
            annotate_members: None,
            component_role: None,
            parameters: Value::Null,
            metadata: Value::Null,
        },
    )
    .expect_err("invalid role should be rejected");

    assert!(error.contains("Role 'roof_tile' is not valid"));
}

#[cfg(feature = "model-api")]
#[test]
fn create_assembly_group_moves_members_as_a_unit() {
    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_factory(crate::plugins::modeling::group::GroupFactory);
    register_house_with_member_obligations(&mut world);
    let foundation = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 0.25, 0.0],
            "half_extents": [4.0, 0.25, 3.0]
        }),
    )
    .expect("foundation should be creatable");
    let wall = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 1.75, -3.0],
            "half_extents": [4.0, 1.5, 0.15]
        }),
    )
    .expect("wall should be creatable");
    let result = handle_create_assembly(
        &mut world,
        CreateAssemblyRequest {
            assembly_type: "house".into(),
            label: "Swedish Cottage".into(),
            members: vec![
                AssemblyMemberRefRequest {
                    target: foundation,
                    role: "foundation".into(),
                },
                AssemblyMemberRefRequest {
                    target: wall,
                    role: "exterior_wall".into(),
                },
            ],
            parameters: Value::Null,
            metadata: Value::Null,
            relations: Vec::new(),
        },
    )
    .expect("assembly should be creatable");
    let group_id = result.group_element_id.expect("physical group id");

    handle_transform(
        &mut world,
        TransformToolRequest {
            element_ids: vec![group_id],
            operation: "move".into(),
            axis: None,
            value: json!([10.0, 0.0, 2.0]),
            pivot: None,
        },
    )
    .expect("physical group should transform");

    assert_eq!(
        get_entity_snapshot(&world, ElementId(foundation)).unwrap()["centre"],
        json!([10.0, 0.25, 2.0])
    );
    assert_eq!(
        get_entity_snapshot(&world, ElementId(wall)).unwrap()["centre"],
        json!([10.0, 1.75, -1.0])
    );
}

#[cfg(feature = "model-api")]
#[test]
fn set_selection_honours_the_named_member_instead_of_its_group_at_root() {
    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_factory(crate::plugins::modeling::group::GroupFactory);
    register_house_with_member_obligations(&mut world);
    let foundation = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 0.25, 0.0],
            "half_extents": [4.0, 0.25, 3.0]
        }),
    )
    .expect("foundation should be creatable");
    let wall = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 1.75, -3.0],
            "half_extents": [4.0, 1.5, 0.15]
        }),
    )
    .expect("wall should be creatable");
    let result = handle_create_assembly(
        &mut world,
        CreateAssemblyRequest {
            assembly_type: "house".into(),
            label: "Swedish Cottage".into(),
            members: vec![
                AssemblyMemberRefRequest {
                    target: foundation,
                    role: "foundation".into(),
                },
                AssemblyMemberRefRequest {
                    target: wall,
                    role: "exterior_wall".into(),
                },
            ],
            parameters: Value::Null,
            metadata: Value::Null,
            relations: Vec::new(),
        },
    )
    .expect("assembly should be creatable");
    let group_id = result.group_element_id.expect("physical group id");

    // The caller named the foundation by id. Promoting that to the enclosing
    // house group — as a viewport raycast would — made every group, wall and
    // opening in a model impossible to address over the API.
    let selected = handle_set_selection(&mut world, vec![foundation])
        .expect("a named member should be selectable");

    assert_eq!(selected, vec![foundation]);
    assert_eq!(handle_get_selection(&mut world), vec![foundation]);

    let selected = handle_set_selection(&mut world, vec![group_id])
        .expect("the group itself should still be selectable");
    assert_eq!(selected, vec![group_id]);
}

#[cfg(feature = "model-api")]
#[test]
fn list_subobjects_returns_generated_box_faces_and_edges() {
    let mut world = init_model_api_test_world();
    let element_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 0.5, 0.0],
            "half_extents": [1.0, 0.5, 2.0]
        }),
    )
    .expect("box should be creatable");

    let subobjects =
        handle_list_subobjects(&mut world, element_id).expect("box subobjects should be listed");
    let face_count = subobjects
        .iter()
        .filter(|info| matches!(info.reference, SelectableSubobjectRef::Face { .. }))
        .count();
    let edge_count = subobjects
        .iter()
        .filter(|info| matches!(info.reference, SelectableSubobjectRef::Edge { .. }))
        .count();

    assert_eq!(face_count, 6);
    assert_eq!(edge_count, 12);
    assert!(subobjects.iter().any(|info| matches!(
        &info.reference,
        SelectableSubobjectRef::Face {
            face: GeneratedFaceRef::BoxFace {
                axis: 1,
                positive: true
            },
            ..
        }
    )));
}

#[cfg(feature = "model-api")]
#[test]
fn expand_subobject_selection_returns_bounding_edges_and_connected_faces() {
    let mut world = init_model_api_test_world();
    let element_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 0.5, 0.0],
            "half_extents": [1.0, 0.5, 2.0]
        }),
    )
    .expect("box should be creatable");
    let face = SelectableSubobjectRef::Face {
        element_id,
        face: GeneratedFaceRef::BoxFace {
            axis: 1,
            positive: true,
        },
    };

    let bounding_edges =
        handle_expand_subobject_selection(&mut world, face.clone(), "bounding_edges")
            .expect("face should expand to bounding edges");

    assert_eq!(bounding_edges.len(), 4);
    let first_edge = bounding_edges
        .iter()
        .find_map(|reference| match reference {
            SelectableSubobjectRef::Edge { edge, .. } => Some(edge.clone()),
            _ => None,
        })
        .expect("at least one edge ref");
    let connected_faces = handle_expand_subobject_selection(
        &mut world,
        SelectableSubobjectRef::Edge {
            element_id,
            edge: first_edge,
        },
        "connected_faces",
    )
    .expect("edge should expand to connected faces");

    assert_eq!(connected_faces.len(), 2);
    assert!(connected_faces.contains(&face));
}

#[cfg(feature = "model-api")]
fn first_top_edge(world: &mut World, element_id: u64) -> SelectableSubobjectRef {
    handle_expand_subobject_selection(
        world,
        SelectableSubobjectRef::Face {
            element_id,
            face: GeneratedFaceRef::BoxFace {
                axis: 1,
                positive: true,
            },
        },
        "bounding_edges",
    )
    .expect("face should expand to edges")
    .into_iter()
    .find(|reference| matches!(reference, SelectableSubobjectRef::Edge { .. }))
    .expect("edge ref should exist")
}

#[cfg(feature = "model-api")]
fn edge_hidden_in_listing(
    world: &mut World,
    element_id: u64,
    edge_ref: &SelectableSubobjectRef,
) -> bool {
    handle_list_subobjects(world, element_id)
        .expect("subobjects should list")
        .into_iter()
        .find(|info| &info.reference == edge_ref)
        .expect("edge should remain addressable")
        .hidden
}

#[cfg(feature = "model-api")]
#[test]
fn subobject_edge_hide_show_uses_display_override_plan() {
    let mut world = init_model_api_test_world();
    let element_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 0.5, 0.0],
            "half_extents": [1.0, 0.5, 2.0]
        }),
    )
    .expect("box should be creatable");
    let edge = first_top_edge(&mut world, element_id);

    let result = handle_apply_subobject_edit(
        &mut world,
        edge.clone(),
        "hide".to_string(),
        json!({ "hidden": true }),
    )
    .expect("hide should apply");

    assert!(result.applied);
    assert_eq!(result.edit_plan_kind, "generated_edge_display_override");
    assert!(edge_hidden_in_listing(&mut world, element_id, &edge));
    let listing = handle_list_subobjects(&mut world, element_id).unwrap();
    let hidden_info = listing
        .iter()
        .find(|info| info.reference == edge)
        .expect("hidden edge should stay listed by stable ref");
    assert!(!hidden_info.selectable);
    assert!(hidden_info.supports_visibility_override);

    let result = handle_apply_subobject_edit(
        &mut world,
        edge.clone(),
        "show".to_string(),
        json!({ "hidden": false }),
    )
    .expect("show should apply");

    assert!(result.applied);
    assert!(!edge_hidden_in_listing(&mut world, element_id, &edge));
}

#[cfg(feature = "model-api")]
#[test]
fn subobject_edge_visibility_override_is_undoable() {
    let mut world = init_model_api_test_world();
    let element_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 0.5, 0.0],
            "half_extents": [1.0, 0.5, 2.0]
        }),
    )
    .expect("box should be creatable");
    let edge = first_top_edge(&mut world, element_id);

    handle_apply_subobject_edit(&mut world, edge.clone(), "hide".to_string(), json!({}))
        .expect("hide should apply");
    assert!(edge_hidden_in_listing(&mut world, element_id, &edge));

    world.resource_mut::<PendingCommandQueue>().queue_undo();
    apply_pending_history_commands(&mut world);
    assert!(!edge_hidden_in_listing(&mut world, element_id, &edge));

    world.resource_mut::<PendingCommandQueue>().queue_redo();
    apply_pending_history_commands(&mut world);
    assert!(edge_hidden_in_listing(&mut world, element_id, &edge));
}

#[cfg(feature = "model-api")]
#[test]
fn subobject_edge_visibility_override_survives_project_reload() {
    let mut world = init_model_api_test_world();
    let element_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 0.5, 0.0],
            "half_extents": [1.0, 0.5, 2.0]
        }),
    )
    .expect("box should be creatable");
    let edge = first_top_edge(&mut world, element_id);
    handle_apply_subobject_edit(&mut world, edge.clone(), "hide".to_string(), json!({}))
        .expect("hide should apply");

    let tempdir = tempfile::tempdir().expect("tempdir");
    let path = tempdir.path().join("hidden-edge.talos3d");
    handle_save_project(&mut world, path.to_str().unwrap()).expect("project should save");

    let mut reloaded = init_model_api_test_world();
    handle_load_project(&mut reloaded, path.to_str().unwrap()).expect("project should load");

    assert!(edge_hidden_in_listing(&mut reloaded, element_id, &edge));
}

#[cfg(feature = "model-api")]
#[test]
fn subobject_selection_round_trips_stable_refs() {
    let mut world = init_model_api_test_world();
    let element_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 0.5, 0.0],
            "half_extents": [1.0, 0.5, 2.0]
        }),
    )
    .expect("box should be creatable");
    let reference = SelectableSubobjectRef::Face {
        element_id,
        face: GeneratedFaceRef::BoxFace {
            axis: 0,
            positive: false,
        },
    };

    let json = serde_json::to_value(&reference).expect("subobject ref should serialize");
    let restored: SelectableSubobjectRef =
        serde_json::from_value(json).expect("subobject ref should deserialize");
    assert_eq!(restored, reference);

    let selected = handle_set_subobject_selection(&mut world, vec![reference.clone()])
        .expect("valid face ref should be selectable");
    assert_eq!(selected, vec![reference.clone()]);
    assert_eq!(handle_get_subobject_selection(&mut world), vec![reference]);
}

#[cfg(feature = "model-api")]
#[test]
fn subobject_edge_move_reports_structured_unsupported_plan() {
    let mut world = init_model_api_test_world();
    let element_id = handle_create_entity(
        &mut world,
        json!({
            "type": "box",
            "centre": [0.0, 0.5, 0.0],
            "half_extents": [1.0, 0.5, 2.0]
        }),
    )
    .expect("box should be creatable");
    let edge = handle_expand_subobject_selection(
        &mut world,
        SelectableSubobjectRef::Face {
            element_id,
            face: GeneratedFaceRef::BoxFace {
                axis: 1,
                positive: true,
            },
        },
        "bounding_edges",
    )
    .expect("face should expand to edges")
    .into_iter()
    .find(|reference| matches!(reference, SelectableSubobjectRef::Edge { .. }))
    .expect("edge ref should exist");

    let result = handle_apply_subobject_edit(
        &mut world,
        edge,
        "move".to_string(),
        json!({ "delta": [1.0, 0.0, 0.0] }),
    )
    .expect("valid edge ref should produce an edit-plan response");

    assert!(!result.applied);
    assert_eq!(result.edit_plan_kind, "edge_edit_plan_missing");
    assert!(result
        .unsupported_reason
        .as_deref()
        .unwrap_or_default()
        .contains("representation-specific generated-edge edit plan"));
}

/// A bare house (no resolved sub-structure) cannot be previewed as a clean
/// commit when skipping straight to Detailed — every in-force member
/// obligation surfaces as a missing input and an error finding.
#[cfg(feature = "model-api")]
#[test]
fn preview_promotion_blocks_bare_assembly_skipping_to_detailed() {
    let mut world = init_model_api_test_world();
    register_house_with_member_obligations(&mut world);
    spawn_house_assembly(&mut world, 500, Vec::new());

    let result = handle_preview_promotion(
        &mut world,
        500,
        "Detailed".to_string(),
        None,
        serde_json::json!({}),
    )
    .expect("preview should produce a plan even when blocked");

    assert!(
        !result.plan.can_commit,
        "bare house promoted across levels must not be committable"
    );
    assert_eq!(
        result.plan.missing_inputs.len(),
        3,
        "all three member obligations are in force at Detailed"
    );
    assert!(result
        .plan
        .missing_inputs
        .iter()
        .any(|m| m.contains("house_has_foundation")));
    // Constructible+ obligations escalate to error severity.
    assert!(result.findings.iter().any(|f| f.severity == "error"));
}

/// A bare house promoted to FabricationReady is likewise blocked.
#[cfg(feature = "model-api")]
#[test]
fn promote_refinement_rejects_bluff_assembly_to_fabrication_ready() {
    use crate::plugins::refinement::RefinementStateComponent;

    let mut world = init_model_api_test_world();
    register_house_with_member_obligations(&mut world);
    spawn_house_assembly(&mut world, 510, Vec::new());

    let error = handle_promote_refinement(
        &mut world,
        510,
        "FabricationReady".to_string(),
        None,
        serde_json::json!({}),
    )
    .expect_err("bare house promotion must be rejected by the anti-bluff gate");

    assert!(error.contains("unmet member obligation"));

    // The commit must not have mutated state.
    let entity = find_entity_by_element_id_readonly(&world, ElementId(510))
        .expect("assembly entity should still exist");
    let state = world
        .get::<RefinementStateComponent>(entity)
        .map(|c| c.state)
        .unwrap_or_default();
    assert_eq!(
        state,
        crate::plugins::refinement::RefinementState::Conceptual,
        "rejected promotion must leave the assembly at its original state"
    );
}

/// A fully authored house — foundation, exterior wall, and roof all resolved to
/// the target state — promotes cleanly.
#[cfg(feature = "model-api")]
#[test]
fn promote_refinement_allows_fully_authored_assembly() {
    use crate::plugins::refinement::{RefinementState, RefinementStateComponent};

    let mut world = init_model_api_test_world();
    register_house_with_member_obligations(&mut world);
    spawn_member(&mut world, 601, RefinementState::Detailed);
    spawn_member(&mut world, 602, RefinementState::Detailed);
    spawn_member(&mut world, 603, RefinementState::Detailed);
    spawn_house_assembly(
        &mut world,
        600,
        vec![
            ("foundation", 601),
            ("exterior_wall", 602),
            ("roof_element", 603),
        ],
    );

    let preview = handle_preview_promotion(
        &mut world,
        600,
        "Detailed".to_string(),
        None,
        serde_json::json!({}),
    )
    .expect("preview should succeed");
    assert!(
        preview.plan.can_commit,
        "fully authored house should be committable"
    );
    assert!(preview.plan.missing_inputs.is_empty());

    let result = handle_promote_refinement(
        &mut world,
        600,
        "Detailed".to_string(),
        None,
        serde_json::json!({}),
    )
    .expect("fully authored house promotion should succeed");
    assert_eq!(result.new_state, "Detailed");

    let entity = find_entity_by_element_id_readonly(&world, ElementId(600)).unwrap();
    assert_eq!(
        world
            .get::<RefinementStateComponent>(entity)
            .map(|c| c.state),
        Some(RefinementState::Detailed)
    );
}

/// Members that exist but have not themselves been resolved to the target state
/// do not satisfy a `member_tracks_target_state` obligation.
#[cfg(feature = "model-api")]
#[test]
fn promote_refinement_rejects_assembly_with_underresolved_members() {
    use crate::plugins::refinement::RefinementState;

    let mut world = init_model_api_test_world();
    register_house_with_member_obligations(&mut world);
    // Present in the right roles, but only at Conceptual.
    spawn_member(&mut world, 701, RefinementState::Conceptual);
    spawn_member(&mut world, 702, RefinementState::Conceptual);
    spawn_member(&mut world, 703, RefinementState::Conceptual);
    spawn_house_assembly(
        &mut world,
        700,
        vec![
            ("foundation", 701),
            ("exterior_wall", 702),
            ("roof_element", 703),
        ],
    );

    let error = handle_promote_refinement(
        &mut world,
        700,
        "Detailed".to_string(),
        None,
        serde_json::json!({}),
    )
    .expect_err("under-resolved members must not satisfy a tracking obligation");
    assert!(error.contains("resolved to at least Detailed"));
}

#[cfg(feature = "model-api")]
#[test]
fn assembly_pattern_draft_round_trip_with_gap_and_source_refs() {
    let mut world = init_model_api_test_world();
    seed_recipe_draft_corpus(&mut world);

    let saved = save_assembly_pattern_draft_fixture(&mut world, None, Some("installed"));
    assert_eq!(saved.status, "installed");
    assert_eq!(saved.target_types, vec!["wall_assembly".to_string()]);
    assert_eq!(
        saved.source_passage_refs,
        vec!["SE/rainscreen_wall".to_string()]
    );

    let fetched =
        handle_get_assembly_pattern_draft(&world, saved.id.clone()).expect("draft should load");
    assert_eq!(fetched.id, saved.id);
    assert_eq!(fetched.gap_id, saved.gap_id);
    assert_eq!(fetched.layers.len(), 3);

    let filtered = handle_list_assembly_pattern_drafts(
        &world,
        Some("wall_assembly".into()),
        Some("installed".into()),
    )
    .expect("list_assembly_pattern_drafts should succeed");
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].id, saved.id);
}

#[cfg(feature = "model-api")]
#[test]
fn material_assignment_round_trips_layer_sets() {
    let mut world = init_model_api_test_world();
    world.spawn((
        ElementId(42),
        BoxPrimitive {
            centre: Vec3::ZERO,
            half_extents: Vec3::ONE,
        },
        ShapeRotation::default(),
    ));
    world
        .resource_mut::<crate::plugins::materials::MaterialRegistry>()
        .upsert(MaterialDef {
            id: "oak_finish".to_string(),
            name: "Oak Finish".to_string(),
            ..Default::default()
        });

    let assignment = MaterialAssignment::LayerSet(crate::plugins::materials::MaterialLayerSet {
        layers: vec![
            crate::plugins::materials::MaterialLayer {
                name: Some("structure".to_string()),
                thickness_mm: Some(45.0),
                binding: crate::plugins::materials::MaterialBinding {
                    spec: None,
                    render: Some(crate::plugins::materials::material_def_asset_id(
                        "oak_finish",
                    )),
                    mapping: None,
                },
            },
            crate::plugins::materials::MaterialLayer {
                name: Some("finish".to_string()),
                thickness_mm: Some(12.5),
                binding: crate::plugins::materials::MaterialBinding::default(),
            },
        ],
    });

    let updated = handle_set_material_assignment(
        &mut world,
        SetMaterialAssignmentRequest {
            element_ids: vec![42],
            assignment: assignment.clone(),
        },
    )
    .expect("set_material_assignment should accept layer sets");
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0].assignment, Some(assignment.clone()));

    let fetched =
        handle_get_material_assignment(&world, 42).expect("get_material_assignment works");
    assert_eq!(fetched.assignment, Some(assignment));
}

#[cfg(feature = "model-api")]
#[test]
fn assign_material_uses_existing_registry_material() {
    let mut world = init_model_api_test_world();
    world.spawn((
        ElementId(42),
        BoxPrimitive {
            centre: Vec3::ZERO,
            half_extents: Vec3::ONE,
        },
        ShapeRotation::default(),
    ));
    world
        .resource_mut::<crate::plugins::materials::MaterialRegistry>()
        .upsert(MaterialDef {
            id: "oak_finish".to_string(),
            name: "Oak Finish".to_string(),
            ..Default::default()
        });

    let assigned = handle_assign_material(
        &mut world,
        AssignMaterialRequest {
            element_ids: vec![42],
            material_id: Some("oak_finish".to_string()),
            name: None,
            base_color: None,
            perceptual_roughness: None,
            metallic: None,
            base_color_texture: None,
            normal_map_texture: None,
            metallic_roughness_texture: None,
            emissive_texture: None,
            occlusion_texture: None,
        },
    )
    .expect("assign_material should accept existing registry material ids");

    assert_eq!(assigned.material_id, "oak_finish");
    assert!(!assigned.created_material);
    assert_eq!(assigned.assignments.len(), 1);
    assert_eq!(
        assigned.assignments[0].assignment,
        Some(MaterialAssignment::new("oak_finish"))
    );
}

#[cfg(feature = "model-api")]
#[test]
fn assign_material_can_create_color_material() {
    let mut world = init_model_api_test_world();
    world.spawn((
        ElementId(42),
        BoxPrimitive {
            centre: Vec3::ZERO,
            half_extents: Vec3::ONE,
        },
        ShapeRotation::default(),
    ));

    let assigned = handle_assign_material(
        &mut world,
        AssignMaterialRequest {
            element_ids: vec![42],
            material_id: Some("project.paint.deep_green".to_string()),
            name: Some("Deep Green Paint".to_string()),
            base_color: Some([0.05, 0.26, 0.18, 1.0]),
            perceptual_roughness: Some(0.72),
            metallic: Some(0.0),
            base_color_texture: None,
            normal_map_texture: None,
            metallic_roughness_texture: None,
            emissive_texture: None,
            occlusion_texture: None,
        },
    )
    .expect("assign_material should create and assign ad hoc color materials");

    assert_eq!(assigned.material_id, "project.paint.deep_green");
    assert!(assigned.created_material);
    assert_eq!(
        assigned.assignments[0].assignment,
        Some(MaterialAssignment::new("project.paint.deep_green"))
    );
    let material = world
        .resource::<crate::plugins::materials::MaterialRegistry>()
        .get("project.paint.deep_green")
        .expect("color material should be inserted into registry");
    assert_eq!(material.name, "Deep Green Paint");
    assert_eq!(material.base_color, [0.05, 0.26, 0.18, 1.0]);
    assert_eq!(material.perceptual_roughness, 0.72);
}

#[cfg(feature = "model-api")]
#[test]
fn assign_material_can_create_asset_textured_material() {
    let mut world = init_model_api_test_world();
    world.spawn((
        ElementId(42),
        BoxPrimitive {
            centre: Vec3::ZERO,
            half_extents: Vec3::ONE,
        },
        ShapeRotation::default(),
    ));

    let assigned = handle_assign_material(
        &mut world,
        AssignMaterialRequest {
            element_ids: vec![42],
            material_id: Some("project.brick.textured".to_string()),
            name: Some("Textured Brick".to_string()),
            base_color: Some([0.72, 0.31, 0.22, 1.0]),
            perceptual_roughness: Some(0.9),
            metallic: None,
            base_color_texture: Some(AssignMaterialTextureRef {
                asset: Some(AssignMaterialAssetTextureRef {
                    path: "textures/brick_albedo.ktx2".to_string(),
                }),
                embedded: None,
            }),
            normal_map_texture: None,
            metallic_roughness_texture: Some(AssignMaterialTextureRef {
                asset: Some(AssignMaterialAssetTextureRef {
                    path: "textures/brick_orm.png".to_string(),
                }),
                embedded: None,
            }),
            emissive_texture: None,
            occlusion_texture: None,
        },
    )
    .expect("assign_material should create textured registry materials");

    assert_eq!(assigned.material_id, "project.brick.textured");
    assert_eq!(
        assigned.assignments[0].assignment,
        Some(MaterialAssignment::new("project.brick.textured"))
    );
    let material = world
        .resource::<crate::plugins::materials::MaterialRegistry>()
        .get("project.brick.textured")
        .expect("textured material should be inserted into registry");
    assert_eq!(
        material.base_color_texture,
        Some(crate::plugins::materials::TextureRef::AssetPath {
            path: "textures/brick_albedo.ktx2".to_string()
        })
    );
    assert_eq!(
        material.metallic_roughness_texture,
        Some(crate::plugins::materials::TextureRef::AssetPath {
            path: "textures/brick_orm.png".to_string()
        })
    );
}

#[cfg(feature = "model-api")]
#[test]
fn texture_mapping_tools_update_material_defaults() {
    let mut world = init_model_api_test_world();
    world
        .resource_mut::<crate::plugins::materials::MaterialRegistry>()
        .upsert(MaterialDef {
            id: "project.cedar".to_string(),
            name: "Project Cedar".to_string(),
            ..Default::default()
        });

    let updated = handle_update_texture_mapping(
        &mut world,
        UpdateTextureMappingRequest {
            material_id: Some("project.cedar".to_string()),
            element_id: None,
            mapping: TextureMappingDto {
                projection: "uv".to_string(),
                uv_scale: [0.25, 0.5],
                uv_offset: [0.1, 0.2],
                uv_rotation_deg: 90.0,
                flip_u: true,
                flip_v: false,
                blend_sharpness: 4.0,
            },
        },
    )
    .expect("material mapping should update");

    assert_eq!(updated.target, "material");
    assert_eq!(updated.source, "material_default");
    assert!(updated.renderer_supported);
    assert_eq!(updated.mapping.uv_scale, [0.25, 0.5]);
    assert_eq!(updated.mapping.uv_offset, [0.1, 0.2]);
    assert_eq!(updated.mapping.uv_rotation_deg, 90.0);
    assert!(updated.mapping.flip_u);

    let fetched = handle_get_texture_mapping(
        &world,
        GetTextureMappingRequest {
            material_id: Some("project.cedar".to_string()),
            element_id: None,
        },
    )
    .expect("material mapping should be inspectable");
    assert_eq!(fetched, updated);

    let reset = handle_reset_texture_mapping(
        &mut world,
        ResetTextureMappingRequest {
            material_id: Some("project.cedar".to_string()),
            element_id: None,
        },
    )
    .expect("material mapping should reset");
    assert_eq!(reset.mapping.uv_scale, [1.0, 1.0]);
    assert_eq!(reset.mapping.uv_offset, [0.0, 0.0]);
    assert_eq!(reset.mapping.uv_rotation_deg, 0.0);
    assert!(!reset.mapping.flip_u);
}

#[cfg(feature = "model-api")]
#[test]
fn texture_mapping_tools_update_assignment_override() {
    let mut world = init_model_api_test_world();
    world
        .resource_mut::<crate::plugins::materials::MaterialRegistry>()
        .upsert(MaterialDef {
            id: "project.cedar".to_string(),
            name: "Project Cedar".to_string(),
            ..Default::default()
        });
    world.spawn((
        ElementId(42),
        BoxPrimitive {
            centre: Vec3::ZERO,
            half_extents: Vec3::ONE,
        },
        ShapeRotation::default(),
        MaterialAssignment::new("project.cedar"),
    ));

    let updated = handle_update_texture_mapping(
        &mut world,
        UpdateTextureMappingRequest {
            material_id: None,
            element_id: Some(42),
            mapping: TextureMappingDto {
                projection: "uv".to_string(),
                uv_scale: [2.0, 3.0],
                uv_offset: [0.0, 0.25],
                uv_rotation_deg: 270.0,
                flip_u: false,
                flip_v: true,
                blend_sharpness: 4.0,
            },
        },
    )
    .expect("assignment mapping should update");

    assert_eq!(updated.target, "element");
    assert_eq!(updated.material_id.as_deref(), Some("project.cedar"));
    assert_eq!(updated.source, "assignment_override");
    assert_eq!(updated.mapping.uv_scale, [2.0, 3.0]);
    assert!(updated.mapping.flip_v);
    assert_eq!(
        world
            .resource::<crate::plugins::materials::MaterialRegistry>()
            .get("project.cedar")
            .expect("material exists")
            .uv_scale,
        [1.0, 1.0],
        "assignment override must not mutate the shared material"
    );

    let reset = handle_reset_texture_mapping(
        &mut world,
        ResetTextureMappingRequest {
            material_id: None,
            element_id: Some(42),
        },
    )
    .expect("assignment mapping should reset");
    assert_eq!(reset.source, "material_default");
    assert_eq!(reset.mapping.uv_scale, [1.0, 1.0]);
}

#[cfg(feature = "model-api")]
#[test]
fn texture_mapping_reports_unsupported_projection_and_uv_diagnostics() {
    let mut world = init_model_api_test_world();
    world
        .resource_mut::<crate::plugins::materials::MaterialRegistry>()
        .upsert(MaterialDef {
            id: "project.cedar".to_string(),
            name: "Project Cedar".to_string(),
            ..Default::default()
        });
    let mut mesh = Mesh::new(
        bevy::mesh::PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::default(),
    );
    mesh.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.0, 0.0]; 3]);
    let mesh_handle = world.resource_mut::<Assets<Mesh>>().add(mesh);
    world.spawn((
        ElementId(42),
        MaterialAssignment::new("project.cedar"),
        Mesh3d(mesh_handle),
    ));

    let updated = handle_update_texture_mapping(
        &mut world,
        UpdateTextureMappingRequest {
            material_id: Some("project.cedar".to_string()),
            element_id: None,
            mapping: TextureMappingDto {
                projection: "triplanar".to_string(),
                uv_scale: [1.0, 1.0],
                uv_offset: [0.0, 0.0],
                uv_rotation_deg: 0.0,
                flip_u: false,
                flip_v: false,
                blend_sharpness: 8.0,
            },
        },
    )
    .expect("unsupported projection should still be authored");
    assert!(!updated.renderer_supported);
    assert!(updated
        .renderer_note
        .as_deref()
        .unwrap_or_default()
        .contains("not yet rendered"));

    let entity_mapping = handle_get_texture_mapping(
        &world,
        GetTextureMappingRequest {
            material_id: None,
            element_id: Some(42),
        },
    )
    .expect("entity mapping should be inspectable");
    assert_eq!(entity_mapping.source, "material_default");
    let diagnostics = entity_mapping
        .uv_diagnostics
        .expect("entity target should include uv diagnostics");
    assert!(diagnostics.has_uv0);
    assert!(diagnostics.degenerate);
    assert!(diagnostics
        .messages
        .iter()
        .any(|message| message.contains("identical")));
}

#[cfg(feature = "model-api")]
#[test]
fn bim_material_layered_definition_default_resolves_for_occurrence() {
    let mut world = init_model_api_test_world();
    let definition = handle_create_definition(&mut world, make_rect_extrusion_request())
        .expect("definition should be created");

    let assigned = handle_bim_material_assign_layered(
        &mut world,
        BimMaterialAssignLayeredRequest {
            definition_id: Some(definition.definition_id.clone()),
            element_id: None,
            layers: vec![
                BimMaterialLayerInput {
                    material: "mat.gypsum.standard_12_5mm".into(),
                    thickness_m: 0.0125,
                    function: Some("finish".into()),
                    is_ventilated: None,
                    label: Some("Interior gypsum".into()),
                },
                BimMaterialLayerInput {
                    material: "mat.insulation.mineral_wool".into(),
                    thickness_m: 0.15,
                    function: Some("insulation".into()),
                    is_ventilated: Some(false),
                    label: None,
                },
            ],
            total_thickness_param: Some("depth".into()),
        },
    )
    .expect("layered assignment should succeed");
    assert_eq!(assigned["target"], json!("definition"));
    assert_eq!(assigned["prior"], Value::Null);
    assert_eq!(assigned["assignment"]["kind"], json!("layer_set"));
    assert_eq!(
        assigned["assignment"]["layers"][0]["function"],
        json!("finish")
    );
    assert_eq!(
        assigned["assignment"]["total_thickness_param"],
        json!("depth")
    );

    let occurrence_id = handle_place_occurrence(
        &mut world,
        json!({ "definition_id": definition.definition_id, "label": "Wall1" }),
    )
    .expect("occurrence should be placed");
    let effective = handle_bim_material_get_effective(
        &mut world,
        BimMaterialGetEffectiveRequest {
            definition_id: None,
            element_id: Some(occurrence_id),
        },
    )
    .expect("effective material should resolve");
    assert_eq!(effective["source"], json!("definition"));
    assert_eq!(effective["assignment"]["kind"], json!("layer_set"));
}

#[cfg(feature = "model-api")]
#[test]
fn bim_material_constituent_override_wins_over_definition_default() {
    let mut world = init_model_api_test_world();
    let definition = handle_create_definition(&mut world, make_rect_extrusion_request())
        .expect("definition should be created");
    handle_bim_material_assign_layered(
        &mut world,
        BimMaterialAssignLayeredRequest {
            definition_id: Some(definition.definition_id.clone()),
            element_id: None,
            layers: vec![BimMaterialLayerInput {
                material: "mat.concrete.c25_30".into(),
                thickness_m: 0.2,
                function: Some("structural".into()),
                is_ventilated: None,
                label: None,
            }],
            total_thickness_param: None,
        },
    )
    .expect("definition default should be assigned");

    let occurrence_id = handle_place_occurrence(
        &mut world,
        json!({ "definition_id": definition.definition_id, "label": "Wall1" }),
    )
    .expect("occurrence should be placed");
    let assigned = handle_bim_material_assign_constituents(
        &mut world,
        BimMaterialAssignConstituentsRequest {
            definition_id: None,
            element_id: Some(occurrence_id),
            constituents: vec![
                BimMaterialConstituentInput {
                    material: "mat.concrete.c25_30".into(),
                    fraction: 0.95,
                    label: Some("Concrete".into()),
                },
                BimMaterialConstituentInput {
                    material: "mat.steel.rebar_b500b".into(),
                    fraction: 0.05,
                    label: Some("Rebar".into()),
                },
            ],
        },
    )
    .expect("constituent override should be assigned");
    assert_eq!(assigned["target"], json!("element"));
    assert_eq!(assigned["prior"], Value::Null);

    let effective = handle_bim_material_get_effective(
        &mut world,
        BimMaterialGetEffectiveRequest {
            definition_id: None,
            element_id: Some(occurrence_id),
        },
    )
    .expect("effective material should resolve");
    assert_eq!(effective["source"], json!("override"));
    assert_eq!(effective["assignment"]["kind"], json!("constituent_set"));
    assert_eq!(
        effective["assignment"]["constituents"][1]["label"],
        json!("Rebar")
    );
}

#[cfg(feature = "model-api")]
#[test]
fn bim_material_assignment_rejects_invalid_targets_and_fractions() {
    let mut world = init_model_api_test_world();
    let definition = handle_create_definition(&mut world, make_rect_extrusion_request())
        .expect("definition should be created");
    let non_occurrence = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 0.0, 0.0]),
            half_extents: None,
            size: Some([1.0, 1.0, 1.0]),
            rotation: None,
            semantic: None,
        },
    )
    .expect("box should be created");

    let err = handle_bim_material_assign_layered(
        &mut world,
        BimMaterialAssignLayeredRequest {
            definition_id: Some(definition.definition_id.clone()),
            element_id: Some(non_occurrence),
            layers: vec![BimMaterialLayerInput {
                material: "mat.concrete.c25_30".into(),
                thickness_m: 0.2,
                function: Some("structural".into()),
                is_ventilated: None,
                label: None,
            }],
            total_thickness_param: None,
        },
    )
    .unwrap_err();
    assert!(err.contains("exactly one"));

    let err = handle_bim_material_assign_constituents(
        &mut world,
        BimMaterialAssignConstituentsRequest {
            definition_id: Some(definition.definition_id),
            element_id: None,
            constituents: vec![BimMaterialConstituentInput {
                material: "mat.concrete.c25_30".into(),
                fraction: 0.5,
                label: None,
            }],
        },
    )
    .unwrap_err();
    assert!(err.contains("sum to 1.0"));

    let err = handle_bim_material_get_effective(
        &mut world,
        BimMaterialGetEffectiveRequest {
            definition_id: None,
            element_id: Some(non_occurrence),
        },
    )
    .unwrap_err();
    assert!(err.contains("not an occurrence"));
}

#[cfg(feature = "model-api")]
#[test]
fn quantity_set_get_and_list_provenance_for_primary_fields() {
    let mut world = init_model_api_test_world();
    world.spawn((ElementId(314),));

    let full = handle_quantity_set(
        &mut world,
        QuantitySetRequest {
            element_id: 314,
            field: "area_gross_m2".into(),
            value: json!(12.5),
            material: None,
            provenance: QuantityProvenanceInput {
                kind: "authored_parameter".into(),
                parameter: Some("wall_area".into()),
                node: None,
                source: None,
                rationale: None,
            },
        },
    )
    .expect("quantity set should succeed");
    assert_eq!(full["area_gross_m2"]["value"], json!(12.5));

    let got = handle_quantity_get(
        &mut world,
        QuantityGetRequest {
            element_id: 314,
            field: Some("area_gross".into()),
            material: None,
        },
    )
    .expect("quantity get should succeed");
    assert_eq!(got["value"], json!(12.5));
    assert_eq!(
        got["provenance"],
        json!({ "kind": "authored_parameter", "parameter": "wall_area" })
    );

    let provenance = handle_quantity_list_provenance(
        &mut world,
        QuantityListProvenanceRequest { element_id: 314 },
    )
    .expect("quantity provenance list should succeed");
    assert_eq!(provenance.as_array().unwrap().len(), 1);
    assert_eq!(provenance[0]["field"], json!("area_gross_m2"));
    assert_eq!(provenance[0]["grounded"], json!(true));
}

#[cfg(feature = "model-api")]
#[test]
fn quantity_set_get_material_quantities() {
    let mut world = init_model_api_test_world();
    world.spawn((ElementId(315),));

    handle_quantity_set(
        &mut world,
        QuantitySetRequest {
            element_id: 315,
            field: "volume_m3".into(),
            value: json!(1.75),
            material: Some("mat.concrete.c25_30".into()),
            provenance: QuantityProvenanceInput {
                kind: "evaluator_node".into(),
                parameter: None,
                node: Some("wall.quantities".into()),
                source: None,
                rationale: None,
            },
        },
    )
    .expect("material quantity set should succeed");

    let got = handle_quantity_get(
        &mut world,
        QuantityGetRequest {
            element_id: 315,
            field: Some("volume_m3".into()),
            material: Some("mat.concrete.c25_30".into()),
        },
    )
    .expect("material quantity get should succeed");
    assert_eq!(got["value"], json!(1.75));
    assert_eq!(
        got["provenance"],
        json!({ "kind": "evaluator_node", "node": "wall.quantities" })
    );

    let full = handle_quantity_get(
        &mut world,
        QuantityGetRequest {
            element_id: 315,
            field: None,
            material: None,
        },
    )
    .expect("full quantity get should succeed");
    assert_eq!(
        full["material_quantities"][0]["material"],
        json!("mat.concrete.c25_30")
    );
}

#[cfg(feature = "model-api")]
#[test]
fn quantity_check_invariants_reports_violations_and_mesh_provenance() {
    let mut world = init_model_api_test_world();
    world.spawn((ElementId(316),));

    for (field, value) in [
        ("area_gross_m2", json!(10.0)),
        ("area_net_m2", json!(11.0)),
        ("opening_area_deducted_m2", json!(2.0)),
    ] {
        handle_quantity_set(
            &mut world,
            QuantitySetRequest {
                element_id: 316,
                field: field.into(),
                value,
                material: None,
                provenance: QuantityProvenanceInput {
                    kind: "mesh_approximation".into(),
                    parameter: None,
                    node: None,
                    source: None,
                    rationale: None,
                },
            },
        )
        .expect("quantity set should succeed");
    }

    let check = handle_quantity_check_invariants(
        &mut world,
        QuantityCheckInvariantsRequest {
            element_id: 316,
            tolerance: Some(1.0e-6),
        },
    )
    .expect("quantity invariant check should succeed");
    assert_eq!(check["ok"], json!(false));
    assert_eq!(check["all_grounded"], json!(false));
    assert_eq!(check["area_deduction_consistent"], json!(false));
    assert_eq!(
        check["net_le_gross_violations"],
        json!(["area_net_m2 > area_gross_m2"])
    );
}

#[cfg(feature = "model-api")]
#[test]
fn quantity_set_rejects_bad_values_and_missing_provenance_payload() {
    let mut world = init_model_api_test_world();
    world.spawn((ElementId(317),));

    let err = handle_quantity_set(
        &mut world,
        QuantitySetRequest {
            element_id: 317,
            field: "length_m".into(),
            value: json!(-1.0),
            material: None,
            provenance: QuantityProvenanceInput {
                kind: "user_override".into(),
                parameter: None,
                node: None,
                source: None,
                rationale: Some("test".into()),
            },
        },
    )
    .unwrap_err();
    assert!(err.contains("non-negative"));

    let err = handle_quantity_set(
        &mut world,
        QuantitySetRequest {
            element_id: 317,
            field: "length_m".into(),
            value: json!(1.0),
            material: None,
            provenance: QuantityProvenanceInput {
                kind: "authored_parameter".into(),
                parameter: None,
                node: None,
                source: None,
                rationale: None,
            },
        },
    )
    .unwrap_err();
    assert!(err.contains("requires parameter"));
}

#[cfg(feature = "model-api")]
#[test]
fn assembly_pattern_draft_rejects_unknown_passage_ref() {
    let mut world = init_model_api_test_world();
    seed_recipe_draft_corpus(&mut world);

    let gap = handle_request_corpus_expansion(
        &mut world,
        Some("wall_assembly".into()),
        Some("SE".into()),
        "assembly_pattern".into(),
        "need ventilated wall pattern".into(),
    )
    .expect("wall_assembly is a registered class — gap should record");

    let error = handle_save_assembly_pattern_draft(
        &mut world,
        SaveAssemblyPatternDraftRequest {
            assembly_pattern_draft_id: None,
            scope: Some("project".into()),
            label: "Wall Pattern".into(),
            description: "Invalid source linkage".into(),
            target_types: vec!["wall_assembly".into()],
            axis: "exterior_to_interior".into(),
            layers: Vec::new(),
            relation_rules: Vec::new(),
            root_layer_ids: vec!["stud_frame".into()],
            requires_support_path: true,
            tags: Vec::new(),
            parameter_schema: serde_json::json!({}),
            jurisdiction: Some("SE".into()),
            gap_id: Some(gap.id),
            source_passage_refs: vec!["SE/missing".into()],
            evidence_slots: Vec::new(),
            runtime_claims: Vec::new(),
            acquisition_context: serde_json::Value::Null,
            notes: Vec::new(),
            status: Some("drafted".into()),
        },
    )
    .expect_err("unknown source passage ref must fail");

    assert!(error.contains("unknown source passage ref"));
    assert!(error.contains("not raw URLs"));
}

#[cfg(feature = "model-api")]
#[test]
fn installed_assembly_pattern_drafts_are_consultable_from_vocabulary() {
    let mut world = init_model_api_test_world();
    seed_recipe_draft_corpus(&mut world);

    let installed = save_assembly_pattern_draft_fixture(
        &mut world,
        Some("pattern-installed".into()),
        Some("installed"),
    );
    let _drafted = save_assembly_pattern_draft_fixture(
        &mut world,
        Some("pattern-pending".into()),
        Some("drafted"),
    );

    let shared = handle_vocabulary(&world, false);
    assert!(shared.assembly_patterns.is_empty());
    let vocabulary = handle_list_vocabulary(&world);
    assert_eq!(vocabulary.assembly_patterns.len(), 1);
    assert_eq!(vocabulary.assembly_patterns[0].id, installed.id);
    assert!(vocabulary.assembly_patterns[0].is_session_draft);
    assert!(vocabulary.assembly_patterns[0].consultable);
    assert_eq!(
        vocabulary.assembly_patterns[0].status.as_deref(),
        Some("installed")
    );
}

#[cfg(feature = "model-api")]
#[test]
fn deleting_material_keeps_spec_binding_when_assignment_has_fallback() {
    let mut world = init_model_api_test_world();
    let spec_id = crate::curation::MaterialSpec::asset_id_for("gypsum_board");
    let mut specs = crate::curation::MaterialSpecRegistry::default();
    specs.insert(crate::curation::MaterialSpec::draft(
        spec_id.clone(),
        crate::curation::MaterialSpecBody {
            display_name: "Gypsum Board".to_string(),
            ..Default::default()
        },
        crate::plugins::refinement::AgentId("codex".to_string()),
        None,
    ));
    world.insert_resource(specs);
    world
        .resource_mut::<crate::plugins::materials::MaterialRegistry>()
        .upsert(MaterialDef {
            id: "paint_white".to_string(),
            name: "White Paint".to_string(),
            ..Default::default()
        });
    world.spawn((
        ElementId(7),
        MaterialAssignment::Single(crate::plugins::materials::MaterialBinding {
            spec: Some(spec_id.clone()),
            render: Some(crate::plugins::materials::material_def_asset_id(
                "paint_white",
            )),
            mapping: None,
        }),
    ));

    let deleted =
        handle_delete_material(&mut world, "paint_white").expect("delete_material should work");
    assert_eq!(deleted, "paint_white");

    let assignment = handle_get_material_assignment(&world, 7)
        .expect("entity should remain")
        .assignment;
    assert_eq!(
        assignment,
        Some(MaterialAssignment::Single(
            crate::plugins::materials::MaterialBinding {
                spec: Some(spec_id),
                render: None,
                mapping: None,
            }
        ))
    );
    assert!(!world
        .resource::<crate::plugins::materials::MaterialRegistry>()
        .contains("paint_white"));
}

#[cfg(feature = "model-api")]
#[test]
fn bim_property_set_get_returns_null_for_missing_map() {
    let mut world = init_model_api_test_world();
    let element_id = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 0.0, 0.0]),
            half_extents: None,
            size: Some([1.0, 1.0, 1.0]),
            rotation: None,
            semantic: None,
        },
    )
    .unwrap();
    let value =
        handle_bim_property_set_get(&mut world, element_id, "Pset_WallCommon", "FireRating")
            .unwrap();
    assert_eq!(value, Value::Null);
}

#[cfg(feature = "model-api")]
#[test]
fn bim_property_set_get_returns_null_for_missing_element() {
    let mut world = init_model_api_test_world();
    let err = handle_bim_property_set_get(&mut world, 999_999_999, "Pset_WallCommon", "FireRating")
        .unwrap_err();
    assert!(err.contains("not found"));
}

#[cfg(feature = "model-api")]
#[test]
fn bim_property_set_set_writes_validated_value_and_returns_null_prior() {
    use crate::plugins::modeling::definition::DefinitionId;
    use crate::plugins::modeling::property_sets::{
        ExportProfile, PropertyDef, PropertySetMap, PropertySetSchema, PropertySetSchemaRegistry,
        PropertyValueType,
    };

    let mut world = init_model_api_test_world();
    let element_id = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 0.0, 0.0]),
            half_extents: None,
            size: Some([1.0, 1.0, 1.0]),
            rotation: None,
            semantic: None,
        },
    )
    .unwrap();

    // Register the schema for a wall-like definition.
    let mut registry = PropertySetSchemaRegistry::default();
    registry.register(
        DefinitionId("wall.lf_v1".into()),
        vec![PropertySetSchema::new("Pset_WallCommon").with_property(
            PropertyDef::new("FireRating", PropertyValueType::Text)
                .required_for(ExportProfile::new("IFC4")),
        )],
    );
    world.insert_resource(registry);
    world.insert_resource(bevy::ecs::message::Messages::<
        crate::plugins::modeling::property_sets::PropertySetChanged,
    >::default());

    // Write a valid Text value.
    let prior = handle_bim_property_set_set(
        &mut world,
        element_id,
        "wall.lf_v1",
        "Pset_WallCommon",
        "FireRating",
        serde_json::json!({ "text": "REI60" }),
    )
    .unwrap();
    assert_eq!(prior, Value::Null);

    // Read back via get.
    let v = handle_bim_property_set_get(&mut world, element_id, "Pset_WallCommon", "FireRating")
        .unwrap();
    assert_eq!(v, serde_json::json!({ "text": "REI60" }));

    // The component is now present on the entity.
    let entity = find_entity_by_element_id(&mut world, ElementId(element_id)).unwrap();
    let map = world.get::<PropertySetMap>(entity).unwrap();
    assert_eq!(map.property_count(), 1);
}

#[cfg(feature = "model-api")]
#[test]
fn bim_property_set_set_rejects_type_mismatch_and_does_not_mutate() {
    use crate::plugins::modeling::definition::DefinitionId;
    use crate::plugins::modeling::property_sets::{
        PropertyDef, PropertySetMap, PropertySetSchema, PropertySetSchemaRegistry,
        PropertyValueType,
    };

    let mut world = init_model_api_test_world();
    let element_id = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 0.0, 0.0]),
            half_extents: None,
            size: Some([1.0, 1.0, 1.0]),
            rotation: None,
            semantic: None,
        },
    )
    .unwrap();

    let mut registry = PropertySetSchemaRegistry::default();
    registry.register(
        DefinitionId("wall.lf_v1".into()),
        vec![PropertySetSchema::new("Pset_WallCommon")
            .with_property(PropertyDef::new("FireRating", PropertyValueType::Text))],
    );
    world.insert_resource(registry);
    world.insert_resource(bevy::ecs::message::Messages::<
        crate::plugins::modeling::property_sets::PropertySetChanged,
    >::default());

    // Number where Text is expected → reject.
    let err = handle_bim_property_set_set(
        &mut world,
        element_id,
        "wall.lf_v1",
        "Pset_WallCommon",
        "FireRating",
        serde_json::json!({ "number": 60.0 }),
    )
    .unwrap_err();
    assert!(err.contains("type mismatch"));

    // The map should be empty after the rejection. The
    // PropertySetMap component was inserted (default) but
    // no value was written into it.
    let entity = find_entity_by_element_id(&mut world, ElementId(element_id)).unwrap();
    let map = world.get::<PropertySetMap>(entity).unwrap();
    assert_eq!(map.property_count(), 0);
}

#[cfg(feature = "model-api")]
#[test]
fn bim_exchange_identity_assign_get_and_list_round_trip() {
    use crate::plugins::modeling::exchange_identity::{ExchangeIdentityMap, ExchangeSystem};

    let mut world = init_model_api_test_world();
    let element_id = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 0.0, 0.0]),
            half_extents: None,
            size: Some([1.0, 1.0, 1.0]),
            rotation: None,
            semantic: None,
        },
    )
    .unwrap();

    let result = handle_bim_exchange_identity_assign(
        &mut world,
        element_id,
        "ifc",
        "0Lh3Y2nzz3wuRfV4z4xRGn",
    )
    .unwrap();
    assert_eq!(result, Value::Null);

    let got = handle_bim_exchange_identity_get(&mut world, element_id, "ifc").unwrap();
    assert_eq!(got, Value::String("0Lh3Y2nzz3wuRfV4z4xRGn".into()));

    handle_bim_exchange_identity_assign(&mut world, element_id, "facility_db", "FM-42").unwrap();
    let listed = handle_bim_exchange_identity_list(&mut world, element_id).unwrap();
    assert_eq!(
        listed,
        serde_json::json!({
            "facility_db": "FM-42",
            "ifc": "0Lh3Y2nzz3wuRfV4z4xRGn"
        })
    );

    let entity = find_entity_by_element_id(&mut world, ElementId(element_id)).unwrap();
    let map = world.get::<ExchangeIdentityMap>(entity).unwrap();
    assert!(map.contains(&ExchangeSystem::Ifc));
    assert!(map.contains(&ExchangeSystem::Custom("facility_db".into())));
}

#[cfg(feature = "model-api")]
#[test]
fn bim_exchange_identity_assign_refuses_to_regenerate_existing_system_id() {
    let mut world = init_model_api_test_world();
    let element_id = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 0.0, 0.0]),
            half_extents: None,
            size: Some([1.0, 1.0, 1.0]),
            rotation: None,
            semantic: None,
        },
    )
    .unwrap();

    handle_bim_exchange_identity_assign(&mut world, element_id, "ifc", "first").unwrap();
    let err =
        handle_bim_exchange_identity_assign(&mut world, element_id, "IFC", "second").unwrap_err();
    assert!(
        err.contains("already assigned"),
        "assign-if-absent invariant should reject regeneration: {err}"
    );
    assert_eq!(
        handle_bim_exchange_identity_get(&mut world, element_id, "ifc").unwrap(),
        Value::String("first".into())
    );
}

#[cfg(feature = "model-api")]
#[test]
fn bim_exchange_identity_get_returns_null_for_missing_map_or_system() {
    let mut world = init_model_api_test_world();
    let element_id = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 0.0, 0.0]),
            half_extents: None,
            size: Some([1.0, 1.0, 1.0]),
            rotation: None,
            semantic: None,
        },
    )
    .unwrap();

    assert_eq!(
        handle_bim_exchange_identity_get(&mut world, element_id, "ifc").unwrap(),
        Value::Null
    );
    handle_bim_exchange_identity_assign(&mut world, element_id, "revit", "r-1").unwrap();
    assert_eq!(
        handle_bim_exchange_identity_get(&mut world, element_id, "ifc").unwrap(),
        Value::Null
    );
}

#[cfg(feature = "model-api")]
#[test]
fn bim_exchange_identity_errors_for_missing_element_or_blank_inputs() {
    let mut world = init_model_api_test_world();
    assert!(handle_bim_exchange_identity_get(&mut world, 999, "ifc")
        .unwrap_err()
        .contains("not found"));
    assert!(
        handle_bim_exchange_identity_assign(&mut world, 999, "", "x")
            .unwrap_err()
            .contains("exchange system must be non-empty")
    );

    let element_id = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 0.0, 0.0]),
            half_extents: None,
            size: Some([1.0, 1.0, 1.0]),
            rotation: None,
            semantic: None,
        },
    )
    .unwrap();
    assert!(
        handle_bim_exchange_identity_assign(&mut world, element_id, "ifc", " ")
            .unwrap_err()
            .contains("exchange_id must be non-empty")
    );
}

#[cfg(feature = "model-api")]
#[test]
fn bim_property_set_set_emits_property_set_changed_message() {
    use crate::plugins::modeling::definition::DefinitionId;
    use crate::plugins::modeling::property_sets::{
        PropertyDef, PropertySetChanged, PropertySetSchema, PropertySetSchemaRegistry,
        PropertyValueType,
    };

    let mut world = init_model_api_test_world();
    let element_id = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 0.0, 0.0]),
            half_extents: None,
            size: Some([1.0, 1.0, 1.0]),
            rotation: None,
            semantic: None,
        },
    )
    .unwrap();

    let mut registry = PropertySetSchemaRegistry::default();
    registry.register(
        DefinitionId("wall.lf_v1".into()),
        vec![PropertySetSchema::new("Pset_WallCommon")
            .with_property(PropertyDef::new("LoadBearing", PropertyValueType::Boolean))],
    );
    world.insert_resource(registry);
    world.insert_resource(bevy::ecs::message::Messages::<PropertySetChanged>::default());

    handle_bim_property_set_set(
        &mut world,
        element_id,
        "wall.lf_v1",
        "Pset_WallCommon",
        "LoadBearing",
        serde_json::json!({ "boolean": true }),
    )
    .unwrap();

    let messages = world.resource::<bevy::ecs::message::Messages<PropertySetChanged>>();
    // Use the read iterator pattern: drain to count.
    let collected: Vec<&PropertySetChanged> =
        bevy::ecs::message::Messages::iter_current_update_messages(messages).collect();
    assert_eq!(collected.len(), 1);
    assert_eq!(collected[0].element_id, ElementId(element_id));
    assert_eq!(collected[0].set_name, "Pset_WallCommon");
    assert_eq!(collected[0].property_name, "LoadBearing");
}

// ── ADR-026 Phase 6f / 6g MCP handler tests ─────────────────────

#[cfg(feature = "model-api")]
#[test]
fn bim_void_declare_for_definition_updates_interface_and_returns_prior_null() {
    use crate::plugins::modeling::definition::DefinitionId;

    let mut world = init_model_api_test_world();
    handle_create_definition(
        &mut world,
        serde_json::json!({ "name": "Window", "definition_id": "ignored" }),
    )
    .unwrap();
    let definition_id = world.definitions().list().first().unwrap().id.clone();
    let declaration = serde_json::json!({
        "shape": { "kind": "rectangular",
                   "width_param": "opening_width_m",
                   "height_param": "opening_height_m" },
        "placement": { "translation": [0.0, 0.0, 0.0], "yaw_radians": 0.0 },
        "exchange_role": "Opening"
    });
    let prior = handle_bim_void_declare_for_definition(
        &mut world,
        definition_id.as_str(),
        declaration.clone(),
    )
    .unwrap();
    assert_eq!(prior, Value::Null);
    let stored = world
        .definitions()
        .get(&DefinitionId(definition_id.as_str().to_string()))
        .unwrap();
    assert!(stored.interface.void_declaration.is_some());
    assert_eq!(stored.definition_version, 2);
}

#[cfg(feature = "model-api")]
#[test]
fn bim_void_declare_for_definition_returns_prior_when_overwriting() {
    let mut world = init_model_api_test_world();
    handle_create_definition(&mut world, serde_json::json!({ "name": "Window" })).unwrap();
    let definition_id = world
        .definitions()
        .list()
        .first()
        .unwrap()
        .id
        .as_str()
        .to_string();
    let v1 = serde_json::json!({
        "shape": { "kind": "rectangular",
                   "width_param": "w", "height_param": "h" },
        "placement": { "translation": [0.0,0.0,0.0], "yaw_radians": 0.0 },
        "exchange_role": "Opening"
    });
    handle_bim_void_declare_for_definition(&mut world, &definition_id, v1.clone()).unwrap();
    let prior =
        handle_bim_void_declare_for_definition(&mut world, &definition_id, v1.clone()).unwrap();
    assert!(prior.is_object(), "expected prior declaration object");
}

#[cfg(feature = "model-api")]
#[test]
fn bim_void_declare_for_definition_rejects_malformed_json() {
    let mut world = init_model_api_test_world();
    let err = handle_bim_void_declare_for_definition(
        &mut world,
        "win.v1",
        serde_json::json!({ "shape": "garbage" }),
    )
    .unwrap_err();
    assert!(err.contains("VoidDeclaration"));
}

#[cfg(feature = "model-api")]
#[test]
fn bim_void_plan_placement_returns_three_part_outcome() {
    let mut world = init_model_api_test_world();
    handle_create_definition(&mut world, serde_json::json!({ "name": "Window" })).unwrap();
    let definition_id = world
        .definitions()
        .list()
        .first()
        .unwrap()
        .id
        .as_str()
        .to_string();
    let host_id = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 0.0, 0.0]),
            half_extents: None,
            size: Some([1.0, 1.0, 1.0]),
            rotation: None,
            semantic: None,
        },
    )
    .unwrap();
    let filling_id = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([1.0, 0.0, 0.0]),
            half_extents: None,
            size: Some([1.0, 1.0, 1.0]),
            rotation: None,
            semantic: None,
        },
    )
    .unwrap();
    // Declare the void cut first.
    let declaration = serde_json::json!({
        "shape": { "kind": "rectangular",
                   "width_param": "w", "height_param": "h" },
        "placement": { "translation": [0.0, 0.0, 0.0], "yaw_radians": 0.0 },
        "exchange_role": "Opening"
    });
    handle_bim_void_declare_for_definition(&mut world, &definition_id, declaration).unwrap();
    let plan =
        handle_bim_void_plan_placement(&mut world, &definition_id, host_id, filling_id).unwrap();
    assert!(plan.get("opening_element").is_some());
    assert_eq!(plan["opening_context"]["host"], Value::from(host_id));
    assert_eq!(plan["opening_context"]["filling"], Value::from(filling_id));
    assert_eq!(plan["filling_link"]["opening"], plan["opening_element"]);
}

#[cfg(feature = "model-api")]
#[test]
fn bim_void_plan_placement_errors_when_declaration_missing() {
    let mut world = init_model_api_test_world();
    handle_create_definition(&mut world, serde_json::json!({ "name": "Window" })).unwrap();
    let definition_id = world
        .definitions()
        .list()
        .first()
        .unwrap()
        .id
        .as_str()
        .to_string();
    let host_id = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 0.0, 0.0]),
            half_extents: None,
            size: Some([1.0, 1.0, 1.0]),
            rotation: None,
            semantic: None,
        },
    )
    .unwrap();
    let filling_id = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([2.0, 0.0, 0.0]),
            half_extents: None,
            size: Some([1.0, 1.0, 1.0]),
            rotation: None,
            semantic: None,
        },
    )
    .unwrap();
    let err = handle_bim_void_plan_placement(&mut world, &definition_id, host_id, filling_id)
        .unwrap_err();
    assert!(err.contains("no VoidDeclaration"));
}

#[cfg(feature = "model-api")]
#[test]
fn bim_spatial_assign_inserts_membership_and_validates_kind() {
    use crate::plugins::modeling::spatial_container::{
        SpatialContainerKind, SpatialContainerKindRegistry, SpatialMembership,
    };

    let mut world = init_model_api_test_world();
    let mut reg = SpatialContainerKindRegistry::default();
    reg.register(SpatialContainerKind::new("storey"));
    world.insert_resource(reg);

    let storey = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 0.0, 0.0]),
            half_extents: None,
            size: Some([10.0, 0.5, 10.0]),
            rotation: None,
            semantic: None,
        },
    )
    .unwrap();
    let room = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([1.0, 1.5, 1.0]),
            half_extents: None,
            size: Some([3.0, 3.0, 3.0]),
            rotation: None,
            semantic: None,
        },
    )
    .unwrap();
    handle_bim_spatial_assign(&mut world, room, storey, "storey").unwrap();

    let entity = find_entity_by_element_id(&mut world, ElementId(room)).unwrap();
    let m = world.get::<SpatialMembership>(entity).unwrap();
    assert_eq!(m.container, ElementId(storey));
}

#[cfg(feature = "model-api")]
#[test]
fn bim_spatial_assign_rejects_unregistered_kind() {
    let mut world = init_model_api_test_world();
    let storey = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 0.0, 0.0]),
            half_extents: None,
            size: Some([10.0, 0.5, 10.0]),
            rotation: None,
            semantic: None,
        },
    )
    .unwrap();
    let room = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([1.0, 1.5, 1.0]),
            half_extents: None,
            size: Some([3.0, 3.0, 3.0]),
            rotation: None,
            semantic: None,
        },
    )
    .unwrap();
    let err = handle_bim_spatial_assign(&mut world, room, storey, "ghost_kind").unwrap_err();
    assert!(err.contains("not registered"));
}

#[cfg(feature = "model-api")]
#[test]
fn bim_spatial_list_kind_registry_returns_sorted_kinds() {
    use crate::plugins::modeling::spatial_container::{
        SpatialContainerKind, SpatialContainerKindRegistry,
    };
    let mut world = init_model_api_test_world();
    let mut reg = SpatialContainerKindRegistry::default();
    reg.register(SpatialContainerKind::new("zone"));
    reg.register(SpatialContainerKind::new("storey"));
    reg.register(SpatialContainerKind::new("space"));
    world.insert_resource(reg);
    let result = handle_bim_spatial_list_kind_registry(&mut world).unwrap();
    assert_eq!(result, serde_json::json!(["space", "storey", "zone"]));
}

#[cfg(feature = "model-api")]
#[test]
fn bim_spatial_list_kind_registry_returns_empty_when_unset() {
    let mut world = init_model_api_test_world();
    let result = handle_bim_spatial_list_kind_registry(&mut world).unwrap();
    assert_eq!(result, serde_json::json!([]));
}

#[cfg(feature = "model-api")]
#[test]
fn parametric_class_token_match_uses_head_noun_not_generic_suffix() {
    // The dotted gable roof type must surface for the `roof_system` noun...
    assert!(parametric_class_token_match(
        "roof_system",
        "architecture.roof.system.gable",
        "Gable Roof System",
    ));
    assert!(parametric_class_token_match(
        "roof_system",
        "architecture.roof.truss.common",
        "Common Truss",
    ));
    // ...but NOT for `foundation_system`: the only shared token is the generic
    // suffix `system`, which is a stopword. This is the regression that made
    // discover_curated_paths(foundation_system) wrongly return the gable roof.
    assert!(!parametric_class_token_match(
        "foundation_system",
        "architecture.roof.system.gable",
        "Gable Roof System",
    ));
    // `wall_assembly` shares only the stopword `assembly` with nothing roof-like.
    assert!(!parametric_class_token_match(
        "wall_assembly",
        "architecture.roof.system.gable",
        "Gable Roof System",
    ));
    // A head noun that genuinely matches still works across separators.
    assert!(parametric_class_token_match(
        "window",
        "architecture.window.double-european",
        "Double European Window",
    ));
}

// ---------------------------------------------------------------------------
// Vocabulary-surface agreement + atomic semantic create (PP defect fixes).
// Defect 1: discover_curated_paths / request_corpus_expansion / create_box's
//           semantic.element_class must agree on what a term is.
// Defect 2: a create whose semantic annotation fails validation must leave no
//           orphan geometry behind.
// ---------------------------------------------------------------------------

#[cfg(feature = "model-api")]
#[test]
fn create_box_with_invalid_element_class_creates_no_orphan_geometry() {
    // Defect 2 (atomic create): a create_box whose semantic.element_class fails
    // validation must reject the whole call and leave NO box behind — not create
    // un-annotated geometry and silently drop only the annotation.
    let mut world = init_model_api_test_world();

    // A plain (un-annotated) box proves the world can actually create geometry.
    handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 0.0, 0.0]),
            half_extents: None,
            size: Some([1.0, 1.0, 1.0]),
            rotation: None,
            semantic: None,
        },
    )
    .expect("plain box should be creatable");
    assert_eq!(list_entities(&world).len(), 1, "baseline: one plain box");

    // A box annotated with an unregistered element_class must be rejected...
    let result = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([5.0, 0.0, 0.0]),
            half_extents: None,
            size: Some([1.0, 1.0, 1.0]),
            rotation: None,
            semantic: Some(SemanticEntityAnnotationRequest {
                element_class: Some("totally_unregistered_class".to_string()),
                refinement_state: None,
                parameters: json!({}),
                unresolved_decisions: vec![],
                source_refs: vec![],
                rationale: None,
            }),
        },
    );
    let error = result.expect_err("invalid element_class must reject the whole call");
    assert!(
        error.contains("totally_unregistered_class"),
        "error should name the offending class; got: {error}"
    );

    // ...and crucially must NOT have created an orphan box.
    assert_eq!(
        list_entities(&world).len(),
        1,
        "no orphan geometry: the rejected call must not add a box"
    );
}

#[cfg(feature = "model-api")]
fn register_hosted_opening_patterns(world: &mut World) {
    use crate::capability_registry::AssemblyPatternDescriptor;
    let mut registry = world.resource_mut::<CapabilityRegistry>();
    for (pattern_id, label, tag) in [
        ("hosted_window_opening", "Hosted Window Opening", "window"),
        (
            "hosted_entrance_door_opening",
            "Hosted Entrance Door Opening",
            "door",
        ),
    ] {
        registry.register_assembly_pattern(AssemblyPatternDescriptor {
            pattern_id: pattern_id.into(),
            label: label.into(),
            description: "Hosted opening cut into a wall.".into(),
            target_types: vec!["opening".into()],
            axis: "exterior_to_interior".into(),
            layers: Vec::new(),
            relation_rules: Vec::new(),
            root_layer_ids: Vec::new(),
            requires_support_path: false,
            tags: vec![tag.into()],
            parameter_schema: json!({}),
        });
    }
}

#[cfg(feature = "model-api")]
fn install_native_window_recipe_bridge_trap(world: &mut World) {
    use crate::curation::authoring_script::{AuthoringScript, MutationScope};
    use crate::curation::{
        provenance::{Confidence, Lineage, Provenance},
        scope_trust::{Scope, Trust},
        AssetId, AssetKindId, CuratedManifest, CuratedManifestRegistry, CurationMeta,
        ManifestKindId, RecipeArtifact, RecipeArtifactRegistry, RecipeBody, RECIPE_ARTIFACT_KIND,
    };
    use crate::plugins::refinement::{AgentId, RefinementState};

    let kind = ManifestKindId::new("assembly_pattern.v2");
    let mut manifests = CuratedManifestRegistry::default();
    manifests.insert(CuratedManifest {
        meta: CurationMeta::new(
            CuratedManifest::asset_id_for(&kind, "hosted_window_opening"),
            CuratedManifest::asset_kind(),
            Provenance {
                author: AgentId("test".into()),
                confidence: Confidence::High,
                lineage: Lineage::Freeform,
                rationale: None,
                jurisdiction: None,
                catalog_dependencies: Vec::new(),
                evidence: Vec::new(),
            },
        )
        .with_scope(Scope::Project)
        .with_trust(Trust::Draft),
        manifest_kind: kind,
        body: json!({
            "label": "Hosted window opening",
            "target_types": ["opening", "wall_assembly"],
            "tags": ["window", "hosted"]
        }),
    });
    world.insert_resource(manifests);

    let mut recipes = RecipeArtifactRegistry::default();
    recipes.insert(RecipeArtifact {
        meta: CurationMeta::new(
            AssetId("installed_recipe/window_unit".into()),
            AssetKindId(RECIPE_ARTIFACT_KIND.into()),
            Provenance {
                author: AgentId("test".into()),
                confidence: Confidence::Medium,
                lineage: Lineage::Freeform,
                rationale: Some("Deliberately incompatible bridge candidate".into()),
                jurisdiction: None,
                catalog_dependencies: Vec::new(),
                evidence: Vec::new(),
            },
        )
        .with_scope(Scope::Project)
        .with_trust(Trust::Draft),
        body: RecipeBody::AuthoringScript {
            script: AuthoringScript::stub(MutationScope::None),
        },
        parameter_schema: json!({ "type": "object" }),
        target_class: "wall_assembly".into(),
        supported_refinement_states: vec![RefinementState::Constructible],
        tests: Vec::new(),
    });
    world.insert_resource(recipes);
}

#[cfg(feature = "model-api")]
#[test]
fn native_non_class_terms_agree_across_discovery_gap_and_annotation() {
    // Defect 1 (surfaces must agree): door/window are NOT element classes — they
    // are authored as `opening` entities and covered by hosted-opening assembly
    // patterns. All three surfaces must treat them as native terms:
    //   - discover_curated_paths → non_class_term pointer (NOT a corpus gap)
    //   - request_corpus_expansion → rejected (it is not a gap)
    //   - create_box semantic.element_class → rejected atomically (no geometry)
    let mut world = init_model_api_test_world();
    register_hosted_opening_patterns(&mut world);
    install_native_window_recipe_bridge_trap(&mut world);

    // discover_curated_paths surfaces a native-term pointer, not a gap.
    let discovery = handle_discover_curated_paths(
        &world,
        CuratedPathDiscoveryRequest {
            path_kind: Some("recipe".into()),
            element_class: Some("window".into()),
            query: None,
            context: json!({}),
        },
    )
    .expect("discovery should succeed");
    let non_class = discovery
        .non_class_term
        .expect("window should surface as a native non-class term");
    assert_eq!(non_class.term, "window");
    assert!(
        non_class
            .assembly_pattern_ids
            .contains(&"hosted_window_opening".to_string()),
        "native term should point at the covering pattern; got: {:?}",
        non_class.assembly_pattern_ids
    );
    assert!(
        discovery.no_curated_path.is_none(),
        "a native term must NOT be advertised as a corpus gap"
    );
    assert!(
        discovery.recipe_rankings.is_empty(),
        "a native hosted product must not bridge through a wall-assembly recipe: {:?}",
        discovery.recipe_rankings
    );
    assert!(
        non_class.message.contains("typed Definition")
            && non_class.message.contains("unrelated recipe target"),
        "native-term guidance must enforce the typed native path: {}",
        non_class.message
    );

    // Native geometry does not establish reference/product coverage. Explicit
    // scoped gaps must notify the curator without inventing a semantic class.
    for kind in ["passage", "catalog", "rule_pack", "tool", "recipe"] {
        let gap = handle_request_corpus_expansion(
            &mut world,
            Some("door".into()),
            Some("SE".into()),
            kind.into(),
            "A specific requested requirement has no recorded coverage".into(),
        )
        .expect("native terms may have missing coverage");
        assert_eq!(gap.element_class.as_deref(), Some("door"));
        assert_eq!(gap.missing_artifact_kind, kind);
    }

    // create_box's semantic annotation rejects it atomically — no orphan box.
    let create_result = handle_create_box(
        &mut world,
        CreateBoxRequest {
            center: Some([0.0, 0.0, 0.0]),
            half_extents: None,
            size: Some([1.0, 1.0, 1.0]),
            rotation: None,
            semantic: Some(SemanticEntityAnnotationRequest {
                element_class: Some("window".into()),
                refinement_state: None,
                parameters: json!({}),
                unresolved_decisions: vec![],
                source_refs: vec![],
                rationale: None,
            }),
        },
    );
    assert!(
        create_result.is_err(),
        "annotating a box as element_class=window must be rejected"
    );
    assert!(
        list_entities(&world).is_empty(),
        "rejected native-term annotation must not create geometry"
    );
}

#[cfg(feature = "model-api")]
#[test]
fn unknown_term_still_records_corpus_gap_and_no_curated_path() {
    // Guard the other direction: a genuinely unrecognised term (no factory, no
    // pattern, not an element class) is still a first-class corpus gap on both
    // the discovery and the request surfaces — the Defect 1 fix must not swallow
    // real gaps.
    let mut world = init_model_api_test_world();

    let discovery = handle_discover_curated_paths(
        &world,
        CuratedPathDiscoveryRequest {
            path_kind: Some("recipe".into()),
            element_class: Some("flux_capacitor".into()),
            query: None,
            context: json!({}),
        },
    )
    .expect("discovery should succeed");
    assert!(
        discovery.non_class_term.is_none(),
        "an unknown term is not a native non-class term"
    );
    assert!(
        discovery.no_curated_path.is_some(),
        "an unknown term must still surface as a corpus gap"
    );

    let gap = handle_request_corpus_expansion(
        &mut world,
        Some("flux_capacitor".into()),
        None,
        "rule_pack".into(),
        "genuinely missing knowledge".into(),
    )
    .expect("an unknown term must still record a corpus gap");
    assert!(!gap.id.is_empty(), "recorded gap must have an id");
}

// ---------------------------------------------------------------------------
// Change 1 — select_recipe surfaces installed RecipeArtifactRegistry entries
// ---------------------------------------------------------------------------

#[cfg(feature = "model-api")]
#[test]
fn select_recipe_surfaces_installed_recipe_artifact() {
    // After install_recipe_from_session_export, an agent-installed
    // AuthoringScript recipe must appear in select_recipe results even
    // though there are no native CapabilityRegistry recipe families for
    // the target class.
    use crate::curation::authoring_script::AuthoringScript;
    use crate::curation::{
        provenance::{Confidence, Lineage, Provenance},
        scope_trust::{Scope, Trust},
        AssetId, AssetKindId, CurationMeta, RecipeArtifact, RecipeArtifactRegistry, RecipeBody,
        RECIPE_ARTIFACT_KIND,
    };
    use crate::plugins::refinement::AgentId;

    let mut world = World::new();
    world.insert_resource(CapabilityRegistry::default());

    // Build and install a recipe artifact for "synthetic_roof" targeting
    // "roof_system" — domain-neutral test class.
    let asset_id = AssetId("installed_recipe/synthetic_roof".into());
    let artifact = RecipeArtifact {
        meta: CurationMeta::new(
            asset_id.clone(),
            AssetKindId(RECIPE_ARTIFACT_KIND.into()),
            Provenance {
                author: AgentId("test_agent".into()),
                confidence: Confidence::Medium,
                lineage: Lineage::Freeform,
                rationale: Some("domain-neutral installed recipe for test".into()),
                jurisdiction: None,
                catalog_dependencies: Vec::new(),
                evidence: Vec::new(),
            },
        )
        .with_scope(Scope::Project)
        .with_trust(Trust::Draft),
        body: RecipeBody::AuthoringScript {
            script: AuthoringScript::stub(crate::curation::authoring_script::MutationScope::None),
        },
        parameter_schema: serde_json::Value::Null,
        target_class: "roof_system".into(),
        supported_refinement_states: vec![
            crate::plugins::refinement::RefinementState::Constructible,
        ],
        tests: Vec::new(),
    };

    let mut registry = RecipeArtifactRegistry::default();
    registry.insert(artifact);
    world.insert_resource(registry);

    // With no native CapabilityRegistry family for "roof_system", the
    // pre-Change-1 result would be empty. After Change 1 it must return
    // the installed artifact.
    let ranking = handle_select_recipe(
        &world,
        "roof_system".into(),
        serde_json::json!({ "target_state": "Constructible" }),
    )
    .expect("select_recipe should succeed");

    assert_eq!(ranking.len(), 1, "one installed recipe must surface");
    assert_eq!(ranking[0].target_class, "roof_system");
    assert!(
        ranking[0].executable,
        "installed artifact must be marked executable"
    );
    assert_eq!(
        ranking[0].execution_path.as_deref(),
        Some("instantiate_recipe"),
        "execution path must be instantiate_recipe"
    );
    assert!(
        ranking[0].how_to_instantiate.contains("instantiate_recipe"),
        "how_to_instantiate must name instantiate_recipe"
    );

    // Also confirm the wrong class returns nothing.
    let empty = handle_select_recipe(&world, "wall_assembly".into(), serde_json::json!({}))
        .expect("select_recipe for different class should succeed");
    assert!(empty.is_empty(), "different class must return no results");
}

#[cfg(feature = "model-api")]
#[test]
fn select_recipe_applies_recipe_priors_to_installed_recipe_artifacts() {
    use crate::capability_registry::{
        CorpusProvenance, ElementClassId, GenerationPriorDescriptor, LicenseTag, PassageRef,
        PriorId, PriorScope, RecipeFamilyId,
    };
    use crate::curation::authoring_script::AuthoringScript;
    use crate::curation::{
        provenance::{Confidence, Lineage, Provenance},
        scope_trust::{Scope, Trust},
        AssetId, AssetKindId, CurationMeta, RecipeArtifact, RecipeArtifactRegistry, RecipeBody,
        RECIPE_ARTIFACT_KIND,
    };
    use crate::plugins::refinement::{AgentId, RefinementState};

    fn artifact(family: &str) -> RecipeArtifact {
        RecipeArtifact {
            meta: CurationMeta::new(
                AssetId(format!("installed_recipe/{family}")),
                AssetKindId(RECIPE_ARTIFACT_KIND.into()),
                Provenance {
                    author: AgentId("test_agent".into()),
                    confidence: Confidence::Medium,
                    lineage: Lineage::Freeform,
                    rationale: Some(format!("{family} test recipe")),
                    jurisdiction: None,
                    catalog_dependencies: Vec::new(),
                    evidence: Vec::new(),
                },
            )
            .with_scope(Scope::Project)
            .with_trust(Trust::Draft),
            body: RecipeBody::AuthoringScript {
                script: AuthoringScript::stub(
                    crate::curation::authoring_script::MutationScope::None,
                ),
            },
            parameter_schema: serde_json::Value::Null,
            target_class: "roof_system".into(),
            supported_refinement_states: vec![RefinementState::Constructible],
            tests: Vec::new(),
        }
    }

    let mut world = World::new();
    let mut capability_registry = CapabilityRegistry::default();
    capability_registry.register_generation_prior(GenerationPriorDescriptor {
        id: PriorId("test_veto_incompatible_artifact_roof".into()),
        label: "Test artifact veto".into(),
        description: "Veto one installed artifact recipe.".into(),
        scope: PriorScope::RecipeSelection {
            element_class: ElementClassId("roof_system".into()),
            recipe_family: Some(RecipeFamilyId("incompatible_roof".into())),
        },
        source_provenance: CorpusProvenance {
            source: "test".into(),
            source_version: "test".into(),
            jurisdiction: None,
            ingested_at: 0,
            license: LicenseTag::Cc0,
            backlink: None::<PassageRef>,
            supersedes: Vec::new(),
        },
        prior_fn: std::sync::Arc::new(|_| crate::capability_registry::PriorEvaluation {
            weight: 0.0,
            suggestion: None,
            rationale: "incompatible with active roof-covering facet".into(),
        }),
    });
    world.insert_resource(capability_registry);

    let mut recipe_artifacts = RecipeArtifactRegistry::default();
    recipe_artifacts.insert(artifact("compatible_roof"));
    recipe_artifacts.insert(artifact("incompatible_roof"));
    world.insert_resource(recipe_artifacts);

    let ranking = handle_select_recipe(
        &world,
        "roof_system".into(),
        serde_json::json!({ "target_state": "Constructible" }),
    )
    .expect("select_recipe should succeed");

    assert_eq!(ranking.len(), 1);
    assert_eq!(ranking[0].id, "compatible_roof");
}

#[cfg(feature = "model-api")]
#[test]
fn list_recipe_families_surfaces_unscoped_artifact_recipes_only() {
    use crate::curation::authoring_script::AuthoringScript;
    use crate::curation::{
        provenance::{Confidence, Lineage, Provenance},
        scope_trust::{Scope, Trust},
        AssetId, AssetKindId, CurationMeta, RecipeArtifact, RecipeArtifactRegistry, RecipeBody,
        RECIPE_ARTIFACT_KIND,
    };
    use crate::plugins::refinement::{AgentId, RefinementState};

    fn artifact(family: &str, jurisdiction: Option<&str>) -> RecipeArtifact {
        let asset_id = AssetId(format!("installed_recipe/{family}"));
        RecipeArtifact {
            meta: CurationMeta::new(
                asset_id,
                AssetKindId(RECIPE_ARTIFACT_KIND.into()),
                Provenance {
                    author: AgentId("test_agent".into()),
                    confidence: Confidence::Medium,
                    lineage: Lineage::Freeform,
                    rationale: Some(format!("{family} test recipe")),
                    jurisdiction: jurisdiction.map(crate::curation::JurisdictionTag::new),
                    catalog_dependencies: Vec::new(),
                    evidence: Vec::new(),
                },
            )
            .with_scope(Scope::Project)
            .with_trust(Trust::Draft),
            body: RecipeBody::AuthoringScript {
                script: AuthoringScript::stub(
                    crate::curation::authoring_script::MutationScope::None,
                ),
            },
            parameter_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "width_m": {"type": "number", "default": 1.0}
                }
            }),
            target_class: "roof_system".into(),
            supported_refinement_states: vec![RefinementState::Constructible],
            tests: Vec::new(),
        }
    }

    let mut world = World::new();
    world.insert_resource(CapabilityRegistry::default());
    let mut registry = RecipeArtifactRegistry::default();
    registry.insert(artifact("global_roof", None));
    registry.insert(artifact("se_scoped_roof", Some("SE")));
    world.insert_resource(registry);

    let families = handle_list_recipe_families(&world, Some("roof_system".into()));

    assert!(
        families.iter().any(|family| family.id == "global_roof"
            && family.executable
            && family.execution_path.as_deref() == Some("instantiate_recipe")),
        "unscoped artifact recipe should be listed as executable: {families:?}"
    );
    assert!(
        families.iter().all(|family| family.id != "se_scoped_roof"),
        "region-scoped artifact should require contextual select_recipe/discover_curated_paths"
    );
}

#[cfg(feature = "model-api")]
#[test]
fn discover_curated_paths_ranks_query_specific_installed_recipe_first() {
    use crate::capability_registry::{
        ElementClassId, GenerateInput, GenerateOutput, ObligationTemplate, RecipeFamilyDescriptor,
    };
    use crate::curation::authoring_script::{AuthoringScript, MutationScope};
    use crate::curation::{
        provenance::{Confidence, Lineage, Provenance},
        scope_trust::{Scope, Trust},
        AssetId, AssetKindId, CurationMeta, RecipeArtifact, RecipeArtifactRegistry, RecipeBody,
        RECIPE_ARTIFACT_KIND,
    };
    use crate::plugins::model_api::server::CuratedPathDiscoveryRequest;
    use crate::plugins::refinement::{AgentId, RefinementState};
    use std::collections::HashMap;
    use std::sync::Arc;

    let mut world = World::new();
    let mut capability_registry = CapabilityRegistry::default();
    capability_registry.register_recipe_family(RecipeFamilyDescriptor {
        id: crate::capability_registry::RecipeFamilyId("generic_roof".into()),
        target_class: ElementClassId("roof_system".into()),
        label: "Generic gable roof".into(),
        description: "Generic roof recipe used when no specific finish is requested.".into(),
        parameters: Vec::new(),
        supported_refinement_levels: vec![RefinementState::Schematic],
        obligation_specializations: HashMap::<RefinementState, Vec<ObligationTemplate>>::new(),
        promotion_critical_path_specializations: HashMap::new(),
        generate: Arc::new(
            |_: GenerateInput, _: &mut World| -> Result<GenerateOutput, String> {
                Ok(GenerateOutput::default())
            },
        ),
    });
    world.insert_resource(capability_registry);

    let asset_id = AssetId("installed_recipe/standing_seam_specific".into());
    let artifact = RecipeArtifact {
        meta: CurationMeta::new(
            asset_id.clone(),
            AssetKindId(RECIPE_ARTIFACT_KIND.into()),
            Provenance {
                author: AgentId("test_agent".into()),
                confidence: Confidence::Medium,
                lineage: Lineage::Freeform,
                rationale: Some("Standing seam metal roof covering with folded sheet seams".into()),
                jurisdiction: None,
                catalog_dependencies: Vec::new(),
                evidence: Vec::new(),
            },
        )
        .with_scope(Scope::Project)
        .with_trust(Trust::Draft),
        body: RecipeBody::AuthoringScript {
            script: AuthoringScript::stub(MutationScope::None),
        },
        parameter_schema: serde_json::Value::Null,
        target_class: "roof_system".into(),
        supported_refinement_states: vec![RefinementState::Schematic],
        tests: Vec::new(),
    };
    let mut artifact_registry = RecipeArtifactRegistry::default();
    artifact_registry.insert(artifact);
    world.insert_resource(artifact_registry);

    let discovery = handle_discover_curated_paths(
        &world,
        CuratedPathDiscoveryRequest {
            path_kind: Some("recipe".into()),
            element_class: Some("roof_system".into()),
            query: Some("standing seam metal roof".into()),
            context: serde_json::json!({ "target_state": "Schematic" }),
        },
    )
    .expect("recipe discovery should succeed");

    assert_eq!(
        discovery
            .recipe_rankings
            .first()
            .map(|ranking| ranking.id.as_str()),
        Some("standing_seam_specific"),
        "query-specific installed executable recipe should outrank a generic class recipe"
    );
}

#[cfg(feature = "model-api")]
#[test]
fn discover_curated_paths_filters_installed_recipes_by_jurisdiction() {
    use crate::curation::authoring_script::{AuthoringScript, MutationScope};
    use crate::curation::{
        provenance::{Confidence, Lineage, Provenance},
        scope_trust::{Scope, Trust},
        AssetId, AssetKindId, CurationMeta, RecipeArtifact, RecipeArtifactRegistry, RecipeBody,
        RECIPE_ARTIFACT_KIND,
    };
    use crate::plugins::model_api::server::CuratedPathDiscoveryRequest;
    use crate::plugins::refinement::{AgentId, RefinementState};

    fn artifact(id: &str, jurisdiction: Option<&str>) -> RecipeArtifact {
        RecipeArtifact {
            meta: CurationMeta::new(
                AssetId(format!("installed_recipe/{id}")),
                AssetKindId(RECIPE_ARTIFACT_KIND.into()),
                Provenance {
                    author: AgentId("test_agent".into()),
                    confidence: Confidence::Medium,
                    lineage: Lineage::Freeform,
                    rationale: Some(format!("{id} fixture")),
                    jurisdiction: jurisdiction.map(crate::curation::JurisdictionTag::new),
                    catalog_dependencies: Vec::new(),
                    evidence: Vec::new(),
                },
            )
            .with_scope(Scope::Project)
            .with_trust(Trust::Draft),
            body: RecipeBody::AuthoringScript {
                script: AuthoringScript::stub(MutationScope::None),
            },
            parameter_schema: serde_json::Value::Null,
            target_class: "roof_system".into(),
            supported_refinement_states: vec![RefinementState::Schematic],
            tests: Vec::new(),
        }
    }

    let mut world = World::new();
    world.insert_resource(CapabilityRegistry::default());
    let mut artifact_registry = RecipeArtifactRegistry::default();
    artifact_registry.insert(artifact("generic_roof", None));
    artifact_registry.insert(artifact("se_roof", Some("SE")));
    artifact_registry.insert(artifact("no_roof", Some("NO")));
    world.insert_resource(artifact_registry);

    let ids_for = |context: serde_json::Value| -> Vec<String> {
        handle_discover_curated_paths(
            &world,
            CuratedPathDiscoveryRequest {
                path_kind: Some("recipe".into()),
                element_class: Some("roof_system".into()),
                query: Some("roof".into()),
                context,
            },
        )
        .expect("discovery should succeed")
        .recipe_rankings
        .into_iter()
        .map(|ranking| ranking.id)
        .collect()
    };

    assert_eq!(
        ids_for(serde_json::json!({ "target_state": "Schematic" })),
        vec!["generic_roof".to_string()],
        "global discovery must not surface region-scoped recipes before a request region is known"
    );

    let se_ids = ids_for(serde_json::json!({
        "target_state": "Schematic",
        "jurisdiction": "se"
    }));
    assert!(se_ids.contains(&"generic_roof".to_string()));
    assert!(se_ids.contains(&"se_roof".to_string()));
    assert!(!se_ids.contains(&"no_roof".to_string()));

    let no_ids = ids_for(serde_json::json!({
        "target_state": "Schematic",
        "region": "NO"
    }));
    assert!(no_ids.contains(&"generic_roof".to_string()));
    assert!(no_ids.contains(&"no_roof".to_string()));
    assert!(!no_ids.contains(&"se_roof".to_string()));
}

#[cfg(feature = "model-api")]
#[test]
fn select_recipe_filters_session_drafts_by_jurisdiction() {
    use crate::plugins::recipe_drafts::{
        RecipeDraftArtifact, RecipeDraftRegistry, RecipeDraftStatus,
    };

    fn draft(id: &str, jurisdiction: Option<&str>) -> RecipeDraftArtifact {
        RecipeDraftArtifact {
            id: id.into(),
            meta: crate::plugins::knowledge_assets::default_recipe_draft_meta(),
            residency: crate::plugins::knowledge_assets::KnowledgeResidency::SessionCache,
            label: format!("{id} fixture"),
            description: "jurisdiction-filter fixture".into(),
            target_class: "roof_system".into(),
            supported_refinement_levels: vec!["Constructible".into()],
            parameters: Vec::new(),
            jurisdiction: jurisdiction.map(str::to_string),
            gap_id: None,
            source_passage_refs: Vec::new(),
            evidence_slots: Vec::new(),
            runtime_claims: Vec::new(),
            acquisition_context: serde_json::Value::Null,
            draft_script: serde_json::Value::Null,
            notes: Vec::new(),
            status: RecipeDraftStatus::Installed,
            created_at: 0,
            updated_at: 0,
        }
    }

    let mut world = World::new();
    world.insert_resource(CapabilityRegistry::default());
    let mut registry = RecipeDraftRegistry::default();
    registry.save(draft("generic-draft", None));
    registry.save(draft("se-draft", Some("SE")));
    registry.save(draft("no-draft", Some("NO")));
    world.insert_resource(registry);

    let ids_for = |context: serde_json::Value| -> Vec<String> {
        handle_select_recipe(&world, "roof_system".into(), context)
            .expect("select_recipe should succeed")
            .into_iter()
            .map(|ranking| ranking.id)
            .collect()
    };

    assert_eq!(
        ids_for(serde_json::json!({
            "target_state": "Constructible",
            "include_session_drafts": true
        })),
        vec!["generic-draft".to_string()],
        "global selection must not surface region-scoped session drafts"
    );

    let se_ids = ids_for(serde_json::json!({
        "target_state": "Constructible",
        "include_session_drafts": true,
        "jurisdiction": "SE"
    }));
    assert!(se_ids.contains(&"generic-draft".to_string()));
    assert!(se_ids.contains(&"se-draft".to_string()));
    assert!(!se_ids.contains(&"no-draft".to_string()));
}

#[cfg(feature = "model-api")]
#[test]
fn select_recipe_surfaces_installed_recipe_parameters_and_defaults() {
    // An installed AuthoringScript recipe must surface its declared
    // parameters (names + defaults from parameter_defaults) in the ranking,
    // so a code-blind agent can discover them without trial-and-error.
    use crate::curation::authoring_script::{AuthoringScript, MutationScope};
    use crate::curation::{
        provenance::{Confidence, Lineage, Provenance},
        scope_trust::{Scope, Trust},
        AssetId, AssetKindId, CurationMeta, RecipeArtifact, RecipeArtifactRegistry, RecipeBody,
        RECIPE_ARTIFACT_KIND,
    };
    use crate::plugins::refinement::{AgentId, RefinementState};

    let mut world = World::new();
    world.insert_resource(CapabilityRegistry::default());

    let mut script = AuthoringScript::stub(MutationScope::None);
    script.parameter_schema = serde_json::json!({
        "type": "object",
        "properties": {
            "min_x": {"type": "number"},
            "pitch_deg": {"type": "number"}
        },
        "required": ["min_x", "pitch_deg"]
    });
    script
        .parameter_defaults
        .insert("min_x".into(), serde_json::json!(-4.5));
    script
        .parameter_defaults
        .insert("pitch_deg".into(), serde_json::json!(45.0));

    let asset_id = AssetId("installed_recipe/synthetic_param_roof".into());
    let artifact = RecipeArtifact {
        meta: CurationMeta::new(
            asset_id,
            AssetKindId(RECIPE_ARTIFACT_KIND.into()),
            Provenance {
                author: AgentId("test_agent".into()),
                confidence: Confidence::Medium,
                lineage: Lineage::Freeform,
                rationale: Some("param-bearing installed recipe for test".into()),
                jurisdiction: None,
                catalog_dependencies: Vec::new(),
                evidence: Vec::new(),
            },
        )
        .with_scope(Scope::Project)
        .with_trust(Trust::Draft),
        body: RecipeBody::AuthoringScript { script },
        parameter_schema: serde_json::Value::Null,
        target_class: "roof_system".into(),
        supported_refinement_states: vec![RefinementState::Constructible],
        tests: Vec::new(),
    };

    let mut registry = RecipeArtifactRegistry::default();
    registry.insert(artifact);
    world.insert_resource(registry);

    let ranking = handle_select_recipe(
        &world,
        "roof_system".into(),
        serde_json::json!({ "target_state": "Constructible" }),
    )
    .expect("select_recipe should succeed");

    assert_eq!(ranking.len(), 1);
    let names: Vec<&str> = ranking[0]
        .parameters
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    assert!(
        names.contains(&"min_x") && names.contains(&"pitch_deg"),
        "parameters must surface declared property names, got {names:?}"
    );
    let pitch = ranking[0]
        .parameters
        .iter()
        .find(|p| p.name == "pitch_deg")
        .expect("pitch_deg present");
    assert_eq!(
        pitch.default,
        Some(serde_json::json!(45.0)),
        "default must come from parameter_defaults"
    );
    assert!(
        ranking[0].how_to_instantiate.contains("pitch_deg=45"),
        "hint must enumerate parameter names with defaults, got: {}",
        ranking[0].how_to_instantiate
    );
}

#[cfg(feature = "model-api")]
#[test]
fn select_recipe_hint_names_supported_target_state_for_capped_recipe() {
    use crate::curation::authoring_script::{AuthoringScript, MutationScope};
    use crate::curation::{
        provenance::{Confidence, Lineage, Provenance},
        scope_trust::{Scope, Trust},
        AssetId, AssetKindId, CurationMeta, RecipeArtifact, RecipeArtifactRegistry, RecipeBody,
        RECIPE_ARTIFACT_KIND,
    };
    use crate::plugins::refinement::{AgentId, RefinementState};

    let mut world = World::new();
    world.insert_resource(CapabilityRegistry::default());

    let asset_id = AssetId("installed_recipe/schematic_trim".into());
    let artifact = RecipeArtifact {
        meta: CurationMeta::new(
            asset_id,
            AssetKindId(RECIPE_ARTIFACT_KIND.into()),
            Provenance {
                author: AgentId("test_agent".into()),
                confidence: Confidence::Medium,
                lineage: Lineage::Freeform,
                rationale: Some("schematic-only trim recipe for test".into()),
                jurisdiction: None,
                catalog_dependencies: Vec::new(),
                evidence: Vec::new(),
            },
        )
        .with_scope(Scope::Project)
        .with_trust(Trust::Draft),
        body: RecipeBody::AuthoringScript {
            script: AuthoringScript::stub(MutationScope::None),
        },
        parameter_schema: serde_json::Value::Null,
        target_class: "trim".into(),
        supported_refinement_states: vec![RefinementState::Schematic],
        tests: Vec::new(),
    };

    let mut registry = RecipeArtifactRegistry::default();
    registry.insert(artifact);
    world.insert_resource(registry);

    let ranking = handle_select_recipe(&world, "trim".into(), serde_json::json!({}))
        .expect("select_recipe should succeed");

    assert_eq!(ranking.len(), 1);
    assert!(
        ranking[0]
            .how_to_instantiate
            .contains("target_state: \"Schematic\""),
        "hint must name the supported target_state for capped recipes, got: {}",
        ranking[0].how_to_instantiate
    );
}

#[cfg(feature = "model-api")]
#[test]
fn discover_curated_paths_surfaces_lower_state_recipe_instead_of_false_gap() {
    use crate::curation::authoring_script::{AuthoringScript, MutationScope};
    use crate::curation::{
        provenance::{Confidence, Lineage, Provenance},
        scope_trust::{Scope, Trust},
        AssetId, AssetKindId, CurationMeta, RecipeArtifact, RecipeArtifactRegistry, RecipeBody,
        RECIPE_ARTIFACT_KIND,
    };
    use crate::plugins::model_api::server::CuratedPathDiscoveryRequest;
    use crate::plugins::refinement::{AgentId, RefinementState};

    let mut world = World::new();
    world.insert_resource(CapabilityRegistry::default());

    let asset_id = AssetId("installed_recipe/schematic_trim".into());
    let artifact = RecipeArtifact {
        meta: CurationMeta::new(
            asset_id,
            AssetKindId(RECIPE_ARTIFACT_KIND.into()),
            Provenance {
                author: AgentId("test_agent".into()),
                confidence: Confidence::Medium,
                lineage: Lineage::Freeform,
                rationale: Some("schematic-only trim recipe for test".into()),
                jurisdiction: None,
                catalog_dependencies: Vec::new(),
                evidence: Vec::new(),
            },
        )
        .with_scope(Scope::Project)
        .with_trust(Trust::Draft),
        body: RecipeBody::AuthoringScript {
            script: AuthoringScript::stub(MutationScope::None),
        },
        parameter_schema: serde_json::Value::Null,
        target_class: "trim".into(),
        supported_refinement_states: vec![RefinementState::Schematic],
        tests: Vec::new(),
    };

    let mut registry = RecipeArtifactRegistry::default();
    registry.insert(artifact);
    world.insert_resource(registry);

    let discovery = handle_discover_curated_paths(
        &world,
        CuratedPathDiscoveryRequest {
            path_kind: Some("recipe".into()),
            element_class: Some("trim".into()),
            query: Some("white exterior trim boards".into()),
            context: serde_json::json!({ "target_state": "Constructible" }),
        },
    )
    .expect("discovery should succeed");

    assert!(
        discovery.no_curated_path.is_none(),
        "a lower-supported executable recipe is still a curated path; got false gap: {:?}",
        discovery.no_curated_path
    );
    assert_eq!(
        discovery
            .recipe_rankings
            .first()
            .map(|ranking| ranking.id.as_str()),
        Some("schematic_trim")
    );
    assert!(
        discovery.recipe_rankings[0]
            .how_to_instantiate
            .contains("target_state: \"Schematic\""),
        "hint must instruct the supported target_state, got: {}",
        discovery.recipe_rankings[0].how_to_instantiate
    );
}

#[cfg(feature = "model-api")]
#[test]
fn discover_curated_paths_resolves_element_class_alias_recipes() {
    use crate::capability_registry::{ElementClassDescriptor, ElementClassId};
    use crate::curation::authoring_script::{AuthoringScript, MutationScope};
    use crate::curation::{
        provenance::{Confidence, Lineage, Provenance},
        scope_trust::{Scope, Trust},
        AssetId, AssetKindId, CurationMeta, RecipeArtifact, RecipeArtifactRegistry, RecipeBody,
        RECIPE_ARTIFACT_KIND,
    };
    use crate::plugins::model_api::server::CuratedPathDiscoveryRequest;
    use crate::plugins::refinement::{AgentId, RefinementState};

    let mut registry = CapabilityRegistry::default();
    registry.register_element_class(ElementClassDescriptor {
        id: ElementClassId("trim".into()),
        label: "Trim".into(),
        description: "Architectural finish trim.".into(),
        semantic_roles: Vec::new(),
        class_min_obligations: Default::default(),
        class_min_promotion_critical_paths: Default::default(),
        parameter_schema: serde_json::Value::Null,
    });
    registry.register_element_class(ElementClassDescriptor {
        id: ElementClassId("architectural_trim".into()),
        label: "Architectural Trim".into(),
        description:
            "Architectural finish trim. Alias of `trim` for explicit architectural vocabulary."
                .into(),
        semantic_roles: Vec::new(),
        class_min_obligations: Default::default(),
        class_min_promotion_critical_paths: Default::default(),
        parameter_schema: serde_json::Value::Null,
    });

    let mut world = World::new();
    world.insert_resource(registry);

    let asset_id = AssetId("installed_recipe/simple_trim_board".into());
    let artifact = RecipeArtifact {
        meta: CurationMeta::new(
            asset_id,
            AssetKindId(RECIPE_ARTIFACT_KIND.into()),
            Provenance {
                author: AgentId("test_agent".into()),
                confidence: Confidence::Medium,
                lineage: Lineage::Freeform,
                rationale: Some("simple trim board recipe for test".into()),
                jurisdiction: None,
                catalog_dependencies: Vec::new(),
                evidence: Vec::new(),
            },
        )
        .with_scope(Scope::Project)
        .with_trust(Trust::Draft),
        body: RecipeBody::AuthoringScript {
            script: AuthoringScript::stub(MutationScope::None),
        },
        parameter_schema: serde_json::Value::Null,
        target_class: "trim".into(),
        supported_refinement_states: vec![RefinementState::Schematic],
        tests: Vec::new(),
    };
    let mut recipes = RecipeArtifactRegistry::default();
    recipes.insert(artifact);
    world.insert_resource(recipes);

    let discovery = handle_discover_curated_paths(
        &world,
        CuratedPathDiscoveryRequest {
            path_kind: Some("recipe".into()),
            element_class: Some("architectural_trim".into()),
            query: Some("white corner trim boards".into()),
            context: serde_json::json!({ "target_state": "Schematic" }),
        },
    )
    .expect("alias discovery should succeed");

    assert!(
        discovery.no_curated_path.is_none(),
        "alias classes must not produce a false corpus gap when their canonical class has a recipe"
    );
    assert_eq!(
        discovery
            .recipe_rankings
            .first()
            .map(|ranking| ranking.id.as_str()),
        Some("simple_trim_board")
    );
    assert_eq!(discovery.recipe_rankings[0].target_class, "trim");
    assert_eq!(discovery.suggested_next_tool, "instantiate_recipe");
}

// ---------------------------------------------------------------------------
// Change 2 — resolve_obligation handler
// ---------------------------------------------------------------------------

/// Build a minimal world with the command pipeline and a single entity that
/// has an ObligationSet with one `Unresolved` domain-neutral obligation.
#[cfg(feature = "model-api")]
fn obligation_test_world() -> (bevy::prelude::World, bevy::ecs::entity::Entity) {
    use crate::plugins::refinement::{Obligation, ObligationId, ObligationSet, SemanticRole};

    let mut world = init_model_api_test_world();
    let entity = world
        .spawn((
            ElementId(9001),
            crate::plugins::refinement::RefinementStateComponent {
                state: crate::plugins::refinement::RefinementState::Conceptual,
            },
        ))
        .id();

    world.entity_mut(entity).insert(ObligationSet {
        entries: vec![Obligation {
            id: ObligationId("test_ob".into()),
            role: SemanticRole("primary_structure".into()),
            required_by_state: crate::plugins::refinement::RefinementState::Schematic,
            status: crate::plugins::refinement::ObligationStatus::Unresolved,
        }],
    });

    (world, entity)
}

#[cfg(feature = "model-api")]
#[test]
fn resolve_obligation_sets_satisfied_by() {
    use crate::plugins::model_api::request::{ObligationResolution, ResolveObligationRequest};
    use crate::plugins::refinement::{ObligationSet, ObligationStatus};

    let (mut world, entity) = obligation_test_world();
    // Spawn the "child" entity that satisfies the obligation.
    world.spawn((ElementId(9999),));

    let result = handle_resolve_obligation(
        &mut world,
        ResolveObligationRequest {
            element_id: 9001,
            obligation_id: "test_ob".into(),
            resolution: ObligationResolution::SatisfiedBy { element_id: 9999 },
        },
    )
    .expect("SatisfiedBy resolution must succeed");

    assert_eq!(result.new_status, "SatisfiedBy:9999");
    // Verify the component was actually updated.
    let set = world
        .get::<ObligationSet>(entity)
        .expect("ObligationSet present");
    assert_eq!(set.entries[0].status, ObligationStatus::SatisfiedBy(9999));
}

#[cfg(feature = "model-api")]
#[test]
fn resolve_obligation_sets_deferred() {
    use crate::plugins::model_api::request::{ObligationResolution, ResolveObligationRequest};
    use crate::plugins::refinement::{ObligationSet, ObligationStatus};

    let (mut world, entity) = obligation_test_world();

    let result = handle_resolve_obligation(
        &mut world,
        ResolveObligationRequest {
            element_id: 9001,
            obligation_id: "test_ob".into(),
            resolution: ObligationResolution::Deferred {
                reason: "awaiting SE input".into(),
            },
        },
    )
    .expect("Deferred resolution must succeed");

    assert!(result.new_status.starts_with("Deferred:"));
    let set = world.get::<ObligationSet>(entity).expect("ObligationSet");
    assert!(matches!(
        &set.entries[0].status,
        ObligationStatus::Deferred(r) if r == "awaiting SE input"
    ));
}

#[cfg(feature = "model-api")]
#[test]
fn resolve_obligation_sets_waived() {
    use crate::plugins::model_api::request::{ObligationResolution, ResolveObligationRequest};
    use crate::plugins::refinement::{ObligationSet, ObligationStatus};

    let (mut world, entity) = obligation_test_world();

    let result = handle_resolve_obligation(
        &mut world,
        ResolveObligationRequest {
            element_id: 9001,
            obligation_id: "test_ob".into(),
            resolution: ObligationResolution::Waived {
                rationale: "out of scope".into(),
            },
        },
    )
    .expect("Waived resolution must succeed");

    assert!(result.new_status.starts_with("Waived:"));
    let set = world.get::<ObligationSet>(entity).expect("ObligationSet");
    assert!(matches!(
        &set.entries[0].status,
        ObligationStatus::Waived(r) if r == "out of scope"
    ));
}

#[cfg(feature = "model-api")]
#[test]
fn resolve_obligation_errors_on_unknown_obligation_id() {
    use crate::plugins::model_api::request::{ObligationResolution, ResolveObligationRequest};

    let (mut world, _) = obligation_test_world();

    let err = handle_resolve_obligation(
        &mut world,
        ResolveObligationRequest {
            element_id: 9001,
            obligation_id: "nonexistent_ob".into(),
            resolution: ObligationResolution::Waived {
                rationale: "test".into(),
            },
        },
    )
    .expect_err("unknown obligation id must return an error");

    assert!(
        err.contains("nonexistent_ob"),
        "error must name the unknown obligation id: {err}"
    );
}

#[cfg(feature = "model-api")]
#[test]
fn resolve_obligation_errors_on_missing_obligation_set() {
    use crate::plugins::model_api::request::{ObligationResolution, ResolveObligationRequest};

    let mut world = init_model_api_test_world();
    // Entity with no ObligationSet.
    world.spawn((
        ElementId(9002),
        crate::plugins::refinement::RefinementStateComponent::default(),
    ));

    let err = handle_resolve_obligation(
        &mut world,
        ResolveObligationRequest {
            element_id: 9002,
            obligation_id: "load_path".into(),
            resolution: ObligationResolution::Waived {
                rationale: "test".into(),
            },
        },
    )
    .expect_err("missing ObligationSet must return an error");

    assert!(
        err.to_lowercase().contains("no obligationset")
            || err.to_lowercase().contains("obligation"),
        "error must mention ObligationSet: {err}"
    );
}

#[cfg(feature = "model-api")]
#[test]
fn resolve_obligation_errors_when_satisfied_by_child_missing() {
    use crate::plugins::model_api::request::{ObligationResolution, ResolveObligationRequest};

    let (mut world, _) = obligation_test_world();
    // Do NOT spawn entity 8888 — it doesn't exist.

    let err = handle_resolve_obligation(
        &mut world,
        ResolveObligationRequest {
            element_id: 9001,
            obligation_id: "test_ob".into(),
            resolution: ObligationResolution::SatisfiedBy { element_id: 8888 },
        },
    )
    .expect_err("SatisfiedBy with missing child must return an error");

    assert!(
        err.contains("8888"),
        "error must reference the missing child id: {err}"
    );
}

// ---------------------------------------------------------------------------
// PP82/ADR-042 — recipe instantiation executes AuthoringScript
// ---------------------------------------------------------------------------

/// Build a minimal AuthoringScript that creates one box via `create_box` and
/// binds the returned `element_id`.  Uses only tools supported by
/// `ModelApiStepExecutor`.
#[cfg(feature = "model-api")]
fn build_two_box_recipe_script() -> crate::curation::authoring_script::AuthoringScript {
    use crate::curation::authoring_script::{
        ArgExpr, AuthoringScript, McpToolId, MutationScope, OutputPath, ScriptInstruction, Step,
        StepId,
    };
    use std::collections::{BTreeMap, BTreeSet};

    let mut script = AuthoringScript::stub(MutationScope::ProjectRoot);
    script.allowed_tools = [McpToolId::new("create_box")]
        .into_iter()
        .collect::<BTreeSet<_>>();

    // Step 1: create first box (wall slab A)
    let step_a = Step {
        id: StepId::new("box_a"),
        tool: McpToolId::new("create_box"),
        args: {
            let mut m = BTreeMap::new();
            m.insert(
                "center".into(),
                ArgExpr::Literal {
                    value: serde_json::json!([0.0, 1.0, 0.0]),
                },
            );
            m.insert(
                "half_extents".into(),
                ArgExpr::Literal {
                    value: serde_json::json!([1.0, 1.0, 0.1]),
                },
            );
            m
        },
        bindings: {
            let mut m = BTreeMap::new();
            m.insert("id_a".into(), OutputPath::new("element_id"));
            m
        },
        essential: true,
        precondition: None,
    };

    // Step 2: create second box (wall slab B), referencing no prior step
    let step_b = Step {
        id: StepId::new("box_b"),
        tool: McpToolId::new("create_box"),
        args: {
            let mut m = BTreeMap::new();
            m.insert(
                "center".into(),
                ArgExpr::Literal {
                    value: serde_json::json!([3.0, 1.0, 0.0]),
                },
            );
            m.insert(
                "half_extents".into(),
                ArgExpr::Literal {
                    value: serde_json::json!([1.0, 1.0, 0.1]),
                },
            );
            m
        },
        bindings: BTreeMap::new(),
        essential: true,
        precondition: None,
    };

    script.steps = vec![
        ScriptInstruction::Call(step_a),
        ScriptInstruction::Call(step_b),
    ];
    script
}

/// Build a document-scoped reusable member recipe. The second step consumes
/// the generated Definition id from the first step, exercising the exact
/// binding path architecture recipes use for repeated framing members.
#[cfg(feature = "model-api")]
fn build_definition_occurrence_recipe_script() -> crate::curation::authoring_script::AuthoringScript
{
    use crate::curation::authoring_script::{
        ArgExpr, AuthoringScript, McpToolId, MutationScope, OutputPath, ScriptInstruction, Step,
        StepId,
    };
    use std::collections::{BTreeMap, BTreeSet};

    let mut script = AuthoringScript::stub(MutationScope::ProjectRoot);
    script.allowed_tools = [
        McpToolId::new("definition.create"),
        McpToolId::new("occurrence.place"),
    ]
    .into_iter()
    .collect::<BTreeSet<_>>();

    let definition_request = make_rect_extrusion_request();
    let definition_args = definition_request
        .as_object()
        .expect("definition fixture is an object")
        .iter()
        .map(|(key, value)| {
            (
                key.clone(),
                ArgExpr::Literal {
                    value: value.clone(),
                },
            )
        })
        .collect();
    let create_definition = Step {
        id: StepId::new("member_definition"),
        tool: McpToolId::new("definition.create"),
        args: definition_args,
        bindings: BTreeMap::from([("definition_id".into(), OutputPath::new("definition_id"))]),
        essential: true,
        precondition: None,
    };
    let place_occurrence = Step {
        id: StepId::new("member_occurrence"),
        tool: McpToolId::new("occurrence.place"),
        args: BTreeMap::from([
            (
                "definition_id".into(),
                ArgExpr::StepOutput {
                    step_id: StepId::new("member_definition"),
                    path: OutputPath::new("definition_id"),
                },
            ),
            (
                "label".into(),
                ArgExpr::Literal {
                    value: serde_json::json!("Reusable framing member"),
                },
            ),
            (
                "offset".into(),
                ArgExpr::Literal {
                    value: serde_json::json!([1.0, 2.0, 3.0]),
                },
            ),
        ]),
        bindings: BTreeMap::from([("element_id".into(), OutputPath::new("element_id"))]),
        essential: true,
        precondition: None,
    };
    script.steps = vec![
        ScriptInstruction::Call(create_definition),
        ScriptInstruction::Call(place_occurrence),
    ];
    script
}

/// Insert a test AuthoringScript recipe artifact into a fresh
/// `RecipeArtifactRegistry` on the world.
#[cfg(feature = "model-api")]
fn install_two_box_recipe(world: &mut World, family_id: &str, target_class: &str) {
    use crate::plugins::refinement::RefinementState;

    install_two_box_recipe_with_states(
        world,
        family_id,
        target_class,
        vec![RefinementState::Schematic, RefinementState::Constructible],
    );
}

#[cfg(feature = "model-api")]
fn install_two_box_recipe_with_states(
    world: &mut World,
    family_id: &str,
    target_class: &str,
    supported_refinement_states: Vec<crate::plugins::refinement::RefinementState>,
) {
    use crate::curation::{
        provenance::{Confidence, Lineage, Provenance},
        scope_trust::{Scope, Trust},
        AssetId, AssetKindId, CurationMeta, RecipeArtifact, RecipeArtifactRegistry, RecipeBody,
        RECIPE_ARTIFACT_KIND,
    };
    use crate::plugins::refinement::AgentId;

    let asset_id = AssetId(format!("installed_recipe/{family_id}"));
    let artifact = RecipeArtifact {
        meta: CurationMeta::new(
            asset_id,
            AssetKindId(RECIPE_ARTIFACT_KIND.into()),
            Provenance {
                author: AgentId("test_agent".into()),
                confidence: Confidence::High,
                lineage: Lineage::Freeform,
                rationale: Some("test two-box recipe".into()),
                jurisdiction: None,
                catalog_dependencies: Vec::new(),
                evidence: Vec::new(),
            },
        )
        .with_scope(Scope::Project)
        .with_trust(Trust::Draft),
        body: RecipeBody::AuthoringScript {
            script: build_two_box_recipe_script(),
        },
        parameter_schema: serde_json::json!({"type": "object", "properties": {}}),
        target_class: target_class.into(),
        supported_refinement_states,
        tests: Vec::new(),
    };
    let mut registry = world
        .get_resource_mut::<RecipeArtifactRegistry>()
        .unwrap_or_else(|| {
            panic!(
                "RecipeArtifactRegistry must be initialized before calling install_two_box_recipe"
            )
        });
    registry.insert(artifact);
}

#[cfg(feature = "model-api")]
fn install_definition_occurrence_recipe(
    world: &mut World,
    family_id: &str,
    target_class: &str,
    script: crate::curation::authoring_script::AuthoringScript,
) {
    use crate::curation::{
        provenance::{Confidence, Lineage, Provenance},
        scope_trust::{Scope, Trust},
        AssetId, AssetKindId, CurationMeta, RecipeArtifact, RecipeArtifactRegistry, RecipeBody,
        RECIPE_ARTIFACT_KIND,
    };
    use crate::plugins::refinement::{AgentId, RefinementState};

    let artifact = RecipeArtifact {
        meta: CurationMeta::new(
            AssetId(format!("installed_recipe/{family_id}")),
            AssetKindId(RECIPE_ARTIFACT_KIND.into()),
            Provenance {
                author: AgentId("test_agent".into()),
                confidence: Confidence::High,
                lineage: Lineage::Freeform,
                rationale: Some("test reusable Definition/Occurrence recipe".into()),
                jurisdiction: None,
                catalog_dependencies: Vec::new(),
                evidence: Vec::new(),
            },
        )
        .with_scope(Scope::Project)
        .with_trust(Trust::Draft),
        body: RecipeBody::AuthoringScript { script },
        parameter_schema: serde_json::json!({"type": "object", "properties": {}}),
        target_class: target_class.into(),
        supported_refinement_states: vec![RefinementState::Constructible],
        tests: Vec::new(),
    };
    world
        .resource_mut::<RecipeArtifactRegistry>()
        .insert(artifact);
}

#[cfg(feature = "model-api")]
#[test]
fn instantiate_recipe_unknown_family_refuses_before_any_authored_effect() {
    let mut world = init_model_api_test_world();
    let next_id = world.resource::<ElementIdAllocator>().next_value();
    let revision = world.resource::<History>().revision_token();
    let error = handle_instantiate_recipe(
        &mut world,
        InstantiateRecipeRequest {
            family_id: "invented-recipe".into(),
            target_class: "unclassified".into(),
            parameters: json!({}),
            placement: None,
            target_state: Some("Conceptual".into()),
        },
    )
    .unwrap_err();
    assert!(error.contains("not installed or registered"));
    assert!(list_entities(&world).is_empty());
    assert_eq!(world.resource::<ElementIdAllocator>().next_value(), next_id);
    assert_eq!(world.resource::<History>().revision_token(), revision);
    assert_eq!(world.resource::<History>().undo_stack_len(), 0);
}

#[cfg(feature = "model-api")]
#[test]
fn instantiate_recipe_can_create_definition_and_bind_reusable_occurrence() {
    use crate::capability_registry::{ElementClassDescriptor, ElementClassId};
    use crate::plugins::modeling::occurrence::OccurrenceIdentity;
    use crate::plugins::refinement::SemanticRole;

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_element_class(ElementClassDescriptor {
            id: ElementClassId("framing_system".into()),
            label: "Framing System".into(),
            description: "Reusable framing recipe test class".into(),
            semantic_roles: vec![SemanticRole("primary_structure".into())],
            class_min_obligations: std::collections::HashMap::new(),
            class_min_promotion_critical_paths: std::collections::HashMap::new(),
            parameter_schema: serde_json::json!({}),
        });
    world.insert_resource(crate::curation::RecipeArtifactRegistry::default());
    install_definition_occurrence_recipe(
        &mut world,
        "definition_occurrence_framing",
        "framing_system",
        build_definition_occurrence_recipe_script(),
    );
    world.register_component::<ElementId>();

    let result = handle_instantiate_recipe(
        &mut world,
        InstantiateRecipeRequest {
            family_id: "definition_occurrence_framing".into(),
            target_class: "framing_system".into(),
            parameters: serde_json::json!({}),
            placement: None,
            target_state: Some("Constructible".into()),
        },
    )
    .expect("Definition/Occurrence recipe must execute");

    assert_eq!(result.steps_run_count, 2);
    assert_eq!(handle_list_definitions(&world).len(), 1);
    assert_eq!(result.created_element_ids.len(), 1);
    let occurrence_id = ElementId(result.created_element_ids[0]);
    let occurrence_entity =
        find_entity_by_element_id(&mut world, occurrence_id).expect("recipe occurrence exists");
    let identity = world
        .get::<OccurrenceIdentity>(occurrence_entity)
        .expect("created element is a reusable Occurrence");
    assert_eq!(
        identity.definition_id.to_string(),
        handle_list_definitions(&world)[0].definition_id
    );
    let snapshot = get_entity_snapshot(&world, occurrence_id).expect("occurrence resolves");
    assert_eq!(snapshot["offset"], serde_json::json!([1.0, 2.0, 3.0]));
    let definition = handle_list_definitions(&world)[0].definition_id.clone();
    assert_eq!(world.resource::<History>().undo_stack_len(), 1);
    world.resource_mut::<PendingCommandQueue>().queue_undo();
    flush_model_api_write_pipeline(&mut world);
    assert!(list_entities(&world).is_empty());
    assert!(handle_list_definitions(&world).is_empty());
    world.resource_mut::<PendingCommandQueue>().queue_redo();
    flush_model_api_write_pipeline(&mut world);
    assert_eq!(handle_list_definitions(&world)[0].definition_id, definition);
    assert_eq!(
        get_entity_snapshot(&world, occurrence_id).unwrap(),
        snapshot
    );
}

#[cfg(feature = "model-api")]
#[test]
fn failed_recipe_rolls_back_created_definition_before_returning_error() {
    use crate::capability_registry::{ElementClassDescriptor, ElementClassId};
    use crate::curation::authoring_script::{ArgExpr, ScriptInstruction};
    use crate::plugins::refinement::SemanticRole;

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_element_class(ElementClassDescriptor {
            id: ElementClassId("framing_system".into()),
            label: "Framing System".into(),
            description: "Reusable framing recipe rollback test class".into(),
            semantic_roles: vec![SemanticRole("primary_structure".into())],
            class_min_obligations: std::collections::HashMap::new(),
            class_min_promotion_critical_paths: std::collections::HashMap::new(),
            parameter_schema: serde_json::json!({}),
        });
    world.insert_resource(crate::curation::RecipeArtifactRegistry::default());
    world.register_component::<ElementId>();

    let mut script = build_definition_occurrence_recipe_script();
    let ScriptInstruction::Call(place) = &mut script.steps[1] else {
        panic!("second fixture step must place an occurrence");
    };
    place.args.insert(
        "definition_id".into(),
        ArgExpr::Literal {
            value: serde_json::json!("missing-definition"),
        },
    );
    install_definition_occurrence_recipe(
        &mut world,
        "failing_definition_occurrence_framing",
        "framing_system",
        script,
    );

    let error = handle_instantiate_recipe(
        &mut world,
        InstantiateRecipeRequest {
            family_id: "failing_definition_occurrence_framing".into(),
            target_class: "framing_system".into(),
            parameters: serde_json::json!({}),
            placement: None,
            target_state: Some("Constructible".into()),
        },
    )
    .expect_err("failed occurrence placement must fail the recipe atomically");

    assert!(error.contains("rolled back"), "unexpected error: {error}");
    assert!(
        handle_list_definitions(&world).is_empty(),
        "the Definition created by an earlier recipe step must be undone"
    );
    assert!(
        list_entities(&world).is_empty(),
        "the recipe root and any partial output must be undone"
    );
}

/// An installed `AuthoringScript` recipe, when passed to `instantiate_recipe`,
/// must:
///   1. Create the root semantic anchor entity.
///   2. Create every entity the script's steps produce (two boxes here).
///   3. Return `steps_run_count` matching the script's step count.
///   4. Return `recipe_id_used` equal to the requested family id.
///   5. Leave all created entities in the authored model (verifiable via
///      list_entities).
///   6. Undo and redo the complete result in one history operation.
#[cfg(feature = "model-api")]
#[test]
fn instantiate_recipe_with_authoring_script_creates_sub_elements_and_is_undoable() {
    use crate::capability_registry::{ElementClassDescriptor, ElementClassId};
    use crate::plugins::refinement::SemanticRole;

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_factory(crate::plugins::modeling::group::GroupFactory);

    // Register "wall_assembly" as a semantic element class so that
    // handle_instantiate_recipe's element_class validation passes.
    world
        .resource_mut::<CapabilityRegistry>()
        .register_element_class(ElementClassDescriptor {
            id: ElementClassId("wall_assembly".into()),
            label: "Wall Assembly".into(),
            description: "Test element class for recipe instantiation.".into(),
            semantic_roles: vec![SemanticRole("primary_structure".into())],
            class_min_obligations: std::collections::HashMap::new(),
            class_min_promotion_critical_paths: std::collections::HashMap::new(),
            parameter_schema: serde_json::json!({}),
        });

    world.insert_resource(crate::curation::RecipeArtifactRegistry::default());
    install_two_box_recipe(&mut world, "two_box_wall", "wall_assembly");

    // Pre-register ElementId so that handle_instantiate_recipe's
    // collect_ids closure can create a QueryState for it on the first
    // call (before any ElementId entity has been spawned). Without this,
    // World::try_query::<(&ElementId,)>() returns None on a fresh world
    // where the component has never been used.
    world.register_component::<crate::plugins::identity::ElementId>();

    let entity_count_before = list_entities(&world).len();

    // Recipe roots are born Conceptual; the recipe then resolves and promotes
    // the aggregate to the requested Constructible state.
    let result = handle_instantiate_recipe(
        &mut world,
        InstantiateRecipeRequest {
            family_id: "two_box_wall".into(),
            target_class: "wall_assembly".into(),
            parameters: serde_json::json!({}),
            placement: None,
            target_state: Some("Constructible".into()),
        },
    )
    .expect("AuthoringScript recipe instantiation must succeed");

    // Root entity was created; verify it is inspectable in the world.
    // (ElementIdAllocator starts at 0, so id 0 is a valid first id.)
    assert!(
        get_entity_snapshot(
            &world,
            crate::plugins::identity::ElementId(result.root_element_id)
        )
        .is_some(),
        "root_element_id {} must refer to an existing entity",
        result.root_element_id
    );

    // Two boxes were created by the script steps.
    assert_eq!(
        result.created_element_ids.len(),
        2,
        "script has two create_box steps → two sub-elements must be created; \
         got {:?}",
        result.created_element_ids
    );

    // No created id is the root anchor.
    assert!(
        !result.created_element_ids.contains(&result.root_element_id),
        "root_element_id must not appear in created_element_ids"
    );

    // steps_run_count reflects the two-step script.
    assert_eq!(
        result.steps_run_count, 2,
        "steps_run_count must equal the number of executed script steps"
    );

    // recipe_id_used must echo back the requested family id.
    assert_eq!(
        result.recipe_id_used.as_deref(),
        Some("two_box_wall"),
        "recipe_id_used must match the requested family id"
    );

    // All created entities are visible through list_entities.
    let entity_count_after = list_entities(&world).len();
    // Root + 2 script boxes = 3 new entities minimum.
    assert!(
        entity_count_after >= entity_count_before + 3,
        "list_entities must see root + at least 2 script boxes; \
         before={entity_count_before}, after={entity_count_after}"
    );

    let root_entity = find_entity_by_element_id(
        &mut world,
        crate::plugins::identity::ElementId(result.root_element_id),
    )
    .expect("root anchor must exist");
    assert!(
        world
            .get::<crate::capability_registry::ElementClassAssignment>(root_entity)
            .is_none(),
        "the tiny recipe anchor must not retain the semantic system class once grouped"
    );

    let group_id = result
        .group_element_id
        .expect("recipe-created geometry must be grouped");
    let group_entity =
        find_entity_by_element_id(&mut world, crate::plugins::identity::ElementId(group_id))
            .expect("recipe output group must exist");
    let assignment = world
        .get::<crate::capability_registry::ElementClassAssignment>(group_entity)
        .expect("recipe output group must carry the semantic class");
    assert_eq!(assignment.element_class.0, "wall_assembly");

    // Exercise actual history, not merely the presence of some queued entry.
    let mut ids: Vec<_> = collect_element_ids(&mut world).into_iter().collect();
    ids.sort_unstable();
    let expected = serde_json::to_value(get_entities_details(&world, ids.clone())).unwrap();
    assert_eq!(world.resource::<History>().undo_stack_len(), 1);
    world.resource_mut::<PendingCommandQueue>().queue_undo();
    flush_model_api_write_pipeline(&mut world);
    assert_eq!(list_entities(&world).len(), entity_count_before);
    world.resource_mut::<PendingCommandQueue>().queue_redo();
    flush_model_api_write_pipeline(&mut world);
    assert_eq!(
        serde_json::to_value(get_entities_details(&world, ids.clone())).unwrap(),
        expected,
        "one redo must restore geometry and every generated member/group annotation"
    );
    for id in ids {
        assert_eq!(
            handle_get_authoring_provenance(&world, id).unwrap().mode,
            "ViaRecipe:two_box_wall"
        );
    }
    let queue = world.resource::<crate::plugins::history::PendingCommandQueue>();
    assert!(
        queue.commands.is_empty(),
        "PendingCommandQueue must be empty after flush — all commands were committed"
    );
}

#[cfg(feature = "model-api")]
#[test]
fn instantiate_recipe_placement_transforms_geometry_without_physical_root() {
    use crate::capability_registry::{ElementClassDescriptor, ElementClassId};
    use crate::plugins::refinement::SemanticRole;

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_factory(crate::plugins::modeling::group::GroupFactory);
    world
        .resource_mut::<CapabilityRegistry>()
        .register_element_class(ElementClassDescriptor {
            id: ElementClassId("wall_assembly".into()),
            label: "Wall Assembly".into(),
            description: "Test element class for placed recipe instantiation.".into(),
            semantic_roles: vec![SemanticRole("primary_structure".into())],
            class_min_obligations: std::collections::HashMap::new(),
            class_min_promotion_critical_paths: std::collections::HashMap::new(),
            parameter_schema: serde_json::json!({}),
        });
    world.insert_resource(crate::curation::RecipeArtifactRegistry::default());
    install_two_box_recipe(&mut world, "two_box_wall", "wall_assembly");
    world.register_component::<crate::plugins::identity::ElementId>();

    let result = handle_instantiate_recipe(
        &mut world,
        InstantiateRecipeRequest {
            family_id: "two_box_wall".into(),
            target_class: "wall_assembly".into(),
            parameters: serde_json::json!({}),
            placement: Some(InstantiateRecipePlacement {
                translate: [10.0, 5.0, -2.0],
                rotate_euler_deg: [0.0, 0.0, 0.0],
            }),
            target_state: Some("Constructible".into()),
        },
    )
    .expect("placed recipe instantiation must succeed");

    assert_eq!(result.created_element_ids.len(), 2);
    let first = get_entity_snapshot(&world, ElementId(result.created_element_ids[0]))
        .expect("first recipe box exists");
    let second = get_entity_snapshot(&world, ElementId(result.created_element_ids[1]))
        .expect("second recipe box exists");
    assert_eq!(first["centre"], json!([10.0, 6.0, -2.0]));
    assert_eq!(second["centre"], json!([13.0, 6.0, -2.0]));

    let root = get_entity_snapshot(&world, ElementId(result.root_element_id))
        .expect("root locator exists");
    assert!(root.get("Group").is_some(), "{root}");
    assert!(
        capture_snapshot_by_id(&world, ElementId(result.root_element_id))
            .unwrap()
            .bounds()
            .is_none()
    );
    let group = ElementId(result.group_element_id.unwrap());
    let expected = compute_group_bounds_from_world(
        &world,
        &result
            .created_element_ids
            .iter()
            .copied()
            .map(ElementId)
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let actual = compute_group_bounds_from_world(&world, &[group]).unwrap();
    assert_eq!(actual.min, expected.min);
    assert_eq!(actual.max, expected.max);
    let error = handle_promote_refinement(
        &mut world,
        result.root_element_id,
        "Schematic".into(),
        None,
        json!({}),
    )
    .unwrap_err();
    assert!(
        error.contains("empty unclassified group or recipe locator"),
        "{error}"
    );
    assert_eq!(
        get_entity_snapshot(&world, ElementId(result.root_element_id)).unwrap(),
        root
    );
    let ids = collect_element_ids(&mut world);
    world.resource_mut::<PendingCommandQueue>().queue_undo();
    crate::plugins::commands::flush_queued_commands(&mut world);
    assert!(collect_element_ids(&mut world).is_empty());
    world.resource_mut::<PendingCommandQueue>().queue_redo();
    crate::plugins::commands::flush_queued_commands(&mut world);
    assert_eq!(collect_element_ids(&mut world), ids);
    assert_eq!(
        get_entity_snapshot(&world, ElementId(result.root_element_id)).unwrap(),
        root
    );
    let actual = compute_group_bounds_from_world(&world, &[group]).unwrap();
    assert_eq!(actual.min, expected.min);
    assert_eq!(actual.max, expected.max);
}

#[cfg(feature = "model-api")]
#[test]
fn instantiate_recipe_at_creation_state_materializes_without_promote_error() {
    use crate::capability_registry::{ElementClassDescriptor, ElementClassId};
    use crate::plugins::refinement::SemanticRole;

    let mut world = init_model_api_test_world();

    world
        .resource_mut::<CapabilityRegistry>()
        .register_element_class(ElementClassDescriptor {
            id: ElementClassId("wall_assembly".into()),
            label: "Wall Assembly".into(),
            description: "Test element class for same-level recipe instantiation.".into(),
            semantic_roles: vec![SemanticRole("primary_structure".into())],
            class_min_obligations: std::collections::HashMap::new(),
            class_min_promotion_critical_paths: std::collections::HashMap::new(),
            parameter_schema: serde_json::json!({}),
        });

    world.insert_resource(crate::curation::RecipeArtifactRegistry::default());
    install_two_box_recipe(&mut world, "two_box_wall", "wall_assembly");
    world.register_component::<crate::plugins::identity::ElementId>();

    let result = handle_instantiate_recipe(
        &mut world,
        InstantiateRecipeRequest {
            family_id: "two_box_wall".into(),
            target_class: "wall_assembly".into(),
            parameters: serde_json::json!({}),
            placement: None,
            target_state: Some("Schematic".into()),
        },
    )
    .expect("same-level executable recipe instantiation must materialize cleanly");

    assert_eq!(result.state, "Schematic");
    assert_eq!(result.steps_run_count, 2);
    assert_eq!(
        result.created_element_ids.len(),
        2,
        "script-created elements must be reported instead of hidden behind a promotion error"
    );
    assert!(
        result.promotion_blocked.is_none(),
        "same-level materialization is not a blocked promotion"
    );
}

#[cfg(feature = "model-api")]
#[test]
fn instantiate_recipe_can_materialize_an_honest_conceptual_aggregate() {
    use crate::capability_registry::{ElementClassDescriptor, ElementClassId};
    use crate::plugins::refinement::{RefinementState, RefinementStateComponent, SemanticRole};

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_element_class(ElementClassDescriptor {
            id: ElementClassId("conceptual_building_block".into()),
            label: "Conceptual Building Block".into(),
            description: "Test class for Conceptual recipe instantiation.".into(),
            semantic_roles: vec![SemanticRole("conceptual_massing".into())],
            class_min_obligations: std::collections::HashMap::new(),
            class_min_promotion_critical_paths: std::collections::HashMap::new(),
            parameter_schema: serde_json::json!({}),
        });
    world.insert_resource(crate::curation::RecipeArtifactRegistry::default());
    install_two_box_recipe_with_states(
        &mut world,
        "conceptual_massing",
        "conceptual_building_block",
        vec![RefinementState::Conceptual],
    );

    let result = handle_instantiate_recipe(
        &mut world,
        InstantiateRecipeRequest {
            family_id: "conceptual_massing".into(),
            target_class: "conceptual_building_block".into(),
            parameters: serde_json::json!({}),
            placement: None,
            target_state: Some("Conceptual".into()),
        },
    )
    .expect("Conceptual recipe must materialize without an illegal downward promotion");

    assert_eq!(result.state, "Conceptual");
    assert_eq!(result.steps_run_count, 2);
    assert_eq!(result.created_element_ids.len(), 2);
    assert!(result.promotion_blocked.is_none());
    let group_id = result.group_element_id.expect("recipe output aggregate");
    let group = find_entity_by_element_id(&mut world, ElementId(group_id))
        .expect("Conceptual aggregate exists");
    assert_eq!(
        world
            .get::<RefinementStateComponent>(group)
            .expect("aggregate carries refinement state")
            .state,
        RefinementState::Conceptual
    );
}

#[cfg(feature = "model-api")]
#[test]
fn instantiate_recipe_hard_failure_rolls_back_root_and_completed_steps() {
    use crate::capability_registry::{ElementClassDescriptor, ElementClassId};
    use crate::curation::{AssetId, RecipeArtifactRegistry, RecipeBody};
    use crate::plugins::refinement::{RefinementState, SemanticRole};

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_element_class(ElementClassDescriptor {
            id: ElementClassId("conceptual_building_block".into()),
            label: "Conceptual Building Block".into(),
            description: "Test class for atomic recipe rollback.".into(),
            semantic_roles: vec![SemanticRole("conceptual_massing".into())],
            class_min_obligations: std::collections::HashMap::new(),
            class_min_promotion_critical_paths: std::collections::HashMap::new(),
            parameter_schema: serde_json::json!({}),
        });
    world.insert_resource(RecipeArtifactRegistry::default());
    install_two_box_recipe_with_states(
        &mut world,
        "failing_conceptual_massing",
        "conceptual_building_block",
        vec![RefinementState::Conceptual],
    );
    {
        let mut recipe_registry = world.resource_mut::<RecipeArtifactRegistry>();
        let artifact = recipe_registry
            .entries
            .get_mut(&AssetId(
                "installed_recipe/failing_conceptual_massing".into(),
            ))
            .expect("installed test recipe");
        let RecipeBody::AuthoringScript { script } = &mut artifact.body else {
            panic!("test recipe must be an AuthoringScript");
        };
        let crate::curation::authoring_script::ScriptInstruction::Call(second) =
            &mut script.steps[1]
        else {
            panic!("second instruction must be a call");
        };
        second.tool = crate::curation::authoring_script::McpToolId::new("missing_tool");
    }

    let control = handle_create_entity(
        &mut world,
        json!({
            "type": "box", "centre": [20.0, 0.0, 0.0], "half_extents": [0.5, 0.5, 0.5]
        }),
    )
    .unwrap();
    let control_snapshot = get_entity_snapshot(&world, ElementId(control)).unwrap();
    world.resource_mut::<PendingCommandQueue>().queue_undo();
    flush_model_api_write_pipeline(&mut world);
    let next_id = world.resource::<ElementIdAllocator>().next_value();
    let ids_before = collect_element_ids(&mut world);
    let history_depth_before = world
        .resource::<crate::plugins::history::History>()
        .undo_stack_len();
    let error = handle_instantiate_recipe(
        &mut world,
        InstantiateRecipeRequest {
            family_id: "failing_conceptual_massing".into(),
            target_class: "conceptual_building_block".into(),
            parameters: serde_json::json!({}),
            placement: None,
            target_state: Some("Conceptual".into()),
        },
    )
    .expect_err("hard replay failure must abort the complete instantiation");

    assert!(error.contains("rolled back"), "unexpected error: {error}");
    assert_eq!(
        collect_element_ids(&mut world),
        ids_before,
        "neither the root nor the first successful script step may persist"
    );
    assert_eq!(
        world
            .resource::<crate::plugins::history::History>()
            .undo_stack_len(),
        history_depth_before,
        "failed transaction must not remain in undo history"
    );
    assert_eq!(world.resource::<ElementIdAllocator>().next_value(), next_id);
    world.resource_mut::<PendingCommandQueue>().queue_redo();
    flush_model_api_write_pipeline(&mut world);
    assert_eq!(
        get_entity_snapshot(&world, ElementId(control)).unwrap(),
        control_snapshot,
        "failed recipe must preserve the human's prior redo branch"
    );
}

#[cfg(feature = "model-api")]
#[test]
fn instantiate_recipe_unmet_postcondition_rolls_back_root_and_steps() {
    use crate::capability_registry::{ElementClassDescriptor, ElementClassId};
    use crate::curation::{AssetId, RecipeArtifactRegistry, RecipeBody};
    use crate::plugins::refinement::{RefinementState, SemanticRole};

    let mut world = init_model_api_test_world();
    world
        .resource_mut::<CapabilityRegistry>()
        .register_element_class(ElementClassDescriptor {
            id: ElementClassId("conceptual_building_block".into()),
            label: "Conceptual Building Block".into(),
            description: "Test class for atomic recipe rollback.".into(),
            semantic_roles: vec![SemanticRole("conceptual_massing".into())],
            class_min_obligations: std::collections::HashMap::new(),
            class_min_promotion_critical_paths: std::collections::HashMap::new(),
            parameter_schema: serde_json::json!({}),
        });
    world.insert_resource(RecipeArtifactRegistry::default());
    install_two_box_recipe_with_states(
        &mut world,
        "failing_conceptual_massing",
        "conceptual_building_block",
        vec![RefinementState::Conceptual],
    );
    {
        let mut recipe_registry = world.resource_mut::<RecipeArtifactRegistry>();
        let artifact = recipe_registry
            .entries
            .get_mut(&AssetId(
                "installed_recipe/failing_conceptual_massing".into(),
            ))
            .expect("installed test recipe");
        let RecipeBody::AuthoringScript { script } = &mut artifact.body else {
            panic!("test recipe must be an AuthoringScript");
        };
        script
            .postconditions
            .push(crate::curation::Postcondition::Relation {
                relation_kind: "contains".into(),
                from: crate::curation::ArgExpr::Literal {
                    value: json!(999998),
                },
                to: crate::curation::ArgExpr::Literal {
                    value: json!(999999),
                },
            });
    }

    let control = handle_create_entity(
        &mut world,
        json!({
            "type": "box", "centre": [20.0, 0.0, 0.0], "half_extents": [0.5, 0.5, 0.5]
        }),
    )
    .unwrap();
    let control_snapshot = get_entity_snapshot(&world, ElementId(control)).unwrap();
    world.resource_mut::<PendingCommandQueue>().queue_undo();
    flush_model_api_write_pipeline(&mut world);
    let next_id = world.resource::<ElementIdAllocator>().next_value();
    let ids_before = collect_element_ids(&mut world);
    let history_depth_before = world
        .resource::<crate::plugins::history::History>()
        .undo_stack_len();
    let error = handle_instantiate_recipe(
        &mut world,
        InstantiateRecipeRequest {
            family_id: "failing_conceptual_massing".into(),
            target_class: "conceptual_building_block".into(),
            parameters: serde_json::json!({}),
            placement: None,
            target_state: Some("Conceptual".into()),
        },
    )
    .expect_err("hard replay failure must abort the complete instantiation");

    assert!(error.contains("postcondition"), "{error}");
    assert!(error.contains("rolled back"), "unexpected error: {error}");
    assert_eq!(
        collect_element_ids(&mut world),
        ids_before,
        "neither the root nor the first successful script step may persist"
    );
    assert_eq!(
        world
            .resource::<crate::plugins::history::History>()
            .undo_stack_len(),
        history_depth_before,
        "failed transaction must not remain in undo history"
    );
    assert_eq!(world.resource::<ElementIdAllocator>().next_value(), next_id);
    world.resource_mut::<PendingCommandQueue>().queue_redo();
    flush_model_api_write_pipeline(&mut world);
    assert_eq!(
        get_entity_snapshot(&world, ElementId(control)).unwrap(),
        control_snapshot,
        "failed recipe must preserve the human's prior redo branch"
    );
}

#[cfg(feature = "model-api")]
#[test]
fn instantiate_recipe_rejects_unsupported_target_state_before_creating_anchor() {
    use crate::capability_registry::{ElementClassDescriptor, ElementClassId};
    use crate::plugins::refinement::{RefinementState, SemanticRole};

    let mut world = init_model_api_test_world();

    world
        .resource_mut::<CapabilityRegistry>()
        .register_element_class(ElementClassDescriptor {
            id: ElementClassId("wall_assembly".into()),
            label: "Wall Assembly".into(),
            description: "Test element class for unsupported-state recipe instantiation.".into(),
            semantic_roles: vec![SemanticRole("primary_structure".into())],
            class_min_obligations: std::collections::HashMap::new(),
            class_min_promotion_critical_paths: std::collections::HashMap::new(),
            parameter_schema: serde_json::json!({}),
        });

    world.insert_resource(crate::curation::RecipeArtifactRegistry::default());
    install_two_box_recipe_with_states(
        &mut world,
        "schematic_only_wall",
        "wall_assembly",
        vec![RefinementState::Schematic],
    );

    let ids_before = collect_element_ids(&mut world);
    let err = handle_instantiate_recipe(
        &mut world,
        InstantiateRecipeRequest {
            family_id: "schematic_only_wall".into(),
            target_class: "wall_assembly".into(),
            parameters: serde_json::json!({}),
            placement: None,
            target_state: Some("Constructible".into()),
        },
    )
    .expect_err("unsupported target state must fail before authoring");
    assert!(
        err.contains("supports only refinement state"),
        "error should identify target-state mismatch; got {err}"
    );

    let ids_after = collect_element_ids(&mut world);
    assert_eq!(
        ids_after, ids_before,
        "unsupported target-state preflight must not create a lingering root anchor"
    );
}

#[cfg(feature = "model-api")]
#[test]
fn instantiate_recipe_omitted_target_state_uses_recipe_supported_state() {
    use crate::capability_registry::{ElementClassDescriptor, ElementClassId};
    use crate::plugins::refinement::{RefinementState, SemanticRole};

    let mut world = init_model_api_test_world();

    world
        .resource_mut::<CapabilityRegistry>()
        .register_element_class(ElementClassDescriptor {
            id: ElementClassId("wall_assembly".into()),
            label: "Wall Assembly".into(),
            description: "Test element class for omitted target-state recipe instantiation.".into(),
            semantic_roles: vec![SemanticRole("primary_structure".into())],
            class_min_obligations: std::collections::HashMap::new(),
            class_min_promotion_critical_paths: std::collections::HashMap::new(),
            parameter_schema: serde_json::json!({}),
        });

    world.insert_resource(crate::curation::RecipeArtifactRegistry::default());
    install_two_box_recipe_with_states(
        &mut world,
        "schematic_only_wall",
        "wall_assembly",
        vec![RefinementState::Schematic],
    );

    let result = handle_instantiate_recipe(
        &mut world,
        InstantiateRecipeRequest {
            family_id: "schematic_only_wall".into(),
            target_class: "wall_assembly".into(),
            parameters: serde_json::json!({}),
            placement: None,
            target_state: None,
        },
    )
    .expect("omitted target_state must use the recipe's declared supported state");

    assert_eq!(result.state, "Schematic");
    assert_eq!(result.steps_run_count, 2);
    assert_eq!(result.created_element_ids.len(), 2);
    assert!(
        result.promotion_blocked.is_none(),
        "choosing the supported default state must not produce a promotion block"
    );
}

/// World with "wall_assembly" registered carrying the given Constructible
/// obligations (which nothing in the two-box recipe satisfies, so the
/// promotion gate blocks) and the executable two-box recipe installed as
/// family "two_box_wall".
#[cfg(feature = "model-api")]
fn gated_two_box_world(obligation_ids: &[&str]) -> World {
    use crate::capability_registry::{ElementClassDescriptor, ElementClassId, ObligationTemplate};
    use crate::plugins::refinement::{ObligationId, RefinementState, SemanticRole};

    let mut world = init_model_api_test_world();

    let mut class_min_obligations = std::collections::HashMap::new();
    class_min_obligations.insert(
        RefinementState::Constructible,
        obligation_ids
            .iter()
            .map(|id| ObligationTemplate {
                id: ObligationId((*id).into()),
                role: SemanticRole("primary_structure".into()),
                required_by_state: RefinementState::Constructible,
            })
            .collect(),
    );
    world
        .resource_mut::<CapabilityRegistry>()
        .register_element_class(ElementClassDescriptor {
            id: ElementClassId("wall_assembly".into()),
            label: "Wall Assembly".into(),
            description: "Test element class with unsatisfiable promotion obligations.".into(),
            semantic_roles: vec![SemanticRole("primary_structure".into())],
            class_min_obligations,
            class_min_promotion_critical_paths: std::collections::HashMap::new(),
            parameter_schema: serde_json::json!({}),
        });

    world.insert_resource(crate::curation::RecipeArtifactRegistry::default());
    install_two_box_recipe(&mut world, "two_box_wall", "wall_assembly");
    world
}

/// When the recipe script executes but the post-execution promotion gate then
/// blocks on unsatisfied obligations, `instantiate_recipe` must report partial
/// success — the created geometry persists, so the agent must be told exactly
/// what exists and what blocks the refinement claim. A bare error here reads
/// as "nothing happened" and a blind retry duplicates geometry (live MCP trace
/// defect, 2026-06-11: door_unit → Constructible).
#[cfg(feature = "model-api")]
#[test]
fn instantiate_recipe_gated_promotion_reports_partial_state_not_bare_error() {
    use crate::plugins::refinement::ObligationSet;

    let mut world = gated_two_box_world(&["structure", "thermal_layer"]);

    let result = handle_instantiate_recipe(
        &mut world,
        InstantiateRecipeRequest {
            family_id: "two_box_wall".into(),
            target_class: "wall_assembly".into(),
            parameters: serde_json::json!({}),
            placement: None,
            target_state: Some("Constructible".into()),
        },
    )
    .expect("a gate-blocked instantiation must be partial success, not a bare error");

    // The script's geometry was created and is attributed in the response.
    assert_eq!(
        result.created_element_ids.len(),
        2,
        "both script-created boxes must be reported; got {:?}",
        result.created_element_ids
    );
    assert_eq!(result.steps_run_count, 2);

    // The refinement claim did NOT advance past the Conceptual creation state.
    assert_eq!(
        result.state, "Conceptual",
        "a blocked promotion must not advance the refinement state"
    );

    // The block is structured: it names the blocking obligations so the agent
    // can resolve_obligation + re-promote instead of retrying the instantiate.
    let blocked = result
        .promotion_blocked
        .expect("promotion_blocked must be set when the gate fired");
    assert_eq!(
        blocked.unsatisfied_obligations,
        vec!["structure".to_string(), "thermal_layer".to_string()],
        "the blocked info must list the unsatisfied obligation ids"
    );
    assert!(
        blocked.message.contains("resolve_obligation"),
        "the message must point at the recovery path: {}",
        blocked.message
    );

    // The block names the element that carries the obligations, and that
    // element really carries them — otherwise `resolve_obligation` has nothing
    // to act on and the advertised recovery path is a dead end. It is the group,
    // not the root anchor: instantiate_recipe moves the recipe's semantics onto
    // the group it creates.
    let obligation_element_id = blocked
        .obligation_element_id
        .expect("a block must say which element to resolve obligations on");
    assert_eq!(
        Some(obligation_element_id),
        result.group_element_id,
        "the semantics moved to the group, so the block must point at the group"
    );
    let obligation_entity = find_entity_by_element_id_readonly(
        &world,
        crate::plugins::identity::ElementId(obligation_element_id),
    )
    .expect("the named obligation element must exist");
    assert!(
        world.get::<ObligationSet>(obligation_entity).is_some(),
        "the named element must carry the ObligationSet so resolve_obligation can run"
    );
    let obligations = world
        .get::<ObligationSet>(obligation_entity)
        .unwrap()
        .clone();
    assert_eq!(world.resource::<History>().undo_stack_len(), 1);
    world.resource_mut::<PendingCommandQueue>().queue_undo();
    flush_model_api_write_pipeline(&mut world);
    assert!(list_entities(&world).is_empty());
    world.resource_mut::<PendingCommandQueue>().queue_redo();
    flush_model_api_write_pipeline(&mut world);
    let group =
        find_entity_by_element_id_readonly(&world, ElementId(obligation_element_id)).unwrap();
    assert_eq!(world.get::<ObligationSet>(group), Some(&obligations));
}

/// The same defect through the bare `promote_refinement{recipe_id}` path: the
/// AuthoringScript executed (geometry persists) and the gate then blocked —
/// the handler must return partial success carrying the created element ids
/// and the structured block, with the state unchanged.
#[cfg(feature = "model-api")]
#[test]
fn promote_refinement_gate_block_after_script_reports_partial_state() {
    let mut world = gated_two_box_world(&["structure"]);

    let root = handle_create_entity(
        &mut world,
        serde_json::json!({
            "type": "box",
            "centre": [0.0, 0.0, 0.0],
            "half_extents": [0.5, 0.5, 0.5],
            "semantic": {
                "element_class": "wall_assembly",
                "refinement_state": "Schematic",
                "parameters": {},
            }
        }),
    )
    .expect("root creation must succeed");

    let result = handle_promote_refinement(
        &mut world,
        root,
        "Constructible".into(),
        Some("two_box_wall".into()),
        serde_json::json!({}),
    )
    .expect("a gate block after script execution must be partial success");

    assert_eq!(result.script_steps_run, 2);
    assert_eq!(
        result.created_element_ids.len(),
        2,
        "script-created elements must be attributed; got {:?}",
        result.created_element_ids
    );
    assert_eq!(
        result.new_state, result.previous_state,
        "a blocked promotion must not advance the refinement state"
    );
    let blocked = result
        .promotion_blocked
        .expect("promotion_blocked must be set when the gate fired");
    assert_eq!(
        blocked.unsatisfied_obligations,
        vec!["structure".to_string()]
    );
}

/// A governed recipe resolves obligations the same way a compiled one does:
/// each `obligation_satisfied` postcondition links the obligation to the
/// element its step created, so the gate passes without manual resolution.
#[cfg(feature = "model-api")]
fn gated_two_box_world_declaring(satisfied: &[(&str, &str)]) -> World {
    use crate::curation::authoring_script::{ArgExpr, Postcondition, StepId};

    let mut world = gated_two_box_world(&["structure", "thermal_layer"]);
    let family = crate::capability_registry::RecipeFamilyId("two_box_wall".into());
    let mut artifact = world
        .resource::<crate::curation::RecipeArtifactRegistry>()
        .get_by_family(&family)
        .unwrap()
        .clone();
    let crate::curation::RecipeBody::AuthoringScript { script } = &mut artifact.body else {
        unreachable!("two-box recipe is a script");
    };
    // The satisfier is the step's primary output: its `element_id` binding.
    for instruction in &mut script.steps {
        if let crate::curation::authoring_script::ScriptInstruction::Call(step) = instruction {
            step.bindings = [(
                "element_id".into(),
                crate::curation::authoring_script::OutputPath::new("element_id"),
            )]
            .into_iter()
            .collect();
        }
    }
    script.postconditions = satisfied
        .iter()
        .map(|(obligation, step)| Postcondition::ObligationSatisfied {
            obligation_id_expr: ArgExpr::Literal {
                value: serde_json::json!(obligation),
            },
            by_step: StepId::new(*step),
        })
        .collect();
    world
        .resource_mut::<crate::curation::RecipeArtifactRegistry>()
        .insert(artifact);
    world
}

#[cfg(feature = "model-api")]
#[test]
fn recipes_refuse_a_target_class_they_do_not_author_before_creating_anything() {
    let mut world = gated_two_box_world(&[]);
    let before = list_entities(&world).len();
    let refused = handle_instantiate_recipe(
        &mut world,
        InstantiateRecipeRequest {
            family_id: "two_box_wall".into(),
            target_class: "roof_system".into(),
            parameters: json!({}),
            placement: None,
            target_state: Some("Constructible".into()),
        },
    )
    .expect_err("a wall recipe cannot author a roof");
    assert!(refused.contains("wall_assembly"), "{refused}");
    assert_eq!(list_entities(&world).len(), before);
}

#[cfg(feature = "model-api")]
#[test]
fn instantiated_recipe_setting_out_resolves_through_its_owner_group() {
    let mut world = gated_two_box_world(&["coarse_envelope", "setting_out_reservation"]);
    let family = crate::capability_registry::RecipeFamilyId("two_box_wall".into());
    let mut artifact = world
        .resource::<crate::curation::RecipeArtifactRegistry>()
        .get_by_family(&family)
        .unwrap()
        .clone();
    let crate::curation::RecipeBody::AuthoringScript { script } = &mut artifact.body else {
        unreachable!("two-box recipe is a script");
    };
    for instruction in &mut script.steps {
        if let crate::curation::authoring_script::ScriptInstruction::Call(step) = instruction {
            step.bindings = [(
                "element_id".into(),
                crate::curation::authoring_script::OutputPath::new("element_id"),
            )]
            .into_iter()
            .collect();
        }
    }
    script.postconditions = ["coarse_envelope", "setting_out_reservation"]
        .into_iter()
        .map(
            |id| crate::curation::authoring_script::Postcondition::ObligationSatisfied {
                obligation_id_expr: crate::curation::authoring_script::ArgExpr::Literal {
                    value: json!(id),
                },
                by_step: crate::curation::authoring_script::StepId::new("box_a"),
            },
        )
        .collect();
    world
        .resource_mut::<crate::curation::RecipeArtifactRegistry>()
        .insert(artifact);
    let result = handle_instantiate_recipe(
        &mut world,
        InstantiateRecipeRequest {
            family_id: "two_box_wall".into(),
            target_class: "wall_assembly".into(),
            parameters: json!({}),
            placement: None,
            target_state: Some("Constructible".into()),
        },
    )
    .unwrap();
    assert_eq!(result.state, "Constructible");
    // The locator's relocated bindings name a member of its owner group.
    let thickness = governing_physical_thickness_mm(&world, ElementId(result.root_element_id))
        .expect("setting-out resolves through the owner group's members");
    assert!(thickness.is_some_and(|mm| mm > 0.0), "{thickness:?}");
    // The reservation is taken from what the recipe authored, not the locator.
    let findings = handle_run_validation_v2(&world, Some(result.root_element_id));
    assert!(
        !findings
            .iter()
            .any(|f| f.validator == "SettingOutContractDrift"
                || f.validator == "SettingOutPhysicalBinding"),
        "{findings:?}"
    );
}

#[cfg(feature = "model-api")]
#[test]
fn governed_recipes_assign_member_materials_without_textures() {
    use crate::plugins::materials::MaterialAssignment;
    let mut world = gated_two_box_world(&[]);
    world.init_resource::<crate::plugins::materials::MaterialRegistry>();
    let family = crate::capability_registry::RecipeFamilyId("two_box_wall".into());
    let mut artifact = world
        .resource::<crate::curation::RecipeArtifactRegistry>()
        .get_by_family(&family)
        .unwrap()
        .clone();
    let crate::curation::RecipeBody::AuthoringScript { script } = &mut artifact.body else {
        unreachable!("two-box recipe is a script");
    };
    script
        .allowed_tools
        .insert(crate::curation::authoring_script::McpToolId::new(
            "assign_material",
        ));
    script.steps.push(
        serde_json::from_value(json!({"id":"board_material","tool":"assign_material","args":{
            "element_ids":{"expr":"array","items":[{"expr":"step_output","step_id":"box_a","path":"id_a"}]},
            "name":{"expr":"literal","value":"Spruce cladding board"},
            "base_color":{"expr":"literal","value":[0.78,0.66,0.48,1.0]}}}))
        .unwrap(),
    );
    world
        .resource_mut::<crate::curation::RecipeArtifactRegistry>()
        .insert(artifact);
    let result = handle_instantiate_recipe(
        &mut world,
        InstantiateRecipeRequest {
            family_id: "two_box_wall".into(),
            target_class: "wall_assembly".into(),
            parameters: json!({}),
            placement: None,
            target_state: Some("Constructible".into()),
        },
    )
    .expect("a recipe can give its members a material identity");
    let assigned = result
        .created_element_ids
        .iter()
        .filter(|id| {
            find_entity_by_element_id_readonly(&world, ElementId(**id))
                .is_some_and(|entity| world.get::<MaterialAssignment>(entity).is_some())
        })
        .count();
    assert_eq!(assigned, 1);
    // Repeating the same specification reuses one material identity.
    let count = world
        .resource::<crate::plugins::materials::MaterialRegistry>()
        .count();
    for _ in 0..2 {
        handle_assign_material(
            &mut world,
            AssignMaterialRequest {
                element_ids: result.created_element_ids.clone(),
                material_id: None,
                name: Some("Spruce cladding board".into()),
                base_color: Some([0.78, 0.66, 0.48, 1.0]),
                perceptual_roughness: None,
                metallic: None,
                base_color_texture: None,
                normal_map_texture: None,
                metallic_roughness_texture: None,
                emissive_texture: None,
                occlusion_texture: None,
            },
        )
        .unwrap();
    }
    assert_eq!(
        world
            .resource::<crate::plugins::materials::MaterialRegistry>()
            .count(),
        count
    );
}

#[cfg(feature = "model-api")]
#[test]
fn recipe_loops_give_every_repeated_member_an_assembly_role() {
    use crate::plugins::modeling::assembly::SemanticAssembly;
    let mut world = gated_two_box_world(&[]);
    {
        let mut registry = world.resource_mut::<CapabilityRegistry>();
        registry.register_factory(crate::plugins::modeling::group::GroupFactory);
        registry.register_factory(crate::plugins::modeling::assembly::AssemblyFactory);
    }
    registry_assembly_type(&mut world, "cladding_layer");
    let family = crate::capability_registry::RecipeFamilyId("two_box_wall".into());
    let mut artifact = world
        .resource::<crate::curation::RecipeArtifactRegistry>()
        .get_by_family(&family)
        .unwrap()
        .clone();
    let crate::curation::RecipeBody::AuthoringScript { script } = &mut artifact.body else {
        unreachable!("two-box recipe is a script");
    };
    for tool in ["create_assembly", "add_assembly_members"] {
        script
            .allowed_tools
            .insert(crate::curation::authoring_script::McpToolId::new(tool));
    }
    script.steps.push(
        serde_json::from_value(json!({"id":"layer","tool":"create_assembly",
            "bindings":{"assembly_id":"assembly_id"},"args":{
            "assembly_type":{"expr":"literal","value":"cladding_layer"},
            "label":{"expr":"literal","value":"Cladding"},
            "members":{"expr":"array","items":[{"expr":"object","entries":{
                "target":{"expr":"step_output","step_id":"box_a","path":"id_a"},
                "role":{"expr":"literal","value":"starter"}}}]}}}))
        .unwrap(),
    );
    script.steps.push(
        serde_json::from_value(json!({"id":"boards","kind":"repeat","var":"i",
            "count":{"expr":"literal","value":3},"body":[
            {"id":"board","tool":"create_box","bindings":{"element_id":"element_id"},"args":{
                "center":{"expr":"array","items":[{"expr":"expr","formula":"i * 0.2"},
                    {"expr":"literal","value":1.0},{"expr":"literal","value":0.3}]},
                "half_extents":{"expr":"literal","value":[0.05,1.0,0.01]}}},
            {"id":"board_role","tool":"add_assembly_members","args":{
                "assembly_id":{"expr":"step_output","step_id":"layer","path":"assembly_id"},
                "members":{"expr":"array","items":[{"expr":"object","entries":{
                    "target":{"expr":"step_output","step_id":"board","path":"element_id"},
                    "role":{"expr":"literal","value":"board"}}}]}}}]}))
        .unwrap(),
    );
    world
        .resource_mut::<crate::curation::RecipeArtifactRegistry>()
        .insert(artifact);
    handle_instantiate_recipe(
        &mut world,
        InstantiateRecipeRequest {
            family_id: "two_box_wall".into(),
            target_class: "wall_assembly".into(),
            parameters: json!({}),
            placement: None,
            target_state: Some("Constructible".into()),
        },
    )
    .expect("loop members can be given roles");
    let roles: Vec<String> = world
        .query::<&SemanticAssembly>()
        .iter(&world)
        .filter(|assembly| assembly.assembly_type == "cladding_layer")
        .flat_map(|assembly| assembly.members.iter().map(|m| m.role.clone()))
        .collect();
    assert_eq!(roles, ["starter", "board", "board", "board"]);
}

#[cfg(feature = "model-api")]
fn registry_assembly_type(world: &mut World, assembly_type: &str) {
    world
        .resource_mut::<CapabilityRegistry>()
        .register_assembly_type(crate::capability_registry::AssemblyTypeDescriptor {
            assembly_type: assembly_type.into(),
            label: assembly_type.into(),
            description: "Test aggregate".into(),
            expected_member_types: Vec::new(),
            expected_member_roles: vec!["member".into()],
            member_role_descriptors: Vec::new(),
            expected_relation_types: vec!["bears_on".into()],
            parameter_schema: json!({}),
            member_obligations: Vec::new(),
        });
}

#[cfg(feature = "model-api")]
#[test]
fn recipe_relations_from_the_refinement_root_follow_it_onto_the_group() {
    use crate::plugins::modeling::assembly::SemanticRelation;

    let mut world = gated_two_box_world(&[]);
    {
        let mut registry = world.resource_mut::<CapabilityRegistry>();
        registry.register_factory(crate::plugins::modeling::group::GroupFactory);
        registry.register_factory(crate::plugins::modeling::assembly::AssemblyFactory);
        registry.register_factory(crate::plugins::modeling::assembly::RelationFactory);
        registry.register_assembly_type(crate::capability_registry::AssemblyTypeDescriptor {
            assembly_type: "load_path".into(),
            label: "Load path".into(),
            description: "Test aggregate".into(),
            expected_member_types: Vec::new(),
            expected_member_roles: vec!["member".into()],
            member_role_descriptors: Vec::new(),
            expected_relation_types: vec!["bears_on".into()],
            parameter_schema: json!({}),
            member_obligations: Vec::new(),
        });
        registry.register_relation_type(crate::capability_registry::RelationTypeDescriptor {
            relation_type: "bears_on".into(),
            label: "Bears On".into(),
            description: "Load path".into(),
            valid_source_types: vec!["wall_assembly".into()],
            valid_target_types: vec!["foundation_system".into()],
            parameter_schema: json!({}),
            participates_in_dependency_graph: true,
            external_classification: None,
            host_contract_kind: None,
        });
    }
    registry_assembly_type(&mut world, "foundation_system");
    let slab = handle_create_entity(
        &mut world,
        json!({"type":"box","centre":[0.0,-0.25,0.0],"half_extents":[4.0,0.25,1.0]}),
    )
    .unwrap();
    // A foundation aggregate is a foundation_system endpoint by its assembly type.
    let foundation = handle_create_assembly(
        &mut world,
        CreateAssemblyRequest {
            assembly_type: "foundation_system".into(),
            label: "Foundation".into(),
            members: vec![AssemblyMemberRefRequest {
                target: slab,
                role: "member".into(),
            }],
            parameters: Value::Null,
            metadata: Value::Null,
            relations: Vec::new(),
        },
    )
    .unwrap()
    .assembly_id;
    let family = crate::capability_registry::RecipeFamilyId("two_box_wall".into());
    let mut artifact = world
        .resource::<crate::curation::RecipeArtifactRegistry>()
        .get_by_family(&family)
        .unwrap()
        .clone();
    let crate::curation::RecipeBody::AuthoringScript { script } = &mut artifact.body else {
        unreachable!("two-box recipe is a script");
    };
    script
        .allowed_tools
        .insert(crate::curation::authoring_script::McpToolId::new(
            "create_assembly",
        ));
    script.steps.push(
        serde_json::from_value(json!({"id":"load_path","tool":"create_assembly","args":{
            "assembly_type":{"expr":"literal","value":"load_path"},
            "label":{"expr":"literal","value":"Load path"},
            "members":{"expr":"array","items":[{"expr":"object","entries":{
                "target":{"expr":"step_output","step_id":"box_a","path":"id_a"},
                "role":{"expr":"literal","value":"member"}}}]},
            "relations":{"expr":"array","items":[{"expr":"object","entries":{
                "source":{"expr":"param","name":"target_element_id"},
                "target":{"expr":"param","name":"foundation_id"},
                "type":{"expr":"literal","value":"bears_on"}}}]}}}))
        .unwrap(),
    );
    world
        .resource_mut::<crate::curation::RecipeArtifactRegistry>()
        .insert(artifact);

    let result = handle_instantiate_recipe(
        &mut world,
        InstantiateRecipeRequest {
            family_id: "two_box_wall".into(),
            target_class: "wall_assembly".into(),
            parameters: json!({"foundation_id": foundation}),
            placement: None,
            target_state: Some("Constructible".into()),
        },
    )
    .expect("a recipe can relate its refinement root to an existing element");
    let group = result
        .group_element_id
        .expect("instantiate creates a group");
    let bearings: Vec<(u64, u64)> = world
        .query::<&SemanticRelation>()
        .iter(&world)
        .filter(|relation| relation.relation_type == "bears_on")
        .map(|relation| (relation.source.0, relation.target.0))
        .collect();
    assert_eq!(bearings, vec![(group, foundation)]);
}

#[cfg(feature = "model-api")]
#[test]
fn governed_recipe_postconditions_satisfy_obligations_on_instantiate_and_promote() {
    use crate::plugins::refinement::{ObligationSet, ObligationStatus};

    let declared = [("structure", "box_a"), ("thermal_layer", "box_b")];
    let mut world = gated_two_box_world_declaring(&declared);
    let result = handle_instantiate_recipe(
        &mut world,
        InstantiateRecipeRequest {
            family_id: "two_box_wall".into(),
            target_class: "wall_assembly".into(),
            parameters: serde_json::json!({}),
            placement: None,
            target_state: Some("Constructible".into()),
        },
    )
    .expect("declared satisfaction must let the instantiation reach its target");
    assert!(
        result.promotion_blocked.is_none(),
        "{:?}",
        result.promotion_blocked
    );
    assert_eq!(result.state, "Constructible");
    let carrier = find_entity_by_element_id_readonly(
        &world,
        ElementId(
            result
                .group_element_id
                .expect("instantiate creates a group"),
        ),
    )
    .unwrap();
    let satisfiers: Vec<u64> = world
        .get::<ObligationSet>(carrier)
        .unwrap()
        .entries
        .iter()
        .map(|entry| match entry.status {
            ObligationStatus::SatisfiedBy(id) => id,
            ref other => panic!("{} left {other:?}", entry.id.0),
        })
        .collect();
    assert_eq!(satisfiers.len(), 2);
    assert!(satisfiers
        .iter()
        .all(|id| result.created_element_ids.contains(id)));
    assert_ne!(
        satisfiers[0], satisfiers[1],
        "each obligation names its own step"
    );

    // The bare promote path applies the same declarations, and a recipe that
    // declares only part of the ladder still reports the remainder.
    let mut world = gated_two_box_world_declaring(&declared[..1]);
    let root = handle_create_entity(
        &mut world,
        serde_json::json!({
            "type": "box",
            "centre": [0.0, 0.0, 0.0],
            "half_extents": [0.5, 0.5, 0.5],
            "semantic": {"element_class": "wall_assembly", "refinement_state": "Schematic", "parameters": {}}
        }),
    )
    .unwrap();
    let result = handle_promote_refinement(
        &mut world,
        root,
        "Constructible".into(),
        Some("two_box_wall".into()),
        serde_json::json!({}),
    )
    .unwrap();
    assert_eq!(
        result
            .promotion_blocked
            .expect("thermal_layer is undeclared")
            .unsatisfied_obligations,
        vec!["thermal_layer".to_string()]
    );
}

/// A gate block with NO recipe side effects (no script ran, nothing created)
/// keeps the plain-error semantics of promote_refinement: there is no partial
/// state to report, and the error message already names the recovery path.
#[cfg(feature = "model-api")]
#[test]
fn promote_refinement_gate_block_without_side_effects_stays_error() {
    let mut world = gated_two_box_world(&["structure"]);

    let root = handle_create_entity(
        &mut world,
        serde_json::json!({
            "type": "box",
            "centre": [0.0, 0.0, 0.0],
            "half_extents": [0.5, 0.5, 0.5],
            "semantic": {
                "element_class": "wall_assembly",
                "refinement_state": "Schematic",
                "parameters": {},
            }
        }),
    )
    .expect("root creation must succeed");

    let err = handle_promote_refinement(
        &mut world,
        root,
        "Constructible".into(),
        None,
        serde_json::json!({}),
    )
    .expect_err("a blocked promote with no recipe side effects must remain an error");
    assert!(
        err.contains("unsatisfied obligation"),
        "the error must explain the gate: {err}"
    );
}

/// When a recipe is requested by id but the artifact has a `NativeFnRef` body
/// and the native function is NOT registered in CapabilityRegistry, the handler
/// must return a structured error mentioning `request_corpus_expansion` — not
/// silently succeed with zero elements.
#[cfg(feature = "model-api")]
#[test]
fn instantiate_recipe_with_unresolvable_native_fn_returns_structured_error() {
    use crate::capability_registry::RecipeFamilyId;
    use crate::curation::{
        provenance::{Confidence, Lineage, Provenance},
        scope_trust::{Scope, Trust},
        AssetId, AssetKindId, CurationMeta, RecipeArtifact, RecipeArtifactRegistry, RecipeBody,
        RECIPE_ARTIFACT_KIND,
    };
    use crate::plugins::refinement::{AgentId, RefinementState};

    let mut world = init_model_api_test_world();

    // Install a NativeFnRef artifact whose fn_id does NOT appear in
    // CapabilityRegistry (no architecture plugin is loaded in the test world).
    let family_id = "unregistered_native_roof";
    let asset_id = AssetId(format!("recipe.v1/{family_id}"));
    let artifact = RecipeArtifact {
        meta: CurationMeta::new(
            asset_id,
            AssetKindId(RECIPE_ARTIFACT_KIND.into()),
            Provenance {
                author: AgentId("test_agent".into()),
                confidence: Confidence::High,
                lineage: Lineage::Freeform,
                rationale: Some("test unregistered native".into()),
                jurisdiction: None,
                catalog_dependencies: Vec::new(),
                evidence: Vec::new(),
            },
        )
        .with_scope(Scope::Shipped)
        .with_trust(Trust::Published),
        body: RecipeBody::native(RecipeFamilyId(family_id.into())),
        parameter_schema: serde_json::json!({"type": "object"}),
        target_class: "roof_system".into(),
        supported_refinement_states: vec![RefinementState::Constructible],
        tests: Vec::new(),
    };
    let mut registry = RecipeArtifactRegistry::default();
    registry.insert(artifact);
    world.insert_resource(registry);

    // Spawn an entity to promote.
    let element_id = world
        .resource_mut::<crate::plugins::identity::ElementIdAllocator>()
        .next_id();
    world.spawn((element_id,));

    let error = handle_promote_refinement(
        &mut world,
        element_id.0,
        "Constructible".into(),
        Some(family_id.into()),
        serde_json::json!({}),
    )
    .expect_err("NativeFnRef with unregistered fn must return an error, not silently no-op");

    assert!(
        error.contains("NativeFnRef") || error.contains("native"),
        "error must describe the NativeFnRef body, got: {error}"
    );
    assert!(
        error.contains("request_corpus_expansion"),
        "error must point to request_corpus_expansion, got: {error}"
    );
}

/// `list_recipe_families` must return `executable: true` and
/// `execution_path: "instantiate_recipe"` for every shipped native descriptor.
#[cfg(feature = "model-api")]
#[test]
fn list_recipe_families_carries_accurate_executable_field() {
    use crate::capability_registry::{
        ElementClassId, GenerateInput, GenerateOutput, ObligationTemplate, RecipeFamilyDescriptor,
        RecipeParameter,
    };
    use crate::plugins::refinement::RefinementState;
    use std::collections::HashMap;
    use std::sync::Arc;

    let mut world = init_model_api_test_world();

    // Register a shipped native recipe family.
    world
        .resource_mut::<CapabilityRegistry>()
        .register_recipe_family(RecipeFamilyDescriptor {
            id: crate::capability_registry::RecipeFamilyId("test_native_wall".into()),
            target_class: ElementClassId("wall_assembly".into()),
            label: "Test Native Wall".into(),
            description: "test".into(),
            parameters: vec![RecipeParameter {
                name: "length_mm".into(),
                value_schema: serde_json::json!({"type": "number"}),
                default: Some(serde_json::json!(3000)),
            }],
            supported_refinement_levels: vec![RefinementState::Constructible],
            obligation_specializations: HashMap::<RefinementState, Vec<ObligationTemplate>>::new(),
            promotion_critical_path_specializations: HashMap::new(),
            generate: Arc::new(
                |_: GenerateInput, _: &mut World| -> Result<GenerateOutput, String> {
                    Ok(GenerateOutput::default())
                },
            ),
        });

    let families = handle_list_recipe_families(&world, Some("wall_assembly".into()));
    assert_eq!(families.len(), 1, "one registered family");
    let family = &families[0];
    assert!(
        family.executable,
        "shipped native descriptor must report executable=true"
    );
    assert_eq!(
        family.execution_path.as_deref(),
        Some("instantiate_recipe"),
        "shipped native descriptor must name instantiate_recipe as execution_path"
    );
}

/// `select_recipe` must carry `executable: true` for installed AuthoringScript
/// artifacts, reflecting that `instantiate_recipe` can materialise them.
#[cfg(feature = "model-api")]
#[test]
fn select_recipe_reports_authoring_script_artifacts_as_executable() {
    let mut world = init_model_api_test_world();

    world.insert_resource(crate::curation::RecipeArtifactRegistry::default());
    install_two_box_recipe(&mut world, "two_box_query_wall", "wall_assembly");

    let rankings = handle_select_recipe(&world, "wall_assembly".into(), serde_json::json!({}))
        .expect("select_recipe must succeed");

    let ranking = rankings
        .iter()
        .find(|r| r.id == "two_box_query_wall")
        .expect("installed recipe must appear in select_recipe results");

    assert!(
        ranking.executable,
        "installed AuthoringScript artifact must report executable=true in select_recipe"
    );
    assert_eq!(
        ranking.execution_path.as_deref(),
        Some("instantiate_recipe"),
        "installed AuthoringScript artifact must name instantiate_recipe as execution_path"
    );
}

// ---------------------------------------------------------------------------
// Item C: Geometric validator tests
// ---------------------------------------------------------------------------

/// Build a minimal world with a CapabilityRegistry and two box primitives
/// at known positions.
#[cfg(feature = "model-api")]
fn make_two_box_world() -> World {
    let mut world = World::new();
    let mut registry = CapabilityRegistry::default();
    registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
    world.insert_resource(registry);
    // Box A: centre (0,1,0), half-extents (1,1,1) → min (-1,0,-1), max (1,2,1)
    world.spawn((
        ElementId(10),
        BoxPrimitive {
            centre: Vec3::new(0.0, 1.0, 0.0),
            half_extents: Vec3::new(1.0, 1.0, 1.0),
        },
        ShapeRotation::default(),
    ));
    // Box B: centre (3,1,0), half-extents (1,1,1) → min (2,0,-1), max (4,2,1)
    world.spawn((
        ElementId(20),
        BoxPrimitive {
            centre: Vec3::new(3.0, 1.0, 0.0),
            half_extents: Vec3::new(1.0, 1.0, 1.0),
        },
        ShapeRotation::default(),
    ));
    world
}

#[test]
#[cfg(feature = "model-api")]
fn get_world_aabb_returns_correct_bounds() {
    let world = make_two_box_world();
    let result = handle_get_world_aabb(
        &world,
        GetWorldAabbRequest {
            element_ids: vec![10, 20],
        },
    )
    .expect("get_world_aabb must succeed for known elements");

    assert_eq!(result.elements.len(), 2);
    assert!(result.errors.is_empty());

    let a = result.elements.iter().find(|e| e.element_id == 10).unwrap();
    assert!((a.min[1] - 0.0).abs() < 0.01, "Box A min y should be ~0");
    assert!((a.max[1] - 2.0).abs() < 0.01, "Box A max y should be ~2");

    let b = result.elements.iter().find(|e| e.element_id == 20).unwrap();
    assert!((b.min[0] - 2.0).abs() < 0.01, "Box B min x should be ~2");

    let combined = result.combined.expect("combined must be present");
    assert!(combined.min[0] <= -0.9, "combined min x covers Box A");
    assert!(combined.max[0] >= 3.9, "combined max x covers Box B");
}

#[test]
#[cfg(feature = "model-api")]
fn get_world_aabb_falls_back_to_rendered_mesh_bounds() {
    let mut world = World::new();
    world.insert_resource(CapabilityRegistry::default());
    world.spawn((
        ElementId(30),
        bevy::camera::primitives::Aabb::from_min_max(
            Vec3::new(-1.0, -2.0, -3.0),
            Vec3::new(1.0, 2.0, 3.0),
        ),
        GlobalTransform::from(Transform::from_xyz(10.0, 20.0, 30.0)),
    ));

    let result = handle_get_world_aabb(
        &world,
        GetWorldAabbRequest {
            element_ids: vec![30],
        },
    )
    .expect("rendered AABB fallback must succeed");

    assert!(result.errors.is_empty());
    let bounds = &result.elements[0];
    assert_eq!(bounds.min, [9.0, 18.0, 27.0]);
    assert_eq!(bounds.max, [11.0, 22.0, 33.0]);
}

#[test]
#[cfg(feature = "model-api")]
fn get_world_aabb_error_entry_for_missing_element() {
    let world = make_two_box_world();
    let result = handle_get_world_aabb(
        &world,
        GetWorldAabbRequest {
            element_ids: vec![10, 9999],
        },
    )
    .expect("get_world_aabb must succeed even with unknown ids");

    assert_eq!(result.elements.len(), 1);
    assert_eq!(result.errors.len(), 1);
    assert_eq!(result.errors[0].element_id, 9999);
}

#[test]
#[cfg(feature = "model-api")]
fn check_overlaps_non_overlapping_boxes_returns_empty() {
    let world = make_two_box_world();
    // Boxes A and B don't overlap (gap of 1 unit between them).
    let result = handle_check_overlaps(
        &world,
        CheckOverlapsRequest {
            element_ids: vec![10, 20],
        },
    )
    .expect("check_overlaps must succeed");

    assert!(
        result.overlaps.is_empty(),
        "non-overlapping boxes must not report overlap"
    );
    assert_eq!(result.pairs_checked, 1);
    assert!(!result.truncated);
}

#[test]
#[cfg(feature = "model-api")]
fn check_overlaps_decides_every_pair_of_a_large_member_set() {
    let mut world = World::new();
    let mut registry = CapabilityRegistry::default();
    registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
    world.insert_resource(registry);
    // 120 separated boards and one overlap at the far end of the set, beyond
    // what a 500-pair budget over all pairs would ever reach.
    for i in 0..120u64 {
        world.spawn((
            ElementId(i + 1),
            BoxPrimitive {
                centre: Vec3::new(i as f32 * 0.2, 1.0, 0.0),
                half_extents: Vec3::new(0.05, 1.0, 0.01),
            },
            ShapeRotation::default(),
        ));
    }
    world.spawn((
        ElementId(1000),
        BoxPrimitive {
            centre: Vec3::new(119.0 * 0.2 + 0.03, 1.0, 0.0),
            half_extents: Vec3::new(0.05, 1.0, 0.01),
        },
        ShapeRotation::default(),
    ));
    // A board in face contact (2 µm float overlap) is contact, not overlap.
    world.spawn((
        ElementId(2000),
        BoxPrimitive {
            centre: Vec3::new(0.0, 1.0, 0.019998),
            half_extents: Vec3::new(0.05, 1.0, 0.01),
        },
        ShapeRotation::default(),
    ));
    let result = handle_check_overlaps(
        &world,
        CheckOverlapsRequest {
            element_ids: Vec::new(),
        },
    )
    .expect("check_overlaps must succeed");
    assert!(!result.truncated);
    assert_eq!(result.pairs_checked, 122 * 121 / 2);
    assert_eq!(
        result
            .overlaps
            .iter()
            .map(|o| (o.a, o.b))
            .collect::<Vec<_>>(),
        vec![(120, 1000)]
    );
}

#[test]
#[cfg(feature = "model-api")]
fn check_overlaps_touching_boxes_reports_overlap() {
    let mut world = World::new();
    let mut registry = CapabilityRegistry::default();
    registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
    world.insert_resource(registry);
    // Box A: min (-1,0,-1) max (1,2,1)
    world.spawn((
        ElementId(1),
        BoxPrimitive {
            centre: Vec3::new(0.0, 1.0, 0.0),
            half_extents: Vec3::new(1.0, 1.0, 1.0),
        },
        ShapeRotation::default(),
    ));
    // Box B: min (0.5,0,-1) max (2.5,2,1) — overlaps A by 0.5 in X
    world.spawn((
        ElementId(2),
        BoxPrimitive {
            centre: Vec3::new(1.5, 1.0, 0.0),
            half_extents: Vec3::new(1.0, 1.0, 1.0),
        },
        ShapeRotation::default(),
    ));

    let result = handle_check_overlaps(
        &world,
        CheckOverlapsRequest {
            element_ids: vec![1, 2],
        },
    )
    .expect("check_overlaps must succeed");

    assert_eq!(
        result.overlaps.len(),
        1,
        "overlapping boxes must produce one entry"
    );
    let entry = &result.overlaps[0];
    assert!(
        (entry.overlap_extents[0] - 0.5).abs() < 0.02,
        "overlap dx ~ 0.5 m"
    );
    assert!(entry.overlap_volume > 0.0);
}

#[test]
#[cfg(feature = "model-api")]
fn check_floating_detects_floating_box() {
    let mut world = World::new();
    let mut registry = CapabilityRegistry::default();
    registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
    world.insert_resource(registry);
    // Ground box: min (-5,-0.1,-5) max (5,0.1,5) — rests on y=0
    world.spawn((
        ElementId(1),
        BoxPrimitive {
            centre: Vec3::new(0.0, 0.0, 0.0),
            half_extents: Vec3::new(5.0, 0.1, 5.0),
        },
        ShapeRotation::default(),
    ));
    // Floating box: min (-0.5, 2.0, -0.5) max (0.5, 3.0, 0.5) — 1.9 m gap above ground box top
    world.spawn((
        ElementId(2),
        BoxPrimitive {
            centre: Vec3::new(0.0, 2.5, 0.0),
            half_extents: Vec3::new(0.5, 0.5, 0.5),
        },
        ShapeRotation::default(),
    ));

    let result = handle_check_floating(
        &world,
        CheckFloatingRequest {
            element_ids: vec![1, 2],
            tolerance_m: Some(0.01),
        },
    )
    .expect("check_floating must succeed");

    // Element 2 is floating; element 1 sits on y=0 ground with a 0 gap.
    let floating_ids: Vec<u64> = result.floating.iter().map(|f| f.element_id).collect();
    assert!(
        floating_ids.contains(&2),
        "element 2 should be floating; floating_ids={floating_ids:?}"
    );
    let entry = result.floating.iter().find(|f| f.element_id == 2).unwrap();
    assert!(
        entry.gap_m > 1.8,
        "gap should be ~1.9 m above support top (got {})",
        entry.gap_m
    );
    assert_eq!(entry.nearest_support, Some(1));
}

#[test]
#[cfg(feature = "model-api")]
fn check_floating_grounded_element_not_reported() {
    let mut world = World::new();
    let mut registry = CapabilityRegistry::default();
    registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
    world.insert_resource(registry);
    // Box sitting exactly at y=0 ground.
    world.spawn((
        ElementId(1),
        BoxPrimitive {
            centre: Vec3::new(0.0, 0.5, 0.0),
            half_extents: Vec3::new(1.0, 0.5, 1.0),
        },
        ShapeRotation::default(),
    ));

    let result = handle_check_floating(
        &world,
        CheckFloatingRequest {
            element_ids: vec![1],
            tolerance_m: Some(0.01),
        },
    )
    .expect("check_floating must succeed");

    assert!(
        result.floating.is_empty(),
        "grounded element must not be reported as floating"
    );
}

#[test]
#[cfg(feature = "model-api")]
fn check_clearance_pass_and_fail() {
    let world = make_two_box_world();
    // Box A max_x=1, Box B min_x=2 → gap = 1.0 m

    let pass_result = handle_check_clearance(
        &world,
        CheckClearanceRequest {
            a: 10,
            b: 20,
            min_m: 0.5,
        },
    )
    .expect("check_clearance must succeed");
    assert!(pass_result.pass, "1.0 m gap should pass 0.5 m requirement");
    assert!((pass_result.actual_m - 1.0).abs() < 0.05);

    let fail_result = handle_check_clearance(
        &world,
        CheckClearanceRequest {
            a: 10,
            b: 20,
            min_m: 2.0,
        },
    )
    .expect("check_clearance must succeed");
    assert!(!fail_result.pass, "1.0 m gap should fail 2.0 m requirement");
}

#[test]
#[cfg(feature = "model-api")]
fn check_clearance_error_on_missing_element() {
    let world = make_two_box_world();
    let err = handle_check_clearance(
        &world,
        CheckClearanceRequest {
            a: 10,
            b: 9999,
            min_m: 1.0,
        },
    );
    assert!(err.is_err(), "missing element should return Err");
}

// ---------------------------------------------------------------------------
// Item B: Session-recovery persistence tests
// ---------------------------------------------------------------------------

/// Build a unique tempdir-based knowledge dir and return (dir_path, instance_id).
/// Uses the instance_id as the sole namespace so the env var is not needed.
/// Instead, we directly test the functions that take `instance_id` and rely on
/// `knowledge_dir()`.  We run these tests under a global mutex to avoid races
/// on the env var.
#[cfg(feature = "model-api")]
fn with_isolated_knowledge_dir<F: FnOnce(&str)>(f: F) {
    use std::sync::Mutex;
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("t3d_kp_{nanos}"));
    let instance = format!("inst_{nanos}");
    std::env::set_var("TALOS3D_KNOWLEDGE_DIR", &base);
    f(&instance);
    std::env::remove_var("TALOS3D_KNOWLEDGE_DIR");
}

#[test]
#[cfg(feature = "model-api")]
fn session_recipe_draft_write_through_and_reload() {
    use crate::plugins::knowledge_assets::{default_recipe_draft_meta, KnowledgeResidency};
    use crate::plugins::knowledge_persistence::{
        load_session_recipe_drafts, persist_session_recipe_draft,
    };
    use crate::plugins::recipe_drafts::{
        RecipeDraftArtifact, RecipeDraftRegistry, RecipeDraftStatus,
    };

    with_isolated_knowledge_dir(|instance| {
        let draft = RecipeDraftArtifact {
            id: "test-draft-1".to_string(),
            meta: default_recipe_draft_meta(),
            residency: KnowledgeResidency::SessionCache,
            label: "Test Draft".into(),
            description: "Write-through test".into(),
            target_class: "wall".into(),
            supported_refinement_levels: vec!["Schematic".into()],
            parameters: vec![],
            jurisdiction: None,
            gap_id: None,
            source_passage_refs: vec![],
            evidence_slots: vec![],
            runtime_claims: vec![],
            acquisition_context: serde_json::json!({}),
            draft_script: serde_json::json!({}),
            notes: vec![],
            status: RecipeDraftStatus::Drafted,
            created_at: 0,
            updated_at: 0,
        };

        persist_session_recipe_draft(instance, &draft);

        let mut fresh_registry = RecipeDraftRegistry::default();
        load_session_recipe_drafts(instance, &mut fresh_registry);

        let loaded = fresh_registry.get("test-draft-1");
        assert!(
            loaded.is_some(),
            "draft must be recoverable after persist + load"
        );
        assert_eq!(loaded.unwrap().label, "Test Draft");
    });
}

#[test]
#[cfg(feature = "model-api")]
fn session_corpus_gaps_write_through_and_reload() {
    use crate::plugins::corpus_gap::{CorpusGap, CorpusGapId, CorpusGapQueue};
    use crate::plugins::knowledge_persistence::{
        load_session_corpus_gaps, persist_session_corpus_gaps,
    };

    with_isolated_knowledge_dir(|instance| {
        let mut queue = CorpusGapQueue::default();
        let gap = CorpusGap {
            id: CorpusGapId(String::new()),
            element_class: Some("stair".into()),
            kind: None,
            jurisdiction: Some("SE".into()),
            missing_artifact_kind: "rule_pack".into(),
            context: serde_json::json!({}),
            reported_by: "agent".into(),
            reported_at: 1_700_000_000,
        };
        queue.push(gap);

        persist_session_corpus_gaps(instance, queue.list());

        let mut fresh_queue = CorpusGapQueue::default();
        load_session_corpus_gaps(instance, &mut fresh_queue);

        assert_eq!(
            fresh_queue.list().len(),
            1,
            "one gap must survive round-trip"
        );
        assert_eq!(
            fresh_queue.list()[0].element_class.as_deref(),
            Some("stair")
        );
        assert_eq!(fresh_queue.list()[0].reported_at, 1_700_000_000);
    });
}

#[test]
#[cfg(feature = "model-api")]
fn session_assembly_pattern_draft_write_through_and_reload() {
    use crate::plugins::assembly_pattern_drafts::{
        AssemblyPatternDraftArtifact, AssemblyPatternDraftRegistry, AssemblyPatternDraftStatus,
    };
    use crate::plugins::knowledge_assets::{
        default_assembly_pattern_draft_meta, KnowledgeResidency,
    };
    use crate::plugins::knowledge_persistence::{
        load_session_assembly_pattern_drafts, persist_session_assembly_pattern_draft,
    };

    with_isolated_knowledge_dir(|instance| {
        let draft = AssemblyPatternDraftArtifact {
            id: "ap-draft-1".to_string(),
            meta: default_assembly_pattern_draft_meta(),
            residency: KnowledgeResidency::SessionCache,
            label: "Wall Pattern".into(),
            description: "test".into(),
            target_types: vec!["wall_assembly".into()],
            axis: "exterior_to_interior".into(),
            layers: vec![],
            relation_rules: vec![],
            root_layer_ids: vec![],
            requires_support_path: false,
            tags: vec![],
            parameter_schema: serde_json::json!({}),
            jurisdiction: None,
            gap_id: None,
            source_passage_refs: vec![],
            evidence_slots: vec![],
            runtime_claims: vec![],
            acquisition_context: serde_json::json!({}),
            notes: vec![],
            status: AssemblyPatternDraftStatus::Drafted,
            created_at: 0,
            updated_at: 0,
        };

        persist_session_assembly_pattern_draft(instance, &draft);

        let mut fresh_registry = AssemblyPatternDraftRegistry::default();
        load_session_assembly_pattern_drafts(instance, &mut fresh_registry);

        let loaded = fresh_registry.get("ap-draft-1");
        assert!(
            loaded.is_some(),
            "assembly pattern draft must survive round-trip"
        );
        assert_eq!(loaded.unwrap().label, "Wall Pattern");
    });
}

#[test]
#[cfg(feature = "model-api")]
fn session_recovery_scope_separation_project_vs_session() {
    // Project-scoped drafts go to knowledge_dir/recipes/<id>.json via
    // persist_recipe (not the session area).  This test confirms session-area
    // writes use a separate path and that the instance id namespaces them.
    // No env var needed — tests path structure only.
    use crate::plugins::knowledge_persistence::{
        session_corpus_gaps_path, session_recipe_drafts_dir,
    };

    let id_a = "inst-a";
    let id_b = "inst-b";
    let dir_a = session_recipe_drafts_dir(id_a);
    let dir_b = session_recipe_drafts_dir(id_b);
    assert_ne!(
        dir_a, dir_b,
        "different instances must use different directories"
    );
    assert!(dir_a.ends_with("session/inst-a/recipe_drafts"));
    assert!(dir_b.ends_with("session/inst-b/recipe_drafts"));

    let gap_path_a = session_corpus_gaps_path(id_a);
    let gap_path_b = session_corpus_gaps_path(id_b);
    assert_ne!(gap_path_a, gap_path_b);
}

#[test]
#[cfg(feature = "model-api")]
fn run_validation_v2_computes_current_findings_when_cache_is_empty() {
    use crate::capability_registry::{
        Applicability, ConstraintDescriptor, ConstraintId, ConstraintRole, Finding, FindingId,
        Severity,
    };

    let mut world = World::new();
    let mut registry = CapabilityRegistry::default();
    registry.register_constraint(ConstraintDescriptor {
        id: ConstraintId("test.current_validation".into()),
        label: "Current validation".into(),
        description: "Emits a finding for the current entity".into(),
        applicability: Applicability::any(),
        default_severity: Severity::Error,
        rationale: "MCP validation must compute current findings, not only read a cache.".into(),
        source_backlink: None,
        role: ConstraintRole::Validation,
        validator: std::sync::Arc::new(|entity, world| {
            let Some(element_id) = world.get::<ElementId>(entity) else {
                return Vec::new();
            };
            vec![Finding {
                id: FindingId(format!("test.current_validation:{}", element_id.0)),
                constraint_id: ConstraintId("test.current_validation".into()),
                subject: element_id.0,
                severity: Severity::Error,
                message: "current finding".into(),
                rationale: "computed directly".into(),
                backlink: None,
                emitted_at: 0,
                role: ConstraintRole::Validation,
            }]
        }),
    });
    world.insert_resource(registry);
    world.insert_resource(crate::plugins::validation::Findings::default());
    world.spawn((ElementId(42),));

    let targeted = handle_run_validation_v2(&world, Some(42));
    assert_eq!(targeted.len(), 1);
    assert_eq!(targeted[0].finding_id, "test.current_validation:42");

    let whole_model = handle_run_validation_v2(&world, None);
    assert_eq!(whole_model.len(), 1);
    assert_eq!(whole_model[0].finding_id, "test.current_validation:42");
}

// --- Capability-profile tool gating (context economy) ---

#[cfg(feature = "model-api")]
mod capability_profiles {
    use super::super::profiles::{
        profile_allows, profiles_containing, tool_category, SessionProfileState, ToolCategory,
        TOOL_CATEGORIES,
    };
    use super::super::{
        assemble_agent_welcome, capability_snapshot_next_tools, profile_tool_catalog,
        AgentClientCapabilities, AgentHello, CapabilityProfile, CapabilitySnapshotInfo,
        InstanceInfo, ModelApiTransportSecurity,
    };
    use crate::plugins::agent_skills::AgentSkillSummary;
    use std::collections::BTreeSet;

    fn router_tool_names() -> BTreeSet<String> {
        profile_tool_catalog()
            .tools_for(CapabilityProfile::Full)
            .iter()
            .map(|tool| tool.name.to_string())
            .collect()
    }

    fn profile_tool_names(profile: CapabilityProfile) -> BTreeSet<String> {
        profile_tool_catalog()
            .tools_for(profile)
            .iter()
            .map(|tool| tool.name.to_string())
            .collect()
    }

    #[test]
    fn every_tool_keeps_large_results_inline_for_file_less_agents() {
        for tool in profile_tool_catalog()
            .tools_for(CapabilityProfile::Full)
            .iter()
        {
            assert_eq!(
                tool.meta
                    .as_ref()
                    .and_then(|m| m.0.get("anthropic/maxResultSizeChars")),
                Some(&serde_json::Value::from(400_000u64)),
                "{}",
                tool.name
            );
        }
    }

    /// Every tool the router registers must classify into a real category.
    /// A new tool landing in `Unclassified` is reachable only through the
    /// `full` profile, which silently hides it from every gated session —
    /// classify it in `profiles::TOOL_CATEGORIES` (or a prefix rule).
    #[test]
    fn every_router_tool_is_classified() {
        let unclassified: Vec<String> = router_tool_names()
            .into_iter()
            .filter(|name| tool_category(name) == ToolCategory::Unclassified)
            .collect();
        assert!(
            unclassified.is_empty(),
            "unclassified MCP tools (assign a ToolCategory in profiles.rs): {unclassified:?}"
        );
    }

    /// Every explicit table entry must name a tool that still exists, so the
    /// table cannot drift as tools are renamed or removed.
    #[test]
    fn category_table_has_no_stale_tool_names() {
        let names = router_tool_names();
        let stale: Vec<&str> = TOOL_CATEGORIES
            .iter()
            .map(|(name, _)| *name)
            .filter(|name| !names.contains(*name))
            .collect();
        assert!(
            stale.is_empty(),
            "TOOL_CATEGORIES entries with no matching router tool: {stale:?}"
        );
    }

    /// Every advertised tool parameter must declare its JSON shape. A type-less
    /// `serde_json::Value` schema lets MCP clients send an object as a JSON string
    /// (observed for `catalog_query.filter`), which handlers rightly reject.
    #[test]
    fn served_tool_parameters_declare_a_type() {
        fn declares_type(
            schema: &serde_json::Value,
            defs: Option<&serde_json::Map<String, serde_json::Value>>,
        ) -> bool {
            if let Some(reference) = schema.get("$ref").and_then(|r| r.as_str()) {
                let name = reference.rsplit('/').next().unwrap_or_default();
                return defs
                    .and_then(|d| d.get(name))
                    .is_some_and(|target| declares_type(target, defs));
            }
            ["type", "anyOf", "oneOf", "allOf", "enum", "const"]
                .iter()
                .any(|key| schema.get(*key).is_some())
        }
        let catalog = profile_tool_catalog();
        let mut untyped = Vec::new();
        for tool in catalog.router.list_all() {
            let schema = serde_json::Value::Object((*tool.input_schema).clone());
            let defs = schema.get("$defs").and_then(|d| d.as_object());
            for (name, property) in schema
                .get("properties")
                .and_then(|p| p.as_object())
                .into_iter()
                .flatten()
            {
                if !declares_type(property, defs) {
                    untyped.push(format!("{}.{name}", tool.name));
                }
            }
        }
        assert!(untyped.is_empty(), "type-less tool parameters: {untyped:?}");

        // Declaring a shape must not turn optional parameters into required ones.
        for (tool_name, field) in [
            ("catalog_query", "filter"),
            ("promote_refinement", "overrides"),
            ("list_generation_priors", "scope_filter"),
            ("agent_guidance_preflight", "proposed_input"),
        ] {
            let tool = catalog
                .router
                .list_all()
                .into_iter()
                .find(|tool| tool.name == tool_name)
                .unwrap_or_else(|| panic!("missing tool {tool_name}"));
            let required = tool
                .input_schema
                .get("required")
                .and_then(|r| r.as_array())
                .cloned()
                .unwrap_or_default();
            assert!(
                !required.iter().any(|r| r == field),
                "{tool_name}.{field} must stay optional"
            );
        }
    }

    #[test]
    fn focused_profile_is_bounded_and_keeps_discovery_edit_and_recovery_routes() {
        let catalog = profile_tool_catalog();
        let focused = catalog.tools_for(CapabilityProfile::FocusedAuthoring);
        let authoring = catalog.tools_for(CapabilityProfile::Authoring);
        let focused_bytes = serde_json::to_vec(focused.as_ref()).unwrap().len();
        let authoring_bytes = serde_json::to_vec(authoring.as_ref()).unwrap().len();
        assert!(focused.len() < 100);
        assert!(focused_bytes * 4 < authoring_bytes * 3);
        eprintln!(
            "focused {} tools / {} schema bytes; authoring {} / {}",
            focused.len(),
            focused_bytes,
            authoring.len(),
            authoring_bytes
        );
        let names = profile_tool_names(CapabilityProfile::FocusedAuthoring);
        for tool in super::super::profiles::FOCUSED_AUTHORING_TOOLS {
            assert!(
                router_tool_names().contains(*tool),
                "stale focused tool {tool}"
            );
            assert!(names.contains(*tool));
        }
        assert!(!names.contains("create_box"));
        assert!(!names.contains("import_file"));
        assert!(profile_allows(CapabilityProfile::Full, "import_file"));
        assert_eq!(
            CapabilityProfile::from_name("focused-authoring"),
            Some(CapabilityProfile::FocusedAuthoring)
        );
    }

    #[test]
    fn user_profiles_cannot_grant_shared_knowledge_write_authority() {
        let catalog = profile_tool_catalog();
        assert!(!catalog.router.has_route("contribute_agent_skill"));
        for profile in CapabilityProfile::ALL {
            assert!(!profile_tool_names(profile).contains("contribute_agent_skill"));
        }
    }

    #[test]
    fn full_profile_exposes_entire_router() {
        let catalog = profile_tool_catalog();
        assert_eq!(
            catalog.tools_for(CapabilityProfile::Full).len(),
            catalog.router.list_all().len(),
        );
    }

    /// The MCP session contract: a fresh MCP-only agent must be able to
    /// discover guidance, the capability snapshot, guidance cards, curated
    /// paths, agent skills, and the profile switch itself in EVERY profile.
    #[test]
    fn session_contract_tools_present_in_every_profile() {
        const SESSION_CONTRACT: &[&str] = &[
            "get_instance_info",
            "negotiate_agent_session",
            "get_agent_guidance_packet",
            "get_agent_guidance_state",
            "agent_guidance_preflight",
            "agent_guidance_after_compact",
            "agent_guidance_completion_check",
            "set_session_profile",
            "get_authoring_guidance",
            "get_capability_snapshot",
            "list_guidance_cards",
            "get_guidance_card",
            "discover_curated_paths",
            "list_agent_skills",
            "find_agent_skills",
            "get_agent_skill",
        ];
        for profile in CapabilityProfile::ALL {
            let names = profile_tool_names(profile);
            let missing: Vec<&str> = SESSION_CONTRACT
                .iter()
                .copied()
                .filter(|tool| !names.contains(*tool))
                .collect();
            assert!(
                missing.is_empty(),
                "profile '{}' is missing session-contract tools: {missing:?}",
                profile.name()
            );
        }
    }

    fn skill(id: &str, summary: &str) -> AgentSkillSummary {
        AgentSkillSummary {
            id: id.to_string(),
            title: id.replace('-', " "),
            summary: summary.to_string(),
            task_tags: vec!["roof".to_string()],
            must_read_at_bootstrap: false,
            referenced_tool_ids: Vec::new(),
            required_tool_ids: Vec::new(),
            forbidden_tool_ids: Vec::new(),
            validation_tool_ids: Vec::new(),
            success_criteria: Vec::new(),
            stop_conditions: Vec::new(),
            trust_level: "shipped".to_string(),
            source_path: None,
        }
    }

    #[test]
    fn agent_hello_rejects_stale_or_unknown_capability_shapes() {
        let stale = serde_json::json!({
            "client": {"name": "stale-client", "version": "1"},
            "client_capabilities": {"vision": true, "inline_images": true},
            "task_intent": "author a cottage"
        });
        assert!(serde_json::from_value::<AgentHello>(stale).is_err());

        let unknown_support = serde_json::json!({
            "agent_name": "client",
            "supports": {"images": true, "vision": true}
        });
        assert!(serde_json::from_value::<AgentHello>(unknown_support).is_err());
    }

    #[test]
    fn agent_welcome_is_live_bounded_and_does_not_elevate_profile() {
        let mut snapshot = CapabilitySnapshotInfo::empty(false);
        snapshot.must_read_guidance_card_ids = vec!["component-structure".to_string()];
        snapshot.must_read_agent_skill_ids = vec!["roof-authoring".to_string()];
        let hello = AgentHello {
            agent_name: Some("test-agent".to_string()),
            task: Some("author a roof system".to_string()),
            requested_profile: Some("authoring".to_string()),
            context_budget_tokens: Some(4_000),
            supports: AgentClientCapabilities {
                agent_skills: true,
                images: true,
                notifications: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let instance = InstanceInfo {
            shared_corpus_releases: Vec::new(),
            installed_app_remedies: Default::default(),
            instance_id: "talos3d-test-42".to_string(),
            app_name: "talos3d-test".to_string(),
            pid: 42,
            http_host: "127.0.0.1".to_string(),
            http_port: 25020,
            http_url: "http://127.0.0.1:25020/mcp".to_string(),
            registry_path: "/tmp/talos3d-test-42.json".to_string(),
            started_at_unix_ms: 1,
            requested_port: Some(25020),
            current_document_path: Some("/models/site.talos3d".to_string()),
            document_dirty: false,
            local_project_storage: serde_json::Value::Null,
            world_length_unit: "m".to_string(),
            units_note: "metres".to_string(),
            authoring_guidance_id: Some("component-structure".to_string()),
            authoring_guidance_version: Some(7),
            harness_drift_note: None,
        };
        let mut unrelated_skill = skill(
            "terrain-conforming-foundation",
            "place a foundation against sampled terrain grade",
        );
        unrelated_skill.task_tags = vec!["terrain".to_string(), "foundation".to_string()];

        let welcome = assemble_agent_welcome(
            hello,
            instance,
            CapabilityProfile::Inspection,
            snapshot,
            vec![
                skill("roof-authoring", "roof construction workflow"),
                skill("roof-verification", "roof verification workflow"),
                skill("roof-review", "roof visual review workflow"),
                unrelated_skill,
            ],
            ModelApiTransportSecurity::InstanceBearerHttp.session_info(true),
        );

        assert_eq!(welcome.contract, "talos3d.agent-welcome");
        assert_eq!(welcome.contract_version, 2);
        assert_eq!(welcome.instance.instance_id, "talos3d-test-42");
        assert_eq!(welcome.active_profile, "inspection");
        assert!(welcome.requested_profile_available);
        assert!(welcome.profile_change_required);
        assert!(!welcome.security.capability_profile_is_authorization);
        assert_eq!(
            welcome.security.authentication_assurance,
            "instance_bound_ephemeral_bearer_from_one_time_pairing"
        );
        assert!(!welcome.security.delegated_identity);
        assert_eq!(welcome.recommended_agent_skills.len(), 2);
        assert!(welcome
            .recommended_agent_skills
            .iter()
            .all(|skill| skill.id != "terrain-conforming-foundation"));
        assert_eq!(welcome.refresh.knowledge_epoch, None);
        assert!(!welcome.refresh.notifications_available);
        assert!(welcome
            .refresh
            .revision_anchor
            .contains("component-structure@7"));
        assert!(welcome
            .bootstrap_steps
            .iter()
            .any(|step| step.action == "set_session_profile" && !step.required));
        assert!(welcome
            .bootstrap_steps
            .iter()
            .any(|step| step.action == "get_agent_guidance_packet" && step.required));
        assert_eq!(
            welcome
                .bootstrap_steps
                .iter()
                .filter(|step| step.action == "discover_curated_paths" && step.required)
                .count(),
            4
        );
        assert!(welcome
            .capability_snapshot
            .next_tools
            .iter()
            .all(|tool| profile_allows(CapabilityProfile::Inspection, tool)));

        let fallback = assemble_agent_welcome(
            AgentHello::default(),
            welcome.instance.clone(),
            CapabilityProfile::Inspection,
            welcome.capability_snapshot.clone(),
            Vec::new(),
            ModelApiTransportSecurity::InstanceBearerHttp.session_info(true),
        );
        assert!(fallback.recommended_agent_skills.is_empty());
        assert!(fallback
            .bootstrap_steps
            .iter()
            .any(|step| step.action == "get_agent_guidance_packet" && step.required));
        assert!(!fallback
            .bootstrap_steps
            .iter()
            .any(|step| step.action == "get_agent_skill" && step.required));
    }

    #[test]
    fn agent_welcome_tool_schema_stays_compact() {
        let tool = profile_tool_catalog()
            .tools_for(CapabilityProfile::Full)
            .iter()
            .find(|tool| tool.name.as_ref() == "negotiate_agent_session")
            .expect("welcome tool is registered");
        let encoded = serde_json::to_vec(tool).expect("welcome tool schema serializes");
        println!("negotiate_agent_session schema: {} bytes", encoded.len());
        assert!(encoded.len() <= 4 * 1024);
    }

    /// The default profile covers the standard authoring loop and the
    /// ADR-042 anti-bluff gate, and excludes the UI-automation/look-dev/BIM
    /// surfaces that dominate the cold-start schema cost.
    #[test]
    fn authoring_profile_covers_standard_loop_and_excludes_ui_surfaces() {
        let names = profile_tool_names(CapabilityProfile::Authoring);
        for tool in [
            // inspect
            "list_entities",
            "get_entity_details",
            "model_summary",
            "get_assembly",
            "get_world_aabb",
            // edit + materials
            "create_box",
            "create_entity",
            "create_assembly",
            "preview_semantic_assembly_from_selection",
            "create_semantic_assembly_from_selection",
            "transform",
            "boolean_difference",
            "apply_material",
            "create_material",
            // recipes / discovery / gap flow
            "select_recipe",
            "list_recipe_families",
            "instantiate_recipe",
            "list_generation_priors",
            "request_corpus_expansion",
            "lookup_source_passage",
            "search_corpus_knowledge",
            "get_harness_incident_status",
            "report_harness_retry_outcome",
            "list_catalog_providers",
            "catalog_query",
            "materialize_learned_asset",
            // definitions / parametric
            "definition.create",
            "definition.library.list",
            "definition.library.get",
            "definition.instantiate_hosted",
            "occurrence.place",
            "bim_void.plan_placement",
            "parametric.list_types",
            "parametric.create",
            // validation + refinement + capture
            "check_overlaps",
            "check_floating",
            "check_clearance",
            "run_validation_v2",
            "promote_refinement",
            "resolve_obligation",
            "take_screenshot",
            "set_camera",
            "set_render_settings",
            "set_ambient_light",
            // commands escape hatch
            "invoke_command",
            "list_commands",
        ] {
            assert!(
                names.contains(tool),
                "authoring profile must include {tool}"
            );
        }
        for tool in [
            "ux_click",
            "ux_observe",
            "view_save",
            "view_restore",
            "clip_plane_create",
            "list_toolbars",
            "set_toolbar_layout",
            "export_drawing",
            "place_dimension_line",
            "bim_property_set.get",
            "quantity.set",
            "create_light",
            "get_perf_stats",
            "definition.library.create",
            "definition.library.workspace.create",
            "procedural_session.create",
            "array_create_linear",
            "mirror_create",
        ] {
            assert!(
                !names.contains(tool),
                "authoring profile must exclude {tool}"
            );
        }
    }

    /// Context-economy guard: the default profile must stay a narrow fraction of the
    /// full surface, both in tool count and in serialized schema bytes (the
    /// actual cold-start cost). Counts are bounded loosely so adding a tool
    /// does not break the build, but a wholesale un-gating does.
    ///
    /// Five required lifecycle tools are common to all profiles. Round the
    /// 55% count budget up to one whole tool; retain the 60% byte limit.
    #[test]
    fn authoring_profile_is_a_fraction_of_full_surface() {
        let catalog = profile_tool_catalog();
        let authoring = catalog.tools_for(CapabilityProfile::Authoring);
        let full = catalog.tools_for(CapabilityProfile::Full);
        assert!(
            authoring.len() <= (full.len() * 55).div_ceil(100),
            "authoring advertises {} of {} tools; expected at most 55% rounded up",
            authoring.len(),
            full.len()
        );
        let bytes = |tools: &Vec<rmcp::model::Tool>| {
            serde_json::to_vec(tools)
                .expect("tool list serializes")
                .len()
        };
        let authoring_bytes = bytes(authoring);
        let full_bytes = bytes(full);
        println!(
            "authoring: {} tools / {} KB; full: {} tools / {} KB",
            authoring.len(),
            authoring_bytes / 1024,
            full.len(),
            full_bytes / 1024
        );
        assert!(
            authoring_bytes * 100 <= full_bytes * 60,
            "authoring schema bytes ({authoring_bytes}) should be at most 60% of full ({full_bytes})"
        );
    }

    #[test]
    fn curator_owns_acquisition_while_authoring_reports_gaps() {
        let authoring = profile_tool_names(CapabilityProfile::Authoring);
        let curation = profile_tool_names(CapabilityProfile::Curation);
        for tool in [
            "acquire_corpus_passage",
            "save_recipe_draft",
            "save_assembly_pattern_draft",
            "set_recipe_draft_status",
            "save_agent_skill_draft",
        ] {
            assert!(!authoring.contains(tool));
            assert!(curation.contains(tool));
        }
    }

    /// Read-only contract for the inspection profile: nothing that writes the
    /// authored model is advertised.
    #[test]
    fn inspection_profile_has_no_model_writes() {
        let names = profile_tool_names(CapabilityProfile::Inspection);
        for tool in [
            "create_entity",
            "declare_elevation_intent",
            "bind_elevation_intent",
            "create_box",
            "delete_entities",
            "transform",
            "set_property",
            "apply_material",
            "instantiate_recipe",
            "promote_refinement",
            "definition.instantiate",
            "save_project",
            "save_model",
            "invoke_command",
            "install_recipe_from_session_export",
            "save_recipe_draft",
            "procedural_session.commit",
        ] {
            assert!(
                !names.contains(tool),
                "inspection profile must not advertise {tool}"
            );
        }
        for tool in [
            "list_entities",
            "get_world_aabb",
            "take_screenshot",
            "explain_design",
            "definition.explain",
            "occurrence.resolve",
            "lookup_source_passage",
            "get_authoring_provenance",
            "get_claim_grounding",
        ] {
            assert!(
                names.contains(tool),
                "inspection profile must include {tool}"
            );
        }
    }

    #[test]
    fn ux_automation_profile_carries_ui_surface() {
        let names = profile_tool_names(CapabilityProfile::UxAutomation);
        for tool in [
            "ux_click",
            "ux_press_key",
            "view_save",
            "clip_plane_create",
            "set_toolbar_layout",
            "get_perf_stats",
            "invoke_command",
            "take_screenshot",
            "list_entities",
        ] {
            assert!(names.contains(tool), "ux-automation must include {tool}");
        }
        assert!(!names.contains("delete_entities"));
        assert!(!names.contains("instantiate_recipe"));
    }

    /// Session-contract invariant: the snapshot's canonical `next_tools` must
    /// all live inside the default profile (so default sessions are never
    /// steered toward a gated tool), and per-profile filtering must always
    /// yield a subset of the active profile's advertised tools.
    #[test]
    fn snapshot_next_tools_respect_profiles() {
        for tool in capability_snapshot_next_tools() {
            assert!(
                profile_allows(CapabilityProfile::Authoring, &tool),
                "canonical snapshot next_tool '{tool}' is outside the authoring profile"
            );
        }
        for tool in CapabilitySnapshotInfo::empty(false).next_tools {
            assert!(
                profile_allows(CapabilityProfile::Authoring, &tool),
                "empty-snapshot next_tool '{tool}' is outside the authoring profile"
            );
        }
        for profile in CapabilityProfile::ALL {
            let names = profile_tool_names(profile);
            let mut filtered = capability_snapshot_next_tools();
            filtered.retain(|tool| profile_allows(profile, tool));
            assert!(
                filtered.iter().all(|tool| names.contains(tool)),
                "filtered next_tools must be advertised in profile '{}'",
                profile.name()
            );
            assert!(
                filtered.contains(&"get_guidance_card".to_string()),
                "profile '{}' filtering must keep the guidance-card route",
                profile.name()
            );
        }
    }

    #[test]
    fn profile_names_round_trip_and_state_switches() {
        for profile in CapabilityProfile::ALL {
            assert_eq!(CapabilityProfile::from_name(profile.name()), Some(profile));
        }
        assert_eq!(
            CapabilityProfile::from_name("ux_automation"),
            Some(CapabilityProfile::UxAutomation)
        );
        assert_eq!(
            CapabilityProfile::from_name("FULL"),
            Some(CapabilityProfile::Full)
        );
        assert_eq!(CapabilityProfile::from_name("nope"), None);

        let state = SessionProfileState::new(CapabilityProfile::Authoring);
        assert_eq!(state.get(), CapabilityProfile::Authoring);
        assert!(state.set(CapabilityProfile::Full));
        assert!(
            !state.set(CapabilityProfile::Full),
            "re-set must report unchanged"
        );
        let shared = state.clone();
        assert_eq!(shared.get(), CapabilityProfile::Full);
    }

    /// Calling a tool outside the active profile must fail with an error that
    /// names the profiles containing it; unknown tools fall through to the
    /// router's own not-found error.
    #[test]
    fn out_of_profile_calls_are_rejected_with_guidance() {
        let (sender, _receiver) = std::sync::mpsc::channel();
        let server = super::super::ModelApiServer::with_profile_state(
            super::super::ModelApiRequestSender::new(sender),
            SessionProfileState::new(CapabilityProfile::Authoring),
        );
        let error = server
            .tool_call_allowed("ux_click")
            .expect_err("ux_click must be gated under authoring");
        let message = error.message.to_string();
        assert!(message.contains("ux_click"), "message: {message}");
        assert!(message.contains("ux-automation"), "message: {message}");
        assert!(
            message.contains("set_session_profile"),
            "message: {message}"
        );
        assert_eq!(profiles_containing("ux_click"), vec!["ux-automation"]);

        server
            .tool_call_allowed("list_entities")
            .expect("in-profile tool");
        server
            .tool_call_allowed("no_such_tool")
            .expect("unknown tools fall through to the router error");

        server.profile_state.set(CapabilityProfile::Full);
        server
            .tool_call_allowed("ux_click")
            .expect("full allows everything");
    }
}

#[cfg(feature = "model-api")]
mod http_sessions;

#[cfg(feature = "model-api")]
#[test]
fn discover_curated_paths_definition_routes_use_registered_tools_and_profiles() {
    let mut world = init_model_api_test_world();
    let mut request = make_rect_extrusion_request();
    request["name"] = json!("Door Panel");
    let panel = handle_create_definition(&mut world, request).unwrap();
    let window = handle_create_definition(
        &mut world,
        make_compound_window_request(&panel.definition_id),
    )
    .unwrap();
    let library = handle_create_definition_library(&mut world, json!({"name":"Products"})).unwrap();
    for id in [&panel.definition_id, &window.definition_id] {
        handle_add_definition_to_library(
            &mut world,
            json!({
                "library_id": library.library_id, "definition_id": id,
            }),
        )
        .unwrap();
    }
    let variant = handle_create_definition(
        &mut world,
        json!({
            "name": "Derived Window", "base_definition_id": window.definition_id,
            "definition_kind": "Solid", "parameters": [], "evaluators": [],
        }),
    )
    .unwrap();
    handle_add_definition_to_library(
        &mut world,
        json!({
            "library_id": library.library_id, "definition_id": variant.definition_id,
        }),
    )
    .unwrap();
    let mut component = make_rect_extrusion_request();
    component["name"] = json!("Window A Component");
    let component = handle_create_definition(&mut world, component).unwrap();
    handle_add_definition_to_library(
        &mut world,
        json!({
            "library_id": library.library_id, "definition_id": component.definition_id,
        }),
    )
    .unwrap();
    for (term, expected) in [
        ("door", "definition.instantiate"),
        ("window", "definition.instantiate_hosted"),
    ] {
        let result = handle_discover_curated_paths(
            &world,
            CuratedPathDiscoveryRequest {
                path_kind: Some("definition".into()),
                element_class: Some(term.into()),
                query: None,
                context: json!({}),
            },
        )
        .unwrap();
        assert_eq!(
            result.definition_assets.len(),
            if term == "window" { 3 } else { 1 }
        );
        if term == "window" {
            let inherited = result
                .definition_assets
                .iter()
                .find(|asset| asset.definition_id == variant.definition_id)
                .unwrap();
            assert_eq!(
                inherited.instantiate_tool.as_deref(),
                Some("definition.instantiate_hosted")
            );
        }
        assert_eq!(result.suggested_next_tool, expected);
        assert!(result
            .definition_assets
            .iter()
            .any(|asset| asset.instantiate_tool.as_deref() == Some(expected)));
        assert!(profile_tool_catalog().router.has_route(expected));
        assert!(result.definition_assets[0]
            .how_to_instantiate
            .contains(&library.library_id));
        assert!(!result.definition_assets[0]
            .how_to_instantiate
            .contains("occurrence.create"));
        for profile in CapabilityProfile::ALL {
            let mut projected = result.clone();
            projected.for_profile(profile);
            assert!(profile_tool_catalog()
                .tools_for(profile)
                .iter()
                .any(|tool| tool.name == projected.suggested_next_tool));
            if profile == CapabilityProfile::Inspection {
                assert_eq!(projected.suggested_next_tool, "set_session_profile");
                assert_eq!(projected.required_profile.as_deref(), Some("authoring"));
                assert_eq!(
                    projected.definition_assets[0].required_profile.as_deref(),
                    Some("authoring")
                );
                assert!(projected.definition_assets[0]
                    .how_to_instantiate
                    .starts_with("First call set_session_profile"));
            }
        }
    }
}

#[cfg(feature = "model-api")]
mod session_atomic;
#[cfg(feature = "model-api")]
mod session_safety;

#[test]
#[cfg(feature = "model-api")]
fn absent_authoring_record_is_distinct_from_explicit_freeform() {
    use crate::plugins::refinement::AuthoringProvenance;
    let mut world = World::new();
    let entity = world.spawn(ElementId(78)).id();
    assert_eq!(
        handle_get_authoring_provenance(&world, 78).unwrap().mode,
        "Unrecorded"
    );
    world
        .entity_mut(entity)
        .insert(AuthoringProvenance::default());
    assert_eq!(
        handle_get_authoring_provenance(&world, 78).unwrap().mode,
        "Freeform"
    );
}

#[cfg(feature = "model-api")]
mod edit_plans;

#[cfg(feature = "model-api")]
mod semantic_references;

#[cfg(feature = "model-api")]
#[test]
fn polygon_occurrence_controls_share_plan_history_and_native_reload() {
    use crate::plugins::authored_edit_plan::{queue_captured_plan, requests};
    let mut world = init_model_api_test_world();
    register_model_api_edit_requests(&mut world);
    let mut request = make_rect_extrusion_request();
    for key in ["width_param", "depth_param", "height_param"] {
        request.as_object_mut().unwrap().remove(key);
    }
    request["parameters"][0]["default_value"] = json!(2000.0);
    request["parameters"][1]["default_value"] = json!(100.0);
    request["parameters"][2]["default_value"] = json!(1000.0);
    for param in request["parameters"].as_array_mut().unwrap() {
        param["metadata"] = json!({"unit":"mm"});
    }
    let reference = |name| json!({"expr_kind":"reference","path":name});
    let zero = json!({"expr_kind":"literal","value":0.0});
    request["body"] = json!({"evaluators":[{"PolygonExtrusion":{
        "coordinate_unit":"mm", "height": reference("depth"),
        "profile_xz":[[zero.clone(),zero.clone()],[reference("width"),zero.clone()],[zero,reference("height")]]
    }}]});
    let definition = handle_create_definition(&mut world, request).unwrap();
    let id = handle_place_occurrence(
        &mut world,
        json!({"definition_id":definition.definition_id,"offset":[5.0,2.0,3.0]}),
    )
    .unwrap();
    let geometry = |world: &World| -> Vec<[f32; 3]> {
        let entity =
            world.entity(find_entity_by_element_id_readonly(world, ElementId(id)).unwrap());
        let handle = &entity.get::<Mesh3d>().unwrap().0;
        let mesh = world.resource::<Assets<Mesh>>().get(handle).unwrap();
        let bevy::mesh::VertexAttributeValues::Float32x3(positions) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap()
        else {
            panic!("expected 3D positions")
        };
        positions.clone()
    };
    let original = geometry(&world);
    let plan = requests::preview(
        &mut world,
        "core.occurrence_parameters",
        json!({"element_id":id,"overrides":{"width":3000.0}}),
    )
    .unwrap();
    assert_eq!(
        geometry(&world),
        original,
        "preview must not mutate live geometry"
    );
    queue_captured_plan(&mut world, plan.plan_id()).unwrap();
    flush_model_api_write_pipeline(&mut world);
    let changed = geometry(&world);
    assert_ne!(changed, original);
    assert!(changed.iter().any(|position| position[0] == 3.0));
    world.resource_mut::<PendingCommandQueue>().queue_undo();
    apply_pending_history_commands(&mut world);
    assert_eq!(geometry(&world), original);
    let revision = world.resource::<History>().revision_token();
    assert!(handle_update_occurrence_overrides(&mut world, id, json!({"width":0.0})).is_err());
    assert!(handle_set_property(&mut world, id, "unknown", json!(42)).is_err());
    assert_eq!(world.resource::<History>().revision_token(), revision);
    assert_eq!(geometry(&world), original);
    world.resource_mut::<PendingCommandQueue>().queue_redo();
    apply_pending_history_commands(&mut world);
    assert_eq!(
        geometry(&world),
        changed,
        "failed proposal must preserve redo"
    );
    let stale = requests::preview(
        &mut world,
        "core.occurrence_parameters",
        json!({"element_id":id,"overrides":{"width":4000.0}}),
    )
    .unwrap();
    handle_set_property(&mut world, id, "width", json!(3500.0)).unwrap();
    assert!(queue_captured_plan(&mut world, stale.plan_id()).is_err());
    let before_save = geometry(&world);
    let path = temp_json_path("native-polygon-controls").with_extension("talos3d");
    handle_save_project(&mut world, path.to_str().unwrap()).unwrap();
    let mut loaded = init_model_api_test_world();
    handle_load_project(&mut loaded, path.to_str().unwrap()).unwrap();
    assert_eq!(geometry(&loaded), before_save);
    assert_eq!(
        handle_resolve_occurrence(&loaded, id).unwrap()["width"]["value"],
        json!(3500.0)
    );
    handle_update_occurrence_overrides(&mut loaded, id, json!({"width":3000.0})).unwrap();
    assert_eq!(
        geometry(&loaded),
        changed,
        "same controls after reload must produce same geometry"
    );
    fs::remove_file(path).unwrap();
}

#[cfg(feature = "model-api")]
#[test]
fn inspector_control_actions_use_captured_occurrence_plan_and_refuse_stale_input() {
    use crate::plugins::{
        occurrence_controls::{self, ControlSession},
        property_edit::PropertyPanelData,
    };
    let mut world = init_model_api_test_world();
    world.init_resource::<PropertyPanelData>();
    register_model_api_edit_requests(&mut world);
    let definition = handle_create_definition(&mut world, make_rect_extrusion_request()).unwrap();
    let id = handle_place_occurrence(
        &mut world,
        json!({"definition_id":definition.definition_id}),
    )
    .unwrap();
    let request_commit = |world: &mut World, buffer: &str| {
        let session = ControlSession {
            element_id: id,
            parameter: "width".into(),
            buffer: buffer.into(),
            original_value: json!(4.0),
            base_revision: world.resource::<History>().revision_token(),
        };
        let mut data = world.resource_mut::<PropertyPanelData>();
        data.control_editor.session = Some(session);
        data.control_editor.commit_requested = true;
    };
    let width =
        |world: &World| handle_resolve_occurrence(world, id).unwrap()["width"]["value"].clone();

    // An inline edit validates through the shared planner and commits as one
    // undoable history entry.
    request_commit(&mut world, "6.0");
    occurrence_controls::process(&mut world, Some(id));
    assert_eq!(
        width(&world),
        json!(4.0),
        "the plan is queued, not applied in place"
    );
    apply_pending_history_commands(&mut world);
    assert_eq!(width(&world), json!(6.0));
    let editor = &world.resource::<PropertyPanelData>().control_editor;
    assert!(editor.session.is_none());
    assert!(
        editor.feedback.is_empty(),
        "success leaves no panel note to go stale after undo: {}",
        editor.feedback
    );
    world.resource_mut::<PendingCommandQueue>().queue_undo();
    apply_pending_history_commands(&mut world);
    assert_eq!(width(&world), json!(4.0));

    // A value typed against an older revision is refused, not applied.
    request_commit(&mut world, "6.0");
    handle_update_occurrence_overrides(&mut world, id, json!({"width":5.0})).unwrap();
    occurrence_controls::process(&mut world, Some(id));
    apply_pending_history_commands(&mut world);
    let editor = &world.resource::<PropertyPanelData>().control_editor;
    assert!(
        editor.feedback.contains("design changed"),
        "{}",
        editor.feedback
    );
    assert_eq!(width(&world), json!(5.0));
    occurrence_controls::process(&mut world, Some(id + 1));
    assert!(
        world
            .resource::<PropertyPanelData>()
            .control_editor
            .feedback
            .is_empty(),
        "a refusal note belongs to the occurrence it was about"
    );

    // Changing the selection drops an unfinished edit.
    request_commit(&mut world, "7.0");
    world
        .resource_mut::<PropertyPanelData>()
        .control_editor
        .commit_requested = false;
    occurrence_controls::process(&mut world, None);
    assert!(
        world
            .resource::<PropertyPanelData>()
            .control_editor
            .session
            .is_none(),
        "changing selection clears unfinished edits"
    );
}

#[cfg(feature = "model-api")]
mod foreign_source;

#[cfg(feature = "model-api")]
mod native_recipe_history;

#[cfg(feature = "model-api")]
#[test]
fn mcp_material_assignment_updates_persisted_occurrence_binding() {
    use crate::capability_registry::AuthoredEntityFactory;
    use crate::plugins::modeling::{
        definition::DefinitionId,
        occurrence::{OccurrenceFactory, OccurrenceIdentity},
    };
    let mut world = init_model_api_test_world();
    world
        .resource_mut::<MaterialRegistry>()
        .upsert(MaterialDef {
            id: "selected".to_string(),
            ..Default::default()
        });
    let entity = world
        .spawn((
            ElementId(802),
            OccurrenceIdentity::new(DefinitionId("family".to_string()), 1),
        ))
        .id();
    let assignment = MaterialAssignment::new("selected");
    handle_set_material_assignment(
        &mut world,
        SetMaterialAssignmentRequest {
            element_ids: vec![802],
            assignment: assignment.clone(),
        },
    )
    .unwrap();
    let factory = OccurrenceFactory;
    let captured = factory
        .capture_snapshot(&world.entity(entity), &world)
        .unwrap();
    let reloaded = factory.from_persisted_json(&captured.to_json()).unwrap();
    assert_eq!(reloaded.material_assignment(), Some(assignment));
    handle_remove_material(&mut world, vec![802]).unwrap();
    let cleared = factory
        .capture_snapshot(&world.entity(entity), &world)
        .unwrap();
    assert!(cleared.material_assignment().is_none());
}

#[cfg(feature = "model-api")]
#[test]
fn browser_invocation_adapter_has_every_native_tool() {
    let catalog = super::server::profile_tool_catalog();
    let native: std::collections::BTreeSet<_> = catalog
        .tools_for(CapabilityProfile::Full)
        .iter()
        .map(|t| t.name.to_string())
        .collect();
    let browser: std::collections::BTreeSet<_> = super::server::without_peer_tool_names()
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(
        native, browser,
        "New native tools must automatically reach the browser adapter"
    );
}

#[cfg(feature = "model-api")]
#[test]
fn unbound_compound_size_control_is_refused_before_history_or_opening_changes() {
    let mut world = init_model_api_test_world();
    let child = handle_create_definition(&mut world, make_locked_member_request()).unwrap();
    let mut request = make_compound_window_request(&child.definition_id);
    request["compound"]["child_slots"][0]["parameter_bindings"][0]["expr"] =
        json!({"kind":"literal","value":1.2});
    let def = handle_create_definition(&mut world, request).unwrap();
    let id =
        handle_place_occurrence(&mut world, json!({"definition_id":def.definition_id})).unwrap();
    let before = capture_entity_snapshot(&world, ElementId(id)).unwrap();
    let revision = world
        .resource::<crate::plugins::history::History>()
        .revision_token();
    let error = handle_update_occurrence_overrides(&mut world, id, json!({"overall_width":1.6}))
        .unwrap_err();
    assert!(
        error.contains("does not change the evaluated body"),
        "{error}"
    );
    assert_eq!(
        before,
        capture_entity_snapshot(&world, ElementId(id)).unwrap()
    );
    assert_eq!(
        revision,
        world
            .resource::<crate::plugins::history::History>()
            .revision_token()
    );
    handle_update_occurrence_overrides(&mut world, id, json!({"overall_height":1.6}))
        .expect("bound height still works");
}

#[cfg(feature = "model-api")]
#[test]
fn definition_create_and_update_preserve_explicit_material_defaults() {
    let mut world = init_model_api_test_world();
    world
        .resource_mut::<MaterialRegistry>()
        .upsert(MaterialDef {
            id: "test.finish".into(),
            name: "Test finish".into(),
            ..Default::default()
        });
    let mut request = make_rect_extrusion_request();
    request["material_assignment"] = json!("test.finish");
    let def = handle_create_definition(&mut world, request).unwrap();
    let id = crate::plugins::modeling::definition::DefinitionId(def.definition_id.clone());
    assert_eq!(
        world.definitions().get(&id).unwrap().material_assignment,
        Some(MaterialAssignment::new("test.finish"))
    );
    let revision = world.resource::<History>().revision_token();
    assert!(handle_update_definition(
        &mut world,
        json!({"definition_id":def.definition_id,"material_assignment":"missing"})
    )
    .is_err());
    assert_eq!(revision, world.resource::<History>().revision_token());
    handle_update_definition(
        &mut world,
        json!({"definition_id":def.definition_id,"material_assignment":null}),
    )
    .unwrap();
    assert!(world
        .definitions()
        .get(&id)
        .unwrap()
        .material_assignment
        .is_none());
}

#[cfg(feature = "model-api")]
#[test]
fn named_view_updates_preserve_saved_camera_for_omitted_and_partial_fields() {
    let mut world = World::new();
    world.init_resource::<NamedViewRegistry>();
    // Deliberately distinct from the live/default camera.
    let saved = OrbitCamera {
        focus: Vec3::new(4.0, 5.0, 6.0),
        radius: 12.0,
        orthographic_scale: 4.3,
        yaw: 1.4,
        pitch: -0.2,
        projection_mode: CameraProjectionMode::Isometric,
        focal_length_mm: 70.0,
    };
    world
        .resource_mut::<NamedViewRegistry>()
        .save(crate::plugins::named_views::NamedView::from_orbit(
            "North", &saved,
        ))
        .unwrap();
    for request in [
        serde_json::json!({"name":"North", "description":"North elevation"}),
        serde_json::json!({"name":"North", "radius":18.0}),
    ] {
        let request: server::ViewUpdateRequest = serde_json::from_value(request).unwrap();
        handle_view_update(
            &mut world,
            request.name,
            request.new_name,
            request.description,
            request.camera,
        )
        .unwrap();
        let registry = world.resource::<NamedViewRegistry>();
        let actual = registry.get("North").unwrap();
        assert_eq!(actual.focus, [4.0, 5.0, 6.0]);
        assert_eq!(actual.orthographic_scale, Some(4.3));
        assert_eq!(actual.yaw, 1.4);
        assert_eq!(actual.pitch, -0.2);
        assert_eq!(actual.projection_mode, CameraProjectionMode::Isometric);
        assert_eq!(actual.focal_length_mm, 70.0);
        assert_eq!(actual.description.as_deref(), Some("North elevation"));
    }
    assert_eq!(
        world
            .resource::<NamedViewRegistry>()
            .get("North")
            .unwrap()
            .radius,
        18.0
    );
    let before =
        serde_json::to_value(world.resource::<NamedViewRegistry>().get("North").unwrap()).unwrap();
    world
        .resource_mut::<NamedViewRegistry>()
        .save(crate::plugins::named_views::NamedView::from_orbit(
            "South", &saved,
        ))
        .unwrap();
    for target in ["North", "South"] {
        let request: server::ViewUpdateRequest = serde_json::from_value(serde_json::json!({
            "name":"North", "new_name":target, "radius":99.0, "description":"must not apply"
        }))
        .unwrap();
        assert!(handle_view_update(
            &mut world,
            request.name,
            request.new_name,
            request.description,
            request.camera
        )
        .is_err());
        assert_eq!(
            serde_json::to_value(world.resource::<NamedViewRegistry>().get("North").unwrap())
                .unwrap(),
            before
        );
    }
    let request: server::ViewUpdateRequest = serde_json::from_value(serde_json::json!({
        "name":"North", "description":"must not apply", "projection":"invalid"
    }))
    .unwrap();
    assert!(handle_view_update(
        &mut world,
        request.name,
        request.new_name,
        request.description,
        request.camera
    )
    .is_err());
    assert_eq!(
        serde_json::to_value(world.resource::<NamedViewRegistry>().get("North").unwrap()).unwrap(),
        before
    );
}

#[cfg(feature = "model-api")]
#[test]
fn capability_face_refs_are_agent_discoverable_and_selectable() {
    use crate::plugins::modeling::{bsp_csg::CsgTriangle, planar_body::PlanarBody};
    let mut world = World::new();
    let mut registry = CapabilityRegistry::default();
    registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
    world.insert_resource(registry);
    let mut body = PlanarBody::from_triangles(vec![CsgTriangle::new(Vec3::ZERO, Vec3::X, Vec3::Y)]);
    let face = GeneratedFaceRef::CapabilitySurface {
        key: "fixture/exterior".into(),
    };
    body.surfaces[0].reference = Some(face.clone());
    world.spawn((
        ElementId(1),
        body,
        BoxPrimitive {
            centre: Vec3::ZERO,
            half_extents: Vec3::ONE,
        },
        ShapeRotation::default(),
    ));
    let listed = handle_list_subobjects(&mut world, 1).unwrap();
    assert_eq!(listed.len(), 4);
    assert_eq!(
        listed[0].reference,
        SelectableSubobjectRef::Face {
            element_id: 1,
            face
        }
    );
    validate_subobject_refs(&world, &[listed[0].reference.clone()]).unwrap();
    let edges = handle_expand_subobject_selection(
        &mut world,
        listed[0].reference.clone(),
        "bounding_edges",
    )
    .unwrap();
    assert_eq!(edges.len(), 3);
    for edge in edges {
        validate_subobject_refs(&world, &[edge.clone()]).unwrap();
        assert_eq!(
            handle_expand_subobject_selection(&mut world, edge, "connected_faces").unwrap(),
            vec![listed[0].reference.clone()]
        );
    }
}

#[cfg(feature = "model-api")]
#[test]
fn mcp_material_batch_is_atomic_and_undoable() {
    let mut world = init_model_api_test_world();
    let entity = world
        .spawn((
            ElementId(42),
            BoxPrimitive {
                centre: Vec3::ZERO,
                half_extents: Vec3::ONE,
            },
            ShapeRotation::default(),
        ))
        .id();
    world.spawn(ElementId(43)); // An id alone cannot be saved as an authored entity.
    world
        .resource_mut::<MaterialRegistry>()
        .upsert(MaterialDef {
            id: "ground".into(),
            ..Default::default()
        });
    world.resource_mut::<History>().mark_save_point();
    for ids in [vec![42, 999], vec![42, 43], vec![42, 42]] {
        assert!(handle_apply_material(
            &mut world,
            ApplyMaterialRequest {
                element_ids: ids,
                material_id: "ground".into()
            }
        )
        .is_err());
        assert!(world.get::<MaterialAssignment>(entity).is_none());
        assert_eq!(world.resource::<History>().undo_stack_len(), 0);
        assert!(!world.resource::<DocumentState>().dirty);
    }
    handle_apply_material(
        &mut world,
        ApplyMaterialRequest {
            element_ids: vec![42],
            material_id: "ground".into(),
        },
    )
    .unwrap();
    assert!(world.resource::<DocumentState>().dirty);
    assert_eq!(world.resource::<History>().undo_stack_len(), 1);
    world.resource_mut::<PendingCommandQueue>().queue_undo();
    apply_pending_history_commands(&mut world);
    assert!(world.get::<MaterialAssignment>(entity).is_none());
    assert!(!world.resource::<DocumentState>().dirty);
    world.resource_mut::<PendingCommandQueue>().queue_redo();
    apply_pending_history_commands(&mut world);
    assert_eq!(
        world.get::<MaterialAssignment>(entity),
        Some(&MaterialAssignment::new("ground"))
    );
}

#[cfg(feature = "model-api")]
mod curation;

#[cfg(feature = "model-api")]
mod guidance_relevance;

#[cfg(feature = "model-api")]
mod drafting_gaps;

#[cfg(feature = "model-api")]
mod drafting_polish;

#[cfg(feature = "model-api")]
#[tokio::test]
async fn guidance_pages_keep_mutations_blocked_until_complete_and_fence_renegotiation() {
    let (sender, receiver) = mpsc::channel();
    let worker = tokio::task::spawn_blocking(move || {
        let mut world = init_model_api_test_world();
        world.insert_resource(crate::plugins::authoring_guidance::AuthoringGuidance {
            version: 1,
            prompt_text: "Canonical guidance å屋.\n".repeat(2000),
            guidance_chapters: vec![
                crate::plugins::authoring_guidance::GuidanceChapterDef {
                    id: "test.optional.chapter".into(),
                    title: "Optional chapter".into(),
                    body_markdown: "ON_DEMAND_ONLY".repeat(20_000),
                    ..Default::default()
                },
                crate::plugins::authoring_guidance::GuidanceChapterDef {
                    id: "test.required.chapter".into(),
                    body_markdown: "Required chapter content".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        while let Ok(request) = receiver.recv() {
            handle_model_api_request(&mut world, request);
        }
    });
    let server = ModelApiServer::new(ModelApiRequestSender::new(sender));
    server.guidance_state.start(
        "revision".into(),
        Some("inspect".into()),
        vec!["test.required.chapter".into()],
        vec![],
        vec![],
    );
    let first: serde_json::Value = server
        .get_agent_guidance_packet_tool(Parameters(GuidanceDeliveryRequest::default()))
        .await
        .unwrap()
        .into_typed()
        .unwrap();
    let old_cursor = first["next_arguments"]["cursor"]
        .as_str()
        .unwrap()
        .to_string();
    // Mutation stays blocked while the packet is unfinished.
    assert!(server
        .guidance_state
        .router_preflight("create_box")
        .is_some());
    let (pages, resources) = drain_guidance_packet(&server).await;
    let document = serde_json::to_string(&pages).unwrap();
    assert!(!document.contains("ON_DEMAND_ONLY"));
    assert_eq!(
        resources["card:test.required.chapter"]["body_markdown"],
        "Required chapter content"
    );
    // The canonical contract is identity plus prompt text; the chapter index
    // and structured detail are not repeated in the bootstrap.
    assert!(resources["guidance"].get("guidance_chapters").is_none());
    assert!(!document.contains("\"next_tool\":\"get_guidance_card\""));
    server.guidance_state.start(
        "card-session".into(),
        Some("inspect".into()),
        vec!["test.optional.chapter".into()],
        vec![],
        vec![],
    );
    server.guidance_state.mark_authoring_guidance(true);
    let mut card_page: serde_json::Value = server
        .get_guidance_card_tool(Parameters(GetGuidanceCardRequest {
            card_id: "test.optional.chapter".into(),
            cursor: None,
        }))
        .await
        .unwrap()
        .into_typed()
        .unwrap();
    assert_eq!(
        server.guidance_state.snapshot().unwrap().phase,
        GuidancePhase::Bootstrap
    );
    let card_cursor = card_page["next_arguments"]["cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut card_pages = Vec::new();
    let wrong = GetGuidanceCardRequest {
        card_id: "test.required.chapter".into(),
        cursor: card_page["next_arguments"]["cursor"]
            .as_str()
            .map(str::to_owned),
    };
    assert!(server
        .get_guidance_card_tool(Parameters(wrong))
        .await
        .is_err());
    loop {
        assert!(serde_json::to_string(&card_page).unwrap().len() <= 12_000);
        card_pages.push(card_page.clone());
        if card_page["delivery_complete"] == true {
            break;
        }
        assert_eq!(
            server.guidance_state.snapshot().unwrap().phase,
            GuidancePhase::Bootstrap
        );
        let args = serde_json::from_value(card_page["next_arguments"].clone()).unwrap();
        card_page = server
            .get_guidance_card_tool(Parameters(args))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
    }
    let card: GuidanceCardInfo = serde_json::from_value(
        super::guidance_delivery::reassemble(&card_pages)["card:test.optional.chapter"].clone(),
    )
    .unwrap();
    assert_eq!(
        card.body_markdown.as_deref(),
        Some("ON_DEMAND_ONLY".repeat(20_000).as_str())
    );

    assert_eq!(
        resources["guidance"]["prompt_text"],
        "Canonical guidance å屋.\n".repeat(2000)
    );
    assert_eq!(
        server.guidance_state.snapshot().unwrap().phase,
        GuidancePhase::Discover
    );
    server
        .guidance_state
        .start("new".into(), None, vec![], vec![], vec![]);
    assert!(server
        .get_guidance_card_tool(Parameters(GetGuidanceCardRequest {
            card_id: "test.optional.chapter".into(),
            cursor: Some(card_cursor),
        }))
        .await
        .is_err());
    assert!(server
        .get_agent_guidance_packet_tool(Parameters(GuidanceDeliveryRequest {
            cursor: Some(old_cursor)
        }))
        .await
        .is_err());
    assert_eq!(
        server.guidance_state.snapshot().unwrap().phase,
        GuidancePhase::Bootstrap
    );
    drop(server);
    worker.await.unwrap();
}

#[cfg(feature = "model-api")]
#[tokio::test]
async fn knowledge_scope_packets_are_bounded_and_cannot_unlock_authoring() {
    use super::guidance_session::{GuidancePhase, GuidanceScope};
    let (sender, receiver) = mpsc::channel();
    let worker = tokio::task::spawn_blocking(move || {
        let mut world = init_model_api_test_world();
        seed_recipe_draft_corpus(&mut world);
        save_assembly_pattern_draft_fixture(
            &mut world,
            Some("private-pattern".into()),
            Some("installed"),
        );
        world.insert_resource(ModelApiRuntimeInfo {
            instance_id: "knowledge-review-test".into(),
            app_name: "test".into(),
            pid: 1,
            http_host: "127.0.0.1".into(),
            http_port: 24842,
            http_url: "http://127.0.0.1:24842/mcp".into(),
            registry_path: String::new(),
            started_at_unix_ms: 1,
            requested_port: None,
        });
        world.insert_resource(AgentSkillRegistry::default());
        world.insert_resource(crate::plugins::authoring_guidance::AuthoringGuidance {
            guidance_id: "test.large-authoring".into(),
            version: 2,
            prompt_text: "DOMAIN_AUTHORING_SENTINEL ".repeat(4000),
            ..Default::default()
        });
        while let Ok(request) = receiver.recv() {
            handle_model_api_request(&mut world, request);
        }
    });
    let server = ModelApiServer::new(ModelApiRequestSender::new(sender));
    for scope in [GuidanceScope::KnowledgeReview, GuidanceScope::KnowledgeUse] {
        let welcome: AgentWelcome = server
            .negotiate_agent_session_tool(Parameters(AgentHello {
                requested_profile: Some("curation".into()),
                guidance_scope: scope,
                task: Some("inspect shared knowledge schemas".into()),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert!(welcome.required_guidance_card_ids.is_empty());
        assert!(welcome
            .capability_snapshot
            .must_read_agent_skill_ids
            .is_empty());
        assert!(!welcome
            .bootstrap_steps
            .iter()
            .any(|s| s.action == "discover_curated_paths"));
        let (pages, _) = drain_guidance_packet(&server).await;
        assert_eq!(pages.len(), 1);
        let content = serde_json::to_string(&pages).unwrap();
        assert!(content.len() < 12000, "{} bytes", content.len());
        assert!(!content.contains("DOMAIN_AUTHORING_SENTINEL"));
        assert!(content.contains(if scope == GuidanceScope::KnowledgeUse {
            "knowledge_use"
        } else {
            "knowledge_review"
        }));
        let state = server.guidance_state.snapshot().unwrap();
        assert_eq!(state.phase, GuidancePhase::Complete);
        assert!(server
            .guidance_state
            .router_preflight("list_vocabulary")
            .is_none());
        let vocabulary: VocabularyInfo = server
            .list_vocabulary_tool()
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert!(
            vocabulary.assembly_patterns.is_empty(),
            "Knowledge scopes must exclude project drafts"
        );
        server.profile_state.set(CapabilityProfile::Full);
        assert_eq!(
            server
                .guidance_state
                .router_preflight("create_box")
                .unwrap()
                .kind,
            if scope == GuidanceScope::KnowledgeUse {
                "KnowledgeUseModelWriteDenied"
            } else {
                "KnowledgeReviewWriteDenied"
            }
        );
        server
            .negotiate_agent_session_tool(Parameters(AgentHello::default()))
            .await
            .unwrap();
        assert_eq!(
            server.guidance_state.snapshot().unwrap().scope,
            GuidanceScope::Authoring
        );
        assert!(server
            .guidance_state
            .router_preflight("create_box")
            .is_some());
        let vocabulary: VocabularyInfo = server
            .list_vocabulary_tool()
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(
            vocabulary.assembly_patterns.len(),
            1,
            "Authoring retains its project draft"
        );
    }
    drop(server);
    worker.await.unwrap();
}

#[cfg(feature = "model-api")]
#[test]
fn ordinary_passage_lookup_preserves_legacy_identity_without_approval() {
    use crate::capability_registry::PassageRef;
    use crate::plugins::{
        corpus_gap::CorpusPassageRegistry, knowledge_cloud, knowledge_persistence,
    };
    use sha2::{Digest, Sha256};
    let mut world = World::new();
    let private: knowledge_persistence::PersistedPassage =
        serde_json::from_value(serde_json::json!({
            "passage_ref":"private", "text":"synthetic private", "citation":"test"
        }))
        .unwrap();
    let provenance = knowledge_persistence::build_provenance_for_passage(&private);
    let mut registry = CorpusPassageRegistry::default();
    registry.register(
        PassageRef("shared".into()),
        "synthetic shared",
        provenance.clone(),
    );
    registry.register_private(private).unwrap();
    world.insert_resource(registry);
    let shared = handle_lookup_source_passage(&world, "shared".into()).unwrap();
    let snapshot = shared.legacy_snapshot.as_ref().unwrap();
    let curator = knowledge_cloud::legacy_get(
        &world,
        knowledge_cloud::LegacyRequest {
            kind: "corpus_passage.v1".into(),
            id: "shared".into(),
        },
    )
    .unwrap();
    assert_eq!(snapshot, &curator);
    assert_eq!(
        snapshot["snapshot_sha256"],
        hex::encode(Sha256::digest(
            serde_json::to_vec(&snapshot["payload"]).unwrap()
        ))
    );
    assert_eq!(snapshot["review_required"], true);
    assert_eq!(snapshot["publication_authorized"], false);
    assert_eq!(shared.trust, "legacy_unreviewed");
    let mut request = server::LookupSourcePassageRequest {
        passage_ref: "shared".into(),
        content_hash: None,
        legacy_snapshot_sha256: Some(snapshot["snapshot_sha256"].as_str().unwrap().into()),
    };
    request.verify_local_snapshot(&shared).unwrap();
    request.content_hash = request.legacy_snapshot_sha256.clone();
    assert!(request.verify_local_snapshot(&shared).is_err());
    request.content_hash = None;
    let private = handle_lookup_source_passage(&world, "private".into()).unwrap();
    assert!(private.legacy_snapshot.is_none());
    assert!(request.verify_local_snapshot(&private).is_err());
    world.resource_mut::<CorpusPassageRegistry>().register(
        PassageRef("shared".into()),
        "changed",
        provenance,
    );
    let changed = handle_lookup_source_passage(&world, "shared".into()).unwrap();
    assert!(request.verify_local_snapshot(&changed).is_err());
}

/// TALOS-cyczbfsk: the bootstrap is one compact canonical packet, every
/// obligation has one read state, and follow-up reads neither duplicate the
/// bootstrap silently nor regress it.
#[cfg(feature = "model-api")]
#[tokio::test]
async fn compact_bootstrap_has_one_canonical_read_state() {
    use super::guidance_delivery::{resource_digest, PAGE_BYTES};
    use super::guidance_session::GuidancePhase;
    use crate::plugins::agent_skills::{
        AgentSkill, AgentSkillId, AgentSkillRegistry, AgentSkillTrustLevel,
    };
    use crate::plugins::authoring_guidance::{
        AuthoringGuidance, GuidanceCardInfo, GuidanceCardRegistry, GuidanceChapterDef,
        GuidanceReference,
    };
    let (sender, receiver) = mpsc::channel();
    let worker = tokio::task::spawn_blocking(move || {
        let mut world = init_model_api_test_world();
        world.insert_resource(ModelApiRuntimeInfo {
            instance_id: "compact-bootstrap".into(),
            app_name: "test".into(),
            pid: 1,
            http_host: "127.0.0.1".into(),
            http_port: 24843,
            http_url: "http://127.0.0.1:24843/mcp".into(),
            registry_path: String::new(),
            started_at_unix_ms: 1,
            requested_port: None,
        });
        let mut skills = AgentSkillRegistry::default();
        skills.insert(AgentSkill {
            id: AgentSkillId("test.skill.substrate".into()),
            title: "Substrate".into(),
            summary: "Mandatory substrate procedure".into(),
            task_tags: vec!["substrate".into()],
            must_read_at_bootstrap: true,
            body_markdown: "Follow the substrate procedure.".into(),
            trust_level: AgentSkillTrustLevel::Shipped,
            source_path: Some("/Users/dev/checkout/assets/skill.json".into()),
            referenced_tool_ids: vec![],
            required_tool_ids: vec![],
            forbidden_tool_ids: vec![],
            validation_tool_ids: vec![],
            success_criteria: vec![],
            stop_conditions: vec![],
            screenshot_requirements: vec![],
            common_failure_modes: vec![],
            regression_prompt_ids: vec![],
            next_skill_ids: vec![],
        });
        world.insert_resource(skills);
        let mut cards = GuidanceCardRegistry::default();
        cards.insert(GuidanceCardInfo {
            id: "test.large.required".into(),
            title: "Large required".into(),
            summary: "Large registered card".into(),
            body_markdown: Some("Required paragraph.\n\n".repeat(1500)),
            ..Default::default()
        });
        // A capability-registered pointer to the guidance itself.
        cards.insert(GuidanceCardInfo {
            id: "authoring_guidance:test.guidance".into(),
            summary: "Read get_authoring_guidance.".into(),
            ..Default::default()
        });
        world.insert_resource(cards);
        world.insert_resource(AuthoringGuidance {
            guidance_id: "test.guidance".into(),
            version: 3,
            prompt_text: "Canonical rule.\n\n".repeat(200),
            references: vec![GuidanceReference {
                kind: "doc".into(),
                target: "ref.one".into(),
                note: Some("REFERENCE_NOTE_SENTINEL".into()),
            }],
            guidance_chapters: vec![GuidanceChapterDef {
                id: "test.chapter".into(),
                title: "Chapter".into(),
                summary: "CHAPTER_SUMMARY_SENTINEL".into(),
                body_markdown: "CHAPTER_BODY_SENTINEL".into(),
                ..Default::default()
            }],
            ..Default::default()
        });
        while let Ok(request) = receiver.recv() {
            handle_model_api_request(&mut world, request);
        }
    });
    let server = ModelApiServer::new(ModelApiRequestSender::new(sender));
    let welcome: AgentWelcome = server
        .negotiate_agent_session_tool(Parameters(AgentHello {
            task: Some("inspect the substrate".into()),
            ..Default::default()
        }))
        .await
        .unwrap()
        .into_typed()
        .unwrap();
    // Pointer cards are not obligations; the canonical contract is.
    for pointer in ["authoring_guidance:test.guidance", "doc:ref.one"] {
        assert!(
            !welcome
                .required_guidance_card_ids
                .iter()
                .any(|id| id == pointer),
            "{pointer} must not be a read obligation"
        );
    }
    assert!(welcome
        .required_guidance_card_ids
        .iter()
        .any(|id| id == "test.large.required"));

    let (pages, resources) = drain_guidance_packet(&server).await;
    let first = serde_json::to_vec(&pages[0]).unwrap().len();
    assert!(first <= PAGE_BYTES, "initial bootstrap {first} bytes");
    let document = serde_json::to_string(&pages).unwrap();
    // One canonical representation: no structured duplicate of the prompt,
    // no reference/chapter metadata, no development paths.
    assert_eq!(
        resources["guidance"],
        serde_json::json!({"guidance_id": "test.guidance", "version": 3,
            "prompt_text": "Canonical rule.\n\n".repeat(200)})
    );
    for sentinel in [
        "REFERENCE_NOTE_SENTINEL",
        "CHAPTER_SUMMARY_SENTINEL",
        "CHAPTER_BODY_SENTINEL",
        "component_structure",
        "/Users/dev/checkout",
    ] {
        assert!(
            !document.contains(sentinel),
            "{sentinel} leaked into bootstrap"
        );
    }
    // Each resource is delivered exactly once across the bootstrap pages.
    let mut seen = std::collections::HashMap::<(String, u64), usize>::new();
    for unit in pages
        .iter()
        .flat_map(|p| p["units"].as_array().unwrap().clone())
    {
        let key = (
            unit["key"].as_str().unwrap().to_owned(),
            unit["part"].as_u64().unwrap_or(1),
        );
        *seen.entry(key).or_default() += 1;
    }
    assert!(seen.values().all(|count| *count == 1), "{seen:?}");
    let state = server.guidance_state.snapshot().unwrap();
    assert_eq!(state.phase, GuidancePhase::Discover);
    assert_eq!(
        state.onboarding_metrics.guidance_requests as usize,
        pages.len()
    );
    assert_eq!(state.onboarding_metrics.duplicate_resource_bytes, 0);

    // Re-reading an inline card through its tool is measured as duplication
    // and cannot revoke the obligation, even when abandoned mid-way.
    let card_page: serde_json::Value = server
        .get_guidance_card_tool(Parameters(GetGuidanceCardRequest {
            card_id: "test.large.required".into(),
            cursor: None,
        }))
        .await
        .unwrap()
        .into_typed()
        .unwrap();
    assert_eq!(card_page["delivery_complete"], false);
    assert_eq!(
        server.guidance_state.snapshot().unwrap().phase,
        GuidancePhase::Discover
    );
    // The detail document satisfies the same contract obligation and does not
    // reset the bootstrap.
    server
        .get_authoring_guidance_tool(Parameters(GuidanceDeliveryRequest::default()))
        .await
        .unwrap();
    let state = server.guidance_state.snapshot().unwrap();
    assert_eq!(state.phase, GuidancePhase::Discover);
    assert!(state.onboarding_metrics.duplicate_resource_bytes > 0);

    // Manifest identities are exact and resolvable through their tools.
    let packet: AgentGuidancePacket = serde_json::from_value(pages[0].clone()).unwrap();
    for entry in &packet.manifest {
        let key = entry["key"].as_str().unwrap();
        assert_eq!(entry["sha256"], resource_digest(&resources[key]), "{key}");
        assert!(entry["retrieval"]["tool"].is_string(), "{key}");
    }
    drop(server);
    worker.await.unwrap();
}

/// A required resource the instance cannot serve is an explicit, actionable
/// blocking gap, not a failed bootstrap or a silently dropped obligation.
#[cfg(feature = "model-api")]
#[tokio::test]
async fn missing_required_card_is_an_explicit_blocking_gap() {
    use super::guidance_session::GuidancePhase;
    let (sender, receiver) = mpsc::channel();
    let worker = tokio::task::spawn_blocking(move || {
        let mut world = init_model_api_test_world();
        world.insert_resource(crate::plugins::authoring_guidance::AuthoringGuidance {
            guidance_id: "g".into(),
            version: 1,
            prompt_text: "Rule.".into(),
            ..Default::default()
        });
        while let Ok(request) = receiver.recv() {
            handle_model_api_request(&mut world, request);
        }
    });
    let server = ModelApiServer::new(ModelApiRequestSender::new(sender));
    server.guidance_state.start(
        "rev".into(),
        None,
        vec!["missing.card".into()],
        vec![],
        vec![],
    );
    let (pages, resources) = drain_guidance_packet(&server).await;
    assert!(resources.contains_key("guidance"));
    let packet: AgentGuidancePacket = serde_json::from_value(pages[0].clone()).unwrap();
    let gap = packet
        .manifest
        .iter()
        .find(|entry| entry["key"] == "card:missing.card")
        .expect("missing card stays in the manifest");
    assert_eq!(gap["available"], false);
    assert_eq!(gap["next_tool"], "report_harness_incident");
    let state = server.guidance_state.snapshot().unwrap();
    assert_eq!(state.phase, GuidancePhase::Bootstrap);
    let obligation = state
        .blocking_obligations
        .iter()
        .find(|o| o.id == "read-guidance-card:missing.card")
        .unwrap();
    assert!(obligation.reason.contains("report_harness_incident"));
    assert!(server
        .guidance_state
        .router_preflight("create_box")
        .is_some());
    drop(server);
    worker.await.unwrap();
}

/// Shared fixture for the onboarding-cost regressions below: a registry with
/// enough element classes to produce a gap list, several registered guidance
/// cards, two mandatory skills and a canonical contract.
#[cfg(feature = "model-api")]
fn onboarding_cost_world() -> World {
    use crate::capability_registry::{ElementClassDescriptor, ElementClassId};
    use crate::plugins::agent_skills::{AgentSkill, AgentSkillId, AgentSkillTrustLevel};
    use crate::plugins::authoring_guidance::{
        AuthoringGuidance, GuidanceCardInfo, GuidanceCardRegistry,
    };
    use crate::plugins::refinement::SemanticRole;

    let mut world = init_model_api_test_world();
    world.insert_resource(ModelApiRuntimeInfo {
        instance_id: "onboarding-cost".into(),
        app_name: "test".into(),
        pid: 1,
        http_host: "127.0.0.1".into(),
        http_port: 24844,
        http_url: "http://127.0.0.1:24844/mcp".into(),
        registry_path: String::new(),
        started_at_unix_ms: 1,
        requested_port: None,
    });
    let mut registry = CapabilityRegistry::default();
    for class in [
        "wall_assembly",
        "roof_system",
        "foundation_system",
        "window",
        "door",
        "floor_system",
        "rainwater_system",
        "terrain",
        "stair_system",
        "envelope_system",
    ] {
        registry.register_element_class(ElementClassDescriptor {
            id: ElementClassId(class.into()),
            label: class.into(),
            description: "test".into(),
            semantic_roles: vec![SemanticRole("primary_structure".into())],
            class_min_obligations: std::collections::HashMap::new(),
            class_min_promotion_critical_paths: std::collections::HashMap::new(),
            parameter_schema: json!({}),
        });
    }
    world.insert_resource(registry);
    let mut cards = GuidanceCardRegistry::default();
    for index in 0..9 {
        cards.insert(GuidanceCardInfo {
            id: format!("domain.card.{index}"),
            title: format!("Domain card {index}"),
            summary: "A registered capability guidance card summary.".into(),
            body_markdown: Some("Body paragraph.\n\n".repeat(40)),
            ..Default::default()
        });
    }
    world.insert_resource(cards);
    let mut skills = AgentSkillRegistry::default();
    for index in 0..2 {
        skills.insert(AgentSkill {
            id: AgentSkillId(format!("test.skill.{index}")),
            title: format!("Skill {index}"),
            summary: "Mandatory substrate procedure for terrain foundations".into(),
            // Untagged: these cost fixtures measure delivery of an always-
            // required set; task selection is covered in `guidance_relevance`.
            task_tags: vec![],
            must_read_at_bootstrap: true,
            body_markdown: "Follow the procedure.\n\n".repeat(60),
            trust_level: AgentSkillTrustLevel::Shipped,
            source_path: None,
            referenced_tool_ids: vec!["create_box".into()],
            required_tool_ids: vec![],
            forbidden_tool_ids: vec![],
            validation_tool_ids: vec!["run_validation_v2".into()],
            success_criteria: vec!["Rendered geometry inspected.".into()],
            stop_conditions: vec!["No curated path exists.".into()],
            screenshot_requirements: vec![],
            common_failure_modes: vec![],
            regression_prompt_ids: vec![],
            next_skill_ids: vec![],
        });
    }
    world.insert_resource(skills);
    world.insert_resource(AuthoringGuidance {
        guidance_id: "test.guidance".into(),
        version: 3,
        prompt_text: "Canonical rule.\n\n".repeat(400),
        ..Default::default()
    });
    world
}

/// Every string of `min_len` or more bytes that the value repeats, with the
/// bytes wasted by the repetitions.
#[cfg(feature = "model-api")]
fn repeated_long_strings(
    value: &serde_json::Value,
    min_len: usize,
) -> (std::collections::BTreeMap<String, usize>, usize) {
    fn walk(
        value: &serde_json::Value,
        min_len: usize,
        counts: &mut std::collections::BTreeMap<String, usize>,
    ) {
        match value {
            serde_json::Value::String(text) if text.len() >= min_len => {
                *counts.entry(text.clone()).or_default() += 1;
            }
            serde_json::Value::Array(items) => {
                items.iter().for_each(|item| walk(item, min_len, counts))
            }
            serde_json::Value::Object(fields) => fields
                .values()
                .for_each(|field| walk(field, min_len, counts)),
            _ => {}
        }
    }
    let mut counts = std::collections::BTreeMap::new();
    walk(value, min_len, &mut counts);
    counts.retain(|_, count| *count > 1);
    let wasted = counts
        .iter()
        .map(|(text, count)| text.len() * (count - 1))
        .sum();
    (counts, wasted)
}

/// TALOS-cyczbfsk (repair-loop evidence): `get_capability_snapshot` used to
/// re-advertise every must-read resource with no delivered/read state, so an
/// agent that had just completed the bootstrap packet fetched the same cards
/// again through `get_guidance_card`. Read state has one owner, and the
/// snapshot must project it.
#[cfg(feature = "model-api")]
#[tokio::test]
async fn capability_snapshot_does_not_readvertise_resources_already_read() {
    use super::guidance_session::{card_key, GuidancePhase};
    let (sender, receiver) = mpsc::channel();
    let worker = tokio::task::spawn_blocking(move || {
        let mut world = onboarding_cost_world();
        while let Ok(request) = receiver.recv() {
            handle_model_api_request(&mut world, request);
        }
    });
    let server = ModelApiServer::new(ModelApiRequestSender::new(sender));
    async fn snapshot_now(server: &ModelApiServer) -> CapabilitySnapshotInfo {
        server
            .get_capability_snapshot_tool(Parameters(CapabilitySnapshotRequest { expanded: false }))
            .await
            .unwrap()
            .into_typed()
            .unwrap()
    }

    let welcome: AgentWelcome = server
        .negotiate_agent_session_tool(Parameters(AgentHello {
            task: Some("author a small timber cottage with a gable roof".into()),
            ..Default::default()
        }))
        .await
        .unwrap()
        .into_typed()
        .unwrap();
    let required_cards = welcome.required_guidance_card_ids.clone();
    let required_skills = welcome
        .capability_snapshot
        .must_read_agent_skill_ids
        .clone();
    assert!(required_cards.len() >= 9, "{required_cards:?}");
    assert_eq!(required_skills.len(), 2);

    // Before the bootstrap nothing is read, so nothing may be hidden.
    let before = snapshot_now(&server).await;
    assert_eq!(before.must_read_guidance_card_ids, required_cards);
    assert_eq!(before.must_read_agent_skill_ids, required_skills);
    assert!(before.already_read_guidance_card_ids.is_empty());
    assert!(before.already_read_agent_skill_ids.is_empty());

    // After the packet every obligation is satisfied, and the snapshot says so
    // instead of asking for the same bytes again.
    let (_, resources) = drain_guidance_packet(&server).await;
    assert_eq!(
        server.guidance_state.snapshot().unwrap().phase,
        GuidancePhase::Discover
    );
    let after = snapshot_now(&server).await;
    assert!(
        after.must_read_guidance_card_ids.is_empty(),
        "already-delivered cards re-advertised as must-read: {:?}",
        after.must_read_guidance_card_ids
    );
    assert!(after.must_read_agent_skill_ids.is_empty());
    assert_eq!(after.already_read_guidance_card_ids, required_cards);
    assert_eq!(after.already_read_agent_skill_ids, required_skills);
    // Projecting read state transfers no guidance bytes a second time.
    let metrics = server.guidance_state.snapshot().unwrap().onboarding_metrics;
    assert_eq!(metrics.duplicate_resource_bytes, 0);

    // A newer revision of one resource re-opens exactly that obligation.
    let session = server
        .guidance_state
        .snapshot()
        .unwrap()
        .guidance_session_id;
    let changed = required_cards[0].clone();
    server
        .guidance_state
        .observe_revisions(
            Some(&session),
            [(card_key(&changed).as_str(), "sha256:newer-revision")],
        )
        .unwrap();
    let stale = snapshot_now(&server).await;
    assert_eq!(stale.must_read_guidance_card_ids, vec![changed.clone()]);
    assert!(!stale.already_read_guidance_card_ids.contains(&changed));
    assert_eq!(
        stale.already_read_guidance_card_ids.len(),
        required_cards.len() - 1
    );
    assert_eq!(
        server.guidance_state.snapshot().unwrap().phase,
        GuidancePhase::Bootstrap
    );

    // Re-reading that one card through its own tool closes it again, and the
    // snapshot stops advertising it without any caller assertion.
    let mut page: serde_json::Value = server
        .get_guidance_card_tool(Parameters(GetGuidanceCardRequest {
            card_id: changed.clone(),
            cursor: None,
        }))
        .await
        .unwrap()
        .into_typed()
        .unwrap();
    while page["delivery_complete"] == false {
        let arguments = serde_json::from_value(page["next_arguments"].clone()).unwrap();
        page = server
            .get_guidance_card_tool(Parameters(arguments))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
    }
    let healed = snapshot_now(&server).await;
    assert!(healed.must_read_guidance_card_ids.is_empty());
    assert!(healed.already_read_guidance_card_ids.contains(&changed));
    assert!(resources.contains_key(&card_key(&changed)));
    drop(server);
    worker.await.unwrap();
}

/// TALOS-cyczbfsk (repair-loop evidence): the negotiation hello carried the
/// same prose many times over — the corpus-gap route once per gap, and the
/// session invariants and the per-obligation instruction once per item.
/// Identical knowledge must be stated once per response.
#[cfg(feature = "model-api")]
#[tokio::test]
async fn negotiation_hello_states_shared_metadata_once() {
    let (sender, receiver) = mpsc::channel();
    let worker = tokio::task::spawn_blocking(move || {
        let mut world = onboarding_cost_world();
        while let Ok(request) = receiver.recv() {
            handle_model_api_request(&mut world, request);
        }
    });
    let server = ModelApiServer::new(ModelApiRequestSender::new(sender));
    let response: serde_json::Value = server
        .negotiate_agent_session_tool(Parameters(AgentHello {
            task: Some("author a small timber cottage with a gable roof".into()),
            ..Default::default()
        }))
        .await
        .unwrap()
        .into_typed()
        .unwrap();
    let total = serde_json::to_vec(&response).unwrap().len();
    let (repeated, wasted) = repeated_long_strings(&response, 60);
    eprintln!("negotiate hello: {total} bytes, {wasted} duplicated");
    for (text, count) in &repeated {
        eprintln!("  x{count} {}", &text[..60.min(text.len())]);
    }
    // The one legitimate repeat is the session revision anchor, which both the
    // refresh contract and the live guidance state pin.
    assert!(
        wasted <= 256,
        "{wasted} bytes of duplicated prose in the hello: {:?}",
        repeated.keys().collect::<Vec<_>>()
    );
    assert!(total <= 20_000, "negotiation hello is {total} bytes");

    // The corpus-gap route is stated once for the whole gap list, and no
    // routing knowledge was dropped in the process.
    let snapshot: CapabilitySnapshotInfo =
        serde_json::from_value(response["capability_snapshot"].clone()).unwrap();
    assert!(snapshot.no_curated_paths.len() >= 2);
    let route = snapshot
        .curated_gap_route
        .as_ref()
        .expect("a gap list carries its shared route");
    assert_eq!(route.applies_to, "no_curated_paths");
    assert_eq!(route.suggested_next_tool, "request_corpus_expansion");
    assert!(!route.gap_record_is_terminal);
    assert!(route
        .required_next_tools
        .iter()
        .any(|tool| tool == "get_harness_incident_status"));
    assert!(route
        .completion_criteria
        .iter()
        .any(|criterion| criterion.contains("a grounding passage does not close")));
    assert!(route
        .guidance_card_id_fields
        .iter()
        .any(|field| field == "must_read_guidance_card_ids"));
    for gap in &snapshot.no_curated_paths {
        assert!(!gap.element_class.is_empty());
        assert_eq!(gap.suggested_next_tool, route.suggested_next_tool);
        assert!(gap.required_next_tools.is_empty(), "{gap:?}");
        assert!(gap.completion_criteria.is_empty(), "{gap:?}");
        assert!(gap.guidance_card_ids.is_empty(), "{gap:?}");
    }
    // A single gap, served as its own response, still routes inline.
    let discovery: CuratedPathDiscoveryInfo = server
        .discover_curated_paths_tool(Parameters(CuratedPathDiscoveryRequest {
            path_kind: Some("recipe".into()),
            element_class: Some("roof_system".into()),
            query: None,
            context: json!({"target_state": "Constructible"}),
        }))
        .await
        .unwrap()
        .into_typed()
        .unwrap();
    let gap = discovery
        .no_curated_path
        .expect("a missing recipe path is first-class");
    assert_eq!(gap.required_next_tools, route.required_next_tools);
    assert_eq!(gap.completion_criteria, route.completion_criteria);

    // The invariants are stated once; the embedded live state omits them.
    assert!(!response["required_invariants"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(response["guidance_state"]["required_invariants"].is_null());
    let typed: AgentWelcome = serde_json::from_value(response.clone()).unwrap();
    assert!(typed
        .guidance_state
        .as_ref()
        .unwrap()
        .required_invariants
        .is_empty());
    // `get_agent_guidance_state` remains self-contained for rehydration.
    let live: serde_json::Value = server
        .get_agent_guidance_state_tool(Parameters(GuidanceStateRequest::default()))
        .await
        .unwrap()
        .into_typed()
        .unwrap();
    assert_eq!(
        live["required_invariants"], response["required_invariants"],
        "the live state must stay usable without the welcome"
    );
    drop(server);
    worker.await.unwrap();
}

/// TALOS-cyczbfsk: a contract's "read X before authoring" is data the ledger
/// owns. It is listed in the manifest by identity, gates mutation (not
/// bootstrap or discovery), is satisfied by one complete read, and an
/// unservable declaration is an explicit blocking gap.
#[cfg(feature = "model-api")]
#[tokio::test]
async fn mutation_prerequisites_are_ledger_owned_and_gate_only_mutation() {
    use super::guidance_session::GuidancePhase;
    use crate::plugins::authoring_guidance::{
        AuthoringGuidance, GuidanceChapterDef, MutationPrerequisiteCards,
    };
    let (sender, receiver) = mpsc::channel();
    let worker = tokio::task::spawn_blocking(move || {
        let mut world = init_model_api_test_world();
        world.insert_resource(ModelApiRuntimeInfo {
            instance_id: "prerequisites".into(),
            app_name: "test".into(),
            pid: 1,
            http_host: "127.0.0.1".into(),
            http_port: 24844,
            http_url: "http://127.0.0.1:24844/mcp".into(),
            registry_path: String::new(),
            started_at_unix_ms: 1,
            requested_port: None,
        });
        world.insert_resource(AuthoringGuidance {
            guidance_id: "g".into(),
            version: 1,
            prompt_text: "Before authoring read test.chapter.start.".into(),
            guidance_chapters: vec![GuidanceChapterDef {
                id: "test.chapter.start".into(),
                title: "Start".into(),
                body_markdown: "Start here.\n\n".repeat(2000),
                ..Default::default()
            }],
            ..Default::default()
        });
        let mut prerequisites = MutationPrerequisiteCards::default();
        prerequisites.require("test.chapter.start");
        prerequisites.require("test.chapter.missing");
        world.insert_resource(prerequisites);
        while let Ok(request) = receiver.recv() {
            handle_model_api_request(&mut world, request);
        }
    });
    let server = ModelApiServer::new(ModelApiRequestSender::new(sender));
    let welcome: AgentWelcome = server
        .negotiate_agent_session_tool(Parameters(AgentHello::default()))
        .await
        .unwrap()
        .into_typed()
        .unwrap();
    assert_eq!(
        welcome
            .capability_snapshot
            .must_read_before_mutation_card_ids,
        vec![
            "test.chapter.missing".to_string(),
            "test.chapter.start".to_string()
        ]
    );
    let (pages, resources) = drain_guidance_packet(&server).await;
    // Listed by identity, never inlined into the bootstrap.
    assert!(!resources.contains_key("card:test.chapter.start"));
    let packet: AgentGuidancePacket = serde_json::from_value(pages[0].clone()).unwrap();
    let entry = |key: &str| {
        packet
            .manifest
            .iter()
            .find(|e| e["key"] == key)
            .cloned()
            .unwrap()
    };
    let start = entry("card:test.chapter.start");
    assert_eq!(start["required_before"], "first_model_mutation");
    assert_eq!(start["retrieval"]["tool"], "get_guidance_card");
    assert_eq!(entry("card:test.chapter.missing")["available"], false);
    let state = server.guidance_state.snapshot().unwrap();
    assert_eq!(state.phase, GuidancePhase::Prepare);
    assert!(server
        .guidance_state
        .router_preflight("create_box")
        .is_some());
    assert!(server
        .guidance_state
        .router_preflight("discover_curated_paths")
        .is_none());
    let missing = state
        .blocking_obligations
        .iter()
        .find(|o| o.id == "read-before-mutation:test.chapter.missing")
        .unwrap();
    assert!(missing.reason.contains("report_harness_incident"));

    // Reading the served card completely satisfies its obligation.
    let mut request = GetGuidanceCardRequest {
        card_id: "test.chapter.start".into(),
        cursor: None,
    };
    loop {
        let page: serde_json::Value = server
            .get_guidance_card_tool(Parameters(request.clone()))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        if page["delivery_complete"] != false {
            break;
        }
        request = serde_json::from_value(page["next_arguments"].clone()).unwrap();
    }
    let state = server.guidance_state.snapshot().unwrap();
    assert!(state
        .satisfied_obligations
        .iter()
        .any(|o| o == "before-mutation-card:test.chapter.start"));
    // The unservable declaration still blocks mutation explicitly.
    assert_eq!(state.phase, GuidancePhase::Prepare);
    assert!(server
        .guidance_state
        .router_preflight("create_box")
        .is_some());
    drop(server);
    worker.await.unwrap();
}

/// TALOS-cyczbfsk: reference-passage records (no procedure or validation
/// tools) are not listed or recommended as agent skills by default; they stay
/// reachable explicitly. Structural rule, no domain vocabulary.
#[cfg(feature = "model-api")]
#[tokio::test]
async fn reference_passage_records_do_not_crowd_skill_discovery() {
    use crate::plugins::agent_skills::{
        AgentSkill, AgentSkillId, AgentSkillRegistry, AgentSkillTrustLevel,
    };
    let skill = |id: &str, procedure: bool| AgentSkill {
        id: AgentSkillId(id.into()),
        title: id.into(),
        summary: format!("{id} roof truss guidance"),
        task_tags: vec!["roof".into(), "truss".into()],
        must_read_at_bootstrap: false,
        referenced_tool_ids: if procedure {
            vec!["discover_curated_paths".into()]
        } else {
            vec![]
        },
        required_tool_ids: if procedure {
            vec!["get_capability_snapshot".into()]
        } else {
            vec![
                "search_corpus_knowledge".into(),
                "lookup_source_passage".into(),
            ]
        },
        forbidden_tool_ids: vec![],
        validation_tool_ids: if procedure {
            vec!["run_validation_v2".into()]
        } else {
            vec![]
        },
        success_criteria: if procedure {
            vec!["Validates.".into()]
        } else {
            vec![]
        },
        stop_conditions: vec![],
        screenshot_requirements: vec![],
        common_failure_modes: vec![],
        regression_prompt_ids: vec![],
        next_skill_ids: vec![],
        body_markdown: "Body.".into(),
        trust_level: AgentSkillTrustLevel::Shipped,
        source_path: None,
    };
    let (sender, receiver) = mpsc::channel();
    let worker = tokio::task::spawn_blocking(move || {
        let mut world = init_model_api_test_world();
        world.insert_resource(ModelApiRuntimeInfo {
            instance_id: "references".into(),
            app_name: "test".into(),
            pid: 1,
            http_host: "127.0.0.1".into(),
            http_port: 24845,
            http_url: "http://127.0.0.1:24845/mcp".into(),
            registry_path: String::new(),
            started_at_unix_ms: 1,
            requested_port: None,
        });
        let mut registry = AgentSkillRegistry::default();
        registry.insert(skill("test.procedure.roof", true));
        registry.insert(skill("test.reference.site_handling", false));
        world.insert_resource(registry);
        while let Ok(request) = receiver.recv() {
            handle_model_api_request(&mut world, request);
        }
    });
    let server = ModelApiServer::new(ModelApiRequestSender::new(sender));
    let ids = |result: &rmcp::model::CallToolResult| -> Vec<String> {
        let text = result.content[0].as_text().unwrap().text.clone();
        serde_json::from_str::<Vec<serde_json::Value>>(&text)
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let listed = server
        .list_agent_skills_tool(Parameters(ListAgentSkillsRequest::default()))
        .await
        .unwrap();
    assert_eq!(ids(&listed), vec!["test.procedure.roof".to_string()]);
    let note = listed
        .content
        .last()
        .unwrap()
        .as_text()
        .unwrap()
        .text
        .clone();
    assert!(
        note.contains("1 reference-passage record") && note.contains("search_corpus_knowledge")
    );
    let all = server
        .list_agent_skills_tool(Parameters(ListAgentSkillsRequest {
            include_references: true,
            ..Default::default()
        }))
        .await
        .unwrap();
    assert_eq!(ids(&all).len(), 2);
    let welcome: AgentWelcome = server
        .negotiate_agent_session_tool(Parameters(AgentHello {
            task: Some("author a roof truss".into()),
            ..Default::default()
        }))
        .await
        .unwrap()
        .into_typed()
        .unwrap();
    let recommended: Vec<_> = welcome
        .recommended_agent_skills
        .iter()
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(recommended, vec!["test.procedure.roof"]);
    drop(server);
    worker.await.unwrap();
}

/// TALOS-cyczbfsk: twelve recipe paths with large parameter schemas must not
/// make the discovery response unbounded. The top-ranked paths keep their
/// schema inline; every other one carries a route that returns exactly the
/// omitted parameters, and executable/next-tool semantics are unchanged.
#[cfg(feature = "model-api")]
#[test]
fn discovery_bounds_recipe_parameter_detail_with_exact_routes() {
    use crate::capability_registry::{
        ElementClassId, GenerateOutput, RecipeFamilyDescriptor, RecipeFamilyId, RecipeParameter,
    };
    use crate::plugins::refinement::RefinementState;

    let mut world = init_model_api_test_world();
    for index in 0..12 {
        world
            .resource_mut::<CapabilityRegistry>()
            .register_recipe_family(RecipeFamilyDescriptor {
                id: RecipeFamilyId(format!("bounded_recipe_{index:02}")),
                target_class: ElementClassId("building".into()),
                label: format!("Bounded recipe {index} {}", "with a long label ".repeat(12)),
                description: "size fixture".into(),
                parameters: (0..12)
                    .map(|parameter| RecipeParameter {
                        name: format!("driver_{parameter:02}_mm"),
                        value_schema: json!({
                            "type": "number",
                            "minimum": 0,
                            "description": "a driver with a realistic description length",
                        }),
                        default: Some(json!(1000 + parameter)),
                    })
                    .collect(),
                supported_refinement_levels: vec![RefinementState::Schematic],
                obligation_specializations: Default::default(),
                promotion_critical_path_specializations: Default::default(),
                generate: std::sync::Arc::new(|_, _| Ok(GenerateOutput::default())),
            });
    }
    let discovery = handle_discover_curated_paths(
        &world,
        CuratedPathDiscoveryRequest {
            path_kind: Some("recipe".into()),
            element_class: None,
            query: Some("author a bounded recipe".into()),
            context: json!({ "target_state": "Schematic" }),
        },
    )
    .expect("discovery succeeds");
    let rankings = &discovery.recipe_rankings;
    assert_eq!(rankings.len(), 12);
    assert_eq!(discovery.suggested_next_tool, "instantiate_recipe");
    assert!(discovery.no_curated_path.is_none());

    let families = handle_list_recipe_families_with_options(&world, None, true);
    let mut reconstructed = Vec::new();
    for (rank, ranking) in rankings.iter().enumerate() {
        assert!(ranking.executable, "{ranking:?}");
        assert_eq!(
            ranking.execution_path.as_deref(),
            Some("instantiate_recipe")
        );
        assert!(ranking.how_to_instantiate.contains("instantiate_recipe"));
        assert!(ranking.how_to_instantiate.contains(&ranking.id));
        let mut full = ranking.clone();
        if rank < DISCOVERY_RECIPE_PARAMETER_DETAIL_LIMIT {
            assert_eq!(ranking.parameters.len(), 12, "top paths keep the schema");
            assert!(ranking.omitted_detail.is_none());
            assert!(ranking.label.chars().count() > DISCOVERY_COMPACT_LABEL_CHARS);
        } else {
            assert!(ranking.parameters.is_empty(), "{ranking:?}");
            let omitted = ranking
                .omitted_detail
                .as_ref()
                .expect("an omitted schema names its route");
            assert_eq!(omitted.parameter_count, 12);
            assert_eq!(omitted.fields, vec!["parameters", "label"]);
            assert_eq!(
                ranking.label.chars().count(),
                DISCOVERY_COMPACT_LABEL_CHARS + 1
            );
            assert_eq!(omitted.retrieve.tool, "list_recipe_families");
            assert_eq!(
                omitted.retrieve.arguments,
                json!({ "family_id": ranking.id })
            );
            assert!(ranking
                .how_to_instantiate
                .contains("omitted_detail.retrieve"));
            assert!(!ranking.how_to_instantiate.contains("driver_00_mm"));
            // The route, as the list_recipe_families tool filters it, returns
            // exactly one family with the omitted parameters.
            let routed: Vec<_> = families
                .iter()
                .filter(|family| family.id == ranking.id && !family.is_session_draft)
                .collect();
            assert_eq!(routed.len(), 1);
            assert_eq!(routed[0].parameters.len(), omitted.parameter_count);
            assert!(routed[0]
                .label
                .starts_with(ranking.label.trim_end_matches('…')));
            full.parameters = routed[0].parameters.clone();
            full.label = routed[0].label.clone();
            full.omitted_detail = None;
        }
        reconstructed.push(full);
    }
    let bounded_bytes = serde_json::to_vec(&discovery).unwrap().len();
    let full_rankings_bytes = serde_json::to_vec(&reconstructed).unwrap().len();
    assert!(
        bounded_bytes < 15_000,
        "bounded recipe discovery must stay under budget: {bounded_bytes} bytes"
    );
    assert!(
        full_rankings_bytes > 2 * serde_json::to_vec(rankings).unwrap().len(),
        "the bound must remove most per-entry schema bytes ({full_rankings_bytes} full)"
    );
}

/// TALOS-cyczbfsk: `list_recipe_families { family_id }` is the exact retrieval
/// route for an omitted parameter schema.
#[cfg(feature = "model-api")]
#[tokio::test]
async fn list_recipe_families_filters_by_family_id() {
    use crate::capability_registry::{
        ElementClassId, GenerateOutput, RecipeFamilyDescriptor, RecipeFamilyId,
    };
    use crate::plugins::refinement::RefinementState;
    let (sender, receiver) = mpsc::channel();
    let worker = tokio::task::spawn_blocking(move || {
        let mut world = init_model_api_test_world();
        for id in ["first_family", "second_family"] {
            world
                .resource_mut::<CapabilityRegistry>()
                .register_recipe_family(RecipeFamilyDescriptor {
                    id: RecipeFamilyId(id.into()),
                    target_class: ElementClassId("building".into()),
                    label: id.into(),
                    description: "filter fixture".into(),
                    parameters: Vec::new(),
                    supported_refinement_levels: vec![RefinementState::Schematic],
                    obligation_specializations: Default::default(),
                    promotion_critical_path_specializations: Default::default(),
                    generate: std::sync::Arc::new(|_, _| Ok(GenerateOutput::default())),
                });
        }
        while let Ok(request) = receiver.recv() {
            handle_model_api_request(&mut world, request);
        }
    });
    let server = ModelApiServer::new(ModelApiRequestSender::new(sender));
    let list = |family_id: Option<&str>| {
        server.list_recipe_families_tool(Parameters(ListRecipeFamiliesRequest {
            element_class: None,
            family_id: family_id.map(str::to_string),
            include_session_drafts: false,
        }))
    };
    let one: Vec<RecipeFamilyInfo> = list(Some("second_family"))
        .await
        .unwrap()
        .into_typed()
        .unwrap();
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].id, "second_family");
    let all: Vec<RecipeFamilyInfo> = list(None).await.unwrap().into_typed().unwrap();
    assert!(all.iter().any(|family| family.id == "first_family"));
    let none: Vec<RecipeFamilyInfo> = list(Some("missing")).await.unwrap().into_typed().unwrap();
    assert!(none.is_empty());
    drop(server);
    worker.await.unwrap();
}

/// TALOS-cyczbfsk: sections repeated across path kinds are full only in their
/// owning kind and explicitly compact elsewhere. No kind silently drops an
/// entry, non-executable entries still say so, and gap routing is unchanged.
#[cfg(feature = "model-api")]
#[test]
fn discovery_repeats_shared_sections_compactly_with_owner_routes() {
    use crate::curation::provenance::{Confidence, Lineage, Provenance};
    use crate::curation::{
        CuratedManifest, CuratedManifestRegistry, CurationMeta, ManifestKindId, Scope, Trust,
    };
    use crate::plugins::refinement::AgentId;
    use crate::relational::{
        component::ComponentParams,
        registry::{ParametricPlacementContract, ParametricRegistry, ParametricTypeDef},
        transform::TransformBindings,
    };

    let mut world = init_model_api_test_world();
    let mut parametrics = ParametricRegistry::default();
    parametrics.register(ParametricTypeDef {
        id: "test.roof.system.derived".into(),
        label: "Derived Roof System".into(),
        params: ComponentParams::default(),
        driver_units: Default::default(),
        defaults: Default::default(),
        derivations: Default::default(),
        transform: TransformBindings::default(),
        public: true,
        representation: None,
    });
    parametrics.register_placement_contract(
        "test.roof.system.derived",
        ParametricPlacementContract {
            driver_anchored_translation_axes: Default::default(),
            guidance: "anchor at the eave line".into(),
        },
    );
    world.insert_resource(parametrics);
    let mut manifests = CuratedManifestRegistry::default();
    for name in ["roof_pattern_a", "roof_pattern_b"] {
        let kind = ManifestKindId::new("assembly_pattern.v2");
        manifests.insert(CuratedManifest {
            meta: CurationMeta::new(
                CuratedManifest::asset_id_for(&kind, name),
                CuratedManifest::asset_kind(),
                Provenance {
                    author: AgentId("test".into()),
                    confidence: Confidence::High,
                    lineage: Lineage::Freeform,
                    rationale: None,
                    jurisdiction: None,
                    catalog_dependencies: Vec::new(),
                    evidence: Vec::new(),
                },
            )
            .with_scope(Scope::Project)
            .with_trust(Trust::Draft),
            manifest_kind: kind,
            body: json!({ "label": name, "target_classes": ["roof_system"], "slots": [] }),
        });
    }
    world.insert_resource(manifests);

    let discover = |kind: &str| {
        handle_discover_curated_paths(
            &world,
            CuratedPathDiscoveryRequest {
                path_kind: Some(kind.into()),
                element_class: Some("roof_system".into()),
                query: Some("gable roof".into()),
                context: json!({ "target_state": "Constructible" }),
            },
        )
        .expect("discovery succeeds")
    };
    let recipe = discover("recipe");
    let parametric = discover("parametric");
    let section = |info: &CuratedPathDiscoveryInfo, name: &str| {
        info.compact_sections
            .iter()
            .find(|section| section.section == name)
            .cloned()
    };

    // Owners serve full entries and no section reference for themselves.
    assert!(section(&recipe, "curated_assets").is_none());
    assert_eq!(recipe.curated_assets.len(), 2);
    assert!(recipe
        .curated_assets
        .iter()
        .all(|asset| !asset.how_to_use.is_empty() && !asset.target_types.is_empty()));
    assert!(section(&parametric, "parametric_types").is_none());
    let full_type = &parametric.parametric_types[0];
    assert!(full_type.placement_contract.is_some());

    // The recipe probe repeats parametric types compactly, keeping identity,
    // executability and the derivation-only warning.
    let compact_type = &recipe.parametric_types[0];
    assert_eq!(compact_type.id, full_type.id);
    assert_eq!(compact_type.executable, full_type.executable);
    assert!(compact_type.placement_contract.is_none());
    assert!(compact_type.how_to_use.contains("cannot emit geometry"));
    let types_ref = section(&recipe, "parametric_types").expect("explicit compact section");
    assert_eq!(types_ref.owner_path_kind, "parametric");
    assert_eq!(types_ref.entries, 1);
    assert_eq!(types_ref.retrieve.tool, "discover_curated_paths");
    assert_eq!(
        types_ref.retrieve.arguments,
        json!({
            "path_kind": "parametric",
            "element_class": "roof_system",
            "query": "gable roof",
            "context": { "target_state": "Constructible" },
        })
    );

    let owner_ids: Vec<_> = recipe.curated_assets.iter().map(|a| &a.asset_id).collect();
    // The parametric kind keeps its own stricter applicability filter, so its
    // compact entries are a subset of the owner's; with none left there is no
    // section to reference.
    assert!(discover("parametric")
        .curated_assets
        .iter()
        .all(|asset| owner_ids.contains(&&asset.asset_id)));
    for kind in ["definition", "prior"] {
        let info = discover(kind);
        let assets_ref = section(&info, "curated_assets").expect("explicit compact section");
        assert_eq!(assets_ref.owner_path_kind, "recipe");
        assert_eq!(assets_ref.entries, info.curated_assets.len());
        assert_eq!(assets_ref.retrieve.arguments["path_kind"], "recipe");
        assert!(assets_ref.note.contains("not executable"));
        let ids: Vec<_> = info.curated_assets.iter().map(|a| &a.asset_id).collect();
        assert_eq!(ids, owner_ids, "{kind} must not silently drop entries");
        for asset in &info.curated_assets {
            assert!(!asset.executable);
            assert!(asset.how_to_use.is_empty() && asset.target_types.is_empty());
            let encoded = serde_json::to_value(asset).unwrap();
            assert!(encoded.get("how_to_use").is_none(), "{encoded}");
        }
    }

    // Gap routing still comes from the full entries.
    assert!(recipe.no_curated_path.is_some());
    assert!(parametric.no_curated_path.is_some());
    assert_eq!(recipe.suggested_next_tool, "request_corpus_expansion");
}

#[cfg(feature = "model-api")]
#[test]
fn native_factory_creation_schemas_are_discoverable_and_match_profile_parsers() {
    use crate::plugins::modeling::profile::{ProfileRevolve, ProfileSweep};
    let mut registry = CapabilityRegistry::default();
    registry.register_factory(PrimitiveFactory::<ProfileExtrusion>::new());
    registry.register_factory(PrimitiveFactory::<ProfileSweep>::new());
    registry.register_factory(PrimitiveFactory::<ProfileRevolve>::new());
    registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
    let mut world = World::new();
    world.insert_resource(registry);
    world.insert_resource(ElementIdAllocator::default());
    let profile = json!({"start":[0.,0.],"segments":[{"seg":"line_to","to":[2.,0.]},{"seg":"line_to","to":[2.,3.]},{"seg":"line_to","to":[0.,3.]}]});
    fn check_refs(node: &Value, root: &Value) {
        match node {
            Value::Object(values) => {
                if let Some(Value::String(reference)) = values.get("$ref") {
                    assert!(reference.starts_with('#'));
                    assert!(root.pointer(&reference[1..]).is_some(), "{reference}");
                }
                for value in values.values() {
                    check_refs(value, root);
                }
            }
            Value::Array(values) => {
                for value in values {
                    check_refs(value, root);
                }
            }
            _ => (),
        }
    }
    for (name, fields) in [
        ("profile_extrusion", json!({"height":1.})),
        ("profile_sweep", json!({"path":[[0.,0.,0.],[0.,2.,0.]]})),
        ("profile_revolve", json!({"angle":1.5,"segments":8})),
    ] {
        let reply = document_dispatch::execute(
            &mut world,
            "get_entity_creation_schema",
            json!({"entity_type":name}),
            false,
        )
        .unwrap();
        assert_eq!(reply["next_tool"], "create_entity");
        let schema = &reply["payload_schema"];
        assert_eq!(schema["properties"]["type"]["const"], name);
        for required in ["type", "centre", "profile"] {
            assert!(schema["required"]
                .as_array()
                .unwrap()
                .contains(&json!(required)));
        }
        check_refs(schema, schema);
        let mut request = json!({"type":name,"centre":[0.,0.,0.],"profile":profile});
        request
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        let factory = world
            .resource::<CapabilityRegistry>()
            .factory_for(name)
            .unwrap();
        let snapshot = factory.from_create_request(&world, &request).unwrap();
        assert_eq!(snapshot.type_name(), name);
        request.as_object_mut().unwrap().remove("profile");
        assert!(factory.from_create_request(&world, &request).is_err());
    }
    for name in ["unknown", "box"] {
        assert!(
            document_dispatch::execute(
                &mut world,
                "get_entity_creation_schema",
                json!({"entity_type":name}),
                false,
            )
            .is_err(),
            "unsupported schemas must be MCP errors, not successful Result envelopes"
        );
    }
    assert!(handle_entity_creation_schema(&world, "unknown".into()).is_err());
    assert!(handle_entity_creation_schema(&world, "box".into())
        .unwrap_err()
        .contains("CreationSchemaUnavailable"));
}

#[cfg(feature = "model-api")]
#[test]
fn occurrence_summary_and_framing_exclude_definition_preview() {
    use crate::plugins::definition_preview_scene::PreviewOnly;
    let mut world = init_model_api_test_world();
    let definition = handle_create_definition(&mut world, make_rect_extrusion_request()).unwrap();
    let id = handle_place_occurrence(
        &mut world,
        json!({"definition_id":definition.definition_id,"offset":[10.0,5.0,3.0]}),
    )
    .unwrap();
    let preview = handle_place_occurrence(
        &mut world,
        json!({"definition_id":definition.definition_id,"offset":[0.0,-100.0,0.0]}),
    )
    .unwrap();
    let preview_entity = find_entity_by_element_id_readonly(&world, ElementId(preview)).unwrap();
    world.entity_mut(preview_entity).insert(PreviewOnly);
    let bounds =
        crate::plugins::modeling::occurrence::occurrence_generated_bounds(&world, ElementId(id))
            .unwrap();
    let summary = model_summary(&world);
    assert_eq!(summary.entity_counts.get("occurrence"), Some(&1));
    let reported = summary.bounding_box.unwrap();
    assert_eq!(reported.min, bounds.min.to_array());
    assert_eq!(reported.max, bounds.max.to_array());
    assert_eq!(authored_model_bounds(&world), Some(bounds));
}

#[cfg(feature = "model-api")]
#[test]
fn definition_mcp_schema_exposes_canonical_nested_values() {
    let tools = super::server::profile_tool_catalog().router.list_all();
    let schema = &tools
        .iter()
        .find(|t| t.name == "definition.create")
        .unwrap()
        .input_schema;
    let properties = schema["properties"].as_object().unwrap();
    assert!(properties.contains_key("body"));
    assert!(properties["parameters"].to_string().contains("array"));
    assert!(schema["$defs"]
        .as_object()
        .unwrap()
        .contains_key("DefinitionBody"));
    assert!(schema["$defs"]
        .as_object()
        .unwrap()
        .contains_key("ParameterDef"));
    let place = &tools
        .iter()
        .find(|t| t.name == "occurrence.place")
        .unwrap()
        .input_schema;
    assert!(place["properties"]["overrides"]
        .to_string()
        .contains("object"));
    assert!(place["properties"]["offset"].to_string().contains("array"));
}

#[cfg(feature = "model-api")]
#[test]
fn released_asset_discovery_replaces_stale_local_execution_advice() {
    let mut response = serde_json::json!({"suggested_next_tool":"definition.instantiate_hosted", "no_curated_path":{"reason":"not installed"}});
    let args =
        serde_json::json!({"asset_id":"synthetic.shared-library", "content_hash":"a".repeat(64)});
    server::released_knowledge_action(
        &mut response,
        &[serde_json::json!({
            "asset":{"title":"Synthetic component", "summary":"Unit fixture"}, "arguments":args
        })],
    );
    assert!(response["no_curated_path"].is_null());
    assert_eq!(response["suggested_next_tool"], "get_knowledge_asset");
    assert_eq!(response["suggested_next_arguments"], args);
    assert_eq!(
        response["action_required"]["candidates"][0]["install_tool"],
        "install_knowledge_asset"
    );
    let before = response.clone();
    server::released_knowledge_action(&mut response, &[]);
    assert_eq!(response, before);
}

#[cfg(feature = "model-api")]
mod provisional_refinement;

// ---------------------------------------------------------------------------
// Generic export commands must be agent-invocable without a native chooser.
// ---------------------------------------------------------------------------

#[cfg(feature = "model-api")]
mod export_command_agent_invocation {
    use super::*;
    use crate::{
        capability_registry::CapabilityRegistry,
        plugins::{
            camera::{CameraProjectionMode, OrbitCamera},
            definition_preview_scene::PreviewOnly,
            drawing_export::DrawingExportPlugin,
            identity::ElementId,
            native_dialog::{has_pending_dialog, is_non_interactive},
        },
    };
    use bevy::{asset::RenderAssetUsages, mesh::PrimitiveTopology};

    const EXPORT_COMMANDS: [&str; 5] = [
        "core.export_drawing",
        "core.export_drawing_png",
        "core.export_drawing_pdf",
        "core.export_drawing_svg",
        "core.export_drawing_dxf",
    ];

    fn export_world() -> App {
        let mut app = App::new();
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
        app.insert_resource(registry)
            .init_resource::<Assets<Mesh>>()
            .init_resource::<DocumentState>()
            .init_resource::<crate::plugins::drafting::workspace::DraftingWorkspaceState>()
            .init_resource::<crate::plugins::command_registry::CommandRegistry>()
            .init_resource::<History>()
            .init_resource::<PendingCommandQueue>()
            .init_resource::<ElementIdAllocator>()
            .add_plugins((crate::plugins::commands::CommandPlugin, DrawingExportPlugin));
        let world = app.world_mut();
        world.register_component::<PreviewOnly>();
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![[-1.0f32, -1.0, 0.0], [1.0, -1.0, 0.0], [0.0, 1.0, 0.0]],
        );
        let handle = world.resource_mut::<Assets<Mesh>>().add(mesh);
        world.spawn((
            ElementId(1),
            BoxPrimitive {
                centre: Vec3::ZERO,
                half_extents: Vec3::splat(1.0),
            },
            ShapeRotation::default(),
            Mesh3d(handle),
            GlobalTransform::IDENTITY,
            Visibility::Visible,
        ));
        let orbit = OrbitCamera {
            projection_mode: CameraProjectionMode::Isometric,
            radius: 10.0,
            ..default()
        };
        world.spawn((
            orbit,
            GlobalTransform::from(Transform::from_xyz(0.0, 0.0, 10.0)),
            Projection::Orthographic(OrthographicProjection {
                area: Rect::new(-2.0, -2.0, 2.0, 2.0),
                ..OrthographicProjection::default_3d()
            }),
        ));
        app
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "talos3d-export-cmd-{}-{}",
            std::process::id(),
            name
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn export_commands_declare_path_parameter() {
        let app = export_world();
        let schema = app
            .world()
            .resource::<crate::plugins::command_registry::CommandRegistry>()
            .export_schema();
        let text = serde_json::to_string(&schema).expect("schema serializes");
        for id in EXPORT_COMMANDS {
            let entry = schema
                .as_array()
                .and_then(|all| all.iter().find(|c| c["id"] == id))
                .unwrap_or_else(|| panic!("{id} missing from schema: {text}"));
            assert_eq!(
                entry["parameters"]["properties"]["path"]["type"], "string",
                "{id} must declare a string `path` parameter"
            );
        }
    }

    #[test]
    fn invoke_without_path_returns_structured_error_and_opens_no_dialog() {
        let mut app = export_world();
        let world = app.world_mut();
        for id in EXPORT_COMMANDS {
            let err = handle_invoke_command(world, id, json!({}))
                .expect_err("agent invocation without a path must fail");
            assert!(
                err.starts_with("path_required") || err.contains("Drafting"),
                "{id}: unexpected error {err}"
            );
            assert!(!has_pending_dialog(world), "{id} opened a chooser");
            assert!(!is_non_interactive(world), "marker leaked after {id}");
        }
        // The generic and non-gated commands must specifically report path_required.
        for id in ["core.export_drawing", "core.export_drawing_svg"] {
            let err = handle_invoke_command(world, id, json!({})).expect_err("error");
            assert!(err.starts_with("path_required"), "{id}: {err}");
        }
    }

    #[test]
    fn invoke_with_path_writes_file_without_dialog() {
        let mut app = export_world();
        let world = app.world_mut();
        let dir = scratch("write");
        for (id, ext, magic) in [
            ("core.export_drawing_svg", "svg", "<svg"),
            ("core.export_drawing_dxf", "dxf", "SECTION"),
            ("core.export_drawing", "svg", "<svg"),
        ] {
            let path = dir.join(format!("{id}.{ext}"));
            let value = handle_invoke_command(world, id, json!({ "path": path }))
                .unwrap_or_else(|e| panic!("{id} failed: {e}"));
            assert_eq!(
                value["output"]["path"],
                path.to_string_lossy().as_ref(),
                "{id} must report the written path"
            );
            let body = fs::read_to_string(&path).expect("export file written");
            assert!(body.contains(magic), "{id}: unexpected content");
            assert!(!has_pending_dialog(world));
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn explicit_path_must_match_command_format() {
        let mut app = export_world();
        let world = app.world_mut();
        let dir = scratch("mismatch");
        let path = dir.join("wrong.dxf");
        let err = handle_invoke_command(world, "core.export_drawing_svg", json!({ "path": path }))
            .expect_err("format mismatch must be rejected");
        assert!(err.contains("does not match"), "{err}");
        assert!(!path.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn pdf_path_export_is_still_gated_on_drafting_workspace() {
        let mut app = export_world();
        let world = app.world_mut();
        let dir = scratch("pdf");
        let err = handle_invoke_command(
            world,
            "core.export_drawing_pdf",
            json!({ "path": dir.join("a.pdf") }),
        )
        .expect_err("pdf requires Drafting");
        assert!(err.contains("Drafting"), "{err}");
        let _ = fs::remove_dir_all(dir);
    }
}

#[cfg(feature = "model-api")]
fn validate_published_definition(
    world: &World,
    definition_id: &str,
) -> super::types::DefinitionValidationResult {
    handle_validate_definition(world, json!({ "definition_id": definition_id }))
        .expect("definition.validate should answer")
}

#[cfg(feature = "model-api")]
#[test]
fn definition_validate_passes_a_body_that_evaluates_with_its_defaults() {
    use super::types::DefaultEvaluation;

    let mut world = init_model_api_test_world();
    let child = handle_create_definition(&mut world, make_locked_member_request())
        .expect("child definition");
    let compound = handle_create_definition(
        &mut world,
        make_compound_window_request(&child.definition_id),
    )
    .expect("compound definition");

    let validation = validate_published_definition(&world, &compound.definition_id);
    assert!(validation.ok, "{:?}", validation.errors);
    assert!(matches!(
        validation.default_evaluation,
        Some(DefaultEvaluation::Passed { part_count }) if part_count > 0
    ));
}

#[cfg(feature = "model-api")]
use super::request::handle_edit_plan_request;

#[cfg(feature = "model-api")]
fn apply_edit_request(world: &mut World, kind: &str, parameters: Value) -> Value {
    let previewed = handle_edit_plan_request(
        world,
        "preview",
        json!({"request_kind": kind, "parameters": parameters}),
    )
    .unwrap_or_else(|e| panic!("{kind} preview failed: {e}"));
    assert_eq!(previewed["can_commit"], json!(true), "{previewed}");
    handle_edit_plan_request(world, "apply", json!({"plan_id": previewed["plan_id"]}))
        .unwrap_or_else(|e| panic!("{kind} apply failed: {e}"));
    previewed
}

#[cfg(feature = "model-api")]
#[test]
fn definition_validate_rejects_a_body_whose_defaults_cannot_evaluate() {
    use super::types::DefaultEvaluation;

    let mut world = init_model_api_test_world();
    let child = handle_create_definition(&mut world, make_locked_member_request())
        .expect("child definition");
    // Both parameters carry a length unit, so scaling one by the other is a
    // compound unit the evaluator does not model. Structure alone is valid.
    let mut request = make_compound_window_request(&child.definition_id);
    request["compound"]["child_slots"][0]["parameter_bindings"][0]["expr"] = json!({
        "kind": "mul",
        "left": { "kind": "param_ref", "path": "overall_width" },
        "right": { "kind": "param_ref", "path": "overall_height" }
    });
    let compound =
        handle_create_definition(&mut world, request).expect("structurally valid definition");

    let validation = validate_published_definition(&world, &compound.definition_id);
    assert!(!validation.ok);
    let message = validation.errors.join("\n");
    assert!(message.contains("Default evaluation failed"), "{message}");
    assert!(message.contains("child slot 'frame'"), "{message}");
    assert!(message.contains("compound units"), "{message}");
    assert!(matches!(
        validation.default_evaluation,
        Some(DefaultEvaluation::Failed { .. })
    ));
    // The instantiation the validator predicted really is refused.
    let placed = handle_place_occurrence(
        &mut world,
        json!({ "definition_id": compound.definition_id }),
    );
    assert!(placed.is_err());
}

#[cfg(feature = "model-api")]
#[test]
fn definition_validate_skips_default_evaluation_when_a_required_parameter_has_no_default() {
    use super::types::DefaultEvaluation;

    let mut world = init_model_api_test_world();
    let mut request = make_rect_extrusion_request();
    request["parameters"][0] = json!({
        "name": "width", "param_type": "Numeric", "default_value": null, "override_policy": "Required"
    });
    let definition = handle_create_definition(&mut world, request).expect("definition");

    let validation = validate_published_definition(&world, &definition.definition_id);
    assert!(validation.ok, "{:?}", validation.errors);
    assert!(matches!(
        validation.default_evaluation,
        Some(DefaultEvaluation::Skipped { .. })
    ));
}

#[cfg(feature = "model-api")]
#[test]
fn level_datum_and_membership_mcp_contract() {
    use crate::plugins::modeling::level_datum::{describe_levels, LevelQuery};
    let mut world = init_model_api_test_world();
    crate::plugins::modeling::level_datum::register_requests(&mut world);

    // Discovery: typed requests with schemas, and creation schemas for both entities.
    let listed = handle_edit_plan_request(&mut world, "list", Value::Null).unwrap();
    let kinds: Vec<_> = listed["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["request_kind"].as_str().unwrap().to_string())
        .collect();
    for kind in [
        "core.level_membership_assign",
        "core.level_membership_remove",
        "core.level_membership_propose",
    ] {
        assert!(
            kinds.iter().any(|k| k == kind),
            "{kind} missing from {kinds:?}"
        );
    }
    for entity_type in ["level_datum", "level_membership"] {
        let schema = handle_entity_creation_schema(&world, entity_type.into()).unwrap();
        assert_eq!(schema["entity_type"], json!(entity_type));
        assert!(
            schema["payload_schema"]["properties"].is_object(),
            "{schema}"
        );
    }

    // create / get / list through the generic entity tools.
    let ground = handle_create_entity(
        &mut world,
        json!({"type": "level_datum", "label": "Ground", "elevation": 0.0, "kind": "storey"}),
    )
    .unwrap();
    let first = handle_create_entity(
        &mut world,
        json!({"type": "level_datum", "label": "First", "elevation": 3.0, "ordering": 1}),
    )
    .unwrap();
    let wall = handle_create_entity(
        &mut world,
        json!({"type": "box", "centre": [0.0, 1.5, 0.0], "half_extents": [2.0, 1.5, 0.1]}),
    )
    .unwrap();
    let snapshot = get_entity_snapshot(&world, ElementId(ground)).unwrap();
    assert_eq!(snapshot["datum"]["label"], json!("Ground"));
    assert_eq!(snapshot["datum"]["kind"], json!("storey"));
    let details = get_entity_details(&world, ElementId(first)).unwrap();
    assert_eq!(details.entity_type, "level_datum");
    assert!(details.properties.iter().any(|p| p.name == "elevation"));

    // update through set_property, validated.
    handle_set_property(&mut world, first, "elevation", json!(3.25)).unwrap();
    assert_eq!(
        get_entity_snapshot(&world, ElementId(first)).unwrap()["datum"]["elevation"],
        json!(3.25)
    );
    assert!(handle_set_property(&mut world, first, "elevation", json!("x")).is_err());

    // Derived proposal -> authored override, all through plans.
    apply_edit_request(&mut world, "core.level_membership_propose", json!({}));
    let levels = describe_levels(&world, &LevelQuery::default());
    assert_eq!(levels["levels"][0]["element_id"], json!(ground));
    assert_eq!(
        levels["levels"][0]["memberships"][0]["provenance"],
        json!("derived")
    );
    assert_eq!(levels["levels"][0]["memberships"][0]["member"], json!(wall));

    apply_edit_request(
        &mut world,
        "core.level_membership_assign",
        json!({"assignments": [{"member": wall, "datum": first}]}),
    );
    let levels = describe_levels(
        &world,
        &LevelQuery {
            datum: Some(first),
            member: None,
        },
    );
    assert_eq!(
        levels["levels"][0]["memberships"][0]["provenance"],
        json!("authored_override")
    );

    // list_entities includes both types; membership create via create_entity is refused for a second resident.
    let types: Vec<_> = list_entities(&world)
        .into_iter()
        .map(|e| e.entity_type)
        .collect();
    assert!(types.iter().any(|t| t == "level_membership"));
    assert!(handle_create_entity(
        &mut world,
        json!({"type": "level_membership", "member": wall, "datum": ground})
    )
    .is_err());

    // Deleting the datum cascades to its membership only; undo restores both.
    let deleted = handle_delete_entities(&mut world, vec![first]).unwrap();
    assert_eq!(deleted, 2);
    assert!(get_entity_snapshot(&world, ElementId(wall)).is_some());
    assert!(
        describe_levels(&world, &LevelQuery::default())["dangling_memberships"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    world.resource_mut::<PendingCommandQueue>().queue_undo();
    crate::plugins::model_api::flush_model_api_write_pipeline(&mut world);
    let levels = describe_levels(
        &world,
        &LevelQuery {
            datum: Some(first),
            member: None,
        },
    );
    assert_eq!(
        levels["levels"][0]["memberships"].as_array().unwrap().len(),
        1
    );
}

#[cfg(feature = "model-api")]
#[test]
fn document_properties_over_mcp_never_disclose_credentials() {
    const CRED: &str = "sk-mcp-regression-0123456789";
    let mut world = init_model_api_test_world();
    world
        .resource_mut::<DocumentProperties>()
        .domain_defaults
        .insert(
            "assistant_chat_preferences".into(),
            serde_json::json!({"profiles": [{"id": "openai", "api_key_configured": true}]}),
        );

    // An agent that tries to plant a credential through set_document_properties.
    let set = handle_set_document_properties(
        &mut world,
        serde_json::json!({"domain_defaults": {"other": {"relay_token": CRED}}}),
    )
    .expect("set_document_properties");
    assert!(!set.to_string().contains(CRED));

    let got = handle_get_document_properties(&world);
    assert!(!got.to_string().contains(CRED));
    assert!(!format!("{:?}", world.resource::<DocumentProperties>()).contains(CRED));
    assert_eq!(
        got["domain_defaults"]["assistant_chat_preferences"]["profiles"][0]["api_key_configured"],
        serde_json::json!(true)
    );
}
