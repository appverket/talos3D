//! Professional architectural and engineering drafting & dimensioning.
//!
//! This module supplies the pure rendering core for dimensioned drawings:
//! number formatting, style presets, per-dimension primitive generation, and
//! 2D export writers (SVG today; PDF and DXF in Phase 3).
//!
//! # Design
//!
//! A dimension's geometry is a pair of world-space endpoints plus an offset;
//! its visual presentation is a named [`DimensionStyle`]. Writers consume
//! [`DimPrimitive`] instructions produced by [`render_dimension`] — no writer
//! re-derives geometry, so SVG/PDF/DXF output is visually consistent.
//!
//! Four production presets come out of the box:
//!
//! - `architectural_imperial` — US feet-inches, 45° ticks
//! - `architectural_metric`   — ISO mm, 45° ticks
//! - `engineering_mm`         — ASME/ISO mechanical, filled arrows, decimal mm
//! - `engineering_inch`       — ASME decimal inch, filled arrows, ASME-style leading zero
//!
//! # Phase 1 scope
//!
//! This phase delivers the pure rendering core. Linear and Aligned dimensions
//! render to pixel-perfect SVG and all formatting paths are covered by tests.
//! Authored-entity integration (persistence, property panel, MCP tools, ECS
//! visibility) lands in Phase 1b; see `composed-finding-steele.md`.
//!
//! The dimensioning core has **no Bevy dependencies** beyond `bevy::math` for
//! Vec2/Vec3, and no I/O. That keeps the renderer unit-testable without a
//! running app.

pub mod annotation;
pub mod authoring;
pub mod draft;
pub mod export_dxf;
pub mod export_svg;
pub mod format;
pub mod guidance;
pub mod kind;
pub mod model_tool;
pub mod plan_cut;
pub mod plan_symbols;
pub mod plugin;
pub mod policy;
pub mod primitive;
pub(crate) mod primitive_tool;
pub mod render;
pub mod stencil;
pub mod style;
pub mod visibility;
pub mod workspace;

pub use annotation::{
    render_annotation, DimensionAnnotationFactory, DimensionAnnotationNode,
    DimensionAnnotationSnapshot, DRAFTING_DIMENSION_TYPE,
};
pub use authoring::{
    active_draft_membership_target, active_drafting_frame, active_drafting_plane,
    authoring_delta_to_world, authoring_drag_plane_normal, authoring_rotation_axis,
    draft_membership_add_snapshots, joins_active_draft_as_annotation, plane_authoring_frame,
    resting_draft_plane,
};
pub use draft::{
    active_draft_layout, active_draft_snapshot, DraftDefaults, DraftFactory, DraftLayout,
    DraftNode, DraftPlane, DraftSnapshot, DRAFTS_METADATA_KEY, DRAFT_TYPE,
};
pub use export_dxf::{export_dxf, DxfUnit};
pub use export_svg::{render_dimensions_svg_document, render_dimensions_svg_fragment};
pub use format::NumberFormat;
pub use kind::{DimensionKind, DimensionKindTag};
pub use plan_cut::{
    PlanCutState, PlanLevel, PlanLevelProvider, PlanViewRange, DEFAULT_PLAN_CUT_HEIGHT_M,
    PLAN_VIEW_DEPTH_BELOW_FLOOR_M,
};
pub use plan_symbols::{
    plan_symbol_hit, plan_symbol_substituted_owners, PlanSymbolPresentation, PlanSymbolStats,
    PlanSymbolSubstitute,
};
pub use plugin::{
    visible_annotations, DraftingPlugin, DRAFTING_ANNOTATIONS_KEY, DRAFTING_CAPABILITY_ID,
};
pub use policy::{
    active_policy_binding, active_policy_intents, describe_model_plan, plan_model_request,
    refuse_creation_batch, refuse_generic_creation, register_draft_policy, report_creation_refusal,
    with_creation_origin, ActiveCreationOrigin, BoundScope, CorpusGapHint, CreationOrigin,
    DraftGesture, DraftIntentDescriptor, DraftPolicy, DraftPolicyBinding, DraftPolicyContext,
    DraftPolicyRegistry, DraftShape, DraftShapeKind, GenericCreation, ModelPlan, PolicyRefusal,
    PolicyResolution, ResolvedRequest,
};
pub use primitive::{
    DraftCircle, DraftLine, DraftPolyline, DraftPrimitiveGeometry, DraftPrimitiveKind,
    DraftPrimitiveNode, DraftPrimitiveSnapshot, DraftRectangle, DraftText, DRAFT_CIRCLE_TYPE,
    DRAFT_LINE_TYPE, DRAFT_POLYLINE_TYPE, DRAFT_PRIMITIVES_METADATA_KEY, DRAFT_RECTANGLE_TYPE,
    DRAFT_TEXT_TYPE,
};
pub use render::{render_dimension, DimPrimitive, DimensionInput, TextAnchor};
pub use style::{DimensionStyle, DimensionStyleRegistry, Terminator, TextPlacement};
pub use visibility::DraftingVisibility;
pub use workspace::DraftingWorkspaceState;

#[cfg(test)]
mod reference_test;
