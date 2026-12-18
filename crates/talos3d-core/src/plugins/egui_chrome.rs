use crate::plugins::modeling::definition::DefinitionLookup;
use std::collections::{HashMap, HashSet};

use bevy::{ecs::system::SystemParam, prelude::*, window::PrimaryWindow};
use bevy_egui::{
    egui, input::WindowToEguiContextMap, EguiContext, EguiContextSettings, EguiContexts,
    EguiFullOutput, EguiGlobalSettings, EguiInput, EguiPlugin, EguiPostUpdateSet, EguiPreUpdateSet,
    EguiPrimaryContextPass, PrimaryEguiContext,
};

/// Aggregate input claims for Talos3D's manually driven primary egui pass.
/// egui 0.36's raw capture query assumes `Context::run_ui` published its root
/// rectangle. Our split pass owns that rectangle, so normalize at this bridge.
#[derive(Resource, Clone, Debug, Default)]
pub struct EguiWantsInput {
    is_pointer_over_area: bool,
    wants_pointer_input: bool,
    is_using_pointer: bool,
    wants_keyboard_input: bool,
    is_popup_open: bool,
}

impl EguiWantsInput {
    pub fn is_pointer_over_area(&self) -> bool {
        self.is_pointer_over_area
    }
    pub fn wants_pointer_input(&self) -> bool {
        self.wants_pointer_input
    }
    pub fn is_using_pointer(&self) -> bool {
        self.is_using_pointer
    }
    pub fn wants_keyboard_input(&self) -> bool {
        self.wants_keyboard_input
    }
    pub fn is_popup_open(&self) -> bool {
        self.is_popup_open
    }
    pub fn wants_any_pointer_input(&self) -> bool {
        self.is_pointer_over_area
            || self.wants_pointer_input
            || self.is_using_pointer
            || self.is_popup_open
    }
    pub fn wants_any_keyboard_input(&self) -> bool {
        self.wants_keyboard_input || self.is_popup_open
    }
    pub fn wants_any_input(&self) -> bool {
        self.wants_any_pointer_input() || self.wants_any_keyboard_input()
    }
}

fn primary_egui_input_claims(ctx: &egui::Context) -> EguiWantsInput {
    let is_pointer_over_area = ctx
        .input(|input| input.pointer.interact_pos())
        .and_then(|pos| ctx.layer_id_at(pos).map(|layer| (pos, layer)))
        .is_some_and(|(pos, layer)| {
            layer.order != egui::Order::Background || !remaining_available_rect(ctx).contains(pos)
        });
    let is_using_pointer = ctx.egui_is_using_pointer();
    EguiWantsInput {
        is_pointer_over_area,
        wants_pointer_input: is_using_pointer
            || (is_pointer_over_area && !ctx.input(|input| input.pointer.any_down())),
        is_using_pointer,
        wants_keyboard_input: ctx.egui_wants_keyboard_input(),
        is_popup_open: ctx.any_popup_open(),
    }
}

fn sync_primary_egui_input_claims(
    mut contexts: Query<&mut EguiContext, With<PrimaryEguiContext>>,
    mut claims: ResMut<EguiWantsInput>,
) {
    *claims = contexts
        .iter_mut()
        .next()
        .map(|mut context| primary_egui_input_claims(context.get_mut()))
        .unwrap_or_default();
}

use crate::capability_registry::{CapabilityActivation, CapabilityRegistry};
use crate::curation::{NominationQueue, SourceRegistry};
#[cfg(feature = "model-api")]
use crate::plugins::model_api::{ModelApiAuthentication, ModelApiRuntimeInfo};
#[cfg(feature = "perf-stats")]
use crate::plugins::perf_stats::{
    add_layers_draw_time, add_outliner_draw_time, overlay_text as perf_overlay_text, PerfStats,
};
use crate::plugins::{
    assistant_chat::{
        assistant_panel_max_width, clamp_assistant_panel_width, draw_assistant_window,
        AssistantChatState, PendingAssistantJob, RightSidebarState, ASSISTANT_PANEL_DEFAULT_WIDTH,
    },
    camera::{
        focal_length_range_mm, CameraControlsState, CameraProjectionMode, CameraViewPreset,
        CAMERA_TOOLBAR_ID,
    },
    command_registry::{
        ordered_menu_categories, queue_command_invocation_resource, viewport_context_commands,
        CommandCategory, CommandChoiceMenu, CommandDescriptor, CommandRegistry,
        CommandRegistryAppExt, CommandToggleStates, IconRegistry, PendingCommandInvocations,
        ViewportContextCommandRegistry,
    },
    commands::{
        ApplyEntityChangesCommand, BeginCommandGroup, CreateEntityCommand, DeleteEntitiesCommand,
        EndCommandGroup,
    },
    cursor::{CursorWorldPos, ViewportUiInset},
    definition_browser::{
        draw_definition_lens, draw_definitions_window, sync_definition_selection_context,
        DefinitionSelectionContext, DefinitionsWindowState,
    },
    definition_preview_scene::{
        DefinitionPreviewScene, DefinitionPreviewTarget, PendingPreviewClick,
    },
    document_properties::DocumentProperties,
    drafting::DraftingWorkspaceState,
    drawing_export::ViewportExportState,
    identity::{ElementId, ElementIdAllocator},
    import::{
        apply_import_review_to_pending, DocumentImportPlacementState, ImportOriginMode,
        ImportProgressState, ImportReviewState, ImportedLayerPanelState, PendingImportCommit,
    },
    lighting::{
        create_daylight_rig, SceneLightKind, SceneLightNode, SceneLightObjectVisibility,
        SceneLightSnapshot, SceneLightingSettings,
    },
    material_browser::{draw_materials_window, MaterialsWindowState},
    materials::{material_assignment_from_value, MaterialAssignment, MaterialRegistry},
    menu_bar::MenuBarState,
    modeling::{
        definition::DefinitionLibraryRegistry, group::GroupMembers, occurrence::OccurrenceIdentity,
    },
    palette::{draw_command_palette, PaletteState},
    persistence::{RecentFiles, RecoveryFiles},
    property_edit::{
        parse_property_value, shared_property_value, PropertyEditState, PropertyPanelData,
        PropertyPanelState, SelectionSemanticKind,
    },
    render_pipeline::{EdgeDisplayMode, RenderSettings, RenderTonemapping},
    selection::Selected,
    toolbar::{
        apply_toolbar_float, redock_toolbar, serialize_floating_states, set_toolbar_visibility,
        FloatingToolbarStates, RedockTarget, ToolbarDescriptor, ToolbarDock, ToolbarLayoutState,
        ToolbarRegistry,
    },
    tools::ActiveTool,
    transform::TransformState,
    ui::{coordinate_text, hint_text, StatusBarData},
    units::DisplayUnit,
};

const CHROME_BG: egui::Color32 = egui::Color32::from_rgb(20, 23, 28);
const CHROME_ACCENT: egui::Color32 = egui::Color32::from_rgb(56, 82, 115);
const CHROME_HOVER: egui::Color32 = egui::Color32::from_rgb(46, 56, 71);
const CHROME_TEXT: egui::Color32 = egui::Color32::from_rgb(235, 240, 248);
const CHROME_MUTED: egui::Color32 = egui::Color32::from_rgb(160, 168, 182);
const TOOLBAR_BUTTON_SIZE: f32 = 32.0;
const TOOLBAR_ICON_SIZE: f32 = 18.0;
const TOOLBAR_GRIP_SIZE: f32 = 18.0;
const TOOLBAR_GRIP_DOT_SIZE: f32 = 2.0;
const TOOLBAR_SIDE_WIDTH: f32 = TOOLBAR_BUTTON_SIZE + 16.0;
const DOCK_TARGET_SIZE: f32 = 56.0;
const PROPERTY_PANEL_WIDTH: f32 = 240.0;
const CAMERA_LENS_SLIDER_WIDTH: f32 = 140.0;
const CAMERA_VERTICAL_SLIDER_HEIGHT: f32 = 120.0;
#[cfg(feature = "perf-stats")]
const PERF_OVERLAY_WIDTH: f32 = 260.0;

/// Root area not yet claimed by a top-level panel in the current egui pass.
///
/// egui 0.36 shows top-level panels inside a root `Ui` instead of on the
/// `Context`. Talos3D draws panels from several systems in one pass, so the
/// remaining root area is carried in pass-scoped context data.
#[derive(Clone, Copy)]
struct TopLevelPanelArea {
    pass_nr: u64,
    remaining: egui::Rect,
    shown: u64,
}

fn top_level_panel_area_id() -> egui::Id {
    egui::Id::new("talos3d_top_level_panel_area")
}

fn top_level_panel_area(ctx: &egui::Context) -> TopLevelPanelArea {
    let pass_nr = ctx.cumulative_pass_nr();
    ctx.data(|data| data.get_temp::<TopLevelPanelArea>(top_level_panel_area_id()))
        .filter(|area| area.pass_nr == pass_nr)
        .unwrap_or(TopLevelPanelArea {
            pass_nr,
            remaining: ctx.content_rect(),
            shown: 0,
        })
}

pub(crate) fn remaining_available_rect(ctx: &egui::Context) -> egui::Rect {
    top_level_panel_area(ctx).remaining
}

pub(crate) fn show_top_level_panel<R>(
    panel: egui::Panel,
    ctx: &egui::Context,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    let mut area = top_level_panel_area(ctx);
    let mut root = egui::Ui::new(
        ctx.clone(),
        top_level_panel_area_id().with(area.shown),
        egui::UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(area.remaining),
    );
    let response = panel.show(&mut root, add_contents);
    area.remaining = root.available_rect_before_wrap();
    area.shown += 1;
    ctx.data_mut(|data| data.insert_temp(top_level_panel_area_id(), area));
    response
}

/// How a menu group is presented inside its parent menu.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum MenuGroupLayout {
    /// Inline while small, a cascading submenu once it outgrows
    /// [`INLINE_GROUP_THRESHOLD`].
    Auto,
    /// Always inline. For the commands every editor user reaches for first
    /// (document, clipboard, selection), which must never sit one level down.
    Inline,
}

struct MenuSubmenuSpec {
    label: &'static str,
    layout: MenuGroupLayout,
    command_ids: &'static [&'static str],
}

const FILE_MENU_GROUPS: &[MenuSubmenuSpec] = &[
    MenuSubmenuSpec {
        label: "Document",
        layout: MenuGroupLayout::Inline,
        command_ids: &["core.new", "core.open", "core.save", "core.save_as"],
    },
    MenuSubmenuSpec {
        label: "Exchange",
        layout: MenuGroupLayout::Auto,
        command_ids: &[
            "core.import",
            "core.export_drawing",
            "core.export_drawing_png",
            "core.export_drawing_pdf",
            "core.export_drawing_svg",
            "core.export_drawing_dxf",
            "core.export_model_obj",
        ],
    },
    MenuSubmenuSpec {
        label: "Project",
        layout: MenuGroupLayout::Auto,
        command_ids: &[PROJECT_SETTINGS_COMMAND_ID],
    },
];

const EDIT_MENU_GROUPS: &[MenuSubmenuSpec] = &[
    MenuSubmenuSpec {
        label: "History",
        layout: MenuGroupLayout::Auto,
        command_ids: &["core.undo", "core.redo"],
    },
    MenuSubmenuSpec {
        label: "Clipboard",
        layout: MenuGroupLayout::Inline,
        command_ids: &["core.cut", "core.copy", "core.paste", "core.duplicate"],
    },
    MenuSubmenuSpec {
        label: "Selection",
        layout: MenuGroupLayout::Inline,
        command_ids: &[
            "core.select_tool",
            "core.select_all",
            "core.deselect",
            "core.delete",
        ],
    },
    MenuSubmenuSpec {
        label: "Transform",
        layout: MenuGroupLayout::Auto,
        command_ids: &[
            "modeling.move",
            "modeling.rotate",
            "modeling.scale",
            "core.clear_pivot",
        ],
    },
    MenuSubmenuSpec {
        label: "Structure",
        layout: MenuGroupLayout::Auto,
        command_ids: &["modeling.group", "modeling.ungroup"],
    },
    MenuSubmenuSpec {
        label: "Group Editing",
        layout: MenuGroupLayout::Auto,
        command_ids: &[
            "modeling.enter_selected_group",
            "modeling.exit_edit_context",
        ],
    },
    MenuSubmenuSpec {
        label: "Faces and Edges",
        layout: MenuGroupLayout::Auto,
        command_ids: &[
            "modeling.edit_selected_faces",
            "modeling.erase_boundary",
            "modeling.hide_edge",
            "modeling.show_edges",
        ],
    },
    MenuSubmenuSpec {
        label: "Linked Models",
        layout: MenuGroupLayout::Auto,
        command_ids: &[
            "modeling.create_linked_model_from_selection",
            "modeling.open_linked_model",
            "modeling.refresh_linked_models",
            "modeling.open_selected_occurrence_definition",
        ],
    },
];

const CREATE_MENU_GROUPS: &[MenuSubmenuSpec] = &[
    MenuSubmenuSpec {
        label: "On Face",
        layout: MenuGroupLayout::Auto,
        command_ids: &[
            "modeling.draw_face_circle",
            "modeling.draw_face_rectangle",
            "modeling.draw_face_polyline",
        ],
    },
    MenuSubmenuSpec {
        label: "Primitives",
        layout: MenuGroupLayout::Auto,
        command_ids: &[
            "modeling.create_box",
            "modeling.create_cylinder",
            "modeling.create_sphere",
            "modeling.create_plane",
        ],
    },
    MenuSubmenuSpec {
        label: "Features",
        layout: MenuGroupLayout::Auto,
        command_ids: &["modeling.create_fillet", "modeling.create_chamfer"],
    },
    MenuSubmenuSpec {
        label: "Floor Plan",
        layout: MenuGroupLayout::Auto,
        command_ids: &[
            "drafting.create_draft",
            "drafting.create_line",
            "drafting.create_polyline",
            "drafting.create_rectangle",
            "drafting.create_circle",
            "drafting.create_text",
        ],
    },
    MenuSubmenuSpec {
        label: "Reference",
        layout: MenuGroupLayout::Auto,
        command_ids: &[
            "modeling.create_polyline",
            "guide_lines.place",
            "guide_lines.find_center",
            "dimensions.place",
        ],
    },
    MenuSubmenuSpec {
        label: "Linked Models",
        layout: MenuGroupLayout::Auto,
        command_ids: &["modeling.place_linked_model"],
    },
    MenuSubmenuSpec {
        label: "Booleans",
        layout: MenuGroupLayout::Auto,
        command_ids: &[
            "modeling.boolean_union",
            "modeling.boolean_difference",
            "modeling.boolean_intersection",
        ],
    },
    MenuSubmenuSpec {
        label: "Patterning",
        layout: MenuGroupLayout::Auto,
        command_ids: &[
            "modeling.mirror_create",
            "modeling.mirror_copy",
            "modeling.linear_array",
            "modeling.polar_array",
        ],
    },
];

/// The Tools category no longer owns any command: measurement moved to View
/// rather than sitting alone in a top-level menu of one. Kept as an empty spec so a capability can still populate the
/// category without re-adding the plumbing.
const TOOLS_MENU_GROUPS: &[MenuSubmenuSpec] = &[];

const VIEW_MENU_GROUPS: &[MenuSubmenuSpec] = &[
    MenuSubmenuSpec {
        label: "Find",
        layout: MenuGroupLayout::Auto,
        command_ids: &["core.show_command_palette"],
    },
    MenuSubmenuSpec {
        label: "Objects",
        layout: MenuGroupLayout::Auto,
        command_ids: &["view.lock_selected", "view.hide_selected"],
    },
    MenuSubmenuSpec {
        label: "Zoom",
        layout: MenuGroupLayout::Auto,
        command_ids: &["core.zoom_to_extents", "core.zoom_to_selection"],
    },
    // Measuring looks at the model without changing it, so it sits with the
    // other ways of looking, not under Create.
    MenuSubmenuSpec {
        label: "Measure",
        layout: MenuGroupLayout::Auto,
        command_ids: &["tools.tape"],
    },
    MenuSubmenuSpec {
        label: "Projection",
        layout: MenuGroupLayout::Auto,
        command_ids: &[
            "view.projection_perspective",
            "view.projection_orthographic",
        ],
    },
    MenuSubmenuSpec {
        label: "Standard Views",
        layout: MenuGroupLayout::Auto,
        command_ids: &[
            "view.isometric",
            "view.front",
            "view.back",
            "view.top",
            "view.bottom",
            "view.left",
            "view.right",
        ],
    },
    MenuSubmenuSpec {
        label: "Display",
        layout: MenuGroupLayout::Auto,
        command_ids: &[
            "view.toggle_grid",
            "view.toggle_xray",
            "view.show_hidden_geometry",
            "view.toggle_outline",
            "view.toggle_wireframe",
            "view.toggle_group_focus_hide",
            "view.toggle_guide_lines",
            "view.toggle_dimensions",
            "view.toggle_compass",
        ],
    },
    MenuSubmenuSpec {
        label: "Sections",
        layout: MenuGroupLayout::Auto,
        command_ids: &["modeling.clip_plane_create"],
    },
    MenuSubmenuSpec {
        label: "Floor Plan",
        layout: MenuGroupLayout::Auto,
        command_ids: &["drafting.toggle", "drafting.set_dimension_style"],
    },
    MenuSubmenuSpec {
        label: "Panels",
        layout: MenuGroupLayout::Auto,
        command_ids: &[
            "view.toggle_properties",
            "view.toggle_layers",
            "view.toggle_outliner",
            "view.toggle_dependency_graph",
            "modeling.toggle_definitions_browser",
            "materials.toggle_browser",
            "lighting.toggle_browser",
        ],
    },
    MenuSubmenuSpec {
        label: "Settings",
        layout: MenuGroupLayout::Auto,
        command_ids: &[RENDERER_SETTINGS_COMMAND_ID, EXTENSIONS_COMMAND_ID],
    },
];

#[cfg(test)]
mod menu_presentation_tests {
    use super::*;

    #[test]
    fn macos_shortcuts_render_as_native_glyphs_in_canonical_order() {
        if !cfg!(target_os = "macos") {
            return;
        }
        assert_eq!(format_shortcut_for_platform("Ctrl/Cmd+S"), "\u{2318}S");
        // ⇧⌘O, not ⌘⇧O — modifiers have a conventional order on macOS.
        assert_eq!(
            format_shortcut_for_platform("Ctrl/Cmd+Shift+O"),
            "\u{21e7}\u{2318}O"
        );
        assert_eq!(format_shortcut_for_platform("Shift+T"), "\u{21e7}T");
        assert_eq!(format_shortcut_for_platform("Cmd+K"), "\u{2318}K");
    }

    #[test]
    fn non_macos_shortcuts_drop_the_dual_platform_prefix() {
        if cfg!(target_os = "macos") {
            return;
        }
        assert_eq!(format_shortcut_for_platform("Ctrl/Cmd+S"), "Ctrl+S");
    }

    fn menu_frame(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, Vec<egui::Response>) {
        ctx.begin_pass(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events,
            ..Default::default()
        });
        apply_chrome_visuals(ctx);
        ctx.global_style_mut(|style| style.animation_time = 0.0);
        let mut rows = Vec::new();
        egui::Area::new(egui::Id::new("menu_test_anchor")).fixed_pos(egui::pos2(10.0, 10.0)).show(ctx, |ui| {
            let anchor = ui.button("Menu");
            egui::Popup::menu(&anchor).open(true).show(|ui| {
                chrome_menu_style(ui.style_mut());
                menu_section_heading(ui, "Section");
                rows.push(menu_row_button_state(ui, true, None, "Plain command", Some("⌘S")));
                rows.push(menu_row_button_state(ui, true, Some(true), "Toggle command", Some("⇧⌘S")));
                menu_submenu(ui, "Cascade", |ui| { menu_row_button(ui, "Child command"); });
                rows.push(menu_row_button_state(ui, false, None, "Disabled command", None));
                rows.push(menu_row_button_state(ui, true, None,
                    "An unusually long command label that must truncate before its keyboard shortcut", Some("⇧⌘O")));
            });
        });
        (ctx.end_pass(), rows)
    }

    fn text_bounds(output: &egui::FullOutput, text: &str) -> egui::Rect {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(shape) if shape.galley.job.text == text => {
                    Some(shape.galley.rect.translate(shape.pos.to_vec2()))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing rendered text {text:?}"))
    }

    #[test]
    fn menus_render_aligned_labels_shortcuts_and_complete_keyboard_symbols() {
        for scale in [1.0, 2.0] {
            let ctx = egui::Context::default();
            ctx.set_pixels_per_point(scale);
            for _ in 0..3 {
                menu_frame(&ctx, vec![]).0.drop_without_applying_deltas();
            }
            let (output, rows) = menu_frame(&ctx, vec![]);
            let left = text_bounds(&output, "Plain command").left();
            for label in ["Toggle command", "Cascade", "Disabled command", "Section"] {
                assert!(
                    (text_bounds(&output, label).left() - left).abs() <= 1.0,
                    "{label} alignment at scale {scale}"
                );
            }
            let right = text_bounds(&output, "⌘S").right();
            assert!((text_bounds(&output, "⇧⌘S").right() - right).abs() <= 1.0);
            assert!((text_bounds(&output, "⇧⌘O").right() - right).abs() <= 1.0);
            assert!(!rows[2].enabled());
            // Check actual egui font coverage, not merely the formatted strings.
            ctx.fonts_mut(|fonts| {
                for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                    // epaint 0.36 has_glyph gives false negatives for any
                    // character on its replacement face. Query real charmaps.
                    let mut font = fonts.fonts.font(&family);
                    for symbol in "⌘⇧⌥⌃✓⏎⌫▣◈▫✎".chars() {
                        assert!(
                            font.characters().contains_key(&symbol),
                            "missing {symbol} in {family:?}"
                        );
                    }
                }
            });
            output.drop_without_applying_deltas();
        }
    }

    #[test]
    fn menu_rows_have_hover_feedback_keyboard_activation_and_disabled_input() {
        let ctx = egui::Context::default();
        for _ in 0..3 {
            menu_frame(&ctx, vec![]).0.drop_without_applying_deltas();
        }
        let (output, rows) = menu_frame(&ctx, vec![]);
        let enabled_center = rows[0].rect.center();
        let disabled_center = rows[2].rect.center();
        let enabled_id = rows[0].id;
        output.drop_without_applying_deltas();
        for _ in 0..2 {
            menu_frame(&ctx, vec![egui::Event::PointerMoved(enabled_center)])
                .0
                .drop_without_applying_deltas();
        }
        let (output, rows) = menu_frame(&ctx, vec![egui::Event::PointerMoved(enabled_center)]);
        assert!(rows[0].hovered());
        fn has_hover(shape: &egui::Shape, point: egui::Pos2) -> bool {
            match shape {
                egui::Shape::Rect(rect) => rect.fill == CHROME_HOVER && rect.rect.contains(point),
                egui::Shape::Vec(shapes) => shapes.iter().any(|shape| has_hover(shape, point)),
                _ => false,
            }
        }
        assert!(
            output
                .shapes
                .iter()
                .any(|shape| has_hover(&shape.shape, enabled_center)),
            "native hover must paint feedback"
        );
        output.drop_without_applying_deltas();
        ctx.memory_mut(|memory| memory.request_focus(enabled_id));
        let (output, rows) = menu_frame(
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(rows[0].clicked(), "focused command must accept Enter");
        output.drop_without_applying_deltas();
        for pressed in [true, false] {
            let (output, rows) = menu_frame(
                &ctx,
                vec![
                    egui::Event::PointerMoved(disabled_center),
                    egui::Event::PointerButton {
                        pos: disabled_center,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
            assert!(!rows[2].enabled());
            assert!(!rows[2].clicked(), "disabled command cannot activate");
            output.drop_without_applying_deltas();
        }
    }

    #[test]
    fn contributed_groups_are_scoped_to_their_category() {
        let mut registry = MenuGroupRegistry::default();
        registry.register(CommandCategory::Create, "Terrain", ["terrain.generate"]);
        registry.register(CommandCategory::Edit, "Site Placement", ["terrain.plant"]);

        let create: Vec<&str> = registry
            .groups_for(&CommandCategory::Create)
            .map(|group| group.label.as_str())
            .collect();
        let edit: Vec<&str> = registry
            .groups_for(&CommandCategory::Edit)
            .map(|group| group.label.as_str())
            .collect();
        let view: Vec<&str> = registry
            .groups_for(&CommandCategory::View)
            .map(|group| group.label.as_str())
            .collect();

        assert_eq!(create, vec!["Terrain"]);
        assert_eq!(edit, vec!["Site Placement"]);
        assert!(view.is_empty(), "no group leaks into an unrelated menu");
    }

    #[test]
    fn custom_category_uses_contributed_group_presentation() {
        let category = CommandCategory::Custom("Refinement".to_string());
        let mut registry = MenuGroupRegistry::default();
        registry.register(
            category.clone(),
            "View only",
            ["refinement.view_massing", "refinement.view_design"],
        );

        assert!(category_has_grouped_presentation(&category, &registry));
        assert_eq!(
            registry
                .groups_for(&category)
                .map(|group| group.label.as_str())
                .collect::<Vec<_>>(),
            vec!["View only"]
        );
    }
}

/// A menu group contributed by a capability plugin at runtime.
///
/// The static specs above can only name core commands — core must not know that
/// walls or terrain exist. Without this, every domain command fell through to
/// the auto-generated "More" catch-all, which is how one menu ended up holding
/// linked models, terrain planting and foundations in a single ungrouped list.
/// A plugin that owns commands now also owns where they appear.
#[derive(Debug, Clone)]
pub struct ContributedMenuGroup {
    pub label: String,
    pub command_ids: Vec<String>,
}

/// Menu groups contributed by capability plugins, rendered after the core
/// groups for the same category.
#[derive(Resource, Default, Debug, Clone)]
pub struct MenuGroupRegistry {
    groups: Vec<(CommandCategory, ContributedMenuGroup)>,
}

impl MenuGroupRegistry {
    pub fn register(
        &mut self,
        category: CommandCategory,
        label: impl Into<String>,
        command_ids: impl IntoIterator<Item = impl Into<String>>,
    ) {
        self.groups.push((
            category,
            ContributedMenuGroup {
                label: label.into(),
                command_ids: command_ids.into_iter().map(Into::into).collect(),
            },
        ));
    }

    pub fn groups_for<'a>(
        &'a self,
        category: &'a CommandCategory,
    ) -> impl Iterator<Item = &'a ContributedMenuGroup> {
        self.groups
            .iter()
            .filter(move |(group_category, _)| group_category == category)
            .map(|(_, group)| group)
    }
}

pub trait MenuGroupAppExt {
    /// Place a capability's commands in a named menu group instead of letting
    /// them fall into "More".
    fn register_menu_group(
        &mut self,
        category: CommandCategory,
        label: impl Into<String>,
        command_ids: impl IntoIterator<Item = impl Into<String>>,
    ) -> &mut Self;
}

impl MenuGroupAppExt for App {
    fn register_menu_group(
        &mut self,
        category: CommandCategory,
        label: impl Into<String>,
        command_ids: impl IntoIterator<Item = impl Into<String>>,
    ) -> &mut Self {
        if !self.world().contains_resource::<MenuGroupRegistry>() {
            self.init_resource::<MenuGroupRegistry>();
        }
        self.world_mut()
            .resource_mut::<MenuGroupRegistry>()
            .register(category, label, command_ids);
        self
    }
}

/// Commands of a grouped category that no core or contributed group names.
/// They would be shown under a catch-all "More" submenu, where nobody can
/// predict them.
fn ungrouped_menu_commands<'a>(
    category: &CommandCategory,
    category_commands: &[&'a CommandDescriptor],
    menu_groups: &MenuGroupRegistry,
) -> Vec<&'a CommandDescriptor> {
    if !category_has_grouped_presentation(category, menu_groups) {
        return Vec::new();
    }
    let grouped: HashSet<&str> = category_menu_groups(category)
        .iter()
        .flat_map(|group| group.command_ids.iter().copied())
        .chain(
            menu_groups
                .groups_for(category)
                .flat_map(|group| group.command_ids.iter().map(String::as_str)),
        )
        .collect();
    category_commands
        .iter()
        .copied()
        .filter(|descriptor| !grouped.contains(descriptor.id.as_str()))
        .collect()
}

/// Startup validation: ids of menu-visible commands that have no named menu
/// group and would therefore fall into "More".
pub(crate) fn ungrouped_menu_command_ids(
    registry: &CommandRegistry,
    menu_groups: &MenuGroupRegistry,
) -> Vec<String> {
    ordered_menu_categories(registry)
        .iter()
        .flat_map(|category| {
            let commands: Vec<&CommandDescriptor> = registry
                .commands()
                .filter(|descriptor| descriptor.show_in_menu && descriptor.category == *category)
                .collect();
            ungrouped_menu_commands(category, &commands, menu_groups)
                .into_iter()
                .map(|descriptor| descriptor.id.clone())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Every command id referenced by the menu bar. Used by startup validation to
/// guarantee menu items only ever drive registered commands.
pub fn all_menu_command_ids() -> Vec<&'static str> {
    [
        FILE_MENU_GROUPS,
        EDIT_MENU_GROUPS,
        CREATE_MENU_GROUPS,
        TOOLS_MENU_GROUPS,
        VIEW_MENU_GROUPS,
    ]
    .iter()
    .flat_map(|groups| groups.iter())
    .flat_map(|group| group.command_ids.iter().copied())
    .collect()
}

pub struct EguiChromePlugin;

/// System set for the egui chrome draw pass.  Other systems that depend on
/// `ViewportUiInset` (e.g. camera viewport) should run `.after(EguiChromeSystems)`.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct EguiChromeSystems;

impl Plugin for EguiChromePlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(EguiPlugin {
            // Disable bindless textures — not yet supported on Metal
            // (see https://github.com/bevyengine/bevy/issues/18149)
            bindless_mode_array_size: None,
            ..default()
        })
        .insert_resource(EguiGlobalSettings {
            auto_create_primary_context: false,
            enable_absorb_bevy_input_system: false,
            enable_ime: false,
            ..default()
        })
        .add_plugins(crate::plugins::outliner::OutlinerPlugin)
        .add_plugins(crate::plugins::dependency_panel::DependencyPanelPlugin)
        .add_plugins(crate::plugins::layers_panel::LayersPanelPlugin)
        .init_resource::<ApplicationBuildInfo>()
        .init_resource::<MenuBarState>()
        .init_resource::<ChromeInputCapture>()
        .init_resource::<EguiWantsInput>()
        .init_resource::<ToolbarDragState>()
        .init_resource::<ViewportContextMenu>()
        .init_resource::<MaterialsWindowState>()
        .init_resource::<LightingWindowState>()
        .init_resource::<RenderSettingsWindowState>()
        .init_resource::<ProjectSettingsWindowState>()
        .init_resource::<ExtensionsWindowState>()
        .init_resource::<AgentConnectionWindowState>()
        .add_systems(
            PreUpdate,
            restrict_egui_context_map_to_primary_window.after(EguiPreUpdateSet::InitContexts),
        )
        .add_systems(
            Update,
            (
                sync_definition_selection_context,
                resolve_context_menu_predicates
                    .run_if(|menu: Res<ViewportContextMenu>| menu.open && menu.needs_predicates),
                draw_egui_chrome.in_set(EguiChromeSystems),
                sync_primary_egui_input_claims.in_set(EguiChromeSystems),
            )
                .chain(),
        );
        #[cfg(feature = "model-api")]
        app.add_systems(
            Update,
            crate::plugins::shared_component_browser::update.before(EguiChromeSystems),
        );
        install_primary_egui_pass(app);
        register_chrome_window_commands(app);
        app.register_viewport_context_command_if(
            "modeling.open_selected_occurrence_definition",
            crate::plugins::definition_browser::can_open_selected_definition,
        );
    }
}

pub const CONNECT_AGENT_COMMAND_ID: &str = "assistant.connect_agent";
pub const ASSISTANT_PANEL_COMMAND_ID: &str = "assistant.toggle_panel";
pub const RENDERER_SETTINGS_COMMAND_ID: &str = "view.toggle_renderer_settings";
pub const EXTENSIONS_COMMAND_ID: &str = "view.toggle_extensions";
pub const PROJECT_SETTINGS_COMMAND_ID: &str = "core.toggle_project_settings";
/// Menu-bar category for everything that brings an AI into the session.
pub const AI_MENU_CATEGORY: &str = "AI";
const AI_TOOLBAR_ID: &str = "assistant";

/// A chrome window or side panel whose visibility a command can drive, so the
/// menu bar, toolbars, shortcuts, the command palette and connected agents all
/// open it through the same registered command.
trait ChromeWindow:
    Resource + bevy::ecs::component::Component<Mutability = bevy::ecs::component::Mutable>
{
    fn visible_mut(&mut self) -> &mut bool;
    fn is_visible(&self) -> bool;
    /// Reset transient per-showing state when the window opens.
    fn on_shown(&mut self) {}
}

macro_rules! impl_chrome_window {
    ($($state:ty),+ $(,)?) => {
        $(impl ChromeWindow for $state {
            fn visible_mut(&mut self) -> &mut bool {
                &mut self.visible
            }

            fn is_visible(&self) -> bool {
                self.visible
            }
        })+
    };
}

impl_chrome_window!(
    crate::plugins::property_edit::PropertyInspectorState,
    RightSidebarState,
    RenderSettingsWindowState,
    ProjectSettingsWindowState,
    ExtensionsWindowState,
);

impl ChromeWindow for AgentConnectionWindowState {
    fn visible_mut(&mut self) -> &mut bool {
        &mut self.visible
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn on_shown(&mut self) {
        self.copy_status = None;
    }
}

/// Show, hide or toggle a chrome window. `{"visible": bool}` sets it
/// explicitly; without it the command toggles.
fn execute_toggle_chrome_window<W: ChromeWindow>(
    world: &mut World,
    parameters: &serde_json::Value,
) -> Result<crate::plugins::command_registry::CommandResult, String> {
    let mut window = world
        .get_resource_mut::<W>()
        .ok_or_else(|| "This window is not available in the current app".to_string())?;
    let requested = parameters
        .get("visible")
        .and_then(serde_json::Value::as_bool);
    let visible = requested.unwrap_or(!*window.visible_mut());
    *window.visible_mut() = visible;
    if visible {
        window.on_shown();
    }
    Ok(crate::plugins::command_registry::CommandResult {
        output: Some(serde_json::json!({ "visible": visible })),
        ..Default::default()
    })
}

fn chrome_window_shown<W: ChromeWindow>(world: &World) -> bool {
    world
        .get_resource::<W>()
        .is_some_and(|window| window.is_visible())
}

struct ChromeWindowCommand {
    id: &'static str,
    label: &'static str,
    description: &'static str,
    category: CommandCategory,
    shortcut: Option<&'static str>,
    icon: Option<&'static str>,
}

fn register_chrome_window_command<W: ChromeWindow>(app: &mut App, command: ChromeWindowCommand) {
    use crate::plugins::command_registry::CommandRegistryAppExt;

    app.register_toggle_command(
        CommandDescriptor {
            id: command.id.to_string(),
            label: command.label.to_string(),
            description: command.description.to_string(),
            category: command.category,
            parameters: Some(serde_json::json!({
                "type": "object",
                "properties": {
                    "visible": {
                        "type": "boolean",
                        "description": "Show (true) or hide (false). Omit to toggle."
                    }
                }
            })),
            default_shortcut: command.shortcut.map(str::to_string),
            icon: command.icon.map(str::to_string),
            hint: Some(command.description.to_string()),
            requires_selection: false,
            show_in_menu: true,
            version: 1,
            activates_tool: None,
            capability_id: None,
        },
        execute_toggle_chrome_window::<W>,
        chrome_window_shown::<W>,
    );
}

fn register_chrome_window_commands(app: &mut App) {
    use crate::plugins::toolbar::{ToolbarRegistryAppExt, ToolbarSection};

    let ai = || CommandCategory::Custom(AI_MENU_CATEGORY.to_string());
    register_chrome_window_command::<AgentConnectionWindowState>(
        app,
        ChromeWindowCommand {
            id: CONNECT_AGENT_COMMAND_ID,
            label: "Connect an AI Agent\u{2026}",
            description: "Connect your own AI agent to this model over MCP",
            category: ai(),
            shortcut: None,
            icon: Some("icon.agent_connect"),
        },
    );
    register_chrome_window_command::<RightSidebarState>(
        app,
        ChromeWindowCommand {
            id: ASSISTANT_PANEL_COMMAND_ID,
            label: "Assistant",
            description: "Show or hide the built-in assistant side panel",
            category: ai(),
            shortcut: Some("Ctrl/Cmd+J"),
            icon: Some("icon.assistant"),
        },
    );
    register_chrome_window_command::<crate::plugins::property_edit::PropertyInspectorState>(
        app,
        ChromeWindowCommand {
            id: "view.toggle_properties",
            label: "Properties",
            description: "Show or hide the property inspector, which follows the selection",
            category: CommandCategory::View,
            shortcut: Some("Ctrl/Cmd+I"),
            icon: None,
        },
    );
    register_chrome_window_command::<RenderSettingsWindowState>(
        app,
        ChromeWindowCommand {
            id: RENDERER_SETTINGS_COMMAND_ID,
            label: "Renderer\u{2026}",
            description: "Adjust renderer, tonemapping, and paper drawing settings",
            category: CommandCategory::View,
            shortcut: None,
            icon: None,
        },
    );
    register_chrome_window_command::<ExtensionsWindowState>(
        app,
        ChromeWindowCommand {
            id: EXTENSIONS_COMMAND_ID,
            label: "Extensions\u{2026}",
            description: "Enable or disable optional extensions",
            category: CommandCategory::View,
            shortcut: None,
            icon: None,
        },
    );
    register_chrome_window_command::<ProjectSettingsWindowState>(
        app,
        ChromeWindowCommand {
            id: PROJECT_SETTINGS_COMMAND_ID,
            label: "Project Settings\u{2026}",
            description: "Set model-level units, precision, snapping, and grid defaults",
            category: CommandCategory::File,
            shortcut: None,
            icon: None,
        },
    );
    app.register_toolbar(ToolbarDescriptor {
        id: AI_TOOLBAR_ID.to_string(),
        label: "AI".to_string(),
        default_dock: ToolbarDock::Top,
        default_visible: true,
        sections: vec![ToolbarSection {
            label: "Agent".to_string(),
            command_ids: vec![
                CONNECT_AGENT_COMMAND_ID.to_string(),
                ASSISTANT_PANEL_COMMAND_ID.to_string(),
            ],
        }],
    });
}

#[derive(Resource, Default, Debug, Clone)]
pub(crate) struct ViewportContextMenu {
    open: bool,
    position: egui::Pos2,
    just_opened: bool,
    needs_predicates: bool,
    excluded_commands: HashSet<String>,
    /// The object under the pointer when it is nested in the selected
    /// aggregate, with its display label: offered as its own Properties entry.
    pointed_object: Option<(u64, String)>,
}

fn resolve_context_menu_predicates(world: &mut World) {
    let position = world.resource::<ViewportContextMenu>().position;
    let pointed_object = crate::plugins::selection::select_for_context_menu(
        world,
        Vec2::new(position.x, position.y),
    )
    .and_then(|id| {
        let entity = crate::plugins::commands::find_entity_by_element_id_readonly(world, id)?;
        let label = crate::plugins::entity_labels::entity_label(world, entity)
            .unwrap_or_else(|| format!("Object {}", id.0));
        Some((id.0, label))
    });
    world.resource_mut::<ViewportContextMenu>().pointed_object = pointed_object;
    let predicates = world
        .resource::<ViewportContextCommandRegistry>()
        .predicates
        .clone();
    let excluded = predicates
        .into_iter()
        .filter_map(|(id, applies)| (!applies(world)).then_some(id))
        .collect();
    let mut menu = world.resource_mut::<ViewportContextMenu>();
    menu.excluded_commands = excluded;
    menu.needs_predicates = false;
}

impl ViewportContextMenu {
    #[allow(dead_code)]
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }
}

#[derive(Resource, Default, Debug, Clone)]
struct AgentConnectionWindowState {
    visible: bool,
    copy_status: Option<String>,
}

fn build_agent_onboarding_prompt(instance_id: &str, http_url: &str, pairing_code: &str) -> String {
    format!(
        "Connect to the running Talos3D instance at this MCP endpoint:\n\n\
         {http_url}\n\n\
         Expected instance id: {instance_id}\n\n\
         Before MCP initialization, redeem this single-use local pairing code by POSTing one \
         JSON object to `{http_url}/pair`:\n\n\
         {{\"pairing_code\":\"{pairing_code}\",\"agent_name\":\"<your agent name>\"}}\n\n\
         The response contains a separate `access_token`. Authenticate every subsequent HTTP \
         MCP request with `Authorization: Bearer <access_token>`. The pairing code is not an \
         access token and must fail if replayed. This local-desktop handoff is authorized by \
         the user who opened Talos3D's Connect an AI Agent window; it does not establish a \
         named delegated user identity. Send the code and token only to this loopback host, \
         never log or persist either value, and discard the token when this app exits.\n\n\
         After connecting, call `negotiate_agent_session` first. Send an Agent Hello that \
         identifies your client, describes my current task, requests the narrowest suitable \
         capability profile, and accurately declares support for agent skills, MCP resources \
         and prompts, images, notifications, and interactive approval.\n\n\
         Do not fetch or parse the full tool catalog to discover this first call. Invoke it as \
         one structured MCP `tools/call` request; do not concatenate JSON fragments. Its exact \
         argument shape is:\n\n\
         {{\"agent_name\":\"<your agent name>\",\"agent_version\":\"<version if known>\",\
         \"protocol\":\"mcp\",\"task\":\"<the user's current task>\",\
         \"requested_profile\":\"authoring\",\"delegation_mode\":\"user_delegated\",\
         \"supports\":{{\"agent_skills\":true,\"mcp_resources_and_prompts\":true,\
         \"images\":true,\"notifications\":false,\"interactive_approval\":false,\
         \"lifecycle_hooks\":false}}}}\n\n\
         Set `lifecycle_hooks` true only when onboarding initialized an MCP-backed lifecycle \
         adapter for this client. When true, Agent Welcome returns a rule-free hook projection \
         generated from the live guidance contract. Register this MCP connection under the \
         stable client name `talos3d` so the projection can address it. Hooks are optional; \
         the server enforces the same mutation admission without them.\n\n\
         If you are using raw HTTP instead of an MCP client, serialize exactly one JSON-RPC \
         object whose method is `tools/call`, whose params.name is \
         `negotiate_agent_session`, and whose params.arguments is the object above. Use a JSON \
         serializer or a literal single object; never append multiple objects or shell-built \
         fragments.\n\n\
         Confirm that Agent Welcome returns instance id `{instance_id}` before acting. Call \
         `get_agent_guidance_packet` to load the authoritative guidance and all must-read cards \
         through bounded MCP pages until `delivery_complete`, then follow `get_agent_guidance_state`. \
         Treat guidance served by the \
         running instance as authoritative, fetch task-specific knowledge progressively, and \
         do not begin model edits until all required bootstrap steps are complete. Verify \
         that its security.authentication_assurance is \
         `instance_bound_ephemeral_bearer_from_one_time_pairing`. Do not interpret a capability profile as \
         authentication or authorization.\n\n\
         Agent Welcome also reports `instance.current_document_path` and \
         `instance.document_dirty`. If the requested input path is already the current clean \
         document, treat the open step as satisfied and do not reload it. If you call \
         `load_project` with that same clean path anyway, the operation is idempotent.\n\n\
         When authoring, probe Talos3D's curated recipe, parametric, definition, and prior \
         paths before creating geometry. If no curated path exists, report the CorpusGap \
         instead of improvising construction knowledge. Validate with structured geometric \
         checks and inspect rendered output before declaring success."
    )
}

fn build_codex_guidance_hooks_config() -> String {
    serde_json::to_string_pretty(&serde_json::json!({
        "description": "Optional Codex lifecycle projection for the Talos3D MCP guidance harness.",
        "hooks": {
            "PreToolUse": [{
                "matcher": "^mcp__talos3d__.*$",
                "hooks": [{
                    "type": "mcp_tool",
                    "server": "talos3d",
                    "tool": "agent_guidance_preflight",
                    "input": {
                        "client_session_id": "${session_id}",
                        "turn_id": "${turn_id}",
                        "proposed_tool": "${tool_name}",
                        "proposed_input": "${tool_input}"
                    },
                    "timeout": 10,
                    "statusMessage": "Checking live Talos3D guidance"
                }]
            }],
            "PostCompact": [{
                "matcher": "manual|auto",
                "hooks": [{
                    "type": "mcp_tool",
                    "server": "talos3d",
                    "tool": "agent_guidance_after_compact",
                    "input": {
                        "client_session_id": "${session_id}",
                        "reason": "compact"
                    },
                    "timeout": 10,
                    "statusMessage": "Restoring live Talos3D guidance"
                }]
            }],
            "Stop": [{
                "hooks": [{
                    "type": "mcp_tool",
                    "server": "talos3d",
                    "tool": "agent_guidance_completion_check",
                    "input": {
                        "client_session_id": "${session_id}",
                        "stop_hook_active": "${stop_hook_active}",
                        "last_assistant_message": "${last_assistant_message}"
                    },
                    "timeout": 10,
                    "statusMessage": "Checking Talos3D completion evidence"
                }]
            }]
        }
    }))
    .expect("static Codex hook configuration serializes")
}

/// Stable input claim published by the chrome pass for viewport consumers.
///
/// `bevy_egui::EguiWantsInput` is useful, but it is a reactive egui integration
/// detail. Viewport tools need a semantic contract that survives scheduling
/// changes and includes Talos3D chrome state such as an open viewport context
/// menu. This resource is intentionally consumed by `InputOwnership` and UX
/// tests rather than by individual menu widgets.
#[derive(Resource, Default, Debug, Clone, PartialEq, Eq)]
pub struct ChromeInputCapture {
    pointer: bool,
    keyboard: bool,
    pointer_grab_active: bool,
}

#[derive(Debug, Copy, Clone, Default, PartialEq, Eq)]
struct ChromeInputFrameClaim {
    pointer_claimed: bool,
    keyboard_claimed: bool,
    pointer_pressed: bool,
    pointer_down: bool,
    pointer_released: bool,
}

impl ChromeInputCapture {
    pub fn wants_any_pointer_input(&self) -> bool {
        self.pointer
    }

    pub fn wants_any_keyboard_input(&self) -> bool {
        self.keyboard
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn update_from_frame(&mut self, claim: ChromeInputFrameClaim) {
        if claim.pointer_pressed && claim.pointer_claimed {
            self.pointer_grab_active = true;
        }

        let active_grab_this_frame = self.pointer_grab_active;
        self.pointer = claim.pointer_claimed || active_grab_this_frame;
        self.keyboard = claim.keyboard_claimed;

        if claim.pointer_released && !claim.pointer_down {
            self.pointer_grab_active = false;
        }
        if !claim.pointer_down && !claim.pointer_released {
            self.pointer_grab_active = false;
        }
    }
}

/// The primary egui context whose pass Talos3D has begun and not yet ended.
///
/// bevy_egui 0.42 removed single-pass mode. Talos3D chrome, tools and overlays
/// draw from ordered `Update` systems (input ownership and viewport insets
/// read their results in the same frame), so the primary pass is driven
/// manually around `Update`, as `EguiContextSettings::run_manually` documents.
/// `EguiPrimaryContextPass` systems still run inside that pass.
#[derive(Resource, Default)]
struct PrimaryEguiPass(Option<Entity>);

fn install_primary_egui_pass(app: &mut App) {
    app.init_resource::<PrimaryEguiPass>()
        .add_observer(run_primary_egui_context_manually)
        .add_systems(
            PreUpdate,
            begin_primary_egui_pass.in_set(EguiPreUpdateSet::BeginPass),
        )
        .add_systems(
            PostUpdate,
            end_primary_egui_pass.in_set(EguiPostUpdateSet::EndPass),
        );
}

fn run_primary_egui_context_manually(
    added: On<Add<PrimaryEguiContext>>,
    mut settings: Query<&mut EguiContextSettings>,
) {
    if let Ok(mut settings) = settings.get_mut(added.entity) {
        settings.run_manually = true;
    }
}

fn begin_primary_egui_pass(
    mut pass: ResMut<PrimaryEguiPass>,
    mut contexts: Query<(Entity, &mut EguiContext, &mut EguiInput), With<PrimaryEguiContext>>,
) {
    pass.0 = contexts
        .iter_mut()
        .next()
        .map(|(entity, mut context, mut input)| {
            context.get_mut().begin_pass(input.take());
            entity
        });
}

fn end_primary_egui_pass(world: &mut World) {
    let Some(entity) = world.resource_mut::<PrimaryEguiPass>().0.take() else {
        return;
    };
    // A context despawned mid-frame has no pass left to end.
    if !world
        .get_entity(entity)
        .is_ok_and(|entity| entity.contains::<EguiContext>())
    {
        return;
    }
    let _ = world.try_run_schedule(EguiPrimaryContextPass);
    let Ok(mut entity) = world.get_entity_mut(entity) else {
        return;
    };
    let Some(output) = entity
        .get_mut::<EguiContext>()
        .map(|mut context| context.get_mut().end_pass())
    else {
        return;
    };
    if let Some(mut full_output) = entity.get_mut::<EguiFullOutput>() {
        **full_output = Some(output);
    }
}

fn restrict_egui_context_map_to_primary_window(
    mut map: ResMut<WindowToEguiContextMap>,
    primary_window: Query<Entity, With<PrimaryWindow>>,
    primary_context: Query<Entity, With<PrimaryEguiContext>>,
) {
    let Ok(window_entity) = primary_window.single() else {
        return;
    };
    let Some(context_entity) = primary_context.iter().next() else {
        return;
    };

    let map_is_exact = map.context_to_window.len() == 1
        && map.context_to_window.get(&context_entity) == Some(&window_entity)
        && map.window_to_contexts.len() == 1
        && map
            .window_to_contexts
            .get(&window_entity)
            .is_some_and(|contexts| contexts.len() == 1 && contexts.contains(&context_entity));
    if map_is_exact {
        return;
    }

    map.context_to_window.clear();
    map.window_to_contexts.clear();
    map.context_to_window.insert(context_entity, window_entity);
    map.window_to_contexts
        .entry(window_entity)
        .or_default()
        .insert(context_entity);
}

#[cfg(test)]
mod primary_egui_pass_tests {
    use super::{
        install_primary_egui_pass, primary_egui_input_claims, remaining_available_rect,
        show_top_level_panel,
    };
    use bevy::prelude::*;
    use bevy_egui::{
        egui, EguiContext, EguiContextSettings, EguiFullOutput, EguiPrimaryContextPass,
        PrimaryEguiContext,
    };

    #[derive(Resource, Default)]
    struct DrawnPasses {
        update: Option<u64>,
        primary_context_pass: Option<u64>,
    }

    fn draw_label(ctx: &egui::Context) -> u64 {
        egui::Area::new(egui::Id::new("pass_probe")).show(ctx, |ui| ui.label("probe"));
        ctx.cumulative_pass_nr()
    }

    #[test]
    fn update_and_primary_context_pass_systems_draw_into_one_pass() {
        let mut app = App::new();
        app.init_resource::<DrawnPasses>();
        install_primary_egui_pass(&mut app);
        app.add_systems(
            Update,
            |mut contexts: Query<&mut EguiContext, With<PrimaryEguiContext>>,
             mut drawn: ResMut<DrawnPasses>| {
                drawn.update = contexts
                    .single_mut()
                    .ok()
                    .map(|mut c| draw_label(c.get_mut()));
            },
        )
        .add_systems(
            EguiPrimaryContextPass,
            |mut contexts: Query<&mut EguiContext, With<PrimaryEguiContext>>,
             mut drawn: ResMut<DrawnPasses>| {
                drawn.primary_context_pass = contexts
                    .single_mut()
                    .ok()
                    .map(|mut c| draw_label(c.get_mut()));
            },
        );
        let context = app.world_mut().spawn(PrimaryEguiContext).id();

        app.update();

        let mut entity = app.world_mut().entity_mut(context);
        assert!(entity.get::<EguiContextSettings>().unwrap().run_manually);
        let output = entity
            .get_mut::<EguiFullOutput>()
            .unwrap()
            .0
            .take()
            .unwrap();
        assert!(!output.shapes.is_empty());
        output.drop_without_applying_deltas();
        let drawn = app.world().resource::<DrawnPasses>();
        assert!(drawn.update.is_some());
        assert_eq!(drawn.update, drawn.primary_context_pass);
    }

    #[test]
    fn manual_panels_leave_viewport_pointer_available_and_capture_chrome() {
        let ctx = egui::Context::default();
        for pointer in [
            egui::pos2(400.0, 300.0),
            egui::pos2(40.0, 15.0),
            egui::pos2(50.0, 200.0),
            egui::pos2(400.0, 300.0),
        ] {
            // Two frames exercise both current-pass and prior-pass hit testing.
            for _ in 0..2 {
                ctx.begin_pass(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 600.0),
                    )),
                    events: vec![egui::Event::PointerMoved(pointer)],
                    ..Default::default()
                });
                show_top_level_panel(egui::Panel::top("probe_top").exact_size(30.0), &ctx, |_| {});
                show_top_level_panel(
                    egui::Panel::left("probe_left").exact_size(100.0),
                    &ctx,
                    |_| {},
                );
                let viewport = remaining_available_rect(&ctx).contains(pointer);
                assert_eq!(
                    primary_egui_input_claims(&ctx).is_pointer_over_area(),
                    !viewport,
                    "pointer {pointer:?}"
                );
                assert_eq!(
                    primary_egui_input_claims(&ctx).wants_pointer_input(),
                    !viewport,
                    "pointer {pointer:?}"
                );
                ctx.end_pass().drop_without_applying_deltas();
            }
        }
    }

    #[test]
    fn floating_window_keeps_pointer_capture_inside_remaining_viewport() {
        let ctx = egui::Context::default();
        for frame in 0..3 {
            ctx.begin_pass(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                events: vec![egui::Event::PointerMoved(egui::pos2(350.0, 250.0))],
                ..Default::default()
            });
            show_top_level_panel(egui::Panel::top("probe_top").exact_size(30.0), &ctx, |_| {});
            egui::Window::new("Floating properties")
                .fixed_pos(egui::pos2(300.0, 200.0))
                .fixed_size(egui::vec2(200.0, 150.0))
                .show(&ctx, |ui| {
                    ui.button("Action").clicked();
                });
            assert!(remaining_available_rect(&ctx).contains(egui::pos2(350.0, 250.0)));
            // egui registers a newly created floating area on its first pass.
            if frame > 0 {
                assert!(
                    primary_egui_input_claims(&ctx).wants_any_pointer_input(),
                    "frame {frame}"
                );
            }
            ctx.end_pass().drop_without_applying_deltas();
        }
    }

    #[test]
    fn top_level_panels_from_separate_calls_share_one_pass_area() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let input = || egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };

        ctx.begin_pass(input());
        assert_eq!(remaining_available_rect(&ctx), screen);
        show_top_level_panel(egui::Panel::top("probe_top").exact_size(30.0), &ctx, |_| {});
        let after_top = remaining_available_rect(&ctx);
        show_top_level_panel(
            egui::Panel::left("probe_left").exact_size(100.0),
            &ctx,
            |_| {},
        );
        let after_left = remaining_available_rect(&ctx);
        ctx.end_pass().drop_without_applying_deltas();

        assert!(after_top.min.y >= 30.0 && after_top.max == screen.max);
        assert!(after_left.min.x >= 100.0 && after_left.min.y == after_top.min.y);

        ctx.begin_pass(input());
        assert_eq!(remaining_available_rect(&ctx), screen);
        ctx.end_pass().drop_without_applying_deltas();
    }
}

#[cfg(test)]
mod chrome_input_capture_tests {
    use super::{
        build_agent_onboarding_prompt, build_codex_guidance_hooks_config,
        restrict_egui_context_map_to_primary_window, ChromeInputCapture, ChromeInputFrameClaim,
    };
    use bevy::{prelude::*, window::PrimaryWindow};
    use bevy_egui::{input::WindowToEguiContextMap, PrimaryEguiContext};

    #[test]
    fn open_context_menu_claims_pointer_and_keyboard() {
        let mut capture = ChromeInputCapture::default();

        capture.update_from_frame(ChromeInputFrameClaim {
            pointer_claimed: true,
            keyboard_claimed: true,
            ..Default::default()
        });

        assert!(capture.wants_any_pointer_input());
        assert!(capture.wants_any_keyboard_input());
    }

    #[test]
    fn agent_onboarding_prompt_is_bound_to_live_instance() {
        let prompt = build_agent_onboarding_prompt(
            "talos3d-architecture-app-1234",
            "http://127.0.0.1:25020/mcp",
            "test-session-token",
        );

        assert!(prompt.contains("http://127.0.0.1:25020/mcp"));
        assert!(prompt.contains("talos3d-architecture-app-1234"));
        assert!(prompt.contains("negotiate_agent_session"));
        assert!(prompt.contains("Do not fetch or parse the full tool catalog"));
        assert!(prompt.contains("\"requested_profile\":\"authoring\""));
        assert!(prompt.contains("params.arguments"));
        assert!(prompt.contains("never append multiple objects"));
        assert!(prompt.contains("/mcp/pair"));
        assert!(prompt.contains("\"pairing_code\":\"test-session-token\""));
        assert!(prompt.contains("pairing code is not an access token"));
        assert!(prompt.contains("must fail if replayed"));
        assert!(prompt.contains("instance_bound_ephemeral_bearer_from_one_time_pairing"));
        assert!(prompt.contains("instance.current_document_path"));
        assert!(prompt.contains("do not reload it"));
        assert!(!prompt.contains("Do not verify"));
        assert!(prompt.contains("CorpusGap"));
        assert!(prompt.contains("get_agent_guidance_packet"));
        assert!(prompt.contains("\"lifecycle_hooks\":false"));
        assert!(!prompt.contains("AWS"));
        assert!(!prompt.contains("Cloudflare"));
    }

    #[test]
    fn codex_guidance_hooks_are_rule_free_mcp_projections() {
        let config = build_codex_guidance_hooks_config();
        let parsed: serde_json::Value = serde_json::from_str(&config).unwrap();
        assert!(config.contains("agent_guidance_preflight"));
        assert!(config.contains("agent_guidance_after_compact"));
        assert!(config.contains("agent_guidance_completion_check"));
        assert!(config.contains("\"server\": \"talos3d\""));
        assert!(!config.contains("CorpusGap"));
        assert!(!config.contains("create_box"));
        assert!(parsed.get("hooks").is_some());
    }

    #[test]
    fn pointer_press_started_in_chrome_captures_release_frame() {
        let mut capture = ChromeInputCapture::default();

        capture.update_from_frame(ChromeInputFrameClaim {
            pointer_claimed: true,
            pointer_pressed: true,
            pointer_down: true,
            ..Default::default()
        });
        assert!(capture.wants_any_pointer_input());

        capture.update_from_frame(ChromeInputFrameClaim {
            pointer_released: true,
            ..Default::default()
        });
        assert!(capture.wants_any_pointer_input());

        capture.update_from_frame(ChromeInputFrameClaim::default());
        assert!(!capture.wants_any_pointer_input());
    }

    #[test]
    fn pointer_press_started_in_viewport_does_not_create_chrome_grab() {
        let mut capture = ChromeInputCapture::default();

        capture.update_from_frame(ChromeInputFrameClaim {
            pointer_pressed: true,
            pointer_down: true,
            ..Default::default()
        });

        assert!(!capture.wants_any_pointer_input());
    }

    #[test]
    fn egui_context_map_is_restricted_to_primary_window() {
        let mut app = App::new();
        app.init_resource::<WindowToEguiContextMap>();
        let primary_window = app
            .world_mut()
            .spawn((Window::default(), PrimaryWindow))
            .id();
        let stale_window = app.world_mut().spawn(Window::default()).id();
        let primary_context = app.world_mut().spawn(PrimaryEguiContext).id();
        let stale_context = app.world_mut().spawn_empty().id();

        {
            let mut map = app.world_mut().resource_mut::<WindowToEguiContextMap>();
            map.context_to_window
                .insert(primary_context, primary_window);
            map.context_to_window.insert(stale_context, stale_window);
            map.window_to_contexts
                .entry(primary_window)
                .or_default()
                .insert(primary_context);
            map.window_to_contexts
                .entry(stale_window)
                .or_default()
                .insert(stale_context);
        }

        app.add_systems(Update, restrict_egui_context_map_to_primary_window);
        app.update();

        let map = app.world().resource::<WindowToEguiContextMap>();
        assert_eq!(map.context_to_window.len(), 1);
        assert_eq!(
            map.context_to_window.get(&primary_context),
            Some(&primary_window)
        );
        assert_eq!(map.window_to_contexts.len(), 1);
        assert!(map
            .window_to_contexts
            .get(&primary_window)
            .is_some_and(|contexts| contexts.len() == 1 && contexts.contains(&primary_context)));
    }
}

#[derive(Resource, Default, Debug, Clone)]
pub struct RenderSettingsWindowState {
    pub visible: bool,
}

#[derive(Resource, Default, Debug, Clone)]
pub struct ProjectSettingsWindowState {
    pub visible: bool,
}

#[derive(Resource, Default, Debug, Clone)]
pub struct LightingWindowState {
    pub visible: bool,
}

#[derive(Resource, Default, Debug, Clone)]
pub struct ExtensionsWindowState {
    pub visible: bool,
}

/// Returns `true` if a menu/toolbar item for this command should be visible
/// given the current capability activation state.
///
/// Commands without a `capability_id` are always visible (they're part of the
/// core workspace). Commands with one are hidden when the user has disabled
/// that capability through the Extensions panel.
#[inline]
fn command_capability_enabled(
    descriptor: &CommandDescriptor,
    activation: &CapabilityActivation,
) -> bool {
    match &descriptor.capability_id {
        Some(id) => activation.is_enabled(id),
        None => true,
    }
}

fn command_context_available(
    descriptor: &CommandDescriptor,
    drafting_state: &DraftingWorkspaceState,
) -> bool {
    if descriptor.id == "core.export_drawing_pdf" {
        return crate::plugins::drawing_export::pdf_export_available_for_drafting(drafting_state);
    }
    if drafting_state.is_active() && descriptor.id == "view.projection_perspective" {
        return false;
    }
    true
}

fn category_menu_groups(
    category: &crate::plugins::command_registry::CommandCategory,
) -> &'static [MenuSubmenuSpec] {
    use crate::plugins::command_registry::CommandCategory;

    match category {
        CommandCategory::File => FILE_MENU_GROUPS,
        CommandCategory::Edit => EDIT_MENU_GROUPS,
        CommandCategory::Create => CREATE_MENU_GROUPS,
        CommandCategory::Tools => TOOLS_MENU_GROUPS,
        CommandCategory::View => VIEW_MENU_GROUPS,
        CommandCategory::Custom(_) => &[],
    }
}

fn category_has_grouped_presentation(
    category: &crate::plugins::command_registry::CommandCategory,
    menu_groups: &MenuGroupRegistry,
) -> bool {
    !category_menu_groups(category).is_empty() || menu_groups.groups_for(category).next().is_some()
}

fn ordered_menu_categories_for_bar(
    registry: &CommandRegistry,
) -> Vec<crate::plugins::command_registry::CommandCategory> {
    use crate::plugins::command_registry::CommandCategory;

    let discovered = ordered_menu_categories(registry);
    let mut ordered = Vec::new();

    for preferred in [
        CommandCategory::File,
        CommandCategory::Edit,
        CommandCategory::Create,
        CommandCategory::Tools,
        CommandCategory::View,
    ] {
        if discovered.iter().any(|category| category == &preferred) {
            ordered.push(preferred);
        }
    }

    for category in discovered {
        if !ordered
            .iter()
            .any(|ordered_category| ordered_category == &category)
        {
            ordered.push(category);
        }
    }
    ordered
}

fn visible_menu_commands_for_category<'a>(
    registry: &'a CommandRegistry,
    category: &crate::plugins::command_registry::CommandCategory,
    activation: &CapabilityActivation,
    drafting_state: &DraftingWorkspaceState,
) -> Vec<&'a CommandDescriptor> {
    registry
        .commands()
        .filter(|descriptor| {
            descriptor.show_in_menu
                && descriptor.category == *category
                && command_capability_enabled(descriptor, activation)
                && command_context_available(descriptor, drafting_state)
        })
        .collect()
}

fn draw_command_menu_button(
    ui: &mut egui::Ui,
    descriptor: &CommandDescriptor,
    selection_count: usize,
    pending_command_invocations: &mut PendingCommandInvocations,
    status_bar_data: &mut StatusBarData,
    hovered_menu_hint: &mut Option<String>,
    toggle_states: &CommandToggleStates,
) {
    let enabled = !descriptor.requires_selection || selection_count > 0;
    if let Some(menu) = toggle_states.choice_menu(&descriptor.id) {
        draw_choice_command_submenu(
            ui,
            descriptor,
            menu,
            enabled,
            pending_command_invocations,
            status_bar_data,
            hovered_menu_hint,
        );
        return;
    }
    let shortcut = descriptor
        .default_shortcut
        .as_deref()
        .map(format_shortcut_for_platform);
    let response = menu_row_button_state(
        ui,
        enabled,
        toggle_states.get(&descriptor.id),
        toggle_states.label_for(descriptor),
        shortcut.as_deref(),
    )
    .on_hover_text(command_tooltip_text(descriptor));
    if enabled && response.contains_pointer() {
        *hovered_menu_hint = descriptor.hint.clone();
    }
    if enabled && response.clicked() {
        queue_visible_command(
            ui.ctx(),
            pending_command_invocations,
            status_bar_data,
            descriptor,
        );
    }
}

/// A choice command is a submenu of radio-style rows. Each row invokes the
/// command with its explicit value; the active value is checked.
fn draw_choice_command_submenu(
    ui: &mut egui::Ui,
    descriptor: &CommandDescriptor,
    menu: &CommandChoiceMenu,
    enabled: bool,
    pending_command_invocations: &mut PendingCommandInvocations,
    status_bar_data: &mut StatusBarData,
    hovered_menu_hint: &mut Option<String>,
) {
    menu_submenu(ui, &descriptor.label, |ui| {
        for choice in &menu.choices {
            let response = menu_row_button_state(
                ui,
                enabled,
                Some(menu.is_checked(choice)),
                &choice.label,
                None,
            );
            if enabled && response.contains_pointer() {
                *hovered_menu_hint = descriptor.hint.clone();
            }
            if enabled && response.clicked() {
                egui::Popup::close_all(ui.ctx());
                status_bar_data.begin_command(format!("{}: {}", descriptor.label, choice.label));
                queue_command_invocation_resource(
                    pending_command_invocations,
                    descriptor.id.clone(),
                    menu.parameters_for(choice),
                );
            }
        }
    });
}

/// Every menu row (commands, toggles and cascades) uses the same leading
/// check column and native egui button. This keeps labels aligned and preserves
/// hover/focus feedback, disabled semantics and keyboard/accessibility actions.
const MENU_CHECK_GUTTER: f32 = 16.0;
const MENU_ROW_WIDTH: f32 = 260.0;
const MENU_ROW_HEIGHT: f32 = 24.0;
const MENU_SHORTCUT_GAP: f32 = 20.0;

fn chrome_menu_style(style: &mut egui::Style) {
    egui::containers::menu::menu_style(style);
    style.spacing.button_padding = egui::vec2(6.0, 3.0);
    style.spacing.interact_size.y = MENU_ROW_HEIGHT;
    style.spacing.item_spacing.y = 2.0;
}

fn chrome_menu_button<'a>(label: &'a str, checked: bool) -> egui::Button<'a> {
    use egui::AtomExt as _;
    let check = (if checked { "✓" } else { "" }).atom_size(egui::vec2(MENU_CHECK_GUTTER, 16.0));
    egui::Button::new((check, label.atom_shrink(true)))
        .gap(0.0)
        .min_size(egui::vec2(MENU_ROW_WIDTH, MENU_ROW_HEIGHT))
        .truncate()
}

fn menu_submenu<R>(ui: &mut egui::Ui, label: &str, contents: impl FnOnce(&mut egui::Ui) -> R) {
    egui::containers::menu::SubMenuButton::from_button(
        chrome_menu_button(label, false)
            .right_text(egui::containers::menu::SubMenuButton::RIGHT_ARROW),
    )
    .ui(ui, contents);
}

fn menu_section_heading(ui: &mut egui::Ui, label: &str) {
    ui.allocate_ui_with_layout(
        egui::vec2(MENU_ROW_WIDTH, 14.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(ui.spacing().button_padding.x + MENU_CHECK_GUTTER);
            ui.label(egui::RichText::new(label).small().color(CHROME_MUTED));
        },
    );
}

fn menu_row_button(ui: &mut egui::Ui, label: impl Into<String>) -> egui::Response {
    menu_row_button_enabled(ui, true, label)
}

fn menu_row_button_enabled(
    ui: &mut egui::Ui,
    enabled: bool,
    label: impl Into<String>,
) -> egui::Response {
    let label = label.into();
    menu_row_button_state(ui, enabled, None, &label, None)
}

fn menu_row_button_with_shortcut(
    ui: &mut egui::Ui,
    enabled: bool,
    label: &str,
    shortcut: Option<&str>,
) -> egui::Response {
    menu_row_button_state(ui, enabled, None, label, shortcut)
}

fn menu_row_button_state(
    ui: &mut egui::Ui,
    enabled: bool,
    toggle_state: Option<bool>,
    label: &str,
    shortcut: Option<&str>,
) -> egui::Response {
    use egui::AtomExt as _;
    let mut button = chrome_menu_button(label, toggle_state == Some(true));
    if let Some(shortcut) = shortcut {
        button = button.shortcut_text((
            egui::Atom::default().atom_size(egui::vec2(MENU_SHORTCUT_GAP, 0.0)),
            shortcut,
        ));
    }
    let response = ui.add_enabled(enabled, button);
    if let Some(checked) = toggle_state {
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Button,
                enabled && ui.is_enabled(),
                checked,
                label,
            )
        });
    }
    response
}

/// Render a `default_shortcut` the way the host platform writes it.
///
/// Descriptors declare shortcuts portably as `Ctrl/Cmd+Shift+O`. Showing that
/// raw string makes every macOS menu read like a cross-platform cheat sheet, so
/// collapse it to the native glyphs there and to plain `Ctrl+` elsewhere.
pub(crate) fn format_shortcut_for_platform(shortcut: &str) -> String {
    if cfg!(target_os = "macos") {
        shortcut
            .replace("Ctrl/Cmd+", "\u{2318}")
            .replace("Cmd+", "\u{2318}")
            .replace("Ctrl+", "\u{2303}")
            .replace("Shift+", "\u{21e7}")
            .replace("Alt+", "\u{2325}")
            // Modifier glyphs are written in canonical order with no separator:
            // ⇧⌘O, not ⌘⇧O.
            .replace("\u{2318}\u{21e7}", "\u{21e7}\u{2318}")
    } else {
        shortcut.replace("Ctrl/Cmd+", "Ctrl+")
    }
}

fn queue_visible_command(
    ctx: &egui::Context,
    pending_command_invocations: &mut PendingCommandInvocations,
    status_bar_data: &mut StatusBarData,
    descriptor: &CommandDescriptor,
) {
    egui::Popup::close_all(ctx);
    status_bar_data.begin_command(descriptor.label.clone());
    queue_command_invocation_resource(
        pending_command_invocations,
        descriptor.id.clone(),
        serde_json::json!({}),
    );
}

fn queue_parameterized_file_command(
    ctx: &egui::Context,
    pending_command_invocations: &mut PendingCommandInvocations,
    status_bar_data: &mut StatusBarData,
    label: String,
    command_id: &str,
    path: &std::path::Path,
) {
    egui::Popup::close_all(ctx);
    status_bar_data.begin_command(label);
    queue_command_invocation_resource(
        pending_command_invocations,
        command_id,
        serde_json::json!({"path": path.to_string_lossy()}),
    );
}

fn recent_file_label(path: &std::path::Path) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let parent = path
        .parent()
        .and_then(std::path::Path::file_name)
        .map(|parent| parent.to_string_lossy().into_owned());
    match parent {
        Some(parent) => format!("{name} — {parent}"),
        None => name,
    }
}

fn draw_document_history_menus(
    ui: &mut egui::Ui,
    recent_files: &RecentFiles,
    recovery_files: &RecoveryFiles,
    pending_command_invocations: &mut PendingCommandInvocations,
    status_bar_data: &mut StatusBarData,
    hovered_menu_hint: &mut Option<String>,
) {
    menu_submenu(ui, "Open Recent", |ui| {
        if recent_files.paths().is_empty() {
            menu_row_button_enabled(ui, false, "No recent projects");
        }
        for path in recent_files.paths() {
            let response =
                menu_row_button(ui, recent_file_label(path)).on_hover_text(path.to_string_lossy());
            if response.contains_pointer() {
                *hovered_menu_hint = Some(format!("Open {}", path.display()));
            }
            if response.clicked() {
                queue_parameterized_file_command(
                    ui.ctx(),
                    pending_command_invocations,
                    status_bar_data,
                    "Open recent project".to_string(),
                    "core.open_recent",
                    path,
                );
            }
        }
    });

    menu_submenu(ui, "Recover Autosave", |ui| {
        if recovery_files.files().is_empty() {
            menu_row_button_enabled(ui, false, "No recovery files");
        }
        for recovery in recovery_files.files() {
            let source = recovery
                .original_path
                .as_deref()
                .map(recent_file_label)
                .unwrap_or_else(|| recovery.display_name.clone());
            let response =
                menu_row_button(ui, source).on_hover_text(recovery.recovery_path.to_string_lossy());
            if response.contains_pointer() {
                *hovered_menu_hint = Some(format!(
                    "Recover autosaved work from {}",
                    recovery.recovery_path.display()
                ));
            }
            if response.clicked() {
                queue_parameterized_file_command(
                    ui.ctx(),
                    pending_command_invocations,
                    status_bar_data,
                    "Recover autosave".to_string(),
                    "core.recover_autosave",
                    &recovery.recovery_path,
                );
            }
        }
    });
}

/// Predicate: would this group render inline under the menu-collapse rule? Used
/// by `draw_category_menu_contents` to decide whether to emit a visual
/// separator before the *next* group when the previous one was a submenu.
/// Same filter logic as `draw_command_submenu` so the prediction agrees with
/// the actual draw call.
fn group_will_render_inline(
    layout: MenuGroupLayout,
    command_ids: &[&str],
    category_commands: &[&CommandDescriptor],
) -> bool {
    let count = command_ids
        .iter()
        .filter(|id| {
            category_commands
                .iter()
                .any(|descriptor| descriptor.id == **id)
        })
        .count();
    count > 0 && should_render_inline_menu_group(layout, count)
}

/// Threshold for the menu-collapse rule (DEFINITION_BROWSER_UX_AGREEMENT.md):
/// groups whose visible command count is at or below this threshold render
/// inline with a non-clickable section heading; groups above it render as a
/// cascading submenu. Filtering is applied first so capability-hidden commands
/// do not force tiny cascades.
const INLINE_GROUP_THRESHOLD: usize = 2;

fn should_render_inline_menu_group(layout: MenuGroupLayout, visible_command_count: usize) -> bool {
    layout == MenuGroupLayout::Inline || visible_command_count <= INLINE_GROUP_THRESHOLD
}

/// Result of rendering one menu group; used by the parent to decide whether to
/// emit a visual separator between adjacent sections.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum MenuGroupRenderKind {
    Inline,
    Submenu,
}

/// Render one menu group. Returns `Some(kind)` if any commands were drawn,
/// `None` if the group was empty after filtering.
///
/// Inline rendering applies the menu-collapse rule: a group with 1 or 2
/// visible commands is rendered as a small dim heading followed by its
/// commands, instead of a `ui.menu_button` cascade. Above that threshold the
/// classic cascading submenu is preserved.
fn draw_command_submenu(
    ui: &mut egui::Ui,
    label: &str,
    layout: MenuGroupLayout,
    command_ids: &[&str],
    category_commands: &[&CommandDescriptor],
    selection_count: usize,
    pending_command_invocations: &mut PendingCommandInvocations,
    status_bar_data: &mut StatusBarData,
    hovered_menu_hint: &mut Option<String>,
    toggle_states: &CommandToggleStates,
    rendered_ids: &mut HashSet<String>,
) -> Option<MenuGroupRenderKind> {
    let descriptors: Vec<&CommandDescriptor> = command_ids
        .iter()
        .filter_map(|id| {
            category_commands
                .iter()
                .copied()
                .find(|descriptor| descriptor.id == *id)
        })
        .collect();

    if descriptors.is_empty() {
        return None;
    }

    rendered_ids.extend(descriptors.iter().map(|descriptor| descriptor.id.clone()));

    if should_render_inline_menu_group(layout, descriptors.len()) {
        menu_section_heading(ui, label);
        for descriptor in &descriptors {
            draw_command_menu_button(
                ui,
                descriptor,
                selection_count,
                pending_command_invocations,
                status_bar_data,
                hovered_menu_hint,
                toggle_states,
            );
        }
        Some(MenuGroupRenderKind::Inline)
    } else {
        menu_submenu(ui, label, |ui| {
            for descriptor in &descriptors {
                draw_command_menu_button(
                    ui,
                    descriptor,
                    selection_count,
                    pending_command_invocations,
                    status_bar_data,
                    hovered_menu_hint,
                    toggle_states,
                );
            }
        });
        Some(MenuGroupRenderKind::Submenu)
    }
}

/// The toolbar list is data-driven (one row per registered toolbar), so it
/// stays a drawn submenu. Every other View entry is a registered command.
fn draw_toolbars_submenu(
    ui: &mut egui::Ui,
    toolbar_registry: &ToolbarRegistry,
    toolbar_layout_state: &mut ToolbarLayoutState,
    doc_props: &mut DocumentProperties,
) {
    menu_submenu(ui, "Toolbars", |ui| {
        draw_toolbar_visibility_menu(ui, toolbar_registry, toolbar_layout_state, doc_props);
    });
}

/// Identity of the application artifact, supplied by its binary composition.
/// Custom compositions without build stamping are explicitly development builds.
#[derive(Resource, Clone, Debug)]
pub struct ApplicationBuildInfo {
    pub version: &'static str,
    pub build_number: &'static str,
}

impl Default for ApplicationBuildInfo {
    fn default() -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION"),
            build_number: "development",
        }
    }
}

fn draw_about_menu(ui: &mut egui::Ui, build: &ApplicationBuildInfo) {
    ui.set_min_width(260.0);
    ui.label(egui::RichText::new("Talos3D").strong());
    ui.label(
        egui::RichText::new(format!("Version {}", build.version))
            .small()
            .color(CHROME_MUTED),
    );
    ui.label(
        egui::RichText::new(format!("Build {}", build.build_number))
            .small()
            .color(CHROME_MUTED),
    );
    ui.add_space(6.0);
    ui.label(
        egui::RichText::new(
            "AI-authorable 3D design platform for authored geometry, drafting, and public automation surfaces.",
        )
        .small(),
    );
    ui.separator();
    ui.hyperlink_to("Project site", "https://talos3d.com/");
    ui.hyperlink_to("GitHub repository", "https://github.com/appverket/talos3D");
    ui.hyperlink_to(
        "Model API documentation",
        "https://github.com/appverket/talos3D/blob/main/docs/MCP_MODEL_API.md",
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_category_menu_contents(
    ui: &mut egui::Ui,
    category: &crate::plugins::command_registry::CommandCategory,
    category_commands: &[&CommandDescriptor],
    selection_count: usize,
    pending_command_invocations: &mut PendingCommandInvocations,
    status_bar_data: &mut StatusBarData,
    hovered_menu_hint: &mut Option<String>,
    toggle_states: &CommandToggleStates,
    menu_groups: &MenuGroupRegistry,
    toolbar_registry: &ToolbarRegistry,
    toolbar_layout_state: &mut ToolbarLayoutState,
    doc_props: &mut DocumentProperties,
    recent_files: &RecentFiles,
    recovery_files: &RecoveryFiles,
) {
    let groups = category_menu_groups(category);
    if !category_has_grouped_presentation(category, menu_groups) {
        for descriptor in category_commands {
            draw_command_menu_button(
                ui,
                descriptor,
                selection_count,
                pending_command_invocations,
                status_bar_data,
                hovered_menu_hint,
                toggle_states,
            );
        }
        return;
    }

    let mut rendered_ids = HashSet::new();
    let mut previous_kind: Option<MenuGroupRenderKind> = None;
    for group in groups {
        if !group
            .command_ids
            .iter()
            .any(|id| category_commands.iter().any(|command| command.id == *id))
        {
            continue;
        }
        // Inline sections are visually denser than a submenu row; place a
        // separator between adjacent sections whenever at least one side is
        // inline. Adjacent submenu-only neighbours (the legacy case) keep
        // their original tight layout.
        let needs_separator_now = match previous_kind {
            Some(MenuGroupRenderKind::Inline) => true,
            Some(MenuGroupRenderKind::Submenu) => {
                group_will_render_inline(group.layout, group.command_ids, category_commands)
            }
            None => false,
        };
        if needs_separator_now {
            ui.separator();
        }
        if let Some(kind) = draw_command_submenu(
            ui,
            group.label,
            group.layout,
            group.command_ids,
            category_commands,
            selection_count,
            pending_command_invocations,
            status_bar_data,
            hovered_menu_hint,
            toggle_states,
            &mut rendered_ids,
        ) {
            previous_kind = Some(kind);
        }
    }

    // Capability-contributed groups render after the core ones, so a domain's
    // commands land in a named submenu of its own choosing rather than in "More".
    for group in menu_groups.groups_for(category) {
        let command_ids: Vec<&str> = group.command_ids.iter().map(String::as_str).collect();
        let has_commands = command_ids
            .iter()
            .any(|id| category_commands.iter().any(|command| command.id == *id));
        if has_commands
            && (previous_kind == Some(MenuGroupRenderKind::Inline)
                || (previous_kind.is_some()
                    && group_will_render_inline(
                        MenuGroupLayout::Auto,
                        &command_ids,
                        category_commands,
                    )))
        {
            ui.separator();
        }
        if let Some(kind) = draw_command_submenu(
            ui,
            &group.label,
            MenuGroupLayout::Auto,
            &command_ids,
            category_commands,
            selection_count,
            pending_command_invocations,
            status_bar_data,
            hovered_menu_hint,
            toggle_states,
            &mut rendered_ids,
        ) {
            previous_kind = Some(kind);
        }
    }

    if matches!(
        category,
        crate::plugins::command_registry::CommandCategory::File
    ) {
        ui.separator();
        draw_document_history_menus(
            ui,
            recent_files,
            recovery_files,
            pending_command_invocations,
            status_bar_data,
            hovered_menu_hint,
        );
    }

    if matches!(
        category,
        crate::plugins::command_registry::CommandCategory::View
    ) {
        ui.separator();
        draw_toolbars_submenu(ui, toolbar_registry, toolbar_layout_state, doc_props);
    }

    // Fallback only: startup validation reports every command that lands here,
    // so a shipped composition should never show this submenu.
    let leftovers = ungrouped_menu_commands(category, category_commands, menu_groups);
    debug_assert!(leftovers
        .iter()
        .all(|descriptor| !rendered_ids.contains(&descriptor.id)));
    if !leftovers.is_empty() {
        menu_submenu(ui, "More", |ui| {
            for descriptor in leftovers {
                draw_command_menu_button(
                    ui,
                    descriptor,
                    selection_count,
                    pending_command_invocations,
                    status_bar_data,
                    hovered_menu_hint,
                    toggle_states,
                );
            }
        });
    }
}

/// Describes exactly where a dragged toolbar should land.
#[derive(Debug, Clone, PartialEq)]
struct InsertionTarget {
    dock: ToolbarDock,
    /// Row/column band index within the dock.
    row: u32,
    /// When true a new band is created at `row`, shifting existing bands down.
    new_row: bool,
    /// ID of the toolbar to insert after; `None` means prepend to the row.
    insert_after: Option<String>,
}

#[derive(Resource, Default, Debug, Clone)]
struct ToolbarDragState {
    active: Option<ActiveToolbarDrag>,
    /// Toolbar frame rects captured during the current frame's render pass.
    /// Cleared at the start of every frame in `draw_egui_chrome`.
    toolbar_rects: HashMap<String, egui::Rect>,
}

#[derive(Debug, Clone)]
struct ActiveToolbarDrag {
    toolbar_id: String,
    original_dock: ToolbarDock,
    target: Option<InsertionTarget>,
}

struct ToolbarRenderContext<'a, 'w, 's> {
    contexts: &'a mut EguiContexts<'w, 's>,
    camera_controls: &'a mut CameraControlsState,
    command_registry: &'a CommandRegistry,
    icon_registry: &'a IconRegistry,
    toolbar_registry: &'a ToolbarRegistry,
    toolbar_layout_state: &'a mut ToolbarLayoutState,
    floating_states: &'a mut FloatingToolbarStates,
    doc_props: &'a mut DocumentProperties,
    pending_command_invocations: &'a mut PendingCommandInvocations,
    status_bar_data: &'a mut StatusBarData,
    drag_state: &'a mut ToolbarDragState,
    selection_count: usize,
    current_tool: &'a str,
    active_transform_command: Option<&'static str>,
    capability_activation: &'a CapabilityActivation,
}

#[derive(SystemParam)]
struct ChromeData<'w, 's> {
    commands: Commands<'w, 's>,
    camera_controls: ResMut<'w, CameraControlsState>,
    command_registry: Res<'w, CommandRegistry>,
    command_toggle_states: Res<'w, CommandToggleStates>,
    menu_groups: Res<'w, MenuGroupRegistry>,
    viewport_context_commands: Res<'w, ViewportContextCommandRegistry>,
    icon_registry: Res<'w, IconRegistry>,
    toolbar_registry: Res<'w, ToolbarRegistry>,
    capability_registry: Res<'w, CapabilityRegistry>,
    capability_activation: ResMut<'w, CapabilityActivation>,
    extensions_window_state: ResMut<'w, ExtensionsWindowState>,
    agent_connection_window_state: ResMut<'w, AgentConnectionWindowState>,
    toolbar_layout_state: ResMut<'w, ToolbarLayoutState>,
    floating_states: ResMut<'w, FloatingToolbarStates>,
    pending_command_invocations: ResMut<'w, PendingCommandInvocations>,
    apply_entity_changes: ResMut<'w, Messages<ApplyEntityChangesCommand>>,
    status_bar_data: ResMut<'w, StatusBarData>,
    doc_props: ResMut<'w, DocumentProperties>,
    import_progress: Res<'w, ImportProgressState>,
    import_review_state: ResMut<'w, ImportReviewState>,
    import_placement_state: ResMut<'w, DocumentImportPlacementState>,
    imported_layer_panel_state: ResMut<'w, ImportedLayerPanelState>,
    pending_import_commit: ResMut<'w, PendingImportCommit>,
    layer_registry: ResMut<'w, crate::plugins::layers::LayerRegistry>,
    layer_state: ResMut<'w, crate::plugins::layers::LayerState>,
    cursor_world_pos: Res<'w, CursorWorldPos>,
    assistant_chat_state: ResMut<'w, AssistantChatState>,
    assistant_window_state: ResMut<'w, RightSidebarState>,
    pending_assistant_job: Res<'w, PendingAssistantJob>,
    authoring_guidance: Res<'w, crate::plugins::authoring_guidance::AuthoringGuidance>,
    definitions_window_state: ResMut<'w, DefinitionsWindowState>,
    definition_selection_context: Res<'w, DefinitionSelectionContext>,
    outliner_window_state: ResMut<'w, crate::plugins::outliner::OutlinerWindowState>,
    outliner_tree: Res<'w, crate::plugins::outliner::OutlinerTree>,
    dependency_panel_state: ResMut<'w, crate::plugins::dependency_panel::DependencyPanelState>,
    dependency_panel_data: Res<'w, crate::plugins::dependency_panel::DependencyPanelData>,
    layers_panel_state: ResMut<'w, crate::plugins::layers_panel::LayersPanelState>,
    layers_panel_data: Res<'w, crate::plugins::layers_panel::LayersPanelData>,
    lighting_window_state: ResMut<'w, LightingWindowState>,
    lighting_settings: ResMut<'w, SceneLightingSettings>,
    light_object_visibility: ResMut<'w, SceneLightObjectVisibility>,
    materials_window_state: ResMut<'w, MaterialsWindowState>,
    material_registry: ResMut<'w, MaterialRegistry>,
    texture_registry: ResMut<'w, crate::plugins::materials::TextureRegistry>,
    source_registry: ResMut<'w, SourceRegistry>,
    nomination_queue: ResMut<'w, NominationQueue>,
    render_settings: ResMut<'w, RenderSettings>,
    drafting_workspace_state: Res<'w, DraftingWorkspaceState>,
    plan_cut_state: Option<Res<'w, crate::plugins::drafting::PlanCutState>>,
    stencil_cache: Option<Res<'w, crate::plugins::drafting::stencil::StencilCache>>,
    stencil_panel: Option<ResMut<'w, crate::plugins::drafting::stencil::StencilPanelState>>,
    render_settings_window_state: ResMut<'w, RenderSettingsWindowState>,
    project_settings_window_state: ResMut<'w, ProjectSettingsWindowState>,
    element_id_allocator: Res<'w, ElementIdAllocator>,
    create_entity_commands: ResMut<'w, Messages<CreateEntityCommand>>,
    delete_entities_commands: ResMut<'w, Messages<DeleteEntitiesCommand>>,
    begin_command_groups: ResMut<'w, Messages<BeginCommandGroup>>,
    end_command_groups: ResMut<'w, Messages<EndCommandGroup>>,
    asset_server: Res<'w, AssetServer>,
    images: ResMut<'w, Assets<Image>>,
    definition_registry: crate::plugins::modeling::definition_assets::DefinitionRead<'w>,
    definition_library_registry: Res<'w, DefinitionLibraryRegistry>,
    definition_draft_registry:
        ResMut<'w, crate::plugins::definition_authoring::DefinitionDraftRegistry>,
    definition_preview_scene: ResMut<'w, DefinitionPreviewScene>,
    definition_preview_target: ResMut<'w, DefinitionPreviewTarget>,
    pending_preview_click: ResMut<'w, PendingPreviewClick>,
    active_tool: Res<'w, State<ActiveTool>>,
    selected_query: Query<'w, 's, (), With<Selected>>,
    selected_groups: Query<'w, 's, &'static GroupMembers, With<Selected>>,
    selected_entities: Query<'w, 's, Entity, With<Selected>>,
    selected_with_occurrence: Query<'w, 's, (Entity, &'static OccurrenceIdentity), With<Selected>>,
    all_occurrences: Query<'w, 's, &'static OccurrenceIdentity>,
    selected_material_assignments:
        Query<'w, 's, (&'static ElementId, Option<&'static MaterialAssignment>), With<Selected>>,
    light_query: Query<
        'w,
        's,
        (
            Entity,
            &'static ElementId,
            &'static SceneLightNode,
            &'static Transform,
        ),
    >,
    property_edit_state: ResMut<'w, PropertyEditState>,
    property_panel_state: ResMut<'w, PropertyPanelState>,
    property_inspector: ResMut<'w, crate::plugins::property_edit::PropertyInspectorState>,
    property_panel_data: ResMut<'w, PropertyPanelData>,
    palette_state: ResMut<'w, PaletteState>,
    transform_state: Res<'w, TransformState>,
    handle_context: Res<'w, crate::plugins::handles::HandleContext>,
    keys: Res<'w, ButtonInput<KeyCode>>,
    mouse_buttons: Res<'w, ButtonInput<MouseButton>>,
    window_query: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
    build_info: Res<'w, ApplicationBuildInfo>,
    menu_bar_state: ResMut<'w, MenuBarState>,
    viewport_export_state: Res<'w, ViewportExportState>,
    viewport_ui_inset: ResMut<'w, ViewportUiInset>,
    viewport_overlay_inset: ResMut<'w, crate::plugins::cursor::ViewportOverlayInset>,
    chrome_input_capture: ResMut<'w, ChromeInputCapture>,
    drag_state: ResMut<'w, ToolbarDragState>,
    viewport_context_menu: ResMut<'w, ViewportContextMenu>,
    recent_files: Res<'w, RecentFiles>,
    recovery_files: Res<'w, RecoveryFiles>,
    #[cfg(feature = "model-api")]
    model_api_runtime_info: Option<Res<'w, ModelApiRuntimeInfo>>,
    #[cfg(feature = "model-api")]
    model_api_authentication: Option<Res<'w, ModelApiAuthentication>>,
    #[cfg(feature = "perf-stats")]
    perf_stats: ResMut<'w, PerfStats>,
}

fn draw_egui_chrome(mut contexts: EguiContexts, mut data: ChromeData) {
    let Ok(ctx_ref) = contexts.ctx_mut() else {
        data.chrome_input_capture.clear();
        warn!("draw_egui_chrome: ctx_mut() failed");
        return;
    };
    let ctx = ctx_ref.clone();

    apply_chrome_visuals(&ctx);

    if data.keys.just_pressed(KeyCode::F10) {
        data.menu_bar_state.visible = !data.menu_bar_state.visible;
    }
    if data.keys.just_pressed(KeyCode::Escape) {
        egui::Popup::close_all(&ctx);
    }

    if data.viewport_export_state.ui_suppressed() {
        egui::Popup::close_all(&ctx);
        data.chrome_input_capture.clear();
        data.drag_state.toolbar_rects.clear();
        data.viewport_context_menu.open = false;
        data.viewport_context_menu.just_opened = false;
        if let Ok(_window) = data.window_query.single() {
            data.viewport_ui_inset.top = 0.0;
            data.viewport_ui_inset.bottom = 0.0;
            data.viewport_ui_inset.left = 0.0;
            data.viewport_ui_inset.right = 0.0;
        }
        return;
    }

    let selection_count = data.selected_query.iter().count();
    let selected_group_count = data.selected_groups.iter().count();
    let selected_linked_group_count = data
        .selected_groups
        .iter()
        .filter(|members| members.linked_model.is_some())
        .count();
    let current_tool = format!("{:?}", data.active_tool.get());
    let mut hovered_menu_hint = None;

    if data.property_panel_state.visible && data.property_edit_state.is_active() {
        data.property_edit_state.clear();
    }

    if data.menu_bar_state.visible {
        show_top_level_panel(egui::Panel::top("menu_bar").resizable(false), &ctx, |ui| {
            egui::MenuBar::new()
                .config(egui::containers::menu::MenuConfig::new().style(chrome_menu_style))
                .ui(ui, |ui| {
                    for category in ordered_menu_categories_for_bar(&data.command_registry) {
                        let category_commands = visible_menu_commands_for_category(
                            &data.command_registry,
                            &category,
                            &data.capability_activation,
                            &data.drafting_workspace_state,
                        );
                        ui.menu_button(category.label(), |ui| {
                            draw_category_menu_contents(
                                ui,
                                &category,
                                &category_commands,
                                selection_count,
                                &mut data.pending_command_invocations,
                                &mut data.status_bar_data,
                                &mut hovered_menu_hint,
                                &data.command_toggle_states,
                                &data.menu_groups,
                                &data.toolbar_registry,
                                &mut data.toolbar_layout_state,
                                &mut data.doc_props,
                                &data.recent_files,
                                &data.recovery_files,
                            );
                        });
                    }
                    ui.menu_button("About", |ui| draw_about_menu(ui, &data.build_info));
                });
        });
    }

    // Last frame's drawn sizes drive this frame's overflow decision; then clear
    // the stale rects before the toolbar render pass repopulates them.
    let measured_toolbar_sizes: HashMap<String, egui::Vec2> = data
        .drag_state
        .toolbar_rects
        .iter()
        .map(|(id, rect)| (id.clone(), rect.size()))
        .collect();
    data.drag_state.toolbar_rects.clear();

    // Collect all toolbar rows up-front (owned) so the immutable borrows on
    // `toolbar_registry` and `toolbar_layout_state` are released before the
    // render loop takes a mutable borrow on `toolbar_layout_state`.
    let all_rows: Vec<(ToolbarDock, Vec<Vec<ToolbarDescriptor>>)> = [
        ToolbarDock::Top,
        ToolbarDock::Left,
        ToolbarDock::Right,
        ToolbarDock::Bottom,
    ]
    .iter()
    .map(|&dock| {
        let rows = toolbars_by_row(&data.toolbar_registry, &data.toolbar_layout_state, dock)
            .into_iter()
            .map(|row| row.into_iter().cloned().collect::<Vec<_>>())
            .collect::<Vec<_>>();
        (dock, rows)
    })
    .collect();

    for (dock, rows) in all_rows {
        // A band that does not fit its dock spills into an adjacent band, so a
        // small window never hides toolbars past the edge of the screen.
        let horizontal = matches!(dock, ToolbarDock::Top | ToolbarDock::Bottom);
        let remaining = remaining_available_rect(&ctx);
        let available = if horizontal {
            remaining.width()
        } else {
            remaining.height()
        };
        let bands = split_overflowing_bands(rows, available, |descriptor| {
            toolbar_band_extent(descriptor, horizontal, &measured_toolbar_sizes)
        });
        for (row_idx, spill, row_descriptors) in &bands {
            let (row_idx, spill) = (*row_idx, *spill);
            let descriptor_refs: Vec<&ToolbarDescriptor> = row_descriptors.iter().collect();
            let mut render = ToolbarRenderContext {
                contexts: &mut contexts,
                camera_controls: &mut data.camera_controls,
                command_registry: &data.command_registry,
                icon_registry: &data.icon_registry,
                toolbar_registry: &data.toolbar_registry,
                toolbar_layout_state: &mut data.toolbar_layout_state,
                floating_states: &mut data.floating_states,
                doc_props: &mut data.doc_props,
                pending_command_invocations: &mut data.pending_command_invocations,
                status_bar_data: &mut data.status_bar_data,
                drag_state: &mut data.drag_state,
                selection_count,
                current_tool: &current_tool,
                active_transform_command: if selection_count > 0 && current_tool == "Select" {
                    use crate::plugins::handles::HandleDisplayMode;
                    match data.handle_context.display_mode {
                        HandleDisplayMode::Move => Some("modeling.move"),
                        HandleDisplayMode::Scale => Some("modeling.scale"),
                        HandleDisplayMode::Rotate => Some("modeling.rotate"),
                        HandleDisplayMode::Combined => None,
                    }
                } else {
                    None
                },
                capability_activation: &data.capability_activation,
            };
            draw_toolbar_row(&ctx, &mut render, &descriptor_refs, dock, row_idx, spill);
        }
    }

    // Render floating toolbars as egui::Window instances.
    {
        let floating_descriptors: Vec<ToolbarDescriptor> = data
            .toolbar_registry
            .toolbars()
            .filter(|d| {
                data.toolbar_layout_state
                    .entries
                    .get(&d.id)
                    .map(|e| e.dock == ToolbarDock::Floating && e.visible)
                    .unwrap_or(false)
            })
            .cloned()
            .collect();

        let mut render = ToolbarRenderContext {
            contexts: &mut contexts,
            camera_controls: &mut data.camera_controls,
            command_registry: &data.command_registry,
            icon_registry: &data.icon_registry,
            toolbar_registry: &data.toolbar_registry,
            toolbar_layout_state: &mut data.toolbar_layout_state,
            floating_states: &mut data.floating_states,
            doc_props: &mut data.doc_props,
            pending_command_invocations: &mut data.pending_command_invocations,
            status_bar_data: &mut data.status_bar_data,
            drag_state: &mut data.drag_state,
            selection_count,
            current_tool: &current_tool,
            active_transform_command: if selection_count > 0 && current_tool == "Select" {
                use crate::plugins::handles::HandleDisplayMode;
                match data.handle_context.display_mode {
                    HandleDisplayMode::Move => Some("modeling.move"),
                    HandleDisplayMode::Scale => Some("modeling.scale"),
                    HandleDisplayMode::Rotate => Some("modeling.rotate"),
                    HandleDisplayMode::Combined => None,
                }
            } else {
                None
            },
            capability_activation: &data.capability_activation,
        };

        for descriptor in &floating_descriptors {
            draw_floating_toolbar(&ctx, &mut render, descriptor);
        }
    }

    // PP-DBUX6: update the occurrence count for the active draft before
    // rendering the Lens so the ribbon always shows an up-to-date value.
    {
        let active_def_id = data
            .definition_draft_registry
            .active_draft_id
            .as_ref()
            .and_then(|id| data.definition_draft_registry.get(id))
            .and_then(|draft| draft.source_definition_id.clone());
        let count = if let Some(def_id) = active_def_id {
            data.all_occurrences
                .iter()
                .filter(|identity| identity.definition_id == def_id)
                .count()
        } else {
            0
        };
        data.definitions_window_state.lens_occurrence_count = count;
    }
    draw_definition_lens(
        &ctx,
        &mut data.definitions_window_state,
        &mut data.definition_draft_registry,
        &data.definition_registry,
        &mut data.pending_command_invocations,
        &mut data.status_bar_data,
    );

    draw_command_palette(
        &ctx,
        &mut data.palette_state,
        &data.command_registry,
        &mut data.pending_command_invocations,
        &mut data.status_bar_data,
        selection_count,
    );
    draw_property_panel(&ctx, &mut data);
    draw_definitions_window(
        &ctx,
        &mut contexts,
        &mut data.definitions_window_state,
        &data.definition_selection_context,
        &data.definition_registry,
        &data.definition_library_registry,
        &mut data.definition_draft_registry,
        &mut data.pending_command_invocations,
        &data.cursor_world_pos,
        &mut data.status_bar_data,
        data.definition_preview_scene.as_mut(),
        &mut data.definition_preview_target,
        &mut data.pending_preview_click,
        &data.material_registry,
    );
    {
        let selected_now: std::collections::HashSet<Entity> =
            data.selected_entities.iter().collect();
        #[cfg(feature = "perf-stats")]
        let perf_start = crate::time::Instant::now();
        let outliner_action = crate::plugins::outliner::draw_outliner_window(
            &ctx,
            &mut data.outliner_window_state,
            &data.outliner_tree,
            &selected_now,
            &mut data.pending_command_invocations,
            &data.command_registry,
        );
        #[cfg(feature = "perf-stats")]
        add_outliner_draw_time(&mut data.perf_stats, perf_start.elapsed());
        if let Some(action) = outliner_action {
            crate::plugins::outliner::apply_outliner_selection(
                &mut data.commands,
                &selected_now,
                action,
            );
        }
    }
    {
        let selected_now: std::collections::HashSet<Entity> =
            data.selected_entities.iter().collect();
        if let Some(action) = crate::plugins::dependency_panel::draw_dependency_window(
            &ctx,
            &mut data.dependency_panel_state,
            &data.dependency_panel_data,
            &selected_now,
        ) {
            crate::plugins::dependency_panel::apply_dependency_selection(
                &mut data.commands,
                &selected_now,
                action,
            );
        }
    }
    {
        let selected_now: std::collections::HashSet<Entity> =
            data.selected_entities.iter().collect();
        #[cfg(feature = "perf-stats")]
        let perf_start = crate::time::Instant::now();
        let actions = crate::plugins::layers_panel::draw_layers_window(
            &ctx,
            &mut data.layers_panel_state,
            &data.layers_panel_data,
            &selected_now,
        );
        #[cfg(feature = "perf-stats")]
        add_layers_draw_time(&mut data.perf_stats, perf_start.elapsed());
        if !actions.is_empty() {
            crate::plugins::layers_panel::apply_layers_actions(
                &actions,
                &mut data.layer_registry,
                &mut data.layer_state,
                &data.layers_panel_data.members_by_layer,
                &selected_now,
                &mut data.commands,
                &mut data.status_bar_data,
            );
        }
    }
    let selected_material_assignments: Vec<(u64, Option<MaterialAssignment>)> = data
        .selected_material_assignments
        .iter()
        .map(|(element_id, assignment)| (element_id.0, assignment.cloned()))
        .collect();
    draw_materials_window(
        &mut contexts,
        &ctx,
        &mut data.materials_window_state,
        &mut data.material_registry,
        &mut data.texture_registry,
        &mut data.source_registry,
        &mut data.nomination_queue,
        &data.asset_server,
        &mut data.images,
        &mut data.pending_command_invocations,
        &selected_material_assignments,
    );
    draw_lighting_window(&ctx, &mut data);
    draw_render_settings_window(
        &ctx,
        &mut data.render_settings_window_state,
        &mut data.render_settings,
        &data.drafting_workspace_state,
    );
    draw_project_settings_window(
        &ctx,
        &mut data.project_settings_window_state,
        &mut data.doc_props,
    );
    draw_extensions_window(
        &ctx,
        &mut data.extensions_window_state,
        &data.capability_registry,
        &mut data.capability_activation,
    );
    #[cfg(feature = "model-api")]
    let agent_connection_details = data
        .model_api_runtime_info
        .as_deref()
        .zip(data.model_api_authentication.as_deref())
        .map(|(runtime, authentication)| {
            (
                runtime.instance_id.clone(),
                runtime.http_url.clone(),
                authentication.pairing_code_for_onboarding().to_string(),
                authentication.is_paired(),
            )
        });
    #[cfg(not(feature = "model-api"))]
    let agent_connection_details: Option<(String, String, String, bool)> = None;
    draw_agent_connection_window(
        &ctx,
        &mut data.agent_connection_window_state,
        agent_connection_details.as_ref(),
    );
    draw_import_review_window(&ctx, &mut data);
    draw_import_progress_window(&ctx, &data);

    // Compute the insertion target before rendering indicators, using a split
    // borrow to avoid a conflict between the immutable `drag_state` read inside
    // `compute_insertion_target` and the mutable write below.
    let new_target = if let Some(active_drag) = data.drag_state.active.as_ref() {
        let dragging_id = active_drag.toolbar_id.clone();
        ctx.pointer_hover_pos().and_then(|cursor| {
            compute_insertion_target(
                &ctx,
                cursor,
                &dragging_id,
                &data.drag_state,
                &data.toolbar_layout_state,
                &data.toolbar_registry,
            )
        })
    } else {
        None
    };
    if let Some(active_drag) = data.drag_state.active.as_mut() {
        active_drag.target = new_target;
    }

    draw_dock_targets(
        &ctx,
        &data.drag_state,
        &data.toolbar_registry,
        &data.toolbar_layout_state,
    );
    draw_drag_ghost(&ctx, &data.drag_state, &data.toolbar_registry);
    complete_toolbar_drag(
        &ctx,
        &mut data.drag_state,
        &mut data.toolbar_layout_state,
        &mut data.floating_states,
        &mut data.doc_props,
    );

    data.status_bar_data.command_hint = hovered_menu_hint;
    let mut status_hint = hint_text(&data.status_bar_data);
    if status_hint == data.status_bar_data.selection_summary {
        status_hint.clear();
    }
    let coordinates = coordinate_text(&data.cursor_world_pos, &data.doc_props);
    show_top_level_panel(
        egui::Panel::bottom("status_bar").resizable(false),
        &ctx,
        |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(format!(
                    "[{}]",
                    data.status_bar_data.tool_name
                )));
                ui.separator();
                // Reserve space for coordinates before truncating a deep breadcrumb.
                let selection_width = (ui.available_width() - 230.0).max(40.0);
                ui.add_sized(
                    [selection_width, ui.spacing().interact_size.y],
                    egui::Label::new(
                        egui::RichText::new(&data.status_bar_data.selection_summary)
                            .strong()
                            .color(egui::Color32::from_rgb(100, 175, 255)),
                    )
                    .truncate(),
                )
                .on_hover_text(&data.status_bar_data.selection_summary);
                ui.separator();
                ui.add(egui::Label::new(coordinates).truncate());
            });
            ui.horizontal(|ui| {
                if data.status_bar_data.command_busy() {
                    ui.spinner();
                }
                if !data.status_bar_data.refinement_text.is_empty() {
                    ui.label(&data.status_bar_data.refinement_text)
                        .on_hover_text(&data.status_bar_data.refinement_detail);
                    ui.separator();
                }
                ui.add(egui::Label::new(&status_hint).truncate())
                    .on_hover_text(&status_hint);
            });
        },
    );

    let assistant_mcp_url = default_assistant_mcp_url(&data).map(str::to_string);
    draw_assistant_window(
        &ctx,
        data.assistant_chat_state.as_mut(),
        data.assistant_window_state.as_mut(),
        &data.pending_assistant_job,
        assistant_mcp_url.as_deref(),
        data.authoring_guidance.as_ref(),
    );

    let Ok(window) = data.window_query.single() else {
        publish_chrome_input_capture(&ctx, &mut data.chrome_input_capture, false);
        return;
    };
    let available = remaining_available_rect(&ctx);
    #[cfg(feature = "perf-stats")]
    draw_perf_overlay(&ctx, available, &data.perf_stats);
    let mut overlay_inset = crate::plugins::cursor::ViewportOverlayInset::default();
    let mut stencil_drawn = false;
    if data.drafting_workspace_state.is_active() {
        if let Some(plan) = data.plan_cut_state.as_deref() {
            let stencil_open = data.stencil_panel.as_deref().map(|panel| panel.open);
            let strip = draw_plan_level_strip(
                &ctx,
                available,
                plan,
                &mut data.pending_command_invocations,
                stencil_open,
            );
            if let (Some((toggle_stencil, strip_bottom)), Some(panel)) =
                (strip, data.stencil_panel.as_deref_mut())
            {
                if toggle_stencil {
                    panel.open = !panel.open;
                }
                if panel.open {
                    if let Some(cache) = data.stencil_cache.as_deref() {
                        stencil_drawn = true;
                        crate::plugins::drafting::stencil::draw_stencil_panel(
                            &ctx,
                            egui::Rect::from_min_max(
                                egui::pos2(available.min.x, strip_bottom),
                                available.max,
                            ),
                            cache,
                            panel,
                            crate::plugins::cursor::cursor_window_position(window),
                            &mut data.pending_command_invocations,
                        );
                    }
                }
            }
            if strip.is_some() {
                let shown: &[&str] = if stencil_drawn {
                    &["floor_plan_levels", "floor_plan_stencil"]
                } else {
                    &["floor_plan_levels"]
                };
                let right_edge = shown
                    .iter()
                    .filter_map(|id| ctx.memory(|memory| memory.area_rect(egui::Id::new(*id))))
                    .map(|rect| rect.max.x)
                    .fold(available.min.x, f32::max);
                overlay_inset = crate::plugins::cursor::ViewportOverlayInset {
                    left: right_edge - available.min.x,
                    plan_panels_drawn: true,
                };
            }
        }
    }
    if *data.viewport_overlay_inset != overlay_inset {
        *data.viewport_overlay_inset = overlay_inset;
    }

    // With the patched bevy_egui, screen_rect is always the full window,
    // so available_rect() gives absolute window-relative coordinates.
    data.viewport_ui_inset.top = available.min.y;
    data.viewport_ui_inset.bottom = (window.height() - available.max.y).max(0.0);
    data.viewport_ui_inset.left = available.min.x;
    data.viewport_ui_inset.right = (window.width() - available.max.x).max(0.0);

    // Viewport right-click context menu. Trackpads and mice do not always
    // deliver the same secondary-button edge, so accept press, click, or
    // release as long as the pointer is still in the viewport.
    let secondary_clicked_in_viewport = ctx
        .input(|i| {
            let secondary_event = i.pointer.button_pressed(egui::PointerButton::Secondary)
                || i.pointer.button_clicked(egui::PointerButton::Secondary)
                || i.pointer.button_released(egui::PointerButton::Secondary);
            secondary_event
                .then(|| i.pointer.interact_pos().or(i.pointer.latest_pos()))
                .flatten()
        })
        .or_else(|| {
            (data.mouse_buttons.just_pressed(MouseButton::Right)
                || data.mouse_buttons.just_released(MouseButton::Right))
            .then(|| window.cursor_position())
            .flatten()
            .map(|pos| egui::pos2(pos.x, pos.y))
        });
    if let Some(pos) = secondary_clicked_in_viewport {
        let chrome_owns_pointer = primary_egui_input_claims(&ctx).wants_any_pointer_input();
        if available.contains(pos)
            && !chrome_owns_pointer
            && !crate::plugins::camera::orbit_modifier_pressed(&data.keys)
        {
            data.viewport_context_menu.needs_predicates = true;
            data.viewport_context_menu.open = true;
            data.viewport_context_menu.position = pos;
            data.viewport_context_menu.just_opened = true;
        }
    }
    draw_viewport_context_menu(
        &ctx,
        &mut data.viewport_context_menu,
        selection_count,
        selected_group_count,
        selected_linked_group_count,
        &mut data.pending_command_invocations,
        &data.command_registry,
        &data.viewport_context_commands,
    );
    publish_chrome_input_capture(
        &ctx,
        &mut data.chrome_input_capture,
        data.viewport_context_menu.open,
    );
}

fn publish_chrome_input_capture(
    ctx: &egui::Context,
    capture: &mut ChromeInputCapture,
    viewport_context_menu_open: bool,
) {
    let pointer_claimed =
        primary_egui_input_claims(ctx).wants_any_pointer_input() || viewport_context_menu_open;
    let keyboard_claimed =
        ctx.egui_wants_keyboard_input() || ctx.any_popup_open() || viewport_context_menu_open;
    let claim = ctx.input(|input| ChromeInputFrameClaim {
        pointer_claimed,
        keyboard_claimed,
        pointer_pressed: input.pointer.any_pressed(),
        pointer_down: input.pointer.any_down(),
        pointer_released: input.pointer.any_released(),
    });
    capture.update_from_frame(claim);
}

fn draw_property_panel(ctx: &egui::Context, data: &mut ChromeData) {
    data.property_panel_state.interacting = false;

    let has_subject = !data.property_panel_data.snapshots.is_empty()
        || matches!(
            data.property_panel_data.semantic_kind,
            SelectionSemanticKind::GeneratedPart { .. }
        );

    let blocked = data.palette_state.is_open()
        || !data.transform_state.is_idle()
        || data.property_edit_state.is_active();

    // Position in top-right of the available area
    let available = remaining_available_rect(ctx);
    let assistant_offset = if data.assistant_window_state.visible {
        clamp_assistant_panel_width(
            data.assistant_window_state
                .width
                .max(ASSISTANT_PANEL_DEFAULT_WIDTH),
            assistant_panel_max_width(ctx),
        ) + 12.0
    } else {
        0.0
    };
    let default_pos = egui::pos2(
        available.max.x - PROPERTY_PANEL_WIDTH - assistant_offset - 8.0,
        available.min.y + 8.0,
    );

    let was_open = data.property_panel_state.visible;
    let mut open = was_open;
    let focus_requested = std::mem::take(&mut data.property_panel_state.focus_requested);
    if focus_requested {
        // "Properties…" from a context menu: expand a collapsed sheet.
        let collapsing_id = egui::Id::new("property_panel").with("collapsing");
        let mut collapsing = egui::collapsing_header::CollapsingState::load_with_default_open(
            ctx,
            collapsing_id,
            true,
        );
        collapsing.set_open(true);
        collapsing.store(ctx);
    }
    let title = if has_subject {
        // A placed item is called by its name ("Hinged door"); the header
        // strip below still says it is an instance of a Definition.
        let occurrence_name = match (
            &data.property_panel_data.semantic_kind,
            data.property_panel_data.snapshots.as_slice(),
        ) {
            (SelectionSemanticKind::Occurrence { .. }, [snapshot]) => Some(snapshot.label()),
            _ => None,
        };
        occurrence_name
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| {
                property_panel_title(
                    data.property_panel_data.entity_type,
                    data.property_panel_data.snapshots.len(),
                    data.property_panel_data.mixed_selection,
                )
            })
    } else {
        "Properties".to_string()
    };
    let response = egui::Window::new(title)
    .id(egui::Id::new("property_panel"))
    .default_pos(default_pos)
    .default_width(PROPERTY_PANEL_WIDTH)
    .resizable(false)
    .collapsible(true)
    .open(&mut open)
    .show(ctx, |ui| {
        if !has_subject {
            ui.label(
                egui::RichText::new("Select an object to see and edit its properties.").weak(),
            );
            return;
        }
        if data.property_panel_data.mixed_selection {
            ui.label(format!(
                "Mixed selection ({} entities)",
                data.property_panel_data.snapshots.len()
            ));
            return;
        }

        // PP-DBUX1: semantic header — distinguish Opening vs Occurrence vs
        // GeneratedPart with stable wording, an "affects N occurrences" cue
        // for occurrences, and an inline "Open Definition" entry per
        // DEFINITION_BROWSER_UX_AGREEMENT.md.
        draw_property_panel_semantic_header(
            ui,
            &data.property_panel_data.semantic_kind,
            &mut data.pending_command_invocations,
            &data.definition_registry,
            &data.material_registry,
        );
        let Some(first) = data.property_panel_data.snapshots.first() else { return; };
        let fields = first.property_fields();
        let sections = property_panel_sections(&fields);
        let mut pending_action = None;
        let mut pending_status_error = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for section in sections {
                egui::CollapsingHeader::new(section.title)
                    .default_open(true)
                    .show(ui, |ui| {
                        egui::Grid::new(format!("property_panel_grid_{}", section.title))
                            .num_columns(2)
                            .spacing([10.0, 8.0])
                            .show(ui, |ui| {
                                for (index, field) in section.fields {
                                    let shared_value = shared_property_value(
                                        &data.property_panel_data.snapshots,
                                        field.name,
                                    );
                                    let field_id = format!(
                                        "{}:{}",
                                        data.property_panel_data.entity_type.unwrap_or("mixed"),
                                        field.name
                                    );
                                    let active = data.property_panel_state.active_field.as_deref()
                                        == Some(field_id.as_str());

                                    let dimensioned = match field.kind {
                                        crate::authored_entity::PropertyValueKind::Vec2 => true,
                                        crate::authored_entity::PropertyValueKind::Vec3 => field.name != "direction",
                                        crate::authored_entity::PropertyValueKind::Scalar => scalar_uses_display_units(field.name),
                                        _ => false,
                                    };
                                    if active && dimensioned {
                                        ui.label(format!("{} ({})", field.label, data.doc_props.display_unit.abbreviation()));
                                    } else {
                                        ui.label(field.label);
                                    }
                                    if active {
                                        if !field.editable {
                                            data.property_panel_state.active_field = None;
                                            data.property_panel_state.buffer.clear();
                                        }
                                        let mut buffer = data.property_panel_state.buffer.clone();
                                        let response = ui.add_enabled(
                                            !blocked && field.editable,
                                            egui::TextEdit::singleline(&mut buffer)
                                                .desired_width(150.0),
                                        );
                                        if !blocked && field.editable && !response.has_focus() {
                                            response.request_focus();
                                        }
                                        if response.changed() {
                                            data.property_panel_state.buffer = buffer.clone();
                                        }
                                        if field.editable
                                            && response.has_focus()
                                            && ui.input(|input| input.key_pressed(egui::Key::Enter))
                                        {
                                            match parse_panel_property_value(
                                                field.name,
                                                field.kind.clone(),
                                                &buffer,
                                                &data.doc_props,
                                            ) {
                                                Ok(value) => {
                                                    pending_action = Some(
                                                        PropertyPanelAction::CommitAndFocusNext {
                                                            index,
                                                            value,
                                                        },
                                                    )
                                                }
                                                Err(error) => pending_status_error = Some(error),
                                            }
                                        } else if field.editable
                                            && response.has_focus()
                                            && ui.input(|input| input.key_pressed(egui::Key::Tab))
                                        {
                                            let backwards = ui.input(|input| input.modifiers.shift);
                                            pending_action = Some(PropertyPanelAction::FocusNext {
                                                index,
                                                backwards,
                                            });
                                        } else if field.editable
                                            && response.has_focus()
                                            && ui
                                                .input(|input| input.key_pressed(egui::Key::Escape))
                                        {
                                            pending_action = Some(PropertyPanelAction::CancelEdit);
                                        }
                                    } else {
                                        let display = shared_value
                                            .as_ref()
                                            .map(|value| {
                                                format_panel_property_value(
                                                    value,
                                                    field.name,
                                                    &data.doc_props,
                                                )
                                            })
                                            .unwrap_or_else(|| "---".to_string());
                                        let button = egui::Button::new(display)
                                            .fill(if field.editable {
                                                CHROME_HOVER
                                            } else {
                                                CHROME_BG
                                            })
                                            .min_size(egui::vec2(150.0, 22.0));
                                        let editable = !blocked && field.editable;
                                        let response = ui.add_enabled(editable, button);
                                        if editable
                                            && response.contains_pointer()
                                            && ui.ctx().input(|i| i.pointer.primary_released())
                                        {
                                            focus_property_panel_field(
                                                &mut data.property_panel_state,
                                                data.property_panel_data
                                                    .entity_type
                                                    .unwrap_or("mixed"),
                                                field.name,
                                                &shared_value,
                                                &data.doc_props,
                                            );
                                        }
                                        if !field.editable && response.contains_pointer() {
                                            egui::Tooltip::always_open(
                                                ui.ctx().clone(),
                                                response.layer_id,
                                                response.id.with("tip"),
                                                egui::PopupAnchor::Pointer,
                                            )
                                            .gap(12.0)
                                            .show(
                                                |ui| {
                                                    ui.label("Read-only");
                                                },
                                            );
                                        }
                                    }
                                    ui.end_row();
                                }
                            });
                    });
            }
        });

        if let Some(error) = pending_status_error {
            data.status_bar_data.set_feedback(error, 2.0);
        }
        if let Some(action) = pending_action {
            apply_property_panel_action(data, &fields, action);
        }

        if !blocked {
            let panel = &mut *data.property_panel_data;
            if let Some(explanation) = &panel.explanation {
                crate::plugins::occurrence_controls::draw(ui, explanation, &mut panel.control_editor);
            }
        }
        if let Some(explanation) = &data.property_panel_data.explanation {
            let mut refresh = false;
            egui::CollapsingHeader::new("Design explanation")
                .show(ui, |ui| {
                    refresh = ui.small_button("Refresh explanation").clicked();
                    egui::ScrollArea::vertical().max_height(300.0).id_salt("design_explanation_scroll").show(ui, |ui| {
                        for section in &explanation.sections {
                            ui.strong(&section.title);
                            if section.rows.is_empty() { ui.weak("None recorded."); }
                            for row in &section.rows {
                                ui.label(format!("{}: {}", row.label, row.text));
                            }
                            if section.omitted > 0 { ui.weak(format!("{} additional entries omitted.",section.omitted)); }
                            ui.add_space(6.0);
                        }
                        ui.weak("Evidence presence does not establish correctness. Validation reflects the last recorded sweep.");
                    });
                });
            if refresh { data.property_panel_data.explanation_refresh = true; }
        }

        // PP-DBUX6: Promote-to-Definition-Default section.
        //
        // Shown when the selected entity is a single occurrence that has at
        // least one override differing from the definition's default.
        // For each such override, an inline [↑ Promote to definition default]
        // button is shown. Clicking enqueues the command which writes
        // SetParameterDefault to the draft AND removes the override.
        if let SelectionSemanticKind::Occurrence {
            definition_id: ref def_id_str,
            ..
        } = data.property_panel_data.semantic_kind
        {
            // Collect overrides that differ from definition defaults.
            let promote_candidates: Vec<(String, serde_json::Value)> = {
                let def_id = crate::plugins::modeling::definition::DefinitionId(def_id_str.clone());
                let maybe_def = data.definition_registry.get(&def_id);
                let maybe_override: Option<Vec<(String, serde_json::Value)>> =
                    data.selected_with_occurrence
                        .iter()
                        .next()
                        .and_then(|(_, identity)| {
                            let def = maybe_def?;
                            Some(
                                identity
                                    .overrides
                                    .0
                                    .iter()
                                    .filter_map(|(name, override_val)| {
                                        let param = def.interface.parameters.get(name)?;
                                        if override_val != &param.default_value {
                                            Some((name.clone(), override_val.clone()))
                                        } else {
                                            None
                                        }
                                    })
                                    .collect(),
                            )
                        });
                maybe_override.unwrap_or_default()
            };

            if !promote_candidates.is_empty() {
                ui.add_space(6.0);
                egui::CollapsingHeader::new("Override Promotion")
                    .default_open(true)
                    .show(ui, |ui| {
                        for (param_name, _override_val) in &promote_candidates {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(param_name).small(),
                                );
                                let btn = ui
                                    .small_button("↑ Promote to definition default")
                                    .on_hover_text("Make this override the new default for every occurrence of this definition".to_string());
                                if btn.clicked() {
                                    crate::plugins::command_registry::queue_command_invocation_resource(
                                        &mut data.pending_command_invocations,
                                        "modeling.promote_parameter_to_definition_default",
                                        serde_json::json!({ "parameter_name": param_name }),
                                    );
                                }
                            });
                        }
                    });
            }
        }
    });

    if focus_requested {
        if let Some(response) = &response {
            ctx.move_to_top(response.response.layer_id);
        }
    }
    data.property_panel_state.visible = open;
    if was_open && !open {
        // The user closed the inspector: it stays closed until reopened.
        data.property_inspector.visible = false;
    }
    if !open {
        data.property_panel_state.interacting = false;
        data.property_panel_state.active_field = None;
        data.property_panel_state.buffer.clear();
    } else {
        data.property_panel_state.interacting = response
            .map(|r| r.response.contains_pointer())
            .unwrap_or(false)
            || ctx.egui_wants_keyboard_input();
    }
}

fn default_assistant_mcp_url<'a>(_data: &'a ChromeData) -> Option<&'a str> {
    #[cfg(feature = "model-api")]
    {
        _data
            .model_api_runtime_info
            .as_ref()
            .map(|runtime_info| runtime_info.http_url.as_str())
    }
    #[cfg(not(feature = "model-api"))]
    {
        None
    }
}

fn draw_agent_connection_window(
    ctx: &egui::Context,
    state: &mut AgentConnectionWindowState,
    runtime: Option<&(String, String, String, bool)>,
) {
    if !state.visible {
        return;
    }

    let mut open = state.visible;
    let mut copy_status = state.copy_status.clone();
    egui::Window::new("Connect an AI Agent")
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(640.0)
        .min_width(460.0)
        .show(ctx, |ui| {
            ui.label(
                "Give this prompt to any MCP-capable AI agent. Talos3D will introduce the live instance and return the current guidance, capabilities, and next steps.",
            );
            ui.add_space(8.0);

            let Some((instance_id, http_url, pairing_code, paired)) = runtime else {
                ui.colored_label(
                    egui::Color32::YELLOW,
                    "The Talos3D Model API is not running in this app build. Start a model-api-enabled app to generate an instance-specific onboarding prompt.",
                );
                return;
            };

            if *paired {
                ui.label("This app session is already paired. Multiple local clients can reconnect using its existing credential.");
                ui.monospace(http_url);
                if cfg!(feature = "model-api-dev-hooks")
                    && std::env::var_os("TALOS3D_MCP_HEADERS_HELPER").is_some()
                {
                    ui.label("Your development launcher manages the connection. Use the workspace MCP tools or the configured credential helper; no new pairing code is needed.");
                    ui.weak("Restarting through the launcher pairs again automatically. The curator configuration is separate from model-agent connections.");
                } else {
                    ui.label("The one-time pairing code has been used. Reuse the credential returned by pairing; the code itself cannot be reused.");
                    ui.weak("If that credential is lost, save your model and restart the app for a new pairing session.");
                }
                return;
            }

            egui::Grid::new("agent_connection_runtime")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Instance");
                    ui.monospace(instance_id);
                    ui.end_row();
                    ui.label("MCP endpoint");
                    ui.monospace(http_url);
                    ui.end_row();
                    ui.label("Authentication");
                    ui.label("Required — single-use local pairing grant included below");
                    ui.end_row();
                });

            ui.add_space(10.0);
            ui.label("Onboarding prompt");
            let mut prompt = build_agent_onboarding_prompt(instance_id, http_url, pairing_code);
            ui.add_sized(
                [ui.available_width(), 280.0],
                egui::TextEdit::multiline(&mut prompt)
                    .font(egui::TextStyle::Monospace)
                    .interactive(false),
            );

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Copy onboarding prompt").clicked() {
                    ctx.copy_text(prompt.clone());
                    copy_status = Some("Onboarding prompt copied.".to_string());
                }
                if ui.button("Copy MCP endpoint").clicked() {
                    ctx.copy_text(http_url.clone());
                    copy_status = Some("MCP endpoint copied.".to_string());
                }
                if ui.button("Copy Codex hook config").clicked() {
                    ctx.copy_text(build_codex_guidance_hooks_config());
                    copy_status = Some(
                        "Codex hook config copied; install it explicitly and review it with /hooks."
                            .to_string(),
                    );
                }
                if let Some(status) = copy_status.as_deref() {
                    ui.colored_label(egui::Color32::LIGHT_GREEN, status);
                }
            });
            ui.add_space(4.0);
            ui.weak(
                "The prompt contains a single-use local pairing grant, not the MCP access token. Share it only with the intended agent. Current Talos3D knowledge is fetched during negotiation instead of being frozen into this text.",
            );
            ui.weak(
                "The optional Codex config contains no credentials or domain rules. It requires an MCP server named `talos3d`, explicit hook trust, and a fresh session after installation; generic MCP onboarding remains supported without it.",
            );
        });

    state.visible = open;
    state.copy_status = copy_status;
}

fn draw_import_review_window(ctx: &egui::Context, data: &mut ChromeData) {
    if data.import_review_state.requests.is_empty() {
        return;
    }

    let mut commit_requested = false;
    let mut cancel_requested = false;
    let source_name = data
        .import_review_state
        .source_name
        .clone()
        .unwrap_or_else(|| "Import".to_string());

    egui::Window::new(format!("Review Import: {source_name}"))
        .collapsible(false)
        .resizable(true)
        .default_width(360.0)
        .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-16.0, 56.0))
        .show(ctx, |ui| {
            ui.label(format!(
                "{} parsed entities",
                data.import_review_state.requests.len()
            ));
            ui.separator();

            ui.label("Transform");
            ui.horizontal(|ui| {
                ui.label("Unit scale");
                ui.add(
                    egui::DragValue::new(&mut data.import_review_state.settings.unit_scale)
                        .speed(0.01)
                        .range(0.0001..=10_000.0),
                );
            });
            ui.horizontal(|ui| {
                ui.label("Placement");
                egui::ComboBox::from_id_salt("import_origin_mode")
                    .selected_text(data.import_review_state.settings.origin_mode.label())
                    .show_ui(ui, |ui| {
                        for mode in ImportOriginMode::ALL {
                            ui.selectable_value(
                                &mut data.import_review_state.settings.origin_mode,
                                mode,
                                mode.label(),
                            );
                        }
                    });
            });
            ui.label(
                egui::RichText::new(data.import_review_state.settings.origin_mode.description())
                    .small()
                    .color(CHROME_MUTED),
            );
            if data.import_review_state.settings.origin_mode == ImportOriginMode::DocumentLocalOrigin
            {
                let status = if let Some(offset) = data.import_placement_state.local_origin_offset {
                    format!(
                        "Document import offset: x {:.2}, y {:.2}, z {:.2}",
                        offset.x, offset.y, offset.z
                    )
                } else {
                    "This import will establish the document-local offset from its bounds."
                        .to_string()
                };
                ui.label(egui::RichText::new(status).small().color(CHROME_MUTED));
            }
            ui.horizontal(|ui| {
                ui.label("Manual offset");
                ui.add(
                    egui::DragValue::new(&mut data.import_review_state.settings.origin_offset.x)
                        .speed(0.1)
                        .prefix("x "),
                );
                ui.add(
                    egui::DragValue::new(&mut data.import_review_state.settings.origin_offset.y)
                        .speed(0.1)
                        .prefix("y "),
                );
                ui.add(
                    egui::DragValue::new(&mut data.import_review_state.settings.origin_offset.z)
                        .speed(0.1)
                        .prefix("z "),
                );
            });

            ui.separator();
            ui.label("Layers");
            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                for layer in &mut data.import_review_state.layers {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut layer.include, "");
                        ui.checkbox(&mut layer.visible, "");
                        ui.label(format!("{} ({})", layer.name, layer.count));
                    });
                }
            });
            ui.label(egui::RichText::new("First checkbox imports the layer. Second controls initial visibility after import.").small().color(CHROME_MUTED));

            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    cancel_requested = true;
                }
                let import_enabled = data.import_review_state.layers.iter().any(|layer| layer.include);
                if ui.add_enabled(import_enabled, egui::Button::new("Import")).clicked() {
                    commit_requested = true;
                }
            });
        });

    if cancel_requested {
        *data.import_review_state = ImportReviewState::default();
        data.status_bar_data
            .set_feedback("Import cancelled".to_string(), 2.0);
    } else if commit_requested {
        match apply_import_review_to_pending(
            &mut data.import_review_state,
            &mut data.pending_import_commit,
            &mut data.import_placement_state,
            &mut data.imported_layer_panel_state,
        ) {
            Ok(()) => data
                .status_bar_data
                .set_feedback("Import queued".to_string(), 2.0),
            Err(error) => data.status_bar_data.set_feedback(error, 2.0),
        }
    }
}

fn draw_import_progress_window(ctx: &egui::Context, data: &ChromeData) {
    let Some(started_at) = data.import_progress.started_at else {
        return;
    };
    if started_at.elapsed().as_secs_f32() < 0.5 {
        return;
    }

    egui::Window::new("Importing")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 56.0))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!(
                    "Parsing {}...",
                    data.import_progress
                        .source_name
                        .as_deref()
                        .unwrap_or("file")
                ));
            });
        });
}

enum PropertyPanelAction {
    CommitAndFocusNext {
        index: usize,
        value: crate::authored_entity::PropertyValue,
    },
    FocusNext {
        index: usize,
        backwards: bool,
    },
    CancelEdit,
}

fn apply_property_panel_action(
    data: &mut ChromeData,
    fields: &[crate::authored_entity::PropertyFieldDef],
    action: PropertyPanelAction,
) {
    match action {
        PropertyPanelAction::CommitAndFocusNext { index, value } => {
            let Some(field) = fields.get(index) else {
                return;
            };
            let before = data.property_panel_data.snapshots.clone();
            let after = before
                .iter()
                .map(|snapshot| snapshot.set_property_json(field.name, &value.to_json()))
                .collect::<Result<Vec<_>, _>>();
            match after {
                Ok(after) => {
                    if before != after {
                        data.apply_entity_changes.write(ApplyEntityChangesCommand {
                            label: "Edit properties",
                            before: before.clone(),
                            after: after.clone(),
                        });
                    }
                    if fields.len() > 1 {
                        focus_index_in_property_panel(
                            &mut data.property_panel_state,
                            data.property_panel_data.entity_type.unwrap_or("mixed"),
                            fields,
                            (index + 1) % fields.len(),
                            &after,
                            &data.doc_props,
                        );
                    } else {
                        data.property_panel_state.active_field = None;
                        data.property_panel_state.buffer.clear();
                    }
                }
                Err(error) => data.status_bar_data.set_feedback(error, 2.0),
            }
        }
        PropertyPanelAction::FocusNext { index, backwards } => {
            if fields.is_empty() {
                data.property_panel_state.active_field = None;
                data.property_panel_state.buffer.clear();
                return;
            }
            let len = fields.len();
            let next_index = if backwards {
                index.checked_sub(1).unwrap_or(len - 1)
            } else {
                (index + 1) % len
            };
            focus_index_in_property_panel(
                &mut data.property_panel_state,
                data.property_panel_data.entity_type.unwrap_or("mixed"),
                fields,
                next_index,
                &data.property_panel_data.snapshots,
                &data.doc_props,
            );
        }
        PropertyPanelAction::CancelEdit => {
            data.property_panel_state.active_field = None;
            data.property_panel_state.buffer.clear();
        }
    }
}

struct PropertyPanelSection<'a> {
    title: &'static str,
    fields: Vec<(usize, &'a crate::authored_entity::PropertyFieldDef)>,
}

fn property_panel_sections(
    fields: &[crate::authored_entity::PropertyFieldDef],
) -> Vec<PropertyPanelSection<'_>> {
    let mut transform_fields = Vec::new();
    let mut property_fields = Vec::new();
    for (index, field) in fields.iter().enumerate() {
        if is_transform_property_field(field.name) {
            transform_fields.push((index, field));
        } else {
            property_fields.push((index, field));
        }
    }

    let mut sections = Vec::new();
    if !transform_fields.is_empty() {
        sections.push(PropertyPanelSection {
            title: "Transform",
            fields: transform_fields,
        });
    }
    if !property_fields.is_empty() {
        sections.push(PropertyPanelSection {
            title: "Properties",
            fields: property_fields,
        });
    }
    sections
}

fn is_transform_property_field(field_name: &str) -> bool {
    matches!(
        field_name,
        "start" | "end" | "centre" | "center" | "corner_a" | "corner_b" | "elevation"
    )
}

fn focus_index_in_property_panel(
    panel_state: &mut PropertyPanelState,
    entity_type: &str,
    fields: &[crate::authored_entity::PropertyFieldDef],
    index: usize,
    snapshots: &[crate::authored_entity::BoxedEntity],
    doc_props: &DocumentProperties,
) {
    let Some(field) = fields.get(index) else {
        panel_state.active_field = None;
        panel_state.buffer.clear();
        return;
    };
    let shared_value = shared_property_value(snapshots, field.name);
    focus_property_panel_field(
        panel_state,
        entity_type,
        field.name,
        &shared_value,
        doc_props,
    );
}

fn focus_property_panel_field(
    panel_state: &mut PropertyPanelState,
    entity_type: &str,
    field_name: &str,
    value: &Option<crate::authored_entity::PropertyValue>,
    doc_props: &DocumentProperties,
) {
    panel_state.active_field = Some(format!("{entity_type}:{field_name}"));
    panel_state.buffer = value
        .as_ref()
        .map(|value| edit_buffer_for_property_value(value, field_name, doc_props))
        .unwrap_or_default();
}

/// Render the semantic header strip at the top of the property panel.
///
/// Per `DEFINITION_BROWSER_UX_AGREEMENT.md` §"Hierarchy Labels": opening,
/// occurrence, definition, child definition, and generated part are stable
/// distinct concepts and must be labeled non-negotiably in the property
/// panel. Occurrences also need an "affects N occurrences" cue plus a
/// one-click route to their backing definition. Generated parts must route
/// to the controlling child definition before any one-off override.
///
/// The strip is silent for `Generic` selections — primitives and other
/// authored entities that have no special class/instance relationship — so
/// the existing property grid is unchanged for those cases.
fn draw_property_panel_semantic_header(
    ui: &mut egui::Ui,
    kind: &SelectionSemanticKind,
    pending: &mut PendingCommandInvocations,
    definition_registry: &dyn crate::plugins::modeling::definition::DefinitionLookup,
    material_registry: &MaterialRegistry,
) {
    let label = match kind {
        SelectionSemanticKind::Generic => return,
        SelectionSemanticKind::Opening => egui::RichText::new("Opening · wall void").color(CHROME_MUTED),
        SelectionSemanticKind::Occurrence {
            definition_display,
            sibling_count,
            ..
        } => {
            let suffix = match sibling_count {
                0 | 1 => "this is the only occurrence".to_string(),
                n => format!("{n} occurrences in this document"),
            };
            egui::RichText::new(format!(
                "Instance of: {definition_display} · {suffix}"
            ))
            .color(CHROME_MUTED)
        }
        SelectionSemanticKind::GeneratedPart {
            controlling_definition_display,
            ..
        } => egui::RichText::new(format!(
            "Generated from: {controlling_definition_display} · material is controlled by the definition"
        ))
        .color(CHROME_MUTED),
    };

    egui::Frame::group(ui.style())
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(label.small());
            });
            match kind {
                SelectionSemanticKind::Occurrence { .. } => {
                    if ui
                        .button("Open Definition")
                        .on_hover_text(
                            "Edit the reusable definition behind this occurrence. Changes affect every occurrence of the same definition.",
                        )
                        .clicked()
                    {
                        queue_command_invocation_resource(
                            pending,
                            "modeling.open_selected_occurrence_definition".to_string(),
                            serde_json::json!({}),
                        );
                    }
                }
                SelectionSemanticKind::GeneratedPart {
                    controlling_definition_display,
                    controlling_definition_id,
                } => {
                    // PP-DBUX5: show a read-only material chip for the
                    // generated part's effective material, resolved through the
                    // controlling child definition.  Clicking the chip or the
                    // "Open … Definition" button routes the user to the
                    // definition — per the agreement: "no fewer than one click
                    // and no raw definition-id strings shown to the user."
                    let ctrl_def_id = crate::plugins::modeling::definition::DefinitionId(
                        controlling_definition_id.clone(),
                    );
                    let effective_material_id = definition_registry
                        .get(&ctrl_def_id)
                        .and_then(|d| {
                            d.domain_data
                                .get("architectural")
                                .and_then(|a| a.get("material_assignment"))
                                .and_then(material_assignment_from_value)
                                .and_then(|a| a.render_material_id(None))
                        });

                    // Read-only material chip
                    let (mat_display, swatch_color) = match effective_material_id.as_deref() {
                        Some(id) => {
                            if let Some(def) = material_registry.get(id) {
                                let [r, g, b, a] = def.base_color;
                                (
                                    def.name.clone(),
                                    egui::Color32::from_rgba_premultiplied(
                                        (r.clamp(0.0, 1.0) * 255.0) as u8,
                                        (g.clamp(0.0, 1.0) * 255.0) as u8,
                                        (b.clamp(0.0, 1.0) * 255.0) as u8,
                                        (a.clamp(0.0, 1.0) * 255.0) as u8,
                                    ),
                                )
                            } else {
                                (id.to_string(), egui::Color32::from_gray(120))
                            }
                        }
                        None => ("—".to_string(), egui::Color32::from_gray(60)),
                    };

                    ui.horizontal(|ui| {
                        let swatch_size = egui::vec2(14.0, 14.0);
                        let (swatch_rect, _) =
                            ui.allocate_exact_size(swatch_size, egui::Sense::hover());
                        ui.painter().rect_filled(swatch_rect, 2.0, swatch_color);
                        ui.painter().rect_stroke(
                            swatch_rect,
                            2.0,
                            egui::Stroke::new(1.0, egui::Color32::from_gray(180)),
                            egui::StrokeKind::Inside,
                        );
                        ui.label(egui::RichText::new("Material:").small());
                        ui.label(
                            egui::RichText::new(&mat_display)
                                .small()
                                .strong()
                                .color(egui::Color32::from_gray(200)),
                        )
                        .on_hover_text(format!(
                            "Material is controlled by the {} definition. Open the definition to change it.",
                            controlling_definition_display
                        ));
                    });

                    let open_label = format!("Open {controlling_definition_display} Definition");
                    if ui
                        .button(open_label)
                        .on_hover_text(
                            "Edit the controlling child definition. Material and class-level overrides belong here.",
                        )
                        .clicked()
                    {
                        queue_command_invocation_resource(
                            pending,
                            "modeling.open_selected_occurrence_definition".to_string(),
                            serde_json::json!({}),
                        );
                    }
                }
                SelectionSemanticKind::Opening | SelectionSemanticKind::Generic => {}
            }
        });
    ui.add_space(4.0);
}

fn property_panel_title(
    entity_type: Option<&'static str>,
    count: usize,
    mixed_selection: bool,
) -> String {
    if mixed_selection {
        return format!("Mixed Selection ({count})");
    }
    match (entity_type, count) {
        (Some(entity_type), 1) => display_entity_type_name(entity_type),
        (Some(entity_type), count) => format!("{count} {}s", display_entity_type_name(entity_type)),
        (None, _) => "Selection".to_string(),
    }
}

fn display_entity_type_name(entity_type: &str) -> String {
    entity_type
        .split('_')
        .filter(|segment| !segment.is_empty())
        .map(|segment| {
            let mut chars = segment.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn format_panel_property_value(
    value: &crate::authored_entity::PropertyValue,
    field_name: &str,
    doc_props: &DocumentProperties,
) -> String {
    match value {
        crate::authored_entity::PropertyValue::Scalar(value)
            if scalar_uses_display_units(field_name) =>
        {
            doc_props
                .display_unit
                .format_value(*value, doc_props.precision)
        }
        crate::authored_entity::PropertyValue::Scalar(value) => format!("{value:.2}"),
        crate::authored_entity::PropertyValue::Vec2(value) => doc_props
            .display_unit
            .format_coordinates(&value.to_array(), doc_props.precision),
        // A direction is dimensionless, unlike an anchor/position vector.
        crate::authored_entity::PropertyValue::Vec3(value) if field_name == "direction" => {
            format!("{:.4}, {:.4}, {:.4}", value.x, value.y, value.z)
        }
        crate::authored_entity::PropertyValue::Vec3(value) => doc_props
            .display_unit
            .format_coordinates(&value.to_array(), doc_props.precision),
        crate::authored_entity::PropertyValue::Text(value) => value.clone(),
    }
}

fn edit_buffer_for_property_value(
    value: &crate::authored_entity::PropertyValue,
    field_name: &str,
    doc_props: &DocumentProperties,
) -> String {
    match value {
        crate::authored_entity::PropertyValue::Scalar(value)
            if scalar_uses_display_units(field_name) =>
        {
            format!("{:.2}", doc_props.display_unit.from_metres(*value))
        }
        crate::authored_entity::PropertyValue::Scalar(value) => format!("{value:.2}"),
        crate::authored_entity::PropertyValue::Vec2(value) => format!(
            "{:.2}, {:.2}",
            doc_props.display_unit.from_metres(value.x),
            doc_props.display_unit.from_metres(value.y)
        ),
        // A direction is dimensionless, unlike an anchor/position vector.
        crate::authored_entity::PropertyValue::Vec3(value) if field_name == "direction" => {
            format!("{:.4}, {:.4}, {:.4}", value.x, value.y, value.z)
        }
        crate::authored_entity::PropertyValue::Vec3(value) => format!(
            "{:.2}, {:.2}, {:.2}",
            doc_props.display_unit.from_metres(value.x),
            doc_props.display_unit.from_metres(value.y),
            doc_props.display_unit.from_metres(value.z)
        ),
        crate::authored_entity::PropertyValue::Text(value) => value.clone(),
    }
}

fn parse_panel_property_value(
    field_name: &str,
    kind: crate::authored_entity::PropertyValueKind,
    buffer: &str,
    doc_props: &DocumentProperties,
) -> Result<crate::authored_entity::PropertyValue, String> {
    let parsed = parse_property_value(kind.clone(), buffer)?;
    Ok(match parsed {
        crate::authored_entity::PropertyValue::Scalar(value)
            if scalar_uses_display_units(field_name) =>
        {
            crate::authored_entity::PropertyValue::Scalar(doc_props.display_unit.to_metres(value))
        }
        crate::authored_entity::PropertyValue::Vec2(value) => {
            crate::authored_entity::PropertyValue::Vec2(Vec2::new(
                doc_props.display_unit.to_metres(value.x),
                doc_props.display_unit.to_metres(value.y),
            ))
        }
        crate::authored_entity::PropertyValue::Vec3(value) if field_name == "direction" => {
            crate::authored_entity::PropertyValue::Vec3(value)
        }
        crate::authored_entity::PropertyValue::Vec3(value) => {
            crate::authored_entity::PropertyValue::Vec3(Vec3::new(
                doc_props.display_unit.to_metres(value.x),
                doc_props.display_unit.to_metres(value.y),
                doc_props.display_unit.to_metres(value.z),
            ))
        }
        value => value,
    })
}

fn scalar_uses_display_units(field_name: &str) -> bool {
    matches!(
        field_name,
        name if name.contains("height")
            || name.contains("width")
            || name.contains("thickness")
            || name.contains("radius")
            || name.contains("length")
            || name.contains("offset")
            || name.contains("extension")
            || name.contains("elevation")
    )
}

/// The frame of a small panel floating over the viewport (level picker,
/// stencil, perf overlay).
pub(crate) fn overlay_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(CHROME_BG)
        .stroke(egui::Stroke::new(1.0, CHROME_HOVER))
        .corner_radius(egui::CornerRadius::same(4))
        .inner_margin(egui::Margin::same(6))
}

/// Floor Plan level picker: the building's levels stacked top to bottom like a
/// section, the shown level highlighted. Choosing one runs the same
/// `drafting.set_plan_level` command agents use.
fn draw_plan_level_strip(
    ctx: &egui::Context,
    available: egui::Rect,
    plan: &crate::plugins::drafting::PlanCutState,
    pending: &mut PendingCommandInvocations,
    stencil_open: Option<bool>,
) -> Option<(bool, f32)> {
    let range = plan.view_range()?;
    let mut toggle_stencil = false;
    let active_key = range.level.as_ref().map(|level| level.key.as_str());
    let shown = egui::Area::new(egui::Id::new("floor_plan_levels"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::LEFT_TOP)
        .fixed_pos(available.left_top() + egui::vec2(10.0, 10.0))
        .show(ctx, |ui| {
            overlay_frame().show(ui, |ui| {
                // Name the mode and give its way out where the user is
                // looking, not only in the View menu.
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Floor Plan").strong());
                    if ui
                        .small_button("Exit")
                        .on_hover_text("Leave Floor Plan Mode and return to the 3D view")
                        .clicked()
                    {
                        queue_command_invocation_resource(
                            pending,
                            "drafting.toggle",
                            serde_json::json!({ "enabled": false }),
                        );
                    }
                });
                if !plan.levels().is_empty() {
                    ui.label(egui::RichText::new("Levels").small().color(CHROME_MUTED));
                }
                for level in plan.levels().iter().rev() {
                    let selected = active_key == Some(level.key.as_str());
                    let text = format!("{}   {:+.2} m", level.label, level.floor_elevation_m);
                    let text = if level.designated {
                        egui::RichText::new(text)
                    } else {
                        egui::RichText::new(text).italics()
                    };
                    let hover = if level.designated {
                        "Designated floor"
                    } else {
                        "Detected from floor surfaces; designate a floor to confirm it"
                    };
                    if ui
                        .selectable_label(selected, text)
                        .on_hover_text(hover)
                        .clicked()
                        && !selected
                    {
                        queue_command_invocation_resource(
                            pending,
                            "drafting.set_plan_level",
                            serde_json::json!({ "level": level.key }),
                        );
                    }
                }
                ui.separator();
                ui.label(
                    egui::RichText::new(format!("Cut at {:+.2} m", range.cut_elevation_m)).small(),
                );
                if let Some(open) = stencil_open {
                    toggle_stencil = ui
                        .selectable_label(open, "Stencil")
                        .on_hover_text("Furniture, fixtures and appliances to drag onto the plan")
                        .clicked();
                }
            });
        });
    Some((toggle_stencil, shown.response.rect.bottom()))
}

#[cfg(feature = "perf-stats")]
fn draw_perf_overlay(ctx: &egui::Context, available: egui::Rect, perf_stats: &PerfStats) {
    if !perf_stats.visible {
        return;
    }

    egui::Area::new(egui::Id::new("perf_overlay"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::LEFT_BOTTOM)
        .fixed_pos(available.left_bottom() + egui::vec2(10.0, -10.0))
        .show(ctx, |ui| {
            overlay_frame()
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.set_min_width(PERF_OVERLAY_WIDTH);
                    ui.label(egui::RichText::new(perf_overlay_text(perf_stats)).monospace());
                });
        });
}

/// Returns the content size that the ghost and landing slot share.
///
/// This is the inner content area (grip + button placeholders) before any
/// Frame margin/stroke is applied. Both `draw_drag_ghost` and `draw_landing_slot`
/// use this so the two shapes match visually.
fn ghost_content_size(button_count: usize, horizontal: bool) -> egui::Vec2 {
    let cap = if horizontal { 12 } else { 8 };
    let buttons = button_count.min(cap) as f32 * TOOLBAR_BUTTON_SIZE;
    // Add the ghost Frame's own overhead (inner_margin=4 each side → 8, stroke=2 each side → 4).
    let frame_overhead = 12.0;
    if horizontal {
        egui::vec2(
            TOOLBAR_GRIP_SIZE + buttons + frame_overhead,
            TOOLBAR_BUTTON_SIZE,
        )
    } else {
        egui::vec2(
            TOOLBAR_BUTTON_SIZE,
            TOOLBAR_GRIP_SIZE + buttons + frame_overhead,
        )
    }
}

fn camera_toolbar_content_size(horizontal: bool) -> egui::Vec2 {
    if horizontal {
        egui::vec2(420.0, TOOLBAR_BUTTON_SIZE)
    } else {
        egui::vec2(
            TOOLBAR_BUTTON_SIZE,
            TOOLBAR_GRIP_SIZE + 6.0 * TOOLBAR_BUTTON_SIZE + CAMERA_VERTICAL_SLIDER_HEIGHT + 32.0,
        )
    }
}

fn toolbar_content_size(descriptor: &ToolbarDescriptor, horizontal: bool) -> egui::Vec2 {
    if descriptor.id == CAMERA_TOOLBAR_ID {
        camera_toolbar_content_size(horizontal)
    } else {
        let btn = descriptor
            .sections
            .iter()
            .map(|section| section.command_ids.len())
            .sum::<usize>();
        ghost_content_size(btn, horizontal)
    }
}

/// Space between neighbouring toolbars in one band: frame margins, separator
/// and item spacing, as measured in the rendered chrome.
const TOOLBAR_BAND_GAP: f32 = 24.0;

/// Main-axis extent a toolbar needs in its band: the size it was drawn at last
/// frame when known, otherwise an estimate from its button count.
fn toolbar_band_extent(
    descriptor: &ToolbarDescriptor,
    horizontal: bool,
    measured: &HashMap<String, egui::Vec2>,
) -> f32 {
    let main_axis = |size: egui::Vec2| if horizontal { size.x } else { size.y };
    measured
        .get(&descriptor.id)
        .map(|size| main_axis(*size))
        .unwrap_or_else(|| {
            if descriptor.id == CAMERA_TOOLBAR_ID {
                return main_axis(camera_toolbar_content_size(horizontal));
            }
            let buttons: usize = descriptor
                .sections
                .iter()
                .map(|section| section.command_ids.len())
                .sum();
            let section_breaks = descriptor.sections.len().saturating_sub(1);
            TOOLBAR_GRIP_SIZE
                + buttons as f32 * (TOOLBAR_BUTTON_SIZE + 3.0)
                + section_breaks as f32 * 8.0
                + 12.0
        })
}

/// Split each band so its items fit `available` along the band's main axis.
/// Returns `(band index, spill index, items)`; spill 0 is the band itself and
/// higher spills are the overflow, in order. An item larger than `available`
/// still gets a band of its own.
fn split_overflowing_bands<T>(
    bands: Vec<Vec<T>>,
    available: f32,
    extent: impl Fn(&T) -> f32,
) -> Vec<(u32, u32, Vec<T>)> {
    let mut result = Vec::new();
    for (band_idx, band) in bands.into_iter().enumerate() {
        let mut spill = 0u32;
        let mut current = Vec::new();
        let mut used = 0.0f32;
        for item in band {
            let needed = extent(&item) + TOOLBAR_BAND_GAP;
            if !current.is_empty() && used + needed > available {
                result.push((band_idx as u32, spill, std::mem::take(&mut current)));
                spill += 1;
                used = 0.0;
            }
            used += needed;
            current.push(item);
        }
        if !current.is_empty() {
            result.push((band_idx as u32, spill, current));
        }
    }
    result
}

/// Draws a ghost-sized landing slot at the current position in `ui`.
///
/// The slot has the same dimensions as the drag ghost so the user can see
/// exactly where and how big the toolbar will appear when dropped.
fn draw_landing_slot(ui: &mut egui::Ui, size: egui::Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius::same(4),
        CHROME_ACCENT.gamma_multiply(0.12),
    );
    // Draw a 2 px accent border using four line segments (avoids rect_stroke API variance).
    let r = rect.shrink(1.0);
    let s = egui::Stroke::new(2.0, CHROME_ACCENT);
    ui.painter().line_segment([r.left_top(), r.right_top()], s);
    ui.painter()
        .line_segment([r.right_top(), r.right_bottom()], s);
    ui.painter()
        .line_segment([r.right_bottom(), r.left_bottom()], s);
    ui.painter()
        .line_segment([r.left_bottom(), r.left_top()], s);
}

/// Draws all toolbars in a single row/column band as one egui panel.
///
/// Each toolbar within the row is rendered as a visually bounded `Frame` box.
/// For Top/Bottom docks the toolbars are laid out left-to-right; for Left/Right
/// they are stacked top-to-bottom.
///
/// When a drag targets this row the function inserts a ghost-sized landing slot
/// at the insertion point and omits the dragged toolbar from its original
/// position (replacing it with the slot for same-row reorders, or a dimmed
/// placeholder for cross-row drags).
fn draw_toolbar_row(
    ctx: &egui::Context,
    render: &mut ToolbarRenderContext<'_, '_, '_>,
    descriptors: &[&ToolbarDescriptor],
    dock: ToolbarDock,
    row_idx: u32,
    spill: u32,
) {
    let panel_id = if spill == 0 {
        format!("toolbar_row.{}.{}", dock.as_str(), row_idx)
    } else {
        format!("toolbar_row.{}.{}.spill{}", dock.as_str(), row_idx, spill)
    };
    let horizontal = matches!(dock, ToolbarDock::Top | ToolbarDock::Bottom);

    // Pre-extract everything we need from `render` before the closure captures it,
    // so the closure only needs one mutable borrow of `render` at a time.
    let dragged_id: Option<String> = render
        .drag_state
        .active
        .as_ref()
        .map(|d| d.toolbar_id.clone());
    let insertion_target: Option<InsertionTarget> = render
        .drag_state
        .active
        .as_ref()
        .and_then(|d| d.target.clone());

    let is_target_row = insertion_target
        .as_ref()
        .map(|t| !t.new_row && t.dock == dock && t.row == row_idx)
        .unwrap_or(false);

    // Compute the landing slot size once (matches ghost dimensions).
    let slot_size: Option<egui::Vec2> = if is_target_row {
        dragged_id
            .as_deref()
            .and_then(|id| render.toolbar_registry.toolbars().find(|d| d.id == id))
            .map(|desc| {
                let slot_horizontal = insertion_target
                    .as_ref()
                    .map(|t| matches!(t.dock, ToolbarDock::Top | ToolbarDock::Bottom))
                    .unwrap_or(horizontal);
                toolbar_content_size(desc, slot_horizontal)
            })
    } else {
        None
    };

    let insert_after_id: Option<String> = insertion_target
        .as_ref()
        .and_then(|t| t.insert_after.clone());

    let render_row = |ui: &mut egui::Ui| {
        let row_layout = if horizontal {
            egui::Layout::left_to_right(egui::Align::Center)
        } else {
            egui::Layout::top_down(egui::Align::Center)
        };

        ui.with_layout(row_layout, |ui| {
            // Counts items placed so far; used to decide when to draw separators.
            let mut placed = 0usize;

            // Prepend slot (insert_after == None means "before the first toolbar").
            if is_target_row && insert_after_id.is_none() && spill == 0 {
                if let Some(size) = slot_size {
                    draw_landing_slot(ui, size);
                    placed += 1;
                }
            }

            for descriptor in descriptors {
                let is_this_dragged = dragged_id.as_deref() == Some(descriptor.id.as_str());
                // For same-row reorders the slot replaces the toolbar entirely.
                if is_this_dragged && is_target_row {
                    continue;
                }

                if placed > 0 {
                    ui.separator();
                }

                let frame_stroke = if is_this_dragged {
                    // Cross-row drag: faint placeholder in the source row.
                    egui::Stroke::new(1.0, CHROME_MUTED.gamma_multiply(0.3))
                } else {
                    egui::Stroke::new(1.0, CHROME_HOVER)
                };

                let frame_response = egui::Frame::new()
                    .stroke(frame_stroke)
                    .corner_radius(egui::CornerRadius::same(3))
                    .inner_margin(egui::Margin::same(2))
                    .show(ui, |ui| {
                        draw_toolbar_content(ui, render, descriptor, dock);
                    });
                // Record rect for insertion-target computation next frame.
                render
                    .drag_state
                    .toolbar_rects
                    .insert(descriptor.id.clone(), frame_response.response.rect);
                frame_response.response.context_menu(|ui| {
                    draw_toolbar_visibility_menu(
                        ui,
                        render.toolbar_registry,
                        render.toolbar_layout_state,
                        render.doc_props,
                    );
                });
                placed += 1;

                // Append/insert slot after this toolbar if it is the insert_after target.
                if is_target_row && insert_after_id.as_deref() == Some(descriptor.id.as_str()) {
                    if let Some(size) = slot_size {
                        ui.separator();
                        draw_landing_slot(ui, size);
                        placed += 1;
                    }
                }
            }
        });
    };

    match dock {
        ToolbarDock::Top => {
            show_top_level_panel(egui::Panel::top(panel_id).resizable(false), ctx, render_row);
        }
        ToolbarDock::Bottom => {
            show_top_level_panel(
                egui::Panel::bottom(panel_id).resizable(false),
                ctx,
                render_row,
            );
        }
        ToolbarDock::Left => {
            show_top_level_panel(
                egui::Panel::left(panel_id)
                    .resizable(false)
                    .default_size(TOOLBAR_SIDE_WIDTH)
                    .size_range(TOOLBAR_SIDE_WIDTH..=TOOLBAR_SIDE_WIDTH),
                ctx,
                render_row,
            );
        }
        ToolbarDock::Right => {
            show_top_level_panel(
                egui::Panel::right(panel_id)
                    .resizable(false)
                    .default_size(TOOLBAR_SIDE_WIDTH)
                    .size_range(TOOLBAR_SIDE_WIDTH..=TOOLBAR_SIDE_WIDTH),
                ctx,
                render_row,
            );
        }
        ToolbarDock::Floating => {
            // Floating toolbars are rendered by draw_floating_toolbar, not here.
        }
    }
}

/// Draws a single toolbar's grip and buttons into the given `ui`.
///
/// Does not create any panel — intended to be called within `draw_toolbar_row`.
fn draw_toolbar_content(
    ui: &mut egui::Ui,
    render: &mut ToolbarRenderContext<'_, '_, '_>,
    descriptor: &ToolbarDescriptor,
    dock: ToolbarDock,
) {
    let horizontal = matches!(dock, ToolbarDock::Top | ToolbarDock::Bottom);
    let is_dragging = render
        .drag_state
        .active
        .as_ref()
        .map(|d| d.toolbar_id == descriptor.id)
        .unwrap_or(false);

    if is_dragging {
        let size = toolbar_content_size(descriptor, horizontal);
        if horizontal {
            ui.allocate_space(size);
        } else {
            ui.allocate_space(egui::vec2(TOOLBAR_SIDE_WIDTH - 8.0, size.y));
        }
        return;
    }

    if descriptor.id == CAMERA_TOOLBAR_ID {
        draw_camera_toolbar_content(ui, render, dock, horizontal, descriptor);
        return;
    }

    let content_layout = if horizontal {
        egui::Layout::left_to_right(egui::Align::Center)
    } else {
        egui::Layout::top_down(egui::Align::Center)
    };

    ui.with_layout(content_layout, |ui| {
        let grip = draw_toolbar_grip(ui, dock);
        if grip.drag_started() {
            render.drag_state.active = Some(ActiveToolbarDrag {
                toolbar_id: descriptor.id.clone(),
                original_dock: dock,
                target: None,
            });
        }

        for (section_index, section) in descriptor.sections.iter().enumerate() {
            let available_commands = section
                .command_ids
                .iter()
                .filter_map(|command_id| render.command_registry.get(command_id))
                .filter(|cmd| command_capability_enabled(cmd, render.capability_activation))
                .collect::<Vec<_>>();
            if available_commands.is_empty() {
                continue;
            }
            if section_index > 0 {
                ui.separator();
            }

            let section_layout = if matches!(dock, ToolbarDock::Top | ToolbarDock::Bottom) {
                egui::Layout::left_to_right(egui::Align::Center)
            } else {
                egui::Layout::top_down(egui::Align::Center)
            };
            ui.with_layout(section_layout, |ui| {
                for command in available_commands {
                    let active = command.activates_tool.as_deref() == Some(render.current_tool)
                        || render.active_transform_command == Some(command.id.as_str());
                    let image = toolbar_image(render.contexts, render.icon_registry, command);
                    let mut button = if let Some(img) = image {
                        egui::Button::image(img)
                    } else {
                        egui::Button::new(toolbar_button_fallback_text(command))
                    };
                    button = button
                        .min_size(egui::vec2(TOOLBAR_BUTTON_SIZE, TOOLBAR_BUTTON_SIZE))
                        .fill(if active { CHROME_ACCENT } else { CHROME_BG });
                    let enabled = !command.requires_selection || render.selection_count > 0;
                    let response = ui.add_enabled(enabled, button);
                    // Workaround: egui's hovered()/clicked() flags are
                    // broken for toolbar buttons (contains_pointer=true
                    // but hovered=false). Detect hover and click manually
                    // from contains_pointer + raw pointer state.
                    let ptr_over = enabled && response.contains_pointer();
                    if ptr_over {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        egui::Tooltip::always_open(
                            ui.ctx().clone(),
                            response.layer_id,
                            response.id.with("tip"),
                            egui::PopupAnchor::Pointer,
                        )
                        .gap(12.0)
                        .show(|ui| {
                            ui.label(command_tooltip_text(command));
                        });
                    }
                    if ptr_over && ui.ctx().input(|i| i.pointer.primary_released()) {
                        queue_visible_command(
                            ui.ctx(),
                            render.pending_command_invocations,
                            render.status_bar_data,
                            command,
                        );
                    }
                }
            });
        }
    });
}

fn draw_camera_toolbar_content(
    ui: &mut egui::Ui,
    render: &mut ToolbarRenderContext<'_, '_, '_>,
    dock: ToolbarDock,
    horizontal: bool,
    descriptor: &ToolbarDescriptor,
) {
    let content_layout = if horizontal {
        egui::Layout::left_to_right(egui::Align::Center)
    } else {
        egui::Layout::top_down(egui::Align::Center)
    };

    ui.with_layout(content_layout, |ui| {
        let grip = draw_toolbar_grip(ui, dock);
        if grip.drag_started() {
            render.drag_state.active = Some(ActiveToolbarDrag {
                toolbar_id: descriptor.id.clone(),
                original_dock: dock,
                target: None,
            });
        }

        draw_camera_toolbar_controls(ui, &mut *render.camera_controls, horizontal);
    });
}

fn draw_camera_toolbar_controls(
    ui: &mut egui::Ui,
    controls: &mut CameraControlsState,
    horizontal: bool,
) {
    let focal_range = focal_length_range_mm();

    if horizontal {
        ui.separator();
        ui.horizontal(|ui| {
            projection_mode_button(
                ui,
                controls,
                CameraProjectionMode::Perspective,
                "Perspective",
                egui::vec2(96.0, TOOLBAR_BUTTON_SIZE),
            );
            if projection_mode_button(
                ui,
                controls,
                CameraProjectionMode::Isometric,
                "Isometric",
                egui::vec2(88.0, TOOLBAR_BUTTON_SIZE),
            ) {
                controls.pending_view_preset = Some(CameraViewPreset::Isometric);
            }
        });

        ui.separator();
        ui.horizontal(|ui| {
            for (label, preset) in [
                ("Iso", CameraViewPreset::Isometric),
                ("Front", CameraViewPreset::Front),
                ("Back", CameraViewPreset::Back),
                ("Top", CameraViewPreset::Top),
                ("Bottom", CameraViewPreset::Bottom),
                ("Left", CameraViewPreset::Left),
                ("Right", CameraViewPreset::Right),
            ] {
                if ui
                    .add_sized(
                        egui::vec2(TOOLBAR_BUTTON_SIZE + 8.0, TOOLBAR_BUTTON_SIZE),
                        egui::Button::new(label),
                    )
                    .clicked()
                {
                    controls.pending_view_preset = Some(preset);
                }
            }
        });

        ui.separator();
        ui.label(format!("Lens {:.0} mm", controls.focal_length_mm));
        let slider = egui::Slider::new(&mut controls.focal_length_mm, focal_range)
            .show_value(false)
            .clamping(egui::SliderClamping::Always);
        ui.add_enabled_ui(
            controls.projection_mode == CameraProjectionMode::Perspective,
            |ui| {
                ui.add_sized(egui::vec2(CAMERA_LENS_SLIDER_WIDTH, 0.0), slider);
            },
        );
    } else {
        ui.separator();
        for (label, mode) in [
            ("P", CameraProjectionMode::Perspective),
            ("I", CameraProjectionMode::Isometric),
        ] {
            let clicked = projection_mode_button(
                ui,
                controls,
                mode,
                label,
                egui::vec2(TOOLBAR_BUTTON_SIZE, TOOLBAR_BUTTON_SIZE),
            );
            if clicked && mode == CameraProjectionMode::Isometric {
                controls.pending_view_preset = Some(CameraViewPreset::Isometric);
            }
        }

        ui.separator();
        for (label, preset) in [
            ("I", CameraViewPreset::Isometric),
            ("F", CameraViewPreset::Front),
            ("Bk", CameraViewPreset::Back),
            ("T", CameraViewPreset::Top),
            ("B", CameraViewPreset::Bottom),
            ("L", CameraViewPreset::Left),
            ("R", CameraViewPreset::Right),
        ] {
            if ui
                .add_sized(
                    egui::vec2(TOOLBAR_BUTTON_SIZE, TOOLBAR_BUTTON_SIZE),
                    egui::Button::new(label),
                )
                .clicked()
            {
                controls.pending_view_preset = Some(preset);
            }
        }

        ui.separator();
        ui.label(format!("{:.0} mm", controls.focal_length_mm));
        let slider = egui::Slider::new(&mut controls.focal_length_mm, focal_range)
            .vertical()
            .show_value(false)
            .clamping(egui::SliderClamping::Always);
        ui.add_enabled_ui(
            controls.projection_mode == CameraProjectionMode::Perspective,
            |ui| {
                ui.add_sized(
                    egui::vec2(TOOLBAR_BUTTON_SIZE, CAMERA_VERTICAL_SLIDER_HEIGHT),
                    slider,
                );
            },
        );
    }
}

fn projection_mode_button(
    ui: &mut egui::Ui,
    controls: &mut CameraControlsState,
    mode: CameraProjectionMode,
    label: &str,
    size: egui::Vec2,
) -> bool {
    let selected = controls.projection_mode == mode;
    let response = ui.add_sized(
        size,
        egui::Button::new(label).fill(if selected { CHROME_ACCENT } else { CHROME_BG }),
    );
    if response.clicked() {
        controls.projection_mode = mode;
        return true;
    }
    false
}

fn draw_floating_toolbar(
    ctx: &egui::Context,
    render: &mut ToolbarRenderContext<'_, '_, '_>,
    descriptor: &ToolbarDescriptor,
) {
    let is_dragging = render
        .drag_state
        .active
        .as_ref()
        .map(|d| d.toolbar_id == descriptor.id)
        .unwrap_or(false);
    if is_dragging {
        return;
    }

    let floating_entry = render.floating_states.entries.get(&descriptor.id).cloned();
    let minimized = floating_entry
        .as_ref()
        .map(|e| e.minimized)
        .unwrap_or(false);
    let pos = floating_entry
        .as_ref()
        .map(|e| egui::pos2(e.position[0], e.position[1]))
        .unwrap_or_else(|| egui::pos2(100.0, 100.0));

    let window_id = egui::Id::new(format!("floating_toolbar_{}", descriptor.id));

    egui::Window::new(&descriptor.label)
        .id(window_id)
        .current_pos(pos)
        .collapsible(false)
        .resizable(false)
        .title_bar(false)
        .movable(false)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let grip = draw_toolbar_grip(ui, ToolbarDock::Floating);

                if grip.double_clicked() {
                    if let Some(entry) = render.floating_states.entries.get_mut(&descriptor.id) {
                        entry.minimized = !entry.minimized;
                        persist_floating_toolbar_states(render);
                    }
                }

                // Grip drag: move the floating window, or initiate re-dock.
                if grip.dragged() {
                    let delta = grip.drag_delta();
                    if let Some(entry) = render.floating_states.entries.get_mut(&descriptor.id) {
                        entry.position[0] += delta.x;
                        entry.position[1] += delta.y;
                        persist_floating_toolbar_states(render);
                    }
                    // Check if we're near a dock edge — if so, start a re-dock drag.
                    if let Some(cursor) = ctx.pointer_hover_pos() {
                        if dock_target_for_position(ctx, cursor).is_some()
                            && render.drag_state.active.is_none()
                        {
                            render.drag_state.active = Some(ActiveToolbarDrag {
                                toolbar_id: descriptor.id.clone(),
                                original_dock: ToolbarDock::Floating,
                                target: None,
                            });
                        }
                    }
                }

                if minimized {
                    ui.label(
                        egui::RichText::new(&descriptor.label)
                            .color(CHROME_MUTED)
                            .small(),
                    );
                } else if descriptor.id == CAMERA_TOOLBAR_ID {
                    draw_camera_toolbar_controls(ui, &mut *render.camera_controls, true);
                } else {
                    for (section_index, section) in descriptor.sections.iter().enumerate() {
                        let available_commands = section
                            .command_ids
                            .iter()
                            .filter_map(|command_id| render.command_registry.get(command_id))
                            .filter(|cmd| {
                                command_capability_enabled(cmd, render.capability_activation)
                            })
                            .collect::<Vec<_>>();
                        if available_commands.is_empty() {
                            continue;
                        }
                        if section_index > 0 {
                            ui.separator();
                        }
                        for command in available_commands {
                            let active = command.activates_tool.as_deref()
                                == Some(render.current_tool)
                                || render.active_transform_command == Some(command.id.as_str());
                            let image =
                                toolbar_image(render.contexts, render.icon_registry, command);
                            let mut button = if let Some(img) = image {
                                egui::Button::image(img)
                            } else {
                                egui::Button::new(toolbar_button_fallback_text(command))
                            };
                            button = button
                                .min_size(egui::vec2(TOOLBAR_BUTTON_SIZE, TOOLBAR_BUTTON_SIZE))
                                .fill(if active { CHROME_ACCENT } else { CHROME_BG });
                            let enabled = !command.requires_selection || render.selection_count > 0;
                            let response = ui.add_enabled(enabled, button);
                            let ptr_over = enabled && response.contains_pointer();
                            if ptr_over {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                egui::Tooltip::always_open(
                                    ui.ctx().clone(),
                                    response.layer_id,
                                    response.id.with("tip"),
                                    egui::PopupAnchor::Pointer,
                                )
                                .gap(12.0)
                                .show(|ui| {
                                    ui.label(&command.label);
                                });
                            }
                            if ptr_over && ui.ctx().input(|i| i.pointer.primary_released()) {
                                queue_visible_command(
                                    ui.ctx(),
                                    render.pending_command_invocations,
                                    render.status_bar_data,
                                    command,
                                );
                            }
                        }
                    }
                }
            });
        });
}

fn persist_floating_toolbar_states(render: &mut ToolbarRenderContext<'_, '_, '_>) {
    render.doc_props.domain_defaults.insert(
        "floating_toolbar_states".to_string(),
        serialize_floating_states(&render.floating_states.entries),
    );
}

fn draw_viewport_context_menu(
    ctx: &egui::Context,
    menu: &mut ViewportContextMenu,
    selection_count: usize,
    selected_group_count: usize,
    selected_linked_group_count: usize,
    pending: &mut PendingCommandInvocations,
    registry: &CommandRegistry,
    context_commands: &ViewportContextCommandRegistry,
) {
    if !menu.open || menu.needs_predicates {
        return;
    }

    let has_selection = selection_count > 0;

    let area_response = egui::Area::new(egui::Id::new("viewport_ctx_menu"))
        .fixed_pos(menu.position)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                chrome_menu_style(ui.style_mut());

                // Labels carry no shortcut text of their own: the chord is read
                // from the command descriptor so the menu can never disagree
                // with what the keyboard actually does.
                macro_rules! item {
                    ($label:expr, $id:expr) => {{
                        item!(enabled: true, $label, $id, serde_json::json!({}));
                    }};
                    ($label:expr, $id:expr, $params:expr) => {{
                        item!(enabled: true, $label, $id, $params);
                    }};
                    (enabled: $enabled:expr, $label:expr, $id:expr) => {{
                        item!(enabled: $enabled, $label, $id, serde_json::json!({}));
                    }};
                    (enabled: $enabled:expr, $label:expr, $id:expr, $params:expr) => {{
                        let shortcut = command_shortcut_for_platform(registry, $id);
                        if menu_row_button_with_shortcut(
                            ui,
                            $enabled,
                            $label,
                            shortcut.as_deref(),
                        )
                        .clicked()
                        {
                            queue_command_invocation_resource(pending, $id.to_string(), $params);
                            menu.open = false;
                        }
                    }};
                }

                if has_selection {
                    item!("Properties\u{2026}", "core.show_properties");
                    if let Some((id, label)) = menu.pointed_object.clone() {
                        item!(
                            format!("{label} Properties\u{2026}").as_str(),
                            "core.show_properties",
                            serde_json::json!({ "element_id": id })
                        );
                    }
                    ui.separator();
                    item!("Move", "modeling.move");
                    item!("Rotate", "modeling.rotate");
                    item!("Scale", "modeling.scale");
                    let contributed =
                        viewport_context_commands(registry, context_commands, selection_count).into_iter().filter(|cmd| !menu.excluded_commands.contains(&cmd.id)).collect::<Vec<_>>();
                    if !contributed.is_empty() {
                        ui.separator();
                        for descriptor in contributed {
                            item!(descriptor.label.as_str(), descriptor.id.as_str());
                        }
                    }
                    ui.separator();

                    item!(
                        "Materials\u{2026}",
                        "materials.toggle_browser",
                        serde_json::json!({ "visible": true })
                    );
                    item!("Definitions\u{2026}", "modeling.toggle_definitions_browser");
                    ui.separator();
                    item!("Zoom to Selection", "core.zoom_to_selection");
                    item!("Lock Selected", "view.lock_selected");
                    ui.separator();
                    item!("Group", "modeling.group");
                    if selected_group_count == 1 {
                        if selected_linked_group_count == 1 {
                            menu_row_button_enabled(ui, false, "Ungroup")
                                .on_hover_text(
                                    "Linked models cannot be ungrouped directly because that would break the live link and leave ordinary scene objects behind.",
                                );
                            item!("Open Linked Model", "modeling.open_linked_model");
                            item!("Refresh Linked Model", "modeling.refresh_linked_models");
                        } else {
                            item!("Ungroup", "modeling.ungroup");
                            item!(
                                "Create Linked Model",
                                "modeling.create_linked_model_from_selection"
                            );
                        }
                    } else if selected_group_count > 0 {
                        item!("Ungroup", "modeling.ungroup");
                    }
                    ui.separator();
                    item!("Hide Selected", "view.hide_selected");
                    item!("Duplicate", "core.duplicate");
                    item!("Deselect", "core.deselect");
                    item!("Delete", "core.delete");
                } else {
                    item!("Select All", "core.select_all");
                    ui.separator();
                    item!(
                        "Materials\u{2026}",
                        "materials.toggle_browser",
                        serde_json::json!({ "visible": true })
                    );
                    item!("Definitions\u{2026}", "modeling.toggle_definitions_browser");
                    ui.separator();
                    item!("Zoom to Extents", "core.zoom_to_extents");
                }
            });
        });

    // Close on click outside or Escape.
    let clicked_outside =
        ctx.input(|i| i.pointer.any_click()) && !area_response.response.contains_pointer();
    let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    if (!menu.just_opened && clicked_outside) || escape {
        menu.open = false;
    }
    menu.just_opened = false;
}

fn draw_toolbar_visibility_menu(
    ui: &mut egui::Ui,
    toolbar_registry: &ToolbarRegistry,
    toolbar_layout_state: &mut ToolbarLayoutState,
    doc_props: &mut DocumentProperties,
) {
    chrome_menu_style(ui.style_mut());
    let mut descriptors = toolbar_registry.toolbars().collect::<Vec<_>>();
    descriptors.sort_by(|left, right| left.label.cmp(&right.label));
    for descriptor in descriptors {
        let visible = toolbar_layout_state
            .entries
            .get(&descriptor.id)
            .map(|entry| entry.visible)
            .unwrap_or(descriptor.id == "core");
        if menu_row_button_state(
            ui,
            descriptor.id != "core",
            Some(visible),
            &descriptor.label,
            None,
        )
        .clicked()
        {
            set_toolbar_visibility(toolbar_layout_state, doc_props, &descriptor.id, !visible);
        }
    }
}

fn draw_extensions_window(
    ctx: &egui::Context,
    state: &mut ExtensionsWindowState,
    capabilities: &CapabilityRegistry,
    activation: &mut CapabilityActivation,
) {
    if !state.visible {
        return;
    }

    egui::Window::new("Extensions")
        .open(&mut state.visible)
        .default_width(440.0)
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new(
                    "Extensions bundle optional tools and menu items. \
                     Disabling one hides its commands and toolbars \
                     from the UI; authored content (dimensions, \
                     guide lines, sections) remains in the document.",
                )
                .small()
                .color(CHROME_MUTED),
            );
            ui.add_space(8.0);

            let mut capability_ids: Vec<&str> = capabilities
                .capabilities()
                .iter()
                .map(|cap| cap.id.as_str())
                .collect();
            capability_ids.sort_unstable();

            if capability_ids.is_empty() {
                ui.label("No extensions registered.");
                return;
            }

            egui::Grid::new("extensions_grid")
                .num_columns(2)
                .striped(true)
                .show(ui, |ui| {
                    for id in capability_ids {
                        let Some(descriptor) = capabilities.capability(id) else {
                            continue;
                        };
                        let mut enabled = activation.is_enabled(id);
                        let checkbox = ui.checkbox(&mut enabled, &descriptor.name);
                        if checkbox.changed() {
                            activation.set_enabled(id, enabled);
                        }
                        let hover_text = descriptor
                            .description
                            .clone()
                            .unwrap_or_else(|| descriptor.id.clone());
                        checkbox.on_hover_text(hover_text.clone());
                        ui.label(egui::RichText::new(hover_text).small().color(CHROME_MUTED));
                        ui.end_row();
                    }
                });
        });
}

fn draw_project_settings_window(
    ctx: &egui::Context,
    state: &mut ProjectSettingsWindowState,
    doc_props: &mut DocumentProperties,
) {
    if !state.visible {
        return;
    }

    egui::Window::new("Project Settings")
        .open(&mut state.visible)
        .default_width(420.0)
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new(
                    "These settings belong to the model and are saved with the project. Dimensions, tape measurements, coordinates, and drafting exports use these defaults unless an annotation explicitly overrides them.",
                )
                .small()
                .color(CHROME_MUTED),
            );
            ui.add_space(8.0);

            ui.collapsing("Project", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut doc_props.name);
                });
                ui.label("Description");
                ui.text_edit_multiline(&mut doc_props.description);
            });

            ui.collapsing("Units", |ui| {
                draw_project_unit_controls(ui, doc_props);
            });

            ui.collapsing("Modeling Grid", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Snap");
                    ui.add(
                        egui::DragValue::new(&mut doc_props.snap_increment)
                            .speed(0.01)
                            .range(0.0001..=1000.0)
                            .suffix(" m"),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("Minor grid");
                    ui.add(
                        egui::DragValue::new(&mut doc_props.grid_minor_spacing)
                            .speed(0.1)
                            .range(0.0001..=1000.0)
                            .suffix(" m"),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("Major grid");
                    ui.add(
                        egui::DragValue::new(&mut doc_props.grid_major_spacing)
                            .speed(0.1)
                            .range(0.0001..=1000.0)
                            .suffix(" m"),
                    );
                });
                ui.label(
                    egui::RichText::new(
                        "Grid and snap distances are stored in model metres. Displayed coordinates and measurements use the selected project unit.",
                    )
                    .small()
                    .color(CHROME_MUTED),
                );
            });
        });
}

fn draw_project_unit_controls(ui: &mut egui::Ui, doc_props: &mut DocumentProperties) {
    ui.label(egui::RichText::new("Metric").small().color(CHROME_MUTED));
    egui::Grid::new("project_metric_units")
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            for unit in [
                DisplayUnit::Millimetres,
                DisplayUnit::Centimetres,
                DisplayUnit::Metres,
            ] {
                ui.radio_value(&mut doc_props.display_unit, unit, display_unit_label(unit));
                ui.label(egui::RichText::new(display_unit_description(unit)).small());
                ui.end_row();
            }
        });

    ui.add_space(6.0);
    ui.label(egui::RichText::new("Imperial").small().color(CHROME_MUTED));
    egui::Grid::new("project_imperial_units")
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            for unit in [DisplayUnit::Feet, DisplayUnit::Inches] {
                ui.radio_value(&mut doc_props.display_unit, unit, display_unit_label(unit));
                ui.label(egui::RichText::new(display_unit_description(unit)).small());
                ui.end_row();
            }
        });

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label("Decimal places");
        ui.add(egui::Slider::new(&mut doc_props.precision, 0..=6));
    });
    ui.label(
        egui::RichText::new(format!(
            "Preview: {}",
            doc_props
                .display_unit
                .format_value(7.2277, doc_props.precision)
        ))
        .small()
        .color(CHROME_MUTED),
    );
}

fn display_unit_label(unit: DisplayUnit) -> &'static str {
    match unit {
        DisplayUnit::Millimetres => "Millimetres (mm)",
        DisplayUnit::Centimetres => "Centimetres (cm)",
        DisplayUnit::Metres => "Metres (m)",
        DisplayUnit::Feet => "Feet (ft)",
        DisplayUnit::Inches => "Inches (in)",
    }
}

fn display_unit_description(unit: DisplayUnit) -> &'static str {
    match unit {
        DisplayUnit::Millimetres => "Metric detail drawings",
        DisplayUnit::Centimetres => "Metric room-scale sketches",
        DisplayUnit::Metres => "Metric site and building scale",
        DisplayUnit::Feet => "Imperial architectural/site scale",
        DisplayUnit::Inches => "Imperial detail drawings",
    }
}

fn draw_render_settings_window(
    ctx: &egui::Context,
    state: &mut RenderSettingsWindowState,
    settings_resource: &mut ResMut<RenderSettings>,
    drafting_state: &DraftingWorkspaceState,
) {
    if !state.visible {
        return;
    }

    let mut settings = settings_resource.clone();
    egui::Window::new("Renderer")
        .open(&mut state.visible)
        .default_width(340.0)
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new(
                    "These controls map directly to the renderer state exposed over MCP.",
                )
                .small()
                .color(CHROME_MUTED),
            );
            ui.add_space(8.0);

            ui.collapsing("Tone and Exposure", |ui| {
                let selected = tonemapping_label(settings.tonemapping);
                egui::ComboBox::from_id_salt("renderer_tonemapping")
                    .selected_text(selected)
                    .show_ui(ui, |ui| {
                        for tonemapping in [
                            RenderTonemapping::None,
                            RenderTonemapping::Reinhard,
                            RenderTonemapping::ReinhardLuminance,
                            RenderTonemapping::AcesFitted,
                            RenderTonemapping::AgX,
                            RenderTonemapping::SomewhatBoringDisplayTransform,
                            RenderTonemapping::TonyMcMapface,
                            RenderTonemapping::BlenderFilmic,
                        ] {
                            ui.selectable_value(
                                &mut settings.tonemapping,
                                tonemapping,
                                tonemapping_label(tonemapping),
                            );
                        }
                    });
                ui.add(
                    egui::Slider::new(&mut settings.exposure_ev100, -8.0..=16.0)
                        .text("Exposure (EV100)"),
                );
            });

            ui.collapsing("Ambient Occlusion", |ui| {
                ui.checkbox(&mut settings.ssao_enabled, "Enable SSAO");
                ui.add_enabled_ui(settings.ssao_enabled, |ui| {
                    ui.add(
                        egui::Slider::new(&mut settings.ssao_constant_object_thickness, 0.01..=5.0)
                            .text("Object Thickness"),
                    );
                    egui::ComboBox::from_id_salt("renderer_ssao_quality")
                        .selected_text(ssao_quality_label(settings.ambient_occlusion_quality))
                        .show_ui(ui, |ui| {
                            for (value, label) in
                                [(0, "Low"), (1, "Medium"), (2, "High"), (3, "Ultra")]
                            {
                                ui.selectable_value(
                                    &mut settings.ambient_occlusion_quality,
                                    value,
                                    label,
                                );
                            }
                        });
                });
            });

            ui.collapsing("Bloom", |ui| {
                ui.checkbox(&mut settings.bloom_enabled, "Enable Bloom");
                ui.add_enabled_ui(settings.bloom_enabled, |ui| {
                    ui.add(
                        egui::Slider::new(&mut settings.bloom_intensity, 0.0..=3.0)
                            .text("Intensity"),
                    );
                    ui.add(
                        egui::Slider::new(&mut settings.bloom_low_frequency_boost, 0.0..=1.0)
                            .text("Low Freq Boost"),
                    );
                    ui.add(
                        egui::Slider::new(
                            &mut settings.bloom_low_frequency_boost_curvature,
                            0.0..=1.0,
                        )
                        .text("Boost Curvature"),
                    );
                    ui.add(
                        egui::Slider::new(&mut settings.bloom_high_pass_frequency, 0.0..=4.0)
                            .text("High Pass"),
                    );
                    ui.add(
                        egui::Slider::new(&mut settings.bloom_threshold, 0.0..=4.0)
                            .text("Threshold"),
                    );
                    ui.add(
                        egui::Slider::new(&mut settings.bloom_threshold_softness, 0.0..=1.0)
                            .text("Threshold Softness"),
                    );
                    ui.horizontal(|ui| {
                        ui.label("Anamorphic Scale");
                        ui.add(
                            egui::DragValue::new(&mut settings.bloom_scale[0])
                                .speed(0.05)
                                .range(0.1..=4.0),
                        );
                        ui.add(
                            egui::DragValue::new(&mut settings.bloom_scale[1])
                                .speed(0.05)
                                .range(0.1..=4.0),
                        );
                    });
                });
            });

            ui.collapsing("Reflections", |ui| {
                ui.checkbox(&mut settings.ssr_enabled, "Enable SSR");
                ui.add_enabled_ui(settings.ssr_enabled, |ui| {
                    ui.add(
                        egui::Slider::new(
                            &mut settings.ssr_perceptual_roughness_threshold,
                            0.0..=1.0,
                        )
                        .text("Roughness Threshold"),
                    );
                    ui.add(
                        egui::Slider::new(&mut settings.ssr_thickness, 0.01..=5.0)
                            .text("Thickness"),
                    );
                    ui.add(
                        egui::Slider::new(&mut settings.ssr_linear_steps, 1..=64)
                            .text("Linear Steps"),
                    );
                    ui.add(
                        egui::Slider::new(&mut settings.ssr_linear_march_exponent, 0.1..=4.0)
                            .text("March Exponent"),
                    );
                    ui.add(
                        egui::Slider::new(&mut settings.ssr_bisection_steps, 0..=16)
                            .text("Bisection Steps"),
                    );
                    ui.checkbox(&mut settings.ssr_use_secant, "Use Secant Refinement");
                });
            });

            ui.collapsing("Drawing Views", |ui| {
                let drafting_status = if drafting_state.is_active() {
                    "Floor Plan mode is active (orthographic, black on white)."
                } else {
                    "Floor Plan mode is inactive. Use View > Floor Plan to enter."
                };
                ui.label(
                    egui::RichText::new(drafting_status)
                        .small()
                        .color(CHROME_MUTED),
                );
                ui.add_enabled_ui(!drafting_state.is_active(), |ui| {
                    ui.checkbox(&mut settings.grid_enabled, "Show Grid");
                    if ui
                        .checkbox(&mut settings.xray_enabled, "X-Ray")
                        .changed()
                        && settings.xray_enabled
                    {
                        settings.paper_fill_enabled = false;
                    }
                    ui.checkbox(&mut settings.show_hidden_geometry, "Show Hidden Geometry");
                    ui.add_enabled_ui(settings.xray_enabled, |ui| {
                        ui.add(
                            egui::Slider::new(&mut settings.xray_surface_alpha, 0.05..=0.9)
                                .text("Face Alpha"),
                        );
                    });
                    if ui
                        .checkbox(&mut settings.paper_fill_enabled, "White Paper Fill")
                        .changed()
                        && settings.paper_fill_enabled
                    {
                        settings.xray_enabled = false;
                    }
                    ui.label("Edge Display");
                    let mut edge_mode = settings.edge_display_mode();
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut edge_mode, EdgeDisplayMode::Shaded, "Shaded");
                        ui.radio_value(&mut edge_mode, EdgeDisplayMode::Outline, "Outline");
                        ui.radio_value(&mut edge_mode, EdgeDisplayMode::Wireframe, "Wireframe");
                    });
                    settings.set_edge_display_mode(edge_mode);
                    ui.horizontal(|ui| {
                        ui.label("Background");
                        ui.color_edit_button_rgb(&mut settings.background_rgb);
                    });
                });
                ui.label(
                    egui::RichText::new(
                        "X-Ray swaps scene materials to simple texture-free translucent surfaces. Paper fill swaps scene materials to white unlit surfaces. Outline is depth-tested visible-edge linework; Wireframe shows full linework.",
                    )
                    .small()
                    .color(CHROME_MUTED),
                );
            });

        });
    settings_resource.set_if_neq(settings);
}

fn draw_lighting_window(ctx: &egui::Context, data: &mut ChromeData) {
    if !data.lighting_window_state.visible {
        return;
    }

    let mut lights = data
        .light_query
        .iter()
        .map(|(entity, element_id, node, transform)| {
            (entity, *element_id, node.clone(), *transform)
        })
        .collect::<Vec<_>>();
    lights.sort_by(|left, right| left.2.name.cmp(&right.2.name));
    let selected_entities = data
        .selected_entities
        .iter()
        .collect::<std::collections::HashSet<_>>();

    egui::Window::new("Lights")
        .open(&mut data.lighting_window_state.visible)
        .default_width(380.0)
        .default_height(420.0)
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new("Create and edit scene lights. Changes are undoable.")
                    .small()
                    .color(CHROME_MUTED),
            );
            ui.checkbox(
                &mut data.light_object_visibility.visible,
                "Show light objects in viewport",
            )
            .on_hover_text(
                "Expose light gizmos as selectable scene objects. Hidden by default so selection and framing stay geometry-focused.",
            );
            ui.add_space(8.0);

            ui.collapsing("Ambient", |ui| {
                draw_rgb_triplet(
                    ui,
                    "Ambient Color",
                    &mut data.lighting_settings.ambient_color,
                );
                ui.add(
                    egui::Slider::new(&mut data.lighting_settings.ambient_brightness, 0.0..=200.0)
                        .text("Brightness"),
                );
                ui.checkbox(
                    &mut data.lighting_settings.affects_lightmapped_meshes,
                    "Affect lightmapped meshes",
                );
            });

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("Daylight Rig").clicked() {
                    data.begin_command_groups.write(BeginCommandGroup {
                        label: "Create daylight rig",
                    });
                    for snapshot in create_daylight_rig(&data.element_id_allocator) {
                        data.create_entity_commands.write(CreateEntityCommand {
                            snapshot: snapshot.into(),
                        });
                    }
                    data.end_command_groups.write(EndCommandGroup);
                }
                if ui.button("Add Sun").clicked() {
                    data.create_entity_commands.write(CreateEntityCommand {
                        snapshot: SceneLightSnapshot::default_directional(
                            &data.element_id_allocator,
                            "Directional Light",
                            Vec3::new(10.0, 20.0, 8.0),
                            Vec3::ZERO,
                            [1.0, 0.97, 0.88],
                            8_000.0,
                            true,
                        )
                        .into(),
                    });
                }
                if ui.button("Add Point").clicked() {
                    data.create_entity_commands.write(CreateEntityCommand {
                        snapshot: SceneLightSnapshot::default_point(
                            &data.element_id_allocator,
                            "Point Light",
                            Vec3::new(0.0, 4.0, 0.0),
                        )
                        .into(),
                    });
                }
                if ui.button("Add Spot").clicked() {
                    data.create_entity_commands.write(CreateEntityCommand {
                        snapshot: SceneLightSnapshot::default_spot(
                            &data.element_id_allocator,
                            "Spot Light",
                            Vec3::new(4.0, 5.0, 4.0),
                            Vec3::ZERO,
                        )
                        .into(),
                    });
                }
            });

            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("lights_window_list")
                .show(ui, |ui| {
                    for (entity, element_id, node, transform) in &lights {
                        let selected = selected_entities.contains(entity);
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(egui::RichText::new(&node.name).strong());
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{} | id {}",
                                            node.kind.as_str(),
                                            element_id.0
                                        ))
                                        .small()
                                        .color(CHROME_MUTED),
                                    );
                                });
                                if selected {
                                    ui.label(
                                        egui::RichText::new("Selected").small().color(CHROME_TEXT),
                                    );
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("Delete").clicked() {
                                            data.delete_entities_commands.write(
                                                DeleteEntitiesCommand {
                                                    element_ids: vec![*element_id],
                                                },
                                            );
                                        }
                                        if ui.small_button("Select").clicked() {
                                            replace_selection(
                                                &mut data.commands,
                                                &data.light_query,
                                                &mut data.light_object_visibility,
                                                element_id,
                                            );
                                        }
                                    },
                                );
                            });

                            // Inline editing controls
                            let mut node_edit = node.clone();
                            let mut translation_edit = transform.translation;
                            let mut changed = false;

                            ui.add_space(4.0);
                            changed |= ui.checkbox(&mut node_edit.enabled, "Enabled").changed();

                            egui::ComboBox::from_id_salt(format!("kind_{}", element_id.0))
                                .selected_text(node_edit.kind.as_str())
                                .show_ui(ui, |ui| {
                                    for kind in [
                                        SceneLightKind::Directional,
                                        SceneLightKind::Point,
                                        SceneLightKind::Spot,
                                    ] {
                                        if ui
                                            .selectable_value(
                                                &mut node_edit.kind,
                                                kind,
                                                kind.as_str(),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });

                            let color_before = node_edit.color;
                            draw_rgb_triplet(ui, "Color", &mut node_edit.color);
                            changed |= node_edit.color != color_before;

                            let max_intensity = match node_edit.kind {
                                SceneLightKind::Directional => 50_000.0,
                                _ => 100_000.0,
                            };
                            changed |= ui
                                .add(
                                    egui::Slider::new(
                                        &mut node_edit.intensity,
                                        0.0..=max_intensity,
                                    )
                                    .text("Intensity"),
                                )
                                .changed();

                            ui.horizontal(|ui| {
                                ui.label("Position");
                                changed |= ui
                                    .add(
                                        egui::DragValue::new(&mut translation_edit.x)
                                            .speed(0.1)
                                            .prefix("X: "),
                                    )
                                    .changed();
                                changed |= ui
                                    .add(
                                        egui::DragValue::new(&mut translation_edit.y)
                                            .speed(0.1)
                                            .prefix("Y: "),
                                    )
                                    .changed();
                                changed |= ui
                                    .add(
                                        egui::DragValue::new(&mut translation_edit.z)
                                            .speed(0.1)
                                            .prefix("Z: "),
                                    )
                                    .changed();
                            });

                            let mut rotation_edit = transform.rotation;
                            if matches!(
                                node_edit.kind,
                                SceneLightKind::Directional | SceneLightKind::Spot
                            ) {
                                let (yaw, pitch, _) = transform.rotation.to_euler(EulerRot::YXZ);
                                let mut yaw_deg = yaw.to_degrees();
                                let mut pitch_deg = pitch.to_degrees();
                                let yaw_changed = ui
                                    .add(
                                        egui::Slider::new(&mut yaw_deg, -180.0..=180.0).text("Yaw"),
                                    )
                                    .changed();
                                let pitch_changed = ui
                                    .add(
                                        egui::Slider::new(&mut pitch_deg, -90.0..=90.0)
                                            .text("Pitch"),
                                    )
                                    .changed();
                                if yaw_changed || pitch_changed {
                                    rotation_edit = Quat::from_euler(
                                        EulerRot::YXZ,
                                        yaw_deg.to_radians(),
                                        pitch_deg.to_radians(),
                                        0.0,
                                    );
                                    changed = true;
                                }
                            }

                            changed |= ui
                                .checkbox(&mut node_edit.shadows_enabled, "Shadows")
                                .changed();

                            if matches!(
                                node_edit.kind,
                                SceneLightKind::Point | SceneLightKind::Spot
                            ) {
                                changed |= ui
                                    .add(
                                        egui::Slider::new(&mut node_edit.range, 0.01..=100.0)
                                            .text("Range"),
                                    )
                                    .changed();
                            }

                            if matches!(node_edit.kind, SceneLightKind::Spot) {
                                changed |= ui
                                    .add(
                                        egui::Slider::new(
                                            &mut node_edit.inner_angle_deg,
                                            0.1..=89.0,
                                        )
                                        .text("Inner Angle"),
                                    )
                                    .changed();
                                node_edit.outer_angle_deg =
                                    node_edit.outer_angle_deg.max(node_edit.inner_angle_deg);
                                changed |= ui
                                    .add(
                                        egui::Slider::new(
                                            &mut node_edit.outer_angle_deg,
                                            node_edit.inner_angle_deg..=89.0,
                                        )
                                        .text("Outer Angle"),
                                    )
                                    .changed();
                            }

                            if changed {
                                let before = SceneLightSnapshot {
                                    element_id: *element_id,
                                    node: node.clone(),
                                    translation: transform.translation,
                                    rotation: transform.rotation,
                                };
                                let after = SceneLightSnapshot {
                                    element_id: *element_id,
                                    node: node_edit,
                                    translation: translation_edit,
                                    rotation: rotation_edit,
                                };
                                data.apply_entity_changes.write(ApplyEntityChangesCommand {
                                    label: "Edit light",
                                    before: vec![before.into()],
                                    after: vec![after.into()],
                                });
                            }
                        });
                        ui.add_space(6.0);
                    }
                    if lights.is_empty() {
                        ui.label(
                            egui::RichText::new(
                                "No authored lights yet. Add one here or restore the daylight rig.",
                            )
                            .italics()
                            .color(CHROME_MUTED),
                        );
                    }
                });
        });
}

fn draw_rgb_triplet(ui: &mut egui::Ui, label: &str, value: &mut [f32; 3]) {
    ui.horizontal(|ui| {
        ui.label(label);
        for channel in value.iter_mut() {
            ui.add(egui::DragValue::new(channel).speed(0.01).range(0.0..=4.0));
        }
    });
}

fn replace_selection(
    commands: &mut Commands,
    light_query: &Query<(Entity, &ElementId, &SceneLightNode, &Transform)>,
    light_object_visibility: &mut SceneLightObjectVisibility,
    target: &ElementId,
) {
    light_object_visibility.visible = true;
    for (entity, _, _, _) in light_query.iter() {
        commands.entity(entity).remove::<Selected>();
    }
    if let Some((entity, _, _, _)) = light_query
        .iter()
        .find(|(_, element_id, _, _)| **element_id == *target)
    {
        commands.entity(entity).insert(Selected);
    }
}

fn tonemapping_label(tonemapping: RenderTonemapping) -> &'static str {
    match tonemapping {
        RenderTonemapping::None => "None",
        RenderTonemapping::Reinhard => "Reinhard",
        RenderTonemapping::ReinhardLuminance => "Reinhard Luminance",
        RenderTonemapping::AcesFitted => "ACES Fitted",
        RenderTonemapping::AgX => "AgX",
        RenderTonemapping::SomewhatBoringDisplayTransform => "Somewhat Boring",
        RenderTonemapping::TonyMcMapface => "TonyMcMapface",
        RenderTonemapping::BlenderFilmic => "Blender Filmic",
    }
}

fn ssao_quality_label(value: u8) -> &'static str {
    match value {
        0 => "Low",
        1 => "Medium",
        3 => "Ultra",
        _ => "High",
    }
}

fn draw_toolbar_grip(ui: &mut egui::Ui, dock: ToolbarDock) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(TOOLBAR_GRIP_SIZE, TOOLBAR_GRIP_SIZE),
        egui::Sense::click_and_drag(),
    );
    if response.contains_pointer() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        let tip = if dock == ToolbarDock::Floating {
            "Drag to dock \u{2022} Double-click to minimize"
        } else {
            "Drag toolbar to another edge"
        };
        egui::Tooltip::always_open(
            ui.ctx().clone(),
            response.layer_id,
            response.id.with("tip"),
            egui::PopupAnchor::Pointer,
        )
        .gap(12.0)
        .show(|ui| {
            ui.label(tip);
        });
    }

    let painter = ui.painter();
    let dot_color = if response.dragged() || response.contains_pointer() {
        CHROME_TEXT
    } else {
        CHROME_MUTED
    };
    let offsets: &[[egui::Vec2; 3]; 2] = if matches!(
        dock,
        ToolbarDock::Top | ToolbarDock::Bottom | ToolbarDock::Floating
    ) {
        &[
            [
                egui::vec2(5.0, 5.0),
                egui::vec2(5.0, 9.0),
                egui::vec2(5.0, 13.0),
            ],
            [
                egui::vec2(10.0, 5.0),
                egui::vec2(10.0, 9.0),
                egui::vec2(10.0, 13.0),
            ],
        ]
    } else {
        &[
            [
                egui::vec2(5.0, 5.0),
                egui::vec2(9.0, 5.0),
                egui::vec2(13.0, 5.0),
            ],
            [
                egui::vec2(5.0, 10.0),
                egui::vec2(9.0, 10.0),
                egui::vec2(13.0, 10.0),
            ],
        ]
    };

    for group in offsets {
        for offset in group {
            let dot_rect = egui::Rect::from_center_size(
                rect.min + *offset,
                egui::vec2(TOOLBAR_GRIP_DOT_SIZE, TOOLBAR_GRIP_DOT_SIZE),
            );
            painter.rect_filled(dot_rect, 1.0, dot_color);
        }
    }

    response
}

/// Returns toolbars for `dock` grouped into rows.
///
/// The outer `Vec` is indexed by row (row 0 first). Each inner `Vec` is the
/// list of toolbar descriptors within that row, sorted by `order`.
fn toolbars_by_row<'a>(
    registry: &'a ToolbarRegistry,
    layout_state: &'a ToolbarLayoutState,
    dock: ToolbarDock,
) -> Vec<Vec<&'a ToolbarDescriptor>> {
    // Collect (row, order, descriptor) for all visible toolbars in this dock.
    let mut entries: Vec<(u32, u32, &'a ToolbarDescriptor)> = registry
        .toolbars()
        .filter_map(|descriptor| {
            let entry = layout_state.entries.get(&descriptor.id)?;
            if !entry.visible || entry.dock != dock {
                return None;
            }
            Some((entry.row, entry.order, descriptor))
        })
        .collect();

    if entries.is_empty() {
        return Vec::new();
    }

    // Sort by row then order then label for stable ordering.
    entries.sort_by_key(|(row, order, descriptor)| (*row, *order, descriptor.label.clone()));

    // Determine the max row index so we can build a dense Vec.
    let max_row = entries.iter().map(|(row, _, _)| *row).max().unwrap_or(0);
    let mut rows: Vec<Vec<&'a ToolbarDescriptor>> = (0..=max_row).map(|_| Vec::new()).collect();

    for (row, _, descriptor) in entries {
        rows[row as usize].push(descriptor);
    }

    // Drop empty rows that may have been created in the middle of a sparse range.
    rows.retain(|row| !row.is_empty());
    rows
}

fn toolbar_image<'a>(
    contexts: &'a mut EguiContexts,
    icon_registry: &IconRegistry,
    descriptor: &CommandDescriptor,
) -> Option<egui::Image<'a>> {
    let handle = descriptor
        .icon
        .as_deref()
        .and_then(|icon_id| icon_registry.get(icon_id))?;
    let texture_id = contexts
        .image_id(&handle)
        .unwrap_or_else(|| contexts.add_image(bevy_egui::EguiTextureHandle::Weak(handle.id())));
    Some(egui::Image::new((
        texture_id,
        egui::vec2(TOOLBAR_ICON_SIZE, TOOLBAR_ICON_SIZE),
    )))
}

fn toolbar_button_fallback_text(descriptor: &CommandDescriptor) -> String {
    descriptor
        .label
        .chars()
        .next()
        .map(|character| character.to_ascii_uppercase().to_string())
        .unwrap_or_else(|| "?".to_string())
}

/// Resolve the displayed shortcut from the same command descriptor used by
/// keyboard dispatch. Keeping it separate from the label lets the painter
/// align every hint to the shared right-hand column.
fn command_shortcut_for_platform(registry: &CommandRegistry, id: &str) -> Option<String> {
    registry
        .get(id)
        .and_then(|descriptor| descriptor.default_shortcut.as_deref())
        .map(format_shortcut_for_platform)
}

fn command_tooltip_text(descriptor: &CommandDescriptor) -> String {
    let mut lines = vec![descriptor.label.clone()];
    if let Some(shortcut) = &descriptor.default_shortcut {
        lines.push(format!(
            "Shortcut: {}",
            format_shortcut_for_platform(shortcut)
        ));
    }
    if let Some(hint) = &descriptor.hint {
        lines.push(hint.clone());
    }
    lines.join("\n")
}

fn dock_target_for_position(ctx: &egui::Context, position: egui::Pos2) -> Option<ToolbarDock> {
    let screen = ctx.viewport_rect();
    [
        (
            ToolbarDock::Top,
            position.y - screen.top(),
            position.y <= screen.top() + DOCK_TARGET_SIZE,
        ),
        (
            ToolbarDock::Bottom,
            screen.bottom() - position.y,
            position.y >= screen.bottom() - DOCK_TARGET_SIZE,
        ),
        (
            ToolbarDock::Left,
            position.x - screen.left(),
            position.x <= screen.left() + DOCK_TARGET_SIZE,
        ),
        (
            ToolbarDock::Right,
            screen.right() - position.x,
            position.x >= screen.right() - DOCK_TARGET_SIZE,
        ),
    ]
    .into_iter()
    .filter(|(_, _, inside)| *inside)
    .min_by(|(_, left_distance, _), (_, right_distance, _)| left_distance.total_cmp(right_distance))
    .map(|(dock, _, _)| dock)
}

/// Computes the precise insertion target for a toolbar being dragged.
///
/// Returns `None` when the cursor is not within any dock's hot zone.
fn compute_insertion_target(
    ctx: &egui::Context,
    cursor: egui::Pos2,
    dragging_id: &str,
    drag_state: &ToolbarDragState,
    layout_state: &ToolbarLayoutState,
    registry: &ToolbarRegistry,
) -> Option<InsertionTarget> {
    // Determine the target dock.
    //
    // Naive edge-proximity (dock_target_for_position) fails in the top-left / top-right
    // corners: the cursor can be within DOCK_TARGET_SIZE of both the Top and Left edges,
    // and Left "wins" because X < Y at those positions — even though the user is clearly
    // hovering within the Top toolbar row (same Y band).
    //
    // Fix: first check whether the cursor falls inside any existing dock's "full-span
    // strip" (the union of that dock's toolbar rects extended to the full screen width or
    // height). Toolbar bands are narrow and specific, so containment is an unambiguous
    // signal of intent. Only fall back to edge proximity when no band matches (e.g. the
    // cursor is in empty space between the toolbar and the screen edge, or the dock is
    // empty).
    let screen = ctx.viewport_rect();
    let dock = {
        // Check docks in priority order (Top/Bottom before Left/Right so horizontal bands
        // win over vertical bands in corner overlap situations).
        let band_dock = [
            ToolbarDock::Top,
            ToolbarDock::Bottom,
            ToolbarDock::Left,
            ToolbarDock::Right,
        ]
        .into_iter()
        .find_map(|candidate| {
            let horiz = matches!(candidate, ToolbarDock::Top | ToolbarDock::Bottom);
            // Union of all non-dragged toolbar rects in this dock.
            let band: egui::Rect = drag_state
                .toolbar_rects
                .iter()
                .filter_map(|(id, rect)| {
                    if id.as_str() == dragging_id {
                        return None;
                    }
                    layout_state
                        .entries
                        .get(id)
                        .filter(|e| e.dock == candidate && e.visible)
                        .map(|_| *rect)
                })
                .reduce(|a, b| a.union(b))?;

            // Extend the band to the full screen width (horizontal) or height (vertical).
            // This covers the "before first toolbar" prepend region where the cursor is
            // outside the toolbar rects but in the same perpendicular slice.
            let extended = if horiz {
                egui::Rect::from_min_max(
                    egui::pos2(screen.min.x, band.min.y),
                    egui::pos2(screen.max.x, band.max.y),
                )
            } else {
                egui::Rect::from_min_max(
                    egui::pos2(band.min.x, screen.min.y),
                    egui::pos2(band.max.x, screen.max.y),
                )
            };

            if extended.contains(cursor) {
                Some(candidate)
            } else {
                None
            }
        });

        band_dock.or_else(|| dock_target_for_position(ctx, cursor))?
    };
    let horizontal = matches!(dock, ToolbarDock::Top | ToolbarDock::Bottom);

    // Collect all visible toolbar entries in this dock excluding the dragged one.
    // Each entry: (row, order, toolbar_id, rect_option).
    let mut entries: Vec<(u32, u32, String, Option<egui::Rect>)> = registry
        .toolbars()
        .filter_map(|desc| {
            if desc.id == dragging_id {
                return None;
            }
            let entry = layout_state.entries.get(&desc.id)?;
            if !entry.visible || entry.dock != dock {
                return None;
            }
            let rect = drag_state.toolbar_rects.get(&desc.id).copied();
            Some((entry.row, entry.order, desc.id.clone(), rect))
        })
        .collect();

    entries.sort_by_key(|(row, order, _, _)| (*row, *order));

    // Group by row index. Compute the band rect (union of all rects in row).
    // rows: Vec<(row_idx, Vec<(order, id, rect_option)>)>
    type ToolbarRowEntry = (u32, String, Option<egui::Rect>);
    type ToolbarRows = Vec<(u32, Vec<ToolbarRowEntry>)>;
    let mut rows: ToolbarRows = {
        let mut map: std::collections::BTreeMap<u32, Vec<ToolbarRowEntry>> =
            std::collections::BTreeMap::new();
        for (row, order, id, rect) in entries {
            map.entry(row).or_default().push((order, id, rect));
        }
        map.into_iter().collect()
    };
    // Sort toolbars within each row by order.
    for (_, row_items) in &mut rows {
        row_items.sort_by_key(|(order, _, _)| *order);
    }

    // Helper: union rect from a row's toolbar rects.
    let band_rect = |row_items: &[(u32, String, Option<egui::Rect>)]| -> Option<egui::Rect> {
        row_items
            .iter()
            .filter_map(|(_, _, r)| *r)
            .reduce(|acc, r| acc.union(r))
    };

    // Compute per-row band rects and the perpendicular coordinate of their midpoint.
    // For horizontal docks: perp = y (top-to-bottom). For vertical: perp = x.
    let perp_coord = |rect: egui::Rect| -> f32 {
        if horizontal {
            rect.center().y
        } else {
            rect.center().x
        }
    };
    let perp_cursor = if horizontal { cursor.y } else { cursor.x };

    // Find which row band the cursor falls into, or the gap between two bands.
    //
    // Strategy:
    // 1. For each existing row with a known rect, test if `perp_cursor` is inside.
    // 2. If it is, use that row.
    // 3. If it falls between two bands, propose a new row between them.
    // 4. If it's before the first band, propose row 0 (shifting existing rows down).
    // 5. If the dock is empty, use row 0.

    if rows.is_empty() {
        // Dock has no other toolbars: row 0, new row (only item), prepend.
        return Some(InsertionTarget {
            dock,
            row: 0,
            new_row: false, // nothing to shift
            insert_after: None,
        });
    }

    // Build a list of (row_idx, band_rect) for rows that have a known rect.
    let banded: Vec<(u32, egui::Rect)> = rows
        .iter()
        .filter_map(|(row_idx, items)| band_rect(items).map(|r| (*row_idx, r)))
        .collect();

    // Determine which row (or gap) the cursor is in.
    let (target_row_idx, is_new_row) = if banded.is_empty() {
        // No rects yet (first frame of a new drag) — fall back to first existing row.
        (rows[0].0, false)
    } else {
        // Check if cursor is inside any band.
        let hit_band = banded.iter().find(|(_, r)| {
            if horizontal {
                cursor.y >= r.min.y && cursor.y <= r.max.y
            } else {
                cursor.x >= r.min.x && cursor.x <= r.max.x
            }
        });

        if let Some((row_idx, _)) = hit_band {
            (*row_idx, false)
        } else {
            // Find the gap. Sort banded by perp midpoint.
            let mut sorted_bands = banded.clone();
            sorted_bands.sort_by(|(_, a), (_, b)| perp_coord(*a).total_cmp(&perp_coord(*b)));

            if perp_cursor < perp_coord(sorted_bands[0].1) {
                // Before the first band: insert new row before it.
                (sorted_bands[0].0, true)
            } else if perp_cursor > perp_coord(*sorted_bands.last().map(|(_, r)| r).unwrap()) {
                // After the last band: append new row after the last existing row.
                let last_row = rows.iter().map(|(r, _)| *r).max().unwrap_or(0);
                (last_row + 1, false) // not shifting — just a new row after the end
            } else {
                // Between two bands: find the gap.
                let gap_pos = sorted_bands
                    .windows(2)
                    .position(|pair| {
                        perp_cursor > perp_coord(pair[0].1) && perp_cursor < perp_coord(pair[1].1)
                    })
                    .unwrap_or(0);
                // Insert new row between pair[gap_pos] and pair[gap_pos+1].
                // The new row index = pair[gap_pos+1].row, shifting that row down.
                (sorted_bands[gap_pos + 1].0, true)
            }
        }
    };

    // Now find the insertion point within the target row.
    let row_items: &[(u32, String, Option<egui::Rect>)] = rows
        .iter()
        .find(|(r, _)| *r == target_row_idx)
        .map(|(_, items)| items.as_slice())
        .unwrap_or(&[]);

    let insert_after = if row_items.is_empty() {
        None
    } else if horizontal {
        // Find the first toolbar whose rect midpoint x is to the right of cursor.
        let insert_before_id = row_items
            .iter()
            .find(|(_, _, rect)| rect.map(|r| cursor.x < r.center().x).unwrap_or(false));
        match insert_before_id {
            None => {
                // Cursor is past all midpoints: append after the last toolbar.
                row_items.last().map(|(_, id, _)| id.clone())
            }
            Some((_, id, _)) => {
                // Insert before this toolbar = insert after the one before it.
                let pos = row_items.iter().position(|(_, i, _)| i == id).unwrap_or(0);
                if pos == 0 {
                    None // prepend
                } else {
                    row_items.get(pos - 1).map(|(_, id, _)| id.clone())
                }
            }
        }
    } else {
        // Vertical: same logic but with y.
        let insert_before_id = row_items
            .iter()
            .find(|(_, _, rect)| rect.map(|r| cursor.y < r.center().y).unwrap_or(false));
        match insert_before_id {
            None => row_items.last().map(|(_, id, _)| id.clone()),
            Some((_, id, _)) => {
                let pos = row_items.iter().position(|(_, i, _)| i == id).unwrap_or(0);
                if pos == 0 {
                    None
                } else {
                    row_items.get(pos - 1).map(|(_, id, _)| id.clone())
                }
            }
        }
    };

    Some(InsertionTarget {
        dock,
        row: target_row_idx,
        new_row: is_new_row,
        insert_after,
    })
}

/// Draws the landing slot indicator for cases that `draw_toolbar_row` cannot
/// handle inline:
/// - Inserting into a new row (between existing rows) — slot painted over the gap
/// - Dropping onto an empty dock — slot painted at the dock edge
///
/// For normal within-row insertions the slot is already rendered by
/// `draw_toolbar_row` using `draw_landing_slot`; this function is a no-op.
fn draw_dock_targets(
    ctx: &egui::Context,
    drag_state: &ToolbarDragState,
    toolbar_registry: &ToolbarRegistry,
    layout_state: &ToolbarLayoutState,
) {
    let Some(active_drag) = drag_state.active.as_ref() else {
        return;
    };
    let Some(target) = active_drag.target.as_ref() else {
        return;
    };

    let horizontal = matches!(target.dock, ToolbarDock::Top | ToolbarDock::Bottom);

    // Ghost/slot size based on the dragged toolbar.
    let Some(desc) = toolbar_registry
        .toolbars()
        .find(|d| d.id == active_drag.toolbar_id)
    else {
        return;
    };
    let size = toolbar_content_size(desc, horizontal);

    // Check whether the target dock has other visible toolbars.
    // If it does and this is not a new-row drop, draw_toolbar_row already shows
    // the slot inline — nothing to do here.
    let dock_has_others = toolbar_registry.toolbars().any(|d| {
        d.id != active_drag.toolbar_id
            && layout_state
                .entries
                .get(&d.id)
                .map(|e| e.visible && e.dock == target.dock)
                .unwrap_or(false)
    });
    if dock_has_others && !target.new_row {
        return;
    }

    let screen = ctx.viewport_rect();
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("toolbar_dock_slot"),
    ));

    // Position the slot.
    let slot_rect = if target.new_row {
        // Find the screen rect of the row being shifted (target.row).
        let shifted_band: Option<egui::Rect> = toolbar_registry
            .toolbars()
            .filter_map(|d| {
                if d.id == active_drag.toolbar_id {
                    return None;
                }
                let entry = layout_state.entries.get(&d.id)?;
                if entry.visible && entry.dock == target.dock && entry.row == target.row {
                    drag_state.toolbar_rects.get(&d.id).copied()
                } else {
                    None
                }
            })
            .reduce(|a, b| a.union(b));

        if horizontal {
            let y = shifted_band
                .map(|r| r.min.y - 4.0)
                .unwrap_or(screen.min.y + 4.0);
            egui::Rect::from_min_size(egui::pos2(screen.min.x + 8.0, y - size.y), size)
        } else {
            let x = shifted_band
                .map(|r| r.min.x - 4.0)
                .unwrap_or(screen.min.x + 4.0);
            egui::Rect::from_min_size(egui::pos2(x - size.x, screen.min.y + 8.0), size)
        }
    } else {
        // Empty dock: anchor the slot at the dock edge.
        if horizontal {
            let y = match target.dock {
                ToolbarDock::Top => screen.min.y + 4.0,
                _ => screen.max.y - size.y - 4.0,
            };
            egui::Rect::from_min_size(egui::pos2(screen.min.x + 8.0, y), size)
        } else {
            let x = match target.dock {
                ToolbarDock::Left => screen.min.x + 4.0,
                _ => screen.max.x - size.x - 4.0,
            };
            egui::Rect::from_min_size(egui::pos2(x, screen.min.y + 8.0), size)
        }
    };

    // Draw with the same style as draw_landing_slot.
    painter.rect_filled(
        slot_rect,
        egui::CornerRadius::same(4),
        CHROME_ACCENT.gamma_multiply(0.12),
    );
    let r = slot_rect.shrink(1.0);
    let s = egui::Stroke::new(2.0, CHROME_ACCENT);
    painter.line_segment([r.left_top(), r.right_top()], s);
    painter.line_segment([r.right_top(), r.right_bottom()], s);
    painter.line_segment([r.right_bottom(), r.left_bottom()], s);
    painter.line_segment([r.left_bottom(), r.left_top()], s);
}

fn draw_drag_ghost(
    ctx: &egui::Context,
    drag_state: &ToolbarDragState,
    toolbar_registry: &ToolbarRegistry,
) {
    let Some(active_drag) = drag_state.active.as_ref() else {
        return;
    };
    let Some(cursor_pos) = ctx.pointer_hover_pos() else {
        return;
    };
    let Some(descriptor) = toolbar_registry
        .toolbars()
        .find(|d| d.id == active_drag.toolbar_id)
    else {
        return;
    };

    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);

    // Ghost orientation follows the hovered dock zone; falls back to the
    // toolbar's current dock so it stays in its native orientation mid-air.
    // Floating toolbars default to horizontal.
    let display_dock = active_drag
        .target
        .as_ref()
        .map(|t| t.dock)
        .unwrap_or(active_drag.original_dock);
    let horizontal = matches!(
        display_dock,
        ToolbarDock::Top | ToolbarDock::Bottom | ToolbarDock::Floating
    );

    egui::Area::new(egui::Id::new("toolbar_drag_ghost"))
        .order(egui::Order::Tooltip)
        .fixed_pos(cursor_pos + egui::vec2(12.0, 12.0))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(CHROME_BG)
                .stroke(egui::Stroke::new(2.0, CHROME_ACCENT))
                .corner_radius(egui::CornerRadius::same(4))
                .inner_margin(egui::Margin::same(4))
                .show(ui, |ui| {
                    // The grip dot offsets match draw_toolbar_grip: two columns of
                    // three dots for horizontal toolbars, two rows of three for vertical.
                    let dot_offsets: [[egui::Vec2; 3]; 2] = if horizontal {
                        [
                            [
                                egui::vec2(5.0, 5.0),
                                egui::vec2(5.0, 9.0),
                                egui::vec2(5.0, 13.0),
                            ],
                            [
                                egui::vec2(10.0, 5.0),
                                egui::vec2(10.0, 9.0),
                                egui::vec2(10.0, 13.0),
                            ],
                        ]
                    } else {
                        [
                            [
                                egui::vec2(5.0, 5.0),
                                egui::vec2(9.0, 5.0),
                                egui::vec2(13.0, 5.0),
                            ],
                            [
                                egui::vec2(5.0, 10.0),
                                egui::vec2(9.0, 10.0),
                                egui::vec2(13.0, 10.0),
                            ],
                        ]
                    };

                    let paint_grip = |ui: &mut egui::Ui| {
                        let (grip_rect, _) = ui.allocate_exact_size(
                            egui::vec2(TOOLBAR_GRIP_SIZE, TOOLBAR_GRIP_SIZE),
                            egui::Sense::hover(),
                        );
                        let painter = ui.painter();
                        for group in &dot_offsets {
                            for offset in group {
                                painter.rect_filled(
                                    egui::Rect::from_center_size(
                                        grip_rect.min + *offset,
                                        egui::vec2(TOOLBAR_GRIP_DOT_SIZE, TOOLBAR_GRIP_DOT_SIZE),
                                    ),
                                    1.0,
                                    CHROME_MUTED,
                                );
                            }
                        }
                    };

                    let paint_buttons = |ui: &mut egui::Ui, count: usize| {
                        for _ in 0..count {
                            let (rect, _) = ui.allocate_exact_size(
                                egui::vec2(TOOLBAR_BUTTON_SIZE, TOOLBAR_BUTTON_SIZE),
                                egui::Sense::hover(),
                            );
                            ui.painter().rect_filled(
                                rect.shrink(4.0),
                                egui::CornerRadius::same(3),
                                CHROME_HOVER,
                            );
                        }
                    };

                    if descriptor.id == CAMERA_TOOLBAR_ID {
                        let (rect, _) = ui.allocate_exact_size(
                            camera_toolbar_content_size(horizontal),
                            egui::Sense::hover(),
                        );
                        let painter = ui.painter();
                        let grip_rect = egui::Rect::from_min_size(
                            rect.min,
                            egui::vec2(TOOLBAR_GRIP_SIZE, TOOLBAR_GRIP_SIZE),
                        );
                        for group in &dot_offsets {
                            for offset in group {
                                painter.rect_filled(
                                    egui::Rect::from_center_size(
                                        grip_rect.min + *offset,
                                        egui::vec2(TOOLBAR_GRIP_DOT_SIZE, TOOLBAR_GRIP_DOT_SIZE),
                                    ),
                                    1.0,
                                    CHROME_MUTED,
                                );
                            }
                        }
                        if horizontal {
                            let button_x = grip_rect.max.x + 12.0;
                            for index in 0..6 {
                                let x = button_x + index as f32 * (TOOLBAR_BUTTON_SIZE * 0.9);
                                let y = rect.center().y - TOOLBAR_BUTTON_SIZE * 0.5 + 1.0;
                                let button = egui::Rect::from_min_size(
                                    egui::pos2(x, y),
                                    egui::vec2(
                                        TOOLBAR_BUTTON_SIZE - 4.0,
                                        TOOLBAR_BUTTON_SIZE - 4.0,
                                    ),
                                );
                                painter.rect_filled(
                                    button,
                                    egui::CornerRadius::same(3),
                                    CHROME_HOVER,
                                );
                            }
                            let slider = egui::Rect::from_min_size(
                                egui::pos2(
                                    rect.max.x - CAMERA_LENS_SLIDER_WIDTH - 16.0,
                                    rect.center().y - 4.0,
                                ),
                                egui::vec2(CAMERA_LENS_SLIDER_WIDTH, 8.0),
                            );
                            painter.rect_filled(slider, egui::CornerRadius::same(4), CHROME_HOVER);
                        } else {
                            let x = rect.center().x - (TOOLBAR_BUTTON_SIZE - 4.0) * 0.5;
                            for index in 0..6 {
                                let y = grip_rect.max.y
                                    + 8.0
                                    + index as f32 * (TOOLBAR_BUTTON_SIZE * 0.85);
                                let button = egui::Rect::from_min_size(
                                    egui::pos2(x, y),
                                    egui::vec2(
                                        TOOLBAR_BUTTON_SIZE - 4.0,
                                        TOOLBAR_BUTTON_SIZE - 4.0,
                                    ),
                                );
                                painter.rect_filled(
                                    button,
                                    egui::CornerRadius::same(3),
                                    CHROME_HOVER,
                                );
                            }
                            let slider = egui::Rect::from_min_size(
                                egui::pos2(
                                    rect.center().x - 4.0,
                                    rect.max.y - CAMERA_VERTICAL_SLIDER_HEIGHT - 12.0,
                                ),
                                egui::vec2(8.0, CAMERA_VERTICAL_SLIDER_HEIGHT),
                            );
                            painter.rect_filled(slider, egui::CornerRadius::same(4), CHROME_HOVER);
                        }
                    } else if horizontal {
                        let button_count: usize = descriptor
                            .sections
                            .iter()
                            .map(|section| section.command_ids.len())
                            .sum();
                        ui.horizontal(|ui| {
                            paint_grip(ui);
                            paint_buttons(ui, button_count.min(12));
                        });
                    } else {
                        let button_count: usize = descriptor
                            .sections
                            .iter()
                            .map(|section| section.command_ids.len())
                            .sum();
                        ui.vertical(|ui| {
                            paint_grip(ui);
                            paint_buttons(ui, button_count.min(8));
                        });
                    }
                });
        });
}

fn complete_toolbar_drag(
    ctx: &egui::Context,
    drag_state: &mut ToolbarDragState,
    toolbar_layout_state: &mut ToolbarLayoutState,
    floating_states: &mut FloatingToolbarStates,
    doc_props: &mut DocumentProperties,
) {
    let Some(active_drag) = drag_state.active.as_ref() else {
        return;
    };
    if ctx.input(|input| input.pointer.primary_down()) {
        return;
    }

    let toolbar_id = active_drag.toolbar_id.clone();
    let target = active_drag.target.clone();
    drag_state.active = None;

    let Some(target) = target else {
        // No dock target — tear off into a floating window.
        if let Some(cursor) = ctx.pointer_hover_pos() {
            apply_toolbar_float(
                toolbar_layout_state,
                floating_states,
                doc_props,
                &toolbar_id,
                [cursor.x, cursor.y],
            );
        }
        return;
    };
    // Apply even when dock is unchanged — handles same-row reordering.
    redock_toolbar(
        toolbar_layout_state,
        floating_states,
        doc_props,
        &toolbar_id,
        RedockTarget {
            dock: target.dock,
            target_row: target.row,
            new_row: target.new_row,
            insert_after: target.insert_after.as_deref(),
        },
    );
}

fn apply_chrome_visuals(ctx: &egui::Context) {
    // Append a bundled fallback, preserving fonts installed by other capabilities.
    // add_font is idempotent by name and applies at the start of the next pass.
    ctx.add_font(egui::epaint::text::FontInsert::new(
        "talos-chrome-symbols",
        egui::FontData::from_static(include_bytes!("../../assets/fonts/TalosChromeSymbols.ttf")),
        vec![
            egui::epaint::text::InsertFontFamily {
                family: egui::FontFamily::Proportional,
                priority: egui::epaint::text::FontPriority::Lowest,
            },
            egui::epaint::text::InsertFontFamily {
                family: egui::FontFamily::Monospace,
                priority: egui::epaint::text::FontPriority::Lowest,
            },
        ],
    ));
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = CHROME_BG;
    visuals.panel_fill = CHROME_BG;
    visuals.extreme_bg_color = egui::Color32::from_rgb(52, 61, 76);
    visuals.widgets.noninteractive.fg_stroke.color = CHROME_TEXT;
    visuals.widgets.inactive.bg_fill = CHROME_BG;
    visuals.widgets.inactive.weak_bg_fill = egui::Color32::from_rgb(68, 80, 100);
    visuals.widgets.inactive.fg_stroke.color = CHROME_TEXT;
    visuals.widgets.hovered.bg_fill = CHROME_HOVER;
    visuals.widgets.hovered.weak_bg_fill = CHROME_HOVER;
    visuals.widgets.hovered.fg_stroke.color = CHROME_TEXT;
    visuals.widgets.active.bg_fill = CHROME_ACCENT;
    visuals.widgets.active.weak_bg_fill = CHROME_ACCENT;
    visuals.widgets.active.fg_stroke.color = CHROME_TEXT;
    visuals.widgets.open.bg_fill = CHROME_ACCENT;
    visuals.widgets.open.weak_bg_fill = CHROME_ACCENT;
    visuals.override_text_color = Some(CHROME_TEXT);
    visuals.selection.bg_fill = CHROME_ACCENT;
    visuals.selection.stroke.color = CHROME_TEXT;
    visuals.widgets.noninteractive.bg_stroke.color = egui::Color32::from_rgb(55, 64, 78);
    visuals.window_stroke.color = egui::Color32::from_rgb(55, 64, 78);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.global_style()).clone();
    if let Some(button_font) = style.text_styles.get(&egui::TextStyle::Button).cloned() {
        style
            .text_styles
            .insert(egui::TextStyle::Heading, button_font);
    }
    ctx.set_global_style(style);
}

#[cfg(test)]
mod tests {
    use super::{MenuSubmenuSpec, CREATE_MENU_GROUPS, VIEW_MENU_GROUPS};

    #[test]
    fn guide_inspector_keeps_direction_unitless_and_lengths_in_document_units() {
        use super::*;
        use crate::authored_entity::{PropertyValue, PropertyValueKind};
        use crate::plugins::units::DisplayUnit;
        let direction = PropertyValue::Vec3(Vec3::new(0.0, -0.2, 0.98));
        for display_unit in [DisplayUnit::Millimetres, DisplayUnit::Metres] {
            let doc = DocumentProperties {
                display_unit,
                ..default()
            };
            let display = format_panel_property_value(&direction, "direction", &doc);
            let buffer = edit_buffer_for_property_value(&direction, "direction", &doc);
            assert_eq!(display, "0.0000, -0.2000, 0.9800");
            assert_eq!(buffer, display);
            assert_eq!(
                parse_panel_property_value("direction", PropertyValueKind::Vec3, &buffer, &doc)
                    .unwrap(),
                direction
            );
        }
        let doc = DocumentProperties::default();
        assert_eq!(
            format_panel_property_value(
                &PropertyValue::Vec3(Vec3::new(13.0, 0.0, -8.0)),
                "anchor",
                &doc
            ),
            "(13000, 0, -8000) mm"
        );
        assert_eq!(
            parse_panel_property_value("anchor", PropertyValueKind::Vec3, "13000, 0, -8000", &doc)
                .unwrap(),
            PropertyValue::Vec3(Vec3::new(13.0, 0.0, -8.0))
        );
        assert_eq!(
            parse_panel_property_value("length", PropertyValueKind::Scalar, "5000", &doc).unwrap(),
            PropertyValue::Scalar(5.0)
        );
        assert_eq!(
            format_panel_property_value(&PropertyValue::Scalar(5.0), "length", &doc),
            "5000mm"
        );
    }

    #[test]
    fn renderer_window_does_not_invalidate_settings_without_an_edit() {
        use super::*;
        #[derive(Resource, Default)]
        struct Changes(Vec<bool>);
        let mut app = App::new();
        app.init_resource::<RenderSettings>()
            .init_resource::<RenderSettingsWindowState>()
            .init_resource::<DraftingWorkspaceState>()
            .init_resource::<Changes>()
            .add_systems(
                Update,
                (
                    |mut settings: ResMut<RenderSettings>,
                     mut state: ResMut<RenderSettingsWindowState>,
                     drafting: Res<DraftingWorkspaceState>,
                     ctx: Local<egui::Context>| {
                        ctx.begin_pass(egui::RawInput::default());
                        draw_render_settings_window(&ctx, &mut state, &mut settings, &drafting);
                        ctx.end_pass().drop_without_applying_deltas();
                    },
                    |settings: Res<RenderSettings>, mut changes: ResMut<Changes>| {
                        changes.0.push(settings.is_changed())
                    },
                )
                    .chain(),
            );
        app.update();
        app.update();
        assert_eq!(app.world().resource::<Changes>().0.last(), Some(&false));
        app.world_mut()
            .resource_mut::<RenderSettingsWindowState>()
            .visible = true;
        app.update();
        app.update();
        assert_eq!(app.world().resource::<Changes>().0.last(), Some(&false));
        app.world_mut()
            .resource_mut::<RenderSettings>()
            .bloom_enabled = true;
        app.update();
        assert_eq!(app.world().resource::<Changes>().0.last(), Some(&true));
        assert!(app.world().resource::<RenderSettings>().bloom_enabled);
    }

    fn command_ids_for<'a>(groups: &'a [MenuSubmenuSpec], label: &str) -> &'a [&'a str] {
        groups
            .iter()
            .find(|group| group.label == label)
            .unwrap_or_else(|| panic!("missing {label} menu group"))
            .command_ids
    }

    #[test]
    fn floor_plan_mode_is_discoverable_from_view() {
        assert!(command_ids_for(VIEW_MENU_GROUPS, "Floor Plan").contains(&"drafting.toggle"));
    }

    #[test]
    fn group_focus_hide_is_discoverable_from_view_display() {
        assert!(
            command_ids_for(VIEW_MENU_GROUPS, "Display").contains(&"view.toggle_group_focus_hide")
        );
    }

    #[test]
    fn floor_plan_creation_workflow_is_grouped_in_create() {
        let floor_plan_commands = command_ids_for(CREATE_MENU_GROUPS, "Floor Plan");
        for command_id in [
            "drafting.create_draft",
            "drafting.create_line",
            "drafting.create_polyline",
            "drafting.create_rectangle",
            "drafting.create_circle",
            "drafting.create_text",
        ] {
            assert!(
                floor_plan_commands.contains(&command_id),
                "{command_id} must be directly reachable through Create > Floor Plan"
            );
        }
    }
}

#[cfg(test)]
mod chrome_exposure_tests {
    use super::*;
    use crate::plugins::command_registry::{execute_command, CommandRegistryAppExt};

    #[test]
    fn overflowing_band_spills_in_order_without_dropping_items() {
        // Four 100-unit toolbars in a 250-unit column: two fit per band.
        let bands =
            split_overflowing_bands(vec![vec!["a", "b", "c", "d"], vec!["e"]], 250.0, |_| 100.0);
        assert_eq!(
            bands,
            vec![
                (0, 0, vec!["a", "b"]),
                (0, 1, vec!["c", "d"]),
                (1, 0, vec!["e"]),
            ]
        );
    }

    #[test]
    fn band_that_fits_is_left_alone_and_oversized_item_keeps_its_own_band() {
        let fits = split_overflowing_bands(vec![vec![1, 2, 3]], 1000.0, |_| 100.0);
        assert_eq!(fits, vec![(0, 0, vec![1, 2, 3])]);
        let oversized = split_overflowing_bands(vec![vec![1, 2]], 50.0, |_| 100.0);
        assert_eq!(oversized, vec![(0, 0, vec![1]), (0, 1, vec![2])]);
    }

    #[test]
    fn measured_size_overrides_the_button_count_estimate() {
        let descriptor = ToolbarDescriptor {
            id: "t".into(),
            label: "T".into(),
            default_dock: ToolbarDock::Left,
            default_visible: true,
            sections: vec![],
        };
        let measured = HashMap::from([("t".to_string(), egui::vec2(40.0, 432.0))]);
        assert_eq!(toolbar_band_extent(&descriptor, false, &measured), 432.0);
        assert_eq!(toolbar_band_extent(&descriptor, true, &measured), 40.0);
        assert!(toolbar_band_extent(&descriptor, false, &HashMap::new()) > 0.0);
    }

    fn chrome_command_app() -> App {
        let mut app = App::new();
        app.init_resource::<RightSidebarState>()
            .init_resource::<RenderSettingsWindowState>()
            .init_resource::<ProjectSettingsWindowState>()
            .init_resource::<ExtensionsWindowState>()
            .init_resource::<AgentConnectionWindowState>();
        register_chrome_window_commands(&mut app);
        app
    }

    #[test]
    fn every_chrome_window_is_a_registered_command_with_a_menu_home() {
        let app = chrome_command_app();
        let registry = app.world().resource::<CommandRegistry>();
        for id in [
            CONNECT_AGENT_COMMAND_ID,
            ASSISTANT_PANEL_COMMAND_ID,
            RENDERER_SETTINGS_COMMAND_ID,
            EXTENSIONS_COMMAND_ID,
            PROJECT_SETTINGS_COMMAND_ID,
        ] {
            let descriptor = registry
                .get(id)
                .unwrap_or_else(|| panic!("{id} registered"));
            assert!(descriptor.show_in_menu, "{id} is menu-visible");
        }
        let menu_groups = MenuGroupRegistry::default();
        assert_eq!(
            ungrouped_menu_command_ids(registry, &menu_groups),
            Vec::<String>::new(),
            "no chrome window command falls into More"
        );
        // Bring-your-own-agent leads the AI menu.
        let ai = CommandCategory::Custom(AI_MENU_CATEGORY.to_string());
        let ai_ids: Vec<&str> = registry
            .commands()
            .filter(|descriptor| descriptor.category == ai)
            .map(|descriptor| descriptor.id.as_str())
            .collect();
        assert_eq!(
            ai_ids,
            vec![CONNECT_AGENT_COMMAND_ID, ASSISTANT_PANEL_COMMAND_ID]
        );
    }

    #[test]
    fn chrome_window_command_toggles_sets_and_resets_transient_state() {
        let mut app = chrome_command_app();
        let world = app.world_mut();
        world
            .resource_mut::<AgentConnectionWindowState>()
            .copy_status = Some("Copied".into());
        let shown = |world: &World| world.resource::<AgentConnectionWindowState>().visible;

        execute_command(world, CONNECT_AGENT_COMMAND_ID, &serde_json::json!({})).unwrap();
        assert!(shown(world));
        assert_eq!(
            world.resource::<AgentConnectionWindowState>().copy_status,
            None
        );
        execute_command(world, CONNECT_AGENT_COMMAND_ID, &serde_json::json!({})).unwrap();
        assert!(!shown(world));
        let result = execute_command(
            world,
            CONNECT_AGENT_COMMAND_ID,
            &serde_json::json!({ "visible": true }),
        )
        .unwrap();
        assert!(shown(world));
        assert_eq!(result.output, Some(serde_json::json!({ "visible": true })));
        assert!(chrome_window_shown::<AgentConnectionWindowState>(world));
    }

    #[test]
    fn ungrouped_commands_are_reported_until_a_group_names_them() {
        fn noop(
            _: &mut World,
            _: &serde_json::Value,
        ) -> Result<crate::plugins::command_registry::CommandResult, String> {
            Ok(Default::default())
        }
        let mut app = App::new();
        app.register_command(
            CommandDescriptor {
                id: "test.orphan".into(),
                label: "Orphan".into(),
                description: String::new(),
                category: CommandCategory::Edit,
                parameters: None,
                default_shortcut: None,
                icon: None,
                hint: None,
                requires_selection: false,
                show_in_menu: true,
                version: 1,
                activates_tool: None,
                capability_id: None,
            },
            noop,
        );
        let registry = app.world().resource::<CommandRegistry>();
        let mut menu_groups = MenuGroupRegistry::default();
        assert_eq!(
            ungrouped_menu_command_ids(registry, &menu_groups),
            vec!["test.orphan".to_string()]
        );
        menu_groups.register(CommandCategory::Edit, "Test", ["test.orphan"]);
        assert!(ungrouped_menu_command_ids(registry, &menu_groups).is_empty());
    }

    #[test]
    fn clipboard_and_selection_rows_are_never_nested() {
        for label in ["Document", "Clipboard", "Selection"] {
            let group = [FILE_MENU_GROUPS, EDIT_MENU_GROUPS]
                .iter()
                .flat_map(|groups| groups.iter())
                .find(|group| group.label == label)
                .unwrap_or_else(|| panic!("{label} group exists"));
            assert!(should_render_inline_menu_group(
                group.layout,
                group.command_ids.len()
            ));
        }
        assert!(!should_render_inline_menu_group(MenuGroupLayout::Auto, 3));
    }
}
