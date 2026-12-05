use super::*;
use crate::plugins::{
    authored_edit_plan::{capture_snapshot, queue_captured_plan, AuthoredEditPlanRegistry, PlanId},
    history::{
        apply_pending_history_commands_for_test as drain, History, PendingCommandQueue,
        SemanticEnforcement,
    },
    modeling::{
        generic_factory::PrimitiveFactory,
        generic_snapshot::PrimitiveSnapshot,
        primitives::{BoxPrimitive, ShapeRotation},
    },
};
use serde_json::json;

fn world() -> World {
    let mut world = World::new();
    world.init_resource::<History>();
    world.init_resource::<ElementIdAllocator>();
    world.init_resource::<PendingCommandQueue>();
    world.init_resource::<SemanticEnforcement>();
    world.init_resource::<AuthoredEditPlanRegistry>();
    let mut registry = CapabilityRegistry::default();
    registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
    registry.register_factory(LevelDatumFactory);
    registry.register_factory(LevelMembershipFactory);
    world.insert_resource(registry);
    world
}

fn datum(world: &mut World, id: u64, label: &str, elevation: f32) -> ElementId {
    LevelDatumSnapshot {
        element_id: ElementId(id),
        datum: LevelDatum {
            label: label.into(),
            kind: Some("storey".into()),
            elevation,
            ordering: 0,
            cut_offset: None,
            view_depth: None,
            extent: None,
        },
    }
    .apply_to(world);
    ElementId(id)
}

/// A unit-footprint box member spanning world Y `[y0, y1]`.
fn member(world: &mut World, id: u64, y0: f32, y1: f32) -> ElementId {
    BoxedEntity::from(PrimitiveSnapshot {
        element_id: ElementId(id),
        primitive: BoxPrimitive {
            centre: Vec3::new(0.0, (y0 + y1) * 0.5, 0.0),
            half_extents: Vec3::new(0.5, (y1 - y0) * 0.5, 0.5),
        },
        rotation: ShapeRotation::default(),
        layer: None,
        material_assignment: None,
        opening_context: None,
        subobject_display_overrides: None,
    })
    .apply_to(world);
    ElementId(id)
}

fn assign(member: ElementId, datum: ElementId, scope: LevelMembershipScope) -> LevelAssignment {
    LevelAssignment {
        member: member.0,
        datum: datum.0,
        scope,
        role: None,
        rationale: None,
    }
}

/// Capture, publish and apply a draft through the real history pipeline.
fn commit(world: &mut World, draft: EditPlanDraft) -> PlanId {
    let plan = draft
        .capture(world, None, world.resource::<History>().revision_token())
        .expect("plan captures");
    let id = world
        .resource_mut::<AuthoredEditPlanRegistry>()
        .publish(plan)
        .expect("plan publishes")
        .plan_id()
        .clone();
    queue_captured_plan(world, &id).expect("plan queues");
    drain(world);
    id
}

fn index(world: &World) -> LevelIndex {
    LevelIndex::from_world(world)
}

fn undo(world: &mut World) {
    world.resource_mut::<PendingCommandQueue>().queue_undo();
    drain(world);
}

fn redo(world: &mut World) {
    world.resource_mut::<PendingCommandQueue>().queue_redo();
    drain(world);
}

// -- datum snapshot ---------------------------------------------------------

fn datum_snapshot() -> LevelDatumSnapshot {
    LevelDatumSnapshot {
        element_id: ElementId(7),
        datum: LevelDatum {
            label: "Deck 2".into(),
            kind: Some("deck".into()),
            elevation: 3.0,
            ordering: 2,
            cut_offset: Some(1.2),
            view_depth: Some(0.5),
            extent: Some(LevelExtent {
                min: [0.0, 0.0],
                max: [10.0, 4.0],
            }),
        },
    }
}

#[test]
fn datum_snapshot_exposes_properties_bounds_handles_and_orientation() {
    let s = datum_snapshot();
    let names: Vec<_> = s.property_fields().iter().map(|f| f.name).collect();
    assert_eq!(
        names,
        [
            "label",
            "kind",
            "elevation",
            "ordering",
            "cut_offset",
            "view_depth",
            "extent"
        ]
    );
    assert_eq!(s.type_name(), LEVEL_DATUM_TYPE);
    assert_eq!(s.center(), Vec3::new(5.0, 3.0, 2.0));
    let bounds = s.bounds().expect("bounded datum has bounds");
    assert_eq!(bounds.min, Vec3::new(0.0, 3.0, 0.0));
    assert_eq!(bounds.max, Vec3::new(10.0, 3.0, 4.0));
    assert_eq!(s.orientation_support(), OrientationSupport::Unsupported);
    assert_eq!(
        s.handles()
            .iter()
            .map(|h| h.id.as_str())
            .collect::<Vec<_>>(),
        ["elevation", "extent_min", "extent_max"]
    );

    let mut unbounded = s.clone();
    unbounded.datum.extent = None;
    assert!(unbounded.bounds().is_none());
    assert_eq!(unbounded.orientation_support(), OrientationSupport::Honored);
    assert_eq!(unbounded.handles().len(), 1);
}

#[test]
fn datum_transforms_move_scale_and_ignore_rotation() {
    let s = datum_snapshot();
    let moved = s.translate_by(Vec3::new(1.0, 2.0, 3.0));
    let moved = moved
        .0
        .as_any()
        .downcast_ref::<LevelDatumSnapshot>()
        .unwrap();
    assert_eq!(moved.datum.elevation, 5.0);
    assert_eq!(moved.datum.extent.unwrap().min, [1.0, 3.0]);

    let scaled = s.scale_by(Vec3::new(2.0, 2.0, 2.0), Vec3::ZERO);
    let scaled = scaled
        .0
        .as_any()
        .downcast_ref::<LevelDatumSnapshot>()
        .unwrap();
    assert_eq!(scaled.datum.elevation, 6.0);
    assert_eq!(scaled.datum.cut_offset, Some(2.4));
    assert_eq!(scaled.datum.extent.unwrap().max, [20.0, 8.0]);

    let rotated = s.rotate_by(Quat::from_rotation_y(1.0));
    assert!(rotated.0.eq_snapshot(&s));
}

#[test]
fn datum_property_edits_are_validated() {
    let s = datum_snapshot();
    let edit = |name: &str, v: Value| s.set_property_json(name, &v);
    let elevation = edit("elevation", json!(4.5)).unwrap();
    assert_eq!(elevation.0.to_json()["datum"]["elevation"], json!(4.5));
    assert!(edit("elevation", json!("high")).is_err());
    assert!(edit("label", json!("  ")).is_err());
    assert!(edit("view_depth", json!(-1.0)).is_err());
    assert!(edit("extent", json!({"min": [5.0, 0.0], "max": [1.0, 4.0]})).is_err());
    assert!(edit("extent", Value::Null).is_ok());
    assert!(edit("extent", json!("{\"min\":[0,0],\"max\":[2,2]}")).is_ok());
    assert!(edit("nope", json!(1)).is_err());
    assert!(s
        .drag_handle("extent_min", Vec3::new(20.0, 3.0, 0.0))
        .is_none());
    assert!(s
        .drag_handle("elevation", Vec3::new(0.0, 6.0, 0.0))
        .is_some());
}

#[test]
fn datum_persistence_round_trips_exactly() {
    let mut world = world();
    let original = datum_snapshot();
    original.apply_to(&mut world);
    let factory = LevelDatumFactory;
    let captured = capture_snapshot(&world, ElementId(7)).unwrap();
    let restored = factory
        .from_persisted_json(&captured.to_persisted_json())
        .unwrap();
    assert_eq!(restored, captured);
    assert_eq!(restored, BoxedEntity::from(original));
    assert!(factory
        .from_persisted_json(&json!({"element_id": 1, "datum": {"label": "x", "elevation": null}}))
        .is_err());
}

// -- create requests --------------------------------------------------------

#[test]
fn create_requests_validate_endpoints_and_invariants() {
    let mut world = world();
    let created = LevelDatumFactory
        .from_create_request(
            &world,
            &json!({"type": "level_datum", "name": "L1", "elevation": 0.0}),
        )
        .unwrap();
    created.apply_to(&mut world);
    assert!(LevelDatumFactory
        .from_create_request(&world, &json!({"elevation": 0.0, "bogus": 1}))
        .is_err());
    assert!(LevelDatumFactory
        .from_create_request(&world, &json!({"elevation": f64::NAN}))
        .is_err());
    let l1 = created.element_id();
    let l2 = datum(&mut world, 50, "L2", 3.0);
    let wall = member(&mut world, 60, 0.0, 3.0);

    let create =
        |world: &World, body: Value| LevelMembershipFactory.from_create_request(world, &body);
    assert!(create(&world, json!({"member": 999, "datum": l1.0})).is_err());
    assert!(create(&world, json!({"member": wall.0, "datum": wall.0})).is_err());
    assert!(create(&world, json!({"member": l2.0, "datum": l1.0})).is_err());
    assert!(create(
        &world,
        json!({"member": wall.0, "datum": l1.0, "scope": "exceptional"})
    )
    .is_err());

    let membership = create(&world, json!({"member": wall.0, "datum": l1.0})).unwrap();
    membership.apply_to(&mut world);
    assert!(create(
        &world,
        json!({"member": wall.0, "datum": l1.0, "scope": "spanning"})
    )
    .is_err());
    assert!(create(&world, json!({"member": wall.0, "datum": l2.0})).is_err());
    assert!(create(
        &world,
        json!({"member": wall.0, "datum": l2.0, "scope": "spanning"})
    )
    .is_ok());
    assert!(create(
        &world,
        json!({"member": wall.0, "datum": l2.0, "scope": "exceptional", "rationale": "hung"})
    )
    .is_ok());
}

// -- membership snapshot ----------------------------------------------------

fn derived_snapshot() -> LevelMembershipSnapshot {
    LevelMembershipSnapshot {
        element_id: ElementId(9),
        membership: LevelMembership {
            member: ElementId(1),
            datum: ElementId(2),
            scope: LevelMembershipScope::Resident,
            provenance: LevelMembershipProvenance::Derived,
            role: None,
            rationale: None,
            derivation: Some(LevelDerivation {
                analysis: ELEVATION_ANALYSIS_ID.into(),
                member_base: 0.0,
                member_top: 3.0,
                datum_elevation: 0.0,
                tolerance: 0.05,
            }),
        },
    }
}

#[test]
fn membership_snapshot_contract_and_override_on_edit() {
    let s = derived_snapshot();
    assert_eq!(s.type_name(), LEVEL_MEMBERSHIP_TYPE);
    assert_eq!(s.orientation_support(), OrientationSupport::Derived);
    assert!(s.bounds().is_none());
    assert!(s.handles().is_empty());
    assert!(s.set_property_json("scope", &json!("spanning")).is_err());
    assert!(s.set_property_json("datum", &json!("3")).is_err());
    assert!(s.set_property_json("unknown", &json!("x")).is_err());

    let edited = s.set_property_json("role", &json!("floor")).unwrap();
    let edited = edited
        .0
        .as_any()
        .downcast_ref::<LevelMembershipSnapshot>()
        .unwrap();
    assert_eq!(
        edited.membership.provenance,
        LevelMembershipProvenance::AuthoredOverride
    );
    assert_eq!(edited.membership.role.as_deref(), Some("floor"));
    assert!(
        edited.membership.derivation.is_some(),
        "proposal evidence is kept"
    );
    assert_eq!(
        LevelMembershipFactory
            .from_persisted_json(&s.to_persisted_json())
            .unwrap(),
        s.into()
    );
}

// -- assign / move / remove -------------------------------------------------

#[test]
fn assign_move_remove_are_undoable_and_keep_identity() {
    let mut world = world();
    let (l1, l2) = (
        datum(&mut world, 10, "L1", 0.0),
        datum(&mut world, 11, "L2", 3.0),
    );
    let wall = member(&mut world, 20, 0.0, 3.0);

    // add
    let draft = plan_level_assignments(
        &world,
        LevelAssignRequest {
            assignments: vec![assign(wall, l1, LevelMembershipScope::Resident)],
        },
    )
    .unwrap();
    assert_eq!(draft.before.len(), 0);
    commit(&mut world, draft);
    let (id, m) = index(&world)
        .resident_of(wall)
        .map(|(i, m)| (i, m.clone()))
        .unwrap();
    assert_eq!(
        (m.datum, m.provenance),
        (l1, LevelMembershipProvenance::Authored)
    );

    // move: same membership id, new datum
    let draft = plan_level_assignments(
        &world,
        LevelAssignRequest {
            assignments: vec![assign(wall, l2, LevelMembershipScope::Resident)],
        },
    )
    .unwrap();
    assert_eq!((draft.before.len(), draft.after.len()), (1, 1));
    assert!(!draft.context.derived_impacts.is_empty());
    commit(&mut world, draft);
    let ix = index(&world);
    assert_eq!(ix.memberships.len(), 1);
    assert_eq!(ix.memberships[&id].datum, l2);
    assert_eq!(ix.memberships_of_datum(l1).count(), 0);

    // spanning is additive
    let draft = plan_level_assignments(
        &world,
        LevelAssignRequest {
            assignments: vec![assign(wall, l1, LevelMembershipScope::Spanning)],
        },
    )
    .unwrap();
    commit(&mut world, draft);
    assert_eq!(index(&world).memberships_of_member(wall).count(), 2);

    // remove
    let draft = plan_level_removal(
        &world,
        LevelRemoveRequest {
            member: Some(wall.0),
            datum: Some(l1.0),
            ..Default::default()
        },
    )
    .unwrap();
    commit(&mut world, draft);
    assert_eq!(index(&world).memberships_of_member(wall).count(), 1);

    // undo / redo the whole history exactly
    undo(&mut world);
    assert_eq!(index(&world).memberships_of_member(wall).count(), 2);
    undo(&mut world);
    assert_eq!(index(&world).resident_of(wall).unwrap().1.datum, l2);
    undo(&mut world);
    assert_eq!(index(&world).resident_of(wall).unwrap().1.datum, l1);
    undo(&mut world);
    assert!(index(&world).memberships.is_empty());
    redo(&mut world);
    redo(&mut world);
    redo(&mut world);
    redo(&mut world);
    assert_eq!(index(&world).memberships_of_member(wall).count(), 1);
    assert_eq!(index(&world).memberships[&id].datum, l2);
}

#[test]
fn assign_enforces_invariants_and_reports_noops() {
    let mut world = world();
    let (l1, l2) = (
        datum(&mut world, 10, "L1", 0.0),
        datum(&mut world, 11, "L2", 3.0),
    );
    let wall = member(&mut world, 20, 0.0, 3.0);
    let plan = |world: &World, a: LevelAssignment| {
        plan_level_assignments(
            world,
            LevelAssignRequest {
                assignments: vec![a],
            },
        )
    };
    assert!(plan(
        &world,
        assign(ElementId(404), l1, LevelMembershipScope::Resident)
    )
    .is_err());
    assert!(plan(&world, assign(wall, wall, LevelMembershipScope::Resident)).is_err());
    assert!(plan(&world, assign(l1, l2, LevelMembershipScope::Resident)).is_err());
    assert!(plan(&world, assign(wall, l1, LevelMembershipScope::Exceptional)).is_err());
    let mut exceptional = assign(wall, l1, LevelMembershipScope::Exceptional);
    exceptional.rationale = Some("suspended from the roof".into());
    let draft = plan(&world, exceptional).unwrap();
    commit(&mut world, draft);
    // resident elsewhere is independent of the exceptional one
    let draft = plan(&world, assign(wall, l2, LevelMembershipScope::Resident)).unwrap();
    commit(&mut world, draft);
    // promoting the exceptional membership to resident would duplicate the home level
    assert!(plan(&world, assign(wall, l1, LevelMembershipScope::Resident)).is_err());
    // re-asserting an identical authored membership changes nothing
    assert!(plan(&world, assign(wall, l2, LevelMembershipScope::Resident)).is_err());
    assert!(plan_level_assignments(
        &world,
        LevelAssignRequest {
            assignments: vec![]
        }
    )
    .is_err());
    assert!(plan_level_removal(&world, LevelRemoveRequest::default()).is_err());
    assert!(plan_level_removal(
        &world,
        LevelRemoveRequest {
            membership_ids: vec![20],
            ..Default::default()
        }
    )
    .is_err());
}

// -- derived proposals ------------------------------------------------------

#[test]
fn analysis_picks_resident_and_spanning_levels() {
    let d = |e: f32| LevelDatum {
        label: "l".into(),
        kind: None,
        elevation: e,
        ordering: 0,
        cut_offset: None,
        view_depth: None,
        extent: None,
    };
    let (a, b, c) = (d(0.0), d(3.0), d(6.0));
    let datums = [(ElementId(1), &a), (ElementId(2), &b), (ElementId(3), &c)];
    let bounds = |y0: f32, y1: f32| EntityBounds {
        min: Vec3::new(0.0, y0, 0.0),
        max: Vec3::new(1.0, y1, 1.0),
    };
    let ids = |v: Vec<(ElementId, LevelMembershipScope, LevelDerivation)>| {
        v.into_iter().map(|(i, s, _)| (i.0, s)).collect::<Vec<_>>()
    };
    use LevelMembershipScope::{Resident, Spanning};
    assert_eq!(
        ids(analyse_member_levels(
            &datums,
            &bounds(0.0, 6.0),
            0.05,
            true
        )),
        [(1, Resident), (2, Spanning)]
    );
    assert_eq!(
        ids(analyse_member_levels(
            &datums,
            &bounds(0.0, 6.0),
            0.05,
            false
        )),
        [(1, Resident)]
    );
    assert_eq!(
        ids(analyse_member_levels(
            &datums,
            &bounds(2.97, 3.5),
            0.05,
            true
        )),
        [(2, Resident)]
    );
    assert!(analyse_member_levels(&datums, &bounds(-1.0, 0.0), 0.05, true).is_empty());

    let mut bounded = d(0.0);
    bounded.extent = Some(LevelExtent {
        min: [5.0, 5.0],
        max: [9.0, 9.0],
    });
    assert!(
        analyse_member_levels(&[(ElementId(1), &bounded)], &bounds(0.0, 1.0), 0.05, true)
            .is_empty()
    );
}

#[test]
fn proposal_is_explicit_refreshes_derived_and_never_overwrites_authored() {
    let mut world = world();
    let (l1, l2) = (
        datum(&mut world, 10, "L1", 0.0),
        datum(&mut world, 11, "L2", 3.0),
    );
    let (low, high, pinned) = (
        member(&mut world, 20, 0.0, 2.9),
        member(&mut world, 21, 3.0, 5.5),
        member(&mut world, 22, 0.0, 2.9),
    );
    // Reading never infers membership.
    assert!(index(&world).memberships.is_empty());
    let propose = |world: &World| {
        plan_level_proposal(
            world,
            LevelProposeRequest {
                datums: vec![],
                members: vec![],
                tolerance: None,
                spanning: true,
            },
        )
    };
    // An authored resident level pins one member.
    let draft = plan_level_assignments(
        &world,
        LevelAssignRequest {
            assignments: vec![assign(pinned, l2, LevelMembershipScope::Resident)],
        },
    )
    .unwrap();
    commit(&mut world, draft);

    let draft = propose(&world).unwrap();
    assert!(draft
        .context
        .findings
        .iter()
        .any(|f| f.contains("authored resident")));
    commit(&mut world, draft);
    let ix = index(&world);
    assert_eq!(ix.resident_of(low).unwrap().1.datum, l1);
    assert_eq!(ix.resident_of(high).unwrap().1.datum, l2);
    assert_eq!(ix.resident_of(pinned).unwrap().1.datum, l2);
    assert_eq!(
        ix.resident_of(low).unwrap().1.provenance,
        LevelMembershipProvenance::Derived
    );
    assert!(ix.resident_of(low).unwrap().1.derivation.is_some());

    // Nothing left to do.
    assert!(propose(&world).is_err());

    // Moving the member and re-proposing retargets the derived membership in place.
    let low_membership_id = index(&world).resident_of(low).unwrap().0;
    member(&mut world, 20, 3.0, 5.0);
    let draft = propose(&world).unwrap();
    commit(&mut world, draft);
    let ix = index(&world);
    let (id, m) = ix.resident_of(low).unwrap();
    assert_eq!((id, m.datum), (low_membership_id, l2));
    assert_eq!(
        ix.resident_of(pinned).unwrap().1.provenance,
        LevelMembershipProvenance::Authored
    );

    // A person editing a derived membership makes it an override that analysis keeps.
    let draft = plan_level_assignments(
        &world,
        LevelAssignRequest {
            assignments: vec![assign(high, l1, LevelMembershipScope::Resident)],
        },
    )
    .unwrap();
    commit(&mut world, draft);
    let m = index(&world).resident_of(high).unwrap().1.clone();
    assert_eq!(
        (m.datum, m.provenance),
        (l1, LevelMembershipProvenance::AuthoredOverride)
    );
    assert!(propose(&world).is_err());

    // Undo restores the earlier derived state exactly.
    undo(&mut world);
    undo(&mut world);
    assert_eq!(index(&world).resident_of(low).unwrap().1.datum, l1);
}

#[test]
fn proposal_removes_stale_spanning_and_validates_inputs() {
    let mut world = world();
    let (l1, _l2) = (
        datum(&mut world, 10, "L1", 0.0),
        datum(&mut world, 11, "L2", 3.0),
    );
    let tall = member(&mut world, 20, 0.0, 6.0);
    let req = |tolerance| LevelProposeRequest {
        datums: vec![],
        members: vec![tall.0],
        tolerance,
        spanning: true,
    };
    let draft = plan_level_proposal(&world, req(None)).unwrap();
    commit(&mut world, draft);
    assert_eq!(index(&world).memberships_of_member(tall).count(), 2);
    member(&mut world, 20, 0.0, 2.0);
    let draft = plan_level_proposal(&world, req(None)).unwrap();
    commit(&mut world, draft);
    let ix = index(&world);
    assert_eq!(ix.memberships_of_member(tall).count(), 1);
    assert_eq!(ix.resident_of(tall).unwrap().1.datum, l1);

    assert!(plan_level_proposal(&world, req(Some(-1.0))).is_err());
    assert!(plan_level_proposal(
        &world,
        LevelProposeRequest {
            datums: vec![999],
            members: vec![],
            tolerance: None,
            spanning: true
        }
    )
    .is_err());
    assert!(plan_level_proposal(
        &world,
        LevelProposeRequest {
            datums: vec![],
            members: vec![l1.0],
            tolerance: None,
            spanning: true
        }
    )
    .is_err());
}

// -- delete cascade and discovery ------------------------------------------

#[test]
fn datum_and_member_deletion_cascade_to_memberships_only() {
    let mut world = world();
    let (l1, l2) = (
        datum(&mut world, 10, "L1", 0.0),
        datum(&mut world, 11, "L2", 3.0),
    );
    let wall = member(&mut world, 20, 0.0, 3.0);
    let draft = plan_level_assignments(
        &world,
        LevelAssignRequest {
            assignments: vec![
                assign(wall, l1, LevelMembershipScope::Resident),
                assign(wall, l2, LevelMembershipScope::Spanning),
            ],
        },
    )
    .unwrap();
    commit(&mut world, draft);
    let ix = index(&world);
    let on = |datum| {
        ix.memberships_of_datum(datum)
            .map(|(i, _)| i)
            .collect::<Vec<_>>()
    };
    let registry = world.resource::<CapabilityRegistry>();

    let mut expected = vec![on(l1)[0]];
    expected.push(l1);
    expected.sort_unstable_by_key(|i| i.0);
    assert_eq!(
        registry.expand_delete_ids(&world, &[l1]),
        expected,
        "members are not deleted with a datum"
    );

    let all: BTreeSet<_> = ix.memberships.keys().copied().chain([wall]).collect();
    let expanded: BTreeSet<_> = registry
        .expand_delete_ids(&world, &[wall])
        .into_iter()
        .collect();
    assert_eq!(expanded, all);
}

#[test]
fn describe_levels_orders_levels_and_flags_dangling_memberships() {
    let mut world = world();
    let top = datum(&mut world, 10, "Top", 3.0);
    let ground = datum(&mut world, 11, "Ground", 0.0);
    let wall = member(&mut world, 20, 0.0, 3.0);
    let draft = plan_level_assignments(
        &world,
        LevelAssignRequest {
            assignments: vec![assign(wall, ground, LevelMembershipScope::Resident)],
        },
    )
    .unwrap();
    commit(&mut world, draft);
    let all = describe_levels(&world, &LevelQuery::default());
    assert_eq!(all["levels"][0]["label"], "Ground");
    assert_eq!(all["levels"][1]["element_id"], top.0);
    assert_eq!(all["levels"][0]["memberships"][0]["provenance"], "authored");
    assert!(all["dangling_memberships"].as_array().unwrap().is_empty());
    let filtered = describe_levels(
        &world,
        &LevelQuery {
            member: Some(wall.0),
            datum: None,
        },
    );
    assert_eq!(filtered["levels"].as_array().unwrap().len(), 1);

    // An imported file can reference a missing member.
    LevelMembershipSnapshot {
        element_id: ElementId(99),
        membership: LevelMembership {
            member: ElementId(777),
            datum: ground,
            scope: LevelMembershipScope::Spanning,
            provenance: LevelMembershipProvenance::Authored,
            role: None,
            rationale: None,
            derivation: None,
        },
    }
    .apply_to(&mut world);
    let all = describe_levels(&world, &LevelQuery::default());
    assert_eq!(all["dangling_memberships"].as_array().unwrap().len(), 1);
}

#[test]
fn level_datum_is_domain_neutral() {
    let source = include_str!("../level_datum.rs");
    let production = source
        .split("#[cfg(test)]")
        .next()
        .unwrap()
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
        .to_lowercase();
    for word in ["naval", "wall_assembly", "bedroom", "slab", "finish_floor"] {
        assert!(
            !production.contains(word),
            "domain term {word} in core level datum"
        );
    }
}
