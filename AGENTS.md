# Talos3D Public Agent Notes

Talos3D is intentionally AI-friendly. This file helps AI-assisted contributors
and automation clients work against the same public architecture that human
contributors use.

When this repo is checked out inside the Talos3D multi-repo workspace, read the
workspace root `AGENTS.md` before this file.

## Read By Task

- First time in this repo: [README.md](./README.md) and
  [docs/DEVELOPER_ONBOARDING.md](./docs/DEVELOPER_ONBOARDING.md).
- MCP/model API work: [docs/MCP_MODEL_API.md](./docs/MCP_MODEL_API.md).
- Capability/plugin work:
  [docs/CAPABILITY_PLUGIN_API.md](./docs/CAPABILITY_PLUGIN_API.md) and
  [docs/EXTENSION_ARCHITECTURE.md](./docs/EXTENSION_ARCHITECTURE.md).
- Platform boundary or cross-domain work:
  [docs/PLATFORM_ARCHITECTURE.md](./docs/PLATFORM_ARCHITECTURE.md).
- Bevy, egui, `bevy_egui`, engine upgrades, or panel sizing:
  [docs/ENGINE_FORK_WORKFLOW.md](./docs/ENGINE_FORK_WORKFLOW.md).

## Public Architecture Rules

- The authored model is the source of truth.
- Meshes, previews, highlights, and caches are derived artifacts.
- User-facing edits must flow through commands and history.
- Interactive tools, live previews, commands, and model-api edits must share one
  semantic edit plan. Different presentation strategies are allowed, but they
  must not reimplement domain behavior or maintain independent movement,
  placement, hosting, dependency, or reseating rules.
- Capabilities are the primary extension unit.
- Domain packs should compose on top of the same public platform contracts.
- AI tooling should prefer the MCP model API over ad hoc internal hooks.

## Contribution Guidance

- Keep changes aligned with the public platform surface.
- Prefer explicit capability boundaries over hidden cross-module coupling.
- Update public docs when architecture or user-facing behavior changes.
- When creating commits in this repository, use only
  `apphjon <dev@appverket.com>` for both author and committer.
- Never commit as any other identity or personal email address.
- Do not add architecture, naval, business, billing, customer, or Appverket
  operations semantics to the public core. Reduce domain work to genuinely
  domain-neutral platform capability first.
- Live viewport rendering and interaction code must be Bevy-native,
  GPU/batched, or backed by measured performance evidence. Do not ship a naive
  per-frame CPU, egui-painter, per-entity/per-edge ray-cast, or unbounded
  immediate-mode implementation for overlays, outlines, selection, snapping, or
  navigation feedback. If it cannot be made acceptably fast with Bevy-supported
  mechanisms, keep it offline/export-only or do not implement it.
- Live interaction tests must cover the presentation path, not just the
  eventual command/API result, whenever the presentation path has distinct
  runtime machinery such as transient `Transform`s, preview entities, derived
  meshes, or live authored-snapshot application.

## MCP Guidance

If you are integrating an external agent:

- enable the model API with `cargo run -p talos3d-core-app --features model-api`
- when running multiple Talos3D instances, pass a unique instance id and port:
  `cargo run -p talos3d-core-app --features model-api -- --instance-id claude --model-api-port 24901`
- prefer structured MCP tools over scraping UI state
- inspect first, then invoke commands or property updates
- expect the MCP surface to reflect authored entities and command metadata
- call `get_instance_info` after connecting to confirm you are talking to the
  intended app instance
- call `get_authoring_guidance` immediately after connecting, before any
  model-edit tool; the returned `prompt_text` is the Talos3D-owned
  `COMPONENT_STRUCTURE` contract for reusable Definitions, derived variants,
  singletons, and how they compose with progressive refinement

Each MCP-enabled app instance also writes a discovery manifest to
`/tmp/talos3d-instances/<instance-id>.json` by default in developer builds
(commercial builds use a private per-user directory such as
`~/Library/Application Support/Talos3D/instances` and ignore
`TALOS3D_INSTANCE_REGISTRY_DIR`). Agents can use that registry to find the
correct port before connecting.

Environment overrides of backend origins, trust anchors and credential sources
go through `talos3d_core::build_policy`, never a raw `std::env::var`: commercial
builds must ignore them and only `model-api-dev-hooks` builds honour them.

See [docs/MCP_MODEL_API.md](./docs/MCP_MODEL_API.md) for the transport and
tool surface.

## Reusable agent learning

Talos3D workflows should be discoverable through MCP rather than depending on
provider-local skill installation. Use `list_agent_skills`, `get_agent_skill`
and pinned `get_agent_skill_resource` reads; check `get_agent_corpus_status`
at task boundaries and before authoring. Only the harness curator may add shared
knowledge through its authorized Talos3D MCP connection and independent review
and release. User agents report gaps and consume releases. Engineers repair
generic infrastructure; they must not supply domain knowledge through code,
seed files or direct publication. Missing domain assets are not a reason to
compile a component into the app. Guidance must not require development files.
Every functional test uses a fresh subagent with no prior context, no source
access and no host command-execution tools; enforce these restrictions outside
the prompt. Unit/static checks are separate from functional acceptance.
