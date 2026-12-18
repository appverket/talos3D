//! Compiled, domain-neutral MCP guidance for the Drafting workspace.
//!
//! This is meta knowledge: how to operate Talos's own drafting tools. It is
//! served through the ordinary guidance-card path (`get_guidance_card`,
//! `list_guidance_cards`, the agent guidance packet's required/optional
//! manifest, the capability snapshot and `search_corpus_knowledge`), so a
//! production agent needs no source checkout. Domain drafting intents belong
//! to domain packs' own cards, which are discovered with `list_guidance_cards`.

use bevy::prelude::*;

use crate::plugins::authoring_guidance::{GuidanceCardInfo, GuidanceCardRegistry};

/// Id of the core Drafting guidance card.
pub const DRAFTING_GUIDANCE_CARD_ID: &str = "dkg.drafting.workspace";

const BODY: &str = r#"Drafting is one workspace over durable Drafts. Operate it only through the tools named here; list_commands gives each command's parameter schema.

ENTER / EXIT
- invoke_command drafting.toggle {"enabled": true} enters; {"enabled": false} exits. Both are idempotent. drafting.inspect reports the authoritative state (active, projection, surface, active_draft, authoring frame, drawing_scene counters).
- Entering saves the camera, render settings, compass, annotation visibility and drawing plane, then shows an orthographic black-on-white view. Exiting restores every one of them exactly. There is no second modal state: tools, undo and save work as in 3D.
- With no Draft selected, the view is the default plan (looking down, camera at +Y) and stays top-down: pan and zoom work, orbiting does not. With a Draft selected, the camera aligns to that Draft's plane and set_camera cannot leave it.
- PLAN LEVELS AND CUT: while the view is a plan it shows one level the way a plan drawing does. Everything above a horizontal cut is hidden and cut material is drawn with heavy outlines; everything below the level's floor (view depth) is hidden. drafting.inspect reports plan_cut: levels (key, label, floor_elevation_m, designated, floor_element, cut_height_m), active_level, elevation_m, view_depth_elevation_m and source. drafting.set_plan_level {"level": <key>} shows a level, cut at the level's cut_height_m (default 1.2 m) above its floor. drafting.set_plan_cut {"elevation_m": <world Y>} pins the cut; {"elevation_m": null} returns to the level default; {"enabled": false} shows the unbounded model. Without levels the cut defaults to 1.2 m above the lowest visible geometry. The cut is view state: it is not a model element, is never saved and does not appear in list_entities.
- PLAN SYMBOLS: a Definition's body.plan holds 2D plan linework (metres, local [x, z] seen from above) and/or paired_definition, the Definition it pairs with (a 3D object names its plan symbol; a symbol names its 3D object). In the plan view, every occurrence on the shown level whose Definition resolves linework (its own, else its paired Definition's, else inherited from its base) is drawn as that symbol at its placement and its 3D body is hidden; plan exports contain the same linework. Any number may be an expression string over the occurrence's plan-frame footprint (min_x, max_x, min_z, max_z, min_y, max_y, width, depth, height) and its Definition parameters, numbers, flags and text choices such as leaf_type == "double" or swing == "out" (repeat strokes also see i; a repeat count of 0 draws nothing, so a choice can switch strokes on and off), so one symbol fits every size, e.g. a door leaf ["min_x", "-width"] and a swing arc with radius "width". drafting.flip_plan_symbol {axis: x|z, element_ids?} mirrors an occurrence's symbol about its footprint centre (hinge side, swing side) as an undoable edit stored on the occurrence. Set it with the ordinary Definition create/update tools. drafting.inspect reports plan_symbols: symbol_count, instance_count, substituted_mesh_count, evaluation_failures.
- STENCIL: furniture, appliances and fixtures for a floor plan are ordinary Definitions with a plan symbol, in the document or a loaded library. body.plan.category groups them ("Kitchen", "Furniture"). drafting.list_stencil {query?, category?} lists the placeable items (a 3D object and its paired symbol count once; a symbol with no 3D pair is 2D only). drafting.place_stencil_item {definition_id, library_id?, at:[x, z], yaw_deg?} places one on the floor of the plan level shown, as an undoable occurrence. In Floor Plan mode users drag the same items from the Stencil panel. An empty stencil is a corpus gap: request symbols through the curator, do not draw them as loose lines.

DRAFTS AND MEMBERSHIP
- A Draft is a durable container: a plane, a paper layout (scale, paper size, margin) and a list of referenced member ids. It owns no geometry. drafting.create_draft creates and selects one; drafting.select_draft {draft_id} switches; drafting.update_membership {member_ids, mode: add|remove|replace, draft_id?} edits membership.
- drafting.inspect_drafts lists all Drafts with resolved members. Each member is scope authored_model_3d or drawing_annotation_2d; stale_member_count must be 0. member_counts gives model_3d, annotation_2d and by_type counts: the vocabulary export receipts use.
- While Drafting is active, new 3D entities and 2D annotations join the active Draft in the same undo step. Model-bearing gestures may go through a Draft policy: drafting.list_model_intents, drafting.preview_model_request, then apply_edit_plan.
- Plane convention: plane.normal is the VIEW direction, pointing away from the viewer into the sheet. For the default plan Draft the normal is [0,-1,0] because the camera looks down from +Y. plane_view in the inspect output states it explicitly: toward_viewer = -normal, screen_right = tangent, screen_up = bitangent.

2D ANNOTATIONS
- drafting.create_line {a,b}, drafting.create_rectangle {a,b}, drafting.create_circle {center,radius}, drafting.create_polyline {points,closed}, drafting.create_text {anchor,content}. Coordinates are 2D in the active Draft plane (screen right, screen up), in model units. Dimensions: place_dimension_line, place_dimension_between_handles. Default dimension style: drafting.set_dimension_style {style}.
- Edit an annotation in place with set_property on its element id (one undo step each, persisted with the document). Names per kind: line a, b; rectangle center, size [width, height], rotation_rad; circle center, radius; text anchor, content, rotation_rad; polyline points [[u,v],...], closed. All kinds also take layer, style, visible. Coordinates are plane coordinates [u, v]. get_entity_details lists them as properties.
- Each creation or edit is one atomic undo step. core.undo and core.redo return the label of the command undone or redone (for example "Move circle" or "Set circle radius"), changed, the new model_revision, and next_undo_label / next_redo_label.

3D IN A DRAFT
- Members that are 3D entities project through the same DrawingScene used for the live view and every export: visible edges, section cuts and hatches. Only members of the active Draft are projected. The live view and exports are not separate pipelines.
- create_box and friends accept semantic.parameters.label; list_entities, get_entity_details, ux_observe, the outliner, the viewport labels and the status bar all show that label instead of the geometric fallback.

EXPORT AND VERIFY
- Two exports, two page sizes. Both write from the active orthographic view and refuse perspective views.
  - export_drawing {path} (svg, pdf, dxf, png) is the VIEW export: the page is the drawn content plus margin, so a small drawing gives a small page (for example 172 x 112 mm). core.export_drawing_* commands do the same.
  - export_drafting_sheet {path, scale_denominator?} (svg, pdf, dxf, png) is the PAPER export: with an active Draft the page is that Draft's paper size (default A4 landscape 297 x 210 mm) with the content centred at the Draft's scale. With no active Draft there is no paper, so it falls back to content plus margin and says so.
  - summary.page in every receipt states which one was written: extent (view_content or draft_paper), draft_paper_mm, content_mm, content_fits_paper and a plain note. sheet_mm is the size of the page actually written. If content_fits_paper is false the content is clipped by the paper: raise scale_denominator or enlarge the Draft paper.
- Every native export returns a receipt: bytes, a blake3 digest of the written bytes, and a summary computed from the generated output: projected_line_count, text_count, annotation_counts_by_kind, model_member_count, layers, sheet_mm, scale_denominator, and the Draft's member counts. output holds counts parsed back out of the file itself.
- Verify: inspect_drawing_export {path} returns the same receipt and whether the file on disk still matches it. It only answers for files this session exported; other paths are refused and contents are never returned. Compare summary.draft_member_counts and annotation_counts_by_kind with drafting.inspect_drafts, and check output.well_formed is true. A count mismatch or a mismatched digest is a defect to report, not to explain away.
- For live/export parity also take_screenshot in Drafting: the live view is black linework on white.

SAVE / RELOAD
- Drafts, membership and annotations are authored data and persist with the document; the Drafting workspace itself is session state. A document saved inside Drafting stores the camera Drafting will restore on exit. After reload run drafting.inspect_drafts again to compare membership and counts.

CAMERA AND RENDERER RESTORE
- Before entering, record get_camera and get_render_settings. After drafting.toggle {"enabled": false}, read both again; they must equal the recorded values exactly. Report any difference.

Domain packs add their own drafting intents in separate cards: call list_guidance_cards with task "drafting" and follow those for domain meaning. Do not copy them from here."#;

fn drafting_cards() -> Vec<GuidanceCardInfo> {
    vec![GuidanceCardInfo {
        id: DRAFTING_GUIDANCE_CARD_ID.into(),
        title: "Drafting: Mixed 2D/3D Drawings, Export And Verification".into(),
        task_tags: [
            "drafting", "draft", "drawing", "annotation", "export", "sheet", "pdf", "svg", "dxf",
            "dimension",
        ]
        .map(String::from)
        .to_vec(),
        summary: "Enter and exit Drafting, create Drafts and membership, add 2D annotations next to 3D members, export PDF/SVG/DXF with verifiable receipts, save/reload and restore camera and renderer exactly.".into(),
        referenced_tool_ids: [
            "invoke_command", "list_commands", "export_drawing", "export_drafting_sheet",
            "inspect_drawing_export", "take_screenshot", "get_camera", "get_render_settings",
            "list_guidance_cards",
        ]
        .map(String::from)
        .to_vec(),
        body_markdown: Some(BODY.into()),
        ..GuidanceCardInfo::default()
    }]
}

/// Register the Drafting guidance card with the shared card registry.
pub fn register_guidance(app: &mut App) {
    app.init_resource::<GuidanceCardRegistry>();
    let mut registry = app.world_mut().resource_mut::<GuidanceCardRegistry>();
    for card in drafting_cards() {
        registry.insert_if_absent(card);
    }
}
