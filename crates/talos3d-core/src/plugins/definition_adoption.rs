//! Explicit, revision-pinned library adoption. All surfaces use this captured plan.
use crate::{
    plugins::{
        authored_edit_plan::{
            self,
            definition_state::{DefinitionChange, ExtensionChange},
            AuthoredEditPlan, AuthoredEditPlanRegistry, PlanContext,
        },
        command_registry::CommandResult,
        history::{apply_pending_history_commands, History},
        modeling::{
            definition::{
                Definition, DefinitionId, DefinitionLibrary, DefinitionLibraryId,
                DefinitionLibraryRegistry, DefinitionLibraryScope,
            },
            definition_assets::DefinitionWorldExt,
        },
        persistence::ProjectExtensions,
    },
    semantics::SemanticPlan,
};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};

const LOCK_KEY: &str = "core.component_adoptions.v1";
const MAX_DEFINITIONS: usize = 1000;
const MAX_DEPTH: usize = 128;

#[derive(Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct AdoptionRequest {
    pub library_id: String,
    pub definition_id: String,
    /// An exact admitted corpus revision, when adopting a shared release.
    #[serde(default)]
    pub expected_revision: Option<String>,
    #[serde(default)]
    pub preview: bool,
}

/// Deterministic snapshot encoding, not the future native package semantic digest.
fn canonical(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .collect::<BTreeMap<_, _>>()
                .into_iter()
                .map(|(k, v)| (k, canonical(v)))
                .collect(),
        ),
        Value::Array(values) => Value::Array(values.into_iter().map(canonical).collect()),
        other => other,
    }
}
fn bytes(value: &impl Serialize) -> Result<Vec<u8>, String> {
    serde_json::to_value(value)
        .and_then(|v| serde_json::to_vec(&canonical(v)))
        .map_err(|e| e.to_string())
}

struct Closure<'a> {
    library: &'a DefinitionLibrary,
    revision: &'a Option<crate::plugins::refinement::KnowledgeRevisionRef>,
    visiting: HashSet<String>,
    aliases: BTreeMap<String, DefinitionId>,
    definitions: Vec<Definition>,
    origins: serde_json::Map<String, Value>,
    total_bytes: usize,
}
impl Closure<'_> {
    fn visit(&mut self, source_id: &str) -> Result<DefinitionId, String> {
        if let Some(id) = self.aliases.get(source_id) {
            return Ok(id.clone());
        }
        if self.visiting.len() >= MAX_DEPTH
            || self.aliases.len() + self.visiting.len() >= MAX_DEFINITIONS
        {
            return Err("Component dependency closure exceeds the supported bound".into());
        }
        if !self.visiting.insert(source_id.to_string()) {
            return Err("Cyclic component dependency".into());
        }
        let mut definition = self
            .library
            .get(&DefinitionId(source_id.into()))
            .cloned()
            .ok_or_else(|| format!("Library is missing dependency '{source_id}'"))?;
        definition.validate_with(|id| self.library.definitions.contains_key(id))?;
        if let Some(base) = &definition.base_definition_id {
            definition.base_definition_id = Some(self.visit(&base.0)?);
        }
        if let Some(compound) = &mut definition.body.compound {
            for slot in &mut compound.child_slots {
                slot.definition_id = self.visit(&slot.definition_id.0)?;
            }
        }
        // A plan symbol travels with the object it stands for. The symbol's
        // own back-reference is dropped: adopting a symbol never imports a
        // 3D object, and following it would close a cycle.
        if let Some(plan) = &mut definition.body.plan {
            plan.paired_definition = match plan.paired_definition.take() {
                Some(symbol) if !plan.has_linework() => Some(self.visit(&symbol.0)?),
                _ => None,
            };
        }
        let snapshot = bytes(
            &json!({"library_id":self.library.id.0,"source_definition_id":source_id,
            "shared_revision":self.revision,"definition":definition}),
        )?;
        self.total_bytes += snapshot.len();
        if self.total_bytes > 64 * 1024 * 1024 {
            return Err("Component dependency closure exceeds 64 MiB".into());
        }
        let hash = blake3::hash(&snapshot).to_hex().to_string();
        let id = DefinitionId(format!("adopted-{hash}"));
        definition.id = id.clone();
        self.origins.insert(
            id.0.clone(),
            json!({"library_id":self.library.id.0,
            "source_definition_id":source_id,"shared_revision":self.revision,"snapshot_hash":hash}),
        );
        self.definitions.push(definition);
        self.visiting.remove(source_id);
        self.aliases.insert(source_id.into(), id.clone());
        Ok(id)
    }
}

pub(crate) struct PreparedAdoption {
    pub root: DefinitionId,
    pub changes: Vec<DefinitionChange>,
    pub extensions: Vec<ExtensionChange>,
    pub revision: Option<crate::plugins::refinement::KnowledgeRevisionRef>,
    pub receipt: Value,
}

pub(crate) fn prepare(
    world: &World,
    request: &AdoptionRequest,
) -> Result<PreparedAdoption, String> {
    authored_edit_plan::requests::ensure_authored_base(world)?;
    let library = world
        .get_resource::<DefinitionLibraryRegistry>()
        .and_then(|r| r.get(&DefinitionLibraryId(request.library_id.clone())))
        .ok_or_else(|| {
            "Library is not cached; discover and install its exact released revision first"
                .to_string()
        })?;
    if library.draft_status.is_blocked() {
        return Err("Library draft is blocked; resolve its validation before adoption".into());
    }
    #[cfg(feature = "model-api")]
    let revision = crate::plugins::knowledge_cloud::installed_revision(
        world,
        "definition_library.v1",
        &request.library_id,
    );
    #[cfg(not(feature = "model-api"))]
    let revision: Option<crate::plugins::refinement::KnowledgeRevisionRef> = None;
    if library.scope == DefinitionLibraryScope::SharedRelease && revision.is_none() {
        return Err(
            "Shared library has no currently admitted revision; refresh corpus discovery".into(),
        );
    }
    if request
        .expected_revision
        .as_deref()
        .is_some_and(|expected| {
            revision.as_ref().map(|r| r.content_hash.as_str()) != Some(expected)
        })
    {
        return Err(
            "Library revision changed or is not admitted; rediscover before adoption".into(),
        );
    }
    let mut closure = Closure {
        library,
        revision: &revision,
        visiting: Default::default(),
        aliases: Default::default(),
        definitions: Vec::new(),
        origins: Default::default(),
        total_bytes: 0,
    };
    let root = closure.visit(&request.definition_id)?;
    let mut changes = Vec::new();
    for definition in closure.definitions {
        let existing = world.definitions();
        if let Some(current) = existing.get(&definition.id) {
            if bytes(current)? != bytes(&definition)? {
                return Err("Previously adopted component was edited locally; derive a project variant instead of replacing its pinned content".into());
            }
        } else {
            changes.push(DefinitionChange {
                id: definition.id.clone(),
                before: None,
                after: Some(definition),
            });
        }
    }
    let before = world
        .get_resource::<ProjectExtensions>()
        .and_then(|e| e.0.get(LOCK_KEY))
        .cloned();
    let mut origins = match &before {
        Some(Value::Object(map)) => map.clone(),
        None => serde_json::Map::new(),
        _ => return Err("Invalid project component adoption metadata".into()),
    };
    for (id, origin) in closure.origins {
        if origins.get(&id).is_some_and(|old| old != &origin) {
            return Err("Pinned component provenance conflict".into());
        }
        origins.insert(id, origin);
    }
    let imported: Vec<_> = changes.iter().map(|c| c.id.0.clone()).collect();
    let after = Some(Value::Object(origins));
    let mut receipt = json!({"definition_id":root.0,"source_definition_id":request.definition_id,
        "library_id":request.library_id,"shared_revision":revision,"imported_definition_ids":imported,
        "dependency_count":closure.aliases.len(),"next_tool":"definition.instantiate",
        "placement_arguments":{"definition_id":root.0},"state":"added_to_project"});
    if changes.is_empty() && before == after {
        receipt["state"] = json!("already_added");
        return Ok(PreparedAdoption {
            root,
            changes,
            extensions: vec![],
            revision,
            receipt,
        });
    }
    let extensions = if before == after {
        vec![]
    } else {
        vec![ExtensionChange {
            key: LOCK_KEY.into(),
            before,
            after,
        }]
    };
    Ok(PreparedAdoption {
        root,
        changes,
        extensions,
        revision,
        receipt,
    })
}

pub fn adopt(world: &mut World, request: AdoptionRequest) -> Result<Value, String> {
    let PreparedAdoption {
        root,
        changes,
        extensions,
        revision,
        mut receipt,
    } = prepare(world, &request)?;
    if changes.is_empty() && extensions.is_empty() {
        return Ok(receipt);
    }
    let plan = AuthoredEditPlan::capture(
        world,
        None,
        world.resource::<History>().revision_token(),
        PlanContext {
            planner_id: "core.component_adoption".into(),
            planner_version: 1,
            request_kind: "definition.adopt".into(),
            mutation_scope: "definition_dependency_closure".into(),
            intent: "Add a pinned reusable component to this project without placing geometry"
                .into(),
            ..Default::default()
        },
        vec![],
        vec![],
        SemanticPlan::none(),
    )
    .map_err(|e| e.to_string())?
    .with_definition_changes(world, changes, extensions, revision.into_iter().collect())
    .map_err(|e| e.to_string())?;
    world.init_resource::<AuthoredEditPlanRegistry>();
    let plan = world
        .resource_mut::<AuthoredEditPlanRegistry>()
        .publish(plan)
        .map_err(|e| e.to_string())?;
    receipt["plan_id"] = json!(plan.plan_id());
    if request.preview {
        receipt["state"] = json!("preview_only");
        receipt["next_tool"] = json!("apply_edit_plan");
        return Ok(receipt);
    }
    let before_commit = world.resource::<History>().revision_token();
    authored_edit_plan::queue_captured_plan(world, plan.plan_id()).map_err(|e| e.to_string())?;
    apply_pending_history_commands(world);
    if world.resource::<History>().revision_token() == before_commit
        || world.definitions().get(&root).is_none()
    {
        return Err("Component adoption was refused by the command pipeline".into());
    }
    Ok(receipt)
}

pub fn execute(world: &mut World, parameters: &Value) -> Result<CommandResult, String> {
    // The human command palette has no component arguments. Open the picker;
    // only its explicit Add action supplies the selected identity to this command.
    if parameters.is_null() || parameters.as_object().is_some_and(|p| p.is_empty()) {
        world.init_resource::<crate::plugins::definition_browser::DefinitionsWindowState>();
        world
            .resource_mut::<crate::plugins::definition_browser::DefinitionsWindowState>()
            .visible = true;
        return Ok(CommandResult {
            output: Some(json!({"state":"select_component",
            "next_step":"Choose a library component, then Add to project"})),
            ..Default::default()
        });
    }
    let request = serde_json::from_value(parameters.clone())
        .map_err(|e| format!("Invalid adoption request: {e}"))?;
    let receipt = adopt(world, request)?;
    if receipt["state"] == "added_to_project" || receipt["state"] == "already_added" {
        if let Some(mut browser) =
            world.get_resource_mut::<crate::plugins::definition_browser::DefinitionsWindowState>()
        {
            browser.selected_library_id = None;
            browser.source_manually_selected = true;
            browser.selected_definition_id = receipt["definition_id"].as_str().map(str::to_string);
        }
        if let Some(mut status) = world.get_resource_mut::<crate::plugins::ui::StatusBarData>() {
            status.set_feedback("Component added to project".into(), 3.0);
        }
    }
    Ok(CommandResult {
        output: Some(receipt),
        ..Default::default()
    })
}

/// Compatibility for placing directly from a library uses the identical adoption path.
pub fn resolve_for_placement(
    world: &mut World,
    definition_id: &str,
    library_id: Option<&str>,
) -> Result<(String, Vec<String>), String> {
    if let Some(library_id) = library_id {
        let receipt = adopt(
            world,
            AdoptionRequest {
                library_id: library_id.into(),
                definition_id: definition_id.into(),
                expected_revision: None,
                preview: false,
            },
        )?;
        return Ok((
            receipt["definition_id"].as_str().unwrap().into(),
            serde_json::from_value(receipt["imported_definition_ids"].clone())
                .map_err(|e| e.to_string())?,
        ));
    }
    if world
        .definitions()
        .get(&DefinitionId(definition_id.into()))
        .is_none()
    {
        return Err(
            "Definition is not in this project; discover a library and call definition.adopt"
                .into(),
        );
    }
    Ok((definition_id.into(), Vec::new()))
}

/// Attribute use only when every pinned Definition still equals the admitted release.
/// Project metadata alone is not proof: loaded or locally edited copies are compared.
#[cfg(feature = "model-api")]
pub(crate) fn released_library_for_execution(world: &World, definition_id: &str) -> Option<String> {
    let origin = world
        .get_resource::<ProjectExtensions>()?
        .0
        .get(LOCK_KEY)?
        .get(definition_id)?;
    let library_id = origin["library_id"].as_str()?;
    let source_id = origin["source_definition_id"].as_str()?;
    let revision = crate::plugins::knowledge_cloud::installed_revision(
        world,
        "definition_library.v1",
        library_id,
    )?;
    if serde_json::to_value(&revision).ok()? != origin["shared_revision"] {
        return None;
    }
    let library = world
        .get_resource::<DefinitionLibraryRegistry>()?
        .get(&DefinitionLibraryId(library_id.into()))?;
    let revision = Some(revision);
    let mut closure = Closure {
        library,
        revision: &revision,
        visiting: Default::default(),
        aliases: Default::default(),
        definitions: Vec::new(),
        origins: Default::default(),
        total_bytes: 0,
    };
    if closure.visit(source_id).ok()?.0 != definition_id {
        return None;
    }
    for definition in closure.definitions {
        if bytes(world.definitions().get(&definition.id)?).ok()? != bytes(&definition).ok()? {
            return None;
        }
    }
    Some(library_id.into())
}

/// Where an adopted project Definition came from, read from the pinned
/// adoption lock. `revision` is None for a private (non-released) library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AdoptionOrigin {
    pub library_id: String,
    pub source_definition_id: String,
    pub revision: Option<crate::plugins::refinement::KnowledgeRevisionRef>,
}

/// The pinned origin of an adopted Definition, if it was adopted from a library.
pub(crate) fn origin(world: &World, definition_id: &DefinitionId) -> Option<AdoptionOrigin> {
    let origin = world
        .get_resource::<ProjectExtensions>()?
        .0
        .get(LOCK_KEY)?
        .get(&definition_id.0)?;
    Some(AdoptionOrigin {
        library_id: origin["library_id"].as_str()?.into(),
        source_definition_id: origin["source_definition_id"].as_str()?.into(),
        revision: serde_json::from_value(origin["shared_revision"].clone()).ok(),
    })
}

#[cfg(test)]
mod tests;

/// Shared command metadata for live and detached document compositions.
pub(crate) fn command_descriptor() -> crate::plugins::command_registry::CommandDescriptor {
    use crate::plugins::command_registry::{CommandCategory, CommandDescriptor};
    CommandDescriptor {
                    id: "modeling.adopt_definition".to_string(),
                    label: "Add component to project".to_string(),
                    description: "Add an exact library component and all its dependencies to this project, without placing geometry. Pinned, collision-safe and undoable.".to_string(),
                    category: CommandCategory::Create,
                    parameters: Some(serde_json::json!({"type":"object","additionalProperties":false,"required":["library_id","definition_id"],"properties":{"library_id":{"type":"string"},"definition_id":{"type":"string"},"expected_revision":{"type":["string","null"]},"preview":{"type":"boolean"}}})),
                    default_shortcut: None,
                    icon: None,
                    hint: Some("Add the selected library version to the project".to_string()),
                    requires_selection: false,
                    show_in_menu: false,
                    version: 1,
                    activates_tool: None,
                    capability_id: Some("modeling".to_string()),
                }
}
