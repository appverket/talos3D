use std::{
    io::{Cursor, Write},
    path::{Path, PathBuf},
};

use base64::Engine;
use bevy::{
    camera::RenderTarget,
    prelude::*,
    render::{
        render_resource::{
            Extent3d, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
        },
        view::screenshot::Screenshot,
    },
};
use image::{codecs::jpeg::JpegEncoder, DynamicImage, RgbImage};
use serde_json::Value;

use crate::capability_registry::{
    CapabilityDescriptor, CapabilityDistribution, CapabilityMaturity, CapabilityRegistryAppExt,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::plugins::document_state::DocumentState;
use crate::plugins::{
    command_registry::{CommandCategory, CommandDescriptor, CommandRegistryAppExt, CommandResult},
    drafting::DraftingWorkspaceState,
    ui::StatusBarData,
};

const STATUS_MESSAGE_DURATION_SECONDS: f32 = 2.0;
const DEFAULT_EXPORT_FILE_STEM: &str = "drawing";
const DEFAULT_OFFSCREEN_SCREENSHOT_WIDTH: u32 = 1600;
const DEFAULT_OFFSCREEN_SCREENSHOT_HEIGHT: u32 = 1000;

/// Capability id for the "2D drafting" extension that surfaces vector-paper
/// output (PDF/SVG) in the UI.
///
/// PNG export stays global — rasterising any viewport is always meaningful.
/// Vector formats are gated because they only make architectural sense when
/// the user is producing a 2D drafting artefact (plans, sections, elevations
/// with dimensions and line-weight conventions); from a shaded 3D view they
/// degrade to "raster wrapped in a PDF envelope", misleading the user about
/// what they will get.
pub const DRAFTING_CAPABILITY_ID: &str = "drafting";

pub struct DrawingExportPlugin;

impl Plugin for DrawingExportPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ViewportExportState>()
            .init_resource::<crate::plugins::drafting_sheet::export_receipt::DrawingExportRegistry>()
            .init_resource::<PrimaryWindowPresentation>()
            .add_systems(Update, track_primary_window_presentation)
            .add_systems(
                Update,
                (
                    suppress_overlays_during_viewport_export,
                    process_pending_viewport_export,
                )
                    .chain()
                    .after(crate::plugins::egui_chrome::EguiChromeSystems),
            )
            .register_capability(
                CapabilityDescriptor::new(DRAFTING_CAPABILITY_ID, "2D Drafting")
                    .with_description(
                        "Vector-paper output and drafting annotations \
                     (PDF/SVG export, dimensions, guide lines). \
                     Turn on for plan/section/elevation work; leave off for \
                     pure 3D modelling.",
                    )
                    .with_distribution(CapabilityDistribution::Bundled)
                    .with_maturity(CapabilityMaturity::Stable),
            )
            .register_command(
                CommandDescriptor {
                    id: "core.export_drawing".to_string(),
                    label: "Export Drawing...".to_string(),
                    description:
                        "Export the current drawing viewport as PNG, or as PDF/SVG/DXF in drafting mode."
                            .to_string(),
                    category: CommandCategory::File,
                    parameters: Some(export_path_schema(None)),
                    version: 1,
                    default_shortcut: Some("Ctrl/Cmd+Shift+E".to_string()),
                    icon: Some("icon.export".to_string()),
                    hint: Some(
                        "Export the cropped drawing viewport as PNG, or a drafting sheet in Paper Drawing mode"
                            .to_string(),
                    ),
                    requires_selection: false,
                    show_in_menu: true,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                execute_export_drawing,
            )
            .register_command(
                CommandDescriptor {
                    id: "core.export_drawing_png".to_string(),
                    label: "Export Drawing as PNG...".to_string(),
                    description: "Export the current drawing viewport as a PNG image.".to_string(),
                    category: CommandCategory::File,
                    parameters: Some(export_path_schema(Some(ViewportExportFormat::Raster(image::ImageFormat::Png)))),
                    version: 1,
                    default_shortcut: None,
                    icon: Some("icon.export".to_string()),
                    hint: Some("Export the cropped drawing viewport as PNG".to_string()),
                    requires_selection: false,
                    show_in_menu: true,
                    activates_tool: None,
                    // PNG is always legitimate — rasterising a shaded 3D view
                    // is not misleading, so leave it ungated.
                    capability_id: None,
                },
                execute_export_drawing_png,
            )
            .register_command(
                CommandDescriptor {
                    id: "core.export_drawing_pdf".to_string(),
                    label: "Export Blueprint PDF...".to_string(),
                    description:
                        "Export a black-and-white architectural drafting sheet as a PDF document."
                            .to_string(),
                    category: CommandCategory::File,
                    parameters: Some(export_path_schema(Some(ViewportExportFormat::Pdf))),
                    version: 1,
                    default_shortcut: None,
                    icon: Some("icon.export".to_string()),
                    hint: Some(
                        "Export a black-and-white Paper Drawing sheet as PDF".to_string(),
                    ),
                    requires_selection: false,
                    show_in_menu: true,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                execute_export_drawing_pdf,
            )
            .register_command(
                CommandDescriptor {
                    id: "core.export_drawing_svg".to_string(),
                    label: "Export Drawing as SVG...".to_string(),
                    description: "Export the current drawing viewport as an SVG document."
                        .to_string(),
                    category: CommandCategory::File,
                    parameters: Some(export_path_schema(Some(ViewportExportFormat::Svg))),
                    version: 1,
                    default_shortcut: None,
                    icon: Some("icon.export".to_string()),
                    hint: Some("Export the cropped drawing viewport as SVG".to_string()),
                    requires_selection: false,
                    show_in_menu: true,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                execute_export_drawing_svg,
            )
            .register_command(
                CommandDescriptor {
                    id: "core.export_drawing_dxf".to_string(),
                    label: "Export Drawing as DXF...".to_string(),
                    description: "Export the current drawing viewport as a DXF file (AC1027)."
                        .to_string(),
                    category: CommandCategory::File,
                    parameters: Some(export_path_schema(Some(ViewportExportFormat::Dxf))),
                    version: 1,
                    default_shortcut: None,
                    icon: Some("icon.export".to_string()),
                    hint: Some("Export the cropped drawing viewport as DXF".to_string()),
                    requires_selection: false,
                    show_in_menu: true,
                    activates_tool: None,
                    capability_id: Some(DRAFTING_CAPABILITY_ID.to_string()),
                },
                execute_export_drawing_dxf,
            );
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ViewportExportFormat {
    Raster(image::ImageFormat),
    Pdf,
    Svg,
    Dxf,
}

impl ViewportExportFormat {
    /// Canonical file extension for this format.
    pub(crate) fn default_extension(self) -> &'static str {
        match self {
            Self::Raster(image::ImageFormat::Png) => "png",
            Self::Pdf => "pdf",
            Self::Svg => "svg",
            Self::Dxf => "dxf",
            Self::Raster(other) => other.extensions_str().first().copied().unwrap_or("png"),
        }
    }
}

pub(crate) fn pdf_export_available_for_drafting(state: &DraftingWorkspaceState) -> bool {
    state.is_active()
}

pub(crate) fn pdf_export_available(world: &World) -> bool {
    world
        .get_resource::<DraftingWorkspaceState>()
        .map(pdf_export_available_for_drafting)
        .unwrap_or(false)
}

pub(crate) fn require_pdf_export_available(world: &World) -> Result<(), String> {
    if pdf_export_available(world) {
        Ok(())
    } else {
        Err(
            "PDF drawing export is only available in Drafting. Enable View > Drafting, then export again."
                .to_string(),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingViewportExportStage {
    FlushUiFrame,
    CaptureNextFrame,
}

impl PendingViewportExportStage {
    fn advance(self) -> Option<Self> {
        match self {
            Self::FlushUiFrame => Some(Self::CaptureNextFrame),
            Self::CaptureNextFrame => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ViewportExportScope {
    Viewport,
    /// Whole-window capture; only constructed by the model-api screenshot path.
    #[cfg_attr(not(feature = "model-api"), allow(dead_code))]
    AppWindow,
}

#[cfg(feature = "model-api")]
type MemoryCapture =
    std::sync::Arc<std::sync::Mutex<Option<tokio::sync::oneshot::Sender<Result<String, String>>>>>;

#[derive(Debug, Clone)]
pub(crate) struct PendingViewportExport {
    #[cfg(feature = "model-api")]
    memory_result: Option<MemoryCapture>,
    path: PathBuf,
    stage: PendingViewportExportStage,
    scope: ViewportExportScope,
}

#[derive(Component, Debug, Clone, Copy)]
struct OffscreenViewportExportCamera;

#[derive(Debug, Clone)]
struct ViewportExportCleanup {
    camera_entity: Entity,
    render_target: Handle<Image>,
}

/// Marks a derived overlay entity that must not appear in a clean viewport
/// export. Use it for interaction feedback that is drawn as real geometry
/// rather than as a gizmo — the model is the evidence, the highlight is not.
#[derive(Component, Debug, Clone, Copy)]
pub struct HiddenDuringViewportExport;

/// Whether the OS is actually presenting the primary window.
///
/// A hidden or fully occluded window (notably the disposable windows of
/// `with_test_instance`) never presents its swapchain, so a capture that reads
/// the presented primary window comes back black. That is a capture
/// limitation, not a rendering defect, and must be reported as such.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PrimaryWindowPresentation {
    pub(crate) occluded: bool,
}

/// Message returned instead of an all-black capture when the window is not
/// being presented.
pub(crate) const WINDOW_NOT_PRESENTED_MESSAGE: &str =
    "window not presented; capture unavailable in headless/hidden test instance \
     (the primary window is hidden or occluded, so its swapchain is not presented)";

fn track_primary_window_presentation(
    mut occlusion: MessageReader<bevy::window::WindowOccluded>,
    primary: Query<Entity, With<bevy::window::PrimaryWindow>>,
    mut state: ResMut<PrimaryWindowPresentation>,
) {
    let Ok(primary) = primary.single() else {
        return;
    };
    for event in occlusion.read().filter(|event| event.window == primary) {
        state.occluded = event.occluded;
    }
}

/// Reason a capture that reads the presented primary window cannot succeed,
/// or `None` when the window is presenting.
pub(crate) fn primary_window_capture_unavailable(world: &mut World) -> Option<&'static str> {
    let occluded = world
        .get_resource::<PrimaryWindowPresentation>()
        .is_some_and(|state| state.occluded);
    let mut windows = world.try_query_filtered::<&Window, With<bevy::window::PrimaryWindow>>()?;
    let hidden = windows.iter(world).any(|window| !window.visible);
    (occluded || hidden).then_some(WINDOW_NOT_PRESENTED_MESSAGE)
}

/// Frames the viewport stays free of interaction overlays after a capture is
/// dispatched: the renderer resolves the image some frames later, and systems
/// that rebuild overlays from state (selection highlight) would otherwise put
/// them straight back into the image the moment `pending` is cleared.
const CAPTURE_SUPPRESSION_TAIL_FRAMES: u8 = 5;

#[derive(Resource, Debug, Default, Clone)]
pub(crate) struct ViewportExportState {
    pub(crate) pending: Option<PendingViewportExport>,
    /// Remaining frames of overlay suppression after a viewport capture was
    /// dispatched.
    pub(crate) suppress_tail: u8,
}

impl ViewportExportState {
    pub(crate) fn ui_suppressed(&self) -> bool {
        self.suppress_tail > 0
            || matches!(
                self.pending.as_ref().map(|pending| pending.scope),
                Some(ViewportExportScope::Viewport)
            )
    }

    /// Advance one frame. Returns the export ready to be dispatched, if any,
    /// keeping overlays suppressed for the frames the capture is in flight.
    fn take_ready_pending(&mut self) -> Option<PendingViewportExport> {
        self.suppress_tail = self.suppress_tail.saturating_sub(1);
        let mut pending = self.pending.take()?;
        if let Some(next_stage) = pending.stage.advance() {
            pending.stage = next_stage;
            self.pending = Some(pending);
            return None;
        }
        if pending.scope == ViewportExportScope::Viewport {
            self.suppress_tail = CAPTURE_SUPPRESSION_TAIL_FRAMES;
        }
        Some(pending)
    }

    pub(crate) fn annotation_overlays_suppressed(&self) -> bool {
        matches!(
            self.pending
                .as_ref()
                .map(|pending| (pending.scope, pending.stage)),
            Some((
                ViewportExportScope::Viewport,
                PendingViewportExportStage::FlushUiFrame
            ))
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ViewportCapture {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    window_width: f32,
    window_height: f32,
}

impl ViewportCapture {
    pub(crate) fn from_window_and_inset(
        window: &bevy::window::Window,
        inset: &crate::plugins::cursor::ViewportUiInset,
    ) -> Option<Self> {
        let window_width = window.width();
        let window_height = window.height();
        if window_width <= 0.0 || window_height <= 0.0 {
            return None;
        }

        let left = inset.left.clamp(0.0, window_width);
        let top = inset.top.clamp(0.0, window_height);
        let right = inset.right.clamp(0.0, window_width - left);
        let bottom = inset.bottom.clamp(0.0, window_height - top);
        let width = (window_width - left - right).max(1.0);
        let height = (window_height - top - bottom).max(1.0);

        Some(Self {
            left,
            top,
            width,
            height,
            window_width,
            window_height,
        })
    }

    pub(crate) fn image_bounds(
        self,
        image_width: u32,
        image_height: u32,
    ) -> Option<(u32, u32, u32, u32)> {
        if image_width == 0 || image_height == 0 {
            return None;
        }

        let scale_x = image_width as f32 / self.window_width.max(1.0);
        let scale_y = image_height as f32 / self.window_height.max(1.0);
        let left = (self.left * scale_x)
            .floor()
            .clamp(0.0, image_width as f32 - 1.0) as u32;
        let top = (self.top * scale_y)
            .floor()
            .clamp(0.0, image_height as f32 - 1.0) as u32;
        let right = ((self.left + self.width) * scale_x)
            .ceil()
            .clamp(left as f32 + 1.0, image_width as f32) as u32;
        let bottom = ((self.top + self.height) * scale_y)
            .ceil()
            .clamp(top as f32 + 1.0, image_height as f32) as u32;
        Some((left, top, right - left, bottom - top))
    }
}

#[cfg(feature = "model-api")]
pub(crate) fn default_drawing_export_path() -> String {
    "/tmp/talos_drawing.png".to_string()
}

pub(crate) fn capture_viewport(world: &World) -> Option<ViewportCapture> {
    let inset = world.get_resource::<crate::plugins::cursor::ViewportUiInset>()?;
    let mut window_query =
        world.try_query_filtered::<&bevy::window::Window, With<bevy::window::PrimaryWindow>>()?;
    let window = window_query.single(world).ok()?;
    ViewportCapture::from_window_and_inset(window, inset)
}

pub(crate) fn normalize_export_path(path: PathBuf) -> PathBuf {
    if path.extension().is_some() {
        path
    } else {
        path.with_extension("png")
    }
}

pub(crate) fn viewport_export_format_from_path(
    path: &Path,
) -> Result<ViewportExportFormat, String> {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase());
    match extension.as_deref() {
        None => Ok(ViewportExportFormat::Raster(image::ImageFormat::Png)),
        Some("pdf") => Ok(ViewportExportFormat::Pdf),
        Some("svg") | Some("svd") => Ok(ViewportExportFormat::Svg),
        Some("dxf") => Ok(ViewportExportFormat::Dxf),
        _ => image::ImageFormat::from_path(path)
            .map(ViewportExportFormat::Raster)
            .map_err(|_| {
                format!(
                    "Unsupported export format for '{}'. Use PNG, PDF, SVG, or DXF.",
                    path.display()
                )
            }),
    }
}

pub fn export_drawing_now(world: &mut World) -> Result<Option<PathBuf>, String> {
    export_drawing_now_with_format(world, None)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn export_drawing_now_with_format(
    world: &mut World,
    preferred_format: Option<ViewportExportFormat>,
) -> Result<Option<PathBuf>, String> {
    let format = preferred_format.unwrap_or(ViewportExportFormat::Svg);
    let name = default_export_file_name(None, Some(format));
    export_drawing_to_path(world, PathBuf::from(name)).map(Some)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn export_drawing_now_with_format(
    world: &mut World,
    preferred_format: Option<ViewportExportFormat>,
) -> Result<Option<PathBuf>, String> {
    if matches!(preferred_format, Some(ViewportExportFormat::Pdf)) {
        require_pdf_export_available(world)?;
    }

    let current_path = world.resource::<DocumentState>().current_path.clone();
    let mut dialog = rfd::AsyncFileDialog::new();
    dialog = match preferred_format {
        Some(ViewportExportFormat::Raster(image::ImageFormat::Png)) => dialog
            .add_filter("PNG Image", &["png"])
            .set_file_name(default_export_file_name(
                current_path.as_deref(),
                Some(ViewportExportFormat::Raster(image::ImageFormat::Png)),
            )),
        Some(ViewportExportFormat::Pdf) => dialog
            .add_filter("PDF Document", &["pdf"])
            .set_file_name(default_export_file_name(
                current_path.as_deref(),
                Some(ViewportExportFormat::Pdf),
            )),
        Some(ViewportExportFormat::Svg) => dialog
            .add_filter("SVG Drawing", &["svg"])
            .set_file_name(default_export_file_name(
                current_path.as_deref(),
                Some(ViewportExportFormat::Svg),
            )),
        Some(ViewportExportFormat::Dxf) => dialog
            .add_filter("DXF Drawing", &["dxf"])
            .set_file_name(default_export_file_name(
                current_path.as_deref(),
                Some(ViewportExportFormat::Dxf),
            )),
        Some(ViewportExportFormat::Raster(other)) => dialog
            .add_filter("Drawing Export", &[other.extensions_str()[0]])
            .set_file_name(default_export_file_name(
                current_path.as_deref(),
                Some(ViewportExportFormat::Raster(other)),
            )),
        None => {
            let dialog = if pdf_export_available(world) {
                dialog
                    .add_filter("Drawing Export", &["png", "pdf", "svg", "dxf"])
                    .add_filter("PDF Document", &["pdf"])
            } else {
                dialog.add_filter("Drawing Export", &["png", "svg", "dxf"])
            };
            dialog
                .add_filter("PNG Image", &["png"])
                .add_filter("SVG Drawing", &["svg"])
                .add_filter("DXF Drawing", &["dxf"])
                .set_file_name(default_export_file_name(current_path.as_deref(), None))
        }
    };
    if let Some(ref path) = current_path {
        if let Some(parent) = path.parent() {
            dialog = dialog.set_directory(parent);
        }
    }

    crate::plugins::native_dialog::request(
        world,
        async move {
            dialog
                .save_file()
                .await
                .map(|file| file.path().to_path_buf())
        },
        |world, path| {
            if let Some(path) = path {
                let message = match export_drawing_to_path(world, path) {
                    Ok(path) => format!("Exported {}", path.display()),
                    Err(error) => format!("Export failed: {error}"),
                };
                if let Some(mut status) =
                    world.get_resource_mut::<crate::plugins::ui::StatusBarData>()
                {
                    status.set_feedback(message, 5.0);
                }
            }
        },
    )?;
    Ok(None)
}

pub fn export_drawing_to_path(world: &mut World, path: PathBuf) -> Result<PathBuf, String> {
    crate::plugins::document_state::require_editable(world)?;
    let path = normalize_export_path(path);
    let format = viewport_export_format_from_path(&path)?;
    if matches!(format, ViewportExportFormat::Pdf) {
        require_pdf_export_available(world)?;
    }
    // Vector formats go through the PP69 paper-mm DraftingSheet
    // pipeline so that output is unit-consistent and free of viewport
    // chrome. PNG also goes through the sheet when an orthographic
    // camera is active, falling back to the legacy viewport-screenshot
    // raster path when drafting is not well-defined (e.g. the user is
    // in a perspective 3D view and just wants a snapshot).
    let active_ortho_view = crate::plugins::drafting_sheet::sheet_view_from_active_camera(
        world,
        crate::plugins::drafting_sheet::DEFAULT_SCALE_DENOMINATOR,
        crate::plugins::drafting_sheet::DEFAULT_MARGIN_MM,
    )
    .is_some();
    match format {
        ViewportExportFormat::Svg | ViewportExportFormat::Pdf | ViewportExportFormat::Dxf => {
            export_sheet_drawing(world, &path)?;
        }
        ViewportExportFormat::Raster(image::ImageFormat::Png) if active_ortho_view => {
            export_sheet_drawing(world, &path)?;
        }
        ViewportExportFormat::Raster(_) => {
            queue_viewport_export(world, &path)?;
        }
    }
    Ok(path)
}

fn export_sheet_drawing(world: &World, path: &Path) -> Result<(), String> {
    crate::plugins::drafting_sheet::export_sheet_to_path(world, path.to_path_buf(), None)
        .map(|_| ())
}

pub(crate) fn queue_viewport_export(world: &mut World, path: &Path) -> Result<(), String> {
    crate::plugins::document_state::require_editable(world)?;
    queue_screenshot_export(
        world,
        path,
        ViewportExportScope::Viewport,
        #[cfg(feature = "model-api")]
        None,
    )
}

#[cfg(feature = "model-api")]
pub(crate) fn queue_app_window_export(world: &mut World, path: &Path) -> Result<(), String> {
    crate::plugins::document_state::require_editable(world)?;
    queue_screenshot_export(
        world,
        path,
        ViewportExportScope::AppWindow,
        #[cfg(feature = "model-api")]
        None,
    )
}

#[cfg(all(feature = "model-api", target_arch = "wasm32"))]
pub(crate) fn queue_memory_screenshot(
    world: &mut World,
    include_ui: bool,
    response: tokio::sync::oneshot::Sender<Result<String, String>>,
) {
    let result = std::sync::Arc::new(std::sync::Mutex::new(Some(response)));
    let scope = if include_ui {
        ViewportExportScope::AppWindow
    } else {
        ViewportExportScope::Viewport
    };
    if let Err(error) = queue_screenshot_export(
        world,
        Path::new("browser-memory.png"),
        scope,
        Some(result.clone()),
    ) {
        if let Some(sender) = result.lock().unwrap().take() {
            let _ = sender.send(Err(error));
        }
    }
}

/// Whether this capture reads the presented primary window (as opposed to an
/// offscreen render target, which works in a hidden window).
fn captures_presented_primary_window(world: &World, scope: ViewportExportScope) -> bool {
    scope == ViewportExportScope::AppWindow
        || world
            .get_resource::<crate::plugins::drafting::DraftingWorkspaceState>()
            .is_some_and(|state| state.is_active())
        || cfg!(all(target_arch = "wasm32", feature = "webgl2"))
}

fn queue_screenshot_export(
    world: &mut World,
    path: &Path,
    scope: ViewportExportScope,
    #[cfg(feature = "model-api")] memory_result: Option<MemoryCapture>,
) -> Result<(), String> {
    let _ = viewport_export_format_from_path(path)?;
    if world.resource::<ViewportExportState>().pending.is_some() {
        return Err("A viewport export is already in progress.".to_string());
    }
    if captures_presented_primary_window(world, scope) {
        if let Some(reason) = primary_window_capture_unavailable(world) {
            return Err(reason.to_string());
        }
    }
    #[cfg(feature = "model-api")]
    let writes_file = memory_result.is_none();
    #[cfg(not(feature = "model-api"))]
    let writes_file = true;
    if writes_file {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
        // Parent existence is not write permission (notably in a native app
        // sandbox). Check this exact destination before starting GPU work, so
        // an impossible export does not become a minute-long file poll.
        let probe = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|e| format!("Screenshot destination is not writable: {e}"))?;
        drop(probe);
        std::fs::remove_file(path).map_err(|e| e.to_string())?;
    }
    world.resource_mut::<ViewportExportState>().pending = Some(PendingViewportExport {
        #[cfg(feature = "model-api")]
        memory_result,
        path: path.to_path_buf(),
        stage: PendingViewportExportStage::FlushUiFrame,
        scope,
    });
    Ok(())
}

/// Hide interaction overlays while a **viewport** export is in flight.
/// Canonical DrawingScene lines are model evidence and remain visible.
///
/// `take_screenshot` is the harness's evidence channel: agents accept or reject
/// a model by looking at what it returns. The viewport also carries manipulator
/// gizmos — the pivot diamond, the rotate ring, selection grips, the compass —
/// and in a still image those are indistinguishable from the model. A dark
/// pivot diamond parked on a ridge reads exactly like a hole in the roof, and
/// deleting roof members to find the cause never changes it, because it was
/// never geometry. Evidence must not contain the instrument.
///
/// App-window captures (`include_ui: true`) deliberately keep them: that scope
/// means "show me the application", where the overlays are the subject.
///
/// Not every overlay is a gizmo: highlights that need a shader — the selected
/// face's stipple raster, for one — are real meshes. They are still instrument
/// rather than model, so they carry [`HiddenDuringViewportExport`] and are
/// hidden by the same countdown.
///
/// The countdown covers the frames between dispatching the capture and the
/// renderer actually resolving it; restoring immediately would put the overlays
/// back before the image is taken.
fn suppress_overlays_during_viewport_export(
    export_state: Res<ViewportExportState>,
    mut config_store: ResMut<GizmoConfigStore>,
    mut overlay_query: Query<&mut Visibility, With<HiddenDuringViewportExport>>,
    mut saved: Local<Vec<(std::any::TypeId, bool)>>,
    mut saved_overlays: Local<bool>,
    mut grace: Local<u8>,
) {
    const GRACE_FRAMES: u8 = 4;

    if export_state.ui_suppressed() {
        *grace = GRACE_FRAMES;
        // Re-hide every frame rather than latching on the first: an overlay
        // spawned mid-capture — a face selected while the export is in flight —
        // would otherwise miss the one-shot hide and land in the image.
        *saved_overlays = true;
        for mut visibility in &mut overlay_query {
            if *visibility != Visibility::Hidden {
                *visibility = Visibility::Hidden;
            }
        }
        if saved.is_empty() {
            for (type_id, config, _) in config_store.iter_mut() {
                if *type_id
                    == std::any::TypeId::of::<crate::plugins::drafting_sheet::DrawingSceneGizmos>()
                {
                    continue;
                }
                saved.push((*type_id, config.enabled));
                config.enabled = false;
            }
        }
        return;
    }

    if saved.is_empty() && !*saved_overlays {
        return;
    }
    if *grace > 0 {
        *grace -= 1;
        return;
    }
    if *saved_overlays {
        *saved_overlays = false;
        for mut visibility in &mut overlay_query {
            // Overlays attached to a source must continue to honor its visibility.
            *visibility = Visibility::Inherited;
        }
    }
    for (type_id, config, _) in config_store.iter_mut() {
        if let Some((_, was_enabled)) = saved.iter().find(|(id, _)| id == type_id) {
            config.enabled = *was_enabled;
        }
    }
    saved.clear();
}

fn process_pending_viewport_export(world: &mut World) {
    let pending = {
        let Some(mut export_state) = world.get_resource_mut::<ViewportExportState>() else {
            return;
        };
        let Some(pending) = export_state.take_ready_pending() else {
            return;
        };
        pending
    };

    let viewport_capture = match pending.scope {
        ViewportExportScope::Viewport => capture_viewport(world),
        ViewportExportScope::AppWindow => None,
    };
    // WebGL captures the presented framebuffer reliably; the secondary image
    // camera may return an unrendered black target on that backend. Crop the
    // same window capture used by include_ui=true to the actual viewport.
    // Drafting text is Bevy UI attached to the primary camera; a secondary
    // image camera would silently omit it. Capture the presented viewport.
    let drafting_active = world
        .get_resource::<crate::plugins::drafting::DraftingWorkspaceState>()
        .is_some_and(|state| state.is_active());
    if pending.scope == ViewportExportScope::Viewport
        && !drafting_active
        && !cfg!(all(target_arch = "wasm32", feature = "webgl2"))
    {
        if let Err(error) =
            queue_offscreen_viewport_screenshot(world, pending.clone(), viewport_capture)
        {
            error!(
                "Offscreen viewport export '{}' could not be prepared: {error}; falling back to primary-window capture",
                pending.path.display()
            );
        } else {
            return;
        }
    }
    world
        .commands()
        .spawn(Screenshot::primary_window())
        .observe(save_viewport_export_to_disk_with_cleanup(
            pending.path,
            viewport_capture,
            None,
            #[cfg(feature = "model-api")]
            pending.memory_result,
        ));
    world.flush();
}

fn queue_offscreen_viewport_screenshot(
    world: &mut World,
    pending: PendingViewportExport,
    viewport_capture: Option<ViewportCapture>,
) -> Result<(), String> {
    let size = offscreen_screenshot_size(viewport_capture);
    let (camera, transform, projection) = active_orbit_camera_snapshot(world)?;
    let render_target = create_offscreen_render_target(world, size)?;
    let clear_color = world
        .get_resource::<ClearColor>()
        .map_or(Color::BLACK, |clear_color| clear_color.0);

    let mut camera = camera;
    camera.viewport = None;
    camera.order = camera.order.saturating_sub(100);
    // The export camera is another presentation of the active viewport, not a
    // second styling authority. In particular, Drafting's white paper surface
    // must survive screenshot/PDF proof capture unchanged.
    camera.clear_color = ClearColorConfig::Custom(clear_color);

    let camera_entity = world
        .spawn((
            Camera3d::default(),
            camera,
            RenderTarget::Image(render_target.clone().into()),
            transform,
            projection,
            OffscreenViewportExportCamera,
        ))
        .id();

    world
        .commands()
        .spawn(Screenshot::image(render_target.clone()))
        .observe(save_viewport_export_to_disk_with_cleanup(
            pending.path,
            None,
            Some(ViewportExportCleanup {
                camera_entity,
                render_target,
            }),
            #[cfg(feature = "model-api")]
            pending.memory_result,
        ));
    world.flush();
    Ok(())
}

fn offscreen_screenshot_size(viewport_capture: Option<ViewportCapture>) -> UVec2 {
    let Some(capture) = viewport_capture else {
        return UVec2::new(
            DEFAULT_OFFSCREEN_SCREENSHOT_WIDTH,
            DEFAULT_OFFSCREEN_SCREENSHOT_HEIGHT,
        );
    };
    UVec2::new(
        (capture.width.round() as u32).clamp(1, 4096),
        (capture.height.round() as u32).clamp(1, 4096),
    )
}

fn active_orbit_camera_snapshot(
    world: &mut World,
) -> Result<(Camera, Transform, Projection), String> {
    let mut query = world
        .try_query::<(
            &Camera,
            &Transform,
            &Projection,
            &crate::plugins::camera::OrbitCamera,
        )>()
        .ok_or_else(|| "Orbit camera components are not registered".to_string())?;
    query
        .iter(world)
        .find(|(camera, _, _, _)| camera.is_active)
        .map(|(camera, transform, projection, _)| (camera.clone(), *transform, projection.clone()))
        .ok_or_else(|| "No active orbit camera is available for offscreen capture".to_string())
}

fn create_offscreen_render_target(world: &mut World, size: UVec2) -> Result<Handle<Image>, String> {
    let mut images = world
        .get_resource_mut::<Assets<Image>>()
        .ok_or_else(|| "Assets<Image> resource is not available".to_string())?;
    let extent = Extent3d {
        width: size.x.max(1),
        height: size.y.max(1),
        depth_or_array_layers: 1,
    };
    let mut image = Image {
        texture_descriptor: TextureDescriptor {
            label: Some("talos3d_mcp_offscreen_screenshot"),
            size: extent,
            dimension: TextureDimension::D2,
            format: TextureFormat::Bgra8UnormSrgb,
            mip_level_count: 1,
            sample_count: 1,
            usage: TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_DST
                | TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        },
        ..default()
    };
    image.resize(extent);
    Ok(images.add(image))
}

fn save_viewport_export_to_disk_with_cleanup(
    path: PathBuf,
    viewport_capture: Option<ViewportCapture>,
    cleanup: Option<ViewportExportCleanup>,
    #[cfg(feature = "model-api")] memory_result: Option<MemoryCapture>,
) -> impl FnMut(
    bevy::prelude::On<bevy::render::view::screenshot::ScreenshotCaptured>,
    Commands,
    ResMut<Assets<Image>>,
) {
    move |screenshot_captured, mut commands, mut images| {
        let img = screenshot_captured.image.clone();
        let source_format = img.texture_descriptor.format;
        let result = match img.try_into_dynamic() {
            Ok(dynamic) => {
                let mut rgb = crop_dynamic_to_viewport(dynamic, viewport_capture);
                if is_linear_texture_format(source_format) {
                    encode_linear_to_srgb(&mut rgb);
                }
                if let Some(warning) = screenshot_quality_warning(&rgb) {
                    error!("Drawing capture is not valid visual evidence: {warning}");
                }
                #[cfg(feature = "model-api")]
                if memory_result.is_some() {
                    encode_memory_screenshot(&rgb)
                } else {
                    write_rgb_to_path(&path, &rgb).map(|_| path.to_string_lossy().to_string())
                }
                #[cfg(not(feature = "model-api"))]
                write_rgb_to_path(&path, &rgb).map(|_| path.to_string_lossy().to_string())
            }
            Err(error) => Err(format!("Screenshot format cannot be understood: {error}")),
        };
        if let Err(error) = &result {
            error!(
                "Cannot capture drawing export '{}': {error}",
                path.display()
            );
        }
        #[cfg(feature = "model-api")]
        if let Some(memory_result) = &memory_result {
            if let Some(sender) = memory_result.lock().unwrap().take() {
                let _ = sender.send(result);
            }
        }
        if let Some(cleanup) = cleanup.clone() {
            commands.entity(cleanup.camera_entity).despawn();
            images.remove(cleanup.render_target.id());
        }
    }
}

/// Whether the captured swapchain pixels are already in the sRGB transfer
/// function. Linear formats store gamma-decoded values and must be re-encoded
/// before being handed to a viewer that expects sRGB.
#[cfg(feature = "model-api")]
fn encode_memory_screenshot(rgb: &RgbImage) -> Result<String, String> {
    use base64::Engine;
    if let Some(warning) = screenshot_quality_warning(rgb) {
        return Err(format!(
            "Screenshot is not valid visual evidence: {warning}"
        ));
    }
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(rgb.clone())
        .write_to(&mut bytes, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    if bytes.get_ref().len() > 12 * 1024 * 1024 {
        return Err("Screenshot exceeds inline MCP image limit".into());
    }
    Ok(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes.into_inner())
    ))
}

fn is_linear_texture_format(format: TextureFormat) -> bool {
    matches!(
        format,
        TextureFormat::Rgba8Unorm | TextureFormat::Bgra8Unorm
    )
}

/// Apply the sRGB OETF (linear → encoded) to every channel of `rgb`.
///
/// Bevy's screenshot system returns the raw swapchain bytes. On surfaces whose
/// format lacks the `Srgb` suffix (e.g. `Bgra8Unorm`), those bytes are still in
/// the linear working space the tonemapper wrote, so saving them to a PNG
/// without encoding produces an image that looks roughly two stops darker than
/// what the display shows. Image viewers (and the `image` crate's PNG encoder)
/// assume 8-bit RGB is sRGB, so we apply the standard OETF here.
fn encode_linear_to_srgb(rgb: &mut RgbImage) {
    let table = build_linear_to_srgb_lut();
    for pixel in rgb.pixels_mut() {
        pixel[0] = table[pixel[0] as usize];
        pixel[1] = table[pixel[1] as usize];
        pixel[2] = table[pixel[2] as usize];
    }
}

fn build_linear_to_srgb_lut() -> [u8; 256] {
    let mut lut = [0u8; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        let linear = (i as f32) / 255.0;
        let srgb = if linear <= 0.003_130_8 {
            linear * 12.92
        } else {
            1.055 * linear.powf(1.0 / 2.4) - 0.055
        };
        *slot = (srgb * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    lut
}

fn crop_dynamic_to_viewport(
    dynamic: DynamicImage,
    viewport_capture: Option<ViewportCapture>,
) -> RgbImage {
    let mut rgb = dynamic.to_rgb8();
    if let Some(bounds) =
        viewport_capture.and_then(|capture| capture.image_bounds(rgb.width(), rgb.height()))
    {
        rgb = image::imageops::crop_imm(&rgb, bounds.0, bounds.1, bounds.2, bounds.3).to_image();
    }
    rgb
}

fn write_rgb_to_path(path: &Path, rgb: &RgbImage) -> Result<(), String> {
    match viewport_export_format_from_path(path)? {
        ViewportExportFormat::Raster(format) => rgb
            .save_with_format(path, format)
            .map_err(|error| error.to_string()),
        ViewportExportFormat::Svg => {
            let document = svg_document(rgb)?;
            std::fs::write(path, document).map_err(|error| error.to_string())
        }
        ViewportExportFormat::Pdf => {
            let document = pdf_document(rgb)?;
            std::fs::write(path, document).map_err(|error| error.to_string())
        }
        ViewportExportFormat::Dxf => {
            // Fallback when we only have a raster: DXF has no sensible raster
            // encoding, so emit an empty DXF with the drawing extents so
            // downstream consumers see something valid.
            let stub = crate::plugins::drafting::export_dxf(
                crate::plugins::drafting::DxfUnit::Millimetres,
                (0.0, 0.0),
                (rgb.width() as f32, rgb.height() as f32),
                &[],
                &[],
            );
            std::fs::write(path, stub).map_err(|error| error.to_string())
        }
    }
}

#[cfg(any(test, all(feature = "model-api", not(target_arch = "wasm32"))))]
pub(crate) fn screenshot_quality_warning_for_path(path: &Path) -> Result<Option<String>, String> {
    let dynamic = image::open(path)
        .map_err(|error| format!("cannot inspect screenshot '{}': {error}", path.display()))?;
    Ok(screenshot_quality_warning(&dynamic.to_rgb8()))
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ScreenshotQuality {
    min_luma: u8,
    max_luma: u8,
    mean_luma: f32,
    variance_luma: f32,
}

fn screenshot_quality(rgb: &RgbImage) -> Option<ScreenshotQuality> {
    if rgb.width() == 0 || rgb.height() == 0 {
        return None;
    }

    let mut min_luma = u8::MAX;
    let mut max_luma = u8::MIN;
    let mut sum = 0.0_f64;
    let mut sum_sq = 0.0_f64;
    let mut count = 0.0_f64;

    for pixel in rgb.pixels() {
        let luma = (0.2126 * f32::from(pixel[0])
            + 0.7152 * f32::from(pixel[1])
            + 0.0722 * f32::from(pixel[2]))
        .round()
        .clamp(0.0, 255.0) as u8;
        min_luma = min_luma.min(luma);
        max_luma = max_luma.max(luma);
        let luma_f64 = f64::from(luma);
        sum += luma_f64;
        sum_sq += luma_f64 * luma_f64;
        count += 1.0;
    }

    let mean = sum / count;
    let variance = (sum_sq / count) - (mean * mean);
    Some(ScreenshotQuality {
        min_luma,
        max_luma,
        mean_luma: mean as f32,
        variance_luma: variance.max(0.0) as f32,
    })
}

pub(crate) fn screenshot_quality_warning(rgb: &RgbImage) -> Option<String> {
    let quality = screenshot_quality(rgb)?;
    let dynamic_range = quality.max_luma.saturating_sub(quality.min_luma);
    if quality.max_luma <= 2 {
        return Some(
            "capture is all-black/near-black; do not treat this screenshot as visual evidence \
             (if the app window is hidden, occluded or a headless test instance, its swapchain \
             is not presented and presented-window captures such as Drafting or include_ui \
             come back black; this is a capture limitation, not a render defect)"
                .to_string(),
        );
    }
    if dynamic_range <= 2 || quality.variance_luma < 1.0 {
        return Some(format!(
            "capture is near-uniform (luma range {dynamic_range}, variance {:.2}); \
             reframe or diagnose rendering before claiming visual success",
            quality.variance_luma
        ));
    }
    None
}

fn svg_document(rgb: &RgbImage) -> Result<Vec<u8>, String> {
    let mut png = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(rgb.clone())
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(png.into_inner());
    Ok(format!(
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\">\n",
            "  <rect width=\"100%\" height=\"100%\" fill=\"white\"/>\n",
            "  <image href=\"data:image/png;base64,{encoded}\" width=\"{width}\" height=\"{height}\" preserveAspectRatio=\"none\"/>\n",
            "</svg>\n"
        ),
        width = rgb.width(),
        height = rgb.height(),
        encoded = encoded
    )
    .into_bytes())
}

fn pdf_document(rgb: &RgbImage) -> Result<Vec<u8>, String> {
    let width = rgb.width();
    let height = rgb.height();

    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 95)
        .encode_image(rgb)
        .map_err(|error| error.to_string())?;

    let content_stream = format!("q\n{width} 0 0 {height} 0 0 cm\n/Im0 Do\nQ\n");
    let image_length = jpeg.len();

    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n%\xC7\xEC\x8F\xA2\n");
    let mut offsets = Vec::new();

    write_pdf_object(
        &mut out,
        &mut offsets,
        1,
        b"<< /Type /Catalog /Pages 2 0 R >>",
    )?;
    write_pdf_object(
        &mut out,
        &mut offsets,
        2,
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"
            .to_string()
            .as_bytes(),
    )?;
    write_pdf_object(
        &mut out,
        &mut offsets,
        3,
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>"
        )
        .as_bytes(),
    )?;

    offsets.push(out.len());
    write!(
        out,
        "4 0 obj\n<< /Type /XObject /Subtype /Image /Width {width} /Height {height} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {image_length} >>\nstream\n"
    )
    .map_err(|error| error.to_string())?;
    out.extend_from_slice(&jpeg);
    out.extend_from_slice(b"\nendstream\nendobj\n");

    write_pdf_object(
        &mut out,
        &mut offsets,
        5,
        format!(
            "<< /Length {} >>\nstream\n{}endstream",
            content_stream.len(),
            content_stream
        )
        .as_bytes(),
    )?;

    let xref_offset = out.len();
    write!(out, "xref\n0 {}\n", offsets.len() + 1).map_err(|error| error.to_string())?;
    out.extend_from_slice(b"0000000000 65535 f \n");
    for offset in offsets {
        writeln!(out, "{offset:010} 00000 n ").map_err(|error| error.to_string())?;
    }
    write!(
        out,
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
        6, xref_offset
    )
    .map_err(|error| error.to_string())?;

    Ok(out)
}

fn write_pdf_object(
    out: &mut Vec<u8>,
    offsets: &mut Vec<usize>,
    object_id: usize,
    content: &[u8],
) -> Result<(), String> {
    offsets.push(out.len());
    writeln!(out, "{object_id} 0 obj").map_err(|error| error.to_string())?;
    out.extend_from_slice(content);
    out.extend_from_slice(b"\nendobj\n");
    Ok(())
}

fn default_export_file_stem(current_path: Option<&Path>) -> String {
    current_path
        .and_then(|path| path.file_stem())
        .map(|stem| format!("{}-drawing", stem.to_string_lossy()))
        .unwrap_or_else(|| DEFAULT_EXPORT_FILE_STEM.to_string())
}

fn default_export_file_name(
    current_path: Option<&Path>,
    preferred_format: Option<ViewportExportFormat>,
) -> String {
    let stem = default_export_file_stem(current_path);
    match preferred_format {
        Some(format) => format!("{stem}.{}", format.default_extension()),
        None => stem,
    }
}

fn execute_export_drawing(world: &mut World, params: &Value) -> Result<CommandResult, String> {
    run_export_command(world, params, None)
}

fn execute_export_drawing_png(world: &mut World, params: &Value) -> Result<CommandResult, String> {
    run_export_command(
        world,
        params,
        Some(ViewportExportFormat::Raster(image::ImageFormat::Png)),
    )
}

fn execute_export_drawing_pdf(world: &mut World, params: &Value) -> Result<CommandResult, String> {
    run_export_command(world, params, Some(ViewportExportFormat::Pdf))
}

fn execute_export_drawing_svg(world: &mut World, params: &Value) -> Result<CommandResult, String> {
    run_export_command(world, params, Some(ViewportExportFormat::Svg))
}

fn execute_export_drawing_dxf(world: &mut World, params: &Value) -> Result<CommandResult, String> {
    run_export_command(world, params, Some(ViewportExportFormat::Dxf))
}

/// Error code returned when a non-interactive caller omits the destination.
pub const EXPORT_PATH_REQUIRED: &str = "path_required";

/// JSON schema shared by every export command: an optional explicit `path`.
///
/// The UI omits it and gets a chooser; agents must supply it.
fn export_path_schema(format: Option<ViewportExportFormat>) -> Value {
    let description = match format {
        Some(format) => format!(
            "Destination file path (.{}). Required when invoked through MCP/model API; \
             interactive UI invocations omit it and choose in a dialog.",
            format.default_extension()
        ),
        None => "Destination file path; the extension (png, pdf, svg, dxf) selects the format. \
                 Required when invoked through MCP/model API; interactive UI invocations omit it \
                 and choose in a dialog."
            .to_string(),
    };
    serde_json::json!({
        "type": "object",
        "properties": { "path": { "type": "string", "description": description } }
    })
}

/// Shared body of every drawing-export command.
///
/// With an explicit `path` the export is written directly (no dialog). Without
/// one, interactive callers get the native chooser and non-interactive callers
/// get a structured `path_required` error.
fn run_export_command(
    world: &mut World,
    params: &Value,
    format: Option<ViewportExportFormat>,
) -> Result<CommandResult, String> {
    if matches!(format, Some(ViewportExportFormat::Pdf)) {
        require_pdf_export_available(world)?;
    }
    let explicit = params
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty());
    let path = match explicit {
        Some(raw) => {
            let path = PathBuf::from(raw);
            let path = match format {
                Some(format) if path.extension().is_none() => {
                    path.with_extension(format.default_extension())
                }
                _ => path,
            };
            if let Some(expected) = format {
                let actual = viewport_export_format_from_path(&path)?;
                if actual != expected {
                    return Err(format!(
                        "Path '{}' does not match this command's format (.{}).",
                        path.display(),
                        expected.default_extension()
                    ));
                }
            }
            export_drawing_to_path(world, path)?
        }
        None if crate::plugins::native_dialog::is_non_interactive(world) => {
            return Err(format!(
                "{EXPORT_PATH_REQUIRED}: this export needs an explicit `path` parameter when \
                 invoked through MCP; no file chooser can be shown"
            ));
        }
        None => match export_drawing_now_with_format(world, format)? {
            Some(path) => path,
            None => return Ok(CommandResult::empty()),
        },
    };
    set_export_feedback(world, &path);
    let mut output = serde_json::json!({ "path": path.to_string_lossy() });
    // Sheet exports are verifiable immediately; the viewport raster fallback is
    // written asynchronously and is receipted when the file exists.
    if let Some(receipt) = crate::plugins::drafting_sheet::export_receipt::receipt_for_export(
        world,
        &path.to_string_lossy(),
    ) {
        output["receipt"] = receipt;
    }
    Ok(CommandResult {
        output: Some(output),
        ..CommandResult::empty()
    })
}

fn set_export_feedback(world: &mut World, path: &Path) {
    if let Some(mut status_bar_data) = world.get_resource_mut::<StatusBarData>() {
        status_bar_data.set_feedback(
            format!("Exporting drawing to {}", path.display()),
            STATUS_MESSAGE_DURATION_SECONDS,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    #[test]
    fn viewport_capture_maps_ui_insets_to_image_bounds() {
        let window = bevy::window::Window {
            resolution: bevy::window::WindowResolution::new(1280, 720),
            ..default()
        };
        let inset = crate::plugins::cursor::ViewportUiInset {
            top: 52.0,
            right: 300.0,
            bottom: 24.0,
            left: 48.0,
        };
        let capture = ViewportCapture::from_window_and_inset(&window, &inset)
            .expect("capture should be derived from window metrics");

        assert_eq!(
            capture.image_bounds(2560, 1440),
            Some((96, 104, 1864, 1288))
        );
    }

    #[test]
    fn export_format_defaults_to_png_and_accepts_svg_aliases() {
        assert_eq!(
            viewport_export_format_from_path(Path::new("/tmp/drawing")),
            Ok(ViewportExportFormat::Raster(image::ImageFormat::Png))
        );
        assert_eq!(
            viewport_export_format_from_path(Path::new("/tmp/drawing.png")),
            Ok(ViewportExportFormat::Raster(image::ImageFormat::Png))
        );
        assert_eq!(
            viewport_export_format_from_path(Path::new("/tmp/drawing.pdf")),
            Ok(ViewportExportFormat::Pdf)
        );
        assert_eq!(
            viewport_export_format_from_path(Path::new("/tmp/drawing.svg")),
            Ok(ViewportExportFormat::Svg)
        );
        assert_eq!(
            viewport_export_format_from_path(Path::new("/tmp/drawing.svd")),
            Ok(ViewportExportFormat::Svg)
        );
    }

    #[test]
    fn generic_export_file_name_uses_extensionless_stem() {
        assert_eq!(default_export_file_name(None, None), "drawing");
        assert_eq!(
            default_export_file_name(Some(Path::new("/tmp/model.talos3d")), None),
            "model-drawing"
        );
    }

    #[test]
    fn format_specific_export_file_names_use_requested_extension() {
        assert_eq!(
            default_export_file_name(
                Some(Path::new("/tmp/model.talos3d")),
                Some(ViewportExportFormat::Pdf)
            ),
            "model-drawing.pdf"
        );
        assert_eq!(
            default_export_file_name(
                Some(Path::new("/tmp/model.talos3d")),
                Some(ViewportExportFormat::Svg)
            ),
            "model-drawing.svg"
        );
        assert_eq!(
            default_export_file_name(
                Some(Path::new("/tmp/model.talos3d")),
                Some(ViewportExportFormat::Raster(image::ImageFormat::Png))
            ),
            "model-drawing.png"
        );
    }

    #[test]
    fn pdf_export_requires_drafting_workspace() {
        let mut app = App::new();
        app.init_resource::<DraftingWorkspaceState>()
            .init_resource::<crate::plugins::drafting::DraftingVisibility>()
            .insert_resource(crate::plugins::camera::CameraControlsState::default())
            .insert_resource(crate::plugins::render_pipeline::RenderSettings::default());
        assert!(!pdf_export_available(app.world()));

        crate::plugins::drafting::workspace::execute_toggle_drafting_workspace(
            app.world_mut(),
            &serde_json::json!({ "enabled": true }),
        )
        .expect("enter Drafting");
        assert!(pdf_export_available(app.world()));
    }

    #[test]
    fn direct_pdf_path_export_rejects_non_drafting_mode() {
        let mut app = App::new();
        app.init_resource::<DraftingWorkspaceState>()
            .init_resource::<ViewportExportState>();

        let err = export_drawing_to_path(app.world_mut(), PathBuf::from("/tmp/drawing.pdf"))
            .expect_err("pdf export should require Drafting");

        assert!(err.contains("available in Drafting"));
        assert!(app
            .world()
            .resource::<ViewportExportState>()
            .pending
            .is_none());
    }

    #[test]
    fn svg_document_embeds_png_payload() {
        let rgb = RgbImage::from_pixel(4, 3, Rgb([255, 255, 255]));
        let svg = String::from_utf8(svg_document(&rgb).expect("svg export should render"))
            .expect("svg export should be utf-8");

        assert!(svg.contains("<svg"));
        assert!(svg.contains("width=\"4\""));
        assert!(svg.contains("height=\"3\""));
        assert!(svg.contains("data:image/png;base64,"));
    }

    #[test]
    fn pdf_document_embeds_single_raster_page() {
        let rgb = RgbImage::from_pixel(4, 3, Rgb([240, 240, 240]));
        let pdf = pdf_document(&rgb).expect("pdf export should render");
        let text = String::from_utf8_lossy(&pdf);

        assert!(text.contains("%PDF-1.4"));
        assert!(text.contains("/Subtype /Image"));
        assert!(text.contains("/MediaBox [0 0 4 3]"));
        assert!(text.contains("/Filter /DCTDecode"));
        assert!(text.contains("startxref"));
    }

    #[test]
    fn linear_to_srgb_lut_matches_reference_points() {
        let lut = build_linear_to_srgb_lut();
        // 0 and 255 must be preserved (endpoints).
        assert_eq!(lut[0], 0);
        assert_eq!(lut[255], 255);
        // Mid-grey in linear (0.5) should map to roughly 0.735 in sRGB
        // (standard OETF reference value) — i.e. 187 ± 1.
        let mid = lut[128];
        assert!(
            (186..=188).contains(&mid),
            "expected mid-grey ~187, got {mid}"
        );
    }

    #[test]
    fn encode_linear_to_srgb_brightens_midtones() {
        let mut rgb = RgbImage::from_pixel(1, 1, Rgb([64, 64, 64]));
        encode_linear_to_srgb(&mut rgb);
        let pixel = rgb.get_pixel(0, 0);
        // Linear 64/255 ≈ 0.251 encodes to ~0.539 in sRGB ≈ 137.
        assert!(
            (135..=139).contains(&pixel[0]),
            "expected ~137 after sRGB encoding, got {}",
            pixel[0]
        );
    }

    #[test]
    fn linear_format_detection_matches_wgpu_conventions() {
        assert!(is_linear_texture_format(TextureFormat::Rgba8Unorm));
        assert!(is_linear_texture_format(TextureFormat::Bgra8Unorm));
        assert!(!is_linear_texture_format(TextureFormat::Rgba8UnormSrgb));
        assert!(!is_linear_texture_format(TextureFormat::Bgra8UnormSrgb));
    }

    #[test]
    fn screenshot_quality_flags_all_black_capture() {
        let rgb = RgbImage::from_pixel(128, 72, Rgb([0, 0, 0]));
        let warning = screenshot_quality_warning(&rgb).expect("black capture must warn");
        assert!(warning.contains("all-black"));
    }

    #[test]
    fn screenshot_quality_flags_all_black_file() {
        let path = std::env::temp_dir().join(format!(
            "talos3d-black-screenshot-{}.png",
            crate::time::SystemTime::now()
                .duration_since(crate::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        RgbImage::from_pixel(16, 16, Rgb([0, 0, 0]))
            .save(&path)
            .expect("black test image should write");

        let warning =
            screenshot_quality_warning_for_path(&path).expect("black file should be inspectable");
        let _ = std::fs::remove_file(&path);

        assert!(warning
            .as_deref()
            .is_some_and(|message| message.contains("all-black")));
    }

    #[test]
    fn screenshot_quality_flags_near_uniform_capture() {
        let rgb = RgbImage::from_pixel(128, 72, Rgb([120, 120, 120]));
        let warning = screenshot_quality_warning(&rgb).expect("uniform capture must warn");
        assert!(warning.contains("near-uniform"));
    }

    #[test]
    fn screenshot_quality_accepts_varied_capture() {
        let mut rgb = RgbImage::from_pixel(2, 1, Rgb([20, 20, 20]));
        rgb.put_pixel(1, 0, Rgb([230, 230, 230]));
        assert_eq!(screenshot_quality_warning(&rgb), None);
    }

    /// A hidden or occluded window never presents its swapchain; a capture that
    /// reads it must fail with a message that says so instead of returning an
    /// all-black image as if it were evidence.
    #[test]
    fn presented_window_capture_reports_a_non_presenting_window() {
        let mut world = World::new();
        world.init_resource::<PrimaryWindowPresentation>();
        world.spawn((
            Window {
                visible: true,
                ..Default::default()
            },
            bevy::window::PrimaryWindow,
        ));
        assert_eq!(primary_window_capture_unavailable(&mut world), None);

        world.resource_mut::<PrimaryWindowPresentation>().occluded = true;
        let reason = primary_window_capture_unavailable(&mut world).expect("occluded");
        assert!(reason.contains("window not presented"));
        assert!(reason.contains("hidden test instance"));

        world.resource_mut::<PrimaryWindowPresentation>().occluded = false;
        let mut windows = world.query::<&mut Window>();
        windows.single_mut(&mut world).unwrap().visible = false;
        assert!(primary_window_capture_unavailable(&mut world).is_some());
    }

    #[test]
    fn offscreen_viewport_capture_does_not_need_a_presenting_window() {
        let mut world = World::new();
        world.init_resource::<DraftingWorkspaceState>();
        assert!(!captures_presented_primary_window(
            &world,
            ViewportExportScope::Viewport
        ));
        assert!(captures_presented_primary_window(
            &world,
            ViewportExportScope::AppWindow
        ));
    }

    #[test]
    fn pending_viewport_export_waits_one_ui_flush_frame() {
        assert_eq!(
            PendingViewportExportStage::FlushUiFrame.advance(),
            Some(PendingViewportExportStage::CaptureNextFrame)
        );
        assert_eq!(PendingViewportExportStage::CaptureNextFrame.advance(), None);
    }

    #[test]
    fn annotation_overlays_resume_on_capture_frame() {
        let mut state = ViewportExportState {
            pending: Some(PendingViewportExport {
                #[cfg(feature = "model-api")]
                memory_result: None,
                path: PathBuf::from("/tmp/drawing.png"),
                stage: PendingViewportExportStage::FlushUiFrame,
                scope: ViewportExportScope::Viewport,
            }),
            ..Default::default()
        };

        assert!(state.ui_suppressed());
        assert!(state.annotation_overlays_suppressed());

        state.pending.as_mut().unwrap().stage = PendingViewportExportStage::CaptureNextFrame;
        assert!(state.ui_suppressed());
        assert!(!state.annotation_overlays_suppressed());
    }

    /// Regression: a selected object's highlight appeared in `take_screenshot`
    /// evidence because suppression ended the moment the capture was dispatched,
    /// so the state-driven overlay was rebuilt before the renderer resolved the
    /// image (the wall looked pale blue-grey until it was reloaded and
    /// deselected).
    #[test]
    fn overlays_stay_suppressed_until_the_dispatched_capture_resolves() {
        let mut state = ViewportExportState {
            pending: Some(PendingViewportExport {
                #[cfg(feature = "model-api")]
                memory_result: None,
                path: PathBuf::from("/tmp/evidence.png"),
                stage: PendingViewportExportStage::FlushUiFrame,
                scope: ViewportExportScope::Viewport,
            }),
            ..Default::default()
        };
        assert!(state.take_ready_pending().is_none(), "flush frame");
        assert!(state.ui_suppressed());
        assert!(state.take_ready_pending().is_some(), "capture dispatched");
        assert!(state.pending.is_none());
        for frame in 0..CAPTURE_SUPPRESSION_TAIL_FRAMES {
            assert!(
                state.ui_suppressed(),
                "overlay rebuilt {frame} frames after dispatch would land in the capture"
            );
            assert!(state.take_ready_pending().is_none());
        }
        assert!(!state.ui_suppressed(), "overlays resume once it resolved");
    }

    #[test]
    fn viewport_capture_preserves_drawing_lines_but_hides_interaction_gizmos() {
        use crate::plugins::drafting_sheet::DrawingSceneGizmos;
        let mut app = App::new();
        let mut configs = GizmoConfigStore::default();
        configs.insert(
            Default::default(),
            bevy::gizmos::config::DefaultGizmoConfigGroup,
        );
        configs.insert(Default::default(), DrawingSceneGizmos);
        app.insert_resource(configs)
            .insert_resource(ViewportExportState {
                pending: Some(PendingViewportExport {
                    #[cfg(feature = "model-api")]
                    memory_result: None,
                    path: PathBuf::from("drawing.png"),
                    stage: PendingViewportExportStage::CaptureNextFrame,
                    scope: ViewportExportScope::Viewport,
                }),
                ..Default::default()
            })
            .add_systems(Update, suppress_overlays_during_viewport_export);
        app.update();
        let configs = app.world().resource::<GizmoConfigStore>();
        assert!(configs.config::<DrawingSceneGizmos>().0.enabled);
        assert!(
            !configs
                .config::<bevy::gizmos::config::DefaultGizmoConfigGroup>()
                .0
                .enabled
        );
        app.world_mut()
            .resource_mut::<ViewportExportState>()
            .pending = None;
        for _ in 0..5 {
            app.update();
        }
        assert!(
            app.world()
                .resource::<GizmoConfigStore>()
                .config::<bevy::gizmos::config::DefaultGizmoConfigGroup>()
                .0
                .enabled
        );
    }

    #[test]
    fn app_window_export_keeps_ui_and_overlays_visible() {
        let state = ViewportExportState {
            pending: Some(PendingViewportExport {
                #[cfg(feature = "model-api")]
                memory_result: None,
                path: PathBuf::from("/tmp/app-window.png"),
                stage: PendingViewportExportStage::FlushUiFrame,
                scope: ViewportExportScope::AppWindow,
            }),
            ..Default::default()
        };

        assert!(!state.ui_suppressed());
        assert!(!state.annotation_overlays_suppressed());
    }

    #[test]
    fn offscreen_screenshot_size_uses_viewport_or_default() {
        assert_eq!(
            offscreen_screenshot_size(None),
            UVec2::new(
                DEFAULT_OFFSCREEN_SCREENSHOT_WIDTH,
                DEFAULT_OFFSCREEN_SCREENSHOT_HEIGHT
            )
        );

        let capture = ViewportCapture {
            left: 0.0,
            top: 0.0,
            width: 812.4,
            height: 456.6,
            window_width: 1024.0,
            window_height: 768.0,
        };
        assert_eq!(
            offscreen_screenshot_size(Some(capture)),
            UVec2::new(812, 457)
        );
    }

    #[test]
    fn export_command_returns_a_verifiable_receipt() {
        use crate::plugins::drafting_sheet::export_receipt::test_support::mixed_draft_world;

        let mut world = mixed_draft_world();
        let dir = std::env::temp_dir().join(format!("talos-export-{}", std::process::id()));
        let path = dir.join("cmd.svg");
        let result = run_export_command(
            &mut world,
            &serde_json::json!({ "path": path.to_string_lossy() }),
            Some(ViewportExportFormat::Svg),
        )
        .expect("export command");
        let output = result.output.expect("output");
        let receipt = &output["receipt"];
        assert_eq!(receipt["format"], "svg");
        assert_eq!(
            receipt["bytes"].as_u64(),
            Some(std::fs::metadata(&path).expect("file").len())
        );
        assert!(receipt["digest"]
            .as_str()
            .unwrap_or("")
            .starts_with("blake3:"));
        assert_eq!(receipt["summary"]["projection"]["annotation_count"], 2);
        let _ = std::fs::remove_dir_all(dir);
    }
}
