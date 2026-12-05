//! MCP surface for versioned external semantic references (ADR-068 §4,
//! PP-232 / PP-PDI-D).
//!
//! * `get_semantic_references` — read the references of an entity, a
//!   Definition (with its parameter and property descriptors), or find every
//!   holder of one reference (the many-to-many reverse lookup). Each reference
//!   is returned with the explanation an installed vocabulary provider can give
//!   from its pinned offline content; a missing provider, snapshot or version
//!   degrades only that explanation.
//! * `set_semantic_references` — replace, add or remove references on an
//!   entity (one shared `AuthoredEditPlan`, undoable) or on a Definition /
//!   one of its parameters (the Definition update path). A vocabulary version
//!   change is therefore always an explicit edit; nothing rewrites a binding.
//! * `inspect_semantic_vocabularies` — provenance of each provider's pinned
//!   content.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::plugins::identity::ElementId;
use crate::plugins::modeling::definition::{Definition, DefinitionId, DefinitionLookup};
use crate::plugins::modeling::definition_assets::DefinitionWorldExt;
use crate::semantics::{
    PlanIntent, ReferenceResolution, SemanticPlan, SemanticReference, SemanticReferenceSet,
    SemanticReferences, SemanticVocabularyProviders,
};

/// What a [`SemanticReferenceHolder`] is.
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SemanticReferenceHolder {
    /// A model entity.
    Entity {
        /// Element id.
        element_id: u64,
    },
    /// A Definition as a whole.
    Definition {
        /// Definition id.
        definition_id: String,
    },
    /// One parameter descriptor of a Definition.
    Parameter {
        /// Definition id.
        definition_id: String,
        /// Parameter name.
        parameter_name: String,
    },
    /// One property descriptor of a Definition's property-set schema.
    Property {
        /// Definition id.
        definition_id: String,
        /// Property set name.
        property_set: String,
        /// Property name.
        property_name: String,
    },
}

/// A reference and what its vocabulary provider says about it.
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplainedReference {
    /// The reference exactly as authored.
    pub reference: SemanticReference,
    /// Provider explanation, or the reason it degraded.
    pub resolution: ReferenceResolution,
}

/// All references of one holder.
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HolderReferences {
    /// Who holds them.
    pub holder: SemanticReferenceHolder,
    /// Their references in canonical order.
    pub references: Vec<ExplainedReference>,
}

/// Request for `get_semantic_references`. Supply exactly one selector.
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GetSemanticReferencesRequest {
    /// Read an entity's references.
    #[serde(default)]
    pub element_id: Option<u64>,
    /// Read a Definition's references, including parameter and property descriptors.
    #[serde(default)]
    pub definition_id: Option<String>,
    /// Find every holder of this exact reference.
    #[serde(default)]
    pub reference: Option<SemanticReference>,
}

/// Result of `get_semantic_references`.
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetSemanticReferencesResult {
    /// Holders with at least one reference (the selector's own holder is
    /// always listed, possibly empty, for element/definition selectors).
    pub holders: Vec<HolderReferences>,
    /// Reminder of the contract.
    pub note: String,
}

/// How `set_semantic_references` combines `references` with existing ones.
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceEditMode {
    /// The given references become the complete set.
    #[default]
    Replace,
    /// Add the given references.
    Add,
    /// Remove the given references.
    Remove,
}

/// Request for `set_semantic_references`.
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetSemanticReferencesRequest {
    /// Target entity. Mutually exclusive with `definition_id`.
    #[serde(default)]
    pub element_id: Option<u64>,
    /// Target Definition. Mutually exclusive with `element_id`.
    #[serde(default)]
    pub definition_id: Option<String>,
    /// With `definition_id`: target this parameter descriptor instead of the Definition.
    #[serde(default)]
    pub parameter_name: Option<String>,
    /// With `definition_id` and `property_name`: target this property-set
    /// descriptor instead of the Definition.
    #[serde(default)]
    pub property_set: Option<String>,
    /// With `definition_id` and `property_set`: the property descriptor.
    #[serde(default)]
    pub property_name: Option<String>,
    /// References to apply.
    pub references: Vec<SemanticReference>,
    /// Combination mode; default `replace`.
    #[serde(default)]
    pub mode: ReferenceEditMode,
}

/// Result of `set_semantic_references`.
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetSemanticReferencesResult {
    /// The holder that was edited.
    pub holder: SemanticReferenceHolder,
    /// The holder's complete reference set after the edit.
    pub references: SemanticReferenceSet,
    /// Whether anything changed.
    pub changed: bool,
}

/// One provider's provenance.
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VocabularyInspection {
    /// The provider's name.
    pub provider: String,
    /// Provider-defined provenance: pinned versions, digests, counts.
    pub provenance: Value,
}

/// Result of `inspect_semantic_vocabularies`.
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InspectSemanticVocabulariesResult {
    /// Installed providers. Empty means references are stored but unexplained.
    pub vocabularies: Vec<VocabularyInspection>,
}

const NOTE: &str = "References are non-authoritative and versioned. An unresolved reference \
                    (no provider, missing or stale snapshot) degrades explanation only; it never \
                    affects evaluation and is never rewritten. Change versions with \
                    set_semantic_references.";

fn explain(world: &World, references: &SemanticReferenceSet) -> Vec<ExplainedReference> {
    references
        .iter()
        .map(|reference| ExplainedReference {
            reference: reference.clone(),
            resolution: world.get_resource::<SemanticVocabularyProviders>().map_or(
                ReferenceResolution::Unresolved(crate::semantics::UnresolvedReason::NoProvider),
                |providers| providers.resolve(reference),
            ),
        })
        .collect()
}

fn holder_entry(
    world: &World,
    holder: SemanticReferenceHolder,
    references: &SemanticReferenceSet,
) -> HolderReferences {
    HolderReferences {
        holder,
        references: explain(world, references),
    }
}

fn entity_references(world: &World, element_id: ElementId) -> Result<SemanticReferenceSet, String> {
    let entity = crate::plugins::commands::find_entity_by_element_id_readonly(world, element_id)
        .ok_or_else(|| format!("Entity {} not found", element_id.0))?;
    Ok(world
        .get::<SemanticReferences>(entity)
        .map(|component| component.references.clone())
        .unwrap_or_default())
}

/// Every holder inside one Definition: itself, parameters, property descriptors.
fn definition_holders(
    world: &World,
    definition: &Definition,
    include_empty_definition: bool,
) -> Vec<(SemanticReferenceHolder, SemanticReferenceSet)> {
    let id = definition.id.to_string();
    let own = (
        SemanticReferenceHolder::Definition {
            definition_id: id.clone(),
        },
        definition.semantic_references.clone(),
    );
    let parameters = definition.interface.parameters.0.iter().map(|parameter| {
        (
            SemanticReferenceHolder::Parameter {
                definition_id: id.clone(),
                parameter_name: parameter.name.clone(),
            },
            parameter.metadata.semantic_references.clone(),
        )
    });
    let properties = world
        .get_resource::<crate::plugins::modeling::property_sets::PropertySetSchemaRegistry>()
        .into_iter()
        .flat_map(|registry| registry.schemas_for(&definition.id))
        .flat_map(|set| {
            let id = id.clone();
            set.properties.iter().map(move |property| {
                (
                    SemanticReferenceHolder::Property {
                        definition_id: id.clone(),
                        property_set: set.name.clone(),
                        property_name: property.name.clone(),
                    },
                    property.semantic_references.clone(),
                )
            })
        });
    std::iter::once(own)
        .chain(parameters)
        .chain(properties)
        .enumerate()
        .filter(|(index, (_, refs))| (*index == 0 && include_empty_definition) || !refs.is_empty())
        .map(|(_, entry)| entry)
        .collect()
}

/// Handle `get_semantic_references`.
///
/// # Errors
/// Returns a message when the selector is missing, ambiguous, or names an
/// unknown entity or Definition.
pub fn handle_get_semantic_references(
    world: &World,
    request: GetSemanticReferencesRequest,
) -> Result<GetSemanticReferencesResult, String> {
    let selectors = [
        request.element_id.is_some(),
        request.definition_id.is_some(),
        request.reference.is_some(),
    ];
    if selectors.iter().filter(|set| **set).count() != 1 {
        return Err("Supply exactly one of element_id, definition_id, or reference".to_string());
    }

    let holders = if let Some(element_id) = request.element_id {
        let references = entity_references(world, ElementId(element_id))?;
        vec![holder_entry(
            world,
            SemanticReferenceHolder::Entity { element_id },
            &references,
        )]
    } else if let Some(definition_id) = request.definition_id {
        let definition = world
            .definitions()
            .get(&DefinitionId(definition_id.clone()))
            .cloned()
            .ok_or_else(|| format!("Definition '{definition_id}' not found"))?;
        definition_holders(world, &definition, true)
            .into_iter()
            .map(|(holder, refs)| holder_entry(world, holder, &refs))
            .collect()
    } else if let Some(reference) = request.reference {
        reverse_lookup(world, &reference)
    } else {
        Vec::new()
    };

    Ok(GetSemanticReferencesResult {
        holders,
        note: NOTE.to_string(),
    })
}

fn reverse_lookup(world: &World, reference: &SemanticReference) -> Vec<HolderReferences> {
    let mut entities: Vec<(u64, SemanticReferenceSet)> = world
        .try_query::<(&ElementId, &SemanticReferences)>()
        .map(|mut query| {
            query
                .iter(world)
                .filter(|(_, refs)| refs.references.contains(reference))
                .map(|(id, refs)| (id.0, refs.references.clone()))
                .collect()
        })
        .unwrap_or_default();
    entities.sort_by_key(|(id, _)| *id);

    let mut definitions = world
        .definitions()
        .list()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    definitions.sort_by(|a, b| a.id.to_string().cmp(&b.id.to_string()));

    entities
        .into_iter()
        .map(|(element_id, refs)| (SemanticReferenceHolder::Entity { element_id }, refs))
        .chain(
            definitions
                .iter()
                .flat_map(|definition| definition_holders(world, definition, false)),
        )
        .filter(|(_, refs)| refs.contains(reference))
        .map(|(holder, refs)| holder_entry(world, holder, &refs))
        .collect()
}

fn combine(
    current: &SemanticReferenceSet,
    request: &SetSemanticReferencesRequest,
) -> SemanticReferenceSet {
    match request.mode {
        ReferenceEditMode::Replace => request.references.iter().cloned().collect(),
        ReferenceEditMode::Add => current.iter().chain(&request.references).cloned().collect(),
        ReferenceEditMode::Remove => current
            .iter()
            .filter(|existing| !request.references.contains(existing))
            .cloned()
            .collect(),
    }
}

/// Handle `set_semantic_references`.
///
/// # Errors
/// Returns a message when the selector is invalid, a reference is malformed,
/// or the target does not exist.
pub fn handle_set_semantic_references(
    world: &mut World,
    request: SetSemanticReferencesRequest,
) -> Result<SetSemanticReferencesResult, String> {
    request
        .references
        .iter()
        .try_for_each(SemanticReference::validate)
        .map_err(|error| error.to_string())?;
    match (request.element_id, request.definition_id.clone()) {
        (Some(element_id), None) if request.parameter_name.is_none() => {
            set_entity(world, ElementId(element_id), &request)
        }
        (None, Some(definition_id))
            if request.property_set.is_some() || request.property_name.is_some() =>
        {
            set_property(world, &definition_id, &request)
        }
        (None, Some(definition_id)) => set_definition(world, &definition_id, &request),
        _ => Err(
            "Supply either element_id, or definition_id (optionally with parameter_name)"
                .to_string(),
        ),
    }
}

fn set_entity(
    world: &mut World,
    element_id: ElementId,
    request: &SetSemanticReferencesRequest,
) -> Result<SetSemanticReferencesResult, String> {
    let current = entity_references(world, element_id)?;
    let next = combine(&current, request);
    let changed = next != current;
    if changed {
        super::ensure_user_editable_entity(world, element_id, "semantically edited")?;
        let plan = crate::plugins::authored_edit_plan::requests::preview(
            world,
            "core.semantic",
            serde_json::to_value(
                SemanticPlan::none().with(PlanIntent::SetSemanticReferences {
                    entity: element_id,
                    references: next.clone(),
                }),
            )
            .map_err(|error| error.to_string())?,
        )?;
        super::apply_captured_plan_and_flush(world, &plan)?;
    }
    Ok(SetSemanticReferencesResult {
        holder: SemanticReferenceHolder::Entity {
            element_id: element_id.0,
        },
        references: next,
        changed,
    })
}

fn set_property(
    world: &mut World,
    definition_id: &str,
    request: &SetSemanticReferencesRequest,
) -> Result<SetSemanticReferencesResult, String> {
    use crate::plugins::modeling::property_sets::{
        PropertyDescriptorKey, SetPropertyReferencesCommand,
    };
    let (Some(property_set), Some(property_name), None) = (
        request.property_set.clone(),
        request.property_name.clone(),
        &request.parameter_name,
    ) else {
        return Err(
            "A property descriptor needs definition_id, property_set and property_name, and no parameter_name"
                .to_string(),
        );
    };
    let key = PropertyDescriptorKey {
        definition_id: DefinitionId(definition_id.to_string()),
        property_set: property_set.clone(),
        property_name: property_name.clone(),
    };
    let current = world
        .get_resource::<crate::plugins::modeling::property_sets::PropertySetSchemaRegistry>()
        .and_then(|registry| registry.descriptor(&key))
        .map(|property| property.semantic_references.clone())
        .ok_or_else(|| {
            format!(
                "Definition '{definition_id}' has no property '{property_name}' in property set '{property_set}'"
            )
        })?;
    let next = combine(&current, request);
    let changed = next != current;
    if changed {
        let command = SetPropertyReferencesCommand::capture(world, key, next.clone())?;
        world
            .resource_mut::<crate::plugins::history::PendingCommandQueue>()
            .push_command(Box::new(command));
        super::flush_model_api_write_pipeline(world);
    }
    Ok(SetSemanticReferencesResult {
        holder: SemanticReferenceHolder::Property {
            definition_id: definition_id.to_string(),
            property_set,
            property_name,
        },
        references: next,
        changed,
    })
}

fn set_definition(
    world: &mut World,
    definition_id: &str,
    request: &SetSemanticReferencesRequest,
) -> Result<SetSemanticReferencesResult, String> {
    let id = DefinitionId(definition_id.to_string());
    let before = world
        .definitions()
        .get(&id)
        .cloned()
        .ok_or_else(|| format!("Definition '{definition_id}' not found"))?;
    let mut after = before.clone();

    let (holder, slot) = match &request.parameter_name {
        None => (
            SemanticReferenceHolder::Definition {
                definition_id: definition_id.to_string(),
            },
            &mut after.semantic_references,
        ),
        Some(name) => (
            SemanticReferenceHolder::Parameter {
                definition_id: definition_id.to_string(),
                parameter_name: name.clone(),
            },
            &mut after
                .interface
                .parameters
                .0
                .iter_mut()
                .find(|parameter| &parameter.name == name)
                .ok_or_else(|| format!("Definition '{definition_id}' has no parameter '{name}'"))?
                .metadata
                .semantic_references,
        ),
    };
    let next = combine(slot, request);
    let changed = next != *slot;
    *slot = next.clone();
    if changed {
        after.definition_version += 1;
        world.definitions().validate_definition(&after)?;
        crate::plugins::commands::enqueue_update_definition(world, before, after);
        super::flush_model_api_write_pipeline(world);
    }
    Ok(SetSemanticReferencesResult {
        holder,
        references: next,
        changed,
    })
}

/// Handle `inspect_semantic_vocabularies`.
pub fn handle_inspect_semantic_vocabularies(world: &World) -> InspectSemanticVocabulariesResult {
    InspectSemanticVocabulariesResult {
        vocabularies: world
            .get_resource::<SemanticVocabularyProviders>()
            .map(|providers| {
                providers
                    .inspect_all()
                    .into_iter()
                    .map(|(provider, provenance)| VocabularyInspection {
                        provider,
                        provenance,
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}
