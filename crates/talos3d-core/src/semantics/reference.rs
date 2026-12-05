//! Versioned external semantic references (ADR-068 §4, PP-232 / PP-PDI-D).
//!
//! A [`SemanticReference`] is a *non-authoritative* pointer from a Talos3D
//! authored thing (a `Definition`, a parameter descriptor, a property
//! descriptor, an occurrence or any other entity) to a concept in an external
//! vocabulary: a classification system, a data dictionary, a manufacturer
//! catalogue. It records three opaque strings and nothing else:
//!
//! * `authority` — the vocabulary namespace (what dictionary this is);
//! * `code` — the stable concept or property identifier, or its URI;
//! * `version` — the exact vocabulary release the identifier was taken from.
//!
//! Core never interprets any of the three. It contains no buildingSMART, IFC or
//! national-classification logic: domain packs own the vocabularies and
//! register a [`SemanticVocabularyProvider`] to explain references in their
//! authority. References never change a native type hierarchy, never gate
//! evaluation, and never rewrite themselves: moving to a new vocabulary
//! version is an explicit edit that adds the new reference and removes the old.
//!
//! References are many-to-many by construction. A holder carries a
//! [`SemanticReferenceSet`] (any number of references, including several
//! versions of one concept), and the same reference can appear on any number of
//! holders; [`SemanticReferenceSet`] is a normalized set so persistence and the
//! canonical Definition encoding are independent of insertion order.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

/// One versioned reference to a concept in an external vocabulary.
///
/// Ordering is lexicographic over `(authority, code, version)`, which is the
/// canonical order used by [`SemanticReferenceSet`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SemanticReference {
    /// Vocabulary namespace. Opaque to core.
    pub authority: String,
    /// Stable concept/property identifier or URI within the authority.
    pub code: String,
    /// Exact vocabulary release the `code` was taken from.
    pub version: String,
}

/// Why a [`SemanticReference`] is not well formed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SemanticReferenceError {
    /// A component is empty after trimming.
    #[error("semantic reference {field} must not be empty")]
    Empty {
        /// Name of the offending component.
        field: &'static str,
    },
    /// A component has leading/trailing whitespace or control characters.
    #[error("semantic reference {field} '{value}' must be trimmed and free of control characters")]
    Malformed {
        /// Name of the offending component.
        field: &'static str,
        /// The offending text.
        value: String,
    },
}

impl SemanticReference {
    /// Build a validated reference.
    ///
    /// # Errors
    /// Returns [`SemanticReferenceError`] when a component is empty,
    /// untrimmed, or contains control characters.
    pub fn new(
        authority: impl Into<String>,
        code: impl Into<String>,
        version: impl Into<String>,
    ) -> Result<Self, SemanticReferenceError> {
        let reference = Self {
            authority: authority.into(),
            code: code.into(),
            version: version.into(),
        };
        reference.validate()?;
        Ok(reference)
    }

    /// Check that every component is a non-empty, trimmed, control-free string.
    ///
    /// # Errors
    /// See [`SemanticReference::new`].
    pub fn validate(&self) -> Result<(), SemanticReferenceError> {
        [
            ("authority", &self.authority),
            ("code", &self.code),
            ("version", &self.version),
        ]
        .into_iter()
        .try_for_each(|(field, value)| {
            if value.trim().is_empty() {
                Err(SemanticReferenceError::Empty { field })
            } else if value.trim() != value || value.chars().any(char::is_control) {
                Err(SemanticReferenceError::Malformed {
                    field,
                    value: value.clone(),
                })
            } else {
                Ok(())
            }
        })
    }
}

impl fmt::Display for SemanticReference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}@{}", self.authority, self.code, self.version)
    }
}

/// A normalized (sorted, de-duplicated) set of [`SemanticReference`]s.
///
/// Serializes as a plain JSON array. Deserialization normalizes rather than
/// rejects, so loading never loses data; use [`SemanticReferenceSet::validate`]
/// at authoring boundaries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct SemanticReferenceSet(Vec<SemanticReference>);

impl<'de> Deserialize<'de> for SemanticReferenceSet {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Vec::<SemanticReference>::deserialize(deserializer).map(Self::from_iter)
    }
}

impl FromIterator<SemanticReference> for SemanticReferenceSet {
    fn from_iter<I: IntoIterator<Item = SemanticReference>>(iter: I) -> Self {
        let mut references: Vec<_> = iter.into_iter().collect();
        references.sort();
        references.dedup();
        Self(references)
    }
}

impl<'a> IntoIterator for &'a SemanticReferenceSet {
    type Item = &'a SemanticReference;
    type IntoIter = std::slice::Iter<'a, SemanticReference>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl SemanticReferenceSet {
    /// An empty set.
    #[must_use]
    pub const fn new() -> Self {
        Self(Vec::new())
    }

    /// Whether the set holds no references. Used as `skip_serializing_if`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Number of references.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// References in canonical order.
    pub fn iter(&self) -> std::slice::Iter<'_, SemanticReference> {
        self.0.iter()
    }

    /// References in canonical order, as a slice.
    #[must_use]
    pub fn as_slice(&self) -> &[SemanticReference] {
        &self.0
    }

    /// Whether `reference` is present.
    #[must_use]
    pub fn contains(&self, reference: &SemanticReference) -> bool {
        self.0.binary_search(reference).is_ok()
    }

    /// Add a reference; returns `false` if it was already present.
    pub fn insert(&mut self, reference: SemanticReference) -> bool {
        match self.0.binary_search(&reference) {
            Ok(_) => false,
            Err(index) => {
                self.0.insert(index, reference);
                true
            }
        }
    }

    /// Remove a reference; returns `false` if it was absent.
    pub fn remove(&mut self, reference: &SemanticReference) -> bool {
        self.0
            .binary_search(reference)
            .map(|index| self.0.remove(index))
            .is_ok()
    }

    /// References belonging to one authority.
    pub fn for_authority<'a>(
        &'a self,
        authority: &'a str,
    ) -> impl Iterator<Item = &'a SemanticReference> {
        self.0.iter().filter(move |r| r.authority == authority)
    }

    /// Validate every member.
    ///
    /// # Errors
    /// Returns the first [`SemanticReferenceError`].
    pub fn validate(&self) -> Result<(), SemanticReferenceError> {
        self.0.iter().try_for_each(SemanticReference::validate)
    }
}

// ---------------------------------------------------------------------------
// Entity component
// ---------------------------------------------------------------------------

/// External concept references carried by an entity (occurrence, element, ...).
///
/// Sits beside [`ConceptAssignment`](super::ConceptAssignment) (the entity's
/// internal design-concept claim) and
/// [`SemanticBindings`](super::SemanticBindings) (anchor edges). It is
/// non-authoritative and does not arm the admissibility kernel.
#[derive(Component, Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct SemanticReferences {
    /// The references, normalized.
    #[serde(default)]
    pub references: SemanticReferenceSet,
}

// ---------------------------------------------------------------------------
// Vocabulary provider seam
// ---------------------------------------------------------------------------

/// One allowed value of a vocabulary property.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct AllowedConceptValue {
    /// Stable value code.
    pub code: String,
    /// Labels by BCP 47 language tag.
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
}

/// What a vocabulary says about one referenced concept. Domain-neutral shape;
/// content comes from the provider's pinned snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct ConceptDescription {
    /// Concept kind as the vocabulary names it (`class`, `property`, ...).
    pub kind: String,
    /// Labels by BCP 47 language tag.
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    /// Definition text by BCP 47 language tag.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub definitions: BTreeMap<String, String>,
    /// Values the vocabulary allows for a property concept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_values: Vec<AllowedConceptValue>,
    /// Units the vocabulary allows for a property concept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub units: Vec<String>,
    /// Content digest of the snapshot that answered, for provenance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_digest: Option<String>,
}

/// Why a reference could not be explained. Never an evaluation failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum UnresolvedReason {
    /// No provider is installed for the authority.
    NoProvider,
    /// The authority has a provider but no snapshot of the referenced version.
    MissingSnapshot {
        /// Versions the provider does hold.
        available_versions: Vec<String>,
    },
    /// The provider holds only a different pinned version; the binding is kept
    /// as authored and flagged, never rewritten.
    StaleVersion {
        /// The version the provider has pinned.
        pinned_version: String,
    },
    /// The snapshot does not contain the concept.
    UnknownConcept,
}

/// Outcome of explaining one reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ReferenceResolution {
    /// The provider explained the reference.
    Resolved(ConceptDescription),
    /// Lookup degraded; the reference itself is untouched.
    Unresolved(UnresolvedReason),
}

/// A domain pack's offline explanation source for one or more authorities.
///
/// Implementations must answer from local pinned content only: evaluation and
/// inspection never perform network access (ADR-068 §4).
pub trait SemanticVocabularyProvider: Send + Sync + 'static {
    /// Stable provider name; installing a provider with the same name replaces
    /// the earlier one.
    fn name(&self) -> &str;
    /// Whether this provider explains `authority`. A provider backed by
    /// dynamically delivered content answers from its current content, so a new
    /// authority becomes explainable without reinstalling the provider.
    fn handles(&self, authority: &str) -> bool;
    /// Explain a reference whose authority [`Self::handles`] accepted.
    fn resolve(&self, reference: &SemanticReference) -> ReferenceResolution;
    /// Provenance of the content this provider holds (pins, digests, counts).
    fn inspect(&self) -> Value;
}

/// Providers installed by domain packs.
#[derive(Resource, Clone, Default)]
pub struct SemanticVocabularyProviders {
    providers: BTreeMap<String, Arc<dyn SemanticVocabularyProvider>>,
}

impl fmt::Debug for SemanticVocabularyProviders {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.providers.keys()).finish()
    }
}

impl SemanticVocabularyProviders {
    /// Install (or replace, by name) a provider.
    pub fn install(&mut self, provider: Arc<dyn SemanticVocabularyProvider>) {
        self.providers.insert(provider.name().to_owned(), provider);
    }

    /// Explain `reference`; degrades to `Unresolved` when no provider handles
    /// its authority.
    #[must_use]
    pub fn resolve(&self, reference: &SemanticReference) -> ReferenceResolution {
        self.providers
            .values()
            .find(|provider| provider.handles(&reference.authority))
            .map_or(
                ReferenceResolution::Unresolved(UnresolvedReason::NoProvider),
                |provider| provider.resolve(reference),
            )
    }

    /// `(provider name, inspection)` for every installed provider.
    #[must_use]
    pub fn inspect_all(&self) -> Vec<(String, Value)> {
        self.providers
            .iter()
            .map(|(name, provider)| (name.clone(), provider.inspect()))
            .collect()
    }
}

/// Extension for installing providers from a plugin.
pub trait SemanticVocabularyAppExt {
    /// Install `provider`, creating the registry resource if needed.
    fn install_semantic_vocabulary_provider(
        &mut self,
        provider: Arc<dyn SemanticVocabularyProvider>,
    ) -> &mut Self;
}

impl SemanticVocabularyAppExt for App {
    fn install_semantic_vocabulary_provider(
        &mut self,
        provider: Arc<dyn SemanticVocabularyProvider>,
    ) -> &mut Self {
        self.world_mut()
            .get_resource_or_insert_with(SemanticVocabularyProviders::default)
            .install(provider);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference(authority: &str, code: &str, version: &str) -> SemanticReference {
        SemanticReference::new(authority, code, version).expect("valid reference")
    }

    #[test]
    fn validation_rejects_empty_and_untrimmed_components() {
        assert_eq!(
            SemanticReference::new("a", " ", "1"),
            Err(SemanticReferenceError::Empty { field: "code" })
        );
        assert!(matches!(
            SemanticReference::new("a ", "c", "1"),
            Err(SemanticReferenceError::Malformed {
                field: "authority",
                ..
            })
        ));
        assert!(matches!(
            SemanticReference::new("a", "c", "1\n"),
            Err(SemanticReferenceError::Malformed {
                field: "version",
                ..
            })
        ));
    }

    #[test]
    fn set_is_sorted_deduplicated_and_order_independent() {
        let a = reference("x", "b", "1");
        let b = reference("x", "a", "1");
        let forward: SemanticReferenceSet = [a.clone(), b.clone(), a.clone()].into_iter().collect();
        let backward: SemanticReferenceSet = [b.clone(), a.clone()].into_iter().collect();
        assert_eq!(forward, backward);
        assert_eq!(forward.as_slice(), [b, a]);
    }

    #[test]
    fn many_versions_of_one_concept_coexist() {
        let mut set = SemanticReferenceSet::new();
        assert!(set.insert(reference("dict", "wall", "1")));
        assert!(set.insert(reference("dict", "wall", "2")));
        assert!(!set.insert(reference("dict", "wall", "2")));
        assert_eq!(set.len(), 2);
        assert!(set.remove(&reference("dict", "wall", "1")));
        assert!(!set.remove(&reference("dict", "wall", "1")));
        assert_eq!(set.len(), 1);
    }

    #[test]
    fn wire_form_is_a_plain_array_and_deserialization_normalizes() {
        let set: SemanticReferenceSet = serde_json::from_str(
            r#"[{"authority":"b","code":"c","version":"1"},
                {"authority":"a","code":"c","version":"1"},
                {"authority":"a","code":"c","version":"1"}]"#,
        )
        .expect("deserializes");
        assert_eq!(
            serde_json::to_string(&set).expect("serializes"),
            r#"[{"authority":"a","code":"c","version":"1"},{"authority":"b","code":"c","version":"1"}]"#
        );
    }

    #[test]
    fn unknown_reference_fields_are_rejected_not_dropped() {
        let parsed: Result<SemanticReference, _> = serde_json::from_str(
            r#"{"authority":"a","code":"c","version":"1","relation":"exact"}"#,
        );
        assert!(parsed.is_err());
    }

    #[test]
    fn missing_provider_degrades_to_unresolved() {
        let providers = SemanticVocabularyProviders::default();
        assert_eq!(
            providers.resolve(&reference("nobody", "c", "1")),
            ReferenceResolution::Unresolved(UnresolvedReason::NoProvider)
        );
    }
}
