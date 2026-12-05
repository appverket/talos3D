//! Canonical semantic encoding and content identity of a [`Definition`]
//! (ADR-068 §2 and §5, PP-231 / PP-PDI-C).
//!
//! # Encoding contract (`talos3d.definition.canonical/1`)
//!
//! The semantic encoding of a Definition is the canonical JSON
//! ([`crate::canonical_json`], RFC 8785 rules) of this envelope:
//!
//! ```json
//! {"definition": { ...semantic fields... }, "schema": "talos3d.definition.canonical/1"}
//! ```
//!
//! `semantic fields` are the Definition's serde wire form minus the fields
//! that are local or mutable rather than semantic:
//!
//! * `id` — the runtime [`DefinitionId`] is only a local alias;
//! * `definition_version` — a local edit counter; lineage supersedes it.
//!
//! Every reference to another Definition (`base_definition_id` and each
//! compound child slot's `definition_id`) is replaced by
//! `{"digest": "blake3:<hex>"}`, the released digest of the dependency, so a
//! Definition's identity is a Merkle commitment to its whole dependency tree.
//! A reference with no released digest is a typed
//! [`DefinitionIdentityError::UnresolvedDependency`], never a silent fallback
//! to the local alias.
//!
//! Residency, trust, library placement, download location, cache paths, and
//! timestamps are not fields of a `Definition`, so they cannot enter the
//! encoding. Array order is semantic (parameter and slot declaration order);
//! object member order is not. Strings are encoded verbatim (no Unicode
//! normalization). The digest is `blake3:<64 lowercase hex>` of the bytes.
//!
//! Encoding changes require a new schema string; the golden vectors under
//! `tests/fixtures/definition_identity/` pin the current contract.

use serde_json::{json, Value};
use thiserror::Error;

pub use release::{
    DefinitionRelease, ReleaseError, ReleaseFinding, ReleaseNameError, ReleaseSegment,
    ReleaseStore, ReleasedDefinitionRef, ReleasedDependency,
};

use super::definition::{Definition, DefinitionId};
use crate::canonical_json::to_canonical_bytes;
use crate::curation::identity::ContentHash;

/// Schema string embedded in every canonical encoding.
pub const DEFINITION_CANONICAL_SCHEMA: &str = "talos3d.definition.canonical/1";

/// Fields of the Definition wire form that are local or mutable, not semantic.
const NON_SEMANTIC_FIELDS: [&str; 2] = ["id", "definition_version"];

/// JSON pointer of the base-Definition reference in the wire form.
pub(super) const BASE_DEPENDENCY_PATH: &str = "/base_definition_id";

/// JSON pointer of compound child slot `index`'s Definition reference.
pub(super) fn child_slot_dependency_path(index: usize) -> String {
    format!("/body/compound/child_slots/{index}/definition_id")
}

/// Why a canonical encoding or identity could not be produced.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DefinitionIdentityError {
    /// A referenced Definition has no released digest.
    #[error("dependency '{definition_id}' at {path} has no released digest")]
    UnresolvedDependency {
        /// JSON pointer of the reference inside the Definition wire form.
        path: String,
        /// Local alias of the unresolved dependency.
        definition_id: DefinitionId,
    },
    /// A resolver returned something that is not a `blake3:<hex>` digest.
    #[error("dependency '{definition_id}' at {path} resolved to malformed digest '{digest}'")]
    MalformedDependencyDigest {
        /// JSON pointer of the reference inside the Definition wire form.
        path: String,
        /// Local alias of the dependency.
        definition_id: DefinitionId,
        /// The offending digest text.
        digest: String,
    },
    /// The Definition could not be projected into JSON.
    #[error("definition could not be encoded: {0}")]
    Encoding(String),
}

/// One reference from a Definition to another Definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinitionDependency {
    /// JSON pointer of the reference inside the Definition wire form.
    pub path: String,
    /// Local alias of the referenced Definition.
    pub definition_id: DefinitionId,
}

impl Definition {
    /// Every Definition this one references, in deterministic declaration
    /// order: the base first, then compound child slots.
    #[must_use]
    pub fn definition_dependencies(&self) -> Vec<DefinitionDependency> {
        let base = self
            .base_definition_id
            .iter()
            .map(|id| DefinitionDependency {
                path: BASE_DEPENDENCY_PATH.to_owned(),
                definition_id: id.clone(),
            });
        let children = self
            .body
            .compound
            .iter()
            .flat_map(|compound| compound.child_slots.iter().enumerate())
            .map(|(index, slot)| DefinitionDependency {
                path: child_slot_dependency_path(index),
                definition_id: slot.definition_id.clone(),
            });
        base.chain(children).collect()
    }

    /// The semantic projection of this Definition as a JSON value, with
    /// dependency references replaced by the digests `resolve` supplies.
    ///
    /// # Errors
    /// Returns [`DefinitionIdentityError`] when a dependency has no (or a
    /// malformed) digest or the Definition cannot be serialized.
    pub fn canonical_semantic_value<R>(&self, resolve: R) -> Result<Value, DefinitionIdentityError>
    where
        R: Fn(&DefinitionId) -> Option<ContentHash>,
    {
        let mut wire = serde_json::to_value(self)
            .map_err(|error| DefinitionIdentityError::Encoding(error.to_string()))?;
        let Some(fields) = wire.as_object_mut() else {
            return Err(DefinitionIdentityError::Encoding(
                "definition did not serialize to an object".to_owned(),
            ));
        };
        for field in NON_SEMANTIC_FIELDS {
            fields.remove(field);
        }
        for dependency in self.definition_dependencies() {
            let digest = resolve(&dependency.definition_id).ok_or_else(|| {
                DefinitionIdentityError::UnresolvedDependency {
                    path: dependency.path.clone(),
                    definition_id: dependency.definition_id.clone(),
                }
            })?;
            if !digest.is_blake3() {
                return Err(DefinitionIdentityError::MalformedDependencyDigest {
                    path: dependency.path,
                    definition_id: dependency.definition_id,
                    digest: digest.0,
                });
            }
            if let Some(slot) = wire.pointer_mut(&dependency.path) {
                *slot = json!({ "digest": digest.as_str() });
            }
        }
        Ok(json!({
            "schema": DEFINITION_CANONICAL_SCHEMA,
            "definition": wire,
        }))
    }

    /// Canonical semantic bytes: the independently implementable encoding
    /// whose BLAKE3 hash is the Definition's content digest.
    ///
    /// # Errors
    /// See [`Definition::canonical_semantic_value`].
    pub fn canonical_semantic_bytes<R>(
        &self,
        resolve: R,
    ) -> Result<Vec<u8>, DefinitionIdentityError>
    where
        R: Fn(&DefinitionId) -> Option<ContentHash>,
    {
        self.canonical_semantic_value(resolve)
            .map(|value| to_canonical_bytes(&value))
    }

    /// `blake3:<hex>` digest of [`Definition::canonical_semantic_bytes`].
    ///
    /// # Errors
    /// See [`Definition::canonical_semantic_value`].
    pub fn semantic_digest<R>(&self, resolve: R) -> Result<ContentHash, DefinitionIdentityError>
    where
        R: Fn(&DefinitionId) -> Option<ContentHash>,
    {
        self.canonical_semantic_bytes(resolve)
            .map(|bytes| ContentHash::blake3(&bytes))
    }
}

/// A resolver for Definitions that must have no dependencies.
#[must_use]
pub fn no_dependencies(_: &DefinitionId) -> Option<ContentHash> {
    None
}

mod release;

#[cfg(test)]
mod release_tests;
#[cfg(test)]
mod tests;
