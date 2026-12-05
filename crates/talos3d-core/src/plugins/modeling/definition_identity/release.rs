//! Released Definition identity, immutability, and lineage
//! (ADR-068 §2, PP-231 criteria 3 to 5).
//!
//! A release is identified by a publisher namespace, a name, and the BLAKE3
//! digest of the canonical semantic encoding. The runtime [`DefinitionId`] is
//! kept only as the local alias the release was published from.
//!
//! [`ReleaseStore`] is append-only: releases are never modified or removed, a
//! change to content produces a new digest and a new release whose `parent` is
//! the previous head of the same `namespace/name`, and every dependency is a
//! digest that must already be released in the store.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use super::{
    child_slot_dependency_path, DefinitionIdentityError, BASE_DEPENDENCY_PATH,
    DEFINITION_CANONICAL_SCHEMA,
};
use crate::curation::identity::ContentHash;
use crate::plugins::modeling::definition::{Definition, DefinitionId};

const MAX_SEGMENT_LEN: usize = 64;

/// Why a namespace or name was rejected.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("invalid release name segment '{value}': {reason}")]
pub struct ReleaseNameError {
    value: String,
    reason: &'static str,
}

/// A validated publisher namespace or release name: 1 to 64 characters from
/// `[a-z0-9._-]`, starting with a letter or digit.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ReleaseSegment(String);

impl ReleaseSegment {
    /// Parse and validate a segment.
    ///
    /// # Errors
    /// Returns [`ReleaseNameError`] for empty, over-long, or non-canonical text.
    pub fn parse(value: &str) -> Result<Self, ReleaseNameError> {
        let reject = |reason| ReleaseNameError {
            value: value.to_owned(),
            reason,
        };
        let first = value.bytes().next().ok_or_else(|| reject("empty"))?;
        if value.len() > MAX_SEGMENT_LEN {
            return Err(reject("longer than 64 characters"));
        }
        if !first.is_ascii_lowercase() && !first.is_ascii_digit() {
            return Err(reject("must start with a lowercase letter or digit"));
        }
        if !value.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        }) {
            return Err(reject("only a-z, 0-9, '.', '_' and '-' are allowed"));
        }
        Ok(Self(value.to_owned()))
    }

    /// The validated text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ReleaseSegment {
    type Error = ReleaseNameError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<ReleaseSegment> for String {
    fn from(segment: ReleaseSegment) -> Self {
        segment.0
    }
}

impl fmt::Display for ReleaseSegment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Public identity of a released Definition: `namespace/name@blake3:<hex>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ReleasedDefinitionRef {
    /// Publisher namespace.
    pub namespace: ReleaseSegment,
    /// Name within the namespace.
    pub name: ReleaseSegment,
    /// Digest of the canonical semantic encoding.
    pub digest: ContentHash,
}

impl fmt::Display for ReleasedDefinitionRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}@{}", self.namespace, self.name, self.digest)
    }
}

impl FromStr for ReleasedDefinitionRef {
    type Err = ReleaseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let malformed = || ReleaseError::MalformedReference(text.to_owned());
        let (path, digest) = text.split_once('@').ok_or_else(malformed)?;
        let (namespace, name) = path.split_once('/').ok_or_else(malformed)?;
        let digest = ContentHash::new(digest);
        if !digest.is_blake3() {
            return Err(malformed());
        }
        Ok(Self {
            namespace: ReleaseSegment::parse(namespace)?,
            name: ReleaseSegment::parse(name)?,
            digest,
        })
    }
}

/// A dependency of a release, referenced by content digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleasedDependency {
    /// JSON pointer of the reference inside the Definition wire form.
    pub path: String,
    /// Released digest of the dependency.
    pub digest: ContentHash,
}

/// A typed reason a release is blocked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseFinding {
    /// A referenced Definition has no release bound to its local alias.
    UnresolvedDependency {
        /// JSON pointer of the reference inside the Definition wire form.
        path: String,
        /// Local alias that has no released digest.
        definition_id: DefinitionId,
    },
}

impl fmt::Display for ReleaseFinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnresolvedDependency {
                path,
                definition_id,
            } => {
                write!(f, "dependency '{definition_id}' at {path} is not released")
            }
        }
    }
}

/// Why a release or a stored record was refused.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ReleaseError {
    /// The namespace or name is not canonical.
    #[error(transparent)]
    InvalidName(#[from] ReleaseNameError),
    /// A reference string is not `namespace/name@blake3:<hex>`.
    #[error("malformed released-definition reference '{0}'")]
    MalformedReference(String),
    /// Release is blocked by one or more findings.
    #[error("release blocked by {} finding(s): {}", .0.len(), join_findings(.0))]
    Blocked(Vec<ReleaseFinding>),
    /// Encoding failed.
    #[error(transparent)]
    Identity(#[from] DefinitionIdentityError),
    /// The same content is already released under a different identity.
    #[error("digest {} is already released as {existing}", existing.digest)]
    DigestOwnedByAnotherName {
        /// The release that owns the digest.
        existing: ReleasedDefinitionRef,
    },
    /// The content equals an earlier, superseded release of the same name.
    /// Lineage is acyclic, so a revert must be authored as new content.
    #[error("content equals superseded release {0}; lineage cannot return to an ancestor")]
    IdenticalToAncestor(ReleasedDefinitionRef),
    /// A stored record's digest does not match its canonical bytes.
    #[error("release {0} does not match its canonical encoding")]
    DigestMismatch(ReleasedDefinitionRef),
    /// A stored record's canonical bytes are not a Definition encoding.
    #[error("release {0} canonical encoding is invalid: {1}")]
    InvalidCanonical(ReleasedDefinitionRef, String),
    /// A stored record names a parent that is not in the store.
    #[error("release {release} has parent {parent} that is not in the store")]
    MissingParent {
        /// The release.
        release: ReleasedDefinitionRef,
        /// The absent parent digest.
        parent: ContentHash,
    },
    /// A stored record names a parent that belongs to another name.
    #[error("release {release} has parent {parent} from a different name")]
    ForeignParent {
        /// The release.
        release: ReleasedDefinitionRef,
        /// The parent digest.
        parent: ContentHash,
    },
    /// A stored record depends on a digest that is not in the store.
    #[error("release {release} depends on {dependency} that is not in the store")]
    MissingDependency {
        /// The release.
        release: ReleasedDefinitionRef,
        /// The absent dependency digest.
        dependency: ContentHash,
    },
}

fn join_findings(findings: &[ReleaseFinding]) -> String {
    findings
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

/// One immutable released Definition.
///
/// Fields are private and there are no mutators; the only constructors verify
/// the digest against the retained canonical encoding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "DefinitionReleaseWire", into = "DefinitionReleaseWire")]
pub struct DefinitionRelease {
    identity: ReleasedDefinitionRef,
    local_alias: DefinitionId,
    parent: Option<ContentHash>,
    canonical: String,
    dependencies: Vec<ReleasedDependency>,
}

#[derive(Serialize, Deserialize)]
struct DefinitionReleaseWire {
    identity: ReleasedDefinitionRef,
    local_alias: DefinitionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent: Option<ContentHash>,
    canonical: String,
}

impl From<DefinitionRelease> for DefinitionReleaseWire {
    fn from(release: DefinitionRelease) -> Self {
        Self {
            identity: release.identity,
            local_alias: release.local_alias,
            parent: release.parent,
            canonical: release.canonical,
        }
    }
}

impl TryFrom<DefinitionReleaseWire> for DefinitionRelease {
    type Error = ReleaseError;

    fn try_from(wire: DefinitionReleaseWire) -> Result<Self, Self::Error> {
        Self::from_canonical(wire.identity, wire.local_alias, wire.parent, wire.canonical)
    }
}

impl DefinitionRelease {
    /// Build a release from canonical text, verifying digest and structure.
    /// Dependencies are derived from the canonical encoding, never trusted
    /// from a separate list.
    fn from_canonical(
        identity: ReleasedDefinitionRef,
        local_alias: DefinitionId,
        parent: Option<ContentHash>,
        canonical: String,
    ) -> Result<Self, ReleaseError> {
        if ContentHash::blake3(canonical.as_bytes()) != identity.digest {
            return Err(ReleaseError::DigestMismatch(identity));
        }
        let value: Value = serde_json::from_str(&canonical)
            .map_err(|error| ReleaseError::InvalidCanonical(identity.clone(), error.to_string()))?;
        if value["schema"] != DEFINITION_CANONICAL_SCHEMA {
            return Err(ReleaseError::InvalidCanonical(
                identity,
                "unknown canonical schema".to_owned(),
            ));
        }
        let dependencies = dependencies_in(&value);
        Ok(Self {
            identity,
            local_alias,
            parent,
            canonical,
            dependencies,
        })
    }

    /// Public identity (`namespace/name@digest`).
    #[must_use]
    pub fn identity(&self) -> &ReleasedDefinitionRef {
        &self.identity
    }

    /// Digest of the canonical encoding.
    #[must_use]
    pub fn digest(&self) -> &ContentHash {
        &self.identity.digest
    }

    /// The runtime id this release was published from; a local alias only.
    #[must_use]
    pub fn local_alias(&self) -> &DefinitionId {
        &self.local_alias
    }

    /// Digest of the release this one supersedes, if any.
    #[must_use]
    pub fn parent(&self) -> Option<&ContentHash> {
        self.parent.as_ref()
    }

    /// The exact canonical encoding that the digest commits to.
    #[must_use]
    pub fn canonical_bytes(&self) -> &[u8] {
        self.canonical.as_bytes()
    }

    /// Dependencies by released digest, in declaration order.
    #[must_use]
    pub fn dependencies(&self) -> &[ReleasedDependency] {
        &self.dependencies
    }

    /// Recompute the digest from the retained bytes.
    #[must_use]
    pub fn verify(&self) -> bool {
        ContentHash::blake3(self.canonical.as_bytes()) == self.identity.digest
    }
}

/// Dependency digests recorded in a canonical encoding, in declaration order.
fn dependencies_in(canonical: &Value) -> Vec<ReleasedDependency> {
    let digest_at = |path: &str| {
        canonical
            .pointer(&format!("/definition{path}/digest"))
            .and_then(Value::as_str)
            .map(ContentHash::new)
            .map(|digest| ReleasedDependency {
                path: path.to_owned(),
                digest,
            })
    };
    let slot_count = canonical
        .pointer("/definition/body/compound/child_slots")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    std::iter::once(BASE_DEPENDENCY_PATH.to_owned())
        .chain((0..slot_count).map(child_slot_dependency_path))
        .filter_map(|path| digest_at(&path))
        .collect()
}

/// Append-only store of released Definitions.
#[derive(Debug, Clone, Default)]
pub struct ReleaseStore {
    releases: BTreeMap<ContentHash, DefinitionRelease>,
    /// Insertion order, which is a valid causal order (parents and
    /// dependencies precede their dependents).
    order: Vec<ContentHash>,
    heads: BTreeMap<(ReleaseSegment, ReleaseSegment), ContentHash>,
    /// Latest release published from each local alias.
    aliases: BTreeMap<String, ContentHash>,
}

impl ReleaseStore {
    /// An empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Release `definition` as `namespace/name`.
    ///
    /// Dependencies resolve through the local aliases of earlier releases.
    /// Releasing content equal to the current head is idempotent. Changed
    /// content creates a new release whose parent is the previous head; the
    /// old release is untouched.
    ///
    /// # Errors
    /// [`ReleaseError`] for invalid names, unresolved dependencies
    /// ([`ReleaseError::Blocked`]), or lineage violations.
    pub fn release(
        &mut self,
        definition: &Definition,
        namespace: &str,
        name: &str,
    ) -> Result<&DefinitionRelease, ReleaseError> {
        let key = (
            ReleaseSegment::parse(namespace)?,
            ReleaseSegment::parse(name)?,
        );

        let findings: Vec<ReleaseFinding> = definition
            .definition_dependencies()
            .into_iter()
            .filter(|dependency| self.resolve_alias(&dependency.definition_id).is_none())
            .map(|dependency| ReleaseFinding::UnresolvedDependency {
                path: dependency.path,
                definition_id: dependency.definition_id,
            })
            .collect();
        if !findings.is_empty() {
            return Err(ReleaseError::Blocked(findings));
        }

        let bytes = definition.canonical_semantic_bytes(|id| self.resolve_alias(id).cloned())?;
        let digest = ContentHash::blake3(&bytes);
        let identity = ReleasedDefinitionRef {
            namespace: key.0.clone(),
            name: key.1.clone(),
            digest: digest.clone(),
        };
        let head = self.heads.get(&key).cloned();

        if let Some(existing) = self.releases.get(&digest) {
            if existing.identity != identity {
                return Err(ReleaseError::DigestOwnedByAnotherName {
                    existing: existing.identity.clone(),
                });
            }
            if head.as_ref() != Some(&digest) {
                return Err(ReleaseError::IdenticalToAncestor(identity));
            }
            self.aliases.insert(definition.id.0.clone(), digest.clone());
            return Ok(&self.releases[&digest]);
        }

        let canonical = String::from_utf8(bytes)
            .map_err(|error| DefinitionIdentityError::Encoding(error.to_string()))?;
        let release =
            DefinitionRelease::from_canonical(identity, definition.id.clone(), head, canonical)?;
        self.heads.insert(key, digest.clone());
        self.aliases.insert(definition.id.0.clone(), digest.clone());
        self.order.push(digest.clone());
        Ok(self.releases.entry(digest).or_insert(release))
    }

    /// Rebuild a store from persisted records, oldest first, re-verifying
    /// digests, parents, dependency presence, and name consistency.
    ///
    /// # Errors
    /// The first [`ReleaseError`] encountered.
    pub fn from_records(
        records: impl IntoIterator<Item = DefinitionRelease>,
    ) -> Result<Self, ReleaseError> {
        let mut store = Self::new();
        for release in records {
            if !release.verify() {
                return Err(ReleaseError::DigestMismatch(release.identity));
            }
            if let Some(parent) = &release.parent {
                let Some(parent_release) = store.releases.get(parent) else {
                    return Err(ReleaseError::MissingParent {
                        release: release.identity.clone(),
                        parent: parent.clone(),
                    });
                };
                if (
                    &parent_release.identity.namespace,
                    &parent_release.identity.name,
                ) != (&release.identity.namespace, &release.identity.name)
                {
                    return Err(ReleaseError::ForeignParent {
                        release: release.identity.clone(),
                        parent: parent.clone(),
                    });
                }
            }
            if let Some(missing) = release
                .dependencies
                .iter()
                .find(|dependency| !store.releases.contains_key(&dependency.digest))
            {
                return Err(ReleaseError::MissingDependency {
                    release: release.identity.clone(),
                    dependency: missing.digest.clone(),
                });
            }
            let key = (
                release.identity.namespace.clone(),
                release.identity.name.clone(),
            );
            let digest = release.identity.digest.clone();
            store.heads.insert(key, digest.clone());
            store
                .aliases
                .insert(release.local_alias.0.clone(), digest.clone());
            store.order.push(digest.clone());
            store.releases.insert(digest, release);
        }
        Ok(store)
    }

    /// Releases oldest first; feed these back into [`ReleaseStore::from_records`].
    pub fn records(&self) -> impl Iterator<Item = &DefinitionRelease> + '_ {
        self.order.iter().map(|digest| &self.releases[digest])
    }

    /// Look up a release by digest.
    #[must_use]
    pub fn get(&self, digest: &ContentHash) -> Option<&DefinitionRelease> {
        self.releases.get(digest)
    }

    /// Current head of `namespace/name`.
    #[must_use]
    pub fn head(&self, namespace: &str, name: &str) -> Option<&DefinitionRelease> {
        let key = (
            ReleaseSegment::parse(namespace).ok()?,
            ReleaseSegment::parse(name).ok()?,
        );
        self.heads
            .get(&key)
            .and_then(|digest| self.releases.get(digest))
    }

    /// Lineage of `namespace/name`, newest first, following `parent` links.
    #[must_use]
    pub fn lineage(&self, namespace: &str, name: &str) -> Vec<&DefinitionRelease> {
        let mut chain = Vec::new();
        let mut next = self.head(namespace, name);
        while let Some(release) = next {
            chain.push(release);
            next = release
                .parent
                .as_ref()
                .and_then(|digest| self.releases.get(digest));
        }
        chain
    }

    /// Digest of the latest release published from `alias`.
    #[must_use]
    pub fn resolve_alias(&self, alias: &DefinitionId) -> Option<&ContentHash> {
        self.aliases.get(&alias.0)
    }

    /// Number of releases.
    #[must_use]
    pub fn len(&self) -> usize {
        self.releases.len()
    }

    /// Whether the store holds no releases.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.releases.is_empty()
    }
}
