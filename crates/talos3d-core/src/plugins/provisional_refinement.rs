//! Component maturity and deferred curation are independent of render detail.
//! All project changes use captured edit plans. Discovery never changes a project.
use crate::plugins::{
    command_registry::{CommandCategory, CommandDescriptor, CommandRegistryAppExt, CommandResult},
    history::{History, ModelRevision},
    identity::ElementId,
    modeling::{
        definition::{
            Definition, DefinitionLibraryRegistry, DefinitionLibraryScope, DefinitionLookup,
            DefinitionSnapshot, OverridePolicy,
        },
        definition_assets::DefinitionWorldExt,
    },
    refinement::{
        refinement_goal_coverage, RefinementGoalRegistry, RefinementState, RefinementStateComponent,
    },
};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Generic runtime shared by native and browser MCP, independent of GUI composition.
pub struct ProvisionalRefinementPlugin;
impl Plugin for ProvisionalRefinementPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RefinementOverview>()
            .register_command(
                descriptor(
                    "component.set_automatic",
                    "Pause or authorize compatible provisional replacement",
                ),
                continuation::automatic_command,
            )
            .register_command(
                descriptor(
                    "component.defer",
                    "Keep provisional components while awaiting curation",
                ),
                continuation::defer_command,
            )
            .register_command(
                descriptor(
                    "component.replace_provisional",
                    "Plan a compatible curated replacement",
                ),
                continuation::replace_command,
            )
            .register_command(
                descriptor(
                    "component.upgrade_revision",
                    "Move replaced components to a later released revision of the same asset",
                ),
                continuation::upgrade_command,
            )
            .register_command(
                descriptor(
                    "component.continuations",
                    "Inspect provisional components and curator continuation",
                ),
                continuation::list_command,
            )
            .register_command(
                descriptor(
                    "component.find_fallback",
                    "Find the highest compatible available component refinement",
                ),
                find_command,
            )
            .register_command(
                descriptor(
                    "refinement.overview",
                    "Inspect actual refinement coverage and requested goals",
                ),
                overview_command,
            )
            .add_systems(
                Update,
                (delivery::update, continuation::advance, update_overview)
                    .chain()
                    .before(super::egui_chrome::EguiChromeSystems),
            );
    }
}

/// A curator's component-level declaration, not a promotion of its host/model.
/// The compatibility key identifies one interchangeable design family; matching
/// it is necessary but does not bypass controls, hosting or geometric validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ComponentRefinement {
    pub element_class: String,
    pub compatibility_key: String,
    pub resolved_state: RefinementState,
    #[serde(default)]
    pub unresolved_decisions: Vec<String>,
}
impl ComponentRefinement {
    pub fn validate(&self) -> Result<(), String> {
        if self.element_class.trim().is_empty()
            || self.compatibility_key.trim().is_empty()
            || self.element_class.len() > 256
            || self.compatibility_key.len() > 256
            || self.unresolved_decisions.len() > 64
            || self.unresolved_decisions.iter().any(|s| s.len() > 2048)
        {
            return Err("Component refinement requires bounded class, compatibility identity and unresolved decisions".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct FindFallbackRequest {
    pub element_class: String,
    pub target_state: RefinementState,
    #[serde(default)]
    pub compatibility_key: Option<String>,
    /// Named controls in the Definition's declared units. Unknown controls are
    /// incompatible rather than silently discarded.
    #[serde(default)]
    pub controls: BTreeMap<String, Value>,
}

fn matches(definition: &Definition, request: &FindFallbackRequest) -> bool {
    definition.is_public_root()
        && definition.interface.refinement.as_ref().is_some_and(|r| {
            r.validate().is_ok()
                && r.element_class == request.element_class
                && r.resolved_state <= request.target_state
                && request
                    .compatibility_key
                    .as_ref()
                    .is_none_or(|key| key == &r.compatibility_key)
        })
        && request.controls.iter().all(|(name, value)| {
            definition.interface.parameters.get(name).is_some_and(|p| {
                p.override_policy != OverridePolicy::Locked && p.validate_value(value, name).is_ok()
            })
        })
}

pub fn find_fallback(world: &World, request: &FindFallbackRequest) -> Result<Value, String> {
    if request.element_class.trim().is_empty() || request.controls.len() > 64 {
        return Err("Supply an element class and at most 64 controls".into());
    }
    let mut candidates = Vec::new();
    let mut unknown = 0;
    let mut add = |d: &Definition, library: Option<&str>, revision: Option<String>| {
        if d.is_public_root() && d.interface.refinement.is_none() {
            unknown += 1;
        }
        if !matches(d, request) {
            return;
        }
        let contract = d.interface.refinement.as_ref().unwrap();
        candidates.push((contract.resolved_state, json!({
            "definition_id":d.id.0, "name":d.name, "library_id":library,
            "expected_revision":revision, "component_refinement":contract,
            "provisional":contract.resolved_state < request.target_state,
            "next_tool":if library.is_some(){"definition.adopt"}else{"definition.instantiate"},
            "arguments":if let Some(library)=library {json!({"library_id":library,"definition_id":d.id.0,"expected_revision":revision})}else{json!({"definition_id":d.id.0})}
        })));
    };
    if let Some(definitions) = world.try_definitions() {
        for d in definitions.list() {
            if let Ok(effective) = definitions.effective_definition(&d.id) {
                add(&effective, None, None);
            }
        }
    }
    if let Some(registry) = world.get_resource::<DefinitionLibraryRegistry>() {
        for library in registry.list() {
            if library.draft_status.is_blocked() {
                continue;
            }
            #[cfg(feature = "model-api")]
            let revision = crate::plugins::knowledge_cloud::installed_revision(
                world,
                "definition_library.v1",
                &library.id.0,
            )
            .map(|r| r.content_hash);
            #[cfg(not(feature = "model-api"))]
            let revision: Option<String> = None;
            if library.scope == DefinitionLibraryScope::SharedRelease && revision.is_none() {
                continue;
            }
            let mut snapshot = DefinitionSnapshot::default();
            for d in library.definitions.values() {
                snapshot.insert(d.clone());
            }
            for d in library.definitions.values() {
                if let Ok(effective) = snapshot.effective_definition(&d.id) {
                    add(&effective, Some(&library.id.0), revision.clone());
                }
            }
        }
    }
    candidates.sort_by(|a, b| {
        b.0.cmp(&a.0).then_with(|| {
            a.1["definition_id"]
                .as_str()
                .cmp(&b.1["definition_id"].as_str())
        })
    });
    let best = candidates.first().map(|c| c.0);
    let total = candidates.len();
    let results: Vec<_> = candidates.into_iter().take(64).map(|(_, c)| c).collect();
    Ok(
        json!({"requested_state":request.target_state, "best_available_state":best,
        "candidates":results,"candidate_count":total,"truncated":total>64,
        "revision_upgrades":continuation::upgrade_candidates(world,Some(&request.element_class)),
        "definitions_with_undeclared_refinement":unknown,
        "state":if best.is_some(){"available"}else{"CorpusGap"},
        "curator_next_tool":"request_corpus_expansion",
        "notice":"Search is highest compatible available level at or below the target. An undeclared level is unknown; render LOD and component names do not establish maturity. Discovery does not adopt or place anything. If target coverage is missing, report the gap, retain the returned event_id and mark interim occurrences provisional. A private heuristic archetype requires explicit user authorization and remains Conceptual; shared knowledge is curator-only."}),
    )
}

#[derive(Resource, Default)]
pub struct RefinementOverview {
    pub headline: String,
    pub detail: String,
    pub value: Value,
    pub recompute_count: u64,
    revision: Option<ModelRevision>,
    goal_generation: u64,
    notice_generation: u64,
}

/// Recompute at the authored revision boundary, never on pointer movement or
/// each frame. Rendering reads two cached strings and performs no scene work.
pub fn update_overview(world: &mut World) {
    let revision = world.get_resource::<History>().map(History::revision_token);
    let notice_generation = world
        .get_resource::<continuation::ContinuationRuntime>()
        .map_or(0, |r| r.generation);
    let goal_generation = world
        .get_resource::<RefinementGoalRegistry>()
        .map_or(0, |r| r.generation());
    if world.get_resource::<RefinementOverview>().is_some_and(|v| {
        v.revision == revision
            && v.goal_generation == goal_generation
            && v.notice_generation == notice_generation
            && !v.value.is_null()
    }) {
        return;
    }
    let started = bevy::platform::time::Instant::now();
    let recompute_count = world
        .get_resource::<RefinementOverview>()
        .map_or(1, |v| v.recompute_count.wrapping_add(1));
    let mut counts = BTreeMap::<String, usize>::new();
    let mut undeclared = 0;
    let mut entity_count = 0;
    // One bounded-by-model scan after an authored edit. Incidental component
    // parts cannot lower the assembly headline; counts are explicitly coverage.
    // Build the ancestry index once. Parked descendants are excluded without
    // invoking the per-entity relation query (which would turn this into O(N²)).
    let mut parents = BTreeMap::new();
    let mut children = BTreeMap::<u64, Vec<u64>>::new();
    let mut parked = std::collections::BTreeSet::new();
    let mut members = std::collections::BTreeSet::new();
    for e in world.iter_entities() {
        if let Some(a) = e.get::<crate::plugins::modeling::assembly::SemanticAssembly>() {
            members.extend(a.members.iter().map(|m| m.target.0));
        }
        if let Some(r) = e.get::<crate::plugins::modeling::assembly::SemanticRelation>() {
            if r.relation_type == "refinement_of" {
                parents.insert(r.source.0, r.target.0);
                children.entry(r.target.0).or_default().push(r.source.0);
            }
        }
        if let Some(b) = e.get::<crate::plugins::refinement::RefinementBranch>() {
            if b.status == crate::plugins::refinement::RefinementBranchStatus::Parked {
                parked.insert(b.child_element_id);
            }
        }
    }
    let mut queue: Vec<_> = parked.iter().copied().collect();
    while let Some(id) = queue.pop() {
        if let Some(ids) = children.get(&id) {
            for child in ids {
                if parked.insert(*child) {
                    queue.push(*child);
                }
            }
        }
    }
    let mut root_counts = BTreeMap::<String, usize>::new();
    let mut definition_states = std::collections::HashMap::new();
    for entity in world.iter_entities() {
        let Some(id) = entity.get::<ElementId>() else {
            continue;
        };
        if parked.contains(&id.0) {
            continue;
        }
        entity_count += 1;
        let state = entity
            .get::<RefinementStateComponent>()
            .map(|s| s.state)
            .or_else(|| {
                let occurrence = entity.get::<super::modeling::occurrence::OccurrenceIdentity>()?;
                *definition_states
                    .entry(occurrence.definition_id.clone())
                    .or_insert_with(|| {
                        world
                            .try_definitions()?
                            .effective_definition(&occurrence.definition_id)
                            .ok()?
                            .interface
                            .refinement
                            .map(|r| r.resolved_state)
                    })
            });
        if let Some(state) = state {
            *counts.entry(state.as_str().into()).or_default() += 1;
            if !parents.contains_key(&id.0) && !members.contains(&id.0) {
                *root_counts.entry(state.as_str().into()).or_default() += 1;
            }
        } else {
            undeclared += 1;
        }
    }
    let goals: Vec<Value> = world.get_resource::<RefinementGoalRegistry>().map(|r| r.iter()
        .filter(|g| g.status.tracks_progress())
        .map(|g| json!({"goal_id":g.goal_id,"status":g.status,"coverage":refinement_goal_coverage(world,g)})).collect()).unwrap_or_default();
    let targets: std::collections::BTreeSet<_> = goals
        .iter()
        .flat_map(|g| g["coverage"].as_array().into_iter().flatten())
        .filter_map(|c| c["target_state"].as_str().map(str::to_string))
        .collect();
    let actual = if root_counts.len() == 1 {
        let level = root_counts.keys().next().unwrap();
        if undeclared > 0 {
            format!("{level} + undeclared")
        } else {
            level.clone()
        }
    } else if root_counts.is_empty() {
        "Undeclared".into()
    } else {
        "Mixed".into()
    };
    let target = if targets.is_empty() {
        "Not set".into()
    } else {
        targets.into_iter().collect::<Vec<_>>().join(", ")
    };
    let (pending, continuations) = continuation::summary(world);
    let component_targets: std::collections::BTreeSet<_> = continuations
        .iter()
        .filter_map(|c| c["requested_state"].as_str())
        .collect();
    let target = if target == "Not set" && !component_targets.is_empty() {
        component_targets.into_iter().collect::<Vec<_>>().join(", ")
    } else {
        target
    };
    let headline = format!("Refinement: {actual}  |  Target: {target}  |  Provisional: {pending}");
    let detail = format!("Active content coverage: {}. {undeclared} elements have no declared level. Targets are requests; view lenses and incoming releases do not promote the model.",counts.iter().map(|(k,v)|format!("{k}: {v}")).collect::<Vec<_>>().join(", "));
    if let Some(mut bar) = world.get_resource_mut::<crate::plugins::ui::StatusBarData>() {
        bar.refinement_text = headline.clone();
        bar.refinement_detail = detail.clone();
    }
    world.insert_resource(RefinementOverview { headline,detail,goal_generation,notice_generation,recompute_count,value:json!({"diagnostics":{"overview_recompute_count":recompute_count,"overview_recompute_ms":started.elapsed().as_secs_f64()*1000.0},"active_coverage":counts,"root_coverage":root_counts,"undeclared_count":undeclared,"entity_count":entity_count,"goals":goals,"provisional_components":continuations,"requested_target":target,"actual_summary":actual}),revision });
}

pub fn find_command(world: &mut World, args: &Value) -> Result<CommandResult, String> {
    let request = serde_json::from_value(args.clone())
        .map_err(|e| format!("Invalid fallback request: {e}"))?;
    Ok(CommandResult {
        output: Some(find_fallback(world, &request)?),
        ..Default::default()
    })
}
pub fn overview_command(world: &mut World, _args: &Value) -> Result<CommandResult, String> {
    update_overview(world);
    Ok(CommandResult {
        output: Some(world.resource::<RefinementOverview>().value.clone()),
        ..Default::default()
    })
}
pub fn descriptor(id: &str, description: &str) -> CommandDescriptor {
    CommandDescriptor {
        id: id.into(),
        label: description.into(),
        description: description.into(),
        category: CommandCategory::Edit,
        parameters: None,
        version: 1,
        default_shortcut: None,
        icon: None,
        hint: None,
        requires_selection: false,
        show_in_menu: false,
        activates_tool: None,
        capability_id: Some("modeling".into()),
    }
}

pub mod continuation;

#[cfg(feature = "model-api")]
pub mod delivery;
#[cfg(not(feature = "model-api"))]
mod delivery {
    pub fn update(_: &mut bevy::prelude::World) {}
    pub fn status(_: &bevy::prelude::World) -> Option<&str> {
        None
    }
}
#[cfg(feature = "model-api")]
pub mod ui;
