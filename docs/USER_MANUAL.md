# Talos3D User Manual

## Scope

This manual describes the current interaction model at a high level. The exact
available tools depend on which capabilities and setups are loaded.

Built-in definition libraries ship with the app and appear automatically in the
Definitions browser when Talos3D starts. Imported or project-local definitions
remain part of the saved document.

## Core Interaction Pattern

- Select with the mouse
- Press a tool shortcut to create geometry
- Press `G`, `R`, or `S` to transform
- Use `Esc` to cancel or return to Select
- Use `Enter` to confirm numeric transforms when applicable

## Common Tool Shortcuts

| Key | Tool |
| --- | --- |
| `Esc` | Select |
| `Shift+T` | Tape Measure |
| `B` | Box |
| `C` | Cylinder |
| `P` | Plane |
| `L` | Polyline |
| `W` | Wall (architectural capability) |
| `O` | Opening (architectural capability) |

## Common Edit Shortcuts

| Key | Action |
| --- | --- |
| `G` | Move or push/pull, depending on context |
| `R` | Rotate |
| `S` | Scale |
| `Delete` / `Backspace` | Delete selection |
| `Ctrl/Cmd+Z` | Undo |
| `Ctrl/Cmd+Shift+Z` | Redo |
| `Ctrl/Cmd+G` | Group |
| `Ctrl/Cmd+Shift+G` | Ungroup |

Fillet and chamfer are currently exposed through the Modeling toolbar, command
palette, and MCP/automation surfaces rather than a dedicated keyboard shortcut.
Select one source solid, then run `Create Fillet` or `Create Chamfer`.

## Precision and inference

Hover geometry to see endpoint, midpoint, center, edge and face cues. Pause over
an edge to reference it while drawing. Hold Shift to keep the inferred direction,
use arrow keys to lock an axis, and hold Ctrl to temporarily bypass snapping.
The inferred point feeds the same preview and command as ordinary tool input.
See [Cursor inference](INFERENCE.md) for the supported tools, axis convention,
mode cycling, shape cues and current geometry limits.

## Measuring

The ruler button in the top **Measure** toolbar activates Tape Measure. It is
also available under **Create → Reference → Tape Measure**, or with `Shift+T`.
Click two points to measure; hold X, Y or Z to constrain the direction. Escape
cancels a measurement or returns to Select. Select and Tape use their own pointer
feedback, without the yellow drawing-plane cross.

## Selecting and isolating imported objects

Selected surfaces show a blue tint and screen-space dots. A selected group
highlights its contents; the status bar keeps the selected object's name and
active group path visible even while a tool or handle hint is shown. Highlights
are temporary and excluded from clean viewport exports.

Double-click a group to enter it; Escape exits one level and selects the group
you left. A plain click outside the current selection box selects its enclosing
group; repeat to climb the hierarchy and clear selection at the top. Outside
clicks also leave face editing. Shift-click retains additive selection.

Viewport selections reveal their Outliner row: containing branches expand and
the panel scrolls to the selected object. Click an Outliner row to select that
exact object. Shift-click another row under the same parent to select the
inclusive sibling range, skipping locked entries and excluding descendants.
Ctrl/Cmd-click toggles individual rows; Ctrl/Cmd+Shift-click adds a range.
Right-click an already selected row to keep the multi-selection and choose
**Group Selected**, or use the same button above the tree. Grouping is enabled
for two or more editable objects under one parent and supports Undo/Redo.
Ctrl/Cmd-click in the viewport selects the
individual authored object through its containing groups. Generated Definition
parts still select their owning occurrence.

Each model object or group has a visibility checkbox in the Outliner. Uncheck it
to hide the object and its contents; check it to show them again. Dimmed rows stay
in the tree so hidden objects can be found. A checked but dimmed row is hidden by
its parent or layer. Showing a parent preserves its children's own settings.
Object visibility is saved in the project and supports Undo/Redo.

Imported material batches may contain multiple source surfaces. Direct selection
addresses the authored object; it does not infer architectural boundaries inside
one fused mesh or assign semantic identities automatically.

## Face Editing

Double-click a supported primitive to enter face editing. Imported triangle meshes
and composite results stay in object selection. To deliberately edit their faces,
select the object and choose **Edit → Edit Faces**.

Current face-edit workflows include:

- selecting semantic faces
- cap-oriented push/pull on profile-based solids and face profile features
- drawing a closed profile on a face and turning it into an authored feature

Push/pull now follows authored semantics rather than blindly following rendered
topology. If a face is blocked, the reason should come from the authored solid
constraints.

## Camera

| Input | Action |
| --- | --- |
| Alt/Option + drag (or three-finger trackpad) | Orbit |
| Middle-drag, **Space + drag**, or Shift + right-drag | Pan |
| Scroll / two-finger | Zoom |
| Right-click (no drag) | Context menu |

The camera toolbar provides:

- preset views for `Top`, `Left`, `Right`, and `Bottom`
- a `Perspective` / `Isometric` mode switch
- a focal length control for the perspective lens

## Status Bar

The status bar reports:

- active tool or mode
- contextual command hints
- transform and face-edit state
- validation or feedback messages

## Properties

The Properties inspector shows the selected object's properties and lets you
edit them. It stays open and follows the selection; with nothing selected it
says so. Close it with its close button and it stays closed until you open it
again with **View > Panels > Properties** (Ctrl/Cmd+I) or **Properties…** in a
context menu.

Right-clicking an object in the viewport selects it, as a left click would,
and opens its context menu. Every context menu for an object (viewport,
Outliner, Definitions browser) has **Properties…**, which opens the inspector
and brings it to the front. For a Definition, Properties… opens the Definition
Editor.

For an occurrence of a Definition, such as a door, the inspector's
**Parameters** section lists the Definition's parameters (width, height, type,
swing, …) with their current values. Type a new value and press Enter, pick
from a list, or tick a box to change one. Each change is validated by the same
edit plan that agents use through MCP, so hosted openings and dependent
geometry update with it, and it is one undoable step. Read-only parameters
are marked as such.

## Definitions And Materials

The Definitions browser shows reusable authored families from two sources:

- bundled libraries that ship with the app
- project-local or imported libraries saved with the document

The selected Definition preview appears above the browser lists. Its
Composition panel shows the focused Definition as a recursive outline. Compound
definitions expand into their child slots, so a parent such as a European Double
Window can show sash, glazing, frame, sill, and other child definitions as
nested items. Selecting an outline item highlights that occurrence in the
preview; drilling into a child focuses the child Definition itself. The Part of
list records parent Definitions and lets the user move back up to any ancestor
branch. The tree is a composition view, not an ownership view: a reusable part
definition can appear in multiple branches when more than one parent uses it.
Cycles are stopped at the branch where they are detected.

Material textures can either reference bundled app assets or embed image data
directly in the project. That keeps materials portable across native and
browser deployments even before a backend-hosted catalog exists.

The Materials window now exposes more of the physically based material model:
specular tint, transmission, thickness, IOR, attenuation, clearcoat,
anisotropy, fog participation, and depth bias are available alongside the
existing base color and texture controls.

The View menu also exposes a Renderer window for direct control over
tonemapping, exposure, ambient occlusion, bloom, and screen-space reflections.
The same renderer state is available over MCP for agent-driven workflows.

## Linked Models

Choose **Create > Linked Models > Place Linked Model** and select an existing
`.talos3d` file to insert it as a live instance in the current model. The source
can contain loose objects, nested groups, assemblies, or several top-level
groups; no preparation or **Create Linked Model** extraction is required.
The model content is linked without changing the source file. A document with
several roots gets one instance container, retaining the source hierarchy inside
it. Source layers and hidden objects keep their visibility; imported layer names
are scoped to their source file. Source scene lights, including sun and sky
lights, are excluded because the current document owns the environment.

**Create Linked Model** in a selected group's context menu instead extracts
that group to a new source file and links the existing group to it. Both paths
use the same live-link lifecycle, visibility preservation, and environment
exclusion. Existing links refresh once when upgraded to these import rules,
including groups previously exported from the current document.

After selecting the file, the instance follows the cursor in the shared Move
placement state, anchored at the source origin. Press **X**, **Y**, or **Z** to
lock an axis, or **Shift** plus an axis key to constrain its perpendicular plane.
You can also hold an axis key before dragging a Move corner grip. The lock stays
active when you release the key. Press the same axis key again to unlock.
Inference remains enabled; a **Y** lock can take its elevation from a terrain
face while preserving the original horizontal position. Type a distance for
precise movement, then press **Enter** or click to confirm. **Escape** cancels
the insertion.

The placed root can be moved or rotated independently, while its mapped
contents remain owned by the external source file. Insertion and the confirmed
placement move are separate undoable operations.

For large linked models, the blue selection surfaces and the outline show the
proposed position as you drag or rotate. The solid model stays at its starting
position until you confirm. Escape cancels the placement. Models with added
host-dependent parts use the detailed preview so those parts can adjust.

Use **Open Linked Model** to edit the source document and **Refresh Linked
Models** to pull source changes into existing instances. Refresh preserves each
instance's root transform and stable source-to-scene mappings whenever the
source identities remain available. Linked instances cannot be ungrouped;
breaking the group would also break the live relationship.

Placement capabilities treat the linked root as one object. Imported members
cannot be edited directly; edit the source model or move/rotate the linked root.
Host-side placement geometry may remain attached to that root and is preserved
when the source refreshes, without being written into the source file.

## Capability-Specific Workflows

Some interactions only appear when a capability is loaded. For example:

- walls and openings come from the architectural capability
- future domain packs may contribute other tools, panels, and commands

This is intentional. Talos3D is a platform, and the active capability set
defines the current workflow surface.


## Publishing a view and continuing on another device

Product editions may provide **File → Share model…** and **Continue on web**.
Sharing publishes the visible model as a read-only snapshot with an expiry and
revocable link. Later edits do not change that snapshot. Recipients can keep a
copy of the delivered 3D view; revocation blocks new requests. Native project
files and BIM sidecars are not included in the published view. The current view
export preserves geometry and material base colors, excluding texture images.
Turn off active section cuts before publishing; cut surfaces are not baked into
this view format.

Continue on web saves and synchronizes the same private project before opening
its signed-in browser editor. Resolve a sync conflict before continuing; pending
offline work stays local if upload fails. Public Core remains usable without a
hosted account; sharing/storage/account UI is supplied by the product adapter.

## Lock reference geometry

Open **View → Outliner** and click the open padlock beside an object or group.
You can also right-click a selection in the viewport or Outliner and choose
**Lock Selected**. This locks the entire selection in one undoable operation.
Locked objects remain visible, but viewport clicks, double-clicks, marquee
selection, hover, snapping and tool-surface picks pass through them. Locking a
group includes nested members and generated occurrence geometry. An existing
selection or edit context inside the locked scope is cleared.

Click the closed padlock in the Outliner to unlock. Inherited locks identify the parent
group to unlock; a child's own lock survives unlocking its parent. Locks support
Undo/Redo and are saved in the project. Visibility and layer settings remain
independent. These are interaction locks, not access controls for explicit model
commands or automation. The shared command is `view.set_object_locked`, with
`element_ids` and `locked`; `outline_tree` reports explicit and effective locks.
