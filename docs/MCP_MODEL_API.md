# MCP Model API

## Purpose

Talos3D exposes a Model Context Protocol (MCP) surface so external AI agents
and automation clients can inspect and manipulate the authored model through a
structured interface.

This is a public part of the platform rather than a private editor hook. The
same command substrate backs keyboard shortcuts, toolbar actions, menus, the
command palette, and MCP operations.

## Native factory input contracts

`get_entity_creation_schema({"entity_type":"profile_extrusion"})` returns
factory-owned `payload_schema` and `next_tool: create_entity`. Profile extrusion,
sweep and revolve schemas are derived from the same structs their parsers use,
including tagged profile segments and vector dimensions. Factory wrappers must
forward this metadata. Unknown factories and factories without metadata return
errors; they do not provide guessed schemas. This initial coverage does not imply
that every registered factory has a schema.

The schema describes native wire inputs, not construction knowledge, geometric
validity or a curated domain authoring path. Existing recipe and refinement
obligations remain in force. Schema inspection is read-only and available to
knowledge-review sessions and bounded candidate scenarios.

## Evaluated geometry measurements

Call `inspect_element_geometry({})` for the runtime contract, then pass one
`element_id` and optional `triangle_offset`/`triangle_limit` (1–256). Results
contain world-space metre coordinates and triangle normals from the direct render
mesh and its world transform. This is on-demand inspection, not a per-frame
system. It does not recursively rebuild CSG or traverse aggregate children.
Missing meshes and unsupported topology return errors instead of authored-parameter
or AABB substitutes. Display visibility does not change the selected mesh data.

Alternatively pass `pairs: [[first_id, second_id], ...]` to measure minimum
surface distance using Parry's accelerated triangle-mesh queries. The batch is
bounded to 32 pairs, 16 distinct direct meshes and 256 triangles per mesh. Each
selected mesh is captured once and its temporary BVH is reused within the call;
no retained cache, scene rebuild or model mutation occurs. Output binds distances
and nearest triangles to mesh fingerprints. Missing/oversized/degenerate meshes
fail explicitly; split larger inspections into appropriately bounded queries.

This measures surfaces, not solid containment or penetration depth. Zero distance
means surfaces touch or cross; it does not establish an intended joint or support.
A positive distance does not exclude one closed solid being inside another.
No domain-specific clearance threshold or acceptance verdict is supplied.

Pages carry a whole-mesh/transform fingerprint. Discard earlier pages if that
fingerprint changes. Triangle indices are snapshot-local, not stable face IDs.
The full mesh is bounded at 100,000 vertices and triangles; a call hashes O(V+I)
input bytes and transforms only its returned page, with O(page) retained output.
No geometry cache or duplicate persistent mesh is introduced. A complete direct
mesh is not a claim that an assembly's children, construction joints or structural
adequacy have been verified.

The isolated document scenario uses its existing native mesh generators and the
same measurement conversion, explicitly labelled `native_mesh_generator`.
The live app never falls back to this path when its render mesh is unavailable.
This supplies measurements; independent evaluation still decides acceptance.

## Captured edit plans

Use `list_edit_requests` to discover capability-owned request schemas, then
`preview_edit_plan` with `request_kind` and `parameters`. The initial request
is `core.transform`, using the same move/rotate/scale planner and ordered
semantic modifiers as the viewport. For example:

```json
{"request_kind":"core.transform","parameters":{"element_ids":[6],"operation":"move","axis":"x","value":0.2}}
```

Preview leaves authored state and history unchanged. Its transient `plan_id`
identifies immutable before/after snapshots, a content digest, the base document
revision, semantic intents and their capture-time verdict. `inspect_edit_plan`
also reports the current revision, `stale`, `can_apply_now` and `apply_refusal`.
`can_commit` is the captured semantic verdict, not a promise that the base is
still current. A snapshot preview does not establish visual correctness;
`geometry_reviewed` remains false.

`apply_edit_plan` takes only that `plan_id`: it never replans. It refuses stale
or changed before-state, pending history and semantic refusals; success is one
history item with exact undo/redo. IDs are bounded, session-local and consumed
once. Repeating an applied ID fails. Save durable work as native authored
content/AuthoringScript, not as these transient carrier objects.

Native move/rotate/scale retain the exact candidate displayed by the viewport.
Release applies it without recomputing from a newer cursor. Cancel restores
presentation without adding history. MCP writes and authored-state inspection
are fenced while an interactive gesture owns transient geometry; UX observation,
capture and plan inspection remain available. Finish or cancel the gesture
before inspecting an authored base. Superseded candidate IDs cannot apply.

Capabilities register `EditRequestDescriptor` schemas and pure planners in
`EditRequestRegistry`; domain behavior belongs in those planners and the shared
`EditPlanModifiers` stage. The existing transform-modifier adapter is retained
for linked-placement callers. Feature push/pull's type migration and CSG
finalization remain on their existing command path; they are not advertised as
captured request support. No new preview renderer is introduced here.

Compact profiles advertise the canonical `set_property` schema. Its deprecated
`set_entity_property` alias remains available in `full`.

## Curator notification from a cold session

Every authoring bootstrap requires `dkg.curator.notification`, delivered in the
normal guidance packet and available through `get_guidance_card`. It explains
host readiness/consent, knowledge requests, runtime-failure reporting, delivery
receipts, release discovery and actual retry feedback without repository access.

Use `request_corpus_expansion` (`kind`, `rationale`, optional `element_class` and
`jurisdiction`) for missing coverage, including a specific requirement about a
known native modeling term. Native geometry is not proof of product/reference
coverage. Use `report_harness_incident` for broken tools or runtime failures.
A coverage miss from `search_corpus_knowledge` can already contain a notification;
inspect that receipt before reporting the same gap again.
Free-form `rationale` and `kind` are fitted to the incident wire bounds before
recording (`curation.knowledge_request_normalized` reports a change). If the host
still cannot record the gap, `curation.status` is `capture_unavailable` with a
bounded `reason` and `fallback.arguments`; call `report_harness_incident` with
those arguments, which `required_next_tools` then lists first.

Keep `curation.event_id` or the explicit report's `event_id`, not the local gap
number. The per-event `notification_status`, `submitted`, and `incident_id` are
refreshed after delivery; a batch count never establishes this event's intake.
`local_only` requires existing host consent/authentication and a bounded
`submit_pending_harness_incidents` retry. `get_harness_incident_status` follows
that event through intake and release. Product hosts export minimized public
failure identifiers by default and give the user a visible opt-out; the receipt's
`export` object (also `shared_export` in `get_agent_curation_status`) reports the
effective `setting` (`on_by_default`, `opted_out` or `host_controlled`),
`credential_ready` and `enabled`. Export needs a credential and service URL, stops
on opt-out or sign-out without deleting local records, and never exports another
account's reports or private evidence (prose needs a separate explicit host
permission, which the default never grants). A queued job is not a remedy, and a
released reference is not proof of executable coverage or a successful edit.
Only the curator proposes shared knowledge; the user agent discovers a released
revision, re-plans against current state, verifies the result and reports the
actual outcome with `report_harness_retry_outcome`.

## Bootstrap and on-demand guidance

The bootstrap packet carries one canonical representation of the contract:
`{guidance_id, version, prompt_text}` under the ledger key `guidance`. The
structured `component_structure`, `references` and chapter metadata are
supplementary detail served by `get_authoring_guidance`; they are not repeated
in the packet. In that detail view each `guidance_chapters` entry has
`next_tool: get_guidance_card` and `next_arguments: {card_id: ...}`.

Cards synthesized from the active guidance itself (its
`authoring_guidance:<id>` pointer card and one card per reference) only point
back at the canonical contract. They resolve through `get_guidance_card` but
are not must-read obligations.

Every read obligation has one owner: a session ledger keyed by resource key
(`guidance`, `card:<id>`, `skill:<id>`) and content `sha256`. A resource that
is completely delivered once, inline in the packet or through its own tool,
satisfies the obligation. Partial, repeated or unrelated reads never revoke
it; only a newer observed revision of the same key does, and only for that
key. There is no caller-supplied completion assertion. A required resource the
instance cannot serve stays in the manifest with `available: false`, its error
and `next_tool: report_harness_incident`, and remains a blocking obligation.

A contract obligation such as "read this chapter before authoring" is data,
not prose alone. A capability declares it with the `MutationPrerequisiteCards`
resource. The snapshot lists it as `must_read_before_mutation_card_ids` and the
packet manifest lists it by identity with `required_before:
"first_model_mutation"`. It is not inlined into the bootstrap. The session
enters phase `prepare` after discovery: discovery and inspection stay open, and
model mutation is blocked until each listed card has been read completely once
(through `get_guidance_card` or any delivery that records the same digest). A
declared card the instance cannot serve stays a blocking gap naming
`report_harness_incident`.

`list_agent_skills` and `find_agent_skills` list operating procedures. A
reference-passage record (no referenced or validation tools, no success
criteria, requiring only `search_corpus_knowledge`/`lookup_source_passage`) is
not listed by default and is never recommended in the session welcome; the
listing's note gives the hidden count. Its passages stay available through
`search_corpus_knowledge`, and `include_references: true` lists the records.

## What It Exposes

The MCP surface is designed around the authored model rather than render
meshes. Clients can:

- inspect authored entities and normalized property data
- inspect model-level summaries and document properties
- discover registered assembly types, reusable assembly patterns, and relation vocabulary
- inspect authored semantic assemblies and typed relations
- query registered commands, toolbars, layers, groups, and selection state
- invoke write operations through the same command pipeline the UI uses
- import files and capture viewport screenshots

Recent additions expose first steps toward higher-order semantic structure:
capabilities can register assembly types, reusable assembly patterns, and
relation vocabulary, and MCP clients can inspect or create authored assemblies
and relations through structured tools.

The recipe-discovery surface now also supports a session-scoped bridge for
dynamic recipe learning. Missing recipes can be captured as draft artifacts
linked to corpus gaps and source passages, marked installed for the current
session, and then surfaced back through recipe discovery tools without
requiring product-code changes or hot-loaded Rust.

The same bridge now exists for reusable layered assembly patterns. Missing wall
or roof stack knowledge can be captured as session-scoped assembly-pattern
drafts, linked to corpus evidence, marked installed for consultation, and
surfaced back through `list_vocabulary` without changing product code.

Desktop builds may also warm-start these session drafts from a storage-backed
local cache. That cache is non-authoritative: it exists so standalone desktop
sessions can resume useful learned context without assuming any backend.

The modeling layer also exposes authored edge features such as `fillet` and
`chamfer` through the same public APIs. AI clients can create them with
`create_entity`, edit them with `set_property`, or invoke the matching command
entries through `invoke_command`.

### Level datums and level membership

`level_datum` is a domain-neutral, gravity-aligned horizontal reference plane
(`label`, free-form `kind` tag, world `elevation` on Y, explicit `ordering`,
optional `cut_offset` / `view_depth` plan-cut metadata, optional bounded
`extent` `{min:[x,z], max:[x,z]}`). Domains project their own meaning (storey,
deck, mezzanine) on it. `level_membership` is an explicit authored relation
entity with its own id: `member`, `datum`, `scope` (`resident` = home level, at
most one per member; `spanning`; `exceptional`, which requires `rationale`),
`provenance` (`derived`, `authored`, `authored_override`), optional `role`, and
the analysis `derivation` evidence.

- Create, read, update and delete both with `create_entity`, `get_entity`,
  `get_entity_details`, `set_property`, `list_entities` and `delete_entities`;
  `get_entity_creation_schema` returns each payload schema. Datum properties:
  `label`, `kind`, `elevation`, `ordering`, `cut_offset`, `view_depth`,
  `extent`. Membership `role` / `rationale` are editable (editing a derived
  membership makes it an authored override); `member`, `datum`, `scope`,
  `provenance` are read-only.
- `list_levels` returns datums in order with their memberships and any dangling
  memberships; filter with `datum` or `member`.
- Semantic edits are edit requests (`list_edit_requests`, `preview_edit_plan`,
  `apply_edit_plan`): `core.level_membership_assign` (add, update, or move a
  resident membership keeping its id), `core.level_membership_remove`, and
  `core.level_membership_propose` (elevation analysis of member bounds against
  datums; refreshes derived memberships, never overwrites authored ones).
- Membership is never inferred on read. Deleting a datum or a member removes
  the memberships that reference it, never the members themselves; undo
  restores them. Level datums are metadata with no viewport presentation.

Reference annotations are also directly addressable through MCP:
`place_guide_line` creates construction lines from an anchor plus direction,
an anchor plus `through` point, or an angular contract
(`reference_direction`, `angle_degrees`, `plane_normal`). `place_dimension_line`
creates measured annotations from start and end points plus an explicit visible
line placement (`line_point` or scalar `offset`), with optional extension and
unit overrides. For authoring workflows that should not reconstruct raw world
points, `place_dimension_between_handles` resolves stable handle ids such as
box `corner_0` … `corner_7` through the same public handle surface exposed by
`list_handles`.

Draft documents are agent-addressable through the registered command surface.
Use `list_commands` to discover the typed schemas for
`drafting.create_draft`, `drafting.select_draft`,
`drafting.update_membership`, and `drafting.inspect_drafts`, then invoke them
with `invoke_command`. A Draft is a semantic drawing-metadata container: it
references existing 3D model entities and 2D annotations by stable element id,
while `DrawingScene` projections and export bytes remain derived. The Draft's
plane reuses the same `DrawingPlane` consumed by interactive tools, so agent and
UI creation share one coordinate-frame contract.

A Draft may be bound to a registered domain *Draft policy* with
`drafting.create_draft` `policy_id` and `policy_scope` (the policy validates the
scope and derives the plane, so an explicit plane is rejected). In a bound Draft,
ordinary `drafting.create_*` strokes remain annotations. Model-bearing intent is
a typed request: `drafting.list_model_intents` lists the policy's intents and
parameter schemas, `drafting.preview_model_request` (`intent`, `shape` in
Draft-plane coordinates, `parameters`) resolves it to exactly one
`AuthoredEditPlan` or refuses with assumptions, unresolved decisions and, where
no governed path exists, a `corpus_gap`. It never mutates; apply the returned
`plan_id` with `apply_edit_plan`. The `drafting.place_model_request` pointer tool
calls the same planner, previews the candidate from the plan's own snapshots and
applies the reviewed plan through the same path.

While Drafting is active on a policy-bound Draft, generic creation of model
entities (viewport primitive tools, `create_entity`, duplication, import) is
refused without mutating, with a `generic_creation_refused` refusal that points
at the policy's intents; the policy may allow specific entity types through
`DraftPolicy::generic_creation`. Drawing metadata (labels, dimensions, plane
primitives) is never refused, and leaving Drafting or selecting an unbound
Draft reopens generic creation.

Linked documents use the same registered command surface. Discover and invoke
`modeling.place_linked_model` to insert an external Talos3D document as a live
instance. Pass `path` for any existing `.talos3d` project (optionally `name`);
without `path`, the UI opens a file chooser. Loose objects and multiple root
groups are supported without extracting or modifying the source first.
The result contains an explicit `linked_model_instance` relationship,
including the source path/root/hash, instance root/frame, and source-to-scene
identity map. `source_kind` is `group` for a single source group or `document`
for a complete project wrapped by a virtual source root. A document root's
`source_root_id` is a relationship-owned identity, not a persisted entity in
the source file; its mapping resolves to the host instance root. The persisted
`source_root_is_document` flag makes refresh rebuild this container even if the
source's top-level hierarchy changes. Existing links without that flag retain
their original group-root semantics.

Placement is one history operation, so undo removes the complete
instance and redo restores the same relationship and scene ids.

Use the read-only `modeling.inspect_linked_models` command to inspect one or
more relationships without refreshing them. Pass `group_id`, `group_ids`, or
neither to inspect selected linked roots and otherwise all linked roots. Each
result reports whether the external source is `current`, `changed`, or
`unavailable` relative to the last successfully loaded hash. Use
`modeling.refresh_linked_models` for the separate mutating lifecycle step.

Linked instances also refresh automatically when their source changed on disk:
once when a host document is loaded (`load_project`, open, or returning to the
host after `modeling.open_linked_model` edited and saved the source) and
periodically while the host is open. Auto-refresh uses the same refresh path as
`modeling.refresh_linked_models` (source-owned members are replaced; host-owned
dependents, placement and overrides are preserved) and only touches instances
whose source hash differs from the loaded hash. The load-time refresh is part of
loading, so it has no separate undo entry; it marks the host document dirty
because the in-memory host now differs from its saved file, so the refreshed
state is persisted only by an explicit save. A load never has unsaved host edits
to clobber, and a source that cannot be read or parsed is logged and left
unrefreshed without blocking the load or other links.
Downstream domain capabilities should resolve their semantics through the
reported instance root and identity map rather than treating mapped members as
ordinary host-owned geometry.

Use `modeling.inspect_linked_model_placement_subject` before a domain placement
operation. Pass `instance_root_id` (or select one linked root). An applicable
result includes resolved bounds, source-owned ids, host-dependent ids, a
mapping fingerprint, and a refresh-safe source anchor. `not_applicable` and
`stale_mapping` are structured non-mutating outcomes. Transform the returned
instance root as one subject; direct `transform`, `set_property`, or delete
requests against mapped source-owned members are rejected. Host-owned dependent
representations remain attached to the instance when its source is refreshed.

`get_camera` reports both the orbit controller's navigation values and the
actual live `view_position`, `view_forward`, `view_up`, and `view_right` axes.
The latter are authoritative while a Draft plane constrains orientation,
because yaw/pitch alone cannot express arbitrary Draft roll. `set_camera` may
still change focus and zoom during Drafting, but the active Draft constraint is
reapplied before the command response is returned.

Built-in definition libraries are also loaded at startup and show up through
the same definition-library inspection tools as project-local libraries. Their
reported scope is `Bundled`, which distinguishes shipped catalogs from
document-local or imported external libraries.

Material payloads expose a broader Bevy-backed appearance contract than the
initial MVP: specular tint, transmission, thickness, IOR, attenuation,
clearcoat, anisotropy, unlit/fog flags, and depth bias are all readable and
writeable through the material tools.

Texture mapping is also agent-addressable. Use `get_texture_mapping`,
`update_texture_mapping`, and `reset_texture_mapping` against exactly one target:
either `material_id` for the shared material default or `element_id` for an
assignment-scoped override. Mapping payloads cover projection, `uv_scale`,
`uv_offset`, `uv_rotation_deg`, `flip_u`, `flip_v`, and `blend_sharpness`.
Element-target inspection includes UV diagnostics so agents can distinguish a
bad mapping transform from missing or degenerate mesh UVs. Non-UV projections
are accepted as authored intent but reported as not yet rendered by the current
Bevy `StandardMaterial` path.

Viewport renderer state is also available over MCP through
`get_render_settings` and `set_render_settings`. Those tools expose
tonemapping, exposure, SSAO, bloom, SSR, background color, grid visibility,
paper fill, X-Ray face transparency, and drawing overlays so an agent can tune
the working view or compose export-ready drawing views without simulating UI
input. X-Ray is also available as the `view.toggle_xray` command; invoking it
without parameters toggles the user-facing view, while `enabled` can set an
explicit on/off state for automation. The default X-Ray face alpha is `0.5`.

Scene lighting is also available over MCP. Ambient lighting is explicit scene
state, while directional, point, and spot lights are authored entities with
stable element ids and editable properties.

## Standard Agent Loop

Agents should treat MCP as a semantic model contract, not as a geometry macro
recorder. The expected loop is:

1. Start with `negotiate_agent_session`. Confirm the returned instance id, then
   call `get_agent_guidance_packet` and follow its pages to receive the
   canonical guidance, all must-read cards and all must-read agent skills
   once, by identity; fetch only manifest entries it did not deliver. Follow the returned
   `guidance_state.next_actions`; `get_agent_guidance_state` restores a compact
   current phase after compaction, task/profile changes, or a blocked call.
2. Inspect the loaded capability surface with `list_vocabulary`,
   `list_element_classes`, `list_recipe_families`, `list_constraints`,
   `list_generation_priors`, and `list_catalog_providers` as directed by the
   welcome.
3. Inspect the current document with `model_summary`, entity queries, assembly
   queries, relation queries, selection state, camera state, and screenshots
   where visual grounding is useful.
4. Author or refine semantic structure through commands and Model API tools.
   Prefer authored entities, assemblies, relations, recipes, definitions, and
   stable handles over raw coordinate reconstruction.
   For repeatable work, capture the intended entities, relations, recipe
   choices, validation expectations, and deferrals as a scenario file rather
   than leaving the plan only in the prompt transcript.
5. Run validation after meaningful changes. Treat findings as part of the
   authoring loop, not as a final report bolted on at the end.
6. Explain unresolved findings and obligations in terms of refinement state:
   conceptual gaps, schematic coordination issues, constructible blockers, or
   explicitly deferred work.
7. When a needed recipe, assembly pattern, source, or rule is missing, create a
   gap or session draft instead of inventing unsupported structure silently.
8. Re-run validation after each refinement step and preserve accepted waivers
   or deferrals as authored state.
9. Produce named views, screenshots, and drawing exports from the same authored
   model when the result is ready to communicate.

This loop is intentionally agent-independent. The embedded assistant, Claude,
Codex, scripted tests, and future hosted agents should all follow the same
surface. If a workflow only works through hidden editor hooks or prompt luck, it
is not aligned with the platform direction.

## Running Talos3D With MCP Enabled

Start the public core app with the `model-api` feature:

```bash
cargo run --manifest-path app-core/Cargo.toml --features model-api
```

To run multiple MCP-enabled instances without collisions, provide a unique
instance id and port:

```bash
cargo run --manifest-path app-core/Cargo.toml --features model-api -- --instance-id codex --model-api-port 24842
cargo run --manifest-path app-core/Cargo.toml --features model-api -- --instance-id claude --model-api-port 24901
```

The core app target is `app-core/`. The sibling `app/` target is a product
composition used in the full Appverket workspace and may depend on private
domain packs such as architecture extensions.

If no port is provided, Talos3D prefers `24842` and automatically falls back to
an available port when that default is already in use.

When enabled, Talos3D exposes MCP endpoints in two forms:

- stdio transport for local process-based integrations (developer builds only,
  see below)
- streamable HTTP at `http://127.0.0.1:<port>/mcp` (all builds)

#### Commercial builds and developer hooks

The Cargo feature `model-api` is what commercial desktop builds ship: loopback
HTTP, one-time pairing, bearer authentication on every route except
`POST /mcp/pair`, Host/Origin checks. The Cargo feature `model-api-dev-hooks`
adds developer-only wiring and must never be enabled by a commercial build:

- the unauthenticated stdio transport;
- `TALOS3D_MODEL_API_TOKEN`, which presets the pairing code (commercial builds
  always generate a random code that only the in-app prompt shows);
- the `.mcp.json` client-config writers (`TALOS3D_MCP_CONFIG_PATHS`,
  `TALOS3D_WRITE_MCP_CONFIG`, `TALOS3D_MCP_HEADERS_HELPER`);
- `TALOS3D_EVALUATION_KNOWLEDGE_CONNECTION` scoped evaluation admission.

These are compiled out, not disabled at run time, so no environment variable
can turn them on in a commercial binary. The rest of this document describes
the developer-build behavior unless it says otherwise.

On startup the app writes local, untracked `.mcp.json` files for the detected
Talos3D core checkout and outer multi-repo workspace, when those roots are
discoverable from the launch directory. That gives fresh MCP clients a
repository-scoped endpoint config with the actual bound port:

```json
{
  "mcpServers": {
    "talos3d": {
      "type": "http",
      "url": "http://127.0.0.1:24842/mcp"
    }
  }
}
```

Those files are intentionally ignored so local ports and instance choices do not
end up committed. They contain discovery facts only, never a pairing grant or
bearer credential. Set `TALOS3D_MCP_CONFIG_PATHS` to an OS path-list of explicit config
files when launching from a packaged app or another directory. Set
`TALOS3D_WRITE_MCP_CONFIG=false` to disable writing local client configs.

Talos3D refreshes only the `url` of an existing `talos3d` entry, so
client-owned fields on it survive relaunches. When
`TALOS3D_MCP_HEADERS_HELPER` names a command, Talos3D also writes it as the
entry's Claude Code `headersHelper`. The helper runs at connect time and prints
the request headers as JSON; Claude Code passes the endpoint in
`CLAUDE_CODE_MCP_SERVER_URL`. The config still holds only the helper command,
never a credential.

### Access control

For the implementation-specific protocol, trust-boundary analysis, threat
model, known limitations, hardening backlog, remote OAuth requirements, and
review checklist, see
[MCP Authentication Security Review](./MCP_AUTH_SECURITY_REVIEW.md).

The local HTTP transport uses a user-mediated, one-time pairing handoff. The
user-visible **Connect an AI Agent** prompt contains a random single-use pairing
code, never the MCP bearer. The intended agent sends the code once to
`POST /mcp/pair`; Talos3D atomically consumes it and returns a separate random
process-lifetime access token. Replaying the prompt fails. Clients then send:

```http
Authorization: Bearer <access-token-returned-by-pairing>
```

Missing or invalid credentials receive `401 Unauthorized`. Restarting the app
invalidates both values. Pairing proves that a user with access to the local
Talos3D desktop UX handed this running instance to the agent. It does not
establish a named user, delegated agent identity, or independent command
authorization policy; the local desktop/OS session is the user-presence trust
boundary.

Multiple local clients may reuse the same process-lifetime bearer while each
negotiates its own MCP session. Pairing is not an exclusive agent lease. When
`TALOS3D_MCP_HEADERS_HELPER` is configured, the paired onboarding dialog directs
clients to the launcher-managed credential helper instead of a restart loop.
The separate curator configuration does not choose the model-editing client.

The app defaults to a generated pairing code. A repeatable local test harness,
or a local development launcher the user invokes, may provision a code of at least
32 non-whitespace characters through `TALOS3D_MODEL_API_TOKEN`; Talos3D still
keeps that value out of logs, manifests, discovery configs, and `InstanceInfo`.
Such a launcher stands in for the in-app handoff: it must generate a fresh code
per launch, redeem it immediately, and keep the returned bearer in storage only
the local user can read. The local OS session remains the trust boundary.

This local pairing route is deliberately not presented as production OAuth.
A shared or remotely reachable Talos3D resource must follow the MCP
authorization specification: OAuth authorization-server and protected-resource
metadata discovery, Authorization Code with PKCE for user-delegated access,
resource/audience-bound tokens, least-privilege scopes, explicit consent,
expiry, revocation, and audit binding to the authenticated Talos3D user and MCP
client. A remote onboarding prompt carries discovery information only; it must
not carry an access token, refresh token, client secret, or reusable API key.

The bearer check complements the loopback access guard: the `Host` header must
name the loopback authority actually bound (defeating DNS-rebinding), and any
`Origin` header must be the matching loopback origin (defeating cross-origin
browser drive-bys). Requests that fail those checks receive `403 Forbidden`.
Capability profiles remain separate tool-surface filters and are never treated
as authentication or authorization.

## Agent Welcome And Onboarding

`negotiate_agent_session` is the Talos3D-native connection handshake. It is
available in every capability profile and accepts an Agent Hello with optional
client identity, task, requested profile, context budget, delegation mode, and
support flags for skills, MCP resources/prompts, images, notifications,
interactive approval, and optional MCP-backed lifecycle hooks.

The Agent Welcome returns:

- the exact `InstanceInfo` for the running app;
- the active and available profiles without silently switching them;
- the security assurance known by this transport, including successful
  instance-bound bearer authentication derived from a single-use local pairing
  handoff, without claiming delegated user identity;
- a compact live capability snapshot, required guidance-card ids, and a
  server-owned `guidance_state` with the current phase, blocking obligations,
  and exact next actions;
- at most a small context-budget-aware set of task-relevant agent-skill
  summaries when the client supports skills;
- tool/card fallbacks, ordered bootstrap calls, required invariants, and refresh
  triggers;
- revision anchors for the facts the runtime can version, and an explicit
  `null` knowledge epoch while no single authoritative mutable-knowledge epoch
  exists.

The handshake is safe to repeat after reconnect, task/profile change,
`tools/list_changed`, stale guidance, or curated-path/corpus changes. It
composes the same runtime registries as the normal tools; it is not a second
knowledge store.

`get_agent_guidance_packet` (contract version 2) collapses the bootstrap into
one MCP route. The first page leads with a `manifest`: one entry per required
resource with `key`, `kind`, `id`, `sha256`, `bytes` and its `retrieval` tool
and arguments. Pages (`talos3d.guidance-page.v2`) then carry `units`: a whole
resource (`content`), or ordered parts of one oversize resource (`fields`
objects to merge, or paragraph-bounded `text_segment`s to concatenate per
`field`). Content is never cut into fragments of a serialized JSON document.
`completed_resource_keys` names the resources a page finished; those are
recorded as read and need no further fetch. Follow `next_tool` with
`next_arguments` until `delivery_complete`. Each page is at most 12,000
serialized bytes; cursors are unit indexes, cannot skip unread units and are
bound to the negotiated session and the resource. Snapshots are kept per tool
(up to four concurrent card snapshots), so parallel card reads and an
unfinished packet do not invalidate each other. `get_guidance_card` and
`get_authoring_guidance` keep their plain shape when a resource fits one page
and use the same page format otherwise. No local file or shell tool is needed.
Delivery records are not proof of comprehension.

One read ledger owns these obligations, so later responses report read state
instead of re-asking for delivered content. `get_capability_snapshot` lists in
`must_read_guidance_card_ids` / `must_read_agent_skill_ids` only what the
active session has **not** read yet, and reports delivered resources under
`already_read_guidance_card_ids` / `already_read_agent_skill_ids`; those need
not be fetched again, and re-reading one is counted as duplicate bytes rather
than refused. A newer revision of one resource (a changed `sha256`)
moves exactly that id back to the must-read list. Without an active negotiated
session nothing is read, so every required id stays outstanding.

Responses state shared metadata once. A list of corpus gaps carries one
`curated_gap_route` (`suggested_next_tool`, `required_next_tools`,
`completion_criteria`, `gap_record_is_terminal`) that applies to every
`no_curated_paths` entry, and each entry keeps only what differs — its
`element_class`, `missing_artifact_kind` and related asset ids. A single gap
served as its own response (`discover_curated_paths`) still carries that
routing inline. The negotiation welcome likewise states
`required_invariants` once at top level; its embedded `guidance_state` omits
them, while `get_agent_guidance_state` always carries them for rehydration.

`discover_curated_paths` responses are bounded the same way. Only the top three
`recipe_rankings` inline their `parameters` schema; a lower-ranked entry whose
detail was left out or shortened carries `omitted_detail { fields,
parameter_count, retrieve }`, where `retrieve` is the exact
`list_recipe_families { family_id }` call that returns that family in full.
Detail is omitted only when that call reproduces it exactly. `curated_assets`
are served in full by the `recipe` kind and `parametric_types` by the
`parametric` kind; other kinds repeat every entry's identity and executability
in compact form and name the section under `compact_sections` with its
`owner_path_kind` and the exact `discover_curated_paths` call that returns the
full entries. Gap routing and `suggested_next_tool` are decided from the full
entries before the response is bounded.

`live_guidance_state` on every page, and `get_agent_guidance_state`, report
`onboarding_metrics` measured by the server until the first authorised model
mutation: `guidance_requests`, `response_bytes`, `unique_resource_bytes` and
`duplicate_resource_bytes` (resources served again at an already read
revision). Client token usage is not observable by the server.

The server serializes each snapshot once, retains at most two snapshots of
2 MB each per MCP connection, and slices bounded fragments on subsequent calls.
There is no per-frame work. Once negotiation
activates a guidance session, the Model API rejects mutating calls until that
packet and the task-relevant recipe/parametric/definition/prior probes are
complete. The
server observes successful MCP calls directly, invalidates verification
evidence after later edits, and exposes the resulting trajectory through
`get_agent_guidance_state`. Legacy clients that never negotiate remain
compatible, but the generated onboarding path always negotiates.

The packet explicitly reports `authoritative_guidance_available`. A
domain-neutral or incomplete app composition may legitimately expose the MCP
transport without installing a capability's canonical authoring prompt; in
that case the guidance state remains in `Bootstrap` with an
`authoritative-guidance-unavailable` obligation and all negotiated model
mutation remains blocked. Onboarding must initialize a capability composition
with real guidance instead of treating an empty prompt as permission to
improvise.

Clients that declare `supports.lifecycle_hooks=true` also receive a rule-free
`codex-hooks/v1` projection. It maps `PreToolUse`, `PostCompact`, and `Stop` to
`agent_guidance_preflight`, `agent_guidance_after_compact`, and
`agent_guidance_completion_check`. Hooks improve timing and context continuity;
they are not the enforcement boundary. Desktop onboarding can copy the exact
Codex configuration for explicit installation and trust review, while generic
MCP onboarding remains complete without it.

Desktop apps expose this through **AI → Connect an AI Agent…**. The dialog shows
the live instance and endpoint and generates a ready-to-paste onboarding prompt
with one-click copy. A separate **Copy Codex hook config** action emits the
optional lifecycle projection without credentials or domain rules. The local
prompt carries a single-use pairing grant, rendezvous facts, and stable
instructions; the bearer is returned only after redemption. Current Talos3D
knowledge still comes from the welcome and its follow-up calls. Treat the
copied local prompt as a short-lived secret and share it only with the intended
agent.

## Capability Profiles (tool gating)

The full router registers a large tool surface, whose schemas cost a connecting agent
a substantial cold-start context budget. Measure the current schemas and mandatory guidance together rather than relying on historical tool counts. To keep sessions lean, the
advertised tool surface is gated by a named **capability profile**. The session
contract — `get_instance_info`, `negotiate_agent_session`, the
`get_agent_guidance_*` and `agent_guidance_*` lifecycle tools,
`get_authoring_guidance`, `get_capability_snapshot`, `list_guidance_cards` /
`get_guidance_card`, `discover_curated_paths`, agent-skill discovery, and
`set_session_profile`
itself — is present in **every** profile, so a fresh MCP-only agent can always
discover guidance and curated paths regardless of gating.

| Profile         | Scope                                                                                                                    |
| --------------- | ------------------------------------------------------------------------------------------------------------------------ |
| `authoring`     | Default. The standard authoring loop: inspection, entity/geometry editing, materials, recipes/discovery and the ADR-042 corpus-gap flow, definitions/occurrences/hosted placement, parametric types, validation and structured geometric checks, refinement and obligations, camera/screenshot capture, project save/load/import, and the `list_commands`/`invoke_command` escape hatch (149 tools / 149,528 compact schema bytes at the focused-authoring checkpoint). |
| `focused-authoring` | Bounded curated authoring and semantic edits: bootstrap/discovery, authored inspection and evidence, shared edit requests, recipes/Definitions/parametrics, gaps, validation, capture, history and save/reload. Omits raw primitive creation and bulk/advanced operations; switch profiles when required. Checkpoint: 83 tools / 70,365 schema bytes, below the fixed gates of 100 tools and 75% of authoring bytes. |
| `inspection`    | Read-only: model/scene/semantic reads, validation checks, camera and screenshot. No model writes.                          |
| `curation`      | Knowledge curation: corpus passages, recipe/assembly-pattern draft management, definition libraries and workspaces, material specs, rule packs, procedural sessions, provenance/grounding, plus inspection and capture. |
| `ux-automation` | UI automation: `ux_*` input simulation, named views, clip planes, toolbars, render/lighting look-dev, command invocation, plus inspection and capture. |
| `full`          | The entire tool surface.                                                                                                   |

Selecting a profile:

- **At connect (HTTP):** each profile has its own endpoint —
  `http://127.0.0.1:<port>/mcp/authoring`, `/mcp/inspection`, `/mcp/curation`,
  `/mcp/focused-authoring`, `/mcp/ux-automation`, `/mcp/full`. Plain `/mcp` serves the default profile
  (`authoring`, or `TALOS3D_MCP_PROFILE` when set).
- **At runtime (any transport):** call `set_session_profile` with
  `{"profile": "full"}` (or omit `profile` to report the current one). Re-fetch
  `tools/list` after changing profiles. Stdio also emits `tools/list_changed`;
  HTTP reports `changed` explicitly and does not require a notification listener.
- **HTTP session lifetime:** initialize returns `Mcp-Session-Id`. Send
  `notifications/initialized`, then include that id on subsequent requests.
  Each initialized session owns its profile, even when clients share a URL and
  instance bearer. Paths choose the initial profile only. A reconnect using the
  same live id retains the profile; a new initialize starts from the path's
  default. DELETE the session on exit. Sessions expire after 30 minutes of
  inactivity or when the app exits; on HTTP 404 initialize again and bootstrap.
  Stateful responses use SSE; read the response matching the request id and
  tolerate intervening notification/priming events. The bearer remains required
  on every request and is never used as a client identity.

The workspace one-shot MCP helper creates and closes a session per invocation.
Use a profile URL such as `/mcp/curation` for those calls; switching a temporary
session does not alter the profile of later invocations or other clients.

Gating is honest rather than silent: calling a tool outside the active profile
returns a structured error naming the profiles that contain it and pointing at
`set_session_profile`, and `get_capability_snapshot` filters its `next_tools`
steering list to the active profile so a gated session is never pointed at a
tool it cannot call. Curated Definition discovery identifies the registered
`definition.instantiate` or `definition.instantiate_hosted` path and includes
`library_id` in its instructions. When gated, `suggested_next_tool` is
`set_session_profile` and `required_profile` identifies the transition; the
asset retains its registered `instantiate_tool`. A profile gate is not a corpus
gap. Read-only authoring provenance and claim grounding are available in both
authoring and inspection without enabling curation writes. Per-profile tool lists are frozen, schema-sanitized once
per process, and shared across sessions.

Tool-to-profile membership lives in
`crates/talos3d-core/src/plugins/model_api/profiles.rs` (one explicit
name→category table plus prefix rules for namespaced families). A test fails if
a new tool is left unclassified, so additions land in a profile deliberately.

## Instance Discovery

Each MCP-enabled instance writes a discovery manifest to:

- developer builds: `/tmp/talos3d-instances/<instance-id>.json`, or the directory
  in `TALOS3D_INSTANCE_REGISTRY_DIR`;
- commercial builds: `<instance-id>.json` in a private per-user directory (mode
  0700), for example `~/Library/Application Support/Talos3D/instances` on macOS;
  the override is ignored.

The manifest includes:

- `instance_id`
- `pid`
- `http_port`
- `http_url`
- `registry_path`

After connecting, clients should call `get_instance_info` to confirm they are
attached to the intended instance.

`get_instance_info` also reports the live `authoring_guidance_id` and
`authoring_guidance_version` when an authoring guidance resource is installed.
Treat the live MCP value as authoritative for the running app. If local docs or
source files claim a newer guidance version, rebuild/restart the app before
authoring; otherwise the agent is operating against a stale harness.

If MCP tool discovery is empty in a fresh agent session, that only means the
client did not load a Talos3D server yet. Check `.mcp.json` first, then fall
back to the instance registry above. Prefer manifests whose `pid` is still
running and whose `http_url` responds to MCP `initialize`; stale manifests can
remain after an app process exits.

## Tool Surface

Which of these tools a session actually sees depends on its
[capability profile](#capability-profiles-tool-gating); the lists below
describe the full surface. Current tool categories include:

### Model inspection

- `get_instance_info`
- `negotiate_agent_session`
- `get_agent_guidance_packet`
- `get_agent_guidance_state`
- `agent_guidance_preflight`
- `agent_guidance_after_compact`
- `agent_guidance_completion_check`
- `list_entities`
- `get_entity`
- `get_entity_details`
- `model_summary`

### Semantic vocabulary and structure

- `list_vocabulary`
- `list_assemblies`
- `get_assembly`
- `list_assembly_members`
- `query_relations`
- `list_levels`
- `preview_semantic_assembly_from_selection`

`list_vocabulary` now returns:

- `assembly_types`
- `assembly_patterns`
- `relation_types`

### Recipe discovery and session drafts

- `list_element_classes`
- `list_recipe_families`
- `select_recipe`
- `list_constraints`
- `list_generation_priors`
- `list_catalog_providers`
- `catalog_query`
- `list_corpus_gaps`
- `request_corpus_expansion`
- `lookup_source_passage`
- `draft_rule_pack`
- `list_recipe_drafts`
- `get_recipe_draft`
- `save_recipe_draft`
- `set_recipe_draft_status`
- `list_assembly_pattern_drafts`
- `get_assembly_pattern_draft`
- `save_assembly_pattern_draft`
- `set_assembly_pattern_draft_status`

### Validation and findings

- `run_validation`
- `explain_finding`
- `run_validation_v2`
- `explain_finding_v2`

Structured geometric checks (read-only, AABB-level, on demand — intended as a
cheap first verification pass before `take_screenshot`):

- `get_world_aabb` — world-space AABB per element plus the combined box
- `check_overlaps` — pairwise AABB intersections (group/member pairs excluded;
  capped with a `truncated` flag)
- `check_floating` — elements whose underside hangs above the nearest support
  (falls back to the y=0 plane when no terrain elevation is available)
- `check_clearance` — AABB distance between two elements against a minimum

### Agentic authoring run contract

The guidance-card surface carries an eval-style harness contract in addition to
plain prose. Bootstrap cards such as `dkg.authoring_run_contract` and
`dkg.trajectory_eval` expose:

- `required_trajectory_tool_ids` — tools expected in a well-formed run
- `success_criteria` — output/evidence rubric
- `stop_conditions` — when to record a gap or stop instead of improvising
- `observability_events` — facts the agent should be able to report or audit
- `recommended_profile` — suggested capability profile for the task shape

For non-trivial authoring, a final claim should be backed by intent, discovered
resources, selected execution path, validation findings, structured geometric
checks where relevant, screenshot review, unresolved CorpusGap ids, and the
active guidance version. This evaluates both the final model and the tool
trajectory that produced it.

### Editing and authored changes

- `create_entity`
- `create_box`
- `place_guide_line`
- `place_dimension_line`
- `place_dimension_between_handles`
- `create_assembly`
- `create_semantic_assembly_from_selection`
- `delete_entities`
- `transform`
- `set_property`
- `set_entity_property` (deprecated alias of `set_property`)
- `split_box_face`

For fillet/chamfer specifically:

- `create_entity` supports `type: "fillet"` with `source`, `radius`, and
  optional `segments`
- `create_entity` supports `type: "chamfer"` with `source` and `distance`
- `set_property` can update `radius` / `segments` on a fillet and `distance`
  on a chamfer
- `invoke_command` can call `modeling.create_fillet` or
  `modeling.create_chamfer`

### Document and UI state

- `get_document_properties`
- `set_document_properties`
- `list_toolbars`
- `set_toolbar_layout`
- `list_commands`
- `invoke_command`
- `get_selection`
- `set_selection`
- `get_render_settings`
- `set_render_settings`
- `get_camera`
- `set_camera`
- `get_lighting_scene`
- `list_lights`
- `create_light`
- `update_light`
- `delete_light`
- `set_ambient_light`
- `restore_default_light_rig`
- `view_list`
- `view_save`
- `view_restore`
- `view_update`
- `view_delete`

### Groups and layers

- `get_editing_context`
- `enter_group`
- `exit_group`
- `list_group_members`
- `list_layers`
- `set_layer_visibility`
- `set_layer_locked`
- `assign_layer`
- `create_layer`

### Import and capture

- `list_importers`
- `import_file`
- `take_screenshot` (`include_ui: true` captures the full egui app window for UX QA)
- `export_drawing`

`model_summary` now also reports `assembly_counts` and `relation_counts` in
addition to entity counts and capability-defined metrics.

### Local coordinate frames (groups as scene-graph nodes) — ADR-058

A group carries a **local coordinate frame** (origin + rotation, identity by
default). Geometry authored while you are *inside* the group is expressed in that
rectified local frame and composed to world by the frame — the scene-graph /
SketchUp-component model. This is the correct way to build an angled or compound
volume: author it **axis-aligned** in clean local coordinates and let the frame
carry the angle, so every wall and gable-end inherits the same orientation and
can never be left disagreeing with the body of the volume.

Two equivalent workflows (no new tool needed):

1. **Frame-first.** Create the group with a frame, enter it, author axis-aligned:
   ```
   create_entity {"type":"group","name":"living_wing",
                  "frame_origin":[12,0,4],"frame_rotate_euler_deg":[0,18,0]}
   enter_group   {"element_id": <group>}
   create_box    {... axis-aligned coords in the wing's local frame ...}   // auto-joins the group, composed to world
   wall / opening / instantiate_recipe ...                                  // all inherit the 18° Y rotation
   exit_group    {}
   ```
2. **Author-then-rotate.** Create a plain group, enter, author axis-aligned at the
   origin, exit, then rotate the whole assembly as one rigid unit about its
   junction corner:
   ```
   transform {"element_ids":[<group>],"operation":"rotate","axis":"Y",
              "value":18,"pivot":[12,0,4]}
   ```

`get_editing_context` reports the active frame (`frame_is_identity`,
`frame_origin` in metres, `frame_rotate_euler_deg` in degrees) — the product of
all entered groups' frames, so nesting composes recursively. Transforming a group
moves/rotates every (recursive) member together and updates the group's frame,
so the assembly stays editable in its own rectified space afterward. Frames are
identity-default: plain groups and all non-grouped authoring are unaffected.

`instantiate_recipe` and `promote_refinement { recipe_id }` **execute**
registered recipes whose body is an `AuthoringScript`: the script replays
through the normal command pipeline (undoable), and the response carries the
created element ids, the number of steps run, the recipe id/revision used, and
any validation findings. Recipes whose `NativeFnRef` body does not resolve
return a structured not-executable error instead of silently recording a bare
state change. Trust the `executable` / `execution_path` fields on
`select_recipe` / `list_recipe_families` responses — they are computed from the
actual body type.

When the recipe body executes but the post-execution promotion gate blocks on
unsatisfied obligations, both tools return **partial success**, not an error:
the created geometry persists, so the response carries `created_element_ids`,
the unchanged refinement `state`, and a `promotion_blocked` object
(`unsatisfied_obligations` + `message`). Do not retry the call — that
duplicates geometry. Resolve each listed obligation with `resolve_obligation`
on `promotion_blocked.obligation_element_id` (the aggregate group after
instantiation), then call `promote_refinement` on that element. A blocked
`promote_refinement` with no recipe side effects (no script ran, nothing
created) still returns a plain error. Hard execution or placement failures
roll back the instantiation. Successful `instantiate_recipe` calls create one
history item, including placement, group metadata and `ViaRecipe` provenance
on the locator, generated members and group. One undo removes the complete
result; redo restores the same IDs and captured metadata without rerunning the
recipe. A failed attempt preserves prior history, its redo branch and the
next element ID.

Later `promote_refinement` calls also group command-backed recipe effects,
root refinement metadata and resolved setting-out reservations into one history
item. Undo/redo replays captured changes; a hard execution failure rolls them
back and preserves prior history and the ID allocator. Native capability
generators must enqueue every authored member, Definition, relation and assembly
change through commands; `commands::flush_queued_commands` provides synchronous
visibility through the normal admission/history pipeline. Direct writes to
arbitrary resources or unrelated entities are not made transactional by this
wrapper. The root's existing refinement metadata is captured explicitly.
Declared native recipe refinement limits are enforced before generation.

Saved projects retain obligations, claim grounding and refinement-branch
metadata as generic semantic sidecars, including on groups and relations.
Members of a parametric instance created from an installed shared-knowledge
type are grounded `ReleasedKnowledge {asset_id, asset_kind, content_hash}` on
their `parametric_source` claim. The revision is pinned with the instance's
definition (`parametric.inspect` returns it as `knowledge_revision`), so driver
edits, undo/redo, save/reload and later releases keep pointing at the revision
that actually produced the geometry. Compiled or private types keep their
previous heuristic grounding.
JSON numeric controls use the dependency's `float_roundtrip` parser feature so
save/reload does not alter their values or fingerprint inputs. Older files
without these sidecars remain readable; missing historical decisions are not
invented during load.

Session recipe drafts are still **not executable by `instantiate_recipe`**.
Installed drafts can be appended to `list_recipe_families` and `select_recipe`
when the caller opts in, but `select_recipe` marks them `executable: false`
unless they carry an evidence-backed `geometry_emission` runtime claim and a
`draft_script.parametric_create` replay payload. Executable learned assets are
materialized with `materialize_learned_asset`; consultable-only drafts and
corpus-gap records do not close an authoring gap.

Agent-acquired knowledge is durable at write time: recipe drafts,
assembly-pattern drafts, and corpus gaps flush to
`<knowledge_dir>/session/<instance_id>/` on every save/status change (atomic
writes; I/O failure logs a warning and never fails the authoring call) and are
recovered into the live registries on the next startup of the same instance.

Region-specific learned knowledge is keyed by scope, not by global defaults.
`discover_curated_paths` and `select_recipe` accept `jurisdiction`, `region`,
or `locale` in their context object. Generic assets remain visible in every
scope; jurisdiction-scoped learned recipes, recipe drafts, assembly-pattern
drafts, and curated manifests are returned only when the requested scope
matches. With no requested scope, discovery stays region-neutral and compact,
so an agent must infer or ask for the project/request region before pulling
regional construction knowledge.

## Lighting And Viewport Lookdev

The renderer and lighting surfaces are intentionally agent-facing:

- renderer tuning lives in `get_render_settings` and `set_render_settings`
- named camera states live in `view_list`, `view_save`, `view_restore`,
  `view_update`, and `view_delete`
- ambient scene lighting lives in `get_lighting_scene` and `set_ambient_light`
- authored lights live in `list_lights`, `create_light`, `update_light`, and
  `delete_light`
- the startup/default daylight setup is recoverable through
  `restore_default_light_rig`

`view_update` overlays only explicitly supplied camera fields onto the saved
view. A description-only update preserves its camera even when the live camera
has moved. Invalid projection values and conflicting renames leave the view
unchanged. `view_save` continues to use the live camera for omitted fields.

Active clipping planes cut crossing StandardMaterial geometry in color and
shadow/depth passes on native, WebGPU and WebGL2. The live renderer supports up
to eight planes; exceeding that capacity reports an error and hides geometry
rather than rendering an incomplete subset. Opaque cut faces use a transient,
batched cache rebuilt on relevant geometry, visibility or material changes.
Cap construction schedules at most 32,768 source-triangle/plane pairs per update;
a single mesh exceeding that limit skips live caps with a warning while retaining
GPU clipping and offline section export. These render caches are not authored
project entities. Drawing-owned dimensions appear in their active Draft rather
than accumulating all drawing views in ordinary 3D.

Lighting is treated as authored scene state rather than a private startup
fixture. That means:

- agents can inspect and modify the active lighting contract directly
- user-created light rigs persist with the project
- the same concepts work in desktop and browser-hosted deployments

Renderer control also now supports drawing-style viewport composition:

- orthographic views can be saved/restored as named views
- direct live camera control is also available through `get_camera` and
  `set_camera`
- white-paper presentation can be produced through `background_rgb`,
  `grid_enabled`, and `paper_fill_enabled`
- hidden-line-friendly export can be approximated with
  `visible_edge_overlay_enabled`
- drawing exports can be written directly as `png`, `pdf`, or `svg` through
  `export_drawing`; `take_screenshot` now accepts the same output formats when
  a path extension requests them, and can include app chrome/panels with
  `include_ui: true`
- the same viewpoint and drawing toggles are also reachable through
  `invoke_command` and discoverable through `list_commands` / `list_toolbars`
  using the `view.*` command family (`view.front`, `view.back`, `view.top`,
  `view.bottom`, `view.left`, `view.right`, `view.isometric`,
  `view.projection_perspective`, `view.projection_orthographic`,
  `view.apply_paper_preset`, `view.toggle_grid`, `view.toggle_outline`,
  `view.toggle_wireframe`, and `view.toggle_compass` — the latter shows or
  hides the corner compass rose, which is drawn in world orientation so it
  indicates geographic north (site `north_axis_deg` convention) even when
  the camera is tilted)

## Example: Box, Corner Dimension, Camera, Screenshot

For the basic interactive workflow an agent should be able to:

1. Create a box with `create_box`.
2. Discover its stable corner handles with `list_handles`.
3. Dimension between two corners with `place_dimension_between_handles`.
4. Reposition the live camera with `set_camera`.
5. Capture the viewport with `take_screenshot`, or pass `include_ui: true` when
   validating egui panels and other app chrome.

Example requests:

```json
{
  "center": [0.0, 1.0, 0.0],
  "size": [4.0, 2.0, 1.0]
}
```

`list_handles` on the created box will return entries such as `corner_0`,
`corner_1`, `corner_2`, and so on.

```json
{
  "start_element_id": 12,
  "start_handle_id": "corner_0",
  "end_element_id": 12,
  "end_handle_id": "corner_3",
  "offset": 0.5,
  "extension": 0.25
}
```

```json
{
  "focus": [0.0, 1.0, 0.0],
  "projection": "orthographic",
  "orthographic_scale": 3.0,
  "yaw": 0.75,
  "pitch": -0.4
}
```

```json
{
  "path": "/tmp/talos3d-box-dimension.png"
}
```

Light creation/update currently supports:

- `kind`: `directional`, `point`, or `spot`
- `name`
- `enabled`
- `color`
- `intensity`
- `position`
- `yaw_deg` and `pitch_deg`
- `shadows_enabled`
- `range` and `radius`
- `inner_angle_deg` and `outer_angle_deg` for spot lights

Example spot light creation:

```json
{
  "kind": "spot",
  "name": "Accent Rim",
  "position": [-3.0, 4.5, 3.5],
  "yaw_deg": 45.0,
  "pitch_deg": -32.0,
  "color": [0.72, 0.82, 1.0],
  "intensity": 3600.0,
  "range": 18.0,
  "inner_angle_deg": 12.0,
  "outer_angle_deg": 24.0,
  "shadows_enabled": true
}
```

Semantic assemblies are authored records, distinct from editing groups. Each
assembly created through the model API is paired with one geometry-bearing
physical group by the internal `core.physical_representation` relation. The
semantic side remains authoritative for typed member roles and validation; the
physical side is authoritative for scene-tree containment, outliner rows,
selection, bounds, and transforms. Parent assemblies therefore retain semantic
assembly ids in their typed membership while their physical groups contain the
paired child groups. Existing project files with the older duplicated/DAG
membership shape are reconciled to this tree when loaded.

For bottom-up modelling, prefer the selection-driven flow over constructing a
raw `create_assembly` payload by hand:

1. Select authored primitives or a group.
2. Call `preview_semantic_assembly_from_selection` with optional `query` text
   such as `"wall"`. The response expands selected groups to leaf members,
   ranks registered assembly types, and returns valid member-role choices for
   the chosen assembly type.
3. Call `create_semantic_assembly_from_selection` with explicit
   `assembly_type` and `member_role`. The tool creates the semantic assembly,
   creates/selects a paired physical group, nests any existing physical
   subgroups without duplicating their leaves, records bottom-up-selection
   metadata, and may annotate member
   `SemanticIntent.parameters.component_role` for later queries.

This is the programmatic equivalent of the UI command **Create Semantic
Assembly**: choose a semantic assembly from a searchable list, then choose what
component role the selected geometry represents inside that assembly.

## Example: Fillet Via MCP

Create a box, then add a fillet feature that references it:

```json
{
  "type": "fillet",
  "source": 12,
  "radius": 0.15,
  "segments": 4
}
```

Later, adjust the feature with `set_property`:

```json
{
  "element_id": 13,
  "property_name": "radius",
  "value": 0.2
}
```

This keeps the feature AI-readable as authored intent instead of collapsing the
operation into an opaque mesh edit.

## Design Contract

The MCP surface follows these rules:

- authored data stays primary
- writes go through commands and history
- entity semantics should be legible without reverse-engineering triangle data
- capability-specific commands and metadata should be discoverable

This is what allows Talos3D to be AI-first without relying on private editor
hooks.

The embedded Assistant chat lane follows the same rule. It does not receive a
private bypass API. Instead it uses the MCP endpoint through a generic
`mcp_list_tools` / `mcp_call_tool` bridge, which keeps in-editor automation
aligned with external agents.

## For Capability Authors

Capability packs should contribute enough metadata that MCP clients can:

- discover commands
- inspect authored state
- understand capability-specific semantics
- invoke operations through the public command surface

If a capability only works through UI-specific logic and cannot be understood
through MCP, it is not aligned with the platform direction.

### Editing imported mesh positions

`set_entity_property` / `set_property` accepts `vertices` for `triangle_mesh`
entities. Supply the complete array of finite `[x,y,z]` positions with the
existing vertex count. This changes positions through the shared undo/history
command while preserving entity id, faces, name, layer, materials and group
membership; derived normals are regenerated. It does not infer wall/window
semantics, change topology, or establish a refinement claim. Read the current
snapshot first and verify unchanged source geometry before applying a prepared
edit. Use native hosted/parametric edits for semantic architectural entities.

## Shared occurrence control planning

Occurrence control edits from the inspector and `occurrence.update_overrides`
run the same `core.occurrence_parameters` planning stage. Capability-owned
`EditPlanModifiers` can add dependent authored snapshots before immutable
capture; their originals become part of the same undo unit. A capability can
set `PlanContext.refusals` to reject a candidate before mutation. Informational
findings remain distinct from refusals. This stage is shared by native and
browser transports and contains no domain-specific hosting rules.

## Procedural session freshness and retries

`procedural_session.create` captures a transient document identity and monotonic
model revision in `snapshot.base_model_revision`, plus a `commit_id`. Include
that identity in `procedural_session.commit`. Older clients may omit it; omission
uses the prepared identity and does not request another execution.

An accepted edit, undo, redo, new document, or project load invalidates an
uncommitted proposal. Commit refuses before mutation when its captured revision
is stale. Create a new session from the current model and reevaluate the steps.
Changing a document back to its previous shape does not make an old proposal
current again.

Each session has one successful execution. Retrying with the same options
returns the original receipt, including its `commit_id`, without replay—even
after undo or document replacement. The receipt describes the original execution,
not the current existence of its output entities. Different commit options or
another identity are refused after success; further evaluation is also refused.
For a deliberate rerun, create a new session. Sessions and receipts are transient
and are not restored by loading a project or restarting the app.

### Procedural commit transaction and validation

The live session executor applies supported commands provisionally, checks real
postconditions and current whole-document validators/obligations, then accepts
one history action. A late dispatch error, unmet postcondition, policy refusal,
or failed inline export rolls back admitted commands and preserves the prior
undo/redo history, save point, and pending user work. A successful compound
commit has one undo/redo unit. Rollback advances the revision fence; rebuild a
failed proposal from the current document before retrying it.

The audited set is `create_box`, `create_entity`, `definition.create`,
`definition.instantiate`, `occurrence.place`, `set_property`, `model_summary`,
and `run_validation_v2`. `ProjectRoot` edits apply to new content; `set_property`
cannot modify a pre-existing element through that scope. Refinement scopes,
organization-library writes, nested session instructions, and `parametric.create`
currently return `unsupported_transaction` before any step executes. Their
native APIs remain available; they need an audited command transaction before
being admitted to a procedural commit. Pending user commands also refuse commit
so they cannot be swept into a procedure's rollback or undo group.

Dry-run responses explicitly say `structural_projection_only`. Their stub IDs,
findings, and bindings are descriptor projections, not a live preview or proof
of geometric feasibility. The commit receipt identifies `live_model` validation,
its registered constraint IDs and whole-document scope. No findings does not
mean unregistered constraints passed or that rendered geometry was reviewed.

`require_clean` rejects live findings and unresolved/deferred obligations.
`accept_with_waivers` requires exactly identified current findings and non-empty
rationales; it cannot silently waive outstanding obligations. `accept_partial`
reports current findings and carries unresolved obligations explicitly. `options.postconditions` supplies additional commit promises and is included
in the retry identity and accepted script export. Relation
postconditions inspect real endpoints; claim grounding must match on an
unambiguous target; obligation satisfaction must refer to the actual output
entity of the specified step. Missing or ambiguous evidence fails closed.

An installed recipe replayed by `instantiate_recipe` or `promote_refinement`
uses `obligation_satisfied` as a declaration instead: once the step's
`element_id` binding names a live element other than the refinement root, the
promotion records that obligation as `SatisfiedBy` that element, exactly like
the satisfaction links a registered native `generate` function returns.
Obligations a recipe does not declare stay unresolved and block promotion.
A postcondition that depends on a step its precondition skipped asserts nothing,
so a recipe with optional steps (for example an optional host layer) can declare
satisfiers for those steps conditionally.
The reserved parameter `target_element_id` names the refinement root a recipe
runs for; it is supplied after parameter validation and must not be declared.
A recipe can relate that root to existing elements (for example `bears_on` a
foundation passed as a parameter) through `create_assembly`'s `relations`.
When `instantiate_recipe` moves the root's semantics onto its group, relations
on the root move with them in the same undoable transaction.
`install_knowledge_asset` for a recipe returns
`execution.obligation_coverage.by_state`: for each supported state, the
obligations in force on the target class (class minimum plus the recipe's own
specializations), the ones the recipe leaves undeclared, and `covered`. When
several variants are available, prefer one that covers the requested state.

## Design explanation

`explain_design { element_id }` returns the same read projection shown in the
property inspector's **Design explanation** section: recorded creation and
assembly context, Definition controls and hosting, direct dependencies, grounding
and source references, unresolved decisions/obligations, and last-sweep validator
coverage. It includes the document/model revision and explicit omission counts.

The projection is transient. Missing direct provenance is reported as missing,
not inferred to be Freeform; assembly membership is context, not inherited proof.
A source reference can be present, missing, or unresolved by this projection.
Presence does not establish applicability. Validation is a recorded sweep, not a
fresh run or an assertion that absent findings prove completeness. Dependencies
include recorded inactive alternatives and do not replace an exact edit plan.

Limits are 24 rows per section, 512 characters per text field, 2 KiB per structured
row detail, and a 48 KiB retained-row budget (complete responses below 64 KiB).
Use the named detail tools for omitted content. `definition.explain`,
`occurrence.resolve`, and `lookup_source_passage` are available in inspection
alongside `explain_design`; these are read-only operations.

The inspector refreshes on selection, revision, Definition registry, relevant
source-component or dependency-graph changes. It clears while a transform is
active and offers an explicit Refresh action for a new validation observation.
No dependency scan is performed per frame for an unchanged selection.

`get_authoring_provenance` likewise returns `mode: "Unrecorded"` when no direct
component exists. Explicit Freeform records remain Freeform. Elevation-intent
declaration and binding are editing operations and are not in inspection.
Entities generated by an installed corpus recipe or parametric type also carry
`knowledge_revision` (`asset_id`, `asset_kind`, `content_hash`): the exact
governed revision that produced them. It is absent for compiled-in or
hand-authored content, and persists with the document and through undo.
`get_entities_details` reports the same `knowledge_revision` in each entity's
`semantic` block, plus `assembly_memberships` (`assembly_id`, `assembly_type`,
`role`): the role a member plays lives on its assembly, so it is listed on the
member too.

The projection includes the coarse `SemanticIntent` brief, actual
`SettingOutContract`, recorded refinement lineage, hosted opening/fill links,
and enclosing aggregate context. Parent unresolved decisions are linked as
context, without inventing local obligations or inheriting claim grounding.
A recorded relationship is not proof that every edit propagates through it.

### Native refinement continuation

Refinement branch basis v2 retains the actual dimensional contract and
fingerprints native authored inputs reached through membership, factory-declared
inputs, participating semantic relations and core hosting contracts. Definition
changes, host/opening edits and reservation changes invalidate old content even
when no anchor revision exists. This is a one-shot read of existing authorities,
not a new source graph. Legacy v1 bases load but require regeneration before
silent reactivation. Parameter-only three-way rebase cannot certify changed
native geometry or migrate a legacy basis. Unchanged native input preserves the
existing park/reactivate path; persisted undo history is still not promised.

### Explicit project reload

`load_project` always reads the requested file and replaces document state, even
when it is the current path and the dirty flag is false. This discards unsaved
state and invalidates old document revision tokens and transient parametric
instances. A missing or invalid file reports an error before replacing the scene.
Use `get_instance_info` to inspect the current document without reloading it.

### Native drag evidence

`ux_drag { start, end, steps, trace: true }` opts into a bounded input trace.
`ux_observe.drag_trace` retains the most recent traced gesture (at most 128
rows; a drag admits at most 123 input steps). Each row identifies the captured
native candidate, affected IDs, model revision, and preview refusal if any.
The release row independently compares the committed authored snapshots with
the exact candidate retained before release and requires one revision advance.
Untraced gestures incur no snapshot-comparison or trace-row work.

Timing begins when the harness injects an input edge into Bevy, excluding MCP
transport/queue latency. `main_frame_ms` ends after the main schedule;
`release_to_commit_ms` is emitted only for an exact successful commit.
`present_ms` ends after Bevy submits the same extracted frame's primary-window
swapchain for presentation. It does not measure physical display scanout. A
missing acquired/presented surface leaves this field null; headless CPU work
must never be counted as a rendered-frame pass. The hook uses Bevy's render
schedule directly, without a renderer fork or synchronous GPU readback.

Input injection precedes cursor projection, snapping, and modal preview/confirm
consumers. Use rendered inspection alongside traces: a submitted frame proves
neither geometric correctness nor that an intended grip was selected. A release
without a captured candidate has no commit verdict and cannot pass the gesture
gate. Exported viewport images intentionally suppress manipulator overlays;
`include_ui: true` requires a capturable native window.

### Captured semantic edits

`list_edit_requests` advertises `core.semantic` alongside `core.transform`.
Its live schema accepts `AssignConcept`, `RemoveConcept`, `PublishAnchors` and
`Bind` intents (externally tagged JSON variants). An anchor target contains
`publisher`, `kind` and `role`. Preview with `preview_edit_plan`, inspect the
captured `semantic_changes` and `semantic_refusals`, and apply only the returned
`plan_id`. Refusals include the proposition, observed host, repair, contrasts
and evidence; compatible current anchors are named when available.

The existing AuthoredEditPlan captures before/after views of ConceptAssignment,
PublishedAnchors and SemanticBindings. Apply, undo and redo restore those exact
components. Both revision checks and semantic before-state checks fence stale
proposals, including changes made by legacy metadata writers. Existing native
semantic sidecars persist this state; no additional durable graph is introduced.
The compatibility tools `assign_concept` and `publish_anchors` use this same
captured command/history path.

`resolve_domain_term` returns publication contracts and current required-anchor
candidates. `get_entity_details` and the shared design explanation expose the
recorded meaning and bindings. Publication roles must satisfy the installed
contract. Reidentifying a concept validates retained bindings and publications;
explicit removal records a downgrade and clears its own semantic components.
Bare-entity relations remain the responsibility of their relation planners.

Declared anchor identity does **not** prove resolved geometry, automatic
placement/reseating, engineering validity or parametric driver persistence.
Geometry edits still use the appropriate shared edit request or curated
materializer. This bounded semantic request has no dedicated native drag UI;
the wider interactive anchor-binding and regeneration acceptance remains open.

### Versioned semantic references (ADR-068 §4)

A `SemanticReference` is `{authority, code, version}`: an opaque vocabulary
namespace, a stable concept/property identifier or URI, and the exact release
it was taken from. References are non-authoritative, many-to-many and never
change a type hierarchy or gate evaluation. Holders: entities (the
`SemanticReferences` component, persisted in the semantic sidecar), Definitions
(`semantic_references`, part of the canonical semantic digest), parameter
descriptors (`metadata.semantic_references`) and property descriptors. Sets are
normalized (sorted, de-duplicated), so persistence and digests do not depend on
insertion order; a Definition with no references keeps its previous wire form
and digest.

* `set_semantic_references` replaces (default), adds or removes references on
  an entity (`core.semantic` `SetSemanticReferences` intent: one undoable
  edit plan, no semantic graph required), a Definition, or one parameter
  (`definition_id` + `parameter_name`; the Definition update path). A
  vocabulary version change is always this explicit edit.
* `get_semantic_references` reads one holder, or finds every holder of an
  exact reference. Each reference carries the explanation an installed
  `SemanticVocabularyProvider` gives from pinned offline content, or why it
  degraded: `no_provider`, `missing_snapshot`, `stale_version`,
  `unknown_concept`. Degradation never affects evaluation.
* `inspect_semantic_vocabularies` reports provider provenance (versions,
  digests, counts).

Core ships no dictionary. Domain packs install providers whose content is
delivered as governed data.

### Native occurrence controls and polygon bodies

`list_edit_requests` exposes `core.occurrence_parameters` when model-api planners
are installed. Supply an occurrence `element_id` and an `overrides` object to
`preview_edit_plan`; inspect and apply the returned plan ID. The property
inspector's **Edit occurrence controls** editor uses this same request. It
validates the proposed value without changing the live geometry, then commits
through captured history. A model change while typing requires reopening the
control from the current value. Compatibility `occurrence.update_overrides`
and occurrence `set_property` calls use the same planner and guards.

Full body evaluation precedes edits, including child expressions and dependent
opening snapshots. Unknown/locked controls, invalid profiles and stale plans
are refusals. Native save/reload preserves Definition bodies and occurrence
overrides; it does not reconstruct missing controls from old frozen geometry.
`occurrence.explain` reports `evaluation_error` for unresolved saved bodies.

The canonical body additionally supports `PolygonExtrusion`: 3–256 local X/Z
vertices expressed as `BodyExpr`, an extrusion height along local Y, and an
explicit length `coordinate_unit`. Dimensional expressions must match that
unit; literals use it. Coordinates convert to world metres at evaluation.
Non-finite, degenerate and self-intersecting profiles are refused. Compound
`TransformBinding.translation_unit` similarly makes the translation boundary
explicit; omitted units retain the legacy world-metre convention.

`modeling::parametric_definition::translate_representation` provides a bounded
translation of curated emitting representations into a root Definition and
internal child Definitions. It preserves source member annotations as opaque
child metadata, typed driver defaults and lock policy, expression dependencies,
placements and stable occurrence/slot identities. Domain validation and semantic
projection remain the domain pack's responsibility. This is a draft native body,
not a released package, inferred reverse engineering, or a serialized parallel
parametric instance store.

Domain capabilities can register bounded, read-only `DesignExplanationProviders`
to project source context, evidence and unresolved limits from their existing
registries. These notes feed the same inspector/MCP explanation; they do not
promote instance refinement, manufacture obligations, or persist another graph.

### Retained foreign inputs and native interpretation

`list_edit_requests` exposes two bounded, provider-independent requests:

- `core.foreign_reference`: exact input bytes (1..65536), source name, format and
  release, producer/version, license/provenance, and explicit length unit,
  right-handed Y-up or Z-up frame, world translation in metres and unit quaternion.
  The OBJ adapter proposes reference meshes with typed degradation records. It
  reports loss of editable history, native semantics, materials/UV and precision;
  unsupported records and fan triangulation are explicit. Unsupported formats or
  adapter failures propose source-only retention without partial geometry.
- `core.foreign_native_mapping`: one unconnected reference element, an already
  registered native Definition, explicit overrides and world placement, rationale
  and unresolved assumptions. Acceptance replaces only that part with a native
  occurrence. It retains the original source and other parts. This is a new native
  interpretation; it does not recover foreign intent or establish refinement.
  Connected/claimed/linked references require a future capability-owned
  migration and are refused by this bounded path. Native snapshots preserve the
  reference layer and material assignment through replacement, controls and reload.

Both requests use `preview_edit_plan`, `inspect_edit_plan` and `apply_edit_plan`.
Discarding a preview leaves the document unchanged. Apply is atomic with source
retention, is history-backed, and rejects stale or consumed plans. Undo restores
references and removes sources created by the undone import; redo restores the
captured content. Sources already present are immutable, and conflicting provenance
for the same bytes is refused rather than overwritten.

`get_foreign_sources` lists manifests and adapter assessments. For exact retained
input, provide one `digest` with `include_bytes:true`. Source bytes are BLAKE3
addressed project assets (128 artifacts / 4 MiB total), persisted in `.talos3d`;
no original file or provider is needed after reload. Digests and source links are
validated before replacing the open document. This slice does not implement a
foreign component lifecycle, general vendor/IFC adapters or released Definition
package identity. `explain_design` and the inspector expose the same source links,
interpretation rationale and uncertainty.

Linked-model import of a project containing retained foreign sources is explicitly
gated until the linked asset migration exists. Open that project normally to
preserve its context. Subset export includes referenced artifacts; it omits
unrelated project inputs. Plans that reuse an existing source capture an unchanged
before/after resource condition, so legacy writers cannot silently change their
source context between preview and apply.

### Selecting compound occurrence members

Double-click a compound occurrence to enter it, then click a constituent member.
The Outliner also selects each member directly and names it from its controlling
Definition. Escape leaves the occurrence and restores its containing group
context. Generated members retain stable owner/slot identity through regeneration;
they do not become independently persisted primitives. Their property inspector
routes changes to the controlling Definition, and the GPU selection overlay
highlights only the selected member.


## Occurrence material overrides

Typed material assignment on a reusable occurrence is authored state: the
`OccurrenceIdentity.material_override` binding retains both MaterialSpec and
render references across save/reload, transforms and snapshot history. UI
selection commands, MCP material assignment and texture mapping edits use the
same setter. The rendered root resolves the occurrence override before its
effective Definition material. Clearing an occurrence assignment removes its
override and restores the inherited Definition material; it does not erase the
family default. Older occurrences without an override continue to inherit.

For material-bearing model work, verify `get_material_assignment` after saving
and reopening, including individual overrides that differ from family defaults.
A successful assignment response or a matching wood colour alone is insufficient
evidence that a structural grade has been preserved.

### Physical controls and authored layer persistence

Occurrence parameter edits through MCP and the inspector evaluate the complete
body before committing. A changed parameter marked `geometry_affecting` is
refused if the physical body is unchanged in that state. This catches compound
Definitions that advertise dimensions but bind child geometry to literals.
Connect the parameter to body expressions, or explicitly mark metadata-only
parameters with `geometry_affecting: false`. The refusal occurs before dependent
opening or history changes; it does not silently scale a frozen product.

Generic primitive snapshots now retain their optional layer name through native
project capture, reload and edits. Legacy records without a layer remain valid;
an assignment absent from an older saved file cannot be reconstructed from it.

Rectangular cuts on metric planar host charts apply `Uniform` clearance to each
edge of the profile. Cut validation, reported world profile and generated reveal
vertices use the same expanded geometry. Invalid distances, unsupported profile
shapes and non-metric chart types are refused instead of treating the allowance
as decorative metadata.

On browser WebGL2, viewport-only captures crop the presented window framebuffer
using the viewport bounds. This avoids the secondary render target returning a
black image while the actual canvas is visible. The evidence-quality check stays
enabled.

`definition.create` and `definition.update` accept `material_assignment` using
the same typed assignment, material-id string or null accepted by other material
edits. Invalid references are refused before history changes; an explicit
assignment is retained in the Definition.

`procedural_session.create` returns `registered_step_tools`. This is the admitted
step surface, which is smaller than the full MCP tool list. An advertised tool
such as `instantiate_recipe` can be called directly even when it has no
procedural-session descriptor; unsupported batching is now reported with that
next action instead of an unexplained registry error.

Browser drawing exports use the same paper-mm sheet writers as native exports.
`export_drawing` and `export_drafting_sheet` return `transport: "browser_memory"`,
`mime_type` and `data_base64` in the browser; native callers retain `path`.
Decode the returned bytes to obtain the PDF/SVG/DXF/PNG. The view must be
orthographic. Browser menu export downloads the generated file without a native
filesystem or save dialog. PDF menu export retains the Drafting-mode requirement.

Native drawing exports (`export_drawing`, `export_drafting_sheet`, and the
`core.export_drawing_*` commands) return a receipt beside `path`: `bytes`, a
`digest` (`blake3:<hex>` of the bytes written) and a `summary` computed from the
generated output: `projection` (projected line count, text count, annotation
counts by authored kind, model-member count), `draft_member_counts` (the same
vocabulary as `drafting.inspect_drafts` `member_counts`), `layers`, `sheet_mm`,
`scale_denominator`, and `output` (counts parsed back out of the file itself).
`inspect_drawing_export {path}` returns the same receipt and whether the file on
disk still matches it. It is read-only and only answers for files this session
exported (a bounded registry); any other path is refused and file contents are
never returned. Summaries are computed once per export, not per frame.

Two exports, two page sizes. `export_drawing` (and `core.export_drawing_*`) is the
view export: the page is the drawn content plus margin. `export_drafting_sheet`
is the paper export: with an active Draft the page is that Draft's paper size
with the content centred at the Draft's scale; with no Draft it falls back to
content plus margin. `summary.page` in every receipt reports `extent`
(`view_content` / `draft_paper`), `draft_paper_mm`, `content_mm`,
`content_fits_paper` and a plain `note`; `sheet_mm` is the size actually written.

Drafting annotations are edited in place through `set_property` (one undo step,
persisted): line `a`, `b`; rectangle `center`, `size`, `rotation_rad`; circle
`center`, `radius`; text `anchor`, `content`, `rotation_rad`; polyline `points`,
`closed`; all kinds also `layer`, `style`, `visible`. `get_entity_details` lists
the same fields. Captured edit plans carry a human history label from their
intent and the entities touched ("Move circle", "Set circle radius").
`ux_observe`, `list_entities`, `get_entity_details`, the viewport and the status
bar resolve labels through one resolver (`semantic.parameters.label` first).
`drafting.toggle` settles the paper-fill surface overrides before it reports, so
`drafting.inspect` straight after entry or exit is already consistent. Entering
Drafting before any Draft exists sets the drawing plane to the default plan plane
so the reported authoring frame matches the top-down view.

`core.undo` and `core.redo` return `action`, `changed`, the `label` of the
command undone or redone, the new `model_revision`, `undo_available` /
`redo_available` and `next_undo_label` / `next_redo_label`. A Draft's `plane.normal` is the camera view direction (away
from the viewer); inspect output adds `plane_view` with `toward_viewer`.
`semantic.parameters.label` on an entity is the label shown by `list_entities`,
`get_entity_details`, group listings and the outliner. The core guidance card
`dkg.drafting.workspace` documents the Drafting workflow.

Section visibility culls only meshes whose transformed Bevy bounds lie entirely
on the hidden side. Crossing meshes remain available to the canonical
DrawingScene section projector. Updating or disabling a section does not unhide
unrelated hidden meshes. Bounds/transform/plane changes invalidate this work;
idle frames do not traverse mesh vertices or rewrite visibility.

Embedded material textures use a repeating sampler so UV scale/offset actually
tiles the image instead of stretching the last texel across the surface.

## Shared cloud agent skills

The stable onboarding path is `get_instance_info`, `negotiate_agent_session`
(with the task), `get_authoring_guidance`, `get_capability_snapshot`, then every
required card and skill. Native transport and browser gateways must advertise
this path in MCP initialization instructions; a client must not need repository
or provider-local skill files to discover it.

Applications supply `AgentCorpusConnection`: a trusted HTTPS service URL and,
for contributions/review, the host's existing account credential. Core supplies
one async client and the same handlers for native and browser. Credentials are
never MCP parameters or results. The reference service reuses authenticated
project accounts, Postgres metadata/audit and immutable R2 bundles.

- `list_agent_skills` / `find_agent_skills`: merge released cloud skills with
  bundled/private procedures. Cloud status is explicit; an outage is not proof
  of freshness. Withdrawn skills suppress stale bundled fallback while online.
- `get_agent_skill`: retrieve the latest released procedure, its immutable
  `corpus_revision`, resource index and epoch. `get_agent_skill_resource` fetches
  a reference/schema/helper source by that exact revision; fetched code is
  never automatically executed.
- `get_agent_corpus_status`: check the live epoch on onboarding, at task
  boundaries, after learning, and before authoring. Re-fetch changed procedures.
  No tool can retroactively update text already in an agent's context. App/tool
  schema changes still require compatible application releases. When the host
  enables the local corpus cache, the result carries `local_cache` (see
  "Local corpus cache" below) and triggers a non-blocking background refresh; the
  other fields still describe the live backend, so an unreachable backend reads
  `available: false` even while the cache serves the last verified snapshot.
- `contribute_agent_skill`: reserved for role-bound harness-curator MCP access.
  It is not advertised to ordinary agents and fails closed on the current
  model-edit transport. Host sign-in and a capability profile do not establish
  curator authority. Report gaps and consume reviewed releases instead.

- `list_agent_skill_contributions`, `get_agent_skill_contribution`,
  `review_agent_skill_contribution`: the authenticated publisher review path.
  Release requires confidentiality, rights and regression review. Released bytes
  are immutable; withdraw/reject are audited transitions, not in-place rewrites.
- `save_agent_skill_draft`: private project data, undoable and persisted in native
  capture/open and private project cloud sync; cannot replace shipped skills or
  grant itself bootstrap authority. New/open documents drop previous private skills.

Keep private site/customer/project facts in private project knowledge. Domain
facts, geometry-producing knowledge and product families belong in existing
recipes, Definitions, catalogs, source passages and validators; skills explain
how to use those assets and do not create a competing geometry or rule engine.

### Governed curation release reconciliation

Hosts may explicitly insert `plugins::curation::CurationConnection` with a
curation service base URL and operator-trusted public signing keys. It is disabled
by default and is separate from the skill corpus URL. The public release feed
receives no user account credential, private incident ID or project data.

`get_agent_curation_status` is available in every capability profile. It fetches
`<base_url>/releases`, verifies the signed `talos3d.curation-release.v1` manifest,
and reports its sequence, bounded artifact notices, required-tool compatibility
and freshness. Optional `observation` fields (`gap_kind`, `element_class`,
`path_kind`, `target_state`, `capability_id`, `contract_revision`) match remedies
locally. All declared remedy constraints must be present in the observation.
The full feed has at most 1,000 entries, including withdrawn revisions alongside
at most one active revision per artifact. A response includes at most 16 notices
within a 16 KiB notice budget and explicitly reports truncation; applicability
summaries include at most four remedy keys. Narrow by public `artifact_id` or
observation when needed. Matching uses every declared key before summarization.

Negotiation and `get_agent_corpus_status` also reconcile this feed. The next
`get_agent_guidance_state` response includes retained curation status without
performing network work. A new sequence does not invalidate every edit plan,
acknowledge a repair, wake the agent or change authored geometry. Re-fetch relevant
artifacts and re-plan recorded intent at a safe boundary. An absent required tool
remains an app-update prerequisite.

Known withdrawn revisions and legacy skill-index withdrawals suppress stale
bundled fallback even during an outage and across MCP sessions in the same app.
A newer release does not erase older withdrawal tombstones. Rollbacks and
conflicting same-sequence manifests are refused. Without an explicit host cache,
retention is application lifetime. An offline app reports freshness as unverified.
The bounded cache fails closed for fallback if withdrawal capacity is exhausted.

Native hosts can start `CurationSubscriber::start(connection, store, cache_path)`
with the same `CurationReleaseStore` installed in the app. It creates a dedicated
background runtime, connects to `<base_url>/events`, consumes public numeric
`release_sequence` SSE hints, and fetches/verifies the complete signed manifest.
The stream connects before reconciliation, and reconnect reconciles even if
hints were missed. Frames are bounded to 4 KiB; duplicate hints are coalesced;
reconnect backoff is bounded at 15 seconds. No network or cache I/O runs on the
UI thread. Keep the returned resource alive; drop/`stop` cancels, and explicit
`shutdown` also joins the background thread during host shutdown.

An optional absolute cache path is chosen by the host, never by an agent tool.
The atomically replaced file contains source-bound signed public envelopes, no
account credential or project state. Restore re-verifies every envelope against
the current trusted keys before applying any state. It retains older signed
withdrawal evidence if a newer feed omits it, bounded to 64 envelopes and 8 MiB.
Restored freshness remains unverified until a live reconciliation. Status reports
`cached_release_sequence` and cache failures separately from the live sequence;
legacy skill-index-only withdrawals remain application-lifetime unless also
present in the signed curation feed.

Service-to-host delivery is separate from host-to-agent activation:
`service_events_connected` reports the former, while `notifications_available`
remains false for the latter. Feed configuration alone does not enable incident
export, background provider invocation or declare planner dependencies.

#### Captured-plan dependency admission

Trusted host/capability code can install `HarnessPlannerBindings` from
`plugins::authored_edit_plan::dependencies` for an exact planner ID and version.
`CurationReleaseStore::pin_dependency` resolves a specific active verified
artifact revision; bindings never infer dependencies from agent text or adopt
the latest revision automatically. There is no MCP setter for host bindings.

Captured plans retain up to 32 normalized immutable references (authority digest,
namespaced artifact ID and revision) in `context.harness_dependencies`. These
participate in the content fingerprint and appear in preview/inspection.
`captured.harness_dependency_coverage` is `host_declared` or `undeclared`.
Live `harness_dependency_evidence` in inspection reports the last reconciliation
sequence and freshness separately from the immutable digest; it is not a promise
that no newer update exists.
Empty declarations preserve legacy behavior and do not certify that an agent's
reasoning used current guidance. Existing planners require explicit host wiring;
this API is not automatic coverage for all commands, recipes or arbitrary agents.

Admission checks only cached authenticated state at capture, before queue
consumption, at command execution and before redo. A known withdrawn dependency,
changed authority, unknown revision, missing verifier or exhausted safety cache
refuses the edit with a refresh/re-preview instruction. An unrelated release,
or a newer revision without withdrawal, does not invalidate a previously verified
pinned revision. Offline admission uses last-known evidence; it cannot prove that
no newer withdrawal exists. No network, disk access or corpus scan occurs in
the command/input path.
The execution-time preflight is the admission point: a withdrawal observed after
that check applies to subsequent edits/redo and does not retroactively undo the
edit already admitted.

Undo remains available. Refused redo preserves the redo entry and model/history
revision; grouped redo checks all children before applying any. Repeated copies
retain their dependencies, while a legacy property path that would discard
declared dependencies requires an explicit captured plan. A preview's original
`can_commit` result is not a perpetual authorization: application rechecks it.
On refusal, refresh status and obtain a new reviewed preview against current
intent/model state; never replay the failed mutation automatically.

Captured previews and undo/redo history remain transient application state.
Opening/replacing a document invalidates them; they are not saved dependency
certificates or resumable queued mutations. The separate signed host cache
retains withdrawal evidence across restart, and fresh plans must declare their
dependencies again. Persisted project geometry is not automatically re-certified.

### Private harness incident reporting

The report_harness_incident tool is an optional, local-only observation route
available in every profile. It accepts a stable optional event_id, a typed kind,
applicability in the public remedy vocabulary, failure_code and app_revision.
Identifiers are bounded to 160 ASCII letters/digits or ._:-; no free-text prompt,
geometry, customer context or arbitrary evidence payload is accepted. Reuse the
returned event ID when retrying; conflicting content or identity is refused.
The automatic detector failure code is reserved; explicit reports cannot claim
it. Local records retain a host-only detector marker, and legacy unmarked
records cannot pre-seed automatic deduplication. Unmarked legacy records using
the reserved code remain local for host review and are excluded from submission.
This marker is private local
evidence, not a remote cryptographic attestation.

The host can insert curation::reporting::HarnessIncidentPolicy and
HarnessIncidentStore. Export is off by default. Optional pending_path must be
an absolute host-owned private path outside source/project repositories and
exclusive to one live application instance; cross-process locking is not provided. Native
persistence atomically replaces a bounded private file (128 records, 512 KiB).
Without it, retention is application lifetime; browser persistence needs a host
adapter. Completed receipts remain retained for local idempotency; capacity
exhaustion requires explicit host review, never silent loss of pending reports.

The submit_pending_harness_incidents tool is available in curation/full profiles
(next to skill contribution); local reporting is available in every profile.
Submission sends at most eight records only when the host explicitly enabled export. The model cannot change that setting. The
talos3d.curation-observation.v1 payload gets export_authorized:true only at this
boundary; recording a report does not authorize export. The credential comes
from the existing host AgentCorpusConnection, never from an MCP argument.
Credentials can be forwarded only to the same URL origin as that connection.

Pending records are bound to the exact curation source and a SHA-256 credential
fingerprint. The private file stores only the fingerprint, not the bearer;
receipts and errors expose neither. A different account or rotated credential
does not adopt old records. Reports made without an authenticated credential stay
local after later sign-in. These conservative cases require explicit host review;
there is no model-accessible rebind. Offline delivery failures retain stable event
IDs for idempotent retries, including a lost server receipt before local commit.

Automatic capture also covers one narrow, server-proven signal: a card required
by `negotiate_agent_session` no longer resolves when fetched directly or through
`get_agent_guidance_packet`. The current negotiated session must still match
before and after resolution. Unknown caller-supplied ids, unnegotiated clients,
transport failures, successful lookups and concurrent renegotiation do not
produce this signal. A snapshot-only client is not covered by this detector.
This observes a broken continuation contract; it does not establish root cause.
Renegotiate to load the current contract after a capability change.

The observation contains only fixed public failure/applicability identifiers and
the Core package version, not the card id, session id, revision anchor, task,
prompt, guidance body or model content. Automatic signals coalesce into one
retained event per Core package version, contract, service and credential binding,
including after restart/submission. They are evidence of presence, not occurrence
counts or exact-build telemetry; explicit reports keep their event-id semantics.
The existing 128-record/512-KiB limits apply without eviction. Native persistence
runs on a blocking worker, outside both the Bevy/UI and async executor threads;
the failed request awaits it so its local receipt is truthful. Failed persistence
leaves the original guidance error visible and reports capture unavailable.
Healthy reads add only a bounded negotiated-card membership lookup, with no
extra World request, filesystem access, network request or background task.

Capture never exports automatically, starts a curator/provider, or changes the
model. The existing host-authorized submission and durable event service remain
the route to curator activation. An intake receipt proves neither diagnosis nor
remedy acceptance. No provider work or
project mutation starts as a side effect, and production contribution/retention
policies remain separately governed.

### Bounded deformation of measured geometry

`definition.create` / `definition.update` accept `DeformableMesh` in the canonical
body. It contains `mesh` (the unit-typed FrozenMesh shape) and 1–3 `axes`:
`{axis: 0|1|2, parameter, reference_value, stations: [[coordinate, weight], ...]}`.
At a new dimension, each target station is `coordinate + weight *
(parameter-reference_value)`. Between stations, coordinates interpolate linearly.
Equal adjacent weights preserve measured border widths. At the reference value,
the original geometry is reproduced. Stations must cover every vertex and remain
strictly increasing; collapsed, inverted, nonfinite or undeclared dimensions are
rejected before geometry changes. Parameters must be geometry-affecting.

This is a generic editing mechanism; domain capabilities own which controls and
constraints are justified by source evidence. It makes no claim to recover a
manufacturer's parametric design history. Evaluation uses the ordinary shared
occurrence preflight, GPU mesh cache, material/compound, transform and persistence
paths. No import recognition runs in the viewport loop.

### Residual reference gaps after a retry

`report_harness_retry_outcome` accepts optional `residual_knowledge_gaps`, up to
four `{topic, question}` objects using the same 160/2048-byte bounds as knowledge
requests. Report actual remaining reference needs, omitting private project facts.
The host must separately authorize knowledge export; revoking it also prevents
pending residual prose from being delivered. Older identifier-only reports remain
compatible. `succeeded` with residual gaps is rejected.

A `failed` outcome, or an `inconclusive` outcome with explicit residual gaps, can
queue a continuation through the existing intake. An inconclusive outcome alone
does not queue work. Report `failed` when the remedy was used but the requested
result was not achieved (for example a requested refinement state, member set or
constraint is missing); reserve `inconclusive` for retries that could not
determine whether the remedy works. Each outcome uses a fresh UUID `feedback_id`,
and validation errors name every violated field. The host durably retains the continuation receipt under the
feedback id, with the original source/identity binding, so it is available through
`get_harness_incident_status`. The worker reads residuals in private history; it
still needs a fresh evaluation contract and available budget. Nothing grants
release authority or replays a model edit.

Cloud reference discovery ranks exact phrases first and also returns supplements
matching at least half the informative query terms, capped at four required
matches for long questions (at least two for multi-term queries), with simple
inflection normalization. Extra modifiers must not hide a relevant partial reference. Explicit tag filters still apply.
This is bounded lexical retrieval, not proof that a passage answers the whole
question: fetch exact revisions, check their scope and report remaining gaps.
The existing maximum of 16 retrieved bundles per request is unchanged; no search
work runs in the viewport/input loop.

### Inspecting parametric knowledge for migration

`parametric.get_type({"type_id":"<id from parametric.list_types>"})` reads one
registered definition, including expression data, emitting representation and
placement contract, without creating model entities. The response explicitly
requires review and grants no publication authority. Registry membership alone
proves neither source grounding nor privacy/redistribution clearance. Only the
authorized curator may use reviewed candidates in the shared publication flow.
This inspection tool does not implement dynamic publication or installation.

## Isolated candidate observations

`evaluate_knowledge_candidate` accepts an untrusted `parametric_type.v1` asset,
initial driver overrides, placement and an ordered list of driver edits. It
executes the ordinary parametric create/update handlers in a disposable World,
using only public element-class schemas from the product. Its observations use
the existing AABB, overlap and floating checks. Only derived meshes reach a
separate GPU render layer; the response contains the exact candidate hash,
observations and inline PNG. No candidate registry or authored entity enters the
open document, and no file is read or written by this operation.

Observations also include `member_joints`: AABB-overlapping member pairs are
measured with exact convex-hull separating axes, and any pair that
interpenetrates by more than 1 mm is listed under `interpenetrating`. Members
that meet at an angle should be cut or mitred so the list stays empty.

A `parametric_type.v1` payload may declare `driver_bounds`, a per-driver
`{min, max}` applicability range in the driver's unit. Bounds must name declared
drivers and admit the defaults. `parametric.create` and driver edits outside a
range are refused before any geometry is emitted, so a type enforces the
envelope it claims rather than silently emitting unsupported geometry.

Deleting any member of a parametric instance deletes the whole instance as one
undoable step: generated members and the instance record leave and return
together.

One evaluation runs at a time, bounded to 128 members, 16 edits, 100,000 vertices
and a 768-square image. Expression evaluation and mesh preparation run off the
frame thread; rendering uses the existing Bevy mesh and material pipeline.
Temporary render resources are reclaimed after capture, cancellation or timeout.
Unsupported kinds fail explicitly. Neutral inspection materials, approximate
AABBs and a rendered image do not establish source rights, structural design,
hosting, undo/redo, native save/reload, or a successful user retry. Independent
acceptance must test those separately; candidate evaluation never authorizes
publication or installs a released asset.

Select the `curation` profile through `set_session_profile` for candidate and
legacy inspection tools. For legacy inspection without a publication envelope, use the
`runtime_inspection.next_tool` and exact arguments returned by
`get_legacy_knowledge_asset`. `evaluate_legacy_knowledge_asset` rejects stale
snapshot hashes and private assets. It leaves evidence and rights unresolved,
marks the result as inspection-only, and cannot submit or release a candidate.
Do not invent publication metadata merely to inspect geometry.

`list_legacy_knowledge_assets` enumerates every compiled, not yet corpus-installed
entry of the shared registries (including all registry kinds above) as a
migration candidate with `kind`, `portable` and, when an entry cannot travel as
data, a `gap` reason. `get_legacy_knowledge_asset` returns the exact `payload`
that passes `check_knowledge_candidate` for that kind once wrapped in an
envelope. Concept graph records are partitioned into packs: a concept with its
publications and the propositions it is subject of (pack id = concept id), one
pack per anchor kind (`anchor_kind/<id>`), and one pack per record whose
concept is absent. The `coverage` block lists `portable_kinds` from the protocol
table, an empty `inspection_only_kinds`, and the categories that remain
unsupported (`native_recipe_bodies`, `native_generation_prior_closures`,
`native_constraints`). Compiled generation priors are listed with a `gap`
because their closures cannot be exported.

### Parametric document continuity

Authored parametric instances retain a private copy of their portable type
alongside driver overrides, placement and member IDs in the native project.
Opening the project restores editable instances and membership without installing
those definitions into the shared registry or granting them publication trust.
Changes to a shared type do not silently change an existing instance's definition.
Malformed or missing member identities are rejected before replacing the document.
Create, driver edits and driver-mapped transforms prepare the same isolated
before/after command before changing the authored world. The normal command
pipeline records geometry and instance state together for undo/redo. Stable
member identities retain authored presentation and semantic bindings; failed
preparation leaves the document and allocators unchanged. Candidate inspection
uses the same preparation and semantic gate. This does not qualify automatic
reseating of hosted dependents or arbitrary edits/deletions of individual
parametric members; invalid membership is refused before saving or loading.

### App-owned local project saves

`get_instance_info.local_project_storage` describes the app-owned local project
directory. `save_project({})` (and `save_model({})`) saves the current file, or
creates a unique file there when the document has no path. It returns the exact
path to use with `load_project`. An explicit `path` still performs Save As.
Native deployments can set `TALOS3D_PROJECTS_DIR` to an absolute durable directory;
the default is `projects` under the app's document-state directory. Directory
lifetime is deployment-owned: configuring a scratch directory does not make it
durable. Browser shells report that this local directory facility is unavailable.

`take_screenshot({})` likewise uses a unique PNG under the app-owned project
`captures` directory and returns both its path and inline pixels. Explicit
native destinations are checked for write access before GPU capture is queued,
so a sandbox-denied path fails immediately rather than timing out in file polling.

### Host-scoped evaluation knowledge

Native hosts can opt into private staged catalog evaluation through
`TALOS3D_EVALUATION_KNOWLEDGE_CONNECTION`, a bounded JSON configuration with
`base_url`, `bearer_token`, `trusted_public_keys`, and `evaluation_scope`.
The scope contains `manifest_sha256`, `contract_sha256`, `slot_id`, `nonce`,
`arm` (`baseline` or `candidate`), and `native_instance_id`. The host must pin
these from its locked service plan and grant before startup. Only explicit
loopback `/v1/evaluation-stage/<uuid>` URLs, isolated absolute state directories,
and disabled private-project auto-connect are accepted. Invalid configuration
prevents MCP startup. No MCP argument can change this connection.

Typed-knowledge discovery and retrieval use the separate scoped connection;
agent skills retain the normal corpus connection. Signed index scope must match
exactly and declare `released:false`. Normal corpus admission rejects staged
indexes. Scoped delivery initially accepts catalog assets only, and a catalog
query revalidates the grant before using installed data. These assets remain
process-local and are not production releases or accepted evaluation outcomes.

`get_knowledge_runtime_observations` reads a bounded native hash chain of
installation identities and catalog-query request/result hashes. It exposes no
credentials, arm labels, or raw query payloads. Overflow sets `complete:false`;
consumers must reject incomplete evidence. A successful query records its exact
installed revision and returned row count. These observations establish runtime
consumption, not source rights, model correctness, or publication authority.

## Read-only shared knowledge review

Curators and independent reviewers can negotiate `guidance_scope: "knowledge_review"`
with their usual capability profile. This serves a bounded platform metacontract;
knowledge cards, skills, source passages and candidate schemas remain discoverable
through MCP on demand. It does not preload the model-authoring handbook.

The server admits only explicit knowledge-inspection and candidate-check tools in
this scope, plus the two isolated self-tests `evaluate_knowledge_candidate` and
`evaluate_legacy_knowledge_asset`. Those execute in a disposable scratch world and
render on an isolated layer, so a reviewer can see the geometry it is judging
rather than only its numeric expressions; the entities they spawn carry no
`ElementId` and are `PreviewOnly`, so no save, export or selection can reach them.
Running one is a self-test, not independent evaluation, review or release, and it
is not admitted in `knowledge_use`. It rejects model edits, knowledge installation,
draft mutation and unknown tools, even after a profile change. A fresh `authoring`
negotiation restores the complete mandatory authoring bootstrap before edits can
proceed. The separate curator service still controls leases, candidate submission,
independent review and release; runtime review scope grants none of those
authorities. Completing its bootstrap claims no model edit, validation or
successful retry.

`guidance_scope: "knowledge_use"` serves compact onboarding for ordinary agents
consuming shared knowledge. It additionally admits discovery, validated asset
installation, queries and incident/retry reporting. Signature, compatibility,
withdrawal, private-project and export checks still apply. It grants no model-edit
or shared-publication authority, including after a tool-profile switch. A release
must be discovered and actually used before a successful retry can be reported.

`get_knowledge_payload_schema({"kind":"catalog.v1"})` returns the asset envelope
and payload JSON schemas generated from runtime decoder types. Supported kinds are
`catalog.v1`, `recipe.v1`, `parametric_type.v1`, `definition_library.v1` and
`corpus_passage.v1`, including data-driven proactive guidance, plus the registry
kinds `element_class.v1`, `generation_prior.v1`, `assembly_type.v1`,
`relation_type.v1`, `assembly_pattern.v1`, `concept_graph.v1`, `material.v1`,
`constraint_rule.v1`, `setting_out_prior.v1` and `curated_manifest.v1`.

Registry kinds deliver the data compiled plugins otherwise register. The payload
is the descriptor itself (`ElementClassDescriptor`, `AssemblyTypeDescriptor`,
`RelationTypeDescriptor`, `AssemblyPatternDescriptor`), and its identity
(`id`, `assembly_type`, `relation_type` or `pattern_id`) must equal the asset id.
`generation_prior.v1` is a declarative first-match-wins decision table over
jurisdiction, style intent, terrain slope and exact context keys, because a
compiled prior holds a native closure that cannot travel as data.
`concept_graph.v1` is a pack (`id`, `concepts`, `anchor_kinds`, `publications`,
`propositions`, at most 2000 records) installed, replaced and withdrawn as one
unit because its records reference each other and feed compiled indexes. Installing
replaces a compiled or earlier entry with the same id (the corpus wins), is
recorded with its exact content hash (`installed_revision`), and withdrawal
removes the entry without restoring anything compiled. A replacement revision
that fails validation leaves the previous one in place. Asset ids are global, so
two registries cannot both use the same string as an asset id. These schemas contain
wire contracts, not domain assets. Portable recipes require `authoring_script`
bodies; native function references cannot be released as executable knowledge.

Kinds are routed through the `KnowledgeKindRegistry` resource, seeded from the
core handler table. A plugin that owns a registry core cannot name adds one with
`app.register_knowledge_kind::<K>()` (`K: RegistryKind`: payload type, identity,
validation, install, withdraw, legacy inventory); schema, candidate check,
install, withdrawal, legacy list/get and the legacy coverage block then include
it, and registering an existing kind id replaces its handler. The kind id must
also be listed in the protocol `KINDS` table for envelope admission.

`material.v1` is a `MaterialDef`. Only parameter/procedural materials are
portable: every texture slot must be null (file, bundle and embedded-bytes
textures cannot travel; compiled textured materials are legacy gaps and
`textured_materials` is listed as unsupported). Install writes the retained
`BuiltinMaterialDefaults` (so it survives document replacement like compiled
presets) and the live `MaterialRegistry`. `setting_out_prior.v1` is a
`SettingOutThicknessPrior` (evidence `source_ref` required, offsets sum to
thickness). `curated_manifest.v1` is a `CuratedManifest` (`meta.id` is the asset
id, `meta.kind` is `curated_manifest.v1`, `body` an object interpreted by a
registered manifest kind). `constraint_rule.v1` is a declarative rule: element
class, `parameter_path` (JSON pointer into the subject's
`SemanticIntent.parameters`), `requirement` (`lt`, `lte`, `gt`, `gte`, `eq` with
tolerance, `range`) with `unit`, `from_state`, optional `jurisdiction` tag
(matched against `SemanticIntent.parameters.jurisdiction`), `severity`,
`message`, `rationale` and `citation` (corpus passage ref, attached to findings as
their backlink). One generic validator evaluates installed rules; each rule is an
ordinary registered constraint, so its findings appear in `Findings`,
`list_constraints` and promotion gating exactly like compiled ones. Compiled
validators hold native closures and are legacy gaps (`native_constraints`) unless
declared through `register_declarative_constraint`.
A portable recipe may also carry `obligation_specializations` and
`promotion_critical_path_specializations` keyed by refinement state. They declare
what the selected construction system must resolve beyond the element class
minimum, exactly like compiled recipe families, so a released system defines its
own layers (for example every material layer of a wall system at Constructible)
without an application rebuild. Keys must equal each obligation's
`required_by_state`; unknown fields are refused, and a revision without them
clears the previous specialisation. A `parametric_type.v1` payload may carry the
same specialisation per member element class in `refinement_specializations`
(each class must be declared by a member semantic); members created from the
installed type are refined against it.
Definitions expose the canonical body rather than legacy migration inputs.
The envelope DTO, kind/path mapping, validator and generated schema are owned by
`talos3d-knowledge-protocol`, shared with the curator service. The response includes
`envelope_contract.envelope_schema_sha256` for pre-inference compatibility checks.
`check_knowledge_candidate` validates that envelope before payload execution checks;
metadata errors identify JSON pointers and expected protocol values. Candidate
eligibility remains distinct from legacy payload inspection, source/rights review
and release authorization.

### Dynamic catalog query contracts

`list_catalog_providers` returns a `query_contract` per provider. For admitted
dynamic catalogs, its filter schema is derived once from the installed row data;
queries use exact field equality. Unsupported fields or JSON types return an
error, not an empty result. An empty object enumerates the rows. The contract is
replaced with the catalog revision; native providers remain provider-defined.

Provider region metadata is not an implicit row filter. `probe_catalog_scope`
compares an opaque requested scope literally with that declaration and returns
`declared`, `not_declared`, or `unspecified`, plus asset and revision provenance.
It does not infer geographic equivalence, exclusion, applicability or structural
suitability. The probe is available in restricted knowledge sessions, reconciles
staged authorization before use, and records a native observation with request
and response hashes. All domain declarations continue to come from provider data.

Restricted `knowledge_review` and `knowledge_use` sessions permit
`lookup_source_passage`, including immutable revisions returned by shared corpus
search. Reading source evidence does not require model-authoring authority.
Model writes and publication remain outside those read-only permissions.


### Isolated candidate integration scenarios

`evaluate_knowledge_candidate` accepts an optional `scenario` for a staged
`parametric_type.v1`, portable `recipe.v1`, or `definition_library.v1` candidate. Discover the exact request
and native tool schemas with `get_knowledge_payload_schema` and
`kind: "candidate_runtime.v1"`. The schema is generated from the runtime types;
no repository access is needed.

Scenarios and ordinary recipe steps use the generated MCP router and the normal
native request handlers. A single positive capability list governs dispatch and
schema discovery. It excludes host I/O, remote requests, publication and arbitrary
commands. Legacy script bindings retain their output shape: create_box,
create_entity and set_property expose CommandResult.output; occurrence.place
exposes element_id. Neither a script nor a scenario implements domain behavior.

The scenario runs in an empty isolated document, never a copy of a private
project. Capability descriptors, hosting policies/validators and explicitly
I/O-free native factories are transferred; project state and credentials are not.
The runtime schema lists these factories and their creation payloads under
`native_entity_factories`. It supports up to 32 flat AuthoringScript calls and
1,024 total native calls including candidate recipe steps.
Candidate recipe bodies may use `repeat` blocks (at most 32 instructions per
block, non-empty bodies) for regular series such as rafters or studs; every
expanded call counts toward the shared 1,024-call budget. Calls to other recipe
families are rejected because only the candidate is installed. Unsupported geometry
and capabilities remain gaps. Rendering uses native boxes, profile extrusions,
linked occurrences and the opted-in capabilities' existing dirty mesh generators.
`definition.adopt` and `definition.instantiate_hosted` use the ordinary command
path. Bind the adopted identity returned by `definition.adopt`; a revision-pinned
local identity can differ from the library identity. Scenario results are
synthetic observations, not independent approval.

`scenario.undo_redo` observes undo and redo of the final command.
`scenario.round_trip` encodes and reopens native bytes entirely in memory,
reporting authored identities and semantic sidecars. `scenario.expect_failure`
requires an actual rejected operation and reports its error and remaining state;
it fails if execution succeeds. Create a generalized sentinel before the rejected
operation to inspect unchanged geometry and rollback. No failed scenario becomes
a successful qualification receipt.

The top-level `drivers` supplies a valid parametric payload-check case; scenario
steps supply invocation inputs. Do not combine scenarios with `edits`.
Bounds are 512 authored entities, 100,000 render vertices, 1 MiB each for candidate
and scenario input and 4 MiB native snapshots. GPU capture uses derived PreviewOnly
meshes without document IDs; timeout and completion reclaim those resources.

Recipe executable identity is shared by registry and discovery. Opaque asset IDs
are valid family IDs; legacy `kind/family` IDs retain the family suffix.
Candidate checks and installation return `execution.arguments` with the exact
family/class; callers do not guess ID prefixes. Admission rejects a different
asset that would shadow an existing family.

Scenario observation v2 transports complete native states once in
`observed_states`. Every `state_ref` resolves in that same response; matching
references mean actual observed states were equal. Empty rejection scenarios
return an explicit error observation and empty render; geometric checks are
marked not run when no geometry exists. This is never a successful retry claim.


## Local corpus cache

A host that adds `LocalCorpusPlugin` (`talos3d_core::plugins::knowledge_cloud::local_corpus`)
and an `AgentCorpusConnection` with a trusted public key starts from its last
verified corpus snapshot and keeps it in sync in the background. Without the
plugin nothing changes. `TALOS3D_CORPUS_CACHE=0` disables it; evaluation
instances (`TALOS3D_EVALUATION_KNOWLEDGE_CONNECTION`) never use it.

- **Location.** `LocalCorpusConfig::cache_dir`, else `TALOS3D_CORPUS_CACHE_DIR`,
  else `$TALOS3D_STATE_DIR/corpus-cache`, else `<user data dir>/corpus-cache`,
  then a per-source subdirectory derived from the corpus URL and trusted keys.
  Inside: `indexes/assets.json` and `indexes/skills.json` (the exact signed index
  bytes), `blobs/<sha256>` (revision bytes), `sync.json`. Writes are atomic.
  Default bound 256 MiB; blobs no current index references are evicted.
- **Startup.** The cached index is re-verified against the configured key (a
  cache signed by another key, or failing verification, is ignored), every blob
  is re-hashed, and each asset is installed through the ordinary install path in
  `PostStartup`, before any MCP request is polled in `First`. No cache and no
  network leaves the registries empty: discovery reports gaps as before.
- **Sync.** A background thread fetches both indexes at startup, every
  `sync_interval` (default 5 minutes), when the curation release sequence
  changes, and when `get_agent_corpus_status` requests it. Only a verified index
  not older than the cached epoch is accepted; missing blobs are downloaded,
  verified and persisted before the index replaces the cached one. Results reach
  the live world in bounded per-frame batches ending in the existing reconcile,
  so new revisions replace and withdrawn assets leave the registries.
- **Skills.** `list_agent_skills`/`get_agent_skill` fall back to the verified
  local skill index when the backend is unreachable (`served_from_local_cache`),
  and read immutable skill revisions from the local copy first.

`get_agent_corpus_status.local_cache`: `enabled`, `disabled_reason`,
`sync_state` (`disabled`, `pending`, `synced`, `offline`, `rejected`),
`last_attempt_unix`, `last_success_unix`, `cache_age_seconds`, `last_error`,
`applied_epoch`, `sync_interval_seconds`, `freshness`, `install_failures`,
`startup` (`cache_found`, `cache_rejected`, `epoch`, `assets_listed`,
`assets_installed`, `cache_problems`) and `cache` (`asset_epoch`, `asset_count`,
`skill_epoch`, `skill_count`, `size_bytes`, `max_bytes`). Any state other than
`synced` means backend freshness is unverified, not current.


### Explicit component adoption

Shared component discovery is independent of the incident that requested a component.
Use `list_knowledge_assets`, inspect an exact revision with `get_knowledge_asset`,
and cache it with `install_knowledge_asset`. These operations do not add project
Definitions or place geometry. `definition.library.list` lists cached libraries;
`definition.library.get` exposes their content and the admitted shared revision.

Call `definition.adopt` with `library_id`, `definition_id`, and, for shared releases,
`expected_revision` from discovery. It adds the complete Definition dependency
closure and provenance as one undoable captured edit plan. The response supplies
project-local `definition_id` and placement arguments for `definition.instantiate`
or `definition.instantiate_hosted`. `preview: true` returns an unapplied plan for
`inspect_edit_plan` and `apply_edit_plan`. Humans use **Definitions → Shared library
→ Browse components → Add to project**, backed by the same command and plan in
native and browser builds.

An agent asks for a choice when adopting a component changes unresolved design
intent; existing task authorization covers necessary matching components. Merely
finding a release never silently changes a project. Candidates are not releases;
installation is a runtime cache, adoption is project content, and placement creates
an occurrence. Existing project copies survive cache updates or withdrawals.
Pending adoption and redo require their shared revision to remain admitted. A new
release is an explicit new adoption, never an automatic replacement.

Project-local snapshot identities avoid same-ID collisions and preserve shared
child Definitions within the adopted revision. Inline project provenance and the
Definition closure survive save/load; this is snapshot pinning, not a new native
package format or a substitute for the PDI identity contract. Locally modified
pins are not silently reused; derive a project variant when changing a component.

### Provisional components and asynchronous refinement

`get_refinement_overview` returns active coverage and root-level maturity,
requested targets and pending components separately. The status bar shows these
values continuously; **Refinement → Provisional components** explains pending
work and offers pause/resume controls. Parked refinement branches are excluded.
The outliner marks interim occurrences. These indicators use authored-revision
caches, not a viewport scene walk or render-material overrides.

A reusable Definition may declare `interface.refinement` with `element_class`,
`compatibility_key`, `resolved_state` and `unresolved_decisions`. MCP
`definition.create` / `definition.update` accept this as the top-level
`refinement` argument. Inheritance uses the effective declaration. This is a
component claim, independent of render LOD and independent of the host's state.
An absent declaration means unknown; names are never evidence of maturity.

`component.find_fallback` returns compatible Definitions in descending maturity
at or below the requested state. Discovery changes nothing. Adopt library
components explicitly through `definition.adopt` and place linked occurrences.
When no suitable component exists, the ordinary gap procedure still applies:
`request_corpus_expansion`, inspect its receipt and retain its `event_id` and
`gap_id`. Only report that the curator was notified when delivery is confirmed.
The mandatory MCP card `dkg.curator.notification` provides this procedure to a
fresh agent without repository access.

An explicitly user-authorized private archetype can remain Conceptual with
LLMHeuristic grounding, recorded assumptions and an open gap. It is not shared
knowledge. Only the curator authors shared successors through MCP and independent
review/release. `component.defer` marks the existing linked occurrences as
provisional and records the target and private continuation in the document.
Use `auto_replace` only under user authorization. Other work can proceed.

Native corpus synchronization and bounded browser background checks fetch signed
released assets independently of application builds. Cached libraries remain
separate from project adoption. An authorized continuation uses the same captured
edit plan as manual `component.replace_provisional`: pin the admitted revision,
adopt its complete dependency closure, and rebind existing occurrence identities.
Placement, controls, instance material overrides and relationships remain. Changed hosts, user
edits, changed envelopes, incompatible families and ambiguous releases require
replanning. No release automatically raises entity or host refinement claims.

The compact authoring profile exposes fallback discovery, continuation status and the overview. Select `full` with `set_session_profile` for defer, explicit replacement and authorization controls, or invoke their discovered registered commands. The focused profile keeps fallback discovery and reaches the remaining workflow through the same explicit profile switch.

`component.continuations` exposes current outcomes. `component.set_automatic`
pauses or resumes authorization; resuming refuses intervening edits. Manual
replacement previews require paused authorization. Automatic replacement consumes
its one-shot authorization first, then applies one atomic replacement edit.
Undoing that replacement restores a paused interim component, including after
save/reopen. Replanning uses `component.defer` with `continuation_id` after
inspecting the current project; never replay an obsolete mutation.

### Same-level released-revision upgrade

A replaced component can move to a different installed released revision of the
same asset (a later revision or a release-declared remedy) at the same or a
higher refinement state. `component.upgrade_revision` takes
`{continuation_id | occurrence_ids, expected_revision, preview}`; the revision is
the exact installed content hash listed in `available_revision_upgrades` of
`component.continuations` (and `revision_upgrades` of `component.find_fallback`).
It shares one preparation with provisional replacement (same family and
compatibility key, compatible controls and hosted requirements, envelope within
the host void), adopts the revision as a new project Definition with that exact
hash as provenance, and relinks the occurrences in one undoable edit that keeps
identities, hosting, placement and overrides. The previous adopted Definition
remains, so undo restores it. Refusals name the failed check. A replacement that
was applied through automatic authorization also applies a release whose
`contract_revision` remedy key equals the revision in use; undo pauses that
automation and redo restores it.

### Browser snapshot references

For an agent-driven capture/reopen, call `project_capture` with
`{"return_handle":true}` and pass the returned `capture_id` to `project_open`.
The runtime retains the exact native bytes, including textures and private
continuation metadata; the agent must not reconstruct large project JSON.
Existing shell clients may still use the `json` transport.

References are temporary within the browser page and current account connection:
up to four captures, 64 MiB each, 128 MiB total, with a 15-minute lifetime and
oldest-first eviction. Logout, credential changes and page reload invalidate
references. An expired reference returns an explicit error. Capturing does not
acknowledge storage; restoring a reference leaves the document dirty. Use the
ordinary project storage UI for durable persistence.

## Curator-released Definition libraries

Definition libraries the hosted curator releases (`definition_library.v1`
corpus assets) are added to the Definition library automatically, on desktop
and in the browser, with no rebuild and no user action. They appear in the
Definitions window (marked "curator release", hover for revision, receipt date
and remedy lineage), in `definition.library.list` and `definition.library.get`
(`curator_release`), and in `discover_curated_paths` with `path_kind` set to
`definition`. Discovery also matches the `element_classes` a release declares,
so searching by an element class finds a release whose Definition names do not
contain the class. `curator_release` carries the exact `revision`,
`first_seen_unix` (when this app first admitted the revision; not a curator
timestamp), the manifest `release_sequence` and the public `remedies` keys the
signed manifest declares. A library withdrawn by the signed index or by a
manifest tombstone of its exact revision leaves the library. Re-delivery of the
same revision changes nothing. Provenance persists beside the verified corpus
cache on desktop and in browser storage on the web.

## Which registry entries come from the shared corpus

Every registry entry installed from a released corpus asset reports where it
comes from, so an MCP-only agent can verify that the served entry is the
shared-corpus copy. `list_element_classes`, `list_materials`,
`list_generation_priors`, `list_recipe_families`, `select_recipe`,
`parametric.list_types` and every `discover_curated_paths` path kind carry
`corpus_release` on each entry: `served_from` (`shared_corpus`, or
`evaluation_scope` for a copy admitted only for candidate evaluation),
`asset_id`, `asset_kind` and the installed `content_hash`. `null` means the
entry is compiled into the app or authored in the project. A recipe reports the
corpus artifact that executes its family. `get_capability_snapshot` maps each
listed id served from the corpus to its revision under
`computed.corpus_revisions`, keyed by the id field (for example
`constraint_ids`). Pass both values to `get_knowledge_asset`; it reports
`installed: true` for an already-installed revision and names the read tool to
use instead of `install_knowledge_asset`.

`asset_id` is the corpus asset id (the `id` of a `list_knowledge_assets` entry),
not the `knowledge:<hex>` artifact id listed beside it. An artifact id that names
exactly one current release at the requested `content_hash` is resolved, and the
response reports `resolved_from`. Any other mismatch is an `invalid_params`
error whose data carries a `route`: `ArtifactIdGiven` (with the matching
releases in `current`, or `list_knowledge_assets` / `search_corpus_knowledge`
to map the id), `RevisionNotCurrent` (with the current revision),
`UnknownAssetId` or `Withdrawn`. The message text alone names the exact
`get_knowledge_asset` call to retry (or the mapping tool), because some clients
show only the message.

`search_corpus_knowledge` finds released `corpus_passage.v1` passages by their
corpus asset id, their runtime passage id, citation, source version and stemmed
text terms. Such hits report `delivery: shared_corpus` with `corpus_release`
and pinned `lookup_source_passage` arguments (`passage_ref` = asset id,
`content_hash`).

Each hit reports `matched_terms` of `query_terms`; a partial hit is retrieval,
not proof that the passage answers the whole question.

The snapshot counts skills as `list_agent_skills` serves them:
`agent_skill_count` procedures plus `agent_skill_reference_record_count`
reference records, compiled and shared; `agent_skill_shared_count` is the part
served from the shared corpus (`released_skill_count` in
`get_agent_corpus_status`). `material_count` counts render materials;
`material_spec_count` counts architectural material specifications.

A future approve-before-adding step plugs in through
`curator_library::ReleasedLibraryAdmissionPolicy`; only `AutoAdmit` exists.
