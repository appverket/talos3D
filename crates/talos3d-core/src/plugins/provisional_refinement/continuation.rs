//! Durable private continuation attached to existing component occurrences.
//! It is neither shared knowledge nor a second refinement state. Releases replace
//! only an unchanged, explicitly authorized interim scope; promotion stays gated.
use super::*;
use crate::{
    authored_entity::{snapshot_fingerprint, BoxedEntity, EntityBounds},
    plugins::{
        authored_edit_plan::{
            self, definition_state::ExtensionChange, AuthoredEditPlan, AuthoredEditPlanRegistry,
            PlanContext,
        },
        definition_adoption::{self, AdoptionRequest},
        history::apply_pending_history_commands,
        modeling::{
            assembly::SemanticRelation,
            definition::{DefinitionId, DefinitionLookup, DefinitionSnapshot},
            occurrence::{component_geometry_profile, OccurrenceSnapshot},
        },
        persistence::ProjectExtensions,
    },
    semantics::SemanticPlan,
};
use std::collections::{BTreeSet, HashSet};
const KEY: &str = "core.provisional_components.v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DeferRequest {
    /// Existing interim linked occurrences, at most 32 per continuation.
    pub occurrence_ids: Vec<u64>,
    pub requested_state: RefinementState,
    pub event_id: String,
    pub gap_id: String,
    pub rationale: String,
    #[serde(default)]
    pub refinement_goal_id: Option<String>,
    /// Explicit authorization to replace unchanged interim components.
    #[serde(default)]
    pub auto_replace: bool,
    /// Re-plan an existing continuation after inspecting current user edits.
    #[serde(default)]
    pub continuation_id: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Continuation {
    pub id: String,
    pub intent: DeferRequest,
    pub component: ComponentRefinement,
    pub basis: String,
    pub delivery_receipt: Value,
    pub state: String,
    pub replacement: Option<Value>,
    /// Set when the replacement itself was applied through a standing automatic
    /// authorization: later released remedies of the installed revision may then
    /// be applied automatically through the same shared plan. Undo pauses it.
    #[serde(default)]
    pub upgrade_authorized: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ReplaceRequest {
    pub continuation_id: String,
    pub library_id: String,
    pub definition_id: String,
    pub expected_revision: String,
    #[serde(default)]
    pub preview: bool,
}
pub(super) fn records(world: &World) -> Result<BTreeMap<String, Continuation>, String> {
    world
        .get_resource::<ProjectExtensions>()
        .and_then(|e| e.0.get(KEY))
        .map(|v| {
            serde_json::from_value(v.clone())
                .map_err(|e| format!("Invalid provisional component metadata: {e}"))
        })
        .unwrap_or_else(|| Ok(BTreeMap::new()))
}
fn extension(
    world: &World,
    values: &BTreeMap<String, Continuation>,
) -> Result<ExtensionChange, String> {
    Ok(ExtensionChange {
        key: KEY.into(),
        before: world
            .get_resource::<ProjectExtensions>()
            .and_then(|e| e.0.get(KEY))
            .cloned(),
        after: Some(serde_json::to_value(values).map_err(|e| e.to_string())?),
    })
}
fn occurrence(snapshot: &BoxedEntity) -> Result<&OccurrenceSnapshot, String> {
    snapshot
        .0
        .as_any()
        .downcast_ref::<OccurrenceSnapshot>()
        .ok_or("Only existing linked component occurrences may be provisional".into())
}
fn closure(
    world: &World,
    ids: impl IntoIterator<Item = DefinitionId>,
) -> Result<DefinitionSnapshot, String> {
    let mut result = DefinitionSnapshot::default();
    let mut queue: Vec<_> = ids.into_iter().collect();
    while let Some(id) = queue.pop() {
        if result.get(&id).is_some() {
            continue;
        }
        if result.list().len() >= 2048 {
            return Err("Component dependency closure exceeds 2048 Definitions".into());
        }
        let d = world
            .definitions()
            .get(&id)
            .cloned()
            .ok_or_else(|| format!("Missing component dependency {}", id.0))?;
        if let Some(base) = &d.base_definition_id {
            queue.push(base.clone());
        }
        if let Some(compound) = &d.body.compound {
            queue.extend(compound.child_slots.iter().map(|s| s.definition_id.clone()));
        }
        result.insert(d);
    }
    Ok(result)
}
/// Capture once per requested operation. Placement, overrides, material, host,
/// opening and all touching relation identities participate in the edit fence.
fn basis(
    world: &World,
    ids: &[u64],
) -> Result<(String, Vec<BoxedEntity>, DefinitionSnapshot), String> {
    let own = authored_edit_plan::capture_snapshot_index(world, ids.iter().copied().map(ElementId));
    if own.len() != ids.len() {
        return Err(
            "A provisional occurrence is missing or duplicated; re-plan current intent".into(),
        );
    }
    let mut dependencies: BTreeSet<_> = own.keys().copied().collect();
    let mut definitions = Vec::new();
    for (_, s) in own.values() {
        let o = occurrence(s)?;
        definitions.push(o.identity.definition_id.clone());
        if let Some(host) = &o.identity.hosting {
            dependencies.extend(host.host_element_id);
            dependencies.extend(host.opening_element_id);
        }
    }
    let mut relations = BTreeMap::new();
    for e in world.iter_entities() {
        if let (Some(id), Some(r)) = (e.get::<ElementId>(), e.get::<SemanticRelation>()) {
            if dependencies.contains(&r.source) || dependencies.contains(&r.target) {
                relations.insert(id.0, r.clone());
            }
        }
    }
    for relation in relations.values() {
        dependencies.insert(relation.source);
        dependencies.insert(relation.target);
    }
    let captures = authored_edit_plan::capture_snapshot_index(world, dependencies.iter().copied());
    if captures.len() != dependencies.len() {
        return Err("A component host/opening is missing; re-plan current intent".into());
    }
    let fingerprints: BTreeMap<_, _> = captures
        .iter()
        .map(|(id, (_, s))| {
            s.0.plan_fingerprint()
                .map(|(h, _)| (id.0, h.to_hex().to_string()))
        })
        .collect::<Result<_, _>>()?;
    let definitions = closure(world, definitions)?;
    let hash = snapshot_fingerprint(
        &json!({"entities":fingerprints,"definitions":definitions,"relations":relations}),
    )?
    .0
    .to_hex()
    .to_string();
    Ok((
        hash,
        own.into_values().map(|(_, s)| s).collect(),
        definitions,
    ))
}
fn publish(world: &mut World, plan: AuthoredEditPlan, preview: bool) -> Result<Value, String> {
    world.init_resource::<AuthoredEditPlanRegistry>();
    let plan = world
        .resource_mut::<AuthoredEditPlanRegistry>()
        .publish(plan)
        .map_err(|e| e.to_string())?;
    let result = authored_edit_plan::requests::inspect(world, &plan);
    if !preview {
        let before = world.resource::<History>().revision_token();
        authored_edit_plan::queue_captured_plan(world, plan.plan_id())
            .map_err(|e| e.to_string())?;
        apply_pending_history_commands(world);
        if before == world.resource::<History>().revision_token() {
            return Err("Continuation edit was refused by the command pipeline".into());
        }
    }
    Ok(result)
}
fn context(kind: &str, intent: &str) -> PlanContext {
    PlanContext {
        planner_id: "core.provisional_component".into(),
        planner_version: 1,
        request_kind: kind.into(),
        mutation_scope: "explicit_component_occurrences".into(),
        intent: intent.into(),
        ..Default::default()
    }
}
pub fn defer(world: &mut World, request: DeferRequest) -> Result<Value, String> {
    authored_edit_plan::requests::ensure_authored_base(world)?;
    if request.occurrence_ids.is_empty()
        || request.occurrence_ids.len() > 32
        || request.gap_id.trim().is_empty()
        || request.rationale.trim().is_empty()
        || request.rationale.len() > 4096
        || uuid::Uuid::parse_str(&request.event_id).is_err()
    {
        return Err("Supply 1–32 linked occurrences, a real curator event_id, CorpusGap id and bounded rationale".into());
    }
    // Reporting without a configured host uses the same local-only default as
    // request_corpus_expansion. A real receipt is still required; this grants no
    // export consent and does not fabricate curator intake.
    #[cfg(feature = "model-api")]
    let reporting_policy = world
        .get_resource::<crate::plugins::curation::reporting::HarnessIncidentPolicy>()
        .cloned()
        .unwrap_or_default();
    #[cfg(feature = "model-api")]
    let receipt = world
        .get_resource::<crate::plugins::curation::reporting::HarnessIncidentStore>()
        .ok_or("Curator reporting is unavailable")?
        .local_receipt(&request.event_id, &reporting_policy)?;
    #[cfg(not(feature = "model-api"))]
    let receipt = json!({"event_id":request.event_id,"submitted":false});
    if let Some(goal) = &request.refinement_goal_id {
        if world
            .get_resource::<RefinementGoalRegistry>()
            .and_then(|r| r.get(goal))
            .is_none()
        {
            return Err("Unknown refinement goal".into());
        }
    }
    let (signature, snapshots, definitions) = basis(world, &request.occurrence_ids)?;
    let mut component = None;
    for snapshot in &snapshots {
        let o = occurrence(snapshot)?;
        let d = definitions.effective_definition(&o.identity.definition_id)?;
        let r=d.interface.refinement.ok_or("Interim Definition needs an explicit component refinement declaration; never infer it from LOD")?;
        r.validate()?;
        if r.resolved_state >= request.requested_state {
            return Err("Interim component must be below the requested target".into());
        }
        if component.as_ref().is_some_and(|c| c != &r) {
            return Err(
                "One continuation must contain compatible linked components of the same maturity"
                    .into(),
            );
        }
        component = Some(r);
    }
    if receipt["applicability"]["element_class"]
        .as_str()
        .is_some_and(|class| class != component.as_ref().unwrap().element_class)
    {
        return Err("Curator event belongs to a different component class".into());
    }
    let mut values = records(world)?;
    if values.len() >= 256 && request.continuation_id.is_none() {
        return Err("Project continuation limit reached".into());
    }
    let id = request
        .continuation_id
        .clone()
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    if request.continuation_id.is_some() && !values.contains_key(&id) {
        return Err("Unknown continuation to re-plan".into());
    }
    let requested: HashSet<_> = request.occurrence_ids.iter().copied().collect();
    if values.values().any(|r| {
        r.id != id
            && r.state == "waiting"
            && r.intent
                .occurrence_ids
                .iter()
                .any(|i| requested.contains(i))
    }) {
        return Err("An occurrence already has a pending continuation".into());
    }
    let record = Continuation {
        id: id.clone(),
        intent: request,
        component: component.unwrap(),
        basis: signature,
        delivery_receipt: receipt,
        state: "waiting".into(),
        replacement: None,
        upgrade_authorized: false,
    };
    values.insert(id.clone(), record.clone());
    let plan = AuthoredEditPlan::capture(
        world,
        None,
        world.resource::<History>().revision_token(),
        context(
            "component.defer",
            "Keep honest interim components while the curator develops the requested target",
        ),
        vec![],
        vec![],
        SemanticPlan::none(),
    )
    .map_err(|e| e.to_string())?
    .with_definition_changes(world, vec![], vec![extension(world, &values)?], vec![])
    .map_err(|e| e.to_string())?;
    publish(world, plan, false)?;
    Ok(
        json!({"continuation":record,"message":if record.delivery_receipt["submitted"]==true{"The curator has been notified. Work can continue with the provisional component; a compatible release will be planned against current project state."}else{"The gap is recorded locally but has not reached the curator. Independent work can continue; inspect get_harness_incident_status before claiming notification."},"next_tool":"component.continuations"}),
    )
}

/// A successor may declare hosted requirements its predecessor left implicit,
/// but only ones the occurrence's current hosting already satisfies. Existing
/// requirements must be kept unchanged; anything unverifiable needs a new plan.
fn hosted_requirements_met(
    old: &crate::plugins::modeling::definition::Interface,
    new: &crate::plugins::modeling::definition::Interface,
    o: &OccurrenceSnapshot,
) -> Result<(), String> {
    if old
        .hosted_requirements
        .iter()
        .any(|r| !new.hosted_requirements.contains(r))
    {
        return Err("Hosting interface changed; a new hosted placement plan is required".into());
    }
    let hosting = o.identity.hosting.as_ref();
    let binding = hosting.and_then(|h| h.binding.as_ref());
    for r in new
        .hosted_requirements
        .iter()
        .filter(|r| !old.hosted_requirements.contains(r))
    {
        let unmet = |why: &str| {
            Err(format!(
                "Replacement adds hosted requirement {} that the current placement does not satisfy ({why}); a new hosted placement plan is required",
                r.requirement_id
            ))
        };
        let Some(h) = hosting.filter(|h| h.host_element_id.is_some()) else {
            return unmet("not hosted");
        };
        if !r.accepted_contract_kinds.is_empty()
            && !binding
                .and_then(|b| b.contract_kind.as_ref())
                .is_some_and(|k| r.accepted_contract_kinds.contains(k))
        {
            return unmet("contract kind");
        }
        if !r.accepted_capability_ids.is_empty()
            && !binding
                .and_then(|b| b.host_capability_id.as_ref())
                .is_some_and(|c| r.accepted_capability_ids.contains(c))
        {
            return unmet("host capability");
        }
        if binding
            .and_then(|b| b.interaction_kind)
            .is_some_and(|k| !r.supports_interaction(k))
        {
            return unmet("interaction kind");
        }
        if !r.required_host_obligations.is_empty() {
            return unmet("host obligations");
        }
        let feature = h
            .opening_element_id
            .or(binding.and_then(|b| b.host_feature_element_id));
        if r.interaction_kinds
            .iter()
            .any(|k| k.requires_host_feature())
            && feature.is_none()
        {
            return unmet("no host feature");
        }
        if let Some(p) = &r.penetration {
            if let Some(c) = p
                .clearance_parameters
                .iter()
                .find(|c| new.parameters.get(c).is_none())
            {
                return unmet(&format!("missing clearance control {c}"));
            }
        }
    }
    Ok(())
}

const ENVELOPE_TOLERANCE: f32 = 0.0001;

/// The host feature void (for example a through-wall opening) the occurrence
/// currently fills, in the occurrence's local frame. None when unhosted or when
/// the feature does not report oriented bounds.
fn host_feature_void(world: &World, o: &OccurrenceSnapshot) -> Option<EntityBounds> {
    let h = o.identity.hosting.as_ref()?;
    let feature = h
        .opening_element_id
        .or(h.binding.as_ref().and_then(|b| b.host_feature_element_id))?;
    let to_local = o.rotation.inverse();
    let frame = authored_edit_plan::capture_snapshot(world, feature)?
        .0
        .bounds_in_frame(to_local)?;
    let shift = to_local * o.offset;
    let (a, b) = ((frame.min - shift) / o.scale, (frame.max - shift) / o.scale);
    Some(EntityBounds {
        min: a.min(b),
        max: a.max(b),
    })
}

/// A successor must still fill the interim's reserved envelope. It may grow
/// only into the host feature void that placement already reserves; anything
/// smaller or outside that space needs a coordinated placement plan.
fn envelope_preserved(
    old: &EntityBounds,
    new: &EntityBounds,
    void: Option<&EntityBounds>,
) -> Result<(), String> {
    let t = Vec3::splat(ENVELOPE_TOLERANCE);
    let reserved = void.map_or(*old, |v| EntityBounds {
        min: old.min.min(v.min),
        max: old.max.max(v.max),
    });
    let fills = new.min.cmple(old.min + t).all() && new.max.cmpge(old.max - t).all();
    let within = new.min.cmpge(reserved.min - t).all() && new.max.cmple(reserved.max + t).all();
    if fills && within {
        return Ok(());
    }
    let mm = |v: Vec3| (v * 1000.0).round().to_array();
    Err(format!(
        "Replacement changes the reserved envelope (interim {:?}..{:?} mm, release {:?}..{:?} mm, reserved {:?}..{:?} mm); a coordinated placement plan is required",
        mm(old.min),
        mm(old.max),
        mm(new.min),
        mm(new.max),
        mm(reserved.min),
        mm(reserved.max)
    ))
}

fn compatible_controls(
    old: &Definition,
    new: &Definition,
    o: &mut OccurrenceSnapshot,
) -> Result<(), String> {
    let mut old_host = serde_json::to_value(&old.interface).unwrap();
    let mut new_host = serde_json::to_value(&new.interface).unwrap();
    for key in ["parameters", "refinement", "hosted_requirements"] {
        old_host.as_object_mut().unwrap().remove(key);
        new_host.as_object_mut().unwrap().remove(key);
    }
    if old_host != new_host {
        return Err("Hosting interface changed; a new hosted placement plan is required".into());
    }
    hosted_requirements_met(&old.interface, &new.interface, o)?;
    for p in &old.interface.parameters.0 {
        let n = new
            .interface
            .parameters
            .get(&p.name)
            .ok_or_else(|| format!("Replacement is missing control {}", p.name))?;
        if p.param_type != n.param_type || p.metadata.unit != n.metadata.unit {
            return Err(format!(
                "Control {} changed type or unit; re-plan explicitly",
                p.name
            ));
        }
        let v = o
            .identity
            .overrides
            .get(&p.name)
            .unwrap_or(&p.default_value)
            .clone();
        n.validate_value(&v, &p.name)?;
        if n.override_policy == crate::plugins::modeling::definition::OverridePolicy::Locked {
            if v != n.default_value {
                return Err(format!(
                    "Replacement locks changed control {}; re-plan explicitly",
                    p.name
                ));
            }
            o.identity.overrides.0.remove(&p.name);
        } else {
            o.identity.overrides.set(p.name.clone(), v);
        }
    }
    for name in o.identity.overrides.0.keys() {
        if new.interface.parameters.get(name).is_none() {
            return Err(format!("Replacement cannot preserve override {name}"));
        }
    }
    Ok(())
}

struct PreparedReplacement {
    adopted: definition_adoption::PreparedAdoption,
    revision: crate::plugins::refinement::KnowledgeRevisionRef,
    capability: ComponentRefinement,
    before: Vec<BoxedEntity>,
    after: Vec<BoxedEntity>,
    /// Whether the successor is a release-declared remedy of the revision the
    /// occurrences currently use (always false for provisional replacement).
    declared_remedy: bool,
}

/// What a successor must satisfy beyond the shared compatibility checks
/// (family identity, controls incl. hosted requirements, reserved envelope).
enum Transition<'a> {
    /// Completes an interim continuation: exact family and requested level, must
    /// resolve additional content, and user edits since planning are fenced.
    Provisional(&'a Continuation),
    /// Moves occurrences of an adopted released Definition onto a different
    /// released revision of the same asset at the same or a higher level.
    Revision(definition_adoption::AdoptionOrigin),
}
impl Transition<'_> {
    fn check_family(
        &self,
        old: Option<&ComponentRefinement>,
        new: &ComponentRefinement,
    ) -> Result<(), String> {
        match self {
            Self::Provisional(record) => {
                if new.element_class != record.component.element_class
                    || new.compatibility_key != record.component.compatibility_key
                    || new.resolved_state != record.intent.requested_state
                {
                    return Err("Release does not match the requested component family and refinement level".into());
                }
            }
            Self::Revision(_) => {
                let old = old.ok_or("The current component declares no refinement; a revision upgrade cannot establish compatibility")?;
                if new.element_class != old.element_class
                    || new.compatibility_key != old.compatibility_key
                {
                    return Err("Revision belongs to a different component family; a revision upgrade requires the same element class and compatibility key".into());
                }
                if new.resolved_state < old.resolved_state {
                    return Err(format!(
                        "Revision would lower the refinement state ({:?} to {:?}); a lower state is never accepted",
                        old.resolved_state, new.resolved_state
                    ));
                }
            }
        }
        Ok(())
    }
}

/// The exact released revision all `ids` currently use, or why there is none.
fn revision_source(
    world: &World,
    ids: &[u64],
) -> Result<definition_adoption::AdoptionOrigin, String> {
    let own = authored_edit_plan::capture_snapshot_index(world, ids.iter().copied().map(ElementId));
    if own.is_empty() || own.len() != ids.len() {
        return Err("An occurrence is missing; re-plan current intent".into());
    }
    let mut source = None;
    for (_, snapshot) in own.values() {
        let o = occurrence(snapshot)?;
        let origin = definition_adoption::origin(world, &o.identity.definition_id)
            .filter(|o| o.revision.is_some())
            .ok_or("Occurrence is not linked to a Definition adopted from a released revision")?;
        if source.as_ref().is_some_and(|s| s != &origin) {
            return Err(
                "Occurrences use different component revisions; upgrade them separately".into(),
            );
        }
        source = Some(origin);
    }
    source.ok_or_else(|| "No occurrences".into())
}

fn installed_library_revision(
    world: &World,
    library_id: &str,
) -> Option<crate::plugins::refinement::KnowledgeRevisionRef> {
    #[cfg(feature = "model-api")]
    return crate::plugins::knowledge_cloud::installed_revision(
        world,
        "definition_library.v1",
        library_id,
    );
    #[cfg(not(feature = "model-api"))]
    {
        let _ = (world, library_id);
        None
    }
}

/// Every compatibility check a successor must pass, without mutating the
/// model. Provisional replacement and same-level revision upgrade share this
/// one preparation, so preview, commit and automatic application cannot drift.
fn prepare_successor(
    world: &World,
    ids: &[u64],
    adoption: &AdoptionRequest,
    transition: &Transition,
) -> Result<PreparedReplacement, String> {
    let (current, before, mut definitions) = basis(world, ids)?;
    if let Transition::Provisional(record) = transition {
        if record.state != "waiting" {
            return Err("Continuation has already been replaced".into());
        }
        if current != record.basis {
            return Err("Provisional component or host was edited. Inspect current state, then call component.defer with continuation_id to re-plan; no user edit was overwritten".into());
        }
    }
    let adopted = definition_adoption::prepare(world, adoption)?;
    let revision = adopted
        .revision
        .clone()
        .ok_or("Automatic continuation requires a currently admitted governed shared release")?;
    #[cfg_attr(not(feature = "model-api"), allow(unused_mut))]
    let mut declared_remedy = false;
    if let Transition::Revision(from) = transition {
        let old = from
            .revision
            .as_ref()
            .ok_or("Current revision is unknown")?;
        if old.asset_id != revision.asset_id {
            return Err("Revision belongs to a different released asset".into());
        }
        if old.content_hash == revision.content_hash {
            return Err("Occurrences already use this released revision".into());
        }
        #[cfg(feature = "model-api")]
        {
            declared_remedy = world
                .get_resource::<crate::plugins::curation::CurationReleaseStore>()
                .is_some_and(|store| {
                    store.declares_remedy(
                        &revision.asset_id,
                        &revision.content_hash,
                        &old.content_hash,
                    )
                });
        }
    }
    for change in &adopted.changes {
        if let Some(d) = &change.after {
            definitions.insert(d.clone());
        }
    }
    // Already-adopted dependencies are not in the change list.
    if definitions.get(&adopted.root).is_none() {
        for d in closure(world, [adopted.root.clone()])?.into_definitions() {
            definitions.insert(d);
        }
    }
    let mut missing = Vec::new();
    for d in definitions.list() {
        if let Some(base) = &d.base_definition_id {
            if definitions.get(base).is_none() {
                missing.push(base.clone());
            }
        }
        if let Some(compound) = &d.body.compound {
            for slot in &compound.child_slots {
                if definitions.get(&slot.definition_id).is_none() {
                    missing.push(slot.definition_id.clone());
                }
            }
        }
    }
    for d in closure(world, missing)?.into_definitions() {
        definitions.insert(d);
    }
    let new = definitions.effective_definition(&adopted.root)?;
    let capability = new
        .interface
        .refinement
        .clone()
        .ok_or("Released component has no refinement declaration")?;
    let mut after = Vec::new();
    for snapshot in &before {
        let old_occurrence = occurrence(snapshot)?;
        let old = definitions.effective_definition(&old_occurrence.identity.definition_id)?;
        transition.check_family(old.interface.refinement.as_ref(), &capability)?;
        let mut next = old_occurrence.clone();
        compatible_controls(&old, &new, &mut next)?;
        let (old_bounds, old_geometry) =
            component_geometry_profile(&definitions, &old_occurrence.identity)?;
        next.identity.definition_id = adopted.root.clone();
        next.identity.definition_version = new.definition_version;
        let (new_bounds, new_geometry) = component_geometry_profile(&definitions, &next.identity)?;
        if matches!(transition, Transition::Provisional(_))
            && old_geometry == new_geometry
            && new.domain_data == old.domain_data
        {
            return Err("Higher refinement must resolve additional content; identical geometry and semantic content cannot complete this replacement".into());
        }
        let unchanged = (old_bounds.min - new_bounds.min).abs().max_element() <= ENVELOPE_TOLERANCE
            && (old_bounds.max - new_bounds.max).abs().max_element() <= ENVELOPE_TOLERANCE;
        if !unchanged {
            envelope_preserved(
                &old_bounds,
                &new_bounds,
                host_feature_void(world, old_occurrence).as_ref(),
            )?;
        }
        // Capture-time bounds are refreshed from the world when they changed.
        next.generated_bounds = unchanged
            .then_some(old_occurrence.generated_bounds)
            .flatten();
        after.push(BoxedEntity(Box::new(next)));
    }
    Ok(PreparedReplacement {
        adopted,
        revision,
        capability,
        before,
        after,
        declared_remedy,
    })
}

fn prepare_replacement(
    world: &World,
    record: &Continuation,
    request: &ReplaceRequest,
) -> Result<PreparedReplacement, String> {
    prepare_successor(
        world,
        &record.intent.occurrence_ids,
        &AdoptionRequest {
            library_id: request.library_id.clone(),
            definition_id: request.definition_id.clone(),
            expected_revision: Some(request.expected_revision.clone()),
            preview: true,
        },
        &Transition::Provisional(record),
    )
}

/// Consume a standing automatic authorization in its own undoable step before
/// the atomic edit it authorizes. Undoing that edit then restores a paused
/// scope, including across save/reopen, rather than reapplying what the user
/// just undid. Returns whether the authorization was armed.
fn consume_authorization(
    world: &mut World,
    values: &mut BTreeMap<String, Continuation>,
    record: &mut Continuation,
    disarm: fn(&mut Continuation) -> bool,
) -> Result<bool, String> {
    if !disarm(record) {
        return Ok(false);
    }
    values.insert(record.id.clone(), record.clone());
    let consume = AuthoredEditPlan::capture(
        world,
        None,
        world.resource::<History>().revision_token(),
        context(
            "component.consume_authorization",
            "Consume the one-shot provisional replacement authorization",
        ),
        vec![],
        vec![],
        SemanticPlan::none(),
    )
    .map_err(|e| e.to_string())?
    .with_definition_changes(world, vec![], vec![extension(world, values)?], vec![])
    .map_err(|e| e.to_string())?;
    publish(world, consume, false)?;
    Ok(true)
}

/// Publish (and unless previewing, commit) a prepared successor together with
/// the updated continuation record as one undoable edit plan.
fn submit_successor(
    world: &mut World,
    prepared: PreparedReplacement,
    mut values: BTreeMap<String, Continuation>,
    record: Option<Continuation>,
    context: PlanContext,
    preview: bool,
) -> Result<Value, String> {
    let PreparedReplacement {
        adopted,
        revision,
        before,
        after,
        ..
    } = prepared;
    if let Some(record) = &record {
        values.insert(record.id.clone(), record.clone());
    }
    let mut extensions = adopted.extensions;
    if record.is_some() {
        extensions.push(extension(world, &values)?);
    }
    let plan = AuthoredEditPlan::capture(
        world,
        None,
        world.resource::<History>().revision_token(),
        context,
        before,
        after,
        SemanticPlan::none(),
    )
    .map_err(|e| e.to_string())?
    .with_definition_changes(world, adopted.changes, extensions, vec![revision])
    .map_err(|e| e.to_string())?;
    publish(world, plan, preview)
}

pub fn replace(world: &mut World, request: ReplaceRequest) -> Result<Value, String> {
    authored_edit_plan::requests::ensure_authored_base(world)?;
    let mut values = records(world)?;
    let mut record = values
        .get(&request.continuation_id)
        .cloned()
        .ok_or("Unknown continuation")?;
    if request.preview && record.intent.auto_replace {
        return Err("Pause automatic replacement with component.defer(auto_replace=false, continuation_id) before requesting a manual preview".into());
    }
    let prepared = prepare_replacement(world, &record, &request)?;
    let (revision, capability, definition_id) = (
        prepared.revision.clone(),
        prepared.capability.clone(),
        prepared.adopted.root.clone(),
    );
    let armed = if request.preview {
        record.intent.auto_replace
    } else {
        consume_authorization(world, &mut values, &mut record, |r| {
            std::mem::take(&mut r.intent.auto_replace)
        })?
    };
    record.state = "replaced".into();
    // Automatic replacement also authorizes successor revisions of this component.
    record.upgrade_authorized = armed;
    record.replacement = Some(
        json!({"library_id":request.library_id,"definition_id":definition_id,"revision":revision,"component_refinement":capability,"notice":"The component was replaced. Entity and host refinement claims are unchanged; resolve obligations and validate before promotion."}),
    );
    let plan = submit_successor(
        world,
        prepared,
        values,
        Some(record.clone()),
        context("component.replace_provisional","Replace unchanged provisional occurrences with an admitted compatible component; preserve identities, controls, placement and relations"),
        request.preview,
    )?;
    Ok(json!({"continuation":record,"preview":request.preview,"plan":plan}))
}

/// Move linked occurrences of an adopted released Definition onto a different
/// released revision of the same asset (a later revision or a declared remedy),
/// at the same or a higher refinement level.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct UpgradeRequest {
    /// A replaced continuation whose occurrences should be upgraded.
    #[serde(default)]
    pub continuation_id: Option<String>,
    /// Alternatively, up to 32 linked occurrences that all use one released revision.
    #[serde(default)]
    pub occurrence_ids: Vec<u64>,
    /// The exact installed released revision (content hash) to move to.
    pub expected_revision: String,
    /// Return the shared edit plan without changing the model.
    #[serde(default)]
    pub preview: bool,
}

struct PreparedUpgrade {
    prepared: PreparedReplacement,
    from: definition_adoption::AdoptionOrigin,
    values: BTreeMap<String, Continuation>,
    record: Option<Continuation>,
}

fn prepare_upgrade(world: &World, request: &UpgradeRequest) -> Result<PreparedUpgrade, String> {
    let values = records(world)?;
    let (ids, record) = match &request.continuation_id {
        Some(id) => {
            let record = values.get(id).ok_or("Unknown continuation")?;
            if record.state != "replaced" {
                return Err("Only a replaced continuation can be upgraded; use component.replace_provisional first".into());
            }
            (record.intent.occurrence_ids.clone(), Some(record.clone()))
        }
        None => {
            let wanted: BTreeSet<_> = request.occurrence_ids.iter().copied().collect();
            if wanted.is_empty()
                || wanted.len() > 32
                || wanted.len() != request.occurrence_ids.len()
            {
                return Err("Supply a continuation_id or 1-32 distinct occurrence_ids".into());
            }
            let record = values
                .values()
                .find(|r| {
                    r.state == "replaced"
                        && r.intent
                            .occurrence_ids
                            .iter()
                            .copied()
                            .collect::<BTreeSet<_>>()
                            == wanted
                })
                .cloned();
            (request.occurrence_ids.clone(), record)
        }
    };
    let from = revision_source(world, &ids)?;
    let prepared = prepare_successor(
        world,
        &ids,
        &AdoptionRequest {
            library_id: from.library_id.clone(),
            definition_id: from.source_definition_id.clone(),
            expected_revision: Some(request.expected_revision.clone()),
            preview: true,
        },
        &Transition::Revision(from.clone()),
    )?;
    Ok(PreparedUpgrade {
        prepared,
        from,
        values,
        record,
    })
}

pub fn upgrade(world: &mut World, request: UpgradeRequest) -> Result<Value, String> {
    authored_edit_plan::requests::ensure_authored_base(world)?;
    let PreparedUpgrade {
        prepared,
        from,
        mut values,
        mut record,
    } = prepare_upgrade(world, &request)?;
    let basis = if prepared.declared_remedy {
        "declared_remedy"
    } else {
        "later_revision"
    };
    let summary = json!({"library_id":from.library_id,"definition_id":prepared.adopted.root,
        "revision":prepared.revision,"component_refinement":prepared.capability,
        "upgraded_from":{"revision":from.revision,"source_definition_id":from.source_definition_id},
        "upgrade_basis":basis,
        "notice":"Occurrences moved to a later released revision of the same component. Identities, hosting, placement and overrides are unchanged; resolve obligations and validate before promotion."});
    if let Some(record) = record.as_mut() {
        let armed = if request.preview {
            record.upgrade_authorized
        } else {
            consume_authorization(world, &mut values, record, |r| {
                std::mem::take(&mut r.upgrade_authorized)
            })?
        };
        // Re-armed by the upgrade itself so undo pauses and redo restores automation.
        record.upgrade_authorized = armed;
        record.replacement = Some(summary.clone());
    }
    let plan = submit_successor(
        world,
        prepared,
        values,
        record.clone(),
        context("component.upgrade_revision","Move linked occurrences to a later released revision of the same component; preserve identities, controls, placement and relations"),
        request.preview,
    )?;
    Ok(json!({"continuation":record,"upgrade":summary,"preview":request.preview,"plan":plan}))
}

/// Replaced continuations whose component has a different installed released
/// revision, with the outcome of the shared compatibility checks. Bounded.
pub(super) fn upgrade_candidates(world: &World, element_class: Option<&str>) -> Vec<Value> {
    let Ok(values) = records(world) else {
        return vec![];
    };
    let mut found = Vec::new();
    for r in values.values().filter(|r| {
        r.state == "replaced" && element_class.is_none_or(|c| c == r.component.element_class)
    }) {
        let Ok(from) = revision_source(world, &r.intent.occurrence_ids) else {
            continue;
        };
        let Some(installed) = installed_library_revision(world, &from.library_id) else {
            continue;
        };
        if from.revision.as_ref().is_none_or(|old| {
            old.asset_id != installed.asset_id || old.content_hash == installed.content_hash
        }) {
            continue;
        }
        let request = UpgradeRequest {
            continuation_id: Some(r.id.clone()),
            occurrence_ids: vec![],
            expected_revision: installed.content_hash.clone(),
            preview: true,
        };
        let outcome = match prepare_upgrade(world, &request) {
            Ok(p) => json!({"compatible":true,"declared_remedy":p.prepared.declared_remedy}),
            Err(e) => json!({"compatible":false,"refusal":e}),
        };
        found.push(json!({"continuation_id":r.id,"occurrence_ids":r.intent.occurrence_ids,
            "library_id":from.library_id,"definition_id":from.source_definition_id,
            "from_revision":from.revision.as_ref().map(|v|&v.content_hash),
            "expected_revision":installed.content_hash,"outcome":outcome,
            "next_tool":"component.upgrade_revision",
            "arguments":{"continuation_id":r.id,"expected_revision":installed.content_hash,"preview":true}}));
        if found.len() >= 16 {
            break;
        }
    }
    found
}

pub fn list(world: &World) -> Result<Value, String> {
    let records = records(world)?;
    let upgrades = upgrade_candidates(world, None);
    let mut next_tools = vec![
        "get_harness_incident_status",
        "component.find_fallback",
        "component.replace_provisional",
    ];
    if !upgrades.is_empty() {
        next_tools.push("component.upgrade_revision");
    }
    Ok(
        json!({"continuations":records.values().collect::<Vec<_>>(),"notices":records.values().filter_map(|r|current_notice(world,r).map(|n|(r.id.clone(),n))).collect::<BTreeMap<_,_>>(),"release_delivery":super::delivery::status(world),"available_revision_upgrades":upgrades,"next_tools":next_tools,"notice":"A submitted curator request may still be researching or under review. Interim component state is distinct from the requested target. Replacement never grants an entity or its host a higher refinement label. available_revision_upgrades lists installed later revisions (or remedies) of components already replaced; preview with component.upgrade_revision."}),
    )
}
pub fn defer_command(world: &mut World, args: &Value) -> Result<CommandResult, String> {
    Ok(CommandResult {
        output: Some(defer(
            world,
            serde_json::from_value(args.clone())
                .map_err(|e| format!("Invalid continuation: {e}"))?,
        )?),
        ..Default::default()
    })
}
pub fn replace_command(world: &mut World, args: &Value) -> Result<CommandResult, String> {
    Ok(CommandResult {
        output: Some(replace(
            world,
            serde_json::from_value(args.clone())
                .map_err(|e| format!("Invalid replacement: {e}"))?,
        )?),
        ..Default::default()
    })
}
pub fn upgrade_command(world: &mut World, args: &Value) -> Result<CommandResult, String> {
    Ok(CommandResult {
        output: Some(upgrade(
            world,
            serde_json::from_value(args.clone())
                .map_err(|e| format!("Invalid revision upgrade: {e}"))?,
        )?),
        ..Default::default()
    })
}
pub fn list_command(world: &mut World, _args: &Value) -> Result<CommandResult, String> {
    Ok(CommandResult {
        output: Some(list(world)?),
        ..Default::default()
    })
}

#[derive(Resource, Default)]
pub struct ContinuationRuntime {
    observed: Option<(
        ModelRevision,
        crate::plugins::registry_generation::RegistryGeneration,
    )>,
    pending: Vec<String>,
    pub notices: BTreeMap<String, String>,
    /// Continuation state each notice describes; undo/redo can change it.
    noticed_state: BTreeMap<String, String>,
    pub generation: u64,
}
impl ContinuationRuntime {
    /// A notice only while the continuation is still in the state it describes.
    fn notice(&self, record: &Continuation) -> Option<&String> {
        (self.noticed_state.get(&record.id) == Some(&record.state))
            .then(|| self.notices.get(&record.id))
            .flatten()
    }
}
fn current_notice<'w>(world: &'w World, record: &Continuation) -> Option<&'w String> {
    world
        .get_resource::<ContinuationRuntime>()
        .and_then(|runtime| runtime.notice(record))
}
/// A constant-time idle gate. Release installation changes the existing library
/// generation; edits/reopen change the model token. One bounded continuation is
/// examined per update, never one scan per occurrence or per pointer event.
pub fn advance(world: &mut World) {
    #[cfg(feature = "model-api")]
    if !super::delivery::settled(world) {
        return;
    }
    if authored_edit_plan::requests::ensure_authored_base(world).is_err() {
        return;
    }
    let (Some(history), Some(libraries)) = (
        world.get_resource::<History>(),
        world.get_resource::<DefinitionLibraryRegistry>(),
    ) else {
        return;
    };
    if history.redo_stack_len() > 0 {
        return;
    }
    let key = (history.revision_token(), libraries.generation());
    world.init_resource::<ContinuationRuntime>();
    if world.resource::<ContinuationRuntime>().observed.as_ref() != Some(&key) {
        let Ok(values) = records(world) else {
            return;
        };
        let mut runtime = world.resource_mut::<ContinuationRuntime>();
        runtime.observed = Some(key);
        runtime.pending = values
            .values()
            .filter(|r| match r.state.as_str() {
                "waiting" => r.intent.auto_replace,
                "replaced" => r.upgrade_authorized,
                _ => false,
            })
            .map(|r| r.id.clone())
            .collect();
    }
    let Some(id) = world.resource_mut::<ContinuationRuntime>().pending.pop() else {
        return;
    };
    let Ok(values) = records(world) else {
        return;
    };
    let Some(record) = values.get(&id).cloned() else {
        return;
    };
    let message = if record.state == "replaced" {
        advance_upgrade(world, &record)
    } else {
        advance_replacement(world, &id, &record)
    };
    if let Some(message) = message {
        set_notice(world, id, message);
    }
}

/// An authorized replaced component follows a release-declared remedy of the
/// exact revision it uses. A later revision without that declaration is only
/// announced; the single candidate is the installed revision of the same asset.
fn advance_upgrade(world: &mut World, record: &Continuation) -> Option<String> {
    let from = revision_source(world, &record.intent.occurrence_ids).ok()?;
    let installed = installed_library_revision(world, &from.library_id)?;
    let old = from.revision.as_ref()?;
    if old.asset_id != installed.asset_id || old.content_hash == installed.content_hash {
        return None;
    }
    let request = UpgradeRequest {
        continuation_id: Some(record.id.clone()),
        occurrence_ids: vec![],
        expected_revision: installed.content_hash,
        preview: false,
    };
    let remedy = prepare_upgrade(world, &request)
        .map(|p| p.prepared.declared_remedy)
        .map_err(|e| format!("Component revision available; re-planning required: {e}"));
    match remedy {
        Err(message) => Some(message),
        Ok(false) => Some("A later component revision is available. Preview component.upgrade_revision to move to it.".into()),
        Ok(true) => Some(match upgrade(world, request) {
            Ok(_) => "Curated remedy installed on the existing component. Validate the model's obligations before promotion.".into(),
            Err(e) => format!("Component revision available; re-planning required: {e}"),
        }),
    }
}

fn advance_replacement(world: &mut World, id: &str, record: &Continuation) -> Option<String> {
    let search = FindFallbackRequest {
        element_class: record.component.element_class.clone(),
        target_state: record.intent.requested_state,
        compatibility_key: Some(record.component.compatibility_key.clone()),
        controls: BTreeMap::new(),
    };
    let found = find_fallback(world, &search).ok()?;
    let mut rejected = None;
    let mut compatible: Vec<ReplaceRequest> = Vec::new();
    for c in found["candidates"].as_array().into_iter().flatten() {
        let (Some(library_id), Some(definition_id), Some(expected_revision)) = (
            c["library_id"].as_str(),
            c["definition_id"].as_str(),
            c["expected_revision"].as_str(),
        ) else {
            continue;
        };
        if c["component_refinement"]["resolved_state"] != json!(record.intent.requested_state) {
            continue;
        }
        let request = ReplaceRequest {
            continuation_id: id.into(),
            library_id: library_id.into(),
            definition_id: definition_id.into(),
            expected_revision: expected_revision.into(),
            preview: false,
        };
        // Only releases the commit path would accept are interchangeable.
        match prepare_replacement(world, record, &request) {
            Ok(_) => compatible.push(request),
            Err(e) => {
                rejected.get_or_insert(e);
            }
        }
    }
    // Ambiguous interchangeable products are a design choice, not a race won
    // by whichever network response happens to arrive first.
    match (compatible.len(), rejected) {
        (0, None) => None,
        (0, Some(e)) => Some(format!("Component available; re-planning required: {e}")),
        (1, _) => Some(match replace(world, compatible.pop()?) {
            Ok(_) => {
                "Curated component installed. Validate the model's obligations before promotion."
                    .into()
            }
            Err(e) => format!("Component available; re-planning required: {e}"),
        }),
        _ => {
            Some("Multiple compatible releases are available. Choose the component to use.".into())
        }
    }
}

pub fn summary(world: &World) -> (usize, Vec<Value>) {
    let Ok(values) = records(world) else {
        return (0, vec![]);
    };
    let pending = values
        .values()
        .filter(|r| r.state == "waiting")
        .map(|r| r.intent.occurrence_ids.len())
        .sum();
    let rows=values.values().map(|r|json!({"id":r.id,"occurrence_ids":r.intent.occurrence_ids,"element_class":r.component.element_class,
        "actual_component_state":r.replacement.as_ref().and_then(|v|v.get("component_refinement")).and_then(|v|v.get("resolved_state")).cloned().unwrap_or(json!(r.component.resolved_state)),"requested_state":r.intent.requested_state,
        "state":r.state,"event_id":r.intent.event_id,"curator_submitted":r.delivery_receipt["submitted"],
        "auto_replace":r.intent.auto_replace,"upgrade_authorized":r.upgrade_authorized,"replacement":r.replacement,"notice":current_notice(world,r)})).collect();
    (pending, rows)
}

fn set_notice(world: &mut World, id: String, message: String) {
    let state = records(world)
        .ok()
        .and_then(|values| values.get(&id).map(|r| r.state.clone()))
        .unwrap_or_default();
    let mut runtime = world.resource_mut::<ContinuationRuntime>();
    if runtime.notices.get(&id) != Some(&message) || runtime.noticed_state.get(&id) != Some(&state)
    {
        runtime.noticed_state.insert(id.clone(), state);
        runtime.notices.insert(id, message);
        runtime.generation = runtime.generation.wrapping_add(1);
    }
}
/// A human toggle uses the same durable authorization and authored edit plan.
/// Resuming never accepts intervening user changes as a new basis implicitly.
pub fn set_automatic(world: &mut World, id: &str, enabled: bool) -> Result<Value, String> {
    authored_edit_plan::requests::ensure_authored_base(world)?;
    let mut values = records(world)?;
    let record = values.get_mut(id).ok_or("Unknown continuation")?;
    if record.state != "waiting" {
        return Err("Component is already replaced".into());
    }
    if enabled && basis(world, &record.intent.occurrence_ids)?.0 != record.basis {
        return Err(
            "Component or host changed. Review current intent and re-plan before resuming.".into(),
        );
    }
    record.intent.auto_replace = enabled;
    let plan = AuthoredEditPlan::capture(
        world,
        None,
        world.resource::<History>().revision_token(),
        context(
            "component.set_automatic",
            "Change authorization for compatible provisional replacement",
        ),
        vec![],
        vec![],
        SemanticPlan::none(),
    )
    .map_err(|e| e.to_string())?
    .with_definition_changes(world, vec![], vec![extension(world, &values)?], vec![])
    .map_err(|e| e.to_string())?;
    publish(world, plan, false)
}
pub fn automatic_command(world: &mut World, args: &Value) -> Result<CommandResult, String> {
    let id = args["continuation_id"]
        .as_str()
        .ok_or("Supply continuation_id")?;
    let enabled = args["enabled"].as_bool().ok_or("Supply enabled")?;
    Ok(CommandResult {
        output: Some(set_automatic(world, id, enabled)?),
        ..Default::default()
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct AutomaticRequest {
    pub continuation_id: String,
    pub enabled: bool,
}
