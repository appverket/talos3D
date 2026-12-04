//! Bounded native document scenarios. No user document, storage or network is
//! available here; commands and the native codec are the production handlers.
use super::*;
use crate::curation::{
    authoring_script::{AuthoringScript, MutationScope, ScriptInstruction},
    replay::{ToolCall, ToolDispatchError, ToolDispatcher},
};
use crate::plugins::modeling::definition_assets::DefinitionWorldExt;
use crate::plugins::{
    history::{History, PendingCommandQueue},
    identity::{ElementId, ElementIdAllocator},
    modeling::{
        assembly::{AssemblyFactory, RelationFactory},
        definition::DefinitionLibraryRegistry,
        group::GroupFactory,
        occurrence::{ChangedDefinitions, OccurrenceFactory, RepresentationCache},
        primitives::BoxPrimitive,
    },
    persistence,
};

/// An observation scenario, not independent acceptance. Uses the existing
/// AuthoringScript argument/binding format, at most 32 flat calls. Supported:
/// native document tools advertised by get_knowledge_payload_schema with kind
/// candidate_runtime.v1. No files, imports, native references or publication.
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub script: AuthoringScript,
    #[serde(default)]
    pub parameters: serde_json::Map<String, Value>,
    /// Native encode/decode, entirely in memory, after the scenario.
    #[serde(default)]
    pub round_trip: bool,
    /// Optional 1..32 flat native read-only calls after native reopening. Requires
    /// round_trip=true and mutation_scope=none. Uses the same parameter values;
    /// step-result bindings are local to this observation script.
    #[serde(default)]
    pub after_reopen: Option<AuthoringScript>,
    /// Undo then redo the final command and report both actual states.
    #[serde(default)]
    pub undo_redo: bool,
    /// Observe an intentional rejected operation (e.g. missing required inputs).
    /// The scenario must actually fail; this is not a passing acceptance claim.
    #[serde(default)]
    pub expect_failure: bool,
}

pub(super) fn empty_world(context: Context) -> World {
    use crate::plugins::*;
    let mut w = World::new();
    let mut registry = CapabilityRegistry::default();
    registry.register_factory(PrimitiveFactory::<ProfileExtrusion>::new());
    registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
    registry.register_factory(AssemblyFactory);
    registry.register_factory(RelationFactory);
    registry.register_factory(GroupFactory);
    registry.register_factory(OccurrenceFactory);
    for c in context.classes {
        registry.register_element_class(c);
    }
    for c in context.assembly_types {
        registry.register_assembly_type(c);
    }
    for c in context.relation_types {
        registry.register_relation_type(c);
    }
    for factory in context.factories {
        registry.register_isolated_factory(factory);
    }
    for descriptor in context.hosting_contracts {
        registry.register_hosting_contract(descriptor);
    }
    for descriptor in context.hosted_validators {
        registry.register_hosted_instantiation_validator(descriptor);
    }
    w.insert_resource(registry);
    if let Some(policies) = context.hosting_policies {
        w.insert_resource(policies);
    }
    w.insert_resource(model_api::document_dispatch::DocumentCallBudget(
        SCENARIO_NATIVE_CALL_BUDGET,
    ));
    w.init_resource::<model_api::geometry_measurement::IsolatedEvaluationWorld>();
    w.init_resource::<ElementIdAllocator>();
    w.init_resource::<ParametricStore>();
    w.init_resource::<History>();
    w.init_resource::<PendingCommandQueue>();
    use crate::plugins::commands::*;
    macro_rules! messages { ($($t:ty),*) => { $(w.init_resource::<Messages<$t>>();)* }; }
    messages!(
        BeginCommandGroup,
        EndCommandGroup,
        CreateEntityCommand,
        CreateBoxCommand,
        CreateCylinderCommand,
        CreateSphereCommand,
        CreatePlaneCommand,
        CreatePolylineCommand,
        CreateTriangleMeshCommand,
        DeleteEntitiesCommand,
        ResolvedDeleteEntitiesCommand,
        ApplyEntityChangesCommand
    );
    w.init_resource::<document_state::DocumentState>();
    w.init_resource::<document_properties::DocumentProperties>();
    w.init_resource::<persistence::OpaquePersistedEntities>();
    w.init_resource::<layers::LayerRegistry>();
    w.init_resource::<materials::MaterialRegistry>();
    w.init_resource::<materials::TextureRegistry>();
    w.init_definitions();
    w.init_resource::<DefinitionLibraryRegistry>();
    w.init_resource::<ChangedDefinitions>();
    w.init_resource::<RepresentationCache>();
    w.init_resource::<named_views::NamedViewRegistry>();
    w.init_resource::<lighting::SceneLightingSettings>();
    w.init_resource::<property_edit::PropertyEditState>();
    w.init_resource::<transform::TransformState>();
    w.init_resource::<NextState<tools::ActiveTool>>();
    w.init_resource::<Assets<Mesh>>();
    w.init_resource::<Assets<StandardMaterial>>();
    w.init_resource::<authored_edit_plan::AuthoredEditPlanRegistry>();
    w.init_resource::<authored_edit_plan::requests::EditRequestRegistry>();
    w
}

/// Nested native calls one isolated candidate scenario may make. It bounds a
/// runaway script while admitting a realistic assembly: an envelope layer of
/// about a hundred members spends a create, a material and a role call each.
pub(crate) const SCENARIO_NATIVE_CALL_BUDGET: usize = 1024;

/// Authored entities one isolated scenario may hold: an envelope layer with a
/// role assembly per member stays well inside it.
pub(crate) const SCENARIO_ENTITY_LIMIT: usize = 512;

fn ids(w: &mut World) -> Vec<u64> {
    let mut ids: Vec<_> = w.query::<&ElementId>().iter(w).map(|e| e.0).collect();
    ids.sort_unstable();
    ids
}
fn state(w: &mut World) -> Result<Value, String> {
    let element_ids = ids(w);
    if element_ids.len() > SCENARIO_ENTITY_LIMIT {
        return Err(format!(
            "Scenario exceeds {SCENARIO_ENTITY_LIMIT} authored entities"
        ));
    }
    let registry = w.resource::<CapabilityRegistry>();
    let mut entities: Vec<_> = w.iter_entities().filter_map(|e| {
        let id = e.get::<ElementId>()?;
        let snapshot = registry.capture_edit_snapshot(&e, w)?;
        Some(json!({"element_id":id.0,"type":snapshot.type_name(),"data":snapshot.to_persisted_json(),"semantic":persistence::capture_semantic_sidecars(&e)}))
    }).collect();
    entities.sort_by_key(|e| e["element_id"].as_u64());
    Ok(json!({"element_ids":element_ids,"entities":entities}))
}

fn prepare_geometry(world: &mut World) -> Result<(), String> {
    if ids(world).len() > SCENARIO_ENTITY_LIMIT {
        return Err("Scenario exceeds authored entity limit".into());
    }
    let factories = world.resource::<CapabilityRegistry>().factories().to_vec();
    for factory in factories
        .into_iter()
        .filter(|f| f.supports_isolated_evaluation())
    {
        factory.prepare_isolated_geometry(world)?;
    }
    crate::plugins::modeling::occurrence::evaluate_occurrences(world);
    Ok(())
}

struct Dispatcher<'a> {
    world: &'a mut World,
    calls: Vec<Value>,
}
impl ToolDispatcher for Dispatcher<'_> {
    fn dispatch(&mut self, call: &ToolCall<'_>) -> Result<Value, ToolDispatchError> {
        let error = |s: String| ToolDispatchError::new("scenario_step_failed", s);
        if self.calls.len() >= 32 {
            return Err(error("Scenario permits 32 calls".into()));
        }
        if !matches!(
            call.mutation_scope,
            MutationScope::ProjectRoot | MutationScope::None
        ) {
            return Err(error("Scenario scope must be project_root or none".into()));
        }
        if matches!(call.mutation_scope, MutationScope::None)
            && !model_api::document_dispatch::read_only(call.tool.as_str())
        {
            return Err(error("A no-mutation scenario cannot dispatch edits".into()));
        }
        let args = Value::Object(call.args.clone());
        if call.tool.as_str() == "parametric.create"
            && args.get("representation").is_some_and(|v| !v.is_null())
        {
            return Err(error(
                "Scenario creates only staged types; inline type definitions are denied".into(),
            ));
        }
        let result =
            model_api::document_dispatch::execute(self.world, call.tool.as_str(), args, true);
        let result = result.map_err(error)?;
        prepare_geometry(self.world).map_err(error)?;
        let observed_ids = ids(self.world);
        if observed_ids.len() > SCENARIO_ENTITY_LIMIT {
            return Err(error(format!(
                "Scenario exceeds {SCENARIO_ENTITY_LIMIT} authored entities"
            )));
        }
        self.calls
            .push(json!({"tool":call.tool.as_str(),"result":result,"element_ids":observed_ids}));
        Ok(result)
    }
}

/// Portable candidate recipes may loop with `Repeat`; execution stays bounded by
/// the scenario's shared nested native-call budget and entity cap. Delegation to
/// other recipe families is excluded because only the candidate is installed.
fn portable_recipe_steps(steps: &[ScriptInstruction], depth: usize) -> Result<(), String> {
    const MAX_RECIPE_STEPS: usize = 32;
    if steps.len() > MAX_RECIPE_STEPS {
        return Err(format!(
            "Candidate recipe has {} instructions in one block; at most {MAX_RECIPE_STEPS} are allowed (use repeat for regular series)",
            steps.len()
        ));
    }
    if depth >= crate::curation::authoring_script::MAX_CALL_RECIPE_DEPTH {
        return Err("Candidate recipe repeat blocks are nested too deeply".into());
    }
    for step in steps {
        match step {
            ScriptInstruction::Call(_) => {}
            ScriptInstruction::Repeat { id, body, .. } => {
                // An empty body would iterate without spending the native-call budget.
                if body.is_empty() {
                    return Err(format!(
                        "Candidate recipe repeat '{}' has an empty body",
                        id.0
                    ));
                }
                portable_recipe_steps(body, depth + 1)?;
            }
            ScriptInstruction::CallRecipe { id, .. } => {
                return Err(format!(
                    "Candidate recipe step '{}' calls another recipe family; portable candidates must inline calls or use repeat",
                    id.0
                ));
            }
        }
    }
    Ok(())
}

pub fn evaluate(request: Request, scenario: Scenario, context: Context) -> Result<Scene, String> {
    let started = std::time::Instant::now();
    if request.inspection_snapshot.is_some() {
        return Err(
            "Legacy scenarios require candidate admission; legacy inspection is not admission"
                .into(),
        );
    }
    if !matches!(
        request.asset.kind.as_str(),
        "parametric_type.v1" | "recipe.v1" | "definition_library.v1"
    ) {
        return Err("Native scenarios support parametric_type.v1, portable recipe.v1 and definition_library.v1 candidates; other kinds remain capability gaps".into());
    }
    let is_parametric = request.asset.kind == "parametric_type.v1";
    if request.asset.kind == "recipe.v1" {
        let recipe: crate::curation::RecipeArtifact =
            serde_json::from_value(request.asset.payload.clone()).map_err(|e| e.to_string())?;
        let script = recipe
            .body
            .script()
            .ok_or("Only portable AuthoringScript recipes are executable")?;
        portable_recipe_steps(&script.steps, 0)?;
        if script
            .allowed_tools
            .iter()
            .any(|t| !model_api::document_dispatch::atomic_step(t.as_str()))
        {
            return Err("Candidate recipe declares unsupported/non-atomic tools; inspect candidate_runtime.v1".into());
        }
    }
    if scenario.script.steps.len() > 32
        || scenario.script.steps.is_empty()
        || scenario
            .script
            .steps
            .iter()
            .any(|s| !matches!(s, ScriptInstruction::Call(_)))
        || !scenario.script.postconditions.is_empty()
    {
        return Err("Scenario requires 1..32 flat calls and no claimed postconditions; observations are not acceptance".into());
    }
    if let Some(observation) = &scenario.after_reopen {
        if !scenario.round_trip
            || !matches!(observation.mutation_scope, MutationScope::None)
            || observation.steps.is_empty()
            || observation.steps.len() > 32
            || observation
                .steps
                .iter()
                .any(|s| !matches!(s, ScriptInstruction::Call(_)))
            || !observation.postconditions.is_empty()
            || observation
                .allowed_tools
                .iter()
                .any(|t| !model_api::document_dispatch::read_only(t.as_str()))
        {
            return Err("Post-reopen observations require round_trip, scope none, 1..32 flat native read-only calls and no claimed postconditions".into());
        }
    }
    if serde_json::to_vec(&request.asset)
        .map_err(|e| e.to_string())?
        .len()
        > 1_048_576
    {
        return Err("Candidate exceeds scenario byte bound".into());
    }
    if serde_json::to_vec(&scenario)
        .map_err(|e| e.to_string())?
        .len()
        > 1_048_576
    {
        return Err("Scenario exceeds 1 MiB".into());
    }
    let checked = knowledge_cloud::check_candidate(
        &World::new(),
        knowledge_cloud::CandidateCheck {
            catalog_queries: vec![],
            asset: request.asset.clone(),
            driver_cases: if is_parametric {
                vec![request.drivers.clone()]
            } else {
                vec![]
            },
        },
    )?;
    let members = checked["parametric_cases"][0]["members"]
        .as_array()
        .map_or(0, Vec::len);
    if is_parametric && !(1..=128).contains(&members) {
        return Err("Candidate requires 1..128 members".into());
    }
    let revision = checked["content_hash"]
        .as_str()
        .ok_or("Candidate hash missing")?
        .to_string();
    let mut w = empty_world(context);
    knowledge_cloud::install_payload(
        &mut w,
        knowledge_cloud::AdmittedAsset {
            scope_sha256: None,
            asset: request.asset,
            revision: revision.clone(),
        },
    )?;
    let mut dispatcher = Dispatcher {
        world: &mut w,
        calls: vec![],
    };
    let replay = crate::curation::replay::replay(
        &scenario.script,
        scenario.parameters.clone(),
        &mut dispatcher,
        &crate::curation::procedural_session::AlwaysPassOracle,
    );
    let execution_error = match (scenario.expect_failure, replay) {
        (false, Ok(_)) => None,
        (true, Err(error)) => Some(error.to_string()),
        (false, Err(error)) => return Err(error.to_string()),
        (true, Ok(_)) => return Err("Scenario expected rejection, but execution succeeded".into()),
    };
    let calls = dispatcher.calls;
    prepare_geometry(&mut w)?;
    let before = state(&mut w)?;
    let mut history = Value::Null;
    if scenario.undo_redo {
        if w.resource::<History>().undo_stack_len() == 0 {
            return Err("Scenario has no undoable command".into());
        }
        w.resource_mut::<PendingCommandQueue>().queue_undo();
        crate::plugins::commands::flush_queued_commands(&mut w);
        let undone = state(&mut w)?;
        w.resource_mut::<PendingCommandQueue>().queue_redo();
        crate::plugins::commands::flush_queued_commands(&mut w);
        history = json!({"after_undo":undone,"after_redo":state(&mut w)?});
    }
    let mut roundtrip = Value::Null;
    if scenario.round_trip {
        let bytes = persistence::capture_project_file_bytes(&mut w)?;
        if bytes.len() > 4_194_304 {
            return Err("Scenario native snapshot exceeds 4 MiB".into());
        }
        persistence::open_project_bytes(&mut w, &bytes)?;
        prepare_geometry(&mut w)?;
        roundtrip = json!({"bytes":bytes.len(),"after_reopen":state(&mut w)?});
        if let Some(observation) = &scenario.after_reopen {
            let mut dispatcher = Dispatcher {
                world: &mut w,
                calls: vec![],
            };
            crate::curation::replay::replay(
                observation,
                scenario.parameters,
                &mut dispatcher,
                &crate::curation::procedural_session::AlwaysPassOracle,
            )
            .map_err(|e| format!("Post-reopen observation failed: {e}"))?;
            roundtrip["observations"] = json!(dispatcher.calls);
            // This phase may inspect native geometry but must preserve authored
            // state. Bind its actual results to the reopened snapshot.
            if state(&mut w)? != roundtrip["after_reopen"] {
                return Err("Post-reopen read-only observations changed authored state".into());
            }
        }
    }
    prepare_geometry(&mut w)?;
    let final_state = state(&mut w)?;
    let mut parts = vec![];
    fn meshes<P: Primitive + MeshGenerator>(w: &mut World, parts: &mut Vec<(Mesh, Transform)>) {
        use crate::plugins::modeling::occurrence::GeneratedOccurrencePart;
        let mut q = w.query::<(
            &P,
            Option<&ShapeRotation>,
            Option<&GeneratedOccurrencePart>,
            Option<&GlobalTransform>,
        )>();
        for (p, r, generated, global) in q.iter(w) {
            if generated.is_some() {
                // The ordinary occurrence renderer owns slot and root placement.
                // Its mesh is local; using the primitive centre again would
                // apply the slot offset twice and omit the parent transform.
                if let Some(global) = global {
                    parts.push((p.to_bevy_mesh(Quat::IDENTITY), global.compute_transform()));
                }
            } else {
                let r = r.copied().unwrap_or_default().0;
                parts.push((p.to_bevy_mesh(r), p.entity_transform(r)));
            }
        }
    }
    meshes::<BoxPrimitive>(&mut w, &mut parts);
    meshes::<ProfileExtrusion>(&mut w, &mut parts);
    // Root occurrences and frozen/deformable compound parts already hold the
    // renderer's cached mesh. Reuse that result; never reinterpret Definitions.
    let mut q = w.query_filtered::<(&Mesh3d, &GlobalTransform), (
        Without<BoxPrimitive>,
        Without<ProfileExtrusion>,
    )>();
    for (handle, global) in q.iter(&w) {
        let mesh = w
            .resource::<Assets<Mesh>>()
            .get(&handle.0)
            .ok_or("Candidate mesh missing")?;
        parts.push((mesh.clone(), global.compute_transform()));
    }
    let vertices: usize = parts.iter().map(|(m, _)| m.count_vertices()).sum();
    if (parts.is_empty() && execution_error.is_none()) || vertices > 100_000 {
        return Err("Scenario must produce 1..100000 render vertices".into());
    }
    let geometry_ids: Vec<_> = w
        .query::<(
            &ElementId,
            Option<&BoxPrimitive>,
            Option<&ProfileExtrusion>,
            Option<&crate::plugins::modeling::occurrence::OccurrenceIdentity>,
            Option<&Mesh3d>,
        )>()
        .iter(&w)
        .filter(|(_, b, p, occurrence, mesh)| {
            b.is_some() || p.is_some() || occurrence.is_some() || mesh.is_some()
        })
        .map(|(id, _, _, _, _)| id.0)
        .collect();
    let observed = if geometry_ids.is_empty() {
        json!({"element_ids":[],"checks":"not_run_no_geometry"})
    } else {
        super::observations(&w, geometry_ids.clone())?
    };
    let aabb = if geometry_ids.is_empty() {
        None
    } else {
        model_api::handle_get_world_aabb(
            &w,
            model_api::GetWorldAabbRequest {
                element_ids: geometry_ids,
            },
        )?
        .combined
    };
    // A rejected empty scene is useful evidence. This neutral camera frame
    // adds no geometry and is not reported as authored bounds.
    let bounds = match aabb {
        Some(aabb) => crate::authored_entity::EntityBounds {
            min: Vec3::from_array(aabb.min.map(|v| v as f32)),
            max: Vec3::from_array(aabb.max.map(|v| v as f32)),
        },
        None if execution_error.is_some() => crate::authored_entity::EntityBounds {
            min: Vec3::splat(-1.),
            max: Vec3::splat(1.),
        },
        None => return Err("Scenario bounds missing".into()),
    };
    if !bounds.min.is_finite()
        || !bounds.max.is_finite()
        || (bounds.max - bounds.min).length() > 100_000.
    {
        return Err("Scenario bounds invalid".into());
    }
    Ok(Scene {
        parts,
        bounds,
        report: json!({"schema":"talos3d.candidate-scenario-observation.v1","content_hash":revision,"calls":calls,"execution_error":execution_error,"empty_scene":vertices==0,"before_persistence":before,"history":history,"round_trip":roundtrip,"final_state":final_state,"geometry":observed,"mesh_vertices":vertices,"cpu_elapsed_ms":started.elapsed().as_secs_f64()*1000.,"model_modified":false,"installed":false,"released":false,"rendered":false,"limitations":["Curator-created synthetic scenario, not private-project evidence or independent qualification.","Only the advertised native tool and geometry subset is supported.","AABB overlaps and floating checks are approximate; no structural engineering approval."]}),
    })
}
