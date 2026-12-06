# Changelog

## Unreleased

- The isolated candidate-runtime MCP credential also serves the read-only shared
  legacy and released knowledge inventory (`list_legacy_knowledge_assets`,
  `get_legacy_knowledge_asset`, `list_agent_skills`, `get_agent_skill`,
  `get_agent_skill_resource`) so a local curator can migrate it without
  project, edit or install authority.
- Core adds domain-neutral `level_datum` entities and provenance-bearing
  `level_membership` relations (resident, spanning, exceptional; derived,
  authored, authored override) with persistence, undo, `list_levels` and
  `core.level_membership_*` edit requests. Membership is never inferred on read.
- The public Core app joins the root Cargo workspace and lockfile. Workspace
  checks now include its entrypoint and MCP feature configuration.
- Architecture's offline app and domain integration tests move to its own repo.
  Generic curation contract tests join the public workspace.
- Shared component-family operations and component-structure advice are
  available through Core. Capabilities contribute discovery guidance, aliases,
  host-geometry/setting-out policies, support vocabulary and material presets.
- Domain snapshots supply host-axis, creation-label and restore-order behavior.
  The Definition browser uses capability-owned `HostedSelectionContext`; its
  former wall fields are renamed to host fields. Browser/API face anchors and
  orientation share Core helpers. Legacy `host_mode: wall` remains an alias.
  Core no longer inspects serialized Wall payloads or dispatches on building
  element classes. Architecture retains its model identifiers and command ids.
- Orthographic peak analysis scales with generic objects; Architecture supplies
  its existing building-scale analysis thresholds through a policy resource.
- Manufacturer-specific cedar appearance assets move to Architecture. Generic
  material defaults support capability presets across document replacement.
- Public setup documentation, package metadata, issue/PR templates, repository
  checks and the strict documentation build are refreshed.

This development log records current changes; it does not imply a released
version or a stable plugin ABI.
