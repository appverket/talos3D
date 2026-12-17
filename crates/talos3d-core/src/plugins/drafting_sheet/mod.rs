//! PP69 — DraftingSheet: a 2D paper-native drawing document derived from
//! a 3D view.
//!
//! This module originated from the paper-native drafting sheet proof-point work.
//!
//! Public surface:
//!
//! - [`DraftingSheet`], [`SheetView`], [`SheetBounds`], [`SheetLine`],
//!   [`SheetHatch`], [`SheetStroke`] — the sheet data model, all in
//!   paper millimetres.
//! - [`build_drawing_scene`] — the sole normalized semantic projector.
//! - [`capture_sheet`] — compatibility wrapper that lays out that scene in
//!   paper millimetres.
//! - [`sheet_to_svg`], [`sheet_to_pdf`], [`sheet_to_dxf`],
//!   [`sheet_to_png`] — writers that consume a sheet.
//! - [`export_sheet_to_path`] — convenience: capture current camera,
//!   decide format from the path extension, write. Used by the MCP tool
//!   `export_drafting_sheet`.

use std::path::PathBuf;

use bevy::prelude::World;

pub mod capture;
pub mod contribution;
pub mod export_dxf;
pub mod export_pdf;
pub mod export_png;
pub mod export_receipt;
pub mod export_svg;
pub mod font;
pub mod live;
pub mod live_edges;
pub mod preview;
pub mod scene;
pub mod sheet;

pub use capture::{
    build_drawing_scene, capture_sheet, drawing_normalized_to_world, sheet_paper_to_world,
    sheet_view_from_active_camera,
};
pub use contribution::{
    register_drawing_scene_contributor, ContributedLabel, ContributedLine, ContributedRegion,
    DrawingSceneContributor, DrawingSceneContributors, SceneContribution, SceneScope,
};
pub use export_dxf::sheet_to_dxf;
pub use export_pdf::sheet_to_pdf;
pub use export_png::sheet_to_png;
pub use export_svg::sheet_to_svg;
pub use live::{
    DrawingSceneGizmos, DrawingSceneLiveCache, DrawingSceneLivePlugin, DrawingSceneLiveStats,
};
pub use live_edges::{DrawingSceneLiveEdges, LiveModelEdgeStats};
pub use preview::{DraftingSheetPreviewPlugin, SheetPreviewState};
pub use scene::{
    DrawingPrimitiveId, DrawingPrimitiveRole, DrawingScene, DrawingSceneAnnotation,
    DrawingSceneFinding, DrawingSceneHatch, DrawingSceneLine, DrawingSceneLineBatch,
    DrawingSceneLineSpan,
};
pub use sheet::{DraftingSheet, SheetBounds, SheetHatch, SheetLine, SheetStroke, SheetView};

/// Default architectural drawing scale used by [`export_sheet_to_path`]
/// when the caller does not specify one. `1:50` is the common choice for
/// a single-room / small-house elevation or section in metric arch
/// practice.
pub const DEFAULT_SCALE_DENOMINATOR: f32 = 50.0;
/// Default paper margin around the captured bounds (mm).
pub const DEFAULT_MARGIN_MM: f32 = 10.0;
/// Default raster DPI for [`sheet_to_png`] output.
pub const DEFAULT_PNG_DPI: f32 = 200.0;

/// The normalized scene an export serializes: the active orthographic camera at
/// `scale_denominator` (or the active Draft's scale, or the default) and the
/// active Draft's margin. Exports and parity checks share this one entry point;
/// the live lens builds the same scene with the same view.
pub fn export_drawing_scene(
    world: &World,
    scale_denominator: Option<f32>,
) -> Result<DrawingScene, String> {
    let active_layout = crate::plugins::drafting::active_draft_layout(world);
    let scale = scale_denominator
        .or_else(|| {
            active_layout
                .as_ref()
                .map(|layout| layout.scale_denominator)
        })
        .unwrap_or(DEFAULT_SCALE_DENOMINATOR);
    let margin = active_layout
        .as_ref()
        .map_or(DEFAULT_MARGIN_MM, |layout| layout.margin_mm);
    let view = sheet_view_from_active_camera(world, scale, margin).ok_or_else(|| {
        "no active orthographic camera — drafting requires an ortho view".to_string()
    })?;
    build_drawing_scene(world, &view)
        .ok_or_else(|| "sheet capture returned nothing (no visible geometry?)".to_string())
}

/// Which page extent an export writes.
///
/// `export_drawing` and the `core.export_drawing_*` commands are *view*
/// exports: the page is the drawn content plus margin. `export_drafting_sheet`
/// is the *paper* export: with an active Draft the page is that Draft's paper
/// size (for example A4 landscape) with the content centred on it at the
/// Draft's scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportExtent {
    /// Content bounds plus margin. The page size follows what is drawn.
    #[default]
    ViewContent,
    /// The active Draft's paper size; falls back to [`Self::ViewContent`]
    /// when no Draft is active, because there is then no paper to use.
    DraftPaper,
}

impl ExportExtent {
    /// Stable name used in export receipts.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ViewContent => "view_content",
            Self::DraftPaper => "draft_paper",
        }
    }
}

/// One-call export: capture the current orthographic camera into a
/// paper-mm sheet at `scale_denominator` (or [`DEFAULT_SCALE_DENOMINATOR`]
/// if `None`), choose the writer by file extension, and return normalized name,
/// MIME type and bytes. This path does not access the native filesystem.
pub fn export_sheet_to_bytes(
    world: &World,
    path: PathBuf,
    scale_denominator: Option<f32>,
) -> Result<(PathBuf, &'static str, Vec<u8>), String> {
    let (path, mime, bytes, _) =
        export_sheet(world, path, scale_denominator, ExportExtent::ViewContent)?;
    Ok((path, mime, bytes))
}

/// Serialized sheet plus the content summary computed from the same scene and
/// the generated bytes. The summary is computed once per export.
type SheetExport = (
    PathBuf,
    &'static str,
    Vec<u8>,
    export_receipt::DrawingExportSummary,
);

fn export_sheet(
    world: &World,
    path: PathBuf,
    scale_denominator: Option<f32>,
    extent: ExportExtent,
) -> Result<SheetExport, String> {
    let path = normalize_path(path);
    let active_layout = crate::plugins::drafting::active_draft_layout(world);
    let scene = export_drawing_scene(world, scale_denominator)?;
    let mut sheet = DraftingSheet::from_scene(scene.clone(), scene.view.margin_mm);
    let extent_facts = export_receipt::ExtentFacts::resolve(
        extent,
        active_layout.as_ref(),
        sheet.scale_denominator,
        sheet.bounds,
    );
    if let Some(paper) = extent_facts.page_override() {
        sheet.bounds = sheet.bounds.recentered_with_size(paper);
    }
    let facts = export_receipt::SheetExportFacts::gather(world, &scene, &sheet, extent_facts);

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    let bytes = match ext.as_deref() {
        Some("svg") | Some("svd") => sheet_to_svg(&sheet),
        Some("pdf") => sheet_to_pdf(&sheet),
        Some("dxf") => sheet_to_dxf(&sheet).into_bytes(),
        Some("png") => sheet_to_png(&sheet, DEFAULT_PNG_DPI),
        Some(other) => {
            return Err(format!(
                "unsupported extension '.{other}' for drafting sheet (use svg/pdf/dxf/png)"
            ))
        }
        None => return Err("export path must have an extension (svg/pdf/dxf/png)".to_string()),
    };
    let mime = match ext.as_deref() {
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("dxf") => "image/vnd.dxf",
        _ => "image/svg+xml",
    };
    let format = match ext.as_deref() {
        Some("svd") => "svg",
        Some(other) => other,
        None => "svg",
    };
    let summary = export_receipt::DrawingExportSummary::for_sheet(format, facts, &bytes);
    Ok((path, mime, bytes, summary))
}

/// Native file output and browser download use the same in-memory sheet writer.
/// This is the view export: the page follows the drawn content.
pub fn export_sheet_to_path(
    world: &World,
    path: PathBuf,
    scale_denominator: Option<f32>,
) -> Result<PathBuf, String> {
    export_sheet_to_path_with_extent(world, path, scale_denominator, ExportExtent::ViewContent)
}

/// [`export_sheet_to_path`] with an explicit page [`ExportExtent`].
pub fn export_sheet_to_path_with_extent(
    world: &World,
    path: PathBuf,
    scale_denominator: Option<f32>,
    extent: ExportExtent,
) -> Result<PathBuf, String> {
    let (path, mime, bytes, summary) = export_sheet(world, path, scale_denominator, extent)?;
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = mime;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
        // Register what was actually written, keyed by its canonical path.
        if let Some(registry) = world.get_resource::<export_receipt::DrawingExportRegistry>() {
            registry.register(export_receipt::DrawingExportRecord::for_bytes(
                &path, &bytes, summary,
            ));
        }
    }
    #[cfg(target_arch = "wasm32")]
    let _ = summary;
    #[cfg(target_arch = "wasm32")]
    download_sheet(
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("drawing.svg"),
        mime,
        &bytes,
    )
    .map_err(|e| format!("Browser download failed: {e:?}"))?;
    Ok(path)
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(
    inline_js = "export function download_sheet(name, mime, bytes) { const url = URL.createObjectURL(new Blob([bytes], {type: mime})); const a = document.createElement('a'); a.href = url; a.download = name; a.click(); setTimeout(() => URL.revokeObjectURL(url), 1000); }"
)]
extern "C" {
    #[wasm_bindgen::prelude::wasm_bindgen(catch)]
    fn download_sheet(name: &str, mime: &str, bytes: &[u8]) -> Result<(), wasm_bindgen::JsValue>;
}

#[cfg(all(target_arch = "wasm32", feature = "model-api"))]
pub fn export_sheet_to_data_url(
    world: &World,
    path: PathBuf,
    scale: Option<f32>,
    extent: ExportExtent,
) -> Result<String, String> {
    use base64::Engine as _;
    let (_, mime, bytes, _) = export_sheet(world, path, scale, extent)?;
    Ok(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

fn normalize_path(path: PathBuf) -> PathBuf {
    if path.extension().is_some() {
        path
    } else {
        // Default to SVG for a "looks right on screen" deliverable.
        path.with_extension("svg")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn normalize_path_adds_svg_extension_if_missing() {
        let p = normalize_path(Path::new("/tmp/foo").to_path_buf());
        assert_eq!(p.extension().and_then(|e| e.to_str()), Some("svg"));
    }

    #[test]
    fn normalize_path_preserves_explicit_extension() {
        let p = normalize_path(Path::new("/tmp/foo.pdf").to_path_buf());
        assert_eq!(p.extension().and_then(|e| e.to_str()), Some("pdf"));
    }

    /// Characterizes the live drawing contract — `build_drawing_scene` → pure
    /// `DraftingSheet` layout → the four `sheet_to_*` writers — not the dead
    /// `extract_drawing_geometry`/`DrawingGeometry` path in
    /// `vector_drawing.rs`, which has zero callers outside its own tests.
    ///
    /// Feeds ONE captured sheet into all four exporters and asserts each
    /// format's reported paper size (converted back to mm) agrees with the
    /// others and with `sheet.bounds`, proving they all derive from the
    /// same shared capture rather than four independently hand-built
    /// sheets (as the existing per-format tests do).
    #[test]
    fn capture_sheet_feeds_all_four_exporters_with_consistent_paper_bounds() {
        use bevy::asset::RenderAssetUsages;
        use bevy::mesh::PrimitiveTopology;
        use bevy::prelude::{Assets, GlobalTransform, Mesh, Mesh3d, Vec3, Visibility};

        use crate::capability_registry::CapabilityRegistry;
        use crate::plugins::definition_preview_scene::PreviewOnly;
        use crate::plugins::identity::ElementId;
        use crate::plugins::modeling::generic_factory::PrimitiveFactory;
        use crate::plugins::modeling::primitives::{BoxPrimitive, ShapeRotation};

        let mut world = World::new();
        world.insert_resource(Assets::<Mesh>::default());
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(PrimitiveFactory::<BoxPrimitive>::new());
        world.insert_resource(registry);
        // `capture_sheet`'s subject query filters `Without<PreviewOnly>` and
        // reads `Option<&Visibility>` — both component types must be known
        // to a bare `World::new()` before `try_query_filtered` will resolve,
        // even though no entity here actually carries `PreviewOnly`.
        world.register_component::<PreviewOnly>();

        // A single free-standing triangle is enough to produce classified
        // boundary edges (`collect_classified_visible_edges` needs no
        // indices/normals — a position count divisible by 3 is read as one
        // flat triangle list). The `BoxPrimitive`/`ShapeRotation` pair is
        // only there so the capability registry can capture a snapshot and
        // include the entity as a drawing subject; its shape does not need
        // to match the mesh geometry, since `capture_sheet` reads geometry
        // from `Mesh3d`/`Assets<Mesh>`, not from the primitive component.
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![[-1.0f32, -1.0, 0.0], [1.0, -1.0, 0.0], [0.0, 1.0, 0.0]],
        );
        let mesh_handle = world.resource_mut::<Assets<Mesh>>().add(mesh);
        world.spawn((
            ElementId(1),
            BoxPrimitive {
                centre: Vec3::ZERO,
                half_extents: Vec3::splat(1.0),
            },
            ShapeRotation::default(),
            Mesh3d(mesh_handle),
            GlobalTransform::IDENTITY,
            Visibility::Visible,
        ));

        let view = SheetView {
            eye: Vec3::new(0.0, 0.0, 10.0),
            target: Vec3::ZERO,
            up: Vec3::Y,
            ortho_height_m: 4.0,
            aspect: 1.0,
            scale_denominator: 10.0,
            margin_mm: 5.0,
        };

        let scene = build_drawing_scene(&world, &view)
            .expect("scene builder should project a visible triangle");
        assert!(!scene.lines.is_empty());
        assert!(scene
            .lines
            .iter()
            .all(|line| line.owner == ElementId(1) && line.id.owner == ElementId(1)));
        assert!(scene.lines.iter().all(|line| {
            [line.a, line.b].into_iter().all(|point| {
                point.cmpge(bevy::prelude::Vec2::ZERO).all()
                    && point.cmple(bevy::prelude::Vec2::ONE).all()
            })
        }));
        assert_ne!(scene.source_model_revision, 0);
        let repeated = build_drawing_scene(&world, &view).expect("repeat projection should work");
        assert_eq!(scene.source_model_revision, repeated.source_model_revision);
        assert_eq!(scene.lines[0].id, repeated.lines[0].id);

        let sheet = DraftingSheet::from_scene(scene.clone(), view.margin_mm);
        let compatibility_sheet = capture_sheet(&world, &view)
            .expect("capture_sheet should delegate to the normalized scene");
        assert_eq!(sheet.lines.len(), compatibility_sheet.lines.len());
        assert!((sheet.bounds.min - compatibility_sheet.bounds.min).length() < 1e-4);
        assert!((sheet.bounds.max - compatibility_sheet.bounds.max).length() < 1e-4);
        assert!(
            !sheet.lines.is_empty(),
            "captured sheet should contain the triangle's boundary edges"
        );
        assert!(sheet.bounds.is_valid());
        let width_mm = sheet.bounds.width();
        let height_mm = sheet.bounds.height();

        let svg = String::from_utf8(sheet_to_svg(&sheet)).expect("svg output should be utf8");
        let dxf = sheet_to_dxf(&sheet);
        let pdf = sheet_to_pdf(&sheet);
        let dpi = 96.0;
        let png = sheet_to_png(&sheet, dpi);

        assert!(!svg.is_empty());
        assert!(!dxf.is_empty());
        assert!(!pdf.is_empty());
        assert!(!png.is_empty());

        // SVG viewBox is `0 0 width height` in paper-mm directly.
        let viewbox = svg
            .split("viewBox=\"0 0 ")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .expect("svg should carry a viewBox derived from the captured bounds");
        let mut viewbox_parts = viewbox.split_whitespace();
        let svg_w: f32 = viewbox_parts.next().unwrap().parse().unwrap();
        let svg_h: f32 = viewbox_parts.next().unwrap().parse().unwrap();
        assert!((svg_w - width_mm).abs() < 0.05, "svg width mm mismatch");
        assert!((svg_h - height_mm).abs() < 0.05, "svg height mm mismatch");

        // PDF MediaBox is `0 0 width height` in points (mm * 72 / 25.4).
        let pdf_text = pdf_text(&pdf);
        let mediabox = pdf_text
            .split("/MediaBox [0 0 ")
            .nth(1)
            .and_then(|rest| rest.split(']').next())
            .expect("pdf should carry a MediaBox derived from the captured bounds");
        let mut mediabox_parts = mediabox.split_whitespace();
        let pdf_w_pt: f32 = mediabox_parts.next().unwrap().parse().unwrap();
        let pdf_h_pt: f32 = mediabox_parts.next().unwrap().parse().unwrap();
        let mm_per_pt = 25.4 / 72.0;
        assert!(
            (pdf_w_pt * mm_per_pt - width_mm).abs() < 0.05,
            "pdf width mm mismatch"
        );
        assert!(
            (pdf_h_pt * mm_per_pt - height_mm).abs() < 0.05,
            "pdf height mm mismatch"
        );

        // DXF $EXTMIN/$EXTMAX are the raw (unnormalized) sheet bounds.
        let (ext_min, ext_max) = dxf_extents(&dxf);
        assert!(
            ((ext_max.0 - ext_min.0) - width_mm).abs() < 0.05,
            "dxf width mm mismatch"
        );
        assert!(
            ((ext_max.1 - ext_min.1) - height_mm).abs() < 0.05,
            "dxf height mm mismatch"
        );

        // PNG pixel size is bounds * dpi/25.4, ceiled.
        let png_image =
            image::load_from_memory(&png).expect("sheet_to_png should emit a decodable PNG");
        use image::GenericImageView;
        let (png_w, png_h) = png_image.dimensions();
        let px_per_mm = dpi / 25.4;
        let expected_w = (width_mm * px_per_mm).ceil() as u32;
        let expected_h = (height_mm * px_per_mm).ceil() as u32;
        assert_eq!(png_w, expected_w.max(1), "png width px mismatch");
        assert_eq!(png_h, expected_h.max(1), "png height px mismatch");
    }

    /// The mixed-drawing proof: ONE Draft holding a 3D object plus every
    /// annotation kind must come out of PDF, SVG and DXF with the 3D projection
    /// and each annotation present, all from the same normalized scene.
    #[test]
    fn mixed_draft_exports_projection_and_every_annotation_to_pdf_svg_and_dxf() {
        use bevy::asset::RenderAssetUsages;
        use bevy::mesh::PrimitiveTopology;
        use bevy::prelude::{Assets, GlobalTransform, Mesh, Mesh3d, Vec2, Vec3, Visibility};

        use crate::capability_registry::CapabilityRegistry;
        use crate::plugins::definition_preview_scene::PreviewOnly;
        use crate::plugins::dimension_line::DimensionLineNode;
        use crate::plugins::document_properties::DocumentProperties;
        use crate::plugins::drafting::{
            DimPrimitive, DimensionAnnotationNode, DimensionKind, DimensionStyleRegistry,
            DraftCircle, DraftLine, DraftNode, DraftPolyline, DraftPrimitiveGeometry,
            DraftPrimitiveNode, DraftRectangle, DraftText, DraftingVisibility,
            DraftingWorkspaceState,
        };
        use crate::plugins::identity::ElementId;
        use crate::plugins::modeling::primitives::{BoxPrimitive, ShapeRotation};

        let mut world = World::new();
        world.insert_resource(Assets::<Mesh>::default());
        let mut registry = CapabilityRegistry::default();
        registry.register_factory(
            crate::plugins::modeling::generic_factory::PrimitiveFactory::<BoxPrimitive>::new(),
        );
        world.insert_resource(registry);
        world.insert_resource(DocumentProperties::default());
        world.insert_resource(DimensionStyleRegistry::default());
        world.insert_resource(DraftingVisibility::default());
        world.register_component::<PreviewOnly>();

        // The 3D object: a triangle lying in the Draft's plan view.
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![[-1.0f32, 0.0, -1.0], [1.0, 0.0, -1.0], [0.0, 0.0, 1.0]],
        );
        let mesh_handle = world.resource_mut::<Assets<Mesh>>().add(mesh);
        world.spawn((
            ElementId(1),
            BoxPrimitive {
                centre: Vec3::ZERO,
                half_extents: Vec3::splat(1.0),
            },
            ShapeRotation::default(),
            Mesh3d(mesh_handle),
            GlobalTransform::IDENTITY,
            Visibility::Visible,
        ));

        let primitives = [
            (
                10,
                DraftPrimitiveGeometry::Line(DraftLine {
                    a: Vec2::new(-3.0, 3.0),
                    b: Vec2::new(-2.0, 3.0),
                }),
            ),
            (
                11,
                DraftPrimitiveGeometry::Polyline(DraftPolyline {
                    points: vec![
                        Vec2::new(-3.0, 4.0),
                        Vec2::new(-2.0, 4.5),
                        Vec2::new(-1.0, 4.0),
                    ],
                    closed: false,
                }),
            ),
            (
                12,
                DraftPrimitiveGeometry::Rectangle(DraftRectangle {
                    center: Vec2::new(2.0, 3.5),
                    half_extents: Vec2::new(0.5, 0.25),
                    rotation_rad: 0.0,
                }),
            ),
            (
                13,
                DraftPrimitiveGeometry::Circle(DraftCircle {
                    center: Vec2::new(3.5, 3.5),
                    radius: 0.4,
                }),
            ),
            (
                14,
                DraftPrimitiveGeometry::Text(DraftText {
                    anchor: Vec2::new(0.0, 5.0),
                    content: "SEE-NOTE-7".into(),
                    rotation_rad: 0.0,
                }),
            ),
        ];
        for (id, geometry) in primitives {
            world.spawn((
                ElementId(id),
                DraftPrimitiveNode {
                    geometry,
                    layer: "Default".into(),
                    style_name: "architectural_metric".into(),
                    visible: true,
                },
            ));
        }
        world.spawn((
            ElementId(15),
            DimensionAnnotationNode {
                kind: DimensionKind::Aligned,
                a: Vec3::new(-1.0, 0.0, 2.0),
                b: Vec3::new(1.0, 0.0, 2.0),
                offset: Vec3::new(0.0, 0.0, 0.5),
                style_name: "architectural_metric".into(),
                text_override: Some("DIM-UNIFIED".into()),
                visible: true,
            },
        ));
        world.spawn((
            ElementId(16),
            DimensionLineNode {
                start: Vec3::new(-1.0, 0.0, -2.0),
                end: Vec3::new(1.0, 0.0, -2.0),
                line_point: Vec3::new(0.0, 0.0, -2.5),
                label: Some("DIM-LEGACY".into()),
                ..DimensionLineNode::default()
            },
        ));

        let mut draft = DraftNode::new("Mixed");
        draft.members = (1..=1).chain(10..=16).map(ElementId).collect();
        draft.normalize_and_validate().expect("valid draft");
        world.spawn((ElementId(2), draft));
        let mut workspace = DraftingWorkspaceState::default();
        workspace.select_draft(Some(ElementId(2)));
        world.insert_resource(workspace);

        let view = SheetView {
            eye: Vec3::new(0.0, 10.0, 0.0),
            target: Vec3::ZERO,
            up: Vec3::NEG_Z,
            ortho_height_m: 14.0,
            aspect: 1.0,
            scale_denominator: 50.0,
            margin_mm: 10.0,
        };
        let scene = build_drawing_scene(&world, &view).expect("mixed scene");
        assert!(!scene.lines.is_empty(), "3D projection present");
        assert!(scene.lines.iter().all(|line| line.owner == ElementId(1)));
        let owners: std::collections::BTreeSet<u64> =
            scene.annotations.iter().map(|a| a.owner.0).collect();
        assert_eq!(
            owners,
            (10..=16).collect(),
            "line, polyline, rectangle, circle, text, unified and legacy dimension"
        );
        assert!(
            scene
                .findings
                .iter()
                .all(|f| f.code != "draft.member_missing"),
            "no stale members: {:?}",
            scene.findings
        );

        let sheet = DraftingSheet::from_scene(scene, view.margin_mm);
        let texts: Vec<String> = sheet
            .annotations
            .iter()
            .flatten()
            .filter_map(|prim| match prim {
                DimPrimitive::Text { content, .. } => Some(content.clone()),
                _ => None,
            })
            .collect();
        for expected in ["SEE-NOTE-7", "DIM-UNIFIED"] {
            assert!(
                texts.iter().any(|t| t.contains(expected)),
                "sheet text {expected}"
            );
        }
        // The legacy dimension prints its measured length (2 m between ends).
        assert!(
            texts.iter().any(|t| t.contains('2') && !t.contains("NOTE")),
            "legacy dimension text present in {texts:?}"
        );
        let annotation_segments = sheet
            .annotations
            .iter()
            .flatten()
            .filter(|prim| matches!(prim, DimPrimitive::LineSegment { .. }))
            .count();
        // line + polyline(2) + rectangle(4) + circle(>=8) + two dimensions.
        assert!(
            annotation_segments >= 1 + 2 + 4 + 8 + 2,
            "{annotation_segments}"
        );

        let svg = String::from_utf8(sheet_to_svg(&sheet)).expect("utf8 svg");
        let dxf = sheet_to_dxf(&sheet);
        let pdf = pdf_text(&sheet_to_pdf(&sheet));

        for (format, document) in [("svg", &svg), ("dxf", &dxf), ("pdf", &pdf)] {
            // Every annotation text on the sheet (note, both dimensions) must
            // be present in each serialization.
            for expected in &texts {
                assert!(
                    document.contains(expected.as_str()),
                    "{format} carries {expected}"
                );
            }
        }
        // Every drawn segment (3D projection plus annotations) is serialized.
        let drawn = sheet.lines.len() + annotation_segments;
        let dxf_lines = dxf.lines().filter(|l| l.trim() == "LINE").count();
        assert!(
            dxf_lines >= drawn,
            "dxf LINE entities {dxf_lines} < {drawn}"
        );
        let pdf_segments = pdf.lines().filter(|l| l.ends_with(" l S")).count();
        assert!(
            pdf_segments >= drawn,
            "pdf segments {pdf_segments} < {drawn}"
        );
        let svg_segments = svg.matches("<line").count() + svg.matches("<path").count();
        assert!(svg_segments >= 1, "svg segments");
        assert!(svg.contains("silhouette") || svg.contains("boundary") || svg.contains("crease"));
    }

    /// `sheet_to_pdf` returns raw PDF bytes (binary streams included), so
    /// callers that only need the ASCII header/object text (as this test
    /// does, to read `/MediaBox`) must not require the whole byte stream to
    /// be valid UTF-8. Lossily decode instead.
    fn pdf_text(bytes: &[u8]) -> String {
        String::from_utf8_lossy(bytes).into_owned()
    }

    /// Pull the `$EXTMIN`/`$EXTMAX` (x, y) pairs out of `sheet_to_dxf`'s
    /// text-DXF header. Mirrors the group-code/value line pairing
    /// `write_group` in `drafting/export_dxf.rs` emits.
    fn dxf_extents(dxf: &str) -> ((f32, f32), (f32, f32)) {
        let lines: Vec<&str> = dxf.lines().collect();
        let pair_after = |tag: &str| -> (f32, f32) {
            let idx = lines
                .iter()
                .position(|line| *line == tag)
                .unwrap_or_else(|| panic!("dxf should carry a {tag} header entry"));
            let x: f32 = lines[idx + 2].parse().expect("extent x");
            let y: f32 = lines[idx + 4].parse().expect("extent y");
            (x, y)
        };
        (pair_after("$EXTMIN"), pair_after("$EXTMAX"))
    }
}
