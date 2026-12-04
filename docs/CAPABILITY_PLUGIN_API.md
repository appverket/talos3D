# Capability Plugin API

## Purpose

This document describes the public registration surface that capability modules
use to extend Talos3D.

The current publishable entry point is the Rust crate
`talos3d-capability-api`. Capability crates should treat that crate as the
stable SDK boundary and avoid reaching into `talos3d-core` registration
internals directly.

## Design Goal

A capability should be able to register everything it needs without editing core
platform code.

That includes:

- authored entities and factories
- assembly and relation vocabulary descriptors
- commands and schemas
- tools and shortcuts
- panels and toolbar contributions
- import/export handlers
- icons and metadata
- AI-visible inspection semantics

The public boundary must be usable by:

- in-tree reference capabilities
- private first-party capability repos
- community-maintained capability crates
- commercial closed-source add-ons

## Registration Categories

### Capability registration

- capability id
- display name
- version
- capability API version
- dependencies
- optional dependencies
- declared conflicts
- maturity and distribution metadata
- licensing / repository metadata
- descriptive metadata

Capabilities register through `CapabilityDescriptor`.

Important current fields:

- `id`
- `name`
- `version`
- `api_version`
- `dependencies`
- `optional_dependencies`
- `conflicts`
- `maturity`
- `distribution`
- `license`
- `repository`

Talos3D validates these registrations at startup. A capability package should
fail fast if:

- it targets the wrong capability API version
- it depends on a missing capability
- it conflicts with another registered capability
- a workbench references a capability that was not registered

### Authored model registration

- entity factories
- assembly and relation type registration
- serializers / persistence boundaries
- derived evaluation and mesh pipelines
- geometry semantics contributors

`AuthoredEntityFactory::allows_automatic_face_edit` defaults to false. Opt in
only for primitive entities; the generic `PrimitiveFactory` opts in. Aggregates
are navigated structurally, while raw imported meshes and composite results
require explicit **Edit Faces**. The affordance is a cheap component check and
must not copy geometry during selection.

Core wraps registered entity factories with shared material capture and restore.
Capabilities without native material fields receive the versioned
`core.material_assignment.v1` snapshot metadata automatically. Use factories from
`CapabilityRegistry` for persistence, copying and linked imports. Existing native
material fields remain readable; occurrence overrides retain Definition inheritance.
Snapshot transforms and history retain the shared metadata. User-facing material
edits use the common validated history command; rendered components alone are
not a successful authored edit.

### Command registration

- command id
- parameter schema
- handler binding
- UI metadata
- AI visibility

### UI registration

- toolbar contributions
- panel contributions
- icon registrations

### Format registration

- importers
- exporters
- validation helpers

## SDK Surface

The intended import path for capability crates is:

```rust
use talos3d_capability_api::prelude::*;
```

The SDK currently re-exports the stable extension-facing pieces needed by
capability crates:

- capability and workbench descriptors
- registry extension traits
- command descriptors and command registration
- toolbar registration
- assembly and relation vocabulary descriptors
- defaults contributors
- terrain provider registration
- active tool and tool activation helpers
- document properties and icon helpers

This is a source-level Rust capability API. Dynamic loading is not required for
the API to be publishable.

Transient native editing contracts are available in
`talos3d_capability_api::edit_plans`. Capabilities register uniquely named,
priority-ordered `OrderedEditModifier` callbacks on `EditPlanModifiers` for a
specific request kind. They edit a draft's snapshots and diagnostic/semantic
context; `AuthoredEditPlan` captures the immutable result. The typed request
payload is ephemeral capability input, not a persistence schema. See
[Platform Architecture](PLATFORM_ARCHITECTURE.md#captured-edit-plans) for the
current integration boundary and legacy-transform compatibility behavior.

## Workbench Packaging

Workbenches are curated user-facing workflows built from capabilities, not
privileged application tiers.

`WorkbenchDescriptor` currently carries:

- `id`
- `name`
- `version`
- `capability_ids`
- `optional_capability_ids`
- `description`

This lets a public or private workbench declare:

- the required capability pack
- optional companion capability packs
- the user-facing workflow bundle name

The important architectural rule is that workbenches compose capabilities; they
do not bypass capability boundaries.

## Compatibility Goal

The API should support capability modules that are:

- in-tree
- out-of-tree
- open-source
- proprietary
- distributed as paid add-ons

The architecture docs should never imply that only built-in domain packages get
special access.

## Public Stability Contract

The current intended stability contract is:

- capability crates target `CAPABILITY_API_VERSION`
- capability entrypoints depend on `talos3d-capability-api`
- authored geometry/domain logic may still depend on `talos3d-core`
- registration and packaging metadata should not require unpublished internals

The next extraction step after this is out-of-tree proof: a private capability
repo building against the SDK crate only.

## AI Expectations

Capabilities should contribute enough metadata that AI can:

- discover commands
- inspect authored state
- understand capability-specific semantics
- invoke operations through MCP or an equivalent structured API

## Architectural Summary

The capability plugin API is the public contract that turns Talos3D from a
single application into an extensible platform. The SDK crate, manifest
metadata, and startup validation are the first practical pieces of that public
contract.

### Isolated candidate evaluation

Native factories are excluded from detached knowledge-candidate worlds by
default. A factory may opt in with `supports_isolated_evaluation` only when
its creation, persistence, snapshots and geometry operations use the supplied
in-memory `World` exclusively. Do not opt in factories that read host files,
make network requests, capture user/project resources, or launch background work.
The material wrapper preserves this opt-in.

An opted-in factory can implement `prepare_isolated_geometry` to flush its
existing dirty presentation generator. Reuse the production implementation;
never maintain alternate candidate geometry. This hook runs only during a
bounded explicit evaluation, with at most 512 authored entities and 100,000
render vertices. It must preserve authored state and must not affect the live
input/frame path. Publish native creation schemas for cold MCP callers.

The candidate context transfers capability descriptors, hosting policies and
hosting validators, plus opted-in factories. It does not transfer document
state, credentials or file-backed libraries. Native validators must remain
pure functions of the supplied request and World. Component adoption and
hosted placement execute their ordinary commands, including history, revision
pins and host validation. A successful synthetic scenario is observation, not
independent qualification or publication authority.
