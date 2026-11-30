# Definitions, occurrences, and Bevy assets

The authored model retains its semantic Definition graph. Bevy owns its live
storage and derived presentation. Stable authored IDs cross the project, MCP,
command, and history boundaries; Bevy entities and asset IDs do not.

| Concept | Live owner | Persistence/history |
| --- | --- | --- |
| Reusable Definition, including interface, body, inheritance and domain data | `Assets<Definition>` | Definition value and stable `DefinitionId` |
| Document/library membership | `DefinitionIndex`, holding strong asset handles | Detached `DefinitionSnapshot` |
| Occurrence identity and overrides | Root ECS entity, `OccurrenceIdentity` | `OccurrenceSnapshot` |
| Authored placement | Root `OccurrencePlacement` | Snapshot offset, rotation and scale |
| Presentation placement, including gesture preview | Root Bevy `Transform` | Never captured as authored placement during a gesture |
| Generated parts | `ChildOf` the occurrence root, local transforms and stable semantic slot paths | Regenerated from the Definition graph |
| Shared geometry | `Assets<Mesh>`, `Mesh3d` handles and bounded representation cache | Regenerated |

## Semantic contract

Definition inheritance, parameter binding, expressions, constraints, nested slots,
representations, material inheritance, public/private visibility and opaque domain
data retain their existing meaning. `DefinitionLookup` shares the evaluator
between live asset views and detached transaction snapshots. The render hierarchy
does not replace or flatten the authored Definition graph.

Use `world.definitions()` or `DefinitionRead` for borrowed access. Use an explicit
`.snapshot()` only at a transaction, persistence or detached editing boundary.
Live mutations use `insert_definition` / `remove_definition`; they update the
index generation and enqueue Definition invalidation. An existing Definition is
updated in its existing asset slot, keeping strong handles valid. Commands remain
the authority for user edits, validation and undo.

`OccurrenceDefinition` pins the resolved asset while the occurrence is live.
Removing an index entry does not forcibly destroy an asset still referenced by
an occurrence. Bevy collects assets after their final strong handle disappears.
The representation cache likewise owns ordinary native handles; eviction drops
its reference without invalidating a displayed mesh.

## Runtime cost

Evaluation builds local geometry and aggregate local bounds once per geometry
change. Rigid movement changes the root placement; it does not rebuild meshes,
recreate children or clone Definitions. Bevy propagates child transforms and
renders shared mesh assets. Aggregate selection bounds use the cached local
bounds transformed by the current presentation pose.

The interactive preview and commit use the same semantic edit plan. Preview
changes presentation only; capture, conflict checks, undo and persistence read
authored placement. This prevents a gesture from invalidating its own plan.

## File and integration compatibility

Project files retain their existing Definition/occurrence values and stable IDs.
Native handles and runtime components are not serialized. Existing files load
through the same detached payload and are installed into native asset storage;
no conversion pass or duplicate live registry is required.

Rust integrations must migrate from `DefinitionRegistry` resources to
`DefinitionRead` or `DefinitionWorldExt`. Offline payloads use
`DefinitionSnapshot`. MCP generated-part explanations include full
`local_to_world` matrices; extrusion profile bounds and height are optional for
non-extrusion geometry instead of omitting those parts.

## Regression evidence

Developer regressions cover snapshot isolation, stable asset handles through
edits, native asset collection, cache eviction while meshes remain displayed,
and project round trips. The 1,024-part shared-plan gesture regression checks
preview, cancel, commit, undo and redo retain all generated entity and mesh IDs
and preserve authored placement until commit. These are developer tests, separate
from isolated MCP-agent acceptance and optimized product performance acceptance.
